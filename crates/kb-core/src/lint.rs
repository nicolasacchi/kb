//! `kb lint` engine: deterministic structural checks over one kb's source
//! tree. Pure and offline: it reads files, never the daemon, never an index,
//! and never an LLM, so the same tree and config always give the same report.
//!
//! Four classes of finding:
//!
//! - [`Class::DeadLink`]: a relative `href` / `src` (HTML) or link / image
//!   destination (Markdown) whose target does not exist on disk;
//! - [`Class::NotIndexed`]: the target exists but the kb would not index it
//!   (a `skip_patterns` match, or a file outside the source root with an
//!   indexable extension), so the link cannot open inside the kb;
//! - [`Class::MissingMeta`]: an HTML artifact without a `kb-category` or
//!   `kb-tags` meta, the two metas `docs/authoring-artifacts.md` asks for;
//! - [`Class::DuplicateId`]: an element id used more than once in one HTML
//!   artifact (one finding per extra use).
//!
//! Link extraction reuses the parser: HTML goes through
//! [`crate::parser::extract_lint_facts`] (the same scraper pass as the link
//! edges), Markdown through the comrak AST with the shared
//! [`crate::markdown::kb_options`], so code spans and fences are never read as
//! links. Line numbers are best effort for HTML (the parser keeps no source
//! positions, so each value is located by a forward scan of the source) and
//! exact for Markdown.

use crate::extmap::{ExtensionMap, Pipeline};
use crate::strutil::percent_decode;
use crate::watcher::is_skipped;
use std::path::{Component, Path, PathBuf};

/// The kind of problem a [`Finding`] reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    DeadLink,
    NotIndexed,
    MissingMeta,
    DuplicateId,
}

impl Class {
    /// Every class, in report order.
    pub const ALL: [Class; 4] = [
        Class::DeadLink,
        Class::NotIndexed,
        Class::MissingMeta,
        Class::DuplicateId,
    ];

    /// Stable kebab-case name, used by `--class` and in `--json`.
    pub fn as_str(self) -> &'static str {
        match self {
            Class::DeadLink => "dead-link",
            Class::NotIndexed => "not-indexed",
            Class::MissingMeta => "missing-meta",
            Class::DuplicateId => "duplicate-id",
        }
    }

    pub fn parse(s: &str) -> Option<Class> {
        Class::ALL.into_iter().find(|c| c.as_str() == s.trim())
    }
}

/// One problem in one file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Finding {
    /// Source-relative path, forward slashes.
    pub file: String,
    /// 1-based line (best effort for HTML, see the module docs).
    pub line: u32,
    pub class: Class,
    /// The link target as written, the missing meta name, or the duplicate id.
    pub target: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    /// Files read (the artifacts the walk linted).
    pub files_scanned: usize,
    /// Sorted by file, line, class, target.
    pub findings: Vec<Finding>,
}

pub struct LintOptions<'a> {
    pub skip_patterns: &'a [String],
    pub extensions: &'a ExtensionMap,
    /// Limit the walk to this folder, relative to the source root.
    pub subdir: Option<&'a Path>,
    /// Also lint files the kb does not index (matched by `skip_patterns`).
    pub include_skipped: bool,
}

/// Lint the artifacts under `root` (the kb's source folder).
pub fn lint_tree(root: &Path, opts: &LintOptions<'_>) -> crate::Result<Report> {
    let start = match opts.subdir {
        Some(sub) => root.join(sub),
        None => root.to_path_buf(),
    };
    if !start.is_dir() {
        return Err(crate::Error::NotFound(format!(
            "lint root is not a folder: {}",
            start.display()
        )));
    }
    let mut report = Report::default();
    let walker = walkdir::WalkDir::new(&start).sort_by_file_name();
    for entry in walker.into_iter().filter_map(|e| e.ok()) {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let Some(pipeline) = opts.extensions.pipeline(path) else {
            continue;
        };
        if !opts.include_skipped && is_skipped(path, root, opts.skip_patterns) {
            continue;
        }
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let src = String::from_utf8_lossy(&bytes);
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel_str = rel_string(rel);
        report.files_scanned += 1;
        let mut raw_links: Vec<RawLink> = Vec::new();
        match pipeline {
            Pipeline::Html => {
                html_findings(&src, &rel_str, &mut report.findings);
                raw_links = html_links(&src);
            }
            Pipeline::Markdown => raw_links.extend(markdown_links(&src)),
        }
        let dir = path.parent().unwrap_or(root);
        for l in raw_links {
            if let Some(class) = classify_link(&l.target, dir, root, opts) {
                report.findings.push(Finding {
                    file: rel_str.clone(),
                    line: l.line,
                    class,
                    target: l.target,
                });
            }
        }
    }
    report.findings.sort();
    Ok(report)
}

