<?php
/**
 * Generate WordPress 6.8 password test vectors.
 *
 * Loads class-phpass.php and the password functions from a WordPress 6.8 tree
 * and writes crates/wp-core/tests/password_vectors.json. No database.
 *
 *   php scripts/passwords/generate.php /path/to/wordpress crates/wp-core/tests/password_vectors.json
 *
 * scripts/passwords/generate.sh runs this against the official wordpress:6.8.3
 * image. WordPress itself is at /usr/src/wordpress in that image.
 */

declare(strict_types=1);

if ($argc !== 3) {
    fwrite(STDERR, "usage: generate.php WP_ROOT OUT.json\n");
    exit(1);
}

$wpRoot = rtrim($argv[1], '/');
$outPath = $argv[2];

if (!is_file($wpRoot . '/wp-includes/version.php')) {
    fwrite(STDERR, "not a WordPress tree: $wpRoot\n");
    exit(1);
}
if (!extension_loaded('sodium')) {
    fwrite(STDERR, "the sodium extension is required (wp_fast_hash)\n");
    exit(1);
}

define('ABSPATH', $wpRoot . '/');
define('WPINC', 'wp-includes');

/**
 * WordPress applies filters around hashing. The default is the first argument.
 *
 * @param mixed $value
 * @return mixed
 */
function apply_filters($hook, $value, ...$args)
{
    return $value;
}

require ABSPATH . WPINC . '/version.php';
require ABSPATH . WPINC . '/class-phpass.php';
require_password_api(ABSPATH . WPINC . '/pluggable.php', array(
    'wp_hash_password',
    'wp_check_password',
    'wp_password_needs_rehash',
));
require_password_api(ABSPATH . WPINC . '/functions.php', array(
    'wp_fast_hash',
    'wp_verify_fast_hash',
));

if (!isset($wp_version) || !is_string($wp_version) || !str_starts_with($wp_version, '6.8')) {
    fwrite(STDERR, 'expected WordPress 6.8, found ' . var_export($wp_version ?? null, true) . "\n");
    exit(1);
}

assert_live_wordpress_matches_6_8();

$cases = array();
$salt = hex2bin('00112233445566778899aabbccddeeff');
$saltHi = hex2bin('ffffffffffffffffffffffffffffffff');
$fixtureSalt = bcrypt_decode_salt('wpRustFixtureUserPass1');
if ($fixtureSalt === null) {
    fwrite(STDERR, "fixture bcrypt salt did not decode\n");
    exit(1);
}

$passwords = array(
    'password' => 'password',
    'empty' => '',
    'phrase' => 'correct horse battery staple',
    'unicode' => "pässwörd😀",
    'spaces' => '  password  ',
    'formfeed' => "\x0cpassword",
    'vtable' => "\x0bpassword\x0b",
    'nul-edges' => "\0password\0",
    'long80' => str_repeat('a', 80),
    'len72' => str_repeat('b', 72),
    'len73' => str_repeat('c', 73),
    'app' => 'FixtureAppPassword0001',
);

foreach (array('password', 'empty', 'phrase', 'unicode', 'spaces', 'formfeed', 'vtable', 'nul-edges', 'long80', 'app') as $name) {
    $password = $passwords[$name];
    $hash = wp_bcrypt_hash($password, $salt, 10);
    add_case($cases, "wp-$name", $password, $hash, bin2hex($salt));
    if ($password !== '' && $name !== 'spaces' && $name !== 'vtable' && $name !== 'nul-edges') {
        add_case($cases, "wp-$name-wrong", $password . '!', $hash);
    }
}

// Trim is applied by hash() and not by check(). The untrimmed password does
// not verify; the trimmed password does, and both fixed-salt hashes match.
add_case($cases, 'wp-spaces-trimmed', 'password', wp_bcrypt_hash('  password  ', $salt, 10), bin2hex($salt));
add_case($cases, 'wp-vtable-trimmed', 'password', wp_bcrypt_hash("\x0bpassword\x0b", $salt, 10), bin2hex($salt));
add_case($cases, 'wp-nul-edges-trimmed', 'password', wp_bcrypt_hash("\0password\0", $salt, 10), bin2hex($salt));

