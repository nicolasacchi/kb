//! The `exec` op (EXEC): run ONE command line on the host, in a session's
//! launch working directory, outside the harness.
//!
//! **What runs.** `<shell> -c <command>`, where the shell is `sh`, `bash`
//! or `zsh` looked up on the runner's own PATH (absolute directories only)
//! and resolved to an absolute path; a shell that is not there is the
//! `shell-not-found` state and nothing is spawned. The shell is never a
//! login or interactive one, so `sh` and `bash` read no startup file. zsh
//! reads `~/.zshenv` on every start, so it is started with `-f` before
//! `-c` (NO_RCS: no user startup file is read); zsh itself always reads
//! the system-wide `/etc/zshenv` first and that cannot be switched off.
//! The command is the single argument after `-c`: one that begins with
//! `-` is taken by the shell as options, and the shell refuses it by
//! itself without running anything. The environment is cleared and
//! rebuilt from the pane allow-list ([`profiles::env::ALLOWED`], the names
//! a launched pane copies from the runner): nothing else of the runner's
//! environment reaches the command, and no harness identity (`KB_TERM_ID`,
//! profile knobs) is added, because the command is not the harness. The working
//! directory is the session's LAUNCH cwd. stdin is `/dev/null`; stdout and
//! stderr are the two ends of ONE pipe, so the output is interleaved as a
//! terminal would show it. The child leads a new session (`setsid`): its
//! own process group and no controlling terminal.
//!
//! **Limits.** The command line is validated before anything is spawned
//! ([`validate_command`]: not empty, at most [`COMMAND_MAX_BYTES`], one
//! line, no control character but tab and none of the invisible or
//! direction-changing characters [`is_refused_char`] names). The deadline is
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
//! group, so the signal cannot reach a stranger), so a background job the
//! command left in its group does not outlive the reply, unless it is one
//! a signal cannot end.
//!
//! **What a signal cannot end.** A process the runner's user cannot signal
//! is not ended by any of this: one that changed user (`sudo`, a setuid
//! program) is never delivered the runner's `SIGTERM` or `SIGKILL`, and
//! one that left the group or the session (a daemon) is never sent them.
//! Such a process runs on after the reply. When it is the shell itself
//! (the command replaced the shell with it), the reply is still bounded:
//! after the final `SIGKILL` the shell gets [`REAP_GRACE`] to be
//! collected, then the reply goes out as `timed-out` (signal `SIGKILL`)
//! and the shell is handed to a detached reaper thread. That thread keeps
//! the shell's concurrency slot until the process exits by itself, so the
//! cap keeps counting what is really
//! alive. The output pipe is closed at the hand-over: a later write fails
//! instead of blocking on a pipe nobody reads.
//!
//! **A request that goes away.** The child is driven on a blocking worker
//! (as `fs_diff` drives git), so dropping the request future would not
//! stop it by itself. The future therefore owns a guard whose drop raises
//! a cancel flag; the worker checks it on every tick, ends the group the
//! same way the deadline does and reaps the shell. The connection handler
//! (`server`) races an `exec` dispatch against its peer hanging up and
//! drops the future when the peer goes first, so a command never outlives
//! the connection that asked for it. A graceful runner stop drops the
//! same futures. The concurrency slot belongs to the spawned shell, not
//! to the future: it is free again only once the shell is really reaped.
//! A runner that is killed outright cannot do any of this and leaves a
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
/// budget for one request is the deadline plus this plus [`REAP_GRACE`].
pub const TERM_GRACE: Duration = Duration::from_secs(1);

/// How long the shell gets to be collected after the final `SIGKILL`
/// before the reply goes out without it (a shell the runner's user cannot
/// signal would otherwise hold the request for as long as it lives).
pub const REAP_GRACE: Duration = Duration::from_secs(2);

/// Longest wait between two looks at the cancel flag and the deadline.
const TICK: Duration = Duration::from_millis(20);

/// Poll interval for the shell's exit once the pipe is at end of file.
const EXIT_TICK: Duration = Duration::from_millis(5);

/// Most reads spent on what is still buffered in the pipe after the group
/// was killed (64 reads of 16 KiB cover the largest default pipe).
const FINAL_READS: usize = 64;

