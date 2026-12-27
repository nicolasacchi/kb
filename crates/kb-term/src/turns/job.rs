//! The command of a job: its process group, who ends it, its signals and the
//! terminal.
//!
//! `kb-term turn` stands around its command like a small shell. The command gets
//! a process group of its own, because the group `kb-term` is in may also hold
//! the agent that called it, and a signal for the job must not reach the agent.
//!
//! **The guard** ([`Guard`]) is a second process that leads that group. It waits
//! on a pipe that only `kb-term` holds open: when `kb-term` ends in whatever
//! way, `kill -9` included, the pipe closes and the guard ends the group. As it
//! is in the group, the group's number cannot come to belong to anybody else
//! before that is done.
//!
//! This module forks and changes signal masks, so it may only run in a process
//! with one thread: the `kb-term` binary before any runtime is built.

use std::ffi::OsString;
use std::fs;
use std::io::{self, ErrorKind, PipeWriter};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command};
use std::ptr;
use std::time::{Duration, Instant};

use super::{Process, Queue, Stat, Ticket, TURN_ID_ENV};

/// What a job that has to end gets between TERM and KILL.
const STOP_GRACE: Duration = Duration::from_secs(10);

/// How often a job that runs looks whether somebody asked to end it.
const TICK: Duration = Duration::from_secs(1);

/// The same while it is ending.
const ENDING_TICK: Duration = Duration::from_millis(200);

/// The niceness of a job, unless its caller is nicer already.
const NICE: libc::c_int = 10;

const NO_KEYBOARD: &str = "kb-term: the command asks for the keyboard, which it \
    does not have here, so it is ended";

/// The exit code of a job that was ended on request (128 + TERM).
pub const EXIT_STOPPED: u8 = 143;

/// Signals to `kb-term turn` are signals to its command.
const FORWARDED: [libc::c_int; 6] = [
    libc::SIGHUP,
    libc::SIGINT,
    libc::SIGQUIT,
    libc::SIGTERM,
    libc::SIGUSR1,
    libc::SIGUSR2,
];

/// The signals this process takes one by one instead of being interrupted.
pub struct Signals {
    set: libc::sigset_t,
    /// The mask before that, for the command.
    before: libc::sigset_t,
}

impl Signals {
    /// Hold [`FORWARDED`] and the end of children. A signal the caller ignores
    /// (`nohup`) stays ignored, here and in the command.
    pub fn hold() -> io::Result<Signals> {
        // SAFETY: plain calls on signal sets of this frame, which `sigemptyset`
        // and `pthread_sigmask` fill.
        unsafe {
            // An inherited "ignore" would throw the command's exit code away.
            libc::signal(libc::SIGCHLD, libc::SIG_DFL);
            let mut set: libc::sigset_t = std::mem::zeroed();
            let mut before: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigaddset(&mut set, libc::SIGCHLD);
            for sig in FORWARDED {
                if !is_ignored(sig) {
                    libc::sigaddset(&mut set, sig);
                }
            }
            match libc::pthread_sigmask(libc::SIG_BLOCK, &set, &mut before) {
                0 => Ok(Signals { set, before }),
                e => Err(io::Error::from_raw_os_error(e)),
            }
        }
    }

    /// The next signal; `None` when none comes within `within`.
    pub fn wait_for(&self, within: Duration) -> Option<libc::c_int> {
        let within = libc::timespec {
            tv_sec: within.as_secs() as libc::time_t,
            tv_nsec: within.subsec_nanos() as libc::c_long,
        };
        // SAFETY: both pointers are to live values; no details are asked for.
        let sig = unsafe { libc::sigtimedwait(&self.set, ptr::null_mut(), &within) };
        (sig > 0).then_some(sig)
    }
}

fn is_ignored(sig: libc::c_int) -> bool {
    // SAFETY: only reads the disposition, into a value of this frame.
    unsafe {
        let mut now: libc::sigaction = std::mem::zeroed();
        libc::sigaction(sig, ptr::null(), &mut now) == 0 && now.sa_sigaction == libc::SIG_IGN
    }
}

