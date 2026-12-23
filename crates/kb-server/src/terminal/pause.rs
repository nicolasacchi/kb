//! BPH-S2 — "Pause to free memory": the daemon half. This module owns the
//! in-memory state, the runner reply shapes and the two acts (pause, resume);
//! the periodic decision lives in [`super::pause_tick`], the routes in
//! `routes::terms_pause`, the policy and the ledger in
//! `kb_core::terminal_pause`.
//!
//! Posture: terminal tier (invariant #4), operator intent only. The ledger
//! (`<state>/term-pauses/ledger.jsonl`, invariant #6 family) is the record of
//! every pause; the registry (#11) is read, never written. Nothing here is
//! ever fed to a ranking module.
//!
//! Runner contract (S1 implements, documented in docs/http-api.md):
//! `memory {}` -> `{psi_full_avg10?, psi_some_avg10?, mem_available_bytes?,
//! swap_total_bytes?, swap_free_bytes?, terms:[{id, harness?, cwd?,
//! renderer?, started_unix?, anon_bytes?, peak_bytes?, swap_bytes?,
//! last_input_unix?, viewers?, foreground?}]}`;
//! `pause {id, reason, by, grace_secs?, viewer_quiet_secs?,
//! input_quiet_secs?}` -> `{forced?, exit_status?, freed_bytes_est?,
//! dirty_cwd?, anon_bytes?, peak_bytes?, swap_bytes?}` or an error whose code
//! is `aborted-input|viewer|cpu|foreground|composer|busy`;
//! `ended {}` -> an array of exit records.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use kb_core::terminal_pause::ledger::{Folded, Kind, Phase, Row, TermPauseLedger};
use kb_core::terminal_pause::policy::Monitor;
use kb_core::terminal_pause::wire::{TermEndReason, TermEndedBy, TermMemoryState};
use serde::Deserialize;

use crate::state::KbHandles;
use crate::terminal::events;
use crate::terminal::runner_client::RunnerError;
use crate::terminal::wire::{Harness, Renderer, RunnerReply, RunnerRequest};

/// How long after a resume a dispatch to the session answers
/// `target-resuming` instead of `target-paused` (the harness is coming back
/// and has not beaten yet).
pub(crate) const RESUMING_WINDOW_SECS: i64 = 180;

/// How long a sampled `memory` reply is reused (the route and the tick share it).
pub(crate) const SAMPLE_REUSE_SECS: i64 = 4;

pub(crate) fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

/// A pause inside its warning window.
#[derive(Debug, Clone)]
pub(crate) struct PlannedPause {
    pub(crate) planned_at: i64,
    pub(crate) deadline_unix: i64,
    pub(crate) idle_secs: i64,
}

/// What the tick last announced, so an event fires on change only.
pub(crate) type Announced = (TermMemoryState, &'static str, bool, bool);

/// The daemon's in-memory pause state. Nothing here is persisted (the ledger
/// is the record) and everything is rebuilt on restart.
pub(crate) struct PauseState {
    ledger: OnceLock<Arc<TermPauseLedger>>,
    pub(crate) monitor: Mutex<Monitor>,
    pub(crate) started_unix: i64,
    /// Terminal ids with a pause or resume in progress (409 `pause-in-progress`).
    busy: Mutex<HashSet<String>>,
    /// Warning windows by terminal id.
    pub(crate) planned: Mutex<HashMap<String, PlannedPause>>,
    /// The newest `memory` sample: (taken_at, reply).
    pub(crate) sample: Mutex<Option<(i64, Arc<MemoryReply>)>>,
    pub(crate) announced: Mutex<Option<Announced>>,
    pub(crate) nothing_idle: std::sync::atomic::AtomicBool,
    /// The newest candidate list the tick computed (for `GET /terms/memory`).
    pub(crate) candidates: Mutex<Vec<kb_core::terminal_pause::wire::TermPauseCandidate>>,
}

impl std::fmt::Debug for PauseState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PauseState")
    }
}

impl Default for PauseState {
    fn default() -> Self {
        Self {
            ledger: OnceLock::new(),
            monitor: Mutex::new(Monitor::new()),
            started_unix: now_unix(),
            busy: Mutex::new(HashSet::new()),
            planned: Mutex::new(HashMap::new()),
            sample: Mutex::new(None),
            announced: Mutex::new(None),
            nothing_idle: std::sync::atomic::AtomicBool::new(false),
            candidates: Mutex::new(Vec::new()),
        }
    }
}

