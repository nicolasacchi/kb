//! PLACE: where in a found document the words of a search stand.
//!
//! The passage of a hit is the one that holds the most different words of the
//! search, rare ones first, not the one around the earliest word: that is
//! nearly always the title again. For an HTML page it names the heading the
//! passage stands under and the id of that heading, which is an address in the
//! page as it is served (`?sec=` of the reader).
//!
//! Words are compared by the index's own analyzer
//! ([`kb_core::boundary_search::Analyzer`]), so case and endings count here as
//! they did when the document was found. Accents never count.
//!
//! No index, no new read of the corpus as a whole: only the hits of the page
//! being answered are looked at, each on the blocking pool.

use super::context::{
    classify_query_error, degraded_of, within_deadline, DegradedLane, QueryErrorClass,
};
use super::search::{Hit, HitSection};
use crate::state::KbHandles;
use kb_core::boundary_search::Analyzer;
use kb_core::parser::{PlacedLines, ProseSection};
use kb_core::types::KbName;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// How much of one document is looked at, in chars, so a huge one cannot make
/// a page of results do unbounded work. Generous: real documents are nowhere
/// near half a megabyte of plain text.
const SCAN_CAP_CHARS: usize = 512 * 1024;

/// The passage shown, in chars.
const PASSAGE_CHARS: usize = 240;

/// The words that count together stand within this many bytes.
const TOGETHER_BYTES: usize = 200;

/// A word cut at the edge of the passage is left out, when it is this short.
const EDGE_WORD_BYTES: usize = 24;

/// A larger source file is not read for its headings: its passage comes from
/// the indexed text, without a section.
const SOURCE_CAP_BYTES: u64 = 4 * 1024 * 1024;

/// Only the first hits of an answer are read for their headings.
const SECTIONS_MAX: usize = 50;

/// How long the passages may take when a slow corpus has used up the time of
/// the request: the others answered, and theirs must not be lost with it.
const OWN_TIME: Duration = Duration::from_secs(1);

/// The time of the passages when the caller set no deadline: a folder that
/// does not answer (a network mount) must not hold back hits already found.
/// Below the ten seconds `kb search` waits.
const UNASKED_TIME: Duration = Duration::from_secs(5);

/// More words than this in one search add nothing to a passage.
const TERMS_MAX: usize = 32;

/// The index keeps no word of this many bytes or more.
const INDEX_WORD_BYTES: usize = 40;

/// Words that say nothing about a document: a sentence typed as a question is
/// full of them, and nearly every text has them. The analyzer drops the
/// commonest English ones by itself.
const COMMON_WORDS: &str = "\
    a ad agli ai al all alla alle allo anche ancora c che chi ci col come con cosa così cui d da \
    dagli dai dal dall dalla dalle dallo degli dei del dell della delle dello di dove e è ed era \
    erano essere fra gli ha hai hanno ho i il in io l la le lei li lo loro lui ma mi mio mia ne \
    negli nei nel nell nella nelle nello noi non o ogni oppure per perché perciò più poi può qual \
    quale quali quando quanto quella quelle quelli quello questa queste questi questo qui se sei \
    si sia siamo sono sta su sua sue sugli sui sul sull sulla sulle sullo suo suoi tra tu tua tuo \
    tutti tutto un una uno v vi voi \
    about am any been being can could did do does each from had has have he her his how i its may \
    me my our she should so some than them those us we were what when where which while who whom \
    whose why would you your m re s t ve ll";

/// What a hit is told about its place.
#[derive(Debug, Default, PartialEq, Eq)]
struct Place {
    snippet: Option<String>,
    section: Option<HitSection>,
    /// Does a word of the search stand in the title or the text? `None` when
    /// that cannot be told: the text was not read to its end, or it is a digest.
    has_word: Option<bool>,
}

/// What is needed of one hit.
struct Candidate {
    title: String,
    /// The HTML file to read for its headings.
    page: Option<PathBuf>,
    /// The text as it was indexed.
    body: Option<String>,
    /// `body` is only the digest of a conversation: its words are also found
    /// by an index of what is not in there.
    digest: bool,
}

/// The words of a search.
struct Asked {
    /// As the index stores them, without the common ones, unless there are no
    /// others.
    terms: Vec<String>,
    /// Common words were typed too: a hit of the word index may be due to them.
    common: bool,
    /// The same words as typed, at the start of a longer one. The second try,
    /// for a word that was not typed to its end.
    beginnings: Option<regex::Regex>,
}

