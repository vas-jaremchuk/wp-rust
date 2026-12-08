//! Install API for a database WordPress has not been installed into.
//!
//! `GET /wp-json/wp-rust/v1/setup` reports whether the site exists. `POST`
//! runs [`wp_db::install`] when the body carries the setup token generated at
//! startup (or `WP_SETUP_TOKEN`). The password and the token are never written
//! into an error body. The token is logged once, when the process starts
//! against a database that is not installed.

use crate::AppState;
use crate::error::RestError;
use axum::Json;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use subtle::ConstantTimeEq;
use wp_core::user::validate_username;
use wp_db::install::{InstallParams, install};

const SETUP_PATH: &str = "/wp-admin/setup";

/// Whether this process still has to install WordPress, and the one-time token.
#[derive(Clone)]
pub struct Setup {
    inner: Arc<SetupInner>,
}

struct SetupInner {
    token: Option<String>,
    known_installed: AtomicBool,
    site_loaded: AtomicBool,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            inner: Arc::new(SetupInner {
                token: None,
                known_installed: AtomicBool::new(false),
                site_loaded: AtomicBool::new(false),
            }),
        }
    }
}

impl Setup {
    /// The database was already installed when the process started.
    pub fn installed() -> Self {
        Self {
            inner: Arc::new(SetupInner {
                token: None,
                known_installed: AtomicBool::new(true),
                site_loaded: AtomicBool::new(true),
            }),
        }
    }

    /// A not-installed database. `token` is required on `POST`.
    pub fn required(token: impl Into<String>) -> Self {
        Self {
            inner: Arc::new(SetupInner {
                token: Some(token.into()),
                known_installed: AtomicBool::new(false),
                site_loaded: AtomicBool::new(false),
            }),
        }
    }

    fn known_installed(&self) -> bool {
        self.inner.known_installed.load(Ordering::Acquire)
    }

    fn mark_installed(&self) {
        self.inner.known_installed.store(true, Ordering::Release);
    }

    fn site_loaded(&self) -> bool {
        self.inner.site_loaded.load(Ordering::Acquire)
    }

    fn mark_site_loaded(&self) {
        self.inner.site_loaded.store(true, Ordering::Release);
    }

    fn needs_token(&self) -> bool {
        self.inner.token.is_some() && !self.known_installed()
    }

    fn token_matches(&self, given: &str) -> bool {
        let Some(expected) = &self.inner.token else {
            return false;
        };
        tokens_match(expected, given)
    }
}

/// `WP_SETUP_TOKEN` when it is non-empty, otherwise 32 random bytes as hex.
pub(crate) fn choose_token(configured: Option<String>) -> Result<String, wp_db::Error> {
    if let Some(token) = configured.filter(|value| !value.is_empty()) {
        return Ok(token);
    }
    random_token()
}

fn random_token() -> Result<String, wp_db::Error> {
    let mut bytes = [0u8; 32];
    let mut file = std::fs::File::open("/dev/urandom")
        .map_err(|err| wp_db::Error::Message(format!("could not generate a setup token: {err}")))?;
    file.read_exact(&mut bytes)
        .map_err(|err| wp_db::Error::Message(format!("could not generate a setup token: {err}")))?;
    Ok(hex_encode(&bytes))
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    out
}

fn tokens_match(expected: &str, given: &str) -> bool {
    let expected = expected.as_bytes();
    let given = given.as_bytes();
    if expected.len() != given.len() {
        let _ = expected.ct_eq(expected);
        return false;
    }
    expected.ct_eq(given).into()
}

enum InstallView {
    NoDatabase,
    NotInstalled,
    Installed,
}

/// `GET /wp-json/wp-rust/v1/setup`.
pub async fn status(State(state): State<AppState>) -> Response {
    match install_view(&state).await {
        Ok(InstallView::Installed) => Json(json!({
            "installed": true,
            "needs_token": false,
        }))
        .into_response(),
        Ok(InstallView::NotInstalled) => Json(json!({
            "installed": false,
            "needs_token": state.setup.needs_token(),
        }))
        .into_response(),
        Ok(InstallView::NoDatabase) => Json(json!({
            "installed": false,
            "needs_token": false,
        }))
        .into_response(),
        Err(err) => err.into_response(),
    }
}

/// `POST /wp-json/wp-rust/v1/setup`.
pub async fn create(State(state): State<AppState>, request: Request) -> Response {
    let bytes = match axum::body::to_bytes(request.into_body(), 1024 * 1024).await {
        Ok(bytes) => bytes,
        Err(_) => return invalid_json().into_response(),
    };
    let view = match install_view(&state).await {
        Ok(view) => view,
        Err(err) => return err.into_response(),
    };
    match view {
        InstallView::Installed => return already_installed().into_response(),
        InstallView::NoDatabase => return database_unavailable().into_response(),
        InstallView::NotInstalled => {}
    }
    let request = match parse_body(&bytes) {
        Ok(request) => request,
        Err(err) => return err.into_response(),
    };
    if !state.setup.token_matches(&request.token) {
        return invalid_token().into_response();
    }
    if !validate_username(&request.admin_user) {
        return invalid_username().into_response();
    }
    let Some(db) = state.db.clone() else {
        return database_unavailable().into_response();
    };
    let params = InstallParams {
        title: request.title,
        url: request.url,
        admin_user: request.admin_user,
        admin_email: request.admin_email,
        admin_password: request.admin_password,
        public: request.public,
        sample_content: request.sample_content,
    };
    if let Err(err) = run_install(db, params).await {
        return map_install_error(err).into_response();
    }
    if !remember_installed(&state).await {
        return database_failed().into_response();
    }
    let login_url = login_url(&state.site.get().url);
    (
        StatusCode::CREATED,
        Json(json!({
            "installed": true,
            "login_url": login_url,
        })),
    )
        .into_response()
}