/// The process that called `kb-term turn`.
pub struct Caller(Option<libc::pid_t>);

impl Caller {
    /// Nobody to look after when the caller said, with `nohup`, that the job
    /// goes on without it.
    pub fn now() -> Caller {
        // SAFETY: no arguments, cannot fail.
        let parent = unsafe { libc::getppid() };
        Caller((parent > 1 && !is_ignored(libc::SIGHUP)).then_some(parent))
    }

    /// Whether it ended: an orphan gets another parent.
    pub fn is_gone(&self) -> bool {
        // SAFETY: no arguments, cannot fail.
        self.0.is_some_and(|p| unsafe { libc::getppid() } != p)
    }
}

/// The leader of the command's process group; see the module's words on it.
/// Dropping it ends the guard alone, never the command.
pub struct Guard {
    process: Process,
    _alive: PipeWriter,
}

impl Guard {
    pub fn start() -> io::Result<Guard> {
        let (alive, writer) = io::pipe()?;
        // SAFETY: this process has one thread (see the module), so the child
        // holds no lock of another one. It never returns from `stand_guard`.
        let pid = match unsafe { libc::fork() } {
            -1 => return Err(io::Error::last_os_error()),
            0 => stand_guard(alive.as_raw_fd()),
            pid => pid,
        };
        // Here and in the guard: whoever comes first, the group is there before
        // the command joins it.
        // SAFETY: a plain call on a child of this process.
        unsafe {
            libc::setpgid(pid, pid);
        }
        let mut guard = Guard {
            process: Process {
                pid: pid.unsigned_abs(),
                start: 0,
            },
            _alive: writer,
        };
        guard.process = Process::of(guard.process.pid)?;
        Ok(guard)
    }

    pub fn process(&self) -> Process {
        self.process
    }

    /// The number of the command's process group.
    fn group(&self) -> libc::pid_t {
        self.process.pid.cast_signed()
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        // SAFETY: a child of this process that nobody collected yet, so its pid
        // is still its own.
        unsafe {
            libc::kill(self.group(), libc::SIGKILL);
            libc::waitpid(self.group(), ptr::null_mut(), 0);
        }
    }
}

/// The life of the guard. `alive` is the pipe that closes with `kb-term`.
fn stand_guard(alive: RawFd) -> ! {
    // SAFETY: plain calls without pointers. Ignoring KILL and STOP fails, which
    // is as it should be.
    unsafe {
        libc::setpgid(0, 0);
        for sig in 1..32 {
            libc::signal(sig, libc::SIG_IGN);
        }
    }
    // The caller waits for the end of the command's output: nothing of it may
    // stay open here.
    close_all_but(alive);
    let mut byte = [0u8; 1];
    loop {
        // SAFETY: reads at most one byte into a live buffer.
        let n = unsafe { libc::read(alive, byte.as_mut_ptr().cast(), 1) };
        if n == 0 || (n < 0 && io::Error::last_os_error().kind() != ErrorKind::Interrupted) {
            break;
        }
    }
    // SAFETY: no arguments, cannot fail.
    end_group(unsafe { libc::getpid() }, STOP_GRACE);
    // SAFETY: ends this process without running the exit handlers of the one it
    // was forked from.
    unsafe { libc::_exit(0) }
}

fn close_all_but(keep: RawFd) {
    let keep = libc::c_long::from(keep);
    let flags: libc::c_long = 0;
    let close = |from: libc::c_long, to: libc::c_long| {
        // SAFETY: closes descriptors nobody in this process uses.
        unsafe { libc::syscall(libc::SYS_close_range, from, to, flags) == 0 }
    };
    if (keep == 0 || close(0, keep - 1)) && close(keep + 1, libc::c_long::from(u32::MAX)) {
        return;
    }
    // A kernel before 5.9.
    // SAFETY: as above.
    unsafe {
        let most = libc::sysconf(libc::_SC_OPEN_MAX).clamp(256, 65_536);
        for fd in (0..most).filter(|fd| *fd != keep) {
            libc::close(fd as libc::c_int);
        }
    }
}

