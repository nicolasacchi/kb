//! One document as clean XHTML sections.
//!
//! [`Walker`] reads the parsed page once and builds a small tree of its own.
//! It can only make the tags and attributes this file names, so a script, a
//! style or a prompt has no way into the book. Everything after it (scene
//! breaks, sections, footnotes) works on that tree.
//!
//! Of a document that is wanted only in part, [`Range`] says before the walk
//! which nodes belong to that part. What the walker never sees leaves nothing
//! behind: no picture, no note about one that is missing.
//!
//! Every recursion here is as deep as that tree, and [`MAX_DEPTH`] bounds it.

use crate::pictures::Pictures;
use crate::{last_name, manifest, readable, Error};
use ego_tree::NodeId;
use kb_core::coderefs::DOC_EXTENSIONS;
use kb_core::headings::{heading_id, HEADING_ID_PREFIX};
use kb_core::markdown::{parse_frontmatter, render_fragment};
use kb_core::reader_html::{percent_decode, redact_text, strip_kb_prompt};
use kb_core::review::{fuzzy_resolve_anchor_in, Anchor, Resolution};
use kb_core::scrub::OutboundCache;
use regex::Captures;
use scraper::node::Element;
use scraper::{CaseSensitivity, ElementRef, Html, Node as DomNode};
use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::ops::Deref;

/// How to read one document.
pub(crate) struct ReadOptions<'a> {
    /// Its path relative to the source folder, for links and pictures.
    pub rel: &'a str,
    pub markdown: bool,
    pub rules: Option<&'a OutboundCache>,
    /// Cut it into sections at its headings (a book of one document), or keep
    /// it whole (a chapter of a folder).
    pub split: bool,
    /// Lower-cased beginnings of paragraphs; the document ends before the
    /// first top-level block that starts with one.
    pub stop_before: &'a [String],
    /// Only this section of it, as a chapter of its own. Never with `split`.
    pub section: Option<&'a crate::Section>,
    /// Paragraphs to put under the title, ready to print. Never with `split`.
    pub note: &'a [String],
}

#[derive(Debug)]
pub(crate) struct Document {
    /// The first h1 where it is a title, else that of the file (front matter,
    /// `<title>`), else its name. `None` when the outbound rules leave nothing
    /// of any: [`Self::call`] gives it one.
    pub title: Option<String>,
    pub author: Option<String>,
    /// The `lang` of an HTML document. Never set for Markdown.
    pub language: Option<String>,
    pub description: Option<String>,
    /// In reading order, never empty.
    pub sections: Vec<Section>,
    /// Running text only: no table, no code, no list to speak of.
    pub prose: bool,
}

#[derive(Debug)]
pub(crate) struct Section {
    /// `None` for the text before the first heading.
    pub title: Option<String>,
    /// The part heading this section opens with.
    pub part: Option<String>,
    /// Headings inside it for the table of contents: element id, text.
    pub headings: Vec<(String, String)>,
    pub words: u32,
    nodes: Vec<Node>,
    ids: HashSet<String>,
}

/// A link to another place of the book. Web and mail links are not here: they
/// stay as they are.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Link {
    /// An element of the same document.
    Here(String),
    /// Another document of the kb, by its normalised path relative to the
    /// source folder.
    There { path: String, id: Option<String> },
}

#[derive(Debug)]
enum Node {
    Text(String),
    /// What stands for a picture the book cannot show.
    Alt(String),
    El(El),
}

#[derive(Debug, Default)]
struct El {
    tag: &'static str,
    id: Option<String>,
    class: Option<&'static str>,
    attrs: Vec<(&'static str, String)>,
    /// Only on `a`. An `a` without one, and without content, is a place that
    /// links lead to.
    link: Option<Target>,
    kids: Vec<Node>,
}

#[derive(Debug, Clone)]
enum Target {
    Web(String),
    Place(Link),
}

/// Elements nested deeper than this give only their text. Real documents stay
/// far below; without a limit a hostile one overflows the stack.
const MAX_DEPTH: usize = 64;

/// The inline elements of the book. Every other tag in an [`El`] is a block.
const INLINE: &[&str] = &[
    "a", "abbr", "b", "br", "cite", "code", "del", "em", "i", "img", "ins", "kbd", "mark", "q",
    "s", "small", "strong", "sub", "sup", "u",
];

const HEADINGS: &[&str] = &["h1", "h2", "h3", "h4", "h5", "h6"];

/// Elements that only group blocks, or that stand outside the parent that
/// gives them a meaning. Inline content alone in one is a paragraph.
const CONTAINERS: &[&str] = &[
    "address",
    "article",
    "aside",
    "body",
    "center",
    "dd",
    "dialog",
    "div",
    "dt",
    "fieldset",
    "figcaption",
    "footer",
    "form",
    "header",
    "hgroup",
    "html",
    "legend",
    "li",
    "main",
    "p",
    "search",
    "section",
    "summary",
];

/// Elements that leave with everything in them.
const DROPPED: &[&str] = &[
    "annotation",
    "annotation-xml",
    "applet",
    "audio",
    "button",
    "canvas",
    "datalist",
    "embed",
    "head",
    "iframe",
    "meter",
    "nav",
    "noembed",
    "noframes",
    "noscript",
    "object",
    "optgroup",
    "option",
    "progress",
    "script",
    "select",
    "style",
    "template",
    "textarea",
    "title",
    "video",
    "xmp",
];

/// The elements of MathML that hold text.
const TOKENS: &[&str] = &["mi", "mn", "mo", "ms", "mtext"];

/// How a link that skips the navigation of a page begins.
const SKIP_LINKS: &[&str] = &[
    "salta al contenuto",
    "salta la navigazione",
    "skip navigation",
    "skip to content",
    "skip to main",
    "skip to the content",
    "vai al contenuto",
];

impl ReadOptions<'_> {
    /// An id or the fragment of a link as an XML name. Both sides of a link
    /// come through here, also when they stand in two documents, so they still
    /// meet: what XML does not allow is spelled out and never merely replaced.
    fn name(&self, raw: &str) -> Option<String> {
        let mut raw = percent_decode(raw.trim());
        clean(&mut raw, self.rules);
        let mut name = String::with_capacity(raw.len());
        for c in raw.chars() {
            let fits = if name.is_empty() {
                starts_name(c)
            } else {
                in_name(c)
            };
            if fits {
                name.push(c);
            } else {
                name.push_str(&format!("_x{:x}_", u32::from(c)));
            }
        }
        (!name.is_empty()).then_some(name)
    }

    fn target(&self, href: &str) -> Option<Target> {
        // Browsers ignore these inside an address, so `java\nscript:` is one.
        let mut href: String = href.trim().chars().filter(|c| !c.is_control()).collect();
        clean(&mut href, self.rules);
        if let Some(fragment) = href.strip_prefix('#') {
            return self.name(fragment).map(|id| Target::Place(Link::Here(id)));
        }
        if let Some(end) = href.find([':', '/', '?', '#']) {
            if href[end..].starts_with(':') {
                let scheme = href[..end].to_ascii_lowercase();
                return matches!(scheme.as_str(), "http" | "https" | "mailto")
                    .then(|| Target::Web(href.replace(' ', "%20")));
            }
        }
        let (rest, fragment) = match href.split_once('#') {
            Some((rest, fragment)) => (rest, self.name(fragment)),
            None => (href.as_str(), None),
        };
        let path = percent_decode(rest.split('?').next().unwrap_or_default());
        if path.starts_with('/') || path.contains('\\') {
            return None;
        }
        let (_, extension) = path.rsplit_once('.')?;
        if !DOC_EXTENSIONS
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
        {
            return None;
        }
        let folder = self.rel.rsplit_once('/').map_or("", |(f, _)| f);
        let mut parts: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
        for part in path.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop()?;
                }
                part => parts.push(part),
            }
        }
        let path = parts.join("/");
        Some(Target::Place(match fragment {
            Some(id) if path == self.rel => Link::Here(id),
            id => Link::There { path, id },
        }))
    }
}

/// `None` when the document has no such section as is asked for.
pub(crate) fn read(
    source: &str,
    options: &ReadOptions<'_>,
    pictures: &mut Pictures<'_>,
) -> Result<Option<Document>, Error> {
    let rules = options.rules;
    let (front_title, html) = if options.markdown {
        let (front, body) = parse_frontmatter(source);
        (front.title, Cow::Owned(render_fragment(body)))
    } else {
        (None, Cow::Borrowed(source))
    };
    let mut html = strip_kb_prompt(&html).map_err(|e| {
        Error::Refused(format!(
            "{}: its generation prompt cannot be removed safely, so it cannot go into a book ({e})",
            options.rel
        ))
    })?;
    // The person chose the section by the words the website shows, and a rule
    // may hide some of them.
    let mut before = None;
    if rules.is_some() {
        let shown = redact_text(&html, rules);
        if options.section.is_some() && shown != html {
            before = Some(Html::parse_document(&html));
        }
        html = shown;
    }
    let dom = Html::parse_document(&html);
    drop(html);

    let page = dom.root_element();
    let body = page
        .child_elements()
        .find(|el| el.value().name() == "body")
        .unwrap_or(page);
    // The part of the page the whole document would be.
    let root = if options.markdown {
        *body
    } else {
        content_root(*body)
    };
    let (only, headings) = match options.section {
        Some(section) => {
            let start = match &before {
                Some(before) => same_place(before, section, &dom),
                None => find_section(&dom, section),
            };
            let Some(start) = start else {
                return Ok(None);
            };
            // An element around the whole text stands for that text.
            let start = if root.ancestors().any(|node| node == start) {
                root
            } else {
                start
            };
            let above = kept(*page).take_while(|node| *node != start);
            let above = above.filter(|node| is_numbered(*node)).count();
            (Some(Range::from(start, *page, root, options)), above)
        }
        None => (None, 0),
    };
    drop(before);
    let head = page.child_elements().find(|el| el.value().name() == "head");
    let meta = |name: &str| {
        head?
            .child_elements()
            .map(|el| el.value())
            .filter(|el| {
                el.name() == "meta"
                    && el
                        .attr("name")
                        .is_some_and(|n| n.trim().eq_ignore_ascii_case(name))
            })
            .find_map(|el| one_line(el.attr("content")?, rules))
    };
    let file_title = match front_title {
        Some(title) => one_line(&title, rules),
        None => head.and_then(|head| {
            let title = head
                .child_elements()
                .find(|el| el.value().name() == "title")?;
            one_line(&title.text().collect::<String>(), rules)
        }),
    };
    let language = page
        .value()
        .attr("lang")
        .filter(|_| !options.markdown)
        .and_then(|lang| one_line(lang, rules));

    let mut walker = Walker {
        options,
        pictures,
        depth: 0,
        headings,
        in_link: false,
        in_item: false,
        in_pre: false,
        only,
        notes: Vec::new(),
    };
    let mut blocks = walker.document(*body, root);
    let mut notes = walker.notes;
    let in_part = options.section.is_some();
    if in_part {
        if blocks.is_empty() {
            return Ok(None);
        }
        raise_headings(&mut blocks);
    }

    let stopped = stop(&mut blocks, options.stop_before);
    let note_ids: HashSet<String> = notes
        .iter()
        .filter_map(|note| note.el()?.id.clone())
        .collect();
    if !note_ids.is_empty() {
        mark_noterefs(&mut blocks, &note_ids);
        mark_noterefs(&mut notes, &note_ids);
    }
    let prose = is_prose(&blocks);
    settle_breaks(&mut blocks, prose);

    let h1 = blocks
        .iter()
        .position(|block| block.tag() == "h1")
        .filter(|at| !options.split || is_title(&blocks[at + 1..]));
    let title = h1
        .and_then(|at| label(&blocks[at].el()?.kids, rules))
        .or(file_title)
        .or_else(|| {
            // The title of the document stands outside of the section.
            let mut elements = kept(*page).filter(|_| in_part);
            let h1 = elements.find(|node| level_of(*node) == Some(1))?;
            one_line(&text_of(h1), rules)
        })
        .or_else(|| readable(manifest::without_extension(last_name(options.rel)), rules));

    lift_places(&mut blocks);
    lift_places(&mut notes);
    let mut seen = HashMap::new();
    settle_ids(&mut blocks, &mut seen);
    settle_ids(&mut notes, &mut seen);

    let (mut sections, parts) = if options.split {
        if let Some(at) = h1 {
            let h1 = blocks.remove(at);
            hand_over_ids(h1, &mut blocks);
        }
        cut(blocks, rules)
    } else {
        let h1 = match h1 {
            Some(at) => blocks.remove(at),
            None => Node::El(El {
                kids: title.clone().map(Node::Text).into_iter().collect(),
                ..El::new("h1")
            }),
        };
        blocks.insert(0, h1);
        let whole = Section::new(title.clone(), blocks);
        (vec![whole], false)
    };

    let shares = share_notes(&sections, &notes, !stopped && !in_part);
    for (section, share) in sections.iter_mut().zip(shares) {
        section.words = words(&section.nodes);
        if !prose && !parts {
            // The level under the heading the section opens with.
            let under = match section.nodes.first().map(Node::tag) {
                Some("h1") => "h2",
                _ => "h3",
            };
            section.headings = contents(&section.nodes, under, rules);
        }
        section.nodes.extend(note_list(&share, &mut notes));
        if !options.note.is_empty() {
            section.nodes.insert(1, under_title(options.note));
        }
        mark_first(&mut section.nodes);
        collect_ids(&section.nodes, &mut section.ids);
    }

    Ok(Some(Document {
        title,
        author: meta("author"),
        language,
        description: meta("description").or_else(|| meta("kb-summary")),
        sections,
        prose,
    }))
}

impl Document {
    /// Gives a document without a title this one, also as its heading.
    pub(crate) fn call(&mut self, title: &str) {
        if self.title.is_some() {
            return;
        }
        self.title = Some(title.to_owned());
        if let Some(Node::El(h1)) = self.sections[0].nodes.first_mut() {
            if h1.tag == "h1" && h1.kids.is_empty() {
                h1.kids.push(Node::Text(title.to_owned()));
                self.sections[0].title = Some(title.to_owned());
            }
        }
    }

