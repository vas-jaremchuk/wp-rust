//! `GET /wp/v2/comments` and `GET /wp/v2/comments/{id}`.
//!
//! Anonymous callers see approved comments. Other statuses, and the `author`
//! filters, need `edit_posts` to query. A row that is not approved is included
//! only when the caller has `moderate_comments` or wrote the comment.

use crate::AppState;
use crate::auth::database_error;
use crate::error::RestError;
use crate::posts::{self, fail};
use crate::query::{self, CommentCollectionQuery, Context};
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde_json::Value;
use wp_core::content::render_content;
use wp_core::post::{PostKind, can_read, mysql_to_rfc3339, page_permalink, post_permalink};
use wp_core::user::{
    AVATAR_SIZES, gravatar_default_arg, gravatar_hash, gravatar_rating_arg, gravatar_url,
    show_avatars,
};
use wp_db::{
    CommentListQuery, CommentOrder, CommentRow, CommentTarget, approved_values, comment_status_name,
};

const EMBED_FIELDS: &[&str] = &[
    "id",
    "author",
    "author_name",
    "author_url",
    "content",
    "date",
    "link",
    "parent",
    "type",
    "author_avatar_urls",
    "_links",
];

pub async fn list_comments(State(state): State<AppState>, request: Request) -> Response {
    collection(
        &state,
        request.uri().query().unwrap_or(""),
        request.headers(),
    )
    .await
}

