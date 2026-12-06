//! Read queries for `wp_terms` and `wp_term_taxonomy`.
//!
//! `count` is the stored `wp_term_taxonomy.count` column. Table names come from
//! the validated prefix. Caller values are bound parameters. `LIMIT` and
//! `OFFSET` are decimal integers checked before they are interpolated.

use crate::Db;
use crate::error::Error;
use sqlx::Row;
use sqlx::mysql::{MySqlArguments, MySqlRow};
use sqlx::query::Query;
use std::collections::{BTreeMap, BTreeSet};

/// How a term collection is ordered. The variant selects a fixed column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermOrder {
    Id,
    Include,
    Name,
    Slug,
    IncludeSlugs,
    TermGroup,
    Description,
    Count,
}

/// Filters for `GET /wp/v2/categories` and `GET /wp/v2/tags`.
///
/// `taxonomy` is `category` or `post_tag`, chosen by the route, not by the
/// client. An empty `include` does not filter. A non-empty `include` ignores
/// `exclude`, as `WP_Term_Query` does.
#[derive(Debug, Clone)]
pub struct TermListQuery {
    pub taxonomy: String,
    pub search: String,
    pub include: Vec<i64>,
    pub exclude: Vec<i64>,
    pub slugs: Vec<String>,
    pub hide_empty: bool,
    pub parent: Option<i64>,
    /// Term must be assigned to this post. `None` does not filter.
    pub post: Option<i64>,
    pub order_desc: bool,
    pub orderby: TermOrder,
    pub offset: i64,
    pub limit: i64,
    /// Categories paginate after the query. Tags paginate in SQL.
    pub hierarchical: bool,
}

/// One page of terms plus the unpaged total (`wp_count_terms`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermList {
    pub total: i64,
    pub terms: Vec<TermRow>,
}

/// One term row the REST resource returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermRow {
    pub id: i64,
    pub name: String,
    pub slug: String,
    pub description: String,
    pub taxonomy: String,
    pub parent: i64,
    pub count: i64,
}

/// `term_id → (parent, slug)` for walking category permalinks.
pub type TermParents = BTreeMap<i64, (i64, String)>;

enum Bind {
    I64(i64),
    Text(String),
}

impl Db {
    /// Terms of one taxonomy. `count` is `wp_term_taxonomy.count`.
    ///
    /// A hierarchical taxonomy with `hide_empty` keeps a zero-count term when
    /// a descendant's stored count is positive, then applies `offset` and
    /// `limit` in memory. The total still counts only rows with `count > 0`,
    /// which is what `wp_count_terms` does (`fields=count` turns hierarchy off).
    pub async fn list_terms(&self, query: &TermListQuery) -> Result<TermList, Error> {
        let total = self.count_terms(query).await?;
        let limit_in_sql = !query.hierarchical;
        let mut terms = self.fetch_terms(query, limit_in_sql).await?;
        // Hierarchical lists drop empty terms in memory, including a zero-count
        // parent only when no descendant has a positive stored count.
        if query.hierarchical && query.hide_empty && query.post.is_none() {
            let children = children_of(&self.term_counts(&query.taxonomy).await?);
            terms.retain(|term| keep_when_hide_empty(term.id, term.count, &children));
        }
        if query.hierarchical {
            terms = slice_terms(terms, query.offset, query.limit);
        }
        Ok(TermList { total, terms })
    }

    /// The term with this id in this taxonomy, or [`None`] when it is missing
    /// or belongs to a different taxonomy.
    pub async fn term_by_id(&self, taxonomy: &str, id: i64) -> Result<Option<TermRow>, Error> {
        if id <= 0 || taxonomy.is_empty() {
            return Ok(None);
        }
        let sql = format!(
            "SELECT {TERM_COLUMNS} FROM {} t \
             INNER JOIN {} tt ON t.term_id = tt.term_id \
             WHERE t.term_id = ? AND tt.taxonomy = ? LIMIT 1",
            self.table_name("terms"),
            self.table_name("term_taxonomy"),
        );
        let row = bind_all(&sql, &[Bind::I64(id), Bind::Text(taxonomy.to_string())])
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(read_term).transpose()
    }

