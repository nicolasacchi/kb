//! Reading-progress classification + summary (RP-track). A "reading" is what
//! the daemon records while a human scrolls an artifact in the SPA: per
//! heading-delimited section, the accumulated active dwell time and how many
//! times the viewport entered it (see `migrations/V0014`). Everything here is
//! pure, side-effect-free logic the server route + CLI drive:
//!
//! - **classify** — turn a section's `(dwell_ms, words, enters)` into
//!   [`SectionState::Read`] / `Skim` / `Unseen`. The signal that separates
//!   "read" from "skimmed past" is dwell time relative to the section's
//!   *expected* reading time (its word count at ~200 wpm) — the
//!   scroll-speed intuition, made concrete.
//! - **summarize** — merge a single artifact's section rows across all its
//!   visits into a [`ReadingSummary`] (completion %, words-weighted
//!   read %, active time, stop-point, per-section breakdown, interest
//!   ranking) for `GET …/reading`, `kb reading`, and the SPA heatmap.
//!
//! The capture side persists the FULL table-of-contents per visit (every
//! heading, even ones never reached, at `dwell_ms = enters = 0`), so a
//! never-reached section is a real row that classifies to `Unseen` — that's
//! what lets the summary report coverage, not just the sections that were
//! touched. `section_id` is the runtime's live DOM heading id, shared with
//! the TOC mini-spy so the SPA heatmap joins on it.

use crate::lists::{ReadOverride, ReadState};
use serde::{Deserialize, Serialize};

/// Words-per-minute baseline for the expected-reading-time estimate. A
/// deliberately middling silent-reading speed; the classifier only needs to
/// separate "lingered" from "scrolled past", not measure WPM precisely.
pub const WORDS_PER_MINUTE: i64 = 200;
/// A section counts as Read once dwell reaches this fraction of its expected
/// reading time. 0.5 ⇒ "spent at least half the time a full read would take".
pub const READ_FRACTION: f64 = 0.5;
/// Floor on expected reading time so a heading-only / wordless section still
/// requires a beat of dwell before it classifies Read (avoids 0ms→Read).
pub const MIN_EXPECTED_MS: i64 = 500;
/// `completion_pct` at or above this counts the artifact fully read (matches
/// the SPA reading-chip's existing 95% threshold).
pub const FULLY_READ_PCT: u8 = 95;
/// How many sections the interest ranking (`top_sections`) returns.
pub const TOP_SECTIONS: usize = 5;
/// A visit that ended longer ago than this belongs to an earlier reading
/// session ("new since your last visit" measures from its end).
pub const SESSION_GAP_SECS: i64 = 4 * 60 * 60;

/// A read/unread mark a person set by hand on a whole document.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReadMark {
    Read,
    Unread,
}

impl ReadMark {
    /// Stable form in sqlite, on the wire and in form fields.
    pub fn as_str(self) -> &'static str {
        match self {
            ReadMark::Read => "read",
            ReadMark::Unread => "unread",
        }
    }
}

impl std::str::FromStr for ReadMark {
    type Err = crate::Error;

    fn from_str(s: &str) -> crate::Result<Self> {
        match s {
            "read" => Ok(ReadMark::Read),
            "unread" => Ok(ReadMark::Unread),
            _ => Err(crate::Error::BadRequest(format!(
                "invalid read mark: {s:?} (expected one of: read | unread)"
            ))),
        }
    }
}

/// Where one person is in one document (table `reading_places`): one row per
/// `(artifact, user)`, written by the website and by the reader surface, and
/// outliving the visits it came from.
///
/// Percentages count words. `pct` follows the person, also backwards;
/// `max_pct` is the furthest point and only grows. While `mark` is
/// [`ReadMark::Unread`] every reader of the row sees the start of the document
/// ([`Self::visible`]); the hidden values stay stored so that clearing the
/// mark brings them back.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReadingPlace {
    /// Live heading id of the section the person is in.
    pub section_id: Option<String>,
    pub pct: u8,
    pub max_pct: u8,
    pub mark: Option<ReadMark>,
    /// Unix seconds: replies up to here have been seen on the reader.
    pub answers_seen_at: i64,
    /// Unix seconds of the last move or mark.
    pub updated_at: i64,
}

impl ReadingPlace {
    /// Has the document been read into? A row can also exist only for its
    /// mark or for `answers_seen_at`.
    pub fn started(&self) -> bool {
        self.section_id.is_some() || self.max_pct > 0
    }

    /// The place as everybody but the store sees it: marked unread means back
    /// at the start.
    pub fn visible(self) -> Self {
        if self.mark == Some(ReadMark::Unread) {
            Self {
                section_id: None,
                pct: 0,
                max_pct: 0,
                ..self
            }
        } else {
            self
        }
    }

    /// Was the place moved, or a mark set, after `at`? Not so for a row that
    /// only says that answers were seen.
    pub(crate) fn newer_than(&self, at: i64) -> bool {
        (self.started() || self.mark.is_some()) && self.updated_at > at
    }

    /// Does a mark that was made at `at`, and is reported only now, still
    /// hold? The newest real time wins. Reading on keeps a read mark and
    /// clears an unread one, so of the marks from before the last move
    /// (`moved_at`) only "read" does.
    pub(crate) fn takes_late_mark(&self, mark: ReadMark, at: i64, moved_at: i64) -> bool {
        !self.newer_than(at)
            || (mark == ReadMark::Read && self.mark.is_none() && moved_at >= self.updated_at)
    }

    /// The row a new move starts from. Reading on under an unread mark is a
    /// fresh start: the mark and the hidden values go.
    fn for_move(&self) -> Self {
        if self.mark == Some(ReadMark::Unread) {
            Self {
                answers_seen_at: self.answers_seen_at,
                ..Self::default()
            }
        } else {
            self.clone()
        }
    }
}

