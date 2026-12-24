//! A reader document in pages.
//!
//! [`paginate`] cuts the sanitised body of [`crate::reader_html`] into pages
//! of about [`PAGE_WORDS`] words. It works on the serialised fragment: a page
//! is a piece of it, copied, with the wrappers that are open at its start
//! opened again and those open at its end closed. So a page holds nothing the
//! sanitiser did not let through, except numbers this module writes: the
//! `start` of a continued list, heading ids and `?p=` links.
//!
//! Where a page may start:
//!
//! - between two blocks, also inside wrappers (`div`, `section`,
//!   `blockquote`, ...), between list items and between table rows;
//! - in code after a line, in a list item, a figure or a one-cell row between
//!   its blocks, but only when that element alone is longer than a page;
//! - never in a paragraph, never after a heading, never across a `rowspan`.
//!
//! Words are counted as the website counts a document's `word_count`
//! (`crate::parser`): whitespace-separated, per text node. That makes them
//! add up over any cut.
//!
//! Cost: one pass over the body. What is repeated per page is bounded by
//! `MAX_DEPTH`, `MAX_OPEN_TAG`, `MAX_HEADER` and `MAX_PAGES`; past a bound the
//! page is longer, never the text shorter. Pure: the same body gives the same
//! pages.

use crate::headings::heading_id;
use crate::reader_html::{percent_decode, read_mark, LiveHeading, SanitisedBody, MAX_HEADINGS};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

/// No block is added to a page that would pass this many words.
pub const PAGE_WORDS: u32 = 700;
/// An h1 or h2 starts a new page once the page has this many words.
const CHAPTER_WORDS: u32 = 250;
/// An h3 starts a new page once the page has this many words.
const SECTION_WORDS: u32 = 500;
/// Lines of one code block on a page.
const CODE_LINES: u32 = 60;
/// The rest of the document goes on the last page.
const MAX_PAGES: usize = 4096;
/// Deepest wrapper that is cut; a deeper one stays whole.
const MAX_DEPTH: u32 = 32;
/// Longest opening tag that is repeated, in bytes.
const MAX_OPEN_TAG: usize = 64;
/// Longest table header that is repeated, in bytes.
const MAX_HEADER: usize = 2048;
/// Longest [`Section::text`], in characters.
const MAX_HEADING_CHARS: usize = 300;
/// Most nodes looked at for a heading's text.
const MAX_HEADING_NODES: usize = 1000;

/// A document in pages. Never without a page: an empty body has one, empty.
#[derive(Debug, Clone)]
pub struct Pages {
    pub pages: Vec<Page>,
    /// The h1-h3 with text, in document order. Pages, forms and URLs address
    /// a section by its index here (or by a number derived from it).
    pub sections: Vec<Section>,
    pub words: u32,
    /// The first [`MAX_HEADINGS`] headings of the body (h1-h6): the page, and
    /// the section if it opens one.
    heads: Vec<(usize, Option<usize>)>,
    /// Element ids a request may name, to an index into `heads`; `None` is
    /// the text before the first heading.
    ids: HashMap<String, Option<usize>>,
    /// The other ids of the document, for stored places only.
    hidden_ids: HashMap<String, Option<usize>>,
    /// The h1-h3 as the file has them: [`Pages::live_path`] in pieces.
    titles: Vec<Title>,
}

/// One heading of a path. Each text is held once, however many sections stand
/// under it.
#[derive(Debug, Clone)]
struct Title {
    /// `None` when it is too long to be a title: then there is no path.
    text: Option<String>,
    parent: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// Balanced, sanitised HTML.
    pub html: String,
    /// Words of this page; a repeated table header is not counted again.
    pub words: u32,
    pub words_before: u32,
    /// The section the first words of the page belong to: the heading at its
    /// top, or the section that continues from the page before. `None` before
    /// the first heading.
    pub first_section: Option<usize>,
    /// The sections whose last words are on this page.
    pub ends: Vec<usize>,
    /// `(byte offset in html, section)` for each of `ends`, by offset: where
    /// a paragraph about that section may be inserted. It is the end of the
    /// section, or the first place after it that is outside every list, table
    /// and code block.
    pub marks: Vec<(usize, usize)>,
}

/// The text from one h1-h3 to the next, that heading included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// The heading's element id in the website's frame. For lookups and
    /// storage only: it can hold text an `[outbound]` rule hides.
    pub live_id: Option<String>,
    /// The heading as shown (redacted, plain text, not escaped).
    pub text: String,
    /// 1, 2 or 3.
    pub level: u8,
    pub words: u32,
    /// The page the heading is on.
    pub page: usize,
    /// Its entry in [`Pages::titles`].
    title: Option<usize>,
}

/// Between the headings of a path, as in the website's annotator.
const PATH_SEPARATOR: &str = " > ";

/// The heading an id leads to, the id as it is or percent-encoded.
fn lookup(ids: &HashMap<String, Option<usize>>, id: &str) -> Option<Option<usize>> {
    ids.get(id)
        .or_else(|| ids.get(&percent_decode(id)))
        .copied()
}

/// The entry of heading `mark` in `titles`, added with the headings above it
/// when it is new. A heading stands under one of a higher level, so this goes
/// three deep at most.
fn title_of(
    mark: usize,
    headings: &HashMap<usize, LiveHeading>,
    titles: &mut Vec<Title>,
    known: &mut HashMap<usize, usize>,
) -> Option<usize> {
    if let Some(i) = known.get(&mark) {
        return Some(*i);
    }
    let h = headings.get(&mark)?;
    let parent = h
        .parent
        .and_then(|mark| title_of(mark, headings, titles, known));
    known.insert(mark, titles.len());
    titles.push(Title {
        text: h.text.clone(),
        parent,
    });
    Some(titles.len() - 1)
}

/// The element id of a section's heading in its page.
pub fn section_anchor(section: usize) -> String {
    format!("r-s{section}")
}

impl Pages {
    /// The page with the element the website knows as `live_id`: an h1-h3 by
    /// its authored or generated id, or any other id of the document (the
    /// heading it belongs to counts). The first one when an id is not unique,
    /// as in a browser.
    ///
    /// For ids from the store. It also knows ids the redaction hides, so an
    /// id out of a request goes to [`Pages::find`].
    pub fn page_of_section(&self, live_id: &str) -> Option<usize> {
        if let Some(s) = self
            .sections
            .iter()
            .find(|s| s.live_id.as_deref() == Some(live_id))
        {
            return Some(s.page);
        }
        let head = lookup(&self.ids, live_id).or_else(|| lookup(&self.hidden_ids, live_id))?;
        Some(head.map_or(0, |head| self.heads[head].0))
    }

    /// The page and the element id in that page for the target of a link, as
    /// a request names it in `?h=`. The id is empty for the top of the
    /// document. An id that holds a withheld value is answered like one that
    /// does not exist.
    pub fn find(&self, h: &str) -> Option<(usize, String)> {
        Some(match lookup(&self.ids, h)? {
            Some(head) => (self.heads[head].0, self.anchor(head)),
            None => (0, String::new()),
        })
    }

    /// "Top > Mid > Leaf" of a section, as the website writes it into a
    /// comment's `chapter` anchor. For storage only, like
    /// [`Section::live_id`]. `None` when the website has no such heading, or
    /// one of them is too long.
    pub fn live_path(&self, section: usize) -> Option<String> {
        let mut parts = Vec::new();
        let mut next = Some(self.sections[section].title?);
        while let Some(i) = next {
            parts.push(self.titles[i].text.as_deref()?);
            next = self.titles[i].parent;
        }
        parts.reverse();
        Some(parts.join(PATH_SEPARATOR))
    }

    /// The first section with this [`Pages::live_path`].
    pub fn section_at_path(&self, path: &str) -> Option<usize> {
        self.sections.iter().position(|s| {
            s.title
                .is_some_and(|title| self.ends_path(title, path).is_some())
        })
    }

    /// Compare from the leaf up, without building the path of the title.
    fn ends_path(&self, title: usize, path: &str) -> Option<()> {
        let title = &self.titles[title];
        let above = path.strip_suffix(title.text.as_deref()?)?;
        match title.parent {
            Some(parent) => self.ends_path(parent, above.strip_suffix(PATH_SEPARATOR)?),
            None => above.is_empty().then_some(()),
        }
    }

    /// The memory this document takes, in bytes: everything it owns, with the
    /// unused room in its buffers.
    pub fn held_bytes(&self) -> usize {
        fn list<T>(v: &Vec<T>) -> usize {
            v.capacity() * size_of::<T>()
        }
        fn text(s: &Option<String>) -> usize {
            s.as_ref().map_or(0, String::capacity)
        }
        fn map(m: &HashMap<String, Option<usize>>) -> usize {
            // A table is at most seven eighths full and has one more byte
            // per slot.
            let slots = m.capacity() * 8 / 7;
            let keys: usize = m.keys().map(String::capacity).sum();
            slots * (size_of::<(String, Option<usize>)>() + 1) + keys
        }
        let pages: usize = self
            .pages
            .iter()
            .map(|p| p.html.capacity() + list(&p.ends) + list(&p.marks))
            .sum();
        let sections: usize = self
            .sections
            .iter()
            .map(|s| s.text.capacity() + text(&s.live_id))
            .sum();
        let titles: usize = self.titles.iter().map(|t| text(&t.text)).sum();
        size_of::<Self>()
            + list(&self.pages)
            + pages
            + list(&self.sections)
            + sections
            + list(&self.heads)
            + list(&self.titles)
            + titles
            + map(&self.ids)
            + map(&self.hidden_ids)
    }

