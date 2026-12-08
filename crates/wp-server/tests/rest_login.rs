//! Password login that creates an application password, and logout that deletes it.

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Request, StatusCode};
use base64::Engine as _;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::net::SocketAddr;
use tower::ServiceExt;
use wp_core::password;
use wp_core::php::{PhpKey, PhpValue, maybe_unserialize};
use wp_server::AppState;

const ORIGIN: &str = "http://localhost:5173";
const LOGIN_PASSWORD: &str = "password";

#[tokio::test]
async fn cors_echoes_only_the_configured_origin() {
    let app = wp_server::app(AppState {
        admin_origin: Some(ORIGIN.to_string()),
        ..AppState::default()
    });

    let preflight = call(
        &app,
        "OPTIONS",
        "/wp-json/wp-rust/v1/login",
        None,
        None,
        None,
        Some(ORIGIN),
    )
    .await;
    assert_eq!(preflight.0, StatusCode::NO_CONTENT);
    assert_eq!(header(&preflight.1, "access-control-allow-origin"), ORIGIN);
    assert_eq!(
        header(&preflight.1, "access-control-allow-credentials"),
        "true"
    );
    assert!(header(&preflight.1, "access-control-allow-headers").contains("Authorization"));
    assert!(header(&preflight.1, "access-control-allow-methods").contains("POST"));

    let index = call(&app, "GET", "/wp-json", None, None, None, Some(ORIGIN)).await;
    assert_eq!(index.0, StatusCode::OK);
    assert_eq!(header(&index.1, "access-control-allow-origin"), ORIGIN);
    assert_eq!(header(&index.1, "access-control-allow-credentials"), "true");
    assert!(header(&index.1, "access-control-expose-headers").contains("X-WP-Total"));

    let other = call(
        &app,
        "GET",
        "/wp-json",
        None,
        None,
        None,
        Some("http://evil.example"),
    )
    .await;
    assert_eq!(other.0, StatusCode::OK);
    assert!(other.1.get("access-control-allow-origin").is_none());

    let health = call(&app, "GET", "/healthz", None, None, None, Some(ORIGIN)).await;
    assert_eq!(health.0, StatusCode::OK);
    assert!(health.1.get("access-control-allow-origin").is_none());

    let secret = "cors-should-not-echo-this";
    let rejected = call(
        &app,
        "POST",
        "/wp-json/wp-rust/v1/login",
        Some(&json!({ "username": "admin", "password": secret })),
        None,
        Some([127, 0, 0, 1]),
        Some(ORIGIN),
    )
    .await;
    assert_eq!(rejected.0, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(rejected.2["code"], "rest_database_error");
    assert!(!rejected.2.to_string().contains(secret));
    assert_eq!(header(&rejected.1, "access-control-allow-origin"), ORIGIN);
}

#[tokio::test]
async fn login_issues_an_application_password() {
    let Some(db) = wp_db::testing::fixture("wpl_").await else {
        return;
    };
    wp_db::testing::align_user_prefix(&db)
        .await
        .expect("prefix user keys");
    wp_db::testing::set_option(&db, "using_application_passwords", "0")
        .await
        .expect("disable application passwords");
    let site = wp_server::load_site(&db).await.expect("site options");
    let app = wp_server::app(AppState {
        site: wp_server::SiteHandle::new(site),
        db: Some(db.clone()),
        admin_origin: Some(ORIGIN.to_string()),
        ..AppState::default()
    });
    let peer = [10, 1, 0, 1];

    let empty_user = post_login(&app, "  ", "secret", peer, None).await;
    assert_eq!(empty_user.0, StatusCode::BAD_REQUEST);
    assert_eq!(empty_user.2["code"], "empty_username");
    assert_eq!(
        empty_user.2["message"],
        "<strong>Error:</strong> The username field is empty."
    );

    let empty_password = post_login(&app, "admin", " \t", peer, None).await;
    assert_eq!(empty_password.0, StatusCode::BAD_REQUEST);
    assert_eq!(empty_password.2["code"], "empty_password");

    let unknown = post_login(
        &app,
        "nobody",
        "not-the-real-password",
        peer,
        Some("http://evil.example"),
    )
    .await;
    assert_eq!(unknown.0, StatusCode::UNAUTHORIZED);
    assert_eq!(unknown.2["code"], "invalid_username");
    assert_eq!(
        unknown.2["message"],
        "<strong>Error:</strong> The username <strong>nobody</strong> is not registered on this site. If you are unsure of your username, try your email address instead."
    );
    assert!(!unknown.2.to_string().contains("not-the-real-password"));
    assert!(unknown.1.get("access-control-allow-origin").is_none());

    let unknown_email = post_login(&app, "nobody@wp.test", "x", peer, None).await;
    assert_eq!(unknown_email.0, StatusCode::UNAUTHORIZED);
    assert_eq!(unknown_email.2["code"], "invalid_email");
    assert_eq!(
        unknown_email.2["message"],
        "Unknown email address. Check again or try your username."
    );

    let tagged_unknown = post_login(&app, "<b>nobody</b>", "x", peer, None).await;
    assert_eq!(tagged_unknown.0, StatusCode::UNAUTHORIZED);
    assert_eq!(tagged_unknown.2["code"], "invalid_username");
    assert_eq!(
        tagged_unknown.2["message"],
        "<strong>Error:</strong> The username <strong>nobody</strong> is not registered on this site. If you are unsure of your username, try your email address instead."
    );
    assert!(!tagged_unknown.2.to_string().contains("<b>"));

    let wrong_email = post_login(&app, "admin@wp.test", "not-the-real-password", peer, None).await;
    assert_eq!(wrong_email.0, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong_email.2["code"], "incorrect_password");
    assert!(
        wrong_email.2["message"]
            .as_str()
            .expect("message")
            .contains(
                "The password you entered for the email address <strong>admin@wp.test</strong> is incorrect."
            )
    );
    assert!(
        wrong_email.2["message"]
            .as_str()
            .expect("message")
            .contains("http://wp.test/wp-login.php?action=lostpassword")
    );

    let wrong = post_login(&app, "admin", "not-the-real-password", peer, None).await;
    assert_eq!(wrong.0, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong.2["code"], "incorrect_password");
    assert!(wrong.2["message"].as_str().expect("message").contains(
        "The password you entered for the username <strong>admin</strong> is incorrect."
    ));
    assert!(
        wrong.2["message"]
            .as_str()
            .expect("message")
            .contains("http://wp.test/wp-login.php?action=lostpassword")
    );
    assert!(!wrong.2.to_string().contains("not-the-real-password"));

    let admin = db
        .user_by_login("admin")
        .await
        .expect("lookup")
        .expect("admin");
    let created = post_login(&app, "admin", LOGIN_PASSWORD, peer, Some(ORIGIN)).await;
    assert_eq!(created.0, StatusCode::OK);
    assert_eq!(header(&created.1, "access-control-allow-origin"), ORIGIN);
    assert_eq!(
        header(&created.1, "access-control-allow-credentials"),
        "true"
    );
    assert_eq!(created.2["user"]["id"], json!(admin.id));
    assert_eq!(created.2["user"]["name"], "admin");
    assert_eq!(created.2["user"]["slug"], "admin");
    assert_eq!(created.2["user"]["roles"], json!(["administrator"]));
    assert_eq!(
        created.2["user"]["capabilities"]["manage_options"],
        Value::Bool(true)
    );
    assert_eq!(created.2["user"]["capabilities"]["read"], Value::Bool(true));
    let uuid = created.2["app_password"]["uuid"]
        .as_str()
        .expect("uuid")
        .to_string();
    let plain = created.2["app_password"]["password"]
        .as_str()
        .expect("password")
        .to_string();
    assert!(uuid_v4(&uuid), "{uuid}");
    assert!(
        plain.len() == 24 && plain.bytes().all(|byte| byte.is_ascii_alphanumeric()),
        "{plain}"
    );
    assert!(!created.2.to_string().contains("$generic$"));
    assert!(!created.2.to_string().contains("$wp$"));
    assert_eq!(
        db.option("using_application_passwords")
            .await
            .expect("option")
            .as_deref(),
        Some("1")
    );
    let stored = rows(
        &db.user_meta(admin.id, "_application_passwords")
            .await
            .expect("meta")
            .expect("passwords"),
    );
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].uuid, uuid);
    assert_eq!(stored[0].app_id, "");
    assert!(stored[0].name.starts_with("wp-rust admin "));
    assert_eq!(stored[0].name.len(), "wp-rust admin ".len() + 10);
    assert_eq!(stored[0].password, password::fast_hash(&plain));
    assert!(stored[0].last_used_null);
    assert!(stored[0].last_ip_null);
    assert!(!stored[0].password.contains(&plain));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs() as i64;
    assert!(
        (stored[0].created - now).abs() < 120,
        "{}",
        stored[0].created
    );

    let me = call(
        &app,
        "GET",
        "/wp-json/wp/v2/users/me?context=edit",
        None,
        Some(&basic("admin", &plain)),
        Some(peer),
        Some(ORIGIN),
    )
    .await;
    assert_eq!(me.0, StatusCode::OK);
    assert_eq!(me.2["username"], "admin");
    assert_eq!(me.2["email"], "admin@wp.test");
    assert_eq!(me.2["roles"], json!(["administrator"]));
    assert!(!me.2.to_string().contains(&plain));

    let by_email = post_login(&app, "admin@wp.test", LOGIN_PASSWORD, peer, None).await;
    assert_eq!(by_email.0, StatusCode::OK);
    let email_uuid = by_email.2["app_password"]["uuid"]
        .as_str()
        .expect("uuid")
        .to_string();
    let email_plain = by_email.2["app_password"]["password"]
        .as_str()
        .expect("password")
        .to_string();
    assert_ne!(email_uuid, uuid);
    assert_ne!(email_plain, plain);
    let both = rows(
        &db.user_meta(admin.id, "_application_passwords")
            .await
            .expect("meta")
            .expect("passwords"),
    );
    assert_eq!(both.len(), 2);
    assert_eq!(both[0].name, both[1].name);
    assert_eq!(both[1].uuid, email_uuid);
    assert_eq!(both[1].password, password::fast_hash(&email_plain));

    let subscriber_user = db
        .user_by_login("subscriber")
        .await
        .expect("lookup")
        .expect("subscriber");
    let subscriber = post_login(&app, "subscriber", LOGIN_PASSWORD, peer, None).await;
    assert_eq!(subscriber.0, StatusCode::OK);
    assert_eq!(subscriber.2["user"]["id"], json!(subscriber_user.id));
    assert_eq!(subscriber.2["user"]["name"], "Fixture Subscriber");
    assert_eq!(subscriber.2["user"]["slug"], "subscriber");
    assert_eq!(subscriber.2["user"]["roles"], json!(["subscriber"]));
    assert_eq!(
        subscriber.2["user"]["capabilities"]["read"],
        Value::Bool(true)
    );
    assert!(
        subscriber.2["user"]["capabilities"]
            .get("edit_posts")
            .is_none()
    );
    let subscriber_plain = subscriber.2["app_password"]["password"]
        .as_str()
        .expect("password")
        .to_string();
    let subscriber_uuid = subscriber.2["app_password"]["uuid"]
        .as_str()
        .expect("uuid")
        .to_string();
    let subscriber_me = call(
        &app,
        "GET",
        "/wp-json/wp/v2/users/me?context=edit",
        None,
        Some(&basic("subscriber", &subscriber_plain)),
        Some(peer),
        None,
    )
    .await;
    assert_eq!(subscriber_me.0, StatusCode::OK);
    assert_eq!(subscriber_me.2["username"], "subscriber");
    assert_eq!(subscriber_me.2["roles"], json!(["subscriber"]));
    let subscriber_posts = call(
        &app,
        "GET",
        "/wp-json/wp/v2/posts?context=edit",
        None,
        Some(&basic("subscriber", &subscriber_plain)),
        Some(peer),
        None,
    )
    .await;
    assert_eq!(subscriber_posts.0, StatusCode::FORBIDDEN);
    assert_eq!(subscriber_posts.2["code"], "rest_forbidden_context");

    let author = db
        .user_by_login("author")
        .await
        .expect("lookup")
        .expect("author");
    let caps_key = format!("{}capabilities", db.prefix());
    db.set_user_meta(author.id, &caps_key, "a:0:{}")
        .await
        .expect("drop caps");
    let refused = post_login(&app, "author", LOGIN_PASSWORD, peer, None).await;
    assert_eq!(refused.0, StatusCode::FORBIDDEN);
    assert_eq!(refused.2["code"], "wp_rust_cannot_read");
    assert!(!refused.2.to_string().contains(LOGIN_PASSWORD));
    assert!(
        db.user_meta(author.id, "_application_passwords")
            .await
            .expect("meta")
            .is_none()
    );

    let anon = call(
        &app,
        "POST",
        "/wp-json/wp-rust/v1/logout",
        Some(&json!({})),
        None,
        Some(peer),
        None,
    )
    .await;
    assert_eq!(anon.0, StatusCode::UNAUTHORIZED);
    assert_eq!(anon.2["code"], "rest_not_logged_in");

    let logged_out = call(
        &app,
        "POST",
        "/wp-json/wp-rust/v1/logout",
        Some(&json!({})),
        Some(&basic("admin", &plain)),
        Some(peer),
        None,
    )
    .await;
    assert_eq!(logged_out.0, StatusCode::OK);
    assert_eq!(logged_out.2["deleted"], Value::Bool(true));
    assert!(!logged_out.2.to_string().contains(&plain));
    let left = rows(
        &db.user_meta(admin.id, "_application_passwords")
            .await
            .expect("meta")
            .expect("passwords"),
    );
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].uuid, email_uuid);
    assert_eq!(left[0].password, password::fast_hash(&email_plain));
    let gone = call(
        &app,
        "GET",
        "/wp-json/wp/v2/users/me",
        None,
        Some(&basic("admin", &plain)),
        Some(peer),
        None,
    )
    .await;
    assert_eq!(gone.0, StatusCode::UNAUTHORIZED);
    let still = call(
        &app,
        "GET",
        "/wp-json/wp/v2/users/me?context=edit",
        None,
        Some(&basic("admin", &email_plain)),
        Some(peer),
        None,
    )
    .await;
    assert_eq!(still.0, StatusCode::OK);
    assert_eq!(still.2["username"], "admin");
    let subscriber_still = call(
        &app,
        "GET",
        "/wp-json/wp/v2/users/me",
        None,
        Some(&basic("subscriber", &subscriber_plain)),
        Some(peer),
        None,
    )
    .await;
    assert_eq!(subscriber_still.0, StatusCode::OK);
    let subscriber_rows = rows(
        &db.user_meta(subscriber_user.id, "_application_passwords")
            .await
            .expect("meta")
            .expect("passwords"),
    );
    assert_eq!(subscriber_rows.len(), 1);
    assert_eq!(subscriber_rows[0].uuid, subscriber_uuid);

    let limited_peer = [10, 2, 0, 1];
    for _ in 0..10 {
        let failed = post_login(&app, "ghost", "nope", limited_peer, None).await;
        assert_eq!(failed.0, StatusCode::UNAUTHORIZED);
        assert_eq!(failed.2["code"], "invalid_username");
    }
    let limited = post_login(&app, "ghost", "nope", limited_peer, None).await;
    assert_eq!(limited.0, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.2["code"], "wp_rust_too_many_attempts");
    assert_eq!(limited.2["data"]["status"], json!(429));
    let same_user = post_login(&app, "ghost", "nope", [10, 2, 0, 2], None).await;
    assert_eq!(same_user.0, StatusCode::TOO_MANY_REQUESTS);
    let same_ip = post_login(&app, "otherghost", "nope", limited_peer, None).await;
    assert_eq!(same_ip.0, StatusCode::TOO_MANY_REQUESTS);
    let fresh = post_login(&app, "otherghost", "nope", [10, 2, 0, 3], None).await;
    assert_eq!(fresh.0, StatusCode::UNAUTHORIZED);
    assert_eq!(fresh.2["code"], "invalid_username");
    let before = rows(
        &db.user_meta(admin.id, "_application_passwords")
            .await
            .expect("meta")
            .expect("passwords"),
    );
    let blocked_admin = post_login(&app, "admin", LOGIN_PASSWORD, limited_peer, None).await;
    assert_eq!(blocked_admin.0, StatusCode::TOO_MANY_REQUESTS);
    assert!(!blocked_admin.2.to_string().contains(LOGIN_PASSWORD));
    let after = rows(
        &db.user_meta(admin.id, "_application_passwords")
            .await
            .expect("meta")
            .expect("passwords"),
    );
    assert_eq!(before, after);

    let tagged = post_login(&app, " <em>admin</em> ", LOGIN_PASSWORD, peer, None).await;
    assert_eq!(tagged.0, StatusCode::OK);
    assert_eq!(tagged.2["user"]["id"], json!(admin.id));
    assert_eq!(tagged.2["user"]["slug"], "admin");
    let tagged_plain = tagged.2["app_password"]["password"]
        .as_str()
        .expect("password")
        .to_string();
    let tagged_me = call(
        &app,
        "GET",
        "/wp-json/wp/v2/users/me?context=edit",
        None,
        Some(&basic("admin", &tagged_plain)),
        Some(peer),
        None,
    )
    .await;
    assert_eq!(tagged_me.0, StatusCode::OK);
    assert_eq!(tagged_me.2["username"], "admin");
}

