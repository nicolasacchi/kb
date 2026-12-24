//! The words an omp session is writing right now (LIVEWORDS): the part of the
//! Conversation view's live tail that is in no transcript yet.
//!
//! omp writes a message to its transcript when it is finished, seconds to
//! minutes after it began. kb's extension inside omp sees the text grow and
//! reports it here, `POST /api/sessions/writing`, but only while somebody looks
//! at that terminal's Conversation view: every answer says whether anybody
//! does, and the extension sends no text otherwise.
//!
//! **Who may read it.** The terminal tier's own tail route
//! ([`super::conv_tail::tail`]) after its gate, as the additive field
//! `writing`, and nothing else. [`super::conv_tail::bound_tail`], which the
//! guest tier shares, does not know this module, so a guest's answer cannot
//! hold it. No live-status row, SSE frame, `/live` answer, log line, index or
//! capture carries it.
//!
//! **Who may write it.** The posture of `POST /api/sessions/beat`. A report is
//! taken only for a session that is omp and that the live registry holds as
//! the VERIFIED binding of a terminal; any other one is told that nobody
//! watches.
//!
//! **Secrets.** A piece of a growing text cannot be scrubbed by itself (a
//! token cut in two matches no rule), so every report carries the whole text,
//! is scrubbed as a whole, and what could still be half of a secret is held
//! back (`session_scrub::scrub_growing`). Only the result is kept.
//!
//! **Forgotten** when the message ends (the extension says so, or the
//! transcript holds it), at a `turn_end` or `end` beat, when the terminal's
//! session changes, when the extension falls silent and when nobody looks any
//! more. Memory only (LF-7), one text per terminal, bounded.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::rejection::JsonRejection;
use axum::extract::State;
use axum::http::Response;
use axum::response::IntoResponse;
use axum::Json;
use kb_core::session_scrub::scrub_growing;
use serde::{Deserialize, Serialize, Serializer};

use crate::routes::terms::{bad_request, no_store};
use crate::state::KbHandles;

/// Somebody looks while their last poll is younger than this. The view asks
/// every 3 s at least, so one lost poll changes nothing.
pub const WATCH_TTL: Duration = Duration::from_secs(10);
/// A text nobody confirmed for this long is dropped. The extension repeats an
/// unchanged one every 5 s.
pub const SILENCE_TTL: Duration = Duration::from_secs(15);
/// Terminals somebody looks at, at most; the one looked at longest ago goes.
pub const SLOTS: usize = 16;
/// Bytes of text kept per message, from its start.
pub const TEXT_MAX_BYTES: usize = 200 * 1024;
/// Text blocks kept per message.
pub const BLOCKS_MAX: usize = 64;

/// What a block of the message is: answer text, or the agent's reasoning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BlockKind {
    Text,
    Thinking,
}

/// One scrubbed block, as it is kept and answered. No `Debug`: it is text.
#[derive(Clone, Serialize)]
pub struct WordsBlock {
    pub kind: BlockKind,
    pub text: String,
}

/// The `writing` field of a tail answer.
#[derive(Serialize)]
pub struct Writing {
    /// Seconds since the message began.
    pub secs: u64,
    /// Never empty.
    #[serde(serialize_with = "as_list")]
    pub blocks: Arc<Vec<WordsBlock>>,
    /// The message is longer than what is kept of it: the rest shows when it
    /// is finished.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
}

fn as_list<S: Serializer>(blocks: &Arc<Vec<WordsBlock>>, s: S) -> Result<S::Ok, S::Error> {
    blocks.as_slice().serialize(s)
}

/// A scrubbed message in progress, ready to be kept.
pub struct Words {
    /// omp's own start time of the message, epoch milliseconds.
    pub began_ms: i64,
    /// The same instant on this process's clock.
    pub began: Instant,
    pub blocks: Vec<WordsBlock>,
    pub cut: bool,
}

struct Kept {
    began_ms: i64,
    began: Instant,
    confirmed: Instant,
    blocks: Arc<Vec<WordsBlock>>,
    cut: bool,
}

/// One terminal somebody looks at. It goes when they stop, and its text with it.
struct Slot {
    sid: String,
    looked: Instant,
    kept: Option<Kept>,
}

/// Terminal id -> who looks at it and what its session is writing.
#[derive(Default)]
pub struct WordsBook {
    slots: Mutex<HashMap<String, Slot>>,
}

impl std::fmt::Debug for WordsBook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Counts only: the slots hold text.
        let slots = self.slots.lock().unwrap_or_else(|p| p.into_inner());
        f.debug_struct("WordsBook")
            .field("slots", &slots.len())
            .finish()
    }
}

