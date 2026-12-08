//! HTTP layer. Routes follow WordPress URLs so existing clients keep working.

mod admin;
mod auth;
mod comments;
mod cors;
mod error;
pub mod install_cli;
mod login;
mod media;
mod passwords;
mod posts;
mod query;
mod setup;
mod term_writes;
mod terms;
mod users;
mod writes;

pub use setup::Setup;

use axum::middleware::Next;
use axum::response::IntoResponse;
use axum::{
    Json, Router,
    extract::Request,
    extract::State,
    middleware,
    routing::{delete, get, post},
};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use wp_core::{RawSiteOptions, SiteInfo};

/// Namespaces WordPress 6.8 core registers on the fixture site, in that order.
/// `routes` stays limited to endpoints this server implements.
const NAMESPACES: &[&str] = &[
    "oembed/1.0",
    "wp/v2",
    "wp-site-health/v1",
    "wp-block-editor/v1",
];

#[derive(Clone)]
pub struct AppState {
    pub site: SiteHandle,
    /// `None` when the process was started with `WP_NO_DB=1`.
    pub db: Option<wp_db::Db>,
    pub setup: setup::Setup,
    /// `WP_ADMIN_ORIGIN`, when it is an http(s) origin the browser admin may use.
    pub admin_origin: Option<String>,
    pub login_attempts: login::AttemptLog,
    /// Built admin files (`WP_ADMIN_DIR`, default `admin/dist`).
    pub admin_dir: PathBuf,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            site: SiteHandle::default(),
            db: None,
            setup: setup::Setup::default(),
            admin_origin: None,
            login_attempts: login::AttemptLog::default(),
            admin_dir: parse_admin_dir(None),
        }
    }
}

/// Site options that can be replaced after install without restarting.
#[derive(Clone)]
pub struct SiteHandle {
    inner: Arc<RwLock<SiteInfo>>,
}

impl Default for SiteHandle {
    fn default() -> Self {
        Self::new(SiteInfo::default())
    }
}

impl SiteHandle {
    pub fn new(site: SiteInfo) -> Self {
        Self {
            inner: Arc::new(RwLock::new(site)),
        }
    }

    pub fn get(&self) -> SiteInfo {
        self.inner
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    pub fn set(&self, site: SiteInfo) {
        *self.inner.write().unwrap_or_else(|err| err.into_inner()) = site;
    }

    pub fn home(&self) -> String {
        self.get().home
    }

    pub fn utc_offset_seconds(&self) -> i32 {
        self.get().utc_offset_seconds()
    }
}

pub fn app(state: AppState) -> Router {
    let gated = Router::new()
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
        .route(
            "/wp-json/wp/v2/categories",
            get(terms::list_categories).post(term_writes::create_category),
        )
        .route(
            "/wp-json/wp/v2/categories/",
            get(terms::list_categories).post(term_writes::create_category),
        )
        .route(
            "/wp-json/wp/v2/categories/{id}",
            get(terms::get_category)
                .post(term_writes::update_category)
                .put(term_writes::update_category)
                .patch(term_writes::update_category)
                .delete(term_writes::delete_category),
        )
        .route(
            "/wp-json/wp/v2/categories/{id}/",
            get(terms::get_category)
                .post(term_writes::update_category)
                .put(term_writes::update_category)
                .patch(term_writes::update_category)
                .delete(term_writes::delete_category),
        )
        .route(
            "/wp-json/wp/v2/tags",
            get(terms::list_tags).post(term_writes::create_tag),
        )
        .route(
            "/wp-json/wp/v2/tags/",
            get(terms::list_tags).post(term_writes::create_tag),
        )
        .route(
            "/wp-json/wp/v2/tags/{id}",
            get(terms::get_tag)
                .post(term_writes::update_tag)
                .put(term_writes::update_tag)
                .patch(term_writes::update_tag)
                .delete(term_writes::delete_tag),
        )
        .route(
            "/wp-json/wp/v2/tags/{id}/",
            get(terms::get_tag)
                .post(term_writes::update_tag)
                .put(term_writes::update_tag)
                .patch(term_writes::update_tag)
                .delete(term_writes::delete_tag),
        )
        .route("/wp-json/wp/v2/users", get(users::list_users))
        .route("/wp-json/wp/v2/users/", get(users::list_users))
        .route("/wp-json/wp/v2/users/me", get(users::current_user))
        .route("/wp-json/wp/v2/users/me/", get(users::current_user))
        .route(
            "/wp-json/wp/v2/users/me/application-passwords",
            get(passwords::list_mine),
        )
        .route(
            "/wp-json/wp/v2/users/me/application-passwords/",
            get(passwords::list_mine),
        )
        .route(
            "/wp-json/wp/v2/users/me/application-passwords/{uuid}",
            delete(passwords::delete_mine),
        )
        .route(
            "/wp-json/wp/v2/users/me/application-passwords/{uuid}/",
            delete(passwords::delete_mine),
        )
        .route(
            "/wp-json/wp/v2/users/{id}/application-passwords",
            get(passwords::list_user),
        )
        .route(
            "/wp-json/wp/v2/users/{id}/application-passwords/",
            get(passwords::list_user),
        )
        .route(
            "/wp-json/wp/v2/users/{id}/application-passwords/{uuid}",
            delete(passwords::delete_user),
        )
        .route(
            "/wp-json/wp/v2/users/{id}/application-passwords/{uuid}/",
            delete(passwords::delete_user),
        )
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
        .route("/wp-json/wp-rust/v1/login", post(login::login))
        .route("/wp-json/wp-rust/v1/login/", post(login::login))
        .route("/wp-json/wp-rust/v1/logout", post(login::logout))
        .route("/wp-json/wp-rust/v1/logout/", post(login::logout))
        .route("/", get(posts::rest_route))
        .route("/index.php", get(posts::rest_route))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            reject_if_not_installed,
        ));

    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route(
            "/wp-json/wp-rust/v1/setup",
            get(setup::status).post(setup::create),
        )
        .route(
            "/wp-json/wp-rust/v1/setup/",
            get(setup::status).post(setup::create),
        )
        .merge(gated)
        .merge(admin::router())
        .layer(middleware::from_fn_with_state(state.clone(), cors::attach))
        .layer(middleware::from_fn(attach_client_ip))
        .with_state(state)
}