/// One page turn of the reader surface: the page `sections` was left, the
/// person is now at `section_id` / `pct`.
#[derive(Debug, Clone)]
pub struct ReadingTurn {
    pub artifact_id: String,
    pub user: String,
    /// Live heading id at the start of the page the person turned to.
    pub section_id: Option<String>,
    /// Share of the words that lies before that page; 100 for "Finished".
    pub pct: u8,
    pub words_done: u32,
    pub words_total: u32,
    /// The sections with text on the page that was left, in document order.
    pub sections: Vec<TurnSection>,
    /// How long that page was open.
    pub page_ms: i64,
    pub now: i64,
    /// When the page was turned, for a turn that is reported later. `None`
    /// is `now`.
    pub at: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct TurnSection {
    pub section_id: String,
    /// 0-based position in the document.
    pub idx: i64,
    pub text: String,
    pub level: i64,
    /// Words of the whole section, not only of the part on this page.
    pub words: i64,
    /// The section's last part was on this page.
    pub ended: bool,
}

impl ReadingTurn {
    /// When the page was turned.
    pub fn when(&self) -> i64 {
        self.at.unwrap_or(self.now)
    }

    /// Reported late, and the person has moved or marked the document since.
    pub fn overtaken(&self, old: &ReadingPlace) -> bool {
        self.at.is_some_and(|at| old.newer_than(at))
    }

    /// The place after this turn: it follows the person, also after going
    /// back; the furthest point only grows; an unread mark is cleared, a read
    /// mark stays (reading a document again does not un-read it). A turn that
    /// was overtaken adds only to the furthest point.
    pub fn place_after(&self, old: &ReadingPlace) -> ReadingPlace {
        let pct = self.pct.min(100);
        if self.overtaken(old) {
            return ReadingPlace {
                max_pct: old.max_pct.max(pct),
                ..old.clone()
            };
        }
        let base = old.for_move();
        ReadingPlace {
            section_id: self.section_id.clone(),
            pct,
            max_pct: base.max_pct.max(pct),
            updated_at: self.when(),
            ..base
        }
    }
}

/// Dwell to store for a section after one page of it was left. `share_ms` is
/// its part of the page's time. Next is an explicit "I have read this", so a
/// section that ended counts as read however short the time was; one that goes
/// on stays below the limit until its last page is left.
pub fn turn_dwell(prev_ms: i64, prev_enters: i64, share_ms: i64, words: i64, ended: bool) -> i64 {
    let limit = read_threshold_ms(words);
    let dwell = prev_ms.saturating_add(share_ms.max(0));
    if ended || classify(prev_ms, words, prev_enters) == SectionState::Read {
        dwell.max(limit)
    } else {
        dwell.min(limit - 1)
    }
}

/// What a website visit has shown so far, as stored: cumulative counters per
/// section, in document order.
#[derive(Debug, Clone, Default)]
pub struct VisitProgress {
    pub started_at: i64,
    /// The section the person is in.
    pub last_section: Option<String>,
    /// Current and furthest scroll depth in percent; used only for a document
    /// without headings.
    pub scroll_pct: u8,
    pub scroll_max_pct: u8,
    /// The end of the document has been in view.
    pub reached_end: bool,
    /// The place was moved on the reader surface after this visit began, so
    /// what the visit has counted may be older than that move.
    pub superseded: bool,
    pub sections: Vec<VisitSection>,
}

#[derive(Debug, Clone)]
pub struct VisitSection {
    pub section_id: String,
    pub words: i64,
    pub content_px: i64,
    pub dwell_ms: i64,
    pub enters: i64,
}

/// Move a place after a website beacon, or `None` when nothing changes.
///
/// The furthest point is the words before the furthest section that was
/// entered, plus that section's own once it counts as read; the end of the
/// document in view makes it 100. It only grows.
///
/// The place moves forward freely. It moves back only to a section after the
/// first one that was really read in this visit, by a person who has moved in
/// it: a page load starts at the top and must not take the place along. A
/// superseded visit moves it only past the furthest point, which is certainly
/// new.
///
/// Counters are cumulative per visit, so under an unread mark only a visit
/// opened after the mark counts, and only once it got somewhere.
pub fn place_after_visit(
    old: &ReadingPlace,
    visit: &VisitProgress,
    now: i64,
) -> Option<ReadingPlace> {
    let marked_unread = old.mark == Some(ReadMark::Unread);
    if marked_unread && visit.started_at <= old.updated_at {
        return None;
    }
    let mut new = old.for_move();
    let mut furthest: u8 = if visit.reached_end { 100 } else { 0 };
    // From here on a position counts as a move forward.
    let ahead = if visit.superseded {
        new.max_pct.saturating_add(1)
    } else {
        new.pct
    };
    if visit.sections.is_empty() {
        furthest = furthest.max(visit.scroll_max_pct);
        if visit.scroll_pct >= ahead {
            new.pct = visit.scroll_pct;
        }
    } else {
        let sum = |f: fn(&VisitSection) -> i64| -> i64 {
            visit.sections.iter().map(|s| f(s).max(0)).sum()
        };
        // Words, else pixels, else every section counts the same.
        let weight: fn(&VisitSection) -> i64 = if sum(|s| s.words) > 0 {
            |s| s.words
        } else if sum(|s| s.content_px) > 0 {
            |s| s.content_px
        } else {
            |_| 1
        };
        let total = sum(weight);
        let moved = visit.sections.iter().filter(|s| s.enters > 0).count() > 1;
        let mut before = 0;
        for (i, s) in visit.sections.iter().enumerate() {
            let own = weight(s).max(0);
            if s.enters > 0 {
                let read = classify(s.dwell_ms, s.words, s.enters) == SectionState::Read;
                let start = pct(before, total);
                furthest = furthest.max(if read {
                    pct(before + own, total)
                } else {
                    start
                });
                if visit.last_section.as_deref() == Some(s.section_id.as_str())
                    && (start >= ahead || (i > 0 && read && moved && !visit.superseded))
                {
                    new.section_id = Some(s.section_id.clone());
                    new.pct = start;
                }
            }
            before += own;
        }
    }
    if marked_unread && furthest == 0 {
        return None;
    }
    new.max_pct = new.max_pct.max(furthest).max(new.pct);
    if !marked_unread
        && (&new.section_id, new.pct, new.max_pct) == (&old.section_id, old.pct, old.max_pct)
    {
        return None;
    }
    new.updated_at = now;
    Some(new)
}

/// State and percentage of one document for one person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocState {
    pub state: ReadState,
    pub pct: u8,
}

