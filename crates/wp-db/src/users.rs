//! User rows for application passwords and the public REST user view.
//!
//! The view row keeps a Gravatar hash instead of the email address. Login,
//! password, and roles are not selected into it.

use crate::Db;
use crate::error::Error;
use sqlx::Row;
use sqlx::mysql::{MySqlArguments, MySqlRow};
use sqlx::query::Query;
use wp_core::php::{PhpValue, maybe_unserialize};

/// Login row used to check a password and issue an application password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswordUser {
    pub id: i64,
    pub login: String,
    pub password_hash: String,
    pub nicename: String,
    pub display_name: String,
    /// Raw `{prefix}capabilities` meta. Empty when the row is missing.
    pub capabilities: String,
    /// Raw `_application_passwords` meta. Empty when the row is missing.
    pub application_passwords: String,
}

/// Login identity plus the raw capability and application-password meta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbUser {
    pub id: i64,
    pub login: String,
    /// Raw `{prefix}capabilities` meta. Empty when the row is missing.
    pub capabilities: String,
    /// Raw `_application_passwords` meta. Empty when the row is missing.
    pub application_passwords: String,
}

/// Fields `context=edit` adds on top of the public user view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserProfile {
    pub login: String,
    pub email: String,
    pub registered: String,
    pub first_name: String,
    pub last_name: String,
    pub nickname: String,
    /// Raw `locale` meta. Empty means the site locale.
    pub locale: String,
    /// Raw `{prefix}capabilities` meta.
    pub capabilities: String,
}

impl Db {
    /// Looks up `user_login`. Email is a separate call: WordPress only tries it
    /// when [`wp_core::user::is_email`] is true.
    pub async fn user_by_login(&self, login: &str) -> Result<Option<DbUser>, Error> {
        if login.is_empty() {
            return Ok(None);
        }
        self.user_where("user_login", login).await
    }

    /// Looks up `user_email`.
    pub async fn user_by_email(&self, email: &str) -> Result<Option<DbUser>, Error> {
        if email.is_empty() {
            return Ok(None);
        }
        self.user_where("user_email", email).await
    }

    /// `user_login`, including the password hash and the public name fields.
    pub async fn password_user_by_login(&self, login: &str) -> Result<Option<PasswordUser>, Error> {
        if login.is_empty() {
            return Ok(None);
        }
        self.password_user_where("user_login", login).await
    }

    /// `user_email`, including the password hash and the public name fields.
    pub async fn password_user_by_email(&self, email: &str) -> Result<Option<PasswordUser>, Error> {
        if email.is_empty() {
            return Ok(None);
        }
        self.password_user_where("user_email", email).await
    }

    /// First `meta_value` for `meta_key`, or [`None`] when the row is missing.
    pub async fn user_meta(&self, user_id: i64, key: &str) -> Result<Option<String>, Error> {
        if user_id <= 0 || key.is_empty() {
            return Ok(None);
        }
        let usermeta = self.table_name("usermeta");
        let sql = format!(
            "SELECT meta_value FROM {usermeta} WHERE user_id = ? AND meta_key = ? ORDER BY umeta_id ASC LIMIT 1"
        );
        let value: Option<String> = sqlx::query_scalar(&sql)
            .bind(user_id)
            .bind(key)
            .fetch_optional(&self.pool)
            .await?;
        Ok(value)
    }

