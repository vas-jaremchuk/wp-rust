//! Post visibility, permalinks, and the `class_list` WordPress sends for posts.

use crate::caps::Capabilities;
use crate::php::{PhpValue, maybe_unserialize};
use subtle::ConstantTimeEq;

/// One term attached to a post, used for `class_list` and the term id lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostTerm {
    pub id: i64,
    pub name: String,
    pub slug: String,
}

/// Built-in type served by `WP_REST_Posts_Controller`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostKind {
    Post,
    Page,
}

impl PostKind {
    /// `post_type` column and the `type` field.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Post => "post",
            Self::Page => "page",
        }
    }

    /// REST collection base (`posts`, `pages`).
    #[must_use]
    pub fn rest_base(self) -> &'static str {
        match self {
            Self::Post => "posts",
            Self::Page => "pages",
        }
    }

    /// Pages are hierarchical. Posts are not.
    #[must_use]
    pub fn hierarchical(self) -> bool {
        matches!(self, Self::Page)
    }

    /// Only the `post` type has the sticky flag.
    #[must_use]
    pub fn supports_sticky(self) -> bool {
        matches!(self, Self::Post)
    }

    /// Only the `post` type supports `post-formats`.
    #[must_use]
    pub fn supports_formats(self) -> bool {
        matches!(self, Self::Post)
    }

    /// Category and tag taxonomies are registered for posts.
    #[must_use]
    pub fn supports_taxonomies(self) -> bool {
        matches!(self, Self::Post)
    }

    /// `page-attributes`: `menu_order` on the resource and in the query.
    #[must_use]
    pub fn supports_page_attributes(self) -> bool {
        matches!(self, Self::Page)
    }

    fn type_caps(self) -> TypeCaps {
        match self {
            Self::Post => TypeCaps::POST,
            Self::Page => TypeCaps::PAGE,
        }
    }
}

/// Primitive capabilities `map_meta_cap` consults for one post type.
#[derive(Clone, Copy)]
struct TypeCaps {
    edit: &'static str,
    edit_others: &'static str,
    edit_published: &'static str,
    edit_private: &'static str,
    delete: &'static str,
    delete_others: &'static str,
    delete_published: &'static str,
    delete_private: &'static str,
    read_private: &'static str,
}

impl TypeCaps {
    const POST: Self = Self {
        edit: "edit_posts",
        edit_others: "edit_others_posts",
        edit_published: "edit_published_posts",
        edit_private: "edit_private_posts",
        delete: "delete_posts",
        delete_others: "delete_others_posts",
        delete_published: "delete_published_posts",
        delete_private: "delete_private_posts",
        read_private: "read_private_posts",
    };

    const PAGE: Self = Self {
        edit: "edit_pages",
        edit_others: "edit_others_pages",
        edit_published: "edit_published_pages",
        edit_private: "edit_private_pages",
        delete: "delete_pages",
        delete_others: "delete_others_pages",
        delete_published: "delete_published_pages",
        delete_private: "delete_private_pages",
        read_private: "read_private_pages",
    };
}

/// `map_meta_cap` for `edit_post` on the built-in `post` type.
pub fn can_edit_post(user_id: i64, caps: &Capabilities, author: i64, status: &str) -> bool {
    can_edit(PostKind::Post, user_id, caps, author, status)
}

/// `map_meta_cap` for `edit_post` / `edit_page`.
pub fn can_edit(
    kind: PostKind,
    user_id: i64,
    caps: &Capabilities,
    author: i64,
    status: &str,
) -> bool {
    caps.allows(edit_caps(kind.type_caps(), user_id, author, status))
}

/// `map_meta_cap` for `delete_post` on the built-in `post` type.
pub fn can_delete_post(user_id: i64, caps: &Capabilities, author: i64, status: &str) -> bool {
    can_delete(PostKind::Post, user_id, caps, author, status)
}

/// `map_meta_cap` for `delete_post` / `delete_page`.
pub fn can_delete(
    kind: PostKind,
    user_id: i64,
    caps: &Capabilities,
    author: i64,
    status: &str,
) -> bool {
    caps.allows(delete_caps(kind.type_caps(), user_id, author, status))
}

/// `WP_REST_Posts_Controller::check_read_permission` for a post with no parent.
///
/// Published posts are public. Anything else needs `read_post`.
pub fn can_read_post(user_id: i64, caps: &Capabilities, author: i64, status: &str) -> bool {
    can_read(PostKind::Post, user_id, caps, author, status)
}

/// `check_read_permission` for posts and pages.
pub fn can_read(
    kind: PostKind,
    user_id: i64,
    caps: &Capabilities,
    author: i64,
    status: &str,
) -> bool {
    if status == "publish" || status == "inherit" {
        return true;
    }
    caps.allows(read_caps(kind.type_caps(), user_id, author, status))
}

/// `create_posts` for the `post` type is `edit_posts`.
pub fn can_create_posts(caps: &Capabilities) -> bool {
    can_create(PostKind::Post, caps)
}

/// `create_posts` is `edit_posts` for posts and `edit_pages` for pages.
pub fn can_create(kind: PostKind, caps: &Capabilities) -> bool {
    caps.can(kind.type_caps().edit)
}

/// Statuses other than the default (`publish`) need `edit_posts`, except
/// `private`, which `read_private_posts` also allows.
pub fn status_forbidden(status: &str, caps: &Capabilities) -> bool {
    status_forbidden_for(status, caps, PostKind::Post)
}

/// Same gate as [`status_forbidden`], using the post type's primitive caps.
pub fn status_forbidden_for(status: &str, caps: &Capabilities, kind: PostKind) -> bool {
    if status == "publish" {
        return false;
    }
    let type_caps = kind.type_caps();
    if caps.can(type_caps.edit) {
        return false;
    }
    !(status == "private" && caps.can(type_caps.read_private))
}

/// `post_password_required` for a REST request.
///
/// An empty password column is not protected. `edit` context plus `edit_post`
/// bypasses the check. Otherwise the query password must match.
pub fn content_hidden(stored_password: &str, provided: Option<&str>, edit_bypass: bool) -> bool {
    if stored_password.is_empty() || edit_bypass {
        return false;
    }
    !provided.is_some_and(|password| constant_time_eq(password, stored_password))
}

/// PHP `hash_equals`: different lengths are not equal.
pub fn constant_time_eq(left: &str, right: &str) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.as_bytes().ct_eq(right.as_bytes()).into()
}

