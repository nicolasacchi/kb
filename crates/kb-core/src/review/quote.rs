//! A passage of a document, looked up by its letters and digits alone.
//!
//! What was read as a book comes back in the book's words: the same letters,
//! but other white space, quotes, dashes and soft hyphens. So the words of a
//! passage say where it stands, and the anchor is made of the page's own
//! characters, because the annotator paints a snippet only where it finds
//! exactly those (`rangeForSnippet` in `web/src/scripts/annotate.ts`).

use super::{path_similarity, Anchor};
use crate::invisible::is_format_char;
use std::cmp::Reverse;
use std::ops::Range;

/// UTF-16 units of the longest snippet, as the annotator cuts a selection.
const SNIPPET_UNITS: usize = 200;
/// Letters of the surroundings that have to agree before they decide.
const CONTEXT_LETTERS: usize = 8;
/// Letters after which a passage is not taken for another one by chance.
const TELLING_LETTERS: usize = 40;
/// Letters that say which text is meant when its place is known too, or when
/// they only have to name a document.
const NAMING_LETTERS: usize = 20;

/// Elements whose text a book leaves out, or that show none. `kb_ebook`
/// decides what a book holds (`DROPPED` in its `text.rs`).
const UNREAD: &[&str] = &[
    "annotation",
    "annotation-xml",
    "applet",
    "audio",
    "button",
    "canvas",
    "datalist",
    "embed",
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
    "svg",
    "textarea",
    "title",
    "video",
    "xmp",
];

/// Elements that end a line: text before and after one never makes one word.
const BLOCKS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "caption",
    "dd",
    "details",
    "dialog",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
];

/// The text of one page, ready for many passages. It holds no DOM, so it can
/// go to another thread.
pub struct QuotePage {
    /// The page's text nodes joined, as the annotator joins them. What a
    /// `<template>` holds is no part of the page.
    text: String,
    runs: Vec<Run>,
    /// In document order, so a parent stands before its children. The first
    /// is `<body>`.
    elements: Vec<Element>,
    letters: String,
    stretches: Vec<Stretch>,
}

/// One text node.
struct Run {
    start: usize,
    element: usize,
    block: usize,
    /// Changes at each block and each `<br>`.
    line: u32,
    read: bool,
}

struct Element {
    parent: usize,
    tag: String,
    nth: usize,
}

/// From here on, one byte of `letters` is one byte of `text`; unless `whole`,
/// when the stretch is the letters of a single character of another length.
struct Stretch {
    letters: usize,
    text: usize,
    whole: bool,
}

/// What a page says about a passage. `long`: so many words are hardly another
/// passage.
#[derive(Debug, Clone, PartialEq)]
pub enum Lookup {
    Found {
        anchor: Anchor,
        long: bool,
        around: Around,
    },
    /// Its words stand there more than once, and nothing says which are meant.
    Repeated {
        long: bool,
        around: Around,
    },
    Missing,
}

/// What the page has around the words of a passage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Around {
    /// What was read there.
    Agrees,
    /// Something else.
    Differs,
    /// Too little of it is known to tell.
    Unknown,
}

/// The anchor of `quote` in the page a browser is served (for Markdown, that
/// of [`crate::markdown::render_page`]), as a selection there would make it.
/// `None` when the words are not there, or stand there more than once and
/// `before` and `after` do not say which are meant, or are few and stand
/// between others than `before` and `after`.
pub fn locate_quote(html: &str, quote: &str, before: &str, after: &str) -> Option<Anchor> {
    match QuotePage::new(html).locate(quote, before, after) {
        Lookup::Found {
            anchor,
            long,
            around,
        } if long || around != Around::Differs => Some(anchor),
        _ => None,
    }
}

fn is_hidden(element: &scraper::node::Element) -> bool {
    element.attr("hidden").is_some()
        || element
            .attr("aria-hidden")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
}

/// Do both paths name the same place? One may lack the outermost elements: the
/// indexer's page of a Markdown file has no `<main>`.
fn same_place(a: &[(String, usize)], b: &[(String, usize)]) -> bool {
    if a.is_empty() || b.is_empty() {
        return a.len() == b.len();
    }
    a.iter()
        .rev()
        .zip(b.iter().rev())
        .all(|((a, n), (b, m))| a == b && (n == m || *n == 0 || *m == 0))
}

