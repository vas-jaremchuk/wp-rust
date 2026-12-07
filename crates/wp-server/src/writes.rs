//! `POST`, `PUT`, `PATCH`, and `DELETE` for `/wp/v2/posts` and `/wp/v2/pages`.
//!
//! Permission errors use the codes from `WP_REST_Posts_Controller`. That
//! controller says "posts" for pages as well. A successful write is one
//! database transaction, then the edit-context document.

use crate::AppState;
use crate::auth::{self, Principal};
use crate::error::{ParamError, RestError};
use crate::posts::{self, edit_document};
use crate::query;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Map, Value, json};
use std::time::{SystemTime, UNIX_EPOCH};
use wp_core::post::{
    PostKind, can_create, can_delete, can_edit, format_mysql_timestamp, rest_post_dates, sticky_ids,
};
use wp_db::{PostInput, PostRow, WriteError};

pub async fn create_post(State(state): State<AppState>, request: Request) -> Response {
    create(state, request, PostKind::Post).await
}

pub async fn create_page(State(state): State<AppState>, request: Request) -> Response {
    create(state, request, PostKind::Page).await
}

pub async fn update_post(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    update(state, id, request, PostKind::Post).await
}

pub async fn update_page(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    update(state, id, request, PostKind::Page).await
}

pub async fn delete_post(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    delete(state, id, request, PostKind::Post).await
}

pub async fn delete_page(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    delete(state, id, request, PostKind::Page).await
}

async fn create(state: AppState, request: Request, kind: PostKind) -> Response {
    let home = state.site.home.clone();
    let headers = request.headers().clone();
    let principal = match posts::principal(&state, &headers).await {
        Ok(principal) => principal,
        Err(err) => return posts::fail(&home, err, None),
    };
    let allow = posts::collection_allow(kind, &principal);
    let body = match read_object(request).await {
        Ok(body) => body,
        Err(err) => return posts::fail(&home, err, Some(allow)),
    };
    if nonzero_id(&body) {
        return posts::fail(
            &home,
            RestError::new(
                "rest_post_exists",
                "Cannot create existing post.",
                StatusCode::BAD_REQUEST,
            ),
            Some(allow),
        );
    }
    if sticky_forbidden(kind, &principal, &body) {
        return posts::fail(&home, cannot_stick(&principal), Some(allow));
    }
    if !can_create(kind, &principal.caps) {
        return posts::fail(&home, cannot_create(&principal), Some(allow));
    }
    let Some(db) = state.db.clone() else {
        return posts::fail(&home, posts::database_unavailable(), Some(allow));
    };
    let input = match prepare_input(&state, &db, &principal, kind, &body, None, None).await {
        Ok(input) => input,
        Err(err) => return posts::fail(&home, err, Some(allow)),
    };
    let id = match db.create_post(&input).await {
        Ok(id) => id,
        Err(err) => return fail_write(&home, err, Some(allow)),
    };
    let document = match edit_document(&state, id, kind, &principal).await {
        Ok((document, _)) => document,
        Err(err) => return posts::fail(&home, err, Some(allow)),
    };
    let location = format!(
        "{}/wp-json/wp/v2/{}/{id}",
        home.trim_end_matches('/'),
        kind.rest_base()
    );
    posts::respond(
        StatusCode::CREATED,
        document,
        Some(allow),
        &[("Location", location), ("Link", posts::api_link(&home))],
    )
}

