//! The runner's `make_folder` op through the public `kb_term::runner::folder`
//! API, on real temporary folders. Every name is synthetic.

#[path = "common/write_script.rs"]
mod write_script;
use write_script::write_script;

use std::ffi::OsString;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kb_term::runner::folder::{make_folder_on, plain_name, Host, MAX_NAME_BYTES};
use kb_term::wire::{FolderData, FolderGit};

struct Rig {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    path_env: OsString,
    git_timeout: Duration,
}

fn rig() -> Rig {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap().join("home");
    std::fs::create_dir_all(home.join("work")).unwrap();
    Rig {
        _tmp: tmp,
        home,
        path_env: std::env::var_os("PATH").expect("PATH"),
        git_timeout: Duration::from_secs(60),
    }
}

impl Rig {
    fn make(&self, parent: &str, name: &str, git: bool) -> Result<FolderData, String> {
        let host = Host {
            home: Some(&self.home),
            path_env: &self.path_env,
            git_timeout: self.git_timeout,
        };
        make_folder_on(&host, parent, name, git).map_err(|e| {
            let said = e.message();
            let home = self.home.to_str().unwrap();
            assert!(!said.contains(home) && !said.contains(name), "{said}");
            e.code().to_string()
        })
    }

    fn work(&self) -> String {
        self.home.join("work").to_str().unwrap().to_string()
    }

