//! Read queries for `wp_posts` and the term and meta rows a post response needs.
//!
//! Table names come from the validated prefix. Every caller value is a bound
//! parameter. `LIMIT` and `OFFSET` are decimal integers checked in this module.

use crate::Db;
use crate::error::Error;
use sqlx::Row;
use sqlx::mysql::{MySqlArguments, MySqlRow};
use sqlx::query::Query;
use std::collections::BTreeMap;

/// One `wp_posts` row used by the REST post resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostRow {
    pub id: i64,
    pub author: i64,
    pub date: String,
    pub date_gmt: String,
    pub content: String,
    pub title: String,
    pub excerpt: String,
    pub status: String,
    pub comment_status: String,
    pub ping_status: String,
    pub password: String,
    pub slug: String,
    pub modified: String,
    pub modified_gmt: String,
    pub parent: i64,
    pub menu_order: i64,
    pub guid: String,
    pub post_type: String,
    pub mime_type: String,
}

/// Attachment file meta the media route reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AttachmentFile {
    pub path: String,
    pub metadata: String,
    pub alt: String,
}

/// How a collection is ordered. The variant is a fixed column, never raw SQL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostOrder {
    Date,
    Id,
    Title,
    Slug,
    Modified,
    Include,
    Author,
    Parent,
    Relevance,
    IncludeSlugs,
    MenuOrder,
}

/// `post_id → (parent, slug)` for hierarchical permalinks.
pub type PostParents = BTreeMap<i64, (i64, String)>;

/// One stored slug `get_sample_permalink` passes to `wp_unique_post_slug`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlugName {
    pub id: i64,
    pub parent: i64,
    pub post_type: String,
    pub slug: String,
}

/// Filters for `GET /wp/v2/posts` and `GET /wp/v2/pages`. Empty `include` matches nothing.
#[derive(Debug, Clone)]
pub struct PostListQuery {
    pub post_type: String,
    pub statuses: Vec<String>,
    /// `status=any` skips the status filter. `statuses` is then ignored.
    pub any_status: bool,
    pub search_terms: Vec<String>,
    /// `None` means the client did not send `include`.
    pub include: Option<Vec<i64>>,
    pub exclude: Vec<i64>,
    pub slugs: Vec<String>,
    /// Anonymous `search` drops password-protected rows.
    pub exclude_passwords: bool,
    pub authors: Vec<i64>,
    pub categories: Vec<i64>,
    pub tags: Vec<i64>,
    /// `post_parent__in`. Empty means the client did not constrain parents.
    pub parents: Vec<i64>,
    /// `post_parent__not_in`.
    pub parent_exclude: Vec<i64>,
    /// Set only when the client sent `menu_order`, including `0`.
    pub menu_order: Option<i64>,
    /// Exact `post_mime_type`, for `GET /wp/v2/media`.
    pub mime_type: Option<String>,
    /// MIME type prefix (`image` matches `image/%`).
    pub media_type: Option<String>,
    pub before: Option<String>,
    pub after: Option<String>,
    pub order_desc: bool,
    pub orderby: PostOrder,
    pub offset: i64,
    pub limit: i64,
}

/// One page of posts plus the unpaged total (`SQL_CALC_FOUND_ROWS`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostList {
    pub total: i64,
    pub posts: Vec<PostRow>,
}

/// A category, tag, or format term attached to a post.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermRecord {
    pub id: i64,
    pub name: String,
    pub slug: String,
}

/// Terms grouped the way the post controller reads them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PostTerms {
    pub categories: Vec<TermRecord>,
    pub tags: Vec<TermRecord>,
    pub format: Option<String>,
}

/// Post meta the view context reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PostMeta {
    pub thumbnail_id: i64,
    pub template: String,
    pub footnotes: String,
}

/// Revision count and the highest revision id, for `version-history`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RevisionInfo {
    pub count: i64,
    pub latest_id: i64,
}

enum Bind {
    I64(i64),
    Text(String),
}

