//! Sanitised reader HTML to plain text for the guest read call.
//!
//! INPUT CONTRACT: the argument of [`to_text`] is ALWAYS the output of
//! [`crate::reader_html::render_body`], a fragment restricted to
//! [`crate::reader_html::TAGS`] with the kb-prompt stripped and the outbound
//! rules applied. Never call it on raw artifact HTML: it does no sanitising
//! of its own and relies on the allowlist having run.
//!
//! The text is the product: windows, outline offsets and `rev` are all cut
//! from the final string, so the three always agree. No ATTRIBUTE value
//! other than an image's `alt`, a heading `id` and a resolvable same-kb link
//! target ever reaches the output: no `src`, no `data:` URI, no foreign
//! `href`.
//!
//! WHAT THIS MODULE DOES NOT DO. Text nodes pass through. The real input is
//! `reader_html::render_body` output, which PRINTS an external URL as text
//! (` (url)`) after its anchor; suppressing that is the caller's job (the read
//! unit asks `render_body` not to print them), not something this function can
//! undo. And body text is untrusted DOCUMENT CONTENT: it can imitate Markdown
//! structure (a `#` line, a fence, a `[x](y)`), so a reader must not take
//! structure from it. Only the response headers and the JSON outline are
//! statements by the daemon.
//!
//! Every text sink (text nodes, `pre` and inline code, `alt`, link labels,
//! table cells, heading text) drops control characters other than newline and
//! tab and every character of [`super::FORMAT_RANGES`] (zero-width, bidi,
//! tags, variation selectors): the document-to-agent direction must not carry
//! an invisible payload. The conversion is depth-bounded
//! ([`MAX_DEPTH`]) because the tree it walks is attacker-shaped.
//!
//! One deliberate normalisation: the output never holds three consecutive
//! newlines, so a code block with two blank lines in a row is stored with one.

use std::collections::HashMap;

use scraper::{Html, Node};
use sha2::{Digest as _, Sha256};

use super::is_format_char;

/// Structural recursion stops here; deeper content becomes flat text.
const MAX_DEPTH: usize = 128;
/// A table row never has more columns than this; further cells are joined
/// into the last one.
const MAX_TABLE_COLS: usize = 64;

type NodeRef<'a> = ego_tree::NodeRef<'a, Node>;

/// One heading of the document that has an id (authored, or minted for a
/// bare heading).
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
    text: String,
    /// Headings with a usable `id` (authored, or minted for a bare heading),
    /// in document order.
    pub headings: Vec<Heading>,
    /// `(offset, level)` of EVERY heading, with or without an id: section
    /// windows end at the next heading of the same or a higher level.
    bounds: Vec<(usize, u8)>,
}

impl GuestText {
    /// The converted document.
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// A line redactor: applied to every assembled line (and heading text)
/// BEFORE offsets are computed. A newline in its output becomes a space.
pub type Redactor<'a> = &'a (dyn Fn(&str) -> String + Sync);

/// What a link may resolve to.
pub struct TextCtx<'a> {
    /// The kb the document lives in.
    pub kb: &'a str,
    /// `href` exactly as it appears in the sanitised HTML to the id of the
    /// document it names inside the SAME kb.
    pub links: &'a HashMap<String, String>,
    /// The final-text redaction pass, when the caller has outbound rules.
    pub redact: Option<Redactor<'a>>,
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

// RECURSION MAP. Every edge that can re-enter the walker, and the counted
// function it passes through (each increments `Cx::depth` and, at
// `MAX_DEPTH`, answers with flat text instead of descending):
//   blocks_at  -> block (counted wrapper)      -> block_at
//   blocks_at  -> blocks (counted)             -> blocks_at
//   blocks_at  -> inline (via inline_children) -> inline_children (counted)
//   block_at   -> blocks_at | inline_children_at (direct; safe, `block`
//                 already counted the element it was reached through)
//   block_at   -> blocks_of_single -> block (counted wrapper) | inline
//   block_at   -> list_item -> blocks (counted)
//   block_at   -> table -> collect_rows -> inline_children (counted)
//   inline     -> inline_children (counted)
// `pre_text`, `flat_text` and `collect_rows` walk iteratively. `block_at`
// itself DOES call `blocks_at` (and other `*_at` helpers) directly, and that
// is safe: it is only reached through `block`, which has already counted the
// element. A NEW edge from anywhere else must go through `block`, `blocks`
// or `inline_children`, never a bare `*_at`.
// The witness is `every_reader_tag_nested_ten_thousand_deep_...`.

/// The output budget or the work budget was exceeded: the document would
/// convert to far more text than it carries, or cost far more to convert than
/// its size justifies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextTooLarge;

impl std::fmt::Display for TextTooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("document converts to too much text")
    }
}

impl std::error::Error for TextTooLarge {}

/// What a heading's `id` attribute was.
enum HeadId {
    /// A usable authored id: kept verbatim.
    Authored(String),
    /// No `id` at all: one is minted from the (redacted) heading text.
    Bare,
    /// An `id` that carries an invisible or control character: not a usable
    /// anchor, so the heading stays in the text and off the outline.
    Unusable,
}

struct Cx<'a> {
    ctx: &'a TextCtx<'a>,
    /// `(id, level)` per heading, indexed by the marker.
    heads: Vec<(HeadId, u8)>,
    /// Current structural recursion depth (see [`MAX_DEPTH`]).
    depth: usize,
    /// OUTPUT budget: bytes that may reach the final text.
    out_budget: usize,
    /// Bytes charged to the output so far: a text run once, plus what each
    /// structure adds. Never content that is merely copied again.
    out_spent: usize,
    /// WORK budget: every byte copied or allocated while building.
    work_budget: usize,
    /// Bytes copied or allocated so far (output bytes included).
    work_spent: usize,
    /// Either budget was exceeded: every loop exits, nothing descends.
    over: bool,
}

