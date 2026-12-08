//! `GET /wp/v2/posts` and `GET /wp/v2/pages`, including the item routes.
//!
//! Pages use this module's collection and item handlers. They are not a copy.

use crate::AppState;
use crate::auth::{database_error, resolve};
use crate::error::RestError;
use crate::query::{self, CollectionQuery, Context};
use axum::Json;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use wp_core::content::{render_content, render_excerpt};
use wp_core::php::{PhpValue, maybe_unserialize};
use wp_core::post::{
    PostKind, PostPassword, PostTerm, block_version, can_create, can_delete, can_edit, can_read,
    content_hidden, format_mysql_timestamp, front_page_permalink, mysql_to_rfc3339, mysql_unix,
    page_permalink, post_class_list, post_permalink, sample_check_status, sample_generated_slug,
    sample_permalink_is_plain, sample_permalink_template, sticky_ids, unique_post_slug,
};
use wp_db::{
    PostListQuery, PostMeta, PostOrder, PostParents, PostRow, PostTerms, RevisionInfo, SlugName,
    TermRecord,
};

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
    collection(&state, query, request.headers(), PostKind::Post).await
}

pub async fn list_pages(State(state): State<AppState>, request: Request) -> Response {
    let query = request.uri().query().unwrap_or("");
    collection(&state, query, request.headers(), PostKind::Page).await
}

pub async fn get_post(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    // Query and headers are copied out before the await. `&Request` is not
    // `Send` (`Body` is not `Sync`), so an async helper cannot borrow it.
    if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return fail(&state.site.home(), no_route(), None);
    }
    let query = request.uri().query().unwrap_or("");
    item(&state, &id, query, request.headers(), PostKind::Post).await
}

pub async fn get_page(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return fail(&state.site.home(), no_route(), None);
    }
    let query = request.uri().query().unwrap_or("");
    item(&state, &id, query, request.headers(), PostKind::Page).await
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
    if let Some(response) = crate::passwords::try_dispatch(state, path, query, headers).await {
        return response;
    }
    if let Some(response) = crate::users::try_dispatch(state, path, query, headers).await {
        return response;
    }
    if let Some(response) = crate::media::try_dispatch(state, path, query, headers).await {
        return response;
    }
    if let Some(response) = crate::comments::try_dispatch(state, path, query, headers).await {
        return response;
    }
    let Some((kind, rest)) = post_route(path) else {
        return fail(&state.site.home(), no_route(), None);
    };
    if rest.is_empty() {
        return collection(state, query, headers, kind).await;
    }
    let Some(id) = rest.strip_prefix('/') else {
        return fail(&state.site.home(), no_route(), None);
    };
    if id.is_empty() || id.contains('/') || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return fail(&state.site.home(), no_route(), None);
    }
    item(state, id, query, headers, kind).await
}

fn post_route(path: &str) -> Option<(PostKind, &str)> {
    if let Some(rest) = path.strip_prefix("/wp/v2/posts") {
        Some((PostKind::Post, rest))
    } else {
        path.strip_prefix("/wp/v2/pages")
            .map(|rest| (PostKind::Page, rest))
    }
}

