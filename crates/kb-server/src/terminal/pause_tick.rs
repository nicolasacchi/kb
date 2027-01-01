//! BPH-S2 — the daemon tick of "Pause to free memory".
//!
//! Every [`TICK`] seconds, while the terminal tier is enabled:
//!
//! 0. [`super::open_terms::tick`] keeps the note of what runs, in every mode;
//! 1. the ended tick (every [`ENDED_EVERY`] seconds) reads the runner's exit
//!    records, writes one `ended_seen` row per new record and emits the single
//!    `term.ended` with its `reason`/`by`; it also sweeps the retention and
//!    notices a paused terminal somebody started again outside the daemon;
//! 2. the policy tick runs only when `[terminal.pause] mode` is not `off`
//!    (re-read EVERY tick, so flipping the mode is a kill switch with no
//!    restart): sample the host, feed the monitor, ask the pure policy for a
//!    plan, announce the state on change, open a warning window and, in `on`
//!    mode, pause when it elapses unless something cancelled it. `dry_run`
//!    writes a `would_pause` row and never calls the runner `pause` op.
//!
//! The decision itself is `kb_core::terminal_pause::policy`; nothing here
//! ranks anything. Events fire on change only (#24).

use std::collections::HashSet;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use kb_core::config::PauseMode;
use kb_core::sessions::live::{Confidence, Holder};
use kb_core::terminal_pause::ledger::{Kind, Phase, Row};
use kb_core::terminal_pause::policy::{self, Facts, Params, Plan, Sample};
use kb_core::terminal_pause::wire::{TermEndReason, TermEndedBy, TermPauseCandidate};
use serde::Deserialize;

use crate::state::KbHandles;
use crate::terminal::events;
use crate::terminal::pause::{
    self, knows_a_terminal, ledger, now_unix, sample_memory, view, MemoryReply, PlannedPause,
    RunnerEnded, RunnerFail, Trigger,
};
use crate::terminal::push::Kind as PushKind;
use crate::terminal::wire::RunnerRequest;

/// The tick period.
pub(crate) const TICK: Duration = Duration::from_secs(5);
/// The ended tick's period.
const ENDED_EVERY: i64 = 15;
/// After an old runner refused `ended`, do not ask again for this long.
const OLD_RUNNER_BACKOFF: i64 = 300;
/// How often memory is looked at while nothing is paused for it.
const WATCH_EVERY: i64 = 15;
/// The retention sweep's period.
const SWEEP_EVERY: i64 = 60;
/// A dispatch act older than this is never "in flight".
const DISPATCH_RECENT_SECS: i64 = 1800;

static LAST_ENDED_POLL: AtomicI64 = AtomicI64::new(0);
static LAST_SWEEP: AtomicI64 = AtomicI64::new(0);

/// Start the tick. Returns the task handles for the shutdown join (#13: an
/// in-process restart must not leave one behind).
pub(crate) fn spawn_tasks(state: Arc<KbHandles>) -> Vec<tokio::task::JoinHandle<()>> {
    let mut shutdown = state.shutdown.subscribe();
    let st = Arc::clone(&state);
    vec![tokio::spawn(async move {
        let mut ticker = tokio::time::interval(TICK);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = shutdown.wait_for(|&down| down) => break,
                _ = ticker.tick() => {}
            }
            tick(&st).await;
        }
        crate::terminal::open_terms::stop(&st, now_unix()).await;
    })]
}

