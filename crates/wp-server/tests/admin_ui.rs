//! `/wp-admin` serves the built files and falls back to `index.html`.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use tower::ServiceExt;
use wp_server::AppState;

#[tokio::test]
async fn admin_redirects_and_serves_the_spa() {
    let dir = scratch("serve");
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    std::fs::write(dir.join("index.html"), b"<p>dashboard</p>").unwrap();
    std::fs::write(dir.join("assets").join("app.js"), b"console.log(1)").unwrap();
    let outside = scratch("secret");
    std::fs::write(outside.join("secret.txt"), b"SECRET-BYTES").unwrap();
    std::os::unix::fs::symlink(outside.join("secret.txt"), dir.join("leak.txt")).unwrap();

    let app = wp_server::app(AppState {
        admin_dir: dir.clone(),
        ..AppState::default()
    });

    let slash = call(&app, "/wp-admin").await;
    assert_eq!(slash.0, StatusCode::MOVED_PERMANENTLY);
    assert_eq!(header(&slash.1, "location"), "/wp-admin/");

    let index = call(&app, "/wp-admin/").await;
    assert_eq!(index.0, StatusCode::OK);
    assert_eq!(index.2, b"<p>dashboard</p>");
    assert_eq!(header(&index.1, "content-type"), "text/html; charset=utf-8");
    assert_eq!(header(&index.1, "cache-control"), "no-cache");

    let nested = call(&app, "/wp-admin/index.html").await;
    assert_eq!(nested.2, b"<p>dashboard</p>");

    let script = call(&app, "/wp-admin/assets/app.js").await;
    assert_eq!(script.0, StatusCode::OK);
    assert_eq!(script.2, b"console.log(1)");
    assert_eq!(
        header(&script.1, "content-type"),
        "text/javascript; charset=utf-8"
    );

    let route = call(&app, "/wp-admin/posts/42").await;
    assert_eq!(route.0, StatusCode::OK);
    assert_eq!(route.2, b"<p>dashboard</p>");

    let missing_asset = call(&app, "/wp-admin/assets/missing.js").await;
    assert_eq!(missing_asset.0, StatusCode::NOT_FOUND);
    assert!(
        !missing_asset
            .2
            .windows(12)
            .any(|part| part == b"SECRET-BYTES")
    );

    let escape = call(&app, "/wp-admin/../secret.txt").await;
    assert_ne!(escape.0, StatusCode::OK);
    assert!(!escape.2.windows(12).any(|part| part == b"SECRET-BYTES"));

    let leak = call(&app, "/wp-admin/leak.txt").await;
    assert_eq!(leak.0, StatusCode::NOT_FOUND);
    assert!(!leak.2.windows(12).any(|part| part == b"SECRET-BYTES"));

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&outside);
}

#[tokio::test]
async fn missing_admin_dir_is_not_found() {
    let app = wp_server::app(AppState {
        admin_dir: PathBuf::from("this-admin-dir-does-not-exist"),
        ..AppState::default()
    });
    let response = call(&app, "/wp-admin/").await;
    assert_eq!(response.0, StatusCode::NOT_FOUND);
    let redirect = call(&app, "/wp-admin").await;
    assert_eq!(redirect.0, StatusCode::MOVED_PERMANENTLY);
}

async fn call(app: &axum::Router, path: &str) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let response = app
        .clone()
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    (status, headers, body)
}

fn header(headers: &axum::http::HeaderMap, name: &str) -> String {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string()
}

fn scratch(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "wp-rust-admin-{label}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
