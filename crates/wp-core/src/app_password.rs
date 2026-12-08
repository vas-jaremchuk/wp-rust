//! Application-password rows stored in `_application_passwords`.
//!
//! WordPress keeps a PHP array of records. `record_usage` follows
//! `WP_Application_Passwords::record_application_password_usage`: the first
//! match wins, and a use inside the last 86400 seconds does not write.

use crate::password;
use crate::php::{PhpKey, PhpValue, maybe_unserialize, serialize};

/// `DAY_IN_SECONDS` in `record_application_password_usage`.
const DAY_IN_SECONDS: i64 = 86_400;

/// UUID of the first application password that matches `password`.
///
/// `password` is already stripped of non-alphanumeric bytes, the way
/// `wp_authenticate_application_password` prepares it. The stored hash is
/// checked with [`password::check`].
#[must_use]
pub fn matching_uuid(raw: &str, password: &str) -> Option<String> {
    let PhpValue::Array(items) = maybe_unserialize(raw.as_bytes()) else {
        return None;
    };
    for (_, item) in items {
        let PhpValue::Array(fields) = item else {
            continue;
        };
        let Some(hash) = field_str(&fields, "password") else {
            continue;
        };
        if password::check(password.as_bytes(), &hash) {
            return Some(field_str(&fields, "uuid").unwrap_or_default());
        }
    }
    None
}

/// Append one application password and return the serialized meta.
///
/// Field order matches `WP_Application_Passwords::create_new_application_password`:
/// `uuid`, `app_id` (empty string), `name`, `password` (`wp_fast_hash`),
/// `created`, `last_used` null, `last_ip` null. The new row's key is one past
/// the highest integer key, which is what PHP's `$passwords[] =` does.
/// A value that is not a PHP array is treated as an empty list, the way
/// `get_user_application_passwords` does.
#[must_use]
pub fn append_password(
    raw: &str,
    name: &str,
    plain_password: &str,
    uuid: &str,
    created: i64,
) -> Option<String> {
    let mut items = password_items(raw);
    let next_key = items
        .iter()
        .filter_map(|(key, _)| match key {
            PhpKey::Int(index) => Some(*index),
            PhpKey::String(_) => None,
        })
        .max()
        .map_or(0, |index| index.saturating_add(1));
    let record = PhpValue::Array(vec![
        (text_key("uuid"), text(uuid)),
        (text_key("app_id"), text("")),
        (text_key("name"), text(name)),
        (
            text_key("password"),
            text(&password::fast_hash(plain_password)),
        ),
        (text_key("created"), PhpValue::Int(created)),
        (text_key("last_used"), PhpValue::Null),
        (text_key("last_ip"), PhpValue::Null),
    ]);
    items.push((PhpKey::Int(next_key), record));
    String::from_utf8(serialize(&PhpValue::Array(items))).ok()
}

/// Serialized meta with the first row for `uuid` removed.
///
/// [`None`] when `uuid` is missing, so the caller can skip the write. Integer
/// keys are not reindexed: PHP `unset` leaves the later keys in place. A later
/// row with the same uuid stays, matching one pass of the WordPress loop.
#[must_use]
pub fn remove_password(raw: &str, uuid: &str) -> Option<String> {
    if uuid.is_empty() {
        return None;
    }
    let mut items = password_items(raw);
    let index = items.iter().position(|(_, item)| {
        let PhpValue::Array(fields) = item else {
            return false;
        };
        field_str(fields, "uuid").as_deref() == Some(uuid)
    })?;
    items.remove(index);
    String::from_utf8(serialize(&PhpValue::Array(items))).ok()
}

/// One application password the REST API may return. The stored hash is omitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredPassword {
    pub uuid: String,
    pub app_id: String,
    pub name: String,
    pub created: i64,
    /// `None` when `last_used` is missing, null, or `0` (PHP false).
    pub last_used: Option<i64>,
    /// `None` when `last_ip` is missing, null, or empty.
    pub last_ip: Option<String>,
}

/// Public rows of `_application_passwords`, in stored order.
///
/// A value WordPress would not treat as an array is an empty list. Rows
/// without a uuid are skipped. The password hash is not copied.
#[must_use]
pub fn list_passwords(raw: &str) -> Vec<StoredPassword> {
    password_items(raw)
        .into_iter()
        .filter_map(|(_, item)| {
            let PhpValue::Array(fields) = item else {
                return None;
            };
            let uuid = field_str(&fields, "uuid").unwrap_or_default();
            if uuid.is_empty() {
                return None;
            }
            let last_used = field_int(&fields, "last_used").filter(|used| *used != 0);
            let last_ip = field_str(&fields, "last_ip").filter(|ip| !ip.is_empty());
            Some(StoredPassword {
                uuid,
                app_id: field_str(&fields, "app_id").unwrap_or_default(),
                name: field_str(&fields, "name").unwrap_or_default(),
                created: field_int(&fields, "created").unwrap_or(0),
                last_used,
                last_ip,
            })
        })
        .collect()
}

