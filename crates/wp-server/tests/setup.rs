//! Setup API and `wp-server install` against an empty table prefix.

use axum::body::Body;
use axum::http::Request;
use base64::Engine as _;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::process::Command;
use tower::ServiceExt;
use wp_core::password;
use wp_core::php::{PhpKey, PhpValue, serialize};
use wp_server::AppState;

const TOKEN: &str = "setup-token-value";
const PASSWORD: &str = "setup-password";

// Install runs through `Handle::block_on` from a blocking thread, which the
// current-thread test runtime rejects.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn setup_api_installs_and_then_serves_without_a_restart() {
    let Some(db) = wp_db::testing::connect("wps_").await else {
        return;
    };
    wp_db::testing::drop_tables(&db).await.expect("drop prefix");
    let state = AppState {
        site: wp_server::SiteHandle::default(),
        db: Some(db.clone()),
        setup: wp_server::Setup::required(TOKEN),
        ..AppState::default()
    };
    let app = wp_server::app(state);

    let health = call(&app, "GET", "/healthz", None, None).await;
    assert_eq!(health.0, 200);
    assert_eq!(health.1, "ok");

    let status = call(&app, "GET", "/wp-json/wp-rust/v1/setup", None, None).await;
    assert_eq!(status.0, 200);
    let status_body: Value = serde_json::from_str(&status.1).unwrap();
    assert_eq!(status_body["installed"], false);
    assert_eq!(status_body["needs_token"], true);

    let blocked = call(&app, "GET", "/wp-json", None, None).await;
    assert_eq!(blocked.0, 503);
    let blocked_body: Value = serde_json::from_str(&blocked.1).unwrap();
    assert_eq!(blocked_body["code"], "wp_rust_not_installed");
    assert_eq!(blocked_body["data"]["status"], 503);
    assert_eq!(blocked_body["data"]["setup"], "/wp-admin/setup");
    assert!(
        blocked_body["message"]
            .as_str()
            .unwrap()
            .contains("/wp-admin/setup")
    );

    let posts_blocked = call(&app, "GET", "/wp-json/wp/v2/posts", None, None).await;
    assert_eq!(posts_blocked.0, 503);
    assert_eq!(
        serde_json::from_str::<Value>(&posts_blocked.1).unwrap()["code"],
        "wp_rust_not_installed"
    );

    let missing = call(
        &app,
        "POST",
        "/wp-json/wp-rust/v1/setup",
        Some(&body("", "admin@example.com", "admin", None)),
        None,
    )
    .await;
    assert_eq!(missing.0, 403);
    assert_eq!(
        serde_json::from_str::<Value>(&missing.1).unwrap()["code"],
        "wp_rust_invalid_setup_token"
    );
    assert!(!missing.1.contains(TOKEN));
    assert!(!missing.1.contains(PASSWORD));

    let wrong = call(
        &app,
        "POST",
        "/wp-json/wp-rust/v1/setup",
        Some(&body(
            "",
            "admin@example.com",
            "admin",
            Some("not-the-token"),
        )),
        None,
    )
    .await;
    assert_eq!(wrong.0, 403);
    assert_eq!(
        serde_json::from_str::<Value>(&wrong.1).unwrap()["code"],
        "wp_rust_invalid_setup_token"
    );
    assert!(!wrong.1.contains(TOKEN));
    assert!(!wrong.1.contains("not-the-token"));
    assert!(!wrong.1.contains(PASSWORD));

    let bad_email = call(
        &app,
        "POST",
        "/wp-json/wp-rust/v1/setup",
        Some(&body("", "not-an-email", "admin", Some(TOKEN))),
        None,
    )
    .await;
    assert_eq!(bad_email.0, 400);
    assert_eq!(
        serde_json::from_str::<Value>(&bad_email.1).unwrap()["code"],
        "wp_rust_invalid_email"
    );
    assert!(!bad_email.1.contains(PASSWORD));
    assert!(!bad_email.1.contains(TOKEN));

    let bad_user = call(
        &app,
        "POST",
        "/wp-json/wp-rust/v1/setup",
        Some(&body("Site", "admin@example.com", "admin!", Some(TOKEN))),
        None,
    )
    .await;
    assert_eq!(bad_user.0, 400);
    assert_eq!(
        serde_json::from_str::<Value>(&bad_user.1).unwrap()["code"],
        "wp_rust_invalid_username"
    );
    assert!(!bad_user.1.contains(PASSWORD));
    assert!(!bad_user.1.contains(TOKEN));

    let zero_user = call(
        &app,
        "POST",
        "/wp-json/wp-rust/v1/setup",
        Some(&body("Site", "admin@example.com", "0", Some(TOKEN))),
        None,
    )
    .await;
    assert_eq!(zero_user.0, 400);
    assert_eq!(
        serde_json::from_str::<Value>(&zero_user.1).unwrap()["code"],
        "wp_rust_invalid_username"
    );
    assert!(!zero_user.1.contains(PASSWORD));
    assert!(!zero_user.1.contains(TOKEN));

    let empty_password = call(
        &app,
        "POST",
        "/wp-json/wp-rust/v1/setup/",
        Some(&json!({
            "title": "Site",
            "url": "http://setup.example",
            "admin_user": "admin",
            "admin_email": "admin@example.com",
            "admin_password": " \t",
            "token": TOKEN,
        })),
        None,
    )
    .await;
    assert_eq!(empty_password.0, 400);
    assert_eq!(
        serde_json::from_str::<Value>(&empty_password.1).unwrap()["code"],
        "wp_rust_invalid_password"
    );
    assert!(!empty_password.1.contains(TOKEN));

    let created = call(
        &app,
        "POST",
        "/wp-json/wp-rust/v1/setup",
        Some(&body("", "admin@example.com", "admin", Some(TOKEN))),
        None,
    )
    .await;
    assert_eq!(created.0, 201);
    let created_body: Value = serde_json::from_str(&created.1).unwrap();
    assert_eq!(created_body["installed"], true);
    assert_eq!(
        created_body["login_url"],
        "http://setup.example/wp-login.php"
    );
    assert!(!created.1.contains(PASSWORD));
    assert!(!created.1.contains(TOKEN));

    let again = call(
        &app,
        "POST",
        "/wp-json/wp-rust/v1/setup",
        Some(&body("", "admin@example.com", "admin", Some(TOKEN))),
        None,
    )
    .await;
    assert_eq!(again.0, 409);
    assert_eq!(
        serde_json::from_str::<Value>(&again.1).unwrap()["code"],
        "wp_rust_already_installed"
    );
    assert!(!again.1.contains(PASSWORD));
    assert!(!again.1.contains(TOKEN));

    let installed = call(&app, "GET", "/wp-json/wp-rust/v1/setup", None, None).await;
    let installed_body: Value = serde_json::from_str(&installed.1).unwrap();
    assert_eq!(installed_body["installed"], true);
    assert_eq!(installed_body["needs_token"], false);

    let posts = call(&app, "GET", "/wp-json/wp/v2/posts", None, None).await;
    assert_eq!(posts.0, 200);
    let posts_body: Value = serde_json::from_str(&posts.1).unwrap();
    assert_eq!(posts_body[0]["title"]["rendered"], "Hello world!");
    assert!(
        posts_body[0]["link"]
            .as_str()
            .unwrap()
            .starts_with("http://setup.example/"),
        "{}",
        posts_body[0]["link"]
    );

    let user = db
        .user_by_login("admin")
        .await
        .expect("lookup")
        .expect("admin user");
    store_application_password(&db, user.id, "AppPassword0001").await;
    let me = call(
        &app,
        "GET",
        "/wp-json/wp/v2/users/me?context=edit",
        None,
        Some(&basic("admin", "AppPassword0001")),
    )
    .await;
    assert_eq!(me.0, 200);
    let me_body: Value = serde_json::from_str(&me.1).unwrap();
    assert_eq!(me_body["username"], "admin");
    assert_eq!(me_body["id"], json!(user.id));
}