    /// Its text in pieces, without the code: what tells the language.
    pub(crate) fn texts(&self) -> Vec<&str> {
        fn collect<'n>(nodes: &'n [Node], out: &mut Vec<&'n str>) {
            for node in nodes {
                match node {
                    Node::Text(text) | Node::Alt(text) => out.push(text),
                    Node::El(el) if el.tag == "pre" => {}
                    Node::El(el) => collect(&el.kids, out),
                }
            }
        }
        let mut out = Vec::new();
        for section in &self.sections {
            collect(&section.nodes, &mut out);
        }
        out
    }
}

impl Section {
    fn new(title: Option<String>, nodes: Vec<Node>) -> Self {
        Self {
            title,
            part: None,
            headings: Vec::new(),
            words: 0,
            nodes,
            ids: HashSet::new(),
        }
    }

    /// Does an element with this id stand in the section?
    pub(crate) fn has_id(&self, id: &str) -> bool {
        self.ids.contains(id)
    }

    /// The content of `<body>`. `link` gives the address of a place in the
    /// book, or `None` when the book does not hold it: then only the text of
    /// the link stays.
    pub(crate) fn xhtml(&self, link: &dyn Fn(&Link) -> Option<String>) -> String {
        let mut out = String::new();
        for (n, node) in self.nodes.iter().enumerate() {
            if n > 0 {
                out.push('\n');
            }
            write(std::slice::from_ref(node), link, &mut out);
        }
        out
    }
}

impl Node {
    fn el(&self) -> Option<&El> {
        match self {
            Node::El(el) => Some(el),
            _ => None,
        }
    }

    /// Empty for text.
    fn tag(&self) -> &'static str {
        self.el().map_or("", |el| el.tag)
    }

    fn is_block(&self) -> bool {
        self.el().is_some_and(El::is_block)
    }
}

impl El {
    fn new(tag: &'static str) -> Self {
        Self {
            tag,
            ..Self::default()
        }
    }

    fn is_block(&self) -> bool {
        !INLINE.contains(&self.tag)
    }

    fn is_heading(&self) -> bool {
        HEADINGS.contains(&self.tag)
    }

    fn is_break(&self) -> bool {
        self.tag == "hr" || self.class == Some("break")
    }

    fn is_noteref(&self) -> bool {
        self.attrs
            .iter()
            .any(|(name, value)| *name == "epub:type" && value == "noteref")
    }

    /// The element with its content. A place marked at the very beginning of
    /// the content becomes the id of the element.
    fn fill(mut self, mut kids: Vec<Node>) -> Self {
        if self.id.is_none() {
            if let Some(Node::El(first)) = kids.first_mut() {
                if first.tag == "a" && first.link.is_none() && first.kids.is_empty() {
                    self.id = first.id.take();
                    kids.remove(0);
                }
            }
        }
        self.kids = kids;
        self
    }

    /// One more id that has to lead here, from an element around this one. The
    /// id a heading got from its text makes way for one its author wrote; an
    /// id there is no attribute for is marked inside.
    fn take_id(&mut self, id: String) {
        let minted = self.is_heading()
            && self
                .id
                .as_deref()
                .is_some_and(|old| old.starts_with(HEADING_ID_PREFIX));
        let id = match self.id.take() {
            None => {
                self.id = Some(id);
                return;
            }
            Some(old) if minted => {
                self.id = Some(id);
                old
            }
            Some(old) => {
                self.id = Some(old);
                id
            }
        };
        match self.kids.first_mut() {
            Some(Node::El(el)) if el.is_block() => el.take_id(id),
            _ if self.tag == "hr" => {}
            _ => self.kids.insert(0, place(id)),
        }
    }

    /// The same inline element around other content. The id goes to the first
    /// piece.
    fn piece(&mut self, kids: Vec<Node>) -> Node {
        Node::El(El {
            tag: self.tag,
            id: self.id.take(),
            class: self.class,
            attrs: self.attrs.clone(),
            link: self.link.clone(),
            kids,
        })
    }
}

/// A place that links lead to, without anything to see.
fn place(id: String) -> Node {
    Node::El(El {
        id: Some(id),
        ..El::new("a")
    })
}

// The parsed page.

/// A node of the parsed page: scraper's own `NodeRef`, whose crate is not a
/// dependency of this one.
type Dom<'a> = <ElementRef<'a> as Deref>::Target;

fn dropped(el: &Element) -> bool {
    let name = el.name();
    DROPPED.contains(&name)
        || (name == "input"
            && !el
                .attr("type")
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("checkbox")))
        || el.attr("hidden").is_some()
        || el
            .attr("aria-hidden")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
}

/// Everything under `root` in reading order, without what [`dropped`] names.
/// No recursion.
fn kept<'a>(root: Dom<'a>) -> impl Iterator<Item = Dom<'a>> + 'a {
    let mut next = root.first_child();
    std::iter::from_fn(move || {
        while let Some(node) = next {
            let skip = node.value().as_element().is_some_and(dropped);
            let inside = if skip { None } else { node.first_child() };
            next = inside.or_else(|| after(node, root));
            if !skip {
                return Some(node);
            }
        }
        None
    })
}

/// The first node behind `node` and all it holds, inside `root`.
fn after<'a>(mut node: Dom<'a>, root: Dom<'a>) -> Option<Dom<'a>> {
    while node != root {
        if let Some(next) = node.next_sibling() {
            return Some(next);
        }
        node = node.parent()?;
    }
    None
}

/// `h2` is 2; `None` for what is no heading.
fn level_of(node: Dom<'_>) -> Option<usize> {
    let name = node.value().as_element()?.name();
    HEADINGS
        .iter()
        .position(|tag| *tag == name)
        .map(|at| at + 1)
}

/// Does the website count this among the headings it gives an id?
fn is_numbered(node: Dom<'_>) -> bool {
    level_of(node).is_some_and(|level| level <= 3) && !text_of(node).trim().is_empty()
}

fn text_of(node: Dom<'_>) -> String {
    node.descendants()
        .filter_map(|inside| Some(&**inside.value().as_text()?))
        .collect()
}

/// The element a section begins with.
fn find_section<'a>(dom: &'a Html, section: &crate::Section) -> Option<Dom<'a>> {
    let page = *dom.root_element();
    match section {
        crate::Section::Id(id) => {
            let named = kept(page).find(|node| {
                node.value().as_element().is_some_and(|el| {
                    el.attr("id") == Some(id) || el.attr("data-kb-id") == Some(id)
                })
            });
            // The website gives an id to the headings that have none.
            named.or_else(|| {
                let headings = kept(page).filter(|node| is_numbered(*node));
                let mut numbered = headings.enumerate();
                let found = numbered.find(|(n, node)| heading_id(&text_of(*node), *n) == *id);
                found.map(|(_, node)| node)
            })
        }
        crate::Section::Heading(path) => {
            // What kb itself takes this path for, also after a small change of
            // the words.
            let anchor = Anchor::Chapter { path: path.clone() };
            let words = match fuzzy_resolve_anchor_in(dom, &anchor) {
                Resolution::Exact(words) | Resolution::Fuzzy(words, _) => plain(&words),
                Resolution::Stale => return None,
            };
            let above: Vec<String> = path.split(" > ").map(plain).collect();
            let above = &above[..above.len() - 1];
            // Several can be called the same: the one with most of the right
            // headings above it, and then with the fewest others.
            let mut open: Vec<(usize, String)> = Vec::new();
            let mut best: Option<((usize, Reverse<usize>), Dom<'a>)> = None;
            for node in kept(page) {
                let Some(level) = level_of(node) else {
                    continue;
                };
                open.retain(|(over, _)| *over < level);
                let text = plain(&text_of(node));
                if text == words {
                    let right = open.iter().filter(|(_, text)| above.contains(text)).count();
                    let rank = (right, Reverse(open.len()));
                    if best.as_ref().is_none_or(|(most, _)| rank > *most) {
                        best = Some((rank, node));
                    }
                }
                open.push((level, text));
            }
            best.map(|(_, node)| node)
        }
    }
}

/// The words alone: kb puts a space between the pieces of a heading, and an
/// author may break its line.
fn plain(text: &str) -> String {
    text.split_whitespace().collect()
}

/// The element of `after` that stands where the section begins in `before`,
/// the same page without the rules. When they took elements away too, no place
/// is the same, and what is left has to be found by itself.
fn same_place<'a>(before: &Html, section: &crate::Section, after: &'a Html) -> Option<Dom<'a>> {
    fn all(dom: &Html) -> impl Iterator<Item = Dom<'_>> {
        let nodes = dom.root_element().descendants();
        nodes.filter(|node| node.value().is_element())
    }
    if all(before).count() != all(after).count() {
        return find_section(after, section);
    }
    let start = find_section(before, section)?.id();
    let at = all(before).position(|node| node.id() == start)?;
    all(after).nth(at)
}

/// The part of a page that is wanted.
struct Range {
    inside: HashSet<NodeId>,
    /// The elements around it, which only lead there.
    around: HashSet<NodeId>,
}

impl Range {
    /// A heading goes on up to the next one of its level or a higher one; any
    /// other element is all it holds. This is how a reading list counts the
    /// words of a section. It ends where `root`, the text of the page, does.
    /// Footnotes stand elsewhere: those the section refers to belong to it.
    fn from<'a>(start: Dom<'a>, page: Dom<'a>, root: Dom<'a>, options: &ReadOptions<'_>) -> Self {
        let mut range = Self {
            inside: HashSet::new(),
            around: HashSet::new(),
        };
        range.around.insert(root.id());
        range.around.extend(root.ancestors().map(|node| node.id()));
        // A heading can stand in front of the text, in the header of the page.
        // Then what frames it there is its own as well.
        let mut frame = None;
        for node in std::iter::once(start).chain(start.ancestors()) {
            if range.around.contains(&node.id()) {
                break;
            }
            frame = Some(node);
        }
        let mut text: HashSet<NodeId> = root.descendants().map(|node| node.id()).collect();
        if let Some(frame) = frame {
            text.extend(frame.descendants().map(|node| node.id()));
        }
        let text: Vec<Dom<'a>> = kept(page)
            .filter(|node| text.contains(&node.id()))
            .collect();

        match level_of(start) {
            Some(level) => {
                range.inside.insert(start.id());
                let below = text.iter().skip_while(|node| **node != start).skip(1);
                let below = below.take_while(|node| level_of(**node).is_none_or(|l| l > level));
                range.inside.extend(below.map(|node| node.id()));
            }
            None => range.add(start),
        }
        range.around.extend(start.ancestors().map(|node| node.id()));
        range.refer(start, &text, options);
        range
    }

    /// Of the footnotes in `text`, leaves only those that the section, or one
    /// of these notes, refers to.
    fn refer<'a>(&mut self, start: Dom<'a>, text: &[Dom<'a>], options: &ReadOptions<'_>) {
        let mut notes: HashMap<String, Dom<'a>> = HashMap::new();
        for node in text.iter().copied() {
            let Some(list) = notes_in(node) else {
                continue;
            };
            // The section can be one of the notes itself.
            if node == start || start.ancestors().any(|around| around == node) {
                continue;
            }
            for inside in node.descendants() {
                self.inside.remove(&inside.id());
            }
            self.inside.extend([node.id(), list.id()]);
            self.around.extend(node.ancestors().map(|node| node.id()));
            for (note, el) in elements(list) {
                if let Some(name) = el.attr("id").and_then(|id| options.name(id)) {
                    notes.entry(name).or_insert(note);
                }
            }
        }
        if notes.is_empty() {
            return;
        }
        let leads_to = |node: Dom<'_>| {
            let el = node.value().as_element().filter(|el| el.name() == "a")?;
            match options.target(el.attr("href")?) {
                Some(Target::Place(Link::Here(id))) => Some(id),
                _ => None,
            }
        };
        let mut links: Vec<String> = text
            .iter()
            .filter(|node| self.inside.contains(&node.id()))
            .filter_map(|node| leads_to(*node))
            .collect();
        while let Some(link) = links.pop() {
            if let Some(note) = notes.remove(&link) {
                self.add(note);
                links.extend(kept(note).filter_map(leads_to));
            }
        }
    }

    fn add(&mut self, node: Dom<'_>) {
        self.inside.extend(node.descendants().map(|node| node.id()));
    }
}

/// The list in a section that is nothing but a list of footnotes, as Markdown
/// makes it.
fn notes_in(node: Dom<'_>) -> Option<Dom<'_>> {
    let el = node.value().as_element()?;
    if !el.has_class("footnotes", CaseSensitivity::CaseSensitive) {
        return None;
    }
    let mut list = None;
    for (child, el) in elements(node) {
        match el.name() {
            "hr" => {}
            "ol" if list.is_none() => list = Some(child),
            _ => return None,
        }
    }
    list.filter(|list| elements(*list).all(|(_, el)| el.name() == "li" && el.attr("id").is_some()))
}

/// The child elements of `node`, without what [`dropped`] names.
fn elements<'a>(node: Dom<'a>) -> impl Iterator<Item = (Dom<'a>, &'a Element)> + 'a {
    node.children().filter_map(|child| {
        let el = child.value().as_element().filter(|el| !dropped(el))?;
        Some((child, el))
    })
}

/// Links that serve the page and not the text: over the navigation, or from a
/// heading to itself.
fn serves_the_page(node: Dom<'_>, el: &Element) -> bool {
    let marked = el.classes().any(|class| {
        let class = class.to_ascii_lowercase();
        class == "salta-contenuto"
            || class == "skip"
            || class == "skiplink"
            || class.starts_with("skip-")
    });
    if marked {
        return true;
    }
    if !el
        .attr("href")
        .is_some_and(|href| href.trim_start().starts_with('#'))
    {
        return false;
    }
    let text: String = kept(node)
        .filter_map(|inside| Some(&**inside.value().as_text()?))
        .collect();
    let text = text.trim().to_lowercase();
    matches!(text.as_str(), "#" | "\u{b6}" | "\u{a7}")
        || SKIP_LINKS.iter().any(|link| text.starts_with(link))
}

/// An `<svg>` of the page as an XML document. The serialiser of the HTML
/// parser writes `&nbsp;`, which XML does not know. The outbound rules come
/// later, for all drawings in one place.
fn svg_source(svg: Dom<'_>) -> String {
    let mut out = String::new();
    let mut at = svg;
    loop {
        if open_svg(at, at == svg, &mut out) {
            if let Some(child) = at.first_child() {
                at = child;
                continue;
            }
            close_svg(at, &mut out);
        }
        while at != svg {
            if let Some(next) = at.next_sibling() {
                at = next;
                break;
            }
            let Some(parent) = at.parent() else {
                return out;
            };
            at = parent;
            close_svg(at, &mut out);
        }
        if at == svg {
            return out;
        }
    }
}

