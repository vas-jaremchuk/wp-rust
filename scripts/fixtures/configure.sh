#!/bin/sh
# Pin wp-config values before WordPress runs. Salts are not secret; they keep
# any salt-derived row stable. Local environment lets application passwords
# work on http://wp.test. Cron and outbound HTTP are disabled so install and
# REST requests do not stamp the clock into the database.
set -eu

for key in AUTH_KEY SECURE_AUTH_KEY LOGGED_IN_KEY NONCE_KEY AUTH_SALT SECURE_AUTH_SALT LOGGED_IN_SALT NONCE_SALT; do
    wp config set "$key" "wp-rust-fixture-${key}" >/dev/null
done
wp config set WP_ENVIRONMENT_TYPE local >/dev/null
wp config set DISABLE_WP_CRON true --raw >/dev/null
wp config set WP_HTTP_BLOCK_EXTERNAL true --raw >/dev/null
wp config set AUTOMATIC_UPDATER_DISABLED true --raw >/dev/null