/// One tick (also the tests' entry point).
pub(crate) async fn tick(state: &Arc<KbHandles>) {
    let section = {
        let cfg = state.config.read().await;
        if !cfg.terminal.enabled() {
            return;
        }
        cfg.terminal.pause()
    };
    let p = Params::from_section(&section);
    let now = now_unix();
    if ledger(state).await.is_none() {
        return;
    }
    crate::terminal::open_terms::tick(state, now).await;
    crate::terminal::unsaved::tick(state, now).await;
    if p.mode == PauseMode::Off {
        // The kill switch: nothing is decided and nothing is planned.
        let stale: Vec<String> = state
            .terminals
            .pause
            .planned
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect();
        for id in stale {
            cancel_planned(state, &id, "mode off").await;
        }
        // `off` pauses nothing. It asks the runner for its exit records to keep a
        // terminal the ledger already knows (a manual pause) in step, and when one
        // ended nobody has recorded: without its end on record it could not come
        // back.
        if knows_a_terminal(state) || crate::terminal::open_terms::has_unsettled(state) {
            ended_tick(state, now, &p).await;
        }
        let watch_at = &state.terminals.pause.watch_at;
        let due = watch_at.load(Ordering::Relaxed);
        if now >= due {
            watch_at.store(now + WATCH_EVERY, Ordering::Relaxed);
            // Without a terminal there is none to lose, and nothing to ask.
            if due > 0 && state.terminals.pause.open.any_runs() {
                memory_tick(state, now, &p).await;
            }
        }
        return;
    }
    ended_tick(state, now, &p).await;
    policy_tick(state, now, &p).await;
}

// ---------------------------------------------------------------------------
// Ended records
// ---------------------------------------------------------------------------

/// One row of the runner's `ended` reply: the launch facts the runner kept
/// plus the exit record.
#[derive(Debug, Clone, Default, Deserialize)]
struct EndedRow {
    id: String,
    #[serde(default)]
    harness: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    started_unix: Option<i64>,
    #[serde(default)]
    resume_sid: Option<String>,
    #[serde(default)]
    renderer: Option<String>,
    #[serde(default)]
    ended: Option<RunnerEnded>,
}

/// The resume identity of a terminal that ended, first source that has one:
/// the sid the pause recorded, the verified binding the live registry still
/// holds for the id, the session the note of open terminals has for it, the sid
/// a resume launch used (another one may have been opened in it since), the sid
/// the ledger already had. A death nobody witnessed bound has none (`no_sid`).
pub(crate) fn resume_sid_chain(
    ended: Option<&str>,
    live_binding: Option<&str>,
    noted: Option<&str>,
    launched_with: Option<&str>,
    prior_ledger: Option<&str>,
) -> Option<String> {
    [ended, live_binding, noted, launched_with, prior_ledger]
        .into_iter()
        .flatten()
        .find(|s| !s.is_empty())
        .map(str::to_string)
}

/// Read the runner's exit records now, for a request about a terminal whose end
/// the ledger does not have.
pub(crate) async fn read_ended(state: &Arc<KbHandles>) {
    if let Ok(data) = pause::run(state, &RunnerRequest::Ended {}).await {
        ingest_ended(state, now_unix(), data).await;
    }
}

async fn ended_tick(state: &Arc<KbHandles>, now: i64, p: &Params) {
    let last = LAST_ENDED_POLL.load(Ordering::Relaxed);
    if now - last >= ENDED_EVERY {
        LAST_ENDED_POLL.store(now, Ordering::Relaxed);
        match pause::run(state, &RunnerRequest::Ended {}).await {
            Ok(data) => ingest_ended(state, now, data).await,
            Err(RunnerFail::TooOld) => {
                // An old runner keeps no exit records: say nothing, ask later.
                LAST_ENDED_POLL.store(now + OLD_RUNNER_BACKOFF - ENDED_EVERY, Ordering::Relaxed);
            }
            Err(_) => {}
        }
    }
    if now - LAST_SWEEP.load(Ordering::Relaxed) >= SWEEP_EVERY {
        LAST_SWEEP.store(now, Ordering::Relaxed);
        sweep(state, now, p).await;
    }
}