    /// A program called `git` that runs `script`, instead of the real one.
    fn fake_git(&mut self, script: &str) {
        let bin = self.home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        write_script(bin.join("git"), format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(bin.join("git"), std::fs::Permissions::from_mode(0o755)).unwrap();
        self.path_env = bin.into_os_string();
    }
}

fn is_empty(folder: &Path) -> bool {
    std::fs::read_dir(folder).unwrap().next().is_none()
}

#[test]
fn one_folder_is_made_where_it_was_asked_for() {
    let r = rig();
    let work = r.work();
    let want = |name: &str| FolderData {
        path: format!("{work}/{name}"),
        created: true,
        git: FolderGit::Off,
    };
    for (parent, name) in [
        (work.clone(), "one"),
        (format!("{work}/"), "two"),
        ("~/work".to_string(), "three"),
        ("~/work/".to_string(), "caf\u{e9} notes"),
    ] {
        assert_eq!(r.make(&parent, name, false), Ok(want(name)));
        assert!(is_empty(&Path::new(&work).join(name)));
    }
    let at_home = r.make("~", "four", false).unwrap();
    assert_eq!(Path::new(&at_home.path), r.home.join("four"));
}

#[test]
fn an_empty_repository_without_a_commit_or_a_remote() {
    let r = rig();
    let made = r.make("~/work", "garden", true).unwrap();
    assert_eq!((made.created, made.git), (true, FolderGit::Made));
    let folder = Path::new(&made.path);
    assert!(folder.join(".git/HEAD").is_file());
    assert_eq!(std::fs::read_dir(folder).unwrap().count(), 1);
    let refs = std::fs::read_dir(folder.join(".git/refs/heads")).unwrap();
    assert_eq!(refs.count(), 0, "no commit");
    let config = std::fs::read_to_string(folder.join(".git/config")).unwrap();
    assert!(!config.contains("remote"), "{config}");
}

#[test]
fn a_folder_that_is_there_is_an_answer_and_nothing_in_it_changes() {
    let r = rig();
    let first = r.make("~/work", "garden", false).unwrap();
    let note = Path::new(&first.path).join("note.txt");
    std::fs::write(&note, "mine").unwrap();
    // The same request twice, and one that asks for more.
    for git in [false, true] {
        let again = r.make("~/work", "garden", git).unwrap();
        let want = (first.path.as_str(), false, FolderGit::Off);
        assert_eq!((again.path.as_str(), again.created, again.git), want);
        assert_eq!(std::fs::read_to_string(&note).unwrap(), "mine");
        assert!(!Path::new(&first.path).join(".git").exists());
    }
}

#[test]
fn what_is_no_folder_is_refused_and_left_alone() {
    let r = rig();
    let work = PathBuf::from(r.work());
    std::fs::write(work.join("file"), "mine").unwrap();
    std::fs::create_dir(work.join("real")).unwrap();
    symlink(work.join("real"), work.join("link")).unwrap();
    symlink(work.join("nowhere"), work.join("broken")).unwrap();
    for name in ["file", "link", "broken"] {
        assert_eq!(
            r.make("~/work", name, true),
            Err("not-a-file".into()),
            "{name}"
        );
    }
    assert_eq!(std::fs::read_to_string(work.join("file")).unwrap(), "mine");
    assert!(is_empty(&work.join("real")));
    assert!(!work.join("nowhere").exists());
}

#[test]
fn only_one_level_and_only_in_a_folder_that_is_there() {
    let r = rig();
    let work = PathBuf::from(r.work());
    std::fs::write(work.join("file"), "x").unwrap();
    std::fs::create_dir(work.join("real")).unwrap();
    symlink(work.join("real"), work.join("link")).unwrap();
    for dir in [".git", ".ssh/deep"] {
        std::fs::create_dir_all(work.join(dir)).unwrap();
    }
    for (parent, code) in [
        ("~/work/missing", "not-found"),
        ("~/work/missing/deeper", "not-found"),
        ("~/work/file", "not-found"),
        ("~/work/file/deeper", "not-found"),
        ("~/work/link", "bad-request"),
        ("~/work/link/", "bad-request"),
        ("~/work/../work", "bad-request"),
        ("~/work/./real", "bad-request"),
        ("work", "bad-request"),
        ("", "bad-request"),
        ("~other/work", "bad-request"),
        ("~/work\n", "bad-request"),
        ("~/work/.git", "denied"),
        ("~/work/.ssh/deep", "denied"),
    ] {
        assert_eq!(r.make(parent, "new", true), Err(code.into()), "{parent:?}");
    }
    assert!(!work.join("missing").exists());
    assert!(is_empty(&work.join("real")));
    assert!(is_empty(&work.join(".git")));
}

#[test]
fn a_name_is_one_plain_name() {
    for good in [
        "a",
        "my-garden",
        "My Garden",
        "v1.2_b",
        "caf\u{e9}",
        "\u{5ead}",
    ] {
        assert!(plain_name(good), "{good}");
    }
    let long = "a".repeat(MAX_NAME_BYTES);
    assert!(plain_name(&long));
    let longer = format!("{long}a");
    for bad in [
        "", " ", ".", "..", ".git", "-rf", "a/b", "/a", "../a", "a\nb", "a\0b", " a", "a ", &longer,
    ] {
        assert!(!plain_name(bad), "{bad:?}");
    }
    let r = rig();
    assert_eq!(r.make("~/work", "../out", true), Err("bad-request".into()));
    assert!(!r.home.join("out").exists());
}

#[test]
fn a_git_that_fails_or_is_not_there_leaves_the_folder_and_says_so() {
    let mut r = rig();
    r.path_env = OsString::new();
    let made = r.make("~/work", "without", true).unwrap();
    assert_eq!((made.created, made.git), (true, FolderGit::Failed));
    assert!(Path::new(&made.path).is_dir());
    r.fake_git("exit 1");
    let made = r.make("~/work", "failing", true).unwrap();
    assert_eq!((made.created, made.git), (true, FolderGit::Failed));
    assert!(Path::new(&made.path).is_dir());
}

#[test]
fn git_has_a_time_limit() {
    let mut r = rig();
    r.git_timeout = Duration::from_millis(300);
    r.fake_git("while :; do :; done");
    let since = Instant::now();
    let made = r.make("~/work", "slow", true).unwrap();
    assert_eq!((made.created, made.git), (true, FolderGit::Failed));
    assert!(since.elapsed() < Duration::from_secs(30));
}

#[test]
fn git_gets_an_argv_and_nothing_of_the_runners_own_environment() {
    let mut r = rig();
    let out = r.home.join("asked");
    r.fake_git(&format!(
        "{{ for a in \"$@\"; do echo \"$a\"; done; echo \"dir=$GIT_DIR home=$HOME\"; }} > '{}'",
        out.display()
    ));
    let made = r.make("~/work", "$(touch x); y", true).unwrap();
    assert_eq!(made.git, FolderGit::Made);
    let asked = std::fs::read_to_string(&out).unwrap();
    let want = format!(
        "-C\n{}\ninit\n--quiet\ndir= home={}\n",
        made.path,
        r.home.display()
    );
    assert_eq!(asked, want);
}
