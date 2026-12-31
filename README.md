# wp-rust

WordPress, rewritten in Rust. The goal is a server that works on an existing WordPress
database and answers WordPress's REST API the way WordPress 6.8 does, so existing
sites, headless front ends and API clients can switch to it without changes.

Status: starter. The work is planned as GitHub issues and built by an
[Archon](https://archon.diy) software factory (see `docs/archon-factory.md`).

## Run

```bash
cargo run -p wp-server            # http://127.0.0.1:8080/wp-json
WP_LISTEN=0.0.0.0:9000 cargo run -p wp-server
```

## Admin

The admin UI is a React app in `admin/` (Node.js 24). Rust tests do not build
or run it. `wp-server` serves the built files at `/wp-admin/` from
`WP_ADMIN_DIR` (default `admin/dist`, relative to the process working
directory). `/wp-admin` redirects there.

```bash
npm --prefix admin ci
npm --prefix admin test
npm --prefix admin run build
cargo run -p wp-server
```

Open `http://127.0.0.1:8080/wp-admin/`. On a database that is not installed
yet, every admin route opens the setup wizard at `/wp-admin/setup` (see
[Set up from the browser](#set-up-from-the-browser)). After install, log in
with the site username and password. The dashboard shows the site title plus
counts of published posts, published pages, and draft posts. The application
password from login stays in `sessionStorage` for that tab and is sent as
`Authorization: Basic`.

To work on the UI against a running server, set `WP_ADMIN_ORIGIN` to the Vite
origin. The dev app calls `http://127.0.0.1:8080` unless `VITE_API_URL` is set.

```bash
WP_ADMIN_ORIGIN=http://localhost:5173 cargo run -p wp-server
npm --prefix admin run dev
```

Then open `http://localhost:5173/wp-admin/` and log in the same way. The
origin has to match `WP_ADMIN_ORIGIN` exactly, including `localhost` versus
`127.0.0.1`.

## Check

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

## Install an empty database

`wp-server install` creates a WordPress 6.8 schema and the first administrator
on a database PHP has not installed. Connection settings are the usual
`wp-config.php` names (`DB_NAME`, `DB_USER`, `DB_PASSWORD`, `DB_HOST`,
`DB_CHARSET`, `WP_TABLE_PREFIX`). The command prints the admin login URL.
Omit `--admin-password` to type the password on stdin (the terminal echoes
that line). `--sample-content` also writes the Hello world post, the sample
page, the first comment, and the draft privacy policy. Without that flag the
install still creates the Uncategorized category and the administrator.

```bash
DB_NAME=wordpress DB_USER=wp DB_PASSWORD=wp DB_HOST=127.0.0.1:3306 \
  cargo run -p wp-server --locked -- install \
  --url http://localhost \
  --title 'wp-rust' \
  --admin-user admin \
  --admin-email admin@example.com \
  --admin-password password \
  --sample-content
```

That prints `http://localhost/wp-login.php`. A second run prints
`already installed` and does not change the database.

The same install is available over HTTP while the database has no site.
`GET /wp-json/wp-rust/v1/setup` returns `{"installed":false,"needs_token":true}`.
`POST /wp-json/wp-rust/v1/setup` with `title`, `url`, `admin_user`,
`admin_email`, `admin_password`, `public`, `sample_content`, and `token`
returns 201 and the login URL. When `wp-server` starts against a database that
is not installed, it generates a setup token (or uses `WP_SETUP_TOKEN`) and
logs it once as `Setup token:`. The POST must send that token. Other routes
answer 503 `wp_rust_not_installed` and point at `/wp-admin/setup` until the
install finishes. `/healthz` stays available. A second POST is 409
`wp_rust_already_installed`. A missing or wrong token is 403
`wp_rust_invalid_setup_token`. The password and the token are not written into
error bodies.

### Set up from the browser

Build the admin once, then start `wp-server` against a database PHP has not
installed. The process logs one line containing `Setup token:`.

```bash
npm --prefix admin ci
npm --prefix admin run build
DB_NAME=wordpress DB_USER=wp DB_PASSWORD=wp DB_HOST=127.0.0.1:3306 \
  cargo run -p wp-server
```

Open `http://127.0.0.1:8080/wp-admin/`. The app sends you to
`/wp-admin/setup`. On the welcome step, paste the token from that log line.
Continue, fill in the site title, the site URL (prefilled from the address
bar), the administrator username, password, and email, and choose search-engine
visibility and whether to add sample content. Install. The password is kept
only in the page until the request finishes. The success screen has **Log in**,
which opens `/wp-admin/login`. Sign in with the username and password you just
chose. Once the site is installed, `/wp-admin/setup` opens the login screen
instead of the wizard.

`wp-db`'s `wp-install` binary does the same database work with `--public` and
`--sample-content 1|0` (sample content defaults to on):

```bash
DB_NAME=wordpress DB_USER=wp DB_PASSWORD=wp DB_HOST=127.0.0.1:3306 \
  cargo run -p wp-db --bin wp-install --locked -- \
  --url http://localhost \
  --title 'wp-rust' \
  --admin-user admin \
  --admin-password password \
  --admin-email admin@example.com
```

For `wp-install`, `--public 0` turns the site private and `--sample-content 0`
skips the Hello world post, sample page, first comment, and draft privacy
policy. The Uncategorized category is always created. A second run prints
`already installed` and does not change the database.

`scripts/fixtures/verify-install.sh` checks that result with PHP. It starts
MariaDB 11.4, installs with the command above, then runs `wp core is-installed`,
`wp user check-password`, and `wp option get db_version` from the
`wordpress:cli-php8.3` image. Docker is required. The admin password in that
script is `password`, the same fixture login, not a secret.

## End-to-end admin test

`scripts/ci-admin.sh` builds the admin and `wp-server`, then runs the Playwright
journey in `admin/e2e/` in Chromium. The browser reads the setup token from
the server log, finishes the setup wizard, logs in, creates a category, a tag,
and a post that uses both, publishes it, and checks
`/wp-json/wp/v2/posts`. It then edits and trashes that post, creates a page
with a parent, and logs out. The script exits non-zero if any of that fails.

Node.js 24 is required. The script downloads the Playwright Chromium build on
first run.

With Docker (Docker Desktop, OrbStack, or the Linux engine), and without
`WP_TEST_DATABASE_URL`, the script starts MariaDB 11.4 on an empty database,
bound to `127.0.0.1` only, and removes that container when it exits, including
after a failure.

When `WP_TEST_DATABASE_URL` is set (`mysql://user:password@host:port/database`),
the script does not start a database container. It creates an empty database
named `wp_rust_admin_e2e` on that server when the login is allowed to, and
drops it afterwards. When that login cannot create a database, and the named
database already has tables, it installs with a throwaway table prefix and
drops those tables afterwards. Existing tables under the URL's database name
are left in place. A `mysql` or `mariadb` client on `PATH` is used for that
cleanup; otherwise the script runs the client from the `mariadb:11.4` image,
which needs Docker.

```bash
scripts/ci-admin.sh
WP_TEST_DATABASE_URL=mysql://wp:wp@127.0.0.1:3306/wordpress_test scripts/ci-admin.sh
```

The administrator password in that run is `E2e-pass-word-1`. It is a fixture,
like the passwords in `scripts/fixtures/record.sh`, not a secret.

## Fixtures

`fixtures/wp-6.8/` is a recording of WordPress 6.8 on MariaDB 11.4: table
structure (`schema.sql`), sample rows (`sample.sql`), and REST responses
(`rest/*.json`) for the requests in `rest/requests.txt`. Fields that move
between runs, and fields a comparison should ignore, are listed in
`fixtures/wp-6.8/rest/NORMALISE.md`.

Re-record after a WordPress upgrade, or when the request list changes. Docker
is required (Docker Desktop, OrbStack, or the Linux engine). The script pulls
`wordpress:6.8-php8.3-apache`, `wordpress:cli-php8.3`, and `mariadb:11.4`, and
does not publish host ports.

```bash
scripts/fixtures/record.sh
```

`KEEP_CONTAINERS=1` leaves the stack up after the script exits, including when a
run fails. Fixture logins
`admin`, `author`, `editor`, and `subscriber` all use the password `password`.
The editor's application password is `FixtureAppPassword0001`. They are part of
the fixture, not secrets. The same details are in `NORMALISE.md`.

## Layout

| Path | What |
|---|---|
| `crates/wp-core` | Domain types and WordPress rules (slugs, hashes, PHP serialization, capabilities); no I/O |
| `crates/wp-server` | HTTP: REST API routes, auth, and the built admin at `/wp-admin/` |
| `admin/` | React admin (react-admin): setup wizard, login, dashboard, posts, pages, terms, users |
| `reference/spec/` | What "compatible" means; the contract every issue is measured against |
| `fixtures/` | Golden data recorded from a real WordPress (schema, sample content, REST responses) |
| `.archon/` | Factory configuration |

## License

wp-rust is free software, licensed under the GNU General Public License,
version 2 or (at your option) any later version (`GPL-2.0-or-later`), the
same license as WordPress. See [LICENSE](LICENSE).
