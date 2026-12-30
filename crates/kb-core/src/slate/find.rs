//! Words looked for in the posts of boards, archives included.
//!
//! No index: posts are few and short, so the ledgers are read when somebody
//! asks. First the posts that have every word; only when there is none, those
//! with some of the words ([`Found::some`]), the rare words counting more.
//!
//! What a hit is:
//! - an edited post is ONE hit, shown as its newest version. When only an older
//!   version has the words, [`FoundPost::older`] names it;
//! - a post that a rotation carried over is on two ledgers and is one hit
//!   ([`Board::new`]);
//! - a post that was dropped or closed is a hit and says so, with the line of
//!   the post that ended it: what was tried and given up is worth finding;
//! - an answer, a `done` and a `drop` are hits of their own and name the post
//!   they are about. A mark counts only with words of its own.
//!
//! Secrets are taken out BEFORE anything is compared. A search must not be a
//! way to ask whether a post holds a certain secret.
//!
//! Pure like the rest of the engine: no file, no clock. It moves no cursor.
//! Nothing here is `Debug`, so neither words nor posts reach a log by accident.

use super::*;
use crate::find_words::{Asked, Folded};
use crate::invisible::is_format_char;
use crate::session_scrub::scrub_growing;
use std::cmp::Reverse;
use std::ops::Range;

/// Characters of an extract, and how many of them stand before the first word.
const EXTRACT_CHARS: usize = 240;
const EXTRACT_BEFORE: usize = 60;

/// A word is rare when at most one post in this many has it.
const RARE_ONE_IN: usize = 20;

/// One board: its ledger, and its archives when it was rotated.
pub struct Board {
    slug: SlateSlug,
    live: Vec<Post>,
    /// The posts of every generation, each once, by number. `None`: there is
    /// no archive, and `live` is all.
    every: Option<Vec<Post>>,
}

impl Board {
    /// A carried line is a copy; the original in the archive wins. The copy
    /// counts only when that archive is not among `archives`.
    pub fn new(slug: SlateSlug, live: Vec<Post>, archives: Vec<Vec<Post>>) -> Self {
        if archives.iter().all(Vec::is_empty) {
            return Self {
                slug,
                live,
                every: None,
            };
        }
        let mut once: BTreeMap<(u64, String), Post> = BTreeMap::new();
        for post in live.iter().cloned().chain(archives.into_iter().flatten()) {
            let key = (post.seq, post.id.clone());
            let better = once
                .get(&key)
                .is_none_or(|have| have.carried.is_some() && post.carried.is_none());
            if better {
                once.insert(key, post);
            }
        }
        Self {
            slug,
            live,
            every: Some(once.into_values().collect()),
        }
    }

    fn posts(&self) -> &[Post] {
        self.every.as_deref().unwrap_or(&self.live)
    }

    /// The text of every post that a search looks at, without secrets.
    pub fn each_text(&self, mut each: impl FnMut(&str)) {
        for post in self.posts().iter().filter(|p| has_words(p)) {
            let parts: Vec<String> = parts(post).into_iter().map(|(_, text)| text).collect();
            each(&parts.join("\n"));
        }
    }
}

/// Which posts are looked at. The newest version of a post decides.
#[derive(Default)]
pub struct Only {
    /// The harness that wrote it.
    pub tool: Option<String>,
    /// Included.
    pub since: Option<i64>,
    /// Not included.
    pub until: Option<i64>,
}

impl Only {
    fn takes(&self, p: &Post) -> bool {
        self.tool.as_ref().is_none_or(|t| *t == p.prov.harness)
            && self.since.is_none_or(|t| p.at >= t)
            && self.until.is_none_or(|t| p.at < t)
    }
}

/// Where in a post words were found.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FoundIn {
    Line,
    Body,
    Failed,
    Abandoned,
    Subject,
    Topic,
}

// `replaced`: an older status line of its topic. `lapsed`: a take whose session
// went silent. An answer, a done and a drop are `open` unless dropped.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FoundState {
    Open,
    Answered,
    Closed,
    Replaced,
    Lapsed,
    Dropped,
}

// Another post, in one line.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize)]
pub struct FoundBrief {
    pub seq: u64,
    pub kind: Kind,
    pub line: String,
    pub who: Who,
    pub at: i64,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize)]
