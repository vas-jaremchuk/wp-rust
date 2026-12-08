//! `GET /wp/v2/categories` and `GET /wp/v2/tags`.
//!
//! Counts are `wp_term_taxonomy.count`. A page past the end is an empty list,
//! which is what `WP_REST_Terms_Controller` returns.

use crate::AppState;
use crate::auth::database_error;
use crate::error::RestError;
use crate::posts::{self, fail};
use crate::query::{self, Context};
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use wp_core::post::can_read_post;
use wp_core::term::{TermLink, term_link};
use wp_db::{TermListQuery, TermOrder, TermParents, TermRow};

const EMBED_FIELDS: &[&str] = &["id", "link", "name", "slug", "taxonomy", "_links"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Taxonomy {
    Category,
    Tag,
}

impl Taxonomy {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Category => "category",
            Self::Tag => "post_tag",
        }
    }

    pub(crate) fn rest_base(self) -> &'static str {
        match self {
            Self::Category => "categories",
            Self::Tag => "tags",
        }
    }

    pub(crate) fn hierarchical(self) -> bool {
        matches!(self, Self::Category)
    }

    /// Query argument on `wp/v2/posts` for this taxonomy.
    fn post_argument(self) -> &'static str {
        match self {
            Self::Category => "categories",
            Self::Tag => "tags",
        }
    }
}

pub async fn list_categories(State(state): State<AppState>, request: Request) -> Response {
    collection(
        &state,
        Taxonomy::Category,
        request.uri().query().unwrap_or(""),
        request.headers(),
    )
    .await
}

pub async fn list_tags(State(state): State<AppState>, request: Request) -> Response {
    collection(
        &state,
        Taxonomy::Tag,
        request.uri().query().unwrap_or(""),
        request.headers(),
    )
    .await
}

pub async fn get_category(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    one(
        &state,
        Taxonomy::Category,
        &id,
        request.uri().query().unwrap_or(""),
        request.headers(),
    )
    .await
}

pub async fn get_tag(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    one(
        &state,
        Taxonomy::Tag,
        &id,
        request.uri().query().unwrap_or(""),
        request.headers(),
    )
    .await
}

/// Terms assigned to a post, in `context=embed`.
pub(crate) async fn embed_for_post(
    state: &AppState,
    taxonomy_name: &str,
    post_id: i64,
    principal: &crate::auth::Principal,
) -> Result<Vec<Value>, RestError> {
    let Some(taxonomy) = taxonomy_by_name(taxonomy_name) else {
        return Ok(Vec::new());
    };
    let Some(db) = &state.db else {
        return Err(posts::database_unavailable());
    };
    let listed = db
        .list_terms(&TermListQuery {
            taxonomy: taxonomy.name().to_string(),
            search: String::new(),
            include: Vec::new(),
            exclude: Vec::new(),
            slugs: Vec::new(),
            hide_empty: true,
            parent: None,
            post: Some(post_id),
            order_desc: false,
            orderby: TermOrder::Name,
            offset: 0,
            limit: 10,
            hierarchical: taxonomy.hierarchical(),
        })
        .await
        .map_err(database_error)?;
    let parents = load_parents(db, taxonomy, &listed.terms).await?;
    let bases = link_bases(db).await?;
    let site = state.site.get();
    let view = View {
        home: &site.home,
        structure: &bases.structure,
        category_base: &bases.category_base,
        tag_base: &bases.tag_base,
        parents: &parents,
        can_modify: can_edit_terms(&principal.caps),
        context: Context::Embed,
        fields: None,
    };
    Ok(listed
        .terms
        .iter()
        .map(|term| document(term, taxonomy, &view))
        .collect())
}

fn taxonomy_by_name(name: &str) -> Option<Taxonomy> {
    match name {
        "category" => Some(Taxonomy::Category),
        "post_tag" => Some(Taxonomy::Tag),
        _ => None,
    }
}

/// `?rest_route=/wp/v2/categories` and `/wp/v2/tags`. [`None`] when `path` is
/// some other route.
pub async fn try_dispatch(
    state: &AppState,
    path: &str,
    query: &str,
    headers: &HeaderMap,
) -> Option<Response> {
    let (taxonomy, rest) = taxonomy_path(path)?;
    Some(dispatch(state, taxonomy, rest, query, headers).await)
}

