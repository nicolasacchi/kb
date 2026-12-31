//! The `session_holders` op: which live program on this host holds which
//! session, for Claude and omp, inside and outside kb's terminals.
//!
//! READ-ONLY. It reads files under `/proc` and the records the two harnesses
//! keep, starts nothing, stops nothing and keeps nothing. It never reads a
//! command line or an environment, and never compares the path of an
//! executable: a harness that was updated while it runs shows a deleted one.
//!
//! **Claude** names its session itself, in `<claude dir>/sessions/<pid>.json`.
//! The program is a holder when the record is a readable regular file for this
//! pid, its `procStart` equals the start time in `/proc` (which guards a reused
//! pid and a record left by a crash), its `kind` is `interactive` and the
//! program has a terminal. The same record says how the program stands: busy,
//! idle, or waiting at a dialog and of what kind (the words of `claude agents
//! --json`). It is the program's word of now, so kb asks for it after a restart
//! instead of keeping a state of its own. Nothing of what is asked is in it.
//!
//! **omp** holds the file of its session open, `<agent dir>/sessions/<bucket>/
//! <stamp>_<session id>.jsonl`. The program is a holder when its name is `omp`,
//! it has a terminal and holds exactly one such file open. The record omp keeps
//! per terminal device (`terminal-sessions/pts-<N>`) is a second witness: when
//! it is not older than the program and names another session, or cannot be
//! read, the answer is "not clear". It cannot be the only source: it is kept
//! per device, so an earlier program may have written it. An omp without a
//! message has no file yet and holds nothing: its record names the file it will
//! write. An omp that went on with a session and wrote nothing yet does not hold
//! the file open, so its record is all there is: without one that is its own, an
//! omp at a terminal may hold any session, like a Claude without a record.
//!
//! **What cannot be read is said, never left out.** A program of which the
//! session is not certain is `unclear`, with the sessions it may hold (none
//! named = any of them); a harness of which nothing could be looked at is
//! `unread`. Only without both does a missing holder mean "nobody".
//!
//! Limits: a harness that runs under another name (omp from its sources, for
//! one) is not found; a program that exits or starts during the look may be
//! missing, or show the session of the program before it at that terminal; a
//! helper of a harness that has neither a terminal nor a record nor
//! a session file is left out, because it holds nothing kb could name.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::Metadata;
use std::io::{Error, ErrorKind};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::runner::discovery::SessionEntry;
use crate::runner::ids::valid_id;
use crate::runner::memory::{holder_unit, parse_cgroup_path};
use crate::runner::term_sessions::{
    older_than, omp_file_session, process_start, pts_number, read_claude_record, read_omp_record,
    start_ticks, tty_nr, ClaudeLook,
};
use crate::wire::{
    Harness, HolderPlace, HolderStand, SessionHolder, SessionHoldersData, UnclearProgram,
};

/// How far up a program's parents are followed.
const MAX_PARENTS: usize = 64;

/// How to tell that a program runs in one of this runner's terminals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Terminals {
    /// Every holder is a systemd unit, and its programs stay in it.
    Units,
    /// The runner started the holders itself: a program is inside when a pane's
    /// first process is the program or one of its parents.
    Panes {
        pids: Vec<u32>,
        /// Whether every terminal told its pane.
        complete: bool,
    },
}

impl Terminals {
    /// The panes of a listing.
    pub fn of(entries: &[SessionEntry]) -> Terminals {
        Terminals::Panes {
            pids: entries
                .iter()
                .filter(|e| !e.pane_dead)
                .filter_map(|e| e.pane_pid)
                .filter(|pid| *pid > 1)
                .collect(),
            complete: entries
                .iter()
                .all(|e| e.pane_dead || e.ended.is_some() || e.pane_pid.is_some()),
        }
    }
}

/// Where to look (every path is injected, so tests use files of their own).
#[derive(Debug, Clone)]
pub struct Host {
    /// `/proc`.
    pub proc_root: PathBuf,
    /// The user whose programs count.
    pub uid: u32,
    /// Claude's `sessions` folder.
    pub claude_sessions: Option<PathBuf>,
    /// omp's agent folder.
    pub omp_agent: Option<PathBuf>,
    pub terminals: Terminals,
}

/// One program, as its `stat` line tells it.
pub(super) struct Program {
    pub(super) pid: u32,
    pub(super) stat: String,
}

impl Program {
    /// Field `n` (3 or later) of the `stat` line, counted after the last `)`:
    /// the name in parentheses may hold spaces and parentheses.
    pub(super) fn field(&self, n: usize) -> Option<&str> {
        let rest = &self.stat[self.stat.rfind(')')? + 1..];
        rest.split_whitespace().nth(n.checked_sub(3)?)
    }

    fn parent(&self) -> Option<u32> {
        self.field(4)?.parse().ok()
    }

    fn ended(&self) -> bool {
        matches!(self.field(3), Some("Z" | "X"))
    }

    fn has_terminal(&self) -> bool {
        tty_nr(&self.stat).is_some_and(|n| n != 0)
    }
}

/// What one program turned out to be.
enum Found {
    Nothing,
    Holds(String, Option<HolderStand>),
    /// Not clear; the sessions it may hold, none named = any.
    Unclear(BTreeSet<String>),
}

impl Found {
    fn unclear(sessions: impl IntoIterator<Item = String>) -> Found {
        Found::Unclear(sessions.into_iter().collect())
    }
}

/// What omp's record of the terminal says about the program at it.
enum Witness {
    /// No record that is this program's own.
    Silent,
    Unreadable,
    Names {
        session_id: String,
        file: PathBuf,
        /// Written before the program started.
        older: bool,
    },
}

/// The session files a program holds open.
#[derive(Default)]
struct Held {
    /// Sessions in omp's own folder.
    sessions: BTreeSet<String>,
    /// Files that look like an omp session, in another `sessions` folder.
    elsewhere: BTreeSet<String>,
    /// A transcript that is no session file: an agent's, or a deleted one.
    other: bool,
}