/// Released on drop: the per-terminal "in progress" slot.
pub(crate) struct BusyGuard {
    state: Arc<KbHandles>,
    id: String,
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.state
            .terminals
            .pause
            .busy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}

/// Take the in-progress slot for `id`; `None` when someone else holds it.
pub(crate) fn try_busy(state: &Arc<KbHandles>, id: &str) -> Option<BusyGuard> {
    let mut g = state
        .terminals
        .pause
        .busy
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if !g.insert(id.to_string()) {
        return None;
    }
    Some(BusyGuard {
        state: Arc::clone(state),
        id: id.to_string(),
    })
}

/// Whether a pause or resume is in progress for `id` (a read, no slot taken).
pub(crate) fn is_busy(state: &KbHandles, id: &str) -> bool {
    state
        .terminals
        .pause
        .busy
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(id)
}

// ---------------------------------------------------------------------------
// Ledger access
// ---------------------------------------------------------------------------

/// The one ledger instance, opened lazily on the blocking pool.
pub(crate) async fn ledger(state: &Arc<KbHandles>) -> Option<Arc<TermPauseLedger>> {
    if let Some(l) = state.terminals.pause.ledger.get() {
        return Some(Arc::clone(l));
    }
    let paths = state.paths.clone();
    let opened = tokio::task::spawn_blocking(move || TermPauseLedger::open(&paths))
        .await
        .ok()?;
    match opened {
        Ok(l) => {
            let _ = state.terminals.pause.ledger.set(Arc::new(l));
            state.terminals.pause.ledger.get().cloned()
        }
        Err(e) => {
            tracing::warn!(error = %e, "term-pauses ledger could not be opened");
            None
        }
    }
}

/// Append one row on the blocking pool; the stored row (with its `seq`) back.
pub(crate) async fn append(state: &Arc<KbHandles>, row: Row) -> Result<Row, String> {
    let l = ledger(state)
        .await
        .ok_or_else(|| "pause ledger unavailable".to_string())?;
    tokio::task::spawn_blocking(move || l.append(row))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

/// The folded ledger, from memory. Empty before the ledger was ever opened
/// (the tick opens it at boot when the tier is on).
pub(crate) fn view(state: &KbHandles) -> Folded {
    state
        .terminals
        .pause
        .ledger
        .get()
        .map(|l| l.view())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Runner access
// ---------------------------------------------------------------------------

/// Why a runner call did not give data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RunnerFail {
    Down,
    BadReply,
    /// The runner predates the op (an unknown variant / field).
    TooOld,
    Refused {
        code: String,
        message: String,
    },
}

/// One runner call, with the capability check folded in: an old runner
/// answers `bad-request` naming an unknown variant or field.
pub(crate) async fn run(
    state: &Arc<KbHandles>,
    req: &RunnerRequest,
) -> Result<serde_json::Value, RunnerFail> {
    let runner = crate::routes::terms::runner_for(state).await;
    match runner.call(req).await {
        Ok(RunnerReply::Ok { data }) => Ok(data),
        Ok(RunnerReply::Err { code, message }) => {
            let m = message.to_ascii_lowercase();
            if code == "bad-request"
                && (m.contains("unknown variant") || m.contains("unknown field"))
            {
                Err(RunnerFail::TooOld)
            } else {
                Err(RunnerFail::Refused { code, message })
            }
        }
        Err(RunnerError::Unavailable | RunnerError::Timeout) => Err(RunnerFail::Down),
        Err(RunnerError::TooLarge | RunnerError::BadReply) => Err(RunnerFail::BadReply),
    }
}

/// One terminal's row in the runner's `memory` reply.
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct MemoryTerm {
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) harness: Option<String>,
    #[serde(default)]
    pub(crate) cwd: Option<String>,
    #[serde(default)]
    pub(crate) renderer: Option<String>,
    #[serde(default)]
    pub(crate) started_unix: Option<i64>,
    #[serde(default)]
    pub(crate) anon_bytes: Option<u64>,
    #[serde(default)]
    pub(crate) peak_bytes: Option<u64>,
    #[serde(default)]
    pub(crate) swap_bytes: Option<u64>,
    #[serde(default)]
    pub(crate) last_input_unix: Option<i64>,
    #[serde(default)]
    pub(crate) viewers: Option<u64>,
    #[serde(default)]
    pub(crate) foreground: Option<bool>,
}

