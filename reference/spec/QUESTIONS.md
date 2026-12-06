# Open questions

Add a question with the issue number and date. The maintainer answers here or on the issue.

- **2026-12-06, issue 1.** The fixture task asks for 25 posts, 1 sticky, 2 drafts, and 1 private, and does not say whether the stock "Hello world!" post, "Sample Page", and first comment are kept. The recorder deletes those defaults. The 25 posts are the whole `post` set: 22 published (the first is sticky), 2 drafts, and 1 private. Uncategorized stays as the default category with no posts; News, Guides, and Releases are the three categories the posts use. Confirm if later tests should assume that shape.

- **2026-12-06, issue 1.** WordPress accepts application passwords on plain HTTP only when `wp_is_application_passwords_supported()` is true (`is_ssl()` or `WP_ENVIRONMENT_TYPE=local`). The fixture site is `http://wp.test`, so the recorder sets `WP_ENVIRONMENT_TYPE` to `local` in `wp-config.php` (not in the database dump) before the authenticated draft request. Should wp-rust enforce the same HTTPS-or-local gate?