async fn ingest_ended(state: &Arc<KbHandles>, now: i64, data: serde_json::Value) {
    let rows: Vec<EndedRow> = match serde_json::from_value(data) {
        Ok(r) => r,
        Err(_) => return,
    };
    for r in rows {
        if !kb_core::terminal_pause::ledger::is_valid_term(&r.id) {
            continue;
        }
        // A row without an exit record is a leftover with nothing to say.
        let Some(e) = r.ended.as_ref() else {
            continue;
        };
        let end_at = e.at_unix.unwrap_or(now);
        if e.is_pausing() && now - end_at < crate::terminal::pause_rows::UNFINALISED_AFTER_SECS {
            // The stop is still running (or its holder just died): in progress.
            continue;
        }
        let reason = TermEndReason::from_wire(e.reason.as_deref().unwrap_or("unknown"));
        let by = TermEndedBy::from_wire(e.by.as_deref().unwrap_or("unknown"));
        let folded = view(state);
        if folded.removed_at(&r.id).is_some_and(|at| at >= end_at) {
            // Reaped by the operator or swept: a late record never brings it back.
            continue;
        }
        let known = folded.get(&r.id).map(|rec| (rec.phase, rec.at));
        match known {
            // A pause this daemon wrote (or is writing): already recorded.
            Some((Phase::Paused, _)) => continue,
            Some((Phase::Ended, at)) if at == end_at => continue,
            // The daemon died between the stop and its row: finish the story.
            Some((Phase::Planned, _)) if !reason.is_pause() => continue,
            _ => {}
        }
        if pause::is_busy(state, &r.id) {
            continue;
        }
        let live_binding = state
            .live_registry
            .session_for_term(&r.id, now)
            .map(|(row, _, _)| row.session_id);
        // The runner's own note of a launch is only there for a terminal that
        // was started since it writes one, and never has the session.
        let noted = crate::terminal::open_terms::last_known(state, &r.id).unwrap_or_default();
        let sid = resume_sid_chain(
            e.resume_sid.as_deref(),
            live_binding.as_deref(),
            noted.session_id.as_deref(),
            r.resume_sid.as_deref(),
            folded.get(&r.id).and_then(|rec| rec.session_id.as_deref()),
        );
        let kind = if reason.is_pause() {
            Kind::Pause
        } else {
            Kind::EndedSeen
        };
        // A pause row is dated when the terminal stopped; a plain end is
        // dated when the daemon noticed (its `end_at` carries the death).
        let mut row = Row::new(kind, &r.id, if reason.is_pause() { end_at } else { now });
        row.reason = Some(reason);
        row.by = Some(by);
        row.harness = r.harness.clone().or(noted.harness);
        row.cwd = r.cwd.clone().or(noted.cwd);
        row.session_id = sid;
        row.renderer = r.renderer.clone().or(noted.renderer);
        row.started_unix = r.started_unix.or(noted.started_unix);
        if noted.id == r.id {
            row.label = Some(noted.label.unwrap_or_default());
            row.pinned = Some(noted.pinned);
        }
        row.end_at = Some(end_at);
        row.forced = e.forced;
        row.exit_status = e.exit_status;
        row.dirty_cwd = e.dirty_cwd;
        row.idle_secs = e.idle_secs;
        if let Some(m) = &e.memory {
            row.anon_bytes = m.anon_bytes;
            row.peak_bytes = m.peak_bytes;
            row.swap_bytes = m.swap_bytes;
        }
        row.freed_bytes_est = e.freed_bytes_est;
        if e.is_pausing() {
            row.why = Some("unfinalised".to_string());
        }
        if pause::append(state, row).await.is_err() {
            continue;
        }
        // One `term.ended` per id; the claim also dedupes against the relay.
        if events::ended_claim(state, &r.id) {
            events::emit_ended_with_reason(state, &r.id, e.exit_status, reason, by);
        }
    }
}