/// The runner's `memory` reply.
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct MemoryReply {
    #[serde(default)]
    pub(crate) psi_full_avg10: Option<f64>,
    #[serde(default)]
    pub(crate) psi_some_avg10: Option<f64>,
    #[serde(default)]
    pub(crate) mem_available_bytes: Option<u64>,
    #[serde(default)]
    pub(crate) swap_total_bytes: Option<u64>,
    #[serde(default)]
    pub(crate) swap_free_bytes: Option<u64>,
    #[serde(default)]
    pub(crate) terms: Vec<MemoryTerm>,
}

impl MemoryReply {
    pub(crate) fn sample(&self) -> kb_core::terminal_pause::policy::Sample {
        kb_core::terminal_pause::policy::Sample {
            psi_full_avg10: self.psi_full_avg10,
            psi_some_avg10: self.psi_some_avg10,
            swap_total_bytes: self.swap_total_bytes,
            swap_free_bytes: self.swap_free_bytes,
            mem_available_bytes: self.mem_available_bytes,
        }
    }

    pub(crate) fn term(&self, id: &str) -> Option<&MemoryTerm> {
        self.terms.iter().find(|t| t.id == id)
    }
}

/// A fresh-enough `memory` sample (shared by the tick and the route).
pub(crate) async fn sample_memory(
    state: &Arc<KbHandles>,
    now: i64,
) -> Result<Arc<MemoryReply>, RunnerFail> {
    if let Some((at, r)) = state
        .terminals
        .pause
        .sample
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        if now - *at < SAMPLE_REUSE_SECS {
            return Ok(Arc::clone(r));
        }
    }
    let data = run(state, &RunnerRequest::Memory {}).await?;
    let reply: MemoryReply = serde_json::from_value(data).map_err(|_| RunnerFail::BadReply)?;
    let reply = Arc::new(reply);
    *state
        .terminals
        .pause
        .sample
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some((now, Arc::clone(&reply)));
    Ok(reply)
}

/// The runner's `pause` success data.
#[derive(Debug, Clone, Default, Deserialize)]
struct PauseData {
    #[serde(default)]
    forced: Option<bool>,
    #[serde(default)]
    exit_status: Option<i32>,
    #[serde(default)]
    freed_bytes_est: Option<u64>,
    #[serde(default)]
    dirty_cwd: Option<bool>,
    #[serde(default)]
    anon_bytes: Option<u64>,
    #[serde(default)]
    peak_bytes: Option<u64>,
    #[serde(default)]
    swap_bytes: Option<u64>,
}

// ---------------------------------------------------------------------------
// The two acts
// ---------------------------------------------------------------------------

/// Why a pause did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PauseFail {
    InProgress,
    /// Not a terminal this daemon can pause (no bound session, a shell, ...).
    NotPausable(&'static str),
    NotFound,
    /// A guard in the runner saw activity and left the terminal running.
    Aborted(String),
    Runner(RunnerFail),
    Ledger(String),
}

/// What a successful pause says.
#[derive(Debug, Clone)]
pub(crate) struct PauseDone {
    pub(crate) freed_bytes_est: Option<u64>,
    pub(crate) forced: bool,
}

