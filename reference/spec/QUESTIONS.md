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

- **2026-12-07, issue 11.** The issue 9 note that `generated_slug` skips `wp_unique_post_slug` is superseded. `get_sample_permalink` checks the sanitized title as `publish` for draft, pending, and future posts, then suffixes `-2`, `-3`, … when another row owns that slug. The write fixture's "Post 01" collision is `post-01-2`.

- **2026-12-06, issue 9.** An unknown email in `Authorization: Basic` is `invalid_email` (` Error: Unknown email address. Check again or try your username.`), which is what `wp_authenticate_application_password` returns. The issue text names `invalid_username` and `incorrect_password`. Confirm `invalid_email` stays.

- **2026-12-06, issue 9.** A malformed `Authorization: Basic` value is `incorrect_password` before `using_application_passwords` is consulted. WordPress checks `wp_is_application_passwords_available()` first and would ignore the header when the option is off. The fixture has the option on. Confirm the 401 stays.

- **2026-12-06, issue 9.** The issue 8 note that `context=edit` user bodies stay in the view shape is superseded here. `context=edit` and `GET /wp/v2/users/me` now include `username`, `email`, `first_name`, `last_name`, `nickname`, `locale`, `registered_date`, `roles`, `capabilities`, and `extra_capabilities`.

- **2026-12-07, issue 10.** The issue 5 note that `_embed` waits is superseded. `GET /wp/v2/posts` and `GET /wp/v2/pages` embed `author`, `replies`, `wp:featuredmedia`, `wp:term`, and `up` when `_embed` is set. Embedded resources use `context=embed` and do not nest another `_embedded`. A missing or forbidden target is the error object inside the array.

- **2026-12-07, issue 10.** Attachment `description.rendered` is `prepend_attachment` plus `wpautop`. The image tag uses the fixture attribute order (`loading`, `decoding`, dimensions, `src`, `class`, `alt`) and does not add `srcset`. `caption.rendered` and comment `content.rendered` are `wpautop` only, the same reduced filter list as issue 5. Confirm that stays until a later issue needs `wp_filter_content_tags`.

- **2026-12-07, issue 10.** `get_attachment_link` stays a pretty permalink when `wp_attachment_pages_enabled` is `0`. WordPress 6.8 does not replace the REST `link` with the file URL. Confirm that.

- **2026-12-07, issue 10.** `context=edit` on media adds raw `title`, `caption`, and `description`. `missing_image_sizes` is omitted because image sizes are not registered. Comment `context=edit` adds `content.raw`, `author_email`, `author_ip`, and `author_user_agent` when the caller has `moderate_comments`. Confirm the image-size field can wait.

- **2026-12-07, issue 10.** Anonymous `author`, `author_exclude`, `author_email`, a non-`comment` `type`, and a non-`approve` `status` are 401 `rest_forbidden_param`. WordPress requires `edit_posts` for those filters. The issue text lists `author` as a filter; this server still refuses it for anonymous callers. Confirm that.

- **2026-12-07, issue 10.** A comment on a nested page uses `page_permalink` with no ancestor slugs. The fixture comments are on posts. Confirm ancestor slugs should be loaded when a comment's post is a page.

- **2026-12-07, issue 10.** Comment `password` is ignored. The fixture comments are not on password-protected posts. Confirm a password check can wait.

- **2026-12-07, issue 10.** Media query parameters not implemented: `author_exclude`, `modified_after`, `modified_before`, `search_columns`, and `search_semantics`. Unknown parameters are ignored. Media `search` does not include the attached filename (`wp_allow_query_attachment_by_filename`). `mime_type` is an exact match even when it is not in `get_allowed_mime_types` (WordPress ignores those). Confirm those can wait.

