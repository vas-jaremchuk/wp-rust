//! Read queries for `wp_comments`.
//!
//! Table names come from the validated prefix. Caller values are bound
//! parameters. `LIMIT` and `OFFSET` are decimal integers checked here.

use crate::Db;
use crate::error::Error;
use sqlx::Row;
use sqlx::mysql::{MySqlArguments, MySqlRow};
use sqlx::query::Query;
use std::collections::{BTreeMap, BTreeSet};

/// One `wp_comments` row the REST comment resource reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentRow {
    pub id: i64,
    pub post_id: i64,
    pub author_name: String,
    pub author_email: String,
    pub author_url: String,
    pub author_ip: String,
    pub date: String,
    pub date_gmt: String,
    pub content: String,
    pub approved: String,
    pub agent: String,
    pub kind: String,
    pub parent: i64,
    pub user_id: i64,
}

/// How a comment collection is ordered. The variant is a fixed column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentOrder {
    Date,
    DateGmt,
    Id,
    Include,
    Post,
    Parent,
    Type,
}

/// Filters for `GET /wp/v2/comments`.
#[derive(Debug, Clone)]
pub struct CommentListQuery {
    /// `comment_approved` values. Empty means every status (`status=any`).
    pub approved: Vec<String>,
    /// `None` does not filter. `Some("comment")` also matches an empty type.
    pub kind: Option<String>,
    pub posts: Vec<i64>,
    pub parents: Vec<i64>,
    pub parent_exclude: Vec<i64>,
    pub authors: Vec<i64>,
    pub author_exclude: Vec<i64>,
    pub author_email: Option<String>,
    pub include: Option<Vec<i64>>,
    pub exclude: Vec<i64>,
    pub search: String,
    pub before: Option<String>,
    pub after: Option<String>,
    pub order_desc: bool,
    pub orderby: CommentOrder,
    pub offset: i64,
    pub limit: i64,
}

/// One page of comments plus the unpaged total.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentList {
    pub total: i64,
    pub comments: Vec<CommentRow>,
}

/// Post fields a comment permalink needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentTarget {
    pub id: i64,
    pub author: i64,
    pub slug: String,
    pub post_type: String,
    pub status: String,
    pub date: String,
    pub parent: i64,
}

enum Bind {
    I64(i64),
    Text(String),
}

impl Db {
    pub async fn list_comments(&self, query: &CommentListQuery) -> Result<CommentList, Error> {
        let comments = self.table_name("comments");
        let (filter_sql, filter_binds) = where_clause(query);
        let count_sql =
            format!("SELECT CAST(COUNT(*) AS SIGNED) FROM {comments} c WHERE {filter_sql}");
        let total: i64 = bind_all(&count_sql, &filter_binds)
            .fetch_one(&self.pool)
            .await?
            .try_get(0)?;

        let (order_sql, order_binds) = order_clause(query);
        let limit = query.limit.max(0);
        let offset = query.offset.max(0);
        let list_sql = format!(
            "SELECT {COMMENT_COLUMNS} FROM {comments} c WHERE {filter_sql} ORDER BY {order_sql} LIMIT {limit} OFFSET {offset}"
        );
        let mut binds = filter_binds;
        binds.extend(order_binds);
        let rows = bind_all(&list_sql, &binds).fetch_all(&self.pool).await?;
        let mut comments = Vec::with_capacity(rows.len());
        for row in rows {
            comments.push(read_comment(&row)?);
        }
        Ok(CommentList { total, comments })
    }

    pub async fn comment_by_id(&self, id: i64) -> Result<Option<CommentRow>, Error> {
        if id <= 0 {
            return Ok(None);
        }
        let comments = self.table_name("comments");
        let sql =
            format!("SELECT {COMMENT_COLUMNS} FROM {comments} c WHERE c.comment_ID = ? LIMIT 1");
        let row = bind_all(&sql, &[Bind::I64(id)])
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(read_comment).transpose()
    }

