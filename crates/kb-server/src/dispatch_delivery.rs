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
//!   reserves the act's seq in the in-memory active set FIRST (a second
//!   submit for a seq that is active, held, delivered or terminal is refused
//!   `NotQueued` with no row), then re-reads the ledger, requires the derived
//!   state to be `queued`, appends an `outcome{queued}` row and only then
//!   touches the runner. Every later step appends exactly one `outcome` row:
//!   `delivered`, `refused:<reason>` or `expired` (`ttl` or `restart`). The
//!   service NEVER appends `cancelled`: a `stop` row written elsewhere
//!   derives that state, and a held entry whose act was stopped (or denied)
//!   meanwhile just drops its text and appends nothing.
//! - Raw text lives only in an in-memory queue keyed by act seq. It is never
//!   written to disk, a log, an event or an index: the ledger holds the
//!   scrubbed copy the CALLER appended, this module formats no text and no
//!   `RunnerRequest` into any `tracing` call or error string, and the
//!   hand-written `Debug` of [`Op`] and the queue entry prints lengths and
//!   ids only.
//! - DISPDRAFT: ONE Ctrl-U (`0x15`) goes out on the hidden viewer before
//!   EVERY paste of dispatch text, in the same attempt, so an operator's
//!   unsent draft in that terminal is discarded rather than submitted glued
//!   in front of the text. A failed Ctrl-U pastes nothing (the terminal is
//!   marked dirty, the act ends `refused:input-dirty`); an Enter-only retry
//!   and an answer key send none.
//! - DRAFTQ: with `[dispatch] draft_guard = "hold"` the daemon does NOT
//!   clear or paste into a terminal whose operator typed within
//!   [`OPERATOR_QUIET_SECS`] (the daemon's own relay of browser input
//!   frames, never pane text): no Esc, no Ctrl-U, no paste. The act stays
//!   `queued`, one `queued` outcome row with reason `held:operator-typing`
//!   is appended the first time, and the entry is retried every
//!   [`DeliveryService::tick`] and at the target's `turn_end` until the
//!   terminal is quiet or the queue TTL expires it. `clear` (the default)
//!   never consults the signal. An Enter-only retry, an answer key, `Kill`
//!   and `Launch` are never held.
//! - While a message the operator marked "send when done" is going into a
//!   terminal, nothing of ours goes there, whatever woke the act: it is held
//!   and tried again every tick ([`TargetFacts::operator_sending`]). The other
//!   way round that sender waits while text of ours may stand in the line
//!   ([`DeliveryService::has_text_in`]).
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
//! `Op::Start` (kbt2 DISP22) launches a harness through the runner and keeps
//! the act `queued` while the first prompt waits for READINESS: the child's
//! `start` beat has bound a session to the terminal (seen by polling the
//! probe on [`DeliveryService::tick`]), the binding is not `blocked`, and the
//! terminal has been QUIET for [`START_SETTLE_SECS`] (measured from the later
//! of the first sight of the binding and the session's last beat). The
//! derived live state is deliberately NOT a condition: a `start` beat holds
//! the session `Working` for the whole stall window (45 minutes) although a
//! fresh session is idle at its prompt, so "not working" could never be true
//! for a new session (the live spike pasted a first prompt within seconds of
//! the SessionStart beat). A blocked target (a trust dialog shows first in a
//! new hooked folder: it needs Down+Enter, which nothing here ever sends) or
//! `refused:target-blocked`. A terminal that never became ready within
//! [`START_READY_SECS`] (no verified binding, or bound but never settled)
//! ends `refused:not-ready` — nothing was blocked — with the terminal id on the ledger
//! outcome row (the read routes do not expose it); the terminal is left
//! running for the operator.
//!
//! DISPBIND: right after a successful launch the terminal is made known to
//! the directory the beat binding verifies against (the launch reply's pane
//! pid, else a runner `list` refresh, which the 1 s guard may defer by up to
//! a second), and a held start nudges the same
//! refresh every tick, so the child's single `start` beat can bind without a
//! browser ever listing terminals.
//! A positional-prompt launch is unobserved. The `[kb-dispatch d-N ...]`
//! marker line is composed by the caller; this service pastes exactly the
//! text it is given.
//!
//! `Op::PasteEnter` for a `send` or `reply` (kbt2 DISP23): the act's
//! `to.session_id` scopes hands-off and the stopped-chain check
//! ([`kb_core::dispatch::stopped_sessions`], refused `target-stopped`).
//! [`DeliveryService::cancel`] drops a held text when a `stop` row is
//! written for it. [`DeliveryService::on_beat`] appends ONE
//! `outcome{seen, reason: "unconfirmed"}` per delivered act at the target's
//! next `prompt` or `turn_end` beat (the beat carries no prompt text, so our
//! message cannot be told from the operator typing); the list of acts it is
//! waiting on is memory only and a restart drops it.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex};

use futures::future::BoxFuture;
use kb_core::config::DraftGuard;
use kb_core::dispatch::{
    derive_state, Actor, Consent, DerivedState, DispatchLedger, FromKind, Kind, NewRow,
    OutcomeState, Row, Strength, Target, BODY_MAX_BYTES, PENDING_EXPIRY_SECS, QUEUE_TTL_SECS,
};
use kb_core::sessions::live::LiveState;

use crate::state::KbHandles;
use crate::terminal::binding::is_valid_term_id;
use crate::terminal::runner_client::RunnerError;
use crate::terminal::wire::{Harness, KeyInput, RunnerReply, RunnerRequest};

/// The hidden-client viewer the relay uses for every input call.
const SPA_VIEWER: &str = "spa";

/// Base64 of Ctrl-U (`0x15`): clears the input line. Sent once before EVERY
/// paste of dispatch text (DISPDRAFT: an operator's unsent draft is
/// discarded) and as the cleanup after a refused delivery left the line
/// filled (DISPFIX3).
const CTRL_U_B64: &str = "FQ==";

/// Seconds the child's binding must have been seen (not blocked, not
/// working) before the first prompt of a `start` is pasted.
pub const START_SETTLE_SECS: i64 = 3;
/// Seconds after launch within which a `start` terminal must become ready,
/// else the act ends `refused:not-ready` (a blocked target ends
/// `refused:target-blocked` at once). Assumed, not measured beyond one
/// production SessionStart beat 2 s after launch: 60 s leaves room for a
/// heavy SessionStart hook (the beat itself is delayed by it) plus the
/// 3 s settle; a slower host would need a config key, not a larger constant.
pub const START_READY_SECS: i64 = 60;

/// DISPSLASH: seconds after a delivered slash command during which the next
/// delivery to the same terminal is held. The daemon cannot see whether the
/// command opened a panel that swallows input; a `prompt` or `turn_end` beat
/// strictly after the delivery proves the target took input again and ends
/// the hold at once. Past this window the held act is delivered anyway, with
/// reason `unconfirmed-after-slash` so the board says it may not have landed.
/// The daemon never sends `Esc` on its own initiative. Assumed, not measured.
pub const SLASH_SETTLE_SECS: i64 = 20;

/// DRAFTQ: with `draft_guard = "hold"`, how many seconds after the
/// operator's last input on a terminal delivery stays hands off. A chosen
/// value, not a measured one.
pub const OPERATOR_QUIET_SECS: i64 = 20;

/// DRAFTQ: the ledger reason of the one `queued` row a held act gets. It is
/// part of the reason vocabulary documented in docs/http-api.md and
/// docs/cli.md; keep the three copies in lock-step.
pub const HELD_OPERATOR_TYPING: &str = "held:operator-typing";

/// DISPINT: an interrupt whose `Esc` went out and whose text was still not
/// submitted this many seconds later is given up as `refused:
/// interrupt-not-confirmed` (after one Ctrl-U cleanup), never left `queued`.
pub const INTERRUPT_SETTLE_SECS: i64 = 60;

/// Act kinds the service can find `queued` at boot.
const ACT_KINDS: [Kind; 8] = [
    Kind::Start,
    Kind::Send,
    Kind::Resume,
    Kind::Ask,
    Kind::Reply,
    Kind::Stop,
    Kind::Answer,
    Kind::Interrupt,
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
    /// Unix seconds of the bound session's last beat.
    pub last_activity_unix: Option<i64>,
    /// DRAFTQ: unix seconds of the operator's last input on this terminal
    /// (the daemon's own relay; `None` = never seen).
    pub last_operator_input_unix: Option<i64>,
    /// The daemon is writing a message of the operator into this terminal
    /// ("send when done"): not one key of ours may go there meanwhile.
    pub operator_sending: bool,
}

/// The target probe seam (the live registry's `term_gate`).
pub trait TargetProbe: Send + Sync {
    /// Facts about `term_id` right now.
    fn gate(&self, term_id: &str) -> TargetFacts;

    /// DISPBIND: make a just-launched terminal known to the binding
    /// directory. `pane_pid` is the launch reply's pane pid; without one a
    /// runner `list` refresh runs instead. Default: nothing.
    fn seed_term<'a>(&'a self, _term_id: &'a str, _pane_pid: Option<i64>) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }

    /// The terminal was ended on purpose, so a restart right after did not take
    /// it. Default: nothing.
    fn killed(&self, _term_id: &str) {}

    /// DISPBIND: refresh the binding directory from the runner (rate-limited
    /// by the shared 1 s guard). Default: nothing.
    fn refresh(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    /// DISPBIND2: bind a terminal THIS daemon launched to its session by the
    /// runner's pane pid (the launch reply's, else the directory's), with no
    /// further beat. Binds only when exactly one live row of `harness`
    /// carries that pid and no terminal; never from a claim or a cwd.
    /// True when a session was bound. Default: nothing.
    fn bind_launched(&self, _term_id: &str, _harness: &str, _pane_pid: Option<i64>) -> bool {
        false
    }
}

/// The enablement seam: `[dispatch] enabled` AND `[terminal] enabled`.
pub trait DispatchSwitch: Send + Sync {
    /// Whether delivery is switched on.
    fn enabled(&self) -> BoxFuture<'_, bool>;

    /// DRAFTQ: `[dispatch] draft_guard`. Default: `clear`.
    fn draft_guard(&self) -> BoxFuture<'_, DraftGuard> {
        Box::pin(async { DraftGuard::Clear })
    }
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

/// Side effects a daemon wants on a service step. All default to nothing.
pub trait Hooks: Send + Sync {
    /// The runner confirmed the launch of act `act_id`; before anybody hears of
    /// it. `resumed`: the session that runs again in it.
    fn placing<'a>(
        &'a self,
        _act_id: &'a str,
        _resumed: Option<&'a str>,
        _term_id: &'a str,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }
    /// The runner confirmed a launch (`term.created` for the SPA).
    fn launched(&self, _term_id: &str, _harness: &str, _cols: u16, _rows: u16) {}
    /// A row was appended to the ledger (`dispatch.updated`, once per row).
    /// Runs on the blocking pool, right after the append.
    fn appended(&self, _row: &Row) {}
}

/// No side effects.
pub struct NoHooks;

impl Hooks for NoHooks {}

/// The real hooks: `term.created` and `dispatch.updated` on the bus.
pub struct LiveHooks(pub Arc<KbHandles>, pub Arc<DispatchLedger>);

impl Hooks for LiveHooks {
    /// The new terminal stands where the session does that it goes on from: the
    /// resumed one, or the sender when the daemon has verified it. A sender that
    /// only claims an id gives nothing, also when the operator said yes.
    fn placing<'a>(
        &'a self,
        act_id: &'a str,
        resumed: Option<&'a str>,
        term_id: &'a str,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let sender = || {
                let rows = self.1.read_rows().ok()?;
                let act = rows.into_iter().find(|r| r.id == act_id)?;
                let vouched = act.from.kind == FromKind::Session
                    && act.consent == Consent::Free
                    && crate::routes::dispatch_start::sender_verified(&self.0, &act.from.id);
                vouched.then_some(act.from.id)
            };
            use crate::terminal::{groups, order};
            // It runs either way, under its project then.
            if let Some(session) = resumed {
                order::started(&self.0, term_id, session, order::Start::GoesOn).await;
                let _ = groups::resumes(&self.0, session, term_id).await;
            } else if let Some(from) = sender() {
                let _ = groups::inherit(&self.0, &from, term_id).await;
            }
        })
    }
    fn launched(&self, term_id: &str, harness: &str, cols: u16, rows: u16) {
        crate::terminal::events::emit_created(&self.0, term_id, harness, cols, rows);
    }
    fn appended(&self, row: &Row) {
        if let Ok(rows) = self.1.read_rows() {
            crate::routes::dispatch_api::emit_updated(&self.0.bus, row, &rows);
        }
    }
}

/// What one audit line may carry about an act: ids and labels, never the
/// text and never a full path.
#[derive(Debug, Clone)]
pub struct AuditCtx {
    act_id: String,
    kind: String,
    from_kind: String,
    from_id: String,
    strength: String,
    harness: String,
    cwd_base: String,
}

impl AuditCtx {
    /// Reduce an act row to its audit facts.
    pub fn from_row(r: &Row) -> Self {
        let cap = |s: &str| s.chars().take(64).collect::<String>();
        AuditCtx {
            act_id: r.id.clone(),
            kind: format!("{:?}", r.kind).to_lowercase(),
            from_kind: format!("{:?}", r.from.kind).to_lowercase(),
            from_id: cap(&r.from.id),
            strength: match r.from.strength.effective() {
                Strength::Operator => "operator",
                _ => "claimed",
            }
            .to_string(),
            harness: r.to.as_ref().map(|t| cap(&t.harness)).unwrap_or_default(),
            cwd_base: r
                .to
                .as_ref()
                .map(|t| cap(&t.cwd_basename))
                .unwrap_or_default(),
        }
    }

    /// The one audit line per act, at its end. Free strings go through Debug
    /// so a control character cannot forge a second line.
    pub fn emit(&self, reason: &str) {
        tracing::info!(
            target: "kb_server::dispatch::audit",
            act = %self.act_id,
            kind = %self.kind,
            from_kind = %self.from_kind,
            from_id = ?self.from_id,
            strength = %self.strength,
            harness = ?self.harness,
            cwd_base = ?self.cwd_base,
            reason = ?reason,
            "dispatch act"
        );
    }
}

/// What [`DeliveryService::send_answer_key`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeySend {
    /// The runner took the key.
    Sent,
    /// This `(session, blocked_since)` already had its one key sequence.
    AlreadyAnswered,
    /// The registry no longer showed the dialog the tap was for: no key.
    Stale,
    /// The runner no longer knows the terminal.
    Gone,
    /// The runner refused with this (sanitized) code.
    Refused(String),
    /// The runner could not be reached or answered garbage.
    Unavailable,
}

/// The real runner: the relay's `UnixRunner`, built per call from config.
pub struct LiveRunner(pub Arc<KbHandles>);

impl DeliveryRunner for LiveRunner {
    fn call<'a>(&'a self, req: &'a RunnerRequest) -> BoxFuture<'a, Result<RunnerReply, CallError>> {
        Box::pin(async move {
            let runner = crate::routes::terms::runner_for(&self.0).await;
            let with_look;
            let req = if matches!(req, RunnerRequest::Launch { .. }) {
                with_look = crate::terminal::look::with_last(&self.0, req.clone()).await;
                &with_look
            } else {
                req
            };
            let reply = runner.call(req).await.map_err(|e| match e {
                RunnerError::Unavailable | RunnerError::Timeout => CallError::Unavailable,
                RunnerError::TooLarge | RunnerError::BadReply => CallError::BadReply,
            });
            // A page that starts the same session right after must see this one.
            if let (
                RunnerRequest::Launch {
                    harness,
                    resume_sid: Some(sid),
                    ..
                },
                Ok(RunnerReply::Ok { data }),
            ) = (req, &reply)
            {
                if let Some(id) = data.get("id").and_then(|v| v.as_str()) {
                    crate::terminal::holders::note_start(&self.0, harness.as_str(), sid, id);
                }
            }
            reply
        })
    }
}

/// The real probe: the daemon's live registry.
pub struct LiveProbe(pub Arc<KbHandles>);

impl TargetProbe for LiveProbe {
    fn killed(&self, term_id: &str) {
        self.0.terminals.pause.open.note_end(term_id);
    }

    fn seed_term<'a>(&'a self, term_id: &'a str, pane_pid: Option<i64>) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            match pane_pid.filter(|p| *p > 0) {
                Some(pid) => {
                    self.0.terminals.term_dir.insert(term_id, pid);
                    let now = chrono::Utc::now().timestamp();
                    let bound = self
                        .0
                        .live_registry
                        .reevaluate_claims(&self.0.terminals.term_dir, now);
                    crate::terminal::groups::follow_all(&self.0, &bound, now);
                    crate::terminal::events::emit_bound(&self.0, &bound, now);
                }
                None => crate::terminal::dir_refresh::refresh_term_dir(&self.0).await,
            }
        })
    }

    fn refresh(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move { crate::terminal::dir_refresh::refresh_term_dir(&self.0).await })
    }

    fn bind_launched(&self, term_id: &str, harness: &str, pane_pid: Option<i64>) -> bool {
        let Some(pid) = pane_pid.or_else(|| self.0.terminals.term_dir.pane_pid(term_id)) else {
            tracing::debug!(term = %term_id, "bind launched: no pane pid known yet");
            return false;
        };
        let bound = self.0.live_registry.bind_by_pane_pid(
            term_id,
            pid,
            harness,
            chrono::Utc::now().timestamp(),
        );
        if let Some(sid) = &bound {
            crate::terminal::groups::follow(&self.0, sid, term_id);
            crate::terminal::events::emit_row_changed(&self.0, term_id);
        }
        bound.is_some()
    }

    fn gate(&self, term_id: &str) -> TargetFacts {
        let now = chrono::Utc::now().timestamp();
        let g = self.0.live_registry.term_gate(term_id, now);
        let last_activity_unix = self
            .0
            .live_registry
            .session_for_term(term_id, now)
            .map(|(row, _, _)| row.last_activity_unix);
        TargetFacts {
            bound_session: g.bound,
            blocked: g.blocked,
            state: g.state,
            last_activity_unix,
            last_operator_input_unix: self.0.terminals.operator_input.last(term_id),
            operator_sending: self.0.terminals.when_done.sends_to(term_id),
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

    fn draft_guard(&self) -> BoxFuture<'_, DraftGuard> {
        Box::pin(async move { self.0.config.read().await.dispatch.draft_guard() })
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
    /// DISP33: stop a WORKING target's turn with one `Esc`, then paste
    /// `text` and Enter. Only ever submitted for an act the operator
    /// approved (`admit` requires `queued`, which an interrupt reaches only
    /// through an approve row). A target that is not working gets the plain
    /// paste (after the one pre-paste Ctrl-U, no Esc).
    InterruptPaste {
        /// Target terminal id.
        term_id: String,
        /// The raw text (marker line included). Memory only.
        text: String,
    },
    /// Launch a harness, then paste `text` (marker line + prompt) as its
    /// first message once the child is READY (see the module doc).
    Start {
        /// Harness to run.
        harness: Harness,
        /// Working directory.
        cwd: String,
        /// The raw first message. Memory only.
        text: String,
        /// DISP32: resume this harness session instead of starting a new
        /// one (the raw harness id; `None` for a plain start).
        resume_sid: Option<String>,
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
            Op::InterruptPaste { term_id, text } => f
                .debug_struct("InterruptPaste")
                .field("term_id", term_id)
                .field("text_len", &text.len())
                .finish(),
            Op::Start {
                harness,
                text,
                resume_sid,
                ..
            } => f
                .debug_struct("Start")
                .field("harness", harness)
                .field("text_len", &text.len())
                .field("resume", &resume_sid.is_some())
                .finish(),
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
    /// The op failed the service's own validation (term id grammar, text
    /// over the 32 KiB paste cap); nothing was reserved or appended.
    Invalid(&'static str),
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
    /// What the audit line says about the act.
    audit: AuditCtx,
    /// `Op::Start` only: the terminal the runner created.
    launched: Option<Launched>,
    /// `Op::Start` only: the bound session and when it was first seen ready.
    bound: Option<(String, i64)>,
    /// `Op::InterruptPaste` only: the `Esc` has been sent (set BEFORE the
    /// key, so a busy retry never sends a second one).
    interrupted: bool,
    /// `Op::InterruptPaste` only: the target was not working, so the act
    /// was settled as a plain send (no Esc); a retry keeps that decision.
    plain_send: bool,
    /// DISPSLASH: the hold window after a slash delivery passed, so this
    /// delivery goes out reason `unconfirmed-after-slash`.
    after_slash_release: bool,
    /// DISPSLASH: this entry is held only because of the slash window, so
    /// `tick` may re-attempt it once the mark clears or expires.
    slash_held: bool,
    /// DISPSLASH2: this entry is held only because its target is `working`
    /// after a slash delivery of ours, so `tick` re-attempts it every pass
    /// (the busy hold is bounded, not left to a `turn_end`).
    busy_after_slash: bool,
    /// DISPINT: when the `Esc` of an interrupt went out.
    esc_at: Option<i64>,
    /// DISPINT: a `prompt`/`turn_end` beat for this entry's session landed
    /// while the entry was held AFTER its paste. `tick` reads it as "the
    /// text was taken"; a `turn_end` retry clears it (that beat is the
    /// interrupted turn ending, not our text).
    beat_after_paste: Option<i64>,
    /// DRAFTQ: this entry is held only because the operator typed in its
    /// terminal within [`OPERATOR_QUIET_SECS`], so `tick` re-attempts it
    /// every pass.
    typing_held: bool,
    /// DRAFTQ: the one `held:operator-typing` ledger row of this entry was
    /// already appended (not one per tick).
    typing_noted: bool,
    /// This entry is held only because a message of the operator was going
    /// into its terminal, so `tick` re-attempts it every pass.
    operator_sends: bool,
}

/// DISPSLASH: a slash command was delivered to a terminal. Memory only; no
/// text.
struct SlashMark {
    at: i64,
    session: Option<String>,
}

/// A terminal a `Start` launched.
struct Launched {
    term_id: String,
    at: i64,
    /// The launch reply's pane pid, when it carried one (DISPBIND2).
    pane_pid: Option<i64>,
}

/// DISPBIND2: how long after its delivery a dispatched start is watched for a
/// lost terminal binding (seconds).
const BIND_WATCH_SECS: i64 = 120;

/// A delivered start whose terminal binding the tick keeps checking.
struct BindWatch {
    harness: String,
    pane_pid: Option<i64>,
    session: Option<String>,
    until: i64,
}

impl fmt::Debug for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Entry")
            .field("act_id", &self.act_id)
            .field("op", &self.op)
            .field("enq_at", &self.enq_at)
            .field("pasted", &self.pasted)
            .field("interrupted", &self.interrupted)
            .field("launched", &self.launched.as_ref().map(|l| &l.term_id))
            .finish()
    }
}

#[derive(Default)]
struct Queue {
    /// Held entries by act seq (seq order = iteration order).
    held: BTreeMap<u64, Entry>,
    /// Every act the service currently owns (held or being attempted).
    active: HashSet<u64>,
    /// The terminal of each act that is being attempted, from before it is
    /// taken out of `held` until it is settled.
    at_work: HashMap<u64, String>,
}

/// An attempt under way. Dropped before it is settled (the request that made it
/// went away), its text may stand in the input line with nobody to follow it up.
struct AtWork<'a> {
    svc: &'a DeliveryService,
    seq: u64,
}

impl Drop for AtWork<'_> {
    fn drop(&mut self) {
        let mut q = self.svc.lock();
        if let Some(term) = q.at_work.remove(&self.seq) {
            self.svc.dirty_set().insert(term);
        }
    }
}

/// The raw text of an act that waits for the operator (DISP31). Memory only:
/// the ledger holds the scrubbed copy, so after a restart this is gone and an
/// approve is refused `text-lost` rather than delivering the scrubbed copy.
pub struct PendingHold {
    /// The raw text as the sender wrote it.
    pub raw_text: String,
    /// A pending `start` only: the raw working directory (the ledger keeps
    /// the basename alone).
    pub cwd: Option<String>,
    /// The act row's `at`: when its 5-minute consent window opened.
    pub held_at: i64,
}

