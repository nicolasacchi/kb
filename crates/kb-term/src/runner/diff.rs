//! The `fs_diff` op (CHGDIFF): the working-tree diff of ONE file of a
//! session's launch working directory against HEAD.
//!
//! **Read-only and contained.** The requested path is judged before git is
//! spawned: [`files::split_path`] turns it into a relative path (an absolute
//! path must lie under the root), any `..` is refused, the PARENT directory
//! is opened through the same kernel-contained walk the listing op uses
//! ([`files::fs_ls`], `openat2` with `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS`,
//! so a symlink anywhere in the parent path or an escape is refused by the
//! kernel), and the LEAF is `lstat`ed: a symlink, a directory or any other
//! non-regular file is `not-a-file`. A leaf that does not exist is allowed
//! (a deleted file still has a diff).
//!
//! **Git is run from a fixed argv, never a shell.** The environment is
//! cleared and rebuilt (`HOME=/nonexistent`, no system or global config,
//! no optional locks, no terminal prompts, `LC_ALL=C`), the repo-level
//! config that can run code is overridden on the command line
//! (`core.fsmonitor`, `core.pager`, `diff.external`) and the diff is asked
//! with `--no-ext-diff --no-textconv --no-color --no-renames`. The ONLY
//! caller-derived element is the validated relative path, passed after `--`
//! and with `--literal-pathspecs` so no pathspec magic or glob applies.
//! Residual exposure, stated honestly: a `filter.<name>.clean` command in the
//! repo's own `.git/config` (selected by a `.gitattributes` line) is run by
//! git when it hashes a work-tree file, and git has no switch to disable it.
//! Writing `.git/config` already implies same-uid code execution, so this is
//! recorded rather than defended.
//!
//! **A body describes exactly ONE path (REVFIX2).** Git matches a pathspec
//! as a directory prefix even under `--literal-pathspecs`, so a requested
//! name that is gone from disk (or now a regular file) could otherwise
//! return the deleted bodies of every tracked file below it. Before any body
//! is read, `git diff --name-only -z` lists the paths the request covers:
//! any hard-denied name is `denied`, any set other than exactly the
//! requested path is `not-a-file`, and the body itself must carry exactly
//! one `diff --git` section whose path is the request.
//!
//! Git gets ONE wall-clock deadline for the whole request (shared by every
//! invocation) and a stdout byte cap; on either it is killed (the whole
//! process group) and reaped.
//!
//! Expected states (not a repo, untracked, binary, too large, ...) are
//! typed values of an `ok` reply ([`FsDiffState`]), never errors.
//!
//! **Another base.** A request may name what the file is compared with
//! ([`FsBase`]). The base is one of two fixed words, never a revision from
//! the caller: `branch` is resolved here to a commit id. With a base, a file
//! git does not track comes with its whole text as added lines; that text is
//! read through [`files::fs_get`] (the contained open of a download) and
//! written as a diff here, so git is not asked about a file it does not know.

use std::ffi::OsStr;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::runner::copies;
use crate::runner::files::{self, split_path};
use crate::runner::upload::FILE_MAX_BYTES;
use crate::runner::RunnerError;
use crate::wire::{FsBase, FsDiffData, FsDiffState};

/// Largest diff text returned, in bytes. A diff over this is `too-large`.
pub const DIFF_MAX_BYTES: usize = 256 * 1024;

/// Wall-clock budget of one whole `fs_diff` request (every git invocation
/// of it shares this deadline; the relay's own budget is 30 s).
pub const GIT_TIMEOUT: Duration = Duration::from_secs(10);

/// Most stderr bytes kept (only used to classify a failure).
const STDERR_CAP: usize = 8 * 1024;

fn state(state: FsDiffState) -> FsDiffData {
    FsDiffData {
        state,
        diff: None,
        bytes: 0,
        truncated: false,
    }
}

fn too_large(bytes: u64) -> FsDiffData {
    FsDiffData {
        state: FsDiffState::TooLarge,
        diff: None,
        bytes,
        truncated: true,
    }
}