/// Writes a text, or the opening tag of an element. `true` when the content of
/// the element and its closing tag have to follow.
fn open_svg(node: Dom<'_>, root: bool, out: &mut String) -> bool {
    let el = match node.value() {
        DomNode::Text(text) => {
            let mut text = text.to_string();
            clean(&mut text, None);
            escape(&text, out);
            return false;
        }
        DomNode::Element(el) => el,
        _ => return false,
    };
    // Names with a colon belong to drawing programs. Their namespace is lost
    // in an HTML page, and XML refuses a prefix nobody declared.
    if !is_xml_name(el.name()) || matches!(el.name(), "script" | "template") {
        return false;
    }
    out.push('<');
    out.push_str(el.name());
    if root {
        attribute("xmlns", "http://www.w3.org/2000/svg", out);
        attribute("xmlns:xlink", "http://www.w3.org/1999/xlink", out);
    }
    for (name, value) in el.attrs.iter() {
        let local: &str = &name.local;
        let prefix = name.prefix.as_deref().unwrap_or_default();
        if local == "xmlns" || !is_xml_name(local) {
            continue;
        }
        let mut value = value.to_string();
        clean(&mut value, None);
        match prefix {
            "" => attribute(local, &value, out),
            "xlink" | "xml" => attribute(&format!("{prefix}:{local}"), &value, out),
            _ => {}
        }
    }
    out.push('>');
    true
}

fn close_svg(node: Dom<'_>, out: &mut String) {
    if let Some(el) = node.value().as_element() {
        out.push_str("</");
        out.push_str(el.name());
        out.push('>');
    }
}

// From the page to the tree.

/// About the characters that a line of a table holds on a reading device. A
/// table that needs more runs over the edge of the page there, and what is
/// beyond the edge cannot be reached.
const TABLE_WIDTH: usize = 56;

/// Which runs of inline content between blocks become paragraphs.
#[derive(Clone, Copy)]
enum Wrap {
    Always,
    Never,
    /// All but a run of nothing but pictures.
    Text,
}

struct Walker<'a, 'p> {
    options: &'a ReadOptions<'a>,
    pictures: &'a mut Pictures<'p>,
    depth: usize,
    /// h1 to h3 so far, as the website counts them for their ids.
    headings: usize,
    in_link: bool,
    in_item: bool,
    in_pre: bool,
    /// Everything, or this part of the page.
    only: Option<Range>,
    /// The `li` of every list of footnotes.
    notes: Vec<Node>,
}

impl Walker<'_, '_> {
    /// The blocks of the document whose `<body>` this is; its text stands in
    /// `root`.
    fn document(&mut self, body: Dom<'_>, root: Dom<'_>) -> Vec<Node> {
        if self.only.is_some() {
            let kids = self.children(body);
            let mut blocks = self.flow(kids, Wrap::Always);
            blocks.retain(Node::is_block);
            return blocks;
        }
        let mut blocks = Vec::new();
        if let Some(el) = root.value().as_element() {
            self.container(root, el, &mut blocks);
        }
        if root != body && !blocks.iter().any(|block| block.tag() == "h1") {
            for (node, el) in kept(body).filter_map(|n| Some((n, n.value().as_element()?))) {
                if el.name() != "h1" || node.ancestors().any(|a| a == root) {
                    continue;
                }
                let mut h1 = Vec::new();
                self.node(node, &mut h1);
                h1.retain(Node::is_block);
                if !h1.is_empty() {
                    blocks.splice(0..0, h1);
                    break;
                }
            }
        }
        blocks.retain(Node::is_block);
        blocks
    }

    fn children(&mut self, node: Dom<'_>) -> Vec<Node> {
        let mut out = Vec::new();
        for child in node.children() {
            self.node(child, &mut out);
        }
        out
    }

    /// Adds what `node` is in the book to `out`, which can hold blocks and
    /// inline content side by side until [`Self::flow`] sorts them.
    fn node(&mut self, node: Dom<'_>, out: &mut Vec<Node>) {
        if let Some(only) = &self.only {
            if !only.inside.contains(&node.id()) {
                if only.around.contains(&node.id()) && self.depth < MAX_DEPTH {
                    self.depth += 1;
                    append(out, self.children(node));
                    self.depth -= 1;
                }
                return;
            }
        }
        match node.value() {
            DomNode::Text(text) => push_text(out, text),
            DomNode::Element(el) if !dropped(el) => {
                if self.depth == MAX_DEPTH {
                    for inside in kept(node) {
                        if let DomNode::Text(text) = inside.value() {
                            push_text(out, " ");
                            push_text(out, text);
                        }
                    }
                    push_text(out, " ");
                    return;
                }
                self.depth += 1;
                self.element(node, el, out);
                self.depth -= 1;
            }
            _ => {}
        }
    }

    fn element(&mut self, node: Dom<'_>, el: &Element, out: &mut Vec<Node>) {
        let name = el.name();
        match name {
            "br" => return out.push(Node::El(El::new("br"))),
            "img" => return self.image(el, out),
            "a" => return self.link(node, el, out),
            "math" => return self.math(node, el, out),
            _ => {}
        }
        if let Some(tag) = INLINE.iter().find(|tag| **tag == name) {
            let shell = El {
                id: self.id(el),
                ..El::new(tag)
            };
            return self.inline(shell, node, out);
        }
        match name {
            "svg" => self.drawing(node, el, out),
            "input" if self.in_item => {
                let done = el.attr("checked").is_some();
                push_text(out, if done { "\u{2611} " } else { "\u{2610} " });
            }
            "input" => {}
            _ if self.in_pre => {
                self.unwrapped(node, el, out);
                if matches!(name, "div" | "p" | "li" | "tr") {
                    push_text(out, "\n");
                }
            }
            "hr" => out.push(Node::El(El {
                id: self.id(el),
                ..El::new("hr")
            })),
            "pre" => self.pre(node, el, out),
            "blockquote" => {
                let kids = self.children(node);
                let kids = self.flow(kids, Wrap::Always);
                self.close("blockquote", el, kids, out);
            }
            "ul" => self.list("ul", node, el, out),
            "ol" => self.list("ol", node, el, out),
            "dl" => self.definitions(node, el, out),
            "table" => self.table(node, el, out),
            "figure" => self.figure(node, el, out),
            "details" => self.details(node, el, out),
            _ if CONTAINERS.contains(&name) => self.container(node, el, out),
            _ => match HEADINGS.iter().find(|tag| **tag == name) {
                Some(tag) => self.heading(tag, node, el, out),
                None => self.unwrapped(node, el, out),
            },
        }
    }

    /// A formula as a line of text. One that is there only as TeX is shown as
    /// that.
    fn math(&mut self, node: Dom<'_>, el: &Element, out: &mut Vec<Node>) {
        let mut kids = Vec::new();
        self.formula(node, &mut kids);
        if is_blank(&kids) {
            let source = node.descendants().find(|inside| {
                inside.value().as_element().is_some_and(|el| {
                    let kind = el.attr("encoding").unwrap_or_default();
                    el.name() == "annotation" && kind.to_ascii_lowercase().contains("tex")
                })
            });
            let source: String = source
                .into_iter()
                .flat_map(|source| source.descendants())
                .filter_map(|inside| Some(&**inside.value().as_text()?))
                .collect();
            if source.trim().is_empty() {
                return;
            }
            kids = vec![Node::El(El {
                kids: vec![Node::Text(source.trim().to_owned())],
                ..El::new("code")
            })];
        }
        if let Some(id) = self.id(el) {
            lead_to(&mut kids, id);
        }
        append(out, kids);
    }

    /// An element of MathML. The place of a number says what it is worth, so
    /// powers, indices and fractions keep theirs; of the rest, the text in
    /// order.
    fn formula(&mut self, node: Dom<'_>, out: &mut Vec<Node>) {
        let Some(el) = node.value().as_element().filter(|el| !dropped(el)) else {
            return;
        };
        if self.depth == MAX_DEPTH {
            return self.node(node, out);
        }
        self.depth += 1;
        // White space between the elements is none of the formula.
        let parts: Vec<Dom<'_>> = elements(node).map(|(part, _)| part).collect();
        let lines: &[&'static str] = match el.name() {
            "msub" | "munder" => &["sub"],
            "msup" | "mover" => &["sup"],
            "msubsup" | "munderover" => &["sub", "sup"],
            _ => &[],
        };
        match el.name() {
            name if TOKENS.contains(&name) => {
                let text: String = kept(node)
                    .filter_map(|inside| Some(&**inside.value().as_text()?))
                    .collect();
                for c in text.trim_matches(|c: char| c.is_ascii_whitespace()).chars() {
                    match c {
                        // Between a function and what it is applied to.
                        '\u{2061}' => push_text(out, " "),
                        // Other signs that are there but not seen.
                        '\u{2062}'..='\u{2064}' => {}
                        c => push_text(out, c.encode_utf8(&mut [0; 4])),
                    }
                }
            }
            "mspace" => {
                let width = el.attr("width").unwrap_or_default();
                if !width.trim_start().starts_with('-') {
                    push_text(out, " ");
                }
            }
            "mphantom" => {}
            "mfrac" => {
                // Without a line it is no fraction: one of `n` over `k`.
                let bare = el
                    .attr("linethickness")
                    .is_some_and(|line| line.trim_start().starts_with('0'));
                for (at, part) in parts.iter().enumerate() {
                    if at > 0 {
                        push_text(out, if bare { ", " } else { "/" });
                    }
                    self.bracketed(std::slice::from_ref(part), out);
                }
            }
            "msqrt" => {
                push_text(out, "\u{221a}");
                self.bracketed(&parts, out);
            }
            "mroot" => {
                if let [under, index] = parts[..] {
                    self.script("sup", index, out);
                    push_text(out, "\u{221a}");
                    self.bracketed(&[under], out);
                }
            }
            "mtable" | "mtr" => {
                let between = if el.name() == "mtr" { " " } else { "; " };
                for (at, part) in parts.into_iter().enumerate() {
                    if at > 0 {
                        push_text(out, between);
                    }
                    self.formula(part, out);
                }
            }
            _ if !lines.is_empty() => {
                let mut parts = parts.into_iter();
                if let Some(base) = parts.next() {
                    self.formula(base, out);
                }
                for (part, tag) in parts.zip(lines) {
                    self.script(tag, part, out);
                }
            }
            _ => {
                for part in parts {
                    self.formula(part, out);
                }
            }
        }
        self.depth -= 1;
    }

    fn script(&mut self, tag: &'static str, part: Dom<'_>, out: &mut Vec<Node>) {
        let mut kids = Vec::new();
        self.formula(part, &mut kids);
        if !is_blank(&kids) {
            out.push(Node::El(El {
                kids,
                ..El::new(tag)
            }));
        }
    }

