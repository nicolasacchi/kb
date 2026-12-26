//! RS-U2 — the bounded, timed, process-GROUP-killed subprocess runner that
//! [`super::git::StoreGit`], [`super::cred::GhCli`] and, for every git call
//! on a configured repository, [`crate::exec`] share.
//!
//! This file spawns nothing by name: it takes an already-built
//! [`std::process::Command`] and owns only the lifecycle around it —
//!
//! * the child is started in its OWN process group (`process_group(0)`),
//!   so a timeout can `killpg` git AND every helper it forked
//!   (`git-remote-https`, `ssh`, a credential-helper shell) in one signal,
//!   rather than killing `git` and orphaning a hung `git-remote-https`;
//! * stdout and stderr are drained into BOUNDED buffers (the tail beyond
//!   the cap is read and discarded, so a chatty child can never block on a
//!   full pipe or grow daemon memory without bound). One `poll` loop serves
//!   all three pipes: a page can ask git hundreds of short questions, and a
//!   thread per pipe costs more than such a call itself;
//! * the group is killed while the child is still UNREAPED — a zombie's pid
//!   cannot be recycled, so the `killpg` can never land on an unrelated
//!   group.
//!
//! Synchronous on purpose (callers run it under `spawn_blocking` /
//! `run_blocking`, like every other git subprocess in this crate).

use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// How long a finished child's pipes may stay open (a process that left the
/// killed group still holding them) before the capture is given up.
const PIPE_DRAIN_GRACE: Duration = Duration::from_secs(2);

/// The longest a quiet child goes unlooked at, so the most a deadline or a
/// [`Watch::gone`] can be late.
pub(crate) const TICK: Duration = Duration::from_millis(25);

const CHUNK: usize = 16 * 1024;

/// Chunks taken from one pipe before the deadline is looked at again: a child
/// that never stops printing must not outrun it.
const CHUNKS_PER_LOOK: usize = 64;

/// Inputs for one [`run`].
#[derive(Debug, Clone)]
pub(crate) struct RunSpec {
    pub timeout: Duration,
    pub stdout_cap: usize,
    pub stderr_cap: usize,
    pub stdin: Option<Vec<u8>>,
}

/// Reasons, beside the deadline, to end a child early.
pub(crate) struct Watch<'a> {
    /// Nobody waits for the answer any more. Asked at least every [`TICK`].
    pub gone: &'a dyn Fn() -> bool,
    /// End the child when stdout passes its cap instead of discarding the
    /// rest: the caller has no use for a part.
    pub stop_at_cap: bool,
    /// Ask with SIGTERM first and give the group this long. For a git that
    /// writes: it removes its lock files on the way out.
    pub grace: Option<Duration>,
}

/// What a [`run`] observed. `status` is `None` only when the child had to
/// be killed: past the deadline (`timed_out`), or for a reason of the
/// caller's [`Watch`].
#[derive(Debug)]
pub(crate) struct Captured {
    pub status: Option<ExitStatus>,
    pub stdout: Vec<u8>,
    pub stdout_truncated: bool,
    pub stderr: Vec<u8>,
    pub stderr_truncated: bool,
    pub timed_out: bool,
    pub elapsed: Duration,
}

/// One output pipe of the child and what was read from it.
struct Capture<R> {
    /// `None` once the last writer has closed it.
    pipe: Option<R>,
    buf: Vec<u8>,
    cap: usize,
    truncated: bool,
}

impl<R: Read + AsRawFd> Capture<R> {
    fn open(pipe: Option<R>, cap: usize) -> std::io::Result<Self> {
        if let Some(pipe) = &pipe {
            set_nonblocking(pipe.as_raw_fd())?;
        }
        Ok(Self {
            pipe,
            buf: Vec::new(),
            cap,
            truncated: false,
        })
    }

    /// Take what the pipe holds now, never waiting for more.
    fn take(&mut self, chunk: &mut [u8]) {
        let Some(pipe) = self.pipe.as_mut() else {
            return;
        };
        for _ in 0..CHUNKS_PER_LOOK {
            match pipe.read(chunk) {
                Ok(0) => {
                    self.pipe = None;
                    return;
                }
                Ok(n) => {
                    let room = self.cap.saturating_sub(self.buf.len());
                    self.buf.extend_from_slice(&chunk[..n.min(room)]);
                    self.truncated |= n > room;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => return,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => {
                    self.pipe = None;
                    return;
                }
            }
        }
    }

    fn poll_fd(&self) -> libc::pollfd {
        poll_fd(self.pipe.as_ref(), libc::POLLIN)
    }
}

/// The child's stdin and what it has not taken yet.
struct Feed<'a> {
    pipe: Option<ChildStdin>,
    rest: &'a [u8],
}

