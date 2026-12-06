# Normalising WordPress 6.8 fixtures

`scripts/fixtures/record.sh` records these files from `wordpress:6.8-php8.3-apache`
and `mariadb:11.4`. Running it twice produces the same bytes. Fields below are
either rewritten by the recorder, or left in the golden files and skipped when
a later test compares wp-rust with WordPress.

## REST responses

Each `rest/<name>.json` is `{ "status", "headers", "body" }` for one line of
`requests.txt`.

`headers` keeps only the headers WordPress documents for these routes, and only
when WordPress sent them:

- `Allow`
- `Link`
- `X-WP-Total`
- `X-WP-TotalPages`

WordPress sends `Link` for collection paging (`rel="prev"` / `rel="next"`) and,
on responses that do not already set `Link`, for the API root
(`rel="https://api.w.org/"`). A response has one or the other, not both: the
paging header replaces the API-root header. When more than one `Link` header
does arrive, they are stored as one value, joined with `", "` in the order they
arrived. Do not compare any other header (`Date`, `Server`, `X-Powered-By`,
`Content-Length`, `Set-Cookie`, `Expires`, `Cache-Control`, …).

The site origin in the golden files is `http://wp.test`. When comparing with
wp-rust, replace that origin (scheme, host, and port) in:

- the `Link` header
- `_links.*.href` (and nested `href` values)
- `guid.rendered`
- `url`, `home`, `link`
- media `source_url` and sizes `source_url`

Do not rewrite other hosts. Avatar URLs point at Gravatar and are a hash of the
fixture email; they are stable and are not the site origin.

Dates on posts, pages, media, comments, and users are fixed by the seeder.
They are part of the contract and must match. Nothing in these responses is a
"generated at" timestamp.

`posts-draft-editor` authenticates as user `editor` with the application
password below. WordPress records that use (`last_used`, `last_ip`); the
recorder clears both back to `null` before dumping SQL, so the dump does not
contain the container address or the clock.

## SQL

`schema.sql` is structure only (no `INSERT`). `sample.sql` is data only (no
`CREATE TABLE`). The recorder then:

- drops mysqldump banners that include the client version or a timestamp
- strips `AUTO_INCREMENT=N` from `schema.sql`, because inserting and deleting
  transients changes the counter without changing the remaining rows
- deletes transient options (`_transient_*`, `_site_transient_*`) and a few
  other request-time options (`https_detection_errors`, update locks)
- replaces the `cron` option with the fixed serialised value
  `a:1:{s:7:"version";i:2;}` (WordPress schedules events at `time()`)
- replaces `admin_email_lifespan` with `1705312800` (install sets it to
  `time()` plus six months)
- deletes `session_tokens` user meta
- rewrites every `wp_users.user_pass` to one bcrypt hash of the password
  `password` (a fresh `wp_hash_password()` embeds a random salt)
- rewrites the editor's `_application_passwords` meta to a fixed uuid, name,
  creation time, and `wp_fast_hash()` of the application password, with
  `last_used` and `last_ip` null

Upload binaries are not stored. Attachment rows point at
`wp-content/uploads/2024/01/fixture-one.png` and `fixture-two.png`; the REST
media documents describe those files from the database metadata.

## Fixture credentials

Not secrets. They exist so this database can be loaded and the authenticated
request retried.

| Login        | Role          | Password   |
|--------------|---------------|------------|
| `admin`      | administrator | `password` |
| `author`     | author        | `password` |
| `editor`     | editor        | `password` |
| `subscriber` | subscriber    | `password` |

Application password for `editor`, name `fixture`, uuid
`00000000-0000-4000-8000-000000000001`:

`FixtureAppPassword0001`

The database password inside the recorder containers (`wp` / `wp`, root `root`)
is not in the dump. `wp-config.php` salts are fixed strings `wp-rust-fixture-*`
and are not in the dump either.

WordPress serves application passwords on plain HTTP only when
`WP_ENVIRONMENT_TYPE` is `local` (or the site is HTTPS). The recorder sets that
constant in `wp-config.php` only. It is not a row in `sample.sql`. The recorded
index therefore advertises application passwords for `http://wp.test`.

## Content shape

The stock "Hello world!" post, "Sample Page", privacy-policy draft, and first
comment are deleted, along with any global-styles row the install permalink
probe inserted. `wp_page_for_privacy_policy` is set back to `0` so it does not
point at a seeded post. The 25
posts are the whole `post` set: 22 published (`post-01`, ID 1, is sticky),
drafts `post-24` and `post-25` (IDs 24 and 25), and private `post-23` (ID 23).
Posts use categories News, Guides, and Releases. Uncategorized remains as the
default category with no posts. Tags are Rust, REST, Fixtures, Maria, and
Golden. Pages are Handbook (ID 26), Installation (ID 27, child of 26), and
About (ID 28). The word `lighthouse` appears only in the sticky title and in
the body of `post-08`, so `search=lighthouse` stays a two-post result.
