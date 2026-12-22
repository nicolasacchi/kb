//! `GET /api/diff` (W4.2 — the reader's diff view): a single file's unified
//! diff between two refs, or one ref and the CURRENT WORKING TREE. Shells
//! out to a real `git diff` subprocess (ADR-4 — the same precedent
//! `sessiondiff::git_diff`, `blame::incremental`, and
//! `mirror::reconcile::run_git_diff` already established: shell out for
//! diff-shaped work rather than reimplementing git's own diff algorithm).
//!
//! Unlike `sessiondiff::git_diff::commit_numstat` (per-file insertion/
//! deletion COUNTS for a whole commit), this module returns the file's full
//! unified-diff TEXT (`diff --git` header + `@@` hunk headers + context/
//! added/removed lines) for exactly one path — the SPA parses that text
//! client-side into hunks for rendering (`web-code/src/lib/diff.ts`,
//! golden-tested there) rather than the server pre-structuring it into a
//! hunk array. That keeps this module a thin, directly-testable wrapper
//! (assert on substrings of the raw text, same style as
//! `sessiondiff::git_diff`'s own tests) and avoids inventing a second
//! diff-hunk JSON shape server-side.
//!
//! BLOCKING — a real subprocess spawn + synchronous stdout read. Callers
//! MUST run [`diff_file`] inside `spawn_blocking`, exactly like
//! `blame::incremental::run_streaming` and `sessiondiff::git_diff`'s own
//! docs require.
//!
//! # Why `DiffError` isn't shared with its siblings
//!
//! This crate has SIX git-subprocess wrappers, each with its own error
//! enum: this module's [`DiffError`], `checkout::CheckoutError`,
//! `blame::BlameError` (+ `blame::incremental::IncrementalError`),
//! `sessiondiff::git_diff::DiffError`, and `history::HistoryError`
//! (`mirror::reconcile`'s own subprocess call is the one exception — it
//! has no error enum at all, see that module's doc). That's a DELIBERATE
//! per-module duplication, not an oversight: each wrapper's variant set
//! tracks a genuinely different failure surface it alone has to reason
//! about — THIS one's `BadRevspec` exists because `GET /api/diff` forwards
//! caller-supplied `from`/`to` revspecs to `git diff`'s own argv (an
//! argument-injection gate no other wrapper needs in the same shape:
//! `checkout::CheckoutError::BadTarget` is the analogous guard for
//! `switch`/`checkout`'s `target`, `history::HistoryError::BadRevspec` the
//! analogous guard for `GET /api/compare`'s `from`/`to`, and
//! `history::HistoryError::NotFound` exists purely for `GET /api/commit`'s
//! "sha well-formed but unresolvable" → 404 case no sibling wrapper needs;
//! `sessiondiff::git_diff::DiffError` has no such variant at all because its
//! caller only ever feeds it shas ALREADY resolved by `join::local`, never
//! raw user input). A single shared `GitSubprocessError` would either grow
//! a union of every wrapper's variants (most callers matching on variants
//! that can never occur for them) or erase the per-route HTTP-mapping
//! precision `routes.rs`'s `From` impls rely on (e.g. this module's
//! `GitFailed` maps to 400, `checkout::CheckoutError::Dirty` maps to a
//! structured 409) — six small, self-contained enums cost far less than
//! that coupling. (The actual numstat/name-status TOKEN parsing IS shared
//! across wrapper boundaries, though — see `crate::numstat`'s module doc —
//! because that logic carries no error type of its own for this doc's
//! concern to apply to.)

use crate::git::Revspec;
use std::path::Path;
use std::process::Command;

