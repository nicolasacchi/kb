//! The `exec` op (EXEC): run ONE command line on the host, in a session's
//! launch working directory, outside the harness.
//!
//! **What runs.** `<shell> -c <command>`, where the shell is `sh`, `bash`
//! or `zsh` looked up on the runner's own PATH (absolute directories only)
//! and resolved to an absolute path; a shell that is not there is the
//! `shell-not-found` state and nothing is spawned. The shell is never a
//! login or interactive one. Its environment is cleared and rebuilt from
//! the pane allow-list ([`profiles::env::ALLOWED`], the names a launched
//! pane copies from the runner): nothing else of the runner's environment
//! reaches the command, and no harness identity (`KB_TERM_ID`, profile
//! knobs) is added, because the command is not the harness. The working
//! directory is the session's LAUNCH cwd. stdin is `/dev/null`; stdout and
//! stderr are the two ends of ONE pipe, so the output is interleaved as a
//! terminal would show it. The child leads a new session (`setsid`): its
//! own process group and no controlling terminal.
//!
//! **Limits.** The command line is validated before anything is spawned
//! ([`validate_command`]: not empty, at most [`COMMAND_MAX_BYTES`], one
//! line, no control character but tab). The deadline is
//! [`DEFAULT_TIMEOUT_SECS`] unless the request names one, clamped to
//! `1..=`[`MAX_TIMEOUT_SECS`]. The first [`OUTPUT_MAX_BYTES`] of output are
//! kept; past that `truncated` is set and the pipe is still drained (and
//! the bytes dropped) so the command never blocks on a full pipe. At most
//! [`MAX_CONCURRENT`] commands are alive per runner; one more is the
//! `busy` state, answered at once.
//!
//! **How it ends.** The pipe is read until end of file AND the shell has
//! exited, or until the deadline. A background job that keeps the pipe
//! open therefore keeps the request open, as it would keep an `ssh`
//! command open. At the deadline the whole process group gets `SIGTERM`,
//! then `SIGKILL` after [`TERM_GRACE`] if anything is still there; the
//! reply is `timed-out` with the output so far and the signal that was
//! needed. Whatever the outcome, the group is sent a final `SIGKILL`
//! BEFORE the shell is reaped (while the shell's pid still names the
//! group, so the signal cannot reach a stranger): nothing the command
//! left in its group outlives the reply. A process that moved itself to
//! another session or group (a daemon) is out of reach of a group signal
//! and is not followed.
//!
//! **A request that goes away.** The child is driven on a blocking worker
//! (as `fs_diff` drives git), so dropping the request future would not
//! stop it by itself. The future therefore owns a guard whose drop raises
//! a cancel flag; the worker checks it on every tick, ends the group the
//! same way the deadline does and reaps the shell. The connection handler
//! (`server`) races an `exec` dispatch against its peer hanging up and
//! drops the future when the peer goes first, so a command never outlives
//! the connection that asked for it. A graceful runner stop drops the
//! same futures. The concurrency slot is held by the worker, not by the
//! future: it is free again only once the child is really reaped. A
//! runner that is killed outright cannot do any of this and leaves a
//! running command to end by itself.
//!
//! **Exposure, stated honestly.** This op runs an arbitrary command line
//! as the runner's user, with that user's files, network and credentials.
//! Nothing here is a sandbox. The daemon decides who may ask at all (its
//! `[terminal] exec` switch and the terminal gate); the runner adds
//! limits (time, output, concurrency, a clean environment), not
//! authorization. Any peer that can open `runner.sock` (the runner's own
//! uid) can call it.
//!
//! The command text and its output are never logged.

use std::ffi::{OsStr, OsString};
use std::io::{PipeReader, Read};
use std::os::fd::AsRawFd;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::profiles;
use crate::runner::RunnerError;
use crate::wire::{ExecData, ExecShell, ExecState};

/// Longest command line accepted, in bytes.
pub const COMMAND_MAX_BYTES: usize = 2000;

/// Most output bytes returned. Output past this is drained and dropped.
pub const OUTPUT_MAX_BYTES: usize = 256 * 1024;

/// Deadline of a request that names none, in seconds.
pub const DEFAULT_TIMEOUT_SECS: u64 = 30;

/// Longest deadline a request may ask for, in seconds.
pub const MAX_TIMEOUT_SECS: u64 = 120;

/// Most commands alive at once per runner.
pub const MAX_CONCURRENT: usize = 2;

/// How long the group gets between `SIGTERM` and `SIGKILL`. A caller's own
/// budget for one request is the deadline plus this.
pub const TERM_GRACE: Duration = Duration::from_secs(1);

/// Longest wait between two looks at the cancel flag and the deadline.
const TICK: Duration = Duration::from_millis(20);

/// Poll interval for the shell's exit once the pipe is at end of file.
const EXIT_TICK: Duration = Duration::from_millis(5);

/// Most reads spent on what is still buffered in the pipe after the group
/// was killed (64 reads of 16 KiB cover the largest default pipe).
const FINAL_READS: usize = 64;