#[tokio::test]
async fn cli_install_prints_the_login_url() {
    let Some(url) = std::env::var("WP_TEST_DATABASE_URL")
        .ok()
        .filter(|url| !url.is_empty())
    else {
        eprintln!("note: skipping database test; WP_TEST_DATABASE_URL is unset");
        return;
    };
    let Some(db) = wp_db::testing::connect("wpc_").await else {
        return;
    };
    wp_db::testing::drop_tables(&db).await.expect("drop prefix");
    let (user, password, host, name) = mysql_env(&url);
    let bin = env!("CARGO_BIN_EXE_wp-server");
    let rejected = Command::new(bin)
        .args([
            "install",
            "--url",
            "http://cli.example",
            "--title",
            "CLI Site",
            "--admin-user",
            "admin!",
            "--admin-email",
            "admin@example.com",
            "--admin-password",
            "cli-setup-secret",
        ])
        .env("DB_NAME", &name)
        .env("DB_USER", &user)
        .env("DB_PASSWORD", &password)
        .env("DB_HOST", &host)
        .env("WP_TABLE_PREFIX", "wpc_")
        .output()
        .expect("run wp-server install");
    assert!(!rejected.status.success());
    let rejected_err = String::from_utf8_lossy(&rejected.stderr);
    assert!(
        rejected_err.contains("The username is not valid."),
        "{rejected_err}"
    );
    assert!(!rejected_err.contains("cli-setup-secret"));
    assert!(!wp_db::install::is_installed(&db).await.expect("installed"));

    let first = Command::new(bin)
        .args([
            "install",
            "--url",
            "http://cli.example",
            "--title",
            "CLI Site",
            "--admin-user",
            "admin",
            "--admin-email",
            "admin@example.com",
            "--admin-password",
            "cli-setup-secret",
            "--sample-content",
        ])
        .env("DB_NAME", &name)
        .env("DB_USER", &user)
        .env("DB_PASSWORD", &password)
        .env("DB_HOST", &host)
        .env("WP_TABLE_PREFIX", "wpc_")
        .output()
        .expect("run wp-server install");
    assert!(
        first.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&first.stdout),
        "http://cli.example/wp-login.php\n"
    );
    let stderr = String::from_utf8_lossy(&first.stderr);
    assert!(!stderr.contains("cli-setup-secret"));
    assert!(!String::from_utf8_lossy(&first.stdout).contains("cli-setup-secret"));

    let second = Command::new(bin)
        .args([
            "install",
            "--url",
            "http://cli.example",
            "--title",
            "CLI Site",
            "--admin-user",
            "admin",
            "--admin-email",
            "admin@example.com",
            "--admin-password",
            "cli-setup-secret",
        ])
        .env("DB_NAME", &name)
        .env("DB_USER", &user)
        .env("DB_PASSWORD", &password)
        .env("DB_HOST", &host)
        .env("WP_TABLE_PREFIX", "wpc_")
        .output()
        .expect("run wp-server install again");
    assert!(!second.status.success());
    let second_err = String::from_utf8_lossy(&second.stderr);
    assert!(second_err.contains("already installed"), "{second_err}");
    assert!(!second_err.contains("cli-setup-secret"));
}