    /// Parents in `parents` that have a direct child `WP_Comment::get_children` would count.
    ///
    /// The default is status `all` (hold or approved, not spam or trash) and every comment type.
    pub async fn child_parents(&self, parents: &[i64]) -> Result<BTreeSet<i64>, Error> {
        let mut found = BTreeSet::new();
        if parents.is_empty() {
            return Ok(found);
        }
        let comments = self.table_name("comments");
        let marks = placeholders(parents.len());
        let sql = format!(
            "SELECT DISTINCT CAST(comment_parent AS SIGNED) AS parent FROM {comments} \
             WHERE comment_parent IN ({marks}) \
             AND (comment_approved = '0' OR comment_approved = '1')"
        );
        let binds: Vec<Bind> = parents.iter().copied().map(Bind::I64).collect();
        let rows = bind_all(&sql, &binds).fetch_all(&self.pool).await?;
        for row in rows {
            found.insert(row.try_get("parent")?);
        }
        Ok(found)
    }

    /// Posts referenced by comments, for permalinks and the `up` link.
    pub async fn comment_targets(
        &self,
        ids: &[i64],
    ) -> Result<BTreeMap<i64, CommentTarget>, Error> {
        let mut targets = BTreeMap::new();
        if ids.is_empty() {
            return Ok(targets);
        }
        let posts = self.table_name("posts");
        let marks = placeholders(ids.len());
        let sql = format!(
            "SELECT CAST(ID AS SIGNED) AS id, CAST(post_author AS SIGNED) AS author, \
             post_name AS slug, post_type, post_status AS status, \
             DATE_FORMAT(post_date, '%Y-%m-%d %H:%i:%s') AS date, \
             CAST(post_parent AS SIGNED) AS parent \
             FROM {posts} WHERE ID IN ({marks})"
        );
        let binds: Vec<Bind> = ids.iter().copied().map(Bind::I64).collect();
        let rows = bind_all(&sql, &binds).fetch_all(&self.pool).await?;
        for row in rows {
            let id: i64 = row.try_get("id")?;
            let date: Option<String> = row.try_get("date")?;
            targets.insert(
                id,
                CommentTarget {
                    id,
                    author: row.try_get("author")?,
                    slug: row.try_get("slug")?,
                    post_type: row.try_get("post_type")?,
                    status: row.try_get("status")?,
                    date: date.unwrap_or_default(),
                    parent: row.try_get("parent")?,
                },
            );
        }
        Ok(targets)
    }
}

const COMMENT_COLUMNS: &str = "\
CAST(c.comment_ID AS SIGNED) AS id, \
CAST(c.comment_post_ID AS SIGNED) AS post_id, \
c.comment_author AS author_name, \
c.comment_author_email AS author_email, \
c.comment_author_url AS author_url, \
c.comment_author_IP AS author_ip, \
DATE_FORMAT(c.comment_date, '%Y-%m-%d %H:%i:%s') AS date, \
DATE_FORMAT(c.comment_date_gmt, '%Y-%m-%d %H:%i:%s') AS date_gmt, \
c.comment_content AS content, \
c.comment_approved AS approved, \
c.comment_agent AS agent, \
c.comment_type AS kind, \
CAST(c.comment_parent AS SIGNED) AS parent, \
CAST(c.user_id AS SIGNED) AS user_id";