/// Retention sweep + "somebody started it again outside the daemon".
async fn sweep(state: &Arc<KbHandles>, now: i64, p: &Params) {
    let retention_days = state.config.read().await.terminal.pause().retention_days();
    let retention = i64::try_from(retention_days).unwrap_or(14) * 86_400;
    let live: HashSet<String> = match sample_memory(state, now).await {
        Ok(m) => m.terms.iter().map(|t| t.id.clone()).collect(),
        Err(_) => return,
    };
    let v = view(state);
    for rec in v.records() {
        if rec.phase == Phase::Paused
            && live.contains(&rec.term)
            && !pause::is_busy(state, &rec.term)
        {
            let mut row = Row::new(Kind::Resume, &rec.term, now);
            row.by = Some(TermEndedBy::Host);
            let _ = pause::append(state, row).await;
        }
    }
    let _ = p;
    // A plan nobody finished (the daemon died between the plan and the
    // result): a live terminal goes back to live, so it can be paused again.
    for rec in v.records() {
        if rec.phase == Phase::Planned
            && now - rec.at > crate::terminal::pause_rows::PLAN_STALE_SECS
            && live.contains(&rec.term)
            && !pause::is_busy(state, &rec.term)
        {
            let mut row = Row::new(Kind::PauseFailed, &rec.term, now);
            row.by = rec.by;
            row.why = Some("abandoned".to_string());
            let _ = pause::append(state, row).await;
        }
    }
    for id in v.expired(now, retention, &live) {
        let row = Row::new(Kind::Remove, &id, now);
        let _ = pause::append(state, row).await;
    }
}

// ---------------------------------------------------------------------------
// The policy
// ---------------------------------------------------------------------------

async fn dispatch_in_flight(state: &Arc<KbHandles>, now: i64) -> HashSet<String> {
    let mut busy = HashSet::new();
    if !state.config.read().await.dispatch.enabled() {
        return busy;
    }
    let st = Arc::clone(state);
    let rows = tokio::task::spawn_blocking(move || {
        let l = st.dispatch_ledger().ok()?;
        l.read_rows().ok()
    })
    .await
    .ok()
    .flatten()
    .unwrap_or_default();
    for r in &rows {
        if now - r.at > DISPATCH_RECENT_SECS {
            continue;
        }
        let acts = matches!(
            r.kind,
            kb_core::dispatch::Kind::Send
                | kb_core::dispatch::Kind::Answer
                | kb_core::dispatch::Kind::Reply
                | kb_core::dispatch::Kind::Start
                | kb_core::dispatch::Kind::Stop
                | kb_core::dispatch::Kind::Interrupt
                | kb_core::dispatch::Kind::Resume
        );
        if !acts {
            continue;
        }
        let live = matches!(
            kb_core::dispatch::derive_state(r.seq, &rows),
            Some(kb_core::dispatch::DerivedState::PendingOperator)
                | Some(kb_core::dispatch::DerivedState::Queued)
        );
        if !live {
            continue;
        }
        if let Some(t) = &r.to {
            if let Some(x) = &t.term_id {
                busy.insert(x.clone());
            }
            if let Some(x) = &t.session_id {
                busy.insert(x.clone());
            }
        }
        if !r.from.id.is_empty() {
            busy.insert(r.from.id.clone());
        }
    }
    busy
}

/// Something goes into terminal `id` by itself later: a message marked "send
/// when done", or the word to go on after a turn that failed.
fn goes_later(state: &KbHandles, id: &str) -> bool {
    state.terminals.when_done.waits_for(id) || state.terminals.go_on.waits_for(id)
}