async fn update(state: AppState, id: String, request: Request, kind: PostKind) -> Response {
    let home = state.site.home.clone();
    if !numeric_id(&id) {
        return posts::fail(&home, posts::no_route(), None);
    }
    let headers = request.headers().clone();
    let principal = match posts::principal(&state, &headers).await {
        Ok(principal) => principal,
        Err(err) => return posts::fail(&home, err, None),
    };
    let body = match read_object(request).await {
        Ok(body) => body,
        Err(err) => return posts::fail(&home, err, None),
    };
    let Ok(id) = id.parse::<i64>() else {
        return posts::fail(&home, invalid_id(), None);
    };
    if id <= 0 {
        return posts::fail(&home, invalid_id(), None);
    }
    let Some(db) = state.db.clone() else {
        return posts::fail(&home, posts::database_unavailable(), None);
    };
    let post = match db.post_by_id(id).await {
        Ok(post) => post,
        Err(err) => return posts::fail(&home, auth::database_error(err), None),
    };
    let Some(post) = post.filter(|post| post.post_type == kind.name()) else {
        return posts::fail(&home, invalid_id(), None);
    };
    let allow = posts::item_methods(kind, principal.id, &principal.caps, &post).join(", ");
    let allow_header = header_if_present(&allow);
    if !can_edit(
        kind,
        principal.id,
        &principal.caps,
        post.author,
        &post.status,
    ) {
        return posts::fail(&home, cannot_edit(&principal), allow_header);
    }
    if sticky_forbidden(kind, &principal, &body) {
        return posts::fail(&home, cannot_stick(&principal), allow_header);
    }
    let input = match prepare_input(
        &state,
        &db,
        &principal,
        kind,
        &body,
        Some(&post.status),
        Some(&post),
    )
    .await
    {
        Ok(input) => input,
        Err(err) => return posts::fail(&home, err, allow_header),
    };
    if let Err(err) = db.update_post(id, &input).await {
        return fail_write(&home, err, allow_header);
    }
    match edit_document(&state, id, kind, &principal).await {
        Ok((document, allow)) => posts::respond(
            StatusCode::OK,
            document,
            header_if_present(&allow),
            &[("Link", posts::api_link(&home))],
        ),
        Err(err) => posts::fail(&home, err, allow_header),
    }
}

async fn delete(state: AppState, id: String, request: Request, kind: PostKind) -> Response {
    let home = state.site.home.clone();
    if !numeric_id(&id) {
        return posts::fail(&home, posts::no_route(), None);
    }
    let headers = request.headers().clone();
    let query = request.uri().query().unwrap_or("").to_string();
    let principal = match posts::principal(&state, &headers).await {
        Ok(principal) => principal,
        Err(err) => return posts::fail(&home, err, None),
    };
    let Ok(id) = id.parse::<i64>() else {
        return posts::fail(&home, invalid_id(), None);
    };
    if id <= 0 {
        return posts::fail(&home, invalid_id(), None);
    }
    let Some(db) = state.db.clone() else {
        return posts::fail(&home, posts::database_unavailable(), None);
    };
    let post = match db.post_by_id(id).await {
        Ok(post) => post,
        Err(err) => return posts::fail(&home, auth::database_error(err), None),
    };
    let Some(post) = post.filter(|post| post.post_type == kind.name()) else {
        return posts::fail(&home, invalid_id(), None);
    };
    let allow = posts::item_methods(kind, principal.id, &principal.caps, &post).join(", ");
    let allow_header = header_if_present(&allow);
    if !can_delete(
        kind,
        principal.id,
        &principal.caps,
        post.author,
        &post.status,
    ) {
        return posts::fail(&home, cannot_delete(&principal), allow_header);
    }
    if force_delete(&query) {
        let previous = match edit_document(&state, id, kind, &principal).await {
            Ok((mut document, _)) => {
                if let Some(object) = document.as_object_mut() {
                    object.remove("_links");
                }
                document
            }
            Err(err) => return posts::fail(&home, err, allow_header),
        };
        if let Err(err) = db.delete_post(id).await {
            return fail_write(&home, err, allow_header);
        }
        return posts::respond(
            StatusCode::OK,
            json!({ "deleted": true, "previous": previous }),
            None,
            &[("Link", posts::api_link(&home))],
        );
    }
    let input = match prepare_input(
        &state,
        &db,
        &principal,
        kind,
        &Map::new(),
        Some(&post.status),
        Some(&post),
    )
    .await
    {
        Ok(input) => input,
        Err(err) => return posts::fail(&home, err, allow_header),
    };
    if let Err(err) = db.trash_post(id, &input).await {
        return fail_write(&home, err, allow_header);
    }
    match edit_document(&state, id, kind, &principal).await {
        Ok((document, allow)) => posts::respond(
            StatusCode::OK,
            document,
            header_if_present(&allow),
            &[("Link", posts::api_link(&home))],
        ),
        Err(err) => posts::fail(&home, err, allow_header),
    }
}