/// The process is not there (any more).
fn gone(e: &Error) -> bool {
    e.kind() == ErrorKind::NotFound || e.raw_os_error() == Some(libc::ESRCH)
}

/// The numeric names in `dir`, without `suffix`.
fn pids_in(dir: &Path, suffix: &str) -> std::io::Result<BTreeSet<u32>> {
    let mut pids = BTreeSet::new();
    for entry in std::fs::read_dir(dir)? {
        let name = entry?.file_name();
        let pid: Option<u32> = name
            .to_str()
            .and_then(|n| n.strip_suffix(suffix))
            .and_then(|n| n.parse().ok());
        pids.extend(pid);
    }
    Ok(pids)
}

/// Every holder, and everything that is not clear.
pub fn session_holders(host: &Host) -> SessionHoldersData {
    let mut out = SessionHoldersData {
        holders: Vec::new(),
        unclear: Vec::new(),
        unread: Vec::new(),
    };
    let Ok(pids) = pids_in(&host.proc_root, "") else {
        out.unread = vec![Harness::Claude, Harness::Omp];
        return out;
    };
    let named = |name: &str| -> BTreeSet<u32> {
        pids.iter()
            .copied()
            .filter(|pid| host.name_of(*pid).as_deref() == Some(name))
            .collect()
    };

    match &host.claude_sessions {
        None => out.unread.push(Harness::Claude),
        Some(dir) => {
            let claudes = named(Harness::Claude.as_str());
            // A record counts whatever its program is called.
            let recorded = match pids_in(dir, ".json") {
                Ok(recorded) => recorded,
                Err(e) => {
                    if e.kind() != ErrorKind::NotFound {
                        out.unread.push(Harness::Claude);
                    }
                    BTreeSet::new()
                }
            };
            for pid in claudes.union(&recorded) {
                host.report(&mut out, Harness::Claude, *pid, |p| {
                    host.claude(p, dir, claudes.contains(pid))
                });
            }
        }
    }
    match &host.omp_agent {
        None => out.unread.push(Harness::Omp),
        Some(agent) => {
            for pid in named(Harness::Omp.as_str()) {
                host.report(&mut out, Harness::Omp, pid, |p| host.omp(p, agent));
            }
        }
    }
    out.holders.sort_by_key(|h| h.pid);
    out.unclear.sort_by_key(|u| u.pid);
    out
}

