//! The `fs_copies` op: the copies (linked `git worktree`s) of the repository a
//! session works in, its main folder among them; and the way from the id of one
//! to its folder, for [`changes`](crate::runner::changes) and
//! [`diff`](crate::runner::diff).
//!
//! **A caller names no folder.** It sends an id, which means something only
//! when git lists the copy for the repository of the session's own launch
//! directory, at the moment of the request. Git keeps that list in files, so
//! the folder it names is asked in turn whether it is a copy of this repository
//! (`find`); a list that points anywhere else opens nothing.
//!
//! Git is asked as for a diff: a fixed argv, a cleared environment, one
//! deadline. The order is that of the last commits. The time a folder or its
//! index was touched says nothing: `git status` alone changes it.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::runner::diff::Ctx;
use crate::runner::RunnerError;
use crate::wire::{FsChangesState, FsCopiesData, FsCopy};

/// Most copies one answer holds.
pub const MAX_COPIES: usize = 500;

/// Most bytes of git's list that are read.
const LIST_MAX_BYTES: usize = 1024 * 1024;

/// Hex characters of an id.
const ID_LEN: usize = 16;

/// The copies of the repository `cwd` is in. Blocking: run it off the async
/// workers.
pub fn fs_copies(cwd: &Path) -> Result<FsCopiesData, RunnerError> {
    let path_env = std::env::var_os("PATH").unwrap_or_default();
    fs_copies_in(cwd, &path_env)
}

/// [`fs_copies`] with an explicit `PATH` to look `git` up in.
pub fn fs_copies_in(cwd: &Path, path_env: &OsStr) -> Result<FsCopiesData, RunnerError> {
    let none = |state| FsCopiesData {
        state,
        copies: Vec::new(),
        more: 0,
        sub: None,
    };
    if !cwd.is_dir() {
        return Err(gone());
    }
    let Some(ctx) = Ctx::new(cwd, path_env) else {
        return Ok(none(FsChangesState::NoGit));
    };
    if !ctx.in_work_tree()? {
        return Ok(none(FsChangesState::NotARepo));
    }
    let top = Top::of(&ctx)?;
    let mut entries = entries(&ctx)?;
    let times = commit_times(&ctx, &entries);
    for e in &mut entries {
        e.copy.own = same(&e.copy.folder, &top.root);
        e.copy.committed_at = e.head.as_ref().and_then(|id| times.get(id)).copied();
    }
    let mut copies: Vec<FsCopy> = entries.into_iter().map(|e| e.copy).collect();
    // `false` comes before `true`, and nothing before a time.
    copies.sort_by(|a, b| {
        (!a.own, !a.main, b.committed_at, &a.folder).cmp(&(
            !b.own,
            !b.main,
            a.committed_at,
            &b.folder,
        ))
    });
    let more = copies.len().saturating_sub(MAX_COPIES) as u32;
    copies.truncate(MAX_COPIES);
    Ok(FsCopiesData {
        state: FsChangesState::Listed,
        copies,
        more,
        sub: Some(top.prefix).filter(|p| !p.is_empty()),
    })
}

/// The copy `id` of the repository `cwd` is in.
pub(super) fn find(cwd: &Path, id: &str) -> Result<FsCopy, RunnerError> {
    let path_env = std::env::var_os("PATH").unwrap_or_default();
    find_in(cwd, id, &path_env)
}

/// [`find`] with an explicit `PATH` to look `git` up in.
fn find_in(cwd: &Path, id: &str, path_env: &OsStr) -> Result<FsCopy, RunnerError> {
    if id.len() != ID_LEN || !id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(RunnerError::BadRequest("bad copy id".to_string()));
    }
    if !cwd.is_dir() {
        return Err(gone());
    }
    let ctx = Ctx::new(cwd, path_env).ok_or_else(gone)?;
    if !ctx.in_work_tree()? {
        return Err(gone());
    }
    let ours = Top::of(&ctx)?;
    let copy = entries(&ctx)?
        .into_iter()
        .map(|e| e.copy)
        .find(|c| c.id == id)
        .ok_or_else(gone)?;
    let there = Ctx::new(Path::new(&copy.folder), path_env).ok_or_else(gone)?;
    let its = Top::of(&there)?;
    if !same(&its.common, &ours.common) || !same(&its.root, &copy.folder) {
        return Err(gone());
    }
    Ok(copy)
}

