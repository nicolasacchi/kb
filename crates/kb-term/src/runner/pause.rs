//! The guarded graceful pause (BPH-S1): a `kill` that first proves the
//! terminal is idle, and then keeps what it needs to be resumed.
//!
//! A pause is `kill_session` with three differences, all under the same
//! per-id lock:
//!
//! 1. **Guards.** The host-side half of "idle" is re-verified atomically,
//!    twice, [`PauseGuards::sample_gap_secs`] apart: no viewer or stream
//!    attached (the idle close, [`Runner::close_idle_viewers`], removes the
//!    viewers nobody types through, so a key sent from the web long ago does
//!    not veto), no client input inside the quiet window, the unit's CPU
//!    growth under the ceiling, the pane's foreground command is the
//!    harness (and the window has one pane), and the input box is empty as a
//!    whole ([`crate::runner::composer`]). A guard that fails, or cannot be
//!    measured, answers a typed `aborted:<guard>` error and CHANGES NOTHING.
//!    Fail closed: a field the runner cannot read is a veto.
//! 2. **A record before the stop.** `exit.json` is created exclusively with
//!    `state:"pausing"` BEFORE any key is sent. A terminal that oomd (or
//!    anything else) kills first keeps the other writer's record: the first
//!    writer wins, so a row never claims "paused" without our record, and
//!    never loses a real OOM kill to a pause that did not start. From then on
//!    late input and attaches are refused as `pausing`.
//! 3. **Nothing is removed.** The terminal's directory (launch record, exit
//!    record) stays, so the terminal stays a first-class, resumable row. The
//!    holder's socket and units go; the exit record is finalised
//!    (`state:"done"`, `forced`, `exit_status`, `freed_bytes_est`,
//!    `dirty_cwd`).
//!
//! A runner that restarts mid-pause finishes it ([`adopt_pausing`]): the
//! `pausing` record is durable, and the stop is idempotent. So does a runner
//! that got no answer to its stop, once the holder is gone ([`finish_lost`]).

use std::time::{Duration, Instant};

use crate::profiles;
use crate::runner::discovery;
use crate::runner::ids::valid_id;
use crate::runner::kill::{self, clamp_grace, now_unix};
use crate::runner::memory;
use crate::runner::records::{self, ExitRecord};
use crate::runner::supervisor::Supervisor;
use crate::runner::tmux::Tmux;
use crate::runner::{PauseAbort, Runner, RunnerError};
use crate::wire::{
    EndMemory, EndReason, EndedBy, EndedInfo, ExitState, PauseGuards, TermCgroup, TermTmuxFacts,
};

/// What a pause was asked to do.
#[derive(Debug, Clone)]
pub struct PauseArgs {
    /// `paused_memory` or `paused_manual`.
    pub reason: EndReason,
    /// `policy` or `operator`.
    pub by: EndedBy,
    /// Grace before the forced stop (clamped 0..=60; default the runner's).
    pub grace_secs: Option<u64>,
    /// The guards to verify.
    pub guards: PauseGuards,
    /// How long the session had been idle (recorded, never decided on).
    pub idle_secs: Option<u64>,
    /// The harness session id to resume with (recorded).
    pub resume_sid: Option<String>,
}

/// What a finished pause reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PauseOutcome {
    /// The pane's exit code, if it died inside the grace.
    pub exit_status: Option<i32>,
    /// Whether the graceful exit failed and the stop was forced.
    pub forced: bool,
    /// An estimate of the memory the pause freed.
    pub freed_bytes_est: Option<u64>,
    /// Whether the working directory had uncommitted changes (best effort).
    pub dirty_cwd: Option<bool>,
}

/// How long the git status of the working directory may take.
const GIT_TIMEOUT: Duration = Duration::from_secs(3);

/// Best-effort "does the working directory hold uncommitted changes".
/// `None` when it is no git work tree, git is missing, or it took too long.
/// Never blocks the pause on a slow tree, and never runs repository-chosen
/// helpers (fsmonitor and hooks are switched off on the command line).
pub async fn git_dirty(cwd: &str) -> Option<bool> {
    if !std::path::Path::new(cwd).is_absolute() {
        return None;
    }
    let mut cmd = tokio::process::Command::new("git");
    cmd.args([
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.hooksPath=/dev/null",
        "-C",
        cwd,
        "status",
        "--porcelain",
    ]);
    cmd.env_clear();
    cmd.env("LC_ALL", "C");
    cmd.env("GIT_OPTIONAL_LOCKS", "0");
    cmd.env("HOME", std::env::var("HOME").unwrap_or_default());
    if let Some(path) = std::env::var_os("PATH") {
        cmd.env("PATH", path);
    }
    cmd.stdin(std::process::Stdio::null());
    cmd.kill_on_drop(true);
    let out = tokio::time::timeout(GIT_TIMEOUT, cmd.output())
        .await
        .ok()?
        .ok()?;
    out.status.success().then_some(!out.stdout.is_empty())
}