pub async fn get_comment(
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

/// `?rest_route=/wp/v2/comments`. [`None`] when `path` is some other route.
pub async fn try_dispatch(
    state: &AppState,
    path: &str,
    query: &str,
    headers: &HeaderMap,
) -> Option<Response> {
    let rest = path.strip_prefix("/wp/v2/comments")?;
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

/// Approved comments on one post, in `context=embed`.
pub(crate) async fn embed_for_post(
    state: &AppState,
    post_id: i64,
    principal: &crate::auth::Principal,
) -> Result<Value, RestError> {
    let Some(db) = &state.db else {
        return Err(posts::database_unavailable());
    };
    let targets = db
        .comment_targets(&[post_id])
        .await
        .map_err(database_error)?;
    if let Some(target) = targets.get(&post_id)
        && !target_readable(target, principal)
    {
        return Ok(cannot_read_post(principal.logged_in()).body());
    }
    let listed = db
        .list_comments(&CommentListQuery {
            approved: approved_values("approve"),
            kind: Some("comment".to_string()),
            posts: vec![post_id],
            parents: Vec::new(),
            parent_exclude: Vec::new(),
            authors: Vec::new(),
            author_exclude: Vec::new(),
            author_email: None,
            include: None,
            exclude: Vec::new(),
            search: String::new(),
            before: None,
            after: None,
            order_desc: true,
            orderby: CommentOrder::DateGmt,
            offset: 0,
            limit: 10,
        })
        .await
        .map_err(database_error)?;
    let visible: Vec<CommentRow> = listed
        .comments
        .into_iter()
        .filter(|comment| comment_readable(comment, targets.get(&comment.post_id), principal))
        .collect();
    let bodies = render_all(state, &visible, Context::Embed, None, principal).await?;
    Ok(Value::Array(bodies))
}

async fn collection(state: &AppState, query: &str, headers: &HeaderMap) -> Response {
    let home = state.site.home();
    let principal = match posts::principal(state, headers).await {
        Ok(principal) => principal,
        Err(err) => return fail(&home, err, None),
    };
    let parsed = match query::parse_comment_collection(query, state.site.utc_offset_seconds()) {
        Ok(parsed) => parsed,
        Err(err) => return fail(&home, err, Some("GET")),
    };
    if let Some(err) = collection_permission(&parsed, &principal) {
        return fail(&home, err, Some("GET"));
    }
    let Some(db) = &state.db else {
        return fail(&home, posts::database_unavailable(), Some("GET"));
    };
    if let Some(err) = post_permission(db, &parsed.posts, &principal).await {
        return fail(&home, err, Some("GET"));
    }
    let list_query = list_query(&parsed);
    let listed = match db.list_comments(&list_query).await {
        Ok(listed) => listed,
        Err(err) => return fail(&home, database_error(err), Some("GET")),
    };
    let post_ids: Vec<i64> = listed
        .comments
        .iter()
        .map(|comment| comment.post_id)
        .collect();
    let targets = match db.comment_targets(&post_ids).await {
        Ok(targets) => targets,
        Err(err) => return fail(&home, database_error(err), Some("GET")),
    };
    let visible: Vec<CommentRow> = listed
        .comments
        .into_iter()
        .filter(|comment| comment_readable(comment, targets.get(&comment.post_id), &principal))
        .collect();
    let bodies = match render_all(
        state,
        &visible,
        parsed.context,
        parsed.fields.as_deref(),
        &principal,
    )
    .await
    {
        Ok(bodies) => bodies,
        Err(err) => return fail(&home, err, Some("GET")),
    };
    let max_pages = total_pages(listed.total, parsed.per_page);
    let link = posts::collection_link(&home, "comments", &parsed.pairs, parsed.page, max_pages);
    posts::respond(
        StatusCode::OK,
        Value::Array(bodies),
        Some("GET"),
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
    let comment = match db.comment_by_id(id).await {
        Ok(comment) => comment,
        Err(err) => return fail(&home, database_error(err), None),
    };
    let Some(comment) = comment else {
        return fail(&home, invalid_id(), None);
    };
    let targets = match db.comment_targets(&[comment.post_id]).await {
        Ok(targets) => targets,
        Err(err) => return fail(&home, database_error(err), None),
    };
    if comment.post_id > 0 && !targets.contains_key(&comment.post_id) {
        return fail(
            &home,
            RestError::new(
                "rest_post_invalid_id",
                "Invalid post ID.",
                StatusCode::NOT_FOUND,
            ),
            None,
        );
    }
    if parsed.context == Context::Edit && !principal.caps.can("moderate_comments") {
        return fail(&home, forbidden_context(principal.logged_in()), None);
    }
    let target = targets.get(&comment.post_id);
    if !comment_readable(&comment, target, &principal) {
        return fail(&home, cannot_read(principal.logged_in()), None);
    }
    if let Some(target) = target
        && !target_readable(target, &principal)
    {
        return fail(&home, cannot_read_post(principal.logged_in()), None);
    }
    let body = match render_all(
        state,
        std::slice::from_ref(&comment),
        parsed.context,
        parsed.fields.as_deref(),
        &principal,
    )
    .await
    {
        Ok(mut bodies) => bodies.pop().unwrap_or(Value::Null),
        Err(err) => return fail(&home, err, None),
    };
    let allow = comment_methods(&principal, &comment).join(", ");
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

async fn render_all(
    state: &AppState,
    comments: &[CommentRow],
    context: Context,
    fields: Option<&[String]>,
    principal: &crate::auth::Principal,
) -> Result<Vec<Value>, RestError> {
    let Some(db) = &state.db else {
        return Err(posts::database_unavailable());
    };
    let post_ids: Vec<i64> = comments.iter().map(|comment| comment.post_id).collect();
    let targets = db
        .comment_targets(&post_ids)
        .await
        .map_err(database_error)?;
    let ids: Vec<i64> = comments.iter().map(|comment| comment.id).collect();
    let children = db.child_parents(&ids).await.map_err(database_error)?;
    let structure = db
        .option("permalink_structure")
        .await
        .map_err(database_error)?
        .unwrap_or_default();
    let avatars = avatar_options(db).await?;
    let site = state.site.get();
    let view = CommentView {
        structure: &structure,
        avatars: &avatars,
        home: &site.home,
        context,
        fields,
        principal,
    };
    let mut bodies = Vec::with_capacity(comments.len());
    for comment in comments {
        bodies.push(document(
            comment,
            targets.get(&comment.post_id),
            children.contains(&comment.id),
            &view,
        ));
    }
    Ok(bodies)
}

struct CommentView<'a> {
    structure: &'a str,
    avatars: &'a Avatars,
    home: &'a str,
    context: Context,
    fields: Option<&'a [String]>,
    principal: &'a crate::auth::Principal,
}

struct Avatars {
    show: bool,
    default: Option<String>,
    rating: Option<String>,
}

async fn avatar_options(db: &wp_db::Db) -> Result<Avatars, RestError> {
    let show = db.option("show_avatars").await.map_err(database_error)?;
    let default = db.option("avatar_default").await.map_err(database_error)?;
    let rating = db.option("avatar_rating").await.map_err(database_error)?;
    Ok(Avatars {
        show: show_avatars(show.as_deref()),
        default: gravatar_default_arg(default.as_deref()),
        rating: gravatar_rating_arg(rating.as_deref()),
    })
}

fn document(
    comment: &CommentRow,
    target: Option<&CommentTarget>,
    has_children: bool,
    view: &CommentView<'_>,
) -> Value {
    let link = comment_link(view.home, view.structure, comment, target);
    let kind = if comment.kind.is_empty() {
        "comment"
    } else {
        comment.kind.as_str()
    };
    let mut content = serde_json::Map::new();
    content.insert(
        "rendered".to_string(),
        Value::String(render_content(&comment.content)),
    );
    if view.context == Context::Edit {
        content.insert("raw".to_string(), Value::String(comment.content.clone()));
    }
    let mut body = serde_json::json!({
        "id": comment.id,
        "post": comment.post_id,
        "parent": comment.parent,
        "author": comment.user_id,
        "author_name": comment.author_name,
        "author_url": comment.author_url,
        "date": date_value(&comment.date),
        "date_gmt": date_value(&comment.date_gmt),
        "content": Value::Object(content),
        "link": link,
        "status": comment_status_name(&comment.approved),
        "type": kind,
    });
    if let Some(object) = body.as_object_mut() {
        if view.avatars.show {
            object.insert(
                "author_avatar_urls".to_string(),
                avatar_urls(&comment.author_email, view.avatars),
            );
        }
        if view.context == Context::Edit {
            object.insert(
                "author_email".to_string(),
                Value::String(comment.author_email.clone()),
            );
            object.insert(
                "author_ip".to_string(),
                Value::String(comment.author_ip.clone()),
            );
            object.insert(
                "author_user_agent".to_string(),
                Value::String(comment.agent.clone()),
            );
        }
        if view.context != Context::Embed {
            object.insert("meta".to_string(), serde_json::json!([]));
        }
        object.insert(
            "_links".to_string(),
            comment_links(view.home, comment, target, has_children, view.principal),
        );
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

fn comment_link(
    home: &str,
    structure: &str,
    comment: &CommentRow,
    target: Option<&CommentTarget>,
) -> String {
    let permalink = match target {
        Some(target) if target.post_type == "page" => page_permalink(
            home,
            structure,
            target.id,
            &target.status,
            &target.slug,
            &[],
        ),
        Some(target) => post_permalink(
            home,
            structure,
            target.id,
            &target.status,
            &target.slug,
            &target.date,
        ),
        None => format!("{}/?p={}", home.trim_end_matches('/'), comment.post_id),
    };
    format!("{permalink}#comment-{}", comment.id)
}

fn comment_links(
    home: &str,
    comment: &CommentRow,
    target: Option<&CommentTarget>,
    has_children: bool,
    principal: &crate::auth::Principal,
) -> Value {
    let root = format!("{}/wp-json", home.trim_end_matches('/'));
    let allow = comment_methods(principal, comment);
    let mut links = serde_json::json!({
        "self": [{
            "href": format!("{root}/wp/v2/comments/{}", comment.id),
            "targetHints": { "allow": allow },
        }],
        "collection": [{ "href": format!("{root}/wp/v2/comments") }],
    });
    let Some(object) = links.as_object_mut() else {
        return links;
    };
    if comment.user_id > 0 {
        object.insert(
            "author".to_string(),
            serde_json::json!([{
                "embeddable": true,
                "href": format!("{root}/wp/v2/users/{}", comment.user_id),
            }]),
        );
    }
    if let Some(target) = target.filter(|target| target.id > 0) {
        object.insert(
            "up".to_string(),
            serde_json::json!([{
                "embeddable": true,
                "post_type": target.post_type,
                "href": format!("{root}/wp/v2/{}/{}", rest_base(&target.post_type), target.id),
            }]),
        );
    }
    if comment.parent > 0 {
        object.insert(
            "in-reply-to".to_string(),
            serde_json::json!([{
                "embeddable": true,
                "href": format!("{root}/wp/v2/comments/{}", comment.parent),
            }]),
        );
    }
    if has_children {
        object.insert(
            "children".to_string(),
            serde_json::json!([{
                "embeddable": true,
                "href": format!("{root}/wp/v2/comments?parent={}", comment.id),
            }]),
        );
    }
    links
}

fn rest_base(post_type: &str) -> &'static str {
    match post_type {
        "page" => "pages",
        "attachment" => "media",
        _ => "posts",
    }
}

fn avatar_urls(email: &str, avatars: &Avatars) -> Value {
    let hash = gravatar_hash(email);
    let mut urls = serde_json::Map::new();
    for size in AVATAR_SIZES {
        urls.insert(
            size.to_string(),
            Value::String(gravatar_url(
                &hash,
                size,
                avatars.default.as_deref(),
                avatars.rating.as_deref(),
            )),
        );
    }
    Value::Object(urls)
}

fn list_query(parsed: &CommentCollectionQuery) -> CommentListQuery {
    let offset = match parsed.offset {
        Some(value) if value != 0 => value.saturating_abs(),
        _ => parsed
            .page
            .saturating_sub(1)
            .saturating_mul(parsed.per_page),
    };
    CommentListQuery {
        approved: approved_values(&parsed.status),
        kind: Some(parsed.kind.clone()),
        posts: abs_ids(&parsed.posts),
        parents: abs_ids(&parsed.parents),
        parent_exclude: abs_ids(&parsed.parent_exclude),
        authors: abs_ids(&parsed.authors),
        author_exclude: abs_ids(&parsed.author_exclude),
        author_email: parsed.author_email.clone(),
        include: if parsed.include.is_empty() {
            None
        } else {
            Some(abs_ids(&parsed.include))
        },
        exclude: abs_ids(&parsed.exclude),
        search: parsed.search.clone(),
        before: parsed.before.clone(),
        after: parsed.after.clone(),
        order_desc: parsed.order_desc,
        orderby: parsed.orderby,
        offset,
        limit: parsed.per_page,
    }
}

fn abs_ids(ids: &[i64]) -> Vec<i64> {
    ids.iter().copied().map(i64::saturating_abs).collect()
}

fn collection_permission(
    parsed: &CommentCollectionQuery,
    principal: &crate::auth::Principal,
) -> Option<RestError> {
    if parsed.context == Context::Edit && !principal.caps.can("moderate_comments") {
        return Some(forbidden_context(principal.logged_in()));
    }
    if parsed.orderby == CommentOrder::Include && parsed.include.is_empty() {
        return Some(RestError::new(
            "rest_orderby_include_missing_include",
            "You need to define an include parameter to order by include.",
            StatusCode::BAD_REQUEST,
        ));
    }
    if principal.caps.can("edit_posts") {
        return None;
    }
    let mut forbidden = Vec::new();
    if !parsed.authors.is_empty() {
        forbidden.push("author");
    }
    if !parsed.author_exclude.is_empty() {
        forbidden.push("author_exclude");
    }
    if parsed.author_email.is_some() {
        forbidden.push("author_email");
    }
    if parsed.kind != "comment" {
        forbidden.push("type");
    }
    if parsed.status != "approve" {
        forbidden.push("status");
    }
    if forbidden.is_empty() {
        None
    } else {
        Some(RestError::new(
            "rest_forbidden_param",
            format!("Query parameter not permitted: {}", forbidden.join(", ")),
            if principal.logged_in() {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::UNAUTHORIZED
            },
        ))
    }
}

async fn post_permission(
    db: &wp_db::Db,
    posts: &[i64],
    principal: &crate::auth::Principal,
) -> Option<RestError> {
    if posts.is_empty() {
        return None;
    }
    let ids = abs_ids(posts);
    let targets = match db.comment_targets(&ids).await {
        Ok(targets) => targets,
        Err(err) => return Some(database_error(err)),
    };
    for id in ids {
        if id == 0 && !principal.caps.can("moderate_comments") {
            return Some(RestError::new(
                "rest_cannot_read",
                "Sorry, you are not allowed to read comments without a post.",
                if principal.logged_in() {
                    StatusCode::FORBIDDEN
                } else {
                    StatusCode::UNAUTHORIZED
                },
            ));
        }
        if let Some(target) = targets.get(&id)
            && !target_readable(target, principal)
        {
            return Some(cannot_read_post(principal.logged_in()));
        }
    }
    None
}

fn comment_readable(
    comment: &CommentRow,
    target: Option<&CommentTarget>,
    principal: &crate::auth::Principal,
) -> bool {
    let approved = comment.approved == "1" || comment.approved == "approve";
    if comment.post_id > 0
        && approved
        && target.is_some_and(|target| target_readable(target, principal))
    {
        return true;
    }
    if principal.id == 0 {
        return false;
    }
    if comment.post_id == 0 && !principal.caps.can("moderate_comments") {
        return false;
    }
    if comment.user_id > 0 && principal.id == comment.user_id {
        return true;
    }
    principal.caps.can("moderate_comments")
}

fn target_readable(target: &CommentTarget, principal: &crate::auth::Principal) -> bool {
    let kind = if target.post_type == "page" {
        PostKind::Page
    } else {
        PostKind::Post
    };
    can_read(
        kind,
        principal.id,
        &principal.caps,
        target.author,
        &target.status,
    )
}

fn comment_methods(principal: &crate::auth::Principal, comment: &CommentRow) -> Vec<&'static str> {
    let mut methods = vec!["GET"];
    let own = principal.id > 0 && principal.id == comment.user_id;
    if principal.caps.can("moderate_comments") || own {
        methods.extend(["POST", "PUT", "PATCH", "DELETE"]);
    }
    methods
}

fn invalid_id() -> RestError {
    RestError::new(
        "rest_comment_invalid_id",
        "Invalid comment ID.",
        StatusCode::NOT_FOUND,
    )
}

fn cannot_read(logged_in: bool) -> RestError {
    RestError::new(
        "rest_cannot_read",
        "Sorry, you are not allowed to read this comment.",
        if logged_in {
            StatusCode::FORBIDDEN
        } else {
            StatusCode::UNAUTHORIZED
        },
    )
}

fn cannot_read_post(logged_in: bool) -> RestError {
    RestError::new(
        "rest_cannot_read_post",
        "Sorry, you are not allowed to read the post for this comment.",
        if logged_in {
            StatusCode::FORBIDDEN
        } else {
            StatusCode::UNAUTHORIZED
        },
    )
}

fn forbidden_context(logged_in: bool) -> RestError {
    RestError::new(
        "rest_forbidden_context",
        "Sorry, you are not allowed to edit comments.",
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