async fn prepare_input(
    state: &AppState,
    db: &wp_db::Db,
    principal: &Principal,
    kind: PostKind,
    body: &Map<String, Value>,
    current_status: Option<&str>,
    post: Option<&PostRow>,
) -> Result<PostInput, RestError> {
    let status = match optional_string(body, "status")? {
        Some(status) => Some(normalize_status(&status, kind, principal, current_status)?),
        None => None,
    };
    reject_password_sticky(db, body, post).await?;
    let (date_local, date_gmt, reset_date) = date_fields(body, state.site.utc_offset_seconds())?;
    let parent = if kind.hierarchical() {
        let parent = optional_i64(body, "parent")?;
        if let Some(parent) = parent
            && parent > 0
            && db
                .post_by_id(parent)
                .await
                .map_err(auth::database_error)?
                .is_none()
        {
            return Err(RestError::new(
                "rest_post_invalid_id",
                "Invalid post parent ID.",
                StatusCode::BAD_REQUEST,
            ));
        }
        parent
    } else {
        None
    };
    let (now_local, now_gmt, now_unix) = now_clock(state.site.utc_offset_seconds());
    let structure = db
        .option("permalink_structure")
        .await
        .map_err(auth::database_error)?
        .unwrap_or_default();
    let comment = db
        .option("default_comment_status")
        .await
        .map_err(auth::database_error)?
        .unwrap_or_else(|| "open".into());
    let ping = db
        .option("default_ping_status")
        .await
        .map_err(auth::database_error)?
        .unwrap_or_else(|| "open".into());
    let category = db
        .option("default_category")
        .await
        .map_err(auth::database_error)?
        .unwrap_or_else(|| "1".into())
        .trim()
        .parse()
        .unwrap_or(1);
    Ok(PostInput {
        user_id: principal.id,
        post_type: kind.name().to_string(),
        hierarchical: kind.hierarchical(),
        title: optional_string(body, "title")?,
        content: optional_string(body, "content")?,
        excerpt: optional_string(body, "excerpt")?,
        status,
        slug: optional_string(body, "slug")?,
        date_local,
        date_gmt,
        reset_date,
        site_offset_seconds: state.site.utc_offset_seconds(),
        password: optional_string(body, "password")?,
        parent,
        menu_order: if kind.supports_page_attributes() {
            optional_i64(body, "menu_order")?
        } else {
            None
        },
        comment_status: discussion_status(body, "comment_status")?,
        ping_status: discussion_status(body, "ping_status")?,
        categories: if kind.supports_taxonomies() {
            optional_i64s(body, "categories")?
        } else {
            None
        },
        tags: if kind.supports_taxonomies() {
            optional_i64s(body, "tags")?
        } else {
            None
        },
        featured_media: optional_i64(body, "featured_media")?,
        sticky: if kind.supports_sticky() {
            optional_bool(body, "sticky")?
        } else {
            None
        },
        now_local,
        now_gmt,
        now_unix,
        permalink_structure: structure,
        home: state.site.home.clone(),
        default_category: category,
        default_comment_status: comment,
        default_ping_status: ping,
    })
}

fn normalize_status(
    status: &str,
    kind: PostKind,
    principal: &Principal,
    current: Option<&str>,
) -> Result<String, RestError> {
    // The schema allows the post's current status even when it is internal.
    if current == Some(status) {
        return Ok(status.to_string());
    }
    let publish = publish_cap(kind);
    match status {
        "draft" | "pending" => Ok(status.to_string()),
        "private" => {
            if principal.caps.can(publish) {
                Ok(status.to_string())
            } else {
                Err(cannot_publish(
                    principal,
                    "Sorry, you are not allowed to create private posts in this post type.",
                ))
            }
        }
        "publish" | "future" => {
            if principal.caps.can(publish) {
                Ok(status.to_string())
            } else {
                Err(cannot_publish(
                    principal,
                    "Sorry, you are not allowed to publish posts in this post type.",
                ))
            }
        }
        _ => Err(invalid_param(
            "status",
            "rest_not_in_enum",
            "status is not one of publish, future, draft, pending, and private.",
        )),
    }
}

fn date_fields(
    body: &Map<String, Value>,
    offset: i32,
) -> Result<(Option<String>, Option<String>, bool), RestError> {
    // A null `date` or `date_gmt` clears both, after any other date in the body.
    let reset = body.get("date").is_some_and(Value::is_null)
        || body.get("date_gmt").is_some_and(Value::is_null);
    if reset {
        return Ok((None, None, true));
    }
    if let Some(value) = body.get("date") {
        let text = value.as_str().ok_or_else(|| invalid_date("date"))?;
        let (local, gmt) =
            rest_post_dates(text, false, offset).ok_or_else(|| invalid_date("date"))?;
        return Ok((Some(local), Some(gmt), false));
    }
    if let Some(value) = body.get("date_gmt") {
        let text = value.as_str().ok_or_else(|| invalid_date("date_gmt"))?;
        let (local, gmt) =
            rest_post_dates(text, true, offset).ok_or_else(|| invalid_date("date_gmt"))?;
        return Ok((Some(local), Some(gmt), false));
    }
    Ok((None, None, false))
}

