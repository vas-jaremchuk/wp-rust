#!/usr/bin/env bash
# Seed a throwaway WordPress 6.8 and record REST write snapshots.
# Does not rewrite schema.sql, sample.sql, or the GET fixtures.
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
        echo "record-writes.sh failed; container logs follow" >&2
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

mkdir -p "$ROOT/fixtures/wp-6.8/rest/writes"
chmod 777 "$ROOT/fixtures/wp-6.8/rest/writes"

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

echo "Recording write requests..."
compose run -T --rm --user 33:33 --entrypoint wp wpcli eval-file /fixtures/record-writes.php

echo "Recorded fixtures/wp-6.8/rest/writes."