/// The stored list, or an empty list when WordPress would not treat it as an array.
fn password_items(raw: &str) -> Vec<(PhpKey, PhpValue)> {
    if raw.is_empty() {
        return Vec::new();
    }
    match maybe_unserialize(raw.as_bytes()) {
        PhpValue::Array(items) => items,
        _ => Vec::new(),
    }
}

fn text_key(name: &str) -> PhpKey {
    PhpKey::String(name.as_bytes().to_vec())
}

fn text(value: &str) -> PhpValue {
    PhpValue::String(value.as_bytes().to_vec())
}

/// Serialized `_application_passwords` after a successful use.
///
/// `None` when the uuid is missing or `last_used` is still inside the last
/// day (`last_used + 86400 > now`). A null `last_used` is PHP `0`, so the
/// first use always writes. `ip` of `None` stores `last_ip` as null, which is
/// what PHP does when `REMOTE_ADDR` is unset.
#[must_use]
pub fn record_usage(raw: &str, uuid: &str, now: i64, ip: Option<&str>) -> Option<String> {
    if uuid.is_empty() {
        return None;
    }
    let PhpValue::Array(mut items) = maybe_unserialize(raw.as_bytes()) else {
        return None;
    };
    let mut changed = false;
    for (_, item) in &mut items {
        let PhpValue::Array(fields) = item else {
            continue;
        };
        if field_str(fields, "uuid").as_deref() != Some(uuid) {
            continue;
        }
        // PHP casts null to 0 before adding `DAY_IN_SECONDS`.
        let last_used = field_int(fields, "last_used").unwrap_or(0);
        if last_used.saturating_add(DAY_IN_SECONDS) > now {
            return None;
        }
        set_field(fields, "last_used", PhpValue::Int(now));
        let last_ip = match ip {
            Some(ip) => PhpValue::String(ip.as_bytes().to_vec()),
            None => PhpValue::Null,
        };
        set_field(fields, "last_ip", last_ip);
        changed = true;
        break;
    }
    if !changed {
        return None;
    }
    String::from_utf8(serialize(&PhpValue::Array(items))).ok()
}

fn field_str(fields: &[(PhpKey, PhpValue)], name: &str) -> Option<String> {
    let PhpValue::String(bytes) = field(fields, name)? else {
        return None;
    };
    String::from_utf8(bytes.clone()).ok()
}

fn field_int(fields: &[(PhpKey, PhpValue)], name: &str) -> Option<i64> {
    match field(fields, name)? {
        PhpValue::Int(value) => Some(*value),
        _ => None,
    }
}

fn field<'a>(fields: &'a [(PhpKey, PhpValue)], name: &str) -> Option<&'a PhpValue> {
    fields.iter().find_map(|(key, value)| {
        let PhpKey::String(bytes) = key else {
            return None;
        };
        (bytes.as_slice() == name.as_bytes()).then_some(value)
    })
}