/// End everybody in `group` but its leader, the guard: TERM, and KILL for whoever
/// is still there after `grace`. The KILL takes the guard too.
fn end_group(group: libc::pid_t, grace: Duration) {
    ask_to_end(group);
    let end = Instant::now() + grace;
    while has_command(group) {
        if Instant::now() >= end {
            signal_group(group, libc::SIGKILL);
            return;
        }
        std::thread::sleep(ENDING_TICK);
    }
}

/// TERM, which a stopped process gets only once it goes on.
fn ask_to_end(group: libc::pid_t) {
    signal_group(group, libc::SIGTERM);
    signal_group(group, libc::SIGCONT);
}

fn signal_group(group: libc::pid_t, sig: libc::c_int) {
    // SAFETY: a plain signal to the group a live or uncollected guard leads.
    unsafe {
        libc::kill(-group, sig);
    }
}

/// Whether anybody but the guard is in `group`.
fn has_command(group: libc::pid_t) -> bool {
    let root = Path::new("/proc");
    let Ok(dir) = fs::read_dir(root) else {
        return false;
    };
    dir.flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| *pid != group.unsigned_abs())
        .filter_map(|pid| Stat::of(root, pid))
        .any(|s| s.group == group && !s.is_zombie())
}

/// The foreground group of the terminal on stdin; `None` when stdin is not this
/// session's terminal. Only stdin counts: an agent that draws on the terminal
/// runs its commands with another stdin, and must never lose the terminal.
fn foreground() -> Option<libc::pid_t> {
    // SAFETY: a plain call on a descriptor number.
    let group = unsafe { libc::tcgetpgrp(libc::STDIN_FILENO) };
    (group > 0).then_some(group)
}

fn own_group() -> libc::pid_t {
    // SAFETY: no arguments, cannot fail.
    unsafe { libc::getpgrp() }
}

/// Make `group` the terminal's foreground. Also called between fork and exec, so
/// it uses async-signal-safe calls alone.
fn give_terminal(group: libc::pid_t) {
    // SAFETY: calls on signal sets of this frame and a descriptor number. From
    // the background the change stops the caller unless TTOU is blocked.
    unsafe {
        let mut ttou: libc::sigset_t = std::mem::zeroed();
        let mut before: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut ttou);
        libc::sigaddset(&mut ttou, libc::SIGTTOU);
        libc::pthread_sigmask(libc::SIG_BLOCK, &ttou, &mut before);
        libc::tcsetpgrp(libc::STDIN_FILENO, group);
        libc::pthread_sigmask(libc::SIG_SETMASK, &before, ptr::null_mut());
    }
}

/// Let everybody else go first, for the CPU and the disk. The lowest best-effort
/// class, not the idle one: on a disk that is never idle an idle job would keep
/// its turn and get nowhere. Best effort: a refusal changes nothing else.
fn lower_priority() {
    const WHO_PROCESS: libc::c_long = 1;
    const CLASS_SHIFT: libc::c_long = 13;
    const CLASS_IDLE: libc::c_long = 3;
    const LOWEST_BEST_EFFORT: libc::c_long = (2 << CLASS_SHIFT) | 7;
    let this: libc::c_long = 0;
    // SAFETY: plain system calls without pointers, on this process.
    unsafe {
        let nice = libc::getpriority(libc::PRIO_PROCESS, 0);
        libc::setpriority(libc::PRIO_PROCESS, 0, nice.max(NICE));
        let io = libc::syscall(libc::SYS_ioprio_get, WHO_PROCESS, this);
        if io >> CLASS_SHIFT != CLASS_IDLE {
            libc::syscall(libc::SYS_ioprio_set, WHO_PROCESS, this, LOWEST_BEST_EFFORT);
        }
    }
}