/// Whether `c` may not appear in a command. The list has a twin in the
/// daemon (`kb-server`, `terminal::exec`, `is_refused_char`) and another
/// in the web app's confirm line; the three must stay identical, so the
/// runner is never handed a command the confirm line would not show
/// faithfully.
///
/// Refused: every control character except tab (so no newline, carriage
/// return or NUL: one line), and the characters that change how a line
/// reads without being seen:
/// - the line and paragraph separators U+2028 and U+2029;
/// - the direction marks U+200E, U+200F and U+061C, the embeddings and
///   overrides U+202A..=U+202E, the isolates U+2066..=U+2069 and the old
///   format characters U+206A..=U+206F;
/// - what has no width: the soft hyphen U+00AD, U+034F, U+17B4, U+17B5,
///   U+180E, U+200B..=U+200D, U+2060..=U+2065, U+FEFF, the marks
///   U+FFF0..=U+FFFB, U+1BCA0..=U+1BCA3 and U+1D173..=U+1D17A;
/// - what looks like a space and is none to a shell: U+00A0, U+1680,
///   U+2000..=U+200A, U+202F, U+205F, U+3000, the fillers U+115F, U+1160,
///   U+3164 and U+FFA0, and the empty Braille cell U+2800;
/// - the variation selectors (U+180B..=U+180F, U+FE00..=U+FE0F) and the tag
///   block with the selectors behind it, U+E0000..=U+E0FFF.
///
/// That is every `Default_Ignorable_Code_Point` and every space but U+0020: the
/// web app's test walks all of Unicode for it.
pub fn is_refused_char(c: char) -> bool {
    (c.is_control() && c != '\t')
        || matches!(
            c,
            '\u{00A0}'
                | '\u{00AD}'
                | '\u{034F}'
                | '\u{061C}'
                | '\u{115F}'..='\u{1160}'
                | '\u{1680}'
                | '\u{17B4}'..='\u{17B5}'
                | '\u{180B}'..='\u{180F}'
                | '\u{2000}'..='\u{200F}'
                | '\u{2028}'..='\u{202F}'
                | '\u{205F}'..='\u{206F}'
                | '\u{2800}'
                | '\u{3000}'
                | '\u{3164}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FEFF}'
                | '\u{FFA0}'
                | '\u{FFF0}'..='\u{FFFB}'
                | '\u{1BCA0}'..='\u{1BCA3}'
                | '\u{1D173}'..='\u{1D17A}'
                | '\u{E0000}'..='\u{E0FFF}'
        )
}

