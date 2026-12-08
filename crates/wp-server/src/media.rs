//! `GET /wp/v2/media` and `GET /wp/v2/media/{id}`.
//!
//! `media_details` is `_wp_attachment_metadata` after `maybe_unserialize`.
//! `source_url` is the uploads base URL plus `_wp_attached_file`.

use crate::AppState;
use crate::auth::database_error;
use crate::error::RestError;
use crate::posts::{self, fail};
use crate::query::{self, Context, MediaCollectionQuery};
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde_json::{Map, Value, json};
use wp_core::content::{attachment_description, attachment_permalink, attachment_source_url};
use wp_core::php::{PhpKey, PhpValue, maybe_unserialize};
use wp_core::post::{
    PostKind, PostPassword, can_delete, can_edit, can_read, mysql_to_rfc3339, page_permalink,
    post_class_list, post_permalink,
};
use wp_db::{AttachmentFile, PostListQuery, PostMeta, PostOrder, PostParents, PostRow};

const EMBED_FIELDS: &[&str] = &[
    "id",
    "date",
    "slug",
    "type",
    "link",
    "title",
    "author",
    "featured_media",
    "alt_text",
    "caption",
    "media_type",
    "mime_type",
    "media_details",
    "source_url",
    "_links",
];

pub async fn list_media(State(state): State<AppState>, request: Request) -> Response {
    collection(
        &state,
        request.uri().query().unwrap_or(""),
        request.headers(),
    )
    .await
}

pub async fn get_media(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return fail(&state.site.home(), posts::no_route(), None);
    }
    one(
        &state,
        &id,
        request.uri().query().unwrap_or(""),
        request.headers(),
    )
    .await
}

/// `?rest_route=/wp/v2/media`. [`None`] when `path` is some other route.
pub async fn try_dispatch(
    state: &AppState,
    path: &str,
    query: &str,
    headers: &HeaderMap,
) -> Option<Response> {
    let rest = path.strip_prefix("/wp/v2/media")?;
    if !(rest.is_empty() || rest.starts_with('/')) {
        return None;
    }
    Some(dispatch(state, rest, query, headers).await)
}

async fn dispatch(state: &AppState, rest: &str, query: &str, headers: &HeaderMap) -> Response {
    if rest.is_empty() {
        return collection(state, query, headers).await;
    }
    let Some(id) = rest.strip_prefix('/') else {
        return fail(&state.site.home(), posts::no_route(), None);
    };
    if id.is_empty() || id.contains('/') || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return fail(&state.site.home(), posts::no_route(), None);
    }
    one(state, id, query, headers).await
}

/// One attachment in `context=embed`, or the error object WordPress embeds.
pub(crate) async fn embed_media(
    state: &AppState,
    id: i64,
    principal: &crate::auth::Principal,
) -> Result<Value, RestError> {
    let Some(db) = &state.db else {
        return Err(posts::database_unavailable());
    };
    let post = db.post_by_id(id).await.map_err(database_error)?;
    let Some(post) = post.filter(|post| post.post_type == "attachment") else {
        return Ok(invalid_id().body());
    };
    if !attachment_readable(db, &post, principal).await? {
        return Ok(forbidden_read(principal.logged_in()).body());
    }
    let body = render_one(state, &post, Context::Embed, None, principal).await?;
    Ok(body)
}

