//! Create, update, and delete for categories and tags.
//!
//! Deleting a category reassigns its posts to the default category.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use wp_server::AppState;

const APP_META: &str = "a:1:{i:0;a:7:{s:4:\"uuid\";s:36:\"00000000-0000-4000-8000-000000000002\";s:6:\"app_id\";s:0:\"\";s:4:\"name\";s:7:\"fixture\";s:8:\"password\";s:49:\"$generic$Wl_DY2Tul53WoUWEPMXeKqP47hWuYbDYPi8MkyeE\";s:7:\"created\";i:1705312800;s:9:\"last_used\";N;s:7:\"last_ip\";N;}}";

#[tokio::test]
async fn anonymous_term_writes_are_rejected() {
    let app = wp_server::app(AppState::default());
    let created = call(&app, "POST", "/wp-json/wp/v2/categories", &json!({}), None).await;
    assert_eq!(created.0, 401);
    assert_eq!(created.2["code"], "rest_cannot_create");
    assert_eq!(created.1.get("allow").map(String::as_str), Some("GET"));

    let deleted = call(
        &app,
        "DELETE",
        "/wp-json/wp/v2/tags/1?force=true",
        &Value::Null,
        None,
    )
    .await;
    assert_eq!(deleted.0, 500);
    assert_eq!(deleted.2["code"], "rest_database_error");
}

