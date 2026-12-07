//! Post content and excerpt rendering for the REST API.
//!
//! `the_content` in WordPress runs several filters. This crate applies
//! `wpautop` and leaves shortcodes as text. Blocks, `wptexturize`, smilies,
//! and `do_shortcode` are not applied (see `reference/spec/QUESTIONS.md`).

/// WordPress `wpautop` for plain text and simple paragraphs.
///
/// Blank lines become paragraphs. A single line break becomes `<br />`.
/// Shortcodes are not expanded.
pub fn wpautop(text: &str) -> String {
    if text.trim().is_empty() {
        return String::new();
    }
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::new();
    for paragraph in split_paragraphs(&normalized) {
        let paragraph = paragraph.trim_matches('\n');
        if paragraph.trim().is_empty() {
            continue;
        }
        let with_breaks = paragraph.replace('\n', "<br />\n");
        let with_breaks = with_breaks.trim_end_matches("<br />\n");
        out.push_str("<p>");
        out.push_str(with_breaks);
        out.push_str("</p>\n");
    }
    out
}

/// `the_content` as this crate renders it: [`wpautop`], shortcodes unchanged.
pub fn render_content(content: &str) -> String {
    wpautop(content)
}

/// REST `excerpt.rendered`.
///
/// An empty stored excerpt is generated from the content (`wp_trim_excerpt`):
/// autop, strip tags, keep 55 words, then autop again. A stored excerpt is
/// autop'd and is not trimmed to 55 words.
pub fn render_excerpt(excerpt: &str, content: &str) -> String {
    let text = if excerpt.trim().is_empty() {
        let generated = strip_tags(&wpautop(content));
        trim_words(&generated, 55, " [&hellip;]")
    } else {
        excerpt.to_string()
    };
    wpautop(&text)
}

fn split_paragraphs(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0;
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\n' {
            let mut next = index + 1;
            while next < bytes.len() && (bytes[next] == b' ' || bytes[next] == b'\t') {
                next += 1;
            }
            if next < bytes.len() && bytes[next] == b'\n' {
                parts.push(&text[start..index]);
                index = next + 1;
                start = index;
                continue;
            }
        }
        index += 1;
    }
    if start < text.len() {
        parts.push(&text[start..]);
    }
    parts
}

fn strip_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '<' {
            for next in chars.by_ref() {
                if next == '>' {
                    break;
                }
            }
        } else {
            out.push(ch);
        }
    }
    out.trim().to_string()
}

/// `wp_get_attachment_url` when `upload_url_path` is empty: `{siteurl}/wp-content/uploads/{file}`.
///
/// A stored `upload_url_path` replaces that base. An attached file that is
/// already an absolute URL is returned as stored.
#[must_use]
pub fn attachment_source_url(site_url: &str, upload_url_path: &str, attached_file: &str) -> String {
    let file = attached_file.trim();
    if file.is_empty() {
        return String::new();
    }
    if file.starts_with("http://") || file.starts_with("https://") {
        return file.to_string();
    }
    let base = if upload_url_path.trim().is_empty() {
        format!(
            "{}/wp-content/uploads",
            site_url.trim_end_matches(['/', '\\'])
        )
    } else {
        upload_url_path
            .trim()
            .trim_end_matches(['/', '\\'])
            .to_string()
    };
    format!("{base}/{}", file.trim_start_matches('/'))
}

/// `get_attachment_link` for a pretty or plain permalink structure.
///
/// A parent permalink without `?` becomes `{parent}/{slug}/`. An unattached
/// file (`parent_id` ≤ 0) uses the attachment slug at the site root. A parent
/// whose permalink contains `?`, or a parent id with no permalink, uses
/// `?attachment_id=` rather than the unattached slug. Plain structures use
/// `?attachment_id=`. WordPress 6.8 does not swap this for the file URL when
/// `wp_attachment_pages_enabled` is `0`.
#[must_use]
pub fn attachment_permalink(
    home: &str,
    structure: &str,
    id: i64,
    slug: &str,
    parent_id: i64,
    parent_link: Option<&str>,
) -> String {
    let home = home.trim_end_matches(['/', '\\']);
    let pretty = !structure.is_empty();
    if pretty && parent_id <= 0 && !slug.is_empty() {
        let mut link = format!("{home}/{slug}");
        if structure.ends_with('/') {
            link.push('/');
        }
        return link;
    }
    if pretty
        && parent_id > 0
        && let Some(parent) = parent_link.filter(|link| !link.is_empty() && !link.contains('?'))
    {
        let parent = parent.trim_end_matches('/');
        let name =
            if slug.bytes().all(|byte| byte.is_ascii_digit()) || structure.contains("%category%") {
                format!("attachment/{slug}")
            } else {
                slug.to_string()
            };
        let mut link = format!("{parent}/{name}");
        if structure.ends_with('/') {
            link.push('/');
        }
        return link;
    }
    format!("{home}/?attachment_id={id}")
}

/// `the_content` for an attachment: `prepend_attachment`, then [`wpautop`] of the description.
///
/// The image tag follows the fixture's recorded order (`loading`, `decoding`,
/// dimensions, `src`, `class`, `alt`). Intermediate `srcset` sizes are not
/// generated. See `reference/spec/QUESTIONS.md`.
#[must_use]
pub fn attachment_description(
    content: &str,
    source_url: &str,
    width: i64,
    height: i64,
    alt: &str,
    is_image: bool,
    title: &str,
) -> String {
    let lead = attachment_lead(source_url, width, height, alt, is_image, title);
    let body = wpautop(content);
    if lead.is_empty() {
        body
    } else if body.is_empty() {
        lead
    } else {
        format!("{lead}{body}")
    }
}