/// One guard pass over the readings of the moment. Pure, so each veto is
/// table-tested without a host. `cpu_permille` is the unit's CPU use over
/// the sample gap in thousandths of one core, `None` on the first pass (no
/// baseline yet) and when it could not be measured.
pub fn check_guards(
    guards: &PauseGuards,
    harness: &str,
    viewers: usize,
    tmux: Option<&TermTmuxFacts>,
    now: i64,
    cpu: CpuReading,
) -> Result<(), (PauseAbort, String)> {
    if guards.check_viewers && viewers > 0 {
        return Err((
            PauseAbort::Viewer,
            format!("{viewers} viewer(s) are attached"),
        ));
    }
    let needs_tmux = guards.check_input || guards.check_foreground || guards.check_composer;
    let Some(tmux) = tmux.or(if needs_tmux { None } else { Some(&NO_FACTS) }) else {
        return Err((
            PauseAbort::Busy,
            "the terminal could not be read".to_string(),
        ));
    };
    if guards.check_input {
        match tmux.last_input_unix {
            Some(t)
                if now.saturating_sub(t)
                    >= i64::try_from(guards.input_quiet_secs).unwrap_or(i64::MAX) => {}
            Some(t) => {
                return Err((
                    PauseAbort::Input,
                    format!("a client sent input {}s ago", now.saturating_sub(t).max(0)),
                ));
            }
            None => {
                return Err((
                    PauseAbort::Input,
                    "the last input time could not be read".to_string(),
                ));
            }
        }
    }
    if guards.check_foreground {
        let ok = tmux
            .pane_command
            .as_deref()
            .is_some_and(|c| memory::foreground_ok(harness, c));
        if !ok {
            return Err((
                PauseAbort::Foreground,
                "the pane's foreground command is not the harness".to_string(),
            ));
        }
        if tmux.panes != Some(1) {
            return Err((
                PauseAbort::Foreground,
                "the window does not have exactly one pane".to_string(),
            ));
        }
    }
    if guards.check_composer && tmux.composer_empty != Some(true) {
        return Err((
            PauseAbort::Composer,
            "the input box holds text or could not be read".to_string(),
        ));
    }
    if guards.check_cpu {
        match cpu {
            CpuReading::Baseline => {}
            CpuReading::Permille(p) if p <= u64::from(guards.cpu_max_permille) => {}
            CpuReading::Permille(p) => {
                return Err((PauseAbort::Cpu, format!("the unit used {p}/1000 of a core")));
            }
            CpuReading::Unknown => {
                return Err((
                    PauseAbort::Cpu,
                    "the unit's CPU use could not be measured".to_string(),
                ));
            }
        }
    }
    Ok(())
}

static NO_FACTS: TermTmuxFacts = TermTmuxFacts {
    last_input_unix: None,
    pane_command: None,
    panes: None,
    composer_empty: None,
};

/// The CPU reading of one guard pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuReading {
    /// The first pass: a counter, no rate yet.
    Baseline,
    /// The rate over the gap, in thousandths of one core.
    Permille(u64),
    /// The cgroup could not be read.
    Unknown,
}

/// CPU use in thousandths of one core from two `usage_usec` readings.
pub fn cpu_permille(before: u64, after: u64, elapsed: Duration) -> u64 {
    let micros = u64::try_from(elapsed.as_micros())
        .unwrap_or(u64::MAX)
        .max(1);
    after.saturating_sub(before).saturating_mul(1000) / micros
}

/// The cgroup of `id`'s holder: from its pane pid when known, else beside
/// the runner's own unit.
fn read_cgroup<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    pane_pid: Option<u32>,
) -> Option<TermCgroup> {
    let roots = runner.roots();
    let dir = pane_pid
        .and_then(|p| memory::cgroup_dir_of_pid(&roots, p, id))
        .or_else(|| memory::cgroup_dir_beside_runner(&roots, id))?;
    memory::read_term_cgroup(&dir)
}

/// Pause terminal `id`. See the module doc for the sequence.
pub async fn pause_session<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    args: PauseArgs,
) -> Result<PauseOutcome, RunnerError> {
    if !valid_id(id) {
        return Err(RunnerError::InvalidId);
    }
    if !args.reason.is_pause() {
        return Err(RunnerError::BadRequest(
            "a pause needs reason paused_memory or paused_manual".to_string(),
        ));
    }
    if !matches!(args.by, EndedBy::Policy | EndedBy::Operator) {
        return Err(RunnerError::BadRequest(
            "a pause needs by policy or operator".to_string(),
        ));
    }
    let lock = runner.id_lock(id).await;
    let Some(_held) = lock.try_lock() else {
        return Err(RunnerError::PauseAborted(
            PauseAbort::Busy,
            "another operation holds this terminal".to_string(),
        ));
    };
    let sdir = runner.sessions_dir();
    let dir = records::session_dir(&sdir, id);
    // The holder must be alive and answer: a pause of a dead or silent one
    // is not a pause.
    let described = discovery::describe_session(runner, id)
        .await
        .filter(|d| !d.entry.stale)
        .ok_or_else(|| RunnerError::NotFound(format!("no live holder for {id}")))?;
    let harness = described
        .entry
        .harness
        .clone()
        .ok_or_else(|| RunnerError::NotFound(format!("{id} records no harness")))?;
    if let Some(sid) = &args.resume_sid {
        if !profiles::resume_supported(&harness, sid) {
            return Err(RunnerError::BadRequest(
                "resume_sid is not a plain token this harness can resume".to_string(),
            ));
        }
    }
    if records::read_exit(&dir).is_some() || dir.join(records::EXIT_FILE).exists() {
        return Err(RunnerError::PauseAborted(
            PauseAbort::Busy,
            "an exit record already exists".to_string(),
        ));
    }
    let pane_pid = described.entry.pane_pid;
    let cwd = described.entry.cwd.clone();

    // The guards, twice, a gap apart. Each pass reads everything afresh.
    let gap = Duration::from_secs(args.guards.sample_gap_secs.clamp(1, 30));
    let first = read_cgroup(runner, id, pane_pid);
    let t0 = Instant::now();
    guard_pass(runner, id, &harness, &args.guards, CpuReading::Baseline).await?;
    tokio::time::sleep(gap).await;
    let cpu = match (
        first.as_ref().and_then(|c| c.cpu_usage_usec),
        read_cgroup(runner, id, pane_pid).and_then(|c| c.cpu_usage_usec),
    ) {
        (Some(a), Some(b)) => CpuReading::Permille(cpu_permille(a, b, t0.elapsed())),
        _ => CpuReading::Unknown,
    };
    guard_pass(runner, id, &harness, &args.guards, cpu).await?;

    // What the pause is about to free, read just before the stop.
    let before = read_cgroup(runner, id, pane_pid);
    let memory_at_stop = before.as_ref().map(|c| EndMemory {
        peak_bytes: c.memory.peak_bytes,
        current_bytes: Some(c.memory.current_bytes),
        anon_bytes: c.memory.anon_bytes,
        swap_bytes: c.memory.swap_bytes,
    });
    let freed_est = before
        .as_ref()
        .map(|c| c.memory.anon_bytes.unwrap_or(c.memory.current_bytes));

    // The record first. The first writer wins: if anything else wrote an
    // exit record since the check above, this pause does not start.
    let mut info = EndedInfo::new(ExitState::Pausing, args.reason, args.by);
    info.at_unix = Some(i64::try_from(now_unix()).unwrap_or(0));
    info.memory = memory_at_stop.clone();
    info.freed_bytes_est = freed_est;
    info.idle_secs = args.idle_secs;
    info.resume_sid = args.resume_sid.clone();
    let created = records::create_exit_exclusive(&dir, &ExitRecord::new(info.clone()))
        .map_err(|e| RunnerError::Io(format!("cannot write the exit record: {e}")))?;
    if !created {
        return Err(RunnerError::PauseAborted(
            PauseAbort::Busy,
            "an exit record was written first".to_string(),
        ));
    }
    let Some(_mark) = runner.begin_pausing(id) else {
        records::remove_own_pausing(&dir);
        return Err(RunnerError::PauseAborted(
            PauseAbort::Busy,
            "a pause of this terminal is already running".to_string(),
        ));
    };
    // Durable marker for a runner that restarts mid-pause (best effort: the
    // exit record is the real durable fact).
    let _ = runner
        .tmux
        .run(
            &runner.holder_socket(id),
            &["set-option", "-g", "@kb_pausing", "1"],
            None,
        )
        .await;

    let grace = clamp_grace(args.grace_secs, runner.cfg.kill_grace_secs);
    let stopped = kill::stop_holder(runner, id, grace, false).await;
    let outcome = match stopped {
        Ok(o) => o,
        Err(e) => {
            // The holder did not stop. If it still answers it is a live
            // terminal again: take the record back so no row says "paused". If
            // it does not answer, the record waits for `finish_lost`.
            let alive = discovery::describe_session(runner, id)
                .await
                .is_some_and(|d| !d.entry.stale);
            if alive {
                records::remove_own_pausing(&dir);
            }
            return Err(e);
        }
    };
    runner.supervisor.forget(id).await;
    let dirty_cwd = match &cwd {
        Some(c) => git_dirty(c).await,
        None => None,
    };

    let mut done = info;
    done.state = ExitState::Done;
    done.exit_status = outcome.exit_code;
    done.forced = Some(outcome.forced);
    done.dirty_cwd = dirty_cwd;
    match records::finalise_pause(&dir, &ExitRecord::new(done)) {
        Ok(true) => {}
        Ok(false) => tracing::warn!(id, "exit record is no longer the pause's own; left as is"),
        Err(e) => tracing::warn!(id, error = %e, "could not finalise the exit record"),
    }
    Ok(PauseOutcome {
        exit_status: outcome.exit_code,
        forced: outcome.forced,
        freed_bytes_est: freed_est,
        dirty_cwd,
    })
}