async fn collection(
    state: &AppState,
    query: &str,
    headers: &HeaderMap,
    kind: PostKind,
) -> Response {
    let home = state.site.home();
    let principal = match principal(state, headers).await {
        Ok(principal) => principal,
        Err(err) => return fail(&home, err, None),
    };
    let parsed = match if kind == PostKind::Post {
        query::parse_collection(
            query,
            &principal.caps,
            principal.logged_in(),
            state.site.utc_offset_seconds(),
        )
    } else {
        query::parse_collection_for(
            query,
            &principal.caps,
            principal.logged_in(),
            state.site.utc_offset_seconds(),
            kind,
        )
    } {
        Ok(parsed) => parsed,
        Err(err) => return fail(&home, err, Some(collection_allow(kind, &principal))),
    };
    if parsed.context == Context::Edit && !can_create(kind, &principal.caps) {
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
            Some(collection_allow(kind, &principal)),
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
            Some(collection_allow(kind, &principal)),
        );
    }
    let Some(db) = &state.db else {
        return fail(
            &home,
            database_unavailable(),
            Some(collection_allow(kind, &principal)),
        );
    };
    let sticky = if kind.supports_sticky() {
        match db.option("sticky_posts").await {
            Ok(value) => sticky_ids(value.as_deref()),
            Err(err) => {
                return fail(
                    &home,
                    database_error(err),
                    Some(collection_allow(kind, &principal)),
                );
            }
        }
    } else {
        Vec::new()
    };
    let structure = match db.option("permalink_structure").await {
        Ok(value) => value.unwrap_or_default(),
        Err(err) => {
            return fail(
                &home,
                database_error(err),
                Some(collection_allow(kind, &principal)),
            );
        }
    };
    let front = match load_front_page(db, kind).await {
        Ok(front) => front,
        Err(err) => {
            return fail(
                &home,
                database_error(err),
                Some(collection_allow(kind, &principal)),
            );
        }
    };
    let list_query = list_query(&parsed, &sticky, principal.logged_in(), kind);
    let listed = match db.list_posts(&list_query).await {
        Ok(listed) => listed,
        Err(err) => {
            return fail(
                &home,
                database_error(err),
                Some(collection_allow(kind, &principal)),
            );
        }
    };
    let max_pages = total_pages(listed.total, parsed.per_page);
    if parsed.page > max_pages && listed.total > 0 {
        return fail(
            &home,
            invalid_page(),
            Some(collection_allow(kind, &principal)),
        );
    }
    let ids: Vec<i64> = listed.posts.iter().map(|post| post.id).collect();
    let terms = if kind.supports_taxonomies() {
        match db.terms_for_posts(&ids).await {
            Ok(terms) => terms,
            Err(err) => {
                return fail(
                    &home,
                    database_error(err),
                    Some(collection_allow(kind, &principal)),
                );
            }
        }
    } else {
        BTreeMap::new()
    };
    let parents = match load_parents(db, kind).await {
        Ok(parents) => parents,
        Err(err) => {
            return fail(
                &home,
                database_error(err),
                Some(collection_allow(kind, &principal)),
            );
        }
    };
    let meta = match db.meta_for_posts(&ids).await {
        Ok(meta) => meta,
        Err(err) => {
            return fail(
                &home,
                database_error(err),
                Some(collection_allow(kind, &principal)),
            );
        }
    };
    let revisions = match db.revision_info(&ids).await {
        Ok(revisions) => revisions,
        Err(err) => {
            return fail(
                &home,
                database_error(err),
                Some(collection_allow(kind, &principal)),
            );
        }
    };
    let slugs = if parsed.context == Context::Edit {
        match db.slug_names().await {
            Ok(slugs) => slugs,
            Err(err) => {
                return fail(
                    &home,
                    database_error(err),
                    Some(collection_allow(kind, &principal)),
                );
            }
        }
    } else {
        Vec::new()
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
        kind,
        parents: &parents,
        show_on_front: &front.show_on_front,
        page_on_front: front.page_on_front,
        offset_seconds: state.site.utc_offset_seconds(),
        slugs: &slugs,
    };
    let embed = query::embed_request(query);
    let mut posts = Vec::new();
    for post in listed.posts.iter().filter(|post| {
        // `edit` context keeps posts the user can update. Other contexts
        // keep posts they can read (`check_read_permission`).
        if parsed.context == Context::Edit {
            can_edit(
                kind,
                principal.id,
                &principal.caps,
                post.author,
                &post.status,
            )
        } else {
            can_read(
                kind,
                principal.id,
                &principal.caps,
                post.author,
                &post.status,
            )
        }
    }) {
        let mut body = document(
            post,
            terms.get(&post.id),
            meta.get(&post.id),
            revisions.get(&post.id).copied(),
            &view,
        );
        if let Err(err) = apply_embeds(state, &mut body, &embed, &principal, post.id).await {
            return fail(&home, err, Some(collection_allow(kind, &principal)));
        }
        posts.push(body);
    }
    let mut extra = vec![
        ("X-WP-Total", listed.total.to_string()),
        ("X-WP-TotalPages", max_pages.to_string()),
    ];
    let link = collection_link(
        &home,
        kind.rest_base(),
        &parsed.pairs,
        parsed.page,
        max_pages,
    );
    extra.push(("Link", link));
    respond(
        StatusCode::OK,
        Value::Array(posts),
        Some(collection_allow(kind, &principal)),
        &extra,
    )
}

