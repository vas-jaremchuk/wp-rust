//! WordPress domain types and rules, independent of storage and HTTP.
//!
//! Behaviour here must match WordPress core (see `reference/spec/`). When it does not,
//! the WordPress source is right and this crate is wrong.

pub mod app_password;
pub mod caps;
pub mod content;
pub mod password;
pub mod php;
pub mod post;
pub mod term;
pub mod user;

/// The WordPress release whose behaviour this project reproduces.
pub const WP_COMPAT_VERSION: &str = "6.8";

/// Site identity shown by the REST API index (`GET /wp-json`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SiteInfo {
    pub name: String,
    pub description: String,
    pub url: String,
    pub home: String,
    /// `gmt_offset` as `WP_REST_Server::get_index` encodes it.
    ///
    /// A timezone override is a JSON number (whole hours as integers, fractional
    /// hours as decimals). When `wp_timezone_override_offset` returns false the
    /// field is the raw option string, which `json_encode` quotes (`"0"`, `"5.5"`).
    pub gmt_offset: SiteGmtOffset,
    pub timezone_string: String,
}

/// `gmt_offset` in hundredths of an hour, so `5.5` is `550` and `-5` is `-500`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GmtOffset {
    hundredths: i32,
}

impl GmtOffset {
    pub const ZERO: Self = Self { hundredths: 0 };

    /// Seconds east of UTC. One hundredth of an hour is 36 seconds.
    #[must_use]
    pub fn seconds_east(self) -> i32 {
        self.hundredths.saturating_mul(36)
    }
}

/// `gmt_offset` on the REST index: a computed number, or the stored string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SiteGmtOffset {
    /// Hours east of UTC. Whole hours serialize as integers.
    Hours(GmtOffset),
    /// Raw `gmt_offset` option. Serializes as a JSON string.
    Raw(String),
}

impl serde::Serialize for SiteGmtOffset {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            Self::Hours(offset) => offset.serialize(serializer),
            Self::Raw(value) => serializer.serialize_str(value),
        }
    }
}

impl serde::Serialize for GmtOffset {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        if self.hundredths % 100 == 0 {
            serializer.serialize_i32(self.hundredths / 100)
        } else {
            serializer.serialize_f64(f64::from(self.hundredths) / 100.0)
        }
    }
}

/// Raw `wp_options` strings for [`SiteInfo::from_raw_options`].
///
/// These six options are plain strings in WordPress, so the raw column value
/// and `get_option`'s `maybe_unserialize` result are the same text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawSiteOptions<'a> {
    pub blogname: &'a str,
    pub blogdescription: &'a str,
    pub siteurl: &'a str,
    pub home: &'a str,
    pub gmt_offset: &'a str,
    pub timezone_string: &'a str,
}

impl SiteInfo {
    /// Builds the index fields the way `WP_REST_Server::get_index` does.
    ///
    /// `url` is `get_option('siteurl')` and `home` is `home_url()`, which uses
    /// `home` when the stored value is non-empty and otherwise `siteurl`.
    /// `untrailingslashit` runs after that empty check, so a home of `"/"`
    /// becomes an empty string. `gmt_offset` follows `wp_timezone_override_offset`
    /// for `UTC` and fixed `Etc/GMT±N` zones. An empty or `"0"` timezone string
    /// keeps the raw `gmt_offset` text. Any other zone name uses the stored
    /// number (see `reference/spec/QUESTIONS.md`).
    pub fn from_raw_options(options: RawSiteOptions<'_>) -> Self {
        let url = untrailingslashit(options.siteurl);
        // `get_option('home')` compares the raw value with `''` before stripping
        // slashes, then returns `get_option('siteurl')` which is already stripped.
        let home = if options.home.is_empty() {
            url.clone()
        } else {
            untrailingslashit(options.home)
        };
        Self {
            name: options.blogname.to_string(),
            description: options.blogdescription.to_string(),
            url,
            home,
            gmt_offset: rest_gmt_offset(options.timezone_string, options.gmt_offset),
            timezone_string: options.timezone_string.to_string(),
        }
    }

