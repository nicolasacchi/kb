//! LSC-2 (`docs/research/kb-live-sessions-cockpit-2026-08.html` §6 "Shaping
//! the server" → "Storage: nothing") — the daemon-wide, in-memory live-beat
//! registry behind `POST /api/sessions/beat` / `GET
//! /api/sessions/live-status`.
//!
//! **Storage is NOTHING** (LF-7, restated in §6): no sqlite table, no
//! migration, no lance write. This is a process-local `HashMap` that a
//! daemon restart empties outright — the mitigation is the read route's
//! Tier-0 degraded layer (`routes::sessions::live_status`), rebuilt from
//! landed captures, not this module. If a daemon restart must survive, the
//! design has already ruled that out; don't reach for a file here. What brings
//! a row back is a living process that says it again: the runner's attestation
//! ([`LiveRegistry::bind_attested`]) or an extension that resends its last
//! beat ([`LiveRegistry::record_resent`]), or the program's own record of how it
//! stands, asked for anew ([`LiveRegistry::record_stand`]).
//!
//! Bounded two ways so a fleet that runs for months never leaks:
//! [`REGISTRY_CAP`] entries total (LRU-by-touch eviction on overflow) and
//! [`REGISTRY_TTL_SECS`] since a session's last beat (swept on every
//! insert — no background timer, this cache is far too small to need one).
//!
//! State is derived, never stored: each row keeps only the RAW facts a beat
//! carried (holder, last-activity instant, harness, …); [`LiveRegistry::
//! snapshot`] calls [`kb_core::sessions::live::derive_state`] fresh against
//! the caller's `now_unix` every time, exactly as the design's "everything
//! the operator sees is computed, and can therefore be recomputed,
//! explained, and corrected" principle (§5) demands.

use crate::live_asks::{AskWhich, Asks, AsksMark, Recorded};
use kb_core::sessions::live::{
    derive_state, BackgroundCounts, BlockedRequest, Confidence, Holder, LivePolicy, LiveState,
    LiveStatusInfo, RunPlace, ToldLine,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;

/// Per-session cap on remembered touches (OL PRES1). The ring is in memory
/// only (LF-7) and dies with its row.
pub const TOUCH_RING_CAP: usize = 48;

/// A touch older than this (receipt clock) is pruned on the next beat for
/// its session and filtered out of every read.
pub const TOUCH_TTL_SECS: i64 = 3600;

/// One remembered write-tool touch: a path RELATIVE to the session's repo
/// root (the daemon never stores the absolute path or the root), the project
/// label the beat carried, the receipt-clock instant and the tool name.
/// `worktree` is the BASENAME of a linked worktree's directory (OL PRES2),
/// `None` for the main checkout; it is part of a touch's identity, so the
/// same `rel` in two worktrees of one project are two touches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Touch {
    pub project: String,
    pub worktree: Option<String>,
    pub rel: String,
    pub at_unix: i64,
    pub tool: String,
}

/// What [`LiveRegistry::touches_snapshot`] hands the live-touches route: the
/// derived state plus a clone of the (already TTL-filtered) ring. Narrow on
/// purpose: no cwd, title, last_line or model can reach the route.
#[derive(Debug, Clone)]
pub struct TouchSnapshot {
    pub session_id: String,
    pub harness: String,
    pub state: LiveState,
    pub touches: Vec<Touch>,
}

/// OL IDEA4 — the newest tool a session STARTED (a `tool_label`, never
/// arguments) and the beat `at` that said so. In memory only (LF-7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastTool {
    pub name: String,
    pub at_unix: i64,
}

/// What one beat does to a row's [`LastTool`]. Input only: the stored row
/// always carries `Keep`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ToolUpdate {
    /// Leave the remembered tool as it was (heartbeats, blocked, ...).
    #[default]
    Keep,
    /// A turn boundary at this beat `at`: forget the tool.
    Clear { at_unix: i64 },
    /// A tool-start beat.
    Started(LastTool),
}

/// Apply a [`ToolUpdate`] to the previous tool. Monotonic: a late-arriving
/// older beat never wins (a start or clear with `at` older than the
/// remembered tool's keeps it; on a tie the newer arrival wins).
pub fn next_last_tool(prev: Option<&LastTool>, update: &ToolUpdate) -> Option<LastTool> {
    match update {
        ToolUpdate::Keep => prev.cloned(),
        ToolUpdate::Started(t) => match prev {
            Some(p) if t.at_unix < p.at_unix => Some(p.clone()),
            _ => Some(t.clone()),
        },
        ToolUpdate::Clear { at_unix } => match prev {
            Some(p) if *at_unix < p.at_unix => Some(p.clone()),
            _ => None,
        },
    }
}

/// Cap on distinct `session_id`s held at once. The operator runs ~55
/// sessions today (design §4's measured evidence); 4096 is generous
/// headroom that still bounds a runaway fleet (or a misbehaving/duplicating
/// adapter) to a fixed, small amount of memory. Mirrors
/// `kb_core::sessions::live::LIVE_SCAN_CAP`'s order of magnitude.
pub const REGISTRY_CAP: usize = 4096;

/// A row untouched by any beat for this long is swept on the next insert.
/// 7 days: generous enough that a genuinely long-running session (or an
/// operator who steps away for a weekend) is never evicted out from under
/// itself, but small enough that a daemon left running for months doesn't
/// quietly accumulate years of dead session ids.
pub const REGISTRY_TTL_SECS: i64 = 7 * 24 * 3600;

/// BGDONE — how long a turn that left background agents running is not told as
/// finished. A harness that never wakes would otherwise tell nobody. The pages
/// hold the same hour (`AGENTS_WAIT_SECS` in `web/src/lib/liveSessionLanes.ts`).
pub(crate) const AGENTS_WAIT_SECS: i64 = 3600;

/// One registry row — the raw facts the LAST beat for a `session_id`
/// carried. Never a derived state (see module docs); [`LiveRegistry::
/// snapshot`] is the only place `derive_state` runs against these fields.
#[derive(Debug, Clone)]
pub struct LiveRow {
    pub session_id: String,
    pub harness: String,
    pub holder: Holder,
    /// Unix seconds of the beat's own `at` timestamp — the instant
    /// `derive_state` measures silence from. NOT the same clock as
    /// `touched_unix` (which is wall-clock receipt time, the TTL/LRU
    /// clock) — a beat's `at` is adapter-supplied and could in principle
    /// lag receipt slightly; keeping them distinct mirrors
    /// `classify_claude_transcript`'s mtime-vs-now split (LSC-1 rule 4).
    pub last_activity_unix: i64,
    pub lease_secs: i64,
    pub host: Option<String>,
    pub pid: Option<i64>,
    pub cwd: Option<String>,
    pub model: Option<String>,
    pub title: Option<String>,
    pub last_line: Option<String>,
    /// `event == "blocked"` — kept as a flag rather than a new
    /// [`kb_core::sessions::live::LiveState`] variant (the daemon's own
    /// brief: "do NOT invent a new LiveState variant"). The holder for a
    /// `blocked` beat is still `Agent` (the design's mapping table); this
    /// is display-only context a presenter may render as a distinct reason
    /// within the working/stalled lane.
    pub blocked: bool,
    pub detail_reason: Option<String>,
    /// The tool a `blocked` beat named (`detail.tool`), validated at intake;
    /// only ever set on a blocked row.
    pub blocked_tool: Option<String>,
    /// Unix seconds of the `blocked` beat that raised the shown question (that
    /// beat's own `at`): never another one for the same question. Only ever set
    /// on a blocked row.
    pub blocked_since_unix: Option<i64>,
    /// Wall-clock receipt time (unix seconds) — the TTL/LRU-by-touch clock.
    /// Distinct from `last_activity_unix`; see that field's doc comment.
    pub touched_unix: i64,
    /// On input to [`LiveRegistry::record_beat`]: the touches THIS beat
    /// carried. On the stored row (and the returned [`RecordOutcome::row`]):
    /// the merged ring, oldest first, at most [`TOUCH_RING_CAP`].
    pub touches: VecDeque<Touch>,
    /// OL IDEA4 — on input: what this beat does to the remembered tool.
    /// Always `Keep` on the stored row and the returned row.
    pub tool_update: ToolUpdate,
    /// OL IDEA4 — stored/computed: the newest started tool, merged by
    /// [`next_last_tool`] under the registry lock. Ignores any value the
    /// caller put here; display evidence only, never a `derive_state` input.
    pub last_tool: Option<LastTool>,
    /// AH7 — what the turn_end beat that made this row human-held reported;
    /// display only, never a `derive_state` input.
    pub background: Option<BackgroundCounts>,
    /// BPH — the turn_end beat vouched that its in-flight count is
    /// trustworthy, so "no count" means "none in flight" (omp omits both a zero
    /// and an unknown count). Same lifecycle as `background`: replaced by every
    /// beat, human-held rows only. Display and eligibility evidence, never a
    /// `derive_state` input.
    pub background_known: bool,
    /// T13 — a VERIFIED terminal claim (beat.term matched the runner's pane_pid). Display/join
    /// only, never a `derive_state` input (pinned by `term_never_changes_the_derived_state`).
    pub term: Option<String>,
    /// T13 — when this row became the binding for `term` (see `terminal::binding::bound_at`).
    pub term_bound_unix: Option<i64>,
    /// Since when (receipt clock) this session says it runs in one of kb's
    /// terminals without being bound to it; `None` when its newest lifecycle
    /// beat named no terminal. A bound row keeps it at its newest beat, so a
    /// binding lost for one beat starts the wait of [`Self::place`] anew.
    /// Computed under the registry lock, any input is ignored; the claimed id
    /// itself is never kept here. Display only, never a `derive_state` input.
    pub claimed_since_unix: Option<i64>,
    /// STATREG — the last typed status a `status` beat merged into this row.
    /// Display only, never a `derive_state` input. On input to a `record_beat*`
    /// call it is ignored: the stored value is carried forward under the lock
    /// (cleared by an `end` beat), and only [`LiveRegistry::record_status`]
    /// writes it.
    pub status: Option<LiveStatusInfo>,
    /// GLANCE1 — the pending request a `blocked` beat carried (already
    /// scrubbed at intake). Memory-only, display only, never a `derive_state`
    /// input. On a stored row it is the request of the question that is shown
    /// ([`Asks::shown`]), like the four fields above.
    pub request: Option<BlockedRequest>,
    /// GLANCE1 — the first-prompt hint (<= 70 chars, scrubbed at intake):
    /// first non-empty wins, carried forward by later beats, cleared by an
    /// `end` beat. Only ever a name-ladder rung; never a `derive_state` input.
    pub first_prompt: Option<String>,
    /// The last line this session told the operator (`kb tell`). Display only,
    /// never a `derive_state` input. No beat carries one: the value on input is
    /// ignored, the stored one is carried forward under the lock and cleared by
    /// the end, and only [`LiveRegistry::tell`] writes it.
    pub told: Option<ToldLine>,
    /// Every question that is open now. On input: what this beat says of them
    /// (`Asks::of_beat`; without it, `effect` says it). Never a `derive_state`
    /// input.
    pub asks: Asks,
}

/// The harnesses whose beats name the kb terminal they run in. From another one
/// a beat without a terminal says nothing: nobody has checked that its hooks
/// see the pane's environment.
const HARNESSES_THAT_CLAIM: [&str; 4] = ["claude", "codex", "omp", "opencode"];

impl LiveRow {
    /// Where the session runs, or `None` when kb does not know. `bound`: it is
    /// the session its terminal belongs to. `state` is its derived state now; a
    /// session that has ended runs nowhere.
    ///
    /// A program that has just started names its terminal before kb can check
    /// it, so for [`CLAIM_MEMORY_SECS`] an unbound claim is "not known yet".
    pub fn place(&self, bound: bool, state: LiveState, now_unix: i64) -> Option<RunPlace> {
        if matches!(state, LiveState::Finished | LiveState::PresumedEnded) {
            return None;
        }
        if bound {
            return Some(RunPlace::Terminal);
        }
        match self.claimed_since_unix {
            Some(since) if now_unix - since < CLAIM_MEMORY_SECS => None,
            Some(_) => Some(RunPlace::Inside),
            // Another session took its terminal, and it never said where it is.
            None if self.term.is_some() => None,
            None => HARNESSES_THAT_CLAIM
                .contains(&self.harness.as_str())
                .then_some(RunPlace::Outside),
        }
    }

    /// A claim that nobody confirmed for so long that the session is presumed
    /// ended is not shown by any reader.
    fn without_dead_claim(mut self, state: LiveState) -> Self {
        if matches!(state, LiveState::PresumedEnded | LiveState::Finished) {
            self.blocked = false;
            self.detail_reason = None;
            self.blocked_tool = None;
            self.blocked_since_unix = None;
            self.request = None;
        }
        self
    }

    /// BGDONE — the turn ended and the harness reported background AGENTS still
    /// at work. Shells never count, and an unknown count is none.
    pub(crate) fn reports_agents(&self) -> bool {
        self.holder == Holder::Human && self.background.is_some_and(|b| b.agent > 0)
    }

    /// [`Self::reports_agents`], less than [`AGENTS_WAIT_SECS`] ago: the end of
    /// this turn is not news yet. Display and notices only, never a state.
    pub(crate) fn awaits_agents(&self, now_unix: i64) -> bool {
        self.reports_agents() && now_unix - self.last_activity_unix < AGENTS_WAIT_SECS
    }
}

/// Whether `beat` is the end of a program that the session has left: it was
/// started again since, by a program with another pid.
fn late_end(old: &LiveRow, beat: &LiveRow) -> bool {
    beat.holder == Holder::Ended
        && old.holder != Holder::Ended
        && old.harness == beat.harness
        && matches!((old.pid, beat.pid), (Some(a), Some(b)) if a != b)
}

/// What [`LiveRegistry::record_status`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusOutcome {
    /// An existing row of the same harness took the status.
    pub applied: bool,
    /// The merged status differs from the previous one.
    pub changed: bool,
}

/// The outcome of one [`LiveRegistry::record_beat`] call: the row as
/// stored, its freshly-derived state/confidence (against the SAME
/// `now_unix` the caller passed in), and the state the session was in
/// immediately BEFORE this beat (`None` for a session's first-ever beat).
/// The route handler diffs `previous_state` against `state` to decide
/// whether to fire the `session.state` SSE event — never per-beat, only on
/// a genuine transition or a changed pending-request fingerprint (design §6 "Events").
pub struct RecordOutcome {
    pub row: LiveRow,
    pub state: LiveState,
    pub confidence: Confidence,
    pub previous_state: Option<LiveState>,
    /// The `blocked` flag the session carried immediately BEFORE this beat
    /// (`None` for a session's first-ever beat).
    pub previous_blocked: Option<bool>,
    /// GLANCE1 — the change fingerprint of the request the row carried
    /// immediately BEFORE this beat (`None` when there was no previous row
    /// or it carried no request). Compare with `row.request`'s fingerprint.
    pub previous_request_fp: Option<u64>,
    /// BGDONE — [`LiveRow::reports_agents`] of the row immediately BEFORE this
    /// beat: the last agent can report back without a change of state.
    pub previous_reports_agents: bool,
    /// Which question was shown, how many more were open, whether kb was sure
    /// and whether the person had stopped the turn, BEFORE this.
    pub previous_asks: Option<AsksMark>,
    /// The beat was the end of a program the session has left: nothing changed,
    /// and `row` is the one that goes on.
    pub late_end: bool,
}

/// The row as it was, for the comparison of a [`RecordOutcome`].
struct Before {
    state: Option<LiveState>,
    blocked: Option<bool>,
    request_fp: Option<u64>,
    reports_agents: bool,
    asks: Option<AsksMark>,
}

impl Before {
    fn of(old: Option<&LiveRow>, now_unix: i64) -> Self {
        Before {
            state: old.map(|r| derived(r, now_unix).0),
            blocked: old.map(|r| r.blocked),
            request_fp: old
                .and_then(|r| r.request.as_ref())
                .map(BlockedRequest::fingerprint),
            reports_agents: old.is_some_and(LiveRow::reports_agents),
            asks: old.map(|r| r.asks.mark()),
        }
    }

    fn outcome(self, row: &LiveRow, now_unix: i64) -> RecordOutcome {
        let (state, confidence) = derived(row, now_unix);
        RecordOutcome {
            row: row.clone(),
            state,
            confidence,
            previous_state: self.state,
            previous_blocked: self.blocked,
            previous_request_fp: self.request_fp,
            previous_reports_agents: self.reports_agents,
            previous_asks: self.asks,
            late_end: false,
        }
    }
}

fn derived(r: &LiveRow, now_unix: i64) -> (LiveState, Confidence) {
    derive_state(
        r.holder,
        r.last_activity_unix,
        now_unix,
        kb_core::sessions::live::StateSource::Hook,
        &LivePolicy::default(),
    )
}

/// How sure the state of `sid` is: `observed` only when a beat told of it.
fn said_by(
    guessed: &HashSet<String>,
    recorded: &HashSet<String>,
    sid: &str,
    beats: Confidence,
) -> Confidence {
    if guessed.contains(sid) {
        Confidence::Presumed
    } else if recorded.contains(sid) {
        Confidence::Inferred
    } else {
        beats
    }
}

/// What a beat does to the open questions when it does not say it itself
/// (`Asks::of_beat`): `blocked` raises or confirms one, a `tool` heartbeat
/// keeps them, every other event closes them all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockEffect {
    Set,
    Keep,
    Clear,
}

/// The terminal gate state for one terminal id (T13 §6).
///
/// `bound: None` means "state unknown", never "not blocked".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermGate {
    pub bound: Option<String>,
    pub state: Option<LiveState>,
    pub blocked: bool,
}

/// Whether `r` still holds its terminal at `now_unix`: not ended and not
/// derived `Finished`/`PresumedEnded`.
fn holds_term(r: &LiveRow, now_unix: i64, policy: &LivePolicy) -> bool {
    if r.holder == Holder::Ended {
        return false;
    }
    let (state, _) = derive_state(
        r.holder,
        r.last_activity_unix,
        now_unix,
        kb_core::sessions::live::StateSource::Hook,
        policy,
    );
    !matches!(state, LiveState::Finished | LiveState::PresumedEnded)
}

/// Whether `r` claims a running turn in a bound terminal but has been silent
/// for `RECHECK_SECS`: a harness that died looks exactly like this, because it
/// sends no beat. `state` is the row's derived state at `now_unix`.
pub fn quiet_turn_in_terminal(r: &LiveRow, state: LiveState, now_unix: i64) -> bool {
    matches!(state, LiveState::Working | LiveState::Stalled)
        && r.term_bound_unix.is_some()
        && now_unix - r.last_activity_unix >= crate::terminal::dir_refresh::RECHECK_SECS
}

/// The daemon-wide live registry. `std::sync::Mutex` — every method here is
/// synchronous (no `.await` inside the critical section), so the guard
/// never crosses an await point (invariant #15).
#[derive(Default)]
pub struct LiveRegistry {
    inner: Mutex<HashMap<String, LiveRow>>,
    /// DISPBIND: terminal claims a beat made for a terminal the directory did
    /// not know yet, re-evaluated after the next successful runner list.
    /// Memory only (LF-7), bounded, expiring. Lock order: `claims` before
    /// `inner`.
    claims: Mutex<HashMap<String, PendingClaim>>,
    /// Sessions whose row [`Self::bind_attested`] made: nobody said how they
    /// stand. The first beat takes them out. Lock order: `inner` before this.
    guessed: Mutex<HashSet<String>>,
    /// Sessions of which only the program's own record said how they stand
    /// ([`Self::record_stand`]). The first beat takes them out. Locked after
    /// `guessed`.
    recorded: Mutex<HashSet<String>>,
}