fn taxonomy_path(path: &str) -> Option<(Taxonomy, &str)> {
    for (prefix, taxonomy) in [
        ("/wp/v2/categories", Taxonomy::Category),
        ("/wp/v2/tags", Taxonomy::Tag),
    ] {
        if let Some(rest) = path.strip_prefix(prefix)
            && (rest.is_empty() || rest.starts_with('/'))
        {
            return Some((taxonomy, rest));
        }
    }
    None
}

async fn dispatch(
    state: &AppState,
    taxonomy: Taxonomy,
    rest: &str,
    query: &str,
    headers: &HeaderMap,
) -> Response {
    if rest.is_empty() {
        return collection(state, taxonomy, query, headers).await;
    }
    let Some(id) = rest.strip_prefix('/') else {
        return authenticated_no_route(state, headers).await;
    };
    if id.is_empty() || id.contains('/') {
        return authenticated_no_route(state, headers).await;
    }
    one(state, taxonomy, id, query, headers).await
}

/// Authentication runs before routing errors, as `rest_authentication_errors` does.
async fn authenticated_no_route(state: &AppState, headers: &HeaderMap) -> Response {
    let home = state.site.home();
    if let Err(err) = posts::principal(state, headers).await {
        return fail(&home, err, None);
    }
    fail(&home, posts::no_route(), None)
}

async fn collection(
    state: &AppState,
    taxonomy: Taxonomy,
    query: &str,
    headers: &HeaderMap,
) -> Response {
    let home = state.site.home();
    let principal = match posts::principal(state, headers).await {
        Ok(principal) => principal,
        Err(err) => return fail(&home, err, None),
    };
    // `rest_send_allow_header` re-runs each method's permission callback.
    // GET is `get_items_permissions_check`. POST is `create_item_permissions_check`.
    let post_allowed = can_create(taxonomy, &principal.caps);
    let parsed = match query::parse_term_collection(query, taxonomy.hierarchical()) {
        Ok(parsed) => parsed,
        Err(err) => {
            let get_allowed = collection_get_allowed(state, query, &principal).await;
            return fail(
                &home,
                err,
                collection_allow_header(get_allowed, post_allowed),
            );
        }
    };
    if parsed.context == Context::Edit && !can_edit_terms(&principal.caps) {
        return fail(
            &home,
            forbidden_terms(true, principal.logged_in()),
            collection_allow_header(false, post_allowed),
        );
    }
    let Some(db) = &state.db else {
        return fail(
            &home,
            posts::database_unavailable(),
            collection_allow_header(true, post_allowed),
        );
    };
    let post = match post_filter(db, &principal, parsed.post).await {
        Ok(post) => post,
        Err(err) => {
            return fail(&home, err, collection_allow_header(false, post_allowed));
        }
    };
    let offset = match parsed.offset {
        Some(value) if value != 0 => value.saturating_abs(),
        _ => parsed
            .page
            .saturating_sub(1)
            .saturating_mul(parsed.per_page),
    };
    let listed = match db
        .list_terms(&TermListQuery {
            taxonomy: taxonomy.name().to_string(),
            search: parsed.search.clone(),
            include: parsed.include.clone(),
            exclude: parsed.exclude.clone(),
            slugs: parsed.slugs.clone(),
            hide_empty: parsed.hide_empty,
            parent: parsed.parent,
            post,
            order_desc: parsed.order_desc,
            orderby: parsed.orderby,
            offset,
            limit: parsed.per_page,
            hierarchical: taxonomy.hierarchical(),
        })
        .await
    {
        Ok(listed) => listed,
        Err(err) => {
            return fail(
                &home,
                database_error(err),
                collection_allow_header(true, post_allowed),
            );
        }
    };
    let parents = match load_parents(db, taxonomy, &listed.terms).await {
        Ok(parents) => parents,
        Err(err) => {
            return fail(&home, err, collection_allow_header(true, post_allowed));
        }
    };
    let bases = match link_bases(db).await {
        Ok(bases) => bases,
        Err(err) => {
            return fail(&home, err, collection_allow_header(true, post_allowed));
        }
    };
    let can_modify = can_edit_terms(&principal.caps);
    let view = View {
        home: &home,
        structure: &bases.structure,
        category_base: &bases.category_base,
        tag_base: &bases.tag_base,
        parents: &parents,
        can_modify,
        context: parsed.context,
        fields: parsed.fields.as_deref(),
    };
    let terms: Vec<Value> = listed
        .terms
        .iter()
        .map(|term| document(term, taxonomy, &view))
        .collect();
    let max_pages = total_pages(listed.total, parsed.per_page);
    let page = reported_page(offset, parsed.per_page);
    let link = collection_link(&home, taxonomy.rest_base(), &parsed.pairs, page, max_pages);
    posts::respond(
        StatusCode::OK,
        Value::Array(terms),
        collection_allow_header(true, post_allowed),
        &[
            ("X-WP-Total", listed.total.to_string()),
            ("X-WP-TotalPages", max_pages.to_string()),
            ("Link", link),
        ],
    )
}

