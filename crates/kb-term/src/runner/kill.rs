//! Kill: exit keys, wait for `pane_dead`, stop the holder, clean up.
//!
//! Shutdown is exit keys then a whole-holder stop (cgroup under systemd,
//! process-group kill under direct). `kill-server` alone is NEVER the
//! stop mechanism: twice in the spikes a stray harness ignored SIGHUP
//! and held its session lock. A bare continue is never sent.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::runner::discovery;
use crate::runner::ids::valid_id;
use crate::runner::supervisor::{StopCtx, Supervisor};
use crate::runner::tmux::Tmux;
use crate::runner::{Runner, RunnerError};

/// The outcome of a kill.
#[derive(Debug, Clone)]
pub struct KillOutcome {
    /// The pane's exit code, if it died inside the grace.
    pub exit_code: Option<i32>,
    /// Whether the SIGKILL path ran (or the pane never died in the grace).
    pub forced: bool,
    /// True when no holder answered and the call only removed the
    /// leftover socket / session dir of a stale entry.
    pub stale_removed: bool,
}

/// Clamp a kill grace to 0..=60 seconds (`None` uses the config default).
pub fn clamp_grace(requested: Option<u64>, default: u64) -> u64 {
    requested.unwrap_or(default).clamp(0, 60)
}

/// The `forced` verdict: the pane never died in the grace, or the
/// supervisor's stop path had to SIGKILL a survivor. A dead pane with an
/// empty/unparsable status is not forced by itself.
pub fn forced_kill(pane_died: bool, sigkill_ran: bool) -> bool {
    !pane_died || sigkill_ran
}

/// How long the holder-liveness probe (`list-sessions`) may take before the
/// kill refuses without removing anything.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Kill one session. The id is validated before any tmux call.
pub async fn kill_session<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    grace_secs: Option<u64>,
) -> Result<KillOutcome, RunnerError> {
    kill_session_with_probe_timeout(runner, id, grace_secs, PROBE_TIMEOUT).await
}

/// [`kill_session`] with an explicit probe timeout (tests inject a short one).
pub async fn kill_session_with_probe_timeout<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    grace_secs: Option<u64>,
    probe_timeout: Duration,
) -> Result<KillOutcome, RunnerError> {
    kill_inner(runner, id, grace_secs, probe_timeout, false).await
}

/// Reap only (BPH-A4): run the kill's holder probe and, when no server
/// answers, remove the stale entry's leftovers and its systemd side exactly
/// as [`kill_session`] does. When the holder ANSWERS, refuse with
/// [`RunnerError::NotStale`] and touch nothing: no exit key is sent and no
/// holder is stopped. This is what "Remove" on a stale row asks for, so a
/// holder that only looked stale (a slow answer under memory pressure)
/// is never ended by a click that promised to clear a leftover.
pub async fn reap_session<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
) -> Result<KillOutcome, RunnerError> {
    reap_session_with_probe_timeout(runner, id, PROBE_TIMEOUT).await
}

/// [`reap_session`] with an explicit probe timeout (tests shorten it).
pub async fn reap_session_with_probe_timeout<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    probe_timeout: Duration,
) -> Result<KillOutcome, RunnerError> {
    kill_inner(runner, id, None, probe_timeout, true).await
}

async fn kill_inner<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    grace_secs: Option<u64>,
    probe_timeout: Duration,
    reap_only: bool,
) -> Result<KillOutcome, RunnerError> {
    if !valid_id(id) {
        return Err(RunnerError::InvalidId);
    }
    let _lock = runner.id_lock(id).await;
    let _guard = _lock.lock().await;
    let grace = clamp_grace(grace_secs, runner.cfg.kill_grace_secs);
    // Read structured exit steps (profile path, honours `WaitMs`); fall
    // back to the flat key list (explicit caller keys) with a 150 ms
    // inter-key pause. `WaitMs` is the profile's own timing, not dead
    // data: omp waits 300 ms between its `C-c`s.
    let sock = runner.holder_socket(id);
    // The holder must answer at all. A tmux that ANSWERS that no server
    // is there (no server running, connection refused, socket file gone)
    // marks a stale entry: its leftovers are reaped. Any other answer (an
    // error we do not recognise) and a probe that fails to complete (spawn
    // error, timeout) prove nothing about the holder, so nothing is
    // removed and the failure surfaces.
    let probe = runner
        .tmux
        .run(&sock, &["list-sessions"], Some(probe_timeout))
        .await;
    match probe {
        Ok(o) if o.ok => {
            if reap_only {
                return Err(RunnerError::NotStale(format!(
                    "the holder of {id} answers; nothing was removed"
                )));
            }
        }
        Ok(o) if is_no_server_answer(&o.stderr) => {
            let reaped = reap_stale_entry(&runner.sessions_dir(), id)?;
            // The holder is dead: stop its tap without blocking and clear
            // both units' failed state, so nothing outlives the entry. Runs
            // whether or not files were left (the units can outlive them).
            runner.supervisor.forget(id).await;
            runner.browsers.end(id).await;
            return if reaped {
                Ok(KillOutcome {
                    exit_code: None,
                    forced: false,
                    stale_removed: true,
                })
            } else {
                Err(RunnerError::NotFound(format!("no holder for {id}")))
            };
        }
        Ok(o) => {
            let first: String = o
                .stderr
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(160)
                .collect();
            // The detail stays in the runner's own log: tmux's stderr names
            // the runner socket path, which the reply (relayed to the
            // browser side) must not carry.
            tracing::warn!(id, detail = %first, "holder answered an unexpected error; nothing removed");
            return Err(RunnerError::TmuxFailed(format!(
                "the holder of {id} answered an unexpected error, nothing removed"
            )));
        }
        Err(e) => {
            return if stale_leftovers_exist(&runner.sessions_dir(), id) {
                Err(e)
            } else {
                Err(RunnerError::NotFound(format!("no holder for {id}")))
            };
        }
    }
    stop_holder(runner, id, grace, true).await
}