pub struct FoundExtract {
    pub part: FoundIn,
    pub text: String,
}

// One post that was found. Every text in it is without secrets.
//
// `open_at`: the number at which the board can be opened, because it draws a
// card there: the post itself, or for an answer, a done or a mark the post it
// is about. Absent: the board does not draw it, so show it where it was found.
// `archived`: it is not on the present ledger. `extract`: where the words are,
// when they are not all in `line`. `words`: the found words as they are written
// there, for marking. `older`: the number of the older version that has the
// words. `about`: what an answer, a done, a drop or a mark is about. `ended`:
// the post that answered, closed, replaced or dropped this one.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize)]
pub struct FoundPost {
    pub board: String,
    pub seq: u64,
    pub kind: Kind,
    pub state: FoundState,
    pub archived: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub open_at: Option<u64>,
    pub line: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub extract: Option<FoundExtract>,
    pub words: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub older: Option<u64>,
    pub who: Who,
    pub at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub topic: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub subject: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub failed: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub abandoned: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub about: Option<FoundBrief>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub ended: Option<FoundBrief>,
}

/// The answer. One of the two lists is always empty.
pub struct Found {
    /// Posts with every word: those that have them all in the line first, then
    /// the newest.
    pub all: Vec<FoundPost>,
    /// Posts with some of the words, when none has them all.
    pub some: Vec<FoundPost>,
    /// There are more than were asked for.
    pub more: bool,
}

/// A post that has at least one of the words.
struct Hit {
    board: usize,
    /// Places in [`Board::posts`]: the version that is shown, and the one that
    /// has the words.
    shown: usize,
    matched: usize,
    look: Look,
}

struct Look {
    /// For each word, whether the post has it.
    has: Vec<bool>,
    /// How many of them are in the line.
    in_line: usize,
}

impl Look {
    fn at(asked: &Asked, p: &Post) -> Self {
        let mut look = Self {
            has: Vec::new(),
            in_line: 0,
        };
        for (part, text) in parts(p) {
            let there = places(asked, &text);
            if part == FoundIn::Line {
                look.in_line = there.iter().flatten().count();
            }
            look.has.resize(there.len(), false);
            for (has, place) in look.has.iter_mut().zip(&there) {
                *has |= place.is_some();
            }
        }
        look
    }

    fn count(&self) -> usize {
        self.has.iter().filter(|h| **h).count()
    }

    fn all(&self) -> bool {
        self.count() == self.has.len()
    }
}

/// One question to many boards. The caller reads the files and gives them one
/// by one ([`Self::read`]), so it can stop when the time is over.
pub struct BoardSearch {
    asked: Asked,
    only: Only,
    boards: Vec<Board>,
    /// Posts that were looked at, each once however often it was edited.
    looked: usize,
    hits: Vec<Hit>,
}

impl BoardSearch {
    pub fn new(asked: Asked, only: Only) -> Self {
        Self {
            asked,
            only,
            boards: Vec::new(),
            looked: 0,
            hits: Vec::new(),
        }
    }

    pub fn read(&mut self, board: Board) {
        {
            let posts = board.posts();
            let d = Derived::build(posts, 0, &LivePolicy::default(), &[]);
            let mut chains: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
            for (i, p) in posts.iter().enumerate().filter(|(_, p)| has_words(p)) {
                chains.entry(d.chain_root(p.seq)).or_default().push(i);
            }
            for chain in chains.values() {
                let Some(shown) = newest(&d, chain) else {
                    continue;
                };
                if !self.only.takes(&posts[shown]) {
                    continue;
                }
                self.looked += 1;
                let mut best = (shown, Look::at(&self.asked, &posts[shown]));
                for older in chain.iter().rev().copied().filter(|i| *i != shown) {
                    if best.1.all() {
                        break;
                    }
                    let look = Look::at(&self.asked, &posts[older]);
                    if look.count() > best.1.count() {
                        best = (older, look);
                    }
                }
                if best.1.count() > 0 {
                    self.hits.push(Hit {
                        board: self.boards.len(),
                        shown,
                        matched: best.0,
                        look: best.1,
                    });
                }
            }
        }
        self.boards.push(board);
    }

