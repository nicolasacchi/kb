//! The copies of a session's repository, through the public `kb_term::runner`
//! API on real temporary repositories: which are listed and in what order, what
//! is read in one of them, and what an id opens nothing for.

use std::path::{Path, PathBuf};
use std::process::Command;

use kb_term::runner::changes::{fs_changes, fs_changes_of};
use kb_term::runner::copies::fs_copies;
use kb_term::runner::diff::fs_diff_of;
use kb_term::wire::{FsBase, FsChangesData, FsChangesPlace, FsChangesState, FsCopy, FsDiffState};

/// `at`: the day a commit is made on, 1 to 9.
fn git_at(dir: &Path, at: u32, args: &[&str]) {
    let date = format!("2026-01-0{at}T00:00:00Z");
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .output()
        .expect("git runs");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {err}");
}

fn git(dir: &Path, args: &[&str]) {
    git_at(dir, 1, args);
}

fn write(root: &Path, path: &str, body: &str) {
    let p = root.join(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

struct World {
    _tmp: tempfile::TempDir,
    w: PathBuf,
    main: PathBuf,
}

impl World {
    /// A repository on `main` with one commit: `a.txt` and `sub/b.txt`.
    fn new() -> World {
        let tmp = tempfile::tempdir().unwrap();
        let w = tmp.path().canonicalize().unwrap();
        let main = w.join("garden");
        std::fs::create_dir_all(&main).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        write(&main, "a.txt", "one\n");
        write(&main, "sub/b.txt", "b\n");
        git(&main, &["add", "-A"]);
        git(&main, &["commit", "-q", "-m", "init"]);
        World { _tmp: tmp, w, main }
    }

    /// A copy on a new branch of its own name, with a commit of day `at`.
    fn copy(&self, name: &str, at: u32) -> PathBuf {
        let folder = self.w.join("copies").join(name);
        let path = folder.to_str().unwrap();
        git(&self.main, &["worktree", "add", "-q", "-b", name, path]);
        write(&folder, "a.txt", "changed in the copy\n");
        git_at(&folder, at, &["commit", "-q", "-am", "work"]);
        folder
    }
}

fn listed(cwd: &Path) -> Vec<FsCopy> {
    let data = fs_copies(cwd).unwrap();
    assert_eq!((data.state, data.more), (FsChangesState::Listed, 0));
    data.copies
}

fn names(copies: &[FsCopy]) -> Vec<&str> {
    copies.iter().map(|c| c.name.as_str()).collect()
}

fn id_of(cwd: &Path, name: &str) -> String {
    let all = listed(cwd);
    all.iter().find(|c| c.name == name).unwrap().id.clone()
}

fn paths(d: &FsChangesData) -> Vec<&str> {
    d.files.iter().map(|f| f.path.as_str()).collect()
}

fn place(d: FsChangesData) -> FsChangesPlace {
    d.place.expect("where it was read")
}

#[test]
fn the_newest_commit_comes_first_after_the_sessions_own_and_the_main_folder() {
    let r = World::new();
    r.copy("older", 2);
    let newest = r.copy("newest", 5);
    let mid = r.copy("mid", 3);
    // Touched last, and no reason to come first.
    write(&r.w.join("copies/older"), "a.txt", "not committed\n");
    let all = listed(&r.main);
    assert_eq!(names(&all), ["garden", "newest", "mid", "older"]);
    assert!(all[0].main && all[0].own);
    assert_eq!(all[1].branch.as_deref(), Some("newest"));
    assert_eq!(all[1].folder, newest.to_str().unwrap());
    assert!(all[1].committed_at > all[2].committed_at);

    let data = fs_copies(&mid.join("sub")).unwrap();
    assert_eq!(names(&data.copies), ["mid", "garden", "newest", "older"]);
    assert_eq!(data.sub.as_deref(), Some("sub"));
    assert!(data.copies[0].own && !data.copies[0].main && data.copies[1].main);
}

#[test]
fn a_copy_is_read_by_its_id_from_another_folder() {
    let r = World::new();
    let copy = r.copy("login", 2);
    write(&copy, "new.txt", "n\n");
    write(&copy, ".env", "never shown\n");
    let id = id_of(&r.main, "login");

    // The session's own folder is as it was.
    assert!(paths(&fs_changes(&r.main, FsBase::Head).unwrap()).is_empty());
    let head = fs_changes_of(&r.main, Some(&id), FsBase::Head).unwrap();
    assert_eq!((paths(&head), head.unnamed), (vec!["new.txt"], 1));
    let branch = fs_changes_of(&r.main, Some(&id), FsBase::Branch).unwrap();
    assert_eq!(paths(&branch), ["a.txt", "new.txt"]);
    let want = FsChangesPlace {
        folder: copy.to_str().unwrap().to_string(),
        name: "login".to_string(),
        main: false,
        branch: Some("login".to_string()),
        commits: Some(1),
        default_branch: false,
        compare_with: Some("main".to_string()),
        own_copy: None,
    };
    assert_eq!(place(head), want);
    assert_eq!(place(branch), want);
    // The same is said of it when the session started there.
    assert_eq!(place(fs_changes(&copy, FsBase::Head).unwrap()), want);

    let diff = |cwd: &Path, copy, path| fs_diff_of(cwd, copy, path, Some(FsBase::Branch));
    let said = diff(&r.main, Some(&id[..]), "a.txt").unwrap();
    assert!(said.diff.unwrap().contains("+changed in the copy"));
    assert_ne!(
        diff(&r.main, None, "a.txt").unwrap().state,
        FsDiffState::Diff
    );
    assert!(diff(&r.main, Some(&id[..]), ".env").is_err());
    assert!(diff(&r.main, Some(&id[..]), "../../garden/a.txt").is_err());

    // From the copy the main folder can be read, all of it.
    write(&r.main, "a.txt", "changed at home\n");
    let home = id_of(&copy.join("sub"), "garden");
    let d = fs_changes_of(&copy.join("sub"), Some(&home), FsBase::Head).unwrap();
    assert_eq!(paths(&d), ["a.txt"]);
    let at = place(d);
    assert!(at.main && at.default_branch);
    assert_eq!(at.commits, None, "no remote to count from");
}

#[test]
fn commits_the_main_folder_has_are_not_the_copys() {
    let r = World::new();
    // The remote is one commit behind the main folder.
    git(&r.main, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let head = "refs/remotes/origin/HEAD";
    git(&r.main, &["symbolic-ref", head, "refs/remotes/origin/main"]);
    write(&r.main, "a.txt", "not pushed\n");
    git(&r.main, &["commit", "-q", "-am", "at home"]);
    let copy = r.copy("login", 2);
    let at = |cwd: &Path| place(fs_changes(cwd, FsBase::Head).unwrap());
    let commits = |cwd: &Path| at(cwd).commits;
    // Work on the main branch itself is not "nothing": the remote lacks it.
    let home = at(&r.main);
    assert_eq!((home.commits, home.default_branch), (Some(1), true));
    assert_eq!(home.compare_with, None);
    assert_eq!(commits(&copy), Some(1));
    // Beside the remote's branch the commit of the main folder would show too.
    assert_eq!(at(&copy).compare_with.as_deref(), Some("main"));
    git(&copy, &["checkout", "-q", "--detach"]);
    assert_eq!(commits(&copy), Some(1), "on no branch");
    assert_eq!(at(&copy).compare_with, None, "nothing to name in a link");
    // Nothing to count from is not "none".
    let other = World::new();
    git(&other.main, &["branch", "-q", "-M", "main", "trunk"]);
    let at = place(fs_changes(&other.main, FsBase::Head).unwrap());
    assert_eq!((at.commits, at.default_branch), (None, false));
}

/// The default branch has the name the remote gives it, not only `main`.
#[test]
fn commits_of_a_local_default_branch_of_any_name_are_not_the_copys() {
    let r = World::new();
    git(&r.main, &["branch", "-q", "-M", "main", "develop"]);
    let theirs = "refs/remotes/origin/develop";
    git(&r.main, &["update-ref", theirs, "HEAD"]);
    git(
        &r.main,
        &["symbolic-ref", "refs/remotes/origin/HEAD", theirs],
    );
    let at = |cwd: &Path| place(fs_changes(cwd, FsBase::Head).unwrap());
    assert_eq!(at(&r.main).commits, Some(0));
    write(&r.main, "a.txt", "not pushed\n");
    git(&r.main, &["commit", "-q", "-am", "at home"]);
    let said = at(&r.copy("login", 2));
    assert_eq!(said.commits, Some(1));
    assert_eq!(said.compare_with.as_deref(), Some("develop"));
}

#[test]
fn a_branch_is_compared_with_the_remotes_when_the_local_main_is_behind() {
    let r = World::new();
    write(&r.main, "a.txt", "of somebody else\n");
    git(&r.main, &["commit", "-q", "-am", "newer"]);
    git(&r.main, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let head = "refs/remotes/origin/HEAD";
    git(&r.main, &["symbolic-ref", head, "refs/remotes/origin/main"]);
    let copy = r.copy("login", 2);
    git(&r.main, &["reset", "-q", "--hard", "HEAD~1"]);
    let at = |cwd: &Path| place(fs_changes(cwd, FsBase::Head).unwrap());
    let said = at(&copy);
    assert_eq!(said.commits, Some(1));
    assert_eq!(said.compare_with.as_deref(), Some("origin/main"));
    // A branch with nothing of its own, and the main one, have nothing to show.
    git(&copy, &["reset", "-q", "--hard", "HEAD~1"]);
    assert_eq!(at(&copy).compare_with, None);
    assert_eq!(at(&r.main).compare_with, None);
}

#[test]
fn an_id_opens_only_a_copy_that_is_there_and_of_this_repository() {
    let r = World::new();
    let copy = r.copy("login", 2);
    let gone = r.copy("gone", 3);
    let (id, gone_id) = (id_of(&r.main, "login"), id_of(&r.main, "gone"));
    let read = |cwd: &Path, id: &str| fs_changes_of(cwd, Some(id), FsBase::Head);

    std::fs::remove_dir_all(&gone).unwrap();
    assert_eq!(names(&listed(&r.main)), ["garden", "login"]);
    assert!(read(&r.main, &gone_id).is_err());

    // The id of a copy of another repository says nothing here.
    let other = World::new();
    assert!(read(&other.main, &id).is_err());
    assert!(read(&other.main, copy.to_str().unwrap()).is_err());

    // Git's own list can be written to: a line that names the folder of
    // another repository does not open it.
    write(&other.main, "secret.txt", "s\n");
    let admin = r.main.join(".git/worktrees/login/gitdir");
    let there = other.main.join(".git");
    std::fs::write(&admin, format!("{}\n", there.display())).unwrap();
    let planted: Vec<FsCopy> = listed(&r.main);
    let planted = planted.iter().find(|c| !c.main).expect("git lists it");
    assert_eq!(planted.folder, other.main.to_str().unwrap());
    assert!(read(&r.main, &planted.id).is_err());
}

#[test]
fn a_folder_outside_git_has_no_copies() {
    let tmp = tempfile::tempdir().unwrap();
    let data = fs_copies(tmp.path()).unwrap();
    assert_eq!(data.state, FsChangesState::NotARepo);
    assert!(data.copies.is_empty());
    assert!(fs_copies(&tmp.path().join("gone")).is_err());
}