impl Cx<'_> {
    /// Charge `n` bytes that will appear in the output (and were built).
    fn out(&mut self, n: usize) {
        self.out_spent = self.out_spent.saturating_add(n);
        self.work_spent = self.work_spent.saturating_add(n);
        self.check();
    }

    /// Charge `n` bytes copied or allocated that add nothing new to the output.
    fn work(&mut self, n: usize) {
        self.work_spent = self.work_spent.saturating_add(n);
        self.check();
    }

    fn check(&mut self) {
        if self.out_spent > self.out_budget || self.work_spent > self.work_budget {
            self.over = true;
        }
    }

    /// A text node's bytes enter the output once, here.
    fn text_into(&mut self, buf: &mut String, t: &str) {
        self.out(t.len());
        push_text(buf, t);
    }
}

/// May this character reach the output? Controls, the invisible table and
/// the private-use marker pair are dropped.
fn keep_char(c: char) -> bool {
    !(c.is_control() || is_format_char(c) || c == MARK_OPEN || c == MARK_CLOSE)
}

/// Convert a sanitised fragment to text. TWO budgets bound the work:
/// the OUTPUT budget `max(65_536, 4 * sanitised_html.len())` is charged only
/// with bytes that reach the final text (a text run once, plus the prefixes,
/// markers, fences and padding each structure adds); the WORK budget
/// `max(4 MiB, 64 * sanitised_html.len())` is charged with every byte copied
/// or allocated while building. A document that exceeds either (a deeply
/// nested quote around a long block, a wide table of empty rows) is
/// `Err(TextTooLarge)`. Ordinary nesting, where the same text is copied once
/// per level, spends the work budget but not the output budget.
pub fn to_text(sanitised_html: &str, ctx: &TextCtx<'_>) -> Result<GuestText, TextTooLarge> {
    let html = Html::parse_fragment(sanitised_html);
    let mut cx = Cx {
        ctx,
        heads: Vec::new(),
        depth: 0,
        out_budget: 65_536usize.max(sanitised_html.len().saturating_mul(4)),
        out_spent: 0,
        work_budget: (4 * 1024 * 1024usize).max(sanitised_html.len().saturating_mul(64)),
        work_spent: 0,
        over: false,
    };
    let blocks = blocks(html.tree.root(), &mut cx);
    if cx.over {
        return Err(TextTooLarge);
    }
    let raw = blocks.join("\n\n");
    let collapsed = collapse_newlines(&raw);
    let redact = |line: &str| -> String {
        match ctx.redact {
            Some(f) => f(line).replace(['\n', '\r', '\u{2028}', '\u{2029}'], " "),
            None => line.to_string(),
        }
    };
    // Redact line by line, THEN resolve heading markers into offsets over the
    // final string: a redactor that lengthens or shortens a line cannot
    // leave an offset pointing into the middle of another one.
    let mut text = String::with_capacity(collapsed.len());
    let mut headings = Vec::new();
    let mut bounds = Vec::new();
    // Every id of the document, authored or minted: a minted id never
    // collides with one (authored ids are unchanged).
    let mut taken: std::collections::BTreeSet<String> = cx
        .heads
        .iter()
        .filter_map(|(id, _)| match id {
            HeadId::Authored(s) => Some(s.clone()),
            _ => None,
        })
        .collect();
    let mut next_suffix: HashMap<String, usize> = HashMap::new();
    for (n, line) in collapsed.split('\n').enumerate() {
        if n > 0 {
            text.push('\n');
        }
        let offset = text.len();
        let mut plain = String::with_capacity(line.len());
        let mut marks = Vec::new();
        let mut chars = line.chars();
        while let Some(c) = chars.next() {
            if c == MARK_OPEN {
                let mut digits = String::new();
                for d in chars.by_ref() {
                    if d == MARK_CLOSE {
                        break;
                    }
                    digits.push(d);
                }
                if let Some(i) = digits.parse::<usize>().ok().filter(|i| *i < cx.heads.len()) {
                    marks.push(i);
                }
            } else {
                plain.push(c);
            }
        }
        // ONE redaction: the heading text is read back out of the redacted
        // line, so the outline and the body can never disagree.
        let red = redact(&plain);
        for i in marks {
            let (id, level) = &cx.heads[i];
            bounds.push((offset, *level));
            let text = heading_text_of(&red, *level);
            let id = match id {
                HeadId::Authored(id) => Some(id.clone()),
                // Minted from the ALREADY REDACTED text, so an id can never
                // spell what a rule hid.
                HeadId::Bare => Some(mint_id(&text, headings.len(), &mut taken, &mut next_suffix)),
                HeadId::Unusable => None,
            };
            if let Some(id) = id {
                headings.push(Heading {
                    id,
                    level: *level,
                    text,
                    offset,
                });
            }
        }
        text.push_str(&red);
    }
    let trimmed = text.trim_matches(['\n', ' ']);
    let mut out = trimmed.to_string();
    if !out.is_empty() {
        out.push('\n');
    }
    // Trimming removed leading bytes: shift every offset by what was cut.
    let lead = text.len() - text.trim_start_matches(['\n', ' ']).len();
    for h in &mut headings {
        h.offset -= lead.min(h.offset);
    }
    for b in &mut bounds {
        b.0 -= lead.min(b.0);
    }
    Ok(GuestText {
        text: out,
        headings,
        bounds,
    })
}

/// The runtime's heading id for `text` (`crate::headings::heading_id`),
/// de-duplicated against every id taken so far with `-2`, `-3`, ...
///
/// `next` remembers, per base id, the next suffix to try, so a document of
/// N bare headings with the same text costs O(N) probes in all, not O(N^2).
fn mint_id(
    text: &str,
    ordinal: usize,
    taken: &mut std::collections::BTreeSet<String>,
    next: &mut HashMap<String, usize>,
) -> String {
    let base = crate::headings::heading_id(text, ordinal);
    let mut id = base.clone();
    if taken.contains(&id) {
        let mut n = next.get(&base).copied().unwrap_or(2);
        loop {
            id = format!("{base}-{n}");
            n += 1;
            if !taken.contains(&id) {
                break;
            }
        }
        next.insert(base, n);
    }
    taken.insert(id.clone());
    id
}

/// The heading text of a redacted line: what follows the first
/// `#`-run-and-space of the heading's level (a heading inside a list or a
/// quote has a prefix before it). A redactor that ate the marker leaves the
/// whole trimmed line.
fn heading_text_of(line: &str, level: u8) -> String {
    let marker = format!("{} ", "#".repeat(level as usize));
    match line.find(&marker) {
        Some(i) => line[i + marker.len()..].trim().to_string(),
        None => line.trim().to_string(),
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
        if c.is_whitespace() {
            if !buf.is_empty() && !buf.ends_with(' ') && !buf.ends_with('\n') {
                buf.push(' ');
            }
        } else if keep_char(c) {
            buf.push(c);
        }
    }
}

