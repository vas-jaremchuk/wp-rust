//! `GET /wp/v2/categories` and `GET /wp/v2/tags` against the WordPress 6.8 fixtures.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use wp_server::AppState;

#[tokio::test]
async fn parameter_errors_match_wordpress_bodies() {
    let app = wp_server::app(AppState::default());

    let page = call(&app, "/wp-json/wp/v2/categories?page=0", None).await;
    assert_eq!(page.0, 400);
    assert_eq!(page.2["code"], "rest_invalid_param");
    assert_eq!(page.2["message"], "Invalid parameter(s): page");
    assert_eq!(
        page.2["data"]["params"]["page"],
        "page must be greater than or equal to 1"
    );
    assert_eq!(page.1.get("allow").map(String::as_str), Some("GET"));

    let orderby = call(&app, "/wp-json/wp/v2/tags?orderby=title", None).await;
    assert_eq!(orderby.0, 400);
    let message = orderby.2["data"]["params"]["orderby"]
        .as_str()
        .expect("orderby message");
    assert!(
        message.contains("include_slugs"),
        "orderby message was {message}"
    );

    let edit = call(&app, "/wp-json/wp/v2/categories?context=edit", None).await;
    assert_eq!(edit.0, 401);
    assert_eq!(edit.2["code"], "rest_forbidden_context");
    assert_eq!(
        edit.2["message"],
        "Sorry, you are not allowed to edit terms in this taxonomy."
    );
    assert!(!edit.1.contains_key("allow"));

    // Validation fails before the permission callback, but Allow is still the
    // methods that callback would allow. `context=edit` refuses anonymous GET.
    let edit_page = call(&app, "/wp-json/wp/v2/categories?context=edit&page=0", None).await;
    assert_eq!(edit_page.0, 400);
    assert_eq!(edit_page.2["message"], "Invalid parameter(s): page");
    assert!(!edit_page.1.contains_key("allow"));

    // `post=no` is not an integer, so the body is 400. `get_post("no")` is also
    // empty, so the permission callback refuses GET and Allow is omitted.
    let post_type = call(&app, "/wp-json/wp/v2/tags?post=no", None).await;
    assert_eq!(post_type.0, 400);
    assert_eq!(post_type.2["message"], "Invalid parameter(s): post");
    assert!(!post_type.1.contains_key("allow"));

    let missing = call(&app, "/wp-json/wp/v2/categories/0", None).await;
    assert_eq!(missing.0, 404);
    assert_eq!(missing.2["code"], "rest_term_invalid");
    assert_eq!(missing.2["message"], "Term does not exist.");
    assert!(!missing.1.contains_key("allow"));

    let unrouted = call(&app, "/wp-json/wp/v2/tags/nope", None).await;
    assert_eq!(unrouted.0, 404);
    assert_eq!(unrouted.2["code"], "rest_no_route");
}

#[tokio::test]
async fn categories_and_tags_match_golden_responses() {
    let Some(app) = fixture_app().await else {
        return;
    };

    for name in ["categories", "tags"] {
        let (status, headers, body) = call(&app, &format!("/wp-json/wp/v2/{name}"), None).await;
        let golden = golden(name);
        assert_eq!(status, 200, "{name}");
        let expected_headers = golden["headers"].as_object().expect("headers");
        for (header, value) in expected_headers {
            let actual = headers
                .get(&header.to_ascii_lowercase())
                .unwrap_or_else(|| panic!("{name} missing header {header}"));
            assert_eq!(
                actual,
                value.as_str().expect("header string"),
                "{name} {header}"
            );
        }
        assert_json_eq(&body, &golden["body"], name);
    }

    let categories = golden("categories");
    let guides = categories["body"]
        .as_array()
        .expect("categories")
        .iter()
        .find(|term| term["id"] == 3)
        .expect("guides");
    let (status, headers, body) = call(&app, "/wp-json/wp/v2/categories/3", None).await;
    assert_eq!(status, 200);
    assert_eq!(headers.get("allow").map(String::as_str), Some("GET"));
    assert_eq!(
        headers.get("link").map(String::as_str),
        categories["headers"]["Link"].as_str()
    );
    assert!(!headers.contains_key("x-wp-total"));
    assert_json_eq(&body, guides, "category 3");

    let slash = call(&app, "/wp-json/wp/v2/categories/3/", None).await;
    assert_json_eq(&slash.2, guides, "category 3 slash");

    let tags = golden("tags");
    let rust = tags["body"]
        .as_array()
        .expect("tags")
        .iter()
        .find(|term| term["id"] == 5)
        .expect("rust");
    let tag = call(&app, "/wp-json/wp/v2/tags/5", None).await;
    assert_eq!(tag.0, 200);
    assert_json_eq(&tag.2, rust, "tag 5");

    let route = call(&app, "/?rest_route=/wp/v2/categories", None).await;
    assert_eq!(route.0, 200);
    assert_json_eq(&route.2, &categories["body"], "rest_route categories");

    let wrong = call(&app, "/wp-json/wp/v2/tags/2", None).await;
    assert_eq!(wrong.0, 404);
    assert_eq!(wrong.2["code"], "rest_term_invalid");
}