    /// A part of a fraction or a root, in brackets where it is more than one
    /// number, letter or word.
    fn bracketed(&mut self, parts: &[Dom<'_>], out: &mut Vec<Node>) {
        let single = matches!(parts, [part] if is_token(*part));
        if !single {
            push_text(out, "(");
        }
        for part in parts {
            self.formula(*part, out);
        }
        if !single {
            push_text(out, ")");
        }
    }

    /// The id of an element, as [`ReadOptions::name`] makes it.
    fn id(&self, el: &Element) -> Option<String> {
        self.options.name(el.attr("id")?)
    }

    /// An element without a tag of its own in the book: only its content.
    fn unwrapped(&mut self, node: Dom<'_>, el: &Element, out: &mut Vec<Node>) {
        let Some(id) = self.id(el) else {
            for child in node.children() {
                self.node(child, out);
            }
            return;
        };
        let mut kids = self.children(node);
        lead_to(&mut kids, id);
        append(out, kids);
    }

    fn container(&mut self, node: Dom<'_>, el: &Element, out: &mut Vec<Node>) {
        if el.has_class("kb-callout", CaseSensitivity::CaseSensitive) {
            return self.callout(node, el, out);
        }
        if self.footnotes(node) {
            return;
        }
        let kids = self.children(node);
        self.release(el, kids, out);
    }

    /// The content of a container as blocks, its id on the first of them.
    fn release(&mut self, el: &Element, kids: Vec<Node>, out: &mut Vec<Node>) {
        let mut kids = self.flow(kids, Wrap::Always);
        if let Some(id) = self.id(el) {
            lead_to(&mut kids, id);
        }
        out.extend(kids);
    }

    /// Adds the block `tag` around `kids`. Nothing to see in it: only the
    /// places links lead to stay, and the next block takes them.
    fn close(&self, tag: &'static str, el: &Element, kids: Vec<Node>, out: &mut Vec<Node>) {
        let block = El {
            id: self.id(el),
            ..El::new(tag)
        };
        close(block, kids, out);
    }

    /// Mixed content as blocks: every run of inline content is tidied and,
    /// where `wrap` says so, made a paragraph.
    fn flow(&self, kids: Vec<Node>, wrap: Wrap) -> Vec<Node> {
        let mut out = Vec::with_capacity(kids.len());
        let mut run = Vec::new();
        // Of places without content, for the block that follows.
        let mut ids = Vec::new();
        for kid in kids {
            match kid {
                Node::El(mut el) if el.is_block() => {
                    self.end_run(&mut run, wrap, &mut ids, &mut out);
                    for id in ids.drain(..).rev() {
                        el.take_id(id);
                    }
                    out.push(Node::El(el));
                }
                kid => run.push(kid),
            }
        }
        self.end_run(&mut run, wrap, &mut ids, &mut out);
        match out.iter_mut().rev().find(|node| node.is_block()) {
            Some(Node::El(last)) => ids.into_iter().for_each(|id| last.take_id(id)),
            _ => out.extend(ids.into_iter().map(place)),
        }
        out
    }

    fn end_run(&self, run: &mut Vec<Node>, wrap: Wrap, ids: &mut Vec<String>, out: &mut Vec<Node>) {
        if run.is_empty() {
            return;
        }
        let mut run = std::mem::take(run);
        self.tidy(&mut run);
        if is_blank(&run) {
            take_ids(&mut run, ids);
            return;
        }
        let bare = match wrap {
            Wrap::Always => false,
            Wrap::Never => true,
            Wrap::Text => only_pictures(&run),
        };
        if bare {
            out.extend(ids.drain(..).map(place));
            out.extend(run);
        } else {
            let mut p = paragraph(run);
            for id in ids.drain(..).rev() {
                p.take_id(id);
            }
            out.push(Node::El(p));
        }
    }

    /// White space as a browser shows it, and the redaction rules once more:
    /// the entities are decoded now, and a comment or a `span` no longer
    /// stands in the middle of a word.
    fn tidy(&self, nodes: &mut Vec<Node>) {
        self.squeeze(nodes, &mut true);
        clean_across(nodes, self.options.rules);
        trim_end(nodes);
    }

    /// `space`: the text so far ends with one, or there is none yet.
    fn squeeze(&self, nodes: &mut Vec<Node>, space: &mut bool) {
        nodes.retain_mut(|node| match node {
            Node::Text(text) => {
                collapse(text, space);
                clean(text, self.options.rules);
                !text.is_empty()
            }
            Node::Alt(_) => {
                *space = false;
                true
            }
            Node::El(el) => match el.tag {
                "br" => {
                    *space = true;
                    true
                }
                "img" => {
                    *space = false;
                    true
                }
                _ => {
                    self.squeeze(&mut el.kids, space);
                    !el.kids.is_empty() || el.id.is_some()
                }
            },
        });
    }

    /// The content of an element that can hold no blocks.
    fn line(&mut self, node: Dom<'_>) -> Vec<Node> {
        let mut line = Vec::new();
        level(self.children(node), &mut line);
        self.tidy(&mut line);
        line
    }

    /// The content of an element that can hold blocks but needs none: a cell,
    /// a list item. A list inside does not make a paragraph of the text above
    /// it.
    fn inner(&mut self, node: Dom<'_>) -> Vec<Node> {
        let kids = self.children(node);
        let loose = kids
            .iter()
            .any(|kid| kid.is_block() && !matches!(kid.tag(), "ul" | "ol"));
        self.flow(kids, if loose { Wrap::Always } else { Wrap::Never })
    }

    fn inline(&mut self, mut shell: El, node: Dom<'_>, out: &mut Vec<Node>) {
        let kids = self.children(node);
        if kids.iter().any(Node::is_block) {
            spread(shell, kids, out);
        } else if kids.is_empty() {
            out.extend(shell.id.map(place));
        } else {
            shell.kids = kids;
            out.push(Node::El(shell));
        }
    }

    fn link(&mut self, node: Dom<'_>, el: &Element, out: &mut Vec<Node>) {
        if serves_the_page(node, el) {
            return;
        }
        let id = self
            .id(el)
            .or_else(|| self.options.name(el.attr("name").unwrap_or_default()));
        let target = match el.attr("href") {
            Some(href) if !self.in_link => self.options.target(href),
            _ => None,
        };
        if target.is_none() {
            let mut kids = self.children(node);
            if let Some(id) = id {
                lead_to(&mut kids, id);
            }
            return append(out, kids);
        }
        let shell = El {
            id,
            link: target,
            ..El::new("a")
        };
        self.in_link = true;
        self.inline(shell, node, out);
        self.in_link = false;
    }

    fn image(&mut self, el: &Element, out: &mut Vec<Node>) {
        let href = el
            .attr("src")
            .map(str::trim)
            .filter(|src| !src.is_empty())
            .and_then(|src| self.pictures.of_src(self.options.rel, src));
        let alt = one_line(el.attr("alt").unwrap_or_default(), self.options.rules);
        self.picture(href, alt, el, out);
    }

    fn drawing(&mut self, node: Dom<'_>, el: &Element, out: &mut Vec<Node>) {
        let rules = self.options.rules;
        let href = self.pictures.of_svg(&svg_source(node));
        let title = node
            .children()
            .find(|child| {
                child
                    .value()
                    .as_element()
                    .is_some_and(|c| c.name() == "title")
            })
            .and_then(|title| {
                let text: String = kept(title)
                    .filter_map(|inside| Some(&**inside.value().as_text()?))
                    .collect();
                one_line(&text, rules)
            });
        let alt = title.or_else(|| one_line(el.attr("aria-label")?, rules));
        self.picture(href, alt, el, out);
    }

    fn picture(
        &self,
        href: Option<String>,
        alt: Option<String>,
        el: &Element,
        out: &mut Vec<Node>,
    ) {
        let id = self.id(el);
        match href {
            Some(href) => out.push(Node::El(El {
                id,
                attrs: vec![("src", href), ("alt", alt.unwrap_or_default())],
                ..El::new("img")
            })),
            None => {
                out.extend(id.map(place));
                out.extend(alt.map(Node::Alt));
            }
        }
    }

    fn heading(&mut self, tag: &'static str, node: Dom<'_>, el: &Element, out: &mut Vec<Node>) {
        let kids = self.line(node);
        let mut minted = None;
        if matches!(tag, "h1" | "h2" | "h3") {
            // The website names a heading by all the text in it.
            let mut text: String = node
                .descendants()
                .filter_map(|inside| Some(&**inside.value().as_text()?))
                .collect();
            clean(&mut text, self.options.rules);
            if !text.trim().is_empty() {
                minted = Some(heading_id(&text, self.headings));
                self.headings += 1;
            }
        }
        let block = El {
            id: self.id(el).or(minted),
            ..El::new(tag)
        };
        close(block, kids, out);
    }

    fn pre(&mut self, node: Dom<'_>, el: &Element, out: &mut Vec<Node>) {
        self.in_pre = true;
        let mut kids = self.children(node);
        self.in_pre = false;
        clean_all(&mut kids, self.options.rules);
        clean_across(&mut kids, self.options.rules);
        trim_end(&mut kids);
        self.close("pre", el, kids, out);
    }

    fn list(&mut self, tag: &'static str, node: Dom<'_>, el: &Element, out: &mut Vec<Node>) {
        let mut items: Vec<Node> = Vec::new();
        let mut written = 0;
        for child in node.children() {
            match child.value().as_element() {
                Some(li) if li.name() == "li" && !dropped(li) => {
                    written += 1;
                    self.item(child, li, &mut items);
                }
                _ => {
                    // A list right inside a list belongs to the item above it.
                    let mut stray = Vec::new();
                    self.node(child, &mut stray);
                    let stray = self.flow(stray, Wrap::Always);
                    if is_blank(&stray) {
                        continue;
                    }
                    match items.last_mut() {
                        Some(Node::El(item)) => item.kids.extend(stray),
                        _ => items.push(Node::El(El::new("li").fill(stray))),
                    }
                }
            }
        }
        let alone = items.is_empty() && written == 1 && tag == "ul" && self.depth == 1;
        if alone && self.options.markdown {
            // An asterisk alone on its line: a scene break to its author, an
            // empty list to Markdown.
            out.push(Node::El(El {
                class: Some("break"),
                kids: vec![Node::Text("*".to_owned())],
                ..El::new("p")
            }));
            return;
        }
        let mut block = El {
            id: self.id(el),
            ..El::new(tag)
        };
        let start = el
            .attr("start")
            .and_then(|start| start.trim().parse::<i32>().ok())
            .filter(|start| *start != 1 && tag == "ol");
        block
            .attrs
            .extend(start.map(|start| ("start", start.to_string())));
        close(block, items, out);
    }

    fn item(&mut self, node: Dom<'_>, el: &Element, items: &mut Vec<Node>) {
        let outer = std::mem::replace(&mut self.in_item, true);
        let kids = self.inner(node);
        self.in_item = outer;
        if !is_blank(&kids) {
            self.close("li", el, kids, items);
        }
    }

    fn definitions(&mut self, node: Dom<'_>, el: &Element, out: &mut Vec<Node>) {
        let mut items = Vec::new();
        for child in node.children() {
            match child.value().as_element() {
                // The one element HTML allows between a dl and its terms.
                Some(group) if group.name() == "div" && !dropped(group) => {
                    for child in child.children() {
                        self.definition(child, &mut items);
                    }
                }
                _ => self.definition(child, &mut items),
            }
        }
        self.close("dl", el, items, out);
    }

    fn definition(&mut self, node: Dom<'_>, items: &mut Vec<Node>) {
        match node.value().as_element() {
            Some(el) if el.name() == "dt" && !dropped(el) => {
                let kids = self.line(node);
                self.close("dt", el, kids, items);
            }
            Some(el) if el.name() == "dd" && !dropped(el) => {
                let kids = self.inner(node);
                self.close("dd", el, kids, items);
            }
            _ => {
                let mut stray = Vec::new();
                self.node(node, &mut stray);
                let stray = self.flow(stray, Wrap::Always);
                if !is_blank(&stray) {
                    items.push(Node::El(El::new("dd").fill(stray)));
                }
            }
        }
    }

    fn table(&mut self, node: Dom<'_>, el: &Element, out: &mut Vec<Node>) {
        let mut groups = Vec::new();
        for (child, part) in elements(node) {
            let (rank, group) = match part.name() {
                "caption" => (0, El::new("caption").fill(self.line(child))),
                "thead" => (1, El::new("thead").fill(self.rows(child))),
                "tbody" => (2, El::new("tbody").fill(self.rows(child))),
                "tfoot" => (3, El::new("tfoot").fill(self.rows(child))),
                _ => continue,
            };
            if !group.kids.is_empty() {
                groups.push((rank, group));
            }
        }
        // An old page writes its tfoot before the tbody.
        groups.sort_by_key(|(rank, _)| *rank);
        let groups: Vec<El> = groups.into_iter().map(|(_, group)| group).collect();
        if let Some(columns) = columns_of_wide(&groups) {
            out.extend(self.id(el).map(place));
            rows_apart(groups, &columns, out);
            return;
        }
        let kids = groups.into_iter().map(Node::El).collect();
        self.close("table", el, kids, out);
    }

    fn rows(&mut self, group: Dom<'_>) -> Vec<Node> {
        let mut rows = Vec::new();
        for (row, el) in elements(group).filter(|(_, el)| el.name() == "tr") {
            let mut cells = Vec::new();
            for (cell, el) in elements(row) {
                let tag = match el.name() {
                    "td" => "td",
                    "th" => "th",
                    _ => continue,
                };
                let mut made = El {
                    id: self.id(el),
                    ..El::new(tag)
                };
                for name in ["colspan", "rowspan"] {
                    let span = el
                        .attr(name)
                        .and_then(|span| span.trim().parse::<u16>().ok())
                        .filter(|span| (2..=1000).contains(span));
                    made.attrs.extend(span.map(|span| (name, span.to_string())));
                }
                // An empty cell stays: it keeps the others in their columns.
                cells.push(Node::El(made.fill(self.inner(cell))));
            }
            if !cells.is_empty() {
                rows.push(Node::El(El {
                    id: self.id(el),
                    kids: cells,
                    ..El::new("tr")
                }));
            }
        }
        rows
    }

    fn figure(&mut self, node: Dom<'_>, el: &Element, out: &mut Vec<Node>) {
        let mut parts = Vec::new();
        for child in node.children() {
            match child.value().as_element() {
                Some(caption) if caption.name() == "figcaption" && !dropped(caption) => {
                    let kids = self.inner(child);
                    self.close("figcaption", caption, kids, &mut parts);
                }
                _ => self.node(child, &mut parts),
            }
        }
        let parts = self.flow(parts, Wrap::Text);
        self.close("figure", el, parts, out);
    }

    fn details(&mut self, node: Dom<'_>, el: &Element, out: &mut Vec<Node>) {
        let mut kids = Vec::new();
        let mut found = false;
        for child in node.children() {
            match child.value().as_element() {
                Some(summary) if summary.name() == "summary" && !found && !dropped(summary) => {
                    found = true;
                    let line = self.line(child);
                    let block = El {
                        id: self.id(summary),
                        class: Some("summary"),
                        ..El::new("p")
                    };
                    close(block, line, &mut kids);
                }
                _ => self.node(child, &mut kids),
            }
        }
        self.release(el, kids, out);
    }

    fn callout(&mut self, node: Dom<'_>, el: &Element, out: &mut Vec<Node>) {
        let mut kids = Vec::new();
        for child in node.children() {
            let is_title = child.value().as_element().is_some_and(|el| {
                el.has_class("kb-callout__title", CaseSensitivity::CaseSensitive) && !dropped(el)
            });
            if is_title {
                let line = self.line(child);
                let title = El {
                    class: Some("note-title"),
                    ..El::new("p")
                };
                close(title, line, &mut kids);
            } else {
                self.node(child, &mut kids);
            }
        }
        let kids = self.flow(kids, Wrap::Always);
        let note = El {
            id: self.id(el),
            class: Some("note"),
            ..El::new("blockquote")
        };
        close(note, kids, out);
    }

    /// Keeps the notes of a section that is a plain list of them. `false`, and
    /// nothing kept, for any other.
    fn footnotes(&mut self, node: Dom<'_>) -> bool {
        let Some(list) = notes_in(node) else {
            return false;
        };
        let mut notes = Vec::new();
        for (li, el) in elements(list) {
            let wanted = |only: &Range| only.inside.contains(&li.id());
            if self.only.as_ref().is_none_or(wanted) {
                self.item(li, el, &mut notes);
            } else {
                // The others keep their numbers.
                notes.push(Node::Text(String::new()));
            }
        }
        self.notes.append(&mut notes);
        true
    }
}

/// Is this one number, letter or word? What only groups changes nothing.
fn is_token(mut node: Dom<'_>) -> bool {
    while let Some(el) = node.value().as_element() {
        if TOKENS.contains(&el.name()) {
            return true;
        }
        let mut parts = elements(node);
        match (el.name(), parts.next(), parts.next()) {
            ("mrow" | "mstyle" | "mpadded", Some((only, _)), None) => node = only,
            _ => return false,
        }
    }
    false
}

/// The part of a page that is the document.
fn content_root(body: Dom<'_>) -> Dom<'_> {
    let mut mains = Vec::new();
    let mut articles = Vec::new();
    for node in kept(body) {
        match node.value().as_element().map(|el| el.name()) {
            Some("main") => mains.push(node),
            Some("article") => articles.push(node),
            _ => {}
        }
    }
    match (&mains[..], &articles[..]) {
        ([only], _) => *only,
        (_, [only]) if is_all_text(*only, body) => *only,
        _ => body,
    }
}

/// Does all the text of the page stand in `article`? What frames a page does
/// not count.
fn is_all_text(article: Dom<'_>, body: Dom<'_>) -> bool {
    let mut next = body.first_child();
    while let Some(node) = next {
        let frame = node.value().as_element().is_some_and(|el| {
            dropped(el)
                || matches!(el.name(), "header" | "aside" | "footer")
                || (el.name() == "a" && serves_the_page(node, el))
        });
        let text = node.value().as_text();
        if text.is_some_and(|text| !text.trim().is_empty()) {
            return false;
        }
        let inside = node.first_child().filter(|_| !frame && node != article);
        next = inside.or_else(|| after(node, body));
    }
    true
}

// The tree.

fn push_text(out: &mut Vec<Node>, text: &str) {
    match out.last_mut() {
        Some(Node::Text(last)) => last.push_str(text),
        _ => out.push(Node::Text(text.to_owned())),
    }
}

/// Adds `kids`, with a text that goes on as one text.
fn append(out: &mut Vec<Node>, kids: Vec<Node>) {
    let mut kids = kids.into_iter();
    match kids.next() {
        Some(Node::Text(text)) => push_text(out, &text),
        first => out.extend(first),
    }
    out.extend(kids);
}

/// Makes `id` lead to the beginning of `kids`.
fn lead_to(kids: &mut Vec<Node>, id: String) {
    match kids.first_mut() {
        Some(Node::El(first)) if first.is_block() => first.take_id(id),
        _ => kids.insert(0, place(id)),
    }
}

fn close(block: El, mut kids: Vec<Node>, out: &mut Vec<Node>) {
    if is_blank(&kids) {
        let mut ids: Vec<String> = block.id.into_iter().collect();
        take_ids(&mut kids, &mut ids);
        out.extend(ids.into_iter().map(place));
    } else {
        out.push(Node::El(block.fill(kids)));
    }
}

/// The names of the columns, when the page is too narrow for the table. `None`
/// leaves it a table: it fits, or a row of it does not stand on its own because
/// a cell reaches over others or the columns have no names.
fn columns_of_wide(groups: &[El]) -> Option<Vec<String>> {
    fn leads_somewhere(nodes: &[Node]) -> bool {
        nodes
            .iter()
            .filter_map(Node::el)
            .any(|el| el.link.is_some() || leads_somewhere(&el.kids))
    }
    let mut rows = groups
        .iter()
        .filter(|group| group.tag != "caption")
        .flat_map(|group| group.kids.iter().filter_map(Node::el));
    let head = rows.next()?;
    let mut widths = vec![0; head.kids.len()];
    let mut names = Vec::with_capacity(head.kids.len());
    let mut measure = |row: &El, names: Option<&mut Vec<String>>| {
        if row.kids.len() > widths.len() {
            return false;
        }
        let mut names = names;
        for (cell, width) in row.kids.iter().filter_map(Node::el).zip(&mut widths) {
            let mut text = String::new();
            spell(&cell.kids, &mut text);
            let longest = text
                .split_whitespace()
                .map(|word| word.chars().count())
                .max();
            *width = (*width).max(longest.unwrap_or(0));
            if let Some(names) = names.as_deref_mut() {
                if cell.tag != "th" || leads_somewhere(&cell.kids) {
                    return false;
                }
                names.push(one_line(&text, None).unwrap_or_default());
            }
            if !cell.attrs.is_empty() {
                return false;
            }
        }
        true
    };
    if !measure(head, Some(&mut names)) || names.iter().skip(1).any(String::is_empty) {
        return None;
    }
    if !rows.all(|row| measure(row, None)) {
        return None;
    }
    // Two for the space and the line at the sides of a column.
    let width: usize = widths.iter().map(|width| width + 2).sum();
    (names.len() > 2 && width > TABLE_WIDTH).then_some(names)
}

/// The rows of a table one under the other, every cell with the name of its
/// column.
fn rows_apart(groups: Vec<El>, columns: &[String], out: &mut Vec<Node>) {
    let mut head = true;
    for group in groups {
        if group.tag == "caption" {
            let caption = El {
                id: group.id,
                class: Some("caption"),
                ..El::new("p")
            };
            close(caption, group.kids, out);
            continue;
        }
        for row in group.kids {
            let Node::El(mut row) = row else {
                continue;
            };
            if std::mem::take(&mut head) {
                let mut ids = row.id.take().into_iter().collect();
                take_ids(&mut row.kids, &mut ids);
                out.extend(ids.into_iter().map(place));
                continue;
            }
            let mut lines = Vec::new();
            for (at, (cell, column)) in row.kids.into_iter().zip(columns).enumerate() {
                if let Node::El(cell) = cell {
                    let class = if at == 0 { "row-name" } else { "cell" };
                    named_cell(cell, column, class, &mut lines);
                }
            }
            let block = El {
                id: row.id,
                class: Some("row"),
                ..El::new("div")
            };
            close(block, lines, out);
        }
    }
}

fn named_cell(cell: El, column: &str, class: &'static str, lines: &mut Vec<Node>) {
    let mut line = El {
        id: cell.id,
        class: Some(class),
        ..El::new("p")
    };
    if is_blank(&cell.kids) {
        // An empty cell has nothing to say where it does not hold a place.
        close(line, cell.kids, lines);
        return;
    }
    let mut kids = Vec::new();
    if !column.is_empty() {
        let sign = if column.ends_with([':', '?', '!', '.']) {
            ""
        } else {
            ":"
        };
        kids.push(Node::El(
            El::new("i").fill(vec![Node::Text(format!("{column}{sign}"))]),
        ));
        kids.push(Node::Text(" ".to_owned()));
    }
    let mut rest = cell.kids.into_iter().peekable();
    if let Some(Node::El(first)) = rest.next_if(|kid| kid.tag() == "p") {
        if let Some(id) = first.id {
            line.take_id(id);
        }
        kids.extend(first.kids);
    }
    while let Some(kid) = rest.next_if(|kid| !kid.is_block()) {
        kids.push(kid);
    }
    line.kids = kids;
    lines.push(Node::El(line));
    lines.extend(rest);
}

fn paragraph(run: Vec<Node>) -> El {
    let mut p = El::new("p").fill(run);
    let mut text = String::new();
    for kid in &p.kids {
        match kid {
            Node::Alt(alt) => {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(alt);
            }
            kid if is_blank(std::slice::from_ref(kid)) => {}
            _ => return p,
        }
    }
    // Only pictures that cannot be shown.
    p.class = Some("figure-text");
    p.kids = vec![Node::Text(text)];
    p
}

/// An inline element around blocks: XHTML wants it the other way round, so
/// each paragraph gets its own.
fn spread(mut shell: El, kids: Vec<Node>, out: &mut Vec<Node>) {
    fn end_run(shell: &mut El, run: &mut Vec<Node>, out: &mut Vec<Node>) {
        let run = std::mem::take(run);
        if is_blank(&run) {
            append(out, run);
        } else {
            out.push(shell.piece(run));
        }
    }
    let mut run = Vec::new();
    for kid in kids {
        match kid {
            Node::El(mut el) if el.is_block() => {
                end_run(&mut shell, &mut run, out);
                if el.tag == "p" || el.is_heading() {
                    let kids = std::mem::take(&mut el.kids);
                    el.kids.push(shell.piece(kids));
                }
                out.push(Node::El(el));
            }
            kid => run.push(kid),
        }
    }
    end_run(&mut shell, &mut run, out);
    out.extend(shell.id.map(place));
}

/// Blocks as one line of inline content, for a place that can hold no block.
fn level(kids: Vec<Node>, out: &mut Vec<Node>) {
    for kid in kids {
        match kid {
            Node::El(el) if el.is_block() => {
                push_text(out, " ");
                out.extend(el.id.map(place));
                level(el.kids, out);
                push_text(out, " ");
            }
            Node::Text(text) => push_text(out, &text),
            kid => out.push(kid),
        }
    }
}

/// Nothing to see: no text, no picture, no line.
fn is_blank(nodes: &[Node]) -> bool {
    nodes.iter().all(|node| match node {
        Node::Text(text) => text.trim().is_empty(),
        Node::Alt(_) => false,
        Node::El(el) => !matches!(el.tag, "img" | "hr") && is_blank(&el.kids),
    })
}

fn only_pictures(nodes: &[Node]) -> bool {
    nodes.iter().all(|node| match node {
        Node::Text(text) => text.trim().is_empty(),
        Node::Alt(_) => false,
        Node::El(el) => el.tag == "img" || only_pictures(&el.kids),
    })
}

fn take_ids(nodes: &mut [Node], ids: &mut Vec<String>) {
    for node in nodes {
        if let Node::El(el) = node {
            ids.extend(el.id.take());
            take_ids(&mut el.kids, ids);
        }
    }
}

fn trim_end(nodes: &mut Vec<Node>) {
    while let Some(last) = nodes.last_mut() {
        let empty = match last {
            Node::Text(text) => {
                let end = text
                    .trim_end_matches(|c: char| c.is_ascii_whitespace())
                    .len();
                text.truncate(end);
                end == 0
            }
            Node::Alt(_) => false,
            Node::El(el) => match el.tag {
                "br" => true,
                "img" => false,
                _ => {
                    trim_end(&mut el.kids);
                    el.kids.is_empty() && el.id.is_none()
                }
            },
        };
        if !empty {
            return;
        }
        nodes.pop();
    }
}

/// Every run of white space as one space. The no-break spaces are characters
/// an author chose, and stay.
fn collapse(text: &mut String, space: &mut bool) {
    text.retain(|c| {
        let again = *space;
        *space = c.is_ascii_whitespace();
        !(*space && again)
    });
    if text.contains(['\t', '\n', '\r', '\u{c}']) {
        *text = text.replace(['\t', '\n', '\r', '\u{c}'], " ");
    }
}

/// Takes out the characters XML forbids, then what the kb's rules hide.
fn clean(text: &mut String, rules: Option<&OutboundCache>) {
    let forbidden = |c: char| {
        matches!(
            c,
            '\0'..='\u{8}' | '\u{b}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}'
        )
    };
    if text.contains(forbidden) {
        text.retain(|c| !forbidden(c));
    }
    let hidden = rules.is_some_and(|cache| cache.rules.iter().any(|r| r.regex.is_match(text)));
    if hidden {
        *text = redact_text(text, rules);
    }
}

/// Applies the rules where the words of a match stand in several pieces, such
/// as `Project <em>Falcon</em>`. The first piece gets the replacement, the
/// others lose what matched. A match inside one piece was replaced before.
fn clean_across(nodes: &mut Vec<Node>, rules: Option<&OutboundCache>) {
    fn join(nodes: &[Node], out: &mut String) {
        for node in nodes {
            match node {
                Node::Text(text) => out.push_str(text),
                Node::Alt(_) => {}
                Node::El(el) if el.tag == "br" => out.push(' '),
                Node::El(el) => join(&el.kids, out),
            }
        }
    }
    fn replace(nodes: &mut Vec<Node>, at: &mut usize, found: &[(std::ops::Range<usize>, String)]) {
        nodes.retain_mut(|node| match node {
            Node::Text(text) => {
                let here = *at..*at + text.len();
                *at = here.end;
                let mut out = String::new();
                let mut from = here.start;
                for (range, with) in found {
                    let apart = range.end <= here.start || here.end <= range.start;
                    if apart || (here.start <= range.start && range.end <= here.end) {
                        continue;
                    }
                    if here.start <= range.start {
                        out.push_str(&text[from - here.start..range.start - here.start]);
                        out.push_str(with);
                    }
                    from = range.end.min(here.end);
                }
                if from > here.start || !out.is_empty() {
                    out.push_str(&text[from - here.start..]);
                    *text = out;
                }
                !text.is_empty()
            }
            Node::Alt(_) => true,
            Node::El(el) if el.tag == "br" => {
                *at += 1;
                true
            }
            Node::El(el) => {
                let held = !el.kids.is_empty();
                replace(&mut el.kids, at, found);
                !held || !el.kids.is_empty() || el.id.is_some()
            }
        });
    }
    let Some(cache) = rules.filter(|_| nodes.len() > 1 || nodes.iter().any(|n| n.el().is_some()))
    else {
        return;
    };
    for rule in &cache.rules {
        let mut whole = String::new();
        join(nodes, &mut whole);
        let found: Vec<(std::ops::Range<usize>, String)> = rule
            .regex
            .captures_iter(&whole)
            .map(|found: Captures<'_>| {
                let mut with = String::new();
                found.expand(&rule.replacement, &mut with);
                (found.get(0).map_or(0..0, |all| all.range()), with)
            })
            .collect();
        if !found.is_empty() {
            replace(nodes, &mut 0, &found);
        }
    }
}

fn clean_all(nodes: &mut [Node], rules: Option<&OutboundCache>) {
    for node in nodes {
        match node {
            Node::Text(text) => clean(text, rules),
            Node::Alt(_) => {}
            Node::El(el) => clean_all(&mut el.kids, rules),
        }
    }
}

/// An attribute or a piece of metadata as text to show. `None` when empty.
fn one_line(raw: &str, rules: Option<&OutboundCache>) -> Option<String> {
    let mut text = raw.to_owned();
    collapse(&mut text, &mut true);
    clean(&mut text, rules);
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// The text as it is read, blocks apart, without the numbers of footnotes.
fn spell(nodes: &[Node], out: &mut String) {
    for node in nodes {
        match node {
            Node::Text(text) => out.push_str(text),
            Node::Alt(_) => {}
            Node::El(el) if el.is_noteref() => {}
            Node::El(el) if matches!(el.tag, "sub" | "sup") => {
                let mut inside = String::new();
                spell(&el.kids, &mut inside);
                out.push_str(&small_number(&inside, el.tag == "sup").unwrap_or(inside));
            }
            Node::El(el) => {
                let apart = el.is_block() || el.tag == "br";
                if apart {
                    out.push(' ');
                }
                spell(&el.kids, out);
                if apart {
                    out.push(' ');
                }
            }
        }
    }
}

/// A power or an index where there is no markup: 10⁶ must not become 106.
/// `None` when it is no number, such as the end of `1er`.
fn small_number(text: &str, raised: bool) -> Option<String> {
    const RAISED: [char; 10] = ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'];
    const LOWERED: [char; 10] = ['₀', '₁', '₂', '₃', '₄', '₅', '₆', '₇', '₈', '₉'];
    let digits = text.trim_start_matches(['-', '+', '\u{2212}']);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if digits.len() < text.len() {
        // Not every font has the small signs.
        return Some(format!("{}{text}", if raised { '^' } else { '_' }));
    }
    let small = if raised { RAISED } else { LOWERED };
    Some(
        digits
            .bytes()
            .map(|b| small[usize::from(b - b'0')])
            .collect(),
    )
}

/// A heading for the table of contents. One that is only a picture gives the
/// text of the picture. The rules come again: the words of a heading may stand
/// in several pieces.
fn label(nodes: &[Node], rules: Option<&OutboundCache>) -> Option<String> {
    fn alt(nodes: &[Node]) -> Option<&str> {
        nodes.iter().find_map(|node| match node {
            Node::Text(_) => None,
            Node::Alt(alt) => Some(alt.as_str()),
            Node::El(el) => el
                .attrs
                .iter()
                .find(|(name, value)| *name == "alt" && !value.is_empty())
                .map(|(_, value)| value.as_str())
                .or_else(|| alt(&el.kids)),
        })
    }
    let mut text = String::new();
    spell(nodes, &mut text);
    one_line(&text, rules).or_else(|| alt(nodes).map(str::to_owned))
}

/// Ends the document before the first block that begins with one of `before`,
/// and says if it did. The title is no such block: a chapter that is called
/// like the note at the end of the others is still a chapter.
fn stop(blocks: &mut Vec<Node>, before: &[String]) -> bool {
    // An editor turns the apostrophe into a curly one, a manifest does not.
    let plain = |text: &str| text.trim().to_lowercase().replace('\u{2019}', "'");
    let before: Vec<String> = before
        .iter()
        .map(|beginning| plain(beginning))
        .filter(|beginning| !beginning.is_empty())
        .collect();
    if before.is_empty() {
        return false;
    }
    let mut titled = false;
    let end = blocks.iter().position(|block| {
        if block.tag() == "h1" && !titled {
            titled = true;
            return false;
        }
        let mut text = String::new();
        spell(std::slice::from_ref(block), &mut text);
        let text = plain(&text);
        before.iter().any(|b| text.starts_with(b.as_str()))
    });
    if let Some(end) = end {
        blocks.truncate(end);
    }
    end.is_some()
}

fn is_prose(blocks: &[Node]) -> bool {
    fn plain(nodes: &[Node]) -> bool {
        nodes.iter().filter_map(Node::el).all(|el| {
            // A wide table is one too, set in rows.
            !matches!(el.tag, "table" | "pre" | "dl") && el.class != Some("row") && plain(&el.kids)
        })
    }
    fn in_items(nodes: &[Node]) -> u32 {
        nodes
            .iter()
            .filter_map(Node::el)
            .map(|el| match el.tag {
                "li" => words(&el.kids),
                _ => in_items(&el.kids),
            })
            .sum()
    }
    if !plain(blocks) {
        return false;
    }
    let listed = in_items(blocks);
    listed == 0 || u64::from(listed) * 20 < u64::from(words(blocks))
}

/// Words between white space. The sign of a scene break is none.
fn words(nodes: &[Node]) -> u32 {
    fn count(nodes: &[Node], inside: &mut bool) -> u32 {
        let mut n = 0;
        for node in nodes {
            match node {
                Node::Text(text) => {
                    for c in text.chars() {
                        let word = !c.is_whitespace();
                        n += u32::from(word && !*inside);
                        *inside = word;
                    }
                }
                Node::Alt(_) => {}
                Node::El(el) if el.is_break() => *inside = false,
                Node::El(el) => {
                    let apart = el.is_block() || el.tag == "br";
                    *inside &= !apart;
                    n += count(&el.kids, inside);
                    *inside &= !apart;
                }
            }
        }
        n
    }
    count(nodes, &mut false)
}

/// Is this paragraph the sign between two scenes?
fn is_sign(nodes: &[Node]) -> bool {
    !is_blank(nodes)
        && nodes.iter().all(|node| match node {
            Node::Text(text) => text.chars().all(|c| {
                c.is_whitespace()
                    || matches!(
                        c,
                        '*' | '\u{2042}' // asterism
                            | '\u{204e}'
                            | '\u{2217}'
                            | '\u{2731}'
                            | '\u{2022}' // bullets
                            | '\u{25cf}'
                            | '\u{25e6}'
                            | '\u{2219}'
                            | '\u{b7}'
                            | '-' // dashes
                            | '\u{2010}'..='\u{2015}' | '\u{2212}'
                    )
            }),
            Node::Alt(_) => false,
            Node::El(el) => el.tag != "img" && is_sign_or_blank(&el.kids),
        })
}

fn is_sign_or_blank(nodes: &[Node]) -> bool {
    is_blank(nodes) || is_sign(nodes)
}

/// Marks the scene breaks, and keeps one only where it stands between two
/// pieces of text: next to a heading, at either end or beside another it says
/// nothing.
fn settle_breaks(blocks: &mut Vec<Node>, prose: bool) {
    let is_break = |node: &Node| node.el().is_some_and(El::is_break);
    let mut out: Vec<Node> = Vec::with_capacity(blocks.len());
    for mut block in blocks.drain(..) {
        if let Node::El(el) = &mut block {
            if el.tag == "blockquote" {
                settle_breaks(&mut el.kids, prose);
                if el.kids.is_empty() {
                    continue;
                }
            } else if el.tag == "hr" && prose {
                el.tag = "p";
                el.class = Some("break");
                el.kids = vec![Node::Text("* * *".to_owned())];
            } else if el.tag == "p" && el.class.is_none() && is_sign(&el.kids) {
                el.class = Some("break");
            }
            if el.is_break() {
                let between = out
                    .last()
                    .and_then(Node::el)
                    .is_some_and(|last| !last.is_break() && !last.is_heading());
                if !between {
                    continue;
                }
            } else if el.is_heading() {
                while out.last().is_some_and(is_break) {
                    out.pop();
                }
            }
        }
        out.push(block);
    }
    while out.last().is_some_and(is_break) {
        out.pop();
    }
    *blocks = out;
}

/// Makes every id unique. The first one in reading order wins, as in a
/// browser; a second heading of the same name gets a number, because the table
/// of contents leads there.
fn settle_ids(nodes: &mut [Node], seen: &mut HashMap<String, u32>) {
    for node in nodes {
        let Node::El(el) = node else {
            continue;
        };
        if let Some(id) = el.id.take() {
            match seen.get(&id).copied() {
                None => {
                    seen.insert(id.clone(), 1);
                    el.id = Some(id);
                }
                Some(mut number) if el.is_heading() => {
                    let next = loop {
                        number += 1;
                        let next = format!("{id}-{number}");
                        if !seen.contains_key(&next) {
                            break next;
                        }
                    };
                    seen.insert(id, number);
                    seen.insert(next.clone(), 1);
                    el.id = Some(next);
                }
                Some(_) => {}
            }
        }
        settle_ids(&mut el.kids, seen);
    }
}

/// Moves the places inside a link in front of it, or onto it: to XHTML they
/// are links too, and a link holds no other.
fn lift_places(nodes: &mut Vec<Node>) {
    fn take(nodes: &mut Vec<Node>, ids: &mut Vec<String>) {
        nodes.retain_mut(|node| {
            let Node::El(el) = node else {
                return true;
            };
            if el.tag == "a" {
                ids.extend(el.id.take());
                return false;
            }
            take(&mut el.kids, ids);
            true
        });
    }
    let mut at = 0;
    while at < nodes.len() {
        let mut ids = Vec::new();
        if let Node::El(el) = &mut nodes[at] {
            if el.link.is_none() {
                lift_places(&mut el.kids);
            } else {
                take(&mut el.kids, &mut ids);
                if el.id.is_none() {
                    el.id = ids.pop();
                }
            }
        }
        let lifted = ids.len();
        nodes.splice(at..at, ids.into_iter().map(place));
        at += lifted + 1;
    }
}

/// The h1 of a split document stands in no section. A link to it leads to the
/// beginning of the text.
fn hand_over_ids(mut h1: Node, blocks: &mut [Node]) {
    let mut ids = Vec::new();
    take_ids(std::slice::from_mut(&mut h1), &mut ids);
    let mut links = Vec::new();
    links_here(blocks, &mut links);
    ids.retain(|id| links.contains(&id.as_str()));
    if let Some(Node::El(first)) = blocks.first_mut() {
        for id in ids {
            first.take_id(id);
        }
    }
}

/// The ids that links inside `nodes` lead to in this document.
fn links_here<'n>(nodes: &'n [Node], out: &mut Vec<&'n str>) {
    for el in nodes.iter().filter_map(Node::el) {
        if let Some(Target::Place(Link::Here(id))) = &el.link {
            out.push(id);
        }
        links_here(&el.kids, out);
    }
}

/// Is the h1 above these blocks the title of the whole document? It is when no
/// other follows, or when it has nothing of its own before the next heading.
/// Else each h1 is a chapter, and so is the first.
fn is_title(below: &[Node]) -> bool {
    let next = below.first().and_then(Node::el);
    next.is_some_and(El::is_heading) || below.iter().all(|block| block.tag() != "h1")
}

/// Cuts the document at its headings: at each h1 (the title is already out of
/// it) and at each h2 that stands under none. Also says if it is in parts.
fn cut(blocks: Vec<Node>, rules: Option<&OutboundCache>) -> (Vec<Section>, bool) {
    let parts = blocks.iter().all(|block| block.tag() != "h1") && has_parts(&blocks);
    let mut under_h1 = false;

    let mut sections = vec![Section::new(None, Vec::new())];
    let mut part: Option<Node> = None;
    let mut blocks = blocks.into_iter().peekable();
    while let Some(block) = blocks.next() {
        let tag = block.tag();
        if parts && tag == "h2" && blocks.peek().is_some_and(|next| next.tag() == "h3") {
            part = Some(block);
            continue;
        }
        under_h1 |= tag == "h1";
        if tag == "h1" || (tag == "h2" && !under_h1) || (tag == "h3" && parts) {
            let title = block.el().and_then(|el| label(&el.kids, rules));
            let mut section = Section::new(title, Vec::new());
            if let Some(Node::El(h2)) = part.take() {
                section.part = label(&h2.kids, rules);
                section.nodes.push(Node::El(El {
                    tag: "p",
                    class: Some("part"),
                    ..h2
                }));
            }
            sections.push(section);
        }
        if let Some(section) = sections.last_mut() {
            section.nodes.push(block);
        }
    }
    if sections.len() > 1 && sections[0].nodes.is_empty() {
        sections.remove(0);
    }
    (sections, parts)
}

/// Are the h2 the parts of a book and the h3 its chapters? Only when no h2
/// says a word of its own before its first h3.
fn has_parts(blocks: &[Node]) -> bool {
    let mut parts = false;
    let mut open = None;
    for (at, block) in blocks.iter().enumerate() {
        match block.tag() {
            "h2" => open = Some(at),
            "h3" => {
                if let Some(h2) = open.take() {
                    if h2 + 1 != at {
                        return false;
                    }
                    parts = true;
                }
            }
            _ => {}
        }
    }
    parts
}

fn contents(nodes: &[Node], tag: &str, rules: Option<&OutboundCache>) -> Vec<(String, String)> {
    nodes
        .iter()
        .filter_map(Node::el)
        .filter(|el| el.tag == tag)
        .filter_map(|el| Some((el.id.clone()?, label(&el.kids, rules)?)))
        .collect()
}

/// The heading a section begins with is the title of a chapter now, and those
/// under it follow.
fn raise_headings(blocks: &mut [Node]) {
    fn level(node: &Node) -> Option<usize> {
        HEADINGS.iter().position(|tag| *tag == node.tag())
    }
    fn raise(nodes: &mut [Node], by: usize) {
        for node in nodes {
            let old = level(node);
            if let Node::El(el) = node {
                if let Some(old) = old {
                    el.tag = HEADINGS[old.saturating_sub(by).max(1)];
                }
                raise(&mut el.kids, by);
            }
        }
    }
    let Some(top) = blocks.first().and_then(level) else {
        return;
    };
    raise(&mut blocks[1..], top);
    if let Some(Node::El(title)) = blocks.first_mut() {
        title.tag = "h1";
    }
}

/// What the reader of a list wrote about a chapter. A quotation, because both
/// style sheets set it apart from the text.
fn under_title(note: &[String]) -> Node {
    let paragraph = |text: &String| {
        let mut text = text.clone();
        clean(&mut text, None);
        let em = El {
            kids: vec![Node::Text(text)],
            ..El::new("em")
        };
        Node::El(El {
            kids: vec![Node::El(em)],
            ..El::new("p")
        })
    };
    Node::El(El {
        kids: note.iter().map(paragraph).collect(),
        ..El::new("blockquote")
    })
}

/// Marks the links to footnotes, so that a Kindle opens them in a pop-up.
fn mark_noterefs(nodes: &mut [Node], notes: &HashSet<String>) {
    for node in nodes {
        if let Node::El(el) = node {
            if matches!(&el.link, Some(Target::Place(Link::Here(id))) if notes.contains(id)) {
                el.attrs.push(("epub:type", "noteref".to_owned()));
            }
            mark_noterefs(&mut el.kids, notes);
        }
    }
}

/// Which notes go to the end of which section: the first that refers to them.
/// `whole`: the document was not cut short, so a note without a reference is
/// no leftover and goes to the end.
fn share_notes(sections: &[Section], notes: &[Node], whole: bool) -> Vec<Vec<usize>> {
    let mut left: HashMap<&str, usize> = notes
        .iter()
        .enumerate()
        .filter_map(|(n, note)| Some((note.el()?.id.as_deref()?, n)))
        .collect();
    let mut placed = vec![false; notes.len()];
    let mut shares: Vec<Vec<usize>> = Vec::with_capacity(sections.len());
    for section in sections {
        let mut links = Vec::new();
        links_here(&section.nodes, &mut links);
        let mut share = Vec::new();
        let mut at = 0;
        while at < links.len() {
            if let Some(n) = left.remove(links[at]) {
                placed[n] = true;
                share.push(n);
                // A note can refer to another one.
                links_here(std::slice::from_ref(&notes[n]), &mut links);
            }
            at += 1;
        }
        shares.push(share);
    }
    if whole {
        if let Some(last) = shares.last_mut() {
            last.extend((0..notes.len()).filter(|n| !placed[*n]));
        }
    }
    for share in &mut shares {
        share.sort_unstable();
    }
    shares
}

/// The notes of one section, with the numbers they have in the document.
fn note_list(share: &[usize], notes: &mut [Node]) -> Option<Node> {
    let first = share.first()? + 1;
    let mut list = El::new("ol");
    if first > 1 {
        list.attrs.push(("start", first.to_string()));
    }
    let mut next = first;
    for &n in share {
        let note = std::mem::replace(&mut notes[n], Node::Text(String::new()));
        if let Node::El(mut note) = note {
            note.attrs.push(("epub:type", "footnote".to_owned()));
            if n + 1 != next {
                note.attrs.push(("value", (n + 1).to_string()));
            }
            next = n + 2;
            list.kids.push(Node::El(note));
        }
    }
    Some(Node::El(El {
        class: Some("footnotes"),
        attrs: vec![("epub:type", "footnotes".to_owned())],
        kids: vec![Node::El(list)],
        ..El::new("section")
    }))
}

/// Marks the paragraphs that open a piece of text: a book does not indent
/// them. A picture between a heading and its text changes nothing.
fn mark_first(nodes: &mut [Node]) {
    let mut opens = true;
    for node in nodes {
        let Node::El(el) = node else {
            continue;
        };
        match (el.tag, el.class) {
            ("figure", _) | ("p", Some("figure-text")) => {}
            ("p", None) if only_pictures(&el.kids) => {}
            ("p", None) => {
                if opens {
                    el.class = Some("first");
                }
                opens = false;
            }
            ("p" | "blockquote" | "table" | "ul" | "ol" | "dl" | "hr", _) => opens = true,
            _ => opens = el.is_heading(),
        }
        mark_first(&mut el.kids);
    }
}

fn collect_ids(nodes: &[Node], ids: &mut HashSet<String>) {
    for el in nodes.iter().filter_map(Node::el) {
        ids.extend(el.id.clone());
        collect_ids(&el.kids, ids);
    }
}

// Out.

fn write(nodes: &[Node], link: &dyn Fn(&Link) -> Option<String>, out: &mut String) {
    for node in nodes {
        let el = match node {
            Node::Text(text) => {
                escape(text, out);
                continue;
            }
            Node::Alt(alt) => {
                out.push_str("<em>");
                escape(alt, out);
                out.push_str("</em>");
                continue;
            }
            Node::El(el) => el,
        };
        let href = match &el.link {
            Some(Target::Web(url)) => Some(Cow::Borrowed(url.as_str())),
            Some(Target::Place(place)) => link(place).map(Cow::Owned),
            None => None,
        };
        let dead = el.tag == "a" && href.is_none();
        if dead && el.id.is_none() {
            write(&el.kids, link, out);
            continue;
        }
        out.push('<');
        out.push_str(el.tag);
        if let Some(id) = &el.id {
            attribute("id", id, out);
        }
        if let Some(class) = el.class {
            attribute("class", class, out);
        }
        if !dead {
            for (name, value) in &el.attrs {
                attribute(name, value, out);
            }
        }
        if let Some(href) = href {
            attribute("href", &href, out);
        }
        if matches!(el.tag, "br" | "hr" | "img") {
            out.push_str("/>");
            continue;
        }
        out.push('>');
        write(&el.kids, link, out);
        out.push_str("</");
        out.push_str(el.tag);
        out.push('>');
    }
}

pub(crate) fn attribute(name: &str, value: &str, out: &mut String) {
    out.push(' ');
    out.push_str(name);
    out.push_str("=\"");
    for (n, piece) in value.split('"').enumerate() {
        if n > 0 {
            out.push_str("&quot;");
        }
        escape(piece, out);
    }
    out.push('"');
}

pub(crate) fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
}