/// Defined routes other than `/healthz` and the setup API.
async fn reject_if_not_installed(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> axum::response::Response {
    match setup::gate(&state).await {
        Ok(()) => next.run(request).await,
        Err(err) => err.into_response(),
    }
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
    let admin_origin = admin_origin_from_env();
    let admin_dir = admin_dir_from_env();
    if skip_database(std::env::var("WP_NO_DB").ok().as_deref()) {
        tracing::info!("WP_NO_DB=1; serving without a database");
        return Ok(AppState {
            admin_origin,
            admin_dir,
            ..AppState::default()
        });
    }
    let config = wp_db::Config::from_env()?;
    let db = wp_db::Db::connect(&config).await?;
    if wp_db::install::is_installed(&db).await? {
        let site = load_site(&db).await?;
        tracing::info!(prefix = db.prefix(), "connected to the WordPress database");
        return Ok(AppState {
            site: SiteHandle::new(site),
            db: Some(db),
            setup: setup::Setup::installed(),
            admin_origin: admin_origin.clone(),
            admin_dir: admin_dir.clone(),
            ..AppState::default()
        });
    }
    let token = setup::choose_token(std::env::var("WP_SETUP_TOKEN").ok())?;
    // Logged once so the operator can copy it into the setup form. Error
    // responses and later log lines do not include it.
    tracing::info!("WordPress is not installed. Setup token: {token}");
    tracing::info!(prefix = db.prefix(), "connected to the WordPress database");
    Ok(AppState {
        site: SiteHandle::default(),
        db: Some(db),
        setup: setup::Setup::required(token),
        admin_origin,
        admin_dir,
        ..AppState::default()
    })
}

fn admin_origin_from_env() -> Option<String> {
    cors::parse_admin_origin(std::env::var("WP_ADMIN_ORIGIN").ok().as_deref())
}

fn admin_dir_from_env() -> PathBuf {
    parse_admin_dir(std::env::var("WP_ADMIN_DIR").ok().as_deref())
}

/// `WP_ADMIN_DIR` when it is non-empty after trimming. Otherwise `admin/dist`.
fn parse_admin_dir(raw: Option<&str>) -> PathBuf {
    match raw.map(str::trim) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => PathBuf::from("admin/dist"),
    }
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
    let site = state.site.get();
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

    #[test]
    fn admin_dir_defaults_and_trims() {
        assert_eq!(parse_admin_dir(None), PathBuf::from("admin/dist"));
        assert_eq!(parse_admin_dir(Some("")), PathBuf::from("admin/dist"));
        assert_eq!(parse_admin_dir(Some("  ")), PathBuf::from("admin/dist"));
        assert_eq!(
            parse_admin_dir(Some(" /var/lib/wp-admin ")),
            PathBuf::from("/var/lib/wp-admin")
        );
    }
}
