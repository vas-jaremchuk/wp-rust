//! `POST`, `PUT`, `PATCH`, and `DELETE` for `/wp/v2/categories` and `/wp/v2/tags`.
//!
//! Create permission matches the collection `Allow` header: categories need
//! `manage_categories`, tags need `edit_posts`. Update and delete need
//! `manage_categories` (`edit_terms` / `delete_terms`). Terms do not trash:
//! `DELETE` without `force=true` is 501. Deleting a category reassigns its
//! posts to the default category.

use crate::AppState;
use crate::auth::Principal;
use crate::error::{ParamError, RestError};
use crate::posts::{self, fail};
use crate::terms::{self, Taxonomy};
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Map, Value, json};
use wp_core::term::{sanitize_term_name, sanitize_title};
use wp_db::{NewTerm, TermChanges, TermWriteError};

pub async fn create_category(State(state): State<AppState>, request: Request) -> Response {
    create(state, request, Taxonomy::Category).await
}

pub async fn create_tag(State(state): State<AppState>, request: Request) -> Response {
    create(state, request, Taxonomy::Tag).await
}

pub async fn update_category(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    update(state, id, request, Taxonomy::Category).await
}

pub async fn update_tag(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    update(state, id, request, Taxonomy::Tag).await
}

pub async fn delete_category(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    delete(state, id, request, Taxonomy::Category).await
}

pub async fn delete_tag(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    delete(state, id, request, Taxonomy::Tag).await
}

async fn create(state: AppState, request: Request, taxonomy: Taxonomy) -> Response {
    let home = state.site.home();
    let headers = request.headers().clone();
    let principal = match posts::principal(&state, &headers).await {
        Ok(principal) => principal,
        Err(err) => return fail(&home, err, None),
    };
    let allow = terms::collection_allow_header(true, terms::can_create(taxonomy, &principal.caps));
    if !terms::can_create(taxonomy, &principal.caps) {
        return fail(&home, cannot_create(&principal), allow);
    }
    let body = match read_object(request).await {
        Ok(body) => body,
        Err(err) => return fail(&home, err, allow),
    };
    let Some(db) = state.db.clone() else {
        return fail(&home, posts::database_unavailable(), allow);
    };
    let input = match prepare_new(taxonomy, &body) {
        Ok(input) => input,
        Err(err) => return fail(&home, err, allow),
    };
    let id = match db.insert_term(&input).await {
        Ok(id) => id,
        Err(err) => return fail(&home, map_write(err), allow),
    };
    let document = match terms::term_body(&state, taxonomy, id, true).await {
        Ok(document) => document,
        Err(err) => return fail(&home, err, allow),
    };
    let location = format!(
        "{}/wp-json/wp/v2/{}/{id}",
        home.trim_end_matches('/'),
        taxonomy.rest_base()
    );
    posts::respond(
        StatusCode::CREATED,
        document,
        allow,
        &[("Location", location), ("Link", posts::api_link(&home))],
    )
}

async fn update(state: AppState, id: String, request: Request, taxonomy: Taxonomy) -> Response {
    let home = state.site.home();
    let headers = request.headers().clone();
    let principal = match posts::principal(&state, &headers).await {
        Ok(principal) => principal,
        Err(err) => return fail(&home, err, None),
    };
    let Some(id) = term_id(&id) else {
        return fail(&home, posts::no_route(), None);
    };
    let Some(db) = state.db.clone() else {
        return fail(&home, posts::database_unavailable(), None);
    };
    let exists = match db.term_by_id(taxonomy.name(), id).await {
        Ok(term) => term.is_some(),
        Err(err) => return fail(&home, crate::auth::database_error(err), None),
    };
    if !exists {
        return fail(&home, terms::missing_term(), None);
    }
    let can_modify = terms::can_edit_terms(&principal.caps);
    let allow = terms::item_methods(true, false, can_modify);
    if !can_modify {
        return fail(&home, cannot_update(&principal), allow);
    }
    let body = match read_object(request).await {
        Ok(body) => body,
        Err(err) => return fail(&home, err, allow),
    };
    let input = match prepare_changes(taxonomy, &body) {
        Ok(input) => input,
        Err(err) => return fail(&home, err, allow),
    };
    if let Err(err) = db.update_term(id, &input).await {
        return fail(&home, map_write(err), allow);
    }
    let document = match terms::term_body(&state, taxonomy, id, true).await {
        Ok(document) => document,
        Err(err) => return fail(&home, err, allow),
    };
    posts::respond(
        StatusCode::OK,
        document,
        allow,
        &[("Link", posts::api_link(&home))],
    )
}

