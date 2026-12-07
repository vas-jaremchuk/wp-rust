<?php
/**
 * Record write requests from scripts/fixtures/write-requests.json.
 *
 * Run with `wp eval-file` after the fixture seed. Each output file is
 * {status, headers, body, rows}. Volatile clocks become "<now>" or "<time>".
 * rows is null when the request must not change stored content; the database
 * is still snapshotted so a later diff can prove that.
 */

require __DIR__ . '/fixture-auth.php';

if (!defined('ABSPATH')) {
    fwrite(STDERR, "record-writes.php must run under wp eval-file\n");
    exit(1);
}

global $wpdb;

$requests_path = '/fixtures/write-requests.json';
$raw = file_get_contents($requests_path);
if ($raw === false) {
    fwrite(STDERR, "cannot read $requests_path\n");
    exit(1);
}
$requests = json_decode($raw, true);
if (!is_array($requests)) {
    fwrite(STDERR, "write-requests.json is not a list\n");
    exit(1);
}

$out_dir = '/out/rest/writes';
if (!is_dir($out_dir) && !mkdir($out_dir, 0777, true) && !is_dir($out_dir)) {
    fwrite(STDERR, "cannot create $out_dir\n");
    exit(1);
}

$passwords = array(
    'editor' => FIXTURE_APP_PASSWORD,
    'author' => create_app_password(2, 'author-fixture'),
    'subscriber' => create_app_password(4, 'subscriber-fixture'),
);

$users = array(
    'editor' => FIXTURE_APP_USER,
    'author' => 'author',
    'subscriber' => 'subscriber',
);

$wanted = array(
    'allow' => 'Allow',
    'link' => 'Link',
    'location' => 'Location',
    'x-wp-total' => 'X-WP-Total',
    'x-wp-totalpages' => 'X-WP-TotalPages',
);

foreach ($requests as $request) {
    $name = $request['name'];
    $method = $request['method'];
    $path = $request['path'];
    $auth = $request['auth'] ?? '';
    $body = $request['body'] ?? null;
    if (!preg_match('/^[A-Za-z0-9_-]+$/', $name)) {
        fwrite(STDERR, "bad request name $name\n");
        exit(1);
    }

    $header = "User-Agent: wp-rust-fixtures\r\nAccept: application/json\r\nConnection: close\r\n";
    $payload = $body === null ? '' : json_encode($body);
    if ($payload === false) {
        fwrite(STDERR, "cannot encode body for $name\n");
        exit(1);
    }
    if ($body !== null) {
        $header .= "Content-Type: application/json\r\n";
        $header .= 'Content-Length: ' . strlen($payload) . "\r\n";
    }
    if ($auth !== '') {
        if (!isset($passwords[$auth], $users[$auth])) {
            fwrite(STDERR, "unknown auth '$auth' on $name\n");
            exit(1);
        }
        $token = base64_encode($users[$auth] . ':' . $passwords[$auth]);
        $header .= "Authorization: Basic $token\r\n";
    }

    $context = stream_context_create(array(
        'http' => array(
            'method' => $method,
            'header' => $header,
            'content' => $payload,
            'ignore_errors' => true,
            'follow_location' => 0,
            'max_redirects' => 0,
            'timeout' => 60,
            'protocol_version' => 1.1,
        ),
    ));
    $url = 'http://wp.test' . $path;
    $response_body = @file_get_contents($url, false, $context);
    if ($response_body === false || !isset($http_response_header) || !is_array($http_response_header)) {
        fwrite(STDERR, "request failed: $method $url\n");
        exit(1);
    }
    if (!preg_match('#\s(\d{3})\b#', $http_response_header[0], $status_match)) {
        fwrite(STDERR, "no status line for $name: {$http_response_header[0]}\n");
        exit(1);
    }
    $status = (int) $status_match[1];

    $collected = array();
    foreach ($http_response_header as $index => $line) {
        if ($index === 0 || !str_contains($line, ':')) {
            continue;
        }
        [$hname, $hvalue] = explode(':', $line, 2);
        $key = strtolower(trim($hname));
        if (!isset($wanted[$key])) {
            continue;
        }
        $collected[$key][] = trim($hvalue);
    }
    $headers = new stdClass();
    foreach ($wanted as $key => $canonical) {
        if (!empty($collected[$key])) {
            $headers->{$canonical} = implode(', ', $collected[$key]);
        }
    }

    $decoded = json_decode($response_body);
    if (json_last_error() !== JSON_ERROR_NONE) {
        fwrite(STDERR, "non-JSON body for $name (HTTP $status): " . substr($response_body, 0, 400) . "\n");
        exit(1);
    }
    normalise_value($decoded);

    $doc = new stdClass();
    $doc->status = $status;
    $doc->headers = $headers;
    $doc->body = $decoded;
    $doc->rows = !empty($request['capture']) ? snapshot_rows() : null;

    $json = json_encode($doc, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE);
    if ($json === false) {
        fwrite(STDERR, "failed to encode $name\n");
        exit(1);
    }
    $dest = $out_dir . '/' . $name . '.json';
    if (file_put_contents($dest, $json . "\n") === false) {
        fwrite(STDERR, "failed to write $dest\n");
        exit(1);
    }
    fwrite(STDERR, "$name $status\n");
}