/// The index's analyzer, twice for a word with an accent. The index takes the
/// ending off before the accent, so `perché` and `perche` are two words to it;
/// the second time makes them one.
struct Words {
    first: Analyzer,
    again: Analyzer,
}

impl Words {
    fn new() -> Option<Self> {
        Some(Self {
            first: Analyzer::new().ok()?,
            again: Analyzer::new().ok()?,
        })
    }

    /// Every word of `text` as it is compared, and where it was written.
    fn each(&mut self, text: &str, mut each: impl FnMut(&str, Range<usize>)) {
        let again = &mut self.again;
        self.first.each_term(text, |term, at| {
            if text[at.clone()].is_ascii() {
                each(term, at);
            } else if let Some(plain) = again.query_terms(term).into_iter().next() {
                each(&plain, at);
            }
        });
    }

    fn of(&mut self, text: &str) -> HashSet<String> {
        let mut out = HashSet::new();
        self.each(text, |term, _| {
            out.insert(term.to_string());
        });
        out
    }

    fn common(&mut self) -> &'static HashSet<String> {
        static COMMON: OnceLock<HashSet<String>> = OnceLock::new();
        COMMON.get_or_init(|| self.of(COMMON_WORDS))
    }
}

/// Tells a word that says something about a text from the words nearly every text
/// has.
pub(super) struct Telling(Words);

impl Telling {
    pub(super) fn new() -> Option<Self> {
        Words::new().map(Self)
    }

    pub(super) fn says_something(&mut self, word: &str) -> bool {
        let common = self.0.common();
        self.0.of(word).iter().any(|term| !common.contains(term))
    }

    /// The index keeps it, so a search for it can find something.
    pub(super) fn is_kept(&mut self, word: &str) -> bool {
        !self.0.of(word).is_empty()
    }
}

/// The names that narrow a search. `error:E0502` or `std::io` is a word like any
/// other: the index was asked for it.
const ATOMS: [&str; 9] = [
    "tag", "tags", "folder", "cap", "caps", "since", "category", "status", "severity",
];

/// `tag:rust` narrows a search, it is not looked for.
pub(super) fn is_atom(word: &str) -> bool {
    word.split_once(':').is_some_and(|(name, value)| {
        ATOMS.iter().any(|a| a.eq_ignore_ascii_case(name))
            && !value.is_empty()
            && !value.starts_with(':')
    })
}

impl Asked {
    /// `None` when there is nothing to look for in a text.
    fn new(typed: &str) -> Option<Self> {
        let mut compare = Words::new()?;
        let words: Vec<&str> = typed.split_whitespace().filter(|w| !is_atom(w)).collect();
        let all = compare.of(&words.join(" "));
        let common = compare.common();
        let mut terms: Vec<String> = all.difference(common).cloned().collect();
        let mut has_common = terms.len() < all.len();
        if terms.is_empty() {
            terms = all.into_iter().collect();
            has_common = false;
        }
        terms.sort();
        terms.truncate(TERMS_MAX);
        let beginnings: Vec<String> = words
            .iter()
            .flat_map(|w| w.split(|c: char| !c.is_alphanumeric()))
            .filter(|w| !w.is_ascii() || w.len() >= 3)
            .filter(|w| {
                w.len() >= INDEX_WORD_BYTES || compare.of(w).iter().any(|t| terms.contains(t))
            })
            .take(TERMS_MAX)
            // Some scripts put no space between words.
            .map(|w| match w.is_ascii() {
                true => format!(r"\b{w}"),
                false => regex::escape(w),
            })
            .collect();
        let beginnings = (!beginnings.is_empty())
            .then(|| {
                regex::RegexBuilder::new(&beginnings.join("|"))
                    .case_insensitive(true)
                    .build()
                    .ok()
            })
            .flatten();
        (!terms.is_empty() || beginnings.is_some()).then_some(Self {
            terms,
            common: has_common,
            beginnings,
        })
    }

    fn stands_in(&self, compare: &mut Words, text: &str) -> bool {
        let mut found = false;
        compare.each(text, |term, _| {
            found = found || self.terms.iter().any(|t| t == term);
        });
        found || self.beginnings.as_ref().is_some_and(|b| b.is_match(text))
    }
}

/// The text under one heading.
#[derive(Debug, Default, PartialEq, Eq)]
struct Part {
    text: String,
    section: Option<HitSection>,
    /// The words of the heading count for all that stands under it. Empty when
    /// `section` is a heading further up; the nearer one is then in `text`.
    heading: String,
}

