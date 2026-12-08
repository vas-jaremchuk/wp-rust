//! Built admin UI at `/wp-admin/`.
//!
//! Files come from [`crate::AppState::admin_dir`] (`WP_ADMIN_DIR`, default
//! `admin/dist`). `/wp-admin` redirects to `/wp-admin/`. A missing path with
//! no file extension returns `index.html` so the client router can handle it.
//! A missing path that looks like a file (the last segment contains `.`) is
//! 404. Paths that escape the directory are 404.

use crate::AppState;
use axum::Router;
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/wp-admin", get(redirect_to_slash))
        .route("/wp-admin/", get(serve_index))
        .route("/wp-admin/{*path}", get(serve_path))
}

async fn redirect_to_slash() -> impl IntoResponse {
    (
        StatusCode::MOVED_PERMANENTLY,
        [(header::LOCATION, "/wp-admin/")],
    )
}

async fn serve_index(State(state): State<AppState>) -> Response {
    serve(&state.admin_dir, "").await
}

async fn serve_path(State(state): State<AppState>, UrlPath(path): UrlPath<String>) -> Response {
    serve(&state.admin_dir, &path).await
}

async fn serve(root: &Path, rel: &str) -> Response {
    let candidate = match resolve(root, rel) {
        Some(path) => path,
        None => return not_found(),
    };
    match locate(root, &candidate) {
        Located::File(path) => match tokio::fs::read(&path).await {
            Ok(bytes) => file_response(&path, bytes),
            Err(err) if err.kind() == ErrorKind::NotFound => not_found(),
            Err(_) => unreadable(),
        },
        Located::Rejected => not_found(),
        Located::Missing | Located::Directory => fallback(root, rel).await,
    }
}

async fn fallback(root: &Path, rel: &str) -> Response {
    if looks_like_file(rel) {
        return not_found();
    }
    let index = root.join("index.html");
    let Located::File(path) = locate(root, &index) else {
        return not_found();
    };
    match tokio::fs::read(&path).await {
        Ok(bytes) => file_response(&path, bytes),
        Err(err) if err.kind() == ErrorKind::NotFound => not_found(),
        Err(_) => unreadable(),
    }
}

/// `None` when `rel` escapes `root` with `..` or a non-normal segment.
fn resolve(root: &Path, rel: &str) -> Option<PathBuf> {
    let mut path = root.to_path_buf();
    for segment in rel.split(['/', '\\']) {
        if segment.is_empty() || segment == "." {
            continue;
        }
        let piece = Path::new(segment);
        if piece
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
        {
            return None;
        }
        path.push(segment);
    }
    Some(path)
}

enum Located {
    File(PathBuf),
    Directory,
    Missing,
    Rejected,
}

/// Canonical path when it stays inside `root`. Symlinks are followed.
fn locate(root: &Path, candidate: &Path) -> Located {
    let Ok(root) = root.canonicalize() else {
        return Located::Missing;
    };
    match candidate.canonicalize() {
        Ok(path) if path.starts_with(&root) => match path.is_file() {
            true => Located::File(path),
            false => Located::Directory,
        },
        Ok(_) => Located::Rejected,
        Err(err) if err.kind() == ErrorKind::NotFound => Located::Missing,
        Err(_) => Located::Rejected,
    }
}

fn looks_like_file(rel: &str) -> bool {
    rel.rsplit(['/', '\\']).next().unwrap_or(rel).contains('.')
}

fn file_response(path: &Path, bytes: Vec<u8>) -> Response {
    let mime = content_type(path);
    let html = mime.starts_with("text/html");
    let mut response = (StatusCode::OK, bytes).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if html {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
    response
}

fn content_type(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase());
    match extension.as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("txt") => "text/plain; charset=utf-8",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    }
}

fn not_found() -> Response {
    (StatusCode::NOT_FOUND, "Not Found").into_response()
}

fn unreadable() -> Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        "Admin files are unreadable",
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_rejects_parent_segments() {
        let root = Path::new("admin/dist");
        assert_eq!(
            resolve(root, "assets/app.js"),
            Some(PathBuf::from("admin/dist/assets/app.js"))
        );
        assert_eq!(resolve(root, ""), Some(PathBuf::from("admin/dist")));
        assert_eq!(resolve(root, "."), Some(PathBuf::from("admin/dist")));
        assert!(resolve(root, "..").is_none());
        assert!(resolve(root, "assets/../../etc/passwd").is_none());
        assert!(resolve(root, "..\\..\\secret").is_none());
    }

    #[test]
    fn dotted_names_are_files() {
        assert!(!looks_like_file(""));
        assert!(!looks_like_file("posts/1"));
        assert!(looks_like_file("assets/index-abc.js"));
        assert!(looks_like_file("favicon.ico"));
    }
}
