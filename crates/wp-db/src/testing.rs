//! Loads `fixtures/wp-6.8/schema.sql` and `sample.sql` for tests.
//!
//! Each test process reloads the tables once, under a MariaDB advisory lock, so
//! parallel test binaries do not drop each other's rows. The database named by
//! `WP_TEST_DATABASE_URL` is reused: the `wp` account in CI can write that
//! database and cannot `CREATE DATABASE`.
//!
//! `#[tokio::test]` gives every test its own runtime. A pool or lock connection
//! created on that runtime dies when the test returns, and a later test in the
//! same process then fails its next query. The lock session lives on a runtime
//! that lasts for the process. Each `fixture` call opens a pool on the caller's
//! runtime.

use crate::Db;
use crate::config::TablePrefix;
use crate::error::Error;
use sqlx::Connection;
use sqlx::mysql::{MySqlConnectOptions, MySqlConnection, MySqlPool, MySqlSslMode};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::OnceLock;
use tokio::sync::{Mutex, OnceCell};

const LOCK_NAME: &str = "wp_rust_fixture";
const FIXTURE_TABLES: &[&str] = &[
    "commentmeta",
    "comments",
    "links",
    "options",
    "postmeta",
    "posts",
    "term_relationships",
    "term_taxonomy",
    "termmeta",
    "terms",
    "usermeta",
    "users",
];

static STATE: OnceCell<FixtureState> = OnceCell::const_new();

struct FixtureState {
    options: MySqlConnectOptions,
    prefixes: Mutex<BTreeSet<String>>,
}

/// Runtime that outlives every `#[tokio::test]` in this process.
fn fixture_runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .thread_name("wp-fixture")
            .build()
            .unwrap_or_else(|err| panic!("fixture runtime failed: {err}"))
    })
}

/// `Some` when `WP_TEST_DATABASE_URL` is set. Prints a note and returns `None`
/// when it is unset so the test can return without failing.
pub async fn fixture(prefix: &str) -> Option<Db> {
    let url = match std::env::var("WP_TEST_DATABASE_URL") {
        Ok(url) if !url.is_empty() => url,
        _ => {
            eprintln!("note: skipping database test; WP_TEST_DATABASE_URL is unset");
            return None;
        }
    };
    let prefix =
        TablePrefix::new(prefix).unwrap_or_else(|err| panic!("invalid table prefix: {err}"));
    let state = fixture_state(&url)
        .await
        .unwrap_or_else(|err| panic!("connecting to WP_TEST_DATABASE_URL failed: {err}"));
    state
        .ensure_prefix(&prefix)
        .await
        .unwrap_or_else(|err| panic!("loading the WordPress fixture failed: {err}"));
    let pool = MySqlPool::connect_with(state.options.clone())
        .await
        .unwrap_or_else(|err| panic!("connecting to WP_TEST_DATABASE_URL failed: {err}"));
    Some(Db::from_parts(pool, prefix))
}

/// Opens the test database without loading fixture tables.
///
/// Prints a note and returns [`None`] when `WP_TEST_DATABASE_URL` is unset.
/// Takes the same process lock as [`fixture`], so an install test does not run
/// while another process is reloading tables.
pub async fn connect(prefix: &str) -> Option<Db> {
    let url = match std::env::var("WP_TEST_DATABASE_URL") {
        Ok(url) if !url.is_empty() => url,
        _ => {
            eprintln!("note: skipping database test; WP_TEST_DATABASE_URL is unset");
            return None;
        }
    };
    let prefix =
        TablePrefix::new(prefix).unwrap_or_else(|err| panic!("invalid table prefix: {err}"));
    let state = fixture_state(&url)
        .await
        .unwrap_or_else(|err| panic!("connecting to WP_TEST_DATABASE_URL failed: {err}"));
    let pool = MySqlPool::connect_with(state.options.clone())
        .await
        .unwrap_or_else(|err| panic!("connecting to WP_TEST_DATABASE_URL failed: {err}"));
    Some(Db::from_parts(pool, prefix))
}

