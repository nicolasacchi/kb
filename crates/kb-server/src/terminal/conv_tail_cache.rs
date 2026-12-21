//! The terminal tier's Conversation-tail state (TAILCORE): one small cache,
//! keyed per terminal, that holds the SCRUBBED incremental interpretation of
//! the bound session's in-progress transcript and the last answer composed
//! from it.
//!
//! This is deliberately NOT [`crate::live_tail_cache`]: that cache serves the
//! loopback-only `/live` lane over unscrubbed bytes; sharing it would put
//! unscrubbed carries and scrubbed ones in one store. Here every byte that
//! reaches [`Entry::ingest`] is secrets-scrubbed FIRST, so nothing in this
//! module ever holds more than the `/view` floor allows a non-loopback
//! caller to see.
//!
//! **omp sessions (OMPTAIL).** The runner returns omp's own JSONL, which an
//! [`OmpTailTranslator`] owned by the entry turns into Claude-shaped lines
//! BEFORE the scrub, so the interpreter and every retained turn are scrubbed
//! exactly as for Claude. The translator itself holds the few raw fields it
//! needs to translate later lines (a bounded map of tool intents, the model
//! name, response ids): memory only, never answered or printed as such, and
//! an intent reaches a caller only inside a line that went through the scrub.
//!
//! **Never persisted.** Everything lives in this process's memory (LF-7):
//! no file, no event, no log line carries a transcript byte. [`Entry`] and
//! [`ConvTailCache`] implement `Debug` by hand and print counts only.
//!
//! **Shape.** [`ConvTailCache`] is a capacity-16 LRU of per-terminal slots;
//! each slot is an async mutex, so polls of one terminal are single-flight
//! (a second poll waits for the first and then finds a fresh answer), while
//! the `std` mutex over the map is only ever held for a lookup, never across
//! an `.await` (#15).

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kb_core::session_scrub::{scrub_transcript, ScrubOptions};
use kb_core::sessions::omp_tail::OmpTailTranslator;
use kb_core::sessions::tail::swap_inline_images;
use kb_core::sessions::view::{
    view_append, view_snapshot, Turn, TurnStability, ViewCarry, ViewEvent,
};
use serde::Serialize;

/// The wire schema string.
pub const SCHEMA: &str = "kb-conv-tail/1";
/// How many terminals' tails are kept.
pub const CACHE_CAPACITY: usize = 16;
/// The runner is read at most this often per terminal.
pub const MIN_READ_INTERVAL: Duration = Duration::from_secs(1);
/// A slot idle this long is dropped and the next poll bootstraps afresh.
pub const IDLE_TTL: Duration = Duration::from_secs(5 * 60);
/// Closed turns retained per terminal (newest win).
pub const RETAIN_TURNS: usize = 400;
/// Serialized bytes of closed turns retained per terminal (newest win).
pub const RETAIN_BYTES: usize = 4 * 1024 * 1024;

/// A reason the tail is not available, on the wire (closed set).
pub const REASON_UNBOUND: &str = "unbound";
pub const REASON_UNSUPPORTED_HARNESS: &str = "unsupported-harness";
pub const REASON_NOT_FOUND: &str = "not-found";
pub const REASON_UNAVAILABLE: &str = "tail-unavailable";

/// One turn of the tail: the `/view` turn JSON plus two additive flags.
#[derive(Debug, Clone, Serialize)]
pub struct TailTurn {
    #[serde(flatten)]
    pub turn: Turn,
    /// The turn is still being written; it is replaced in place by its
    /// closed form (same id) on a later poll.
    pub provisional: bool,
    /// The id is derived from a record uuid, so it equals the id the same
    /// turn has in a capture. An unstable id (ordinal-derived, restarting
    /// after a bootstrap) must never be matched against a capture.
    pub stable: bool,
}