/// The relative links of a document that led to a file from `old_dir` and lead
/// to nothing from `new_dir`: what a move of the document alone has broken.
pub fn broken_by_move(
    src: &str,
    pipeline: Pipeline,
    old_dir: &Path,
    new_dir: &Path,
) -> Vec<String> {
    let links = match pipeline {
        Pipeline::Html => html_links(src),
        Pipeline::Markdown => markdown_links(src),
    };
    let mut broken: Vec<String> = links
        .into_iter()
        .filter(|l| {
            let Some(rel) = relative_path_part(&l.target).map(percent_decode) else {
                return false;
            };
            !rel.starts_with('/')
                && normalize(&old_dir.join(&rel)).exists()
                && !normalize(&new_dir.join(&rel)).exists()
        })
        .map(|l| l.target)
        .collect();
    broken.sort();
    broken.dedup();
    broken
}

fn rel_string(rel: &Path) -> String {
    rel.components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect::<Vec<_>>()
        .join("/")
}

struct RawLink {
    target: String,
    line: u32,
}

/// `Some(class)` when `target`, written in a file under `dir`, is a problem.
fn classify_link(target: &str, dir: &Path, root: &Path, opts: &LintOptions<'_>) -> Option<Class> {
    let path_part = relative_path_part(target)?;
    let decoded = percent_decode(path_part);
    // A browser treats `%2Fetc` as a relative name; `Path::join` would let an
    // absolute path replace the base. Never resolve outside the document.
    if decoded.starts_with('/') {
        return Some(Class::DeadLink);
    }
    let resolved = normalize(&dir.join(&decoded));
    if !resolved.exists() || (decoded.ends_with('/') && !resolved.is_dir()) {
        return Some(Class::DeadLink);
    }
    if !resolved.is_file() {
        return None;
    }
    let not_indexed = match resolved.strip_prefix(root) {
        Ok(_) => is_skipped(&resolved, root, opts.skip_patterns),
        Err(_) => opts.extensions.is_indexable(&resolved),
    };
    not_indexed.then_some(Class::NotIndexed)
}

/// The path of a relative link with `#fragment` and `?query` stripped, or
/// `None` when the link is not a relative file reference: a scheme
/// (`https:`, `mailto:`, `data:`), protocol-relative (`//`), root-absolute
/// (`/`), a pure fragment or query, or a template placeholder.
pub fn relative_path_part(target: &str) -> Option<&str> {
    let t = target.trim();
    if t.is_empty() || t.starts_with('/') || t.starts_with('#') || t.starts_with('?') {
        return None;
    }
    if t.starts_with('{') || t.starts_with('<') || t.starts_with('$') {
        return None;
    }
    if ["{{", "{%", "<%", "${", "<?"].iter().any(|p| t.contains(p)) {
        return None;
    }
    if has_scheme(t) {
        return None;
    }
    let end = t.find(['#', '?']).unwrap_or(t.len());
    let path = &t[..end];
    (!path.is_empty()).then_some(path)
}

/// RFC 3986 scheme: a letter, then letters, digits, `+`, `-` or `.`, then `:`.
fn has_scheme(t: &str) -> bool {
    let mut chars = t.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    for c in chars {
        if c == ':' {
            return true;
        }
        if !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
            return false;
        }
    }
    false
}

/// Resolve `.` and `..` lexically, the way a browser resolves a relative URL.
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

// --- HTML ------------------------------------------------------------------

