//! A separate copy of a project, through the public `kb_term::runner::own_copy`
//! API on real temporary repositories. Every file is synthetic.

#[path = "common/write_script.rs"]
mod write_script;
use write_script::write_script;

use std::ffi::OsString;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use kb_term::runner::changes::{fs_changes, fs_changes_of};
use kb_term::runner::copies::fs_copies;
use kb_term::runner::own_copy::{make_on, plan_on, Ask, Host, OwnCopies, MAX_NAME};
use kb_term::wire::{CopyPlanState, FsBase, OwnCopyData, OwnCopyState, OwnCopyWhy};

const KEY: &str = "0f2ced58-12fa-4c1e";

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(["-c", "protocol.file.allow=always"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git runs");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {err}");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn write(root: &Path, path: &str, body: &str) {
    let p = root.join(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

fn script(path: &Path, body: &str) {
    write_script(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

struct World {
    _tmp: tempfile::TempDir,
    w: PathBuf,
    main: PathBuf,
    host: Host,
}

impl World {
    /// `garden` on `main` with one commit; `.env`, `node_modules` and the local
    /// notes are ignored.
    fn new() -> World {
        let tmp = tempfile::tempdir().unwrap();
        let w = tmp.path().canonicalize().unwrap();
        let main = w.join("garden");
        std::fs::create_dir_all(w.join("home")).unwrap();
        std::fs::create_dir_all(&main).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        write(&main, "a.txt", "one\n");
        write(&main, "site/app.ts", "app\n");
        write(
            &main,
            ".gitignore",
            ".env\nnode_modules/\nCLAUDE.local.md\n",
        );
        git(&main, &["add", "-A"]);
        git(&main, &["commit", "-q", "-m", "init"]);
        let host = Host {
            home: Some(w.join("home")),
            path_env: std::env::var_os("PATH").expect("PATH"),
            limit: Duration::from_secs(120),
            wait: Duration::from_secs(120),
        };
        World {
            _tmp: tmp,
            w,
            main,
            host,
        }
    }

    fn make(&self, name: &str) -> OwnCopyData {
        self.make_from(&self.main, Some(name))
    }

    fn make_from(&self, cwd: &Path, name: Option<&str>) -> OwnCopyData {
        make_on(&self.host, &ask(cwd, name), &mut |_| {})
    }

    fn copies(&self) -> PathBuf {
        self.w.join(".worktrees/garden")
    }

    /// The names in the folder of the copies, in order.
    fn made(&self) -> Vec<String> {
        let mut all: Vec<String> = std::fs::read_dir(self.copies())
            .into_iter()
            .flatten()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        all.sort();
        all
    }

    fn plan_state(&self, cwd: &Path) -> CopyPlanState {
        plan_on(&self.host, cwd.to_str().unwrap(), None)
            .unwrap()
            .state
    }

    /// A `git` that runs `before` and is then the real one.
    fn slow_git(&mut self, before: &str) {
        let real = std::env::split_paths(&self.host.path_env)
            .map(|d| d.join("git"))
            .find(|g| g.is_file())
            .unwrap();
        let bin = self.w.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let real = real.to_str().unwrap();
        script(&bin.join("git"), &format!("{before}\nexec {real} \"$@\""));
        let mut path = OsString::from(bin);
        path.push(":");
        path.push(&self.host.path_env);
        self.host.path_env = path;
    }
}

fn ask(cwd: &Path, name: Option<&str>) -> Ask {
    Ask {
        cwd: cwd.to_str().unwrap().to_string(),
        name: name.map(str::to_string),
    }
}

#[test]
fn a_copy_is_made_beside_the_project_on_a_new_branch_and_nothing_else_changes() {
    let r = World::new();
    write(&r.main, "a.txt", "changed and not committed\n");
    write(&r.main, "new.txt", "new\n");
    let before = git(&r.main, &["status", "--porcelain"]);
    let plan = plan_on(&r.host, r.main.to_str().unwrap(), Some("Login page")).unwrap();
    assert_eq!(plan.state, CopyPlanState::Ready);
    assert_eq!(plan.main.as_deref(), r.main.to_str());
    assert_eq!(plan.name.as_deref(), Some("login-page"));
    assert_eq!(plan.from.as_deref(), Some("main"));
    assert_eq!(plan.changed, Some(2));
    assert!(!r.w.join(".worktrees").exists(), "a plan makes nothing");

    let got = r.make("Login page");
    let folder = r.copies().join("login-page");
    let want = OwnCopyData {
        state: OwnCopyState::Made,
        folder: folder.to_str().map(str::to_string),
        cwd: folder.to_str().map(str::to_string),
        branch: Some("login-page".to_string()),
        from: Some("main".to_string()),
        local_notes: false,
        why: None,
    };
    assert_eq!(got, want);
    assert_eq!(
        std::fs::read_to_string(folder.join("a.txt")).unwrap(),
        "one\n"
    );
    assert!(!folder.join("new.txt").exists());
    assert_eq!(git(&folder, &["status", "--porcelain"]), "");
    assert_eq!(git(&folder, &["branch", "--show-current"]), "login-page");
    // The project is as it was, on its branch, with the changes in it.
    assert_eq!(git(&r.main, &["status", "--porcelain"]), before);
    assert_eq!(git(&r.main, &["branch", "--show-current"]), "main");
    let tips = ["main", "login-page"].map(|b| git(&r.main, &["rev-parse", b]));
    assert_eq!(tips[0], tips[1]);
    assert_eq!(fs_copies(&folder).unwrap().copies.len(), 2);
}

#[test]
fn without_a_name_it_is_called_after_the_day() {
    let r = World::new();
    let got = r.make_from(&r.main, None);
    let name = got.branch.unwrap();
    let day = name.strip_prefix("copy-").expect("copy-");
    assert!(day.len() == 5 && day.as_bytes()[2] == b'-', "{name}");
}

#[test]
fn a_taken_name_gets_the_next_free_one() {
    let r = World::new();
    std::fs::create_dir_all(r.copies().join("login")).unwrap();
    write(&r.copies(), "login/mine.txt", "keep\n");
    git(&r.main, &["branch", "login-2"]);
    git(&r.main, &["branch", "login-3/part"]);
    git(
        &r.main,
        &["update-ref", "refs/remotes/origin/login-4", "HEAD"],
    );
    git(&r.main, &["tag", "login-5"]);
    symlink("/nowhere", r.copies().join("login-6")).unwrap();
    // Deleted by hand, and git still counts it.
    let gone = r.copies().join("login-7");
    let args = ["worktree", "add", "-q", "--detach", gone.to_str().unwrap()];
    git(&r.main, &args);
    std::fs::remove_dir_all(&gone).unwrap();
    let at = r.main.to_str().unwrap();
    let plan = plan_on(&r.host, at, Some("login")).unwrap();
    assert_eq!(plan.name.as_deref(), Some("login-8"));
    assert_eq!(r.make("login").branch.as_deref(), Some("login-8"));
    assert_eq!(r.make("login").branch.as_deref(), Some("login-9"));
    let kept = std::fs::read_to_string(r.copies().join("login/mine.txt"));
    assert_eq!(kept.unwrap(), "keep\n");
}

#[test]
fn a_hostile_name_is_only_a_name() {
    let r = World::new();
    for name in [
        "--force",
        "../../outside",
        "$(touch pwned)",
        "a\nb",
        "-b main",
        "HEAD",
    ] {
        let got = r.make(name);
        assert_eq!(got.state, OwnCopyState::Made, "{name:?}");
        let folder = PathBuf::from(got.folder.unwrap());
        assert_eq!(folder.parent(), Some(&*r.copies()), "{name:?}");
    }
    let long = r.make(&"x".repeat(5_000)).branch.unwrap();
    assert_eq!(long.len(), MAX_NAME);
    let inside: Vec<_> = std::fs::read_dir(&r.w).unwrap().flatten().collect();
    assert_eq!(inside.len(), 3, "home, garden, .worktrees");
    assert_eq!(git(&r.main, &["status", "--porcelain"]), "");
}

#[test]
fn it_starts_where_it_was_asked_for_and_is_made_from_the_main_folder() {
    let r = World::new();
    let got = r.make_from(&r.main.join("site"), Some("one"));
    let site = r.copies().join("one/site");
    assert_eq!(got.cwd.as_deref(), site.to_str());
    // From a copy: its own commit does not come along.
    write(&site, "app.ts", "changed\n");
    git(&site, &["commit", "-q", "-am", "work"]);
    let got = r.make_from(&site, Some("two"));
    let two = r.copies().join("two");
    assert_eq!(got.cwd.as_deref(), two.join("site").to_str());
    assert_eq!(got.from.as_deref(), Some("main"));
    let app = std::fs::read_to_string(two.join("site/app.ts")).unwrap();
    assert_eq!(app, "app\n");
    // A folder no commit has is not in it.
    std::fs::create_dir_all(r.main.join("drafts")).unwrap();
    let got = r.make_from(&r.main.join("drafts"), Some("three"));
    assert_eq!(got.cwd, got.folder);
    // On no branch: from the commit it is on.
    git(&r.main, &["checkout", "-q", "--detach"]);
    let got = r.make("four");
    assert_eq!((got.state, got.from), (OwnCopyState::Made, None));
}

#[test]
fn only_the_local_notes_go_along_and_only_when_git_ignores_them() {
    let r = World::new();
    write(&r.main, "CLAUDE.local.md", "mine\n");
    let private = std::fs::Permissions::from_mode(0o600);
    std::fs::set_permissions(r.main.join("CLAUDE.local.md"), private).unwrap();
    write(&r.main, ".env", "SECRET=1\n");
    write(&r.main, "node_modules/x/index.js", "x\n");
    let got = r.make("one");
    let one = r.copies().join("one");
    assert!(got.local_notes);
    let notes = std::fs::read_to_string(one.join("CLAUDE.local.md"));
    assert_eq!(notes.unwrap(), "mine\n");
    let about = std::fs::metadata(one.join("CLAUDE.local.md")).unwrap();
    assert_eq!(about.permissions().mode() & 0o777, 0o600, "still private");
    assert!(!one.join(".env").exists() && !one.join("node_modules").exists());
    assert_eq!(git(&one, &["status", "--porcelain"]), "");

    // A link could lead to any file.
    std::fs::remove_file(r.main.join("CLAUDE.local.md")).unwrap();
    symlink(r.main.join(".env"), r.main.join("CLAUDE.local.md")).unwrap();
    assert!(!r.make("two").local_notes);
    assert!(!r.copies().join("two/CLAUDE.local.md").exists());

    // Not ignored: it is a changed file as any other.
    std::fs::remove_file(r.main.join("CLAUDE.local.md")).unwrap();
    write(&r.main, "CLAUDE.local.md", "mine\n");
    write(&r.main, ".gitignore", ".env\n");
    git(
        &r.main,
        &["commit", "-q", "-m", "ignore less", ".gitignore"],
    );
    assert!(!r.make("three").local_notes);
    assert!(!r.copies().join("three/CLAUDE.local.md").exists());

    // Ignored by the user's own list.
    write(
        &r.w,
        "home/.gitconfig",
        "[core]\n\texcludesFile = ~/.ignored\n",
    );
    write(&r.w, "home/.ignored", "CLAUDE.local.md\n");
    assert!(r.make("four").local_notes);
}

#[test]
fn no_hook_of_the_repository_runs() {
    let r = World::new();
    let mark = r.w.join("home/ran");
    let hooks = r.main.join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let touch = format!("touch {}", mark.to_str().unwrap());
    for hook in [
        "post-checkout",
        "post-index-change",
        "reference-transaction",
    ] {
        script(&hooks.join(hook), &touch);
        // The same from the configuration, which newer gits read hooks from.
        let named = |what: &str| format!("hook.by-config-{hook}.{what}");
        git(&r.main, &["config", &named("event"), hook]);
        git(&r.main, &["config", &named("command"), &touch]);
    }
    let _ = std::fs::remove_file(&mark);
    assert_eq!(r.make("one").state, OwnCopyState::Made);
    assert!(!mark.exists());
    // They do run for git itself: the hooks of this test are good ones.
    git(&r.main, &["branch", "by-hand"]);
    assert!(mark.exists());
}

#[test]
fn some_projects_have_no_copy() {
    let r = World::new();
    let empty = r.w.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    assert_eq!(r.plan_state(&empty), CopyPlanState::NotARepo);
    git(&empty, &["init", "-q", "-b", "main"]);
    assert_eq!(r.plan_state(&empty), CopyPlanState::NoCommit);

    git(&r.w, &["clone", "-q", "--bare", "garden", "bare.git"]);
    let bare = r.w.join("bare.git");
    assert_eq!(r.plan_state(&bare), CopyPlanState::NotARepo);
    let of_bare = r.w.join("of-bare");
    let args = ["worktree", "add", "-q", of_bare.to_str().unwrap()];
    git(&bare, &args);
    assert_eq!(r.plan_state(&of_bare), CopyPlanState::NoMain);

    let shed = r.w.join("shed");
    git(&r.w, &["clone", "-q", "garden", "shed"]);
    git(&shed, &["submodule", "--quiet", "add", "../garden", "sub"]);
    git(&shed, &["commit", "-q", "-m", "with another"]);
    assert_eq!(r.plan_state(&shed), CopyPlanState::Submodules);
    assert_eq!(r.plan_state(&shed.join("sub")), CopyPlanState::NoMain);

    for cwd in [&empty, &bare, &of_bare, &shed] {
        let got = r.make_from(cwd, Some("x"));
        assert_eq!(got.state, OwnCopyState::Failed);
        assert_eq!(got.why, Some(OwnCopyWhy::NotPossible));
        assert_eq!(got.folder, None);
    }
    assert!(!r.w.join(".worktrees").exists());
    let gone = r.w.join("gone");
    assert!(plan_on(&r.host, gone.to_str().unwrap(), None).is_err());
    let mut without = r.host.clone();
    without.path_env = OsString::new();
    let at = r.main.to_str().unwrap();
    let state = plan_on(&without, at, None).unwrap().state;
    assert_eq!(state, CopyPlanState::NoGit);
}

#[test]
fn a_link_or_a_file_where_the_copies_go_is_refused() {
    for level in [".worktrees", ".worktrees/garden"] {
        for link in [true, false] {
            let r = World::new();
            let at = r.w.join(level);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            let elsewhere = r.w.join("home/elsewhere");
            std::fs::create_dir_all(&elsewhere).unwrap();
            if link {
                symlink(&elsewhere, &at).unwrap();
            } else {
                std::fs::write(&at, "a file\n").unwrap();
            }
            let got = r.make("one");
            assert_eq!(got.why, Some(OwnCopyWhy::Blocked), "{level} {link}");
            assert_eq!(got.folder, None);
            assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none());
            assert_eq!(git(&r.main, &["branch", "--list", "one"]), "");
        }
    }
}

#[test]
fn what_was_half_made_is_named_and_left() {
    let mut r = World::new();
    r.slow_git("case \"$*\" in *read-tree*) sleep 60;; esac");
    r.host.limit = Duration::from_secs(10);
    let got = r.make("one");
    let folder = r.copies().join("one");
    assert_eq!(got.state, OwnCopyState::Failed);
    assert_eq!(got.why, Some(OwnCopyWhy::Slow));
    assert_eq!(got.folder.as_deref(), folder.to_str());
    assert_eq!((got.cwd, got.branch.as_deref()), (None, Some("one")));
    assert!(folder.join(".git").exists());
    assert_ne!(git(&r.main, &["branch", "--list", "one"]), "");
}

#[test]
fn a_git_that_fails_leaves_what_it_left() {
    let mut r = World::new();
    r.slow_git(
        "case \"$*\" in *'worktree add'*) echo 'No space left on device' >&2; exit 128;; esac",
    );
    let got = r.make("one");
    assert_eq!(got.why, Some(OwnCopyWhy::Full));
    assert_eq!(got.folder.as_deref(), r.copies().join("one").to_str());
}

#[tokio::test]
async fn one_key_is_one_copy() {
    let r = World::new();
    let records = r.w.join("home/records");
    let copies = OwnCopies::default();
    let once = || copies.answer_on(&r.host, records.clone(), KEY, ask(&r.main, Some("one")));
    let (a, b) = tokio::join!(once(), once());
    let a = a.unwrap();
    assert_eq!(a.state, OwnCopyState::Made);
    assert_eq!(a, b.unwrap());
    assert_eq!(a, once().await.unwrap());
    // Another runner, after a restart.
    let next = OwnCopies::default();
    let again = |name: &'static str| {
        next.answer_on(&r.host, records.clone(), KEY, ask(&r.main, Some(name)))
    };
    assert_eq!(a, again("one").await.unwrap());
    assert_eq!(r.made(), ["one"]);
    // A key does not become another copy.
    assert!(again("two").await.is_err());
    let bad = next.answer_on(&r.host, records.clone(), "../x/../../y", ask(&r.main, None));
    assert!(bad.await.is_err());
    assert_eq!(r.made(), ["one"]);
}

#[tokio::test]
async fn a_slow_copy_is_under_way_and_then_there() {
    let mut r = World::new();
    let go = r.w.join("home/go");
    let wait = format!(
        "while [ ! -e {} ]; do sleep 0.05; done",
        go.to_str().unwrap()
    );
    r.slow_git(&format!("case \"$*\" in *read-tree*) {wait};; esac"));
    let records = r.w.join("home/records");
    let copies = OwnCopies::default();
    let mut quick = r.host.clone();
    quick.wait = Duration::from_millis(50);
    let what = || ask(&r.main, Some("one"));
    let asked = copies.answer_on(&quick, records.clone(), KEY, what());
    assert_eq!(asked.await.unwrap().state, OwnCopyState::Making);
    let asked = copies.answer_on(&quick, records.clone(), KEY, what());
    assert_eq!(asked.await.unwrap().state, OwnCopyState::Making);
    std::fs::write(&go, "").unwrap();
    let asked = copies.answer_on(&r.host, records, KEY, what());
    assert_eq!(asked.await.unwrap().state, OwnCopyState::Made);
    assert_eq!(r.made(), ["one"]);
}

/// The record of a runner that was stopped while it made the copy.
#[tokio::test]
async fn a_runner_that_was_stopped_half_way_says_so_and_makes_no_second_one() {
    let r = World::new();
    let left = r.copies().join("one");
    std::fs::create_dir_all(&left).unwrap();
    let records = r.w.join("home/records");
    std::fs::create_dir_all(&records).unwrap();
    let record = serde_json::json!({
        "ask": {"cwd": r.main, "name": "one"},
        "data": {"state": "making", "folder": left, "branch": "one", "local_notes": false},
    });
    std::fs::write(records.join(format!("{KEY}.json")), record.to_string()).unwrap();
    let copies = OwnCopies::default();
    let got = copies.answer_on(&r.host, records, KEY, ask(&r.main, Some("one")));
    let got = got.await.unwrap();
    assert_eq!(got.state, OwnCopyState::Failed);
    assert_eq!(got.why, Some(OwnCopyWhy::Stopped));
    assert_eq!(got.folder.as_deref(), left.to_str());
    assert_eq!(r.made(), ["one"]);
}

#[test]
fn the_changes_of_a_copy_say_where_its_work_can_go() {
    let r = World::new();
    let one = PathBuf::from(r.make("one").folder.unwrap());
    let ways = |cwd: &Path| {
        let place = fs_changes(cwd, FsBase::Head).unwrap().place.unwrap();
        place.own_copy.map(|o| (o.main_branch, o.remote))
    };
    let main = Some("main".to_string());
    assert_eq!(ways(&one), Some((main.clone(), false)));
    assert_eq!(ways(&one.join("site")), Some((main.clone(), false)));
    let url = "https://example.invalid/garden.git";
    git(&r.main, &["remote", "add", "origin", url]);
    assert_eq!(ways(&one), Some((main, true)));
    git(&r.main, &["checkout", "-q", "--detach"]);
    assert_eq!(ways(&one), Some((None, true)));
    // Not for the main folder, a copy made by hand, or one seen from elsewhere.
    assert_eq!(ways(&r.main), None);
    let hand = r.w.join("by-hand");
    git(&r.main, &["worktree", "add", "-q", hand.to_str().unwrap()]);
    assert_eq!(ways(&hand), None);
    let listed = fs_copies(&r.main).unwrap().copies;
    let id = &listed.iter().find(|c| c.name == "one").unwrap().id;
    let seen = fs_changes_of(&r.main, Some(id), FsBase::Head).unwrap();
    assert_eq!(seen.place.unwrap().own_copy, None);
}
