//! Sub-step (c) — reconcile, never replay. Two inputs feed one
//! `full_reconcile` call: the COMMITTED delta between two HEAD shas (a
//! `git diff --name-status` subprocess — fine per ADR-4's precedent that
//! blame/diff-shaped work shells out rather than reimplementing git's own
//! algorithms) and the UNCOMMITTED dirty check over whatever working-tree
//! paths the gate held while suspended (the racy-git stat-then-hash
//! protocol: trust a stat that differs from the last record, hash to be
//! sure when it doesn't — see `dirty_check`).
//!
//! # Why `run_git_diff` has no error enum at all
//!
//! This crate's other git-subprocess wrappers (`diff::DiffError`,
//! `checkout::CheckoutError`, `blame::BlameError`, `sessiondiff::
//! git_diff::DiffError` — see `diff.rs`'s module doc, "Why `DiffError`
//! isn't shared with its siblings", for why each of THOSE is its own
//! enum rather than one shared type) all surface a spawn/exit failure to an
//! HTTP caller who can retry or fix their input. [`run_git_diff`] has no
//! caller like that at all — it runs INSIDE the live-mirror watcher's own
//! background reconcile loop (`mirror::watcher`), off the request path
//! entirely, so a `git diff` failure here (a corrupt worktree, git itself
//! missing, ...) has no HTTP response to attach to. It deliberately
//! degrades instead: `tracing::warn!` plus an empty `(changed, removed)` —
//! the SAME "log and continue" posture `dirty_check` below takes for a
//! `fs::metadata` failure (treated as `removed`, not propagated). Giving
//! this fn a sixth error enum just to immediately discard every variant at
//! its one call site would add a type with no reader.

use crate::git::{user_git, EntryKind, GitRepo};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Per-repo cache the dirty check consults across reconciles — keyed by
/// repo-relative path. Not persisted across a daemon restart (a restart's
/// startup reconcile already re-derives everything from the committed tree
/// plus a fresh dirty pass, so an empty cache on boot is correct, just
/// slightly more conservative for the very first reconcile after a
/// restart).
#[derive(Debug, Default)]
pub struct DirtyCache {
    entries: HashMap<PathBuf, FileStamp>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp {
    mtime: Option<SystemTime>,
    len: u64,
    hash: Option<blake3::Hash>,
}

impl DirtyCache {
    pub fn new() -> Self {
        Self::default()
    }
}

/// The committed side of a reconcile: everything that changed between two
/// resolved HEADs, as git itself sees it — status-aware (`A`/`M`/`T`
/// bucket into `changed`, `D` buckets into `removed`).
///
/// `old = None` is the startup shape ("HEAD tree vs nothing = everything,
/// but expressed as the same call" — the implementation plan's own
/// wording): every blob path in `new`'s tree is reported as `changed`,
/// nothing `removed`. `old == Some(new)` (HEAD didn't actually move, e.g.
/// an aborted merge that returns to the exact starting commit) short-
/// circuits to empty — the dirty check is still run by the caller
/// regardless, since a held working-tree path can be dirty independent of
/// whether HEAD moved at all.
pub fn committed_delta(
    repo: &GitRepo,
    root: &Path,
    old: Option<gix::ObjectId>,
    new: gix::ObjectId,
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    match old {
        None => (recursive_tree_files(repo, &new.to_string()), Vec::new()),
        Some(old_id) if old_id == new => (Vec::new(), Vec::new()),
        Some(old_id) => run_git_diff(root, &old_id.to_string(), &new.to_string()),
    }
}

/// Every blob (file/symlink) path under `rev`'s tree, recursively. A
/// submodule entry is reported as its OWN leaf path and never descended
/// into (mirrors W1.3's `EntryKind::Submodule` "pinned sha, no
/// traversal" rule) — this is what satisfies "reconcile reports the
/// submodule path (as a path — no descent)" for both the startup-listing
/// shape here AND the `git diff`-based shape in `run_git_diff` (git's own
/// diff output already treats a gitlink change as one path line).
fn recursive_tree_files(repo: &GitRepo, rev: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk_tree(repo, rev, "", &mut out);
    out
}

fn walk_tree(repo: &GitRepo, rev: &str, prefix: &str, out: &mut Vec<PathBuf>) {
    let Ok(entries) = repo.list_tree(rev, prefix) else {
        return;
    };
    for entry in entries {
        let rel = if prefix.is_empty() {
            entry.name.clone()
        } else {
            format!("{prefix}/{}", entry.name)
        };
        match entry.kind {
            EntryKind::Dir => walk_tree(repo, rev, &rel, out),
            EntryKind::File | EntryKind::Symlink | EntryKind::Submodule => {
                out.push(PathBuf::from(rel));
            }
        }
    }
}

/// `git diff --name-status --no-renames old..new` in `root`, parsed into
/// (changed, removed). `--no-renames` keeps the status alphabet to
/// `A`/`M`/`T`/`D` (no `R`/`C` pairs to reassemble) — matches ADR-3's own
/// wording (`git diff --name-only old..new`); `--name-status` (not
/// `--name-only`) is the one addition, needed to separate `removed` from
/// `changed` since the sink's contract keeps them as two lists.
fn run_git_diff(root: &Path, old: &str, new: &str) -> (Vec<PathBuf>, Vec<PathBuf>) {
    // Names only, from two trees: no file is read.
    let output = user_git(root, ["diff", "--name-status", "--no-renames", old, new])
        .cheap()
        .output();
    let out = match output {
        Ok(o) => o,
        Err(e) => {
            tracing::warn!(root = %root.display(), old, new, error = %e, "reconcile: git diff spawn failed");
            return (Vec::new(), Vec::new());
        }
    };
    if !out.status.success() {
        tracing::warn!(
            root = %root.display(), old, new,
            stderr = %String::from_utf8_lossy(&out.stderr),
            "reconcile: git diff --name-status failed",
        );
        return (Vec::new(), Vec::new());
    }
    let mut changed = Vec::new();
    let mut removed = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut parts = line.splitn(2, '\t');
        let (Some(status), Some(path)) = (parts.next(), parts.next()) else {
            continue;
        };
        match status.chars().next() {
            Some('D') => removed.push(PathBuf::from(path)),
            Some(_) => changed.push(PathBuf::from(path)),
            None => {}
        }
    }
    (changed, removed)
}

