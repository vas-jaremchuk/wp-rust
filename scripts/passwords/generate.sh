#!/usr/bin/env bash
# Generate crates/wp-core/tests/password_vectors.json with WordPress 6.8.3.
# Requires Docker. The image is the official wordpress:6.8.3 PHP 8.3 build,
# which ships the sodium extension wp_fast_hash needs.
set -euo pipefail

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
IMAGE="${WP_PASSWORD_IMAGE:-wordpress:6.8.3-php8.3-apache}"
OUT="${1:-$ROOT/crates/wp-core/tests/password_vectors.json}"

if ! command -v docker >/dev/null 2>&1; then
    echo "docker is required to run WordPress 6.8.3" >&2
    exit 1
fi

case "$OUT" in
    "$ROOT"/*) OUT_IN_CONTAINER="/src/${OUT#"$ROOT"/}" ;;
    *)
        echo "output path must be inside $ROOT" >&2
        exit 1
        ;;
esac

mkdir -p "$(dirname -- "$OUT")"

docker run --rm --entrypoint php \
    -v "$ROOT:/src" \
    -w /src \
    "$IMAGE" \
    scripts/passwords/generate.php /usr/src/wordpress "$OUT_IN_CONTAINER"