    /// At most `limit` posts. The last three say what is still on a board, as
    /// for [`project`].
    pub fn finish(
        self,
        limit: usize,
        now_unix: i64,
        policy: &LivePolicy,
        presence: &[Presence],
    ) -> Found {
        let Self {
            asked,
            boards,
            looked,
            mut hits,
            ..
        } = self;
        let post = |h: &Hit| &boards[h.board].posts()[h.shown];
        let newest_first = |a: &Hit, b: &Hit| {
            let key = |h: &Hit| (Reverse(post(h).at), Reverse(post(h).seq));
            key(a)
                .cmp(&key(b))
                .then_with(|| boards[a.board].slug.cmp(&boards[b.board].slug))
        };
        let exact = hits.iter().any(|h| h.look.all());
        if exact {
            hits.retain(|h| h.look.all());
            hits.sort_by(|a, b| {
                let in_line = |h: &Hit| h.look.in_line == h.look.has.len();
                in_line(b).cmp(&in_line(a)).then_with(|| newest_first(a, b))
            });
        } else {
            // A word that is in few posts says more than one that is in many.
            let words = hits.first().map_or(0, |h| h.look.has.len());
            let posts_with: Vec<usize> = (0..words)
                .map(|w| hits.iter().filter(|h| h.look.has[w]).count())
                .collect();
            let weights: Vec<f64> = posts_with
                .iter()
                .map(|n| (1.0 + looked as f64 / (*n).max(1) as f64).ln())
                .collect();
            let has_rare = |h: &Hit| -> bool {
                let mut had = h.look.has.iter().zip(&posts_with);
                had.any(|(has, n)| *has && n * RARE_ONE_IN <= looked)
            };
            let weight = |h: &Hit| -> f64 {
                let had = h.look.has.iter().zip(&weights);
                had.filter(|(has, _)| **has).map(|(_, w)| w).sum()
            };
            // What has only common words, and much less than the best hit, is
            // there by chance. One rare word may be all that was remembered
            // right, so it is enough.
            let best = hits.iter().map(&weight).fold(0.0, f64::max);
            hits.retain(|h| has_rare(h) || weight(h) * 2.0 >= best);
            hits.sort_by(|a, b| {
                weight(b)
                    .total_cmp(&weight(a))
                    .then_with(|| b.look.in_line.cmp(&a.look.in_line))
                    .then_with(|| newest_first(a, b))
            });
        }
        let more = hits.len() > limit;
        hits.truncate(limit);

        let mut facts: BTreeMap<usize, Facts<'_>> = BTreeMap::new();
        let mut rows = Vec::with_capacity(hits.len());
        for hit in &hits {
            let facts = facts
                .entry(hit.board)
                .or_insert_with(|| Facts::of(&boards[hit.board], now_unix, policy, presence));
            rows.push(facts.row(&asked, hit));
        }
        let (all, some) = if exact {
            (rows, Vec::new())
        } else {
            (Vec::new(), rows)
        };
        Found { all, some, more }
    }
}

/// What the board says about its posts.
struct Facts<'a> {
    board: &'a Board,
    d: Derived<'a>,
    /// Over every generation, as if the board had never been rotated.
    digest: SlateDigest,
    /// The numbers the board draws a card for.
    drawn: BTreeSet<u64>,
}

impl<'a> Facts<'a> {
    fn of(board: &'a Board, now_unix: i64, policy: &LivePolicy, presence: &[Presence]) -> Self {
        let opts = ProjectOpts {
            all: true,
            ..ProjectOpts::default()
        };
        let digest = project(board.posts(), now_unix, policy, presence, &opts);
        let drawn = if board.every.is_some() {
            project(&board.live, now_unix, policy, presence, &opts).shown_seqs()
        } else {
            digest.shown_seqs()
        };
        Self {
            board,
            d: Derived::build(board.posts(), now_unix, policy, presence),
            digest,
            drawn,
        }
    }

