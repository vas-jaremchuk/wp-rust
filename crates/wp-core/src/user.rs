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

/// WordPress `is_email`, without the `is_email` filter.
///
/// The minimum length is 6 bytes. `@` must sit after the first byte. The local
/// part allows the WordPress character set. The domain must contain a dot, and
/// each label is ASCII letters, digits, and hyphens with no leading or
/// trailing hyphen.
#[must_use]
pub fn is_email(email: &str) -> bool {
    let bytes = email.as_bytes();
    if bytes.len() < 6 {
        return false;
    }
    let Some(at) = bytes.iter().skip(1).position(|byte| *byte == b'@') else {
        return false;
    };
    let at = at + 1;
    let local = &bytes[..at];
    let domain = &bytes[at + 1..];
    if local.is_empty() || !local.iter().copied().all(is_local_byte) {
        return false;
    }
    if domain.is_empty() || domain.windows(2).any(|pair| pair == b"..") {
        return false;
    }
    if trim_changed(domain, |byte| is_php_trim(byte) || byte == b'.') {
        return false;
    }
    let mut labels = domain.split(|byte| *byte == b'.');
    let Some(first) = labels.next() else {
        return false;
    };
    let Some(second) = labels.next() else {
        return false;
    };
    std::iter::once(first)
        .chain(std::iter::once(second))
        .chain(labels)
        .all(is_domain_label)
}

fn is_local_byte(byte: u8) -> bool {
    matches!(
        byte,
        b'a'..=b'z'
            | b'A'..=b'Z'
            | b'0'..=b'9'
            | b'!'
            | b'#'
            | b'$'
            | b'%'
            | b'&'
            | b'\''
            | b'*'
            | b'+'
            | b'/'
            | b'='
            | b'?'
            | b'^'
            | b'_'
            | b'`'
            | b'{'
            | b'|'
            | b'}'
            | b'~'
            | b'.'
            | b'-'
    )
}

fn is_domain_label(label: &[u8]) -> bool {
    if label.is_empty() || trim_changed(label, |byte| is_php_trim(byte) || byte == b'-') {
        return false;
    }
    label
        .iter()
        .copied()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn is_php_trim(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x00)
}

fn trim_changed(bytes: &[u8], mask: impl Fn(u8) -> bool) -> bool {
    let start = bytes
        .iter()
        .position(|byte| !mask(*byte))
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|byte| !mask(*byte))
        .map_or(start, |index| index + 1);
    start != 0 || end != bytes.len()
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

/// `sanitize_user` with `$strict = true`.
///
/// Keeps ASCII letters, digits, space, and `_ . - @`. Trims and collapses
/// whitespace. `remove_accents` and the `sanitize_user` filter are not applied.
#[must_use]
pub fn sanitize_user(raw: &str) -> String {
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

/// `sanitize_user` with `$strict = false`, as `wp_authenticate` applies it.
///
/// Strips tags, `%XX` octets, and HTML entities, then trims and collapses
/// whitespace. `remove_accents` is not applied.
#[must_use]
pub fn sanitize_user_for_login(raw: &str) -> String {
    let stripped = strip_all_tags(raw);
    let without_octets = remove_percent_octets(&stripped);
    let without_entities = remove_html_entities(&without_octets);
    collapse_whitespace(php_trim(&without_entities))
}

/// `validate_username`: strict [`sanitize_user`] leaves the name unchanged, and
/// PHP `empty()` is false for the result. `"0"` is empty in PHP, so it is
/// rejected. The installer form uses this before it creates the account.
#[must_use]
pub fn validate_username(username: &str) -> bool {
    let sanitized = sanitize_user(username);
    !php_empty_str(&sanitized) && sanitized == username
}

/// PHP `empty()` for a string. Only `""` and `"0"` are empty.
#[must_use]
pub fn php_empty_str(value: &str) -> bool {
    value.is_empty() || value == "0"
}

/// `wp_strip_all_tags` without the break-collapsing flag.
///
/// Script and style elements lose their contents. Every other `<...>` is
/// removed. An unclosed `<` drops the rest of the string, which is what
/// PHP `strip_tags` does at end of input.
fn strip_all_tags(value: &str) -> String {
    let without_script = strip_tag_blocks(value, "script");
    let without_style = strip_tag_blocks(&without_script, "style");
    let mut out = String::with_capacity(without_style.len());
    let mut rest = without_style.as_str();
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('>') else {
            // Unclosed tag: PHP `strip_tags` drops from `<` through end of input.
            rest = "";
            break;
        };
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    php_trim(&out).to_string()
}

/// `<(script|style)[^>]*>...</\1>` case-insensitively. A missing closer stays.
fn strip_tag_blocks(value: &str, tag: &str) -> String {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    loop {
        let lower = rest.to_ascii_lowercase();
        let Some(start) = lower.find(&open) else {
            out.push_str(rest);
            break;
        };
        let after_name = start + open.len();
        let Some(gt) = lower[after_name..].find('>') else {
            out.push_str(rest);
            break;
        };
        let content_at = after_name + gt + 1;
        let Some(close_at) = lower[content_at..].find(&close) else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..start]);
        rest = &rest[content_at + close_at + close.len()..];
    }
    out
}