fn gone() -> RunnerError {
    RunnerError::NotFound("the copy is not there any more".to_string())
}

/// Two names of one folder: a path can go through a link.
fn same(a: &str, b: &str) -> bool {
    let real = |p: &str| Path::new(p).canonicalize().ok();
    a == b || real(a).is_some_and(|a| Some(a) == real(b))
}

/// The last part of a path.
pub(super) fn base_name(path: &str) -> Option<String> {
    let name = path.trim_end_matches('/').rsplit('/').next();
    name.filter(|n| !n.is_empty()).map(str::to_string)
}

/// Where the folder of a [`Ctx`] stands in its repository.
struct Top {
    root: String,
    /// The git folder all copies share.
    common: String,
    /// Where in `root` the folder is, `web/app`.
    prefix: String,
}

impl Top {
    fn of(ctx: &Ctx) -> Result<Top, RunnerError> {
        let failed = || RunnerError::Io("git rev-parse failed".to_string());
        let out = ctx.ask(&[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-common-dir",
            "--show-prefix",
        ])?;
        let said = String::from_utf8(out.stdout).map_err(|_| failed())?;
        // The prefix of the top folder is an empty line. A path with a line
        // break in it makes more lines, and is not guessed at.
        let lines: Vec<&str> = said.lines().collect();
        match lines[..] {
            [root, common, prefix]
                if out.code == Some(0) && root.starts_with('/') && common.starts_with('/') =>
            {
                Ok(Top {
                    root: root.to_string(),
                    common: common.to_string(),
                    prefix: prefix.trim_end_matches('/').to_string(),
                })
            }
            _ => Err(failed()),
        }
    }
}

/// One entry of git's list.
struct Entry {
    copy: FsCopy,
    /// Its commit; `None` before the first one.
    head: Option<String>,
}

/// The main folder's branch, when it is on one, and every folder that git counts
/// as a copy, those that are gone too.
pub(super) fn registered(ctx: &Ctx) -> Result<(Option<String>, Vec<String>), RunnerError> {
    let all = parse(&list(ctx)?);
    let main = all.iter().find(|e| e.copy.main);
    let branch = main.and_then(|e| e.copy.branch.clone());
    Ok((branch, all.into_iter().map(|e| e.copy.folder).collect()))
}

fn list(ctx: &Ctx) -> Result<Vec<u8>, RunnerError> {
    let out = ctx.ask_list(&["worktree", "list", "--porcelain", "-z"], LIST_MAX_BYTES)?;
    if out.code != Some(0) || out.capped {
        return Err(RunnerError::Io("git worktree list failed".to_string()));
    }
    Ok(out.stdout)
}

fn entries(ctx: &Ctx) -> Result<Vec<Entry>, RunnerError> {
    let mut all = parse(&list(ctx)?);
    // Git keeps a folder that was deleted by hand in its list. Only one that is
    // surely gone is left out: another that cannot be read says so when asked.
    all.retain(|e| {
        let marker = Path::new(&e.copy.folder).join(".git");
        !matches!(std::fs::symlink_metadata(marker), Err(err) if err.kind() == std::io::ErrorKind::NotFound)
    });
    Ok(all)
}

