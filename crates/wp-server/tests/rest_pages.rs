//! `GET /wp/v2/pages` against the WordPress 6.8 fixtures.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;
use wp_server::AppState;

#[tokio::test]
async fn parameter_errors_match_wordpress_bodies() {
    let app = wp_server::app(AppState::default());

    let page = call(&app, "/wp-json/wp/v2/pages?page=0", None).await;
    assert_eq!(page.0, 400);
    assert_eq!(page.2["code"], "rest_invalid_param");
    assert_eq!(page.2["message"], "Invalid parameter(s): page");
    assert_eq!(page.1.get("allow").map(String::as_str), Some("GET"));

    let orderby = call(&app, "/wp-json/wp/v2/pages?orderby=menu", None).await;
    assert_eq!(orderby.0, 400);
    let message = orderby.2["data"]["params"]["orderby"]
        .as_str()
        .expect("orderby message");
    assert!(
        message.contains("menu_order"),
        "pages accept orderby=menu_order; message was {message}"
    );

    let posts = call(&app, "/wp-json/wp/v2/posts?orderby=menu_order", None).await;
    assert_eq!(posts.0, 400);
    assert!(
        !posts.2["data"]["params"]["orderby"]
            .as_str()
            .unwrap()
            .contains("menu_order")
    );

    let draft = call(&app, "/wp-json/wp/v2/pages?status=draft", None).await;
    assert_eq!(draft.0, 400);
    assert_eq!(
        draft.2["data"]["details"]["status"]["code"],
        "rest_forbidden_status"
    );

    let edit = call(&app, "/wp-json/wp/v2/pages?context=edit", None).await;
    assert_eq!(edit.0, 401);
    assert_eq!(edit.2["code"], "rest_forbidden_context");

    let missing = call(&app, "/wp-json/wp/v2/pages/0", None).await;
    assert_eq!(missing.0, 404);
    assert_eq!(missing.2["code"], "rest_post_invalid_id");

    let unrouted = call(&app, "/wp-json/wp/v2/pages/nope", None).await;
    assert_eq!(unrouted.0, 404);
    assert_eq!(unrouted.2["code"], "rest_no_route");
}