/// One guard pass: gather the readings, decide.
async fn guard_pass<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    harness: &str,
    guards: &PauseGuards,
    cpu: CpuReading,
) -> Result<(), RunnerError> {
    // A pause closes the browser, and a login in it would be lost.
    if guards.check_viewers && runner.browsers.in_use(id) {
        return Err(RunnerError::PauseAborted(
            PauseAbort::Viewer,
            "its browser is in use".to_string(),
        ));
    }
    let viewers = runner.viewer_slots(id).await;
    let needs_tmux = guards.check_input || guards.check_foreground || guards.check_composer;
    let tmux = if needs_tmux {
        memory::tmux_facts(runner, id, Some(harness)).await
    } else {
        None
    };
    let now = i64::try_from(now_unix()).unwrap_or(0);
    check_guards(guards, harness, viewers, tmux.as_ref(), now, cpu)
        .map_err(|(abort, msg)| RunnerError::PauseAborted(abort, msg))
}

/// Finish what a pause left behind when the runner restarted (called for
/// every listed terminal at boot). Returns whether the terminal was
/// handled, so the caller does not adopt a terminal that is going away.
///
/// * A `pausing` pause record and a holder that still answers: the stop is
///   resumed (it is idempotent: exit keys to a dead pane are harmless).
/// * A `pausing` pause record and no holder: the pause is finalised.
/// * Anything else (no record, a final one, another writer's, a holder that
///   did not answer in time): not handled.
pub async fn adopt_pausing<S: Supervisor>(
    runner: &Runner<S>,
    entry: &discovery::SessionEntry,
) -> bool {
    let dir = records::session_dir(&runner.sessions_dir(), &entry.id);
    let Some(rec) = records::read_exit(&dir) else {
        return false;
    };
    if rec.info.state != ExitState::Pausing || !rec.info.reason.is_pause() {
        return false;
    }
    if entry.unresponsive {
        return false;
    }
    let lock = runner.id_lock(&entry.id).await;
    let _held = lock.lock().await;
    if entry.stale {
        finalise_gone(runner, &entry.id, rec.info).await;
        return true;
    }
    let Some(_mark) = runner.begin_pausing(&entry.id) else {
        return true;
    };
    let grace = clamp_grace(None, runner.cfg.kill_grace_secs);
    let stopped = match kill::stop_holder(runner, &entry.id, grace, false).await {
        Ok(o) => o,
        Err(e) => {
            tracing::warn!(id = %entry.id, error = %e, "could not resume the stop of a pausing terminal");
            return true;
        }
    };
    let mut done = rec.info;
    done.exit_status = stopped.exit_code;
    done.forced = Some(stopped.forced);
    finalise_gone(runner, &entry.id, done).await;
    true
}

/// Finalise the `pausing` record `info` of a terminal whose holder is gone. The
/// caller holds the per-id lock.
async fn finalise_gone<S: Supervisor>(runner: &Runner<S>, id: &str, mut info: EndedInfo) {
    // The socket may still be there as a leftover.
    let _ = tokio::fs::remove_file(runner.holder_socket(id)).await;
    runner.supervisor.forget(id).await;
    info.state = ExitState::Done;
    let dir = records::session_dir(&runner.sessions_dir(), id);
    if let Err(e) = records::finalise_pause(&dir, &ExitRecord::new(info)) {
        tracing::warn!(id, error = %e, "could not finalise the exit record");
    }
}