impl fmt::Debug for PendingHold {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingHold")
            .field("text_len", &self.raw_text.len())
            .field("has_cwd", &self.cwd.is_some())
            .field("held_at", &self.held_at)
            .finish()
    }
}

/// Pending acts the service knows about, by act seq. Memory only.
#[derive(Default)]
struct PendingBook {
    /// Raw texts (a pending `stop` has none).
    holds: HashMap<u64, PendingHold>,
    /// Every pending act's consent window start (`at`), for the expiry loop,
    /// so the loop never rescans the ledger.
    opened: BTreeMap<u64, i64>,
}

// A transient value moved straight into the held map; boxing buys nothing.
#[allow(clippy::large_enum_variant)]
enum Step {
    Done(SubmitOutcome),
    Hold(Entry),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Trigger {
    Submit,
    TurnEnd,
    Sweep,
    Tick,
}

enum Plan {
    Launch(RunnerRequest),
    Paste(String, String),
    Interrupt(String, String),
    Kill(String),
    Start,
}

/// The delivery service. Cheap to share behind an `Arc`.
pub struct DeliveryService {
    ledger: Arc<DispatchLedger>,
    runner: Arc<dyn DeliveryRunner>,
    probe: Arc<dyn TargetProbe>,
    switch: Arc<dyn DispatchSwitch>,
    clock: Arc<dyn Clock>,
    hooks: Arc<dyn Hooks>,
    /// A std mutex, never held across an `.await`.
    queue: Mutex<Queue>,
    /// Delivered acts waiting for their target's next `prompt`/`turn_end`
    /// beat, by target session id (act ids, in delivery order). Memory only:
    /// a restart loses it and those acts stay `delivered`.
    awaiting_seen: Mutex<HashMap<String, Vec<String>>>,
    /// DISP31: pending-operator acts' raw texts and consent windows. Memory
    /// only; never held across an `.await`.
    pending: Mutex<PendingBook>,
    /// DISPFIX3: terminals where the daemon pasted text, was refused the
    /// Enter and could not clear the line again. A later delivery to one of
    /// them is refused `input-dirty` (its pre-paste Ctrl-U is the cleanup
    /// attempt, DISPDRAFT) rather than appended onto the leftover text. Memory only, never held across
    /// an `.await`.
    dirty: Mutex<HashSet<String>>,
    /// DISP45: the `(session, blocked_since_unix)` pairs a keys-fallback
    /// answer was already attempted for, newest last, bounded. Inserted
    /// BEFORE the key is written, so a failed write still spends the one
    /// sequence per block. Memory only (a restart empties it; the registry
    /// compare is the backstop); never held across an `.await`.
    keys_sent: Mutex<VecDeque<(String, i64)>>,
    /// DISPSLASH: terminals a slash command was delivered to, until a beat
    /// shows the target took input again, the window passes, or the session
    /// ends. Memory only, never held across an `.await`.
    after_slash: Mutex<HashMap<String, SlashMark>>,
    /// DISPSLASH2: the delivery time of the last slash paste per terminal.
    /// Unlike `after_slash` a beat does not clear it: it bounds the BUSY
    /// hold of a target that stays `working` after a command that ran no
    /// turn. Cleared by a `turn_end`, the session ending, a gone terminal,
    /// the release itself and any later non-slash delivery to the terminal;
    /// ignored once older than the queue TTL. Memory only, no text, never held across an
    /// `.await`.
    slash_sent: Mutex<HashMap<String, SlashMark>>,
    /// DISPBIND2: delivered starts whose terminal binding the tick re-checks
    /// for [`BIND_WATCH_SECS`], by terminal id. Memory only (#11), cleared by
    /// [`DeliveryService::forget_session`], never held across an `.await`.
    bind_watch: Mutex<HashMap<String, BindWatch>>,
    /// Test seam: parks the NEXT ledger read after it has read, so a test
    /// can interleave a second submit between a read and what follows it.
    #[cfg(test)]
    read_park: Mutex<Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>>,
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
            hooks: Arc::new(NoHooks),
            queue: Mutex::new(Queue::default()),
            awaiting_seen: Mutex::new(HashMap::new()),
            pending: Mutex::new(PendingBook::default()),
            dirty: Mutex::new(HashSet::new()),
            keys_sent: Mutex::new(VecDeque::new()),
            after_slash: Mutex::new(HashMap::new()),
            slash_sent: Mutex::new(HashMap::new()),
            bind_watch: Mutex::new(HashMap::new()),
            #[cfg(test)]
            read_park: Mutex::new(None),
        }
    }

    /// Replace the (default empty) side-effect hooks.
    pub fn with_hooks(mut self, hooks: Arc<dyn Hooks>) -> Self {
        self.hooks = hooks;
        self
    }

    /// Build the production service over the daemon's handles.
    pub fn live(state: Arc<KbHandles>, ledger: Arc<DispatchLedger>) -> Self {
        Self::new(
            ledger.clone(),
            Arc::new(LiveRunner(state.clone())),
            Arc::new(LiveProbe(state.clone())),
            Arc::new(ConfigSwitch(state.clone())),
            Arc::new(SystemClock),
        )
        .with_hooks(Arc::new(LiveHooks(state, ledger)))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|p| p.into_inner())
    }

    async fn read_rows(&self) -> Result<Vec<Row>, String> {
        let l = self.ledger.clone();
        let rows = tokio::task::spawn_blocking(move || l.read_rows().map_err(|e| e.to_string()))
            .await
            .map_err(|e| e.to_string())?;
        #[cfg(test)]
        {
            let park = self.read_park.lock().unwrap().take();
            if let Some((entered, release)) = park {
                entered.notify_one();
                release.notified().await;
            }
        }
        rows
    }

    /// Append one outcome row for `act_id`. Returns the error text on failure.
    async fn append_outcome(
        &self,
        act_id: &str,
        state: OutcomeState,
        reason: Option<&str>,
        term_id: Option<&str>,
        session_id: Option<&str>,
    ) -> Result<(), String> {
        let l = self.ledger.clone();
        let hooks = self.hooks.clone();
        let at = self.clock.now_unix();
        let act_id = act_id.to_string();
        let reason = reason.map(str::to_string);
        let term_id = term_id.map(str::to_string);
        let session_id = session_id.map(str::to_string);
        tokio::task::spawn_blocking(move || {
            let mut row = NewRow::new(at, Kind::Outcome, daemon_actor());
            row.of = Some(act_id);
            row.state = Some(state);
            row.reason = reason;
            row.consent = Consent::Free;
            if term_id.is_some() || session_id.is_some() {
                row.to = Some(Target {
                    term_id,
                    session_id,
                    ..Target::default()
                });
            }
            let stored = l.append(row).map_err(|e| e.to_string())?;
            hooks.appended(&stored);
            Ok(())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Append a terminal-ish outcome; a failure is logged (code only), the
    /// in-memory text is dropped regardless.
    async fn finish_row(&self, e: &Entry, state: OutcomeState, reason: Option<&str>) {
        if let Err(err) = self
            .append_outcome(&e.act_id, state, reason, None, None)
            .await
        {
            tracing::warn!(act = %e.act_id, error = %err, "dispatch outcome append failed");
        }
    }

    async fn refuse(&self, e: &Entry, reason: &str) -> Step {
        tracing::debug!(act = %e.act_id, reason, "dispatch refused");
        self.finish_row(e, OutcomeState::Refused, Some(reason))
            .await;
        Step::Done(SubmitOutcome::Refused(reason.to_string()))
    }

    /// [`Self::refuse`] with the terminal (and bound session) on the row.
    async fn refuse_with_term(
        &self,
        e: &Entry,
        reason: &str,
        term_id: &str,
        session_id: Option<&str>,
    ) -> Step {
        tracing::debug!(act = %e.act_id, reason, "dispatch refused");
        if let Err(err) = self
            .append_outcome(
                &e.act_id,
                OutcomeState::Refused,
                Some(reason),
                Some(term_id),
                session_id,
            )
            .await
        {
            tracing::warn!(act = %e.act_id, error = %err, "dispatch outcome append failed");
        }
        Step::Done(SubmitOutcome::Refused(reason.to_string()))
    }

    /// The service's own validation of an op, before anything is reserved or
    /// appended.
    fn validate(op: &Op) -> Result<(), &'static str> {
        match op {
            Op::PasteEnter { term_id, text } | Op::InterruptPaste { term_id, text } => {
                if !is_valid_term_id(term_id) {
                    return Err("bad-term-id");
                }
                if text.len() > BODY_MAX_BYTES {
                    return Err("text-too-large");
                }
            }
            Op::Kill { term_id } => {
                if !is_valid_term_id(term_id) {
                    return Err("bad-term-id");
                }
            }
            Op::Start { cwd, text, .. } => {
                if cwd.is_empty() {
                    return Err("bad-cwd");
                }
                if text.len() > BODY_MAX_BYTES {
                    return Err("text-too-large");
                }
            }
            Op::Launch { .. } => {}
        }
        Ok(())
    }

    /// Take the act in. `act_seq` must be a `queued` act row; `op` carries
    /// the raw text. Reserves the seq FIRST (so two concurrent submits for
    /// one act cannot both pass), appends `queued`, then attempts delivery
    /// once. The reservation is released on every exit except `Held`.
    pub async fn submit(&self, act_seq: u64, op: Op) -> Result<SubmitOutcome, SubmitError> {
        Self::validate(&op).map_err(SubmitError::Invalid)?;
        if !self.lock().active.insert(act_seq) {
            return Err(SubmitError::NotQueued);
        }
        let admitted = self.admit(act_seq).await;
        let (act_id, session, audit) = match admitted {
            Ok(v) => v,
            Err(e) => {
                self.lock().active.remove(&act_seq);
                return Err(e);
            }
        };
        let entry = Entry {
            act_id,
            op,
            enq_at: self.clock.now_unix(),
            pasted: false,
            session,
            audit,
            launched: None,
            bound: None,
            interrupted: false,
            plain_send: false,
            after_slash_release: false,
            slash_held: false,
            busy_after_slash: false,
            esc_at: None,
            beat_after_paste: None,
            typing_held: false,
            typing_noted: false,
            operator_sends: false,
        };
        if let Some(term) = Self::entry_term(&entry) {
            self.lock().at_work.insert(act_seq, term.to_string());
        }
        Ok(self.drive(act_seq, entry, Trigger::Submit).await)
    }

    /// Read the ledger, require a `queued` act and append `queued`.
    async fn admit(&self, act_seq: u64) -> Result<(String, Option<String>, AuditCtx), SubmitError> {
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
        let act_id = act.id.clone();
        let session = act.to.as_ref().and_then(|t| t.session_id.clone());
        let audit = AuditCtx::from_row(act);
        self.append_outcome(&act_id, OutcomeState::Queued, None, None, None)
            .await
            .map_err(SubmitError::Ledger)?;
        Ok((act_id, session, audit))
    }

    /// One attempt: run, audit a finished act once, settle the queue.
    async fn drive(&self, seq: u64, e: Entry, trig: Trigger) -> SubmitOutcome {
        let audit = e.audit.clone();
        let work = AtWork { svc: self, seq };
        let step = self.run(seq, e, trig).await;
        if let Step::Done(o) = &step {
            audit.emit(match o {
                SubmitOutcome::Delivered => "delivered",
                SubmitOutcome::Refused(r) => r.as_str(),
                SubmitOutcome::Held => "held",
            });
        }
        // `settle` takes it off, in one step with putting a held act back.
        std::mem::forget(work);
        self.settle(seq, step)
    }

    fn settle(&self, seq: u64, step: Step) -> SubmitOutcome {
        let mut q = self.lock();
        q.at_work.remove(&seq);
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

    /// Take the held entries that `due` names out for an attempt. Their
    /// terminals stay known as being written to until [`Self::settle`].
    fn take_held(&self, due: impl Fn(&Entry) -> bool) -> Vec<(u64, Entry)> {
        let mut q = self.lock();
        let keys: Vec<u64> = q
            .held
            .iter()
            .filter(|(_, e)| due(e))
            .map(|(k, _)| *k)
            .collect();
        let mut taken = Vec::with_capacity(keys.len());
        for k in keys {
            let Some(e) = q.held.remove(&k) else {
                continue;
            };
            if let Some(term) = Self::entry_term(&e) {
                q.at_work.insert(k, term.to_string());
            }
            taken.push((k, e));
        }
        taken
    }

    /// Whether text of this service may stand in the input line of `term`, or
    /// may be written there at this moment: whatever goes behind it would be
    /// sent as one message with it.
    ///
    /// Asked by a writer that has said before that it is on its way
    /// ([`TargetFacts::operator_sending`]), while an attempt says so
    /// (`at_work`) before it looks at that: of two at the same moment at least
    /// one sees the other and waits.
    pub fn has_text_in(&self, term: &str) -> bool {
        let q = self.lock();
        q.at_work.values().any(|t| t == term)
            || q.held
                .values()
                .any(|e| e.pasted && Self::entry_term(e) == Some(term))
            || self.dirty_set().contains(term)
    }

    /// The operator pressed Enter in `term`: what this service had left in its
    /// input line went with it.
    pub fn line_entered(&self, term: &str) {
        self.dirty_set().remove(term);
    }

    /// The beat handler's hook: retry every entry held for `session_id`, in
    /// seq order. Returns what each attempt ended in.
    pub async fn on_turn_end(&self, session_id: &str) -> Vec<(u64, SubmitOutcome)> {
        self.clear_slash_sent_for(session_id);
        let mut taken = self.take_held(|e| self.entry_bound_to(e, session_id));
        // DISPINT: the turn that just ended is not our text being taken.
        for (_, e) in &mut taken {
            e.beat_after_paste = None;
        }
        self.attempt_all(taken, Trigger::TurnEnd).await
    }

    /// [`Self::on_turn_end`] for a turn that a person stopped. He has the
    /// terminal in hand, so an ordinary held message stays held for the end of
    /// the next turn. An interrupt whose own Esc made that end goes on: what it
    /// has to say is why the turn was stopped.
    pub async fn on_turn_stopped(&self, session_id: &str) -> Vec<(u64, SubmitOutcome)> {
        self.clear_slash_sent_for(session_id);
        let mut taken = self.take_held(|e| {
            matches!(e.op, Op::InterruptPaste { .. })
                && e.interrupted
                && self.entry_bound_to(e, session_id)
        });
        for (_, e) in &mut taken {
            e.beat_after_paste = None;
        }
        self.attempt_all(taken, Trigger::TurnEnd).await
    }

    /// The entry belongs to `session_id`: its act named it, or the gate's
    /// bound session of the entry's terminal is it.
    fn entry_bound_to(&self, e: &Entry, session_id: &str) -> bool {
        e.session.as_deref() == Some(session_id)
            || match &e.op {
                Op::PasteEnter { term_id, .. }
                | Op::InterruptPaste { term_id, .. }
                | Op::Kill { term_id } => {
                    self.probe.gate(term_id).bound_session.as_deref() == Some(session_id)
                }
                Op::Start { .. } => e.launched.as_ref().is_some_and(|l| {
                    self.probe.gate(&l.term_id).bound_session.as_deref() == Some(session_id)
                }),
                Op::Launch { .. } => false,
            }
    }

    /// Drop the held text of `act_seq` NOW (a `stop` row was written for the
    /// act). True when an entry was held. An attempt in flight is not held:
    /// it re-derives the act, sees the stop row and drops its own text. No
    /// row is appended here: the `stop` row already derives `cancelled`.
    pub fn cancel(&self, act_seq: u64) -> bool {
        self.drop_pending(act_seq);
        let mut q = self.lock();
        let held = q.held.remove(&act_seq);
        let had = held.is_some();
        if had {
            q.active.remove(&act_seq);
        }
        // DISPCLEAN: a held Enter leaves the daemon's pasted text in the
        // input line. This is sync, so it marks the terminal dirty and
        // the pre-paste Ctrl-U (DISPDRAFT) runs before the next delivery. The mark
        // is memory only: a daemon restart forgets it.
        if let Some(e) = held {
            if e.pasted {
                if let Some(term) = Self::entry_term(&e) {
                    self.dirty_set().insert(term.to_string());
                }
            }
        }
        // Not before: `has_text_in` finds the text in the one or the other.
        drop(q);
        had
    }

    /// DISPCLEAN: a held entry whose text was pasted (the Enter was busy)
    /// ends without delivery: clear the daemon's text from the line (one
    /// Ctrl-U; a failed cleanup marks the terminal dirty).
    async fn release_pasted(&self, e: &Entry) {
        if e.pasted {
            if let Some(term) = Self::entry_term(e) {
                let _ = self.clear_input(term).await;
            }
        }
    }

    fn pending_book(&self) -> std::sync::MutexGuard<'_, PendingBook> {
        self.pending.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// DISP31: remember the raw text of a `pending-operator` act (memory
    /// only) and start its consent window at `hold.held_at`.
    pub fn hold_pending(&self, act_seq: u64, hold: PendingHold) {
        let mut b = self.pending_book();
        b.opened.insert(act_seq, hold.held_at);
        b.holds.insert(act_seq, hold);
    }

    /// DISP31: a pending act that has no text to hold (a `stop`) still opens
    /// a consent window the expiry loop watches.
    pub fn track_pending(&self, act_seq: u64, at: i64) {
        self.pending_book().opened.insert(act_seq, at);
    }

    /// DISP31: take the held text out (an approve is delivering it). The
    /// consent window is closed too.
    pub fn take_pending(&self, act_seq: u64) -> Option<PendingHold> {
        let mut b = self.pending_book();
        b.opened.remove(&act_seq);
        b.holds.remove(&act_seq)
    }

    /// DISP31: drop the held text and the window (deny, stop, stop-chain,
    /// expiry). True when something was held.
    pub fn drop_pending(&self, act_seq: u64) -> bool {
        let mut b = self.pending_book();
        b.opened.remove(&act_seq);
        b.holds.remove(&act_seq).is_some()
    }

    /// DISPSLASH: a copy of the held raw text of a pending act (memory
    /// only), so the approve route can classify it before releasing it.
    pub fn pending_text(&self, act_seq: u64) -> Option<String> {
        self.pending_book()
            .holds
            .get(&act_seq)
            .map(|h| h.raw_text.clone())
    }

    /// True when the text held for a pending act is not the `shown` one: the
    /// ledger scrubbed something out of what a release would deliver. False
    /// when nothing is held (there is nothing to release then).
    pub fn pending_differs(&self, act_seq: u64, shown: &str) -> bool {
        self.pending_book()
            .holds
            .get(&act_seq)
            .is_some_and(|h| h.raw_text != shown)
    }

    /// The working directory held for a pending act (memory only), for the
    /// operator's own read of a pending start.
    pub fn pending_cwd(&self, act_seq: u64) -> Option<String> {
        self.pending_book()
            .holds
            .get(&act_seq)
            .and_then(|h| h.cwd.clone())
    }

    /// DISP31: whether a raw text is held for `act_seq` (never the text).
    pub fn has_pending_text(&self, act_seq: u64) -> bool {
        self.pending_book().holds.contains_key(&act_seq)
    }

    /// DISP31: acts the service watches for expiry (a count, for tests).
    pub fn pending_count(&self) -> usize {
        self.pending_book().opened.len()
    }

    /// DISP31: write `outcome{expired, pending-expired}` for the pending act
    /// `act_seq` NOW and drop its text. Returns false (writing nothing) when
    /// the act is no longer `pending-operator`.
    pub async fn expire_pending_act(&self, act_seq: u64) -> bool {
        self.drop_pending(act_seq);
        let Ok(rows) = self.read_rows().await else {
            return false;
        };
        let Some(act) = rows.iter().find(|r| r.seq == act_seq) else {
            return false;
        };
        if derive_state(act_seq, &rows) != Some(DerivedState::PendingOperator) {
            return false;
        }
        let id = act.id.clone();
        match self
            .append_outcome(
                &id,
                OutcomeState::Expired,
                Some("pending-expired"),
                None,
                None,
            )
            .await
        {
            Ok(()) => {
                AuditCtx::from_row(act).emit("pending-expired");
                true
            }
            Err(err) => {
                tracing::warn!(act = %id, error = %err, "dispatch expiry append failed");
                false
            }
        }
    }

    /// DISP31: expire every pending act whose consent window is
    /// [`PENDING_EXPIRY_SECS`] old. The daemon's 1 s loop calls it. Returns
    /// how many `expired` rows were appended.
    pub async fn expire_pending(&self) -> usize {
        let now = self.clock.now_unix();
        let due: Vec<u64> = self
            .pending_book()
            .opened
            .iter()
            .filter(|(_, at)| **at + PENDING_EXPIRY_SECS <= now)
            .map(|(seq, _)| *seq)
            .collect();
        let mut n = 0;
        for seq in due {
            if self.expire_pending_act(seq).await {
                n += 1;
            }
        }
        n
    }

    /// DISP31: after a restart, watch every act still `pending-operator`
    /// (its raw text is gone; an approve answers `text-lost`).
    async fn track_boot_pending(&self) {
        let Ok(rows) = self.read_rows().await else {
            return;
        };
        for r in rows.iter().filter(|r| ACT_KINDS.contains(&r.kind)) {
            if derive_state(r.seq, &rows) == Some(DerivedState::PendingOperator) {
                self.track_pending(r.seq, r.at);
            }
        }
    }

    /// Drop the pending `seen` marks of a session that ended: it will never
    /// beat again, so the entry would otherwise live as long as the daemon.
    pub fn forget_session(&self, session_id: &str) {
        self.awaiting_seen
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(session_id);
        self.marks()
            .retain(|_, m| m.session.as_deref() != Some(session_id));
        self.slash_sent_book()
            .retain(|_, m| m.session.as_deref() != Some(session_id));
        self.bind_watch_book()
            .retain(|_, w| w.session.as_deref() != Some(session_id));
    }

    fn bind_watch_book(&self) -> std::sync::MutexGuard<'_, HashMap<String, BindWatch>> {
        self.bind_watch.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// DISPBIND2: one pass of the post-delivery watch. An expired watch goes;
    /// a watched terminal that shows no bound session gets a pane-pid bind
    /// attempt. The probe is consulted outside the lock.
    fn bind_watch_pass(&self, now: i64) {
        let due: Vec<(String, String, Option<i64>)> = {
            let mut b = self.bind_watch_book();
            b.retain(|_, w| now < w.until);
            b.iter()
                .map(|(t, w)| (t.clone(), w.harness.clone(), w.pane_pid))
                .collect()
        };
        for (term, harness, pid) in due {
            if self.probe.gate(&term).bound_session.is_none() {
                self.probe.bind_launched(&term, &harness, pid);
            }
        }
    }

    fn slash_sent_book(&self) -> std::sync::MutexGuard<'_, HashMap<String, SlashMark>> {
        self.slash_sent.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// DISPSLASH2: a `turn_end` of `session_id` proves the target ran a
    /// turn, so the busy-after-slash record of its terminal goes.
    fn clear_slash_sent_for(&self, session_id: &str) {
        let terms: Vec<String> = self.slash_sent_book().keys().cloned().collect();
        let bound: Vec<(String, Option<String>)> = terms
            .into_iter()
            .map(|t| {
                let b = self.probe.gate(&t).bound_session;
                (t, b)
            })
            .collect();
        self.slash_sent_book().retain(|t, m| {
            !(m.session.as_deref() == Some(session_id)
                || bound
                    .iter()
                    .any(|(bt, b)| bt == t && b.as_deref() == Some(session_id)))
        });
    }

    fn marks(&self) -> std::sync::MutexGuard<'_, HashMap<String, SlashMark>> {
        self.after_slash.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// DISPSLASH: a beat at `now` for `session_id` clears the slash mark of
    /// the terminal bound to it, when the beat is strictly after the mark.
    fn clear_marks_for(&self, session_id: &str) {
        let now = self.clock.now_unix();
        let terms: Vec<String> = self.marks().keys().cloned().collect();
        let bound: Vec<(String, Option<String>)> = terms
            .into_iter()
            .map(|t| {
                let b = self.probe.gate(&t).bound_session;
                (t, b)
            })
            .collect();
        self.marks().retain(|t, m| {
            let mine = m.session.as_deref() == Some(session_id)
                || bound
                    .iter()
                    .any(|(bt, b)| bt == t && b.as_deref() == Some(session_id));
            !(mine && now > m.at)
        });
    }

    /// The beat handler's second hook, called for a `prompt` or `turn_end`
    /// beat of `session_id` BEFORE [`on_turn_end`](Self::on_turn_end): every
    /// act delivered to that session earlier and still `delivered` gets ONE
    /// `outcome{seen, reason: "unconfirmed"}` row. The daemon cannot tell
    /// our text from the operator typing (the beat carries no prompt text),
    /// so `seen` is never confirmed. Returns how many rows were appended.
    pub async fn on_beat(&self, session_id: &str) -> usize {
        self.clear_marks_for(session_id);
        // DISPINT: a held interrupt whose text is already pasted may have
        // been taken by the harness; remember the beat for `tick`.
        {
            let now = self.clock.now_unix();
            let mut q = self.lock();
            let keys: Vec<u64> = q
                .held
                .iter()
                .filter(|(_, e)| {
                    matches!(e.op, Op::InterruptPaste { .. })
                        && e.interrupted
                        && e.pasted
                        && self.entry_bound_to(e, session_id)
                })
                .map(|(k, _)| *k)
                .collect();
            for k in keys {
                if let Some(e) = q.held.get_mut(&k) {
                    e.beat_after_paste.get_or_insert(now);
                }
            }
        }
        let ids = self
            .awaiting_seen
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(session_id)
            .unwrap_or_default();
        if ids.is_empty() {
            return 0;
        }
        let Ok(rows) = self.read_rows().await else {
            return 0;
        };
        let mut n = 0;
        for id in ids {
            let still_delivered = rows
                .iter()
                .find(|r| r.id == id)
                .is_some_and(|r| derive_state(r.seq, &rows) == Some(DerivedState::Delivered));
            if !still_delivered {
                continue;
            }
            match self
                .append_outcome(&id, OutcomeState::Seen, Some("unconfirmed"), None, None)
                .await
            {
                Ok(()) => n += 1,
                Err(err) => {
                    tracing::warn!(act = %id, error = %err, "dispatch outcome append failed");
                }
            }
        }
        n
    }

    /// Expire every held entry past the queue TTL. The caller (a later
    /// unit's background task) decides how often.
    pub async fn sweep(&self) -> Vec<(u64, SubmitOutcome)> {
        let now = self.clock.now_unix();
        let taken = self.take_held(|e| now - e.enq_at >= QUEUE_TTL_SECS);
        self.attempt_all(taken, Trigger::Sweep).await
    }

    /// The readiness pass: re-run every held `Start` whose terminal was
    /// launched. The daemon's 1 s loop calls it; nothing is spawned here.
    pub async fn tick(&self) -> Vec<(u64, SubmitOutcome)> {
        let now = self.clock.now_unix();
        self.bind_watch_pass(now);
        let marks: HashMap<String, i64> = self
            .marks()
            .iter()
            .map(|(t, m)| (t.clone(), m.at))
            .collect();
        let taken = self.take_held(|e| {
            (matches!(e.op, Op::Start { .. }) && e.launched.is_some())
                || (matches!(e.op, Op::InterruptPaste { .. })
                    && e.interrupted
                    && e.beat_after_paste.is_none_or(|at| now - at >= 1))
                || e.busy_after_slash
                || e.typing_held
                || e.operator_sends
                || (e.slash_held
                    && Self::entry_term(e).is_some_and(|t| {
                        marks.get(t).is_none_or(|at| now - at >= SLASH_SETTLE_SECS)
                    }))
        });
        self.attempt_all(taken, Trigger::Tick)
            .await
            .into_iter()
            .filter(|(_, o)| *o != SubmitOutcome::Held)
            .collect()
    }

    fn entry_term(e: &Entry) -> Option<&str> {
        match &e.op {
            Op::PasteEnter { term_id, .. } | Op::InterruptPaste { term_id, .. } => {
                Some(term_id.as_str())
            }
            Op::Start { .. } => e.launched.as_ref().map(|l| l.term_id.as_str()),
            _ => None,
        }
    }

    async fn attempt_all(
        &self,
        taken: Vec<(u64, Entry)>,
        trig: Trigger,
    ) -> Vec<(u64, SubmitOutcome)> {
        let mut out = Vec::new();
        for (seq, e) in taken {
            let o = self.drive(seq, e, trig).await;
            out.push((seq, o));
        }
        out
    }

    /// Restart: every act still derived `queued` gets `expired(restart)`.
    /// `pending-operator` acts are untouched. Returns the count.
    pub async fn expire_on_boot(&self) -> Result<usize, String> {
        let n = self.expire_queued_on_boot().await?;
        self.track_boot_pending().await;
        Ok(n)
    }

    async fn expire_queued_on_boot(&self) -> Result<usize, String> {
        let l = self.ledger.clone();
        let hooks = self.hooks.clone();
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
                let stored = l.append(row).map_err(|e| e.to_string())?;
                hooks.appended(&stored);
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
            Err(_) => {
                // Unreadable ledger: keep holding until the TTL, then drop
                // the raw text and expire IN MEMORY (no row can be trusted
                // to land). Only the act id is logged.
                if now - e.enq_at >= QUEUE_TTL_SECS {
                    tracing::warn!(act = %e.act_id, "dispatch ledger unreadable past the ttl; text dropped");
                    self.release_pasted(&e).await;
                    return Step::Done(SubmitOutcome::Refused("expired".into()));
                }
                return Step::Hold(e);
            }
        };
        match derive_state(seq, &rows) {
            Some(DerivedState::Queued) => {}
            // Stopped or denied meanwhile: drop the text, append nothing.
            Some(other) => {
                self.release_pasted(&e).await;
                return Step::Done(SubmitOutcome::Refused(other.as_wire()));
            }
            None => {
                self.release_pasted(&e).await;
                return Step::Done(SubmitOutcome::Refused("gone".into()));
            }
        }
        if now - e.enq_at >= QUEUE_TTL_SECS {
            self.release_pasted(&e).await;
            self.finish_row(&e, OutcomeState::Expired, Some("ttl"))
                .await;
            return Step::Done(SubmitOutcome::Refused("expired".into()));
        }
        if !self.switch.enabled().await {
            self.release_pasted(&e).await;
            return self.refuse(&e, "dispatch-disabled").await;
        }
        let policy = PolicyView::from_rows(&rows);
        if policy.paused() {
            self.release_pasted(&e).await;
            return self.refuse(&e, "dispatch-paused").await;
        }
        let mut scopes: Vec<String> = e.session.iter().cloned().collect();
        match &e.op {
            Op::PasteEnter { term_id, .. }
            | Op::InterruptPaste { term_id, .. }
            | Op::Kill { term_id } => {
                scopes.extend(self.probe.gate(term_id).bound_session);
            }
            Op::Start { .. } => {
                if let Some(l) = &e.launched {
                    scopes.extend(self.probe.gate(&l.term_id).bound_session);
                }
            }
            Op::Launch { .. } => {}
        }
        if scopes.iter().any(|s| policy.is_hands_off(s)) {
            self.release_pasted(&e).await;
            return self.refuse(&e, "hands-off").await;
        }
        // A free `stop` of the child's start closed its chain: nothing more
        // is delivered to it or to its descendants.
        if let Some(sid) = &e.session {
            if kb_core::dispatch::stopped_sessions(&rows).contains(sid) {
                self.release_pasted(&e).await;
                return self.refuse(&e, "target-stopped").await;
            }
        }
        self.execute(e, trig).await
    }

    async fn delivered(&self, e: &Entry, term_id: Option<&str>, session_id: Option<&str>) -> Step {
        self.delivered_why(e, term_id, session_id, None).await
    }

    async fn delivered_why(
        &self,
        e: &Entry,
        term_id: Option<&str>,
        session_id: Option<&str>,
        reason: Option<&str>,
    ) -> Step {
        // The slash caveat wins over any other reason: an interrupt that
        // was a plain send and was released after the window says
        // `unconfirmed-after-slash`, not `not-working-plain-send`, because
        // "may not have landed" is the fact the board must show.
        let reason = if e.after_slash_release {
            Some("unconfirmed-after-slash")
        } else {
            reason
        };
        if let Err(err) = self
            .append_outcome(
                &e.act_id,
                OutcomeState::Delivered,
                reason,
                term_id,
                session_id,
            )
            .await
        {
            tracing::warn!(act = %e.act_id, error = %err, "dispatch outcome append failed");
            return Step::Done(SubmitOutcome::Delivered);
        }
        // DISPBIND2: a delivered start keeps its terminal binding under
        // watch for a while: a later beat that could not be verified must
        // not leave a daemon-launched session without its terminal.
        if let (Op::Start { harness, .. }, Some(l)) = (&e.op, &e.launched) {
            self.bind_watch_book().insert(
                l.term_id.clone(),
                BindWatch {
                    harness: harness.as_str().to_string(),
                    pane_pid: l.pane_pid,
                    session: session_id.map(str::to_string),
                    until: self.clock.now_unix() + BIND_WATCH_SECS,
                },
            );
        }
        // Text-bearing deliveries wait for the target's next beat to be
        // marked `seen` (unconfirmed, see `on_beat`).
        if matches!(
            e.op,
            Op::PasteEnter { .. } | Op::InterruptPaste { .. } | Op::Start { .. }
        ) {
            let slash = match &e.op {
                Op::PasteEnter { text, .. }
                | Op::InterruptPaste { text, .. }
                | Op::Start { text, .. } => text.starts_with('/'),
                _ => false,
            };
            if let (true, Some(term)) = (slash, term_id) {
                let mark = || SlashMark {
                    at: self.clock.now_unix(),
                    session: session_id.or(e.session.as_deref()).map(str::to_string),
                };
                self.marks().insert(term.to_string(), mark());
                self.slash_sent_book().insert(term.to_string(), mark());
            } else if let (false, Some(term)) = (slash, term_id) {
                // DISPSLASH2: later non-slash text went in, so the slash
                // record no longer describes this terminal's state.
                self.slash_sent_book().remove(term);
            }
            if let Some(sid) = session_id.or(e.session.as_deref()) {
                self.awaiting_seen
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .entry(sid.to_string())
                    .or_default()
                    .push(e.act_id.clone());
            }
        }
        Step::Done(SubmitOutcome::Delivered)
    }

    /// Launch request for `harness` in `cwd` with the runner's defaults.
    fn launch_request(harness: Harness, cwd: &str, resume_sid: Option<String>) -> RunnerRequest {
        RunnerRequest::Launch {
            harness,
            argv: None,
            resume_sid,
            cwd: cwd.to_string(),
            cols: None,
            rows: None,
            env: None,
            exit_keys: None,
            handoff_from: None,
            renderer: None,
            id: None,
            rules: None,
            model: None,
            look: None,
            own_theme: false,
        }
    }

    /// The runner's launch confirm: a valid terminal id, or `None`.
    fn launched_id(data: &serde_json::Value) -> Option<String> {
        data.get("id")
            .and_then(|v| v.as_str())
            .filter(|id| is_valid_term_id(id))
            .map(str::to_string)
    }

    /// The launch reply's pane pid (positive), if it carries one.
    fn launched_pid(data: &serde_json::Value) -> Option<i64> {
        data.get("pane_pid")
            .and_then(|v| v.as_i64())
            .filter(|p| *p > 0)
    }

    async fn execute(&self, mut e: Entry, trig: Trigger) -> Step {
        // Whatever woke this act: the operator's own message is on its way
        // into the terminal, and an Esc, a Ctrl-U or a paste of ours would
        // erase it or go with it. A kill sends no key.
        let sending =
            Self::entry_term(&e).is_some_and(|term| self.probe.gate(term).operator_sending);
        e.operator_sends = sending;
        if sending {
            return Step::Hold(e);
        }
        let plan = match &e.op {
            Op::Launch {
                harness,
                cwd,
                resume_sid,
            } => Plan::Launch(Self::launch_request(*harness, cwd, resume_sid.clone())),
            Op::PasteEnter { term_id, text } => Plan::Paste(term_id.clone(), text.clone()),
            Op::InterruptPaste { term_id, text } => Plan::Interrupt(term_id.clone(), text.clone()),
            Op::Kill { term_id } => Plan::Kill(term_id.clone()),
            Op::Start { .. } => Plan::Start,
        };
        match plan {
            Plan::Launch(req) => match self.runner.call(&req).await {
                Err(c) => self.refuse(&e, call_reason(c)).await,
                Ok(RunnerReply::Err { code, .. }) => self.refuse(&e, &map_code(&code)).await,
                Ok(RunnerReply::Ok { data }) => match Self::launched_id(&data) {
                    Some(id) => {
                        self.probe.seed_term(&id, Self::launched_pid(&data)).await;
                        self.delivered(&e, Some(&id), None).await
                    }
                    None => self.refuse(&e, "runner-bad-reply").await,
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
                        self.probe.killed(&term);
                        let _ = self
                            .runner
                            .call(&RunnerRequest::ViewerClose {
                                id: term.clone(),
                                viewer: SPA_VIEWER.to_string(),
                            })
                            .await;
                        self.delivered(&e, Some(&term), None).await
                    }
                }
            }
            Plan::Paste(term, text) => {
                let facts = self.probe.gate(&term);
                if facts.blocked {
                    return self.refuse(&e, "target-blocked").await;
                }
                if matches!(trig, Trigger::Submit | Trigger::Tick)
                    && facts.state == Some(LiveState::Working)
                {
                    // DISPSLASH2: a target still `working` after a slash
                    // delivery of ours, with no beat of any kind for the
                    // settle window, ran no turn for it: not busy, deliver
                    // flagged. A recent beat keeps it busy.
                    let now = self.clock.now_unix();
                    // A record older than the queue TTL no longer describes
                    // the aftermath of a command: ordinary busy rules apply.
                    let sent = self
                        .slash_sent_book()
                        .get(&term)
                        .map(|m| m.at)
                        .filter(|at| now - at < QUEUE_TTL_SECS);
                    let released = sent.is_some_and(|at| {
                        now - at >= SLASH_SETTLE_SECS
                            && facts
                                .last_activity_unix
                                .is_none_or(|a| now - a >= SLASH_SETTLE_SECS)
                    });
                    if !released {
                        // A busy target: the next turn_end retries it; one
                        // that follows our slash is also re-tried by tick.
                        e.slash_held = false;
                        e.busy_after_slash = sent.is_some();
                        return Step::Hold(e);
                    }
                    self.slash_sent_book().remove(&term);
                    e.after_slash_release = true;
                }
                e.busy_after_slash = false;
                self.paste_enter(e, term, text, None).await
            }
            Plan::Interrupt(term, text) => self.interrupt_paste(e, term, text).await,
            Plan::Start => {
                let now = self.clock.now_unix();
                // Step 1: the launch (once).
                if e.launched.is_none() {
                    let Op::Start {
                        harness,
                        cwd,
                        resume_sid,
                        ..
                    } = &e.op
                    else {
                        return self.refuse(&e, "runner-bad-reply").await;
                    };
                    let harness = *harness;
                    let resumed = resume_sid.clone();
                    let req = Self::launch_request(harness, cwd, resumed.clone());
                    return match self.runner.call(&req).await {
                        Err(c) => self.refuse(&e, call_reason(c)).await,
                        Ok(RunnerReply::Err { code, .. }) => {
                            self.refuse(&e, &map_code(&code)).await
                        }
                        Ok(RunnerReply::Ok { data }) => match Self::launched_id(&data) {
                            Some(id) => {
                                let dim = |k: &str, d: u16| {
                                    data.get(k)
                                        .and_then(|v| v.as_u64())
                                        .and_then(|v| u16::try_from(v).ok())
                                        .unwrap_or(d)
                                };
                                let pane_pid = Self::launched_pid(&data);
                                self.hooks.placing(&e.act_id, resumed.as_deref(), &id).await;
                                self.probe.seed_term(&id, pane_pid).await;
                                // A start beat may have come first: bind it
                                // by pane pid now, no further beat needed.
                                self.probe.bind_launched(&id, harness.as_str(), pane_pid);
                                self.hooks.launched(
                                    &id,
                                    harness.as_str(),
                                    dim("cols", 120),
                                    dim("rows", 40),
                                );
                                e.launched = Some(Launched {
                                    term_id: id,
                                    at: now,
                                    pane_pid,
                                });
                                Step::Hold(e)
                            }
                            None => self.refuse(&e, "runner-bad-reply").await,
                        },
                    };
                }
                let (term, launched_at) = match &e.launched {
                    Some(l) => (l.term_id.clone(), l.at),
                    None => return self.refuse(&e, "runner-bad-reply").await,
                };
                let text = match &e.op {
                    Op::Start { text, .. } => text.clone(),
                    _ => String::new(),
                };
                // The paste already landed: only the Enter is retried.
                if e.pasted {
                    let sid = e.bound.as_ref().map(|b| b.0.clone());
                    return self.paste_enter(e, term, text, sid).await;
                }
                // Step 2: readiness. A blocked target is NEVER typed into.
                let facts = self.probe.gate(&term);
                if facts.blocked {
                    return self.refuse(&e, "target-blocked").await;
                }
                match facts.bound_session {
                    Some(sid) => {
                        let seen = match e.bound.as_ref() {
                            Some((s, t)) if *s == sid => Some(*t),
                            _ => None,
                        };
                        let first_seen = match seen {
                            Some(t) => t,
                            None => {
                                e.bound = Some((sid.clone(), now));
                                now
                            }
                        };
                        // Quiet since the later of the first sight and the
                        // session's last beat.
                        let quiet_from =
                            first_seen.max(facts.last_activity_unix.unwrap_or(i64::MIN));
                        if now - quiet_from >= START_SETTLE_SECS {
                            return self.paste_enter(e, term, text, Some(sid)).await;
                        }
                    }
                    None => {
                        e.bound = None;
                        // Held and unbound: a missed beat is not fatal, the
                        // shared refresh (1 s guard) re-evaluates the claim,
                        // and the pane pid binds a row that already beat.
                        self.probe.refresh().await;
                        if let (Op::Start { harness, .. }, Some(l)) = (&e.op, &e.launched) {
                            self.probe
                                .bind_launched(&l.term_id, harness.as_str(), l.pane_pid);
                        }
                    }
                }
                if now - launched_at >= START_READY_SECS {
                    // Not ready in time: nothing was blocked. The terminal
                    // stays running for the operator.
                    let bound_sid = e.bound.as_ref().map(|b| b.0.clone());
                    return self
                        .refuse_with_term(&e, "not-ready", &term, bound_sid.as_deref())
                        .await;
                }
                Step::Hold(e)
            }
        }
    }

    /// Open the hidden viewer (best effort, idempotent: before the paste AND
    /// before an Enter-only retry), paste once, send Enter.
    async fn paste_enter(
        &self,
        mut e: Entry,
        term: String,
        text: String,
        session: Option<String>,
    ) -> Step {
        if !e.pasted && !e.interrupted {
            // DISPSLASH: a slash command went in earlier and may have opened
            // a panel; do not paste into the void. Held until a beat shows
            // the target took input, or the window passes.
            let mark_at = self.marks().get(&term).map(|m| m.at);
            if let Some(at) = mark_at {
                if self.clock.now_unix() - at < SLASH_SETTLE_SECS {
                    e.slash_held = true;
                    return Step::Hold(e);
                }
                self.marks().remove(&term);
                e.after_slash_release = true;
            }
            e.slash_held = false;
        }
        // DRAFTQ: before the viewer opens, so a held act sends nothing.
        if !e.pasted && !e.interrupted && self.operator_typing(&mut e, &term).await {
            return Step::Hold(e);
        }
        self.open_viewer(&term).await;
        self.paste_after_open(e, term, text, session).await
    }

    /// DRAFTQ: `true` when `draft_guard = hold` and the operator typed in
    /// `term` within [`OPERATOR_QUIET_SECS`]. Sets `typing_held` (and
    /// appends the ONE `held:operator-typing` row on the first hold); clears
    /// it when the attempt gets past the guard. `clear` never reads the
    /// signal.
    async fn operator_typing(&self, e: &mut Entry, term: &str) -> bool {
        if self.switch.draft_guard().await != DraftGuard::Hold {
            e.typing_held = false;
            return false;
        }
        let now = self.clock.now_unix();
        let typing = self
            .probe
            .gate(term)
            .last_operator_input_unix
            .is_some_and(|at| now - at < OPERATOR_QUIET_SECS);
        e.typing_held = typing;
        if typing && !e.typing_noted {
            e.typing_noted = true;
            if let Err(err) = self
                .append_outcome(
                    &e.act_id,
                    OutcomeState::Queued,
                    Some(HELD_OPERATOR_TYPING),
                    None,
                    None,
                )
                .await
            {
                tracing::warn!(act = %e.act_id, error = %err, "dispatch hold row not appended");
            }
        }
        typing
    }

    fn dirty_set(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.dirty.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// One best-effort Ctrl-U (`0x15`) on the hidden viewer. `true` when the
    /// line was cleared or the terminal is gone (nothing left to be dirty);
    /// the dirty mark follows the answer. A blocked target is never typed
    /// into: the mark stays.
    async fn clear_input(&self, term: &str) -> bool {
        if self.probe.gate(term).blocked {
            self.dirty_set().insert(term.to_string());
            return false;
        }
        let req = RunnerRequest::Keys {
            id: term.to_string(),
            viewer: SPA_VIEWER.to_string(),
            input: KeyInput::Bytes {
                bytes_b64: CTRL_U_B64.to_string(),
            },
        };
        let clean = match self.runner.call(&req).await {
            Ok(RunnerReply::Ok { .. }) => true,
            Ok(RunnerReply::Err { code, .. }) => {
                matches!(code.as_str(), "not-found" | "no-session")
            }
            Err(_) => false,
        };
        if clean {
            self.dirty_set().remove(term);
        } else {
            self.dirty_set().insert(term.to_string());
        }
        clean
    }

    /// DISP45: write ONE operator-chosen answering key into `term`'s dialog.
    ///
    /// The same explicit-key path as the rest of the service (`Keys` on the
    /// hidden viewer after `ViewerOpen`); never `paste_enter`, and the
    /// DISPFIX3 dirty set is deliberately NOT consulted (the key is not
    /// text, and typing nothing into the line cannot append to it).
    ///
    /// The caller has opened the viewer ([`Self::open_viewer`]) before it read
    /// the screen, so nothing slow lies between that read and the key. Order:
    /// spend the `(session, blocked_since)` slot (a second attempt is
    /// [`KeySend::AlreadyAnswered`], even after a failed write), run `recheck`
    /// (a SYNCHRONOUS re-read of the registry: `false` = the dialog changed,
    /// nothing is sent), then the one `Keys` call with no await in between.
    pub async fn send_answer_key(
        &self,
        term: &str,
        session: &str,
        blocked_since: i64,
        key: KeyInput,
        recheck: impl FnOnce() -> bool,
    ) -> KeySend {
        if !self.spend_key_slot(session, blocked_since) {
            return KeySend::AlreadyAnswered;
        }
        if !recheck() {
            return KeySend::Stale;
        }
        let req = RunnerRequest::Keys {
            id: term.to_string(),
            viewer: SPA_VIEWER.to_string(),
            input: key,
        };
        match self.runner.call(&req).await {
            Ok(RunnerReply::Ok { .. }) => KeySend::Sent,
            Ok(RunnerReply::Err { code, .. }) => match code.as_str() {
                "not-found" | "no-session" => KeySend::Gone,
                other => KeySend::Refused(sanitize_code(other)),
            },
            Err(_) => KeySend::Unavailable,
        }
    }

    /// Whether `(session, blocked_since)` has already had its one key
    /// sequence (without spending it).
    pub fn key_slot_spent(&self, session: &str, blocked_since: i64) -> bool {
        self.keys_sent
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .any(|(s, t)| s == session && *t == blocked_since)
    }

    /// Spend the slot: `true` for the first caller only.
    fn spend_key_slot(&self, session: &str, blocked_since: i64) -> bool {
        const CAP: usize = 512;
        let mut g = self.keys_sent.lock().unwrap_or_else(|p| p.into_inner());
        if g.iter().any(|(s, t)| s == session && *t == blocked_since) {
            return false;
        }
        if g.len() >= CAP {
            g.pop_front();
        }
        g.push_back((session.to_string(), blocked_since));
        true
    }

    /// The hidden viewer, best effort and idempotent.
    pub async fn open_viewer(&self, term: &str) {
        let _ = self
            .runner
            .call(&RunnerRequest::ViewerOpen {
                id: term.to_string(),
                viewer: SPA_VIEWER.to_string(),
            })
            .await;
    }

    /// [`paste_enter`](Self::paste_enter) with the viewer already open.
    /// DISPDRAFT: one Ctrl-U (same viewer, same attempt) before the paste;
    /// an Enter-only retry sends none.
    /// An interrupt reaches here after its Esc, so the one Ctrl-U also
    /// clears whatever the harness restored into the input line on Esc.
    async fn paste_after_open(
        &self,
        mut e: Entry,
        term: String,
        text: String,
        session: Option<String>,
    ) -> Step {
        if !e.pasted {
            // DISPDRAFT: ONE Ctrl-U before EVERY paste of dispatch text, on
            // the same hidden viewer and in the same attempt, so an
            // operator's unsent draft is discarded instead of being
            // submitted glued in front of the text. A failed Ctrl-U pastes
            // nothing (the terminal is marked dirty). An Enter-only retry
            // (`e.pasted`) never reaches here: it would erase our own paste.
            if !self.clear_input(&term).await {
                return self.refuse(&e, "input-dirty").await;
            }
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
                    if matches!(code.as_str(), "not-found" | "no-session") {
                        self.marks().remove(&term);
                        self.slash_sent_book().remove(&term);
                    }
                    return self.refuse(&e, &map_code(&code)).await;
                }
                Ok(RunnerReply::Ok { .. }) => e.pasted = true,
            }
        }
        // DISPFIX3: the daemon composed this text (it vetted it through
        // `prompt_problem` and the single-line rule for `/`), so it submits
        // it with the explicit key path. `from_composer` exists to stop a
        // HUMAN-typed Enter after a paste-only (`/` or `@`) paste; sending
        // it here made every slash delivery end `refused:paste-only`.
        let req = RunnerRequest::Enter {
            id: term.clone(),
            viewer: SPA_VIEWER.to_string(),
            blocked: false,
            from_composer: false,
        };
        match self.runner.call(&req).await {
            Err(c) => {
                self.clear_after_refused_enter(&term, None).await;
                self.refuse(&e, call_reason(c)).await
            }
            Ok(RunnerReply::Err { code, .. }) => {
                if is_busy(&code) {
                    return Step::Hold(e);
                }
                // The paste landed and the Enter was refused: clear what
                // the daemon pasted so the next delivery never lands after
                // it (one Ctrl-U; a failed cleanup marks the terminal dirty).
                self.clear_after_refused_enter(&term, Some(code.as_str()))
                    .await;
                self.refuse(&e, &map_code(&code)).await
            }
            Ok(RunnerReply::Ok { .. }) => {
                // DISP33: an interrupt says which way it went. `Esc` sent
                // is `unconfirmed` (no Interrupt beat is wired yet); a
                // target that was not working got the plain paste.
                let reason = match (&e.op, e.interrupted) {
                    (Op::InterruptPaste { .. }, true) => Some("unconfirmed"),
                    (Op::InterruptPaste { .. }, false) => Some("not-working-plain-send"),
                    _ => None,
                };
                self.delivered_why(&e, Some(&term), session.as_deref(), reason)
                    .await
            }
        }
    }

    /// The Enter after a successful paste was refused: best-effort cleanup.
    /// A terminal the runner no longer knows has nothing to clean.
    async fn clear_after_refused_enter(&self, term: &str, code: Option<&str>) {
        if matches!(code, Some("not-found" | "no-session")) {
            self.dirty_set().remove(term);
            return;
        }
        if code == Some("no-viewer") {
            self.open_viewer(term).await;
        }
        let _ = self.clear_input(term).await;
    }

    /// DISP33: the interrupt of an approved act. Order, observed on the
    /// harness: one `Esc`, then the usual paste and Enter.
    ///
    /// - blocked: refused, no key (a dialog is never typed into);
    /// - finished (`finished`/`presumed_ended`): refused `target-finished`;
    /// - a harness other than claude and omp: `interrupt-unsupported`;
    /// - WORKING: viewer open, `Esc` once (the flag is set BEFORE the key),
    ///   then ONE Ctrl-U AFTER the Esc (Claude Code can restore text into
    ///   the input line on Esc), then the paste and Enter, for a clean and a
    ///   dirty target alike; a failed `Esc` refuses and nothing is pasted, a
    ///   failed Ctrl-U refuses `input-dirty` and nothing is pasted;
    /// - any other state (waiting, cold, stalled): the plain paste, no Esc
    ///   (its one Ctrl-U comes from the paste, like every paste).
    ///
    /// A busy answer from the runner holds the act like a send, and the
    /// retry skips the key it already sent.
    async fn interrupt_paste(&self, mut e: Entry, term: String, text: String) -> Step {
        // DISPINT: a beat after the paste means the harness took the text;
        // another Enter would submit an empty line.
        if e.interrupted && e.pasted && e.beat_after_paste.is_some() {
            return self
                .delivered_why(&e, Some(&term), None, Some("unconfirmed"))
                .await;
        }
        let facts = self.probe.gate(&term);
        if facts.blocked {
            return self.refuse(&e, "target-blocked").await;
        }
        if matches!(
            facts.state,
            Some(LiveState::Finished | LiveState::PresumedEnded)
        ) {
            return self.refuse(&e, "target-finished").await;
        }
        if !matches!(e.audit.harness.as_str(), "claude" | "omp") {
            return self.refuse(&e, "interrupt-unsupported").await;
        }
        // DISPINT: bounded wait after the Esc; one cleanup, a named end.
        if e.esc_at
            .is_some_and(|at| self.clock.now_unix() - at >= INTERRUPT_SETTLE_SECS)
        {
            self.release_pasted(&e).await;
            return self.refuse(&e, "interrupt-not-confirmed").await;
        }
        if !e.interrupted && !e.plain_send {
            // DRAFTQ: no Esc, no Ctrl-U, no paste into a terminal the
            // operator is typing in.
            if self.operator_typing(&mut e, &term).await {
                return Step::Hold(e);
            }
            if facts.state == Some(LiveState::Working) {
                self.open_viewer(&term).await;
                e.interrupted = true;
                e.esc_at = Some(self.clock.now_unix());
                let esc = RunnerRequest::Keys {
                    id: term.clone(),
                    viewer: SPA_VIEWER.to_string(),
                    input: KeyInput::Named {
                        named: vec!["Esc".to_string()],
                    },
                };
                match self.runner.call(&esc).await {
                    Err(c) => return self.refuse(&e, call_reason(c)).await,
                    Ok(RunnerReply::Err { code, .. }) => {
                        return self.refuse(&e, &map_code(&code)).await;
                    }
                    Ok(RunnerReply::Ok { .. }) => {
                        // The viewer is already open: no second open
                        // between the key and the paste.
                        return self.paste_after_open(e, term, text, None).await;
                    }
                }
            } else {
                e.plain_send = true;
            }
        }
        self.paste_enter(e, term, text, None).await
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
        /// When set, a `paste` call parks here until the gate is notified.
        gate: Mutex<Option<Arc<tokio::sync::Notify>>>,
        /// Notified when a gated `paste` has arrived.
        entered: Arc<tokio::sync::Notify>,
    }

    impl FakeRunner {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::new(Vec::new()),
                script: Mutex::new(Box::new(|_| None)),
                queued: Mutex::new(VecDeque::new()),
                gate: Mutex::new(None),
                entered: Arc::new(tokio::sync::Notify::new()),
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
                    RunnerRequest::Keys { .. } => "keys",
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
                RunnerRequest::Launch { .. } => ok(serde_json::json!({"id": "tnew"})),
                _ => ok(serde_json::json!({})),
            });
            let gate = if matches!(req, RunnerRequest::Paste { .. }) {
                self.gate.lock().unwrap().clone()
            } else {
                None
            };
            let entered = self.entered.clone();
            Box::pin(async move {
                if let Some(g) = gate {
                    entered.notify_one();
                    g.notified().await;
                }
                reply
            })
        }
    }

    #[derive(Default)]
    struct FakeProbe(
        Mutex<TargetFacts>,
        Mutex<Vec<(String, Option<i64>)>>,
        std::sync::atomic::AtomicUsize,
        // DISPBIND2: every `bind_launched` call (term, harness, pane pid).
        Mutex<Vec<(String, String, Option<i64>)>>,
    );
    impl TargetProbe for FakeProbe {
        fn gate(&self, _t: &str) -> TargetFacts {
            self.0.lock().unwrap().clone()
        }
        fn seed_term<'a>(&'a self, t: &'a str, pid: Option<i64>) -> BoxFuture<'a, ()> {
            self.1.lock().unwrap().push((t.to_string(), pid));
            Box::pin(async {})
        }
        fn refresh(&self) -> BoxFuture<'_, ()> {
            self.2.fetch_add(1, Ordering::SeqCst);
            Box::pin(async {})
        }
        fn bind_launched(&self, t: &str, h: &str, pid: Option<i64>) -> bool {
            self.3
                .lock()
                .unwrap()
                .push((t.to_string(), h.to_string(), pid));
            false
        }
    }

    /// (enabled, draft_guard = hold).
    struct FakeSwitch(AtomicBool, AtomicBool);
    impl DispatchSwitch for FakeSwitch {
        fn enabled(&self) -> BoxFuture<'_, bool> {
            let v = self.0.load(Ordering::SeqCst);
            Box::pin(async move { v })
        }
        fn draft_guard(&self) -> BoxFuture<'_, DraftGuard> {
            let hold = self.1.load(Ordering::SeqCst);
            Box::pin(async move {
                if hold {
                    DraftGuard::Hold
                } else {
                    DraftGuard::Clear
                }
            })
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
        let switch = Arc::new(FakeSwitch(AtomicBool::new(true), AtomicBool::new(false)));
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
            term_id: Some("t1".into()),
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
            term_id: "t1".into(),
            text: text.into(),
        }
    }

    /// The bind of a launched child by its pane pid is announced once, so an
    /// open page shows the session of the new terminal.
    #[tokio::test]
    async fn a_bind_by_pane_pid_announces_the_terminal_once() {
        use axum::extract::{Json, State};
        let tmp = tempfile::tempdir().unwrap();
        let paths = Arc::new(KbPaths::rooted_at(tmp.path(), "bindpid"));
        let state = Arc::new(KbHandles::new("bindpid".into(), paths, chrono::Utc::now()));
        let beat = serde_json::json!({
            "session_id": "s1",
            "harness": "claude",
            "event": "start",
            "at": chrono::Utc::now().to_rfc3339(),
            "pid": 42,
        });
        let body = Json(serde_json::from_value(beat).unwrap());
        crate::routes::sessions::beat(State(state.clone()), body).await;
        let probe = LiveProbe(state.clone());
        assert!(!probe.bind_launched("term0001", "claude", Some(43)));
        assert!(probe.bind_launched("term0001", "claude", Some(42)));
        assert!(!probe.bind_launched("term0001", "claude", Some(42)));
        let told: Vec<_> = state
            .bus
            .snapshot_since(0)
            .into_iter()
            .filter(|e| e.type_ == "term.state")
            .map(|e| e.payload)
            .collect();
        assert_eq!(
            told,
            [serde_json::json!({"id": "term0001", "state": "live"})]
        );
    }

    #[tokio::test]
    async fn paste_and_enter_delivers_with_outcome_order() {
        let r = rig();
        let seq = r.send("hello");
        let out = r.svc.submit(seq, paste_op("hello")).await.unwrap();
        assert_eq!(out, SubmitOutcome::Delivered);
        assert_eq!(r.runner.ops(), ["viewer_open", "keys", "paste", "enter"]);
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
        assert_eq!(d.to.as_ref().unwrap().term_id.as_deref(), Some("tnew"));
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
                    term_id: "t1".into(),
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

    /// The person has the terminal in hand: the message waits one turn more.
    #[tokio::test]
    async fn a_stopped_turn_delivers_no_ordinary_message() {
        let r = rig();
        r.set_state(Some(LiveState::Working), false);
        let seq = r.send("later");
        r.svc.submit(seq, paste_op("later")).await.unwrap();
        assert!(r.svc.on_turn_stopped("sess-1").await.is_empty());
        assert!(r.runner.ops().is_empty());
        assert_eq!(r.state(seq), "queued");
        let out = r.svc.on_turn_end("sess-1").await;
        assert_eq!(out, vec![(seq, SubmitOutcome::Delivered)]);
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
            ok(serde_json::json!({})),
            err("busy"),
        ]);
        let seq = r.send("once");
        assert_eq!(
            r.svc.submit(seq, paste_op("once")).await.unwrap(),
            SubmitOutcome::Held
        );
        assert_eq!(r.runner.ops(), ["viewer_open", "keys", "paste", "enter"]);
        let out = r.svc.on_turn_end("sess-1").await;
        assert_eq!(out, vec![(seq, SubmitOutcome::Delivered)]);
        assert_eq!(r.runner.pasted_texts(), ["once"], "never pasted twice");
        assert_eq!(
            r.runner.ops(),
            [
                "viewer_open",
                "keys",
                "paste",
                "enter",
                "viewer_open",
                "enter"
            ],
            "the retry re-opens the hidden viewer before Enter and sends no Ctrl-U"
        );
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
            audit: AuditCtx::from_row(&Row {
                seq: 1,
                id: "d-1".into(),
                at: 1,
                kind: Kind::Send,
                from: sender(),
                to: None,
                parent: None,
                depth: 0,
                root: None,
                body: None,
                answers: None,
                rule_id: None,
                of: None,
                state: None,
                reason: None,
                consent: Consent::Free,
            }),
            launched: None,
            bound: None,
            interrupted: false,
            plain_send: false,
            after_slash_release: false,
            slash_held: false,
            busy_after_slash: false,
            esc_at: None,
            beat_after_paste: None,
            typing_held: false,
            typing_noted: false,
            operator_sends: false,
        };
        let s = format!("{op:?} {e:?}");
        assert!(!s.contains(secret), "{s}");
        assert!(s.contains("text_len"));
        let ip = Op::InterruptPaste {
            term_id: "t1".into(),
            text: secret.into(),
        };
        let s = format!("{ip:?}");
        assert!(!s.contains(secret), "{s}");
        assert!(s.contains("text_len"));
    }

    // -- DISP33 interrupt ----------------------------------------------------

    fn interrupt_op(text: &str) -> Op {
        Op::InterruptPaste {
            term_id: "t1".into(),
            text: text.into(),
        }
    }

    impl Rig {
        /// An approved interrupt to a `harness` session; returns its seq.
        fn interrupt(&self, harness: &str, body: &str) -> u64 {
            let mut n = NewRow::new(900, Kind::Interrupt, sender());
            n.consent = Consent::Operator;
            n.body_raw = Some(body);
            n.to = Some(Target {
                harness: harness.into(),
                ..target("sess-1")
            });
            let act = self.ledger.append(n).unwrap();
            let op = Actor {
                kind: FromKind::Operator,
                id: "operator".into(),
                harness: String::new(),
                strength: Strength::Operator,
            };
            let mut ap = NewRow::new(901, Kind::Approve, op);
            ap.of = Some(act.id.clone());
            ap.consent = Consent::Free;
            self.ledger.append(ap).unwrap();
            act.seq
        }
        fn esc_sent(&self) -> usize {
            self.runner
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|c| {
                    matches!(
                        c,
                        RunnerRequest::Keys { input: KeyInput::Named { named }, .. }
                            if named == &vec!["Esc".to_string()]
                    )
                })
                .count()
        }
        fn keys_sent(&self) -> usize {
            self.runner
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|c| matches!(c, RunnerRequest::Keys { .. }))
                .count()
        }
    }

    #[tokio::test]
    async fn an_unapproved_interrupt_sends_nothing() {
        let r = rig();
        r.set_state(Some(LiveState::Working), false);
        let mut n = NewRow::new(900, Kind::Interrupt, sender());
        n.consent = Consent::Operator;
        n.body_raw = Some("stop");
        n.to = Some(target("sess-1"));
        let seq = r.ledger.append(n).unwrap().seq;
        assert_eq!(
            r.svc.submit(seq, interrupt_op("stop")).await,
            Err(SubmitError::NotApproved)
        );
        assert_eq!(r.keys_sent(), 0);
        assert!(r.runner.ops().is_empty());
    }

    #[tokio::test]
    async fn a_working_target_gets_one_esc_strictly_before_the_paste() {
        let r = rig();
        r.set_state(Some(LiveState::Working), false);
        let seq = r.interrupt("claude", "stop");
        assert_eq!(
            r.svc.submit(seq, interrupt_op("stop")).await.unwrap(),
            SubmitOutcome::Delivered
        );
        assert_eq!(
            r.runner.ops(),
            vec!["viewer_open", "keys", "keys", "paste", "enter"]
        );
        let calls = r.runner.calls.lock().unwrap().clone();
        let keys: Vec<&RunnerRequest> = calls
            .iter()
            .filter(|c| matches!(c, RunnerRequest::Keys { .. }))
            .collect();
        assert_eq!(keys.len(), 2, "the Esc, then the DISPDRAFT Ctrl-U");
        assert!(matches!(
            keys[0],
            RunnerRequest::Keys { input: KeyInput::Named { named }, .. } if named == &vec!["Esc".to_string()]
        ));
        assert!(matches!(
            keys[1],
            RunnerRequest::Keys { input: KeyInput::Bytes { bytes_b64 }, .. } if bytes_b64 == CTRL_U_B64
        ));
        let last = r.rows().last().cloned().unwrap();
        assert_eq!(last.state, Some(OutcomeState::Delivered));
        assert_eq!(last.reason.as_deref(), Some("unconfirmed"));
    }

    #[tokio::test]
    async fn a_waiting_target_gets_a_plain_send_with_no_key() {
        let r = rig();
        r.set_state(Some(LiveState::Waiting), false);
        let seq = r.interrupt("omp", "stop");
        assert_eq!(
            r.svc.submit(seq, interrupt_op("stop")).await.unwrap(),
            SubmitOutcome::Delivered
        );
        assert_eq!(r.keys_sent(), 1, "only the DISPDRAFT Ctrl-U, no Esc");
        assert_eq!(r.runner.byte_keys(), ["FQ=="]);
        assert_eq!(
            r.runner.ops(),
            vec!["viewer_open", "keys", "paste", "enter"]
        );
        let last = r.rows().last().cloned().unwrap();
        assert_eq!(last.reason.as_deref(), Some("not-working-plain-send"));
    }

    #[tokio::test]
    async fn a_busy_retry_never_sends_a_second_esc() {
        let r = rig();
        r.set_state(Some(LiveState::Working), false);
        r.runner.set(Box::new(|req| match req {
            RunnerRequest::Paste { .. } => Some(err("busy")),
            _ => None,
        }));
        let seq = r.interrupt("claude", "stop");
        assert_eq!(
            r.svc.submit(seq, interrupt_op("stop")).await.unwrap(),
            SubmitOutcome::Held
        );
        assert_eq!(r.keys_sent(), 2, "the Esc and the first Ctrl-U");
        r.runner.set(Box::new(|_| None));
        let out = r.svc.on_turn_end("sess-1").await;
        assert_eq!(out, vec![(seq, SubmitOutcome::Delivered)]);
        assert_eq!(r.esc_sent(), 1, "a retry sent a second Esc");
        assert_eq!(
            r.runner.byte_keys().len(),
            2,
            "a retry whose paste never landed clears the line again"
        );
    }

    /// The Esc that stopped the turn was its own.
    #[tokio::test]
    async fn an_interrupt_goes_on_after_the_turn_it_stopped() {
        let r = rig();
        r.set_state(Some(LiveState::Working), false);
        r.runner.set(Box::new(|req| match req {
            RunnerRequest::Paste { .. } => Some(err("busy")),
            _ => None,
        }));
        let seq = r.interrupt("claude", "stop");
        assert_eq!(
            r.svc.submit(seq, interrupt_op("stop")).await.unwrap(),
            SubmitOutcome::Held
        );
        assert_eq!(r.esc_sent(), 1);
        r.runner.set(Box::new(|_| None));
        let out = r.svc.on_turn_stopped("sess-1").await;
        assert_eq!(out, vec![(seq, SubmitOutcome::Delivered)]);
        assert_eq!(r.esc_sent(), 1);
    }

    #[tokio::test]
    async fn a_failed_esc_refuses_and_pastes_nothing() {
        let r = rig();
        r.set_state(Some(LiveState::Working), false);
        r.runner.set(Box::new(|req| match req {
            RunnerRequest::Keys { .. } => Some(err("no-viewer")),
            _ => None,
        }));
        let seq = r.interrupt("claude", "stop");
        assert_eq!(
            r.svc.submit(seq, interrupt_op("stop")).await.unwrap(),
            SubmitOutcome::Refused("target-gone".into())
        );
        assert!(!r.runner.ops().contains(&"paste".to_string()));
    }

    #[tokio::test]
    async fn blocked_finished_and_unsupported_targets_get_no_key_and_no_paste() {
        for (state, blocked, harness, want) in [
            (Some(LiveState::Working), true, "claude", "target-blocked"),
            (
                Some(LiveState::Finished),
                false,
                "claude",
                "target-finished",
            ),
            (
                Some(LiveState::PresumedEnded),
                false,
                "omp",
                "target-finished",
            ),
            (
                Some(LiveState::Working),
                false,
                "codex",
                "interrupt-unsupported",
            ),
        ] {
            let r = rig();
            r.set_state(state, blocked);
            let seq = r.interrupt(harness, "stop");
            assert_eq!(
                r.svc.submit(seq, interrupt_op("stop")).await.unwrap(),
                SubmitOutcome::Refused(want.into()),
                "{harness} {state:?}"
            );
            assert_eq!(r.keys_sent(), 0);
            assert!(!r.runner.ops().contains(&"paste".to_string()));
            assert_eq!(r.state(seq), format!("refused:{want}"));
        }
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
        let _all = crate::test_log::ask_every_subscriber();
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

    // -- DISP22 carries -----------------------------------------------------

    #[tokio::test]
    async fn concurrent_submits_for_one_act_deliver_once() {
        let r = rig();
        let gate = Arc::new(tokio::sync::Notify::new());
        *r.runner.gate.lock().unwrap() = Some(gate.clone());
        let seq = r.send("once");
        let first = r.svc.submit(seq, paste_op("once"));
        let second = async {
            r.runner.entered.notified().await;
            // The first submit is parked inside the runner: its seq is
            // reserved, so a second submit is refused with no new row.
            let before = r.rows().len();
            let res = r.svc.submit(seq, paste_op("once")).await;
            assert_eq!(res, Err(SubmitError::NotQueued));
            assert_eq!(r.rows().len(), before, "no row for the refused submit");
            gate.notify_one();
        };
        let (a, _) = tokio::join!(first, second);
        assert_eq!(a.unwrap(), SubmitOutcome::Delivered);
        assert_eq!(r.runner.pasted_texts(), ["once"], "one delivery");
        assert_eq!(
            r.tail(0).iter().map(|t| (t.0, t.1)).collect::<Vec<_>>(),
            vec![
                (Kind::Send, None),
                (Kind::Outcome, Some(OutcomeState::Queued)),
                (Kind::Outcome, Some(OutcomeState::Delivered)),
            ]
        );
        // A delivered act, a refused act and an expired act are never
        // submitted again.
        assert_eq!(
            r.svc.submit(seq, paste_op("once")).await,
            Err(SubmitError::NotQueued)
        );
        assert_eq!(r.rows().len(), 3);
    }

    /// The real race: a second submit that has already READ `queued` while
    /// the first is in flight must not deliver again once the first has
    /// finished and released its reservation. With the old order (read the
    /// ledger, then reserve) the second one reserves after the first is
    /// gone and pastes a second time; reserving before the read refuses it
    /// up front.
    #[tokio::test]
    async fn a_second_submit_that_read_queued_cannot_deliver_after_the_first_finishes() {
        let r = rig();
        let gate = Arc::new(tokio::sync::Notify::new());
        *r.runner.gate.lock().unwrap() = Some(gate.clone());
        let seq = r.send("once");
        let a_done = AtomicBool::new(false);
        let first = async {
            let res = r.svc.submit(seq, paste_op("once")).await;
            a_done.store(true, Ordering::SeqCst);
            res
        };
        let driver = async {
            r.runner.entered.notified().await;
            // Park the next ledger read right after it has read.
            let entered = Arc::new(tokio::sync::Notify::new());
            let release = Arc::new(tokio::sync::Notify::new());
            *r.svc.read_park.lock().unwrap() = Some((entered.clone(), release.clone()));
            let second = r.svc.submit(seq, paste_op("once"));
            tokio::pin!(second);
            tokio::select! {
                res = &mut second => {
                    // Refused up front, without reading: let the first go.
                    gate.notify_one();
                    res
                }
                _ = entered.notified() => {
                    // The second submit holds a stale `queued` read. Let the
                    // first finish completely, then let the second go on.
                    *r.runner.gate.lock().unwrap() = None;
                    gate.notify_one();
                    while !a_done.load(Ordering::SeqCst) {
                        tokio::task::yield_now().await;
                    }
                    release.notify_one();
                    second.await
                }
            }
        };
        let (a, b) = tokio::join!(first, driver);
        assert_eq!(a.unwrap(), SubmitOutcome::Delivered);
        assert_eq!(b, Err(SubmitError::NotQueued));
        assert_eq!(r.runner.pasted_texts(), ["once"], "one paste, ever");
        assert_eq!(
            r.tail(0).iter().map(|t| (t.0, t.1)).collect::<Vec<_>>(),
            vec![
                (Kind::Send, None),
                (Kind::Outcome, Some(OutcomeState::Queued)),
                (Kind::Outcome, Some(OutcomeState::Delivered)),
            ],
            "no second queued row"
        );
    }

    #[tokio::test]
    async fn a_failed_admission_releases_the_reservation() {
        let r = rig();
        let pending = r.act(Kind::Send, Consent::Operator, Some("wait"));
        assert_eq!(
            r.svc.submit(pending, paste_op("wait")).await,
            Err(SubmitError::NotApproved)
        );
        // Approve it, and the very same seq can now be submitted.
        let id = r.rows()[0].id.clone();
        let mut ap = NewRow::new(950, Kind::Approve, daemon_actor());
        ap.of = Some(id);
        ap.from.kind = FromKind::Operator;
        r.ledger.append(ap).unwrap();
        assert_eq!(
            r.svc.submit(pending, paste_op("wait")).await.unwrap(),
            SubmitOutcome::Delivered
        );
    }

    #[tokio::test]
    async fn unreadable_ledger_past_the_ttl_drops_the_text_and_expires_in_memory() {
        let r = rig();
        r.set_state(Some(LiveState::Working), false);
        let seq = r.send("secret-ish text");
        assert_eq!(
            r.svc
                .submit(seq, paste_op("secret-ish text"))
                .await
                .unwrap(),
            SubmitOutcome::Held
        );
        // The ledger path becomes a directory: every read now fails.
        let path = r.ledger.ledger_path();
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        // Before the TTL: held, nothing typed.
        assert_eq!(
            r.svc.on_turn_end("sess-1").await,
            vec![(seq, SubmitOutcome::Held)],
            "an unreadable ledger keeps holding before the ttl"
        );
        assert!(r.runner.ops().is_empty());
        r.clock.0.store(1_000 + QUEUE_TTL_SECS, Ordering::SeqCst);
        let out = r.svc.sweep().await;
        assert_eq!(out, vec![(seq, SubmitOutcome::Refused("expired".into()))]);
        assert!(r.runner.ops().is_empty(), "expired text is never typed");
        // The text is gone and the seq is released.
        assert!(r.svc.sweep().await.is_empty());
        assert!(r.svc.on_turn_end("sess-1").await.is_empty());
    }

    #[tokio::test]
    async fn the_service_validates_term_ids_and_the_paste_cap() {
        let r = rig();
        let seq = r.send("x");
        let before = r.rows().len();
        let long = "a".repeat(33);
        for bad in ["", "T1", "t-1", "a b", "../x", long.as_str()] {
            let op = Op::PasteEnter {
                term_id: bad.into(),
                text: "x".into(),
            };
            assert_eq!(
                r.svc.submit(seq, op).await,
                Err(SubmitError::Invalid("bad-term-id")),
                "{bad:?}"
            );
            let op = Op::Kill {
                term_id: bad.into(),
            };
            assert_eq!(
                r.svc.submit(seq, op).await,
                Err(SubmitError::Invalid("bad-term-id")),
                "{bad:?}"
            );
        }
        let over = "x".repeat(BODY_MAX_BYTES + 1);
        assert_eq!(
            r.svc.submit(seq, paste_op(&over)).await,
            Err(SubmitError::Invalid("text-too-large"))
        );
        assert_eq!(r.rows().len(), before, "no row for a refused op");
        assert!(r.runner.ops().is_empty(), "no runner call");
        // Exactly 32 KiB is fine, and the refused attempts reserved nothing.
        let exact = "x".repeat(BODY_MAX_BYTES);
        let seq2 = r.act(Kind::Send, Consent::Free, Some("short"));
        assert_eq!(
            r.svc.submit(seq2, paste_op(&exact)).await.unwrap(),
            SubmitOutcome::Delivered
        );
        assert_eq!(
            r.svc.submit(seq, paste_op("x")).await.unwrap(),
            SubmitOutcome::Delivered
        );
    }

    // -- DISP22 start ---------------------------------------------------------

    fn start_op(text: &str) -> Op {
        Op::Start {
            harness: Harness::Claude,
            cwd: "/tmp/x".into(),
            text: text.into(),
            resume_sid: None,
        }
    }

    fn start_act(r: &Rig) -> u64 {
        r.act(Kind::Start, Consent::Free, Some("prompt"))
    }

    fn unbind(r: &Rig) {
        *r.probe.0.lock().unwrap() = TargetFacts::default();
    }

    #[tokio::test]
    async fn start_launches_first_and_pastes_only_after_readiness() {
        let r = rig();
        unbind(&r);
        let seq = start_act(&r);
        let out = r.svc.submit(seq, start_op("[m]\nhello")).await.unwrap();
        assert_eq!(out, SubmitOutcome::Held);
        assert_eq!(r.runner.ops(), ["launch"]);
        assert_eq!(r.state(seq), "queued", "the launch alone is not delivery");
        // The start beat has not arrived: tick for a long while, no paste.
        for dt in [1, 5, 20, 40] {
            r.clock.0.store(1_000 + dt, Ordering::SeqCst);
            assert!(r.svc.tick().await.is_empty());
        }
        assert_eq!(r.runner.ops(), ["launch"], "zero paste calls while unbound");
        assert!(r.runner.pasted_texts().is_empty());
        // The beat binds the session: settle clock starts at the first sight.
        r.set_state(Some(LiveState::Waiting), false);
        r.clock.0.store(1_050, Ordering::SeqCst);
        assert!(r.svc.tick().await.is_empty());
        r.clock.0.store(1_052, Ordering::SeqCst);
        assert!(r.svc.tick().await.is_empty(), "still settling");
        assert_eq!(r.runner.ops(), ["launch"]);
        r.clock.0.store(1_053, Ordering::SeqCst);
        let out = r.svc.tick().await;
        assert_eq!(out, vec![(seq, SubmitOutcome::Delivered)]);
        assert_eq!(
            r.runner.ops(),
            ["launch", "viewer_open", "keys", "paste", "enter"]
        );
        assert_eq!(r.runner.pasted_texts(), ["[m]\nhello"]);
        assert_eq!(
            r.runner.byte_keys(),
            ["FQ=="],
            "DISPDRAFT: the first prompt is cleared once before the paste"
        );
        assert_eq!(
            r.tail(0).iter().map(|t| (t.0, t.1)).collect::<Vec<_>>(),
            vec![
                (Kind::Start, None),
                (Kind::Outcome, Some(OutcomeState::Queued)),
                (Kind::Outcome, Some(OutcomeState::Delivered)),
            ]
        );
        let rows = r.rows();
        let d = rows.last().unwrap().to.clone().unwrap();
        assert_eq!(d.term_id.as_deref(), Some("tnew"));
        assert_eq!(d.session_id.as_deref(), Some("sess-1"), "bound child");
        assert_eq!(r.state(seq), "delivered");
        assert!(r.svc.tick().await.is_empty(), "nothing left held");
    }

    fn launch_resume_sids(r: &Rig) -> Vec<Option<String>> {
        r.runner
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter_map(|q| match q {
                RunnerRequest::Launch { resume_sid, .. } => Some(resume_sid.clone()),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn a_resume_start_launches_with_the_harness_resume_id_and_a_plain_start_without() {
        let r = rig();
        unbind(&r);
        let seq = r.act(Kind::Resume, Consent::Free, Some("words"));
        let op = Op::Start {
            harness: Harness::Claude,
            cwd: "/tmp/x".into(),
            text: "[m]\nhello".into(),
            resume_sid: Some("raw-sid-1".into()),
        };
        assert_eq!(r.svc.submit(seq, op).await.unwrap(), SubmitOutcome::Held);
        assert_eq!(launch_resume_sids(&r), [Some("raw-sid-1".to_string())]);
        // Readiness is the start's: nothing is pasted before the child binds.
        assert!(r.runner.pasted_texts().is_empty());
        let r2 = rig();
        unbind(&r2);
        let seq = start_act(&r2);
        r2.svc.submit(seq, start_op("hi")).await.unwrap();
        assert_eq!(launch_resume_sids(&r2), [None]);
    }

    #[test]
    fn a_start_debug_names_the_resume_but_never_the_text_or_the_id() {
        let op = Op::Start {
            harness: Harness::Claude,
            cwd: "/tmp/x".into(),
            text: "SECRET-WORDS".into(),
            resume_sid: Some("SECRET-SID".into()),
        };
        let d = format!("{op:?}");
        assert!(d.contains("resume: true"), "{d}");
        assert!(
            !d.contains("SECRET-WORDS") && !d.contains("SECRET-SID"),
            "{d}"
        );
    }

    #[tokio::test]
    async fn a_beat_resets_the_quiet_clock_and_a_working_state_does_not_block() {
        let r = rig();
        unbind(&r);
        let seq = start_act(&r);
        r.svc.submit(seq, start_op("hi")).await.unwrap();
        // A fresh session derives `working` from its start beat: not a
        // reason to wait.
        r.set_state(Some(LiveState::Working), false);
        r.clock.0.store(1_010, Ordering::SeqCst);
        assert!(r.svc.tick().await.is_empty());
        // A beat at 1013 restarts the quiet window.
        r.probe.0.lock().unwrap().last_activity_unix = Some(1_013);
        r.clock.0.store(1_013, Ordering::SeqCst);
        assert!(
            r.svc.tick().await.is_empty(),
            "the 1010 sight is not enough"
        );
        r.clock.0.store(1_015, Ordering::SeqCst);
        assert!(r.svc.tick().await.is_empty());
        assert_eq!(r.runner.ops(), ["launch"]);
        r.clock.0.store(1_016, Ordering::SeqCst);
        assert_eq!(r.svc.tick().await, vec![(seq, SubmitOutcome::Delivered)]);
    }

    #[tokio::test]
    async fn a_blocked_child_is_refused_and_no_key_is_ever_sent() {
        let r = rig();
        unbind(&r);
        let seq = start_act(&r);
        r.svc.submit(seq, start_op("hi")).await.unwrap();
        r.set_state(Some(LiveState::Waiting), true);
        r.clock.0.store(1_010, Ordering::SeqCst);
        let out = r.svc.tick().await;
        assert_eq!(
            out,
            vec![(seq, SubmitOutcome::Refused("target-blocked".into()))]
        );
        assert_eq!(r.runner.ops(), ["launch"], "no paste, enter, keys or kill");
        assert_eq!(r.state(seq), "refused:target-blocked");
    }

    #[tokio::test]
    async fn a_child_that_never_binds_is_refused_not_ready_after_the_ready_window() {
        let r = rig();
        unbind(&r);
        let seq = start_act(&r);
        r.svc.submit(seq, start_op("hi")).await.unwrap();
        r.clock
            .0
            .store(1_000 + START_READY_SECS - 1, Ordering::SeqCst);
        assert!(r.svc.tick().await.is_empty());
        r.clock.0.store(1_000 + START_READY_SECS, Ordering::SeqCst);
        let out = r.svc.tick().await;
        assert_eq!(out, vec![(seq, SubmitOutcome::Refused("not-ready".into()))]);
        assert_eq!(r.runner.ops(), ["launch"], "the terminal is left running");
        assert_eq!(r.state(seq), "refused:not-ready");
        let last = r.rows().pop().unwrap();
        assert_eq!(
            last.to.and_then(|t| t.term_id).as_deref(),
            Some("tnew"),
            "the refusal names the terminal that was left open"
        );
    }

    #[tokio::test]
    async fn a_start_seeds_the_launched_terminal_and_a_held_start_nudges_the_refresh() {
        let r = rig();
        unbind(&r);
        r.runner.set(Box::new(|q| match q {
            RunnerRequest::Launch { .. } => {
                Some(ok(serde_json::json!({"id": "tnew", "pane_pid": 4242})))
            }
            _ => None,
        }));
        let seq = start_act(&r);
        r.svc.submit(seq, start_op("hi")).await.unwrap();
        assert_eq!(
            *r.probe.1.lock().unwrap(),
            vec![("tnew".to_string(), Some(4242))]
        );
        assert_eq!(r.probe.2.load(Ordering::SeqCst), 0);
        r.clock.0.store(1_002, Ordering::SeqCst);
        assert!(r.svc.tick().await.is_empty());
        assert_eq!(
            r.probe.2.load(Ordering::SeqCst),
            1,
            "a held unbound start nudges the directory refresh"
        );
        // A launch reply without a pane pid seeds with None (the probe lists).
        let r = rig();
        unbind(&r);
        let seq = start_act(&r);
        r.svc.submit(seq, start_op("hi")).await.unwrap();
        assert_eq!(*r.probe.1.lock().unwrap(), vec![("tnew".to_string(), None)]);
    }

    #[tokio::test]
    async fn a_resume_start_is_seeded_and_ends_not_ready_like_any_start() {
        let r = rig();
        unbind(&r);
        let seq = start_act(&r);
        let op = Op::Start {
            harness: Harness::Claude,
            cwd: "/tmp/x".into(),
            text: "go on".into(),
            resume_sid: Some("old-sid".into()),
        };
        assert_eq!(r.svc.submit(seq, op).await.unwrap(), SubmitOutcome::Held);
        assert_eq!(*r.probe.1.lock().unwrap(), vec![("tnew".to_string(), None)]);
        r.clock.0.store(1_000 + START_READY_SECS, Ordering::SeqCst);
        assert_eq!(
            r.svc.tick().await,
            vec![(seq, SubmitOutcome::Refused("not-ready".into()))]
        );
    }

    #[tokio::test]
    async fn start_launch_failures_and_bad_ids_refuse() {
        let r = rig();
        r.runner.set(Box::new(|q| match q {
            RunnerRequest::Launch { .. } => Some(err("invalid-harness")),
            _ => None,
        }));
        let seq = start_act(&r);
        assert_eq!(
            r.svc.submit(seq, start_op("hi")).await.unwrap(),
            SubmitOutcome::Refused("runner-invalid-harness".into())
        );
        let r = rig();
        r.runner.set(Box::new(|q| match q {
            RunnerRequest::Launch { .. } => Some(ok(serde_json::json!({"id": "Bad Id"}))),
            _ => None,
        }));
        let seq = start_act(&r);
        assert_eq!(
            r.svc.submit(seq, start_op("hi")).await.unwrap(),
            SubmitOutcome::Refused("runner-bad-reply".into())
        );
    }

    #[tokio::test]
    async fn start_pause_after_launch_refuses_without_typing() {
        let r = rig();
        unbind(&r);
        let seq = start_act(&r);
        r.svc.submit(seq, start_op("hi")).await.unwrap();
        r.policy("pause", None);
        r.set_state(Some(LiveState::Waiting), false);
        r.clock.0.store(1_010, Ordering::SeqCst);
        assert_eq!(
            r.svc.tick().await,
            vec![(seq, SubmitOutcome::Refused("dispatch-paused".into()))]
        );
        assert_eq!(r.runner.ops(), ["launch"]);
    }

    #[derive(Default)]
    struct CountHooks {
        launched: Mutex<Vec<String>>,
        appended: Mutex<Vec<(u64, String)>>,
    }
    impl Hooks for CountHooks {
        fn launched(&self, id: &str, harness: &str, _c: u16, _r: u16) {
            self.launched
                .lock()
                .unwrap()
                .push(format!("{id}:{harness}"));
        }
        fn appended(&self, row: &Row) {
            self.appended
                .lock()
                .unwrap()
                .push((row.seq, row.id.clone()));
        }
    }

    #[tokio::test]
    async fn hooks_see_the_launch_and_every_appended_row() {
        let r = rig();
        let hooks = Arc::new(CountHooks::default());
        let svc = DeliveryService::new(
            r.ledger.clone(),
            r.runner.clone(),
            r.probe.clone(),
            r.switch.clone(),
            r.clock.clone(),
        )
        .with_hooks(hooks.clone());
        unbind(&r);
        let seq = start_act(&r);
        svc.submit(seq, start_op("hi")).await.unwrap();
        assert_eq!(*hooks.launched.lock().unwrap(), ["tnew:claude"]);
        r.set_state(Some(LiveState::Waiting), false);
        r.clock.0.store(1_010, Ordering::SeqCst);
        svc.tick().await;
        r.clock.0.store(1_013, Ordering::SeqCst);
        svc.tick().await;
        let seqs: Vec<u64> = hooks.appended.lock().unwrap().iter().map(|x| x.0).collect();
        assert_eq!(seqs, vec![2, 3], "queued then delivered, one call each");
    }

    #[tokio::test]
    async fn the_audit_line_names_the_act_and_never_the_text() {
        let buf = LogBuf(Arc::new(Mutex::new(Vec::new())));
        let sub = tracing_subscriber::fmt()
            .with_writer(buf.clone())
            .with_max_level(tracing::Level::TRACE)
            .finish();
        let _all = crate::test_log::ask_every_subscriber();
        let _g = tracing::subscriber::set_default(sub);
        let sentinel = "AUDIT-SENTINEL-PROMPT-7731";
        let r = rig();
        unbind(&r);
        let seq = start_act(&r);
        r.svc
            .submit(seq, start_op(&format!("[m]\n{sentinel}")))
            .await
            .unwrap();
        r.set_state(Some(LiveState::Waiting), false);
        r.clock.0.store(1_010, Ordering::SeqCst);
        r.svc.tick().await;
        r.clock.0.store(1_013, Ordering::SeqCst);
        r.svc.tick().await;
        let log = String::from_utf8_lossy(&buf.0.lock().unwrap()).into_owned();
        let audit: Vec<&str> = log.lines().filter(|l| l.contains("dispatch act")).collect();
        assert_eq!(audit.len(), 1, "one audit line per act: {log}");
        for want in ["d-1", "start", "session", "claimed", "s-1", "delivered"] {
            assert!(audit[0].contains(want), "{want} missing: {}", audit[0]);
        }
        assert!(!log.contains(sentinel), "text in the log");
        let mut hits = Vec::new();
        walk(r._tmp.path(), sentinel.as_bytes(), &mut hits);
        assert!(hits.is_empty(), "text on disk: {hits:?}");
    }
    // -- DISP23: cancel, seen, stopped chains --------------------------------

    #[tokio::test]
    async fn cancel_drops_a_held_text_and_a_later_turn_end_delivers_nothing() {
        let r = rig();
        let seq = r.send("held text");
        r.set_state(Some(LiveState::Working), false);
        assert_eq!(
            r.svc.submit(seq, paste_op("held text")).await.unwrap(),
            SubmitOutcome::Held
        );
        let id = r.rows()[0].id.clone();
        let mut stop = NewRow::new(901, Kind::Stop, sender());
        stop.consent = Consent::Free;
        stop.of = Some(id);
        r.ledger.append(stop).unwrap();
        assert!(r.svc.cancel(seq), "the held entry was dropped");
        assert!(!r.svc.cancel(seq), "and only once");
        r.set_state(Some(LiveState::Waiting), false);
        assert!(r.svc.on_turn_end("sess-1").await.is_empty());
        assert!(r.runner.pasted_texts().is_empty(), "nothing typed");
        assert_eq!(r.state(seq), "cancelled");
    }

    #[tokio::test]
    async fn on_beat_marks_a_delivered_act_seen_unconfirmed_exactly_once() {
        let r = rig();
        let seq = r.send("hello");
        assert_eq!(r.svc.on_beat("sess-1").await, 0, "nothing delivered yet");
        r.svc.submit(seq, paste_op("hello")).await.unwrap();
        assert_eq!(r.svc.on_beat("another").await, 0, "another session's beat");
        assert_eq!(r.svc.on_beat("sess-1").await, 1);
        assert_eq!(
            r.svc.on_beat("sess-1").await,
            0,
            "one row per delivered act"
        );
        let rows = r.rows();
        let seen: Vec<&Row> = rows
            .iter()
            .filter(|x| x.state == Some(OutcomeState::Seen))
            .collect();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].reason.as_deref(), Some("unconfirmed"));
        assert_eq!(r.state(seq), "seen");
        assert!(kb_core::dispatch::seen_is_unconfirmed(seq, &rows));
    }

    #[tokio::test]
    async fn forget_session_on_an_end_beat_drops_the_pending_seen_marks() {
        let r = rig();
        let seq = r.send("hello");
        r.svc.submit(seq, paste_op("hello")).await.unwrap();
        assert_eq!(r.state(seq), "delivered");
        // The beat route calls this on an `end` beat.
        r.svc.forget_session("sess-1");
        assert_eq!(r.svc.on_beat("sess-1").await, 0, "nothing left to mark");
        assert_eq!(r.state(seq), "delivered", "no seen row was written");
        // Forgetting an unknown session is a no-op.
        r.svc.forget_session("never-seen");
    }

    #[tokio::test]
    async fn the_beat_that_delivers_a_held_act_does_not_also_mark_it_seen() {
        let r = rig();
        let seq = r.send("later");
        r.set_state(Some(LiveState::Working), false);
        r.svc.submit(seq, paste_op("later")).await.unwrap();
        // The service's callers run on_beat first, then on_turn_end.
        assert_eq!(r.svc.on_beat("sess-1").await, 0);
        r.set_state(Some(LiveState::Waiting), false);
        let out = r.svc.on_turn_end("sess-1").await;
        assert_eq!(out, vec![(seq, SubmitOutcome::Delivered)]);
        assert_eq!(r.state(seq), "delivered", "not seen by its own beat");
        assert_eq!(r.svc.on_beat("sess-1").await, 1, "the NEXT beat marks it");
        assert_eq!(r.state(seq), "seen");
    }

    #[tokio::test]
    async fn a_stopped_chain_refuses_delivery_to_its_child_without_typing() {
        let r = rig();
        let mut start = NewRow::new(900, Kind::Start, sender());
        start.consent = Consent::Free;
        start.body_raw = Some("go");
        let start = r.ledger.append(start).unwrap();
        let mut out = NewRow::new(901, Kind::Outcome, daemon_actor());
        out.of = Some(start.id.clone());
        out.state = Some(OutcomeState::Delivered);
        out.to = Some(target("sess-1"));
        r.ledger.append(out).unwrap();
        let mut stop = NewRow::new(902, Kind::Stop, sender());
        stop.consent = Consent::Free;
        stop.of = Some(start.id.clone());
        r.ledger.append(stop).unwrap();
        let seq = r.send("after the stop");
        let out = r.svc.submit(seq, paste_op("after the stop")).await.unwrap();
        assert_eq!(out, SubmitOutcome::Refused("target-stopped".into()));
        assert!(r.runner.pasted_texts().is_empty());
        assert_eq!(r.state(seq), "refused:target-stopped");
    }
    fn hold(text: &str) -> PendingHold {
        PendingHold {
            raw_text: text.into(),
            cwd: None,
            held_at: 900,
        }
    }

    #[tokio::test]
    async fn a_pending_act_expires_after_the_window_and_its_text_is_dropped() {
        let r = rig();
        let pending = r.act(Kind::Send, Consent::Operator, Some("wait"));
        r.svc.hold_pending(pending, hold("raw words"));
        assert!(r.svc.has_pending_text(pending));
        // 900 + 300 = 1200: one second early nothing happens.
        r.clock.0.store(1199, Ordering::SeqCst);
        assert_eq!(r.svc.expire_pending().await, 0);
        assert_eq!(r.state(pending), "pending-operator");
        r.clock.0.store(1200, Ordering::SeqCst);
        assert_eq!(r.svc.expire_pending().await, 1);
        assert_eq!(r.state(pending), "expired");
        assert!(!r.svc.has_pending_text(pending), "the held text is gone");
        let last = r.rows().last().cloned().unwrap();
        assert_eq!(last.reason.as_deref(), Some("pending-expired"));
        assert_eq!(last.state, Some(OutcomeState::Expired));
        // Once is enough: nothing more to expire.
        assert_eq!(r.svc.expire_pending().await, 0);
        assert_eq!(r.svc.pending_count(), 0);
    }

    // DISPSTALE: the daemon's own expiry (no tap) must tell the bus: one `appended` for the one expired row.
    #[tokio::test]
    async fn the_expiry_sweep_fires_one_appended_hook_for_the_expired_row() {
        let r = rig();
        let hooks = Arc::new(CountHooks::default());
        let svc = DeliveryService::new(
            r.ledger.clone(),
            r.runner.clone(),
            r.probe.clone(),
            r.switch.clone(),
            r.clock.clone(),
        )
        .with_hooks(hooks.clone());
        let pending = r.act(Kind::Send, Consent::Operator, Some("wait"));
        svc.hold_pending(pending, hold("raw words"));
        r.clock.0.store(1199, Ordering::SeqCst);
        assert_eq!(svc.expire_pending().await, 0);
        assert!(hooks.appended.lock().unwrap().is_empty());
        r.clock.0.store(1200, Ordering::SeqCst);
        assert_eq!(svc.expire_pending().await, 1);
        let seen = hooks.appended.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "exactly one appended hook: {seen:?}");
        assert_eq!(seen[0].0, r.rows().last().unwrap().seq);
        assert_eq!(svc.expire_pending().await, 0);
        assert_eq!(hooks.appended.lock().unwrap().len(), 1, "no second fire");
    }

    #[tokio::test]
    async fn an_approved_or_denied_act_is_never_expired_and_take_returns_the_text_once() {
        let r = rig();
        let a = r.act(Kind::Send, Consent::Operator, Some("a"));
        r.svc.hold_pending(a, hold("one"));
        let taken = r.svc.take_pending(a).expect("the held text");
        assert_eq!(taken.raw_text, "one");
        assert!(r.svc.take_pending(a).is_none(), "taken once");
        assert_eq!(r.svc.pending_count(), 0, "the window closed with the take");
        // A stale entry whose act was approved meanwhile writes nothing.
        let b = r.act(Kind::Send, Consent::Operator, Some("b"));
        r.svc.track_pending(b, 900);
        let mut ap = NewRow::new(950, Kind::Approve, sender());
        ap.of = Some(r.rows().iter().find(|x| x.seq == b).unwrap().id.clone());
        r.ledger.append(ap).unwrap();
        r.clock.0.store(5_000, Ordering::SeqCst);
        assert_eq!(r.svc.expire_pending().await, 0);
        assert_eq!(r.state(b), "queued");
    }

    #[tokio::test]
    async fn drop_and_cancel_forget_the_held_text() {
        let r = rig();
        let a = r.act(Kind::Send, Consent::Operator, Some("a"));
        r.svc.hold_pending(a, hold("secret one"));
        assert!(r.svc.drop_pending(a));
        assert!(!r.svc.has_pending_text(a));
        assert!(!r.svc.drop_pending(a), "nothing left to drop");
        let b = r.act(Kind::Send, Consent::Operator, Some("b"));
        r.svc.hold_pending(b, hold("secret two"));
        r.svc.cancel(b);
        assert!(
            !r.svc.has_pending_text(b),
            "a stop drops the pending text too"
        );
    }

    #[tokio::test]
    async fn a_restarted_service_watches_pending_acts_but_has_no_text() {
        let r = rig();
        let pending = r.act(Kind::Send, Consent::Operator, Some("wait"));
        r.svc.hold_pending(pending, hold("raw"));
        let svc2 = DeliveryService::new(
            r.ledger.clone(),
            r.runner.clone(),
            r.probe.clone(),
            r.switch.clone(),
            r.clock.clone(),
        );
        svc2.expire_on_boot().await.unwrap();
        assert!(
            !svc2.has_pending_text(pending),
            "memory only: the text died with the process"
        );
        assert_eq!(svc2.pending_count(), 1, "but its window is watched");
        r.clock.0.store(1_300, Ordering::SeqCst);
        assert_eq!(svc2.expire_pending().await, 1);
        assert_eq!(r.state(pending), "expired");
    }

    #[test]
    fn a_pending_hold_never_prints_its_text() {
        let h = PendingHold {
            raw_text: "TOPSECRET".into(),
            cwd: Some("/work/private".into()),
            held_at: 1,
        };
        let shown = format!("{h:?}");
        assert!(
            !shown.contains("TOPSECRET") && !shown.contains("private"),
            "{shown}"
        );
    }

    // -- DISPFIX3 -------------------------------------------------------------

    /// A runner whose `paste`/`enter`/`keys` answers come from the REAL
    /// runner gate (`kb_term`'s `is_paste_only` and `enter_gate`), with the
    /// paste-only flag kept exactly as `rpc.rs` keeps it: set by a paste,
    /// cleared by a successful Enter and by any key.
    fn real_gate(flag: Arc<AtomicBool>) -> Script {
        Box::new(move |q| match q {
            RunnerRequest::Paste { text, .. } => {
                flag.store(
                    kb_term::runner::paste::is_paste_only(text),
                    Ordering::SeqCst,
                );
                Some(ok(serde_json::json!({})))
            }
            RunnerRequest::Enter {
                blocked,
                from_composer,
                ..
            } => match kb_term::runner::enter::enter_gate(
                *blocked,
                *from_composer,
                flag.load(Ordering::SeqCst),
            ) {
                Ok(()) => {
                    flag.store(false, Ordering::SeqCst);
                    Some(ok(serde_json::json!({})))
                }
                Err(e) => Some(err(e.code())),
            },
            RunnerRequest::Keys { .. } => {
                flag.store(false, Ordering::SeqCst);
                None
            }
            _ => None,
        })
    }

    impl FakeRunner {
        fn enters(&self) -> Vec<bool> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter_map(|r| match r {
                    RunnerRequest::Enter { from_composer, .. } => Some(*from_composer),
                    _ => None,
                })
                .collect()
        }
        /// The base64 payloads of every `Bytes` key call, in order.
        fn byte_keys(&self) -> Vec<String> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter_map(|r| match r {
                    RunnerRequest::Keys {
                        input: KeyInput::Bytes { bytes_b64 },
                        ..
                    } => Some(bytes_b64.clone()),
                    _ => None,
                })
                .collect()
        }
    }

    #[tokio::test]
    async fn slash_and_at_deliveries_pass_the_real_runner_gate() {
        for text in ["/cost", "@README.md hi", "plain words"] {
            let r = rig();
            r.runner.set(real_gate(Arc::new(AtomicBool::new(false))));
            let seq = r.send(text);
            let out = r.svc.submit(seq, paste_op(text)).await.unwrap();
            assert_eq!(out, SubmitOutcome::Delivered, "{text}");
            assert_eq!(r.state(seq), "delivered", "{text}");
            assert_eq!(
                r.runner.enters(),
                vec![false],
                "the daemon composed the text, so it submits with the explicit key path"
            );
        }
    }

    #[tokio::test]
    async fn the_fake_gate_is_faithful_a_composer_enter_after_a_slash_paste_is_refused() {
        let r = rig();
        r.runner.set(real_gate(Arc::new(AtomicBool::new(false))));
        let paste = RunnerRequest::Paste {
            id: "t1".into(),
            viewer: SPA_VIEWER.into(),
            text: "/cost".into(),
        };
        let enter = |from_composer| RunnerRequest::Enter {
            id: "t1".into(),
            viewer: SPA_VIEWER.into(),
            blocked: false,
            from_composer,
        };
        assert!(matches!(
            r.runner.call(&paste).await,
            Ok(RunnerReply::Ok { .. })
        ));
        assert!(matches!(
            r.runner.call(&enter(true)).await,
            Ok(RunnerReply::Err { code, .. }) if code == "paste-only"
        ));
        assert!(matches!(
            r.runner.call(&enter(false)).await,
            Ok(RunnerReply::Ok { .. })
        ));
    }

    /// A script whose first Enter is refused with `code` and whose later
    /// Enters follow the real gate.
    fn first_enter_refused(code: &'static str, keys: Option<&'static str>) -> Script {
        let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        Box::new(move |q| match q {
            RunnerRequest::Enter { .. } if n.fetch_add(1, Ordering::SeqCst) == 0 => Some(err(code)),
            // Only the cleanup AFTER the refused Enter fails: the
            // DISPDRAFT pre-paste Ctrl-U of the first act goes through.
            RunnerRequest::Keys { .. } if n.load(Ordering::SeqCst) > 0 => keys.map(err),
            _ => None,
        })
    }

    #[tokio::test]
    async fn a_refused_enter_clears_the_pasted_text_before_the_next_delivery() {
        let r = rig();
        r.runner.set(first_enter_refused("grid-owned", None));
        let a = r.send("first");
        assert_eq!(
            r.svc.submit(a, paste_op("first")).await.unwrap(),
            SubmitOutcome::Refused("grid-owned".into())
        );
        assert_eq!(r.state(a), "refused:grid-owned");
        // One pre-paste Ctrl-U (DISPDRAFT), then one cleanup Ctrl-U on the
        // same viewer, right after the refused Enter.
        assert_eq!(
            r.runner.ops(),
            ["viewer_open", "keys", "paste", "enter", "keys"]
        );
        assert_eq!(r.runner.byte_keys(), ["FQ==", "FQ=="]);
        let b = r.send("second");
        assert_eq!(
            r.svc.submit(b, paste_op("second")).await.unwrap(),
            SubmitOutcome::Delivered
        );
        assert_eq!(
            r.runner.ops(),
            [
                "viewer_open",
                "keys",
                "paste",
                "enter",
                "keys",
                "viewer_open",
                "keys",
                "paste",
                "enter"
            ],
            "the next paste lands after the cleanup, never onto leftover text"
        );
        assert_eq!(r.runner.pasted_texts(), ["first", "second"]);
    }

    #[tokio::test]
    async fn a_failed_cleanup_marks_the_terminal_dirty_until_one_succeeds() {
        let r = rig();
        r.runner
            .set(first_enter_refused("grid-owned", Some("grid-owned")));
        let a = r.send("first");
        assert_eq!(
            r.svc.submit(a, paste_op("first")).await.unwrap(),
            SubmitOutcome::Refused("grid-owned".into())
        );
        // The reason of the act is the Enter's, not the cleanup's.
        assert_eq!(r.state(a), "refused:grid-owned");
        let b = r.send("second");
        assert_eq!(
            r.svc.submit(b, paste_op("second")).await.unwrap(),
            SubmitOutcome::Refused("input-dirty".into())
        );
        assert_eq!(r.state(b), "refused:input-dirty");
        assert_eq!(
            r.runner.pasted_texts(),
            ["first"],
            "nothing is pasted onto a dirty line"
        );
        assert_eq!(
            r.runner.byte_keys().len(),
            3,
            "pre-paste + cleanup of the first act, one more attempt for the second"
        );
        // The runner takes the cleanup now: the next delivery goes through.
        r.runner.set(Box::new(|_| None));
        let c = r.send("third");
        assert_eq!(
            r.svc.submit(c, paste_op("third")).await.unwrap(),
            SubmitOutcome::Delivered
        );
        assert_eq!(r.runner.pasted_texts(), ["first", "third"]);
        let ops = r.runner.ops();
        let tail = &ops[ops.len() - 4..];
        assert_eq!(tail, ["viewer_open", "keys", "paste", "enter"]);
    }

    #[tokio::test]
    async fn a_busy_enter_holds_the_paste_and_sends_no_cleanup() {
        let r = rig();
        r.runner.set(first_enter_refused("busy", None));
        let a = r.send("held");
        assert_eq!(
            r.svc.submit(a, paste_op("held")).await.unwrap(),
            SubmitOutcome::Held
        );
        assert_eq!(
            r.keys_sent(),
            1,
            "only the pre-paste Ctrl-U; the paste is kept, nothing is cleared"
        );
        let out = r.svc.on_turn_end("sess-1").await;
        assert_eq!(out, vec![(a, SubmitOutcome::Delivered)]);
        assert_eq!(r.runner.pasted_texts(), ["held"]);
        assert_eq!(r.keys_sent(), 1, "the Enter-only retry sends no Ctrl-U");
    }

    // -- DISPCLEAN: a pasted, held act that ends undelivered clears the line --

    /// A rig whose first Enter is busy: the text is pasted and held.
    async fn held_after_paste(text: &str) -> (Rig, u64) {
        let r = rig();
        r.runner.set(first_enter_refused("busy", None));
        let a = r.send(text);
        assert_eq!(
            r.svc.submit(a, paste_op(text)).await.unwrap(),
            SubmitOutcome::Held
        );
        assert_eq!(
            r.keys_sent(),
            1,
            "the busy hold itself sends nothing beyond the pre-paste Ctrl-U"
        );
        (r, a)
    }

    #[tokio::test]
    async fn a_held_paste_that_is_stopped_clears_the_line() {
        let (r, a) = held_after_paste("held").await;
        let id = r.rows()[0].id.clone();
        let mut stop = NewRow::new(950, Kind::Stop, sender());
        stop.of = Some(id);
        stop.consent = Consent::Free;
        r.ledger.append(stop).unwrap();
        let out = r.svc.on_turn_end("sess-1").await;
        assert_eq!(out, vec![(a, SubmitOutcome::Refused("cancelled".into()))]);
        assert_eq!(
            r.runner.byte_keys(),
            ["FQ==", "FQ=="],
            "pre-paste + cleanup"
        );
    }

    #[tokio::test]
    async fn a_held_paste_that_expires_clears_the_line() {
        let (r, _a) = held_after_paste("held").await;
        r.clock.0.store(1_000 + QUEUE_TTL_SECS, Ordering::SeqCst);
        let out = r.svc.sweep().await;
        assert_eq!(out.len(), 1);
        assert_eq!(r.runner.byte_keys(), ["FQ==", "FQ=="]);
    }

    #[tokio::test]
    async fn a_held_paste_refused_by_a_switch_clears_the_line() {
        // paused
        let (r, a) = held_after_paste("held").await;
        r.policy("pause", None);
        let out = r.svc.on_turn_end("sess-1").await;
        assert_eq!(
            out,
            vec![(a, SubmitOutcome::Refused("dispatch-paused".into()))]
        );
        assert_eq!(r.runner.byte_keys(), ["FQ==", "FQ=="], "paused");
        // disabled
        let (r, a) = held_after_paste("held").await;
        r.switch.0.store(false, Ordering::SeqCst);
        let out = r.svc.on_turn_end("sess-1").await;
        assert_eq!(
            out,
            vec![(a, SubmitOutcome::Refused("dispatch-disabled".into()))]
        );
        assert_eq!(r.runner.byte_keys(), ["FQ==", "FQ=="], "disabled");
        // hands-off
        let (r, a) = held_after_paste("held").await;
        r.policy("hands-off", Some("sess-1"));
        let out = r.svc.on_turn_end("sess-1").await;
        assert_eq!(out, vec![(a, SubmitOutcome::Refused("hands-off".into()))]);
        assert_eq!(r.runner.byte_keys(), ["FQ==", "FQ=="], "hands-off");
    }

    #[tokio::test]
    async fn cancelling_a_pasted_held_act_marks_the_terminal_dirty_until_cleaned() {
        let (r, a) = held_after_paste("first").await;
        let id = r.rows()[0].id.clone();
        let mut stop = NewRow::new(950, Kind::Stop, sender());
        stop.of = Some(id);
        stop.consent = Consent::Free;
        r.ledger.append(stop).unwrap();
        assert!(r.svc.cancel(a));
        assert_eq!(
            r.keys_sent(),
            1,
            "the sync cancel sends nothing itself (only the pre-paste Ctrl-U)"
        );
        r.runner.set(Box::new(|_| None));
        let b = r.send("second");
        assert_eq!(
            r.svc.submit(b, paste_op("second")).await.unwrap(),
            SubmitOutcome::Delivered
        );
        let ops = r.runner.ops();
        let tail = &ops[ops.len() - 4..];
        assert_eq!(tail, ["viewer_open", "keys", "paste", "enter"]);
    }

    #[tokio::test]
    async fn a_terminal_the_runner_no_longer_knows_needs_no_cleanup_and_is_not_dirty() {
        let r = rig();
        r.runner.set(first_enter_refused("no-session", None));
        let a = r.send("first");
        assert_eq!(
            r.svc.submit(a, paste_op("first")).await.unwrap(),
            SubmitOutcome::Refused("target-gone".into())
        );
        assert_eq!(r.keys_sent(), 1, "the pre-paste Ctrl-U only, no cleanup");
        let b = r.send("second");
        assert_eq!(
            r.svc.submit(b, paste_op("second")).await.unwrap(),
            SubmitOutcome::Delivered
        );
    }

    #[tokio::test]
    async fn an_unreachable_runner_after_the_paste_marks_the_terminal_dirty() {
        let r = rig();
        let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        r.runner.set(Box::new(move |q| match q {
            RunnerRequest::Enter { .. } if n.fetch_add(1, Ordering::SeqCst) == 0 => {
                Some(Err(CallError::Unavailable))
            }
            RunnerRequest::Keys { .. } if n.load(Ordering::SeqCst) > 0 => {
                Some(Err(CallError::Unavailable))
            }
            _ => None,
        }));
        let a = r.send("first");
        assert_eq!(
            r.svc.submit(a, paste_op("first")).await.unwrap(),
            SubmitOutcome::Refused("runner-unavailable".into())
        );
        let b = r.send("second");
        assert_eq!(
            r.svc.submit(b, paste_op("second")).await.unwrap(),
            SubmitOutcome::Refused("input-dirty".into())
        );
    }

    /// Only byte keys (the Ctrl-U) fail; the named Esc goes through.
    fn ctrl_u_fails() -> Script {
        Box::new(|q| match q {
            RunnerRequest::Keys {
                input: KeyInput::Bytes { .. },
                ..
            } => Some(err("grid-owned")),
            _ => None,
        })
    }

    #[tokio::test]
    async fn a_dirty_interrupted_target_gets_esc_then_one_ctrl_u_then_paste() {
        let r = rig();
        r.svc.dirty_set().insert("t1".to_string());
        r.set_state(Some(LiveState::Working), false);
        let seq = r.interrupt("claude", "stop");
        assert_eq!(
            r.svc.submit(seq, interrupt_op("stop")).await.unwrap(),
            SubmitOutcome::Delivered
        );
        // Claude Code can restore text into the input line on Esc, so the
        // one Ctrl-U must come AFTER the Esc.
        assert_eq!(
            keys_calls(&r),
            [
                named("Esc"),
                KeyInput::Bytes {
                    bytes_b64: CTRL_U_B64.to_string()
                }
            ]
        );
        assert_eq!(r.runner.byte_keys(), ["FQ=="], "exactly one Ctrl-U");
        assert_eq!(
            r.runner.ops(),
            vec!["viewer_open", "keys", "keys", "paste", "enter"]
        );
        assert!(r.svc.dirty_set().is_empty());
        let last = r.rows().last().cloned().unwrap();
        assert_eq!(last.state, Some(OutcomeState::Delivered));
        assert_eq!(last.reason.as_deref(), Some("unconfirmed"));
    }

    #[tokio::test]
    async fn a_dirty_interrupt_whose_ctrl_u_fails_pastes_nothing_and_stays_dirty() {
        let r = rig();
        r.svc.dirty_set().insert("t1".to_string());
        r.set_state(Some(LiveState::Working), false);
        r.runner.set(ctrl_u_fails());
        let seq = r.interrupt("claude", "stop");
        assert_eq!(
            r.svc.submit(seq, interrupt_op("stop")).await.unwrap(),
            SubmitOutcome::Refused("input-dirty".into())
        );
        assert_eq!(keys_calls(&r).first(), Some(&named("Esc")));
        assert_eq!(r.runner.byte_keys(), ["FQ=="], "one Ctrl-U attempt");
        assert!(r.runner.pasted_texts().is_empty());
        assert!(r.svc.dirty_set().contains("t1"));
    }

    // -- DISPDRAFT: one Ctrl-U before EVERY paste ----------------------------

    #[tokio::test]
    async fn a_plain_send_clears_the_line_then_pastes_then_enters() {
        let r = rig();
        assert!(r.svc.dirty_set().is_empty(), "the terminal is not dirty");
        let a = r.send("hello");
        assert_eq!(
            r.svc.submit(a, paste_op("hello")).await.unwrap(),
            SubmitOutcome::Delivered
        );
        assert_eq!(r.runner.ops(), ["viewer_open", "keys", "paste", "enter"]);
        assert_eq!(r.runner.byte_keys(), ["FQ=="]);
        assert!(r.svc.dirty_set().is_empty());
    }

    #[tokio::test]
    async fn a_failed_pre_paste_ctrl_u_pastes_nothing_and_marks_dirty() {
        let r = rig();
        r.runner.set(Box::new(|q| match q {
            RunnerRequest::Keys { .. } => Some(err("grid-owned")),
            _ => None,
        }));
        let a = r.send("first");
        assert_eq!(
            r.svc.submit(a, paste_op("first")).await.unwrap(),
            SubmitOutcome::Refused("input-dirty".into())
        );
        assert_eq!(r.state(a), "refused:input-dirty");
        assert!(!r.runner.ops().contains(&"paste".to_string()));
        assert!(!r.runner.ops().contains(&"enter".to_string()));
        assert!(r.svc.dirty_set().contains("t1"));
        // The runner takes the key now: the next delivery clears the mark.
        r.runner.set(Box::new(|_| None));
        let b = r.send("second");
        assert_eq!(
            r.svc.submit(b, paste_op("second")).await.unwrap(),
            SubmitOutcome::Delivered
        );
        assert_eq!(r.runner.pasted_texts(), ["second"]);
        assert!(
            r.svc.dirty_set().is_empty(),
            "a good Ctrl-U clears the mark"
        );
    }

    #[tokio::test]
    async fn a_blocked_target_gets_neither_ctrl_u_nor_paste() {
        let r = rig();
        r.set_state(Some(LiveState::Working), true);
        let a = r.send("hello");
        assert_eq!(
            r.svc.submit(a, paste_op("hello")).await.unwrap(),
            SubmitOutcome::Refused("target-blocked".into())
        );
        assert_eq!(r.keys_sent(), 0, "no Ctrl-U into a dialog");
        assert!(!r.runner.ops().contains(&"paste".to_string()));
        assert!(r.runner.ops().is_empty(), "{:?}", r.runner.ops());
    }

    #[tokio::test]
    async fn a_slash_command_gets_one_ctrl_u_first() {
        let r = slash_rig();
        deliver_slash(&r).await;
        assert_eq!(r.runner.ops(), ["viewer_open", "keys", "paste", "enter"]);
        assert_eq!(r.runner.byte_keys(), ["FQ=="]);
        assert_eq!(r.runner.pasted_texts(), ["/compact"]);
    }

    #[tokio::test]
    async fn a_busy_paste_retry_clears_again_but_an_enter_only_retry_does_not() {
        // The paste is busy once: nothing landed, so the retry clears again.
        let r = rig();
        let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        r.runner.set(Box::new(move |q| match q {
            RunnerRequest::Paste { .. } if n.fetch_add(1, Ordering::SeqCst) == 0 => {
                Some(err("busy"))
            }
            _ => None,
        }));
        let a = r.send("hello");
        assert_eq!(
            r.svc.submit(a, paste_op("hello")).await.unwrap(),
            SubmitOutcome::Held
        );
        assert_eq!(r.runner.byte_keys().len(), 1);
        let out = r.svc.on_turn_end("sess-1").await;
        assert_eq!(out, vec![(a, SubmitOutcome::Delivered)]);
        assert_eq!(
            r.runner.byte_keys().len(),
            2,
            "one Ctrl-U per paste attempt"
        );
        // The paste lands, the Enter is busy once: the retry is Enter-only.
        let r = rig();
        r.runner.set(first_enter_refused("busy", None));
        let b = r.send("held");
        assert_eq!(
            r.svc.submit(b, paste_op("held")).await.unwrap(),
            SubmitOutcome::Held
        );
        assert_eq!(r.runner.byte_keys().len(), 1);
        let out = r.svc.on_turn_end("sess-1").await;
        assert_eq!(out, vec![(b, SubmitOutcome::Delivered)]);
        assert_eq!(
            r.runner.byte_keys().len(),
            1,
            "a Ctrl-U on the Enter retry would erase our own paste"
        );
        assert_eq!(
            r.runner.ops().iter().filter(|o| *o == "paste").count(),
            1,
            "never pasted twice"
        );
    }

    #[tokio::test]
    async fn an_interrupt_sends_esc_then_ctrl_u_then_text() {
        let r = rig();
        r.set_state(Some(LiveState::Working), false);
        let seq = r.interrupt("claude", "stop");
        assert_eq!(
            r.svc.submit(seq, interrupt_op("stop")).await.unwrap(),
            SubmitOutcome::Delivered
        );
        assert_eq!(
            r.runner.ops(),
            ["viewer_open", "keys", "keys", "paste", "enter"]
        );
        assert_eq!(
            keys_calls(&r),
            [
                named("Esc"),
                KeyInput::Bytes {
                    bytes_b64: CTRL_U_B64.to_string()
                }
            ]
        );
        assert_eq!(r.runner.pasted_texts(), ["stop"]);
    }

    #[tokio::test]
    async fn ctrl_u_not_found_is_clean_and_proceeds() {
        let r = rig();
        r.runner.set(Box::new(|q| match q {
            RunnerRequest::Keys { .. } => Some(err("not-found")),
            _ => None,
        }));
        let a = r.send("hello");
        assert_eq!(
            r.svc.submit(a, paste_op("hello")).await.unwrap(),
            SubmitOutcome::Delivered
        );
        assert_eq!(r.runner.pasted_texts(), ["hello"]);
        assert!(r.svc.dirty_set().is_empty());
    }

    // ---- DISP45: the keys-fallback answer key -------------------------

    fn named(k: &str) -> KeyInput {
        KeyInput::Named {
            named: vec![k.to_string()],
        }
    }

    fn keys_calls(r: &Rig) -> Vec<KeyInput> {
        r.runner
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter_map(|c| match c {
                RunnerRequest::Keys { input, .. } => Some(input.clone()),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn an_answer_key_is_exactly_one_key_once_per_block() {
        let r = rig();
        let out = r
            .svc
            .send_answer_key("t1", "s-1", 100, named("1"), || true)
            .await;
        assert_eq!(out, KeySend::Sent);
        assert_eq!(r.runner.ops(), ["keys"]);
        assert_eq!(keys_calls(&r), [named("1")]);
        // The same block again, with the other key: nothing reaches the runner.
        let again = r
            .svc
            .send_answer_key("t1", "s-1", 100, named("Esc"), || true)
            .await;
        assert_eq!(again, KeySend::AlreadyAnswered);
        assert_eq!(r.runner.ops(), ["keys"]);
        // A later block of the same session is a new slot.
        let next = r
            .svc
            .send_answer_key("t1", "s-1", 101, named("Esc"), || true)
            .await;
        assert_eq!(next, KeySend::Sent);
        assert_eq!(keys_calls(&r), [named("1"), named("Esc")]);
    }

    #[tokio::test]
    async fn a_changed_registry_at_write_time_sends_nothing() {
        let r = rig();
        let out = r
            .svc
            .send_answer_key("t1", "s-1", 100, named("1"), || false)
            .await;
        assert_eq!(out, KeySend::Stale);
        assert!(keys_calls(&r).is_empty(), "no key after a failed re-check");
    }

    #[tokio::test]
    async fn a_failed_write_still_spends_the_slot() {
        let r = rig();
        r.runner.set(Box::new(|q| match q {
            RunnerRequest::Keys { .. } => Some(Err(CallError::Unavailable)),
            _ => None,
        }));
        let first = r
            .svc
            .send_answer_key("t1", "s-1", 100, named("1"), || true)
            .await;
        assert_eq!(first, KeySend::Unavailable);
        assert!(r.svc.key_slot_spent("s-1", 100));
        let second = r
            .svc
            .send_answer_key("t1", "s-1", 100, named("1"), || true)
            .await;
        assert_eq!(second, KeySend::AlreadyAnswered);
        assert_eq!(keys_calls(&r).len(), 1);
    }

    #[tokio::test]
    async fn runner_codes_map_to_gone_or_a_sanitized_refusal() {
        for (code, want) in [
            ("not-found", KeySend::Gone),
            ("no-session", KeySend::Gone),
            ("grid-owned", KeySend::Refused("grid-owned".into())),
            ("Bad Code!", KeySend::Refused("unknown".into())),
        ] {
            let r = rig();
            r.runner.set(Box::new(move |q| match q {
                RunnerRequest::Keys { .. } => Some(err(code)),
                _ => None,
            }));
            let out = r
                .svc
                .send_answer_key("t1", "s-1", 100, named("1"), || true)
                .await;
            assert_eq!(out, want, "{code}");
        }
    }

    #[tokio::test]
    async fn a_dirty_terminal_still_gets_the_answer_key_and_no_cleanup() {
        let r = rig();
        r.svc.dirty_set().insert("t1".to_string());
        let out = r
            .svc
            .send_answer_key("t1", "s-1", 100, named("Esc"), || true)
            .await;
        assert_eq!(out, KeySend::Sent);
        // One key, the answer: no Ctrl-U cleanup first, the mark untouched.
        assert_eq!(keys_calls(&r), [named("Esc")]);
        assert!(r.svc.dirty_set().contains("t1"));
    }

    // -- DISPSLASH hold after a slash delivery --------------------------------

    fn delivered_reason(r: &Rig, act_seq: u64) -> Option<String> {
        let id = r
            .rows()
            .iter()
            .find(|x| x.seq == act_seq)
            .unwrap()
            .id
            .clone();
        r.rows()
            .iter()
            .find(|x| {
                x.kind == Kind::Outcome
                    && x.state == Some(OutcomeState::Delivered)
                    && x.of.as_deref() == Some(id.as_str())
            })
            .and_then(|x| x.reason.clone())
    }

    fn slash_rig() -> Rig {
        let r = rig();
        r.runner.set(real_gate(Arc::new(AtomicBool::new(false))));
        r.set_state(Some(LiveState::Waiting), false);
        r
    }

    async fn deliver_slash(r: &Rig) {
        let a = r.send("/compact");
        assert_eq!(
            r.svc.submit(a, paste_op("/compact")).await.unwrap(),
            SubmitOutcome::Delivered
        );
    }

    #[tokio::test]
    async fn a_delivery_after_a_slash_is_held_and_pastes_nothing() {
        let r = slash_rig();
        deliver_slash(&r).await;
        r.clock.0.store(1_001, Ordering::SeqCst);
        let b = r.send("hello");
        assert_eq!(
            r.svc.submit(b, paste_op("hello")).await.unwrap(),
            SubmitOutcome::Held
        );
        assert_eq!(
            r.runner.pasted_texts(),
            ["/compact"],
            "zero pastes for the held act"
        );
        assert_eq!(r.state(b), "queued");
        // Nothing changes while the window runs.
        assert!(r.svc.tick().await.is_empty());
        assert_eq!(r.runner.pasted_texts(), ["/compact"]);
    }

    #[tokio::test]
    async fn a_prompt_beat_after_the_slash_releases_the_hold() {
        let r = slash_rig();
        deliver_slash(&r).await;
        let b = r.send("hello");
        r.clock.0.store(1_002, Ordering::SeqCst);
        assert_eq!(
            r.svc.submit(b, paste_op("hello")).await.unwrap(),
            SubmitOutcome::Held
        );
        r.svc.on_beat("sess-1").await;
        assert_eq!(r.svc.tick().await, vec![(b, SubmitOutcome::Delivered)]);
        assert_eq!(r.runner.pasted_texts(), ["/compact", "hello"]);
        assert_eq!(
            delivered_reason(&r, b),
            None,
            "a beat confirmed it: no caveat"
        );
    }

    #[tokio::test]
    async fn a_beat_in_the_same_second_as_the_slash_does_not_release() {
        let r = slash_rig();
        deliver_slash(&r).await;
        let b = r.send("hello");
        assert_eq!(
            r.svc.submit(b, paste_op("hello")).await.unwrap(),
            SubmitOutcome::Held
        );
        r.svc.on_beat("sess-1").await;
        assert!(r.svc.tick().await.is_empty());
        assert_eq!(r.runner.pasted_texts(), ["/compact"]);
    }

    #[tokio::test]
    async fn past_the_window_the_held_act_is_delivered_unconfirmed_after_slash() {
        let r = slash_rig();
        deliver_slash(&r).await;
        let b = r.send("hello");
        assert_eq!(
            r.svc.submit(b, paste_op("hello")).await.unwrap(),
            SubmitOutcome::Held
        );
        r.clock
            .0
            .store(1_000 + SLASH_SETTLE_SECS - 1, Ordering::SeqCst);
        assert!(r.svc.tick().await.is_empty(), "still inside the window");
        r.clock.0.store(1_000 + SLASH_SETTLE_SECS, Ordering::SeqCst);
        assert_eq!(r.svc.tick().await, vec![(b, SubmitOutcome::Delivered)]);
        assert_eq!(r.runner.pasted_texts(), ["/compact", "hello"]);
        assert_eq!(
            delivered_reason(&r, b).as_deref(),
            Some("unconfirmed-after-slash")
        );
        // The mark is spent: the next delivery goes straight through.
        let c = r.send("again");
        assert_eq!(
            r.svc.submit(c, paste_op("again")).await.unwrap(),
            SubmitOutcome::Delivered
        );
        assert_eq!(delivered_reason(&r, c), None);
    }

    #[tokio::test]
    async fn a_released_plain_send_interrupt_says_the_slash_caveat_not_plain_send() {
        let r = slash_rig();
        deliver_slash(&r).await;
        let seq = r.interrupt("claude", "hello");
        assert_eq!(
            r.svc.submit(seq, interrupt_op("hello")).await.unwrap(),
            SubmitOutcome::Held
        );
        assert_eq!(r.esc_sent(), 0, "a target that is not working gets no Esc");
        r.clock.0.store(1_000 + SLASH_SETTLE_SECS, Ordering::SeqCst);
        assert_eq!(r.svc.tick().await, vec![(seq, SubmitOutcome::Delivered)]);
        assert_eq!(
            delivered_reason(&r, seq).as_deref(),
            Some("unconfirmed-after-slash")
        );
        assert_eq!(
            r.esc_sent(),
            0,
            "never an Esc on the daemon's own initiative"
        );
    }

    #[tokio::test]
    async fn a_plain_delivery_sets_no_mark_and_another_terminal_is_unaffected() {
        let r = slash_rig();
        let a = r.send("hello");
        r.svc.submit(a, paste_op("hello")).await.unwrap();
        let b = r.send("again");
        assert_eq!(
            r.svc.submit(b, paste_op("again")).await.unwrap(),
            SubmitOutcome::Delivered
        );
        // A slash on t1 does not hold a send to t2.
        deliver_slash(&r).await;
        let c = r.send("other terminal");
        let op = Op::PasteEnter {
            term_id: "t2".into(),
            text: "other terminal".into(),
        };
        assert_eq!(r.svc.submit(c, op).await.unwrap(), SubmitOutcome::Delivered);
    }

    #[tokio::test]
    async fn an_interrupt_that_sent_its_esc_is_not_held_by_a_slash_mark() {
        let r = slash_rig();
        deliver_slash(&r).await;
        r.set_state(Some(LiveState::Working), false);
        let seq = r.interrupt("claude", "stop");
        assert_eq!(
            r.svc.submit(seq, interrupt_op("stop")).await.unwrap(),
            SubmitOutcome::Delivered
        );
        assert_eq!(r.esc_sent(), 1, "the one Esc");
    }

    #[tokio::test]
    async fn the_queue_ttl_still_ends_a_slash_hold() {
        let r = slash_rig();
        deliver_slash(&r).await;
        let b = r.send("hello");
        assert_eq!(
            r.svc.submit(b, paste_op("hello")).await.unwrap(),
            SubmitOutcome::Held
        );
        r.clock
            .0
            .store(1_000 + QUEUE_TTL_SECS + 1, Ordering::SeqCst);
        let out = r.svc.sweep().await;
        assert_eq!(out, vec![(b, SubmitOutcome::Refused("expired".into()))]);
        assert_eq!(r.runner.pasted_texts(), ["/compact"]);
    }

    #[tokio::test]
    async fn a_slash_held_act_that_ends_undelivered_sends_no_cleanup_key() {
        // DISPCLEAN x DISPSLASH: the act held behind the after-slash mark has
        // pasted nothing, so no Ctrl-U is sent for it and the terminal is not
        // marked dirty (the next delivery pastes without a cleanup key).
        let r = slash_rig();
        deliver_slash(&r).await;
        let base = r.keys_sent();
        // Expiry through the sweeper.
        let b = r.send("hello");
        assert_eq!(
            r.svc.submit(b, paste_op("hello")).await.unwrap(),
            SubmitOutcome::Held
        );
        r.clock
            .0
            .store(1_000 + QUEUE_TTL_SECS + 1, Ordering::SeqCst);
        let out = r.svc.sweep().await;
        assert_eq!(out, vec![(b, SubmitOutcome::Refused("expired".into()))]);
        assert_eq!(r.keys_sent(), base, "no cleanup key for a held act");
        // A stop through the sync cancel leaves no dirty mark either.
        let r = slash_rig();
        deliver_slash(&r).await;
        let base = r.keys_sent();
        let c = r.send("hello");
        assert_eq!(
            r.svc.submit(c, paste_op("hello")).await.unwrap(),
            SubmitOutcome::Held
        );
        assert!(r.svc.cancel(c));
        assert_eq!(r.keys_sent(), base);
        assert!(r.svc.dirty_set().is_empty(), "nothing was pasted");
    }

    #[tokio::test]
    async fn a_forgotten_session_releases_its_mark() {
        // The session ending drops its mark.
        let r2 = slash_rig();
        deliver_slash(&r2).await;
        r2.svc.forget_session("sess-1");
        let c = r2.send("hello");
        assert_eq!(
            r2.svc.submit(c, paste_op("hello")).await.unwrap(),
            SubmitOutcome::Delivered
        );
    }
    // -- DISPSLASH2 busy-after-slash is bounded --------------------------------

    fn set_activity(r: &Rig, at: Option<i64>) {
        r.probe.0.lock().unwrap().last_activity_unix = at;
    }

    /// A slash delivered at t=1000, then the harness fired a `prompt` beat
    /// (state `working`) and nothing else, and `hello` was sent at t=1005.
    async fn slash_then_working_then_send(r: &Rig) -> u64 {
        deliver_slash(r).await;
        r.set_state(Some(LiveState::Working), false);
        r.clock.0.store(1_002, Ordering::SeqCst);
        r.svc.on_beat("sess-1").await;
        set_activity(r, Some(1_002));
        r.clock.0.store(1_005, Ordering::SeqCst);
        let b = r.send("hello");
        assert_eq!(
            r.svc.submit(b, paste_op("hello")).await.unwrap(),
            SubmitOutcome::Held
        );
        assert_eq!(r.runner.pasted_texts(), ["/compact"]);
        b
    }

    #[tokio::test]
    async fn a_working_target_with_no_beat_after_a_slash_is_released_unconfirmed() {
        let r = slash_rig();
        let b = slash_then_working_then_send(&r).await;
        r.clock.0.store(1_021, Ordering::SeqCst);
        assert!(
            r.svc.tick().await.is_empty(),
            "20 s since the slash, not since the beat"
        );
        r.clock.0.store(1_030, Ordering::SeqCst);
        assert_eq!(r.svc.tick().await, vec![(b, SubmitOutcome::Delivered)]);
        assert_eq!(r.runner.pasted_texts(), ["/compact", "hello"]);
        assert_eq!(
            delivered_reason(&r, b).as_deref(),
            Some("unconfirmed-after-slash")
        );
    }

    #[tokio::test]
    async fn a_later_beat_keeps_the_working_target_held() {
        let r = slash_rig();
        let b = slash_then_working_then_send(&r).await;
        set_activity(&r, Some(1_025));
        r.clock.0.store(1_030, Ordering::SeqCst);
        assert!(r.svc.tick().await.is_empty());
        assert_eq!(r.runner.pasted_texts(), ["/compact"]);
        assert_eq!(r.state(b), "queued");
    }

    #[tokio::test]
    async fn a_turn_end_releases_the_busy_hold_with_no_caveat() {
        let r = slash_rig();
        let b = slash_then_working_then_send(&r).await;
        r.clock.0.store(1_008, Ordering::SeqCst);
        r.set_state(Some(LiveState::Waiting), false);
        r.svc.on_beat("sess-1").await;
        let out = r.svc.on_turn_end("sess-1").await;
        assert_eq!(out, vec![(b, SubmitOutcome::Delivered)]);
        assert_eq!(delivered_reason(&r, b), None);
    }

    #[tokio::test]
    async fn a_turn_end_clears_the_record_so_a_later_quiet_working_target_stays_held() {
        let r = slash_rig();
        let b = slash_then_working_then_send(&r).await;
        r.clock.0.store(1_008, Ordering::SeqCst);
        r.set_state(Some(LiveState::Waiting), false);
        r.svc.on_beat("sess-1").await;
        assert_eq!(
            r.svc.on_turn_end("sess-1").await,
            vec![(b, SubmitOutcome::Delivered)]
        );
        r.set_state(Some(LiveState::Working), false);
        set_activity(&r, None);
        r.clock.0.store(1_100, Ordering::SeqCst);
        let c = r.send("again");
        assert_eq!(
            r.svc.submit(c, paste_op("again")).await.unwrap(),
            SubmitOutcome::Held
        );
        assert!(r.svc.tick().await.is_empty());
    }

    #[tokio::test]
    async fn a_later_non_slash_delivery_drops_the_record() {
        let r = slash_rig();
        deliver_slash(&r).await;
        // Past the window, target idle: a plain delivery goes out.
        r.clock.0.store(1_030, Ordering::SeqCst);
        let b = r.send("do X");
        assert_eq!(
            r.svc.submit(b, paste_op("do X")).await.unwrap(),
            SubmitOutcome::Delivered
        );
        // A real turn is running and has been quiet for 30 s.
        r.set_state(Some(LiveState::Working), false);
        set_activity(&r, Some(1_030));
        r.clock.0.store(1_060, Ordering::SeqCst);
        let c = r.send("third");
        assert_eq!(
            r.svc.submit(c, paste_op("third")).await.unwrap(),
            SubmitOutcome::Held
        );
        r.clock.0.store(1_100, Ordering::SeqCst);
        assert!(r.svc.tick().await.is_empty());
        assert_eq!(r.runner.pasted_texts(), ["/compact", "do X"]);
    }

    #[tokio::test]
    async fn a_record_older_than_the_queue_ttl_is_ignored() {
        let r = slash_rig();
        deliver_slash(&r).await;
        r.set_state(Some(LiveState::Working), false);
        set_activity(&r, None);
        r.clock
            .0
            .store(1_000 + QUEUE_TTL_SECS + 5, Ordering::SeqCst);
        let b = r.send("late");
        assert_eq!(
            r.svc.submit(b, paste_op("late")).await.unwrap(),
            SubmitOutcome::Held
        );
        assert!(r.svc.tick().await.is_empty());
        assert_eq!(r.runner.pasted_texts(), ["/compact"]);
    }

    #[tokio::test]
    async fn a_gone_terminal_drops_the_record() {
        let r = slash_rig();
        deliver_slash(&r).await;
        r.runner.set(Box::new(|q| match q {
            RunnerRequest::Paste { .. } => Some(err("not-found")),
            _ => None,
        }));
        r.clock.0.store(1_030, Ordering::SeqCst);
        let b = r.send("gone");
        assert_eq!(
            r.svc.submit(b, paste_op("gone")).await.unwrap(),
            SubmitOutcome::Refused("target-gone".into())
        );
        r.runner.set(real_gate(Arc::new(AtomicBool::new(false))));
        r.set_state(Some(LiveState::Working), false);
        set_activity(&r, None);
        r.clock.0.store(1_100, Ordering::SeqCst);
        let c = r.send("back");
        assert_eq!(
            r.svc.submit(c, paste_op("back")).await.unwrap(),
            SubmitOutcome::Held
        );
        assert!(r.svc.tick().await.is_empty());
    }

    #[tokio::test]
    async fn a_forgotten_session_drops_the_busy_after_slash_record() {
        let r = slash_rig();
        deliver_slash(&r).await;
        r.svc.forget_session("sess-1");
        r.set_state(Some(LiveState::Working), false);
        r.clock.0.store(1_030, Ordering::SeqCst);
        let b = r.send("hello");
        assert_eq!(
            r.svc.submit(b, paste_op("hello")).await.unwrap(),
            SubmitOutcome::Held,
            "a plain busy target is held as before"
        );
        assert!(r.svc.tick().await.is_empty());
    }

    #[tokio::test]
    async fn a_working_target_never_sent_a_slash_is_held_and_not_retried_by_tick() {
        let r = slash_rig();
        r.set_state(Some(LiveState::Working), false);
        set_activity(&r, None);
        let b = r.send("hello");
        assert_eq!(
            r.svc.submit(b, paste_op("hello")).await.unwrap(),
            SubmitOutcome::Held
        );
        assert!(
            r.svc.lock().held.values().all(|e| !e.busy_after_slash),
            "no slash was sent: the entry is not a busy-after-slash hold"
        );
        r.clock.0.store(1_500, Ordering::SeqCst);
        assert!(r.svc.tick().await.is_empty());
        assert!(r.runner.pasted_texts().is_empty());
    }

    #[tokio::test]
    async fn the_queue_ttl_still_ends_a_busy_after_slash_hold() {
        let r = slash_rig();
        let b = slash_then_working_then_send(&r).await;
        // The act was queued at t=1005; a beat keeps the target busy.
        set_activity(&r, Some(1_005 + QUEUE_TTL_SECS));
        r.clock
            .0
            .store(1_005 + QUEUE_TTL_SECS + 1, Ordering::SeqCst);
        let out = r.svc.sweep().await;
        assert_eq!(out, vec![(b, SubmitOutcome::Refused("expired".into()))]);
    }

    #[tokio::test]
    async fn a_blocked_target_after_a_slash_still_refuses() {
        let r = slash_rig();
        deliver_slash(&r).await;
        r.set_state(Some(LiveState::Working), true);
        r.clock.0.store(1_030, Ordering::SeqCst);
        let b = r.send("hello");
        assert_eq!(
            r.svc.submit(b, paste_op("hello")).await.unwrap(),
            SubmitOutcome::Refused("target-blocked".into())
        );
    }

    // -- DISPINT ---------------------------------------------------------------

    /// A script that answers the first `n` Enters `busy-pty`.
    fn enter_busy_times(n: usize) -> Script {
        let c = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        Box::new(move |q| match q {
            RunnerRequest::Enter { .. } if c.fetch_add(1, Ordering::SeqCst) < n => {
                Some(err("busy-pty"))
            }
            _ => None,
        })
    }

    fn enter_count(r: &Rig) -> usize {
        r.runner.enters().len()
    }

    /// The d-108 shape: the interrupted turn's `turn_end` lands while the
    /// attempt is between the Esc and the Enter (so the entry is not held and
    /// `on_turn_end` finds nothing), then the Enter answers busy. Only the
    /// `tick` retry can end it.
    #[tokio::test]
    async fn a_turn_end_mid_attempt_then_a_busy_enter_is_retried_by_tick() {
        let r = rig();
        r.set_state(Some(LiveState::Working), false);
        r.runner.set(enter_busy_times(1));
        let gate = Arc::new(tokio::sync::Notify::new());
        *r.runner.gate.lock().unwrap() = Some(gate.clone());
        let seq = r.interrupt("claude", "stop");
        let first = r.svc.submit(seq, interrupt_op("stop"));
        let driver = async {
            r.runner.entered.notified().await;
            // The interrupted turn ends between the Esc and the Enter.
            assert!(r.svc.on_turn_end("sess-1").await.is_empty());
            *r.runner.gate.lock().unwrap() = None;
            gate.notify_one();
        };
        let (out, ()) = tokio::join!(first, driver);
        assert_eq!(out.unwrap(), SubmitOutcome::Held);
        assert_eq!(r.state(seq), "queued");
        let out = r.svc.tick().await;
        assert_eq!(out, vec![(seq, SubmitOutcome::Delivered)]);
        assert_eq!(r.state(seq), "delivered");
        assert_eq!(
            r.rows().last().unwrap().reason.as_deref(),
            Some("unconfirmed")
        );
        assert_eq!(r.esc_sent(), 1, "one Esc, ever");
        assert_eq!(r.runner.byte_keys().len(), 1, "one pre-paste Ctrl-U, ever");
        assert_eq!(r.runner.pasted_texts(), ["stop"], "one paste, ever");
        assert_eq!(enter_count(&r), 2, "only the Enter is retried");
        // The daemon's own prompt beat marks it seen.
        assert_eq!(r.svc.on_beat("sess-1").await, 1);
        // Two more passes after delivery append nothing.
        assert!(r.svc.tick().await.is_empty());
        assert!(r.svc.on_turn_end("sess-1").await.is_empty());
        let delivered = r
            .rows()
            .iter()
            .filter(|x| x.state == Some(OutcomeState::Delivered))
            .count();
        assert_eq!(delivered, 1);
    }

    /// A `prompt` beat after the paste means the harness took the text:
    /// delivered without another Enter.
    #[tokio::test]
    async fn a_beat_after_the_paste_finishes_a_held_interrupt_without_another_enter() {
        let r = rig();
        r.set_state(Some(LiveState::Working), false);
        r.runner.set(enter_busy_times(100));
        let seq = r.interrupt("claude", "stop");
        assert_eq!(
            r.svc.submit(seq, interrupt_op("stop")).await.unwrap(),
            SubmitOutcome::Held
        );
        let enters = enter_count(&r);
        r.svc.on_beat("sess-1").await;
        r.clock.0.store(1_001, Ordering::SeqCst);
        let out = r.svc.tick().await;
        assert_eq!(out, vec![(seq, SubmitOutcome::Delivered)]);
        assert_eq!(enter_count(&r), enters, "no extra Enter");
        assert_eq!(r.esc_sent(), 1);
        assert_eq!(r.runner.byte_keys().len(), 1);
        assert_eq!(r.runner.pasted_texts(), ["stop"]);
        assert_eq!(
            r.rows().last().unwrap().reason.as_deref(),
            Some("unconfirmed")
        );
    }

    /// A beat that predates the paste never counts: a turn_end that is
    /// handled (on_beat then on_turn_end) retries the Enter instead.
    #[tokio::test]
    async fn a_turn_end_beat_retries_the_enter_rather_than_confirming() {
        let r = rig();
        r.set_state(Some(LiveState::Working), false);
        r.runner.set(enter_busy_times(1));
        let seq = r.interrupt("claude", "stop");
        assert_eq!(
            r.svc.submit(seq, interrupt_op("stop")).await.unwrap(),
            SubmitOutcome::Held
        );
        r.svc.on_beat("sess-1").await;
        let out = r.svc.on_turn_end("sess-1").await;
        assert_eq!(out, vec![(seq, SubmitOutcome::Delivered)]);
        assert_eq!(enter_count(&r), 2, "the turn_end retried the Enter");
    }

    #[tokio::test]
    async fn a_held_interrupt_gives_up_named_after_the_settle_window_with_one_cleanup() {
        let r = rig();
        r.set_state(Some(LiveState::Working), false);
        r.runner.set(enter_busy_times(1000));
        let seq = r.interrupt("claude", "stop");
        assert_eq!(
            r.svc.submit(seq, interrupt_op("stop")).await.unwrap(),
            SubmitOutcome::Held
        );
        r.clock
            .0
            .store(1_000 + INTERRUPT_SETTLE_SECS - 1, Ordering::SeqCst);
        assert!(r.svc.tick().await.is_empty());
        assert_eq!(
            r.runner.byte_keys().len(),
            1,
            "only the pre-paste Ctrl-U inside the window"
        );
        r.clock
            .0
            .store(1_000 + INTERRUPT_SETTLE_SECS, Ordering::SeqCst);
        let out = r.svc.tick().await;
        assert_eq!(
            out,
            vec![(
                seq,
                SubmitOutcome::Refused("interrupt-not-confirmed".into())
            )]
        );
        assert_eq!(r.state(seq), "refused:interrupt-not-confirmed");
        assert_eq!(
            r.runner.byte_keys(),
            ["FQ==", "FQ=="],
            "pre-paste + cleanup"
        );
        assert_eq!(
            r.keys_sent(),
            3,
            "the Esc, the pre-paste Ctrl-U and the cleanup, nothing else"
        );
        assert_eq!(r.runner.pasted_texts(), ["stop"]);
    }

    #[tokio::test]
    async fn a_pasted_interrupt_past_the_ttl_expires_and_clears_the_line() {
        let r = rig();
        r.set_state(Some(LiveState::Working), false);
        r.runner.set(enter_busy_times(1000));
        let seq = r.interrupt("claude", "stop");
        assert_eq!(
            r.svc.submit(seq, interrupt_op("stop")).await.unwrap(),
            SubmitOutcome::Held
        );
        r.clock.0.store(1_000 + QUEUE_TTL_SECS, Ordering::SeqCst);
        let out = r.svc.sweep().await;
        assert_eq!(out, vec![(seq, SubmitOutcome::Refused("expired".into()))]);
        assert_eq!(r.state(seq), "expired");
        assert_eq!(r.runner.byte_keys(), ["FQ==", "FQ=="]);
    }
    #[tokio::test]
    async fn the_post_delivery_watch_rebinds_until_bound_and_stops_after_120_s() {
        let r = rig();
        let at = r.clock.0.load(Ordering::SeqCst);
        r.svc.bind_watch_book().insert(
            "t1".into(),
            BindWatch {
                harness: "claude".into(),
                pane_pid: Some(42),
                session: Some("s1".into()),
                until: at + BIND_WATCH_SECS,
            },
        );
        let binds = |r: &Rig| r.probe.3.lock().unwrap().len();
        r.svc.tick().await;
        r.clock.0.store(at + 30, Ordering::SeqCst);
        r.svc.tick().await;
        assert_eq!(binds(&r), 2, "an unbound terminal is retried every tick");
        assert_eq!(
            r.probe.3.lock().unwrap()[0],
            ("t1".to_string(), "claude".to_string(), Some(42))
        );
        // Bound: no attempt is made.
        r.probe.0.lock().unwrap().bound_session = Some("s1".into());
        r.svc.tick().await;
        assert_eq!(binds(&r), 2, "a bound terminal is left alone");
        // Unbound again (a lost binding) is retried inside the window...
        r.probe.0.lock().unwrap().bound_session = None;
        r.clock.0.store(at + BIND_WATCH_SECS - 1, Ordering::SeqCst);
        r.svc.tick().await;
        assert_eq!(binds(&r), 3);
        // ...and never once the 120 s are over; the watch is gone.
        r.clock.0.store(at + BIND_WATCH_SECS, Ordering::SeqCst);
        r.svc.tick().await;
        r.svc.tick().await;
        assert_eq!(binds(&r), 3);
        assert!(r.svc.bind_watch_book().is_empty());
    }

    #[tokio::test]
    async fn a_delivered_start_opens_the_watch_that_rebinds_then_stops() {
        let r = rig();
        unbind(&r);
        r.runner.set(Box::new(|q| match q {
            RunnerRequest::Launch { .. } => {
                Some(ok(serde_json::json!({"id": "tnew", "pane_pid": 4242})))
            }
            _ => None,
        }));
        let seq = start_act(&r);
        assert_eq!(
            r.svc.submit(seq, start_op("hello")).await.unwrap(),
            SubmitOutcome::Held
        );
        assert!(
            r.svc.bind_watch_book().is_empty(),
            "no watch before delivery"
        );
        r.set_state(Some(LiveState::Waiting), false);
        r.clock.0.store(1_050, Ordering::SeqCst);
        assert!(r.svc.tick().await.is_empty());
        r.clock.0.store(1_053, Ordering::SeqCst);
        assert_eq!(r.svc.tick().await, vec![(seq, SubmitOutcome::Delivered)]);
        {
            let b = r.svc.bind_watch_book();
            let w = b.get("tnew").expect("delivery opened the watch");
            assert_eq!(w.harness, "claude");
            assert_eq!(w.pane_pid, Some(4242));
            assert_eq!(w.session.as_deref(), Some("sess-1"));
            assert_eq!(w.until, 1_053 + BIND_WATCH_SECS);
        }
        // The binding is lost after delivery: every tick retries it.
        unbind(&r);
        let binds = |r: &Rig| {
            r.probe
                .3
                .lock()
                .unwrap()
                .iter()
                .filter(|b| **b == ("tnew".into(), "claude".into(), Some(4242)))
                .count()
        };
        let before = binds(&r);
        r.clock.0.store(1_060, Ordering::SeqCst);
        r.svc.tick().await;
        r.clock.0.store(1_090, Ordering::SeqCst);
        r.svc.tick().await;
        assert_eq!(binds(&r), before + 2, "retried while unbound");
        // Past the stated bound the watch is gone and nothing is retried.
        r.clock.0.store(1_053 + BIND_WATCH_SECS, Ordering::SeqCst);
        r.svc.tick().await;
        r.svc.tick().await;
        assert_eq!(binds(&r), before + 2, "no retry after 120 s");
        assert!(r.svc.bind_watch_book().is_empty());
    }

    #[tokio::test]
    async fn forget_session_clears_the_bind_watch() {
        let r = rig();
        let watch = |sid: &str| BindWatch {
            harness: "claude".into(),
            pane_pid: None,
            session: Some(sid.into()),
            until: i64::MAX,
        };
        r.svc.bind_watch_book().insert("t1".into(), watch("s1"));
        r.svc.bind_watch_book().insert("t2".into(), watch("s2"));
        r.svc.forget_session("s1");
        let b = r.svc.bind_watch_book();
        assert!(!b.contains_key("t1") && b.contains_key("t2"));
    }

    // -- DRAFTQ ----------------------------------------------------------------

    fn hold_rig() -> Rig {
        let r = rig();
        r.switch.1.store(true, Ordering::SeqCst);
        r
    }

    /// The operator last typed in `t1` at `at`.
    fn typed_at(r: &Rig, at: i64) {
        r.probe.0.lock().unwrap().last_operator_input_unix = Some(at);
    }

    fn held_rows(r: &Rig) -> usize {
        r.rows()
            .iter()
            .filter(|x| x.reason.as_deref() == Some(HELD_OPERATOR_TYPING))
            .count()
    }

    #[tokio::test]
    async fn hold_guard_with_recent_operator_input_sends_nothing_and_stays_queued() {
        let r = hold_rig();
        typed_at(&r, 995);
        let a = r.send("hello");
        assert_eq!(
            r.svc.submit(a, paste_op("hello")).await.unwrap(),
            SubmitOutcome::Held
        );
        assert!(r.runner.ops().is_empty(), "{:?}", r.runner.ops());
        assert_eq!(r.state(a), "queued");
        assert_eq!(
            r.tail(0),
            vec![
                (Kind::Send, None, None),
                (Kind::Outcome, Some(OutcomeState::Queued), None),
                (
                    Kind::Outcome,
                    Some(OutcomeState::Queued),
                    Some(HELD_OPERATOR_TYPING.to_string())
                ),
            ]
        );
    }

    #[tokio::test]
    async fn hold_guard_releases_after_the_quiet_window_on_tick() {
        let r = hold_rig();
        typed_at(&r, 995);
        let a = r.send("hello");
        r.svc.submit(a, paste_op("hello")).await.unwrap();
        r.clock
            .0
            .store(995 + OPERATOR_QUIET_SECS - 1, Ordering::SeqCst);
        assert!(r.svc.tick().await.is_empty());
        assert!(r.runner.ops().is_empty(), "still inside the window");
        r.clock.0.store(995 + OPERATOR_QUIET_SECS, Ordering::SeqCst);
        assert_eq!(r.svc.tick().await, vec![(a, SubmitOutcome::Delivered)]);
        assert_eq!(r.runner.ops(), ["viewer_open", "keys", "paste", "enter"]);
        assert_eq!(r.runner.byte_keys(), ["FQ=="], "exactly one Ctrl-U");
        assert_eq!(r.state(a), "delivered");
    }

    #[tokio::test]
    async fn hold_guard_releases_at_turn_end_when_input_is_quiet() {
        let r = hold_rig();
        typed_at(&r, 995);
        let a = r.send("hello");
        r.svc.submit(a, paste_op("hello")).await.unwrap();
        // Fresh input: a turn end changes nothing.
        r.clock.0.store(1_005, Ordering::SeqCst);
        assert_eq!(
            r.svc.on_turn_end("sess-1").await,
            vec![(a, SubmitOutcome::Held)]
        );
        assert!(r.runner.ops().is_empty());
        assert_eq!(r.state(a), "queued");
        // Quiet input: the turn end delivers.
        r.clock.0.store(1_020, Ordering::SeqCst);
        assert_eq!(
            r.svc.on_turn_end("sess-1").await,
            vec![(a, SubmitOutcome::Delivered)]
        );
        assert_eq!(r.runner.pasted_texts(), ["hello"]);
    }

    #[tokio::test]
    async fn hold_guard_does_not_append_a_row_per_tick() {
        let r = hold_rig();
        typed_at(&r, 995);
        let a = r.send("hello");
        r.svc.submit(a, paste_op("hello")).await.unwrap();
        for t in 1_001..1_010 {
            r.clock.0.store(t, Ordering::SeqCst);
            r.svc.tick().await;
            r.svc.on_turn_end("sess-1").await;
        }
        assert_eq!(held_rows(&r), 1, "one hold row, not one per pass");
        assert_eq!(r.state(a), "queued");
    }

    #[tokio::test]
    async fn hold_guard_expires_by_ttl_and_drops_the_text() {
        let r = hold_rig();
        typed_at(&r, 995);
        let a = r.send("hello");
        r.svc.submit(a, paste_op("hello")).await.unwrap();
        // The operator keeps typing the whole time.
        typed_at(&r, 1_000 + QUEUE_TTL_SECS);
        r.clock.0.store(1_000 + QUEUE_TTL_SECS, Ordering::SeqCst);
        assert_eq!(
            r.svc.tick().await,
            vec![(a, SubmitOutcome::Refused("expired".into()))]
        );
        assert_eq!(r.state(a), "expired");
        assert!(r.runner.ops().is_empty());
        assert!(r.svc.tick().await.is_empty(), "the held entry is gone");
    }

    #[tokio::test]
    async fn hold_guard_interrupt_sends_no_esc_while_typing() {
        let r = hold_rig();
        r.set_state(Some(LiveState::Working), false);
        typed_at(&r, 995);
        let seq = r.interrupt("claude", "stop");
        assert_eq!(
            r.svc.submit(seq, interrupt_op("stop")).await.unwrap(),
            SubmitOutcome::Held
        );
        assert!(r.runner.ops().is_empty(), "no viewer, no Esc, no Ctrl-U");
        assert_eq!(r.esc_sent(), 0);
        assert_eq!(held_rows(&r), 1);
        r.clock.0.store(995 + OPERATOR_QUIET_SECS, Ordering::SeqCst);
        assert_eq!(r.svc.tick().await, vec![(seq, SubmitOutcome::Delivered)]);
        assert_eq!(r.esc_sent(), 1, "the Esc goes once the terminal is quiet");
        assert_eq!(r.runner.pasted_texts(), ["stop"]);
    }

    #[tokio::test]
    async fn hold_guard_skips_enter_only_retries_and_answer_keys() {
        let r = hold_rig();
        r.runner.set(enter_busy_times(1));
        let a = r.send("hello");
        assert_eq!(
            r.svc.submit(a, paste_op("hello")).await.unwrap(),
            SubmitOutcome::Held,
            "no operator input yet: the paste lands and the Enter is busy"
        );
        assert_eq!(r.runner.pasted_texts(), ["hello"]);
        // The operator starts typing now: the Enter-only retry still goes.
        typed_at(&r, 1_000);
        assert_eq!(
            r.svc.on_turn_end("sess-1").await,
            vec![(a, SubmitOutcome::Delivered)]
        );
        assert_eq!(r.runner.byte_keys().len(), 1, "no second Ctrl-U");
        assert_eq!(held_rows(&r), 0);
        // An answer key is never held either.
        let key = KeyInput::Named {
            named: vec!["1".to_string()],
        };
        assert_eq!(
            r.svc.send_answer_key("t1", "s-9", 100, key, || true).await,
            KeySend::Sent
        );
    }

    #[tokio::test]
    async fn clear_guard_ignores_recent_operator_input_and_matches_today() {
        let r = rig();
        typed_at(&r, 1_000);
        let a = r.send("hello");
        assert_eq!(
            r.svc.submit(a, paste_op("hello")).await.unwrap(),
            SubmitOutcome::Delivered
        );
        assert_eq!(r.runner.ops(), ["viewer_open", "keys", "paste", "enter"]);
        assert_eq!(r.runner.byte_keys(), ["FQ=="]);
        assert_eq!(held_rows(&r), 0);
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
    async fn hold_guard_needs_no_runner_support() {
        let r = hold_rig();
        // A runner that knows only the long-standing ops: anything else is
        // `bad-request`, as an old runner answers.
        r.runner.set(Box::new(|q| match q {
            RunnerRequest::ViewerOpen { .. }
            | RunnerRequest::Keys { .. }
            | RunnerRequest::Paste { .. }
            | RunnerRequest::Enter { .. } => None,
            _ => Some(err("bad-request")),
        }));
        typed_at(&r, 995);
        let a = r.send("hello");
        assert_eq!(
            r.svc.submit(a, paste_op("hello")).await.unwrap(),
            SubmitOutcome::Held
        );
        assert!(r.runner.ops().is_empty());
        r.clock.0.store(1_020, Ordering::SeqCst);
        assert_eq!(r.svc.tick().await, vec![(a, SubmitOutcome::Delivered)]);
        assert!(!r.runner.ops().contains(&"other".to_string()));
    }

    /// "Send when done": the operator's message is between its paste and its
    /// Enter, and nothing of ours may touch the line, whatever woke the act.
    #[tokio::test]
    async fn nothing_goes_into_a_terminal_the_operators_message_is_going_into() {
        let r = rig();
        let sends = |on: bool| r.probe.0.lock().unwrap().operator_sending = on;
        r.set_state(Some(LiveState::Working), false);
        let a = r.send("hello");
        r.svc.submit(a, paste_op("hello")).await.unwrap();
        let b = r.interrupt("claude", "stop");
        sends(true);
        assert_eq!(
            r.svc.submit(b, interrupt_op("stop")).await.unwrap(),
            SubmitOutcome::Held
        );
        r.set_state(Some(LiveState::Waiting), false);
        let held = vec![(a, SubmitOutcome::Held), (b, SubmitOutcome::Held)];
        assert_eq!(r.svc.on_turn_end("sess-1").await, held);
        assert!(r.svc.tick().await.is_empty());
        assert!(r.runner.ops().is_empty(), "{:?}", r.runner.ops());

        sends(false);
        r.svc.tick().await;
        assert_eq!(r.state(a), "delivered", "it is tried again by itself");
        assert_eq!(r.state(b), "delivered");
    }

    /// What the operator's own message has to wait for.
    #[tokio::test]
    async fn a_text_that_waits_for_its_enter_is_known_until_the_line_is_empty() {
        let r = rig();
        r.runner.set(enter_busy_times(1));
        let a = r.send("hello");
        assert!(!r.svc.has_text_in("t1"));
        r.svc.submit(a, paste_op("hello")).await.unwrap();
        assert!(r.svc.has_text_in("t1") && !r.svc.has_text_in("t2"));
        assert!(r.svc.cancel(a));
        assert!(r.svc.has_text_in("t1"), "nobody cleared the line");
        r.svc.line_entered("t1");
        assert!(!r.svc.has_text_in("t1"));

        r.runner.set(enter_busy_times(1));
        let b = r.send("again");
        r.svc.submit(b, paste_op("again")).await.unwrap();
        assert!(r.svc.has_text_in("t1"));
        r.svc.on_turn_end("sess-1").await;
        assert_eq!(r.state(b), "delivered");
        assert!(!r.svc.has_text_in("t1"));

        // The request goes away while its text is being written.
        *r.runner.gate.lock().unwrap() = Some(Arc::new(tokio::sync::Notify::new()));
        let c = r.send("and again");
        tokio::select! {
            _ = r.svc.submit(c, paste_op("and again")) => panic!("the paste is parked"),
            _ = r.runner.entered.notified() => {}
        }
        assert!(r.svc.has_text_in("t1"));
        r.svc.line_entered("t1");
        assert!(
            !r.svc.has_text_in("t1"),
            "and it is not remembered for ever"
        );
    }

    #[tokio::test]
    async fn hold_guard_with_no_operator_input_delivers_as_today() {
        let r = hold_rig();
        let a = r.send("hello");
        assert_eq!(
            r.svc.submit(a, paste_op("hello")).await.unwrap(),
            SubmitOutcome::Delivered
        );
        assert_eq!(r.runner.ops(), ["viewer_open", "keys", "paste", "enter"]);
        assert_eq!(held_rows(&r), 0);
    }
}