/// Start `command` in the guard's group, with everything else as the caller gave
/// it. When this process has the terminal, the command gets it.
fn start(command: &[OsString], id: &str, guard: &Guard, signals: &Signals) -> io::Result<Child> {
    let group = guard.group();
    let before = signals.before;
    let has_terminal = foreground() == Some(own_group());
    let mut cmd = Command::new(&command[0]);
    cmd.args(&command[1..])
        .env(TURN_ID_ENV, id)
        .process_group(group);
    // SAFETY: the closure makes async-signal-safe calls on its own copies.
    unsafe {
        cmd.pre_exec(move || {
            lower_priority();
            if has_terminal {
                give_terminal(group);
            }
            libc::pthread_sigmask(libc::SIG_SETMASK, &before, ptr::null_mut());
            Ok(())
        });
    }
    let child = cmd.spawn();
    if child.is_err() && has_terminal {
        give_terminal(own_group());
    }
    child
}

/// The command stopped at `sig`. True when it asks for a keyboard that it cannot
/// have: nobody would ever wake it, and the queue would stand still.
fn stopped(group: libc::pid_t, sig: libc::c_int) -> bool {
    let wants_terminal = matches!(sig, libc::SIGTTIN | libc::SIGTTOU);
    let Some(front) = foreground() else {
        return wants_terminal;
    };
    if is_ignored(libc::SIGTSTP) {
        return wants_terminal;
    }
    if wants_terminal && front == own_group() {
        give_terminal(group);
        signal_group(group, libc::SIGCONT);
        return false;
    }
    if front == group {
        give_terminal(own_group());
    }
    // Ctrl-Z: the shell that started this has to see its whole job stop. The
    // call returns when that shell lets the job go on.
    // SAFETY: a plain signal to this process's own group.
    unsafe {
        libc::kill(0, libc::SIGTSTP);
    }
    if foreground() == Some(own_group()) {
        give_terminal(group);
    }
    signal_group(group, libc::SIGCONT);
    false
}

/// What happened to `pid`, if anything did.
fn changed(pid: libc::pid_t) -> Option<libc::c_int> {
    let mut status = 0;
    let how = libc::WNOHANG | libc::WUNTRACED;
    // SAFETY: a child of this process and a live status word.
    match unsafe { libc::waitpid(pid, &mut status, how) } {
        0 => None,
        n if n == pid => Some(status),
        // No such child: over, and nobody can say how.
        _ => Some(1 << 8),
    }
}

fn exit_code(status: libc::c_int) -> u8 {
    let code = if libc::WIFSIGNALED(status) {
        128 + libc::WTERMSIG(status)
    } else {
        libc::WEXITSTATUS(status)
    };
    u8::try_from(code).unwrap_or(1)
}

/// Whether a job has to end.
enum Ending {
    No,
    Asked(Instant),
    Killed,
}

