#!/bin/sh
# Create the deterministic wp-rust fixture content. Run inside the wpcli
# container (sh, with `wp` on PATH and WordPress already installed).
#
# Install also probes a permalink over HTTP, and that front-end request can
# insert global-styles rows. This script deletes every post and comment, resets
# autoincrement, then inserts:
#   users:    1 admin, 2 author, 3 editor, 4 subscriber
#   terms:    1 uncategorized, 2 news, 3 guides, 4 releases,
#             5 rust, 6 rest, 7 fixtures, 8 maria, 9 golden
#   posts:    1..25 are post-01..post-25 (22 published, 2 draft, 1 private).
#             post-01 (ID 1) is sticky. IDs 24 and 25 are the drafts.
#             ID 23 is private.
#   pages:    26 handbook, 27 installation (child of 26), 28 about
#   media:    29 fixture-one (featured on post 1), 30 fixture-two
#   comments: 1..4
set -eu

fail() {
    echo "seed.sh: $*" >&2
    exit 1
}

status_for() {
    case "$1" in
        23) echo private ;;
        24|25) echo draft ;;
        *) echo publish ;;
    esac
}

title_for() {
    n=$(printf '%02d' "$1")
    case "$1" in
        1) echo "Post ${n} sticky lighthouse" ;;
        23) echo "Post ${n} private" ;;
        24|25) echo "Post ${n} draft" ;;
        *) echo "Post ${n}" ;;
    esac
}

content_for() {
    n=$(printf '%02d' "$1")
    if [ "$1" -eq 8 ]; then
        echo "Fixture body for post ${n}. The lighthouse stands."
    else
        echo "Fixture body for post ${n}."
    fi
}

author_for() {
    case $(($1 % 3)) in
        1) echo 1 ;;
        2) echo 2 ;;
        *) echo 3 ;;
    esac
}

category_for() {
    case $((($1 - 1) % 3)) in
        0) echo news ;;
        1) echo guides ;;
        *) echo releases ;;
    esac
}

tag_for() {
    case $((($1 - 1) % 5)) in
        0) echo rust ;;
        1) echo rest ;;
        2) echo fixtures ;;
        3) echo maria ;;
        *) echo golden ;;
    esac
}

post_date_for() {
    php -r 'echo gmdate("Y-m-d H:i:s", strtotime("2024-01-15 12:00:00 UTC +".((int)$argv[1]-1)." days"));' -- "$1"
}

# shellcheck disable=SC1091
. /fixtures/configure.sh

siteurl=$(wp option get siteurl)
[ "$siteurl" = "http://wp.test" ] || fail "siteurl is $siteurl"

wp option update blogname 'wp-rust fixtures' >/dev/null
wp option update blogdescription 'Fixtures recorded from WordPress 6.8.' >/dev/null
wp option update timezone_string UTC >/dev/null
wp option update gmt_offset 0 >/dev/null
wp option update default_ping_status closed >/dev/null
wp option update default_pingback_flag 0 >/dev/null
wp option update default_comment_status open >/dev/null
wp option update comment_moderation 0 >/dev/null
wp option update comments_notify 0 >/dev/null
wp option update moderation_notify 0 >/dev/null
wp option update blog_public 1 >/dev/null
wp option update posts_per_page 10 >/dev/null
wp option update show_avatars 1 >/dev/null
# Soft flush only. The image already ships a working .htaccess; --hard makes
# WP-CLI warn that it cannot regenerate it from the CLI SAPI.
wp rewrite structure '/%postname%/' >/dev/null

wp db query "DELETE FROM wp_commentmeta" >/dev/null
wp db query "DELETE FROM wp_comments" >/dev/null
wp db query "DELETE FROM wp_term_relationships" >/dev/null
wp db query "DELETE FROM wp_postmeta" >/dev/null
wp db query "DELETE FROM wp_posts" >/dev/null
wp db query "ALTER TABLE wp_posts AUTO_INCREMENT = 1" >/dev/null
# Install points this at the stock privacy-policy draft, which was just
# deleted. Leaving it would make post 3 (a normal post) the privacy policy.
wp option update wp_page_for_privacy_policy 0 >/dev/null
wp db query "ALTER TABLE wp_postmeta AUTO_INCREMENT = 1" >/dev/null
wp db query "ALTER TABLE wp_comments AUTO_INCREMENT = 1" >/dev/null
wp db query "ALTER TABLE wp_commentmeta AUTO_INCREMENT = 1" >/dev/null
wp db query "UPDATE wp_term_taxonomy SET count = 0" >/dev/null

wp user update admin \
    --user_email=admin@wp.test \
    --display_name=admin \
    --nickname=admin \
    --description='Fixture administrator.' \
    --user_registered='2024-01-01 00:00:00' >/dev/null

author_id=$(wp user create author author@wp.test \
    --role=author \
    --user_pass=password \
    --display_name='Fixture Author' \
    --nickname='Fixture Author' \
    --first_name=Fixture \
    --last_name=Author \
    --description='Writes fixture posts.' \
    --user_registered='2024-01-01 00:00:00' \
    --porcelain) || fail "create author"
