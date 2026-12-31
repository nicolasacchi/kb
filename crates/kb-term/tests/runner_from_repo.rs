//! A project from a repository, through the public `kb_term::runner::from_repo` API.
//! The repositories are real ones the test makes; an `ssh` of its own answers for the
//! server with `git upload-pack`, so git speaks ssh and no network is asked. Its `gh`
//! is a script too: nobody's login is read. Every file is synthetic.

#[path = "common/write_script.rs"]
mod write_script;
use write_script::write_script;

use std::ffi::OsString;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kb_term::runner::from_repo::{look_on, my_repos_on, Ask, Clones, Host, Then, LIMITS};
use kb_term::wire::{
    CloneAct, CloneActData, CloneData, CloneLookState, CloneState, CloneStep, CloneWhy,
    MyReposState,
};

const KEY: &str = "0f2ced58-12fa-4c1e";
const NEXT: &str = "0f2ced58-12fa-9999";
const SITE: &str = "git@example.invalid:garden/site.git";

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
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

/// The server: the last argument is what git wants run there. Its repositories are
/// in `$HOME/../server`, for the cleared environment has no other word of the test.
const SSH: &str = r#"cd "$HOME/../server" || exit 1
for last; do :; done
eval "set -- $last"
[ "$1" = git-upload-pack ] || exit 1
[ -d "$2" ] || { echo "ERROR: Repository not found." >&2; exit 1; }
exec git upload-pack "$2""#;

struct World {
    _tmp: tempfile::TempDir,
    w: PathBuf,
    host: Host,
    clones: Arc<Clones>,
}

impl World {
    /// `garden/site.git` with two commits on `main`, a branch `fix/login` and a pull
    /// request 7; `work` is the folder of the projects.
    fn new() -> World {
        let tmp = tempfile::tempdir().unwrap();
        let w = tmp.path().canonicalize().unwrap();
        let site = w.join("server/garden/site.git");
        for dir in ["home", "work", "bin", "server/garden/site.git"] {
            std::fs::create_dir_all(w.join(dir)).unwrap();
        }
        git(&site, &["init", "-q", "-b", "main"]);
        write(&site, "a.txt", "one\n");
        git(&site, &["add", "-A"]);
        git(&site, &["commit", "-q", "-m", "first"]);
        write(&site, "a.txt", "two\n");
        git(&site, &["commit", "-q", "-a", "-m", "second"]);
        git(&site, &["checkout", "-q", "-b", "fix/login"]);
        write(&site, "login.txt", "login\n");
        git(&site, &["add", "-A"]);
        git(&site, &["commit", "-q", "-m", "login"]);
        git(&site, &["update-ref", "refs/pull/7/head", "HEAD"]);
        git(&site, &["checkout", "-q", "main"]);
        script(&w.join("bin/ssh"), SSH);
        let mut path_env = OsString::from(w.join("bin"));
        path_env.push(":");
        path_env.push(std::env::var_os("PATH").expect("PATH"));
        let mut limits = LIMITS;
        limits.free = 0;
        let host = Host {
            home: Some(w.join("home")),
            path_env,
            login: vec![("HOME".into(), w.join("home").into())],
            limits,
            wait: Duration::from_secs(60),
        };
        // A `gh` of the machine is not asked.
        script(&w.join("bin/gh"), "exit 4");
        World {
            _tmp: tmp,
            w,
            host,
            clones: Arc::default(),
        }
    }

    fn work(&self) -> PathBuf {
        self.w.join("work")
    }

    fn dir(&self) -> PathBuf {
        self.w.join("run/clones")
    }

    fn ask(&self, address: &str, name: &str) -> Ask {
        Ask {
            address: address.to_string(),
            parent: self.work().to_str().unwrap().to_string(),
            name: name.to_string(),
            latest: false,
            modules: false,
        }
    }

    async fn make(&self, key: &str, ask: Ask) -> CloneData {
        let made = self
            .clones
            .make_on(&self.host, self.dir(), key, ask, then());
        made.await.unwrap()
    }

    async fn act(&self, key: &str, act: CloneAct) -> CloneActData {
        let done = self.clones.act_on(&self.host, self.dir(), key, act);
        done.await.unwrap()
    }

    fn row(&self, key: &str) -> CloneData {
        let all = self.clones.list(&self.dir()).clones;
        all.into_iter().find(|c| c.key == key).expect("listed")
    }

    /// The names in the folder of the projects, in order.
    fn there(&self) -> Vec<String> {
        let mut all: Vec<String> = std::fs::read_dir(self.work())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        all.sort();
        all
    }