#[derive(Debug, thiserror::Error)]
pub enum DiffError {
    #[error("failed to spawn git: {0}")]
    Spawn(std::io::Error),
    #[error("git diff failed (exit {status}): {stderr}")]
    GitFailed { status: i32, stderr: String },
    /// `from`/`to` reached here starting with `-` — passed as a raw argv
    /// entry to `git diff`, where a leading dash makes git option-parse it
    /// (e.g. `--output=<path>` writes the diff to an arbitrary file,
    /// `-U9999` is merely odd but the shape is the same) EVEN THOUGH this
    /// spawn never goes through a shell: `Command::args` hands git argv
    /// entries directly, and git's own arg parser doesn't distinguish "a
    /// caller-supplied revspec" from "an option" by position alone.
    /// `GET /api/diff` is reachable over the ordinary `auth_bearer` gate
    /// (not loopback-only), so this is rejected before the subprocess ever
    /// spawns — see `diff_file`'s doc.
    #[error("revspec must not start with '-': {0:?}")]
    BadRevspec(String),
}

pub type Result<T> = std::result::Result<T, DiffError>;

/// `git -C <repo_root> --literal-pathspecs diff -U3 <from> [<to>] -- <path>`
/// — unified diff text for one file. `to` given: `from`..`to` (both resolved
/// as git revspecs — commits, branches, tags). `to` omitted: `from` vs. the
/// CURRENT WORKING TREE (git's own one-arg-`diff` convention — mirrors
/// `GET /api/file`'s "no `ref` = working tree" default, invariant of
/// least-surprise across the reader's ref-browsing surface). Empty string
/// output means "no textual difference" between the two sides for this
/// path (identical content, or the path is absent on both) — this fn does
/// not distinguish that from "path never existed at either side"; a caller
/// that needs the distinction can check `GitRepo::blob_oid` separately. A
/// binary file's diff is git's own `Binary files a/... and b/... differ`
/// one-liner — passed through verbatim, not specially parsed.
///
/// `from`/`to` are [`Revspec`]s — the type whose only constructor is the
/// injection gate ([`crate::git::revspec`]), so a malicious revspec is
/// rejected at the ROUTE, before this fn is even reachable.
///
/// They must also name COMMITS, and `path` must be a file the caller may
/// read: git compares whatever it is given, so a blob id for `from` would
/// diff that blob against any file on disk, and a directory `path` would
/// print every file below it. `routes::diff_route` checks both; every other
/// caller passes commit ids this daemon resolved itself.
pub fn diff_file(
    repo_root: &Path,
    from: &Revspec,
    to: Option<&Revspec>,
    path: &str,
) -> Result<String> {
    diff_file_ctx(repo_root, from, to, path, 3)
}

/// [`diff_file`] with an explicit context width. `-U0` is what the
/// rebase-aware `since` derivation (`review_since`) needs: with no context
/// lines a hunk's boundaries depend only on the changed lines.
pub fn diff_file_ctx(
    repo_root: &Path,
    from: &Revspec,
    to: Option<&Revspec>,
    path: &str,
    context: u32,
) -> Result<String> {
    let unified = format!("-U{context}");
    // V70-A2 (SEC-17) — `from`/`to` arrive already validated: `Revspec`'s
    // only constructor IS the injection gate, so there is no guard to
    // forget here and no way to call this fn with a raw `String`.
    //
    // `--literal-pathspecs` keeps `path` one path rather than a glob or
    // `:(magic)`. The other flags keep the output a plain diff of the two
    // sides whatever the user's git configuration names as an external
    // diff, a textconv filter or a submodule format.
    let mut args: Vec<&str> = vec![
        "--literal-pathspecs",
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--submodule=short",
        unified.as_str(),
        from.as_str(),
    ];
    if let Some(to) = to {
        args.push(to.as_str());
    }
    // `--` before the pathspec: a path can never be re-read as a revspec.
    args.push("--");
    args.push(path);

    let output = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(&args)
        .output()
        .map_err(DiffError::Spawn)?;
    // `git diff` exits 0 (no difference) or 1 (differences found) on
    // success; anything else (128, a malformed revspec, etc.) is a real
    // failure. Mirror `sessiondiff::git_diff::run_git`'s stricter
    // `status.success()` check would reject the (extremely common) exit-1
    // "there is a diff" case, so this checks the code directly instead.
    match output.status.code() {
        Some(0) | Some(1) => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        other => Err(DiffError::GitFailed {
            status: other.unwrap_or(-1),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        }),
    }
}