    /// The page to go on with when `pct` of the document is read. The start
    /// for 0, the last page for 100. Pages of one percentage: the first of
    /// them, so nothing is skipped.
    pub fn page_at_pct(&self, pct: u8) -> usize {
        let last = self.pages.len() - 1;
        if pct == 0 {
            return 0;
        }
        let reached = (0..last).find(|p| self.pct_after(*p) >= pct);
        match reached {
            Some(p) if self.pct_after(p) == pct => p + 1,
            Some(p) => p,
            None => last,
        }
    }

    /// The percentage of the document that is read once `page` is left:
    /// 1 to 99, and 100 only after the last page.
    pub fn pct_after(&self, page: usize) -> u8 {
        if page + 1 >= self.pages.len() {
            return 100;
        }
        let p = &self.pages[page];
        let (done, all) = if self.words == 0 {
            (page as f64 + 1.0, self.pages.len() as f64)
        } else {
            (
                f64::from(p.words_before) + f64::from(p.words),
                f64::from(self.words),
            )
        };
        (done / all * 100.0).round().clamp(1.0, 99.0) as u8
    }

    /// The page of a stored place. The percentage decides as long as it leads
    /// into the section of the place; in a document that has changed since,
    /// the section does, and without it the percentage again.
    pub fn page_of_place(&self, live_id: Option<&str>, pct: u8) -> usize {
        let by_pct = self.page_at_pct(pct);
        let Some(id) = live_id else {
            return by_pct;
        };
        let mut page = by_pct;
        loop {
            let first = self.pages[page].first_section;
            if first.is_some_and(|s| self.sections[s].live_id.as_deref() == Some(id)) {
                return page;
            }
            // In a long document several pages share one percentage.
            if page + 1 >= self.pages.len() || self.pct_after(page) != pct {
                break;
            }
            page += 1;
        }
        self.page_of_section(id).unwrap_or(by_pct)
    }

    fn anchor(&self, head: usize) -> String {
        match self.heads[head].1 {
            Some(section) => section_anchor(section),
            None => format!("r-h{head}"),
        }
    }
}

/// Cut a document into pages.
pub fn paginate(body: &SanitisedBody) -> Pages {
    let html = body.html.as_str();
    let nodes = parse(html);
    let mut cutter = Cutter {
        html,
        nodes: &nodes,
        atoms: Vec::new(),
        glue: false,
        headers: HashMap::new(),
        rowed: HashSet::new(),
    };
    cutter.walk(0);
    let Cutter {
        mut atoms,
        glue,
        headers,
        ..
    } = cutter;
    if glue && !atoms.is_empty() {
        // The document ends with a heading. It cannot be followed by
        // anything, but it need not stand on a page of its own.
        let mut first = atoms.len() - 1;
        while first > 0 && atoms[first].glued {
            first -= 1;
        }
        atoms[first].glued = true;
    }

    // Words before each atom, and before the end.
    let mut before = Vec::with_capacity(atoms.len() + 1);
    let mut words = 0u32;
    for a in &atoms {
        before.push(words);
        words += a.words;
    }
    before.push(words);

    let starts = page_starts(&atoms, &before);
    let mut bounds = vec![(0, 0)];
    for first in &starts[1..] {
        bounds.push(gap(html, &nodes, &atoms, *first));
    }
    let mut doc = Doc {
        html,
        nodes: &nodes,
        atoms: &atoms,
        headers,
        starts,
        bounds,
        edits: Vec::new(),
    };

    let mut heads = Vec::new();
    let mut sections: Vec<Section> = Vec::new();
    // Per section: where its heading is, and the words before it.
    let mut begins: Vec<(usize, u32)> = Vec::new();
    // Number to heading, ascending in both.
    let mut marks: Vec<(usize, usize)> = Vec::new();
    let mut titles = Vec::new();
    let mut known = HashMap::new();
    // Generated ids a page shows the text of.
    let mut shown: Vec<(String, usize)> = Vec::new();
    for (i, n) in nodes.iter().enumerate() {
        let Kind::Heading(level) = n.kind else {
            continue;
        };
        if heads.len() == MAX_HEADINGS {
            break;
        }
        let mark = attr(&html[n.start..n.open_end], "id")
            .and_then(read_mark)
            .filter(|m| marks.last().is_none_or(|(last, _)| m > last));
        let page = doc.page_at(n.start);
        let mut section = None;
        if level <= 3 && n.words > 0 {
            let text = heading_text(html, &nodes, i);
            let live = mark.and_then(|m| body.headings.get(&m));
            let live_id = live.and_then(|l| l.id.clone());
            if let (Some(l), Some(id)) = (live, &live_id) {
                // The second redaction can hide more than the website does.
                if *id == heading_id(&text, l.ordinal) {
                    shown.push((id.clone(), heads.len()));
                }
            }
            section = Some(sections.len());
            sections.push(Section {
                live_id,
                text,
                level,
                words: 0,
                page,
                title: mark.and_then(|m| title_of(m, &body.headings, &mut titles, &mut known)),
            });
            begins.push((n.start, n.words_before));
        }
        if let Some(m) = mark {
            marks.push((m, heads.len()));
        }
        heads.push((page, section));
    }
    for (i, s) in sections.iter_mut().enumerate() {
        s.words = begins.get(i + 1).map_or(words, |b| b.1) - begins[i].1;
    }

    let head_of = |mark: usize| {
        let at = marks.binary_search_by_key(&mark, |(m, _)| *m).ok()?;
        Some(marks[at].1)
    };
    // Without the ids whose heading is not in the body.
    let on_pages = |ids: &HashMap<String, Option<usize>>| -> HashMap<String, Option<usize>> {
        ids.iter()
            .filter_map(|(id, mark)| {
                let head = match mark {
                    Some(m) => Some(head_of(*m)?),
                    None => None,
                };
                Some((id.clone(), head))
            })
            .collect()
    };
    let mut ids = on_pages(&body.ids);
    for (id, head) in shown {
        ids.entry(id).or_insert(Some(head));
    }
    let mut result = Pages {
        pages: Vec::with_capacity(doc.starts.len()),
        words,
        ids,
        hidden_ids: on_pages(&body.hidden_ids),
        titles,
        heads,
        sections,
    };
    doc.edits = edits(html, &nodes, head_of);

    let ends = section_ends(&doc, &result.sections, &begins, &before);
    let mut next_end = 0;
    for page in 0..doc.starts.len() {
        let first_atom = doc.starts[page];
        let last_atom = doc.starts.get(page + 1).copied().unwrap_or(atoms.len());
        let words_before = before[first_atom];
        let known = begins.partition_point(|b| b.1 <= words_before);
        let known = known.min(result.sections.partition_point(|s| s.page <= page));
        let from = next_end;
        while ends.get(next_end).is_some_and(|e| e.page == page) {
            next_end += 1;
        }
        let (html, marks) = doc.page_html(page, &result, &ends[from..next_end]);
        result.pages.push(Page {
            html,
            words: before[last_atom] - words_before,
            words_before,
            first_section: known.checked_sub(1),
            ends: marks.iter().map(|(_, s)| *s).collect(),
            marks,
        });
    }
    result
}

// --- the body as a flat tree -------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Break,
    Image,
    /// `a`.
    Link,
    /// Every other inline element.
    Inline,
    /// A wrapper around blocks.
    Flow,
    Figure,
    /// A block of inline text: `p`, `figcaption`.
    Block,
    Caption,
    Heading(u8),
    Rule,
    Pre,
    Definitions,
    Term,
    List,
    Item,
    Table,
    /// `thead`.
    TableHead,
    /// `tbody`, `tfoot`.
    Rows,
    Row,
    Cell,
}

fn kind_of(name: &str) -> Kind {
    match name {
        "br" => Kind::Break,
        "img" => Kind::Image,
        "a" => Kind::Link,
        "div" | "section" | "article" | "main" | "header" | "footer" | "nav" | "aside"
        | "blockquote" | "dd" => Kind::Flow,
        "figure" => Kind::Figure,
        "p" | "figcaption" => Kind::Block,
        "caption" => Kind::Caption,
        "h1" => Kind::Heading(1),
        "h2" => Kind::Heading(2),
        "h3" => Kind::Heading(3),
        "h4" => Kind::Heading(4),
        "h5" => Kind::Heading(5),
        "h6" => Kind::Heading(6),
        "hr" => Kind::Rule,
        "pre" => Kind::Pre,
        "dl" => Kind::Definitions,
        "dt" => Kind::Term,
        "ul" | "ol" => Kind::List,
        "li" => Kind::Item,
        "table" => Kind::Table,
        "thead" => Kind::TableHead,
        "tbody" | "tfoot" => Kind::Rows,
        "tr" => Kind::Row,
        "td" | "th" => Kind::Cell,
        _ => Kind::Inline,
    }
}