/// The letters and digits of `text`, folded: what two editions of the same
/// words have in common. Empty when there are none.
pub fn letters_of(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        fold(c, &mut out);
    }
    out
}

/// Accents are dropped: one edition writes `è` as one character, the other as
/// an `e` and a combining mark, which is not a letter.
fn fold(c: char, out: &mut String) {
    if c.is_ascii() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        }
        return;
    }
    if !c.is_alphanumeric() {
        return;
    }
    for c in c.to_lowercase() {
        let plain = match c {
            'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
            'ď' => 'd',
            'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
            'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' => 'i',
            'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
            'ò'..='ö' | 'ō' | 'ŏ' | 'ő' => 'o',
            'ŕ' | 'ŗ' | 'ř' => 'r',
            'ś' | 'ŝ' | 'ş' | 'š' => 's',
            'ţ' | 'ť' => 't',
            'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
            'ý' | 'ÿ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            c if c.is_alphanumeric() => c,
            _ => continue,
        };
        out.push(plain);
    }
}

/// The white space of the annotator's `\s`.
fn is_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

/// Marks at one end of a passage: what it has outside its letters.
fn marks(chars: impl Iterator<Item = char>) -> usize {
    chars
        .take_while(|c| !c.is_alphanumeric())
        .filter(|c| !is_space(*c) && !is_format_char(*c))
        .count()
}

/// One place where the letters of a passage stand.
struct Hit {
    /// Of the page's text, from the first letter to after the last one.
    span: Range<usize>,
    /// Letters of the surroundings that agree.
    context: usize,
    whole_words: bool,
}

impl QuotePage {
    pub fn new(html: &str) -> Self {
        Self::of(&scraper::Html::parse_document(html))
    }

    pub(super) fn of(doc: &scraper::Html) -> Self {
        let mut page = Self {
            text: String::new(),
            runs: Vec::new(),
            elements: vec![Element {
                parent: 0,
                tag: "body".into(),
                nth: 1,
            }],
            letters: String::new(),
            stretches: Vec::new(),
        };
        let body = doc.tree.root().descendants().find(|node| {
            node.value()
                .as_element()
                .is_some_and(|e| e.name() == "body")
        });
        if let Some(body) = body {
            page.read(body);
        }
        page
    }

    fn read(&mut self, body: ego_tree::NodeRef<'_, scraper::Node>) {
        struct Open<'a> {
            element: usize,
            block: usize,
            read: bool,
            shown: bool,
            /// How many children of each tag so far.
            children: Vec<(&'a str, usize)>,
        }
        let mut line = 0;
        let mut open = vec![Open {
            element: 0,
            block: 0,
            read: true,
            shown: true,
            children: Vec::new(),
        }];
        for node in body.children().flat_map(|child| child.traverse()) {
            match node {
                ego_tree::iter::Edge::Open(node) => {
                    let parent = open.last_mut().expect("the body is open");
                    if let Some(text) = node.value().as_text() {
                        if parent.shown {
                            let run = Run {
                                start: self.text.len(),
                                element: parent.element,
                                block: parent.block,
                                line,
                                read: parent.read,
                            };
                            self.push_text(text, run);
                        }
                        continue;
                    }
                    let Some(element) = node.value().as_element() else {
                        continue;
                    };
                    let tag = element.name();
                    let nth = match parent.children.iter_mut().find(|(t, _)| *t == tag) {
                        Some((_, n)) => {
                            *n += 1;
                            *n
                        }
                        None => {
                            parent.children.push((tag, 1));
                            1
                        }
                    };
                    let id = self.elements.len();
                    self.elements.push(Element {
                        parent: parent.element,
                        tag: tag.to_ascii_lowercase(),
                        nth,
                    });
                    let is_block = BLOCKS.contains(&tag);
                    if is_block || tag == "br" {
                        line += 1;
                    }
                    let inner = Open {
                        element: id,
                        block: if is_block { id } else { parent.block },
                        read: parent.read && !UNREAD.contains(&tag) && !is_hidden(element),
                        shown: parent.shown && tag != "template",
                        children: Vec::new(),
                    };
                    open.push(inner);
                }
                ego_tree::iter::Edge::Close(node) => {
                    if let Some(element) = node.value().as_element() {
                        open.pop();
                        if BLOCKS.contains(&element.name()) {
                            line += 1;
                        }
                    }
                }
            }
        }
    }