    /// The server takes its time before it answers.
    fn slow_server(&mut self) {
        script(
            &self.w.join("bin/ssh"),
            &format!("touch \"$HOME/asked\"\nsleep 60\n{SSH}"),
        );
        self.host.wait = Duration::ZERO;
    }

    fn server_was_asked(&self) {
        let until = Instant::now() + Duration::from_secs(30);
        while !self.w.join("home/asked").exists() {
            assert!(Instant::now() < until, "git never asked the server");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn then() -> Then {
    Then {
        harness: "claude".to_string(),
        launch: r#"{"harness":"claude"}"#.to_string(),
        message: Some("Read the README.".to_string()),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repository_becomes_a_project() {
    let w = World::new();
    let row = w.make(KEY, w.ask(SITE, "site")).await;
    let site = w.work().join("site");
    assert_eq!(row.state, CloneState::Made, "{row:?}");
    assert_eq!(row.folder.as_deref(), site.to_str());
    assert_eq!(row.label, "example.invalid/garden/site");
    assert!(row.waits && row.message);
    assert_eq!(
        std::fs::read_to_string(site.join("a.txt")).unwrap(),
        "two\n"
    );
    assert_eq!(git(&site, &["rev-list", "--count", "HEAD"]), "2");
    assert_eq!(git(&site, &["remote", "get-url", "origin"]), SITE);
    // Nothing of the way there is left beside it.
    assert_eq!(w.there(), ["site"]);
    let record = w.dir().join(format!("{KEY}.json"));
    let mode = std::fs::metadata(record).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_press_twice_is_one_clone_and_another_one_gets_the_next_name() {
    let w = World::new();
    let ask = w.ask(SITE, "site");
    let (one, two) = tokio::join!(w.make(KEY, ask.clone()), w.make(KEY, ask.clone()));
    assert_eq!(one.folder, two.folder);
    assert_eq!(w.there(), ["site"]);
    let other = w.ask(SITE, "other");
    let made = w.clones.make_on(&w.host, w.dir(), KEY, other, then()).await;
    assert!(made.is_err());

    let looked = look_on(&w.host, SITE, &ask.parent, None).unwrap();
    assert_eq!(looked.state, CloneLookState::Ready);
    assert_eq!(looked.taken.as_deref(), Some("site"));
    assert_eq!(looked.name.as_deref(), Some("site-2"));
    assert_eq!(looked.there, one.folder);
    let row = w.make(NEXT, ask).await;
    assert!(row.folder.unwrap().ends_with("/site-2"));
    assert_eq!(w.there(), ["site", "site-2"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_of_something_else_is_not_offered_and_not_touched() {
    let w = World::new();
    write(&w.work(), "site/mine.txt", "mine\n");
    let parent = w.work().to_str().unwrap().to_string();
    let looked = look_on(&w.host, SITE, &parent, Some("site")).unwrap();
    assert_eq!(
        (looked.taken.as_deref(), looked.there),
        (Some("site"), None)
    );
    let row = w.make(KEY, w.ask(SITE, "site")).await;
    assert!(row.folder.unwrap().ends_with("/site-2"));
    let kept = std::fs::read_to_string(w.work().join("site/mine.txt")).unwrap();
    assert_eq!(kept, "mine\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_branch_and_a_pull_request_of_an_address_are_what_is_there() {
    // Only a page of a web address names them, so https is led to the test's server.
    let w = World::new();
    let config = "[url \"git@example.invalid:\"]\n\tinsteadOf = https://example.invalid/\n";
    write(&w.w, "home/.gitconfig", config);
    let page = |rest: &str| format!("https://example.invalid/garden/site.git/{rest}");

    let row = w.make(KEY, w.ask(&page("tree/fix/login/docs"), "a")).await;
    assert_eq!(row.branch.as_deref(), Some("fix/login"), "{row:?}");
    assert!(w.work().join("a/login.txt").is_file());

    let mut ask = w.ask(&page("pull/7/files"), "b");
    ask.latest = true;
    let row = w.make(NEXT, ask).await;
    assert_eq!(row.branch.as_deref(), Some("pr-7"), "{row:?}");
    let b = w.work().join("b");
    assert_eq!(git(&b, &["symbolic-ref", "--short", "HEAD"]), "pr-7");
    assert!(b.join("login.txt").is_file());

    let gone = w.ask(&page("tree/gone"), "c");
    let row = w.make("0f2ced58-0003", gone).await;
    assert_eq!(row.why, Some(CloneWhy::NoBranch));
    assert_eq!(w.there(), ["a", "b"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_latest_version_has_one_commit() {
    let w = World::new();
    let mut ask = w.ask(SITE, "site");
    ask.latest = true;
    let row = w.make(KEY, ask).await;
    assert_eq!(row.state, CloneState::Made, "{row:?}");
    let count = git(&w.work().join("site"), &["rev-list", "--count", "HEAD"]);
    assert_eq!(count, "1");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failure_has_a_reason_and_leaves_nothing() {
    let w = World::new();
    let nowhere = "git@example.invalid:garden/nowhere.git";
    let row = w.make(KEY, w.ask(nowhere, "nowhere")).await;
    assert_eq!(row.state, CloneState::Failed);
    assert_eq!(row.why, Some(CloneWhy::NotFound));
    assert_eq!((row.folder, row.left, row.waits), (None, None, false));
    assert!(w.there().is_empty());

    let no_key = "echo 'git@example.invalid: Permission denied (publickey).' >&2; exit 255";
    script(&w.w.join("bin/ssh"), no_key);
    let again = CloneAct::Again {
        new_key: NEXT.to_string(),
        latest: false,
    };
    w.act(KEY, again).await;
    let until = Instant::now() + Duration::from_secs(60);
    while w.row(NEXT).state == CloneState::Making {
        assert!(Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(w.row(NEXT).why, Some(CloneWhy::NoKey));
    assert!(w.there().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_ends_it_and_clears_away_only_what_it_made() {
    let mut w = World::new();
    w.slow_server();
    write(&w.work(), "mine/notes.txt", "mine\n");
    let row = w.make(KEY, w.ask(SITE, "site")).await;
    assert_eq!(row.state, CloneState::Making);
    w.server_was_asked();
    assert_eq!(w.row(KEY).step, Some(CloneStep::Asking));
    // Somebody puts a file in the folder that has the name.
    write(&w.work(), "site/new.txt", "new\n");
    let row = w.act(KEY, CloneAct::Stop {}).await.row;
    assert_eq!(
        (row.state, row.why),
        (CloneState::Failed, Some(CloneWhy::Stopped))
    );
    assert!(!row.waits);
    assert_eq!(w.there(), ["mine", "site"]);
    assert!(w.work().join("site/new.txt").is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_or_slow_one_ends_with_a_clear_answer() {
    let mut w = World::new();
    let big = vec![b'x'; 300_000];
    // Bytes that do not get smaller.
    let noise: Vec<u8> = big
        .iter()
        .scan(7u32, |n, _| {
            *n = n.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            Some((*n >> 16) as u8)
        })
        .collect();
    let site = w.w.join("server/garden/site.git");
    std::fs::write(site.join("big.bin"), noise).unwrap();
    git(&site, &["add", "-A"]);
    git(&site, &["commit", "-q", "-m", "big"]);
    w.host.limits.large = 1_000;
    w.host.limits.bytes = 10_000;
    let row = w.make(KEY, w.ask(SITE, "site")).await;
    assert_eq!(row.why, Some(CloneWhy::TooBig), "{row:?}");
    assert!(row.large);
    assert!(w.there().is_empty());

    w.host.limits = LIMITS;
    w.host.limits.free = u64::MAX;
    let row = w.make(NEXT, w.ask(SITE, "full")).await;
    assert_eq!(row.why, Some(CloneWhy::Full));

    w.host.limits.free = 0;
    w.slow_server();
    w.host.wait = Duration::from_secs(60);
    w.host.limits.time = Duration::from_millis(300);
    let row = w.make("0f2ced58-0003", w.ask(SITE, "slow")).await;
    assert_eq!(row.why, Some(CloneWhy::Slow));
    assert!(!w.work().join("slow").exists() && !w.work().join("full").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_of_the_repository_runs_and_what_is_in_it_waits_for_a_tick() {
    let mut w = World::new();
    let part = w.w.join("server/garden/part.git");
    std::fs::create_dir_all(&part).unwrap();
    git(&part, &["init", "-q", "-b", "main"]);
    write(&part, "part.txt", "part\n");
    git(&part, &["add", "-A"]);
    git(&part, &["commit", "-q", "-m", "part"]);
    let commit = git(&part, &["rev-parse", "HEAD"]);
    let site = w.w.join("server/garden/site.git");
    let modules =
        "[submodule \"part\"]\n\tpath = part\n\turl = git@example.invalid:garden/part.git\n";
    write(&site, ".gitmodules", modules);
    let link = format!("160000,{commit},part");
    git(&site, &["add", ".gitmodules"]);
    git(&site, &["update-index", "--add", "--cacheinfo", &link]);
    git(&site, &["commit", "-q", "-m", "with a part"]);
    // The person's own template would put a hook in every new repository.
    let ran = w.w.join("ran");
    let hook = w.w.join("template/hooks/post-checkout");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    script(&hook, &format!("touch {}", ran.display()));
    let template = w.w.join("template");
    let config = format!("[init]\n\ttemplateDir = {}\n", template.display());
    write(&w.w, "home/.gitconfig", &config);

    let row = w.make(KEY, w.ask(SITE, "without")).await;
    assert_eq!(row.state, CloneState::Made, "{row:?}");
    assert!(!w.work().join("without/part/part.txt").exists());
    let mut ask = w.ask(SITE, "with");
    ask.modules = true;
    let row = w.make(NEXT, ask).await;
    assert_eq!(row.state, CloneState::Made, "{row:?}");
    assert!(w.work().join("with/part/part.txt").is_file());
    assert!(!ran.exists(), "a hook ran");

    // What is in it counts for the size too.
    let noise: Vec<u8> = (0..300_000u32)
        .scan(7u32, |n, _| {
            *n = n.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            Some((*n >> 16) as u8)
        })
        .collect();
    std::fs::write(part.join("big.bin"), noise).unwrap();
    git(&part, &["add", "-A"]);
    git(&part, &["commit", "-q", "-m", "big"]);
    let big = git(&part, &["rev-parse", "HEAD"]);
    let link = format!("160000,{big},part");
    git(&site, &["update-index", "--cacheinfo", &link]);
    git(&site, &["commit", "-q", "-m", "with a big part"]);
    w.host.limits.bytes = 200_000;
    let mut ask = w.ask(SITE, "heavy");
    ask.modules = true;
    let row = w.make("0f2ced58-0004", ask).await;
    assert_eq!(row.why, Some(CloneWhy::TooBig), "{row:?}");
    assert!(!w.work().join("heavy").exists());
    w.host.limits = LIMITS;
    w.host.limits.free = 0;

    // A repository inside it that is a folder of this machine is not fetched.
    let local = modules.replace(
        "git@example.invalid:garden/part.git",
        part.to_str().unwrap(),
    );
    write(&site, ".gitmodules", &local);
    git(&site, &["add", ".gitmodules"]);
    git(&site, &["commit", "-q", "-m", "a local part"]);
    let mut ask = w.ask(SITE, "local");
    ask.modules = true;
    let row = w.make("0f2ced58-0003", ask).await;
    assert_eq!(row.why, Some(CloneWhy::Modules), "{row:?}");
    assert!(!w.work().join("local").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clone_the_runner_left_is_told_and_what_has_files_stays() {
    let mut w = World::new();
    w.slow_server();
    w.make(KEY, w.ask(SITE, "site")).await;
    w.server_was_asked();
    // The record as a runner leaves it that is killed now.
    let record = w.dir().join(format!("{KEY}.json"));
    let text = std::fs::read(&record).unwrap();
    let half = w.work().join(format!(".kb-clone-{}", &KEY[..16]));
    assert!(half.is_dir());
    w.act(KEY, CloneAct::Stop {}).await;
    std::fs::write(&record, &text).unwrap();
    w.clones = Arc::default();
    let row = w.row(KEY);
    assert_eq!(row.why, Some(CloneWhy::Interrupted));
    assert_eq!((row.left, row.waits), (None, false));

    // What has files in it stays, whoever made it.
    write(&half, "a.txt", "one\n");
    std::fs::write(&record, &text).unwrap();
    w.clones = Arc::default();
    assert_eq!(w.row(KEY).state, CloneState::Failed);
    assert!(half.join("a.txt").is_file());

    // It had its name already when the runner ended: then that is what is there.
    let site = w.work().join("site");
    std::fs::rename(&half, &site).unwrap();
    let mut told: serde_json::Value = serde_json::from_slice(&text).unwrap();
    let facts = std::fs::symlink_metadata(&site).unwrap();
    told["made"]["work"]["dev"] = facts.dev().into();
    told["made"]["work"]["ino"] = facts.ino().into();
    std::fs::write(&record, told.to_string()).unwrap();
    w.clones = Arc::default();
    assert_eq!(w.row(KEY).left.as_deref(), site.to_str());
    assert!(site.join("a.txt").is_file());
}

/// Git tells every helper of a login that worked, and one may write it down: gh is
/// asked alone, and only when the person's own way got nothing.
#[tokio::test(flavor = "multi_thread")]
async fn the_login_of_gh_is_told_to_no_other_helper() {
    let w = World::new();
    let git = r#"none='credential.https://github.com.helper='
case "$*" in
*"-c $none -c $none!gh auth git-credential "*) echo alone >> "$HOME/ways" ;;
*"gh auth"*) echo beside >> "$HOME/ways" ;;
*) echo own >> "$HOME/ways" ;;
esac
echo "fatal: could not read Username for 'https://github.com': terminal prompts disabled" >&2
exit 128"#;
    script(&w.w.join("bin/git"), git);
    let address = "https://github.com/garden/site";
    let row = w.make(KEY, w.ask(address, "site")).await;
    assert_eq!(row.why, Some(CloneWhy::NotFound), "{row:?}");
    let ways = std::fs::read_to_string(w.w.join("home/ways")).unwrap();
    assert_eq!(ways, "own\nalone\n");

    // By ssh gh has no part in it.
    std::fs::remove_file(w.w.join("home/ways")).unwrap();
    w.make(NEXT, w.ask(SITE, "site")).await;
    let ways = std::fs::read_to_string(w.w.join("home/ways")).unwrap();
    assert_eq!(ways, "own\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_asker_starts_the_session_and_one_page_writes_the_message() {
    let w = World::new();
    w.make(KEY, w.ask(SITE, "site")).await;
    let first = w.act(KEY, CloneAct::Take {}).await;
    assert_eq!(first.launch.as_deref(), Some(r#"{"harness":"claude"}"#));
    assert_eq!(w.act(KEY, CloneAct::Take {}).await.launch, None);
    let no = CloneAct::Started {
        term: None,
        why: Some("too many".to_string()),
    };
    let row = w.act(KEY, no).await.row;
    assert_eq!(row.not_started.as_deref(), Some("too many"));
    let row = w.act(KEY, CloneAct::Start {}).await.row;
    assert!(row.waits && row.not_started.is_none());
    assert!(w.act(KEY, CloneAct::Take {}).await.launch.is_some());
    let yes = CloneAct::Started {
        term: Some("abcd1234".to_string()),
        why: None,
    };
    assert_eq!(w.act(KEY, yes).await.row.term.as_deref(), Some("abcd1234"));

    let page = |page: &str, take: bool| CloneAct::Message {
        page: page.to_string(),
        take,
    };
    let text = Some("Read the README.".to_string());
    assert_eq!(w.act(KEY, page("a", false)).await.text, text);
    let taken = w.act(KEY, page("b", true)).await;
    assert_eq!((taken.text, taken.row.message), (text.clone(), false));
    assert_eq!(w.act(KEY, page("a", true)).await.text, None);
    // The answer to the first was lost.
    assert_eq!(w.act(KEY, page("b", true)).await.text, text);

    w.act(KEY, CloneAct::Seen {}).await;
    assert!(w.clones.list(&w.dir()).clones.is_empty());
    assert_eq!(w.act(KEY, page("b", true)).await.text, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn no_password_is_kept_and_no_program_but_git_is_named() {
    let w = World::new();
    for address in [
        "https://me:secret@example.invalid/a/b",
        "ext::sh -c id",
        "--upload-pack=id",
        "file:///etc",
    ] {
        let ask = w.ask(address, "b");
        let made = w.clones.make_on(&w.host, w.dir(), KEY, ask, then()).await;
        let said = format!("{:?}", made.unwrap_err());
        assert!(
            !said.contains("secret") && !said.contains(address),
            "{said}"
        );
    }
    assert!(!w.dir().exists());
    let parent = w.work().to_str().unwrap().to_string();
    let state = |address: &str| look_on(&w.host, address, &parent, None).unwrap().state;
    assert_eq!(
        state("https://me:x@example.invalid/a/b"),
        CloneLookState::Password
    );
    assert_eq!(state("ext::sh"), CloneLookState::Protocol);
    assert_eq!(state("garden"), CloneLookState::BadAddress);
}

#[test]
fn the_own_repositories_come_from_gh() {
    let w = World::new();
    assert_eq!(my_repos_on(&w.host).state, MyReposState::SignedOut);
    let gh = w.w.join("bin/gh");
    let list = r#"[{"nameWithOwner":"acme/garden","isPrivate":true,"diskUsage":420},
{"nameWithOwner":"--x/y","isPrivate":false,"diskUsage":1}]"#;
    script(
        &gh,
        &format!("[ \"$1 $2\" = 'repo list' ] || exit 1\ncat <<'E'\n{list}\nE"),
    );
    let mine = my_repos_on(&w.host);
    assert_eq!(mine.state, MyReposState::Ready);
    assert_eq!(mine.repos.len(), 1);
    assert_eq!(mine.repos[0].name, "acme/garden");
    assert!(mine.repos[0].private);
    script(&gh, "exit 1");
    assert_eq!(my_repos_on(&w.host).state, MyReposState::Failed);
}