async fn reject_password_sticky(
    db: &wp_db::Db,
    body: &Map<String, Value>,
    post: Option<&PostRow>,
) -> Result<(), RestError> {
    let password = match body.get("password") {
        Some(Value::String(text)) => text.as_str(),
        Some(Value::Object(fields)) => match fields.get("raw") {
            Some(Value::String(text)) => text.as_str(),
            _ => "",
        },
        _ => "",
    };
    let sticky = body.get("sticky").and_then(Value::as_bool) == Some(true);
    if password.is_empty() && !sticky {
        return Ok(());
    }
    let stored = if post.is_some() {
        sticky_ids(
            db.option("sticky_posts")
                .await
                .map_err(auth::database_error)?
                .as_deref(),
        )
    } else {
        Vec::new()
    };
    if !password.is_empty() && sticky {
        return Err(invalid_field(
            "A post can not be sticky and have a password.",
        ));
    }
    if !password.is_empty() && post.is_some_and(|post| stored.contains(&post.id)) {
        return Err(invalid_field(
            "A sticky post can not be password protected.",
        ));
    }
    if sticky && post.is_some_and(|post| !post.password.is_empty()) {
        return Err(invalid_field(
            "A password protected post can not be set to sticky.",
        ));
    }
    Ok(())
}

fn discussion_status(body: &Map<String, Value>, key: &str) -> Result<Option<String>, RestError> {
    match optional_string(body, key)? {
        None => Ok(None),
        Some(value) if value == "open" || value == "closed" => Ok(Some(value)),
        Some(_) => Err(invalid_param(
            key,
            "rest_not_in_enum",
            "is not one of open, closed.",
        )),
    }
}

fn optional_string(body: &Map<String, Value>, key: &str) -> Result<Option<String>, RestError> {
    let Some(value) = body.get(key) else {
        return Ok(None);
    };
    match value {
        Value::Null => Ok(Some(String::new())),
        Value::String(text) => Ok(Some(text.clone())),
        Value::Object(fields) => match fields.get("raw") {
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(invalid_param(key, "rest_invalid_type", "is not a string.")),
            None => Ok(None),
        },
        _ => Err(invalid_param(key, "rest_invalid_type", "is not a string.")),
    }
}

fn optional_i64(body: &Map<String, Value>, key: &str) -> Result<Option<i64>, RestError> {
    let Some(value) = body.get(key) else {
        return Ok(None);
    };
    value
        .as_i64()
        .map(Some)
        .ok_or_else(|| invalid_param(key, "rest_invalid_type", "is not an integer."))
}

fn optional_bool(body: &Map<String, Value>, key: &str) -> Result<Option<bool>, RestError> {
    let Some(value) = body.get(key) else {
        return Ok(None);
    };
    value
        .as_bool()
        .map(Some)
        .ok_or_else(|| invalid_param(key, "rest_invalid_type", "is not a boolean."))
}

fn optional_i64s(body: &Map<String, Value>, key: &str) -> Result<Option<Vec<i64>>, RestError> {
    let Some(value) = body.get(key) else {
        return Ok(None);
    };
    let Some(items) = value.as_array() else {
        return Err(invalid_param(key, "rest_invalid_type", "is not an array."));
    };
    let mut ids = Vec::with_capacity(items.len());
    for item in items {
        let Some(id) = item.as_i64() else {
            return Err(invalid_param(
                key,
                "rest_invalid_type",
                "is not an array of integers.",
            ));
        };
        ids.push(id);
    }
    Ok(Some(ids))
}

fn nonzero_id(body: &Map<String, Value>) -> bool {
    body.get("id")
        .and_then(Value::as_i64)
        .is_some_and(|id| id != 0)
}

fn sticky_forbidden(kind: PostKind, principal: &Principal, body: &Map<String, Value>) -> bool {
    kind.supports_sticky()
        && body.get("sticky").and_then(Value::as_bool) == Some(true)
        && !principal.caps.can(others_cap(kind))
        && !principal.caps.can(publish_cap(kind))
}