/// The stop itself, after the holder has been probed and the per-id lock is
/// held by the caller: the profile exit steps (or the flat key list), a wait
/// for `pane_dead` up to `grace` seconds, then the supervisor's whole-holder
/// stop. `remove_files` removes the terminal's socket AND its directory (a
/// kill); without it only the holder's socket is removed and the directory,
/// with its launch and exit records, stays (a pause, BPH-S1).
pub(crate) async fn stop_holder<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    grace: u64,
    remove_files: bool,
) -> Result<KillOutcome, RunnerError> {
    let sock = runner.holder_socket(id);
    // Read after the probe: a reap-only call (and a stale kill) never needs
    // them, and must not spend a tmux round trip on a holder that is gone.
    let steps = discovery::exit_steps(runner, id).await;
    if let Some(steps) = steps {
        run_exit_steps(runner, &sock, &steps).await;
    } else {
        let keys = discovery::exit_keys(runner, id)
            .await
            .unwrap_or_else(|_| vec!["C-c".to_string(), "C-c".to_string(), "C-d".to_string()]);
        for key in &keys {
            let _ = runner
                .tmux
                .run(&sock, &["send-keys", "-t", "kb", key], None)
                .await;
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }
    // Poll pane_dead up to the grace.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(grace);
    let mut exit_code: Option<i32> = None;
    // Records the pane's own dead-ness inside the grace, independently of
    // whether its status string parsed.
    let mut pane_died = false;
    loop {
        let out = runner
            .tmux
            .run(
                &sock,
                &[
                    "display-message",
                    "-p",
                    "-t",
                    "kb",
                    "#{pane_dead} #{pane_dead_status}",
                ],
                None,
            )
            .await;
        if let Ok(out) = out {
            if out.ok {
                let parts: Vec<&str> = out.stdout.split_whitespace().collect();
                if parts.first() == Some(&"1") {
                    pane_died = true;
                    exit_code = parts.get(1).and_then(|s| s.parse().ok());
                    break;
                }
            }
        }
        if tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // A dead pane with an empty/unparsable `pane_dead_status` is NOT a
    // forced kill (`pane_died` is true, `exit_code` stays `None`). The
    // SIGKILL verdict comes from the supervisor's stop path (does any
    // process GROUP still have a live member after SIGTERM?), so a
    // surviving stray forces `true` even when the pane's leader died
    // cleanly.
    let (pane_pid, server_pid) = discovery::pane_and_server_pids(runner, id).await;
    runner.take_anchor(id).await;
    // Hidden viewers go with the session.
    runner.close_viewers_for(id).await;
    let ctx = StopCtx {
        pane_pid,
        server_pid,
    };
    let sigkill_ran = match runner.supervisor.stop(id, ctx).await {
        Ok(ran) => ran,
        // The answer was lost, the stop maybe not: a holder that is gone was
        // stopped, and nobody can say how.
        Err(e) if is_gone_soon(runner, id).await => {
            tracing::warn!(id, error = %e, "the stop gave no answer, but the holder is gone");
            true
        }
        Err(e) => return Err(e),
    };
    runner.browsers.end(id).await;
    if remove_files {
        crate::runner::launch::remove_session_files(runner, id).await;
    } else {
        let _ = tokio::fs::remove_file(runner.holder_socket(id)).await;
    }
    Ok(KillOutcome {
        exit_code,
        forced: forced_kill(pane_died, sigkill_ran),
        stale_removed: false,
    })
}

/// How long a holder whose stop failed is looked at: systemd may still be at it.
const LOST_STOP_WAIT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 15 });

