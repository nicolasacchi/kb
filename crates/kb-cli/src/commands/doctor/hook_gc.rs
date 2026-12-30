//! The capture lock directory (`hook_capture_lock_dir`, kb-hook-lib.sh): one
//! `kb doctor --hooks` row, and what `--fix` removes from it.
//!
//! The files of one transcript share a 24-hex key and form a SET;
//! `publish-<sid>.plock` is a set of its own. A set nobody has touched for
//! [`LOCK_SET_MAX_AGE_SECS`] loses its lock files and what a later capture can
//! rebuild: fingerprints, request counter, caches. What it cannot rebuild - the
//! tables of the parts already landed and the segment plans - stays, so a
//! session that is resumed continues its chain instead of leaving orphan parts.
//!
//! Never removed: a capture intent, or anything of a set with an intent or a
//! held lock. Removal happens while holding every lock of the set, and each
//! locker (shell and Rust) checks after it got a lock that the path still names
//! the file it opened, so a lock file removed under a waiter is opened again.

use super::HookCheck;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub(super) const LOCK_SET_MAX_AGE_SECS: i64 = 30 * 86_400;
/// An empty temporary file this old has no writer left.
const EMPTY_TMP_MIN_AGE_SECS: i64 = 86_400;

const LOCK_SUFFIXES: [&str; 3] = ["cap.lock", "lock", "reqlock"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Lock,
    /// Rebuilt by the next capture.
    Rebuilt,
    /// State a resumed session needs, and every name this code does not know.
    Kept,
    /// The whole set stays: an intent, or the lock of a shell without flock.
    Blocks,
}

fn kind(suffix: &str) -> Kind {
    if suffix.starts_with("intent") || suffix.starts_with("cap.lockd") {
        Kind::Blocks
    } else if suffix == "plock" || LOCK_SUFFIXES.contains(&suffix) {
        Kind::Lock
    } else if [
        "req", "owner", "done", "landed", "tailfail", "sc", "sc.tsv", "exits",
    ]
    .contains(&suffix)
        || ["sc.gone.", "done.", "exit.", "exits."]
            .iter()
            .any(|p| suffix.starts_with(p))
        || suffix.contains(".tmp")
    {
        Kind::Rebuilt
    } else {
        Kind::Kept
    }
}

/// `(set key, suffix)`; `None` for a name that belongs to no set.
fn split(name: &str) -> Option<(&str, &str)> {
    if name.starts_with("publish-") && name.ends_with(".plock") {
        return Some((name, "plock"));
    }
    let key = name.get(..24)?;
    if !key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some((key, name.get(24..)?.strip_prefix('.')?))
}

fn age_secs(meta: &std::fs::Metadata, now: i64) -> Option<i64> {
    let mtime = meta.modified().ok()?;
    let secs = mtime.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some(now - i64::try_from(secs).ok()?)
}

#[derive(Debug, Default)]
struct Set {
    key: String,
    members: Vec<(Kind, PathBuf, String)>,
}

#[derive(Debug, Default)]
struct Scan {
    entries: usize,
    empty_tmp: Vec<PathBuf>,
    idle: Vec<Set>,
}

impl Scan {
    fn removable(&self) -> usize {
        let in_sets = self
            .idle
            .iter()
            .flat_map(|s| &s.members)
            .filter(|(k, ..)| *k != Kind::Kept)
            .count();
        in_sets + self.empty_tmp.len()
    }
}

/// One listing and one `stat` per entry: no file is opened.
fn scan(dir: &Path, now: i64) -> Scan {
    let mut out = Scan::default();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    // key -> (members, every member is old enough)
    let mut sets: BTreeMap<String, (Set, bool)> = BTreeMap::new();
    for entry in rd.flatten() {
        out.entries += 1;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let Some(age) = age_secs(&meta, now) else {
            continue;
        };
        // A name this directory does not use is never touched: the operator chooses
        // the directory (KB_CAPTURE_LOCKS), and it may hold other files.
        let Some((key, suffix)) = split(&name) else {
            continue;
        };
        if suffix.contains(".tmp")
            && !suffix.starts_with("intent")
            && meta.is_file()
            && meta.len() == 0
            && age >= EMPTY_TMP_MIN_AGE_SECS
        {
            out.empty_tmp.push(entry.path());
            continue;
        }
        let (set, old) = sets
            .entry(key.to_string())
            .or_insert_with(|| (Set::default(), true));
        set.key = key.to_string();
        *old &= age >= LOCK_SET_MAX_AGE_SECS;
        set.members
            .push((kind(suffix), entry.path(), suffix.to_string()));
    }
    out.idle = sets
        .into_values()
        .filter(|(set, old)| {
            *old && !set.members.iter().any(|(k, ..)| *k == Kind::Blocks)
                && set
                    .members
                    .iter()
                    .any(|(k, ..)| matches!(k, Kind::Lock | Kind::Rebuilt))
        })
        .map(|(set, _)| set)
        .collect();
    out
}

