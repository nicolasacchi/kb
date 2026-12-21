//! Sanitised reader HTML to plain text for the guest read call.
//!
//! INPUT CONTRACT: the argument of [`to_text`] is ALWAYS the output of
//! [`crate::reader_html::render_body`], a fragment restricted to
//! [`crate::reader_html::TAGS`] with the kb-prompt stripped and the outbound
//! rules applied. Never call it on raw artifact HTML: it does no sanitising
//! of its own and relies on the allowlist having run.
//!
//! The text is the product: windows, outline offsets and `rev` are all cut
//! from the final string, so the three always agree. No attribute value
//! other than an image's `alt` and a resolvable same-kb link target ever
//! reaches the output: no `src`, no `data:` URI, no foreign `href`.
//!
//! One deliberate normalisation: the output never holds three consecutive
//! newlines, so a code block with two blank lines in a row is stored with one.

use std::collections::HashMap;

use scraper::{Html, Node};
use sha2::{Digest as _, Sha256};

type NodeRef<'a> = ego_tree::NodeRef<'a, Node>;

/// One heading of the document that carries an `id`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Heading {
    pub id: String,
    pub level: u8,
    pub text: String,
    /// Byte offset of the heading's line in [`GuestText::text`].
    pub offset: usize,
}

/// The converted document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestText {
    pub text: String,
    /// Headings that have an `id`, in document order.
    pub headings: Vec<Heading>,
    /// `(offset, level)` of EVERY heading, with or without an id: section
    /// windows end at the next heading of the same or a higher level.
    bounds: Vec<(usize, u8)>,
}

/// What a link may resolve to.
pub struct TextCtx<'a> {
    /// The kb the document lives in.
    pub kb: &'a str,
    /// `href` exactly as it appears in the sanitised HTML to the id of the
    /// document it names inside the SAME kb.
    pub links: &'a HashMap<String, String>,
}

/// How a tag is converted. Every tag of [`reader_html::TAGS`] is classified
/// in [`CLASSES`]; a test fails the build when one is not.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Class {
    /// Heading of the given level.
    Heading(u8),
    /// A container of blocks (and of loose inline runs).
    Block,
    List {
        ordered: bool,
    },
    Item,
    Quote,
    Pre,
    Table,
    Caption,
    Hr,
    Br,
    Link,
    Image,
    Code,
    Em,
    Strong,
    /// Its text content only.
    Inline,
}

/// The one classification table.
const CLASSES: &[(&str, Class)] = &[
    ("a", Class::Link),
    ("abbr", Class::Inline),
    ("article", Class::Block),
    ("aside", Class::Block),
    ("b", Class::Strong),
    ("blockquote", Class::Quote),
    ("br", Class::Br),
    ("caption", Class::Caption),
    ("cite", Class::Inline),
    ("code", Class::Code),
    ("dd", Class::Block),
    ("del", Class::Inline),
    ("div", Class::Block),
    ("dl", Class::Block),
    ("dt", Class::Block),
    ("em", Class::Em),
    ("figcaption", Class::Block),
    ("figure", Class::Block),
    ("footer", Class::Block),
    ("h1", Class::Heading(1)),
    ("h2", Class::Heading(2)),
    ("h3", Class::Heading(3)),
    ("h4", Class::Heading(4)),
    ("h5", Class::Heading(5)),
    ("h6", Class::Heading(6)),
    ("header", Class::Block),
    ("hr", Class::Hr),
    ("i", Class::Em),
    ("img", Class::Image),
    ("ins", Class::Inline),
    ("kbd", Class::Inline),
    ("li", Class::Item),
    ("main", Class::Block),
    ("mark", Class::Inline),
    ("nav", Class::Block),
    ("ol", Class::List { ordered: true }),
    ("p", Class::Block),
    ("pre", Class::Pre),
    ("q", Class::Inline),
    ("s", Class::Inline),
    ("section", Class::Block),
    ("small", Class::Inline),
    ("span", Class::Inline),
    ("strong", Class::Strong),
    ("sub", Class::Inline),
    ("sup", Class::Inline),
    ("table", Class::Table),
    ("tbody", Class::Block),
    ("td", Class::Block),
    ("tfoot", Class::Block),
    ("th", Class::Block),
    ("thead", Class::Block),
    ("tr", Class::Block),
    ("u", Class::Inline),
    ("ul", Class::List { ordered: false }),
];

