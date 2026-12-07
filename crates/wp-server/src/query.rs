//! Query-string parsing for the posts collection and item routes.
//!
//! Validation messages follow `rest_validate_value_from_schema` in WordPress 6.8.
//! Parameter order matches `WP_REST_Posts_Controller::get_collection_params`.

use crate::error::{ParamError, RestError};
use wp_core::caps::Capabilities;
use wp_core::post::{PostKind, rfc3339_to_site_local, status_forbidden_for};
use wp_core::term::sanitize_title;
use wp_core::user::REST_POST_TYPES;
use wp_db::{CommentOrder, PostOrder, TermOrder, UserOrder};

const TERM_ORDERBY: &[&str] = &[
    "id",
    "include",
    "name",
    "slug",
    "include_slugs",
    "term_group",
    "description",
    "count",
];

const ORDERBY: &[&str] = &[
    "author",
    "date",
    "id",
    "include",
    "modified",
    "parent",
    "relevance",
    "slug",
    "include_slugs",
    "title",
];

/// Pages append `menu_order` to the posts `orderby` enum.
const PAGE_ORDERBY: &[&str] = &[
    "author",
    "date",
    "id",
    "include",
    "modified",
    "parent",
    "relevance",
    "slug",
    "include_slugs",
    "title",
    "menu_order",
];

const STATUSES: &[&str] = &[
    "publish",
    "future",
    "draft",
    "pending",
    "private",
    "trash",
    "auto-draft",
    "inherit",
    "any",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Context {
    View,
    Embed,
    Edit,
}

/// `_embed` as `rest_parse_embed_param` reads it.
///
/// A missing parameter is [`Off`]. An empty value, `0`, `1`, or `true` embeds
/// every embeddable relation. Any other value is a list of link relations.
/// PHP treats `""` and `"0"` as empty, so both mean embed everything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmbedRequest {
    Off,
    All,
    Only(Vec<String>),
}

pub fn embed_request(query: &str) -> EmbedRequest {
    let pairs = query_pairs(query);
    match last(&pairs, "_embed") {
        None => EmbedRequest::Off,
        Some(value) if value.is_empty() || value == "0" || value == "1" || value == "true" => {
            EmbedRequest::All
        }
        Some(value) => {
            let rels = split_list(value);
            if rels.is_empty() {
                EmbedRequest::All
            } else {
                EmbedRequest::Only(rels)
            }
        }
    }
}

pub fn wants_embed(request: &EmbedRequest, relation: &str) -> bool {
    match request {
        EmbedRequest::Off => false,
        EmbedRequest::All => true,
        EmbedRequest::Only(relations) => relations.iter().any(|name| name == relation),
    }
}

/// Validated `GET /wp/v2/posts` parameters, plus the original pairs for `Link`.
#[derive(Debug, Clone)]
pub struct CollectionQuery {
    pub context: Context,
    pub page: i64,
    pub per_page: i64,
    pub search: String,
    pub search_terms: Vec<String>,
    pub after: Option<String>,
    pub before: Option<String>,
    pub authors: Vec<i64>,
    pub exclude: Vec<i64>,
    pub include: Vec<i64>,
    pub offset: Option<i64>,
    pub order_desc: bool,
    pub orderby: PostOrder,
    pub slugs: Vec<String>,
    pub statuses: Vec<String>,
    pub any_status: bool,
    pub categories: Vec<i64>,
    pub tags: Vec<i64>,
    pub parents: Vec<i64>,
    pub parent_exclude: Vec<i64>,
    /// `None` when the client omitted `menu_order`. `Some(0)` is a real filter.
    pub menu_order: Option<i64>,
    pub sticky: Option<bool>,
    pub fields: Option<Vec<String>>,
    pub password: Option<String>,
    pub pairs: Vec<(String, String)>,
}

/// Validated `GET /wp/v2/posts/{id}` parameters.
#[derive(Debug, Clone)]
pub struct ItemQuery {
    pub context: Context,
    pub password: Option<String>,
    pub fields: Option<Vec<String>>,
}

pub fn parse_collection(
    query: &str,
    caps: &Capabilities,
    logged_in: bool,
    site_offset_seconds: i32,
) -> Result<CollectionQuery, RestError> {
    parse_collection_for(query, caps, logged_in, site_offset_seconds, PostKind::Post)
}