impl Db {
    /// Published (or otherwise filtered) rows of `query.post_type`.
    pub async fn list_posts(&self, query: &PostListQuery) -> Result<PostList, Error> {
        let posts = self.table_name("posts");
        let (filter_sql, filter_binds) = where_clause(self, query);
        let count_sql =
            format!("SELECT CAST(COUNT(*) AS SIGNED) FROM {posts} p WHERE {filter_sql}");
        let total: i64 = bind_all(&count_sql, &filter_binds)
            .fetch_one(&self.pool)
            .await?
            .try_get(0)?;

        let (order_sql, order_binds) = order_clause(query);
        let limit = query.limit.max(0);
        let offset = query.offset.max(0);
        let list_sql = format!(
            "SELECT {POST_COLUMNS} FROM {posts} p WHERE {filter_sql} ORDER BY {order_sql} LIMIT {limit} OFFSET {offset}"
        );
        let mut binds = filter_binds;
        binds.extend(order_binds);
        let rows = bind_all(&list_sql, &binds).fetch_all(&self.pool).await?;
        let mut posts = Vec::with_capacity(rows.len());
        for row in rows {
            posts.push(read_post(&row)?);
        }
        Ok(PostList { total, posts })
    }

    /// A post row by id, including pages and attachments. The caller checks type.
    pub async fn post_by_id(&self, id: i64) -> Result<Option<PostRow>, Error> {
        if id <= 0 {
            return Ok(None);
        }
        let posts = self.table_name("posts");
        let sql = format!("SELECT {POST_COLUMNS} FROM {posts} p WHERE p.ID = ? LIMIT 1");
        let row = bind_all(&sql, &[Bind::I64(id)])
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(read_post).transpose()
    }

    /// Slug rows `wp_unique_post_slug` compares against for posts, pages, and attachments.
    pub async fn slug_names(&self) -> Result<Vec<SlugName>, Error> {
        let posts = self.table_name("posts");
        let sql = format!(
            "SELECT CAST(p.ID AS SIGNED) AS id, CAST(p.post_parent AS SIGNED) AS parent, \
             p.post_type AS post_type, p.post_name AS slug \
             FROM {posts} p WHERE p.post_type IN ('post', 'page', 'attachment')"
        );
        let rows = sqlx::query(&sql).fetch_all(&self.pool).await?;
        let mut names = Vec::with_capacity(rows.len());
        for row in rows {
            names.push(SlugName {
                id: row.try_get("id")?,
                parent: row.try_get("parent")?,
                post_type: row.try_get("post_type")?,
                slug: row.try_get("slug")?,
            });
        }
        Ok(names)
    }

    /// Id, parent, and slug for every row of `post_type`, for page permalinks.
    pub async fn post_parents(&self, post_type: &str) -> Result<PostParents, Error> {
        let mut parents = BTreeMap::new();
        if post_type.is_empty() {
            return Ok(parents);
        }
        let posts = self.table_name("posts");
        let sql = format!(
            "SELECT CAST(p.ID AS SIGNED) AS id, CAST(p.post_parent AS SIGNED) AS parent, \
             p.post_name AS slug FROM {posts} p WHERE p.post_type = ?"
        );
        let rows = bind_all(&sql, &[Bind::Text(post_type.to_string())])
            .fetch_all(&self.pool)
            .await?;
        for row in rows {
            let id: i64 = row.try_get("id")?;
            let parent: i64 = row.try_get("parent")?;
            let slug: String = row.try_get("slug")?;
            parents.insert(id, (parent, slug));
        }
        Ok(parents)
    }

