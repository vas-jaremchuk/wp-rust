//! Install an empty WordPress 6.8 database.
//!
//! [`install`] follows `wp_install()` for a single site: the core tables, the
//! `populate_options()` defaults, the five roles from `populate_roles()`, the
//! administrator from `wp_create_user` and `WP_User::set_role`, and the
//! Uncategorized category. `sample_content` also writes what
//! `wp_install_defaults()` writes (the first post and comment, the sample
//! page, and the draft privacy policy).
//!
//! MariaDB commits each `CREATE TABLE` on its own. The rows that follow are
//! one transaction. If that transaction fails, the tables created by this
//! call are dropped.
//!
//! A database where [`is_installed`] is true is left unchanged.

mod content;
mod options;
mod phpval;
mod roles;
mod schema;

use crate::Db;
use crate::error::Error;
use sqlx::Connection;
use std::time::{SystemTime, UNIX_EPOCH};
use wp_core::password;
use wp_core::term::sanitize_title;
use wp_core::user::is_email;

/// WordPress 6.8 `$wp_db_version`.
pub const DB_VERSION: &str = "60421";

/// Pretty permalinks `wp_install_maybe_enable_pretty_permalinks` tries first.
///
/// WordPress keeps this only when an HTTP probe of the new site succeeds, and
/// there is no front end during install. The structure is stored anyway; see
/// `reference/spec/QUESTIONS.md`. `rewrite_rules` stays empty so PHP builds
/// them on the next request.
pub const PERMALINK_STRUCTURE: &str = "/%year%/%monthnum%/%day%/%postname%/";

const INCOMPATIBLE_SQL_MODES: &[&str] = &[
    "NO_ZERO_DATE",
    "ONLY_FULL_GROUP_BY",
    "STRICT_TRANS_TABLES",
    "STRICT_ALL_TABLES",
    "TRADITIONAL",
    "ANSI_QUOTES",
];

/// Arguments for [`install`].
///
/// `url` is stored as `siteurl` and `home` (trailing slashes removed) and as
/// the administrator's `user_url`. `public` is `blog_public`: `false` also
/// turns `default_pingback_flag` off.
#[derive(Clone)]
pub struct InstallParams {
    pub title: String,
    pub url: String,
    pub admin_user: String,
    pub admin_email: String,
    pub admin_password: String,
    pub public: bool,
    pub sample_content: bool,
}

impl std::fmt::Debug for InstallParams {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("InstallParams")
            .field("title", &self.title)
            .field("url", &self.url)
            .field("admin_user", &self.admin_user)
            .field("admin_email", &self.admin_email)
            .field("admin_password", &"***")
            .field("public", &self.public)
            .field("sample_content", &self.sample_content)
            .finish()
    }
}

#[derive(Debug)]
pub(crate) struct Prepared {
    url: String,
    title: String,
    email: String,
    login: String,
    nicename: String,
    password_hash: String,
    is_public: bool,
    sample_content: bool,
    registered: String,
    unix: u64,
    prefix: String,
}

/// True when `{prefix}options` exists and `siteurl` is set.
///
/// Matches `is_blog_installed`: a missing table is not installed, and PHP
/// `empty()` treats `""` and `"0"` as missing.
pub async fn is_installed(db: &Db) -> Result<bool, Error> {
    let mut conn = db.pool().acquire().await?;
    installed_on(&mut conn, &db.table_name("options")).await
}

/// Create a WordPress 6.8 site in `db`.
///
/// Returns [`Error`] with the message `already installed` when [`is_installed`]
/// is already true, and does not write. Returns an error without writing when
/// core tables for this prefix already exist but `siteurl` is missing.
pub async fn install(db: &Db, params: InstallParams) -> Result<(), Error> {
    let mut prepared = prepare(&params, SystemTime::now())?;
    prepared.prefix = db.prefix().to_string();
    let mut conn = db.pool().acquire().await?;
    let original_mode = read_sql_mode(&mut conn).await?;
    relax_sql_mode(&mut conn, &original_mode).await?;
    let result = install_locked(&mut conn, db, &prepared).await;
    let restored = set_sql_mode(&mut conn, &original_mode).await;
    match (result, restored) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(err), _) => Err(err),
        (Ok(()), Err(err)) => Err(err),
    }
}