/// THE rule for a document's state and percentage. Every list of the website
/// and every page of the reader surface gets both from here:
///
/// 1. the mark on the document,
/// 2. the mark on a reading-list entry of it (`list_mark`),
/// 3. the furthest point, read at [`FULLY_READ_PCT`].
///
/// The furthest point is the place's. `scrolled` (the furthest scroll depth
/// over all visits, `None` when never opened) stands in only while no place
/// exists: a document opened a moment ago, or a corpus that records no
/// reading.
pub fn doc_state(
    place: Option<&ReadingPlace>,
    list_mark: Option<ReadOverride>,
    scrolled: Option<u8>,
) -> DocState {
    match place.and_then(|p| p.mark) {
        Some(ReadMark::Read) => {
            return DocState {
                state: ReadState::Read,
                pct: 100,
            }
        }
        Some(ReadMark::Unread) => {
            return DocState {
                state: ReadState::Unread,
                pct: 0,
            }
        }
        None => {}
    }
    let furthest = place
        .filter(|p| p.started())
        .map(|p| p.max_pct)
        .or(scrolled);
    match (list_mark, furthest) {
        (Some(ReadOverride::Read), f) => DocState {
            state: ReadState::Read,
            pct: f.unwrap_or(100),
        },
        (Some(ReadOverride::Unread), f) => DocState {
            state: ReadState::Unread,
            pct: f.unwrap_or(0),
        },
        (None, Some(pct)) => DocState {
            state: if pct >= FULLY_READ_PCT {
                ReadState::Read
            } else {
                ReadState::InProgress
            },
            pct,
        },
        (None, None) => DocState {
            state: ReadState::Unread,
            pct: 0,
        },
    }
}

/// Did the document change after the person last opened it? `false` when
/// either time is unknown.
pub fn changed_since(mtime_unix: Option<i64>, last_read_unix: Option<i64>) -> bool {
    matches!((mtime_unix, last_read_unix), (Some(m), Some(r)) if m > r)
}

/// Coarse per-artifact reading rollup, batched for search filtering + sort,
/// the library and the reader surface. State and percentage come from
/// [`doc_state`]; deliberately cheaper than a full [`ReadingSummary`] (no
/// per-section `reading_sections` work). Computed read-only over
/// `reading_places`, `history` and `list_entries`, so it never mutates storage
/// or bumps the index generation (root invariants #8 / #15 / #19).
#[derive(Debug, Clone)]
pub struct ReadRollup {
    /// `started_at` of the most-recent open visit; the place's last move when
    /// retention has pruned the visits; `None` for an artifact that was never
    /// opened but carries a mark.
    pub last_opened_unix: Option<i64>,
    /// The furthest point, `0..=100`.
    pub completion_pct: u8,
    /// Whole-artifact read state.
    pub state: ReadState,
}

/// How thoroughly the reader engaged with one section.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SectionState {
    /// The viewport never entered this section (`enters == 0`).
    Unseen,
    /// Entered, but dwell stayed under the read threshold — scrolled past.
    Skim,
    /// Dwell reached the read threshold for the section's length.
    Read,
}

impl SectionState {
    pub fn as_str(self) -> &'static str {
        match self {
            SectionState::Unseen => "unseen",
            SectionState::Skim => "skim",
            SectionState::Read => "read",
        }
    }
}

/// Expected active-reading time (ms) for a section of `words` words at
/// [`WORDS_PER_MINUTE`], floored at [`MIN_EXPECTED_MS`].
pub fn expected_ms(words: i64) -> i64 {
    if words <= 0 {
        return MIN_EXPECTED_MS;
    }
    let ms = (words as f64 / WORDS_PER_MINUTE as f64 * 60_000.0) as i64;
    ms.max(MIN_EXPECTED_MS)
}

/// Pure classifier. `enters == 0` ⇒ never in viewport ⇒ `Unseen`; otherwise
/// `Read` once `dwell_ms` reaches `READ_FRACTION × expected_ms(words)`, else
/// `Skim`. `content_px` is deliberately NOT an input — words drive expected
/// time; pixels are a heatmap artifact only.
pub fn classify(dwell_ms: i64, words: i64, enters: i64) -> SectionState {
    if enters <= 0 {
        return SectionState::Unseen;
    }
    if dwell_ms >= read_threshold_ms(words) {
        SectionState::Read
    } else {
        SectionState::Skim
    }
}

/// Dwell at which a section of `words` words counts as read.
fn read_threshold_ms(words: i64) -> i64 {
    (expected_ms(words) as f64 * READ_FRACTION) as i64
}