/// [`parse_collection`] for posts or pages.
///
/// Pages drop `categories`, `tags`, and `sticky`, and add `menu_order`,
/// `parent`, and `parent_exclude`. `orderby=menu_order` is pages-only.
/// Registration order matches `WP_REST_Posts_Controller::get_collection_params`.
pub fn parse_collection_for(
    query: &str,
    caps: &Capabilities,
    logged_in: bool,
    site_offset_seconds: i32,
    kind: PostKind,
) -> Result<CollectionQuery, RestError> {
    let pairs = query_pairs(query);
    let mut errors = Vec::new();

    let context = optional_enum(&pairs, "context", &["view", "embed", "edit"], &mut errors)
        .map(|value| match value.as_str() {
            "embed" => Context::Embed,
            "edit" => Context::Edit,
            _ => Context::View,
        })
        .unwrap_or(Context::View);

    let page = match optional_integer(&pairs, "page", &mut errors) {
        Some(value) => {
            if value < 1 {
                errors.push(minimum_error("page", 1));
                1
            } else {
                value
            }
        }
        None => 1,
    };

    let per_page = match optional_integer(&pairs, "per_page", &mut errors) {
        Some(value) => {
            if !(1..=100).contains(&value) {
                errors.push(between_error("per_page", 1, 100));
                10
            } else {
                value
            }
        }
        None => 10,
    };

    let search = last(&pairs, "search").unwrap_or("").to_string();
    // Registration order: after, author, before (modified_* and author_exclude are unused).
    let after = optional_datetime(&pairs, "after", site_offset_seconds, &mut errors);
    let authors = optional_id_list(&pairs, "author", &mut errors);
    let before = optional_datetime(&pairs, "before", site_offset_seconds, &mut errors);
    let exclude = optional_id_list(&pairs, "exclude", &mut errors);
    let include = optional_id_list(&pairs, "include", &mut errors);
    // `menu_order` is registered after `include` and only for pages.
    let menu_order = if kind.supports_page_attributes() {
        optional_integer(&pairs, "menu_order", &mut errors)
    } else {
        None
    };
    let offset = optional_integer(&pairs, "offset", &mut errors);

    let order = optional_enum(&pairs, "order", &["asc", "desc"], &mut errors);
    let order_desc = order.as_deref() != Some("asc");

    let orderby_values = if kind.supports_page_attributes() {
        PAGE_ORDERBY
    } else {
        ORDERBY
    };
    let orderby_name = optional_enum(&pairs, "orderby", orderby_values, &mut errors);
    let orderby = match orderby_name.as_deref() {
        Some("id") => PostOrder::Id,
        Some("include") => PostOrder::Include,
        Some("slug") => PostOrder::Slug,
        Some("include_slugs") => PostOrder::IncludeSlugs,
        Some("title") => PostOrder::Title,
        Some("modified") => PostOrder::Modified,
        Some("author") => PostOrder::Author,
        Some("parent") => PostOrder::Parent,
        Some("relevance") => PostOrder::Relevance,
        Some("menu_order") => PostOrder::MenuOrder,
        Some("date") | None => PostOrder::Date,
        _ => PostOrder::Date,
    };

    let (parents, parent_exclude) = if kind.hierarchical() {
        (
            optional_id_list(&pairs, "parent", &mut errors),
            optional_id_list(&pairs, "parent_exclude", &mut errors),
        )
    } else {
        (Vec::new(), Vec::new())
    };

    let slugs = optional_list(&pairs, "slug");
    let statuses = {
        let listed = optional_list(&pairs, "status");
        if listed.is_empty() && last(&pairs, "status").is_none() && !has_bracket(&pairs, "status") {
            vec!["publish".to_string()]
        } else {
            validate_statuses(&listed, &mut errors);
            listed
        }
    };
    let categories = if kind.supports_taxonomies() {
        optional_id_list(&pairs, "categories", &mut errors)
    } else {
        Vec::new()
    };
    let tags = if kind.supports_taxonomies() {
        optional_id_list(&pairs, "tags", &mut errors)
    } else {
        Vec::new()
    };
    let sticky = if kind.supports_sticky() {
        match last(&pairs, "sticky") {
            Some(value) => match parse_bool(value) {
                Some(sticky) => Some(sticky),
                None => {
                    errors.push(type_error("sticky", "boolean"));
                    None
                }
            },
            None => None,
        }
    } else {
        None
    };

    if !errors.is_empty() {
        return Err(RestError::invalid_params(errors));
    }

    if statuses
        .iter()
        .any(|status| status_forbidden_for(status, caps, kind))
    {
        let code = if logged_in { 403 } else { 401 };
        return Err(RestError::invalid_params(vec![ParamError {
            name: "status".to_string(),
            code: "rest_forbidden_status",
            message: "Status is forbidden.".to_string(),
            data: serde_json::json!({ "status": code }),
        }]));
    }

    let any_status = statuses.iter().any(|status| status == "any");
    let password = last(&pairs, "password").map(str::to_string);
    let fields = field_list(&pairs);

    Ok(CollectionQuery {
        context,
        page,
        per_page,
        search_terms: search.split_whitespace().map(str::to_string).collect(),
        search,
        after,
        before,
        authors,
        exclude,
        include,
        offset,
        order_desc,
        orderby,
        slugs,
        statuses,
        any_status,
        categories,
        tags,
        parents,
        parent_exclude,
        menu_order,
        sticky,
        fields,
        password,
        pairs,
    })
}

pub fn parse_item(query: &str) -> Result<ItemQuery, RestError> {
    let pairs = query_pairs(query);
    let mut errors = Vec::new();
    let context = optional_enum(&pairs, "context", &["view", "embed", "edit"], &mut errors)
        .map(|value| match value.as_str() {
            "embed" => Context::Embed,
            "edit" => Context::Edit,
            _ => Context::View,
        })
        .unwrap_or(Context::View);
    if !errors.is_empty() {
        return Err(RestError::invalid_params(errors));
    }
    Ok(ItemQuery {
        context,
        password: last(&pairs, "password").map(str::to_string),
        fields: field_list(&pairs),
    })
}

const MEDIA_STATUSES: &[&str] = &["inherit", "private", "trash"];
const MEDIA_TYPES: &[&str] = &["image", "video", "text", "application", "audio"];

/// Validated `GET /wp/v2/media` parameters.
///
/// The default status is `inherit`. `parent` is accepted even though
/// attachments are not hierarchical. Registration order follows the media
/// collection schema for the parameters this route implements.
#[derive(Debug, Clone)]
pub struct MediaCollectionQuery {
    pub context: Context,
    pub page: i64,
    pub per_page: i64,
    pub search: String,
    pub search_terms: Vec<String>,
    pub after: Option<String>,
    pub before: Option<String>,
    pub authors: Vec<i64>,
    pub exclude: Vec<i64>,
    pub include: Vec<i64>,
    pub offset: Option<i64>,
    pub order_desc: bool,
    pub orderby: PostOrder,
    pub parents: Vec<i64>,
    pub parent_exclude: Vec<i64>,
    pub slugs: Vec<String>,
    pub statuses: Vec<String>,
    pub media_type: Option<String>,
    pub mime_type: Option<String>,
    pub fields: Option<Vec<String>>,
    pub pairs: Vec<(String, String)>,
}

