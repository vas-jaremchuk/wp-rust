# wp-rust specification

## Goal

A Rust server that can replace WordPress's PHP runtime for a site: it reads and writes an
existing WordPress database and answers WordPress's HTTP interfaces the way WordPress 6.8 does.

## Version 1 scope: compatible headless core

1. **Database compatibility.** Works on an unmodified WordPress 6.8 database (MariaDB 10.6+ /
   MySQL 8), any table prefix. Never changes the schema. Data it writes must be readable by
   PHP WordPress, and the other way round.
2. **REST API `wp/v2`, read.** posts, pages, categories, tags, users (public view), media,
   comments, plus the `/wp-json` index and `/wp-json/wp/v2` namespace index. `context=view`
   for anonymous requests, `context=edit` for authorised ones.
3. **Authentication.** Application Passwords (HTTP Basic), checked against
   `wp_usermeta._application_passwords`. Login passwords verified for WordPress hash formats
   (bcrypt `$wp$2y$`, phpass `$P$`, legacy MD5). Capabilities from `wp_capabilities` usermeta
   and the `wp_user_roles` option.
4. **REST API `wp/v2`, write.** Create, update, trash and delete posts and pages; create and
   update categories and tags; upload media (files under `wp-content/uploads/YYYY/MM`).
5. **Configuration.** Database and site settings from environment variables named like
   `wp-config.php` constants (`DB_NAME`, `DB_USER`, `DB_PASSWORD`, `DB_HOST`, `DB_CHARSET`,
   `WP_TABLE_PREFIX`), plus `WP_LISTEN`.

## Out of scope for version 1

PHP themes and plugins, the admin UI (`wp-admin`), the block editor, multisite, XML-RPC,
cron, e-mail, comments write, search engines beyond `search=` on posts, caching layers.
A server-rendered front end comes after version 1.

## How compatibility is checked

- `fixtures/wp-6.8/` holds a schema and sample content recorded from a real WordPress 6.8,
  and the REST responses that WordPress gave for a list of requests (`fixtures/wp-6.8/rest/`).
- A test loads the sample content into the test database, sends the same requests to
  wp-rust and compares responses: same status, same headers that WordPress documents
  (`X-WP-Total`, `X-WP-TotalPages`, `Link`, `Allow`), same JSON fields and values. Volatile
  fields (`_links` hosts, dates of generation) are normalised by the comparison, as listed in
  `fixtures/wp-6.8/rest/NORMALISE.md`.

## Documents

- `01-architecture.md`: crates and boundaries.
- `02-rest-api.md`: endpoints, parameters and behaviours for version 1.
- `QUESTIONS.md`: open questions. Add, do not guess.