/// Whether no holder of `id` is left, now or in a moment. One that does not
/// answer in time proves nothing.
async fn is_gone_soon<S: Supervisor>(runner: &Runner<S>, id: &str) -> bool {
    gone_within(LOST_STOP_WAIT, Duration::from_millis(500), || async {
        let left = discovery::describe_session(runner, id).await;
        left.is_none_or(|d| d.entry.stale && !d.entry.unresponsive)
    })
    .await
}

/// Ask `gone` until it says yes or `wait` is over, every `each`. It is asked at
/// least once, and once more when the time is over.
pub(crate) async fn gone_within<F>(
    wait: Duration,
    each: Duration,
    mut gone: impl FnMut() -> F,
) -> bool
where
    F: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        if gone().await {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(each).await;
    }
}

/// Whether a failed `tmux list-sessions` says "there is no server here":
/// `no server running on <sock>`, or `error connecting to <sock>` ending in
/// `(Connection refused)` or `(No such file or directory)` (a dead holder
/// that left its socket inode, or one that took it along). Everything else
/// (permission errors, a protocol mismatch, an empty message) is NOT a stale
/// holder and must never trigger the reap.
pub fn is_no_server_answer(stderr: &str) -> bool {
    stderr.contains("no server running")
        || (stderr.contains("error connecting to")
            && (stderr.contains("(Connection refused)")
                || stderr.contains("(No such file or directory)")))
}

fn stale_leftovers_exist(sessions_dir: &std::path::Path, id: &str) -> bool {
    std::fs::symlink_metadata(sessions_dir.join(format!("{id}.sock"))).is_ok()
        || std::fs::symlink_metadata(sessions_dir.join(id)).is_ok()
}

/// Remove exactly `<sessions_dir>/<id>.sock` and `<sessions_dir>/<id>/`,
/// the leftovers of a session whose holder no longer answers. The caller
/// has already established that no holder answers and holds the id lock.
///
/// Refuses (nothing removed) when the id fails [`valid_id`], when either
/// entry is a symlink, when the socket entry is not a socket, or when
/// the session entry is not a directory. Both entries are inspected
/// with `symlink_metadata` BEFORE anything is removed, so a refusal is
/// all-or-nothing. Returns `Ok(false)` when neither entry exists.
pub fn reap_stale_entry(sessions_dir: &std::path::Path, id: &str) -> Result<bool, RunnerError> {
    use std::os::unix::fs::FileTypeExt;
    if !valid_id(id) {
        return Err(RunnerError::InvalidId);
    }
    let sock = sessions_dir.join(format!("{id}.sock"));
    let dir = sessions_dir.join(id);
    let lstat = |p: &std::path::Path| match std::fs::symlink_metadata(p) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(RunnerError::Io(format!(
            "cannot inspect a session entry: {e}"
        ))),
    };
    let sock_meta = lstat(&sock)?;
    let dir_meta = lstat(&dir)?;
    if let Some(m) = &sock_meta {
        if !m.file_type().is_socket() {
            return Err(RunnerError::BadRequest(format!(
                "refusing {id}: the holder entry is not a socket"
            )));
        }
    }
    if let Some(m) = &dir_meta {
        if !m.file_type().is_dir() {
            return Err(RunnerError::BadRequest(format!(
                "refusing {id}: the session entry is not a plain directory"
            )));
        }
    }
    if sock_meta.is_none() && dir_meta.is_none() {
        return Ok(false);
    }
    if sock_meta.is_some() {
        std::fs::remove_file(&sock)
            .map_err(|e| RunnerError::Io(format!("cannot remove the stale socket: {e}")))?;
    }
    if dir_meta.is_some() {
        std::fs::remove_dir_all(&dir)
            .map_err(|e| RunnerError::Io(format!("cannot remove the stale session dir: {e}")))?;
    }
    Ok(true)
}
/// Minimum pause after a key/text send that is not followed by an
/// explicit `WaitMs` (an input-burst or paste heuristic must not see
/// `/exit` and `Enter` as one pasted chunk). A `WaitMs` governs instead
/// where present.
pub const MIN_KEY_GAP_MS: u64 = 150;

/// Send structured exit steps: `Keys`/`Text` via `send-keys`, `WaitMs`
/// as an explicit sleep, and a [`MIN_KEY_GAP_MS`] pause after every send
/// that is followed by another send. Pure of ordering so the `WaitMs`
/// values are pinned by `kill_actions`.
pub async fn run_exit_steps<S: Supervisor>(
    runner: &Runner<S>,
    sock: &std::path::Path,
    steps: &[crate::profiles::OwnedExitStep],
) {
    let actions = kill_actions(steps);
    for (i, action) in actions.iter().enumerate() {
        match action {
            KillAction::Keys(s) => {
                let _ = runner
                    .tmux
                    .run(sock, &["send-keys", "-t", "kb", s], None)
                    .await;
                if matches!(actions.get(i + 1), Some(KillAction::Keys(_))) {
                    tokio::time::sleep(Duration::from_millis(MIN_KEY_GAP_MS)).await;
                }
            }
            KillAction::Sleep(ms) => {
                tokio::time::sleep(Duration::from_millis(*ms as u64)).await;
            }
        }
    }
}