    /// Writes `meta_value`. Updates every existing row for the key, or inserts one.
    pub async fn set_user_meta(&self, user_id: i64, key: &str, value: &str) -> Result<(), Error> {
        let usermeta = self.table_name("usermeta");
        let update =
            format!("UPDATE {usermeta} SET meta_value = ? WHERE user_id = ? AND meta_key = ?");
        let result = sqlx::query(&update)
            .bind(value)
            .bind(user_id)
            .bind(key)
            .execute(&self.pool)
            .await?;
        if result.rows_affected() > 0 {
            return Ok(());
        }
        let insert =
            format!("INSERT INTO {usermeta} (user_id, meta_key, meta_value) VALUES (?, ?, ?)");
        sqlx::query(&insert)
            .bind(user_id)
            .bind(key)
            .bind(value)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Login, email, registration, and the name meta used by `context=edit`.
    pub async fn user_profile(&self, id: i64) -> Result<Option<UserProfile>, Error> {
        if id <= 0 {
            return Ok(None);
        }
        let users = self.table_name("users");
        let sql = format!(
            "SELECT user_login AS login, user_email AS email, \
             CAST(user_registered AS CHAR) AS registered \
             FROM {users} WHERE ID = ? LIMIT 1"
        );
        let Some(row) = sqlx::query(&sql)
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
        else {
            return Ok(None);
        };
        let capabilities_key = format!("{}capabilities", self.prefix());
        let meta = self
            .profile_meta(
                id,
                &[
                    "first_name",
                    "last_name",
                    "nickname",
                    "locale",
                    capabilities_key.as_str(),
                ],
            )
            .await?;
        Ok(Some(UserProfile {
            login: row.try_get("login")?,
            email: row.try_get("email")?,
            registered: row.try_get("registered")?,
            first_name: meta_text(meta.get("first_name").map(String::as_str).unwrap_or("")),
            last_name: meta_text(meta.get("last_name").map(String::as_str).unwrap_or("")),
            nickname: meta_text(meta.get("nickname").map(String::as_str).unwrap_or("")),
            locale: meta_text(meta.get("locale").map(String::as_str).unwrap_or("")),
            capabilities: meta.get(&capabilities_key).cloned().unwrap_or_default(),
        }))
    }

    async fn profile_meta(
        &self,
        user_id: i64,
        keys: &[&str],
    ) -> Result<std::collections::BTreeMap<String, String>, Error> {
        if keys.is_empty() {
            return Ok(std::collections::BTreeMap::new());
        }
        let usermeta = self.table_name("usermeta");
        let marks = placeholders(keys.len());
        let sql = format!(
            "SELECT meta_key, meta_value FROM {usermeta} WHERE user_id = ? AND meta_key IN ({marks}) ORDER BY umeta_id ASC"
        );
        let mut query = sqlx::query(&sql).bind(user_id);
        for key in keys {
            query = query.bind(*key);
        }
        let rows = query.fetch_all(&self.pool).await?;
        let mut meta = std::collections::BTreeMap::new();
        for row in rows {
            let key: String = row.try_get("meta_key")?;
            let value: String = row.try_get("meta_value")?;
            meta.entry(key).or_insert(value);
        }
        Ok(meta)
    }

    async fn password_user_where(
        &self,
        column: &str,
        value: &str,
    ) -> Result<Option<PasswordUser>, Error> {
        let users = self.table_name("users");
        let sql = match column {
            "user_login" => format!(
                "SELECT CAST(ID AS SIGNED) AS id, user_login AS login, user_pass AS password_hash, \
                 user_nicename AS nicename, display_name \
                 FROM {users} WHERE user_login = ? LIMIT 1"
            ),
            "user_email" => format!(
                "SELECT CAST(ID AS SIGNED) AS id, user_login AS login, user_pass AS password_hash, \
                 user_nicename AS nicename, display_name \
                 FROM {users} WHERE user_email = ? LIMIT 1"
            ),
            _ => return Ok(None),
        };
        let Some(row) = sqlx::query(&sql)
            .bind(value)
            .fetch_optional(&self.pool)
            .await?
        else {
            return Ok(None);
        };
        let id: i64 = row.try_get("id")?;
        let meta = self.user_auth_meta(id).await?;
        Ok(Some(PasswordUser {
            id,
            login: row.try_get("login")?,
            password_hash: row.try_get("password_hash")?,
            nicename: row.try_get("nicename")?,
            display_name: row.try_get("display_name")?,
            capabilities: meta.0,
            application_passwords: meta.1,
        }))
    }

    async fn user_where(&self, column: &str, value: &str) -> Result<Option<DbUser>, Error> {
        let users = self.table_name("users");
        let sql = match column {
            "user_login" => {
                format!(
                    "SELECT CAST(ID AS SIGNED) AS id, user_login FROM {users} WHERE user_login = ? LIMIT 1"
                )
            }
            "user_email" => {
                format!(
                    "SELECT CAST(ID AS SIGNED) AS id, user_login FROM {users} WHERE user_email = ? LIMIT 1"
                )
            }
            _ => return Ok(None),
        };
        let Some(row) = sqlx::query(&sql)
            .bind(value)
            .fetch_optional(&self.pool)
            .await?
        else {
            return Ok(None);
        };
        let id: i64 = row.try_get("id")?;
        let login: String = row.try_get("user_login")?;
        let meta = self.user_auth_meta(id).await?;
        Ok(Some(DbUser {
            id,
            login,
            capabilities: meta.0,
            application_passwords: meta.1,
        }))
    }

    async fn user_auth_meta(&self, user_id: i64) -> Result<(String, String), Error> {
        let usermeta = self.table_name("usermeta");
        let capabilities_key = format!("{}capabilities", self.prefix());
        let sql = format!(
            "SELECT meta_key, meta_value FROM {usermeta} WHERE user_id = ? AND meta_key IN (?, ?)"
        );
        let rows = sqlx::query(&sql)
            .bind(user_id)
            .bind(&capabilities_key)
            .bind("_application_passwords")
            .fetch_all(&self.pool)
            .await?;
        let mut capabilities = String::new();
        let mut passwords = String::new();
        for row in rows {
            let key: String = row.try_get("meta_key")?;
            let value: String = row.try_get("meta_value")?;
            if key == capabilities_key {
                capabilities = value;
            } else if key == "_application_passwords" {
                passwords = value;
            }
        }
        Ok((capabilities, passwords))
    }
}

/// How a user collection is ordered. The variant selects a fixed column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserOrder {
    Id,
    Include,
    Name,
    Registered,
    Slug,
    IncludeSlugs,
    Email,
    Url,
}

