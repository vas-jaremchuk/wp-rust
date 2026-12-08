#!/usr/bin/env bash
# Install a blank database with wp-rust, then ask PHP WordPress 6.8 whether
# that database is installed, the admin password matches, and db_version is
# the 6.8 value. Docker is required. The admin password below is a fixture,
# like the passwords in record.sh, not a secret.
# Set KEEP_CONTAINERS=1 to leave MariaDB and WordPress running afterwards.
set -euo pipefail

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
export DOCKER_CLI_HINTS=false

NETWORK=wp-rust-verify
DB_CONTAINER=wp-rust-verify-db
WP_CONTAINER=wp-rust-verify-wp

ADMIN_USER=admin
ADMIN_PASSWORD=password
ADMIN_EMAIL=admin@example.com
SITE_URL=http://localhost
SITE_TITLE=wp-rust
DB_VERSION=60421

cleanup() {
    local status=$?
    if [ "${KEEP_CONTAINERS:-0}" != "1" ]; then
        docker rm -f "$WP_CONTAINER" "$DB_CONTAINER" >/dev/null 2>&1 || true
        docker network rm "$NETWORK" >/dev/null 2>&1 || true
    fi
    exit "$status"
}
trap cleanup EXIT

if ! command -v docker >/dev/null 2>&1; then
    echo "docker is required" >&2
    exit 1
fi

docker rm -f "$WP_CONTAINER" "$DB_CONTAINER" >/dev/null 2>&1 || true
docker network rm "$NETWORK" >/dev/null 2>&1 || true
docker network create "$NETWORK" >/dev/null

echo "Starting MariaDB 11.4..."
docker run -d --name "$DB_CONTAINER" --network "$NETWORK" \
    -p 127.0.0.1::3306 \
    -e MARIADB_DATABASE=wordpress \
    -e MARIADB_USER=wp \
    -e MARIADB_PASSWORD=wp \
    -e MARIADB_ROOT_PASSWORD=root \
    -e TZ=UTC \
    mariadb:11.4 \
    --character-set-server=utf8mb4 \
    --collation-server=utf8mb4_unicode_ci >/dev/null

ready=0
i=0
while [ "$i" -lt 60 ]; do
    if docker exec "$DB_CONTAINER" healthcheck.sh --connect --innodb_initialized >/dev/null 2>&1; then
        ready=1
        break
    fi
    i=$((i + 1))
    sleep 2
done
if [ "$ready" -ne 1 ]; then
    echo "MariaDB did not become ready" >&2
    docker logs "$DB_CONTAINER" >&2 || true
    exit 1
fi

port=$(docker port "$DB_CONTAINER" 3306/tcp | head -n 1 | sed 's/.*://')
if [ -z "$port" ]; then
    echo "could not read the published MariaDB port" >&2
    exit 1
fi

echo "Installing with wp-rust on 127.0.0.1:$port..."
(
    cd "$ROOT"
    DB_NAME=wordpress \
        DB_USER=wp \
        DB_PASSWORD=wp \
        DB_HOST="127.0.0.1:$port" \
        DB_CHARSET=utf8mb4 \
        WP_TABLE_PREFIX=wp_ \
        cargo run -p wp-db --bin wp-install --locked -- \
            --url "$SITE_URL" \
            --title "$SITE_TITLE" \
            --admin-user "$ADMIN_USER" \
            --admin-password "$ADMIN_PASSWORD" \
            --admin-email "$ADMIN_EMAIL" \
            --public 1 \
            --sample-content 1
)

echo "Starting WordPress files for wp-cli..."
docker run -d --name "$WP_CONTAINER" --network "$NETWORK" \
    -e WORDPRESS_DB_HOST="$DB_CONTAINER" \
    -e WORDPRESS_DB_USER=wp \
    -e WORDPRESS_DB_PASSWORD=wp \
    -e WORDPRESS_DB_NAME=wordpress \
    -e WORDPRESS_TABLE_PREFIX=wp_ \
    -e TZ=UTC \
    wordpress:6.8-php8.3-apache >/dev/null

ready=0
i=0
while [ "$i" -lt 90 ]; do
    if docker exec "$WP_CONTAINER" test -f /var/www/html/wp-config.php \
        && docker exec "$WP_CONTAINER" test -f /var/www/html/wp-includes/version.php
    then
        ready=1
        break
    fi
    i=$((i + 1))
    sleep 2
done
if [ "$ready" -ne 1 ]; then
    echo "WordPress files did not become ready" >&2
    docker logs "$WP_CONTAINER" >&2 || true
    exit 1
fi

wp() {
    docker run --rm --network "$NETWORK" --volumes-from "$WP_CONTAINER" \
        --user 33:33 \
        --entrypoint wp \
        -e WORDPRESS_DB_HOST="$DB_CONTAINER" \
        -e WORDPRESS_DB_USER=wp \
        -e WORDPRESS_DB_PASSWORD=wp \
        -e WORDPRESS_DB_NAME=wordpress \
        -e WORDPRESS_TABLE_PREFIX=wp_ \
        -e TZ=UTC \
        wordpress:cli-php8.3 \
        --path=/var/www/html \
        "$@"
}

echo "Checking the database with wordpress:cli-php8.3..."
wp core is-installed
wp user check-password "$ADMIN_USER" "$ADMIN_PASSWORD"
version=$(wp option get db_version)
version=${version//$'\r'/}
if [ "$version" != "$DB_VERSION" ]; then
    echo "expected db_version $DB_VERSION, got $version" >&2
    exit 1
fi

echo "wp-rust install verified: is-installed, password, db_version $version"