/// Finish the pauses whose stop gave no answer: the holder went away later than
/// the runner waited for it, and without this the terminal would be listed as
/// stale until the next start of the runner, neither running nor paused. One
/// whose holder answers after all is a live terminal again.
pub async fn finish_lost<S: Supervisor>(runner: &Runner<S>) {
    let sessions = runner.sessions_dir();
    for id in records::pausing_ids(&sessions) {
        // Taken: the pause is still at it.
        let lock = runner.id_lock(&id).await;
        let Some(_held) = lock.try_lock() else {
            continue;
        };
        // It may have ended, and the terminal started again, before the lock.
        let dir = records::session_dir(&sessions, &id);
        let Some(info) = records::read_pausing(&dir) else {
            continue;
        };
        match discovery::describe_session(runner, &id).await {
            Some(d) if d.entry.unresponsive => {}
            Some(d) if !d.entry.stale => {
                records::remove_own_pausing(&dir);
            }
            _ => {
                tracing::info!(%id, "a pause whose stop gave no answer is finished");
                finalise_gone(runner, &id, info).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::composer::tests as screens;
    use crate::runner::supervisor::fake::FakeSupervisor;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    fn facts(
        last_input: Option<i64>,
        cmd: Option<&str>,
        panes: Option<u32>,
        composer: Option<bool>,
    ) -> TermTmuxFacts {
        TermTmuxFacts {
            last_input_unix: last_input,
            pane_command: cmd.map(ToString::to_string),
            panes,
            composer_empty: composer,
        }
    }

    const NOW: i64 = 1_700_000_000;

    fn idle() -> TermTmuxFacts {
        facts(Some(NOW - 3600), Some("claude"), Some(1), Some(true))
    }

    fn abort_of(r: Result<(), (PauseAbort, String)>) -> Option<PauseAbort> {
        r.err().map(|(a, _)| a)
    }

    /// Each guard has its own veto, and an idle terminal passes every one.
    #[test]
    fn every_guard_vetoes_with_its_own_typed_abort() {
        let g = PauseGuards::default();
        let cpu = CpuReading::Permille(3);
        assert_eq!(
            abort_of(check_guards(&g, "claude", 0, Some(&idle()), NOW, cpu)),
            None
        );
        assert_eq!(
            abort_of(check_guards(&g, "claude", 1, Some(&idle()), NOW, cpu)),
            Some(PauseAbort::Viewer)
        );
        let typed = facts(Some(NOW - 10), Some("claude"), Some(1), Some(true));
        assert_eq!(
            abort_of(check_guards(&g, "claude", 0, Some(&typed), NOW, cpu)),
            Some(PauseAbort::Input)
        );
        let shell = facts(Some(NOW - 3600), Some("bash"), Some(1), Some(true));
        assert_eq!(
            abort_of(check_guards(&g, "claude", 0, Some(&shell), NOW, cpu)),
            Some(PauseAbort::Foreground)
        );
        let two = facts(Some(NOW - 3600), Some("claude"), Some(2), Some(true));
        assert_eq!(
            abort_of(check_guards(&g, "claude", 0, Some(&two), NOW, cpu)),
            Some(PauseAbort::Foreground)
        );
        let draft = facts(Some(NOW - 3600), Some("claude"), Some(1), Some(false));
        assert_eq!(
            abort_of(check_guards(&g, "claude", 0, Some(&draft), NOW, cpu)),
            Some(PauseAbort::Composer)
        );
        assert_eq!(
            abort_of(check_guards(
                &g,
                "claude",
                0,
                Some(&idle()),
                NOW,
                CpuReading::Permille(500)
            )),
            Some(PauseAbort::Cpu)
        );
    }

    /// Unreadable is a veto, never a pass.
    #[test]
    fn a_field_the_runner_cannot_read_is_a_veto() {
        let g = PauseGuards::default();
        let cpu = CpuReading::Permille(0);
        assert_eq!(
            abort_of(check_guards(&g, "claude", 0, None, NOW, cpu)),
            Some(PauseAbort::Busy),
            "no tmux answer at all"
        );
        let unreadable_input = facts(None, Some("claude"), Some(1), Some(true));
        assert_eq!(
            abort_of(check_guards(
                &g,
                "claude",
                0,
                Some(&unreadable_input),
                NOW,
                cpu
            )),
            Some(PauseAbort::Input)
        );
        let unreadable_composer = facts(Some(NOW - 3600), Some("claude"), Some(1), None);
        assert_eq!(
            abort_of(check_guards(
                &g,
                "claude",
                0,
                Some(&unreadable_composer),
                NOW,
                cpu
            )),
            Some(PauseAbort::Composer)
        );
        let no_cmd = facts(Some(NOW - 3600), None, Some(1), Some(true));
        assert_eq!(
            abort_of(check_guards(&g, "claude", 0, Some(&no_cmd), NOW, cpu)),
            Some(PauseAbort::Foreground)
        );
        assert_eq!(
            abort_of(check_guards(
                &g,
                "claude",
                0,
                Some(&idle()),
                NOW,
                CpuReading::Unknown
            )),
            Some(PauseAbort::Cpu)
        );
    }

    /// The first pass has no CPU baseline and does not veto on it; a guard
    /// switched off is not consulted (the manual pause skips the operator's
    /// own input and viewer).
    #[test]
    fn the_baseline_pass_and_disabled_guards_do_not_veto() {
        let g = PauseGuards::default();
        assert_eq!(
            abort_of(check_guards(
                &g,
                "claude",
                0,
                Some(&idle()),
                NOW,
                CpuReading::Baseline
            )),
            None
        );
        let manual = PauseGuards {
            check_viewers: false,
            check_input: false,
            ..PauseGuards::default()
        };
        let typed = facts(Some(NOW), Some("claude"), Some(1), Some(true));
        assert_eq!(
            abort_of(check_guards(
                &manual,
                "claude",
                3,
                Some(&typed),
                NOW,
                CpuReading::Permille(1)
            )),
            None
        );
        // Everything off: nothing is read, so nothing can veto.
        let off = PauseGuards {
            check_viewers: false,
            check_input: false,
            check_cpu: false,
            check_foreground: false,
            check_composer: false,
            ..PauseGuards::default()
        };
        assert_eq!(
            abort_of(check_guards(
                &off,
                "claude",
                9,
                None,
                NOW,
                CpuReading::Unknown
            )),
            None
        );
    }

    #[test]
    fn cpu_use_is_thousandths_of_a_core_over_the_gap() {
        // 100 ms of CPU in 5 s is 2% = 20/1000.
        assert_eq!(
            cpu_permille(1_000_000, 1_100_000, Duration::from_secs(5)),
            20
        );
        assert_eq!(cpu_permille(5, 5, Duration::from_secs(5)), 0);
        // A counter that went backwards (a unit that restarted) is 0, not a wrap.
        assert_eq!(cpu_permille(9, 3, Duration::from_secs(5)), 0);
        // A full core.
        assert_eq!(cpu_permille(0, 5_000_000, Duration::from_secs(5)), 1000);
    }

    // ---- the op over a scripted tmux --------------------------------------

    const SCRIPT: &str = r##"#!/bin/sh
printf '%s\n' "$*" >> '__DIR__/calls.log'
if [ -e '__DIR__/goes-away' ] && [ -e '__DIR__/keys-sent' ]; then
  echo 'no server running on /x' >&2; exit 1
fi
case "$*" in
  *send-keys*) : > '__DIR__/keys-sent'; exit 0 ;;
  *'#{pane_dead} #{pane_dead_status}'*)
    if [ -e '__DIR__/keys-sent' ]; then printf '1 0\n'; else printf '0 \n'; fi; exit 0 ;;
  *'#{session_activity}'*) cat '__DIR__/facts'; exit 0 ;;
  *set-option*) exit 0 ;;
