//! `GET /wp/v2/posts` and `GET /wp/v2/posts/{id}`.

use crate::AppState;
use crate::auth::{authenticate, database_error};
use crate::error::RestError;
use crate::query::{self, CollectionQuery, Context};
use axum::Json;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use wp_core::content::{render_content, render_excerpt};
use wp_core::php::{PhpValue, maybe_unserialize};
use wp_core::post::{
    PostPassword, PostTerm, can_create_posts, can_delete_post, can_edit_post, can_read_post,
    content_hidden, mysql_to_rfc3339, post_class_list, post_permalink, sticky_ids,
};
use wp_db::{PostListQuery, PostMeta, PostOrder, PostRow, PostTerms, RevisionInfo, TermRecord};

const EMBED_FIELDS: &[&str] = &[
    "date",
    "id",
    "link",
    "slug",
    "type",
    "title",
    "excerpt",
    "author",
    "featured_media",
    "_links",
];

pub async fn list_posts(State(state): State<AppState>, request: Request) -> Response {
    let query = request.uri().query().unwrap_or("");
    collection(&state, query, request.headers()).await
}

pub async fn get_post(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return fail(&state.site.home, no_route(), None);
    }
    let query = request.uri().query().unwrap_or("");
    item(&state, &id, query, request.headers()).await
}

/// `?rest_route=/wp/v2/posts` on `/` and `/index.php`.
pub async fn rest_route(State(state): State<AppState>, request: Request) -> Response {
    let query = request.uri().query().unwrap_or("");
    let pairs = query::query_pairs(query);
    let Some(route) = pairs
        .iter()
        .find(|(key, _)| key == "rest_route")
        .map(|(_, value)| value.clone())
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let route = if route.starts_with('/') {
        route
    } else {
        format!("/{route}")
    };
    dispatch(&state, &route, query, request.headers()).await
}

async fn dispatch(state: &AppState, path: &str, query: &str, headers: &HeaderMap) -> Response {
    let path = path.trim_end_matches('/');
    if let Some(response) = crate::terms::try_dispatch(state, path, query, headers).await {
        return response;
    }
    let Some(rest) = path.strip_prefix("/wp/v2/posts") else {
        return fail(&state.site.home, no_route(), None);
    };
    if rest.is_empty() {
        return collection(state, query, headers).await;
    }
    let Some(id) = rest.strip_prefix('/') else {
        return fail(&state.site.home, no_route(), None);
    };
    if id.is_empty() || id.contains('/') || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return fail(&state.site.home, no_route(), None);
    }
    item(state, id, query, headers).await
}

