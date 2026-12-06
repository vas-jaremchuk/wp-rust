# Open questions

Add a question with the issue number and date. The maintainer answers here or on the issue.

- **2026-12-06, issue 1.** The fixture task asks for 25 posts, 1 sticky, 2 drafts, and 1 private, and does not say whether the stock "Hello world!" post, "Sample Page", and first comment are kept. The recorder deletes those defaults. The 25 posts are the whole `post` set: 22 published (the first is sticky), 2 drafts, and 1 private. Uncategorized stays as the default category with no posts; News, Guides, and Releases are the three categories the posts use. Confirm if later tests should assume that shape.

- **2026-12-06, issue 1.** WordPress accepts application passwords on plain HTTP only when `wp_is_application_passwords_supported()` is true (`is_ssl()` or `WP_ENVIRONMENT_TYPE=local`). The fixture site is `http://wp.test`, so the recorder sets `WP_ENVIRONMENT_TYPE` to `local` in `wp-config.php` (not in the database dump) before the authenticated draft request. Should wp-rust enforce the same HTTPS-or-local gate?

- **2026-12-06, issue 2.** `unserialize` rejects trailing bytes. PHP 8.3 `unserialize` returns the value and warns (`Extra data starting at offset …`). `maybe_unserialize` follows that: when strict `is_serialized` is true and a complete value is followed by more bytes that still end in `;` or `}` (for example `a:0:{}}` or `s:1:"a";s:1:"b";`), it returns the value. Confirm whether later callers of `unserialize` should keep the stricter error.

- **2026-12-06, issue 2.** PHP references (`r` / `R`) and custom `Serializable` payloads (`C`) are rejected by `unserialize`. Top-level `C`, `R`, and `r` fail `is_serialized`, so `maybe_unserialize` returns the original string. Nested inside an array or object, `maybe_unserialize` returns boolean `false`. Confirm whether those should be represented instead of rejected.

- **2026-12-06, issue 2.** Arrays and objects nest at most 128 levels; deeper input returns an error instead of recursing until the stack overflows. WordPress options and usermeta are far shallower. Confirm the limit.

- **2026-12-06, issue 2.** PHP enums (`E:<len>:"Class:Case";`) pass `is_serialized` since WordPress 6.1. `PhpValue` has no enum variant, so `unserialize` returns an error. `maybe_unserialize` then yields boolean `false`, which is also what PHP returns when that enum class is not loaded. Confirm whether a loaded enum should be its own `PhpValue` variant.

- **2026-12-06, issue 2.** `maybe_serialize` of null, bool, int, and float returns the value unchanged, as in WordPress. It does not apply MySQL's string cast (`true` → `1`, `false` and `null` → empty). Confirm that cast belongs with the options writer.

- **2026-12-06, issue 3.** `GET /wp-json` `gmt_offset` follows `pre_option_gmt_offset` → `wp_timezone_override_offset`. An empty or `"0"` `timezone_string` makes the filter return false, so the field is the raw `gmt_offset` string (`"0"`, `"5.5"`). `UTC` and fixed `Etc/GMT` zones PHP can open (`Etc/GMT+1`…`+12` and `Etc/GMT-1`…`-14`) are JSON numbers. Any other name (`America/New_York`) uses the stored `gmt_offset` parsed as a number, not a zoneinfo lookup, so daylight-saving offsets are not applied. Confirm whether a timezone database should be added.

- **2026-12-06, issue 4.** WordPress 6.8.3 `wp_hash_password` trims (PHP's default mask: space, tab, LF, CR, VT, NUL) before the HMAC-SHA384 pre-hash. `wp_check_password` does not trim on the `$wp` path, so a password with leading or trailing whitespace does not verify against the hash just created from it. `wp_authenticate` trims before the user-password check, which hides this for normal login. `hash` trims and `check` does not. Confirm that should stay (trac #65144 is still open).

- **2026-12-06, issue 4.** `wp_check_password` sends only `$P$` to phpass. `$H$` (the same portable hash, used by phpBB) falls through to `password_verify` and fails. `PasswordHash::crypt_private` accepts both identifiers. `check` accepts `$H$` because this issue lists phpass `$P$`/`$H$`. Confirm `$H$` should keep verifying.

- **2026-12-06, issue 4.** `wp_check_password` does not accept `$generic$`. `WP_Application_Passwords::check_password` does, and older application passwords fall back to `wp_check_password`. `check` accepts `$generic$` and the user-password formats together. `needs_rehash` is true for `$generic$` (it is not a `$wp` bcrypt hash). Confirm `check` should keep accepting `$generic$`, and that application passwords must not be upgraded through `needs_rehash` / `hash`.

- **2026-12-06, issue 4.** `wp_authenticate_application_password` strips non-alphanumeric characters (`preg_replace('/[^a-z\d]/i', '', $password)`) before `WP_Application_Passwords::check_password`. `check` does not strip. Confirm that belongs with authentication.

- **2026-12-06, issue 4.** The non-prefix branch of `wp_check_password` is `password_verify`, which also accepts argon2i and argon2id when PHP is built with them. `check` verifies bcrypt (`$2a$`, `$2b$`, `$2y$`) on that branch and returns false for argon2. Confirm argon2 can wait.
