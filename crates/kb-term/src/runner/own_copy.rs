//! The `copy_plan` and `make_copy` ops: a separate copy of a project (a linked
//! `git worktree`) on a new branch, for a session that is to work beside others.
//!
//! **It only adds.** One folder and one branch, and nothing else is written in
//! the project. Nothing is removed, reset, merged, committed or pushed, and a copy
//! that was not finished stays as it is: the answer names its folder.
//!
//! - **Where.** `<beside the main folder>/.worktrees/<its name>/<copy>`. The two
//!   folders above the copy are made when they are missing; a link or a file in
//!   their place is refused.
//! - **Its name** is the caller's word made plain ([`plain`]), else the day. The
//!   branch has the same one. A folder, a branch, a tag or a branch of a remote of
//!   that name takes it: then the next free one is used (`-2`, `-3`). The folder
//!   itself is made by `mkdir`, which one of two askers gets.
//! - **From** the commit the MAIN folder is on, whichever folder was asked from.
//!   What was changed there and not committed is not in it.
//! - **`CLAUDE.local.md`** of the main folder goes along when git ignores it and it
//!   is a plain file. No other file that git ignores does, `.env` least of all.
//! - Not offered for a bare repository, one with submodules, one without a commit
//!   and one whose `.git` is kept elsewhere.
//!
//! **One press, one copy.** The caller gives every copy a key of its own. The work
//! goes on by itself; an answer waits [`Host::wait`] for it and then says `making`,
//! and the same words again ask how far it is. A small record in the folder of the
//! runner is written first, so that a runner that was stopped half-way says so
//! instead of making a second one.
//!
//! **Git** is asked as for a diff ([`diff`](crate::runner::diff)): a fixed argv, a
//! cleared environment, no shell, no prompt. The calls that write take the user's
//! own configuration, as `git` in a terminal would, so that a filter such as LFS
//! gives real files. **No hook of the repository runs** ([`NO_HOOKS`]): a page that
//! starts a session is no word for running a project's programs. A filter the
//! configuration names is run by git when it writes files; that is recorded, not
//! defended, as for a diff. The whole of it has [`LIMIT`], for a slow disk.
//!
//! No path, no name and no branch is logged, and no error of this module has one.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::runner::copies;
use crate::runner::diff::{Ctx, Out, GIT_TIMEOUT, HEAD};
use crate::runner::place::place_in;
use crate::runner::RunnerError;
use crate::wire::{CopyPlanData, CopyPlanState, OwnCopyData, OwnCopyState, OwnCopyWhy};

/// Longest one copy may take.
pub const LIMIT: Duration = Duration::from_secs(600);

/// Longest an answer waits for a copy that is being made.
pub const WAIT: Duration = Duration::from_secs(3);

/// Longest the changed files of the main folder are counted.
const COUNT_LIMIT: Duration = Duration::from_secs(5);

/// The folder beside the main one that the copies are in.
pub const COPIES_DIR: &str = ".worktrees";

/// The one ignored file that goes along.
pub const LOCAL_NOTES: &str = "CLAUDE.local.md";

/// Most bytes of it.
const LOCAL_NOTES_MAX: u64 = 256 * 1024;

/// Longest name, without the number a taken one gets.
pub const MAX_NAME: usize = 36;

/// So many names are tried.
const MAX_TRIES: u32 = 99;

/// Copies made side by side, for the whole runner.
const AT_ONCE: usize = 4;

/// Answers kept in memory; the records have the others.
const KEPT: usize = 64;

/// A record is of use while a page may still ask with its key.
const RECORD_AGE: Duration = Duration::from_secs(2 * 86_400);

/// No program of the repository runs: the folder of hooks is no folder, and the
/// hooks a configuration names are off for each event these calls have.
pub(super) const NO_HOOKS: [&str; 8] = [
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "hook.post-checkout.enabled=false",
    "-c",
    "hook.post-index-change.enabled=false",
    "-c",
    "hook.reference-transaction.enabled=false",
];

/// What the runner's own environment says.
#[derive(Debug, Clone)]
pub struct Host {
    /// The home folder of its user.
    pub home: Option<PathBuf>,
    /// Where git is looked up.
    pub path_env: OsString,
    /// Longest one copy may take.
    pub limit: Duration,
    /// Longest an answer waits.
    pub wait: Duration,
}

