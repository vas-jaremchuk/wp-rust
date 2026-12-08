//! `GET /wp/v2/users` against the WordPress 6.8 fixtures.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use wp_server::AppState;

const EDITOR: &str = "Basic ZWRpdG9yOkZpeHR1cmVBcHBQYXNzd29yZDAwMDE=";

#[tokio::test]
async fn parameter_errors_match_wordpress_bodies() {
    let app = wp_server::app(AppState::default());

    let page = call(&app, "/wp-json/wp/v2/users?page=0", None).await;
    assert_eq!(page.0, 400);
    assert_eq!(page.2["code"], "rest_invalid_param");
    assert_eq!(page.2["message"], "Invalid parameter(s): page");
    assert_eq!(
        page.2["data"]["params"]["page"],
        "page must be greater than or equal to 1"
    );
    assert_eq!(page.1.get("allow").map(String::as_str), Some("GET"));

    let orderby = call(&app, "/wp-json/wp/v2/users?orderby=title", None).await;
    assert_eq!(orderby.0, 400);
    let message = orderby.2["data"]["params"]["orderby"]
        .as_str()
        .expect("orderby message");
    assert!(message.contains("registered_date"), "{message}");
    assert!(message.contains("include_slugs"), "{message}");

    let edit = call(&app, "/wp-json/wp/v2/users?context=edit", None).await;
    assert_eq!(edit.0, 401);
    assert_eq!(edit.2["code"], "rest_forbidden_context");
    assert_eq!(
        edit.2["message"],
        "Sorry, you are not allowed to edit users."
    );
    assert!(!edit.1.contains_key("allow"));

    let edit_page = call(&app, "/wp-json/wp/v2/users?context=edit&page=0", None).await;
    assert_eq!(edit_page.0, 400);
    assert!(!edit_page.1.contains_key("allow"));

    let role = call(&app, "/wp-json/wp/v2/users?roles=subscriber", None).await;
    assert_eq!(role.0, 401);
    assert_eq!(role.2["code"], "rest_user_cannot_view");
    assert_eq!(
        role.2["message"],
        "Sorry, you are not allowed to filter users by role."
    );

    let capability = call(&app, "/wp-json/wp/v2/users?capabilities=list_users", None).await;
    assert_eq!(capability.0, 401);
    assert_eq!(
        capability.2["message"],
        "Sorry, you are not allowed to filter users by capability."
    );

    let email_order = call(&app, "/wp-json/wp/v2/users?orderby=email", None).await;
    assert_eq!(email_order.0, 401);
    assert_eq!(email_order.2["code"], "rest_forbidden_orderby");
    assert_eq!(
        email_order.2["message"],
        "Sorry, you are not allowed to order users by this parameter."
    );
    assert!(!email_order.1.contains_key("allow"));

    let who = call(&app, "/wp-json/wp/v2/users?who=authors", None).await;
    assert_eq!(who.0, 401);
    assert_eq!(who.2["code"], "rest_forbidden_who");
    assert_eq!(
        who.2["message"],
        "Sorry, you are not allowed to query users by this parameter."
    );

    let missing = call(&app, "/wp-json/wp/v2/users/0", None).await;
    assert_eq!(missing.0, 404);
    assert_eq!(missing.2["code"], "rest_user_invalid_id");
    assert_eq!(missing.2["message"], "Invalid user ID.");
    assert!(!missing.1.contains_key("allow"));

    let me = call(&app, "/wp-json/wp/v2/users/me", None).await;
    assert_eq!(me.0, 401);
    assert_eq!(me.2["code"], "rest_not_logged_in");
    assert_eq!(me.2["message"], "You are not currently logged in.");
    assert_eq!(me.1.get("allow").map(String::as_str), Some("GET"));

    let unrouted = call(&app, "/wp-json/wp/v2/users/nope", None).await;
    assert_eq!(unrouted.0, 404);
    assert_eq!(unrouted.2["code"], "rest_no_route");
}

#[tokio::test]
async fn users_against_the_fixture() {
    let Some(app) = fixture_app().await else {
        return;
    };
    users_match_the_golden_response(&app).await;
    anonymous_view_hides_users_without_published_posts(&app).await;
    collection_filters_follow_wordpress(&app).await;
    editor_sees_the_published_authors_and_can_edit_self(&app).await;
}

