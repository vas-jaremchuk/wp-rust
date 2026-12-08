//! `populate_options()` plus the options `wp_install` writes afterwards.
//!
//! Scalars are stored as decimal or plain text, the way `maybe_serialize`
//! leaves ints and strings. Empty arrays are PHP `a:0:{}`. Autoload is `on`
//! or `off` as `populate_options` writes it. `fresh_site` is added with
//! autoload off. Cron and `{prefix}user_roles` are autoloaded. The block
//! widgets from `wp_install_defaults` are `auto`, because `update_option`
//! does not pass an autoload flag for them.

use super::Prepared;
use super::phpval::{self, EMPTY_ARRAY, key, string};
use super::roles;
use crate::error::Error;
use wp_core::php::{PhpKey, PhpValue};

pub(crate) struct OptionRow {
    pub name: String,
    pub value: String,
    pub autoload: &'static str,
}

const ON: &str = "on";
const OFF: &str = "off";
const AUTO: &str = "auto";

/// Six 30-day months, `6 * MONTH_IN_SECONDS` in WordPress.
const ADMIN_EMAIL_LIFESPAN: u64 = 15_552_000;
const HOUR: u64 = 3600;

pub(crate) fn rows(site: &Prepared) -> Result<Vec<OptionRow>, Error> {
    let pingback = if site.is_public { "1" } else { "0" };
    let public_flag = if site.is_public { "1" } else { "0" };
    let privacy = if site.sample_content { "3" } else { "0" };
    let lifespan = site.unix.saturating_add(ADMIN_EMAIL_LIFESPAN).to_string();
    let roles = roles::user_roles()?;
    let cron = cron_option(site.unix)?;
    let mut rows = vec![
        row("siteurl", site.url.clone(), ON),
        row("home", site.url.clone(), ON),
        row("blogname", site.title.clone(), ON),
        // WordPress 6.8 `populate_options` stores an empty tagline. See QUESTIONS.md.
        row("blogdescription", String::new(), ON),
        row("users_can_register", "0", ON),
        row("admin_email", site.email.clone(), ON),
        row("start_of_week", "1", ON),
        row("use_balanceTags", "0", ON),
        row("use_smilies", "1", ON),
        row("require_name_email", "1", ON),
        row("comments_notify", "1", ON),
        row("posts_per_rss", "10", ON),
        row("rss_use_excerpt", "0", ON),
        row("mailserver_url", "mail.example.com", ON),
        row("mailserver_login", "login@example.com", ON),
        row("mailserver_pass", "", ON),
        row("mailserver_port", "110", ON),
        row("default_category", "1", ON),
        row("default_comment_status", "open", ON),
        row("default_ping_status", "open", ON),
        row("default_pingback_flag", pingback, ON),
        row("posts_per_page", "10", ON),
        row("date_format", "F j, Y", ON),
        row("time_format", "g:i a", ON),
        row("links_updated_date_format", "F j, Y g:i a", ON),
        row("comment_moderation", "0", ON),
        row("moderation_notify", "1", ON),
        row(
            "permalink_structure",
            "/%year%/%monthnum%/%day%/%postname%/",
            ON,
        ),
        row("rewrite_rules", "", ON),
        row("hack_file", "0", ON),
        row("blog_charset", "UTF-8", ON),
        row("moderation_keys", "", OFF),
        row("active_plugins", EMPTY_ARRAY, ON),
        row("category_base", "", ON),
        row("ping_sites", "https://rpc.pingomatic.com/", ON),
        row("comment_max_links", "2", ON),
        row("gmt_offset", "0", ON),
        row("default_email_category", "1", ON),
        row("recently_edited", "", OFF),
        row("template", "twentytwentyfive", ON),
        row("stylesheet", "twentytwentyfive", ON),
        row("comment_registration", "0", ON),
        row("html_type", "text/html", ON),
        row("use_trackback", "0", ON),
        row("default_role", "subscriber", ON),
        row("db_version", super::DB_VERSION, ON),
        row("uploads_use_yearmonth_folders", "1", ON),
        row("upload_path", "", ON),
        row("blog_public", public_flag, ON),
        row("default_link_category", "2", ON),
        row("show_on_front", "posts", ON),
        row("tag_base", "", ON),
        row("show_avatars", "1", ON),
        row("avatar_rating", "G", ON),
        row("upload_url_path", "", ON),
        row("thumbnail_size_w", "150", ON),
        row("thumbnail_size_h", "150", ON),
        row("thumbnail_crop", "1", ON),
        row("medium_size_w", "300", ON),
        row("medium_size_h", "300", ON),
        row("avatar_default", "mystery", ON),
        row("large_size_w", "1024", ON),
        row("large_size_h", "1024", ON),
        row("image_default_link_type", "none", ON),
        row("image_default_size", "", ON),
        row("image_default_align", "", ON),
        row("close_comments_for_old_posts", "0", ON),
        row("close_comments_days_old", "14", ON),
        row("thread_comments", "1", ON),
        row("thread_comments_depth", "5", ON),
        row("page_comments", "0", ON),
        row("comments_per_page", "50", ON),
        row("default_comments_page", "newest", ON),
        row("comment_order", "asc", ON),
        row("sticky_posts", EMPTY_ARRAY, ON),
        row("widget_categories", EMPTY_ARRAY, ON),
        row("widget_text", EMPTY_ARRAY, ON),
        row("widget_rss", EMPTY_ARRAY, ON),
        row("uninstall_plugins", EMPTY_ARRAY, OFF),
        row("timezone_string", "", ON),
        row("page_for_posts", "0", ON),
        row("page_on_front", "0", ON),
        row("default_post_format", "0", ON),
        row("link_manager_enabled", "0", ON),
        row("finished_splitting_shared_terms", "1", ON),
        row("site_icon", "0", ON),
        row("medium_large_size_w", "768", ON),
        row("medium_large_size_h", "0", ON),
        row("wp_page_for_privacy_policy", privacy, ON),
        row("show_comments_cookies_opt_in", "1", ON),
        row("admin_email_lifespan", lifespan, ON),
        row("disallowed_keys", "", OFF),
        row("comment_previously_approved", "1", ON),
        row("auto_plugin_theme_update_emails", EMPTY_ARRAY, OFF),
        row("auto_update_core_dev", "enabled", ON),
        row("auto_update_core_minor", "enabled", ON),
        row("auto_update_core_major", "enabled", ON),
        row("wp_force_deactivated_plugins", EMPTY_ARRAY, ON),
        row("wp_attachment_pages_enabled", "0", ON),
        row("initial_db_version", super::DB_VERSION, ON),
        row("fresh_site", "1", OFF),
        // `user_register` → `wp_maybe_update_user_counts` → `add_network_option`,
        // which stores the count with autoload false. One administrator exists.
        row("user_count", "1", OFF),
        row(format!("{}user_roles", site.prefix), roles, ON),
        row("cron", cron, ON),
    ];
    if site.sample_content {
        rows.push(row("widget_block", widget_block()?, AUTO));
        rows.push(row("sidebars_widgets", sidebars_widgets()?, AUTO));
    }
    Ok(rows)
}