/// Other routes call this while the site might still be missing.
pub(crate) async fn gate(state: &AppState) -> Result<(), RestError> {
    match install_view(state).await? {
        InstallView::NotInstalled => Err(not_installed()),
        InstallView::NoDatabase | InstallView::Installed => Ok(()),
    }
}

async fn install_view(state: &AppState) -> Result<InstallView, RestError> {
    let Some(db) = state.db.clone() else {
        return Ok(InstallView::NoDatabase);
    };
    if state.setup.known_installed() {
        return Ok(InstallView::Installed);
    }
    match query_installed(db).await {
        Ok(true) => {
            if remember_installed(state).await {
                Ok(InstallView::Installed)
            } else {
                Err(database_failed())
            }
        }
        Ok(false) => Ok(InstallView::NotInstalled),
        Err(err) => {
            tracing::error!(error = %err, "could not tell whether the site is installed");
            Err(database_failed())
        }
    }
}

/// Publish the installed site only after its options are loaded.
///
/// Marking the site installed first lets another request pass the gate and
/// answer with the default site while `load_site` is still running.
async fn remember_installed(state: &AppState) -> bool {
    if !state.setup.site_loaded() {
        let Some(db) = &state.db else {
            return false;
        };
        match crate::load_site(db).await {
            Ok(site) => {
                state.site.set(site);
                state.setup.mark_site_loaded();
            }
            Err(err) => {
                tracing::error!(error = %err, "could not read site options after install");
                return false;
            }
        }
    }
    state.setup.mark_installed();
    true
}

struct SetupRequest {
    title: String,
    url: String,
    admin_user: String,
    admin_email: String,
    admin_password: String,
    public: bool,
    sample_content: bool,
    token: String,
}

fn parse_body(bytes: &[u8]) -> Result<SetupRequest, RestError> {
    let value: Value = serde_json::from_slice(bytes).map_err(|_| invalid_json())?;
    let Some(object) = value.as_object() else {
        return Err(invalid_json());
    };
    Ok(SetupRequest {
        title: json_string(object, "title")?,
        url: json_string(object, "url")?,
        admin_user: json_string(object, "admin_user")?,
        admin_email: json_string(object, "admin_email")?,
        admin_password: json_string(object, "admin_password")?,
        public: json_bool(object, "public", true)?,
        sample_content: json_bool(object, "sample_content", false)?,
        token: json_string(object, "token")?,
    })
}

fn json_string(object: &Map<String, Value>, key: &str) -> Result<String, RestError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(value)) => Ok(value.clone()),
        Some(_) => Err(RestError::new(
            "rest_invalid_param",
            format!("{key} must be a string"),
            StatusCode::BAD_REQUEST,
        )),
    }
}

fn json_bool(object: &Map<String, Value>, key: &str, default: bool) -> Result<bool, RestError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(RestError::new(
            "rest_invalid_param",
            format!("{key} must be a boolean"),
            StatusCode::BAD_REQUEST,
        )),
    }
}

fn login_url(site_url: &str) -> String {
    format!("{}/wp-login.php", site_url.trim_end_matches('/'))
}

fn not_installed() -> RestError {
    RestError::new(
        "wp_rust_not_installed",
        "WordPress is not installed. Open /wp-admin/setup.",
        StatusCode::SERVICE_UNAVAILABLE,
    )
    .with_extra("setup", json!(SETUP_PATH))
}

fn invalid_token() -> RestError {
    RestError::new(
        "wp_rust_invalid_setup_token",
        "The setup token is missing or not valid.",
        StatusCode::FORBIDDEN,
    )
}

fn already_installed() -> RestError {
    RestError::new(
        "wp_rust_already_installed",
        "WordPress is already installed.",
        StatusCode::CONFLICT,
    )
}

fn invalid_json() -> RestError {
    RestError::new(
        "rest_invalid_json",
        "The request body must be a JSON object.",
        StatusCode::BAD_REQUEST,
    )
}

fn invalid_username() -> RestError {
    RestError::new(
        "wp_rust_invalid_username",
        "The username is not valid.",
        StatusCode::BAD_REQUEST,
    )
}

fn database_unavailable() -> RestError {
    RestError::new(
        "rest_database_error",
        "The database is not connected.",
        StatusCode::INTERNAL_SERVER_ERROR,
    )
}

fn database_failed() -> RestError {
    RestError::new(
        "rest_database_error",
        "The database request failed.",
        StatusCode::INTERNAL_SERVER_ERROR,
    )
}

