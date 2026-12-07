//! `GET /wp/v2/users` and `GET /wp/v2/users/{id}` in the public view.
//!
//! Anonymous requests list only users with a published post of a core
//! `show_in_rest` type (`has_published_posts`). The view shape is `id`, `name`,
//! `url`, `description`, `link`, `slug`, `avatar_urls`, `meta`, and `_links`.
//! Email, login, and roles are not part of that shape. `GET /wp/v2/users/me`
//! and `context=edit` add them for a caller who is allowed to edit the user.

use crate::AppState;
use crate::auth::database_error;
use crate::error::RestError;
use crate::posts::{self, fail};
use crate::query::{self, Context, PublishedPosts, UserCollectionQuery};
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde_json::{Value, json};
use wp_core::caps::Capabilities;
use wp_core::caps::UserGrant;
use wp_core::user::{
    AVATAR_SIZES, AuthorLink, REST_POST_TYPES, author_link, gravatar_default_arg,
    gravatar_rating_arg, gravatar_url, show_avatars,
};
use wp_db::{PublicUser, UserListQuery, UserOrder, UserProfile, UserSearchColumn};

const ANONYMOUS_SEARCH: [UserSearchColumn; 4] = [
    UserSearchColumn::Id,
    UserSearchColumn::Login,
    UserSearchColumn::Nicename,
    UserSearchColumn::DisplayName,
];

pub async fn list_users(State(state): State<AppState>, request: Request) -> Response {
    collection(
        &state,
        request.uri().query().unwrap_or(""),
        request.headers(),
    )
    .await
}

pub async fn get_user(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    if id == "me" {
        return me_from_headers(
            &state,
            request.uri().query().unwrap_or(""),
            request.headers(),
        )
        .await;
    }
    if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return fail(&state.site.home, posts::no_route(), None);
    }
    one(
        &state,
        &id,
        request.uri().query().unwrap_or(""),
        request.headers(),
    )
    .await
}

/// `GET /wp/v2/users/me`. Anonymous callers get `rest_not_logged_in`.
pub async fn current_user(
    State(state): State<AppState>,
    principal: crate::auth::Principal,
    request: Request,
) -> Response {
    render_me(&state, principal, request.uri().query().unwrap_or("")).await
}

/// `?rest_route=/wp/v2/users`. [`None`] when `path` is some other route.
pub async fn try_dispatch(
    state: &AppState,
    path: &str,
    query: &str,
    headers: &HeaderMap,
) -> Option<Response> {
    let rest = path.strip_prefix("/wp/v2/users")?;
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
        return fail(&state.site.home, posts::no_route(), None);
    };
    if id == "me" {
        return me_from_headers(state, query, headers).await;
    }
    if id.is_empty() || id.contains('/') || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return fail(&state.site.home, posts::no_route(), None);
    }
    one(state, id, query, headers).await
}

async fn me_from_headers(state: &AppState, query: &str, headers: &HeaderMap) -> Response {
    let principal = match posts::principal(state, headers).await {
        Ok(principal) => principal,
        Err(err) => return fail(&state.site.home, err, None),
    };
    render_me(state, principal, query).await
}

async fn render_me(state: &AppState, principal: crate::auth::Principal, query: &str) -> Response {
    let home = state.site.home.clone();
    let allow = me_allow(&principal);
    let parsed = match query::parse_item(query) {
        Ok(parsed) => parsed,
        Err(err) => return fail(&home, err, Some(allow)),
    };
    if !principal.logged_in() {
        return fail(&home, not_logged_in(), Some("GET"));
    }
    let Some(db) = &state.db else {
        return fail(&home, posts::database_unavailable(), Some(allow));
    };
    let user = match db.public_user(principal.id).await {
        Ok(user) => user,
        Err(err) => return fail(&home, database_error(err), Some(allow)),
    };
    let Some(user) = user else {
        return fail(&home, invalid_id(), None);
    };
    let edit = if parsed.context == Context::Edit {
        match load_edit(db, principal.id).await {
            Ok(edit) => Some(edit),
            Err(err) => return fail(&home, err, Some(allow)),
        }
    } else {
        None
    };
    let options = match load_options(db).await {
        Ok(options) => options,
        Err(err) => return fail(&home, err, Some(allow)),
    };
    let methods = self_methods(&principal, user.id, true);
    let header = methods.as_ref().map(|(header, _)| *header);
    posts::respond(
        StatusCode::OK,
        document(
            &user,
            &options,
            &home,
            parsed.context,
            parsed.fields.as_deref(),
            methods,
            edit.as_ref(),
        ),
        header,
        &[("Link", posts::api_link(&home))],
    )
}