editor_id=$(wp user create editor editor@wp.test \
    --role=editor \
    --user_pass=password \
    --display_name='Fixture Editor' \
    --nickname='Fixture Editor' \
    --first_name=Fixture \
    --last_name=Editor \
    --description='Edits fixture posts.' \
    --user_registered='2024-01-01 00:00:00' \
    --porcelain) || fail "create editor"
subscriber_id=$(wp user create subscriber subscriber@wp.test \
    --role=subscriber \
    --user_pass=password \
    --display_name='Fixture Subscriber' \
    --nickname='Fixture Subscriber' \
    --first_name=Fixture \
    --last_name=Subscriber \
    --description='Reads fixture posts.' \
    --user_registered='2024-01-01 00:00:00' \
    --porcelain) || fail "create subscriber"
[ "$author_id" = "2" ] || fail "author id $author_id"
[ "$editor_id" = "3" ] || fail "editor id $editor_id"
[ "$subscriber_id" = "4" ] || fail "subscriber id $subscriber_id"

news=$(wp term create category News --slug=news --description='News posts.' --porcelain) || fail "term news"
guides=$(wp term create category Guides --slug=guides --description='Guide posts.' --porcelain) || fail "term guides"
releases=$(wp term create category Releases --slug=releases --description='Release posts.' --porcelain) || fail "term releases"
[ "$news" = "2" ] || fail "news id $news"
[ "$guides" = "3" ] || fail "guides id $guides"
[ "$releases" = "4" ] || fail "releases id $releases"

rust=$(wp term create post_tag Rust --slug=rust --description='Tag rust.' --porcelain) || fail "tag rust"
rest=$(wp term create post_tag REST --slug=rest --description='Tag rest.' --porcelain) || fail "tag rest"
fixtures=$(wp term create post_tag Fixtures --slug=fixtures --description='Tag fixtures.' --porcelain) || fail "tag fixtures"
maria=$(wp term create post_tag Maria --slug=maria --description='Tag maria.' --porcelain) || fail "tag maria"
golden=$(wp term create post_tag Golden --slug=golden --description='Tag golden.' --porcelain) || fail "tag golden"
[ "$rust" = "5" ] || fail "rust id $rust"
[ "$rest" = "6" ] || fail "rest id $rest"
[ "$fixtures" = "7" ] || fail "fixtures id $fixtures"
[ "$maria" = "8" ] || fail "maria id $maria"
[ "$golden" = "9" ] || fail "golden id $golden"

i=1
while [ "$i" -le 25 ]; do
    num=$(printf '%02d' "$i")
    date=$(post_date_for "$i")
    id=$(wp post create \
        --post_type=post \
        --post_status="$(status_for "$i")" \
        --post_title="$(title_for "$i")" \
        --post_name="post-${num}" \
        --post_content="$(content_for "$i")" \
        --post_author="$(author_for "$i")" \
        --post_category="$(category_for "$i")" \
        --tags_input="$(tag_for "$i")" \
        --comment_status=open \
        --ping_status=closed \
        --post_date="$date" \
        --post_date_gmt="$date" \
        --post_modified="$date" \
        --post_modified_gmt="$date" \
        --porcelain) || fail "create post $i"
    [ "$id" = "$i" ] || fail "post $i id $id, expected $i"
    i=$((i + 1))
done

wp eval 'stick_post(1);' >/dev/null
sticky=$(wp eval 'echo json_encode(array_values(array_map("intval", (array) get_option("sticky_posts"))));')
[ "$sticky" = "[1]" ] || fail "sticky_posts is $sticky"

news_count=$(wp post list --post_type=post --post_status=any --cat=2 --format=count)
rust_count=$(wp post list --post_type=post --post_status=any --tag_id=5 --format=count)
[ "$news_count" = "9" ] || fail "news count $news_count"
[ "$rust_count" = "5" ] || fail "rust count $rust_count"

handbook=$(wp post create \
    --post_type=page --post_status=publish \
    --post_title=Handbook --post_name=handbook \
    --post_content='Fixture handbook page.' \
    --post_author=1 --comment_status=closed --ping_status=closed \
    --post_date='2024-03-01 12:00:00' --post_date_gmt='2024-03-01 12:00:00' \
    --post_modified='2024-03-01 12:00:00' --post_modified_gmt='2024-03-01 12:00:00' \
    --porcelain) || fail "create handbook"
installation=$(wp post create \
    --post_type=page --post_status=publish \
    --post_title=Installation --post_name=installation \
    --post_parent="$handbook" \
    --post_content='Fixture installation page.' \
    --post_author=1 --comment_status=closed --ping_status=closed \
    --post_date='2024-03-02 12:00:00' --post_date_gmt='2024-03-02 12:00:00' \
    --post_modified='2024-03-02 12:00:00' --post_modified_gmt='2024-03-02 12:00:00' \
    --porcelain) || fail "create installation"
