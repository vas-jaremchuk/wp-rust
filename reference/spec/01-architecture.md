# Architecture

| Crate | Owns | Depends on |
|---|---|---|
| `wp-core` | WordPress rules with no I/O: PHP (un)serialize, slugs (`sanitize_title`), password hashes, capabilities and roles, post status rules, date formats | serde |
| `wp-db` (to create) | Connection pool, table-prefix handling, queries and row types for `wp_posts`, `wp_postmeta`, `wp_users`, `wp_usermeta`, `wp_options`, `wp_terms`, `wp_term_taxonomy`, `wp_term_relationships`, `wp_comments` | sqlx (mysql), wp-core |
| `wp-server` | axum routes, request parsing, auth extractor, REST response shapes, errors in WordPress's `{code, message, data:{status}}` form | axum, wp-core, wp-db |

Rules:

- `wp-core` never does I/O, so it is unit-tested without a database.
- SQL lives only in `wp-db`.
- REST JSON shapes live only in `wp-server`.
- Errors: one `RestError` type in `wp-server` renders WordPress error bodies and status codes.