/// One kill-path action derived from an exit step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KillAction {
    Keys(String),
    Sleep(u32),
}

/// Flatten structured steps into kill actions, preserving every
/// `WaitMs` as a `Sleep`. This is what makes profile waits live: the
/// omp sequence yields `Sleep(300)` between its `C-c`s, not a fixed
/// 150 ms.
pub fn kill_actions(steps: &[crate::profiles::OwnedExitStep]) -> Vec<KillAction> {
    let mut out = Vec::new();
    for step in steps {
        match step {
            crate::profiles::OwnedExitStep::Keys(keys) => {
                out.extend(keys.iter().map(|k| KillAction::Keys(k.clone())));
            }
            crate::profiles::OwnedExitStep::Text(t) => out.push(KillAction::Keys(t.clone())),
            crate::profiles::OwnedExitStep::WaitMs(ms) => out.push(KillAction::Sleep(*ms)),
        }
    }
    out
}

/// Read `pane_dead` once (for diagnostics in tests and RPCs).
pub async fn pane_dead<S: Supervisor>(runner: &Runner<S>, id: &str) -> bool {
    let sock = runner.holder_socket(id);
    let out = runner
        .tmux
        .run(
            &sock,
            &["display-message", "-p", "-t", "kb", "#{pane_dead}"],
            None,
        )
        .await;
    matches!(out, Ok(o) if o.ok && o.stdout.trim() == "1")
}