    fn push_text(&mut self, text: &str, run: Run) {
        if run.read {
            for (i, c) in text.char_indices() {
                let from = self.letters.len();
                fold(c, &mut self.letters);
                let made = self.letters.len() - from;
                if made == 0 {
                    continue;
                }
                let at = run.start + i;
                let whole = made != c.len_utf8();
                let goes_on = !whole
                    && self
                        .stretches
                        .last()
                        .is_some_and(|s| !s.whole && at - s.text == from - s.letters);
                if !goes_on {
                    self.stretches.push(Stretch {
                        letters: from,
                        text: at,
                        whole,
                    });
                }
            }
        }
        self.text.push_str(text);
        self.runs.push(run);
    }

    /// See [`locate_quote`].
    pub fn locate(&self, quote: &str, before: &str, after: &str) -> Lookup {
        let words = letters_of(quote);
        let (before, after) = (letters_of(before), letters_of(after));
        let hits = self.hits(&words, &before, &after);
        let around = before.chars().count() + after.chars().count();
        let Some(most) = hits.iter().map(|h| h.context).max() else {
            return Lookup::Missing;
        };
        // Even a few letters choose between two places in one page.
        let agrees = around > 0 && most >= around.min(CONTEXT_LETTERS);
        let long = words.chars().count() >= TELLING_LETTERS;
        let around = if most >= CONTEXT_LETTERS {
            Around::Agrees
        } else if around >= CONTEXT_LETTERS {
            Around::Differs
        } else {
            Around::Unknown
        };
        let found = |hit: &Hit| Lookup::Found {
            anchor: self.anchor(self.with_marks(hit.span.clone(), quote)),
            long,
            around,
        };
        if agrees {
            let mut best = hits.iter().filter(|h| h.context == most);
            if let (Some(hit), None) = (best.next(), best.next()) {
                return found(hit);
            }
        }
        // A part of a word that nothing vouches for is another word.
        let mut whole = hits
            .iter()
            .filter(|h| h.whole_words && (!agrees || h.context == most));
        match (whole.next(), whole.next()) {
            (Some(hit), None) => found(hit),
            (Some(_), Some(_)) => Lookup::Repeated { long, around },
            (None, _) => Lookup::Missing,
        }
    }

    /// Whether the text right `before` or right `after` a passage stands in the
    /// page. Then the passage was there too, before it was changed.
    pub fn surrounds(&self, before: &str, after: &str) -> bool {
        let (before, after) = (letters_of(before), letters_of(after));
        let nearest = NAMING_LETTERS - 1;
        let start = before.char_indices().rev().nth(nearest);
        let end = after.char_indices().nth(nearest);
        start.is_some_and(|(i, _)| self.letters.contains(&before[i..]))
            || end.is_some_and(|(i, c)| self.letters.contains(&after[..i + c.len_utf8()]))
    }

    /// Every place of `words`, which are letters of [`letters_of`].
    fn hits(&self, words: &str, before: &str, after: &str) -> Vec<Hit> {
        let (Some(first), Some(last)) = (words.chars().next(), words.chars().next_back()) else {
            return Vec::new();
        };
        let mut hits = Vec::new();
        let mut from = 0;
        while let Some(at) = self.letters[from..].find(words).map(|i| from + i) {
            from = at + first.len_utf8();
            let end = at + words.len();
            let start = self.text_at(at);
            let last = self.text_at(end - last.len_utf8());
            // The last letter, with the accents written after it.
            let last_len: usize = self.text[last..]
                .chars()
                .enumerate()
                .take_while(|(i, c)| *i == 0 || matches!(c, '\u{300}'..='\u{36f}'))
                .map(|(_, c)| c.len_utf8())
                .sum();
            let span = start..last + last_len;
            let agree = |here: &mut dyn Iterator<Item = char>,
                         asked: &mut dyn Iterator<Item = char>| {
                here.zip(asked).take_while(|(a, b)| a == b).count()
            };
            hits.push(Hit {
                context: agree(
                    &mut self.letters[..at].chars().rev(),
                    &mut before.chars().rev(),
                ) + agree(&mut self.letters[end..].chars(), &mut after.chars()),
                whole_words: self.is_whole_words(&span),
                span,
            });
        }
        hits
    }

