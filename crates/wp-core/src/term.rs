//! Term permalinks and the slug normalisation `get_terms` applies to `slug`.

/// Arguments for [`term_link`].
#[derive(Debug, Clone, Copy)]
pub struct TermLink<'a> {
    pub home: &'a str,
    pub structure: &'a str,
    /// `category` or `post_tag`.
    pub taxonomy: &'a str,
    pub id: i64,
    pub slug: &'a str,
    /// Parent slugs from the root down to, but not including, this term.
    /// Categories use them. Tags do not.
    pub ancestor_slugs: &'a [&'a str],
    pub category_base: &'a str,
    pub tag_base: &'a str,
}

/// `get_term_link` for the built-in category and tag taxonomies.
///
/// An empty permalink structure uses `?cat=` or `?tag=`. Otherwise the link is
/// `{front}{base}/{slug}/`, with a trailing slash when the structure has one.
/// `front` is the permalink structure before the first `%`. An empty base
/// option falls back to `category` or `tag`.
#[must_use]
pub fn term_link(args: TermLink<'_>) -> String {
    let home = args.home.trim_end_matches('/');
    if args.structure.is_empty() {
        return match args.taxonomy {
            "category" => format!("{home}/?cat={}", args.id),
            "post_tag" => format!("{home}/?tag={}", args.slug),
            _ => format!("{home}/?taxonomy={}&term={}", args.taxonomy, args.slug),
        };
    }
    let base = match args.taxonomy {
        "category" => configured_base(args.category_base, "category"),
        "post_tag" => configured_base(args.tag_base, "tag"),
        other => configured_base(other, other),
    };
    let front = args.structure.split('%').next().unwrap_or("");
    let mut slugs: Vec<&str> = Vec::new();
    if args.taxonomy == "category" {
        slugs.extend(args.ancestor_slugs.iter().copied());
    }
    slugs.push(args.slug);
    let mut path = format!("{front}{base}/{}", slugs.join("/"));
    if args.structure.ends_with('/') {
        if !path.ends_with('/') {
            path.push('/');
        }
    } else {
        while path.ends_with('/') {
            path.pop();
        }
    }
    format!("{home}/{}", path.trim_start_matches('/'))
}

/// `sanitize_title` for ASCII slugs: lowercase, spaces and dots become dashes,
/// other characters drop, and dashes are collapsed and trimmed.
///
/// `remove_accents` is not applied. Non-ASCII letters are dropped. See
/// `reference/spec/QUESTIONS.md`.
#[must_use]
pub fn sanitize_title(value: &str) -> String {
    let lower = value.to_lowercase();
    let mut out = String::new();
    let mut dash = false;
    for ch in lower.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '%' {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(ch);
        } else if ch == '.' || ch == '-' || ch.is_whitespace() {
            dash = true;
        }
    }
    out
}

/// Reduced `sanitize_text_field` for a term name: strip `<…>` tags, collapse
/// whitespace, trim, and keep the first 200 characters (`wp_terms.name`).
///
/// Invalid UTF-8 is already rejected by JSON. Percent-encoded octets and
/// `wp_pre_kses_less_than` are not applied. See `reference/spec/QUESTIONS.md`.
#[must_use]
pub fn sanitize_term_name(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.chars();
    let mut space = false;
    while let Some(ch) = chars.next() {
        if ch == '<' {
            for next in chars.by_ref() {
                if next == '>' {
                    break;
                }
            }
            space = true;
            continue;
        }
        if ch.is_whitespace() {
            space = true;
            continue;
        }
        if space && !out.is_empty() {
            out.push(' ');
        }
        space = false;
        out.push(ch);
        if out.chars().count() == 200 {
            break;
        }
    }
    out
}

