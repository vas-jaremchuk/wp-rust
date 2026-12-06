<?php
/**
 * Import two PNG fixtures into wp-content/uploads/2024/01, regardless of the
 * clock, and set the first as the featured image of post 1.
 */

require_once ABSPATH . 'wp-admin/includes/file.php';
require_once ABSPATH . 'wp-admin/includes/media.php';
require_once ABSPATH . 'wp-admin/includes/image.php';

add_filter('wp_image_editors', static function () {
    return ['WP_Image_Editor_GD'];
});

add_filter('upload_dir', static function (array $dirs): array {
    $dirs['subdir'] = '/2024/01';
    $dirs['path'] = $dirs['basedir'] . '/2024/01';
    $dirs['url'] = $dirs['baseurl'] . '/2024/01';
    return $dirs;
});

/**
 * @return int Attachment ID.
 */
function fixture_import_media(string $path, string $filename, string $title, string $alt, string $caption, string $description, string $date, int $parent): int
{
    $size = filesize($path);
    if ($size === false) {
        WP_CLI::error("missing media file $path");
    }
    $file = [
        'name' => $filename,
        'tmp_name' => $path,
        'type' => 'image/png',
        'error' => 0,
        'size' => $size,
    ];
    $id = media_handle_sideload($file, $parent, $title, [
        'post_title' => $title,
        'post_content' => $description,
        'post_excerpt' => $caption,
        'post_author' => 1,
        'post_date' => $date,
        'post_date_gmt' => $date,
        'post_modified' => $date,
        'post_modified_gmt' => $date,
    ]);
    if (is_wp_error($id)) {
        WP_CLI::error($id->get_error_message());
    }
    $id = (int) $id;
    update_post_meta($id, '_wp_attachment_image_alt', $alt);
    // wp_update_post() forces post_modified to the current time on every update.
    global $wpdb;
    $updated = $wpdb->update(
        $wpdb->posts,
        [
            'post_date' => $date,
            'post_date_gmt' => $date,
            'post_modified' => $date,
            'post_modified_gmt' => $date,
        ],
        ['ID' => $id],
        ['%s', '%s', '%s', '%s'],
        ['%d']
    );
    if ($updated === false) {
        WP_CLI::error("failed to set attachment $id dates");
    }
    clean_post_cache($id);
    $stored_date = get_post_field('post_date', $id);
    $stored_modified = get_post_field('post_modified', $id);
    if ($stored_date !== $date || $stored_modified !== $date) {
        WP_CLI::error("attachment $id dates are $stored_date / $stored_modified, expected $date");
    }
    return $id;
}

$one = fixture_import_media(
    '/tmp/fixture-media/fixture-one.png',
    'fixture-one.png',
    'Fixture Image One',
    'Red square',
    'Caption for fixture image one.',
    'Description for fixture image one.',
    '2024-01-20 12:00:00',
    1
);
$two = fixture_import_media(
    '/tmp/fixture-media/fixture-two.png',
    'fixture-two.png',
    'Fixture Image Two',
    'Blue square',
    'Caption for fixture image two.',
    'Description for fixture image two.',
    '2024-01-21 12:00:00',
    0
);

$expected = [
    $one => '2024/01/fixture-one.png',
    $two => '2024/01/fixture-two.png',
];
foreach ($expected as $id => $rel) {
    $stored = get_post_meta($id, '_wp_attached_file', true);
    if ($stored !== $rel) {
        WP_CLI::error("attachment $id file is '$stored', expected '$rel'");
    }
}

update_post_meta(1, '_thumbnail_id', $one);

if (file_put_contents('/tmp/fixture-media-ids', $one . ' ' . $two . "\n") === false) {
    WP_CLI::error('could not write media ids');
}
WP_CLI::log("media $one $two");