/// Every file the working tree has or should have: the tracked ones, staged
/// or not, and the untracked ones git does not ignore. Without the files a
/// sparse checkout leaves out and without other checkouts inside the repo.
/// Empty when git fails, like [`run_git_diff`].
pub fn working_tree_files(root: &Path) -> Vec<PathBuf> {
    let args = [
        "ls-files",
        "-z",
        "-t",
        "--cached",
        "--others",
        "--exclude-standard",
    ];
    // Cheap so that the watcher never waits behind a review's diffs.
    let stdout = match user_git(root, args).cheap().output() {
        Ok(out) if out.status.success() => out.stdout,
        Ok(out) => {
            tracing::warn!(
                root = %root.display(),
                stderr = %String::from_utf8_lossy(&out.stderr),
                "reconcile: git ls-files failed",
            );
            return Vec::new();
        }
        Err(e) => {
            tracing::warn!(root = %root.display(), error = %e, "reconcile: git ls-files spawn failed");
            return Vec::new();
        }
    };
    let listed = String::from_utf8_lossy(&stdout);
    listed
        .split('\0')
        .filter_map(|entry| entry.split_once(' '))
        // `S` marks a file left out by a sparse checkout. A nested checkout
        // is listed as a directory, with a slash.
        .filter(|(tag, path)| *tag != "S" && !path.ends_with('/'))
        .map(|(_, path)| PathBuf::from(path))
        .collect()
}

/// How often [`ignored`] starts git again after a path it refused. When git
/// cannot work in the repo at all, it refuses every path.
const MAX_RESTARTS: usize = 8;