fn force_delete(query: &str) -> bool {
    query::query_pairs(query)
        .iter()
        .any(|(key, value)| key == "force" && matches!(value.as_str(), "true" | "1"))
}

fn numeric_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())
}

fn now_clock(offset_seconds: i32) -> (String, String, i64) {
    let unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0);
    let local = format_mysql_timestamp(unix.saturating_add(i64::from(offset_seconds)));
    let gmt = format_mysql_timestamp(unix);
    (local, gmt, unix)
}

fn publish_cap(kind: PostKind) -> &'static str {
    if kind == PostKind::Page {
        "publish_pages"
    } else {
        "publish_posts"
    }
}

fn others_cap(kind: PostKind) -> &'static str {
    if kind == PostKind::Page {
        "edit_others_pages"
    } else {
        "edit_others_posts"
    }
}

fn auth_status(principal: &Principal) -> StatusCode {
    if principal.logged_in() {
        StatusCode::FORBIDDEN
    } else {
        StatusCode::UNAUTHORIZED
    }
}

fn cannot_create(principal: &Principal) -> RestError {
    RestError::new(
        "rest_cannot_create",
        "Sorry, you are not allowed to create posts as this user.",
        auth_status(principal),
    )
}

fn cannot_edit(principal: &Principal) -> RestError {
    RestError::new(
        "rest_cannot_edit",
        "Sorry, you are not allowed to edit this post.",
        auth_status(principal),
    )
}

fn cannot_delete(principal: &Principal) -> RestError {
    RestError::new(
        "rest_cannot_delete",
        "Sorry, you are not allowed to delete this post.",
        auth_status(principal),
    )
}

fn cannot_stick(principal: &Principal) -> RestError {
    RestError::new(
        "rest_cannot_assign_sticky",
        "Sorry, you are not allowed to make posts sticky.",
        auth_status(principal),
    )
}

fn cannot_publish(principal: &Principal, message: &str) -> RestError {
    RestError::new("rest_cannot_publish", message, auth_status(principal))
}

fn invalid_field(message: &str) -> RestError {
    RestError::new("rest_invalid_field", message, StatusCode::BAD_REQUEST)
}

fn invalid_id() -> RestError {
    RestError::new(
        "rest_post_invalid_id",
        "Invalid post ID.",
        StatusCode::NOT_FOUND,
    )
}

fn invalid_json() -> RestError {
    RestError::new(
        "rest_invalid_json",
        "Invalid JSON body passed.",
        StatusCode::BAD_REQUEST,
    )
}

fn invalid_date(name: &str) -> RestError {
    invalid_param(name, "rest_invalid_date", "Invalid date.")
}

fn invalid_param(name: &str, code: &'static str, message: &str) -> RestError {
    RestError::invalid_params(vec![ParamError {
        name: name.to_string(),
        code,
        message: message.to_string(),
        data: Value::Null,
    }])
}

fn header_if_present(allow: &str) -> Option<&str> {
    if allow.is_empty() { None } else { Some(allow) }
}

fn fail_write(home: &str, err: WriteError, allow: Option<&str>) -> Response {
    let rest = match err {
        WriteError::Database(err) => auth::database_error(err),
        WriteError::InvalidFeaturedMedia => RestError::new(
            "rest_invalid_featured_media",
            "Invalid featured media ID.",
            StatusCode::BAD_REQUEST,
        ),
        WriteError::EmptyContent => RestError::new(
            "empty_content",
            "Content, title, and excerpt are empty.",
            StatusCode::BAD_REQUEST,
        ),
        WriteError::NotFound => invalid_id(),
        WriteError::AlreadyTrashed => RestError::new(
            "rest_already_trashed",
            "The post has already been deleted.",
            StatusCode::GONE,
        ),
    };
    posts::fail(home, rest, allow)
}

async fn read_object(request: Request) -> Result<Map<String, Value>, RestError> {
    let bytes = axum::body::to_bytes(request.into_body(), 1024 * 1024)
        .await
        .map_err(|_| invalid_json())?;
    if bytes.is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_slice::<Value>(&bytes).map_err(|_| invalid_json())? {
        Value::Object(map) => Ok(map),
        _ => Err(invalid_json()),
    }
}