    fn row(&self, asked: &Asked, hit: &Hit) -> FoundPost {
        let posts = self.board.posts();
        let (p, matched) = (&posts[hit.shown], &posts[hit.matched]);
        let is_newest = hit.shown == hit.matched;
        let line = shown(&p.line);
        let extract = if is_newest && hit.look.in_line == hit.look.count() {
            None
        } else {
            extract(asked, matched, is_newest)
        };
        let words = {
            let rest = parts(matched);
            let texts = std::iter::once(line.as_str())
                .chain(extract.as_ref().map(|e| e.text.as_str()))
                .chain(rest.iter().map(|(_, t)| t.as_str()));
            as_written(asked, texts)
        };
        let about = self.target(p);
        let (state, ended) = self.state(p);
        FoundPost {
            board: self.board.slug.to_string(),
            seq: p.seq,
            kind: p.kind,
            state,
            archived: self.board.every.is_some() && find_post(&self.board.live, p.seq).is_none(),
            open_at: std::iter::once(p)
                .chain(about)
                .map(|p| p.seq)
                .find(|n| self.drawn.contains(n)),
            line,
            extract,
            words,
            older: (!is_newest).then_some(matched.seq),
            who: who_of(p),
            at: p.at,
            topic: p.topic.as_deref().map(shown),
            subject: p.subject.as_deref().map(shown),
            body: p.body.as_deref().map(clean),
            failed: p.failed.as_deref().map(shown),
            abandoned: p.abandoned.as_deref().map(shown),
            about: about.map(brief),
            ended: ended.filter(|e| e.seq != p.seq).map(brief),
        }
    }

    /// The newest version of the post that an answer, a done, a drop or a mark
    /// names.
    fn target(&self, p: &Post) -> Option<&'a Post> {
        if !p.kind.is_surface_op() {
            return None;
        }
        let posts = self.d.posts;
        let root = self.d.chain_root(current_seq(posts, p.re?));
        let chain: Vec<usize> = (0..posts.len())
            .filter(|i| self.d.chain_root(posts[*i].seq) == root)
            .collect();
        newest(&self.d, &chain).map(|i| &posts[i])
    }

    /// Where a post stands, and the post that brought it there.
    fn state(&self, p: &Post) -> (FoundState, Option<&'a Post>) {
        let hidden = self.digest.hidden.get(&p.seq);
        let by = hidden.and_then(|h| self.d.by_seq.get(&h.by).copied());
        let reason = hidden.map(|h| h.reason);
        if reason == Some(HideReason::Dropped) {
            return (FoundState::Dropped, by);
        }
        if p.kind == Kind::Ask {
            let answer = resolve_ask(&self.d, p.seq).and_then(|r| r.answers.last().copied());
            if answer.is_some() {
                return (FoundState::Answered, answer);
            }
        }
        match reason {
            Some(HideReason::Done) => (FoundState::Closed, by),
            Some(_) => (FoundState::Replaced, by),
            None if p.kind == Kind::Take
                && !self.digest.sections.take.iter().any(|t| t.seq == p.seq) =>
            {
                (FoundState::Lapsed, None)
            }
            None => (FoundState::Open, None),
        }
    }
}

/// The version of an edited post that stands for it: the newest one still
/// there, else the newest. `chain` is in the order of the numbers.
fn newest(d: &Derived<'_>, chain: &[usize]) -> Option<usize> {
    let there = |i: &&usize| {
        let seq = d.posts[**i].seq;
        !d.superseded_by.contains_key(&seq) && !d.drop_hidden(seq)
    };
    chain.iter().rev().find(there).or(chain.last()).copied()
}

/// A plain mark says `+1` and a pin says `pin`: nothing to be found.
fn has_words(p: &Post) -> bool {
    p.kind != Kind::Mark || (p.pin.is_none() && p.line.trim() != "+1")
}

/// The texts of a post that are looked at, without secrets.
fn parts(p: &Post) -> Vec<(FoundIn, String)> {
    [
        (FoundIn::Line, Some(&p.line)),
        (FoundIn::Body, p.body.as_ref()),
        (FoundIn::Failed, p.failed.as_ref()),
        (FoundIn::Abandoned, p.abandoned.as_ref()),
        (FoundIn::Subject, p.subject.as_ref()),
        (FoundIn::Topic, p.topic.as_ref()),
    ]
    .into_iter()
    .filter_map(|(part, text)| Some((part, clean(text?))))
    .collect()
}

/// `text` without secrets. A private key that was cut off, as a long one is in
/// a body of 2,000 characters, goes too. Signs that cannot be seen go FIRST:
/// inside a secret they hide it from the scrub, and both the comparison and
/// [`flat`] take them out, which would put it together again.
pub(crate) fn clean(text: &str) -> String {
    let seen: String = text
        .chars()
        .filter_map(|c| match c {
            '\u{2028}' | '\u{2029}' => Some('\n'),
            c if is_format_char(c) => None,
            c => Some(c),
        })
        .collect();
    scrub_growing(&seen, true)
}

