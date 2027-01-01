//! BPH-S2 — "Pause to free memory": the daemon half. This module owns the
//! in-memory state, the runner reply shapes and the two acts (pause, resume);
//! the periodic decision lives in [`super::pause_tick`], the list merge in
//! [`super::pause_rows`], the routes in `routes::terms_pause`, the policy and
//! the ledger in `kb_core::terminal_pause`.
//!
//! Posture: terminal tier (invariant #4), operator intent only. The ledger
//! (`<state>/term-pauses/ledger.jsonl`, invariant #6 family) is the record of
//! every pause; the registry (#11) is read, never written. Nothing here is
//! ever fed to a ranking module.
//!
//! Runner contract (kb-term implements it; the shared golden is
//! `tests/fixtures/runner-pause-v1.json`, read by both crates' tests):
//! `memory {}` -> `{at_unix, host:{user_slice:{some_avg10,full_avg10,..}?,
//! mem_total_bytes?, mem_available_bytes?, swap_*?, cpu?, io?, cpu_busy?,
//! io_busy?}, terms:[{id, harness?, pause_auto, started_unix?,
//! facts:null|{memory:{current_bytes,..}}, viewers, pausing, cpu_cores?,
//! read_bps?, write_bps?, io_full_avg10?}], others?}` (live terminals only;
//! the load figures are for display, no pause is decided by them);
//! `pause {id, reason, by, grace_secs?, guards?, idle_secs?, resume_sid?}` ->
//! `{state:"done", exit_status, forced, freed_bytes_est, dirty_cwd}` or an
//! error whose code is `aborted:input|viewer|cpu|foreground|composer|busy`,
//! `not-found` (no live holder) or `bad-request`;
//! `ended {}` -> `[{id, harness?, cwd?, started_unix?, resume_sid?,
//! renderer?, ended:{state, reason, by, at_unix?, ..}}]`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use kb_core::terminal_pause::ledger::{Folded, Kind, Phase, Row, TermPauseLedger, TermRecord};
use kb_core::terminal_pause::policy::{Monitor, Sample};
use kb_core::terminal_pause::wire::{
    TermAtRisk, TermEndReason, TermEndedBy, TermHostLoad, TermLoad, TermLoadKind, TermLoadOther,
    TermMemoryFacts, TermMemoryState, TermNearLimit, TermResumeUnavailable,
};
use serde::Deserialize;

use crate::state::KbHandles;
use crate::terminal::events;
use crate::terminal::look::LaunchLook;
use crate::terminal::open_terms;
use crate::terminal::runner_client::RunnerError;
use crate::terminal::wire::{Harness, PauseGuards, Renderer, RunnerReply, RunnerRequest};

/// How long after a resume a dispatch to the session answers
/// `target-resuming` instead of `target-paused` (the harness is coming back
/// and has not beaten yet).
pub(crate) const RESUMING_WINDOW_SECS: i64 = 180;

/// How long a sampled `memory` reply is reused (the route and the tick share it).
pub(crate) const SAMPLE_REUSE_SECS: i64 = 4;

pub(crate) fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

/// What armed a policy pause, kept for the ledger row (`trigger`,
/// `psi_full_avg10`, `swap_pct`) and the `term.pause` log line.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Trigger {
    /// `psi`, `swap`, `avail` or `manual`; `None` = unknown.
    pub(crate) word: Option<&'static str>,
    pub(crate) psi_full_avg10: Option<f64>,
    pub(crate) swap_pct: Option<u64>,
}

impl Trigger {
    /// The operator's own pause.
    pub(crate) fn manual() -> Self {
        Self {
            word: Some("manual"),
            ..Self::default()
        }
    }

    pub(crate) fn stamp(&self, row: &mut Row) {
        row.trigger = self.word.map(str::to_string);
        row.psi_full_avg10 = self.psi_full_avg10;
        row.swap_pct = self.swap_pct;
    }
}