fn prepare(params: &InstallParams, now: SystemTime) -> Result<Prepared, Error> {
    let unix = unix_time(now)?;
    let url = normalise_url(&params.url)?;
    let login = sanitize_user(&params.admin_user);
    if login.is_empty() {
        return Err(Error::Message("admin user is empty".into()));
    }
    if login.chars().count() > 60 {
        return Err(Error::Message(
            "admin user is longer than 60 characters".into(),
        ));
    }
    let nicename_source: String = login.chars().take(50).collect();
    let nicename = sanitize_title(&nicename_source);
    if nicename.is_empty() || nicename.chars().count() > 50 {
        return Err(Error::Message("admin user nicename is invalid".into()));
    }
    let email = params.admin_email.trim();
    if !is_email(email) {
        return Err(Error::Message("admin email is invalid".into()));
    }
    let password = php_trim(&params.admin_password);
    if password.is_empty() {
        return Err(Error::Message("admin password is empty".into()));
    }
    Ok(Prepared {
        url,
        title: esc_html(&params.title),
        email: email.to_string(),
        login,
        nicename,
        password_hash: password::hash(password),
        is_public: params.public,
        sample_content: params.sample_content,
        registered: format_unix_utc(unix)?,
        unix,
        prefix: String::new(),
    })
}

async fn install_locked(
    conn: &mut sqlx::mysql::MySqlConnection,
    db: &Db,
    site: &Prepared,
) -> Result<(), Error> {
    let lock_name = format!("wp_rust_install_{}", db.prefix());
    if lock_name.len() > 64 {
        return Err(Error::Message(
            "table prefix is too long to lock the install".into(),
        ));
    }
    let locked: Option<i64> = sqlx::query_scalar("SELECT GET_LOCK(?, 30)")
        .bind(&lock_name)
        .fetch_one(&mut *conn)
        .await?;
    if locked != Some(1) {
        return Err(Error::Message(
            "could not lock the database for install".into(),
        ));
    }
    let result = install_holding_lock(conn, db, site).await;
    let _ = sqlx::query("SELECT RELEASE_LOCK(?)")
        .bind(&lock_name)
        .execute(&mut *conn)
        .await;
    result
}

async fn install_holding_lock(
    conn: &mut sqlx::mysql::MySqlConnection,
    db: &Db,
    site: &Prepared,
) -> Result<(), Error> {
    if installed_on(conn, &db.table_name("options")).await? {
        return Err(Error::Message("already installed".into()));
    }
    if any_core_table(conn, db.prefix()).await? {
        return Err(Error::Message(
            "WordPress tables already exist but the site is not installed".into(),
        ));
    }
    sqlx::raw_sql("SET NAMES utf8mb4")
        .execute(&mut *conn)
        .await?;
    let collation = preferred_collation(conn).await?;
    let statements = schema::create_statements(db.prefix(), &collation)?;
    for statement in &statements {
        if let Err(err) = sqlx::raw_sql(statement).execute(&mut *conn).await {
            let _ = drop_core_tables(conn, db.prefix()).await;
            return Err(err.into());
        }
    }
    if let Err(err) = write_site(conn, db, site).await {
        if let Err(drop_err) = drop_core_tables(conn, db.prefix()).await {
            return Err(Error::Message(format!(
                "{err} (dropping the new tables failed: {drop_err})"
            )));
        }
        return Err(err);
    }
    Ok(())
}