/// Refuse a command line the contract does not allow: empty after
/// trimming, over [`COMMAND_MAX_BYTES`], or carrying a character
/// [`is_refused_char`] names. The refusal never quotes the command.
pub fn validate_command(command: &str) -> Result<(), RunnerError> {
    if command.trim().is_empty() {
        return Err(RunnerError::BadRequest("a command is required".to_string()));
    }
    if command.len() > COMMAND_MAX_BYTES {
        return Err(RunnerError::BadRequest(format!(
            "the command exceeds {COMMAND_MAX_BYTES} bytes"
        )));
    }
    if command.chars().any(is_refused_char) {
        return Err(RunnerError::BadRequest(
            "the command must be one line with no control or invisible characters".to_string(),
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
    // The slot goes to the worker, not the request: it is free only once
    // the shell is reaped, even when the request went away first.
    tokio::task::spawn_blocking(move || run(&spec, &cancel, slot))
        .await
        .map_err(|_| RunnerError::Internal("exec task failed".to_string()))?
}

/// The arguments that come before the command line. zsh gets `-f`
/// (NO_RCS) so it reads no user startup file, as `sh -c` and `bash -c`
/// read none.
fn shell_args(shell: ExecShell) -> &'static [&'static str] {
    match shell {
        ExecShell::Sh | ExecShell::Bash => &["-c"],
        ExecShell::Zsh => &["-f", "-c"],
    }
}

/// Look `shell` up in `path_env` (an executable regular file).
fn find_shell(shell: ExecShell, path_env: &OsStr) -> Option<PathBuf> {
    on_path(shell.as_str(), path_env)
}

/// The program `name` in `path_env`: an executable regular file.
pub(crate) fn on_path(name: &str, path_env: &OsStr) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(path_env)
        // A relative or empty PATH entry would resolve against the runner's
        // own cwd: only absolute directories are searched.
        .filter(|d| d.is_absolute())
        .map(|d| d.join(name))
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

/// The spawned shell and the concurrency slot it occupies. The slot is
/// given back when this value drops, which is never before the shell has
/// been reaped.
struct Shell {
    child: Child,
    /// The shell's pid, which is also its process group and session id.
    pgid: libc::pid_t,
    reaped: bool,
    _slot: ExecSlot,
}

impl Shell {
    /// Send `sig` to the group and collect the shell if it is over within
    /// `grace`. `None` with `reaped` still false means the shell is still
    /// running: the signal did not end it.
    fn signal_and_reap(&mut self, sig: libc::c_int, grace: Duration) -> Option<ExitStatus> {
        // Before the wait: an unreaped shell keeps its pid, so the group id
        // cannot have been handed to another process yet.
        let pgid = self.pgid;
        signal_group(pgid, sig);
        if !wait_until(grace, EXIT_TICK, || shell_ended(pgid)) {
            return None;
        }
        let status = self.child.wait().ok();
        self.reaped = true;
        status
    }

    /// Wait for the shell however long it takes. `reaped` is set through
    /// `&mut self` because `Drop` is its reader: a reaped shell must not be
    /// signalled again, its group id may already belong to another process.
    fn wait_to_the_end(&mut self) {
        let _ = self.child.wait();
        self.reaped = true;
    }

    /// Let go of the shell once the reply is decided. A reaped shell frees
    /// its slot here. One that is still running goes to a detached thread
    /// that waits for it, so the slot stays taken for as long as the
    /// process lives and nobody else waits on it.
    fn release(self) {
        if self.reaped {
            return;
        }
        let mut shell = self;
        // A failed spawn drops the closure, and with it the shell, on this
        // thread: the wait then happens here instead.
        let _ = std::thread::Builder::new()
            .name("kb-exec-reaper".to_string())
            .spawn(move || shell.wait_to_the_end());
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        // An early return or a panic between spawn and reap must not leave
        // the command behind or free its slot while it runs.
        if !self.reaped {
            signal_group(self.pgid, libc::SIGKILL);
            let _ = self.child.wait();
        }
    }
}

/// A spawned command: the shell, its output pipe and what was read so far.
struct Running {
    shell: Shell,
    pipe: PipeReader,
    /// False once the pipe reached end of file (or failed).
    open: bool,
    out: Vec<u8>,
    truncated: bool,
    chunk: Vec<u8>,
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
            } else if shell_ended(self.shell.pgid) {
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
        signal_group(self.shell.pgid, libc::SIGTERM);
        if self.pump(Instant::now() + TERM_GRACE, None) == Pumped::Ended {
            libc::SIGTERM
        } else {
            signal_group(self.shell.pgid, libc::SIGKILL);
            libc::SIGKILL
        }
    }

    /// Kill whatever is left of the group, reap the shell if it can be
    /// (within [`REAP_GRACE`]) and take the output still buffered in the
    /// pipe.
    fn reap(&mut self) -> Option<ExitStatus> {
        let status = self.shell.signal_and_reap(libc::SIGKILL, REAP_GRACE);
        for _ in 0..FINAL_READS {
            if !self.open || !readable(&self.pipe, Duration::ZERO) {
                break;
            }
            self.read_once();
        }
        status
    }
}

/// Spawn the command and drive it to its end, holding `slot` for as long
/// as the shell is alive. Blocking: run it off the async workers.
fn run(spec: &ExecSpec, cancel: &AtomicBool, slot: ExecSlot) -> Result<ExecData, RunnerError> {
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
    cmd.args(shell_args(spec.shell))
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
        shell: Shell {
            pgid: child.id() as libc::pid_t,
            child,
            reaped: false,
            _slot: slot,
        },
        pipe,
        open: true,
        out: Vec::new(),
        truncated: false,
        chunk: vec![0u8; 16 * 1024],
    };

    let ended = running.pump(started + spec.timeout, Some(cancel));
    let forced = match ended {
        Pumped::Ended => None,
        Pumped::Deadline | Pumped::Cancelled => Some(running.terminate()),
    };
    let status = running.reap();
    let duration_ms = started.elapsed().as_millis() as u64;
    let Running {
        shell: spawned,
        pipe,
        out,
        truncated,
        ..
    } = running;
    // Nobody reads the output any more: a process that outlives the reply
    // gets a failed write instead of blocking on a full pipe.
    drop(pipe);
    // A shell the kill did not end (only possible after the deadline or a
    // cancel, so the state is already `timed-out`) keeps its slot.
    spawned.release();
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
    let output = String::from_utf8(out)
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
    Ok(ExecData {
        state,
        exit_code,
        signal,
        output,
        truncated,
        duration_ms,
    })
}

