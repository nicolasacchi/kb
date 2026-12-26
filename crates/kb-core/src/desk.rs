//! The marks a `kb desk` draft carries in its own source: category `handoff`,
//! the provenance tags with `draft`, `kb-capture-original`, `kb-capture-at`,
//! `kb-session` and the display-only `kb-expires-at`.
//!
//! `offer` puts them in ([`stamp`]), `update` carries them over to the new text
//! ([`restamp`]) and `promote` takes the ones that only a draft has out again
//! ([`leave_desk`]). Each mark is there once, also when the new text is an
//! edited copy of the draft and brings its own.

use crate::capture::{html_unescape, sanitize_frontmatter_value, stamp_html_head};
use crate::extmap::Pipeline;
use crate::markdown::{frontmatter_field, set_frontmatter_field};
use crate::meta_edit::{edit_metas, escape_attr, meta_contents, set_meta_content, MetaEdit};
use crate::parser::slugify_tag;
use crate::{Error, Result};

/// `kb-category` of a draft on the desk.
pub const CATEGORY: &str = "handoff";
/// The tag every offer adds.
pub const DRAFT_TAG: &str = "draft";

const ORIGINAL: &str = "kb-capture-original";
const AT: &str = "kb-capture-at";
const SESSION: &str = "kb-session";
const EXPIRES: &str = "kb-expires-at";

/// Values are plain text; the writer escapes them.
#[derive(Debug, Default)]
pub(crate) struct Stamps {
    /// Add the `handoff` category. A category of the document stays in HTML
    /// (it comes first) and is replaced in Markdown, which has room for one.
    pub desk_category: bool,
    pub tags: Vec<String>,
    pub original: Option<String>,
    pub at: Option<String>,
    /// Never replaces a session the document names itself.
    pub session: Option<String>,
    pub expires_at: Option<u64>,
}

pub(crate) fn stamp(src: &str, pipeline: Pipeline, s: &Stamps) -> String {
    let mut fields = Vec::new();
    for (name, value) in [(ORIGINAL, &s.original), (AT, &s.at)] {
        if let Some(v) = value.as_deref().filter(|v| !v.trim().is_empty()) {
            fields.push((name, v.to_string()));
        }
    }
    if let Some(v) = s.session.as_deref().filter(|v| !v.trim().is_empty()) {
        if field(src, pipeline, SESSION).is_none() {
            fields.push((SESSION, v.to_string()));
        }
    }
    if let Some(v) = s.expires_at {
        fields.push((EXPIRES, v.to_string()));
    }
    match pipeline {
        Pipeline::Markdown => {
            let mut out = src.to_string();
            if s.desk_category {
                out = set_frontmatter_field(&out, "kb-category", Some(CATEGORY));
            }
            if !s.tags.is_empty() {
                let own = frontmatter_field(src, "kb-tags").unwrap_or_default();
                out = set_frontmatter_field(&out, "kb-tags", Some(&add_items(own, &s.tags)));
            }
            for (name, v) in fields {
                out = set_frontmatter_field(&out, name, Some(&sanitize_frontmatter_value(&v)));
            }
            out
        }
        Pipeline::Html => {
            let mut out = src.to_string();
            let mut metas = String::new();
            let mut add = |name: &str, raw: &str| {
                metas.push_str(&format!("<meta name=\"{name}\" content=\"{raw}\">\n"));
            };
            if s.desk_category && !has_desk_category(src) {
                add("kb-category", CATEGORY);
            }
            if !s.tags.is_empty() {
                let tags: Vec<String> = s.tags.iter().map(|t| escape_attr(t)).collect();
                let mut merged = false;
                // Only the first element is read, so that is where they go.
                out = edit_metas(&out, "kb-tags", |own| {
                    if std::mem::replace(&mut merged, true) {
                        MetaEdit::Keep
                    } else {
                        MetaEdit::SetRaw(add_items(own, &tags))
                    }
                });
                if !merged {
                    add("kb-tags", &tags.join(", "));
                }
            }
            for (name, v) in fields {
                if meta_contents(&out, name).is_empty() {
                    add(name, &escape_attr(&v));
                } else {
                    out = set_meta_content(&out, name, Some(&v));
                }
            }
            if metas.is_empty() {
                out
            } else {
                stamp_html_head(&out, &metas)
            }
        }
    }
}