/// At most `cap` chars of `text`, and whether that is less than all.
fn cap_to_chars(text: &str, cap: usize) -> (&str, bool) {
    // A char is at least a byte, so a short text need not be counted.
    if text.len() <= cap {
        return (text, false);
    }
    match text.char_indices().nth(cap) {
        Some((i, _)) => (&text[..i], true),
        None => (text, false),
    }
}

/// Runs of whitespace become one space, the ends are trimmed.
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn same_words(a: &str, b: &str) -> bool {
    a.split_whitespace().eq(b.split_whitespace())
}

/// An indexed text begins with its own title, which every hit shows already.
/// Whitespace does not count: the index puts a space where the markup of a
/// heading breaks it.
fn without_title<'a>(body: &'a str, title: &str) -> &'a str {
    let mut written = body.char_indices().filter(|(_, c)| !c.is_whitespace());
    let mut end = 0;
    for want in title.chars().filter(|c| !c.is_whitespace()) {
        match written.next() {
            Some((i, c)) if c == want => end = i + c.len_utf8(),
            _ => return body,
        }
    }
    let rest = &body[end..];
    match rest.chars().next() {
        Some(c) if c.is_alphanumeric() => body,
        _ => rest,
    }
}

/// An entry of a list of contents, without its number.
fn bare(line: &str) -> &str {
    line.trim_start_matches(|c: char| !c.is_alphabetic())
        .trim_end()
}

/// The page cut at its headings. Left out: the title, navigation, and lines
/// that only repeat a heading.
fn parts_of(page: &PlacedLines, title: &str) -> Vec<Part> {
    let in_nav = |line: usize| page.nav.iter().any(|r| r.contains(&line));
    // Two headings can have one id. The browser goes to the first of them.
    let mut first: HashMap<&str, usize> = HashMap::new();
    for s in &page.sections {
        first.entry(s.id.as_str()).or_insert(s.start_line);
    }
    let sections: Vec<&ProseSection> = page
        .sections
        .iter()
        .filter(|s| !in_nav(s.start_line))
        .collect();
    let named: HashSet<&str> = sections
        .iter()
        .map(|s| bare(&s.title))
        .filter(|t| !t.is_empty())
        .collect();
    // The heading of the page: it is the title, and it stands at the top.
    let is_top =
        |k: usize| (k == 0 && sections[k].level == 1) || same_words(&sections[k].title, title);
    let has_address =
        |k: usize| first.get(sections[k].id.as_str()) == Some(&sections[k].start_line);
    let section = |k: usize| HitSection {
        id: sections[k].id.clone(),
        heading: sections[k].title.clone(),
    };

    let mut parts = vec![Part::default()];
    let mut next = 0;
    let mut bytes = 0;
    for (at, line) in page.lines.iter().enumerate() {
        if bytes > SCAN_CAP_CHARS {
            break;
        }
        let before = next;
        while sections.get(next).is_some_and(|s| s.start_line <= at) {
            next += 1;
        }
        if next > before {
            // Of one heading inside another, the inner one.
            let k = next - 1;
            let s = sections[k];
            let mut part = Part::default();
            if is_top(k) {
                // Nothing to name.
            } else if has_address(k) {
                part.section = Some(section(k));
                part.heading = s.title.clone();
            } else {
                // The nearest heading above it that has an address.
                let mut level = s.level;
                for up in (0..k).rev() {
                    if sections[up].level >= level {
                        continue;
                    }
                    level = sections[up].level;
                    if is_top(up) {
                        break;
                    }
                    if has_address(up) {
                        part.section = Some(section(up));
                        break;
                    }
                }
                part.text.push_str(line);
            }
            parts.push(part);
            continue;
        }
        if in_nav(at) || same_words(line, title) || named.contains(bare(line)) {
            continue;
        }
        if let Some(part) = parts.last_mut() {
            if !part.text.is_empty() {
                part.text.push(' ');
            }
            part.text.push_str(line);
            bytes += line.len() + 1;
        }
    }
    parts
}