about=$(wp post create \
    --post_type=page --post_status=publish \
    --post_title=About --post_name=about \
    --post_content='Fixture about page.' \
    --post_author=2 --comment_status=closed --ping_status=closed \
    --post_date='2024-03-03 12:00:00' --post_date_gmt='2024-03-03 12:00:00' \
    --post_modified='2024-03-03 12:00:00' --post_modified_gmt='2024-03-03 12:00:00' \
    --porcelain) || fail "create about"
[ "$handbook" = "26" ] || fail "handbook id $handbook"
[ "$installation" = "27" ] || fail "installation id $installation"
[ "$about" = "28" ] || fail "about id $about"

mkdir -p /tmp/fixture-media
base64 -d >/tmp/fixture-media/fixture-one.png <<'EOF'
iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR42mM4IScHAAK2AQUKW6YGAAAAAElFTkSuQmCC
EOF
base64 -d >/tmp/fixture-media/fixture-two.png <<'EOF'
iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR42mMQCdgCRAwQCgAcLgRhDX9vOgAAAABJRU5ErkJggg==
EOF

wp eval-file /fixtures/import-media.php >/dev/null
media1=$(awk '{print $1}' /tmp/fixture-media-ids)
media2=$(awk '{print $2}' /tmp/fixture-media-ids)
[ "$media1" = "29" ] || fail "media one id $media1"
[ "$media2" = "30" ] || fail "media two id $media2"

c1=$(wp comment create \
    --comment_post_ID=1 \
    --comment_content='First fixture comment on the sticky post.' \
    --comment_author='Fixture Author' \
    --comment_author_email=author@wp.test \
    --comment_author_url=http://wp.test \
    --comment_author_IP=203.0.113.10 \
    --comment_agent=wp-rust-fixtures \
    --comment_date='2024-02-10 12:00:00' \
    --comment_date_gmt='2024-02-10 12:00:00' \
    --comment_approved=1 \
    --comment_type=comment \
    --user_id=2 \
    --porcelain) || fail "comment 1"
c2=$(wp comment create \
    --comment_post_ID=1 \
    --comment_parent="$c1" \
    --comment_content='Second fixture comment from a guest.' \
    --comment_author='Guest Reader' \
    --comment_author_email=guest@example.com \
    --comment_author_IP=203.0.113.11 \
    --comment_agent=wp-rust-fixtures \
    --comment_date='2024-02-11 12:00:00' \
    --comment_date_gmt='2024-02-11 12:00:00' \
    --comment_approved=1 \
    --comment_type=comment \
    --user_id=0 \
    --porcelain) || fail "comment 2"
c3=$(wp comment create \
    --comment_post_ID=2 \
    --comment_content='Third fixture comment.' \
    --comment_author=admin \
    --comment_author_email=admin@wp.test \
    --comment_author_url=http://wp.test \
    --comment_author_IP=203.0.113.12 \
    --comment_agent=wp-rust-fixtures \
    --comment_date='2024-02-12 12:00:00' \
    --comment_date_gmt='2024-02-12 12:00:00' \
    --comment_approved=1 \
    --comment_type=comment \
    --user_id=1 \
    --porcelain) || fail "comment 3"
c4=$(wp comment create \
    --comment_post_ID=4 \
    --comment_content='Fourth fixture comment.' \
    --comment_author='Fixture Editor' \
    --comment_author_email=editor@wp.test \
    --comment_author_url=http://wp.test \
    --comment_author_IP=203.0.113.13 \
    --comment_agent=wp-rust-fixtures \
    --comment_date='2024-02-13 12:00:00' \
    --comment_date_gmt='2024-02-13 12:00:00' \
    --comment_approved=1 \
    --comment_type=comment \
    --user_id=3 \
    --porcelain) || fail "comment 4"
[ "$c1" = "1" ] || fail "comment 1 id $c1"
[ "$c2" = "2" ] || fail "comment 2 id $c2"
[ "$c3" = "3" ] || fail "comment 3 id $c3"
[ "$c4" = "4" ] || fail "comment 4 id $c4"

wp term recount category post_tag >/dev/null

wp eval-file /fixtures/fix-auth.php >/dev/null

posts=$(wp post list --post_type=post --post_status=any --format=count)
pages=$(wp post list --post_type=page --post_status=publish --format=count)
users=$(wp user list --format=count)
comments=$(wp comment list --status=approve --format=count)
media=$(wp post list --post_type=attachment --post_status=inherit --format=count)
[ "$posts" = "25" ] || fail "post count $posts"
[ "$pages" = "3" ] || fail "page count $pages"
[ "$users" = "4" ] || fail "user count $users"
[ "$comments" = "4" ] || fail "comment count $comments"
[ "$media" = "2" ] || fail "media count $media"
policy=$(wp option get wp_page_for_privacy_policy)
[ "$policy" = "0" ] || fail "privacy policy page is $policy"

echo "seeded 25 posts, 3 pages, 4 users, 2 media, 4 comments"
