//! The runner's `fs_recent` op (FILERECENT) through the public
//! `kb_term::runner::recent` API on real temp trees: depth, skip list,
//! since-start filter, ordering, cap, scan cap, hard denies and symlink
//! containment. Every file is synthetic filler generated here, and every
//! blocking call carries a deadline (a FIFO must never hang the walk).

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use kb_term::runner::files::LS_MAX_ENTRIES;
use kb_term::runner::recent::{fs_recent, fs_recent_capped};
use kb_term::wire::FsRecentData;

const DEADLINE: Duration = Duration::from_secs(20);
const SINCE: i64 = 1_700_000_000;
const NEW: i64 = SINCE + 500;

fn with_deadline<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(DEADLINE)
        .expect("the walk must return, a fifo must never block it")
}

fn cstr(p: &Path) -> CString {
    CString::new(p.as_os_str().as_bytes()).unwrap()
}

fn set_mtime(p: &Path, secs: i64) {
    let times = [
        libc::timespec {
            tv_sec: secs as libc::time_t,
            tv_nsec: 0,
        },
        libc::timespec {
            tv_sec: secs as libc::time_t,
            tv_nsec: 0,
        },
    ];
    let c = cstr(p);
    // SAFETY: `c` is a valid NUL-terminated path and `times` has two entries.
    let rc = unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), times.as_ptr(), 0) };
    assert_eq!(rc, 0, "utimensat {}", p.display());
}

/// Write a file (creating parents) with the given mtime.
fn put(root: &Path, rel: &str, mtime: i64) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, rel.as_bytes()).unwrap();
    set_mtime(&p, mtime);
}

fn mkfifo(path: &Path) {
    let c = cstr(path);
    // SAFETY: `c` is a valid NUL-terminated path for the call.
    let rc = unsafe { libc::mkfifo(c.as_ptr(), 0o600) };
    assert_eq!(rc, 0, "mkfifo failed");
}

struct Tree {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    outside: PathBuf,
}

fn tree() -> Tree {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    Tree {
        _tmp: tmp,
        root,
        outside,
    }
}

fn walk(root: &Path) -> FsRecentData {
    let root = root.to_path_buf();
    with_deadline(move || fs_recent(&root, SINCE)).expect("fs_recent")
}

fn paths(d: &FsRecentData) -> Vec<&str> {
    d.entries.iter().map(|e| e.path.as_str()).collect()
}

#[test]
fn depth_three_is_in_and_depth_four_is_out() {
    let t = tree();
    put(&t.root, "a.txt", NEW);
    put(&t.root, "a/b.txt", NEW + 1);
    put(&t.root, "a/b/c.txt", NEW + 2);
    put(&t.root, "a/b/c/d.txt", NEW + 3);
    let d = walk(&t.root);
    assert_eq!(paths(&d), vec!["a/b/c.txt", "a/b.txt", "a.txt"]);
    assert!(!d.truncated);
    assert_eq!(d.since_unix, SINCE);
    let e = &d.entries[0];
    assert_eq!((e.name.as_str(), e.mtime_unix), ("c.txt", NEW + 2));
    assert_eq!(e.bytes, "a/b/c.txt".len() as u64);
}

#[test]
fn git_node_modules_and_target_are_skipped_at_any_depth() {
    let t = tree();
    put(&t.root, "keep.txt", NEW);
    for d in [".git", "node_modules", "target"] {
        put(&t.root, &format!("{d}/x.txt"), NEW);
        put(&t.root, &format!("sub/{d}/y.txt"), NEW);
        put(&t.root, &format!("sub/deeper/{d}/z.txt"), NEW);
    }
    put(&t.root, "sub/ok.txt", NEW + 1);
    let d = walk(&t.root);
    assert_eq!(paths(&d), vec!["sub/ok.txt", "keep.txt"]);
}

#[test]
fn only_files_modified_since_the_start_are_returned_equal_included() {
    let t = tree();
    put(&t.root, "old.txt", SINCE - 1);
    put(&t.root, "equal.txt", SINCE);
    put(&t.root, "new.txt", SINCE + 1);
    let d = walk(&t.root);
    assert_eq!(paths(&d), vec!["new.txt", "equal.txt"]);
}

#[test]
fn newest_first_with_a_bytewise_path_tie_break() {
    let t = tree();
    put(&t.root, "b.txt", NEW);
    put(&t.root, "a.txt", NEW);
    put(&t.root, "Z.txt", NEW);
    put(&t.root, "dir/m.txt", NEW + 10);
    put(&t.root, "c.txt", NEW + 5);
    let d = walk(&t.root);
    assert_eq!(
        paths(&d),
        vec!["dir/m.txt", "c.txt", "Z.txt", "a.txt", "b.txt"]
    );
}