async fn one(
    state: &AppState,
    taxonomy: Taxonomy,
    id: &str,
    query: &str,
    headers: &HeaderMap,
) -> Response {
    let home = state.site.home();
    let principal = match posts::principal(state, headers).await {
        Ok(principal) => principal,
        Err(err) => return fail(&home, err, None),
    };
    if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return fail(&home, posts::no_route(), None);
    }
    let parsed = match query::parse_item(query) {
        Ok(parsed) => parsed,
        Err(err) => {
            let allow = item_error_allow(state, taxonomy, id, query, &principal).await;
            return fail(&home, err, allow);
        }
    };
    let Ok(id) = id.parse::<i64>() else {
        return fail(&home, missing_term(), None);
    };
    if id <= 0 {
        return fail(&home, missing_term(), None);
    }
    let Some(db) = &state.db else {
        return fail(&home, posts::database_unavailable(), None);
    };
    let term = match db.term_by_id(taxonomy.name(), id).await {
        Ok(term) => term,
        Err(err) => return fail(&home, database_error(err), None),
    };
    let Some(term) = term else {
        return fail(&home, missing_term(), None);
    };
    if parsed.context == Context::Edit && !can_edit_terms(&principal.caps) {
        return fail(&home, forbidden_terms(false, principal.logged_in()), None);
    }
    let parents = if taxonomy.hierarchical() && term.parent > 0 {
        match db.term_parents(taxonomy.name()).await {
            Ok(parents) => parents,
            Err(err) => return fail(&home, database_error(err), None),
        }
    } else {
        BTreeMap::new()
    };
    let bases = match link_bases(db).await {
        Ok(bases) => bases,
        Err(err) => return fail(&home, err, None),
    };
    let can_modify = can_edit_terms(&principal.caps);
    let view = View {
        home: &home,
        structure: &bases.structure,
        category_base: &bases.category_base,
        tag_base: &bases.tag_base,
        parents: &parents,
        can_modify,
        context: parsed.context,
        fields: parsed.fields.as_deref(),
    };
    let allow = item_methods(true, parsed.context == Context::Edit, can_modify);
    posts::respond(
        StatusCode::OK,
        document(&term, taxonomy, &view),
        allow,
        &[("Link", posts::api_link(&home))],
    )
}

struct LinkBases {
    structure: String,
    category_base: String,
    tag_base: String,
}

async fn link_bases(db: &wp_db::Db) -> Result<LinkBases, RestError> {
    Ok(LinkBases {
        structure: raw_option(db, "permalink_structure").await?,
        category_base: raw_option(db, "category_base").await?,
        tag_base: raw_option(db, "tag_base").await?,
    })
}

async fn raw_option(db: &wp_db::Db, name: &str) -> Result<String, RestError> {
    db.option(name)
        .await
        .map(|value| value.unwrap_or_default())
        .map_err(database_error)
}

async fn load_parents(
    db: &wp_db::Db,
    taxonomy: Taxonomy,
    terms: &[TermRow],
) -> Result<TermParents, RestError> {
    if taxonomy.hierarchical() && terms.iter().any(|term| term.parent > 0) {
        db.term_parents(taxonomy.name())
            .await
            .map_err(database_error)
    } else {
        Ok(BTreeMap::new())
    }
}

/// `post` filter. `Ok(None)` means the client did not limit by post.
/// A missing post is 400. A post the caller cannot read, or a type this
/// taxonomy is not registered for, is 401 or 403.
async fn post_filter(
    db: &wp_db::Db,
    principal: &crate::auth::Principal,
    post: Option<i64>,
) -> Result<Option<i64>, RestError> {
    let Some(id) = post else {
        return Ok(None);
    };
    if id == 0 {
        return Ok(None);
    }
    if id < 0 {
        return Err(invalid_post());
    }
    let found = db.post_by_id(id).await.map_err(database_error)?;
    let Some(found) = found else {
        return Err(invalid_post());
    };
    let readable = found.post_type == "post"
        && can_read_post(principal.id, &principal.caps, found.author, &found.status);
    if !readable {
        return Err(forbidden_post(principal.logged_in()));
    }
    Ok(Some(id))
}