/// All text under `node` as one inline run, by an ITERATIVE walk (no
/// recursion): what a subtree deeper than [`MAX_DEPTH`] collapses to.
fn flat_text(node: NodeRef<'_>) -> String {
    let mut s = String::new();
    for d in node.descendants() {
        if let Node::Text(t) = d.value() {
            push_text(&mut s, t);
            if !s.is_empty() && !s.ends_with(' ') {
                s.push(' ');
            }
        }
    }
    s
}

/// Normalise one inline run: each line trimmed, empty lines dropped.
fn flush_inline(run: &mut String, out: &mut Vec<String>, cx: &mut Cx<'_>) {
    cx.work(run.len());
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

/// The blocks of `node`'s children, counting `node` itself as one nesting
/// level (used for a node no `block` call has counted: the fragment roots and
/// a list's `li`). Depth-bounded: past [`MAX_DEPTH`] the subtree is its flat
/// text as one block.
fn blocks(node: NodeRef<'_>, cx: &mut Cx<'_>) -> Vec<String> {
    if cx.over {
        return Vec::new();
    }
    if cx.depth >= MAX_DEPTH {
        let mut run = flat_text(node);
        cx.out(run.len());
        let mut out = Vec::new();
        flush_inline(&mut run, &mut out, cx);
        return out;
    }
    cx.depth += 1;
    let out = blocks_at(node, cx);
    cx.depth -= 1;
    out
}

/// Append `got` to `out`. An empty `out` ADOPTS the vector (no copy at all,
/// so a chain of single-child containers costs nothing per level); otherwise
/// every moved `String` header (24 bytes) is charged to the WORK budget, so
/// containers nested around many blocks cannot copy them for free at each level.
fn absorb(out: &mut Vec<String>, mut got: Vec<String>, cx: &mut Cx<'_>) {
    if out.is_empty() {
        *out = got;
    } else {
        cx.work(24usize.saturating_mul(got.len()));
        out.append(&mut got);
    }
}

fn blocks_at(node: NodeRef<'_>, cx: &mut Cx<'_>) -> Vec<String> {
    let mut out = Vec::new();
    let mut run = String::new();
    for child in node.children() {
        if cx.over {
            break;
        }
        match child.value() {
            Node::Text(t) => cx.text_into(&mut run, t),
            Node::Element(e) => {
                let class = class_of(e.name());
                if is_block(class) {
                    flush_inline(&mut run, &mut out, cx);
                    let got = block(child, class, cx);
                    absorb(&mut out, got, cx);
                } else {
                    inline(child, class, cx, &mut run);
                }
            }
            // Fragment / document roots: look through them.
            Node::Document | Node::Fragment => {
                flush_inline(&mut run, &mut out, cx);
                let got = blocks(child, cx);
                absorb(&mut out, got, cx);
            }
            _ => {}
        }
    }
    flush_inline(&mut run, &mut out, cx);
    out
}

/// The counted entry to `block_at`: every path that converts a block element
/// goes through here, so no cycle of block elements can avoid the depth cap.
fn block(node: NodeRef<'_>, class: Class, cx: &mut Cx<'_>) -> Vec<String> {
    if cx.over {
        return Vec::new();
    }
    if cx.depth >= MAX_DEPTH {
        let mut run = flat_text(node);
        cx.out(run.len());
        let mut out = Vec::new();
        flush_inline(&mut run, &mut out, cx);
        return out;
    }
    cx.depth += 1;
    let out = block_at(node, class, cx);
    cx.depth -= 1;
    out
}

fn block_at(node: NodeRef<'_>, class: Class, cx: &mut Cx<'_>) -> Vec<String> {
    let Node::Element(el) = node.value() else {
        return Vec::new();
    };
    match class {
        Class::Heading(level) => {
            let text = one_line(&inline_children_at(node, cx));
            if text.is_empty() || cx.over {
                return Vec::new();
            }
            // the marker `#`s and the space are added; the text is copied twice
            cx.out(level as usize + 1);
            cx.work(text.len());
            // an id that carries an invisible or control character is not a
            // usable anchor: the heading stays in the text, off the outline;
            // a heading with no id at all is minted one in `to_text`
            let id = match el.attr("id") {
                None | Some("") => HeadId::Bare,
                Some(s) if s.chars().all(keep_char) => HeadId::Authored(s.to_string()),
                Some(_) => HeadId::Unusable,
            };
            let idx = cx.heads.len();
            cx.heads.push((id, level));
            vec![format!(
                "{MARK_OPEN}{idx}{MARK_CLOSE}{} {text}",
                "#".repeat(level as usize)
            )]
        }
        Class::List { ordered } => {
            let mut items = Vec::new();
            let mut n = 0usize;
            for li in node.children() {
                if cx.over {
                    break;
                }
                if matches!(li.value(), Node::Element(e) if class_of(e.name()) == Class::Item) {
                    n += 1;
                    let marker = if ordered {
                        format!("{n}. ")
                    } else {
                        "- ".to_string()
                    };
                    if let Some(item) = list_item(li, &marker, false, cx) {
                        items.push(item);
                    }
                } else {
                    // Text or a stray block directly inside the list.
                    let got = blocks_of_single(li, cx);
                    absorb(&mut items, got, cx);
                }
            }
            if items.is_empty() {
                Vec::new()
            } else {
                let joined = items.join("\n");
                cx.work(joined.len());
                vec![joined]
            }
        }
        Class::Item => list_item(node, "- ", true, cx).into_iter().collect(),
        Class::Quote => {
            let inner = blocks_at(node, cx).join("\n\n");
            if inner.is_empty() || cx.over {
                return Vec::new();
            }
            // every level adds a two-byte prefix per line and copies the lot;
            // charge BEFORE allocating, then build into one String
            let lines = inner.matches('\n').count() + 1;
            cx.out(2 * lines);
            cx.work(inner.len() + inner.len());
            if cx.over {
                return Vec::new();
            }
            let mut quoted = String::with_capacity(inner.len() + 2 * lines);
            for (i, l) in inner.split('\n').enumerate() {
                if i > 0 {
                    quoted.push('\n');
                }
                if l.is_empty() {
                    quoted.push('>');
                } else {
                    quoted.push_str("> ");
                    quoted.push_str(l);
                }
            }
            vec![quoted]
        }
        Class::Pre => {
            let mut raw = String::new();
            pre_text(node, &mut raw);
            cx.out(raw.len());
            let body = raw.strip_suffix('\n').unwrap_or(&raw);
            let fence_len = longest_backtick_run(body).max(2) + 1;
            // two fences and two newlines are added; the body is copied
            cx.out(2 * fence_len + 2);
            cx.work(2 * body.len());
            if cx.over {
                return Vec::new();
            }
            let fence = "`".repeat(fence_len);
            vec![format!("{fence}\n{body}\n{fence}")]
        }
        Class::Table => table(node, cx),
        Class::Caption => {
            let t = one_line(&inline_children_at(node, cx));
            if t.is_empty() {
                Vec::new()
            } else {
                vec![t]
            }
        }
        Class::Hr => {
            cx.out(3);
            vec!["---".to_string()]
        }
        Class::Block => blocks_at(node, cx),
        // Not block classes: unreachable from `blocks`, handled for totality.
        _ => {
            let mut run = String::new();
            inline(node, class, cx, &mut run);
            let mut out = Vec::new();
            flush_inline(&mut run, &mut out, cx);
            out
        }
    }
}

/// `blocks` over a single child node (a stray text or element in a list).
fn blocks_of_single(node: NodeRef<'_>, cx: &mut Cx<'_>) -> Vec<String> {
    match node.value() {
        Node::Text(t) => {
            let mut run = String::new();
            cx.text_into(&mut run, t);
            let mut out = Vec::new();
            flush_inline(&mut run, &mut out, cx);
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
                flush_inline(&mut run, &mut out, cx);
                out
            }
        }
        _ => Vec::new(),
    }
}

