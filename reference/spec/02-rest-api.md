# REST API, version 1

Behaviour reference: WordPress 6.8 `wp-includes/rest-api/endpoints/*`. Golden responses in
`fixtures/wp-6.8/rest/` win over this summary.

## Discovery

- `GET /wp-json` and `GET /wp-json/wp/v2`: index documents. `routes` lists the routes wp-rust
  implements, with their methods and args, in WordPress's shape.
- `?rest_route=/wp/v2/posts` works like `/wp-json/wp/v2/posts` (sites without pretty permalinks).
- Responses send `Link: <…/wp-json/>; rel="https://api.w.org/"` like WordPress.

## Collections (posts, pages, categories, tags, users, media, comments)

- `page` (default 1), `per_page` (default 10, max 100), `offset`, `order` (`asc`|`desc`),
  `orderby`, `search`, `include`, `exclude`, `slug`; posts also `status`, `categories`, `tags`,
  `author`, `before`, `after`, `sticky`.
- Headers `X-WP-Total`, `X-WP-TotalPages`, and `Link` with `prev`/`next`.
- A page past the end returns 400 `rest_post_invalid_page_number` (posts/pages) as WordPress does.
- Anonymous users see only published content; `status` other than `publish` needs `edit_posts`.

## Single items

- `GET /wp/v2/posts/{id}`: 404 `rest_post_invalid_id` for a missing or non-viewable post.
- `_embed` and `_fields` query parameters are supported for posts and pages.

## Writes (authenticated)

- `POST /wp/v2/posts`, `POST|PUT|PATCH /wp/v2/posts/{id}`, `DELETE /wp/v2/posts/{id}`
  (`force=true` deletes, otherwise trashes). Same for pages.
- Unique slugs as `wp_unique_post_slug`; `post_modified`/`post_modified_gmt` updated;
  `post_name` from `sanitize_title`.
- 401 `rest_cannot_create` / 403 `rest_cannot_edit` as WordPress returns them.