struct View<'a> {
    home: &'a str,
    structure: &'a str,
    category_base: &'a str,
    tag_base: &'a str,
    parents: &'a TermParents,
    can_modify: bool,
    context: Context,
    fields: Option<&'a [String]>,
}

fn document(term: &TermRow, taxonomy: Taxonomy, view: &View<'_>) -> Value {
    let ancestors = ancestor_slugs(view.parents, term.parent);
    let link = term_link(TermLink {
        home: view.home,
        structure: view.structure,
        taxonomy: taxonomy.name(),
        id: term.id,
        slug: &term.slug,
        ancestor_slugs: &ancestors,
        category_base: view.category_base,
        tag_base: view.tag_base,
    });
    let mut body = json!({
        "id": term.id,
        "count": term.count,
        "description": term.description,
        "link": link,
        "name": term.name,
        "slug": term.slug,
        "taxonomy": taxonomy.name(),
        "meta": [],
        "_links": term_links(
            view.home,
            taxonomy,
            term.id,
            term.parent,
            view.parents,
            view.can_modify,
        ),
    });
    if taxonomy.hierarchical()
        && let Some(object) = body.as_object_mut()
    {
        object.insert("parent".to_string(), json!(term.parent));
    }
    if view.context == Context::Embed {
        let keys: Vec<String> = EMBED_FIELDS.iter().map(|key| (*key).to_string()).collect();
        body = posts::filter_fields(&body, &keys);
    }
    if let Some(fields) = view.fields {
        body = posts::filter_fields(&body, fields);
    }
    body
}

/// View document for a term that was just written. `can_modify` sets the
/// `Allow` list inside `_links`.
pub(crate) async fn term_body(
    state: &AppState,
    taxonomy: Taxonomy,
    id: i64,
    can_modify: bool,
) -> Result<Value, RestError> {
    let Some(db) = &state.db else {
        return Err(posts::database_unavailable());
    };
    let term = db
        .term_by_id(taxonomy.name(), id)
        .await
        .map_err(database_error)?
        .ok_or_else(missing_term)?;
    let parents = if taxonomy.hierarchical() && term.parent > 0 {
        db.term_parents(taxonomy.name())
            .await
            .map_err(database_error)?
    } else {
        BTreeMap::new()
    };
    let bases = link_bases(db).await?;
    let view = View {
        home: &state.site.home(),
        structure: &bases.structure,
        category_base: &bases.category_base,
        tag_base: &bases.tag_base,
        parents: &parents,
        can_modify,
        context: Context::View,
        fields: None,
    };
    Ok(document(&term, taxonomy, &view))
}

fn ancestor_slugs(parents: &TermParents, mut parent: i64) -> Vec<&str> {
    let mut slugs = Vec::new();
    let mut seen = BTreeSet::new();
    while parent > 0 && seen.insert(parent) {
        let Some((next, slug)) = parents.get(&parent) else {
            break;
        };
        slugs.push(slug.as_str());
        parent = *next;
    }
    slugs.reverse();
    slugs
}

fn term_links(
    home: &str,
    taxonomy: Taxonomy,
    id: i64,
    parent: i64,
    parents: &TermParents,
    can_modify: bool,
) -> Value {
    let root = format!("{}/wp-json", home.trim_end_matches('/'));
    let base = taxonomy.rest_base();
    let allow = if can_modify {
        ["GET", "POST", "PUT", "PATCH", "DELETE"].as_slice()
    } else {
        ["GET"].as_slice()
    };
    let mut links = json!({
        "self": [{
            "href": format!("{root}/wp/v2/{base}/{id}"),
            "targetHints": { "allow": allow },
        }],
        "collection": [{ "href": format!("{root}/wp/v2/{base}") }],
        "about": [{ "href": format!("{root}/wp/v2/taxonomies/{}", taxonomy.name()) }],
        "wp:post_type": [{
            "href": format!(
                "{root}/wp/v2/posts?{}={id}",
                taxonomy.post_argument()
            ),
        }],
        "curies": [{
            "name": "wp",
            "href": "https://api.w.org/{rel}",
            "templated": true,
        }],
    });
    // `prepare_links` adds `up` only when `get_term(parent)` finds a row.
    if parent > 0
        && parents.contains_key(&parent)
        && let Some(object) = links.as_object_mut()
    {
        object.insert(
            "up".to_string(),
            json!([{
                "embeddable": true,
                "href": format!("{root}/wp/v2/{base}/{parent}"),
            }]),
        );
    }
    links
}

