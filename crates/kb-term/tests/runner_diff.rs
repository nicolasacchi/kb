//! The runner's `fs_diff` op (CHGDIFF) through the public
//! `kb_term::runner::diff` API on real temporary git repositories: the
//! typed states, the containment refusals (proved to happen BEFORE git is
//! spawned with a PATH shim), the config hardening (a repo config that
//! names a program must never run it), the byte cap and the deadline.
//! Every file is synthetic filler generated here.

#[path = "common/write_script.rs"]
mod write_script;
use write_script::write_script;

use std::ffi::OsString;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use kb_term::runner::diff::{fs_diff_in, DIFF_MAX_BYTES};
use kb_term::runner::RunnerError;
use kb_term::wire::{FsBase, FsDiffData, FsDiffState};

fn real_path() -> OsString {
    std::env::var_os("PATH").expect("PATH")
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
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

/// `<tmp>/repo` with a committed `a.txt`, `sub/b.txt`, `bin.dat` and `-dash.txt`.
struct Repo {
    _tmp: tempfile::TempDir,
    root: PathBuf,
}

fn repo() -> Repo {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("repo");
    std::fs::create_dir_all(root.join("sub")).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    std::fs::write(root.join("sub/b.txt"), "bravo\n").unwrap();
    std::fs::write(root.join("-dash.txt"), "dash\n").unwrap();
    std::fs::write(root.join("bin.dat"), [0u8, 1, 2, 3, 0, 255]).unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "init"]);
    Repo { _tmp: tmp, root }
}

fn diff(root: &Path, path: &str) -> Result<FsDiffData, RunnerError> {
    fs_diff_in(root, path, None, &real_path())
}

fn code<T: std::fmt::Debug>(r: Result<T, RunnerError>) -> &'static str {
    r.expect_err("expected a refusal").code()
}

/// A directory holding an executable `git` shim with `body`.
fn shim(body: &str) -> (tempfile::TempDir, OsString) {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("git");
    write_script(&f, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
    // The shim first, then the real PATH, so the script can find `sleep`.
    let mut p = d.path().as_os_str().to_os_string();
    p.push(":");
    p.push(real_path());
    (d, p)
}

#[test]
fn modified_file_gives_a_diff_with_the_hunk() {
    let r = repo();
    std::fs::write(r.root.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    let d = diff(&r.root, "a.txt").unwrap();
    assert_eq!(d.state, FsDiffState::Diff);
    let text = d.diff.expect("body");
    assert!(text.contains("-two\n+TWO\n"), "{text}");
    assert!(text.contains("@@"), "{text}");
    assert_eq!(d.bytes as usize, text.len());
    assert!(!d.truncated);
}

#[test]
fn unchanged_file_is_clean() {
    let r = repo();
    let d = diff(&r.root, "a.txt").unwrap();
    assert_eq!(d.state, FsDiffState::Clean);
    assert!(d.diff.is_none());
}

#[test]
fn untracked_file_is_untracked_without_a_body() {
    let r = repo();
    std::fs::write(r.root.join("n.txt"), "new\n").unwrap();
    let d = diff(&r.root, "n.txt").unwrap();
    assert_eq!(d.state, FsDiffState::Untracked);
    assert!(d.diff.is_none());
}

#[test]
fn binary_change_is_binary() {
    let r = repo();
    std::fs::write(r.root.join("bin.dat"), [9u8, 0, 8, 0, 7, 0, 0]).unwrap();
    let d = diff(&r.root, "bin.dat").unwrap();
    assert_eq!(d.state, FsDiffState::Binary);
    assert!(d.diff.is_none());
}

#[test]
fn deleted_tracked_file_shows_removals() {
    let r = repo();
    std::fs::remove_file(r.root.join("a.txt")).unwrap();
    let d = diff(&r.root, "a.txt").unwrap();
    assert_eq!(d.state, FsDiffState::Diff);
    let text = d.diff.unwrap();
    assert!(
        text.contains("-one\n") && text.contains("deleted file mode"),
        "{text}"
    );
}

#[test]
fn a_missing_untracked_path_is_path_not_found() {
    let r = repo();
    assert_eq!(
        diff(&r.root, "nope.txt").unwrap().state,
        FsDiffState::PathNotFound
    );
    // A missing parent directory too.
    assert_eq!(
        diff(&r.root, "nodir/x.txt").unwrap().state,
        FsDiffState::PathNotFound
    );
}

#[test]
fn a_huge_diff_is_too_large_with_no_body() {
    let r = repo();
    let big: String = (0..40_000)
        .map(|i| format!("line {i} filler filler\n"))
        .collect();
    assert!(big.len() > DIFF_MAX_BYTES * 2);
    std::fs::write(r.root.join("a.txt"), big).unwrap();
    let d = diff(&r.root, "a.txt").unwrap();
    assert_eq!(d.state, FsDiffState::TooLarge);
    assert!(d.truncated);
    assert!(d.diff.is_none(), "never a cut diff");
    assert!(d.bytes as usize > DIFF_MAX_BYTES);
}

#[test]
fn a_directory_that_is_not_a_repo_is_not_a_repo() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("f.txt"), "x\n").unwrap();
    let d = diff(tmp.path(), "f.txt").unwrap();
    assert_eq!(d.state, FsDiffState::NotARepo);
}