/// The composed answer, WITHOUT its `as_of_unix` (stamped when serialized, so
/// an idle poll can reuse one composed answer).
#[derive(Debug, Clone, Serialize)]
pub struct TailAnswer {
    pub schema: &'static str,
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub turns: Vec<TailTurn>,
    /// The newest turn id of the last landed capture, when the daemon has
    /// that capture's view at hand; `null` otherwise.
    pub capture_newest_turn_id: Option<String>,
    /// The source offset the daemon has consumed (an advisory resume hint).
    pub next_from: u64,
    /// The transcript size at the last read.
    pub size: u64,
    /// `after` was given (or known) and is not in the window: the turns
    /// between the capture and the first returned turn are missing.
    pub gap: bool,
}

impl TailAnswer {
    /// An unavailable answer: a reason, no turns.
    pub fn unavailable(reason: &'static str, session_id: Option<String>) -> Self {
        Self {
            schema: SCHEMA,
            available: false,
            reason: Some(reason),
            session_id,
            turns: Vec::new(),
            capture_newest_turn_id: None,
            next_from: 0,
            size: 0,
            gap: false,
        }
    }
}

/// What [`Entry::compose`] keyed its last answer on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ComposeKey {
    generation: u64,
    after: Option<String>,
    capture_newest: Option<String>,
}

/// One terminal's tail state.
#[derive(Default)]
pub struct Entry {
    sid: String,
    inode: u64,
    next_offset: u64,
    size: u64,
    /// Source offset of the first byte this entry ingested.
    window_start: u64,
    carry: ViewCarry,
    stability: TurnStability,
    closed: VecDeque<(TailTurn, usize)>,
    closed_bytes: usize,
    trimmed: bool,
    /// Bumped whenever the interpreted state changes.
    generation: u64,
    primed: bool,
    last_read: Option<Instant>,
    read_unix: i64,
    failure: Option<&'static str>,
    capture_newest: Option<String>,
    cached: Option<(ComposeKey, Arc<TailAnswer>)>,
    /// OMPTAIL: the session's cwd when this is an omp session, which is what
    /// marks the runner's lines as omp JSONL. Survives a reset.
    omp_cwd: Option<String>,
    /// OMPTAIL: the translator, built on first use and dropped by a reset.
    omp: Option<OmpTailTranslator>,
    /// OMPTAIL: the last ingest found entries that leave the branch this
    /// entry was following; what it holds is stale until a fresh window.
    branch_reset: bool,
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Counts only: the carry and the turns hold transcript text.
        f.debug_struct("Entry")
            .field("inode", &self.inode)
            .field("next_offset", &self.next_offset)
            .field("size", &self.size)
            .field("closed_turns", &self.closed.len())
            .field("primed", &self.primed)
            .field("generation", &self.generation)
            .finish()
    }
}

impl Entry {
    pub fn new(sid: &str) -> Self {
        Self {
            sid: sid.to_string(),
            ..Self::default()
        }
    }

    /// An entry for an omp session running in `cwd`: every ingested line
    /// passes through the omp translator first (OMPTAIL).
    pub fn new_omp(sid: &str, cwd: &str) -> Self {
        Self {
            sid: sid.to_string(),
            omp_cwd: Some(cwd.to_string()),
            ..Self::default()
        }
    }

    pub fn sid(&self) -> &str {
        &self.sid
    }

    /// True for an entry built by [`Entry::new_omp`].
    pub fn is_omp(&self) -> bool {
        self.omp_cwd.is_some()
    }

    /// Whether the last ingest left the branch it was following (OMPTAIL);
    /// reading the flag clears it.
    pub fn take_branch_reset(&mut self) -> bool {
        std::mem::take(&mut self.branch_reset)
    }

    pub fn is_primed(&self) -> bool {
        self.primed
    }

    pub fn inode(&self) -> u64 {
        self.inode
    }

    pub fn next_offset(&self) -> u64 {
        self.next_offset
    }