/// Point `wp_user_roles`, `wp_capabilities`, and `wp_user_level` at `prefix`.
///
/// The sample dump was recorded from a `wp_` site, so those names still say
/// `wp_` after the table rename. WordPress stores them with the live prefix.
pub async fn align_user_prefix(db: &Db) -> Result<(), Error> {
    if db.prefix() == "wp_" {
        return Ok(());
    }
    let options = db.table_name("options");
    let roles = format!("{}user_roles", db.prefix());
    let rename_option =
        format!("UPDATE {options} SET option_name = ? WHERE option_name = 'wp_user_roles'");
    sqlx::query(&rename_option)
        .bind(&roles)
        .execute(&db.pool)
        .await?;
    let usermeta = db.table_name("usermeta");
    for key in ["capabilities", "user_level"] {
        let renamed = format!("{}{key}", db.prefix());
        let from = format!("wp_{key}");
        let rename_meta = format!("UPDATE {usermeta} SET meta_key = ? WHERE meta_key = ?");
        sqlx::query(&rename_meta)
            .bind(&renamed)
            .bind(&from)
            .execute(&db.pool)
            .await?;
    }
    Ok(())
}

/// Drops the core WordPress tables for `db`'s prefix. Missing tables are ignored.
///
/// The prefix was validated when the pool was opened, so it is safe to
/// interpolate. Callers use this to start an install test from an empty prefix.
pub async fn drop_tables(db: &Db) -> Result<(), Error> {
    for table in FIXTURE_TABLES {
        let name = format!("{}{table}", db.prefix());
        sqlx::raw_sql(&format!("DROP TABLE IF EXISTS `{name}`"))
            .execute(db.pool())
            .await?;
    }
    Ok(())
}

/// Inserts or updates one row in the options table.
///
/// `name` and `value` are bound parameters. A new row is stored with autoload
/// `off`.
pub async fn set_option(db: &Db, name: &str, value: &str) -> Result<(), Error> {
    let table = db.table_name("options");
    let update = format!("UPDATE `{table}` SET option_value = ? WHERE option_name = ?");
    let result = sqlx::query(&update)
        .bind(value)
        .bind(name)
        .execute(db.pool())
        .await?;
    if result.rows_affected() > 0 {
        return Ok(());
    }
    let insert =
        format!("INSERT INTO `{table}` (option_name, option_value, autoload) VALUES (?, ?, 'off')");
    sqlx::query(&insert)
        .bind(name)
        .bind(value)
        .execute(db.pool())
        .await?;
    Ok(())
}

async fn fixture_state(url: &str) -> Result<&FixtureState, Error> {
    let url = url.to_string();
    STATE
        .get_or_try_init(|| async move { connect_state(&url).await })
        .await
}

async fn connect_state(url: &str) -> Result<FixtureState, Error> {
    let mut options = MySqlConnectOptions::from_str(url)
        .map_err(|err| Error::Message(format!("WP_TEST_DATABASE_URL is invalid: {err}")))?;
    if options.get_database().is_none() {
        return Err(Error::Message(
            "WP_TEST_DATABASE_URL must include a database name".into(),
        ));
    }
    options = options.charset("utf8mb4").ssl_mode(MySqlSslMode::Disabled);
    hold_lock_for_process(options.clone()).await?;
    Ok(FixtureState {
        options,
        prefixes: Mutex::new(BTreeSet::new()),
    })
}

/// `GET_LOCK` is released when its connection closes. That session stays on
/// [`fixture_runtime`], so the test that opened it can return without handing
/// the database to another process.
async fn hold_lock_for_process(options: MySqlConnectOptions) -> Result<(), Error> {
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let lock_task = fixture_runtime().spawn(async move {
        let connected = async {
            let mut conn = MySqlConnection::connect_with(&options).await?;
            acquire_lock(&mut conn).await?;
            Ok::<MySqlConnection, Error>(conn)
        }
        .await;
        match connected {
            Ok(conn) => {
                let _ = ready_tx.send(Ok(()));
                let _session = conn;
                std::future::pending::<()>().await;
            }
            Err(err) => {
                let _ = ready_tx.send(Err(err.to_string()));
            }
        }
    });
    let acquired = ready_rx.await.map_err(|_| {
        Error::Message("fixture lock task ended before the lock was acquired".into())
    })?;
    drop(lock_task);
    acquired.map_err(Error::Message)
}

