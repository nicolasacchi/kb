//! `outside_check` and `outside_end`: end a Claude or an omp that runs in none
//! of kb's terminals, so that its session can go on in one. The person asked for
//! it; this module only makes sure that it is that program and that it is idle.
//!
//! **When anything is unknown, nothing is stopped.** A check that fails, and one
//! that cannot be made, is a refusal with its own word ([`No`]), and the program
//! has got no signal.
//!
//! One look proves all of this, from what is on the host now:
//!
//! * exactly one program holds the session ([`crate::runner::holders`]), no other
//!   may hold it, it is this user's and in none of kb's terminals;
//! * it has a real terminal at its input and is in front there. This refuses a
//!   print run, a batch run and a suspended program;
//! * nothing was typed there for a while. The kernel rounds the time of the last
//!   input to 8 seconds, so [`Times::quiet`] is longer: from then on every new
//!   input changes that time;
//! * a Claude says `idle` in its own record. omp keeps no such word;
//! * nothing it started, and that still runs, is newer than the last line of the
//!   conversation: omp tells nobody of a command the person runs in it with `!`
//!   until that is done;
//! * the conversation's file and the session's folder exist.
//!
//! `outside_check` makes one look and gives back a mark of what it saw.
//! `outside_end` looks twice, [`Times::gap`] apart. Both looks must see what the
//! mark stands for: the same program, no input, no change of the conversation
//! since the question was asked. Then it sends ONE `SIGTERM` and waits. It never
//! sends another signal and never `SIGKILL`; a program that was asked once and
//! stayed is not asked again ([`No::Asked`]).
//!
//! The signal goes through a pidfd opened between the looks. The second look
//! finds the same pid with the same start time as the first, so the pidfd is that
//! program, whatever happens to the pid later.
//!
//! Limits: whether the session waits for the person, and whether something it
//! started still runs, is for the caller to know. For omp that is the only word on
//! being idle. A turn that starts between the last look and the signal is cut.
//!
//! No command line and no environment is read, and neither a pid nor a folder is
//! logged.

use std::collections::BTreeSet;
use std::fs::Metadata;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::runner::holders::{session_holders, Host, Program};
use crate::runner::kill::{gone_within, now_unix};
use crate::runner::tail::{locate_claude, valid_session_id};
use crate::runner::term_sessions::{read_claude_record, start_ticks, tty_nr, ClaudeLook};
use crate::runner::RunnerError;
use crate::wire::{Harness, HolderPlace, OutsideCheckData, OutsideEndData};

/// The name of the capability on the `ping` reply.
pub const CAPABILITY: &str = "outside_end";

/// How often the program is looked at while it ends.
const POLL: Duration = Duration::from_millis(100);

/// The times of a stop.
#[derive(Debug, Clone)]
pub struct Times {
    /// Between the two looks.
    pub gap: Duration,
    /// How long nothing was typed at the terminal. More than the 8 seconds to
    /// which the kernel rounds.
    pub quiet: Duration,
    /// How long the program may take to end.
    pub wait: Duration,
}

impl Default for Times {
    fn default() -> Self {
        Times {
            gap: Duration::from_secs(3),
            quiet: Duration::from_secs(10),
            wait: Duration::from_secs(15),
        }
    }
}

/// Why nothing was stopped. Each has its own wire code, `outside:<word>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum No {
    /// No program holds the session.
    Nobody,
    /// Something could not be read, or another program may hold the session.
    Unclear,
    /// Two programs hold the session.
    Two,
    /// It runs in one of kb's terminals.
    Inside,
    /// It has no terminal at its input, is not in front there, or is suspended.
    Terminal,
    /// It says that it works, asks or waits for something it started.
    Busy,
    /// Something was typed there, or the conversation went on.
    Input,
    /// The session's folder is gone.
    Folder,
    /// The conversation has no file.
    NotSaved,
    /// It was asked to end before and has not.
    Asked,
    /// This kernel cannot name a program safely.
    Unsupported,
}