/// One stored `reading_sections` row — the merge input to [`summarize`].
#[derive(Debug, Clone)]
pub struct ReadingSectionRow {
    pub visit_id: i64,
    pub section_id: String,
    pub section_idx: i64,
    pub section_text: String,
    pub level: i64,
    pub words: i64,
    pub content_px: i64,
    pub dwell_ms: i64,
    pub enters: i64,
    pub first_at: i64,
    pub last_at: i64,
}

/// Per-visit roll-up taken from the history `open` row — the other
/// [`summarize`] input. `scroll_y_max`/`scroll_max` give the scroll-depth
/// completion (pixels for a website visit, words for a reader visit);
/// `active_ms`/`last_section` give active time + the stop-point.
#[derive(Debug, Clone)]
pub struct VisitRollup {
    pub visit_id: i64,
    pub started_at: i64,
    pub updated_at: i64,
    pub scroll_y_max: i64,
    pub scroll_max: i64,
    pub active_ms: i64,
    pub last_section: Option<String>,
    /// Words of the whole document, known for a reader visit. Such a visit
    /// stores only the sections it has left, so their sum is not the total.
    pub words_total: Option<i64>,
}

/// One section in a [`ReadingSummary`], merged across the artifact's visits.
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "ReadingSection")
)]
#[derive(Debug, Clone, Serialize)]
pub struct SectionSummary {
    pub section_id: String,
    pub section_idx: i64,
    pub text: String,
    pub level: i64,
    pub words: i64,
    pub dwell_ms: i64,
    pub enters: i64,
    pub state: SectionState,
}

/// Where the reader was when they last left the artifact.
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "ReadingStopPoint")
)]
#[derive(Debug, Clone, Serialize)]
pub struct StopPoint {
    pub section_id: String,
    pub text: String,
    /// Approximate scroll position of the section's top, 0..100 (from
    /// cumulative `content_px`; falls back to ordinal position).
    pub pct: u8,
}

/// Cross-visit reading summary for one artifact.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct ReadingSummary {
    /// The furthest point by words (the "how far" headline + the `--lite`
    /// number), from [`doc_state`].
    pub completion_pct: u8,
    /// Read state of the whole document, from [`doc_state`].
    pub state: ReadState,
    /// The mark set by hand, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub mark: Option<ReadMark>,
    /// Words-weighted fraction of the artifact actually **read** (Read
    /// sections' words / all sections' words) — "how much did they truly
    /// read", distinct from how far they scrolled.
    pub read_pct: u8,
    pub is_fully_read: bool,
    pub active_ms_total: i64,
    pub visit_count: u32,
    pub first_read_at: Option<i64>,
    pub last_read_at: Option<i64>,
    pub stopped_at: Option<StopPoint>,
    /// Per-section breakdown in document order. Empty in the `lite` view.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        feature = "ts-export",
        ts(as = "Option<Vec<SectionSummary>>", optional)
    )]
    pub sections: Vec<SectionSummary>,
    /// Section ids by descending dwell (interest ranking); excludes
    /// zero-dwell sections.
    pub top_sections: Vec<String>,
}

fn pct(numer: i64, denom: i64) -> u8 {
    if denom <= 0 {
        return 0;
    }
    let p = (numer as f64 / denom as f64 * 100.0).round();
    p.clamp(0.0, 100.0) as u8
}