/// Refuse a command line the contract does not allow: empty after
/// trimming, over [`COMMAND_MAX_BYTES`], or carrying a control character
/// other than tab (so no newline, carriage return or NUL: one line). The
/// refusal never quotes the command.
pub fn validate_command(command: &str) -> Result<(), RunnerError> {
    if command.trim().is_empty() {
        return Err(RunnerError::BadRequest("a command is required".to_string()));
    }
    if command.len() > COMMAND_MAX_BYTES {
        return Err(RunnerError::BadRequest(format!(
            "the command exceeds {COMMAND_MAX_BYTES} bytes"
        )));
    }
    if command.chars().any(|c| c.is_control() && c != '\t') {
        return Err(RunnerError::BadRequest(
            "the command must be one line with no control characters".to_string(),
        ));
    }
    Ok(())
}

/// The deadline a request's `timeout_secs` stands for.
pub fn timeout_for(timeout_secs: Option<u64>) -> Duration {
    Duration::from_secs(
        timeout_secs
            .unwrap_or(DEFAULT_TIMEOUT_SECS)
            .clamp(1, MAX_TIMEOUT_SECS),
    )
}

/// The pane allow-list applied to the runner's own environment: the only
/// variables a command sees.
pub fn pane_env() -> Vec<(OsString, OsString)> {
    std::env::vars_os()
        .filter(|(k, _)| k.to_str().is_some_and(profiles::env::is_allowed_name))
        .collect()
}

/// Everything one run needs.
#[derive(Debug, Clone)]
pub struct ExecSpec {
    /// Working directory of the command (the session's launch cwd).
    pub cwd: PathBuf,
    /// The command line (validated by [`exec`]).
    pub command: String,
    /// The shell that runs it.
    pub shell: ExecShell,
    /// Wall-clock limit.
    pub timeout: Duration,
    /// The command's whole environment.
    pub env: Vec<(OsString, OsString)>,
    /// The PATH the shell is looked up in.
    pub path_env: OsString,
}

impl ExecSpec {
    /// A spec with the runner's own allow-listed environment and PATH.
    pub fn for_runner(
        cwd: PathBuf,
        command: String,
        shell: ExecShell,
        timeout_secs: Option<u64>,
    ) -> Self {
        ExecSpec {
            cwd,
            command,
            shell,
            timeout: timeout_for(timeout_secs),
            env: pane_env(),
            path_env: std::env::var_os("PATH").unwrap_or_default(),
        }
    }
}

/// The runner's count of live `exec` children (shared by every request of
/// one runner).
#[derive(Debug, Clone, Default)]
pub struct ExecSlots(Arc<AtomicUsize>);

