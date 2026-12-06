//! Capabilities stored in `{prefix}capabilities` and `{prefix}user_roles`.
//!
//! Effective caps are the caps of each role named in the user meta, then that
//! user's own capability rows. A stored `false` removes a cap the role granted.
//! A role key is expanded even when its stored value is false, matching
//! `WP_User::get_role_caps`.

use crate::php::{PhpKey, PhpValue, maybe_unserialize};

/// Effective capabilities for one principal. Anonymous users hold none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Capabilities {
    caps: Vec<(String, bool)>,
}

impl Capabilities {
    pub fn anonymous() -> Self {
        Self { caps: Vec::new() }
    }

    /// `user_meta` is `{prefix}capabilities`. `roles` is `{prefix}user_roles`.
    /// Both are raw option or meta strings (`maybe_unserialize`).
    pub fn from_stored(user_meta: &[u8], roles: &[u8]) -> Self {
        Self::from_php(&maybe_unserialize(user_meta), &maybe_unserialize(roles))
    }

    pub fn from_php(user_meta: &PhpValue, roles: &PhpValue) -> Self {
        let user_entries = entries(user_meta);
        let role_defs = entries(roles);
        let mut caps = Vec::new();
        for (name, _) in &user_entries {
            if let Some(role_caps) = role_capabilities(&role_defs, name) {
                for (cap, enabled) in role_caps {
                    insert_cap(&mut caps, cap, enabled);
                }
            }
        }
        for (name, value) in &user_entries {
            if let Some(enabled) = php_bool(value) {
                insert_cap(&mut caps, name.clone(), enabled);
            }
        }
        Self { caps }
    }

    /// Effective caps in `allcaps` order: role caps, then user rows.
    #[must_use]
    pub fn entries(&self) -> &[(String, bool)] {
        &self.caps
    }

    #[must_use]
    pub fn can(&self, cap: &str) -> bool {
        self.caps
            .iter()
            .find(|(name, _)| name == cap)
            .is_some_and(|(_, enabled)| *enabled)
    }

    #[must_use]
    pub fn allows<'a>(&self, required: impl IntoIterator<Item = &'a str>) -> bool {
        required.into_iter().all(|cap| self.can(cap))
    }
}

/// Role names, the stored capability rows, and the effective map.
///
/// `roles` follows `WP_User::get_role_caps`: a key that names a role is a role
/// even when the stored value is false. `extra` is `$user->caps` (bool rows
/// only). `caps` is `$user->allcaps`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserGrant {
    pub caps: Capabilities,
    pub roles: Vec<String>,
    pub extra: Vec<(String, bool)>,
}

impl UserGrant {
    /// `user_meta` is `{prefix}capabilities`. `roles` is `{prefix}user_roles`.
    #[must_use]
    pub fn from_stored(user_meta: &[u8], roles: &[u8]) -> Self {
        let user = maybe_unserialize(user_meta);
        let roles_value = maybe_unserialize(roles);
        let user_entries = entries(&user);
        let role_defs = entries(&roles_value);
        let mut role_names = Vec::new();
        for (name, _) in &user_entries {
            if role_capabilities(&role_defs, name).is_some() {
                role_names.push(name.clone());
            }
        }
        let extra = user_entries
            .iter()
            .filter_map(|(name, value)| php_bool(value).map(|enabled| (name.clone(), enabled)))
            .collect();
        Self {
            caps: Capabilities::from_php(&user, &roles_value),
            roles: role_names,
            extra,
        }
    }
}

fn insert_cap(caps: &mut Vec<(String, bool)>, name: String, enabled: bool) {
    if let Some(existing) = caps.iter_mut().find(|(cap, _)| *cap == name) {
        existing.1 = enabled;
    } else {
        caps.push((name, enabled));
    }
}

fn role_capabilities(roles: &[(String, PhpValue)], role: &str) -> Option<Vec<(String, bool)>> {
    let (_, role_value) = roles.iter().find(|(name, _)| name == role)?;
    let role_entries = entries(role_value);
    let (_, capabilities) = role_entries
        .iter()
        .find(|(name, _)| name == "capabilities")?;
    let mut out = Vec::new();
    for (name, value) in entries(capabilities) {
        if let Some(enabled) = php_bool(&value) {
            out.push((name, enabled));
        }
    }
    Some(out)
}

fn entries(value: &PhpValue) -> Vec<(String, PhpValue)> {
    let PhpValue::Array(items) = value else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|(key, value)| key_string(key).map(|key| (key, value.clone())))
        .collect()
}

fn key_string(key: &PhpKey) -> Option<String> {
    match key {
        PhpKey::String(bytes) => String::from_utf8(bytes.clone()).ok(),
        PhpKey::Int(value) => Some(value.to_string()),
    }
}

fn php_bool(value: &PhpValue) -> Option<bool> {
    match value {
        PhpValue::Bool(value) => Some(*value),
        PhpValue::Int(0) => Some(false),
        PhpValue::Int(_) => Some(true),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_caps_apply_and_user_false_overrides() {
        let roles = br#"a:1:{s:6:"editor";a:2:{s:4:"name";s:6:"Editor";s:12:"capabilities";a:2:{s:10:"edit_posts";b:1;s:4:"read";b:1;}}}"#;
        let user = br#"a:2:{s:6:"editor";b:1;s:4:"read";b:0;}"#;
        let caps = Capabilities::from_stored(user, roles);
        assert!(caps.can("edit_posts"));
        assert!(caps.can("editor"));
        assert!(!caps.can("read"));
        assert!(!caps.can("delete_posts"));
    }

    #[test]
    fn a_false_role_still_grants_that_roles_caps() {
        let roles = br#"a:1:{s:6:"editor";a:2:{s:4:"name";s:6:"Editor";s:12:"capabilities";a:1:{s:10:"edit_posts";b:1;}}}"#;
        let user = br#"a:1:{s:6:"editor";b:0;}"#;
        let grant = UserGrant::from_stored(user, roles);
        assert_eq!(grant.roles, ["editor"]);
        assert_eq!(grant.extra, [("editor".to_string(), false)]);
        assert!(grant.caps.can("edit_posts"));
        assert!(!grant.caps.can("editor"));
    }

    #[test]
    fn anonymous_and_garbage_hold_nothing() {
        assert!(!Capabilities::anonymous().can("read"));
        let caps = Capabilities::from_stored(b"not serialized", b"nope");
        assert!(!caps.can("edit_posts"));
    }
}