$high = wp_bcrypt_hash($passwords['unicode'], $saltHi, 10);
add_case($cases, 'wp-unicode-high-salt', $passwords['unicode'], $high, bin2hex($saltHi));

$cost4 = wp_bcrypt_hash('password', $salt, 4);
add_case($cases, 'wp-cost-4', 'password', $cost4);
$cost12 = wp_bcrypt_hash('password', $salt, 12);
add_case($cases, 'wp-cost-12', 'password', $cost12);

$fixture = wp_bcrypt_hash('password', $fixtureSalt, 10);
add_case($cases, 'wp-fixture-user', 'password', $fixture, bin2hex($fixtureSalt));

// Plain bcrypt, including the variants password_verify accepts.
foreach (array('2y', '2a', '2b') as $variant) {
    $hash = plain_bcrypt('password', $salt, 10, $variant);
    add_case($cases, "bcrypt-$variant", 'password', $hash);
    add_case($cases, "bcrypt-$variant-wrong", 'wrong', $hash);
}
add_case($cases, 'bcrypt-cost-12', 'password', plain_bcrypt('password', $salt, 12, '2y'));
add_case($cases, 'bcrypt-long80', $passwords['long80'], plain_bcrypt($passwords['long80'], $salt, 10, '2y'));
add_case($cases, 'bcrypt-long80-prefix72', str_repeat('a', 72), plain_bcrypt($passwords['long80'], $salt, 10, '2y'));
add_case($cases, 'bcrypt-long80-prefix71', str_repeat('a', 71), plain_bcrypt($passwords['long80'], $salt, 10, '2y'));
add_case($cases, 'bcrypt-len72', $passwords['len72'], plain_bcrypt($passwords['len72'], $salt, 10, '2y'));
add_case($cases, 'bcrypt-len73', $passwords['len73'], plain_bcrypt($passwords['len73'], $salt, 10, '2y'));
add_case($cases, 'bcrypt-len73-prefix72', str_repeat('c', 72), plain_bcrypt($passwords['len73'], $salt, 10, '2y'));

$highByte = "\xff\xfe";
$highHash = plain_bcrypt($highByte, $salt, 10, '2y');
add_case($cases, 'bcrypt-high-bytes', $highByte, $highHash);

// NUL is a C-string terminator for crypt(). Record PHP's answers.
$nulHash = plain_bcrypt("a\0b", $salt, 10, '2y');
add_case($cases, 'bcrypt-nul-embedded', "a\0b", $nulHash);
add_case($cases, 'bcrypt-nul-as-prefix', 'a', $nulHash);
add_case($cases, 'bcrypt-nul-only-prefix', "a\0", $nulHash);
$emptyBcrypt = plain_bcrypt('', $salt, 10, '2y');
add_case($cases, 'bcrypt-empty', '', $emptyBcrypt);
add_case($cases, 'bcrypt-only-nul', "\0", $emptyBcrypt);

// phpass portable hashes. Count character '5' is 2^7 rounds; 'B' is 2^13
// (the WordPress default from PasswordHash(8, true)).
$hasher = new PasswordHash(8, true);
foreach (array(
    'P-default' => '$P$Bsaltsalt',
    'P-min' => '$P$5saltsalt',
    'H-default' => '$H$Bsaltsalt',
    'H-min' => '$H$5otherslt',
) as $name => $setting) {
    $hash = $hasher->crypt_private('password', $setting);
    if (!is_string($hash) || strlen($hash) !== 34 || $hash[0] === '*') {
        fwrite(STDERR, "phpass crypt_private failed for $name: " . var_export($hash, true) . "\n");
        exit(1);
    }
    add_case($cases, "phpass-$name", 'password', $hash);
    add_case($cases, "phpass-$name-wrong", 'wrong', $hash);
    add_case($cases, "phpass-$name-empty", '', $hash);
}