/// A pause inside its warning window.
#[derive(Debug, Clone)]
pub(crate) struct PlannedPause {
    pub(crate) planned_at: i64,
    pub(crate) deadline_unix: i64,
    pub(crate) idle_secs: i64,
    pub(crate) trigger: Trigger,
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
    /// The start of the tight spell the operator was warned of.
    pub(crate) warned: std::sync::atomic::AtomicI64,
    /// With `off`: when memory is looked at next; 0 before the first tick.
    pub(crate) watch_at: std::sync::atomic::AtomicI64,
    /// The newest candidate list the tick computed (for `GET /terms/memory`).
    pub(crate) candidates: Mutex<Vec<kb_core::terminal_pause::wire::TermPauseCandidate>>,
    /// The note of what runs, for a restart of the machine.
    pub(crate) open: crate::terminal::open_terms::OpenState,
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
            warned: std::sync::atomic::AtomicI64::new(0),
            watch_at: std::sync::atomic::AtomicI64::new(0),
            candidates: Mutex::new(Vec::new()),
            open: Default::default(),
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

/// Every terminal id with a pause or resume in progress (a read).
pub(crate) fn busy_ids(state: &KbHandles) -> HashSet<String> {
    state
        .terminals
        .pause
        .busy
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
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

/// [`view`] for a request that acts on one terminal: the ledger is opened when
/// the first tick after a start has not done it yet, or a paused terminal would
/// be answered as one nobody knows.
pub(crate) async fn opened_view(state: &Arc<KbHandles>) -> Folded {
    ledger(state).await.map(|l| l.view()).unwrap_or_default()
}

/// Whether the pause ledger holds a record of any terminal (false before it
/// was ever opened).
pub(crate) fn knows_a_terminal(state: &KbHandles) -> bool {
    state
        .terminals
        .pause
        .ledger
        .get()
        .is_some_and(|l| l.with_view(|f| f.records().next().is_some()))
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

/// The runner's own error words as a [`RunnerFail`]: an old runner answers
/// `bad-request` naming an unknown variant or field.
pub(crate) fn classify_runner_error(code: String, message: String) -> RunnerFail {
    let m = message.to_ascii_lowercase();
    if code == "bad-request" && (m.contains("unknown variant") || m.contains("unknown field")) {
        RunnerFail::TooOld
    } else {
        RunnerFail::Refused { code, message }
    }
}

/// Whether the runner's refusal of a launch is about its folder: it is gone.
pub(crate) fn is_no_folder(code: &str, message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    code.contains("cwd") || m.contains("cwd") || m.contains("no such file")
}

/// One runner call, with the capability check folded in.
pub(crate) async fn run(
    state: &Arc<KbHandles>,
    req: &RunnerRequest,
) -> Result<serde_json::Value, RunnerFail> {
    let runner = crate::routes::terms::runner_for(state).await;
    match runner.call(req).await {
        Ok(RunnerReply::Ok { data }) => Ok(data),
        Ok(RunnerReply::Err { code, message }) => Err(classify_runner_error(code, message)),
        Err(RunnerError::Unavailable | RunnerError::Timeout) => Err(RunnerFail::Down),
        Err(RunnerError::TooLarge | RunnerError::BadReply) => Err(RunnerFail::BadReply),
    }
}

/// The resident-memory figures of one cgroup, as the runner reads them. A
/// figure the host could not read is absent, never zero.
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct CgroupMemory {
    #[serde(default)]
    pub(crate) current_bytes: Option<u64>,
    #[serde(default)]
    pub(crate) anon_bytes: Option<u64>,
    #[serde(default)]
    pub(crate) shmem_bytes: Option<u64>,
    #[serde(default)]
    pub(crate) swap_bytes: Option<u64>,
    #[serde(default)]
    pub(crate) peak_bytes: Option<u64>,
    #[serde(default)]
    pub(crate) high_bytes: Option<u64>,
    #[serde(default)]
    pub(crate) max_bytes: Option<u64>,
}

impl CgroupMemory {
    /// The wire facts of a row; `None` when the current figure is unknown.
    pub(crate) fn facts(&self) -> Option<TermMemoryFacts> {
        Some(TermMemoryFacts {
            current_bytes: self.current_bytes?,
            anon_bytes: self.anon_bytes,
            swap_bytes: self.swap_bytes,
            peak_bytes: self.peak_bytes,
            shmem_bytes: self.shmem_bytes,
        })
    }
}

/// One pressure window of the runner's `memory` reply (other averages ignored).
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct Pressure {
    #[serde(default)]
    pub(crate) some_avg10: Option<f64>,
    #[serde(default)]
    pub(crate) full_avg10: Option<f64>,
}

/// The host block of the runner's `memory` reply.
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct HostMemory {
    #[serde(default)]
    pub(crate) user_slice: Option<Pressure>,
    #[serde(default)]
    pub(crate) mem_total_bytes: Option<u64>,
    #[serde(default)]
    pub(crate) mem_available_bytes: Option<u64>,
    #[serde(default)]
    pub(crate) swap_total_bytes: Option<u64>,
    #[serde(default)]
    pub(crate) swap_free_bytes: Option<u64>,
    /// How many programs wait for the processor, and for the disks. Absent
    /// from an older runner.
    #[serde(default)]
    pub(crate) cpu: Option<Pressure>,
    #[serde(default)]
    pub(crate) io: Option<Pressure>,
    #[serde(default)]
    pub(crate) cpu_busy: bool,
    #[serde(default)]
    pub(crate) io_busy: bool,
}

/// What a program that is not a terminal uses, in the `memory` reply.
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct OtherLoad {
    #[serde(default)]
    pub(crate) kind: String,
    #[serde(default)]
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) cpu_cores: Option<f64>,
    #[serde(default)]
    pub(crate) read_bps: Option<u64>,
    #[serde(default)]
    pub(crate) write_bps: Option<u64>,
}

/// The `facts` block of one terminal in the `memory` reply.
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct TermCgroupFacts {
    #[serde(default)]
    pub(crate) memory: Option<CgroupMemory>,
}

/// One live terminal's row in the runner's `memory` reply.
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct MemoryTerm {
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) harness: Option<String>,
    /// The runner's own per-harness verdict on automatic pausing; absent
    /// defers to the daemon's constant.
    #[serde(default)]
    pub(crate) pause_auto: Option<bool>,
    #[serde(default)]
    pub(crate) started_unix: Option<i64>,
    #[serde(default)]
    pub(crate) facts: Option<TermCgroupFacts>,
    /// Viewers and streams attached: the runner refuses a policy pause while
    /// there is one. Absent (an older runner) reads as none.
    #[serde(default)]
    pub(crate) viewers: Option<u32>,
    #[serde(default)]
    pub(crate) cpu_cores: Option<f64>,
    #[serde(default)]
    pub(crate) read_bps: Option<u64>,
    #[serde(default)]
    pub(crate) write_bps: Option<u64>,
    #[serde(default)]
    pub(crate) io_full_avg10: Option<f64>,
}

impl MemoryTerm {
    fn memory(&self) -> Option<&CgroupMemory> {
        self.facts.as_ref().and_then(|f| f.memory.as_ref())
    }

    pub(crate) fn anon_bytes(&self) -> Option<u64> {
        self.memory().and_then(|m| m.anon_bytes)
    }

    pub(crate) fn swap_bytes(&self) -> Option<u64> {
        self.memory().and_then(|m| m.swap_bytes)
    }

    /// What goes with it: its own memory and what of it lies in swap.
    fn held_bytes(&self) -> u64 {
        self.anon_bytes().unwrap_or(0) + self.swap_bytes().unwrap_or(0)
    }
}

/// From here on a terminal is said to be near its limit.
const NEAR_LIMIT_PCT: u64 = 80;

/// The runner's `memory` reply.
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct MemoryReply {
    #[serde(default)]
    pub(crate) host: HostMemory,
    #[serde(default)]
    pub(crate) terms: Vec<MemoryTerm>,
    #[serde(default)]
    pub(crate) others: Vec<OtherLoad>,
}

impl MemoryReply {
    pub(crate) fn sample(&self) -> Sample {
        let h = &self.host;
        Sample {
            psi_full_avg10: h.user_slice.as_ref().and_then(|p| p.full_avg10),
            psi_some_avg10: h.user_slice.as_ref().and_then(|p| p.some_avg10),
            swap_total_bytes: h.swap_total_bytes,
            swap_free_bytes: h.swap_free_bytes,
            mem_available_bytes: h.mem_available_bytes,
            mem_total_bytes: h.mem_total_bytes,
        }
    }