#[tokio::test]
async fn term_writes_follow_wordpress() {
    let Some(db) = wp_db::testing::fixture("wp_").await else {
        return;
    };
    db.set_user_meta(2, "_application_passwords", APP_META)
        .await
        .expect("author password");
    db.set_user_meta(4, "_application_passwords", APP_META)
        .await
        .expect("subscriber password");
    let default_category = db
        .option("default_category")
        .await
        .expect("option")
        .unwrap_or_default()
        .trim()
        .parse::<i64>()
        .expect("default category id");
    let app = app_with(&db).await;
    let editor = Some(basic("editor", "FixtureAppPassword0001"));
    let author = Some(basic("author", "FixtureAppPassword0001"));
    let subscriber = Some(basic("subscriber", "FixtureAppPassword0001"));

    let anon_delete = call(
        &app,
        "DELETE",
        "/wp-json/wp/v2/tags/5?force=true",
        &Value::Null,
        None,
    )
    .await;
    assert_eq!(anon_delete.0, 401, "{}", anon_delete.2);
    assert_eq!(anon_delete.2["code"], "rest_cannot_delete");

    let subscriber_create = call(
        &app,
        "POST",
        "/wp-json/wp/v2/categories",
        &json!({ "name": "Nope" }),
        subscriber.as_deref(),
    )
    .await;
    assert_eq!(subscriber_create.0, 403, "{}", subscriber_create.2);
    assert_eq!(subscriber_create.2["code"], "rest_cannot_create");

    let author_category = call(
        &app,
        "POST",
        "/wp-json/wp/v2/categories",
        &json!({ "name": "Nope" }),
        author.as_deref(),
    )
    .await;
    assert_eq!(author_category.0, 403, "{}", author_category.2);

    let missing = call(
        &app,
        "POST",
        "/wp-json/wp/v2/categories",
        &json!({}),
        editor.as_deref(),
    )
    .await;
    assert_eq!(missing.0, 400);
    assert_eq!(missing.2["code"], "rest_missing_callback_param");
    assert_eq!(missing.2["data"]["params"], json!(["name"]));

    let author_tag = call(
        &app,
        "POST",
        "/wp-json/wp/v2/tags",
        &json!({ "name": "From Author" }),
        author.as_deref(),
    )
    .await;
    assert_eq!(author_tag.0, 201, "{}", author_tag.2);
    let author_tag_id = author_tag.2["id"].as_i64().expect("tag id");
    assert_eq!(author_tag.2["slug"], "from-author");
    let author_delete = call(
        &app,
        "DELETE",
        &format!("/wp-json/wp/v2/tags/{author_tag_id}?force=true"),
        &Value::Null,
        author.as_deref(),
    )
    .await;
    assert_eq!(author_delete.0, 403, "{}", author_delete.2);
    assert_eq!(author_delete.2["code"], "rest_cannot_delete");

    let trash = call(
        &app,
        "DELETE",
        &format!("/wp-json/wp/v2/tags/{author_tag_id}"),
        &Value::Null,
        editor.as_deref(),
    )
    .await;
    assert_eq!(trash.0, 501, "{}", trash.2);
    assert_eq!(trash.2["code"], "rest_trash_not_supported");
    assert!(
        trash
            .1
            .get("allow")
            .unwrap_or(&String::new())
            .contains("DELETE"),
        "allow {:?}",
        trash.1.get("allow")
    );

    let removed = call(
        &app,
        "DELETE",
        &format!("/wp-json/wp/v2/tags/{author_tag_id}?force=true"),
        &Value::Null,
        editor.as_deref(),
    )
    .await;
    assert_eq!(removed.0, 200, "{}", removed.2);
    assert_eq!(removed.2["deleted"], true);
    assert_eq!(removed.2["previous"]["id"], author_tag_id);
    let gone = call(
        &app,
        "GET",
        &format!("/wp-json/wp/v2/tags/{author_tag_id}"),
        &Value::Null,
        None,
    )
    .await;
    assert_eq!(gone.0, 404);

    let parent = call(
        &app,
        "POST",
        "/wp-json/wp/v2/categories",
        &json!({ "name": "Hello <b>Desk</b>", "description": "Parent desk" }),
        editor.as_deref(),
    )
    .await;
    assert_eq!(parent.0, 201, "{}", parent.2);
    assert_eq!(parent.2["name"], "Hello Desk");
    assert_eq!(parent.2["slug"], "hello-desk");
    assert_eq!(parent.2["parent"], 0);
    assert_eq!(parent.2["count"], 0);
    let parent_id = parent.2["id"].as_i64().expect("parent");
    let location = format!("http://wp.test/wp-json/wp/v2/categories/{parent_id}");
    assert_eq!(
        parent.1.get("location").map(String::as_str),
        Some(location.as_str())
    );

    let duplicate = call(
        &app,
        "POST",
        "/wp-json/wp/v2/categories",
        &json!({ "name": "Hello Desk" }),
        editor.as_deref(),
    )
    .await;
    assert_eq!(duplicate.0, 400, "{}", duplicate.2);
    assert_eq!(duplicate.2["code"], "term_exists");
    assert_eq!(duplicate.2["data"]["term_id"], parent_id);
    assert_eq!(
        duplicate.2["message"],
        "A term with the name provided already exists with this parent."
    );

    let aliased = call(
        &app,
        "POST",
        "/wp-json/wp/v2/categories",
        &json!({ "name": "Hello Desk", "slug": "desk-alias" }),
        editor.as_deref(),
    )
    .await;
    assert_eq!(aliased.0, 201, "{}", aliased.2);
    assert_eq!(aliased.2["slug"], "desk-alias");

    let blank = call(
        &app,
        "POST",
        "/wp-json/wp/v2/categories",
        &json!({ "name": "   " }),
        editor.as_deref(),
    )
    .await;
    assert_eq!(blank.0, 400, "{}", blank.2);
    assert_eq!(blank.2["code"], "empty_term_name");
    let nameless = call(
        &app,
        "POST",
        "/wp-json/wp/v2/categories",
        &json!({ "name": "<b></b>" }),
        editor.as_deref(),
    )
    .await;
    assert_eq!(nameless.0, 400, "{}", nameless.2);
    assert_eq!(nameless.2["code"], "invalid_term_name");

    let child = call(
        &app,
        "POST",
        "/wp-json/wp/v2/categories",
        &json!({ "name": "Field", "parent": parent_id, "slug": "Hello Desk" }),
        editor.as_deref(),
    )
    .await;
    assert_eq!(child.0, 201, "{}", child.2);
    let child_id = child.2["id"].as_i64().expect("child");
    assert_eq!(child.2["parent"], parent_id);
    assert_eq!(child.2["slug"], "hello-desk-2");

    let updated = call(
        &app,
        "POST",
        &format!("/wp-json/wp/v2/categories/{child_id}"),
        &json!({ "description": "Field notes" }),
        editor.as_deref(),
    )
    .await;
    assert_eq!(updated.0, 200, "{}", updated.2);
    assert_eq!(updated.2["description"], "Field notes");
    assert_eq!(updated.2["name"], "Field");

    let missing_parent = call(
        &app,
        "POST",
        "/wp-json/wp/v2/categories",
        &json!({ "name": "Orphan", "parent": 999999 }),
        editor.as_deref(),
    )
    .await;
    assert_eq!(missing_parent.0, 400);
    assert_eq!(missing_parent.2["code"], "rest_term_invalid");

    let tag_parent = call(
        &app,
        "POST",
        "/wp-json/wp/v2/tags",
        &json!({ "name": "Nested tag", "parent": 1 }),
        editor.as_deref(),
    )
    .await;
    assert_eq!(tag_parent.0, 400, "{}", tag_parent.2);
    assert_eq!(tag_parent.2["code"], "rest_taxonomy_not_hierarchical");

    let looped = call(
        &app,
        "PATCH",
        &format!("/wp-json/wp/v2/categories/{parent_id}"),
        &json!({ "parent": child_id }),
        editor.as_deref(),
    )
    .await;
    assert_eq!(looped.0, 200, "{}", looped.2);
    assert_eq!(looped.2["parent"], 0);

    let default_before = call(
        &app,
        "GET",
        &format!("/wp-json/wp/v2/categories/{default_category}"),
        &Value::Null,
        None,
    )
    .await;
    let count_before = default_before.2["count"].as_i64().expect("count");

    let assigned = call(
        &app,
        "POST",
        "/wp-json/wp/v2/categories",
        &json!({ "name": "Assignment" }),
        editor.as_deref(),
    )
    .await;
    assert_eq!(assigned.0, 201, "{}", assigned.2);
    let assigned_id = assigned.2["id"].as_i64().expect("assigned");
    let post = call(
        &app,
        "POST",
        "/wp-json/wp/v2/posts",
        &json!({
            "title": "Assigned for term delete",
            "status": "publish",
            "categories": [assigned_id]
        }),
        editor.as_deref(),
    )
    .await;
    assert_eq!(post.0, 201, "{}", post.2);
    let post_id = post.2["id"].as_i64().expect("post");
    assert_eq!(post.2["categories"], json!([assigned_id]));

    let deleted = call(
        &app,
        "DELETE",
        &format!("/wp-json/wp/v2/categories/{assigned_id}?force=true"),
        &Value::Null,
        editor.as_deref(),
    )
    .await;
    assert_eq!(deleted.0, 200, "{}", deleted.2);
    assert_eq!(deleted.2["deleted"], true);
    let after = call(
        &app,
        "GET",
        &format!("/wp-json/wp/v2/posts/{post_id}"),
        &Value::Null,
        editor.as_deref(),
    )
    .await;
    assert_eq!(after.0, 200, "{}", after.2);
    assert_eq!(after.2["categories"], json!([default_category]));
    let default_after = call(
        &app,
        "GET",
        &format!("/wp-json/wp/v2/categories/{default_category}"),
        &Value::Null,
        None,
    )
    .await;
    assert_eq!(default_after.2["count"].as_i64(), Some(count_before + 1));

    let kept = call(
        &app,
        "DELETE",
        &format!("/wp-json/wp/v2/categories/{default_category}?force=1"),
        &Value::Null,
        editor.as_deref(),
    )
    .await;
    assert_eq!(kept.0, 500, "{}", kept.2);
    assert_eq!(kept.2["code"], "rest_cannot_delete");
    assert_eq!(kept.2["message"], "The term cannot be deleted.");
    let still = call(
        &app,
        "GET",
        &format!("/wp-json/wp/v2/categories/{default_category}"),
        &Value::Null,
        None,
    )
    .await;
    assert_eq!(still.0, 200);

    let reparent = call(
        &app,
        "DELETE",
        &format!("/wp-json/wp/v2/categories/{parent_id}?force=true"),
        &Value::Null,
        editor.as_deref(),
    )
    .await;
    assert_eq!(reparent.0, 200, "{}", reparent.2);
    let moved = call(
        &app,
        "GET",
        &format!("/wp-json/wp/v2/categories/{child_id}"),
        &Value::Null,
        None,
    )
    .await;
    assert_eq!(moved.2["parent"], 0);

    let shared = call(
        &app,
        "POST",
        "/wp-json/wp/v2/tags",
        &json!({ "name": "Shared Tag" }),
        editor.as_deref(),
    )
    .await;
    assert_eq!(shared.0, 201, "{}", shared.2);
    let shared_id = shared.2["id"].as_i64().expect("shared tag");
    let shared_again = call(
        &app,
        "POST",
        "/wp-json/wp/v2/tags",
        &json!({ "name": "Shared Tag" }),
        editor.as_deref(),
    )
    .await;
    assert_eq!(shared_again.0, 400, "{}", shared_again.2);
    assert_eq!(shared_again.2["code"], "term_exists");
    assert_eq!(shared_again.2["data"]["term_id"], shared_id);
    assert_eq!(
        shared_again.2["message"],
        "A term with the name provided already exists in this taxonomy."
    );
    let shared_slug = call(
        &app,
        "POST",
        "/wp-json/wp/v2/tags",
        &json!({ "name": "Shared Tag", "slug": "shared-tag-other" }),
        editor.as_deref(),
    )
    .await;
    assert_eq!(shared_slug.0, 201, "{}", shared_slug.2);

    let slug_one = call(
        &app,
        "POST",
        "/wp-json/wp/v2/categories",
        &json!({ "name": "Slug One" }),
        editor.as_deref(),
    )
    .await;
    assert_eq!(slug_one.0, 201, "{}", slug_one.2);
    let slug_two = call(
        &app,
        "POST",
        "/wp-json/wp/v2/categories",
        &json!({ "name": "Slug Two" }),
        editor.as_deref(),
    )
    .await;
    assert_eq!(slug_two.0, 201, "{}", slug_two.2);
    let slug_two_id = slug_two.2["id"].as_i64().expect("slug two");
    let collided = call(
        &app,
        "POST",
        &format!("/wp-json/wp/v2/categories/{slug_two_id}"),
        &json!({ "slug": "slug-one" }),
        editor.as_deref(),
    )
    .await;
    assert_eq!(collided.0, 500, "{}", collided.2);
    assert_eq!(collided.2["code"], "duplicate_term_slug");
    assert_eq!(
        collided.2["message"],
        "The slug \u{201c}slug-one\u{201d} is already in use by another term."
    );

    let alpha = call(
        &app,
        "POST",
        "/wp-json/wp/v2/categories",
        &json!({ "name": "Alpha Keep" }),
        editor.as_deref(),
    )
    .await;
    assert_eq!(alpha.0, 201, "{}", alpha.2);
    let alpha_id = alpha.2["id"].as_i64().expect("alpha");
    let beta = call(
        &app,
        "POST",
        "/wp-json/wp/v2/categories",
        &json!({ "name": "Beta Drop" }),
        editor.as_deref(),
    )
    .await;
    assert_eq!(beta.0, 201, "{}", beta.2);
    let beta_id = beta.2["id"].as_i64().expect("beta");
    let both = call(
        &app,
        "POST",
        "/wp-json/wp/v2/posts",
        &json!({
            "title": "Two categories",
            "status": "publish",
            "categories": [alpha_id, beta_id]
        }),
        editor.as_deref(),
    )
    .await;
    assert_eq!(both.0, 201, "{}", both.2);
    let both_id = both.2["id"].as_i64().expect("both");
    assert_eq!(category_ids(&both.2), vec![alpha_id, beta_id]);
    let default_mid = call(
        &app,
        "GET",
        &format!("/wp-json/wp/v2/categories/{default_category}"),
        &Value::Null,
        None,
    )
    .await;
    let count_mid = default_mid.2["count"].as_i64().expect("count");
    let dropped = call(
        &app,
        "DELETE",
        &format!("/wp-json/wp/v2/categories/{beta_id}?force=true"),
        &Value::Null,
        editor.as_deref(),
    )
    .await;
    assert_eq!(dropped.0, 200, "{}", dropped.2);
    let kept_post = call(
        &app,
        "GET",
        &format!("/wp-json/wp/v2/posts/{both_id}"),
        &Value::Null,
        editor.as_deref(),
    )
    .await;
    assert_eq!(kept_post.0, 200, "{}", kept_post.2);
    assert_eq!(category_ids(&kept_post.2), vec![alpha_id]);
    let default_mid_after = call(
        &app,
        "GET",
        &format!("/wp-json/wp/v2/categories/{default_category}"),
        &Value::Null,
        None,
    )
    .await;
    assert_eq!(default_mid_after.2["count"].as_i64(), Some(count_mid));
}

fn category_ids(body: &Value) -> Vec<i64> {
    let mut ids = body["categories"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .filter_map(|item| item.as_i64())
        .collect::<Vec<_>>();
    ids.sort_unstable();
    ids
}

async fn app_with(db: &wp_db::Db) -> axum::Router {
    let site = wp_server::load_site(db).await.expect("site");
    wp_server::app(AppState {
        site: wp_server::SiteHandle::new(site),
        db: Some(db.clone()),
        ..AppState::default()
    })
}

fn basic(user: &str, password: &str) -> String {
    format!("Basic {}", STANDARD.encode(format!("{user}:{password}")))
}

async fn call(
    app: &axum::Router,
    method: &str,
    path: &str,
    body: &Value,
    authorization: Option<&str>,
) -> (u16, std::collections::BTreeMap<String, String>, Value) {
    let encoded = if body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(body).expect("json")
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
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    if status == StatusCode::INTERNAL_SERVER_ERROR
        && actual["code"] != "rest_cannot_delete"
        && actual["code"] != "rest_database_error"
        && actual["code"] != "duplicate_term_slug"
    {
        panic!("{method} {path}: {actual}");
    }
    (status.as_u16(), headers, actual)
}
