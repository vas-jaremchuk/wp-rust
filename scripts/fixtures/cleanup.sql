-- Drop rows WordPress rewrites on every request, then pin cron to a fixed value.
-- record.sh runs this after the last `wp` process so shutdown hooks cannot
-- schedule events again. See fixtures/wp-6.8/rest/NORMALISE.md.

DELETE FROM wp_options
WHERE option_name LIKE '\\_transient\\_%' ESCAPE '\\'
   OR option_name LIKE '\\_site\\_transient\\_%' ESCAPE '\\'
   OR option_name IN (
        'https_detection_errors',
        'auto_core_update_notified',
        'recovery_mode_email_last_sent',
        'auto_updater.lock',
        'core_updater.lock'
   );

UPDATE wp_options
SET option_value = 'a:1:{s:7:"version";i:2;}'
WHERE option_name = 'cron';

-- WordPress sets this to time() plus six months during install.
UPDATE wp_options
SET option_value = '1705312800'
WHERE option_name = 'admin_email_lifespan';

DELETE FROM wp_usermeta
WHERE meta_key = 'session_tokens';

-- Front-end and REST bootstraps can insert global-styles or template posts
-- with the current time. The fixture keeps only the seeded content.
DELETE FROM wp_posts
WHERE post_type NOT IN ('post', 'page', 'attachment');

DELETE pm FROM wp_postmeta pm
LEFT JOIN wp_posts p ON p.ID = pm.post_id
WHERE p.ID IS NULL;