fn me_allow(principal: &crate::auth::Principal) -> &'static str {
    if !principal.logged_in() {
        return "GET";
    }
    if principal.caps.can("delete_users") {
        "GET, POST, PUT, PATCH, DELETE"
    } else {
        "GET, POST, PUT, PATCH"
    }
}

fn not_logged_in() -> RestError {
    RestError::new(
        "rest_not_logged_in",
        "You are not currently logged in.",
        StatusCode::UNAUTHORIZED,
    )
}

async fn collection(state: &AppState, query: &str, headers: &HeaderMap) -> Response {
    let home = state.site.home.clone();
    let principal = match posts::principal(state, headers).await {
        Ok(principal) => principal,
        Err(err) => return fail(&home, err, None),
    };
    let post_allowed = principal.caps.can("create_users");
    let parsed = match query::parse_user_collection(query) {
        Ok(parsed) => parsed,
        Err(err) => {
            let get_allowed = collection_get_allowed(query, &principal.caps);
            return fail(&home, err, allow_header(get_allowed, post_allowed));
        }
    };
    if let Err(err) = collection_permission(&parsed, &principal) {
        let get_allowed = collection_get_allowed(query, &principal.caps);
        return fail(&home, err, allow_header(get_allowed, post_allowed));
    }
    let Some(db) = &state.db else {
        return fail(
            &home,
            posts::database_unavailable(),
            allow_header(true, post_allowed),
        );
    };
    let list_users = principal.caps.can("list_users");
    let published_types = published_types(&parsed, list_users);
    let offset = match parsed.offset {
        // PHP `empty(0)` is true, so `offset=0` falls back to `page`.
        Some(value) if value != 0 => value,
        _ => parsed
            .page
            .saturating_sub(1)
            .saturating_mul(parsed.per_page),
    };
    let list_query = UserListQuery {
        search: rest_search_term(&parsed.search),
        search_columns: search_columns(&parsed, list_users),
        include: parsed.include.clone(),
        exclude: parsed.exclude.clone(),
        slugs: parsed.slugs.clone(),
        published_types: published_types.clone(),
        authors_only: parsed.who_authors,
        roles: if list_users {
            parsed.roles.clone()
        } else {
            Vec::new()
        },
        order_desc: parsed.order_desc,
        orderby: parsed.orderby,
        offset,
        limit: parsed.per_page,
    };
    let listed = match db.list_users(&list_query).await {
        Ok(listed) => listed,
        Err(err) => {
            return fail(&home, database_error(err), allow_header(true, post_allowed));
        }
    };
    let options = match load_options(db).await {
        Ok(options) => options,
        Err(err) => return fail(&home, err, allow_header(true, post_allowed)),
    };
    let mut users = Vec::with_capacity(listed.users.len());
    for user in &listed.users {
        // `get_items` drops rows the caller cannot `edit_user` when the context
        // is edit. `X-WP-Total` stays the unfiltered query total.
        if parsed.context == Context::Edit && !can_edit_user(&principal, user.id) {
            continue;
        }
        let published =
            match row_is_published(db, &principal, user.id, published_types.is_some()).await {
                Ok(published) => published,
                Err(err) => return fail(&home, err, allow_header(true, post_allowed)),
            };
        let methods = self_methods(&principal, user.id, published);
        let edit = if parsed.context == Context::Edit {
            match load_edit(db, user.id).await {
                Ok(edit) => Some(edit),
                Err(err) => return fail(&home, err, allow_header(true, post_allowed)),
            }
        } else {
            None
        };
        users.push(document(
            user,
            &options,
            &home,
            parsed.context,
            parsed.fields.as_deref(),
            methods,
            edit.as_ref(),
        ));
    }
    let max_pages = total_pages(listed.total, parsed.per_page);
    let page = reported_page(offset, parsed.per_page);
    let link = posts::collection_link(&home, "users", &parsed.pairs, page, max_pages);
    posts::respond(
        StatusCode::OK,
        Value::Array(users),
        allow_header(true, post_allowed),
        &[
            ("X-WP-Total", listed.total.to_string()),
            ("X-WP-TotalPages", max_pages.to_string()),
            ("Link", link),
        ],
    )
}

