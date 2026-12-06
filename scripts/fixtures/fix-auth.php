<?php
/**
 * Replace random password hashes and the editor application password with
 * fixed fixture values. Safe to run again after REST requests, which update
 * last_used and last_ip on the application password.
 */

require __DIR__ . '/fixture-auth.php';

global $wpdb;

$prehash = base64_encode(hash_hmac('sha384', FIXTURE_USER_PASSWORD, 'wp-sha384', true));
$user_hash = '$wp' . crypt($prehash, FIXTURE_BCRYPT_SETTING);
if (!is_string($user_hash) || !str_starts_with($user_hash, '$wp$2y$') || !wp_check_password(FIXTURE_USER_PASSWORD, $user_hash)) {
    WP_CLI::error('fixture user password hash does not verify');
}

$user_ids = $wpdb->get_col("SELECT ID FROM {$wpdb->users} ORDER BY ID");
if (!is_array($user_ids) || $user_ids === []) {
    WP_CLI::error('no users to rehash');
}
foreach ($user_ids as $user_id) {
    $updated = $wpdb->update(
        $wpdb->users,
        ['user_pass' => $user_hash],
        ['ID' => (int) $user_id],
        ['%s'],
        ['%d']
    );
    if ($updated === false) {
        WP_CLI::error('failed to set password hash for user ' . (int) $user_id);
    }
    clean_user_cache((int) $user_id);
}

$editor = get_user_by('login', FIXTURE_APP_USER);
if (!$editor instanceof WP_User) {
    WP_CLI::error('editor user is missing');
}

$app_plain = preg_replace('/[^a-z\d]/i', '', FIXTURE_APP_PASSWORD);
$app_hash = WP_Application_Passwords::hash_password($app_plain);
if (!WP_Application_Passwords::check_password($app_plain, $app_hash)) {
    WP_CLI::error('fixture application password hash does not verify');
}

$stored = update_user_meta($editor->ID, WP_Application_Passwords::USERMETA_KEY_APPLICATION_PASSWORDS, [
    [
        'uuid' => FIXTURE_APP_UUID,
        'app_id' => '',
        'name' => FIXTURE_APP_NAME,
        'password' => $app_hash,
        'created' => FIXTURE_APP_CREATED,
        'last_used' => null,
        'last_ip' => null,
    ],
]);
if ($stored === false) {
    $current = get_user_meta($editor->ID, WP_Application_Passwords::USERMETA_KEY_APPLICATION_PASSWORDS, true);
    $same = is_array($current)
        && isset($current[0]['uuid'], $current[0]['password'], $current[0]['last_used'], $current[0]['last_ip'])
        && $current[0]['uuid'] === FIXTURE_APP_UUID
        && $current[0]['password'] === $app_hash
        && $current[0]['last_used'] === null
        && $current[0]['last_ip'] === null;
    if (!$same) {
        WP_CLI::error('failed to store the fixture application password');
    }
}

update_network_option(get_main_network_id(), WP_Application_Passwords::OPTION_KEY_IN_USE, true);

WP_CLI::log('fixture passwords written');