async fn delete(state: AppState, id: String, request: Request, taxonomy: Taxonomy) -> Response {
    let home = state.site.home();
    let query = request.uri().query().unwrap_or("").to_string();
    let headers = request.headers().clone();
    let principal = match posts::principal(&state, &headers).await {
        Ok(principal) => principal,
        Err(err) => return fail(&home, err, None),
    };
    let Some(id) = term_id(&id) else {
        return fail(&home, posts::no_route(), None);
    };
    let Some(db) = state.db.clone() else {
        return fail(&home, posts::database_unavailable(), None);
    };
    let exists = match db.term_by_id(taxonomy.name(), id).await {
        Ok(term) => term.is_some(),
        Err(err) => return fail(&home, crate::auth::database_error(err), None),
    };
    if !exists {
        return fail(&home, terms::missing_term(), None);
    }
    let can_modify = terms::can_edit_terms(&principal.caps);
    let allow = terms::item_methods(true, false, can_modify);
    if !can_modify {
        return fail(&home, cannot_delete(&principal), allow);
    }
    if !force_true(&query) {
        return fail(
            &home,
            RestError::new(
                "rest_trash_not_supported",
                "Terms do not support trashing. Set 'force=true' to delete.",
                StatusCode::NOT_IMPLEMENTED,
            ),
            allow,
        );
    }
    let previous = match terms::term_body(&state, taxonomy, id, true).await {
        Ok(document) => document,
        Err(err) => return fail(&home, err, allow),
    };
    if let Err(err) = db.delete_term(id, taxonomy.name()).await {
        return fail(&home, map_write(err), allow);
    }
    posts::respond(
        StatusCode::OK,
        json!({ "deleted": true, "previous": previous }),
        allow,
        &[("Link", posts::api_link(&home))],
    )
}

fn prepare_new(taxonomy: Taxonomy, body: &Map<String, Value>) -> Result<NewTerm, RestError> {
    let name = match body.get("name") {
        None => return Err(missing_name()),
        Some(value) => required_string(value, "name")?,
    };
    let name = term_name(&name, false)?;
    let provided = match optional_string(body, "slug")? {
        Some(slug) => {
            let clean = sanitize_title(&slug);
            if clean.is_empty() { None } else { Some(clean) }
        }
        None => None,
    };
    let slug_provided = provided.is_some();
    let slug = provided.unwrap_or_else(|| sanitize_title(&name));
    let description = optional_string(body, "description")?.unwrap_or_default();
    let parent = parent_for(taxonomy, body)?;
    Ok(NewTerm {
        taxonomy: taxonomy.name().to_string(),
        name,
        slug,
        slug_provided,
        description,
        parent,
    })
}

fn prepare_changes(
    taxonomy: Taxonomy,
    body: &Map<String, Value>,
) -> Result<TermChanges, RestError> {
    let name = match optional_string(body, "name")? {
        Some(name) => Some(term_name(&name, true)?),
        None => None,
    };
    let slug = match optional_string(body, "slug")? {
        Some(slug) => {
            let clean = sanitize_title(&slug);
            if clean.is_empty() { None } else { Some(clean) }
        }
        None => None,
    };
    let description = optional_string(body, "description")?;
    let parent = if body.contains_key("parent") {
        Some(parent_for(taxonomy, body)?)
    } else {
        None
    };
    Ok(TermChanges {
        taxonomy: taxonomy.name().to_string(),
        name,
        slug,
        description,
        parent,
    })
}

fn parent_for(taxonomy: Taxonomy, body: &Map<String, Value>) -> Result<i64, RestError> {
    let Some(value) = body.get("parent") else {
        return Ok(0);
    };
    if value.is_null() {
        return Ok(0);
    }
    let parent = json_i64(value, "parent")?;
    if parent > 0 && !taxonomy.hierarchical() {
        return Err(RestError::new(
            "rest_taxonomy_not_hierarchical",
            "Cannot set parent term, taxonomy is not hierarchical.",
            StatusCode::BAD_REQUEST,
        ));
    }
    Ok(parent.max(0))
}