/// Merge an artifact's section rows (across all visits), the per-visit rollups
/// and the person's place into a [`ReadingSummary`]. `lite` skips the
/// per-section breakdown and the interest ranking (whole-page numbers only);
/// the merge is otherwise the same. Pure: no clocks, no I/O.
pub fn summarize(
    sections: &[ReadingSectionRow],
    visits: &[VisitRollup],
    place: Option<&ReadingPlace>,
    lite: bool,
) -> ReadingSummary {
    use std::collections::HashMap;

    // --- per-visit headline numbers -------------------------------------
    let scrolled = visits
        .iter()
        .map(|v| pct(v.scroll_y_max, v.scroll_max))
        .max();
    let doc = doc_state(place, None, scrolled);
    let active_ms_total: i64 = visits.iter().map(|v| v.active_ms).sum();
    let visit_count = visits.len() as u32;
    let first_read_at = visits.iter().map(|v| v.started_at).min();
    let last_read_at = visits.iter().map(|v| v.updated_at).max();

    // --- merge sections by id across visits -----------------------------
    // Preserve first-seen order, then sort by section_idx. Latest row (by
    // last_at) wins for the descriptive fields; dwell + enters sum;
    // content_px (a capture artifact kept off SectionSummary) is max-merged
    // into a side map for the stop-point position only.
    let mut order: Vec<String> = Vec::new();
    let mut merged: HashMap<String, SectionSummary> = HashMap::new();
    let mut latest_at: HashMap<String, i64> = HashMap::new();
    let mut px_by_id: HashMap<String, i64> = HashMap::new();
    for r in sections {
        let entry = merged.entry(r.section_id.clone()).or_insert_with(|| {
            order.push(r.section_id.clone());
            SectionSummary {
                section_id: r.section_id.clone(),
                section_idx: r.section_idx,
                text: r.section_text.clone(),
                level: r.level,
                words: r.words,
                dwell_ms: 0,
                enters: 0,
                state: SectionState::Unseen,
            }
        });
        entry.dwell_ms += r.dwell_ms;
        entry.enters += r.enters;
        let px = px_by_id.entry(r.section_id.clone()).or_insert(0);
        *px = (*px).max(r.content_px);
        // Descriptive fields follow the most-recently-observed visit.
        let prev = latest_at.get(&r.section_id).copied().unwrap_or(i64::MIN);
        if r.last_at >= prev {
            latest_at.insert(r.section_id.clone(), r.last_at);
            entry.section_idx = r.section_idx;
            entry.text = r.section_text.clone();
            entry.level = r.level;
            entry.words = r.words;
        }
    }
    let mut merged: Vec<SectionSummary> = order
        .into_iter()
        .filter_map(|id| merged.remove(&id))
        .collect();
    for s in &mut merged {
        s.state = classify(s.dwell_ms, s.words, s.enters);
    }
    merged.sort_by_key(|s| (s.section_idx, s.section_id.clone()));

    // --- words-weighted read fraction -----------------------------------
    let known_words: i64 = merged.iter().map(|s| s.words.max(0)).sum();
    let total_words = visits
        .iter()
        .filter_map(|v| v.words_total)
        .fold(known_words, i64::max);
    let read_words: i64 = merged
        .iter()
        .filter(|s| s.state == SectionState::Read)
        .map(|s| s.words.max(0))
        .sum();
    let read_pct = if total_words > 0 {
        pct(read_words, total_words)
    } else {
        // No word estimates — fall back to a section-count fraction.
        let total = merged.len() as i64;
        let read = merged
            .iter()
            .filter(|s| s.state == SectionState::Read)
            .count() as i64;
        pct(read, total)
    };

    // --- stop-point: the most-recent visit's last_section ----------------
    let stopped_at = visits
        .iter()
        .max_by_key(|v| (v.started_at, v.visit_id))
        .and_then(|v| v.last_section.clone())
        .and_then(|sid| {
            let idx = merged.iter().position(|s| s.section_id == sid)?;
            // pct = top of the stop section / total height (cumulative px),
            // falling back to ordinal position when px is unavailable.
            let total_px: i64 = px_by_id.values().sum();
            let stop_pct = if total_px > 0 {
                let before: i64 = merged
                    .iter()
                    .take(idx)
                    .map(|s| px_by_id.get(&s.section_id).copied().unwrap_or(0))
                    .sum();
                pct(before, total_px)
            } else if merged.len() > 1 {
                pct(idx as i64, (merged.len() - 1) as i64)
            } else {
                0
            };
            Some(StopPoint {
                section_id: merged[idx].section_id.clone(),
                text: merged[idx].text.clone(),
                pct: stop_pct,
            })
        });

    // --- interest ranking by dwell --------------------------------------
    let top_sections = if lite {
        Vec::new()
    } else {
        let mut by_dwell: Vec<&SectionSummary> = merged.iter().filter(|s| s.dwell_ms > 0).collect();
        by_dwell.sort_by(|a, b| {
            b.dwell_ms
                .cmp(&a.dwell_ms)
                .then(a.section_idx.cmp(&b.section_idx))
        });
        by_dwell
            .into_iter()
            .take(TOP_SECTIONS)
            .map(|s| s.section_id.clone())
            .collect()
    };

    ReadingSummary {
        completion_pct: doc.pct,
        state: doc.state,
        mark: place.and_then(|p| p.mark),
        read_pct,
        is_fully_read: doc.state == ReadState::Read,
        active_ms_total,
        visit_count,
        first_read_at,
        last_read_at,
        stopped_at,
        sections: if lite { Vec::new() } else { merged },
        top_sections,
    }
}

/// Visit-resume gap: an `open` within this many seconds of the previous web
/// visit's `updated_at` resumes that row instead of starting a new one. Also
/// the liveness predicate [`since_visit_baseline`] uses, so "the current
/// visit" and "the row a new open would resume" can never drift apart.
pub const VISIT_GAP_SECS: i64 = 30 * 60;

/// One visit by a person (`history.kind = 'open'` from the website or the
/// reader surface, never an agent's `cli` open) — the input to
/// [`since_visit_baseline`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebVisit {
    pub id: i64,
    pub started_at: i64,
    pub updated_at: i64,
}

/// Where "since your last visit" measures from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SinceVisitBaseline {
    /// The baseline instant: always a visit's START, never its `updated_at`.
    pub at_unix: i64,
    /// True when the baseline is the visit still in progress (the doc changed
    /// after that visit began); false when it is the previous, finished visit.
    pub current_visit: bool,
}