fn set_field(fields: &mut Vec<(PhpKey, PhpValue)>, name: &str, value: PhpValue) {
    if let Some((_, slot)) = fields.iter_mut().find(
        |(key, _)| matches!(key, PhpKey::String(bytes) if bytes.as_slice() == name.as_bytes()),
    ) {
        *slot = value;
    } else {
        fields.push((PhpKey::String(name.as_bytes().to_vec()), value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STORED: &str = "a:1:{i:0;a:7:{s:4:\"uuid\";s:36:\"00000000-0000-4000-8000-000000000001\";s:6:\"app_id\";s:0:\"\";s:4:\"name\";s:7:\"fixture\";s:8:\"password\";s:49:\"$generic$Wl_DY2Tul53WoUWEPMXeKqP47hWuYbDYPi8MkyeE\";s:7:\"created\";i:1705312800;s:9:\"last_used\";N;s:7:\"last_ip\";N;}}";

    #[test]
    fn fixture_password_matches_and_a_wrong_one_does_not() {
        assert_eq!(
            matching_uuid(STORED, "FixtureAppPassword0001").as_deref(),
            Some("00000000-0000-4000-8000-000000000001")
        );
        assert!(matching_uuid(STORED, "nope").is_none());
    }

    #[test]
    fn list_omits_the_hash_and_null_usage() {
        let rows = list_passwords(STORED);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].uuid, "00000000-0000-4000-8000-000000000001");
        assert_eq!(rows[0].name, "fixture");
        assert_eq!(rows[0].created, 1_705_312_800);
        assert_eq!(rows[0].last_used, None);
        assert_eq!(rows[0].last_ip, None);
        assert!(list_passwords("not-an-array").is_empty());
    }

    #[test]
    fn first_use_writes_last_used_and_a_same_day_use_does_not() {
        let now = 1_705_312_800 + 86_400;
        let updated = record_usage(STORED, "00000000-0000-4000-8000-000000000001", now, None)
            .expect("first use writes");
        let PhpValue::Array(items) = maybe_unserialize(updated.as_bytes()) else {
            panic!("updated passwords");
        };
        let PhpValue::Array(fields) = &items[0].1 else {
            panic!("record");
        };
        assert_eq!(field_int(fields, "last_used"), Some(now));
        assert!(matches!(field(fields, "last_ip"), Some(PhpValue::Null)));
        assert_eq!(
            field_str(fields, "password").as_deref(),
            Some("$generic$Wl_DY2Tul53WoUWEPMXeKqP47hWuYbDYPi8MkyeE")
        );

        assert!(
            record_usage(&updated, "00000000-0000-4000-8000-000000000001", now, None).is_none()
        );
        let next_day = record_usage(
            &updated,
            "00000000-0000-4000-8000-000000000001",
            now + DAY_IN_SECONDS,
            Some("127.0.0.1"),
        )
        .expect("the next day writes");
        let PhpValue::Array(items) = maybe_unserialize(next_day.as_bytes()) else {
            panic!("next day");
        };
        let PhpValue::Array(fields) = &items[0].1 else {
            panic!("record");
        };
        assert_eq!(field_str(fields, "last_ip").as_deref(), Some("127.0.0.1"));
    }

    #[test]
    fn append_stores_a_wordpress_row_and_remove_keeps_later_keys() {
        let plain = "abcdefghij0123456789ABCD";
        let stored = append_password(
            "not-an-array",
            "wp-rust admin 2026-12-08",
            plain,
            "00000000-0000-4000-8000-000000000025",
            1_700_000_000,
        )
        .expect("append");
        assert!(stored.starts_with("a:1:{i:0;a:7:{s:4:\"uuid\";"));
        assert!(stored.contains("s:6:\"app_id\";s:0:\"\";"));
        assert!(stored.contains("s:24:\"wp-rust admin 2026-12-08\";"));
        assert!(stored.contains("$generic$"));
        assert!(stored.contains("s:9:\"last_used\";N;"));
        assert!(stored.ends_with("s:7:\"last_ip\";N;}}"));
        assert!(!stored.contains(plain));
        assert_eq!(
            matching_uuid(&stored, plain).as_deref(),
            Some("00000000-0000-4000-8000-000000000025")
        );

        let again = append_password(
            &stored,
            "wp-rust admin 2026-12-08",
            "secondpasswordvalue000000",
            "00000000-0000-4000-8000-000000000026",
            1_700_000_001,
        )
        .expect("second");
        assert!(again.contains("i:1;"));
        let removed =
            remove_password(&again, "00000000-0000-4000-8000-000000000025").expect("remove");
        assert!(removed.starts_with("a:1:{i:1;"));
        assert!(!removed.contains("i:0;"));
        assert!(matching_uuid(&removed, plain).is_none());
        assert_eq!(
            matching_uuid(&removed, "secondpasswordvalue000000").as_deref(),
            Some("00000000-0000-4000-8000-000000000026")
        );
        assert!(remove_password(&removed, "00000000-0000-4000-8000-000000000025").is_none());
    }

    #[test]
    fn remove_drops_only_the_first_row_with_that_uuid() {
        let uuid = "00000000-0000-4000-8000-000000000025";
        let first =
            append_password("", "one", "abcdefghij0123456789ABCD", uuid, 10).expect("first");
        let both =
            append_password(&first, "two", "secondpasswordvalue000000", uuid, 11).expect("second");
        let removed = remove_password(&both, uuid).expect("remove");
        assert!(matching_uuid(&removed, "abcdefghij0123456789ABCD").is_none());
        assert_eq!(
            matching_uuid(&removed, "secondpasswordvalue000000").as_deref(),
            Some(uuid)
        );
        assert!(remove_password(&removed, uuid).is_some());
    }
}