async fn one(state: &AppState, id: &str, query: &str, headers: &HeaderMap) -> Response {
    let home = state.site.home.clone();
    let principal = match posts::principal(state, headers).await {
        Ok(principal) => principal,
        Err(err) => return fail(&home, err, None),
    };
    let parsed = match query::parse_item(query) {
        Ok(parsed) => parsed,
        Err(err) => {
            let allow = item_error_allow(state, id, query, &principal).await;
            return fail(&home, err, allow);
        }
    };
    let Ok(id) = id.parse::<i64>() else {
        return fail(&home, invalid_id(), None);
    };
    if id <= 0 {
        return fail(&home, invalid_id(), None);
    }
    let Some(db) = &state.db else {
        return fail(&home, posts::database_unavailable(), None);
    };
    let user = match db.public_user(id).await {
        Ok(user) => user,
        Err(err) => return fail(&home, database_error(err), None),
    };
    let Some(user) = user else {
        return fail(&home, invalid_id(), None);
    };
    let published = match user_is_counted(db, &principal.caps, id).await {
        Ok(published) => published,
        Err(err) => return fail(&home, err, None),
    };
    if let Some(reason) = view_denied(&principal, id, published, parsed.context) {
        return fail(&home, reason.error(principal.logged_in()), None);
    }
    let options = match load_options(db).await {
        Ok(options) => options,
        Err(err) => return fail(&home, err, None),
    };
    let methods = self_methods(&principal, id, true);
    let allow = methods.as_ref().map(|(header, _)| *header);
    let edit = if parsed.context == Context::Edit {
        match load_edit(db, id).await {
            Ok(edit) => Some(edit),
            Err(err) => return fail(&home, err, allow),
        }
    } else {
        None
    };
    posts::respond(
        StatusCode::OK,
        document(
            &user,
            &options,
            &home,
            parsed.context,
            parsed.fields.as_deref(),
            methods,
            edit.as_ref(),
        ),
        allow,
        &[("Link", posts::api_link(&home))],
    )
}

struct SiteOptions {
    structure: String,
    author_base: String,
    show_avatars: bool,
    avatar_default: Option<String>,
    avatar_rating: Option<String>,
}

async fn load_options(db: &wp_db::Db) -> Result<SiteOptions, RestError> {
    let show = db.option("show_avatars").await.map_err(database_error)?;
    let default = db.option("avatar_default").await.map_err(database_error)?;
    let rating = db.option("avatar_rating").await.map_err(database_error)?;
    Ok(SiteOptions {
        structure: raw_option(db, "permalink_structure").await?,
        author_base: raw_option(db, "author_base").await?,
        show_avatars: show_avatars(show.as_deref()),
        avatar_default: gravatar_default_arg(default.as_deref()),
        avatar_rating: gravatar_rating_arg(rating.as_deref()),
    })
}

async fn raw_option(db: &wp_db::Db, name: &str) -> Result<String, RestError> {
    db.option(name)
        .await
        .map(|value| value.unwrap_or_default())
        .map_err(database_error)
}

struct EditUser {
    username: String,
    first_name: String,
    last_name: String,
    email: String,
    locale: String,
    nickname: String,
    registered_date: String,
    roles: Vec<String>,
    capabilities: Vec<(String, bool)>,
    extra: Vec<(String, bool)>,
}