async fn item(
    state: &AppState,
    id: &str,
    query: &str,
    headers: &HeaderMap,
    kind: PostKind,
) -> Response {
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
    let Some(post) = post.filter(|post| post.post_type == kind.name()) else {
        return fail(&home, invalid_id(), None);
    };
    if parsed.context == Context::Edit
        && !can_edit(
            kind,
            principal.id,
            &principal.caps,
            post.author,
            &post.status,
        )
    {
        return fail(&home, forbidden_context(false, principal.logged_in()), None);
    }
    if !can_read(
        kind,
        principal.id,
        &principal.caps,
        post.author,
        &post.status,
    ) {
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
    let terms = if kind.supports_taxonomies() {
        match db.terms_for_posts(&[post.id]).await {
            Ok(terms) => terms,
            Err(err) => return fail(&home, database_error(err), None),
        }
    } else {
        BTreeMap::new()
    };
    let meta = match db.meta_for_posts(&[post.id]).await {
        Ok(meta) => meta,
        Err(err) => return fail(&home, database_error(err), None),
    };
    let revisions = match db.revision_info(&[post.id]).await {
        Ok(revisions) => revisions,
        Err(err) => return fail(&home, database_error(err), None),
    };
    let sticky = if kind.supports_sticky() {
        match db.option("sticky_posts").await {
            Ok(value) => sticky_ids(value.as_deref()),
            Err(err) => return fail(&home, database_error(err), None),
        }
    } else {
        Vec::new()
    };
    let structure = match db.option("permalink_structure").await {
        Ok(value) => value.unwrap_or_default(),
        Err(err) => return fail(&home, database_error(err), None),
    };
    let front = match load_front_page(db, kind).await {
        Ok(front) => front,
        Err(err) => return fail(&home, database_error(err), None),
    };
    let parents = match load_parents(db, kind).await {
        Ok(parents) => parents,
        Err(err) => return fail(&home, database_error(err), None),
    };
    let slugs = if parsed.context == Context::Edit {
        match db.slug_names().await {
            Ok(slugs) => slugs,
            Err(err) => return fail(&home, database_error(err), None),
        }
    } else {
        Vec::new()
    };
    let allow = item_methods(kind, principal.id, &principal.caps, &post);
    let view = View {
        home: &home,
        structure: &structure,
        user_id: principal.id,
        caps: &principal.caps,
        context: parsed.context,
        password: parsed.password.as_deref(),
        fields: parsed.fields.as_deref(),
        sticky: &sticky,
        kind,
        parents: &parents,
        show_on_front: &front.show_on_front,
        page_on_front: front.page_on_front,
        offset_seconds: state.site.utc_offset_seconds(),
        slugs: &slugs,
    };
    let mut body = document(
        &post,
        terms.get(&post.id),
        meta.get(&post.id),
        revisions.get(&post.id).copied(),
        &view,
    );
    if let Err(err) = apply_embeds(
        state,
        &mut body,
        &query::embed_request(query),
        &principal,
        post.id,
    )
    .await
    {
        return fail(&home, err, None);
    }
    let link = permalink(&view, &post);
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
    resolve(state.db.as_ref(), headers).await
}

struct FrontPage {
    show_on_front: String,
    page_on_front: i64,
}

/// `show_on_front` and `page_on_front`. Posts are not hierarchical, so they
/// skip the options.
async fn load_front_page(db: &wp_db::Db, kind: PostKind) -> Result<FrontPage, wp_db::Error> {
    if !kind.hierarchical() {
        return Ok(FrontPage {
            show_on_front: String::new(),
            page_on_front: 0,
        });
    }
    let show_on_front = db.option("show_on_front").await?.unwrap_or_default();
    let page_on_front = db
        .option("page_on_front")
        .await?
        .unwrap_or_default()
        .trim()
        .parse()
        .unwrap_or(0);
    Ok(FrontPage {
        show_on_front,
        page_on_front,
    })
}

async fn load_parents(db: &wp_db::Db, kind: PostKind) -> Result<PostParents, wp_db::Error> {
    if kind.hierarchical() {
        db.post_parents(kind.name()).await
    } else {
        Ok(BTreeMap::new())
    }
}

/// Root-first ancestor slugs. A parent equal to the page itself, or a cycle, stops.
fn ancestor_slugs(parents: &PostParents, post_id: i64, mut parent: i64) -> Vec<String> {
    if parent <= 0 || parent == post_id {
        return Vec::new();
    }
    let mut chain = Vec::new();
    let mut seen = BTreeSet::from([post_id]);
    while parent > 0 && seen.insert(parent) {
        let Some((next, slug)) = parents.get(&parent) else {
            break;
        };
        if !slug.is_empty() {
            chain.push(slug.clone());
        }
        parent = *next;
    }
    chain.reverse();
    chain
}

fn permalink(view: &View<'_>, post: &PostRow) -> String {
    if view.kind.hierarchical() {
        if let Some(link) =
            front_page_permalink(view.home, view.show_on_front, view.page_on_front, post.id)
        {
            return link;
        }
        let ancestors = ancestor_slugs(view.parents, post.id, post.parent);
        let refs: Vec<&str> = ancestors.iter().map(String::as_str).collect();
        page_permalink(
            view.home,
            view.structure,
            post.id,
            &post.status,
            &post.slug,
            &refs,
        )
    } else {
        post_permalink(
            view.home,
            view.structure,
            post.id,
            &post.status,
            &post.slug,
            &post.date,
        )
    }
}

fn list_query(
    parsed: &CollectionQuery,
    sticky: &[i64],
    logged_in: bool,
    kind: PostKind,
) -> PostListQuery {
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
        post_type: kind.name().to_string(),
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
        // `WP_Query` runs `absint` on `post_parent__in`, `post_parent__not_in`,
        // and `menu_order`. `menu_order=0` still filters (`'' !== 0`).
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
        menu_order: parsed.menu_order.map(i64::saturating_abs),
        mime_type: None,
        media_type: None,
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
    kind: PostKind,
    parents: &'a PostParents,
    show_on_front: &'a str,
    page_on_front: i64,
    /// Seconds east of UTC. A stored `0000-00-00` GMT date is shown as the
    /// local clock shifted by this offset (`get_gmt_from_date`).
    offset_seconds: i32,
    /// Stored slugs for `generated_slug`. Empty outside `context=edit`.
    slugs: &'a [SlugName],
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
        && can_edit(
            view.kind,
            view.user_id,
            view.caps,
            post.author,
            &post.status,
        );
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
        view.kind.name(),
        &post.status,
        &format,
        view.kind.supports_formats(),
        password,
        meta.thumbnail_id > 0,
        &categories,
        &tags,
    );
    let link = permalink(view, post);
    let allow = item_methods(view.kind, view.user_id, view.caps, post);
    let mut body = json!({
        "id": post.id,
        "date": date_value(&post.date),
        "date_gmt": gmt_response(&post.date_gmt, &post.date, view.offset_seconds),
        "guid": { "rendered": post.guid },
        "modified": date_value(&post.modified),
        "modified_gmt": gmt_response(&post.modified_gmt, &post.modified, view.offset_seconds),
        "slug": post.slug,
        "status": post.status,
        "type": view.kind.name(),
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
        "template": meta.template,
        "meta": { "footnotes": meta_string(&meta.footnotes) },
        "class_list": class_list,
        "_links": links(view, post, meta, revisions, &allow),
    });
    if let Some(object) = body.as_object_mut() {
        if view.kind.hierarchical() {
            object.insert("parent".to_string(), json!(post.parent));
        }
        if view.kind.supports_page_attributes() {
            object.insert("menu_order".to_string(), json!(post.menu_order));
        }
        if view.kind.supports_sticky() {
            object.insert("sticky".to_string(), json!(view.sticky.contains(&post.id)));
        }
        if view.kind.supports_formats() {
            object.insert("format".to_string(), json!(format));
        }
        if view.kind.supports_taxonomies() {
            object.insert(
                "categories".to_string(),
                json!(categories.iter().map(|term| term.id).collect::<Vec<_>>()),
            );
            object.insert(
                "tags".to_string(),
                json!(tags.iter().map(|term| term.id).collect::<Vec<_>>()),
            );
        }
    }
    if view.context == Context::Edit {
        add_edit_fields(&mut body, post, view);
    }
    if view.context == Context::Embed {
        body = keep(body, EMBED_FIELDS);
    }
    if let Some(fields) = view.fields {
        body = filter_fields(&body, fields);
    }
    body
}