/// `get_sample_permalink` template (`permalink_template` in `context=edit`).
///
/// `plain` is [`sample_permalink_is_plain`]. `%postname%` or `%pagename%` is
/// left in place. Page ancestors are the parent path only. An empty structure
/// is `?p=` or `?page_id=`. The static front page is [`front_page_permalink`],
/// applied by the caller before this function.
#[must_use]
pub fn sample_permalink_template(
    home: &str,
    structure: &str,
    hierarchical: bool,
    id: i64,
    date: &str,
    ancestor_slugs: &[&str],
    plain: bool,
) -> String {
    let home = home.trim_end_matches('/');
    if structure.is_empty() || plain {
        return if hierarchical {
            format!("{home}/?page_id={id}")
        } else {
            format!("{home}/?p={id}")
        };
    }
    if hierarchical {
        let mut path = String::new();
        if structure.trim_start_matches('/').starts_with("index.php") {
            path.push_str("/index.php");
        }
        for slug in ancestor_slugs {
            if slug.is_empty() {
                continue;
            }
            path.push('/');
            path.push_str(slug);
        }
        path.push_str("/%pagename%");
        if structure.ends_with('/') {
            path.push('/');
        }
        return format!("{home}{path}");
    }
    // `get_permalink( $post, true )` leaves `%postname%` and still expands dates.
    let path = expand_structure(structure, id, "%postname%", date);
    format!("{home}{path}")
}

/// `wp_force_plain_post_permalink` after `get_sample_permalink` promotes drafts.
///
/// `auto-draft`, `draft`, `pending`, and `future` are rewritten to `publish`
/// before the check, so they stay pretty. `private` is pretty only when the
/// caller can `read_post`. Other post statuses (`trash` included) are plain.
/// A sample page URL stays pretty: `_get_page_link` uses the page structure
/// whenever `$sample` is true.
#[must_use]
pub fn sample_permalink_is_plain(status: &str, can_read: bool, hierarchical: bool) -> bool {
    if hierarchical {
        return false;
    }
    match status {
        "auto-draft" | "draft" | "pending" | "future" | "publish" => false,
        "private" => !can_read,
        _ => true,
    }
}

/// Slug `get_sample_permalink( $id, $title, '' )` starts from.
///
/// The posts controller passes an empty name, so the title is sanitized. An
/// empty result falls back to the post id. The caller then runs
/// [`unique_post_slug`] with [`sample_check_status`].
#[must_use]
pub fn sample_generated_slug(title: &str, id: i64) -> String {
    let slug = crate::term::sanitize_title(title);
    if slug.is_empty() {
        id.to_string()
    } else {
        slug
    }
}

/// Status `get_sample_permalink` passes to `wp_unique_post_slug`.
///
/// Draft, pending, and future posts are checked as `publish`.
#[must_use]
pub fn sample_check_status(status: &str) -> &str {
    match status {
        "draft" | "pending" | "future" => "publish",
        other => other,
    }
}

/// `block_version`: 1 when the content contains a block delimiter.
#[must_use]
pub fn block_version(content: &str) -> i64 {
    if content.contains("<!-- wp:") { 1 } else { 0 }
}

/// `get_permalink` for a post when the structure is `/%postname%/` or empty.
///
/// Draft, pending, auto-draft, future, trash, and inherit posts use `?p=`.
/// A published post substitutes the tokens this crate knows. `%author%` and
/// `%category%` are left in place when the caller has not expanded them; the
/// fixture structure is `/%postname%/`.
pub fn post_permalink(
    home: &str,
    structure: &str,
    id: i64,
    status: &str,
    slug: &str,
    date: &str,
) -> String {
    let home = home.trim_end_matches('/');
    let plain = matches!(
        status,
        "draft" | "pending" | "auto-draft" | "future" | "trash" | "inherit"
    ) || slug.is_empty()
        || structure.is_empty();
    if plain {
        return format!("{home}/?p={id}");
    }
    let path = expand_structure(structure, id, slug, date);
    format!("{home}{path}")
}

/// Home URL when this page is the static front page (`get_page_link`).
///
/// Checked before [`page_permalink`]. `None` means the hierarchical permalink
/// should be used.
#[must_use]
pub fn front_page_permalink(
    home: &str,
    show_on_front: &str,
    page_on_front: i64,
    id: i64,
) -> Option<String> {
    if show_on_front == "page" && page_on_front > 0 && page_on_front == id {
        Some(format!("{}/", home.trim_end_matches('/')))
    } else {
        None
    }
}

/// `_get_page_link` for a page that is not the static front page.
///
/// Pretty permalinks use `get_page_uri`: ancestor slugs from the root, then
/// this page. `ancestors` does not include `slug`. An empty structure, or a
/// status `wp_force_plain_post_permalink` rejects, uses `?page_id=`. `publish`
/// is viewable. `private` stays pretty because a REST response only includes a
/// page the reader can `read_post`. An empty slug does not force the plain
/// link. The page permastruct is `root` plus `%pagename%`, not the post
/// structure, so `/blog/` in `/blog/%postname%/` is not part of the path.
/// `root` is `index.php/` when the structure uses index permalinks. A trailing
/// slash follows the post structure (`user_trailingslashit`).
pub fn page_permalink(
    home: &str,
    structure: &str,
    id: i64,
    status: &str,
    slug: &str,
    ancestors: &[&str],
) -> String {
    let home = home.trim_end_matches('/');
    // `private` is pretty here: the caller already applied `read_post`.
    let plain = !matches!(status, "publish" | "private") || structure.is_empty();
    if plain {
        return format!("{home}/?page_id={id}");
    }
    let mut path = String::new();
    // `WP_Rewrite::using_index_permalinks`: structure begins with `index.php`.
    if structure.trim_start_matches('/').starts_with("index.php") {
        path.push_str("/index.php");
    }
    for part in ancestors.iter().copied().chain(std::iter::once(slug)) {
        if part.is_empty() {
            continue;
        }
        path.push('/');
        path.push_str(part);
    }
    if structure.ends_with('/') {
        path.push('/');
    }
    format!("{home}{path}")
}

/// Whether a stored post password hides the body on this request.
///
/// `get_post_class` adds `post-password-required` while the body is hidden,
/// and `post-password-protected` once the password has been accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostPassword {
    Open,
    Required,
    Known,
}