async fn acquire_lock(conn: &mut MySqlConnection) -> Result<(), Error> {
    let immediate: Option<i64> = sqlx::query_scalar("SELECT GET_LOCK(?, 0)")
        .bind(LOCK_NAME)
        .fetch_one(&mut *conn)
        .await?;
    if immediate == Some(1) {
        return Ok(());
    }
    eprintln!("note: waiting for the fixture database lock");
    let waited: Option<i64> = sqlx::query_scalar("SELECT GET_LOCK(?, 300)")
        .bind(LOCK_NAME)
        .fetch_one(&mut *conn)
        .await?;
    if waited == Some(1) {
        Ok(())
    } else {
        Err(Error::Message(
            "timed out waiting for the fixture database lock".into(),
        ))
    }
}

impl FixtureState {
    async fn ensure_prefix(&self, prefix: &TablePrefix) -> Result<(), Error> {
        let mut loaded = self.prefixes.lock().await;
        if loaded.contains(prefix.as_str()) {
            return Ok(());
        }
        let mut conn = MySqlConnection::connect_with(&self.options).await?;
        for statement in [
            "SET NAMES utf8mb4",
            "SET FOREIGN_KEY_CHECKS=0",
            "SET UNIQUE_CHECKS=0",
            "SET SQL_MODE='NO_AUTO_VALUE_ON_ZERO'",
        ] {
            sqlx::raw_sql(statement).execute(&mut conn).await?;
        }
        for name in ["schema.sql", "sample.sql"] {
            let sql = rewrite_prefix(&read_fixture(name)?, prefix.as_str());
            execute_script(&mut conn, &sql, name).await?;
        }
        loaded.insert(prefix.as_str().to_string());
        Ok(())
    }
}

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/wp-6.8")
        .join(name)
}

fn read_fixture(name: &str) -> Result<String, Error> {
    let path = fixture_path(name);
    std::fs::read_to_string(&path)
        .map_err(|err| Error::Message(format!("read {}: {err}", path.display())))
}

fn rewrite_prefix(sql: &str, prefix: &str) -> String {
    let mut sql = sql.to_string();
    for table in FIXTURE_TABLES {
        let from = format!("`wp_{table}`");
        let to = format!("`{prefix}{table}`");
        sql = sql.replace(&from, &to);
    }
    sql
}

async fn execute_script(conn: &mut MySqlConnection, sql: &str, name: &str) -> Result<(), Error> {
    for (index, statement) in split_sql(sql).into_iter().enumerate() {
        if let Err(err) = sqlx::raw_sql(statement).execute(&mut *conn).await {
            if is_empty_query(&err) {
                continue;
            }
            return Err(Error::Message(format!(
                "fixture {name} statement {} failed: {err}; {}",
                index + 1,
                preview(statement)
            )));
        }
    }
    Ok(())
}

fn is_empty_query(err: &sqlx::Error) -> bool {
    err.as_database_error()
        .and_then(|db| db.code())
        .is_some_and(|code| code == "1065")
}