add_case($cases, 'phpass-app-legacy', 'FixtureAppPassword0001', $hasher->crypt_private('FixtureAppPassword0001', '$P$Bappsalt!'));
add_case($cases, 'phpass-unicode', $passwords['unicode'], $hasher->crypt_private($passwords['unicode'], '$P$Bsaltsalt'));

// Legacy MD5. Anything stored at 32 bytes or fewer takes this path.
foreach (array('password', 'empty', 'unicode', 'phrase') as $name) {
    $password = $passwords[$name];
    $hash = md5($password);
    add_case($cases, "md5-$name", $password, $hash);
    if ($password !== '') {
        add_case($cases, "md5-$name-wrong", 'nope', $hash);
    }
}
add_case($cases, 'md5-uppercase', 'password', strtoupper(md5('password')));
add_case($cases, 'md5-short', 'password', substr(md5('password'), 0, 31));
$long = str_repeat('d', 4097);
add_case($cases, 'md5-over-limit', $long, md5($long));

// Application passwords. wp_fast_hash is deterministic.
foreach (array('password', 'empty', 'app', 'unicode', 'phrase') as $name) {
    $password = $passwords[$name];
    $hash = wp_fast_hash($password);
    add_case($cases, "generic-$name", $password, $hash);
    add_case($cases, "generic-$name-wrong", $password === '' ? 'x' : $password . 'x', $hash);
}

// Malformed stored values. check() is false; needs_rehash follows WordPress
// except where wp_password_needs_rehash throws (empty remainder of `$wp`).
$malformed = array(
    'empty-hash' => '',
    'star' => '*',
    'garbage' => 'not-a-hash',
    'wp-bare' => '$wp',
    'wp-dollar' => '$wp$',
    'wp-truncated' => '$wp$2y$10$',
    'wp-bad-body' => '$wp$not-bcrypt-but-long-enough-to-pass-the-md5-length-check',
    'phpass-short' => '$P$',
    'phpass-bad-count' => '$P$4saltsalt' . 'xxxxxxxxxxxxxxxxxxxxxx',
    'phpass-short-salt' => '$P$Bshortxxxxxxxxxxxxxxxxxxxx',
    'generic-empty' => '$generic$',
    'generic-bad' => '$generic$!!!!',
    'bcrypt-truncated' => '$2y$10$',
    'thirty-two-as' => str_repeat('a', 32),
);
foreach ($malformed as $name => $hash) {
    add_case($cases, "bad-$name", 'password', $hash);
}

// A 32-byte prefix of a real bcrypt hash is MD5, not bcrypt.
$real = wp_bcrypt_hash('password', $salt, 10);
add_case($cases, 'wp-truncated-to-md5-length', 'password', substr($real, 0, 32));

$over = str_repeat('e', 4097);
add_case($cases, 'hash-over-limit', $over, '*', null, true);
$atLimit = str_repeat('f', 4096);
add_case($cases, 'hash-at-limit', $atLimit, wp_bcrypt_hash($atLimit, $salt, 10), bin2hex($salt));

// needs_rehash edges that are not also successful checks.
$filler = str_repeat('A', 53);
foreach (array(
    'rehash-2y-10-filler' => '$wp$2y$10$' . $filler,
    'rehash-2a-10-filler' => '$wp$2a$10$' . $filler,
    'rehash-2b-10-filler' => '$wp$2b$10$' . $filler,
    'rehash-2x-10-filler' => '$wp$2x$10$' . $filler,
    'rehash-2y-04-filler' => '$wp$2y$04$' . $filler,
    'rehash-2y-10-short' => '$wp$2y$10$short',
    'rehash-plain-2y' => '$2y$10$' . $filler,
) as $name => $hash) {
    add_case($cases, $name, 'password', $hash);
}

$document = array(
    'wordpress' => $wp_version,
    'generated_by' => 'scripts/passwords/generate.php',
    'cases' => $cases,
);

$json = json_encode($document, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE | JSON_THROW_ON_ERROR);
if (file_put_contents($outPath, $json . "\n") === false) {
    fwrite(STDERR, "could not write $outPath\n");
    exit(1);
}
fwrite(STDERR, 'wrote ' . count($cases) . " cases for WordPress $wp_version\n");