/// DISPREBIND — why [`LiveRegistry::bind_attested`] bound nothing. Typed so a
/// caller logs ids and the reason word only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RebindRefusal {
    /// A bad terminal id, pid or session id.
    Invalid,
    /// The row has ended.
    Ended,
    /// The row's harness differs from the attested one.
    Harness,
    /// The row has another pid than the pane's.
    Pid,
    /// The terminal (or this row) is already bound elsewhere.
    Held,
}

impl RebindRefusal {
    pub fn as_str(self) -> &'static str {
        match self {
            RebindRefusal::Invalid => "invalid",
            RebindRefusal::Ended => "ended",
            RebindRefusal::Harness => "harness",
            RebindRefusal::Pid => "pid",
            RebindRefusal::Held => "held",
        }
    }
}

/// Most remembered claims at once.
pub const CLAIM_MEMORY_CAP: usize = 64;
/// Seconds a remembered claim stays re-evaluable.
pub const CLAIM_MEMORY_SECS: i64 = 20;

#[derive(Debug, Clone)]
struct PendingClaim {
    term: String,
    pid: i64,
    is_start: bool,
    at: i64,
    /// The beat time a start claim binds at (the FIRST start beat for this
    /// session and term, not the re-evaluation time).
    bind_at: i64,
}

/// Make of `r` what an `end` beat would have made of it.
fn end_row(r: &mut LiveRow, now_unix: i64) -> RecordOutcome {
    let before = Before::of(Some(&*r), now_unix);
    r.holder = Holder::Ended;
    r.last_activity_unix = now_unix;
    r.touched_unix = now_unix;
    Asks::end(r, now_unix);
    // As after an `end` beat, the newest thing heard of its terminal.
    r.claimed_since_unix = r.claimed_since_unix.map(|_| now_unix);
    r.last_tool = None;
    r.background = None;
    r.status = None;
    r.first_prompt = None;
    r.told = None;
    before.outcome(r, now_unix)
}

