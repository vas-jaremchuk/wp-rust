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
}
