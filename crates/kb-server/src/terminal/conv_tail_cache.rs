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
//! **Cursor.** Every available answer names, in an opaque `cursor`, what its
//! reader now holds: the entry's `window` (a random id a fresh or reset
//! entry never shares with an older one), its `generation`, how many turns
//! had closed, whether the capture was joined and for which `after`. A poll
//! that sends it back is told `unchanged`, or gets only the turns closed
//! since and the open one (`delta`); a cursor that no longer proves what the
//! reader holds gets the whole answer. The reader's state lives in the
//! cursor alone: nothing is kept per caller.
//!
//! **Shape.** [`ConvTailCache`] is a capacity-16 LRU of per-terminal slots;
//! each slot is an async mutex, so polls of one terminal are single-flight
//! (a second poll waits for the first and then finds a fresh answer), while
//! the `std` mutex over the map is only ever held for a lookup, never across
//! an `.await` (#15).

use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasher, RandomState};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kb_core::session_scrub::{scrub_transcript, ScrubOptions};
use kb_core::sessions::omp_tail::{OmpTailTranslator, WentBack};
use kb_core::sessions::tail::swap_inline_images;
use kb_core::sessions::view::{
    view_append, view_snapshot, InputView, Item, RewoundLog, Turn, TurnStability, ViewCarry,
    ViewEvent,
};
use serde::{Deserialize, Serialize, Serializer};

use crate::routes::sessions_lean::LeanTurn;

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
#[derive(Debug, Clone)]
pub struct TailTurn {
    pub turn: Turn,
    /// The turn is still being written; it is replaced in place by its
    /// closed form (same id) on a later poll.
    pub provisional: bool,
    /// The id is derived from a record uuid, so it equals the id the same
    /// turn has in a capture. An unstable id (ordinal-derived, restarting
    /// after a bootstrap) must never be matched against a capture.
    pub stable: bool,
    /// The lines of the window the turn was made of. Never on the wire: they
    /// count from the window start.
    lines: Vec<u32>,
}

impl TailTurn {
    /// Nothing reads a tail call's raw input (its typed `view` stays), so it
    /// is not kept.
    fn new(mut turn: Turn, provisional: bool, stable: bool) -> Self {
        let lines = std::mem::take(&mut turn.raw_lines);
        for item in &mut turn.items {
            if let Item::ToolCall { input_view, .. } = item {
                *input_view = InputView::Small {
                    pretty: String::new(),
                };
            }
        }
        Self {
            turn,
            provisional,
            stable,
            lines,
        }
    }
}

impl Serialize for TailTurn {
    /// The lean `/view` turn (no `input_view`) with every result body whole:
    /// a turn no capture holds has no on-demand read.
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Wire<'a> {
            #[serde(flatten)]
            turn: LeanTurn<'a>,
            raw_lines: &'a [u32],
            provisional: bool,
            stable: bool,
        }
        Wire {
            turn: LeanTurn {
                turn: &self.turn,
                cap_raw: false,
            },
            raw_lines: &self.turn.raw_lines,
            provisional: self.provisional,
            stable: self.stable,
        }
        .serialize(s)
    }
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
    /// WAYS-LEFT: the turns the conversation went back from, by the rule of the
    /// capture's `rewound_turns`. Every answer names all of them that are in
    /// the window, one with no turn too, also those only a capture showed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rewound_turns: Vec<String>,
    /// The oldest turn that `rewound_turns` speaks for: from there on a turn it
    /// does not name is part of the conversation, whatever an older capture
    /// said. Absent when the transcript does not tell.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub judged_from: Option<String>,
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
    /// What the reader of this answer now holds; sent back as `?cursor=` to
    /// be told only what follows. Opaque to the reader.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// Asked with a cursor: every turn is as the reader holds it, none sent.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unchanged: bool,
    /// Asked with a cursor: `turns` are those closed since, then the open
    /// one, which replaces the open one the reader holds.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub delta: bool,
    /// When the newest entry of the transcript was written (unix seconds, the
    /// harness's clock).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_entry_unix: Option<i64>,
    /// The same for the newest entry of the agent: a tool it called there and
    /// that has no result yet has been running since.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_answer_unix: Option<i64>,
    /// omp's own start time of the newest answer in the transcript: what
    /// tells that a text being written has landed. Never on the wire.
    #[serde(skip)]
    pub last_answer_ms: Option<i64>,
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
            rewound_turns: Vec::new(),
            judged_from: None,
            capture_newest_turn_id: None,
            next_from: 0,
            size: 0,
            gap: false,
            cursor: None,
            unchanged: false,
            delta: false,
            last_entry_unix: None,
            last_answer_unix: None,
            last_answer_ms: None,
        }
    }
}