/// The diff of `path` (relative to `root`, or absolute under it) against
/// `base`, HEAD when none is given. Blocking: run it off the async workers.
pub fn fs_diff(root: &Path, path: &str, base: Option<FsBase>) -> Result<FsDiffData, RunnerError> {
    let path_env = std::env::var_os("PATH").unwrap_or_default();
    fs_diff_in(root, path, base, &path_env)
}

/// [`fs_diff`] in the copy `copy` of the repository `cwd` is in.
pub fn fs_diff_of(
    cwd: &Path,
    copy: Option<&str>,
    path: &str,
    base: Option<FsBase>,
) -> Result<FsDiffData, RunnerError> {
    match copy {
        None => fs_diff(cwd, path, base),
        Some(id) => fs_diff(Path::new(&copies::find(cwd, id)?.folder), path, base),
    }
}

/// [`fs_diff`] with an explicit `PATH` to look `git` up in (and hand to it).
pub fn fs_diff_in(
    root: &Path,
    path: &str,
    base: Option<FsBase>,
    path_env: &OsStr,
) -> Result<FsDiffData, RunnerError> {
    let rel = contained_rel(root, path)?;
    let Some(rel) = rel else {
        return Ok(state(FsDiffState::PathNotFound));
    };
    let leaf_exists = leaf_state(root, &rel)?;
    let Some(ctx) = Ctx::new(root, path_env) else {
        return Ok(state(FsDiffState::NoGit));
    };
    let branch = if base == Some(FsBase::Branch) {
        if !ctx.in_work_tree()? {
            return Ok(state(FsDiffState::NotARepo));
        }
        let Some(from) = ctx.branch_base()? else {
            return Ok(state(FsDiffState::NoBase));
        };
        Some(from.commit)
    } else {
        None
    };

    // Step 1: which paths does this request cover? Exactly {rel}, or refuse.
    let mut target = branch.as_deref().unwrap_or(HEAD);
    let mut names = ctx.run(
        &diff_argv(target, &["--name-only", "-z", "--relative"]),
        &rel,
        DIFF_MAX_BYTES,
    )?;
    if names.code != Some(0) && is_no_head(&names.stderr) {
        // A repo with no commit yet has no HEAD: the staged state against the
        // empty tree is the honest diff (`--cached` needs no HEAD).
        target = NO_COMMIT;
        names = ctx.run(
            &diff_argv(target, &["--name-only", "-z", "--relative"]),
            &rel,
            DIFF_MAX_BYTES,
        )?;
    }
    let mut covered_empty = false;
    if names.capped {
        return Err(not_a_single_file());
    }
    if names.code == Some(0) {
        let set: Vec<&[u8]> = names
            .stdout
            .split(|b| *b == 0)
            .filter(|n| !n.is_empty())
            .collect();
        if set
            .iter()
            .any(|n| files::denied(Path::new(&*String::from_utf8_lossy(n))))
        {
            return Err(RunnerError::Denied(
                "keys, .env files and git objects are never served".to_string(),
            ));
        }
        if set.is_empty() {
            covered_empty = true;
        } else if set.len() != 1 || set[0] != rel.as_bytes() {
            return Err(not_a_single_file());
        }
    }

    // Step 2: the body (skipped when nothing is covered: it would be empty).
    // A name pass that FAILED proved nothing about the covered set, so no
    // body is read either (fail closed): its own exit and stderr are
    // classified below exactly as a failed body would be.
    let out = if names.code != Some(0) {
        Out {
            code: names.code,
            stdout: Vec::new(),
            stderr: names.stderr,
            capped: false,
        }
    } else if covered_empty {
        Out {
            code: Some(0),
            stdout: Vec::new(),
            stderr: Vec::new(),
            capped: false,
        }
    } else {
        ctx.run(&diff_argv(target, &[]), &rel, DIFF_MAX_BYTES)?
    };
    if out.capped {
        return Ok(too_large(out.stdout.len() as u64));
    }
    let mut diff_failed = false;
    if out.code != Some(0) {
        let err = String::from_utf8_lossy(&out.stderr).to_lowercase();
        if err.contains("not a git repository") || err.contains("dubious ownership") {
            return Ok(state(FsDiffState::NotARepo));
        }
        // Outside a repo git's `diff` degrades to `--no-index` usage errors
        // with no "not a git repository" text, so a failure is classified by
        // the `ls-files` probe below (which does say it), and only a failure
        // inside a repo is an error.
        diff_failed = true;
    } else if !out.stdout.is_empty() {
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        if !single_section_for(&text, &rel) {
            return Err(not_a_single_file());
        }
        if text
            .lines()
            .any(|l| l.starts_with("Binary files ") && l.ends_with(" differ"))
        {
            return Ok(state(FsDiffState::Binary));
        }
        return Ok(FsDiffData {
            state: FsDiffState::Diff,
            bytes: out.stdout.len() as u64,
            diff: Some(text),
            truncated: false,
        });
    }

    // Empty answer: tracked and unchanged, untracked, or nothing at all.
    let probe = ctx.run(
        &[
            "--no-pager",
            "--literal-pathspecs",
            "ls-files",
            "--error-unmatch",
        ],
        &rel,
        STDERR_CAP,
    )?;
    if probe.code != Some(0) {
        let err = String::from_utf8_lossy(&probe.stderr).to_lowercase();
        if err.contains("not a git repository") || err.contains("dubious ownership") {
            return Ok(state(FsDiffState::NotARepo));
        }
    }
    if diff_failed {
        return Err(RunnerError::Io("git diff failed".to_string()));
    }
    if probe.code == Some(0) {
        return Ok(state(FsDiffState::Clean));
    }
    match (leaf_exists, base) {
        (true, Some(_)) => untracked_diff(root, &rel),
        (true, None) => Ok(state(FsDiffState::Untracked)),
        (false, _) => Ok(state(FsDiffState::PathNotFound)),
    }
}