#[tokio::test]
async fn collection_filters_follow_wordpress() {
    let Some(app) = fixture_app().await else {
        return;
    };

    let search = call(&app, "/wp-json/wp/v2/categories?search=GUIDE", None).await;
    assert_eq!(search.0, 200);
    assert_eq!(ids(&search.2), vec![3]);
    assert_eq!(search.2[0]["count"], 7);
    assert_eq!(search.1.get("x-wp-total").map(String::as_str), Some("1"));

    let by_id = call(&app, "/wp-json/wp/v2/categories?orderby=id&order=asc", None).await;
    assert_eq!(ids(&by_id.2), vec![1, 2, 3, 4]);

    let included = call(
        &app,
        "/wp-json/wp/v2/categories?include=4,1&orderby=include",
        None,
    )
    .await;
    assert_eq!(ids(&included.2), vec![4, 1]);

    let excluded = call(&app, "/wp-json/wp/v2/categories?exclude=1", None).await;
    assert_eq!(ids(&excluded.2), vec![3, 2, 4]);
    assert_eq!(excluded.1.get("x-wp-total").map(String::as_str), Some("3"));

    // A non-empty `include` ignores `exclude`, as `WP_Term_Query` does.
    let include_wins = call(&app, "/wp-json/wp/v2/categories?include=1&exclude=1", None).await;
    assert_eq!(ids(&include_wins.2), vec![1]);

    let slug = call(&app, "/wp-json/wp/v2/categories?slug=News,releases", None).await;
    assert_eq!(ids(&slug.2), vec![2, 4]);

    let hidden = call(&app, "/wp-json/wp/v2/categories?hide_empty=true", None).await;
    assert_eq!(ids(&hidden.2), vec![3, 2, 4]);
    assert_eq!(hidden.1.get("x-wp-total").map(String::as_str), Some("3"));

    let parent = call(&app, "/wp-json/wp/v2/categories?parent=0", None).await;
    assert_eq!(parent.1.get("x-wp-total").map(String::as_str), Some("4"));
    let childless = call(&app, "/wp-json/wp/v2/categories?parent=2", None).await;
    assert_eq!(childless.0, 200);
    assert_eq!(childless.2, json!([]));
    assert_eq!(childless.1.get("x-wp-total").map(String::as_str), Some("0"));

    let post = call(&app, "/wp-json/wp/v2/categories?post=1", None).await;
    assert_eq!(ids(&post.2), vec![2]);
    assert_eq!(post.2[0]["count"], 8);
    assert_eq!(post.2[0]["link"], "http://wp.test/category/news/");
    let tagged = call(&app, "/wp-json/wp/v2/tags?post=1", None).await;
    assert_eq!(ids(&tagged.2), vec![5]);
    assert_eq!(tagged.2[0]["taxonomy"], "post_tag");
    assert!(tagged.2[0].get("parent").is_none());

    let zero = call(&app, "/wp-json/wp/v2/tags?post=0", None).await;
    assert_eq!(zero.1.get("x-wp-total").map(String::as_str), Some("5"));

    let missing_post = call(&app, "/wp-json/wp/v2/categories?post=999999", None).await;
    assert_eq!(missing_post.0, 400);
    assert_eq!(missing_post.2["code"], "rest_post_invalid_id");
    assert_eq!(missing_post.2["data"]["status"], 400);
    assert!(!missing_post.1.contains_key("allow"));

    let page = call(&app, "/wp-json/wp/v2/categories?post=26", None).await;
    assert_eq!(page.0, 401);
    assert_eq!(page.2["code"], "rest_forbidden_context");
    assert_eq!(
        page.2["message"],
        "Sorry, you are not allowed to view terms for this post."
    );

    let draft = call(&app, "/wp-json/wp/v2/tags?post=24", None).await;
    assert_eq!(draft.0, 401);
    assert_eq!(draft.2["code"], "rest_forbidden_context");

    let negative = call(&app, "/wp-json/wp/v2/categories?post=-1", None).await;
    assert_eq!(negative.0, 400);
    assert_eq!(negative.2["code"], "rest_post_invalid_id");

    let paged = call(&app, "/wp-json/wp/v2/categories?per_page=2&page=2", None).await;
    assert_eq!(paged.0, 200);
    assert_eq!(ids(&paged.2), vec![4, 1]);
    assert_eq!(paged.1.get("x-wp-total").map(String::as_str), Some("4"));
    assert_eq!(
        paged.1.get("x-wp-totalpages").map(String::as_str),
        Some("2")
    );
    assert_eq!(
        paged.1.get("link").map(String::as_str),
        Some("<http://wp.test/wp-json/wp/v2/categories?per_page=2&page=1>; rel=\"prev\"")
    );

    let past = call(&app, "/wp-json/wp/v2/categories?page=999", None).await;
    assert_eq!(past.0, 200);
    assert_eq!(past.2, json!([]));
    assert_eq!(past.1.get("x-wp-total").map(String::as_str), Some("4"));
    assert_eq!(
        past.1.get("link").map(String::as_str),
        Some("<http://wp.test/wp-json/wp/v2/categories?page=1>; rel=\"prev\"")
    );

    let offset = call(
        &app,
        "/wp-json/wp/v2/tags?offset=2&per_page=2&orderby=name&order=asc",
        None,
    )
    .await;
    assert_eq!(ids(&offset.2), vec![8, 6]);
    assert_eq!(offset.1.get("x-wp-total").map(String::as_str), Some("5"));
    assert_eq!(
        offset.1.get("link").map(String::as_str),
        Some(
            "<http://wp.test/wp-json/wp/v2/tags?offset=2&per_page=2&orderby=name&order=asc&page=1>; rel=\"prev\", <http://wp.test/wp-json/wp/v2/tags?offset=2&per_page=2&orderby=name&order=asc&page=3>; rel=\"next\""
        )
    );

    let by_slug = call(&app, "/wp-json/wp/v2/tags?orderby=slug&order=desc", None).await;
    assert_eq!(ids(&by_slug.2), vec![5, 6, 8, 9, 7]);

    let counts = call(&app, "/wp-json/wp/v2/tags?orderby=count&order=desc", None).await;
    let count_values: Vec<i64> = counts
        .2
        .as_array()
        .expect("tags")
        .iter()
        .map(|term| term["count"].as_i64().expect("count"))
        .collect();
    assert_eq!(count_values, vec![5, 5, 4, 4, 4]);

    let embed = call(&app, "/wp-json/wp/v2/categories/3?context=embed", None).await;
    assert_eq!(embed.0, 200);
    assert!(embed.2.get("count").is_none());
    assert!(embed.2.get("parent").is_none());
    assert!(embed.2.get("description").is_none());
    assert!(embed.2.get("meta").is_none());
    assert_eq!(embed.2["name"], "Guides");
    assert!(embed.2.get("_links").is_some());

    let fields = call(&app, "/wp-json/wp/v2/categories/3?_fields=id,name", None).await;
    assert_eq!(fields.2, json!({ "id": 3, "name": "Guides" }));

    let edit_item = call(&app, "/wp-json/wp/v2/tags/5?context=edit", None).await;
    assert_eq!(edit_item.0, 401);
    assert_eq!(
        edit_item.2["message"],
        "Sorry, you are not allowed to edit this term."
    );

    let editor = call(
        &app,
        "/wp-json/wp/v2/categories",
        Some("Basic ZWRpdG9yOkZpeHR1cmVBcHBQYXNzd29yZDAwMDE="),
    )
    .await;
    assert_eq!(editor.0, 200);
    assert_eq!(editor.1.get("allow").map(String::as_str), Some("GET, POST"));
    assert_eq!(
        editor.2[0]["_links"]["self"][0]["targetHints"]["allow"],
        json!(["GET", "POST", "PUT", "PATCH", "DELETE"])
    );

    let editor_tags = call(
        &app,
        "/wp-json/wp/v2/tags",
        Some("Basic ZWRpdG9yOkZpeHR1cmVBcHBQYXNzd29yZDAwMDE="),
    )
    .await;
    assert_eq!(
        editor_tags.1.get("allow").map(String::as_str),
        Some("GET, POST")
    );

    let editor_auth = "Basic ZWRpdG9yOkZpeHR1cmVBcHBQYXNzd29yZDAwMDE=";
    let editor_invalid_post = call(
        &app,
        "/wp-json/wp/v2/categories?post=999999",
        Some(editor_auth),
    )
    .await;
    assert_eq!(editor_invalid_post.0, 400);
    assert_eq!(editor_invalid_post.2["code"], "rest_post_invalid_id");
    assert_eq!(
        editor_invalid_post.1.get("allow").map(String::as_str),
        Some("POST")
    );

    let editor_bad_page = call(
        &app,
        "/wp-json/wp/v2/tags?context=edit&page=0",
        Some(editor_auth),
    )
    .await;
    assert_eq!(editor_bad_page.0, 400);
    assert_eq!(
        editor_bad_page.1.get("allow").map(String::as_str),
        Some("GET, POST")
    );

    let bad_context = call(&app, "/wp-json/wp/v2/categories/3?context=nope", None).await;
    assert_eq!(bad_context.0, 400);
    assert_eq!(bad_context.1.get("allow").map(String::as_str), Some("GET"));

    let missing_context = call(&app, "/wp-json/wp/v2/tags/999999?context=nope", None).await;
    assert_eq!(missing_context.0, 400);
    assert!(!missing_context.1.contains_key("allow"));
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
        .map(|term| term["id"].as_i64().expect("id"))
        .collect()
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