    /// The character of the text that the byte `at` of the letters is from.
    fn text_at(&self, at: usize) -> usize {
        let i = self.stretches.partition_point(|s| s.letters <= at) - 1;
        let s = &self.stretches[i];
        if s.whole {
            return s.text;
        }
        let mut text = s.text + (at - s.letters);
        while !self.text.is_char_boundary(text) {
            text -= 1;
        }
        text
    }

    fn run_at(&self, at: usize) -> usize {
        self.runs.partition_point(|r| r.start <= at) - 1
    }

    fn is_whole_words(&self, span: &Range<usize>) -> bool {
        let letter_next_to = |at: usize, next: Option<(usize, char)>| {
            next.is_some_and(|(i, c)| {
                c.is_alphanumeric()
                    && self.runs[self.run_at(i)].line == self.runs[self.run_at(at)].line
            })
        };
        let visible = |(_, c): &(usize, char)| !is_format_char(*c);
        let previous = self.text[..span.start].char_indices().rev().find(visible);
        let next = self.text[span.end..]
            .char_indices()
            .map(|(i, c)| (span.end + i, c))
            .find(visible);
        !letter_next_to(span.start, previous) && !letter_next_to(span.end - 1, next)
    }

    /// `span` with the quotes, brackets and full stops that `quote` has around
    /// its letters, as far as the page has some there too.
    fn with_marks(&self, span: Range<usize>, quote: &str) -> Range<usize> {
        let reach =
            |chars: &mut dyn Iterator<Item = (usize, char)>, line: u32, mut marks: usize| {
                let mut reached = None;
                while marks > 0 {
                    match chars.next() {
                        Some((i, c))
                            if !c.is_alphanumeric()
                                && !is_space(c)
                                && self.runs[self.run_at(i)].line == line =>
                        {
                            if !is_format_char(c) {
                                marks -= 1;
                                reached = Some((i, c));
                            }
                        }
                        _ => break,
                    }
                }
                reached
            };
        let start = reach(
            &mut self.text[..span.start].char_indices().rev(),
            self.runs[self.run_at(span.start)].line,
            marks(quote.chars()),
        )
        .map_or(span.start, |(i, _)| i);
        let end = reach(
            &mut self.text[span.end..]
                .char_indices()
                .map(|(i, c)| (span.end + i, c)),
            self.runs[self.run_at(span.end - 1)].line,
            marks(quote.chars().rev()),
        )
        .map_or(span.end, |(i, c)| i + c.len_utf8());
        start..end
    }

    /// The part of `span` in the block it starts in. A snippet over two blocks
    /// is found by neither the annotator nor the resolver.
    fn in_first_block(&self, span: Range<usize>) -> Range<usize> {
        let first = self.run_at(span.start);
        let block = self.runs[first].block;
        let end = self.runs[first..]
            .iter()
            .take_while(|run| run.start < span.end)
            .find(|run| run.read && run.block != block)
            .map_or(span.end, |run| run.start);
        span.start..end
    }

    fn anchor(&self, span: Range<usize>) -> Anchor {
        let span = self.in_first_block(span);
        let first = &self.runs[self.run_at(span.start)];
        let mut snippet = String::new();
        let mut units = 0;
        let mut end = span.start;
        for (i, c) in self.text[span.clone()].char_indices() {
            let c = if is_space(c) { ' ' } else { c };
            if c == ' ' && snippet.ends_with(' ') {
                continue;
            }
            units += c.len_utf16();
            if units > SNIPPET_UNITS {
                break;
            }
            snippet.push(c);
            if c != ' ' {
                end = span.start + i;
            }
        }
        snippet.truncate(snippet.trim_end().len());
        let offset = self.text[first.start..span.start].encode_utf16().count();
        Anchor::Selection {
            css_path: self.css_path(self.element_around(span.start, end)),
            offset: u32::try_from(offset).unwrap_or(u32::MAX),
            snippet,
        }
    }

