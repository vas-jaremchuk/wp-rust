//! List and revoke application passwords for the logged-in user.

use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;
use wp_core::app_password::append_password;
use wp_server::AppState;

const EDITOR: &str = "Basic ZWRpdG9yOkZpeHR1cmVBcHBQYXNzd29yZDAwMDE=";

#[tokio::test]
async fn anonymous_profile_passwords_are_rejected() {
    let app = wp_server::app(AppState::default());
    let response = call(
        &app,
        "GET",
        "/wp-json/wp/v2/users/me/application-passwords",
        None,
    )
    .await;
    assert_eq!(response.0, 401);
    assert_eq!(response.2["code"], "rest_not_logged_in");
}

#[tokio::test]
async fn application_passwords_can_be_listed_and_revoked() {
    let Some(db) = wp_db::testing::fixture("wp_").await else {
        return;
    };
    let raw = db
        .user_meta(3, "_application_passwords")
        .await
        .expect("meta")
        .unwrap_or_default();
    let stored = append_password(
        &raw,
        "wp-rust session",
        "SessionPassword0001",
        "00000000-0000-4000-8000-0000000000aa",
        1_700_000_000,
    )
    .expect("append");
    db.set_user_meta(3, "_application_passwords", &stored)
        .await
        .expect("store");
    let site = wp_server::load_site(&db).await.expect("site");
    let app = wp_server::app(AppState {
        site: wp_server::SiteHandle::new(site),
        db: Some(db.clone()),
        ..AppState::default()
    });

    let listed = call(
        &app,
        "GET",
        "/wp-json/wp/v2/users/me/application-passwords",
        Some(EDITOR),
    )
    .await;
    assert_eq!(listed.0, 200, "{}", listed.2);
    let via_route = call(
        &app,
        "GET",
        "/?rest_route=/wp/v2/users/me/application-passwords",
        Some(EDITOR),
    )
    .await;
    assert_eq!(via_route.0, 200, "{}", via_route.2);
    assert!(via_route.2.as_array().is_some());
    let own = call(
        &app,
        "GET",
        "/wp-json/wp/v2/users/3/application-passwords",
        Some(EDITOR),
    )
    .await;
    assert_eq!(own.0, 200, "{}", own.2);
    let rows = listed.2.as_array().expect("list");
    assert!(rows.iter().all(|row| row.get("password").is_none()));
    let session = rows
        .iter()
        .find(|row| row["uuid"] == "00000000-0000-4000-8000-0000000000aa")
        .expect("session row");
    assert_eq!(session["name"], "wp-rust session");
    assert_eq!(session["created"], "2023-11-14T22:13:20");
    assert!(session["last_used"].is_null());

    let other = call(
        &app,
        "GET",
        "/wp-json/wp/v2/users/1/application-passwords",
        Some(EDITOR),
    )
    .await;
    assert_eq!(other.0, 403, "{}", other.2);
    assert_eq!(other.2["code"], "rest_cannot_list_application_passwords");

    let missing_user = call(
        &app,
        "GET",
        "/wp-json/wp/v2/users/999999/application-passwords",
        Some(EDITOR),
    )
    .await;
    assert_eq!(missing_user.0, 404);
    assert_eq!(missing_user.2["code"], "rest_user_invalid_id");

    let revoked = call(
        &app,
        "DELETE",
        "/wp-json/wp/v2/users/me/application-passwords/00000000-0000-4000-8000-0000000000aa",
        Some(EDITOR),
    )
    .await;
    assert_eq!(revoked.0, 200, "{}", revoked.2);
    assert_eq!(revoked.2["uuid"], "00000000-0000-4000-8000-0000000000aa");
    assert!(revoked.2.get("password").is_none());

    let again = call(
        &app,
        "GET",
        "/wp-json/wp/v2/users/me/application-passwords",
        Some(EDITOR),
    )
    .await;
    assert!(
        again
            .2
            .as_array()
            .expect("list")
            .iter()
            .all(|row| { row["uuid"] != "00000000-0000-4000-8000-0000000000aa" })
    );
    let meta = db
        .user_meta(3, "_application_passwords")
        .await
        .expect("meta")
        .unwrap_or_default();
    assert!(!meta.contains("00000000-0000-4000-8000-0000000000aa"));

    let missing = call(
        &app,
        "DELETE",
        "/wp-json/wp/v2/users/me/application-passwords/00000000-0000-4000-8000-0000000000aa",
        Some(EDITOR),
    )
    .await;
    assert_eq!(missing.0, 404);
    assert_eq!(missing.2["code"], "application_password_not_found");

    wp_db::testing::set_option(&db, "using_application_passwords", "0")
        .await
        .expect("disable");
    let disabled = call(
        &app,
        "GET",
        "/wp-json/wp/v2/users/me/application-passwords",
        Some(EDITOR),
    )
    .await;
    // Basic auth is ignored when the option is off, so the caller is anonymous.
    assert_eq!(disabled.0, 401, "{}", disabled.2);
    assert_eq!(disabled.2["code"], "rest_not_logged_in");
    wp_db::testing::set_option(&db, "using_application_passwords", "1")
        .await
        .expect("enable");
}

async fn call(
    app: &axum::Router,
    method: &str,
    path: &str,
    authorization: Option<&str>,
) -> (u16, std::collections::BTreeMap<String, String>, Value) {
    let mut request = Request::builder().method(method).uri(path);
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
    let actual = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    assert_ne!(status.as_u16(), 500, "{method} {path}: {actual}");
    (status.as_u16(), headers, actual)
}
