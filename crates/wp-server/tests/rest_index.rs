use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

async fn get(path: &str) -> (u16, Vec<u8>) {
    let app = wp_server::app(Default::default());
    let res = app
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status().as_u16();
    (
        status,
        res.into_body().collect().await.unwrap().to_bytes().to_vec(),
    )
}

#[tokio::test]
async fn healthz_is_ok() {
    assert_eq!(get("/healthz").await, (200, b"ok".to_vec()));
}

#[tokio::test]
async fn rest_index_lists_wp_v2_namespace() {
    let (status, body) = get("/wp-json").await;
    assert_eq!(status, 200);
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        json["namespaces"],
        serde_json::json!([
            "oembed/1.0",
            "wp/v2",
            "wp-site-health/v1",
            "wp-block-editor/v1"
        ])
    );
    assert_eq!(json["description"], "Just another WordPress site");
    assert_eq!(json["gmt_offset"], 0);
    assert_eq!(json["timezone_string"], "");
}