/// An element or a run of text. Nodes are in document order, so the subtree
/// of node `i` is `i..nodes[i].next`; node 0 is the fragment itself.
#[derive(Debug, Clone)]
struct Node {
    kind: Kind,
    parent: usize,
    start: usize,
    open_end: usize,
    end: usize,
    next: usize,
    depth: u32,
    words: u32,
    words_before: u32,
    newlines: u32,
    /// Has text, an image or a rule.
    visible: bool,
    /// Has a block inside, at any depth of inline elements.
    has_block: bool,
    has_heading: bool,
    /// The last thing to see in it is a heading.
    ends_in_heading: bool,
    /// Has code of more than [`CODE_LINES`] lines inside.
    long_code: bool,
    /// May be closed at a page's end and opened again on the next one.
    reopens: bool,
    /// Only [`Kind::Flow`] around it: a paragraph may stand here.
    flow: bool,
    /// A list's items so far, or an item's number in its list.
    items: u32,
    /// Of a row: its cells, those that are `th`, and the largest `rowspan`.
    cells: u32,
    header_cells: u32,
    span: u32,
}

impl Node {
    fn is_block(&self) -> bool {
        !matches!(
            self.kind,
            Kind::Text | Kind::Break | Kind::Image | Kind::Link | Kind::Inline
        )
    }

    /// Alone longer than a page.
    fn large(&self) -> bool {
        self.words > PAGE_WORDS || self.long_code
    }

    /// Is this element cut between its children?
    fn splits(&self) -> bool {
        self.reopens
            && match self.kind {
                Kind::Flow | Kind::List | Kind::Definitions | Kind::Table | Kind::Rows => true,
                Kind::Inline => self.has_block,
                Kind::Item | Kind::Figure | Kind::Cell => self.has_block && self.large(),
                Kind::Row => self.cells == 1 && self.large(),
                _ => false,
            }
    }
}

/// Words as `crate::parser` counts them, in serialised text: `&nbsp;` is the
/// one entity that is whitespace.
fn count_words(text: &str) -> u32 {
    text.split("&nbsp;")
        .map(|t| t.split_whitespace().count() as u32)
        .sum()
}

/// Just past the `>` of the tag at `at`.
fn tag_end(html: &str, at: usize) -> usize {
    let mut quoted = false;
    for (i, b) in html.as_bytes()[at..].iter().enumerate() {
        match b {
            b'"' => quoted = !quoted,
            b'>' if !quoted => return at + i + 1,
            _ => {}
        }
    }
    html.len()
}

/// The name in an opening or closing tag.
fn tag_name(tag: &str) -> &str {
    let name = tag.trim_start_matches(['<', '/']);
    let end = name.find([' ', '>', '/']).unwrap_or(name.len());
    &name[..end]
}

/// An attribute's value as serialised. The serialiser always quotes with `"`
/// and escapes that character inside, so ` name="` only ever starts one.
fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = tag;
    loop {
        let (key, value) = rest.split_once("=\"")?;
        let (value, after) = value.split_once('"')?;
        if key.rsplit(' ').next() == Some(name) {
            return Some(value);
        }
        rest = after;
    }
}

/// Read the output of the sanitiser. It is a serialised tree: every element
/// is closed in order, attribute values are quoted, `<` in text is escaped.
fn parse(html: &str) -> Vec<Node> {
    let root = Node {
        kind: Kind::Flow,
        parent: 0,
        start: 0,
        open_end: 0,
        end: html.len(),
        next: 0,
        depth: 0,
        words: 0,
        words_before: 0,
        newlines: 0,
        visible: false,
        has_block: false,
        has_heading: false,
        ends_in_heading: false,
        long_code: false,
        reopens: true,
        flow: true,
        items: 0,
        cells: 0,
        header_cells: 0,
        span: 0,
    };
    let mut nodes = vec![root];
    let mut open: Vec<usize> = Vec::new();
    let mut words = 0;
    let mut at = 0;
    while at < html.len() {
        let is_tag = html.as_bytes()[at] == b'<';
        let end = if is_tag {
            tag_end(html, at)
        } else {
            html[at..].find('<').map_or(html.len(), |i| at + i)
        };
        let piece = &html[at..end];
        if piece.starts_with("</") {
            if let Some(i) = open.pop() {
                close(&mut nodes, i, end);
            }
            at = end;
            continue;
        }
        let kind = if is_tag {
            kind_of(tag_name(piece))
        } else {
            Kind::Text
        };
        let parent = open.last().copied().unwrap_or(0);
        let i = nodes.len();
        if kind == Kind::Item {
            nodes[parent].items += 1;
        }
        let up = &nodes[parent];
        let depth = up.depth + 1;
        let mut n = Node {
            kind,
            parent,
            start: at,
            open_end: if is_tag { end } else { at },
            end,
            next: i + 1,
            depth,
            words: 0,
            words_before: words,
            newlines: 0,
            visible: matches!(kind, Kind::Image | Kind::Rule),
            has_block: false,
            has_heading: matches!(kind, Kind::Heading(_)),
            ends_in_heading: false,
            long_code: false,
            reopens: up.reopens
                && depth <= MAX_DEPTH
                && piece.len() <= MAX_OPEN_TAG
                && !matches!(
                    kind,
                    Kind::Text
                        | Kind::Link
                        | Kind::Block
                        | Kind::Caption
                        | Kind::Heading(_)
                        | Kind::Term
                        | Kind::TableHead
                ),
            flow: up.flow && kind == Kind::Flow,
            items: if kind == Kind::Item { up.items } else { 0 },
            cells: 0,
            header_cells: 0,
            span: 0,
        };
        match kind {
            Kind::Text => {
                n.words = count_words(piece);
                n.newlines = piece.bytes().filter(|b| *b == b'\n').count() as u32;
                n.visible = n.words > 0;
                words += n.words;
            }
            Kind::Cell => {
                n.cells = 1;
                n.header_cells = u32::from(tag_name(piece) == "th");
                // `rowspan="0"` reaches to the end of the row group.
                n.span = match attr(piece, "rowspan").map(str::parse::<u32>) {
                    Some(Ok(0)) => u32::MAX,
                    Some(Ok(span)) => span,
                    _ => 1,
                };
            }
            _ => {}
        }
        nodes.push(n);
        if matches!(kind, Kind::Text | Kind::Break | Kind::Image | Kind::Rule) {
            close(&mut nodes, i, end);
        } else {
            open.push(i);
        }
        at = end;
    }
    while let Some(i) = open.pop() {
        close(&mut nodes, i, html.len());
    }
    nodes[0].next = nodes.len();
    nodes
}

/// Finish node `i` and add what it holds to its parent.
fn close(nodes: &mut [Node], i: usize, end: usize) {
    let count = nodes.len();
    let n = &mut nodes[i];
    n.end = end;
    n.next = count;
    if n.kind == Kind::Pre {
        n.long_code = n.newlines >= CODE_LINES;
    }
    if let Kind::Heading(_) = n.kind {
        n.ends_in_heading = n.visible;
    }
    let n = n.clone();
    let up = &mut nodes[n.parent];
    up.words += n.words;
    up.newlines += n.newlines;
    up.visible |= n.visible;
    up.has_block |= n.is_block() || n.has_block;
    up.has_heading |= n.has_heading;
    up.long_code |= n.long_code;
    // A line under a heading does not make it less alone.
    if n.visible && n.kind != Kind::Rule {
        up.ends_in_heading = n.ends_in_heading;
    }
    if n.kind == Kind::Cell && up.kind == Kind::Row {
        up.cells += n.cells;
        up.header_cells += n.header_cells;
        up.span = up.span.max(n.span);
    }
}

/// A heading's text as shown: whitespace collapsed, entities decoded, cut
/// when it is too long for a title.
fn heading_text(html: &str, nodes: &[Node], heading: usize) -> String {
    let mut raw = String::new();
    let inside = &nodes[heading + 1..nodes[heading].next];
    for n in inside.iter().take(MAX_HEADING_NODES) {
        if n.kind == Kind::Text {
            raw.push_str(&html[n.start..n.end]);
        }
        if raw.len() > MAX_HEADING_CHARS * 8 {
            break;
        }
    }
    // What the serialiser escapes in text, `&amp;` last.
    let raw = raw
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    let mut text = String::new();
    for word in raw.split_whitespace() {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(word);
    }
    if let Some((cut, _)) = text.char_indices().nth(MAX_HEADING_CHARS) {
        text.truncate(cut);
        text.push('\u{2026}');
    }
    text
}

// --- what stays together -----------------------------------------------------

/// A piece of the body that is never cut. Between two atoms there are only
/// tags and blank text.
#[derive(Debug, Clone)]
struct Atom {
    start: usize,
    end: usize,
    words: u32,
    /// Set for a heading.
    level: Option<u8>,
    /// The node it is, or the container of loose text.
    node: usize,
    /// The innermost element open at `end`.
    ctx: usize,
    /// Must be on the page of the atom before it.
    glued: bool,
    /// Always starts a page: the next lines of a code block.
    fresh: bool,
}