async fn collection(state: &AppState, query: &str, headers: &HeaderMap) -> Response {
    let home = state.site.home();
    let principal = match posts::principal(state, headers).await {
        Ok(principal) => principal,
        Err(err) => return fail(&home, err, None),
    };
    let allow = collection_allow(&principal.caps);
    let parsed = match query::parse_media_collection(
        query,
        &principal.caps,
        principal.logged_in(),
        state.site.utc_offset_seconds(),
    ) {
        Ok(parsed) => parsed,
        Err(err) => return fail(&home, err, Some(allow)),
    };
    if parsed.context == Context::Edit && !principal.caps.can("edit_posts") {
        return fail(
            &home,
            forbidden_context(true, principal.logged_in()),
            Some(allow),
        );
    }
    if parsed.orderby == PostOrder::Relevance && parsed.search.is_empty() {
        return fail(
            &home,
            RestError::new(
                "rest_no_search_term_defined",
                "You need to define a search term to order by relevance.",
                StatusCode::BAD_REQUEST,
            ),
            Some(allow),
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
            Some(allow),
        );
    }
    let Some(db) = &state.db else {
        return fail(&home, posts::database_unavailable(), Some(allow));
    };
    let list_query = list_query(&parsed);
    let listed = match db.list_posts(&list_query).await {
        Ok(listed) => listed,
        Err(err) => return fail(&home, database_error(err), Some(allow)),
    };
    let max_pages = total_pages(listed.total, parsed.per_page);
    if parsed.page > max_pages && listed.total > 0 {
        return fail(
            &home,
            RestError::new(
                "rest_post_invalid_page_number",
                "The page number requested is larger than the number of pages available.",
                StatusCode::BAD_REQUEST,
            ),
            Some(allow),
        );
    }
    // `get_items` drops rows `check_read_permission` rejects. `context=edit`
    // keeps rows `check_update_permission` allows. The SQL total is unchanged.
    let mut visible = Vec::with_capacity(listed.posts.len());
    for post in &listed.posts {
        let keep = if parsed.context == Context::Edit {
            can_edit(
                PostKind::Post,
                principal.id,
                &principal.caps,
                post.author,
                &post.status,
            )
        } else {
            match attachment_readable(db, post, &principal).await {
                Ok(readable) => readable,
                Err(err) => return fail(&home, err, Some(allow)),
            }
        };
        if keep {
            visible.push(post.clone());
        }
    }
    let bodies = match render_posts(
        state,
        &visible,
        parsed.context,
        parsed.fields.as_deref(),
        &principal,
    )
    .await
    {
        Ok(bodies) => bodies,
        Err(err) => return fail(&home, err, Some(allow)),
    };
    let link = posts::collection_link(&home, "media", &parsed.pairs, parsed.page, max_pages);
    posts::respond(
        StatusCode::OK,
        Value::Array(bodies),
        Some(allow),
        &[
            ("X-WP-Total", listed.total.to_string()),
            ("X-WP-TotalPages", max_pages.to_string()),
            ("Link", link),
        ],
    )
}

async fn one(state: &AppState, id: &str, query: &str, headers: &HeaderMap) -> Response {
    let home = state.site.home();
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
    let principal = match posts::principal(state, headers).await {
        Ok(principal) => principal,
        Err(err) => return fail(&home, err, None),
    };
    let Some(db) = &state.db else {
        return fail(&home, posts::database_unavailable(), None);
    };
    let post = match db.post_by_id(id).await {
        Ok(post) => post,
        Err(err) => return fail(&home, database_error(err), None),
    };
    let Some(post) = post.filter(|post| post.post_type == "attachment") else {
        return fail(&home, invalid_id(), None);
    };
    if parsed.context == Context::Edit
        && !can_edit(
            PostKind::Post,
            principal.id,
            &principal.caps,
            post.author,
            &post.status,
        )
    {
        return fail(&home, forbidden_context(false, principal.logged_in()), None);
    }
    if let Err(err) = ensure_readable(db, &post, &principal).await {
        return fail(&home, err, None);
    }
    let body = match render_one(
        state,
        &post,
        parsed.context,
        parsed.fields.as_deref(),
        &principal,
    )
    .await
    {
        Ok(body) => body,
        Err(err) => return fail(&home, err, None),
    };
    let allow = item_allow(&principal, &post);
    let link = body
        .get("link")
        .and_then(Value::as_str)
        .unwrap_or(&home)
        .to_string();
    posts::respond(
        StatusCode::OK,
        body,
        Some(&allow),
        &[(
            "Link",
            format!("<{link}>; rel=\"alternate\"; type=text/html"),
        )],
    )
}

async fn render_posts(
    state: &AppState,
    posts: &[PostRow],
    context: Context,
    fields: Option<&[String]>,
    principal: &crate::auth::Principal,
) -> Result<Vec<Value>, RestError> {
    let mut bodies = Vec::with_capacity(posts.len());
    for post in posts {
        bodies.push(render_one(state, post, context, fields, principal).await?);
    }
    Ok(bodies)
}