/// `NameStartChar` of XML, without the colon.
fn starts_name(c: char) -> bool {
    matches!(
        c,
        '_' | 'A'..='Z'
            | 'a'..='z'
            | '\u{c0}'..='\u{d6}'
            | '\u{d8}'..='\u{f6}'
            | '\u{f8}'..='\u{2ff}'
            | '\u{370}'..='\u{37d}'
            | '\u{37f}'..='\u{1fff}'
            | '\u{200c}'..='\u{200d}'
            | '\u{2070}'..='\u{218f}'
            | '\u{2c00}'..='\u{2fef}'
            | '\u{3001}'..='\u{d7ff}'
            | '\u{f900}'..='\u{fdcf}'
            | '\u{fdf0}'..='\u{fffd}'
            | '\u{10000}'..='\u{effff}'
    )
}

/// `NameChar` of XML, without the colon.
fn in_name(c: char) -> bool {
    starts_name(c)
        || matches!(
            c,
            '-' | '.' | '0'..='9' | '\u{b7}' | '\u{300}'..='\u{36f}' | '\u{203f}'..='\u{2040}'
        )
}

fn is_xml_name(name: &str) -> bool {
    name.starts_with(starts_name) && name.chars().all(in_name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::scrub::CompiledRule;
    use pretty_assertions::assert_eq;
    use std::path::Path;

    fn options(rel: &str) -> ReadOptions<'_> {
        ReadOptions {
            rel,
            markdown: rel.ends_with(".md"),
            rules: None,
            split: false,
            stop_before: &[],
            section: None,
            note: &[],
        }
    }

    fn kb<'a>(root: &'a Path, options: &ReadOptions<'a>) -> crate::Source<'a> {
        crate::Source {
            kb: "storie",
            root,
            rules: options.rules,
        }
    }

    fn read_in(root: &Path, source: &str, options: &ReadOptions<'_>) -> Document {
        read(
            source,
            options,
            &mut Pictures::new(kb(root, options), false),
        )
        .unwrap()
        .unwrap()
    }

    fn read_with(source: &str, options: &ReadOptions<'_>) -> Document {
        let root = tempfile::tempdir().unwrap();
        read_in(root.path(), source, options)
    }

    fn split(source: &str) -> Document {
        read_with(
            source,
            &ReadOptions {
                split: true,
                ..options("storia.md")
            },
        )
    }

    /// The section as a book that holds every place would show it. Whatever a
    /// test looks at has to be XML.
    fn page(section: &Section) -> String {
        let xhtml = section.xhtml(&|link| {
            Some(match link {
                Link::Here(id) => format!("#{id}"),
                Link::There { path, id: None } => path.clone(),
                Link::There { path, id: Some(id) } => format!("{path}#{id}"),
            })
        });
        assert_xml(&xhtml);
        xhtml
    }

    fn assert_xml(xhtml: &str) {
        let body = format!("<body xmlns:epub=\"http://www.idpf.org/2007/ops\">{xhtml}</body>");
        if let Err(e) = resvg::usvg::roxmltree::Document::parse(&body) {
            panic!("{e} in {xhtml}");
        }
    }

    fn whole(rel: &str, source: &str) -> String {
        page(&read_with(source, &options(rel)).sections[0])
    }

    fn titles(document: &Document) -> Vec<(Option<&str>, Option<&str>)> {
        document
            .sections
            .iter()
            .map(|section| (section.part.as_deref(), section.title.as_deref()))
            .collect()
    }

    #[test]
    fn a_chapter_keeps_its_scenes_and_ends_before_the_note_of_its_author() {
        let source = "\
# Il faro

---

Elmer salì *piano* le scale.

* * *

In cima c'era Egon,
con la lampada.

⁂

---

Fine.

***

Note dell’autore: scritto in inverno.

Altro.
";
        let stop_before = ["note dell'autore".to_owned()];
        let document = read_with(
            source,
            &ReadOptions {
                stop_before: &stop_before,
                ..options("faro.md")
            },
        );
        assert_eq!(document.title.as_deref().unwrap(), "Il faro");
        assert!(document.prose);
        assert_eq!(document.language, None);
        assert_eq!(document.sections.len(), 1);
        let section = &document.sections[0];
        assert_eq!(section.title.as_deref(), Some("Il faro"));
        assert_eq!(section.words, 15);
        assert_eq!(
            page(section),
            "<h1 id=\"kb-h-il-faro\">Il faro</h1>\n\
             <p class=\"first\">Elmer salì <em>piano</em> le scale.</p>\n\
             <p class=\"break\">* * *</p>\n\
             <p class=\"first\">In cima c'era Egon, con la lampada.</p>\n\
             <p class=\"break\">⁂</p>\n\
             <p class=\"first\">Fine.</p>"
        );
    }

    #[test]
    fn an_asterisk_alone_on_its_line_is_a_scene_break() {
        assert_eq!(
            whole("due_scene.md", "Elmer dorme.\n\n*\n\nEgon no.\n"),
            "<h1>Due scene</h1>\n\
             <p class=\"first\">Elmer dorme.</p>\n\
             <p class=\"break\">*</p>\n\
             <p class=\"first\">Egon no.</p>"
        );
    }

    #[test]
    fn a_chapter_named_like_the_note_is_not_cut_away() {
        let stop_before = ["nota".to_owned()];
        let document = read_with(
            "# Nota finale\n\nGrazie a Egon.\n",
            &ReadOptions {
                stop_before: &stop_before,
                ..options("nota.md")
            },
        );
        assert!(page(&document.sections[0]).contains("Grazie a Egon."));
    }

    #[test]
    fn headings_right_above_scenes_are_parts() {
        let document = split(
            "\
# Due mondi

## Parte prima

### Il treno

Serena Bianchi partì.

* * *

Arrivò tardi.

### La casa

Era vuota.

## Parte seconda

### Il ritorno

Tornò.

## Epilogo

Nient'altro.
",
        );
        assert_eq!(document.title.as_deref().unwrap(), "Due mondi");
        assert_eq!(
            titles(&document),
            [
                (Some("Parte prima"), Some("Il treno")),
                (None, Some("La casa")),
                (Some("Parte seconda"), Some("Il ritorno")),
                (None, Some("Epilogo")),
            ]
        );
        assert_eq!(
            page(&document.sections[0]),
            "<p id=\"kb-h-parte-prima\" class=\"part\">Parte prima</p>\n\
             <h3 id=\"kb-h-il-treno\">Il treno</h3>\n\
             <p class=\"first\">Serena Bianchi partì.</p>\n\
             <p class=\"break\">* * *</p>\n\
             <p class=\"first\">Arrivò tardi.</p>"
        );
        assert!(document.sections[0].has_id("kb-h-parte-prima"));
        assert!(!document.sections[1].has_id("kb-h-parte-prima"));
    }

    #[test]
    fn a_heading_with_text_of_its_own_is_a_chapter() {
        let document = split(
            "\
# Due mondi

Una premessa.

## Uno

Testo.

### Scena

Altro.

## Due

### Scena due

Fine.
",
        );
        assert_eq!(
            titles(&document),
            [(None, None), (None, Some("Uno")), (None, Some("Due"))]
        );
        assert_eq!(
            page(&document.sections[0]),
            "<p class=\"first\">Una premessa.</p>"
        );
        // A story does not list its scenes.
        assert!(document.sections.iter().all(|s| s.headings.is_empty()));
    }

    #[test]
    fn several_h1_are_the_chapters() {
        let document = split("# Libro\n\n# Uno\n\nA.\n\n## Sotto\n\nB.\n\n# Due\n\nC.\n");
        assert_eq!(document.title.as_deref().unwrap(), "Libro");
        assert_eq!(
            titles(&document),
            [(None, Some("Uno")), (None, Some("Due"))]
        );
    }

    #[test]
    fn a_text_without_headings_is_one_section() {
        let document = split("Solo una pagina.\n");
        assert_eq!(document.title.as_deref().unwrap(), "Storia");
        assert_eq!(titles(&document), [(None, None)]);
        assert_eq!(split("").sections.len(), 1);
    }

    #[test]
    fn footnotes_go_to_the_section_that_first_refers_to_them() {
        let document = split(
            "\
# Taccuino

## Lunedì

Piove[^a].

## Martedì[^b]

Sole, poi ancora[^a].

[^a]: Da tre giorni.

[^b]: Solo al mattino.
",
        );
        assert_eq!(
            page(&document.sections[0]),
            "<h2 id=\"kb-h-luned\">Lunedì</h2>\n\
             <p class=\"first\">Piove<sup><a id=\"fnref-a\" epub:type=\"noteref\" \
             href=\"#fn-a\">1</a></sup>.</p>\n\
             <section class=\"footnotes\" epub:type=\"footnotes\"><ol>\
             <li id=\"fn-a\" epub:type=\"footnote\"><p class=\"first\">Da tre giorni. \
             <a href=\"#fnref-a\">↩</a> <a href=\"#fnref-a-2\">↩<sup>2</sup></a></p></li>\
             </ol></section>"
        );
        // The number of the note is no part of the title.
        assert_eq!(document.sections[1].title.as_deref(), Some("Martedì"));
        let second = page(&document.sections[1]);
        assert!(
            second.contains("<ol start=\"2\"><li id=\"fn-b\""),
            "{second}"
        );
        assert!(!second.contains("Da tre giorni"), "{second}");
        assert!(document.sections[1].has_id("fnref-a-2"));
    }

    #[test]
    fn a_note_of_the_part_that_was_cut_away_goes_with_it() {
        let stop_before = ["appunti".to_owned()];
        let document = read_with(
            "Testo[^1].\n\nAppunti miei[^2].\n\n[^1]: Resta.\n\n[^2]: Sparisce.\n",
            &ReadOptions {
                stop_before: &stop_before,
                ..options("a.md")
            },
        );
        let page = page(&document.sections[0]);
        assert!(page.contains("Resta."), "{page}");
        assert!(!page.contains("Sparisce"), "{page}");
    }

    #[test]
    fn links_stay_in_the_book_go_to_the_web_or_leave_their_text() {
        let source = "[qui](#kb-h-due) [là](../note/La%20casa.md#fine) \
                      [web](https://example.com/a?b=1&c=2) [no](javascript:alert(1)) \
                      [dato](data:text/html,x) [fuori](../../segreto.md) [foto](foto.zip) \
                      [[Egon]]\n";
        let document = read_with(source, &options("storie/uno.md"));
        let section = &document.sections[0];
        let text = "no dato fuori foto [[Egon]]</p>";
        assert_eq!(
            page(section),
            format!(
                "<h1>Uno</h1>\n<p class=\"first\"><a href=\"#kb-h-due\">qui</a> \
                 <a href=\"note/La casa.md#fine\">là</a> \
                 <a href=\"https://example.com/a?b=1&amp;c=2\">web</a> {text}"
            )
        );
        // The book holds neither place.
        assert_eq!(
            section.xhtml(&|_| None),
            format!(
                "<h1>Uno</h1>\n<p class=\"first\">qui là \
                 <a href=\"https://example.com/a?b=1&amp;c=2\">web</a> {text}"
            )
        );
    }

    #[test]
    fn ids_are_unique_and_every_link_made_for_the_web_lands() {
        let source = "\
<section id=\"1 inizio\"><h2>Inizio</h2><p>A <span id=\"mezzo\">b</span></p></section>
<h2>Inizio</h2><p id=\"mezzo\">C</p><a name=\"qui\"></a><p>D <a href=\"#1%20inizio\">su</a></p>";
        assert_eq!(
            whole("ids.html", source),
            "<h1>Ids</h1>\n\
             <h2 id=\"_x31__x20_inizio\"><a id=\"kb-h-inizio\"></a>Inizio</h2>\n\
             <p class=\"first\">A <a id=\"mezzo\"></a>b</p>\n\
             <h2 id=\"kb-h-inizio-2\">Inizio</h2>\n\
             <p class=\"first\">C</p>\n\
             <p id=\"qui\">D <a href=\"#_x31__x20_inizio\">su</a></p>"
        );
    }

    #[test]
    fn a_web_page_leaves_its_machinery_behind() {
        let source = r##"<!doctype html>
<html lang="it"><head><title>Titolo di scorta</title>
<meta name="author" content="Serena Bianchi">
<meta name="kb-summary" content="Un giro&#10; in citt&agrave;.">
<style>p { color: red }</style></head>
<body onload="x()">
<a class="salta-contenuto" href="#c">Salta al contenuto</a>
<nav><a href="/">Indice</a></nav>
<header><h1>Il giro</h1></header>
<main id="c" onclick="x()">
<template id="kb-prompt">Scrivi un giro.</template>
<template><p>Riserva</p></template>
<a href="#d">Skip to content</a>
<div class="box" style="color:red"><p onclick="alert(1)" data-x="1">Elmer &amp; Egon<br>vanno&nbsp;via.</p></div>
<script>alert("x")</script><style>b {}</style>
<p hidden>Nascosto</p><span aria-hidden="true">x</span>
<div>Solo <span class="y">te</span>sto</div>
<form><button>Invia</button><input value="y"><select><option>uno</select></form>
<custom-box><p>Una <b onmouseover="x()">scheda</b> &lt;b&gt;</p></custom-box>
</main>
<footer>Piede</footer>
</body></html>"##;
        let document = read_with(source, &options("giro.html"));
        assert_eq!(document.title.as_deref().unwrap(), "Il giro");
        assert_eq!(document.author.as_deref(), Some("Serena Bianchi"));
        assert_eq!(document.language.as_deref(), Some("it"));
        assert_eq!(document.description.as_deref(), Some("Un giro in città."));
        assert_eq!(
            page(&document.sections[0]),
            "<h1 id=\"kb-h-il-giro\">Il giro</h1>\n\
             <p id=\"c\" class=\"first\">Elmer &amp; Egon<br/>vanno\u{a0}via.</p>\n\
             <p>Solo testo</p>\n\
             <p>Una <b>scheda</b> &lt;b&gt;</p>"
        );
    }

    #[test]
    fn the_title_comes_from_the_file_when_the_text_has_none() {
        let front = read_with("---\ntitle: Il pozzo\n---\nAcqua.\n", &options("x.md"));
        assert_eq!(front.title.as_deref().unwrap(), "Il pozzo");
        assert!(page(&front.sections[0]).starts_with("<h1>Il pozzo</h1>"));
        let html = read_with(
            "<title>La &amp; torre</title><p>Alta.</p>",
            &options("x.html"),
        );
        assert_eq!(html.title.as_deref().unwrap(), "La & torre");
        let bare = read_with("Acqua.\n", &options("a/la-lunga_notte.md"));
        assert_eq!(bare.title.as_deref().unwrap(), "La lunga notte");
    }

    #[test]
    fn a_picture_that_cannot_be_shown_leaves_its_text() {
        use base64::Engine as _;
        let root = tempfile::tempdir().unwrap();
        let png = base64::engine::general_purpose::STANDARD
            .decode(
                "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9\
                 awAAAABJRU5ErkJggg==",
            )
            .unwrap();
        std::fs::write(root.path().join("faro.png"), png).unwrap();
        let source = "\
# Figure

![Il \"faro\"](faro.png)

![Una mappa persa](manca.png)

![](manca.png)

Ecco ![un gatto](manca.png) qui.

<figure><img src=\"manca.png\" alt=\"Un ponte\"><figcaption>Il ponte</figcaption></figure>
";
        let document = read_in(root.path(), source, &options("figure.md"));
        let page = page(&document.sections[0]);
        let mut lines = page.lines().skip(1);
        let shown = lines.next().unwrap();
        assert!(shown.starts_with("<p><img src=\"images/"), "{shown}");
        assert!(
            shown.ends_with(" alt=\"Il &quot;faro&quot;\"/></p>"),
            "{shown}"
        );
        assert_eq!(
            lines.collect::<Vec<_>>(),
            [
                "<p class=\"figure-text\">Una mappa persa</p>",
                "<p class=\"first\">Ecco <em>un gatto</em> qui.</p>",
                "<figure><p class=\"figure-text\">Un ponte</p>\
                 <figcaption>Il ponte</figcaption></figure>",
            ]
        );
    }

    #[test]
    fn a_drawing_of_the_page_becomes_a_file_of_its_own() {
        let dom = Html::parse_document(
            "<svg viewBox='0 0 9 9' inkscape:label='x'><a xlink:href='#b'><text>A&nbsp;&amp;B\
             </text></a><script>x()</script><path d='M0 0'/></svg>",
        );
        let svg = kept(*dom.root_element())
            .find(|node| {
                node.value()
                    .as_element()
                    .is_some_and(|el| el.name() == "svg")
            })
            .unwrap();
        let source = svg_source(svg);
        assert_eq!(
            source,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" \
             xmlns:xlink=\"http://www.w3.org/1999/xlink\" viewBox=\"0 0 9 9\">\
             <a xlink:href=\"#b\"><text>A\u{a0}&amp;B</text></a><path d=\"M0 0\"></path></svg>"
        );
        assert_xml(&source);
    }

    #[test]
    fn callouts_details_and_tasks_become_print() {
        let source = "\
# Guida

> [!warning] Attenzione
> Non *aprire*.

<details><summary>Di più</summary><p>Dettagli.</p></details>

- [x] fatto
- [ ] da fare
  - sotto
";
        assert_eq!(
            whole("guida.md", source),
            "<h1 id=\"kb-h-guida\">Guida</h1>\n\
             <blockquote class=\"note\"><p class=\"note-title\">Attenzione</p>\
             <p class=\"first\">Non <em>aprire</em>.</p></blockquote>\n\
             <p class=\"summary\">Di più</p>\n\
             <p class=\"first\">Dettagli.</p>\n\
             <ul><li>☑ fatto</li><li>☐ da fare<ul><li>sotto</li></ul></li></ul>"
        );
    }

    #[test]
    fn a_report_keeps_its_lines_its_tables_and_its_code() {
        let source = "\
# Rapporto

## Dati

| A | B |
|---|---|
| 1 |   |

---

Testo.

```
  a <  b

c
```
";
        let document = read_with(source, &options("rapporto.md"));
        assert!(!document.prose);
        let section = &document.sections[0];
        assert_eq!(
            section.headings,
            [("kb-h-dati".to_owned(), "Dati".to_owned())]
        );
        assert_eq!(
            page(section),
            "<h1 id=\"kb-h-rapporto\">Rapporto</h1>\n\
             <h2 id=\"kb-h-dati\">Dati</h2>\n\
             <table><thead><tr><th>A</th><th>B</th></tr></thead>\
             <tbody><tr><td>1</td><td></td></tr></tbody></table>\n\
             <hr/>\n\
             <p class=\"first\">Testo.</p>\n\
             <pre><code>  a &lt;  b\n\nc</code></pre>"
        );
    }

    #[test]
    fn a_table_wider_than_the_page_is_set_in_rows() {
        let sensors = |head: &str, last: &str| {
            format!(
                "# Sensori\n\n{head}\n|---|---|---|---|---|\n\
                 | Primo **modello** | quattordici | quotidianamente | | [scheda](https://example.com) |\n\
                 | Secondo | quindici | raramente | {last} | nessuna |\n"
            )
        };
        let head = "| Sistema | Durata del sensore | Calibrazione | Accuratezza | Fonte? |";
        let page = whole(
            "sensori.md",
            &sensors(head, "eccellente<br>non verificabile"),
        );
        assert_eq!(
            page,
            "<h1 id=\"kb-h-sensori\">Sensori</h1>\n\
             <div class=\"row\"><p class=\"row-name\"><i>Sistema:</i> Primo <strong>modello</strong></p>\
             <p class=\"cell\"><i>Durata del sensore:</i> quattordici</p>\
             <p class=\"cell\"><i>Calibrazione:</i> quotidianamente</p>\
             <p class=\"cell\"><i>Fonte?</i> <a href=\"https://example.com\">scheda</a></p></div>\n\
             <div class=\"row\"><p class=\"row-name\"><i>Sistema:</i> Secondo</p>\
             <p class=\"cell\"><i>Durata del sensore:</i> quindici</p>\
             <p class=\"cell\"><i>Calibrazione:</i> raramente</p>\
             <p class=\"cell\"><i>Accuratezza:</i> eccellente<br/>non verificabile</p>\
             <p class=\"cell\"><i>Fonte?</i> nessuna</p></div>"
        );
        // It fits, or a column has no name to put before its cells.
        for head in [
            "| A | B | C | D | E |",
            "| Sistema | Durata | | Accuratezza | Fonte |",
        ] {
            let narrow = sensors(head, "sì")
                .replace("quotidianamente", "sempre")
                .replace("quattordici", "due");
            let source = if head.contains("Sistema") {
                sensors(head, "sì")
            } else {
                narrow
            };
            assert!(whole("sensori.md", &source).contains("<table>"), "{head}");
        }
    }

    #[test]
    fn a_wide_table_of_a_web_page_keeps_every_place_that_links_lead_to() {
        let long = "interminabilmente";
        let page = whole(
            "tabella.html",
            &format!(
                "<h1>T</h1><p><a href='#t'>1</a> <a href='#r'>2</a> <a href='#c'>3</a> <a href='#v'>4</a></p>\
                 <table id='t'><caption>Che cosa <b>dura</b></caption>\
                 <tr><th>Nome</th><th>{long}</th><th>{long}</th><th>{long}</th></tr>\
                 <tr id='r'><td>Uno</td><td id='c'><p>due</p><ul><li>tre</li></ul></td>\
                 <td id='v'></td><td>{long}</td></tr></table>"
            ),
        );
        assert!(!page.contains("<table"), "{page}");
        assert!(
            page.contains("class=\"caption\">Che cosa <b>dura</b></p>"),
            "{page}"
        );
        assert!(page.contains("<ul><li>tre</li></ul>"), "{page}");
        for id in ["t", "r", "c", "v"] {
            assert_eq!(
                page.matches(&format!("id=\"{id}\"")).count(),
                1,
                "{id} in {page}"
            );
        }
        // A cell over two columns: the rows cannot be read one by one.
        let spans = format!(
            "<h1>T</h1><table><tr><th>{long}</th><th>{long}</th><th>{long}</th><th>{long}</th></tr>\
             <tr><td colspan='2'>a</td><td>b</td><td>c</td></tr></table>"
        );
        assert!(whole("tabella.html", &spans).contains("<table"));
    }

    #[test]
    fn blocks_never_stand_inside_a_paragraph_or_a_link() {
        assert_eq!(
            whole(
                "blocchi.html",
                "<a id='s' href='https://example.com'><h2 id='t'>Uno</h2><div>due <b>tre</b>\
                 </div></a><em>x<blockquote>y</blockquote>z</em><ul><li></li><li>k</li></ul>"
            ),
            "<h1>Blocchi</h1>\n\
             <h2 id=\"t\"><a id=\"s\" href=\"https://example.com\">Uno</a></h2>\n\
             <p class=\"first\"><a href=\"https://example.com\">due <b>tre</b></a></p>\n\
             <p><em>x</em></p>\n\
             <blockquote><p class=\"first\">y</p></blockquote>\n\
             <p class=\"first\"><em>z</em></p>\n\
             <ul><li>k</li></ul>"
        );
    }

    #[test]
    fn a_rule_hides_what_only_shows_after_decoding() {
        let rules = OutboundCache {
            strip_kb_prompt: false,
            rules: vec![CompiledRule {
                regex: regex::Regex::new("(?i)progetto aurora").unwrap(),
                replacement: "[omesso]".to_owned(),
            }],
        };
        let source = "\
<html><head><title>x</title><meta name=\"description\" content=\"Progetto &#65;urora\"></head>
<body><h1>Progetto &#65;urora</h1><p>Il progetto&#32;a<!-- x -->urora di <span>Egon</span>.</p>
<p>Il progetto\n<span>a</span>urora.</p><img src=\"manca.png\" alt=\"progetto &#97;urora\">
<pre>progetto &#97;urora</pre></body></html>";
        let document = read_with(
            source,
            &ReadOptions {
                rules: Some(&rules),
                ..options("r.html")
            },
        );
        assert_eq!(document.title.as_deref().unwrap(), "[omesso]");
        assert_eq!(document.description.as_deref(), Some("[omesso]"));
        assert_eq!(
            page(&document.sections[0]),
            "<h1 id=\"kb-h-omesso\">[omesso]</h1>\n\
             <p class=\"first\">Il [omesso] di Egon.</p>\n\
             <p>Il [omesso].</p>\n\
             <p class=\"figure-text\">[omesso]</p>\n\
             <pre>[omesso]</pre>"
        );
    }

    #[test]
    fn a_document_whose_prompt_cannot_be_removed_is_refused_by_name() {
        let root = tempfile::tempdir().unwrap();
        let error = read(
            "<select><xmp><script>\"use strict\";</script></select>",
            &options("note/rotto.html"),
            &mut Pictures::new(kb(root.path(), &options("note/rotto.html")), false),
        )
        .unwrap_err();
        assert!(
            matches!(&error, Error::Refused(text) if text.contains("note/rotto.html")),
            "{error}"
        );
    }

    #[test]
    fn a_document_nested_thousands_deep_keeps_its_text() {
        for tag in [
            "div",
            "blockquote",
            "em",
            "span",
            "ul><li",
            "x-y",
            "a href='#x'",
        ] {
            let source = format!("{}in fondo", format!("<{tag}>").repeat(4000));
            let page = whole("fondo.html", &source);
            assert!(page.contains("in fondo"), "{tag}");
        }
    }
}