async fn collection(state: &AppState, query: &str, headers: &HeaderMap) -> Response {
    let home = state.site.home.clone();
    let principal = match principal(state, headers).await {
        Ok(principal) => principal,
        Err(err) => return fail(&home, err, None),
    };
    let parsed = match query::parse_collection(
        query,
        &principal.caps,
        principal.logged_in(),
        state.site.utc_offset_seconds(),
    ) {
        Ok(parsed) => parsed,
        Err(err) => return fail(&home, err, Some(collection_allow(&principal))),
    };
    if parsed.context == Context::Edit && !can_create_posts(&principal.caps) {
        return fail(&home, forbidden_context(true, principal.logged_in()), None);
    }
    if parsed.orderby == PostOrder::Relevance && parsed.search.is_empty() {
        return fail(
            &home,
            RestError::new(
                "rest_no_search_term_defined",
                "You need to define a search term to order by relevance.",
                StatusCode::BAD_REQUEST,
            ),
            Some(collection_allow(&principal)),
        );
    }
    if parsed.orderby == PostOrder::Include && parsed.include.is_empty() {
        return fail(
            &home,
            RestError::new(
                "rest_orderby_include_missing_include",
                "You need to define an include parameter to order by include.",
                StatusCode::BAD_REQUEST,
            ),
            Some(collection_allow(&principal)),
        );
    }
    let Some(db) = &state.db else {
        return fail(
            &home,
            database_unavailable(),
            Some(collection_allow(&principal)),
        );
    };
    let sticky = match db.option("sticky_posts").await {
        Ok(value) => sticky_ids(value.as_deref()),
        Err(err) => {
            return fail(
                &home,
                database_error(err),
                Some(collection_allow(&principal)),
            );
        }
    };
    let structure = match db.option("permalink_structure").await {
        Ok(value) => value.unwrap_or_default(),
        Err(err) => {
            return fail(
                &home,
                database_error(err),
                Some(collection_allow(&principal)),
            );
        }
    };
    let list_query = list_query(&parsed, &sticky, principal.logged_in());
    let listed = match db.list_posts(&list_query).await {
        Ok(listed) => listed,
        Err(err) => {
            return fail(
                &home,
                database_error(err),
                Some(collection_allow(&principal)),
            );
        }
    };
    let max_pages = total_pages(listed.total, parsed.per_page);
    if parsed.page > max_pages && listed.total > 0 {
        return fail(&home, invalid_page(), Some(collection_allow(&principal)));
    }
    let ids: Vec<i64> = listed.posts.iter().map(|post| post.id).collect();
    let terms = match db.terms_for_posts(&ids).await {
        Ok(terms) => terms,
        Err(err) => {
            return fail(
                &home,
                database_error(err),
                Some(collection_allow(&principal)),
            );
        }
    };
    let meta = match db.meta_for_posts(&ids).await {
        Ok(meta) => meta,
        Err(err) => {
            return fail(
                &home,
                database_error(err),
                Some(collection_allow(&principal)),
            );
        }
    };
    let revisions = match db.revision_info(&ids).await {
        Ok(revisions) => revisions,
        Err(err) => {
            return fail(
                &home,
                database_error(err),
                Some(collection_allow(&principal)),
            );
        }
    };
    let view = View {
        home: &home,
        structure: &structure,
        user_id: principal.id,
        caps: &principal.caps,
        context: parsed.context,
        password: parsed.password.as_deref(),
        fields: parsed.fields.as_deref(),
        sticky: &sticky,
    };
    let posts: Vec<Value> = listed
        .posts
        .iter()
        .filter(|post| {
            // `edit` context keeps posts the user can update. Other contexts
            // keep posts they can read (`check_read_permission`).
            if parsed.context == Context::Edit {
                can_edit_post(principal.id, &principal.caps, post.author, &post.status)
            } else {
                can_read_post(principal.id, &principal.caps, post.author, &post.status)
            }
        })
        .map(|post| {
            document(
                post,
                terms.get(&post.id),
                meta.get(&post.id),
                revisions.get(&post.id).copied(),
                &view,
            )
        })
        .collect();
    let mut extra = vec![
        ("X-WP-Total", listed.total.to_string()),
        ("X-WP-TotalPages", max_pages.to_string()),
    ];
    let link = collection_link(&home, &parsed.pairs, parsed.page, max_pages);
    extra.push(("Link", link));
    respond(
        StatusCode::OK,
        Value::Array(posts),
        Some(collection_allow(&principal)),
        &extra,
    )
}