/// `get_post_class` for a post on a REST request (not the home query).
///
/// Sticky classes are only added on the home query or in wp-admin, so a REST
/// response does not include `sticky` or `status-sticky`.
#[allow(clippy::too_many_arguments)]
pub fn post_class_list(
    id: i64,
    post_type: &str,
    status: &str,
    format: &str,
    supports_formats: bool,
    password: PostPassword,
    has_thumbnail: bool,
    categories: &[PostTerm],
    tags: &[PostTerm],
) -> Vec<String> {
    let format = if format.is_empty() {
        "standard"
    } else {
        format
    };
    let mut classes = vec![
        format!("post-{id}"),
        post_type.to_string(),
        format!("type-{post_type}"),
        format!("status-{status}"),
    ];
    if supports_formats {
        classes.push(format!("format-{format}"));
    }
    match password {
        PostPassword::Required => classes.push("post-password-required".to_string()),
        PostPassword::Known => classes.push("post-password-protected".to_string()),
        PostPassword::Open => {}
    }
    // `current_theme_supports( 'post-thumbnails' )` is not known without a theme.
    // The fixture theme supports thumbnails, so a set thumbnail adds the class
    // unless the password is still required.
    if has_thumbnail && password != PostPassword::Required {
        classes.push("has-post-thumbnail".to_string());
    }
    classes.push("hentry".to_string());
    for term in sorted_terms(categories) {
        classes.push(format!("category-{}", html_class(&term.slug, term.id)));
    }
    for term in sorted_terms(tags) {
        classes.push(format!("tag-{}", html_class(&term.slug, term.id)));
    }
    classes
}

/// Integer ids from the `sticky_posts` option. Unknown shapes yield an empty list.
pub fn sticky_ids(raw: Option<&str>) -> Vec<i64> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    let PhpValue::Array(items) = maybe_unserialize(raw.as_bytes()) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|(_, value)| php_i64(value))
        .collect()
}

/// `YYYY-MM-DD HH:MM:SS` to the REST `YYYY-MM-DDTHH:MM:SS` form.
///
/// A zero date is [`None`] (`prepare_date_response` returns null for GMT zeros;
/// the fixture dates are real timestamps).
pub fn mysql_to_rfc3339(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value.starts_with("0000-00-00") {
        return None;
    }
    let mut formatted = value.to_string();
    if formatted.len() >= 11 && formatted.as_bytes().get(10) == Some(&b' ') {
        formatted.replace_range(10..11, "T");
    }
    Some(formatted)
}

/// MySQL `post_date` bound for a REST `date-time` value.
///
/// `rest_parse_date` accepts the WordPress `date-time` pattern. `WP_Date_Query`
/// then parses it with `date_create` in the site timezone: a value with no zone
/// keeps its clock time, and `Z` or a numeric offset is shifted into
/// `site_offset_seconds` (seconds east of UTC). Impossible days overflow the
/// way PHP's parser does (`2024-02-31` is 2 March in a leap year).
pub fn rfc3339_to_site_local(value: &str, site_offset_seconds: i32) -> Option<String> {
    let parsed = parse_rfc3339(value)?;
    // A missing zone is already site-local, so the shift is zero. The conversion
    // still runs so an impossible day overflows (`2024-02-31` → 2 March).
    let delta = match parsed.zone_seconds {
        Some(zone) => i64::from(site_offset_seconds) - i64::from(zone),
        None => 0,
    };
    let shifted = shift_civil(&parsed, delta);
    Some(format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        shifted.year, shifted.month, shifted.day, shifted.hour, shifted.minute, shifted.second
    ))
}

struct CivilTime {
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
    zone_seconds: Option<i32>,
}

fn parse_rfc3339(value: &str) -> Option<CivilTime> {
    let bytes = value.as_bytes();
    if bytes.len() < 19 {
        return None;
    }
    let separator = bytes.get(10).copied()?;
    if separator != b'T' && separator != b't' && separator != b' ' {
        return None;
    }
    if !is_date(&value[..10]) || !is_time(&value[11..19]) {
        return None;
    }
    let year: i32 = value[..4].parse().ok()?;
    let month: u32 = value[5..7].parse().ok()?;
    let day: u32 = value[8..10].parse().ok()?;
    let hour: u32 = value[11..13].parse().ok()?;
    let minute: u32 = value[14..16].parse().ok()?;
    let second: u32 = value[17..19].parse().ok()?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let zone_seconds = parse_zone(&value[19..])?;
    Some(CivilTime {
        year,
        month,
        day,
        hour,
        minute,
        second,
        zone_seconds,
    })
}

/// `None` when the suffix is not a WordPress `date-time` zone.
/// `Some(None)` when the clock is zone-less (site local).
fn parse_zone(rest: &str) -> Option<Option<i32>> {
    let mut rest = rest;
    if let Some(fraction) = rest.strip_prefix('.') {
        let digits = fraction
            .find(|ch: char| !ch.is_ascii_digit())
            .unwrap_or(fraction.len());
        if digits == 0 {
            return None;
        }
        rest = &fraction[digits..];
    }
    if rest.is_empty() {
        return Some(None);
    }
    if rest == "Z" {
        return Some(Some(0));
    }
    let (sign, offset) = if let Some(offset) = rest.strip_prefix('+') {
        (1, offset)
    } else {
        let offset = rest.strip_prefix('-')?;
        (-1, offset)
    };
    let (hours, minutes) = if let Some((hours, minutes)) = offset.split_once(':') {
        if hours.len() != 2 || minutes.len() != 2 {
            return None;
        }
        (hours, minutes)
    } else if offset.len() == 2 {
        (offset, "00")
    } else {
        return None;
    };
    if !hours.bytes().all(|byte| byte.is_ascii_digit())
        || !minutes.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let hours: i32 = hours.parse().ok()?;
    let minutes: i32 = minutes.parse().ok()?;
    if hours > 23 || minutes > 59 {
        return None;
    }
    Some(Some(sign * (hours * 3600 + minutes * 60)))
}

fn shift_civil(civil: &CivilTime, delta_seconds: i64) -> CivilTime {
    let unix = unix_from_lenient(civil) + delta_seconds;
    let (year, month, day, hour, minute, second) = civil_from_unix(unix);
    CivilTime {
        year,
        month,
        day,
        hour,
        minute,
        second,
        zone_seconds: None,
    }
}

fn unix_from_lenient(civil: &CivilTime) -> i64 {
    let days = days_from_civil(civil.year, civil.month, 1) + i64::from(civil.day) - 1;
    days * 86_400
        + i64::from(civil.hour) * 3600
        + i64::from(civil.minute) * 60
        + i64::from(civil.second)
}