/// A draft gets its marks written into the text, so the text must be UTF-8:
/// other bytes would be stored as replacement characters.
pub fn require_utf8(bytes: &[u8]) -> Result<&str> {
    std::str::from_utf8(bytes).map_err(|e| {
        Error::BadRequest(format!(
            "the file is not valid UTF-8 (first bad byte at offset {}); \
             save it as UTF-8 and try again",
            e.valid_up_to()
        ))
    })
}

/// The new text of a draft, with the marks of the text it replaces.
/// `expires_at` renews the expiry; without it the earlier one stays.
pub fn restamp(old: &str, new: &str, pipeline: Pipeline, expires_at: Option<u64>) -> String {
    let own = tags(new, pipeline);
    let mut keep = tags(old, pipeline);
    if own.iter().any(|t| slugify_tag(t) == "source-upload") {
        // An edited copy of the draft: its list is the one the author saw, so
        // a tag that is missing was removed on purpose.
        keep.retain(|t| {
            t.starts_with("source:") || t.starts_with("from:") || slugify_tag(t) == DRAFT_TAG
        });
    }
    let stamps = Stamps {
        desk_category: has_desk_category_in(old, pipeline),
        tags: keep,
        original: field(old, pipeline, ORIGINAL),
        at: field(old, pipeline, AT),
        session: field(old, pipeline, SESSION),
        expires_at: expires_at.or_else(|| self::expires_at(old, pipeline)),
    };
    stamp(new, pipeline, &stamps)
}

/// The `kb-expires-at` of a source, when it is a number.
pub fn expires_at(src: &str, pipeline: Pipeline) -> Option<u64> {
    field(src, pipeline, EXPIRES)?.parse().ok()
}

/// What [`leave_desk`] takes out.
#[derive(Debug, Default)]
pub struct Leave<'a> {
    /// Tags to take out of every `kb-tags`, compared as the indexer stores
    /// them. The text of the others does not change.
    pub remove_tags: &'a [String],
    /// Remove `kb-category` where it is exactly this value.
    pub remove_category: Option<&'a str>,
    pub clear_expires_at: bool,
}

pub fn leave_desk(src: &str, pipeline: Pipeline, l: &Leave<'_>) -> String {
    let gone: Vec<String> = l.remove_tags.iter().map(|t| slugify_tag(t)).collect();
    let is_category = |v: &str| l.remove_category.is_some_and(|c| c.trim() == v.trim());
    let mut out = src.to_string();
    match pipeline {
        Pipeline::Markdown => {
            if let Some(raw) = frontmatter_field(src, "kb-tags") {
                if let Some(left) = remove_items(raw, &gone) {
                    let left = (!left.is_empty()).then_some(left.as_str());
                    out = set_frontmatter_field(&out, "kb-tags", left);
                }
            }
            if field(src, pipeline, "kb-category").is_some_and(|v| is_category(&v)) {
                out = set_frontmatter_field(&out, "kb-category", None);
            }
            if l.clear_expires_at {
                out = set_frontmatter_field(&out, EXPIRES, None);
            }
        }
        Pipeline::Html => {
            out = edit_metas(&out, "kb-tags", |raw| match remove_items(raw, &gone) {
                None => MetaEdit::Keep,
                Some(left) if left.is_empty() => MetaEdit::Remove,
                Some(left) => MetaEdit::SetRaw(left),
            });
            out = edit_metas(&out, "kb-category", |raw| {
                if is_category(&html_unescape(raw)) {
                    MetaEdit::Remove
                } else {
                    MetaEdit::Keep
                }
            });
            if l.clear_expires_at {
                out = edit_metas(&out, EXPIRES, |_| MetaEdit::Remove);
            }
        }
    }
    out
}

fn has_desk_category(html: &str) -> bool {
    meta_contents(html, "kb-category")
        .iter()
        .any(|c| c.trim() == CATEGORY)
}

fn has_desk_category_in(src: &str, pipeline: Pipeline) -> bool {
    match pipeline {
        Pipeline::Html => has_desk_category(src),
        Pipeline::Markdown => field(src, pipeline, "kb-category").as_deref() == Some(CATEGORY),
    }
}

