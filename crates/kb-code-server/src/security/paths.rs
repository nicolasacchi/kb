//! SEC-13 — THE read check for working-tree content: [`ReadGate`].
//!
//! Every lane that hands a caller bytes or lines from a repository's
//! working tree asks this one gate first. It refuses a path when
//!
//! * a component is `.git` (repository metadata is never content),
//! * the secret policy denies it, in its written form OR in the form it
//!   resolves to, so neither a re-spelling (`config/./master.key`) nor an
//!   in-repo symlink (`docs/x -> ../.env`) can rename a secret, or
//! * it resolves outside the repository root.
//!
//! [`ReadGate::indexable`] is the same rule for the index, one step
//! stricter: a path with a symbolic link anywhere in it is never stored,
//! which is what the boot walk over git's own tree already does.
//!
//! # Containment
//!
//! `routes::safe_rel_path` rejects `..`, absolute paths and Windows
//! prefixes **lexically**. That is a necessary first check and it stays
//! exactly where it is — but it is not a containment proof: `repo.path
//! .join(rel)` then goes through `std::fs`, which FOLLOWS SYMLINKS. A repo
//! containing `docs/secrets -> /home/user/.ssh` (a plain file the repo
//! itself can commit, or that any agent/build script can drop into the
//! working tree) makes `?path=docs/secrets/id_rsa` a lexically-clean,
//! escape-free request that reads outside the repo.
//!
//! This module applies invariant #27's own discipline — *"stored
//! `Doc.path` is canonical; the indexer's `prepare_doc` stores
//! `paths::canonical_abs(path)` and `reconcile` walks the canonical root,
//! so symlinked source roots don't desync"* — at READ time: canonicalise
//! BOTH sides and assert the joined path is still under the root.
//!
//! # Why the deepest-existing-ancestor walk
//!
//! `Path::canonicalize` fails with `ENOENT` on a path that does not exist,
//! and "not found in the working tree" is an ordinary, expected outcome of
//! `GET /api/file` (a caller browsing a ref that has a file `HEAD` does
//! not). Canonicalising the deepest ancestor that DOES exist and appending
//! the remaining literal components gives an answer for a missing leaf
//! without ever inventing one: every symlink on the existing part is
//! resolved, and the non-existent tail cannot itself be a symlink (it does
//! not exist). A missing file therefore still reaches the caller as its
//! own honest 404 rather than being masked by a containment 403.
//!
//! # What this does NOT do
//!
//! It does not make the read TOCTOU-proof — the path could be replaced by
//! a symlink between the check and the `std::fs::read`. Closing that would
//! need `openat2(RESOLVE_BENEATH)`, a Linux-only syscall with no portable
//! wrapper in this crate's dependency graph. The threat this guard
//! addresses is a *resident* symlink (committed, or dropped by a build
//! script), not a racing attacker who already has write access to the
//! repo — and an attacker with that access can simply commit the secret.
//! Stated here so the gap is a recorded scope decision, not an oversight.

use super::secrets::{self, SecretPolicy};
use crate::git::DEFAULT_BLOB_SIZE_CAP;
use crate::routes::ApiError;
use axum::http::StatusCode;
use std::path::{Path, PathBuf};

/// `urn:kb:errors:path-outside-repo`.
pub const ERR_PATH_OUTSIDE_REPO: &str = "urn:kb:errors:path-outside-repo";

/// The lexical normal form of a repo-relative path: forward-slash
/// components with empty and `.` ones dropped. `..` and an absolute path
/// are a 400, a `.git` component the typed 403. `""` (the repo root) stays
/// `""`.
pub fn normalize_rel(rel: &str) -> Result<String, ApiError> {
    if rel.starts_with('/') || rel.split('/').any(|c| c == "..") {
        return Err(ApiError::bad_request(format!("invalid path: {rel:?}")));
    }
    if secrets::names_git_dir(rel) {
        return Err(secrets::redacted(rel, secrets::GIT_DIR_PATTERN));
    }
    let mut out = String::with_capacity(rel.len());
    for part in rel.split('/').filter(|c| !c.is_empty() && *c != ".") {
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str(part);
    }
    Ok(out)
}

/// The read check for ONE repository root under ONE secret policy — see the
/// module doc. Holds the canonicalised root, so a loop over many paths (the
/// text search) resolves it once.
pub struct ReadGate<'a> {
    root: &'a Path,
    canonical_root: PathBuf,
    policy: &'a SecretPolicy,
}