fn civil_from_unix(unix: i64) -> (i32, u32, u32, u32, u32, u32) {
    let days = unix.div_euclid(86_400);
    let mut time = unix.rem_euclid(86_400) as u32;
    let hour = time / 3600;
    time %= 3600;
    let minute = time / 60;
    let second = time % 60;
    let (year, month, day) = civil_from_days(days);
    (year, month, day, hour, minute, second)
}

/// Days since the Unix epoch. `month` is 1-12 and `day` is valid for that month.
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let year = i64::from(year) - i64::from(u8::from(month <= 2));
    let era = year.div_euclid(400);
    let year_of_era = (year - era * 400) as u64;
    let month_prime = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * u64::from(month_prime) + 2) / 5 + u64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146097 + day_of_era as i64 - 719468
}

fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let day_of_era = (z - era * 146097) as u64;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146096) / 365;
    let mut year = year_of_era as i64 + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    if month <= 2 {
        year += 1;
    }
    (year as i32, month as u32, day as u32)
}

fn edit_caps(caps: TypeCaps, user_id: i64, author: i64, status: &str) -> Vec<&'static str> {
    if author != 0 && user_id == author {
        if status == "publish" || status == "future" {
            vec![caps.edit_published]
        } else {
            vec![caps.edit]
        }
    } else if status == "publish" || status == "future" {
        vec![caps.edit_others, caps.edit_published]
    } else if status == "private" {
        vec![caps.edit_others, caps.edit_private]
    } else {
        vec![caps.edit_others]
    }
}

fn delete_caps(caps: TypeCaps, user_id: i64, author: i64, status: &str) -> Vec<&'static str> {
    if author != 0 && user_id == author {
        if status == "publish" || status == "future" {
            vec![caps.delete_published]
        } else {
            vec![caps.delete]
        }
    } else if status == "publish" || status == "future" {
        vec![caps.delete_others, caps.delete_published]
    } else if status == "private" {
        vec![caps.delete_others, caps.delete_private]
    } else {
        vec![caps.delete_others]
    }
}

fn read_caps(caps: TypeCaps, user_id: i64, author: i64, status: &str) -> Vec<&'static str> {
    if author != 0 && user_id == author {
        vec!["read"]
    } else if status == "private" {
        vec![caps.read_private]
    } else {
        edit_caps(caps, user_id, author, status)
    }
}

fn expand_structure(structure: &str, id: i64, slug: &str, date: &str) -> String {
    let (year, month, day, hour, minute, second) = date_parts(date);
    let mut path = structure.to_string();
    let replacements = [
        ("%year%", year),
        ("%monthnum%", month),
        ("%day%", day),
        ("%hour%", hour),
        ("%minute%", minute),
        ("%second%", second),
        ("%post_id%", id.to_string()),
        ("%postname%", slug.to_string()),
        ("%pagename%", slug.to_string()),
    ];
    for (token, value) in replacements {
        path = path.replace(token, &value);
    }
    if path.starts_with('/') {
        path
    } else {
        format!("/{path}")
    }
}

fn date_parts(date: &str) -> (String, String, String, String, String, String) {
    let bytes = date.as_bytes();
    let take = |start: usize, end: usize, fallback: &str| {
        if bytes.len() >= end {
            date[start..end].to_string()
        } else {
            fallback.to_string()
        }
    };
    (
        take(0, 4, "0000"),
        take(5, 7, "00"),
        take(8, 10, "00"),
        take(11, 13, "00"),
        take(14, 16, "00"),
        take(17, 19, "00"),
    )
}

fn sorted_terms(terms: &[PostTerm]) -> Vec<&PostTerm> {
    let mut terms: Vec<&PostTerm> = terms.iter().collect();
    terms.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then(left.slug.cmp(&right.slug))
            .then(left.id.cmp(&right.id))
    });
    terms
}

fn html_class(slug: &str, id: i64) -> String {
    let mut class = String::new();
    for ch in slug.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            class.push(ch);
        }
    }
    // `sanitize_html_class` then `is_numeric`, or a class that is only dashes.
    let digits = class.strip_prefix('-').unwrap_or(class.as_str());
    let numeric = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
    if class.trim_matches('-').is_empty() || numeric {
        id.to_string()
    } else {
        class
    }
}

fn php_i64(value: &PhpValue) -> Option<i64> {
    match value {
        PhpValue::Int(value) => Some(*value),
        PhpValue::String(bytes) => std::str::from_utf8(bytes).ok()?.parse().ok(),
        PhpValue::Bool(true) => Some(1),
        PhpValue::Bool(false) => Some(0),
        _ => None,
    }
}

fn is_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[8..].iter().all(u8::is_ascii_digit)
}

fn is_time(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 8
        && bytes[2] == b':'
        && bytes[5] == b':'
        && bytes[..2].iter().all(u8::is_ascii_digit)
        && bytes[3..5].iter().all(u8::is_ascii_digit)
        && bytes[6..].iter().all(u8::is_ascii_digit)
}

/// Feed names `WP_Rewrite` registers. `embed` is rejected beside them.
const FEED_SLUGS: &[&str] = &["feed", "rdf", "rss", "rss2", "atom"];

/// `wp_unique_post_slug` for the built-in `post` and `page` types.
///
/// `taken` is true when another row already uses that slug under the caller's
/// post type, parent, and id filter. Draft, pending, auto-draft, and revision
/// slugs are returned unchanged. The first candidate is also rejected when it
/// is `embed`, a feed name, a hierarchical `page`+digits slug, or a flat
/// numeric slug that would occupy a date archive. Later `-2`, `-3`, … suffixes
/// are checked with `taken` only, matching the WordPress loop.
pub fn unique_post_slug(
    slug: &str,
    status: &str,
    post_type: &str,
    hierarchical: bool,
    permalink_structure: &str,
    current_slug: Option<&str>,
    mut taken: impl FnMut(&str) -> bool,
) -> String {
    if matches!(status, "draft" | "pending" | "auto-draft")
        || (status == "inherit" && post_type == "revision")
    {
        return slug.to_string();
    }
    let bad = bad_slug(
        slug,
        hierarchical,
        permalink_structure,
        post_type,
        current_slug,
    );
    if !taken(slug) && !bad {
        return slug.to_string();
    }
    let mut suffix = 2u32;
    loop {
        let width = suffix.to_string().len();
        let room = 200usize.saturating_sub(width.saturating_add(1));
        let alt = format!("{}-{suffix}", truncate_post_slug(slug, room));
        if !taken(&alt) || suffix == 10_000 {
            return alt;
        }
        suffix += 1;
    }
}

