use super::Config;
use super::testing::fixture;

fn parse_test_url(url: &str) -> (String, String, String, u16, String) {
    let rest = url
        .strip_prefix("mysql://")
        .unwrap_or_else(|| panic!("WP_TEST_DATABASE_URL must start with mysql://"));
    let (userinfo, hostpath) = rest
        .split_once('@')
        .unwrap_or_else(|| panic!("WP_TEST_DATABASE_URL is missing user info"));
    let (user, password) = match userinfo.split_once(':') {
        Some((user, password)) => (user.to_string(), password.to_string()),
        None => (userinfo.to_string(), String::new()),
    };
    let (hostport, database) = hostpath
        .split_once('/')
        .unwrap_or_else(|| panic!("WP_TEST_DATABASE_URL is missing a database name"));
    let database = database.split('?').next().unwrap_or(database).to_string();
    let (host, port) = if let Some((host, port)) = hostport.rsplit_once(':') {
        let port: u16 = port
            .parse()
            .unwrap_or_else(|_| panic!("WP_TEST_DATABASE_URL has an invalid port"));
        (host.to_string(), port)
    } else {
        (hostport.to_string(), 3306)
    };
    (user, password, host, port, database)
}

#[tokio::test]
async fn reads_raw_options_and_skips_autoload_off() {
    let Some(db) = fixture("wp_").await else {
        return;
    };
    assert_eq!(db.prefix(), "wp_");
    assert_eq!(
        db.option("blogname").await.unwrap().as_deref(),
        Some("wp-rust fixtures")
    );
    assert_eq!(
        db.option("\n blogname \t").await.unwrap().as_deref(),
        Some("wp-rust fixtures")
    );
    assert_eq!(
        db.option("\u{000b}blogname").await.unwrap().as_deref(),
        Some("wp-rust fixtures")
    );
    assert_eq!(db.option("\u{000c}blogname").await.unwrap(), None);
    assert_eq!(db.option("").await.unwrap(), None);
    assert_eq!(db.option(" \0 ").await.unwrap(), None);
    assert_eq!(db.option("0").await.unwrap(), None);
    assert_eq!(db.option("blogname' OR '1'='1").await.unwrap(), None);
    assert_eq!(db.option("no_such_option").await.unwrap(), None);

    let cron = db.option("cron").await.unwrap().unwrap();
    assert_eq!(cron, r#"a:1:{s:7:"version";i:2;}"#);

    let all = db.load_alloptions().await.unwrap();
    assert_eq!(all.get("cron").map(String::as_str), Some(cron.as_str()));
    assert_eq!(
        all.get("blogdescription").map(String::as_str),
        Some("Fixtures recorded from WordPress 6.8.")
    );
    assert_eq!(all.get("timezone_string").map(String::as_str), Some("UTC"));
    assert!(!all.contains_key("moderation_keys"));
    assert!(!all.contains_key("fresh_site"));
    assert!(!all.contains_key("using_application_passwords"));
    assert_eq!(
        db.option("moderation_keys").await.unwrap().as_deref(),
        Some("")
    );

    let table = db.options_table();
    let sql =
        format!("INSERT INTO {table} (option_name, option_value, autoload) VALUES (?, ?, 'off')");
    sqlx::query(&sql)
        .bind("0")
        .bind("present")
        .execute(db.pool())
        .await
        .unwrap();
    assert_eq!(db.option("0").await.unwrap(), None);
    assert_eq!(db.option(" 0 ").await.unwrap(), None);
}

#[tokio::test]
async fn custom_prefix_reads_wpx_tables() {
    let Some(db) = fixture("wpx_").await else {
        return;
    };
    assert_eq!(db.prefix(), "wpx_");
    assert_eq!(db.options_table(), "wpx_options");
    assert_eq!(
        db.option("blogname").await.unwrap().as_deref(),
        Some("wp-rust fixtures")
    );

    let table = db.options_table();
    let sql = format!("INSERT INTO {table} (option_name, option_value, autoload) VALUES (?, ?, ?)");
    let rows = [
        ("wp_rust_auto_yes", "yes", true),
        ("wp_rust_auto_on", "on", true),
        ("wp_rust_auto_auto", "auto", true),
        ("wp_rust_auto_auto_on", "auto-on", true),
        ("wp_rust_auto_off", "off", false),
        ("wp_rust_auto_auto_off", "auto-off", false),
        ("wp_rust_auto_no", "no", false),
    ];
    for (name, autoload, _) in rows {
        sqlx::query(&sql)
            .bind(name)
            .bind("from-wpx")
            .bind(autoload)
            .execute(db.pool())
            .await
            .unwrap();
        assert_eq!(
            db.option(name).await.unwrap().as_deref(),
            Some("from-wpx"),
            "{name}"
        );
    }
    let all = db.load_alloptions().await.unwrap();
    for (name, _, loaded) in rows {
        assert_eq!(all.contains_key(name), loaded, "{name}");
    }
    assert_eq!(
        all.get("blogname").map(String::as_str),
        Some("wp-rust fixtures")
    );
}

#[tokio::test]
async fn load_alloptions_falls_back_when_nothing_is_autoloaded() {
    let Some(db) = fixture("wpz_").await else {
        return;
    };
    let table = db.options_table();
    let sql = format!("UPDATE {table} SET autoload = 'off'");
    sqlx::query(&sql).execute(db.pool()).await.unwrap();

    let all = db.load_alloptions().await.unwrap();
    let total: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(all.len() as i64, total);
    assert!(all.contains_key("blogname"));
    assert!(all.contains_key("moderation_keys"));
    assert_eq!(
        db.option("blogname").await.unwrap().as_deref(),
        Some("wp-rust fixtures")
    );
}

#[tokio::test]
async fn config_from_vars_connects_and_reads_blogname() {
    let Ok(url) = std::env::var("WP_TEST_DATABASE_URL") else {
        eprintln!("note: skipping database test; WP_TEST_DATABASE_URL is unset");
        return;
    };
    if url.is_empty() {
        eprintln!("note: skipping database test; WP_TEST_DATABASE_URL is unset");
        return;
    }
    let Some(db) = fixture("wp_").await else {
        return;
    };
    let _ = db;
    let (user, password, host, port, database) = parse_test_url(&url);
    let config = Config::from_vars(|key| match key {
        "DB_NAME" => Some(database.clone()),
        "DB_USER" => Some(user.clone()),
        "DB_PASSWORD" => Some(password.clone()),
        "DB_HOST" => Some(format!("{host}:{port}")),
        "WP_TABLE_PREFIX" => Some("wp_".to_string()),
        _ => None,
    })
    .unwrap();
    assert_eq!(config.prefix(), "wp_");
    let connected = super::Db::connect(&config).await.unwrap();
    assert_eq!(
        connected.option("blogname").await.unwrap().as_deref(),
        Some("wp-rust fixtures")
    );
}

/// The loader used to keep one pool on the first test runtime. Dropping that
/// runtime made the next test's query fail with a database error.
#[test]
fn fixture_queries_work_after_the_loading_runtime_ends() {
    let runtime_a = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let loaded = runtime_a.block_on(async {
        let Some(db) = fixture("wp_").await else {
            return false;
        };
        assert_eq!(
            db.option("blogname").await.unwrap().as_deref(),
            Some("wp-rust fixtures")
        );
        true
    });
    drop(runtime_a);
    if !loaded {
        return;
    }

    let runtime_b = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime_b.block_on(async {
        let db = fixture("wp_").await.expect("fixture");
        assert_eq!(
            db.option("blogname").await.unwrap().as_deref(),
            Some("wp-rust fixtures")
        );
    });
}