/// The facts the policy reads for every live terminal the runner reported.
async fn build_facts(
    state: &Arc<KbHandles>,
    mem: &MemoryReply,
    now: i64,
    p: &Params,
) -> Vec<Facts> {
    let in_flight = dispatch_in_flight(state, now).await;
    let v = view(state);
    let planned: HashSet<String> = state
        .terminals
        .pause
        .planned
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .keys()
        .cloned()
        .collect();
    let mut out = Vec::with_capacity(mem.terms.len());
    for t in &mem.terms {
        let row = state.live_registry.session_for_term(&t.id, now);
        let harness = t
            .harness
            .clone()
            .or_else(|| row.as_ref().map(|(r, _, _)| r.harness.clone()))
            .unwrap_or_default();
        let sid = row.as_ref().map(|(r, _, _)| r.session_id.clone());
        let cwd = row.as_ref().and_then(|(r, _, _)| r.cwd.clone());
        let resume_ok = kb_core::sessions::HARNESSES.contains(&harness.as_str())
            && sid
                .as_deref()
                .is_some_and(kb_core::sessions::resume::is_plain_token)
            && cwd.is_some();
        let (bound, observed, human, state_l, silent, blocked, background) = match &row {
            Some((r, s, c)) => (
                true,
                *c == Confidence::Observed,
                r.holder == Holder::Human,
                *s,
                (now - r.last_activity_unix).max(0),
                r.blocked || r.request.is_some(),
                // The hook of a turn that failed cannot count what still runs.
                if r.background.is_none() && state.terminals.go_on.has_failed(&t.id) {
                    policy::Background::Unreported
                } else {
                    policy::background_for(
                        &harness,
                        t.pause_auto,
                        r.background_known,
                        r.background.map(|b| b.total()),
                    )
                },
            ),
            None => (
                false,
                false,
                false,
                kb_core::sessions::live::LiveState::PresumedEnded,
                0,
                false,
                policy::Background::Unreported,
            ),
        };
        let draft = state
            .terminals
            .operator_input
            .last(&t.id)
            .is_some_and(|at| now - at < p.input_quiet_secs);
        let busy_dispatch =
            in_flight.contains(&t.id) || sid.as_ref().is_some_and(|s| in_flight.contains(s));
        out.push(Facts {
            id: t.id.clone(),
            shell: harness.is_empty() || harness == "shell",
            harness,
            bound,
            observed,
            human_holder: human,
            state: state_l,
            silent_secs: silent,
            blocked,
            background,
            dispatch_in_flight: busy_dispatch,
            // What goes by itself later is a draft too, and a pause would end it
            // unsent.
            draft_queued: draft || goes_later(state, &t.id),
            viewed: t.viewers.is_some_and(|n| n > 0),
            keep_running: v.is_kept(&t.id),
            paused_or_pausing: planned.contains(&t.id)
                || pause::is_busy(state, &t.id)
                || v.get(&t.id).is_some_and(|r| r.phase != Phase::Live),
            age_secs: t.started_unix.map(|s| (now - s).max(0)).unwrap_or(0),
            since_resume_secs: v
                .get(&t.id)
                .and_then(|r| r.resumed_at)
                .map(|at| (now - at).max(0)),
            since_refusal_secs: v
                .get(&t.id)
                .and_then(|r| r.refused_at)
                .map(|at| (now - at).max(0)),
            saved: sid
                .as_deref()
                .is_some_and(|s| crate::terminal::unsaved::is_saved(state, s)),
            resume_ok,
            anon_bytes: t.anon_bytes().unwrap_or(0),
            swap_bytes: t.swap_bytes().unwrap_or(0),
        });
    }
    out
}

fn announce(
    state: &Arc<KbHandles>,
    st: kb_core::terminal_pause::wire::TermMemoryState,
    mode: &'static str,
    brake: bool,
    nothing_idle: bool,
) {
    let mut g = state
        .terminals
        .pause
        .announced
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let next = (st, mode, brake, nothing_idle);
    if g.as_ref() == Some(&next) {
        return;
    }
    *g = Some(next);
    let word = match st {
        kb_core::terminal_pause::wire::TermMemoryState::Calm => "calm",
        kb_core::terminal_pause::wire::TermMemoryState::Rising => "rising",
        kb_core::terminal_pause::wire::TermMemoryState::Tight => "tight",
    };
    state.bus.emit(
        "term.memory",
        events::term_memory_payload(word, mode, brake, nothing_idle),
    );
}