fn preview(statement: &str) -> String {
    let flat = statement.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut shortened = flat.chars().take(160).collect::<String>();
    if flat.chars().count() > 160 {
        shortened.push('…');
    }
    shortened
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scan {
    Normal,
    LineComment,
    BlockComment,
    Single,
    Double,
    Backtick,
}

/// Splits on semicolons that are outside quotes and comments.
/// MySQL conditional comments (`/*!40101 ... */`) stay in the statement so the
/// server can execute them.
fn split_sql(sql: &str) -> Vec<&str> {
    let bytes = sql.as_bytes();
    let mut statements = Vec::new();
    let mut start = 0;
    let mut i = 0;
    let mut mode = Scan::Normal;
    while i < bytes.len() {
        let byte = bytes[i];
        match mode {
            Scan::LineComment => {
                if byte == b'\n' {
                    mode = Scan::Normal;
                }
                i += 1;
            }
            Scan::BlockComment => {
                if byte == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    mode = Scan::Normal;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            Scan::Single | Scan::Double | Scan::Backtick => {
                let quote = match mode {
                    Scan::Single => b'\'',
                    Scan::Double => b'"',
                    Scan::Backtick => b'`',
                    _ => unreachable!(),
                };
                if mode != Scan::Backtick && byte == b'\\' {
                    i += 1;
                    if i < bytes.len() {
                        i += 1;
                    }
                } else if byte == quote && bytes.get(i + 1) == Some(&quote) {
                    i += 2;
                } else if byte == quote {
                    mode = Scan::Normal;
                    i += 1;
                } else {
                    i += 1;
                }
            }
            Scan::Normal => {
                if byte == b'\'' {
                    mode = Scan::Single;
                    i += 1;
                } else if byte == b'"' {
                    mode = Scan::Double;
                    i += 1;
                } else if byte == b'`' {
                    mode = Scan::Backtick;
                    i += 1;
                } else if byte == b'#' {
                    mode = Scan::LineComment;
                    i += 1;
                } else if byte == b'-' && bytes.get(i + 1) == Some(&b'-') && dash_comment(bytes, i)
                {
                    mode = Scan::LineComment;
                    i += 2;
                } else if byte == b'/' && bytes.get(i + 1) == Some(&b'*') {
                    mode = Scan::BlockComment;
                    i += 2;
                } else if byte == b';' {
                    push_statement(&mut statements, sql, start, i);
                    i += 1;
                    start = i;
                } else {
                    i += 1;
                }
            }
        }
    }
    push_statement(&mut statements, sql, start, bytes.len());
    statements
}

fn dash_comment(bytes: &[u8], i: usize) -> bool {
    match bytes.get(i + 2) {
        None => true,
        Some(next) => next.is_ascii_whitespace(),
    }
}

fn push_statement<'a>(out: &mut Vec<&'a str>, sql: &'a str, start: usize, end: usize) {
    let statement = sql[start..end].trim();
    if !statement.is_empty() {
        out.push(statement);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_on_semicolons_outside_quotes_and_comments() {
        let statements = split_sql("SELECT 1; SELECT 2;");
        assert_eq!(statements, ["SELECT 1", "SELECT 2"]);

        let quoted = split_sql("INSERT INTO t VALUES ('a;b');");
        assert_eq!(quoted.len(), 1);
        assert!(quoted[0].contains("'a;b'"));

        let escaped = split_sql(r"INSERT INTO t VALUES ('a\';b');");
        assert_eq!(escaped.len(), 1);
        assert!(escaped[0].contains("a\\';b"));

        let doubled = split_sql("SELECT 'it''s;fine'; SELECT 2;");
        assert_eq!(doubled.len(), 2);
        assert!(doubled[0].contains("'it''s;fine'"));

        let commented = split_sql("SET a=1; /* semi;colon */ SET b=2;");
        assert_eq!(commented.len(), 2);
        assert_eq!(commented[1], "/* semi;colon */ SET b=2");

        let conditional = split_sql("/*!40101 SET NAMES utf8mb4 */;");
        assert_eq!(conditional, ["/*!40101 SET NAMES utf8mb4 */"]);
    }

    #[test]
    fn fixture_scripts_split_and_rewrite() {
        let schema = read_fixture("schema.sql").unwrap();
        let schema_statements = split_sql(&schema);
        assert_eq!(
            schema_statements
                .iter()
                .filter(|statement| statement.contains("CREATE TABLE"))
                .count(),
            12
        );

        let sample = read_fixture("sample.sql").unwrap();
        let sample_statements = split_sql(&sample);
        let rules = sample_statements
            .iter()
            .find(|statement| statement.contains("'rewrite_rules'"))
            .expect("rewrite_rules insert");
        assert_eq!(rules.matches("INSERT INTO").count(), 1);
        assert!(rules.contains("index.php?rest_route=/"));

        let rewritten = rewrite_prefix(&sample, "wpx_");
        assert!(!rewritten.contains("`wp_"), "{rewritten}");
        assert!(rewritten.contains("`wpx_options`"));
        assert!(rewritten.contains("'wp_capabilities'"));
        assert!(rewritten.contains("'wp_user_level'"));
    }
}
