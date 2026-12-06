//! The WordPress 6.8 golden files exist and cover the requests issue 1 requires.
//! They are produced by `scripts/fixtures/record.sh`, not by this test.

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn fixture_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/wp-6.8")
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()))
}

struct Request {
    name: String,
    method: String,
    path: String,
    auth: Option<String>,
}

fn parse_requests(text: &str) -> Vec<Request> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let mut parts = line.split_whitespace();
            let name = parts
                .next()
                .unwrap_or_else(|| panic!("missing name: {line}"));
            let method = parts
                .next()
                .unwrap_or_else(|| panic!("missing method: {line}"));
            let path = parts
                .next()
                .unwrap_or_else(|| panic!("missing path: {line}"));
            let auth = parts.next().map(str::to_string);
            assert!(
                parts.next().is_none(),
                "extra fields on request line: {line}"
            );
            Request {
                name: name.to_string(),
                method: method.to_string(),
                path: path.to_string(),
                auth,
            }
        })
        .collect()
}

#[test]
fn schema_is_structure_and_sample_is_data() {
    let root = fixture_root();
    let schema = read(&root.join("schema.sql"));
    let sample = read(&root.join("sample.sql"));
    assert!(
        schema.contains("CREATE TABLE `wp_posts`"),
        "schema.sql does not create wp_posts"
    );
    assert!(
        !schema.contains("INSERT INTO"),
        "schema.sql should be structure only"
    );
    assert!(
        sample.contains("INSERT INTO `wp_posts`"),
        "sample.sql does not insert posts"
    );
    assert!(
        !sample.contains("CREATE TABLE"),
        "sample.sql should be data only"
    );
    assert!(
        !sample.contains("FixtureAppPassword0001"),
        "sample.sql contains the application password plaintext"
    );
    assert!(
        !schema.contains("AUTO_INCREMENT="),
        "schema.sql still has a table AUTO_INCREMENT counter"
    );
    assert!(
        !sample.contains("_transient_"),
        "sample.sql still has transients"
    );
    assert!(
        !sample.contains("session_tokens"),
        "sample.sql still has session tokens"
    );
    assert!(
        sample.contains(r#"'cron','a:1:{s:7:\"version\";i:2;}'"#),
        "cron option is not pinned"
    );
    assert!(
        sample.contains("'wp_page_for_privacy_policy','0'"),
        "privacy policy option still points at a seeded post"
    );
}

#[test]
fn sample_rows_match_the_seeded_content() {
    let sample = read(&fixture_root().join("sample.sql"));
    assert_eq!(sample.matches(",'post',").count(), 25, "post rows");
    assert_eq!(sample.matches(",'draft',").count(), 2, "drafts");
    assert_eq!(sample.matches(",'private',").count(), 1, "private posts");
    assert_eq!(sample.matches(",'page',").count(), 3, "pages");
    assert_eq!(sample.matches(",'attachment',").count(), 2, "media");
    assert_eq!(sample.matches("INSERT INTO `wp_users`").count(), 4, "users");
    assert_eq!(
        sample.matches("INSERT INTO `wp_comments`").count(),
        4,
        "comments"
    );
    assert!(
        sample.contains("'sticky_posts','a:1:{i:0;i:1;}'"),
        "post 1 is not the only sticky"
    );
    assert!(
        sample.contains(",26,'http://wp.test/handbook/installation/'"),
        "installation page is not a child of the handbook"
    );
}

#[test]
fn requests_cover_the_acceptance_list() {
    let root = fixture_root();
    let text = read(&root.join("rest/requests.txt"));
    let requests = parse_requests(&text);
    let paths: Vec<&str> = requests
        .iter()
        .map(|request| request.path.as_str())
        .collect();

    assert!(paths.contains(&"/wp-json"));
    assert!(paths.contains(&"/wp-json/wp/v2"));
    assert!(paths.contains(&"/wp-json/wp/v2/posts"));
    assert!(paths.iter().any(|path| path.contains("page=2")));
    assert!(paths.iter().any(|path| path.contains("per_page=5")));
    assert!(paths.iter().any(|path| path.contains("search=")));
    assert!(paths.iter().any(|path| path.contains("categories=")));
    assert!(paths.iter().any(|path| path.contains("tags=")));
    assert!(
        paths
            .iter()
            .any(|path| path.contains("orderby=title") && path.contains("order=asc"))
    );
    assert!(paths.iter().any(|path| path.contains("page=999")));
    assert!(paths.contains(&"/wp-json/wp/v2/posts/1"));
    assert!(paths.contains(&"/wp-json/wp/v2/posts/999999"));
    assert!(paths.contains(&"/wp-json/wp/v2/pages"));
    assert!(paths.contains(&"/wp-json/wp/v2/categories"));
    assert!(paths.contains(&"/wp-json/wp/v2/tags"));
    assert!(paths.contains(&"/wp-json/wp/v2/users"));
    assert!(paths.contains(&"/wp-json/wp/v2/media"));
    assert!(paths.contains(&"/wp-json/wp/v2/comments"));

    let drafts: Vec<&Request> = requests
        .iter()
        .filter(|request| request.path.contains("status=draft"))
        .collect();
    assert!(
        drafts.iter().any(|request| request.auth.is_none()),
        "missing anonymous status=draft request"
    );
    assert!(
        drafts
            .iter()
            .any(|request| request.auth.as_deref() == Some("editor")),
        "missing authenticated status=draft request"
    );

    let normalise = read(&root.join("rest/NORMALISE.md"));
    assert!(normalise.contains("_links"));
    assert!(normalise.contains("cron"));
    assert!(normalise.contains("FixtureAppPassword0001"));
}

#[test]
fn every_request_has_a_recorded_response() {
    let root = fixture_root();
    let requests = parse_requests(&read(&root.join("rest/requests.txt")));
    assert!(!requests.is_empty());
    let allowed_headers = ["Allow", "Link", "X-WP-Total", "X-WP-TotalPages"];

    for request in &requests {
        assert_eq!(request.method, "GET", "{}", request.name);
        let path = root.join(format!("rest/{}.json", request.name));
        let value: Value = serde_json::from_str(&read(&path))
            .unwrap_or_else(|err| panic!("parse {}: {err}", path.display()));
        let status = value
            .get("status")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| panic!("{} has no numeric status", request.name));
        assert!(
            (100..600).contains(&status),
            "{} status {status}",
            request.name
        );
        assert!(value.get("body").is_some(), "{} has no body", request.name);
        let headers = value
            .get("headers")
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("{} headers are not an object", request.name));
        for key in headers.keys() {
            assert!(
                allowed_headers.contains(&key.as_str()),
                "{} recorded unexpected header {key}",
                request.name
            );
        }
    }
}

