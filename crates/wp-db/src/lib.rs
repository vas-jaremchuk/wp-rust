//! WordPress database access.
//!
//! SQL lives only in this crate. Table names are `{prefix}{table}` where the
//! prefix matched `[A-Za-z0-9_]+` when configuration was loaded. Values from
//! callers are bound parameters.

mod comments;
mod config;
mod error;
pub mod install;
mod posts;
mod term_write;
mod terms;
mod users;
mod write;

pub use comments::{
    CommentList, CommentListQuery, CommentOrder, CommentRow, CommentTarget, approved_values,
    comment_status_name,
};
pub use config::{Config, TablePrefix};
pub use error::Error;
pub use posts::{
    AttachmentFile, PostList, PostListQuery, PostMeta, PostOrder, PostParents, PostRow, PostTerms,
    RevisionInfo, SlugName, TermRecord,
};
pub use term_write::{NewTerm, TermChanges, TermWriteError};
pub use terms::{TermList, TermListQuery, TermOrder, TermParents, TermRow};
pub use users::{
    DbUser, PasswordUser, PublicUser, UserList, UserListQuery, UserOrder, UserProfile,
    UserSearchColumn,
};
#[cfg(any(test, feature = "testing"))]
pub use write::captured_rows;
pub use write::{PostInput, WriteError};

#[cfg(any(test, feature = "testing"))]
pub mod testing;

use config::TablePrefix as Prefix;
use sqlx::Row;
use sqlx::mysql::MySqlPool;
use std::collections::BTreeMap;

/// Values WordPress's `wp_autoload_values_to_autoload()` treats as autoload
/// in 6.6+ (`yes` from older sites, `on` / `auto` / `auto-on` from 6.6).
const AUTOLOAD_VALUES: &[&str] = &["yes", "on", "auto-on", "auto"];

/// Pool and the validated table prefix.
#[derive(Clone)]
pub struct Db {
    pool: MySqlPool,
    prefix: Prefix,
}

impl Db {
    pub async fn connect(config: &Config) -> Result<Self, Error> {
        let pool = MySqlPool::connect_with(config.mysql_options()).await?;
        Ok(Self {
            pool,
            prefix: config.table_prefix().clone(),
        })
    }

    pub fn prefix(&self) -> &str {
        self.prefix.as_str()
    }

    /// `{prefix}{table}`. `table` is a fixed identifier, not request input.
    pub(crate) fn table_name(&self, table: &str) -> String {
        self.prefix.table(table)
    }

    /// Raw `option_value` for `option_name`, without `maybe_unserialize`.
    ///
    /// The name is trimmed with PHP's `trim` (space, tab, LF, VT, CR, NUL),
    /// matching `get_option`. PHP `empty()` is also true for `"0"`, so that
    /// name does not touch the database. An unknown name is [`None`].
    pub async fn option(&self, name: &str) -> Result<Option<String>, Error> {
        let Some(name) = option_name_for_query(name) else {
            return Ok(None);
        };
        let table = self.prefix.table("options");
        let sql = format!("SELECT option_value FROM {table} WHERE option_name = ? LIMIT 1");
        let value: Option<String> = sqlx::query_scalar(&sql)
            .bind(name)
            .fetch_optional(&self.pool)
            .await?;
        Ok(value)
    }

    /// Inserts or updates `option_value`. An existing row keeps its autoload flag.
    ///
    /// A new row is stored with autoload `off`. The name is trimmed the same way
    /// as [`Self::option`]. An empty name does not write.
    pub async fn set_option(&self, name: &str, value: &str) -> Result<(), Error> {
        let Some(name) = option_name_for_query(name) else {
            return Err(Error::Message("option name is empty".into()));
        };
        let table = self.table_name("options");
        let sql = format!(
            "INSERT INTO {table} (option_name, option_value, autoload) VALUES (?, ?, 'off') \
             ON DUPLICATE KEY UPDATE option_value = VALUES(option_value)"
        );
        sqlx::query(&sql)
            .bind(name)
            .bind(value)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// `wp_load_alloptions`: autoloaded rows, or every row when none are marked
    /// autoload (WordPress's fallback when the filtered query returns nothing).
    ///
    /// Values are the raw `option_value` strings. Map order is the option name,
    /// not MySQL's row order.
    pub async fn load_alloptions(&self) -> Result<BTreeMap<String, String>, Error> {
        let table = self.prefix.table("options");
        let filtered =
            format!("SELECT option_name, option_value FROM {table} WHERE autoload IN (?, ?, ?, ?)");
        let mut rows = fetch_options(&self.pool, &filtered, AUTOLOAD_VALUES).await?;
        if rows.is_empty() {
            let all = format!("SELECT option_name, option_value FROM {table}");
            rows = fetch_options(&self.pool, &all, &[]).await?;
        }
        let mut options = BTreeMap::new();
        for (name, value) in rows {
            options.insert(name, value);
        }
        Ok(options)
    }

    pub(crate) fn pool(&self) -> &MySqlPool {
        &self.pool
    }

    #[cfg(test)]
    pub(crate) fn options_table(&self) -> String {
        self.prefix.table("options")
    }

    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn from_parts(pool: MySqlPool, prefix: Prefix) -> Self {
        Self { pool, prefix }
    }
}

async fn fetch_options(
    pool: &MySqlPool,
    sql: &str,
    binds: &[&str],
) -> Result<Vec<(String, String)>, Error> {
    let mut query = sqlx::query(sql);
    for value in binds {
        query = query.bind(*value);
    }
    let rows = query.fetch_all(pool).await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let name: String = row.try_get(0)?;
        let value: String = row.try_get(1)?;
        out.push((name, value));
    }
    Ok(out)
}

/// PHP `trim` of an option name: space, tab, LF, VT, CR, and NUL. Form feed stays.
fn trim_option_name(name: &str) -> &str {
    name.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{000b}' | '\0'))
}

/// `get_option` trims, then bails out on PHP `empty()` (`""` and `"0"`).
fn option_name_for_query(name: &str) -> Option<&str> {
    let name = trim_option_name(name);
    if name.is_empty() || name == "0" {
        None
    } else {
        Some(name)
    }
}

#[cfg(test)]
mod db_tests;

#[cfg(test)]
mod tests {
    use super::option_name_for_query;

    #[test]
    fn option_names_follow_php_trim_and_empty() {
        assert_eq!(option_name_for_query(" blogname "), Some("blogname"));
        assert_eq!(
            option_name_for_query("\n\t\u{000b}\0blogname\r"),
            Some("blogname")
        );
        assert_eq!(
            option_name_for_query("\u{000c}blogname"),
            Some("\u{000c}blogname")
        );
        assert_eq!(option_name_for_query(""), None);
        assert_eq!(option_name_for_query(" \0 "), None);
        assert_eq!(option_name_for_query("0"), None);
        assert_eq!(option_name_for_query(" 0 "), None);
        assert_eq!(option_name_for_query("0\0"), None);
        assert_eq!(option_name_for_query("00"), Some("00"));
    }
}