fn row(name: impl Into<String>, value: impl Into<String>, autoload: &'static str) -> OptionRow {
    OptionRow {
        name: name.into(),
        value: value.into(),
        autoload,
    }
}

/// The three update checks `wp_install` schedules, plus cron array version 2.
fn cron_option(unix: u64) -> Result<String, Error> {
    let events = [
        (unix.saturating_add(HOUR), "wp_version_check"),
        (unix.saturating_add(HOUR + HOUR / 2), "wp_update_plugins"),
        (unix.saturating_add(2 * HOUR), "wp_update_themes"),
    ];
    let mut entries = Vec::with_capacity(events.len() + 1);
    for (timestamp, hook) in events {
        let timestamp = i64::try_from(timestamp)
            .map_err(|_| Error::Message("cron timestamp does not fit an integer".into()))?;
        entries.push((PhpKey::Int(timestamp), cron_hook(hook)?));
    }
    entries.push((key("version"), PhpValue::Int(2)));
    phpval::stored(&PhpValue::Array(entries))
}

fn cron_hook(hook: &str) -> Result<PhpValue, Error> {
    // `md5(serialize(array()))` for an event with no arguments.
    const EMPTY_ARGS_KEY: &str = "40cd750bba9870f18aada2478b24840a";
    let event = PhpValue::Array(vec![
        (key("schedule"), string("twicedaily")),
        (key("args"), PhpValue::Array(Vec::new())),
        (key("interval"), PhpValue::Int(12 * 3600)),
    ]);
    Ok(PhpValue::Array(vec![(
        key(hook),
        PhpValue::Array(vec![(key(EMPTY_ARGS_KEY), event)]),
    )]))
}

fn widget_block() -> Result<String, Error> {
    let blocks = [
        (2, "<!-- wp:search /-->"),
        (
            3,
            "<!-- wp:group --><div class=\"wp-block-group\"><!-- wp:heading --><h2>Recent Posts</h2><!-- /wp:heading --><!-- wp:latest-posts /--></div><!-- /wp:group -->",
        ),
        (
            4,
            "<!-- wp:group --><div class=\"wp-block-group\"><!-- wp:heading --><h2>Recent Comments</h2><!-- /wp:heading --><!-- wp:latest-comments {\"displayAvatar\":false,\"displayDate\":false,\"displayExcerpt\":false} /--></div><!-- /wp:group -->",
        ),
        (
            5,
            "<!-- wp:group --><div class=\"wp-block-group\"><!-- wp:heading --><h2>Archives</h2><!-- /wp:heading --><!-- wp:archives /--></div><!-- /wp:group -->",
        ),
        (
            6,
            "<!-- wp:group --><div class=\"wp-block-group\"><!-- wp:heading --><h2>Categories</h2><!-- /wp:heading --><!-- wp:categories /--></div><!-- /wp:group -->",
        ),
    ];
    let mut entries = Vec::new();
    for (id, content) in blocks {
        entries.push((
            PhpKey::Int(id),
            PhpValue::Array(vec![(key("content"), string(content))]),
        ));
    }
    entries.push((key("_multiwidget"), PhpValue::Int(1)));
    phpval::stored(&PhpValue::Array(entries))
}

fn sidebars_widgets() -> Result<String, Error> {
    let value = PhpValue::Array(vec![
        (key("wp_inactive_widgets"), PhpValue::Array(Vec::new())),
        (
            key("sidebar-1"),
            PhpValue::Array(vec![
                (PhpKey::Int(0), string("block-2")),
                (PhpKey::Int(1), string("block-3")),
                (PhpKey::Int(2), string("block-4")),
            ]),
        ),
        (
            key("sidebar-2"),
            PhpValue::Array(vec![
                (PhpKey::Int(0), string("block-5")),
                (PhpKey::Int(1), string("block-6")),
            ]),
        ),
        (key("array_version"), PhpValue::Int(3)),
    ]);
    phpval::stored(&value)
}
