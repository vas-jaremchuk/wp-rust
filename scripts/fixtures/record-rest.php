<?php
/**
 * Record each line of fixtures/wp-6.8/rest/requests.txt against http://wp.test.
 *
 * Output shape: { "status": <int>, "headers": { documented headers }, "body": <json> }.
 * Header names kept: Allow, Link, X-WP-Total, X-WP-TotalPages. Repeated Link
 * headers are joined with ", " in the order WordPress sent them.
 */

require __DIR__ . '/fixture-auth.php';

$requests = '/out/rest/requests.txt';
$lines = file($requests, FILE_IGNORE_NEW_LINES);
if ($lines === false) {
    fwrite(STDERR, "cannot read $requests\n");
    exit(1);
}

$base = 'http://wp.test';
$wanted = [
    'allow' => 'Allow',
    'link' => 'Link',
    'x-wp-total' => 'X-WP-Total',
    'x-wp-totalpages' => 'X-WP-TotalPages',
];

foreach ($lines as $number => $line) {
    $line = trim($line);
    if ($line === '' || str_starts_with($line, '#')) {
        continue;
    }
    $parts = preg_split('/\s+/', $line);
    if ($parts === false || count($parts) < 3 || count($parts) > 4) {
        fwrite(STDERR, 'bad request line ' . ($number + 1) . ": $line\n");
        exit(1);
    }
    [$name, $method, $path] = $parts;
    $auth = $parts[3] ?? '';
    if (!preg_match('/^[A-Za-z0-9_-]+$/', $name)) {
        fwrite(STDERR, "bad request name $name\n");
        exit(1);
    }
    if ($method !== 'GET') {
        fwrite(STDERR, "only GET is recorded ($name)\n");
        exit(1);
    }
    if ($auth !== '' && $auth !== 'editor') {
        fwrite(STDERR, "unknown auth '$auth' on $name\n");
        exit(1);
    }

    $header = "User-Agent: wp-rust-fixtures\r\nAccept: application/json\r\nConnection: close\r\n";
    if ($auth === 'editor') {
        $token = base64_encode(FIXTURE_APP_USER . ':' . FIXTURE_APP_PASSWORD);
        $header .= "Authorization: Basic $token\r\n";
    }
    $context = stream_context_create([
        'http' => [
            'method' => 'GET',
            'header' => $header,
            'ignore_errors' => true,
            'follow_location' => 0,
            'max_redirects' => 0,
            'timeout' => 60,
            'protocol_version' => 1.1,
        ],
    ]);
    $url = $base . $path;
    $body = @file_get_contents($url, false, $context);
    if ($body === false || !isset($http_response_header) || !is_array($http_response_header)) {
        fwrite(STDERR, "request failed: $url\n");
        exit(1);
    }
    if (!preg_match('#\s(\d{3})\b#', $http_response_header[0], $status_match)) {
        fwrite(STDERR, "no status line for $name: {$http_response_header[0]}\n");
        exit(1);
    }
    $status = (int) $status_match[1];

    $collected = [];
    foreach ($http_response_header as $index => $raw) {
        if ($index === 0 || !str_contains($raw, ':')) {
            continue;
        }
        [$hname, $hvalue] = explode(':', $raw, 2);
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

    $decoded = json_decode($body);
    if (json_last_error() !== JSON_ERROR_NONE) {
        fwrite(STDERR, "non-JSON body for $name (HTTP $status): " . substr($body, 0, 400) . "\n");
        exit(1);
    }

    $doc = new stdClass();
    $doc->status = $status;
    $doc->headers = $headers;
    $doc->body = $decoded;
    $json = json_encode($doc, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE);
    if ($json === false) {
        fwrite(STDERR, "failed to encode $name\n");
        exit(1);
    }
    $dest = '/out/rest/' . $name . '.json';
    if (file_put_contents($dest, $json . "\n") === false) {
        fwrite(STDERR, "failed to write $dest\n");
        exit(1);
    }
    fwrite(STDERR, "$name $status\n");
}