/// `_truncate_post_slug`. Byte length, then trailing dashes are removed.
///
/// Percent-encoded slugs are not re-encoded. Fixture slugs are ASCII. See
/// `reference/spec/QUESTIONS.md`.
#[must_use]
pub fn truncate_post_slug(slug: &str, length: usize) -> String {
    let cut = if slug.len() > length {
        let mut end = length.min(slug.len());
        while !slug.is_char_boundary(end) && end > 0 {
            end -= 1;
        }
        &slug[..end]
    } else {
        slug
    };
    cut.trim_end_matches('-').to_string()
}

/// `wp_add_trashed_suffix_to_post_name_for_post` without the meta write.
#[must_use]
pub fn trashed_post_name(slug: &str) -> String {
    if slug.ends_with("__trashed") {
        slug.to_string()
    } else {
        format!("{}__trashed", truncate_post_slug(slug, 191))
    }
}

/// `normalize_whitespace` for the revision field comparison.
#[must_use]
pub fn normalize_whitespace(value: &str) -> String {
    let trimmed =
        value.trim_matches(|ch: char| matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{000b}' | '\0'));
    let mut newlines = String::new();
    let mut pending_newline = false;
    for ch in trimmed.chars() {
        let ch = if ch == '\r' { '\n' } else { ch };
        if ch == '\n' {
            if !pending_newline {
                newlines.push('\n');
                pending_newline = true;
            }
        } else {
            pending_newline = false;
            newlines.push(ch);
        }
    }
    let mut spaced = String::new();
    let mut pending_space = false;
    for ch in newlines.chars() {
        if ch == ' ' || ch == '\t' {
            if !pending_space {
                spaced.push(' ');
                pending_space = true;
            }
        } else {
            pending_space = false;
            spaced.push(ch);
        }
    }
    spaced
}

/// True when title, content, or excerpt differ from the latest revision.
///
/// No stored revision means the post has changed: WordPress always writes the
/// first one.
#[must_use]
pub fn revision_fields_changed(
    latest: Option<(&str, &str, &str)>,
    title: &str,
    content: &str,
    excerpt: &str,
) -> bool {
    let Some((old_title, old_content, old_excerpt)) = latest else {
        return true;
    };
    normalize_whitespace(old_title) != normalize_whitespace(title)
        || normalize_whitespace(old_content) != normalize_whitespace(content)
        || normalize_whitespace(old_excerpt) != normalize_whitespace(excerpt)
}

/// `get_default_comment_status` for posts, pages, and revisions.
///
/// Pages are closed. Posts use `default_comment_status` or
/// `default_ping_status`. Anything else (including `revision`) is closed.
#[must_use]
pub fn default_discussion_status(
    post_type: &str,
    ping: bool,
    comment_option: &str,
    ping_option: &str,
) -> String {
    if post_type == "page" {
        return "closed".into();
    }
    if post_type == "post" {
        let option = if ping { ping_option } else { comment_option };
        if option.is_empty() {
            "closed".into()
        } else {
            option.to_string()
        }
    } else {
        "closed".into()
    }
}

/// Statuses whose GMT date stays `0000-00-00 00:00:00` until publish.
#[must_use]
pub fn date_floats(status: &str) -> bool {
    matches!(status, "draft" | "pending" | "auto-draft")
}

/// `rest_get_date_with_gmt`: `(site local, UTC)` MySQL datetimes.
///
/// A value with `Z` or a numeric offset is an absolute instant, shifted by
/// `site_offset_seconds`. A zone-less `date` is site-local clock time. A
/// zone-less `date_gmt` (`is_utc`) is a UTC clock time. The fixture PHP
/// timezone is UTC, which matches that reading of a zone-less string.
pub fn rest_post_dates(
    value: &str,
    is_utc: bool,
    site_offset_seconds: i32,
) -> Option<(String, String)> {
    if is_utc && !rest_has_timezone(value) {
        let gmt = rfc3339_to_site_local(value, 0)?;
        let local = shift_mysql(&gmt, site_offset_seconds)?;
        return Some((local, gmt));
    }
    let local = rfc3339_to_site_local(value, site_offset_seconds)?;
    let gmt = shift_mysql(&local, -site_offset_seconds)?;
    Some((local, gmt))
}

/// `get_gmt_from_date` for a site-local MySQL datetime.
///
/// `site_offset_seconds` is seconds east of UTC, the same clock
/// [`rest_post_dates`] uses.
#[must_use]
pub fn site_local_to_gmt(local: &str, site_offset_seconds: i32) -> Option<String> {
    shift_mysql(local, -site_offset_seconds)
}

/// MySQL datetime for a Unix timestamp, UTC clock.
#[must_use]
pub fn format_mysql_timestamp(unix: i64) -> String {
    let (year, month, day, hour, minute, second) = civil_from_unix(unix);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}")
}

/// `strtotime` of a MySQL datetime treated as a UTC clock.
#[must_use]
pub fn mysql_unix(value: &str) -> Option<i64> {
    let civil = parse_mysql(value)?;
    Some(unix_from_lenient(&civil))
}

/// Publish more than a minute ahead becomes `future`, and the reverse.
#[must_use]
pub fn adjust_publish_status(status: &str, date_gmt: &str, now_unix: i64) -> String {
    let Some(when) = mysql_unix(date_gmt) else {
        return status.to_string();
    };
    let delta = when.saturating_sub(now_unix);
    if status == "publish" && delta >= 60 {
        "future".to_string()
    } else if status == "future" && delta < 60 {
        "publish".to_string()
    } else {
        status.to_string()
    }
}

fn bad_slug(
    slug: &str,
    hierarchical: bool,
    permalink_structure: &str,
    post_type: &str,
    current_slug: Option<&str>,
) -> bool {
    if FEED_SLUGS.contains(&slug) || slug == "embed" {
        return true;
    }
    if hierarchical {
        return hierarchical_slug_conflicts(slug);
    }
    post_type == "post"
        && current_slug != Some(slug)
        && conflicts_with_date_archive(slug, permalink_structure)
}

/// `(page)?\d+` with the default pagination base `page`.
fn hierarchical_slug_conflicts(slug: &str) -> bool {
    let digits = slug.strip_prefix("page").unwrap_or(slug);
    !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
}