#[test]
fn a_launch_cwd_below_the_repo_root_works() {
    let r = repo();
    std::fs::write(r.root.join("sub/b.txt"), "BRAVO\n").unwrap();
    let sub = r.root.join("sub");
    let d = diff(&sub, "b.txt").unwrap();
    assert_eq!(d.state, FsDiffState::Diff);
    assert!(d.diff.unwrap().contains("+BRAVO"));
    // An absolute path under the cwd is accepted; one outside it is not.
    let abs = sub.join("b.txt");
    assert_eq!(
        diff(&sub, abs.to_str().unwrap()).unwrap().state,
        FsDiffState::Diff
    );
    assert_eq!(code(diff(&sub, "../a.txt")), "outside-root");
    let sibling = r.root.join("a.txt");
    assert_eq!(code(diff(&sub, sibling.to_str().unwrap())), "outside-root");
}

#[test]
fn refusals_happen_before_git_is_spawned() {
    let r = repo();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), "s\n").unwrap();
    symlink(outside.path().join("secret.txt"), r.root.join("leaf-link")).unwrap();
    symlink(outside.path(), r.root.join("dir-link")).unwrap();
    std::fs::create_dir(r.root.join("adir")).unwrap();

    let marker = r.root.parent().unwrap().join("spawned");
    let (_d, shim_path) = shim(&format!("echo spawned > {}\nexit 0", marker.display()));
    let cases: [(&str, &str); 8] = [
        ("../x", "outside-root"),
        ("sub/../../x", "outside-root"),
        ("/etc/passwd", "outside-root"),
        ("leaf-link", "not-a-file"),
        ("dir-link/secret.txt", "not-a-file"),
        ("adir", "not-a-file"),
        ("", "bad-request"),
        (".", "bad-request"),
    ];
    for (path, want) in cases {
        let got = fs_diff_in(&r.root, path, None, &shim_path)
            .expect_err(path)
            .code();
        assert_eq!(got, want, "path {path:?}");
    }
    assert!(!marker.exists(), "git must never be spawned for a refusal");

    // Control: a valid path DOES reach the shim, so the proof above is real.
    let ok = fs_diff_in(&r.root, "a.txt", None, &shim_path);
    assert!(
        marker.exists(),
        "the shim must run for an allowed path: {ok:?}"
    );
}

#[test]
fn a_leading_dash_name_is_a_path_not_an_option() {
    let r = repo();
    std::fs::write(r.root.join("-dash.txt"), "changed\n").unwrap();
    let d = diff(&r.root, "-dash.txt").unwrap();
    assert_eq!(d.state, FsDiffState::Diff);
    assert!(d.diff.unwrap().contains("+changed"));
}