/// The identity of one interpreted window. `Default` mints a fresh random
/// one, so a new entry, a reset one, an evicted slot built again and another
/// process can never be taken for the window an old cursor names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WindowId(u64);

impl Default for WindowId {
    fn default() -> Self {
        Self(RandomState::new().hash_one(0u8))
    }
}

/// The parsed form of [`TailAnswer::cursor`]: what its reader holds.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Cursor {
    window: WindowId,
    generation: u64,
    /// Turns closed in the window so far, trimmed ones included.
    closed: u64,
    gap: bool,
    /// The capture's newest turn the answer was composed for.
    after: Option<String>,
}

impl Cursor {
    fn encode(&self) -> String {
        format!(
            "{:x}.{}.{}.{}.{}",
            self.window.0,
            self.generation,
            self.closed,
            u8::from(self.gap),
            self.after.as_deref().unwrap_or("-")
        )
    }

    /// `None` for anything this build did not write: the caller then gets
    /// the whole answer.
    fn parse(s: &str) -> Option<Self> {
        let mut parts = s.split('.');
        let cursor = Self {
            window: WindowId(u64::from_str_radix(parts.next()?, 16).ok()?),
            generation: parts.next()?.parse().ok()?,
            closed: parts.next()?.parse().ok()?,
            gap: match parts.next()? {
                "0" => false,
                "1" => true,
                _ => return None,
            },
            after: match parts.next()? {
                "-" => None,
                a => Some(a.to_string()),
            },
        };
        parts.next().is_none().then_some(cursor)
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
    /// WAYS-LEFT: which turns the conversation left behind.
    rewound: RewoundLog,
    closed: VecDeque<(TailTurn, usize)>,
    closed_bytes: usize,
    /// Every turn closed in this window, the trimmed ones included.
    closed_total: u64,
    window: WindowId,
    /// Bumped whenever the interpreted state changes.
    generation: u64,
    primed: bool,
    last_read: Option<Instant>,
    read_unix: i64,
    failure: Option<&'static str>,
    capture_newest: Option<String>,
    last_entry_unix: Option<i64>,
    last_answer_unix: Option<i64>,
    cached: Option<(ComposeKey, Arc<TailAnswer>)>,
    /// OMPTAIL: the session's cwd when this is an omp session, which is what
    /// marks the runner's lines as omp JSONL. Survives a reset.
    omp_cwd: Option<String>,
    /// OMPTAIL: the translator, built on first use and dropped by a reset.
    omp: Option<OmpTailTranslator>,
    /// OMPTAIL: the last ingest found entries that leave the branch this
    /// entry was following; what it holds is stale until a fresh window.
    branch_reset: bool,
    /// WAYS-LEFT: the go-back omp reported and has not written. Survives a reset.
    went_back: Option<WentBack>,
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

    /// Take what omp reported last. Another report than before asks for a
    /// fresh window: the same lines say something else now.
    pub fn set_went_back(&mut self, went_back: Option<WentBack>) {
        if self.is_omp() && self.went_back != went_back {
            self.went_back = went_back;
            self.primed = false;
        }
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
        let went_back = self.went_back.take();
        let generation = self.generation + 1;
        *self = Self {
            sid,
            omp_cwd,
            went_back,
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
        if start > 0 {
            self.rewound.starts_in_the_middle();
        }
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
                let fresh = OmpTailTranslator::new(&self.sid, cwd);
                self.omp = Some(fresh.told(self.went_back.clone()));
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
        self.note_times(&scrubbed);
        self.rewound.push(&scrubbed);
        let carry = std::mem::take(&mut self.carry);
        let (events, carry) = view_append(carry, &scrubbed);
        self.carry = carry;
        for event in events {
            if let ViewEvent::TurnClosed(turn) = event {
                let stable = self.stability.is_stable(&turn.id);
                self.push_closed(TailTurn::new(turn, false, stable));
            }
        }
        self.generation += 1;
    }

    /// Remember when the newest entry and the newest answer of `lines` were
    /// written. Reads from the end, so a delta costs a line or two.
    fn note_times(&mut self, lines: &str) {
        #[derive(Deserialize)]
        struct Head {
            #[serde(rename = "type", default)]
            kind: Option<String>,
            #[serde(default)]
            timestamp: Option<String>,
        }
        let mut newest = None;
        for line in lines.lines().rev() {
            let Ok(head) = serde_json::from_str::<Head>(line) else {
                continue;
            };
            let at = head
                .timestamp
                .and_then(|t| chrono::DateTime::parse_from_rfc3339(&t).ok())
                .map(|t| t.timestamp());
            if at.is_none() {
                continue;
            }
            newest = newest.or(at);
            if head.kind.as_deref() == Some("assistant") {
                self.last_answer_unix = at;
                break;
            }
        }
        if newest.is_some() {
            self.last_entry_unix = newest;
        }
    }

    fn push_closed(&mut self, t: TailTurn) {
        let n = serde_json::to_vec(&t).map_or(0, |v| v.len());
        self.closed_bytes += n;
        self.closed_total += 1;
        self.closed.push_back((t, n));
        while self.closed.len() > 1
            && (self.closed.len() > RETAIN_TURNS || self.closed_bytes > RETAIN_BYTES)
        {
            if let Some((_, n)) = self.closed.pop_front() {
                self.closed_bytes = self.closed_bytes.saturating_sub(n);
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

    /// The turns still being written, as they stand (at most a held-back
    /// command, the open turn and leftover markers).
    fn open_turns(&self) -> Vec<TailTurn> {
        view_snapshot(&self.carry)
            .into_iter()
            .map(|turn| {
                let stable = self.stability.is_stable(&turn.id);
                TailTurn::new(turn, true, stable)
            })
            .collect()
    }

    /// The oldest turn of the window with an id of its own, when the window
    /// says of every turn where it stands.
    fn judged_from(&self) -> Option<String> {
        if !self.rewound.known() {
            return None;
        }
        let mut closed = self.closed.iter().map(|(t, _)| t);
        let first = closed.find(|t| t.stable).map(|t| t.turn.id.clone());
        first.or_else(|| {
            let mut open = view_snapshot(&self.carry).into_iter().map(|t| t.id);
            open.find(|id| self.stability.is_stable(id))
        })
    }

    /// The turns of the window that were left behind, oldest first.
    fn rewound_turns(&self) -> Vec<String> {
        if !self.rewound.any() {
            return Vec::new();
        }
        let open = view_snapshot(&self.carry);
        let open = open.iter().map(|t| (t, &t.raw_lines));
        self.closed
            .iter()
            .map(|(t, _)| (&t.turn, &t.lines))
            .chain(open)
            .filter(|(t, _)| !t.sidechain && self.stability.is_stable(&t.id))
            .filter(|(t, lines)| self.rewound.is_left(&t.id, lines))
            .map(|(t, _)| t.id.clone())
            .collect()
    }

    /// Where the answer for a capture ending at `after` starts, counted over
    /// the retained closed turns followed by `open`; `None` when the window
    /// does not hold `after`. Strictly after the capture's newest turn,
    /// except that a turn still being written is re-sent: the capture holds
    /// only an earlier part of it.
    fn start_after(&self, after: &str, open: &[TailTurn]) -> Option<usize> {
        let is_it = |t: &TailTurn| t.stable && t.turn.id == after;
        self.closed
            .iter()
            .position(|(t, _)| is_it(t))
            .map(|i| i + 1)
            .or_else(|| open.iter().position(is_it).map(|i| self.closed.len() + i))
    }

    /// The retained closed turns followed by `open`, from `start` on.
    fn turns_from(&self, start: usize, open: Vec<TailTurn>) -> Vec<TailTurn> {
        let skip_open = start.saturating_sub(self.closed.len());
        self.closed
            .iter()
            .skip(start)
            .map(|(t, _)| t.clone())
            .chain(open.into_iter().skip(skip_open))
            .collect()
    }

    /// The answer that sends these turns, and the cursor for what its reader
    /// then holds.
    fn answer(&self, after: Option<&str>, turns: Vec<TailTurn>, gap: bool) -> TailAnswer {
        let cursor = Cursor {
            window: self.window,
            generation: self.generation,
            closed: self.closed_total,
            gap,
            after: after.map(str::to_string),
        };
        TailAnswer {
            schema: SCHEMA,
            available: true,
            reason: None,
            session_id: Some(self.sid.clone()),
            turns,
            rewound_turns: self.rewound_turns(),
            judged_from: self.judged_from(),
            capture_newest_turn_id: self.capture_newest.clone(),
            next_from: self.next_offset,
            size: self.size,
            gap,
            cursor: Some(cursor.encode()),
            unchanged: false,
            delta: false,
            last_entry_unix: self.last_entry_unix,
            last_answer_unix: self.last_answer_unix,
            last_answer_ms: self
                .omp
                .as_ref()
                .and_then(OmpTailTranslator::last_answer_ms),
        }
    }

    /// The answer for `after` to a caller that may hold an earlier one: only
    /// what follows it when `cursor` proves what the caller holds, else the
    /// whole answer.
    pub fn compose_since(&mut self, after: Option<&str>, cursor: Option<&str>) -> Arc<TailAnswer> {
        let held = cursor.and_then(Cursor::parse);
        if let Some(part) = held.and_then(|held| self.compose_part(after, &held)) {
            // The whole answer of an older generation is no use to anyone.
            if self
                .cached
                .as_ref()
                .is_some_and(|(k, _)| k.generation != self.generation)
            {
                self.cached = None;
            }
            return Arc::new(part);
        }
        self.compose(after)
    }

    /// What turns `held` into the whole answer for `after`; `None` when it
    /// cannot: another window, another `after`, turns already trimmed that
    /// the caller never saw, or a capture that is joined only now.
    fn compose_part(&self, after: Option<&str>, held: &Cursor) -> Option<TailAnswer> {
        if held.window != self.window || held.after.as_deref() != after {
            return None;
        }
        if held.generation == self.generation {
            return Some(TailAnswer {
                unchanged: true,
                ..self.answer(after, Vec::new(), held.gap)
            });
        }
        let first_retained = self.closed_total - self.closed.len() as u64;
        let mut start = held.closed.checked_sub(first_retained)? as usize;
        let open = self.open_turns();
        // Not finding `after` breaks nothing: a caller that was joined to the
        // capture stays joined when the turn it names is trimmed here.
        if let Some(at) = after.and_then(|a| self.start_after(a, &open)) {
            if held.gap {
                return None;
            }
            // `after` was open when the caller got it and has closed since:
            // the whole answer leaves it out, so this one does too.
            start = start.max(at);
        }
        Some(TailAnswer {
            delta: true,
            ..self.answer(after, self.turns_from(start, open), held.gap)
        })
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
        let open = self.open_turns();
        let (start, gap) = match after {
            None => (0, false),
            Some(a) => match self.start_after(a, &open) {
                Some(i) => (i, false),
                None => (0, true),
            },
        };
        let answer = Arc::new(self.answer(after, self.turns_from(start, open), gap));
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
    fn an_answer_says_when_the_newest_entry_and_the_newest_answer_were_written() {
        let at = |s: u32| 1_779_868_800 + i64::from(s);
        let mut e = Entry::new("s1");
        e.ingest(&format!("{}{}", user(1, "q"), asst(2, "m1", "a")));
        let a = e.compose(None);
        assert_eq!(a.last_entry_unix, Some(at(2)));
        assert_eq!(a.last_answer_unix, Some(at(2)));
        // A line without a time changes nothing; a later entry of another kind
        // moves only the first of the two.
        e.ingest("{\"type\":\"summary\"}\n");
        e.ingest(&user(7, "more"));
        let b = e.compose(None);
        assert_eq!(b.last_entry_unix, Some(at(7)));
        assert_eq!(b.last_answer_unix, Some(at(2)));
        assert_eq!(b.last_answer_ms, None, "omp's own number, omp only");
        let part = e.compose_since(None, b.cursor.as_deref());
        assert!(part.unchanged);
        assert_eq!(part.last_entry_unix, Some(at(7)), "said with no turn too");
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

    /// `line` with a `parentUuid`: record `n` hangs off record `parent`.
    fn under(parent: Option<u32>, line: String) -> String {
        let link = parent.map_or("null".to_string(), |p| format!("\"{}\"", uu(p)));
        line.replacen('{', &format!("{{\"parentUuid\":{link},"), 1)
    }

    #[test]
    fn turns_that_were_left_behind_are_named_and_stay() {
        let mut e = Entry::new("s1");
        e.ingest(
            &[
                under(None, user(1, "q1")),
                under(Some(1), asst(2, "m1", "a1")),
                under(Some(2), user(3, "one way")),
                under(Some(3), asst(4, "m2", "went it")),
            ]
            .concat(),
        );
        let a = e.compose(None);
        assert!(a.rewound_turns.is_empty());
        assert!(!serde_json::to_string(&*a).unwrap().contains("rewound"));
        // The next message hangs off answer 1: turns 3 and 4 were left.
        e.ingest(&under(Some(2), user(5, "another way")));
        let b = e.compose_since(None, a.cursor.as_deref());
        assert!(b.delta);
        assert_eq!(b.rewound_turns, vec![tid(3), tid(4)]);
        assert_eq!(b.judged_from, Some(tid(1)));
        // An answer with no turn says it too, and so does one for a capture
        // that ended inside the branch.
        let idle = e.compose_since(None, b.cursor.as_deref());
        assert!(idle.unchanged);
        assert_eq!(idle.rewound_turns, b.rewound_turns);
        let c = e.compose(Some(tid(4).as_str()));
        assert!(!c.gap);
        assert_eq!(ids(&c), vec![(tid(5), false, true)]);
        assert_eq!(c.rewound_turns, b.rewound_turns);
    }

    #[test]
    fn a_window_whose_branching_point_is_not_in_it_marks_nothing() {
        // The new message hangs off a record before the window.
        let mut e = Entry::new("s1");
        e.ingest(
            &[
                under(Some(40), user(41, "q")),
                under(Some(39), user(42, "elsewhere")),
            ]
            .concat(),
        );
        e.set_window_start(1);
        let a = e.compose(None);
        assert!(a.rewound_turns.is_empty() && a.judged_from.is_none());
        // One that starts in the middle and holds the point does.
        let mut e = Entry::new("s1");
        e.ingest(
            &[
                under(Some(40), user(41, "q")),
                under(Some(41), user(42, "one way")),
                under(Some(41), user(43, "another way")),
            ]
            .concat(),
        );
        e.set_window_start(1);
        assert_eq!(e.compose(None).rewound_turns, vec![tid(42)]);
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

    /// What a caller holds after `a`, given what it held before.
    fn accumulate(held: &mut Vec<serde_json::Value>, a: &TailAnswer) {
        let body = serde_json::to_value(a).unwrap();
        let turns = body["turns"].as_array().unwrap();
        if a.unchanged {
            assert!(turns.is_empty(), "nothing is sent twice");
            return;
        }
        if a.delta {
            held.retain(|t| t["provisional"] == false);
        } else {
            held.clear();
        }
        held.extend(turns.iter().cloned());
    }

    #[test]
    fn accumulated_answers_equal_the_whole_answer_for_the_same_bytes() {
        let steps = [
            format!("{}{}", user(1, "q1"), asst(2, "m1", "a1")),
            format!("{}{}", user(3, "q2"), asst(4, "m2", "a2 so far")),
            asst(5, "m2", "and more of it"),
            user(6, "q3"),
            format!(
                "{}{}{}",
                asst(7, "m3", "a3"),
                user(8, "q4"),
                asst(9, "m4", "a4")
            ),
        ];
        // No capture; one ending at a closed turn; one ending at a turn that
        // is open when first asked and closes later; one naming a turn the
        // window reads only later; one it never reads.
        for after in [
            None,
            Some(tid(2)),
            Some(tid(4)),
            Some(tid(6)),
            Some("t-deadbeef0000".to_string()),
        ] {
            let after = after.as_deref();
            let mut e = Entry::new("s1");
            let mut held = Vec::new();
            let mut cursor: Option<String> = None;
            for (i, step) in steps.iter().enumerate() {
                e.ingest(step);
                let part = e.compose_since(after, cursor.as_deref());
                accumulate(&mut held, &part);
                let whole = e.compose(after);
                let want = serde_json::to_value(&*whole).unwrap();
                assert_eq!(
                    serde_json::Value::Array(held.clone()),
                    want["turns"],
                    "{after:?} step {i}"
                );
                assert_eq!(part.gap, whole.gap, "{after:?} step {i}");
                cursor = part.cursor.clone();
                // Asked again with no new bytes: told so, with no turn.
                let idle = e.compose_since(after, cursor.as_deref());
                assert!(idle.unchanged && idle.turns.is_empty());
                assert_eq!(idle.gap, whole.gap);
                assert_eq!(idle.cursor, cursor);
            }
        }
    }

    #[test]
    fn a_delta_carries_the_turns_closed_since_and_the_open_one() {
        let mut e = Entry::new("s1");
        e.ingest(&format!(
            "{}{}{}",
            user(1, "question 1"),
            asst(2, "m1", "answer 1"),
            user(3, "question 2")
        ));
        let a = e.compose(None);
        e.ingest(&format!(
            "{}{}{}",
            asst(4, "m2", "a2"),
            user(5, "q3"),
            asst(6, "m3", "a3 so far")
        ));
        let b = e.compose_since(None, a.cursor.as_deref());
        assert!(b.delta && !b.unchanged);
        assert_eq!(
            ids(&b),
            vec![
                (tid(4), false, true),
                (tid(5), false, true),
                (tid(6), true, true)
            ]
        );
    }

    #[test]
    fn a_caller_keeps_every_turn_when_the_window_trims_the_one_the_capture_ended_at() {
        let mut e = Entry::new("s1");
        e.ingest(&format!("{}{}", user(1, "q"), asst(2, "m0", "a")));
        // The capture ended at turn 1; turn 2 is the open one.
        let after = tid(1);
        let after = Some(after.as_str());
        let first = e.compose(after);
        let mut held = Vec::new();
        accumulate(&mut held, &first);
        let mut cursor = first.cursor.clone();
        let pairs = RETAIN_TURNS as u32;
        for step in 0..8 {
            let mut doc = String::new();
            for n in (step * pairs / 8 + 1)..=((step + 1) * pairs / 8) {
                doc.push_str(&user(n * 2 + 1, "q"));
                doc.push_str(&asst(n * 2 + 2, &format!("m{n}"), "a"));
            }
            e.ingest(&doc);
            let part = e.compose_since(after, cursor.as_deref());
            assert!(part.delta && !part.gap, "step {step}");
            accumulate(&mut held, &part);
            cursor = part.cursor.clone();
        }
        let got: Vec<&str> = held.iter().map(|t| t["id"].as_str().unwrap()).collect();
        let want: Vec<String> = (2..=pairs * 2 + 2).map(tid).collect();
        assert_eq!(got, want, "every turn once, in order");
        assert!(e.compose(after).gap, "the window itself lost the join");
        // A caller that missed trimmed turns cannot be caught up by a delta.
        let late = e.compose_since(after, first.cursor.as_deref());
        assert!(!late.delta && !late.unchanged && late.gap);
    }

    #[test]
    fn a_cursor_of_another_window_or_capture_gets_the_whole_answer() {
        let doc = format!("{}{}", user(1, "q"), asst(2, "m", "a"));
        let mut e = Entry::new("s1");
        e.ingest(&doc);
        let old = e.compose(None).cursor.clone();
        let whole = |a: &TailAnswer| !a.unchanged && !a.delta && !a.turns.is_empty();
        // A rewritten transcript: the same bytes, but nothing says so.
        e.reset_state();
        e.ingest(&doc);
        assert!(whole(&e.compose_since(None, old.as_deref())));
        // Another process, or a slot built again after an eviction.
        let mut fresh = Entry::new("s1");
        fresh.ingest(&doc);
        assert!(whole(&fresh.compose_since(None, old.as_deref())));
        // The daemon learned the capture's newest turn in between.
        let now = e.compose(None).cursor.clone();
        let joined = e.compose_since(Some(tid(1).as_str()), now.as_deref());
        assert!(whole(&joined));
        assert_eq!(ids(&joined), vec![(tid(2), true, true)]);
        // Not one of ours.
        for bad in ["", "1.2.3", "1.2.3.4.-", "zz.1.1.0.-", "1.1.1.0.-.9"] {
            assert!(whole(&e.compose_since(None, Some(bad))), "{bad:?}");
        }
    }

    #[test]
    fn a_tail_turn_leaves_out_the_raw_input_and_keeps_the_body_whole() {
        let body = "ab cd.".repeat(crate::routes::sessions_lean::LEAN_RAW_CAP);
        let mut e = Entry::new("s1");
        e.ingest(&format!(
            "{{\"type\":\"assistant\",\"uuid\":\"{}\",\"timestamp\":\"2026-05-27T08:00:01Z\",\"message\":{{\"id\":\"m1\",\"role\":\"assistant\",\"content\":[{{\"type\":\"tool_use\",\"id\":\"tu1\",\"name\":\"Bash\",\"input\":{{\"command\":\"echo hi\"}}}}]}}}}\n\
             {{\"type\":\"user\",\"uuid\":\"{}\",\"timestamp\":\"2026-05-27T08:00:02Z\",\"message\":{{\"role\":\"user\",\"content\":[{{\"type\":\"tool_result\",\"tool_use_id\":\"tu1\",\"content\":\"{body}\"}}]}}}}\n",
            uu(1),
            uu(2)
        ));
        let v = serde_json::to_value(&*e.compose(None)).unwrap();
        let turn = &v["turns"][0];
        let call = &turn["items"][0];
        assert_eq!(call["item"], "ToolCall", "{turn}");
        assert!(call.get("input_view").is_none());
        assert!(call["result"]["raw"].as_str().unwrap().contains(&body));
        assert!(call["result"].get("raw_truncated").is_none());
        assert_eq!(turn["raw_lines"], serde_json::json!([]));
        assert_eq!(turn["provisional"], true);
        assert_eq!(turn["stable"], true);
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
        // live branch without a second flag. The abandoned answer stays, and is
        // named as left behind.
        e.reset_state();
        assert!(e.is_omp());
        e.ingest(&format!("{first}{rewind}"));
        assert!(!e.take_branch_reset());
        let a = e.compose(None);
        assert_eq!(
            ids(&a),
            vec![
                (omp_tid(1), false, true),
                (omp_tid(2), false, true),
                (omp_tid(3), false, true)
            ],
            "{:?}",
            ids(&a)
        );
        assert_eq!(a.rewound_turns, vec![omp_tid(2)]);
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