/// Columns `WP_User_Query` may search. The caller decides which are allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserSearchColumn {
    Id,
    Login,
    Email,
    Url,
    Nicename,
    DisplayName,
}

/// Filters for `GET /wp/v2/users`.
///
/// `published_types` is `has_published_posts`: `None` does not filter, `Some`
/// requires a published row of one of those post types. An empty `Some` matches
/// nobody. `authors_only` is `who=authors` (`user_level` meta not `0`).
#[derive(Debug, Clone)]
pub struct UserListQuery {
    /// Search text after WordPress strips the surrounding `*` wildcards.
    /// Ignored when [`Self::search_columns`] is empty.
    pub search: String,
    pub search_columns: Vec<UserSearchColumn>,
    pub include: Vec<i64>,
    pub exclude: Vec<i64>,
    pub slugs: Vec<String>,
    pub published_types: Option<Vec<String>>,
    pub authors_only: bool,
    /// Role slugs matched against `{prefix}capabilities` (`role__in`).
    pub roles: Vec<String>,
    pub order_desc: bool,
    pub orderby: UserOrder,
    pub offset: i64,
    pub limit: i64,
}

/// One page of users plus the unpaged total.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserList {
    pub total: i64,
    pub users: Vec<PublicUser>,
}

/// Fields the public user view needs. `avatar_hash` is the Gravatar id, not the email.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicUser {
    pub id: i64,
    pub url: String,
    pub nicename: String,
    pub display_name: String,
    pub description: String,
    pub avatar_hash: String,
}

enum Bind {
    I64(i64),
    Text(String),
}

const USER_COLUMNS: &str = "\
CAST(u.ID AS SIGNED) AS id, \
u.user_url AS url, \
u.user_nicename AS nicename, \
u.display_name AS display_name, \
u.user_email AS email";

impl Db {
    /// Users for the REST collection. Description is the first `description` meta row.
    pub async fn list_users(&self, query: &UserListQuery) -> Result<UserList, Error> {
        let query = normalize_user_query(query);
        let users = self.table_name("users");
        let (filter_sql, filter_binds) = self.user_filter(&query);
        let count_sql =
            format!("SELECT CAST(COUNT(*) AS SIGNED) FROM {users} u WHERE {filter_sql}");
        let total: i64 = bind_all(&count_sql, &filter_binds)
            .fetch_one(&self.pool)
            .await?
            .try_get(0)?;

        let (order_sql, order_binds) = order_clause(&query);
        let mut binds = filter_binds;
        binds.extend(order_binds);
        let limit = query.limit.max(0);
        let offset = query.offset.max(0);
        let description = description_sql(&self.table_name("usermeta"));
        let list_sql = format!(
            "SELECT {USER_COLUMNS}, {description} AS description \
             FROM {users} u WHERE {filter_sql} ORDER BY {order_sql} \
             LIMIT {limit} OFFSET {offset}"
        );
        let rows = bind_all(&list_sql, &binds).fetch_all(&self.pool).await?;
        let mut users = Vec::with_capacity(rows.len());
        for row in rows {
            users.push(read_user(&row)?);
        }
        Ok(UserList { total, users })
    }