/// An exclusive lock on the file now at `path`, without creating it or moving
/// its mtime; `None` when someone holds it or it is gone.
#[cfg(unix)]
fn try_lock(path: &Path) -> Option<std::fs::File> {
    use std::os::unix::io::AsRawFd;
    let f = std::fs::File::open(path).ok()?;
    // SAFETY: flock on a valid, owned fd.
    let rc = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    (rc == 0 && crate::commands::sessions_capture::is_file_at(&f, path)).then_some(f)
}

#[cfg(not(unix))]
fn try_lock(_path: &Path) -> Option<std::fs::File> {
    None
}

fn old_enough(path: &Path, now: i64) -> bool {
    std::fs::symlink_metadata(path)
        .ok()
        .and_then(|m| age_secs(&m, now))
        .is_some_and(|age| age >= LOCK_SET_MAX_AGE_SECS)
}

fn remove(path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path).is_ok(),
        Ok(_) => std::fs::remove_file(path).is_ok(),
        Err(_) => false,
    }
}

/// Removes one idle set and returns how many entries went.
fn remove_set(dir: &Path, set: &Set, now: i64) -> usize {
    let mut held = Vec::new();
    for (k, path, _) in &set.members {
        if *k == Kind::Lock {
            match try_lock(path) {
                Some(f) => held.push(f),
                None => return 0,
            }
        }
    }
    // Looked at again under the locks: a session may have come back since the
    // listing. A shell that opens a lock file moves its mtime.
    let appeared = |suffix: &str| {
        !set.members.iter().any(|(_, _, s)| s == suffix)
            && dir.join(format!("{}.{suffix}", set.key)).exists()
    };
    if !set.members.iter().all(|(_, p, _)| old_enough(p, now))
        || LOCK_SUFFIXES.iter().any(|s| appeared(s))
        || appeared("intent")
        || appeared("cap.lockd")
    {
        return 0;
    }
    let mut n = 0;
    // The locks go after the data, so nobody new starts while data still goes.
    for wanted in [Kind::Rebuilt, Kind::Lock] {
        for (k, path, suffix) in &set.members {
            if *k == wanted && suffix != "owner" && remove(path) {
                n += 1;
            }
        }
    }
    drop(held);
    // Last: a capture that found the lock busy reads the owner to decide
    // whether to wait for it.
    for (_, path, suffix) in &set.members {
        if suffix == "owner" && old_enough(path, now) && remove(path) {
            n += 1;
        }
    }
    n
}

/// `--fix`: returns how many entries were removed.
pub(super) fn sweep(dir: &Path, now: i64) -> usize {
    let found = scan(dir, now);
    let tmp = found.empty_tmp.iter().filter(|p| remove(p)).count();
    tmp + found
        .idle
        .iter()
        .map(|s| remove_set(dir, s, now))
        .sum::<usize>()
}

/// How many entries [`sweep`] would try to remove.
pub(super) fn removable(dir: &Path, now: i64) -> usize {
    scan(dir, now).removable()
}

