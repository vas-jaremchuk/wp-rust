//! Write requests recorded from WordPress 6.8, including the rows they store.
//!
//! `<now>` matches any MySQL or RFC3339 datetime. `<time>` matches a decimal
//! string. The recorder replaces every recent clock on its own, so two `<now>`
//! values in one snapshot need not be the same instant.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use wp_core::password;
use wp_core::php::{PhpKey, PhpValue, serialize};
use wp_server::AppState;

#[tokio::test]
async fn writes_match_wordpress_rows() {
    let Some(db) = wp_db::testing::fixture("wpw_").await else {
        return;
    };
    wp_db::testing::align_user_prefix(&db)
        .await
        .expect("prefix user keys");
    insert_password(
        &db,
        2,
        "AuthorFixturePassword1",
        "00000000-0000-4000-8000-000000000002",
    )
    .await;
    insert_password(
        &db,
        4,
        "SubscriberFixturePassword1",
        "00000000-0000-4000-8000-000000000004",
    )
    .await;
    let site = wp_server::load_site(&db).await.expect("site options");
    let app = wp_server::app(AppState {
        site: wp_server::SiteHandle::new(site),
        db: Some(db.clone()),
        ..AppState::default()
    });
    let requests: Vec<Value> = serde_json::from_str(
        &std::fs::read_to_string(repo().join("scripts/fixtures/write-requests.json"))
            .expect("write requests"),
    )
    .expect("write requests json");

    for request in requests {
        let name = request["name"].as_str().expect("name");
        let method = request["method"].as_str().expect("method");
        let path = request["path"].as_str().expect("path");
        let auth = request["auth"].as_str().unwrap_or("");
        let body = request.get("body").cloned().unwrap_or(Value::Null);
        let capture = request["capture"].as_bool().unwrap_or(false);
        let before = wp_db::captured_rows(&db).await.expect("snapshot");
        let (status, headers, actual) = call(&app, method, path, &body, auth_header(auth)).await;
        let golden: Value = serde_json::from_str(
            &std::fs::read_to_string(
                repo().join(format!("fixtures/wp-6.8/rest/writes/{name}.json")),
            )
            .expect("golden"),
        )
        .expect("parse golden");
        let expected_status =
            u16::try_from(golden["status"].as_u64().expect("status")).expect("status fits");
        assert_eq!(status, expected_status, "{name}: {actual}");
        let expected_headers = golden["headers"].as_object().expect("headers");
        for (header, value) in expected_headers {
            let actual_header = headers
                .get(&header.to_ascii_lowercase())
                .unwrap_or_else(|| panic!("{name} missing header {header}"));
            assert_eq!(
                actual_header,
                value.as_str().expect("header string"),
                "{name} {header}"
            );
        }
        for header in ["allow", "location"] {
            if !expected_headers.contains_key(header)
                && !expected_headers
                    .keys()
                    .any(|key| key.eq_ignore_ascii_case(header))
            {
                assert!(
                    !headers.contains_key(header),
                    "{name} unexpected {header}: {:?}",
                    headers.get(header)
                );
            }
        }
        assert_match(&actual, &golden["body"], name);
        if capture {
            let rows = wp_db::captured_rows(&db).await.expect("rows");
            assert_match(&rows, &golden["rows"], &format!("{name} rows"));
        } else {
            assert!(golden["rows"].is_null(), "{name} rows");
            let after = wp_db::captured_rows(&db).await.expect("snapshot");
            assert_eq!(before, after, "{name} changed stored rows");
        }
    }
}

async fn insert_password(db: &wp_db::Db, user_id: i64, password: &str, uuid: &str) {
    let hash = password::hash(password);
    let record = PhpValue::Array(vec![
        (text_key("uuid"), text(uuid)),
        (text_key("app_id"), text("")),
        (text_key("name"), text("fixture")),
        (text_key("password"), text(&hash)),
        (text_key("created"), PhpValue::Int(1_700_000_000)),
        (text_key("last_used"), PhpValue::Null),
        (text_key("last_ip"), PhpValue::Null),
    ]);
    let stored = PhpValue::Array(vec![(PhpKey::Int(0), record)]);
    let meta = String::from_utf8(serialize(&stored)).expect("password meta is utf-8");
    db.set_user_meta(user_id, "_application_passwords", &meta)
        .await
        .expect("store application password");
}

fn text_key(name: &str) -> PhpKey {
    PhpKey::String(name.as_bytes().to_vec())
}

fn text(value: &str) -> PhpValue {
    PhpValue::String(value.as_bytes().to_vec())
}

fn auth_header(auth: &str) -> Option<String> {
    let (user, password) = match auth {
        "" => return None,
        "editor" => ("editor", "FixtureAppPassword0001"),
        "author" => ("author", "AuthorFixturePassword1"),
        "subscriber" => ("subscriber", "SubscriberFixturePassword1"),
        other => panic!("unknown auth {other}"),
    };
    let token = STANDARD.encode(format!("{user}:{password}"));
    Some(format!("Basic {token}"))
}

async fn call(
    app: &axum::Router,
    method: &str,
    path: &str,
    body: &Value,
    authorization: Option<String>,
) -> (u16, std::collections::BTreeMap<String, String>, Value) {
    let encoded = if body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(body).expect("encode body")
    };
    let mut request = Request::builder().method(method).uri(path);
    if !encoded.is_empty() {
        request = request.header("content-type", "application/json");
    }
    if let Some(authorization) = authorization {
        request = request.header("authorization", authorization);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::from(encoded)).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let mut headers = std::collections::BTreeMap::new();
    for (name, value) in response.headers() {
        if let Ok(text) = value.to_str() {
            headers.insert(name.as_str().to_string(), text.to_string());
        }
    }
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let actual = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|err| panic!("{path} is not JSON: {err}"))
    };
    assert_ne!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "{method} {path}: {actual}"
    );
    (status.as_u16(), headers, actual)
}

