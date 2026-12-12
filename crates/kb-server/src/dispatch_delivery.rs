//! kbt2 DISP21 — the dispatch DELIVERY service.
//!
//! A daemon-side service over the terminal runner client that performs
//! launch, paste+enter and kill for ONE ledger act (`kb-dispatch/1`, see
//! `kb_core::dispatch`). It is internal: no route, CLI verb, SPA or hook
//! calls it yet; later units construct it and wire it to the beat handler
//! (`on_turn_end`, `sweep`) and to the HTTP surface.
//!
//! Contract:
//!
//! - The act row exists BEFORE delivery (the caller appended it). `submit`
//!   re-reads the ledger, requires the derived state to be `queued`, appends
//!   an `outcome{queued}` row and only then touches the runner. Every later
//!   step appends exactly one `outcome` row: `delivered`, `refused:<reason>`,
//!   `expired` (`ttl` or `restart`) or `cancelled`.
//! - Raw text lives only in an in-memory queue keyed by act seq. It is never
//!   written to disk, a log, an event or an index: the ledger holds the
//!   scrubbed copy the CALLER appended, this module formats no text and no
//!   `RunnerRequest` into any `tracing` call or error string, and the
//!   hand-written `Debug` of [`Op`] and the queue entry prints lengths and
//!   ids only.
//! - A blocked target is refused (409 class), never typed into a dialog. A
//!   busy target is HELD and retried at the target's `turn_end` beat for at
//!   most [`QUEUE_TTL_SECS`], then expired. A retry never trusts the
//!   registry's busy flag (the beat that triggers it is the authority); the
//!   runner's own `busy` answer still holds the act.
//! - A daemon restart loses the queue by construction:
//!   `DeliveryService::expire_on_boot` gives every act whose derived state is
//!   still `queued` an `expired(restart)` outcome.
//! - `[dispatch] enabled=false` (or `[terminal] enabled=false`), a global
//!   `pause` and a per-session `hands-off` policy row are consulted before
//!   EVERY attempt, first submit and each retry alike.
//! - The daemon never spawns a process and nothing here answers a permission
//!   prompt.
//!
//! Policy row convention (UNVERIFIED until the policy writers land): a
//! `kind=policy` row whose `reason` is `pause`, `unpause`, `hands-off` or
//! `hands-on`; `to.session_id` scopes hands-off; the newest row per scope wins
//! by seq.
//!
//! Inputs recorded for the later `new`/first-message unit (NOT implemented
//! here): a freshly launched harness in a new hooked folder shows a trust
//! dialog that needs Down+Enter, its prompt is ready only some seconds after
//! launch and its SessionStart beat arrives later still. A first message
//! after `start` must therefore wait for the `start` beat plus quiet and
//! handle the dialog; a positional-prompt launch is unobserved. The
//! `[kb-dispatch d-N ...]` marker line is composed by the caller; this
//! service pastes exactly the text it is given.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::sync::{Arc, Mutex};

use futures::future::BoxFuture;
use kb_core::dispatch::{
    derive_state, Actor, Consent, DerivedState, DispatchLedger, FromKind, Kind, NewRow,
    OutcomeState, Row, Strength, Target, QUEUE_TTL_SECS,
};
use kb_core::sessions::live::LiveState;

use crate::state::KbHandles;
use crate::terminal::runner_client::RunnerError;
use crate::terminal::wire::{Harness, RunnerReply, RunnerRequest};

/// The hidden-client viewer the relay uses for every input call.
const SPA_VIEWER: &str = "spa";

/// Act kinds the service can find `queued` at boot.
const ACT_KINDS: [Kind; 7] = [
    Kind::Start,
    Kind::Send,
    Kind::Resume,
    Kind::Ask,
    Kind::Reply,
    Kind::Stop,
    Kind::Answer,
];

// ---------------------------------------------------------------------------
// Seams
// ---------------------------------------------------------------------------

/// Why a runner call produced no reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallError {
    /// Connect, I/O or deadline failure: the runner is down.
    Unavailable,
    /// The reply was oversized or unparseable.
    BadReply,
}

/// The runner client seam.
pub trait DeliveryRunner: Send + Sync {
    /// One request/reply round trip.
    fn call<'a>(&'a self, req: &'a RunnerRequest) -> BoxFuture<'a, Result<RunnerReply, CallError>>;
}

/// What the live registry knows about a terminal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TargetFacts {
    /// The verified bound session, if any.
    pub bound_session: Option<String>,
    /// The bound session is waiting on a permission/question dialog.
    pub blocked: bool,
    /// The bound session's derived live state.
    pub state: Option<LiveState>,
}

/// The target probe seam (the live registry's `term_gate`).
pub trait TargetProbe: Send + Sync {
    /// Facts about `term_id` right now.
    fn gate(&self, term_id: &str) -> TargetFacts;
}

/// The enablement seam: `[dispatch] enabled` AND `[terminal] enabled`.
pub trait DispatchSwitch: Send + Sync {
    /// Whether delivery is switched on.
    fn enabled(&self) -> BoxFuture<'_, bool>;
}

/// The clock seam.
pub trait Clock: Send + Sync {
    /// Seconds since the epoch.
    fn now_unix(&self) -> i64;
}

/// Wall clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_unix(&self) -> i64 {
        chrono::Utc::now().timestamp()
    }
}

/// The real runner: the relay's `UnixRunner`, built per call from config.
pub struct LiveRunner(pub Arc<KbHandles>);

impl DeliveryRunner for LiveRunner {
    fn call<'a>(&'a self, req: &'a RunnerRequest) -> BoxFuture<'a, Result<RunnerReply, CallError>> {
        Box::pin(async move {
            let runner = crate::routes::terms::runner_for(&self.0).await;
            runner.call(req).await.map_err(|e| match e {
                RunnerError::Unavailable | RunnerError::Timeout => CallError::Unavailable,
                RunnerError::TooLarge | RunnerError::BadReply => CallError::BadReply,
            })
        })
    }
}

/// The real probe: the daemon's live registry.
pub struct LiveProbe(pub Arc<KbHandles>);

impl TargetProbe for LiveProbe {
    fn gate(&self, term_id: &str) -> TargetFacts {
        let g = self
            .0
            .live_registry
            .term_gate(term_id, chrono::Utc::now().timestamp());
        TargetFacts {
            bound_session: g.bound,
            blocked: g.blocked,
            state: g.state,
        }
    }
}

