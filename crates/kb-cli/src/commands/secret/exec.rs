//! Runs the one program that gets the values, and ends the way it ended.

use super::filter::Filter;
use super::vault::Secret;
use std::io::{IsTerminal, Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicI32, Ordering::SeqCst};

/// Signals that are meant for the program when somebody sends them to kb.
const PASSED_ON: [i32; 6] = [
    libc::SIGINT,
    libc::SIGTERM,
    libc::SIGHUP,
    libc::SIGQUIT,
    libc::SIGUSR1,
    libc::SIGUSR2,
];

/// `si_code` of a signal from the kernel, such as Ctrl-C in a terminal.
const FROM_KERNEL: i32 = 0x80;

static PROGRAM: AtomicI32 = AtomicI32::new(0);
/// A signal that came while the program was being started.
static EARLY: AtomicI32 = AtomicI32::new(0);

extern "C" fn pass_on(signal: i32, info: *mut libc::siginfo_t, _: *mut libc::c_void) {
    // SAFETY: the kernel gives a valid `info` (SA_SIGINFO); kill(2) may be
    // called in a signal handler.
    unsafe {
        // The terminal sent this one to the program too: once is enough.
        if (*info).si_code == FROM_KERNEL {
            return;
        }
        match PROGRAM.load(SeqCst) {
            0 => EARLY.store(signal, SeqCst),
            pid => _ = libc::kill(pid, signal),
        }
    }
}

/// A crash writes no key to the disk: not the memory of kb or of what it starts
/// into a core file, and not their environment into the system's journal. Other
/// programs of this user cannot look at the memory of kb either.
pub fn no_traces() {
    // 1 and not 0: with 0 Linux still starts a program that collects crashes,
    // and that one notes the environment; 1 means none at all (core(5)). What kb
    // starts inherits it. Where the limit is fixed at 0 already it stays so.
    let limit = libc::rlimit {
        rlim_cur: 1,
        rlim_max: 1,
    };
    // SAFETY: both take numbers, or a struct that is valid for the call.
    unsafe {
        libc::setrlimit(libc::RLIMIT_CORE, &limit);
        #[cfg(target_os = "linux")]
        libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0);
    }
}

/// From here on Ctrl-C and the like do not stop kb.
pub fn finish_what_is_begun() {
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: to ignore a signal is always allowed.
        unsafe { libc::signal(signal, libc::SIG_IGN) };
    }
}

/// Takes over the signals that are not ignored (`nohup` stays `nohup`) and gives
/// those back.
fn take_signals() -> Vec<i32> {
    let mut taken = Vec::new();
    for signal in PASSED_ON {
        // SAFETY: both structs are valid for the call, all zero is a valid
        // sigaction, and the handler only does what a handler may do.
        unsafe {
            let mut old: libc::sigaction = std::mem::zeroed();
            libc::sigaction(signal, std::ptr::null(), &mut old);
            if old.sa_sigaction == libc::SIG_IGN {
                continue;
            }
            let mut new: libc::sigaction = std::mem::zeroed();
            new.sa_sigaction = pass_on as *const () as usize;
            new.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
            libc::sigaction(signal, &new, std::ptr::null_mut());
        }
        taken.push(signal);
    }
    taken
}

/// Start `command` with `env` added to its environment, pass its output through
/// the filter, and wait for its end.
pub fn run(
    command: &[String],
    env: &[(String, Secret)],
    filter: &Filter,
) -> std::io::Result<ExitStatus> {
    if std::io::stdout().is_terminal() {
        eprintln!(
            "kb secret: the output goes through a filter, so the program sees no terminal there."
        );
    }
    let signals = take_signals();
    let values = env.iter().map(|(name, value)| (name, value.expose()));
    let mut child = Command::new(&command[0])
        .args(&command[1..])
        .envs(values)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let pid = child.id() as i32;
    PROGRAM.store(pid, SeqCst);
    let early = EARLY.swap(0, SeqCst);
    if early != 0 {
        // SAFETY: a plain kill(2) of a child that is not reaped yet.
        unsafe { libc::kill(pid, early) };
    }

    let (out, err) = (child.stdout.take(), child.stderr.take());
    std::thread::scope(|scope| {
        scope.spawn(|| pump(out.expect("piped"), std::io::stdout(), filter));
        scope.spawn(|| pump(err.expect("piped"), std::io::stderr(), filter));
        let status = child.wait();
        // What the program left running can still hold the output open, and kb
        // waits for that as a shell does. A signal now ends kb itself.
        for signal in signals {
            // SAFETY: back to the default action.
            unsafe { libc::signal(signal, libc::SIG_DFL) };
        }
        status
    })
}

fn pump(mut from: impl Read, mut to: impl Write, filter: &Filter) {
    let mut stream = filter.stream();
    let mut read = vec![0; 32 * 1024];
    let mut show = Vec::new();
    loop {
        let n = match from.read(&mut read) {
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => 0,
        };
        show.clear();
        stream.feed(&read[..n], n == 0, &mut show);
        // Nobody reads any more: closing the pipe tells the program so.
        let gone = to.write_all(&show).and_then(|()| to.flush()).is_err();
        if n == 0 || gone {
            return;
        }
    }
}

/// End like the program: with its exit code, or by the signal that ended it.
pub fn end_like(status: ExitStatus) -> ! {
    if let Some(signal) = status.signal() {
        // SAFETY: the default action of a signal, sent to this process.
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
        std::process::exit(128 + signal);
    }
    std::process::exit(status.code().unwrap_or(1))
}
