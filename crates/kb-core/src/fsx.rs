//! Filesystem primitives shared across modules.
//!
//! THE atomic-write implementation — sibling `<file>.tmp.<pid>.<rand>` +
//! rename + best-effort parent-dir fsync. Same-filesystem rename is atomic
//! on POSIX, so a concurrent reader (the watcher, an export walk, a GET
//! handler) sees either the old or the new complete file, never a torn
//! one. The tmp name never ends in an indexable extension (`.html`/`.md`),
//! so the watcher's `is_indexable` filter skips it.
//!
//! Grew out of three per-module copies (`review`, `meta_edit`, `config`)
//! that had drifted: config's used a FIXED tmp name (concurrent writers
//! could clobber each other's staging file) and skipped the dir fsync.
//!
//! Permissions are part of the contract: replacing a file keeps its mode, and
//! files that hold transcripts, comments, tokens or backups are created
//! owner-only (the `*_private` helpers) instead of with whatever the process
//! umask leaves.

use crate::{Error, Result};
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Mode of a new file that holds a transcript, a comment, a token or a backup.
pub const PRIVATE_FILE_MODE: u32 = 0o600;
/// Mode of a new directory that holds such files.
pub const PRIVATE_DIR_MODE: u32 = 0o700;

/// Atomically replace `path` with `bytes`, creating the parent dir. A file
/// that is already there passes its permission bits on to the new content, so
/// a save never widens a file its owner made private; a new file gets the
/// process default. For kb's own state use [`write_atomic_private`].
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    write_atomic_mode(path, bytes, None)
}

/// [`write_atomic`] for state only this user should read: a NEW file is
/// created `0600`. A file that is already there still keeps its own mode.
pub fn write_atomic_private(path: &Path, bytes: &[u8]) -> Result<()> {
    write_atomic_mode(path, bytes, Some(PRIVATE_FILE_MODE))
}

/// [`write_atomic_private`] for the few files a power cut must not empty: the
/// content is on the disk before the name points at it. It waits for the disk.
pub fn write_atomic_private_synced(path: &Path, bytes: &[u8]) -> Result<()> {
    write_atomic_with(path, bytes, Some(PRIVATE_FILE_MODE), |f| f.sync_all())
}

/// The one implementation: `new_mode` is the mode of a file that does not
/// exist yet (`None` = the process default).
pub fn write_atomic_mode(path: &Path, bytes: &[u8], new_mode: Option<u32>) -> Result<()> {
    write_atomic_with(path, bytes, new_mode, |_| Ok(()))
}

/// `settle` gets the finished staging file before it takes the name.
fn write_atomic_with(
    path: &Path,
    bytes: &[u8],
    new_mode: Option<u32>,
    settle: impl FnOnce(&std::fs::File) -> std::io::Result<()>,
) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| Error::BadRequest(format!("path {} has no parent dir", path.display())))?;
    std::fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        "{}.tmp.{}.{}",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("file"),
        std::process::id(),
        rand_suffix(),
    ));
    let mode = std::fs::metadata(path)
        .ok()
        .filter(|m| m.is_file())
        .map(|m| m.permissions().mode() & 0o777)
        .or(new_mode);
    let staged = stage(&tmp, bytes, mode).and_then(|f| settle(&f));
    if let Err(e) = staged.and_then(|()| std::fs::rename(&tmp, path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    // Best-effort parent fsync so the renamed entry survives an immediate
    // crash. Failure here is a durability hint, not a correctness problem
    // — the write itself already landed — so trace it rather than failing.
    if let Err(e) = std::fs::File::open(parent).and_then(|d| d.sync_all()) {
        tracing::debug!(
            dir = %parent.display(),
            error = %e,
            "parent-dir fsync after atomic write failed",
        );
    }
    Ok(())
}

/// Write the staging file. With an explicit `mode` it is owner-only from its
/// first byte and gets `mode` once the content is in, so the content is never
/// readable by more people than the finished file is.
fn stage(tmp: &Path, bytes: &[u8], mode: Option<u32>) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    if mode.is_some() {
        opts.mode(PRIVATE_FILE_MODE);
    }
    let mut f = opts.open(tmp)?;
    f.write_all(bytes)?;
    if let Some(m) = mode.filter(|&m| m != PRIVATE_FILE_MODE) {
        f.set_permissions(std::fs::Permissions::from_mode(m))?;
    }
    Ok(f)
}