impl Host {
    fn here() -> Host {
        Host {
            home: std::env::var_os("HOME").map(PathBuf::from),
            path_env: std::env::var_os("PATH").unwrap_or_default(),
            limit: LIMIT,
            wait: WAIT,
        }
    }

    /// Git in `dir` with the user's own configuration.
    fn own_git(&self, dir: &Path, until: Instant) -> Option<Ctx> {
        let ctx = Ctx::new(dir, &self.path_env)?;
        Some(ctx.for_user(self.home.as_deref(), until))
    }

    /// Git in `dir` with nobody's configuration.
    fn plain_git(&self, dir: &Path, until: Instant) -> Option<Ctx> {
        Some(Ctx::new(dir, &self.path_env)?.for_user(None, until))
    }
}

/// What a caller wants a copy of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    /// The folder a session was to start in.
    pub cwd: String,
    /// What the copy is called after.
    pub name: Option<String>,
}

/// `name` as the name of a folder and of a branch: small letters, digits and
/// single hyphens, at most [`MAX_NAME`] of them. `None` when nothing is left.
pub fn plain(name: &str) -> Option<String> {
    let mut out = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if out.len() == MAX_NAME {
            break;
        }
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    (!out.is_empty()).then(|| out.to_string())
}

/// `copy-12-30`: the day on this host.
fn todays_name() -> String {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs()) as libc::time_t;
    // SAFETY: `tm` is plain data that `localtime_r` fills in, and both pointers
    // are to locals.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        tm
    };
    format!("copy-{:02}-{:02}", tm.tm_mon + 1, tm.tm_mday)
}

/// The folder the copies of the project in `main` are in.
fn copies_of(main: &Path) -> Option<PathBuf> {
    Some(main.parent()?.join(COPIES_DIR).join(main.file_name()?))
}

/// Whether `root` is a copy of `main` in the place where kb makes them.
pub(super) fn is_own(main: &str, root: &str) -> bool {
    copies_of(Path::new(main)).is_some_and(|dir| Path::new(root).parent() == Some(&*dir))
}

/// A project a copy can be made of.
struct Project {
    main: PathBuf,
    /// Where the copies go.
    dir: PathBuf,
    /// Where in its copy the folder that was asked from is.
    sub: PathBuf,
    /// The commit the main folder is on.
    commit: String,
    /// The branch it is on.
    from: Option<String>,
    /// Every folder git counts as a copy.
    registered: Vec<String>,
}

fn failed_git() -> RunnerError {
    RunnerError::Io("git did not answer".to_string())
}

/// The project `cwd` is in, or why no copy of it can be made.
fn look(
    host: &Host,
    cwd: &str,
    until: Instant,
) -> Result<Result<Project, CopyPlanState>, RunnerError> {
    let cwd = Path::new(cwd);
    if !cwd.is_absolute() || !cwd.is_dir() {
        return Err(RunnerError::NotFound("the folder is gone".to_string()));
    }
    let Some(ctx) = host.plain_git(cwd, until) else {
        return Ok(Err(CopyPlanState::NoGit));
    };
    let at = place_in(&ctx)?;
    let (Some(main), Some(root)) = (at.main, at.root) else {
        return Ok(Err(CopyPlanState::NotARepo));
    };
    let main = PathBuf::from(main);
    // A copy of a bare repository, a submodule and a `.git` kept elsewhere have
    // a file there, or nothing.
    let has_git = std::fs::symlink_metadata(main.join(".git")).is_ok_and(|m| m.is_dir());
    let Some(dir) = copies_of(&main).filter(|_| has_git) else {
        return Ok(Err(CopyPlanState::NoMain));
    };
    let Some(git) = host.plain_git(&main, until) else {
        return Ok(Err(CopyPlanState::NoGit));
    };
    let Some(commit) = git.commit_of(HEAD)? else {
        return Ok(Err(CopyPlanState::NoCommit));
    };
    let modules = git.ask(&["ls-tree", "--name-only", HEAD, "--", ".gitmodules"])?;
    if modules.code != Some(0) {
        return Err(failed_git());
    }
    if !modules.stdout.is_empty() {
        return Ok(Err(CopyPlanState::Submodules));
    }
    let (from, registered) = copies::registered(&git)?;
    let real = |p: &Path| p.canonicalize().ok();
    let sub = real(cwd)
        .zip(real(Path::new(&root)))
        .and_then(|(cwd, root)| cwd.strip_prefix(root).map(Path::to_path_buf).ok())
        .unwrap_or_default();
    Ok(Ok(Project {
        main,
        dir,
        sub,
        commit,
        from,
        registered,
    }))
}

