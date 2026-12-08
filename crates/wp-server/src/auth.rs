//! Application-password authentication for REST requests.
//!
//! Anonymous when the request has no `Authorization` header. A `Basic` header
//! is checked against `_application_passwords`. A bad basic header is 401, not
//! an anonymous request. Credentials are not written to logs.

use crate::AppState;
use crate::error::RestError;
use axum::extract::ConnectInfo;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use std::future::Future;
use std::net::SocketAddr;
use std::time::{SystemTime, UNIX_EPOCH};
use wp_core::app_password::{matching_uuid, record_usage};
use wp_core::caps::Capabilities;
use wp_core::php::{PhpValue, maybe_unserialize};
use wp_core::user::is_email;

tokio::task_local! {
    static CLIENT_IP: String;
}

/// The user a request runs as. `id` 0 is anonymous.
#[derive(Debug, Clone)]
pub struct Principal {
    pub id: i64,
    pub caps: Capabilities,
    /// UUID of the application password that authenticated this request.
    pub app_password: Option<String>,
}

impl Principal {
    pub fn anonymous() -> Self {
        Self {
            id: 0,
            caps: Capabilities::anonymous(),
            app_password: None,
        }
    }

    pub fn logged_in(&self) -> bool {
        self.id > 0
    }
}

impl FromRequestParts<AppState> for Principal {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        match resolve(state.db.as_ref(), &parts.headers).await {
            Ok(principal) => Ok(principal),
            Err(err) => Err(reject(&state.site.home(), err)),
        }
    }
}

/// Runs `fut` with the request's peer address visible to [`resolve`].
pub async fn with_client_ip<T>(ip: Option<String>, fut: impl Future<Output = T>) -> T {
    match ip {
        Some(ip) => CLIENT_IP.scope(ip, fut).await,
        None => fut.await,
    }
}

/// Peer address for this task, when [`with_client_ip`] installed one.
#[must_use]
pub(crate) fn current_client_ip() -> Option<String> {
    CLIENT_IP.try_with(|ip| ip.clone()).ok()
}

/// `ConnectInfo` inserted by `axum::serve`. Tests that call the router directly
/// have no peer, so `last_ip` stays null.
#[must_use]
pub fn peer_ip(extensions: &axum::http::Extensions) -> Option<String> {
    extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0.ip().to_string())
}

/// Reads `Authorization: Basic` and loads that user's capabilities.
///
/// No header, or a non-Basic scheme, is anonymous. A malformed Basic value is
/// `incorrect_password` before `using_application_passwords` is read. Valid
/// Basic credentials are checked only when that option is set. An unknown
/// login is `invalid_username`, an unknown email is `invalid_email`, and a
/// bad application password is `incorrect_password`.
pub async fn resolve(db: Option<&wp_db::Db>, headers: &HeaderMap) -> Result<Principal, RestError> {
    let Some(db) = db else {
        if headers.get(header::AUTHORIZATION).is_some() {
            return Err(database_unavailable());
        }
        return Ok(Principal::anonymous());
    };
    authenticate(db, headers).await
}

async fn authenticate(db: &wp_db::Db, headers: &HeaderMap) -> Result<Principal, RestError> {
    let parsed = basic_credentials(headers)?;
    let Some((username, password)) = parsed else {
        return Ok(Principal::anonymous());
    };
    // `wp_authenticate_application_password` returns the original user when
    // application passwords are not in use, before the empty-login error.
    let in_use = application_passwords_in_use(db).await?;
    match password_attempt(in_use, &username) {
        PasswordAttempt::Anonymous => return Ok(Principal::anonymous()),
        PasswordAttempt::UnknownUser => return Err(unknown_user(&username)),
        PasswordAttempt::Check => {}
    }
    let user = lookup_user(db, &username).await?;
    let Some(user) = user else {
        return Err(unknown_user(&username));
    };
    let supplied = strip_non_alphanumeric(&password);
    let Some(uuid) = matching_uuid(&user.application_passwords, &supplied) else {
        return Err(incorrect_password());
    };
    let roles_key = format!("{}user_roles", db.prefix());
    let roles = db
        .option(&roles_key)
        .await
        .map_err(database_error)?
        .unwrap_or_default();
    record_password_use(db, &user, &uuid).await;
    Ok(Principal {
        id: user.id,
        caps: Capabilities::from_stored(user.capabilities.as_bytes(), roles.as_bytes()),
        app_password: Some(uuid),
    })
}

async fn lookup_user(db: &wp_db::Db, username: &str) -> Result<Option<wp_db::DbUser>, RestError> {
    if let Some(user) = db.user_by_login(username).await.map_err(database_error)? {
        return Ok(Some(user));
    }
    if is_email(username) {
        return db.user_by_email(username).await.map_err(database_error);
    }
    Ok(None)
}

async fn application_passwords_in_use(db: &wp_db::Db) -> Result<bool, RestError> {
    let raw = db
        .option("using_application_passwords")
        .await
        .map_err(database_error)?;
    Ok(php_truthy(raw.as_deref()))
}

/// `get_option` in boolean context, after `maybe_unserialize`.
pub(crate) fn php_truthy(raw: Option<&str>) -> bool {
    let Some(raw) = raw else {
        return false;
    };
    match maybe_unserialize(raw.as_bytes()) {
        PhpValue::Null | PhpValue::Bool(false) | PhpValue::Int(0) => false,
        PhpValue::String(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            !text.is_empty() && text != "0"
        }
        PhpValue::Array(items) => !items.is_empty(),
        PhpValue::Float(value) => value != 0.0,
        _ => true,
    }
}