impl Feed<'_> {
    /// Write what the pipe takes now; close it after the last byte.
    fn push(&mut self) {
        let Some(pipe) = self.pipe.as_mut() else {
            return;
        };
        while !self.rest.is_empty() {
            match pipe.write(self.rest) {
                Ok(n) if n > 0 => self.rest = &self.rest[n..],
                Err(e) if e.kind() == ErrorKind::WouldBlock => return,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                // A child that exits without reading stdin gives EPIPE; that
                // is its decision to make, not an error of ours.
                Ok(_) | Err(_) => break,
            }
        }
        self.pipe = None;
    }
}

struct Pipes<'a> {
    stdin: Feed<'a>,
    stdout: Capture<ChildStdout>,
    stderr: Capture<ChildStderr>,
}

impl<'a> Pipes<'a> {
    fn open(child: &mut Child, spec: &'a RunSpec) -> std::io::Result<Self> {
        let stdin = child.stdin.take();
        if let Some(pipe) = &stdin {
            set_nonblocking(pipe.as_raw_fd())?;
        }
        Ok(Self {
            stdin: Feed {
                pipe: stdin,
                rest: spec.stdin.as_deref().unwrap_or_default(),
            },
            stdout: Capture::open(child.stdout.take(), spec.stdout_cap)?,
            stderr: Capture::open(child.stderr.take(), spec.stderr_cap)?,
        })
    }

    fn serve(&mut self, chunk: &mut [u8]) {
        self.stdin.push();
        self.stdout.take(chunk);
        self.stderr.take(chunk);
    }

    /// Is there an output pipe that can still bring something?
    fn open_output(&self) -> bool {
        self.stdout.pipe.is_some() || self.stderr.pipe.is_some()
    }

    /// Sleep until a pipe is ready, `at_most` that long.
    fn wait(&self, at_most: Duration) {
        let mut fds = [
            poll_fd(self.stdin.pipe.as_ref(), libc::POLLOUT),
            self.stdout.poll_fd(),
            self.stderr.poll_fd(),
        ];
        let ms = libc::c_int::try_from(at_most.as_millis())
            .unwrap_or(libc::c_int::MAX)
            .max(1);
        // SAFETY: `fds` is a valid array of its own length for the call. The
        // result is not needed: a ready pipe, a timeout and a signal all
        // lead back to the caller's loop.
        unsafe {
            libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms);
        }
    }
}

/// `poll` skips a negative descriptor, which is what a closed pipe becomes.
fn poll_fd<P: AsRawFd>(pipe: Option<&P>, events: libc::c_short) -> libc::pollfd {
    libc::pollfd {
        fd: pipe.map_or(-1, |p| p.as_raw_fd()),
        events,
        revents: 0,
    }
}

fn set_nonblocking(fd: RawFd) -> std::io::Result<()> {
    // SAFETY: plain syscalls on a descriptor the caller owns.
    let rc = unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 {
            flags
        } else {
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK)
        }
    };
    if rc < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// SIGKILL every process in the group led by `pgid`.
fn kill_group(pgid: u32) {
    signal_group(pgid, libc::SIGKILL);
}

fn signal_group(pgid: u32, signal: libc::c_int) {
    let Ok(pgid) = libc::pid_t::try_from(pgid) else {
        return;
    };
    if pgid <= 1 {
        return; // never signal init / "every process we can"
    }
    // SAFETY: plain syscall; a stale/absent group just returns ESRCH.
    unsafe {
        libc::killpg(pgid, signal);
    }
}