esac
# A `;` chain, as tmux runs it (`-S <sock>` first, then the commands).
shift 2
cmd=
for word in "$@" ';'; do
  if [ "$word" != ';' ]; then cmd="$cmd $word"; continue; fi
  case "$cmd" in
    ' show-options -gqv @kb_harness') echo claude ;;
    ' show-options -gqv @kb_cwd') echo '__CWD__' ;;
    ' display-message -p -t kb #{pane_pid}') echo 4242 ;;
    ' display-message -p #{pid}') echo 4343 ;;
    *'#{pane_pid}'*'#{pane_dead}'*) printf '4242\t0\t\t120\t40\t1\n' ;;
    ' display-message -p '*) printf '%s\n' "${cmd# display-message -p }" ;;
  esac
  cmd=
done
exit 0
"##;

    /// A tmux stand-in. It answers the description, reports a settable
    /// idle/busy state through the `facts` file, logs every call, and
    /// "dies" once `send-keys` ran (pane_dead reads 1 from then on).
    struct Host {
        runner: Runner<FakeSupervisor>,
        dir: tempfile::TempDir,
    }

    impl Host {
        /// A host with one live holder `abcd1234`; `facts` is what tmux
        /// prints for the guard query.
        fn new(facts_line: &str) -> Host {
            let dir = tempfile::tempdir().unwrap();
            let cwd = dir.path().join("work");
            std::fs::create_dir_all(&cwd).unwrap();
            let body = SCRIPT
                .replace("__DIR__", &dir.path().display().to_string())
                .replace("__CWD__", &cwd.display().to_string());
            let script = dir.path().join("tmux.sh");
            std::fs::write(&script, body).unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::write(dir.path().join("facts"), facts_line).unwrap();
            let cfg = crate::runner::config::RunnerConfig::test_config(
                dir.path().join("run"),
                script.to_string_lossy().into_owned(),
                PathBuf::from("/dev/null"),
            );
            let runner = Runner::with_supervisor(cfg, FakeSupervisor::new());
            let sdir = runner.sessions_dir();
            std::fs::create_dir_all(sdir.join("abcd1234")).unwrap();
            std::fs::write(sdir.join("abcd1234.sock"), b"").unwrap();
            Host { runner, dir }
        }

        fn id_dir(&self) -> PathBuf {
            self.runner.sessions_dir().join("abcd1234")
        }

        fn calls(&self) -> String {
            std::fs::read_to_string(self.dir.path().join("calls.log")).unwrap_or_default()
        }

        fn keys_were_sent(&self) -> bool {
            self.dir.path().join("keys-sent").exists()
        }

        /// The stop gives no answer; `gone`: the holder is not there after its
        /// exit keys all the same.
        fn loses_the_stop(&self, gone: bool) {
            let why = "systemctl timed out".to_string();
            *self.runner.supervisor.stop_fails.lock().unwrap() = Some(why);
            if gone {
                std::fs::write(self.dir.path().join("goes-away"), b"").unwrap();
            }
        }

        /// A pause that stopped nobody knows where.
        fn left_pausing(&self) {
            let info = EndedInfo::new(ExitState::Pausing, EndReason::PausedMemory, EndedBy::Policy);
            records::create_exit_exclusive(&self.id_dir(), &ExitRecord::new(info)).unwrap();
        }
    }

    /// A screen of the tool, its last input `ago` seconds back and `command` in
    /// the foreground.
    fn facts_of(screen: &str, ago: i64, command: &str) -> String {
        let (head, rows) = screen.split_once('\n').unwrap();
        let cursor = head.splitn(3, '\t').nth(2).unwrap();
        let at = i64::try_from(now_unix()).unwrap() - ago;
        format!("{at}\t{command}\t{cursor}\n{rows}")
    }

    fn quiet_facts() -> String {
        facts_of(screens::CLAUDE_EMPTY, 86_400, "claude")
    }

    fn args(guards: PauseGuards) -> PauseArgs {
        PauseArgs {
            reason: EndReason::PausedMemory,
            by: EndedBy::Policy,
            grace_secs: Some(2),
            guards,
            idle_secs: Some(5400),
            resume_sid: Some("0b8d6c1e-aaaa-4bbb-8ccc-1234567890ab".to_string()),
        }
    }

    /// The CPU guard is off in these tests (the fixture host has no cgroup
    /// tree); every other guard is on, and the gap is the 1 s minimum.
    fn guards() -> PauseGuards {
        PauseGuards {
            check_cpu: false,
            sample_gap_secs: 1,
            ..PauseGuards::default()
        }
    }

    /// A pause that passes its guards writes the pausing record BEFORE any
    /// key is sent, stops the holder, keeps the directory and finalises the
    /// record.
    #[tokio::test]
    async fn a_pause_records_first_then_stops_and_keeps_the_directory() {
        let host = Host::new(&quiet_facts());
        let out = pause_session(&host.runner, "abcd1234", args(guards()))
            .await
            .expect("idle terminal pauses");
        assert!(host.keys_were_sent(), "the exit steps ran");
        assert_eq!(out.exit_status, Some(0));
        assert!(!out.forced);
        // The directory and the final record survive; the socket is gone.
        let rec = records::read_exit(&host.id_dir()).expect("exit record kept");
        assert_eq!(rec.info.state, ExitState::Done);
        assert_eq!(rec.info.reason, EndReason::PausedMemory);
        assert_eq!(rec.info.by, EndedBy::Policy);
        assert_eq!(rec.info.idle_secs, Some(5400));
        assert_eq!(rec.info.forced, Some(false));
        assert_eq!(rec.info.exit_status, Some(0));
        assert_eq!(
            rec.info.resume_sid.as_deref(),
            Some("0b8d6c1e-aaaa-4bbb-8ccc-1234567890ab")
        );
        assert!(!host.runner.holder_socket("abcd1234").exists());
        // The supervisor was asked to stop, then to forget.
        let calls = host.runner.supervisor.calls.lock().unwrap().clone();
        let kinds: Vec<&str> = calls.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(kinds, vec!["stop", "forget"], "{calls:?}");
        // The pausing mark is released.
        assert!(!host.runner.is_pausing("abcd1234"));
    }

    /// systemd was slower than the answer: the terminal is gone, so it is paused.
    #[tokio::test]
    async fn a_stop_without_an_answer_is_a_pause_when_the_holder_is_gone() {
        let host = Host::new(&quiet_facts());
        host.loses_the_stop(true);
        let out = pause_session(&host.runner, "abcd1234", args(guards()))
            .await
            .expect("the holder is gone");
        assert!(out.forced, "nobody can say how it ended");
        let rec = records::read_exit(&host.id_dir()).unwrap();
        assert_eq!(rec.info.state, ExitState::Done);
        assert!(!host.runner.holder_socket("abcd1234").exists());
    }

    #[tokio::test]
    async fn a_failed_stop_of_a_holder_that_answers_takes_the_record_back() {
        let host = Host::new(&quiet_facts());
        host.loses_the_stop(false);
        let err = pause_session(&host.runner, "abcd1234", args(guards()))
            .await
            .expect_err("it still runs");
        assert_eq!(err.code(), "tmux-failed");
        assert_eq!(records::read_exit(&host.id_dir()), None);
        assert!(host.runner.holder_socket("abcd1234").exists());
    }

    /// What no answer left behind is put right without a restart.
    #[tokio::test]
    async fn a_lost_pause_is_finished_when_its_holder_is_gone() {
        let host = Host::new(&quiet_facts());
        host.loses_the_stop(true);
        std::fs::write(host.dir.path().join("keys-sent"), b"").unwrap();
        host.left_pausing();
        let lock = host.runner.id_lock("abcd1234").await;
        let held = lock.lock().await;
        finish_lost(&host.runner).await;
        let state = || records::read_exit(&host.id_dir()).unwrap().info.state;
        assert_eq!(state(), ExitState::Pausing, "a pause is still at it");
        drop(held);
        finish_lost(&host.runner).await;
        assert_eq!(state(), ExitState::Done);
        assert!(!host.runner.holder_socket("abcd1234").exists());

        let alive = Host::new(&quiet_facts());
        alive.left_pausing();
        finish_lost(&alive.runner).await;
        assert_eq!(records::read_exit(&alive.id_dir()), None, "it runs again");
        assert!(!alive.keys_were_sent());
    }

    /// The record precedes every key: the tmux log shows the option write
    /// (which follows the record) before the first send-keys.
    #[tokio::test]
    async fn the_pausing_marker_is_set_before_any_exit_key() {
        let host = Host::new(&quiet_facts());
        pause_session(&host.runner, "abcd1234", args(guards()))
            .await
            .unwrap();
        let calls = host.calls();
        let marker = calls.find("@kb_pausing").expect("marker written");
        let keys = calls.find("send-keys").expect("keys sent");
        assert!(marker < keys, "{calls}");
    }

    /// Every failing guard aborts with its typed code and CHANGES NOTHING:
    /// no key, no record, no supervisor call, the socket is still there.
    #[tokio::test]
    async fn a_failed_guard_aborts_and_changes_nothing() {
        let day = 86_400;
        let cases: Vec<(String, PauseGuards, &str)> = vec![
            // typed a minute ago
            (
                facts_of(screens::CLAUDE_EMPTY, 60, "claude"),
                guards(),
                "aborted:input",
            ),
            // a shell in the foreground
            (
                facts_of(screens::CLAUDE_EMPTY, day, "bash"),
                guards(),
                "aborted:foreground",
            ),
            // a draft of two lines, the cursor on the empty last one
            (
                facts_of(screens::CLAUDE_TWO_LINES, day, "claude"),
                guards(),
                "aborted:composer",
            ),
            // a draft with the cursor before its first letter
            (
                facts_of(screens::CLAUDE_AT_START, day, "claude"),
                guards(),
                "aborted:composer",
            ),
            // a screen nobody knows
            (
                facts_of("0\tclaude\t1\t2\t0\n> \n", day, "claude"),
                guards(),
                "aborted:composer",
            ),
        ];
        for (line, g, want) in cases {
            let host = Host::new(&line);
            let err = pause_session(&host.runner, "abcd1234", args(g))
                .await
                .expect_err("the guard must veto");
            assert_eq!(err.code(), want, "{err}");
            assert!(!host.keys_were_sent(), "{want}: no key may be sent");
            assert!(!host.calls().contains("@kb_pausing"), "{want}: no marker");
            assert_eq!(
                records::read_exit(&host.id_dir()),
                None,
                "{want}: no record"
            );
            assert!(host.runner.holder_socket("abcd1234").exists(), "{want}");
            assert!(
                host.runner.supervisor.calls.lock().unwrap().is_empty(),
                "{want}"
            );
            assert!(!host.runner.is_pausing("abcd1234"), "{want}");
        }
    }

    /// An unmeasurable CPU is a veto when the guard is on (the fixture host
    /// has no cgroup tree).
    #[tokio::test]
    async fn an_unmeasurable_cpu_vetoes_the_pause() {
        let host = Host::new(&quiet_facts());
        let g = PauseGuards {
            sample_gap_secs: 1,
            ..PauseGuards::default()
        };
        let err = pause_session(&host.runner, "abcd1234", args(g))
            .await
            .expect_err("no cgroup, no proof of idleness");
        assert_eq!(err.code(), "aborted:cpu");
        assert!(!host.keys_were_sent());
    }

    /// An attached viewer vetoes; the operator's own manual pause may switch
    /// the viewer and input guards off.
    #[tokio::test]
    async fn an_attached_viewer_vetoes_unless_the_guard_is_off() {
        let host = Host::new(&quiet_facts());
        let _slot = host
            .runner
            .reserve_stream_slot("abcd1234", "ws-viewer0001")
            .await
            .unwrap();
        let err = pause_session(&host.runner, "abcd1234", args(guards()))
            .await
            .expect_err("a viewer is attached");
        assert_eq!(err.code(), "aborted:viewer");
        assert!(!host.keys_were_sent());
        let manual = PauseGuards {
            check_viewers: false,
            ..guards()
        };
        pause_session(&host.runner, "abcd1234", args(manual))
            .await
            .expect("manual pause may proceed with a viewer");
    }

    /// He may log in there while the terminal itself is quiet.
    #[tokio::test]
    async fn a_browser_the_person_uses_vetoes_the_pause() {
        let host = Host::new(&quiet_facts());
        host.runner.browsers.hold_for_tests("abcd1234");
        let err = pause_session(&host.runner, "abcd1234", args(guards()))
            .await
            .expect_err("he drives its browser");
        assert_eq!(err.code(), "aborted:viewer");
        assert!(!host.keys_were_sent());
        assert!(host.runner.browsers.knows("abcd1234"));
        let manual = PauseGuards {
            check_viewers: false,
            ..guards()
        };
        pause_session(&host.runner, "abcd1234", args(manual))
            .await
            .expect("he may pause it himself");
        assert!(!host.runner.browsers.knows("abcd1234"));
    }

    /// The web relay's own viewer vetoes a pause only while it is in use: the
    /// idle close takes it away and the terminal can be paused.
    #[tokio::test]
    async fn a_web_viewer_nobody_types_through_stops_vetoing_the_pause() {
        let host = Host::new(&quiet_facts());
        host.runner
            .viewer_open("abcd1234", "spa", 120, 40)
            .await
            .unwrap();
        let err = pause_session(&host.runner, "abcd1234", args(guards()))
            .await
            .expect_err("the viewer was just opened");
        assert_eq!(err.code(), "aborted:viewer");
        crate::viewer::pass_time(crate::viewer::IDLE_CLOSE_AFTER).await;
        host.runner.close_idle_viewers().await;
        pause_session(&host.runner, "abcd1234", args(guards()))
            .await
            .expect("nobody is attached any more");
    }

    /// A first key that comes while the guards run waits for the terminal's
    /// lock. The pause goes through, and that key attaches no client to the
    /// holder that is gone.
    #[tokio::test]
    async fn a_key_that_waited_out_a_pause_opens_no_client() {
        let host = Host::new(&quiet_facts());
        // The pause is polled first, so it holds the lock.
        let (paused, opened) = tokio::join!(
            biased;
            pause_session(&host.runner, "abcd1234", args(guards())),
            host.runner
                .stream_viewer_open("abcd1234", "ws-viewer0001", 120, 40),
        );
        paused.expect("nobody was attached");
        assert_eq!(opened.unwrap_err().code(), "no-session");
        assert_eq!(host.runner.viewer_count("abcd1234").await, 0);
        let calls = host.calls();
        assert!(!calls.contains("attach-session"), "{calls}");
    }

    /// An oomd-style record written first is never overwritten and the pause
    /// does not start: no key is sent.
    #[tokio::test]
    async fn an_exit_record_written_first_wins_and_the_pause_never_starts() {
        let host = Host::new(&quiet_facts());
        let mut oom = EndedInfo::new(ExitState::Done, EndReason::OomKill, EndedBy::Host);
        oom.at_unix = Some(7);
        let oom = ExitRecord::new(oom);
        assert!(records::create_exit_exclusive(&host.id_dir(), &oom).unwrap());
        let err = pause_session(&host.runner, "abcd1234", args(guards()))
            .await
            .expect_err("a record exists");
        assert_eq!(err.code(), "aborted:busy");
        assert!(!host.keys_were_sent());
        assert_eq!(records::read_exit(&host.id_dir()), Some(oom));
    }

    /// The same, as a race: the failure handler's record lands DURING the
    /// guard gap. The pause's exclusive create loses and stops before the
    /// first key.
    #[tokio::test]
    async fn a_record_that_lands_during_the_guards_is_never_overwritten() {
        let host = Host::new(&quiet_facts());
        let dir = host.id_dir();
        let writer = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let mut oom = EndedInfo::new(ExitState::Done, EndReason::OomKill, EndedBy::Host);
            oom.at_unix = Some(9);
            let rec = ExitRecord::new(oom);
            assert!(records::create_exit_exclusive(&dir, &rec).unwrap());
            rec
        });
        let err = pause_session(&host.runner, "abcd1234", args(guards()))
            .await
            .expect_err("the handler won the race");
        let rec = writer.await.unwrap();
        assert_eq!(err.code(), "aborted:busy");
        assert!(!host.keys_were_sent());
        assert_eq!(records::read_exit(&host.id_dir()), Some(rec));
    }

    /// A second pause of a terminal that is mid-pause (the lock is held) is
    /// `aborted:busy`, not a queue behind it.
    #[tokio::test]
    async fn a_second_operation_on_the_terminal_aborts_busy() {
        let host = Host::new(&quiet_facts());
        let lock = host.runner.id_lock("abcd1234").await;
        let _held = lock.lock().await;
        let err = pause_session(&host.runner, "abcd1234", args(guards()))
            .await
            .expect_err("the terminal is busy");
        assert_eq!(err.code(), "aborted:busy");
        assert!(!host.keys_were_sent());
    }

    #[tokio::test]
    async fn a_pause_refuses_bad_requests_before_touching_anything() {
        let host = Host::new(&quiet_facts());
        let mut bad = args(guards());
        bad.reason = EndReason::OomKill;
        assert_eq!(
            pause_session(&host.runner, "abcd1234", bad)
                .await
                .unwrap_err()
                .code(),
            "bad-request"
        );
        let mut bad = args(guards());
        bad.by = EndedBy::Host;
        assert_eq!(
            pause_session(&host.runner, "abcd1234", bad)
                .await
                .unwrap_err()
                .code(),
            "bad-request"
        );
        let mut bad = args(guards());
        bad.resume_sid = Some("a;rm -rf /".to_string());
        assert_eq!(
            pause_session(&host.runner, "abcd1234", bad)
                .await
                .unwrap_err()
                .code(),
            "bad-request"
        );
        assert_eq!(
            pause_session(&host.runner, "../etc", args(guards()))
                .await
                .unwrap_err()
                .code(),
            "invalid-id"
        );
        assert_eq!(
            pause_session(&host.runner, "zzzz9999", args(guards()))
                .await
                .unwrap_err()
                .code(),
            "not-found"
        );
        assert!(!host.keys_were_sent());
        assert_eq!(host.calls().matches("send-keys").count(), 0);
    }

    /// A restart mid-pause: a `pausing` record and a holder that is gone is
    /// finalised; a holder that still answers has its stop resumed.
    #[tokio::test]
    async fn adopt_finalises_a_pause_whose_holder_is_gone() {
        let host = Host::new(&quiet_facts());
        let mut info = EndedInfo::new(ExitState::Pausing, EndReason::PausedMemory, EndedBy::Policy);
        info.at_unix = Some(5);
        records::create_exit_exclusive(&host.id_dir(), &ExitRecord::new(info)).unwrap();
        let entry = discovery::SessionEntry {
            id: "abcd1234".to_string(),
            harness: Some("claude".to_string()),
            cwd: None,
            started_unix: None,
            resume_sid: None,
            pane_pid: None,
            pane_dead: false,
            exit_code: None,
            cols: None,
            rows: None,
            bracket_paste_flag: false,
            grid_owner: None,
            conf_version: 0,
            anchor_pid: None,
            stale: true,
            renderer: None,
            look: None,
            look_follows: false,
            unresponsive: false,
            ended: None,
            memory: None,
            meta: None,
        };
        assert!(adopt_pausing(&host.runner, &entry).await);
        let rec = records::read_exit(&host.id_dir()).unwrap();
        assert_eq!(rec.info.state, ExitState::Done);
        assert_eq!(rec.info.reason, EndReason::PausedMemory);
        assert!(!host.runner.holder_socket("abcd1234").exists());
        assert!(!host.keys_were_sent(), "no holder, nothing to stop");
    }

    #[tokio::test]
    async fn adopt_resumes_the_stop_of_a_holder_that_still_answers() {
        let host = Host::new(&quiet_facts());
        let mut info = EndedInfo::new(
            ExitState::Pausing,
            EndReason::PausedManual,
            EndedBy::Operator,
        );
        info.at_unix = Some(5);
        records::create_exit_exclusive(&host.id_dir(), &ExitRecord::new(info)).unwrap();
        let described = discovery::describe_session(&host.runner, "abcd1234")
            .await
            .unwrap();
        assert!(!described.entry.stale);
        assert!(adopt_pausing(&host.runner, &described.entry).await);
        assert!(host.keys_were_sent(), "the interrupted stop was finished");
        let rec = records::read_exit(&host.id_dir()).unwrap();
        assert_eq!(rec.info.state, ExitState::Done);
        assert_eq!(rec.info.forced, Some(false));
    }

    /// Anything that is not a pause's own `pausing` record is left alone.
    #[tokio::test]
    async fn adopt_ignores_other_records_and_silent_holders() {
        let host = Host::new(&quiet_facts());
        let described = discovery::describe_session(&host.runner, "abcd1234")
            .await
            .unwrap();
        // No record.
        assert!(!adopt_pausing(&host.runner, &described.entry).await);
        // Another writer's record.
        let oom = ExitRecord::new(EndedInfo::new(
            ExitState::Done,
            EndReason::OomKill,
            EndedBy::Host,
        ));
        records::create_exit_exclusive(&host.id_dir(), &oom).unwrap();
        assert!(!adopt_pausing(&host.runner, &described.entry).await);
        assert_eq!(records::read_exit(&host.id_dir()), Some(oom));
        assert!(!host.keys_were_sent());
    }

    async fn git(args: &[&str], dir: &Path) -> bool {
        tokio::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .await
            .is_ok_and(|o| o.status.success())
    }

    /// The dirty-tree caution is best effort: a work tree with an untracked
    /// file is dirty, an empty one is clean, a plain directory is unknown.
    #[tokio::test]
    async fn git_dirty_is_true_false_or_unknown() {
        let tmp = tempfile::tempdir().unwrap();
        if !git(&["--version"], tmp.path()).await {
            eprintln!("git is not installed; skipping");
            return;
        }
        let plain = tmp.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        assert_eq!(git_dirty(plain.to_str().unwrap()).await, None);
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        assert!(git(&["init", "-q"], &repo).await);
        assert_eq!(git_dirty(repo.to_str().unwrap()).await, Some(false));
        std::fs::write(repo.join("new.txt"), b"x").unwrap();
        assert_eq!(git_dirty(repo.to_str().unwrap()).await, Some(true));
        assert_eq!(git_dirty("relative/path").await, None);
    }
}