    /// The terminal the host's killer would stop next. systemd-oomd takes the
    /// unit with the most swap when memory and swap are nearly used up
    /// (`by_swap`), and one of the biggest when the stall is too long.
    pub(crate) fn at_risk(&self, by_swap: bool) -> Option<TermAtRisk> {
        let size = |t: &&MemoryTerm| {
            let swap = t.swap_bytes().unwrap_or(0);
            (if by_swap { swap } else { 0 }, t.held_bytes())
        };
        let t = self.terms.iter().max_by_key(size)?;
        let bytes = t.held_bytes();
        (bytes > 0).then(|| TermAtRisk {
            id: t.id.clone(),
            bytes,
        })
    }

    /// The terminals that use [`NEAR_LIMIT_PCT`] of the memory they may use, the
    /// fullest first. Their page cache does not count: the kernel takes that
    /// back without a pause.
    pub(crate) fn near_limit(&self) -> Vec<TermNearLimit> {
        let mut out: Vec<TermNearLimit> = self
            .terms
            .iter()
            .filter_map(|t| {
                let m = t.memory()?;
                let limit_bytes = m.high_bytes.or(m.max_bytes)?;
                let bytes = m.anon_bytes? + m.shmem_bytes.unwrap_or(0);
                (bytes >= limit_bytes / 100 * NEAR_LIMIT_PCT).then(|| TermNearLimit {
                    id: t.id.clone(),
                    bytes,
                    limit_bytes,
                })
            })
            .collect();
        out.sort_by_key(|t| std::cmp::Reverse(t.bytes));
        out
    }

    /// How loaded the host is and by whom, as the runner says it. `None` when
    /// it says nothing about the processor and the disks.
    pub(crate) fn load(&self) -> Option<TermHostLoad> {
        let h = &self.host;
        if h.cpu.is_none() && h.io.is_none() {
            return None;
        }
        let terms = self.terms.iter().map(|t| TermLoad {
            id: t.id.clone(),
            cpu_cores: t.cpu_cores,
            read_bps: t.read_bps,
            write_bps: t.write_bps,
            io_full_avg10: t.io_full_avg10,
        });
        let others = self.others.iter().filter_map(|o| {
            Some(TermLoadOther {
                kind: TermLoadKind::from_wire(&o.kind)?,
                name: o.name.clone(),
                cpu_cores: o.cpu_cores,
                read_bps: o.read_bps,
                write_bps: o.write_bps,
            })
        });
        Some(TermHostLoad {
            cpu_avg10: h.cpu.as_ref().and_then(|p| p.some_avg10),
            io_avg10: h.io.as_ref().and_then(|p| p.some_avg10),
            cpu_busy: h.cpu_busy,
            io_busy: h.io_busy,
            terms: terms.collect(),
            others: others.collect(),
        })
    }