    pub fn failure(&self) -> Option<&'static str> {
        self.failure
    }

    pub fn set_failure(&mut self, reason: Option<&'static str>) {
        self.failure = reason;
    }

    pub fn capture_newest(&self) -> Option<&str> {
        self.capture_newest.as_deref()
    }

    pub fn set_capture_newest(&mut self, id: Option<String>) {
        self.capture_newest = id;
    }

    /// True when the runner may be read again (at most once per
    /// [`MIN_READ_INTERVAL`]).
    pub fn read_due(&self, now: Instant) -> bool {
        self.last_read
            .is_none_or(|t| now.saturating_duration_since(t) >= MIN_READ_INTERVAL)
    }

    /// True when the slot has sat unused past [`IDLE_TTL`].
    pub fn idle_expired(&self, now: Instant) -> bool {
        self.last_read
            .is_some_and(|t| now.saturating_duration_since(t) >= IDLE_TTL)
    }

    /// Record that the runner was just read (success or failure).
    pub fn mark_read(&mut self, now: Instant, now_unix: i64) {
        self.last_read = Some(now);
        self.read_unix = now_unix;
    }

    pub fn read_unix(&self) -> i64 {
        self.read_unix
    }

    /// Drop everything interpreted so far (a bootstrap, a restart, a new
    /// window). Identity and the read clock survive.
    pub fn reset_state(&mut self) {
        let sid = std::mem::take(&mut self.sid);
        let last_read = self.last_read;
        let read_unix = self.read_unix;
        let capture_newest = self.capture_newest.take();
        let omp_cwd = self.omp_cwd.take();
        let generation = self.generation + 1;
        *self = Self {
            sid,
            omp_cwd,
            last_read,
            read_unix,
            capture_newest,
            generation,
            ..Self::default()
        };
    }

    /// Record the position a read reached.
    pub fn set_position(&mut self, inode: u64, next_offset: u64, size: u64) {
        if (self.inode, self.next_offset, self.size) != (inode, next_offset, size) {
            // `next_from`/`size` ride the answer, so it is a new answer.
            self.generation += 1;
        }
        self.inode = inode;
        self.next_offset = next_offset;
        self.size = size;
        self.primed = true;
    }

    pub fn set_window_start(&mut self, start: u64) {
        self.window_start = start;
    }

    pub fn window_start(&self) -> u64 {
        self.window_start
    }

    /// Feed complete transcript lines. Order is load-bearing: inline images
    /// are swapped for refs, then the SECRETS scrub runs on the delta, and
    /// only then do the lines reach the interpreter, so nothing this entry
    /// holds was ever unscrubbed.
    ///
    /// Per-delta scrubbing equals scrubbing the whole document because every
    /// delta ends at a newline and every JSONL record starts with `{`:
    /// the cut rule `SecretScrubStream` documents (no secrets pattern can
    /// match across a `\n` followed by `{`). The one construct that can span
    /// physical lines, a multi-line PEM body, cannot occur inside a JSONL
    /// string (its newlines are escaped); a non-JSON line is an unparseable
    /// line, which the interpreter folds into a text-free `Raw` item.
    ///
    /// OMPTAIL: an omp entry first translates the runner's lines into
    /// Claude-shaped ones; the cut rule holds for them too (the translator
    /// emits whole newline-terminated JSON objects). A chunk that leaves the
    /// branch raises [`Entry::take_branch_reset`].
    pub fn ingest(&mut self, raw: &str) {
        if raw.is_empty() {
            return;
        }
        if let Some(cwd) = &self.omp_cwd {
            if self.omp.is_none() {
                self.omp = Some(OmpTailTranslator::new(&self.sid, cwd));
            }
        }
        let translated = self.omp.as_mut().map(|t| t.push(raw));
        let raw = match &translated {
            Some(chunk) => {
                if chunk.reset {
                    self.branch_reset = true;
                }
                chunk.lines.as_str()
            }
            None => raw,
        };
        if raw.is_empty() {
            return;
        }
        let swapped = swap_inline_images(raw);
        let (scrubbed, _report) = scrub_transcript(&swapped, &ScrubOptions::secrets_only());
        self.stability.observe(&scrubbed);
        let carry = std::mem::take(&mut self.carry);
        let (events, carry) = view_append(carry, &scrubbed);
        self.carry = carry;
        for event in events {
            if let ViewEvent::TurnClosed(mut turn) = event {
                // Line indices count from the window start: meaningless to a
                // caller, and bytes it never needs.
                turn.raw_lines.clear();
                let stable = self.stability.is_stable(&turn.id);
                self.push_closed(TailTurn {
                    turn,
                    provisional: false,
                    stable,
                });
            }
        }
        self.generation += 1;
    }

    fn push_closed(&mut self, t: TailTurn) {
        let n = serde_json::to_vec(&t).map_or(0, |v| v.len());
        self.closed_bytes += n;
        self.closed.push_back((t, n));
        while self.closed.len() > 1
            && (self.closed.len() > RETAIN_TURNS || self.closed_bytes > RETAIN_BYTES)
        {
            if let Some((_, n)) = self.closed.pop_front() {
                self.closed_bytes = self.closed_bytes.saturating_sub(n);
                self.trimmed = true;
            }
        }
    }

    /// Whether a STABLE turn with this id is in the window.
    pub fn contains_stable(&self, id: &str) -> bool {
        self.closed.iter().any(|(t, _)| t.stable && t.turn.id == id)
            || view_snapshot(&self.carry)
                .iter()
                .any(|t| self.stability.is_stable(&t.id) && t.id == id)
    }

    /// The answer for `after` (the capture's newest turn id), reusing the last
    /// one when nothing it depends on changed.
    pub fn compose(&mut self, after: Option<&str>) -> Arc<TailAnswer> {
        let key = ComposeKey {
            generation: self.generation,
            after: after.map(str::to_string),
            capture_newest: self.capture_newest.clone(),
        };
        if let Some((k, a)) = &self.cached {
            if *k == key {
                return a.clone();
            }
        }
        let mut all: Vec<TailTurn> = self.closed.iter().map(|(t, _)| t.clone()).collect();
        for mut turn in view_snapshot(&self.carry) {
            turn.raw_lines.clear();
            let stable = self.stability.is_stable(&turn.id);
            all.push(TailTurn {
                turn,
                provisional: true,
                stable,
            });
        }
        let (turns, gap) = match after {
            None => (all, false),
            Some(a) => match all.iter().position(|t| t.stable && t.turn.id == a) {
                Some(i) => {
                    // Strictly after the capture's newest turn, except that
                    // a turn still being written is re-sent: the capture
                    // holds only an earlier part of it.
                    let from = if all[i].provisional { i } else { i + 1 };
                    (all.split_off(from), false)
                }
                None => (all, true),
            },
        };
        let answer = Arc::new(TailAnswer {
            schema: SCHEMA,
            available: true,
            reason: None,
            session_id: Some(self.sid.clone()),
            turns,
            capture_newest_turn_id: self.capture_newest.clone(),
            next_from: self.next_offset,
            size: self.size,
            gap,
        });
        self.cached = Some((key, answer.clone()));
        answer
    }
}