/// `wp_unique_term_slug` for one taxonomy: the base slug, then `-2`, `-3`, …
///
/// `taken` is true when another term in that taxonomy already uses the slug.
/// An empty base is returned unchanged so the caller can fall back to the
/// term id. Slug uniqueness across taxonomies is not checked.
#[must_use]
pub fn unique_term_slug(slug: &str, mut taken: impl FnMut(&str) -> bool) -> String {
    if slug.is_empty() || !taken(slug) {
        return slug.to_string();
    }
    let mut suffix = 2u32;
    loop {
        let alt = format!("{slug}-{suffix}");
        if !taken(&alt) || suffix == 10_000 {
            return alt;
        }
        suffix += 1;
    }
}

fn configured_base(value: &str, fallback: &str) -> String {
    let trimmed = value.trim_matches('/');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link<'a>(
        structure: &'a str,
        taxonomy: &'a str,
        id: i64,
        slug: &'a str,
        ancestors: &'a [&'a str],
        category_base: &'a str,
        tag_base: &'a str,
    ) -> String {
        term_link(TermLink {
            home: "http://wp.test/",
            structure,
            taxonomy,
            id,
            slug,
            ancestor_slugs: ancestors,
            category_base,
            tag_base,
        })
    }

    #[test]
    fn pretty_permalinks_use_the_default_bases() {
        assert_eq!(
            link("/%postname%/", "category", 3, "guides", &[], "", ""),
            "http://wp.test/category/guides/"
        );
        assert_eq!(
            link("/%postname%/", "post_tag", 5, "rust", &[], "", ""),
            "http://wp.test/tag/rust/"
        );
    }

    #[test]
    fn empty_structure_uses_query_vars() {
        assert_eq!(
            link("", "category", 3, "guides", &[], "", ""),
            "http://wp.test/?cat=3"
        );
        assert_eq!(
            link("", "post_tag", 5, "rust", &[], "", ""),
            "http://wp.test/?tag=rust"
        );
    }

    #[test]
    fn category_children_include_ancestor_slugs() {
        assert_eq!(
            link(
                "/%postname%/",
                "category",
                9,
                "child",
                &["news", "guides"],
                "",
                ""
            ),
            "http://wp.test/category/news/guides/child/"
        );
        assert_eq!(
            link("/%postname%/", "post_tag", 9, "child", &["news"], "", ""),
            "http://wp.test/tag/child/"
        );
    }

    #[test]
    fn bases_and_front_follow_the_structure() {
        assert_eq!(
            link(
                "/blog/%postname%/",
                "category",
                2,
                "news",
                &[],
                "topics",
                ""
            ),
            "http://wp.test/blog/topics/news/"
        );
        assert_eq!(
            link("/%postname%", "post_tag", 5, "rust", &[], "", "label"),
            "http://wp.test/label/rust"
        );
    }

    #[test]
    fn titles_become_slugs() {
        assert_eq!(sanitize_title("News"), "news");
        assert_eq!(sanitize_title("hello world"), "hello-world");
        assert_eq!(sanitize_title("foo...bar"), "foo-bar");
        assert_eq!(sanitize_title("-rock & roll-"), "rock-roll");
        assert_eq!(sanitize_title("hello_world"), "hello_world");
        assert_eq!(sanitize_title("@@@"), "");
    }

    #[test]
    fn term_names_drop_tags_and_extra_space() {
        assert_eq!(sanitize_term_name("  News \n desk  "), "News desk");
        assert_eq!(sanitize_term_name("Hello <b>World</b>"), "Hello World");
        assert_eq!(sanitize_term_name("0"), "0");
        assert_eq!(sanitize_term_name("<em></em>"), "");
    }

    #[test]
    fn term_slugs_gain_a_numeric_suffix() {
        assert_eq!(unique_term_slug("news", |_| false), "news");
        assert_eq!(unique_term_slug("", |_| true), "");
        let taken = |slug: &str| slug == "news" || slug == "news-2";
        assert_eq!(unique_term_slug("news", taken), "news-3");
    }
}
