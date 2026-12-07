#!/usr/bin/env bash
# Record fixtures/wp-6.8 from WordPress 6.8 and MariaDB 11.4.
# Works with Docker on Linux and on macOS (Docker Desktop or OrbStack).
# Set KEEP_CONTAINERS=1 to leave the stack up after the script exits.
set -euo pipefail

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
export DOCKER_CLI_HINTS=false

compose() {
    docker compose \
        --project-directory "$ROOT" \
        --project-name wp-rust-fixtures \
        -f "$ROOT/scripts/fixtures/compose.yaml" \
        "$@"
}

cleanup() {
    local status=$?
    if [ "$status" -ne 0 ]; then
        echo "record.sh failed; container logs follow" >&2
        compose logs --no-color >&2 || true
    fi
    if [ "${KEEP_CONTAINERS:-0}" != "1" ]; then
        compose down -v --remove-orphans >/dev/null 2>&1 || true
    fi
    exit "$status"
}
trap cleanup EXIT

if ! command -v docker >/dev/null 2>&1; then
    echo "docker is required" >&2
    exit 1
fi
if ! docker compose version >/dev/null 2>&1; then
    echo "docker compose v2 is required" >&2
    exit 1
fi

normalise_dump() {
    local kind=$1
    local file=$2
    local tmp
    tmp=$(mktemp "${TMPDIR:-/tmp}/wp-rust-dump.XXXXXX")
    awk -v kind="$kind" '
        /^-- Dump completed/ { next }
        /^-- MariaDB dump/ { next }
        /^-- MySQL dump/ { next }
        /^-- Host:/ { next }
        /^-- Server version/ { next }
        {
            if (kind == "schema") {
                gsub(/ AUTO_INCREMENT=[0-9]+/, "")
            }
            print
        }
    ' "$file" >"$tmp"
    mv "$tmp" "$file"
}

mkdir -p "$ROOT/fixtures/wp-6.8/rest"
find "$ROOT/fixtures/wp-6.8/rest" -name '*.json' -delete

echo "Starting MariaDB 11.4 and WordPress 6.8..."
compose down -v --remove-orphans >/dev/null 2>&1 || true
compose up -d --wait db wordpress

echo "Waiting for WordPress files..."
ready=0
i=0
while [ "$i" -lt 90 ]; do
    if compose exec -T wordpress test -f /var/www/html/wp-config.php \
        && compose exec -T wordpress test -f /var/www/html/wp-includes/version.php \
        && compose run -T --rm --user 33:33 --entrypoint wp wpcli core version >/dev/null 2>&1
    then
        ready=1
        break
    fi
    i=$((i + 1))
    sleep 2
done
if [ "$ready" -ne 1 ]; then
    echo "WordPress container did not become ready" >&2
    exit 1
fi

version=$(compose run -T --rm --user 33:33 --entrypoint wp wpcli core version)
case "$version" in
    6.8*) ;;
    *)
        echo "expected WordPress 6.8.x, got $version" >&2
        exit 1
        ;;
esac
echo "Installing $version at http://wp.test..."
compose run -T --rm --user 33:33 --entrypoint sh wpcli /fixtures/configure.sh
compose run -T --rm --user 33:33 --entrypoint wp wpcli core install \
    --url=http://wp.test \
    --title='wp-rust fixtures' \
    --admin_user=admin \
    --admin_password=password \
    --admin_email=admin@wp.test \
    --skip-email

echo "Seeding fixture content..."
compose run -T --rm --user 33:33 --entrypoint sh wpcli /fixtures/seed.sh

echo "Recording REST responses..."
compose run -T --rm --user "$(id -u):$(id -g)" --entrypoint php wpcli /fixtures/record-rest.php

echo "Resetting volatile rows and dumping SQL..."
compose run -T --rm --user 33:33 --entrypoint wp wpcli eval-file /fixtures/fix-auth.php >/dev/null
compose exec -T db mariadb -uroot -proot wordpress <"$ROOT/scripts/fixtures/cleanup.sql"

schema="$ROOT/fixtures/wp-6.8/schema.sql"
sample="$ROOT/fixtures/wp-6.8/sample.sql"
compose exec -T db mariadb-dump \
    -uroot -proot \
    --skip-comments \
    --skip-dump-date \
    --skip-triggers \
    --single-transaction \
    --default-character-set=utf8mb4 \
    --no-data \
    wordpress >"$schema"
compose exec -T db mariadb-dump \
    -uroot -proot \
    --skip-comments \
    --skip-dump-date \
    --skip-triggers \
    --single-transaction \
    --default-character-set=utf8mb4 \
    --no-create-info \
    --skip-extended-insert \
    --complete-insert \
    --order-by-primary \
    wordpress >"$sample"

normalise_dump schema "$schema"
normalise_dump data "$sample"

cron=$(compose exec -T db mariadb -N -s -uroot -proot wordpress -e "SELECT option_value FROM wp_options WHERE option_name='cron'")
if [ "$cron" != 'a:1:{s:7:"version";i:2;}' ]; then
    echo "cron option was not pinned (got $cron)" >&2
    exit 1
fi

if ! grep -q 'CREATE TABLE `wp_posts`' "$schema"; then
    echo "schema.sql is missing wp_posts" >&2
    exit 1
fi
if grep -q 'INSERT INTO' "$schema"; then
    echo "schema.sql contains data" >&2
    exit 1
fi
if ! grep -q 'INSERT INTO `wp_posts`' "$sample"; then
    echo "sample.sql is missing posts" >&2
    exit 1
fi
if grep -q 'CREATE TABLE' "$sample"; then
    echo "sample.sql contains schema" >&2
    exit 1
fi
if grep -q 'FixtureAppPassword0001' "$sample"; then
    echo "sample.sql contains the application password plaintext" >&2
    exit 1
fi

echo "Recording write requests..."
mkdir -p "$ROOT/fixtures/wp-6.8/rest/writes"
chmod 777 "$ROOT/fixtures/wp-6.8/rest/writes"
compose run -T --rm --user 33:33 --entrypoint wp wpcli eval-file /fixtures/record-writes.php

echo "Recorded $schema, $sample, REST responses, and write snapshots."