impl No {
    /// The wire code.
    pub fn code(self) -> &'static str {
        match self {
            No::Nobody => "outside:nobody",
            No::Unclear => "outside:unclear",
            No::Two => "outside:two",
            No::Inside => "outside:inside",
            No::Terminal => "outside:terminal",
            No::Busy => "outside:busy",
            No::Input => "outside:input",
            No::Folder => "outside:folder",
            No::NotSaved => "outside:not_saved",
            No::Asked => "outside:asked",
            No::Unsupported => "outside:unsupported",
        }
    }

    /// The detail beside the code. The caller has its own words for a person.
    pub fn message(self) -> &'static str {
        match self {
            No::Nobody => "no program outside kb holds this session",
            No::Unclear => "it is not certain which program holds this session",
            No::Two => "more than one program holds this session",
            No::Inside => "the session runs in one of the terminals of kb",
            No::Terminal => "the program is not in front in a terminal",
            No::Busy => "the program is busy",
            No::Input => "the program was used a moment ago",
            No::Folder => "the folder of the session is gone",
            No::NotSaved => "the conversation has no file",
            No::Asked => "the program was asked to end and has not",
            No::Unsupported => "this kernel has no pidfd",
        }
    }
}

/// One look that found every check in order.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Look {
    pid: u32,
    start: String,
    /// The session's folder.
    cwd: String,
    /// What was seen, as one word that tells nothing.
    mark: String,
}

/// The programs that were asked to end and have not, by pid and start time.
static ASKED: Mutex<BTreeSet<(u32, String)>> = Mutex::new(BTreeSet::new());

fn asked() -> MutexGuard<'static, BTreeSet<(u32, String)>> {
    ASKED.lock().unwrap_or_else(|p| p.into_inner())
}

/// Whether this kernel has what the stop needs.
pub fn supported() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| Pidfd::open(std::process::id()).is_some())
}

/// A program, held by a file descriptor: a pid that is used again is another.
struct Pidfd(OwnedFd);