async fn users_match_the_golden_response(app: &axum::Router) {
    let (status, headers, body) = call(app, "/wp-json/wp/v2/users", None).await;
    let golden = golden("users");
    assert_eq!(status, 200);
    let expected_headers = golden["headers"].as_object().expect("headers");
    for (header, value) in expected_headers {
        let actual = headers
            .get(&header.to_ascii_lowercase())
            .unwrap_or_else(|| panic!("missing header {header}"));
        assert_eq!(actual, value.as_str().expect("header string"), "{header}");
    }
    assert_json_eq(&body, &golden["body"], "users");
    let encoded = body.to_string();
    assert!(
        !encoded.contains('@'),
        "view context leaked an email address"
    );
    assert!(body[0].get("email").is_none());
    assert!(body[0].get("username").is_none());
    assert!(body[0].get("roles").is_none());
    assert!(!encoded.contains("subscriber"));

    let admin = &golden["body"][0];
    let (status, headers, body) = call(app, "/wp-json/wp/v2/users/1", None).await;
    assert_eq!(status, 200);
    assert_eq!(headers.get("allow").map(String::as_str), Some("GET"));
    assert_eq!(
        headers.get("link").map(String::as_str),
        golden["headers"]["Link"].as_str()
    );
    assert!(!headers.contains_key("x-wp-total"));
    assert_json_eq(&body, admin, "user 1");

    let slash = call(app, "/wp-json/wp/v2/users/1/", None).await;
    assert_json_eq(&slash.2, admin, "user 1 slash");

    let route = call(app, "/?rest_route=/wp/v2/users", None).await;
    assert_eq!(route.0, 200);
    assert_json_eq(&route.2, &golden["body"], "rest_route users");
}

async fn anonymous_view_hides_users_without_published_posts(app: &axum::Router) {
    let hidden = call(app, "/wp-json/wp/v2/users/4", None).await;
    assert_eq!(hidden.0, 401);
    assert_eq!(hidden.2["code"], "rest_user_cannot_view");
    assert_eq!(
        hidden.2["message"],
        "Sorry, you are not allowed to list users."
    );
    assert!(!hidden.1.contains_key("allow"));

    let missing = call(app, "/wp-json/wp/v2/users/99", None).await;
    assert_eq!(missing.0, 404);
    assert_eq!(missing.2["code"], "rest_user_invalid_id");

    let edit = call(app, "/wp-json/wp/v2/users/1?context=edit", None).await;
    assert_eq!(edit.0, 401);
    assert_eq!(edit.2["code"], "rest_forbidden_context");
    assert_eq!(
        edit.2["message"],
        "Sorry, you are not allowed to edit this user."
    );

    let included = call(app, "/wp-json/wp/v2/users?include=4", None).await;
    assert_eq!(included.0, 200);
    assert_eq!(included.2, json!([]));
    assert_eq!(included.1.get("x-wp-total").map(String::as_str), Some("0"));

    let by_login = call(app, "/wp-json/wp/v2/users?search=subscriber", None).await;
    assert_eq!(by_login.2, json!([]));
    let by_email = call(app, "/wp-json/wp/v2/users?search=subscriber@wp.test", None).await;
    assert_eq!(
        by_email.2,
        json!([]),
        "anonymous search does not look at email"
    );
    let by_name = call(app, "/wp-json/wp/v2/users?search=Fixture", None).await;
    assert_eq!(ids(&by_name.2), vec![2, 3]);

    let pages = call(app, "/wp-json/wp/v2/users?has_published_posts=page", None).await;
    assert_eq!(ids(&pages.2), vec![1, 2]);
    let attachments = call(
        app,
        "/wp-json/wp/v2/users?has_published_posts=attachment",
        None,
    )
    .await;
    assert_eq!(attachments.2, json!([]));
}