#[tokio::test]
async fn php_empty_login_fields_are_not_attempts() {
    let app = wp_server::app(AppState::default());
    let peer = [10, 9, 0, 1];
    for _ in 0..11 {
        let zero_user = post_login(&app, "0", "secret", peer, None).await;
        assert_eq!(zero_user.0, StatusCode::BAD_REQUEST);
        assert_eq!(zero_user.2["code"], "empty_username");
        assert_eq!(
            zero_user.2["message"],
            "<strong>Error:</strong> The username field is empty."
        );
        let zero_password = post_login(&app, "admin", " 0 ", peer, None).await;
        assert_eq!(zero_password.0, StatusCode::BAD_REQUEST);
        assert_eq!(zero_password.2["code"], "empty_password");
    }
}

#[derive(Debug, PartialEq, Eq)]
struct StoredPassword {
    uuid: String,
    app_id: String,
    name: String,
    password: String,
    created: i64,
    last_used_null: bool,
    last_ip_null: bool,
}

fn rows(raw: &str) -> Vec<StoredPassword> {
    let PhpValue::Array(items) = maybe_unserialize(raw.as_bytes()) else {
        panic!("application passwords");
    };
    items
        .into_iter()
        .map(|(_, item)| {
            let PhpValue::Array(fields) = item else {
                panic!("password record");
            };
            StoredPassword {
                uuid: field_str(&fields, "uuid").expect("uuid"),
                app_id: field_str(&fields, "app_id").expect("app_id"),
                name: field_str(&fields, "name").expect("name"),
                password: field_str(&fields, "password").expect("password"),
                created: match field(&fields, "created") {
                    Some(PhpValue::Int(value)) => *value,
                    other => panic!("created {other:?}"),
                },
                last_used_null: matches!(field(&fields, "last_used"), Some(PhpValue::Null)),
                last_ip_null: matches!(field(&fields, "last_ip"), Some(PhpValue::Null)),
            }
        })
        .collect()
}