fn shown(text: &str) -> String {
    flat(&clean(text))
}

/// For each word, its first place in `text`. Signs without a word are looked
/// for as they are.
fn places(asked: &Asked, text: &str) -> Vec<Option<Range<usize>>> {
    let text = Folded::new(text);
    if asked.words().is_empty() {
        vec![asked.phrase_in(&text)]
    } else {
        asked.words_in(&text)
    }
}

/// The words as `texts` have them, each from the first text that has it.
fn as_written<'t>(asked: &Asked, texts: impl Iterator<Item = &'t str>) -> Vec<String> {
    let mut found: Vec<Option<&str>> = Vec::new();
    for text in texts {
        let there = places(asked, text);
        found.resize(there.len(), None);
        for (word, at) in found.iter_mut().zip(there) {
            if word.is_none() {
                *word = at.map(|at| &text[at]);
            }
        }
    }
    let mut out: Vec<String> = Vec::new();
    for word in found.into_iter().flatten() {
        if !out.iter().any(|w| w == word) {
            out.push(word.to_string());
        }
    }
    out
}

/// The part of `p` with the most of the words, around the first of them. The
/// line of the version that is shown is on the row already.
fn extract(asked: &Asked, p: &Post, is_shown: bool) -> Option<FoundExtract> {
    let mut best: Option<(usize, FoundExtract)> = None;
    for (part, text) in parts(p) {
        if is_shown && part == FoundIn::Line {
            continue;
        }
        let there = places(asked, &text);
        let count = there.iter().flatten().count();
        let Some(first) = there.iter().flatten().map(|at| at.start).min() else {
            continue;
        };
        if best.as_ref().is_none_or(|(n, _)| count > *n) {
            let text = around(&text, first);
            best = Some((count, FoundExtract { part, text }));
        }
    }
    best.map(|(_, extract)| extract)
}

/// One line of `text` around the byte `at`.
fn around(text: &str, at: usize) -> String {
    let before = text[..at].char_indices().rev().take(EXTRACT_BEFORE);
    let from = match before.last().map_or(at, |(i, _)| i) {
        0 => 0,
        // Not in the middle of a word.
        i => text[i..at].find(char::is_whitespace).map_or(i, |w| i + w),
    };
    let rest = &text[from..];
    let len = rest
        .char_indices()
        .nth(EXTRACT_CHARS)
        .map_or(rest.len(), |(i, _)| i);
    let start = if from > 0 { "…" } else { "" };
    let end = if len < rest.len() { "…" } else { "" };
    format!("{start}{}{end}", flat(&rest[..len]))
}

