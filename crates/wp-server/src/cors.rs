//! `WP_ADMIN_ORIGIN` for `/wp-json` requests that carry credentials.
//!
//! The browser admin on another origin sends `Origin` and `Authorization`.
//! The matching origin is echoed back. Any other origin is left unchanged.

use crate::AppState;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

/// `WP_ADMIN_ORIGIN` when it is an `http` or `https` origin without a path.
#[must_use]
pub(crate) fn parse_admin_origin(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim().trim_end_matches('/');
    if raw.is_empty() {
        return None;
    }
    let Some(rest) = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))
    else {
        tracing::error!("WP_ADMIN_ORIGIN must start with http:// or https://");
        return None;
    };
    if rest.is_empty() || rest.contains(['/', '?', '#', ' ', '\\']) {
        tracing::error!("WP_ADMIN_ORIGIN must be an origin without a path");
        return None;
    }
    if HeaderValue::from_str(raw).is_err() {
        tracing::error!("WP_ADMIN_ORIGIN is not a valid header value");
        return None;
    }
    Some(raw.to_string())
}

pub async fn attach(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let path = request.uri().path().to_string();
    let origin = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let allowed = allowed_origin(state.admin_origin.as_deref(), origin.as_deref());
    let is_api = path == "/wp-json" || path.starts_with("/wp-json/");
    if is_api
        && request.method() == Method::OPTIONS
        && let Some(origin) = allowed.clone()
    {
        return preflight(origin);
    }
    let mut response = next.run(request).await;
    if is_api && let Some(origin) = allowed {
        apply(response.headers_mut(), &origin, false);
    }
    response
}

fn allowed_origin(configured: Option<&str>, request_origin: Option<&str>) -> Option<String> {
    let configured = configured?;
    let request_origin = request_origin?;
    (request_origin == configured).then(|| configured.to_string())
}

fn preflight(origin: String) -> Response {
    let mut response = StatusCode::NO_CONTENT.into_response();
    apply(response.headers_mut(), &origin, true);
    response
}

fn apply(headers: &mut HeaderMap, origin: &str, preflight: bool) {
    let Ok(origin) = HeaderValue::from_str(origin) else {
        return;
    };
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
        HeaderValue::from_static("true"),
    );
    // The admin reads collection totals from JavaScript. Browsers hide these
    // unless the response lists them.
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("X-WP-Total, X-WP-TotalPages, Link, Allow"),
    );
    if headers.get(header::VARY).is_none() {
        headers.insert(header::VARY, HeaderValue::from_static("Origin"));
    }
    if preflight {
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE, HEAD, OPTIONS"),
        );
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static("Authorization, Content-Type, X-WP-Nonce"),
        );
        headers.insert(
            header::ACCESS_CONTROL_MAX_AGE,
            HeaderValue::from_static("600"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_must_be_http_and_have_no_path() {
        assert_eq!(
            parse_admin_origin(Some(" http://localhost:5173/ ")).as_deref(),
            Some("http://localhost:5173")
        );
        assert_eq!(
            parse_admin_origin(Some("https://admin.example")).as_deref(),
            Some("https://admin.example")
        );
        assert!(parse_admin_origin(None).is_none());
        assert!(parse_admin_origin(Some("")).is_none());
        assert!(parse_admin_origin(Some("localhost:5173")).is_none());
        assert!(parse_admin_origin(Some("http://localhost:5173/admin")).is_none());
        assert!(parse_admin_origin(Some("http://")).is_none());
    }
}