pub fn parse_media_collection(
    query: &str,
    caps: &Capabilities,
    logged_in: bool,
    site_offset_seconds: i32,
) -> Result<MediaCollectionQuery, RestError> {
    let pairs = query_pairs(query);
    let mut errors = Vec::new();
    let context = optional_enum(&pairs, "context", &["view", "embed", "edit"], &mut errors)
        .map(|value| match value.as_str() {
            "embed" => Context::Embed,
            "edit" => Context::Edit,
            _ => Context::View,
        })
        .unwrap_or(Context::View);
    let page = match optional_integer(&pairs, "page", &mut errors) {
        Some(value) if value < 1 => {
            errors.push(minimum_error("page", 1));
            1
        }
        Some(value) => value,
        None => 1,
    };
    let per_page = match optional_integer(&pairs, "per_page", &mut errors) {
        Some(value) if !(1..=100).contains(&value) => {
            errors.push(between_error("per_page", 1, 100));
            10
        }
        Some(value) => value,
        None => 10,
    };
    let search = last(&pairs, "search").unwrap_or("").to_string();
    let after = optional_datetime(&pairs, "after", site_offset_seconds, &mut errors);
    let authors = optional_id_list(&pairs, "author", &mut errors);
    let before = optional_datetime(&pairs, "before", site_offset_seconds, &mut errors);
    let exclude = optional_id_list(&pairs, "exclude", &mut errors);
    let include = optional_id_list(&pairs, "include", &mut errors);
    let offset = optional_integer(&pairs, "offset", &mut errors);
    let order = optional_enum(&pairs, "order", &["asc", "desc"], &mut errors);
    let order_desc = order.as_deref() != Some("asc");
    let orderby_name = optional_enum(&pairs, "orderby", ORDERBY, &mut errors);
    let orderby = match orderby_name.as_deref() {
        Some("id") => PostOrder::Id,
        Some("include") => PostOrder::Include,
        Some("slug") => PostOrder::Slug,
        Some("include_slugs") => PostOrder::IncludeSlugs,
        Some("title") => PostOrder::Title,
        Some("modified") => PostOrder::Modified,
        Some("author") => PostOrder::Author,
        Some("parent") => PostOrder::Parent,
        Some("relevance") => PostOrder::Relevance,
        Some("date") | None => PostOrder::Date,
        _ => PostOrder::Date,
    };
    let parents = optional_id_list(&pairs, "parent", &mut errors);
    let parent_exclude = optional_id_list(&pairs, "parent_exclude", &mut errors);
    let slugs = optional_list(&pairs, "slug");
    let statuses = {
        let listed = optional_list(&pairs, "status");
        if listed.is_empty() && last(&pairs, "status").is_none() && !has_bracket(&pairs, "status") {
            vec!["inherit".to_string()]
        } else {
            for (index, status) in listed.iter().enumerate() {
                if !MEDIA_STATUSES.contains(&status.as_str()) {
                    errors.push(ParamError {
                        name: "status".to_string(),
                        code: "rest_not_in_enum",
                        message: format!(
                            "status[{index}] is not one of {}.",
                            MEDIA_STATUSES.join(", ")
                        ),
                        data: serde_json::Value::Null,
                    });
                    break;
                }
            }
            listed
        }
    };
    let media_type = match last(&pairs, "media_type") {
        Some(value) if MEDIA_TYPES.contains(&value) => Some(value.to_string()),
        Some(_) => {
            errors.push(ParamError {
                name: "media_type".to_string(),
                code: "rest_not_in_enum",
                message: format!("media_type is not one of {}.", MEDIA_TYPES.join(", ")),
                data: serde_json::Value::Null,
            });
            None
        }
        None => None,
    };
    let mime_type = last(&pairs, "mime_type").map(str::to_string);

    if !errors.is_empty() {
        return Err(RestError::invalid_params(errors));
    }
    if statuses
        .iter()
        .any(|status| media_status_forbidden(status, caps))
    {
        let code = if logged_in { 403 } else { 401 };
        return Err(RestError::invalid_params(vec![ParamError {
            name: "status".to_string(),
            code: "rest_forbidden_status",
            message: "Status is forbidden.".to_string(),
            data: serde_json::json!({ "status": code }),
        }]));
    }
    Ok(MediaCollectionQuery {
        context,
        page,
        per_page,
        search_terms: search.split_whitespace().map(str::to_string).collect(),
        search,
        after,
        before,
        authors,
        exclude,
        include,
        offset,
        order_desc,
        orderby,
        parents,
        parent_exclude,
        slugs,
        statuses,
        media_type,
        mime_type,
        fields: field_list(&pairs),
        pairs,
    })
}

/// `inherit` is the public attachment status. `private` also allows
/// `read_private_posts`. Anything else needs `edit_posts`.
fn media_status_forbidden(status: &str, caps: &Capabilities) -> bool {
    if status == "inherit" {
        false
    } else {
        status_forbidden_for(status, caps, PostKind::Post)
    }
}

const COMMENT_ORDERBY: &[&str] = &[
    "date", "date_gmt", "id", "include", "post", "parent", "type",
];

/// Validated `GET /wp/v2/comments` parameters.
///
/// `author`, `author_exclude`, `author_email`, a non-default `status`, and a
/// non-default `type` are parsed here and rejected later when the caller
/// cannot `edit_posts`.
#[derive(Debug, Clone)]
pub struct CommentCollectionQuery {
    pub context: Context,
    pub page: i64,
    pub per_page: i64,
    pub search: String,
    pub after: Option<String>,
    pub before: Option<String>,
    pub authors: Vec<i64>,
    pub author_exclude: Vec<i64>,
    pub author_email: Option<String>,
    pub exclude: Vec<i64>,
    pub include: Vec<i64>,
    pub offset: Option<i64>,
    pub order_desc: bool,
    pub orderby: CommentOrder,
    pub parents: Vec<i64>,
    pub parent_exclude: Vec<i64>,
    pub posts: Vec<i64>,
    pub status: String,
    pub kind: String,
    pub fields: Option<Vec<String>>,
    pub pairs: Vec<(String, String)>,
}

pub fn parse_comment_collection(
    query: &str,
    site_offset_seconds: i32,
) -> Result<CommentCollectionQuery, RestError> {
    let pairs = query_pairs(query);
    let mut errors = Vec::new();
    let context = optional_enum(&pairs, "context", &["view", "embed", "edit"], &mut errors)
        .map(|value| match value.as_str() {
            "embed" => Context::Embed,
            "edit" => Context::Edit,
            _ => Context::View,
        })
        .unwrap_or(Context::View);
    let page = match optional_integer(&pairs, "page", &mut errors) {
        Some(value) if value < 1 => {
            errors.push(minimum_error("page", 1));
            1
        }
        Some(value) => value,
        None => 1,
    };
    let per_page = match optional_integer(&pairs, "per_page", &mut errors) {
        Some(value) if !(1..=100).contains(&value) => {
            errors.push(between_error("per_page", 1, 100));
            10
        }
        Some(value) => value,
        None => 10,
    };
    let search = last(&pairs, "search").unwrap_or("").to_string();
    let after = optional_datetime(&pairs, "after", site_offset_seconds, &mut errors);
    let authors = optional_id_list(&pairs, "author", &mut errors);
    let author_exclude = optional_id_list(&pairs, "author_exclude", &mut errors);
    let author_email = match last(&pairs, "author_email") {
        Some("") => None,
        Some(value) if wp_core::user::is_email(value) => Some(value.to_string()),
        Some(_) => {
            errors.push(ParamError {
                name: "author_email".to_string(),
                code: "rest_invalid_email",
                message: "author_email is not a valid email address.".to_string(),
                data: serde_json::Value::Null,
            });
            None
        }
        None => None,
    };
    let before = optional_datetime(&pairs, "before", site_offset_seconds, &mut errors);
    let exclude = optional_id_list(&pairs, "exclude", &mut errors);
    let include = optional_id_list(&pairs, "include", &mut errors);
    let offset = optional_integer(&pairs, "offset", &mut errors);
    let order = optional_enum(&pairs, "order", &["asc", "desc"], &mut errors);
    let order_desc = order.as_deref() != Some("asc");
    let orderby_name = optional_enum(&pairs, "orderby", COMMENT_ORDERBY, &mut errors);
    let orderby = match orderby_name.as_deref() {
        Some("date") => CommentOrder::Date,
        Some("id") => CommentOrder::Id,
        Some("include") => CommentOrder::Include,
        Some("post") => CommentOrder::Post,
        Some("parent") => CommentOrder::Parent,
        Some("type") => CommentOrder::Type,
        Some("date_gmt") | None => CommentOrder::DateGmt,
        _ => CommentOrder::DateGmt,
    };
    let parents = optional_id_list(&pairs, "parent", &mut errors);
    let parent_exclude = optional_id_list(&pairs, "parent_exclude", &mut errors);
    let posts = optional_id_list(&pairs, "post", &mut errors);
    let status = last(&pairs, "status").unwrap_or("approve").to_string();
    let kind = last(&pairs, "type").unwrap_or("comment").to_string();
    if !errors.is_empty() {
        return Err(RestError::invalid_params(errors));
    }
    Ok(CommentCollectionQuery {
        context,
        page,
        per_page,
        search,
        after,
        before,
        authors,
        author_exclude,
        author_email,
        exclude,
        include,
        offset,
        order_desc,
        orderby,
        parents,
        parent_exclude,
        posts,
        status,
        kind,
        fields: field_list(&pairs),
        pairs,
    })
}