async fn item(state: &AppState, id: &str, query: &str, headers: &HeaderMap) -> Response {
    let home = state.site.home.clone();
    let parsed = match query::parse_item(query) {
        Ok(parsed) => parsed,
        Err(err) => return fail(&home, err, None),
    };
    let Ok(id) = id.parse::<i64>() else {
        return fail(&home, invalid_id(), None);
    };
    if id <= 0 {
        return fail(&home, invalid_id(), None);
    }
    let principal = match principal(state, headers).await {
        Ok(principal) => principal,
        Err(err) => return fail(&home, err, None),
    };
    let Some(db) = &state.db else {
        return fail(&home, database_unavailable(), None);
    };
    let post = match db.post_by_id(id).await {
        Ok(post) => post,
        Err(err) => return fail(&home, database_error(err), None),
    };
    let Some(post) = post.filter(|post| post.post_type == "post") else {
        return fail(&home, invalid_id(), None);
    };
    if parsed.context == Context::Edit
        && !can_edit_post(principal.id, &principal.caps, post.author, &post.status)
    {
        return fail(&home, forbidden_context(false, principal.logged_in()), None);
    }
    if !can_read_post(principal.id, &principal.caps, post.author, &post.status) {
        return fail(
            &home,
            RestError::new(
                "rest_forbidden",
                "Sorry, you are not allowed to do that.",
                if principal.logged_in() {
                    StatusCode::FORBIDDEN
                } else {
                    StatusCode::UNAUTHORIZED
                },
            ),
            None,
        );
    }
    if let Some(password) = parsed.password.as_deref()
        && !password.is_empty()
        && !wp_core::post::constant_time_eq(password, &post.password)
    {
        return fail(
            &home,
            RestError::new(
                "rest_post_incorrect_password",
                "Incorrect post password.",
                StatusCode::FORBIDDEN,
            ),
            None,
        );
    }
    let terms = match db.terms_for_posts(&[post.id]).await {
        Ok(terms) => terms,
        Err(err) => return fail(&home, database_error(err), None),
    };
    let meta = match db.meta_for_posts(&[post.id]).await {
        Ok(meta) => meta,
        Err(err) => return fail(&home, database_error(err), None),
    };
    let revisions = match db.revision_info(&[post.id]).await {
        Ok(revisions) => revisions,
        Err(err) => return fail(&home, database_error(err), None),
    };
    let sticky = match db.option("sticky_posts").await {
        Ok(value) => sticky_ids(value.as_deref()),
        Err(err) => return fail(&home, database_error(err), None),
    };
    let structure = match db.option("permalink_structure").await {
        Ok(value) => value.unwrap_or_default(),
        Err(err) => return fail(&home, database_error(err), None),
    };
    let allow = item_methods(principal.id, &principal.caps, &post);
    let view = View {
        home: &home,
        structure: &structure,
        user_id: principal.id,
        caps: &principal.caps,
        context: parsed.context,
        password: parsed.password.as_deref(),
        fields: parsed.fields.as_deref(),
        sticky: &sticky,
    };
    let body = document(
        &post,
        terms.get(&post.id),
        meta.get(&post.id),
        revisions.get(&post.id).copied(),
        &view,
    );
    let link = post_permalink(
        &home,
        &structure,
        post.id,
        &post.status,
        &post.slug,
        &post.date,
    );
    respond(
        StatusCode::OK,
        body,
        Some(&allow.join(", ")),
        &[(
            "Link",
            format!("<{link}>; rel=\"alternate\"; type=text/html"),
        )],
    )
}

pub(crate) async fn principal(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<crate::auth::Principal, RestError> {
    let Some(db) = &state.db else {
        if headers.get(header::AUTHORIZATION).is_some() {
            return Err(database_unavailable());
        }
        return Ok(crate::auth::Principal::anonymous());
    };
    authenticate(db, headers).await
}

fn list_query(parsed: &CollectionQuery, sticky: &[i64], logged_in: bool) -> PostListQuery {
    let mut include = if parsed.include.is_empty() {
        None
    } else {
        Some(parsed.include.clone())
    };
    let mut exclude = parsed.exclude.clone();
    if let Some(only_sticky) = parsed.sticky {
        if only_sticky {
            let stickies = sticky.to_vec();
            include = Some(match &include {
                Some(ids) => stickies.into_iter().filter(|id| ids.contains(id)).collect(),
                None => stickies,
            });
        } else {
            exclude.extend(sticky.iter().copied());
        }
    }
    let offset = match parsed.offset {
        Some(value) if value != 0 => value.saturating_abs(),
        _ => parsed
            .page
            .saturating_sub(1)
            .saturating_mul(parsed.per_page),
    };
    PostListQuery {
        statuses: parsed.statuses.clone(),
        any_status: parsed.any_status,
        // Anonymous search omits password-protected rows (`WP_Query::parse_search`).
        exclude_passwords: !logged_in && !parsed.search_terms.is_empty(),
        search_terms: parsed.search_terms.clone(),
        include,
        exclude,
        slugs: parsed.slugs.clone(),
        authors: parsed.authors.clone(),
        categories: parsed.categories.clone(),
        tags: parsed.tags.clone(),
        before: parsed.before.clone(),
        after: parsed.after.clone(),
        order_desc: parsed.order_desc,
        orderby: parsed.orderby,
        offset,
        limit: parsed.per_page,
    }
}

struct View<'a> {
    home: &'a str,
    structure: &'a str,
    user_id: i64,
    caps: &'a wp_core::caps::Capabilities,
    context: Context,
    password: Option<&'a str>,
    fields: Option<&'a [String]>,
    sticky: &'a [i64],
}