/// The real switch: both config flags.
pub struct ConfigSwitch(pub Arc<KbHandles>);

impl DispatchSwitch for ConfigSwitch {
    fn enabled(&self) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            let cfg = self.0.config.read().await;
            cfg.dispatch.enabled() && cfg.terminal.enabled()
        })
    }
}

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

/// What to do for an act.
pub enum Op {
    /// Launch a harness in `cwd` (no prompt field exists on the wire).
    Launch {
        /// Harness to run.
        harness: Harness,
        /// Working directory.
        cwd: String,
        /// Resume session id, if any.
        resume_sid: Option<String>,
    },
    /// Paste `text` into the terminal, then Enter.
    PasteEnter {
        /// Target terminal id.
        term_id: String,
        /// The raw text. Memory only.
        text: String,
    },
    /// Kill a terminal.
    Kill {
        /// Target terminal id.
        term_id: String,
    },
}

impl fmt::Debug for Op {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Op::Launch {
                harness,
                resume_sid,
                ..
            } => f
                .debug_struct("Launch")
                .field("harness", harness)
                .field("resume", &resume_sid.is_some())
                .finish(),
            Op::PasteEnter { term_id, text } => f
                .debug_struct("PasteEnter")
                .field("term_id", term_id)
                .field("text_len", &text.len())
                .finish(),
            Op::Kill { term_id } => f.debug_struct("Kill").field("term_id", term_id).finish(),
        }
    }
}

/// What a step ended in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubmitOutcome {
    /// The runner took it; a `delivered` row was appended.
    Delivered,
    /// Held for the target's `turn_end`; the act stays `queued`.
    Held,
    /// Ended without delivery (`refused:<reason>`, `expired`, or the act was
    /// stopped/denied meanwhile).
    Refused(String),
}

/// Why `submit` did not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubmitError {
    /// The act is still `pending-operator`.
    NotApproved,
    /// Unknown act, not an act kind, already in flight, or not `queued`.
    NotQueued,
    /// The ledger could not be read or appended to; nothing was delivered.
    Ledger(String),
}

/// The newest-wins policy state read from `policy` rows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PolicyView {
    paused: bool,
    hands_off: HashSet<String>,
}

impl PolicyView {
    /// Fold the policy rows of `rows` (any order; applied by seq).
    pub fn from_rows(rows: &[Row]) -> Self {
        let mut policy: Vec<&Row> = rows.iter().filter(|r| r.kind == Kind::Policy).collect();
        policy.sort_by_key(|r| r.seq);
        let mut v = PolicyView::default();
        for r in policy {
            let sid = r.to.as_ref().and_then(|t| t.session_id.clone());
            match r.reason.as_deref() {
                Some("pause") => v.paused = true,
                Some("unpause") => v.paused = false,
                Some("hands-off") => {
                    if let Some(s) = sid {
                        v.hands_off.insert(s);
                    }
                }
                Some("hands-on") => {
                    if let Some(s) = sid {
                        v.hands_off.remove(&s);
                    }
                }
                _ => {}
            }
        }
        v
    }

    /// A global pause is in force.
    pub fn paused(&self) -> bool {
        self.paused
    }

    /// `session_id` is hands-off.
    pub fn is_hands_off(&self, session_id: &str) -> bool {
        self.hands_off.contains(session_id)
    }
}

// ---------------------------------------------------------------------------
// Service
// ---------------------------------------------------------------------------

struct Entry {
    act_id: String,
    op: Op,
    enq_at: i64,
    /// Paste already landed; a retry sends Enter only.
    pasted: bool,
    /// The act row's target session, when it named one.
    session: Option<String>,
}

impl fmt::Debug for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Entry")
            .field("act_id", &self.act_id)
            .field("op", &self.op)
            .field("enq_at", &self.enq_at)
            .field("pasted", &self.pasted)
            .finish()
    }
}

#[derive(Default)]
struct Queue {
    /// Held entries by act seq (seq order = iteration order).
    held: BTreeMap<u64, Entry>,
    /// Every act the service currently owns (held or being attempted).
    active: HashSet<u64>,
}

enum Step {
    Done(SubmitOutcome),
    Hold(Entry),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Trigger {
    Submit,
    TurnEnd,
    Sweep,
}

enum Plan {
    Launch(RunnerRequest),
    Paste(String, String),
    Kill(String),
}

/// The delivery service. Cheap to share behind an `Arc`.
pub struct DeliveryService {
    ledger: Arc<DispatchLedger>,
    runner: Arc<dyn DeliveryRunner>,
    probe: Arc<dyn TargetProbe>,
    switch: Arc<dyn DispatchSwitch>,
    clock: Arc<dyn Clock>,
    /// A std mutex, never held across an `.await`.
    queue: Mutex<Queue>,
}

fn daemon_actor() -> Actor {
    Actor {
        kind: FromKind::Unknown,
        id: "daemon".into(),
        harness: String::new(),
        strength: Strength::Claimed,
    }
}

/// A runner error code as a ledger reason: only short kebab tokens pass.
fn sanitize_code(code: &str) -> String {
    let ok = !code.is_empty()
        && code.len() <= 32
        && code
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        code.to_string()
    } else {
        "unknown".to_string()
    }
}

/// Map a refusing runner code to the ledger reason.
fn map_code(code: &str) -> String {
    match code {
        "blocked" => "target-blocked".into(),
        "paste-only" => "paste-only".into(),
        "grid-owned" => "grid-owned".into(),
        "multi-line-refused" => "multi-line-refused".into(),
        "not-found" | "no-session" | "no-viewer" => "target-gone".into(),
        other => format!("runner-{}", sanitize_code(other)),
    }
}