async fn write_site(
    conn: &mut sqlx::mysql::MySqlConnection,
    db: &Db,
    site: &Prepared,
) -> Result<(), Error> {
    let mut tx = conn.begin().await?;
    let option_rows = options::rows(site)?;
    insert_options(&mut tx, &db.table_name("options"), &option_rows).await?;
    let user_id = content::insert_user(&mut tx, &db.table_name("users"), site).await?;
    if user_id <= 0 {
        return Err(Error::Message("creating the admin user failed".into()));
    }
    content::insert_user_meta(&mut tx, &db.table_name("usermeta"), user_id, site).await?;
    content::insert_terms(
        &mut tx,
        &db.table_name("terms"),
        &db.table_name("term_taxonomy"),
        &db.table_name("term_relationships"),
        site.sample_content,
    )
    .await?;
    if site.sample_content {
        content::insert_sample(
            &mut tx,
            &db.table_name("posts"),
            &db.table_name("comments"),
            &db.table_name("postmeta"),
            site,
            user_id,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn insert_options(
    tx: &mut sqlx::Transaction<'_, sqlx::MySql>,
    table: &str,
    rows: &[options::OptionRow],
) -> Result<(), Error> {
    let placeholders = vec!["(?,?,?)"; rows.len()].join(",");
    let sql = format!(
        "INSERT INTO `{table}` (option_name, option_value, autoload) VALUES {placeholders}"
    );
    let mut query = sqlx::query(&sql);
    for row in rows {
        query = query.bind(&row.name).bind(&row.value).bind(row.autoload);
    }
    query.execute(&mut **tx).await?;
    Ok(())
}

async fn installed_on(
    conn: &mut sqlx::mysql::MySqlConnection,
    options_table: &str,
) -> Result<bool, Error> {
    let exists: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = DATABASE() AND table_name = ?",
    )
    .bind(options_table)
    .fetch_one(&mut *conn)
    .await?;
    if exists == 0 {
        return Ok(false);
    }
    let sql =
        format!("SELECT option_value FROM `{options_table}` WHERE option_name = 'siteurl' LIMIT 1");
    let value: Option<String> = sqlx::query_scalar(&sql).fetch_optional(&mut *conn).await?;
    Ok(matches!(value.as_deref(), Some(siteurl) if !siteurl.is_empty() && siteurl != "0"))
}

async fn any_core_table(
    conn: &mut sqlx::mysql::MySqlConnection,
    prefix: &str,
) -> Result<bool, Error> {
    for table in schema::CORE_TABLES {
        let name = format!("{prefix}{table}");
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = DATABASE() AND table_name = ?",
        )
        .bind(&name)
        .fetch_one(&mut *conn)
        .await?;
        if count > 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn preferred_collation(conn: &mut sqlx::mysql::MySqlConnection) -> Result<String, Error> {
    for name in ["utf8mb4_unicode_520_ci", "utf8mb4_unicode_ci"] {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM information_schema.COLLATIONS WHERE COLLATION_NAME = ?",
        )
        .bind(name)
        .fetch_one(&mut *conn)
        .await?;
        if count > 0 {
            return Ok(name.to_string());
        }
    }
    let server: String = sqlx::query_scalar("SELECT @@collation_database")
        .fetch_one(&mut *conn)
        .await?;
    if crate::config::is_safe_ident(&server) {
        Ok(server)
    } else {
        Err(Error::Message(format!(
            "server collation is not a safe identifier: {server:?}"
        )))
    }
}

async fn drop_core_tables(
    conn: &mut sqlx::mysql::MySqlConnection,
    prefix: &str,
) -> Result<(), Error> {
    for table in schema::CORE_TABLES {
        let name = format!("{prefix}{table}");
        sqlx::raw_sql(&format!("DROP TABLE IF EXISTS `{name}`"))
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

async fn read_sql_mode(conn: &mut sqlx::mysql::MySqlConnection) -> Result<String, Error> {
    let mode: Option<String> = sqlx::query_scalar("SELECT @@SESSION.sql_mode")
        .fetch_one(&mut *conn)
        .await?;
    Ok(mode.unwrap_or_default())
}

async fn relax_sql_mode(
    conn: &mut sqlx::mysql::MySqlConnection,
    original: &str,
) -> Result<(), Error> {
    set_sql_mode(conn, &relaxed_sql_mode(original)?).await
}

fn relaxed_sql_mode(mode: &str) -> Result<String, Error> {
    let mut kept = Vec::new();
    for part in mode.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if !part
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return Err(Error::Message(format!(
                "sql_mode has an unexpected token: {part:?}"
            )));
        }
        if !INCOMPATIBLE_SQL_MODES.contains(&part) {
            kept.push(part);
        }
    }
    Ok(kept.join(","))
}

async fn set_sql_mode(conn: &mut sqlx::mysql::MySqlConnection, mode: &str) -> Result<(), Error> {
    sqlx::query("SET SESSION sql_mode = ?")
        .bind(mode)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

fn normalise_url(raw: &str) -> Result<String, Error> {
    let trimmed = raw.trim();
    let Some(scheme_end) = trimmed.find("://") else {
        return Err(Error::Message(
            "url must start with http:// or https://".into(),
        ));
    };
    let scheme = &trimmed[..scheme_end];
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return Err(Error::Message(
            "url must start with http:// or https://".into(),
        ));
    }
    let body = trimmed[scheme_end + 3..].trim_end_matches('/');
    if body.is_empty() {
        return Err(Error::Message(
            "url must start with http:// or https://".into(),
        ));
    }
    let url = format!("{}://{body}", scheme.to_ascii_lowercase());
    if url.len() > 100 {
        return Err(Error::Message("url is longer than 100 characters".into()));
    }
    Ok(url)
}

fn sanitize_user(raw: &str) -> String {
    let mut filtered = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, ' ' | '_' | '.' | '-' | '@') {
            filtered.push(ch);
        }
    }
    let mut collapsed = String::new();
    let mut pending_space = false;
    for ch in filtered.trim().chars() {
        if ch == ' ' {
            pending_space = !collapsed.is_empty();
        } else {
            if pending_space {
                collapsed.push(' ');
            }
            pending_space = false;
            collapsed.push(ch);
        }
    }
    collapsed
}