struct Inner {
    map: HashMap<String, Arc<tokio::sync::Mutex<Entry>>>,
    /// Least recently used first.
    order: VecDeque<String>,
}

/// A capacity-bounded LRU of per-terminal tail slots.
pub struct ConvTailCache {
    inner: Mutex<Inner>,
    capacity: usize,
}

impl Default for ConvTailCache {
    fn default() -> Self {
        Self::with_capacity(CACHE_CAPACITY)
    }
}

impl std::fmt::Debug for ConvTailCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConvTailCache")
            .field("slots", &self.len())
            .field("capacity", &self.capacity)
            .finish()
    }
}

impl ConvTailCache {
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            inner: Mutex::new(Inner {
                map: HashMap::new(),
                order: VecDeque::new(),
            }),
            capacity: capacity.max(1),
        }
    }

    /// The slot for `term` (created empty on a miss), marked most recently
    /// used. The returned mutex is what makes a poll single-flight.
    pub fn slot(&self, term: &str) -> Arc<tokio::sync::Mutex<Entry>> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = g.map.get(term).cloned() {
            if let Some(p) = g.order.iter().position(|t| t == term) {
                g.order.remove(p);
            }
            g.order.push_back(term.to_string());
            return s;
        }
        let slot = Arc::new(tokio::sync::Mutex::new(Entry::default()));
        g.map.insert(term.to_string(), slot.clone());
        g.order.push_back(term.to_string());
        while g.order.len() > self.capacity {
            if let Some(old) = g.order.pop_front() {
                g.map.remove(&old);
            }
        }
        slot
    }

    pub fn len(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn contains(&self, term: &str) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map
            .contains_key(term)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uu(n: u32) -> String {
        format!("{n:08x}-0000-4000-8000-000000000000")
    }

    fn user(n: u32, text: &str) -> String {
        format!(
            "{{\"type\":\"user\",\"uuid\":\"{}\",\"timestamp\":\"2026-05-27T08:00:{:02}Z\",\"message\":{{\"role\":\"user\",\"content\":\"{text}\"}}}}\n",
            uu(n),
            n % 60
        )
    }

    fn asst(n: u32, rid: &str, text: &str) -> String {
        format!(
            "{{\"type\":\"assistant\",\"uuid\":\"{}\",\"timestamp\":\"2026-05-27T08:00:{:02}Z\",\"message\":{{\"id\":\"{rid}\",\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"{text}\"}}]}}}}\n",
            uu(n),
            n % 60
        )
    }

    fn tid(n: u32) -> String {
        kb_core::sessions::view::turn_id_from_uuid(&uu(n))
    }

    fn ids(a: &TailAnswer) -> Vec<(String, bool, bool)> {
        a.turns
            .iter()
            .map(|t| (t.turn.id.clone(), t.provisional, t.stable))
            .collect()
    }

    #[test]
    fn the_open_turn_is_provisional_then_closes_with_the_same_id() {
        let mut e = Entry::new("s1");
        e.ingest(&format!("{}{}", user(1, "q"), asst(2, "m1", "partial")));
        let a = e.compose(None);
        assert_eq!(
            ids(&a),
            vec![(tid(1), false, true), (tid(2), true, true)],
            "{:?}",
            ids(&a)
        );
        // The turn closes: same id, no longer provisional.
        e.ingest(&user(3, "next"));
        let a = e.compose(None);
        assert_eq!(
            ids(&a),
            vec![
                (tid(1), false, true),
                (tid(2), false, true),
                (tid(3), false, true)
            ]
        );
    }

    #[test]
    fn after_selects_strictly_newer_turns_and_resends_a_still_open_one() {
        let mut e = Entry::new("s1");
        e.ingest(&format!(
            "{}{}{}{}",
            user(1, "q1"),
            asst(2, "m1", "a1"),
            user(3, "q2"),
            asst(4, "m2", "a2 so far")
        ));
        // The capture ended at turn 2 (closed): only 3 and 4 follow.
        let a = e.compose(Some(tid(2).as_str()));
        assert!(!a.gap);
        assert_eq!(
            ids(&a).iter().map(|t| t.0.clone()).collect::<Vec<_>>(),
            vec![tid(3), tid(4)]
        );
        // The capture ended mid-turn 4 (still open here): 4 is re-sent.
        let a = e.compose(Some(tid(4).as_str()));
        assert!(!a.gap);
        assert_eq!(ids(&a), vec![(tid(4), true, true)]);
        // The capture is fully caught up with a closed last turn: nothing.
        e.ingest(&user(5, "q3"));
        let a = e.compose(Some(tid(5).as_str()));
        assert!(!a.gap);
        assert!(a.turns.is_empty(), "{:?}", ids(&a));
        // An id the window does not contain is a gap, never invented turns.
        let a = e.compose(Some("t-deadbeef0000"));
        assert!(a.gap);
        assert_eq!(a.turns.len(), 5, "the real window, no fabricated turn");
    }

    #[test]
    fn an_unstable_id_never_matches_a_capture_id() {
        let mut e = Entry::new("s1");
        // No uuid anywhere: ordinal-derived ids.
        e.ingest(
            "{\"type\":\"user\",\"timestamp\":\"2026-05-27T08:00:01Z\",\"message\":{\"role\":\"user\",\"content\":\"q\"}}\n\
             {\"type\":\"assistant\",\"timestamp\":\"2026-05-27T08:00:02Z\",\"message\":{\"id\":\"m1\",\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"a\"}]}}\n",
        );
        let a = e.compose(None);
        assert!(a.turns.len() >= 2);
        assert!(a.turns.iter().all(|t| !t.stable), "{:?}", ids(&a));
        // Even an exact id match is refused: it would be a coincidence.
        let first = a.turns[0].turn.id.clone();
        assert!(!e.contains_stable(&first));
        let a = e.compose(Some(first.as_str()));
        assert!(a.gap);
    }

    #[test]
    fn a_secret_is_redacted_before_the_carry_and_never_stored() {
        let secret = "sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz0123456789-TESTONLY";
        let mut e = Entry::new("s1");
        e.ingest(&user(1, &format!("here is my key {secret} ok")));
        e.ingest(&asst(2, "m1", &format!("I will not repeat {secret}")));
        let a = e.compose(None);
        let body = serde_json::to_string(&*a).unwrap();
        assert!(!body.contains(secret), "{body}");
        assert!(!body.contains("AbCdEfGhIjKlMnOpQrStUvWxYz"), "{body}");
        assert!(body.contains("redacted"), "the redaction marker is visible");
        let dbg = format!("{e:?}");
        assert!(
            !dbg.contains("redacted") && !dbg.contains("here is my key"),
            "{dbg}"
        );
    }

    /// Scrubbing each delta separately equals scrubbing the whole document,
    /// with secrets sitting at, and spanning to, the chunk edges.
    #[test]
    fn per_delta_scrubbing_equals_whole_document_scrubbing_at_every_cut() {
        let secrets = [
            "sk-ant-api03-EdgeSecretAAAAAAAAAAAAAAAAAAAAAAAA-TESTONLY",
            "ghp_0123456789abcdefghijklmnopqrstuvwxyzAB",
            "AKIAIOSFODNN7EXAMPLE",
        ];
        let mut doc = String::new();
        for (i, s) in secrets.iter().enumerate() {
            let n = i as u32 * 2 + 1;
            // A secret as the very last token of a line, and one that
            // follows a label whose value is on the same line.
            doc.push_str(&user(n, &format!("password: {s}")));
            doc.push_str(&asst(n + 1, "m", &format!("token={s}")));
        }
        let scrub = |t: &str| scrub_transcript(t, &ScrubOptions::secrets_only()).0;
        let whole = scrub(&doc);
        for s in secrets {
            assert!(
                !whole.contains(s),
                "the whole-document scrub must redact {s}"
            );
        }
        let lines: Vec<&str> = doc.split_inclusive('\n').collect();
        for cut_every in 1..=lines.len() {
            let per_delta: String = lines
                .chunks(cut_every)
                .map(|c| scrub(&c.concat()))
                .collect();
            assert_eq!(per_delta, whole, "cut every {cut_every} line(s)");
        }
    }

    #[test]
    fn closed_turns_are_bounded_and_the_newest_survive() {
        let mut e = Entry::new("s1");
        let mut doc = String::new();
        for n in 0..(RETAIN_TURNS as u32 + 60) {
            doc.push_str(&user(n * 2 + 1, "q"));
            doc.push_str(&asst(n * 2 + 2, &format!("m{n}"), "a"));
        }
        e.ingest(&doc);
        let a = e.compose(None);
        assert!(a.turns.len() <= RETAIN_TURNS + 1, "{}", a.turns.len());
        let last = a.turns.last().unwrap();
        assert_eq!(last.turn.id, tid((RETAIN_TURNS as u32 + 59) * 2 + 2));
        // The join with a capture whose newest turn was trimmed is a gap.
        let a = e.compose(Some(tid(1).as_str()));
        assert!(a.gap);
    }

    #[test]
    fn composing_twice_without_a_change_reuses_the_answer() {
        let mut e = Entry::new("s1");
        e.ingest(&user(1, "q"));
        let a = e.compose(None);
        let b = e.compose(None);
        assert!(Arc::ptr_eq(&a, &b), "an idle poll is served from the cache");
        let c = e.compose(Some(tid(1).as_str()));
        assert!(!Arc::ptr_eq(&a, &c), "another `after` is another answer");
        e.ingest(&asst(2, "m", "x"));
        let d = e.compose(Some(tid(1).as_str()));
        assert!(!Arc::ptr_eq(&c, &d), "new bytes invalidate the answer");
    }

    #[test]
    fn the_read_clock_allows_one_read_per_second() {
        let mut e = Entry::new("s1");
        let t0 = Instant::now();
        assert!(e.read_due(t0), "never read: due");
        e.mark_read(t0, 100);
        assert!(!e.read_due(t0 + Duration::from_millis(900)));
        assert!(e.read_due(t0 + MIN_READ_INTERVAL));
        assert!(!e.idle_expired(t0 + Duration::from_secs(60)));
        assert!(e.idle_expired(t0 + IDLE_TTL));
    }

    #[test]
    fn reset_keeps_identity_and_drops_everything_interpreted() {
        let mut e = Entry::new("s1");
        e.ingest(&format!("{}{}", user(1, "q"), asst(2, "m", "a")));
        e.set_position(7, 100, 100);
        e.set_capture_newest(Some("t-abc".into()));
        e.reset_state();
        assert_eq!(e.sid(), "s1");
        assert!(!e.is_primed());
        assert!(e.compose(None).turns.is_empty());
        assert_eq!(e.capture_newest(), Some("t-abc"));
    }

    // ---- OMPTAIL: an omp session's entry ------------------------------------

    const OMP_SID: &str = "0a1b2c3d-0000-4000-8000-000000000000";

    /// One omp `message` entry (omp's own JSONL, not a Claude line).
    fn omp_line(n: u32, parent: Option<u32>, role: &str, text: &str) -> String {
        let parent = parent.map_or("null".to_string(), |p| format!("\"{p:08x}\""));
        format!(
            "{{\"type\":\"message\",\"id\":\"{n:08x}\",\"parentId\":{parent},\"timestamp\":\"2026-05-27T08:00:{:02}Z\",\"message\":{{\"role\":\"{role}\",\"content\":[{{\"type\":\"text\",\"text\":\"{text}\"}}]}}}}\n",
            n % 60
        )
    }

    /// The turn id of omp entry `n`: its 8-hex id plus the session id's
    /// second group (the U1 line uuid, first 12 hex digits).
    fn omp_tid(n: u32) -> String {
        format!("t-{n:08x}0000")
    }

    #[test]
    fn an_omp_entry_translates_before_it_interprets_and_its_ids_are_stable() {
        let mut e = Entry::new_omp(OMP_SID, "/work/proj");
        assert!(e.is_omp());
        assert!(!Entry::new(OMP_SID).is_omp());
        e.ingest(&format!(
            "{}{}",
            omp_line(1, None, "user", "q"),
            omp_line(2, Some(1), "assistant", "partial")
        ));
        assert!(!e.take_branch_reset());
        let a = e.compose(None);
        assert_eq!(
            ids(&a),
            vec![(omp_tid(1), false, true), (omp_tid(2), true, true)],
            "{:?}",
            ids(&a)
        );
        // A delta that extends the branch closes the open turn.
        e.ingest(&omp_line(3, Some(2), "user", "next"));
        assert!(!e.take_branch_reset());
        let a = e.compose(Some(omp_tid(2).as_str()));
        assert!(!a.gap);
        assert_eq!(ids(&a), vec![(omp_tid(3), false, true)]);
    }

    #[test]
    fn an_omp_secret_is_redacted_after_translation() {
        let secret = "sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz0123456789-TESTONLY";
        let mut e = Entry::new_omp(OMP_SID, "/work/proj");
        e.ingest(&omp_line(1, None, "user", &format!("my key {secret} ok")));
        let body = serde_json::to_string(&*e.compose(None)).unwrap();
        assert!(!body.contains(secret), "{body}");
        assert!(body.contains("redacted"), "{body}");
        assert!(!format!("{e:?}").contains("my key"));
    }

    #[test]
    fn an_omp_branch_switch_raises_the_reset_flag_and_a_reset_starts_afresh() {
        let mut e = Entry::new_omp(OMP_SID, "/work/proj");
        let first = format!(
            "{}{}",
            omp_line(1, None, "user", "q"),
            omp_line(2, Some(1), "assistant", "a")
        );
        e.ingest(&first);
        // A rewind: the new entry hangs off entry 1, not off the leaf.
        let rewind = omp_line(3, Some(1), "user", "again");
        e.ingest(&rewind);
        assert!(e.take_branch_reset());
        assert!(!e.take_branch_reset(), "reading the flag clears it");
        // A reset keeps the entry an omp one; the fresh window resolves the
        // live branch (the abandoned answer is gone) without a second flag.
        e.reset_state();
        assert!(e.is_omp());
        e.ingest(&format!("{first}{rewind}"));
        assert!(!e.take_branch_reset());
        let a = e.compose(None);
        assert_eq!(
            ids(&a),
            vec![(omp_tid(1), false, true), (omp_tid(3), false, true)],
            "{:?}",
            ids(&a)
        );
    }

    #[tokio::test]
    async fn the_cache_is_a_bounded_lru_that_never_evicts_the_hot_slot() {
        let c = ConvTailCache::with_capacity(3);
        for t in ["a", "b", "c"] {
            let _ = c.slot(t);
        }
        // Touch `a`, then add `d`: `b` is the least recently used.
        let _ = c.slot("a");
        let _ = c.slot("d");
        assert_eq!(c.len(), 3);
        assert!(c.contains("a") && c.contains("c") && c.contains("d"));
        assert!(!c.contains("b"));
        // Default capacity is the documented 16.
        let d = ConvTailCache::default();
        for i in 0..40 {
            let _ = d.slot(&format!("t{i}"));
        }
        assert_eq!(d.len(), CACHE_CAPACITY);
    }

    #[tokio::test]
    async fn one_slot_is_one_mutex_so_polls_are_single_flight() {
        let c = ConvTailCache::default();
        let a = c.slot("t1");
        let b = c.slot("t1");
        assert!(Arc::ptr_eq(&a, &b));
        let guard = a.lock().await;
        assert!(b.try_lock().is_err(), "a second poll waits for the first");
        drop(guard);
        assert!(b.try_lock().is_ok());
    }

    #[test]
    fn debug_output_never_carries_transcript_text() {
        let mut e = Entry::new("s1");
        e.ingest(&user(1, "a confidential sentence"));
        let c = ConvTailCache::default();
        let dbg = format!("{e:?} {c:?} {:?}", e.compose(None).turns.len());
        assert!(!dbg.contains("confidential"), "{dbg}");
    }
}