    /// Parent id and slug for every term in the taxonomy.
    pub async fn term_parents(&self, taxonomy: &str) -> Result<TermParents, Error> {
        let mut parents = BTreeMap::new();
        if taxonomy.is_empty() {
            return Ok(parents);
        }
        let sql = format!(
            "SELECT CAST(t.term_id AS SIGNED) AS id, \
             CAST(tt.parent AS SIGNED) AS parent, t.slug AS slug \
             FROM {} t \
             INNER JOIN {} tt ON t.term_id = tt.term_id \
             WHERE tt.taxonomy = ?",
            self.table_name("terms"),
            self.table_name("term_taxonomy"),
        );
        let rows = bind_all(&sql, &[Bind::Text(taxonomy.to_string())])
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

    async fn count_terms(&self, query: &TermListQuery) -> Result<i64, Error> {
        let (where_sql, binds) = where_clause(query, true);
        let terms = self.table_name("terms");
        let taxonomy = self.table_name("term_taxonomy");
        let join = relationship_join(self, query);
        let sql = format!(
            "SELECT CAST(COUNT(*) AS SIGNED) FROM {terms} t \
             INNER JOIN {taxonomy} tt ON t.term_id = tt.term_id \
             {join} WHERE {where_sql}"
        );
        let total: i64 = bind_all(&sql, &binds)
            .fetch_one(&self.pool)
            .await?
            .try_get(0)?;
        Ok(total)
    }

    async fn fetch_terms(
        &self,
        query: &TermListQuery,
        limit_in_sql: bool,
    ) -> Result<Vec<TermRow>, Error> {
        let (where_sql, mut binds) = where_clause(query, false);
        let (order_sql, order_binds) = order_clause(query);
        binds.extend(order_binds);
        let terms_table = self.table_name("terms");
        let taxonomy = self.table_name("term_taxonomy");
        let join = relationship_join(self, query);
        let mut sql = format!(
            "SELECT {TERM_COLUMNS} FROM {terms_table} t \
             INNER JOIN {taxonomy} tt ON t.term_id = tt.term_id \
             {join} WHERE {where_sql} ORDER BY {order_sql}"
        );
        if limit_in_sql {
            let limit = query.limit.max(0);
            let offset = query.offset.max(0);
            sql.push_str(&format!(" LIMIT {limit} OFFSET {offset}"));
        }
        let rows = bind_all(&sql, &binds).fetch_all(&self.pool).await?;
        let mut terms = Vec::with_capacity(rows.len());
        for row in rows {
            terms.push(read_term(&row)?);
        }
        Ok(terms)
    }

    async fn term_counts(&self, taxonomy: &str) -> Result<Vec<(i64, i64, i64)>, Error> {
        let sql = format!(
            "SELECT CAST(t.term_id AS SIGNED) AS id, \
             CAST(tt.parent AS SIGNED) AS parent, \
             CAST(tt.count AS SIGNED) AS term_count \
             FROM {} t \
             INNER JOIN {} tt ON t.term_id = tt.term_id \
             WHERE tt.taxonomy = ?",
            self.table_name("terms"),
            self.table_name("term_taxonomy"),
        );
        let rows = bind_all(&sql, &[Bind::Text(taxonomy.to_string())])
            .fetch_all(&self.pool)
            .await?;
        let mut nodes = Vec::with_capacity(rows.len());
        for row in rows {
            nodes.push((
                row.try_get("id")?,
                row.try_get("parent")?,
                row.try_get("term_count")?,
            ));
        }
        Ok(nodes)
    }
}

const TERM_COLUMNS: &str = "\
CAST(t.term_id AS SIGNED) AS id, t.name AS name, t.slug AS slug, \
tt.description AS description, tt.taxonomy AS taxonomy, \
CAST(tt.parent AS SIGNED) AS parent, CAST(tt.count AS SIGNED) AS term_count";

fn relationship_join(db: &Db, query: &TermListQuery) -> String {
    if query.post.is_some() {
        format!(
            "INNER JOIN {} tr ON tr.term_taxonomy_id = tt.term_taxonomy_id",
            db.table_name("term_relationships")
        )
    } else {
        String::new()
    }
}

/// `fields=count` forces the count query to use `tt.count > 0`. The list query
/// of a hierarchical taxonomy does not, so an empty parent of a counted child
/// stays in the list and out of the total.
fn sql_hide_empty(query: &TermListQuery, for_count: bool) -> bool {
    if query.post.is_some() || !query.hide_empty {
        return false;
    }
    for_count || !query.hierarchical
}

fn where_clause(query: &TermListQuery, for_count: bool) -> (String, Vec<Bind>) {
    let mut sql = String::from("tt.taxonomy = ?");
    let mut binds = vec![Bind::Text(query.taxonomy.clone())];
    let include = normalize_ids(&query.include);
    if !include.is_empty() {
        push_in(&mut sql, &mut binds, "t.term_id", &include);
    } else {
        let exclude = normalize_ids(&query.exclude);
        if !exclude.is_empty() {
            push_not_in(&mut sql, &mut binds, "t.term_id", &exclude);
        }
    }
    if !query.slugs.is_empty() {
        push_in_text(&mut sql, &mut binds, "t.slug", &query.slugs);
    }
    if let Some(parent) = query.parent {
        sql.push_str(" AND tt.parent = ?");
        binds.push(Bind::I64(parent));
    }
    if let Some(post) = query.post {
        sql.push_str(" AND tr.object_id = ?");
        binds.push(Bind::I64(post));
    }
    if sql_hide_empty(query, for_count) {
        sql.push_str(" AND tt.count > 0");
    }
    if !query.search.is_empty() {
        let pattern = like_pattern(&query.search);
        sql.push_str(" AND (t.name LIKE ? OR t.slug LIKE ?)");
        binds.push(Bind::Text(pattern.clone()));
        binds.push(Bind::Text(pattern));
    }
    (sql, binds)
}

fn order_clause(query: &TermListQuery) -> (String, Vec<Bind>) {
    let direction = if query.order_desc { "DESC" } else { "ASC" };
    let include = normalize_ids(&query.include);
    let (expression, binds) = match query.orderby {
        TermOrder::Id => ("t.term_id".to_string(), Vec::new()),
        TermOrder::Name => ("t.name".to_string(), Vec::new()),
        TermOrder::Slug => ("t.slug".to_string(), Vec::new()),
        TermOrder::TermGroup => ("t.term_group".to_string(), Vec::new()),
        TermOrder::Description => ("tt.description".to_string(), Vec::new()),
        TermOrder::Count => ("tt.count".to_string(), Vec::new()),
        TermOrder::Include if !include.is_empty() => field_order("t.term_id", &include),
        TermOrder::IncludeSlugs if !query.slugs.is_empty() => {
            field_order_text("t.slug", &query.slugs)
        }
        // `orderby=include` with no include falls through to the name column.
        TermOrder::Include | TermOrder::IncludeSlugs => ("t.name".to_string(), Vec::new()),
    };
    (format!("{expression} {direction}"), binds)
}

fn field_order(column: &str, ids: &[i64]) -> (String, Vec<Bind>) {
    let marks = placeholders(ids.len());
    let binds = ids.iter().copied().map(Bind::I64).collect();
    (format!("FIELD({column}, {marks})"), binds)
}

fn field_order_text(column: &str, values: &[String]) -> (String, Vec<Bind>) {
    let marks = placeholders(values.len());
    let binds = values.iter().cloned().map(Bind::Text).collect();
    (format!("FIELD({column}, {marks})"), binds)
}

/// `wp_parse_id_list`: absolute value, drop nothing, keep the first copy.
fn normalize_ids(ids: &[i64]) -> Vec<i64> {
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let id = id.saturating_abs();
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

fn push_in(sql: &mut String, binds: &mut Vec<Bind>, column: &str, values: &[i64]) {
    let marks = placeholders(values.len());
    sql.push_str(&format!(" AND {column} IN ({marks})"));
    for value in values {
        binds.push(Bind::I64(*value));
    }
}

fn push_not_in(sql: &mut String, binds: &mut Vec<Bind>, column: &str, values: &[i64]) {
    let marks = placeholders(values.len());
    sql.push_str(&format!(" AND {column} NOT IN ({marks})"));
    for value in values {
        binds.push(Bind::I64(*value));
    }
}

fn push_in_text(sql: &mut String, binds: &mut Vec<Bind>, column: &str, values: &[String]) {
    let marks = placeholders(values.len());
    sql.push_str(&format!(" AND {column} IN ({marks})"));
    for value in values {
        binds.push(Bind::Text(value.clone()));
    }
}

fn placeholders(count: usize) -> String {
    std::iter::repeat_n("?", count)
        .collect::<Vec<_>>()
        .join(", ")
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

fn slice_terms(terms: Vec<TermRow>, offset: i64, limit: i64) -> Vec<TermRow> {
    let offset = usize::try_from(offset.max(0)).unwrap_or(usize::MAX);
    let limit = usize::try_from(limit.max(0)).unwrap_or(usize::MAX);
    if offset >= terms.len() {
        return Vec::new();
    }
    let end = offset.saturating_add(limit).min(terms.len());
    terms[offset..end].to_vec()
}

fn children_of(nodes: &[(i64, i64, i64)]) -> BTreeMap<i64, Vec<(i64, i64)>> {
    let mut children: BTreeMap<i64, Vec<(i64, i64)>> = BTreeMap::new();
    for (id, parent, count) in nodes {
        children.entry(*parent).or_default().push((*id, *count));
    }
    children
}

/// A zero-count term stays when any descendant's stored count is positive.
fn keep_when_hide_empty(id: i64, count: i64, children: &BTreeMap<i64, Vec<(i64, i64)>>) -> bool {
    count > 0 || descendant_counted(id, children, &mut BTreeSet::new())
}

fn descendant_counted(
    id: i64,
    children: &BTreeMap<i64, Vec<(i64, i64)>>,
    seen: &mut BTreeSet<i64>,
) -> bool {
    if !seen.insert(id) {
        return false;
    }
    let Some(kids) = children.get(&id) else {
        return false;
    };
    kids.iter()
        .any(|(child, count)| *count > 0 || descendant_counted(*child, children, seen))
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

fn read_term(row: &MySqlRow) -> Result<TermRow, Error> {
    Ok(TermRow {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        slug: row.try_get("slug")?,
        description: row.try_get("description")?,
        taxonomy: row.try_get("taxonomy")?,
        parent: row.try_get("parent")?,
        count: row.try_get("term_count")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hide_empty_keeps_an_empty_parent_of_a_counted_child() {
        let nodes = [(1, 0, 0), (2, 1, 0), (3, 2, 4), (4, 0, 0)];
        let children = children_of(&nodes);
        assert!(keep_when_hide_empty(1, 0, &children));
        assert!(keep_when_hide_empty(2, 0, &children));
        assert!(keep_when_hide_empty(3, 4, &children));
        assert!(!keep_when_hide_empty(4, 0, &children));
    }

    #[test]
    fn include_ids_are_absolute_and_unique_in_first_seen_order() {
        assert_eq!(normalize_ids(&[4, -1, 4, 0, 1]), vec![4, 1, 0]);
    }

    #[test]
    fn like_escapes_wildcards() {
        assert_eq!(like_pattern("100%_a"), "%100\\%\\_a%");
    }
}