fn slug_taken(slugs: &[SlugName], kind: PostKind, id: i64, parent: i64, candidate: &str) -> bool {
    slugs.iter().any(|row| {
        if row.id == id || row.slug != candidate {
            return false;
        }
        if kind.hierarchical() {
            row.parent == parent && (row.post_type == kind.name() || row.post_type == "attachment")
        } else {
            row.post_type == kind.name()
        }
    })
}

fn add_edit_fields(body: &mut Value, post: &PostRow, view: &View<'_>) {
    let Some(object) = body.as_object_mut() else {
        return;
    };
    if let Some(title) = object.get_mut("title").and_then(Value::as_object_mut) {
        title.insert("raw".to_string(), json!(post.title));
    }
    if let Some(content) = object.get_mut("content").and_then(Value::as_object_mut) {
        content.insert("raw".to_string(), json!(post.content));
        content.insert(
            "block_version".to_string(),
            json!(block_version(&post.content)),
        );
    }
    if let Some(excerpt) = object.get_mut("excerpt").and_then(Value::as_object_mut) {
        excerpt.insert("raw".to_string(), json!(post.excerpt));
    }
    if let Some(guid) = object.get_mut("guid").and_then(Value::as_object_mut) {
        guid.insert("raw".to_string(), json!(post.guid));
    }
    object.insert("password".to_string(), json!(post.password));
    let ancestors = ancestor_slugs(view.parents, post.id, post.parent);
    let ancestor_refs: Vec<&str> = ancestors.iter().map(String::as_str).collect();
    let template = if let Some(link) =
        front_page_permalink(view.home, view.show_on_front, view.page_on_front, post.id)
    {
        link
    } else {
        let readable = can_read(
            view.kind,
            view.user_id,
            view.caps,
            post.author,
            &post.status,
        );
        sample_permalink_template(
            view.home,
            view.structure,
            view.kind.hierarchical(),
            post.id,
            &post.date,
            &ancestor_refs,
            sample_permalink_is_plain(&post.status, readable, view.kind.hierarchical()),
        )
    };
    object.insert("permalink_template".to_string(), json!(template));
    object.insert(
        "generated_slug".to_string(),
        json!(unique_post_slug(
            &sample_generated_slug(&post.title, post.id),
            sample_check_status(&post.status),
            view.kind.name(),
            view.kind.hierarchical(),
            view.structure,
            Some(&post.slug),
            |candidate| slug_taken(view.slugs, view.kind, post.id, post.parent, candidate),
        )),
    );
}

