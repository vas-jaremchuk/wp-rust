//! Application-password authentication for REST requests.
//!
//! Anonymous when the request has no `Authorization` header. A `Basic` header
//! is checked against `_application_passwords`. A bad basic header is 401, not
//! an anonymous request.

use crate::error::RestError;
use axum::http::{HeaderMap, StatusCode, header};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use wp_core::caps::Capabilities;
use wp_core::password;
use wp_core::php::{PhpKey, PhpValue, maybe_unserialize};

/// The user a request runs as. `id` 0 is anonymous.
#[derive(Debug, Clone)]
pub struct Principal {
    pub id: i64,
    pub caps: Capabilities,
}

impl Principal {
    pub fn anonymous() -> Self {
        Self {
            id: 0,
            caps: Capabilities::anonymous(),
        }
    }

    pub fn logged_in(&self) -> bool {
        self.id > 0
    }
}

/// Reads `Authorization: Basic` and loads that user's capabilities.
pub async fn authenticate(db: &wp_db::Db, headers: &HeaderMap) -> Result<Principal, RestError> {
    let Some((username, password)) = basic_credentials(headers)? else {
        return Ok(Principal::anonymous());
    };
    let Some(user) = db.user_by_login(&username).await.map_err(database_error)? else {
        return Err(invalid_application_password());
    };
    let supplied = strip_non_alphanumeric(&password);
    let matched = password_hashes(&user.application_passwords)
        .into_iter()
        .any(|hash| password::check(supplied.as_bytes(), &hash));
    if !matched {
        return Err(invalid_application_password());
    }
    let roles_key = format!("{}user_roles", db.prefix());
    let roles = db
        .option(&roles_key)
        .await
        .map_err(database_error)?
        .unwrap_or_default();
    Ok(Principal {
        id: user.id,
        caps: Capabilities::from_stored(user.capabilities.as_bytes(), roles.as_bytes()),
    })
}

pub fn database_error(err: wp_db::Error) -> RestError {
    tracing::error!(error = %err, "database request failed");
    RestError::new(
        "rest_database_error",
        "The database request failed.",
        StatusCode::INTERNAL_SERVER_ERROR,
    )
}

fn invalid_application_password() -> RestError {
    RestError::new(
        "incorrect_password",
        "The provided password is an invalid application password.",
        StatusCode::UNAUTHORIZED,
    )
}

fn basic_credentials(headers: &HeaderMap) -> Result<Option<(String, String)>, RestError> {
    let Some(value) = headers.get(header::AUTHORIZATION) else {
        return Ok(None);
    };
    let Ok(value) = value.to_str() else {
        return Err(invalid_application_password());
    };
    let Some((scheme, token)) = value.split_once(' ') else {
        return Ok(None);
    };
    if !scheme.eq_ignore_ascii_case("basic") {
        return Ok(None);
    }
    let Ok(bytes) = STANDARD.decode(token.trim()) else {
        return Err(invalid_application_password());
    };
    let Ok(decoded) = String::from_utf8(bytes) else {
        return Err(invalid_application_password());
    };
    let Some((user, password)) = decoded.split_once(':') else {
        return Err(invalid_application_password());
    };
    if user.is_empty() {
        return Err(invalid_application_password());
    }
    Ok(Some((user.to_string(), password.to_string())))
}

/// `wp_authenticate_application_password` strips every non-alphanumeric byte.
fn strip_non_alphanumeric(password: &str) -> String {
    password
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect()
}

fn password_hashes(raw: &str) -> Vec<String> {
    let PhpValue::Array(items) = maybe_unserialize(raw.as_bytes()) else {
        return Vec::new();
    };
    let mut hashes = Vec::new();
    for (_, item) in items {
        let PhpValue::Array(fields) = item else {
            continue;
        };
        for (key, value) in fields {
            let PhpKey::String(name) = key else {
                continue;
            };
            if name.as_slice() == b"password"
                && let PhpValue::String(bytes) = value
                && let Ok(hash) = String::from_utf8(bytes)
            {
                hashes.push(hash);
            }
        }
    }
    hashes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_application_password_verifies() {
        assert!(password::check(
            "FixtureAppPassword0001",
            "$generic$Wl_DY2Tul53WoUWEPMXeKqP47hWuYbDYPi8MkyeE"
        ));
        assert!(password::check(
            strip_non_alphanumeric("Fixture App-Password 0001"),
            "$generic$Wl_DY2Tul53WoUWEPMXeKqP47hWuYbDYPi8MkyeE"
        ));
    }

    #[test]
    fn missing_authorization_is_anonymous() {
        let headers = HeaderMap::new();
        let creds = basic_credentials(&headers).unwrap();
        assert!(creds.is_none());
    }
}