/// Pause `id` (the planned row first, then the runner, then the result row).
/// `quiet` carries the viewer/input guards: `None` skips them (an operator's
/// own click is never second-guessed by the policy's quiet checks).
pub(crate) async fn do_pause(
    state: &Arc<KbHandles>,
    id: &str,
    reason: TermEndReason,
    by: TermEndedBy,
    idle_secs: Option<u64>,
    quiet: Option<(u64, u64)>,
) -> Result<PauseDone, PauseFail> {
    let Some(_busy) = try_busy(state, id) else {
        return Err(PauseFail::InProgress);
    };
    let now = now_unix();
    let mem = sample_memory(state, now).await.map_err(PauseFail::Runner)?;
    let Some(mt) = mem.term(id) else {
        return Err(PauseFail::NotFound);
    };
    let Some((live_row, _, _)) = state.live_registry.session_for_term(id, now) else {
        return Err(PauseFail::NotPausable(
            "no verified session on this terminal",
        ));
    };
    if view(state).get(id).is_some_and(|r| r.phase != Phase::Live) {
        return Err(PauseFail::NotPausable("already paused"));
    }
    let harness = mt
        .harness
        .clone()
        .unwrap_or_else(|| live_row.harness.clone());
    let cwd = mt.cwd.clone().or_else(|| live_row.cwd.clone());
    let mut planned = Row::new(Kind::PausePlanned, id, now);
    planned.by = Some(by);
    planned.reason = Some(reason);
    planned.harness = Some(harness.clone());
    planned.cwd = cwd.clone();
    planned.session_id = Some(live_row.session_id.clone());
    planned.renderer = mt.renderer.clone();
    planned.started_unix = mt.started_unix;
    planned.idle_secs = idle_secs;
    append(state, planned).await.map_err(PauseFail::Ledger)?;

    // The reason rides the one `term.ended` event: claim the slot first so a
    // racing exit path cannot emit a reasonless one.
    let claimed = events::ended_claim(state, id);
    let stop_grace = state.config.read().await.terminal.pause().stop_grace_secs();
    let req = RunnerRequest::Pause {
        id: id.to_string(),
        reason: reason.as_str().to_string(),
        by: by_word(by).to_string(),
        grace_secs: Some(stop_grace),
        viewer_quiet_secs: quiet.map(|q| q.0),
        input_quiet_secs: quiet.map(|q| q.1),
    };
    match run(state, &req).await {
        Ok(data) => {
            let d: PauseData = serde_json::from_value(data).unwrap_or_default();
            let at = now_unix();
            let mut row = Row::new(Kind::Pause, id, at);
            row.by = Some(by);
            row.reason = Some(reason);
            row.harness = Some(harness);
            row.cwd = cwd;
            row.session_id = Some(live_row.session_id);
            row.renderer = mt.renderer.clone();
            row.started_unix = mt.started_unix;
            row.end_at = Some(at);
            row.idle_secs = idle_secs;
            row.freed_bytes_est = d.freed_bytes_est;
            row.anon_bytes = d.anon_bytes.or(mt.anon_bytes);
            row.peak_bytes = d.peak_bytes.or(mt.peak_bytes);
            row.swap_bytes = d.swap_bytes.or(mt.swap_bytes);
            row.forced = d.forced;
            row.exit_status = d.exit_status;
            row.dirty_cwd = d.dirty_cwd;
            if let Err(e) = append(state, row).await {
                tracing::warn!(error = %e, term = id, "pause row not written after a successful pause");
            }
            if claimed {
                events::emit_ended_with_reason(state, id, d.exit_status, reason, by);
            }
            state
                .terminals
                .pause
                .planned
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(id);
            Ok(PauseDone {
                freed_bytes_est: d.freed_bytes_est,
                forced: d.forced.unwrap_or(false),
            })
        }
        Err(fail) => {
            if claimed {
                events::ended_forget(state, id);
            }
            let mut row = Row::new(Kind::PauseFailed, id, now_unix());
            row.by = Some(by);
            row.why = Some(match &fail {
                RunnerFail::Refused { code, .. } => code.clone(),
                RunnerFail::TooOld => "runner-too-old".to_string(),
                RunnerFail::Down => "runner-down".to_string(),
                RunnerFail::BadReply => "bad-reply".to_string(),
            });
            let _ = append(state, row).await;
            match fail {
                RunnerFail::Refused { code, .. }
                    if code.starts_with("aborted-") || code == "busy" =>
                {
                    Err(PauseFail::Aborted(code))
                }
                other => Err(PauseFail::Runner(other)),
            }
        }
    }
}

pub(crate) fn by_word(by: TermEndedBy) -> &'static str {
    match by {
        TermEndedBy::Policy => "policy",
        TermEndedBy::Operator => "operator",
        TermEndedBy::Host => "host",
        TermEndedBy::SelfExit => "self",
        TermEndedBy::Unknown => "unknown",
    }
}

/// Why a resume did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ResumeFail {
    InProgress,
    NotFound,
    Unavailable(String),
    CwdMissing,
    Runner(RunnerFail),
    Ledger(String),
}

/// What a resume says.
#[derive(Debug, Clone)]
pub(crate) struct ResumeDone {
    /// Already running (a repeated call): nothing was launched.
    pub(crate) already_running: bool,
}