/// Poll `done` every `tick` until it holds or `grace` has passed. `done`
/// is asked at least once, and once more when the grace runs out.
fn wait_until(grace: Duration, tick: Duration, mut done: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + grace;
    loop {
        if done() {
            return true;
        }
        let now = Instant::now();
        if now >= until {
            return false;
        }
        std::thread::sleep((until - now).min(tick));
    }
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

    /// The invisible and direction-changing characters the web app's
    /// confirm line and the daemon refuse are refused here too: every code
    /// point of every range, at the start, inside and at the end of a
    /// command, and the neighbours just outside each range still pass.
    #[test]
    fn invisible_and_direction_changing_characters_are_refused() {
        // (first, last, the code point just below, the one just above);
        // `None` where the neighbour is a control character.
        let ranges: [(u32, u32, Option<u32>, Option<u32>); 21] = [
            (0x00A0, 0x00A0, None, Some(0x00A1)),
            (0x00AD, 0x00AD, Some(0x00AC), Some(0x00AE)),
            (0x034F, 0x034F, Some(0x034E), Some(0x0350)),
            (0x061C, 0x061C, Some(0x061B), Some(0x061D)),
            (0x115F, 0x1160, Some(0x115E), Some(0x1161)),
            (0x1680, 0x1680, Some(0x167F), Some(0x1681)),
            (0x17B4, 0x17B5, Some(0x17B3), Some(0x17B6)),
            (0x180B, 0x180F, Some(0x180A), Some(0x1810)),
            (0x2000, 0x200F, Some(0x1FFF), Some(0x2010)),
            (0x2028, 0x202F, Some(0x2027), Some(0x2030)),
            (0x205F, 0x206F, Some(0x205E), Some(0x2070)),
            (0x2800, 0x2800, Some(0x27FF), Some(0x2801)),
            (0x3000, 0x3000, Some(0x2FFF), Some(0x3001)),
            (0x3164, 0x3164, Some(0x3163), Some(0x3165)),
            (0xFE00, 0xFE0F, Some(0xFDFF), Some(0xFE10)),
            (0xFEFF, 0xFEFF, Some(0xFEFE), Some(0xFF00)),
            (0xFFA0, 0xFFA0, Some(0xFF9F), Some(0xFFA1)),
            (0xFFF0, 0xFFFB, Some(0xFFEF), Some(0xFFFC)),
            (0x1BCA0, 0x1BCA3, Some(0x1BC9F), Some(0x1BCA4)),
            (0x1D173, 0x1D17A, Some(0x1D172), Some(0x1D17B)),
            (0xE0000, 0xE0FFF, Some(0xDFFFF), Some(0xE1000)),
        ];
        for (first, last, below, above) in ranges {
            for cp in first..=last {
                let c = char::from_u32(cp).unwrap();
                assert!(is_refused_char(c), "U+{cp:04X}");
                for command in [format!("{c}ls"), format!("l{c}s"), format!("ls{c}")] {
                    let err = validate_command(&command).expect_err("must be refused");
                    assert_eq!(err.code(), "bad-request", "U+{cp:04X}");
                    assert_eq!(
                        err.message(),
                        "the command must be one line with no control or invisible characters",
                        "U+{cp:04X}"
                    );
                }
            }
            for cp in [below, above].into_iter().flatten() {
                let c = char::from_u32(cp).unwrap();
                assert!(!is_refused_char(c), "U+{cp:04X} is outside the list");
                assert!(validate_command(&format!("l{c}s")).is_ok(), "U+{cp:04X}");
            }
        }
        // Control characters keep their rule, and ordinary text of any
        // script passes.
        assert!(!is_refused_char('\t'));
        for c in ['\n', '\r', '\0', '\u{1b}', '\u{7f}', '\u{85}', '\u{9f}'] {
            assert!(is_refused_char(c), "{c:?}");
        }
        for ok in [
            "echo h\u{e9}llo",
            "echo \u{4f60}\u{597d}",
            "echo \u{5e9}\u{5dc}\u{5d5}\u{5dd}",
            "echo \u{1F600}",
            "a\tb",
        ] {
            assert!(validate_command(ok).is_ok(), "{ok:?}");
        }
    }

    #[test]
    fn zsh_starts_with_no_rcs_and_every_shell_takes_the_command_after_dash_c() {
        assert_eq!(shell_args(ExecShell::Sh), ["-c"]);
        assert_eq!(shell_args(ExecShell::Bash), ["-c"]);
        assert_eq!(shell_args(ExecShell::Zsh), ["-f", "-c"]);
    }

    /// The argv each shell is really started with, read back from a
    /// stand-in program of that name that prints its arguments.
    #[tokio::test]
    async fn the_shell_is_started_with_its_flags_and_the_command_as_one_argument() {
        use std::os::unix::fs::PermissionsExt;
        let (_tmp, dir) = workdir();
        let bin = tempfile::tempdir().unwrap();
        for name in ["sh", "bash", "zsh"] {
            let file = bin.path().join(name);
            crate::write_script::write_script(&file, "#!/bin/sh\nprintf '<%s>\\n' \"$@\"\n")
                .unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        for (shell, command, want) in [
            (ExecShell::Sh, "echo a  b", "<-c>\n<echo a  b>\n"),
            (ExecShell::Bash, "echo a  b", "<-c>\n<echo a  b>\n"),
            (ExecShell::Zsh, "echo a  b", "<-f>\n<-c>\n<echo a  b>\n"),
            // A leading dash is not rewritten or guarded: the command is
            // still the one argument after `-c`.
            (ExecShell::Sh, "-la", "<-c>\n<-la>\n"),
            (ExecShell::Zsh, "-la", "<-f>\n<-c>\n<-la>\n"),
        ] {
            let mut spec = spec_in(&dir, command, None);
            spec.shell = shell;
            spec.path_env = bin.path().as_os_str().to_os_string();
            let d = exec(&ExecSlots::default(), spec).await.unwrap();
            assert_eq!(d.output, want, "{shell:?} {command:?}");
            assert_eq!(d.exit_code, Some(0));
        }
    }

    #[test]
    fn the_reap_wait_is_bounded_by_its_grace() {
        // Already over: answered at once, asked once.
        let mut asked = 0;
        let started = Instant::now();
        assert!(wait_until(
            Duration::from_secs(30),
            Duration::from_millis(5),
            || {
                asked += 1;
                true
            }
        ));
        assert_eq!(asked, 1);
        assert!(started.elapsed() < Duration::from_secs(5));

        // Over after a few ticks: answered then, well inside the grace.
        let mut asked = 0;
        let started = Instant::now();
        assert!(wait_until(
            Duration::from_secs(30),
            Duration::from_millis(5),
            || {
                asked += 1;
                asked == 4
            }
        ));
        assert_eq!(asked, 4);
        assert!(started.elapsed() < Duration::from_secs(5));

        // Never over: given up when the grace has passed, not before.
        let grace = Duration::from_millis(150);
        let started = Instant::now();
        assert!(!wait_until(grace, Duration::from_millis(5), || false));
        assert!(started.elapsed() >= grace);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// A shell the final signal does not end (signal 0 stands in for a
    /// `SIGKILL` that is never delivered, which needs another user to
    /// happen for real): the reap gives up after its grace, and the
    /// released shell keeps its slot until the process exits by itself.
    #[tokio::test]
    async fn a_shell_the_kill_does_not_end_keeps_its_slot_until_it_exits() {
        let slots = ExecSlots::default();
        let slot = slots.try_take().expect("a free slot");
        let mut cmd = Command::new("sleep");
        cmd.arg("60")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        let child = cmd.spawn().expect("sleep starts");
        let pid = child.id() as libc::pid_t;
        let mut shell = Shell {
            pgid: pid,
            child,
            reaped: false,
            _slot: slot,
        };
        let grace = Duration::from_millis(150);
        let started = Instant::now();
        assert!(shell.signal_and_reap(0, grace).is_none());
        assert!(!shell.reaped, "the process is still running");
        assert!(started.elapsed() >= grace);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the wait is bounded by the grace, not by the process"
        );
        assert!(!process_over(pid));

        // Released without being reaped: nothing blocks here, and the slot
        // stays taken while the process lives.
        let started = Instant::now();
        shell.release();
        assert!(started.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(slots.in_use(), 1, "a live process still counts");
        assert!(!process_over(pid));

        // SAFETY: a plain signal to a child this test started.
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
        eventually("the slot is free once the process is gone", || {
            slots.in_use() == 0
        })
        .await;
        assert!(process_over(pid), "the reaper collected it first");
    }

    /// A shell that is over is collected at once and frees its slot on
    /// release, with no reaper thread involved.
    #[tokio::test]
    async fn a_shell_the_kill_ends_is_reaped_and_frees_its_slot_at_once() {
        let slots = ExecSlots::default();
        let slot = slots.try_take().expect("a free slot");
        let mut cmd = Command::new("sleep");
        cmd.arg("60")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        let child = cmd.spawn().expect("sleep starts");
        let mut shell = Shell {
            pgid: child.id() as libc::pid_t,
            child,
            reaped: false,
            _slot: slot,
        };
        let started = Instant::now();
        let status = shell
            .signal_and_reap(libc::SIGKILL, REAP_GRACE)
            .expect("killed and collected");
        assert_eq!(status.signal(), Some(libc::SIGKILL));
        assert!(shell.reaped);
        assert!(
            started.elapsed() < REAP_GRACE,
            "a killed shell does not use up the grace"
        );
        assert_eq!(slots.in_use(), 1);
        shell.release();
        assert_eq!(slots.in_use(), 0);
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
            crate::write_script::write_script(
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