/// Validated `GET /wp/v2/categories` or `GET /wp/v2/tags` parameters.
///
/// `hierarchical` is true for categories. Tags accept `offset` and ignore
/// `parent`. Categories accept `parent` and ignore `offset`. Registration
/// order matches `WP_REST_Terms_Controller::get_collection_params`.
#[derive(Debug, Clone)]
pub struct TermCollectionQuery {
    pub context: Context,
    pub page: i64,
    pub per_page: i64,
    pub search: String,
    pub exclude: Vec<i64>,
    pub include: Vec<i64>,
    /// Set only when the client sent a non-empty `offset` on a tag collection.
    pub offset: Option<i64>,
    pub order_desc: bool,
    pub orderby: TermOrder,
    pub hide_empty: bool,
    pub parent: Option<i64>,
    /// `None` when the client did not send `post`. `Some(0)` does not filter.
    pub post: Option<i64>,
    pub slugs: Vec<String>,
    pub fields: Option<Vec<String>>,
    pub pairs: Vec<(String, String)>,
}

pub fn parse_term_collection(
    query: &str,
    hierarchical: bool,
) -> Result<TermCollectionQuery, RestError> {
    let pairs = query_pairs(query);
    let mut errors = Vec::new();

    let context = optional_enum(&pairs, "context", &["view", "embed", "edit"], &mut errors)
        .map(|value| match value.as_str() {
            "embed" => Context::Embed,
            "edit" => Context::Edit,
            _ => Context::View,
        })
        .unwrap_or(Context::View);

    let page = match optional_integer(&pairs, "page", &mut errors) {
        Some(value) => {
            if value < 1 {
                errors.push(minimum_error("page", 1));
                1
            } else {
                value
            }
        }
        None => 1,
    };

    let per_page = match optional_integer(&pairs, "per_page", &mut errors) {
        Some(value) => {
            if !(1..=100).contains(&value) {
                errors.push(between_error("per_page", 1, 100));
                10
            } else {
                value
            }
        }
        None => 10,
    };

    // `sanitize_text_field` is not applied. Leading and trailing whitespace is
    // trimmed so a padded search still matches the term name.
    let search = last(&pairs, "search")
        .map(php_trim)
        .unwrap_or("")
        .to_string();
    let exclude = optional_id_list(&pairs, "exclude", &mut errors);
    let include = optional_id_list(&pairs, "include", &mut errors);
    let offset = if hierarchical {
        None
    } else {
        optional_integer(&pairs, "offset", &mut errors)
    };
    let order = optional_enum(&pairs, "order", &["asc", "desc"], &mut errors);
    let order_desc = order.as_deref() == Some("desc");
    let orderby_name = optional_enum(&pairs, "orderby", TERM_ORDERBY, &mut errors);
    let orderby = match orderby_name.as_deref() {
        Some("id") => TermOrder::Id,
        Some("include") => TermOrder::Include,
        Some("slug") => TermOrder::Slug,
        Some("include_slugs") => TermOrder::IncludeSlugs,
        Some("term_group") => TermOrder::TermGroup,
        Some("description") => TermOrder::Description,
        Some("count") => TermOrder::Count,
        Some("name") | None => TermOrder::Name,
        _ => TermOrder::Name,
    };
    let hide_empty = match last(&pairs, "hide_empty") {
        Some(value) => match parse_bool(value) {
            Some(hide) => hide,
            None => {
                errors.push(type_error("hide_empty", "boolean"));
                false
            }
        },
        None => false,
    };
    let parent = if hierarchical {
        optional_integer(&pairs, "parent", &mut errors)
    } else {
        None
    };
    let post = optional_integer(&pairs, "post", &mut errors);
    let slugs = optional_list(&pairs, "slug")
        .into_iter()
        .map(|slug| sanitize_title(&slug))
        .collect();

    if !errors.is_empty() {
        return Err(RestError::invalid_params(errors));
    }

    Ok(TermCollectionQuery {
        context,
        page,
        per_page,
        search,
        exclude,
        include,
        offset,
        order_desc,
        orderby,
        hide_empty,
        parent,
        post,
        slugs,
        fields: field_list(&pairs),
        pairs,
    })
}

const USER_ORDERBY: &[&str] = &[
    "id",
    "include",
    "name",
    "registered_date",
    "slug",
    "include_slugs",
    "email",
    "url",
];

const USER_SEARCH_COLUMNS: &[&str] = &["email", "name", "id", "username", "slug"];

/// What `has_published_posts` asked for, before the `list_users` default is applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublishedPosts {
    /// Omitted, or a value PHP `empty()` treats as empty (`false`, `0`, `""`).
    Default,
    /// `true` or `1`: every core `show_in_rest` post type.
    All,
    Types(Vec<String>),
}

/// Validated `GET /wp/v2/users` parameters.
///
/// Registration order matches `WP_REST_Users_Controller::get_collection_params`
/// after the shared collection params (`context`, `page`, `per_page`, `search`).
#[derive(Debug, Clone)]
pub struct UserCollectionQuery {
    pub context: Context,
    pub page: i64,
    pub per_page: i64,
    pub search: String,
    /// `None` when the client did not send `search_columns` or sent an empty list.
    pub search_columns: Option<Vec<String>>,
    pub exclude: Vec<i64>,
    pub include: Vec<i64>,
    /// `Some(0)` is a real value. PHP `empty(0)` makes the users controller ignore it.
    pub offset: Option<i64>,
    pub order_desc: bool,
    pub orderby: UserOrder,
    pub slugs: Vec<String>,
    pub roles: Vec<String>,
    pub capabilities: Vec<String>,
    pub who_authors: bool,
    pub published: PublishedPosts,
    pub fields: Option<Vec<String>>,
    pub pairs: Vec<(String, String)>,
}