/// The diff of a file git does not track: all of its text is new.
fn untracked_diff(root: &Path, rel: &str) -> Result<FsDiffData, RunnerError> {
    use std::os::unix::fs::PermissionsExt;
    let (file, bytes) = match files::fs_get(root, rel, 0, DIFF_MAX_BYTES as u64) {
        Ok(read) => read,
        Err(RunnerError::TooLarge(_)) => return Ok(too_large(FILE_MAX_BYTES)),
        // Gone since it was looked at.
        Err(RunnerError::NotFound(_)) => return Ok(state(FsDiffState::PathNotFound)),
        Err(e) => return Err(e),
    };
    if is_binary(&bytes) {
        return Ok(state(FsDiffState::Binary));
    }
    if file.size > DIFF_MAX_BYTES as u64 {
        return Ok(too_large(file.size));
    }
    let executable = std::fs::symlink_metadata(root.join(rel))
        .map(|m| m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false);
    let text = new_file_diff(rel, executable, &String::from_utf8_lossy(&bytes));
    if text.len() > DIFF_MAX_BYTES {
        return Ok(too_large(text.len() as u64));
    }
    Ok(FsDiffData {
        state: FsDiffState::Diff,
        bytes: text.len() as u64,
        diff: Some(text),
        truncated: false,
    })
}

/// Git's own rule: a NUL in the first 8000 bytes means that it is no text.
pub(super) fn is_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8000).any(|b| *b == 0)
}

/// `body` as the unified diff git writes for a new file.
fn new_file_diff(rel: &str, executable: bool, body: &str) -> String {
    // A line break in a name must not start a line of the diff.
    let name: String = rel
        .chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect();
    let mode = if executable { "100755" } else { "100644" };
    let mut out = format!("diff --git a/{name} b/{name}\nnew file mode {mode}\n");
    if body.is_empty() {
        return out;
    }
    let count = match body.split_inclusive('\n').count() {
        1 => String::new(),
        n => format!(",{n}"),
    };
    out.push_str(&format!(
        "--- /dev/null\n+++ b/{name}\n@@ -0,0 +1{count} @@\n"
    ));
    for line in body.split_inclusive('\n') {
        out.push('+');
        out.push_str(line);
    }
    if !body.ends_with('\n') {
        out.push_str("\n\\ No newline at end of file\n");
    }
    out
}