struct Header {
    start: usize,
    end: usize,
    /// The first row of a table without a `thead`.
    bare_row: bool,
}

/// The lines of a code block that go on one page, while they are read.
struct Chunk {
    pre: usize,
    start: usize,
    lines: u32,
    words: u32,
    /// Words of the block from `start` on.
    left: u32,
    /// Not the first chunk of its block.
    fresh: bool,
    cut: Option<Cut>,
}

/// A place in a code block where a page can end: after a line, with the lines
/// and words of the chunk up to there.
struct Cut {
    at: usize,
    ctx: usize,
    lines: u32,
    words: u32,
}

struct Cutter<'a> {
    html: &'a str,
    nodes: &'a [Node],
    atoms: Vec<Atom>,
    /// The next atom belongs to the one before it.
    glue: bool,
    /// Table node to the header that is repeated.
    headers: HashMap<usize, Header>,
    /// Tables that have shown a row.
    rowed: HashSet<usize>,
}

impl Cutter<'_> {
    /// Collect the atoms inside node `i`, which is cut between its children.
    /// Recursion ends at [`MAX_DEPTH`]: a deeper node does not split.
    fn walk(&mut self, i: usize) {
        let nodes = self.nodes;
        // Loose inline content: (start, end, words).
        let mut run: Option<(usize, usize, u32)> = None;
        let mut breaks = 0;
        // Rows seen, and the first row no `rowspan` reaches.
        let (mut row, mut held) = (0u32, 0u32);
        let mut c = i + 1;
        while c < nodes[i].next {
            let n = &nodes[c];
            if n.is_block() || n.has_block {
                self.loose(run.take(), i);
                if n.kind == Kind::Row {
                    self.glue |= row < held;
                    held = held.max(row.saturating_add(n.span));
                    row += 1;
                }
                if n.visible {
                    self.block(c, i);
                }
            } else if n.visible {
                // A blank line made of two `<br>` ends a paragraph.
                if breaks >= 2 {
                    self.loose(run.take(), i);
                }
                breaks = 0;
                let (start, _, words) = run.unwrap_or((n.start, n.end, 0));
                run = Some((start, n.end, words + n.words));
            } else if n.kind == Kind::Break {
                breaks += 1;
            }
            c = n.next;
        }
        self.loose(run.take(), i);
    }

    fn loose(&mut self, run: Option<(usize, usize, u32)>, container: usize) {
        if let Some((start, end, words)) = run {
            self.push(Atom {
                start,
                end,
                words,
                level: None,
                node: container,
                ctx: container,
                glued: false,
                fresh: false,
            });
            self.glue = false;
        }
    }

    fn block(&mut self, c: usize, container: usize) {
        let nodes = self.nodes;
        let n = &nodes[c];
        if n.kind == Kind::Pre && n.reopens && n.large() {
            self.code(c, container);
            return;
        }
        let header = self.header(c);
        if n.splits() {
            self.walk(c);
            return;
        }
        let level = match n.kind {
            Kind::Heading(level) => Some(level),
            _ => None,
        };
        self.push(Atom {
            start: n.start,
            end: n.end,
            words: n.words,
            level,
            node: c,
            ctx: container,
            glued: false,
            fresh: false,
        });
        self.glue = match n.kind {
            Kind::Term | Kind::Caption => true,
            Kind::Rule => self.glue,
            _ => header || n.ends_in_heading,
        };
    }

    /// Is node `c` the header of its table? If so, note it for repetition.
    fn header(&mut self, c: usize) -> bool {
        let nodes = self.nodes;
        let n = &nodes[c];
        let table = match n.kind {
            Kind::TableHead => n.parent,
            Kind::Row => nodes[n.parent].parent,
            _ => return false,
        };
        let first = self.rowed.insert(table);
        let bare_row = n.kind == Kind::Row;
        if !first || (bare_row && n.header_cells < n.cells) {
            return false;
        }
        // A heading's id must not be on two pages, and a header cell that
        // spans rows would not fit the rows below its copy.
        let repeats = n.end - n.start <= MAX_HEADER && !n.has_heading && !(bare_row && n.span > 1);
        if repeats {
            self.headers.insert(
                table,
                Header {
                    start: n.start,
                    end: n.end,
                    bare_row,
                },
            );
        }
        true
    }

    /// Cut a long code block after every [`CODE_LINES`] lines, or earlier when
    /// the lines are so long that they fill a page.
    fn code(&mut self, pre: usize, container: usize) {
        let nodes = self.nodes;
        let whole = &nodes[pre];
        let mut chunk = Chunk {
            pre,
            start: whole.start,
            lines: 0,
            words: 0,
            left: whole.words,
            fresh: false,
            cut: None,
        };
        for t in &nodes[pre + 1..whole.next] {
            if t.kind != Kind::Text {
                continue;
            }
            let mut at = t.start;
            for line in self.html[t.start..t.end].split_inclusive('\n') {
                let words = count_words(line);
                if words > 0 && chunk.words + words > PAGE_WORDS {
                    self.end_chunk(&mut chunk);
                }
                chunk.words += words;
                at += line.len();
                if !line.ends_with('\n') {
                    continue;
                }
                chunk.lines += 1;
                // Never a page of blank lines, before or after the cut.
                if nodes[t.parent].reopens && chunk.words > 0 {
                    chunk.cut = Some(Cut {
                        at,
                        ctx: t.parent,
                        lines: chunk.lines,
                        words: chunk.words,
                    });
                }
                if chunk.lines >= CODE_LINES && chunk.words < chunk.left {
                    self.end_chunk(&mut chunk);
                }
            }
        }
        // What is left ends with the block.
        chunk.cut = Some(Cut {
            at: whole.end,
            ctx: container,
            lines: chunk.lines,
            words: chunk.left,
        });
        self.end_chunk(&mut chunk);
    }

    /// End the chunk at its last possible cut, if there is one.
    fn end_chunk(&mut self, chunk: &mut Chunk) {
        let Some(cut) = chunk.cut.take() else {
            return;
        };
        self.push(Atom {
            start: chunk.start,
            end: cut.at,
            words: cut.words,
            level: None,
            node: chunk.pre,
            ctx: cut.ctx,
            glued: false,
            fresh: chunk.fresh,
        });
        self.glue = false;
        chunk.start = cut.at;
        chunk.fresh = true;
        chunk.lines -= cut.lines;
        chunk.words = chunk.words.saturating_sub(cut.words);
        chunk.left -= cut.words;
    }

    fn push(&mut self, mut atom: Atom) {
        atom.glued = self.glue && !self.atoms.is_empty();
        self.atoms.push(atom);
    }
}

/// The first atom of every page. Atoms that are glued together move as one;
/// such a group longer than a page gets a page of its own.
fn page_starts(atoms: &[Atom], before: &[u32]) -> Vec<usize> {
    let mut starts = vec![0];
    let mut page = 0;
    let mut i = 0;
    while i < atoms.len() {
        let mut end = i + 1;
        while end < atoms.len() && atoms[end].glued {
            end += 1;
        }
        let level = atoms[i..end].iter().map_while(|a| a.level).min();
        let on_page = before[i] - before[page];
        let new_page = atoms[i].fresh
            || on_page + (before[end] - before[i]) > PAGE_WORDS
            || match level {
                Some(1 | 2) => on_page >= CHAPTER_WORDS,
                Some(3) => on_page >= SECTION_WORDS,
                _ => false,
            };
        if i > page && new_page && starts.len() < MAX_PAGES {
            starts.push(i);
            page = i;
        }
        i = end;
    }
    starts
}

/// The best place between atom `k - 1` and atom `k`: with the fewest elements
/// open, and after everything that closes there. With the innermost open
/// element.
fn gap(html: &str, nodes: &[Node], atoms: &[Atom], k: usize) -> (usize, usize) {
    let prev = &atoms[k - 1];
    let (mut best, mut ctx) = (prev.end, prev.ctx);
    // Elements opened since `ctx` was the innermost one.
    let mut inside = 0usize;
    let mut at = prev.end;
    while at < atoms[k].start {
        if html.as_bytes()[at] == b'<' {
            let end = tag_end(html, at);
            let tag = &html[at..end];
            if tag.starts_with("</") {
                if inside == 0 {
                    ctx = nodes[ctx].parent;
                } else {
                    inside -= 1;
                }
            } else if !matches!(
                kind_of(tag_name(tag)),
                Kind::Break | Kind::Image | Kind::Rule
            ) {
                inside += 1;
            }
            at = end;
        } else {
            at = html[at..].find('<').map_or(html.len(), |i| at + i);
        }
        if inside == 0 {
            best = at.min(atoms[k].start);
        }
    }
    (best, ctx)
}

// --- sections ----------------------------------------------------------------

/// The end of a section: its page, and the first atom after it on that page
/// (`None`: it goes on to the end of the page).
struct End {
    section: usize,
    page: usize,
    atom: Option<usize>,
}