async fn load_edit(db: &wp_db::Db, id: i64) -> Result<EditUser, RestError> {
    let profile = db
        .user_profile(id)
        .await
        .map_err(database_error)?
        .unwrap_or_else(|| UserProfile {
            login: String::new(),
            email: String::new(),
            registered: String::new(),
            first_name: String::new(),
            last_name: String::new(),
            nickname: String::new(),
            locale: String::new(),
            capabilities: String::new(),
        });
    let roles_key = format!("{}user_roles", db.prefix());
    let roles_raw = raw_option(db, &roles_key).await?;
    let wplang = raw_option(db, "WPLANG").await?;
    let grant = UserGrant::from_stored(profile.capabilities.as_bytes(), roles_raw.as_bytes());
    Ok(EditUser {
        username: profile.login,
        first_name: profile.first_name,
        last_name: profile.last_name,
        email: profile.email,
        locale: user_locale(&profile.locale, &wplang),
        nickname: profile.nickname,
        registered_date: registered_date(&profile.registered),
        roles: grant.roles,
        capabilities: grant.caps.entries().to_vec(),
        extra: grant.extra,
    })
}

/// `get_user_locale`: a stored locale wins. Otherwise `WPLANG`, or `en_US`.
fn user_locale(stored: &str, wplang: &str) -> String {
    if !stored.is_empty() {
        return stored.to_string();
    }
    if wplang.is_empty() || wplang == "0" || wplang == "en_US" {
        "en_US".to_string()
    } else {
        wplang.to_string()
    }
}

/// `gmdate( 'c', strtotime( user_registered ) )` with WordPress's UTC timezone.
fn registered_date(raw: &str) -> String {
    let raw = raw.trim();
    if raw.len() >= 19 && raw.as_bytes().get(..4) != Some(b"0000") {
        format!("{}T{}+00:00", &raw[..10], &raw[11..19])
    } else {
        "1970-01-01T00:00:00+00:00".to_string()
    }
}

fn cap_object(entries: &[(String, bool)]) -> Value {
    let mut map = serde_json::Map::new();
    for (name, enabled) in entries {
        map.insert(name.clone(), Value::Bool(*enabled));
    }
    Value::Object(map)
}

fn document(
    user: &PublicUser,
    options: &SiteOptions,
    home: &str,
    context: Context,
    fields: Option<&[String]>,
    methods: Option<(&str, Value)>,
    edit: Option<&EditUser>,
) -> Value {
    let link = author_link(AuthorLink {
        home,
        structure: &options.structure,
        author_base: &options.author_base,
        id: user.id,
        nicename: &user.nicename,
    });
    let mut body = json!({
        "id": user.id,
        "name": user.display_name,
        "url": user.url,
        "description": user.description,
        "link": link,
        "slug": user.nicename,
    });
    if options.show_avatars {
        let urls = avatar_urls(
            &user.avatar_hash,
            options.avatar_default.as_deref(),
            options.avatar_rating.as_deref(),
        );
        if let Some(object) = body.as_object_mut() {
            object.insert("avatar_urls".to_string(), urls);
        }
    }
    if context != Context::Embed
        && let Some(object) = body.as_object_mut()
    {
        object.insert("meta".to_string(), json!([]));
    }
    if context == Context::Edit
        && let Some(edit) = edit
        && let Some(object) = body.as_object_mut()
    {
        object.insert("username".to_string(), json!(edit.username));
        object.insert("first_name".to_string(), json!(edit.first_name));
        object.insert("last_name".to_string(), json!(edit.last_name));
        object.insert("email".to_string(), json!(edit.email));
        object.insert("locale".to_string(), json!(edit.locale));
        object.insert("nickname".to_string(), json!(edit.nickname));
        object.insert("registered_date".to_string(), json!(edit.registered_date));
        object.insert("roles".to_string(), json!(edit.roles));
        object.insert("capabilities".to_string(), cap_object(&edit.capabilities));
        object.insert("extra_capabilities".to_string(), cap_object(&edit.extra));
    }
    if let Some(object) = body.as_object_mut() {
        object.insert("_links".to_string(), user_links(home, user.id, methods));
    }
    if let Some(fields) = fields {
        body = posts::filter_fields(&body, fields);
    }
    body
}