/// The place with the most different words: which part, and where in its text.
/// No range when only the heading has them.
fn best_place(
    compare: &mut Words,
    asked: &Asked,
    parts: &[Part],
) -> Option<(usize, Option<Range<usize>>)> {
    let n = asked.terms.len();
    let index: HashMap<&str, usize> = asked
        .terms
        .iter()
        .enumerate()
        .map(|(i, t)| (t.as_str(), i))
        .collect();
    let mut counts = vec![0usize; n];
    /// Which words the heading of a part has, and where the others stand.
    struct Seen {
        heading: Vec<bool>,
        words: Vec<(Range<usize>, usize)>,
    }
    let mut seen: Vec<Seen> = Vec::with_capacity(parts.len());
    for part in parts {
        let mut heading = vec![false; n];
        let mut words = Vec::new();
        compare.each(&part.heading, |term, _| {
            if let Some(&i) = index.get(term) {
                heading[i] = true;
                counts[i] += 1;
            }
        });
        compare.each(&part.text, |term, at| {
            if let Some(&i) = index.get(term) {
                words.push((at, i));
                counts[i] += 1;
            }
        });
        seen.push(Seen { heading, words });
    }
    // Between half and one: two words always count more than a single one, and
    // of as many words the rarer ones win.
    let weight: Vec<f64> = counts
        .iter()
        .map(|&c| 0.5 + 0.5 / (1.0 + (c.max(1) as f64).ln()))
        .collect();
    // A word of the heading counts for the whole section, and a little more
    // than the same word anywhere else. A passage that shows it itself comes
    // before one that does not.
    let value = |heading: &[bool], inside: &[usize]| -> f64 {
        (0..n)
            .map(|i| {
                let (h, w) = (heading[i], inside[i] > 0);
                let mut share = 0.0;
                if h || w {
                    share += 1.0;
                }
                if h {
                    share += 0.25;
                }
                if w {
                    share += 0.01;
                }
                share * weight[i]
            })
            .sum()
    };

    let mut best: Option<(f64, usize, Option<Range<usize>>)> = None;
    let mut offer = |value: f64, part: usize, at: Option<Range<usize>>| {
        // The first of equals.
        if value > best.as_ref().map_or(0.0, |b| b.0) + 1e-9 {
            best = Some((value, part, at));
        }
    };
    for (p, Seen { heading, words }) in seen.iter().enumerate() {
        let mut inside = vec![0usize; n];
        offer(value(heading, &inside), p, None);
        let mut from = 0;
        for (to, (at, i)) in words.iter().enumerate() {
            inside[*i] += 1;
            while from < to
                && (inside[words[from].1] > 1 || at.end - words[from].0.start > TOGETHER_BYTES)
            {
                inside[words[from].1] -= 1;
                from += 1;
            }
            offer(
                value(heading, &inside),
                p,
                Some(words[from].0.start..at.end),
            );
        }
    }
    if let Some((_, part, at)) = best {
        return Some((part, at));
    }
    let beginnings = asked.beginnings.as_ref()?;
    parts.iter().enumerate().find_map(|(p, part)| {
        if let Some(m) = beginnings.find(&part.text) {
            return Some((p, Some(m.range())));
        }
        beginnings.is_match(&part.heading).then_some((p, None))
    })
}

/// The passage around `at`, or the beginning of `text`. An ellipsis stands
/// where the text of the section goes on; `more`: there is text behind `text`.
fn passage(text: &str, at: Option<Range<usize>>, more: bool) -> Option<String> {
    let at = at.unwrap_or(0..0);
    let before = PASSAGE_CHARS.saturating_sub(text[at.clone()].chars().count()) / 2;
    let mut start = match before {
        0 => at.start,
        n => text[..at.start]
            .char_indices()
            .rev()
            .nth(n - 1)
            .map_or(0, |(i, _)| i),
    };
    let after = PASSAGE_CHARS.saturating_sub(text[start..at.end].chars().count());
    let mut end = text[at.end..]
        .char_indices()
        .nth(after)
        .map_or(text.len(), |(i, _)| at.end + i);
    // Half a word at an edge reads badly.
    if start > 0 && !text[..start].ends_with(char::is_whitespace) {
        if let Some(i) = text[start..at.start].find(char::is_whitespace) {
            if i <= EDGE_WORD_BYTES {
                start += i;
            }
        }
    }
    if end < text.len() && !text[end..].starts_with(char::is_whitespace) {
        if let Some(i) = text[at.end..end].rfind(char::is_whitespace) {
            if end - (at.end + i) <= EDGE_WORD_BYTES {
                end = at.end + i;
            }
        }
    }
    let shown = one_line(&text[start..end]);
    if shown.is_empty() {
        return None;
    }
    let lead = if text[..start].trim().is_empty() {
        ""
    } else {
        "… "
    };
    let tail = if more || !text[end..].trim().is_empty() {
        " …"
    } else {
        ""
    };
    Some(format!("{lead}{shown}{tail}"))
}