fn class_of(name: &str) -> Class {
    CLASSES
        .iter()
        .find(|(n, _)| *n == name)
        // An element outside the table (the fragment's synthetic root, or a
        // tag a later allowlist change lets through) keeps its text.
        .map(|(_, c)| *c)
        .unwrap_or(Class::Block)
}

fn is_block(c: Class) -> bool {
    matches!(
        c,
        Class::Heading(_)
            | Class::Block
            | Class::List { .. }
            | Class::Item
            | Class::Quote
            | Class::Pre
            | Class::Table
            | Class::Caption
            | Class::Hr
    )
}

/// Marker bracketing a heading's index; private-use code points that are
/// stripped from every text node first, so a document cannot forge one.
const MARK_OPEN: char = '\u{E000}';
const MARK_CLOSE: char = '\u{E001}';

struct Cx<'a> {
    ctx: &'a TextCtx<'a>,
    /// `(id, level, text)` per heading, indexed by the marker.
    heads: Vec<(Option<String>, u8, String)>,
}

/// Convert a sanitised fragment to text.
pub fn to_text(sanitised_html: &str, ctx: &TextCtx<'_>) -> GuestText {
    let html = Html::parse_fragment(sanitised_html);
    let mut cx = Cx {
        ctx,
        heads: Vec::new(),
    };
    let blocks = blocks(html.tree.root(), &mut cx);
    let raw = blocks.join("\n\n");
    let collapsed = collapse_newlines(&raw);
    // Resolve markers into offsets over the final string.
    let mut text = String::with_capacity(collapsed.len());
    let mut headings = Vec::new();
    let mut bounds = Vec::new();
    let mut chars = collapsed.chars();
    while let Some(c) = chars.next() {
        if c == MARK_OPEN {
            let mut digits = String::new();
            for d in chars.by_ref() {
                if d == MARK_CLOSE {
                    break;
                }
                digits.push(d);
            }
            let line_start = text.rfind('\n').map(|i| i + 1).unwrap_or(0);
            if let Some((id, level, htext)) =
                digits.parse::<usize>().ok().and_then(|i| cx.heads.get(i))
            {
                bounds.push((line_start, *level));
                if let Some(id) = id {
                    headings.push(Heading {
                        id: id.clone(),
                        level: *level,
                        text: htext.clone(),
                        offset: line_start,
                    });
                }
            }
        } else {
            text.push(c);
        }
    }
    let trimmed = text.trim_matches(|c: char| c == '\n' || c == ' ');
    let mut out = trimmed.to_string();
    if !out.is_empty() {
        out.push('\n');
    }
    // Trimming removed leading bytes: shift every offset by what was cut.
    let lead = text.len()
        - text
            .trim_start_matches(|c: char| c == '\n' || c == ' ')
            .len();
    for h in &mut headings {
        h.offset -= lead.min(h.offset);
    }
    for b in &mut bounds {
        b.0 -= lead.min(b.0);
    }
    GuestText {
        text: out,
        headings,
        bounds,
    }
}

fn collapse_newlines(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut run = 0usize;
    for c in s.chars() {
        if c == '\n' {
            run += 1;
            if run > 2 {
                continue;
            }
        } else {
            run = 0;
        }
        out.push(c);
    }
    out
}

fn push_text(buf: &mut String, t: &str) {
    for c in t.chars() {
        if c == MARK_OPEN || c == MARK_CLOSE {
            continue;
        }
        if c.is_whitespace() {
            if !buf.is_empty() && !buf.ends_with(' ') && !buf.ends_with('\n') {
                buf.push(' ');
            }
        } else {
            buf.push(c);
        }
    }
}

/// Normalise one inline run: each line trimmed, empty lines dropped.
fn flush_inline(run: &mut String, out: &mut Vec<String>) {
    let lines: Vec<&str> = run
        .split('\n')
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if !lines.is_empty() {
        out.push(lines.join("\n"));
    }
    run.clear();
}