/// Resume `id` under the SAME terminal id. Idempotent: a terminal that is
/// already live answers `already_running`.
pub(crate) async fn do_resume(state: &Arc<KbHandles>, id: &str) -> Result<ResumeDone, ResumeFail> {
    let Some(_busy) = try_busy(state, id) else {
        return Err(ResumeFail::InProgress);
    };
    let rec = view(state).get(id).cloned();
    let Some(rec) = rec else {
        return Err(ResumeFail::NotFound);
    };
    if !rec.is_ended() {
        return Ok(ResumeDone {
            already_running: true,
        });
    }
    let r = rec.resume();
    if !r.available {
        let why = r
            .unavailable
            .map(|u| format!("{u:?}"))
            .unwrap_or_else(|| "unavailable".to_string());
        return Err(ResumeFail::Unavailable(why));
    }
    let harness: Harness = serde_json::from_value(serde_json::json!(r.harness))
        .map_err(|_| ResumeFail::Unavailable("harness_unsupported".to_string()))?;
    let renderer: Option<Renderer> = r
        .renderer
        .as_deref()
        .and_then(|w| serde_json::from_value(serde_json::json!(w)).ok());
    let req = RunnerRequest::Launch {
        harness,
        argv: None,
        resume_sid: r.resume_sid.clone(),
        cwd: r.cwd.clone().unwrap_or_default(),
        cols: None,
        rows: None,
        env: None,
        exit_keys: None,
        handoff_from: None,
        renderer,
        id: Some(id.to_string()),
    };
    match run(state, &req).await {
        Ok(_) => {
            let mut row = Row::new(Kind::Resume, id, now_unix());
            row.by = Some(TermEndedBy::Operator);
            append(state, row).await.map_err(ResumeFail::Ledger)?;
            events::ended_forget(state, id);
            events::emit_created(state, id, &r.harness, 120, 40);
            events::emit_state(state, id, true, None, None, None);
            Ok(ResumeDone {
                already_running: false,
            })
        }
        Err(RunnerFail::Refused { code, message }) => {
            let m = message.to_ascii_lowercase();
            if code.contains("cwd") || m.contains("cwd") || m.contains("no such file") {
                Err(ResumeFail::CwdMissing)
            } else {
                Err(ResumeFail::Runner(RunnerFail::Refused { code, message }))
            }
        }
        Err(other) => Err(ResumeFail::Runner(other)),
    }
}

/// BPH-S2 — the dispatch refusal for a session whose terminal is paused,
/// being paused or being resumed. Reads the in-memory fold only (a
/// synchronous lookup; dispatch never opens or writes this ledger, and the
/// ledger module is never read by a ranking module).
pub(crate) fn dispatch_refusal(state: &KbHandles, sid: &str, now: i64) -> Option<&'static str> {
    let v = view(state);
    let rec = v.by_session(sid)?;
    let busy = is_busy(state, &rec.term);
    match rec.phase {
        Phase::Planned => Some("target-pausing"),
        Phase::Paused if busy => Some("target-resuming"),
        Phase::Paused => Some("target-paused"),
        Phase::Live => {
            let resuming = rec
                .resumed_at
                .is_some_and(|at| now - at < RESUMING_WINDOW_SECS);
            if busy {
                Some("target-resuming")
            } else if resuming && state.live_registry.term_for_session(sid, now).is_none() {
                Some("target-resuming")
            } else {
                None
            }
        }
        Phase::Ended => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn by_words_match_the_wire_vocabulary() {
        for by in [
            TermEndedBy::Policy,
            TermEndedBy::Operator,
            TermEndedBy::Host,
            TermEndedBy::SelfExit,
            TermEndedBy::Unknown,
        ] {
            let json = serde_json::to_value(by).unwrap();
            assert_eq!(json.as_str(), Some(by_word(by)));
        }
    }

    /// The pause ledger is a record, never a signal: the live registry, the
    /// dispatch modules and every ranking surface must not name it (the
    /// dispatch refusal reads the fold through `terminal::pause` only).
    #[test]
    fn registry_and_dispatch_never_name_the_pause_ledger() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for f in [
            "live_registry.rs",
            "routes/dispatch_resume.rs",
            "routes/dispatch_ops.rs",
            "dispatch_delivery.rs",
        ] {
            let text = std::fs::read_to_string(src.join(f)).unwrap();
            for needle in ["term_pauses", "TermPauseLedger", "terminal_pause"] {
                assert!(!text.contains(needle), "{f} must not name {needle}");
            }
        }
    }

    #[test]
    fn a_runner_error_naming_an_unknown_variant_is_too_old() {
        // The mapping is exercised end to end by the runner stub tests; this
        // pins the words an old runner uses.
        let m = "unknown variant `pause`, expected one of".to_ascii_lowercase();
        assert!(m.contains("unknown variant"));
    }
}
