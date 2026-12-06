//! User rows used to check an application password.

use crate::Db;
use crate::error::Error;
use sqlx::Row;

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

impl Db {
    /// Looks up `user_login` first, then `user_email`, matching WordPress.
    pub async fn user_by_login(&self, login: &str) -> Result<Option<DbUser>, Error> {
        if login.is_empty() {
            return Ok(None);
        }
        if let Some(user) = self.user_where("user_login", login).await? {
            return Ok(Some(user));
        }
        self.user_where("user_email", login).await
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