#[tokio::test]
async fn pages_match_golden_responses() {
    let Some(app) = fixture_app().await else {
        return;
    };

    let (status, headers, body) = call(&app, "/wp-json/wp/v2/pages", None).await;
    let golden = golden("pages");
    assert_eq!(status, 200);
    let expected_headers = golden["headers"].as_object().expect("headers");
    for (header, value) in expected_headers {
        let actual = headers
            .get(&header.to_ascii_lowercase())
            .unwrap_or_else(|| panic!("pages missing header {header}"));
        assert_eq!(actual, value.as_str().expect("header string"), "{header}");
    }
    assert_json_eq(&body, &golden["body"], "pages");

    let (route_status, route_headers, route_body) =
        call(&app, "/?rest_route=/wp/v2/pages", None).await;
    assert_eq!(route_status, 200);
    assert_eq!(
        route_headers.get("x-wp-total").map(String::as_str),
        Some("3")
    );
    assert_json_eq(&route_body, &golden["body"], "rest_route pages");

    let (item_status, item_headers, item) = call(&app, "/wp-json/wp/v2/pages/27", None).await;
    assert_eq!(item_status, 200);
    assert_eq!(item["id"], 27);
    assert_eq!(item["parent"], 26);
    assert_eq!(item["menu_order"], 0);
    assert_eq!(item["template"], "");
    assert_eq!(item["type"], "page");
    assert_eq!(item["link"], "http://wp.test/handbook/installation/");
    assert_eq!(
        item["_links"]["up"][0]["href"],
        "http://wp.test/wp-json/wp/v2/pages/26"
    );
    assert!(item.get("sticky").is_none());
    assert!(item.get("categories").is_none());
    assert!(item.get("tags").is_none());
    assert!(item["_links"].get("wp:term").is_none());
    assert_eq!(
        item_headers.get("link").map(String::as_str),
        Some("<http://wp.test/handbook/installation/>; rel=\"alternate\"; type=text/html")
    );
    assert_eq!(item_headers.get("allow").map(String::as_str), Some("GET"));

    let top = call(&app, "/wp-json/wp/v2/pages?parent=0", None).await;
    assert_eq!(top.0, 200);
    assert_eq!(ids(&top.2), vec![28, 26]);
    assert_eq!(top.1.get("x-wp-total").map(String::as_str), Some("2"));

    let child = call(&app, "/wp-json/wp/v2/pages?parent=26", None).await;
    assert_eq!(ids(&child.2), vec![27]);

    let excluded = call(&app, "/wp-json/wp/v2/pages?parent_exclude=26", None).await;
    assert_eq!(ids(&excluded.2), vec![28, 26]);

    let only_child = call(&app, "/wp-json/wp/v2/pages?parent_exclude=0", None).await;
    assert_eq!(ids(&only_child.2), vec![27]);

    // `WP_Query` keeps `post_parent__in` and drops `post_parent__not_in`.
    let both = call(&app, "/wp-json/wp/v2/pages?parent=0&parent_exclude=0", None).await;
    assert_eq!(both.0, 200);
    assert_eq!(ids(&both.2), vec![28, 26]);

    let menu = call(&app, "/wp-json/wp/v2/pages?menu_order=0", None).await;
    assert_eq!(menu.1.get("x-wp-total").map(String::as_str), Some("3"));
    let none = call(&app, "/wp-json/wp/v2/pages?menu_order=1", None).await;
    assert_eq!(none.0, 200);
    assert_eq!(none.1.get("x-wp-total").map(String::as_str), Some("0"));
    assert_eq!(none.2.as_array().expect("empty").len(), 0);

    let ordered = call(
        &app,
        "/wp-json/wp/v2/pages?orderby=menu_order&order=asc",
        None,
    )
    .await;
    assert_eq!(ordered.0, 200);
    assert_eq!(ordered.1.get("x-wp-total").map(String::as_str), Some("3"));

    // Unregistered on pages: categories, tags, and sticky are ignored.
    let ignored = call(
        &app,
        "/wp-json/wp/v2/pages?categories=2&tags=5&sticky=true",
        None,
    )
    .await;
    assert_eq!(ignored.0, 200);
    assert_eq!(ignored.1.get("x-wp-total").map(String::as_str), Some("3"));

    let past = call(&app, "/wp-json/wp/v2/pages?page=999", None).await;
    assert_eq!(past.0, 400);
    assert_eq!(past.2["code"], "rest_post_invalid_page_number");

    let post_as_page = call(&app, "/wp-json/wp/v2/pages/1", None).await;
    assert_eq!(post_as_page.0, 404);
    assert_eq!(post_as_page.2["code"], "rest_post_invalid_id");

    let page_as_post = call(&app, "/wp-json/wp/v2/posts/26", None).await;
    assert_eq!(page_as_post.0, 404);
    assert_eq!(page_as_post.2["code"], "rest_post_invalid_id");

    let missing = call(&app, "/wp-json/wp/v2/pages/999999", None).await;
    assert_eq!(missing.0, 404);
    assert_eq!(missing.2["code"], "rest_post_invalid_id");

    let editor = call(
        &app,
        "/wp-json/wp/v2/pages?status=draft",
        Some(editor_basic()),
    )
    .await;
    assert_eq!(editor.0, 200);
    assert_eq!(editor.1.get("x-wp-total").map(String::as_str), Some("0"));
    assert_eq!(editor.1.get("allow").map(String::as_str), Some("GET, POST"));
}

async fn fixture_app() -> Option<axum::Router> {
    let db = wp_db::testing::fixture("wp_").await?;
    let site = wp_server::load_site(&db).await.expect("site options");
    Some(wp_server::app(AppState {
        site: wp_server::SiteHandle::new(site),
        db: Some(db),
        ..AppState::default()
    }))
}

fn golden(name: &str) -> Value {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/wp-6.8/rest")
        .join(format!("{name}.json"));
    serde_json::from_str(&std::fs::read_to_string(path).expect("golden")).expect("parse golden")
}

fn ids(body: &Value) -> Vec<i64> {
    body.as_array()
        .expect("collection")
        .iter()
        .map(|page| page["id"].as_i64().expect("id"))
        .collect()
}

fn editor_basic() -> &'static str {
    "Basic ZWRpdG9yOkZpeHR1cmVBcHBQYXNzd29yZDAwMDE="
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
