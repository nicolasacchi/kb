//! Holder supervision: systemd units in production, direct processes in CI.
//!
//! The systemd supervisor only ever runs `systemctl --user` (argv only).
//! The direct supervisor spawns `<tmux-bin> -D -S <sock> -f <conf>` with
//! `setsid` (the holder survives the runner) and KEEPS the `Child`
//! handle, `wait()`ing it after a kill so no zombie remains.

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::{Duration, Instant};

use tokio::process::Command;

use super::{kill_group, RunnerError};

/// Context a kill passes to the supervisor's stop path.
#[derive(Debug, Clone, Default)]
pub struct StopCtx {
    /// The pane pid read before touching the server (direct mode only).
    pub pane_pid: Option<u32>,
    /// The tmux server pid (direct mode only).
    pub server_pid: Option<u32>,
}

/// How the runner starts and stops holders and taps.
pub trait Supervisor: Send + Sync {
    /// Start the holder for `id` (`tmux -D` in its own session).
    fn start_holder(&self, id: &str) -> impl Future<Output = Result<(), RunnerError>> + Send;
    /// Start the tap for `id` (no-op when no tap binary is configured).
    fn start_tap(&self, id: &str) -> impl Future<Output = Result<(), RunnerError>> + Send;
    /// Stop the tap and the holder for `id`, reaping strays. Returns
    /// `true` when the SIGKILL path ran (something survived SIGTERM);
    /// the kill RPC derives `forced` from this instead of the pane exit.
    fn stop(
        &self,
        id: &str,
        ctx: StopCtx,
    ) -> impl Future<Output = Result<bool, RunnerError>> + Send;
    /// Drop everything the supervisor still holds for a holder that is
    /// already dead (a stale entry's reap, BPH-A4): stop the tap WITHOUT
    /// blocking and clear the failed state of both units. Best effort: it
    /// never fails the reap, and it never touches a holder.
    fn forget(&self, id: &str) -> impl Future<Output = ()> + Send;
}

/// The systemd supervisor: one `kb-term@<id>` unit per holder, or, for the runs
/// (RUNS), a unit made on the spot, so that nothing has to be installed for them.
#[derive(Default)]
pub struct SystemdSupervisor {
    runs: Option<RunUnits>,
}

/// What the units of the runs start.
struct RunUnits {
    tmux_bin: String,
    conf: PathBuf,
    run_dir: PathBuf,
    tap_bin: PathBuf,
}

/// The same budget and the same end as `kb-term@.service`.
const RUN_HOLDER: [&str; 7] = [
    "--property=Type=exec",
    "--property=KillMode=control-group",
    "--property=TimeoutStopSec=10",
    "--property=MemoryAccounting=yes",
    "--property=MemoryHigh=16%",
    "--property=MemoryMax=24%",
    "--property=OOMPolicy=continue",
];

impl SystemdSupervisor {
    /// The supervisor of the runs that live in the run dir of `cfg`.
    pub(crate) fn for_runs(cfg: &super::RunnerConfig) -> Self {
        SystemdSupervisor {
            runs: Some(RunUnits {
                tmux_bin: cfg.tmux_bin.clone(),
                conf: cfg.conf.clone(),
                run_dir: cfg.run_dir.clone(),
                tap_bin: super::runs::tap_bin(cfg).unwrap_or_default(),
            }),
        }
    }

    /// The units of `id`: the tap, then the holder.
    fn units(&self, id: &str) -> [String; 2] {
        match self.runs {
            None => [
                format!("kb-tap@{id}.service"),
                format!("kb-term@{id}.service"),
            ],
            Some(_) => [
                format!("kb-run-tap-{id}.service"),
                format!("kb-run-{id}.service"),
            ],
        }
    }
}

impl RunUnits {
    fn holder(&self, unit: &str, id: &str) -> Vec<String> {
        let mut argv = vec![format!("--unit={unit}")];
        argv.extend(RUN_HOLDER.map(String::from));
        argv.extend(["--", &self.tmux_bin, "-D", "-S"].map(String::from));
        let sock = self.run_dir.join("s").join(format!("{id}.sock"));
        argv.push(sock.to_string_lossy().into_owned());
        argv.push("-f".to_string());
        argv.push(self.conf.to_string_lossy().into_owned());
        argv
    }