/// `preg_replace('|%([a-fA-F0-9][a-fA-F0-9])|', '', ...)`. The octet is deleted,
/// not decoded.
fn remove_percent_octets(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch == '%' {
            let mut ahead = chars.clone();
            let first = ahead.next();
            let second = ahead.next();
            if matches!(
                (first, second),
                (Some(left), Some(right))
                    if left.is_ascii_hexdigit() && right.is_ascii_hexdigit()
            ) {
                chars.next();
                chars.next();
                continue;
            }
        }
        out.push(ch);
    }
    out
}

/// `preg_replace('/&.+?;/', '', ...)`. The match is the shortest run up to `;`.
fn remove_html_entities(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find(';')
            && end > 0
        {
            rest = &after[end + 1..];
            continue;
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

/// `preg_replace('|\s+|', ' ', ...)` after trim. Leading and trailing `\s` become
/// one space. Form feed is `\s` and is not part of PHP `trim`.
fn collapse_whitespace(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut pending = false;
    for ch in value.chars() {
        if is_php_whitespace(ch) {
            pending = true;
            continue;
        }
        if pending {
            out.push(' ');
            pending = false;
        }
        out.push(ch);
    }
    if pending {
        out.push(' ');
    }
    out
}

/// PHP `\s` without the `u` modifier: space, form feed, newline, CR, tab, VT.
fn is_php_whitespace(ch: char) -> bool {
    matches!(ch, ' ' | '\u{000c}' | '\n' | '\r' | '\t' | '\u{000b}')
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

    #[test]
    fn validate_username_matches_strict_sanitize_user() {
        assert!(validate_username("admin"));
        assert!(validate_username("Ada Lovelace"));
        assert_eq!(sanitize_user(" admin! "), "admin");
        assert!(!validate_username("admin!"));
        assert!(!validate_username(" admin"));
        assert!(!validate_username(""));
        assert!(!validate_username("0"));
        assert!(validate_username("00"));
        assert!(!validate_username("!!!"));
    }

    #[test]
    fn login_sanitize_follows_non_strict_sanitize_user() {
        assert_eq!(sanitize_user_for_login("  admin  "), "admin");
        assert_eq!(sanitize_user_for_login("<em>admin</em>"), "admin");
        assert_eq!(
            sanitize_user_for_login(" <script>nope</script>admin "),
            "admin"
        );
        assert_eq!(sanitize_user_for_login("ad%20min"), "admin");
        assert_eq!(sanitize_user_for_login("a&amp;b"), "ab");
        assert_eq!(sanitize_user_for_login("a&amp;b&lt;"), "ab");
        assert_eq!(sanitize_user_for_login("admin@wp.test"), "admin@wp.test");
        assert_eq!(sanitize_user_for_login("ad  min"), "ad min");
        assert_eq!(sanitize_user_for_login("abc<def"), "abc");
        assert_eq!(sanitize_user_for_login("0"), "0");
        assert!(php_empty_str(""));
        assert!(php_empty_str("0"));
        assert!(!php_empty_str("00"));
        assert!(!php_empty_str("admin"));
    }

    #[test]
    fn is_email_matches_wordpress_checks() {
        assert!(is_email("editor@wp.test"));
        assert!(is_email("a@b.co"));
        assert!(!is_email("a@b.c"));
        assert!(!is_email("not-an-email"));
        assert!(!is_email("@wp.test"));
        assert!(!is_email("editor@wp"));
        assert!(!is_email("editor@wp..test"));
        assert!(!is_email("editor@.wp.test"));
        assert!(!is_email("editor@wp.test."));
    }
}