fn document(
    post: &PostRow,
    terms: Option<&PostTerms>,
    meta: Option<&PostMeta>,
    revisions: Option<RevisionInfo>,
    view: &View<'_>,
) -> Value {
    let empty_terms = PostTerms::default();
    let terms = terms.unwrap_or(&empty_terms);
    let empty_meta = PostMeta::default();
    let meta = meta.unwrap_or(&empty_meta);
    let format = format_slug(terms.format.as_deref());
    let edit_bypass = view.context == Context::Edit
        && can_edit_post(view.user_id, view.caps, post.author, &post.status);
    let hidden = content_hidden(&post.password, view.password, edit_bypass);
    let protected = !post.password.is_empty();
    let password = if !protected {
        PostPassword::Open
    } else if hidden {
        PostPassword::Required
    } else {
        PostPassword::Known
    };
    let categories = core_terms(&terms.categories);
    let tags = core_terms(&terms.tags);
    let class_list = post_class_list(
        post.id,
        &post.status,
        &format,
        password,
        meta.thumbnail_id > 0,
        &categories,
        &tags,
    );
    let link = post_permalink(
        view.home,
        view.structure,
        post.id,
        &post.status,
        &post.slug,
        &post.date,
    );
    let allow = item_methods(view.user_id, view.caps, post);
    let mut body = json!({
        "id": post.id,
        "date": date_value(&post.date),
        "date_gmt": date_value(&post.date_gmt),
        "guid": { "rendered": post.guid },
        "modified": date_value(&post.modified),
        "modified_gmt": date_value(&post.modified_gmt),
        "slug": post.slug,
        "status": post.status,
        "type": "post",
        "link": link,
        "title": { "rendered": post.title },
        "content": {
            "rendered": if hidden { String::new() } else { render_content(&post.content) },
            "protected": protected,
        },
        "excerpt": {
            "rendered": if hidden { String::new() } else { render_excerpt(&post.excerpt, &post.content) },
            "protected": protected,
        },
        "author": post.author,
        "featured_media": meta.thumbnail_id,
        "comment_status": post.comment_status,
        "ping_status": post.ping_status,
        "sticky": view.sticky.contains(&post.id),
        "template": meta.template,
        "format": format,
        "meta": { "footnotes": meta_string(&meta.footnotes) },
        "categories": categories.iter().map(|term| term.id).collect::<Vec<_>>(),
        "tags": tags.iter().map(|term| term.id).collect::<Vec<_>>(),
        "class_list": class_list,
        "_links": links(view.home, post, meta, revisions, &allow),
    });
    if view.context == Context::Embed {
        body = keep(body, EMBED_FIELDS);
    }
    if let Some(fields) = view.fields {
        body = filter_fields(&body, fields);
    }
    body
}

fn links(
    home: &str,
    post: &PostRow,
    meta: &PostMeta,
    revisions: Option<RevisionInfo>,
    allow: &[&str],
) -> Value {
    let root = format!("{}/wp-json", home.trim_end_matches('/'));
    let self_href = format!("{root}/wp/v2/posts/{}", post.id);
    let revisions = revisions.unwrap_or(RevisionInfo {
        count: 0,
        latest_id: 0,
    });
    let mut body = json!({
        "self": [{
            "href": self_href,
            "targetHints": { "allow": allow },
        }],
        "collection": [{ "href": format!("{root}/wp/v2/posts") }],
        "about": [{ "href": format!("{root}/wp/v2/types/post") }],
        "author": [{
            "embeddable": true,
            "href": format!("{root}/wp/v2/users/{}", post.author),
        }],
        "replies": [{
            "embeddable": true,
            "href": format!("{root}/wp/v2/comments?post={}", post.id),
        }],
        "version-history": [{
            "count": revisions.count,
            "href": format!("{root}/wp/v2/posts/{}/revisions", post.id),
        }],
        "wp:attachment": [{
            "href": format!("{root}/wp/v2/media?parent={}", post.id),
        }],
        "wp:term": [
            {
                "taxonomy": "category",
                "embeddable": true,
                "href": format!("{root}/wp/v2/categories?post={}", post.id),
            },
            {
                "taxonomy": "post_tag",
                "embeddable": true,
                "href": format!("{root}/wp/v2/tags?post={}", post.id),
            }
        ],
        "curies": [{
            "name": "wp",
            "href": "https://api.w.org/{rel}",
            "templated": true,
        }],
    });
    if meta.thumbnail_id > 0
        && let Some(object) = body.as_object_mut()
    {
        object.insert(
            "wp:featuredmedia".to_string(),
            json!([{
                "embeddable": true,
                "href": format!("{root}/wp/v2/media/{}", meta.thumbnail_id),
            }]),
        );
    }
    if revisions.count > 0
        && let Some(object) = body.as_object_mut()
    {
        object.insert(
            "predecessor-version".to_string(),
            json!([{
                "id": revisions.latest_id,
                "href": format!("{root}/wp/v2/posts/{}/revisions/{}", post.id, revisions.latest_id),
            }]),
        );
    }
    if post.author == 0
        && let Some(object) = body.as_object_mut()
    {
        object.remove("author");
    }
    body
}