    /// Categories, tags, and post formats for these post ids, ordered by name.
    pub async fn terms_for_posts(&self, ids: &[i64]) -> Result<BTreeMap<i64, PostTerms>, Error> {
        let mut grouped = BTreeMap::new();
        if ids.is_empty() {
            return Ok(grouped);
        }
        let relationships = self.table_name("term_relationships");
        let taxonomy = self.table_name("term_taxonomy");
        let terms = self.table_name("terms");
        let marks = placeholders(ids.len());
        let sql = format!(
            "SELECT CAST(tr.object_id AS SIGNED) AS object_id, tt.taxonomy AS taxonomy, \
             CAST(t.term_id AS SIGNED) AS term_id, t.name AS name, t.slug AS slug \
             FROM {relationships} tr \
             INNER JOIN {taxonomy} tt ON tt.term_taxonomy_id = tr.term_taxonomy_id \
             INNER JOIN {terms} t ON t.term_id = tt.term_id \
             WHERE tr.object_id IN ({marks}) \
             AND tt.taxonomy IN ('category', 'post_tag', 'post_format') \
             ORDER BY t.name ASC, t.term_id ASC"
        );
        let binds: Vec<Bind> = ids.iter().copied().map(Bind::I64).collect();
        let rows = bind_all(&sql, &binds).fetch_all(&self.pool).await?;
        for row in rows {
            let object_id: i64 = row.try_get("object_id")?;
            let taxonomy: String = row.try_get("taxonomy")?;
            let term = TermRecord {
                id: row.try_get("term_id")?,
                name: row.try_get("name")?,
                slug: row.try_get("slug")?,
            };
            let entry = grouped.entry(object_id).or_insert_with(PostTerms::default);
            match taxonomy.as_str() {
                "category" => entry.categories.push(term),
                "post_tag" => entry.tags.push(term),
                "post_format" if entry.format.is_none() => {
                    entry.format = Some(term.slug);
                }
                _ => {}
            }
        }
        Ok(grouped)
    }

    /// Thumbnail, template, and footnotes meta. The first row for each key wins.
    pub async fn meta_for_posts(&self, ids: &[i64]) -> Result<BTreeMap<i64, PostMeta>, Error> {
        let mut grouped = BTreeMap::new();
        if ids.is_empty() {
            return Ok(grouped);
        }
        let meta = self.table_name("postmeta");
        let marks = placeholders(ids.len());
        let sql = format!(
            "SELECT CAST(post_id AS SIGNED) AS post_id, meta_key, meta_value \
             FROM {meta} \
             WHERE post_id IN ({marks}) \
             AND meta_key IN ('_thumbnail_id', '_wp_page_template', 'footnotes') \
             ORDER BY meta_id ASC"
        );
        let binds: Vec<Bind> = ids.iter().copied().map(Bind::I64).collect();
        let rows = bind_all(&sql, &binds).fetch_all(&self.pool).await?;
        for row in rows {
            let post_id: i64 = row.try_get("post_id")?;
            let key: String = row.try_get("meta_key")?;
            let value: String = row.try_get("meta_value")?;
            let entry = grouped.entry(post_id).or_insert_with(PostMeta::default);
            match key.as_str() {
                "_thumbnail_id" if entry.thumbnail_id == 0 => {
                    entry.thumbnail_id = value.parse().unwrap_or(0);
                }
                "_wp_page_template" if entry.template.is_empty() => {
                    if value != "default" {
                        entry.template = value;
                    }
                }
                "footnotes" if entry.footnotes.is_empty() => entry.footnotes = value,
                _ => {}
            }
        }
        Ok(grouped)
    }

    /// `_wp_attached_file`, `_wp_attachment_metadata`, and alt text.
    /// The first row for each key wins.
    pub async fn attachment_files(
        &self,
        ids: &[i64],
    ) -> Result<BTreeMap<i64, AttachmentFile>, Error> {
        let mut grouped = BTreeMap::new();
        if ids.is_empty() {
            return Ok(grouped);
        }
        let meta = self.table_name("postmeta");
        let marks = placeholders(ids.len());
        let sql = format!(
            "SELECT CAST(post_id AS SIGNED) AS post_id, meta_key, meta_value \
             FROM {meta} \
             WHERE post_id IN ({marks}) \
             AND meta_key IN ('_wp_attached_file', '_wp_attachment_metadata', '_wp_attachment_image_alt') \
             ORDER BY meta_id ASC"
        );
        let binds: Vec<Bind> = ids.iter().copied().map(Bind::I64).collect();
        let rows = bind_all(&sql, &binds).fetch_all(&self.pool).await?;
        for row in rows {
            let post_id: i64 = row.try_get("post_id")?;
            let key: String = row.try_get("meta_key")?;
            let value: String = row.try_get("meta_value")?;
            let entry = grouped.entry(post_id).or_default();
            match key.as_str() {
                "_wp_attached_file" if entry.path.is_empty() => entry.path = value,
                "_wp_attachment_metadata" if entry.metadata.is_empty() => entry.metadata = value,
                "_wp_attachment_image_alt" if entry.alt.is_empty() => entry.alt = value,
                _ => {}
            }
        }
        Ok(grouped)
    }