fn conflicts_with_date_archive(slug: &str, structure: &str) -> bool {
    if slug.is_empty() || !slug.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let Ok(slug_num) = slug.parse::<i64>() else {
        return false;
    };
    if slug_num == 0 {
        return false;
    }
    let parts: Vec<&str> = structure
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    let Some(index) = parts.iter().position(|part| *part == "%postname%") else {
        return false;
    };
    if index == 0 {
        return true;
    }
    match parts[index - 1] {
        "%year%" => slug_num < 13,
        "%monthnum%" => slug_num < 32,
        _ => false,
    }
}

fn rest_has_timezone(value: &str) -> bool {
    if value.ends_with('Z') {
        return true;
    }
    let bytes = value.as_bytes();
    let offset = |sign_at: usize, colon: bool| -> bool {
        let Some(sign) = bytes.get(sign_at).copied() else {
            return false;
        };
        if sign != b'+' && sign != b'-' {
            return false;
        }
        let hour = &bytes[sign_at + 1..sign_at + 3];
        if hour.len() != 2 || !hour.iter().all(u8::is_ascii_digit) {
            return false;
        }
        if !colon {
            return sign_at + 3 == bytes.len();
        }
        bytes.get(sign_at + 3) == Some(&b':')
            && bytes
                .get(sign_at + 4..sign_at + 6)
                .is_some_and(|minutes| minutes.iter().all(u8::is_ascii_digit))
            && sign_at + 6 == bytes.len()
    };
    bytes
        .len()
        .checked_sub(3)
        .is_some_and(|sign_at| offset(sign_at, false))
        || bytes
            .len()
            .checked_sub(6)
            .is_some_and(|sign_at| offset(sign_at, true))
}

fn shift_mysql(value: &str, delta_seconds: i32) -> Option<String> {
    let civil = parse_mysql(value)?;
    let unix = unix_from_lenient(&civil).saturating_add(i64::from(delta_seconds));
    Some(format_mysql_timestamp(unix))
}