    /// Site offset for `post_date` comparisons (`WP_Date_Query` with `wp_timezone`).
    ///
    /// Named zones that this crate does not open use the stored `gmt_offset`, the
    /// same approximation as the REST index (see `reference/spec/QUESTIONS.md`).
    #[must_use]
    pub fn utc_offset_seconds(&self) -> i32 {
        match &self.gmt_offset {
            SiteGmtOffset::Hours(offset) => offset.seconds_east(),
            SiteGmtOffset::Raw(value) => parse_stored_offset(value).seconds_east(),
        }
    }
}

impl Default for SiteInfo {
    fn default() -> Self {
        Self {
            name: "wp-rust".into(),
            description: "Just another WordPress site".into(),
            url: "http://localhost:8080".into(),
            home: "http://localhost:8080".into(),
            gmt_offset: SiteGmtOffset::Hours(GmtOffset::ZERO),
            timezone_string: String::new(),
        }
    }
}

/// PHP `untrailingslashit`: strip trailing `/` and `\`.
fn untrailingslashit(value: &str) -> String {
    value.trim_end_matches(['/', '\\']).to_string()
}

/// `pre_option_gmt_offset` → `wp_timezone_override_offset`.
///
/// PHP treats `""` and `"0"` as empty, so the filter returns false and
/// `json_encode` keeps the stored string. A zone this crate can resolve becomes
/// a number. Any other non-empty name uses the stored number, not a zoneinfo
/// lookup (see `reference/spec/QUESTIONS.md`).
fn rest_gmt_offset(timezone_string: &str, stored: &str) -> SiteGmtOffset {
    if timezone_string.is_empty() || timezone_string == "0" {
        return SiteGmtOffset::Raw(stored.to_string());
    }
    if let Some(hundredths) = timezone_offset_hundredths(timezone_string) {
        return SiteGmtOffset::Hours(GmtOffset { hundredths });
    }
    SiteGmtOffset::Hours(parse_stored_offset(stored))
}

fn timezone_offset_hundredths(timezone_string: &str) -> Option<i32> {
    const ZERO: &[&str] = &[
        "UTC",
        "Etc/UTC",
        "GMT",
        "Etc/GMT",
        "GMT0",
        "Etc/GMT0",
        "GMT+0",
        "Etc/GMT+0",
        "GMT-0",
        "Etc/GMT-0",
        "UCT",
        "Universal",
        "Etc/Universal",
        "Zulu",
        "Etc/Zulu",
        "Greenwich",
        "Etc/Greenwich",
    ];
    if ZERO.contains(&timezone_string) {
        return Some(0);
    }
    // POSIX sign: Etc/GMT+5 is five hours west of UTC. No daylight saving.
    // PHP's zoneinfo names are `Etc/GMT-14` through `Etc/GMT+12`, with no
    // leading zeros (`Etc/GMT+05` does not open).
    let rest = timezone_string.strip_prefix("Etc/GMT")?;
    let (west, digits) = match rest.as_bytes().first() {
        Some(b'+') => (true, &rest[1..]),
        Some(b'-') => (false, &rest[1..]),
        _ => return None,
    };
    if digits.is_empty()
        || !digits.bytes().all(|byte| byte.is_ascii_digit())
        || (digits.len() > 1 && digits.starts_with('0'))
    {
        return None;
    }
    let magnitude: i32 = digits.parse().ok()?;
    let max_hours = if west { 12 } else { 14 };
    if magnitude == 0 || magnitude > max_hours {
        return None;
    }
    let hundredths = magnitude * 100;
    Some(if west { -hundredths } else { hundredths })
}