/// Where every section ends, in document order.
fn section_ends(
    doc: &Doc<'_>,
    sections: &[Section],
    begins: &[(usize, u32)],
    before: &[u32],
) -> Vec<End> {
    let mut ends: Vec<End> = Vec::with_capacity(sections.len());
    for (section, s) in sections.iter().enumerate() {
        let Some((start, words)) = begins.get(section + 1).copied() else {
            ends.push(End {
                section,
                page: doc.starts.len() - 1,
                atom: None,
            });
            break;
        };
        let page = sections[section + 1].page;
        if before[doc.starts[page]] >= words {
            // The next heading is the first thing on its page.
            ends.push(End {
                section,
                page: page.saturating_sub(1).max(s.page),
                atom: None,
            });
            continue;
        }
        let holds = doc.atoms.partition_point(|a| a.start <= start) - 1;
        // A heading can be in the middle of a table row or a list item.
        let atom = if before[holds] == words {
            holds
        } else {
            holds + 1
        };
        ends.push(End {
            section,
            page,
            atom: Some(atom),
        });
    }
    ends
}

// --- pages -------------------------------------------------------------------

/// A tag that is written differently from the body's.
struct Edit {
    start: usize,
    end: usize,
    new: NewTag,
}

enum NewTag {
    /// A heading: its level and its index in [`Pages::heads`], if it is there.
    Heading(u8, Option<usize>),
    /// A link to a heading.
    ToHead(usize),
    ToTop,
    /// A link to a heading that is not in the body.
    Nowhere,
}

/// The heading tags and in-document links of the body, in order.
fn edits(html: &str, nodes: &[Node], head_of: impl Fn(usize) -> Option<usize>) -> Vec<Edit> {
    let mut out = Vec::new();
    let mut heads = 0;
    for n in nodes {
        let new = match n.kind {
            Kind::Heading(level) => {
                heads += 1;
                NewTag::Heading(level, (heads <= MAX_HEADINGS).then(|| heads - 1))
            }
            Kind::Link => {
                let href = attr(&html[n.start..n.open_end], "href");
                match href.and_then(|h| h.strip_prefix('#')) {
                    Some("") => NewTag::ToTop,
                    Some(mark) => match read_mark(mark).and_then(&head_of) {
                        Some(head) => NewTag::ToHead(head),
                        None => NewTag::Nowhere,
                    },
                    None => continue,
                }
            }
            _ => continue,
        };
        out.push(Edit {
            start: n.start,
            end: n.open_end,
            new,
        });
    }
    out
}

struct Doc<'a> {
    html: &'a str,
    nodes: &'a [Node],
    atoms: &'a [Atom],
    headers: HashMap<usize, Header>,
    /// Per page: its first atom.
    starts: Vec<usize>,
    /// Per page: where it begins, and the innermost element open there.
    bounds: Vec<(usize, usize)>,
    edits: Vec<Edit>,
}