/// `removed` is `Some(n)` when `--fix` ran; the scan here is made after it.
pub(super) fn lock_dir_check(dir: Option<&Path>, now: i64, removed: Option<usize>) -> HookCheck {
    const ID: &str = "capture-locks";
    let Some(dir) = dir else {
        return HookCheck::skip(ID, "could not resolve the capture lock dir");
    };
    let found = scan(dir, now);
    let gone = removed.filter(|n| *n > 0);
    if found.removable() == 0 {
        let removed = gone.map_or(String::new(), |n| format!("removed {n} (--fix); "));
        return HookCheck::pass(
            ID,
            format!(
                "{removed}{} entries in {}, none idle for 30d that could go",
                found.entries,
                dir.display()
            ),
        );
    }
    let c = HookCheck::warn(
        ID,
        format!(
            "{} entries in {}: {} lock set(s) idle for more than 30d, {} empty temporary file(s)",
            found.entries,
            dir.display(),
            found.idle.len(),
            found.empty_tmp.len(),
        ),
    );
    if removed.is_some() {
        c.with_fix("--fix left them: a lock is held, or check the permissions of the directory")
    } else {
        c.with_fix("kb doctor --hooks --fix removes them")
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::CheckStatus;
    use super::*;

    const K1: &str = "aaaaaaaaaaaaaaaaaaaaaaaa";
    const K2: &str = "bbbbbbbbbbbbbbbbbbbbbbbb";
    const K3: &str = "cccccccccccccccccccccccc";

    fn put(dir: &Path, name: &str, body: &str, age: i64) {
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        let when = std::time::SystemTime::now() - std::time::Duration::from_secs(age as u64);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        v.sort();
        v
    }

    const OLD: i64 = LOCK_SET_MAX_AGE_SECS + 3_600;

    #[test]
    fn an_idle_set_loses_its_locks_and_keeps_what_a_resume_needs() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        for s in [
            "cap.lock", "lock", "reqlock", "req", "owner", "done", "landed", "seg", "seg.pend",
            "cseg", "plan", "cplan", "target", "exits",
        ] {
            put(d, &format!("{K1}.{s}"), "x", OLD);
        }
        put(d, "publish-sess.plock", "", OLD);
        let now = chrono::Utc::now().timestamp();
        assert_eq!(removable(d, now), 9);
        assert_eq!(sweep(d, now), 9);
        let kept: Vec<String> = ["cplan", "cseg", "plan", "seg", "seg.pend", "target"]
            .iter()
            .map(|s| format!("{K1}.{s}"))
            .collect();
        assert_eq!(names(d), kept);
        assert_eq!(removable(d, now), 0);
        assert_eq!(
            lock_dir_check(Some(d), now, Some(9)).status,
            CheckStatus::Pass
        );
    }

    #[test]
    fn a_fresh_member_an_intent_or_a_held_lock_keeps_the_whole_set() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        put(d, &format!("{K1}.cap.lock"), "", OLD);
        put(d, &format!("{K1}.landed"), "x", 60);
        put(d, &format!("{K2}.cap.lock"), "", OLD);
        put(d, &format!("{K2}.intent-run.7"), "{}", OLD);
        put(d, &format!("{K3}.lock"), "", OLD);
        put(d, &format!("{K3}.done"), "x", OLD);
        let held = try_lock(&d.join(format!("{K3}.lock"))).unwrap();
        let before = names(d);
        let now = chrono::Utc::now().timestamp();
        assert_eq!(sweep(d, now), 0);
        assert_eq!(names(d), before);
        drop(held);
        assert_eq!(sweep(d, now), 2);
    }

    #[test]
    fn empty_temporary_files_go_after_a_day() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        let day = EMPTY_TMP_MIN_AGE_SECS + 60;
        put(d, &format!("{K1}.seg.tmp.11"), "", day);
        put(d, &format!("{K1}.seg.pend.tmp.12"), "", day);
        put(d, &format!("{K1}.seg.tmp.13"), "row", day);
        put(d, &format!("{K2}.seg.tmp.14"), "", 60);
        put(d, &format!("{K2}.intent.tmp.15"), "", day);
        put(d, "someone-else.tmp", "", OLD);
        let now = chrono::Utc::now().timestamp();
        let c = lock_dir_check(Some(d), now, None);
        assert_eq!(c.status, CheckStatus::Warn, "{}", c.detail);
        assert!(c.detail.starts_with("6 entries"), "{}", c.detail);
        assert_eq!(sweep(d, now), 2);
        assert_eq!(names(d).len(), 4);
        assert!(names(d).contains(&"someone-else.tmp".to_string()));
    }

    #[test]
    fn the_chores_count_is_what_fix_removes() {
        let markers = tempfile::tempdir().unwrap();
        let locks = tempfile::tempdir().unwrap();
        put(markers.path(), "status-a", "x", OLD);
        put(markers.path(), "status-b", "x", 20 * 86_400);
        put(markers.path(), "chores-line-day", "x", OLD);
        put(locks.path(), &format!("{K1}.lock"), "", OLD);
        let now = chrono::Utc::now().timestamp();
        let count = |l| super::super::stale_hook_state(markers.path(), l, now);
        assert_eq!(count(Some(locks.path())), 2);
        assert_eq!(count(None), 1);
    }
}