async fn record_password_use(db: &wp_db::Db, user: &wp_db::DbUser, uuid: &str) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0);
    let ip = CLIENT_IP.try_with(|ip| ip.clone()).ok();
    let Some(updated) = record_usage(&user.application_passwords, uuid, now, ip.as_deref()) else {
        return;
    };
    // WordPress authenticates even when the usage write fails. The error is
    // the database failure, not the password.
    if let Err(err) = db
        .set_user_meta(user.id, "_application_passwords", &updated)
        .await
    {
        tracing::error!(
            user_id = user.id,
            error = %err,
            "could not record application password use"
        );
    }
}

pub fn database_error(err: wp_db::Error) -> RestError {
    tracing::error!(error = %err, "database request failed");
    RestError::new(
        "rest_database_error",
        "The database request failed.",
        StatusCode::INTERNAL_SERVER_ERROR,
    )
}

fn database_unavailable() -> RestError {
    RestError::new(
        "rest_database_error",
        "The database is not connected.",
        StatusCode::INTERNAL_SERVER_ERROR,
    )
}

fn unknown_user(username: &str) -> RestError {
    if is_email(username) {
        RestError::new(
            "invalid_email",
            " Error: Unknown email address. Check again or try your username.",
            StatusCode::UNAUTHORIZED,
        )
    } else {
        RestError::new(
            "invalid_username",
            " Error: Unknown username. Check again or try your email address.",
            StatusCode::UNAUTHORIZED,
        )
    }
}

fn incorrect_password() -> RestError {
    RestError::new(
        "incorrect_password",
        "The provided password is an invalid application password.",
        StatusCode::UNAUTHORIZED,
    )
}

fn reject(home: &str, err: RestError) -> Response {
    let mut response = err.into_response();
    let link = format!(
        "<{}/wp-json/>; rel=\"https://api.w.org/\"",
        home.trim_end_matches('/')
    );
    if let Ok(value) = HeaderValue::from_str(&link) {
        response.headers_mut().insert(header::LINK, value);
    }
    response
}

fn basic_credentials(headers: &HeaderMap) -> Result<Option<(String, String)>, RestError> {
    let Some(value) = headers.get(header::AUTHORIZATION) else {
        return Ok(None);
    };
    let Ok(value) = value.to_str() else {
        return Err(incorrect_password());
    };
    let Some((scheme, token)) = value.split_once(' ') else {
        return Ok(None);
    };
    if !scheme.eq_ignore_ascii_case("basic") {
        return Ok(None);
    }
    let Ok(bytes) = STANDARD.decode(token.trim()) else {
        return Err(incorrect_password());
    };
    let Ok(decoded) = String::from_utf8(bytes) else {
        return Err(incorrect_password());
    };
    let Some((user, password)) = decoded.split_once(':') else {
        return Err(incorrect_password());
    };
    Ok(Some((user.to_string(), password.to_string())))
}

/// What to do with a parsed Basic pair once `using_application_passwords` is known.
enum PasswordAttempt {
    /// The option is off: WordPress ignores the header.
    Anonymous,
    /// The option is on and the login is empty: `invalid_username`.
    UnknownUser,
    /// Look the account up and check the application password.
    Check,
}

/// `is_in_use` is checked before the empty-login error. A disabled option
/// stays anonymous even when the username is empty.
fn password_attempt(in_use: bool, username: &str) -> PasswordAttempt {
    if !in_use {
        return PasswordAttempt::Anonymous;
    }
    if username.is_empty() {
        return PasswordAttempt::UnknownUser;
    }
    PasswordAttempt::Check
}

/// `wp_authenticate_application_password` strips every non-alphanumeric byte.
fn strip_non_alphanumeric(password: &str) -> String {
    password
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_authorization_is_anonymous() {
        let headers = HeaderMap::new();
        let creds = basic_credentials(&headers).unwrap();
        assert!(creds.is_none());
    }

    #[test]
    fn spaces_in_the_password_are_stripped_before_the_check() {
        assert_eq!(
            strip_non_alphanumeric("Fixture App-Password 0001"),
            "FixtureAppPassword0001"
        );
    }

    #[test]
    fn unknown_user_codes_follow_is_email() {
        assert_eq!(unknown_user("nobody").body()["code"], "invalid_username");
        assert_eq!(
            unknown_user("nobody").body()["message"],
            " Error: Unknown username. Check again or try your email address."
        );
        assert_eq!(
            unknown_user("nobody@wp.test").body()["code"],
            "invalid_email"
        );
        assert_eq!(incorrect_password().body()["code"], "incorrect_password");
        assert_eq!(incorrect_password().status(), StatusCode::UNAUTHORIZED);
    }

    #[test]
    fn application_password_option_uses_php_truthiness() {
        assert!(!php_truthy(None));
        assert!(!php_truthy(Some("")));
        assert!(!php_truthy(Some("0")));
        assert!(php_truthy(Some("1")));
        assert!(php_truthy(Some("false")));
    }

    #[test]
    fn disabled_application_passwords_ignore_an_empty_login() {
        assert!(matches!(
            password_attempt(false, ""),
            PasswordAttempt::Anonymous
        ));
        assert!(matches!(
            password_attempt(false, "editor"),
            PasswordAttempt::Anonymous
        ));
        assert!(matches!(
            password_attempt(true, ""),
            PasswordAttempt::UnknownUser
        ));
        assert!(matches!(
            password_attempt(true, "editor"),
            PasswordAttempt::Check
        ));
    }
}