fn html_findings(src: &str, rel: &str, out: &mut Vec<Finding>) {
    let fields = crate::parser::extract(src);
    if fields.kb_category.is_none() {
        out.push(meta_finding(rel, "kb-category"));
    }
    if fields.tags.is_empty() {
        out.push(meta_finding(rel, "kb-tags"));
    }
    let facts = crate::parser::extract_lint_facts(src);
    let mut seen = std::collections::HashSet::new();
    let mut cursor = 0usize;
    for id in &facts.ids {
        let at = locate(src, &attr_needles("id", id), &mut cursor);
        if !id.is_empty() && !seen.insert(id.as_str()) {
            out.push(Finding {
                file: rel.to_string(),
                line: line_at(src, at),
                class: Class::DuplicateId,
                target: id.clone(),
            });
        }
    }
}

fn meta_finding(rel: &str, name: &str) -> Finding {
    Finding {
        file: rel.to_string(),
        line: 1,
        class: Class::MissingMeta,
        target: name.to_string(),
    }
}

fn html_links(src: &str) -> Vec<RawLink> {
    let facts = crate::parser::extract_lint_facts(src);
    let mut cursor = 0usize;
    facts
        .refs
        .into_iter()
        .map(|(attr, value)| {
            let at = locate(src, &attr_needles(attr, &value), &mut cursor);
            RawLink {
                line: line_at(src, at),
                target: value,
            }
        })
        .collect()
}

fn attr_needles(attr: &str, value: &str) -> Vec<String> {
    // A `srcset` candidate is one URL inside a longer attribute value.
    if attr == "srcset" {
        return vec![value.to_string()];
    }
    // The parser decodes entities, the source may not (`&amp;`): fall back to
    // the value up to its first `&`.
    let head = value.split('&').next().unwrap_or(value);
    vec![
        format!("{attr}=\"{value}\""),
        format!("{attr}='{value}'"),
        format!("{attr}={value}"),
        format!("{attr}=\"{head}"),
        format!("{attr}='{head}"),
    ]
}

/// Find the first needle at or after `*cursor`, advance the cursor past it and
/// return the byte offset; `None` (cursor unchanged) when nothing matches.
fn locate(src: &str, needles: &[String], cursor: &mut usize) -> Option<usize> {
    if let Some(at) = locate_in(src, needles, cursor) {
        return Some(at);
    }
    // Mixed-case attribute names (`HREF=`): retry ASCII case-insensitively.
    // `to_ascii_lowercase` keeps byte offsets identical.
    let lower_src = src.to_ascii_lowercase();
    let lower: Vec<String> = needles.iter().map(|n| n.to_ascii_lowercase()).collect();
    locate_in(&lower_src, &lower, cursor)
}

fn locate_in(src: &str, needles: &[String], cursor: &mut usize) -> Option<usize> {
    let from = (*cursor).min(src.len());
    let hay = src.get(from..)?;
    let best = needles
        .iter()
        .filter_map(|n| hay.find(n.as_str()).map(|i| (i, n.len())))
        .min_by_key(|(i, _)| *i)?;
    let at = from + best.0;
    *cursor = at + best.1;
    Some(at)
}

fn line_at(src: &str, at: Option<usize>) -> u32 {
    let Some(at) = at else { return 1 };
    let n = src.as_bytes()[..at.min(src.len())]
        .iter()
        .filter(|b| **b == b'\n')
        .count();
    (n + 1) as u32
}

// --- Markdown --------------------------------------------------------------

fn markdown_links(src: &str) -> Vec<RawLink> {
    use comrak::nodes::NodeValue;
    let (_, body) = crate::markdown::parse_frontmatter(src);
    let src_nobom = src.strip_prefix('\u{feff}').unwrap_or(src);
    let body_start = body.as_ptr() as usize - src_nobom.as_ptr() as usize;
    let line_offset = src_nobom.as_bytes()[..body_start]
        .iter()
        .filter(|b| **b == b'\n')
        .count() as u32;
    let arena = comrak::Arena::new();
    let root = comrak::parse_document(&arena, body, &crate::markdown::kb_options());
    let mut out = Vec::new();
    for node in root.descendants() {
        let data = node.data();
        let line = data.sourcepos.start.line as u32 + line_offset;
        match &data.value {
            NodeValue::Link(l) | NodeValue::Image(l) => out.push(RawLink {
                target: l.url.clone(),
                line,
            }),
            NodeValue::HtmlBlock(h) => push_inline_html(&h.literal, line, &mut out),
            NodeValue::HtmlInline(h) => push_inline_html(h, line, &mut out),
            _ => {}
        }
    }
    out
}