pub fn parse_user_collection(query: &str) -> Result<UserCollectionQuery, RestError> {
    let pairs = query_pairs(query);
    let mut errors = Vec::new();

    let context = optional_enum(&pairs, "context", &["view", "embed", "edit"], &mut errors)
        .map(|value| match value.as_str() {
            "embed" => Context::Embed,
            "edit" => Context::Edit,
            _ => Context::View,
        })
        .unwrap_or(Context::View);

    let page = match optional_integer(&pairs, "page", &mut errors) {
        Some(value) => {
            if value < 1 {
                errors.push(minimum_error("page", 1));
                1
            } else {
                value
            }
        }
        None => 1,
    };

    let per_page = match optional_integer(&pairs, "per_page", &mut errors) {
        Some(value) => {
            if !(1..=100).contains(&value) {
                errors.push(between_error("per_page", 1, 100));
                10
            } else {
                value
            }
        }
        None => 10,
    };

    let search = last(&pairs, "search").unwrap_or("").to_string();
    let exclude = optional_id_list(&pairs, "exclude", &mut errors);
    let include = optional_id_list(&pairs, "include", &mut errors);
    let offset = optional_integer(&pairs, "offset", &mut errors);
    let order = optional_enum(&pairs, "order", &["asc", "desc"], &mut errors);
    let order_desc = order.as_deref() == Some("desc");
    let orderby_name = optional_enum(&pairs, "orderby", USER_ORDERBY, &mut errors);
    let orderby = match orderby_name.as_deref() {
        Some("id") => UserOrder::Id,
        Some("include") => UserOrder::Include,
        Some("registered_date") => UserOrder::Registered,
        Some("slug") => UserOrder::Slug,
        Some("include_slugs") => UserOrder::IncludeSlugs,
        Some("email") => UserOrder::Email,
        Some("url") => UserOrder::Url,
        Some("name") | None => UserOrder::Name,
        _ => UserOrder::Name,
    };
    let slugs = optional_list(&pairs, "slug");
    let roles = optional_list(&pairs, "roles");
    let capabilities = optional_list(&pairs, "capabilities");
    let who = optional_enum(&pairs, "who", &["authors"], &mut errors);
    let who_authors = who.as_deref() == Some("authors");
    let published = parse_published_param(&pairs, &mut errors);
    let search_columns = parse_search_columns(&pairs, &mut errors);

    if !errors.is_empty() {
        return Err(RestError::invalid_params(errors));
    }

    Ok(UserCollectionQuery {
        context,
        page,
        per_page,
        search,
        search_columns,
        exclude,
        include,
        offset,
        order_desc,
        orderby,
        slugs,
        roles,
        capabilities,
        who_authors,
        published,
        fields: field_list(&pairs),
        pairs,
    })
}

fn parse_published_param(
    pairs: &[(String, String)],
    errors: &mut Vec<ParamError>,
) -> PublishedPosts {
    let mut types = Vec::new();
    if let Some(value) = last(pairs, "has_published_posts") {
        if value.is_empty() {
            return PublishedPosts::Default;
        }
        if is_rest_boolean(value) {
            return if is_rest_true(value) {
                PublishedPosts::All
            } else {
                PublishedPosts::Default
            };
        }
        types.extend(split_list(value));
    }
    let bracket = "has_published_posts[]";
    for (key, value) in pairs {
        if key == bracket && !value.is_empty() {
            types.push(value.clone());
        }
    }
    if types.is_empty() {
        return PublishedPosts::Default;
    }
    for (index, kind) in types.iter().enumerate() {
        if !REST_POST_TYPES.contains(&kind.as_str()) {
            errors.push(ParamError {
                name: "has_published_posts".to_string(),
                code: "rest_not_in_enum",
                message: format!(
                    "has_published_posts[{index}] is not one of {}.",
                    REST_POST_TYPES.join(", ")
                ),
                data: serde_json::Value::Null,
            });
            return PublishedPosts::Default;
        }
    }
    PublishedPosts::Types(types)
}

fn parse_search_columns(
    pairs: &[(String, String)],
    errors: &mut Vec<ParamError>,
) -> Option<Vec<String>> {
    let columns = optional_list(pairs, "search_columns");
    if columns.is_empty() {
        return None;
    }
    for (index, column) in columns.iter().enumerate() {
        if !USER_SEARCH_COLUMNS.contains(&column.as_str()) {
            errors.push(ParamError {
                name: "search_columns".to_string(),
                code: "rest_not_in_enum",
                message: format!(
                    "search_columns[{index}] is not one of {}.",
                    USER_SEARCH_COLUMNS.join(", ")
                ),
                data: serde_json::Value::Null,
            });
            return None;
        }
    }
    Some(columns)
}

fn is_rest_boolean(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "true" | "false" | "1" | "0"
    )
}

fn is_rest_true(value: &str) -> bool {
    matches!(value.to_ascii_lowercase().as_str(), "true" | "1")
}

/// Collection URL with `page` replaced or appended. `rest_route` is not copied.
///
/// `rest_base` is the `wp/v2` collection (`posts`, `pages`, `categories`, `tags`).
pub fn collection_page_url(
    home: &str,
    rest_base: &str,
    pairs: &[(String, String)],
    page: i64,
) -> String {
    let mut parts = Vec::new();
    let mut saw_page = false;
    for (key, value) in pairs {
        if key == "rest_route" {
            continue;
        }
        if key == "page" {
            if !saw_page {
                parts.push(format!("page={page}"));
                saw_page = true;
            }
            continue;
        }
        parts.push(format!("{}={}", encode(key), encode(value)));
    }
    if !saw_page {
        parts.push(format!("page={page}"));
    }
    format!(
        "{}/wp-json/wp/v2/{rest_base}?{}",
        home.trim_end_matches('/'),
        parts.join("&")
    )
}

/// PHP `trim` of a query value: space, tab, LF, VT, CR, and NUL.
fn php_trim(value: &str) -> &str {
    value.trim_matches(|ch: char| matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{000b}' | '\0'))
}

pub fn query_pairs(query: &str) -> Vec<(String, String)> {
    if query.is_empty() {
        return Vec::new();
    }
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (decode(key), decode(value))
        })
        .collect()
}

fn optional_integer(
    pairs: &[(String, String)],
    name: &str,
    errors: &mut Vec<ParamError>,
) -> Option<i64> {
    let value = last(pairs, name)?;
    match parse_wp_integer(value) {
        Some(number) => Some(number),
        None => {
            errors.push(type_error(name, "integer"));
            None
        }
    }
}

