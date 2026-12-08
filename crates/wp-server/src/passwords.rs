//! `GET` and `DELETE` for `/wp/v2/users/{id}/application-passwords`.
//!
//! The list is the user's `_application_passwords` rows, which is where
//! wp-rust login sessions are stored. The password hash is not returned.
//! Revoke deletes one uuid. Create, update, introspect, and delete-all are
//! not implemented.

use crate::AppState;
use crate::auth::{self, Principal};
use crate::error::RestError;
use crate::posts::{self, fail};
use crate::query;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde_json::{Value, json};
use wp_core::app_password::{self, StoredPassword};

pub async fn list_mine(State(state): State<AppState>, request: Request) -> Response {
    let query = request.uri().query().unwrap_or("").to_string();
    let headers = request.headers().clone();
    serve(&state, UserRef::Me, None, false, &query, &headers).await
}

pub async fn list_user(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    if id == "me" {
        return list_mine(State(state), request).await;
    }
    let query = request.uri().query().unwrap_or("").to_string();
    let headers = request.headers().clone();
    let Some(id) = user_id(&id) else {
        return fail(&state.site.home(), posts::no_route(), None);
    };
    serve(&state, UserRef::Id(id), None, false, &query, &headers).await
}

pub async fn delete_mine(
    State(state): State<AppState>,
    Path(uuid): Path<String>,
    request: Request,
) -> Response {
    let headers = request.headers().clone();
    serve(&state, UserRef::Me, Some(uuid), true, "", &headers).await
}

pub async fn delete_user(
    State(state): State<AppState>,
    Path((id, uuid)): Path<(String, String)>,
    request: Request,
) -> Response {
    if id == "me" {
        return delete_mine(State(state), Path(uuid), request).await;
    }
    let headers = request.headers().clone();
    let Some(id) = user_id(&id) else {
        return fail(&state.site.home(), posts::no_route(), None);
    };
    serve(&state, UserRef::Id(id), Some(uuid), true, "", &headers).await
}

/// `?rest_route=/wp/v2/users/me/application-passwords` and the item form.
/// [`None`] when `path` is some other route. Only GET reaches this through
/// `rest_route`.
pub async fn try_dispatch(
    state: &AppState,
    path: &str,
    query: &str,
    headers: &HeaderMap,
) -> Option<Response> {
    let rest = path.strip_prefix("/wp/v2/users/")?;
    let (user, tail) = if let Some(tail) = rest.strip_prefix("me/application-passwords") {
        (UserRef::Me, tail)
    } else {
        let (id, tail) = rest.split_once('/')?;
        if !id.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let tail = tail.strip_prefix("application-passwords")?;
        let id = id.parse().ok()?;
        (UserRef::Id(id), tail)
    };
    if !(tail.is_empty() || tail.starts_with('/')) {
        return None;
    }
    let uuid = tail.strip_prefix('/').unwrap_or("");
    if uuid.contains('/') {
        return None;
    }
    let uuid = if uuid.is_empty() {
        None
    } else {
        Some(uuid.to_string())
    };
    Some(serve(state, user, uuid, false, query, headers).await)
}

enum UserRef {
    Me,
    Id(i64),
}