impl ExecSlots {
    /// Take a slot, or `None` when [`MAX_CONCURRENT`] are taken.
    fn try_take(&self) -> Option<ExecSlot> {
        self.0
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < MAX_CONCURRENT).then_some(n + 1)
            })
            .ok()?;
        Some(ExecSlot(self.0.clone()))
    }

    /// Slots taken right now.
    pub fn in_use(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

/// One taken slot, given back on drop.
struct ExecSlot(Arc<AtomicUsize>);

impl Drop for ExecSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Raises the cancel flag when the request future is dropped. Raising it
/// after the worker has answered is harmless: nothing reads it any more.
struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// A reply for a request that ran nothing.
fn not_run(state: ExecState) -> ExecData {
    ExecData {
        state,
        exit_code: None,
        signal: None,
        output: String::new(),
        truncated: false,
        duration_ms: 0,
    }
}

/// Run `spec` and answer its outcome. An invalid command is refused before
/// a slot is taken; `busy` and `shell-not-found` are `ok` states. Dropping
/// the returned future ends the command (see the module doc).
pub async fn exec(slots: &ExecSlots, spec: ExecSpec) -> Result<ExecData, RunnerError> {
    validate_command(&spec.command)?;
    let Some(slot) = slots.try_take() else {
        return Ok(not_run(ExecState::Busy));
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let _guard = CancelOnDrop(cancel.clone());
    tokio::task::spawn_blocking(move || {
        // Held by the worker, not the request: the slot is free only once
        // the child is reaped, even when the request went away first.
        let _slot = slot;
        run(&spec, &cancel)
    })
    .await
    .map_err(|_| RunnerError::Internal("exec task failed".to_string()))?
}

/// Look `shell` up in `path_env` (an executable regular file).
fn find_shell(shell: ExecShell, path_env: &OsStr) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(path_env)
        // A relative or empty PATH entry would resolve against the runner's
        // own cwd: only absolute directories are searched.
        .filter(|d| d.is_absolute())
        .map(|d| d.join(shell.as_str()))
        .find(|c| {
            std::fs::metadata(c)
                .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
        })
}

/// Why [`Running::pump`] returned.
#[derive(Debug, PartialEq, Eq)]
enum Pumped {
    /// The pipe is at end of file and the shell has exited.
    Ended,
    /// The given instant passed first.
    Deadline,
    /// The request went away first.
    Cancelled,
}

/// A spawned command: the shell, its output pipe and what was read so far.
struct Running {
    child: Child,
    /// The shell's pid, which is also its process group and session id.
    pgid: libc::pid_t,
    pipe: PipeReader,
    /// False once the pipe reached end of file (or failed).
    open: bool,
    out: Vec<u8>,
    truncated: bool,
    chunk: Vec<u8>,
    reaped: bool,
}

impl Running {
    /// Read output until the command is over, `until` passes or `cancel`
    /// is raised, whichever is first.
    fn pump(&mut self, until: Instant, cancel: Option<&AtomicBool>) -> Pumped {
        loop {
            if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
                return Pumped::Cancelled;
            }
            let now = Instant::now();
            if now >= until {
                return Pumped::Deadline;
            }
            let left = until - now;
            if self.open {
                if readable(&self.pipe, left.min(TICK)) {
                    self.read_once();
                }
            } else if shell_ended(self.pgid) {
                return Pumped::Ended;
            } else {
                std::thread::sleep(left.min(EXIT_TICK));
            }
        }
    }

    /// One read that will not block (the pipe polled readable): keep what
    /// fits under the cap, drop the rest.
    fn read_once(&mut self) {
        match self.pipe.read(&mut self.chunk) {
            Ok(0) => self.open = false,
            Ok(n) => {
                let keep = n.min(OUTPUT_MAX_BYTES - self.out.len());
                self.out.extend_from_slice(&self.chunk[..keep]);
                if keep < n {
                    self.truncated = true;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => self.open = false,
        }
    }

    /// End the group: `SIGTERM`, then `SIGKILL` once [`TERM_GRACE`] passes
    /// with something still there. Returns the signal that was needed.
    fn terminate(&mut self) -> i32 {
        signal_group(self.pgid, libc::SIGTERM);
        if self.pump(Instant::now() + TERM_GRACE, None) == Pumped::Ended {
            libc::SIGTERM
        } else {
            signal_group(self.pgid, libc::SIGKILL);
            libc::SIGKILL
        }
    }

    /// Kill whatever is left of the group, reap the shell and take the
    /// output still buffered in the pipe.
    fn reap(&mut self) -> Option<ExitStatus> {
        // Before the wait: an unreaped shell keeps its pid, so the group id
        // cannot have been handed to another process yet.
        signal_group(self.pgid, libc::SIGKILL);
        let status = self.child.wait().ok();
        self.reaped = true;
        for _ in 0..FINAL_READS {
            if !self.open || !readable(&self.pipe, Duration::ZERO) {
                break;
            }
            self.read_once();
        }
        status
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // An early return or a panic between spawn and reap must not leave
        // the command behind.
        if !self.reaped {
            signal_group(self.pgid, libc::SIGKILL);
            let _ = self.child.wait();
        }
    }
}

/// Spawn the command and drive it to its end. Blocking: run it off the
/// async workers.
fn run(spec: &ExecSpec, cancel: &AtomicBool) -> Result<ExecData, RunnerError> {
    let Some(shell) = find_shell(spec.shell, &spec.path_env) else {
        return Ok(not_run(ExecState::ShellNotFound));
    };
    if !spec.cwd.is_dir() {
        return Err(RunnerError::NotFound(
            "the working directory is not available".to_string(),
        ));
    }
    if cancel.load(Ordering::SeqCst) {
        return Err(cancelled());
    }
    let (pipe, out_end) =
        std::io::pipe().map_err(|e| RunnerError::Io(format!("could not open a pipe: {e}")))?;
    let err_end = out_end
        .try_clone()
        .map_err(|e| RunnerError::Io(format!("could not open a pipe: {e}")))?;
    let mut cmd = Command::new(&shell);
    cmd.arg("-c")
        .arg(&spec.command)
        .env_clear()
        .envs(spec.env.iter().map(|(k, v)| (k, v)))
        .current_dir(&spec.cwd)
        .stdin(Stdio::null())
        .stdout(out_end)
        .stderr(err_end);
    // SAFETY: `setsid` is async-signal-safe and the closure touches no
    // memory of the parent. A new session gives the command its own
    // process group (one signal reaches everything it started) and no
    // controlling terminal.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let started = Instant::now();
    let child = cmd
        .spawn()
        .map_err(|e| RunnerError::Io(format!("could not start the shell: {e}")))?;
    // The command holds the runner's copies of the write end: with them
    // gone the pipe reaches end of file when the command's side closes.
    drop(cmd);
    let mut running = Running {
        pgid: child.id() as libc::pid_t,
        child,
        pipe,
        open: true,
        out: Vec::new(),
        truncated: false,
        chunk: vec![0u8; 16 * 1024],
        reaped: false,
    };

    let ended = running.pump(started + spec.timeout, Some(cancel));
    let forced = match ended {
        Pumped::Ended => None,
        Pumped::Deadline | Pumped::Cancelled => Some(running.terminate()),
    };
    let status = running.reap();
    let duration_ms = started.elapsed().as_millis() as u64;
    if ended == Pumped::Cancelled {
        return Err(cancelled());
    }
    let (state, exit_code, signal) = match (forced, status) {
        (Some(sig), _) => (ExecState::TimedOut, None, Some(sig)),
        (None, Some(s)) => match s.code() {
            Some(code) => (ExecState::Exited, Some(code), None),
            None => (ExecState::Signaled, None, s.signal()),
        },
        (None, None) => {
            return Err(RunnerError::Io(
                "could not collect the command's exit status".to_string(),
            ))
        }
    };
    let out = std::mem::take(&mut running.out);
    let output = String::from_utf8(out)
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
    Ok(ExecData {
        state,
        exit_code,
        signal,
        output,
        truncated: running.truncated,
        duration_ms,
    })
}

/// The worker's answer to a request nobody waits for any more.
fn cancelled() -> RunnerError {
    RunnerError::Io("the request went away".to_string())
}

/// Whether a read of `pipe` would return now (data, end of file or an
/// error), waiting at most `wait`.
fn readable(pipe: &PipeReader, wait: Duration) -> bool {
    let mut pfd = libc::pollfd {
        fd: pipe.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let ms = wait.as_millis().min(i32::MAX as u128) as libc::c_int;
    // SAFETY: one valid `pollfd` that outlives the call.
    unsafe { libc::poll(&mut pfd, 1, ms) > 0 }
}

/// Whether the shell has exited, WITHOUT reaping it (`WNOWAIT`): its pid
/// must keep naming the process group until the group has been signalled.
fn shell_ended(pid: libc::pid_t) -> bool {
    // SAFETY: a zeroed `siginfo_t` is a valid out-parameter, and the pid
    // is an unreaped child of this process.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let rc = libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        );
        // A failed call (no such child) must not be waited on forever.
        rc != 0 || info.si_signo == libc::SIGCHLD
    }
}

/// Signal every process of group `pgid` (the shell leads it).
fn signal_group(pgid: libc::pid_t, sig: libc::c_int) {
    // SAFETY: a plain signal to a process group this runner created and
    // whose leader it has not reaped yet.
    unsafe {
        libc::kill(-pgid, sig);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// An `sh` run in `dir` with the test process's own allow-listed
    /// environment and PATH.
    fn spec_in(dir: &Path, command: &str, timeout_secs: Option<u64>) -> ExecSpec {
        ExecSpec::for_runner(
            dir.to_path_buf(),
            command.to_string(),
            ExecShell::Sh,
            timeout_secs,
        )
    }

    /// A canonical temp dir (so `pwd -P` prints exactly its path).
    fn workdir() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        (tmp, dir)
    }

    async fn sh(dir: &Path, command: &str) -> ExecData {
        exec(&ExecSlots::default(), spec_in(dir, command, None))
            .await
            .expect("exec answers")
    }

    /// Whether `pid` is over: gone from `/proc`, or a zombie nobody has
    /// collected yet (a process reparented to a slow init).
    fn process_over(pid: i32) -> bool {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Err(_) => true,
            Ok(stat) => stat
                .rsplit(')')
                .next()
                .and_then(|rest| rest.split_whitespace().next())
                .is_some_and(|state| state == "Z" || state == "X"),
        }
    }

    /// Wait (bounded) until `cond` holds.
    async fn eventually(what: &str, mut cond: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !cond() {
            assert!(Instant::now() < end, "timed out waiting for: {what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The pid a command wrote into `file`, once it is there.
    fn pid_in(file: &Path) -> Option<i32> {
        std::fs::read_to_string(file).ok()?.trim().parse().ok()
    }

    #[test]
    fn command_validation_follows_the_contract() {
        let max = "a".repeat(2000);
        for ok in [
            "ls",
            "echo a\tb",
            "  ls  ",
            "printf '%s' \u{e9}",
            max.as_str(),
        ] {
            assert!(validate_command(ok).is_ok(), "must be accepted: {ok:?}");
        }
        let long = "a".repeat(2001);
        // 1001 two-byte characters: under 2000 characters, over 2000 bytes.
        let wide = "\u{e9}".repeat(1001);
        for bad in [
            "",
            "   ",
            "\t",
            long.as_str(),
            wide.as_str(),
            "a\nb",
            "a\n",
            "a\rb",
            "a\0b",
            "a\u{1b}[0m",
            "a\u{7f}",
            "a\u{85}b",
        ] {
            let err = validate_command(bad).expect_err("must be refused");
            assert_eq!(err.code(), "bad-request", "{bad:?}");
            assert!(
                bad.trim().is_empty() || !err.message().contains(bad),
                "a refusal never quotes the command"
            );
        }
    }

    #[test]
    fn the_timeout_defaults_to_30_and_is_clamped_to_1_and_120() {
        assert_eq!(timeout_for(None), Duration::from_secs(30));
        assert_eq!(timeout_for(Some(0)), Duration::from_secs(1));
        assert_eq!(timeout_for(Some(1)), Duration::from_secs(1));
        assert_eq!(timeout_for(Some(45)), Duration::from_secs(45));
        assert_eq!(timeout_for(Some(120)), Duration::from_secs(120));
        assert_eq!(timeout_for(Some(121)), Duration::from_secs(120));
        assert_eq!(timeout_for(Some(u64::MAX)), Duration::from_secs(120));
    }

    #[test]
    fn a_shell_is_an_executable_file_in_an_absolute_path_entry() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("zsh");
        std::fs::write(&file, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        let path = tmp.path().as_os_str();
        assert_eq!(find_shell(ExecShell::Zsh, path), None, "not executable");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(find_shell(ExecShell::Zsh, path), Some(file));
        assert_eq!(find_shell(ExecShell::Bash, path), None, "another name");
        assert_eq!(
            find_shell(ExecShell::Zsh, OsStr::new(".:relative")),
            None,
            "relative entries are never searched"
        );
    }

    #[tokio::test]
    async fn echo_exits_zero_with_its_output() {
        let (_tmp, dir) = workdir();
        let d = sh(&dir, "echo hi").await;
        assert_eq!(d.state, ExecState::Exited);
        assert_eq!(d.exit_code, Some(0));
        assert_eq!(d.signal, None);
        assert_eq!(d.output, "hi\n");
        assert!(!d.truncated);
    }

    #[tokio::test]
    async fn a_non_zero_exit_is_an_exited_state_with_its_code() {
        let (_tmp, dir) = workdir();
        let d = sh(&dir, "exit 3").await;
        assert_eq!(
            (d.state, d.exit_code, d.signal),
            (ExecState::Exited, Some(3), None)
        );
        assert_eq!(d.output, "");
    }

    #[tokio::test]
    async fn stdout_and_stderr_share_one_stream_in_order() {
        let (_tmp, dir) = workdir();
        let d = sh(&dir, "echo one; echo two >&2; echo three").await;
        assert_eq!(d.output, "one\ntwo\nthree\n");
        assert_eq!(d.exit_code, Some(0));
    }

    #[tokio::test]
    async fn the_command_runs_in_the_given_directory_with_no_stdin_and_no_tty() {
        let (_tmp, dir) = workdir();
        let d = sh(&dir, "pwd -P").await;
        assert_eq!(d.output.trim_end(), dir.to_string_lossy());
        // stdin is /dev/null: `cat` ends at once instead of waiting.
        let d = sh(&dir, "cat; echo end").await;
        assert_eq!(d.output, "end\n");
        // No controlling terminal: /dev/tty cannot be opened.
        let d = sh(
            &dir,
            "if (: </dev/tty) 2>/dev/null; then echo tty; else echo none; fi",
        )
        .await;
        assert_eq!(d.output, "none\n");
    }

    #[tokio::test]
    async fn output_past_the_cap_is_cut_at_exactly_the_cap_and_the_command_finishes() {
        let (_tmp, dir) = workdir();
        // 600000 bytes is far past the cap and past any pipe buffer: a
        // command that blocked on a full pipe would never reach `exit 4`.
        let d = sh(&dir, "head -c 600000 /dev/zero | tr '\\0' a; exit 4").await;
        assert_eq!(d.state, ExecState::Exited);
        assert_eq!(d.exit_code, Some(4), "the command ran to its end");
        assert!(d.truncated);
        assert_eq!(d.output.len(), OUTPUT_MAX_BYTES);
        assert!(d.output.bytes().all(|b| b == b'a'));

        // Exactly the cap is not a truncation.
        let d = sh(
            &dir,
            &format!("head -c {OUTPUT_MAX_BYTES} /dev/zero | tr '\\0' a"),
        )
        .await;
        assert!(!d.truncated);
        assert_eq!(d.output.len(), OUTPUT_MAX_BYTES);
    }

    #[tokio::test]
    async fn output_that_is_not_utf8_is_decoded_lossily() {
        let (_tmp, dir) = workdir();
        let d = sh(&dir, "printf 'a\\377b'").await;
        assert_eq!(d.output, "a\u{fffd}b");
    }

    #[tokio::test]
    async fn a_command_killed_by_a_signal_is_signaled() {
        let (_tmp, dir) = workdir();
        let d = sh(&dir, "echo before; kill -9 $$").await;
        assert_eq!(
            (d.state, d.exit_code, d.signal),
            (ExecState::Signaled, None, Some(libc::SIGKILL))
        );
        assert_eq!(d.output, "before\n");
    }

    #[tokio::test]
    async fn a_command_past_its_deadline_is_timed_out_and_nothing_of_it_survives() {
        let (_tmp, dir) = workdir();
        let started = Instant::now();
        // A background job (a grandchild of the runner) and the shell's own
        // foreground child; both outlive the 1 s deadline by far.
        let d = exec(
            &ExecSlots::default(),
            spec_in(
                &dir,
                "sleep 60 & echo $! > bg.pid; echo $$ > sh.pid; echo started; sleep 60",
                Some(1),
            ),
        )
        .await
        .unwrap();
        assert_eq!(d.state, ExecState::TimedOut);
        assert_eq!(d.exit_code, None);
        assert_eq!(d.signal, Some(libc::SIGTERM), "TERM was enough");
        assert_eq!(d.output, "started\n", "the output so far is returned");
        assert!(d.duration_ms >= 1000, "duration {}", d.duration_ms);
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the deadline, not the command, ended the request"
        );
        let bg = pid_in(&dir.join("bg.pid")).expect("background pid");
        let shell = pid_in(&dir.join("sh.pid")).expect("shell pid");
        eventually("the shell is gone", || process_over(shell)).await;
        eventually("the background job is gone", || process_over(bg)).await;
    }

    #[tokio::test]
    async fn a_command_that_ignores_term_is_killed_after_the_grace() {
        let (_tmp, dir) = workdir();
        // An ignored signal stays ignored across exec, so `sleep` ignores
        // TERM as well and only KILL ends the group.
        let d = exec(
            &ExecSlots::default(),
            spec_in(&dir, "trap '' TERM; echo $$ > sh.pid; sleep 60", Some(1)),
        )
        .await
        .unwrap();
        assert_eq!(d.state, ExecState::TimedOut);
        assert_eq!(d.signal, Some(libc::SIGKILL));
        assert!(d.duration_ms >= 1000 + TERM_GRACE.as_millis() as u64);
        let shell = pid_in(&dir.join("sh.pid")).expect("shell pid");
        eventually("the shell is gone", || process_over(shell)).await;
    }

    #[tokio::test]
    async fn a_background_job_does_not_outlive_the_reply() {
        let (_tmp, dir) = workdir();
        // The job gave up the pipe, so the request ends with the shell.
        let d = sh(
            &dir,
            "sleep 60 >/dev/null 2>&1 & echo $! > bg.pid; echo done",
        )
        .await;
        assert_eq!((d.state, d.exit_code), (ExecState::Exited, Some(0)));
        assert_eq!(d.output, "done\n");
        let bg = pid_in(&dir.join("bg.pid")).expect("background pid");
        eventually("the background job is gone", || process_over(bg)).await;
    }

    #[tokio::test]
    async fn a_shell_that_is_not_on_path_is_shell_not_found_and_nothing_runs() {
        let (_tmp, dir) = workdir();
        let empty = tempfile::tempdir().unwrap();
        let slots = ExecSlots::default();
        let mut spec = spec_in(&dir, "echo ran > marker", None);
        spec.path_env = empty.path().as_os_str().to_os_string();
        let d = exec(&slots, spec).await.unwrap();
        assert_eq!(d, not_run(ExecState::ShellNotFound));
        assert!(!dir.join("marker").exists(), "nothing was spawned");
        assert_eq!(slots.in_use(), 0, "the slot is given back");
    }

    #[tokio::test]
    async fn a_missing_working_directory_is_refused() {
        let (_tmp, dir) = workdir();
        let err = exec(
            &ExecSlots::default(),
            spec_in(&dir.join("gone"), "echo hi", None),
        )
        .await
        .expect_err("no such directory");
        assert_eq!(err.code(), "not-found");
    }

    #[tokio::test]
    async fn an_invalid_command_is_refused_before_a_slot_is_taken() {
        let (_tmp, dir) = workdir();
        let slots = ExecSlots::default();
        let err = exec(&slots, spec_in(&dir, "echo a\necho b", None))
            .await
            .expect_err("two lines");
        assert_eq!(err.code(), "bad-request");
        assert_eq!(slots.in_use(), 0);
    }

    #[tokio::test]
    async fn the_third_concurrent_command_is_busy() {
        let (_tmp, dir) = workdir();
        let slots = ExecSlots::default();
        let mut held = Vec::new();
        for n in 0..MAX_CONCURRENT {
            let (slots, spec) = (
                slots.clone(),
                spec_in(&dir, &format!("echo $$ > {n}.pid; sleep 60"), None),
            );
            held.push(tokio::spawn(async move { exec(&slots, spec).await }));
        }
        eventually("both commands are running", || {
            (0..MAX_CONCURRENT).all(|n| pid_in(&dir.join(format!("{n}.pid"))).is_some())
        })
        .await;
        assert_eq!(slots.in_use(), MAX_CONCURRENT);

        let started = Instant::now();
        let d = exec(&slots, spec_in(&dir, "echo ran > marker", None))
            .await
            .unwrap();
        assert_eq!(d, not_run(ExecState::Busy));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "busy is immediate"
        );
        assert!(!dir.join("marker").exists(), "a busy request runs nothing");

        // Dropping the two requests ends their commands and frees the slots.
        for h in &held {
            h.abort();
        }
        eventually("the slots are free again", || slots.in_use() == 0).await;
        for n in 0..MAX_CONCURRENT {
            let pid = pid_in(&dir.join(format!("{n}.pid"))).unwrap();
            assert!(
                process_over(pid),
                "a freed slot means the command was reaped"
            );
        }
        let d = exec(&slots, spec_in(&dir, "echo again", None))
            .await
            .unwrap();
        assert_eq!(d.output, "again\n");
    }

    #[tokio::test]
    async fn dropping_the_request_kills_and_reaps_the_whole_group() {
        let (_tmp, dir) = workdir();
        let slots = ExecSlots::default();
        let request = exec(
            &slots,
            spec_in(
                &dir,
                "sleep 60 & echo $! > bg.pid; echo $$ > sh.pid; sleep 60",
                None,
            ),
        );
        tokio::select! {
            _ = request => panic!("the command cannot have ended"),
            () = eventually("the command is running", || {
                pid_in(&dir.join("bg.pid")).is_some() && pid_in(&dir.join("sh.pid")).is_some()
            }) => {}
        }
        // The request future is dropped here, long before the deadline.
        let bg = pid_in(&dir.join("bg.pid")).unwrap();
        let shell = pid_in(&dir.join("sh.pid")).unwrap();
        eventually("the slot is free", || slots.in_use() == 0).await;
        assert!(
            process_over(shell),
            "the shell was reaped before the slot freed"
        );
        eventually("the background job is gone", || process_over(bg)).await;
    }

    #[tokio::test]
    async fn only_the_pane_allow_list_reaches_the_command() {
        const HIDDEN: &str = "KB_TERM_EXEC_TEST_NOT_ALLOWED";
        std::env::set_var(HIDDEN, "leak");
        assert!(std::env::var_os(HIDDEN).is_some(), "the runner has it");
        assert!(!profiles::env::is_allowed_name(HIDDEN));
        assert!(pane_env().iter().all(|(k, _)| k != HIDDEN));
        let (_tmp, dir) = workdir();
        let d = sh(
            &dir,
            "echo \"[${KB_TERM_EXEC_TEST_NOT_ALLOWED}]\"; echo \"[${PATH}]\"",
        )
        .await;
        let mut lines = d.output.lines();
        assert_eq!(lines.next(), Some("[]"), "not on the allow-list");
        assert_eq!(
            lines.next().map(str::to_string),
            Some(format!("[{}]", std::env::var("PATH").unwrap())),
            "an allow-listed name is passed on"
        );
        // Nothing but allow-listed names is exported to the command.
        let d = sh(&dir, "env").await;
        for line in d.output.lines() {
            let name = line.split('=').next().unwrap_or_default();
            // A shell sets and exports these four by itself.
            let own = matches!(name, "PWD" | "OLDPWD" | "SHLVL" | "_");
            assert!(
                own || profiles::env::is_allowed_name(name),
                "unexpected variable in the command's environment: {name}"
            );
        }
    }

    /// The op through a real runner socket: a runner whose stand-in tmux
    /// reports `dir` as the launch cwd of terminal `abcd1234`.
    mod through_the_runner {
        use super::*;
        use crate::runner::server::{bind_runner_socket, serve};
        use crate::runner::supervisor::DirectSupervisor;
        use crate::runner::Runner;
        use serde_json::{json, Value};
        use std::os::unix::fs::PermissionsExt;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::UnixStream;

        struct Served {
            _root: tempfile::TempDir,
            runner: Arc<Runner<DirectSupervisor>>,
            sock: PathBuf,
            _stop: tokio::sync::broadcast::Sender<()>,
        }

        fn serve_with_cwd(cwd: &Path) -> Served {
            let root = tempfile::tempdir().unwrap();
            let script = root.path().join("tmux.sh");
            std::fs::write(
                &script,
                format!(
                    "#!/bin/sh\ncase \"$*\" in\n*@kb_cwd*) printf '%s\\n' '{}' ;;\nesac\nexit 0\n",
                    cwd.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            let cfg = crate::runner::config::RunnerConfig::test_config(
                root.path().join("run"),
                script.to_string_lossy().into_owned(),
                PathBuf::from("/dev/null"),
            );
            let runner = Arc::new(Runner::direct(cfg));
            std::fs::create_dir_all(runner.sessions_dir()).unwrap();
            std::fs::write(runner.sessions_dir().join("abcd1234.sock"), b"").unwrap();
            let sock = root.path().join("runner.sock");
            let listener = bind_runner_socket(&sock).unwrap();
            let (stop, rx) = tokio::sync::broadcast::channel::<()>(1);
            tokio::spawn(serve(runner.clone(), listener, sock.clone(), rx));
            Served {
                _root: root,
                runner,
                sock,
                _stop: stop,
            }
        }

        async fn send(stream: &mut UnixStream, request: &Value) {
            let mut line = request.to_string();
            line.push('\n');
            stream.write_all(line.as_bytes()).await.unwrap();
        }

        async fn call(sock: &Path, request: Value) -> Value {
            let mut stream = UnixStream::connect(sock).await.unwrap();
            send(&mut stream, &request).await;
            let mut line = String::new();
            tokio::time::timeout(
                Duration::from_secs(20),
                BufReader::new(stream).read_line(&mut line),
            )
            .await
            .expect("the runner answers")
            .unwrap();
            serde_json::from_str(&line).expect("a json reply")
        }

        #[tokio::test]
        async fn exec_answers_the_contract_reply_in_the_launch_cwd() {
            let (_tmp, dir) = workdir();
            let served = serve_with_cwd(&dir);
            let reply = call(&served.sock, json!({"op": "exec", "id": "abcd1234"})).await;
            assert_eq!(reply["code"], "bad-request", "missing fields: {reply}");

            let reply = call(
                &served.sock,
                json!({"op": "exec", "id": "abcd1234", "command": "pwd -P; exit 2", "shell": "sh"}),
            )
            .await;
            assert_eq!(reply["status"], "ok", "{reply}");
            let data = &reply["data"];
            assert_eq!(data["state"], "exited");
            assert_eq!(data["exit_code"], 2);
            assert_eq!(data["signal"], Value::Null);
            assert_eq!(data["output"], format!("{}\n", dir.display()));
            assert_eq!(data["truncated"], false);
            assert!(data["duration_ms"].is_u64());
            assert_eq!(
                data.as_object().unwrap().len(),
                6,
                "every field is always present, and no other"
            );
        }

        #[tokio::test]
        async fn exec_refuses_an_invalid_command_and_an_unknown_terminal() {
            let (_tmp, dir) = workdir();
            let served = serve_with_cwd(&dir);
            for command in ["", "  ", "a\nb"] {
                let reply = call(
                    &served.sock,
                    json!({"op": "exec", "id": "abcd1234", "command": command, "shell": "sh"}),
                )
                .await;
                assert_eq!(reply["code"], "bad-request", "{command:?}: {reply}");
            }
            // The command is judged first: an invalid one is `bad-request`
            // even for a terminal that does not exist.
            let reply = call(
                &served.sock,
                json!({"op": "exec", "id": "ffff0000", "command": " ", "shell": "sh"}),
            )
            .await;
            assert_eq!(reply["code"], "bad-request");
            let reply = call(
                &served.sock,
                json!({"op": "exec", "id": "ffff0000", "command": "echo ran > marker", "shell": "sh"}),
            )
            .await;
            assert_eq!(reply["code"], "not-found", "{reply}");
            let reply = call(
                &served.sock,
                json!({"op": "exec", "id": "abcd1234", "command": "ls", "shell": "fish"}),
            )
            .await;
            assert_eq!(reply["code"], "bad-request", "a closed shell set: {reply}");
            assert!(!dir.join("marker").exists());
            assert_eq!(served.runner.exec_slots.in_use(), 0);
        }

        #[tokio::test]
        async fn a_closed_connection_ends_the_command_it_asked_for() {
            let (_tmp, dir) = workdir();
            let served = serve_with_cwd(&dir);
            let mut stream = UnixStream::connect(&served.sock).await.unwrap();
            send(
                &mut stream,
                &json!({
                    "op": "exec",
                    "id": "abcd1234",
                    "command": "sleep 60 & echo $! > bg.pid; echo $$ > sh.pid; sleep 60",
                    "shell": "sh",
                    "timeout_secs": 120,
                }),
            )
            .await;
            eventually("the command is running", || {
                pid_in(&dir.join("bg.pid")).is_some() && pid_in(&dir.join("sh.pid")).is_some()
            })
            .await;
            assert_eq!(served.runner.exec_slots.in_use(), 1);
            drop(stream);
            eventually("the slot is free", || {
                served.runner.exec_slots.in_use() == 0
            })
            .await;
            let shell = pid_in(&dir.join("sh.pid")).unwrap();
            let bg = pid_in(&dir.join("bg.pid")).unwrap();
            assert!(process_over(shell), "the shell was reaped");
            eventually("the background job is gone", || process_over(bg)).await;
        }

        #[tokio::test]
        async fn a_connection_that_stays_open_gets_its_reply_and_serves_the_next_request() {
            let (_tmp, dir) = workdir();
            let served = serve_with_cwd(&dir);
            let stream = UnixStream::connect(&served.sock).await.unwrap();
            let (read, mut write) = stream.into_split();
            let mut reader = BufReader::new(read);
            for (n, command) in ["echo first", "echo second"].into_iter().enumerate() {
                let mut line =
                    json!({"v": 1, "op": "exec", "id": "abcd1234", "command": command, "shell": "sh"})
                        .to_string();
                line.push('\n');
                write.write_all(line.as_bytes()).await.unwrap();
                let mut reply = String::new();
                tokio::time::timeout(Duration::from_secs(20), reader.read_line(&mut reply))
                    .await
                    .expect("the runner answers")
                    .unwrap();
                let reply: Value = serde_json::from_str(&reply).unwrap();
                let want = if n == 0 { "first\n" } else { "second\n" };
                assert_eq!(reply["data"]["output"], want, "{reply}");
            }
        }
    }
}