    /// Revisions grouped by parent. `latest_id` is the highest revision id.
    pub async fn revision_info(&self, ids: &[i64]) -> Result<BTreeMap<i64, RevisionInfo>, Error> {
        let mut grouped = BTreeMap::new();
        if ids.is_empty() {
            return Ok(grouped);
        }
        let posts = self.table_name("posts");
        let marks = placeholders(ids.len());
        let sql = format!(
            "SELECT CAST(post_parent AS SIGNED) AS parent, CAST(COUNT(*) AS SIGNED) AS total, \
             CAST(MAX(ID) AS SIGNED) AS latest \
             FROM {posts} \
             WHERE post_type = 'revision' AND post_parent IN ({marks}) \
             GROUP BY post_parent"
        );
        let binds: Vec<Bind> = ids.iter().copied().map(Bind::I64).collect();
        let rows = bind_all(&sql, &binds).fetch_all(&self.pool).await?;
        for row in rows {
            let parent: i64 = row.try_get("parent")?;
            grouped.insert(
                parent,
                RevisionInfo {
                    count: row.try_get("total")?,
                    latest_id: row.try_get("latest")?,
                },
            );
        }
        Ok(grouped)
    }
}

const POST_COLUMNS: &str = "\
CAST(p.ID AS SIGNED) AS id, \
CAST(p.post_author AS SIGNED) AS author, \
IFNULL(DATE_FORMAT(p.post_date, '%Y-%m-%d %H:%i:%s'), '0000-00-00 00:00:00') AS date, \
IFNULL(DATE_FORMAT(p.post_date_gmt, '%Y-%m-%d %H:%i:%s'), '0000-00-00 00:00:00') AS date_gmt, \
p.post_content AS content, \
p.post_title AS title, \
p.post_excerpt AS excerpt, \
p.post_status AS status, \
p.comment_status AS comment_status, \
p.ping_status AS ping_status, \
p.post_password AS password, \
p.post_name AS slug, \
IFNULL(DATE_FORMAT(p.post_modified, '%Y-%m-%d %H:%i:%s'), '0000-00-00 00:00:00') AS modified, \
IFNULL(DATE_FORMAT(p.post_modified_gmt, '%Y-%m-%d %H:%i:%s'), '0000-00-00 00:00:00') AS modified_gmt, \
CAST(p.post_parent AS SIGNED) AS parent, \
CAST(p.menu_order AS SIGNED) AS menu_order, \
p.guid AS guid, \
p.post_type AS post_type, \
p.post_mime_type AS mime_type";

