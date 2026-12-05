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

## Layout

| Path | What |
|---|---|
| `crates/wp-core` | Domain types and WordPress rules (slugs, hashes, PHP serialization, capabilities); no I/O |
| `crates/wp-server` | HTTP: REST API routes, auth, later the front end |
| `reference/spec/` | What "compatible" means; the contract every issue is measured against |
| `fixtures/` | Golden data recorded from a real WordPress (schema, sample content, REST responses) |
| `.archon/` | Factory configuration |