impl Pidfd {
    fn open(pid: u32) -> Option<Pidfd> {
        let pid = libc::pid_t::try_from(pid).ok().filter(|pid| *pid > 1)?;
        // SAFETY: two integers go in and no memory of ours is touched.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        let fd = i32::try_from(fd).ok().filter(|fd| *fd >= 0)?;
        // SAFETY: the kernel has just given us this descriptor.
        Some(Pidfd(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    /// Ask the program to end. This is the one signal of this module.
    fn terminate(&self) -> std::io::Result<()> {
        // SAFETY: no siginfo is passed, and the descriptor is ours.
        let sent = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.0.as_raw_fd(),
                libc::SIGTERM,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
        if sent == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }

    fn ended(&self) -> bool {
        let mut fds = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid entry, and the call does not wait.
        let ready = unsafe { libc::poll(&mut fds, 1, 0) };
        ready == 1 && fds.revents & libc::POLLIN != 0
    }
}

/// `outside_check`: whether the program that holds `session_id` could be ended
/// now. It reads.
pub async fn check(
    host: Host,
    harness: Harness,
    session_id: &str,
    times: &Times,
) -> Result<OutsideCheckData, RunnerError> {
    served(harness, session_id)?;
    if !supported() {
        return Err(No::Unsupported.into());
    }
    let (sid, quiet) = (session_id.to_string(), times.quiet);
    let seen = blocking(move || look(&host, harness, &sid, quiet)).await?;
    Ok(OutsideCheckData { seen: seen.mark })
}

/// `outside_end`: prove everything again and ask the program to end. `seen` is
/// the mark of the check the person answered.
pub async fn end(
    host: Host,
    harness: Harness,
    session_id: &str,
    seen: &str,
    times: &Times,
) -> Result<OutsideEndData, RunnerError> {
    served(harness, session_id)?;
    if !supported() {
        return Err(No::Unsupported.into());
    }
    let (sid, quiet) = (session_id.to_string(), times.quiet);
    let first = {
        let (host, sid) = (host.clone(), sid.clone());
        blocking(move || look(&host, harness, &sid, quiet)).await?
    };
    if first.mark != seen {
        return Err(No::Input.into());
    }
    let program = Pidfd::open(first.pid).ok_or(No::Unclear)?;
    tokio::time::sleep(times.gap).await;
    let cwd = first.cwd.clone();
    // The second look and the signal are one step: nothing waits in between.
    let (program, key) = blocking(move || {
        if look(&host, harness, &sid, quiet)? != first {
            return Err(No::Input);
        }
        let key = (first.pid, first.start);
        if !asked().insert(key.clone()) {
            return Err(No::Asked);
        }
        if program.terminate().is_err() {
            // It ended by itself, or it is not ours to end: no signal was sent.
            asked().remove(&key);
            return Err(No::Unclear);
        }
        Ok((program, key))
    })
    .await?;
    let gone = gone_within(times.wait, POLL, || async { program.ended() }).await;
    if gone {
        asked().remove(&key);
    }
    tracing::info!(
        harness = harness.as_str(),
        session = session_id,
        gone,
        "a program outside kb was asked to end"
    );
    Ok(OutsideEndData { gone, cwd })
}

/// Only the two harnesses of which kb knows who holds a session.
fn served(harness: Harness, session_id: &str) -> Result<(), RunnerError> {
    if !matches!(harness, Harness::Claude | Harness::Omp) {
        return Err(RunnerError::BadRequest(
            "only claude and omp sessions can be moved".to_string(),
        ));
    }
    if !valid_session_id(session_id) {
        return Err(RunnerError::BadRequest(
            "session_id is not a plain token".to_string(),
        ));
    }
    Ok(())
}

/// Run a look off the async workers.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, No> + Send + 'static,
) -> Result<T, RunnerError> {
    let done = tokio::task::spawn_blocking(f).await;
    let done = done.map_err(|_| RunnerError::Internal("the look failed".to_string()))?;
    done.map_err(RunnerError::from)
}

/// The one program that holds the session, outside kb.
fn only_holder(host: &Host, harness: Harness, sid: &str) -> Result<u32, No> {
    let all = session_holders(host);
    // An unclear program that names no session may hold any.
    let may = |sessions: &[String]| sessions.is_empty() || sessions.iter().any(|s| s == sid);
    let unclear = all.unread.contains(&harness)
        || all
            .unclear
            .iter()
            .any(|u| u.harness == harness && may(&u.may_hold));
    let mut holders = all
        .holders
        .iter()
        .filter(|h| h.harness == harness && h.session_id == sid);
    let (first, second) = (holders.next(), holders.next());
    match (first, second) {
        (Some(_), Some(_)) => Err(No::Two),
        _ if unclear => Err(No::Unclear),
        (None, _) => Err(No::Nobody),
        (Some(holder), None) => match holder.place {
            HolderPlace::Outside => Ok(holder.pid),
            HolderPlace::Inside => Err(No::Inside),
            HolderPlace::Unknown => Err(No::Unclear),
        },
    }
}

/// One look (see the module).
fn look(host: &Host, harness: Harness, sid: &str, quiet: Duration) -> Result<Look, No> {
    let pid = only_holder(host, harness, sid)?;
    let program = host.program(pid).ok_or(No::Unclear)?;
    let start = start_ticks(&program.stat).ok_or(No::Unclear)?.to_string();
    if asked().contains(&(pid, start.clone())) {
        return Err(No::Asked);
    }
    if !host.surely_ours(pid) {
        return Err(No::Unclear);
    }
    let last_input = input_at_its_terminal(host, &program)?;
    let now = i64::try_from(now_unix()).map_err(|_| No::Unclear)?;
    // A time that is still to come says nothing.
    let silent = u64::try_from(now.saturating_sub(last_input.0)).map_err(|_| No::Unclear)?;
    if silent < quiet.as_secs() {
        return Err(No::Input);
    }
    let (word, cwd, file) = match harness {
        Harness::Claude => claude_is_idle(host, pid, sid, &start)?,
        _ => {
            let link = host.proc_root.join(pid.to_string()).join("cwd");
            let cwd = std::fs::read_link(link).map_err(|_| No::Unclear)?;
            let cwd = cwd.into_os_string().into_string();
            let file = host.omp_session_file(pid, sid).ok_or(No::NotSaved)?;
            (String::new(), cwd.map_err(|_| No::Unclear)?, file)
        }
    };
    if !Path::new(&cwd).is_absolute() || !Path::new(&cwd).is_dir() {
        return Err(No::Folder);
    }
    let written = file.modified().map_err(|_| No::Unclear)?;
    if host.started_after(pid, written) != Some(false) {
        return Err(No::Unclear);
    }
    let seen = format!(
        "{pid} {start} {last_input:?} {word} {} {} {} {}",
        file.ino(),
        file.len(),
        file.mtime(),
        file.mtime_nsec()
    );
    let mark = hex::encode(&Sha256::digest(seen.as_bytes())[..16]);
    Ok(Look {
        pid,
        start,
        cwd,
        mark,
    })
}

/// When something was last typed at the terminal the program is in front of:
/// the access time of the device at its input, in seconds and nanoseconds. The
/// device is reached through the open file and not by its name, which means
/// another terminal inside a container.
fn input_at_its_terminal(host: &Host, program: &Program) -> Result<(i64, i64), No> {
    match program.field(3) {
        Some("R" | "S" | "D") => {}
        Some("T" | "t") => return Err(No::Terminal),
        _ => return Err(No::Unclear),
    }
    let number = |n: usize| -> Result<i64, No> {
        let field = program.field(n).ok_or(No::Unclear)?;
        field.parse().map_err(|_| No::Unclear)
    };
    // Its process group is the one in front.
    let (group, front) = (number(5)?, number(8)?);
    if group <= 0 || group != front {
        return Err(No::Terminal);
    }
    let terminal = tty_nr(&program.stat).ok_or(No::Unclear)?;
    let input = host.proc_root.join(program.pid.to_string()).join("fd/0");
    let device = std::fs::metadata(input).map_err(|_| No::Terminal)?;
    if terminal == 0
        || !device.file_type().is_char_device()
        || !same_device(terminal, device.rdev())
    {
        return Err(No::Terminal);
    }
    Ok((device.atime(), device.atime_nsec()))
}

/// Whether a `tty_nr` of `/proc` and an `st_rdev` are one device. The kernel
/// packs the first as `(minor & 0xff) | (major << 8) | ((minor & !0xff) << 12)`.
fn same_device(tty_nr: u64, rdev: u64) -> bool {
    let major = (tty_nr >> 8) & 0xfff;
    let minor = (tty_nr & 0xff) | ((tty_nr >> 12) & 0xfff00);
    u64::from(libc::major(rdev)) == major && u64::from(libc::minor(rdev)) == minor
}

/// Claude's own word: when it became idle, the folder and the conversation's file.
fn claude_is_idle(
    host: &Host,
    pid: u32,
    sid: &str,
    start: &str,
) -> Result<(String, String, Metadata), No> {
    let sessions = host.claude_sessions.as_deref().ok_or(No::Unclear)?;
    let ClaudeLook::Read(record) = read_claude_record(sessions, pid) else {
        return Err(No::Unclear);
    };
    if record.session_id != sid || record.start != start {
        return Err(No::Unclear);
    }
    match record.status.as_deref() {
        Some("idle") => {}
        Some("busy" | "shell" | "waiting") => return Err(No::Busy),
        _ => return Err(No::Unclear),
    }
    let cwd = record.cwd.ok_or(No::Unclear)?;
    let projects: PathBuf = sessions.parent().ok_or(No::Unclear)?.join("projects");
    let file = match locate_claude(&projects, sid, &cwd) {
        Ok(found) => std::fs::File::from(found.fd),
        Err(RunnerError::NotFound(_)) => return Err(No::NotSaved),
        Err(_) => return Err(No::Unclear),
    };
    let file = file.metadata().map_err(|_| No::Unclear)?;
    if !file.is_file() {
        return Err(No::NotSaved);
    }
    Ok((record.status_since.unwrap_or_default(), cwd, file))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_is_compared_by_both_its_numbers() {
        // /dev/pts/7 and /dev/pts/300, as the kernel writes them in `stat`.
        for (tty_nr, minor) in [((136 << 8) | 7, 7), ((136 << 8) | 44 | (0x100 << 12), 300)] {
            assert!(same_device(tty_nr, libc::makedev(136, minor)), "{minor}");
            assert!(!same_device(tty_nr, libc::makedev(136, minor + 1)));
            assert!(!same_device(tty_nr, libc::makedev(4, minor)));
        }
    }

    #[test]
    fn the_quiet_time_is_longer_than_what_the_kernel_rounds_to() {
        assert!(Times::default().quiet > Duration::from_secs(8));
    }
}
