# AGENTS.md

You are working on **wp-rust**: WordPress rewritten in Rust. Read `reference/spec/README.md`
before changing behaviour.

## This project

- Rust workspace. `crates/wp-core` holds WordPress rules with no I/O; `crates/wp-server` holds
  HTTP. New crates (for example `crates/wp-db`) go under `crates/` and use workspace
  dependencies from the root `Cargo.toml`.
- Compatibility target: WordPress **6.8** on MariaDB/MySQL, the standard schema with table
  prefix `wp_` (configurable). When this repo and WordPress disagree, WordPress is right.
- Golden files in `fixtures/` are recorded from a real WordPress. Compare against them;
  never edit a golden file by hand to make a test pass.

## Rules

- Match WordPress behaviour exactly where the spec says "compatible": field names, field
  order is free, types, defaults, HTTP status codes, error codes (`rest_post_invalid_id` etc.),
  headers (`X-WP-Total`, `X-WP-TotalPages`, `Link`).
- No `unsafe`. No `unwrap()`/`expect()` in non-test code paths that handle requests.
- SQL through `sqlx` with bound parameters only. Never build SQL with string formatting from
  input. Table names come from the configured prefix, validated at startup.
- Every behaviour change ships with tests. Database tests read `WP_TEST_DATABASE_URL` and
  skip (with a printed note) when it is unset; CI sets it.
- Keep dependencies few and mainstream (tokio, axum, serde, sqlx, tracing). Ask before adding
  a large dependency.
- When the spec is silent or contradicts itself, do not guess: add the question to
  `reference/spec/QUESTIONS.md` and ask on the issue.

## Commands

```bash
cargo fmt --all
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
WP_TEST_DATABASE_URL=mysql://wp:wp@127.0.0.1:3306/wordpress_test cargo test --workspace
cargo run -p wp-server
```

A local database: `docker run -d --name wp-rust-db -p 3306:3306 -e MARIADB_DATABASE=wordpress_test
-e MARIADB_USER=wp -e MARIADB_PASSWORD=wp -e MARIADB_ROOT_PASSWORD=root mariadb:11.4`.

## Do not change

- `.archon/**`, `.github/**`, `rust-toolchain.toml` (ask on the issue first).
- `fixtures/**` golden files, except by re-recording them with the recording script.
- `Cargo.lock` only through `cargo` commands, never by hand.