/// User object in `context=embed`, or the error WordPress would embed.
pub(crate) async fn embed_user(
    state: &AppState,
    id: i64,
    principal: &crate::auth::Principal,
) -> Result<Value, RestError> {
    let Some(db) = &state.db else {
        return Err(posts::database_unavailable());
    };
    let user = match db.public_user(id).await {
        Ok(Some(user)) => user,
        Ok(None) => return Ok(invalid_id().body()),
        Err(err) => return Err(database_error(err)),
    };
    let published = user_is_counted(db, &principal.caps, id).await?;
    if let Some(reason) = view_denied(principal, id, published, Context::Embed) {
        return Ok(reason.error(principal.logged_in()).body());
    }
    let options = load_options(db).await?;
    let methods = self_methods(principal, id, published);
    Ok(document(
        &user,
        &options,
        &state.site.home,
        Context::Embed,
        None,
        methods,
        None,
    ))
}

fn avatar_urls(hash: &str, default: Option<&str>, rating: Option<&str>) -> Value {
    let mut urls = serde_json::Map::new();
    for size in AVATAR_SIZES {
        urls.insert(
            size.to_string(),
            Value::String(gravatar_url(hash, size, default, rating)),
        );
    }
    Value::Object(urls)
}

fn user_links(home: &str, id: i64, methods: Option<(&str, Value)>) -> Value {
    let root = format!("{}/wp-json", home.trim_end_matches('/'));
    let mut self_link = json!({ "href": format!("{root}/wp/v2/users/{id}") });
    if let Some((_, allow)) = methods
        && let Some(object) = self_link.as_object_mut()
    {
        object.insert("targetHints".to_string(), json!({ "allow": allow }));
    }
    json!({
        "self": [self_link],
        "collection": [{ "href": format!("{root}/wp/v2/users") }],
    })
}

fn collection_permission(
    parsed: &UserCollectionQuery,
    principal: &crate::auth::Principal,
) -> Result<(), RestError> {
    let list_users = principal.caps.can("list_users");
    let logged_in = principal.logged_in();
    if !parsed.roles.is_empty() && !list_users {
        return Err(cannot_view(
            "Sorry, you are not allowed to filter users by role.",
            logged_in,
        ));
    }
    if !parsed.capabilities.is_empty() && !list_users {
        return Err(cannot_view(
            "Sorry, you are not allowed to filter users by capability.",
            logged_in,
        ));
    }
    if parsed.context == Context::Edit && !list_users {
        return Err(RestError::new(
            "rest_forbidden_context",
            "Sorry, you are not allowed to edit users.",
            auth_status(logged_in),
        ));
    }
    if !list_users && matches!(parsed.orderby, UserOrder::Email | UserOrder::Registered) {
        return Err(RestError::new(
            "rest_forbidden_orderby",
            "Sorry, you are not allowed to order users by this parameter.",
            auth_status(logged_in),
        ));
    }
    if parsed.who_authors && !can_query_authors(&principal.caps) {
        return Err(RestError::new(
            "rest_forbidden_who",
            "Sorry, you are not allowed to query users by this parameter.",
            auth_status(logged_in),
        ));
    }
    Ok(())
}

/// `get_items_permissions_check` against the raw query, for the `Allow` header
/// when parameter validation already failed.
fn collection_get_allowed(query: &str, caps: &Capabilities) -> bool {
    let pairs = query::query_pairs(query);
    let list_users = caps.can("list_users");
    if !list_users && !pair_list(&pairs, "roles").is_empty() {
        return false;
    }
    if !list_users && !pair_list(&pairs, "capabilities").is_empty() {
        return false;
    }
    if !list_users && last_value(&pairs, "context") == Some("edit") {
        return false;
    }
    if !list_users
        && matches!(
            last_value(&pairs, "orderby"),
            Some("email" | "registered_date")
        )
    {
        return false;
    }
    if last_value(&pairs, "who") == Some("authors") && !can_query_authors(caps) {
        return false;
    }
    true
}