/// Methods whose permission callback returns `true`.
///
/// GET is omitted when `get_items_permissions_check` fails (`context=edit`
/// without `edit_terms`, or a `post` the caller cannot read). POST stays when
/// `create_item_permissions_check` passes. For tags that cap is `edit_posts`,
/// so an author who cannot edit terms still gets `Allow: POST`.
pub(crate) fn collection_allow_header(
    get_allowed: bool,
    post_allowed: bool,
) -> Option<&'static str> {
    match (get_allowed, post_allowed) {
        (true, true) => Some("GET, POST"),
        (true, false) => Some("GET"),
        (false, true) => Some("POST"),
        (false, false) => None,
    }
}

pub(crate) fn item_methods(
    found: bool,
    context_edit: bool,
    can_modify: bool,
) -> Option<&'static str> {
    if !found {
        return None;
    }
    let get_allowed = !context_edit || can_modify;
    match (get_allowed, can_modify) {
        (true, true) => Some("GET, POST, PUT, PATCH, DELETE"),
        (true, false) => Some("GET"),
        (false, true) => Some("POST, PUT, PATCH, DELETE"),
        (false, false) => None,
    }
}

/// `get_items_permissions_check` against the raw query.
///
/// Parameter validation fails before the callback, but `rest_send_allow_header`
/// still runs it. `context=edit` is refused without `edit_terms`. A non-empty
/// `post` is cast with PHP's `(int)` rules and must be a readable `post`.
async fn collection_get_allowed(
    state: &AppState,
    query: &str,
    principal: &crate::auth::Principal,
) -> bool {
    if query_value(query, "context").as_deref() == Some("edit") && !can_edit_terms(&principal.caps)
    {
        return false;
    }
    let Some(post) = query_value(query, "post") else {
        return true;
    };
    if php_query_empty(&post) {
        return true;
    }
    let id = php_int(&post);
    if id <= 0 {
        return false;
    }
    let Some(db) = &state.db else {
        return false;
    };
    matches!(post_filter(db, principal, Some(id)).await, Ok(Some(_)))
}

/// Allow for an item whose query failed validation.
///
/// A missing term makes every item permission callback fail, so the header is
/// omitted. An existing term allows GET unless `context=edit` is refused.
async fn item_error_allow(
    state: &AppState,
    taxonomy: Taxonomy,
    id: &str,
    query: &str,
    principal: &crate::auth::Principal,
) -> Option<&'static str> {
    let Ok(id_num) = id.parse::<i64>() else {
        return None;
    };
    if id_num <= 0 {
        return None;
    }
    let Some(db) = &state.db else {
        return None;
    };
    let found = match db.term_by_id(taxonomy.name(), id_num).await {
        Ok(term) => term.is_some(),
        Err(_) => return None,
    };
    let edit = query_value(query, "context").as_deref() == Some("edit");
    item_methods(found, edit, can_edit_terms(&principal.caps))
}

fn query_value(query: &str, name: &str) -> Option<String> {
    query::query_pairs(query)
        .iter()
        .rev()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.clone())
}

/// PHP `empty()` for a query string: `""` and `"0"`.
fn php_query_empty(value: &str) -> bool {
    value.is_empty() || value == "0"
}

/// PHP `(int)` cast of a query value, used by `get_post` inside the permission check.
fn php_int(value: &str) -> i64 {
    let trimmed = value.trim_start_matches([' ', '\t', '\n', '\r', '\u{000b}', '\0']);
    let (negative, digits) = if let Some(rest) = trimmed.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = trimmed.strip_prefix('+') {
        (false, rest)
    } else {
        (false, trimmed)
    };
    let mut number: i64 = 0;
    let mut saw_digit = false;
    for byte in digits.bytes() {
        if !byte.is_ascii_digit() {
            break;
        }
        saw_digit = true;
        number = number
            .saturating_mul(10)
            .saturating_add(i64::from(byte - b'0'));
    }
    if !saw_digit {
        return 0;
    }
    if negative { -number } else { number }
}

/// Categories require `manage_categories`. Tags require `edit_posts`
/// (`assign_terms`), which is what the terms controller checks for a
/// non-hierarchical taxonomy.
pub(crate) fn can_create(taxonomy: Taxonomy, caps: &wp_core::caps::Capabilities) -> bool {
    match taxonomy {
        Taxonomy::Category => caps.can("manage_categories"),
        Taxonomy::Tag => caps.can("edit_posts"),
    }
}