impl LiveRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert/replace the row for `row.session_id`, sweeping expired rows
    /// first and evicting the least-recently-touched row if inserting a
    /// brand-new key would exceed [`REGISTRY_CAP`]. Returns the derived
    /// state before/after so the caller can detect a transition.
    pub fn record_beat(&self, row: LiveRow, now_unix: i64) -> RecordOutcome {
        let effect = if row.blocked {
            BlockEffect::Set
        } else {
            BlockEffect::Clear
        };
        self.record_beat_effect(row, now_unix, effect)
    }

    /// [`Self::record_beat`] with an explicit effect on the sticky blocked
    /// flag, applied under the same lock as the touch-ring carry-forward.
    pub fn record_beat_effect(
        &self,
        row: LiveRow,
        now_unix: i64,
        effect: BlockEffect,
    ) -> RecordOutcome {
        self.record_beat_term(row, now_unix, effect, false)
    }

    /// T13 — [`Self::record_beat_effect`] plus the verified terminal claim
    /// on `row.term`. `is_start` is the `start`-event rebind signal: only
    /// a `start` beat may take a terminal from a row that still holds it.
    pub fn record_beat_term(
        &self,
        row: LiveRow,
        now_unix: i64,
        effect: BlockEffect,
        is_start: bool,
    ) -> RecordOutcome {
        self.record_beat_inner(row, now_unix, effect, is_start, None)
    }

    /// DISPBIND2 — [`Self::record_beat_term`] for a beat that may have
    /// CLAIMED a terminal (`claimed`, the raw `term` of the beat, verified or
    /// not). When the claim could not be verified at this instant (the row
    /// arrives with `term == None`) but the stored row of the same session is
    /// bound, was beaten from the same pid, and the beat claimed no terminal
    /// or the same one, the binding is carried forward under the same lock:
    /// a later beat must not undo a bind the daemon already made just
    /// because the directory was stale at that instant. A different pid, a
    /// different claimed terminal or an `end` beat behaves as in
    /// `record_beat_term`. Nothing is persisted.
    pub fn record_beat_claimed(
        &self,
        row: LiveRow,
        now_unix: i64,
        effect: BlockEffect,
        is_start: bool,
        claimed: Option<&str>,
    ) -> RecordOutcome {
        self.record_beat_inner(row, now_unix, effect, is_start, Some(claimed))
    }

    /// What a session said last, said again to a daemon that has restarted
    /// since: `row.last_activity_unix` is when it was TRUE, so the session is
    /// neither fresh nor waiting anew. `claimed` is as in
    /// [`Self::record_beat_claimed`]; a resent beat never takes a terminal.
    ///
    /// `None`, and nothing changes, when the registry knows better: a beat of
    /// this run that is as new or newer, a row that ended, another harness, or
    /// a silence so long that the session would be presumed ended anyway. A row
    /// the runner's attestation made is a guess (`waiting`, since the sweep),
    /// so an older beat replaces it and keeps its terminal.
    pub fn record_resent(
        &self,
        row: LiveRow,
        now_unix: i64,
        effect: BlockEffect,
        claimed: Option<&str>,
    ) -> Option<RecordOutcome> {
        let policy = LivePolicy::default();
        let (state, _) = derive_state(
            row.holder,
            row.last_activity_unix,
            now_unix,
            kb_core::sessions::live::StateSource::Hook,
            &policy,
        );
        if matches!(state, LiveState::Finished | LiveState::PresumedEnded) {
            return None;
        }
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut guessed = self.guessed.lock().unwrap_or_else(|e| e.into_inner());
        let is_guess = guessed.contains(&row.session_id);
        if let Some(old) = g.get(&row.session_id) {
            if old.holder == Holder::Ended
                || old.harness != row.harness
                || (!is_guess && old.last_activity_unix >= row.last_activity_unix)
            {
                return None;
            }
        }
        guessed.remove(&row.session_id);
        self.recorded().remove(&row.session_id);
        let mut out = Self::apply_beat(&mut g, row, now_unix, effect, false, Some(claimed));
        if is_guess {
            // The pages heard a guess, with the time of the guess.
            out.previous_state = None;
            out.previous_blocked = None;
            out.previous_asks = None;
        }
        Some(out)
    }

    fn recorded(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.recorded.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// How a session stands by its program's own record, for one that no beat
    /// has told of since this daemon began: `row.last_activity_unix` is since
    /// when, `asks` what it waits for. The raw facts of a beat and no more, so
    /// [`derive_state`] decides here too. A terminal the runner attested stays.
    ///
    /// `None`, and nothing changes, when a beat was heard, the row ended or is
    /// another harness's, the same was said before, or it is so old that the
    /// session would be presumed ended.
    pub fn record_stand(
        &self,
        row: LiveRow,
        asks: Option<(BlockedRequest, Recorded)>,
        now_ms: i64,
    ) -> Option<RecordOutcome> {
        let now_unix = now_ms / 1000;
        if matches!(
            derived(&row, now_unix).0,
            LiveState::Finished | LiveState::PresumedEnded
        ) {
            return None;
        }
        let sid = row.session_id.clone();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut guessed = self.guessed.lock().unwrap_or_else(|e| e.into_inner());
        let mut recorded = self.recorded();
        if let Some(old) = g.get(&sid) {
            // One that works says so with a new time at each look: news only
            // when the old time makes it stand otherwise.
            let works = row.holder == Holder::Agent
                && asks.is_none()
                && derived(old, now_unix).0 == derived(&row, now_unix).0;
            let same = old.holder == row.holder
                && (works || old.last_activity_unix == row.last_activity_unix)
                && old.asks.open().is_empty() == asks.is_none();
            let silent = guessed.contains(&sid) || recorded.contains(&sid);
            if !silent || old.holder == Holder::Ended || old.harness != row.harness {
                return None;
            }
            if same && !guessed.contains(&sid) {
                return None;
            }
        }
        let mut out =
            Self::apply_beat(&mut g, row, now_unix, BlockEffect::Clear, false, Some(None));
        if let (Some(row), Some((request, r))) = (g.get_mut(&sid), asks) {
            Asks::recall(row, request, r, now_ms);
            out.row = row.clone();
        }
        recorded.retain(|s| g.contains_key(s));
        guessed.remove(&sid);
        recorded.insert(sid);
        out.confidence = Confidence::Inferred;
        // The pages heard a guess, or nothing.
        out.previous_state = None;
        out.previous_blocked = None;
        out.previous_asks = None;
        Some(out)
    }

    /// The same for a session that beats told of, but not of this question: it
    /// was asked before this daemon began. Its holder and its time stay.
    pub fn recall_question(
        &self,
        sid: &str,
        request: BlockedRequest,
        recorded: Recorded,
        now_ms: i64,
    ) -> Option<RecordOutcome> {
        let mut done = false;
        let out = self.with_asks(sid, now_ms / 1000, |row| {
            done = Asks::recall(row, request, recorded, now_ms);
        });
        out.filter(|_| done)
    }

    /// The program of `sid` still said at `seen_ms` that it waits. The outcome
    /// only when kb was not sure of it any more.
    pub fn confirm_question(
        &self,
        sid: &str,
        seen_ms: i64,
        now_unix: i64,
    ) -> Option<RecordOutcome> {
        let out = self.with_asks(sid, now_unix, |row| Asks::confirm(row, seen_ms))?;
        (out.previous_asks != Some(out.row.asks.mark())).then_some(out)
    }

    /// Whether a beat of this daemon's run told of `sid`: a row that only the
    /// runner or the program's record made has none.
    pub fn was_heard(&self, sid: &str) -> bool {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let guessed = self.guessed.lock().unwrap_or_else(|e| e.into_inner());
        g.contains_key(sid) && !guessed.contains(sid) && !self.recorded().contains(sid)
    }

    /// Whether anything but the attestation of the runner tells of `sid`.
    pub fn is_known(&self, sid: &str) -> bool {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let guessed = self.guessed.lock().unwrap_or_else(|e| e.into_inner());
        g.contains_key(sid) && !guessed.contains(sid)
    }

    /// The sessions the runner attested and nobody has told of.
    pub fn guessed_ids(&self) -> HashSet<String> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let guessed = self.guessed.lock().unwrap_or_else(|e| e.into_inner());
        let known = |sid: &&String| g.get(*sid).is_some_and(|r| r.holder != Holder::Ended);
        guessed.iter().filter(known).cloned().collect()
    }

    fn record_beat_inner(
        &self,
        row: LiveRow,
        now_unix: i64,
        effect: BlockEffect,
        is_start: bool,
        carry: Option<Option<&str>>,
    ) -> RecordOutcome {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.guessed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&row.session_id);
        self.recorded().remove(&row.session_id);
        Self::apply_beat(&mut g, row, now_unix, effect, is_start, carry)
    }

    /// One beat, under the caller's lock on the rows.
    fn apply_beat(
        g: &mut HashMap<String, LiveRow>,
        mut row: LiveRow,
        now_unix: i64,
        effect: BlockEffect,
        is_start: bool,
        carry: Option<Option<&str>>,
    ) -> RecordOutcome {
        let policy = LivePolicy::default();

        // TTL sweep — cheap at this cap (<=4096 entries), and only runs on
        // the write path, never on a read.
        g.retain(|_, r| now_unix - r.touched_unix < REGISTRY_TTL_SECS);

        // Another program goes on with this session: the one that ends is not
        // the one the row is about.
        if let Some(old) = g.get(&row.session_id).filter(|old| late_end(old, &row)) {
            let mut out = Before::of(Some(old), now_unix).outcome(old, now_unix);
            out.late_end = true;
            return out;
        }

        let before = Before::of(g.get(&row.session_id), now_unix);

        // GLANCE1 — name inputs carried forward under the same lock (the row
        // is otherwise replaced wholesale by every beat): the native title
        // survives a later beat that omits it (a non-empty beat title
        // replaces it), and the first non-empty `first_prompt` wins and
        // stays until an `end` beat clears it.
        if row.title.as_deref().is_none_or(|t| t.trim().is_empty()) {
            row.title = g.get(&row.session_id).and_then(|old| old.title.clone());
        }
        row.first_prompt = if row.holder == Holder::Ended {
            None
        } else {
            g.get(&row.session_id)
                .and_then(|old| old.first_prompt.clone())
                .or_else(|| row.first_prompt.take())
        };

        // What it told the operator outlives every beat but the end.
        row.told = if row.holder == Holder::Ended {
            None
        } else {
            g.get(&row.session_id).and_then(|old| old.told.clone())
        };

        // Cap enforcement: only relevant when inserting a KEY THAT DOESN'T
        // ALREADY EXIST (an update to an existing session never grows the
        // map). Evict the row with the oldest `touched_unix`.
        if !g.contains_key(&row.session_id) && g.len() >= REGISTRY_CAP {
            if let Some(oldest) = g
                .iter()
                .min_by_key(|(_, r)| r.touched_unix)
                .map(|(k, _)| k.clone())
            {
                g.remove(&oldest);
            }
        }

        // Touch ring (OL PRES1): carry the old ring forward under this same
        // lock, drop expired entries, then merge this beat's touches —
        // a repeat of (project, worktree, rel) moves to the back with its fresh
        // instant, and the oldest entry is evicted past the cap. An `end`
        // beat carries no touches and so leaves the ring intact.
        let mut ring: VecDeque<Touch> = g
            .get(&row.session_id)
            .map(|old| old.touches.clone())
            .unwrap_or_default();
        ring.retain(|t| now_unix - t.at_unix <= TOUCH_TTL_SECS);
        for t in std::mem::take(&mut row.touches) {
            if let Some(pos) = ring
                .iter()
                .position(|x| x.project == t.project && x.worktree == t.worktree && x.rel == t.rel)
            {
                ring.remove(pos);
            }
            ring.push_back(t);
            while ring.len() > TOUCH_RING_CAP {
                ring.pop_front();
            }
        }
        row.touches = ring;

        // Last started tool (OL IDEA4): merged under this same lock, from the
        // stored row's value and this beat's update; no `.await` (#15).
        row.last_tool = next_last_tool(
            g.get(&row.session_id)
                .and_then(|old| old.last_tool.as_ref()),
            &std::mem::take(&mut row.tool_update),
        );

        // Background counts (AH7): only a turn_end beat maps to Human
        // (`map_event`), so this is the turn_end-only rule enforced here too.
        // There is no carry-forward: every beat replaces the row, unlike
        // `blocked`/`touches`/`last_tool`.
        if row.holder != Holder::Human {
            row.background = None;
            row.background_known = false;
        }

        // STATREG: the stored status is carried forward (the input value is
        // ignored); an `end` beat clears it. Never a derive_state input.
        row.status = if row.holder == Holder::Ended {
            None
        } else {
            g.get(&row.session_id).and_then(|old| old.status.clone())
        };

        // What this beat says of a terminal: the raw claim, or the verified one.
        let claims = carry
            .flatten()
            .or(row.term.as_deref())
            .is_some_and(crate::terminal::binding::is_valid_term_id);

        // T13 — the terminal binding, inside the one lock, before the final
        // insert: a verified claim on `row.term` resolves through bound_at.
        // The event string is "start" when is_start, "end" when ended.
        if let Some(term) = row.term.clone() {
            let event_str = if is_start {
                "start"
            } else if row.holder == Holder::Ended {
                "end"
            } else {
                "other"
            };
            let same = g.get(&row.session_id).and_then(|o| {
                (o.term.as_deref() == Some(term.as_str()))
                    .then_some(o.term_bound_unix)
                    .flatten()
            });
            let other_holds = g.values().any(|r| {
                r.session_id != row.session_id
                    && r.term.as_deref() == Some(term.as_str())
                    && r.term_bound_unix.is_some()
                    && holds_term(r, now_unix, &policy)
            });
            row.term_bound_unix =
                crate::terminal::binding::bound_at(event_str, same, other_holds, now_unix);
            if row.term_bound_unix.is_none() {
                tracing::debug!(
                    session = %row.session_id,
                    term = %term,
                    event = event_str,
                    had_binding = same.is_some(),
                    other_holds,
                    "verified claim not bound (a start binds, a later beat needs a held binding)"
                );
                row.term = None;
            }
        } else if let (Some(claimed), true) = (carry, row.holder != Holder::Ended) {
            // DISPBIND2: carry an existing binding past an unverifiable beat.
            if let Some(old) = g.get(&row.session_id) {
                if let (Some(t), Some(bound_at), false) = (
                    old.term.as_ref(),
                    old.term_bound_unix,
                    old.holder == Holder::Ended,
                ) {
                    let same_pid = row.pid.is_some() && row.pid == old.pid;
                    let claim_ok = claimed.is_none_or(|c| c == t.as_str());
                    if same_pid && claim_ok {
                        tracing::debug!(
                            session = %row.session_id,
                            term = %t,
                            "term binding carried past an unverified beat"
                        );
                        row.term = Some(t.clone());
                        row.term_bound_unix = Some(bound_at);
                    } else {
                        tracing::debug!(
                            session = %row.session_id,
                            term = %t,
                            same_pid,
                            claim_ok,
                            "term binding lost: beat differs in pid or claimed terminal"
                        );
                    }
                }
            }
        }

        // Counted from the first beat that claims without being bound.
        row.claimed_since_unix = claims.then(|| {
            g.get(&row.session_id)
                .filter(|old| old.term.is_none() && row.term.is_none())
                .and_then(|old| old.claimed_since_unix)
                .unwrap_or(now_unix)
        });

        // The open questions, resolved under this one lock and after the
        // terminal: only a verified screen lets a subagent's question outlive
        // the turn of the main thread.
        let reads_screen = row.harness == "claude" && row.term_bound_unix.is_some();
        Asks::hear(
            g.get(&row.session_id),
            &mut row,
            effect,
            now_unix,
            reads_screen,
        );

        g.insert(row.session_id.clone(), row.clone());
        before.outcome(&row, now_unix)
    }

    /// Close the questions of `sid` that `which` names, less any the daemon
    /// heard of at `raised_before_ms` or later: compare and set under the one
    /// lock, so an old proof never closes a newer question. `None` when nothing
    /// was open; the caller emits the outcome.
    pub fn close_questions(
        &self,
        sid: &str,
        which: &AskWhich,
        raised_before_ms: i64,
        now_ms: i64,
    ) -> Option<RecordOutcome> {
        let mut closed = false;
        let out = self.with_asks(sid, now_ms / 1000, |row| {
            closed = Asks::close(row, which, raised_before_ms, now_ms);
        });
        out.filter(|_| closed)
    }

    /// What a look at the terminal of `sid` found: the questions its prompt
    /// says and whether the look was sure (`None` leaves either as it is). It
    /// raises none and moves no holder. The outcome only when the shown question
    /// or the certainty changed.
    pub fn screen_said(
        &self,
        sid: &str,
        said: Option<&[u64]>,
        unsure: Option<bool>,
        now_unix: i64,
    ) -> Option<RecordOutcome> {
        let out = self.with_asks(sid, now_unix, |row| Asks::looked(row, said, unsure))?;
        (out.previous_asks != Some(out.row.asks.mark())).then_some(out)
    }

    fn with_asks(
        &self,
        sid: &str,
        now_unix: i64,
        change: impl FnOnce(&mut LiveRow),
    ) -> Option<RecordOutcome> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let row = g.get_mut(sid).filter(|r| r.holder != Holder::Ended)?;
        let before = Before::of(Some(&*row), now_unix);
        change(row);
        let mut out = before.outcome(row, now_unix);
        let guessed = self.guessed.lock().unwrap_or_else(|e| e.into_inner());
        out.confidence = said_by(&guessed, &self.recorded(), sid, out.confidence);
        Some(out)
    }

    /// The row of `sid` as it is stored.
    pub fn row_of(&self, sid: &str) -> Option<LiveRow> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.get(sid).cloned()
    }

    /// Every row with an open question, with its derived state.
    pub fn asking(&self, now_unix: i64) -> Vec<(LiveRow, LiveState)> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.values()
            .filter(|r| !r.asks.open().is_empty())
            .map(|r| (r.clone(), derived(r, now_unix).0))
            .collect()
    }

    /// STATREG — merge a typed status into an EXISTING row, per field (an
    /// absent field keeps the old value). Creates no row, requires the same
    /// harness, and touches nothing else on the row (holder, activity, lease,
    /// `touched_unix`, blocked, touches, tool, background, term), so it can
    /// never move the derived state. One lock, no await (#15).
    pub fn record_status(
        &self,
        session_id: &str,
        harness: &str,
        status: LiveStatusInfo,
    ) -> StatusOutcome {
        self.record_status_with_title(session_id, harness, Some(status), None)
    }

    /// GLANCE1 — [`Self::record_status`] that may also carry the harness's
    /// native session name (`title`, already scrubbed at intake). Same
    /// guards: an existing, un-ended row of the same harness only; holder,
    /// lease, activity and `touched_unix` are never touched. A changed title
    /// counts as a change (the caller emits `session.status`).
    pub fn record_status_with_title(
        &self,
        session_id: &str,
        harness: &str,
        status: Option<LiveStatusInfo>,
        title: Option<String>,
    ) -> StatusOutcome {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        // An ended row keeps no status (a late status beat must not
        // resurrect one); a later `start` re-opens the row.
        let Some(row) = g
            .get_mut(session_id)
            .filter(|r| r.harness == harness && r.holder != Holder::Ended)
        else {
            return StatusOutcome {
                applied: false,
                changed: false,
            };
        };
        let mut title_changed = false;
        if let Some(t) = title {
            title_changed = row.title.as_deref() != Some(t.as_str());
            row.title = Some(t);
        }
        let Some(status) = status else {
            return StatusOutcome {
                applied: true,
                changed: title_changed,
            };
        };
        let prev = row.status.clone();
        let mut merged = prev.clone().unwrap_or_default();
        if status.model.is_some() {
            merged.model = status.model;
        }
        if status.provider.is_some() {
            merged.provider = status.provider;
        }
        if status.context_pct.is_some() {
            merged.context_pct = status.context_pct;
        }
        if status.cost_usd.is_some() {
            merged.cost_usd = status.cost_usd;
        }
        if status.permission_mode.is_some() {
            merged.permission_mode = status.permission_mode;
        }
        if status.branch.is_some() {
            merged.branch = status.branch;
        }
        // CAPFIX: an `ok` note is STORED so it clears an earlier refusal.
        if status.capture.is_some() {
            merged.capture = status.capture;
        }
        // Stored for the same reason: `saved` clears an earlier `behind`.
        if status.save.is_some() {
            merged.save = status.save;
        }
        let changed = prev.as_ref() != Some(&merged) || title_changed;
        row.status = Some(merged);
        StatusOutcome {
            applied: true,
            changed,
        }
    }

    /// Put what the session told the operator on its row, in the place of what
    /// it told before. Touches nothing else, so it can never move the derived
    /// state. False when there is no such session or it has ended.
    pub fn tell(&self, session_id: &str, line: ToldLine) -> bool {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let row = g.get_mut(session_id);
        let Some(row) = row.filter(|r| r.holder != Holder::Ended) else {
            return false;
        };
        row.told = Some(line);
        true
    }

    /// What the row's note says of its save; `None` without one.
    pub fn save_of(&self, session_id: &str) -> Option<kb_core::sessions::live::SaveState> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let status = g.get(session_id)?.status.as_ref()?;
        Some(status.save?.state)
    }

    /// Every row, each with a freshly-derived `(state, confidence)` against
    /// `now_unix`. Order is whatever `HashMap` iteration gives — the caller
    /// (the `live-status` route) owns filtering/sorting, matching the
    /// existing `sessions::list` fan-out's "collect then sort" shape. A row that
    /// only an attestation made is `presumed`: nobody said how it stands. One that
    /// only the program's record made is `inferred`.
    pub fn snapshot(&self, now_unix: i64) -> Vec<(LiveRow, LiveState, Confidence)> {
        let policy = LivePolicy::default();
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let guessed = self.guessed.lock().unwrap_or_else(|e| e.into_inner());
        let recorded = self.recorded();
        g.values()
            .map(|r| {
                let (state, confidence) = derive_state(
                    r.holder,
                    r.last_activity_unix,
                    now_unix,
                    kb_core::sessions::live::StateSource::Hook,
                    &policy,
                );
                let confidence = said_by(&guessed, &recorded, &r.session_id, confidence);
                (r.clone().without_dead_claim(state), state, confidence)
            })
            .collect()
    }

    /// The sessions whose beats say that they run now, in none of kb's
    /// terminals. A silent one is not among them: `terminal::holders` asks the
    /// runner about it, and falls back on this when there is no answer.
    pub fn running_outside(&self, now_unix: i64) -> HashSet<String> {
        self.snapshot(now_unix)
            .into_iter()
            .filter(|(r, state, _)| {
                matches!(
                    state,
                    LiveState::Working | LiveState::Stalled | LiveState::Waiting
                ) && r.place(false, *state, now_unix) == Some(RunPlace::Outside)
            })
            .map(|(r, ..)| r.session_id)
            .collect()
    }

    /// The machines the programs of kb's terminals say they are on: the runner's
    /// own. Empty until one of them has been heard of.
    pub fn terminal_hosts(&self) -> HashSet<String> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.values()
            .filter(|r| r.term_bound_unix.is_some())
            .filter_map(|r| r.host.clone())
            .collect()
    }

    /// Every session's non-expired touches with its freshly-derived state.
    /// The guard is dropped before this returns (invariant #15): the route
    /// filters, sorts and serialises the owned clones.
    pub fn touches_snapshot(&self, now_unix: i64) -> Vec<TouchSnapshot> {
        let policy = LivePolicy::default();
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let out = g
            .values()
            .filter(|r| !r.touches.is_empty())
            .map(|r| TouchSnapshot {
                session_id: r.session_id.clone(),
                harness: r.harness.clone(),
                state: derive_state(
                    r.holder,
                    r.last_activity_unix,
                    now_unix,
                    kb_core::sessions::live::StateSource::Hook,
                    &policy,
                )
                .0,
                touches: r
                    .touches
                    .iter()
                    .filter(|t| now_unix - t.at_unix <= TOUCH_TTL_SECS)
                    .cloned()
                    .collect(),
            })
            .collect();
        drop(g);
        out
    }

    /// The set of session ids currently tracked — used by the `live-status`
    /// route to know which Tier-0 capture-derived rows to SKIP (design §6:
    /// "a registry entry always wins over a capture-derived row").
    pub fn known_session_ids(&self) -> std::collections::HashSet<String> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.keys().cloned().collect()
    }

    /// T13 — the non-released row bound to `term` with the greatest
    /// `term_bound_unix` (ties: smallest session_id). Snapshot-style: one
    /// lock, clone out.
    pub fn session_for_term(
        &self,
        term: &str,
        now_unix: i64,
    ) -> Option<(LiveRow, LiveState, Confidence)> {
        let policy = LivePolicy::default();
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let guessed = self.guessed.lock().unwrap_or_else(|e| e.into_inner());
        let recorded = self.recorded();
        g.values()
            .filter(|r| r.term.as_deref() == Some(term) && r.term_bound_unix.is_some())
            .filter(|r| holds_term(r, now_unix, &policy))
            .max_by(|a, b| {
                a.term_bound_unix
                    .unwrap_or(i64::MIN)
                    .cmp(&b.term_bound_unix.unwrap_or(i64::MIN))
                    .then_with(|| b.session_id.cmp(&a.session_id))
            })
            .map(|r| {
                let (state, confidence) = derive_state(
                    r.holder,
                    r.last_activity_unix,
                    now_unix,
                    kb_core::sessions::live::StateSource::Hook,
                    &policy,
                );
                let confidence = said_by(&guessed, &recorded, &r.session_id, confidence);
                (r.clone(), state, confidence)
            })
    }

    /// T13 — the term bound to `sid`, only if that row is also the winner
    /// for its term (a stolen row reports nothing).
    pub fn term_for_session(&self, sid: &str, now_unix: i64) -> Option<String> {
        let policy = LivePolicy::default();
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let row_term = g
            .get(sid)
            .and_then(|r| r.term.clone().filter(|_| r.term_bound_unix.is_some()))
            .filter(|_| holds_term(g.get(sid).unwrap(), now_unix, &policy))?;
        let winner = g
            .values()
            .filter(|r| r.term.as_deref() == Some(row_term.as_str()) && r.term_bound_unix.is_some())
            .filter(|r| holds_term(r, now_unix, &policy))
            .max_by(|a, b| {
                a.term_bound_unix
                    .unwrap_or(i64::MIN)
                    .cmp(&b.term_bound_unix.unwrap_or(i64::MIN))
                    .then_with(|| b.session_id.cmp(&a.session_id))
            })
            .map(|r| r.session_id.clone());
        (winner.as_deref() == Some(sid)).then_some(row_term)
    }

    /// DISPFIX2 — the term bound to `sid` with SILENCE IGNORED: the same
    /// winner rule as [`Self::term_for_session`], but a row that derives
    /// `presumed_ended` (long silence) still holds its terminal, because a
    /// quiet window is not an ended one. Only an explicit end (`Holder::Ended`)
    /// releases it. Dispatch uses it to refuse a second harness on a
    /// transcript whose first window is still bound, and to keep a send
    /// deliverable to a long-idle session.
    pub fn bound_term_ignoring_silence(&self, sid: &str) -> Option<String> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let held = |r: &LiveRow| r.holder != Holder::Ended && r.term_bound_unix.is_some();
        let row = g.get(sid).filter(|r| held(r))?;
        let row_term = row.term.clone()?;
        let winner = g
            .values()
            .filter(|r| r.term.as_deref() == Some(row_term.as_str()) && held(r))
            .max_by(|a, b| {
                a.term_bound_unix
                    .unwrap_or(i64::MIN)
                    .cmp(&b.term_bound_unix.unwrap_or(i64::MIN))
                    .then_with(|| b.session_id.cmp(&a.session_id))
            })
            .map(|r| r.session_id.clone());
        (winner.as_deref() == Some(sid)).then_some(row_term)
    }

    /// The session `term` is bound to with SILENCE IGNORED, by the winner rule of
    /// [`Self::bound_term_ignoring_silence`]. Of several that ran in one
    /// terminal, only the one that has it now.
    pub fn session_ignoring_silence(&self, term: &str) -> Option<String> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.values()
            .filter(|r| r.holder != Holder::Ended && r.term_bound_unix.is_some())
            .filter(|r| r.term.as_deref() == Some(term))
            .max_by(|a, b| {
                a.term_bound_unix
                    .cmp(&b.term_bound_unix)
                    .then_with(|| b.session_id.cmp(&a.session_id))
            })
            .map(|r| r.session_id.clone())
    }

    /// Every `(terminal, bound at)` a row that has not ended is bound to.
    pub fn bound_terms(&self) -> Vec<(String, i64)> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.values()
            .filter(|r| r.holder != Holder::Ended)
            .filter_map(|r| Some((r.term.clone()?, r.term_bound_unix?)))
            .collect()
    }

    /// End every row whose verified binding is `term`, a terminal the daemon
    /// knows has ended. The binding names the harness process itself (the beat's
    /// pid is the pane's), so that process is gone and will send no `end` beat;
    /// the row becomes what an `end` beat would have made it.
    ///
    /// A row beaten since from another terminal or from outside no longer
    /// carries `term` and is not touched. A later beat replaces the row as it
    /// replaces any ended one. Returns one outcome per ended row.
    pub fn end_for_term(&self, term: &str, now_unix: i64) -> Vec<RecordOutcome> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut ended = Vec::new();
        for r in g.values_mut() {
            if r.holder == Holder::Ended
                || r.term_bound_unix.is_none()
                || r.term.as_deref() != Some(term)
            {
                continue;
            }
            ended.push(end_row(r, now_unix));
        }
        ended
    }

    /// End the row of `sid`, whose program the runner saw end. Not when
    /// something was heard of the session after `heard` (receipt clock): another
    /// program may have it by then. `None` when it had ended already.
    pub fn end_unless_heard_since(
        &self,
        sid: &str,
        heard: i64,
        now_unix: i64,
    ) -> Option<RecordOutcome> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let row = g.get_mut(sid)?;
        if row.holder == Holder::Ended || row.touched_unix > heard {
            return None;
        }
        Some(end_row(row, now_unix))
    }

    /// Whether `sid` is known to have ended. A session nobody has heard of has
    /// not.
    pub fn has_ended(&self, sid: &str) -> bool {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.get(sid).is_some_and(|r| r.holder == Holder::Ended)
    }

    /// T13 — the composer gate state for `term` (§6).
    ///
    /// `blocked` is the row's sticky blocked flag AND a live hook row.
    pub fn term_gate(&self, term: &str, now_unix: i64) -> TermGate {
        match self.session_for_term(term, now_unix) {
            Some((row, state, _)) => TermGate {
                blocked: row.blocked,
                state: Some(state),
                bound: Some(row.session_id),
            },
            None => TermGate {
                bound: None,
                state: None,
                blocked: false,
            },
        }
    }

    /// DISPBIND — remember an unverified term claim (the directory did not
    /// know the term yet) for [`CLAIM_MEMORY_SECS`]. At most
    /// [`CLAIM_MEMORY_CAP`] entries, one per session, newest wins; the
    /// oldest is evicted at the cap. Memory only.
    pub fn remember_claim(&self, sid: &str, term: &str, pid: i64, is_start: bool, now: i64) {
        if pid <= 0 || !crate::terminal::binding::is_valid_term_id(term) {
            return;
        }
        let mut c = self.claims.lock().unwrap_or_else(|e| e.into_inner());
        c.retain(|_, v| now - v.at < CLAIM_MEMORY_SECS);
        if !c.contains_key(sid) && c.len() >= CLAIM_MEMORY_CAP {
            if let Some(oldest) = c.iter().min_by_key(|(_, v)| v.at).map(|(k, _)| k.clone()) {
                c.remove(&oldest);
            }
        }
        // A later non-start beat for the same session and term must not
        // downgrade a remembered start claim, nor move its bind time.
        let prior_start = c
            .get(sid)
            .filter(|p| p.is_start && p.term == term && p.pid == pid)
            .map(|p| p.bind_at);
        tracing::debug!(session = %sid, term = %term, is_start, "unverified claim remembered");
        c.insert(
            sid.to_string(),
            PendingClaim {
                term: term.to_string(),
                pid,
                is_start: is_start || prior_start.is_some(),
                at: now,
                bind_at: prior_start.unwrap_or(now),
            },
        );
    }

    /// DISPBIND2 — bind a terminal the DAEMON launched to its session by the
    /// runner's own pane pid, with no further beat. Binds only when exactly
    /// one non-ended row of `harness` carries `pid == pane_pid` and holds no
    /// terminal, and no other row already holds `term`. More than one such
    /// row (a subagent sharing the pane) or none binds nothing. Never reads a
    /// claim or a cwd; nothing is persisted. Returns the session bound.
    pub fn bind_by_pane_pid(
        &self,
        term: &str,
        pane_pid: i64,
        harness: &str,
        now_unix: i64,
    ) -> Option<String> {
        if pane_pid <= 0 || !crate::terminal::binding::is_valid_term_id(term) {
            return None;
        }
        let policy = LivePolicy::default();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let cands: Vec<String> = g
            .values()
            .filter(|r| {
                r.holder != Holder::Ended
                    && r.harness == harness
                    && r.pid == Some(pane_pid)
                    && r.term.is_none()
            })
            .map(|r| r.session_id.clone())
            .collect();
        if cands.len() != 1 {
            tracing::debug!(
                term = %term,
                candidates = cands.len(),
                "bind by pane pid: no unique unbound row"
            );
            return None;
        }
        let other_holds = g.values().any(|r| {
            r.term.as_deref() == Some(term)
                && r.term_bound_unix.is_some()
                && holds_term(r, now_unix, &policy)
        });
        if other_holds {
            tracing::debug!(term = %term, "bind by pane pid: terminal already held");
            return None;
        }
        let sid = cands.into_iter().next()?;
        let row = g.get_mut(&sid)?;
        row.term = Some(term.to_string());
        row.term_bound_unix = Some(now_unix);
        tracing::debug!(session = %sid, term = %term, "bound by pane pid");
        Some(sid)
    }

    /// DISPREBIND — bind a terminal to the session the RUNNER attested for
    /// it (see `kb-term`'s `term_sessions`: the harness's own per-process
    /// record matched to the pane pid, cwd and start time), with no beat.
    /// This is the lazy re-derivation of a binding a daemon restart erased.
    ///
    /// It never overrides a binding. No row for `sid` inserts one (an idle,
    /// human-held row stamped `now`, which the session's next real beat
    /// replaces); a row that holds no terminal takes `term` and `pane_pid`
    /// only when its harness matches and its pid is unknown or equal to
    /// `pane_pid`. Refused: another live row already holds `term`, the row
    /// has ended, holds another terminal, has another harness or another
    /// pid. A row that already holds exactly `term` is a no-op `Ok`. Memory
    /// only (LF-7).
    pub fn bind_attested(
        &self,
        term: &str,
        pane_pid: i64,
        sid: &str,
        harness: &str,
        cwd: Option<&str>,
        now_unix: i64,
    ) -> Result<(), RebindRefusal> {
        if pane_pid <= 0 || sid.is_empty() || !crate::terminal::binding::is_valid_term_id(term) {
            return Err(RebindRefusal::Invalid);
        }
        let policy = LivePolicy::default();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(row) = g.get(sid) {
            if row.holder == Holder::Ended {
                return Err(RebindRefusal::Ended);
            }
            if row.harness != harness {
                return Err(RebindRefusal::Harness);
            }
            if let Some(t) = row.term.as_deref() {
                // A binding stays: the same terminal is already done, any
                // other is never replaced.
                return if t == term {
                    Ok(())
                } else {
                    Err(RebindRefusal::Held)
                };
            }
            if row.pid.is_some_and(|p| p != pane_pid) {
                return Err(RebindRefusal::Pid);
            }
        }
        let other_holds = g.values().any(|r| {
            r.session_id != sid
                && r.term.as_deref() == Some(term)
                && r.term_bound_unix.is_some()
                && holds_term(r, now_unix, &policy)
        });
        if other_holds {
            return Err(RebindRefusal::Held);
        }
        match g.get_mut(sid) {
            Some(row) => {
                row.pid = Some(pane_pid);
                row.term = Some(term.to_string());
                row.term_bound_unix = Some(now_unix);
            }
            None => {
                if g.len() >= REGISTRY_CAP {
                    if let Some(oldest) = g
                        .iter()
                        .min_by_key(|(_, r)| r.touched_unix)
                        .map(|(k, _)| k.clone())
                    {
                        g.remove(&oldest);
                    }
                }
                let mut guessed = self.guessed.lock().unwrap_or_else(|e| e.into_inner());
                guessed.retain(|s| g.contains_key(s));
                guessed.insert(sid.to_string());
                drop(guessed);
                g.insert(
                    sid.to_string(),
                    LiveRow {
                        session_id: sid.to_string(),
                        harness: harness.to_string(),
                        holder: Holder::Human,
                        last_activity_unix: now_unix,
                        lease_secs: 900,
                        host: None,
                        pid: Some(pane_pid),
                        cwd: cwd.map(str::to_string),
                        model: None,
                        title: None,
                        last_line: None,
                        blocked: false,
                        detail_reason: None,
                        blocked_tool: None,
                        blocked_since_unix: None,
                        touched_unix: now_unix,
                        touches: VecDeque::new(),
                        tool_update: ToolUpdate::Keep,
                        last_tool: None,
                        background: None,
                        background_known: false,
                        term: Some(term.to_string()),
                        term_bound_unix: Some(now_unix),
                        claimed_since_unix: None,
                        status: None,
                        request: None,
                        first_prompt: None,
                        told: None,
                        asks: Asks::default(),
                    },
                );
            }
        }
        Ok(())
    }

    /// DISPBIND — re-evaluate the remembered claims against a directory that
    /// just had a SUCCESSFUL replace/insert. A claim binds iff its row still
    /// exists, is not ended, holds no term yet, and `claim_verified` passes
    /// (the runner knows the term AND the pid is the pane pid); it then
    /// resolves through the same `bound_at` rule as a live beat. A bound or
    /// expired claim is consumed; a claim whose pid disagrees with a known
    /// pane is dropped (never re-tried). Returns the sessions bound.
    pub fn reevaluate_claims(
        &self,
        dir: &crate::terminal::binding::TermDirectory,
        now_unix: i64,
    ) -> Vec<String> {
        let policy = LivePolicy::default();
        let mut c = self.claims.lock().unwrap_or_else(|e| e.into_inner());
        c.retain(|sid, v| {
            let live = now_unix - v.at < CLAIM_MEMORY_SECS;
            if !live {
                tracing::debug!(session = %sid, term = %v.term, "remembered claim expired unbound");
            }
            live
        });
        if c.is_empty() {
            return Vec::new();
        }
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut bound = Vec::new();
        let mut consumed = Vec::new();
        let sids: Vec<String> = c.keys().cloned().collect();
        for sid in sids {
            let claim = c[&sid].clone();
            let Some(row) = g.get(&sid) else { continue };
            if row.holder == Holder::Ended || row.term.is_some() {
                consumed.push(sid);
                continue;
            }
            let known = dir.pane_pid(&claim.term);
            if known.is_none() {
                // The runner still does not know the term: keep it until expiry.
                continue;
            }
            if !crate::terminal::binding::claim_verified(&claim.term, Some(claim.pid), known) {
                tracing::debug!(session = %sid, term = %claim.term, "remembered claim dropped: pid differs from the pane's");
                consumed.push(sid);
                continue;
            }
            let other_holds = g.values().any(|r| {
                r.session_id != sid
                    && r.term.as_deref() == Some(claim.term.as_str())
                    && r.term_bound_unix.is_some()
                    && holds_term(r, now_unix, &policy)
            });
            let event = if claim.is_start { "start" } else { "other" };
            match crate::terminal::binding::bound_at(
                event,
                None,
                other_holds,
                claim.bind_at.min(now_unix),
            ) {
                Some(t) => {
                    if let Some(row) = g.get_mut(&sid) {
                        row.term = Some(claim.term.clone());
                        row.term_bound_unix = Some(t);
                    }
                    bound.push(sid.clone());
                    consumed.push(sid);
                }
                None => consumed.push(sid),
            }
        }
        for sid in consumed {
            c.remove(&sid);
        }
        bound
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use kb_core::sessions::live::RequestKind;

    pub(crate) fn row(
        sid: &str,
        holder: Holder,
        last_activity_unix: i64,
        touched_unix: i64,
    ) -> LiveRow {
        LiveRow {
            session_id: sid.to_string(),
            harness: "claude".to_string(),
            holder,
            last_activity_unix,
            lease_secs: 900,
            host: None,
            pid: None,
            cwd: None,
            model: None,
            title: None,
            last_line: None,
            blocked: false,
            detail_reason: None,
            blocked_tool: None,
            blocked_since_unix: None,
            touched_unix,
            touches: VecDeque::new(),
            tool_update: ToolUpdate::Keep,
            last_tool: None,
            background: None,
            background_known: false,
            term: None,
            term_bound_unix: None,
            claimed_since_unix: None,
            status: None,
            request: None,
            first_prompt: None,
            told: None,
            asks: Asks::default(),
        }
    }

    #[test]
    fn a_program_seen_to_end_ends_its_row_unless_more_was_heard() {
        let reg = LiveRegistry::new();
        reg.record_beat(row("s1", Holder::Human, 100, 100), 100);
        assert!(reg.end_unless_heard_since("s1", 99, 120).is_none());
        assert!(!reg.has_ended("s1"), "somebody has it again");
        let ended = reg.end_unless_heard_since("s1", 100, 120).unwrap();
        assert_eq!(ended.state, LiveState::Finished);
        assert!(reg.has_ended("s1"));
        assert!(reg.end_unless_heard_since("s1", 200, 130).is_none());
        assert!(reg.end_unless_heard_since("s2", 200, 130).is_none());
    }

    fn with_bg(mut r: LiveRow, agent: u8) -> LiveRow {
        r.background = Some(BackgroundCounts {
            agent,
            shell: 0,
            other: 0,
        });
        r
    }

    fn lt(name: &str, at: i64) -> LastTool {
        LastTool {
            name: name.to_string(),
            at_unix: at,
        }
    }

    fn with_update(mut r: LiveRow, u: ToolUpdate) -> LiveRow {
        r.tool_update = u;
        r
    }

    fn touch(rel: &str, at: i64) -> Touch {
        Touch {
            project: "demo".to_string(),
            worktree: None,
            rel: rel.to_string(),
            at_unix: at,
            tool: "Edit".to_string(),
        }
    }

    fn with_touches(mut r: LiveRow, ts: Vec<Touch>) -> LiveRow {
        r.touches = ts.into();
        r
    }

    fn rels(reg: &LiveRegistry, now: i64) -> Vec<String> {
        reg.touches_snapshot(now)
            .into_iter()
            .flat_map(|s| s.touches.into_iter().map(|t| t.rel))
            .collect()
    }

    fn blocked_row(sid: &str, at: i64) -> LiveRow {
        let mut r = row(sid, Holder::Agent, at, at);
        r.blocked = true;
        r.detail_reason = Some("Claude needs your permission to use Bash".to_string());
        r.blocked_tool = Some("Bash".to_string());
        r
    }

    fn stored(reg: &LiveRegistry, now: i64) -> LiveRow {
        reg.snapshot(now).remove(0).0
    }

    #[test]
    fn set_then_keep_carries_all_four_blocked_fields() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        reg.record_beat_effect(blocked_row("a", now), now, BlockEffect::Set);
        let out = reg.record_beat_effect(
            row("a", Holder::Agent, now + 30, now + 30),
            now + 30,
            BlockEffect::Keep,
        );
        assert_eq!(out.previous_blocked, Some(true));
        let r = stored(&reg, now + 30);
        assert!(r.blocked);
        assert_eq!(r.blocked_tool.as_deref(), Some("Bash"));
        assert_eq!(
            r.detail_reason.as_deref(),
            Some("Claude needs your permission to use Bash")
        );
        assert_eq!(r.blocked_since_unix, Some(now));
    }

    #[test]
    fn set_then_clear_drops_the_blocked_fields() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        reg.record_beat_effect(blocked_row("a", now), now, BlockEffect::Set);
        reg.record_beat(row("a", Holder::Agent, now + 5, now + 5), now + 5);
        let r = stored(&reg, now + 5);
        assert!(!r.blocked);
        assert!(r.detail_reason.is_none() && r.blocked_tool.is_none());
        assert!(r.blocked_since_unix.is_none());
    }

    #[test]
    fn set_then_turn_end_clears_and_the_holder_is_human() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        reg.record_beat_effect(blocked_row("a", now), now, BlockEffect::Set);
        let out = reg.record_beat_effect(
            row("a", Holder::Human, now + 5, now + 5),
            now + 5,
            BlockEffect::Clear,
        );
        assert_eq!(out.state, LiveState::Waiting);
        let r = stored(&reg, now + 5);
        assert!(!r.blocked && r.blocked_since_unix.is_none());
    }

    #[test]
    fn keep_with_no_prior_blocked_row_is_not_blocked() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        let first =
            reg.record_beat_effect(row("a", Holder::Agent, now, now), now, BlockEffect::Keep);
        assert_eq!(first.previous_blocked, None);
        assert!(!stored(&reg, now).blocked);
        reg.record_beat_effect(
            row("a", Holder::Agent, now + 1, now + 1),
            now + 1,
            BlockEffect::Keep,
        );
        assert!(!stored(&reg, now + 1).blocked);
    }

    #[test]
    fn a_second_report_of_a_question_keeps_when_it_was_asked() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        reg.record_beat_effect(blocked_row("a", now), now, BlockEffect::Set);
        reg.record_beat_effect(blocked_row("a", now + 90), now + 90, BlockEffect::Set);
        assert_eq!(stored(&reg, now + 90).blocked_since_unix, Some(now));
    }

    #[test]
    fn next_last_tool_starts_keeps_and_clears() {
        let a = lt("Bash", 100);
        assert_eq!(next_last_tool(None, &ToolUpdate::Keep), None);
        assert_eq!(next_last_tool(Some(&a), &ToolUpdate::Keep), Some(a.clone()));
        assert_eq!(
            next_last_tool(None, &ToolUpdate::Started(a.clone())),
            Some(a.clone())
        );
        let b = lt("Read", 200);
        assert_eq!(
            next_last_tool(Some(&a), &ToolUpdate::Started(b.clone())),
            Some(b)
        );
        assert_eq!(
            next_last_tool(Some(&a), &ToolUpdate::Clear { at_unix: 150 }),
            None
        );
        assert_eq!(
            next_last_tool(None, &ToolUpdate::Clear { at_unix: 1 }),
            None
        );
        // A tie: the newer arrival wins, for a start and for a clear.
        let tie = lt("Grep", 100);
        assert_eq!(
            next_last_tool(Some(&a), &ToolUpdate::Started(tie.clone())),
            Some(tie)
        );
        assert_eq!(
            next_last_tool(Some(&a), &ToolUpdate::Clear { at_unix: 100 }),
            None
        );
    }

    #[test]
    fn next_last_tool_ignores_an_older_start_or_clear() {
        let a = lt("Bash", 200);
        assert_eq!(
            next_last_tool(Some(&a), &ToolUpdate::Started(lt("Read", 199))),
            Some(a.clone())
        );
        assert_eq!(
            next_last_tool(Some(&a), &ToolUpdate::Clear { at_unix: 199 }),
            Some(a)
        );
    }

    #[test]
    fn record_beat_carries_last_tool_across_heartbeats_and_clears_on_turn_boundaries() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        let out = reg.record_beat(
            with_update(
                row("a", Holder::Agent, now, now),
                ToolUpdate::Started(lt("Bash", now)),
            ),
            now,
        );
        assert_eq!(out.row.last_tool, Some(lt("Bash", now)));
        assert_eq!(out.row.tool_update, ToolUpdate::Keep);
        // A heartbeat (Keep) carries it.
        reg.record_beat(row("a", Holder::Agent, now + 30, now + 30), now + 30);
        assert_eq!(stored(&reg, now + 30).last_tool, Some(lt("Bash", now)));
        assert_eq!(stored(&reg, now + 30).tool_update, ToolUpdate::Keep);
        // A caller-supplied `last_tool` on input is ignored (Keep carries the old).
        let mut forged = row("a", Holder::Agent, now + 40, now + 40);
        forged.last_tool = Some(lt("Forged", now + 40));
        reg.record_beat(forged, now + 40);
        assert_eq!(stored(&reg, now + 40).last_tool, Some(lt("Bash", now)));
        // A newer start replaces it.
        reg.record_beat(
            with_update(
                row("a", Holder::Agent, now + 50, now + 50),
                ToolUpdate::Started(lt("Read", now + 50)),
            ),
            now + 50,
        );
        assert_eq!(stored(&reg, now + 50).last_tool, Some(lt("Read", now + 50)));
        // A turn boundary clears it.
        reg.record_beat(
            with_update(
                row("a", Holder::Human, now + 60, now + 60),
                ToolUpdate::Clear { at_unix: now + 60 },
            ),
            now + 60,
        );
        assert_eq!(stored(&reg, now + 60).last_tool, None);
        // A first-ever Keep beat has no tool.
        reg.record_beat(row("b", Holder::Agent, now, now), now);
        let b = reg
            .snapshot(now)
            .into_iter()
            .find(|(r, _, _)| r.session_id == "b")
            .unwrap()
            .0;
        assert_eq!(b.last_tool, None);
    }

    // invariant:11 tool evidence never changes the derived state
    #[test]
    fn tool_evidence_never_changes_the_derived_state() {
        let with = LiveRegistry::new();
        let without = LiveRegistry::new();
        let t = 1_000_000;
        let seq: Vec<(Holder, i64, ToolUpdate)> = vec![
            (Holder::Agent, t, ToolUpdate::Clear { at_unix: t }),
            (
                Holder::Agent,
                t + 10,
                ToolUpdate::Started(lt("Bash", t + 10)),
            ),
            (Holder::Agent, t + 3000, ToolUpdate::Keep),
            (
                Holder::Agent,
                t + 3010,
                ToolUpdate::Started(lt("Read", t + 3010)),
            ),
            (
                Holder::Human,
                t + 3020,
                ToolUpdate::Clear { at_unix: t + 3020 },
            ),
            (
                Holder::Agent,
                t + 3030,
                ToolUpdate::Started(lt("Edit", t + 3030)),
            ),
            (
                Holder::Ended,
                t + 3040,
                ToolUpdate::Clear { at_unix: t + 3040 },
            ),
        ];
        for (holder, at, upd) in seq {
            let a = with.record_beat(with_update(row("s", holder, at, at), upd), at);
            let b = without.record_beat(row("s", holder, at, at), at);
            assert_eq!(a.state, b.state);
            assert_eq!(a.confidence, b.confidence);
            assert_eq!(a.previous_state, b.previous_state);
            assert_eq!(
                with.snapshot(at + 5000)[0].1,
                without.snapshot(at + 5000)[0].1
            );
        }
    }

    #[test]
    fn record_then_snapshot_round_trips_and_derives_state() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        reg.record_beat(row("a", Holder::Agent, now, now), now);
        let snap = reg.snapshot(now);
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].1, LiveState::Working);
        assert_eq!(snap[0].2, Confidence::Observed);
    }

    #[test]
    fn a_second_beat_for_the_same_session_replaces_not_duplicates() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        reg.record_beat(row("a", Holder::Agent, now, now), now);
        reg.record_beat(row("a", Holder::Human, now, now), now + 5);
        assert_eq!(reg.len(), 1);
        let snap = reg.snapshot(now + 5);
        assert_eq!(snap[0].0.holder, Holder::Human);
    }

    #[test]
    fn record_beat_reports_the_previous_state_for_transition_detection() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        // First-ever beat: no previous state.
        let first = reg.record_beat(row("a", Holder::Agent, now, now), now);
        assert_eq!(first.previous_state, None);
        assert_eq!(first.state, LiveState::Working);

        // turn_end flips the holder to Human — a real transition
        // (Working -> Waiting).
        let second = reg.record_beat(row("a", Holder::Human, now + 1, now + 1), now + 1);
        assert_eq!(second.previous_state, Some(LiveState::Working));
        assert_eq!(second.state, LiveState::Waiting);
    }

    #[test]
    fn record_beat_with_no_real_change_still_reports_the_same_previous_state() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        reg.record_beat(row("a", Holder::Agent, now, now), now);
        // A second `tool` beat: still Agent, still Working — the route
        // handler is expected to compare previous_state == state and skip
        // the SSE emit.
        let second = reg.record_beat(row("a", Holder::Agent, now + 1, now + 1), now + 1);
        assert_eq!(second.previous_state, Some(LiveState::Working));
        assert_eq!(second.state, LiveState::Working);
    }

    #[test]
    fn ttl_sweep_evicts_a_row_untouched_past_the_ttl_on_the_next_insert() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        reg.record_beat(row("stale", Holder::Agent, now, now), now);
        // A second session's beat arrives long after the TTL window for
        // "stale" — the sweep (which runs on every write) must drop it.
        let later = now + REGISTRY_TTL_SECS + 1;
        reg.record_beat(row("fresh", Holder::Agent, later, later), later);
        assert_eq!(reg.len(), 1);
        let snap = reg.snapshot(later);
        assert_eq!(snap[0].0.session_id, "fresh");
    }

    #[test]
    fn cap_eviction_drops_the_least_recently_touched_row_for_a_new_key() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        for i in 0..REGISTRY_CAP {
            let t = now + i as i64;
            reg.record_beat(row(&format!("s{i}"), Holder::Agent, t, t), t);
        }
        assert_eq!(reg.len(), REGISTRY_CAP);
        // One more NEW session must evict "s0" (the oldest touched_unix),
        // not grow past the cap.
        let t = now + REGISTRY_CAP as i64;
        reg.record_beat(row("new", Holder::Agent, t, t), t);
        assert_eq!(reg.len(), REGISTRY_CAP);
        let ids = reg.known_session_ids();
        assert!(!ids.contains("s0"), "oldest-touched row should be evicted");
        assert!(ids.contains("new"));
    }

    #[test]
    fn updating_an_existing_key_never_triggers_cap_eviction() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        for i in 0..REGISTRY_CAP {
            let t = now + i as i64;
            reg.record_beat(row(&format!("s{i}"), Holder::Agent, t, t), t);
        }
        assert_eq!(reg.len(), REGISTRY_CAP);
        // Re-beating an EXISTING session at full capacity must not evict
        // anything else.
        let t = now + REGISTRY_CAP as i64;
        reg.record_beat(row("s0", Holder::Human, t, t), t);
        assert_eq!(reg.len(), REGISTRY_CAP);
        assert!(reg.known_session_ids().contains("s0"));
    }

    #[test]
    fn known_session_ids_reflects_current_membership() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        reg.record_beat(row("a", Holder::Agent, now, now), now);
        reg.record_beat(row("b", Holder::Human, now, now), now);
        let ids = reg.known_session_ids();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains("a") && ids.contains("b"));
    }

    #[test]
    fn fresh_registry_has_no_touches() {
        assert!(LiveRegistry::new().touches_snapshot(1_000_000).is_empty());
    }

    #[test]
    fn touch_ring_carries_across_a_path_less_beat() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        reg.record_beat(
            with_touches(row("a", Holder::Agent, now, now), vec![touch("x.rs", now)]),
            now,
        );
        // A path-less beat (e.g. turn_end) must not clear the ring.
        let out = reg.record_beat(row("a", Holder::Human, now + 5, now + 5), now + 5);
        assert_eq!(out.row.touches.len(), 1);
        assert_eq!(rels(&reg, now + 5), vec!["x.rs"]);
    }

    fn asked(since_ms: i64, seen_ms: i64) -> Option<(BlockedRequest, Recorded)> {
        let request = serde_json::json!({"kind": "question"});
        let request = BlockedRequest::from_wire(&request).unwrap();
        Some((request, Recorded { since_ms, seen_ms }))
    }

    #[test]
    fn what_a_program_says_of_itself_is_taken_only_while_no_beat_told_of_it() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        let ms = now * 1000;
        reg.bind_attested("term0001", 7, "a", "claude", None, now)
            .unwrap();
        assert!(!reg.is_known("a"), "an attestation is a guess");
        assert_eq!(reg.snapshot(now)[0].2, Confidence::Presumed);

        let mut waits = row("a", Holder::Agent, now - 600, now);
        waits.pid = Some(7);
        let at = asked(ms - 600_000, ms);
        let out = reg.record_stand(waits.clone(), at.clone(), ms).unwrap();
        assert!(out.row.blocked);
        assert_eq!(out.row.blocked_since_unix, Some(now - 600));
        assert_eq!(out.row.term.as_deref(), Some("term0001"));
        assert_eq!(out.confidence, Confidence::Inferred, "as the list says");
        assert_eq!(out.previous_state, None, "the pages heard a guess");
        assert!(reg.is_known("a") && !reg.was_heard("a"));
        assert_eq!(reg.snapshot(now)[0].2, Confidence::Inferred);
        // The same again is no news.
        assert!(reg.record_stand(waits.clone(), at, ms).is_none());

        // It rests now.
        let mut rests = row("a", Holder::Human, now + 5, now + 5);
        rests.pid = Some(7);
        let out = reg.record_stand(rests, None, ms + 5_000).unwrap();
        assert!(!out.row.blocked);
        assert_eq!(out.state, LiveState::Waiting);

        // From the first beat on, only beats tell who holds it.
        reg.record_beat(row("a", Holder::Agent, now + 9, now + 9), now + 9);
        assert!(reg.was_heard("a"));
        assert_eq!(reg.snapshot(now + 9)[0].2, Confidence::Observed);
        let at = asked(ms, ms + 10_000);
        assert!(reg.record_stand(waits, at, ms + 10_000).is_none());

        // One that waits for longer than a silence counts is not brought back.
        let old = row("b", Holder::Agent, now - 9 * 3600, now);
        let at = asked(ms - 9 * 3_600_000, ms);
        assert!(reg.record_stand(old, at, ms).is_none());
        assert!(reg.row_of("b").is_none());
    }

    /// It waited for longer than a working turn may be silent.
    #[test]
    fn a_program_that_goes_on_after_a_long_wait_works() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        let ms = now * 1000;
        let since = now - 2 * 3600;
        let waits = row("a", Holder::Agent, since, now);
        let out = reg.record_stand(waits, asked(since * 1000, ms), ms);
        let (id, _) = out.unwrap().row.asks.recorded().unwrap();
        let which = AskWhich::Ids(vec![id]);
        let out = reg.close_questions("a", &which, ms + 5_000, ms + 5_100);
        assert_eq!(out.unwrap().confidence, Confidence::Inferred);
        let works = |at| reg.record_stand(row("a", Holder::Agent, at, at), None, at * 1000);
        assert_eq!(works(now + 5).unwrap().state, LiveState::Working);
        assert_eq!(reg.snapshot(now + 5)[0].1, LiveState::Working);
        assert!(works(now + 10).is_none(), "the same again is no news");
    }

    #[test]
    fn a_question_from_before_the_start_is_added_to_a_session_that_was_heard() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        let ms = now * 1000;
        reg.record_beat(row("a", Holder::Human, now, now), now);
        let (request, at) = asked(ms - 60_000, ms).unwrap();
        let out = reg
            .recall_question("a", request.clone(), at, ms + 100)
            .unwrap();
        assert!(out.row.blocked);
        assert_eq!(out.row.holder, Holder::Agent);
        // One question is not two.
        let again = reg.recall_question("a", request.clone(), at, ms + 200);
        assert!(again.is_none());
        // The program says that it is over: the turn stands as it stood.
        let (id, _) = out.row.asks.recorded().unwrap();
        let which = AskWhich::Ids(vec![id]);
        let out = reg
            .close_questions("a", &which, ms + 5_000, ms + 5_100)
            .unwrap();
        assert!(!out.row.blocked);
        assert_eq!(out.row.holder, Holder::Human);
        assert_eq!(out.row.last_activity_unix, now);
        // An end that was heard a moment ago is newer than a record.
        let mut asks = row("a", Holder::Agent, now + 6, now + 6);
        asks.blocked = true;
        reg.record_beat(asks, now + 6);
        reg.record_beat(row("a", Holder::Agent, now + 8, now + 8), now + 8);
        let behind = Recorded {
            since_ms: ms + 6_000,
            seen_ms: ms + 9_000,
        };
        let out = reg.recall_question("a", request, behind, ms + 9_100);
        assert!(out.is_none());
    }

    #[test]
    fn touch_dedupe_updates_the_instant_and_moves_to_the_back() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        reg.record_beat(
            with_touches(
                row("a", Holder::Agent, now, now),
                vec![touch("a.rs", now), touch("b.rs", now + 1)],
            ),
            now + 1,
        );
        reg.record_beat(
            with_touches(
                row("a", Holder::Agent, now + 9, now + 9),
                vec![touch("a.rs", now + 9)],
            ),
            now + 9,
        );
        let snap = reg.touches_snapshot(now + 9);
        let t = &snap[0].touches;
        assert_eq!(
            t.iter().map(|x| x.rel.as_str()).collect::<Vec<_>>(),
            vec!["b.rs", "a.rs"]
        );
        assert_eq!(t[1].at_unix, now + 9);
    }

    #[test]
    fn same_rel_in_two_worktrees_stays_two_touches() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        let mut wt = touch("a.rs", now);
        wt.worktree = Some("feat".to_string());
        reg.record_beat(
            with_touches(
                row("a", Holder::Agent, now, now),
                vec![touch("a.rs", now), wt],
            ),
            now,
        );
        let mut wt2 = touch("a.rs", now + 3);
        wt2.worktree = Some("feat".to_string());
        reg.record_beat(
            with_touches(row("a", Holder::Agent, now + 3, now + 3), vec![wt2]),
            now + 3,
        );
        let snap = reg.touches_snapshot(now + 3);
        let t = &snap[0].touches;
        assert_eq!(t.len(), 2, "main + worktree, the repeat deduped in place");
        assert_eq!(t[0].worktree, None);
        assert_eq!(t[1].worktree.as_deref(), Some("feat"));
        assert_eq!(t[1].at_unix, now + 3);
    }

    #[test]
    fn touch_ring_cap_evicts_the_oldest() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        let ts: Vec<Touch> = (0..TOUCH_RING_CAP + 2)
            .map(|i| touch(&format!("f{i}.rs"), now))
            .collect();
        reg.record_beat(with_touches(row("a", Holder::Agent, now, now), ts), now);
        let r = rels(&reg, now);
        assert_eq!(r.len(), TOUCH_RING_CAP);
        assert_eq!(r[0], "f2.rs");
        assert_eq!(r[TOUCH_RING_CAP - 1], format!("f{}.rs", TOUCH_RING_CAP + 1));
    }

    #[test]
    fn touches_older_than_3600s_are_pruned() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        reg.record_beat(
            with_touches(
                row("a", Holder::Agent, now, now),
                vec![touch("old.rs", now)],
            ),
            now,
        );
        let later = now + TOUCH_TTL_SECS + 1;
        // Read-side filter, before any further write.
        assert!(rels(&reg, later).is_empty());
        // Write-side prune: the next beat drops it from the stored ring.
        let out = reg.record_beat(row("a", Holder::Agent, later, later), later);
        assert!(out.row.touches.is_empty());
    }

    #[test]
    fn end_keeps_the_ring() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        reg.record_beat(
            with_touches(row("a", Holder::Agent, now, now), vec![touch("x.rs", now)]),
            now,
        );
        reg.record_beat(row("a", Holder::Ended, now + 2, now + 2), now + 2);
        let snap = reg.touches_snapshot(now + 2);
        assert_eq!(snap[0].state, LiveState::Finished);
        assert_eq!(rels(&reg, now + 2), vec!["x.rs"]);
    }

    #[test]
    fn ttl_and_lru_eviction_drop_the_ring() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        reg.record_beat(
            with_touches(
                row("stale", Holder::Agent, now, now),
                vec![touch("x.rs", now)],
            ),
            now,
        );
        let later = now + REGISTRY_TTL_SECS + 1;
        reg.record_beat(row("fresh", Holder::Agent, later, later), later);
        assert!(reg.touches_snapshot(later).is_empty());

        // LRU: fill to the cap with the first session holding a touch.
        let reg = LiveRegistry::new();
        reg.record_beat(
            with_touches(row("s0", Holder::Agent, now, now), vec![touch("x.rs", now)]),
            now,
        );
        for i in 1..REGISTRY_CAP {
            let t = now + i as i64;
            reg.record_beat(row(&format!("s{i}"), Holder::Agent, t, t), t);
        }
        let t = now + REGISTRY_CAP as i64;
        reg.record_beat(row("new", Holder::Agent, t, t), t);
        assert!(!reg.known_session_ids().contains("s0"));
        assert!(rels(&reg, t).is_empty());
    }

    #[test]
    fn a_non_human_row_never_stores_background() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        let a = reg.record_beat(with_bg(row("a", Holder::Agent, now, now), 2), now);
        assert_eq!(a.row.background, None);
        let e = reg.record_beat(with_bg(row("e", Holder::Ended, now, now), 2), now);
        assert_eq!(e.row.background, None);
        let h = reg.record_beat(with_bg(row("h", Holder::Human, now, now), 2), now);
        assert_eq!(h.row.background.map(|b| b.agent), Some(2));
        for (r, _, _) in reg.snapshot(now) {
            assert_eq!(r.background.is_some(), r.session_id == "h");
        }
    }

    #[test]
    fn a_beat_without_background_clears_the_stored_one() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        reg.record_beat(with_bg(row("a", Holder::Human, now, now), 1), now);
        // Another human-held beat without background: no carry-forward.
        let again = reg.record_beat(row("a", Holder::Human, now + 1, now + 1), now + 1);
        assert_eq!(again.row.background, None);
        assert_eq!(stored(&reg, now + 1).background, None);
    }

    // invariant:11 background counts never change the derived state
    #[test]
    fn background_never_changes_the_derived_state() {
        let with = LiveRegistry::new();
        let without = LiveRegistry::new();
        let t = 1_000_000;
        let seq: Vec<(Holder, i64)> = vec![
            (Holder::Agent, t),
            (Holder::Human, t + 10),
            (Holder::Human, t + 20),
            (Holder::Agent, t + 3000),
            (Holder::Human, t + 3010),
            (Holder::Ended, t + 3020),
        ];
        for (holder, at) in seq {
            let a = with.record_beat(with_bg(row("s", holder, at, at), 3), at);
            let b = without.record_beat(row("s", holder, at, at), at);
            assert_eq!(a.state, b.state);
            assert_eq!(a.confidence, b.confidence);
            assert_eq!(a.previous_state, b.previous_state);
            assert_eq!(a.previous_blocked, b.previous_blocked);
            // 100_000 s is past the cold horizon: Cold either way.
            for off in [5, 5000, 100_000] {
                assert_eq!(
                    with.snapshot(at + off)[0].1,
                    without.snapshot(at + off)[0].1
                );
                assert_eq!(
                    with.snapshot(at + off)[0].2,
                    without.snapshot(at + off)[0].2
                );
            }
        }
    }

    fn with_term(mut r: LiveRow, term: &str) -> LiveRow {
        r.term = Some(term.to_string());
        r
    }

    #[test]
    fn a_verified_claim_binds_and_session_for_term_returns_it() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        let out = reg.record_beat_term(
            with_term(row("main-1", Holder::Agent, now, now), "abc123"),
            now,
            BlockEffect::Clear,
            true,
        );
        assert_eq!(out.row.term.as_deref(), Some("abc123"));
        assert_eq!(out.row.term_bound_unix, Some(now));
        let (r, state, conf) = reg.session_for_term("abc123", now).unwrap();
        assert_eq!(r.session_id, "main-1");
        assert_eq!(state, LiveState::Working);
        assert_eq!(conf, Confidence::Observed);
        assert_eq!(
            reg.term_for_session("main-1", now).as_deref(),
            Some("abc123")
        );
    }

    #[test]
    fn a_silent_session_keeps_its_binding_for_dispatch_only_an_end_releases_it() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        reg.record_beat_term(
            with_term(row("quiet-1", Holder::Agent, now, now), "abc123"),
            now,
            BlockEffect::Clear,
            true,
        );
        let later = now + 9 * 3600;
        assert_eq!(
            reg.snapshot(later)[0].1,
            LiveState::PresumedEnded,
            "the premise: nine hours of silence derives presumed_ended"
        );
        assert_eq!(reg.term_for_session("quiet-1", later), None);
        assert_eq!(
            reg.bound_term_ignoring_silence("quiet-1").as_deref(),
            Some("abc123")
        );
        assert_eq!(reg.bound_term_ignoring_silence("other"), None);
        let of = |term: &str| reg.session_ignoring_silence(term);
        assert_eq!(of("abc123").as_deref(), Some("quiet-1"));
        assert_eq!(of("zzz999"), None);
        // An explicit end releases the terminal.
        reg.record_beat_term(
            with_term(row("quiet-1", Holder::Ended, later, later), "abc123"),
            later,
            BlockEffect::Clear,
            false,
        );
        assert_eq!(reg.bound_term_ignoring_silence("quiet-1"), None);
        assert_eq!(reg.session_ignoring_silence("abc123"), None);
    }

    /// Of the sessions that ran in one terminal, the one that has it now.
    #[test]
    fn a_terminal_has_the_session_that_came_last() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        for (i, sid) in ["first", "second"].into_iter().enumerate() {
            let at = now + i as i64 * 60;
            reg.record_beat_term(
                with_term(row(sid, Holder::Agent, at, at), "abc123"),
                at,
                BlockEffect::Clear,
                true,
            );
        }
        let has = reg.session_ignoring_silence("abc123");
        assert_eq!(has.as_deref(), Some("second"));
    }

    #[test]
    fn a_second_session_in_the_same_terminal_does_not_steal_on_prompt_or_tool() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        reg.record_beat_term(
            with_term(row("main-1", Holder::Agent, now, now), "abc123"),
            now,
            BlockEffect::Clear,
            true,
        );
        for ev_holder in [Holder::Agent, Holder::Human] {
            let out = reg.record_beat_term(
                with_term(row("sub-1", ev_holder, now + 1, now + 1), "abc123"),
                now + 1,
                BlockEffect::Clear,
                false,
            );
            assert_eq!(out.row.term, None, "prompt/tool beat must not steal");
            assert_eq!(out.row.term_bound_unix, None);
        }
        assert_eq!(
            reg.session_for_term("abc123", now + 1)
                .unwrap()
                .0
                .session_id,
            "main-1"
        );
        assert_eq!(reg.term_for_session("sub-1", now + 1), None);
    }

    #[test]
    fn a_start_beat_rebinds_the_terminal_to_the_new_session() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        reg.record_beat_term(
            with_term(row("main-1", Holder::Agent, now, now), "abc123"),
            now,
            BlockEffect::Clear,
            true,
        );
        let out = reg.record_beat_term(
            with_term(row("main-2", Holder::Agent, now + 5, now + 5), "abc123"),
            now + 5,
            BlockEffect::Clear,
            true,
        );
        assert_eq!(out.row.term.as_deref(), Some("abc123"));
        assert_eq!(out.row.term_bound_unix, Some(now + 5));
        let (r, _, _) = reg.session_for_term("abc123", now + 6).unwrap();
        assert_eq!(r.session_id, "main-2");
    }

    #[test]
    fn an_ended_or_presumed_ended_holder_releases_the_terminal() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        reg.record_beat_term(
            with_term(row("main-1", Holder::Agent, now, now), "abc123"),
            now,
            BlockEffect::Clear,
            true,
        );
        // ended: the next session in the same terminal binds late.
        let end = reg.record_beat_term(
            with_term(row("main-1", Holder::Ended, now + 10, now + 10), "abc123"),
            now + 10,
            BlockEffect::Clear,
            false,
        );
        assert_eq!(end.row.term.as_deref(), Some("abc123"));
        assert_eq!(end.row.term_bound_unix, Some(now));
        assert!(reg.session_for_term("abc123", now + 10).is_none());
        let out = reg.record_beat_term(
            with_term(row("main-2", Holder::Agent, now + 11, now + 11), "abc123"),
            now + 11,
            BlockEffect::Clear,
            false,
        );
        assert_eq!(out.row.term.as_deref(), Some("abc123"));
        // presumed-ended: an ancient Agent row no longer holds.
        let reg2 = LiveRegistry::new();
        reg2.record_beat_term(
            with_term(row("old", Holder::Agent, now, now), "abc123"),
            now,
            BlockEffect::Clear,
            true,
        );
        let far = now + 30 * 24 * 3600;
        assert!(reg2.session_for_term("abc123", far).is_none());
        let late = reg2.record_beat_term(
            with_term(row("new", Holder::Agent, far, far), "abc123"),
            far,
            BlockEffect::Clear,
            false,
        );
        assert_eq!(late.row.term.as_deref(), Some("abc123"));
    }

    #[test]
    fn term_never_changes_the_derived_state() {
        let with = LiveRegistry::new();
        let without = LiveRegistry::new();
        let t = 1_000_000;
        let seq: Vec<(Holder, i64)> = vec![
            (Holder::Agent, t),
            (Holder::Human, t + 10),
            (Holder::Human, t + 20),
            (Holder::Agent, t + 3000),
            (Holder::Human, t + 3010),
            (Holder::Ended, t + 3020),
        ];
        for (holder, at) in seq {
            let a = with.record_beat_term(
                with_term(row("s", holder, at, at), "abc123"),
                at,
                BlockEffect::Clear,
                false,
            );
            let b = without.record_beat(row("s", holder, at, at), at);
            assert_eq!(a.state, b.state);
            assert_eq!(a.confidence, b.confidence);
            assert_eq!(a.previous_state, b.previous_state);
            assert_eq!(a.previous_blocked, b.previous_blocked);
            for off in [5, 5000, 100_000] {
                assert_eq!(
                    with.snapshot(at + off)[0].1,
                    without.snapshot(at + off)[0].1
                );
                assert_eq!(
                    with.snapshot(at + off)[0].2,
                    without.snapshot(at + off)[0].2
                );
            }
        }
    }

    #[test]
    fn a_row_without_a_term_is_byte_identical_to_today() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        let out = reg.record_beat(row("plain", Holder::Agent, now, now), now);
        assert_eq!(out.row.term, None);
        assert_eq!(out.row.term_bound_unix, None);
        assert!(reg.session_for_term("abc123", now).is_none());
        assert_eq!(reg.term_for_session("plain", now), None);
    }

    fn st(model: Option<&str>, pct: Option<u8>) -> LiveStatusInfo {
        LiveStatusInfo {
            model: model.map(str::to_string),
            context_pct: pct,
            ..Default::default()
        }
    }

    #[test]
    fn status_beat_never_changes_the_derived_state_or_lease() {
        let with = LiveRegistry::new();
        let without = LiveRegistry::new();
        let t = 1_000_000;
        let seq: Vec<(Holder, i64)> = vec![
            (Holder::Agent, t),
            (Holder::Human, t + 10),
            (Holder::Agent, t + 3000),
            (Holder::Human, t + 3010),
            (Holder::Ended, t + 3020),
        ];
        for (n, (holder, at)) in seq.into_iter().enumerate() {
            let a = with.record_beat(row("s", holder, at, at), at);
            let b = without.record_beat(row("s", holder, at, at), at);
            assert_eq!(a.state, b.state);
            assert_eq!(a.confidence, b.confidence);
            assert_eq!(a.previous_state, b.previous_state);
            with.record_status("s", "claude", st(Some("m"), Some(n as u8)));
            for off in [5, 5000, 100_000] {
                let (wr, ws, wc) = with.snapshot(at + off).remove(0);
                let (br, bs, bc) = without.snapshot(at + off).remove(0);
                assert_eq!((ws, wc), (bs, bc));
                assert_eq!(wr.last_activity_unix, br.last_activity_unix);
                assert_eq!(wr.lease_secs, br.lease_secs);
                assert_eq!(wr.touched_unix, br.touched_unix);
                assert_eq!(wr.holder, br.holder);
            }
        }
    }

    #[test]
    fn status_for_unknown_session_creates_no_row() {
        let reg = LiveRegistry::new();
        let o = reg.record_status("ghost", "claude", st(Some("m"), None));
        assert_eq!(
            o,
            StatusOutcome {
                applied: false,
                changed: false
            }
        );
        assert_eq!(reg.len(), 0);
    }

    #[test]
    fn status_with_wrong_harness_is_not_applied() {
        let reg = LiveRegistry::new();
        reg.record_beat(row("a", Holder::Agent, 100, 100), 100);
        let o = reg.record_status("a", "codex", st(Some("m"), None));
        assert!(!o.applied && !o.changed);
        assert!(stored(&reg, 100).status.is_none());
    }

    #[test]
    fn status_merges_per_field_and_reports_changed() {
        let reg = LiveRegistry::new();
        reg.record_beat(row("a", Holder::Agent, 100, 100), 100);
        let o = reg.record_status("a", "claude", st(Some("m1"), Some(10)));
        assert!(o.applied && o.changed);
        let o = reg.record_status("a", "claude", st(Some("m1"), Some(10)));
        assert!(o.applied && !o.changed);
        let o = reg.record_status("a", "claude", st(None, Some(20)));
        assert!(o.applied && o.changed);
        let s = stored(&reg, 100).status.unwrap();
        assert_eq!(s.model.as_deref(), Some("m1"));
        assert_eq!(s.context_pct, Some(20));
    }

    #[test]
    fn capture_note_merges_and_an_ok_clears_a_refusal() {
        use kb_core::sessions::live::{CaptureNote, CaptureReason, CaptureState};
        let reg = LiveRegistry::new();
        reg.record_beat(row("a", Holder::Agent, 100, 100), 100);
        let note = |state, reason| LiveStatusInfo {
            capture: Some(CaptureNote {
                state,
                reason,
                bytes: None,
                at: None,
            }),
            ..Default::default()
        };
        reg.record_status("a", "claude", st(Some("m"), Some(5)));
        let o = reg.record_status(
            "a",
            "claude",
            note(CaptureState::Refused, Some(CaptureReason::OverCap)),
        );
        assert!(o.applied && o.changed);
        let s = stored(&reg, 100).status.unwrap();
        assert_eq!(s.capture.unwrap().state, CaptureState::Refused);
        // the other fields are untouched by the capture-only status
        assert_eq!(s.model.as_deref(), Some("m"));
        // an ordinary status without a capture note keeps the refusal
        reg.record_status("a", "claude", st(None, Some(9)));
        assert_eq!(
            stored(&reg, 100).status.unwrap().capture.unwrap().state,
            CaptureState::Refused
        );
        // ok clears it (stored, not dropped)
        let o = reg.record_status("a", "claude", note(CaptureState::Ok, None));
        assert!(o.changed);
        assert_eq!(
            stored(&reg, 100).status.unwrap().capture.unwrap().state,
            CaptureState::Ok
        );
    }

    #[test]
    fn a_save_note_stays_until_saved_clears_it_and_reports_only_changes() {
        use kb_core::sessions::live::{SaveNote, SaveState};
        let reg = LiveRegistry::new();
        reg.record_beat(row("a", Holder::Agent, 100, 100), 100);
        let note = |state, copy| LiveStatusInfo {
            save: Some(SaveNote {
                state,
                since: None,
                copy,
            }),
            ..Default::default()
        };
        let behind = note(SaveState::Behind, true);
        assert!(reg.record_status("a", "claude", behind.clone()).changed);
        // the producer repeats it every turn: no change, so no event
        assert!(!reg.record_status("a", "claude", behind.clone()).changed);
        // neither an ordinary status nor a beat clears it
        reg.record_status("a", "claude", st(Some("m"), None));
        reg.record_beat(row("a", Holder::Human, 110, 110), 110);
        assert_eq!(stored(&reg, 110).status.unwrap().save, behind.save);
        let o = reg.record_status("a", "claude", note(SaveState::Saved, false));
        assert!(o.changed);
        let s = stored(&reg, 110).status.unwrap();
        assert_eq!(s.save.unwrap().state, SaveState::Saved);
        assert_eq!(s.model.as_deref(), Some("m"));
    }

    #[test]
    fn status_survives_ordinary_beats_and_clears_on_end() {
        let reg = LiveRegistry::new();
        reg.record_beat(row("a", Holder::Agent, 100, 100), 100);
        reg.record_status("a", "claude", st(Some("m"), Some(5)));
        reg.record_beat(row("a", Holder::Human, 110, 110), 110);
        reg.record_beat(row("a", Holder::Agent, 120, 120), 120);
        assert_eq!(stored(&reg, 120).status, Some(st(Some("m"), Some(5))));
        reg.record_beat(row("a", Holder::Ended, 130, 130), 130);
        assert!(stored(&reg, 130).status.is_none());
    }

    #[test]
    fn status_after_end_is_not_applied() {
        let reg = LiveRegistry::new();
        reg.record_beat(row("a", Holder::Agent, 100, 100), 100);
        assert!(
            reg.record_status("a", "claude", st(Some("m"), Some(5)))
                .applied
        );
        reg.record_beat(row("a", Holder::Ended, 130, 130), 130);
        let before = reg.snapshot(130);
        let out = reg.record_status("a", "claude", st(Some("late"), Some(9)));
        assert!(!out.applied && !out.changed);
        assert!(stored(&reg, 130).status.is_none());
        let after = reg.snapshot(130);
        assert_eq!(before.len(), after.len());
        assert_eq!(before[0].1, after[0].1);
        // a later start accepts status again
        reg.record_beat(row("a", Holder::Agent, 140, 140), 140);
        assert!(
            reg.record_status("a", "claude", st(Some("m2"), None))
                .applied
        );
    }

    #[test]
    fn status_is_not_a_record_beat_input() {
        let reg = LiveRegistry::new();
        let mut r = row("a", Holder::Agent, 100, 100);
        r.status = Some(st(Some("smuggled"), None));
        let out = reg.record_beat(r, 100);
        assert!(out.row.status.is_none());
        assert!(stored(&reg, 100).status.is_none());
    }
    fn req(kind: RequestKind, q: &str) -> BlockedRequest {
        BlockedRequest {
            kind,
            tool: Some("AskUserQuestion".to_string()),
            asked_by: None,
            summary: None,
            question: Some(q.to_string()),
            options: Some(vec!["pg".to_string(), "sqlite".to_string()]),
            summary_redacted: false,
        }
    }

    fn blocked_with(sid: &str, at: i64, r: Option<BlockedRequest>) -> LiveRow {
        let mut row = blocked_row(sid, at);
        row.request = r;
        row
    }

    #[test]
    fn set_with_a_request_stores_it_and_keep_carries_it() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        let out = reg.record_beat_effect(
            blocked_with("a", now, Some(req(RequestKind::Question, "Which db?"))),
            now,
            BlockEffect::Set,
        );
        assert_eq!(out.previous_request_fp, None);
        assert_eq!(
            stored(&reg, now).request,
            Some(req(RequestKind::Question, "Which db?"))
        );
        reg.record_beat_effect(
            row("a", Holder::Agent, now + 5, now + 5),
            now + 5,
            BlockEffect::Keep,
        );
        assert_eq!(
            stored(&reg, now + 5).request,
            Some(req(RequestKind::Question, "Which db?"))
        );
    }

    #[test]
    fn set_without_request_keeps_old_request_when_blocked() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        let r = req(RequestKind::Question, "Which db?");
        reg.record_beat_effect(
            blocked_with("a", now, Some(r.clone())),
            now,
            BlockEffect::Set,
        );
        // the generic Notification beat arrives second and carries no request
        let out =
            reg.record_beat_effect(blocked_with("a", now + 1, None), now + 1, BlockEffect::Set);
        assert_eq!(out.row.request, Some(r.clone()));
        assert_eq!(out.previous_request_fp, Some(r.fingerprint()));
        assert_eq!(stored(&reg, now + 1).request, Some(r));
        // a NEW request on a later blocked beat replaces it
        let n = req(RequestKind::Plan, "Proceed?");
        reg.record_beat_effect(
            blocked_with("a", now + 2, Some(n.clone())),
            now + 2,
            BlockEffect::Set,
        );
        assert_eq!(stored(&reg, now + 2).request, Some(n));
    }

    #[test]
    fn set_without_request_on_an_unblocked_row_stays_requestless() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        reg.record_beat_effect(row("a", Holder::Agent, now, now), now, BlockEffect::Clear);
        reg.record_beat_effect(blocked_with("a", now + 1, None), now + 1, BlockEffect::Set);
        assert_eq!(stored(&reg, now + 1).request, None);
    }

    #[test]
    fn request_clears_on_unblock_end_and_any_non_blocked_event() {
        let r = req(RequestKind::Permission, "x");
        for holder in [Holder::Agent, Holder::Human, Holder::Ended] {
            let reg = LiveRegistry::new();
            let now = 1_000_000;
            reg.record_beat_effect(
                blocked_with("a", now, Some(r.clone())),
                now,
                BlockEffect::Set,
            );
            // a request smuggled onto a clearing beat is dropped too
            let mut next = row("a", holder, now + 1, now + 1);
            next.request = Some(r.clone());
            let out = reg.record_beat_effect(next, now + 1, BlockEffect::Clear);
            assert_eq!(out.row.request, None, "{holder:?}");
            assert_eq!(stored(&reg, now + 1).request, None, "{holder:?}");
        }
        // Keep on a row that is NOT blocked drops a smuggled request as well
        let reg = LiveRegistry::new();
        let mut next = row("b", Holder::Agent, 10, 10);
        next.request = Some(r);
        reg.record_beat_effect(next, 10, BlockEffect::Keep);
        assert_eq!(stored(&reg, 10).request, None);
    }

    #[test]
    fn first_prompt_carries_once_and_clears_on_end() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        let mut p = row("a", Holder::Agent, now, now);
        p.first_prompt = Some("fix the login redirect".to_string());
        reg.record_beat(p, now);
        // later beats without one keep it
        reg.record_beat(row("a", Holder::Agent, now + 1, now + 1), now + 1);
        assert_eq!(
            stored(&reg, now + 1).first_prompt.as_deref(),
            Some("fix the login redirect")
        );
        // first non-empty wins: a later beat's hint never replaces it
        let mut p2 = row("a", Holder::Human, now + 2, now + 2);
        p2.first_prompt = Some("something else".to_string());
        reg.record_beat(p2, now + 2);
        assert_eq!(
            stored(&reg, now + 2).first_prompt.as_deref(),
            Some("fix the login redirect")
        );
        // end clears; a later start can set a fresh one
        reg.record_beat(row("a", Holder::Ended, now + 3, now + 3), now + 3);
        assert_eq!(stored(&reg, now + 3).first_prompt, None);
        let mut p3 = row("a", Holder::Agent, now + 4, now + 4);
        p3.first_prompt = Some("new run".to_string());
        reg.record_beat(p3, now + 4);
        assert_eq!(
            stored(&reg, now + 4).first_prompt.as_deref(),
            Some("new run")
        );
    }

    #[test]
    fn native_title_survives_a_beat_that_omits_it_and_a_new_one_replaces_it() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        let mut a = row("a", Holder::Agent, now, now);
        a.title = Some("refactor auth".to_string());
        reg.record_beat(a, now);
        reg.record_beat(row("a", Holder::Human, now + 1, now + 1), now + 1);
        assert_eq!(
            stored(&reg, now + 1).title.as_deref(),
            Some("refactor auth")
        );
        let mut b = row("a", Holder::Agent, now + 2, now + 2);
        b.title = Some("auth, take two".to_string());
        reg.record_beat(b, now + 2);
        assert_eq!(
            stored(&reg, now + 2).title.as_deref(),
            Some("auth, take two")
        );
        let mut blank = row("a", Holder::Agent, now + 3, now + 3);
        blank.title = Some("  ".to_string());
        reg.record_beat(blank, now + 3);
        assert_eq!(
            stored(&reg, now + 3).title.as_deref(),
            Some("auth, take two")
        );
    }

    #[test]
    fn status_beat_title_sets_the_native_title_without_touching_the_row() {
        let reg = LiveRegistry::new();
        let now = 1_000_000;
        // no row: nothing is created
        let none = reg.record_status_with_title("ghost", "claude", None, Some("t".to_string()));
        assert_eq!((none.applied, none.changed), (false, false));
        assert_eq!(reg.len(), 0);
        reg.record_beat(row("a", Holder::Human, now, now), now);
        let before = stored(&reg, now);
        // wrong harness refused
        let wrong = reg.record_status_with_title("a", "codex", None, Some("t".to_string()));
        assert_eq!((wrong.applied, wrong.changed), (false, false));
        let o = reg.record_status_with_title("a", "claude", None, Some("my session".to_string()));
        assert_eq!((o.applied, o.changed), (true, true));
        let after = stored(&reg, now);
        assert_eq!(after.title.as_deref(), Some("my session"));
        assert_eq!(
            after.status, None,
            "a title-only status beat stores no status"
        );
        assert_eq!(
            (
                after.holder,
                after.last_activity_unix,
                after.lease_secs,
                after.touched_unix
            ),
            (
                before.holder,
                before.last_activity_unix,
                before.lease_secs,
                before.touched_unix
            )
        );
        // an identical title is not a change; a different one is
        let same =
            reg.record_status_with_title("a", "claude", None, Some("my session".to_string()));
        assert_eq!((same.applied, same.changed), (true, false));
        let diff = reg.record_status_with_title("a", "claude", None, Some("renamed".to_string()));
        assert!(diff.changed);
        // title + status together merge both
        let both = reg.record_status_with_title(
            "a",
            "claude",
            Some(st(Some("m"), Some(5))),
            Some("renamed".to_string()),
        );
        assert!(both.changed);
        assert_eq!(stored(&reg, now).title.as_deref(), Some("renamed"));
        assert!(stored(&reg, now).status.is_some());
    }

    #[test]
    fn request_first_prompt_and_title_never_change_the_derived_state() {
        let with = LiveRegistry::new();
        let without = LiveRegistry::new();
        let t = 1_000_000;
        let seq: Vec<(Holder, i64, bool)> = vec![
            (Holder::Agent, t, false),
            (Holder::Agent, t + 10, true),
            (Holder::Human, t + 20, false),
            (Holder::Agent, t + 3000, true),
            (Holder::Ended, t + 3020, false),
        ];
        for (holder, at, blocked) in seq {
            let mut a = row("s", holder, at, at);
            a.title = Some("a name".to_string());
            a.first_prompt = Some("a prompt".to_string());
            if blocked {
                a.blocked = true;
                a.request = Some(req(RequestKind::Question, "q"));
            }
            let mut b = row("s", holder, at, at);
            b.blocked = blocked;
            let effect = if blocked {
                BlockEffect::Set
            } else {
                BlockEffect::Clear
            };
            let ra = with.record_beat_effect(a, at, effect);
            let rb = without.record_beat_effect(b, at, effect);
            assert_eq!((ra.state, ra.confidence), (rb.state, rb.confidence));
            for off in [5, 5000, 100_000] {
                let (_, ws, wc) = with.snapshot(at + off).remove(0);
                let (_, bs, bc) = without.snapshot(at + off).remove(0);
                assert_eq!((ws, wc), (bs, bc));
            }
        }
    }

    fn told(text: &str, at_unix: i64) -> ToldLine {
        ToldLine {
            text: text.to_string(),
            at_unix,
        }
    }

    #[test]
    fn what_a_session_told_outlives_every_beat_but_the_end() {
        let reg = LiveRegistry::new();
        let t = 1_000_000;
        assert!(!reg.tell("s", told("nobody", t)), "no row is made for it");
        assert_eq!(reg.len(), 0);
        reg.record_beat(row("s", Holder::Agent, t, t), t);
        assert!(reg.tell("s", told("It is live", t + 1)));
        for (holder, effect) in [
            (Holder::Agent, BlockEffect::Set),
            (Holder::Agent, BlockEffect::Keep),
            (Holder::Human, BlockEffect::Clear),
            (Holder::Agent, BlockEffect::Clear),
        ] {
            // A beat brings none of its own.
            let mut beat = row("s", holder, t + 2, t + 2);
            beat.told = Some(told("from a beat", t + 2));
            let out = reg.record_beat_effect(beat, t + 2, effect);
            assert_eq!(out.row.told, Some(told("It is live", t + 1)));
        }
        assert!(reg.tell("s", told("The build is there", t + 3)));
        let kept = stored(&reg, t + 3).told;
        assert_eq!(kept, Some(told("The build is there", t + 3)));

        reg.record_beat(row("s", Holder::Ended, t + 4, t + 4), t + 4);
        assert_eq!(stored(&reg, t + 4).told, None);
        assert!(!reg.tell("s", told("too late", t + 5)));
        reg.record_beat(row("s", Holder::Agent, t + 6, t + 6), t + 6);
        assert_eq!(stored(&reg, t + 6).told, None, "the next life has none");
    }

    // invariant:11 what an agent told never changes the derived state
    #[test]
    fn what_a_session_told_never_changes_the_derived_state() {
        let with = LiveRegistry::new();
        let without = LiveRegistry::new();
        let t = 1_000_000;
        for (holder, at) in [
            (Holder::Agent, t),
            (Holder::Human, t + 20),
            (Holder::Agent, t + 3000),
            (Holder::Ended, t + 3020),
        ] {
            let a = with.record_beat(row("s", holder, at, at), at);
            let b = without.record_beat(row("s", holder, at, at), at);
            assert_eq!((a.state, a.confidence), (b.state, b.confidence));
            with.tell("s", told("It is live", at + 1));
            for off in [5, 5000, 100_000] {
                let (ra, sa, ca) = with.snapshot(at + off).remove(0);
                let (rb, sb, cb) = without.snapshot(at + off).remove(0);
                assert_eq!((sa, ca), (sb, cb));
                assert_eq!(ra.last_activity_unix, rb.last_activity_unix);
                assert_eq!(ra.touched_unix, rb.touched_unix);
            }
        }
    }

    // ---- DISPBIND: the remembered claim -------------------------------

    fn dir_with(entries: &[(&str, i64)]) -> crate::terminal::binding::TermDirectory {
        let d = crate::terminal::binding::TermDirectory::new();
        d.replace(entries.iter().map(|(i, p)| (i.to_string(), *p)), 1);
        d
    }

    fn unbound(sid: &str, now: i64) -> LiveRegistry {
        let reg = LiveRegistry::new();
        reg.record_beat(row(sid, Holder::Agent, now, now), now);
        reg
    }

    #[test]
    fn a_remembered_claim_binds_after_the_list_knows_the_term() {
        let reg = unbound("s1", 100);
        reg.remember_claim("s1", "term0001", 42, true, 100);
        // The directory does not know the term yet: nothing binds, the claim stays.
        assert!(reg.reevaluate_claims(&dir_with(&[]), 101).is_empty());
        assert_eq!(reg.term_for_session("s1", 101), None);
        let bound = reg.reevaluate_claims(&dir_with(&[("term0001", 42)]), 102);
        assert_eq!(bound, vec!["s1".to_string()]);
        assert_eq!(reg.term_for_session("s1", 102).as_deref(), Some("term0001"));
        // Consumed: a second pass binds nothing more.
        assert!(reg
            .reevaluate_claims(&dir_with(&[("term0001", 42)]), 103)
            .is_empty());
    }

    #[test]
    fn a_wrong_pid_expired_or_ended_claim_never_binds() {
        let reg = unbound("s1", 100);
        reg.remember_claim("s1", "term0001", 43, true, 100);
        assert!(reg
            .reevaluate_claims(&dir_with(&[("term0001", 42)]), 101)
            .is_empty());
        // The mismatching claim was dropped, not retried against a fixed list.
        assert!(reg
            .reevaluate_claims(&dir_with(&[("term0001", 43)]), 102)
            .is_empty());
        assert_eq!(reg.term_for_session("s1", 102), None);

        let reg = unbound("s2", 100);
        reg.remember_claim("s2", "term0002", 7, true, 100);
        let late = 100 + CLAIM_MEMORY_SECS;
        assert!(reg
            .reevaluate_claims(&dir_with(&[("term0002", 7)]), late)
            .is_empty());

        let reg = LiveRegistry::new();
        reg.record_beat(row("s3", Holder::Ended, 100, 100), 100);
        reg.remember_claim("s3", "term0003", 7, true, 100);
        assert!(reg
            .reevaluate_claims(&dir_with(&[("term0003", 7)]), 101)
            .is_empty());
    }

    #[test]
    fn the_claim_memory_is_capped_and_a_non_start_claim_yields_to_a_holder() {
        let reg = LiveRegistry::new();
        for n in 0..(CLAIM_MEMORY_CAP + 6) {
            reg.remember_claim(&format!("s{n}"), "term0001", 5, true, 100 + n as i64 / 4);
        }
        assert_eq!(reg.claims.lock().unwrap().len(), CLAIM_MEMORY_CAP);
        assert!(
            reg.claims
                .lock()
                .unwrap()
                .contains_key(&format!("s{}", CLAIM_MEMORY_CAP + 5)),
            "the newest claim is kept at the cap"
        );

        // A non-start claim does not take a terminal another session holds.
        let reg = LiveRegistry::new();
        let mut holder = row("holder", Holder::Agent, 100, 100);
        holder.term = Some("term0001".into());
        let dir = dir_with(&[("term0001", 5)]);
        reg.record_beat_term(holder, 100, BlockEffect::Clear, true);
        reg.record_beat(row("late", Holder::Agent, 100, 100), 100);
        reg.remember_claim("late", "term0001", 5, false, 100);
        assert!(reg.reevaluate_claims(&dir, 101).is_empty());
        assert_eq!(reg.term_for_session("late", 101), None);
        // A start claim takes it.
        reg.remember_claim("late", "term0001", 5, true, 101);
        assert_eq!(reg.reevaluate_claims(&dir, 102), vec!["late".to_string()]);
    }

    #[test]
    fn a_later_non_start_beat_keeps_the_start_claim_and_the_beat_time() {
        let reg = unbound("s1", 100);
        reg.remember_claim("s1", "term0001", 5, true, 100);
        reg.remember_claim("s1", "term0001", 5, false, 103);
        let c = reg.claims.lock().unwrap().get("s1").cloned().unwrap();
        assert!(c.is_start, "a prompt beat must not downgrade the start");
        assert_eq!(c.bind_at, 100);
        drop(c);
        let bound = reg.reevaluate_claims(&dir_with(&[("term0001", 5)]), 110);
        assert_eq!(bound, vec!["s1".to_string()]);
        let g = reg.inner.lock().unwrap();
        assert_eq!(g.get("s1").unwrap().term_bound_unix, Some(100));
    }

    #[test]
    fn two_start_claims_bind_by_beat_time_not_by_the_pass() {
        let reg = LiveRegistry::new();
        reg.record_beat(row("a", Holder::Agent, 100, 100), 100);
        reg.record_beat(row("b", Holder::Agent, 100, 100), 100);
        reg.remember_claim("a", "term0001", 5, true, 100);
        reg.remember_claim("b", "term0001", 5, true, 102);
        reg.reevaluate_claims(&dir_with(&[("term0001", 5)]), 105);
        let g = reg.inner.lock().unwrap();
        assert_eq!(g.get("a").unwrap().term_bound_unix, Some(100));
        assert_eq!(g.get("b").unwrap().term_bound_unix, Some(102));
    }

    #[test]
    fn a_malformed_list_neither_wipes_the_directory_nor_evaluates_a_claim() {
        use crate::terminal::dir_refresh::apply_list_data;
        use serde_json::json;
        let dir = dir_with(&[("term0001", 5)]);
        let reg = unbound("s1", 100);
        reg.remember_claim("s1", "term0001", 5, true, 100);
        assert!(!apply_list_data(&dir, &reg, &json!({"nope": 1}), 101));
        assert!(!apply_list_data(&dir, &reg, &json!("garbage"), 101));
        assert_eq!(dir.pane_pid("term0001"), Some(5), "the map survives");
        assert_eq!(reg.term_for_session("s1", 101), None, "claim untouched");
        // A parseable list replaces the map and then binds the claim.
        assert!(apply_list_data(
            &dir,
            &reg,
            &json!([{"id": "term0001", "pane_pid": 5}]),
            102
        ));
        assert_eq!(reg.term_for_session("s1", 102).as_deref(), Some("term0001"));
    }
    // ---- DISPBIND2

    fn with_pid(mut r: LiveRow, pid: i64) -> LiveRow {
        r.pid = Some(pid);
        r
    }

    /// A session bound by a verified start beat from pid 42.
    fn bound_session(reg: &LiveRegistry, sid: &str, now: i64) {
        reg.record_beat_claimed(
            with_term(with_pid(row(sid, Holder::Agent, now, now), 42), "term0001"),
            now,
            BlockEffect::Clear,
            true,
            Some("term0001"),
        );
        assert_eq!(reg.term_for_session(sid, now).as_deref(), Some("term0001"));
    }

    // ---- a terminal that ended ends its session

    #[test]
    fn end_for_term_leaves_exactly_the_row_an_end_beat_leaves() {
        // Everything a live row can hold: a prompt, a status, a tool, a hint.
        let full = || {
            let reg = LiveRegistry::new();
            let mut r = with_term(with_pid(blocked_row("s1", 100), 42), "term0001");
            r.title = Some("native".into());
            r.first_prompt = Some("hint".into());
            r.touches = vec![touch("a.rs", 100)].into();
            r.tool_update = ToolUpdate::Started(lt("Bash", 100));
            reg.record_beat_term(r, 100, BlockEffect::Set, true);
            let status = LiveStatusInfo {
                branch: Some("main".into()),
                ..Default::default()
            };
            assert!(reg.record_status("s1", "claude", status).applied);
            assert!(reg.tell("s1", told("It is live", 101)));
            reg
        };
        let by_beat = full();
        let mut end = with_term(with_pid(row("s1", Holder::Ended, 130, 130), 42), "term0001");
        end.tool_update = ToolUpdate::Clear { at_unix: 130 };
        by_beat.record_beat_term(end, 130, BlockEffect::Clear, false);

        let by_term = full();
        let out = by_term.end_for_term("term0001", 130);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].state, LiveState::Finished);
        assert_eq!(out[0].previous_state, Some(LiveState::Working));
        assert_eq!(out[0].previous_blocked, Some(true));
        assert_eq!(
            format!("{:?}", stored(&by_term, 130)),
            format!("{:?}", stored(&by_beat, 130))
        );
        assert!(by_term.bound_terms().is_empty());
        // Ended once: nothing is left to announce.
        assert!(by_term.end_for_term("term0001", 131).is_empty());
    }

    #[test]
    fn end_for_term_spares_a_session_resumed_elsewhere_and_an_unbound_one() {
        let reg = LiveRegistry::new();
        // Resumed in another terminal.
        bound_session(&reg, "moved", 100);
        reg.record_beat_term(
            with_term(
                with_pid(row("moved", Holder::Agent, 110, 110), 43),
                "term0002",
            ),
            110,
            BlockEffect::Clear,
            true,
        );
        // Resumed outside kb-term: another pid, no claim.
        bound_session(&reg, "outside", 111);
        reg.record_beat_claimed(
            with_pid(row("outside", Holder::Agent, 112, 112), 99),
            112,
            BlockEffect::Clear,
            true,
            None,
        );
        // Never bound, whatever pid it has.
        reg.record_beat(with_pid(row("loose", Holder::Agent, 112, 112), 42), 112);
        assert!(reg.end_for_term("term0001", 120).is_empty());
        assert!(reg
            .snapshot(120)
            .iter()
            .all(|(_, state, _)| *state == LiveState::Working));
        assert_eq!(reg.bound_terms(), vec![("term0002".to_string(), 110)]);
    }

    #[test]
    fn end_for_term_ends_a_row_a_later_start_took_the_terminal_from() {
        // Both rows were beaten by the one process of that pane.
        let reg = LiveRegistry::new();
        bound_session(&reg, "first", 100);
        bound_session(&reg, "second", 110);
        assert_eq!(reg.end_for_term("term0001", 120).len(), 2);
        assert!(reg.session_for_term("term0001", 121).is_none());
    }

    #[test]
    fn a_later_beat_makes_an_ended_by_terminal_row_live_again() {
        let reg = LiveRegistry::new();
        bound_session(&reg, "s1", 100);
        reg.end_for_term("term0001", 110);
        let out = reg.record_beat(with_pid(row("s1", Holder::Agent, 120, 120), 99), 120);
        assert_eq!(out.previous_state, Some(LiveState::Finished));
        assert_eq!(out.state, LiveState::Working);
        assert_eq!(out.row.term, None, "the ended terminal does not come back");
        assert!(reg.end_for_term("term0001", 121).is_empty());
    }

    #[test]
    fn only_a_silent_turn_in_a_bound_terminal_is_worth_asking_about() {
        let reg = LiveRegistry::new();
        bound_session(&reg, "s1", 1_000);
        let quiet = |reg: &LiveRegistry, now: i64| {
            let (r, state, _) = reg.snapshot(now).remove(0);
            quiet_turn_in_terminal(&r, state, now)
        };
        assert!(!quiet(&reg, 1_299));
        assert!(quiet(&reg, 1_300));
        // Presumed ended already: it asks for nothing.
        assert!(!quiet(&reg, 1_000 + 9 * 3600));
        // Idle at its prompt, or not in a terminal.
        let idle = LiveRegistry::new();
        idle.record_beat_term(
            with_term(row("s1", Holder::Human, 1_000, 1_000), "term0001"),
            1_000,
            BlockEffect::Clear,
            true,
        );
        assert!(!quiet(&idle, 1_300));
        assert!(!quiet(&unbound("s1", 1_000), 1_300));
    }

    #[test]
    fn a_later_unverifiable_beat_from_the_same_pid_keeps_the_binding() {
        for claimed in [None, Some("term0001")] {
            for holder in [Holder::Agent, Holder::Human] {
                let reg = LiveRegistry::new();
                bound_session(&reg, "s1", 100);
                // The beat's claim could not be verified: the row arrives
                // with no term.
                let out = reg.record_beat_claimed(
                    with_pid(row("s1", holder, 110, 110), 42),
                    110,
                    BlockEffect::Clear,
                    false,
                    claimed,
                );
                assert_eq!(out.row.term.as_deref(), Some("term0001"), "{claimed:?}");
                assert_eq!(out.row.term_bound_unix, Some(100), "bind time kept");
                assert_eq!(reg.term_for_session("s1", 111).as_deref(), Some("term0001"));
            }
        }
    }

    #[test]
    fn a_different_pid_a_different_term_or_an_end_beat_still_clears_the_binding() {
        // A different pid.
        let reg = LiveRegistry::new();
        bound_session(&reg, "s1", 100);
        let out = reg.record_beat_claimed(
            with_pid(row("s1", Holder::Agent, 110, 110), 43),
            110,
            BlockEffect::Clear,
            false,
            Some("term0001"),
        );
        assert_eq!((out.row.term, out.row.term_bound_unix), (None, None));
        // No pid at all.
        let reg = LiveRegistry::new();
        bound_session(&reg, "s1", 100);
        let out = reg.record_beat_claimed(
            row("s1", Holder::Agent, 110, 110),
            110,
            BlockEffect::Clear,
            false,
            None,
        );
        assert_eq!(out.row.term, None);
        // A different claimed terminal.
        let reg = LiveRegistry::new();
        bound_session(&reg, "s1", 100);
        let out = reg.record_beat_claimed(
            with_pid(row("s1", Holder::Agent, 110, 110), 42),
            110,
            BlockEffect::Clear,
            false,
            Some("other002"),
        );
        assert_eq!(out.row.term, None);
        // An end beat does not carry.
        let reg = LiveRegistry::new();
        bound_session(&reg, "s1", 100);
        let out = reg.record_beat_claimed(
            with_pid(row("s1", Holder::Ended, 110, 110), 42),
            110,
            BlockEffect::Clear,
            false,
            None,
        );
        assert_eq!(out.row.term, None);
        assert_eq!(reg.bound_term_ignoring_silence("s1"), None);
        // The legacy entry point never carries.
        let reg = LiveRegistry::new();
        bound_session(&reg, "s1", 100);
        let out = reg.record_beat_term(
            with_pid(row("s1", Holder::Agent, 110, 110), 42),
            110,
            BlockEffect::Clear,
            false,
        );
        assert_eq!(out.row.term, None);
    }

    #[test]
    fn a_row_that_was_never_bound_gets_nothing_carried() {
        let reg = LiveRegistry::new();
        reg.record_beat(with_pid(row("s1", Holder::Agent, 100, 100), 42), 100);
        let out = reg.record_beat_claimed(
            with_pid(row("s1", Holder::Agent, 110, 110), 42),
            110,
            BlockEffect::Clear,
            false,
            Some("term0001"),
        );
        assert_eq!(out.row.term, None, "carry-forward never creates a bind");
    }

    fn pid_row(sid: &str, harness: &str, pid: i64) -> LiveRow {
        let mut r = with_pid(row(sid, Holder::Agent, 100, 100), pid);
        r.harness = harness.into();
        r
    }

    #[test]
    fn bind_by_pane_pid_binds_exactly_one_matching_row() {
        let reg = LiveRegistry::new();
        reg.record_beat(pid_row("s1", "claude", 42), 100);
        reg.record_beat(pid_row("other", "claude", 99), 100);
        assert_eq!(
            reg.bind_by_pane_pid("term0001", 42, "claude", 105)
                .as_deref(),
            Some("s1")
        );
        assert_eq!(reg.term_for_session("s1", 106).as_deref(), Some("term0001"));
        assert_eq!(reg.term_for_session("other", 106), None);
        // Already bound: a second call finds no unbound row.
        assert_eq!(reg.bind_by_pane_pid("term0001", 42, "claude", 106), None);
    }

    #[test]
    fn bind_by_pane_pid_refuses_none_ambiguous_ended_and_other_harness() {
        // No row with that pid.
        let reg = LiveRegistry::new();
        reg.record_beat(pid_row("s1", "claude", 42), 100);
        assert_eq!(reg.bind_by_pane_pid("term0001", 43, "claude", 101), None);
        // Ambiguous: two live rows share the pane.
        reg.record_beat(pid_row("s2", "claude", 42), 100);
        assert_eq!(reg.bind_by_pane_pid("term0001", 42, "claude", 101), None);
        assert_eq!(reg.term_for_session("s1", 101), None);
        assert_eq!(reg.term_for_session("s2", 101), None);
        // An ended twin leaves a unique live row.
        let reg = LiveRegistry::new();
        reg.record_beat(pid_row("s1", "claude", 42), 100);
        let mut ended = pid_row("s2", "claude", 42);
        ended.holder = Holder::Ended;
        reg.record_beat(ended, 100);
        assert_eq!(
            reg.bind_by_pane_pid("term0001", 42, "claude", 101)
                .as_deref(),
            Some("s1")
        );
        // Only an ended row: nothing.
        let reg = LiveRegistry::new();
        let mut ended = pid_row("s1", "claude", 42);
        ended.holder = Holder::Ended;
        reg.record_beat(ended, 100);
        assert_eq!(reg.bind_by_pane_pid("term0001", 42, "claude", 101), None);
        // Another harness never binds.
        let reg = LiveRegistry::new();
        reg.record_beat(pid_row("s1", "omp", 42), 100);
        assert_eq!(reg.bind_by_pane_pid("term0001", 42, "claude", 101), None);
        // A bad pid or id never binds.
        assert_eq!(reg.bind_by_pane_pid("term0001", 0, "omp", 101), None);
        assert_eq!(reg.bind_by_pane_pid("BAD ID", 42, "omp", 101), None);
        // A terminal another session already holds is not taken.
        let reg = LiveRegistry::new();
        bound_session(&reg, "holder", 100);
        reg.record_beat(pid_row("late", "claude", 42), 100);
        assert_eq!(reg.bind_by_pane_pid("term0001", 42, "claude", 101), None);
    }
    // ---- DISPREBIND: bind_attested ----

    #[test]
    fn bind_attested_with_no_row_inserts_a_held_idle_row_that_a_beat_replaces() {
        let reg = LiveRegistry::new();
        assert_eq!(
            reg.bind_attested("term0001", 42, "s1", "claude", Some("/w/p"), 100),
            Ok(())
        );
        assert!(reg.known_session_ids().contains("s1"));
        assert_eq!(reg.term_for_session("s1", 101).as_deref(), Some("term0001"));
        let (r, state, _) = reg.session_for_term("term0001", 101).unwrap();
        assert_eq!(
            (r.pid, r.harness.as_str(), r.cwd.as_deref()),
            (Some(42), "claude", Some("/w/p"))
        );
        assert_eq!(state, LiveState::Waiting, "an idle session, not working");
        // Idempotent for the same terminal.
        assert_eq!(
            reg.bind_attested("term0001", 42, "s1", "claude", None, 105),
            Ok(())
        );
        // A real beat carrying the same claim keeps the binding.
        reg.record_beat_claimed(
            with_term(with_pid(row("s1", Holder::Agent, 110, 110), 42), "term0001"),
            110,
            BlockEffect::Clear,
            false,
            Some("term0001"),
        );
        assert_eq!(reg.term_for_session("s1", 111).as_deref(), Some("term0001"));
    }

    #[test]
    fn bind_attested_binds_a_row_that_has_no_terminal_yet() {
        let reg = LiveRegistry::new();
        // Pid unknown.
        reg.record_beat(row("s1", Holder::Human, 100, 100), 100);
        assert_eq!(
            reg.bind_attested("term0001", 42, "s1", "claude", None, 101),
            Ok(())
        );
        assert_eq!(reg.term_for_session("s1", 102).as_deref(), Some("term0001"));
        // Same pid.
        reg.record_beat(pid_row("s2", "claude", 43), 100);
        assert_eq!(
            reg.bind_attested("term0002", 43, "s2", "claude", None, 101),
            Ok(())
        );
        assert_eq!(reg.term_for_session("s2", 102).as_deref(), Some("term0002"));
    }

    #[test]
    fn bind_attested_refuses_a_different_pid_harness_ended_and_held() {
        let reg = LiveRegistry::new();
        reg.record_beat(pid_row("s1", "claude", 99), 100);
        assert_eq!(
            reg.bind_attested("term0001", 42, "s1", "claude", None, 101),
            Err(RebindRefusal::Pid)
        );
        reg.record_beat(pid_row("s2", "omp", 42), 100);
        assert_eq!(
            reg.bind_attested("term0002", 42, "s2", "claude", None, 101),
            Err(RebindRefusal::Harness)
        );
        let mut ended = pid_row("s3", "claude", 42);
        ended.holder = Holder::Ended;
        reg.record_beat(ended, 100);
        assert_eq!(
            reg.bind_attested("term0003", 42, "s3", "claude", None, 101),
            Err(RebindRefusal::Ended)
        );
        for (term, pid, sid) in [
            ("BAD ID", 42, "s9"),
            ("term0009", 0, "s9"),
            ("term0009", 42, ""),
        ] {
            assert_eq!(
                reg.bind_attested(term, pid, sid, "claude", None, 101),
                Err(RebindRefusal::Invalid)
            );
        }
        for sid in ["s1", "s2", "s3", "s9"] {
            assert_eq!(reg.term_for_session(sid, 102), None, "{sid} stays unbound");
        }
        // A terminal another live session holds is never taken, with or
        // without a row for the attested session.
        let reg = LiveRegistry::new();
        bound_session(&reg, "holder", 100);
        assert_eq!(
            reg.bind_attested("term0001", 42, "late", "claude", None, 101),
            Err(RebindRefusal::Held)
        );
        assert!(!reg.known_session_ids().contains("late"), "no row inserted");
        reg.record_beat(pid_row("late2", "claude", 42), 100);
        assert_eq!(
            reg.bind_attested("term0001", 42, "late2", "claude", None, 101),
            Err(RebindRefusal::Held)
        );
        assert_eq!(
            reg.term_for_session("holder", 102).as_deref(),
            Some("term0001")
        );
    }

    #[test]
    fn bind_attested_never_overrides_an_existing_binding() {
        let reg = LiveRegistry::new();
        bound_session(&reg, "s1", 100);
        assert_eq!(
            reg.bind_attested("term0002", 42, "s1", "claude", None, 101),
            Err(RebindRefusal::Held),
            "a row bound to another terminal keeps it"
        );
        assert_eq!(reg.term_for_session("s1", 102).as_deref(), Some("term0001"));
    }

    // ---- a session says again how it stands, after a restart ----

    fn resend(reg: &LiveRegistry, r: LiveRow, now: i64) -> Option<RecordOutcome> {
        let effect = if r.blocked {
            BlockEffect::Set
        } else {
            BlockEffect::Clear
        };
        reg.record_resent(r, now, effect, None)
    }

    #[test]
    fn a_resent_state_keeps_the_time_it_had() {
        let reg = LiveRegistry::new();
        let out = resend(&reg, row("s1", Holder::Human, 1_000, 1_900), 1_900).expect("restored");
        assert_eq!(out.state, LiveState::Waiting);
        assert_eq!(out.previous_state, None, "the pages hear of it once");
        assert_eq!(stored(&reg, 1_900).last_activity_unix, 1_000);
        // The waiting clock goes on: cold when it would have been cold.
        let cold = 1_000 + LivePolicy::default().cold_after_secs;
        assert_eq!(reg.snapshot(cold - 1)[0].1, LiveState::Waiting);
        assert_eq!(reg.snapshot(cold)[0].1, LiveState::Cold);
        // The question too is as old as it was.
        let reg = LiveRegistry::new();
        resend(&reg, blocked_row("s2", 1_000), 1_900).expect("restored");
        let row = stored(&reg, 1_900);
        assert!(row.blocked);
        assert_eq!(row.blocked_since_unix, Some(1_000));
    }

    #[test]
    fn a_late_resend_never_overwrites_what_this_run_heard() {
        let reg = LiveRegistry::new();
        reg.record_beat(row("s1", Holder::Agent, 1_500, 1_500), 1_500);
        for at in [1_000, 1_500] {
            assert!(resend(&reg, row("s1", Holder::Human, at, 1_600), 1_600).is_none());
        }
        let kept = stored(&reg, 1_600);
        assert_eq!(
            (kept.holder, kept.last_activity_unix),
            (Holder::Agent, 1_500)
        );
        assert_eq!(kept.touched_unix, 1_500, "nothing of the row changed");
        // Newer than all it heard (an old beat arrived late): taken.
        assert!(resend(&reg, row("s1", Holder::Human, 1_550, 1_600), 1_600).is_some());
        // The same one a second time changes nothing.
        assert!(resend(&reg, row("s1", Holder::Human, 1_550, 1_620), 1_620).is_none());
    }

    #[test]
    fn a_resend_revives_nothing_and_changes_no_harness() {
        let reg = LiveRegistry::new();
        reg.record_beat(row("over", Holder::Ended, 1_000, 1_000), 1_000);
        assert!(resend(&reg, row("over", Holder::Human, 1_100, 1_200), 1_200).is_none());
        assert!(reg.has_ended("over"));
        let mut other = row("s1", Holder::Human, 1_100, 1_200);
        other.harness = "omp".to_string();
        reg.record_beat(row("s1", Holder::Agent, 1_000, 1_000), 1_000);
        assert!(resend(&reg, other, 1_200).is_none());
        // A turn that would be presumed ended is not brought back as one.
        let long = 1_000 + LivePolicy::default().abandon_after_secs;
        assert!(resend(&reg, row("old", Holder::Agent, 1_000, long), long).is_none());
        assert!(!reg.known_session_ids().contains("old"));
    }

    /// The sweep of the terminals knows the session, not how it stands: what
    /// the session says itself takes the place of that guess, though it is
    /// older, and the terminal stays.
    #[test]
    fn a_resend_replaces_the_guess_of_an_attestation_and_keeps_its_terminal() {
        let reg = LiveRegistry::new();
        reg.bind_attested("term0001", 42, "s1", "claude", None, 1_900)
            .unwrap();
        let out = resend(&reg, with_pid(blocked_row("s1", 1_000), 42), 1_905).expect("replaced");
        assert_eq!(out.previous_state, None, "the pages are told");
        assert!(out.row.blocked);
        assert_eq!(out.row.last_activity_unix, 1_000);
        assert_eq!(
            reg.term_for_session("s1", 1_905).as_deref(),
            Some("term0001")
        );
        // It is a guess no more.
        assert!(resend(
            &reg,
            with_pid(row("s1", Holder::Human, 900, 1_910), 42),
            1_910
        )
        .is_none());

        // A real beat ends the guess as well.
        let reg = LiveRegistry::new();
        reg.bind_attested("term0001", 42, "s1", "claude", None, 1_900)
            .unwrap();
        reg.record_beat_claimed(
            with_pid(row("s1", Holder::Agent, 1_903, 1_903), 42),
            1_903,
            BlockEffect::Clear,
            false,
            None,
        );
        assert!(resend(
            &reg,
            with_pid(row("s1", Holder::Human, 1_000, 1_905), 42),
            1_905
        )
        .is_none());

        // The other order: the attestation adds the terminal, no new state.
        let reg = LiveRegistry::new();
        resend(&reg, with_pid(blocked_row("s1", 1_000), 42), 1_901).unwrap();
        reg.bind_attested("term0001", 42, "s1", "claude", None, 1_905)
            .unwrap();
        let kept = stored(&reg, 1_905);
        assert!(kept.blocked);
        assert_eq!(kept.last_activity_unix, 1_000);
        assert_eq!(
            reg.term_for_session("s1", 1_905).as_deref(),
            Some("term0001")
        );
    }

    // ---- where a session runs ----

    /// A beat as the route records it: `claim` is the raw terminal of the beat,
    /// `verified` whether the directory confirmed it.
    fn beat_in(
        reg: &LiveRegistry,
        sid: &str,
        now: i64,
        event: &str,
        claim: Option<&str>,
        verified: bool,
    ) {
        let holder = match event {
            "end" => Holder::Ended,
            "turn_end" => Holder::Human,
            _ => Holder::Agent,
        };
        let mut r = with_pid(row(sid, holder, now, now), if verified { 42 } else { 77 });
        r.term = claim.filter(|_| verified).map(str::to_string);
        reg.record_beat_claimed(r, now, BlockEffect::Clear, event == "start", claim);
    }

    fn place_of(reg: &LiveRegistry, sid: &str, now: i64) -> Option<RunPlace> {
        let bound = reg.term_for_session(sid, now).is_some();
        let rows = reg.snapshot(now);
        let (r, state, _) = rows.iter().find(|(r, ..)| r.session_id == sid).unwrap();
        r.place(bound, *state, now)
    }

    #[test]
    fn a_bound_session_runs_in_its_terminal() {
        let reg = LiveRegistry::new();
        beat_in(&reg, "s1", 1_000, "start", Some("term0001"), true);
        for at in [1_000, 1_300] {
            assert_eq!(place_of(&reg, "s1", at), Some(RunPlace::Terminal));
        }
        beat_in(&reg, "s1", 1_400, "end", Some("term0001"), true);
        assert_eq!(place_of(&reg, "s1", 1_400), None, "it runs nowhere now");
    }

    #[test]
    fn a_claim_with_another_pid_is_unknown_first_and_then_a_helper() {
        let reg = LiveRegistry::new();
        beat_in(&reg, "help", 1_000, "start", Some("term0001"), false);
        assert_eq!(place_of(&reg, "help", 1_000), None);
        // A later claim does not start the wait again.
        beat_in(&reg, "help", 1_015, "tool", Some("term0001"), false);
        let known = 1_000 + CLAIM_MEMORY_SECS;
        assert_eq!(place_of(&reg, "help", known - 1), None);
        assert_eq!(place_of(&reg, "help", known), Some(RunPlace::Inside));
        // The id it named is not kept with the row.
        assert!(!format!("{:?}", reg.snapshot(known)).contains("term0001"));
    }

    #[test]
    fn no_claim_or_a_malformed_one_is_outside() {
        let reg = LiveRegistry::new();
        beat_in(&reg, "none", 1_000, "prompt", None, false);
        beat_in(&reg, "bad", 1_000, "prompt", Some("Not An Id"), false);
        for sid in ["none", "bad"] {
            assert_eq!(place_of(&reg, sid, 1_000), Some(RunPlace::Outside));
        }
        // Eight hours of silence: nobody knows that it runs at all.
        let long = 1_000 + LivePolicy::default().abandon_after_secs;
        assert_eq!(place_of(&reg, "none", long), None);
    }

    #[test]
    fn a_session_resumed_elsewhere_moves_with_its_newest_beat() {
        let reg = LiveRegistry::new();
        beat_in(&reg, "s1", 1_000, "start", Some("term0001"), false);
        assert_eq!(place_of(&reg, "s1", 1_100), Some(RunPlace::Inside));
        beat_in(&reg, "s1", 1_200, "start", None, false);
        assert_eq!(place_of(&reg, "s1", 1_200), Some(RunPlace::Outside));
        // From its own terminal to a shell outside.
        beat_in(&reg, "s2", 1_000, "start", Some("term0002"), true);
        beat_in(&reg, "s2", 1_200, "start", None, false);
        assert_eq!(place_of(&reg, "s2", 1_200), Some(RunPlace::Outside));
    }

    #[test]
    fn a_binding_lost_for_one_beat_does_not_look_like_a_helper() {
        let reg = LiveRegistry::new();
        beat_in(&reg, "s1", 1_000, "start", Some("term0001"), true);
        beat_in(&reg, "s1", 2_000, "tool", Some("term0001"), false);
        assert_eq!(place_of(&reg, "s1", 2_000), None);
        beat_in(&reg, "s1", 2_005, "tool", Some("term0001"), true);
        assert_eq!(place_of(&reg, "s1", 2_005), Some(RunPlace::Terminal));
    }

    #[test]
    fn a_session_whose_terminal_another_one_took_is_not_outside() {
        let reg = LiveRegistry::new();
        reg.bind_attested("term0001", 42, "old", "claude", None, 1_000)
            .unwrap();
        beat_in(&reg, "new", 1_100, "start", Some("term0001"), true);
        assert_eq!(place_of(&reg, "new", 1_100), Some(RunPlace::Terminal));
        assert_eq!(place_of(&reg, "old", 1_100), None);
    }

    #[test]
    fn only_a_session_that_runs_outside_now_is_running_outside() {
        let reg = LiveRegistry::new();
        beat_in(&reg, "out", 1_000, "prompt", None, false);
        beat_in(&reg, "help", 1_000, "prompt", Some("term0001"), false);
        beat_in(&reg, "bound", 1_000, "start", Some("term0002"), true);
        beat_in(&reg, "over", 1_000, "end", None, false);
        assert_eq!(
            reg.running_outside(1_100),
            HashSet::from(["out".to_string()])
        );
        // A long silence: nobody knows that it still runs.
        let long = 1_000 + LivePolicy::default().abandon_after_secs;
        assert!(reg.running_outside(long).is_empty());
    }

    #[test]
    fn the_end_of_an_old_program_does_not_end_the_one_that_goes_on() {
        for harness in ["claude", "omp"] {
            let reg = LiveRegistry::new();
            let beat = |event: &str, holder: Holder, pid: i64, at: i64| {
                let mut r = with_pid(row("s", holder, at, at), pid);
                r.harness = harness.to_string();
                reg.record_beat_claimed(r, at, BlockEffect::Clear, event == "start", None)
            };
            beat("start", Holder::Agent, 10, 1_000);
            // Started again by another program, and only then the first one ends.
            beat("start", Holder::Agent, 20, 1_100);
            let late = beat("end", Holder::Ended, 10, 1_101);
            assert!(late.late_end);
            assert_eq!(late.row.pid, Some(20));
            assert_eq!(late.previous_state, Some(late.state), "nothing to tell");
            assert!(!reg.has_ended("s"));
            assert_eq!(place_of(&reg, "s", 1_101), Some(RunPlace::Outside));
            // Its own end is one.
            assert!(!beat("end", Holder::Ended, 20, 1_200).late_end);
            assert!(reg.has_ended("s"));
        }
        // Without a pid on both sides nobody can tell: an end is an end.
        let reg = LiveRegistry::new();
        reg.record_beat(with_pid(row("s", Holder::Agent, 1_000, 1_000), 20), 1_000);
        reg.record_beat(row("s", Holder::Ended, 1_010, 1_010), 1_010);
        assert!(reg.has_ended("s"));
    }

    #[test]
    fn a_status_beat_says_nothing_of_the_place() {
        let status = || LiveStatusInfo {
            model: Some("m".to_string()),
            ..Default::default()
        };
        let reg = LiveRegistry::new();
        beat_in(&reg, "in", 1_000, "start", Some("term0001"), false);
        beat_in(&reg, "out", 1_000, "start", None, false);
        for sid in ["in", "out"] {
            assert!(reg.record_status(sid, "claude", status()).applied);
        }
        assert_eq!(place_of(&reg, "in", 1_100), Some(RunPlace::Inside));
        assert_eq!(place_of(&reg, "out", 1_100), Some(RunPlace::Outside));
    }

    #[test]
    fn a_resent_beat_says_where_like_any_other() {
        let reg = LiveRegistry::new();
        for (sid, claim) in [("in", Some("term0001")), ("out", None)] {
            // True since 1 000, heard at 1 900.
            let r = row(sid, Holder::Human, 1_000, 1_900);
            reg.record_resent(r, 1_900, BlockEffect::Clear, claim)
                .expect("restored");
        }
        assert_eq!(place_of(&reg, "out", 1_900), Some(RunPlace::Outside));
        assert_eq!(place_of(&reg, "in", 1_900), None, "kb heard it just now");
        assert_eq!(place_of(&reg, "in", 1_920), Some(RunPlace::Inside));
        // The sweep finds that it is the program of the terminal after all.
        reg.bind_attested("term0001", 42, "in", "claude", None, 1_930)
            .unwrap();
        assert_eq!(place_of(&reg, "in", 1_930), Some(RunPlace::Terminal));
    }

    #[test]
    fn a_harness_that_never_names_a_terminal_is_not_outside() {
        let reg = LiveRegistry::new();
        for harness in kb_core::sessions::HARNESSES {
            let mut r = row(harness, Holder::Agent, 1_000, 1_000);
            r.harness = harness.to_string();
            reg.record_beat_claimed(r, 1_000, BlockEffect::Clear, false, None);
            let want = (harness != "grok").then_some(RunPlace::Outside);
            assert_eq!(place_of(&reg, harness, 1_000), want, "{harness}");
        }
        // One that does name a terminal is believed.
        let mut r = row("grok", Holder::Agent, 1_100, 1_100);
        r.harness = "grok".to_string();
        reg.record_beat_claimed(r, 1_100, BlockEffect::Clear, false, Some("term0001"));
        assert_eq!(place_of(&reg, "grok", 1_200), Some(RunPlace::Inside));
    }

    #[test]
    fn the_place_never_changes_the_derived_state() {
        let (inside, outside) = (LiveRegistry::new(), LiveRegistry::new());
        for (event, at) in [("start", 1_000), ("turn_end", 1_010), ("prompt", 4_000)] {
            beat_in(&inside, "s", at, event, Some("term0001"), false);
            beat_in(&outside, "s", at, event, None, false);
            for off in [0, 60, 5_000, 100_000] {
                let of = |reg: &LiveRegistry| {
                    let (_, state, confidence) = reg.snapshot(at + off).remove(0);
                    (state, confidence)
                };
                assert_eq!(of(&inside), of(&outside), "{event} +{off}");
            }
        }
    }
}
