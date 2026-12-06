//! WordPress domain types and rules, independent of storage and HTTP.
//!
//! Behaviour here must match WordPress core (see `reference/spec/`). When it does not,
//! the WordPress source is right and this crate is wrong.

pub mod php;

/// The WordPress release whose behaviour this project reproduces.
pub const WP_COMPAT_VERSION: &str = "6.8";

/// Site identity shown by the REST API index (`GET /wp-json`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SiteInfo {
    pub name: String,
    pub description: String,
    pub url: String,
    pub home: String,
}

impl Default for SiteInfo {
    fn default() -> Self {
        Self {
            name: "wp-rust".into(),
            description: "Just another WordPress site".into(),
            url: "http://localhost:8080".into(),
            home: "http://localhost:8080".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_site_uses_wordpress_tagline() {
        assert_eq!(
            SiteInfo::default().description,
            "Just another WordPress site"
        );
    }
}