impl WordsBook {
    /// The slots, without what ran out by `now`.
    fn live(&self, now: Instant) -> MutexGuard<'_, HashMap<String, Slot>> {
        let mut slots = self.slots.lock().unwrap_or_else(|p| p.into_inner());
        slots.retain(|_, s| now.saturating_duration_since(s.looked) < WATCH_TTL);
        for s in slots.values_mut() {
            s.kept
                .take_if(|k| now.saturating_duration_since(k.confirmed) >= SILENCE_TTL);
        }
        slots
    }

    /// Somebody polls the tail of `term`, whose bound session is `sid`.
    /// Another session than before drops what the old one was writing.
    pub fn look(&self, term: &str, sid: &str, now: Instant) {
        let mut slots = self.live(now);
        if let Some(s) = slots.get_mut(term).filter(|s| s.sid == sid) {
            s.looked = now;
            return;
        }
        if slots.len() >= SLOTS && !slots.contains_key(term) {
            let oldest = slots
                .iter()
                .min_by_key(|(_, s)| s.looked)
                .map(|(k, _)| k.clone());
            if let Some(oldest) = oldest {
                slots.remove(&oldest);
            }
        }
        slots.insert(
            term.to_string(),
            Slot {
                sid: sid.to_string(),
                looked: now,
                kept: None,
            },
        );
    }

    /// Whether somebody looks at `term` while `sid` is its session.
    pub fn watched(&self, term: &str, sid: &str, now: Instant) -> bool {
        self.live(now).get(term).is_some_and(|s| s.sid == sid)
    }

    /// Keep `words` in place of what was there. Nothing is kept when nobody
    /// looks (any more); the answer says whether somebody does.
    pub fn put(&self, term: &str, sid: &str, words: Words, now: Instant) -> bool {
        let mut slots = self.live(now);
        let Some(slot) = slots.get_mut(term).filter(|s| s.sid == sid) else {
            return false;
        };
        slot.kept = (!words.blocks.is_empty()).then(|| Kept {
            began_ms: words.began_ms,
            began: words.began,
            confirmed: now,
            blocks: Arc::new(words.blocks),
            cut: words.cut,
        });
        true
    }

    /// What `sid` is writing in `term`. `landed_ms` is the start time of the
    /// newest answer in the transcript that is sent beside it: a message that
    /// is in there is never answered twice.
    pub fn read(
        &self,
        term: &str,
        sid: &str,
        landed_ms: Option<i64>,
        now: Instant,
    ) -> Option<Writing> {
        let mut slots = self.live(now);
        let slot = slots.get_mut(term).filter(|s| s.sid == sid)?;
        slot.kept
            .take_if(|k| landed_ms.is_some_and(|ms| ms >= k.began_ms));
        slot.kept.as_ref().map(|k| Writing {
            secs: now.saturating_duration_since(k.began).as_secs(),
            blocks: k.blocks.clone(),
            cut: k.cut,
        })
    }

    /// The message `sid` was writing ended.
    pub fn forget(&self, sid: &str) {
        self.forget_until(sid, i64::MAX);
    }

    /// The turn of `sid` ended at `at_unix`. A beat may arrive after the next
    /// message began; that one stays.
    pub fn forget_until(&self, sid: &str, at_unix: i64) {
        let end_ms = at_unix.saturating_mul(1000).saturating_add(999);
        let mut slots = self.live(Instant::now());
        for s in slots.values_mut().filter(|s| s.sid == sid) {
            s.kept.take_if(|k| k.began_ms <= end_ms);
        }
    }
}

/// What the extension says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    /// Does anybody look? No text comes with it.
    Asking,
    /// The message so far.
    Writing,
    /// The message is finished, or was given up.
    Ended,
}

#[derive(Deserialize)]
struct BlockIn {
    kind: BlockKind,
    text: String,
    /// Another block follows this one and it stopped growing.
    #[serde(default)]
    ended: bool,
}

/// The body of `POST /api/sessions/writing`. Unknown fields are ignored: the
/// extension and the daemon are updated separately. No `Debug`: it holds text.
#[derive(Deserialize)]
pub struct WordsBody {
    session_id: String,
    phase: Phase,
    #[serde(default)]
    began_ms: i64,
    /// How long ago that was, by the clock that made it.
    #[serde(default)]
    age_ms: u64,
    #[serde(default)]
    blocks: Vec<BlockIn>,
    /// The extension left out the end of a long message.
    #[serde(default)]
    cut: bool,
}