impl<'a> ReadGate<'a> {
    pub fn new(root: &'a Path, policy: &'a SecretPolicy) -> Self {
        Self {
            root,
            canonical_root: canonicalize_lenient(root),
            policy,
        }
    }

    /// The path to open for `rel`, or the typed refusal.
    ///
    /// Returns `root` joined with the normalised `rel`, not the canonical
    /// form, so downstream error messages and the mirror's own path-keyed
    /// state keep using the configured spelling of the repo root (invariant
    /// #27 canonicalises for COMPARISON; the stored/served path shape is a
    /// separate contract this guard must not change).
    pub fn admit(&self, rel: &str) -> Result<PathBuf, ApiError> {
        let named = normalize_rel(rel)?;
        let Some(real) = self.resolved(&named) else {
            return Err(outside_repo(rel));
        };
        let denied = self
            .policy
            .matched(&named)
            .or_else(|| self.policy.matched(&real.to_string_lossy()));
        if let Some(pattern) = denied {
            return Err(secrets::redacted(rel, pattern));
        }
        Ok(self.root.join(named))
    }

    /// May the index hold a row for `rel`? Only a path the policy allows
    /// and that names its file directly, with no symbolic link in any
    /// component. A dangling link counts as a link: its target may appear
    /// later.
    pub fn indexable(&self, rel: &str) -> bool {
        let Ok(named) = normalize_rel(rel) else {
            return false;
        };
        if self.policy.matched(&named).is_some() {
            return false;
        }
        let is_link = std::fs::symlink_metadata(self.canonical_root.join(&named))
            .is_ok_and(|m| m.file_type().is_symlink());
        !is_link
            && self
                .resolved(&named)
                .is_some_and(|real| real == Path::new(&named))
    }

    /// Where the normalised `named` really lives, relative to the root;
    /// `None` when that is outside it.
    fn resolved(&self, named: &str) -> Option<PathBuf> {
        let real = canonicalize_lenient(&self.canonical_root.join(named));
        match real.strip_prefix(&self.canonical_root) {
            Ok(inside) => Some(inside.to_path_buf()),
            Err(_) => None,
        }
    }
}

/// [`ReadGate::admit`] under the built-in policy floor, for the read sites
/// that hold no `AppState`. A route that returns content and does hold one
/// passes `state.secret_policy` to a [`ReadGate`] instead, so the operator's
/// `[security] secret_globs` apply too.
pub fn contained_abs_path(root: &Path, rel: &str) -> Result<PathBuf, ApiError> {
    ReadGate::new(root, secrets::builtin_policy()).admit(rel)
}

/// The bytes of the working-tree file `abs`, which [`ReadGate::admit`]
/// returned for `rel`: a regular file of at most
/// [`DEFAULT_BLOB_SIZE_CAP`] bytes, the same limit a read at a ref has.
///
/// The metadata is asked first because opening a named pipe blocks until
/// something writes to it. The read itself is bounded too: the file can
/// grow after its size was read.
pub fn read_capped(abs: &Path, rel: &str) -> Result<Vec<u8>, ApiError> {
    use std::io::Read;
    let failed = |e: std::io::Error| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ApiError::not_found(format!("{rel}: not found in the working tree"))
        } else {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("read {rel}: {e}"),
            )
        }
    };
    let meta = std::fs::metadata(abs).map_err(failed)?;
    if !meta.is_file() {
        return Err(ApiError::bad_request(format!("{rel}: not a regular file")));
    }
    let mut bytes = Vec::new();
    if meta.len() <= DEFAULT_BLOB_SIZE_CAP {
        std::fs::File::open(abs)
            .and_then(|f| f.take(DEFAULT_BLOB_SIZE_CAP + 1).read_to_end(&mut bytes))
            .map_err(failed)?;
    }
    let size = meta.len().max(bytes.len() as u64);
    if size > DEFAULT_BLOB_SIZE_CAP {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("{rel} is {size} bytes, exceeding the {DEFAULT_BLOB_SIZE_CAP}-byte cap"),
        ));
    }
    Ok(bytes)
}