fn where_clause(query: &CommentListQuery) -> (String, Vec<Bind>) {
    let mut sql = String::from("1 = 1");
    let mut binds = Vec::new();
    if !query.approved.is_empty() {
        let marks = placeholders(query.approved.len());
        sql.push_str(&format!(" AND c.comment_approved IN ({marks})"));
        for value in &query.approved {
            binds.push(Bind::Text(value.clone()));
        }
    }
    if let Some(kind) = &query.kind {
        match kind.as_str() {
            "" | "all" => {}
            "comment" | "comments" => {
                sql.push_str(" AND (c.comment_type = 'comment' OR c.comment_type = '')");
            }
            "pings" => {
                sql.push_str(" AND (c.comment_type = 'pingback' OR c.comment_type = 'trackback')");
            }
            _ => {
                sql.push_str(" AND c.comment_type = ?");
                binds.push(Bind::Text(kind.clone()));
            }
        }
    }
    if !query.posts.is_empty() {
        push_in_i64(&mut sql, &mut binds, "c.comment_post_ID", &query.posts);
    }
    if !query.parents.is_empty() {
        push_in_i64(&mut sql, &mut binds, "c.comment_parent", &query.parents);
    }
    if !query.parent_exclude.is_empty() {
        push_not_in_i64(
            &mut sql,
            &mut binds,
            "c.comment_parent",
            &query.parent_exclude,
        );
    }
    if !query.authors.is_empty() {
        push_in_i64(&mut sql, &mut binds, "c.user_id", &query.authors);
    }
    if !query.author_exclude.is_empty() {
        push_not_in_i64(&mut sql, &mut binds, "c.user_id", &query.author_exclude);
    }
    if let Some(email) = &query.author_email {
        sql.push_str(" AND c.comment_author_email = ?");
        binds.push(Bind::Text(email.clone()));
    }
    match &query.include {
        Some(ids) if ids.is_empty() => sql.push_str(" AND 1 = 0"),
        Some(ids) => push_in_i64(&mut sql, &mut binds, "c.comment_ID", ids),
        None => {}
    }
    if !query.exclude.is_empty() {
        push_not_in_i64(&mut sql, &mut binds, "c.comment_ID", &query.exclude);
    }
    if !query.search.is_empty() {
        let pattern = like_pattern(&query.search);
        sql.push_str(
            " AND (c.comment_author LIKE ? OR c.comment_author_email LIKE ? OR c.comment_author_url LIKE ? OR c.comment_author_IP LIKE ? OR c.comment_content LIKE ?)",
        );
        for _ in 0..4 {
            binds.push(Bind::Text(pattern.clone()));
        }
        binds.push(Bind::Text(pattern));
    }
    if let Some(before) = &query.before {
        sql.push_str(" AND c.comment_date < ?");
        binds.push(Bind::Text(before.clone()));
    }
    if let Some(after) = &query.after {
        sql.push_str(" AND c.comment_date > ?");
        binds.push(Bind::Text(after.clone()));
    }
    (sql, binds)
}

fn order_clause(query: &CommentListQuery) -> (String, Vec<Bind>) {
    let direction = if query.order_desc { "DESC" } else { "ASC" };
    let (expression, binds) = match query.orderby {
        CommentOrder::Date => ("c.comment_date".to_string(), Vec::new()),
        CommentOrder::DateGmt => ("c.comment_date_gmt".to_string(), Vec::new()),
        CommentOrder::Id => ("c.comment_ID".to_string(), Vec::new()),
        CommentOrder::Post => ("c.comment_post_ID".to_string(), Vec::new()),
        CommentOrder::Parent => ("c.comment_parent".to_string(), Vec::new()),
        CommentOrder::Type => ("c.comment_type".to_string(), Vec::new()),
        CommentOrder::Include => {
            field_order("c.comment_ID", query.include.as_deref().unwrap_or(&[]))
        }
    };
    (format!("{expression} {direction}"), binds)
}