fn where_clause(db: &Db, query: &PostListQuery) -> (String, Vec<Bind>) {
    let relationships = db.table_name("term_relationships");
    let taxonomy = db.table_name("term_taxonomy");
    let mut sql = String::from("p.post_type = ?");
    let mut binds = vec![Bind::Text(query.post_type.clone())];
    let (status_sql, status_binds) = status_predicate(query);
    if !status_sql.is_empty() {
        sql.push_str(" AND ");
        sql.push_str(&status_sql);
        binds.extend(status_binds);
    }
    for term in &query.search_terms {
        let pattern = like_pattern(term);
        sql.push_str(
            " AND (p.post_title LIKE ? OR p.post_excerpt LIKE ? OR p.post_content LIKE ?)",
        );
        binds.push(Bind::Text(pattern.clone()));
        binds.push(Bind::Text(pattern.clone()));
        binds.push(Bind::Text(pattern));
    }
    if query.exclude_passwords {
        sql.push_str(" AND p.post_password = ''");
    }
    match &query.include {
        Some(ids) if ids.is_empty() => sql.push_str(" AND 1 = 0"),
        Some(ids) => push_in_i64(&mut sql, &mut binds, "p.ID", ids),
        None => {}
    }
    if !query.exclude.is_empty() {
        push_not_in_i64(&mut sql, &mut binds, "p.ID", &query.exclude);
    }
    if !query.slugs.is_empty() {
        push_in(&mut sql, &mut binds, "p.post_name", &query.slugs);
    }
    if !query.authors.is_empty() {
        push_in_i64(&mut sql, &mut binds, "p.post_author", &query.authors);
    }
    push_parent_filters(&mut sql, &mut binds, query);
    if let Some(menu_order) = query.menu_order {
        sql.push_str(" AND p.menu_order = ?");
        binds.push(Bind::I64(menu_order));
    }
    if let Some(mime_type) = &query.mime_type {
        sql.push_str(" AND p.post_mime_type = ?");
        binds.push(Bind::Text(mime_type.clone()));
    }
    if let Some(media_type) = &query.media_type {
        sql.push_str(" AND p.post_mime_type LIKE ?");
        binds.push(Bind::Text(format!("{media_type}/%")));
    }
    if !query.categories.is_empty() {
        push_term_filter(
            &mut sql,
            &mut binds,
            &relationships,
            &taxonomy,
            "category",
            &query.categories,
        );
    }
    if !query.tags.is_empty() {
        push_term_filter(
            &mut sql,
            &mut binds,
            &relationships,
            &taxonomy,
            "post_tag",
            &query.tags,
        );
    }
    if let Some(before) = &query.before {
        sql.push_str(" AND p.post_date < ?");
        binds.push(Bind::Text(before.clone()));
    }
    if let Some(after) = &query.after {
        sql.push_str(" AND p.post_date > ?");
        binds.push(Bind::Text(after.clone()));
    }
    (sql, binds)
}

/// Built-in statuses with `exclude_from_search`. `status=any` drops these
/// unless the client also names them (`WP_Query` when `post_status` contains `any`).
const EXCLUDED_FROM_SEARCH: &[&str] = &["auto-draft", "trash"];

fn status_predicate(query: &PostListQuery) -> (String, Vec<Bind>) {
    if query.any_status {
        let excluded: Vec<&str> = EXCLUDED_FROM_SEARCH
            .iter()
            .copied()
            .filter(|status| !query.statuses.iter().any(|name| name == status))
            .collect();
        if excluded.is_empty() {
            return (String::new(), Vec::new());
        }
        let marks = placeholders(excluded.len());
        let binds = excluded
            .iter()
            .map(|status| Bind::Text((*status).to_string()))
            .collect();
        return (format!("p.post_status NOT IN ({marks})"), binds);
    }
    if query.statuses.is_empty() {
        return ("1 = 0".to_string(), Vec::new());
    }
    let marks = placeholders(query.statuses.len());
    let binds = query.statuses.iter().cloned().map(Bind::Text).collect();
    (format!("p.post_status IN ({marks})"), binds)
}

fn push_term_filter(
    sql: &mut String,
    binds: &mut Vec<Bind>,
    relationships: &str,
    taxonomy: &str,
    name: &str,
    ids: &[i64],
) {
    let marks = placeholders(ids.len());
    sql.push_str(&format!(
        " AND p.ID IN (SELECT tr.object_id FROM {relationships} tr \
         INNER JOIN {taxonomy} tt ON tt.term_taxonomy_id = tr.term_taxonomy_id \
         WHERE tt.taxonomy = ? AND tt.term_id IN ({marks}))"
    ));
    binds.push(Bind::Text(name.to_string()));
    for id in ids {
        binds.push(Bind::I64(*id));
    }
}