    #[cfg(test)]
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
    let data = run(state, &RunnerRequest::Memory { detail_ids: None }).await?;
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

/// The memory facts at the end of a terminal, as the runner's exit record has
/// them. Each is absent when the host could not read it.
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct EndedMemory {
    #[serde(default)]
    pub(crate) peak_bytes: Option<u64>,
    #[serde(default)]
    pub(crate) anon_bytes: Option<u64>,
    #[serde(default)]
    pub(crate) swap_bytes: Option<u64>,
}

/// The runner's exit record of one terminal (`ended` block of a list row or of
/// an `ended` reply row).
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RunnerEnded {
    /// `pausing` (record written, holder not yet stopped) or `done`.
    #[serde(default)]
    pub(crate) state: Option<String>,
    #[serde(default)]
    pub(crate) reason: Option<String>,
    #[serde(default)]
    pub(crate) by: Option<String>,
    #[serde(default)]
    pub(crate) at_unix: Option<i64>,
    #[serde(default)]
    pub(crate) exit_status: Option<i32>,
    #[serde(default)]
    pub(crate) forced: Option<bool>,
    #[serde(default)]
    pub(crate) memory: Option<EndedMemory>,
    #[serde(default)]
    pub(crate) freed_bytes_est: Option<u64>,
    #[serde(default)]
    pub(crate) idle_secs: Option<u64>,
    #[serde(default)]
    pub(crate) dirty_cwd: Option<bool>,
    #[serde(default)]
    pub(crate) resume_sid: Option<String>,
}

impl RunnerEnded {
    /// The record says the stop was started and has not finished.
    pub(crate) fn is_pausing(&self) -> bool {
        self.state.as_deref() == Some("pausing")
    }
}

/// The pause facts the runner puts on one `list` row, taken OFF the row before
/// it becomes a `TermItem` (their names are the typed `TermItem` fields, in
/// the daemon's shape).
#[derive(Debug, Clone, Default)]
pub(crate) struct RunnerRowFacts {
    pub(crate) ended: Option<RunnerEnded>,
    pub(crate) memory: Option<CgroupMemory>,
    pub(crate) unresponsive: bool,
}

/// Remove `ended`, `memory` and `unresponsive` from every row of a runner
/// `list` reply `data` (a bare array or `{"terms": array}`) and return them by
/// terminal id. A row whose fact does not parse loses only that fact.
pub(crate) fn split_pause_facts(data: &mut serde_json::Value) -> HashMap<String, RunnerRowFacts> {
    let mut out = HashMap::new();
    let rows = if data.is_array() {
        data.as_array_mut()
    } else {
        data.get_mut("terms").and_then(|v| v.as_array_mut())
    };
    let Some(rows) = rows else {
        return out;
    };
    for row in rows.iter_mut() {
        let Some(obj) = row.as_object_mut() else {
            continue;
        };
        let Some(id) = obj.get("id").and_then(|v| v.as_str()).map(str::to_string) else {
            continue;
        };
        let ended = obj
            .remove("ended")
            .and_then(|v| serde_json::from_value::<RunnerEnded>(v).ok());
        let memory = obj
            .remove("memory")
            .and_then(|v| serde_json::from_value::<CgroupMemory>(v).ok());
        let unresponsive = obj.remove("unresponsive") == Some(serde_json::Value::Bool(true));
        out.insert(
            id,
            RunnerRowFacts {
                ended,
                memory,
                unresponsive,
            },
        );
    }
    out
}

/// One live runner row for `id`: the typed item and its pause facts. `None`
/// when the runner does not list it as live (gone, stale, unresponsive).
pub(crate) async fn live_runner_row(
    state: &Arc<KbHandles>,
    id: &str,
) -> Result<Option<(crate::routes::terms::TermItem, RunnerRowFacts)>, RunnerFail> {
    let mut data = run(state, &RunnerRequest::List {}).await?;
    let mut facts = split_pause_facts(&mut data);
    let items = crate::routes::terms::parse_term_items(&data).ok_or(RunnerFail::BadReply)?;
    Ok(items.into_iter().find(|i| i.id == id && !i.stale).map(|i| {
        let f = facts.remove(id).unwrap_or_default();
        (i, f)
    }))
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
}

// ---------------------------------------------------------------------------
// The two acts
// ---------------------------------------------------------------------------

/// Why a pause did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PauseFail {
    InProgress,
    /// Not a terminal this daemon can pause: a closed `reason` word
    /// (`no_resume|shell_terminal|already_ended|no_session`) and a sentence.
    NotPausable {
        reason: &'static str,
        detail: &'static str,
    },
    NotFound,
    /// A guard in the runner saw activity and left the terminal running; the
    /// word after the colon (`input|viewer|cpu|foreground|composer|busy`).
    Aborted(String),
    Runner(RunnerFail),
    Ledger(String),
}

impl PauseFail {
    /// The closed word the `pause_failed` row and the `term.pause` event carry.
    pub(crate) fn why(&self) -> String {
        match self {
            PauseFail::InProgress => "in-progress".to_string(),
            PauseFail::NotPausable { reason, .. } => (*reason).to_string(),
            PauseFail::NotFound => "not-found".to_string(),
            PauseFail::Aborted(w) => format!("aborted:{w}"),
            PauseFail::Runner(RunnerFail::Refused { code, .. }) => code.clone(),
            PauseFail::Runner(RunnerFail::TooOld) => "runner-too-old".to_string(),
            PauseFail::Runner(RunnerFail::Down) => "runner-down".to_string(),
            PauseFail::Runner(RunnerFail::BadReply) => "bad-reply".to_string(),
            PauseFail::Ledger(_) => "ledger".to_string(),
        }
    }
}

/// Map a runner `pause` refusal onto the daemon's outcome (the golden's
/// `expect.daemon_outcome`).
pub(crate) fn classify_pause_refusal(fail: RunnerFail) -> PauseFail {
    match fail {
        RunnerFail::Refused { code, .. } => {
            if let Some(word) = code.strip_prefix("aborted:") {
                PauseFail::Aborted(word.to_string())
            } else if code == "not-found" {
                PauseFail::NotPausable {
                    reason: "already_ended",
                    detail: "the terminal is no longer running",
                }
            } else if code == "pausing" {
                PauseFail::InProgress
            } else {
                PauseFail::Runner(RunnerFail::Refused {
                    code,
                    message: String::new(),
                })
            }
        }
        other => PauseFail::Runner(other),
    }
}

/// What a successful pause says.
#[derive(Debug, Clone)]
pub(crate) struct PauseDone {
    #[allow(dead_code)]
    pub(crate) freed_bytes_est: Option<u64>,
    #[allow(dead_code)]
    pub(crate) forced: bool,
}

/// A pause that passed its checks and wrote its `pause_planned` row: it holds
/// the terminal's in-progress slot until [`execute`] finishes (or the ticket is
/// dropped).
pub(crate) struct PauseTicket {
    _busy: BusyGuard,
    id: String,
    reason: TermEndReason,
    by: TermEndedBy,
    idle_secs: Option<u64>,
    trigger: Trigger,
    harness: String,
    cwd: Option<String>,
    renderer: Option<String>,
    started_unix: Option<i64>,
    session_id: String,
    memory: Option<CgroupMemory>,
    claimed: bool,
    /// When the stop is due to have finished (planned row's deadline).
    pub(crate) deadline_unix: i64,
}

/// The first half of a pause: take the in-progress slot, verify the terminal is
/// one the daemon can pause and resume, and make the plan durable BEFORE the
/// runner is touched. Synchronous to the caller so a refusal is a 409 and
/// nothing is planned.
pub(crate) async fn begin_pause(
    state: &Arc<KbHandles>,
    id: &str,
    reason: TermEndReason,
    by: TermEndedBy,
    idle_secs: Option<u64>,
    trigger: Trigger,
) -> Result<PauseTicket, PauseFail> {
    let Some(busy) = try_busy(state, id) else {
        return Err(PauseFail::InProgress);
    };
    let now = now_unix();
    let (item, facts) = match live_runner_row(state, id).await {
        Ok(Some(x)) => x,
        Ok(None) => return Err(PauseFail::NotFound),
        Err(f) => return Err(PauseFail::Runner(f)),
    };
    let harness = item.harness.clone().unwrap_or_default();
    if harness.is_empty()
        || harness == "shell"
        || !kb_core::sessions::HARNESSES.contains(&harness.as_str())
    {
        return Err(PauseFail::NotPausable {
            reason: "shell_terminal",
            detail: "a terminal without a harness session is not paused",
        });
    }
    let Some((live_row, _, _)) = state.live_registry.session_for_term(id, now) else {
        return Err(PauseFail::NotPausable {
            reason: "no_session",
            detail: "no verified session on this terminal",
        });
    };
    if !kb_core::sessions::resume::is_plain_token(&live_row.session_id)
        || (item.cwd.is_none() && live_row.cwd.is_none())
    {
        return Err(PauseFail::NotPausable {
            reason: "no_resume",
            detail: "this session could not be resumed afterwards",
        });
    }
    if opened_view(state)
        .await
        .get(id)
        .is_some_and(|r| matches!(r.phase, Phase::Paused | Phase::Ended))
    {
        return Err(PauseFail::NotPausable {
            reason: "already_ended",
            detail: "the terminal is already paused",
        });
    }
    let stop_grace = state.config.read().await.terminal.pause().stop_grace_secs();
    let deadline_unix = now + i64::try_from(stop_grace).unwrap_or(20);
    let cwd = item.cwd.clone().or_else(|| live_row.cwd.clone());
    let mut planned = Row::new(Kind::PausePlanned, id, now);
    planned.by = Some(by);
    planned.reason = Some(reason);
    planned.harness = Some(harness.clone());
    planned.cwd = cwd.clone();
    planned.session_id = Some(live_row.session_id.clone());
    planned.renderer = item.renderer.clone();
    planned.started_unix = item.started_unix;
    (planned.label, planned.pinned) = crate::terminal::open_terms::meta_of(&item);
    planned.idle_secs = idle_secs;
    planned.deadline_unix = Some(deadline_unix);
    trigger.stamp(&mut planned);
    append(state, planned).await.map_err(PauseFail::Ledger)?;
    // The reason rides the one `term.ended` event: claim the slot first so a
    // racing exit path cannot emit a reasonless one.
    let claimed = events::ended_claim(state, id);
    Ok(PauseTicket {
        _busy: busy,
        id: id.to_string(),
        reason,
        by,
        idle_secs,
        trigger,
        harness,
        cwd,
        renderer: item.renderer,
        started_unix: item.started_unix,
        session_id: live_row.session_id,
        memory: facts.memory,
        claimed,
        deadline_unix,
    })
}

/// The second half: one runner `pause` (the guards are re-verified THERE),
/// then the result row and the single `term.ended`.
pub(crate) async fn execute(
    state: &Arc<KbHandles>,
    t: PauseTicket,
) -> Result<PauseDone, PauseFail> {
    let (stop_grace, input_quiet) = {
        let cfg = state.config.read().await;
        let p = cfg.terminal.pause();
        (p.stop_grace_secs(), p.input_quiet_secs())
    };
    let guards = if t.by == TermEndedBy::Operator {
        PauseGuards::manual(input_quiet)
    } else {
        PauseGuards::all_on(input_quiet)
    };
    let req = RunnerRequest::Pause {
        id: t.id.clone(),
        reason: t.reason.as_str().to_string(),
        by: t.by.as_str().to_string(),
        grace_secs: Some(stop_grace),
        guards: Some(guards),
        idle_secs: t.idle_secs,
        resume_sid: Some(t.session_id.clone()),
    };
    let id = t.id.clone();
    match run(state, &req).await {
        Ok(data) => {
            let d: PauseData = serde_json::from_value(data).unwrap_or_default();
            let at = now_unix();
            let mut row = Row::new(Kind::Pause, &id, at);
            row.by = Some(t.by);
            row.reason = Some(t.reason);
            row.harness = Some(t.harness.clone());
            row.cwd = t.cwd.clone();
            row.session_id = Some(t.session_id.clone());
            row.renderer = t.renderer.clone();
            row.started_unix = t.started_unix;
            row.end_at = Some(at);
            row.idle_secs = t.idle_secs;
            row.freed_bytes_est = d.freed_bytes_est;
            row.anon_bytes = t.memory.as_ref().and_then(|m| m.anon_bytes);
            row.peak_bytes = t.memory.as_ref().and_then(|m| m.peak_bytes);
            row.swap_bytes = t.memory.as_ref().and_then(|m| m.swap_bytes);
            row.forced = d.forced;
            row.exit_status = d.exit_status;
            row.dirty_cwd = d.dirty_cwd;
            t.trigger.stamp(&mut row);
            if let Err(e) = append(state, row).await {
                tracing::warn!(error = %e, term = %id, "pause row not written after a successful pause");
            }
            if t.claimed {
                events::emit_ended_with_reason(state, &id, d.exit_status, t.reason, t.by);
            }
            if t.by == TermEndedBy::Policy {
                // Before the plan is dropped, so the next plan sees the count.
                state
                    .terminals
                    .pause
                    .monitor
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .note_pause(at);
            }
            state
                .terminals
                .pause
                .planned
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
            Ok(PauseDone {
                freed_bytes_est: d.freed_bytes_est,
                forced: d.forced.unwrap_or(false),
            })
        }
        Err(fail) => {
            if t.claimed {
                events::ended_forget(state, &id);
            }
            let outcome = classify_pause_refusal(fail);
            let mut row = Row::new(Kind::PauseFailed, &id, now_unix());
            row.by = Some(t.by);
            row.why = Some(outcome.why());
            let _ = append(state, row).await;
            Err(outcome)
        }
    }
}

/// Pause `id` end to end (the policy's path): [`begin_pause`] then
/// [`execute`].
pub(crate) async fn do_pause(
    state: &Arc<KbHandles>,
    id: &str,
    reason: TermEndReason,
    by: TermEndedBy,
    idle_secs: Option<u64>,
    trigger: Trigger,
) -> Result<PauseDone, PauseFail> {
    let ticket = begin_pause(state, id, reason, by, idle_secs, trigger).await?;
    execute(state, ticket).await
}

/// Announce how a pause ended, once, on `term.pause` (the `term.ended` rides
/// the act itself). Also drops the warning-window entry.
pub(crate) fn announce_pause_result(
    state: &Arc<KbHandles>,
    id: &str,
    by: TermEndedBy,
    result: &Result<PauseDone, PauseFail>,
    trigger: &Trigger,
    idle_secs: Option<u64>,
) {
    state
        .terminals
        .pause
        .planned
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(id);
    let (phase, why) = match result {
        Ok(_) => ("paused", None),
        Err(e) => ("failed", Some(e.why())),
    };
    let why_capped = why.as_deref().map(|w| &w[..w.len().min(120)]);
    // The documented log line: one structured event per outcome.
    tracing::info!(
        target: "kb_term_pause",
        term = id,
        trigger = trigger.word.unwrap_or("unknown"),
        psi_full_avg10 = trigger.psi_full_avg10,
        swap_pct = trigger.swap_pct,
        idle_s = idle_secs,
        outcome = phase,
        veto = why_capped.unwrap_or(""),
        "term.pause"
    );
    state.bus.emit(
        "term.pause",
        events::term_pause_payload(id, phase, Some(by.as_str()), None, why_capped),
    );
}

/// Why a resume did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ResumeFail {
    InProgress,
    NotFound,
    /// A closed `reason` word (`TermResumeUnavailable::as_str`).
    Unavailable(&'static str),
    /// A program holds its session already.
    Runs(super::holders::Held),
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

/// A runner `launch` refusal that means "a holder with that id still answers".
pub(crate) fn is_holder_busy(f: &RunnerFail) -> bool {
    matches!(f, RunnerFail::Refused { code, .. } if code == "busy")
}

/// Resume `id` under the SAME terminal id. Idempotent: a terminal that is
/// already live answers `already_running`. `look` is what the page asks for;
/// without one the runner takes what it wrote down for this id. `by` goes on
/// record: the operator, or his switch.
pub(crate) async fn do_resume(
    state: &Arc<KbHandles>,
    id: &str,
    look: Option<LaunchLook>,
    by: TermEndedBy,
) -> Result<ResumeDone, ResumeFail> {
    let is_ended = |fold: Folded| fold.get(id).is_some_and(TermRecord::is_ended);
    let mut ended = is_ended(opened_view(state).await);
    if !ended && open_terms::has_unsettled(state) {
        // It ended a moment ago: the tick has not read the runner's record yet.
        super::pause_tick::read_ended(state).await;
        ended = is_ended(view(state));
    }
    if !ended {
        // Or with the machine or the login, and the tick has not seen that yet.
        open_terms::catch_up(state).await;
    }
    let Some(_busy) = try_busy(state, id) else {
        return Err(ResumeFail::InProgress);
    };
    let known = opened_view(state).await.get(id).cloned();
    let rec = match known {
        Some(rec) if rec.is_ended() => rec,
        known => match without_an_end(state, id, known).await? {
            Some(rec) => rec,
            None => {
                return Ok(ResumeDone {
                    already_running: true,
                })
            }
        },
    };
    let r = rec.resume();
    if !r.available {
        return Err(ResumeFail::Unavailable(
            r.unavailable
                .map_or("unknown", TermResumeUnavailable::as_str),
        ));
    }
    // Two programs on one session would write over each other. The launch lock:
    // a start of the same session from another page waits, and then sees this one.
    let launching = state.terminals.launch_lock.lock().await;
    if let Some(sid) = r.resume_sid.as_deref() {
        let held = super::holders::second_copy(state, &r.harness, sid, Some(id)).await;
        if let Some(held) = held {
            return Err(ResumeFail::Runs(held));
        }
    }
    let harness: Harness = serde_json::from_value(serde_json::json!(r.harness))
        .map_err(|_| ResumeFail::Unavailable("harness_unsupported"))?;
    let renderer: Option<Renderer> = r
        .renderer
        .as_deref()
        .and_then(|w| serde_json::from_value(serde_json::json!(w)).ok());
    let cwd = r.cwd.clone().unwrap_or_default();
    let rules = crate::terminal::rules::for_launch(state, harness, &cwd).await;
    let req = RunnerRequest::Launch {
        harness,
        argv: None,
        resume_sid: r.resume_sid.clone(),
        cwd,
        cols: None,
        rows: None,
        env: None,
        exit_keys: None,
        handoff_from: None,
        renderer,
        id: Some(id.to_string()),
        rules,
        model: None,
        look: look.map(|l| l.look),
        own_theme: look.is_some_and(|l| l.own_theme),
    };
    let launched = run(state, &req).await;
    if let (Some(sid), Ok(_)) = (r.resume_sid.as_deref(), &launched) {
        super::holders::note_start(state, &r.harness, sid, id);
    }
    drop(launching);
    match launched {
        Ok(_) => {
            let mut row = Row::new(Kind::Resume, id, now_unix());
            row.by = Some(by);
            append(state, row).await.map_err(ResumeFail::Ledger)?;
            restore_meta(state, &rec).await;
            events::ended_forget(state, id);
            super::groups::runs_again(state, id).await;
            events::emit_created(state, id, &r.harness, 120, 40);
            events::emit_state(state, id, true, None, None, None);
            Ok(ResumeDone {
                already_running: false,
            })
        }
        Err(f) if is_holder_busy(&f) => {
            // A holder with this id answers: the terminal is running. Say so
            // (idempotent) once the runner's own list confirms it.
            match live_runner_row(state, id).await {
                Ok(Some((item, _))) if !item.pane_dead => {
                    let mut row = Row::new(Kind::Resume, id, now_unix());
                    row.by = Some(TermEndedBy::Host);
                    let _ = append(state, row).await;
                    Ok(ResumeDone {
                        already_running: true,
                    })
                }
                _ => Err(ResumeFail::Runner(f)),
            }
        }
        Err(RunnerFail::Refused { code, message }) => {
            if is_no_folder(&code, &message) {
                Err(ResumeFail::CwdMissing)
            } else {
                Err(ResumeFail::Runner(RunnerFail::Refused { code, message }))
            }
        }
        Err(other) => Err(ResumeFail::Runner(other)),
    }
}

/// What a resume of `id` has to go by when no end of it is on record. Whether it
/// runs only the runner can say, so `None`, "it runs", is its word alone; else
/// what the note and the ledger know of it is taken as that of an ended one.
async fn without_an_end(
    state: &Arc<KbHandles>,
    id: &str,
    known: Option<TermRecord>,
) -> Result<Option<TermRecord>, ResumeFail> {
    let noted = open_terms::last_known(state, id);
    if noted.is_none() && known.is_none() {
        return Err(ResumeFail::NotFound);
    }
    let row = live_runner_row(state, id)
        .await
        .map_err(ResumeFail::Runner)?;
    if row.is_some_and(|(item, _)| !item.pane_dead) {
        return Ok(None);
    }
    let now = now_unix();
    let mut end = match noted {
        Some(term) => term.ended_row(TermEndReason::Unknown, TermEndedBy::Unknown, now, now),
        None => Row::new(Kind::EndedSeen, id, now),
    };
    // An end counts only after the last resume, which may be of this second.
    let resumed = known.and_then(|rec| rec.resumed_at);
    end.end_at = Some(resumed.map_or(now, |at| now.max(at + 1)));
    // In this copy alone: if the start fails, its end is still to be found out.
    let mut fold = opened_view(state).await;
    fold.apply(&end);
    fold.get(id).cloned().map(Some).ok_or(ResumeFail::NotFound)
}

/// Write the label and the pin back: they are options of the holder that went.
/// Best effort, the terminal runs either way.
async fn restore_meta(state: &Arc<KbHandles>, rec: &TermRecord) {
    let label = rec.label.clone().filter(|l| !l.is_empty());
    let pinned = rec.pinned.filter(|&p| p);
    if label.is_none() && pinned.is_none() {
        return;
    }
    let id = rec.term.clone();
    if let Err(e) = run(state, &RunnerRequest::SetMeta { id, label, pinned }).await {
        tracing::debug!(term = %rec.term, error = ?e, "label and pin were not written back");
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
            // Busy, or resumed a moment ago and not bound to a terminal again yet.
            if busy || (resuming && state.live_registry.term_for_session(sid, now).is_none()) {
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

    fn fixture() -> serde_json::Value {
        serde_json::from_str(include_str!(
            "../../../../tests/fixtures/runner-pause-v1.json"
        ))
        .unwrap()
    }

    fn case(name: &str) -> serde_json::Value {
        fixture()["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .unwrap_or_else(|| panic!("fixture case {name}"))
            .clone()
    }

    #[test]
    fn the_terminal_at_risk_and_the_ones_near_their_limit_are_named() {
        let term = |id: &str, anon: u64, swap: u64, high: u64| {
            serde_json::json!({"id": id, "facts": {"memory": {
                "current_bytes": anon, "anon_bytes": anon, "swap_bytes": swap, "high_bytes": high,
            }}})
        };
        let reply = |terms: serde_json::Value| -> MemoryReply {
            serde_json::from_value(serde_json::json!({ "terms": terms })).unwrap()
        };
        let mem = reply(serde_json::json!([
            term("big", 900, 10, 1_000),
            term("swapped", 100, 600, 1_000),
            {"id": "unread"},
        ]));
        let risk = |by_swap: bool| mem.at_risk(by_swap).map(|r| (r.id, r.bytes));
        assert_eq!(risk(true), Some(("swapped".to_string(), 700)));
        assert_eq!(risk(false), Some(("big".to_string(), 910)));
        let near = mem.near_limit();
        assert_eq!(near.len(), 1);
        assert_eq!(
            (near[0].id.as_str(), near[0].bytes, near[0].limit_bytes),
            ("big", 900, 1_000)
        );
        assert_eq!(
            reply(serde_json::json!([{"id": "unread"}])).at_risk(true),
            None
        );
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
    fn memory_reply_reads_the_runner_dialect() {
        let c = case("memory_reply");
        let r: MemoryReply = serde_json::from_value(c["json"]["data"].clone()).unwrap();
        let want = &c["expect"];
        let s = r.sample();
        assert_eq!(s.psi_full_avg10, want["psi_full_avg10"].as_f64());
        assert_eq!(s.psi_some_avg10, want["psi_some_avg10"].as_f64());
        assert_eq!(s.mem_available_bytes, want["mem_available_bytes"].as_u64());
        assert_eq!(r.host.mem_total_bytes, want["mem_total_bytes"].as_u64());
        assert_eq!(
            s.swap_pct().map(|p| p.round() as u64),
            want["swap_pct"].as_u64()
        );
        assert_eq!(
            r.term("abcd1234").unwrap().anon_bytes(),
            want["term_abcd1234_anon_bytes"].as_u64()
        );
        assert_eq!(r.term("feed0002").unwrap().anon_bytes(), None);
        assert_eq!(
            want["term_feed0002_anon_bytes"],
            serde_json::Value::Null,
            "an unknown figure is null, never zero"
        );
        assert_eq!(r.term("abcd1234").unwrap().pause_auto, Some(true));
        assert_eq!(
            r.term("abcd1234").unwrap().harness.as_deref(),
            Some("claude")
        );
        assert_eq!(r.term("feed0002").unwrap().harness.as_deref(), Some("omp"));
        assert_eq!(r.term("feed0002").unwrap().pause_auto, Some(true));
        assert_eq!(r.term("abcd1234").unwrap().viewers, Some(0));
        assert_eq!(r.term("feed0002").unwrap().viewers, Some(1));
    }

    #[test]
    fn a_host_without_user_slice_pressure_has_no_psi_signal() {
        let c = case("memory_reply_no_user_slice_psi");
        let r: MemoryReply = serde_json::from_value(c["json"]["data"].clone()).unwrap();
        assert_eq!(r.sample().psi_full_avg10, None);
        assert_eq!(c["expect"]["psi_full_avg10"], serde_json::Value::Null);
        assert_eq!(r.sample().mem_available_bytes, Some(6_442_450_944));
    }

    #[test]
    fn the_load_of_the_host_goes_through_and_is_absent_from_an_older_runner() {
        let reply = |name: &str| -> MemoryReply {
            serde_json::from_value(case(name)["json"]["data"].clone()).unwrap()
        };
        let golden: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/terms-pause-v1.json"
        ))
        .unwrap();
        let want = &golden["memory_with_load"];
        let load = reply(want["from_runner"].as_str().unwrap()).load();
        assert_eq!(serde_json::to_value(load).unwrap(), want["load"]);
        assert_eq!(reply("memory_reply").load(), None);
        // A kind only a newer runner knows is left out, not the whole answer.
        let newer: MemoryReply = serde_json::from_value(serde_json::json!({
            "host": {"io": {"some_avg10": 50.0}},
            "others": [{"kind": "vm", "name": "x"}, {"kind": "own"}],
        }))
        .unwrap();
        let others = newer.load().unwrap().others;
        assert_eq!(others.len(), 1);
        assert_eq!(others[0].kind, TermLoadKind::Own);
    }

    #[test]
    fn pause_refusals_map_to_the_golden_outcomes() {
        for name in [
            "pause_err_aborted_input",
            "pause_err_aborted_viewer",
            "pause_err_aborted_busy",
            "pause_err_no_live_holder",
            "pause_err_old_runner",
        ] {
            let c = case(name);
            let fail = classify_runner_error(
                c["json"]["code"].as_str().unwrap().to_string(),
                c["json"]["message"].as_str().unwrap().to_string(),
            );
            let want = &c["expect"];
            match want["daemon_outcome"].as_str().unwrap() {
                "aborted" => match classify_pause_refusal(fail) {
                    PauseFail::Aborted(w) => {
                        assert_eq!(Some(w.as_str()), want["reason"].as_str(), "{name}")
                    }
                    other => panic!("{name}: {other:?}"),
                },
                "not_pausable" => match classify_pause_refusal(fail) {
                    PauseFail::NotPausable { reason, .. } => {
                        assert_eq!(Some(reason), want["reason"].as_str(), "{name}")
                    }
                    other => panic!("{name}: {other:?}"),
                },
                "runner_too_old" => assert_eq!(fail, RunnerFail::TooOld, "{name}"),
                other => panic!("{name}: unhandled outcome {other}"),
            }
        }
    }

    #[test]
    fn a_launch_refused_because_a_holder_answers_is_already_running() {
        let c = case("launch_err_holder_answers");
        assert_eq!(c["expect"]["daemon_outcome"], "already_running");
        let fail = classify_runner_error(
            c["json"]["code"].as_str().unwrap().to_string(),
            c["json"]["message"].as_str().unwrap().to_string(),
        );
        assert!(is_holder_busy(&fail));
        assert!(!is_holder_busy(&RunnerFail::Down));
    }

    #[test]
    fn pause_success_data_reads_with_unknowns() {
        let ok: PauseData =
            serde_json::from_value(case("pause_reply_ok")["json"]["data"].clone()).unwrap();
        assert_eq!(ok.forced, Some(false));
        assert_eq!(ok.freed_bytes_est, Some(1_932_735_283));
        let forced: PauseData =
            serde_json::from_value(case("pause_reply_forced_unknowns")["json"]["data"].clone())
                .unwrap();
        assert_eq!(forced.forced, Some(true));
        assert_eq!(forced.exit_status, None);
        assert_eq!(forced.freed_bytes_est, None);
        assert_eq!(forced.dirty_cwd, None);
    }

    #[test]
    fn every_pause_failure_has_a_closed_why_word() {
        assert_eq!(PauseFail::Aborted("input".into()).why(), "aborted:input");
        assert_eq!(
            PauseFail::Runner(RunnerFail::TooOld).why(),
            "runner-too-old"
        );
        assert_eq!(PauseFail::Runner(RunnerFail::Down).why(), "runner-down");
        assert_eq!(
            PauseFail::NotPausable {
                reason: "no_resume",
                detail: "x"
            }
            .why(),
            "no_resume"
        );
    }

    #[test]
    fn list_rows_give_up_their_pause_facts_before_they_become_items() {
        let mut data = serde_json::json!({"terms": [
            case("list_live_row_with_memory")["json"].clone(),
            case("list_gone_row_paused")["json"].clone(),
            case("list_unresponsive_row")["json"].clone(),
        ]});
        let facts = split_pause_facts(&mut data);
        let live = &facts["abcd1234"];
        assert_eq!(
            live.memory.as_ref().unwrap().facts().unwrap().current_bytes,
            2_147_483_648
        );
        assert!(live.ended.is_none() && !live.unresponsive);
        let gone = &facts["c0ffee01"];
        assert_eq!(
            gone.ended.as_ref().unwrap().reason.as_deref(),
            Some("paused_memory")
        );
        assert!(facts["feed0003"].unresponsive);
        // The keys are gone, so the typed item never sees a runner shape.
        for row in data["terms"].as_array().unwrap() {
            for k in ["ended", "memory", "unresponsive"] {
                assert!(row.get(k).is_none(), "{k} must be taken off the row");
            }
        }
        let (items, dropped) = crate::routes::terms::parse_term_items_counted(&data).unwrap();
        assert_eq!((items.len(), dropped), (3, 0));
    }

    /// Only a pause that worked counts toward the brake; a refused one is
    /// remembered on the terminal instead.
    #[tokio::test]
    async fn only_a_successful_policy_pause_feeds_the_brake() {
        use kb_core::terminal_pause::policy::{Hold, Params};
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        let ok = r#"{"status":"ok","data":{"state":"done"}}"#;
        let refused = r#"{"status":"err","code":"aborted:composer","message":"x"}"#;
        for (reply, held) in [(ok, true), (refused, false)] {
            let tmp = tempfile::tempdir().unwrap();
            let paths = Arc::new(kb_core::paths::KbPaths::rooted_at(tmp.path(), "pause"));
            let state = Arc::new(KbHandles::new("pause".into(), paths, chrono::Utc::now()));
            let sock = tmp.path().join("runner.sock");
            state.config.write().await.terminal.runner_socket = Some(sock.clone());
            let listener = tokio::net::UnixListener::bind(&sock).unwrap();
            tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut reader = tokio::io::BufReader::new(stream);
                let _ = reader.read_line(&mut String::new()).await;
                let _ = reader
                    .into_inner()
                    .write_all(format!("{reply}\n").as_bytes())
                    .await;
            });

            let now = now_unix();
            let p = Params {
                mode: kb_core::config::PauseMode::On,
                ..Params::default()
            };
            {
                let tight = Sample {
                    psi_full_avg10: Some(90.0),
                    ..Sample::default()
                };
                let mut m = state.terminals.pause.monitor.lock().unwrap();
                m.observe(now - 60, &tight, &p);
                m.observe(now - 40, &tight, &p);
                // Two pauses already: one more is the brake's three.
                m.note_pause(now - 30);
                m.note_pause(now - 20);
            }
            let ticket = PauseTicket {
                _busy: try_busy(&state, "t1").unwrap(),
                id: "t1".into(),
                reason: TermEndReason::PausedMemory,
                by: TermEndedBy::Policy,
                idle_secs: None,
                trigger: Trigger::default(),
                harness: "claude".into(),
                cwd: Some("/work/proj".into()),
                renderer: None,
                started_unix: None,
                session_id: "s1".into(),
                memory: None,
                claimed: false,
                deadline_unix: now,
            };
            let done = execute(&state, ticket).await;
            assert_eq!(done.is_ok(), held, "{done:?}");
            let may =
                state
                    .terminals
                    .pause
                    .monitor
                    .lock()
                    .unwrap()
                    .may_act(now, now - 100_000, &p, &[]);
            assert_eq!(may, if held { Err(Hold::Settling) } else { Ok(()) });
            let rec = view(&state).get("t1").cloned().unwrap();
            assert_eq!(rec.refused_at.is_some(), !held);
        }
    }

    #[test]
    fn a_memory_figure_with_no_current_reading_has_no_facts() {
        let m = CgroupMemory {
            anon_bytes: Some(5),
            ..CgroupMemory::default()
        };
        assert!(m.facts().is_none());
    }
}
