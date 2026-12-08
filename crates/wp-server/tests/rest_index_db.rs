//! `GET /wp-json` against the WordPress 6.8 fixture database.

use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;
use wp_server::AppState;

#[tokio::test]
async fn rest_index_matches_fixture_site_fields() {
    let Some(db) = wp_db::testing::fixture("wp_").await else {
        return;
    };
    let site = wp_server::load_site(&db).await.expect("site options");
    let app = wp_server::app(AppState {
        site: wp_server::SiteHandle::new(site),
        db: Some(db),
        ..AppState::default()
    });

    let health = app
        .clone()
        .oneshot(Request::get("/healthz").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(health.status(), 200);

    let response = app
        .oneshot(Request::get("/wp-json").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&bytes).unwrap();

    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/wp-6.8/rest/index.json");
    let golden: Value = serde_json::from_str(
        &std::fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("read {}: {err}", path.display())),
    )
    .unwrap_or_else(|err| panic!("parse {}: {err}", path.display()));

    for key in [
        "name",
        "description",
        "url",
        "home",
        "gmt_offset",
        "timezone_string",
        "namespaces",
    ] {
        assert_eq!(body[key], golden["body"][key], "{key}");
    }
}
