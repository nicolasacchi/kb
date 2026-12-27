//! Heavy jobs one after the other: `kb-term turn -- <command>`.
//!
//! A machine with slow disks finishes twelve builds sooner one after the other
//! than all at once. So a build, a big copy or a measurement waits in one queue
//! per user until it is its turn. There is no server: the queue is a folder of
//! files, every waiter looks for itself, and the runner only reads the same
//! folder to show it in the web app.
//!
//! **The folder** ([`default_dir`]) is `turns` in kb-term's run folder, mode
//! 0700, on tmpfs. It holds one JSON file per job ([`Ticket`]), the lock and the
//! last number given.
//!
//! **Who may start.** Every change is made under `flock` on the lock file, the
//! step "I am next, so now I run" above all ([`Queue::try_start`]): two jobs can
//! never both find the place free. Files are written beside their place and
//! renamed, so a reader without the lock sees whole tickets.
//!
//! **Who is still there.** A ticket names its processes by pid AND start time,
//! because a pid comes back. A ticket whose processes are all gone does not
//! count and is removed by the next one that changes the queue.
//!
//! **Stop** is a word in the ticket. The process that owns the job reads it and
//! ends its own command (`job`), so nobody signals a pid they only read about.

pub mod cli;
mod job;

use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::doctor::RUN_LAYOUT_ROOT;
use crate::runner::ids;
use crate::runner::kill::now_unix;
use crate::wire::{TurnAct, TurnRow, TurnState, TurnsData};

/// Set for the command to the id of its ticket: a job inside a job runs at once.
pub const TURN_ID_ENV: &str = "KB_TERM_TURN_ID";

/// How many jobs may run at once.
pub const TURNS_ENV: &str = "KB_TERM_TURNS";

/// The most [`TURNS_ENV`] may allow.
const TURNS_MAX: usize = 64;

/// The folder's name inside the run folder.
const DIR_NAME: &str = "turns";

/// The lock is held for a few file operations only. Longer than this means that
/// its holder is stopped, and then waiting has no end.
const LOCK_PATIENCE: Duration = Duration::from_secs(5);

/// One process, as `/proc` tells it apart from a later one with its pid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Process {
    pub pid: u32,
    /// Field 22 of `/proc/<pid>/stat`: clock ticks since boot.
    pub start: u64,
}

/// One job in the queue: the content of `<id>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ticket {
    pub id: String,
    /// Its place: the lowest number is next. "First" gives one below all others.
    pub number: i64,
    /// The `kb-term turn` that waits, or stands around the command.
    pub owner: Process,
    /// The process that ends the command when the owner is gone. While it is
    /// there the command may be too, so the job still counts as running.
    #[serde(default)]
    pub guard: Option<Process>,
    pub state: TurnState,
    pub name: String,
    pub folder: String,
    pub term_id: Option<String>,
    /// Since when it is in this state (unix seconds).
    pub since_unix: i64,
    /// Somebody asked to end it.
    #[serde(default)]
    pub stop: bool,
}

impl Ticket {
    fn row(&self) -> TurnRow {
        TurnRow {
            id: self.id.clone(),
            name: self.name.clone(),
            folder: self.folder.clone(),
            term_id: self.term_id.clone(),
            state: self.state,
            since_unix: self.since_unix,
            stopping: self.stop,
        }
    }
}

/// What a new job says about itself.
#[derive(Debug, Clone)]
pub struct NewTicket {
    pub owner: Process,
    pub name: String,
    pub folder: String,
    pub term_id: Option<String>,
}

/// What [`Queue::try_start`] decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The job is marked as running: start it.
    Run,
    /// Somebody else is before it, or runs.
    Wait,
    /// Somebody asked to end it; its ticket is gone.
    Stopped,
}

/// Where one job stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The jobs that run.
    pub running: Vec<Ticket>,
    /// How many wait before it.
    pub ahead: usize,
}

impl Place {
    /// `None` when `id` is not in the queue.
    pub fn of(all: &[Ticket], id: &str) -> Option<Place> {
        let me = all.iter().find(|t| t.id == id)?;
        Some(Place {
            running: all
                .iter()
                .filter(|t| t.id != id && t.state == TurnState::Running)
                .cloned()
                .collect(),
            ahead: all
                .iter()
                // One that was asked to end does not hold up the rest.
                .filter(|t| t.state == TurnState::Waiting && !t.stop && t.number < me.number)
                .count(),
        })
    }