impl Doc<'_> {
    /// The page that holds this position of the body.
    fn page_at(&self, at: usize) -> usize {
        self.bounds.partition_point(|(start, _)| *start <= at) - 1
    }

    /// The HTML of a page, and `(offset, section)` for each of `ends`.
    fn page_html(&self, page: usize, pages: &Pages, ends: &[End]) -> (String, Vec<(usize, usize)>) {
        let (from, ctx) = self.bounds[page];
        let last = page + 1 == self.bounds.len();
        let (to, to_ctx) = if last {
            (self.html.len(), 0)
        } else {
            self.bounds[page + 1]
        };
        let last_atom = if last {
            self.atoms.len()
        } else {
            self.starts[page + 1]
        };
        let mut out = String::with_capacity(to - from + 256);
        self.reopen(&mut out, page, pages, ctx);

        let mut marks = Vec::with_capacity(ends.len());
        let mut at = from;
        // The place for the last mark: the gap before atom `k`.
        let mut k = self.starts[page];
        let mut placed: Option<usize> = None;
        for e in ends {
            let Some(atom) = e.atom else { break };
            if atom > k {
                k = atom;
                placed = None;
            }
            while placed.is_none() && k < last_atom {
                let (place, ctx) = gap(self.html, self.nodes, self.atoms, k);
                if self.nodes[ctx].flow {
                    self.copy(&mut out, at, place, page, pages);
                    at = place;
                    placed = Some(out.len());
                } else {
                    k += 1;
                }
            }
            match placed {
                Some(offset) => marks.push((offset, e.section)),
                None => break,
            }
        }
        self.copy(&mut out, at, to, page, pages);
        let mut c = to_ctx;
        while c != 0 {
            let n = &self.nodes[c];
            out.push_str("</");
            out.push_str(tag_name(&self.html[n.start..n.open_end]));
            out.push('>');
            c = n.parent;
        }
        // The others end with the page.
        for e in &ends[marks.len()..] {
            marks.push((out.len(), e.section));
        }
        (out, marks)
    }

    /// Open again what is open where the page begins, outermost first.
    fn reopen(&self, out: &mut String, page: usize, pages: &Pages, ctx: usize) {
        let from = self.bounds[page].0;
        let mut open = Vec::new();
        let mut c = ctx;
        while c != 0 {
            open.push(c);
            c = self.nodes[c].parent;
        }
        for c in open.into_iter().rev() {
            let n = &self.nodes[c];
            let tag = &self.html[n.start..n.open_end];
            match n.kind {
                Kind::List if tag_name(tag) == "ol" => {
                    // The item the page starts with, or goes on with.
                    let mut item = self.atoms[self.starts[page]].node;
                    while item != 0 && self.nodes[item].parent != c {
                        item = self.nodes[item].parent;
                    }
                    let _ = match &self.nodes[item] {
                        i if i.kind == Kind::Item && i.items > 1 => {
                            write!(out, "<ol start=\"{}\">", i.items)
                        }
                        _ => write!(out, "<ol>"),
                    };
                }
                Kind::Table => {
                    out.push_str(tag);
                    if let Some(h) = self.headers.get(&c).filter(|h| h.end <= from) {
                        if h.bare_row {
                            out.push_str("<thead>");
                        }
                        self.copy(out, h.start, h.end, page, pages);
                        if h.bare_row {
                            out.push_str("</thead>");
                        }
                    }
                }
                Kind::Pre => {
                    out.push_str(tag);
                    // A browser drops a line break directly after `<pre>`.
                    if c == ctx && self.html[from..].starts_with('\n') {
                        out.push('\n');
                    }
                }
                _ => out.push_str(tag),
            }
        }
    }

    /// Copy a piece of the body, with its headings and links as this page
    /// needs them.
    fn copy(&self, out: &mut String, from: usize, to: usize, page: usize, pages: &Pages) {
        let mut at = from;
        let first = self.edits.partition_point(|e| e.start < from);
        for e in &self.edits[first..] {
            if e.start >= to {
                break;
            }
            out.push_str(&self.html[at..e.start]);
            at = e.end;
            // Writing to a String cannot fail.
            let _ = match e.new {
                NewTag::Heading(level, None) => write!(out, "<h{level}>"),
                NewTag::Heading(level, Some(head)) => {
                    write!(out, "<h{level} id=\"{}\">", pages.anchor(head))
                }
                NewTag::ToHead(head) if pages.heads[head].0 == page => {
                    write!(out, "<a href=\"#{}\">", pages.anchor(head))
                }
                NewTag::ToHead(head) => {
                    let (to, _) = pages.heads[head];
                    write!(out, "<a href=\"?p={}#{}\">", to + 1, pages.anchor(head))
                }
                NewTag::ToTop if page == 0 => write!(out, "<a href=\"#\">"),
                NewTag::ToTop => write!(out, "<a href=\"?p=1\">"),
                NewTag::Nowhere => write!(out, "<a>"),
            };
        }
        out.push_str(&self.html[at..to]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader_html::{render_document, sanitize, RenderCtx};
    use crate::scrub::{CompiledRule, OutboundCache};

    fn body(html: &str) -> SanitisedBody {
        body_with(html, None)
    }

    /// A rule that hides `secret-<digits>`.
    fn secret_rule() -> OutboundCache {
        OutboundCache {
            strip_kb_prompt: false,
            rules: vec![CompiledRule {
                regex: regex::Regex::new(r"secret-\d+").unwrap(),
                replacement: "[redacted]".to_string(),
            }],
        }
    }

    fn body_with(html: &str, rules: Option<&OutboundCache>) -> SanitisedBody {
        let resolved = HashMap::from([("other.html#part".to_string(), "abc123".to_string())]);
        render_document(
            html,
            &RenderCtx {
                rules,
                resolved: &resolved,
                doc_href: &|id| format!("../d/{id}"),
                max_data_image_bytes: 1024,
                print_external_urls: true,
            },
        )
        .expect("renders")
    }

    fn cut(html: &str) -> Pages {
        paginate(&body(html))
    }

    /// `n` words, the first of them `name`.
    fn words(name: &str, n: usize) -> String {
        let mut s = name.to_string();
        for i in 1..n {
            s.push_str(&format!(" w{i}"));
        }
        s
    }

    fn para(name: &str, n: usize) -> String {
        format!("<p>{}</p>", words(name, n))
    }

    fn drop_between(html: &str, from: &str, to: &str) -> String {
        let mut out = String::new();
        let mut rest = html;
        while let Some(i) = rest.find(from) {
            out.push_str(&rest[..i]);
            let len = rest[i..].find(to).expect("closed") + to.len();
            rest = &rest[i + len..];
        }
        out + rest
    }

    /// The text of a fragment, tags cut out without a separator.
    fn text(html: &str) -> String {
        drop_between(html, "<", ">")
    }

    /// The page as the sanitiser would write it: a page that is not balanced,
    /// or holds something new, comes back different.
    fn assert_clean(html: &str) {
        let mut plain = String::new();
        let mut rest = html;
        while let Some((head, tail)) = rest.split_once("<ol start=\"") {
            plain.push_str(head);
            plain.push_str("<ol>");
            let (n, tail) = tail.split_once("\">").expect("closed");
            assert!(n.bytes().all(|b| b.is_ascii_digit()), "{n}");
            rest = tail;
        }
        plain.push_str(rest);
        assert_eq!(sanitize(&plain, 1024), plain);
    }

    /// What must hold for every document.
    fn check(html: &str) -> Pages {
        let body = body(html);
        let p = paginate(&body);
        assert!(!p.pages.is_empty());
        let mut joined = String::new();
        let mut before = 0;
        let mut ended = Vec::new();
        for (i, page) in p.pages.iter().enumerate() {
            assert_clean(&page.html);
            let own = without_repeated_headers(&page.html, &joined);
            assert_eq!(count_in(&own), page.words, "{html}");
            joined.push_str(&text(&own));
            assert_eq!(page.words_before, before);
            before += page.words;

            assert_eq!(page.ends.len(), page.marks.len());
            let mut last = 0;
            for ((at, section), end) in page.marks.iter().zip(&page.ends) {
                assert_eq!(section, end);
                assert!(*at >= last && page.html.is_char_boundary(*at));
                last = *at;
                let mut with = page.html.clone();
                with.insert_str(*at, "<p>here</p>");
                assert_clean(&with);
                let opened = &page.html[..*at];
                for tag in ["ul", "ol", "table", "pre", "p", "dl", "h1", "h2", "h3"] {
                    let opens = opened.matches(&format!("<{tag}>")).count()
                        + opened.matches(&format!("<{tag} ")).count();
                    let closes = opened.matches(&format!("</{tag}>")).count();
                    assert_eq!(opens, closes, "a mark inside <{tag}>: {opened}");
                }
                assert!(p.sections[*section].page <= i);
            }
            ended.extend(page.ends.iter().copied());
            if let Some(s) = page.first_section {
                assert!(p.sections[s].page <= i);
            }
        }
        assert_eq!(joined, text(&body.html), "text lost or repeated in {html}");
        assert_eq!(before, p.words);
        assert_eq!(p.words, count_in(&body.html));
        assert_eq!(ended, (0..p.sections.len()).collect::<Vec<_>>());

        let all: u32 = p.sections.iter().map(|s| s.words).sum();
        assert!(all <= p.words);
        for (i, s) in p.sections.iter().enumerate() {
            let id = format!("id=\"{}\"", section_anchor(i));
            for (n, page) in p.pages.iter().enumerate() {
                assert_eq!(page.html.contains(&id), n == s.page, "{id} on page {n}");
            }
            let found = p.page_of_section(s.live_id.as_deref().expect("a live id"));
            assert!(found.is_some_and(|page| page <= s.page));
        }

        let last = p.pages.len() - 1;
        for i in 0..=last {
            let pct = p.pct_after(i);
            assert_eq!(pct == 100, i == last);
            assert!(pct > 0);
            if i > 0 {
                assert!(pct >= p.pct_after(i - 1));
            }
            // Going on never skips a page, and is exact when it can be.
            let next = p.page_at_pct(pct);
            assert!(next <= (i + 1).min(last));
            if i < last && (i == 0 || p.pct_after(i - 1) < pct) {
                assert_eq!(next, i + 1);
            }
        }
        for pct in 0..=100 {
            assert!(p.pct_after(p.page_at_pct(pct)) >= pct);
        }
        assert_eq!(p.page_at_pct(0), 0);
        assert_eq!(p.page_at_pct(100), last);
        p
    }

    fn count_in(html: &str) -> u32 {
        html.split('<')
            .map(|t| count_words(t.split_once('>').map_or(t, |(_, t)| t)))
            .sum()
    }

    /// A continued table shows its header again. That copy is the `thead` with
    /// nothing but opening tags before it, and its text was there before.
    fn without_repeated_headers(page: &str, joined: &str) -> String {
        let mut page = page.to_string();
        while let Some(at) = page.find("<thead>") {
            let end = page.find("</thead>").expect("closed") + "</thead>".len();
            let header = text(&page[at..end]);
            let copied = !header.trim().is_empty() && joined.contains(&header);
            if !copied || !text(&page[..at]).trim().is_empty() {
                break;
            }
            page.replace_range(at..end, "");
        }
        page
    }

    #[test]
    fn documents_without_a_cut_are_one_page() {
        for html in [
            "",
            "   ",
            "<div></div>",
            "<p>one two</p>",
            "<hr>",
            "<h1>T</h1>",
        ] {
            let p = check(html);
            assert_eq!(p.pages.len(), 1, "{html}");
            assert_eq!(p.pct_after(0), 100);
            assert_eq!(p.page_of_section("nothing"), None);
        }
        let p = check("");
        assert_eq!((p.words, p.pages[0].html.as_str()), (0, ""));
        assert_eq!(p.pages[0].first_section, None);
    }

    #[test]
    fn headings_start_a_page_when_there_is_enough_on_it() {
        let page_of = |level: u8, before: usize| {
            let html = format!(
                "{}<h{level} id=\"x\">Next</h{level}>{}",
                para("a", before),
                para("b", 20)
            );
            check(&html).page_of_section("x")
        };
        for level in [1, 2] {
            assert_eq!(page_of(level, 249), Some(0));
            assert_eq!(page_of(level, 250), Some(1));
        }
        assert_eq!(page_of(3, 499), Some(0));
        assert_eq!(page_of(3, 500), Some(1));
        assert_eq!(page_of(4, 600), Some(0));
    }

    #[test]
    fn a_block_that_would_pass_the_target_starts_a_page() {
        let p = check(&format!("{}{}", para("a", 400), para("b", 300)));
        assert_eq!(p.pages.len(), 1);
        let p = check(&format!("{}{}", para("a", 400), para("b", 301)));
        assert_eq!(p.pages.len(), 2);
        // A paragraph is never cut, however long.
        let p = check(&format!(
            "{}{}{}",
            para("a", 5),
            para("b", 3000),
            para("c", 5)
        ));
        let sizes: Vec<u32> = p.pages.iter().map(|p| p.words).collect();
        assert_eq!(sizes, [5, 3000, 5]);
    }

    #[test]
    fn a_heading_is_never_last_on_a_page() {
        let html = format!(
            "{}<h2>One</h2><hr><h3>Two</h3><p></p>{}<h2>End</h2>",
            para("a", 200),
            para("b", 690)
        );
        let p = check(&html);
        assert_eq!(p.pages.len(), 2);
        assert!(!p.pages[0].html.contains("<h"), "{}", p.pages[0].html);
        assert!(p.pages[1].html.starts_with("<h2 id=\"r-s0\">One</h2><hr>"));
        // The heading at the very end stays with the text before it.
        assert!(p.pages[1].html.ends_with("End</h2>"));
    }

    #[test]
    fn a_long_list_goes_on_with_the_next_number() {
        let items: String = (1..=50)
            .map(|i| format!("<li>{}</li>\n", words(&format!("item{i}"), 30)))
            .collect();
        let p = check(&format!("<div><ol>\n{items}</ol></div><ul>{items}</ul>"));
        assert!(p.pages.len() > 3);
        assert!(p.pages[0].html.ends_with("</ol></div>"));
        assert!(p.pages[1]
            .html
            .starts_with("<div><ol start=\"24\"><li>item24"));
        assert!(!p.pages.iter().any(|p| p.html.contains("<ul start")));
    }

    #[test]
    fn a_giant_list_item_is_cut_between_its_blocks_and_keeps_its_number() {
        let big = format!("{}{}", para("a", 500), para("b", 500));
        let p = check(&format!(
            "<ol><li>first</li><li>{big}<ol><li>x</li></ol></li><li>last</li></ol>"
        ));
        assert_eq!(p.pages.len(), 2);
        assert!(p.pages[1].html.starts_with("<ol start=\"2\"><li><p>b"));
    }

    #[test]
    fn a_table_repeats_its_header_and_keeps_joined_rows_together() {
        let row = |i: usize, extra: &str| {
            format!(
                "<tr><td{extra}>{}</td><td>x</td></tr>",
                words(&format!("r{i}"), 99)
            )
        };
        let rows: String = (0..20).map(|i| row(i, "")).collect();
        for head in [
            "<caption>C</caption><thead><tr><th>Name</th><th>Value</th></tr></thead>",
            "<tr><th>Name</th><th>Value</th></tr>",
        ] {
            let p = check(&format!("<table>{head}{rows}</table>"));
            assert!(p.pages.len() >= 3);
            for page in &p.pages[1..] {
                assert!(
                    page.html.starts_with(
                        "<table><thead><tr><th>Name</th><th>Value</th></tr></thead><tbody><tr>"
                    ),
                    "{}",
                    page.html
                );
            }
            let captions = p.pages.iter().filter(|p| p.html.contains("<caption>"));
            assert_eq!(captions.count(), usize::from(head.contains("caption")));
        }
        // Rows 5 to 8 share a cell: the cut moves before them.
        let rows: String = (0..12)
            .map(|i| row(i, if i == 5 { " rowspan=\"4\"" } else { "" }))
            .collect();
        let p = check(&format!("<table>{rows}</table>"));
        assert!(p.pages[1]
            .html
            .starts_with("<table><tbody><tr><td rowspan=\"4\">r5"));
    }

    #[test]
    fn a_layout_table_with_one_cell_is_cut_like_a_wrapper() {
        let inner: String = (0..10).map(|i| para(&format!("p{i}"), 200)).collect();
        let p = check(&format!("<table><tr><td>{inner}</td></tr></table>"));
        assert_eq!(p.pages.len(), 4);
    }

    #[test]
    fn code_is_cut_every_sixty_lines() {
        let line = |i: usize| match i {
            // The second page starts with a blank line.
            60 | 7 => "\n".to_string(),
            _ => format!("<span>line{i}</span> x\n"),
        };
        let code: String = (0..130).map(line).collect();
        let p = check(&format!("<p>before</p><pre><code>{code}</code></pre>"));
        assert_eq!(p.pages.len(), 3);
        assert!(p.pages[1].html.starts_with("<pre><code>\n<span>line61"));
        assert_eq!(p.pages[1].html.matches('\n').count(), 60);

        // Without <code> a browser would drop that blank line.
        let plain: String = (0..70).map(line).collect::<String>();
        let plain = drop_between(&plain, "<", ">");
        let p = cut(&format!("<pre>{plain}</pre>"));
        assert!(p.pages[1].html.starts_with("<pre>\n\nline61"));

        // Long lines fill a page earlier; blank lines never do.
        let long: String = (0..10)
            .map(|i| words(&format!("l{i}"), 300) + "\n")
            .collect();
        assert_eq!(check(&format!("<pre>{long}</pre>")).pages.len(), 5);
        let blank = format!("<pre>x{}</pre>", "\n".repeat(5000));
        assert_eq!(check(&blank).pages.len(), 1);
    }

    #[test]
    fn wrappers_are_closed_and_opened_again() {
        let html = format!(
            "<main><section><h2>A</h2><blockquote>{}{}</blockquote></section>\
             <section><h2>B</h2><figure>{}<figcaption>cap</figcaption></figure></section></main>",
            para("a", 600),
            para("b", 600),
            para("c", 600)
        );
        let p = check(&html);
        assert_eq!(p.pages.len(), 3);
        assert!(p.pages[1]
            .html
            .starts_with("<main><section><blockquote><p>b"));
        // The cut is before the wrapper, not inside it.
        assert!(p.pages[2]
            .html
            .starts_with("<main><section><h2 id=\"r-s1\">B"));
        assert_eq!(p.pages[1].first_section, Some(0));
        assert_eq!(p.pages[2].first_section, Some(1));
        assert_eq!(p.pages[0].ends, Vec::<usize>::new());
        assert_eq!(p.pages[1].ends, [0]);
        assert_eq!(p.pages[2].ends, [1]);
    }

    #[test]
    fn plain_text_is_cut_at_blank_lines() {
        let html: String = (0..6)
            .map(|i| format!("{}<br><br>\n", words(&format!("t{i}"), 300)))
            .collect();
        assert_eq!(check(&format!("<div>{html}</div>")).pages.len(), 3);
        let html = html.replace("<br><br>", "<br>");
        assert_eq!(check(&format!("<div>{html}</div>")).pages.len(), 1);
    }

    #[test]
    fn links_lead_to_the_page_of_their_heading() {
        let html = format!(
            "<nav><a href=\"#two\">two</a> <a href=\"#one\">one</a> <a href=\"#gone\">gone</a>\
             <a href=\"other.html#part\">other</a></nav><h2 id=\"one\">One</h2>{}\
             <section id=\"two\"><h2>Two</h2>{}<h5 id=\"deep\">Deep</h5>\
             <p><a href=\"#\">top</a> <a href=\"#one\">back</a> <a href=\"#deep\">deep</a></p>\
             </section>",
            para("a", 400),
            para("b", 20)
        );
        let p = check(&html);
        assert_eq!(p.pages.len(), 2);
        let (first, second) = (&p.pages[0].html, &p.pages[1].html);
        for want in [
            "<a href=\"?p=2#r-s1\">two</a>",
            "<a href=\"#r-s0\">one</a>",
            "<span>gone</span>",
            "<a href=\"../d/abc123?h=part\">other</a>",
        ] {
            assert!(first.contains(want), "{want} in {first}");
        }
        for want in [
            "<a href=\"?p=1\">top</a>",
            "<a href=\"?p=1#r-s0\">back</a>",
            "<h5 id=\"r-h2\">Deep</h5>",
            "<a href=\"#r-h2\">deep</a>",
        ] {
            assert!(second.contains(want), "{want} in {second}");
        }
        assert_eq!(p.find("two"), Some((1, "r-s1".to_string())));
        assert_eq!(p.find("kb-h-two"), Some((1, "r-s1".to_string())));
        assert_eq!(p.find("deep"), Some((1, "r-h2".to_string())));
        assert_eq!(p.find("gone"), None);
        assert_eq!(p.page_of_section("kb-h-two"), Some(1));
    }

    #[test]
    fn sections_carry_text_path_and_words() {
        let p = check(
            "<p>intro words</p><h1>Tom &amp; <em>Ann</em></h1><p>a b c</p><h2></h2>\
             <h2>Mid &lt;x&gt;</h2><h4>four</h4><h3>Leaf</h3><p>d</p><h2>Next</h2>",
        );
        let got: Vec<_> = p
            .sections
            .iter()
            .enumerate()
            .map(|(i, s)| (p.live_path(i).expect("a path"), s.level, s.words))
            .collect();
        assert_eq!(
            got,
            [
                ("Tom & Ann".to_string(), 1, 6),
                ("Tom & Ann > Mid <x>".to_string(), 2, 3),
                ("Tom & Ann > Mid <x> > Leaf".to_string(), 3, 2),
                ("Tom & Ann > Next".to_string(), 2, 1),
            ]
        );
        assert_eq!(p.sections[1].text, "Mid <x>");
        assert_eq!(p.section_at_path("Tom & Ann > Mid <x> > Leaf"), Some(2));
        assert_eq!(p.section_at_path("Tom & Ann"), Some(0));
        for other in ["Leaf", "Mid <x> > Leaf", "x > Tom & Ann", ""] {
            assert_eq!(p.section_at_path(other), None, "{other}");
        }
        assert_eq!(p.sections[1].live_id.as_deref(), Some("kb-h-mid-x"));
        assert_eq!(p.pages[0].first_section, None);
    }

    #[test]
    fn a_place_in_a_long_section_is_found_again() {
        let long: String = (0..8).map(|i| para(&format!("p{i}"), 600)).collect();
        let p = check(&format!("<h2>A</h2>{long}<h2>B</h2>{long}"));
        for page in 1..p.pages.len() {
            let section = p.pages[page].first_section.expect("under a heading");
            let id = p.sections[section].live_id.as_deref();
            assert_eq!(p.page_of_place(id, p.pct_after(page - 1)), page);
        }
        // The document grew before B: its heading decides.
        let b = p.sections[1].page;
        assert_eq!(p.page_of_place(Some("kb-h-b"), 10), b);
        // The heading is gone: the percentage decides.
        assert_eq!(p.page_of_place(Some("kb-h-c"), 50), p.page_at_pct(50));
        assert_eq!(p.page_of_place(None, 50), p.page_at_pct(50));
    }

    #[test]
    fn a_long_document_never_skips_pages_that_share_a_percentage() {
        let html: String = (0..400)
            .map(|i| format!("<h2>S{i}</h2>{}", para("a", 300)))
            .collect();
        let p = check(&html);
        assert_eq!(p.pages.len(), 400);
        for page in 1..p.pages.len() {
            let id = p.sections[p.pages[page].first_section.unwrap()]
                .live_id
                .as_deref();
            assert_eq!(p.page_of_place(id, p.pct_after(page - 1)), page);
        }
    }

    #[test]
    fn marks_stand_after_the_section_or_after_the_table_around_it() {
        let p = check(
            "<div><h2>A</h2><p>a</p></div><h2>B</h2><table><tr><td><h3>C</h3>c</td>\
             <td><h3>D</h3>d</td></tr></table><p>end</p>",
        );
        let page = &p.pages[0];
        let after = |section: usize| &page.html[page.marks[section].0..];
        assert!(after(0).starts_with("<h2 id=\"r-s1\">B"), "{}", after(0));
        assert!(after(1).starts_with("<table>"), "{}", after(1));
        assert!(after(2).starts_with("<p>end</p>"), "{}", after(2));
        assert_eq!(after(3), "");
    }

    #[test]
    fn a_withheld_value_cannot_be_asked_for() {
        let html = format!(
            "{}<h2>Key secret-777 part</h2><p>a</p><h2 id=\"secret-777\">Two</h2><p>b</p>\
             <h2>Key secret&#45;888</h2><p>c</p><h2 id=\"plain\">Three</h2><h2>Four</h2>",
            para("a", 650)
        );
        let p = paginate(&body_with(&html, Some(&secret_rule())));
        assert_eq!(p.pages.len(), 2);
        for hidden in [
            "kb-h-key-secret-777-part",
            "secret-777",
            "secret%2D777",
            "kb-h-key-secret-888",
        ] {
            assert_eq!(p.find(hidden), None, "{hidden}");
            // A place stored under that id is still found.
            assert_eq!(p.page_of_section(hidden), Some(1), "{hidden}");
        }
        for shown in ["kb-h-key-redacted-part", "plain", "kb-h-four"] {
            assert!(p.find(shown).is_some_and(|(page, _)| page == 1), "{shown}");
        }
        assert!(!format!("{:?}", p.pages).contains("secret"));
        assert_eq!(p.live_path(0).as_deref(), Some("Key secret-777 part"));
    }

    #[test]
    fn a_document_of_headings_takes_a_few_times_its_size() {
        let above: String = (1..=5)
            .map(|l| format!("<h{l}>secret-{l} {}</h{l}>", "t".repeat(990)))
            .collect();
        for heading in ["<h6>a", "<h3>a", "<h3 id=x#>a", "<h3>secret-1"] {
            let mut html = above.clone();
            let mut n = 0;
            while html.len() < 400_000 {
                html.push_str(&heading.replace('#', &n.to_string()));
                n += 1;
            }
            let p = paginate(&body_with(&html, Some(&secret_rule())));
            let held = p.held_bytes();
            assert!(held < html.len() * 20, "{heading}: {held}");
            assert!(p.sections.len() <= MAX_HEADINGS);
            // The count is of the real thing, not of a part.
            let pages: usize = p.pages.iter().map(|p| p.html.len()).sum();
            assert!(held > pages);
            assert!(p.live_path(0).is_some_and(|path| path.len() < 1000));
        }
    }

    #[test]
    fn hostile_documents_stay_small_and_whole() {
        let deep = format!(
            "{}{}{}",
            "<div>".repeat(3000),
            para("a", 900),
            "</div>".repeat(3000)
        );
        let headings = "<h2>x</h2>".repeat(3000);
        let nested: String = "<h1>a<div>".repeat(300);
        let rows = format!(
            "<table><thead><tr><th>{}</th></tr></thead>{}</table>",
            words("h", 2000),
            "<tr><td>a b c d e f g h i j</td></tr>".repeat(3000)
        );
        let wide = format!(
            "<blockquote>{}</blockquote>",
            format!(
                "<table><tr><td colspan=\"{}\"><p>x</p></td></tr></table>",
                "1".repeat(500)
            )
            .repeat(1500)
        );
        let blank = format!("<pre>{}x</pre>", "\n".repeat(20_000));
        for html in [deep, headings, nested, rows, wide, blank] {
            let body = body(&html);
            let p = paginate(&body);
            let total: usize = p.pages.iter().map(|p| p.html.len()).sum();
            // Heading ids are longer in a page than nothing at all.
            assert!(total <= body.html.len() * 3 + 1024, "{total}");
            assert_eq!(p.words, count_in(&body.html));
            let first: String = html.chars().take(40).collect();
            let shown: u32 = p.pages.iter().map(|p| p.words).sum();
            assert_eq!(shown, p.words, "{first}");
        }
    }

    /// A small deterministic generator, so that a failure repeats.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, sides: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % sides
        }

        fn text(&mut self, most: u64) -> String {
            let n = 1 + self.roll(most);
            let mut s = String::new();
            for i in 0..n {
                let word = self.roll(100_000);
                match self.roll(12) {
                    0 => s.push_str(&format!("<b>{word}</b>")),
                    1 => s.push_str(&format!("a &amp; {word} &lt; b")),
                    2 => s.push_str(&format!("<a href=\"#h{}\">{word}</a>", self.roll(12))),
                    3 => s.push_str(&format!("{word}&nbsp;\u{e4}\u{65e5}")),
                    _ => s.push_str(&word.to_string()),
                }
                s.push(if i % 9 == 8 { '\n' } else { ' ' });
            }
            s.trim_end().to_string()
        }

        fn block(&mut self, depth: u32) -> String {
            let some = 1 + self.roll(6);
            let kind = if depth == 0 {
                self.roll(7)
            } else {
                self.roll(14)
            };
            let blocks =
                |d: &mut Self| -> String { (0..some).map(|_| d.block(depth - 1)).collect() };
            match kind {
                0 | 1 => format!("<p>{}</p>\n", self.text(250)),
                2 => {
                    let (l, id) = (1 + self.roll(6), self.roll(12));
                    let text = self.text(5);
                    // Links in a heading are fine, a second id is not needed.
                    match self.roll(3) {
                        0 => format!("<h{l}>{text}</h{l}>"),
                        1 => format!("<h{l} id=\"h{id}\">{text}</h{l}>\n"),
                        _ => format!("<h{l}></h{l}>"),
                    }
                }
                3 => {
                    let lines = self.roll(150);
                    let code: String = (0..lines)
                        .map(|_| match self.roll(5) {
                            0 => "x\n\n".to_string(),
                            _ => self.text(4).replace('\n', " ") + "\n",
                        })
                        .collect();
                    format!("<pre><code>{code}</code></pre>")
                }
                4 => "<hr>".to_string(),
                5 => format!("{} loose<br><br>", self.text(200)),
                6 => "<img src=\"data:image/png;base64,AAAA\" alt=\"a > b\">".to_string(),
                7 => format!("<div>{}</div>", blocks(self)),
                8 => format!("<blockquote>\n{}</blockquote>", blocks(self)),
                9 => format!(
                    "<figure>{}<figcaption>c</figcaption></figure>",
                    blocks(self)
                ),
                10 => format!("<details><summary>s</summary>{}</details>", blocks(self)),
                11 => format!("<section id=\"h{}\">{}</section>", some, blocks(self)),
                12 => {
                    let list = if self.roll(2) == 0 { "ul" } else { "ol" };
                    let items: String = (0..self.roll(30))
                        .map(|_| match self.roll(8) {
                            0 => format!("<li>{}</li>", self.block(depth - 1)),
                            _ => format!("<li>{}</li>\n", self.text(60)),
                        })
                        .collect();
                    format!("<{list}>{items}</{list}>")
                }
                _ => {
                    let rows: String = (0..self.roll(40))
                        .map(|i| match self.roll(9) {
                            0 => format!(
                                "<tr><td rowspan=\"{}\">{i}</td><td>{}</td></tr>",
                                self.roll(4),
                                self.text(40)
                            ),
                            1 => format!("<tr><td>{}</td></tr>", self.block(depth - 1)),
                            _ => format!("<tr><td>{i}</td><td>{}</td></tr>\n", self.text(40)),
                        })
                        .collect();
                    // Unlike any other text, so that a copy is known.
                    let name = format!("Header {}", self.roll(u64::MAX));
                    match self.roll(3) {
                        0 => format!("<table>{rows}</table>"),
                        1 => {
                            format!("<table><thead><tr><th>{name}</th></tr></thead>{rows}</table>")
                        }
                        _ => format!("<table><tr><th>{name}</th><th>b</th></tr>{rows}</table>"),
                    }
                }
            }
        }
    }

    #[test]
    fn varied_documents_lose_nothing_and_stay_balanced() {
        let closers =
            regex::Regex::new(r"(</(p|div|section|blockquote|figure|[uo]l|li|t\w+)>\s*)+$")
                .unwrap();
        // A heading without text has only its opening tag before the end.
        let heading = regex::Regex::new(r#"([^">]|[^"]>)</h[1-6]>$"#).unwrap();
        for seed in 1..=60u64 {
            let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
            let n = dice.roll(14);
            let html: String = (0..n).map(|_| dice.block(3)).collect();
            let p = check(&html);
            // The same body gives the same pages.
            assert_eq!(p.pages, cut(&html).pages, "seed {seed}");
            for (i, page) in p.pages.iter().enumerate().take(p.pages.len() - 1) {
                let end = closers.replace(page.html.trim_end(), "");
                assert!(
                    !heading.is_match(end.trim_end()),
                    "seed {seed}: page {i} ends with a heading"
                );
            }
        }
    }

    #[test]
    fn a_heading_inside_a_row_is_not_last_either() {
        let p = check(&format!(
            "{}<table><tr><td><h3>Title</h3></td></tr><tr><td>{}</td></tr></table>",
            para("a", 100),
            para("b", 650)
        ));
        assert_eq!(p.pages.len(), 2);
        assert!(p.pages[1].html.contains("Title"));
    }
}
