//! Where a folder stands in git, through the public `kb_term::runner::place` API
//! on real temporary repositories.

use std::path::{Path, PathBuf};
use std::process::Command;

use kb_term::runner::place::place_of;
use kb_term::wire::PlaceData;

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git runs");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {err}");
}

/// A folder that can be compared with what git prints: `/tmp` may be a link.
fn tmp() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let real = tmp.path().canonicalize().unwrap();
    (tmp, real)
}

fn text(path: &Path) -> Option<String> {
    Some(path.to_str().unwrap().to_string())
}

fn place(main: &Path, root: &Path, copy: Option<&str>, branch: Option<&str>) -> PlaceData {
    PlaceData {
        main: text(main),
        root: text(root),
        copy: copy.map(str::to_string),
        branch: branch.map(str::to_string),
    }
}

#[test]
fn a_copy_names_its_main_folder_and_a_main_folder_is_no_copy() {
    let (_tmp, w) = tmp();
    let main = w.join("My_App");
    std::fs::create_dir_all(main.join("web")).unwrap();
    git(&main, &["init", "-q", "-b", "main"]);
    // Before the first commit it has a branch already.
    let own = place(&main, &main, None, Some("main"));
    assert_eq!(place_of(&main).unwrap(), own);
    git(&main, &["commit", "-q", "--allow-empty", "-m", "one"]);
    assert_eq!(place_of(&main.join("web")).unwrap(), own);

    let copy = w.join("copies/login page");
    git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "fix/login",
            copy.to_str().unwrap(),
        ],
    );
    std::fs::create_dir_all(copy.join("web")).unwrap();
    let want = place(&main, &copy, Some("login page"), Some("fix/login"));
    assert_eq!(place_of(&copy).unwrap(), want);
    assert_eq!(place_of(&copy.join("web")).unwrap(), want);

    git(&copy, &["checkout", "-q", "--detach"]);
    assert_eq!(place_of(&copy).unwrap().branch, None);
}

#[test]
fn a_folder_outside_git_is_an_answer_and_a_folder_that_is_gone_is_none() {
    let (_tmp, w) = tmp();
    assert_eq!(place_of(&w).unwrap(), PlaceData::default());
    assert!(place_of(&w.join("gone")).is_err());
    assert!(place_of(Path::new("relative")).is_err());
}

/// The copies of a bare repository have no main folder to be named after.
#[test]
fn a_folder_of_a_bare_repository_is_named_by_itself() {
    let (_tmp, w) = tmp();
    let (seed, bare, wt) = (w.join("seed"), w.join("app.git"), w.join("app-one"));
    std::fs::create_dir_all(&seed).unwrap();
    git(&seed, &["init", "-q", "-b", "main"]);
    git(&seed, &["commit", "-q", "--allow-empty", "-m", "one"]);
    git(&w, &["clone", "-q", "--bare", "seed", "app.git"]);
    git(
        &bare,
        &["worktree", "add", "-q", "-b", "one", wt.to_str().unwrap()],
    );
    assert_eq!(place_of(&wt).unwrap(), place(&wt, &wt, None, Some("one")));
    assert_eq!(place_of(&bare).unwrap(), PlaceData::default());
}