async fn cancel_planned(state: &Arc<KbHandles>, id: &str, why: &str) {
    let existed = state
        .terminals
        .pause
        .planned
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(id)
        .is_some();
    if !existed {
        return;
    }
    let mut row = Row::new(Kind::PauseCancelled, id, now_unix());
    row.by = Some(TermEndedBy::Policy);
    row.why = Some(why.to_string());
    let _ = pause::append(state, row).await;
    state.bus.emit(
        "term.pause",
        events::term_pause_payload(id, "cancelled", Some("policy"), None, Some(why)),
    );
}

/// What armed the policy, as the closed ledger word.
fn trigger_of(sample: &Sample, p: &Params) -> Trigger {
    let word = if sample.psi_full_avg10.is_some_and(|f| f >= p.arm_psi) {
        "psi"
    } else if sample.swap_armed(p) {
        "swap"
    } else {
        "avail"
    };
    Trigger {
        word: Some(word),
        psi_full_avg10: sample.psi_full_avg10,
        swap_pct: sample.swap_pct().map(|x| x.round() as u64),
    }
}

fn observe(state: &KbHandles, now: i64, sample: &Sample, p: &Params) -> policy::Observation {
    let monitor = &state.terminals.pause.monitor;
    let mut m = monitor.lock().unwrap_or_else(|e| e.into_inner());
    m.observe(now, sample, p)
}

/// With `off`: whether memory runs out is still looked at and said, or the first
/// thing anybody hears of it is the terminal the host stopped.
async fn memory_tick(state: &Arc<KbHandles>, now: i64, p: &Params) {
    let Ok(mem) = sample_memory(state, now).await else {
        return;
    };
    let sample = mem.sample();
    let obs = observe(state, now, &sample, p);
    announce(state, obs.state, p.mode.as_str(), false, false);
    warn_of_kill(state, now, &mem, p).await;
}

/// Tell the operator once in a tight spell which terminal the host would stop.
/// Only where kb frees no memory by itself: he has to choose one then.
async fn warn_of_kill(state: &Arc<KbHandles>, now: i64, mem: &MemoryReply, p: &Params) {
    let tight_since = {
        let monitor = &state.terminals.pause.monitor;
        let m = monitor.lock().unwrap_or_else(|e| e.into_inner());
        m.tight_since()
    };
    let Some(since) = tight_since else {
        return;
    };
    if state.terminals.pause.warned.swap(since, Ordering::Relaxed) == since {
        return;
    }
    let notify = state.config.read().await.terminal.pause().notify();
    let Some(risk) = mem.at_risk(mem.sample().swap_armed(p)).filter(|_| notify) else {
        return;
    };
    crate::terminal::push::say_of_terminal(state, PushKind::Memory, &risk.id, now).await;
}

