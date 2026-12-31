//! A new project from a repository: the ops `clone_look`, `make_clone`, `clones`,
//! `clone_act` and `my_repos`.
//!
//! **Why the runner clones, and not a terminal.** A terminal would show git's own
//! words, which nobody reads on a phone, would ask for passwords nobody sees, and
//! would leave a dead terminal and half a folder when it fails. Its session could
//! not be a session of the tool either: a terminal of kb has one program and one
//! folder from its first moment. Here a clone is a small record that says how far it
//! is, can be stopped and cleared away, and is the same one for every page.
//!
//! **Where.** A folder of the person's choice that is not there yet, in one that is
//! ([`folder`](crate::runner::folder) has the rules). `mkdir` takes the name first;
//! a taken one gets the next free one. Git writes into a second folder beside it,
//! `.kb-clone-<key>`, and that one gets the name when everything is there. So what
//! has the name is empty or whole.
//!
//! **What is cleared away** after a failure or a Stop is only what this clone made:
//! the second folder, when it is still the one `mkdir` made (device and inode), and
//! the first one when it is that and empty. After a restart of the runner nothing
//! with files in it is touched. What stays is told ([`CloneData::left`]).
//!
//! **A repository is not trusted.** Git gets a fixed argv, an address that was put
//! together from checked parts ([`repo_address`](crate::runner::repo_address)), a
//! cleared environment with what the person's login needs ([`LOGIN`]), no terminal
//! and no prompt. Only https and ssh are spoken, by the repositories inside it too.
//! No hook runs, and those repositories come only when they were asked for. The
//! person's own configuration counts, as for `git` in a terminal: a filter it names
//! (LFS) runs. Nothing here answers a tool's question whether it trusts the folder.
//!
//! **One press, one clone.** The caller gives each a key; a small record of it is
//! written first. A clone ends with the runner: a new one says `interrupted`.
//!
//! No address, no folder, no message and no name is logged, git's own words neither.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::runner::diff::{find_git, find_program, kill_group};
use crate::runner::folder::{self, plain_name};
use crate::runner::own_copy::{is_key, NO_HOOKS};
use crate::runner::repo_address::{parse, Address, Bad, Wants};
use crate::runner::RunnerError;
use crate::wire::{
    CloneAct, CloneActData, CloneData, CloneLookData, CloneLookState, CloneState, CloneStep,
    CloneWhy, ClonesData, MyRepo, MyReposData, MyReposState,
};

/// What a clone may cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Longest it may take.
    pub time: Duration,
    /// Most bytes that may come over the network.
    pub bytes: u64,
    /// From here on only the latest version is worth offering.
    pub large: u64,
    /// So much of the disk stays free.
    pub free: u64,
}

/// The limits of the runner.
pub const LIMITS: Limits = Limits {
    time: Duration::from_secs(3600),
    bytes: 5 * 1024 * 1024 * 1024,
    large: 200 * 1024 * 1024,
    free: 1024 * 1024 * 1024,
};

/// Longest the answer to a new clone waits for it: long enough for an address that
/// is refused at once.
pub const WAIT: Duration = Duration::from_secs(1);

/// Longest a Stop waits until everything is cleared away.
const STOP_WAIT: Duration = Duration::from_secs(5);

/// Longest a program is given that only answers a question.
const ASK_LIMIT: Duration = Duration::from_secs(20);

/// What of the runner's environment a login may need: where the person's settings
/// and keys are, the agent that holds them, and the way out through a proxy. The
/// values are passed on and not looked at.
pub const LOGIN: [&str; 18] = [
    "HOME",
    "USER",
    "LOGNAME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "SSH_AUTH_SOCK",
    "GH_CONFIG_DIR",
    "GNUPGHOME",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
    "NO_PROXY",
    "no_proxy",
];

/// Clones side by side, for the whole runner.
const AT_ONCE: usize = 3;

/// So many names are tried.
const MAX_TRIES: u32 = 99;

/// So many folders of a place are looked at for a clone that is there.
const MAX_LOOKED_AT: usize = 1_000;

/// Most bytes read of a repository's configuration.
const CONFIG_MAX: u64 = 64 * 1024;

/// Most bytes of an answer that is a list.
const LIST_MAX: u64 = 8 * 1024 * 1024;

/// Most bytes kept of what git says, the last ones.
const WORDS_MAX: usize = 16 * 1024;

/// Longest first message, in bytes.
const MESSAGE_MAX: usize = 8 * 1024;

/// A record is of use while a page may still ask for it.
const RECORD_AGE: Duration = Duration::from_secs(2 * 86_400);

/// Most records; the oldest go first.
const RECORDS_MAX: usize = 64;

/// What a clone never does, whatever the person or the repository set up.
const NEVER: [&str; 14] = [
    "-c",
    "core.fsmonitor=false",
    "-c",
    "submodule.recurse=false",
    // Nothing goes on in the background in a folder that is about to be renamed.
    "-c",
    "gc.auto=0",
    "-c",
    "maintenance.auto=false",
    // A server that sends nothing for a minute is gone. One that gets a large one ready
    // says a few words a second.
    "-c",
    "http.lowSpeedLimit=1",
    "-c",
    "http.lowSpeedTime=60",
    "-c",
    "advice.detachedHead=false",
];

/// The runner's own environment, as a clone gets it.
#[derive(Debug, Clone)]
pub struct Host {
    /// The home folder of its user.
    pub home: Option<PathBuf>,
    /// Where git, ssh and gh are looked up.
    pub path_env: OsString,
    /// The variables of [`LOGIN`] that are set.
    pub login: Vec<(OsString, OsString)>,
    /// What a clone may cost.
    pub limits: Limits,
    /// Longest an answer waits.
    pub wait: Duration,
}

impl Host {
    fn here() -> Host {
        let set = |name: &&str| Some((OsString::from(name), std::env::var_os(name)?));
        Host {
            home: std::env::var_os("HOME").map(PathBuf::from),
            path_env: std::env::var_os("PATH").unwrap_or_default(),
            login: LOGIN.iter().filter_map(set).collect(),
            limits: LIMITS,
            wait: WAIT,
        }
    }

    /// The folder new projects go in.
    fn place(&self, parent: &str) -> Result<PathBuf, RunnerError> {
        let host = folder::Host {
            home: self.home.as_deref(),
            path_env: &self.path_env,
            git_timeout: folder::GIT_TIMEOUT,
        };
        folder::parent_folder(&host, parent)
    }