/// The blocks of `node`'s children.
fn blocks(node: NodeRef<'_>, cx: &mut Cx<'_>) -> Vec<String> {
    let mut out = Vec::new();
    let mut run = String::new();
    for child in node.children() {
        match child.value() {
            Node::Text(t) => push_text(&mut run, t),
            Node::Element(e) => {
                let class = class_of(e.name());
                if is_block(class) {
                    flush_inline(&mut run, &mut out);
                    out.extend(block(child, class, cx));
                } else {
                    inline(child, class, cx, &mut run);
                }
            }
            // Fragment / document roots: look through them.
            Node::Document | Node::Fragment => {
                flush_inline(&mut run, &mut out);
                out.extend(blocks(child, cx));
            }
            _ => {}
        }
    }
    flush_inline(&mut run, &mut out);
    out
}

fn block(node: NodeRef<'_>, class: Class, cx: &mut Cx<'_>) -> Vec<String> {
    let Node::Element(el) = node.value() else {
        return Vec::new();
    };
    match class {
        Class::Heading(level) => {
            let text = one_line(&inline_children(node, cx));
            if text.is_empty() {
                return Vec::new();
            }
            let id = el.attr("id").map(str::to_string).filter(|s| !s.is_empty());
            let idx = cx.heads.len();
            cx.heads.push((id, level, text.clone()));
            vec![format!(
                "{MARK_OPEN}{idx}{MARK_CLOSE}{} {text}",
                "#".repeat(level as usize)
            )]
        }
        Class::List { ordered } => {
            let mut items = Vec::new();
            let mut n = 0usize;
            for li in node.children() {
                if matches!(li.value(), Node::Element(e) if class_of(e.name()) == Class::Item) {
                    n += 1;
                    let marker = if ordered {
                        format!("{n}. ")
                    } else {
                        "- ".to_string()
                    };
                    if let Some(item) = list_item(li, &marker, cx) {
                        items.push(item);
                    }
                } else {
                    // Text or a stray block directly inside the list.
                    items.extend(blocks_of_single(li, cx));
                }
            }
            if items.is_empty() {
                Vec::new()
            } else {
                vec![items.join("\n")]
            }
        }
        Class::Item => list_item(node, "- ", cx).into_iter().collect(),
        Class::Quote => {
            let inner = blocks(node, cx).join("\n\n");
            if inner.is_empty() {
                return Vec::new();
            }
            vec![inner
                .lines()
                .map(|l| {
                    if l.is_empty() {
                        ">".to_string()
                    } else {
                        format!("> {l}")
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")]
        }
        Class::Pre => {
            let mut raw = String::new();
            pre_text(node, &mut raw);
            let body = raw.strip_suffix('\n').unwrap_or(&raw).to_string();
            let body = body.replace([MARK_OPEN, MARK_CLOSE], "");
            let fence = "`".repeat(longest_backtick_run(&body).max(2) + 1);
            vec![format!("{fence}\n{body}\n{fence}")]
        }
        Class::Table => table(node, cx),
        Class::Caption => {
            let t = one_line(&inline_children(node, cx));
            if t.is_empty() {
                Vec::new()
            } else {
                vec![t]
            }
        }
        Class::Hr => vec!["---".to_string()],
        Class::Block => blocks(node, cx),
        // Not block classes: unreachable from `blocks`, handled for totality.
        _ => {
            let mut run = String::new();
            inline(node, class, cx, &mut run);
            let mut out = Vec::new();
            flush_inline(&mut run, &mut out);
            out
        }
    }
}

/// `blocks` over a single child node (a stray text or element in a list).
fn blocks_of_single(node: NodeRef<'_>, cx: &mut Cx<'_>) -> Vec<String> {
    match node.value() {
        Node::Text(t) => {
            let mut run = String::new();
            push_text(&mut run, t);
            let mut out = Vec::new();
            flush_inline(&mut run, &mut out);
            out
        }
        Node::Element(e) => {
            let class = class_of(e.name());
            if is_block(class) {
                block(node, class, cx)
            } else {
                let mut run = String::new();
                inline(node, class, cx, &mut run);
                let mut out = Vec::new();
                flush_inline(&mut run, &mut out);
                out
            }
        }
        _ => Vec::new(),
    }
}

fn list_item(li: NodeRef<'_>, marker: &str, cx: &mut Cx<'_>) -> Option<String> {
    let parts = blocks(li, cx);
    if parts.is_empty() {
        return None;
    }
    let mut body = String::new();
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            let nested = p.starts_with("- ")
                || p.split_once(". ")
                    .is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            body.push_str(if nested { "\n" } else { "\n\n" });
        }
        body.push_str(p);
    }
    let mut lines = body.lines();
    let first = lines.next().unwrap_or("");
    let mut out = format!("{marker}{first}");
    for l in lines {
        out.push('\n');
        if !l.is_empty() {
            out.push_str("  ");
            out.push_str(l);
        }
    }
    Some(out)
}

fn pre_text(node: NodeRef<'_>, out: &mut String) {
    for c in node.children() {
        match c.value() {
            Node::Text(t) => out.push_str(t),
            Node::Element(e) if e.name() == "br" => out.push('\n'),
            Node::Element(_) => pre_text(c, out),
            _ => {}
        }
    }
}

fn longest_backtick_run(s: &str) -> usize {
    let mut best = 0;
    let mut cur = 0;
    for c in s.chars() {
        if c == '`' {
            cur += 1;
            best = best.max(cur);
        } else {
            cur = 0;
        }
    }
    best
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The inline rendering of everything under `node`, block tags included
/// (their text is kept, separated by a space).
fn inline_children(node: NodeRef<'_>, cx: &mut Cx<'_>) -> String {
    let mut run = String::new();
    for child in node.children() {
        match child.value() {
            Node::Text(t) => push_text(&mut run, t),
            Node::Element(e) => {
                let class = class_of(e.name());
                inline(child, class, cx, &mut run);
                if is_block(class) && !run.ends_with(' ') && !run.ends_with('\n') {
                    run.push(' ');
                }
            }
            _ => {}
        }
    }
    run
}

fn inline(node: NodeRef<'_>, class: Class, cx: &mut Cx<'_>, run: &mut String) {
    let Node::Element(el) = node.value() else {
        return;
    };
    match class {
        Class::Br => {
            if !run.is_empty() && !run.ends_with('\n') {
                run.push('\n');
            }
        }
        Class::Image => {
            let alt = one_line(el.attr("alt").unwrap_or(""));
            let alt: String = alt
                .chars()
                .filter(|c| *c != '[' && *c != ']' && *c != MARK_OPEN && *c != MARK_CLOSE)
                .collect();
            if run.chars().last().is_some_and(|c| !c.is_whitespace()) {
                run.push(' ');
            }
            if alt.is_empty() {
                run.push_str("[image]");
            } else {
                run.push_str(&format!("[image: {alt}]"));
            }
        }
        Class::Code => {
            let mut t = String::new();
            pre_text(node, &mut t);
            let t = one_line(&t.replace([MARK_OPEN, MARK_CLOSE], ""));
            if t.is_empty() {
                return;
            }
            let fence = "`".repeat(longest_backtick_run(&t) + 1);
            let pad = if t.starts_with('`') || t.ends_with('`') {
                " "
            } else {
                ""
            };
            run.push_str(&format!("{fence}{pad}{t}{pad}{fence}"));
        }
        Class::Em | Class::Strong => {
            let inner = one_line(&inline_children(node, cx));
            if inner.is_empty() {
                return;
            }
            let w = if class == Class::Em { "*" } else { "**" };
            run.push_str(&format!("{w}{inner}{w}"));
        }
        Class::Link => {
            let inner = one_line(&inline_children(node, cx));
            let target = el
                .attr("href")
                .and_then(|h| cx.ctx.links.get(h))
                .map(|id| format!("{}/{}", cx.ctx.kb, id));
            match target {
                Some(t) => {
                    let label = if inner.is_empty() { t.clone() } else { inner };
                    let label: String = label
                        .chars()
                        .map(|c| match c {
                            '[' => '(',
                            ']' => ')',
                            c => c,
                        })
                        .collect();
                    run.push_str(&format!("[{label}]({t})"));
                }
                None => run.push_str(&inner),
            }
        }
        // Block tags met inside an inline context, and plain inline tags:
        // their text content.
        _ => {
            let inner = inline_children(node, cx);
            run.push_str(&inner);
        }
    }
}

fn table(node: NodeRef<'_>, cx: &mut Cx<'_>) -> Vec<String> {
    let mut out = Vec::new();
    let mut rows: Vec<(bool, Vec<String>)> = Vec::new();
    collect_rows(node, cx, &mut rows, &mut out);
    if rows.is_empty() {
        return out;
    }
    let cols = rows.iter().map(|(_, r)| r.len()).max().unwrap_or(0).max(1);
    let fmt = |cells: &[String]| {
        let mut v: Vec<String> = cells.to_vec();
        v.resize(cols, String::new());
        format!("| {} |", v.join(" | "))
    };
    let mut lines = vec![fmt(&rows[0].1)];
    lines.push(format!("| {} |", vec!["---"; cols].join(" | ")));
    for (_, r) in rows.iter().skip(1) {
        lines.push(fmt(r));
    }
    out.push(lines.join("\n"));
    out
}

fn collect_rows(
    node: NodeRef<'_>,
    cx: &mut Cx<'_>,
    rows: &mut Vec<(bool, Vec<String>)>,
    captions: &mut Vec<String>,
) {
    for c in node.children() {
        let Node::Element(e) = c.value() else {
            continue;
        };
        match e.name() {
            "tr" => {
                let mut cells = Vec::new();
                let mut header = false;
                for cell in c.children() {
                    if let Node::Element(ce) = cell.value() {
                        if ce.name() == "th" {
                            header = true;
                        }
                        if matches!(ce.name(), "th" | "td") {
                            let t = one_line(&inline_children(cell, cx));
                            cells.push(t.replace('|', "\\|"));
                        }
                    }
                }
                rows.push((header, cells));
            }
            "caption" => {
                let t = one_line(&inline_children(c, cx));
                if !t.is_empty() {
                    captions.push(t);
                }
            }
            _ => collect_rows(c, cx, rows, captions),
        }
    }
}

/// The first 16 hex characters of the text's sha256: the document revision
/// a window was cut from.
pub fn rev(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))[..16].to_string()
}

/// A slice of the text, as byte offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub start: usize,
    pub end: usize,
    /// Where the next window starts; `None` at the end of the text.
    pub next_offset: Option<usize>,
}