fn is_page(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"))
}

fn read_page(path: &Path) -> Option<PlacedLines> {
    if std::fs::metadata(path).ok()?.len() > SOURCE_CAP_BYTES {
        return None;
    }
    let html = std::fs::read_to_string(path).ok()?;
    Some(kb_core::parser::text_blocks_placed(&html))
}

/// Reads a file: never on an async thread.
fn place(asked: &Asked, hit: &Candidate) -> Place {
    let Some(mut compare) = Words::new() else {
        return Place::default();
    };
    let (body, cut) = hit
        .body
        .as_deref()
        .map(|b| cap_to_chars(b, SCAN_CAP_CHARS))
        .unwrap_or_default();
    let (mut parts, more) = match hit.page.as_deref().and_then(read_page) {
        Some(page) => (parts_of(&page, &hit.title), false),
        // Nothing names a heading of a text that is no page (Markdown gets its
        // ids when it is rendered).
        None => (
            vec![Part {
                text: without_title(body, &hit.title).to_string(),
                ..Part::default()
            }],
            cut,
        ),
    };
    if let Some((p, at)) = best_place(&mut compare, asked, &parts) {
        let part = parts.swap_remove(p);
        return Place {
            snippet: passage(&part.text, at, more)
                .or_else(|| Some(part.heading).filter(|h| !h.is_empty())),
            section: part.section,
            has_word: Some(true),
        };
    }
    // The title, a list of contents and a common word alone make no passage,
    // but the first two are words of the document.
    let has_word =
        if asked.stands_in(&mut compare, &hit.title) || asked.stands_in(&mut compare, body) {
            Some(true)
        } else if hit.body.is_none() || cut || hit.digest {
            None
        } else {
            Some(false)
        };
    Place {
        has_word,
        ..Place::default()
    }
}

/// Put what was found out on the hits. Answers the corpora where it could not
/// be found out: their hits are there, without a passage.
fn fill(
    asked: &Asked,
    hits: &mut [Hit],
    kbs: &[String],
    places: Vec<Result<Place, QueryErrorClass>>,
    mut failed: BTreeMap<String, QueryErrorClass>,
) -> Vec<DegradedLane> {
    for ((hit, kb), found) in hits.iter_mut().zip(kbs).zip(places) {
        match found {
            Ok(place) => {
                hit.by_meaning = hit.vec_rank.is_some()
                    && place.has_word == Some(false)
                    && (hit.bm25_rank.is_none() || asked.common);
                hit.snippet = place.snippet;
                hit.section = place.section;
            }
            Err(class) => {
                failed.entry(kb.clone()).or_insert(class);
            }
        }
    }
    failed
        .into_iter()
        .map(|(kb, class)| degraded_of(&kb, "search.place", class))
        .collect()
}

