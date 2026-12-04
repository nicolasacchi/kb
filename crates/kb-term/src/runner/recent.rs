//! The `fs_recent` op (FILERECENT): the regular files an agent wrote in a
//! session's launch working directory since the session started.
//!
//! The root is ALWAYS the launch cwd (the `@kb_cwd` the runner recorded),
//! never a client-named path, and the start time is the `@kb_started` the
//! runner recorded at launch. Containment is the same kernel containment as
//! [`files`](crate::runner::files): the root is opened once and every
//! directory below it is opened RELATIVE to it with `openat2(2)` and
//! `RESOLVE_BENEATH | RESOLVE_NO_MAGICLINKS | RESOLVE_NO_SYMLINKS` through
//! the one opener `files` owns. There is no second containment routine and
//! no symlink is followed, inside the root either.
//!
//! **What is walked.** At most three path components deep: `a/b/c.txt` is
//! in, `a/b/c/d.txt` is out. Directories named `.git`, `node_modules` and
//! `target` are never entered, at any depth. Entries the hard denies refuse
//! ([`files::denied`]: dotenv files, key material, git objects) and names
//! that cannot be represented (not UTF-8, control characters) are omitted
//! and counted in `skipped`, as are entries that are neither a regular file
//! nor a directory (judged with an `lstat`, so a symlink, a fifo or a
//! socket is never listed and never opened).
//!
//! **What is kept.** Regular files with `mtime >= since` (unix seconds, so
//! a file written in the second the session started is kept). The answer is
//! newest first, ties by path bytewise, at most [`LS_MAX_ENTRIES`] entries;
//! `truncated` is true iff more files matched, or the scan hit
//! [`LS_SCAN_CAP`] visited entries. Only the best 500 are ever held in
//! memory, so the answer is the same however the directories are ordered
//! on disk.

use std::path::Path;

use crate::runner::files::{LS_MAX_ENTRIES, LS_SCAN_CAP};
use crate::runner::RunnerError;
use crate::wire::FsRecentData;

/// Deepest file, in path components below the root.
pub const RECENT_MAX_DEPTH: usize = 3;

/// Directory names never entered, at any depth.
pub const SKIP_DIRS: [&str; 3] = [".git", "node_modules", "target"];

/// Files under `root` modified at or after `since_unix`. Blocking: run it
/// off the async workers.
pub fn fs_recent(root: &Path, since_unix: i64) -> Result<FsRecentData, RunnerError> {
    fs_recent_capped(root, since_unix, LS_SCAN_CAP)
}

/// [`fs_recent`] with the scan cap chosen by the caller (a test seam).
pub fn fs_recent_capped(
    root: &Path,
    since_unix: i64,
    scan_cap: usize,
) -> Result<FsRecentData, RunnerError> {
    sys::walk(root, since_unix, scan_cap)
}

#[cfg(target_os = "linux")]
mod sys {
    use std::cmp::Reverse;
    use std::collections::BTreeMap;
    use std::ffi::CStr;
    use std::os::fd::{AsRawFd, OwnedFd, RawFd};
    use std::path::{Path, PathBuf};

    use super::{FsRecentData, RunnerError, LS_MAX_ENTRIES, RECENT_MAX_DEPTH, SKIP_DIRS};
    use crate::runner::files::denied;
    use crate::runner::files::sys::{errno, fstat, kind, map_open_errno, open_beneath, open_root};
    use crate::wire::FsRecentEntry;

    /// Owns a `DIR*` and closes it (and its descriptor) on drop.
    struct Dir(*mut libc::DIR);

    impl Drop for Dir {
        fn drop(&mut self) {
            // SAFETY: the pointer came from a successful `fdopendir`.
            unsafe { libc::closedir(self.0) };
        }
    }

    /// Open the directory `rel` (the root itself for `.`) beneath `rootfd`
    /// and return its descriptor plus a `DIR*` over a duplicate of it.
    fn open_dir(rootfd: RawFd, rel: &Path) -> Result<(OwnedFd, Dir), RunnerError> {
        let fd = open_beneath(rootfd, rel)?;
        let st = fstat(fd.as_raw_fd())?;
        if kind(&st) != libc::S_IFDIR {
            return Err(RunnerError::NotAFile("not a directory".to_string()));
        }
        // `fdopendir` takes ownership of the descriptor it is given; the
        // original stays ours for the per-entry `fstatat`.
        // SAFETY: `fd` is open.
        let dup = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
        if dup < 0 {
            return Err(RunnerError::Io(format!("dup failed (errno {})", errno())));
        }
        // SAFETY: `dup` is a fresh descriptor; on failure it stays ours.
        let dirp = unsafe { libc::fdopendir(dup) };
        if dirp.is_null() {
            let e = errno();
            // SAFETY: `fdopendir` failed, so `dup` was not consumed.
            unsafe { libc::close(dup) };
            return Err(map_open_errno(e));
        }
        Ok((fd, Dir(dirp)))
    }