/// `git worktree list --porcelain -z`: NUL-ended lines, an empty one after each
/// entry, the main one first. A bare repository is no folder to work in, and a
/// name that is no plain text cannot be shown.
fn parse(out: &[u8]) -> Vec<Entry> {
    let mut all = Vec::new();
    let mut first = true;
    let mut lines = out.split(|b| *b == 0);
    loop {
        let entry: Vec<&[u8]> = lines.by_ref().take_while(|l| !l.is_empty()).collect();
        if entry.is_empty() {
            return all;
        }
        let main = std::mem::take(&mut first);
        let field = |name: &str| {
            let of = |l: &&[u8]| {
                std::str::from_utf8(l)
                    .ok()?
                    .strip_prefix(name)
                    .map(str::to_string)
            };
            entry.iter().find_map(of)
        };
        if entry.contains(&&b"bare"[..]) {
            continue;
        }
        let Some(folder) = field("worktree ").filter(|f| !f.chars().any(char::is_control)) else {
            continue;
        };
        let Some(name) = base_name(&folder) else {
            continue;
        };
        let copy = FsCopy {
            id: hex::encode(Sha256::digest(folder.as_bytes()))[..ID_LEN].to_string(),
            name,
            main,
            own: false,
            branch: field("branch refs/heads/"),
            committed_at: None,
            folder,
        };
        let is_commit = |id: &String| {
            id.len() >= 40
                && id.bytes().all(|b| b.is_ascii_hexdigit())
                && id.bytes().any(|b| b != b'0')
        };
        all.push(Entry {
            copy,
            head: field("HEAD ").filter(is_commit),
        });
    }
}

/// When the commits of `entries` were made; what git does not say is missing.
fn commit_times(ctx: &Ctx, entries: &[Entry]) -> HashMap<String, i64> {
    let mut ids: Vec<&str> = entries.iter().filter_map(|e| e.head.as_deref()).collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return HashMap::new();
    }
    let mut argv = vec![
        "rev-list",
        "--no-walk=unsorted",
        "--timestamp",
        "--ignore-missing",
    ];
    argv.extend(ids);
    argv.push("--");
    let Ok(out) = ctx.ask_list(&argv, LIST_MAX_BYTES) else {
        return HashMap::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let (at, id) = line.split_once(' ')?;
            Some((id.to_string(), at.parse().ok()?))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_of_git_is_read_entry_by_entry() {
        let sha = "a".repeat(40);
        let zero = "0".repeat(40);
        let out = format!(
            "worktree /w/kb\0HEAD {sha}\0branch refs/heads/main\0\0\
             worktree /w/copies/login page\0HEAD {sha}\0detached\0locked worktree x\0\0\
             worktree /w/new\0HEAD {zero}\0branch refs/heads/fix/a\0\0"
        );
        let all = parse(out.as_bytes());
        let seen: Vec<_> = all
            .iter()
            .map(|e| {
                let c = &e.copy;
                (
                    c.name.as_str(),
                    c.main,
                    c.branch.as_deref(),
                    e.head.is_some(),
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                ("kb", true, Some("main"), true),
                ("login page", false, None, true),
                ("new", false, Some("fix/a"), false),
            ]
        );
        assert!(all.iter().all(|e| e.copy.id.len() == ID_LEN));
        assert_ne!(all[0].copy.id, all[1].copy.id);
    }

    #[test]
    fn a_bare_repository_and_a_name_with_a_line_break_are_no_entry() {
        let out = b"worktree /w/app.git\0bare\0\0worktree /w/a\nb\0HEAD x\0detached\0\0worktree /w/one\0HEAD x\0detached\0\0";
        let all = parse(out);
        assert_eq!(all.len(), 1);
        assert_eq!(
            (all[0].copy.name.as_str(), all[0].copy.main),
            ("one", false)
        );
        assert!(parse(b"").is_empty());
    }

    #[test]
    fn only_an_id_is_an_id() {
        let tmp = tempfile::tempdir().unwrap();
        for bad in ["", "/w/kb", "../../../../etc", "0123456789ABCDEF", "0123"] {
            let said = find_in(tmp.path(), bad, OsStr::new(""));
            assert!(matches!(said, Err(RunnerError::BadRequest(_))), "{bad}");
        }
    }
}