/// The ones of `paths` (relative to `root`) that git ignores by any of its
/// rules: nested `.gitignore` files, wildcards, negations, `info/exclude`. A
/// tracked file is never ignored. A path git gives no answer for is not in the
/// result: a file indexed for nothing goes at the next start, a file that is
/// missing does not come back.
///
/// `check-ignore` stops at the first path it refuses, one below a symbolic link
/// or inside another checkout. The paths after it are asked about again, so it
/// does not decide for them.
pub(crate) fn ignored(root: &Path, paths: &[&Path]) -> HashSet<PathBuf> {
    let mut found = HashSet::new();
    let mut rest = paths.to_vec();
    for _ in 0..=MAX_RESTARTS {
        if rest.is_empty() {
            break;
        }
        let answers = check_ignore(root, &rest);
        let answered = answers.iter().zip(&rest);
        found.extend(
            answered
                .filter(|(yes, _)| **yes)
                .map(|(_, p)| p.to_path_buf()),
        );
        let Some(refused) = rest.get(answers.len()).copied() else {
            break;
        };
        rest.drain(..=answers.len());
        if let Some(dir) = foreign_dir(root, refused) {
            rest.retain(|path| !path.starts_with(dir));
        }
    }
    found
}

/// The directory below which git refuses every path, given one it refused: the
/// outermost link or checkout above it, else its own directory.
fn foreign_dir<'a>(root: &Path, refused: &'a Path) -> Option<&'a Path> {
    let dirs = || {
        let above = refused.ancestors().skip(1);
        above.filter(|dir| !dir.as_os_str().is_empty())
    };
    let is_foreign = |dir: &&Path| {
        let dir = root.join(dir);
        dir.is_symlink() || dir.join(".git").exists()
    };
    dirs().filter(is_foreign).last().or_else(|| dirs().next())
}

/// Whether git ignores each of `paths`, in their order. Shorter than `paths`
/// when git stopped: the first one without an answer is the one it refused.
fn check_ignore(root: &Path, paths: &[&Path]) -> Vec<bool> {
    let mut input = Vec::new();
    for path in paths {
        input.extend_from_slice(path.to_string_lossy().as_bytes());
        input.push(0);
    }
    // With these flags git answers for every path, not only the ignored ones.
    let args = [
        "check-ignore",
        "-z",
        "--verbose",
        "--non-matching",
        "--stdin",
    ];
    let out = match user_git(root, args).cheap().stdin(input).output() {
        Ok(out) => out,
        Err(e) => {
            tracing::debug!(root = %root.display(), error = %e, "mirror watcher: git check-ignore failed");
            return vec![false; paths.len()];
        }
    };
    // 1 means that none is ignored.
    if !matches!(out.status.code(), Some(0 | 1)) {
        tracing::debug!(
            root = %root.display(),
            stderr = %String::from_utf8_lossy(&out.stderr),
            "mirror watcher: git check-ignore stopped",
        );
    }
    // Source, line, pattern and path. No pattern means that no rule matched,
    // and one with a `!` that the file is not ignored.
    let fields: Vec<&[u8]> = out.stdout.split(|b| *b == 0).collect();
    fields
        .chunks_exact(4)
        .map(|field| !field[2].is_empty() && !field[2].starts_with(b"!"))
        .collect()
}

/// The uncommitted side of a reconcile: the racy-git stat-then-hash
/// protocol over `held` (absolute paths, as delivered by `notify`,
/// relative to `root`). Paths already present in `already_changed`/
/// `already_removed` (the committed side) are skipped — a file that's part
/// of the just-applied commit shouldn't ALSO show up as an independent
/// "uncommitted dirty" entry.
///
/// Protocol: if the current `(mtime, len)` differs from the cache's last
/// record for this path, trust the stat — it's dirty, no hash needed
/// (cheap path, the common case). If the stat is UNCHANGED since the last
/// record, that's exactly racy-git's blind spot (a same-tick edit can
/// leave an identical mtime at second/sub-second granularity), so hash the
/// content and compare against the cached hash before deciding.
pub fn dirty_check(
    root: &Path,
    held: &[PathBuf],
    cache: &mut DirtyCache,
    already_changed: &[PathBuf],
    already_removed: &[PathBuf],
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let known: HashSet<&PathBuf> = already_changed.iter().chain(already_removed).collect();
    let mut changed = Vec::new();
    let mut removed = Vec::new();
    for abs in held {
        let Ok(rel) = abs.strip_prefix(root) else {
            continue;
        };
        let rel = rel.to_path_buf();
        if known.contains(&rel) {
            continue;
        }
        match std::fs::metadata(abs) {
            Ok(meta) => {
                let mtime = meta.modified().ok();
                let len = meta.len();
                let is_dirty = match cache.entries.get(&rel) {
                    Some(prev) if prev.mtime == mtime && prev.len == len => {
                        // Racy-git: stat alone can't be trusted here.
                        content_hash(abs) != prev.hash
                    }
                    _ => true,
                };
                let hash = content_hash(abs);
                cache
                    .entries
                    .insert(rel.clone(), FileStamp { mtime, len, hash });
                if is_dirty {
                    changed.push(rel);
                }
            }
            Err(_) if super::is_gone(abs) => {
                cache.entries.remove(&rel);
                removed.push(rel);
            }
            // Unreadable is not removed.
            Err(_) => {}
        }
    }
    (changed, removed)
}