/**
 * @param array<int, array<string, mixed>> $cases
 */
function add_case(array &$cases, string $id, string $password, string $hash, ?string $saltHex = null, bool $hashFn = false): void
{
    $case = array(
        'id' => $id,
        'hash' => $hash,
        'ok' => expected_ok($password, $hash),
        'needs_rehash' => expected_needs_rehash($hash),
    );
    if (preg_match('//u', $password) === 1) {
        $case['password'] = $password;
    } else {
        $case['password_b64'] = base64_encode($password);
    }
    if ($saltHex !== null) {
        $case['salt_hex'] = $saltHex;
    }
    if ($hashFn) {
        $case['hash_fn'] = true;
    }
    $cases[] = $case;
}

function expected_ok(string $password, string $hash): bool
{
    if (str_starts_with($hash, '$H$')) {
        return (new PasswordHash(8, true))->CheckPassword($password, $hash);
    }
    if (str_starts_with($hash, '$generic$')) {
        return wp_verify_fast_hash($password, $hash);
    }
    return wp_check_password($password, $hash);
}

function expected_needs_rehash(string $hash): bool
{
    try {
        return wp_password_needs_rehash($hash);
    } catch (Throwable $error) {
        // `$wp` with an empty remainder makes password_needs_rehash throw.
        // The Rust function returns true instead of an error.
        fwrite(STDERR, 'needs_rehash threw for ' . json_encode($hash) . ': ' . $error->getMessage() . "\n");
        return true;
    }
}

function wp_bcrypt_hash(string $password, string $salt16, int $cost): string
{
    if (strlen($password) > 4096) {
        return '*';
    }
    $prehash = base64_encode(hash_hmac('sha384', trim($password), 'wp-sha384', true));
    $setting = sprintf('$2y$%02d$', $cost) . bcrypt_encode_salt($salt16);
    $hashed = crypt($prehash, $setting);
    if (!is_string($hashed) || strlen($hashed) !== 60 || !str_starts_with($hashed, '$2y$')) {
        throw new RuntimeException('crypt failed for a $wp hash: ' . var_export($hashed, true));
    }
    $stored = '$wp' . $hashed;
    $trimmed = trim($password);
    if (strlen($trimmed) <= 4096 && !wp_check_password($trimmed, $stored)) {
        throw new RuntimeException('fixed-salt $wp hash did not verify');
    }
    return $stored;
}

function plain_bcrypt(string $password, string $salt16, int $cost, string $variant): string
{
    $setting = sprintf('$%s$%02d$', $variant, $cost) . bcrypt_encode_salt($salt16);
    $hashed = crypt($password, $setting);
    if (!is_string($hashed) || strlen($hashed) !== 60) {
        throw new RuntimeException('crypt failed for plain bcrypt: ' . var_export($hashed, true));
    }
    return $hashed;
}

function bcrypt_encode_salt(string $raw): string
{
    if (strlen($raw) !== 16) {
        throw new RuntimeException('bcrypt salt must be 16 bytes');
    }
    $alphabet = './ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789';
    $encoded = '';
    $index = 0;
    while (true) {
        $c1 = ord($raw[$index++]);
        $encoded .= $alphabet[$c1 >> 2];
        $c1 = ($c1 & 0x03) << 4;
        if ($index >= 16) {
            $encoded .= $alphabet[$c1];
            break;
        }
        $c2 = ord($raw[$index++]);
        $c1 |= ($c2 >> 4);
        $encoded .= $alphabet[$c1];
        $c1 = ($c2 & 0x0f) << 2;
        if ($index >= 16) {
            $encoded .= $alphabet[$c1];
            break;
        }
        $c2 = ord($raw[$index++]);
        $c1 |= ($c2 >> 6);
        $encoded .= $alphabet[$c1];
        $encoded .= $alphabet[$c2 & 0x3f];
        if ($index >= 16) {
            break;
        }
    }
    if (strlen($encoded) !== 22) {
        throw new RuntimeException('bcrypt salt encoded to ' . strlen($encoded) . ' chars');
    }
    return $encoded;
}

