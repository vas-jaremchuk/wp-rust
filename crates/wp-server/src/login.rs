//! `POST /wp-json/wp-rust/v1/login` and `POST /wp-json/wp-rust/v1/logout`.
//!
//! Login checks the account password (`sanitize_user`, then `wp_authenticate`'s
//! trim, then `wp_check_password`) and stores one application password. The
//! plain password is returned in that response only. Logout deletes the
//! application password that authenticated the request.

use crate::AppState;
use crate::auth::{Principal, current_client_ip, database_error, php_truthy};
use crate::error::RestError;
use axum::Json;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use wp_core::app_password::{append_password, remove_password};
use wp_core::caps::UserGrant;
use wp_core::password::check_trimmed;
use wp_core::user::{is_email, php_empty_str, sanitize_user_for_login};

const FAILURE_LIMIT: usize = 10;
const FAILURE_WINDOW: Duration = Duration::from_secs(15 * 60);
const PASSWORD_LENGTH: usize = 24;
const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

/// Failed login attempts for this process, keyed by peer address and by username.
#[derive(Clone, Default)]
pub struct AttemptLog {
    inner: Arc<Mutex<Attempts>>,
}

#[derive(Default)]
struct Attempts {
    by_ip: HashMap<String, VecDeque<Instant>>,
    by_name: HashMap<String, VecDeque<Instant>>,
}

impl AttemptLog {
    /// True when `ip` or `username` already has 10 failures inside 15 minutes.
    #[must_use]
    pub(crate) fn blocked(&self, ip: &str, username: &str, now: Instant) -> bool {
        let mut attempts = self.lock();
        let ip_count = live_count(&mut attempts.by_ip, ip, now);
        let name_count = if username.is_empty() {
            0
        } else {
            live_count(&mut attempts.by_name, username, now)
        };
        ip_count >= FAILURE_LIMIT || name_count >= FAILURE_LIMIT
    }