fn links(
    view: &View<'_>,
    post: &PostRow,
    meta: &PostMeta,
    revisions: Option<RevisionInfo>,
    allow: &[&str],
) -> Value {
    let kind = view.kind;
    let home = view.home;
    let root = format!("{}/wp-json", home.trim_end_matches('/'));
    let base = kind.rest_base();
    let self_href = format!("{root}/wp/v2/{base}/{}", post.id);
    let revisions = revisions.unwrap_or(RevisionInfo {
        count: 0,
        latest_id: 0,
    });
    let mut body = json!({
        "self": [{
            "href": self_href,
            "targetHints": { "allow": allow },
        }],
        "collection": [{ "href": format!("{root}/wp/v2/{base}") }],
        "about": [{ "href": format!("{root}/wp/v2/types/{}", kind.name()) }],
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
            "href": format!("{root}/wp/v2/{base}/{}/revisions", post.id),
        }],
        "wp:attachment": [{
            "href": format!("{root}/wp/v2/media?parent={}", post.id),
        }],
        "curies": [{
            "name": "wp",
            "href": "https://api.w.org/{rel}",
            "templated": true,
        }],
    });
    if let Some(object) = body.as_object_mut() {
        if kind.hierarchical() && post.parent > 0 {
            object.insert(
                "up".to_string(),
                json!([{
                    "embeddable": true,
                    "href": format!("{root}/wp/v2/{base}/{}", post.parent),
                }]),
            );
        }
        if kind.supports_taxonomies() {
            object.insert(
                "wp:term".to_string(),
                json!([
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
                ]),
            );
        }
    }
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
                "href": format!("{root}/wp/v2/{base}/{}/revisions/{}", post.id, revisions.latest_id),
            }]),
        );
    }
    if post.author == 0
        && let Some(object) = body.as_object_mut()
    {
        object.remove("author");
    }
    if view.context == Context::Edit
        && let Some(object) = body.as_object_mut()
    {
        for rel in edit_action_rels(kind, view.caps) {
            object.insert(rel.to_string(), json!([{ "href": self_href }]));
        }
    }
    body
}