fn item_methods(
    user_id: i64,
    caps: &wp_core::caps::Capabilities,
    post: &PostRow,
) -> Vec<&'static str> {
    let mut methods = Vec::new();
    if can_read_post(user_id, caps, post.author, &post.status) {
        methods.push("GET");
    }
    if can_edit_post(user_id, caps, post.author, &post.status) {
        methods.extend(["POST", "PUT", "PATCH"]);
    }
    if can_delete_post(user_id, caps, post.author, &post.status) {
        methods.push("DELETE");
    }
    methods
}

fn collection_allow(principal: &crate::auth::Principal) -> &'static str {
    if can_create_posts(&principal.caps) {
        "GET, POST"
    } else {
        "GET"
    }
}

fn collection_link(home: &str, pairs: &[(String, String)], page: i64, max_pages: i64) -> String {
    let mut parts = Vec::new();
    if page > 1 {
        let mut prev = page - 1;
        if prev > max_pages {
            prev = max_pages;
        }
        parts.push(format!(
            "<{}>; rel=\"prev\"",
            query::page_url(home, pairs, prev)
        ));
    }
    if max_pages > page {
        parts.push(format!(
            "<{}>; rel=\"next\"",
            query::page_url(home, pairs, page + 1)
        ));
    }
    if parts.is_empty() {
        api_link(home)
    } else {
        parts.join(", ")
    }
}

pub(crate) fn api_link(home: &str) -> String {
    format!(
        "<{}/wp-json/>; rel=\"https://api.w.org/\"",
        home.trim_end_matches('/')
    )
}

fn total_pages(total: i64, per_page: i64) -> i64 {
    if total <= 0 || per_page <= 0 {
        0
    } else {
        total.saturating_add(per_page - 1) / per_page
    }
}

fn date_value(value: &str) -> Value {
    match mysql_to_rfc3339(value) {
        Some(formatted) => Value::String(formatted),
        None => Value::Null,
    }
}

fn format_slug(raw: Option<&str>) -> String {
    match raw.map(str::trim).filter(|slug| !slug.is_empty()) {
        Some(slug) => slug
            .strip_prefix("post-format-")
            .unwrap_or(slug)
            .to_string(),
        None => "standard".to_string(),
    }
}

fn core_terms(terms: &[TermRecord]) -> Vec<PostTerm> {
    terms
        .iter()
        .map(|term| PostTerm {
            id: term.id,
            name: term.name.clone(),
            slug: term.slug.clone(),
        })
        .collect()
}

fn meta_string(raw: &str) -> String {
    match maybe_unserialize(raw.as_bytes()) {
        PhpValue::String(bytes) => String::from_utf8(bytes).unwrap_or_else(|_| raw.to_string()),
        _ => raw.to_string(),
    }
}

fn keep(value: Value, keys: &[&str]) -> Value {
    let Some(object) = value.as_object() else {
        return value;
    };
    let mut kept = Map::new();
    for key in keys {
        if let Some(child) = object.get(*key) {
            kept.insert((*key).to_string(), child.clone());
        }
    }
    Value::Object(kept)
}

enum FieldNode {
    All,
    Children(BTreeMap<String, FieldNode>),
}

pub(crate) fn filter_fields(value: &Value, fields: &[String]) -> Value {
    let tree = field_tree(fields);
    match value {
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| filter_object(item, &tree))
                .collect(),
        ),
        other => filter_object(other, &tree),
    }
}

fn field_tree(fields: &[String]) -> BTreeMap<String, FieldNode> {
    let mut root = BTreeMap::new();
    for field in fields {
        let parts: Vec<&str> = field.split('.').filter(|part| !part.is_empty()).collect();
        insert_field(&mut root, &parts);
    }
    root
}