async fn render_one(
    state: &AppState,
    post: &PostRow,
    context: Context,
    fields: Option<&[String]>,
    principal: &crate::auth::Principal,
) -> Result<Value, RestError> {
    let Some(db) = &state.db else {
        return Err(posts::database_unavailable());
    };
    let files = db
        .attachment_files(&[post.id])
        .await
        .map_err(database_error)?;
    let meta = db
        .meta_for_posts(&[post.id])
        .await
        .map_err(database_error)?;
    let upload_path = db
        .option("upload_url_path")
        .await
        .map_err(database_error)?
        .unwrap_or_default();
    let structure = db
        .option("permalink_structure")
        .await
        .map_err(database_error)?
        .unwrap_or_default();
    let site = state.site.get();
    let parent_link = parent_permalink(db, &site.home, &structure, post.parent).await?;
    let file = files.get(&post.id).cloned().unwrap_or_default();
    let post_meta = meta.get(&post.id).cloned().unwrap_or_default();
    Ok(document(
        post,
        &file,
        &post_meta,
        &Prepared {
            home: &site.home,
            site_url: &site.url,
            upload_path: &upload_path,
            structure: &structure,
            parent_link: parent_link.as_deref(),
            context,
            fields,
            allow: &item_methods(principal, post),
        },
    ))
}

struct Prepared<'a> {
    home: &'a str,
    site_url: &'a str,
    upload_path: &'a str,
    structure: &'a str,
    parent_link: Option<&'a str>,
    context: Context,
    fields: Option<&'a [String]>,
    allow: &'a [&'a str],
}