    fn tap(&self, unit: &str, holder: &str, id: &str) -> Vec<String> {
        let mut argv = vec![
            format!("--unit={unit}"),
            // It ends with the holder, however that ends.
            format!("--property=BindsTo={holder}"),
            format!("--property=After={holder}"),
            format!("--setenv=KB_TMUX_BIN={}", self.tmux_bin),
        ];
        argv.extend(["Restart=on-failure", "RestartSec=1"].map(|p| format!("--property={p}")));
        argv.push("--".to_string());
        argv.push(self.tap_bin.to_string_lossy().into_owned());
        argv.extend(["--session", id, "--harness", super::runs::HARNESS].map(String::from));
        argv.push("--run-dir".to_string());
        argv.push(self.run_dir.to_string_lossy().into_owned());
        argv
    }
}

/// `systemd-run` with `argv`: a unit that leaves nothing behind when it ends.
async fn start_unit(argv: Vec<String>) -> Result<(), RunnerError> {
    let mut args = vec!["--quiet", "--collect"];
    args.extend(argv.iter().map(String::as_str));
    user_tool("systemd-run", SYSTEMCTL_WAIT, &args).await
}

impl Supervisor for SystemdSupervisor {
    async fn start_holder(&self, id: &str) -> Result<(), RunnerError> {
        let [_, holder] = self.units(id);
        match &self.runs {
            None => systemctl(&["start", &holder]).await,
            Some(runs) => start_unit(runs.holder(&holder, id)).await,
        }
    }

    async fn start_tap(&self, id: &str) -> Result<(), RunnerError> {
        let [tap, holder] = self.units(id);
        match &self.runs {
            None => systemctl(&["start", &tap]).await,
            Some(runs) => start_unit(runs.tap(&tap, &holder, id)).await,
        }
    }

    async fn stop(&self, id: &str, _ctx: StopCtx) -> Result<bool, RunnerError> {
        let [tap, holder] = self.units(id);
        let stopped = systemctl_within(STOP_WAIT, &["stop", &tap, &holder]).await;
        // systemd reaps the cgroup itself (`KillMode=control-group` +
        // `SendSIGKILL=yes`); there is no runner-side SIGKILL path to
        // report, so the answer is always "not needed".
        match stopped {
            // The unit of a run is forgotten as soon as it ends.
            Err(e) if self.runs.is_some() && e.message().contains("not loaded") => Ok(false),
            stopped => stopped.map(|()| false),
        }
    }

    async fn forget(&self, id: &str) {
        let [tap, holder] = self.units(id);
        // `--no-block`: the call must never wait on a unit's own stop job
        // (the per-id lock is held across it). The tap is stopped first so
        // the failed-state reset below does not race a restart.
        if let Err(e) = systemctl(&["stop", "--no-block", &tap]).await {
            tracing::debug!(id, error = %e, "forget: tap stop");
        }
        if let Err(e) = systemctl(&["reset-failed", &holder, &tap]).await {
            tracing::debug!(id, error = %e, "forget: reset-failed");
        }
    }
}