fn uuid_v4(uuid: &str) -> bool {
    let bytes = uuid.as_bytes();
    bytes.len() == 36
        && bytes[8] == b'-'
        && bytes[13] == b'-'
        && bytes[14] == b'4'
        && bytes[18] == b'-'
        && matches!(bytes[19], b'8' | b'9' | b'a' | b'b')
        && bytes[23] == b'-'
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

fn basic(user: &str, password: &str) -> String {
    let token = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
    format!("Basic {token}")
}

fn header(headers: &HeaderMap, name: &str) -> String {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string()
}

async fn post_login(
    app: &axum::Router,
    username: &str,
    password: &str,
    peer: [u8; 4],
    origin: Option<&str>,
) -> (StatusCode, HeaderMap, Value) {
    call(
        app,
        "POST",
        "/wp-json/wp-rust/v1/login",
        Some(&json!({ "username": username, "password": password })),
        None,
        Some(peer),
        origin,
    )
    .await
}

async fn call(
    app: &axum::Router,
    method: &str,
    path: &str,
    body: Option<&Value>,
    authorization: Option<&str>,
    peer: Option<[u8; 4]>,
    origin: Option<&str>,
) -> (StatusCode, HeaderMap, Value) {
    let encoded = body
        .map(|value| serde_json::to_vec(value).expect("encode body"))
        .unwrap_or_default();
    let mut request = Request::builder().method(method).uri(path);
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    if let Some(authorization) = authorization {
        request = request.header("authorization", authorization);
    }
    if let Some(origin) = origin {
        request = request.header("origin", origin);
    }
    let mut request = request.body(Body::from(encoded)).expect("request");
    if let Some(peer) = peer {
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from((peer, 9))));
    }
    let response = app.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    (status, headers, value)
}