fn term_id(id: &str) -> Option<i64> {
    if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let id = id.parse::<i64>().ok()?;
    (id > 0).then_some(id)
}

/// WordPress boolean `force`: `true` and `1`. Anything else, including a
/// missing parameter, does not delete.
fn force_true(query: &str) -> bool {
    crate::query::query_pairs(query)
        .iter()
        .rev()
        .find(|(key, _)| key == "force")
        .is_some_and(|(_, value)| value == "true" || value == "1")
}

fn map_write(err: TermWriteError) -> RestError {
    match err {
        TermWriteError::Database(err) => crate::auth::database_error(err),
        TermWriteError::Duplicate { id, hierarchical } => {
            let message = if hierarchical {
                "A term with the name provided already exists with this parent."
            } else {
                "A term with the name provided already exists in this taxonomy."
            };
            RestError::new("term_exists", message, StatusCode::BAD_REQUEST)
                .with_extra("term_id", json!(id))
        }
        TermWriteError::DuplicateSlug { slug } => RestError::new(
            "duplicate_term_slug",
            format!("The slug \u{201c}{slug}\u{201d} is already in use by another term."),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
        TermWriteError::MissingParent => RestError::new(
            "rest_term_invalid",
            "Parent term does not exist.",
            StatusCode::BAD_REQUEST,
        ),
        TermWriteError::NotFound => terms::missing_term(),
        TermWriteError::DefaultCategory => RestError::new(
            "rest_cannot_delete",
            "The term cannot be deleted.",
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
    }
}

fn cannot_create(principal: &Principal) -> RestError {
    RestError::new(
        "rest_cannot_create",
        "Sorry, you are not allowed to create terms in this taxonomy.",
        auth_status(principal),
    )
}

fn cannot_update(principal: &Principal) -> RestError {
    RestError::new(
        "rest_cannot_update",
        "Sorry, you are not allowed to edit this term.",
        auth_status(principal),
    )
}

fn cannot_delete(principal: &Principal) -> RestError {
    RestError::new(
        "rest_cannot_delete",
        "Sorry, you are not allowed to delete this term.",
        auth_status(principal),
    )
}

fn missing_name() -> RestError {
    RestError::new(
        "rest_missing_callback_param",
        "Missing parameter(s): name",
        StatusCode::BAD_REQUEST,
    )
    .with_extra("params", json!(["name"]))
}

fn term_name(raw: &str, update: bool) -> Result<String, RestError> {
    if raw.trim().is_empty() {
        return Err(empty_name());
    }
    let name = sanitize_term_name(raw);
    if name.is_empty() {
        // `wp_insert_term` returns `invalid_term_name` after sanitising.
        // `wp_update_term` uses `empty_term_name` for the same result.
        return Err(if update {
            empty_name()
        } else {
            invalid_term_name()
        });
    }
    Ok(name)
}

fn empty_name() -> RestError {
    RestError::new(
        "empty_term_name",
        "A name is required for this term.",
        StatusCode::BAD_REQUEST,
    )
}

fn invalid_term_name() -> RestError {
    RestError::new(
        "invalid_term_name",
        "Invalid term name.",
        StatusCode::BAD_REQUEST,
    )
}

fn auth_status(principal: &Principal) -> StatusCode {
    if principal.logged_in() {
        StatusCode::FORBIDDEN
    } else {
        StatusCode::UNAUTHORIZED
    }
}

fn required_string(value: &Value, name: &str) -> Result<String, RestError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        _ => Err(type_error(name, "string")),
    }
}

fn optional_string(body: &Map<String, Value>, name: &str) -> Result<Option<String>, RestError> {
    match body.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(type_error(name, "string")),
    }
}

fn json_i64(value: &Value, name: &str) -> Result<i64, RestError> {
    match value {
        Value::Number(number) => number.as_i64().ok_or_else(|| type_error(name, "integer")),
        _ => Err(type_error(name, "integer")),
    }
}

fn type_error(name: &str, type_name: &str) -> RestError {
    RestError::invalid_params(vec![ParamError {
        name: name.to_string(),
        code: "rest_invalid_type",
        message: format!("{name} is not of type {type_name}."),
        data: Value::Null,
    }])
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

fn invalid_json() -> RestError {
    RestError::new(
        "rest_invalid_json",
        "Invalid JSON body passed.",
        StatusCode::BAD_REQUEST,
    )
}