fn esc_html(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            _ => out.push(ch),
        }
    }
    out
}

fn php_trim(value: &str) -> &str {
    value.trim_matches(|ch: char| matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{000b}' | '\0'))
}

fn unix_time(now: SystemTime) -> Result<u64, Error> {
    now.duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .map_err(|_| Error::Message("system clock is before 1970".into()))
}

fn format_unix_utc(secs: u64) -> Result<String, Error> {
    let days =
        i64::try_from(secs / 86_400).map_err(|_| Error::Message("clock is out of range".into()))?;
    let tod = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    if !(1970..=9999).contains(&year) {
        return Err(Error::Message("clock is out of range".into()));
    }
    let hour = tod / 3600;
    let minute = (tod % 3600) / 60;
    let second = tod % 60;
    Ok(format!(
        "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}"
    ))
}

/// Howard Hinnant's `civil_from_days`. `days` is days since 1970-01-01.
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = u64::try_from(z - era * 146_097).unwrap_or(0);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let year = i64::try_from(yoe).unwrap_or(0) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    (
        i32::try_from(year).unwrap_or(0),
        u32::try_from(month).unwrap_or(1),
        u32::try_from(day).unwrap_or(1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::Row;
    use std::time::Duration;

    fn params() -> InstallParams {
        InstallParams {
            title: "Install Site".into(),
            url: "http://install.example".into(),
            admin_user: "admin".into(),
            admin_email: "admin@example.com".into(),
            admin_password: "install-password".into(),
            public: true,
            sample_content: true,
        }
    }

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn prepare_formats_the_clock_and_escapes_the_title() {
        let mut input = params();
        input.title = "A & B <tag>".into();
        input.url = "HTTP://Install.Example/blog/".into();
        let prepared = prepare(&input, at(1_700_000_000)).unwrap();
        assert_eq!(prepared.registered, "2023-11-14 22:13:20");
        assert_eq!(prepared.title, "A &amp; B &lt;tag&gt;");
        assert_eq!(prepared.url, "http://Install.Example/blog");
        assert_eq!(prepared.nicename, "admin");
        assert!(password::check("install-password", &prepared.password_hash));
        assert_eq!(format_unix_utc(0).unwrap(), "1970-01-01 00:00:00");
    }

    #[test]
    fn prepare_rejects_bad_input() {
        let now = at(1_700_000_000);
        let mut input = params();
        input.admin_email = "not-an-email".into();
        assert!(
            prepare(&input, now)
                .unwrap_err()
                .to_string()
                .contains("email")
        );
        input = params();
        input.admin_password = " \t".into();
        assert!(
            prepare(&input, now)
                .unwrap_err()
                .to_string()
                .contains("password")
        );
        input = params();
        input.url = "ftp://install.example".into();
        assert!(
            prepare(&input, now)
                .unwrap_err()
                .to_string()
                .contains("url")
        );
        input = params();
        input.admin_user = "!!!".into();
        assert!(
            prepare(&input, now)
                .unwrap_err()
                .to_string()
                .contains("admin user")
        );
        input = params();
        input.url = format!("http://{}.example", "a".repeat(90));
        assert!(
            prepare(&input, now)
                .unwrap_err()
                .to_string()
                .contains("100")
        );
    }

    #[test]
    fn relaxed_sql_mode_drops_wordpress_incompatible_modes() {
        let mode = relaxed_sql_mode(
            "STRICT_TRANS_TABLES,ERROR_FOR_DIVISION_BY_ZERO,NO_AUTO_CREATE_USER,NO_ENGINE_SUBSTITUTION,NO_ZERO_DATE",
        )
        .unwrap();
        assert_eq!(
            mode,
            "ERROR_FOR_DIVISION_BY_ZERO,NO_AUTO_CREATE_USER,NO_ENGINE_SUBSTITUTION"
        );
    }

    #[tokio::test]
    async fn install_matches_the_wordpress_schema_and_refuses_a_second_time() {
        let Some(db) = crate::testing::connect("wpi_").await else {
            return;
        };
        empty_prefix(&db).await;
        assert!(!is_installed(&db).await.unwrap());
        let input = params();
        install(&db, input.clone()).await.unwrap();
        assert!(is_installed(&db).await.unwrap());
        assert_schema(&db).await;
        assert_site(&db, &input, true).await;
        let before = fingerprint(&db).await;
        let err = install(&db, input).await.unwrap_err();
        assert_eq!(err.to_string(), "already installed");
        assert_eq!(fingerprint(&db).await, before);
    }

    #[tokio::test]
    async fn install_with_prefix_wpx_matches_the_schema() {
        let Some(db) = crate::testing::connect("wpx_").await else {
            return;
        };
        empty_prefix(&db).await;
        let mut input = params();
        input.public = false;
        input.title = "Prefixed".into();
        install(&db, input.clone()).await.unwrap();
        assert_eq!(db.prefix(), "wpx_");
        assert_schema(&db).await;
        assert_site(&db, &input, true).await;
        let roles: String = scalar(
            &db,
            "options",
            "SELECT option_value FROM `{table}` WHERE option_name = 'wpx_user_roles'",
        )
        .await;
        assert!(roles.contains("administrator"));
        let caps: String = scalar(
            &db,
            "usermeta",
            "SELECT meta_value FROM `{table}` WHERE meta_key = 'wpx_capabilities'",
        )
        .await;
        assert_eq!(caps, "a:1:{s:13:\"administrator\";b:1;}");
        let level: String = scalar(
            &db,
            "usermeta",
            "SELECT meta_value FROM `{table}` WHERE meta_key = 'wpx_user_level'",
        )
        .await;
        assert_eq!(level, "10");
        let ping: String = scalar(
            &db,
            "options",
            "SELECT option_value FROM `{table}` WHERE option_name = 'default_pingback_flag'",
        )
        .await;
        assert_eq!(ping, "0");
    }

    #[tokio::test]
    async fn install_without_sample_content_still_creates_uncategorized() {
        let Some(db) = crate::testing::connect("wpn_").await else {
            return;
        };
        empty_prefix(&db).await;
        let mut input = params();
        input.sample_content = false;
        install(&db, input.clone()).await.unwrap();
        assert_schema(&db).await;
        assert_site(&db, &input, false).await;
        let posts: i64 = count(&db, "posts").await;
        assert_eq!(posts, 0);
        let count_terms: String = scalar(
            &db,
            "term_taxonomy",
            "SELECT CAST(`count` AS CHAR) FROM `{table}` WHERE taxonomy = 'category'",
        )
        .await;
        assert_eq!(count_terms, "0");
        let widget: Option<String> = optional(
            &db,
            "options",
            "SELECT option_value FROM `{table}` WHERE option_name = 'widget_block'",
        )
        .await;
        assert_eq!(widget, None);
    }

    async fn empty_prefix(db: &Db) {
        for table in schema::CORE_TABLES {
            let name = format!("{}{table}", db.prefix());
            sqlx::raw_sql(&format!("DROP TABLE IF EXISTS `{name}`"))
                .execute(db.pool())
                .await
                .unwrap();
        }
    }

    async fn assert_schema(db: &Db) {
        let fixture = schema::create_statements("wp_", "utf8mb4_unicode_520_ci").unwrap();
        for table in schema::CORE_TABLES {
            let name = format!("{}{table}", db.prefix());
            let row = sqlx::query(&format!("SHOW CREATE TABLE `{name}`"))
                .fetch_one(db.pool())
                .await
                .unwrap();
            let live: String = row.try_get(1).unwrap();
            let expected = fixture
                .iter()
                .find(|statement| statement.contains(&format!("`wp_{table}`")))
                .unwrap();
            assert_eq!(
                normalise_create(&live, db.prefix()),
                normalise_create(expected, "wp_"),
                "{name}"
            );
        }
    }

    fn normalise_create(sql: &str, prefix: &str) -> String {
        let replaced = sql.replace(&format!("`{prefix}"), "`wp_");
        strip_auto_increment(&replaced)
            .trim()
            .trim_end_matches(';')
            .trim()
            .to_string()
    }

    fn strip_auto_increment(sql: &str) -> String {
        let mut out = String::new();
        let mut rest = sql;
        while let Some(index) = rest.find(" AUTO_INCREMENT=") {
            out.push_str(&rest[..index]);
            let after = &rest[index + " AUTO_INCREMENT=".len()..];
            let digits = after.chars().take_while(|ch| ch.is_ascii_digit()).count();
            rest = &after[digits..];
        }
        out.push_str(rest);
        out
    }

    async fn assert_site(db: &Db, input: &InstallParams, sample: bool) {
        let siteurl = scalar(
            db,
            "options",
            "SELECT option_value FROM `{table}` WHERE option_name = 'siteurl'",
        )
        .await;
        assert_eq!(siteurl, "http://install.example");
        let description = scalar(
            db,
            "options",
            "SELECT option_value FROM `{table}` WHERE option_name = 'blogdescription'",
        )
        .await;
        assert_eq!(description, "");
        let version = scalar(
            db,
            "options",
            "SELECT option_value FROM `{table}` WHERE option_name = 'db_version'",
        )
        .await;
        assert_eq!(version, DB_VERSION);
        let initial = scalar(
            db,
            "options",
            "SELECT option_value FROM `{table}` WHERE option_name = 'initial_db_version'",
        )
        .await;
        assert_eq!(initial, DB_VERSION);
        let structure = scalar(
            db,
            "options",
            "SELECT option_value FROM `{table}` WHERE option_name = 'permalink_structure'",
        )
        .await;
        assert_eq!(structure, PERMALINK_STRUCTURE);
        let fresh = scalar(
            db,
            "options",
            "SELECT CONCAT(option_value, ' ', autoload) FROM `{table}` WHERE option_name = 'fresh_site'",
        )
        .await;
        assert_eq!(fresh, "1 off");
        let user_count = scalar(
            db,
            "options",
            "SELECT CONCAT(option_value, ' ', autoload) FROM `{table}` WHERE option_name = 'user_count'",
        )
        .await;
        assert_eq!(user_count, "1 off");
        let keys = scalar(
            db,
            "options",
            "SELECT autoload FROM `{table}` WHERE option_name = 'moderation_keys'",
        )
        .await;
        assert_eq!(keys, "off");
        let hash = scalar(
            db,
            "users",
            "SELECT user_pass FROM `{table}` WHERE user_login = 'admin'",
        )
        .await;
        assert!(password::check(&input.admin_password, &hash));
        let nickname = scalar(
            db,
            "usermeta",
            "SELECT meta_value FROM `{table}` WHERE meta_key = 'nickname'",
        )
        .await;
        assert_eq!(nickname, "admin");
        let editing = scalar(
            db,
            "usermeta",
            "SELECT meta_value FROM `{table}` WHERE meta_key = 'rich_editing'",
        )
        .await;
        assert_eq!(editing, "true");
        let pointers = scalar(
            db,
            "usermeta",
            "SELECT meta_value FROM `{table}` WHERE meta_key = 'dismissed_wp_pointers'",
        )
        .await;
        assert_eq!(pointers, "");
        let term = scalar(
            db,
            "terms",
            "SELECT CONCAT(term_id, ' ', name, ' ', slug) FROM `{table}`",
        )
        .await;
        assert_eq!(term, "1 Uncategorized uncategorized");
        if sample {
            let title = scalar(
                db,
                "posts",
                "SELECT post_title FROM `{table}` WHERE post_name = 'hello-world'",
            )
            .await;
            assert_eq!(title, "Hello world!");
            let page = scalar(
                db,
                "posts",
                "SELECT post_title FROM `{table}` WHERE post_name = 'sample-page'",
            )
            .await;
            assert_eq!(page, "Sample Page");
            let author = scalar(
                db,
                "comments",
                "SELECT comment_author FROM `{table}` WHERE comment_post_ID = 1",
            )
            .await;
            assert_eq!(author, "A WordPress Commenter");
        }
    }

    async fn fingerprint(db: &Db) -> String {
        let mut lines = Vec::new();
        for (table, sql) in [
            (
                "options",
                "SELECT option_name, option_value, autoload FROM `{table}` ORDER BY option_name, option_id",
            ),
            (
                "users",
                "SELECT user_login, user_pass, user_email, user_url, user_nicename, display_name FROM `{table}` ORDER BY ID",
            ),
            (
                "usermeta",
                "SELECT meta_key, meta_value FROM `{table}` ORDER BY meta_key, umeta_id",
            ),
            (
                "posts",
                "SELECT post_title, post_name, post_status, post_type, CAST(comment_count AS CHAR), post_content FROM `{table}` ORDER BY ID",
            ),
            (
                "comments",
                "SELECT comment_author, comment_author_email, comment_content, comment_type FROM `{table}` ORDER BY comment_ID",
            ),
            (
                "terms",
                "SELECT CAST(term_id AS CHAR), name, slug FROM `{table}` ORDER BY term_id",
            ),
            (
                "term_taxonomy",
                "SELECT CAST(term_id AS CHAR), taxonomy, CAST(`count` AS CHAR) FROM `{table}` ORDER BY term_taxonomy_id",
            ),
            (
                "term_relationships",
                "SELECT CAST(object_id AS CHAR), CAST(term_taxonomy_id AS CHAR), CAST(term_order AS CHAR) FROM `{table}` ORDER BY object_id, term_taxonomy_id",
            ),
            (
                "postmeta",
                "SELECT CAST(post_id AS CHAR), meta_key, meta_value FROM `{table}` ORDER BY meta_id",
            ),
        ] {
            lines.push(dump_query(db, table, sql).await);
        }
        lines.join("\n")
    }

    async fn dump_query(db: &Db, table: &str, sql: &str) -> String {
        let sql = sql.replace("{table}", &db.table_name(table));
        let rows = sqlx::query(&sql).fetch_all(db.pool()).await.unwrap();
        let mut out = String::new();
        for row in rows {
            let width = row.len();
            for index in 0..width {
                if index > 0 {
                    out.push('\t');
                }
                let value: Option<String> = row.try_get(index).unwrap();
                out.push_str(value.as_deref().unwrap_or("NULL"));
            }
            out.push('\n');
        }
        out
    }

    async fn scalar(db: &Db, table: &str, sql: &str) -> String {
        optional(db, table, sql).await.unwrap()
    }

    async fn optional(db: &Db, table: &str, sql: &str) -> Option<String> {
        let sql = sql.replace("{table}", &db.table_name(table));
        sqlx::query_scalar(&sql)
            .fetch_optional(db.pool())
            .await
            .unwrap()
    }

    async fn count(db: &Db, table: &str) -> i64 {
        let name = db.table_name(table);
        let sql = format!("SELECT COUNT(*) FROM `{name}`");
        sqlx::query_scalar(&sql).fetch_one(db.pool()).await.unwrap()
    }
}