fn body(title: &str, email: &str, user: &str, token: Option<&str>) -> Value {
    let mut value = json!({
        "title": title,
        "url": "http://setup.example",
        "admin_user": user,
        "admin_email": email,
        "admin_password": PASSWORD,
        "public": true,
        "sample_content": true,
    });
    if let Some(token) = token {
        value["token"] = json!(token);
    }
    value
}

async fn store_application_password(db: &wp_db::Db, user_id: i64, password: &str) {
    let hash = password::hash(password);
    let record = PhpValue::Array(vec![
        (
            text_key("uuid"),
            text("00000000-0000-4000-8000-000000000024"),
        ),
        (text_key("app_id"), text("")),
        (text_key("name"), text("setup")),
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
    wp_db::testing::set_option(db, "using_application_passwords", "1")
        .await
        .expect("enable application passwords");
}

fn text_key(name: &str) -> PhpKey {
    PhpKey::String(name.as_bytes().to_vec())
}

fn text(value: &str) -> PhpValue {
    PhpValue::String(value.as_bytes().to_vec())
}

fn basic(user: &str, password: &str) -> String {
    let token = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
    format!("Basic {token}")
}

fn mysql_env(url: &str) -> (String, String, String, String) {
    let rest = url
        .strip_prefix("mysql://")
        .expect("WP_TEST_DATABASE_URL starts with mysql://");
    let (userinfo, hostpath) = rest.split_once('@').expect("user@host");
    let (user, password) = userinfo.split_once(':').expect("user:password");
    let (host, name) = hostpath.split_once('/').expect("host/database");
    let name = name.split('?').next().unwrap_or(name);
    (
        user.to_string(),
        password.to_string(),
        host.to_string(),
        name.to_string(),
    )
}

async fn call(
    app: &axum::Router,
    method: &str,
    path: &str,
    body: Option<&Value>,
    authorization: Option<&str>,
) -> (u16, String) {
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
    let response = app
        .clone()
        .oneshot(request.body(Body::from(encoded)).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status.as_u16(), String::from_utf8(bytes.to_vec()).unwrap())
}
