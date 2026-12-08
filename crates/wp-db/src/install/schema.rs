//! Core table DDL.
//!
//! `fixtures/wp-6.8/schema.sql` is what MariaDB stores after WordPress 6.8 runs
//! `dbDelta(wp_get_db_schema('all'))` for a single site. Replaying those
//! `CREATE TABLE` statements, with the configured prefix and collation, is the
//! schema `wp_install` leaves behind.

use crate::error::Error;

/// Tables `wp_get_db_schema('all')` creates for a single site, without the prefix.
pub(crate) const CORE_TABLES: &[&str] = &[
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

const SCHEMA_SQL: &str = include_str!("../../../../fixtures/wp-6.8/schema.sql");
const FIXTURE_COLLATION: &str = "utf8mb4_unicode_520_ci";

/// `CREATE TABLE` statements for `prefix`, using `collation` in place of the
/// fixture's `utf8mb4_unicode_520_ci`.
pub(crate) fn create_statements(prefix: &str, collation: &str) -> Result<Vec<String>, Error> {
    if !crate::config::is_safe_ident(prefix) || !crate::config::is_safe_ident(collation) {
        return Err(Error::Message(
            "table prefix and collation must match [A-Za-z0-9_]+".into(),
        ));
    }
    let mut statements = Vec::new();
    let mut rest = SCHEMA_SQL;
    while let Some(start) = rest.find("CREATE TABLE ") {
        let after = &rest[start..];
        let Some(end) = after.find(';') else {
            return Err(Error::Message(
                "fixtures/wp-6.8/schema.sql has a CREATE TABLE without a semicolon".into(),
            ));
        };
        let statement = after[..end].trim().replace("`wp_", &format!("`{prefix}"));
        let statement = statement.replace(FIXTURE_COLLATION, collation);
        statements.push(statement);
        rest = &after[end + 1..];
    }
    if statements.len() != CORE_TABLES.len() {
        return Err(Error::Message(format!(
            "fixtures/wp-6.8/schema.sql has {} CREATE TABLE statements, expected {}",
            statements.len(),
            CORE_TABLES.len()
        )));
    }
    Ok(statements)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_statements_follow_the_fixture() {
        let statements = create_statements("wpx_", FIXTURE_COLLATION).unwrap();
        assert_eq!(statements.len(), 12);
        for statement in &statements {
            assert!(statement.starts_with("CREATE TABLE `wpx_"), "{statement}");
            assert!(!statement.contains("`wp_"), "{statement}");
            assert!(
                statement.contains(
                    "ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_520_ci"
                ),
                "{statement}"
            );
        }
        let names: Vec<&str> = statements
            .iter()
            .map(|statement| {
                statement
                    .split('`')
                    .nth(1)
                    .unwrap()
                    .strip_prefix("wpx_")
                    .unwrap()
            })
            .collect();
        let mut expected = CORE_TABLES.to_vec();
        let mut actual = names.clone();
        expected.sort_unstable();
        actual.sort_unstable();
        assert_eq!(actual, expected);
    }
}