fn content_hash(path: &Path) -> Option<blake3::Hash> {
    let mut hasher = blake3::Hasher::new();
    hasher.update_reader(std::fs::File::open(path).ok()?).ok()?;
    Some(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn init_repo(dir: &Path) {
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["config", "user.email", "t@example.com"]);
        git(dir, &["config", "user.name", "T"]);
    }

    #[test]
    fn run_git_diff_separates_changed_and_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        init_repo(dir);
        std::fs::write(dir.join("a.txt"), "a1").unwrap();
        std::fs::write(dir.join("b.txt"), "b1").unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", "c1"]);
        let old = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        let old_sha = String::from_utf8(old.stdout).unwrap().trim().to_string();

        std::fs::write(dir.join("a.txt"), "a2").unwrap();
        std::fs::remove_file(dir.join("b.txt")).unwrap();
        std::fs::write(dir.join("c.txt"), "c1").unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", "c2"]);
        let new = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        let new_sha = String::from_utf8(new.stdout).unwrap().trim().to_string();

        let (changed, removed) = run_git_diff(dir, &old_sha, &new_sha);
        assert_eq!(
            changed,
            vec![PathBuf::from("a.txt"), PathBuf::from("c.txt")]
        );
        assert_eq!(removed, vec![PathBuf::from("b.txt")]);
    }

    /// A repo that ignores `dist` below `site`, with a checkout in `embedded`
    /// that is in the index but not in `.gitmodules`.
    fn repo_with_an_undeclared_checkout() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        init_repo(root);
        std::fs::create_dir_all(root.join("site")).unwrap();
        std::fs::write(root.join("site/.gitignore"), "dist\n!keep\n").unwrap();
        let inner = root.join("embedded");
        std::fs::create_dir(&inner).unwrap();
        init_repo(&inner);
        git(&inner, &["commit", "-q", "--allow-empty", "-m", "c"]);
        git(root, &["add", "-A"]);
        git(root, &["commit", "-q", "-m", "c"]);
        tmp
    }

    fn ignored_in(root: &Path, paths: &[&str]) -> Vec<PathBuf> {
        let paths: Vec<&Path> = paths.iter().map(Path::new).collect();
        let mut found: Vec<PathBuf> = ignored(root, &paths).into_iter().collect();
        found.sort();
        found
    }

    #[test]
    fn a_path_git_refuses_does_not_decide_for_the_others() {
        let tmp = repo_with_an_undeclared_checkout();
        let paths = [
            "site/dist/a.js",
            "embedded/z.c",
            "site/keep",
            "site/dist/b.js",
        ];
        assert_eq!(
            ignored_in(tmp.path(), &paths),
            ["site/dist/a.js", "site/dist/b.js"].map(PathBuf::from)
        );
    }

    /// One start of git for all of a foreign checkout, whatever its size.
    #[test]
    fn a_whole_checkout_of_refused_paths_does_not_use_up_the_restarts() {
        let tmp = repo_with_an_undeclared_checkout();
        let mut paths: Vec<String> = (0..2 * MAX_RESTARTS)
            .map(|i| format!("embedded/d{i}/z.c"))
            .collect();
        paths.push("site/dist/b.js".to_string());
        let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
        assert_eq!(
            ignored_in(tmp.path(), &paths),
            [PathBuf::from("site/dist/b.js")]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_path_below_a_symbolic_link_does_not_decide_for_the_others() {
        let tmp = repo_with_an_undeclared_checkout();
        std::os::unix::fs::symlink("site", tmp.path().join("link")).unwrap();
        assert_eq!(
            ignored_in(tmp.path(), &["link/x.js", "site/dist/b.js"]),
            [PathBuf::from("site/dist/b.js")]
        );
    }

    #[test]
    fn nothing_is_ignored_where_git_does_not_work() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(ignored_in(tmp.path(), &["a.rs", "b/c.rs"]).is_empty());
    }

    #[test]
    fn dirty_check_trusts_a_changed_stat_without_hashing_first_time() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(dir.join("dirty.txt"), "v1").unwrap();
        let mut cache = DirtyCache::new();
        let held = vec![dir.join("dirty.txt")];
        let (changed, removed) = dirty_check(dir, &held, &mut cache, &[], &[]);
        assert_eq!(changed, vec![PathBuf::from("dirty.txt")]);
        assert!(removed.is_empty());
    }

    #[test]
    fn dirty_check_reports_removed_for_a_gone_path() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let held = vec![dir.join("gone.txt")];
        let mut cache = DirtyCache::new();
        let (changed, removed) = dirty_check(dir, &held, &mut cache, &[], &[]);
        assert!(changed.is_empty());
        assert_eq!(removed, vec![PathBuf::from("gone.txt")]);
    }

    /// For root, who can read it, the file is changed and not removed either.
    #[cfg(unix)]
    #[test]
    fn dirty_check_does_not_report_an_unreadable_path_as_removed() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let locked = tmp.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::write(locked.join("a.txt"), "v1").unwrap();
        let held = vec![locked.join("a.txt")];
        let mut cache = DirtyCache::new();

        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let (_, removed) = dirty_check(tmp.path(), &held, &mut cache, &[], &[]);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();

        assert!(removed.is_empty());
    }

    #[test]
    fn dirty_check_skips_paths_already_covered_by_the_committed_diff() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(dir.join("a.txt"), "v1").unwrap();
        let mut cache = DirtyCache::new();
        let held = vec![dir.join("a.txt")];
        let already_changed = vec![PathBuf::from("a.txt")];
        let (changed, removed) = dirty_check(dir, &held, &mut cache, &already_changed, &[]);
        assert!(changed.is_empty(), "already covered by the commit diff");
        assert!(removed.is_empty());
    }

    #[test]
    fn dirty_check_same_stat_same_content_is_not_dirty() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let path = dir.join("stable.txt");
        std::fs::write(&path, "same").unwrap();
        let mut cache = DirtyCache::new();
        let held = vec![path.clone()];

        // First pass seeds the cache (reports dirty — no prior record).
        let (changed1, _) = dirty_check(dir, &held, &mut cache, &[], &[]);
        assert_eq!(changed1, vec![PathBuf::from("stable.txt")]);

        // Second pass: nothing touched the file at all — must not report.
        let (changed2, removed2) = dirty_check(dir, &held, &mut cache, &[], &[]);
        assert!(
            changed2.is_empty(),
            "an unchanged file must not re-report as dirty"
        );
        assert!(removed2.is_empty());
    }

    #[test]
    fn committed_delta_none_lists_whole_tree_nothing_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        init_repo(dir);
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/b.txt"), "b").unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", "c1"]);

        let repo = GitRepo::open(dir).unwrap();
        let head = repo.resolve("HEAD").unwrap();
        let (changed, removed) = committed_delta(&repo, dir, None, head);
        let mut changed = changed;
        changed.sort();
        assert_eq!(
            changed,
            vec![PathBuf::from("a.txt"), PathBuf::from("sub/b.txt")]
        );
        assert!(removed.is_empty());
    }

    #[test]
    fn committed_delta_same_head_is_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        init_repo(dir);
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", "c1"]);
        let repo = GitRepo::open(dir).unwrap();
        let head = repo.resolve("HEAD").unwrap();
        let (changed, removed) = committed_delta(&repo, dir, Some(head), head);
        assert!(changed.is_empty());
        assert!(removed.is_empty());
    }
}