/// Edit-context action links from `WP_REST_Posts_Controller::get_available_actions`.
fn edit_action_rels(kind: PostKind, caps: &wp_core::caps::Capabilities) -> Vec<&'static str> {
    let (publish, edit_others, edit) = match kind {
        PostKind::Post => ("publish_posts", "edit_others_posts", "edit_posts"),
        PostKind::Page => ("publish_pages", "edit_others_pages", "edit_pages"),
    };
    let mut rels = Vec::new();
    if caps.can(publish) {
        rels.push("wp:action-publish");
    }
    if caps.can("unfiltered_html") {
        rels.push("wp:action-unfiltered-html");
    }
    if kind.supports_sticky() && caps.can(edit_others) && caps.can(publish) {
        rels.push("wp:action-sticky");
    }
    // Posts and pages both support the author feature.
    if caps.can(edit_others) {
        rels.push("wp:action-assign-author");
    }
    if kind.supports_taxonomies() {
        if caps.can("manage_categories") {
            rels.push("wp:action-create-categories");
        }
        if caps.can(edit) {
            rels.push("wp:action-assign-categories");
            rels.push("wp:action-create-tags");
            rels.push("wp:action-assign-tags");
        }
    }
    rels
}

/// Fill `_embedded` from embeddable `_links` when `_embed` was requested.
///
/// Targets that 404 or are forbidden become the error object inside the
/// array. A database error fails the outer request. Embedded resources are
/// `context=embed` and do not nest another `_embedded`.
async fn apply_embeds(
    state: &AppState,
    body: &mut Value,
    spec: &query::EmbedRequest,
    principal: &crate::auth::Principal,
    post_id: i64,
) -> Result<(), RestError> {
    if matches!(spec, query::EmbedRequest::Off) {
        return Ok(());
    }
    let Some(links) = body.get("_links").cloned() else {
        return Ok(());
    };
    let mut embedded = Map::new();
    if query::wants_embed(spec, "author")
        && link_embeddable(&links, "author")
        && let Some(id) = trailing_id(&links, "author")
    {
        let user = crate::users::embed_user(state, id, principal).await?;
        embedded.insert("author".to_string(), json!([user]));
    }
    if query::wants_embed(spec, "replies") && link_embeddable(&links, "replies") {
        let replies = crate::comments::embed_for_post(state, post_id, principal).await?;
        embedded.insert("replies".to_string(), json!([replies]));
    }
    if query::wants_embed(spec, "wp:featuredmedia")
        && link_embeddable(&links, "wp:featuredmedia")
        && let Some(id) = trailing_id(&links, "wp:featuredmedia")
    {
        let media = crate::media::embed_media(state, id, principal).await?;
        embedded.insert("wp:featuredmedia".to_string(), json!([media]));
    }
    if query::wants_embed(spec, "wp:term")
        && let Some(terms) = links.get("wp:term").and_then(Value::as_array)
    {
        let mut groups = Vec::new();
        for term in terms {
            if term.get("embeddable").and_then(Value::as_bool) != Some(true) {
                continue;
            }
            let taxonomy = term.get("taxonomy").and_then(Value::as_str).unwrap_or("");
            let items = crate::terms::embed_for_post(state, taxonomy, post_id, principal).await?;
            groups.push(Value::Array(items));
        }
        if !groups.is_empty() {
            embedded.insert("wp:term".to_string(), Value::Array(groups));
        }
    }
    if query::wants_embed(spec, "up")
        && link_embeddable(&links, "up")
        && let Some(id) = trailing_id(&links, "up")
    {
        let parent = embed_up(state, id, principal).await?;
        embedded.insert("up".to_string(), json!([parent]));
    }
    if let Some(object) = body.as_object_mut() {
        object.insert(
            "_embedded".to_string(),
            if embedded.is_empty() {
                json!([])
            } else {
                Value::Object(embedded)
            },
        );
    }
    Ok(())
}

fn link_embeddable(links: &Value, relation: &str) -> bool {
    links
        .get(relation)
        .and_then(Value::as_array)
        .is_some_and(|items| {
            items
                .iter()
                .any(|item| item.get("embeddable").and_then(Value::as_bool) == Some(true))
        })
}