/// One list item. `counted` is true when a `block` call already counted `li`
/// as a nesting level (a stray `li` outside a list); a `li` met by the list
/// loop is counted here, through `blocks`.
fn list_item(li: NodeRef<'_>, marker: &str, counted: bool, cx: &mut Cx<'_>) -> Option<String> {
    let parts = if counted {
        blocks_at(li, cx)
    } else {
        blocks(li, cx)
    };
    if parts.is_empty() || cx.over {
        return None;
    }
    let total: usize = parts.iter().map(String::len).sum();
    // the item adds its marker and a two-space indent per continuation line;
    // the body is assembled and then copied again with the indent
    let lines = parts
        .iter()
        .map(|p| p.matches('\n').count() + 1)
        .sum::<usize>()
        + parts.len();
    cx.out(marker.len() + 2 * lines);
    cx.work(2 * total);
    if cx.over {
        return None;
    }
    let mut body = String::with_capacity(total + 2 * parts.len());
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            let nested = p.starts_with("- ")
                || p.split_once(". ")
                    .is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            body.push_str(if nested { "\n" } else { "\n\n" });
        }
        body.push_str(p);
    }
    let mut out = String::with_capacity(body.len() + marker.len() + 2 * lines);
    let mut lines = body.lines();
    let first = lines.next().unwrap_or("");
    out.push_str(marker);
    out.push_str(first);
    for l in lines {
        out.push('\n');
        if !l.is_empty() {
            out.push_str("  ");
            out.push_str(l);
        }
    }
    Some(out)
}