async fn query_installed(db: wp_db::Db) -> Result<bool, wp_db::Error> {
    wp_db::install::is_installed(&db).await
}

async fn run_install(db: wp_db::Db, params: InstallParams) -> Result<(), wp_db::Error> {
    // `install` holds a sqlx connection across awaits. That future is not
    // `Send` (the compiler rejects the higher-ranked `Send` bound), so it
    // cannot run as an axum task. `block_on` on this process's multi-thread
    // runtime accepts it. The blocking thread is not a worker, so the pool
    // can still be driven.
    let handle = tokio::runtime::Handle::current();
    let joined = tokio::task::spawn_blocking(move || handle.block_on(install(&db, params))).await;
    match joined {
        Ok(result) => result,
        Err(_) => Err(wp_db::Error::Message("install task failed".into())),
    }
}

fn map_install_error(err: wp_db::Error) -> RestError {
    // Match the installer's own messages. A driver error that mentions a
    // column such as `user_email` must stay a database failure, and the raw
    // text must not be copied into the body.
    match err.to_string().as_str() {
        "already installed" => already_installed(),
        "admin email is invalid" => RestError::new(
            "wp_rust_invalid_email",
            "The email address is not valid.",
            StatusCode::BAD_REQUEST,
        ),
        "admin password is empty" => RestError::new(
            "wp_rust_invalid_password",
            "The password must not be empty.",
            StatusCode::BAD_REQUEST,
        ),
        "url must start with http:// or https://" => RestError::new(
            "wp_rust_invalid_url",
            "The site URL must start with http:// or https://.",
            StatusCode::BAD_REQUEST,
        ),
        "url is longer than 100 characters" => RestError::new(
            "wp_rust_invalid_url",
            "The site URL is too long.",
            StatusCode::BAD_REQUEST,
        ),
        "admin user is empty"
        | "admin user is longer than 60 characters"
        | "admin user nicename is invalid" => invalid_username(),
        other => {
            tracing::error!(error = %other, "install failed");
            database_failed()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_token_is_kept_and_a_blank_one_is_generated() {
        assert_eq!(
            choose_token(Some("operator-token".into())).unwrap(),
            "operator-token"
        );
        let generated = choose_token(Some(String::new())).unwrap();
        assert_eq!(generated.len(), 64);
        assert!(generated.chars().all(|ch| ch.is_ascii_hexdigit()));
        assert!(tokens_match(&generated, &generated));
        assert!(!tokens_match(&generated, "operator-token"));
    }

    #[test]
    fn error_bodies_do_not_carry_a_password_or_token() {
        let not_installed = not_installed();
        assert_eq!(not_installed.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = not_installed.body();
        assert_eq!(body["code"], "wp_rust_not_installed");
        assert_eq!(body["data"]["status"], 503);
        assert_eq!(body["data"]["setup"], SETUP_PATH);
        assert!(body["message"].as_str().unwrap().contains(SETUP_PATH));

        let token = invalid_token().body();
        assert_eq!(token["code"], "wp_rust_invalid_setup_token");
        assert_eq!(token["data"]["status"], 403);
        let text = token.to_string();
        assert!(!text.contains("operator-token"));
        assert!(!text.contains("secret-password"));

        let conflict = already_installed().body();
        assert_eq!(conflict["code"], "wp_rust_already_installed");
        assert_eq!(conflict["data"]["status"], 409);
    }

    #[test]
    fn json_strings_do_not_echo_the_rejected_value() {
        let body = br#"{"title":"Site","url":"http://example.test","admin_password":1}"#;
        let Err(err) = parse_body(body) else {
            panic!("a number is not a string");
        };
        assert_eq!(err.body()["code"], "rest_invalid_param");
        assert!(!err.body().to_string().contains("secret"));
        let Err(missing) = parse_body(b"[]") else {
            panic!("an array is not an object");
        };
        assert_eq!(missing.body()["code"], "rest_invalid_json");
    }

    #[test]
    fn install_errors_do_not_turn_driver_text_into_validation() {
        let email = map_install_error(wp_db::Error::Message("admin email is invalid".into()));
        assert_eq!(email.body()["code"], "wp_rust_invalid_email");
        assert_eq!(email.status(), StatusCode::BAD_REQUEST);

        let password = map_install_error(wp_db::Error::Message("admin password is empty".into()));
        assert_eq!(password.body()["code"], "wp_rust_invalid_password");
        assert!(!password.body().to_string().contains("secret"));

        let too_long = map_install_error(wp_db::Error::Message(
            "url is longer than 100 characters".into(),
        ));
        assert_eq!(too_long.body()["code"], "wp_rust_invalid_url");
        assert_eq!(too_long.body()["message"], "The site URL is too long.");

        let driver = map_install_error(wp_db::Error::Message(
            "Duplicate entry 'secret-password' for key 'user_email'".into(),
        ));
        assert_eq!(driver.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(driver.body()["code"], "rest_database_error");
        let text = driver.body().to_string();
        assert!(!text.contains("secret-password"));
        assert!(!text.contains("user_email"));
    }
}
