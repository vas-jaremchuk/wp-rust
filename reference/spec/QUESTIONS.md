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

- **2026-12-06, issue 5.** `content.rendered` and a generated `excerpt.rendered` run `wpautop` only. Shortcodes stay as text. `do_shortcode`, `shortcode_unautop`, `do_blocks`, `wptexturize`, `convert_smilies`, `convert_chars`, and `wp_filter_content_tags` are not applied. The fixture bodies are one plain paragraph, so the recorded posts still match. Confirm that reduced filter list until a later issue needs the rest of `the_content`.

- **2026-12-06, issue 5.** `_fields` filters the post object. `_embed` is accepted and ignored: users, media, terms, and comments are not implemented, so there is nothing to embed. Confirm `_embed` can wait for those routes.

- **2026-12-06, issue 5.** `02-rest-api.md` says a non-viewable post is 404 `rest_post_invalid_id`. WordPress 6.8 `get_item_permissions_check` returns 401 `rest_forbidden` (403 when logged in) when the post exists and `check_read_permission` is false, and 404 only when the id is missing, not a post, or the wrong type. This server follows WordPress. Confirm the summary should be updated.

- **2026-12-06, issue 5.** A successful application-password check does not write `last_used` or `last_ip`. The fixture recorder clears those fields after the authenticated request, and updating them would change the shared test database. Confirm reads should leave the password row unchanged.

- **2026-12-06, issue 5.** `search` splits on whitespace and requires every term in the title, excerpt, or content. WordPress also drops stopwords, drops a one-letter term, keeps a quoted phrase together, treats a leading `-` as exclusion, and searches the whole string as one term when every token was dropped or there are more than nine. Anonymous search does omit password-protected rows, as `WP_Query` does. The fixture search is the single word `lighthouse`. Confirm the reduced parser until a later issue needs the rest of `WP_Query::parse_search`.

- **2026-12-06, issue 5.** `before` and `after` shift a zoned timestamp by the same `gmt_offset` approximation the REST index uses (issue 3), not a zoneinfo database, so daylight-saving is not applied. A value with no zone is left as site-local clock time. Confirm that matches the index decision.

- **2026-12-06, issue 5.** `has-post-thumbnail` is added whenever a thumbnail id is set and the password is not still required. WordPress also requires `current_theme_supports( 'post-thumbnails' )`. The fixture theme supports thumbnails, and this server does not load themes. Confirm the class should stay tied to the thumbnail id.

- **2026-12-06, issue 6.** Term `search` is one `LIKE` on `name` and `slug`, after PHP `trim`. `sanitize_text_field` is not applied, so tags and percent-encoded bytes in the search string are not stripped. The fixture does not search terms. Confirm that can wait.

- **2026-12-06, issue 6.** The `slug` filter runs an ASCII `sanitize_title`: lowercase, spaces and dots become dashes, other characters drop. `remove_accents` is not applied, so a non-ASCII slug is not folded to ASCII. The fixture slugs are ASCII. Confirm accents can wait.

- **2026-12-06, issue 7.** `get_page_uri` walks `get_post_ancestors`, which does not filter by post type, so a page whose parent is a post includes that post's slug. Page permalinks load `post_type = page` only. The fixture parents are pages. Confirm whether ancestors of another type should be loaded.

- **2026-12-06, issue 8.** The issue text says avatar URLs use the MD5 of the lowercased email. WordPress 6.8 `get_avatar_data` and `fixtures/wp-6.8/rest/users.json` use SHA-256 of `strtolower(trim(email))` and `https://secure.gravatar.com/avatar/{hash}?s={size}&d=mm&r=g`. This server follows the golden file. Confirm SHA-256 stays.

- **2026-12-06, issue 8.** `context=edit` is refused when the caller cannot `list_users` (collection) or `edit_user` (item). When the caller is allowed, the body is still the view shape: no `username`, `email`, `roles`, `capabilities`, `first_name`, `last_name`, `nickname`, `registered_date`, or `extra_capabilities`. `GET /wp/v2/users/me` is a later issue. Confirm those edit-context fields wait for it.

- **2026-12-06, issue 8.** `capabilities` is rejected for callers who cannot `list_users`. For a caller who can, the parameter is ignored: `capability__in` maps each capability through the role definitions, which this route does not do yet. Confirm that can wait.

- **2026-12-06, issue 9.** Issue 5 asked whether authenticated reads should leave `last_used` and `last_ip` unchanged. This issue writes them, at most once per 86400 seconds, matching `WP_Application_Passwords::record_application_password_usage`. A missing peer address stores `last_ip` as null. Confirm that write belongs on read requests.

- **2026-12-06, issue 9.** `generated_slug` on `context=edit` is `sanitize_title` of the title, because the posts controller calls `get_sample_permalink( $id, $title, '' )`. A colliding slug is not suffixed with `-2` the way `wp_unique_post_slug` would. The fixture titles do not collide. Confirm suffixes can wait.

- **2026-12-06, issue 9.** An unknown email in `Authorization: Basic` is `invalid_email` (` Error: Unknown email address. Check again or try your username.`), which is what `wp_authenticate_application_password` returns. The issue text names `invalid_username` and `incorrect_password`. Confirm `invalid_email` stays.

- **2026-12-06, issue 9.** A malformed `Authorization: Basic` value is `incorrect_password` before `using_application_passwords` is consulted. WordPress checks `wp_is_application_passwords_available()` first and would ignore the header when the option is off. The fixture has the option on. Confirm the 401 stays.

- **2026-12-06, issue 9.** The issue 8 note that `context=edit` user bodies stay in the view shape is superseded here. `context=edit` and `GET /wp/v2/users/me` now include `username`, `email`, `first_name`, `last_name`, `nickname`, `locale`, `registered_date`, `roles`, `capabilities`, and `extra_capabilities`.