/// Pure baseline rule for the since-visit banner (#19: an open is a visit,
/// not a read). `visits` is the caller's visits for one artifact, newest
/// first by `(started_at, id)`; only the first two are consulted.
///
/// A visit is *live* iff `now - updated_at < VISIT_GAP_SECS` — exactly the
/// predicate a new open uses to resume it. Live and started before the
/// working-tree change ⇒ that visit is the baseline (`current_visit`); live
/// otherwise ⇒ fall back to the previous visit; finished ⇒ it is the
/// baseline. Over-showing is the safe failure, so edits made DURING a visit
/// show next time.
pub fn since_visit_baseline(
    visits: &[WebVisit],
    working_ts: i64,
    now: i64,
) -> Option<SinceVisitBaseline> {
    let v1 = visits.first()?;
    let live = now - v1.updated_at < VISIT_GAP_SECS;
    if !live {
        return Some(SinceVisitBaseline {
            at_unix: v1.started_at,
            current_visit: false,
        });
    }
    if v1.started_at < working_ts {
        return Some(SinceVisitBaseline {
            at_unix: v1.started_at,
            current_visit: true,
        });
    }
    visits.get(1).map(|v2| SinceVisitBaseline {
        at_unix: v2.started_at,
        current_visit: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, idx: i64, words: i64, dwell: i64, enters: i64) -> ReadingSectionRow {
        ReadingSectionRow {
            visit_id: 1,
            section_id: id.to_string(),
            section_idx: idx,
            section_text: id.to_string(),
            level: 2,
            words,
            content_px: words * 5, // rough proxy so cumulative-px paths run
            dwell_ms: dwell,
            enters,
            first_at: 1000,
            last_at: 1000 + dwell / 1000,
        }
    }

    fn visit(
        id: i64,
        started: i64,
        ymax: i64,
        smax: i64,
        active: i64,
        last: Option<&str>,
    ) -> VisitRollup {
        VisitRollup {
            visit_id: id,
            started_at: started,
            updated_at: started + active / 1000,
            scroll_y_max: ymax,
            scroll_max: smax,
            active_ms: active,
            last_section: last.map(str::to_string),
            words_total: None,
        }
    }

    #[test]
    fn expected_ms_floors_and_scales() {
        assert_eq!(expected_ms(0), MIN_EXPECTED_MS);
        assert_eq!(expected_ms(-5), MIN_EXPECTED_MS);
        assert_eq!(expected_ms(200), 60_000); // 200 words @ 200wpm = 1 min
        assert_eq!(expected_ms(100), 30_000);
        assert!(expected_ms(1) >= MIN_EXPECTED_MS); // a 1-word section still floors
    }

    // invariant:19 dwell-classifier
    #[test]
    fn classify_unseen_skim_read() {
        assert_eq!(classify(0, 200, 0), SectionState::Unseen); // never entered
        assert_eq!(classify(50_000, 200, 0), SectionState::Unseen); // enters gate wins
        assert_eq!(classify(0, 200, 1), SectionState::Skim); // entered, no dwell
        assert_eq!(classify(29_999, 200, 1), SectionState::Skim); // just under 0.5×60s
        assert_eq!(classify(30_000, 200, 1), SectionState::Read); // exactly 0.5×expected
        assert_eq!(classify(60_000, 200, 1), SectionState::Read);
        // wordless heading: 0.5 × MIN_EXPECTED_MS = 250ms threshold
        assert_eq!(classify(249, 0, 1), SectionState::Skim);
        assert_eq!(classify(250, 0, 1), SectionState::Read);
    }

    #[test]
    fn summarize_empty_is_zero() {
        let s = summarize(&[], &[], None, false);
        assert_eq!(s.completion_pct, 0);
        assert_eq!(s.read_pct, 0);
        assert!(!s.is_fully_read);
        assert_eq!(s.visit_count, 0);
        assert!(s.stopped_at.is_none());
        assert!(s.sections.is_empty());
        assert!(s.top_sections.is_empty());
        assert_eq!(s.first_read_at, None);
    }

    #[test]
    fn summarize_single_visit_classifies_and_ranks() {
        let rows = vec![
            row("intro", 0, 200, 60_000, 1),  // read (full)
            row("middle", 1, 200, 40_000, 2), // read (>= 30s), most dwell after intro? 40k<60k
            row("risks", 2, 200, 5_000, 1),   // skim
            row("appendix", 3, 200, 0, 0),    // unseen (entered 0)
        ];
        let visits = vec![visit(1, 5_000, 620, 1000, 105_000, Some("risks"))];
        let s = summarize(&rows, &visits, None, false);

        assert_eq!(s.visit_count, 1);
        assert_eq!(s.completion_pct, 62); // 620/1000
        assert_eq!(s.active_ms_total, 105_000);
        // sections in document order
        let states: Vec<_> = s.sections.iter().map(|x| x.state).collect();
        assert_eq!(
            states,
            vec![
                SectionState::Read,
                SectionState::Read,
                SectionState::Skim,
                SectionState::Unseen
            ]
        );
        // read_pct words-weighted: read words 400 / total 800 = 50
        assert_eq!(s.read_pct, 50);
        // interest: intro (60k) before middle (40k); skim/unseen lower
        assert_eq!(s.top_sections.first().map(String::as_str), Some("intro"));
        assert_eq!(s.top_sections.get(1).map(String::as_str), Some("middle"));
        assert!(!s.top_sections.iter().any(|id| id == "appendix")); // zero-dwell excluded
                                                                    // stop-point is the most-recent visit's last_section
        let sp = s.stopped_at.expect("stop point");
        assert_eq!(sp.section_id, "risks");
    }

    #[test]
    fn summarize_merges_dwell_across_visits() {
        // visit 1 only skims "risks"; visit 2 finishes it → merged = Read.
        let rows = vec![
            row("risks", 0, 200, 10_000, 1), // visit 1 partial
            ReadingSectionRow {
                visit_id: 2,
                last_at: 9999,
                dwell_ms: 25_000,
                ..row("risks", 0, 200, 25_000, 1)
            },
        ];
        let visits = vec![
            visit(1, 1_000, 500, 1000, 12_000, Some("risks")),
            visit(2, 9_000, 1000, 1000, 30_000, Some("risks")),
        ];
        let s = summarize(&rows, &visits, None, false);
        assert_eq!(s.visit_count, 2);
        assert_eq!(s.completion_pct, 100); // visit 2 reached the bottom
        assert!(s.is_fully_read);
        assert_eq!(s.active_ms_total, 42_000);
        // 10k + 25k = 35k >= 30k threshold → Read
        assert_eq!(s.sections.len(), 1);
        assert_eq!(s.sections[0].state, SectionState::Read);
        assert_eq!(s.sections[0].dwell_ms, 35_000);
        assert_eq!(s.sections[0].enters, 2);
    }

    #[test]
    fn summarize_lite_omits_sections() {
        let rows = vec![row("a", 0, 200, 60_000, 1)];
        let visits = vec![visit(1, 1, 1000, 1000, 60_000, Some("a"))];
        let s = summarize(&rows, &visits, None, true);
        assert!(s.sections.is_empty());
        assert!(s.top_sections.is_empty());
        // whole-page numbers still computed
        assert_eq!(s.completion_pct, 100);
        assert_eq!(s.visit_count, 1);
    }

    // ---- places -------------------------------------------------------

    fn vs(id: &str, words: i64, dwell_ms: i64, enters: i64) -> VisitSection {
        VisitSection {
            section_id: id.into(),
            words,
            content_px: words * 5,
            dwell_ms,
            enters,
        }
    }

    fn at(section: &str, pct: u8, max_pct: u8) -> ReadingPlace {
        ReadingPlace {
            section_id: Some(section.into()),
            pct,
            max_pct,
            updated_at: 100,
            ..Default::default()
        }
    }

    /// Four sections of 100 words (read from 15 s on), the person in `last`.
    fn visit_of(last: &str, seen: [(i64, i64); 4]) -> VisitProgress {
        VisitProgress {
            started_at: 200,
            last_section: Some(last.into()),
            sections: ["a", "b", "c", "d"]
                .iter()
                .zip(seen)
                .map(|(id, (dwell, enters))| vs(id, 100, dwell, enters))
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn a_visit_counts_words_before_the_furthest_section_and_its_own_once_read() {
        let v = visit_of("c", [(20_000, 1), (1_000, 1), (1_000, 1), (0, 0)]);
        let p = place_after_visit(&ReadingPlace::default(), &v, 300).unwrap();
        assert_eq!(p.section_id.as_deref(), Some("c"));
        assert_eq!((p.pct, p.max_pct), (50, 50));
        // Staying in `c` long enough reads it; the person has not moved.
        let v = visit_of("c", [(20_000, 1), (1_000, 1), (15_000, 1), (0, 0)]);
        let p = place_after_visit(&p, &v, 310).unwrap();
        assert_eq!((p.pct, p.max_pct), (50, 75));
        // The same beacon again changes nothing.
        assert_eq!(place_after_visit(&p, &v, 320), None);
        // The end in view completes the document, however long the last
        // section is.
        let end = VisitProgress {
            reached_end: true,
            ..v
        };
        assert_eq!(place_after_visit(&p, &end, 330).unwrap().max_pct, 100);
    }

    #[test]
    fn a_load_at_the_top_keeps_the_place_and_reading_an_earlier_section_moves_it() {
        let old = at("c", 50, 75);
        // Reloaded, and left at the top for a minute.
        let top = visit_of("a", [(60_000, 1), (0, 0), (0, 0), (0, 0)]);
        assert_eq!(place_after_visit(&old, &top, 300), None);
        // Scrolled past `b`: still no move back.
        let pass = visit_of("b", [(60_000, 1), (500, 1), (0, 0), (0, 0)]);
        assert_eq!(place_after_visit(&old, &pass, 300), None);
        // `b` was read again: the place follows, the furthest point stays.
        let again = visit_of("b", [(1_000, 1), (15_000, 1), (0, 0), (0, 0)]);
        let p = place_after_visit(&old, &again, 300).unwrap();
        assert_eq!(p.section_id.as_deref(), Some("b"));
        assert_eq!((p.pct, p.max_pct), (25, 75));
    }

    #[test]
    fn a_visit_older_than_the_last_move_on_the_reader_only_moves_past_the_furthest_point() {
        let old = at("b", 25, 50);
        let seen = [(20_000, 1), (20_000, 1), (20_000, 1), (1_000, 1)];
        let stale = |last| VisitProgress {
            superseded: true,
            ..visit_of(last, seen)
        };
        // Neither back nor to where it had been before.
        for last in ["a", "c"] {
            let p = place_after_visit(&old, &stale(last), 300).unwrap();
            assert_eq!((p.section_id.as_deref(), p.pct), (Some("b"), 25));
        }
        let p = place_after_visit(&old, &stale("d"), 300).unwrap();
        assert_eq!((p.section_id.as_deref(), p.pct), (Some("d"), 75));
    }

    #[test]
    fn a_document_without_headings_goes_by_its_scroll_depth() {
        let v = VisitProgress {
            started_at: 200,
            scroll_pct: 30,
            scroll_max_pct: 60,
            ..Default::default()
        };
        let p = place_after_visit(&ReadingPlace::default(), &v, 300).unwrap();
        assert_eq!((p.section_id, p.pct, p.max_pct), (None, 30, 60));
    }

    #[test]
    fn an_unread_mark_hides_the_place_until_a_later_visit_gets_somewhere() {
        let marked = ReadingPlace {
            mark: Some(ReadMark::Unread),
            answers_seen_at: 7,
            ..at("c", 50, 75)
        };
        let seen = marked.clone().visible();
        assert_eq!((seen.section_id, seen.pct, seen.max_pct), (None, 0, 0));
        let far = visit_of("c", [(20_000, 1), (1_000, 1), (1_000, 1), (0, 0)]);
        // The visit that was open when the mark was set (at 100).
        let same_visit = VisitProgress {
            started_at: 90,
            ..far.clone()
        };
        assert_eq!(place_after_visit(&marked, &same_visit, 300), None);
        // A later one, still at the top.
        let top = visit_of("a", [(1_000, 1), (0, 0), (0, 0), (0, 0)]);
        assert_eq!(place_after_visit(&marked, &top, 300), None);
        // Further down: the mark goes and the old percentage does not return.
        let p = place_after_visit(&marked, &far, 300).unwrap();
        assert_eq!((p.mark, p.pct, p.max_pct), (None, 50, 50));
        assert_eq!(p.answers_seen_at, 7);
    }

    #[test]
    fn doc_state_puts_the_document_mark_before_the_list_mark_before_the_percentage() {
        let of = |place: Option<&ReadingPlace>, list, scrolled| {
            let d = doc_state(place, list, scrolled);
            (d.state, d.pct)
        };
        let half = at("b", 10, 50);
        let done = at("b", 10, 95);
        let read = ReadingPlace {
            mark: Some(ReadMark::Read),
            ..half.clone()
        };
        let unread = ReadingPlace {
            mark: Some(ReadMark::Unread),
            ..done.clone()
        };
        assert_eq!(of(None, None, None), (ReadState::Unread, 0));
        assert_eq!(of(None, None, Some(0)), (ReadState::InProgress, 0));
        // The place decides, not the scroll depth of some visit.
        assert_eq!(of(Some(&half), None, Some(99)), (ReadState::InProgress, 50));
        assert_eq!(of(Some(&done), None, None), (ReadState::Read, 95));
        assert_eq!(
            of(Some(&done), Some(ReadOverride::Unread), None),
            (ReadState::Unread, 95)
        );
        assert_eq!(
            of(Some(&read), Some(ReadOverride::Unread), None),
            (ReadState::Read, 100)
        );
        assert_eq!(
            of(Some(&unread), Some(ReadOverride::Read), Some(99)),
            (ReadState::Unread, 0)
        );
        // A row that only remembers seen answers says nothing about reading.
        let answers = ReadingPlace {
            answers_seen_at: 9,
            ..Default::default()
        };
        assert_eq!(
            of(Some(&answers), None, Some(40)),
            (ReadState::InProgress, 40)
        );
        assert_eq!(of(Some(&answers), None, None), (ReadState::Unread, 0));
    }

    #[test]
    fn a_section_left_on_the_reader_is_read_only_with_its_last_page() {
        // 200 words are read from 30 s on.
        let first = turn_dwell(0, 0, 90_000, 200, false);
        assert_eq!(classify(first, 200, 1), SectionState::Skim);
        let last = turn_dwell(0, 0, 500, 200, true);
        assert_eq!(classify(last, 200, 1), SectionState::Read);
        // Turning an early page of a section already read leaves it read.
        assert!(turn_dwell(last, 1, 10, 200, false) >= last);
    }

    #[test]
    fn summarize_counts_a_reader_visit_against_the_whole_document() {
        // One section of 100 words left, in a document of 1000.
        let rows = vec![row("intro", 0, 100, 60_000, 1)];
        let visits = vec![VisitRollup {
            words_total: Some(1000),
            ..visit(1, 1, 100, 1000, 60_000, Some("intro"))
        }];
        let place = at("body", 10, 10);
        let s = summarize(&rows, &visits, Some(&place), false);
        assert_eq!((s.completion_pct, s.read_pct), (10, 10));
        assert_eq!(s.state, ReadState::InProgress);
    }

    // ---- since-visit baseline (IDEA2) ---------------------------------

    fn wv(id: i64, started_at: i64, updated_at: i64) -> WebVisit {
        WebVisit {
            id,
            started_at,
            updated_at,
        }
    }

    // invariant:19 an open is a visit; the baseline is a visit's start
    #[test]
    fn since_visit_baseline_none_without_visits() {
        assert_eq!(since_visit_baseline(&[], 100, 1_000), None);
    }

    #[test]
    fn since_visit_baseline_finished_visit_is_the_baseline() {
        let now = 10_000;
        let v1 = wv(2, 1_000, 1_000 + 60);
        let b = since_visit_baseline(&[v1], 5_000, now).unwrap();
        assert_eq!(b.at_unix, 1_000);
        assert!(!b.current_visit);
    }

    #[test]
    fn since_visit_baseline_live_visit_started_before_change_is_current_visit() {
        let now = 10_000;
        let v1 = wv(2, now - 300, now - 10);
        let v2 = wv(1, 100, 200);
        let b = since_visit_baseline(&[v1, v2], now - 200, now).unwrap();
        assert_eq!(b.at_unix, now - 300);
        assert!(b.current_visit);
    }

    #[test]
    fn since_visit_baseline_live_visit_after_change_falls_back_to_previous() {
        let now = 10_000;
        let v1 = wv(2, now - 300, now - 10);
        let v2 = wv(1, 100, 200);
        let b = since_visit_baseline(&[v1, v2], now - 400, now).unwrap();
        assert_eq!(b.at_unix, 100);
        assert!(!b.current_visit);
    }

    #[test]
    fn since_visit_baseline_live_visit_after_change_without_previous_is_none() {
        let now = 10_000;
        let v1 = wv(2, now - 300, now - 10);
        assert_eq!(since_visit_baseline(&[v1], now - 400, now), None);
        // working_ts == started_at is not "before the change": still none.
        assert_eq!(since_visit_baseline(&[v1], now - 300, now), None);
    }

    #[test]
    fn since_visit_baseline_gap_boundary_equal_is_finished() {
        let now = 10_000;
        // now - updated_at == VISIT_GAP_SECS: the resume predicate is `<`,
        // so this visit is finished, not live.
        let v1 = wv(2, now - VISIT_GAP_SECS - 5, now - VISIT_GAP_SECS);
        let b = since_visit_baseline(&[v1], now, now).unwrap();
        assert_eq!(b.at_unix, now - VISIT_GAP_SECS - 5);
        assert!(!b.current_visit);
        // One second younger is live (and with no previous visit, none).
        // (working_ts not after its start, so it cannot be the current visit.)
        let live = wv(2, now - VISIT_GAP_SECS - 5, now - VISIT_GAP_SECS + 1);
        assert_eq!(
            since_visit_baseline(&[live], now - VISIT_GAP_SECS - 5, now),
            None
        );
    }
}