/// Write `bytes` to `path` in place (not atomic), creating a new file `0600`.
/// For output the operator names, which may be a device or a pipe; an existing
/// file keeps its mode.
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(PRIVATE_FILE_MODE)
        .open(path)?
        .write_all(bytes)
}

/// Create `dir` and any missing parent `0700`. A directory that is already
/// there keeps its mode.
pub fn create_private_dir_all(dir: &Path) -> std::io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(PRIVATE_DIR_MODE)
        .create(dir)
}

/// Collision-avoidance suffix for staging files: subsec nanos ⊕ pid, plus a
/// per-process counter, hex. Not cryptographic — just unique enough that two
/// writers staging the same target in the same instant don't share a tmp name
/// (the staging file is created exclusively, so a shared name is an error).
fn rand_suffix() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("{:08x}{n:x}", nanos.wrapping_add(pid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_atomic_creates_parents_and_replaces_content() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("nested/deep/file.json");
        write_atomic(&target, b"one").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"one");
        write_atomic(&target, b"two").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"two");
        // No staging litter left behind.
        let leftovers: Vec<_> = std::fs::read_dir(target.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty(), "staging files left: {leftovers:?}");
    }

    /// A power cut between the two leaves the old file, whole.
    #[test]
    fn the_name_changes_only_after_the_content_was_handed_to_the_disk() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("note.json");
        write_atomic_private_synced(&target, b"old").unwrap();
        assert_eq!(mode_of(&target), 0o600);
        let failed = write_atomic_with(&target, b"new", None, |f| {
            assert_eq!(f.metadata()?.len(), 3, "all of it is written by then");
            assert_eq!(std::fs::read(&target)?, b"old");
            Err(std::io::Error::other("the disk says no"))
        });
        assert!(failed.is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        write_atomic_private_synced(&target, b"new").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
    }

    #[test]
    fn write_atomic_rejects_rootlike_path() {
        assert!(write_atomic(Path::new("/"), b"x").is_err());
    }

    /// Two writers of one file must never stage under the same name, not even
    /// in one process within one clock tick.
    #[test]
    fn staging_names_are_unique_per_write() {
        let names: std::collections::HashSet<String> = (0..1000).map(|_| rand_suffix()).collect();
        assert_eq!(names.len(), 1000);
    }

    fn mode_of(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn chmod(path: &Path, mode: u32) {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn a_save_keeps_the_mode_of_the_file_it_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("doc.html");
        std::fs::write(&target, b"one").unwrap();
        for mode in [0o600, 0o640, 0o644, 0o666] {
            chmod(&target, mode);
            write_atomic(&target, b"two").unwrap();
            assert_eq!(mode_of(&target), mode);
            write_atomic_private(&target, b"three").unwrap();
            assert_eq!(mode_of(&target), mode);
        }
        assert_eq!(std::fs::read(&target).unwrap(), b"three");
    }

    #[test]
    fn only_the_private_writer_makes_a_new_file_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("plain");
        std::fs::write(&plain, b"x").unwrap();
        let default_mode = mode_of(&plain);

        let doc = dir.path().join("doc.html");
        write_atomic(&doc, b"x").unwrap();
        assert_eq!(mode_of(&doc), default_mode);
        let state = dir.path().join("state.json");
        write_atomic_private(&state, b"x").unwrap();
        assert_eq!(mode_of(&state), 0o600);
        let out = dir.path().join("out.zip");
        write_private(&out, b"x").unwrap();
        assert_eq!(mode_of(&out), 0o600);
        chmod(&out, 0o640);
        write_private(&out, b"y").unwrap();
        assert_eq!(mode_of(&out), 0o640);
        assert_eq!(std::fs::read(&out).unwrap(), b"y");
    }

    #[test]
    fn a_new_private_dir_is_owner_only_and_an_existing_one_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        chmod(dir.path(), 0o755);
        let deep = dir.path().join("a/b");
        create_private_dir_all(&deep).unwrap();
        create_private_dir_all(&deep).unwrap();
        assert_eq!(mode_of(&deep), 0o700);
        assert_eq!(mode_of(&dir.path().join("a")), 0o700);
        assert_eq!(mode_of(dir.path()), 0o755);
    }
}