/// `git -C repo_root diff --no-color -U3 <from_sha>:<from_path>
/// <to_sha>:<to_path>` — a BLOB-to-blob diff (V80-F3,
/// `review_finding_touches`'s rename branch). Unlike [`diff_file`], which
/// compares one PATH across two trees, this compares two specific BLOBS
/// directly, so it stays correct when the path itself moved between the
/// two endpoints (a single-pathspec diff across a rename shows the file as
/// wholesale deleted at the old path — see the caller's own tests for why
/// that shortcut is wrong).
///
/// `from_sha`/`to_sha` are daemon-minted (a patchset's own `tip_sha`,
/// already 40 hex characters), and `from_path`/`to_path` come from git's
/// OWN rename detection (`history::diff_files` with `-M`) rather than
/// caller input. Each combined `sha:path` token is ONE argv entry that
/// always starts with a hex digit, so it can never be read as a flag
/// regardless of what the path itself contains — the same `<oid>:<path>,
/// oid is 40 hex git itself printed` precedent `history/radar.rs`
/// documents for its own use of this shape; SEC-17's `--`-before-pathspec
/// rule is about a caller-supplied PATH reaching a bare revspec slot, and
/// neither token here is a pathspec argument at all.
pub fn diff_blob_pair(
    repo_root: &Path,
    from_sha: &str,
    from_path: &str,
    to_sha: &str,
    to_path: &str,
) -> Result<String> {
    diff_blob_pair_ctx(repo_root, from_sha, from_path, to_sha, to_path, 3)
}

/// [`diff_blob_pair`] with an explicit context width (see
/// [`diff_file_ctx`]).
pub fn diff_blob_pair_ctx(
    repo_root: &Path,
    from_sha: &str,
    from_path: &str,
    to_sha: &str,
    to_path: &str,
    context: u32,
) -> Result<String> {
    let unified = format!("-U{context}");
    let from_spec = format!("{from_sha}:{from_path}");
    let to_spec = format!("{to_sha}:{to_path}");
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args([
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            unified.as_str(),
            &from_spec,
            &to_spec,
        ])
        .output()
        .map_err(DiffError::Spawn)?;
    match output.status.code() {
        Some(0) | Some(1) => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        other => Err(DiffError::GitFailed {
            status: other.unwrap_or(-1),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        }),
    }
}

/// `git diff --no-color --no-renames -U0 <base> <tip>` — the WHOLE change
/// set of one patchset against its OWN base as one unified diff, with no
/// context lines and no rename detection (a rename reads as a delete plus
/// an add, the same way for every patchset, so a path key is stable across
/// the pair `review_since` compares). `core.quotepath=false` keeps
/// non-ASCII paths literal. Both args are daemon-minted full shas (a
/// patchset row's own `base_sha`/`tip_sha`), never caller text, and the
/// argv ends in no pathspec.
pub fn diff_range_u0(repo_root: &Path, base_sha: &str, tip_sha: &str) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args([
            "-c",
            "core.quotepath=false",
            "diff",
            "--no-color",
            "--no-renames",
            "--no-ext-diff",
            "-U0",
            base_sha,
            tip_sha,
        ])
        .output()
        .map_err(DiffError::Spawn)?;
    match output.status.code() {
        Some(0) | Some(1) => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        other => Err(DiffError::GitFailed {
            status: other.unwrap_or(-1),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        }),
    }
}

/// The ONE rename-similarity bound (percent) every rename-aware read in
/// `touched_in` uses: `review_finding_touches::resolve_path`'s
/// `git diff -M<N>%` and [`diff_range_u0_renames`] both format it, so the
/// two cannot disagree about whether a file was renamed. 50 is git's own
/// default for a bare `-M`.
pub const RENAME_SIMILARITY_PCT: u32 = 50;

