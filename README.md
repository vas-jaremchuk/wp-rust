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

## Check

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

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
| `crates/wp-server` | HTTP: REST API routes, auth, later the front end |
| `reference/spec/` | What "compatible" means; the contract every issue is measured against |
| `fixtures/` | Golden data recorded from a real WordPress (schema, sample content, REST responses) |
| `.archon/` | Factory configuration |