    /// One user by id, or [`None`] when the id is missing.
    pub async fn public_user(&self, id: i64) -> Result<Option<PublicUser>, Error> {
        if id <= 0 {
            return Ok(None);
        }
        let users = self.table_name("users");
        let description = description_sql(&self.table_name("usermeta"));
        let sql = format!(
            "SELECT {USER_COLUMNS}, {description} AS description \
             FROM {users} u WHERE u.ID = ? LIMIT 1"
        );
        let row = bind_all(&sql, &[Bind::I64(id)])
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(read_user).transpose()
    }

    /// `count_user_posts` for these REST post types.
    ///
    /// `published_types` match `post_status = 'publish'`. `private_types` also
    /// match `private`, which `get_posts_by_author_sql` adds when the caller
    /// can read private posts of that type. Drafts are not counted. Post types
    /// are bound, never interpolated. An empty pair of lists is false.
    pub async fn user_has_counted_posts(
        &self,
        id: i64,
        published_types: &[String],
        private_types: &[String],
    ) -> Result<bool, Error> {
        if id <= 0 || (published_types.is_empty() && private_types.is_empty()) {
            return Ok(false);
        }
        let mut clauses = Vec::new();
        let mut binds = vec![Bind::I64(id)];
        push_status_types(&mut clauses, &mut binds, "publish", published_types);
        push_status_types(&mut clauses, &mut binds, "private", private_types);
        let posts = self.table_name("posts");
        let sql = format!(
            "SELECT 1 FROM {posts} p WHERE p.post_author = ? AND ({}) LIMIT 1",
            clauses.join(" OR ")
        );
        let row = bind_all(&sql, &binds).fetch_optional(&self.pool).await?;
        Ok(row.is_some())
    }

    fn user_filter(&self, query: &UserListQuery) -> (String, Vec<Bind>) {
        let mut sql = String::from("1 = 1");
        let mut binds = Vec::new();
        if !query.include.is_empty() {
            push_in_i64(&mut sql, &mut binds, "u.ID", &query.include);
        }
        if !query.exclude.is_empty() {
            let marks = placeholders(query.exclude.len());
            sql.push_str(&format!(" AND u.ID NOT IN ({marks})"));
            for id in &query.exclude {
                binds.push(Bind::I64(*id));
            }
        }
        if !query.slugs.is_empty() {
            let marks = placeholders(query.slugs.len());
            sql.push_str(&format!(" AND u.user_nicename IN ({marks})"));
            for slug in &query.slugs {
                binds.push(Bind::Text(slug.clone()));
            }
        }
        if !query.search_columns.is_empty() {
            push_search(&mut sql, &mut binds, &query.search, &query.search_columns);
        }
        if let Some(types) = &query.published_types {
            push_published(&mut sql, &mut binds, &self.table_name("posts"), types);
        }
        if query.authors_only {
            let usermeta = self.table_name("usermeta");
            let key = format!("{}user_level", self.prefix());
            sql.push_str(&format!(
                " AND EXISTS (SELECT 1 FROM {usermeta} um \
                 WHERE um.user_id = u.ID AND um.meta_key = ? AND um.meta_value <> '0')"
            ));
            binds.push(Bind::Text(key));
        }
        if !query.roles.is_empty() {
            push_roles(
                &mut sql,
                &mut binds,
                &self.table_name("usermeta"),
                &format!("{}capabilities", self.prefix()),
                &query.roles,
            );
        }
        (sql, binds)
    }
}

fn description_sql(usermeta: &str) -> String {
    format!(
        "COALESCE((SELECT m.meta_value FROM {usermeta} m \
         WHERE m.user_id = u.ID AND m.meta_key = 'description' \
         ORDER BY m.umeta_id ASC LIMIT 1), '')"
    )
}

fn read_user(row: &MySqlRow) -> Result<PublicUser, Error> {
    let email: String = row.try_get("email")?;
    let description: String = row.try_get("description")?;
    Ok(PublicUser {
        id: row.try_get("id")?,
        url: row.try_get("url")?,
        nicename: row.try_get("nicename")?,
        display_name: row.try_get("display_name")?,
        description: meta_text(&description),
        avatar_hash: wp_core::user::gravatar_hash(&email),
    })
}