/// Has `pid` exited? Leaves it unreaped (`WNOWAIT`).
fn exited_unreaped(pid: u32) -> std::io::Result<bool> {
    let id = libc::id_t::try_from(pid)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "pid out of range"))?;
    loop {
        // SAFETY: zeroed siginfo_t is a valid out-buffer for waitid.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: plain syscall on our own child; WNOWAIT leaves it
        // waitable for `Child::wait`.
        let rc = unsafe {
            libc::waitid(
                libc::P_PID,
                id,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if rc == 0 {
            // SAFETY: waitid filled `info`; si_pid is 0 when nothing exited.
            return Ok(unsafe { info.si_pid() } != 0);
        }
        let e = std::io::Error::last_os_error();
        if e.kind() != std::io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// Why [`attend`] stopped looking at the child, which is still unreaped.
#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    Exited,
    TimedOut,
    /// A reason of the caller's [`Watch`].
    Stopped,
}

fn attend(
    pid: u32,
    pipes: &mut Pipes<'_>,
    deadline: Instant,
    watch: &Watch<'_>,
    chunk: &mut [u8],
) -> std::io::Result<End> {
    let mut pause = Duration::from_micros(100);
    loop {
        pipes.serve(chunk);
        if exited_unreaped(pid)? {
            return Ok(End::Exited);
        }
        if (watch.stop_at_cap && pipes.stdout.truncated) || (watch.gone)() {
            return Ok(End::Stopped);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(End::TimedOut);
        }
        if pipes.open_output() {
            pipes.wait(TICK.min(left));
        } else {
            // Both closed: it is about to exit, and `poll` has nothing left
            // to say when.
            std::thread::sleep(pause.min(left));
            pause = (pause * 2).min(TICK);
        }
    }
}

/// Spawn `cmd` in a fresh process group and run it to completion or to
/// `spec.timeout`, whichever comes first. Overwrites `cmd`'s stdio.
pub(crate) fn run(cmd: &mut Command, spec: &RunSpec) -> std::io::Result<Captured> {
    run_watched(
        cmd,
        spec,
        &Watch {
            gone: &|| false,
            stop_at_cap: false,
            grace: None,
        },
    )
}

/// [`run`] with the further reasons of `watch` to end the child early.
pub(crate) fn run_watched(
    cmd: &mut Command,
    spec: &RunSpec,
    watch: &Watch<'_>,
) -> std::io::Result<Captured> {
    use std::os::unix::process::CommandExt;
    cmd.process_group(0)
        .stdin(if spec.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let start = Instant::now();
    let mut child: Child = cmd.spawn()?;
    let pgid = child.id();
    let mut pipes = match Pipes::open(&mut child, spec) {
        Ok(pipes) => pipes,
        Err(e) => {
            // Never leak a child: kill and reap before reporting.
            kill_group(pgid);
            let _ = child.wait();
            return Err(e);
        }
    };

    let mut chunk = [0u8; CHUNK];
    let end = attend(pgid, &mut pipes, start + spec.timeout, watch, &mut chunk);
    if let (Ok(End::TimedOut | End::Stopped), Some(grace)) = (&end, watch.grace) {
        signal_group(pgid, libc::SIGTERM);
        let until = Instant::now() + grace;
        while matches!(exited_unreaped(pgid), Ok(false)) && Instant::now() < until {
            // A full pipe must not hold it while it cleans up.
            pipes.serve(&mut chunk);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    // `exited_unreaped` observes the exit WITHOUT reaping (WNOWAIT), so
    // the leader is a zombie holding its pid — and therefore the group id
    // — whenever we `killpg`: the signal can never land on a recycled
    // group. The group is killed on EVERY path (timeout, normal exit,
    // wait error) so no descendant outlives the call.
    kill_group(pgid);
    let status = child.wait();

    let until = Instant::now() + PIPE_DRAIN_GRACE;
    pipes.serve(&mut chunk);
    while pipes.open_output() {
        if Instant::now() >= until {
            // Only a process that escaped the group (setsid) can still hold
            // a pipe here.
            tracing::warn!("a subprocess outside the killed group still holds a capture pipe");
            break;
        }
        pipes.wait(TICK);
        pipes.serve(&mut chunk);
    }
    // The chunk may have carried a credential answer (`credential fill`).
    zeroize::Zeroize::zeroize(&mut chunk);

    let end = end?;
    let status = status?;
    Ok(Captured {
        status: (end == End::Exited).then_some(status),
        stdout: pipes.stdout.buf,
        stdout_truncated: pipes.stdout.truncated,
        stderr: pipes.stderr.buf,
        stderr_truncated: pipes.stderr.truncated,
        timed_out: end == End::TimedOut,
        elapsed: start.elapsed(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(timeout_ms: u64) -> RunSpec {
        RunSpec {
            timeout: Duration::from_millis(timeout_ms),
            stdout_cap: 16,
            stderr_cap: 1024,
            stdin: None,
        }
    }

    fn alive(pid: i32) -> bool {
        // A zombie is dead for our purposes (it holds no resources and
        // will be reaped by init), and so is the `X` it shows while init
        // reaps it.
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(s) => {
                let state = s.rsplit(')').next().unwrap_or("").trim_start();
                !state.starts_with(['Z', 'X'])
            }
            Err(_) => false,
        }
    }

    #[test]
    fn a_timeout_kills_the_whole_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("bg.pid");
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(format!(
            "sleep 60 & echo $! > {}; sleep 60",
            pidfile.display()
        ));
        let t0 = Instant::now();
        let got = run(&mut cmd, &spec(400)).unwrap();
        assert!(got.timed_out);
        assert!(got.status.is_none());
        assert!(t0.elapsed() < Duration::from_secs(10), "{:?}", t0.elapsed());
        let bg: i32 = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while alive(bg) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !alive(bg),
            "the backgrounded grandchild survived the group kill"
        );
    }

    #[test]
    fn a_normal_exit_still_kills_lingering_group_members() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("bg.pid");
        let mut cmd = Command::new("sh");
        // The backgrounded sleep closes the capture pipes, so only the
        // group kill can end it.
        cmd.arg("-c").arg(format!(
            "sleep 60 >/dev/null 2>&1 </dev/null & echo $! > {}; exit 0",
            pidfile.display()
        ));
        let got = run(&mut cmd, &spec(10_000)).unwrap();
        assert!(got.status.unwrap().success());
        assert!(!got.timed_out);
        let bg: i32 = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while alive(bg) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !alive(bg),
            "a lingering group member survived a normal exit"
        );
    }

    #[test]
    fn stdout_is_bounded_and_the_child_is_drained() {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg("head -c 200000 /dev/zero; echo done >&2");
        let got = run(&mut cmd, &spec(10_000)).unwrap();
        assert!(got.status.unwrap().success());
        assert_eq!(got.stdout.len(), 16);
        assert!(got.stdout_truncated);
        assert_eq!(String::from_utf8_lossy(&got.stderr).trim(), "done");
    }

    #[test]
    fn stdin_is_fed() {
        let mut cmd = Command::new("cat");
        let mut s = spec(10_000);
        s.stdin = Some(b"hello".to_vec());
        let got = run(&mut cmd, &s).unwrap();
        assert_eq!(got.stdout, b"hello");
    }

    /// Far more than a pipe holds, in both directions at once: writing all of
    /// it before reading would leave both sides waiting for each other.
    #[test]
    fn more_than_a_pipe_holds_goes_through_both_ways() {
        let bytes: Vec<u8> = (0..1_000_000u32).map(|i| (i % 251) as u8).collect();
        let mut cmd = Command::new("cat");
        let mut s = spec(30_000);
        s.stdout_cap = bytes.len();
        s.stdin = Some(bytes.clone());
        let got = run(&mut cmd, &s).unwrap();
        assert!(got.status.unwrap().success());
        assert!(got.stdout == bytes, "the bytes came back changed");
        assert!(!got.stdout_truncated);
    }

    /// `yes` always has more to read, so a runner that empties the pipe
    /// before it looks at the clock would never come back.
    #[test]
    fn endless_output_does_not_outrun_the_deadline() {
        let got = run(&mut Command::new("yes"), &spec(200)).unwrap();
        assert!(got.timed_out);
        assert!(got.elapsed < Duration::from_secs(10), "{:?}", got.elapsed);
    }

    /// A child that is asked first can put its files in order; one that does
    /// not listen is killed all the same.
    #[test]
    fn a_grace_lets_the_child_clean_up_and_still_ends_it() {
        let dir = tempfile::tempdir().unwrap();
        let lock = dir.path().join("lock");
        let gone = || false;
        let watch = |grace| Watch {
            gone: &gone,
            stop_at_cap: false,
            grace: Some(Duration::from_millis(grace)),
        };
        let mut tidy = Command::new("sh");
        tidy.arg("-c").arg(format!(
            "trap 'rm {0}; exit 1' TERM; : > {0}; while :; do sleep 0.01; done",
            lock.display()
        ));
        let got = run_watched(&mut tidy, &spec(500), &watch(10_000)).unwrap();
        assert!(got.timed_out);
        assert!(!lock.exists(), "it was killed before it could clean up");

        let mut deaf = Command::new("sh");
        deaf.arg("-c")
            .arg("trap '' TERM; while :; do sleep 0.01; done");
        let got = run_watched(&mut deaf, &spec(100), &watch(100)).unwrap();
        assert!(got.timed_out);
        assert!(got.elapsed < Duration::from_secs(10), "{:?}", got.elapsed);
    }
}