#[test]
fn pathspec_magic_is_literal() {
    let r = repo();
    std::fs::write(r.root.join("a.txt"), "changed\n").unwrap();
    // A glob must not match a.txt.
    assert_ne!(
        diff(&r.root, "*.txt").map(|d| d.state).ok(),
        Some(FsDiffState::Diff)
    );
    assert_ne!(
        diff(&r.root, ":(top)a.txt").map(|d| d.state).ok(),
        Some(FsDiffState::Diff)
    );
}

#[test]
fn a_repo_config_naming_a_program_never_runs_it() {
    let r = repo();
    let marker = r.root.parent().unwrap().join("ran");
    let script = r.root.parent().unwrap().join("hook.sh");
    write_script(
        &script,
        format!(
            "#!/bin/sh\necho ran >> {}\ncat \"$@\" 2>/dev/null\nexit 0\n",
            marker.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let cfg = r.root.join(".git/config");
    let mut text = std::fs::read_to_string(&cfg).unwrap();
    text.push_str(&format!(
        "[core]\n\tfsmonitor = {s}\n\tpager = {s}\n[diff]\n\texternal = {s}\n[diff \"x\"]\n\ttextconv = {s}\n",
        s = script.display()
    ));
    std::fs::write(&cfg, text).unwrap();
    std::fs::write(r.root.join(".gitattributes"), "*.txt diff=x\n").unwrap();
    std::fs::write(r.root.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    let d = diff(&r.root, "a.txt").unwrap();
    assert_eq!(d.state, FsDiffState::Diff, "the diff still works");
    assert!(d.diff.unwrap().contains("+TWO"));
    assert!(!marker.exists(), "a configured program must never be run");
}

#[test]
fn no_git_on_path_is_no_git() {
    let r = repo();
    let d = fs_diff_in(&r.root, "a.txt", None, &OsString::new()).unwrap();
    assert_eq!(d.state, FsDiffState::NoGit);
    let empty = tempfile::tempdir().unwrap();
    let d = fs_diff_in(&r.root, "a.txt", None, empty.path().as_os_str()).unwrap();
    assert_eq!(d.state, FsDiffState::NoGit);
}

#[test]
fn a_hung_git_is_killed_at_the_deadline() {
    let r = repo();
    let (_d, p) = shim("sleep 120");
    let t = Instant::now();
    let err = fs_diff_in(&r.root, "a.txt", None, &p).expect_err("timeout");
    assert_eq!(err.code(), "io");
    assert!(err.message().contains("timed out"), "{}", err.message());
    assert!(
        t.elapsed().as_secs() < 30,
        "must return near the 10 s deadline, took {:?}",
        t.elapsed()
    );
}

#[test]
fn a_repo_with_no_commit_diffs_the_staged_file_against_the_empty_tree() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("repo");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("s.txt"), "staged\n").unwrap();
    std::fs::write(root.join("u.txt"), "loose\n").unwrap();
    git(&root, &["add", "s.txt"]);
    let d = diff(&root, "s.txt").unwrap();
    assert_eq!(d.state, FsDiffState::Diff, "a staged file is not 'clean'");
    assert!(d.diff.unwrap().contains("+staged"));
    assert_eq!(diff(&root, "u.txt").unwrap().state, FsDiffState::Untracked);
    assert_eq!(
        diff(&root, "nope.txt").unwrap().state,
        FsDiffState::PathNotFound
    );
}

#[test]
fn hard_denied_files_are_never_diffed() {
    // A diff body is file content, so the file ops' hard deny list applies:
    // tracked or untracked, modified or not, the refusal comes before git.
    let r = repo();
    std::fs::write(r.root.join(".env"), "SECRET=1\n").unwrap();
    std::fs::write(r.root.join("server.pem"), "k\n").unwrap();
    git(&r.root, &["add", ".env"]);
    git(&r.root, &["commit", "-q", "-m", "env"]);
    std::fs::write(r.root.join(".env"), "SECRET=2\n").unwrap();
    let marker = r.root.parent().unwrap().join("spawned-denied");
    let (_d, shim_path) = shim(&format!("echo spawned > {}\nexit 0", marker.display()));
    for path in [".env", "server.pem", ".env.local"] {
        let got = fs_diff_in(&r.root, path, None, &shim_path)
            .expect_err(path)
            .code();
        assert_eq!(got, "denied", "path {path:?}");
    }
    assert!(
        !marker.exists(),
        "git must not be spawned for a denied path"
    );
}

/// Commit `sec/.env`, `sec/a.pem`, `sec/ok.txt` (synthetic filler).
fn commit_sec(r: &Repo) {
    for (n, body) in [
        ("sec/.env", "SECRET=1\n"),
        ("sec/a.pem", "pemfiller\n"),
        ("sec/ok.txt", "okfiller\n"),
        ("deep/one/two/.env", "NESTED=1\n"),
        ("deep/one/fine.txt", "fine\n"),
        ("plain/x.txt", "xx\n"),
        ("plain/y.txt", "yy\n"),
    ] {
        let p = r.root.join(n);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }
    git(&r.root, &["add", "-f", "-A"]);
    git(&r.root, &["commit", "-q", "-m", "sec"]);
}

fn assert_no_body(res: Result<FsDiffData, RunnerError>, want: &str) {
    match res {
        Err(e) => {
            assert_eq!(e.code(), want, "{}", e.message());
            assert!(!e.message().contains("SECRET"), "{}", e.message());
        }
        Ok(d) => panic!("expected {want}, got {:?} with body {:?}", d.state, d.diff),
    }
}

#[test]
fn a_deleted_directory_holding_denied_files_is_denied_with_no_body() {
    let r = repo();
    commit_sec(&r);
    std::fs::remove_dir_all(r.root.join("sec")).unwrap();
    assert_no_body(diff(&r.root, "sec"), "denied");
    // The same through a trailing slash and an absolute spelling.
    assert_no_body(diff(&r.root, "sec/"), "denied");
    assert_no_body(
        diff(&r.root, r.root.join("sec").to_str().unwrap()),
        "denied",
    );
}

#[test]
fn a_directory_replaced_by_a_regular_file_is_denied_with_no_body() {
    let r = repo();
    commit_sec(&r);
    std::fs::remove_dir_all(r.root.join("sec")).unwrap();
    std::fs::write(r.root.join("sec"), "now a file\n").unwrap();
    assert_no_body(diff(&r.root, "sec"), "denied");
}

#[test]
fn a_nested_deleted_directory_is_judged_on_everything_below_it() {
    let r = repo();
    commit_sec(&r);
    // Only the innermost directory is gone: its parent still exists.
    std::fs::remove_dir_all(r.root.join("deep/one/two")).unwrap();
    assert_no_body(diff(&r.root, "deep/one/two"), "denied");
    // A directory that still exists is not a file, however much it covers.
    assert_no_body(diff(&r.root, "deep/one"), "not-a-file");
    // Everything gone: the top directory is judged on the nested denied file.
    std::fs::remove_dir_all(r.root.join("deep")).unwrap();
    assert_no_body(diff(&r.root, "deep"), "denied");
}

#[test]
fn a_deleted_directory_of_harmless_files_is_not_a_file() {
    let r = repo();
    commit_sec(&r);
    std::fs::remove_dir_all(r.root.join("plain")).unwrap();
    assert_no_body(diff(&r.root, "plain"), "not-a-file");
    // Each file inside still diffs on its own while its directory exists.
    std::fs::create_dir_all(r.root.join("plain")).unwrap();
    std::fs::write(r.root.join("plain/y.txt"), "yy\n").unwrap();
    let d = diff(&r.root, "plain/x.txt").unwrap();
    assert_eq!(d.state, FsDiffState::Diff);
    assert!(d.diff.unwrap().contains("-xx\n"));
}

#[test]
fn a_deleted_single_file_next_to_denied_siblings_still_diffs() {
    let r = repo();
    commit_sec(&r);
    std::fs::remove_file(r.root.join("sec/ok.txt")).unwrap();
    let d = diff(&r.root, "sec/ok.txt").unwrap();
    assert_eq!(d.state, FsDiffState::Diff);
    let text = d.diff.unwrap();
    assert!(text.contains("-okfiller\n"), "{text}");
    assert!(!text.contains("SECRET"), "{text}");
    // The denied siblings stay refused by name, tracked and present or not.
    std::fs::remove_file(r.root.join("sec/.env")).unwrap();
    assert_no_body(diff(&r.root, "sec/.env"), "denied");
    assert_no_body(diff(&r.root, "sec/a.pem"), "denied");
    // The still-present directory itself is not a file.
    assert_no_body(diff(&r.root, "sec"), "not-a-file");
}

#[test]
fn a_rename_shaped_change_gives_one_section_per_requested_path() {
    let r = repo();
    git(&r.root, &["mv", "a.txt", "c.txt"]);
    let a = diff(&r.root, "a.txt").unwrap();
    assert_eq!(a.state, FsDiffState::Diff);
    let a = a.diff.unwrap();
    assert_eq!(a.matches("diff --git ").count(), 1, "{a}");
    assert!(
        a.contains("deleted file mode") && a.contains("-one\n"),
        "{a}"
    );
    let c = diff(&r.root, "c.txt").unwrap();
    assert_eq!(c.state, FsDiffState::Diff);
    let c = c.diff.unwrap();
    assert_eq!(c.matches("diff --git ").count(), 1, "{c}");
    assert!(c.contains("new file mode") && c.contains("+one\n"), "{c}");
}

#[test]
fn a_repo_with_no_commit_and_a_staged_denied_directory_removed_from_disk_is_denied() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("repo");
    std::fs::create_dir_all(root.join("sec")).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("sec/.env"), "SECRET=1\n").unwrap();
    std::fs::write(root.join("sec/ok.txt"), "ok\n").unwrap();
    git(&root, &["add", "-f", "sec/.env", "sec/ok.txt"]);
    std::fs::remove_dir_all(root.join("sec")).unwrap();
    assert_no_body(diff(&root, "sec"), "denied");
    // Harmless-only directory in the no-HEAD flow.
    std::fs::create_dir_all(root.join("h")).unwrap();
    std::fs::write(root.join("h/a.txt"), "a\n").unwrap();
    std::fs::write(root.join("h/b.txt"), "b\n").unwrap();
    git(&root, &["add", "h"]);
    std::fs::remove_dir_all(root.join("h")).unwrap();
    assert_no_body(diff(&root, "h"), "not-a-file");
}