/// The value of one field, `None` when it is absent or blank.
fn field(src: &str, pipeline: Pipeline, name: &str) -> Option<String> {
    let v = match pipeline {
        Pipeline::Markdown => frontmatter_field(src, name)?.trim_matches('"').to_string(),
        Pipeline::Html => html_unescape(meta_contents(src, name).first()?),
    };
    let v = v.trim();
    (!v.is_empty()).then(|| v.to_string())
}

/// Every tag of a source, as written.
fn tags(src: &str, pipeline: Pipeline) -> Vec<String> {
    let raw: Vec<String> = match pipeline {
        Pipeline::Markdown => frontmatter_field(src, "kb-tags")
            .map(str::to_string)
            .into_iter()
            .collect(),
        Pipeline::Html => meta_contents(src, "kb-tags")
            .iter()
            .map(|r| html_unescape(r))
            .collect(),
    };
    let mut out: Vec<String> = Vec::new();
    for item in raw.iter().flat_map(|r| items(wrap(r).1)) {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

/// A list as `(open, inner, close)`: Markdown also allows `[a, b]` and `"a, b"`.
fn wrap(raw: &str) -> (&str, &str, &str) {
    let raw = raw.trim();
    let n = raw.len();
    let quoted = n >= 2 && raw.starts_with('"') && raw.ends_with('"');
    let one_string = quoted && !raw[1..n - 1].contains('"');
    if one_string || (raw.starts_with('[') && raw.ends_with(']')) {
        (&raw[..1], &raw[1..n - 1], &raw[n - 1..])
    } else {
        ("", raw, "")
    }
}

fn items(inner: &str) -> impl Iterator<Item = String> + '_ {
    inner
        .split(',')
        .map(|i| i.trim().trim_matches('"').to_string())
        .filter(|i| !i.is_empty())
}

/// Add to a list the items it does not have yet.
fn add_items(raw: &str, add: &[String]) -> String {
    let (open, inner, close) = wrap(raw);
    let mut have: Vec<String> = items(inner).map(|i| slugify_tag(&i)).collect();
    let mut out = inner.trim().trim_end_matches(',').to_string();
    for item in add {
        let slug = slugify_tag(item);
        if have.contains(&slug) {
            continue;
        }
        if !out.is_empty() {
            out.push_str(", ");
        }
        out.push_str(item);
        have.push(slug);
    }
    format!("{open}{out}{close}")
}

/// The list without the items whose slug is in `gone`; `None` when there was
/// nothing to remove, an empty string when nothing is left.
fn remove_items(raw: &str, gone: &[String]) -> Option<String> {
    let (open, inner, close) = wrap(raw);
    let stays = |i: &&str| {
        let slug = slugify_tag(i);
        slug.is_empty() || !gone.contains(&slug)
    };
    let left: Vec<&str> = inner.split(',').filter(stays).collect();
    if left.len() == inner.split(',').count() {
        return None;
    }
    let left = left.join(",");
    let left = left.trim();
    if items(left).next().is_none() {
        return Some(String::new());
    }
    Some(format!("{open}{left}{close}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(src: &str, p: Pipeline) -> String {
        let stamps = Stamps {
            desk_category: true,
            tags: ["source:upload", "from:cli", "x-y", "draft"]
                .map(String::from)
                .into(),
            original: Some("a & b.html".into()),
            at: Some("100".into()),
            session: Some("sess-1".into()),
            expires_at: Some(2_000),
        };
        stamp(src, p, &stamps)
    }

    fn count(s: &str, what: &str) -> usize {
        s.matches(what).count()
    }

    const NAMES: [&str; 6] = ["kb-category", "kb-tags", ORIGINAL, AT, SESSION, EXPIRES];

    #[test]
    fn restamp_keeps_every_mark_once() {
        for (p, first, second) in [
            (Pipeline::Markdown, "# One\n", "# Two\n"),
            (
                Pipeline::Html,
                "<head><title>1</title></head><p>One</p>",
                "<head><title>2</title></head><p>Two</p>",
            ),
        ] {
            let old = offer(first, p);
            let new = restamp(&old, second, p, None);
            assert!(new.contains("Two") && !new.contains("One"), "{new}");
            for name in NAMES {
                assert_eq!(count(&new, name), 1, "{name}: {new}");
                assert_eq!(field(&new, p, name), field(&old, p, name), "{name}");
            }
            // The next text is an edited copy of the draft.
            let edited = new.replace("Two", "Three");
            assert_eq!(restamp(&new, &edited, p, None), edited);
            // A new expiry changes that field and nothing else.
            assert_eq!(
                restamp(&new, second, p, Some(3_000)),
                new.replace("2000", "3000")
            );
        }
    }

    #[test]
    fn own_tags_share_one_list_with_the_stamps() {
        let html = "<head><meta name=\"kb-tags\" content=\"R&amp;D, Draft\"></head>";
        let out = offer(html, Pipeline::Html);
        assert!(
            out.contains("content=\"R&amp;D, Draft, source:upload, from:cli, x-y\""),
            "{out}"
        );
        assert_eq!(count(&out, "kb-tags"), 1);
        let md = "---\nkb-tags: [\"a\", b]\n---\nx\n";
        let out = offer(md, Pipeline::Markdown);
        assert!(
            out.contains("kb-tags: [\"a\", b, source:upload, from:cli, x-y, draft]\n"),
            "{out}"
        );
    }

    #[test]
    fn a_tag_removed_in_an_edited_copy_stays_removed() {
        let old = offer("# One\n", Pipeline::Markdown);
        let edited = old.replace(", x-y, draft", "");
        let out = restamp(&old, &edited, Pipeline::Markdown, None);
        assert_eq!(
            tags(&out, Pipeline::Markdown),
            ["source:upload", "from:cli", "draft"]
        );
    }

    #[test]
    fn a_session_of_the_document_stays() {
        let old = offer("# One\n", Pipeline::Markdown);
        let out = restamp(
            &old,
            "---\nkb-session: mine\n---\n",
            Pipeline::Markdown,
            None,
        );
        assert_eq!(count(&out, SESSION), 1);
        assert!(out.contains("kb-session: mine\n"), "{out}");
    }

    #[test]
    fn leaving_the_desk_takes_out_only_the_draft_marks() {
        let gone = ["draft".to_string()];
        let leave = Leave {
            remove_tags: &gone,
            remove_category: Some(CATEGORY),
            clear_expires_at: true,
        };
        let md = offer(
            "---\nkb-tags: Mixed_Case,draft , b\n---\n# T\n",
            Pipeline::Markdown,
        );
        let out = leave_desk(&md, Pipeline::Markdown, &leave);
        assert!(
            out.contains("kb-tags: Mixed_Case, b, source:upload, from:cli, x-y\n"),
            "{out}"
        );
        assert!(
            !out.contains("kb-category") && !out.contains(EXPIRES),
            "{out}"
        );
        assert!(out.contains(SESSION) && out.contains(AT) && out.contains(ORIGINAL));

        // Two elements of each kind: how an older offer left them.
        let html = "<head>\n<meta name=\"kb-category\" content=\"design\">\n\
                    <meta name=\"kb-tags\" content=\"R&amp;D,x\">\n\
                    <meta name=\"kb-category\" content=\"handoff\">\n\
                    <meta name=\"kb-tags\" content=\"source:upload, from:cli, draft\">\n\
                    <meta name=\"kb-expires-at\" content=\"2000\">\n</head>";
        assert_eq!(
            leave_desk(html, Pipeline::Html, &leave),
            "<head>\n<meta name=\"kb-category\" content=\"design\">\n\
             <meta name=\"kb-tags\" content=\"R&amp;D,x\">\n\
             <meta name=\"kb-tags\" content=\"source:upload, from:cli\">\n</head>"
        );
        assert_eq!(leave_desk(html, Pipeline::Html, &Leave::default()), html);
    }

    #[test]
    fn a_list_of_drafts_only_goes_away_whole() {
        let gone = ["draft".to_string()];
        assert_eq!(remove_items("draft", &gone).as_deref(), Some(""));
        assert_eq!(remove_items("[draft]", &gone).as_deref(), Some(""));
        assert_eq!(
            remove_items("\"a, draft\"", &gone).as_deref(),
            Some("\"a\"")
        );
        assert_eq!(remove_items("a, drafts", &gone), None);
    }
}