async fn item_error_allow(
    state: &AppState,
    id: &str,
    query: &str,
    principal: &crate::auth::Principal,
) -> Option<&'static str> {
    let Ok(id) = id.parse::<i64>() else {
        return None;
    };
    if id <= 0 {
        return None;
    }
    let Some(db) = &state.db else {
        return None;
    };
    let exists = match db.public_user(id).await {
        Ok(user) => user.is_some(),
        Err(_) => return None,
    };
    if !exists {
        return None;
    }
    let published = match user_is_counted(db, &principal.caps, id).await {
        Ok(published) => published,
        Err(_) => return None,
    };
    let context = if last_value(&query::query_pairs(query), "context") == Some("edit") {
        Context::Edit
    } else {
        Context::View
    };
    if view_denied(principal, id, published, context).is_some() {
        return None;
    }
    let edit = can_edit_user(principal, id);
    let delete = principal.caps.can("delete_users");
    item_allow(true, edit, delete)
}

enum ViewDeny {
    Edit,
    List,
}

impl ViewDeny {
    fn error(self, logged_in: bool) -> RestError {
        match self {
            Self::Edit => RestError::new(
                "rest_forbidden_context",
                "Sorry, you are not allowed to edit this user.",
                auth_status(logged_in),
            ),
            Self::List => cannot_view("Sorry, you are not allowed to list users.", logged_in),
        }
    }
}

/// `get_item_permissions_check` after the user row has been loaded.
fn view_denied(
    principal: &crate::auth::Principal,
    user_id: i64,
    published: bool,
    context: Context,
) -> Option<ViewDeny> {
    if principal.id > 0 && principal.id == user_id {
        return None;
    }
    if context == Context::Edit && !can_edit_user(principal, user_id) {
        return Some(ViewDeny::Edit);
    }
    if !can_edit_user(principal, user_id) && !principal.caps.can("list_users") && !published {
        return Some(ViewDeny::List);
    }
    None
}

fn can_edit_user(principal: &crate::auth::Principal, user_id: i64) -> bool {
    principal.caps.can("edit_users") || (principal.id > 0 && principal.id == user_id)
}

/// `who=authors` is allowed when any core `show_in_rest` type that supports
/// `author` is editable: post and attachment (`edit_posts`), page
/// (`edit_pages`), or the template types (`edit_theme_options`).
fn can_query_authors(caps: &Capabilities) -> bool {
    caps.can("edit_posts") || caps.can("edit_pages") || caps.can("edit_theme_options")
}

/// `count_user_posts` over the core REST types, including `private` rows the
/// caller is allowed to read.
async fn user_is_counted(
    db: &wp_db::Db,
    caps: &Capabilities,
    user_id: i64,
) -> Result<bool, RestError> {
    db.user_has_counted_posts(user_id, &rest_type_strings(), &private_types(caps))
        .await
        .map_err(database_error)
}

fn private_types(caps: &Capabilities) -> Vec<String> {
    REST_POST_TYPES
        .iter()
        .copied()
        .filter(|kind| can_read_private(caps, kind))
        .map(str::to_string)
        .collect()
}

/// Primitive cap `get_posts_by_author_sql` checks for `post_status = private`.
fn can_read_private(caps: &Capabilities, kind: &str) -> bool {
    let cap = match kind {
        "post" | "attachment" | "wp_global_styles" => "read_private_posts",
        "page" => "read_private_pages",
        "nav_menu_item" | "wp_template" | "wp_template_part" | "wp_navigation"
        | "wp_font_family" | "wp_font_face" => "edit_theme_options",
        "wp_block" => "read_private_blocks",
        _ => return false,
    };
    caps.can(cap)
}

fn published_types(parsed: &UserCollectionQuery, list_users: bool) -> Option<Vec<String>> {
    let requested = match &parsed.published {
        PublishedPosts::Default => None,
        PublishedPosts::All => Some(rest_type_strings()),
        PublishedPosts::Types(types) => Some(types.clone()),
    };
    // `who=authors` replaces the automatic published-post limit. A caller who
    // can `list_users` is not limited unless they asked to be.
    if parsed.who_authors || list_users {
        requested
    } else {
        Some(requested.unwrap_or_else(rest_type_strings))
    }
}