fn brief(p: &Post) -> FoundBrief {
    FoundBrief {
        seq: p.seq,
        kind: p.kind,
        line: shown(&p.line),
        who: who_of(p),
        at: p.at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    const NOW: i64 = 1_767_225_600;

    /// `more` overrides what a plain post has.
    fn post(seq: u64, kind: &str, line: &str, more: Value) -> Post {
        let mut v = json!({
            "seq": seq, "id": format!("e_{seq:012x}"), "at": NOW - 100_000 + seq as i64,
            "kind": kind, "line": line,
            "prov": {"harness": "claude", "session_id": "one", "origin": "agent"},
        });
        for (key, value) in more.as_object().into_iter().flatten() {
            v[key] = value.clone();
        }
        serde_json::from_value(v).unwrap()
    }

    fn board(name: &str, live: Vec<Post>, archives: Vec<Vec<Post>>) -> Board {
        Board::new(SlateSlug::new(name).unwrap(), live, archives)
    }

    fn find_only(boards: Vec<Board>, typed: &str, only: Only, limit: usize) -> Found {
        let mut search = BoardSearch::new(Asked::new(typed).unwrap(), only);
        for board in boards {
            search.read(board);
        }
        search.finish(limit, NOW, &LivePolicy::default(), &[])
    }

    fn find(posts: &[Post], typed: &str) -> Found {
        let boards = vec![board("shed", posts.to_vec(), Vec::new())];
        find_only(boards, typed, Only::default(), 20)
    }

    fn seqs(rows: &[FoundPost]) -> Vec<u64> {
        rows.iter().map(|r| r.seq).collect()
    }

    /// The one post that has all the words.
    fn one(posts: &[Post], typed: &str) -> FoundPost {
        let mut found = find(posts, typed);
        assert_eq!(found.all.len(), 1, "{typed}: {:?}", seqs(&found.all));
        assert!(found.some.is_empty());
        found.all.remove(0)
    }

    #[test]
    fn every_word_counts_wherever_it_stands_and_the_line_comes_first() {
        let posts = [
            post(1, "tried", "blue paint", json!({"failed": "it peels off"})),
            post(2, "idea", "a new roof", json!({"body": "then blue paint"})),
            post(3, "idea", "paint it BLÙE", json!({})),
            post(4, "idea", "blue door", json!({"topic": "painting"})),
            post(5, "idea", "blue door", json!({})),
        ];
        let found = find(&posts, "blue paint");
        assert_eq!(seqs(&found.all), [3, 1, 4, 2]);
        assert!(found.some.is_empty(), "the second list is for no hit");
        let in_line = &found.all[0];
        assert_eq!(in_line.words, ["BLÙE", "paint"]);
        assert!(in_line.extract.is_none());
        let in_body = &found.all[3];
        let extract = in_body.extract.as_ref().unwrap();
        assert_eq!(extract.part, FoundIn::Body);
        assert_eq!(extract.text, "then blue paint");
        assert_eq!(in_body.words, ["blue", "paint"]);
        // Words in two parts of one post are all its words.
        let row = one(&posts, "peel blue");
        assert_eq!(
            (row.seq, row.words),
            (1, vec!["peel".into(), "blue".into()])
        );
        assert_eq!(row.extract.unwrap().part, FoundIn::Failed);
    }

    #[test]
    fn one_wrong_word_still_finds_the_post_in_the_second_list() {
        let mut posts = vec![post(1, "found", "the mirror of the disks", json!({}))];
        posts.extend((2..40).map(|n| post(n, "found", "the disks of the shed", json!({}))));
        posts.push(post(40, "found", "the paint of the door", json!({})));
        let found = find(&posts, "the mirror disks of tuesday");
        assert!(found.all.is_empty());
        // The rare word wins over the newer posts; those with nothing but
        // small words are left out.
        assert_eq!(found.some[0].seq, 1);
        assert_eq!(found.some[0].words, ["the", "mirror", "disks", "of"]);
        assert!(!seqs(&found.some).contains(&40));
        assert!(find(&posts, "tuesday").some.is_empty());
    }

    #[test]
    fn one_rare_word_is_enough_beside_a_post_with_more_of_them() {
        let mut posts = vec![
            post(1, "found", "the zpool is full", json!({})),
            post(2, "found", "garden bench varnish", json!({})),
        ];
        posts.extend((3..100).map(|n| post(n, "found", "the shed", json!({}))));
        let found = find(&posts, "the zpool garden bench varnish");
        assert!(found.all.is_empty());
        assert_eq!(seqs(&found.some), [2, 1]);
    }

    #[test]
    fn an_edited_post_is_one_hit_and_an_older_version_is_named() {
        let posts = [
            post(1, "found", "paint is red", json!({})),
            post(2, "found", "paint is green", json!({"supersedes": 1})),
            post(3, "found", "paint is blue", json!({"supersedes": 2})),
        ];
        let row = one(&posts, "paint");
        assert_eq!((row.seq, row.older, row.state), (3, None, FoundState::Open));
        let row = one(&posts, "paint red");
        assert_eq!((row.seq, row.older), (3, Some(1)));
        assert_eq!(row.line, "paint is blue");
        let extract = row.extract.unwrap();
        assert_eq!(
            (extract.part, extract.text.as_str()),
            (FoundIn::Line, "paint is red")
        );
        // Not one word from one version and one from another.
        assert!(find(&posts, "red green").all.is_empty());
        // A dropped edit takes the whole post with it.
        let mut dropped = posts.to_vec();
        dropped.push(post(4, "drop", "wrong shed", json!({"re": 3})));
        let row = one(&dropped, "red");
        assert_eq!((row.seq, row.state), (3, FoundState::Dropped));
    }

    #[test]
    fn a_hit_says_where_it_stands_and_what_ended_it() {
        let posts = [
            post(1, "warn", "alpha one", json!({})),
            post(2, "warn", "alpha two", json!({})),
            post(3, "ask", "alpha three?", json!({})),
            post(4, "now", "alpha four", json!({})),
            post(5, "take", "alpha five", json!({"subject": "roof"})),
            post(6, "drop", "it was a mistake", json!({"re": 1})),
            post(7, "done", "the lock is there", json!({"re": 2})),
            post(8, "answer", "take the left one", json!({"re": 3})),
            post(9, "now", "beta", json!({})),
            post(10, "tried", "alpha ten", json!({})),
        ];
        let found = find(&posts, "alpha");
        let stands: Vec<_> = found
            .all
            .iter()
            .map(|r| (r.seq, r.state, r.open_at, r.ended.as_ref().map(|e| e.seq)))
            .collect();
        assert_eq!(
            stands,
            [
                (10, FoundState::Open, Some(10), None),
                // Its session has been silent for a day.
                (5, FoundState::Lapsed, None, None),
                (4, FoundState::Replaced, None, Some(9)),
                (3, FoundState::Answered, Some(3), Some(8)),
                (2, FoundState::Closed, None, Some(7)),
                (1, FoundState::Dropped, None, Some(6)),
            ]
        );
        assert_eq!(
            found.all[5].ended.as_ref().unwrap().line,
            "it was a mistake"
        );
        // The answer and the reason are found too, and lead to their post.
        let answer = one(&posts, "left");
        assert_eq!((answer.seq, answer.open_at), (8, Some(3)));
        assert_eq!(answer.about.unwrap().line, "alpha three?");
        let reason = one(&posts, "mistake");
        assert_eq!((reason.seq, reason.open_at), (6, None));
        assert_eq!(reason.about.unwrap().seq, 1);
    }

    #[test]
    fn a_carried_post_is_one_hit_and_an_archived_one_says_so() {
        let first = vec![
            post(1, "warn", "alpha old wording", json!({})),
            post(2, "warn", "alpha one build", json!({"supersedes": 1})),
            post(3, "tried", "alpha glue", json!({"failed": "it melts"})),
        ];
        let copy = json!({
            "supersedes": 1, "carried": {"from": 1, "root": 1, "root_at": NOW, "versions": [1]},
        });
        let live = vec![
            post(2, "warn", "alpha one build", copy),
            post(4, "answer", "alpha later", json!({"re": 2})),
        ];
        let two = || board("shed", live.clone(), vec![first.clone()]);
        let found = find_only(vec![two()], "alpha", Only::default(), 20);
        let rows: Vec<_> = found
            .all
            .iter()
            .map(|r| (r.seq, r.archived, r.open_at))
            .collect();
        assert_eq!(
            rows,
            [(4, false, Some(2)), (3, true, None), (2, false, Some(2))]
        );
        // The older version is in the archive alone.
        let found = find_only(vec![two()], "wording", Only::default(), 20);
        assert_eq!((found.all[0].seq, found.all[0].older), (2, Some(1)));
        // Closed after the rotation: the original in the archive is closed.
        let mut later = live.clone();
        later.push(post(5, "done", "over", json!({"re": 2})));
        let closed = board("shed", later, vec![first.clone()]);
        let found = find_only(vec![closed], "build", Only::default(), 20);
        assert_eq!(found.all[0].state, FoundState::Closed);
        // Without its archive the copy is still found.
        let found = find_only(
            vec![board("shed", live.clone(), Vec::new())],
            "build",
            Only::default(),
            20,
        );
        assert_eq!(seqs(&found.all), [2]);
    }

    #[test]
    fn a_secret_is_neither_shown_nor_confirmed() {
        let token = format!("ghp_{}", "a1B2".repeat(9));
        let key = "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEAzz";
        let posts = [
            post(1, "warn", &format!("the token {token} is old"), json!({})),
            post(2, "found", "the key", json!({"body": key})),
            post(3, "found", "login", json!({"failed": "password=hunter2x9"})),
        ];
        for asked in [
            token.as_str(),
            "ghp_a1B2",
            "MIIEowIBAAKCAQEAzz",
            "hunter2x9",
        ] {
            let found = find(&posts, asked);
            assert!(found.all.is_empty() && found.some.is_empty(), "{asked}");
        }
        for asked in ["token old", "key", "login"] {
            let row = serde_json::to_string(&one(&posts, asked)).unwrap();
            for secret in ["a1B2", "MIIE", "hunter2"] {
                assert!(!row.contains(secret), "{row}");
            }
        }
    }

    #[test]
    fn a_secret_with_an_invisible_sign_in_it_is_still_a_secret() {
        let (start, end) = (format!("ghp_{}", "a1B2".repeat(4)), "c3D4".repeat(5));
        let split = format!("{start}\u{200b}{end}");
        let posts = [
            post(1, "warn", &format!("the token {split} is old"), json!({})),
            post(2, "found", "login", json!({"body": split.clone()})),
        ];
        let found = find(&posts, &format!("{start}{end}"));
        assert!(found.all.is_empty() && found.some.is_empty());
        for asked in ["token old", "login"] {
            let row = serde_json::to_string(&one(&posts, asked)).unwrap();
            assert!(!row.contains("a1B2") && !row.contains("c3D4"), "{row}");
        }
        // A line separator still ends a word.
        let posts = [post(1, "idea", "a line", json!({"body": "one\u{2028}two"}))];
        assert_eq!(one(&posts, "two").seq, 1);
    }

    #[test]
    fn the_choices_go_by_the_newest_version() {
        let omp = json!({"harness": "omp", "origin": "agent"});
        let posts = [
            post(1, "found", "alpha", json!({"at": 10})),
            post(2, "found", "alpha", json!({"at": 20, "prov": omp})),
            post(3, "found", "alpha edit", json!({"at": 30, "supersedes": 1})),
        ];
        let with = |only: Only| {
            let boards = vec![board("shed", posts.to_vec(), Vec::new())];
            seqs(&find_only(boards, "alpha", only, 20).all)
        };
        let time = |since, until| Only {
            since,
            until,
            ..Only::default()
        };
        assert_eq!(with(Only::default()), [3, 2]);
        assert_eq!(with(time(Some(20), Some(30))), [2]);
        assert_eq!(with(time(None, Some(20))), [0u64; 0]);
        let tool = Some("omp".to_string());
        assert_eq!(
            with(Only {
                tool,
                ..Only::default()
            }),
            [2]
        );
    }

    #[test]
    fn boards_are_one_list_and_the_limit_says_that_there_is_more() {
        let boards = || {
            vec![
                board(
                    "a",
                    vec![post(1, "idea", "alpha", json!({"at": 5}))],
                    vec![],
                ),
                board(
                    "b",
                    vec![post(1, "idea", "alpha", json!({"at": 9}))],
                    vec![],
                ),
                board(
                    "c",
                    vec![post(7, "idea", "alpha", json!({"at": 7}))],
                    vec![],
                ),
            ]
        };
        let found = find_only(boards(), "alpha", Only::default(), 2);
        let names: Vec<_> = found.all.iter().map(|r| r.board.as_str()).collect();
        assert_eq!((names, found.more), (vec!["b", "c"], true));
        assert!(!find_only(boards(), "alpha", Only::default(), 3).more);
    }

    #[test]
    fn signs_alone_are_looked_for_and_marks_without_words_are_not() {
        let posts = [
            post(1, "idea", "map a => b", json!({})),
            post(2, "mark", "+1", json!({"re": 1})),
            post(3, "mark", "pin", json!({"re": 1, "pin": true})),
            post(4, "mark", "seen on the roof", json!({"re": 1})),
        ];
        assert_eq!(one(&posts, "=>").words, ["=>"]);
        assert!(find(&posts, "pin").all.is_empty());
        assert!(find(&posts, "+1").all.is_empty());
        assert_eq!(one(&posts, "roof").open_at, Some(1));
    }

    #[test]
    fn an_extract_is_one_short_line_around_the_words() {
        let body = format!(
            "{} città\nwall {}",
            "è word ".repeat(60),
            "long ".repeat(90)
        );
        let posts = [post(1, "idea", "a line", json!({"body": body.clone()}))];
        let row = one(&posts, "citta wall");
        let text = row.extract.unwrap().text;
        assert!(text.contains("città wall long"), "{text}");
        assert!(text.starts_with('…') && text.ends_with('…'), "{text}");
        assert!(text.chars().count() <= EXTRACT_CHARS + 2);
        assert_eq!(row.words, ["città", "wall"]);
        // The whole of it, for a post that no board draws any more.
        assert_eq!(row.body, Some(body));
    }
}