fn order_clause(query: &PostListQuery) -> (String, Vec<Bind>) {
    let direction = if query.order_desc { "DESC" } else { "ASC" };
    let (expression, binds) = match query.orderby {
        PostOrder::Date => ("p.post_date".to_string(), Vec::new()),
        PostOrder::Id => ("p.ID".to_string(), Vec::new()),
        PostOrder::Title => ("p.post_title".to_string(), Vec::new()),
        PostOrder::Slug => ("p.post_name".to_string(), Vec::new()),
        PostOrder::Modified => ("p.post_modified".to_string(), Vec::new()),
        PostOrder::Author => ("p.post_author".to_string(), Vec::new()),
        PostOrder::Parent => ("p.post_parent".to_string(), Vec::new()),
        PostOrder::Include => field_order("p.ID", query.include.as_deref().unwrap_or(&[])),
        PostOrder::IncludeSlugs => field_order_text("p.post_name", &query.slugs),
        PostOrder::Relevance => relevance_order(&query.search_terms),
        PostOrder::MenuOrder => ("p.menu_order".to_string(), Vec::new()),
    };
    if expression.is_empty() {
        (format!("p.post_date {direction}"), Vec::new())
    } else {
        (format!("{expression} {direction}"), binds)
    }
}

fn field_order(column: &str, ids: &[i64]) -> (String, Vec<Bind>) {
    if ids.is_empty() {
        return (String::new(), Vec::new());
    }
    let marks = placeholders(ids.len());
    let binds = ids.iter().copied().map(Bind::I64).collect();
    (format!("FIELD({column}, {marks})"), binds)
}

fn field_order_text(column: &str, values: &[String]) -> (String, Vec<Bind>) {
    if values.is_empty() {
        return (String::new(), Vec::new());
    }
    let marks = placeholders(values.len());
    let binds = values.iter().cloned().map(Bind::Text).collect();
    (format!("FIELD({column}, {marks})"), binds)
}

fn relevance_order(terms: &[String]) -> (String, Vec<Bind>) {
    if terms.is_empty() {
        return (String::new(), Vec::new());
    }
    let mut parts = Vec::new();
    let mut binds = Vec::new();
    for term in terms {
        let pattern = like_pattern(term);
        parts.push("(CASE WHEN p.post_title LIKE ? THEN 2 ELSE 0 END + CASE WHEN p.post_content LIKE ? THEN 1 ELSE 0 END)");
        binds.push(Bind::Text(pattern.clone()));
        binds.push(Bind::Text(pattern));
    }
    (parts.join(" + "), binds)
}

fn push_in(sql: &mut String, binds: &mut Vec<Bind>, column: &str, values: &[String]) {
    let marks = placeholders(values.len());
    sql.push_str(&format!(" AND {column} IN ({marks})"));
    for value in values {
        binds.push(Bind::Text(value.clone()));
    }
}

/// `WP_Query` applies `post_parent__in` and `post_parent__not_in` with
/// if/elseif. A non-empty `parent` list wins and `parent_exclude` is ignored.
fn push_parent_filters(sql: &mut String, binds: &mut Vec<Bind>, query: &PostListQuery) {
    if !query.parents.is_empty() {
        push_in_i64(sql, binds, "p.post_parent", &query.parents);
    } else if !query.parent_exclude.is_empty() {
        push_not_in_i64(sql, binds, "p.post_parent", &query.parent_exclude);
    }
}

fn push_in_i64(sql: &mut String, binds: &mut Vec<Bind>, column: &str, values: &[i64]) {
    let marks = placeholders(values.len());
    sql.push_str(&format!(" AND {column} IN ({marks})"));
    for value in values {
        binds.push(Bind::I64(*value));
    }
}

fn push_not_in_i64(sql: &mut String, binds: &mut Vec<Bind>, column: &str, values: &[i64]) {
    let marks = placeholders(values.len());
    sql.push_str(&format!(" AND {column} NOT IN ({marks})"));
    for value in values {
        binds.push(Bind::I64(*value));
    }
}

fn placeholders(count: usize) -> String {
    std::iter::repeat_n("?", count)
        .collect::<Vec<_>>()
        .join(",")
}