/// Scrub a report into what may be kept.
fn scrubbed(body: WordsBody, now: Instant) -> Words {
    let mut left = TEXT_MAX_BYTES;
    let mut cut = body.cut || body.blocks.len() > BLOCKS_MAX;
    let mut blocks = Vec::new();
    for b in body.blocks.into_iter().take(BLOCKS_MAX) {
        let mut end = b.text.len().min(left);
        while !b.text.is_char_boundary(end) {
            end -= 1;
        }
        let whole = end == b.text.len();
        left -= end;
        // A text that was cut here is one whose end is not known.
        let text = scrub_growing(&b.text[..end], b.ended && whole);
        if !text.trim().is_empty() {
            blocks.push(WordsBlock { kind: b.kind, text });
        }
        if !whole {
            cut = true;
            break;
        }
    }
    Words {
        began_ms: body.began_ms,
        began: now
            .checked_sub(Duration::from_millis(body.age_ms))
            .unwrap_or(now),
        blocks,
        cut,
    }
}

/// `POST /api/sessions/writing`: `{watched}`, whatever was reported.
pub async fn report(
    State(state): State<Arc<KbHandles>>,
    body: Result<Json<WordsBody>, JsonRejection>,
) -> Response<Body> {
    let Ok(Json(body)) = body else {
        return bad_request("invalid body");
    };
    let watched = take(&state, body).await;
    no_store(Json(serde_json::json!({ "watched": watched })).into_response())
}