    pub(crate) fn record(&self, ip: &str, username: &str, now: Instant) {
        let mut attempts = self.lock();
        push(&mut attempts.by_ip, ip, now);
        if !username.is_empty() {
            push(&mut attempts.by_name, username, now);
        }
        if attempts.by_ip.len() + attempts.by_name.len() > 4_096 {
            prune_map(&mut attempts.by_ip, now);
            prune_map(&mut attempts.by_name, now);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Attempts> {
        self.inner.lock().unwrap_or_else(|err| err.into_inner())
    }
}

fn live_count(map: &mut HashMap<String, VecDeque<Instant>>, key: &str, now: Instant) -> usize {
    let Some(times) = map.get_mut(key) else {
        return 0;
    };
    prune(times, now);
    let count = times.len();
    if count == 0 {
        map.remove(key);
    }
    count
}

fn push(map: &mut HashMap<String, VecDeque<Instant>>, key: &str, now: Instant) {
    let times = map.entry(key.to_string()).or_default();
    prune(times, now);
    times.push_back(now);
}

fn prune(times: &mut VecDeque<Instant>, now: Instant) {
    while times
        .front()
        .is_some_and(|at| now.saturating_duration_since(*at) >= FAILURE_WINDOW)
    {
        times.pop_front();
    }
}

fn prune_map(map: &mut HashMap<String, VecDeque<Instant>>, now: Instant) {
    map.retain(|_, times| {
        prune(times, now);
        !times.is_empty()
    });
}

/// `POST /wp-json/wp-rust/v1/login`.
pub async fn login(State(state): State<AppState>, request: Request) -> Response {
    let bytes = match axum::body::to_bytes(request.into_body(), 64 * 1024).await {
        Ok(bytes) => bytes,
        Err(_) => return invalid_json().into_response(),
    };
    let parsed = match parse_body(&bytes) {
        Ok(parsed) => parsed,
        Err(err) => return err.into_response(),
    };
    let username = sanitize_user_for_login(&parsed.username);
    let password = php_trim_str(&parsed.password).to_string();
    let ip = current_client_ip().unwrap_or_else(|| "unknown".to_string());
    let now = Instant::now();
    if state.login_attempts.blocked(&ip, &username, now) {
        return too_many().into_response();
    }
    // PHP `empty()` is true for `""` and `"0"`. Those are not password guesses.
    if php_empty_str(&username) {
        return empty_username().into_response();
    }
    if php_empty_str(&password) {
        return empty_password().into_response();
    }
    let Some(db) = state.db.clone() else {
        return database_unavailable().into_response();
    };
    let looked_up = match find_user(&db, &username).await {
        Ok(user) => user,
        Err(err) => return err.into_response(),
    };
    let Some(found) = looked_up else {
        state.login_attempts.record(&ip, &username, now);
        return unknown_user(&username).into_response();
    };
    if !check_trimmed(password.as_bytes(), &found.user.password_hash) {
        state.login_attempts.record(&ip, &username, now);
        return incorrect_password(&username, found.by_email, &lost_password_url(&state))
            .into_response();
    }
    let roles_key = format!("{}user_roles", db.prefix());
    let roles_raw = match db.option(&roles_key).await {
        Ok(value) => value.unwrap_or_default(),
        Err(err) => return database_error(err).into_response(),
    };
    let grant = UserGrant::from_stored(found.user.capabilities.as_bytes(), roles_raw.as_bytes());
    if !grant.caps.can("read") {
        return cannot_read().into_response();
    }
    let plain = match random_password() {
        Ok(plain) => plain,
        Err(err) => return err.into_response(),
    };
    let uuid = match random_uuid() {
        Ok(uuid) => uuid,
        Err(err) => return err.into_response(),
    };
    let created = unix_now();
    let name = application_password_name(created);
    let Some(stored) = append_password(
        &found.user.application_passwords,
        &name,
        &plain,
        &uuid,
        created,
    ) else {
        return login_failed().into_response();
    };
    // Authentication ignores application passwords while the option is off.
    // Turn it on before storing the row, so a failure here does not leave a
    // password the response never reveals.
    if let Err(err) = ensure_application_passwords(&db).await {
        return err.into_response();
    }
    if let Err(err) = db
        .set_user_meta(found.user.id, "_application_passwords", &stored)
        .await
    {
        return database_error(err).into_response();
    }
    let capabilities = cap_object(grant.caps.entries());
    Json(json!({
        "user": {
            "id": found.user.id,
            "name": found.user.display_name,
            "slug": found.user.nicename,
            "roles": grant.roles,
            "capabilities": capabilities,
        },
        "app_password": {
            "uuid": uuid,
            "password": plain,
        }
    }))
    .into_response()
}

/// `POST /wp-json/wp-rust/v1/logout`.
pub async fn logout(State(state): State<AppState>, principal: Principal) -> Response {
    if !principal.logged_in() {
        return not_logged_in().into_response();
    }
    let Some(uuid) = principal.app_password else {
        return not_logged_in().into_response();
    };
    let Some(db) = state.db.clone() else {
        return database_unavailable().into_response();
    };
    let raw = match db.user_meta(principal.id, "_application_passwords").await {
        Ok(value) => value.unwrap_or_default(),
        Err(err) => return database_error(err).into_response(),
    };
    let Some(updated) = remove_password(&raw, &uuid) else {
        return Json(json!({ "deleted": true })).into_response();
    };
    if let Err(err) = db
        .set_user_meta(principal.id, "_application_passwords", &updated)
        .await
    {
        return database_error(err).into_response();
    }
    Json(json!({ "deleted": true })).into_response()
}

struct FoundUser {
    user: wp_db::PasswordUser,
    by_email: bool,
}

async fn find_user(db: &wp_db::Db, username: &str) -> Result<Option<FoundUser>, RestError> {
    if let Some(user) = db
        .password_user_by_login(username)
        .await
        .map_err(database_error)?
    {
        return Ok(Some(FoundUser {
            user,
            by_email: false,
        }));
    }
    if is_email(username) {
        let user = db
            .password_user_by_email(username)
            .await
            .map_err(database_error)?;
        return Ok(user.map(|user| FoundUser {
            user,
            by_email: true,
        }));
    }
    Ok(None)
}

async fn ensure_application_passwords(db: &wp_db::Db) -> Result<(), RestError> {
    let current = db
        .option("using_application_passwords")
        .await
        .map_err(database_error)?;
    if php_truthy(current.as_deref()) {
        return Ok(());
    }
    db.set_option("using_application_passwords", "1")
        .await
        .map_err(database_error)
}

struct LoginBody {
    username: String,
    password: String,
}

fn parse_body(bytes: &[u8]) -> Result<LoginBody, RestError> {
    let value: Value = serde_json::from_slice(bytes).map_err(|_| invalid_json())?;
    let Some(object) = value.as_object() else {
        return Err(invalid_json());
    };
    Ok(LoginBody {
        username: json_string(object, "username")?,
        password: json_string(object, "password")?,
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

fn cap_object(entries: &[(String, bool)]) -> Value {
    let mut map = Map::new();
    for (name, enabled) in entries {
        map.insert(name.clone(), Value::Bool(*enabled));
    }
    Value::Object(map)
}

/// `wp-rust admin YYYY-MM-DD` in UTC.
#[must_use]
pub(crate) fn application_password_name(unix: i64) -> String {
    let (year, month, day) = ymd_from_unix(unix);
    format!("wp-rust admin {year:04}-{month:02}-{day:02}")
}

fn ymd_from_unix(seconds: i64) -> (i32, u32, u32) {
    let days = seconds.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    (year as i32, month as u32, day as u32)
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn lost_password_url(state: &AppState) -> String {
    format!(
        "{}/wp-login.php?action=lostpassword",
        state.site.get().url.trim_end_matches('/')
    )
}

fn random_password() -> Result<String, RestError> {
    let mut password = String::with_capacity(PASSWORD_LENGTH);
    for _ in 0..16 {
        let mut buf = [0u8; 32];
        read_random(&mut buf)?;
        for byte in buf {
            if byte < 248 {
                password.push(char::from(ALPHABET[usize::from(byte % 62)]));
                if password.len() == PASSWORD_LENGTH {
                    return Ok(password);
                }
            }
        }
    }
    Err(login_failed())
}

fn random_uuid() -> Result<String, RestError> {
    let mut bytes = [0u8; 16];
    read_random(&mut bytes)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    ))
}

fn read_random(buf: &mut [u8]) -> Result<(), RestError> {
    let mut file = std::fs::File::open("/dev/urandom").map_err(|err| {
        tracing::error!(error = %err, "could not read random bytes");
        login_failed()
    })?;
    file.read_exact(buf).map_err(|err| {
        tracing::error!(error = %err, "could not read random bytes");
        login_failed()
    })?;
    Ok(())
}

/// PHP `trim` with the default mask: space, newline, carriage return, tab, vertical tab, and NUL.
fn php_trim_str(value: &str) -> &str {
    value.trim_matches(|ch: char| matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{000b}' | '\0'))
}

fn invalid_json() -> RestError {
    RestError::new(
        "rest_invalid_json",
        "The request body must be a JSON object.",
        StatusCode::BAD_REQUEST,
    )
}

fn empty_username() -> RestError {
    RestError::new(
        "empty_username",
        "<strong>Error:</strong> The username field is empty.",
        StatusCode::BAD_REQUEST,
    )
}

fn empty_password() -> RestError {
    RestError::new(
        "empty_password",
        "<strong>Error:</strong> The password field is empty.",
        StatusCode::BAD_REQUEST,
    )
}

fn unknown_user(username: &str) -> RestError {
    if is_email(username) {
        RestError::new(
            "invalid_email",
            "Unknown email address. Check again or try your username.",
            StatusCode::UNAUTHORIZED,
        )
    } else {
        RestError::new(
            "invalid_username",
            format!(
                "<strong>Error:</strong> The username <strong>{username}</strong> is not registered on this site. If you are unsure of your username, try your email address instead."
            ),
            StatusCode::UNAUTHORIZED,
        )
    }
}

fn incorrect_password(username: &str, by_email: bool, lost: &str) -> RestError {
    let message = if by_email {
        format!(
            "<strong>Error:</strong> The password you entered for the email address <strong>{username}</strong> is incorrect. <a href=\"{lost}\">Lost your password?</a>"
        )
    } else {
        format!(
            "<strong>Error:</strong> The password you entered for the username <strong>{username}</strong> is incorrect. <a href=\"{lost}\">Lost your password?</a>"
        )
    };
    RestError::new("incorrect_password", message, StatusCode::UNAUTHORIZED)
}

fn cannot_read() -> RestError {
    RestError::new(
        "wp_rust_cannot_read",
        "Sorry, you are not allowed to log in.",
        StatusCode::FORBIDDEN,
    )
}

fn too_many() -> RestError {
    RestError::new(
        "wp_rust_too_many_attempts",
        "Too many failed login attempts. Try again later.",
        StatusCode::TOO_MANY_REQUESTS,
    )
}

fn not_logged_in() -> RestError {
    RestError::new(
        "rest_not_logged_in",
        "You are not currently logged in.",
        StatusCode::UNAUTHORIZED,
    )
}

fn database_unavailable() -> RestError {
    RestError::new(
        "rest_database_error",
        "The database is not connected.",
        StatusCode::INTERNAL_SERVER_ERROR,
    )
}

fn login_failed() -> RestError {
    RestError::new(
        "wp_rust_login_failed",
        "Could not create an application password.",
        StatusCode::INTERNAL_SERVER_ERROR,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_date_name_follows_the_unix_clock() {
        assert_eq!(application_password_name(0), "wp-rust admin 1970-01-01");
        assert_eq!(
            application_password_name(86_400),
            "wp-rust admin 1970-01-02"
        );
        assert_eq!(
            application_password_name(1_704_067_200),
            "wp-rust admin 2024-01-01"
        );
        assert_eq!(
            application_password_name(1_704_067_200 + 59 * 86_400),
            "wp-rust admin 2024-02-29"
        );
        assert_eq!(
            application_password_name(1_704_067_200 + 60 * 86_400),
            "wp-rust admin 2024-03-01"
        );
    }

    #[test]
    fn ten_failures_block_that_ip_and_that_username_until_the_window_passes() {
        let log = AttemptLog::default();
        let start = Instant::now();
        let ip = "203.0.113.5";
        let name = "admin";
        for step in 0..10 {
            let at = start + Duration::from_secs(step);
            assert!(
                !log.blocked(ip, name, at),
                "failure {step} is still allowed"
            );
            log.record(ip, name, at);
        }
        let blocked_at = start + Duration::from_secs(10);
        assert!(log.blocked(ip, name, blocked_at));
        assert!(log.blocked("198.51.100.8", name, blocked_at));
        assert!(log.blocked(ip, "other", blocked_at));
        assert!(!log.blocked("198.51.100.8", "other", blocked_at));
        let expired = start + Duration::from_secs(15 * 60 + 9);
        assert!(!log.blocked(ip, name, expired));
    }
}
