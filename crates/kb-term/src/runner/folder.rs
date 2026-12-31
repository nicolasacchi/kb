//! The `make_folder` op: ONE new folder for a new project, with an empty git
//! repository in it when that is asked for.
//!
//! The runner makes it and not the daemon, which may live in a container and
//! not see the home of the user. Whoever may ask at all is the daemon's to
//! say; here is what may be made:
//!
//! - **One level.** The folder it goes in must be there and be a folder itself,
//!   no symbolic link. It is named by an absolute path, or by `~` or `~/...`
//!   for the home of the runner's user, without `.` and `..`, and it is not in
//!   a `.git` or `.ssh` folder.
//! - **A plain name** ([`plain_name`]).
//! - **Nothing that is there is touched.** A folder of that name is an answer
//!   (`created: false`), not an error, and nothing is written in it, no git
//!   repository either. So a repeated request does no harm. Anything else of
//!   that name is refused.
//! - The rights of the new folder are those of the user's umask.
//!
//! **Git** is started from a fixed argv, without a shell, with [`GIT_TIMEOUT`]
//! for all of it. It reads the user's own configuration, for the name of the
//! first branch. It makes no commit and knows no remote. When it fails, the
//! folder stays and the answer says so.
//!
//! No path and no name is logged, and no error of this module names one.

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::runner::diff::{find_git, kill_group};
use crate::runner::RunnerError;
use crate::wire::{FolderData, FolderGit};

/// Longest name of a new folder, in bytes.
pub const MAX_NAME_BYTES: usize = 100;

/// Longest path of a new folder, in bytes: what a launch takes as its folder.
pub const MAX_PATH_BYTES: usize = 512;

/// Longest git may take.
pub const GIT_TIMEOUT: Duration = Duration::from_secs(10);

/// What the runner's own environment says.
pub struct Host<'a> {
    /// The home folder of its user.
    pub home: Option<&'a Path>,
    /// Where git is looked up.
    pub path_env: &'a OsStr,
    /// Longest git may take.
    pub git_timeout: Duration,
}

/// Make the folder `name` in `parent`. Blocking: run it off the async workers.
pub fn make_folder(parent: &str, name: &str, git: bool) -> Result<FolderData, RunnerError> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let path_env = std::env::var_os("PATH").unwrap_or_default();
    let host = Host {
        home: home.as_deref(),
        path_env: &path_env,
        git_timeout: GIT_TIMEOUT,
    };
    make_folder_on(&host, parent, name, git)
}

/// [`make_folder`] with an explicit environment.
pub fn make_folder_on(
    host: &Host<'_>,
    parent: &str,
    name: &str,
    git: bool,
) -> Result<FolderData, RunnerError> {
    if !plain_name(name) {
        return Err(bad("this name cannot be the name of a folder"));
    }
    let path = parent_folder(host, parent)?.join(name);
    let text = path
        .to_str()
        .filter(|p| p.len() <= MAX_PATH_BYTES)
        .ok_or_else(|| bad("the path of the folder is too long"))?
        .to_string();
    let created = match std::fs::create_dir(&path) {
        Ok(()) => true,
        Err(e) if e.kind() == ErrorKind::AlreadyExists => false,
        Err(e) => return Err(refused(&e)),
    };
    if !created && !is_folder(&path) {
        return Err(RunnerError::NotAFile(
            "something else with this name is there already".to_string(),
        ));
    }
    let git = match (created, git) {
        (true, true) if init(host, &path) => FolderGit::Made,
        (true, true) => FolderGit::Failed,
        _ => FolderGit::Off,
    };
    Ok(FolderData {
        path: text,
        created,
        git,
    })
}

/// One name that is no path, is not hidden, and is no option to a program that
/// gets it as an argument: at most [`MAX_NAME_BYTES`], no slash, no control
/// character, no `.` or `-` in front and no space at either end.
pub fn plain_name(name: &str) -> bool {
    (1..=MAX_NAME_BYTES).contains(&name.len())
        && !name.starts_with(['.', '-'])
        && name.trim() == name
        && !name.chars().any(|c| c == '/' || c.is_control())
}

fn bad(why: &str) -> RunnerError {
    RunnerError::BadRequest(why.to_string())
}

fn is_folder(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

fn refused(e: &std::io::Error) -> RunnerError {
    match e.kind() {
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
            RunnerError::Denied("there is no permission to make a folder there".to_string())
        }
        ErrorKind::NotFound | ErrorKind::NotADirectory => missing(),
        // The words of the system, which name no path.
        kind => RunnerError::Io(format!("the folder was not made: {kind}")),
    }
}

fn missing() -> RunnerError {
    RunnerError::NotFound("the folder it goes in is not there".to_string())
}

/// The folder a new one goes in, as an absolute path.
pub(super) fn parent_folder(host: &Host<'_>, parent: &str) -> Result<PathBuf, RunnerError> {
    if parent.chars().any(char::is_control) || parent.split('/').any(|p| p == "." || p == "..") {
        return Err(bad("the folder it goes in must be a plain path"));
    }
    let path = match parent.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            // The home itself may be reached through a link.
            let home = host.home.filter(|h| h.is_absolute()).ok_or_else(missing)?;
            let home = std::fs::canonicalize(home).map_err(|_| missing())?;
            home.join(rest.trim_matches('/'))
        }
        _ => PathBuf::from(parent),
    };
    if !path.is_absolute() {
        return Err(bad("the folder it goes in must be an absolute path"));
    }
    // Without the slash at its end, which would look through a link.
    let path: PathBuf = path.components().collect();
    let hidden = |c: Component<'_>| matches!(c, Component::Normal(n) if n == ".git" || n == ".ssh");
    if path.components().any(hidden) {
        return Err(RunnerError::Denied(
            "no project goes in a folder of git or of keys".to_string(),
        ));
    }
    match std::fs::symlink_metadata(&path) {
        Ok(m) if m.is_dir() => Ok(path),
        Ok(m) if m.is_symlink() => Err(bad(
            "the folder it goes in is a link; name the folder itself",
        )),
        Ok(_) => Err(missing()),
        Err(e) => Err(refused(&e)),
    }
}

/// Make an empty git repository in `folder`; whether there is one now.
fn init(host: &Host<'_>, folder: &Path) -> bool {
    let Some(git) = find_git(host.path_env) else {
        return false;
    };
    let mut cmd = Command::new(git);
    cmd.arg("-C").arg(folder).args(["init", "--quiet"]);
    // Nothing of the runner's own environment may lead git elsewhere.
    cmd.env_clear()
        .env("PATH", host.path_env)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    if let Some(home) = host.home {
        cmd.env("HOME", home);
    }
    if let Some(config) = std::env::var_os("XDG_CONFIG_HOME") {
        cmd.env("XDG_CONFIG_HOME", config);
    }
    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    let give_up = Instant::now() + host.git_timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < give_up => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                kill_group(&mut child);
                let _ = child.wait();
                return false;
            }
        }
    }
}