fn rest_type_strings() -> Vec<String> {
    REST_POST_TYPES
        .iter()
        .map(|kind| (*kind).to_string())
        .collect()
}

/// A row from a published-post filter is visible. Otherwise ask the database
/// when the caller cannot list or edit users.
async fn row_is_published(
    db: &wp_db::Db,
    principal: &crate::auth::Principal,
    user_id: i64,
    filtered_by_posts: bool,
) -> Result<bool, RestError> {
    if filtered_by_posts || principal.caps.can("list_users") || can_edit_user(principal, user_id) {
        return Ok(true);
    }
    user_is_counted(db, &principal.caps, user_id).await
}

fn search_columns(parsed: &UserCollectionQuery, list_users: bool) -> Vec<UserSearchColumn> {
    if parsed.search.is_empty() {
        return Vec::new();
    }
    let requested = parsed.search_columns.clone().unwrap_or_default();
    let picked: Vec<UserSearchColumn> = requested
        .iter()
        .filter_map(|name| map_column(name))
        .collect();
    if !list_users {
        let picked: Vec<UserSearchColumn> = picked
            .into_iter()
            .filter(|column| ANONYMOUS_SEARCH.contains(column))
            .collect();
        if picked.is_empty() {
            ANONYMOUS_SEARCH.to_vec()
        } else {
            picked
        }
    } else if picked.is_empty() {
        heuristic_columns(&rest_search_term(&parsed.search))
    } else {
        picked
    }
}

fn map_column(name: &str) -> Option<UserSearchColumn> {
    match name {
        "email" => Some(UserSearchColumn::Email),
        "name" => Some(UserSearchColumn::DisplayName),
        "id" => Some(UserSearchColumn::Id),
        "username" => Some(UserSearchColumn::Login),
        "slug" => Some(UserSearchColumn::Nicename),
        _ => None,
    }
}

/// `WP_User_Query` column guess when `search_columns` was not set.
fn heuristic_columns(term: &str) -> Vec<UserSearchColumn> {
    let term = term.trim();
    if term.contains('@') {
        vec![UserSearchColumn::Email]
    } else if is_php_numeric(term) {
        vec![UserSearchColumn::Login, UserSearchColumn::Id]
    } else if term.starts_with("http://") || term.starts_with("https://") {
        vec![UserSearchColumn::Url]
    } else {
        vec![
            UserSearchColumn::Login,
            UserSearchColumn::Url,
            UserSearchColumn::Email,
            UserSearchColumn::Nicename,
            UserSearchColumn::DisplayName,
        ]
    }
}

fn is_php_numeric(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii()) && value.parse::<f64>().is_ok()
}

/// The users controller wraps `search` in `*` before `WP_User_Query` strips them.
fn rest_search_term(search: &str) -> String {
    format!("*{search}*").trim_matches('*').to_string()
}

/// Header value and the JSON list used in `targetHints.allow`.
fn self_methods(
    principal: &crate::auth::Principal,
    user_id: i64,
    published: bool,
) -> Option<(&'static str, Value)> {
    let view = view_denied(principal, user_id, published, Context::View).is_none();
    let edit = can_edit_user(principal, user_id);
    let delete = principal.caps.can("delete_users");
    let header = item_allow(view, edit, delete)?;
    let allow = Value::Array(
        header
            .split(", ")
            .map(|method| Value::String(method.to_string()))
            .collect(),
    );
    Some((header, allow))
}

fn item_allow(view: bool, edit: bool, delete: bool) -> Option<&'static str> {
    match (view, edit, delete) {
        (true, true, true) => Some("GET, POST, PUT, PATCH, DELETE"),
        (true, true, false) => Some("GET, POST, PUT, PATCH"),
        (true, false, true) => Some("GET, DELETE"),
        (true, false, false) => Some("GET"),
        (false, true, true) => Some("POST, PUT, PATCH, DELETE"),
        (false, true, false) => Some("POST, PUT, PATCH"),
        (false, false, true) => Some("DELETE"),
        (false, false, false) => None,
    }
}