async fn serve(
    state: &AppState,
    user: UserRef,
    uuid: Option<String>,
    delete: bool,
    query: &str,
    headers: &HeaderMap,
) -> Response {
    let home = state.site.home();
    let principal = match posts::principal(state, headers).await {
        Ok(principal) => principal,
        Err(err) => return fail(&home, err, None),
    };
    if let Err(err) = query::parse_item(query) {
        return fail(&home, err, Some("GET"));
    }
    if matches!(user, UserRef::Me) && !principal.logged_in() {
        return fail(
            &home,
            RestError::new(
                "rest_not_logged_in",
                "You are not currently logged in.",
                StatusCode::UNAUTHORIZED,
            ),
            Some("GET"),
        );
    }
    let Some(db) = &state.db else {
        return fail(&home, posts::database_unavailable(), Some("GET"));
    };
    let user_id = match resolve_user(db, &principal, &user).await {
        Ok(id) => id,
        Err(err) => return fail(&home, err, Some("GET")),
    };
    let allowed = can_manage(&principal, user_id);
    if !allowed {
        let (code, message) = if delete {
            (
                "rest_cannot_delete_application_password",
                "Sorry, you are not allowed to delete this application password.",
            )
        } else {
            (
                "rest_cannot_list_application_passwords",
                "Sorry, you are not allowed to list application passwords for this user.",
            )
        };
        return fail(
            &home,
            RestError::new(code, message, auth_status(principal.logged_in())),
            Some("GET"),
        );
    }
    match application_passwords_available(db).await {
        Ok(true) => {}
        Ok(false) => {
            return fail(
                &home,
                RestError::new(
                    "application_passwords_disabled",
                    "Application passwords are not available.",
                    StatusCode::NOT_IMPLEMENTED,
                ),
                Some("GET"),
            );
        }
        Err(err) => return fail(&home, err, Some("GET")),
    }
    let raw = match db.user_meta(user_id, "_application_passwords").await {
        Ok(raw) => raw.unwrap_or_default(),
        Err(err) => return fail(&home, auth::database_error(err), Some("GET")),
    };
    let rows = app_password::list_passwords(&raw);
    if let Some(uuid) = uuid.as_deref() {
        let Some(row) = rows.iter().find(|row| row.uuid == uuid) else {
            return fail(
                &home,
                RestError::new(
                    "application_password_not_found",
                    "Could not find an application password with that id.",
                    StatusCode::NOT_FOUND,
                ),
                Some("GET, DELETE"),
            );
        };
        let body = password_json(row);
        if delete {
            let Some(updated) = app_password::remove_password(&raw, uuid) else {
                return fail(
                    &home,
                    RestError::new(
                        "application_password_not_found",
                        "Could not find an application password with that id.",
                        StatusCode::NOT_FOUND,
                    ),
                    Some("GET, DELETE"),
                );
            };
            if let Err(err) = db
                .set_user_meta(user_id, "_application_passwords", &updated)
                .await
            {
                return fail(&home, auth::database_error(err), Some("GET, DELETE"));
            }
        }
        return posts::respond(
            StatusCode::OK,
            body,
            Some("GET, DELETE"),
            &[("Link", posts::api_link(&home))],
        );
    }
    if delete {
        return fail(&home, posts::no_route(), Some("GET"));
    }
    let list = Value::Array(rows.iter().map(password_json).collect());
    posts::respond(
        StatusCode::OK,
        list,
        Some("GET"),
        &[("Link", posts::api_link(&home))],
    )
}

async fn resolve_user(
    db: &wp_db::Db,
    principal: &Principal,
    user: &UserRef,
) -> Result<i64, RestError> {
    match user {
        UserRef::Me => {
            if !principal.logged_in() {
                return Err(RestError::new(
                    "rest_not_logged_in",
                    "You are not currently logged in.",
                    StatusCode::UNAUTHORIZED,
                ));
            }
            Ok(principal.id)
        }
        UserRef::Id(id) => {
            if *id <= 0 {
                return Err(invalid_user());
            }
            match db.public_user(*id).await.map_err(auth::database_error)? {
                Some(_) => Ok(*id),
                None => Err(invalid_user()),
            }
        }
    }
}

fn can_manage(principal: &Principal, user_id: i64) -> bool {
    principal.caps.can("edit_users") || (principal.logged_in() && principal.id == user_id)
}

async fn application_passwords_available(db: &wp_db::Db) -> Result<bool, RestError> {
    match db.option("using_application_passwords").await {
        Ok(raw) => Ok(auth::php_truthy(raw.as_deref())),
        Err(err) => Err(auth::database_error(err)),
    }
}

fn password_json(row: &StoredPassword) -> Value {
    json!({
        "uuid": row.uuid,
        "app_id": row.app_id,
        "name": row.name,
        "created": rfc3339_utc(row.created),
        "last_used": row.last_used.map(rfc3339_utc),
        "last_ip": row.last_ip,
    })
}

/// `gmdate( 'Y-m-d\TH:i:s', $unix )`. No offset, matching the application
/// password controller.
fn rfc3339_utc(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    let seconds = unix.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = seconds / 3600;
    let minute = (seconds % 3600) / 60;
    let second = seconds % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}")
}

fn civil_from_days(days: i64) -> (i32, u32, u32) {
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

fn user_id(id: &str) -> Option<i64> {
    if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    id.parse().ok()
}

fn invalid_user() -> RestError {
    RestError::new(
        "rest_user_invalid_id",
        "Invalid user ID.",
        StatusCode::NOT_FOUND,
    )
}

fn auth_status(logged_in: bool) -> StatusCode {
    if logged_in {
        StatusCode::FORBIDDEN
    } else {
        StatusCode::UNAUTHORIZED
    }
}

#[cfg(test)]
mod tests {
    use super::rfc3339_utc;

    #[test]
    fn utc_timestamps_match_gmdate() {
        assert_eq!(rfc3339_utc(0), "1970-01-01T00:00:00");
        assert_eq!(rfc3339_utc(1_700_000_000), "2023-11-14T22:13:20");
    }
}