fn trailing_id(links: &Value, relation: &str) -> Option<i64> {
    let href = links
        .get(relation)?
        .as_array()?
        .iter()
        .find(|item| item.get("embeddable").and_then(Value::as_bool) == Some(true))?
        .get("href")?
        .as_str()?;
    let id = href.split('?').next()?.rsplit('/').next()?;
    id.parse().ok()
}

/// Parent post or page in `context=embed`, or the error WordPress would embed.
async fn embed_up(
    state: &AppState,
    id: i64,
    principal: &crate::auth::Principal,
) -> Result<Value, RestError> {
    let Some(db) = &state.db else {
        return Err(database_unavailable());
    };
    let post = db.post_by_id(id).await.map_err(database_error)?;
    let Some(post) = post else {
        return Ok(invalid_id().body());
    };
    let kind = match post.post_type.as_str() {
        "page" => PostKind::Page,
        "post" => PostKind::Post,
        _ => return Ok(invalid_id().body()),
    };
    if !can_read(
        kind,
        principal.id,
        &principal.caps,
        post.author,
        &post.status,
    ) {
        return Ok(RestError::new(
            "rest_forbidden",
            "Sorry, you are not allowed to do that.",
            if principal.logged_in() {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::UNAUTHORIZED
            },
        )
        .body());
    }
    let terms = if kind.supports_taxonomies() {
        db.terms_for_posts(&[post.id])
            .await
            .map_err(database_error)?
    } else {
        BTreeMap::new()
    };
    let meta = db
        .meta_for_posts(&[post.id])
        .await
        .map_err(database_error)?;
    let revisions = db.revision_info(&[post.id]).await.map_err(database_error)?;
    let sticky = if kind.supports_sticky() {
        sticky_ids(
            db.option("sticky_posts")
                .await
                .map_err(database_error)?
                .as_deref(),
        )
    } else {
        Vec::new()
    };
    let structure = db
        .option("permalink_structure")
        .await
        .map_err(database_error)?
        .unwrap_or_default();
    let front = load_front_page(db, kind).await.map_err(database_error)?;
    let parents = load_parents(db, kind).await.map_err(database_error)?;
    let site = state.site.get();
    let view = View {
        home: &site.home,
        structure: &structure,
        user_id: principal.id,
        caps: &principal.caps,
        context: Context::Embed,
        password: None,
        fields: None,
        sticky: &sticky,
        kind,
        parents: &parents,
        show_on_front: &front.show_on_front,
        page_on_front: front.page_on_front,
        offset_seconds: site.utc_offset_seconds(),
        slugs: &[],
    };
    Ok(document(
        &post,
        terms.get(&post.id),
        meta.get(&post.id),
        revisions.get(&post.id).copied(),
        &view,
    ))
}

pub(crate) fn item_methods(
    kind: PostKind,
    user_id: i64,
    caps: &wp_core::caps::Capabilities,
    post: &PostRow,
) -> Vec<&'static str> {
    let mut methods = Vec::new();
    if can_read(kind, user_id, caps, post.author, &post.status) {
        methods.push("GET");
    }
    if can_edit(kind, user_id, caps, post.author, &post.status) {
        methods.extend(["POST", "PUT", "PATCH"]);
    }
    if can_delete(kind, user_id, caps, post.author, &post.status) {
        methods.push("DELETE");
    }
    methods
}

pub(crate) fn collection_allow(kind: PostKind, principal: &crate::auth::Principal) -> &'static str {
    if can_create(kind, &principal.caps) {
        "GET, POST"
    } else {
        "GET"
    }
}