/// The verbatim text under `node` (`br` is a newline), by an iterative
/// walk. Control characters other than newline and tab and the invisible
/// table are dropped.
fn pre_text(node: NodeRef<'_>, out: &mut String) {
    for d in node.descendants().skip(1) {
        match d.value() {
            Node::Text(t) => {
                for c in t.chars() {
                    if c == '\n' || c == '\t' || keep_char(c) {
                        out.push(c);
                    } else if c == '\u{2028}' || c == '\u{2029}' {
                        // a line break by another name: a space, not a payload
                        out.push(' ');
                    }
                }
            }
            Node::Element(e) if e.name() == "br" => out.push('\n'),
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
    if cx.over {
        return String::new();
    }
    if cx.depth >= MAX_DEPTH {
        let t = flat_text(node);
        cx.out(t.len());
        return t;
    }
    cx.depth += 1;
    let out = inline_children_at(node, cx);
    cx.depth -= 1;
    out
}

// NOTE: `inline_children_at` is called directly only from `block_at` for the
// block element `block` has already counted (heading, caption).

fn inline_children_at(node: NodeRef<'_>, cx: &mut Cx<'_>) -> String {
    let mut run = String::new();
    for child in node.children() {
        if cx.over {
            break;
        }
        match child.value() {
            Node::Text(t) => cx.text_into(&mut run, t),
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
    cx.work(run.len());
    run
}

fn inline(node: NodeRef<'_>, class: Class, cx: &mut Cx<'_>, run: &mut String) {
    let Node::Element(el) = node.value() else {
        return;
    };
    match class {
        Class::Br => {
            if !run.is_empty() && !run.ends_with('\n') {
                cx.out(1);
                run.push('\n');
            }
        }
        Class::Image => {
            let alt = one_line(el.attr("alt").unwrap_or(""));
            let alt: String = alt
                .chars()
                .filter(|c| *c != '[' && *c != ']' && keep_char(*c))
                .collect();
            cx.out(alt.len() + 10);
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
            let t = one_line(&t);
            if t.is_empty() {
                return;
            }
            let fence_len = longest_backtick_run(&t) + 1;
            cx.out(t.len() + 2 * fence_len + 2);
            if cx.over {
                return;
            }
            let fence = "`".repeat(fence_len);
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
            cx.out(2 * w.len());
            cx.work(inner.len());
            run.push_str(&format!("{w}{inner}{w}"));
        }
        Class::Link => {
            let inner = one_line(&inline_children(node, cx));
            let target = el
                .attr("href")
                .and_then(|h| {
                    // exact href first, then the part before a `#fragment`
                    cx.ctx
                        .links
                        .get(h)
                        .or_else(|| h.split_once('#').and_then(|(p, _)| cx.ctx.links.get(p)))
                })
                .map(|id| format!("{}/{}", cx.ctx.kb, id));
            match target {
                Some(t) => {
                    // brackets, parentheses and the target are added
                    cx.out(4 + t.len() + if inner.is_empty() { t.len() } else { 0 });
                    cx.work(inner.len());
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
                None => {
                    cx.work(inner.len());
                    run.push_str(&inner);
                }
            }
        }
        // Block tags met inside an inline context, and plain inline tags:
        // their text content.
        _ => {
            let inner = inline_children(node, cx);
            cx.work(inner.len());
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
    if cx.over {
        return Vec::new();
    }
    let cols = rows.iter().map(|(_, r)| r.len()).max().unwrap_or(0).max(1);
    let fmt = |cells: &[String]| {
        let mut v: Vec<String> = cells.to_vec();
        v.resize(cols, String::new());
        format!("| {} |", v.join(" | "))
    };
    // Only a first row of `th` cells is a header; a table without one gets an
    // empty header line (a pipe table needs one) and every row stays a row.
    let (head, body): (Vec<String>, &[(bool, Vec<String>)]) = if rows[0].0 {
        (rows[0].1.clone(), &rows[1..])
    } else {
        (Vec::new(), &rows[..])
    };
    // every row is padded to `cols` cells: charge the padded width BEFORE
    // building the row so a table of many empty rows stops at the budget
    let row_cost = cols * 3 + 4;
    let mut lines = Vec::new();
    cx.out(row_cost);
    if cx.over {
        return Vec::new();
    }
    lines.push(fmt(&head));
    cx.out(row_cost);
    if cx.over {
        return Vec::new();
    }
    lines.push(format!("| {} |", vec!["---"; cols].join(" | ")));
    for (_, r) in body {
        // the padding and separators are new output; the cell text was
        // charged where it was produced and is copied here
        cx.out(row_cost);
        cx.work(r.iter().map(String::len).sum::<usize>());
        if cx.over {
            return Vec::new();
        }
        lines.push(fmt(r));
    }
    out.push(lines.join("\n"));
    out
}

/// Rows and captions of a table, in document order, by an explicit stack (no
/// recursion). A `tr` is read whole and not descended into; a row keeps at
/// most [`MAX_TABLE_COLS`] cells, the rest joined into the last with a space.
fn collect_rows(
    node: NodeRef<'_>,
    cx: &mut Cx<'_>,
    rows: &mut Vec<(bool, Vec<String>)>,
    captions: &mut Vec<String>,
) {
    let mut stack: Vec<NodeRef<'_>> = node.children().collect();
    stack.reverse();
    while let Some(c) = stack.pop() {
        if cx.over {
            return;
        }
        let Node::Element(e) = c.value() else {
            continue;
        };
        match e.name() {
            "tr" => {
                let mut cells: Vec<String> = Vec::new();
                let mut header = false;
                for cell in c.children() {
                    if let Node::Element(ce) = cell.value() {
                        if ce.name() == "th" {
                            header = true;
                        }
                        if matches!(ce.name(), "th" | "td") {
                            let raw = one_line(&inline_children(cell, cx));
                            // each escaped pipe adds one byte
                            cx.out(raw.matches('|').count());
                            let t = raw.replace('|', "\\|");
                            cx.work(t.len() + 1);
                            if cells.len() >= MAX_TABLE_COLS {
                                if let Some(last) = cells.last_mut() {
                                    last.push(' ');
                                    last.push_str(&t);
                                }
                            } else {
                                cells.push(t);
                            }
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
            _ => {
                let at = stack.len();
                stack.extend(c.children());
                stack[at..].reverse();
            }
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
    window(t.text.get(..end)?, h.offset, limit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader_html;

    fn ctx_with<'a>(links: &'a HashMap<String, String>) -> TextCtx<'a> {
        TextCtx {
            kb: "notes",
            links,
            redact: None,
        }
    }

    fn conv(html: &str) -> GuestText {
        let links = HashMap::new();
        to_text(html, &ctx_with(&links)).unwrap()
    }

    fn tt(html: &str, ctx: &TextCtx<'_>) -> GuestText {
        to_text(html, ctx).unwrap()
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
        assert_eq!(t.headings.len(), 3, "a bare heading is minted an id");
        assert_eq!(t.headings[2].id, "kb-h-no-id");
        assert_eq!(t.headings[2].text, "No id");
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
    fn an_anchor_href_is_dropped_unless_the_map_resolves_it_and_its_text_stays() {
        let mut links = HashMap::new();
        links.insert("../d/abc123".to_string(), "abc123".to_string());
        let ctx = TextCtx {
            kb: "notes",
            links: &links,
            redact: None,
        };
        let t = tt(
            r#"<p><a href="../d/abc123">the doc</a> <a href="https://evil.example/x">outside</a> <a href="javascript:alert(1)">js</a> <a href="../d/zzz">gone</a></p>"#,
            &ctx,
        );
        assert_eq!(t.text, "[the doc](notes/abc123) outside js gone\n");
        for needle in ["javascript", "evil.example", "https:", "zzz"] {
            assert!(!t.text.contains(needle), "{needle}: {}", t.text);
        }
    }

    #[test]
    fn a_url_printed_as_text_passes_through_because_suppressing_it_is_the_callers_job() {
        // reader_html::render_body prints an external anchor's URL as a text
        // node; this module cannot tell it from prose and does not claim to.
        let t =
            conv("<p><a href=\"https://evil.example/x\">outside</a> (https://evil.example/x)</p>");
        assert_eq!(t.text, "outside (https://evil.example/x)\n");
    }

    #[test]
    fn a_same_kb_link_with_a_fragment_resolves_on_the_part_before_the_hash() {
        let mut links = HashMap::new();
        links.insert("../d/abc123".to_string(), "abc123".to_string());
        let ctx = TextCtx {
            kb: "notes",
            links: &links,
            redact: None,
        };
        let t = tt(
            r##"<p><a href="../d/abc123#r-sec">sec</a> <a href="../d/other#x">no</a></p>"##,
            &ctx,
        );
        assert_eq!(t.text, "[sec](notes/abc123) no\n");
        assert!(!t.text.contains("r-sec"));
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
    fn two_bare_headings_with_the_same_text_get_distinct_ids_and_their_own_sections() {
        let t = conv("<h2>Notes</h2><p>first body</p><h2>Notes</h2><p>second body</p><h2 id=\"kb-h-notes-2\">Own</h2><p>own body</p>");
        let ids: Vec<&str> = t.headings.iter().map(|h| h.id.as_str()).collect();
        // the authored id is kept and the minted ones step around it
        assert_eq!(ids, vec!["kb-h-notes", "kb-h-notes-3", "kb-h-notes-2"]);
        let a = section_window(&t, "kb-h-notes", 1000).unwrap();
        assert_eq!(&t.text[a.start..a.end], "## Notes\n\nfirst body\n\n");
        let b = section_window(&t, "kb-h-notes-3", 1000).unwrap();
        assert_eq!(&t.text[b.start..b.end], "## Notes\n\nsecond body\n\n");
    }

    #[test]
    fn fifty_thousand_identical_bare_headings_mint_distinct_ids_in_linear_time() {
        // With a probe from the first suffix on every heading this is ~1.25e9
        // lookups and does not finish inside the suite's time limit.
        let html = "<h2>a</h2>".repeat(50_000);
        let t = conv(&html);
        assert_eq!(t.headings.len(), 50_000);
        let distinct: std::collections::BTreeSet<&str> =
            t.headings.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(distinct.len(), 50_000);
        assert_eq!(t.headings[0].id, "kb-h-a");
        assert_eq!(t.headings[1].id, "kb-h-a-2");
        assert_eq!(t.headings[49_999].id, "kb-h-a-50000");
    }

    #[test]
    fn a_minted_id_comes_from_the_redacted_text_and_a_symbol_only_heading_gets_an_ordinal() {
        let redact = |l: &str| l.replace("SECRET", "hidden");
        let links = HashMap::new();
        let ctx = TextCtx {
            kb: "notes",
            links: &links,
            redact: Some(&redact),
        };
        let t = tt("<h2>SECRET plan</h2><h2>***</h2>", &ctx);
        assert_eq!(t.headings[0].id, "kb-h-hidden-plan");
        assert_eq!(t.headings[1].id, "kb-h-h1");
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

    fn nested(open: &str, close: &str, n: usize, inner: &str) -> String {
        let mut s = String::with_capacity(n * (open.len() + close.len()) + inner.len());
        for _ in 0..n {
            s.push_str(open);
        }
        s.push_str(inner);
        for _ in 0..n {
            s.push_str(close);
        }
        s
    }

    #[test]
    fn ten_thousand_nested_blockquotes_convert_without_overflow() {
        let t = conv(&nested(
            "<blockquote>",
            "</blockquote>",
            10_000,
            "innermost-bq",
        ));
        assert!(t.text.contains("innermost-bq"));
    }

    #[test]
    fn ten_thousand_nested_divs_convert_without_overflow() {
        let t = conv(&nested("<div>", "</div>", 10_000, "innermost-div"));
        assert!(t.text.contains("innermost-div"));
    }

    #[test]
    fn fifty_thousand_nested_spans_convert_without_overflow() {
        let t = conv(&nested("<span>", "</span>", 50_000, "innermost-span"));
        assert!(t.text.contains("innermost-span"));
    }

    #[test]
    fn ten_thousand_nested_list_items_convert_without_overflow() {
        let t = conv(&nested("<ul><li>", "</li></ul>", 10_000, "innermost-li"));
        assert!(t.text.contains("innermost-li"));
    }

    #[test]
    fn fifty_thousand_nested_tables_convert_without_overflow() {
        let t = conv(&nested(
            "<table><tr><td>",
            "</td></tr></table>",
            50_000,
            "innermost-table",
        ));
        assert!(t.text.contains("innermost-table"));
    }

    #[test]
    fn fifty_thousand_nested_pre_children_convert_without_overflow() {
        let t = conv(&format!(
            "<pre>{}</pre><p>after</p>",
            nested("<span>", "</span>", 50_000, "innermost-pre")
        ));
        assert!(t.text.contains("innermost-pre") && t.text.contains("after"));
    }

    #[test]
    fn ten_thousand_nested_bare_lists_convert_without_overflow() {
        // `<ul>` directly inside `<ul>` (no `li`) took the uncounted
        // blocks_of_single -> block edge: two frames per level, an abort.
        for (open, close) in [
            ("<ul>", "</ul>"),
            ("<ol>", "</ol>"),
            ("<ul><ol>", "</ol></ul>"),
        ] {
            let t = conv(&nested(open, close, 10_000, "innermost-list"));
            assert!(t.text.contains("innermost-list"), "{open}");
        }
    }

    #[test]
    fn every_reader_tag_nested_ten_thousand_deep_converts_without_overflow() {
        // The general witness: a future uncapped recursive edge for ANY
        // allowed tag fails here. Void tags cannot nest; they are skipped.
        const VOID: &[&str] = &["br", "hr", "img"];
        for tag in reader_html::TAGS {
            if VOID.contains(tag) {
                continue;
            }
            let html = format!("{}x", format!("<{tag}>").repeat(10_000));
            let t = conv(&html);
            assert!(t.text.contains('x'), "<{tag}> nested lost its text");
        }
    }

    #[test]
    fn nested_quotes_cannot_amplify_the_output() {
        // 100 quote levels (inside MAX_DEPTH, so the structure is walked)
        // around 20,000 lines with content: every level adds a prefix to every
        // line, ~4 MB of real output from ~100 KB of input. This trips the
        // OUTPUT budget; the work budget has its own witness below
        // (`the_work_budget_alone_refuses_a_deeply_copied_document`).
        let html = format!(
            "{}<pre>{}</pre>{}",
            "<blockquote>".repeat(100),
            "line\n".repeat(20_000),
            "</blockquote>".repeat(100)
        );
        let links = HashMap::new();
        let started = std::time::Instant::now();
        assert_eq!(to_text(&html, &ctx_with(&links)), Err(TextTooLarge));
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "the budget must stop the work early"
        );
    }

    #[test]
    fn the_work_budget_alone_refuses_a_deeply_copied_document() {
        // 40 quote levels around ONE 200 KB line: the output stays tiny (one
        // text run plus a two-byte prefix per level, far under its 4x budget)
        // but every level copies the whole line twice, so the work budget
        // (64x the input, ~12.9 MB) is spent near the 32nd level.
        let html = format!(
            "{}{}{}",
            "<blockquote>".repeat(40),
            "x".repeat(200_000),
            "</blockquote>".repeat(40)
        );
        let links = HashMap::new();
        assert_eq!(to_text(&html, &ctx_with(&links)), Err(TextTooLarge));
        // the same line under 20 levels is inside both budgets
        let ok = format!(
            "{}{}{}",
            "<blockquote>".repeat(20),
            "x".repeat(200_000),
            "</blockquote>".repeat(20)
        );
        assert!(to_text(&ok, &ctx_with(&links)).is_ok());
    }

    #[test]
    fn deep_containers_around_many_blocks_are_bounded_by_the_work_budget() {
        // A leading rule at each of 100 levels keeps every level's list
        // non-empty, so each level must MOVE the blocks of the level below:
        // 100 x 24 bytes x 100,000 blocks, charged to the work budget. With
        // the move uncharged the document converts (slowly) instead.
        let mut html = "<hr>".repeat(100_000);
        for _ in 0..100 {
            html = format!("<div><hr>{html}</div>");
        }
        let links = HashMap::new();
        assert_eq!(to_text(&html, &ctx_with(&links)), Err(TextTooLarge));
    }

    fn sentence_list(levels: usize, per_level: usize, sentence: &str) -> String {
        let mut inner = String::new();
        for _ in 0..levels {
            let mut ul = String::from("<ul>");
            for i in 0..per_level {
                ul.push_str("<li>");
                ul.push_str(sentence);
                if i == 0 {
                    ul.push_str(&inner);
                }
                ul.push_str("</li>");
            }
            ul.push_str("</ul>");
            inner = ul;
        }
        inner
    }

    #[test]
    fn ordinary_nested_lists_are_inside_the_budget() {
        let item = "y".repeat(100);
        for n in [130usize, 300] {
            let html = format!(
                "<ul><li>T<ul>{}</ul></li></ul>",
                format!("<li>{item}</li>").repeat(n)
            );
            let t = conv(&html);
            assert!(t.text().contains("T"), "{n}");
            assert_eq!(t.text().matches(&item).count(), n, "{n} items survive");
            assert!(t.text().len() < html.len(), "{n}");
        }
        // three levels of ordinary sentences, HTML above the 64 KiB floor so
        // the 4x term is the one under test
        let sentence = "word ".repeat(80);
        let html = sentence_list(3, 60, &sentence);
        assert!(html.len() > 65_536, "{}", html.len());
        let t = conv(&html);
        assert_eq!(t.text().matches(sentence.trim()).count(), 180);
        assert!(t.text().len() < html.len());
    }

    #[test]
    fn a_pre_or_table_inside_a_nested_list_item_converts() {
        let t = conv(
            "<ul><li>a<ul><li>b<pre>x\ny</pre>\
             <table><tr><th>H</th></tr><tr><td>1</td></tr></table></li></ul></li></ul>",
        );
        assert!(t.text().contains("```") && t.text().contains("x\n"));
        assert!(t.text().contains("| H |") && t.text().contains("| 1 |"));
    }

    #[test]
    fn a_hundred_nested_quotes_keep_their_structure() {
        let t = conv(&nested("<blockquote>", "</blockquote>", 100, "word"));
        let want = format!("{}word", "> ".repeat(100));
        assert!(t.text().lines().any(|l| l == want), "{}", t.text());
    }

    #[test]
    fn a_wide_table_cannot_amplify_the_output() {
        let wide: String = (0..64).map(|i| format!("<td>c{i}</td>")).collect();
        let mut html = format!("<table><tr>{wide}</tr>");
        for _ in 0..5_000 {
            html.push_str("<tr><td></td></tr>");
        }
        html.push_str("</table>");
        let links = HashMap::new();
        assert_eq!(to_text(&html, &ctx_with(&links)), Err(TextTooLarge));
    }

    #[test]
    fn an_ordinary_document_is_well_inside_the_budget() {
        let mut html = String::new();
        for i in 0..40 {
            html.push_str(&format!(
                "<h2 id=\"r-{i}\">Section {i}</h2><p>Some <em>prose</em> with <strong>weight</strong> and <code>code</code> number {i}.</p>\
                 <ul><li>one<ul><li>nested</li></ul></li><li>two</li></ul>\
                 <blockquote><p>quoted {i}</p></blockquote><pre>line a\nline b\n</pre>\
                 <table><thead><tr><th>A</th><th>B</th></tr></thead><tbody><tr><td>1</td><td>2</td></tr></tbody></table>"
            ));
        }
        let t = conv(&html);
        assert!(t.text().contains("Section 39") && t.text().contains("quoted 0"));
        assert!(t.text().len() < 4 * html.len());
    }

    #[test]
    fn a_redactor_that_rewrites_a_heading_word_changes_the_outline_and_the_body_alike() {
        // spans the heading MARKER: the old code redacted the line and the
        // heading text separately, so the outline kept "Quarterly"
        let redact = |l: &str| l.replace("## Quarterly", "## [x]");
        let links = HashMap::new();
        let ctx = TextCtx {
            kb: "notes",
            links: &links,
            redact: Some(&redact),
        };
        let t = tt(
            r#"<h2 id="r-a">Quarterly plan</h2><ul><li><h3 id="r-b">Quarterly in a list</h3></li></ul>"#,
            &ctx,
        );
        assert_eq!(t.headings[0].text, "[x] plan");
        assert_eq!(t.headings[1].text, "[x] in a list");
        for h in &t.headings {
            let line = t.text()[h.offset..].lines().next().unwrap();
            assert!(line.ends_with(&h.text), "{h:?} {line:?}");
        }
    }

    #[test]
    fn content_just_inside_the_depth_cap_keeps_its_structure() {
        let t = conv(&nested("<blockquote>", "</blockquote>", 20, "shallow"));
        assert!(t.text.contains("> > > shallow"), "{}", t.text);
    }

    #[test]
    fn a_wide_row_does_not_pad_every_row() {
        let wide: String = (0..200).map(|i| format!("<td>c{i}</td>")).collect();
        let mut html = format!("<table><tr><th>h</th></tr><tr>{wide}</tr>");
        for _ in 0..200 {
            html.push_str("<tr><td>x</td></tr>");
        }
        html.push_str("</table>");
        let t = conv(&html);
        for line in t.text.lines().filter(|l| l.starts_with('|')) {
            assert!(
                line.matches(" | ").count() < MAX_TABLE_COLS,
                "a line has more than {MAX_TABLE_COLS} columns"
            );
        }
        // the overflow is joined into the last column, not lost
        assert!(t.text.contains("c63 c64 c65") && t.text.contains("c199"));
    }

    #[test]
    fn a_table_without_th_has_no_header_row() {
        let t = conv("<table><tr><td>1</td><td>2</td></tr><tr><td>3</td><td>4</td></tr></table>");
        assert_eq!(t.text, "|  |  |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |\n");
        let t = conv("<table><tr><th>A</th></tr><tr><td>1</td></tr></table>");
        assert_eq!(t.text, "| A |\n| --- |\n| 1 |\n");
    }

    #[test]
    fn nested_ordered_lists_indent_two_spaces() {
        let t = conv("<ol><li>a<ol><li>b</li><li>c</li></ol></li><li>d</li></ol>");
        assert_eq!(t.text, "1. a\n  1. b\n  2. c\n2. d\n");
    }

    const BAD: &str = "\u{202E}\u{200B}\u{E0041}\u{FE0F}\u{7}\u{1b}\u{AD}";

    #[test]
    fn invisible_and_control_characters_are_dropped_by_every_text_sink() {
        let b = BAD;
        let cases = [
            ("paragraph", format!("<p>a{b}b</p>")),
            ("pre", format!("<pre>a{b}b</pre>")),
            ("inline code", format!("<p><code>a{b}b</code></p>")),
            ("alt", format!("<p><img alt=\"a{b}b\" src=\"x\"></p>")),
            ("link label", format!("<p><a href=\"nope\">a{b}b</a></p>")),
            (
                "table cell",
                format!("<table><tr><th>h</th></tr><tr><td>a{b}b</td></tr></table>"),
            ),
            ("heading", format!("<h2 id=\"r-x\">a{b}b</h2>")),
            ("emphasis", format!("<p><em>a{b}b</em></p>")),
        ];
        for (sink, html) in cases {
            let t = conv(&html);
            assert!(t.text.contains("ab"), "{sink}: {:?}", t.text);
            for c in b.chars() {
                assert!(!t.text.contains(c), "{sink} kept U+{:04X}", c as u32);
            }
            for h in &t.headings {
                assert_eq!(h.text, "ab", "{sink}");
            }
        }
        // a tab and newline survive inside a code block
        assert_eq!(conv("<pre>a\tb\nc</pre>").text, "```\na\tb\nc\n```\n");
        // an id with an invisible character is not an outline anchor
        let t = conv("<h2 id=\"r-\u{200B}x\">T</h2>");
        assert!(t.headings.is_empty() && t.text == "## T\n");
    }

    #[test]
    fn a_redactor_that_changes_line_lengths_keeps_every_heading_offset_on_its_heading_line() {
        let redact = |l: &str| -> String {
            l.replace("SECRET", "[redacted-by-a-much-longer-rule]")
                .replace("long-long-long-word", "w")
        };
        let links = HashMap::new();
        let ctx = TextCtx {
            kb: "notes",
            links: &links,
            redact: Some(&redact),
        };
        let t = tt(
            r#"<h1 id="r-a">Title SECRET</h1><p>SECRET body SECRET</p><p>long-long-long-word</p><h2 id="r-b">Second</h2><p>x</p><h2 id="r-c">SECRET third</h2><p>end</p>"#,
            &ctx,
        );
        assert!(!t.text().contains("SECRET"));
        assert_eq!(t.headings.len(), 3);
        for h in &t.headings {
            let line = t.text()[h.offset..].lines().next().unwrap();
            assert!(
                line.starts_with(&"#".repeat(h.level as usize)),
                "{h:?} {line:?}"
            );
            assert!(line.ends_with(&h.text), "{h:?} {line:?}");
            assert!(!h.text.contains("SECRET"), "the outline is redacted too");
        }
        // a section cut from the redacted text lands on heading boundaries
        let w = section_window(&t, "r-b", 10_000).unwrap();
        assert!(t.text()[w.start..w.end].starts_with("## Second"));
        assert!(!t.text()[w.start..w.end].contains("third"));
        // a newline returned by a redactor cannot break the line structure
        let nl = |l: &str| l.replace("Second", "Sec\nond");
        let ctx = TextCtx {
            kb: "notes",
            links: &links,
            redact: Some(&nl),
        };
        let t = tt(r#"<h2 id="r-b">Second</h2><p>x</p>"#, &ctx);
        assert_eq!(t.text(), "## Sec ond\n\nx\n");
        assert_eq!(t.headings[0].offset, 0);
    }

    #[test]
    fn line_and_paragraph_separators_become_a_space_in_every_text_sink() {
        let t =
            conv("<p>a\u{2028}b\u{2029}c</p><pre>d\u{2028}e</pre><p><code>f\u{2029}g</code></p>");
        assert_eq!(t.text(), "a b c\n\n```\nd e\n```\n\n`f g`\n");
        let redact = |l: &str| l.replace("x", "y\u{2028}z");
        let links = HashMap::new();
        let ctx = TextCtx {
            kb: "notes",
            links: &links,
            redact: Some(&redact),
        };
        assert_eq!(tt("<p>x</p>", &ctx).text(), "y z\n");
    }

    #[test]
    fn section_window_never_slices_out_of_range() {
        let mut t = conv(r#"<h1 id="r-a">A</h1><p>body</p>"#);
        t.bounds.push((10_000, 1));
        // a bound past the end of the text answers None, it does not slice
        assert!(section_window(&t, "r-a", 100).is_none());
        t.text.truncate(2);
        t.headings[0].offset = 0;
        let _ = section_window(&t, "r-a", 100);
    }
}