fn parse_mysql(value: &str) -> Option<CivilTime> {
    if value.len() < 19 || value.as_bytes().get(10) != Some(&b' ') {
        return None;
    }
    let formatted = format!("{}T{}", &value[..10], &value[11..19]);
    parse_rfc3339(&formatted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor() -> Capabilities {
        Capabilities::from_stored(
            br#"a:1:{s:6:"editor";b:1;}"#,
            br#"a:1:{s:6:"editor";a:2:{s:4:"name";s:6:"Editor";s:12:"capabilities";a:8:{s:10:"edit_posts";b:1;s:17:"edit_others_posts";b:1;s:20:"edit_published_posts";b:1;s:18:"edit_private_posts";b:1;s:12:"delete_posts";b:1;s:19:"delete_others_posts";b:1;s:22:"delete_published_posts";b:1;s:20:"delete_private_posts";b:1;}}}"#,
        )
    }

    #[test]
    fn sample_permalinks_leave_the_name_token() {
        assert!(!sample_permalink_is_plain("draft", false, false));
        assert!(!sample_permalink_is_plain("publish", false, false));
        assert!(sample_permalink_is_plain("private", false, false));
        assert!(!sample_permalink_is_plain("private", true, false));
        assert!(sample_permalink_is_plain("trash", true, false));
        assert!(!sample_permalink_is_plain("trash", true, true));
        assert_eq!(
            sample_permalink_template(
                "http://wp.test",
                "/%postname%/",
                false,
                1,
                "2024-01-15 12:00:00",
                &[],
                false,
            ),
            "http://wp.test/%postname%/"
        );
        assert_eq!(
            sample_permalink_template(
                "http://wp.test",
                "/%postname%/",
                true,
                27,
                "2024-03-02 12:00:00",
                &["handbook"],
                false,
            ),
            "http://wp.test/handbook/%pagename%/"
        );
        assert_eq!(
            sample_permalink_template("http://wp.test", "", false, 24, "", &[], false),
            "http://wp.test/?p=24"
        );
        assert_eq!(
            sample_permalink_template(
                "http://wp.test",
                "/%postname%/",
                false,
                9,
                "2024-01-15 12:00:00",
                &[],
                true,
            ),
            "http://wp.test/?p=9"
        );
        assert_eq!(
            sample_permalink_template(
                "http://wp.test",
                "/%postname%/",
                true,
                27,
                "2024-03-02 12:00:00",
                &["handbook"],
                true,
            ),
            "http://wp.test/?page_id=27"
        );
        assert_eq!(
            sample_generated_slug("Post 01 sticky lighthouse", 1),
            "post-01-sticky-lighthouse"
        );
        assert_eq!(sample_generated_slug("...", 4), "4");
        assert_eq!(sample_check_status("draft"), "publish");
        assert_eq!(sample_check_status("publish"), "publish");
        assert_eq!(
            unique_post_slug(
                "post-01",
                "publish",
                "post",
                false,
                "/%postname%/",
                Some("post-01-2"),
                |candidate| candidate == "post-01",
            ),
            "post-01-2"
        );
        assert_eq!(block_version("<!-- wp:paragraph -->"), 1);
        assert_eq!(block_version("Fixture body"), 0);
    }

    #[test]
    fn anonymous_reads_published_posts_only() {
        let caps = Capabilities::anonymous();
        assert!(can_read_post(0, &caps, 1, "publish"));
        assert!(!can_read_post(0, &caps, 1, "draft"));
        assert!(!can_read_post(0, &caps, 1, "private"));
        assert!(!can_edit_post(0, &caps, 1, "publish"));
        assert!(!can_delete_post(0, &caps, 1, "publish"));
        assert!(!can_create_posts(&caps));
        assert!(status_forbidden("draft", &caps));
        assert!(!status_forbidden("publish", &caps));
    }

    #[test]
    fn editor_can_edit_and_delete_someone_elses_draft() {
        let caps = editor();
        assert!(can_read_post(3, &caps, 1, "draft"));
        assert!(can_edit_post(3, &caps, 1, "draft"));
        assert!(can_delete_post(3, &caps, 1, "draft"));
        assert!(can_edit_post(3, &caps, 1, "publish"));
        assert!(can_create_posts(&caps));
        assert!(!status_forbidden("draft", &caps));
    }

    #[test]
    fn permalinks_follow_status_and_structure() {
        assert_eq!(
            post_permalink(
                "http://wp.test",
                "/%postname%/",
                1,
                "publish",
                "post-01",
                "2024-01-15 12:00:00"
            ),
            "http://wp.test/post-01/"
        );
        assert_eq!(
            post_permalink(
                "http://wp.test/",
                "/%postname%/",
                25,
                "draft",
                "post-25",
                "2024-02-08 12:00:00"
            ),
            "http://wp.test/?p=25"
        );
        assert_eq!(
            post_permalink("http://wp.test", "", 4, "publish", "post-04", ""),
            "http://wp.test/?p=4"
        );
        assert_eq!(
            post_permalink(
                "http://wp.test",
                "/%postname%/",
                4,
                "trash",
                "post-04__trashed",
                "2024-01-18 12:00:00"
            ),
            "http://wp.test/?p=4"
        );
    }

    #[test]
    fn page_permalinks_are_hierarchical() {
        assert_eq!(
            page_permalink(
                "http://wp.test",
                "/%postname%/",
                28,
                "publish",
                "about",
                &[]
            ),
            "http://wp.test/about/"
        );
        assert_eq!(
            page_permalink(
                "http://wp.test/",
                "/%postname%/",
                27,
                "publish",
                "installation",
                &["handbook"]
            ),
            "http://wp.test/handbook/installation/"
        );
        assert_eq!(
            page_permalink(
                "http://wp.test",
                "/blog/%postname%/",
                27,
                "publish",
                "installation",
                &["handbook"]
            ),
            "http://wp.test/handbook/installation/"
        );
        assert_eq!(
            page_permalink(
                "http://wp.test",
                "/%postname%",
                27,
                "publish",
                "installation",
                &["handbook"]
            ),
            "http://wp.test/handbook/installation"
        );
        assert_eq!(
            page_permalink("http://wp.test", "/%postname%/", 30, "draft", "draft", &[]),
            "http://wp.test/?page_id=30"
        );
        assert_eq!(
            page_permalink(
                "http://wp.test",
                "/%postname%/",
                32,
                "trash",
                "trashed",
                &[]
            ),
            "http://wp.test/?page_id=32"
        );
        assert_eq!(
            page_permalink(
                "http://wp.test",
                "/%postname%/",
                33,
                "inherit",
                "child",
                &["handbook"]
            ),
            "http://wp.test/?page_id=33"
        );
        assert_eq!(
            page_permalink(
                "http://wp.test",
                "/%postname%/",
                31,
                "private",
                "secret",
                &[]
            ),
            "http://wp.test/secret/"
        );
        assert_eq!(
            page_permalink("http://wp.test", "", 26, "publish", "handbook", &[]),
            "http://wp.test/?page_id=26"
        );
        assert_eq!(
            page_permalink("http://wp.test", "/%postname%/", 34, "publish", "", &[]),
            "http://wp.test/"
        );
        assert_eq!(
            page_permalink("http://wp.test", "/%postname%", 34, "publish", "", &[]),
            "http://wp.test"
        );
        assert_eq!(
            page_permalink(
                "http://wp.test",
                "/%postname%/",
                34,
                "publish",
                "",
                &["handbook"]
            ),
            "http://wp.test/handbook/"
        );
        assert_eq!(
            page_permalink(
                "http://wp.test",
                "/index.php/%postname%/",
                27,
                "publish",
                "installation",
                &["handbook"]
            ),
            "http://wp.test/index.php/handbook/installation/"
        );
        assert_eq!(
            front_page_permalink("http://wp.test", "page", 28, 28).as_deref(),
            Some("http://wp.test/")
        );
        assert_eq!(
            front_page_permalink("http://wp.test/", "posts", 28, 28),
            None
        );
        assert_eq!(front_page_permalink("http://wp.test", "page", 0, 28), None);
    }

    #[test]
    fn page_caps_are_not_post_caps() {
        let pages = Capabilities::from_stored(br#"a:1:{s:10:"edit_pages";b:1;}"#, b"a:0:{}");
        assert!(can_create(PostKind::Page, &pages));
        assert!(!can_create(PostKind::Post, &pages));
        assert!(!status_forbidden_for("draft", &pages, PostKind::Page));
        assert!(status_forbidden_for("draft", &pages, PostKind::Post));
        assert!(can_edit(PostKind::Page, 2, &pages, 2, "draft"));
        assert!(!can_edit(PostKind::Page, 2, &pages, 1, "publish"));
        assert!(can_read(PostKind::Page, 0, &pages, 1, "publish"));
        assert!(!can_read(PostKind::Page, 0, &pages, 1, "private"));
    }

    #[test]
    fn class_list_matches_the_fixture_shape() {
        let categories = [PostTerm {
            id: 2,
            name: "News".into(),
            slug: "news".into(),
        }];
        let tags = [PostTerm {
            id: 5,
            name: "Rust".into(),
            slug: "rust".into(),
        }];
        assert_eq!(
            post_class_list(
                1,
                "post",
                "publish",
                "standard",
                true,
                PostPassword::Open,
                true,
                &categories,
                &tags
            ),
            [
                "post-1",
                "post",
                "type-post",
                "status-publish",
                "format-standard",
                "has-post-thumbnail",
                "hentry",
                "category-news",
                "tag-rust"
            ]
        );
    }

    #[test]
    fn password_gate_and_sticky_option() {
        assert!(!content_hidden("", None, false));
        assert!(content_hidden("secret", None, false));
        assert!(!content_hidden("secret", Some("secret"), false));
        assert!(content_hidden("secret", Some("nope"), false));
        assert!(!content_hidden("secret", None, true));
        assert_eq!(sticky_ids(Some("a:1:{i:0;i:1;}")), vec![1]);
        assert!(sticky_ids(Some("not-php")).is_empty());
    }

    #[test]
    fn dates_match_the_rest_shape() {
        assert_eq!(
            mysql_to_rfc3339("2024-01-15 12:00:00").as_deref(),
            Some("2024-01-15T12:00:00")
        );
        assert_eq!(mysql_to_rfc3339("0000-00-00 00:00:00"), None);
        assert_eq!(
            rfc3339_to_site_local("2024-01-20T00:00:00", 0).as_deref(),
            Some("2024-01-20 00:00:00")
        );
        assert_eq!(
            rfc3339_to_site_local("2024-01-20T00:00:00Z", 0).as_deref(),
            Some("2024-01-20 00:00:00")
        );
        assert_eq!(
            rfc3339_to_site_local("2024-01-20T00:00:00", 5 * 3600).as_deref(),
            Some("2024-01-20 00:00:00")
        );
        assert_eq!(
            rfc3339_to_site_local("2024-01-20T05:00:00+05:00", 0).as_deref(),
            Some("2024-01-20 00:00:00")
        );
        assert_eq!(
            rfc3339_to_site_local("2024-01-20T00:00:00Z", 5 * 3600).as_deref(),
            Some("2024-01-20 05:00:00")
        );
        assert_eq!(
            rfc3339_to_site_local("2024-01-01T02:00:00+05:00", 0).as_deref(),
            Some("2023-12-31 21:00:00")
        );
        assert_eq!(
            rfc3339_to_site_local("2024-02-29T12:00:00", 0).as_deref(),
            Some("2024-02-29 12:00:00")
        );
        assert_eq!(
            rfc3339_to_site_local("2024-02-31T00:00:00", 0).as_deref(),
            Some("2024-03-02 00:00:00")
        );
        assert_eq!(rfc3339_to_site_local("yesterday", 0), None);
        assert_eq!(rfc3339_to_site_local("2024-01-20", 0), None);
        assert_eq!(rfc3339_to_site_local("2024-01-20T00:00:00z", 0), None);
        assert_eq!(rfc3339_to_site_local("2024-01-20T00:00:00+0500", 0), None);
        assert_eq!(rfc3339_to_site_local("2024-13-01T00:00:00", 0), None);
        assert_eq!(rfc3339_to_site_local("2024-01-20T99:00:00", 0), None);
    }

    #[test]
    fn password_classes_follow_get_post_class() {
        let required = post_class_list(
            4,
            "post",
            "publish",
            "standard",
            true,
            PostPassword::Required,
            true,
            &[],
            &[],
        );
        assert!(required.contains(&"post-password-required".to_string()));
        assert!(!required.iter().any(|class| class == "has-post-thumbnail"));
        assert!(
            !required
                .iter()
                .any(|class| class == "post-password-protected")
        );

        let known = post_class_list(
            4,
            "post",
            "publish",
            "standard",
            true,
            PostPassword::Known,
            true,
            &[],
            &[],
        );
        assert!(known.contains(&"post-password-protected".to_string()));
        assert!(known.contains(&"has-post-thumbnail".to_string()));

        let categories = [PostTerm {
            id: 9,
            name: "Numbers".into(),
            slug: "12".into(),
        }];
        let classes = post_class_list(
            4,
            "post",
            "publish",
            "standard",
            true,
            PostPassword::Open,
            false,
            &categories,
            &[],
        );
        assert!(classes.iter().any(|class| class == "category-9"));

        assert_eq!(
            post_class_list(
                28,
                "page",
                "publish",
                "standard",
                false,
                PostPassword::Open,
                false,
                &[],
                &[]
            ),
            ["post-28", "page", "type-page", "status-publish", "hentry"]
        );
    }

    #[test]
    fn unique_slugs_follow_wordpress_suffixes() {
        let structure = "/%postname%/";
        let free = |candidate: &str| {
            unique_post_slug(candidate, "publish", "post", false, structure, None, |_| {
                false
            })
        };
        assert_eq!(free("created-lighthouse"), "created-lighthouse");
        assert_eq!(free("embed"), "embed-2");
        assert_eq!(free("feed"), "feed-2");
        assert_eq!(free("2024"), "2024-2");
        assert_eq!(free("0"), "0");

        let taken = |candidate: &str| {
            unique_post_slug(
                candidate,
                "publish",
                "post",
                false,
                structure,
                None,
                |slug| slug == "post-01" || slug == "post-01-2",
            )
        };
        assert_eq!(taken("post-01"), "post-01-3");
        assert_eq!(
            unique_post_slug(
                "queued-draft",
                "draft",
                "post",
                false,
                structure,
                None,
                |_| true
            ),
            "queued-draft"
        );

        let page = |candidate: &str| {
            unique_post_slug(candidate, "publish", "page", true, structure, None, |_| {
                false
            })
        };
        assert_eq!(page("2"), "2-2");
        assert_eq!(page("page2"), "page2-2");
        assert_eq!(page("chapter"), "chapter");
        assert_eq!(
            unique_post_slug(
                "post-01",
                "publish",
                "post",
                false,
                structure,
                Some("post-01"),
                |_| false
            ),
            "post-01"
        );
    }

    #[test]
    fn trash_suffix_and_revision_compare_match_wordpress() {
        assert_eq!(trashed_post_name("post-04"), "post-04__trashed");
        assert_eq!(trashed_post_name("post-04__trashed"), "post-04__trashed");
        assert!(revision_fields_changed(None, "T", "C", "E"));
        assert!(!revision_fields_changed(
            Some(("T", "C\r\n", "E  ")),
            "T",
            "C\n",
            "E"
        ));
        assert!(revision_fields_changed(
            Some(("T", "C", "E")),
            "T",
            "C edited",
            "E"
        ));
    }

    #[test]
    fn rest_dates_and_publish_window_follow_wordpress() {
        assert_eq!(
            rest_post_dates("2024-06-01T15:04:05", false, 0).unwrap(),
            (
                "2024-06-01 15:04:05".to_string(),
                "2024-06-01 15:04:05".to_string()
            )
        );
        assert_eq!(
            rest_post_dates("2024-06-01T15:04:05Z", false, 2 * 3600).unwrap(),
            (
                "2024-06-01 17:04:05".to_string(),
                "2024-06-01 15:04:05".to_string()
            )
        );
        assert_eq!(
            rest_post_dates("2024-06-01T12:00:00", true, 2 * 3600).unwrap(),
            (
                "2024-06-01 14:00:00".to_string(),
                "2024-06-01 12:00:00".to_string()
            )
        );
        assert_eq!(
            site_local_to_gmt("2024-06-01 14:00:00", 2 * 3600).unwrap(),
            "2024-06-01 12:00:00"
        );
        let now = mysql_unix("2024-06-01 15:04:05").unwrap();
        assert_eq!(
            adjust_publish_status("publish", "2024-06-01 15:06:05", now),
            "future"
        );
        assert_eq!(
            adjust_publish_status("publish", "2024-06-01 15:04:30", now),
            "publish"
        );
        assert_eq!(
            default_discussion_status("post", false, "open", "closed"),
            "open"
        );
        assert_eq!(
            default_discussion_status("post", true, "open", "closed"),
            "closed"
        );
        assert_eq!(
            default_discussion_status("page", false, "open", "open"),
            "closed"
        );
        assert_eq!(
            default_discussion_status("revision", false, "open", "open"),
            "closed"
        );
        assert!(date_floats("draft"));
        assert!(!date_floats("publish"));
    }
}
