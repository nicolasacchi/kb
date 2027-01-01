//! The runner's `fs_changes` op through the public `kb_term::runner::changes`
//! API on real temporary git repositories: both bases, every kind of change,
//! what is counted and not named, and the caps. Every file is synthetic.

#[path = "common/write_script.rs"]
mod write_script;
use write_script::write_script;

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use kb_term::runner::changes::{changed_in, fs_changes_in, FOLDER_FILES_MAX, MAX_FILES};
use kb_term::wire::{FsBase, FsChangeStatus, FsChangedFile, FsChangesData, FsChangesState};

fn real_path() -> OsString {
    std::env::var_os("PATH").expect("PATH")
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(["-c", "advice.detachedHead=false"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn write(root: &Path, path: &str, body: impl AsRef<[u8]>) {
    let p = root.join(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

struct Repo {
    _tmp: tempfile::TempDir,
    root: PathBuf,
}

/// A repository on `main` with one commit: `a.txt`, `gone.txt`, `sub/b.txt`
/// and `bin.dat`.
fn repo() -> Repo {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("repo");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    write(&root, "a.txt", "one\ntwo\nthree\n");
    write(&root, "gone.txt", "g\n");
    write(&root, "sub/b.txt", "bravo\n");
    write(&root, "bin.dat", [0u8, 1, 2, 0]);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "init"]);
    Repo { _tmp: tmp, root }
}

fn list(root: &Path, base: FsBase) -> FsChangesData {
    fs_changes_in(root, base, &real_path()).expect("a state, not an error")
}

fn state(root: &Path, base: FsBase) -> FsChangesState {
    list(root, base).state
}

fn head(root: &Path) -> FsChangesData {
    let d = list(root, FsBase::Head);
    assert_eq!(d.state, FsChangesState::Listed);
    d
}

fn paths(d: &FsChangesData) -> Vec<&str> {
    d.files.iter().map(|f| f.path.as_str()).collect()
}

fn file<'a>(d: &'a FsChangesData, path: &str) -> &'a FsChangedFile {
    d.files
        .iter()
        .find(|f| f.path == path)
        .unwrap_or_else(|| panic!("{path} is not in {:?}", paths(d)))
}

#[test]
fn every_kind_of_change_is_listed_with_its_lines() {
    let r = repo();
    assert_eq!(paths(&head(&r.root)), Vec::<&str>::new());
    write(&r.root, "a.txt", "one\nTWO\nthree\nfour\n");
    std::fs::remove_file(r.root.join("gone.txt")).unwrap();
    write(&r.root, "bin.dat", [9u8, 0, 9]);
    write(&r.root, "staged.txt", "s\n");
    git(&r.root, &["add", "staged.txt"]);
    write(&r.root, "it's \"new\".txt", "1\n2\n3");
    write(&r.root, ".gitignore", "*.log\n");
    write(&r.root, "noise.log", "ignored\n");
    let d = head(&r.root);
    assert_eq!(
        paths(&d),
        [
            ".gitignore",
            "a.txt",
            "bin.dat",
            "gone.txt",
            "it's \"new\".txt",
            "staged.txt"
        ]
    );
    let facts = |path: &str| {
        let f = file(&d, path);
        (f.status, f.added, f.removed, f.binary)
    };
    use FsChangeStatus::{Added, Deleted, Modified, Untracked};
    assert_eq!(facts("a.txt"), (Modified, Some(2), Some(1), false));
    assert_eq!(facts("gone.txt"), (Deleted, Some(0), Some(1), false));
    assert_eq!(facts("bin.dat"), (Modified, None, None, true));
    assert_eq!(facts("staged.txt"), (Added, Some(1), Some(0), false));
    assert_eq!(
        facts("it's \"new\".txt"),
        (Untracked, Some(3), Some(0), false)
    );
    assert_eq!((d.more, d.unnamed, d.truncated), (0, 0, false));
    assert_eq!(d.base_label.unwrap().len(), 7, "the short commit id");
}

#[test]
fn a_renamed_file_is_one_deleted_and_one_added() {
    let r = repo();
    git(&r.root, &["mv", "a.txt", "c.txt"]);
    let d = head(&r.root);
    assert_eq!(paths(&d), ["a.txt", "c.txt"]);
    assert_eq!(file(&d, "a.txt").status, FsChangeStatus::Deleted);
    assert_eq!(file(&d, "c.txt").status, FsChangeStatus::Added);
}

#[test]
fn the_branch_base_lists_what_is_committed_and_what_is_not() {
    let r = repo();
    git(&r.root, &["checkout", "-q", "-b", "work"]);
    // Uncommitted work alone gives the branch nothing of its own.
    write(&r.root, "a.txt", "one\n");
    let d = list(&r.root, FsBase::Branch);
    assert_eq!(d.state, FsChangesState::OnBase);
    assert_eq!(d.base_label.as_deref(), Some("main"));
    git(&r.root, &["commit", "-q", "-am", "first"]);
    write(&r.root, "sub/b.txt", "BRAVO\n");
    write(&r.root, "loose.txt", "l\n");
    let d = list(&r.root, FsBase::Branch);
    assert_eq!(d.state, FsChangesState::Listed);
    assert_eq!(paths(&d), ["a.txt", "loose.txt", "sub/b.txt"]);
    assert_eq!(paths(&head(&r.root)), ["loose.txt", "sub/b.txt"]);
    // What main got since is not the branch's.
    git(&r.root, &["stash", "-q", "-u"]);
    git(&r.root, &["checkout", "-q", "main"]);
    write(&r.root, "gone.txt", "main went on\n");
    git(&r.root, &["commit", "-q", "-am", "on main"]);
    git(&r.root, &["checkout", "-q", "work"]);
    assert_eq!(paths(&list(&r.root, FsBase::Branch)), ["a.txt"]);
}

#[test]
fn the_remotes_default_branch_comes_first_and_master_last() {
    const REMOTE_HEAD: &str = "refs/remotes/origin/HEAD";
    let r = repo();
    git(&r.root, &["update-ref", "refs/remotes/origin/dev", "HEAD"]);
    git(
        &r.root,
        &["symbolic-ref", REMOTE_HEAD, "refs/remotes/origin/dev"],
    );
    write(&r.root, "a.txt", "one\n");
    git(&r.root, &["commit", "-q", "-am", "not pushed"]);
    let d = list(&r.root, FsBase::Branch);
    assert_eq!(d.state, FsChangesState::Listed);
    assert_eq!(d.base_label.as_deref(), Some("origin/dev"));
    assert_eq!(paths(&d), ["a.txt"]);
    git(&r.root, &["symbolic-ref", "-d", REMOTE_HEAD]);
    git(&r.root, &["branch", "-q", "-M", "main", "master"]);
    let d = list(&r.root, FsBase::Branch);
    assert_eq!(d.state, FsChangesState::OnBase);
    assert_eq!(d.base_label.as_deref(), Some("master"));
}

#[test]
fn a_repository_without_a_default_branch_or_a_commit_has_no_branch_base() {
    let r = repo();
    git(&r.root, &["branch", "-q", "-M", "main", "trunk"]);
    assert_eq!(state(&r.root, FsBase::Branch), FsChangesState::NoBase);
    let tmp = tempfile::tempdir().unwrap();
    git(tmp.path(), &["init", "-q", "-b", "main"]);
    write(tmp.path(), "staged.txt", "s\n");
    write(tmp.path(), "loose.txt", "l\n");
    git(tmp.path(), &["add", "staged.txt"]);
    assert_eq!(state(tmp.path(), FsBase::Branch), FsChangesState::NoBase);
    let d = head(tmp.path());
    assert_eq!(paths(&d), ["loose.txt", "staged.txt"]);
    assert_eq!(file(&d, "staged.txt").status, FsChangeStatus::Added);
    assert_eq!(d.base_label, None);
}

#[test]
fn a_detached_head_is_compared_like_a_branch() {
    let r = repo();
    git(&r.root, &["checkout", "-q", "--detach"]);
    write(&r.root, "a.txt", "one\n");
    assert_eq!(paths(&head(&r.root)), ["a.txt"]);
    assert_eq!(state(&r.root, FsBase::Branch), FsChangesState::OnBase);
    git(&r.root, &["commit", "-q", "-am", "detached"]);
    let d = list(&r.root, FsBase::Branch);
    assert_eq!(d.state, FsChangesState::Listed);
    assert_eq!(paths(&d), ["a.txt"]);
}

#[test]
fn a_small_new_folder_is_listed_file_by_file_and_a_large_one_is_counted() {
    let r = repo();
    write(&r.root, "small/x/one.txt", "1\n");
    write(&r.root, "small/two.txt", "2\n");
    // Next to it in the order of the names, and not in it.
    write(&r.root, "small.txt", "s\n");
    for i in 0..=FOLDER_FILES_MAX {
        write(&r.root, &format!("large/f{i:03}.txt"), "x\n");
    }
    let d = head(&r.root);
    assert_eq!(
        paths(&d),
        ["large/", "small.txt", "small/two.txt", "small/x/one.txt"]
    );
    let large = file(&d, "large/");
    assert_eq!(large.status, FsChangeStatus::Untracked);
    assert_eq!(large.count, Some(FOLDER_FILES_MAX as u32 + 1));
    assert_eq!(large.added, None);
    assert_eq!(file(&d, "small/two.txt").count, None);
}

#[test]
fn a_folder_that_is_its_own_repository_is_one_entry_with_no_files() {
    let r = repo();
    let inner = r.root.join("inner");
    std::fs::create_dir(&inner).unwrap();
    git(&inner, &["init", "-q", "-b", "main"]);
    write(&inner, "x.txt", "x\n");
    git(&inner, &["add", "-A"]);
    git(&inner, &["commit", "-q", "-m", "x"]);
    let d = head(&r.root);
    assert_eq!(paths(&d), ["inner/"]);
    assert_eq!(file(&d, "inner/").count, Some(0));
}

#[test]
fn what_may_not_be_named_is_counted() {
    let r = repo();
    write(&r.root, "sec/server.pem", "k\n");
    git(&r.root, &["add", "-f", "sec/server.pem"]);
    git(&r.root, &["commit", "-q", "-m", "key"]);
    write(&r.root, "sec/server.pem", "changed\n");
    write(&r.root, ".env", "SECRET=1\n");
    write(&r.root, "fresh/.env.local", "SECRET=2\n");
    write(&r.root, "fresh/ok.txt", "ok\n");
    write(&r.root, "line\nbreak.txt", "x\n");
    let d = head(&r.root);
    assert_eq!(paths(&d), ["fresh/ok.txt"]);
    assert_eq!(d.unnamed, 4);
    let wire = serde_json::to_string(&d).unwrap();
    assert!(!wire.contains("env") && !wire.contains("pem"), "{wire}");
}

#[test]
fn only_the_launch_directory_is_listed() {
    let r = repo();
    write(&r.root, "a.txt", "changed outside\n");
    write(&r.root, "loose.txt", "outside\n");
    write(&r.root, "sub/b.txt", "BRAVO\n");
    write(&r.root, "sub/new.txt", "n\n");
    let d = head(&r.root.join("sub"));
    assert_eq!(paths(&d), ["b.txt", "new.txt"]);
    // A launch directory with nothing tracked in it is no folder of itself.
    write(&r.root, "fresh/one.txt", "1\n");
    assert_eq!(paths(&head(&r.root.join("fresh"))), ["one.txt"]);
}

#[test]
fn the_list_is_cut_at_its_cap_and_says_how_many_are_left() {
    let r = repo();
    for i in 0..MAX_FILES + 3 {
        // Next to a tracked file: no folder of new files folds them.
        write(&r.root, &format!("sub/n{i:04}.txt"), "x\n");
    }
    let d = head(&r.root);
    assert_eq!(d.files.len(), MAX_FILES);
    assert_eq!(d.more, 3);
    assert_eq!(d.files[0].path, "sub/n0000.txt");
}

#[test]
fn the_stamp_changes_when_a_file_is_written_again() {
    let r = repo();
    write(&r.root, "a.txt", "one\nTWO\nthree\n");
    let stamp = |d: &FsChangesData| file(d, "a.txt").stamp.clone();
    let first = stamp(&head(&r.root));
    assert_eq!(stamp(&head(&r.root)), first, "nothing was written");
    write(&r.root, "a.txt", "one\nTWO!\nthree\n");
    assert_ne!(stamp(&head(&r.root)), first);
}

/// For a terminal that is closed: a number and no name.
#[test]
fn the_changed_files_of_a_folder_are_counted() {
    let r = repo();
    let count = |cwd: &Path| changed_in(cwd).map(|d| d.files);
    assert_eq!(count(&r.root).unwrap(), Some(0));
    write(&r.root, "a.txt", "one\nTWO\nthree\n");
    std::fs::remove_file(r.root.join("gone.txt")).unwrap();
    write(&r.root, "new/1.txt", "1\n");
    write(&r.root, "new/2.txt", "2\n");
    assert_eq!(
        count(&r.root).unwrap(),
        Some(4),
        "each file of a new folder"
    );
    let tmp = tempfile::tempdir().unwrap();
    assert_eq!(count(tmp.path()).unwrap(), None, "in no repository");
    let err = count(&tmp.path().join("gone")).unwrap_err();
    assert_eq!(err.code(), "not-found");
    assert!(count(Path::new("not/absolute")).is_err());
}

#[test]
fn outside_a_repository_and_without_git_there_is_a_state() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "f.txt", "x\n");
    for base in [FsBase::Head, FsBase::Branch] {
        assert_eq!(state(tmp.path(), base), FsChangesState::NotARepo);
        let none = fs_changes_in(tmp.path(), base, &OsString::new()).unwrap();
        assert_eq!(none.state, FsChangesState::NoGit);
    }
    let gone = tmp.path().join("gone");
    let err = fs_changes_in(&gone, FsBase::Head, &real_path()).unwrap_err();
    assert_eq!(err.code(), "not-found");
}

#[test]
fn a_repository_config_naming_a_program_never_runs_it() {
    let r = repo();
    git(&r.root, &["checkout", "-q", "-b", "work"]);
    write(&r.root, "gone.txt", "on the branch\n");
    git(&r.root, &["commit", "-q", "-am", "work"]);
    let marker = r.root.parent().unwrap().join("ran");
    let script = r.root.parent().unwrap().join("hook.sh");
    write_script(
        &script,
        format!("#!/bin/sh\necho ran >> {}\nexit 0\n", marker.display()),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let cfg = r.root.join(".git/config");
    let mut text = std::fs::read_to_string(&cfg).unwrap();
    text.push_str(&format!(
        "[core]\n\tfsmonitor = {s}\n\tpager = {s}\n[diff]\n\texternal = {s}\n",
        s = script.display()
    ));
    std::fs::write(&cfg, text).unwrap();
    write(&r.root, "a.txt", "one\n");
    write(&r.root, "new/n.txt", "n\n");
    assert_eq!(paths(&head(&r.root)), ["a.txt", "new/n.txt"]);
    let _ = list(&r.root, FsBase::Branch);
    assert!(!marker.exists(), "a configured program must never be run");
}