/// `get_user_meta( $id, 'description', true )`: plain text stays, a serialized
/// string becomes the string.
fn meta_text(raw: &str) -> String {
    match maybe_unserialize(raw.as_bytes()) {
        PhpValue::String(bytes) => String::from_utf8(bytes).unwrap_or_else(|_| raw.to_string()),
        _ => raw.to_string(),
    }
}

/// `WP_User_Query` normalises ids with `wp_parse_id_list` (`absint`, first
/// occurrence kept). A non-empty `include` drops `exclude`. `who=authors`
/// zeroes `blog_id` before the role clauses, so roles are not applied.
fn normalize_user_query(query: &UserListQuery) -> UserListQuery {
    let mut query = query.clone();
    query.include = abs_id_list(&query.include);
    query.exclude = abs_id_list(&query.exclude);
    if !query.include.is_empty() {
        query.exclude.clear();
    }
    if query.authors_only {
        query.roles.clear();
    }
    query
}

fn abs_id_list(ids: &[i64]) -> Vec<i64> {
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let id = id.saturating_abs();
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

fn order_clause(query: &UserListQuery) -> (String, Vec<Bind>) {
    let direction = if query.order_desc { "DESC" } else { "ASC" };
    // `nicename__in` (`orderby=include_slugs`) is ordered by `FIELD` alone.
    // WordPress does not append ASC/DESC for that clause. An empty `include`
    // makes `parse_orderby` return nothing, and the query falls back to login.
    match query.orderby {
        UserOrder::IncludeSlugs if query.slugs.is_empty() => {
            (String::from("FIELD(u.user_nicename, '')"), Vec::new())
        }
        UserOrder::IncludeSlugs => field_order_text("u.user_nicename", &query.slugs),
        UserOrder::Include if query.include.is_empty() => {
            (format!("u.user_login {direction}"), Vec::new())
        }
        UserOrder::Include => {
            let (expression, binds) = field_order("u.ID", &query.include);
            (format!("{expression} {direction}"), binds)
        }
        UserOrder::Id => (format!("u.ID {direction}"), Vec::new()),
        UserOrder::Name => (format!("u.display_name {direction}"), Vec::new()),
        UserOrder::Registered => (format!("u.user_registered {direction}"), Vec::new()),
        UserOrder::Slug => (format!("u.user_nicename {direction}"), Vec::new()),
        UserOrder::Email => (format!("u.user_email {direction}"), Vec::new()),
        UserOrder::Url => (format!("u.user_url {direction}"), Vec::new()),
    }
}

fn push_status_types(
    clauses: &mut Vec<String>,
    binds: &mut Vec<Bind>,
    status: &str,
    types: &[String],
) {
    if types.is_empty() {
        return;
    }
    let marks = placeholders(types.len());
    clauses.push(format!(
        "(p.post_status = '{status}' AND p.post_type IN ({marks}))"
    ));
    for kind in types {
        binds.push(Bind::Text(kind.clone()));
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

fn push_in_i64(sql: &mut String, binds: &mut Vec<Bind>, column: &str, ids: &[i64]) {
    let marks = placeholders(ids.len());
    sql.push_str(&format!(" AND {column} IN ({marks})"));
    for id in ids {
        binds.push(Bind::I64(*id));
    }
}

fn push_search(sql: &mut String, binds: &mut Vec<Bind>, term: &str, columns: &[UserSearchColumn]) {
    let like = like_contains(term);
    let mut parts = Vec::new();
    for column in columns {
        match column {
            UserSearchColumn::Id => {
                parts.push("u.ID = ?".to_string());
                binds.push(Bind::Text(term.to_string()));
            }
            UserSearchColumn::Login => {
                parts.push("u.user_login LIKE ?".to_string());
                binds.push(Bind::Text(like.clone()));
            }
            UserSearchColumn::Email => {
                parts.push("u.user_email LIKE ?".to_string());
                binds.push(Bind::Text(like.clone()));
            }
            UserSearchColumn::Url => {
                parts.push("u.user_url LIKE ?".to_string());
                binds.push(Bind::Text(like.clone()));
            }
            UserSearchColumn::Nicename => {
                parts.push("u.user_nicename LIKE ?".to_string());
                binds.push(Bind::Text(like.clone()));
            }
            UserSearchColumn::DisplayName => {
                parts.push("u.display_name LIKE ?".to_string());
                binds.push(Bind::Text(like.clone()));
            }
        }
    }
    if !parts.is_empty() {
        sql.push_str(" AND (");
        sql.push_str(&parts.join(" OR "));
        sql.push(')');
    }
}

fn push_published(sql: &mut String, binds: &mut Vec<Bind>, posts: &str, types: &[String]) {
    if types.is_empty() {
        sql.push_str(" AND 1 = 0");
        return;
    }
    let marks = placeholders(types.len());
    sql.push_str(&format!(
        " AND u.ID IN (SELECT DISTINCT p.post_author FROM {posts} p \
         WHERE p.post_status = 'publish' AND p.post_type IN ({marks}))"
    ));
    for kind in types {
        binds.push(Bind::Text(kind.clone()));
    }
}

fn push_roles(
    sql: &mut String,
    binds: &mut Vec<Bind>,
    usermeta: &str,
    key: &str,
    roles: &[String],
) {
    let marks = vec!["rm.meta_value LIKE ?"; roles.len()].join(" OR ");
    sql.push_str(&format!(
        " AND EXISTS (SELECT 1 FROM {usermeta} rm \
         WHERE rm.user_id = u.ID AND rm.meta_key = ? AND ({marks}))"
    ));
    binds.push(Bind::Text(key.to_string()));
    for role in roles {
        binds.push(Bind::Text(like_quoted(role)));
    }
}

fn like_contains(term: &str) -> String {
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

/// `LIKE '%"role"%'`, the `role__in` match against serialized capabilities.
fn like_quoted(role: &str) -> String {
    let mut pattern = String::from("%\"");
    for ch in role.chars() {
        if ch == '\\' || ch == '%' || ch == '_' {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    pattern.push('"');
    pattern.push('%');
    pattern
}

fn placeholders(count: usize) -> String {
    std::iter::repeat_n("?", count)
        .collect::<Vec<_>>()
        .join(", ")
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(orderby: UserOrder, desc: bool, include: &[i64], slugs: &[&str]) -> UserListQuery {
        UserListQuery {
            search: String::new(),
            search_columns: Vec::new(),
            include: include.to_vec(),
            exclude: vec![9],
            slugs: slugs.iter().map(|slug| (*slug).to_string()).collect(),
            published_types: None,
            authors_only: false,
            roles: vec!["editor".to_string()],
            order_desc: desc,
            orderby,
            offset: 0,
            limit: 10,
        }
    }

    #[test]
    fn include_drops_exclude_and_absints_ids() {
        let query = sample(UserOrder::Include, false, &[-1, 1, -3], &[]);
        let query = normalize_user_query(&query);
        assert_eq!(query.include, vec![1, 3]);
        assert!(query.exclude.is_empty());
    }

    #[test]
    fn who_authors_drops_the_role_filter() {
        let mut query = sample(UserOrder::Name, false, &[], &[]);
        query.authors_only = true;
        let query = normalize_user_query(&query);
        assert!(query.roles.is_empty());
        assert_eq!(query.exclude, vec![9]);
    }

    #[test]
    fn empty_include_orders_by_login_and_slug_field_ignores_direction() {
        let (sql, binds) = order_clause(&sample(UserOrder::Include, true, &[], &[]));
        assert_eq!(sql, "u.user_login DESC");
        assert!(binds.is_empty());

        let (sql, binds) = order_clause(&sample(
            UserOrder::IncludeSlugs,
            true,
            &[],
            &["editor", "author"],
        ));
        assert_eq!(sql, "FIELD(u.user_nicename, ?, ?)");
        assert!(matches!(
            binds.as_slice(),
            [Bind::Text(editor), Bind::Text(author)] if editor == "editor" && author == "author"
        ));

        let (sql, _) = order_clause(&sample(UserOrder::IncludeSlugs, false, &[], &[]));
        assert_eq!(sql, "FIELD(u.user_nicename, '')");
    }

    #[test]
    fn description_meta_unserializes_a_string() {
        assert_eq!(
            meta_text("Fixture administrator."),
            "Fixture administrator."
        );
        assert_eq!(meta_text("s:5:\"hello\";"), "hello");
    }
}