fn document(post: &PostRow, file: &AttachmentFile, meta: &PostMeta, view: &Prepared<'_>) -> Value {
    let source = attachment_source_url(view.site_url, view.upload_path, &file.path);
    let (width, height) = image_size(&file.metadata);
    let is_image = post.mime_type.starts_with("image/");
    let link = attachment_permalink(
        view.home,
        view.structure,
        post.id,
        &post.slug,
        post.parent,
        view.parent_link,
    );
    let class_list = post_class_list(
        post.id,
        "attachment",
        &post.status,
        "standard",
        false,
        PostPassword::Open,
        meta.thumbnail_id > 0,
        &[],
        &[],
    );
    let description = attachment_description(
        &post.content,
        &source,
        width,
        height,
        &file.alt,
        is_image,
        &post.title,
    );
    let mut body = json!({
        "id": post.id,
        "date": date_value(&post.date),
        "date_gmt": date_value(&post.date_gmt),
        "guid": { "rendered": post.guid },
        "modified": date_value(&post.modified),
        "modified_gmt": date_value(&post.modified_gmt),
        "slug": post.slug,
        "status": post.status,
        "type": "attachment",
        "link": link,
        "title": { "rendered": post.title },
        "author": post.author,
        "featured_media": meta.thumbnail_id,
        "comment_status": post.comment_status,
        "ping_status": post.ping_status,
        "template": meta.template,
        "meta": [],
        "class_list": class_list,
        "description": { "rendered": description },
        "caption": { "rendered": wp_core::content::render_content(&post.excerpt) },
        "alt_text": file.alt,
        "media_type": if is_image { "image" } else { "file" },
        "mime_type": post.mime_type,
        "media_details": media_details(&file.metadata, &source, &post.mime_type),
        "post": if post.parent > 0 { json!(post.parent) } else { Value::Null },
        "source_url": source,
        "_links": media_links(view.home, post.id, post.author, view.allow),
    });
    if view.context == Context::Edit
        && let Some(object) = body.as_object_mut()
    {
        if let Some(title) = object.get_mut("title").and_then(Value::as_object_mut) {
            title.insert("raw".to_string(), json!(post.title));
        }
        if let Some(caption) = object.get_mut("caption").and_then(Value::as_object_mut) {
            caption.insert("raw".to_string(), json!(post.excerpt));
        }
        if let Some(description) = object.get_mut("description").and_then(Value::as_object_mut) {
            description.insert("raw".to_string(), json!(post.content));
        }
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

fn media_links(home: &str, id: i64, author: i64, allow: &[&str]) -> Value {
    let root = format!("{}/wp-json", home.trim_end_matches('/'));
    let mut links = json!({
        "self": [{
            "href": format!("{root}/wp/v2/media/{id}"),
            "targetHints": { "allow": allow },
        }],
        "collection": [{ "href": format!("{root}/wp/v2/media") }],
        "about": [{ "href": format!("{root}/wp/v2/types/attachment") }],
    });
    if author > 0
        && let Some(object) = links.as_object_mut()
    {
        object.insert(
            "author".to_string(),
            json!([{
                "embeddable": true,
                "href": format!("{root}/wp/v2/users/{author}"),
            }]),
        );
    }
    if let Some(object) = links.as_object_mut() {
        object.insert(
            "replies".to_string(),
            json!([{
                "embeddable": true,
                "href": format!("{root}/wp/v2/comments?post={id}"),
            }]),
        );
    }
    links
}

fn list_query(parsed: &MediaCollectionQuery) -> PostListQuery {
    let offset = match parsed.offset {
        Some(value) if value != 0 => value.saturating_abs(),
        _ => parsed
            .page
            .saturating_sub(1)
            .saturating_mul(parsed.per_page),
    };
    PostListQuery {
        post_type: "attachment".to_string(),
        statuses: parsed.statuses.clone(),
        any_status: false,
        search_terms: parsed.search_terms.clone(),
        include: if parsed.include.is_empty() {
            None
        } else {
            Some(parsed.include.clone())
        },
        exclude: parsed.exclude.clone(),
        slugs: parsed.slugs.clone(),
        exclude_passwords: false,
        authors: parsed.authors.clone(),
        categories: Vec::new(),
        tags: Vec::new(),
        parents: parsed
            .parents
            .iter()
            .copied()
            .map(i64::saturating_abs)
            .collect(),
        parent_exclude: parsed
            .parent_exclude
            .iter()
            .copied()
            .map(i64::saturating_abs)
            .collect(),
        menu_order: None,
        mime_type: parsed.mime_type.clone(),
        media_type: parsed.media_type.clone(),
        before: parsed.before.clone(),
        after: parsed.after.clone(),
        order_desc: parsed.order_desc,
        orderby: parsed.orderby,
        offset,
        limit: parsed.per_page,
    }
}

async fn parent_permalink(
    db: &wp_db::Db,
    home: &str,
    structure: &str,
    parent_id: i64,
) -> Result<Option<String>, RestError> {
    if parent_id <= 0 {
        return Ok(None);
    }
    let parent = db.post_by_id(parent_id).await.map_err(database_error)?;
    let Some(parent) = parent else {
        return Ok(None);
    };
    if parent.post_type == "page" {
        let parents = db.post_parents("page").await.map_err(database_error)?;
        let ancestors = page_ancestors(&parents, parent.id, parent.parent);
        let refs: Vec<&str> = ancestors.iter().map(String::as_str).collect();
        return Ok(Some(page_permalink(
            home,
            structure,
            parent.id,
            &parent.status,
            &parent.slug,
            &refs,
        )));
    }
    Ok(Some(post_permalink(
        home,
        structure,
        parent.id,
        &parent.status,
        &parent.slug,
        &parent.date,
    )))
}

fn page_ancestors(parents: &PostParents, page_id: i64, mut parent: i64) -> Vec<String> {
    let mut slugs = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    seen.insert(page_id);
    while parent > 0 && seen.insert(parent) {
        let Some((next, slug)) = parents.get(&parent) else {
            break;
        };
        slugs.push(slug.clone());
        parent = *next;
    }
    slugs.reverse();
    slugs
}

async fn ensure_readable(
    db: &wp_db::Db,
    post: &PostRow,
    principal: &crate::auth::Principal,
) -> Result<(), RestError> {
    if attachment_readable(db, post, principal).await? {
        Ok(())
    } else {
        Err(forbidden_read(principal.logged_in()))
    }
}

async fn attachment_readable(
    db: &wp_db::Db,
    post: &PostRow,
    principal: &crate::auth::Principal,
) -> Result<bool, RestError> {
    if post.status == "inherit" && post.parent > 0 {
        let parent = db.post_by_id(post.parent).await.map_err(database_error)?;
        if let Some(parent) = parent {
            let kind = if parent.post_type == "page" {
                PostKind::Page
            } else {
                PostKind::Post
            };
            if parent.status != "inherit" {
                return Ok(can_read(
                    kind,
                    principal.id,
                    &principal.caps,
                    parent.author,
                    &parent.status,
                ));
            }
        }
        return Ok(true);
    }
    Ok(can_read(
        PostKind::Post,
        principal.id,
        &principal.caps,
        post.author,
        &post.status,
    ))
}

fn item_allow(principal: &crate::auth::Principal, post: &PostRow) -> String {
    item_methods(principal, post).join(", ")
}

fn item_methods(principal: &crate::auth::Principal, post: &PostRow) -> Vec<&'static str> {
    let mut methods = Vec::new();
    if can_read(
        PostKind::Post,
        principal.id,
        &principal.caps,
        post.author,
        &post.status,
    ) || post.status == "inherit"
    {
        methods.push("GET");
    }
    if can_edit(
        PostKind::Post,
        principal.id,
        &principal.caps,
        post.author,
        &post.status,
    ) {
        methods.extend(["POST", "PUT", "PATCH"]);
    }
    if can_delete(
        PostKind::Post,
        principal.id,
        &principal.caps,
        post.author,
        &post.status,
    ) {
        methods.push("DELETE");
    }
    methods
}

fn collection_allow(caps: &wp_core::caps::Capabilities) -> &'static str {
    if caps.can("upload_files") {
        "GET, POST"
    } else {
        "GET"
    }
}

