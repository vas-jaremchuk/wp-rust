//! HTTP layer. Routes follow WordPress URLs so existing clients keep working.

use axum::{Json, Router, extract::State, routing::get};
use serde_json::{Value, json};
use std::sync::Arc;
use wp_core::SiteInfo;

#[derive(Clone, Default)]
pub struct AppState {
    pub site: Arc<SiteInfo>,
}

pub fn app(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/wp-json", get(rest_index))
        .route("/wp-json/", get(rest_index))
        .with_state(state)
}

/// `GET /wp-json`: the REST API discovery document (WP_REST_Server::get_index).
async fn rest_index(State(state): State<AppState>) -> Json<Value> {
    let site = &state.site;
    Json(json!({
        "name": site.name,
        "description": site.description,
        "url": site.url,
        "home": site.home,
        "gmt_offset": 0,
        "timezone_string": "",
        "namespaces": ["wp/v2"],
        "authentication": [],
        "routes": {},
    }))
}