fn not_a_single_file() -> RunnerError {
    RunnerError::NotAFile("the path is not one regular file".to_string())
}

/// What `git diff` compares the working tree with.
pub(super) const HEAD: &str = "HEAD";
/// The same in a repository without a commit: what is staged, against nothing.
pub(super) const NO_COMMIT: &str = "--cached";

/// The fixed `git diff` argv (everything before the `--` pathspec). `target`
/// is [`HEAD`], [`NO_COMMIT`] or a commit id this module read from git.
pub(super) fn diff_argv<'a>(target: &'a str, extra: &[&'a str]) -> Vec<&'a str> {
    let mut v = vec![
        "--no-pager",
        "--literal-pathspecs",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.pager=cat",
        "-c",
        "diff.external=",
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
    ];
    v.extend_from_slice(extra);
    v.push(target);
    v
}

/// Whether `text` holds exactly one `diff --git` section and its path is
/// `rel` (the header path is repo-root relative, so it may carry a prefix of
/// directories above the launch directory) and not hard-denied. A quoted
/// header (special characters) cannot be parsed and is judged on the count
/// alone: the name-only pass already proved the covered set is `{rel}`.
fn single_section_for(text: &str, rel: &str) -> bool {
    let mut headers = text.lines().filter(|l| l.starts_with("diff --git "));
    let Some(h) = headers.next() else {
        return false;
    };
    if headers.next().is_some() {
        return false;
    }
    let rest = &h["diff --git ".len()..];
    let Some(rest) = rest.strip_prefix("a/") else {
        return true;
    };
    if rest.contains('"') {
        return true;
    }
    // `a/<P> b/<P>` with --no-renames: both halves are the same path.
    let n = rest.len();
    if n < 4 || (n - 3) % 2 != 0 {
        return false;
    }
    let p = &rest[..(n - 3) / 2];
    if rest[(n - 3) / 2..] != format!(" b/{p}") {
        return false;
    }
    (p == rel || p.ends_with(&format!("/{rel}"))) && !files::denied(Path::new(p))
}

fn is_no_head(stderr: &[u8]) -> bool {
    let err = String::from_utf8_lossy(stderr).to_lowercase();
    err.contains("ambiguous argument 'head'")
        || err.contains("unknown revision")
        || err.contains("bad revision 'head'")
}

/// Validate `path` against `root` and return the clean relative path, or
/// `None` when the parent directory does not exist. Refusals (`outside-root`,
/// `not-a-file`, `bad-request`) happen here, before any git is spawned.
fn contained_rel(root: &Path, path: &str) -> Result<Option<String>, RunnerError> {
    let (rel, clean) = split_path(root, path)?;
    if rel.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(RunnerError::OutsideRoot(
            "path must not contain `..`".to_string(),
        ));
    }
    if clean.is_empty() {
        return Err(RunnerError::BadRequest(
            "a file path is required".to_string(),
        ));
    }
    // The hard deny list of the file ops (dotenv files, private keys, a git
    // object store) applies to a diff too: a diff body is file content.
    if files::denied(Path::new(&clean)) {
        return Err(RunnerError::Denied(
            "keys, .env files and git objects are never served".to_string(),
        ));
    }
    let parent = PathBuf::from(&clean);
    let parent = parent
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| ".".to_string());
    match files::fs_ls(root, "cwd", &parent) {
        Ok(_) => Ok(Some(clean)),
        Err(RunnerError::NotFound(_)) => Ok(None),
        Err(e) => Err(e),
    }
}