/// `git diff --no-color -M<N>% -U0 <base> <tip>` — [`diff_range_u0`] with
/// rename detection ON (bounded by [`RENAME_SIMILARITY_PCT`]; no copy
/// detection). Used ONLY by `touched_in`'s rename-aware author-range read;
/// `/since` and its memo stay on the `--no-renames` reader. A rename shows
/// up as `rename from`/`rename to` lines in the file's preamble (a pure
/// rename has no hunk at all). Same argv discipline as [`diff_range_u0`]:
/// full daemon-minted shas, `core.quotepath=false`, `--no-ext-diff`, no
/// pathspec.
pub fn diff_range_u0_renames(repo_root: &Path, base_sha: &str, tip_sha: &str) -> Result<String> {
    let find_renames = format!("-M{RENAME_SIMILARITY_PCT}%");
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args([
            "-c",
            "core.quotepath=false",
            "diff",
            "--no-color",
            find_renames.as_str(),
            "--no-ext-diff",
            "-U0",
            base_sha,
            tip_sha,
        ])
        .output()
        .map_err(DiffError::Spawn)?;
    match output.status.code() {
        Some(0) | Some(1) => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        other => Err(DiffError::GitFailed {
            status: other.unwrap_or(-1),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        }),
    }
}

/// V70-A2 (SEC-17) — a `RevspecError` from a route's own
/// `Revspec::parse` folds into this module's error type, so the wire shape
/// of a rejected `?from=`/`?to=` is byte-identical to the pre-V70-A2
/// `BadRevspec` 400 the local `reject_dash_prefixed` produced. That
/// function is GONE: its predicate now lives in exactly one place
/// (`git::revspec::Revspec::parse`), which is the whole point of the
/// newtype.
impl From<crate::git::RevspecError> for DiffError {
    fn from(e: crate::git::RevspecError) -> Self {
        DiffError::BadRevspec(e.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command as StdCommand;

    /// Test-local shorthand: every fixture revspec here is a sha or a
    /// branch name this test just minted, so `parse` cannot fail.
    fn rs(s: &str) -> Revspec {
        Revspec::parse(s).expect("fixture revspec parses")
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = StdCommand::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git -C {} {:?} failed: {}",
            dir.display(),
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn git_out(dir: &Path, args: &[&str]) -> String {
        let out = StdCommand::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git runs");
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn init_repo() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["config", "user.email", "test@example.com"]);
        git(dir, &["config", "user.name", "Test"]);
        tmp
    }

    #[test]
    fn diff_range_u0_renames_reports_renames_with_zero_u0_context() {
        let tmp = init_repo();
        let dir = tmp.path();
        let body = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\n";
        std::fs::write(dir.join("a.txt"), body).unwrap();
        git(dir, &["add", "a.txt"]);
        git(dir, &["commit", "-q", "-m", "c1"]);
        let c1 = git_out(dir, &["rev-parse", "HEAD"]);
        git(dir, &["mv", "a.txt", "b.txt"]);
        std::fs::write(dir.join("b.txt"), body.replace("l3\n", "l3-edit\n")).unwrap();
        git(dir, &["add", "b.txt"]);
        git(dir, &["commit", "-q", "-m", "c2"]);
        let c2 = git_out(dir, &["rev-parse", "HEAD"]);

        let renamed = diff_range_u0_renames(dir, &c1, &c2).unwrap();
        assert!(renamed.contains("rename from a.txt"), "got: {renamed}");
        assert!(renamed.contains("rename to b.txt"), "got: {renamed}");
        assert!(
            renamed.contains("@@ -3 +3 @@"),
            "-U0 hunk header: {renamed}"
        );
        // A `-U0` body line starts with `+`/`-`/`\\`; a context line would start with a
        // space. (The hunk header's ` l2` funcname suffix is not a body line.)
        assert!(
            !renamed.lines().any(|l| l.starts_with(' ')),
            "no context lines: {renamed}"
        );

        // The `--no-renames` reader must stay exactly as it was.
        let plain = diff_range_u0(dir, &c1, &c2).unwrap();
        assert!(!plain.contains("rename from"), "got: {plain}");
    }

    #[test]
    fn diff_between_two_refs_reports_the_hunk() {
        let tmp = init_repo();
        let dir = tmp.path();
        std::fs::write(dir.join("a.txt"), "line1\nline2\nline3\n").unwrap();
        git(dir, &["add", "a.txt"]);
        git(dir, &["commit", "-q", "-m", "c1"]);
        let sha1 = git_out(dir, &["rev-parse", "HEAD"]);

        std::fs::write(dir.join("a.txt"), "line1\nCHANGED\nline3\n").unwrap();
        git(dir, &["add", "a.txt"]);
        git(dir, &["commit", "-q", "-m", "c2"]);
        let sha2 = git_out(dir, &["rev-parse", "HEAD"]);

        let diff = diff_file(dir, &rs(&sha1), Some(&rs(&sha2)), "a.txt").unwrap();
        assert!(diff.contains("@@"), "expected a hunk header, got: {diff}");
        assert!(diff.contains("-line2"), "got: {diff}");
        assert!(diff.contains("+CHANGED"), "got: {diff}");
    }

    #[test]
    fn diff_with_no_to_compares_against_the_working_tree() {
        let tmp = init_repo();
        let dir = tmp.path();
        std::fs::write(dir.join("a.txt"), "line1\n").unwrap();
        git(dir, &["add", "a.txt"]);
        git(dir, &["commit", "-q", "-m", "c1"]);
        let sha1 = git_out(dir, &["rev-parse", "HEAD"]);

        // Uncommitted working-tree edit, never staged/committed.
        std::fs::write(dir.join("a.txt"), "line1\nuncommitted\n").unwrap();

        let diff = diff_file(dir, &rs(&sha1), None, "a.txt").unwrap();
        assert!(diff.contains("+uncommitted"), "got: {diff}");
    }

    #[test]
    fn a_glob_path_names_one_file_and_not_its_siblings() {
        let tmp = init_repo();
        let dir = tmp.path();
        std::fs::write(dir.join(".env"), "TOKEN=one\n").unwrap();
        std::fs::write(dir.join("a.txt"), "line1\n").unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", "c1"]);
        let sha1 = git_out(dir, &["rev-parse", "HEAD"]);
        std::fs::write(dir.join(".env"), "TOKEN=two\n").unwrap();
        std::fs::write(dir.join("a.txt"), "line1\nline2\n").unwrap();

        for path in ["*", ".e?v", ":(top)", ":(icase).ENV"] {
            let diff = diff_file(dir, &rs(&sha1), None, path).unwrap();
            assert_eq!(diff, "", "{path:?} must match no other file");
        }
    }

    #[test]
    fn a_configured_external_diff_or_textconv_does_not_run() {
        let tmp = init_repo();
        let dir = tmp.path();
        std::fs::write(dir.join(".gitattributes"), "*.txt diff=shout\n").unwrap();
        std::fs::write(dir.join("a.txt"), "line1\n").unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", "c1"]);
        let sha1 = git_out(dir, &["rev-parse", "HEAD"]);
        std::fs::write(dir.join("a.txt"), "line2\n").unwrap();
        git(dir, &["config", "diff.external", "echo external"]);
        git(dir, &["config", "diff.shout.textconv", "echo converted"]);

        let diff = diff_file(dir, &rs(&sha1), None, "a.txt").unwrap();
        assert!(diff.contains("-line1"), "got: {diff}");
        assert!(diff.contains("+line2"), "got: {diff}");
    }

    #[test]
    fn diff_with_no_difference_is_empty() {
        let tmp = init_repo();
        let dir = tmp.path();
        std::fs::write(dir.join("a.txt"), "line1\n").unwrap();
        git(dir, &["add", "a.txt"]);
        git(dir, &["commit", "-q", "-m", "c1"]);
        let sha1 = git_out(dir, &["rev-parse", "HEAD"]);

        let diff = diff_file(dir, &rs(&sha1), None, "a.txt").unwrap();
        assert_eq!(diff, "");
    }

    #[test]
    fn diff_on_an_unresolvable_ref_errors_cleanly() {
        let tmp = init_repo();
        std::fs::write(tmp.path().join("a.txt"), "x\n").unwrap();
        git(tmp.path(), &["add", "a.txt"]);
        git(tmp.path(), &["commit", "-q", "-m", "c1"]);

        let err = diff_file(tmp.path(), &rs("deadbeefdeadbeefdead"), None, "a.txt").unwrap_err();
        assert!(matches!(err, DiffError::GitFailed { .. }));
    }

    #[test]
    fn diff_rejects_a_dash_prefixed_from_before_ever_spawning_git() {
        let tmp = init_repo();
        let dir = tmp.path();
        std::fs::write(dir.join("a.txt"), "line1\n").unwrap();
        git(dir, &["add", "a.txt"]);
        git(dir, &["commit", "-q", "-m", "c1"]);

        // A file OUTSIDE the repo — if git ever ran, `--output=<path>`
        // would be parsed as an option and this file would exist.
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("pwned.txt");
        let malicious_from = format!("--output={}", target.display());

        // V70-A2: the refusal now happens in `Revspec::parse` — the type
        // that `diff_file` takes — so git is unreachable BY CONSTRUCTION
        // rather than by a guard the fn remembers to call. The error the
        // route surfaces is the same `BadRevspec` 400 as before.
        let err: DiffError = Revspec::parse(&malicious_from).unwrap_err().into();
        assert!(matches!(err, DiffError::BadRevspec(_)), "got: {err:?}");
        assert!(
            !target.exists(),
            "git must never have spawned: {target:?} was created"
        );
    }

    #[test]
    fn diff_rejects_a_dash_prefixed_to() {
        // V70-A2: no fixture repo — `diff_file` takes `Revspec`s, so a
        // dash-prefixed `to` is refused by the CONSTRUCTOR and this test
        // has no subprocess left to guard against. The error the route
        // surfaces is the same `BadRevspec` 400 as before.
        let err: DiffError = Revspec::parse("-U9999").unwrap_err().into();
        assert!(matches!(err, DiffError::BadRevspec(_)), "got: {err:?}");
    }

    #[test]
    fn diff_reports_a_binary_file_change_without_line_content() {
        let tmp = init_repo();
        let dir = tmp.path();
        std::fs::write(dir.join("bin.dat"), [0u8, 1, 2, 0, 255]).unwrap();
        git(dir, &["add", "bin.dat"]);
        git(dir, &["commit", "-q", "-m", "c1"]);
        let sha1 = git_out(dir, &["rev-parse", "HEAD"]);

        std::fs::write(dir.join("bin.dat"), [0u8, 1, 2, 0, 254, 253]).unwrap();
        git(dir, &["add", "bin.dat"]);
        git(dir, &["commit", "-q", "-m", "c2"]);
        let sha2 = git_out(dir, &["rev-parse", "HEAD"]);

        let diff = diff_file(dir, &rs(&sha1), Some(&rs(&sha2)), "bin.dat").unwrap();
        assert!(diff.contains("Binary files"), "got: {diff}");
    }

    #[test]
    fn diff_blob_pair_compares_across_a_rename() {
        let tmp = init_repo();
        let dir = tmp.path();
        std::fs::write(dir.join("old.txt"), "line1\nline2\nline3\n").unwrap();
        git(dir, &["add", "old.txt"]);
        git(dir, &["commit", "-q", "-m", "c1"]);
        let sha1 = git_out(dir, &["rev-parse", "HEAD"]);

        git(dir, &["mv", "old.txt", "new.txt"]);
        std::fs::write(dir.join("new.txt"), "line1\nCHANGED\nline3\n").unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", "c2 rename+edit"]);
        let sha2 = git_out(dir, &["rev-parse", "HEAD"]);

        // A plain single-pathspec diff on the OLD name sees only a
        // deletion (the shortcut this fn exists to avoid) —
        let naive = diff_file(dir, &rs(&sha1), Some(&rs(&sha2)), "old.txt").unwrap();
        assert!(naive.contains("deleted file"), "got: {naive}");

        // — while the blob-to-blob form correctly diffs the SAME content
        // across the rename, reporting only the actual line change.
        let real = diff_blob_pair(dir, &sha1, "old.txt", &sha2, "new.txt").unwrap();
        assert!(real.contains("@@"), "expected a hunk header, got: {real}");
        assert!(real.contains("-line2"), "got: {real}");
        assert!(real.contains("+CHANGED"), "got: {real}");
        assert!(!real.contains("deleted file"), "got: {real}");
    }
}