    /// `program` in `dir` with nothing around it but the login.
    fn command(&self, program: &Path, dir: &Path) -> Command {
        let mut cmd = Command::new(program);
        cmd.current_dir(dir)
            .env_clear()
            .envs(self.login.iter().map(|(k, v)| (k, v)))
            .env("PATH", &self.path_env)
            .env("LC_ALL", "C")
            .env("NO_COLOR", "1")
            // Nobody is there to answer.
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ASKPASS", "false")
            .env("SSH_ASKPASS_REQUIRE", "never")
            .env("GCM_INTERACTIVE", "never")
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .stdin(Stdio::null());
        // SAFETY: `setsid` and `prctl` are async-signal-safe and the closure touches
        // no memory of the parent. A session of its own has no terminal to ask on
        // and one group for a signal; the second call ends it with this runner.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1
                    || libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong) == -1
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        cmd
    }

    /// Git in `dir`, which is not taken for a part of a repository above it. `by_gh`:
    /// with the login of `gh` on GitHub, and no other.
    fn git(&self, dir: &Path, by_gh: bool) -> Result<Command, CloneWhy> {
        let git = find_git(&self.path_env).ok_or(CloneWhy::NoGit)?;
        let mut cmd = self.command(&git, dir);
        cmd.env("GIT_ALLOW_PROTOCOL", "https:ssh")
            .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap_or(dir))
            .arg("--no-pager")
            .args(NEVER)
            .args(NO_HOOKS);
        if by_gh {
            // Git asks gh itself; what gh says never comes by here. The empty one
            // takes the person's own helpers away: git tells every helper of a login
            // that worked, and one of them may write it down.
            let none = "credential.https://github.com.helper=";
            let ask_gh = "credential.https://github.com.helper=!gh auth git-credential";
            cmd.args(["-c", none, "-c", ask_gh]);
        }
        Ok(cmd)
    }

    /// What `gh` answers, with its exit code. Its complaints are not read.
    fn gh(&self, args: &[&str], limit: Duration) -> Option<(Option<i32>, Vec<u8>)> {
        let gh = find_program(&self.path_env, "gh")?;
        let mut cmd = self.command(&gh, self.home.as_deref().unwrap_or(Path::new("/")));
        cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = cmd.spawn().ok()?;
        let answer = Reader::of(child.stdout.take()?);
        let until = Instant::now() + limit;
        let code = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.code(),
                Ok(None) if Instant::now() < until => std::thread::sleep(TICK),
                _ => {
                    end(&mut child);
                    return None;
                }
            }
        };
        Some((code, answer.all()))
    }
}

/// How often a program that runs is looked at.
const TICK: Duration = Duration::from_millis(50);

/// The free disk is looked at once in so many ticks.
const DISK_TICKS: u32 = 20;

fn end(child: &mut Child) {
    kill_group(child);
    let _ = child.wait();
}

/// Reads a pipe on a thread of its own. A program that stays in the background may
/// hold the pipe open, so nobody waits long for its end.
struct Reader {
    thread: std::thread::JoinHandle<()>,
    got: Arc<Mutex<Vec<u8>>>,
}

impl Reader {
    fn of(from: impl Read + Send + 'static) -> Reader {
        let got = Arc::new(Mutex::new(Vec::new()));
        let into = got.clone();
        let thread = std::thread::spawn(move || {
            let mut from = from.take(LIST_MAX);
            let mut chunk = [0u8; 16 * 1024];
            while let Ok(n @ 1..) = from.read(&mut chunk) {
                let mut into = into.lock().unwrap_or_else(PoisonError::into_inner);
                into.extend_from_slice(&chunk[..n]);
            }
        });
        Reader { thread, got }
    }

    fn all(self) -> Vec<u8> {
        wait_for(&self.thread);
        std::mem::take(&mut *self.got.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

fn wait_for(thread: &std::thread::JoinHandle<()>) {
    let until = Instant::now() + Duration::from_secs(2);
    while !thread.is_finished() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// What a caller wants to have cloned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    /// The address, as it was typed.
    pub address: String,
    /// The folder it goes in.
    pub parent: String,
    /// The name of the new one.
    pub name: String,
    /// Only the latest version.
    pub latest: bool,
    /// The repositories inside it too.
    pub modules: bool,
}

/// What is to happen when it is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Then {
    /// The tool that starts in it.
    pub harness: String,
    /// The caller's own words for that start.
    pub launch: String,
    /// The first message.
    pub message: Option<String>,
}

/// A folder this clone made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Own {
    path: PathBuf,
    dev: u64,
    ino: u64,
}

impl Own {
    fn make(path: PathBuf) -> std::io::Result<Own> {
        std::fs::create_dir(&path)?;
        let m = std::fs::symlink_metadata(&path)?;
        Ok(Own {
            path,
            dev: m.dev(),
            ino: m.ino(),
        })
    }

    /// The very folder that was made is still where it was made.
    fn is_there(&self) -> bool {
        std::fs::symlink_metadata(&self.path)
            .is_ok_and(|m| m.is_dir() && m.dev() == self.dev && m.ino() == self.ino)
    }

    /// Only when nothing is in it.
    fn clear_empty(&self) {
        if self.is_there() {
            let _ = std::fs::remove_dir(&self.path);
        }
    }

