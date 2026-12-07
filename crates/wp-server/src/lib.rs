//! HTTP layer. Routes follow WordPress URLs so existing clients keep working.

mod auth;
mod comments;
mod error;
mod media;
mod posts;
mod query;
mod terms;
mod users;
mod writes;

use axum::middleware::Next;
use axum::{Json, Router, extract::Request, extract::State, middleware, routing::get};
use serde_json::{Value, json};
use std::sync::Arc;
use wp_core::{RawSiteOptions, SiteInfo};

/// Namespaces WordPress 6.8 core registers on the fixture site, in that order.
/// `routes` stays limited to endpoints this server implements.
const NAMESPACES: &[&str] = &[
    "oembed/1.0",
    "wp/v2",
    "wp-site-health/v1",
    "wp-block-editor/v1",
];

#[derive(Clone, Default)]
pub struct AppState {
    pub site: Arc<SiteInfo>,
    /// `None` when the process was started with `WP_NO_DB=1`.
    pub db: Option<wp_db::Db>,
}

pub fn app(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/wp-json", get(rest_index))
        .route("/wp-json/", get(rest_index))
        .route(
            "/wp-json/wp/v2/posts",
            get(posts::list_posts).post(writes::create_post),
        )
        .route(
            "/wp-json/wp/v2/posts/",
            get(posts::list_posts).post(writes::create_post),
        )
        .route(
            "/wp-json/wp/v2/posts/{id}",
            get(posts::get_post)
                .post(writes::update_post)
                .put(writes::update_post)
                .patch(writes::update_post)
                .delete(writes::delete_post),
        )
        .route(
            "/wp-json/wp/v2/posts/{id}/",
            get(posts::get_post)
                .post(writes::update_post)
                .put(writes::update_post)
                .patch(writes::update_post)
                .delete(writes::delete_post),
        )
        .route(
            "/wp-json/wp/v2/pages",
            get(posts::list_pages).post(writes::create_page),
        )
        .route(
            "/wp-json/wp/v2/pages/",
            get(posts::list_pages).post(writes::create_page),
        )
        .route(
            "/wp-json/wp/v2/pages/{id}",
            get(posts::get_page)
                .post(writes::update_page)
                .put(writes::update_page)
                .patch(writes::update_page)
                .delete(writes::delete_page),
        )
        .route(
            "/wp-json/wp/v2/pages/{id}/",
            get(posts::get_page)
                .post(writes::update_page)
                .put(writes::update_page)
                .patch(writes::update_page)
                .delete(writes::delete_page),
        )
        .route("/wp-json/wp/v2/categories", get(terms::list_categories))
        .route("/wp-json/wp/v2/categories/", get(terms::list_categories))
        .route("/wp-json/wp/v2/categories/{id}", get(terms::get_category))
        .route("/wp-json/wp/v2/categories/{id}/", get(terms::get_category))
        .route("/wp-json/wp/v2/tags", get(terms::list_tags))
        .route("/wp-json/wp/v2/tags/", get(terms::list_tags))
        .route("/wp-json/wp/v2/tags/{id}", get(terms::get_tag))
        .route("/wp-json/wp/v2/tags/{id}/", get(terms::get_tag))
        .route("/wp-json/wp/v2/users", get(users::list_users))
        .route("/wp-json/wp/v2/users/", get(users::list_users))
        .route("/wp-json/wp/v2/users/me", get(users::current_user))
        .route("/wp-json/wp/v2/users/me/", get(users::current_user))
        .route("/wp-json/wp/v2/users/{id}", get(users::get_user))
        .route("/wp-json/wp/v2/users/{id}/", get(users::get_user))
        .route("/wp-json/wp/v2/media", get(media::list_media))
        .route("/wp-json/wp/v2/media/", get(media::list_media))
        .route("/wp-json/wp/v2/media/{id}", get(media::get_media))
        .route("/wp-json/wp/v2/media/{id}/", get(media::get_media))
        .route("/wp-json/wp/v2/comments", get(comments::list_comments))
        .route("/wp-json/wp/v2/comments/", get(comments::list_comments))
        .route("/wp-json/wp/v2/comments/{id}", get(comments::get_comment))
        .route("/wp-json/wp/v2/comments/{id}/", get(comments::get_comment))
        .route("/", get(posts::rest_route))
        .route("/index.php", get(posts::rest_route))
        .layer(middleware::from_fn(attach_client_ip))
        .with_state(state)
}

/// Makes the connection address available while the handler authenticates.
async fn attach_client_ip(request: Request, next: Next) -> axum::response::Response {
    let ip = auth::peer_ip(request.extensions());
    auth::with_client_ip(ip, next.run(request)).await
}

/// `WP_NO_DB=1` starts the server without connecting. Any other value connects.
pub fn skip_database(flag: Option<&str>) -> bool {
    flag == Some("1")
}

/// Loads [`AppState`] from the environment.
///
/// `WP_NO_DB=1` keeps the built-in site and does not open a database, so tests
/// that only need `/healthz` can run without MariaDB. Otherwise `DB_*` and
/// `WP_TABLE_PREFIX` are required.
pub async fn state_from_env() -> Result<AppState, wp_db::Error> {
    if skip_database(std::env::var("WP_NO_DB").ok().as_deref()) {
        tracing::info!("WP_NO_DB=1; serving without a database");
        return Ok(AppState::default());
    }
    let config = wp_db::Config::from_env()?;
    let db = wp_db::Db::connect(&config).await?;
    tracing::info!(prefix = db.prefix(), "connected to the WordPress database");
    let site = load_site(&db).await?;
    Ok(AppState {
        site: Arc::new(site),
        db: Some(db),
    })
}

/// Site fields `GET /wp-json` reads from options.
pub async fn load_site(db: &wp_db::Db) -> Result<SiteInfo, wp_db::Error> {
    let blogname = raw_option(db, "blogname").await?;
    let blogdescription = raw_option(db, "blogdescription").await?;
    let siteurl = raw_option(db, "siteurl").await?;
    let home = raw_option(db, "home").await?;
    let gmt_offset = raw_option(db, "gmt_offset").await?;
    let timezone_string = raw_option(db, "timezone_string").await?;
    Ok(SiteInfo::from_raw_options(RawSiteOptions {
        blogname: &blogname,
        blogdescription: &blogdescription,
        siteurl: &siteurl,
        home: &home,
        gmt_offset: &gmt_offset,
        timezone_string: &timezone_string,
    }))
}

async fn raw_option(db: &wp_db::Db, name: &str) -> Result<String, wp_db::Error> {
    Ok(db.option(name).await?.unwrap_or_default())
}

/// `GET /wp-json`: the REST API discovery document (`WP_REST_Server::get_index`).
async fn rest_index(State(state): State<AppState>) -> Json<Value> {
    let site = &state.site;
    Json(json!({
        "name": site.name,
        "description": site.description,
        "url": site.url,
        "home": site.home,
        "gmt_offset": site.gmt_offset,
        "timezone_string": site.timezone_string,
        "namespaces": NAMESPACES,
        "authentication": [],
        "routes": {},
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_db_flag_is_only_the_digit_one() {
        assert!(skip_database(Some("1")));
        assert!(!skip_database(Some("0")));
        assert!(!skip_database(Some("true")));
        assert!(!skip_database(Some("")));
        assert!(!skip_database(None));
    }
}
