//! The Uncategorized category and, when requested, `wp_install_defaults`.
//!
//! Sample content is the first post, its comment, the sample page, the draft
//! privacy policy, and the page-template meta those pages get. Post and page
//! ids are 1, 2, and 3 because the tables are empty, which is what
//! `wp_install_defaults` hardcodes into guids and meta.

use super::Prepared;
use crate::error::Error;
use sqlx::MySql;

const HELLO: &str = "<!-- wp:paragraph -->\n<p>Welcome to WordPress. This is your first post. Edit or delete it, then start writing!</p>\n<!-- /wp:paragraph -->";

const COMMENT: &str = "Hi, this is a comment.\nTo get started with moderating, editing, and deleting comments, please visit the Comments screen in the dashboard.\nCommenter avatars come from <a href=\"https://gravatar.com/\">Gravatar</a>.";

pub(crate) async fn insert_user(
    tx: &mut sqlx::Transaction<'_, MySql>,
    users: &str,
    site: &Prepared,
) -> Result<i64, Error> {
    let sql = format!(
        "INSERT INTO `{users}` (user_login, user_pass, user_nicename, user_email, user_url, user_registered, user_activation_key, user_status, display_name) VALUES (?,?,?,?,?,?,?,?,?)"
    );
    let result = sqlx::query(&sql)
        .bind(&site.login)
        .bind(&site.password_hash)
        .bind(&site.nicename)
        .bind(&site.email)
        .bind(&site.url)
        .bind(&site.registered)
        .bind("")
        .bind(0_i64)
        .bind(&site.login)
        .execute(&mut **tx)
        .await?;
    i64::try_from(result.last_insert_id())
        .map_err(|_| Error::Message("user id does not fit an integer".into()))
}

pub(crate) async fn insert_user_meta(
    tx: &mut sqlx::Transaction<'_, MySql>,
    usermeta: &str,
    user_id: i64,
    site: &Prepared,
) -> Result<(), Error> {
    let capabilities = format!("{}capabilities", site.prefix);
    let level = format!("{}user_level", site.prefix);
    let caps = super::roles::administrator_capabilities()?;
    let rows = [
        ("nickname", site.login.as_str()),
        ("first_name", ""),
        ("last_name", ""),
        ("description", ""),
        ("rich_editing", "true"),
        ("syntax_highlighting", "true"),
        ("comment_shortcuts", "false"),
        ("admin_color", "fresh"),
        ("use_ssl", "0"),
        ("show_admin_bar_front", "true"),
        ("locale", ""),
        (capabilities.as_str(), caps.as_str()),
        (level.as_str(), "10"),
        ("show_welcome_panel", "1"),
        // `upgrade.php` loads `admin.php`, which dismisses pointers for new users.
        ("dismissed_wp_pointers", ""),
    ];
    let placeholders = vec!["(?,?,?)"; rows.len()].join(",");
    let sql =
        format!("INSERT INTO `{usermeta}` (user_id, meta_key, meta_value) VALUES {placeholders}");
    let mut query = sqlx::query(&sql);
    for (meta_key, meta_value) in rows {
        query = query.bind(user_id).bind(meta_key).bind(meta_value);
    }
    query.execute(&mut **tx).await?;
    Ok(())
}

