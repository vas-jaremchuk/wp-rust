//! Application-password authentication, `GET /wp/v2/users/me`, and edit context.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use base64::Engine as _;
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;
use wp_core::php::{PhpKey, PhpValue, maybe_unserialize};
use wp_server::AppState;

const PASSWORD: &str = "FixtureAppPassword0001";
const APP_META: &str = "a:1:{i:0;a:7:{s:4:\"uuid\";s:36:\"00000000-0000-4000-8000-000000000002\";s:6:\"app_id\";s:0:\"\";s:4:\"name\";s:7:\"fixture\";s:8:\"password\";s:49:\"$generic$Wl_DY2Tul53WoUWEPMXeKqP47hWuYbDYPi8MkyeE\";s:7:\"created\";i:1705312800;s:9:\"last_used\";N;s:7:\"last_ip\";N;}}";

#[tokio::test]
async fn application_passwords_and_edit_context() {
    let Some(db) = wp_db::testing::fixture("wp_").await else {
        return;
    };
    db.set_user_meta(4, "_application_passwords", APP_META)
        .await
        .expect("subscriber application password");
    let site = wp_server::load_site(&db).await.expect("site options");
    let app = wp_server::app(AppState {
        site: wp_server::SiteHandle::new(site),
        db: Some(db.clone()),
        ..AppState::default()
    });

    let unknown = call(&app, "/wp-json/wp/v2/users/me", Some(&basic("nobody", "x"))).await;
    assert_eq!(unknown.0, 401);
    assert_eq!(unknown.2["code"], "invalid_username");
    assert_eq!(
        unknown.2["message"],
        " Error: Unknown username. Check again or try your email address."
    );
    assert_eq!(unknown.2["data"]["status"], serde_json::json!(401));
    assert!(!unknown.1.contains_key("allow"));

    let email = call(
        &app,
        "/wp-json/wp/v2/users/me",
        Some(&basic("nobody@wp.test", "x")),
    )
    .await;
    assert_eq!(email.0, 401);
    assert_eq!(email.2["code"], "invalid_email");
    assert_eq!(
        email.2["message"],
        " Error: Unknown email address. Check again or try your username."
    );

    let wrong = call(
        &app,
        "/wp-json/wp/v2/users/me",
        Some(&basic("editor", "wrong-password")),
    )
    .await;
    assert_eq!(wrong.0, 401);
    assert_eq!(wrong.2["code"], "incorrect_password");
    assert_eq!(
        wrong.2["message"],
        "The provided password is an invalid application password."
    );

    let editor = basic("editor", PASSWORD);
    let spaced = basic("editor", "Fixture App-Password 0001");
    let by_email = basic("editor@wp.test", PASSWORD);

    let me = call(&app, "/wp-json/wp/v2/users/me", Some(&editor)).await;
    assert_eq!(me.0, 200);
    assert_eq!(
        me.1.get("allow").map(String::as_str),
        Some("GET, POST, PUT, PATCH")
    );
    assert!(me.2.get("email").is_none(), "view context hides email");
    assert_eq!(me.2["slug"], "editor");
    assert_eq!(me.2["name"], "Fixture Editor");

    let same = call(&app, "/wp-json/wp/v2/users/3", Some(&editor)).await;
    assert_eq!(me.2, same.2);

    let via_email = call(&app, "/wp-json/wp/v2/users/me", Some(&by_email)).await;
    assert_eq!(via_email.0, 200);
    assert_eq!(via_email.2["id"], serde_json::json!(3));

    let via_spaces = call(&app, "/wp-json/wp/v2/users/me", Some(&spaced)).await;
    assert_eq!(via_spaces.0, 200);

    let edit = call(&app, "/wp-json/wp/v2/users/me?context=edit", Some(&editor)).await;
    assert_eq!(edit.0, 200);
    assert_eq!(edit.2["username"], "editor");
    assert_eq!(edit.2["email"], "editor@wp.test");
    assert_eq!(edit.2["first_name"], "Fixture");
    assert_eq!(edit.2["last_name"], "Editor");
    assert_eq!(edit.2["nickname"], "Fixture Editor");
    assert_eq!(edit.2["locale"], "en_US");
    assert_eq!(edit.2["registered_date"], "2024-01-01T00:00:00+00:00");
    assert_eq!(edit.2["roles"], serde_json::json!(["editor"]));
    assert_eq!(edit.2["extra_capabilities"]["editor"], Value::Bool(true));
    assert_eq!(edit.2["capabilities"]["edit_posts"], Value::Bool(true));
    assert_eq!(
        edit.2["capabilities"]["edit_others_posts"],
        Value::Bool(true)
    );
    assert_eq!(edit.2["capabilities"]["edit_pages"], Value::Bool(true));
    assert_eq!(edit.2["capabilities"]["list_users"], Value::Null);

    let stored = db
        .user_meta(3, "_application_passwords")
        .await
        .expect("read passwords")
        .expect("editor application password");
    let PhpValue::Array(items) = maybe_unserialize(stored.as_bytes()) else {
        panic!("application passwords");
    };
    let PhpValue::Array(fields) = &items[0].1 else {
        panic!("password record");
    };
    assert!(matches!(field(fields, "last_used"), Some(PhpValue::Int(_))));
    assert!(matches!(
        field(fields, "last_ip"),
        Some(PhpValue::Null) | Some(PhpValue::String(_))
    ));
    assert_eq!(
        field_str(fields, "password").as_deref(),
        Some("$generic$Wl_DY2Tul53WoUWEPMXeKqP47hWuYbDYPi8MkyeE")
    );

    let subscriber = basic("subscriber", PASSWORD);
    let posts = call(&app, "/wp-json/wp/v2/posts?context=edit", Some(&subscriber)).await;
    assert_eq!(posts.0, 403);
    assert_eq!(posts.2["code"], "rest_forbidden_context");
    assert_eq!(
        posts.2["message"],
        "Sorry, you are not allowed to edit posts in this post type."
    );

    let pages = call(&app, "/wp-json/wp/v2/pages?context=edit", Some(&subscriber)).await;
    assert_eq!(pages.0, 403);
    assert_eq!(pages.2["code"], "rest_forbidden_context");

    let drafts = call(&app, "/wp-json/wp/v2/posts?status=draft", Some(&subscriber)).await;
    assert_eq!(drafts.0, 400);
    assert_eq!(
        drafts.2["data"]["details"]["status"]["data"]["status"],
        serde_json::json!(403)
    );

    let own_draft = call(&app, "/wp-json/wp/v2/posts/25?context=edit", Some(&editor)).await;
    assert_eq!(own_draft.0, 200);
    assert_eq!(own_draft.2["status"], "draft");
    assert_eq!(own_draft.2["title"]["raw"], "Post 25 draft");
    assert_eq!(own_draft.2["content"]["raw"], "Fixture body for post 25.");
    assert_eq!(
        own_draft.2["content"]["block_version"],
        serde_json::json!(0)
    );
    assert_eq!(own_draft.2["excerpt"]["raw"], "");
    assert_eq!(own_draft.2["password"], "");
    assert_eq!(
        own_draft.2["permalink_template"],
        "http://wp.test/%postname%/"
    );
    assert_eq!(own_draft.2["generated_slug"], "post-25-draft");

    let page = call(&app, "/wp-json/wp/v2/pages/27?context=edit", Some(&editor)).await;
    assert_eq!(page.0, 200);
    assert_eq!(
        page.2["permalink_template"],
        "http://wp.test/handbook/%pagename%/"
    );
    assert_eq!(page.2["generated_slug"], "installation");
    assert_eq!(page.2["title"]["raw"], "Installation");

    let me_edit = call(
        &app,
        "/wp-json/wp/v2/users/me?context=edit",
        Some(&subscriber),
    )
    .await;
    assert_eq!(me_edit.0, 200);
    assert_eq!(me_edit.2["username"], "subscriber");
    assert_eq!(me_edit.2["roles"], serde_json::json!(["subscriber"]));
    assert_eq!(me_edit.2["capabilities"]["read"], Value::Bool(true));
    assert_eq!(me_edit.2["capabilities"]["edit_posts"], Value::Null);

    let empty_login = call(&app, "/wp-json/wp/v2/users/me", Some(&basic("", "x"))).await;
    assert_eq!(empty_login.0, 401);
    assert_eq!(empty_login.2["code"], "invalid_username");

    // `list_users` without `edit_users` may open context=edit, then each row
    // still needs `edit_user`. Other accounts stay out of the body.
    let caps_key = "wp_capabilities";
    let original_caps = db
        .user_meta(4, caps_key)
        .await
        .expect("read caps")
        .expect("subscriber caps");
    db.set_user_meta(
        4,
        caps_key,
        "a:2:{s:10:\"subscriber\";b:1;s:10:\"list_users\";b:1;}",
    )
    .await
    .expect("grant list_users");
    let listed = call(
        &app,
        "/wp-json/wp/v2/users?context=edit&per_page=100",
        Some(&subscriber),
    )
    .await;
    db.set_user_meta(4, caps_key, &original_caps)
        .await
        .expect("restore caps");
    assert_eq!(listed.0, 200);
    assert_eq!(listed.1.get("x-wp-total").map(String::as_str), Some("4"));
    let ids: Vec<i64> = listed
        .2
        .as_array()
        .expect("users")
        .iter()
        .map(|user| user["id"].as_i64().expect("id"))
        .collect();
    assert_eq!(ids, vec![4]);
    assert_eq!(listed.2[0]["email"], "subscriber@wp.test");
    assert_eq!(listed.2[0]["username"], "subscriber");
}

fn basic(user: &str, password: &str) -> String {
    let token = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
    format!("Basic {token}")
}

fn field<'a>(fields: &'a [(PhpKey, PhpValue)], name: &str) -> Option<&'a PhpValue> {
    fields.iter().find_map(|(key, value)| {
        let PhpKey::String(bytes) = key else {
            return None;
        };
        (bytes.as_slice() == name.as_bytes()).then_some(value)
    })
}

fn field_str(fields: &[(PhpKey, PhpValue)], name: &str) -> Option<String> {
    let PhpValue::String(bytes) = field(fields, name)? else {
        return None;
    };
    String::from_utf8(bytes.clone()).ok()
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
    let body =
        serde_json::from_slice(&bytes).unwrap_or_else(|err| panic!("{path} is not JSON: {err}"));
    assert_ne!(status, StatusCode::INTERNAL_SERVER_ERROR, "{path}: {body}");
    (status.as_u16(), headers, body)
}