- **2026-12-07, issue 10.** An unapproved comment is readable by its `user_id` and by `moderate_comments`. WordPress `check_read_permission` also allows `edit_comment` (`edit_post` on the comment's post). The issue invariant names only `moderate_comments`, so `edit_comment` is not granted. Confirm that stays.

- **2026-12-07, issue 11.** Create and update do not run `wp_filter_post_kses`, `balanceTags`, or `convert_invalid_entities`. The recorded bodies are plain ASCII, so the stored text matches the request. Confirm those filters can wait.

- **2026-12-07, issue 11.** Post format, the page template, and the footnotes meta key are not written. The fixture requests do not send them. Confirm they can wait.

- **2026-12-07, issue 11.** An unknown featured media id is rejected before the insert. WordPress inserts the post, then returns `rest_invalid_featured_media`, and leaves the row in place. Confirm rejecting first is acceptable until a request needs the partial write.

- **2026-12-07, issue 11.** A zone-less REST `date` is read as site-local time (`rest_get_date_with_gmt`). The fixture PHP timezone is UTC and `gmt_offset` is 0, so that matches a UTC clock. A non-zero PHP default timezone with a different `gmt_offset` is not represented. Confirm the site offset is the right clock.

- **2026-12-07, issue 11.** `_truncate_post_slug` does not re-encode percent-encoded bytes. `remove_accents` is already an open question. Fixture slugs are ASCII. Confirm both can wait.

- **2026-12-07, issue 11.** `_wp_trash_meta_comments_status` is built from comments ordered by `comment_ID`. WordPress does not set an order; InnoDB primary-key order matched the fixture (one comment). Confirm that order is acceptable.

- **2026-12-07, issue 11.** A parent cycle that does not include the post being saved is left in place. WordPress `wp_check_post_hierarchy_for_loops` also sets those other posts' parents to 0. The saved post's own parent is still cleared when the cycle includes it. Confirm the other-row rewrite can wait.

- **2026-12-08, issue 23.** The issue text says WordPress 6.8 sets `blogdescription` to `Just another WordPress site`. `populate_options()` in 6.8.0 through 6.8.3 stores an empty string (the old tagline was removed before 6.7). This installer stores the empty string. Confirm that stays.

- **2026-12-08, issue 23.** `wp_install_maybe_enable_pretty_permalinks()` keeps `/%year%/%monthnum%/%day%/%postname%/` only after an HTTP probe of the new site returns `X-Pingback`. There is no front end during install, so a real `wp_install()` would fall back to an empty `permalink_structure`. The issue asks for the date-based structure, and that is what is stored. `rewrite_rules` is left empty so PHP regenerates it on the next request. Confirm both.

- **2026-12-08, issue 23.** MariaDB commits `CREATE TABLE` immediately, so the schema and the inserted rows cannot share one rollback. The inserts run in one transaction. If they fail, the tables created by that call are dropped. A prefix that already has core tables but no `siteurl` is refused instead of being overwritten. Confirm that failure behaviour.

- **2026-12-08, issue 24.** `wp-server install` writes sample content only when `--sample-content` is present. `POST /wp-json/wp-rust/v1/setup` does the same when `sample_content` is omitted or false. WordPress `wp_install_defaults` always writes that content. Confirm the flag stays opt-in.

- **2026-12-08, issue 24.** The CLI has no `--public` flag. The site is public (`blog_public` 1). The HTTP field `public` defaults to true when it is omitted. Confirm that.

- **2026-12-08, issue 24.** The setup API and CLI reject a username when strict `sanitize_user` changes it (`validate_username`), including a name that only needed characters stripped. `wp_db::install` still strips and continues, which is what `wp-install` does. Confirm the setup entry points stay strict.

- **2026-12-08, issue 24.** Validation errors use `wp_rust_invalid_email`, `wp_rust_invalid_username`, `wp_rust_invalid_password`, and `wp_rust_invalid_url` (400). A body that is not a JSON object is 400 `rest_invalid_json`. The messages do not echo the submitted password, token, or rejected value. Confirm these codes.

- **2026-12-08, issue 24.** `GET /wp-json` `namespaces` stays the WordPress 6.8 list so the fixture comparison still matches. `wp-rust/v1` is routed, and it is not added to that list. Confirm it stays off the index until a later issue owns the namespace list.

- **2026-12-08, issue 24.** The setup token is written once, at startup, in `Setup token: ...`, so the operator can copy it. It is not included in error bodies or later log lines. Confirm that single line is the intended exception to keeping the token out of logs.

- **2026-12-08, issue 24.** Omitting `--admin-password` reads one line from stdin and the terminal echoes it. A hidden prompt would need another crate. Confirm echo is acceptable until then.

- **2026-12-08, issue 24.** Paths this server does not define stay 404 while the database is not installed. Defined routes other than `/healthz` and `/wp-json/wp-rust/v1/setup` return 503 `wp_rust_not_installed`. Confirm unknown paths should not become 503.

- **2026-12-08, issue 25.** Password-login errors use the `wp_authenticate_*` strings and HTTP 401. `invalid_username` and `incorrect_password` include `<strong>Error:</strong>` and the lost-password link. `invalid_email` is `Unknown email address. Check again or try your username.` with no prefix (the `<strong>Error:</strong>` variant belongs to application-password auth). Empty username or password, including the PHP `empty()` string `"0"`, is 400 `empty_username` / `empty_password`. A body with both fields empty returns only `empty_username`. Confirm those strings and statuses.

- **2026-12-08, issue 25.** `wp_authenticate` runs non-strict `sanitize_user` before the lookup. Login strips tags, `%XX` octets, and HTML entities, then trims and collapses whitespace. `remove_accents` is not applied. Confirm accents can wait.

- **2026-12-08, issue 25.** A successful password check does not call `wp_set_password` when `wp_password_needs_rehash` is true, and it does not clear `user_activation_key`. Confirm that upgrade can wait.

- **2026-12-08, issue 25.** When the string matches a `user_login` and the password is wrong, login returns `incorrect_password` for that username and does not run `wp_authenticate_email_password`. WordPress's `authenticate` filter still runs the email handler, which can replace that error or sign in a different user whose email is the same string. Confirm login-wins stays.

- **2026-12-08, issue 25.** A user who passes the password check but lacks `read` gets 403 `wp_rust_cannot_read` and no application password. Confirm that code.

- **2026-12-08, issue 25.** The application password is named `wp-rust admin YYYY-MM-DD` in UTC. WordPress rejects a second password with the same name. A second login on the same UTC date stores another row with that name. The plain password is the 24-character value from `wp_generate_password(24, false)`, without `chunk_password` spaces. `POST` login returns 200. Confirm all three.

- **2026-12-08, issue 25.** The failure counters live in process memory. Ten failures in 15 minutes for one TCP peer, or for one submitted username, return 429 `wp_rust_too_many_attempts`. The peer is `ConnectInfo`, not `X-Forwarded-For`. A missing peer shares the key `unknown`. Confirm that.

- **2026-12-08, issue 25.** `POST /wp-json/wp-rust/v1/logout` returns `{deleted: true}`. An anonymous call is 401 `rest_not_logged_in`. Confirm that body.

- **2026-12-08, issue 26.** `reference/spec/README.md` still lists the admin UI as out of scope for version 1. This issue adds the React app under `admin/` and serves it at `/wp-admin/`. Confirm that sentence now means PHP `wp-admin` (themes, screen PHP, the block editor), not this app.

- **2026-12-08, issue 26.** `GET /wp-admin` answers 301 with `Location: /wp-admin/`. A missing path whose last segment contains `.` is 404. Any other missing path under `/wp-admin/` returns `index.html` when that file exists. A symlink that leaves `WP_ADMIN_DIR` is 404. Confirm that fallback.

- **2026-12-08, issue 26.** The data provider sends `context=edit` for posts, pages, and `users/me`. The Users screen also sends `context=edit` (needs `list_users`). Delete trashes unless `meta.force` is true, which sends `force=true` and uses the `previous` object as the record. Dashboard counts are published posts, published pages, and draft posts. A 401 clears the session; a 403 does not. Basic auth uses the submitted username or email plus the application password. Confirm these choices.

- **2026-12-08, issue 26.** `npm run dev` calls `http://127.0.0.1:8080` unless `VITE_API_URL` is set. The browser origin has to be exactly `WP_ADMIN_ORIGIN` (Vite's default is `http://localhost:5173`). CORS exposes `X-WP-Total`, `X-WP-TotalPages`, `Link`, and `Allow`. Confirm that dev setup.

- **2026-12-08, issue 27.** The setup password hint is a local check (length and character classes: Empty, Weak, Medium, Strong), not WordPress's zxcvbn meter. A weak password can still be submitted. The server only rejects an empty password. Confirm that hint.

- **2026-12-08, issue 27.** Search-engine visibility is WordPress's "Discourage search engines from indexing this site" checkbox. Checked sends `public: false`. Unchecked sends `public: true`. "Add sample content" defaults off, matching `POST /wp-json/wp-rust/v1/setup`. Confirm both.

- **2026-12-08, issue 27.** The site URL field starts as `window.location.origin`. The success **Log in** control goes to `/wp-admin/login` on this server. The API `login_url` (`{siteurl}/wp-login.php`) is not used, because this server does not serve `wp-login.php`. Confirm that target.

- **2026-12-08, issue 27.** While the wizard is open, the administrator password and the setup token live in React state. They are not written to `localStorage`, `sessionStorage`, or a cookie. The password field uses `autocomplete="off"`. After a successful install both values are cleared before the success screen. Confirm that matches "password is never stored in the browser".

- **2026-12-08, issue 27.** When `GET /wp-json/wp-rust/v1/setup` says the site is installed, a visit to `/wp-admin/setup` is rewritten to `/wp-admin/login` before the admin app mounts. When it says not installed, every other `/wp-admin/` path is rewritten to `/wp-admin/setup`. Client checks for the URL, username, email, and empty password match the installer messages so the wizard can show them before POST. Confirm that routing and the client checks.

- **2026-12-08, issue 27.** The admin uses browser history with basename `/wp-admin`, so `/wp-admin/login`, `/wp-admin/setup`, and other admin paths are real URLs. React-admin's default hash history ignores the path and, with that basename, answers 404 for `/wp-admin/`. Confirm browser history.

- **2026-12-08, issue 27.** The setup token is trimmed before POST. Copying it from the log often includes a trailing newline, and the server compares the token exactly. A `WP_SETUP_TOKEN` that intentionally starts or ends with whitespace would not match. Confirm trimming.

- **2026-12-08, issue 28.** The post editor is a `contentEditable` field with Bold, Italic, List, and Link, plus an HTML source toggle. TipTap is not a dependency. Visual edits drop `script` and `style` tags and `on*` attributes. HTML already stored on the post is sent back unchanged until the field fires an edit. Confirm that is enough.

- **2026-12-08, issue 28.** Save draft sends `status: draft`. The Publish button sends `publish`, or `private` or `pending` when that status is selected, or `future` when the chosen date is at least 60 seconds ahead of site now (`adjust_publish_status`, compared in whole Unix seconds). The button label is then Schedule, Save as private, or Save as pending. The date is omitted unless the user changes it, so a floating draft stays floating. An empty slug is omitted on create; an update sends `slug`, including `""`. The clock is `gmt_offset` from `GET /wp-json`, the same offset the server uses. A browser zoneinfo lookup of `timezone_string` is not used, because named zones on this server keep the stored offset. Confirm that.

- **2026-12-08, issue 28.** A user without `publish_posts` sees Submit for review (`status: pending`) instead of Publish. Restore sends only `{status: draft}` because `_wp_trash_meta_status` is not on the post response. An empty category list is omitted on create so the server assigns the default category, and sent on update. Confirm all three.

- **2026-12-08, issue 28.** Posts list tabs are All (`status=any`, which excludes trash), Published, Drafts, Private, and Trash. Counts are `X-WP-Total` with `per_page=1`. The list and the counts send `context=view`. `context=edit` on this server drops posts the caller cannot `edit_post`, so an author would not see other people's published posts. Bulk trash is `DELETE` without `force`. Bulk delete permanently is `DELETE` with `force=true`. Buttons are hidden unless every selected post passes the same `edit_post` / `delete_post` capability check as the server. Confirm that.

- **2026-12-08, issue 28.** The tag field creates a missing tag with `POST /wp/v2/tags`. That route is not registered (the collection `Allow` header still lists POST), so adding a new tag fails. WordPress's post editor creates unknown tags while saving the post for anyone with `assign_terms` (`edit_posts`). REST `POST /wp/v2/tags` instead requires `edit_terms` (`manage_categories`). Confirm which rule the admin should follow once the route exists.

- **2026-12-08, issue 29.** The pages list uses the same status tabs as posts (`any`, `publish`, `draft`, `private`, `trash`) and `context=view`. It requests `orderby=menu_order&order=asc` with `per_page=100` (the REST maximum). The screen then nests rows: parents before children, siblings by `menu_order` then title. A parent that is not in the loaded rows is shown at the top level, including while searching. Confirm that nesting and the page size.

- **2026-12-08, issue 29.** The parent dropdown lists non-trash pages (`status=any`, `context=view`) except the page being edited and its descendants. The empty choice is `(no parent)`. Order matches the list. A parent that is the page or a descendant is blocked in the UI with "A page cannot be its own ancestor." Other failures show the API `message` in the same notice as the post editor. Save sends `parent` and `menu_order` and omits `categories`, `tags`, and `sticky`. Buttons use `edit_pages`, `publish_pages`, `delete_pages`, and the others/published/private variants. Confirm these choices.

- **2026-12-08, issue 30.** `POST /wp/v2/tags` still allows `edit_posts`, which is what the collection `Allow` header already promised. Update and delete for both taxonomies require `manage_categories`. The admin add, edit, and delete controls are shown only for `manage_categories`. Confirm tag create should stay on `edit_posts`.

- **2026-12-08, issue 30.** Deleting the default category returns 500 `rest_cannot_delete` / `The term cannot be deleted.` because `wp_delete_term` returns 0. `DELETE` without `force=true` (or `force=1`) is 501 `rest_trash_not_supported`. A duplicate name is 400 `term_exists` with `data.term_id`. Categories say `A term with the name provided already exists with this parent.` Tags say `A term with the name provided already exists in this taxonomy.` An explicit unique slug can still create a term with a name that already exists, matching `wp_insert_term`. An update that sets a slug another term in the taxonomy already uses, without changing parent, is 500 `duplicate_term_slug` (`The slug “…” is already in use by another term.`). Confirm those codes.

- **2026-12-08, issue 30.** A category parent that is the term or its descendant is stored as parent 0, matching `wp_check_term_hierarchy_for_loops`. The admin blocks that choice before save with "A category cannot be its own ancestor." Slug uniqueness is checked inside the taxonomy only. Term names use a reduced `sanitize_text_field` (strip tags, collapse whitespace, trim, 200 characters). Descriptions are stored as sent. Confirm the loop reset and the reduced sanitising.

- **2026-12-08, issue 30.** Application passwords are `GET` and `DELETE` on `/wp/v2/users/{id}/application-passwords` (`id` may be `me`). Create, update, introspect, and delete-all are not implemented. Dates are UTC `Y-m-d\TH:i:s` with no offset. The hash is omitted. A logged-in caller gets 501 `application_passwords_disabled` when `using_application_passwords` is off. With only Basic auth, that option also makes the header ignored, so `/users/me/application-passwords` is 401 `rest_not_logged_in` instead. Confirm that subset.

- **2026-12-08, issue 30.** The users screen sends `context=edit` only when the session has `list_users`. Otherwise it uses the public view and still shows the name, with username falling back to `slug`. The Posts column is `X-WP-Total` from `GET /wp/v2/posts?author={id}&status=publish&context=view&per_page=1`. `context=view` is required because the data provider would otherwise send `context=edit`, which is 403 without `edit_posts`. The list follows `X-WP-Total` for up to five pages of 100. Confirm that count.

- **2026-12-08, issue 31.** `scripts/ci-admin.sh` starts MariaDB 11.4 in Docker when `WP_TEST_DATABASE_URL` is unset, on an empty `wordpress` database, and removes the container on exit. When the URL is set, it does not start a server container. It tries to create and later drop `wp_rust_admin_e2e` on that host. If the login cannot create a database, an empty named database is installed in place and its `wp_` tables are dropped afterwards. A named database that already has tables keeps them: the script installs with prefix `e2e<pid>_` and drops only those tables. Confirm that shared-database behaviour. The Playwright password is the fixture `E2e-pass-word-1`. Sample content is left unchecked. The published post is checked on the public `GET /wp-json/wp/v2/posts` (no `Authorization` header). Logout is the react-admin user menu item `Logout`.
