//! Public user fields: author archive links and Gravatar URLs.
//!
//! WordPress 6.8 hashes the trimmed, lowercased email with SHA-256. The view
//! response uses that hash and never the address itself.

use sha2::{Digest, Sha256};

/// Pixel sizes `rest_get_avatar_sizes` returns unless a filter changes them.
pub const AVATAR_SIZES: [u32; 3] = [24, 48, 96];

/// Post types WordPress 6.8 core registers with `show_in_rest`.
///
/// Anonymous `GET /wp/v2/users` sets `has_published_posts` to this list.
/// Plugins are out of scope, so types they would register are not included.
pub const REST_POST_TYPES: &[&str] = &[
    "post",
    "page",
    "attachment",
    "nav_menu_item",
    "wp_block",
    "wp_template",
    "wp_template_part",
    "wp_global_styles",
    "wp_navigation",
    "wp_font_family",
    "wp_font_face",
];

/// Arguments for [`author_link`].
#[derive(Debug, Clone, Copy)]
pub struct AuthorLink<'a> {
    pub home: &'a str,
    pub structure: &'a str,
    /// `author_base` option. Empty uses `author`.
    pub author_base: &'a str,
    pub id: i64,
    pub nicename: &'a str,
}

/// `get_author_posts_url`.
///
/// An empty permalink structure uses `?author={id}`. Otherwise the link is
/// `{front}{author_base}/{nicename}/`, with a trailing slash when the
/// structure has one. `front` is the permalink structure before the first `%`.
#[must_use]
pub fn author_link(args: AuthorLink<'_>) -> String {
    let home = args.home.trim_end_matches('/');
    if args.structure.is_empty() {
        return format!("{home}/?author={}", args.id);
    }
    let base = args.author_base.trim_matches('/');
    let base = if base.is_empty() { "author" } else { base };
    let front = args.structure.split('%').next().unwrap_or("");
    let mut path = format!("{front}{base}/{}", args.nicename);
    if args.structure.ends_with('/') {
        if !path.ends_with('/') {
            path.push('/');
        }
    } else {
        while path.ends_with('/') {
            path.pop();
        }
    }
    format!("{home}/{}", path.trim_start_matches('/'))
}

/// SHA-256 hex of `strtolower(trim(email))`, the Gravatar id WordPress 6.8 uses.
#[must_use]
pub fn gravatar_hash(email: &str) -> String {
    let normalized = ascii_lower(php_trim(email));
    let digest = Sha256::digest(normalized.as_bytes());
    hex_encode(&digest)
}

/// `get_avatar_url` for one size. `default` and `rating` are omitted when empty,
/// which is what `array_filter` does to a false default or an empty rating.
#[must_use]
pub fn gravatar_url(hash: &str, size: u32, default: Option<&str>, rating: Option<&str>) -> String {
    let mut url = format!("https://secure.gravatar.com/avatar/{hash}?s={size}");
    if let Some(default) = default.filter(|value| !value.is_empty()) {
        url.push_str("&d=");
        url.push_str(&encode_query(default));
    }
    if let Some(rating) = rating.filter(|value| !value.is_empty()) {
        url.push_str("&r=");
        url.push_str(&encode_query(rating));
    }
    url
}

/// `avatar_default` as the `d` query argument.
///
/// A missing option falls back to `mystery` (`mm`). An option that is stored
/// and empty stays empty, so the argument is omitted. `gravatar_default`
/// becomes false and is omitted too.
#[must_use]
pub fn gravatar_default_arg(stored: Option<&str>) -> Option<String> {
    let value = match stored {
        None => "mystery",
        Some("") => return None,
        Some(value) => value,
    };
    match value {
        "mm" | "mystery" | "mysteryman" => Some("mm".to_string()),
        "gravatar_default" => None,
        other => Some(other.to_string()),
    }
}

/// `avatar_rating` lowercased for the `r` argument. Missing or empty is omitted.
#[must_use]
pub fn gravatar_rating_arg(stored: Option<&str>) -> Option<String> {
    let value = stored?;
    let lower = ascii_lower(value);
    if lower.is_empty() { None } else { Some(lower) }
}

/// `get_option('show_avatars')` in boolean context. Only `""` and `"0"` are off.
#[must_use]
pub fn show_avatars(stored: Option<&str>) -> bool {
    matches!(stored, Some(value) if !value.is_empty() && value != "0")
}

/// PHP `trim`: space, tab, LF, VT, CR, and NUL.
fn php_trim(value: &str) -> &str {
    value.trim_matches(|ch: char| matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{000b}' | '\0'))
}

/// PHP `strtolower`: ASCII `A-Z` only.
fn ascii_lower(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch.is_ascii_uppercase() {
                ch.to_ascii_lowercase()
            } else {
                ch
            }
        })
        .collect()
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[usize::from(byte >> 4)] as char);
        out.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    out
}

fn encode_query(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pretty_author_links_follow_the_permalink_structure() {
        assert_eq!(
            author_link(AuthorLink {
                home: "http://wp.test/",
                structure: "/%postname%/",
                author_base: "",
                id: 1,
                nicename: "admin",
            }),
            "http://wp.test/author/admin/"
        );
        assert_eq!(
            author_link(AuthorLink {
                home: "http://wp.test",
                structure: "/blog/%postname%/",
                author_base: "profile",
                id: 2,
                nicename: "author",
            }),
            "http://wp.test/blog/profile/author/"
        );
    }

    #[test]
    fn plain_permalinks_use_the_author_query_var() {
        assert_eq!(
            author_link(AuthorLink {
                home: "http://wp.test",
                structure: "",
                author_base: "author",
                id: 4,
                nicename: "subscriber",
            }),
            "http://wp.test/?author=4"
        );
    }

    #[test]
    fn gravatar_hash_is_sha256_of_the_trimmed_lowercased_email() {
        // Fixture `admin@wp.test`, recorded in `fixtures/wp-6.8/rest/users.json`.
        assert_eq!(
            gravatar_hash(" Admin@wp.test \n"),
            "b62b7c7c63313d5e1984b9ae43bfb35891fb96cf5fbbacf83bc953a0eea5cd7a"
        );
        assert_eq!(
            gravatar_url(&gravatar_hash("author@wp.test"), 24, Some("mm"), Some("g"),),
            "https://secure.gravatar.com/avatar/77cab98505e5aef0b30ac1c732e9f9b1203ebc195b320f8ed3676e1577560c68?s=24&d=mm&r=g"
        );
    }

    #[test]
    fn avatar_options_follow_wordpress_defaults() {
        assert_eq!(gravatar_default_arg(None).as_deref(), Some("mm"));
        assert_eq!(gravatar_default_arg(Some("mystery")).as_deref(), Some("mm"));
        assert_eq!(gravatar_default_arg(Some("")), None);
        assert_eq!(gravatar_default_arg(Some("gravatar_default")), None);
        assert_eq!(gravatar_rating_arg(Some("G")).as_deref(), Some("g"));
        assert_eq!(gravatar_rating_arg(None), None);
        assert!(show_avatars(Some("1")));
        assert!(!show_avatars(Some("0")));
        assert!(!show_avatars(None));
        assert!(show_avatars(Some("false")));
    }
}