function bcrypt_decode_salt(string $encoded): ?string
{
    if (strlen($encoded) !== 22) {
        return null;
    }
    $alphabet = array_flip(str_split('./ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789'));
    $out = '';
    $index = 0;
    while (strlen($out) < 16) {
        $c1 = $alphabet[$encoded[$index]] ?? null;
        $c2 = $alphabet[$encoded[$index + 1]] ?? null;
        if ($c1 === null || $c2 === null) {
            return null;
        }
        $out .= chr(($c1 << 2) | (($c2 & 0x30) >> 4));
        if (strlen($out) >= 16) {
            break;
        }
        $c3 = $alphabet[$encoded[$index + 2]] ?? null;
        if ($c3 === null) {
            return null;
        }
        $out .= chr((($c2 & 0x0f) << 4) | (($c3 & 0x3c) >> 2));
        if (strlen($out) >= 16) {
            break;
        }
        $c4 = $alphabet[$encoded[$index + 3]] ?? null;
        if ($c4 === null) {
            return null;
        }
        $out .= chr((($c3 & 0x03) << 6) | $c4);
        $index += 4;
    }
    return strlen($out) === 16 ? $out : null;
}

/**
 * Define the named functions from a WordPress file without executing the rest of it.
 *
 * @param array<int, string> $names
 */
function require_password_api(string $file, array $names): void
{
    $src = file_get_contents($file);
    if ($src === false) {
        throw new RuntimeException("could not read $file");
    }
    foreach ($names as $name) {
        if (function_exists($name)) {
            continue;
        }
        $start = strpos($src, 'function ' . $name);
        if ($start === false) {
            throw new RuntimeException("$name is missing from $file");
        }
        $brace = strpos($src, '{', $start);
        if ($brace === false) {
            throw new RuntimeException("$name has no body in $file");
        }
        $depth = 0;
        $length = strlen($src);
        $end = null;
        for ($i = $brace; $i < $length; $i++) {
            $ch = $src[$i];
            if ($ch === '{') {
                $depth++;
            } elseif ($ch === '}') {
                $depth--;
                if ($depth === 0) {
                    $end = $i;
                    break;
                }
            }
        }
        if ($end === null) {
            throw new RuntimeException("$name is unclosed in $file");
        }
        $code = substr($src, $start, $end - $start + 1);
        eval($code);
        if (!function_exists($name)) {
            throw new RuntimeException("failed to define $name");
        }
    }
}

function assert_live_wordpress_matches_6_8(): void
{
    $hashed = wp_hash_password('password');
    if (!is_string($hashed) || !str_starts_with($hashed, '$wp$2y$10$') || strlen($hashed) !== 63) {
        throw new RuntimeException('wp_hash_password did not return a 63-byte $wp$2y$10$ hash');
    }
    if (!wp_check_password('password', $hashed)) {
        throw new RuntimeException('wp_check_password rejected wp_hash_password output');
    }
    if (wp_check_password('wrong', $hashed)) {
        throw new RuntimeException('wp_check_password accepted a wrong password');
    }
    $padded = wp_hash_password('  password  ');
    if (wp_check_password('  password  ', $padded)) {
        throw new RuntimeException('6.8.3 trim asymmetry is gone; update hash() and check()');
    }
    if (!wp_check_password('password', $padded)) {
        throw new RuntimeException('trimmed password did not verify a padded wp_hash_password');
    }
    if (wp_password_needs_rehash($hashed)) {
        throw new RuntimeException('a fresh $wp hash should not need a rehash');
    }
    if (wp_hash_password(str_repeat('a', 4097)) !== '*') {
        throw new RuntimeException('passwords longer than 4096 bytes should hash to *');
    }
    $fast = wp_fast_hash('FixtureAppPassword0001');
    if (!str_starts_with($fast, '$generic$') || !wp_verify_fast_hash('FixtureAppPassword0001', $fast)) {
        throw new RuntimeException('wp_fast_hash did not round-trip');
    }
}