/// Set `snippet`, `section` and `by_meaning` of every hit of an answer that is
/// already cut to its page. `one` is the corpus of a hit that names none.
/// Changes neither the hits nor their order.
pub(super) async fn mark_places(
    state: &KbHandles,
    q: &str,
    one: Option<&KbName>,
    deadline: Option<Instant>,
    hits: &mut [Hit],
) -> Vec<DegradedLane> {
    if hits.is_empty() {
        return Vec::new();
    }
    let Some(asked) = Asked::new(q).map(Arc::new) else {
        return Vec::new();
    };
    let now = Instant::now();
    let deadline = Some(deadline.map_or(now + UNASKED_TIME, |d| d.max(now + OWN_TIME)));
    let kbs: Vec<String> = hits
        .iter()
        .map(|h| match (&h.kb, one) {
            (Some(kb), _) => kb.clone(),
            (None, Some(kb)) => kb.to_string(),
            (None, None) => String::new(),
        })
        .collect();

    // The bodies, one round trip for each corpus. An id is only unique inside
    // its corpus.
    let mut ids: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (hit, kb) in hits.iter().zip(&kbs) {
        ids.entry(kb.as_str()).or_default().push(hit.id.clone());
    }
    type Bodies = Result<Vec<(String, String)>, QueryErrorClass>;
    let mut reads: Vec<super::CorpusFut<'_, (&str, Bodies)>> = Vec::new();
    for (name, ctx) in state.kbs.iter() {
        let Some(ids) = ids.remove(name.as_str()) else {
            continue;
        };
        reads.push(Box::pin(async move {
            let read = within_deadline(deadline, ctx.storage.get_bodies_by_ids(ids)).await;
            let rows = match read {
                Ok(Ok(rows)) => Ok(rows),
                Ok(Err(e)) => {
                    tracing::warn!(kb = %name, error = %e, "search: the text of the hits could not be read");
                    Err(classify_query_error(&e.to_string()))
                }
                Err(()) => Err(QueryErrorClass::Timeout),
            };
            (name.as_str(), rows)
        }));
    }
    let mut failed: BTreeMap<String, QueryErrorClass> = BTreeMap::new();
    let mut bodies: HashMap<(String, String), String> = HashMap::new();
    for (kb, rows) in super::buffered_join(reads, state.fanout_cap).await {
        match rows {
            Ok(rows) => bodies.extend(
                rows.into_iter()
                    .map(|(id, body)| ((kb.to_string(), id), body)),
            ),
            Err(class) => {
                failed.insert(kb.to_string(), class);
            }
        }
    }

    let mut looks: Vec<super::CorpusFut<'_, Result<Place, QueryErrorClass>>> = Vec::new();
    for (n, (hit, kb)) in hits.iter().zip(&kbs).enumerate() {
        let path = PathBuf::from(&hit.path);
        // A transcript is one long page without a heading of its own.
        let transcript = hit.kb_category.as_deref() == Some("memory-session");
        let candidate = Candidate {
            title: hit.title.clone(),
            page: (n < SECTIONS_MAX && !transcript && is_page(&path)).then_some(path),
            body: bodies.remove(&(kb.clone(), hit.id.clone())),
            digest: transcript,
        };
        let asked = asked.clone();
        looks.push(Box::pin(async move {
            let look =
                async move { tokio::task::spawn_blocking(move || place(&asked, &candidate)).await };
            match within_deadline(deadline, look).await {
                Ok(Ok(place)) => Ok(place),
                Ok(Err(_)) => Err(QueryErrorClass::Other),
                Err(()) => Err(QueryErrorClass::Timeout),
            }
        }));
    }
    let places = super::buffered_join(looks, state.fanout_cap).await;
    fill(&asked, hits, &kbs, places, failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The place of `query` in an HTML page, read from a file as a search does.
    fn in_page(query: &str, title: &str, html: &str) -> Place {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("page.html");
        std::fs::write(&path, html).unwrap();
        let body = kb_core::parser::extract(html).body;
        look(query, title, Some(path), &body)
    }

    fn in_text(query: &str, title: &str, body: &str) -> Place {
        look(query, title, None, body)
    }

    fn look(query: &str, title: &str, page: Option<PathBuf>, body: &str) -> Place {
        place(
            &Asked::new(query).expect("words"),
            &Candidate {
                title: title.into(),
                page,
                body: Some(body.into()),
                digest: false,
            },
        )
    }

    fn snippet(query: &str, body: &str) -> Option<String> {
        in_text(query, "", body).snippet
    }

    fn section(p: &Place) -> Option<(&str, &str)> {
        p.section
            .as_ref()
            .map(|s| (s.id.as_str(), s.heading.as_str()))
    }

    #[test]
    fn a_word_that_says_nothing_does_not_choose_the_passage() {
        let body = format!(
            "Il diario di viaggio di un inverno. {} La manutenzione del furgone è cara.",
            "pagina bianca ".repeat(60)
        );
        let shown = snippet("costo della manutenzione di un furgone", &body).unwrap();
        assert!(shown.contains("manutenzione del furgone"), "{shown}");
        // English words of a question that the analyzer keeps.
        let body = format!(
            "How we should have done it. {} The backup runs at night.",
            "blank page ".repeat(60)
        );
        let shown = snippet("how should we run the backup", &body).unwrap();
        assert!(shown.contains("backup runs"), "{shown}");
    }

    #[test]
    fn more_different_words_win_then_the_rarer_ones() {
        let filler = "blank page ".repeat(60);
        let body = format!(
            "cache cache cache. {filler} cache and proxy here. {filler} cache, proxy and heron."
        );
        let shown = snippet("heron proxy cache", &body).unwrap();
        assert!(shown.contains("proxy and heron"), "{shown}");
        // One word each: the rarer one.
        let body = format!("cache one. {filler} cache two. {filler} a heron stood.");
        let shown = snippet("cache heron", &body).unwrap();
        assert!(shown.contains("heron stood"), "{shown}");
    }

    #[test]
    fn accents_case_and_endings_do_not_matter() {
        let body = "La città è piena. The REPORTS were filed.";
        for query in ["citta", "CITTÀ", "report", "reporting"] {
            assert!(snippet(query, body).is_some(), "{query}");
        }
        // The index takes `e` off the end of one of these and not of the other.
        assert!(snippet("cliche", "un cliché vecchio").is_some());
        assert!(snippet("cliché", "un cliche vecchio").is_some());
    }

    #[test]
    fn a_word_that_was_not_typed_to_its_end_is_still_shown() {
        let shown = snippet("dhammap", "Verses of the Dhammapada in a row").unwrap();
        assert!(shown.contains("Dhammapada"), "{shown}");
        // Inside a word is no beginning of one.
        assert_eq!(snippet("ample", "one example"), None);
        // No spaces between words here.
        assert!(snippet("東京", "私は東京に住む").is_some());
    }

    #[test]
    fn an_atom_is_not_looked_for_and_an_address_is() {
        assert!(Asked::new("tag:rust category:incident").is_none());
        assert!(Asked::new("").is_none());
        let body = "the KbName::new constructor, see http://example.test/handbook";
        assert!(snippet("KbName::new", body).is_some());
        assert!(snippet("http://example.test/handbook", body).is_some());
        assert!(snippet("error:E0502", "the compiler said E0502 here").is_some());
        assert!(snippet("tag:constructor heron", body).is_none());
    }

    #[test]
    fn the_passage_is_cut_between_words_and_says_so() {
        let long = "àèìòù ".repeat(80);
        let shown = snippet("heron", &format!("{long}heron {long}")).unwrap();
        assert!(shown.starts_with("… àèìòù "), "{shown}");
        assert!(shown.ends_with(" àèìòù …"), "{shown}");
        assert!(shown.chars().count() <= PASSAGE_CHARS + 4, "{shown}");
        assert_eq!(
            snippet("heron", "a  heron\n\nin the   pond").as_deref(),
            Some("a heron in the pond")
        );
        // Longer than the passage, without one space.
        let run = "🎉".repeat(400);
        assert!(snippet("heron", &format!("{run} heron {run}")).is_some());
    }

    #[test]
    fn a_text_longer_than_what_is_looked_at_is_cut_on_a_char() {
        let text = "🎉".repeat(10);
        assert_eq!(cap_to_chars(&text, 3), ("🎉🎉🎉", true));
        assert_eq!(cap_to_chars(&text, 10), (text.as_str(), false));
    }

    #[test]
    fn a_passage_names_the_heading_it_stands_under() {
        let html = "<title>Guide</title><h1>Guide</h1><p>All about storage.</p>\
             <h2 id=\"restore\">Restore from backup</h2><p>Stop the daemon first.</p>\
             <h2>Limits</h2><p>Nothing here.</p><h4>Size</h4><p>One heron at most.</p>";
        // Only the heading has the words: what stands under it is shown.
        let p = in_page("backup restore", "Guide", html);
        assert_eq!(section(&p), Some(("restore", "Restore from backup")));
        assert_eq!(p.snippet.as_deref(), Some("Stop the daemon first."));
        // A smaller heading has no address: the one above it.
        let p = in_page("heron", "Guide", html);
        assert_eq!(section(&p), Some(("kb-h-limits", "Limits")));
        assert!(p.snippet.unwrap().contains("Size One heron"));
        // Under the title the page opens at the top anyway.
        let p = in_page("storage", "Guide", html);
        assert_eq!(section(&p), None);
        assert_eq!(p.snippet.as_deref(), Some("All about storage."));
    }

    #[test]
    fn a_list_of_contents_is_not_the_place() {
        let entries = "<ul><li><a>1. Restore from backup</a></li><li>Limits</li></ul>";
        let rest = "<h2>1. Restore from backup</h2><p>Copy the folder.</p><h2>Limits</h2>";
        for contents in [
            format!("<nav><h2>Contents: backup, restore</h2>{entries}<p>restore backup</p></nav>"),
            format!("<div>{entries}</div>"),
        ] {
            let html = format!("<h1>Guide</h1>{contents}<p>Text.</p>{rest}");
            let p = in_page("restore backup", "Guide", &html);
            assert_eq!(p.snippet.as_deref(), Some("Copy the folder."), "{html}");
            let id = "kb-h-1-restore-from-backup";
            assert_eq!(section(&p), Some((id, "1. Restore from backup")));
        }
    }

    #[test]
    fn of_two_headings_with_one_id_only_the_first_is_an_address() {
        let html = "<h1>Guide</h1><h2>Linux</h2><h3>Setup</h3><p>apt</p>\
             <h2>Phone</h2><h3>Setup</h3><p>a heron</p><h2>Setup</h2><p>an egret</p>";
        let p = in_page("apt", "Guide", html);
        assert_eq!(section(&p), Some(("kb-h-setup", "Setup")));
        let p = in_page("heron", "Guide", html);
        assert_eq!(section(&p), Some(("kb-h-phone", "Phone")));
        assert_eq!(p.snippet.as_deref(), Some("Setup a heron"));
        assert_eq!(section(&in_page("egret", "Guide", html)), None);
    }

    #[test]
    fn a_title_alone_is_a_word_but_no_passage() {
        let p = in_text("heron", "The heron", "The heron A bird of the pond.");
        assert_eq!((p.snippet, p.has_word), (None, Some(true)));
        let p = in_page(
            "heron",
            "The heron",
            "<h1>The <b>heron</b></h1><p>A bird.</p>",
        );
        assert_eq!((p.snippet, p.has_word), (None, Some(true)));
        // `The heron` is not the beginning of this one.
        assert_eq!(
            without_title("The herons fly", "The heron"),
            "The herons fly"
        );
        assert_eq!(without_title("The h eron: fly", "The heron"), ": fly");
    }

    #[test]
    fn a_page_that_cannot_be_read_has_its_passage_from_the_index() {
        let gone = PathBuf::from("no-such-folder/page.html");
        let p = look("heron", "Pond", Some(gone), "Pond a heron stood");
        assert_eq!(p.snippet.as_deref(), Some("a heron stood"));
        assert_eq!(p.section, None);
    }

    fn found(bm25: Option<u32>, vec: Option<u32>) -> Hit {
        Hit {
            bm25_rank: bm25,
            vec_rank: vec,
            ..Hit::default()
        }
    }

    #[test]
    fn by_meaning_is_said_only_when_no_word_stands_there() {
        let by_meaning = |query: &str, body: &str, bm25, vec| {
            let asked = Asked::new(query).unwrap();
            let mut hits = [found(bm25, vec)];
            let place = in_text(query, "Pond", body);
            let lanes = fill(
                &asked,
                &mut hits,
                &["docs".into()],
                vec![Ok(place)],
                BTreeMap::new(),
            );
            assert!(lanes.is_empty());
            hits[0].by_meaning
        };
        assert!(by_meaning("heron", "a bird stood", None, Some(0)));
        // The word index did not return it, but the word is there.
        assert!(!by_meaning("heron", "a heron stood", None, Some(0)));
        assert!(!by_meaning("pond", "a bird stood", None, Some(0)));
        // Found by its words alone.
        assert!(!by_meaning("heron", "a bird stood", Some(0), None));
        // The word index has a reason of its own, such as a wrong letter.
        assert!(!by_meaning("herom", "a heron stood", Some(0), Some(0)));
        // Its reason was `della`.
        assert!(by_meaning(
            "vita della rana",
            "il becco della gru",
            Some(3),
            Some(0)
        ));
    }

    #[test]
    fn a_text_that_was_not_read_is_not_called_found_by_meaning() {
        let unread = Candidate {
            title: "Pond".into(),
            page: None,
            body: None,
            digest: false,
        };
        let asked = Asked::new("heron").unwrap();
        assert_eq!(place(&asked, &unread).has_word, None);
        // What a tool printed is searched too, and it is not in the digest.
        let conversation = Candidate {
            body: Some("Asked for a bird".into()),
            digest: true,
            ..unread
        };
        assert_eq!(place(&asked, &conversation).has_word, None);
    }

    #[test]
    fn a_corpus_whose_places_are_late_is_named_once() {
        let asked = Asked::new("heron").unwrap();
        let mut hits = [
            found(Some(0), None),
            found(Some(1), None),
            found(Some(2), None),
        ];
        let kbs = ["slow", "slow", "quick"].map(String::from);
        let places = vec![
            Err(QueryErrorClass::Timeout),
            Err(QueryErrorClass::Timeout),
            Ok(in_text("heron", "", "a heron stood")),
        ];
        let lanes = fill(&asked, &mut hits, &kbs, places, BTreeMap::new());
        assert_eq!(
            lanes,
            [degraded_of(
                "slow",
                "search.place",
                QueryErrorClass::Timeout
            )]
        );
        assert_eq!(hits[0].snippet, None);
        assert_eq!(hits[2].snippet.as_deref(), Some("a heron stood"));
    }
}