async fn collection_filters_follow_wordpress(app: &axum::Router) {
    let by_id = call(app, "/wp-json/wp/v2/users?orderby=id&order=desc", None).await;
    assert_eq!(ids(&by_id.2), vec![3, 2, 1]);

    let included = call(
        app,
        "/wp-json/wp/v2/users?include=3,1&orderby=include",
        None,
    )
    .await;
    assert_eq!(ids(&included.2), vec![3, 1]);

    let excluded = call(app, "/wp-json/wp/v2/users?exclude=1", None).await;
    assert_eq!(ids(&excluded.2), vec![2, 3]);
    assert_eq!(excluded.1.get("x-wp-total").map(String::as_str), Some("2"));

    let slug = call(app, "/wp-json/wp/v2/users?slug=editor", None).await;
    assert_eq!(ids(&slug.2), vec![3]);
    assert_eq!(slug.2[0]["link"], "http://wp.test/author/editor/");

    // `WP_User_Query` ignores `exclude` when `include` is set, and `absint`s ids.
    let kept = call(app, "/wp-json/wp/v2/users?include=1&exclude=1", None).await;
    assert_eq!(ids(&kept.2), vec![1]);
    let negative = call(app, "/wp-json/wp/v2/users?include=-1", None).await;
    assert_eq!(ids(&negative.2), vec![1]);

    // `orderby=include_slugs` is `FIELD(user_nicename, …)` with no ASC/DESC.
    let slugs = call(
        app,
        "/wp-json/wp/v2/users?slug=editor,author&orderby=include_slugs&order=desc",
        None,
    )
    .await;
    assert_eq!(ids(&slugs.2), vec![3, 2]);

    let page = call(app, "/wp-json/wp/v2/users?per_page=2&page=2", None).await;
    assert_eq!(ids(&page.2), vec![3]);
    assert_eq!(page.1.get("x-wp-total").map(String::as_str), Some("3"));
    assert_eq!(page.1.get("x-wp-totalpages").map(String::as_str), Some("2"));
    assert_eq!(
        page.1.get("link").map(String::as_str),
        Some("<http://wp.test/wp-json/wp/v2/users?per_page=2&page=1>; rel=\"prev\"")
    );

    let past = call(app, "/wp-json/wp/v2/users?per_page=2&page=3", None).await;
    assert_eq!(past.0, 200);
    assert_eq!(past.2, json!([]));
    assert_eq!(past.1.get("x-wp-total").map(String::as_str), Some("3"));

    let embed = call(app, "/wp-json/wp/v2/users/2?context=embed", None).await;
    assert_eq!(embed.0, 200);
    assert!(embed.2.get("meta").is_none());
    assert_eq!(embed.2["description"], "Writes fixture posts.");
    assert!(embed.2.get("avatar_urls").is_some());
    assert!(embed.2.get("_links").is_some());

    let fields = call(app, "/wp-json/wp/v2/users/2?_fields=id,slug", None).await;
    assert_eq!(fields.2, json!({ "id": 2, "slug": "author" }));

    let bad_context = call(app, "/wp-json/wp/v2/users/2?context=nope", None).await;
    assert_eq!(bad_context.0, 400);
    assert_eq!(bad_context.1.get("allow").map(String::as_str), Some("GET"));
}

async fn editor_sees_the_published_authors_and_can_edit_self(app: &axum::Router) {
    let list = call(app, "/wp-json/wp/v2/users", Some(EDITOR)).await;
    assert_eq!(list.0, 200);
    assert_eq!(ids(&list.2), vec![1, 2, 3]);
    assert_eq!(list.1.get("allow").map(String::as_str), Some("GET"));
    assert_eq!(
        list.2[0]["_links"]["self"][0]["targetHints"]["allow"],
        json!(["GET"])
    );
    assert_eq!(
        list.2[2]["_links"]["self"][0]["targetHints"]["allow"],
        json!(["GET", "POST", "PUT", "PATCH"])
    );
    assert!(list.2[2].get("email").is_none());

    let himself = call(app, "/wp-json/wp/v2/users/3", Some(EDITOR)).await;
    assert_eq!(himself.0, 200);
    assert_eq!(
        himself.1.get("allow").map(String::as_str),
        Some("GET, POST, PUT, PATCH")
    );

    let subscriber = call(app, "/wp-json/wp/v2/users/4", Some(EDITOR)).await;
    assert_eq!(subscriber.0, 403);
    assert_eq!(subscriber.2["code"], "rest_user_cannot_view");

    let authors = call(app, "/wp-json/wp/v2/users?who=authors", Some(EDITOR)).await;
    assert_eq!(authors.0, 200);
    assert_eq!(ids(&authors.2), vec![1, 2, 3]);

    let edit = call(app, "/wp-json/wp/v2/users?context=edit", Some(EDITOR)).await;
    assert_eq!(edit.0, 403);
    assert_eq!(edit.2["code"], "rest_forbidden_context");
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
        .map(|user| user["id"].as_i64().expect("id"))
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