pub(crate) fn can_edit_terms(caps: &wp_core::caps::Capabilities) -> bool {
    caps.can("manage_categories")
}

fn collection_link(
    home: &str,
    rest_base: &str,
    pairs: &[(String, String)],
    page: i64,
    max_pages: i64,
) -> String {
    let mut parts = Vec::new();
    if page > 1 {
        let mut prev = page - 1;
        if prev > max_pages {
            prev = max_pages;
        }
        parts.push(format!(
            "<{}>; rel=\"prev\"",
            query::collection_page_url(home, rest_base, pairs, prev)
        ));
    }
    if max_pages > page {
        parts.push(format!(
            "<{}>; rel=\"next\"",
            query::collection_page_url(home, rest_base, pairs, page + 1)
        ));
    }
    if parts.is_empty() {
        posts::api_link(home)
    } else {
        parts.join(", ")
    }
}

/// `ceil(offset / per_page) + 1`, the page `WP_REST_Terms_Controller` puts in
/// `Link` after it has turned `page` into an offset.
fn reported_page(offset: i64, per_page: i64) -> i64 {
    if per_page <= 0 {
        return 1;
    }
    let offset = offset.max(0);
    let extra = i64::from(offset % per_page != 0);
    offset / per_page + 1 + extra
}

fn total_pages(total: i64, per_page: i64) -> i64 {
    if total <= 0 || per_page <= 0 {
        0
    } else {
        total.saturating_add(per_page - 1) / per_page
    }
}

pub(crate) fn missing_term() -> RestError {
    RestError::new(
        "rest_term_invalid",
        "Term does not exist.",
        StatusCode::NOT_FOUND,
    )
}

fn invalid_post() -> RestError {
    RestError::new(
        "rest_post_invalid_id",
        "Invalid post ID.",
        StatusCode::BAD_REQUEST,
    )
}

fn forbidden_terms(collection: bool, logged_in: bool) -> RestError {
    let message = if collection {
        "Sorry, you are not allowed to edit terms in this taxonomy."
    } else {
        "Sorry, you are not allowed to edit this term."
    };
    RestError::new("rest_forbidden_context", message, auth_status(logged_in))
}

fn forbidden_post(logged_in: bool) -> RestError {
    RestError::new(
        "rest_forbidden_context",
        "Sorry, you are not allowed to view terms for this post.",
        auth_status(logged_in),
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
    use super::{
        Request, State, Taxonomy, collection_allow_header, list_categories, php_int,
        php_query_empty, reported_page, term_links,
    };
    use crate::AppState;
    use axum::body::Body;
    use std::collections::BTreeMap;

    #[test]
    fn list_future_is_send() {
        fn assert_send<T: Send>(_: T) {}
        let request = Request::builder().body(Body::empty()).expect("request");
        assert_send(list_categories(State(AppState::default()), request));
    }

    #[test]
    fn reported_page_matches_wordpress_ceil() {
        assert_eq!(reported_page(0, 10), 1);
        assert_eq!(reported_page(10, 10), 2);
        assert_eq!(reported_page(15, 10), 3);
        assert_eq!(reported_page(9980, 10), 999);
    }

    #[test]
    fn allow_header_keeps_post_when_get_is_refused() {
        assert_eq!(collection_allow_header(false, true), Some("POST"));
        assert_eq!(collection_allow_header(true, false), Some("GET"));
        assert_eq!(collection_allow_header(true, true), Some("GET, POST"));
        assert_eq!(collection_allow_header(false, false), None);
    }

    #[test]
    fn php_int_matches_the_get_post_cast() {
        assert_eq!(php_int("no"), 0);
        assert_eq!(php_int("1.5"), 1);
        assert_eq!(php_int("-4"), -4);
        assert_eq!(php_int(" 12abc"), 12);
        assert!(php_query_empty("0"));
        assert!(!php_query_empty("00"));
    }

    #[test]
    fn up_link_requires_a_stored_parent() {
        let mut parents = BTreeMap::new();
        parents.insert(2, (0, "news".to_string()));
        let linked = term_links("http://wp.test", Taxonomy::Category, 9, 2, &parents, false);
        assert!(linked.get("up").is_some());
        let dangling = term_links("http://wp.test", Taxonomy::Category, 9, 8, &parents, false);
        assert!(dangling.get("up").is_none());
    }
}