/// Edit-context document for a post that was just written, plus the item
/// `Allow` list. Missing and wrong-type ids are `rest_post_invalid_id`.
pub(crate) async fn edit_document(
    state: &AppState,
    id: i64,
    kind: PostKind,
    principal: &crate::auth::Principal,
) -> Result<(Value, String), RestError> {
    let Some(db) = &state.db else {
        return Err(database_unavailable());
    };
    let post = db
        .post_by_id(id)
        .await
        .map_err(database_error)?
        .filter(|post| post.post_type == kind.name())
        .ok_or_else(invalid_id)?;
    let terms = if kind.supports_taxonomies() {
        db.terms_for_posts(&[post.id])
            .await
            .map_err(database_error)?
    } else {
        BTreeMap::new()
    };
    let meta = db
        .meta_for_posts(&[post.id])
        .await
        .map_err(database_error)?;
    let revisions = db.revision_info(&[post.id]).await.map_err(database_error)?;
    let sticky = if kind.supports_sticky() {
        sticky_ids(
            db.option("sticky_posts")
                .await
                .map_err(database_error)?
                .as_deref(),
        )
    } else {
        Vec::new()
    };
    let structure = db
        .option("permalink_structure")
        .await
        .map_err(database_error)?
        .unwrap_or_default();
    let front = load_front_page(db, kind).await.map_err(database_error)?;
    let parents = load_parents(db, kind).await.map_err(database_error)?;
    let slugs = db.slug_names().await.map_err(database_error)?;
    let allow = item_methods(kind, principal.id, &principal.caps, &post);
    let site = state.site.get();
    let view = View {
        home: &site.home,
        structure: &structure,
        user_id: principal.id,
        caps: &principal.caps,
        context: Context::Edit,
        password: None,
        fields: None,
        sticky: &sticky,
        kind,
        parents: &parents,
        show_on_front: &front.show_on_front,
        page_on_front: front.page_on_front,
        offset_seconds: site.utc_offset_seconds(),
        slugs: &slugs,
    };
    let body = document(
        &post,
        terms.get(&post.id),
        meta.get(&post.id),
        revisions.get(&post.id).copied(),
        &view,
    );
    Ok((body, allow.join(", ")))
}

pub(crate) fn collection_link(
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

/// `date_gmt` / `modified_gmt` when the column is still `0000-00-00 00:00:00`.
///
/// WordPress shims that zero with `get_gmt_from_date` of the local column.
/// A real GMT value is formatted as stored.
fn gmt_response(gmt: &str, local: &str, offset_seconds: i32) -> Value {
    if gmt.trim().starts_with("0000-00-00") {
        match mysql_unix(local) {
            Some(unix) => date_value(&format_mysql_timestamp(unix - i64::from(offset_seconds))),
            None => Value::Null,
        }
    } else {
        date_value(gmt)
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
            parents: Vec::new(),
            parent_exclude: Vec::new(),
            menu_order: None,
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
        assert!(list_query(&query, &[], false, PostKind::Post).exclude_passwords);
        assert!(!list_query(&query, &[], true, PostKind::Post).exclude_passwords);
        query.search_terms.clear();
        assert!(!list_query(&query, &[], false, PostKind::Post).exclude_passwords);
    }

    #[test]
    fn any_status_keeps_the_requested_names() {
        let mut query = parsed();
        query.statuses = vec!["any".to_string(), "trash".to_string()];
        query.any_status = true;
        let listed = list_query(&query, &[], true, PostKind::Post);
        assert!(listed.any_status);
        assert_eq!(listed.statuses, ["any", "trash"]);
    }

    #[test]
    fn page_query_uses_the_page_type_and_absolute_parents() {
        let mut query = parsed();
        query.parents = vec![-26, 0];
        query.parent_exclude = vec![-1];
        query.menu_order = Some(-4);
        query.orderby = PostOrder::MenuOrder;
        let listed = list_query(&query, &[], false, PostKind::Page);
        assert_eq!(listed.post_type, "page");
        assert_eq!(listed.parents, [26, 0]);
        assert_eq!(listed.parent_exclude, [1]);
        assert_eq!(listed.menu_order, Some(4));
        assert_eq!(listed.orderby, PostOrder::MenuOrder);
        query.menu_order = Some(0);
        assert_eq!(
            list_query(&query, &[], false, PostKind::Page).menu_order,
            Some(0)
        );
    }

    #[test]
    fn page_ancestors_are_root_first_and_stop_on_a_cycle() {
        let mut parents = BTreeMap::new();
        parents.insert(26, (0, "handbook".to_string()));
        parents.insert(27, (26, "installation".to_string()));
        parents.insert(40, (41, "child".to_string()));
        parents.insert(41, (40, "parent".to_string()));
        parents.insert(42, (42, "self".to_string()));
        assert_eq!(
            ancestor_slugs(&parents, 27, 26),
            vec!["handbook".to_string()]
        );
        assert!(ancestor_slugs(&parents, 26, 0).is_empty());
        assert_eq!(ancestor_slugs(&parents, 40, 41), vec!["parent".to_string()]);
        assert!(ancestor_slugs(&parents, 42, 42).is_empty());
    }
}