#[test]
fn the_cap_keeps_the_newest_500_and_says_truncated_only_when_more_matched() {
    let t = tree();
    for i in 0..LS_MAX_ENTRIES {
        put(&t.root, &format!("f{i:04}.txt"), NEW + i as i64);
    }
    let d = walk(&t.root);
    assert_eq!(d.entries.len(), LS_MAX_ENTRIES);
    assert!(!d.truncated, "exactly 500 matches is not truncated");

    put(&t.root, "extra.txt", NEW + 10_000);
    let d = walk(&t.root);
    assert_eq!(d.entries.len(), LS_MAX_ENTRIES);
    assert!(d.truncated, "501 matches is truncated");
    assert_eq!(d.entries[0].path, "extra.txt", "newest survives the cap");
    assert_eq!(
        d.entries.last().unwrap().path,
        "f0001.txt",
        "the oldest match is the one dropped"
    );
}

#[test]
fn the_scan_cap_sets_truncated() {
    let t = tree();
    for i in 0..20 {
        put(&t.root, &format!("f{i}.txt"), NEW);
    }
    let root = t.root.clone();
    let capped = with_deadline(move || fs_recent_capped(&root, SINCE, 5)).unwrap();
    assert!(capped.truncated, "a scan past the cap reports truncated");
    assert!(capped.entries.len() < 20);
    let full = walk(&t.root);
    assert!(!full.truncated);
    assert_eq!(full.entries.len(), 20);
}

#[test]
fn symlinks_to_outside_files_and_dirs_are_never_listed_or_followed() {
    let t = tree();
    put(&t.outside, "secret.txt", NEW);
    put(&t.outside, "dir/inner.txt", NEW);
    put(&t.root, "real/inside.txt", NEW);
    std::os::unix::fs::symlink(t.outside.join("secret.txt"), t.root.join("link-file")).unwrap();
    std::os::unix::fs::symlink(&t.outside, t.root.join("link-dir")).unwrap();
    // A symlink that stays inside the root is not followed either.
    std::os::unix::fs::symlink(t.root.join("real"), t.root.join("link-inside")).unwrap();
    std::os::unix::fs::symlink("real/inside.txt", t.root.join("link-inside-file")).unwrap();
    let d = walk(&t.root);
    assert_eq!(paths(&d), vec!["real/inside.txt"]);
    assert!(d.skipped >= 4, "the four links are counted as skipped");
}

#[test]
fn a_fifo_never_hangs_the_walk() {
    let t = tree();
    mkfifo(&t.root.join("pipe"));
    mkfifo(&t.root.join("sub-pipe-dir-less"));
    put(&t.root, "sub/ok.txt", NEW);
    mkfifo(&t.root.join("sub/pipe"));
    let d = walk(&t.root);
    assert_eq!(paths(&d), vec!["sub/ok.txt"]);
    assert_eq!(d.skipped, 3);
}

#[test]
fn hard_denied_names_are_counted_in_skipped_and_never_listed() {
    let t = tree();
    put(&t.root, "ok.txt", NEW);
    put(&t.root, ".env", NEW);
    put(&t.root, "sub/.env.local", NEW);
    put(&t.root, "sub/server.pem", NEW);
    put(&t.root, "k/private.KEY", NEW);
    put(&t.root, ".ssh/id_rsa", NEW);
    let d = walk(&t.root);
    assert_eq!(paths(&d), vec!["ok.txt"]);
    assert_eq!(d.skipped, 5);
}

#[test]
fn a_non_utf8_name_is_skipped_and_counted() {
    let t = tree();
    put(&t.root, "ok.txt", NEW);
    let bad = t
        .root
        .join(std::ffi::OsStr::from_bytes(b"bad-\xff-name.txt"));
    std::fs::write(&bad, b"x").unwrap();
    set_mtime(&bad, NEW);
    let d = walk(&t.root);
    assert_eq!(paths(&d), vec!["ok.txt"]);
    assert_eq!(d.skipped, 1);
}

#[test]
fn a_symlinked_root_still_contains() {
    let t = tree();
    put(&t.root, "a/b.txt", NEW);
    put(&t.outside, "secret.txt", NEW);
    std::os::unix::fs::symlink(&t.outside, t.root.join("escape")).unwrap();
    let via = t.root.parent().unwrap().join("root-link");
    std::os::unix::fs::symlink(&t.root, &via).unwrap();
    let d = walk(&via);
    assert_eq!(paths(&d), vec!["a/b.txt"]);
}

#[test]
fn a_missing_root_is_not_found() {
    let t = tree();
    let gone = t.root.join("nope");
    let e = with_deadline(move || fs_recent(&gone, SINCE)).expect_err("missing root");
    assert_eq!(e.code(), "not-found");
}