fn insert_field(map: &mut BTreeMap<String, FieldNode>, parts: &[&str]) {
    let Some((first, rest)) = parts.split_first() else {
        return;
    };
    if rest.is_empty() {
        map.insert((*first).to_string(), FieldNode::All);
        return;
    }
    if matches!(map.get(*first), Some(FieldNode::All)) {
        return;
    }
    let child = map
        .entry((*first).to_string())
        .or_insert_with(|| FieldNode::Children(BTreeMap::new()));
    if let FieldNode::Children(next) = child {
        insert_field(next, rest);
    }
}

fn filter_object(value: &Value, fields: &BTreeMap<String, FieldNode>) -> Value {
    let Some(object) = value.as_object() else {
        return value.clone();
    };
    let mut kept = Map::new();
    for (key, node) in fields {
        let Some(child) = object.get(key) else {
            continue;
        };
        let filtered = match node {
            FieldNode::All => child.clone(),
            FieldNode::Children(grand) if grand.is_empty() => child.clone(),
            FieldNode::Children(grand) if child.is_object() => filter_object(child, grand),
            FieldNode::Children(_) => child.clone(),
        };
        kept.insert(key.clone(), filtered);
    }
    Value::Object(kept)
}

pub(crate) fn respond(
    status: StatusCode,
    body: Value,
    allow: Option<&str>,
    extra: &[(&str, String)],
) -> Response {
    let mut response = (status, Json(body)).into_response();
    if let Some(allow) = allow
        && let Ok(value) = HeaderValue::from_str(allow)
    {
        response.headers_mut().insert(header::ALLOW, value);
    }
    for (name, value) in extra {
        if let (Ok(name), Ok(value)) = (
            header::HeaderName::try_from(*name),
            HeaderValue::from_str(value),
        ) {
            response.headers_mut().insert(name, value);
        }
    }
    response
}

pub(crate) fn fail(home: &str, err: RestError, allow: Option<&str>) -> Response {
    respond(err.status(), err.body(), allow, &[("Link", api_link(home))])
}

fn invalid_id() -> RestError {
    RestError::new(
        "rest_post_invalid_id",
        "Invalid post ID.",
        StatusCode::NOT_FOUND,
    )
}

fn invalid_page() -> RestError {
    RestError::new(
        "rest_post_invalid_page_number",
        "The page number requested is larger than the number of pages available.",
        StatusCode::BAD_REQUEST,
    )
}

pub(crate) fn no_route() -> RestError {
    RestError::new(
        "rest_no_route",
        "No route was found matching the URL and request method.",
        StatusCode::NOT_FOUND,
    )
}

fn forbidden_context(collection: bool, logged_in: bool) -> RestError {
    let message = if collection {
        "Sorry, you are not allowed to edit posts in this post type."
    } else {
        "Sorry, you are not allowed to edit this post."
    };
    RestError::new(
        "rest_forbidden_context",
        message,
        if logged_in {
            StatusCode::FORBIDDEN
        } else {
            StatusCode::UNAUTHORIZED
        },
    )
}

pub(crate) fn database_unavailable() -> RestError {
    RestError::new(
        "rest_database_error",
        "The database is not connected.",
        StatusCode::INTERNAL_SERVER_ERROR,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed() -> CollectionQuery {
        CollectionQuery {
            context: Context::View,
            page: 1,
            per_page: 10,
            search: String::new(),
            search_terms: Vec::new(),
            after: None,
            before: None,
            authors: Vec::new(),
            exclude: Vec::new(),
            include: Vec::new(),
            offset: None,
            order_desc: true,
            orderby: PostOrder::Date,
            slugs: Vec::new(),
            statuses: vec!["publish".to_string()],
            any_status: false,
            categories: Vec::new(),
            tags: Vec::new(),
            sticky: None,
            fields: None,
            password: None,
            pairs: Vec::new(),
        }
    }

    #[test]
    fn anonymous_search_hides_password_posts() {
        let mut query = parsed();
        query.search = "lighthouse".to_string();
        query.search_terms = vec!["lighthouse".to_string()];
        assert!(list_query(&query, &[], false).exclude_passwords);
        assert!(!list_query(&query, &[], true).exclude_passwords);
        query.search_terms.clear();
        assert!(!list_query(&query, &[], false).exclude_passwords);
    }

    #[test]
    fn any_status_keeps_the_requested_names() {
        let mut query = parsed();
        query.statuses = vec!["any".to_string(), "trash".to_string()];
        query.any_status = true;
        let listed = list_query(&query, &[], true);
        assert!(listed.any_status);
        assert_eq!(listed.statuses, ["any", "trash"]);
    }
}