/// Raw HTML inside Markdown: its `href` / `src` count like any HTML link.
fn push_inline_html(literal: &str, base_line: u32, out: &mut Vec<RawLink>) {
    let facts = crate::parser::extract_lint_facts(literal);
    let mut cursor = 0usize;
    for (attr, value) in facts.refs {
        let at = locate(literal, &attr_needles(attr, &value), &mut cursor);
        out.push(RawLink {
            line: base_line + line_at(literal, at) - 1,
            target: value,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const META: &str =
        r#"<meta name="kb-category" content="notes"><meta name="kb-tags" content="a">"#;

    fn page(body: &str) -> String {
        format!("<!doctype html><html><head><title>t</title>{META}</head><body>\n{body}\n</body></html>")
    }

    fn write(root: &Path, rel: &str, content: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, content).unwrap();
    }

    fn run(root: &Path, skip: &[&str], include_skipped: bool) -> Vec<Finding> {
        let skip: Vec<String> = skip.iter().map(|s| s.to_string()).collect();
        let ext = ExtensionMap::default();
        lint_tree(
            root,
            &LintOptions {
                skip_patterns: &skip,
                extensions: &ext,
                subdir: None,
                include_skipped,
            },
        )
        .unwrap()
        .findings
    }

    fn of(f: &[Finding], c: Class) -> Vec<(String, u32, String)> {
        f.iter()
            .filter(|x| x.class == c)
            .map(|x| (x.file.clone(), x.line, x.target.clone()))
            .collect()
    }

    #[test]
    fn relative_path_part_ignores_non_file_references() {
        for t in [
            "",
            "#top",
            "?q=1",
            "/abs/path.html",
            "//cdn.example.com/x.js",
            "https://example.com/a",
            "mailto:a@example.com",
            "tel:123",
            "javascript:void(0)",
            "data:image/png;base64,AAAA",
            "{{ url }}",
            "{% url 'x' %}",
            "${base}/x.html",
            "<%= path %>",
            "<!-- x -->",
        ] {
            assert_eq!(relative_path_part(t), None, "{t}");
        }
    }

    #[test]
    fn relative_path_part_strips_fragment_and_query() {
        assert_eq!(relative_path_part("a/b.html#sec"), Some("a/b.html"));
        assert_eq!(relative_path_part("./b.html?x=1#s"), Some("./b.html"));
        assert_eq!(relative_path_part("../b.html"), Some("../b.html"));
        assert_eq!(relative_path_part("notes.md"), Some("notes.md"));
        // A colon after the first path segment is not a scheme.
        assert_eq!(relative_path_part("a/b:c.html"), Some("a/b:c.html"));
    }

    #[test]
    fn dead_links_in_html_cover_href_and_src() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "ok.html", &page(""));
        write(d.path(), "assets/pic.png", "x");
        write(
            d.path(),
            "sub/a.html",
            &page(
                "<a href=\"../ok.html#s\">ok</a>\n<a href=\"gone.html\">dead</a>\n\
                 <img src=\"../assets/pic.png\"><img src=\"../assets/none.png?v=2\">\n\
                 <a href=\"https://example.com/x\">ext</a><a href=\"/root.html\">abs</a>\n\
                 <a href=\"#frag\">f</a><a href=\"%C3%A8.html\">encoded</a>",
            ),
        );
        let f = run(d.path(), &[], false);
        let dead = of(&f, Class::DeadLink);
        assert_eq!(
            dead,
            vec![
                ("sub/a.html".into(), 3, "gone.html".into()),
                ("sub/a.html".into(), 4, "../assets/none.png?v=2".into()),
                ("sub/a.html".into(), 6, "%C3%A8.html".into()),
            ]
        );
    }

    #[test]
    fn percent_encoded_target_resolves() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "a b.html", &page(""));
        write(d.path(), "i.html", &page("<a href=\"a%20b.html\">x</a>"));
        assert!(of(&run(d.path(), &[], false), Class::DeadLink).is_empty());
    }

    #[test]
    fn directory_target_counts_as_existing() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "dir/x.html", &page(""));
        write(
            d.path(),
            "i.html",
            &page("<a href=\"dir/\">d</a><a href=\"nodir/\">n</a>"),
        );
        let dead = of(&run(d.path(), &[], false), Class::DeadLink);
        assert_eq!(dead, vec![("i.html".into(), 2, "nodir/".into())]);
    }

    #[test]
    fn dead_links_in_markdown_skip_code_and_read_frontmatter_offset() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "real.md", "# r\n");
        write(
            d.path(),
            "n.md",
            "---\ntitle: T\nkb-tags: a\n---\n# H\n\n[ok](real.md) [dead](missing.md#x)\n\n\
             `[code](nope.md)`\n\n```\n[fence](nope2.md)\n```\n\n\
             ![img](pics/none.png)\n\n[ext](https://example.com) [frag](#h)\n\n\
             <a href=\"raw-missing.html\">raw</a>\n",
        );
        let f = run(d.path(), &[], false);
        assert_eq!(
            of(&f, Class::DeadLink),
            vec![
                ("n.md".into(), 7, "missing.md#x".into()),
                ("n.md".into(), 15, "pics/none.png".into()),
                ("n.md".into(), 19, "raw-missing.html".into()),
            ]
        );
        // Markdown artifacts are not meta-checked.
        assert!(of(&f, Class::MissingMeta).is_empty());
    }

    #[test]
    fn target_excluded_by_skip_rules_is_not_indexed_not_dead() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "archive/old.html", &page(""));
        write(
            d.path(),
            "live.html",
            &page("<a href=\"archive/old.html\">o</a>"),
        );
        let f = run(d.path(), &["**/archive/**"], false);
        assert_eq!(
            of(&f, Class::NotIndexed),
            vec![("live.html".into(), 2, "archive/old.html".into())]
        );
        assert!(of(&f, Class::DeadLink).is_empty());
        // The skipped file itself is not linted unless asked for.
        let with = run(d.path(), &["**/archive/**"], true);
        assert_eq!(
            of(&with, Class::MissingMeta).len(),
            0,
            "page() carries its metas"
        );
    }

    #[test]
    fn plain_assets_and_indexed_targets_are_clean() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "data.csv", "a,b");
        write(d.path(), "t.html", &page(""));
        write(
            d.path(),
            "i.html",
            &page("<a href=\"data.csv\">c</a><a href=\"t.html\">t</a>"),
        );
        assert!(run(d.path(), &[], false).is_empty());
    }

    #[test]
    fn missing_meta_only_on_html() {
        let d = tempfile::tempdir().unwrap();
        write(
            d.path(),
            "bare.html",
            "<html><head><title>t</title></head><body>x</body></html>",
        );
        write(
            d.path(),
            "half.html",
            "<html><head><meta name=\"kb-category\" content=\"c\"></head><body>x</body></html>",
        );
        write(
            d.path(),
            "blank.html",
            "<html><head><meta name=\"kb-category\" content=\" \"><meta name=\"kb-tags\" content=\", \"></head><body>x</body></html>",
        );
        write(d.path(), "note.md", "# plain\n");
        let m = of(&run(d.path(), &[], false), Class::MissingMeta);
        assert_eq!(
            m,
            vec![
                ("bare.html".into(), 1, "kb-category".into()),
                ("bare.html".into(), 1, "kb-tags".into()),
                ("blank.html".into(), 1, "kb-category".into()),
                ("blank.html".into(), 1, "kb-tags".into()),
                ("half.html".into(), 1, "kb-tags".into()),
            ]
        );
    }

    #[test]
    fn duplicate_ids_report_each_extra_use_inside_one_artifact() {
        let d = tempfile::tempdir().unwrap();
        write(
            d.path(),
            "a.html",
            &page(
                "<h2 id=\"s1\">a</h2>\n<h2 id=\"s2\">b</h2>\n<h2 id=\"s1\">c</h2>\n<p id='s1'>d</p>\n\
                 <template id=\"kb-prompt\"><p id=\"s2\">example</p></template>",
            ),
        );
        write(
            d.path(),
            "b.html",
            &page("<h2 id=\"s1\">other file, no clash</h2>"),
        );
        let dup = of(&run(d.path(), &[], false), Class::DuplicateId);
        assert_eq!(
            dup,
            vec![
                ("a.html".into(), 4, "s1".into()),
                ("a.html".into(), 5, "s1".into()),
            ]
        );
    }

    #[test]
    fn subdir_limits_the_walk_and_report_is_sorted() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "z/b.html", &page("<a href=\"x.html\">x</a>"));
        write(d.path(), "a/a.html", &page("<a href=\"x.html\">x</a>"));
        let ext = ExtensionMap::default();
        let r = lint_tree(
            d.path(),
            &LintOptions {
                skip_patterns: &[],
                extensions: &ext,
                subdir: Some(Path::new("z")),
                include_skipped: false,
            },
        )
        .unwrap();
        assert_eq!(r.files_scanned, 1);
        assert_eq!(r.findings.len(), 1);
        let all = run(d.path(), &[], false);
        let files: Vec<&str> = all.iter().map(|f| f.file.as_str()).collect();
        assert_eq!(files, vec!["a/a.html", "z/b.html"]);
    }

    #[test]
    fn missing_root_is_an_error_not_a_clean_pass() {
        let d = tempfile::tempdir().unwrap();
        let ext = ExtensionMap::default();
        let r = lint_tree(
            &d.path().join("gone"),
            &LintOptions {
                skip_patterns: &[],
                extensions: &ext,
                subdir: None,
                include_skipped: false,
            },
        );
        assert!(r.is_err());
    }

    #[test]
    fn srcset_and_poster_candidates_are_checked() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "real.png", "x");
        write(
            d.path(),
            "a.html",
            &page(
                "<img src=\"real.png\" srcset=\"real.png 1x, gone1.png 2x\">\n\
                 <video poster=\"gone2.png\"></video>",
            ),
        );
        let f = run(d.path(), &[], false);
        assert_eq!(
            of(&f, Class::DeadLink),
            vec![
                ("a.html".into(), 2, "gone1.png".into()),
                ("a.html".into(), 3, "gone2.png".into()),
            ]
        );
    }

    #[test]
    fn encoded_slash_and_trailing_slash_do_not_escape_or_hide() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "p.html", &page(""));
        write(
            d.path(),
            "a.html",
            &page("<a href=\"%2Fetc\">a</a>\n<a href=\"p.html/\">b</a>"),
        );
        let f = run(d.path(), &[], false);
        let dead: Vec<String> = of(&f, Class::DeadLink).into_iter().map(|x| x.2).collect();
        assert_eq!(dead, vec!["%2Fetc", "p.html/"]);
    }

    #[test]
    fn uppercase_attribute_names_still_get_a_line() {
        let d = tempfile::tempdir().unwrap();
        write(
            d.path(),
            "a.html",
            &page("<p>x</p>\n<a HREF=\"gone.html\">a</a>"),
        );
        let f = run(d.path(), &[], false);
        assert_eq!(
            of(&f, Class::DeadLink),
            vec![("a.html".into(), 3, "gone.html".into())]
        );
    }

    #[test]
    fn class_names_round_trip() {
        for c in Class::ALL {
            assert_eq!(Class::parse(c.as_str()), Some(c));
        }
        assert_eq!(Class::parse("nope"), None);
    }

    #[test]
    fn broken_by_move_names_only_links_that_worked_before() {
        let tmp = tempfile::tempdir().unwrap();
        let (old, new) = (tmp.path().join("a"), tmp.path().join("b"));
        std::fs::create_dir_all(old.join("assets")).unwrap();
        std::fs::create_dir(&new).unwrap();
        for file in ["a/assets/x y.png", "a/both.html", "b/both.html"] {
            std::fs::write(tmp.path().join(file), "x").unwrap();
        }
        let html = "<img src=\"assets/x%20y.png\"><a href=\"both.html#s\">b</a>\
                    <a href=\"never.html\">n</a><a href=\"https://example.com/\">e</a>";
        let broken = broken_by_move(html, Pipeline::Html, &old, &new);
        assert_eq!(broken, ["assets/x%20y.png"]);
        let md = "![x](assets/x%20y.png) [b](both.html)\n";
        assert_eq!(broken_by_move(md, Pipeline::Markdown, &old, &new), broken);
    }
}
