# Open questions

Add a question with the issue number and date. The maintainer answers here or on the issue.

- **2026-12-06, issue 1.** The fixture task asks for 25 posts, 1 sticky, 2 drafts, and 1 private, and does not say whether the stock "Hello world!" post, "Sample Page", and first comment are kept. The recorder deletes those defaults. The 25 posts are the whole `post` set: 22 published (the first is sticky), 2 drafts, and 1 private. Uncategorized stays as the default category with no posts; News, Guides, and Releases are the three categories the posts use. Confirm if later tests should assume that shape.

- **2026-12-06, issue 1.** WordPress accepts application passwords on plain HTTP only when `wp_is_application_passwords_supported()` is true (`is_ssl()` or `WP_ENVIRONMENT_TYPE=local`). The fixture site is `http://wp.test`, so the recorder sets `WP_ENVIRONMENT_TYPE` to `local` in `wp-config.php` (not in the database dump) before the authenticated draft request. Should wp-rust enforce the same HTTPS-or-local gate?

- **2026-12-06, issue 2.** `unserialize` rejects trailing bytes. PHP 8.3 `unserialize` returns the value and warns (`Extra data starting at offset …`). `maybe_unserialize` follows that: when strict `is_serialized` is true and a complete value is followed by more bytes that still end in `;` or `}` (for example `a:0:{}}` or `s:1:"a";s:1:"b";`), it returns the value. Confirm whether later callers of `unserialize` should keep the stricter error.

- **2026-12-06, issue 2.** PHP references (`r` / `R`) and custom `Serializable` payloads (`C`) are rejected by `unserialize`. Top-level `C`, `R`, and `r` fail `is_serialized`, so `maybe_unserialize` returns the original string. Nested inside an array or object, `maybe_unserialize` returns boolean `false`. Confirm whether those should be represented instead of rejected.

- **2026-12-06, issue 2.** Arrays and objects nest at most 128 levels; deeper input returns an error instead of recursing until the stack overflows. WordPress options and usermeta are far shallower. Confirm the limit.

- **2026-12-06, issue 2.** PHP enums (`E:<len>:"Class:Case";`) pass `is_serialized` since WordPress 6.1. `PhpValue` has no enum variant, so `unserialize` returns an error. `maybe_unserialize` then yields boolean `false`, which is also what PHP returns when that enum class is not loaded. Confirm whether a loaded enum should be its own `PhpValue` variant.

- **2026-12-06, issue 2.** `maybe_serialize` of null, bool, int, and float returns the value unchanged, as in WordPress. It does not apply MySQL's string cast (`true` → `1`, `false` and `null` → empty). Confirm that cast belongs with the options writer.