/**
 * @return string plaintext password
 */
function create_app_password($user_id, $name) {
    $created = WP_Application_Passwords::create_new_application_password(
        $user_id,
        array('name' => $name)
    );
    if (is_wp_error($created)) {
        fwrite(STDERR, $created->get_error_message() . "\n");
        exit(1);
    }
    return $created[0];
}

function snapshot_rows() {
    global $wpdb;
    $rows = new stdClass();
    $rows->posts = cast_rows($wpdb->get_results("SELECT * FROM {$wpdb->posts} ORDER BY ID", ARRAY_A), array(
        'ID', 'post_author', 'post_parent', 'menu_order', 'comment_count',
    ));
    $rows->postmeta = cast_rows($wpdb->get_results("SELECT * FROM {$wpdb->postmeta} ORDER BY meta_id", ARRAY_A), array(
        'meta_id', 'post_id',
    ));
    $rows->term_relationships = cast_rows(
        $wpdb->get_results("SELECT * FROM {$wpdb->term_relationships} ORDER BY object_id, term_taxonomy_id", ARRAY_A),
        array('object_id', 'term_taxonomy_id', 'term_order')
    );
    $rows->term_taxonomy = cast_rows(
        $wpdb->get_results("SELECT term_taxonomy_id, term_id, taxonomy, description, parent, count FROM {$wpdb->term_taxonomy} ORDER BY term_taxonomy_id", ARRAY_A),
        array('term_taxonomy_id', 'term_id', 'parent', 'count')
    );
    $rows->comments = cast_rows($wpdb->get_results("SELECT * FROM {$wpdb->comments} ORDER BY comment_ID", ARRAY_A), array(
        'comment_ID', 'comment_post_ID', 'comment_karma', 'comment_parent', 'user_id',
    ));
    $rows->commentmeta = cast_rows($wpdb->get_results("SELECT * FROM {$wpdb->commentmeta} ORDER BY meta_id", ARRAY_A), array(
        'meta_id', 'comment_id',
    ));
    $sticky = $wpdb->get_var("SELECT option_value FROM {$wpdb->options} WHERE option_name = 'sticky_posts' LIMIT 1");
    $rows->sticky_posts = $sticky === null ? '' : $sticky;
    normalise_rows($rows);
    return $rows;
}

function cast_rows($rows, $ints) {
    if (!is_array($rows)) {
        return array();
    }
    foreach ($rows as &$row) {
        foreach ($ints as $key) {
            if (array_key_exists($key, $row) && $row[$key] !== null && is_numeric($row[$key])) {
                $row[$key] = (int) $row[$key];
            }
        }
    }
    unset($row);
    return $rows;
}

function normalise_rows($rows) {
    $now_keys = array('post_date', 'post_date_gmt', 'post_modified', 'post_modified_gmt');
    foreach ($rows->posts as &$post) {
        foreach ($now_keys as $key) {
            if (isset($post[$key]) && is_recent_clock($post[$key])) {
                $post[$key] = '<now>';
            }
        }
    }
    unset($post);
    foreach ($rows->postmeta as &$meta) {
        if (($meta['meta_key'] ?? '') === '_wp_trash_meta_time') {
            $meta['meta_value'] = '<time>';
        }
    }
    unset($meta);
}

function normalise_value(&$value) {
    if (is_array($value)) {
        foreach ($value as &$item) {
            normalise_value($item);
        }
        unset($item);
        return;
    }
    if (!is_object($value)) {
        return;
    }
    foreach ($value as $key => &$item) {
        if (is_string($item) && in_array($key, array('date', 'date_gmt', 'modified', 'modified_gmt'), true) && is_recent_clock($item)) {
            $item = '<now>';
            continue;
        }
        normalise_value($item);
    }
    unset($item);
}

function is_recent_clock($value) {
    if (!is_string($value) || $value === '' || str_starts_with($value, '0000-00-00')) {
        return false;
    }
    $parsed = strtotime(str_replace('T', ' ', $value));
    if ($parsed === false) {
        return false;
    }
    return abs(time() - $parsed) < 180;
}
