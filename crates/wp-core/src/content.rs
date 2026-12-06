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