/// The window of at most `limit` bytes starting at `offset`.
///
/// `None` when `offset` is not a char boundary or lies past the end (an
/// offset equal to the end is also `None` unless the text is empty), or when
/// `limit` is 0. The window ends after the last newline that fits; if the
/// first line alone is longer than `limit` it is cut at the largest char
/// boundary within `limit` (at least one character, so it always advances).
pub fn window(text: &str, offset: usize, limit: usize) -> Option<Window> {
    if limit == 0 || offset > text.len() || !text.is_char_boundary(offset) {
        return None;
    }
    if offset == text.len() {
        return if text.is_empty() {
            Some(Window {
                start: 0,
                end: 0,
                next_offset: None,
            })
        } else {
            None
        };
    }
    let end = if text.len() - offset <= limit {
        text.len()
    } else {
        let hard = offset + limit;
        match text.as_bytes()[offset..hard]
            .iter()
            .rposition(|b| *b == b'\n')
        {
            Some(i) => offset + i + 1,
            None => {
                let mut e = hard;
                while !text.is_char_boundary(e) {
                    e -= 1;
                }
                if e == offset {
                    // `limit` is smaller than the first character.
                    e = offset + text[offset..].chars().next().map_or(1, char::len_utf8);
                }
                e
            }
        }
    };
    Some(Window {
        start: offset,
        end,
        next_offset: (end < text.len()).then_some(end),
    })
}