fn repo() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn assert_match(actual: &Value, expected: &Value, path: &str) {
    match expected {
        Value::String(token) if token == "<now>" => {
            let Value::String(value) = actual else {
                panic!("{path} expected a datetime, got {actual}");
            };
            assert!(is_clock(value), "{path} expected a datetime, got {value}");
        }
        Value::String(token) if token == "<time>" => {
            let Value::String(value) = actual else {
                panic!("{path} expected a timestamp, got {actual}");
            };
            assert!(
                !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()),
                "{path} expected digits, got {value}"
            );
        }
        Value::Object(right) => {
            let Value::Object(left) = actual else {
                panic!("{path} expected an object, got {actual}");
            };
            for key in right.keys() {
                match left.get(key) {
                    Some(value) => assert_match(value, &right[key], &format!("{path}.{key}")),
                    None => panic!("{path} missing {key}"),
                }
            }
            for key in left.keys() {
                if !right.contains_key(key) {
                    panic!("{path} unexpected {key} = {}", left[key]);
                }
            }
        }
        Value::Array(right) => {
            let Value::Array(left) = actual else {
                panic!("{path} expected an array, got {actual}");
            };
            assert_eq!(left.len(), right.len(), "{path} length");
            for (index, (left, right)) in left.iter().zip(right).enumerate() {
                assert_match(left, right, &format!("{path}[{index}]"));
            }
        }
        _ => assert_eq!(actual, expected, "{path}"),
    }
}

#[tokio::test]
async fn write_edges_match_wordpress() {
    let Some(db) = wp_db::testing::fixture("wpr_").await else {
        return;
    };
    wp_db::testing::align_user_prefix(&db)
        .await
        .expect("prefix user keys");
    let site = wp_server::load_site(&db).await.expect("site options");
    let app = wp_server::app(AppState {
        site: wp_server::SiteHandle::new(site),
        db: Some(db.clone()),
        ..AppState::default()
    });
    let auth = auth_header("editor");

    let before = wp_db::captured_rows(&db).await.expect("rows");
    let (status, _, body) = call(
        &app,
        "POST",
        "/wp-json/wp/v2/posts",
        &json!({"title": "Nope", "content": "x", "status": "trash"}),
        auth.clone(),
    )
    .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["code"], "rest_invalid_param");
    assert_eq!(
        body["data"]["details"]["status"]["message"],
        "status is not one of publish, future, draft, pending, and private."
    );
    let after = wp_db::captured_rows(&db).await.expect("rows");
    assert_eq!(before, after, "invalid status wrote rows");

    let (status, _, body) = call(
        &app,
        "POST",
        "/wp-json/wp/v2/posts",
        &json!({
            "title": "Secret",
            "content": "x",
            "status": "publish",
            "sticky": true,
            "password": "hidden"
        }),
        auth.clone(),
    )
    .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["code"], "rest_invalid_field");
    assert_eq!(
        body["message"],
        "A post can not be sticky and have a password."
    );

    let (status, _, body) = call(
        &app,
        "POST",
        "/wp-json/wp/v2/posts",
        &json!({"title": "Fresh draft", "content": "Body", "status": "draft"}),
        auth.clone(),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    let id = body["id"].as_i64().expect("draft id");
    assert_eq!(body["slug"], "");
    let (status, _, body) = call(
        &app,
        "POST",
        &format!("/wp-json/wp/v2/posts/{id}"),
        &json!({"status": "publish"}),
        auth.clone(),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["status"], "publish");
    assert_eq!(body["slug"], "fresh-draft");
    let stored = stored_post(&db, id).await;
    assert_eq!(stored["post_name"], "fresh-draft");
    assert_eq!(stored["post_status"], "publish");
    assert_ne!(stored["post_date_gmt"], "0000-00-00 00:00:00");
    assert_eq!(stored["post_date"], stored["post_date_gmt"]);

    let (status, _, body) = call(
        &app,
        "POST",
        "/wp-json/wp/v2/posts",
        &json!({
            "title": "Dated post",
            "content": "x",
            "status": "publish",
            "date": "2020-01-02T03:04:05"
        }),
        auth.clone(),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    let dated = body["id"].as_i64().expect("dated id");
    let (status, _, body) = call(
        &app,
        "PATCH",
        &format!("/wp-json/wp/v2/posts/{dated}"),
        &json!({"date": null}),
        auth.clone(),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let stored = stored_post(&db, dated).await;
    assert_ne!(stored["post_date"], "2020-01-02 03:04:05");
    assert_eq!(stored["post_date"], stored["post_date_gmt"]);

    let (status, _, body) = call(
        &app,
        "POST",
        "/wp-json/wp/v2/pages",
        &json!({"title": "Loop page", "content": "x", "status": "publish"}),
        auth.clone(),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    let page = body["id"].as_i64().expect("page id");
    let (status, _, body) = call(
        &app,
        "PATCH",
        &format!("/wp-json/wp/v2/pages/{page}"),
        &json!({"parent": page}),
        auth.clone(),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["parent"], 0);
}

async fn stored_post(db: &wp_db::Db, id: i64) -> Value {
    let rows = wp_db::captured_rows(db).await.expect("rows");
    rows["posts"]
        .as_array()
        .expect("posts")
        .iter()
        .find(|row| row["ID"] == id)
        .unwrap_or_else(|| panic!("missing post {id}"))
        .clone()
}

fn is_clock(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 19
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && (bytes[10] == b'T' || bytes[10] == b' ')
        && bytes[13] == b':'
        && bytes[16] == b':'
}