pub(crate) async fn insert_terms(
    tx: &mut sqlx::Transaction<'_, MySql>,
    terms: &str,
    taxonomy: &str,
    relationships: &str,
    sample: bool,
) -> Result<(), Error> {
    let term_sql =
        format!("INSERT INTO `{terms}` (term_id, name, slug, term_group) VALUES (?,?,?,?)");
    sqlx::query(&term_sql)
        .bind(1_i64)
        .bind("Uncategorized")
        .bind("uncategorized")
        .bind(0_i64)
        .execute(&mut **tx)
        .await?;
    let count: i64 = if sample { 1 } else { 0 };
    let tax_sql = format!(
        "INSERT INTO `{taxonomy}` (term_id, taxonomy, description, parent, count) VALUES (?,?,?,?,?)"
    );
    sqlx::query(&tax_sql)
        .bind(1_i64)
        .bind("category")
        .bind("")
        .bind(0_i64)
        .bind(count)
        .execute(&mut **tx)
        .await?;
    if sample {
        let link_sql = format!(
            "INSERT INTO `{relationships}` (object_id, term_taxonomy_id, term_order) VALUES (?,?,?)"
        );
        sqlx::query(&link_sql)
            .bind(1_i64)
            .bind(1_i64)
            .bind(0_i64)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

pub(crate) async fn insert_sample(
    tx: &mut sqlx::Transaction<'_, MySql>,
    posts: &str,
    comments: &str,
    postmeta: &str,
    site: &Prepared,
    user_id: i64,
) -> Result<(), Error> {
    let when = site.registered.as_str();
    insert_post(
        tx,
        posts,
        Post {
            author: user_id,
            when,
            content: HELLO,
            title: "Hello world!",
            status: "publish",
            comment_status: "open",
            name: "hello-world",
            guid: &format!("{}/?p=1", site.url),
            post_type: "post",
            comment_count: 1,
        },
    )
    .await?;
    let comment_sql = format!(
        "INSERT INTO `{comments}` (comment_post_ID, comment_author, comment_author_email, comment_author_url, comment_author_IP, comment_date, comment_date_gmt, comment_content, comment_karma, comment_approved, comment_agent, comment_type, comment_parent, user_id) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)"
    );
    sqlx::query(&comment_sql)
        .bind(1_i64)
        .bind("A WordPress Commenter")
        .bind("wapuu@wordpress.example")
        .bind("https://wordpress.org/")
        .bind("")
        .bind(when)
        .bind(when)
        .bind(COMMENT)
        .bind(0_i64)
        .bind("1")
        .bind("")
        .bind("comment")
        .bind(0_i64)
        .bind(0_i64)
        .execute(&mut **tx)
        .await?;
    let admin = format!("{}/wp-admin/", site.url);
    let page = sample_page(&admin);
    insert_post(
        tx,
        posts,
        Post {
            author: user_id,
            when,
            content: &page,
            title: "Sample Page",
            status: "publish",
            comment_status: "closed",
            name: "sample-page",
            guid: &format!("{}/?page_id=2", site.url),
            post_type: "page",
            comment_count: 0,
        },
    )
    .await?;
    let policy = privacy_policy(&site.url);
    insert_post(
        tx,
        posts,
        Post {
            author: user_id,
            when,
            content: &policy,
            title: "Privacy Policy",
            status: "draft",
            comment_status: "closed",
            name: "privacy-policy",
            guid: &format!("{}/?page_id=3", site.url),
            post_type: "page",
            comment_count: 0,
        },
    )
    .await?;
    let meta_sql =
        format!("INSERT INTO `{postmeta}` (post_id, meta_key, meta_value) VALUES (?,?,?),(?,?,?)");
    sqlx::query(&meta_sql)
        .bind(2_i64)
        .bind("_wp_page_template")
        .bind("default")
        .bind(3_i64)
        .bind("_wp_page_template")
        .bind("default")
        .execute(&mut **tx)
        .await?;
    Ok(())
}

struct Post<'a> {
    author: i64,
    when: &'a str,
    content: &'a str,
    title: &'a str,
    status: &'a str,
    comment_status: &'a str,
    name: &'a str,
    guid: &'a str,
    post_type: &'a str,
    comment_count: i64,
}

async fn insert_post(
    tx: &mut sqlx::Transaction<'_, MySql>,
    posts: &str,
    post: Post<'_>,
) -> Result<(), Error> {
    let sql = format!(
        "INSERT INTO `{posts}` (post_author, post_date, post_date_gmt, post_content, post_title, post_excerpt, post_status, comment_status, ping_status, post_password, post_name, to_ping, pinged, post_modified, post_modified_gmt, post_content_filtered, post_parent, guid, menu_order, post_type, post_mime_type, comment_count) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)"
    );
    sqlx::query(&sql)
        .bind(post.author)
        .bind(post.when)
        .bind(post.when)
        .bind(post.content)
        .bind(post.title)
        .bind("")
        .bind(post.status)
        .bind(post.comment_status)
        .bind("open")
        .bind("")
        .bind(post.name)
        .bind("")
        .bind("")
        .bind(post.when)
        .bind(post.when)
        .bind("")
        .bind(0_i64)
        .bind(post.guid)
        .bind(0_i64)
        .bind(post.post_type)
        .bind("")
        .bind(post.comment_count)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

fn sample_page(admin: &str) -> String {
    let mut page = String::new();
    page.push_str("<!-- wp:paragraph -->\n<p>");
    page.push_str("This is an example page. It's different from a blog post because it will stay in one place and will show up in your site navigation (in most themes). Most people start with an About page that introduces them to potential site visitors. It might say something like this:");
    page.push_str("</p>\n<!-- /wp:paragraph -->\n\n");
    page.push_str("<!-- wp:quote -->\n<blockquote class=\"wp-block-quote\"><p>");
    page.push_str("Hi there! I'm a bike messenger by day, aspiring actor by night, and this is my website. I live in Los Angeles, have a great dog named Jack, and I like pi&#241;a coladas. (And gettin' caught in the rain.)");
    page.push_str("</p></blockquote>\n<!-- /wp:quote -->\n\n");
    page.push_str("<!-- wp:paragraph -->\n<p>");
    page.push_str("...or something like this:");
    page.push_str("</p>\n<!-- /wp:paragraph -->\n\n");
    page.push_str("<!-- wp:quote -->\n<blockquote class=\"wp-block-quote\"><p>");
    page.push_str("The XYZ Doohickey Company was founded in 1971, and has been providing quality doohickeys to the public ever since. Located in Gotham City, XYZ employs over 2,000 people and does all kinds of awesome things for the Gotham community.");
    page.push_str("</p></blockquote>\n<!-- /wp:quote -->\n\n");
    page.push_str("<!-- wp:paragraph -->\n<p>");
    page.push_str(&format!(
        "As a new WordPress user, you should go to <a href=\"{admin}\">your dashboard</a> to delete this page and create new pages for your content. Have fun!"
    ));
    page.push_str("</p>\n<!-- /wp:paragraph -->");
    page
}

/// `WP_Privacy_Policy_Content::get_default_content(false, true)`.
fn privacy_policy(url: &str) -> String {
    let suggested = "<strong class=\"privacy-policy-tutorial\">Suggested text: </strong>";
    let paragraphs = [
        format!("{suggested}Our website address is: {url}."),
        format!(
            "{suggested}When visitors leave comments on the site we collect the data shown in the comments form, and also the visitor&#8217;s IP address and browser user agent string to help spam detection."
        ),
        "An anonymized string created from your email address (also called a hash) may be provided to the Gravatar service to see if you are using it. The Gravatar service privacy policy is available here: https://automattic.com/privacy/. After approval of your comment, your profile picture is visible to the public in the context of your comment.".to_string(),
        format!(
            "{suggested}If you upload images to the website, you should avoid uploading images with embedded location data (EXIF GPS) included. Visitors to the website can download and extract any location data from images on the website."
        ),
        format!(
            "{suggested}If you leave a comment on our site you may opt-in to saving your name, email address and website in cookies. These are for your convenience so that you do not have to fill in your details again when you leave another comment. These cookies will last for one year."
        ),
        "If you visit our login page, we will set a temporary cookie to determine if your browser accepts cookies. This cookie contains no personal data and is discarded when you close your browser.".to_string(),
        "When you log in, we will also set up several cookies to save your login information and your screen display choices. Login cookies last for two days, and screen options cookies last for a year. If you select &quot;Remember Me&quot;, your login will persist for two weeks. If you log out of your account, the login cookies will be removed.".to_string(),
        "If you edit or publish an article, an additional cookie will be saved in your browser. This cookie includes no personal data and simply indicates the post ID of the article you just edited. It expires after 1 day.".to_string(),
        format!(
            "{suggested}Articles on this site may include embedded content (e.g. videos, images, articles, etc.). Embedded content from other websites behaves in the exact same way as if the visitor has visited the other website."
        ),
        "These websites may collect data about you, use cookies, embed additional third-party tracking, and monitor your interaction with that embedded content, including tracking your interaction with the embedded content if you have an account and are logged in to that website.".to_string(),
        format!(
            "{suggested}If you request a password reset, your IP address will be included in the reset email."
        ),
        format!(
            "{suggested}If you leave a comment, the comment and its metadata are retained indefinitely. This is so we can recognize and approve any follow-up comments automatically instead of holding them in a moderation queue."
        ),
        "For users that register on our website (if any), we also store the personal information they provide in their user profile. All users can see, edit, or delete their personal information at any time (except they cannot change their username). Website administrators can also see and edit that information.".to_string(),
        format!(
            "{suggested}If you have an account on this site, or have left comments, you can request to receive an exported file of the personal data we hold about you, including any data you have provided to us. You can also request that we erase any personal data we hold about you. This does not include any data we are obliged to keep for administrative, legal, or security purposes."
        ),
        format!(
            "{suggested}Visitor comments may be checked through an automated spam detection service."
        ),
    ];
    let headings = [
        "Who we are",
        "Comments",
        "Media",
        "Cookies",
        "Embedded content from other websites",
        "Who we share your data with",
        "How long we retain your data",
        "What rights you have over your data",
        "Where your data is sent",
    ];
    // Paragraph counts after each heading, matching get_default_content().
    let groups = [1, 2, 1, 4, 2, 1, 2, 1, 1];
    let mut parts = Vec::new();
    let mut cursor = 0;
    for (heading, count) in headings.iter().zip(groups) {
        parts.push(format!(
            "<!-- wp:heading -->\n<h2 class=\"wp-block-heading\">{heading}</h2>\n<!-- /wp:heading -->\n"
        ));
        for paragraph in &paragraphs[cursor..cursor + count] {
            parts.push(format!(
                "<!-- wp:paragraph -->\n<p>{paragraph}</p>\n<!-- /wp:paragraph -->\n"
            ));
        }
        cursor += count;
    }
    parts.concat()
}