fn field_order(column: &str, ids: &[i64]) -> (String, Vec<Bind>) {
    if ids.is_empty() {
        return ("c.comment_date_gmt".to_string(), Vec::new());
    }
    let marks = placeholders(ids.len());
    let binds = ids.iter().copied().map(Bind::I64).collect();
    (format!("FIELD({column}, {marks})"), binds)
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

fn read_comment(row: &MySqlRow) -> Result<CommentRow, Error> {
    let date: Option<String> = row.try_get("date")?;
    let date_gmt: Option<String> = row.try_get("date_gmt")?;
    Ok(CommentRow {
        id: row.try_get("id")?,
        post_id: row.try_get("post_id")?,
        author_name: row.try_get("author_name")?,
        author_email: row.try_get("author_email")?,
        author_url: row.try_get("author_url")?,
        author_ip: row.try_get("author_ip")?,
        date: date.unwrap_or_default(),
        date_gmt: date_gmt.unwrap_or_default(),
        content: row.try_get("content")?,
        approved: row.try_get("approved")?,
        agent: row.try_get("agent")?,
        kind: row.try_get("kind")?,
        parent: row.try_get("parent")?,
        user_id: row.try_get("user_id")?,
    })
}

/// REST `status` to `comment_approved` values.
///
/// `any` is every status (empty list). `all` is hold and approved. `approve`
/// and `hold` are the public names for `'1'` and `'0'`.
#[must_use]
pub fn approved_values(status: &str) -> Vec<String> {
    match status {
        "any" => Vec::new(),
        "all" => vec!["0".to_string(), "1".to_string()],
        "approve" => vec!["1".to_string()],
        "hold" => vec!["0".to_string()],
        other => vec![other.to_string()],
    }
}

/// Public status name for a stored `comment_approved` value.
#[must_use]
pub fn comment_status_name(approved: &str) -> String {
    match approved {
        "hold" | "0" => "hold".to_string(),
        "approve" | "1" => "approved".to_string(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_names_follow_prepare_status_response() {
        assert_eq!(comment_status_name("1"), "approved");
        assert_eq!(comment_status_name("approve"), "approved");
        assert_eq!(comment_status_name("0"), "hold");
        assert_eq!(comment_status_name("hold"), "hold");
        assert_eq!(comment_status_name("spam"), "spam");
        assert_eq!(comment_status_name("trash"), "trash");
    }

    #[test]
    fn approved_values_map_the_rest_names() {
        assert_eq!(approved_values("approve"), ["1"]);
        assert_eq!(approved_values("hold"), ["0"]);
        assert_eq!(approved_values("all"), ["0", "1"]);
        assert!(approved_values("any").is_empty());
        assert_eq!(approved_values("spam"), ["spam"]);
    }

    fn listed() -> CommentListQuery {
        CommentListQuery {
            approved: vec!["1".to_string()],
            kind: Some("comment".to_string()),
            posts: Vec::new(),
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
        }
    }

    #[test]
    fn search_uses_every_wp_comment_query_column() {
        let mut query = listed();
        query.approved.clear();
        query.search = "guest".to_string();
        let (sql, binds) = where_clause(&query);
        assert!(sql.contains("c.comment_author LIKE ?"));
        assert!(sql.contains("c.comment_author_email LIKE ?"));
        assert!(sql.contains("c.comment_author_url LIKE ?"));
        assert!(sql.contains("c.comment_author_IP LIKE ?"));
        assert!(sql.contains("c.comment_content LIKE ?"));
        assert_eq!(binds.len(), 5);
    }

    #[test]
    fn comment_type_aliases_follow_wp_comment_query() {
        let mut comments = listed();
        comments.kind = Some("comments".to_string());
        let (sql, _) = where_clause(&comments);
        assert!(sql.contains("c.comment_type = 'comment' OR c.comment_type = ''"));

        let mut pings = listed();
        pings.kind = Some("pings".to_string());
        let (sql, _) = where_clause(&pings);
        assert!(sql.contains("c.comment_type = 'pingback' OR c.comment_type = 'trackback'"));

        let mut all = listed();
        all.kind = Some("all".to_string());
        let (sql, _) = where_clause(&all);
        assert!(!sql.contains("comment_type"));

        let mut empty = listed();
        empty.kind = Some(String::new());
        let (sql, _) = where_clause(&empty);
        assert!(!sql.contains("comment_type"));
    }
}