/// The first name nothing has yet, from `name` on.
fn free_name(git: &Ctx, p: &Project, name: &str) -> Result<Option<String>, RunnerError> {
    for n in 1..=MAX_TRIES {
        let name = match n {
            1 => name.to_string(),
            n => format!("{name}-{n}"),
        };
        let folder = p.dir.join(&name);
        let there = std::fs::symlink_metadata(&folder).is_ok();
        if there || p.registered.iter().any(|r| Path::new(r) == folder) {
            continue;
        }
        let refs = git.ask(&[
            "for-each-ref",
            "--count=1",
            "--format=x",
            &format!("refs/heads/{name}"),
            &format!("refs/tags/{name}"),
            &format!("refs/remotes/*/{name}"),
        ])?;
        if refs.code != Some(0) {
            return Err(failed_git());
        }
        if refs.stdout.is_empty() {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

fn wanted(name: Option<&str>) -> String {
    name.and_then(plain).unwrap_or_else(todays_name)
}

/// What a copy of the project `cwd` is in would be. Blocking: run it off the
/// async workers.
pub fn plan(cwd: &str, name: Option<&str>) -> Result<CopyPlanData, RunnerError> {
    plan_on(&Host::here(), cwd, name)
}

/// [`plan`] with an explicit environment.
pub fn plan_on(host: &Host, cwd: &str, name: Option<&str>) -> Result<CopyPlanData, RunnerError> {
    let mut data = CopyPlanData {
        state: CopyPlanState::Ready,
        main: None,
        name: None,
        from: None,
        changed: None,
    };
    let until = Instant::now() + GIT_TIMEOUT;
    let p = match look(host, cwd, until)? {
        Ok(p) => p,
        Err(state) => {
            data.state = state;
            return Ok(data);
        }
    };
    let git = host.plain_git(&p.main, until).ok_or_else(failed_git)?;
    data.name = free_name(&git, &p, &wanted(name))?;
    data.changed = changed(host, &p.main);
    data.main = p.main.to_str().map(str::to_string);
    data.from = p.from;
    Ok(data)
}

/// How many files of the main folder have what no commit has.
fn changed(host: &Host, main: &Path) -> Option<u32> {
    let git = host.own_git(main, Instant::now() + COUNT_LIMIT)?;
    let argv = [
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
        "--no-renames",
    ];
    let out = git.ask_list(&argv, 4 * 1024 * 1024).ok()?;
    if out.code != Some(0) || out.capped {
        return None;
    }
    u32::try_from(out.stdout.iter().filter(|b| **b == 0).count()).ok()
}

fn data(state: OwnCopyState) -> OwnCopyData {
    OwnCopyData {
        state,
        folder: None,
        cwd: None,
        branch: None,
        from: None,
        local_notes: false,
        why: None,
    }
}

fn io_why(e: &std::io::Error) -> OwnCopyWhy {
    match e.kind() {
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => OwnCopyWhy::Denied,
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => OwnCopyWhy::Full,
        ErrorKind::NotADirectory => OwnCopyWhy::Blocked,
        _ => OwnCopyWhy::Failed,
    }
}

/// `dir` as a real folder, made when it is missing. Its parent is there.
fn real_folder(dir: &Path) -> Result<(), OwnCopyWhy> {
    match std::fs::create_dir(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => match std::fs::symlink_metadata(dir) {
            Ok(m) if m.is_dir() => Ok(()),
            _ => Err(OwnCopyWhy::Blocked),
        },
        Err(e) => Err(io_why(&e)),
    }
}

/// What a git call that writes came to.
fn wrote(out: Result<Out, RunnerError>, until: Instant) -> Result<(), OwnCopyWhy> {
    match out {
        Ok(out) if out.code == Some(0) => Ok(()),
        Ok(out) => {
            let said = String::from_utf8_lossy(&out.stderr).to_lowercase();
            Err(
                if said.contains("no space left") || said.contains("quota exceeded") {
                    OwnCopyWhy::Full
                } else if said.contains("permission denied")
                    || said.contains("read-only file system")
                {
                    OwnCopyWhy::Denied
                } else {
                    OwnCopyWhy::Failed
                },
            )
        }
        Err(_) => Err(late_or_failed(until)),
    }
}

fn late_or_failed(until: Instant) -> OwnCopyWhy {
    if Instant::now() >= until {
        OwnCopyWhy::Slow
    } else {
        OwnCopyWhy::Failed
    }
}

/// Make the copy. `told` hears of its folder before that is made. Blocking, for
/// up to [`Host::limit`].
pub fn make_on(host: &Host, ask: &Ask, told: &mut dyn FnMut(&OwnCopyData)) -> OwnCopyData {
    let mut copy = data(OwnCopyState::Making);
    match make(host, ask, &mut copy, told) {
        Ok(()) => copy.state = OwnCopyState::Made,
        Err(why) => {
            copy.state = OwnCopyState::Failed;
            copy.why = Some(why);
            forget_what_is_not_there(&mut copy);
        }
    }
    copy
}

/// A copy that failed names its folder only when one was left.
fn forget_what_is_not_there(copy: &mut OwnCopyData) {
    copy.cwd = None;
    let left = copy.folder.as_ref();
    if left.is_none_or(|f| std::fs::symlink_metadata(f).is_err()) {
        copy.folder = None;
        copy.branch = None;
    }
}

fn make(
    host: &Host,
    ask: &Ask,
    copy: &mut OwnCopyData,
    told: &mut dyn FnMut(&OwnCopyData),
) -> Result<(), OwnCopyWhy> {
    let until = Instant::now() + host.limit;
    let failed = |_: RunnerError| late_or_failed(until);
    let p = match look(host, &ask.cwd, until) {
        Ok(Ok(p)) => p,
        Ok(Err(_)) | Err(RunnerError::NotFound(_)) => return Err(OwnCopyWhy::NotPossible),
        Err(e) => return Err(failed(e)),
    };
    copy.from = p.from.clone();
    if let Some(all) = p.dir.parent() {
        real_folder(all)?;
    }
    real_folder(&p.dir)?;

    let git = host.plain_git(&p.main, until).ok_or(OwnCopyWhy::Failed)?;
    let wanted = wanted(ask.name.as_deref());
    let folder = loop {
        let name = free_name(&git, &p, &wanted).map_err(failed)?;
        let name = name.ok_or(OwnCopyWhy::Failed)?;
        let folder = p.dir.join(&name);
        copy.folder = Some(folder.to_str().ok_or(OwnCopyWhy::NotPossible)?.to_string());
        copy.branch = Some(name);
        told(copy);
        match std::fs::create_dir(&folder) {
            Ok(()) => break folder,
            // Somebody else took it since: it is not of this copy, whatever comes next.
            Err(e) if e.kind() == ErrorKind::AlreadyExists && Instant::now() < until => {
                copy.folder = None;
                copy.branch = None;
            }
            Err(e) => {
                // What is there is not of this copy.
                copy.folder = None;
                copy.branch = None;
                return Err(io_why(&e));
            }
        }
    };
    let (Some(path), Some(branch)) = (copy.folder.as_deref(), copy.branch.as_deref()) else {
        return Err(OwnCopyWhy::Failed);
    };

    let git = host.own_git(&p.main, until).ok_or(OwnCopyWhy::Failed)?;
    let mut argv = NO_HOOKS.to_vec();
    argv.extend(["worktree", "add", "--quiet", "--no-checkout", "--no-track"]);
    argv.extend(["-b", branch, "--", path, &p.commit]);
    wrote(git.ask(&argv), until)?;
    // The files in a call of its own: `worktree add` runs the hook of a checkout.
    let there = host.own_git(&folder, until).ok_or(OwnCopyWhy::Failed)?;
    let mut argv = NO_HOOKS.to_vec();
    argv.extend(["read-tree", "-m", "-u", HEAD]);
    wrote(there.ask(&argv), until)?;

    copy.local_notes = local_notes(&there, &p.main, &folder);
    // Joining nothing would leave a slash at the end, and the folder is compared as text.
    let start = if p.sub.as_os_str().is_empty() {
        folder.clone()
    } else {
        folder.join(&p.sub)
    };
    let inside = start
        .canonicalize()
        .ok()
        .zip(folder.canonicalize().ok())
        .is_some_and(|(start, folder)| start.is_dir() && start.starts_with(folder));
    let start = if inside { start } else { folder };
    copy.cwd = start.to_str().map(str::to_string);
    Ok(())
}

/// Take [`LOCAL_NOTES`] along when git ignores it; whether it is there now. The
/// copy is good without it.
fn local_notes(git: &Ctx, main: &Path, folder: &Path) -> bool {
    let ignored = git.ask(&["check-ignore", "--quiet", "--", LOCAL_NOTES]);
    if !ignored.is_ok_and(|out| out.code == Some(0)) {
        return false;
    }
    let source = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(main.join(LOCAL_NOTES));
    let Ok(source) = source else {
        return false;
    };
    let plain = |m: &std::fs::Metadata| m.is_file() && m.len() <= LOCAL_NOTES_MAX;
    let Some(about) = source.metadata().ok().filter(plain) else {
        return false;
    };
    let mut text = Vec::new();
    let read = source.take(LOCAL_NOTES_MAX + 1).read_to_end(&mut text);
    if read.is_err() || text.len() as u64 > LOCAL_NOTES_MAX {
        return false;
    }
    let target = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        // Nobody may read the copy of it who may not read the file itself.
        .mode(about.permissions().mode() & 0o666)
        .open(folder.join(LOCAL_NOTES));
    target.is_ok_and(|mut f| f.write_all(&text).is_ok())
}

/// What is written of a copy before it is made, and when it is over.
#[derive(Serialize, Deserialize)]
struct Record {
    ask: Ask,
    data: OwnCopyData,
}

fn record_of(dir: &Path, key: &str) -> PathBuf {
    dir.join(format!("{key}.json"))
}

fn write_record(dir: &Path, key: &str, record: &Record) -> std::io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let new = dir.join(format!("{key}.new"));
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&new)?
        .write_all(&serde_json::to_vec(record)?)?;
    std::fs::rename(new, record_of(dir, key))
}

/// The runner's own records that nobody asks for any more.
fn drop_old_records(dir: &Path) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let age = entry.metadata().and_then(|m| m.modified()).ok();
        let age = age.and_then(|at| at.elapsed().ok());
        if age.is_some_and(|age| age > RECORD_AGE) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// A key is the name of a file too.
pub(super) fn is_key(key: &str) -> bool {
    (8..=64).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

struct Job {
    ask: Ask,
    now: watch::Receiver<OwnCopyData>,
}

/// The copies that are being made, and what became of the last ones, by key.
#[derive(Default)]
pub struct OwnCopies {
    jobs: Mutex<HashMap<String, Job>>,
}

impl OwnCopies {
    /// Make the copy `key` stands for, or say how far it is. `dir` keeps the
    /// records.
    pub async fn answer(
        &self,
        dir: PathBuf,
        key: &str,
        ask: Ask,
    ) -> Result<OwnCopyData, RunnerError> {
        self.answer_on(&Host::here(), dir, key, ask).await
    }

    /// [`answer`](Self::answer) with an explicit environment.
    pub async fn answer_on(
        &self,
        host: &Host,
        dir: PathBuf,
        key: &str,
        ask: Ask,
    ) -> Result<OwnCopyData, RunnerError> {
        if !is_key(key) {
            return Err(RunnerError::BadRequest("bad copy key".to_string()));
        }
        let mut now = self.job(host, dir, key, ask)?;
        let over = async {
            let settled = now.wait_for(|d| d.state != OwnCopyState::Making).await;
            settled.is_ok()
        };
        let _ = tokio::time::timeout(host.wait, over).await;
        let said = now.borrow().clone();
        Ok(said)
    }

    fn job(
        &self,
        host: &Host,
        dir: PathBuf,
        key: &str,
        ask: Ask,
    ) -> Result<watch::Receiver<OwnCopyData>, RunnerError> {
        let other = || RunnerError::BadRequest("this copy key is of another copy".to_string());
        // Held over the small record, so that two requests with one key are one.
        let mut jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(job) = jobs.get(key) {
            return if job.ask == ask {
                Ok(job.now.clone())
            } else {
                Err(other())
            };
        }
        let making = |job: &Job| job.now.borrow().state == OwnCopyState::Making;
        if jobs.len() >= KEPT {
            jobs.retain(|_, job| making(job));
        }
        let written = std::fs::read(record_of(&dir, key)).ok();
        if let Some(old) = written.and_then(|b| serde_json::from_slice::<Record>(&b).ok()) {
            if old.ask != ask {
                return Err(other());
            }
            let mut data = old.data;
            if data.state == OwnCopyState::Making {
                // Nobody works on it: the runner that did is gone.
                data.state = OwnCopyState::Failed;
                data.why = Some(OwnCopyWhy::Stopped);
                forget_what_is_not_there(&mut data);
            }
            let now = watch::channel(data).1;
            let job = Job {
                ask,
                now: now.clone(),
            };
            jobs.insert(key.to_string(), job);
            return Ok(now);
        }
        if jobs.values().filter(|job| making(job)).count() >= AT_ONCE {
            return Err(RunnerError::Busy("other copies are being made".to_string()));
        }
        drop_old_records(&dir);
        let first = Record {
            ask: ask.clone(),
            data: data(OwnCopyState::Making),
        };
        // Without it a runner that is stopped half-way would make a second one.
        write_record(&dir, key, &first)
            .map_err(|e| RunnerError::Io(format!("no record of the copy: {}", e.kind())))?;
        let (tell, now) = watch::channel(first.data);
        let job = Job {
            ask: ask.clone(),
            now: now.clone(),
        };
        jobs.insert(key.to_string(), job);
        tokio::spawn(work(host.clone(), dir, key.to_string(), ask, tell));
        Ok(now)
    }
}

/// Make one copy to its end, whoever still waits for it.
async fn work(host: Host, dir: PathBuf, key: String, ask: Ask, tell: watch::Sender<OwnCopyData>) {
    let tell = Arc::new(tell);
    let making = {
        let (tell, dir, key, ask) = (tell.clone(), dir.clone(), key.clone(), ask.clone());
        tokio::task::spawn_blocking(move || {
            make_on(&host, &ask, &mut |data| {
                let record = Record {
                    ask: ask.clone(),
                    data: data.clone(),
                };
                let _ = write_record(&dir, &key, &record);
                tell.send_replace(data.clone());
            })
        })
    };
    let data = making.await.unwrap_or_else(|_| {
        let mut data = tell.borrow().clone();
        data.state = OwnCopyState::Failed;
        data.why = Some(OwnCopyWhy::Failed);
        forget_what_is_not_there(&mut data);
        data
    });
    tracing::info!(state = ?data.state, why = ?data.why, "separate copy");
    let record = Record {
        ask,
        data: data.clone(),
    };
    let _ = tokio::task::spawn_blocking(move || write_record(&dir, &key, &record)).await;
    tell.send_replace(data);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_becomes_plain() {
        for (typed, want) in [
            ("Login page", Some("login-page")),
            ("  fix: #42 (urgent)!", Some("fix-42-urgent")),
            ("--force", Some("force")),
            ("../../etc/passwd", Some("etc-passwd")),
            ("a.lock", Some("a-lock")),
            ("$(touch x);`id`", Some("touch-x-id")),
            ("a\nb\0c", Some("a-b-c")),
            ("///", None),
            ("", None),
        ] {
            assert_eq!(plain(typed).as_deref(), want, "{typed:?}");
        }
        assert_eq!(plain(&"a".repeat(300)).unwrap().len(), MAX_NAME);
        let day = todays_name();
        assert_eq!(plain(&day).as_deref(), Some(&*day));
        assert_eq!(day.len(), "copy-12-30".len());
    }

    #[test]
    fn only_the_place_where_kb_makes_them_is_its_own() {
        let own = |root: &str| is_own("/w/garden", root);
        assert!(own("/w/.worktrees/garden/login-page"));
        for other in [
            "/w/garden",
            "/w/garden/.worktrees/login-page",
            "/w/.worktrees/login-page",
            "/w/.worktrees/kitchen/login-page",
            "/w/.worktrees/garden/a/b",
            "/v/.worktrees/garden/login-page",
        ] {
            assert!(!own(other), "{other}");
        }
    }

    #[test]
    fn a_key_is_no_path() {
        assert!(is_key("0f2ced58-12fa"));
        for bad in [
            "short",
            "../../../../etc",
            "a.b.c.d.e",
            "",
            &*"k".repeat(65),
        ] {
            assert!(!is_key(bad), "{bad}");
        }
    }
}