fn optional_enum(
    pairs: &[(String, String)],
    name: &str,
    allowed: &[&str],
    errors: &mut Vec<ParamError>,
) -> Option<String> {
    let value = last(pairs, name)?;
    if allowed.contains(&value) {
        Some(value.to_string())
    } else {
        errors.push(ParamError {
            name: name.to_string(),
            code: "rest_not_in_enum",
            message: format!("{name} is not one of {}.", allowed.join(", ")),
            data: serde_json::Value::Null,
        });
        None
    }
}

fn optional_datetime(
    pairs: &[(String, String)],
    name: &str,
    site_offset_seconds: i32,
    errors: &mut Vec<ParamError>,
) -> Option<String> {
    let value = last(pairs, name)?;
    match rfc3339_to_site_local(value, site_offset_seconds) {
        Some(clock) => Some(clock),
        None => {
            errors.push(ParamError {
                name: name.to_string(),
                code: "rest_invalid_date",
                message: "Invalid date.".to_string(),
                data: serde_json::Value::Null,
            });
            None
        }
    }
}

fn optional_id_list(
    pairs: &[(String, String)],
    name: &str,
    errors: &mut Vec<ParamError>,
) -> Vec<i64> {
    let values = optional_list(pairs, name);
    if values.is_empty() {
        return Vec::new();
    }
    let mut ids = Vec::with_capacity(values.len());
    for (index, value) in values.iter().enumerate() {
        match parse_wp_integer(value) {
            Some(id) => ids.push(id),
            None => {
                errors.push(type_error(&format!("{name}[{index}]"), "integer"));
                // The envelope key is the parameter, not the nested path.
                if let Some(error) = errors.last_mut() {
                    error.name = name.to_string();
                }
                return Vec::new();
            }
        }
    }
    ids
}

fn validate_statuses(statuses: &[String], errors: &mut Vec<ParamError>) {
    for (index, status) in statuses.iter().enumerate() {
        if !STATUSES.contains(&status.as_str()) {
            errors.push(ParamError {
                name: "status".to_string(),
                code: "rest_not_in_enum",
                message: format!("status[{index}] is not one of {}.", STATUSES.join(", ")),
                data: serde_json::Value::Null,
            });
            return;
        }
    }
}

fn optional_list(pairs: &[(String, String)], name: &str) -> Vec<String> {
    let mut values = Vec::new();
    let bracket = format!("{name}[]");
    for (key, value) in pairs {
        if key == name {
            values.extend(split_list(value));
        } else if key == &bracket && !value.is_empty() {
            values.push(value.clone());
        }
    }
    values
}

fn has_bracket(pairs: &[(String, String)], name: &str) -> bool {
    let bracket = format!("{name}[]");
    pairs.iter().any(|(key, _)| key == &bracket)
}

fn field_list(pairs: &[(String, String)]) -> Option<Vec<String>> {
    let mut fields = Vec::new();
    if let Some(value) = last(pairs, "_fields") {
        fields.extend(split_list(value));
    }
    let bracket = "_fields[]";
    for (key, value) in pairs {
        if key == bracket {
            fields.extend(split_list(value));
        }
    }
    let fields: Vec<String> = fields
        .into_iter()
        .filter(|field| !field.is_empty())
        .collect();
    if fields.is_empty() {
        None
    } else {
        Some(fields)
    }
}

fn split_list(value: &str) -> Vec<String> {
    value
        .split(|ch: char| ch.is_whitespace() || ch == ',')
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

fn last<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    pairs
        .iter()
        .rev()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "1" | "true" => Some(true),
        "0" | "false" => Some(false),
        _ => None,
    }
}

fn parse_wp_integer(raw: &str) -> Option<i64> {
    let negative = raw.starts_with('-');
    let unsigned = raw
        .strip_prefix('+')
        .or_else(|| raw.strip_prefix('-'))
        .unwrap_or(raw);
    if unsigned.is_empty() {
        return None;
    }
    let (whole, fraction) = match unsigned.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (unsigned, None),
    };
    if whole.is_empty() || !whole.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if let Some(fraction) = fraction {
        if fraction.is_empty() || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        if fraction.bytes().any(|byte| byte != b'0') {
            return None;
        }
    }
    let value: i64 = whole.parse().ok()?;
    if negative {
        value.checked_neg()
    } else {
        Some(value)
    }
}

fn type_error(name: &str, type_name: &str) -> ParamError {
    ParamError {
        name: name.to_string(),
        code: "rest_invalid_type",
        message: format!("{name} is not of type {type_name}."),
        data: serde_json::json!({ "param": name }),
    }
}

fn minimum_error(name: &str, minimum: i64) -> ParamError {
    ParamError {
        name: name.to_string(),
        code: "rest_out_of_bounds",
        message: format!("{name} must be greater than or equal to {minimum}"),
        data: serde_json::Value::Null,
    }
}

fn between_error(name: &str, minimum: i64, maximum: i64) -> ParamError {
    ParamError {
        name: name.to_string(),
        code: "rest_out_of_bounds",
        message: format!("{name} must be between {minimum} (inclusive) and {maximum} (inclusive)"),
        data: serde_json::Value::Null,
    }
}