    pub fn walk(root: &Path, since: i64, scan_cap: usize) -> Result<FsRecentData, RunnerError> {
        let rootfd = open_root(root)?;
        // Best-N retention: key = (newest first, path bytes).
        let mut keep: BTreeMap<(Reverse<i64>, Vec<u8>), FsRecentEntry> = BTreeMap::new();
        let mut truncated = false;
        let mut skipped: u32 = 0;
        let mut scanned = 0usize;
        // Directories still to list, as component vectors below the root.
        let mut pending: Vec<Vec<String>> = vec![Vec::new()];
        'dirs: while let Some(dir_comps) = pending.pop() {
            let rel: PathBuf = if dir_comps.is_empty() {
                PathBuf::from(".")
            } else {
                dir_comps.iter().collect()
            };
            let (fd, dir) = match open_dir(rootfd.as_raw_fd(), &rel) {
                Ok(d) => d,
                // The root itself must open; below it a directory that
                // vanished, was swapped for a link or is unreadable is
                // simply not listed.
                Err(e) if dir_comps.is_empty() => return Err(e),
                Err(_) => {
                    skipped += 1;
                    continue;
                }
            };
            loop {
                // SAFETY: the errno location is thread-local and always valid.
                unsafe { *libc::__errno_location() = 0 };
                // SAFETY: `dir.0` is a live `DIR*`.
                let ent = unsafe { libc::readdir(dir.0) };
                if ent.is_null() {
                    let e = errno();
                    if e != 0 {
                        return Err(RunnerError::Io(format!("readdir failed (errno {e})")));
                    }
                    break;
                }
                scanned += 1;
                if scanned > scan_cap {
                    truncated = true;
                    break 'dirs;
                }
                // SAFETY: `d_name` is a NUL-terminated name inside the entry.
                let cname = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
                let raw = cname.to_bytes();
                if raw == b"." || raw == b".." {
                    continue;
                }
                let name = match std::str::from_utf8(raw) {
                    Ok(n) if !n.chars().any(char::is_control) => n.to_string(),
                    _ => {
                        skipped += 1;
                        continue;
                    }
                };
                // SAFETY: a zeroed `stat` is a valid out-parameter.
                let mut est: libc::stat = unsafe { std::mem::zeroed() };
                // SAFETY: `fd` is the open directory, `cname` a plain name
                // (readdir never yields a slash) and `est` is writable.
                let rc = unsafe {
                    libc::fstatat(
                        fd.as_raw_fd(),
                        cname.as_ptr(),
                        &mut est,
                        libc::AT_SYMLINK_NOFOLLOW,
                    )
                };
                if rc != 0 {
                    skipped += 1;
                    continue;
                }
                let is_dir = match kind(&est) {
                    libc::S_IFDIR => true,
                    libc::S_IFREG => false,
                    _ => {
                        skipped += 1;
                        continue;
                    }
                };
                if is_dir && SKIP_DIRS.contains(&name.as_str()) {
                    continue;
                }
                let mut comps = dir_comps.clone();
                comps.push(name.clone());
                let rel_path = comps.join("/");
                if denied(Path::new(&rel_path)) {
                    skipped += 1;
                    continue;
                }
                if is_dir {
                    // A directory at depth n lists files at depth n + 1.
                    if comps.len() < RECENT_MAX_DEPTH {
                        pending.push(comps);
                    }
                    continue;
                }
                if est.st_mtime < since {
                    continue;
                }
                keep.insert(
                    (Reverse(est.st_mtime), rel_path.clone().into_bytes()),
                    FsRecentEntry {
                        path: rel_path,
                        name,
                        bytes: est.st_size.max(0) as u64,
                        mtime_unix: est.st_mtime,
                    },
                );
                if keep.len() > LS_MAX_ENTRIES {
                    keep.pop_last();
                    truncated = true;
                }
            }
        }
        Ok(FsRecentData {
            since_unix: since,
            entries: keep.into_values().collect(),
            truncated,
            skipped,
        })
    }
}

#[cfg(not(target_os = "linux"))]
mod sys {
    use std::path::Path;

    use super::{FsRecentData, RunnerError};

    pub fn walk(_root: &Path, _since: i64, _scan_cap: usize) -> Result<FsRecentData, RunnerError> {
        Err(RunnerError::Internal(
            "openat2 is unavailable on this platform; file access is refused".to_string(),
        ))
    }
}