fn parse_stored_offset(raw: &str) -> GmtOffset {
    let Ok(hours) = raw.trim().parse::<f64>() else {
        return GmtOffset::ZERO;
    };
    if !hours.is_finite() {
        return GmtOffset::ZERO;
    }
    let hundredths = (hours * 100.0).round();
    if !(-1_000_000.0..1_000_000.0).contains(&hundredths) {
        return GmtOffset::ZERO;
    }
    GmtOffset {
        hundredths: hundredths as i32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site<'a>(
        siteurl: &'a str,
        home: &'a str,
        gmt_offset: &'a str,
        timezone_string: &'a str,
    ) -> SiteInfo {
        SiteInfo::from_raw_options(RawSiteOptions {
            blogname: "wp-rust fixtures",
            blogdescription: "Fixtures recorded from WordPress 6.8.",
            siteurl,
            home,
            gmt_offset,
            timezone_string,
        })
    }

    #[test]
    fn default_site_uses_wordpress_tagline() {
        let site = SiteInfo::default();
        assert_eq!(site.description, "Just another WordPress site");
        assert_eq!(site.timezone_string, "");
        assert_eq!(
            serde_json::to_value(&site.gmt_offset).unwrap(),
            serde_json::json!(0)
        );
    }

    #[test]
    fn fixture_options_match_the_index_fields() {
        let site = site("http://wp.test/", "http://wp.test/", "0", "UTC");
        assert_eq!(site.name, "wp-rust fixtures");
        assert_eq!(site.description, "Fixtures recorded from WordPress 6.8.");
        assert_eq!(site.url, "http://wp.test");
        assert_eq!(site.home, "http://wp.test");
        assert_eq!(site.timezone_string, "UTC");
        assert_eq!(site.utc_offset_seconds(), 0);
        assert_eq!(
            serde_json::to_value(&site.gmt_offset).unwrap(),
            serde_json::json!(0)
        );
    }

    #[test]
    fn empty_home_falls_back_to_siteurl() {
        let site = site("http://wp.test///", "", "0", "");
        assert_eq!(site.url, "http://wp.test");
        assert_eq!(site.home, "http://wp.test");
    }

    #[test]
    fn home_of_only_slashes_is_not_replaced_with_siteurl() {
        let site = site("http://wp.test", "///", "0", "UTC");
        assert_eq!(site.url, "http://wp.test");
        assert_eq!(site.home, "");
    }

    #[test]
    fn gmt_offset_follows_the_timezone_override() {
        let utc = site("", "", "5.5", "UTC");
        assert_eq!(
            serde_json::to_value(&utc.gmt_offset).unwrap(),
            serde_json::json!(0)
        );

        let west = site("", "", "0", "Etc/GMT+5");
        assert_eq!(
            serde_json::to_value(&west.gmt_offset).unwrap(),
            serde_json::json!(-5)
        );

        let east = site("", "", "0", "Etc/GMT-5");
        assert_eq!(
            serde_json::to_value(&east.gmt_offset).unwrap(),
            serde_json::json!(5)
        );

        let far_west = site("", "", "0", "Etc/GMT+12");
        assert_eq!(
            serde_json::to_value(&far_west.gmt_offset).unwrap(),
            serde_json::json!(-12)
        );

        let far_east = site("", "", "0", "Etc/GMT-14");
        assert_eq!(
            serde_json::to_value(&far_east.gmt_offset).unwrap(),
            serde_json::json!(14)
        );

        // Not a PHP timezone (`timezone_open` fails). The stored number is used
        // until a timezone database is confirmed; see QUESTIONS.md.
        let not_a_zone = site("", "", "1", "Etc/GMT+13");
        assert_eq!(
            serde_json::to_value(&not_a_zone.gmt_offset).unwrap(),
            serde_json::json!(1)
        );
        let padded = site("", "", "1", "Etc/GMT+05");
        assert_eq!(
            serde_json::to_value(&padded.gmt_offset).unwrap(),
            serde_json::json!(1)
        );

        // `wp_timezone_override_offset` returns false, so the raw string is kept.
        let stored = site("", "", "5.5", "");
        assert_eq!(
            serde_json::to_value(&stored.gmt_offset).unwrap(),
            serde_json::json!("5.5")
        );
        assert_eq!(stored.utc_offset_seconds(), 5 * 3600 + 30 * 60);
        let zero = site("", "", "0", "");
        assert_eq!(
            serde_json::to_value(&zero.gmt_offset).unwrap(),
            serde_json::json!("0")
        );
        let falsy = site("", "", " 5.5", "0");
        assert_eq!(
            serde_json::to_value(&falsy.gmt_offset).unwrap(),
            serde_json::json!(" 5.5")
        );

        let negative = site("", "", "-9.5", "America/New_York");
        assert_eq!(
            serde_json::to_value(&negative.gmt_offset).unwrap(),
            serde_json::json!(-9.5)
        );
        assert_eq!(negative.utc_offset_seconds(), -(9 * 3600 + 30 * 60));
        assert_eq!(west.utc_offset_seconds(), -5 * 3600);
    }
}
