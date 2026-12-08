//! `GET /wp/v2/media` and `GET /wp/v2/comments` against the WordPress 6.8 fixtures.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;
use wp_server::AppState;

fn recorded(name: &str) -> bool {
    name == "media" || name == "comments"
}

#[tokio::test]
async fn parameter_errors_do_not_need_a_database() {
    let app = wp_server::app(AppState::default());

    let page = call(&app, "/wp-json/wp/v2/media?page=0", None).await;
    assert_eq!(page.0, 400);
    assert_eq!(page.2["code"], "rest_invalid_param");
    assert_eq!(
        page.2["data"]["params"]["page"],
        "page must be greater than or equal to 1"
    );
    assert_eq!(page.1.get("allow").map(String::as_str), Some("GET"));

    let media = call(&app, "/wp-json/wp/v2/media/0", None).await;
    assert_eq!(media.0, 404);
    assert_eq!(media.2["code"], "rest_post_invalid_id");

    let author = call(&app, "/wp-json/wp/v2/comments?author=2", None).await;
    assert_eq!(author.0, 401);
    assert_eq!(author.2["code"], "rest_forbidden_param");
    assert_eq!(author.2["message"], "Query parameter not permitted: author");

    let status = call(&app, "/wp-json/wp/v2/comments?status=hold", None).await;
    assert_eq!(status.0, 401);
    assert_eq!(status.2["code"], "rest_forbidden_param");

    let comment = call(&app, "/wp-json/wp/v2/comments/0", None).await;
    assert_eq!(comment.0, 404);
    assert_eq!(comment.2["code"], "rest_comment_invalid_id");
    assert_eq!(comment.2["message"], "Invalid comment ID.");
}

#[tokio::test]
async fn media_and_comments_match_golden_responses() {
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
        if !recorded(name) {
            continue;
        }
        let method = parts.next().expect("method");
        assert_eq!(method, "GET", "{name}");
        let path = parts.next().expect("path");
        let (status, headers, body) = call(&app, path, None).await;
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

    let media_route = call(&app, "/?rest_route=/wp/v2/media", None).await;
    let media_golden: Value =
        serde_json::from_str(&std::fs::read_to_string(fixture("media.json")).expect("media"))
            .expect("parse media");
    assert_eq!(media_route.0, 200);
    assert_json_eq(&media_route.2, &media_golden["body"], "rest_route media");

    let comments_route = call(&app, "/?rest_route=/wp/v2/comments", None).await;
    let comments_golden: Value =
        serde_json::from_str(&std::fs::read_to_string(fixture("comments.json")).expect("comments"))
            .expect("parse comments");
    assert_eq!(comments_route.0, 200);
    assert_json_eq(
        &comments_route.2,
        &comments_golden["body"],
        "rest_route comments",
    );

    let image = call(&app, "/wp-json/wp/v2/media/30", None).await;
    assert_eq!(image.0, 200);
    assert_json_eq(&image.2, &media_golden["body"][0], "media 30");
    let attached = call(&app, "/wp-json/wp/v2/media/29/", None).await;
    assert_eq!(attached.0, 200);
    assert_json_eq(&attached.2, &media_golden["body"][1], "media 29");
    let missing_media = call(&app, "/wp-json/wp/v2/media/999999", None).await;
    assert_eq!(missing_media.0, 404);
    assert_eq!(missing_media.2["code"], "rest_post_invalid_id");

    let first = call(&app, "/wp-json/wp/v2/comments/1", None).await;
    assert_eq!(first.0, 200);
    assert_json_eq(&first.2, &comments_golden["body"][3], "comment 1");
    let guest = call(&app, "/wp-json/wp/v2/comments/2/", None).await;
    assert_eq!(guest.0, 200);
    assert_json_eq(&guest.2, &comments_golden["body"][2], "comment 2");
    let missing_comment = call(&app, "/wp-json/wp/v2/comments/999999", None).await;
    assert_eq!(missing_comment.0, 404);
    assert_eq!(missing_comment.2["code"], "rest_comment_invalid_id");

    let on_post = call(&app, "/wp-json/wp/v2/comments?post=1", None).await;
    assert_eq!(on_post.0, 200);
    assert_eq!(on_post.2.as_array().map(Vec::len), Some(2));
    assert_eq!(on_post.2[0]["id"], 2);
    assert_eq!(on_post.2[1]["id"], 1);
    assert_eq!(on_post.1.get("x-wp-total").map(String::as_str), Some("2"));

    let children = call(&app, "/wp-json/wp/v2/comments?parent=1", None).await;
    assert_eq!(children.0, 200);
    assert_eq!(children.2.as_array().map(Vec::len), Some(1));
    assert_eq!(children.2[0]["id"], 2);

    let by_id = call(&app, "/wp-json/wp/v2/comments?orderby=id&order=asc", None).await;
    assert_eq!(by_id.0, 200);
    let ids: Vec<i64> = by_id
        .2
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids, vec![1, 2, 3, 4]);

    let editor = call(
        &app,
        "/wp-json/wp/v2/comments?author=2",
        Some(editor_basic()),
    )
    .await;
    assert_eq!(editor.0, 200);
    assert_eq!(editor.2.as_array().map(Vec::len), Some(1));
    assert_eq!(editor.2[0]["id"], 1);

    let hold = call(
        &app,
        "/wp-json/wp/v2/comments?status=hold",
        Some(editor_basic()),
    )
    .await;
    assert_eq!(hold.0, 200);
    assert_eq!(hold.2.as_array().map(Vec::len), Some(0));
    assert_eq!(hold.1.get("x-wp-total").map(String::as_str), Some("0"));

    let embed = call(&app, "/wp-json/wp/v2/posts/1?_embed", None).await;
    assert_eq!(embed.0, 200);
    assert!(embed.2.get("_embedded").is_some());
    assert_eq!(embed.2["_embedded"]["author"][0]["id"], 1);
    assert_eq!(embed.2["_embedded"]["author"][0]["name"], "admin");
    assert!(embed.2["_embedded"]["author"][0].get("meta").is_none());
    assert_eq!(embed.2["_embedded"]["wp:featuredmedia"][0]["id"], 29);
    assert!(
        embed.2["_embedded"]["wp:featuredmedia"][0]["source_url"]
            .as_str()
            .unwrap()
            .ends_with("/fixture-one.png")
    );
    assert!(
        embed.2["_embedded"]["wp:featuredmedia"][0]
            .get("description")
            .is_none()
    );
    assert_eq!(embed.2["_embedded"]["wp:term"][0][0]["id"], 2);
    assert_eq!(embed.2["_embedded"]["wp:term"][1][0]["id"], 5);
    assert_eq!(embed.2["_embedded"]["replies"][0][0]["id"], 2);
    assert_eq!(embed.2["_embedded"]["replies"][0][1]["id"], 1);

    let author_only = call(&app, "/wp-json/wp/v2/posts/1?_embed=author", None).await;
    assert_eq!(author_only.0, 200);
    let embedded = author_only.2["_embedded"].as_object().expect("embedded");
    assert!(embedded.contains_key("author"));
    assert!(!embedded.contains_key("wp:featuredmedia"));
    assert!(!embedded.contains_key("wp:term"));

    let plain = call(&app, "/wp-json/wp/v2/posts/1", None).await;
    assert!(plain.2.get("_embedded").is_none());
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