/// Act on a report; whether anybody looks.
async fn take(state: &Arc<KbHandles>, body: WordsBody) -> bool {
    if !state.config.read().await.terminal.enabled() {
        return false;
    }
    let sid = body.session_id.clone();
    let now_unix = chrono::Utc::now().timestamp();
    // The VERIFIED binding only, as for the tail that shows the words.
    let Some(term) = state.live_registry.term_for_session(&sid, now_unix) else {
        return false;
    };
    let omp = state
        .live_registry
        .session_for_term(&term, now_unix)
        .is_some_and(|(row, _, _)| row.session_id == sid && row.harness == "omp");
    if !omp {
        return false;
    }
    let book = &state.terminals.words;
    if body.phase == Phase::Ended {
        book.forget(&sid);
    }
    if !book.watched(&term, &sid, Instant::now()) {
        return false;
    }
    if body.phase != Phase::Writing {
        return true;
    }
    // CPU work over the whole text, off the async workers.
    let words = tokio::task::spawn_blocking(move || scrubbed(body, Instant::now())).await;
    let Ok(words) = words else {
        book.forget(&sid);
        return true;
    };
    // Counts only, never a byte of the text.
    tracing::debug!(
        term = %term,
        blocks = words.blocks.len(),
        cut = words.cut,
        "words in progress reported"
    );
    book.put(&term, &sid, words, Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "sk-EXAMPLEEXAMPLEEXAMPLEEXAMPLE";

    fn body(blocks: &[(&str, bool)]) -> WordsBody {
        WordsBody {
            session_id: "s1".into(),
            phase: Phase::Writing,
            began_ms: 5_000,
            age_ms: 24_000,
            blocks: blocks
                .iter()
                .map(|(t, ended)| BlockIn {
                    kind: BlockKind::Text,
                    text: (*t).to_string(),
                    ended: *ended,
                })
                .collect(),
            cut: false,
        }
    }

    fn words(began_ms: i64, text: &str, now: Instant) -> Words {
        Words {
            began_ms,
            began: now,
            blocks: vec![WordsBlock {
                kind: BlockKind::Text,
                text: text.into(),
            }],
            cut: false,
        }
    }

    fn text_of(w: Option<Writing>) -> Option<String> {
        w.map(|w| w.blocks.iter().map(|b| b.text.as_str()).collect())
    }

    fn after(t: Instant, secs: u64) -> Instant {
        t + Duration::from_secs(secs)
    }

    #[test]
    fn nothing_is_kept_while_nobody_looks() {
        let b = WordsBook::default();
        let t = Instant::now();
        assert!(!b.watched("t1", "s1", t));
        assert!(!b.put("t1", "s1", words(1, "x", t), t));
        b.look("t1", "s1", t);
        assert!(b.read("t1", "s1", None, t).is_none(), "nothing was kept");
        assert!(b.put("t1", "s1", words(1, "x", t), t));
        assert_eq!(text_of(b.read("t1", "s1", None, t)).as_deref(), Some("x"));
        // They stopped looking: the text goes too, and does not come back.
        let later = t + WATCH_TTL;
        assert!(!b.watched("t1", "s1", later));
        b.look("t1", "s1", later);
        assert!(b.read("t1", "s1", None, later).is_none());
    }

    #[test]
    fn silence_drops_the_text_and_a_repeat_keeps_it() {
        let b = WordsBook::default();
        let t = Instant::now();
        b.look("t1", "s1", t);
        assert!(b.put("t1", "s1", words(1, "x", t), t));
        for s in [5, 10] {
            b.look("t1", "s1", after(t, s));
        }
        assert!(b.put("t1", "s1", words(1, "x", t), after(t, 10)));
        for s in [15, 20, 24] {
            b.look("t1", "s1", after(t, s));
        }
        let w = b.read("t1", "s1", None, after(t, 24)).expect("confirmed");
        assert_eq!(w.secs, 24, "since the message began, not since the report");
        b.look("t1", "s1", after(t, 25));
        assert!(b.read("t1", "s1", None, after(t, 25)).is_none());
    }

    #[test]
    fn another_session_in_the_terminal_drops_the_text_of_the_old_one() {
        let b = WordsBook::default();
        let t = Instant::now();
        b.look("t1", "s1", t);
        assert!(b.put("t1", "s1", words(1, "old", t), t));
        assert!(b.read("t1", "s2", None, t).is_none());
        b.look("t1", "s2", t);
        assert!(!b.put("t1", "s1", words(1, "old", t), t), "it is not shown");
        b.look("t1", "s1", t);
        assert!(b.read("t1", "s1", None, t).is_none(), "nor kept");
    }

    #[test]
    fn the_end_of_the_message_or_of_the_turn_drops_the_text() {
        let b = WordsBook::default();
        let t = Instant::now();
        b.look("t1", "s1", t);
        assert!(b.put("t1", "s1", words(5_500, "x", t), t));
        b.forget("s2");
        // A beat of the turn before this message.
        b.forget_until("s1", 4);
        assert!(b.read("t1", "s1", None, t).is_some());
        b.forget_until("s1", 5);
        assert!(b.read("t1", "s1", None, t).is_none());
        assert!(b.put("t1", "s1", words(5_500, "x", t), t));
        b.forget("s1");
        assert!(b.read("t1", "s1", None, t).is_none());
    }

    #[test]
    fn a_message_the_transcript_holds_is_not_answered_again() {
        let b = WordsBook::default();
        let t = Instant::now();
        b.look("t1", "s1", t);
        assert!(b.put("t1", "s1", words(5_000, "x", t), t));
        assert!(b.read("t1", "s1", Some(4_999), t).is_some());
        assert!(b.read("t1", "s1", Some(5_000), t).is_none());
        assert!(b.read("t1", "s1", None, t).is_none(), "gone for good");
    }

    #[test]
    fn the_book_is_bounded() {
        let b = WordsBook::default();
        let t = Instant::now();
        for i in 0..SLOTS + 1 {
            b.look(&format!("t{i}"), "s", t + Duration::from_millis(i as u64));
        }
        let now = t + Duration::from_secs(1);
        assert!(!b.watched("t0", "s", now), "looked at longest ago");
        assert!(b.watched("t1", "s", now));
        assert_eq!(b.live(now).len(), SLOTS);
    }

    #[test]
    fn a_secret_cut_in_two_is_not_kept_in_any_report() {
        let full = format!("the key {SECRET} is set");
        for cut in 0..=full.len() {
            let w = scrubbed(body(&[(&full[..cut], false)]), Instant::now());
            for b in &w.blocks {
                assert!(!b.text.contains("sk-"), "at {cut}: {}", b.text);
            }
        }
        let w = scrubbed(body(&[(&full, true)]), Instant::now());
        assert_eq!(w.blocks[0].text, "the key [redacted:api-key] is set");
    }

    #[test]
    fn a_long_message_is_cut_at_its_end_and_the_cut_holds_a_secret_back() {
        let pad = "ab ".repeat(TEXT_MAX_BYTES / 3 - 4);
        let long = format!("{pad}{SECRET} and more");
        let w = scrubbed(body(&[(&long, true), ("next", true)]), Instant::now());
        assert!(w.cut);
        assert_eq!(w.blocks.len(), 1);
        assert!(w.blocks[0].text.len() <= TEXT_MAX_BYTES);
        assert!(!w.blocks[0].text.contains("sk-"));

        let many: Vec<(&str, bool)> = vec![("a b", true); BLOCKS_MAX + 1];
        let w = scrubbed(body(&many), Instant::now());
        assert!(w.cut);
        assert_eq!(w.blocks.len(), BLOCKS_MAX);
    }

    #[test]
    fn debug_prints_no_text() {
        let b = WordsBook::default();
        let t = Instant::now();
        b.look("t1", "s1", t);
        assert!(b.put("t1", "s1", words(1, "private words", t), t));
        assert_eq!(format!("{b:?}"), "WordsBook { slots: 1 }");
    }
}