    /// The innermost element that holds the text from `start` to `last`.
    fn element_around(&self, start: usize, last: usize) -> usize {
        let runs = &self.runs[self.run_at(start)..=self.run_at(last)];
        runs.iter().fold(runs[0].element, |mut a, run| {
            let mut b = run.element;
            while a != b {
                if a > b {
                    a = self.elements[a].parent;
                } else {
                    b = self.elements[b].parent;
                }
            }
            a
        })
    }

    /// Root first, without `<body>`: comparable to `parse_css_path`.
    fn path(&self, mut element: usize) -> Vec<(String, usize)> {
        let mut path = Vec::new();
        while element != 0 {
            let e = &self.elements[element];
            path.push((e.tag.clone(), e.nth));
            element = e.parent;
        }
        path.reverse();
        path
    }

    /// As `cssPath` in the annotator writes it.
    fn css_path(&self, element: usize) -> String {
        let mut css = String::from("body");
        for (tag, nth) in self.path(element) {
            css.push_str(&format!(" > {tag}:nth-of-type({nth})"));
        }
        css
    }

    /// The text of the block that holds the words of `snippet`, however little
    /// of it they are. Of several, the one whose path is most like `path`,
    /// then the one with the least other text. A few words stand in many
    /// blocks, so they count only in the place that `path` names.
    pub(super) fn block_holding(&self, snippet: &str, path: &[(String, usize)]) -> Option<&str> {
        let words = letters_of(snippet);
        // The annotator cuts a snippet anywhere, also inside a word. A long
        // one is still itself; a short one is any word that starts like it.
        let telling = words.chars().count() >= NAMING_LETTERS;
        let mut best: Option<(f32, Reverse<usize>, &str)> = None;
        for hit in self.hits(&words, "", "") {
            if !telling && !hit.whole_words {
                continue;
            }
            let first = self.run_at(hit.span.start);
            let part = self.in_first_block(hit.span);
            let around = self.path(self.element_around(part.start, part.end - 1));
            // The annotator names the element the selection starts in.
            let here = || {
                same_place(path, &around) || same_place(path, &self.path(self.runs[first].element))
            };
            if !telling && !here() {
                continue;
            }
            let text = self.block_text(first);
            let likeness = path_similarity(path, &around);
            let better = best.is_none_or(|(l, len, _)| (likeness, Reverse(text.len())) > (l, len));
            if better {
                best = Some((likeness, Reverse(text.len()), text));
            }
        }
        best.map(|(_, _, text)| text)
    }

    /// The text around the text node `run` up to the next block on each side.
    fn block_text(&self, run: usize) -> &str {
        let block = self.runs[run].block;
        let before = self.runs[..run]
            .iter()
            .rev()
            .take_while(|r| r.block == block)
            .count();
        let after = self.runs[run..]
            .iter()
            .take_while(|r| r.block == block)
            .count();
        let start = self.runs[run - before].start;
        let end = self
            .runs
            .get(run + after)
            .map_or(self.text.len(), |r| r.start);
        self.text[start..end].trim()
    }
}

#[cfg(test)]
mod tests {
    use super::super::{fuzzy_resolve_anchor, Resolution};
    use super::*;
    use crate::markdown::render_page;

