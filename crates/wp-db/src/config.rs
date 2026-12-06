//! Database settings from the environment, using WordPress's `wp-config.php` names.

use crate::error::Error;
use sqlx::mysql::{MySqlConnectOptions, MySqlSslMode};

/// Table prefix checked against `[A-Za-z0-9_]+`.
///
/// WordPress interpolates this into every table name (`{$wpdb->prefix}options`).
/// The check happens once, when configuration is loaded, so later SQL can use
/// the prefix without taking it from a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TablePrefix(String);

impl TablePrefix {
    /// Accepts a non-empty prefix of ASCII letters, digits, and underscores.
    pub fn new(prefix: &str) -> Result<Self, Error> {
        if !is_safe_ident(prefix) {
            return Err(Error::Message(format!(
                "WP_TABLE_PREFIX must match [A-Za-z0-9_]+, got {prefix:?}"
            )));
        }
        Ok(Self(prefix.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// `{prefix}{table}`. `table` is a fixed identifier in this crate, not request input.
    pub fn table(&self, table: &str) -> String {
        debug_assert!(is_safe_ident(table), "table name must match [A-Za-z0-9_]+");
        format!("{}{table}", self.0)
    }
}

/// Connection settings. The password is kept for the driver and omitted from [`Debug`].
pub struct Config {
    name: String,
    user: String,
    password: String,
    host: String,
    port: u16,
    charset: String,
    prefix: TablePrefix,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Config")
            .field("name", &self.name)
            .field("user", &self.user)
            .field("password", &"***")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("charset", &self.charset)
            .field("prefix", &self.prefix.as_str())
            .finish()
    }
}

impl Config {
    /// Reads `DB_NAME`, `DB_USER`, `DB_PASSWORD`, `DB_HOST`, `DB_CHARSET`, and
    /// `WP_TABLE_PREFIX` from the process environment.
    ///
    /// `DB_CHARSET` defaults to `utf8mb4`. `WP_TABLE_PREFIX` defaults to `wp_`.
    /// `DB_HOST` is `host` or `host:port` (port defaults to 3306). An unset
    /// `DB_PASSWORD` is an error; an empty password is allowed.
    pub fn from_env() -> Result<Self, Error> {
        Self::from_vars(|key| std::env::var(key).ok())
    }

    /// Same rules as [`Config::from_env`], reading each variable from `var`.
    pub fn from_vars(mut var: impl FnMut(&str) -> Option<String>) -> Result<Self, Error> {
        let name = required(&mut var, "DB_NAME")?;
        let user = required(&mut var, "DB_USER")?;
        let password = required(&mut var, "DB_PASSWORD")?;
        let host_raw = required(&mut var, "DB_HOST")?;
        if name.is_empty() {
            return Err(Error::Message("DB_NAME is empty".into()));
        }
        if user.is_empty() {
            return Err(Error::Message("DB_USER is empty".into()));
        }
        let (host, port) = parse_db_host(&host_raw)?;
        let charset = match var("DB_CHARSET") {
            Some(value) if !value.is_empty() => {
                if !is_safe_ident(&value) {
                    return Err(Error::Message(format!(
                        "DB_CHARSET must match [A-Za-z0-9_]+, got {value:?}"
                    )));
                }
                value
            }
            _ => "utf8mb4".to_string(),
        };
        let prefix = match var("WP_TABLE_PREFIX") {
            None => TablePrefix::new("wp_")?,
            Some(value) => TablePrefix::new(&value)?,
        };
        Ok(Self {
            name,
            user,
            password,
            host,
            port,
            charset,
            prefix,
        })
    }

    pub fn prefix(&self) -> &str {
        self.prefix.as_str()
    }

    pub(crate) fn table_prefix(&self) -> &TablePrefix {
        &self.prefix
    }

    /// WordPress connects without TLS unless `DB_SSL` is set. That constant is
    /// not read yet, so TLS is off. `localhost` is TCP, not a Unix socket.
    pub(crate) fn mysql_options(&self) -> MySqlConnectOptions {
        MySqlConnectOptions::new()
            .host(&self.host)
            .port(self.port)
            .username(&self.user)
            .password(&self.password)
            .database(&self.name)
            .charset(&self.charset)
            .ssl_mode(MySqlSslMode::Disabled)
    }
}

fn required(var: &mut impl FnMut(&str) -> Option<String>, key: &str) -> Result<String, Error> {
    var(key).ok_or_else(|| Error::Message(format!("{key} is unset")))
}

/// `host`, `host:port`, `[ipv6]`, or `[ipv6]:port`.
fn parse_db_host(host: &str) -> Result<(String, u16), Error> {
    if host.is_empty() {
        return Err(Error::Message("DB_HOST is empty".into()));
    }
    if host.contains('/') {
        return Err(Error::Message(
            "DB_HOST must be host or host:port, not a socket path".into(),
        ));
    }
    if host.bytes().any(|byte| byte.is_ascii_whitespace()) {
        return Err(Error::Message(format!("DB_HOST is invalid: {host:?}")));
    }
    if let Some(rest) = host.strip_prefix('[') {
        let Some((addr, after)) = rest.split_once(']') else {
            return Err(Error::Message(format!("DB_HOST is invalid: {host:?}")));
        };
        if addr.is_empty() || addr.contains(']') {
            return Err(Error::Message(format!("DB_HOST is invalid: {host:?}")));
        }
        let port = if after.is_empty() {
            3306
        } else {
            let Some(port) = after.strip_prefix(':') else {
                return Err(Error::Message(format!("DB_HOST is invalid: {host:?}")));
            };
            parse_port(port)?
        };
        return Ok((addr.to_string(), port));
    }
    match host.rsplit_once(':') {
        Some((name, port)) if !name.is_empty() && !name.contains(':') && !port.is_empty() => {
            Ok((name.to_string(), parse_port(port)?))
        }
        Some(_) => Err(Error::Message(format!("DB_HOST port is invalid: {host}"))),
        None => Ok((host.to_string(), 3306)),
    }
}

fn parse_port(raw: &str) -> Result<u16, Error> {
    let port: u16 = raw
        .parse()
        .map_err(|_| Error::Message(format!("DB_HOST port is invalid: {raw}")))?;
    if port == 0 {
        return Err(Error::Message(
            "DB_HOST port must be between 1 and 65535".into(),
        ));
    }
    Ok(port)
}

pub(crate) fn is_safe_ident(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(extra: &[(&str, &str)]) -> Result<Config, Error> {
        let mut pairs = vec![
            ("DB_NAME".to_string(), "wordpress".to_string()),
            ("DB_USER".to_string(), "wp".to_string()),
            ("DB_PASSWORD".to_string(), "secret".to_string()),
            ("DB_HOST".to_string(), "db.internal".to_string()),
        ];
        for (key, value) in extra {
            if let Some(existing) = pairs.iter_mut().find(|(name, _)| name == key) {
                existing.1 = (*value).to_string();
            } else {
                pairs.push(((*key).to_string(), (*value).to_string()));
            }
        }
        Config::from_vars(move |key| {
            pairs
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
        })
    }

    #[test]
    fn defaults_charset_and_prefix() {
        let config = config(&[]).unwrap();
        assert_eq!(config.name, "wordpress");
        assert_eq!(config.user, "wp");
        assert_eq!(config.password, "secret");
        assert_eq!(config.host, "db.internal");
        assert_eq!(config.port, 3306);
        assert_eq!(config.charset, "utf8mb4");
        assert_eq!(config.prefix(), "wp_");
        assert_eq!(config.table_prefix().table("options"), "wp_options");
    }

    #[test]
    fn host_port_charset_and_prefix_are_read() {
        let config = config(&[
            ("DB_HOST", "127.0.0.1:3307"),
            ("DB_CHARSET", "utf8mb4"),
            ("WP_TABLE_PREFIX", "wpx_"),
        ])
        .unwrap();
        assert_eq!(config.host, "127.0.0.1");
        assert_eq!(config.port, 3307);
        assert_eq!(config.charset, "utf8mb4");
        assert_eq!(config.prefix(), "wpx_");
    }

    #[test]
    fn empty_password_is_allowed() {
        let config = config(&[("DB_PASSWORD", "")]).unwrap();
        assert_eq!(config.password, "");
    }

    #[test]
    fn ipv6_host_and_port() {
        let config = config(&[("DB_HOST", "[::1]:3308")]).unwrap();
        assert_eq!(config.host, "::1");
        assert_eq!(config.port, 3308);
    }

    #[test]
    fn missing_database_name() {
        let err = Config::from_vars(|_| None).unwrap_err();
        assert!(err.to_string().contains("DB_NAME"), "{err}");
    }

    #[test]
    fn rejects_bad_prefix_charset_and_host() {
        let prefix = config(&[("WP_TABLE_PREFIX", "wp-")]);
        assert!(prefix.unwrap_err().to_string().contains("WP_TABLE_PREFIX"));
        let injection = config(&[("WP_TABLE_PREFIX", "wp_;drop")]);
        assert!(injection.is_err());
        let charset = config(&[("DB_CHARSET", "utf8;drop")]);
        assert!(charset.unwrap_err().to_string().contains("DB_CHARSET"));
        let socket = config(&[("DB_HOST", "localhost:/var/run/mysqld/mysqld.sock")]);
        assert!(socket.unwrap_err().to_string().contains("socket"));
        let port = config(&[("DB_HOST", "localhost:0")]);
        assert!(port.unwrap_err().to_string().contains("port"));
        let huge = config(&[("DB_HOST", "localhost:65536")]);
        assert!(huge.is_err());
    }

    #[test]
    fn prefix_table_name_is_joined() {
        let prefix = TablePrefix::new("wpx_").unwrap();
        assert_eq!(prefix.table("options"), "wpx_options");
        assert!(TablePrefix::new("").is_err());
        assert!(TablePrefix::new("wp_").is_ok());
    }
}
