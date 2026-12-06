<?php
/**
 * Fixture credentials. These are not secrets: they exist so a recording of
 * fixtures/wp-6.8 can be replayed. See fixtures/wp-6.8/rest/NORMALISE.md.
 *
 * User passwords are bcrypt ($wp$2y$), which embeds a random salt. The recorder
 * recomputes one hash with a fixed salt (FIXTURE_BCRYPT_SETTING) and writes that
 * into wp_users. Application passwords in WordPress 6.8 use wp_fast_hash(), which
 * is deterministic, so the editor's password is hashed at runtime.
 */

const FIXTURE_USER_PASSWORD = 'password';
const FIXTURE_APP_USER = 'editor';
const FIXTURE_APP_PASSWORD = 'FixtureAppPassword0001';
const FIXTURE_APP_NAME = 'fixture';
const FIXTURE_APP_UUID = '00000000-0000-4000-8000-000000000001';
/** 2024-01-15 10:00:00 UTC */
const FIXTURE_APP_CREATED = 1705312800;
/**
 * bcrypt cost 10 and a 22-character salt. The last salt character is masked to
 * 2 bits by bcrypt, so the stored hash may show a different final salt character
 * than the one here; crypt() with this setting is still deterministic.
 */
const FIXTURE_BCRYPT_SETTING = '$2y$10$wpRustFixtureUserPass1';