fn allow_header(get_allowed: bool, post_allowed: bool) -> Option<&'static str> {
    match (get_allowed, post_allowed) {
        (true, true) => Some("GET, POST"),
        (true, false) => Some("GET"),
        (false, true) => Some("POST"),
        (false, false) => None,
    }
}

fn pair_list(pairs: &[(String, String)], name: &str) -> Vec<String> {
    let mut values = Vec::new();
    let bracket = format!("{name}[]");
    for (key, value) in pairs {
        if key == name {
            values.extend(
                value
                    .split(|ch: char| ch.is_whitespace() || ch == ',')
                    .filter(|part| !part.is_empty())
                    .map(str::to_string),
            );
        } else if key == &bracket && !value.is_empty() {
            values.push(value.clone());
        }
    }
    values
}

fn last_value<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    pairs
        .iter()
        .rev()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

fn cannot_view(message: &str, logged_in: bool) -> RestError {
    RestError::new("rest_user_cannot_view", message, auth_status(logged_in))
}

fn invalid_id() -> RestError {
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

/// `ceil(offset / per_page) + 1`, with PHP's float division.
fn reported_page(offset: i64, per_page: i64) -> i64 {
    if per_page <= 0 {
        return 1;
    }
    let page = (offset as f64) / (per_page as f64) + 1.0;
    let page = page.ceil();
    if page.is_finite() { page as i64 } else { 1 }
}

fn total_pages(total: i64, per_page: i64) -> i64 {
    if total <= 0 || per_page <= 0 {
        0
    } else {
        total.saturating_add(per_page - 1) / per_page
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allow_header_matches_the_methods_that_pass() {
        assert_eq!(allow_header(true, false), Some("GET"));
        assert_eq!(allow_header(true, true), Some("GET, POST"));
        assert_eq!(allow_header(false, false), None);
        assert_eq!(item_allow(true, true, false), Some("GET, POST, PUT, PATCH"));
        assert_eq!(item_allow(false, false, false), None);
    }

    #[test]
    fn search_wildcards_are_stripped_after_the_rest_wrap() {
        assert_eq!(rest_search_term("admin"), "admin");
        assert_eq!(rest_search_term("*foo"), "foo");
        assert_eq!(reported_page(0, 10), 1);
        assert_eq!(reported_page(15, 10), 3);
        assert_eq!(reported_page(10, 10), 2);
    }

    fn only(cap: &str) -> Capabilities {
        let roles = format!(
            "a:1:{{s:4:\"role\";a:2:{{s:4:\"name\";s:4:\"Role\";s:12:\"capabilities\";a:1:{{s:{}:\"{cap}\";b:1;}}}}}}",
            cap.len()
        );
        Capabilities::from_stored(br#"a:1:{s:4:"role";b:1;}"#, roles.as_bytes())
    }

    #[test]
    fn private_post_caps_follow_the_registered_types() {
        let anon = Capabilities::anonymous();
        assert!(private_types(&anon).is_empty());
        assert!(!can_query_authors(&anon));

        let posts = only("read_private_posts");
        assert!(can_read_private(&posts, "post"));
        assert!(can_read_private(&posts, "attachment"));
        assert!(can_read_private(&posts, "wp_global_styles"));
        assert!(!can_read_private(&posts, "page"));
        assert!(!can_read_private(&posts, "wp_block"));

        assert!(can_read_private(&only("read_private_pages"), "page"));
        assert!(can_read_private(&only("edit_theme_options"), "wp_template"));
        assert!(can_read_private(&only("read_private_blocks"), "wp_block"));

        assert!(can_query_authors(&only("edit_posts")));
        assert!(can_query_authors(&only("edit_pages")));
        assert!(can_query_authors(&only("edit_theme_options")));
        assert!(!can_query_authors(&only("read")));
    }
}