impl DeliveryService {
    /// Build a service over explicit seams.
    pub fn new(
        ledger: Arc<DispatchLedger>,
        runner: Arc<dyn DeliveryRunner>,
        probe: Arc<dyn TargetProbe>,
        switch: Arc<dyn DispatchSwitch>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            ledger,
            runner,
            probe,
            switch,
            clock,
            queue: Mutex::new(Queue::default()),
        }
    }

    /// Build the production service over the daemon's handles.
    pub fn live(state: Arc<KbHandles>, ledger: Arc<DispatchLedger>) -> Self {
        Self::new(
            ledger,
            Arc::new(LiveRunner(state.clone())),
            Arc::new(LiveProbe(state.clone())),
            Arc::new(ConfigSwitch(state)),
            Arc::new(SystemClock),
        )
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|p| p.into_inner())
    }

    async fn read_rows(&self) -> Result<Vec<Row>, String> {
        let l = self.ledger.clone();
        tokio::task::spawn_blocking(move || l.read_rows().map_err(|e| e.to_string()))
            .await
            .map_err(|e| e.to_string())?
    }

    /// Append one outcome row for `act_id`. Returns the error text on failure.
    async fn append_outcome(
        &self,
        act_id: &str,
        state: OutcomeState,
        reason: Option<&str>,
        term_id: Option<&str>,
    ) -> Result<(), String> {
        let l = self.ledger.clone();
        let at = self.clock.now_unix();
        let act_id = act_id.to_string();
        let reason = reason.map(str::to_string);
        let term_id = term_id.map(str::to_string);
        tokio::task::spawn_blocking(move || {
            let mut row = NewRow::new(at, Kind::Outcome, daemon_actor());
            row.of = Some(act_id);
            row.state = Some(state);
            row.reason = reason;
            row.consent = Consent::Free;
            if let Some(t) = term_id {
                row.to = Some(Target {
                    term_id: Some(t),
                    ..Target::default()
                });
            }
            l.append(row).map(|_| ()).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Append a terminal-ish outcome; a failure is logged (code only), the
    /// in-memory text is dropped regardless.
    async fn finish_row(&self, e: &Entry, state: OutcomeState, reason: Option<&str>) {
        if let Err(err) = self.append_outcome(&e.act_id, state, reason, None).await {
            tracing::warn!(act = %e.act_id, error = %err, "dispatch outcome append failed");
        }
    }

    async fn refuse(&self, e: &Entry, reason: &str) -> Step {
        tracing::debug!(act = %e.act_id, reason, "dispatch refused");
        self.finish_row(e, OutcomeState::Refused, Some(reason))
            .await;
        Step::Done(SubmitOutcome::Refused(reason.to_string()))
    }

    /// Take the act in. `act_seq` must be a `queued` act row; `op` carries
    /// the raw text. Appends `queued`, then attempts delivery once.
    pub async fn submit(&self, act_seq: u64, op: Op) -> Result<SubmitOutcome, SubmitError> {
        let rows = self.read_rows().await.map_err(SubmitError::Ledger)?;
        let act = rows
            .iter()
            .find(|r| r.seq == act_seq)
            .ok_or(SubmitError::NotQueued)?;
        if !ACT_KINDS.contains(&act.kind) {
            return Err(SubmitError::NotQueued);
        }
        match derive_state(act_seq, &rows) {
            Some(DerivedState::Queued) => {}
            Some(DerivedState::PendingOperator) => return Err(SubmitError::NotApproved),
            _ => return Err(SubmitError::NotQueued),
        }
        if !self.lock().active.insert(act_seq) {
            return Err(SubmitError::NotQueued);
        }
        let act_id = act.id.clone();
        let session = act.to.as_ref().and_then(|t| t.session_id.clone());
        if let Err(e) = self
            .append_outcome(&act_id, OutcomeState::Queued, None, None)
            .await
        {
            self.lock().active.remove(&act_seq);
            return Err(SubmitError::Ledger(e));
        }
        let entry = Entry {
            act_id,
            op,
            enq_at: self.clock.now_unix(),
            pasted: false,
            session,
        };
        let step = self.run(act_seq, entry, Trigger::Submit).await;
        Ok(self.settle(act_seq, step))
    }

    fn settle(&self, seq: u64, step: Step) -> SubmitOutcome {
        let mut q = self.lock();
        match step {
            Step::Done(o) => {
                q.active.remove(&seq);
                o
            }
            Step::Hold(e) => {
                q.held.insert(seq, e);
                SubmitOutcome::Held
            }
        }
    }

    /// The beat handler's hook: retry every entry held for `session_id`, in
    /// seq order. Returns what each attempt ended in.
    pub async fn on_turn_end(&self, session_id: &str) -> Vec<(u64, SubmitOutcome)> {
        let taken: Vec<(u64, Entry)> = {
            let mut q = self.lock();
            let keys: Vec<u64> = q
                .held
                .iter()
                .filter(|(_, e)| {
                    e.session.as_deref() == Some(session_id)
                        || match &e.op {
                            Op::PasteEnter { term_id, .. } | Op::Kill { term_id } => {
                                self.probe.gate(term_id).bound_session.as_deref()
                                    == Some(session_id)
                            }
                            Op::Launch { .. } => false,
                        }
                })
                .map(|(k, _)| *k)
                .collect();
            keys.into_iter()
                .filter_map(|k| q.held.remove(&k).map(|e| (k, e)))
                .collect()
        };
        self.attempt_all(taken, Trigger::TurnEnd).await
    }

    /// Expire every held entry past the queue TTL. The caller (a later
    /// unit's background task) decides how often.
    pub async fn sweep(&self) -> Vec<(u64, SubmitOutcome)> {
        let now = self.clock.now_unix();
        let taken: Vec<(u64, Entry)> = {
            let mut q = self.lock();
            let keys: Vec<u64> = q
                .held
                .iter()
                .filter(|(_, e)| now - e.enq_at >= QUEUE_TTL_SECS)
                .map(|(k, _)| *k)
                .collect();
            keys.into_iter()
                .filter_map(|k| q.held.remove(&k).map(|e| (k, e)))
                .collect()
        };
        self.attempt_all(taken, Trigger::Sweep).await
    }

    async fn attempt_all(
        &self,
        taken: Vec<(u64, Entry)>,
        trig: Trigger,
    ) -> Vec<(u64, SubmitOutcome)> {
        let mut out = Vec::new();
        for (seq, e) in taken {
            let step = self.run(seq, e, trig).await;
            out.push((seq, self.settle(seq, step)));
        }
        out
    }

    /// Restart: every act still derived `queued` gets `expired(restart)`.
    /// `pending-operator` acts are untouched. Returns the count.
    pub async fn expire_on_boot(&self) -> Result<usize, String> {
        let l = self.ledger.clone();
        let at = self.clock.now_unix();
        tokio::task::spawn_blocking(move || -> Result<usize, String> {
            let rows = l.read_rows().map_err(|e| e.to_string())?;
            let mut n = 0;
            for r in rows.iter().filter(|r| ACT_KINDS.contains(&r.kind)) {
                if derive_state(r.seq, &rows) != Some(DerivedState::Queued) {
                    continue;
                }
                let mut row = NewRow::new(at, Kind::Outcome, daemon_actor());
                row.of = Some(r.id.clone());
                row.state = Some(OutcomeState::Expired);
                row.reason = Some("restart".into());
                row.consent = Consent::Free;
                l.append(row).map_err(|e| e.to_string())?;
                n += 1;
            }
            Ok(n)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// One attempt: re-derive, expire, consult the switches, deliver.
    async fn run(&self, seq: u64, e: Entry, trig: Trigger) -> Step {
        let now = self.clock.now_unix();
        let rows = match self.read_rows().await {
            Ok(r) => r,
            // Unreadable ledger: keep holding; the TTL ends it later.
            Err(_) => return Step::Hold(e),
        };
        match derive_state(seq, &rows) {
            Some(DerivedState::Queued) => {}
            // Stopped or denied meanwhile: drop the text, append nothing.
            Some(other) => {
                return Step::Done(SubmitOutcome::Refused(other.as_wire()));
            }
            None => return Step::Done(SubmitOutcome::Refused("gone".into())),
        }
        if now - e.enq_at >= QUEUE_TTL_SECS {
            self.finish_row(&e, OutcomeState::Expired, Some("ttl"))
                .await;
            return Step::Done(SubmitOutcome::Refused("expired".into()));
        }
        if !self.switch.enabled().await {
            return self.refuse(&e, "dispatch-disabled").await;
        }
        let policy = PolicyView::from_rows(&rows);
        if policy.paused() {
            return self.refuse(&e, "dispatch-paused").await;
        }
        let mut scopes: Vec<String> = e.session.iter().cloned().collect();
        if let Op::PasteEnter { term_id, .. } | Op::Kill { term_id } = &e.op {
            scopes.extend(self.probe.gate(term_id).bound_session);
        }
        if scopes.iter().any(|s| policy.is_hands_off(s)) {
            return self.refuse(&e, "hands-off").await;
        }
        self.execute(e, trig).await
    }

    async fn delivered(&self, e: &Entry, term_id: Option<&str>) -> Step {
        if let Err(err) = self
            .append_outcome(&e.act_id, OutcomeState::Delivered, None, term_id)
            .await
        {
            tracing::warn!(act = %e.act_id, error = %err, "dispatch outcome append failed");
        }
        Step::Done(SubmitOutcome::Delivered)
    }

    async fn execute(&self, mut e: Entry, trig: Trigger) -> Step {
        let plan = match &e.op {
            Op::Launch {
                harness,
                cwd,
                resume_sid,
            } => Plan::Launch(RunnerRequest::Launch {
                harness: *harness,
                argv: None,
                resume_sid: resume_sid.clone(),
                cwd: cwd.clone(),
                cols: None,
                rows: None,
                env: None,
                exit_keys: None,
                handoff_from: None,
                renderer: None,
            }),
            Op::PasteEnter { term_id, text } => Plan::Paste(term_id.clone(), text.clone()),
            Op::Kill { term_id } => Plan::Kill(term_id.clone()),
        };
        match plan {
            Plan::Launch(req) => match self.runner.call(&req).await {
                Err(c) => self.refuse(&e, call_reason(c)).await,
                Ok(RunnerReply::Err { code, .. }) => self.refuse(&e, &map_code(&code)).await,
                Ok(RunnerReply::Ok { data }) => match data.get("id").and_then(|v| v.as_str()) {
                    Some(id) if !id.is_empty() => {
                        let id = id.to_string();
                        self.delivered(&e, Some(&id)).await
                    }
                    _ => self.refuse(&e, "runner-bad-reply").await,
                },
            },
            Plan::Kill(term) => {
                let req = RunnerRequest::Kill {
                    id: term.clone(),
                    grace_secs: None,
                };
                match self.runner.call(&req).await {
                    Err(c) => self.refuse(&e, call_reason(c)).await,
                    Ok(RunnerReply::Err { code, .. }) => self.refuse(&e, &map_code(&code)).await,
                    Ok(RunnerReply::Ok { .. }) => {
                        let _ = self
                            .runner
                            .call(&RunnerRequest::ViewerClose {
                                id: term.clone(),
                                viewer: SPA_VIEWER.to_string(),
                            })
                            .await;
                        self.delivered(&e, Some(&term)).await
                    }
                }
            }
            Plan::Paste(term, text) => {
                let facts = self.probe.gate(&term);
                if facts.blocked {
                    return self.refuse(&e, "target-blocked").await;
                }
                if trig == Trigger::Submit && facts.state == Some(LiveState::Working) {
                    return Step::Hold(e);
                }
                if !e.pasted {
                    let _ = self
                        .runner
                        .call(&RunnerRequest::ViewerOpen {
                            id: term.clone(),
                            viewer: SPA_VIEWER.to_string(),
                        })
                        .await;
                    let req = RunnerRequest::Paste {
                        id: term.clone(),
                        viewer: SPA_VIEWER.to_string(),
                        text,
                    };
                    match self.runner.call(&req).await {
                        Err(c) => return self.refuse(&e, call_reason(c)).await,
                        Ok(RunnerReply::Err { code, .. }) => {
                            if is_busy(&code) {
                                return Step::Hold(e);
                            }
                            return self.refuse(&e, &map_code(&code)).await;
                        }
                        Ok(RunnerReply::Ok { .. }) => e.pasted = true,
                    }
                }
                let req = RunnerRequest::Enter {
                    id: term.clone(),
                    viewer: SPA_VIEWER.to_string(),
                    blocked: false,
                    from_composer: true,
                };
                match self.runner.call(&req).await {
                    Err(c) => self.refuse(&e, call_reason(c)).await,
                    Ok(RunnerReply::Err { code, .. }) => {
                        if is_busy(&code) {
                            return Step::Hold(e);
                        }
                        // The paste landed: the text stays in the input
                        // line and no cleanup key is sent.
                        self.refuse(&e, &map_code(&code)).await
                    }
                    Ok(RunnerReply::Ok { .. }) => self.delivered(&e, Some(&term)).await,
                }
            }
        }
    }
}

fn is_busy(code: &str) -> bool {
    matches!(code, "busy" | "busy-pty")
}

fn call_reason(c: CallError) -> &'static str {
    match c {
        CallError::Unavailable => "runner-unavailable",
        CallError::BadReply => "runner-bad-reply",
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::paths::KbPaths;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

    type Script =
        Box<dyn Fn(&RunnerRequest) -> Option<Result<RunnerReply, CallError>> + Send + Sync>;

    struct FakeRunner {
        calls: Mutex<Vec<RunnerRequest>>,
        script: Mutex<Script>,
        queued: Mutex<VecDeque<Result<RunnerReply, CallError>>>,
    }

    impl FakeRunner {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::new(Vec::new()),
                script: Mutex::new(Box::new(|_| None)),
                queued: Mutex::new(VecDeque::new()),
            })
        }
        fn set(&self, f: Script) {
            *self.script.lock().unwrap() = f;
        }
        fn ops(&self) -> Vec<String> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .map(|r| match r {
                    RunnerRequest::Launch { .. } => "launch",
                    RunnerRequest::Paste { .. } => "paste",
                    RunnerRequest::Enter { .. } => "enter",
                    RunnerRequest::Kill { .. } => "kill",
                    RunnerRequest::ViewerOpen { .. } => "viewer_open",
                    RunnerRequest::ViewerClose { .. } => "viewer_close",
                    _ => "other",
                })
                .map(String::from)
                .collect()
        }
        fn pasted_texts(&self) -> Vec<String> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter_map(|r| match r {
                    RunnerRequest::Paste { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        }
    }

    fn ok(data: serde_json::Value) -> Result<RunnerReply, CallError> {
        Ok(RunnerReply::Ok { data })
    }

    fn err(code: &str) -> Result<RunnerReply, CallError> {
        Ok(RunnerReply::Err {
            code: code.into(),
            message: "m".into(),
        })
    }

    impl DeliveryRunner for FakeRunner {
        fn call<'a>(
            &'a self,
            req: &'a RunnerRequest,
        ) -> BoxFuture<'a, Result<RunnerReply, CallError>> {
            self.calls.lock().unwrap().push(req.clone());
            let scripted = (self.script.lock().unwrap())(req);
            let queued = self.queued.lock().unwrap().pop_front();
            let reply = scripted.or(queued).unwrap_or_else(|| match req {
                RunnerRequest::Launch { .. } => ok(serde_json::json!({"id": "t-new"})),
                _ => ok(serde_json::json!({})),
            });
            Box::pin(async move { reply })
        }
    }

    #[derive(Default)]
    struct FakeProbe(Mutex<TargetFacts>);
    impl TargetProbe for FakeProbe {
        fn gate(&self, _t: &str) -> TargetFacts {
            self.0.lock().unwrap().clone()
        }
    }

    struct FakeSwitch(AtomicBool);
    impl DispatchSwitch for FakeSwitch {
        fn enabled(&self) -> BoxFuture<'_, bool> {
            let v = self.0.load(Ordering::SeqCst);
            Box::pin(async move { v })
        }
    }

    struct FakeClock(AtomicI64);
    impl Clock for FakeClock {
        fn now_unix(&self) -> i64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    struct Rig {
        _tmp: tempfile::TempDir,
        ledger: Arc<DispatchLedger>,
        runner: Arc<FakeRunner>,
        probe: Arc<FakeProbe>,
        switch: Arc<FakeSwitch>,
        clock: Arc<FakeClock>,
        svc: DeliveryService,
    }

    fn rig() -> Rig {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "daemon");
        let ledger = Arc::new(DispatchLedger::open(&paths).unwrap());
        let runner = FakeRunner::new();
        let probe = Arc::new(FakeProbe::default());
        let switch = Arc::new(FakeSwitch(AtomicBool::new(true)));
        let clock = Arc::new(FakeClock(AtomicI64::new(1_000)));
        let svc = DeliveryService::new(
            ledger.clone(),
            runner.clone(),
            probe.clone(),
            switch.clone(),
            clock.clone(),
        );
        Rig {
            _tmp: tmp,
            ledger,
            runner,
            probe,
            switch,
            clock,
            svc,
        }
    }

    fn sender() -> Actor {
        Actor {
            kind: FromKind::Session,
            id: "s-1".into(),
            harness: "claude".into(),
            strength: Strength::Claimed,
        }
    }

    fn target(sid: &str) -> Target {
        Target {
            session_id: Some(sid.into()),
            term_id: Some("t-1".into()),
            ..Target::default()
        }
    }

    impl Rig {
        fn act(&self, kind: Kind, consent: Consent, body: Option<&str>) -> u64 {
            let mut n = NewRow::new(900, kind, sender());
            n.consent = consent;
            n.body_raw = body;
            n.to = Some(target("sess-1"));
            self.ledger.append(n).unwrap().seq
        }
        fn send(&self, body: &str) -> u64 {
            self.act(Kind::Send, Consent::Free, Some(body))
        }
        fn policy(&self, reason: &str, sid: Option<&str>) {
            let mut n = NewRow::new(900, Kind::Policy, sender());
            n.reason = Some(reason.into());
            n.to = sid.map(target);
            n.consent = Consent::Free;
            self.ledger.append(n).unwrap();
        }
        fn rows(&self) -> Vec<Row> {
            self.ledger.read_rows().unwrap()
        }
        fn state(&self, seq: u64) -> String {
            derive_state(seq, &self.rows()).unwrap().as_wire()
        }
        /// (kind, outcome state, reason) of every row after the first `n`.
        fn tail(&self, skip: usize) -> Vec<(Kind, Option<OutcomeState>, Option<String>)> {
            self.rows()
                .iter()
                .skip(skip)
                .map(|r| (r.kind, r.state, r.reason.clone()))
                .collect()
        }
        fn set_state(&self, st: Option<LiveState>, blocked: bool) {
            let mut g = self.probe.0.lock().unwrap();
            g.state = st;
            g.blocked = blocked;
            g.bound_session = Some("sess-1".into());
        }
    }

    fn paste_op(text: &str) -> Op {
        Op::PasteEnter {
            term_id: "t-1".into(),
            text: text.into(),
        }
    }

    #[tokio::test]
    async fn paste_and_enter_delivers_with_outcome_order() {
        let r = rig();
        let seq = r.send("hello");
        let out = r.svc.submit(seq, paste_op("hello")).await.unwrap();
        assert_eq!(out, SubmitOutcome::Delivered);
        assert_eq!(r.runner.ops(), ["viewer_open", "paste", "enter"]);
        assert_eq!(r.runner.pasted_texts(), ["hello"]);
        assert_eq!(
            r.tail(0).iter().map(|t| (t.0, t.1)).collect::<Vec<_>>(),
            vec![
                (Kind::Send, None),
                (Kind::Outcome, Some(OutcomeState::Queued)),
                (Kind::Outcome, Some(OutcomeState::Delivered)),
            ]
        );
        assert_eq!(r.state(seq), "delivered");
        let rows = r.rows();
        let o = rows.last().unwrap();
        assert_eq!(o.from.id, "daemon");
        assert_eq!(o.of.as_deref(), Some(rows[0].id.as_str()));
    }

    #[tokio::test]
    async fn launch_records_the_runner_id() {
        let r = rig();
        let seq = r.act(Kind::Start, Consent::Free, None);
        let op = Op::Launch {
            harness: Harness::Claude,
            cwd: "/tmp/x".into(),
            resume_sid: None,
        };
        assert_eq!(
            r.svc.submit(seq, op).await.unwrap(),
            SubmitOutcome::Delivered
        );
        assert_eq!(r.runner.ops(), ["launch"]);
        let rows = r.rows();
        let d = rows.last().unwrap();
        assert_eq!(d.state, Some(OutcomeState::Delivered));
        assert_eq!(d.to.as_ref().unwrap().term_id.as_deref(), Some("t-new"));
    }

    #[tokio::test]
    async fn launch_reply_without_id_is_bad_reply() {
        let r = rig();
        r.runner.set(Box::new(|_| Some(ok(serde_json::json!({})))));
        let seq = r.act(Kind::Start, Consent::Free, None);
        let op = Op::Launch {
            harness: Harness::Codex,
            cwd: "/tmp/x".into(),
            resume_sid: None,
        };
        assert_eq!(
            r.svc.submit(seq, op).await.unwrap(),
            SubmitOutcome::Refused("runner-bad-reply".into())
        );
        assert_eq!(r.state(seq), "refused:runner-bad-reply");
    }

    #[tokio::test]
    async fn kill_delivers_and_skips_the_blocked_check() {
        let r = rig();
        r.set_state(Some(LiveState::Waiting), true);
        let seq = r.act(Kind::Stop, Consent::Free, None);
        let out = r
            .svc
            .submit(
                seq,
                Op::Kill {
                    term_id: "t-1".into(),
                },
            )
            .await
            .unwrap();
        assert_eq!(out, SubmitOutcome::Delivered);
        assert_eq!(r.runner.ops(), ["kill", "viewer_close"]);
    }

    #[tokio::test]
    async fn blocked_probe_refuses_without_paste() {
        let r = rig();
        r.set_state(Some(LiveState::Waiting), true);
        let seq = r.send("hello");
        let out = r.svc.submit(seq, paste_op("hello")).await.unwrap();
        assert_eq!(out, SubmitOutcome::Refused("target-blocked".into()));
        assert!(
            r.runner.ops().is_empty(),
            "nothing typed: {:?}",
            r.runner.ops()
        );
        assert_eq!(r.state(seq), "refused:target-blocked");
        assert_eq!(
            r.tail(1).iter().map(|t| t.1).collect::<Vec<_>>(),
            vec![Some(OutcomeState::Queued), Some(OutcomeState::Refused)]
        );
    }

    #[tokio::test]
    async fn blocked_runner_code_refuses() {
        let r = rig();
        r.runner.set(Box::new(|q| match q {
            RunnerRequest::Paste { .. } => Some(err("blocked")),
            _ => None,
        }));
        let seq = r.send("hello");
        let out = r.svc.submit(seq, paste_op("hello")).await.unwrap();
        assert_eq!(out, SubmitOutcome::Refused("target-blocked".into()));
        assert!(!r.runner.ops().contains(&"enter".to_string()));
    }

    #[tokio::test]
    async fn runner_codes_map_to_reasons() {
        for (code, want) in [
            ("paste-only", "paste-only"),
            ("grid-owned", "grid-owned"),
            ("no-session", "target-gone"),
            ("not-found", "target-gone"),
            ("multi-line-refused", "multi-line-refused"),
            ("weird", "runner-weird"),
            ("Bad Code!", "runner-unknown"),
        ] {
            let r = rig();
            let c = code.to_string();
            r.runner.set(Box::new(move |q| match q {
                RunnerRequest::Paste { .. } => Some(err(&c)),
                _ => None,
            }));
            let seq = r.send("x");
            let out = r.svc.submit(seq, paste_op("x")).await.unwrap();
            assert_eq!(out, SubmitOutcome::Refused(want.into()), "{code}");
        }
    }

    #[tokio::test]
    async fn busy_probe_holds_then_turn_end_delivers() {
        let r = rig();
        r.set_state(Some(LiveState::Working), false);
        let seq = r.send("later");
        assert_eq!(
            r.svc.submit(seq, paste_op("later")).await.unwrap(),
            SubmitOutcome::Held
        );
        assert!(r.runner.ops().is_empty());
        assert_eq!(r.state(seq), "queued");
        // The beat is the authority: the registry may still say working.
        let out = r.svc.on_turn_end("sess-1").await;
        assert_eq!(out, vec![(seq, SubmitOutcome::Delivered)]);
        assert_eq!(r.runner.pasted_texts(), ["later"]);
        assert_eq!(
            r.tail(0).iter().map(|t| (t.0, t.1)).collect::<Vec<_>>(),
            vec![
                (Kind::Send, None),
                (Kind::Outcome, Some(OutcomeState::Queued)),
                (Kind::Outcome, Some(OutcomeState::Delivered)),
            ]
        );
    }

    #[tokio::test]
    async fn turn_end_for_another_session_leaves_the_entry_held() {
        let r = rig();
        r.set_state(Some(LiveState::Working), false);
        let seq = r.send("later");
        r.svc.submit(seq, paste_op("later")).await.unwrap();
        assert!(r.svc.on_turn_end("other-session").await.is_empty());
        assert_eq!(r.state(seq), "queued");
    }

    #[tokio::test]
    async fn busy_after_paste_retries_enter_only() {
        let r = rig();
        r.runner.queued.lock().unwrap().extend([
            ok(serde_json::json!({})),
            ok(serde_json::json!({})),
            err("busy"),
        ]);
        let seq = r.send("once");
        assert_eq!(
            r.svc.submit(seq, paste_op("once")).await.unwrap(),
            SubmitOutcome::Held
        );
        assert_eq!(r.runner.ops(), ["viewer_open", "paste", "enter"]);
        let out = r.svc.on_turn_end("sess-1").await;
        assert_eq!(out, vec![(seq, SubmitOutcome::Delivered)]);
        assert_eq!(r.runner.pasted_texts(), ["once"], "never pasted twice");
        assert_eq!(r.runner.ops(), ["viewer_open", "paste", "enter", "enter"]);
    }

    #[tokio::test]
    async fn runner_busy_on_paste_holds_with_no_extra_row() {
        let r = rig();
        r.runner.set(Box::new(|q| match q {
            RunnerRequest::Paste { .. } => Some(err("busy-pty")),
            _ => None,
        }));
        let seq = r.send("x");
        assert_eq!(
            r.svc.submit(seq, paste_op("x")).await.unwrap(),
            SubmitOutcome::Held
        );
        assert_eq!(r.rows().len(), 2, "act + queued only");
    }

    #[tokio::test]
    async fn busy_to_ttl_expires_via_sweep() {
        let r = rig();
        r.set_state(Some(LiveState::Working), false);
        let seq = r.send("never");
        r.svc.submit(seq, paste_op("never")).await.unwrap();
        r.clock
            .0
            .store(1_000 + QUEUE_TTL_SECS - 1, Ordering::SeqCst);
        assert!(r.svc.sweep().await.is_empty(), "not yet");
        r.clock.0.store(1_000 + QUEUE_TTL_SECS, Ordering::SeqCst);
        let out = r.svc.sweep().await;
        assert_eq!(out, vec![(seq, SubmitOutcome::Refused("expired".into()))]);
        assert_eq!(r.state(seq), "expired");
        let rows = r.rows();
        assert_eq!(rows.last().unwrap().reason.as_deref(), Some("ttl"));
        assert!(r.runner.ops().is_empty());
        // The text is gone: a later turn_end finds nothing.
        assert!(r.svc.on_turn_end("sess-1").await.is_empty());
    }

    #[tokio::test]
    async fn the_attempt_itself_expires_past_ttl() {
        let r = rig();
        r.set_state(Some(LiveState::Working), false);
        let seq = r.send("late");
        r.svc.submit(seq, paste_op("late")).await.unwrap();
        r.clock
            .0
            .store(1_000 + QUEUE_TTL_SECS + 5, Ordering::SeqCst);
        let out = r.svc.on_turn_end("sess-1").await;
        assert_eq!(out, vec![(seq, SubmitOutcome::Refused("expired".into()))]);
        assert!(r.runner.ops().is_empty(), "expired text is never typed");
    }

    #[tokio::test]
    async fn runner_unreachable_and_bad_reply_refuse() {
        for (call, want) in [
            (CallError::Unavailable, "runner-unavailable"),
            (CallError::BadReply, "runner-bad-reply"),
        ] {
            let r = rig();
            r.runner.set(Box::new(move |q| match q {
                RunnerRequest::Paste { .. } => Some(Err(call)),
                _ => None,
            }));
            let seq = r.send("x");
            let out = r.svc.submit(seq, paste_op("x")).await.unwrap();
            assert_eq!(out, SubmitOutcome::Refused(want.into()));
            assert_eq!(r.state(seq), format!("refused:{want}"));
        }
    }

    #[tokio::test]
    async fn restart_expires_queued_acts_only() {
        let r = rig();
        r.set_state(Some(LiveState::Working), false);
        let held = r.send("held");
        r.svc.submit(held, paste_op("held")).await.unwrap();
        let pending = r.act(Kind::Send, Consent::Operator, Some("wait"));
        let done = r.send("done");
        r.set_state(None, false);
        r.svc.submit(done, paste_op("done")).await.unwrap();
        // A brand new service over the same ledger: the queue is gone.
        let svc2 = DeliveryService::new(
            r.ledger.clone(),
            r.runner.clone(),
            r.probe.clone(),
            r.switch.clone(),
            r.clock.clone(),
        );
        assert_eq!(svc2.expire_on_boot().await.unwrap(), 1);
        assert_eq!(r.state(held), "expired");
        assert_eq!(r.state(pending), "pending-operator");
        assert_eq!(r.state(done), "delivered");
        assert_eq!(r.rows().last().unwrap().reason.as_deref(), Some("restart"));
        assert!(svc2.on_turn_end("sess-1").await.is_empty());
        assert_eq!(svc2.expire_on_boot().await.unwrap(), 0, "idempotent");
    }

    #[tokio::test]
    async fn pending_operator_and_unknown_acts_are_refused_without_rows() {
        let r = rig();
        let pending = r.act(Kind::Send, Consent::Operator, Some("wait"));
        let before = r.rows().len();
        assert_eq!(
            r.svc.submit(pending, paste_op("wait")).await,
            Err(SubmitError::NotApproved)
        );
        assert_eq!(
            r.svc.submit(999, paste_op("x")).await,
            Err(SubmitError::NotQueued)
        );
        assert_eq!(r.rows().len(), before);
        assert!(r.runner.ops().is_empty());
        // An already delivered act is not queued again.
        let s = r.send("a");
        r.svc.submit(s, paste_op("a")).await.unwrap();
        assert_eq!(
            r.svc.submit(s, paste_op("a")).await,
            Err(SubmitError::NotQueued)
        );
    }

    #[tokio::test]
    async fn held_act_cannot_be_submitted_twice() {
        let r = rig();
        r.set_state(Some(LiveState::Working), false);
        let seq = r.send("x");
        r.svc.submit(seq, paste_op("x")).await.unwrap();
        assert_eq!(
            r.svc.submit(seq, paste_op("x")).await,
            Err(SubmitError::NotQueued)
        );
        assert_eq!(r.rows().len(), 2);
    }

    #[tokio::test]
    async fn disabled_paused_and_hands_off_refuse_before_every_attempt() {
        // disabled
        let r = rig();
        r.switch.0.store(false, Ordering::SeqCst);
        let seq = r.send("x");
        assert_eq!(
            r.svc.submit(seq, paste_op("x")).await.unwrap(),
            SubmitOutcome::Refused("dispatch-disabled".into())
        );
        assert!(r.runner.ops().is_empty());
        assert_eq!(r.state(seq), "refused:dispatch-disabled");

        // paused, then unpaused
        let r = rig();
        r.policy("pause", None);
        let seq = r.send("x");
        assert_eq!(
            r.svc.submit(seq, paste_op("x")).await.unwrap(),
            SubmitOutcome::Refused("dispatch-paused".into())
        );
        r.policy("unpause", None);
        let seq2 = r.send("y");
        assert_eq!(
            r.svc.submit(seq2, paste_op("y")).await.unwrap(),
            SubmitOutcome::Delivered
        );

        // hands-off for one session only, lifted by hands-on
        let r = rig();
        r.policy("hands-off", Some("sess-1"));
        let seq = r.send("x");
        assert_eq!(
            r.svc.submit(seq, paste_op("x")).await.unwrap(),
            SubmitOutcome::Refused("hands-off".into())
        );
        r.policy("hands-off", Some("sess-other"));
        r.policy("hands-on", Some("sess-1"));
        let seq2 = r.send("y");
        assert_eq!(
            r.svc.submit(seq2, paste_op("y")).await.unwrap(),
            SubmitOutcome::Delivered
        );
    }

    #[tokio::test]
    async fn switches_are_consulted_again_on_retry() {
        let r = rig();
        r.set_state(Some(LiveState::Working), false);
        let seq = r.send("x");
        r.svc.submit(seq, paste_op("x")).await.unwrap();
        r.policy("pause", None);
        let out = r.svc.on_turn_end("sess-1").await;
        assert_eq!(
            out,
            vec![(seq, SubmitOutcome::Refused("dispatch-paused".into()))]
        );
        assert!(r.runner.ops().is_empty());
        assert_eq!(r.state(seq), "refused:dispatch-paused");
    }

    #[tokio::test]
    async fn stop_while_held_drops_the_text_and_appends_nothing() {
        let r = rig();
        r.set_state(Some(LiveState::Working), false);
        let seq = r.send("x");
        r.svc.submit(seq, paste_op("x")).await.unwrap();
        let act_id = r.rows()[0].id.clone();
        let mut stop = NewRow::new(950, Kind::Stop, sender());
        stop.of = Some(act_id);
        stop.consent = Consent::Free;
        r.ledger.append(stop).unwrap();
        let before = r.rows().len();
        let out = r.svc.on_turn_end("sess-1").await;
        assert_eq!(out, vec![(seq, SubmitOutcome::Refused("cancelled".into()))]);
        assert!(r.runner.ops().is_empty());
        assert_eq!(r.rows().len(), before, "no further rows");
        assert!(r.svc.on_turn_end("sess-1").await.is_empty(), "text dropped");
    }

    #[tokio::test]
    async fn concurrent_turn_end_and_sweep_yield_one_terminal_row() {
        let r = rig();
        r.set_state(Some(LiveState::Working), false);
        let seq = r.send("x");
        r.svc.submit(seq, paste_op("x")).await.unwrap();
        r.clock.0.store(1_000 + QUEUE_TTL_SECS, Ordering::SeqCst);
        let (a, b) = tokio::join!(r.svc.on_turn_end("sess-1"), r.svc.sweep());
        assert_eq!(a.len() + b.len(), 1, "exactly one side owned the entry");
        let terminal = r
            .rows()
            .iter()
            .filter(|x| {
                matches!(
                    x.state,
                    Some(OutcomeState::Expired | OutcomeState::Refused | OutcomeState::Delivered)
                )
            })
            .count();
        assert_eq!(terminal, 1);
    }

    #[test]
    fn debug_never_prints_the_text() {
        let secret = "SENTINEL-TEXT-1234";
        let op = paste_op(secret);
        let e = Entry {
            act_id: "d-1".into(),
            op: paste_op(secret),
            enq_at: 1,
            pasted: false,
            session: None,
        };
        let s = format!("{op:?} {e:?}");
        assert!(!s.contains(secret), "{s}");
        assert!(s.contains("text_len"));
    }

    // -- no raw text on disk or in logs ------------------------------------

    #[derive(Clone)]
    struct LogBuf(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for LogBuf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogBuf {
        type Writer = LogBuf;
        fn make_writer(&'a self) -> LogBuf {
            self.clone()
        }
    }

    fn walk(dir: &std::path::Path, needle: &[u8], hits: &mut Vec<String>) {
        for ent in std::fs::read_dir(dir).unwrap().flatten() {
            let p = ent.path();
            if p.is_dir() {
                walk(&p, needle, hits);
            } else if let Ok(bytes) = std::fs::read(&p) {
                if bytes.windows(needle.len()).any(|w| w == needle) {
                    hits.push(p.display().to_string());
                }
            }
        }
    }

    #[tokio::test]
    async fn raw_text_never_reaches_disk_or_logs() {
        let buf = LogBuf(Arc::new(Mutex::new(Vec::new())));
        let sub = tracing_subscriber::fmt()
            .with_writer(buf.clone())
            .with_max_level(tracing::Level::TRACE)
            .finish();
        let _g = tracing::subscriber::set_default(sub);

        let sentinel = format!("ghp_{}", "a1B2c3D4e5".repeat(4).get(..36).unwrap());
        let text = format!("please use {sentinel} now");
        let r = rig();

        // Held path, then expired.
        r.set_state(Some(LiveState::Working), false);
        let held = r.send(&text);
        r.svc.submit(held, paste_op(&text)).await.unwrap();
        // Delivered path (second act, target idle).
        r.set_state(None, false);
        let sent = r.send(&text);
        assert_eq!(
            r.svc.submit(sent, paste_op(&text)).await.unwrap(),
            SubmitOutcome::Delivered
        );
        // Refused path (runner failure) and expiry of the held one.
        r.runner.set(Box::new(|q| match q {
            RunnerRequest::Paste { .. } => Some(err("weird")),
            _ => None,
        }));
        let failing = r.send(&text);
        r.svc.submit(failing, paste_op(&text)).await.unwrap();
        r.clock.0.store(1_000 + QUEUE_TTL_SECS, Ordering::SeqCst);
        r.svc.sweep().await;

        // Delivery is raw: the fake runner got the text verbatim.
        assert!(r.runner.pasted_texts().iter().all(|t| t == &text));
        assert!(!r.runner.pasted_texts().is_empty());

        let mut hits = Vec::new();
        walk(r._tmp.path(), sentinel.as_bytes(), &mut hits);
        assert!(hits.is_empty(), "sentinel on disk: {hits:?}");
        let log = buf.0.lock().unwrap().clone();
        assert!(!log.is_empty(), "the capture saw log output");
        assert!(
            !String::from_utf8_lossy(&log).contains(&sentinel),
            "sentinel in logs"
        );
        // Sanity: the ledger copy is scrubbed, not absent.
        let bodies: Vec<String> = r
            .rows()
            .iter()
            .filter_map(|x| x.body.as_ref().map(|b| b.scrubbed.clone()))
            .collect();
        assert!(!bodies.is_empty());
    }
}
