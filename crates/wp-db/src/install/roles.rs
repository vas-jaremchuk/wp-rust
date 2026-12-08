//! `populate_roles()` for WordPress 6.8.
//!
//! Capability order is the order `add_cap` runs in `wp-admin/includes/schema.php`
//! (`populate_roles_160` through `populate_roles_300`). PHP keeps that order
//! when it serializes `{prefix}user_roles`.

use super::phpval::{self, key, string};
use crate::error::Error;
use wp_core::php::{PhpKey, PhpValue};

const ADMINISTRATOR: &[&str] = &[
    "switch_themes",
    "edit_themes",
    "activate_plugins",
    "edit_plugins",
    "edit_users",
    "edit_files",
    "manage_options",
    "moderate_comments",
    "manage_categories",
    "manage_links",
    "upload_files",
    "import",
    "unfiltered_html",
    "edit_posts",
    "edit_others_posts",
    "edit_published_posts",
    "publish_posts",
    "edit_pages",
    "read",
    "level_10",
    "level_9",
    "level_8",
    "level_7",
    "level_6",
    "level_5",
    "level_4",
    "level_3",
    "level_2",
    "level_1",
    "level_0",
    "edit_others_pages",
    "edit_published_pages",
    "publish_pages",
    "delete_pages",
    "delete_others_pages",
    "delete_published_pages",
    "delete_posts",
    "delete_others_posts",
    "delete_published_posts",
    "delete_private_posts",
    "edit_private_posts",
    "read_private_posts",
    "delete_private_pages",
    "edit_private_pages",
    "read_private_pages",
    "delete_users",
    "create_users",
    "unfiltered_upload",
    "edit_dashboard",
    "update_plugins",
    "delete_plugins",
    "install_plugins",
    "update_themes",
    "install_themes",
    "update_core",
    "list_users",
    "remove_users",
    "promote_users",
    "edit_theme_options",
    "delete_themes",
    "export",
];

const EDITOR: &[&str] = &[
    "moderate_comments",
    "manage_categories",
    "manage_links",
    "upload_files",
    "unfiltered_html",
    "edit_posts",
    "edit_others_posts",
    "edit_published_posts",
    "publish_posts",
    "edit_pages",
    "read",
    "level_7",
    "level_6",
    "level_5",
    "level_4",
    "level_3",
    "level_2",
    "level_1",
    "level_0",
    "edit_others_pages",
    "edit_published_pages",
    "publish_pages",
    "delete_pages",
    "delete_others_pages",
    "delete_published_pages",
    "delete_posts",
    "delete_others_posts",
    "delete_published_posts",
    "delete_private_posts",
    "edit_private_posts",
    "read_private_posts",
    "delete_private_pages",
    "edit_private_pages",
    "read_private_pages",
];

const AUTHOR: &[&str] = &[
    "upload_files",
    "edit_posts",
    "edit_published_posts",
    "publish_posts",
    "read",
    "level_2",
    "level_1",
    "level_0",
    "delete_posts",
    "delete_published_posts",
];

const CONTRIBUTOR: &[&str] = &["edit_posts", "read", "level_1", "level_0", "delete_posts"];

const SUBSCRIBER: &[&str] = &["read", "level_0"];

/// Serialized `{prefix}user_roles` value.
pub(crate) fn user_roles() -> Result<String, Error> {
    let roles = PhpValue::Array(vec![
        role("administrator", "Administrator", ADMINISTRATOR),
        role("editor", "Editor", EDITOR),
        role("author", "Author", AUTHOR),
        role("contributor", "Contributor", CONTRIBUTOR),
        role("subscriber", "Subscriber", SUBSCRIBER),
    ]);
    phpval::stored(&roles)
}

/// `{prefix}capabilities` for the administrator `wp_install` assigns.
pub(crate) fn administrator_capabilities() -> Result<String, Error> {
    let caps = PhpValue::Array(vec![(key("administrator"), PhpValue::Bool(true))]);
    phpval::stored(&caps)
}

fn role(slug: &str, name: &str, caps: &[&str]) -> (PhpKey, PhpValue) {
    let capabilities = caps
        .iter()
        .map(|cap| (key(cap), PhpValue::Bool(true)))
        .collect();
    let value = PhpValue::Array(vec![
        (key("name"), string(name)),
        (key("capabilities"), PhpValue::Array(capabilities)),
    ]);
    (key(slug), value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wp_core::php::maybe_unserialize;

    #[test]
    fn role_sizes_match_populate_roles() {
        assert_eq!(ADMINISTRATOR.len(), 61);
        assert_eq!(EDITOR.len(), 34);
        assert_eq!(AUTHOR.len(), 10);
        assert_eq!(CONTRIBUTOR.len(), 5);
        assert_eq!(SUBSCRIBER.len(), 2);
    }

    #[test]
    fn user_roles_match_the_wordpress_68_fixture() {
        let generated = user_roles().unwrap();
        let fixture = fixture_user_roles();
        assert_eq!(
            maybe_unserialize(generated.as_bytes()),
            maybe_unserialize(fixture.as_bytes())
        );
        assert_eq!(generated, fixture);
    }

    #[test]
    fn administrator_meta_is_the_role_flag() {
        assert_eq!(
            administrator_capabilities().unwrap(),
            "a:1:{s:13:\"administrator\";b:1;}"
        );
    }

    fn fixture_user_roles() -> String {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/wp-6.8/sample.sql");
        let sql = std::fs::read_to_string(&path).unwrap_or_else(|err| {
            panic!("read {}: {err}", path.display());
        });
        let marker = "'wp_user_roles','";
        let start = sql
            .find(marker)
            .unwrap_or_else(|| panic!("wp_user_roles is missing from sample.sql"))
            + marker.len();
        let bytes = sql.as_bytes();
        let mut out = String::new();
        let mut index = start;
        while index < bytes.len() {
            match bytes[index] {
                b'\\' => {
                    index += 1;
                    if index >= bytes.len() {
                        break;
                    }
                    out.push(bytes[index] as char);
                }
                b'\'' => break,
                byte => out.push(byte as char),
            }
            index += 1;
        }
        out
    }
}