/// The window starting at heading `heading_id` and bounded by the next
/// heading of the same or a higher level (or the end of the text). The
/// returned `next_offset` is `None` at the end of the SECTION.
pub fn section_window(t: &GuestText, heading_id: &str, limit: usize) -> Option<Window> {
    let h = t.headings.iter().find(|h| h.id == heading_id)?;
    let end = t
        .bounds
        .iter()
        .find(|(off, lvl)| *off > h.offset && *lvl <= h.level)
        .map(|(off, _)| *off)
        .unwrap_or(t.text.len());
    window(&t.text[..end], h.offset, limit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader_html;

    fn ctx_with<'a>(links: &'a HashMap<String, String>) -> TextCtx<'a> {
        TextCtx { kb: "notes", links }
    }

    fn conv(html: &str) -> GuestText {
        let links = HashMap::new();
        to_text(html, &ctx_with(&links))
    }

    #[test]
    fn every_reader_tag_is_classified() {
        for tag in reader_html::TAGS {
            assert!(
                CLASSES.iter().any(|(n, _)| n == tag),
                "<{tag}> is allowed by reader_html::TAGS but has no entry in guest::text::CLASSES"
            );
        }
        for (n, _) in CLASSES {
            assert!(
                reader_html::TAGS.contains(n),
                "<{n}> is classified but not an allowed tag"
            );
        }
    }

    #[test]
    fn headings_paragraphs_and_offsets_golden() {
        let t = conv(
            r#"<h1 id="r-top">Top</h1><p>One  two
three</p><h2 id="r-sub">Sub <em>part</em></h2><p>Body</p><h3>No id</h3>"#,
        );
        assert_eq!(
            t.text,
            "# Top\n\nOne two three\n\n## Sub *part*\n\nBody\n\n### No id\n"
        );
        assert_eq!(t.headings.len(), 2, "a heading without an id is not listed");
        assert_eq!(t.headings[0].id, "r-top");
        assert_eq!(t.headings[0].offset, 0);
        assert_eq!(
            &t.text[t.headings[1].offset..].lines().next().unwrap(),
            &"## Sub *part*"
        );
        assert_eq!(t.headings[1].level, 2);
        assert_eq!(t.headings[1].text, "Sub *part*");
    }

    #[test]
    fn lists_quotes_and_rules_golden() {
        let t = conv(
            "<ul><li>a</li><li>b<ul><li>c</li></ul></li></ul><ol><li>x</li><li>y</li></ol>\
             <blockquote><p>q1</p><p>q2</p></blockquote><hr>",
        );
        assert_eq!(
            t.text,
            "- a\n- b\n  - c\n\n1. x\n2. y\n\n> q1\n>\n> q2\n\n---\n"
        );
    }

    #[test]
    fn pre_is_fenced_verbatim_with_a_longer_fence_than_any_backtick_run() {
        let t = conv("<pre><code>let a = 1;\n  let b = `x`;\n</code></pre>");
        assert_eq!(t.text, "```\nlet a = 1;\n  let b = `x`;\n```\n");
        let t = conv("<pre>```\nfence\n```</pre>");
        assert_eq!(t.text, "````\n```\nfence\n```\n````\n");
        let t = conv("<p>use <code>a`b</code> and <code>ok</code></p>");
        assert_eq!(t.text, "use ``a`b`` and `ok`\n");
    }

    #[test]
    fn inline_marks_and_line_breaks() {
        let t = conv("<p><strong>bold</strong> <b>b2</b> <i>it</i> <del>gone</del><br>next</p>");
        assert_eq!(t.text, "**bold** **b2** *it* gone\nnext\n");
    }

    #[test]
    fn images_become_alt_text_only_and_never_leak_src_or_data_uris() {
        let t = conv(
            r#"<p>see <img src="data:image/png;base64,AAAA" alt="a chart"> and <img src="x.png"></p>"#,
        );
        assert_eq!(t.text, "see [image: a chart] and [image]\n");
        for needle in ["data:", "base64", "AAAA", "x.png"] {
            assert!(!t.text.contains(needle), "{needle}: {}", t.text);
        }
    }

    #[test]
    fn links_resolve_only_through_the_map_and_foreign_hrefs_never_appear() {
        let mut links = HashMap::new();
        links.insert("../d/abc123".to_string(), "abc123".to_string());
        let ctx = TextCtx {
            kb: "notes",
            links: &links,
        };
        let t = to_text(
            r#"<p><a href="../d/abc123">the doc</a> <a href="https://evil.example/x">outside</a> <a href="javascript:alert(1)">js</a> <a href="../d/zzz">gone</a></p>"#,
            &ctx,
        );
        assert_eq!(t.text, "[the doc](notes/abc123) outside js gone\n");
        for needle in ["javascript", "evil.example", "https:", "zzz"] {
            assert!(!t.text.contains(needle), "{needle}: {}", t.text);
        }
    }

    #[test]
    fn tables_become_pipe_tables_with_flattened_cells() {
        let t = conv(
            "<table><caption>Cap</caption><thead><tr><th>A</th><th>B | c</th></tr></thead>\
             <tbody><tr><td>1</td><td>two\nlines</td></tr><tr><td>3</td></tr></tbody></table>",
        );
        assert_eq!(
            t.text,
            "Cap\n\n| A | B \\| c |\n| --- | --- |\n| 1 | two lines |\n| 3 |  |\n"
        );
    }

    #[test]
    fn output_never_holds_three_newlines_and_ends_with_exactly_one() {
        let t =
            conv("<p>a</p><div></div><div><div><p>b</p></div></div><pre>x\n\n\n\ny</pre><p></p>");
        assert!(!t.text.contains("\n\n\n"), "{:?}", t.text);
        assert!(
            t.text.ends_with("```\n") && !t.text.ends_with("\n\n"),
            "{:?}",
            t.text
        );
        assert_eq!(conv("").text, "");
    }

    #[test]
    fn a_document_cannot_forge_a_heading_marker() {
        let t = conv("<p>x \u{E000}0\u{E001} y</p><h2 id=\"r-a\">A</h2>");
        assert_eq!(t.text, "x 0 y\n\n## A\n");
        assert_eq!(t.headings.len(), 1);
        assert_eq!(t.headings[0].offset, 7);
    }

    #[test]
    fn rev_is_sixteen_hex_chars_and_changes_with_the_text() {
        let a = rev("one\n");
        assert_eq!(a.len(), 16);
        assert!(a.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(a, rev("two\n"));
        assert_eq!(a, rev("one\n"));
    }

    #[test]
    fn window_cuts_on_line_boundaries_and_chains_to_the_end() {
        let text = "aaaa\nbbbb\ncccc\n";
        let w = window(text, 0, 10).unwrap();
        assert_eq!((w.start, w.end, w.next_offset), (0, 10, Some(10)));
        assert_eq!(&text[w.start..w.end], "aaaa\nbbbb\n");
        let w2 = window(text, w.next_offset.unwrap(), 10).unwrap();
        assert_eq!(&text[w2.start..w2.end], "cccc\n");
        assert_eq!(w2.next_offset, None);
        let w = window(text, 0, 7).unwrap();
        assert_eq!(&text[w.start..w.end], "aaaa\n");
        assert_eq!(window(text, 0, 1000).unwrap().next_offset, None);
    }

    #[test]
    fn window_never_splits_a_utf8_sequence_and_refuses_bad_offsets() {
        let text = "ééééé\n";
        let w = window(text, 0, 5).unwrap();
        assert_eq!(&text[w.start..w.end], "éé");
        let w = window(text, 0, 1).unwrap();
        assert_eq!(&text[w.start..w.end], "é", "always advances");
        assert!(window(text, 1, 5).is_none(), "inside a character");
        assert!(window(text, text.len() + 1, 5).is_none());
        assert!(window(text, text.len(), 5).is_none());
        assert!(window(text, 0, 0).is_none());
        assert_eq!(
            window("", 0, 5),
            Some(Window {
                start: 0,
                end: 0,
                next_offset: None
            })
        );
        // walk a long multi-byte text to the end: no gap, no overlap
        let long = "日本語のテキスト\n".repeat(50);
        let mut off = 0;
        let mut got = String::new();
        while let Some(w) = window(&long, off, 37) {
            got.push_str(&long[w.start..w.end]);
            match w.next_offset {
                Some(n) => off = n,
                None => break,
            }
        }
        assert_eq!(got, long);
    }

    #[test]
    fn section_window_runs_to_the_next_heading_of_the_same_or_higher_level() {
        let t = conv(
            r#"<h1 id="r-a">A</h1><p>a body</p><h2 id="r-a1">A1</h2><p>a1 body</p><h2>Plain</h2><p>plain body</p><h1 id="r-b">B</h1><p>b body</p>"#,
        );
        let w = section_window(&t, "r-a", 1000).unwrap();
        assert_eq!(
            &t.text[w.start..w.end],
            "# A\n\na body\n\n## A1\n\na1 body\n\n## Plain\n\nplain body\n\n"
        );
        assert_eq!(w.next_offset, None);
        // the id-less h2 still bounds the section of r-a1
        let w = section_window(&t, "r-a1", 1000).unwrap();
        assert_eq!(&t.text[w.start..w.end], "## A1\n\na1 body\n\n");
        let w = section_window(&t, "r-b", 1000).unwrap();
        assert_eq!(&t.text[w.start..w.end], "# B\n\nb body\n");
        assert!(section_window(&t, "r-nope", 10).is_none());
        // limited: next_offset stays inside the section
        let w = section_window(&t, "r-a", 13).unwrap();
        assert_eq!(&t.text[w.start..w.end], "# A\n\na body\n\n");
        assert_eq!(w.next_offset, Some(w.end));
    }
}