#[test]
fn one_deadline_is_shared_by_every_git_invocation_of_a_request() {
    let r = repo();
    std::fs::write(r.root.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    // Each git call takes 6 s: the name-only pass plus the body pass is 12 s
    // against one 10 s budget (it used to be 10 s per call and succeed).
    let real = String::from_utf8(
        Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let (_d, p) = shim(&format!("sleep 6\nexec {} \"$@\"", real.trim()));
    let t = Instant::now();
    let err = fs_diff_in(&r.root, "a.txt", None, &p).expect_err("the shared deadline");
    assert_eq!(err.code(), "io");
    assert!(err.message().contains("timed out"), "{}", err.message());
    assert!(
        t.elapsed().as_secs() < 14,
        "bounded by one deadline, took {:?}",
        t.elapsed()
    );
}

fn diff_from(root: &Path, path: &str, base: FsBase) -> FsDiffData {
    fs_diff_in(root, path, Some(base), &real_path()).expect("a state, not a refusal")
}

#[test]
fn a_new_file_comes_with_its_whole_text_when_a_base_is_named() {
    let r = repo();
    std::fs::write(r.root.join("n w \"x\".txt"), "one\n-- second\n").unwrap();
    std::fs::write(r.root.join("cut.txt"), "no end").unwrap();
    std::fs::write(r.root.join("empty.txt"), "").unwrap();
    std::fs::write(r.root.join("new.dat"), [1u8, 0, 2]).unwrap();
    let d = diff_from(&r.root, "n w \"x\".txt", FsBase::Head);
    assert_eq!(d.state, FsDiffState::Diff);
    let text = d.diff.unwrap();
    assert!(
        text.ends_with("@@ -0,0 +1,2 @@\n+one\n+-- second\n"),
        "{text}"
    );
    assert_eq!(d.bytes as usize, text.len());
    let text = diff_from(&r.root, "cut.txt", FsBase::Head).diff.unwrap();
    assert!(
        text.ends_with("@@ -0,0 +1 @@\n+no end\n\\ No newline at end of file\n"),
        "{text}"
    );
    let text = diff_from(&r.root, "empty.txt", FsBase::Head).diff.unwrap();
    assert!(!text.contains("@@"), "nothing was added: {text}");
    assert_eq!(
        diff_from(&r.root, "new.dat", FsBase::Head).state,
        FsDiffState::Binary
    );
    // Without a base the answer is what it always was.
    assert_eq!(
        diff(&r.root, "cut.txt").unwrap().state,
        FsDiffState::Untracked
    );
    // A tracked file is git's own diff, with the base named or not.
    std::fs::write(r.root.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    assert_eq!(
        diff_from(&r.root, "a.txt", FsBase::Head),
        diff(&r.root, "a.txt").unwrap()
    );
}

#[test]
fn a_new_file_over_the_cap_is_too_large_with_no_body() {
    let r = repo();
    std::fs::write(r.root.join("big.txt"), "x".repeat(DIFF_MAX_BYTES + 1)).unwrap();
    // Under the cap on disk, over it as a diff: every line gets its sign.
    std::fs::write(r.root.join("lines.txt"), "\n".repeat(DIFF_MAX_BYTES - 1)).unwrap();
    for path in ["big.txt", "lines.txt"] {
        let d = diff_from(&r.root, path, FsBase::Head);
        assert_eq!(d.state, FsDiffState::TooLarge, "{path}");
        assert!(d.diff.is_none() && d.truncated, "{path}");
    }
}

#[test]
fn the_branch_base_shows_what_is_committed_on_the_branch_too() {
    let r = repo();
    assert_eq!(
        diff_from(&r.root, "a.txt", FsBase::Branch).state,
        FsDiffState::Clean
    );
    git(&r.root, &["checkout", "-q", "-b", "work"]);
    std::fs::write(r.root.join("a.txt"), "ONE\ntwo\nthree\n").unwrap();
    git(&r.root, &["commit", "-q", "-am", "first"]);
    std::fs::write(r.root.join("a.txt"), "ONE\ntwo\nTHREE\n").unwrap();
    let branch = diff_from(&r.root, "a.txt", FsBase::Branch).diff.unwrap();
    assert!(
        branch.contains("+ONE\n") && branch.contains("+THREE\n"),
        "{branch}"
    );
    let head = diff_from(&r.root, "a.txt", FsBase::Head).diff.unwrap();
    assert!(
        !head.contains("+ONE\n") && head.contains("+THREE\n"),
        "{head}"
    );
    git(&r.root, &["branch", "-q", "-D", "main"]);
    assert_eq!(
        diff_from(&r.root, "a.txt", FsBase::Branch).state,
        FsDiffState::NoBase
    );
}

#[test]
fn a_named_base_keeps_every_refusal() {
    let r = repo();
    std::fs::write(r.root.join(".env"), "SECRET=1\n").unwrap();
    symlink(r.root.join("a.txt"), r.root.join("link")).unwrap();
    for base in [FsBase::Head, FsBase::Branch] {
        for (path, want) in [
            (".env", "denied"),
            ("link", "not-a-file"),
            ("../x", "outside-root"),
        ] {
            let got = fs_diff_in(&r.root, path, Some(base), &real_path());
            assert_eq!(code(got), want, "{path}");
        }
    }
}