    /// What the annotator would paint for `anchor` in `html`, by its own
    /// rules: the element the path names, and the snippet as it stands there
    /// apart from white space. `None` when it would paint a box instead.
    fn painted(html: &str, anchor: &Anchor) -> Option<String> {
        let Anchor::Selection {
            css_path, snippet, ..
        } = anchor
        else {
            panic!("not a selection: {anchor:?}");
        };
        let doc = scraper::Html::parse_document(html);
        let selector = scraper::Selector::parse(css_path).expect("a valid selector");
        let element = doc.select(&selector).next()?;
        let tidy = |s: &str| {
            s.split(is_space)
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let text = tidy(&element.text().collect::<String>());
        text.contains(&tidy(snippet)).then(|| tidy(snippet))
    }

    fn css(anchor: &Anchor) -> &str {
        match anchor {
            Anchor::Selection { css_path, .. } => css_path,
            other => panic!("not a selection: {other:?}"),
        }
    }

    const LIGHTHOUSE: &str = "---\ntitle: The lighthouse\n---\n# The lighthouse\n\n\
        Serena wrote it down. Elmer never answered.\n\n\
        ## The crossing\n\n\
        \"The light went out at nine\", said Egon -- and *nobody* on\n\
        the boat believed him.\n\n\
        - The rope was wet.\n- The rope was dry by noon.\n";

    #[test]
    fn a_passage_of_a_markdown_page_is_painted_where_it_was_read() {
        let page = render_page(LIGHTHOUSE);
        // As a Kindle hands it over: other quotes, another dash, a soft
        // hyphen, a no-break space, no line break.
        let read = "\u{201c}The light went out at nine\u{201d}, said\u{a0}Egon \u{2014} and no\u{ad}body on the boat";
        let anchor = locate_quote(&page, read, "", "").expect("found");
        assert_eq!(
            painted(&page, &anchor).as_deref(),
            Some("\"The light went out at nine\", said Egon -- and nobody on the boat")
        );
        assert_eq!(
            css(&anchor),
            "body > main:nth-of-type(1) > p:nth-of-type(2)",
            "the served page has the text inside <main>"
        );
    }

    #[test]
    fn a_selection_inside_one_text_node_is_what_the_browser_would_make() {
        let page = render_page(LIGHTHOUSE);
        assert_eq!(
            locate_quote(&page, "Elmer never answered.", "", ""),
            Some(Anchor::Selection {
                css_path: "body > main:nth-of-type(1) > p:nth-of-type(1)".into(),
                offset: 22,
                snippet: "Elmer never answered.".into(),
            })
        );
        let page = "<body><p>\u{1f6a2} Egon</p></body>";
        let Some(Anchor::Selection { offset, .. }) = locate_quote(page, "Egon", "", "") else {
            panic!("found");
        };
        assert_eq!(offset, 3, "counted in UTF-16, as the browser does");
    }

    #[test]
    fn a_passage_of_an_html_page_with_words_split_by_markup() {
        let page = "<!doctype html><html><head><title>Elmer waited</title>\
            <style>p { content: \"Elmer waited\" }</style></head><body>\
            <nav><a href=\"#w\">Elmer waited</a></nav>\
            <div><h2 id=\"w\">Harbour</h2><template><p>Elmer waited</p></template>\
            <p>All night <b>E</b>lmer wa<em>it</em>ed by the co&shy;ast.</p></div>\
            <script>var s = \"Elmer waited\";</script></body></html>";
        let anchor = locate_quote(page, "Elmer waited by the coast", "", "").expect("found");
        assert_eq!(
            painted(page, &anchor).as_deref(),
            Some("Elmer waited by the co\u{ad}ast")
        );
        assert_eq!(css(&anchor), "body > div:nth-of-type(1) > p:nth-of-type(1)");
        // Neither the head, the menu, the template nor the script counts.
        assert!(locate_quote(page, "Elmer waited", "", "").is_some());
    }

    #[test]
    fn a_passage_over_two_paragraphs_is_anchored_in_the_first() {
        let page = render_page(LIGHTHOUSE);
        let anchor = locate_quote(
            &page,
            "Elmer never answered. The crossing The light",
            "",
            "",
        )
        .unwrap();
        assert_eq!(
            painted(&page, &anchor).as_deref(),
            Some("Elmer never answered.")
        );
        let list = locate_quote(&page, "rope was wet. The rope was dry", "", "").unwrap();
        assert_eq!(painted(&page, &list).as_deref(), Some("rope was wet."));
    }

    #[test]
    fn accents_written_in_two_ways_are_the_same_letters() {
        let page = "<body><p>Perche\u{301} la citta\u{300} dorme.</p></body>";
        let anchor = locate_quote(page, "Perch\u{e9} la citt\u{e0}", "", "").expect("found");
        assert_eq!(
            painted(page, &anchor).as_deref(),
            Some("Perche\u{301} la citta\u{300}")
        );
        let page = "<body><p>Perch\u{e9} la citt\u{e0} dorme.</p></body>";
        let anchor = locate_quote(page, "la citta\u{300} dorme", "", "").expect("found");
        assert_eq!(
            painted(page, &anchor).as_deref(),
            Some("la citt\u{e0} dorme")
        );
    }

    #[test]
    fn a_sentence_that_stands_twice_needs_its_surroundings() {
        let page = "<body><p>Serena closed the door. Nobody spoke. Then it rained.</p>\
            <p>Egon put out the lamp. Nobody spoke. Then it rained.</p></body>";
        assert_eq!(locate_quote(page, "Nobody spoke.", "", ""), None);
        assert_eq!(
            locate_quote(page, "Nobody spoke.", "", " Then it rained."),
            None,
            "what follows is the same at both"
        );
        assert_eq!(
            locate_quote(page, "Nobody spoke.", "Elmer slept through it all.", ""),
            None,
            "surroundings that are nowhere decide nothing"
        );
        for (before, path) in [
            ("Serena closed the door. ", "p:nth-of-type(1)"),
            ("Egon put out the lamp. ", "p:nth-of-type(2)"),
        ] {
            let anchor = locate_quote(page, "Nobody spoke.", before, "Then it rained").unwrap();
            assert!(css(&anchor).ends_with(path), "{before}: {anchor:?}");
        }
    }

    #[test]
    fn a_word_is_not_found_inside_another_one() {
        let page = "<body><p>The lighthouse was dark.</p><p>uno<br>due</p></body>";
        assert_eq!(locate_quote(page, "light", "", ""), None);
        assert!(
            locate_quote(page, "light", "The ", "house was dark").is_some(),
            "part of a word that was marked on a web page"
        );
        assert!(locate_quote(page, "due", "", "").is_some());
        assert_eq!(locate_quote(page, "\u{2014} \u{2026}", "", ""), None);
        assert_eq!(locate_quote(page, "The harbour was dark", "", ""), None);
    }

    #[test]
    fn a_long_passage_is_cut_as_the_browser_cuts_a_selection() {
        let sentence = "Elmer counted the waves until the light came back. ".repeat(9);
        let page = format!("<body><p>Serena said: {sentence}</p></body>");
        let quote = sentence.trim();
        let anchor = locate_quote(&page, quote, "", "").expect("found");
        let Anchor::Selection { snippet, .. } = &anchor else {
            panic!("{anchor:?}");
        };
        assert!(quote.starts_with(snippet.as_str()));
        assert!((190..=200).contains(&snippet.len()), "{}", snippet.len());
        assert!(painted(&page, &anchor).is_some());
    }

    #[test]
    fn a_hit_says_what_speaks_for_it() {
        let page = QuotePage::new("<body><p>Elmer rowed out and Egon stayed.</p></body>");
        let around = |quote, before| match page.locate(quote, before, "") {
            Lookup::Found { around, .. } => around,
            other => panic!("{quote}: {other:?}"),
        };
        assert_eq!(around("Egon", ""), Around::Unknown);
        assert_eq!(around("Egon", "and "), Around::Unknown);
        assert_eq!(around("Egon", "rowed out and "), Around::Agrees);
        assert_eq!(around("Egon", "a letter for "), Around::Differs);
        let long = "He read the letter twice, and then he put it into the stove with the others.";
        let page = QuotePage::new(&format!("<body><p>{long}</p></body>"));
        assert!(matches!(
            page.locate(long, "", ""),
            Lookup::Found { long: true, .. }
        ));
    }

    #[test]
    fn a_few_words_between_others_than_were_read_are_not_the_passage() {
        let html = "<body><p>Elmer rowed out and Egon stayed.</p><p>Then he read the whole \
            letter that Serena had left for him on the kitchen table, slowly.</p></body>";
        let page = QuotePage::new(html);
        let around = "Serena had written a letter for ";
        assert_eq!(locate_quote(html, "Egon", around, ""), None);
        assert!(!page.surrounds(around, "and then she went to bed early"));
        let long = "the whole letter that Serena had left for him on the kitchen table";
        assert!(
            locate_quote(html, long, around, "").is_some(),
            "so many words are no other passage, whatever is around them now"
        );
        // The passage was rewritten; what stood before it did not change.
        assert!(page.surrounds("Elmer rowed out and Egon stayed. ", ""));
    }

    #[test]
    fn what_a_page_hides_is_neither_read_nor_in_the_way() {
        let page = "<body><p hidden>Nobody spoke.</p>\
            <p>The sum <span>x²</span><span aria-hidden=\"true\">x2</span> was wrong. Nobody \
            spoke.</p></body>";
        let anchor = locate_quote(page, "The sum x² was wrong", "", "").expect("found");
        assert!(painted(page, &anchor).is_some(), "{anchor:?}");
        let anchor = locate_quote(page, "Nobody spoke.", "", "").expect("shown once");
        assert!(css(&anchor).ends_with("p:nth-of-type(2)"), "{anchor:?}");
    }

    /// The comment on "cache" does not move to the next paragraph with that
    /// word when its own is deleted.
    #[test]
    fn a_word_goes_stale_with_its_paragraph() {
        let page = |first: &str| {
            format!(
                "# Notes\n\n{first}The disk is slow, so everything in front of it matters.\n\n\
                 Later we will also need a cache for the pictures of the old catalogue.\n"
            )
        };
        let source = page("Elmer wants a cache here because every request reads the disk.\n\n");
        let anchor = locate_quote(&render_page(&source), "cache", "Elmer wants a ", "").unwrap();
        let resolve = |source: &str| {
            let (_, indexed) = crate::parser::extract_markdown(source);
            fuzzy_resolve_anchor(&indexed, &anchor)
        };
        assert_ne!(resolve(&source), Resolution::Stale);
        assert_ne!(
            resolve(&source.replace("every request", "each of them")),
            Resolution::Stale
        );
        assert_eq!(resolve(&page("")), Resolution::Stale);
    }

    /// The indexer resolves against its own DOM of a Markdown file, which has
    /// no `<main>`.
    #[test]
    fn a_located_passage_resolves_until_its_own_words_change() {
        let source = "# Log\n\nIt was late when Serena came in. The lamp was still burning on \
            the desk, and the window stood open to the sea. She did not touch anything.\n\n\
            Elmer had gone.\n";
        let anchor = locate_quote(
            &render_page(source),
            "The lamp was still burning on the desk",
            "",
            "",
        )
        .expect("found");
        let (_, indexed) = crate::parser::extract_markdown(source);
        assert_ne!(fuzzy_resolve_anchor(&indexed, &anchor), Resolution::Stale);

        let edited = source.replace("She did not touch anything", "She closed it and sat down");
        let (_, indexed) = crate::parser::extract_markdown(&edited);
        assert_ne!(fuzzy_resolve_anchor(&indexed, &anchor), Resolution::Stale);

        let rewritten = source.replace(
            "The lamp was still burning on the desk",
            "Somebody had left a wet coat",
        );
        let (_, indexed) = crate::parser::extract_markdown(&rewritten);
        assert_eq!(fuzzy_resolve_anchor(&indexed, &anchor), Resolution::Stale);
    }

    /// How kb-code asks for a line of source: no path, the whole line.
    #[test]
    fn a_line_of_source_is_not_found_in_another_line_with_its_words() {
        let page = "<p>fn main() {</p><p>    let total = add(first, second) + rest(all);</p>";
        let anchor = Anchor::Selection {
            css_path: String::new(),
            offset: 7,
            snippet: "all".into(),
        };
        assert_eq!(fuzzy_resolve_anchor(page, &anchor), Resolution::Stale);
    }

    #[test]
    fn the_block_that_holds_a_repeated_quote_is_the_one_the_path_names() {
        let page = "<body><p>First, Elmer looked at the sea for a long time that day.</p>\
            <section><p>Later, Elmer looked at the sea for a long time again.</p></section></body>";
        let anchor = Anchor::Selection {
            css_path: "body > section:nth-of-type(1) > p:nth-of-type(1)".into(),
            offset: 7,
            snippet: "Elmer looked at the sea".into(),
        };
        match fuzzy_resolve_anchor(page, &anchor) {
            Resolution::Fuzzy(text, _) => assert!(text.starts_with("Later"), "{text}"),
            other => panic!("{other:?}"),
        }
    }
}