fn like_pattern(term: &str) -> String {
    let mut pattern = String::from("%");
    for ch in term.chars() {
        if ch == '\\' || ch == '%' || ch == '_' {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    pattern.push('%');
    pattern
}

fn bind_all<'a>(sql: &'a str, binds: &'a [Bind]) -> Query<'a, sqlx::MySql, MySqlArguments> {
    let mut query = sqlx::query(sql);
    for bind in binds {
        query = match bind {
            Bind::I64(value) => query.bind(*value),
            Bind::Text(value) => query.bind(value),
        };
    }
    query
}

fn read_post(row: &MySqlRow) -> Result<PostRow, Error> {
    Ok(PostRow {
        id: row.try_get("id")?,
        author: row.try_get("author")?,
        date: optional_string(row, "date")?,
        date_gmt: optional_string(row, "date_gmt")?,
        content: row.try_get("content")?,
        title: row.try_get("title")?,
        excerpt: row.try_get("excerpt")?,
        status: row.try_get("status")?,
        comment_status: row.try_get("comment_status")?,
        ping_status: row.try_get("ping_status")?,
        password: row.try_get("password")?,
        slug: row.try_get("slug")?,
        modified: optional_string(row, "modified")?,
        modified_gmt: optional_string(row, "modified_gmt")?,
        parent: row.try_get("parent")?,
        menu_order: row.try_get("menu_order")?,
        guid: row.try_get("guid")?,
        post_type: row.try_get("post_type")?,
        mime_type: row.try_get("mime_type")?,
    })
}

fn optional_string(row: &MySqlRow, column: &str) -> Result<String, Error> {
    let value: Option<String> = row.try_get(column)?;
    Ok(value.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn statuses(names: &[&str], any_status: bool) -> PostListQuery {
        PostListQuery {
            post_type: "post".to_string(),
            statuses: names.iter().map(|name| (*name).to_string()).collect(),
            any_status,
            search_terms: Vec::new(),
            include: None,
            exclude: Vec::new(),
            slugs: Vec::new(),
            exclude_passwords: false,
            authors: Vec::new(),
            categories: Vec::new(),
            tags: Vec::new(),
            parents: Vec::new(),
            parent_exclude: Vec::new(),
            menu_order: None,
            mime_type: None,
            media_type: None,
            before: None,
            after: None,
            order_desc: true,
            orderby: PostOrder::Date,
            offset: 0,
            limit: 10,
        }
    }

    fn texts(binds: &[Bind]) -> Vec<&str> {
        binds
            .iter()
            .map(|bind| match bind {
                Bind::Text(value) => value.as_str(),
                Bind::I64(_) => "",
            })
            .collect()
    }

    #[test]
    fn any_status_drops_trash_and_auto_draft() {
        let (sql, binds) = status_predicate(&statuses(&["any"], true));
        assert_eq!(sql, "p.post_status NOT IN (?,?)");
        assert_eq!(texts(&binds), ["auto-draft", "trash"]);
    }

    #[test]
    fn naming_trash_with_any_keeps_trash() {
        let (sql, binds) = status_predicate(&statuses(&["any", "trash"], true));
        assert_eq!(sql, "p.post_status NOT IN (?)");
        assert_eq!(texts(&binds), ["auto-draft"]);
    }

    #[test]
    fn publish_status_is_an_inclusion() {
        let (sql, binds) = status_predicate(&statuses(&["publish"], false));
        assert_eq!(sql, "p.post_status IN (?)");
        assert_eq!(texts(&binds), ["publish"]);
    }

    #[test]
    fn parent_list_suppresses_parent_exclude() {
        let mut query = statuses(&["publish"], false);
        query.parents = vec![0];
        query.parent_exclude = vec![26];
        let mut sql = String::new();
        let mut binds = Vec::new();
        push_parent_filters(&mut sql, &mut binds, &query);
        assert_eq!(sql, " AND p.post_parent IN (?)");
        assert!(matches!(binds.as_slice(), [Bind::I64(0)]));

        query.parents.clear();
        sql.clear();
        binds.clear();
        push_parent_filters(&mut sql, &mut binds, &query);
        assert_eq!(sql, " AND p.post_parent NOT IN (?)");
        assert!(matches!(binds.as_slice(), [Bind::I64(26)]));
    }

    #[test]
    fn menu_order_sorts_by_that_column() {
        let mut query = statuses(&["publish"], false);
        query.orderby = PostOrder::MenuOrder;
        query.order_desc = false;
        let (sql, binds) = order_clause(&query);
        assert_eq!(sql, "p.menu_order ASC");
        assert!(binds.is_empty());
    }
}