/// Current unix time (for `@kb_started`).
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::os::unix::net::UnixListener;
    use std::path::{Path, PathBuf};

    /// A sessions dir holding a bound unix socket `<id>.sock` and a
    /// `<id>/` dir with one file (what a hand-stopped session leaves).
    fn leftovers(root: &Path, id: &str) -> (PathBuf, PathBuf, PathBuf) {
        let dir = root.join("s");
        std::fs::create_dir_all(dir.join(id)).unwrap();
        std::fs::write(dir.join(id).join("state"), b"x").unwrap();
        let sock = dir.join(format!("{id}.sock"));
        // Binding leaves a real socket inode behind when the listener drops.
        drop(UnixListener::bind(&sock).unwrap());
        (dir.clone(), sock, dir.join(id))
    }

    #[test]
    fn reaping_removes_exactly_the_one_sessions_socket_and_dir() {
        let root = tempfile::tempdir().unwrap();
        let (dir, sock, sdir) = leftovers(root.path(), "abcd1234");
        let (_, other_sock, other_dir) = leftovers(root.path(), "wxyz9876");
        assert!(reap_stale_entry(&dir, "abcd1234").unwrap());
        assert!(!sock.exists() && !sdir.exists(), "the target is gone");
        assert!(
            other_sock.exists() && other_dir.join("state").exists(),
            "a neighbour session is untouched"
        );
        // Nothing left: the id is not found, not silently ok.
        assert!(!reap_stale_entry(&dir, "abcd1234").unwrap());
    }

    #[test]
    fn reaping_refuses_malformed_and_traversal_ids_removing_nothing() {
        let root = tempfile::tempdir().unwrap();
        let (dir, sock, sdir) = leftovers(root.path(), "abcd1234");
        let victim = root.path().join("victim");
        std::fs::create_dir_all(&victim).unwrap();
        std::fs::write(root.path().join("victim.sock"), b"keep").unwrap();
        for bad in [
            "",
            "../victim",
            "../s/abcd1234",
            "ABCD1234",
            "abcd123",
            "a/b",
            "abcd1234/..",
        ] {
            assert!(
                matches!(reap_stale_entry(&dir, bad), Err(RunnerError::InvalidId)),
                "{bad:?}"
            );
        }
        assert!(sock.exists() && sdir.exists() && victim.exists());
        assert!(root.path().join("victim.sock").exists());
    }

    #[test]
    fn reaping_refuses_a_symlinked_socket_or_dir_removing_nothing() {
        // Symlinked socket entry: the target and the real dir survive.
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("s");
        std::fs::create_dir_all(dir.join("abcd1234")).unwrap();
        let outside = root.path().join("outside.sock");
        drop(UnixListener::bind(&outside).unwrap());
        symlink(&outside, dir.join("abcd1234.sock")).unwrap();
        assert!(matches!(
            reap_stale_entry(&dir, "abcd1234"),
            Err(RunnerError::BadRequest(_))
        ));
        assert!(outside.exists(), "the symlink target is untouched");
        assert!(dir.join("abcd1234").is_dir(), "all-or-nothing: dir kept");
        assert!(std::fs::symlink_metadata(dir.join("abcd1234.sock")).is_ok());

        // Symlinked session dir: its target's contents survive, and the
        // (valid) socket beside it is kept because the refusal is whole.
        let root = tempfile::tempdir().unwrap();
        let (dir, sock, sdir) = leftovers(root.path(), "abcd1234");
        std::fs::remove_dir_all(&sdir).unwrap();
        let target = root.path().join("precious");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("keep"), b"k").unwrap();
        symlink(&target, &sdir).unwrap();
        assert!(matches!(
            reap_stale_entry(&dir, "abcd1234"),
            Err(RunnerError::BadRequest(_))
        ));
        assert!(target.join("keep").exists());
        assert!(sock.exists(), "all-or-nothing: socket kept");
    }

    #[test]
    fn reaping_refuses_a_regular_file_posing_as_the_socket() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("s");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("abcd1234.sock"), b"not a socket").unwrap();
        assert!(matches!(
            reap_stale_entry(&dir, "abcd1234"),
            Err(RunnerError::BadRequest(_))
        ));
        assert!(dir.join("abcd1234.sock").exists());
    }

    /// A runner whose tmux is `script` (shell body) over a fresh run dir.
    fn scripted_runner(
        root: &Path,
        body: &str,
    ) -> crate::runner::Runner<crate::runner::supervisor::fake::FakeSupervisor> {
        use std::os::unix::fs::PermissionsExt;
        let script = root.join("tmux.sh");
        crate::write_script::write_script(&script, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cfg = crate::runner::config::RunnerConfig::test_config(
            root.join("run"),
            script.to_string_lossy().into_owned(),
            PathBuf::from("/dev/null"),
        );
        crate::runner::Runner::with_supervisor(
            cfg,
            crate::runner::supervisor::fake::FakeSupervisor::new(),
        )
    }

    /// The runner's kill op on an id whose holder answers with a tmux error
    /// (no server): the leftovers go, the reply says so, the supervisor
    /// is not asked to stop anything.
    #[tokio::test]
    async fn kill_of_a_stale_id_reaps_its_files_through_the_runner_op() {
        let root = tempfile::tempdir().unwrap();
        let runner = scripted_runner(root.path(), "echo 'no server running' >&2; exit 1");
        let (_, sock, sdir) = leftovers(&runner.cfg.run_dir, "abcd1234");
        let out = kill_session(&runner, "abcd1234", Some(1)).await.unwrap();
        assert!(out.stale_removed && !out.forced && out.exit_code.is_none());
        assert!(!sock.exists() && !sdir.exists());
        // The supervisor is never asked to STOP anything, but it is told to
        // forget the dead holder (tap stop + reset-failed, BPH-A4).
        assert_eq!(
            *runner.supervisor.calls.lock().unwrap(),
            vec![("forget".to_string(), "abcd1234".to_string())]
        );
        // Gone from `ls`, and a second kill is an honest not-found.
        assert!(crate::runner::discovery::list_sessions(&runner)
            .await
            .is_empty());
        assert!(matches!(
            kill_session(&runner, "abcd1234", Some(1)).await,
            Err(RunnerError::NotFound(_))
        ));
    }

    /// BPH-A4: reap-only on a stale id does what a stale kill does (files
    /// gone, the supervisor told to forget), and never stops a holder.
    #[tokio::test]
    async fn reap_of_a_stale_id_removes_the_leftovers_and_forgets_the_units() {
        let root = tempfile::tempdir().unwrap();
        let runner = scripted_runner(root.path(), "echo 'no server running' >&2; exit 1");
        let (_, sock, sdir) = leftovers(&runner.cfg.run_dir, "abcd1234");
        let out = reap_session(&runner, "abcd1234").await.unwrap();
        assert!(out.stale_removed && !out.forced && out.exit_code.is_none());
        assert!(!sock.exists() && !sdir.exists());
        assert_eq!(
            *runner.supervisor.calls.lock().unwrap(),
            vec![("forget".to_string(), "abcd1234".to_string())]
        );
    }

    /// BPH-A4: a holder that answers is not stale. Reap-only refuses with
    /// `not-stale`, removes nothing, sends no key and stops nothing. The
    /// tmux script records every call it gets, so the test can prove that
    /// `send-keys` never ran.
    #[tokio::test]
    async fn reap_refuses_a_holder_that_answers_and_touches_nothing() {
        let root = tempfile::tempdir().unwrap();
        let log = root.path().join("tmux.log");
        let runner = scripted_runner(
            root.path(),
            &format!("echo \"$*\" >> {}\necho kb: 1 windows", log.display()),
        );
        let (_, sock, sdir) = leftovers(&runner.cfg.run_dir, "abcd1234");
        let err = reap_session(&runner, "abcd1234")
            .await
            .expect_err("an answering holder is not stale");
        assert!(matches!(err, RunnerError::NotStale(_)), "{err:?}");
        assert_eq!(err.code(), "not-stale");
        assert!(sock.exists() && sdir.exists(), "nothing was removed");
        assert!(runner.supervisor.calls.lock().unwrap().is_empty());
        let calls = std::fs::read_to_string(&log).unwrap();
        assert!(
            calls.lines().all(|l| l.contains("list-sessions")),
            "only the probe ran: {calls}"
        );
    }

    /// BPH-A4: reap-only keeps the kill's other refusals: an unrecognised
    /// tmux error removes nothing and surfaces.
    #[tokio::test]
    async fn reap_keeps_the_files_when_tmux_answers_an_unrecognised_error() {
        let root = tempfile::tempdir().unwrap();
        let runner = scripted_runner(
            root.path(),
            "echo 'error connecting to x (Permission denied)' >&2; exit 1",
        );
        let (_, sock, sdir) = leftovers(&runner.cfg.run_dir, "abcd1234");
        assert!(matches!(
            reap_session(&runner, "abcd1234").await,
            Err(RunnerError::TmuxFailed(_))
        ));
        assert!(sock.exists() && sdir.exists());
        assert!(runner.supervisor.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn kill_refuses_an_invalid_id_and_a_symlinked_entry() {
        let root = tempfile::tempdir().unwrap();
        let runner = scripted_runner(root.path(), "echo 'no server running' >&2; exit 1");
        let (dir, _, _) = leftovers(&runner.cfg.run_dir, "abcd1234");
        assert!(matches!(
            kill_session(&runner, "../s/abcd1234", Some(1)).await,
            Err(RunnerError::InvalidId)
        ));
        let target = root.path().join("precious");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("keep"), b"k").unwrap();
        symlink(&target, dir.join("wxyz9876")).unwrap();
        assert!(matches!(
            kill_session(&runner, "wxyz9876", Some(1)).await,
            Err(RunnerError::BadRequest(_))
        ));
        assert!(target.join("keep").exists());
        assert!(dir.join("abcd1234.sock").exists(), "other sessions kept");
    }

    /// A tmux that cannot even be spawned proves nothing about the holder:
    /// the entry is kept and the failure surfaces.
    #[tokio::test]
    async fn kill_keeps_the_files_when_the_probe_fails_to_complete() {
        let root = tempfile::tempdir().unwrap();
        let mut runner = scripted_runner(root.path(), "exit 1");
        runner.tmux = crate::runner::tmux::RealTmux::new("/nonexistent/tmux".to_string());
        let (_, sock, sdir) = leftovers(&runner.cfg.run_dir, "abcd1234");
        assert!(matches!(
            kill_session(&runner, "abcd1234", Some(1)).await,
            Err(RunnerError::TmuxFailed(_))
        ));
        assert!(sock.exists() && sdir.exists());
    }

    #[test]
    fn only_a_no_server_answer_counts_as_a_stale_holder() {
        for yes in [
            "no server running on /run/kb-term/s/abcd1234.sock",
            "error connecting to /run/kb-term/s/abcd1234.sock (Connection refused)",
            "error connecting to /run/kb-term/s/abcd1234.sock (No such file or directory)\n",
        ] {
            assert!(is_no_server_answer(yes), "{yes:?}");
        }
        for no in [
            "",
            "error connecting to /x.sock (Permission denied)",
            "protocol version mismatch (client 8, server 7)",
            "lost server",
            "server exited unexpectedly",
        ] {
            assert!(!is_no_server_answer(no), "{no:?}");
        }
    }

    /// A tmux that answers non-ok with something that is NOT a no-server
    /// shape (a permission error here) proves nothing about the holder:
    /// the leftovers stay and the failure surfaces. Reaping on any non-ok
    /// answer would delete a live session's files.
    #[tokio::test]
    async fn kill_keeps_the_files_when_tmux_answers_an_unrecognised_error() {
        let root = tempfile::tempdir().unwrap();
        let runner = scripted_runner(
            root.path(),
            "echo 'error connecting to x (Permission denied)' >&2; exit 1",
        );
        let (_, sock, sdir) = leftovers(&runner.cfg.run_dir, "abcd1234");
        let err = kill_session(&runner, "abcd1234", Some(1))
            .await
            .expect_err("an unrecognised error is a failure, not a stale entry");
        // A fixed message: tmux's stderr (which names the runner socket
        // path) stays in the runner's log, never in the reply.
        assert!(
            matches!(&err, RunnerError::TmuxFailed(m) if m
                == "the holder of abcd1234 answered an unexpected error, nothing removed"),
            "{err:?}"
        );
        assert!(sock.exists() && sdir.exists(), "nothing was removed");
        assert!(runner.supervisor.calls.lock().unwrap().is_empty());
    }

    /// The timeout branch of the probe: a tmux that hangs trips the INJECTED
    /// probe timeout (not the 5 s default), the reply is the exact timeout
    /// error, and nothing is removed or stopped. Real clock, not a paused
    /// one: a paused clock auto-advances past the OTHER tmux calls' own 5 s
    /// timeouts while their real child is still starting, which made the
    /// elapsed time meaningless. Only `list-sessions` hangs, and the child
    /// is killed when the timed-out call is dropped.
    #[tokio::test]
    async fn kill_keeps_the_files_when_the_probe_times_out() {
        let root = tempfile::tempdir().unwrap();
        // Only the liveness probe hangs; every other tmux call fails fast, so
        // the elapsed time is the probe's alone.
        let runner = scripted_runner(
            root.path(),
            "case \"$*\" in\n*list-sessions*) exec sleep 30 ;;\nesac\nexit 1",
        );
        let (_, sock, sdir) = leftovers(&runner.cfg.run_dir, "abcd1234");
        let injected = Duration::from_millis(300);
        let start = std::time::Instant::now();
        let err = kill_session_with_probe_timeout(&runner, "abcd1234", Some(1), injected)
            .await
            .expect_err("a hung probe is a failure");
        let spent = start.elapsed();
        assert!(
            matches!(&err, RunnerError::TmuxFailed(m) if m == "tmux command timed out"),
            "{err:?}"
        );
        assert!(
            spent >= injected && spent < PROBE_TIMEOUT,
            "the injected timeout, not the 5 s default, bounded the probe: {spent:?}"
        );
        assert!(sock.exists() && sdir.exists(), "a timeout removes nothing");
        assert!(runner.supervisor.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn kill_grace_is_clamped() {
        assert_eq!(clamp_grace(Some(999), 5), 60);
        assert_eq!(clamp_grace(Some(0), 5), 0);
        assert_eq!(clamp_grace(Some(30), 5), 30);
        assert_eq!(clamp_grace(None, 5), 5);
        assert_eq!(clamp_grace(None, 999), 60);
    }

    /// `forced` follows the SIGKILL path, not the pane exit code: a dead
    /// pane with an empty status is not forced, a clean exit is not
    /// forced, and a surviving stray forces `true` even after a clean
    /// pane exit.
    #[test]
    fn forced_follows_the_sigkill_path_not_the_pane_exit() {
        assert!(!forced_kill(true, false), "clean exit, no SIGKILL");
        assert!(
            forced_kill(false, false),
            "pane alive past grace (systemd stop)"
        );
        assert!(forced_kill(false, true), "stubborn pane, SIGKILL ran");
        assert!(
            forced_kill(true, true),
            "dead pane + surviving stray still forces"
        );
    }

    /// `WaitMs` is honoured, not dead: the omp profile steps flatten to
    /// two `Sleep(300)` actions (the spec waits), and the JSON
    /// round-trip preserves them so the kill path can sleep 300 ms
    /// between its `C-c`s instead of a fixed 150 ms.
    #[test]
    fn kill_actions_honour_waitms() {
        let static_steps = [
            crate::profiles::ExitStep::Keys(&["C-c"]),
            crate::profiles::ExitStep::WaitMs(300),
            crate::profiles::ExitStep::Keys(&["C-c"]),
            crate::profiles::ExitStep::WaitMs(300),
            crate::profiles::ExitStep::Keys(&["C-d"]),
        ];
        let steps = crate::profiles::OwnedExitStep::from_slice(&static_steps);
        assert_eq!(
            kill_actions(&steps),
            vec![
                KillAction::Keys("C-c".to_string()),
                KillAction::Sleep(300),
                KillAction::Keys("C-c".to_string()),
                KillAction::Sleep(300),
                KillAction::Keys("C-d".to_string()),
            ]
        );
        let json = serde_json::to_string(&steps).unwrap();
        let back: Vec<crate::profiles::OwnedExitStep> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, steps, "exit steps JSON round-trip");
        assert_eq!(kill_actions(&back), kill_actions(&steps));
    }

    /// A tmux stand-in script: `@kb_exit_steps` answers the JSON file,
    /// `@kb_conf_version`/`list-sessions` succeed, `#{pane_dead}` reports
    /// a clean exit, and every `send-keys` appends `<ns-timestamp> <args>`
    /// to a log. Returns `(runner, log path, dir guard)`.
    fn fake_runner(
        steps: &[crate::profiles::OwnedExitStep],
    ) -> (
        crate::runner::Runner<crate::runner::supervisor::DirectSupervisor>,
        std::path::PathBuf,
        tempfile::TempDir,
    ) {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("sends.log");
        let steps_json = dir.path().join("steps.json");
        std::fs::write(&steps_json, serde_json::to_string(steps).unwrap()).unwrap();
        let script = dir.path().join("fake_tmux.sh");
        crate::write_script::write_script(
            &script,
            format!(
                "#!/bin/sh\n\
                 case \"$*\" in\n\
                 *@kb_exit_steps*) cat {steps}; exit 0 ;;\n\
                 *send-keys*) echo \"$(date +%s%N) $*\" >> {log}; exit 0 ;;\n\
                 *'#{{pane_dead}}'*) printf '1 0\\n'; exit 0 ;;\n\
                 esac\n\
                 exit 0\n",
                steps = steps_json.display(),
                log = log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cfg = crate::runner::RunnerConfig::test_config(
            dir.path().join("run"),
            script.to_string_lossy().into_owned(),
            std::path::PathBuf::from("/dev/null"),
        );
        (crate::runner::Runner::direct(cfg), log, dir)
    }

    /// Timestamps (ns) of the send-keys log lines, with their key arg.
    fn send_times(log: &std::path::Path) -> Vec<(u128, String)> {
        std::fs::read_to_string(log)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let mut it = l.split_whitespace();
                let ts: u128 = it.next()?.parse().ok()?;
                let key = l.rsplit(' ').next()?.to_string();
                Some((ts, key))
            })
            .collect()
    }

    /// The kill path SLEEPS: omp's `WaitMs(300)` steps put at least 300 ms
    /// between its `C-c` sends, and claude's `/exit` then `Enter` (no
    /// WaitMs) are at least 150 ms apart. Lower bounds only. A `Sleep`
    /// arm that became a no-op, or a missing key gap, fails this.
    #[tokio::test]
    async fn exit_steps_are_paced_by_waitms_and_the_min_key_gap() {
        use crate::profiles::{ExitStep, OwnedExitStep};
        // omp-shaped sequence.
        let omp = OwnedExitStep::from_slice(&[
            ExitStep::Keys(&["C-c"]),
            ExitStep::WaitMs(300),
            ExitStep::Keys(&["C-c"]),
            ExitStep::WaitMs(300),
            ExitStep::Keys(&["C-d"]),
        ]);
        let (runner, log, _dir) = fake_runner(&omp);
        let sock = runner.holder_socket("abcd1234");
        let steps = discovery::exit_steps(&runner, "abcd1234")
            .await
            .expect("fake tmux answers the steps JSON");
        assert_eq!(steps, omp);
        run_exit_steps(&runner, &sock, &steps).await;
        let t = send_times(&log);
        assert_eq!(t.len(), 3, "three sends: {t:?}");
        let ms = |a: u128, b: u128| (b - a) / 1_000_000;
        assert!(ms(t[0].0, t[1].0) >= 300, "C-c to C-c gap: {t:?}");
        assert!(ms(t[1].0, t[2].0) >= 300, "C-c to C-d gap: {t:?}");

        // claude-shaped sequence: Text then Keys, no WaitMs.
        let claude =
            OwnedExitStep::from_slice(&[ExitStep::Text("/exit"), ExitStep::Keys(&["Enter"])]);
        let (runner, log, _dir) = fake_runner(&claude);
        let sock = runner.holder_socket("abcd1234");
        let steps = discovery::exit_steps(&runner, "abcd1234").await.unwrap();
        run_exit_steps(&runner, &sock, &steps).await;
        let t = send_times(&log);
        assert_eq!(t.len(), 2, "two sends: {t:?}");
        assert_eq!(t[0].1, "/exit");
        assert_eq!(t[1].1, "Enter");
        assert!(ms(t[0].0, t[1].0) >= 150, "/exit to Enter gap: {t:?}");
    }

    /// The `forced` wiring: a clean leader exit (`pane_dead` `1 0`) with a
    /// supervisor that reports it had to SIGKILL a surviving group is
    /// `forced: true`; reverting the call site to derive `forced` from
    /// the exit code alone fails this.
    #[tokio::test]
    async fn kill_session_forced_follows_the_supervisor_sigkill_verdict() {
        use crate::runner::supervisor::fake::FakeSupervisor;
        let (runner, _log, dir) = fake_runner(&[]);
        let runner =
            crate::runner::Runner::with_supervisor(runner.cfg.clone(), FakeSupervisor::new());
        *runner.supervisor.stop_sigkill.lock().unwrap() = true;
        std::fs::create_dir_all(runner.sessions_dir()).unwrap();
        let out = kill_session(&runner, "abcd1234", Some(2)).await.unwrap();
        assert_eq!(out.exit_code, Some(0));
        assert!(out.forced, "a SIGKILLed survivor forces the verdict");
        *runner.supervisor.stop_sigkill.lock().unwrap() = false;
        let out = kill_session(&runner, "abcd1234", Some(2)).await.unwrap();
        assert!(!out.forced, "a clean exit with no SIGKILL is not forced");
        drop(dir);
    }
}