    pub fn is_next(&self, allowed: usize) -> bool {
        self.ahead == 0 && self.running.len() < allowed
    }

    /// Everybody before it, those that run included.
    pub fn before(&self) -> usize {
        self.running.len() + self.ahead
    }
}

/// The queue in one folder.
#[derive(Debug, Clone)]
pub struct Queue {
    dir: PathBuf,
    /// `/proc`; tests point it at a fixture tree.
    proc_root: PathBuf,
}

/// The lock, held until it is dropped.
struct Locked {
    _file: File,
}

impl Queue {
    pub fn at(dir: PathBuf, proc_root: PathBuf) -> Self {
        Queue { dir, proc_root }
    }

    /// The queue beside a runner's sockets.
    pub fn in_run_dir(run_dir: &Path, proc_root: PathBuf) -> Self {
        Queue::at(run_dir.join(DIR_NAME), proc_root)
    }

    /// Everybody in the queue, those that run first, then in order. Takes no
    /// lock and changes nothing. No folder is an empty queue.
    pub fn look(&self) -> io::Result<Vec<Ticket>> {
        let mut all = self.read_all()?;
        all.retain(|t| self.is_alive(t));
        Ok(all)
    }

    /// The ticket of `id` as it stands in the folder now.
    pub fn ticket(&self, id: &str) -> io::Result<Option<Ticket>> {
        match fs::read(self.file(id)) {
            Ok(raw) => Ok(serde_json::from_slice(&raw).ok()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Take a number.
    pub fn join(&self, new: NewTicket) -> io::Result<Ticket> {
        let _lock = self.lock()?;
        let all = self.swept()?;
        // The highest number in use counts too: the file may be damaged.
        let last = fs::read_to_string(self.dir.join("last"))
            .ok()
            .and_then(|s| s.trim().parse::<i64>().ok())
            .into_iter()
            .chain(all.iter().map(|t| t.number))
            .max()
            .unwrap_or(0);
        let number = last.max(0) + 1;
        self.put("last", number.to_string().as_bytes())?;
        let ticket = Ticket {
            id: ids::random_id().map_err(|e| io::Error::other(e.message()))?,
            number,
            owner: new.owner,
            guard: None,
            state: TurnState::Waiting,
            name: new.name,
            folder: new.folder,
            term_id: new.term_id,
            since_unix: unix_secs(),
            stop: false,
        };
        self.write(&ticket)?;
        Ok(ticket)
    }

    /// Mark `me` as running when it is next. `me` is brought up to date with
    /// what others wrote into its ticket.
    pub fn try_start(&self, me: &mut Ticket, guard: Process, allowed: usize) -> io::Result<Step> {
        let _lock = self.lock()?;
        let mut all = self.swept()?;
        match all.iter().find(|t| t.id == me.id) {
            Some(t) => *me = t.clone(),
            // Somebody emptied the folder: back to the same place.
            None => {
                self.write(me)?;
                all.push(me.clone());
            }
        }
        if me.stop {
            self.remove(&me.id)?;
            return Ok(Step::Stopped);
        }
        if !Place::of(&all, &me.id).is_some_and(|p| p.is_next(allowed)) {
            return Ok(Step::Wait);
        }
        let running = Ticket {
            state: TurnState::Running,
            since_unix: unix_secs(),
            guard: Some(guard),
            ..me.clone()
        };
        self.write(&running)?;
        *me = running;
        Ok(Step::Run)
    }

    /// Write `me` again after somebody emptied the folder, so that a job that
    /// runs keeps its place.
    pub fn put_back(&self, me: &Ticket) -> io::Result<()> {
        let _lock = self.lock()?;
        if self.ticket(&me.id)?.is_none() {
            self.write(me)?;
        }
        Ok(())
    }

    /// Leave the queue.
    pub fn leave(&self, id: &str) -> io::Result<()> {
        // Without the lock at worst one "stop" or "first" is written behind it,
        // into a ticket whose processes are gone.
        let _lock = self.lock();
        self.remove(id)
    }

    /// Do `act` to `id` and answer the queue as it is then; `None` when there is
    /// no such job. "First" changes nothing for one that runs already.
    pub fn act(&self, id: &str, act: TurnAct) -> io::Result<Option<Vec<Ticket>>> {
        if !ids::valid_id(id) {
            return Ok(None);
        }
        let _lock = self.lock()?;
        let mut all = self.swept()?;
        let least = all
            .iter()
            .filter(|t| t.state == TurnState::Waiting && t.id != id)
            .map(|t| t.number)
            .min();
        let Some(t) = all.iter_mut().find(|t| t.id == id) else {
            return Ok(None);
        };
        match act {
            TurnAct::First => {
                let Some(least) = least.filter(|n| *n < t.number) else {
                    return Ok(Some(all));
                };
                if t.state == TurnState::Waiting {
                    t.number = least - 1;
                }
            }
            TurnAct::Stop => t.stop = true,
        }
        self.write(t)?;
        sort(&mut all);
        Ok(Some(all))
    }

    fn file(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    fn lock(&self) -> io::Result<Locked> {
        make_private(&self.dir)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(self.dir.join("lock"))?;
        let end = Instant::now() + LOCK_PATIENCE;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Locked { _file: file }),
                Err(TryLockError::Error(e)) if e.kind() != ErrorKind::Interrupted => return Err(e),
                Err(_) if Instant::now() >= end => {
                    return Err(io::Error::new(
                        ErrorKind::TimedOut,
                        "another process holds the lock of the queue",
                    ));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }

    /// Everybody in the folder, in order. What is no ticket is left alone.
    fn read_all(&self) -> io::Result<Vec<Ticket>> {
        let dir = match fs::read_dir(&self.dir) {
            Ok(dir) => dir,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut all = Vec::new();
        for entry in dir {
            let name = entry?.file_name();
            let id = name.to_str().and_then(|n| n.strip_suffix(".json"));
            if let Some(id) = id.filter(|id| ids::valid_id(id)) {
                all.extend(self.ticket(id)?.filter(|t| t.id == id));
            }
        }
        sort(&mut all);
        Ok(all)
    }

    /// [`Self::read_all`] after the tickets of processes that are gone were
    /// removed. Call it under the lock.
    fn swept(&self) -> io::Result<Vec<Ticket>> {
        let all = self.read_all()?;
        let (alive, gone): (Vec<_>, Vec<_>) = all.into_iter().partition(|t| self.is_alive(t));
        for t in gone {
            self.remove(&t.id)?;
        }
        Ok(alive)
    }

    fn is_alive(&self, t: &Ticket) -> bool {
        [Some(t.owner), t.guard]
            .into_iter()
            .flatten()
            .any(|p| Stat::of(&self.proc_root, p.pid).is_some_and(|s| s.lives_as(p)))
    }

    fn write(&self, t: &Ticket) -> io::Result<()> {
        self.put(&format!("{}.json", t.id), &serde_json::to_vec(t)?)
    }

    /// Write beside the place and rename. Call it under the lock: the name of
    /// the file in between is always the same, so a crash leaves at most one.
    fn put(&self, name: &str, body: &[u8]) -> io::Result<()> {
        let new = self.dir.join("new");
        fs::write(&new, body)?;
        fs::rename(&new, self.dir.join(name))
    }

    fn remove(&self, id: &str) -> io::Result<()> {
        match fs::remove_file(self.file(id)) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

fn sort(all: &mut [Ticket]) {
    all.sort_by_key(|t| (t.state == TurnState::Waiting, t.number));
}

/// The queue as the runner's `turns` op, the web app and `--json` show it.
pub fn data(all: &[Ticket]) -> TurnsData {
    TurnsData {
        turns: all.iter().map(Ticket::row).collect(),
    }
}

fn unix_secs() -> i64 {
    i64::try_from(now_unix()).unwrap_or(i64::MAX)
}

/// The few fields of `/proc/<pid>/stat` that are needed here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stat {
    state: char,
    group: i32,
    start: u64,
}

impl Stat {
    fn of(proc_root: &Path, pid: u32) -> Option<Stat> {
        let path = proc_root.join(pid.to_string()).join("stat");
        Stat::parse(&fs::read_to_string(path).ok()?)
    }

    /// The program's name stands in parentheses and may hold spaces and
    /// parentheses, so the fields are counted after the last `)`: the state is
    /// field 3, the group 5, the start 22.
    fn parse(line: &str) -> Option<Stat> {
        let mut rest = line[line.rfind(')')? + 1..].split_whitespace();
        Some(Stat {
            state: rest.next()?.chars().next()?,
            group: rest.nth(1)?.parse().ok()?,
            start: rest.nth(16)?.parse().ok()?,
        })
    }

    /// Ended, and only its parent has not asked how yet.
    fn is_zombie(&self) -> bool {
        matches!(self.state, 'Z' | 'X')
    }

    fn lives_as(&self, p: Process) -> bool {
        self.start == p.start && !self.is_zombie()
    }
}

impl Process {
    /// The process `pid` as it is now.
    pub fn of(pid: u32) -> io::Result<Process> {
        let stat = Stat::of(Path::new("/proc"), pid)
            .ok_or_else(|| io::Error::other(format!("cannot read /proc/{pid}/stat")))?;
        Ok(Process {
            pid,
            start: stat.start,
        })
    }
}

/// The queue's folder on this host: in kb-term's run folder when that is this
/// user's, so that the runner sees the queue too. A host without the runner has
/// no such folder, and the user's own runtime folder takes its place.
pub fn default_dir() -> io::Result<PathBuf> {
    // SAFETY: no arguments, cannot fail.
    let uid = unsafe { libc::geteuid() };
    let env = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    dir_for(env("KB_TERM_RUN_DIR"), env("XDG_RUNTIME_DIR"), uid)
}

fn dir_for(run_dir: Option<OsString>, xdg: Option<OsString>, uid: u32) -> io::Result<PathBuf> {
    let is_ours = |dir: &Path| {
        dir.is_absolute() && fs::metadata(dir).is_ok_and(|m| m.is_dir() && m.uid() == uid)
    };
    let run_dir = run_dir.map_or_else(|| PathBuf::from(RUN_LAYOUT_ROOT), PathBuf::from);
    if is_ours(&run_dir) {
        return Ok(run_dir.join(DIR_NAME));
    }
    xdg.map(PathBuf::from)
        .into_iter()
        .chain([PathBuf::from(format!("/run/user/{uid}"))])
        .find(|dir| is_ours(dir))
        .map(|dir| dir.join("kb-term").join(DIR_NAME))
        .ok_or_else(|| {
            io::Error::new(
                ErrorKind::NotFound,
                format!(
                    "neither {} nor a runtime folder of this user is there",
                    run_dir.display()
                ),
            )
        })
}

/// Create `dir`, or check that it is this user's and make it private.
fn make_private(dir: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let meta = fs::symlink_metadata(dir)?;
    // SAFETY: no arguments, cannot fail.
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            format!("{} belongs to somebody else", dir.display()),
        ));
    }
    if meta.permissions().mode() & 0o077 != 0 {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// How many jobs may run at once: [`TURNS_ENV`], else the number in the file
/// `turns` beside `kb-term.conf` (a terminal's own environment is built from a
/// fixed list, so the file is what reaches every agent), else one.
pub fn allowed() -> usize {
    let file = std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".local/share/kb-term/turns"))
        .and_then(|path| fs::read_to_string(path).ok());
    std::env::var(TURNS_ENV)
        .ok()
        .as_deref()
        .and_then(parse_allowed)
        .or_else(|| file.as_deref().and_then(parse_allowed))
        .unwrap_or(1)
}

fn parse_allowed(text: &str) -> Option<usize> {
    let n = text.trim().parse::<usize>().ok()?;
    (n > 0).then_some(n.min(TURNS_MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A queue over a `/proc` made of files.
    struct Rig {
        _tmp: tempfile::TempDir,
        queue: Queue,
        proc_root: PathBuf,
    }

    const GUARD: Process = Process { pid: 999, start: 1 };

    impl Rig {
        fn new() -> Rig {
            let tmp = tempfile::tempdir().unwrap();
            let proc_root = tmp.path().join("proc");
            let queue = Queue::at(tmp.path().join("run/turns"), proc_root.clone());
            Rig {
                _tmp: tmp,
                queue,
                proc_root,
            }
        }

        /// Let `pid` exist, in `state`, started at `start`.
        fn process(&self, pid: u32, state: char, start: u64) -> Process {
            let dir = self.proc_root.join(pid.to_string());
            fs::create_dir_all(&dir).unwrap();
            let middle = "0 ".repeat(16);
            let line = format!("{pid} (a ) b) {state} 1 {pid} {middle}{start} 0 0\n");
            fs::write(dir.join("stat"), line).unwrap();
            Process { pid, start }
        }

        fn gone(&self, pid: u32) {
            fs::remove_dir_all(self.proc_root.join(pid.to_string())).unwrap();
        }

        fn join(&self, pid: u32) -> Ticket {
            let owner = self.process(pid, 'S', u64::from(pid));
            self.queue
                .join(NewTicket {
                    owner,
                    name: format!("job {pid}"),
                    folder: "demo".to_string(),
                    term_id: None,
                })
                .unwrap()
        }

        fn names(&self) -> Vec<String> {
            let all = self.queue.look().unwrap();
            all.into_iter().map(|t| t.name).collect()
        }

        fn start(&self, t: &mut Ticket, allowed: usize) -> Step {
            self.queue.try_start(t, GUARD, allowed).unwrap()
        }
    }

    #[test]
    fn stat_fields_are_counted_after_the_last_parenthesis() {
        let line = "42 (we) (ird) S 7 40 40 34816 40 4194304 1 2 3 4 5 6 7 8 20 0 1 0 98765 1 2";
        let want = Stat {
            state: 'S',
            group: 40,
            start: 98765,
        };
        assert_eq!(Stat::parse(line), Some(want));
        assert_eq!(Stat::parse("42 (x) S 7"), None);
        assert_eq!(Stat::parse("garbage"), None);
    }

    #[test]
    fn one_after_the_other_in_the_order_they_came() {
        let rig = Rig::new();
        let (mut a, mut b, mut c) = (rig.join(1), rig.join(2), rig.join(3));
        assert_eq!(rig.start(&mut c, 1), Step::Wait);
        assert_eq!(rig.start(&mut b, 1), Step::Wait);
        assert_eq!(rig.start(&mut a, 1), Step::Run);
        assert_eq!(rig.start(&mut b, 1), Step::Wait, "one runs already");
        let place = Place::of(&rig.queue.look().unwrap(), &c.id).unwrap();
        assert_eq!((place.before(), place.ahead), (2, 1));
        rig.queue.leave(&a.id).unwrap();
        assert_eq!(rig.start(&mut c, 1), Step::Wait, "b came before c");
        assert_eq!(rig.start(&mut b, 1), Step::Run);
        assert_eq!(rig.names(), ["job 2", "job 3"]);
    }

    #[test]
    fn a_higher_limit_lets_that_many_run() {
        let rig = Rig::new();
        let (mut a, mut b, mut c) = (rig.join(1), rig.join(2), rig.join(3));
        assert_eq!(rig.start(&mut a, 2), Step::Run);
        assert_eq!(rig.start(&mut c, 2), Step::Wait, "b is before it");
        assert_eq!(rig.start(&mut b, 2), Step::Run);
        assert_eq!(rig.start(&mut c, 2), Step::Wait);
    }

    #[test]
    fn a_ticket_counts_only_while_the_very_process_lives() {
        let rig = Rig::new();
        let (mut a, mut b) = (rig.join(1), rig.join(2));
        assert_eq!(rig.start(&mut a, 1), Step::Run);
        // The pid came back as another process.
        rig.process(1, 'S', 77);
        assert_eq!(rig.names(), ["job 2"]);
        assert_eq!(rig.start(&mut b, 1), Step::Run);
        assert!(!rig.queue.file(&a.id).exists(), "the stale ticket goes");
        // Ended, and nobody collected it.
        rig.process(2, 'Z', 2);
        assert!(rig.names().is_empty());
    }

    #[test]
    fn a_job_whose_owner_was_killed_counts_until_its_guard_is_done() {
        let rig = Rig::new();
        rig.process(GUARD.pid, 'S', GUARD.start);
        let (mut a, mut b) = (rig.join(1), rig.join(2));
        assert_eq!(rig.start(&mut a, 1), Step::Run);
        rig.gone(1);
        assert_eq!(rig.start(&mut b, 1), Step::Wait, "its command may run");
        rig.gone(GUARD.pid);
        assert_eq!(rig.start(&mut b, 1), Step::Run);
    }

    #[test]
    fn first_changes_the_order_among_those_that_wait() {
        let rig = Rig::new();
        let (mut a, b, mut c) = (rig.join(1), rig.join(2), rig.join(3));
        assert_eq!(rig.start(&mut a, 1), Step::Run);
        let all = rig.queue.act(&c.id, TurnAct::First).unwrap().unwrap();
        assert_eq!(all, rig.queue.look().unwrap());
        assert_eq!(rig.names(), ["job 1", "job 3", "job 2"]);
        // One that runs stays where it is, and a new one comes last.
        rig.queue.act(&a.id, TurnAct::First).unwrap().unwrap();
        rig.join(4);
        assert_eq!(rig.names(), ["job 1", "job 3", "job 2", "job 4"]);
        rig.queue.act(&b.id, TurnAct::First).unwrap().unwrap();
        assert_eq!(rig.names(), ["job 1", "job 2", "job 3", "job 4"]);
        rig.queue.leave(&a.id).unwrap();
        assert_eq!(rig.start(&mut c, 1), Step::Wait);
    }

    #[test]
    fn stop_is_read_by_the_job_itself() {
        let rig = Rig::new();
        let (mut a, mut b, mut c) = (rig.join(1), rig.join(2), rig.join(3));
        assert_eq!(rig.start(&mut a, 1), Step::Run);
        for t in [&a, &b] {
            rig.queue.act(&t.id, TurnAct::Stop).unwrap().unwrap();
            assert!(rig.queue.ticket(&t.id).unwrap().unwrap().stop);
        }
        rig.queue.leave(&a.id).unwrap();
        assert_eq!(rig.start(&mut c, 1), Step::Run, "b holds up nobody");
        assert_eq!(rig.start(&mut b, 1), Step::Stopped);
        assert_eq!(rig.names(), ["job 3"]);
        for id in [b.id.as_str(), "zzzzzzzzzz", "../../etc"] {
            assert_eq!(rig.queue.act(id, TurnAct::Stop).unwrap(), None, "{id}");
        }
    }

    #[test]
    fn an_emptied_folder_does_not_lose_who_runs_or_waits() {
        let rig = Rig::new();
        let (mut a, mut b) = (rig.join(1), rig.join(2));
        assert_eq!(rig.start(&mut a, 1), Step::Run);
        fs::remove_dir_all(&rig.queue.dir).unwrap();
        assert!(rig.names().is_empty(), "no folder is an empty queue");
        rig.queue.put_back(&a).unwrap();
        assert_eq!(rig.start(&mut b, 1), Step::Wait);
        assert_eq!(rig.names(), ["job 1", "job 2"]);
    }

    #[test]
    fn the_folder_is_private_and_in_the_run_folder_when_that_is_ours() {
        let rig = Rig::new();
        rig.join(1);
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&rig.queue.dir), 0o700);
        fs::set_permissions(&rig.queue.dir, fs::Permissions::from_mode(0o755)).unwrap();
        rig.join(2);
        assert_eq!(mode(&rig.queue.dir), 0o700);

        let tmp = tempfile::tempdir().unwrap();
        let uid = fs::metadata(tmp.path()).unwrap().uid();
        let (run, xdg) = (tmp.path().join("run"), tmp.path().join("xdg"));
        fs::create_dir(&xdg).unwrap();
        let ask = || dir_for(Some(run.clone().into()), Some(xdg.clone().into()), uid).unwrap();
        assert_eq!(ask(), xdg.join("kb-term/turns"));
        fs::create_dir(&run).unwrap();
        assert_eq!(ask(), run.join("turns"));
    }

    #[test]
    fn the_limit_is_a_number_above_zero() {
        assert_eq!(parse_allowed(" 3\n"), Some(3));
        assert_eq!(parse_allowed("1000"), Some(TURNS_MAX));
        for bad in ["", "0", "-1", "two", "1.5"] {
            assert_eq!(parse_allowed(bad), None, "{bad:?}");
        }
    }
}