async fn policy_tick(state: &Arc<KbHandles>, now: i64, p: &Params) {
    let mem = match sample_memory(state, now).await {
        Ok(m) => m,
        Err(_) => return,
    };
    let sample = mem.sample();
    let mode: &'static str = p.mode.as_str();
    let obs = observe(state, now, &sample, p);
    let facts = build_facts(state, &mem, now, p).await;

    // Warning windows: cancel on calm, Keep, input, a beat or a vanished
    // terminal; execute what elapsed.
    let planned: Vec<(String, PlannedPause)> = state
        .terminals
        .pause
        .planned
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for (id, pl) in planned {
        if pause::is_busy(state, &id) {
            // The runner call for this plan is running; its result removes it.
            continue;
        }
        let f = facts.iter().find(|f| f.id == id);
        let cancel = if obs.state == kb_core::terminal_pause::wire::TermMemoryState::Calm {
            Some("pressure eased")
        } else if f.is_none() {
            Some("terminal gone")
        } else if f.is_some_and(|f| f.keep_running) {
            Some("kept running")
        } else if state
            .terminals
            .operator_input
            .last(&id)
            .is_some_and(|at| at > pl.planned_at)
        {
            Some("input")
        } else if state
            .live_registry
            .session_for_term(&id, now)
            .is_some_and(|(r, _, _)| r.last_activity_unix > pl.planned_at)
        {
            Some("activity")
        } else if goes_later(state, &id) {
            Some("a message waits")
        } else {
            None
        };
        if let Some(why) = cancel {
            cancel_planned(state, &id, why).await;
            continue;
        }
        if now >= pl.deadline_unix && p.mode == PauseMode::On {
            let st = Arc::clone(state);
            let idle = u64::try_from(pl.idle_secs).ok();
            let trigger = pl.trigger;
            tokio::spawn(async move {
                let r = pause::do_pause(
                    &st,
                    &id,
                    TermEndReason::PausedMemory,
                    TermEndedBy::Policy,
                    idle,
                    trigger,
                )
                .await;
                pause::announce_pause_result(&st, &id, TermEndedBy::Policy, &r, &trigger, idle);
            });
        }
    }

    // Read before the plan: a pause that finishes in between is then already
    // counted by the monitor when its plan is gone.
    let already = state
        .terminals
        .pause
        .planned
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .len();
    let recent = view(state).recent_policy_acts(now, policy::RATE_WINDOW_SECS);
    let (plan, ranked) = {
        let m = state
            .terminals
            .pause
            .monitor
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        policy::plan(
            &m,
            now,
            state.terminals.pause.started_unix,
            p,
            &recent,
            &sample,
            &facts,
        )
    };
    let cands: Vec<TermPauseCandidate> = ranked
        .iter()
        .map(|r| TermPauseCandidate {
            id: r.id.clone(),
            harness: r.harness.clone(),
            idle_secs: r.silent_secs.max(0) as u64,
            anon_bytes: r.anon_bytes,
            eligible: r.verdict.veto().is_none(),
            veto: r.verdict.veto(),
        })
        .collect();
    let nothing_idle = matches!(plan, Plan::NothingIdle);
    *state
        .terminals
        .pause
        .candidates
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = cands;
    state
        .terminals
        .pause
        .nothing_idle
        .store(nothing_idle, Ordering::Relaxed);
    announce(state, obs.state, mode, obs.brake, nothing_idle);
    if p.mode != PauseMode::On || nothing_idle || obs.brake {
        warn_of_kill(state, now, &mem, p).await;
    }

    let Plan::Pause {
        id,
        gain_bytes,
        idle_secs,
    } = plan
    else {
        return;
    };
    if already > 0 {
        // One at a time: the settle gap is the point.
        return;
    }
    match p.mode {
        PauseMode::DryRun => {
            let mut row = Row::new(Kind::WouldPause, &id, now);
            row.by = Some(TermEndedBy::Policy);
            row.reason = Some(TermEndReason::PausedMemory);
            row.idle_secs = u64::try_from(idle_secs).ok();
            row.freed_bytes_est = Some(gain_bytes);
            trigger_of(&sample, p).stamp(&mut row);
            if pause::append(state, row).await.is_ok() {
                state
                    .terminals
                    .pause
                    .monitor
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .note_act(now);
                state.bus.emit(
                    "term.pause",
                    events::term_pause_payload(&id, "would", Some("policy"), None, None),
                );
            }
        }
        PauseMode::On => {
            let deadline = now + p.warn_secs.max(0);
            state
                .terminals
                .pause
                .planned
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(
                    id.clone(),
                    PlannedPause {
                        planned_at: now,
                        deadline_unix: deadline,
                        idle_secs,
                        trigger: trigger_of(&sample, p),
                    },
                );
            state
                .terminals
                .pause
                .monitor
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .note_act(now);
            state.bus.emit(
                "term.pause",
                events::term_pause_payload(&id, "planned", Some("policy"), Some(deadline), None),
            );
        }
        PauseMode::Off => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::prompts::{change, Op, Step, Target, WhenDoneState};
    use kb_core::slate::SlateSlug;

    /// A pause would end a message that is to go when the agent is done. One
    /// that only waits to be looked at holds no terminal awake.
    #[tokio::test]
    async fn a_terminal_a_message_waits_for_is_not_paused() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Arc::new(kb_core::paths::KbPaths::rooted_at(tmp.path(), "tveto"));
        let state = Arc::new(KbHandles::new("tveto".into(), paths, chrono::Utc::now()));
        let reply = serde_json::json!({"terms": [{"id": "abcd1234"}, {"id": "feed0002"}]});
        let mem: MemoryReply = serde_json::from_value(reply).unwrap();
        let params = Params::default();
        let slug = SlateSlug::new("proj").unwrap();
        let target = Target {
            term_id: "abcd1234".into(),
            session_id: "s1".into(),
            harness: "claude".into(),
        };
        let add = Op::Add {
            text: "go on".into(),
            arm: Some(target),
        };
        let list = change(&state, &slug, None, add).await.unwrap().list;
        let vetoes =
            |facts: Vec<Facts>| -> Vec<bool> { facts.iter().map(|f| f.draft_queued).collect() };
        let facts = build_facts(&state, &mem, now_unix(), &params).await;
        assert_eq!(vetoes(facts), [true, false]);

        let written = Op::Step {
            id: list.items[0].id.clone(),
            from: WhenDoneState::Armed,
            to: Step::Stands(WhenDoneState::Written, None),
        };
        change(&state, &slug, None, written).await.unwrap();
        let facts = build_facts(&state, &mem, now_unix(), &params).await;
        assert_eq!(vetoes(facts), [false, false]);
    }

    /// What the policy may stop is started again from its file.
    #[tokio::test]
    async fn a_session_that_is_not_saved_is_never_a_candidate() {
        use crate::terminal::unsaved::is_saved;
        use crate::terminal::when_done::tests::{beat, rig, SID};
        use kb_core::sessions::live::{LiveStatusInfo, SaveNote, SaveState};
        let rig = rig().await;
        beat(&rig.state, SID, "turn_end");
        assert!(
            is_saved(&rig.state, SID),
            "no captures here: no proof asked"
        );
        for (state, saved) in [
            (SaveState::Missing, false),
            (SaveState::Saved, true),
            (SaveState::Behind, false),
        ] {
            let save = SaveNote {
                state,
                since: None,
                copy: false,
            };
            let status = LiveStatusInfo {
                save: Some(save),
                ..LiveStatusInfo::default()
            };
            rig.state.live_registry.record_status(SID, "claude", status);
            assert_eq!(is_saved(&rig.state, SID), saved, "{state:?}");
        }
    }

    #[tokio::test]
    async fn the_facts_carry_viewers_and_the_last_refused_policy_pause() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Arc::new(kb_core::paths::KbPaths::rooted_at(tmp.path(), "pause"));
        let state = Arc::new(KbHandles::new("pause".into(), paths, chrono::Utc::now()));
        let now = now_unix();
        let mut refused = Row::new(Kind::PauseFailed, "refused1", now - 30);
        refused.by = Some(TermEndedBy::Policy);
        pause::append(&state, refused).await.unwrap();
        let mem: MemoryReply = serde_json::from_value(serde_json::json!({"terms": [
            {"id": "refused1", "viewers": 0},
            {"id": "watched1", "viewers": 2},
            {"id": "oldrun01"},
        ]}))
        .unwrap();
        let facts = build_facts(&state, &mem, now, &Params::default()).await;
        let read: Vec<_> = facts
            .iter()
            .map(|f| (f.id.as_str(), f.viewed, f.since_refusal_secs))
            .collect();
        assert_eq!(
            read,
            [
                ("refused1", false, Some(30)),
                ("watched1", true, None),
                ("oldrun01", false, None),
            ]
        );
    }
}