/// The minimal bus environment `systemctl --user` needs to reach the user
/// bus: `HOME` and `XDG_RUNTIME_DIR` (plus `DBUS_SESSION_BUS_ADDRESS`
/// when the runner inherited one). A cleared environment carries none of
/// these, which breaks `systemctl --user` entirely.
fn bus_env_for<F: Fn(&str) -> Option<String>>(get: F) -> Vec<(String, String)> {
    ["HOME", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"]
        .into_iter()
        .filter_map(|k| get(k).map(|v| (k.to_string(), v)))
        .collect()
}

/// The bus environment for `systemctl --user`, from this process's env.
pub(super) fn systemctl_env() -> Vec<(String, String)> {
    bus_env_for(|k| std::env::var(k).ok())
}

/// How long `systemctl` may take to answer.
const SYSTEMCTL_WAIT: Duration = Duration::from_secs(10);
/// How long a stop may take. systemd ends the holder by force ten seconds after
/// it asked it to go (`TimeoutStopSec`), and before that it waits for the tap,
/// which can need as long when the disks are busy. A client that gives up earlier
/// reports a failure while systemd goes on and stops the terminal.
const STOP_WAIT: Duration = Duration::from_secs(40);

async fn systemctl(args: &[&str]) -> Result<(), RunnerError> {
    systemctl_within(SYSTEMCTL_WAIT, args).await
}

async fn systemctl_within(wait: Duration, args: &[&str]) -> Result<(), RunnerError> {
    user_tool("systemctl", wait, args).await
}

/// Run a tool of the user's systemd.
async fn user_tool(tool: &str, wait: Duration, args: &[&str]) -> Result<(), RunnerError> {
    let mut cmd = Command::new(tool);
    cmd.arg("--user").args(args);
    for (k, v) in systemctl_env() {
        cmd.env(k, v);
    }
    let out = tokio::time::timeout(wait, cmd.output())
        .await
        .map_err(|_| RunnerError::TmuxFailed(format!("{tool} timed out")))?
        .map_err(|e| RunnerError::TmuxFailed(format!("spawn {tool}: {e}")))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(RunnerError::TmuxFailed(format!(
            "{tool} {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

/// A spawned process the direct supervisor reaps.
struct Held {
    child: tokio::process::Child,
    stdin: Option<tokio::process::ChildStdin>,
}

/// The direct supervisor: holders and taps as plain (setsid) processes.
pub struct DirectSupervisor {
    tmux_bin: String,
    conf: PathBuf,
    run_dir: PathBuf,
    tap_bin: Option<PathBuf>,
    /// What the tap is told about the terminal; `None` leaves it at its own word.
    harness: Option<&'static str>,
    holders: StdMutex<HashMap<String, Held>>,
    taps: Arc<Taps>,
}

type Taps = StdMutex<HashMap<String, Held>>;

/// How often a running tap is checked for its exit.
const TAP_CHECK: Duration = Duration::from_secs(1);
/// A tap that ran this long before it failed starts a new back-off.
const TAP_SETTLED: Duration = Duration::from_secs(60);

/// The wait before the restart that follows the `failures`-th failure in a
/// row (from 1): 1, 2, 4, 8, 16 s, then no more restarts.
fn tap_restart_delay(failures: u32) -> Option<Duration> {
    (1..=5)
        .contains(&failures)
        .then(|| Duration::from_secs(1 << (failures - 1)))
}

/// Start the tap of `id` again (`cmd`, the command that started it) each time
/// it fails, as `Restart=on-failure` does for the systemd unit. Ends when the
/// tap exits with success, when `stop` took it out of `taps`, or when the
/// back-off is used up. `Weak`: a dropped supervisor must still close the
/// taps' stdin.
async fn restart_failed_tap(taps: Weak<Taps>, id: String, mut cmd: Command) {
    let mut started = Instant::now();
    let mut failures = 0;
    loop {
        tokio::time::sleep(TAP_CHECK).await;
        let Some(status) = taps.upgrade().and_then(|taps| {
            let mut taps = taps.lock().unwrap();
            taps.get_mut(&id).map(|held| held.child.try_wait())
        }) else {
            return;
        };
        let status = match status {
            Ok(None) => continue,
            Ok(Some(status)) if status.success() => return,
            Ok(Some(status)) => status,
            Err(e) => {
                tracing::warn!(id, error = %e, "cannot watch the tap");
                return;
            }
        };
        if started.elapsed() >= TAP_SETTLED {
            failures = 0;
        }
        failures += 1;
        let Some(delay) = tap_restart_delay(failures) else {
            tracing::warn!(id, %status, "tap keeps failing; not restarted");
            return;
        };
        tracing::warn!(id, %status, ?delay, "tap failed; restarting");
        tokio::time::sleep(delay).await;
        // Under the lock, so that a `stop` either finds the new tap or keeps
        // it from starting.
        let Some(taps) = taps.upgrade() else {
            return;
        };
        let mut taps = taps.lock().unwrap();
        let Some(held) = taps.get_mut(&id) else {
            return;
        };
        started = Instant::now();
        match cmd.spawn() {
            Ok(mut child) => {
                held.stdin = child.stdin.take();
                held.child = child;
            }
            // The entry keeps the failed child: the next check counts this
            // as one more failure.
            Err(e) => tracing::warn!(id, error = %e, "spawn tap"),
        }
    }
}

impl DirectSupervisor {
    pub fn new(
        tmux_bin: String,
        conf: PathBuf,
        run_dir: PathBuf,
        tap_bin: Option<PathBuf>,
    ) -> Self {
        DirectSupervisor {
            tmux_bin,
            conf,
            run_dir,
            tap_bin,
            harness: None,
            holders: StdMutex::new(HashMap::new()),
            taps: Arc::default(),
        }
    }

    /// The supervisor of a runner with this config.
    pub(crate) fn of(cfg: &super::RunnerConfig) -> Self {
        DirectSupervisor::new(
            cfg.tmux_bin.clone(),
            cfg.conf.clone(),
            cfg.run_dir.clone(),
            cfg.tap_bin.clone(),
        )
    }

    /// The supervisor of the runs (RUNS) that live in the run dir of `cfg`.
    pub(crate) fn for_runs(cfg: &super::RunnerConfig) -> Self {
        DirectSupervisor {
            harness: Some(super::runs::HARNESS),
            ..DirectSupervisor::of(cfg)
        }
    }

    pub fn socket(&self, id: &str) -> PathBuf {
        self.run_dir.join("s").join(format!("{id}.sock"))
    }
}

impl Supervisor for DirectSupervisor {
    async fn start_holder(&self, id: &str) -> Result<(), RunnerError> {
        let sock = self.socket(id);
        let mut cmd = Command::new(&self.tmux_bin);
        cmd.arg("-D").arg("-S").arg(&sock).arg("-f").arg(&self.conf);
        cmd.env_clear();
        cmd.env("LANG", "C.UTF-8");
        cmd.env("HOME", std::env::var("HOME").unwrap_or_default());
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        // setsid: the holder must survive the runner's exit.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = cmd
            .spawn()
            .map_err(|e| RunnerError::TmuxFailed(format!("spawn holder: {e}")))?;
        self.holders
            .lock()
            .unwrap()
            .insert(id.to_string(), Held { child, stdin: None });
        Ok(())
    }

    async fn start_tap(&self, id: &str) -> Result<(), RunnerError> {
        let Some(tap_bin) = &self.tap_bin else {
            return Ok(());
        };
        let mut cmd = Command::new(tap_bin);
        cmd.arg("--session")
            .arg(id)
            .arg("--run-dir")
            .arg(&self.run_dir);
        if let Some(harness) = self.harness {
            cmd.arg("--harness").arg(harness);
        }
        cmd.env_clear();
        cmd.env("LANG", "C.UTF-8");
        cmd.env("HOME", std::env::var("HOME").unwrap_or_default());
        cmd.env("KB_TMUX_BIN", &self.tmux_bin);
        cmd.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| RunnerError::TmuxFailed(format!("spawn tap: {e}")))?;
        let stdin = child.stdin.take();
        self.taps
            .lock()
            .unwrap()
            .insert(id.to_string(), Held { child, stdin });
        let taps = Arc::downgrade(&self.taps);
        tokio::spawn(restart_failed_tap(taps, id.to_string(), cmd));
        Ok(())
    }

    async fn stop(&self, id: &str, ctx: StopCtx) -> Result<bool, RunnerError> {
        // Stop the tap first (it is attached to the holder).
        let tap = self.taps.lock().unwrap().remove(id);
        if let Some(mut held) = tap {
            kill_held(&mut held).await;
        }
        // Direct-mode kill of a holder: SIGTERM the server and the pane
        // process group (the pane child is its own session leader, so
        // pgid == pane_pid), then poll the GROUPS (not just the leader
        // pids): every group that still has a live member after the
        // grace gets SIGKILL. Returns `true` when a SIGKILL was sent.
        //
        // The pane/server signals come from `ctx` BEFORE the holders-map
        // lookup: after a runner restart the map is empty (the holder is
        // a setsid survivor, not re-adopted into the map), and a
        // state-free kill must still reap the adopted session. Only the
        // wait()/reap below needs the held Child.
        if let Some(pane) = ctx.pane_pid {
            kill_group(pane, libc::SIGTERM);
        }
        if let Some(server) = ctx.server_pid {
            kill_group(server, libc::SIGTERM);
        }
        let mut holder = self.holders.lock().unwrap().remove(id);
        let child_pid = holder.as_ref().and_then(|h| h.child.id()).unwrap_or(0);
        if child_pid != 0 {
            kill_group(child_pid, libc::SIGTERM);
        }
        let groups: Vec<u32> = [ctx.pane_pid, ctx.server_pid, Some(child_pid)]
            .into_iter()
            .flatten()
            .filter(|p| *p > 1)
            .collect();
        wait_groups_dead(&groups, holder.as_mut()).await;
        // SIGKILL every group that still has a live member, re-probing
        // right before each signal so an emptied pgid is never signalled.
        // A member that ignored HUP/TERM while its leader exited cleanly
        // is caught here: the probe is per GROUP, not per leader pid.
        let mut sigkill = false;
        for g in &groups {
            if group_alive(*g) {
                kill_group(*g, libc::SIGKILL);
                sigkill = true;
            }
        }
        if let Some(mut held) = holder {
            if sigkill {
                kill_held(&mut held).await;
            } else {
                let _ = held.child.wait().await;
            }
        }
        Ok(sigkill)
    }

    async fn forget(&self, id: &str) {
        // The holder is dead: drop its handle (reaping the zombie) and
        // stop the tap, if the runner started either itself.
        let tap = self.taps.lock().unwrap().remove(id);
        if let Some(mut held) = tap {
            kill_held(&mut held).await;
        }
        let holder = self.holders.lock().unwrap().remove(id);
        if let Some(mut held) = holder {
            let _ = held.child.try_wait();
        }
    }
}

/// Poll (up to 2 s, 50 ms apart) until every given process group is
/// empty. The held holder Child is reaped with `try_wait` each round (a
/// zombie leader keeps its group "present" until reaped), but its group
/// is still probed like the others.
async fn wait_groups_dead(groups: &[u32], mut holder: Option<&mut Held>) {
    for _ in 0..40 {
        if let Some(h) = holder.as_deref_mut() {
            let _ = h.child.try_wait();
        }
        if !groups.iter().any(|g| group_alive(*g)) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A process group is alive while `kill(-pgid, 0)` succeeds (or answers
/// EPERM) AND at least one member is not a zombie. ESRCH means empty.
/// When `/proc` cannot be scanned the kill probe alone decides.
fn group_alive(pgid: u32) -> bool {
    if pgid <= 1 {
        return false;
    }
    let present = unsafe {
        if libc::kill(-(pgid as i32), 0) == 0 {
            true
        } else {
            std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
        }
    };
    if !present {
        return false;
    }
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return true;
    };
    for ent in dir.flatten() {
        let name = ent.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{name}/stat")) else {
            continue;
        };
        // `pid (comm) state ppid pgrp ...`: comm may contain anything, so
        // split after the LAST `)`.
        let mut f = stat.rsplit(')').next().unwrap_or("").split_whitespace();
        let state = f.next();
        let _ppid = f.next();
        let pgrp = f.next().and_then(|v| v.parse::<u32>().ok());
        if pgrp == Some(pgid) && state != Some("Z") {
            return true;
        }
    }
    false
}

async fn kill_held(held: &mut Held) {
    // Close the control stdin so a control-mode client sees EOF, SIGTERM
    // the process group (unless it already exited — `try_wait` first so
    // an exited child is never signalled), and wait() so no zombie
    // remains.
    drop(held.stdin.take());
    let pid = held.child.id().unwrap_or(0);
    if pid != 0 && matches!(held.child.try_wait(), Ok(None)) {
        kill_group(pid, libc::SIGTERM);
        tokio::time::sleep(Duration::from_millis(200)).await;
        kill_group(pid, libc::SIGKILL);
    }
    let _ = held.child.wait().await;
}

#[cfg(test)]
pub mod fake {
    use super::*;
    use std::sync::Mutex;

    /// Recorded stop contexts, in order: `(id, pane_pid, server_pid)`.
    type StopCtxs = Vec<(String, Option<u32>, Option<u32>)>;

    /// A fake [`Supervisor`] that records every call.
    #[derive(Default)]
    pub struct FakeSupervisor {
        /// `(method, id)` per call, in order.
        pub calls: Mutex<Vec<(String, String)>>,
        /// Every stop's context, in order: `(id, pane_pid, server_pid)`.
        pub stop_ctxs: Mutex<StopCtxs>,
        /// What `stop` answers (the SIGKILL-path verdict).
        pub stop_sigkill: Mutex<bool>,
        /// `stop` fails with this instead.
        pub stop_fails: Mutex<Option<String>>,
    }

    impl FakeSupervisor {
        pub fn new() -> Self {
            FakeSupervisor::default()
        }
    }

    impl Supervisor for FakeSupervisor {
        async fn start_holder(&self, id: &str) -> Result<(), RunnerError> {
            self.calls
                .lock()
                .unwrap()
                .push(("start_holder".to_string(), id.to_string()));
            Ok(())
        }

        async fn start_tap(&self, id: &str) -> Result<(), RunnerError> {
            self.calls
                .lock()
                .unwrap()
                .push(("start_tap".to_string(), id.to_string()));
            Ok(())
        }

        async fn stop(&self, id: &str, ctx: StopCtx) -> Result<bool, RunnerError> {
            self.calls
                .lock()
                .unwrap()
                .push(("stop".to_string(), id.to_string()));
            self.stop_ctxs
                .lock()
                .unwrap()
                .push((id.to_string(), ctx.pane_pid, ctx.server_pid));
            if let Some(why) = self.stop_fails.lock().unwrap().clone() {
                return Err(RunnerError::TmuxFailed(why));
            }
            Ok(*self.stop_sigkill.lock().unwrap())
        }

        async fn forget(&self, id: &str) {
            self.calls
                .lock()
                .unwrap()
                .push(("forget".to_string(), id.to_string()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_restarts_back_off_and_end() {
        let secs: Vec<Option<u64>> = (1..=6)
            .map(|n| tap_restart_delay(n).map(|d| d.as_secs()))
            .collect();
        assert_eq!(
            secs,
            vec![Some(1), Some(2), Some(4), Some(8), Some(16), None]
        );
    }

    /// Start a tap that logs each start as a line, then runs `then`; `$n` is
    /// the number of the start.
    async fn logging_tap(dir: &std::path::Path, then: &str) -> DirectSupervisor {
        use std::os::unix::fs::PermissionsExt;
        let tap = dir.join("tap.sh");
        let log = dir.join("starts");
        let script = format!(
            "#!/bin/sh\necho start >> '{log}'\nn=$(wc -l < '{log}')\n{then}\n",
            log = log.display()
        );
        std::fs::write(&tap, script).unwrap();
        std::fs::set_permissions(&tap, std::fs::Permissions::from_mode(0o755)).unwrap();
        let sup = DirectSupervisor::new(
            "tmux".to_string(),
            dir.join("conf"),
            dir.to_path_buf(),
            Some(tap),
        );
        sup.start_tap("abc12345").await.unwrap();
        sup
    }

    fn starts(dir: &std::path::Path) -> usize {
        std::fs::read_to_string(dir.join("starts"))
            .unwrap_or_default()
            .lines()
            .count()
    }

    /// A failed tap starts again under the same id, and `stop` ends the one
    /// that runs then for good.
    #[tokio::test]
    async fn a_failed_tap_is_started_again_until_it_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let sup = logging_tap(dir.path(), "[ \"$n\" -ge 2 ] || exit 1\nexec sleep 60").await;
        for _ in 0..200 {
            if starts(dir.path()) == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(starts(dir.path()), 2, "the failed tap must start again");
        let pid = sup.taps.lock().unwrap()["abc12345"].child.id().unwrap();
        assert!(group_alive(pid), "the held child is the restarted tap");
        sup.stop("abc12345", StopCtx::default()).await.unwrap();
        assert!(!group_alive(pid), "stop must end the restarted tap");
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert_eq!(starts(dir.path()), 2, "a stopped tap stays stopped");
    }

    #[tokio::test]
    async fn a_tap_that_exits_with_success_is_not_started_again() {
        let dir = tempfile::tempdir().unwrap();
        let _sup = logging_tap(dir.path(), "exit 0").await;
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert_eq!(starts(dir.path()), 1);
    }

    /// RUNS: units made on the spot, with the names, the budget and the files of
    /// the runs, and a tap that is told what it watches.
    #[test]
    fn the_units_of_a_run_are_its_own() {
        let mut cfg = crate::runner::RunnerConfig::test_config(
            PathBuf::from("/run/x/runs"),
            "/opt/tmux".to_string(),
            PathBuf::from("/opt/kb-term.conf"),
        );
        cfg.tap_bin = Some(PathBuf::from("/opt/kb-tap"));
        let runs = SystemdSupervisor::for_runs(&cfg);
        let [tap, holder] = runs.units("abcd1234");
        assert_eq!(tap, "kb-run-tap-abcd1234.service");
        assert_eq!(holder, "kb-run-abcd1234.service");
        let units = runs.runs.as_ref().unwrap();
        let line = units.holder(&holder, "abcd1234").join(" ");
        assert!(line.starts_with("--unit=kb-run-abcd1234.service --property="));
        assert!(line.contains("--property=KillMode=control-group"));
        assert!(line.contains("--property=MemoryMax=24%"));
        assert!(
            line.ends_with("-- /opt/tmux -D -S /run/x/runs/s/abcd1234.sock -f /opt/kb-term.conf")
        );
        let line = units.tap(&tap, &holder, "abcd1234").join(" ");
        assert!(line.contains("--property=BindsTo=kb-run-abcd1234.service"));
        assert!(line.contains("--setenv=KB_TMUX_BIN=/opt/tmux"));
        assert!(
            line.ends_with("-- /opt/kb-tap --session abcd1234 --harness run --run-dir /run/x/runs")
        );
        let own = SystemdSupervisor::default().units("abcd1234");
        assert_eq!(own, ["kb-tap@abcd1234.service", "kb-term@abcd1234.service"]);
    }

    /// `systemctl --user` needs HOME + XDG_RUNTIME_DIR (+ the bus address
    /// when inherited); a cleared environment breaks the user bus, so the
    /// forwarded set is exactly these three, nothing else.
    #[test]
    fn systemctl_forwards_exactly_the_user_bus_env() {
        let env: Vec<(String, String)> = bus_env_for(|k| match k {
            "HOME" => Some("/home/user".to_string()),
            "XDG_RUNTIME_DIR" => Some("/run/user/1000".to_string()),
            "DBUS_SESSION_BUS_ADDRESS" => Some("unix:path=/run/user/1000/bus".to_string()),
            "PATH" => Some("/usr/bin".to_string()),
            _ => None,
        });
        assert_eq!(
            env,
            vec![
                ("HOME".to_string(), "/home/user".to_string()),
                ("XDG_RUNTIME_DIR".to_string(), "/run/user/1000".to_string()),
                (
                    "DBUS_SESSION_BUS_ADDRESS".to_string(),
                    "unix:path=/run/user/1000/bus".to_string()
                ),
            ],
            "only the bus trio, never PATH or anything else"
        );
        // When the bus address was not inherited it is absent, not empty.
        let env: Vec<(String, String)> = bus_env_for(|k| match k {
            "HOME" => Some("/home/user".to_string()),
            "XDG_RUNTIME_DIR" => Some("/run/user/1000".to_string()),
            _ => None,
        });
        assert_eq!(
            env,
            vec![
                ("HOME".to_string(), "/home/user".to_string()),
                ("XDG_RUNTIME_DIR".to_string(), "/run/user/1000".to_string()),
            ]
        );
    }

    /// BPH-S1: a holder's death never reaps its record, and the shipped units
    /// never ask the OOM daemon to spare a holder.
    #[test]
    fn shipped_units_never_reap_and_never_avoid_oomd() {
        let units = [
            include_str!("../../share/systemd/kb-term@.service"),
            include_str!("../../share/systemd/kb-term-ended@.service"),
            include_str!("../../share/systemd/kb-tap@.service"),
            include_str!("../../share/systemd/kb-termd.service"),
        ];
        for unit in units {
            assert!(
                !unit.contains("ManagedOOMPreference=avoid"),
                "no unit may exempt itself from the OOM daemon"
            );
            for line in unit
                .lines()
                .filter(|l| l.trim_start().starts_with("ExecStopPost"))
            {
                for word in ["reap", "record-exit", "rm ", "remove"] {
                    assert!(!line.contains(word), "ExecStopPost must not reap: {line}");
                }
            }
        }
    }

    #[test]
    fn unit_files_pin_the_lifecycle() {
        let holder = include_str!("../../share/systemd/kb-term@.service");
        for needle in [
            "Description=kb-term holder %i",
            // BPH-S1: the per-instance failure handler records why it ended.
            "OnFailure=kb-term-ended@%i.service",
            "MemoryAccounting=yes",
            // The shipped memory budget; the swap cap stays a comment
            // (phase 2), so it must not be switched on by accident.
            "MemoryHigh=16%",
            "MemoryMax=24%",
            "OOMPolicy=continue",
            "\n#MemorySwapMax=1G\n",
            "Environment=KB_TMUX_BIN=%h/.local/libexec/kb-term/tmux",
            // The holder must exec the pinned tmux by path (it is never
            // on PATH), never a bare `tmux` lookup resolved against the
            // user manager's PATH.
            "ExecStart=/bin/sh -c 'exec \"$KB_TMUX_BIN\" -D -S /run/kb-term/s/%i.sock -f %h/.local/share/kb-term/kb-term.conf'",
            "Restart=no",
            "KillMode=control-group",
            "SendSIGKILL=yes",
            "TimeoutStopSec=10",
            // BPH-A4: a holder that dies on its own (OOM kill, crash) takes
            // its tap with it. `--no-block` so the hook never waits on a
            // job queued behind itself; a runner-initiated stop already
            // stops the tap, so this merges into that job.
            "ExecStopPost=-/usr/bin/env systemctl --user stop --no-block kb-tap@%i.service",
            // `tmux -D` runs the server in the foreground, so the unit's
            // main process IS the tmux server (exec'd by the shell): stop
            // terminates it and a server exit ends the unit. The systemd
            // lifecycle itself is not exercised on CI.
            "Type=exec",
        ] {
            assert!(holder.contains(needle), "kb-term@ must contain `{needle}`");
        }
        assert!(
            !holder.contains("\nMemorySwapMax="),
            "the swap cap is phase 2 and must stay commented out"
        );
        assert!(
            !holder.contains("Type=simple"),
            "kb-term@ must not use Type=simple"
        );
        assert!(
            !holder.contains("sleep infinity"),
            "kb-term@ must not mask a server exit behind a placeholder process"
        );
        assert!(
            !holder.contains("[Install]"),
            "kb-term@ must not have an [Install] section"
        );

        let ended = include_str!("../../share/systemd/kb-term-ended@.service");
        for needle in [
            "Type=oneshot",
            "ExecStart=%h/.local/bin/kb-term record-exit --run-dir /run/kb-term --id %i",
        ] {
            assert!(
                ended.contains(needle),
                "kb-term-ended@ must contain `{needle}`"
            );
        }

        let tap = include_str!("../../share/systemd/kb-tap@.service");
        for needle in [
            "PartOf=kb-term@%i.service",
            "After=kb-term@%i.service",
            // The tap needs the pinned tmux and the session's harness,
            // discovered from the holder's `@kb_harness` at start.
            "Environment=KB_TMUX_BIN=%h/.local/libexec/kb-term/tmux",
            "ExecStart=/bin/sh -c 'h=$(%h/.local/libexec/kb-term/tmux -S /run/kb-term/s/%i.sock show-options -gqv @kb_harness); exec %h/.local/bin/kb-tap --session %i --run-dir /run/kb-term --harness \"$h\"'",
            "Restart=on-failure",
            "RestartSec=1",
        ] {
            assert!(tap.contains(needle), "kb-tap@ must contain `{needle}`");
        }

        let runner_unit = include_str!("../../share/systemd/kb-termd.service");
        for needle in [
            // Config flows into kb-termd via the unit invocation.
            "Environment=KB_TMUX_BIN=%h/.local/libexec/kb-term/tmux",
            "Environment=KB_TERM_RUN_DIR=/run/kb-term",
            "ExecStart=%h/.local/bin/kb-termd --supervisor systemd",
            "Restart=on-failure",
            "KillMode=process",
            // No tmpfiles dirs, no start (and no silent Restart loop).
            "ConditionPathExists=/run/kb-term",
            // `enable --now` must enable something: a unit without an
            // [Install] section is `static` and never starts after a reboot.
            "[Install]\nWantedBy=default.target",
        ] {
            assert!(
                runner_unit.contains(needle),
                "kb-termd.service must contain `{needle}`"
            );
        }

        // The two template units are started by the runner, never enabled.
        assert!(!holder.contains("[Install]") && !tap.contains("[Install]"));

        let tmpfiles = include_str!("../../share/tmpfiles.d/kb-term.conf");
        for line in [
            "d /run/kb-term         0755 __USER__ __USER__ -",
            "d /run/kb-term/s       0700 __USER__ __USER__ -",
            "d /run/kb-term/runner  0700 __USER__ __USER__ -",
        ] {
            assert!(
                tmpfiles.contains(line),
                "tmpfiles must contain the line `{line}` (three `d` lines)"
            );
        }
        assert!(
            !tmpfiles.contains("/home/"),
            "tmpfiles must not name a real home"
        );
    }
}