/// Run `command` as the job `me` and answer the exit code.
pub fn run(
    queue: &Queue,
    me: &Ticket,
    guard: &Guard,
    signals: &Signals,
    caller: &Caller,
    command: &[OsString],
) -> u8 {
    let child = match start(command, &me.id, guard, signals) {
        Ok(child) => child,
        Err(e) => return cannot_run(command, &e),
    };
    let (pid, group) = (child.id().cast_signed(), guard.group());
    let mut ending = Ending::No;
    let mut over = None;
    let status = loop {
        if over.is_none() {
            match changed(pid) {
                Some(s) if libc::WIFSTOPPED(s) => {
                    if stopped(group, libc::WSTOPSIG(s)) && matches!(ending, Ending::No) {
                        eprintln!("{NO_KEYBOARD}");
                        ask_to_end(group);
                        ending = Ending::Asked(Instant::now());
                    }
                }
                other => over = other,
            }
        }
        if let Ending::No = ending {
            if over.is_none() && has_to_end(queue, me, caller) {
                ask_to_end(group);
                ending = Ending::Asked(Instant::now());
            }
        }
        if let Ending::Asked(at) = ending {
            if at.elapsed() >= STOP_GRACE {
                signal_group(group, libc::SIGKILL);
                ending = Ending::Killed;
            }
        }
        if let Some(status) = over {
            // What a job started in the background outlives it, as without
            // `turn`. A job that was ended leaves nothing behind.
            if !matches!(ending, Ending::Asked(_)) || !has_command(group) {
                break status;
            }
        }
        let tick = match ending {
            Ending::Asked(_) => ENDING_TICK,
            Ending::No | Ending::Killed => TICK,
        };
        match signals.wait_for(tick) {
            Some(libc::SIGCHLD) | None => {}
            Some(sig) => signal_group(group, sig),
        }
    };
    if foreground() == Some(group) {
        give_terminal(own_group());
        if libc::WIFSIGNALED(status) && libc::WTERMSIG(status) == libc::SIGINT {
            // The terminal sent Ctrl-C to the command alone. A loop or a script
            // around this has to see it too, or it goes on with the next step.
            // SAFETY: a plain signal to this process's own group.
            unsafe {
                libc::kill(0, libc::SIGINT);
            }
        }
    }
    match ending {
        Ending::No => exit_code(status),
        Ending::Asked(_) | Ending::Killed => EXIT_STOPPED,
    }
}

/// Whether somebody asked to end the job, or its caller is gone. Says so.
fn has_to_end(queue: &Queue, me: &Ticket, caller: &Caller) -> bool {
    if caller.is_gone() {
        eprintln!("kb-term: whoever started this is gone, so it is ended (nohup keeps it)");
        return true;
    }
    match queue.ticket(&me.id) {
        Ok(Some(t)) if t.stop => {
            eprintln!("{}", super::cli::STOPPED);
            true
        }
        Ok(None) => {
            // Without its ticket the next job would start beside this one. When
            // it cannot be written now, the next look tries again.
            let _ = queue.put_back(me);
            false
        }
        _ => false,
    }
}

/// Become `command`: a job inside a job needs no place of its own.
pub fn become_command(command: &[OsString]) -> u8 {
    let e = Command::new(&command[0]).args(&command[1..]).exec();
    cannot_run(command, &e)
}

/// The exit codes a shell gives for a command that did not start.
fn cannot_run(command: &[OsString], e: &io::Error) -> u8 {
    eprintln!("kb-term: cannot run {}: {e}", command[0].display());
    if e.kind() == ErrorKind::NotFound {
        127
    } else {
        126
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::os::unix::process::ExitStatusExt;
    use std::process::Stdio;

    #[test]
    fn exit_codes_are_a_shells() {
        assert_eq!(exit_code(0), 0);
        assert_eq!(exit_code(3 << 8), 3);
        assert_eq!(exit_code(libc::SIGTERM), 143);
    }

    /// Everybody in the group ends, one that does not listen to TERM too.
    #[test]
    fn a_group_that_ignores_term_is_killed_after_the_grace() {
        // In the place of the guard: it leads the group and is not counted.
        let mut leader = Command::new("sleep")
            .arg("600")
            .process_group(0)
            .spawn()
            .unwrap();
        let group = leader.id().cast_signed();
        assert!(!has_command(group));
        let mut deaf = Command::new("sh")
            .args(["-c", "trap '' TERM; echo ready; while :; do sleep 1; done"])
            .process_group(group)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        let mut out = BufReader::new(deaf.stdout.take().unwrap());
        out.read_line(&mut line).unwrap();
        assert!(has_command(group));
        end_group(group, Duration::from_millis(1));
        assert_eq!(deaf.wait().unwrap().signal(), Some(libc::SIGKILL));
        leader.wait().unwrap();
    }
}