fn invalid_id() -> RestError {
    RestError::new(
        "rest_post_invalid_id",
        "Invalid post ID.",
        StatusCode::NOT_FOUND,
    )
}

fn forbidden_read(logged_in: bool) -> RestError {
    RestError::new(
        "rest_forbidden",
        "Sorry, you are not allowed to do that.",
        if logged_in {
            StatusCode::FORBIDDEN
        } else {
            StatusCode::UNAUTHORIZED
        },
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

fn date_value(value: &str) -> Value {
    match mysql_to_rfc3339(value) {
        Some(formatted) => Value::String(formatted),
        None => Value::Null,
    }
}

fn total_pages(total: i64, per_page: i64) -> i64 {
    if total <= 0 || per_page <= 0 {
        0
    } else {
        total.saturating_add(per_page - 1) / per_page
    }
}

fn image_size(metadata: &str) -> (i64, i64) {
    let PhpValue::Array(items) = maybe_unserialize(metadata.as_bytes()) else {
        return (0, 0);
    };
    (field_i64(&items, "width"), field_i64(&items, "height"))
}

fn field_i64(items: &[(PhpKey, PhpValue)], name: &str) -> i64 {
    items
        .iter()
        .find(|(key, _)| key_name(key).as_deref() == Some(name))
        .and_then(|(_, value)| match value {
            PhpValue::Int(number) => Some(*number),
            PhpValue::String(bytes) => String::from_utf8_lossy(bytes).parse().ok(),
            _ => None,
        })
        .unwrap_or(0)
}

fn key_name(key: &PhpKey) -> Option<String> {
    match key {
        PhpKey::String(bytes) => String::from_utf8(bytes.clone()).ok(),
        PhpKey::Int(value) => Some(value.to_string()),
    }
}

/// PHP attachment metadata as JSON. An empty `sizes` array becomes `{}`.
fn media_details(metadata: &str, source_url: &str, mime_type: &str) -> Value {
    let value = maybe_unserialize(metadata.as_bytes());
    let PhpValue::Array(_) = &value else {
        return json!({});
    };
    let mut details = php_to_json(&value);
    let Some(object) = details.as_object_mut() else {
        return json!({});
    };
    let sizes = object.get("sizes").cloned();
    match sizes {
        Some(Value::Array(items)) if items.is_empty() => {
            object.insert("sizes".to_string(), json!({}));
        }
        Some(Value::Object(mut sizes)) => {
            let width = object.get("width").and_then(Value::as_i64).unwrap_or(0);
            let height = object.get("height").and_then(Value::as_i64).unwrap_or(0);
            add_size_urls(&mut sizes, source_url, mime_type, width, height);
            object.insert("sizes".to_string(), Value::Object(sizes));
        }
        None => {
            object.insert("sizes".to_string(), json!({}));
        }
        _ => {}
    }
    details
}

fn add_size_urls(
    sizes: &mut Map<String, Value>,
    source_url: &str,
    mime_type: &str,
    width: i64,
    height: i64,
) {
    let file_name = source_url.rsplit('/').next().unwrap_or(source_url);
    for size in sizes.values_mut() {
        let Some(object) = size.as_object_mut() else {
            continue;
        };
        if let Some(mime) = object.remove("mime-type") {
            object.insert("mime_type".to_string(), mime);
        }
        if !source_url.is_empty() && !object.contains_key("source_url") {
            let file = object
                .get("file")
                .and_then(Value::as_str)
                .unwrap_or(file_name);
            let base = source_url
                .rsplit_once('/')
                .map(|(dir, _)| dir)
                .unwrap_or("");
            let url = if base.is_empty() {
                file.to_string()
            } else {
                format!("{base}/{file}")
            };
            object.insert("source_url".to_string(), Value::String(url));
        }
    }
    if !source_url.is_empty() && !sizes.contains_key("full") {
        sizes.insert(
            "full".to_string(),
            json!({
                "file": file_name,
                "width": width,
                "height": height,
                "mime_type": mime_type,
                "source_url": source_url,
            }),
        );
    }
}

fn php_to_json(value: &PhpValue) -> Value {
    match value {
        PhpValue::Null => Value::Null,
        PhpValue::Bool(flag) => Value::Bool(*flag),
        PhpValue::Int(number) => json!(number),
        PhpValue::Float(number) if number.is_finite() => json!(number),
        PhpValue::Float(_) => Value::Null,
        PhpValue::String(bytes) => Value::String(String::from_utf8_lossy(bytes).into_owned()),
        PhpValue::Array(items) if items.is_empty() || is_list(items) => {
            Value::Array(items.iter().map(|(_, value)| php_to_json(value)).collect())
        }
        PhpValue::Array(items) => {
            let mut object = Map::new();
            for (key, value) in items {
                if let Some(name) = key_name(key) {
                    object.insert(name, php_to_json(value));
                }
            }
            Value::Object(object)
        }
        PhpValue::Object { properties, .. } => php_to_json(&PhpValue::Array(properties.clone())),
    }
}

fn is_list(items: &[(PhpKey, PhpValue)]) -> bool {
    items.iter().enumerate().all(|(index, (key, _))| {
        matches!(key, PhpKey::Int(number) if *number == i64::try_from(index).unwrap_or(i64::MAX))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_metadata_becomes_the_media_details_object() {
        let raw = r#"a:6:{s:5:"width";i:2;s:6:"height";i:2;s:4:"file";s:23:"2024/01/fixture-two.png";s:8:"filesize";i:73;s:5:"sizes";a:0:{}s:10:"image_meta";a:12:{s:8:"aperture";s:1:"0";s:6:"credit";s:0:"";s:6:"camera";s:0:"";s:7:"caption";s:0:"";s:17:"created_timestamp";s:1:"0";s:9:"copyright";s:0:"";s:12:"focal_length";s:1:"0";s:3:"iso";s:1:"0";s:13:"shutter_speed";s:1:"0";s:5:"title";s:0:"";s:11:"orientation";s:1:"0";s:8:"keywords";a:0:{}}}"#;
        let details = media_details(
            raw,
            "http://wp.test/wp-content/uploads/2024/01/fixture-two.png",
            "image/png",
        );
        assert_eq!(details["width"], 2);
        assert_eq!(details["height"], 2);
        assert_eq!(details["file"], "2024/01/fixture-two.png");
        assert_eq!(details["filesize"], 73);
        assert_eq!(details["sizes"], json!({}));
        assert_eq!(details["image_meta"]["aperture"], "0");
        assert_eq!(details["image_meta"]["keywords"], json!([]));
        assert_eq!(image_size(raw), (2, 2));
    }

    #[test]
    fn empty_metadata_is_an_object() {
        assert_eq!(media_details("", "", "image/png"), json!({}));
    }
}