impl Host {
    fn read(&self, pid: u32, name: &str) -> std::io::Result<String> {
        let bytes = std::fs::read(self.proc_root.join(pid.to_string()).join(name))?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// The program with this pid, as it is now.
    pub(super) fn program(&self, pid: u32) -> Option<Program> {
        let stat = self.read(pid, "stat").ok()?;
        Some(Program { pid, stat })
    }

    /// Every user id of the program is this user's. One that cannot be read is
    /// not: this decides on a stop, not on what is shown.
    pub(super) fn surely_ours(&self, pid: u32) -> bool {
        let Ok(status) = self.read(pid, "status") else {
            return false;
        };
        let ids = status.lines().find_map(|l| l.strip_prefix("Uid:"));
        let ids: Option<Vec<u32>> =
            ids.map(|l| l.split_whitespace().map_while(|n| n.parse().ok()).collect());
        ids.is_some_and(|ids| ids.len() == 4 && ids.iter().all(|id| *id == self.uid))
    }

    /// The file of session `sid` that the omp `pid` holds open, looked at through
    /// the open file. `None` also when it was deleted.
    pub(super) fn omp_session_file(&self, pid: u32, sid: &str) -> Option<Metadata> {
        let open = std::fs::read_dir(self.proc_root.join(pid.to_string()).join("fd")).ok()?;
        for entry in open.flatten() {
            let named = std::fs::read_link(entry.path());
            if named.is_ok_and(|file| omp_file_session(&file) == Some(sid)) {
                let file = std::fs::metadata(entry.path()).ok()?;
                return (file.is_file() && file.nlink() > 0).then_some(file);
            }
        }
        None
    }

    /// Whether something that `pid` started, by itself or through another program,
    /// started after `since` and still runs. `None` when that cannot be read. kb's
    /// own watcher does not count: the extension starts it again when kb was away.
    pub(super) fn started_after(&self, pid: u32, since: SystemTime) -> Option<bool> {
        let mut by_parent: BTreeMap<u32, Vec<Program>> = BTreeMap::new();
        for other in pids_in(&self.proc_root, "").ok()? {
            let stat = match self.read(other, "stat") {
                Ok(stat) => stat,
                Err(e) if gone(&e) => continue,
                Err(_) => return None,
            };
            let program = Program { pid: other, stat };
            let parent = program.parent()?;
            by_parent.entry(parent).or_default().push(program);
        }
        let mut next = by_parent.remove(&pid).unwrap_or_default();
        next.retain(|p| self.name_of(p.pid).as_deref() != Some("kb"));
        while let Some(program) = next.pop() {
            if program.ended() {
                continue;
            }
            if process_start(&program.stat, &self.proc_root)? > since {
                return Some(true);
            }
            next.extend(by_parent.remove(&program.pid).unwrap_or_default());
        }
        Some(false)
    }

    /// The program's name (`comm`).
    fn name_of(&self, pid: u32) -> Option<String> {
        let name = self.read(pid, "comm").ok()?;
        Some(name.trim_end_matches('\n').to_string())
    }

    /// The program is another user's. One whose owner cannot be read counts as
    /// this user's: it is then unclear, not absent.
    fn of_another_user(&self, pid: u32) -> bool {
        let Ok(status) = self.read(pid, "status") else {
            return false;
        };
        let owner: Option<u32> = status
            .lines()
            .find_map(|l| l.strip_prefix("Uid:"))
            .and_then(|l| l.split_whitespace().next())
            .and_then(|uid| uid.parse().ok());
        owner.is_some_and(|uid| uid != self.uid)
    }

    /// Look at one program and add what it is to `out`.
    fn report(
        &self,
        out: &mut SessionHoldersData,
        harness: Harness,
        pid: u32,
        look: impl FnOnce(&Program) -> Found,
    ) {
        if self.of_another_user(pid) {
            return;
        }
        let (program, found) = match self.read(pid, "stat") {
            Ok(stat) => {
                let program = Program { pid, stat };
                if program.ended() {
                    return;
                }
                let found = look(&program);
                (program, found)
            }
            Err(e) if gone(&e) => return,
            Err(_) => (
                Program {
                    pid,
                    stat: String::new(),
                },
                Found::unclear([]),
            ),
        };
        if matches!(found, Found::Nothing) {
            return;
        }
        let place = self.place(&program);
        // It ended while it was looked at, and its pid may be another's by now.
        match self.read(pid, "stat") {
            Err(e) if gone(&e) => return,
            Ok(now) if start_ticks(&now) != start_ticks(&program.stat) => return,
            _ => {}
        }
        match found {
            Found::Nothing => {}
            Found::Holds(session_id, stand) => out.holders.push(SessionHolder {
                harness,
                session_id,
                pid,
                started_unix: process_start(&program.stat, &self.proc_root)
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .and_then(|d| i64::try_from(d.as_secs()).ok()),
                place,
                stand,
            }),
            Found::Unclear(sessions) => out.unclear.push(UnclearProgram {
                harness,
                pid,
                place,
                may_hold: sessions.into_iter().collect(),
            }),
        }
    }

    /// The direct parent has the same name: a helper of that program.
    fn is_helper(&self, p: &Program) -> bool {
        let parent = p.parent().and_then(|pid| self.name_of(pid));
        parent.is_some() && parent == self.name_of(p.pid)
    }

    /// `by_name`: the program is called `claude`; otherwise only a record led
    /// to its pid.
    fn claude(&self, p: &Program, sessions: &Path, by_name: bool) -> Found {
        // No record of its own. At a terminal it is a Claude of which kb does
        // not know the session (it may wait at its first question, or keep its
        // records elsewhere).
        let unrecorded = || {
            if by_name && p.has_terminal() && !self.is_helper(p) {
                Found::unclear([])
            } else {
                Found::Nothing
            }
        };
        let record = match read_claude_record(sessions, p.pid) {
            ClaudeLook::Absent => return unrecorded(),
            ClaudeLook::Unreadable {
                session_id,
                written,
            } => {
                // Left by an earlier program with this pid.
                if older_than(written, process_start(&p.stat, &self.proc_root)) {
                    return unrecorded();
                }
                return Found::unclear(session_id);
            }
            ClaudeLook::Read(record) => record,
        };
        match start_ticks(&p.stat) {
            None => Found::unclear([record.session_id]),
            Some(start) if start != record.start => unrecorded(),
            // Without a person at it (a print run, a session in the
            // background) it still may write to the session.
            Some(_) if record.kind.as_deref() != Some("interactive") || !p.has_terminal() => {
                Found::unclear([record.session_id])
            }
            Some(_) => Found::Holds(record.session_id, record.stand),
        }
    }

    fn omp(&self, p: &Program, agent: &Path) -> Found {
        let witness = self.witness(p, agent);
        // What the record of the terminal adds to a doubt.
        let named = match &witness {
            Witness::Names {
                session_id,
                older: false,
                ..
            } => Some(session_id.clone()),
            _ => None,
        };
        let held = match self.held(p.pid, &agent.join("sessions")) {
            Ok(held) => held,
            Err(e) if gone(&e) => return Found::Nothing,
            // Its files cannot be read: any session.
            Err(_) => return Found::unclear([]),
        };
        let mut sessions = held.sessions;
        if sessions.len() == 1 && held.elsewhere.is_empty() {
            let agrees = match (&witness, &named) {
                (Witness::Unreadable, _) => false,
                (_, Some(other)) => sessions.contains(other),
                (_, None) => true,
            };
            if agrees && p.has_terminal() {
                return sessions
                    .pop_first()
                    .map_or(Found::Nothing, |sid| Found::Holds(sid, None));
            }
            sessions.extend(named);
            return Found::Unclear(sessions);
        }
        sessions.extend(held.elsewhere);
        if !sessions.is_empty() {
            sessions.extend(named);
            return Found::Unclear(sessions);
        }
        if self.is_helper(p) {
            return Found::Nothing;
        }
        if held.other {
            return Found::unclear([]);
        }
        // Nothing is open. omp opens the file at its first write, and records
        // the session at its terminal before that: the record names a file that
        // exists when it went on with a session. It leaves a record alone that
        // says the same already, so an older one counts too.
        match witness {
            // It keeps its records elsewhere, or under another name (then an
            // old one is an earlier program's): any session.
            Witness::Silent if p.has_terminal() => Found::unclear([]),
            Witness::Silent => Found::Nothing,
            Witness::Unreadable => Found::unclear([]),
            Witness::Names { older: true, .. } if !self.records_by_terminal(p) => {
                Found::unclear([])
            }
            Witness::Names {
                session_id,
                file,
                older,
            } => match std::fs::metadata(file) {
                // A new session without a message. An old record of one may be
                // an earlier program's.
                Err(e) if e.kind() == ErrorKind::NotFound && !older => Found::Nothing,
                Err(e) if e.kind() == ErrorKind::NotFound => Found::unclear([]),
                _ => Found::unclear([session_id]),
            },
        }
    }

    /// omp names its record after the device at its standard input, and only
    /// without one after the window of tmux, zellij and others.
    fn records_by_terminal(&self, p: &Program) -> bool {
        let Some(pts) = tty_nr(&p.stat).and_then(pts_number) else {
            return false;
        };
        let input = self.proc_root.join(p.pid.to_string()).join("fd/0");
        std::fs::read_link(input).is_ok_and(|to| to == Path::new(&format!("/dev/pts/{pts}")))
    }

    fn witness(&self, p: &Program, agent: &Path) -> Witness {
        let Some(pts) = tty_nr(&p.stat).and_then(pts_number) else {
            return Witness::Silent;
        };
        let started = process_start(&p.stat, &self.proc_root);
        let Some(record) = read_omp_record(agent, pts, started) else {
            return Witness::Silent;
        };
        let older = record.older;
        let named = record.names.and_then(|(_, file)| {
            let session_id = omp_file_session(&file)?.to_string();
            Some(Witness::Names {
                session_id,
                file,
                older,
            })
        });
        match named {
            Some(names) => names,
            // An earlier program left it, in whatever format.
            None if older => Witness::Silent,
            None => Witness::Unreadable,
        }
    }

    /// The session files `pid` holds open, by the names its open files have.
    fn held(&self, pid: u32, root: &Path) -> std::io::Result<Held> {
        let mut roots = vec![root.to_path_buf()];
        // The kernel names a file by its real path.
        roots.extend(std::fs::canonicalize(root).ok());
        let mut held = Held::default();
        for entry in std::fs::read_dir(self.proc_root.join(pid.to_string()).join("fd"))? {
            let file = match entry.and_then(|e| std::fs::read_link(e.path())) {
                Ok(file) => file,
                // Closed since the folder was listed.
                Err(e) if gone(&e) => continue,
                Err(e) => return Err(e),
            };
            let session = omp_file_session(&file).map(str::to_string);
            match roots.iter().find_map(|r| file.strip_prefix(r).ok()) {
                Some(rel) => match session {
                    Some(sid) if rel.components().count() == 2 => {
                        held.sessions.insert(sid);
                    }
                    _ => held.other |= rel.to_string_lossy().contains(".jsonl"),
                },
                None => {
                    let folder = file.parent().and_then(Path::parent);
                    if folder.is_some_and(|f| f.ends_with("sessions")) {
                        held.elsewhere.extend(session);
                    }
                }
            }
        }
        Ok(held)
    }

    fn place(&self, p: &Program) -> HolderPlace {
        let unit = self
            .read(p.pid, "cgroup")
            .ok()
            .and_then(|text| parse_cgroup_path(&text));
        if unit.as_deref().is_some_and(in_holder_unit) {
            return HolderPlace::Inside;
        }
        match &self.terminals {
            Terminals::Units if unit.is_some() => HolderPlace::Outside,
            Terminals::Units => HolderPlace::Unknown,
            Terminals::Panes { pids, complete } => self.place_by_parents(p, pids, *complete),
        }
    }

    fn place_by_parents(&self, p: &Program, panes: &[u32], complete: bool) -> HolderPlace {
        let mut pid = p.pid;
        let mut parent = p.parent();
        for _ in 0..MAX_PARENTS {
            if panes.contains(&pid) {
                return HolderPlace::Inside;
            }
            match parent {
                None => return HolderPlace::Unknown,
                Some(0 | 1) if complete => return HolderPlace::Outside,
                Some(0 | 1) => return HolderPlace::Unknown,
                Some(next) => {
                    pid = next;
                    parent = self
                        .read(next, "stat")
                        .ok()
                        .and_then(|stat| Program { pid: next, stat }.parent());
                }
            }
        }
        HolderPlace::Unknown
    }
}

/// Whether a cgroup path runs through the unit of one of kb's terminals.
fn in_holder_unit(path: &str) -> bool {
    path.split('/').any(|part| {
        part.split_once('@')
            .and_then(|(_, rest)| rest.strip_suffix(".service"))
            .is_some_and(|id| valid_id(id) && holder_unit(id) == part)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::term_sessions::clock_ticks_per_sec;
    use std::os::unix::fs::symlink;
    use std::time::Duration;

    const BOOT: u64 = 1_700_000_000;
    const UID: u32 = 1000;
    const A: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f9";
    const B: &str = "11112222333344445555666677778888";
    const BOTH: [Harness; 2] = [Harness::Claude, Harness::Omp];

    /// A host made of files. A program is started `START` seconds after boot,
    /// at the terminal `pts-<pid>`, by a shell with the pid 50.
    struct Lab {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        host: Host,
    }

    const START: u64 = 500;

    struct Proc<'a> {
        name: &'a str,
        parent: u32,
        terminal: bool,
        state: &'a str,
        start: u64,
        uid: u32,
    }

    fn at_terminal(name: &str) -> Proc<'_> {
        Proc {
            name,
            parent: 50,
            terminal: true,
            state: "S",
            start: START,
            uid: UID,
        }
    }

    impl Lab {
        fn new() -> Lab {
            let tmp = tempfile::tempdir().unwrap();
            // The real path: the kernel names open files by it.
            let root = tmp.path().canonicalize().unwrap();
            for dir in [
                "proc",
                "claude/sessions",
                "agent/sessions/--work--",
                "agent/terminal-sessions",
            ] {
                std::fs::create_dir_all(root.join(dir)).unwrap();
            }
            std::fs::write(root.join("proc/stat"), format!("cpu 1 2\nbtime {BOOT}\n")).unwrap();
            let lab = Lab {
                host: Host {
                    proc_root: root.join("proc"),
                    uid: UID,
                    claude_sessions: Some(root.join("claude/sessions")),
                    omp_agent: Some(root.join("agent")),
                    terminals: Terminals::Units,
                },
                root,
                _tmp: tmp,
            };
            lab.program(50, at_terminal("zsh"));
            lab
        }

        fn proc_dir(&self, pid: u32) -> PathBuf {
            self.host.proc_root.join(pid.to_string())
        }

        fn program(&self, pid: u32, p: Proc<'_>) {
            let dir = self.proc_dir(pid);
            std::fs::create_dir_all(dir.join("fd")).unwrap();
            std::fs::write(dir.join("comm"), format!("{}\n", p.name)).unwrap();
            let uid = p.uid;
            std::fs::write(
                dir.join("status"),
                format!("Name:\t{}\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\n", p.name),
            )
            .unwrap();
            let tty = if p.terminal { (136 << 8) | pid } else { 0 };
            let zeros = vec!["0"; 14].join(" ");
            let ticks = p.start * clock_ticks_per_sec();
            std::fs::write(
                dir.join("stat"),
                format!(
                    "{pid} ({} (x) y) {} {} 1 1 {tty} {zeros} {ticks} 0 0\n",
                    p.name, p.state, p.parent
                ),
            )
            .unwrap();
            self.cgroup(pid, "/user.slice/session-3.scope");
            if !dir.join("fd/0").is_symlink() {
                symlink(format!("/dev/pts/{pid}"), dir.join("fd/0")).unwrap();
            }
        }

        fn cgroup(&self, pid: u32, path: &str) {
            std::fs::write(self.proc_dir(pid).join("cgroup"), format!("0::{path}\n")).unwrap();
        }

        fn claude_record(&self, pid: u32) -> PathBuf {
            self.root.join(format!("claude/sessions/{pid}.json"))
        }

        fn omp_record(&self, pid: u32) -> PathBuf {
            self.root.join(format!("agent/terminal-sessions/pts-{pid}"))
        }

        fn omp_file(&self, sid: &str) -> PathBuf {
            self.root.join(format!(
                "agent/sessions/--work--/2026-12-30T10-00-00-000Z_{sid}.jsonl"
            ))
        }

        fn write_claude(&self, pid: u32, sid: &str, kind: &str, start: u64) {
            let ticks = start * clock_ticks_per_sec();
            std::fs::write(
                self.claude_record(pid),
                format!(
                    r#"{{"pid":{pid},"sessionId":"{sid}","cwd":"/work","procStart":"{ticks}","kind":"{kind}"}}"#
                ),
            )
            .unwrap();
        }

        /// The program opens the session's file.
        fn open(&self, pid: u32, fd: u32, sid: &str) {
            let file = self.omp_file(sid);
            std::fs::write(&file, "{}\n").unwrap();
            symlink(&file, self.proc_dir(pid).join(format!("fd/{fd}"))).unwrap();
        }

        fn write_omp_record(&self, pid: u32, sid: &str) {
            let file = self.omp_file(sid);
            std::fs::write(self.omp_record(pid), format!("/work\n{}\n", file.display())).unwrap();
        }

        /// What the harness leaves on the host when `pid` goes on with `sid`.
        fn hold(&self, harness: Harness, pid: u32, sid: &str) {
            self.program(pid, at_terminal(harness.as_str()));
            match harness {
                Harness::Claude => self.write_claude(pid, sid, "interactive", START),
                _ => {
                    self.open(pid, 20, sid);
                    self.write_omp_record(pid, sid);
                }
            }
        }

        fn look(&self) -> SessionHoldersData {
            session_holders(&self.host)
        }
    }

    fn set_mtime(path: &Path, unix: u64) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(unix))
            .unwrap();
    }

    fn holder(harness: Harness, pid: u32, sid: &str) -> SessionHolder {
        SessionHolder {
            harness,
            session_id: sid.to_string(),
            pid,
            started_unix: Some((BOOT + START) as i64),
            place: HolderPlace::Outside,
            stand: None,
        }
    }

    fn unclear(harness: Harness, pid: u32, may_hold: &[&str]) -> UnclearProgram {
        UnclearProgram {
            harness,
            pid,
            place: HolderPlace::Outside,
            may_hold: may_hold.iter().map(ToString::to_string).collect(),
        }
    }

    fn answer(holders: Vec<SessionHolder>, unclear: Vec<UnclearProgram>) -> SessionHoldersData {
        SessionHoldersData {
            holders,
            unclear,
            unread: vec![],
        }
    }

    #[test]
    fn a_program_at_a_terminal_holds_its_session() {
        for h in BOTH {
            let lab = Lab::new();
            lab.hold(h, 101, A);
            assert_eq!(lab.look(), answer(vec![holder(h, 101, A)], vec![]), "{h:?}");
        }
    }

    /// The words of Claude's own record, and never anything else of it.
    #[test]
    fn a_claude_says_how_it_stands_in_closed_words() {
        use crate::wire::{HolderStatus as S, HolderWait as W};
        let lab = Lab::new();
        lab.hold(Harness::Claude, 101, A);
        let record = std::fs::read_to_string(lab.claude_record(101)).unwrap();
        let look = |more: &str| {
            let with = record.replace('}', &format!("{more}}}"));
            std::fs::write(lab.claude_record(101), with).unwrap();
            lab.look().holders.remove(0).stand
        };
        let at = r#","statusUpdatedAt":1767000000123"#;
        let stands = |status, waits_for| {
            Some(HolderStand {
                status,
                waits_for,
                since_ms: 1_767_000_000_123,
            })
        };
        for (status, waits, want) in [
            ("busy", "", stands(S::Busy, None)),
            ("idle", "", stands(S::Idle, None)),
            ("shell", "", stands(S::Shell, None)),
            ("resting", "", stands(S::Other, None)),
            (
                "waiting",
                "permission prompt",
                stands(S::Waiting, Some(W::Permission)),
            ),
            (
                "waiting",
                "sandbox request",
                stands(S::Waiting, Some(W::Permission)),
            ),
            (
                "waiting",
                "worker request",
                stands(S::Waiting, Some(W::Permission)),
            ),
            (
                "waiting",
                "input needed",
                stands(S::Waiting, Some(W::Question)),
            ),
            (
                "waiting",
                "dialog open",
                stands(S::Waiting, Some(W::Dialog)),
            ),
            (
                "waiting",
                "SECRET words",
                stands(S::Waiting, Some(W::Other)),
            ),
            ("waiting", "", stands(S::Waiting, Some(W::Other))),
        ] {
            let mut more = format!(r#"{at},"status":"{status}""#);
            if !waits.is_empty() {
                more.push_str(&format!(r#","waitingFor":"{waits}""#));
            }
            assert_eq!(look(&more), want, "{status} {waits}");
        }
        // Without the time or the word nothing is said, and it still holds.
        assert_eq!(look(r#","status":"waiting""#), None);
        assert_eq!(look(at), None);
        assert_eq!(lab.look().holders[0].session_id, A);
    }

    /// A record that a program before this one left says nothing of it.
    #[test]
    fn the_stand_of_an_earlier_program_is_not_said() {
        let lab = Lab::new();
        lab.program(101, at_terminal("claude"));
        lab.write_claude(101, A, "interactive", START - 50);
        let record = std::fs::read_to_string(lab.claude_record(101)).unwrap();
        let more = r#","status":"waiting","waitingFor":"input needed","statusUpdatedAt":5}"#;
        std::fs::write(lab.claude_record(101), record.replace('}', more)).unwrap();
        assert!(lab.look().holders.is_empty());
    }

    #[test]
    fn nobody_is_said_only_when_everything_was_read() {
        let lab = Lab::new();
        assert_eq!(lab.look(), answer(vec![], vec![]));
        // No Claude and no omp was ever here.
        std::fs::remove_dir_all(lab.root.join("claude")).unwrap();
        std::fs::remove_dir_all(lab.root.join("agent")).unwrap();
        assert_eq!(lab.look(), answer(vec![], vec![]));
        // The folder of the records is there and cannot be listed.
        std::fs::create_dir_all(lab.root.join("claude")).unwrap();
        std::fs::write(lab.root.join("claude/sessions"), "").unwrap();
        assert_eq!(lab.look().unread, vec![Harness::Claude]);
        // It is not known where the harness keeps its files.
        let mut host = lab.host.clone();
        host.claude_sessions = None;
        host.omp_agent = None;
        assert_eq!(session_holders(&host).unread, BOTH.to_vec());
        // No /proc.
        let mut host = lab.host.clone();
        host.proc_root = lab.root.join("nowhere");
        assert_eq!(session_holders(&host).unread, BOTH.to_vec());
    }

    #[test]
    fn a_reused_pid_and_a_program_that_ended_hold_nothing() {
        for h in BOTH {
            // What the earlier program left is still there; its pid is a shell's.
            let lab = Lab::new();
            lab.hold(h, 101, A);
            std::fs::remove_dir_all(lab.proc_dir(101)).unwrap();
            let mut shell = at_terminal("bash");
            shell.start = START + 90;
            lab.program(101, shell);
            assert_eq!(lab.look(), answer(vec![], vec![]), "{h:?}: a shell");
            // No program at all.
            std::fs::remove_dir_all(lab.proc_dir(101)).unwrap();
            assert_eq!(lab.look(), answer(vec![], vec![]), "{h:?}: gone");
            // Ended, and its parent has not asked how yet.
            let lab = Lab::new();
            lab.hold(h, 101, A);
            let mut zombie = at_terminal(h.as_str());
            zombie.state = "Z";
            lab.program(101, zombie);
            assert_eq!(lab.look(), answer(vec![], vec![]), "{h:?}: zombie");
        }
        // The pid is a new Claude's, which has not written its own record yet:
        // the old record is not believed, and nobody is not claimed either.
        let lab = Lab::new();
        lab.program(101, at_terminal("claude"));
        lab.write_claude(101, A, "interactive", START - 100);
        assert_eq!(
            lab.look(),
            answer(vec![], vec![unclear(Harness::Claude, 101, &[])])
        );
    }

    #[test]
    fn two_programs_on_one_session_are_two_holders() {
        for h in BOTH {
            let lab = Lab::new();
            lab.hold(h, 102, A);
            lab.hold(h, 101, A);
            lab.hold(h, 103, B);
            assert_eq!(
                lab.look().holders,
                vec![holder(h, 101, A), holder(h, 102, A), holder(h, 103, B)],
                "{h:?}"
            );
        }
    }

    #[test]
    fn a_program_that_was_updated_while_it_runs_still_holds_its_session() {
        for h in BOTH {
            let lab = Lab::new();
            lab.hold(h, 101, A);
            symlink("/opt/tool (deleted)", lab.proc_dir(101).join("exe")).unwrap();
            assert_eq!(lab.look(), answer(vec![holder(h, 101, A)], vec![]), "{h:?}");
        }
    }

    #[test]
    fn a_helper_is_no_holder_and_hides_nobody() {
        for h in BOTH {
            let lab = Lab::new();
            lab.hold(h, 101, A);
            // Started by the program itself, at the same terminal.
            let mut helper = at_terminal(h.as_str());
            helper.parent = 101;
            lab.program(120, helper);
            // Started by something else, without a terminal.
            let mut helper = at_terminal(h.as_str());
            helper.terminal = false;
            lab.program(121, helper);
            assert_eq!(lab.look(), answer(vec![holder(h, 101, A)], vec![]), "{h:?}");
        }
    }

    #[test]
    fn a_program_without_a_terminal_only_may_hold_its_session() {
        for h in BOTH {
            let lab = Lab::new();
            lab.hold(h, 101, A);
            let mut program = at_terminal(h.as_str());
            program.terminal = false;
            lab.program(101, program);
            assert_eq!(
                lab.look(),
                answer(vec![], vec![unclear(h, 101, &[A])]),
                "{h:?}"
            );
        }
        // Claude says itself that nobody is at it.
        let lab = Lab::new();
        lab.program(101, at_terminal("claude"));
        lab.write_claude(101, A, "print", START);
        assert_eq!(
            lab.look(),
            answer(vec![], vec![unclear(Harness::Claude, 101, &[A])])
        );
    }

    #[test]
    fn programs_of_another_user_do_not_count() {
        for h in BOTH {
            let lab = Lab::new();
            lab.hold(h, 101, A);
            let mut program = at_terminal(h.as_str());
            program.uid = UID + 1;
            lab.program(101, program);
            assert_eq!(lab.look(), answer(vec![], vec![]), "{h:?}");
            // Whose it is cannot be read: it is not left out.
            std::fs::remove_file(lab.proc_dir(101).join("status")).unwrap();
            assert_eq!(lab.look().holders.len(), 1, "{h:?}");
        }
    }

    #[test]
    fn a_symlinked_record_is_never_followed_and_is_not_nobody() {
        for (h, may) in [(Harness::Claude, vec![]), (Harness::Omp, vec![A])] {
            let lab = Lab::new();
            lab.hold(h, 101, A);
            let record = match h {
                Harness::Claude => lab.claude_record(101),
                _ => lab.omp_record(101),
            };
            let real = lab.root.join("real");
            std::fs::rename(&record, &real).unwrap();
            symlink(&real, &record).unwrap();
            assert_eq!(
                lab.look(),
                answer(vec![], vec![unclear(h, 101, &may)]),
                "{h:?}"
            );
        }
    }

    #[test]
    fn a_record_in_an_unknown_format_is_not_nobody() {
        for text in ["", "{not json", "{}", r#"{"v":2,"session":"x"}"#] {
            let lab = Lab::new();
            lab.hold(Harness::Claude, 101, A);
            std::fs::write(lab.claude_record(101), text).unwrap();
            assert_eq!(
                lab.look(),
                answer(vec![], vec![unclear(Harness::Claude, 101, &[])]),
                "claude {text:?}"
            );
            let lab = Lab::new();
            lab.hold(Harness::Omp, 101, A);
            std::fs::write(lab.omp_record(101), text).unwrap();
            assert_eq!(
                lab.look(),
                answer(vec![], vec![unclear(Harness::Omp, 101, &[A])]),
                "omp {text:?}"
            );
        }
        // A Claude record without a start time still names the session.
        let lab = Lab::new();
        lab.hold(Harness::Claude, 101, A);
        std::fs::write(
            lab.claude_record(101),
            format!(r#"{{"pid":101,"sessionId":"{A}","kind":"interactive"}}"#),
        )
        .unwrap();
        assert_eq!(
            lab.look().unclear,
            vec![unclear(Harness::Claude, 101, &[A])]
        );
        // The same under a pid that is another program's by now is a leftover.
        lab.program(101, at_terminal("bash"));
        set_mtime(&lab.claude_record(101), BOOT + START - 100);
        assert_eq!(lab.look(), answer(vec![], vec![]));
    }

    #[test]
    fn a_claude_at_a_terminal_without_a_record_is_not_nobody() {
        let lab = Lab::new();
        lab.program(101, at_terminal("claude"));
        assert_eq!(
            lab.look(),
            answer(vec![], vec![unclear(Harness::Claude, 101, &[])])
        );
        // A record counts for a program of any name.
        let lab = Lab::new();
        lab.program(101, at_terminal("node"));
        lab.write_claude(101, A, "interactive", START);
        assert_eq!(
            lab.look(),
            answer(vec![holder(Harness::Claude, 101, A)], vec![])
        );
    }

    #[test]
    fn an_old_omp_record_of_the_terminal_says_nothing_about_a_held_file() {
        let lab = Lab::new();
        lab.hold(Harness::Omp, 101, A);
        lab.write_omp_record(101, B);
        // Written since the program started: the two disagree.
        assert_eq!(
            lab.look(),
            answer(vec![], vec![unclear(Harness::Omp, 101, &[A, B])])
        );
        // Written by an earlier program at this terminal, in any format.
        set_mtime(&lab.omp_record(101), BOOT + START - 100);
        let holds = answer(vec![holder(Harness::Omp, 101, A)], vec![]);
        assert_eq!(lab.look(), holds);
        std::fs::write(lab.omp_record(101), "old format").unwrap();
        set_mtime(&lab.omp_record(101), BOOT + START - 100);
        assert_eq!(lab.look(), holds);
        // None at all.
        std::fs::remove_file(lab.omp_record(101)).unwrap();
        assert_eq!(lab.look(), holds);
    }

    #[test]
    fn an_omp_without_a_message_is_not_listed() {
        let lab = Lab::new();
        lab.program(101, at_terminal("omp"));
        // Its record names the file it will write.
        lab.write_omp_record(101, A);
        assert_eq!(lab.look(), answer(vec![], vec![]));
        // The file is there: it may go on with that session, also when the
        // record is older, and with no other.
        std::fs::write(lab.omp_file(A), "{}\n").unwrap();
        let may = answer(vec![], vec![unclear(Harness::Omp, 101, &[A])]);
        assert_eq!(lab.look(), may);
        set_mtime(&lab.omp_record(101), BOOT + START - 100);
        assert_eq!(lab.look(), may);
    }

    #[test]
    fn an_omp_at_a_terminal_without_a_record_of_its_own_is_not_nobody() {
        let any = answer(vec![], vec![unclear(Harness::Omp, 101, &[])]);
        // It may have gone on with a session: the file is not open yet, and
        // its record is not where kb looks.
        let lab = Lab::new();
        lab.program(101, at_terminal("omp"));
        assert_eq!(lab.look(), any, "no record");
        // What an earlier program left at this terminal, in another format.
        let old = |lab: &Lab| set_mtime(&lab.omp_record(101), BOOT + START - 100);
        std::fs::write(lab.omp_record(101), "old format").unwrap();
        old(&lab);
        assert_eq!(lab.look(), any, "old format");
        // An earlier program's new session, which was never written.
        lab.write_omp_record(101, A);
        old(&lab);
        assert_eq!(lab.look(), any, "a file that never came");
        // An earlier program's session; this one names its record otherwise.
        std::fs::write(lab.omp_file(A), "{}\n").unwrap();
        let input = lab.proc_dir(101).join("fd/0");
        std::fs::remove_file(&input).unwrap();
        symlink("/dev/null", &input).unwrap();
        assert_eq!(lab.look(), any, "no terminal at its input");
        // A helper without a terminal is still nobody.
        let lab = Lab::new();
        let mut helper = at_terminal("omp");
        helper.terminal = false;
        lab.program(101, helper);
        assert_eq!(lab.look(), answer(vec![], vec![]));
    }

    #[test]
    fn an_omp_whose_open_files_do_not_name_one_session_is_not_nobody() {
        // Two sessions.
        let lab = Lab::new();
        lab.hold(Harness::Omp, 101, A);
        lab.open(101, 21, B);
        assert_eq!(
            lab.look().unclear,
            vec![unclear(Harness::Omp, 101, &[A, B])]
        );
        // Only an agent's transcript, or a session file that was deleted.
        for name in ["2026_x/Explorer.jsonl", "2026_x.jsonl (deleted)"] {
            let lab = Lab::new();
            lab.program(101, at_terminal("omp"));
            let file = lab.root.join("agent/sessions/--work--").join(name);
            symlink(file, lab.proc_dir(101).join("fd/20")).unwrap();
            assert_eq!(
                lab.look().unclear,
                vec![unclear(Harness::Omp, 101, &[])],
                "{name}"
            );
        }
        // An omp that keeps its sessions in another folder.
        let lab = Lab::new();
        lab.program(101, at_terminal("omp"));
        symlink(
            format!("/other/sessions/--work--/2026_{A}.jsonl"),
            lab.proc_dir(101).join("fd/20"),
        )
        .unwrap();
        assert_eq!(lab.look().unclear, vec![unclear(Harness::Omp, 101, &[A])]);
        // Its open files cannot be listed.
        let lab = Lab::new();
        lab.hold(Harness::Omp, 101, A);
        std::fs::remove_dir_all(lab.proc_dir(101).join("fd")).unwrap();
        std::fs::write(lab.proc_dir(101).join("fd"), "").unwrap();
        assert_eq!(
            lab.look(),
            answer(vec![], vec![unclear(Harness::Omp, 101, &[])])
        );
    }

    #[test]
    fn an_agents_file_beside_the_session_changes_nothing() {
        let lab = Lab::new();
        lab.hold(Harness::Omp, 101, A);
        for (fd, name) in [
            (21, "2026_x/Explorer.jsonl"),
            (22, ".omp-cold-101 (deleted)"),
        ] {
            let file = lab.root.join("agent/sessions/--work--").join(name);
            symlink(file, lab.proc_dir(101).join(format!("fd/{fd}"))).unwrap();
        }
        assert_eq!(
            lab.look(),
            answer(vec![holder(Harness::Omp, 101, A)], vec![])
        );
    }

    #[test]
    fn the_place_comes_from_the_unit_of_the_terminal() {
        let slice = "/user.slice/user@1000.service/app.slice";
        for h in BOTH {
            let lab = Lab::new();
            lab.hold(h, 101, A);
            let place = || lab.look().holders[0].place;
            lab.cgroup(101, &format!("{slice}/kb-term@abcd1234.service"));
            assert_eq!(place(), HolderPlace::Inside, "{h:?}");
            for outside in ["kb-termd.service", "kb-tap@abcd1234.service", "x@y.service"] {
                lab.cgroup(101, &format!("{slice}/{outside}"));
                assert_eq!(place(), HolderPlace::Outside, "{h:?} {outside}");
            }
            // It cannot be read: never "outside".
            std::fs::remove_file(lab.proc_dir(101).join("cgroup")).unwrap();
            assert_eq!(place(), HolderPlace::Unknown, "{h:?}");
        }
    }

    #[test]
    fn without_units_the_place_comes_from_the_panes() {
        for h in BOTH {
            let mut lab = Lab::new();
            lab.hold(h, 101, A);
            let mut shell = at_terminal("zsh");
            shell.parent = 1;
            lab.program(50, shell);
            let mut place = |pids: &[u32], complete| {
                lab.host.terminals = Terminals::Panes {
                    pids: pids.to_vec(),
                    complete,
                };
                lab.look().holders[0].place
            };
            assert_eq!(place(&[101], true), HolderPlace::Inside, "{h:?}: itself");
            assert_eq!(place(&[50], true), HolderPlace::Inside, "{h:?}: its shell");
            assert_eq!(place(&[77], true), HolderPlace::Outside, "{h:?}");
            // A terminal did not say which pane it has.
            assert_eq!(place(&[77], false), HolderPlace::Unknown, "{h:?}");
        }
    }

    #[test]
    fn a_terminal_that_does_not_tell_its_pane_leaves_the_place_open() {
        let tmp = tempfile::tempdir().unwrap();
        let ended = crate::runner::discovery::gone_entry(tmp.path(), "abcd1234");
        let mut live = ended.clone();
        live.ended = None;
        live.pane_pid = Some(77);
        let mut silent = live.clone();
        silent.pane_pid = None;
        // The pid of a pane that is over may be another program's by now.
        let mut dead = live.clone();
        dead.pane_pid = Some(88);
        dead.pane_dead = true;
        let panes = |complete| Terminals::Panes {
            pids: vec![77],
            complete,
        };
        assert_eq!(Terminals::of(&[ended, live.clone(), dead]), panes(true));
        assert_eq!(Terminals::of(&[live, silent]), panes(false));
    }
}