fn encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn decode(value: &str) -> String {
    let value = value.replace('+', " ");
    let bytes = value.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(&value[index + 1..index + 3], 16)
        {
            out.push(byte);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anonymous() -> Capabilities {
        Capabilities::anonymous()
    }

    fn body(query: &str) -> serde_json::Value {
        parse_collection(query, &anonymous(), false, 0)
            .expect_err("invalid")
            .body()
    }

    #[test]
    fn defaults_are_the_wordpress_collection_defaults() {
        let query = parse_collection("", &anonymous(), false, 0).unwrap();
        assert_eq!(query.page, 1);
        assert_eq!(query.per_page, 10);
        assert!(query.order_desc);
        assert_eq!(query.orderby, PostOrder::Date);
        assert_eq!(query.statuses, ["publish"]);
        assert_eq!(query.context, Context::View);
        assert!(query.include.is_empty());
        assert!(query.sticky.is_none());
    }

    #[test]
    fn page_and_per_page_bounds() {
        let page = body("page=0");
        assert_eq!(page["code"], "rest_invalid_param");
        assert_eq!(page["message"], "Invalid parameter(s): page");
        assert_eq!(page["data"]["status"], 400);
        assert_eq!(
            page["data"]["params"]["page"],
            "page must be greater than or equal to 1"
        );
        assert_eq!(
            page["data"]["details"]["page"]["code"],
            "rest_out_of_bounds"
        );
        assert!(page["data"]["details"]["page"]["data"].is_null());

        let per_page = body("per_page=101");
        assert_eq!(
            per_page["data"]["params"]["per_page"],
            "per_page must be between 1 (inclusive) and 100 (inclusive)"
        );
        assert_eq!(
            body("per_page=0")["data"]["params"]["per_page"],
            "per_page must be between 1 (inclusive) and 100 (inclusive)"
        );
    }

    #[test]
    fn type_enum_and_date_errors() {
        let page = body("page=abc");
        assert_eq!(
            page["data"]["params"]["page"],
            "page is not of type integer."
        );
        assert_eq!(page["data"]["details"]["page"]["code"], "rest_invalid_type");
        assert_eq!(page["data"]["details"]["page"]["data"]["param"], "page");

        assert_eq!(
            body("order=sideways")["data"]["params"]["order"],
            "order is not one of asc, desc."
        );
        let orderby = body("orderby=menu");
        assert!(
            orderby["data"]["params"]["orderby"]
                .as_str()
                .unwrap()
                .contains("include_slugs"),
            "{orderby}"
        );
        assert_eq!(
            body("before=yesterday")["data"]["params"]["before"],
            "Invalid date."
        );
        assert_eq!(
            body("before=yesterday")["data"]["details"]["before"]["code"],
            "rest_invalid_date"
        );
        assert_eq!(
            body("sticky=maybe")["data"]["params"]["sticky"],
            "sticky is not of type boolean."
        );
        assert_eq!(
            body("include=1,foo")["data"]["params"]["include"],
            "include[1] is not of type integer."
        );
    }

    #[test]
    fn several_invalid_parameters_follow_registration_order() {
        let error = body("per_page=0&page=no");
        assert_eq!(error["message"], "Invalid parameter(s): page, per_page");
    }

    #[test]
    fn anonymous_draft_status_is_forbidden() {
        let error = body("status=draft");
        assert_eq!(error["data"]["params"]["status"], "Status is forbidden.");
        assert_eq!(
            error["data"]["details"]["status"]["code"],
            "rest_forbidden_status"
        );
        assert_eq!(
            error["data"]["details"]["status"]["message"],
            "Status is forbidden."
        );
        assert_eq!(error["data"]["details"]["status"]["data"]["status"], 401);
    }

    #[test]
    fn logged_in_reader_gets_403_and_editor_may_list_drafts() {
        let reader = Capabilities::from_stored(br#"a:1:{s:4:"read";b:1;}"#, b"a:0:{}");
        let error = parse_collection("status=draft", &reader, true, 0)
            .expect_err("forbidden")
            .body();
        assert_eq!(error["data"]["details"]["status"]["data"]["status"], 403);

        let editor = Capabilities::from_stored(br#"a:1:{s:10:"edit_posts";b:1;}"#, b"a:0:{}");
        let query = parse_collection("status=draft", &editor, true, 0).unwrap();
        assert_eq!(query.statuses, ["draft"]);
        assert!(!query.any_status);
    }

    #[test]
    fn lists_dates_and_order_parse() {
        let query = parse_collection(
            "categories=2,3&tags=5&author=1&include=8,1&slug=post-01&orderby=title&order=asc&after=2024-01-01T00:00:00&before=2024-02-01T00:00:00Z&sticky=false&per_page=5&page=2",
            &anonymous(),
            false,
            0,
        )
        .unwrap();
        assert_eq!(query.categories, [2, 3]);
        assert_eq!(query.tags, [5]);
        assert_eq!(query.authors, [1]);
        assert_eq!(query.include, [8, 1]);
        assert_eq!(query.slugs, ["post-01"]);
        assert_eq!(query.orderby, PostOrder::Title);
        assert!(!query.order_desc);
        assert_eq!(query.after.as_deref(), Some("2024-01-01 00:00:00"));
        assert_eq!(query.before.as_deref(), Some("2024-02-01 00:00:00"));
        assert_eq!(query.sticky, Some(false));
        assert_eq!(query.page, 2);
        assert_eq!(query.per_page, 5);
    }

    #[test]
    fn pagination_link_keeps_query_order_and_sets_page() {
        let pairs = query_pairs("orderby=title&order=asc");
        assert_eq!(
            collection_page_url("http://wp.test", "posts", &pairs, 2),
            "http://wp.test/wp-json/wp/v2/posts?orderby=title&order=asc&page=2"
        );
        let paged = query_pairs("per_page=5&page=2");
        assert_eq!(
            collection_page_url("http://wp.test/", "posts", &paged, 1),
            "http://wp.test/wp-json/wp/v2/posts?per_page=5&page=1"
        );
    }

    #[test]
    fn whole_number_strings_are_integers() {
        let query = parse_collection("page=2.0&per_page=10.0", &anonymous(), false, 0).unwrap();
        assert_eq!(query.page, 2);
        assert_eq!(query.per_page, 10);
        assert_eq!(
            body("page=1.5")["data"]["params"]["page"],
            "page is not of type integer."
        );
    }

    #[test]
    fn invalid_author_is_reported_before_before() {
        let error = body("before=yesterday&author=no");
        assert_eq!(error["message"], "Invalid parameter(s): author, before");
    }

    #[test]
    fn zoned_before_shifts_into_the_site_offset() {
        let query =
            parse_collection("before=2024-01-20T05:00:00%2B05:00", &anonymous(), false, 0).unwrap();
        assert_eq!(query.before.as_deref(), Some("2024-01-20 00:00:00"));

        let shifted =
            parse_collection("after=2024-01-20T00:00:00Z", &anonymous(), false, 5 * 3600).unwrap();
        assert_eq!(shifted.after.as_deref(), Some("2024-01-20 05:00:00"));
    }

    #[test]
    fn term_defaults_are_name_ascending_and_hide_empty_false() {
        let categories = parse_term_collection("", true).unwrap();
        assert_eq!(categories.page, 1);
        assert_eq!(categories.per_page, 10);
        assert!(!categories.order_desc);
        assert_eq!(categories.orderby, TermOrder::Name);
        assert!(!categories.hide_empty);
        assert!(categories.parent.is_none());
        assert!(categories.offset.is_none());
        assert_eq!(categories.context, Context::View);

        let tags =
            parse_term_collection("order=desc&orderby=count&hide_empty=true", false).unwrap();
        assert!(tags.order_desc);
        assert_eq!(tags.orderby, TermOrder::Count);
        assert!(tags.hide_empty);
    }

    #[test]
    fn term_parameters_follow_registration_order() {
        let categories = parse_term_collection(
            "slug=News&parent=0&post=1&include=4,2&exclude=1&orderby=include&search=%20guide%20",
            true,
        )
        .unwrap();
        assert_eq!(categories.search, "guide");
        assert_eq!(categories.include, [4, 2]);
        assert_eq!(categories.exclude, [1]);
        assert_eq!(categories.parent, Some(0));
        assert_eq!(categories.post, Some(1));
        assert_eq!(categories.slugs, ["news"]);
        assert_eq!(categories.orderby, TermOrder::Include);
        assert!(categories.offset.is_none());

        let tags = parse_term_collection("offset=15&parent=2&orderby=id", false).unwrap();
        assert_eq!(tags.offset, Some(15));
        assert!(tags.parent.is_none());
        assert_eq!(tags.orderby, TermOrder::Id);

        let error = term_body("per_page=0&page=no&orderby=menu", true);
        assert_eq!(
            error["message"],
            "Invalid parameter(s): page, per_page, orderby"
        );
        assert_eq!(
            term_body("hide_empty=maybe", true)["data"]["params"]["hide_empty"],
            "hide_empty is not of type boolean."
        );
        assert_eq!(
            term_body("parent=no", true)["data"]["params"]["parent"],
            "parent is not of type integer."
        );
        assert!(
            term_body("orderby=menu", false)["data"]["params"]["orderby"]
                .as_str()
                .unwrap()
                .contains("include_slugs")
        );
        let tags_ignore_parent = parse_term_collection("parent=no&offset=4", false).unwrap();
        assert!(tags_ignore_parent.parent.is_none());
        assert_eq!(tags_ignore_parent.offset, Some(4));
        assert_eq!(
            term_body("offset=no", false)["data"]["params"]["offset"],
            "offset is not of type integer."
        );
        let categories_ignore_offset = parse_term_collection("offset=no&parent=0", true).unwrap();
        assert_eq!(categories_ignore_offset.parent, Some(0));
        assert!(categories_ignore_offset.offset.is_none());
    }

    fn term_body(query: &str, hierarchical: bool) -> serde_json::Value {
        parse_term_collection(query, hierarchical)
            .expect_err("invalid")
            .body()
    }

    #[test]
    fn anonymous_any_status_is_forbidden_and_editor_may_ask() {
        let error = body("status=any");
        assert_eq!(
            error["data"]["details"]["status"]["code"],
            "rest_forbidden_status"
        );
        let editor = Capabilities::from_stored(br#"a:1:{s:10:"edit_posts";b:1;}"#, b"a:0:{}");
        let query = parse_collection("status=any", &editor, true, 0).unwrap();
        assert!(query.any_status);
        assert_eq!(query.statuses, ["any"]);
    }

    fn page_query(query: &str) -> CollectionQuery {
        parse_collection_for(query, &anonymous(), false, 0, PostKind::Page).unwrap()
    }

    fn page_body(query: &str) -> serde_json::Value {
        parse_collection_for(query, &anonymous(), false, 0, PostKind::Page)
            .expect_err("invalid")
            .body()
    }

    #[test]
    fn pages_take_parent_menu_order_and_not_post_taxonomies() {
        let query = page_query(
            "parent=26,0&parent_exclude=28&menu_order=0&orderby=menu_order&order=asc&categories=2&tags=5&sticky=true",
        );
        assert_eq!(query.parents, [26, 0]);
        assert_eq!(query.parent_exclude, [28]);
        assert_eq!(query.menu_order, Some(0));
        assert_eq!(query.orderby, PostOrder::MenuOrder);
        assert!(!query.order_desc);
        assert!(query.categories.is_empty());
        assert!(query.tags.is_empty());
        assert!(query.sticky.is_none());

        let posts = parse_collection(
            "orderby=menu_order&parent=1&menu_order=2&categories=2&sticky=false",
            &anonymous(),
            false,
            0,
        );
        assert!(posts.is_err(), "posts reject orderby=menu_order");
        let message = posts.expect_err("invalid").body();
        assert!(
            !message["data"]["params"]["orderby"]
                .as_str()
                .unwrap()
                .contains("menu_order")
        );

        let ignored = parse_collection(
            "parent=no&menu_order=no&sticky=false",
            &anonymous(),
            false,
            0,
        )
        .unwrap();
        assert!(ignored.parents.is_empty());
        assert!(ignored.menu_order.is_none());
        assert_eq!(ignored.sticky, Some(false));
    }

    #[test]
    fn page_parameter_errors_follow_registration_order() {
        let error = page_body("parent=no&orderby=menu&menu_order=no");
        assert_eq!(
            error["message"],
            "Invalid parameter(s): menu_order, orderby, parent"
        );
        assert!(
            error["data"]["params"]["orderby"]
                .as_str()
                .unwrap()
                .contains("menu_order")
        );
        assert_eq!(
            page_body("parent_exclude=x")["data"]["params"]["parent_exclude"],
            "parent_exclude[0] is not of type integer."
        );

        let editor = Capabilities::from_stored(br#"a:1:{s:10:"edit_pages";b:1;}"#, b"a:0:{}");
        let drafts =
            parse_collection_for("status=draft", &editor, true, 0, PostKind::Page).unwrap();
        assert_eq!(drafts.statuses, ["draft"]);
        let posts_only = Capabilities::from_stored(br#"a:1:{s:10:"edit_posts";b:1;}"#, b"a:0:{}");
        let forbidden = parse_collection_for("status=draft", &posts_only, true, 0, PostKind::Page)
            .expect_err("pages need edit_pages")
            .body();
        assert_eq!(
            forbidden["data"]["details"]["status"]["code"],
            "rest_forbidden_status"
        );
    }

    #[test]
    fn user_collection_defaults_to_name_ascending() {
        let query = parse_user_collection("").unwrap();
        assert_eq!(query.page, 1);
        assert_eq!(query.per_page, 10);
        assert!(!query.order_desc);
        assert_eq!(query.orderby, UserOrder::Name);
        assert_eq!(query.context, Context::View);
        assert_eq!(query.published, PublishedPosts::Default);
        assert!(!query.who_authors);
        assert!(query.search_columns.is_none());

        let filtered = parse_user_collection(
            "orderby=include&order=desc&include=3,1&slug=editor&has_published_posts=page,post&search_columns=name",
        )
        .unwrap();
        assert!(filtered.order_desc);
        assert_eq!(filtered.orderby, UserOrder::Include);
        assert_eq!(filtered.include, vec![3, 1]);
        assert_eq!(filtered.slugs, ["editor"]);
        assert_eq!(
            filtered.published,
            PublishedPosts::Types(vec!["page".into(), "post".into()])
        );
        assert_eq!(
            filtered.search_columns.as_deref(),
            Some(["name".to_string()].as_slice())
        );

        let all = parse_user_collection("has_published_posts=true").unwrap();
        assert_eq!(all.published, PublishedPosts::All);
        let off = parse_user_collection("has_published_posts=0").unwrap();
        assert_eq!(off.published, PublishedPosts::Default);

        let bad = parse_user_collection("orderby=title&page=0").expect_err("invalid");
        assert_eq!(bad.body()["message"], "Invalid parameter(s): page, orderby");
    }
}