/// `lstat` the leaf: `Ok(true)` a regular file, `Ok(false)` absent, a
/// refusal for a symlink, directory or other special file.
fn leaf_state(root: &Path, rel: &str) -> Result<bool, RunnerError> {
    match std::fs::symlink_metadata(root.join(rel)) {
        Ok(m) if m.file_type().is_file() => Ok(true),
        Ok(_) => Err(RunnerError::NotAFile(
            "not a regular file (symbolic links are not followed)".to_string(),
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(RunnerError::Io(format!("stat failed: {e}"))),
    }
}

/// Look `git` up in `path_env` (an executable regular file).
pub(super) fn find_git(path_env: &OsStr) -> Option<PathBuf> {
    find_program(path_env, "git")
}

/// Look `name` up in `path_env` (an executable regular file).
pub(super) fn find_program(path_env: &OsStr, name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(path_env)
        // A relative or empty PATH entry would resolve against the runner's
        // own cwd: only absolute directories are searched.
        .filter(|d| d.is_absolute())
        .map(|d| d.join(name))
        .find(|c| {
            std::fs::metadata(c)
                .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
        })
}

/// Where this branch left the default branch.
pub(super) struct BranchBase {
    /// The full commit id.
    pub(super) commit: String,
    /// The name of the default branch (`origin/main`, `main`).
    pub(super) label: String,
    /// The branch has no commit of its own.
    pub(super) is_head: bool,
}

/// What a branch has that no default branch has: see [`Ctx::own_commits`].
#[derive(Default)]
pub(super) struct OwnCommits {
    pub(super) count: Option<u32>,
    /// It is the default branch itself.
    pub(super) on_default: bool,
    /// What to compare it with; only when `count` is above 0, and never for the
    /// default branch.
    pub(super) compare_with: Option<String>,
}

pub(super) struct Ctx {
    git: PathBuf,
    root: PathBuf,
    path_env: std::ffi::OsString,
    /// The one deadline shared by every git invocation of the request.
    deadline: Instant,
    /// The home folder whose git configuration counts; `None`: nobody's.
    config_home: Option<PathBuf>,
}

pub(super) struct Out {
    pub(super) code: Option<i32>,
    pub(super) stdout: Vec<u8>,
    pub(super) stderr: Vec<u8>,
    /// True iff stdout reached `cap + 1` bytes and git was killed.
    pub(super) capped: bool,
}

/// The commit id a git command printed, or `None` for anything else.
fn commit_id(out: &Out) -> Option<String> {
    let id = std::str::from_utf8(&out.stdout).ok()?.trim();
    let plain = id.len() >= 40 && id.bytes().all(|b| b.is_ascii_hexdigit());
    (out.code == Some(0) && plain).then(|| id.to_string())
}

impl Ctx {
    /// The git calls of one request in `root`; `None` without a git on
    /// `path_env`. The deadline of all of them starts here.
    pub(super) fn new(root: &Path, path_env: &OsStr) -> Option<Ctx> {
        Some(Ctx {
            git: find_git(path_env)?,
            root: root.to_path_buf(),
            path_env: path_env.to_os_string(),
            deadline: Instant::now() + GIT_TIMEOUT,
            config_home: None,
        })
    }

    /// The same git with the configuration of the user whose home is `home` and
    /// a deadline of its own, for the calls that write (`runner::own_copy`).
    pub(super) fn for_user(self, home: Option<&Path>, deadline: Instant) -> Ctx {
        Ctx {
            deadline,
            config_home: home.map(Path::to_path_buf),
            ..self
        }
    }

    /// Whether `root` is in a git work tree this user may read.
    pub(super) fn in_work_tree(&self) -> Result<bool, RunnerError> {
        let out = self.ask(&["rev-parse", "--is-inside-work-tree"])?;
        if out.code == Some(0) {
            return Ok(out.stdout.trim_ascii() == b"true");
        }
        let err = String::from_utf8_lossy(&out.stderr).to_lowercase();
        if err.contains("not a git repository") || err.contains("dubious ownership") {
            return Ok(false);
        }
        Err(RunnerError::Io("git rev-parse failed".to_string()))
    }

    /// The commit `rev` names. `rev` is always one of this module's own words.
    pub(super) fn commit_of(&self, rev: &str) -> Result<Option<String>, RunnerError> {
        let arg = format!("{rev}^{{commit}}");
        let out = self.ask(&["rev-parse", "--verify", "--quiet", &arg])?;
        Ok(commit_id(&out))
    }

    /// The default branch is what the remote calls its HEAD, else `main`,
    /// else `master`. `None`: none of them, no commit yet, or no common one.
    pub(super) fn branch_base(&self) -> Result<Option<BranchBase>, RunnerError> {
        let Some(head) = self.commit_of(HEAD)? else {
            return Ok(None);
        };
        const REMOTE_HEAD: &str = "refs/remotes/origin/HEAD";
        let mut found = None;
        for (rev, label) in [
            (REMOTE_HEAD, "origin/HEAD"),
            ("refs/heads/main", "main"),
            ("refs/heads/master", "master"),
        ] {
            if let Some(tip) = self.commit_of(rev)? {
                found = Some((rev, label, tip));
                break;
            }
        }
        let Some((rev, label, tip)) = found else {
            return Ok(None);
        };
        let Some(commit) = commit_id(&self.ask(&["merge-base", &head, &tip])?) else {
            return Ok(None);
        };
        let mut label = label.to_string();
        if rev == REMOTE_HEAD {
            let named = self.ask(&["symbolic-ref", "--quiet", REMOTE_HEAD])?;
            let named = String::from_utf8_lossy(&named.stdout);
            if let Some(name) = named.trim().strip_prefix("refs/remotes/") {
                label = name.to_string();
            }
        }
        Ok(Some(BranchBase {
            is_head: commit == head,
            commit,
            label,
        }))
    }

    /// Run a git command that takes no path and answers in a line.
    pub(super) fn ask(&self, args: &[&str]) -> Result<Out, RunnerError> {
        let mut argv = vec!["--no-pager", "-c", "core.fsmonitor=false"];
        argv.extend_from_slice(args);
        self.spawn(&argv, None, STDERR_CAP)
    }

    /// [`ask`](Self::ask) for an answer that is a list.
    pub(super) fn ask_list(&self, args: &[&str], cap: usize) -> Result<Out, RunnerError> {
        let mut argv = vec!["--no-pager", "-c", "core.fsmonitor=false"];
        argv.extend_from_slice(args);
        self.spawn(&argv, None, cap)
    }

    /// The commits `branch` (none: a detached HEAD) has of its own. Those of the
    /// default branch itself are the ones the remote's does not have; without a
    /// remote there is nothing to count them from. `None` for what cannot be told.
    ///
    /// A commit counts when no default branch has it, neither the remote's nor a
    /// local one: a copy made from a main folder that was not pushed yet has not
    /// written the commits it began with.
    pub(super) fn own_commits(&self, branch: Option<&str>) -> OwnCommits {
        let Ok(Some(base)) = self.branch_base() else {
            return OwnCommits::default();
        };
        let default = base.label.strip_prefix("origin/").unwrap_or(&base.label);
        let on_default = branch == Some(default);
        let locals: Vec<String> = if !on_default {
            ["main", "master", default]
                .into_iter()
                .filter(|name| Some(*name) != branch)
                .map(|name| format!("^refs/heads/{name}"))
                .collect()
        } else if base.label.starts_with("origin/") {
            Vec::new()
        } else {
            return OwnCommits {
                on_default,
                ..OwnCommits::default()
            };
        };
        let mut argv = vec![
            "rev-list",
            "--count",
            "--ignore-missing",
            HEAD,
            "^refs/remotes/origin/HEAD",
        ];
        argv.extend(locals.iter().map(String::as_str));
        argv.push("--");
        let count = self.count(&argv);
        OwnCommits {
            count,
            on_default,
            compare_with: branch
                .filter(|_| !on_default && count > Some(0))
                .and_then(|_| self.nearest(default)),
        }
    }

    /// The default branch `default` as a name to compare HEAD with: the local
    /// one or the remote's, whichever leaves fewer commits that are not of this
    /// branch. The local one when both leave the same.
    fn nearest(&self, default: &str) -> Option<String> {
        let ahead = |full: String| {
            let range = format!("{full}..HEAD");
            self.count(&["rev-list", "--count", &range, "--"])
        };
        [
            (default.to_string(), format!("refs/heads/{default}")),
            (
                format!("origin/{default}"),
                format!("refs/remotes/origin/{default}"),
            ),
        ]
        .into_iter()
        .filter_map(|(name, full)| Some((ahead(full)?, name)))
        .min_by_key(|(n, _)| *n)
        .map(|(_, name)| name)
    }

    /// The number a git command prints; `None` when it fails.
    fn count(&self, argv: &[&str]) -> Option<u32> {
        let out = self.ask(argv).ok().filter(|out| out.code == Some(0))?;
        std::str::from_utf8(&out.stdout).ok()?.trim().parse().ok()
    }

    /// Run `git -C <root> <args…> -- <rel>` under the deadline and cap.
    pub(super) fn run(&self, args: &[&str], rel: &str, cap: usize) -> Result<Out, RunnerError> {
        self.spawn(args, Some(rel), cap)
    }

    fn spawn(&self, args: &[&str], rel: Option<&str>, cap: usize) -> Result<Out, RunnerError> {
        let deadline = self.deadline;
        if Instant::now() >= deadline {
            return Err(RunnerError::Io("git timed out".to_string()));
        }
        let mut cmd = Command::new(&self.git);
        cmd.arg("-C").arg(&self.root);
        cmd.args(args);
        if let Some(rel) = rel {
            cmd.arg("--").arg(rel);
        }
        cmd.env_clear()
            .env("PATH", &self.path_env)
            .env("HOME", "/nonexistent")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(home) = &self.config_home {
            cmd.env("HOME", home)
                .env_remove("GIT_CONFIG_NOSYSTEM")
                .env_remove("GIT_CONFIG_GLOBAL");
            if let Some(config) = std::env::var_os("XDG_CONFIG_HOME") {
                cmd.env("XDG_CONFIG_HOME", config);
            }
        }
        {
            use std::os::unix::process::CommandExt;
            // Its own process group, so a kill reaches anything it spawned.
            cmd.process_group(0);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| RunnerError::Io(format!("could not run git: {e}")))?;
        let over = Arc::new(AtomicBool::new(false));
        let mut so = child.stdout.take().expect("piped stdout");
        let mut se = child.stderr.take().expect("piped stderr");
        let over_w = over.clone();
        let t_out = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 16 * 1024];
            loop {
                match so.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        if buf.len() > cap {
                            over_w.store(true, Ordering::SeqCst);
                            break;
                        }
                    }
                }
            }
            buf
        });
        let t_err = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                match se.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if buf.len() < STDERR_CAP {
                            buf.extend_from_slice(&chunk[..n]);
                        }
                    }
                }
            }
            buf
        });

        let mut timed_out = false;
        let status = loop {
            if over.load(Ordering::SeqCst) {
                kill_group(&mut child);
                break child.wait().ok();
            }
            match child.try_wait() {
                Ok(Some(s)) => break Some(s),
                Ok(None) => {}
                Err(_) => break None,
            }
            if Instant::now() >= deadline {
                timed_out = true;
                kill_group(&mut child);
                break child.wait().ok();
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        // The group is dead or exited, so both pipes reach EOF.
        let stdout = t_out.join().unwrap_or_default();
        let stderr = t_err.join().unwrap_or_default();
        if timed_out {
            return Err(RunnerError::Io("git timed out".to_string()));
        }
        Ok(Out {
            code: status.and_then(|s| s.code()),
            capped: stdout.len() > cap,
            stdout,
            stderr,
        })
    }
}

/// SIGKILL git's whole process group (it leads its own), then the child.
pub(super) fn kill_group(child: &mut Child) {
    // SAFETY: a plain signal to a process group this runner created.
    unsafe {
        libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
    }
    let _ = child.kill();
}