fn attachment_lead(
    source_url: &str,
    width: i64,
    height: i64,
    alt: &str,
    is_image: bool,
    title: &str,
) -> String {
    if source_url.is_empty() {
        return String::new();
    }
    let href = escape_attr(source_url);
    if is_image {
        let mut attrs = String::from("loading=\"lazy\" decoding=\"async\"");
        if width > 0 {
            attrs.push_str(&format!(" width=\"{width}\""));
        }
        if height > 0 {
            attrs.push_str(&format!(" height=\"{height}\""));
        }
        attrs.push_str(&format!(
            " src=\"{}\" class=\"attachment-medium size-medium\" alt=\"{}\"",
            escape_attr(source_url),
            escape_attr(alt)
        ));
        format!("<p class=\"attachment\"><a href='{href}'><img {attrs} /></a></p>\n")
    } else {
        let text = if title.is_empty() {
            escape_html(source_url)
        } else {
            escape_html(title)
        };
        format!("<p class=\"attachment\"><a href='{href}'>{text}</a></p>\n")
    }
}

fn escape_attr(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('\'', "&#039;")
        .replace('<', "&lt;")
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn trim_words(text: &str, count: usize, more: &str) -> String {
    let words: Vec<&str> = text
        .split([' ', '\n', '\r', '\t'])
        .filter(|word| !word.is_empty())
        .collect();
    if words.len() > count {
        format!("{}{more}", words[..count].join(" "))
    } else {
        words.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_is_one_paragraph() {
        assert_eq!(wpautop(""), "");
        assert_eq!(wpautop("   \n"), "");
        assert_eq!(
            wpautop("Fixture body for post 01."),
            "<p>Fixture body for post 01.</p>\n"
        );
    }

    #[test]
    fn blank_lines_split_paragraphs_and_single_breaks_become_br() {
        assert_eq!(wpautop("Hello\n\nWorld"), "<p>Hello</p>\n<p>World</p>\n");
        assert_eq!(wpautop("Hello\nWorld"), "<p>Hello<br />\nWorld</p>\n");
    }

    #[test]
    fn shortcodes_stay_in_the_paragraph() {
        assert_eq!(
            render_content("[gallery id=\"1\"]"),
            "<p>[gallery id=\"1\"]</p>\n"
        );
    }

    #[test]
    fn short_body_excerpt_matches_autop_of_the_text() {
        let body = "Fixture body for post 01.";
        assert_eq!(render_excerpt("", body), render_content(body));
    }

    #[test]
    fn attachment_urls_and_permalinks_match_the_fixture() {
        assert_eq!(
            attachment_source_url("http://wp.test", "", "2024/01/fixture-two.png"),
            "http://wp.test/wp-content/uploads/2024/01/fixture-two.png"
        );
        assert_eq!(
            attachment_source_url(
                "http://wp.test",
                "https://cdn.example/files/",
                "2024/01/fixture-two.png"
            ),
            "https://cdn.example/files/2024/01/fixture-two.png"
        );
        assert_eq!(
            attachment_permalink(
                "http://wp.test",
                "/%postname%/",
                30,
                "fixture-image-two",
                0,
                None
            ),
            "http://wp.test/fixture-image-two/"
        );
        assert_eq!(
            attachment_permalink(
                "http://wp.test",
                "/%postname%/",
                29,
                "fixture-image-one",
                1,
                Some("http://wp.test/post-01/")
            ),
            "http://wp.test/post-01/fixture-image-one/"
        );
        assert_eq!(
            attachment_permalink("http://wp.test", "", 30, "fixture-image-two", 0, None),
            "http://wp.test/?attachment_id=30"
        );
        assert_eq!(
            attachment_permalink(
                "http://wp.test",
                "/%postname%/",
                31,
                "draft-parent-image",
                24,
                Some("http://wp.test/?p=24")
            ),
            "http://wp.test/?attachment_id=31"
        );
        assert_eq!(
            attachment_permalink(
                "http://wp.test",
                "/%postname%/",
                32,
                "missing-parent-image",
                99,
                None
            ),
            "http://wp.test/?attachment_id=32"
        );
    }

    #[test]
    fn attachment_description_prepends_the_medium_image() {
        let html = attachment_description(
            "Description for fixture image two.",
            "http://wp.test/wp-content/uploads/2024/01/fixture-two.png",
            2,
            2,
            "Blue square",
            true,
            "Fixture Image Two",
        );
        assert_eq!(
            html,
            "<p class=\"attachment\"><a href='http://wp.test/wp-content/uploads/2024/01/fixture-two.png'><img loading=\"lazy\" decoding=\"async\" width=\"2\" height=\"2\" src=\"http://wp.test/wp-content/uploads/2024/01/fixture-two.png\" class=\"attachment-medium size-medium\" alt=\"Blue square\" /></a></p>\n<p>Description for fixture image two.</p>\n"
        );
    }

    #[test]
    fn long_excerpt_gains_the_wordpress_more_string() {
        let words = ["word"; 60].join(" ");
        let excerpt = render_excerpt("", &words);
        assert!(excerpt.contains("[&hellip;]"), "{excerpt}");
        assert!(excerpt.starts_with("<p>"));
        assert!(!excerpt.contains("word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word"));
    }

    #[test]
    fn stored_excerpt_is_not_trimmed_to_fifty_five_words() {
        let stored = ["kept"; 60].join(" ");
        let rendered = render_excerpt(&stored, "ignored body");
        assert_eq!(rendered.matches("kept").count(), 60);
    }
}