    fn clear(&self) {
        if self.is_there() {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// The two folders of a clone.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Made {
    /// The one that has the name.
    named: Option<Own>,
    /// The one git writes in.
    work: Option<Own>,
}

impl Made {
    /// What is still there of the one git wrote in. A runner that ended the moment it
    /// had its name left it under that.
    fn left(&self) -> Option<String> {
        let work = self.work.as_ref()?;
        let renamed = self.named.as_ref().map(|named| Own {
            path: named.path.clone(),
            ..work.clone()
        });
        let mut both = [Some(work.clone()), renamed].into_iter().flatten();
        let left = both.find(Own::is_there)?;
        left.path.to_str().map(str::to_string)
    }
}

fn io_why(e: &std::io::Error) -> CloneWhy {
    match e.kind() {
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => CloneWhy::Denied,
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => CloneWhy::Full,
        _ => CloneWhy::Failed,
    }
}

/// Bytes the person may still write on the disk of `dir`.
fn free_bytes(dir: &Path) -> Option<u64> {
    let path = std::ffi::CString::new(dir.to_str()?).ok()?;
    let mut facts = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` ends with a NUL and `facts` is room for one struct, which the
    // call fills in when it returns 0.
    let facts = unsafe {
        if libc::statvfs(path.as_ptr(), facts.as_mut_ptr()) != 0 {
            return None;
        }
        facts.assume_init()
    };
    Some(facts.f_bavail.saturating_mul(facts.f_frsize))
}

/// `name`, `name-2`, `name-3` and so on.
fn names(name: &str) -> impl Iterator<Item = String> + '_ {
    (1..=MAX_TRIES).map(move |n| match n {
        1 => name.to_string(),
        n => format!("{name}-{n}"),
    })
}

/// What a clone of `address` would be. Blocking: run it off the async workers.
pub fn look(address: &str, parent: &str, name: Option<&str>) -> Result<CloneLookData, RunnerError> {
    look_on(&Host::here(), address, parent, name)
}

/// [`look`] with an explicit environment.
pub fn look_on(
    host: &Host,
    address: &str,
    parent: &str,
    name: Option<&str>,
) -> Result<CloneLookData, RunnerError> {
    let mut data = CloneLookData {
        state: CloneLookState::Ready,
        label: None,
        name: None,
        folder: None,
        taken: None,
        there: None,
        branch: None,
        pull: None,
    };
    let address = match parse(address) {
        Ok(address) => address,
        Err(bad) => {
            data.state = match bad {
                Bad::Password => CloneLookState::Password,
                Bad::Protocol => CloneLookState::Protocol,
                Bad::Address => CloneLookState::BadAddress,
            };
            return Ok(data);
        }
    };
    if find_git(&host.path_env).is_none() {
        data.state = CloneLookState::NoGit;
        return Ok(data);
    }
    let place = host.place(parent)?;
    let wanted = name.unwrap_or(&address.name);
    if !plain_name(wanted) {
        return Err(bad("this name cannot be the name of a folder"));
    }
    let is_free = |name: &String| std::fs::symlink_metadata(place.join(name)).is_err();
    let free = names(wanted).find(is_free);
    data.taken = free
        .as_deref()
        .is_none_or(|free| free != wanted)
        .then(|| wanted.to_string());
    let path = free.as_ref().map(|name| place.join(name));
    data.folder = path.and_then(|p| p.to_str().map(str::to_string));
    data.name = free;
    data.there = clone_in(&place, wanted, &address);
    match &address.wants {
        Some(Wants::Branch(branch)) => data.branch = Some(branch.clone()),
        Some(Wants::Pull { number, .. }) => data.pull = Some(*number),
        None => {}
    }
    data.label = Some(address.label);
    Ok(data)
}

/// A folder in `place` that is a clone of `address`: the one called `first` before
/// any other, else the first by name.
fn clone_in(place: &Path, first: &str, address: &Address) -> Option<String> {
    let is_clone = |dir: &PathBuf| remotes(dir).iter().any(|url| address.same_as(url));
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(place)
        .ok()?
        .take(MAX_LOOKED_AT)
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    dirs.sort();
    dirs.insert(0, place.join(first));
    let found = dirs.into_iter().find(is_clone)?;
    found.to_str().map(str::to_string)
}

/// Where the repository in `dir` comes from, read from its file without git.
fn remotes(dir: &Path) -> Vec<String> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join(".git/config"));
    let mut text = String::new();
    let Ok(file) = file.and_then(|f| f.metadata().map(|m| (f, m))) else {
        return Vec::new();
    };
    let (file, facts) = file;
    if !facts.is_file() || file.take(CONFIG_MAX).read_to_string(&mut text).is_err() {
        return Vec::new();
    }
    let mut in_remote = false;
    let mut urls = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_remote = line.starts_with("[remote ");
        } else if let Some((key, url)) = line.split_once('=').filter(|_| in_remote) {
            if key.trim().eq_ignore_ascii_case("url") {
                urls.push(url.trim().trim_matches('"').to_string());
            }
        }
    }
    urls
}

fn bad(why: &str) -> RunnerError {
    RunnerError::BadRequest(why.to_string())
}

/// The repositories of whoever `gh` is signed in as. Blocking.
pub fn my_repos() -> MyReposData {
    my_repos_on(&Host::here())
}

/// [`my_repos`] with an explicit environment.
pub fn my_repos_on(host: &Host) -> MyReposData {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Row {
        name_with_owner: String,
        is_private: bool,
        #[serde(default)]
        disk_usage: Option<u32>,
    }
    let no = |state| MyReposData {
        state,
        repos: Vec::new(),
    };
    if find_program(&host.path_env, "gh").is_none() {
        return no(MyReposState::NoGh);
    }
    let fields = "nameWithOwner,isPrivate,diskUsage";
    let args = ["repo", "list", "--limit", "100", "--json", fields];
    let Some((code, answer)) = host.gh(&args, ASK_LIMIT) else {
        return no(MyReposState::Failed);
    };
    match code {
        Some(0) => {}
        // What gh ends with when somebody has to sign in first.
        Some(4) => return no(MyReposState::SignedOut),
        _ => return no(MyReposState::Failed),
    }
    let Ok(rows) = serde_json::from_slice::<Vec<Row>>(&answer) else {
        return no(MyReposState::Failed);
    };
    MyReposData {
        state: MyReposState::Ready,
        repos: rows
            .into_iter()
            .filter(|r| parse(&r.name_with_owner).is_ok())
            .map(|r| MyRepo {
                name: r.name_with_owner,
                private: r.is_private,
                kib: r.disk_usage.unwrap_or(0),
            })
            .collect(),
    }
}

/// What git has fetched into `dir`, whole or not yet: also what the repositories inside
/// it are made of and what a filter (LFS) got, which are in `.git` too.
fn fetched_bytes(dir: &Path) -> u64 {
    let mut dirs = vec![dir.join(".git")];
    let mut bytes = 0u64;
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            // Of the entry itself: no link is followed.
            match entry.metadata() {
                Ok(m) if m.is_dir() => dirs.push(entry.path()),
                Ok(m) => bytes = bytes.saturating_add(m.len()),
                Err(_) => {}
            }
        }
    }
    bytes
}

/// What git says while it works.
#[derive(Debug, Default)]
struct Said {
    line: Vec<u8>,
    step: Option<Step>,
    /// Everything that is no progress, the last of it.
    words: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Step {
    step: CloneStep,
    percent: Option<u8>,
    bytes: Option<u64>,
}

impl Said {
    fn hear(&mut self, bytes: &[u8]) {
        for b in bytes {
            if matches!(b, b'\r' | b'\n') {
                let line = std::mem::take(&mut self.line);
                self.read(String::from_utf8_lossy(&line).trim());
            } else if self.line.len() < 4096 {
                self.line.push(*b);
            }
        }
    }

    fn read(&mut self, line: &str) {
        if let Some(step) = step_of(line) {
            self.step = Some(step);
        } else if !line.is_empty() {
            self.words.push_str(&line.to_lowercase());
            self.words.push('\n');
            while self.words.len() > WORDS_MAX {
                let first = self.words.find('\n').map_or(self.words.len(), |at| at + 1);
                self.words.drain(..first);
            }
        }
    }
}

/// `Receiving objects:  45% (123/456), 12.00 MiB | 3.00 MiB/s`
fn step_of(line: &str) -> Option<Step> {
    let line = line.strip_prefix("remote:").unwrap_or(line).trim_start();
    let (what, rest) = line.split_once(':')?;
    let step = match what {
        "Enumerating objects" | "Counting objects" | "Compressing objects" => CloneStep::Asking,
        // The second one is git's word for a few of them.
        "Receiving objects" | "Unpacking objects" => CloneStep::Getting,
        "Resolving deltas" => CloneStep::Unpacking,
        "Updating files" | "Checking out files" | "Filtering content" => CloneStep::Writing,
        _ => return None,
    };
    if step == CloneStep::Asking {
        return Some(Step {
            step,
            percent: None,
            bytes: None,
        });
    }
    let percent = rest
        .split_once('%')
        .and_then(|(n, _)| n.trim().parse::<u8>().ok());
    let amount = rest.split_once("), ").map(|(_, after)| after);
    Some(Step {
        step,
        percent: percent.filter(|p| *p <= 100),
        bytes: amount.and_then(bytes_of),
    })
}

/// `12.00 MiB | 3.00 MiB/s`
fn bytes_of(text: &str) -> Option<u64> {
    let mut words = text.split_whitespace();
    let number: f64 = words.next()?.parse().ok()?;
    let unit = match words.next()?.trim_end_matches(',') {
        "bytes" => 1.0,
        "KiB" => 1024.0,
        "MiB" => 1024.0 * 1024.0,
        "GiB" => 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((number * unit) as u64)
}

/// What git's last words (in small letters) mean.
fn why_of(words: &str, ssh: bool) -> CloneWhy {
    let says = |any: &[&str]| any.iter().any(|w| words.contains(w));
    if says(&["no space left", "quota exceeded"]) {
        CloneWhy::Full
    } else if says(&["host key verification failed", "no matching host key"]) {
        CloneWhy::UnknownHost
    } else if says(&["permission denied (", "too many authentication failures"]) {
        CloneWhy::NoKey
    } else if says(&[
        "could not read username",
        "could not read password",
        "authentication failed",
        "repository not found",
        "does not appear to be a git repository",
        "could not be found",
        "access denied",
        "access rights",
        "error: 403",
        "error: 404",
        "' not found",
    ]) && !says(&["could not resolve", "connection"])
    {
        // A server does not say which of the two it is.
        CloneWhy::NotFound
    } else if says(&["permission denied", "read-only file system"]) {
        CloneWhy::Denied
    } else if says(&[
        "could not resolve",
        "connection",
        "network is unreachable",
        "no route to host",
        "failed to connect",
        "timed out",
        "operation too slow",
        "early eof",
        "hung up",
        "rpc failed",
        "unable to access",
        "ssl",
    ]) {
        CloneWhy::Network
    } else if ssh && says(&["could not read from remote repository"]) {
        CloneWhy::NotFound
    } else {
        CloneWhy::Failed
    }
}

/// One clone while it runs.
struct Work<'a> {
    host: &'a Host,
    ask: &'a Ask,
    until: Instant,
    stop: &'a AtomicBool,
    data: CloneData,
    made: Made,
    /// GitHub gave nothing without the login of `gh`.
    by_gh: bool,
    tell: &'a dyn Fn(&CloneData, Option<&Made>),
}

impl Work<'_> {
    /// Whether it has to end.
    fn over(&self) -> Option<CloneWhy> {
        if self.stop.load(Ordering::SeqCst) {
            Some(CloneWhy::Stopped)
        } else if Instant::now() >= self.until {
            Some(CloneWhy::Slow)
        } else {
            None
        }
    }

    fn is_full(&self, dir: &Path) -> bool {
        free_bytes(dir).is_some_and(|free| free < self.host.limits.free)
    }

    /// Whether what is on the disk is more than kb takes. Git names an amount only when
    /// it takes a while.
    fn is_heavy(&mut self, dir: &Path) -> bool {
        let bytes = fetched_bytes(dir);
        self.data.large |= !self.ask.latest && bytes >= self.host.limits.large;
        bytes > self.host.limits.bytes
    }

    /// Git in the folder it writes in, to its end. What it prints comes back. It goes
    /// as in the person's terminal first, and by the login of `gh` when that gets
    /// nothing.
    fn git(&mut self, args: &[&str], ssh: bool) -> Result<Vec<u8>, CloneWhy> {
        let done = self.git_once(args, ssh);
        // The repositories inside one that came by ssh may be of https.
        let https = !ssh || args.first() == Some(&"submodule");
        let has_gh = || find_program(&self.host.path_env, "gh").is_some();
        if !self.by_gh && https && matches!(done, Err(CloneWhy::NotFound)) && has_gh() {
            self.by_gh = true;
            return self.git_once(args, ssh);
        }
        done
    }

    fn git_once(&mut self, args: &[&str], ssh: bool) -> Result<Vec<u8>, CloneWhy> {
        if let Some(why) = self.over() {
            return Err(why);
        }
        let dir = self
            .made
            .work
            .as_ref()
            .ok_or(CloneWhy::Failed)?
            .path
            .clone();
        let mut cmd = self.host.git(&dir, self.by_gh)?;
        cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| io_why(&e))?;
        let pipes = child.stdout.take().zip(child.stderr.take());
        let Some((answer, mut words)) = pipes else {
            end(&mut child);
            return Err(CloneWhy::Failed);
        };
        let answer = Reader::of(answer);
        let said = Arc::new(Mutex::new(Said::default()));
        let into = said.clone();
        let ears = std::thread::spawn(move || {
            let mut chunk = [0u8; 4096];
            while let Ok(n @ 1..) = words.read(&mut chunk) {
                let mut said = into.lock().unwrap_or_else(PoisonError::into_inner);
                said.hear(&chunk[..n]);
            }
        });
        let mut ticks = 0;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {}
                Err(e) => {
                    end(&mut child);
                    return Err(io_why(&e));
                }
            }
            let step = said.lock().unwrap_or_else(PoisonError::into_inner).step;
            let mut why = self.over();
            if self.heard(step) {
                why = why.or(Some(CloneWhy::TooBig));
            }
            if ticks % DISK_TICKS == 0 {
                if self.is_full(&dir) {
                    why = why.or(Some(CloneWhy::Full));
                }
                if self.is_heavy(&dir) {
                    why = why.or(Some(CloneWhy::TooBig));
                }
            }
            if let Some(why) = why {
                end(&mut child);
                return Err(why);
            }
            ticks = ticks.wrapping_add(1);
            std::thread::sleep(TICK);
        };
        wait_for(&ears);
        let said = said.lock().unwrap_or_else(PoisonError::into_inner);
        if !status.success() {
            Err(why_of(&said.words, ssh))
        } else if self.heard(said.step) || self.is_heavy(&dir) {
            Err(CloneWhy::TooBig)
        } else {
            Ok(answer.all())
        }
    }

    /// Tell of a new step; whether that is more than kb takes.
    fn heard(&mut self, step: Option<Step>) -> bool {
        let Some(new) = step else {
            return false;
        };
        let bytes = new.bytes.or(self.data.bytes);
        let was = (self.data.step, self.data.percent, self.data.bytes);
        if was != (Some(new.step), new.percent, bytes) {
            self.data.step = Some(new.step);
            self.data.percent = new.percent;
            self.data.bytes = bytes;
            self.data.large |= !self.ask.latest && bytes >= Some(self.host.limits.large);
            (self.tell)(&self.data, None);
        }
        bytes > Some(self.host.limits.bytes)
    }

    fn all(&mut self, key: &str) -> Result<(), CloneWhy> {
        let address = parse(&self.ask.address).map_err(|_| CloneWhy::Failed)?;
        let place = self.host.place(&self.ask.parent).map_err(|e| match e {
            RunnerError::Denied(_) => CloneWhy::Denied,
            _ => CloneWhy::Failed,
        })?;
        if find_git(&self.host.path_env).is_none() {
            return Err(CloneWhy::NoGit);
        }
        if self.is_full(&place) {
            return Err(CloneWhy::Full);
        }
        self.take_name(&place)?;
        let short: String = key.chars().take(16).collect();
        let work = Own::make(place.join(format!(".kb-clone-{short}"))).map_err(|e| io_why(&e))?;
        self.made.work = Some(work);
        (self.tell)(&self.data, Some(&self.made));

        let url = self.url_of(&address);
        let ssh = !url.starts_with("https://");
        self.fetch(&address, &url, ssh)?;
        if self.ask.modules {
            let mut argv = vec!["submodule", "update", "--init", "--recursive", "--progress"];
            if self.ask.latest {
                argv.extend(["--depth", "1"]);
            }
            self.git(&argv, ssh).map_err(|why| match why {
                CloneWhy::Stopped | CloneWhy::Slow | CloneWhy::Full | CloneWhy::TooBig => why,
                _ => CloneWhy::Modules,
            })?;
        }
        if let Some(why) = self.over() {
            return Err(why);
        }
        self.give_name(&place)
    }

    /// Take the first free name.
    fn take_name(&mut self, place: &Path) -> Result<(), CloneWhy> {
        for name in names(&self.ask.name) {
            let path = place.join(name);
            let text = path.to_str().filter(|p| p.len() <= folder::MAX_PATH_BYTES);
            let text = text.ok_or(CloneWhy::Failed)?.to_string();
            match Own::make(path) {
                Ok(named) => {
                    self.made.named = Some(named);
                    self.data.folder = Some(text);
                    return Ok(());
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(io_why(&e)),
            }
        }
        Err(CloneWhy::Failed)
    }

    /// The finished folder gets the name. What somebody put in the empty one
    /// meanwhile stays there, and the clone gets another name.
    fn give_name(&mut self, place: &Path) -> Result<(), CloneWhy> {
        loop {
            let (Some(named), Some(work)) = (&self.made.named, &self.made.work) else {
                return Err(CloneWhy::Failed);
            };
            // An empty folder is replaced; one with something in it is not.
            match std::fs::rename(&work.path, &named.path) {
                Ok(()) => return Ok(()),
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::DirectoryNotEmpty
                            | ErrorKind::AlreadyExists
                            | ErrorKind::NotADirectory
                    ) =>
                {
                    self.take_name(place)?;
                }
                Err(e) => return Err(io_why(&e)),
            }
        }
    }

    /// `owner/name` alone is fetched the way the person's `gh` fetches.
    fn url_of(&self, address: &Address) -> String {
        if address.short {
            let args = ["config", "get", "git_protocol", "--host", "github.com"];
            let said = self.host.gh(&args, Duration::from_secs(5));
            let ssh = said.is_some_and(|(_, out)| out.trim_ascii() == b"ssh");
            if let Some(url) = address.github_by_ssh().filter(|_| ssh) {
                return url;
            }
        }
        address.url.clone()
    }

    fn fetch(&mut self, address: &Address, url: &str, ssh: bool) -> Result<(), CloneWhy> {
        let mut argv = vec!["clone", "--progress", "--origin", "origin"];
        if self.ask.latest {
            argv.extend(["--depth", "1"]);
        }
        let mut branch = String::new();
        match &address.wants {
            Some(Wants::Branch(asked)) => {
                let heads = self.git(&["ls-remote", "--heads", "--", url], ssh)?;
                let name = branch_of(&heads, asked).ok_or(CloneWhy::NoBranch)?;
                branch = format!("--branch={name}");
                self.data.branch = Some(name);
            }
            // Its files come with the pull request.
            Some(Wants::Pull { .. }) => argv.push("--no-checkout"),
            None => {}
        }
        if !branch.is_empty() {
            argv.push(&branch);
        }
        argv.extend(["--", url, "."]);
        self.git(&argv, ssh)?;
        if let Some(Wants::Pull { number, git_ref }) = &address.wants {
            let name = format!("pr-{number}");
            let spec = format!("+{git_ref}:refs/heads/{name}");
            let mut argv = vec!["fetch", "--progress", "--no-tags"];
            if self.ask.latest {
                argv.extend(["--depth", "1"]);
            }
            argv.extend(["origin", &spec]);
            self.git(&argv, ssh).map_err(|why| match why {
                CloneWhy::Failed | CloneWhy::NotFound => CloneWhy::NoBranch,
                why => why,
            })?;
            self.git(&["checkout", "--progress", &name, "--"], ssh)?;
            self.data.branch = Some(name);
        }
        Ok(())
    }
}

/// The branch `asked` begins with, of those the server has. `fix/login/docs` is a
/// folder of the branch `fix/login`, or a branch of its own.
fn branch_of(heads: &[u8], asked: &str) -> Option<String> {
    let heads = String::from_utf8_lossy(heads);
    let heads = heads.lines().filter_map(|l| l.split_once("\trefs/heads/"));
    heads
        .map(|(_, name)| name)
        .filter(|name| {
            let rest = asked.strip_prefix(name);
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
        .max_by_key(|name| name.len())
        .map(str::to_string)
}

/// Clone to the end. `tell` hears of each step, and of the two folders once they are
/// made. Blocking, for up to [`Limits::time`].
fn clone_on(
    host: &Host,
    ask: &Ask,
    first: CloneData,
    stop: &AtomicBool,
    tell: &dyn Fn(&CloneData, Option<&Made>),
) -> CloneData {
    let key = first.key.clone();
    let mut work = Work {
        host,
        ask,
        until: Instant::now() + host.limits.time,
        stop,
        data: first,
        made: Made::default(),
        by_gh: false,
        tell,
    };
    let done = work.all(&key);
    let mut data = work.data;
    data.step = None;
    data.percent = None;
    match done {
        Ok(()) => {
            data.state = CloneState::Made;
            data.large = false;
        }
        Err(why) => {
            if let Some(work) = &work.made.work {
                work.clear();
            }
            failed(&mut data, why, &work.made);
        }
    }
    data
}

fn failed(data: &mut CloneData, why: CloneWhy, made: &Made) {
    if let Some(named) = &made.named {
        named.clear_empty();
    }
    data.state = CloneState::Failed;
    data.why = Some(why);
    data.folder = None;
    data.waits = false;
    data.left = made.left();
}

/// What is kept of a clone: in the runner's own folder, for its user alone.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    /// Unix seconds.
    at: u64,
    ask: Ask,
    launch: String,
    message: Option<String>,
    /// The page that writes the message.
    page: Option<String>,
    seen: bool,
    data: CloneData,
    made: Made,
}

struct Job {
    record: Record,
    /// Its steps, which are not written down.
    now: watch::Receiver<CloneData>,
    stop: Arc<AtomicBool>,
}

impl Job {
    fn is_making(&self) -> bool {
        self.record.data.state == CloneState::Making
    }

    fn row(&self) -> CloneData {
        let mut data = self.record.data.clone();
        if self.is_making() {
            let now = self.now.borrow();
            data.step = now.step;
            data.percent = now.percent;
            data.bytes = now.bytes;
            data.large = now.large;
            data.folder = now.folder.clone();
            data.branch = now.branch.clone();
        }
        data
    }
}

#[derive(Default)]
struct Book {
    read: bool,
    jobs: HashMap<String, Job>,
}

/// The clones that run, and what became of the last ones, by key.
#[derive(Default)]
pub struct Clones {
    book: Mutex<Book>,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn write_record(dir: &Path, record: &Record) -> std::io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let new = dir.join(format!("{}.new", record.data.key));
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&new)?
        .write_all(&serde_json::to_vec(record)?)?;
    std::fs::rename(new, dir.join(format!("{}.json", record.data.key)))
}

/// The records of a runner that is gone. Nobody works on them any more.
fn read_records(dir: &Path) -> HashMap<String, Job> {
    let mut jobs = HashMap::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension() != Some(OsStr::new("json")) {
            continue;
        }
        let text = std::fs::read(&path).unwrap_or_default();
        let record = serde_json::from_slice::<Record>(&text).ok();
        let recent = |r: &Record| now_unix().saturating_sub(r.at) < RECORD_AGE.as_secs();
        let Some(mut record) = record.filter(recent) else {
            let _ = std::fs::remove_file(&path);
            continue;
        };
        if record.data.state == CloneState::Making {
            // Git ended with the runner and may have cleared its folder itself. What
            // has files in it is left: nobody saw how it ended.
            if let Some(work) = &record.made.work {
                work.clear_empty();
            }
            let made = record.made.clone();
            failed(&mut record.data, CloneWhy::Interrupted, &made);
            let _ = write_record(dir, &record);
        }
        let now = watch::channel(record.data.clone()).1;
        let job = Job {
            now,
            stop: Arc::default(),
            record,
        };
        jobs.insert(job.record.data.key.clone(), job);
    }
    jobs
}

/// The oldest that are over go, with their files.
fn drop_the_oldest(dir: &Path, jobs: &mut HashMap<String, Job>) {
    while jobs.len() >= RECORDS_MAX {
        let over = jobs.values().filter(|j| !j.is_making());
        let Some(key) = over
            .min_by_key(|j| j.record.at)
            .map(|j| j.record.data.key.clone())
        else {
            return;
        };
        let _ = std::fs::remove_file(dir.join(format!("{key}.json")));
        jobs.remove(&key);
    }
}

/// Everything about a clone that is about to begin.
struct Begin {
    key: String,
    ask: Ask,
    then: Then,
    /// The one it takes the place of: it ends first.
    after: Option<watch::Receiver<CloneData>>,
}

impl Clones {
    fn open(&self, dir: &Path) -> MutexGuard<'_, Book> {
        // Held over a small file at most, so that two requests with one key are one.
        let mut book = self.book.lock().unwrap_or_else(PoisonError::into_inner);
        if !book.read {
            book.read = true;
            book.jobs = read_records(dir);
        }
        book
    }

    /// Every clone that was not closed, the oldest first.
    pub fn list(&self, dir: &Path) -> ClonesData {
        let book = self.open(dir);
        let mut jobs: Vec<&Job> = book.jobs.values().filter(|j| !j.record.seen).collect();
        jobs.sort_by(|a, b| {
            let of = |j: &Job| (j.record.at, j.record.data.key.clone());
            of(a).cmp(&of(b))
        });
        ClonesData {
            clones: jobs.into_iter().map(Job::row).collect(),
        }
    }

    /// Begin the clone `key` stands for, or say how far it is. `dir` keeps the
    /// records.
    pub async fn make(
        self: &Arc<Self>,
        dir: PathBuf,
        key: &str,
        ask: Ask,
        then: Then,
    ) -> Result<CloneData, RunnerError> {
        self.make_on(&Host::here(), dir, key, ask, then).await
    }

    /// [`make`](Self::make) with an explicit environment.
    pub async fn make_on(
        self: &Arc<Self>,
        host: &Host,
        dir: PathBuf,
        key: &str,
        mut ask: Ask,
        then: Then,
    ) -> Result<CloneData, RunnerError> {
        if !is_key(key) {
            return Err(bad("bad clone key"));
        }
        // From here on nobody has the text that was typed.
        ask.address = match parse(&ask.address) {
            Ok(address) => address.clean,
            Err(Bad::Password) => return Err(bad("the address has a password in it")),
            Err(Bad::Protocol) => return Err(bad("the address is neither https nor ssh")),
            Err(Bad::Address) => return Err(bad("this is no address of a repository")),
        };
        if !plain_name(&ask.name) {
            return Err(bad("this name cannot be the name of a folder"));
        }
        if then.message.as_ref().is_some_and(|m| m.len() > MESSAGE_MAX) {
            return Err(bad("the first message is too long"));
        }
        host.place(&ask.parent)?;
        let begin = Begin {
            key: key.to_string(),
            ask,
            then,
            after: None,
        };
        let now = {
            let mut book = self.open(&dir);
            self.begin(&mut book, host, &dir, begin)?
        };
        settled(now, host.wait).await;
        self.row(&dir, key)
    }

    fn begin(
        self: &Arc<Self>,
        book: &mut Book,
        host: &Host,
        dir: &Path,
        begin: Begin,
    ) -> Result<watch::Receiver<CloneData>, RunnerError> {
        let Begin {
            key,
            ask,
            then,
            after,
        } = begin;
        if let Some(job) = book.jobs.get(&key) {
            return if job.record.ask == ask {
                Ok(job.now.clone())
            } else {
                Err(bad("this clone key is of another clone"))
            };
        }
        // One that ends for the new one does not count.
        let making = book.jobs.values().filter(|j| j.is_making()).count();
        if making.saturating_sub(usize::from(after.is_some())) >= AT_ONCE {
            return Err(RunnerError::Busy(
                "other repositories are being fetched".to_string(),
            ));
        }
        drop_the_oldest(dir, &mut book.jobs);
        let label = parse(&ask.address).map_or_else(|_| String::new(), |a| a.label);
        let data = CloneData {
            key: key.clone(),
            state: CloneState::Making,
            label,
            address: ask.address.clone(),
            harness: then.harness,
            folder: None,
            branch: None,
            latest: ask.latest,
            modules: ask.modules,
            step: Some(CloneStep::Asking),
            percent: None,
            bytes: None,
            large: false,
            why: None,
            left: None,
            waits: true,
            term: None,
            not_started: None,
            message: then.message.is_some(),
        };
        let record = Record {
            at: now_unix(),
            ask: ask.clone(),
            launch: then.launch,
            message: then.message,
            page: None,
            seen: false,
            data: data.clone(),
            made: Made::default(),
        };
        // Without it a runner that is stopped half-way would not know of it.
        write_record(dir, &record)
            .map_err(|e| RunnerError::Io(format!("no record of the clone: {}", e.kind())))?;
        let (tell, now) = watch::channel(data);
        let stop = Arc::new(AtomicBool::new(false));
        let job = Job {
            record,
            now: now.clone(),
            stop: stop.clone(),
        };
        book.jobs.insert(key.clone(), job);
        let run = Run {
            clones: self.clone(),
            host: host.clone(),
            dir: dir.to_path_buf(),
            key,
            ask,
            stop,
            tell: Arc::new(tell),
        };
        tokio::spawn(run.finish(after));
        Ok(now)
    }

    fn row(&self, dir: &Path, key: &str) -> Result<CloneData, RunnerError> {
        let book = self.open(dir);
        book.jobs.get(key).map(Job::row).ok_or_else(unknown)
    }

    /// Change the record of `key` and write it down.
    fn note<T>(
        &self,
        dir: &Path,
        key: &str,
        change: impl FnOnce(&mut Record) -> T,
    ) -> Result<T, RunnerError> {
        let mut book = self.open(dir);
        let job = book.jobs.get_mut(key).ok_or_else(unknown)?;
        let said = change(&mut job.record);
        if let Err(e) = write_record(dir, &job.record) {
            tracing::warn!(error = %e.kind(), "the record of a clone was not written");
        }
        Ok(said)
    }

    /// Do `act` with the clone `key`.
    pub async fn act(
        self: &Arc<Self>,
        dir: PathBuf,
        key: &str,
        act: CloneAct,
    ) -> Result<CloneActData, RunnerError> {
        self.act_on(&Host::here(), dir, key, act).await
    }

    /// [`act`](Self::act) with an explicit environment.
    pub async fn act_on(
        self: &Arc<Self>,
        host: &Host,
        dir: PathBuf,
        key: &str,
        act: CloneAct,
    ) -> Result<CloneActData, RunnerError> {
        let mut shown = key.to_string();
        let mut launch = None;
        let mut text = None;
        match act {
            CloneAct::Stop {} => {
                let now = {
                    let book = self.open(&dir);
                    let job = book.jobs.get(key).ok_or_else(unknown)?;
                    job.stop.store(true, Ordering::SeqCst);
                    job.now.clone()
                };
                settled(now, STOP_WAIT).await;
                // It may have been over a moment before.
                self.note(&dir, key, |r| r.data.waits = false)?;
            }
            CloneAct::Seen {} => self.note(&dir, key, |r| {
                if r.data.state != CloneState::Making {
                    r.seen = true;
                    r.data.waits = false;
                    r.data.message = false;
                    r.message = None;
                }
            })?,
            CloneAct::Start {} => self.note(&dir, key, |r| {
                if r.data.state == CloneState::Made && r.data.term.is_none() {
                    r.data.waits = true;
                    r.data.not_started = None;
                }
            })?,
            CloneAct::Take {} => {
                launch = self.note(&dir, key, |r| {
                    let now = r.data.state == CloneState::Made && r.data.waits;
                    r.data.waits &= !now;
                    now.then(|| r.launch.clone())
                })?;
            }
            CloneAct::Started { term, why } => self.note(&dir, key, |r| {
                r.data.not_started = why.filter(|_| term.is_none());
                r.data.term = term;
            })?,
            CloneAct::Message { page, take } => {
                text = self.note(&dir, key, |r| {
                    let mine = r.page.as_ref().is_none_or(|p| *p == page);
                    let text = r.message.clone().filter(|_| mine);
                    if take && text.is_some() {
                        // It stays for this page, whose answer may be lost.
                        r.page = Some(page);
                        r.data.message = false;
                    }
                    text
                })?;
            }
            CloneAct::Again { new_key, latest } => {
                shown = self.again(host, &dir, key, new_key, latest)?;
            }
        }
        Ok(CloneActData {
            row: self.row(&dir, &shown)?,
            launch,
            text,
        })
    }

    /// Clone once more; the key of the clone that counts from now on.
    fn again(
        self: &Arc<Self>,
        host: &Host,
        dir: &Path,
        key: &str,
        new_key: String,
        latest: bool,
    ) -> Result<String, RunnerError> {
        if !is_key(&new_key) {
            return Err(bad("bad clone key"));
        }
        let mut book = self.open(dir);
        if book.jobs.contains_key(&new_key) {
            return Ok(new_key);
        }
        let old = book.jobs.get(key).ok_or_else(unknown)?;
        if old.record.data.state == CloneState::Made {
            return Ok(key.to_string());
        }
        let mut ask = old.record.ask.clone();
        ask.latest |= latest;
        let begin = Begin {
            key: new_key.clone(),
            ask,
            then: Then {
                harness: old.record.data.harness.clone(),
                launch: old.record.launch.clone(),
                message: old.record.message.clone(),
            },
            after: old.is_making().then(|| old.now.clone()),
        };
        self.begin(&mut book, host, dir, begin)?;
        if let Some(old) = book.jobs.get_mut(key) {
            old.stop.store(true, Ordering::SeqCst);
            old.record.seen = true;
            old.record.data.waits = false;
            old.record.data.message = false;
            old.record.message = None;
            let _ = write_record(dir, &old.record);
        }
        Ok(new_key)
    }
}

fn unknown() -> RunnerError {
    RunnerError::NotFound("no such clone".to_string())
}

/// Wait until it is over, for `limit` at most.
async fn settled(mut now: watch::Receiver<CloneData>, limit: Duration) {
    let over = async {
        let _ = now.wait_for(|d| d.state != CloneState::Making).await;
    };
    let _ = tokio::time::timeout(limit, over).await;
}

/// One clone and the book it is in.
struct Run {
    clones: Arc<Clones>,
    host: Host,
    dir: PathBuf,
    key: String,
    ask: Ask,
    stop: Arc<AtomicBool>,
    tell: Arc<watch::Sender<CloneData>>,
}

impl Run {
    /// Work until it is over, whoever still waits for it.
    async fn finish(self, after: Option<watch::Receiver<CloneData>>) {
        let mut first = self.tell.borrow().clone();
        let mut there = None;
        if let Some(mut before) = after {
            let _ = before.wait_for(|d| d.state != CloneState::Making).await;
            let before = before.borrow().clone();
            // It was ready before it could be stopped: then that is the one.
            there = Some(before).filter(|b| b.state == CloneState::Made);
        }
        let data = match there {
            Some(before) => {
                first.state = CloneState::Made;
                first.step = None;
                first.folder = before.folder;
                first.branch = before.branch;
                first.latest = before.latest;
                first
            }
            None => self.work(first).await,
        };
        tracing::info!(state = ?data.state, why = ?data.why, "repository cloned");
        let over = data.clone();
        let (clones, dir, key) = (self.clones.clone(), self.dir.clone(), self.key.clone());
        let noted = tokio::task::spawn_blocking(move || {
            clones.note(&dir, &key, |r| {
                // Somebody may have said meanwhile that no session is to start.
                let waits = r.data.waits && over.waits;
                r.data = CloneData {
                    waits,
                    message: r.data.message,
                    ..over
                };
            })
        });
        let _ = noted.await;
        self.tell.send_replace(data);
    }

    async fn work(&self, first: CloneData) -> CloneData {
        let (host, ask, stop) = (self.host.clone(), self.ask.clone(), self.stop.clone());
        let (clones, dir, key) = (self.clones.clone(), self.dir.clone(), self.key.clone());
        let tell = self.tell.clone();
        let mut lost = first.clone();
        let work = tokio::task::spawn_blocking(move || {
            clone_on(&host, &ask, first, &stop, &|data, made| {
                if let Some(made) = made {
                    let _ = clones.note(&dir, &key, |r| r.made = made.clone());
                }
                tell.send_replace(data.clone());
            })
        });
        match work.await {
            Ok(data) => data,
            Err(_) => {
                let made = self.clones.note(&self.dir, &self.key, |r| r.made.clone());
                failed(&mut lost, CloneWhy::Failed, &made.unwrap_or_default());
                lost
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_progress_of_git_is_read() {
        let mut said = Said::default();
        said.hear(b"Cloning into '.'...\nremote: Counting objects:  50% (5/10)\r");
        assert_eq!(said.step.unwrap().step, CloneStep::Asking);
        said.hear(b"Receiving objects:  45% (123/456), 12.50 MiB | 3.00 MiB/s\rRecei");
        let getting = Step {
            step: CloneStep::Getting,
            percent: Some(45),
            bytes: Some(12 * 1024 * 1024 + 512 * 1024),
        };
        assert_eq!(said.step, Some(getting));
        said.hear(b"ving objects: 100% (456/456), 2.00 GiB | 3.00 MiB/s, done.\n");
        assert_eq!(said.step.unwrap().bytes, Some(2 * 1024 * 1024 * 1024));
        said.hear(b"Resolving deltas:   7% (1/14)\rUpdating files:  99% (1/1)\r");
        let step = said.step.unwrap();
        assert_eq!((step.step, step.percent), (CloneStep::Writing, Some(99)));
        assert_eq!(said.words, "cloning into '.'...\n");
        said.hear("fatal: x\n".repeat(9_000).as_bytes());
        assert!(said.words.len() <= WORDS_MAX);
    }

    #[test]
    fn the_last_words_of_git_have_a_reason() {
        for (words, ssh, why) in [
            (
                "remote: Repository not found.\nfatal: repository 'https://github.com/a/b/' not found",
                false,
                CloneWhy::NotFound,
            ),
            (
                "fatal: could not read Username for 'https://github.com': terminal prompts disabled",
                false,
                CloneWhy::NotFound,
            ),
            (
                "git@github.com: Permission denied (publickey).\nfatal: Could not read from remote repository.\n\nPlease make sure you have the correct access rights",
                true,
                CloneWhy::NoKey,
            ),
            (
                "Host key verification failed.\nfatal: Could not read from remote repository.",
                true,
                CloneWhy::UnknownHost,
            ),
            (
                "fatal: unable to access 'https://x/': Could not resolve host: x",
                false,
                CloneWhy::Network,
            ),
            (
                "ssh: connect to host x port 22: Connection timed out\nfatal: Could not read from remote repository.\nPlease make sure you have the correct access rights",
                true,
                CloneWhy::Network,
            ),
            (
                "error: RPC failed; curl 56\nfatal: early EOF",
                false,
                CloneWhy::Network,
            ),
            (
                "fatal: write error: No space left on device",
                false,
                CloneWhy::Full,
            ),
            (
                "fatal: transport 'file' not allowed",
                false,
                CloneWhy::Failed,
            ),
        ] {
            assert_eq!(why_of(&words.to_lowercase(), ssh), why, "{words}");
        }
    }

    #[test]
    fn the_longest_branch_the_address_begins_with_is_meant() {
        let heads = b"1a\trefs/heads/fix\n2b\trefs/heads/fix/login\n3c\trefs/heads/main\n";
        let of = |asked: &str| branch_of(heads, asked);
        assert_eq!(of("main").as_deref(), Some("main"));
        assert_eq!(of("fix/login/docs").as_deref(), Some("fix/login"));
        assert_eq!(of("fix/other").as_deref(), Some("fix"));
        assert_eq!(of("mainly"), None);
        assert_eq!(of("1a2b3c"), None);
    }
}