/// The typed refusal — 403, `urn:kb:errors:path-outside-repo`. Names the
/// repo-relative path the caller asked for and nothing about where it
/// actually resolved to (a containment refusal must not become a
/// filesystem oracle for paths outside the repo).
pub fn outside_repo(rel: &str) -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        format!("{rel}: resolves outside the repository root"),
    )
    .with_problem_type(ERR_PATH_OUTSIDE_REPO)
}

/// `canonicalize`, degrading to the deepest existing ancestor plus the
/// literal remainder — see the module doc.
///
/// Crate-visible (not module-private) so the other containment guards
/// reuse THIS lenient semantics instead of growing a third copy:
/// `review_store::settings::contains` applies the same "canonicalise
/// both sides, then `starts_with`" discipline to the store-vs-repo
/// overlap check.
pub(crate) fn canonicalize_lenient(path: &Path) -> PathBuf {
    if let Ok(c) = path.canonicalize() {
        return c;
    }
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = path.to_path_buf();
    while let Some(parent) = cursor.parent().map(Path::to_path_buf) {
        let Some(name) = cursor.file_name().map(|n| n.to_os_string()) else {
            break;
        };
        suffix.push(name);
        if let Ok(c) = parent.canonicalize() {
            let mut out = c;
            for part in suffix.iter().rev() {
                out.push(part);
            }
            return out;
        }
        if parent.as_os_str().is_empty() {
            break;
        }
        cursor = parent;
    }
    // Nothing on the chain exists (a fully synthetic path) — the literal
    // form is the best answer available, and a containment check against a
    // canonical root will simply refuse it unless it is genuinely under it.
    path.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ordinary_relative_path_is_contained() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();
        std::fs::write(tmp.path().join("src/main.rs"), b"fn main() {}").unwrap();
        let got = contained_abs_path(tmp.path(), "src/main.rs").unwrap();
        assert_eq!(got, tmp.path().join("src/main.rs"));
    }

    #[test]
    fn a_missing_file_is_contained_so_the_route_can_404_honestly() {
        let tmp = tempfile::tempdir().unwrap();
        // No file on disk: containment must PASS (the caller gets the
        // route's own 404), not be masked by a 403.
        let got = contained_abs_path(tmp.path(), "nope/deeper/missing.rs").unwrap();
        assert_eq!(got, tmp.path().join("nope/deeper/missing.rs"));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_escape_is_refused() {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("id_rsa"), b"PRIVATE KEY").unwrap();
        let repo = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), repo.path().join("escape")).unwrap();

        let err = contained_abs_path(repo.path(), "escape/id_rsa").unwrap_err();
        assert_eq!(err.status_code(), StatusCode::FORBIDDEN);
        assert_eq!(err.problem_type(), Some(ERR_PATH_OUTSIDE_REPO));
    }

    #[test]
    fn a_working_tree_read_is_a_bounded_read_of_a_regular_file() {
        let repo = tempfile::tempdir().unwrap();
        let at = |rel: &str| repo.path().join(rel);
        std::fs::write(at("small.txt"), b"hi").unwrap();
        assert_eq!(read_capped(&at("small.txt"), "small.txt").unwrap(), b"hi");

        // Sparse, so the oversized file costs no disk.
        let big = std::fs::File::create(at("big.bin")).unwrap();
        big.set_len(DEFAULT_BLOB_SIZE_CAP + 1).unwrap();
        let status = |rel: &str| read_capped(&at(rel), rel).unwrap_err().status_code();
        assert_eq!(status("big.bin"), StatusCode::PAYLOAD_TOO_LARGE);
        big.set_len(DEFAULT_BLOB_SIZE_CAP).unwrap();
        assert!(read_capped(&at("big.bin"), "big.bin").is_ok());

        std::fs::create_dir(at("dir")).unwrap();
        assert_eq!(status("dir"), StatusCode::BAD_REQUEST);
        assert_eq!(status("missing"), StatusCode::NOT_FOUND);
    }

    fn problem(root: &Path, rel: &str) -> Option<&'static str> {
        contained_abs_path(root, rel).unwrap_err().problem_type()
    }

    #[test]
    fn a_git_component_is_refused_at_any_depth_and_in_any_case() {
        let repo = tempfile::tempdir().unwrap();
        for rel in [
            ".git/config",
            ".GIT/config",
            "./.git/config",
            "sub//.git/HEAD",
            ".git",
        ] {
            assert_eq!(
                problem(repo.path(), rel),
                Some(secrets::ERR_REDACTED_BY_POLICY),
                "{rel}"
            );
        }
        // Only a whole component counts.
        assert!(contained_abs_path(repo.path(), ".gitignore").is_ok());
        assert!(contained_abs_path(repo.path(), ".github/ci.yml").is_ok());
    }

    #[test]
    fn a_re_spelled_secret_is_still_the_same_secret() {
        let repo = tempfile::tempdir().unwrap();
        for rel in [
            ".env",
            "./.env",
            ".ENV",
            "config/./credentials/production.yml",
            "config//credentials//production.yml",
            "Config/Master.Key",
        ] {
            assert_eq!(
                problem(repo.path(), rel),
                Some(secrets::ERR_REDACTED_BY_POLICY),
                "{rel}"
            );
        }
    }

    #[test]
    fn a_dot_dot_or_absolute_path_is_a_bad_request() {
        let repo = tempfile::tempdir().unwrap();
        for rel in ["../x", "a/../b", "/etc/hostname"] {
            let err = contained_abs_path(repo.path(), rel).unwrap_err();
            assert_eq!(err.status_code(), StatusCode::BAD_REQUEST, "{rel}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_in_repo_symlink_cannot_rename_a_secret_or_reach_git_metadata() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(repo.path().join(".git")).unwrap();
        std::fs::write(repo.path().join(".git/config"), b"[core]\n").unwrap();
        std::fs::write(repo.path().join(".env"), b"TOKEN=x\n").unwrap();
        std::os::unix::fs::symlink(".env", repo.path().join("notes.txt")).unwrap();
        std::os::unix::fs::symlink(".git", repo.path().join("meta")).unwrap();
        for rel in ["notes.txt", "meta/config"] {
            assert_eq!(
                problem(repo.path(), rel),
                Some(secrets::ERR_REDACTED_BY_POLICY),
                "{rel}"
            );
        }
    }

    #[test]
    fn the_configured_policy_applies_through_a_gate() {
        let repo = tempfile::tempdir().unwrap();
        let policy = SecretPolicy::new(&["*.enc".to_string()]);
        let gate = ReadGate::new(repo.path(), &policy);
        assert!(gate.admit("vault/prod.enc").is_err());
        assert!(!gate.indexable("vault/prod.enc"));
        assert!(contained_abs_path(repo.path(), "vault/prod.enc").is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn the_index_holds_plain_paths_only() {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("notes"), b"private\n").unwrap();
        let repo = tempfile::tempdir().unwrap();
        let dir = repo.path();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.rs"), b"//").unwrap();
        std::os::unix::fs::symlink(outside.path().join("notes"), dir.join("out.txt")).unwrap();
        std::os::unix::fs::symlink("src/a.rs", dir.join("in.rs")).unwrap();
        std::os::unix::fs::symlink("src", dir.join("linked")).unwrap();
        std::os::unix::fs::symlink("nowhere", dir.join("dangling")).unwrap();

        let gate = ReadGate::new(dir, secrets::builtin_policy());
        assert!(gate.indexable("src/a.rs"));
        // Not on disk yet, or already gone: still an ordinary path.
        assert!(gate.indexable("src/new.rs"));
        for rel in [
            "out.txt",
            "in.rs",
            "linked/a.rs",
            "dangling",
            ".env",
            ".git/config",
        ] {
            assert!(!gate.indexable(rel), "{rel}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_that_stays_inside_the_repo_is_allowed() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(repo.path().join("real")).unwrap();
        std::fs::write(repo.path().join("real/app.rb"), b"# ok").unwrap();
        std::os::unix::fs::symlink(repo.path().join("real"), repo.path().join("link")).unwrap();
        assert!(contained_abs_path(repo.path(), "link/app.rb").is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_repo_root_does_not_false_positive() {
        // Invariant #27's motivating shape: the configured root is itself a
        // symlink (WSL/bind mounts). Canonicalising BOTH sides is what
        // keeps an ordinary read inside it from looking like an escape.
        let real = tempfile::tempdir().unwrap();
        std::fs::write(real.path().join("a.rs"), b"//").unwrap();
        let holder = tempfile::tempdir().unwrap();
        let link = holder.path().join("repo-link");
        std::os::unix::fs::symlink(real.path(), &link).unwrap();
        assert!(contained_abs_path(&link, "a.rs").is_ok());
    }
}