fn recorded(root: &Path, name: &str) -> Value {
    let path = root.join(format!("rest/{name}.json"));
    serde_json::from_str(&read(&path))
        .unwrap_or_else(|err| panic!("parse {}: {err}", path.display()))
}

#[test]
fn recorded_statuses_match_wordpress() {
    let root = fixture_root();

    let missing = recorded(&root, "post-missing");
    assert_eq!(missing["status"].as_u64(), Some(404));
    assert_eq!(
        missing["body"]["code"].as_str(),
        Some("rest_post_invalid_id")
    );

    let past_end = recorded(&root, "posts-page-past-end");
    assert_eq!(past_end["status"].as_u64(), Some(400));
    assert_eq!(
        past_end["body"]["code"].as_str(),
        Some("rest_post_invalid_page_number")
    );

    let anon = recorded(&root, "posts-draft-anon");
    assert_eq!(anon["status"].as_u64(), Some(400));
    assert_eq!(anon["body"]["code"].as_str(), Some("rest_invalid_param"));
    assert_eq!(
        anon["body"]["data"]["details"]["status"]["code"].as_str(),
        Some("rest_forbidden_status")
    );

    let editor = recorded(&root, "posts-draft-editor");
    assert_eq!(editor["status"].as_u64(), Some(200));
    assert_eq!(editor["headers"]["X-WP-Total"].as_str(), Some("2"));
    let drafts = editor["body"]
        .as_array()
        .unwrap_or_else(|| panic!("draft body"));
    assert_eq!(drafts.len(), 2);
    assert!(
        drafts
            .iter()
            .all(|post| post["status"].as_str() == Some("draft"))
    );

    let posts = recorded(&root, "posts");
    assert_eq!(posts["status"].as_u64(), Some(200));
    assert_eq!(posts["headers"]["X-WP-Total"].as_str(), Some("22"));
    assert_eq!(posts["headers"]["X-WP-TotalPages"].as_str(), Some("3"));

    let post = recorded(&root, "post");
    assert_eq!(post["status"].as_u64(), Some(200));
    assert_eq!(post["body"]["sticky"].as_bool(), Some(true));

    let index = recorded(&root, "index");
    assert_eq!(index["body"]["name"].as_str(), Some("wp-rust fixtures"));
    assert_eq!(index["body"]["url"].as_str(), Some("http://wp.test"));
}
