//! `GET /wp/v2/posts` against the WordPress 6.8 fixtures, plus validation errors
//! that do not need a database.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;
use wp_server::AppState;

fn posts_request(name: &str) -> bool {
    name == "post" || name.starts_with("post-") || name.starts_with("posts")
}

#[tokio::test]
async fn parameter_errors_match_wordpress_bodies() {
    let app = wp_server::app(AppState::default());

    let page = call(&app, "/wp-json/wp/v2/posts?page=0", None).await;
    assert_eq!(page.0, 400);
    assert_eq!(page.2["code"], "rest_invalid_param");
    assert_eq!(page.2["message"], "Invalid parameter(s): page");
    assert_eq!(
        page.2["data"]["params"]["page"],
        "page must be greater than or equal to 1"
    );
    assert_eq!(page.1.get("allow").map(|value| value.as_str()), Some("GET"));
    assert!(
        page.1
            .get("link")
            .is_some_and(|value| value.contains("rel=\"https://api.w.org/\"")),
        "validation errors still send the API root link"
    );

    let per_page = call(&app, "/wp-json/wp/v2/posts?per_page=101", None).await;
    assert_eq!(
        per_page.2["data"]["params"]["per_page"],
        "per_page must be between 1 (inclusive) and 100 (inclusive)"
    );

    let order = call(&app, "/wp-json/wp/v2/posts?order=sideways", None).await;
    assert_eq!(
        order.2["data"]["params"]["order"],
        "order is not one of asc, desc."
    );

    let draft = call(&app, "/wp-json/wp/v2/posts?status=draft", None).await;
    assert_eq!(draft.0, 400);
    assert_eq!(
        draft.2["data"]["details"]["status"]["code"],
        "rest_forbidden_status"
    );
    assert_eq!(draft.2["data"]["details"]["status"]["data"]["status"], 401);
    assert_eq!(
        draft.1.get("allow").map(|value| value.as_str()),
        Some("GET")
    );

    let missing = call(&app, "/wp-json/wp/v2/posts/0", None).await;
    assert_eq!(missing.0, 404);
    assert_eq!(missing.2["code"], "rest_post_invalid_id");
    assert_eq!(missing.2["message"], "Invalid post ID.");
    assert!(!missing.1.contains_key("allow"));

    let unrouted = call(&app, "/wp-json/wp/v2/posts/nope", None).await;
    assert_eq!(unrouted.0, 404);
    assert_eq!(unrouted.2["code"], "rest_no_route");
}

#[tokio::test]
async fn posts_match_golden_responses() {
    let Some(db) = wp_db::testing::fixture("wp_").await else {
        return;
    };
    let site = wp_server::load_site(&db).await.expect("site options");
    let app = wp_server::app(AppState {
        site: wp_server::SiteHandle::new(site),
        db: Some(db),
        ..AppState::default()
    });

    let requests = std::fs::read_to_string(fixture("requests.txt")).expect("requests");
    for line in requests.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let name = parts.next().expect("name");
        if !posts_request(name) {
            continue;
        }
        let method = parts.next().expect("method");
        assert_eq!(method, "GET", "{name}");
        let path = parts.next().expect("path");
        let editor = parts.next() == Some("editor");
        let (status, headers, body) = call(&app, path, editor.then_some(editor_basic())).await;
        let golden: Value = serde_json::from_str(
            &std::fs::read_to_string(fixture(&format!("{name}.json"))).expect("golden"),
        )
        .expect("parse golden");
        let expected_status =
            u16::try_from(golden["status"].as_u64().expect("status")).expect("status fits");
        assert_eq!(status, expected_status, "{name}");
        let expected_headers = golden["headers"].as_object().expect("headers");
        for (name_header, value) in expected_headers {
            let actual = headers
                .get(&name_header.to_ascii_lowercase())
                .unwrap_or_else(|| panic!("{name} missing header {name_header}"));
            assert_eq!(
                actual,
                value.as_str().expect("header string"),
                "{name} {name_header}"
            );
        }
        assert_json_eq(&body, &golden["body"], name);
    }

    let (status, headers, body) = call(&app, "/?rest_route=/wp/v2/posts", None).await;
    let golden: Value = serde_json::from_str(
        &std::fs::read_to_string(fixture("posts.json")).expect("posts golden"),
    )
    .expect("parse posts");
    assert_eq!(status, 200);
    assert_eq!(
        headers.get("link").map(String::as_str),
        golden["headers"]["Link"].as_str()
    );
    assert_eq!(
        headers.get("x-wp-total").map(String::as_str),
        golden["headers"]["X-WP-Total"].as_str()
    );
    assert_json_eq(&body, &golden["body"], "rest_route posts");
}

async fn call(
    app: &axum::Router,
    path: &str,
    authorization: Option<&str>,
) -> (u16, std::collections::BTreeMap<String, String>, Value) {
    let mut request = Request::builder().method("GET").uri(path);
    if let Some(authorization) = authorization {
        request = request.header("authorization", authorization);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).expect("request"))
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
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|err| panic!("{path} is not JSON: {err}"))
    };
    assert_ne!(status, StatusCode::INTERNAL_SERVER_ERROR, "{path}: {body}");
    (status.as_u16(), headers, body)
}

fn editor_basic() -> &'static str {
    // editor:FixtureAppPassword0001
    "Basic ZWRpdG9yOkZpeHR1cmVBcHBQYXNzd29yZDAwMDE="
}

fn fixture(name: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/wp-6.8/rest")
        .join(name)
}

fn assert_json_eq(actual: &Value, expected: &Value, path: &str) {
    match (actual, expected) {
        (Value::Object(left), Value::Object(right)) => {
            for key in right.keys() {
                match left.get(key) {
                    Some(value) => assert_json_eq(value, &right[key], &format!("{path}.{key}")),
                    None => panic!("{path} missing {key}"),
                }
            }
            for key in left.keys() {
                if !right.contains_key(key) {
                    panic!("{path} unexpected {key} = {}", left[key]);
                }
            }
        }
        (Value::Array(left), Value::Array(right)) => {
            assert_eq!(left.len(), right.len(), "{path} length");
            for (index, (left, right)) in left.iter().zip(right).enumerate() {
                assert_json_eq(left, right, &format!("{path}[{index}]"));
            }
        }
        _ => assert_eq!(actual, expected, "{path}"),
    }
}
