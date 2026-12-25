//! Track V — read-only git bridge + prose/raw diff engine.
//!
//! Two concerns live here, both pure + side-effect-light so the daemon, the
//! CLI, and tests share one implementation:
//!
//! 1. **Git access** — `find_git_root` (walk up for `.git`), `git_log`
//!    (`--follow` history for one file), and `git_show` (a file's bytes at a
//!    revision). All shell out to the `git` binary through [`git_command`],
//!    the ONE place that builds a git invocation for kb-core, kb-server and
//!    kb-cli: read-only, args passed as a vec (never a shell string),
//!    revisions validated as hex, and no program named by the repository's
//!    own configuration is ever run. Keeps the arrow-pinned dep graph free of
//!    `git2`/`gix`. Git being absent (no binary, not a repo, untracked file)
//!    degrades to an empty history, never an error — so the deployed container
//!    (no `.git`) falls back cleanly to index snapshots instead of surfacing a
//!    500.
//!
//! 2. **Diffing** — [`diff_lines`] turns two texts into unified-diff hunks via
//!    the `similar` crate. The "focus on text, not HTML" requirement is met by
//!    feeding it [`crate::parser::text_blocks`] output (block-structured prose)
//!    for the text view; the raw view feeds the file bytes verbatim.

use serde::Serialize;
use similar::{ChangeTag, TextDiff};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

/// Per-kb version-timeline source, parsed from `[kb.*] versions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VersionsMode {
    /// Git history when the file is tracked, else index snapshots — the
    /// default. Effectively per-file hybrid.
    #[default]
    Auto,
    /// Git commits + the working tree only.
    Git,
    /// kb index snapshots only (works without git).
    Index,
    /// Union of git commits + index snapshots, one timeline.
    Both,
    /// Feature disabled for this kb.
    Off,
}

impl VersionsMode {
    /// Parse a config string. Case-insensitive; `none`/`disabled` alias `off`.
    /// Returns `None` for an unrecognised value (the caller warns + defaults).
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "git" => Some(Self::Git),
            "index" => Some(Self::Index),
            "both" => Some(Self::Both),
            "off" | "none" | "disabled" => Some(Self::Off),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Git => "git",
            Self::Index => "index",
            Self::Both => "both",
            Self::Off => "off",
        }
    }

    /// Does this mode ever read git history? (`auto`/`git`/`both`.)
    pub fn uses_git(&self) -> bool {
        matches!(self, Self::Auto | Self::Git | Self::Both)
    }

    /// Does this mode ever read index snapshots? (`auto`/`index`/`both`.)
    /// The snapshot-capture hook gates on this so a `git`-only kb stores
    /// nothing.
    pub fn uses_index(&self) -> bool {
        matches!(self, Self::Auto | Self::Index | Self::Both)
    }
}

/// One commit that touched the artifact's file, as `git log` returns them
/// (newest first).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GitCommit {
    /// Full 40/64-hex commit hash — the revision passed back to [`git_show`].
    pub sha: String,
    /// Abbreviated hash for display.
    pub short_sha: String,
    pub author: String,
    /// Author timestamp, unix seconds.
    pub ts_unix: i64,
    /// First line of the commit message.
    pub subject: String,
}

/// Wall-clock budget of one [`git_output`] call. Generous: a cold
/// `git log --follow` on a large repository is slow, a hung one never ends.
const GIT_TIMEOUT: Duration = Duration::from_secs(60);

/// Settings on every git command line. Each one names a program git would
/// otherwise run, or a mode that runs one: the file-system monitor, the pager,
/// hooks, an external diff, and `gpg.program` through signature display.
const GIT_PROTECT: [&str; 12] = [
    "--no-pager",
    "--literal-pathspecs",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.pager=cat",
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "diff.external=",
    "-c",
    "log.showSignature=false",
];

/// Build `git -C <root> <subcommand>`, ready for the caller's own arguments.
/// EVERY git invocation in kb-core, kb-server and kb-cli starts here.
///
/// The repository may be hostile: its directory can come from a captured
/// document or a transcript. So the environment is cleared and rebuilt (no
/// home, no system or global configuration, no prompts, no optional locks),
/// `git` is looked up in absolute `PATH` entries only, the repository-level
/// configuration that names programs is overridden (`GIT_PROTECT`), the
/// diff-producing subcommands get `--no-ext-diff --no-textconv`, and a missing
/// object is never fetched (`GIT_NO_LAZY_FETCH`, plus an empty protocol list
/// for a git too old to know it). A subcommand that reads the work tree would
/// also run the repository's `filter.<name>` commands; those are listed first
/// and blanked by name.
///
/// ONE operator setting survives: `safe.directory`, from the operator's own
/// system or global configuration or the `GIT_CONFIG_*` environment, because
/// without it git refuses a repository another user owns (a bind mount). The
/// repository itself cannot supply it.
///
/// Callers validate revisions ([`is_hex_sha`]) and put paths after `--`.
pub fn git_command(root: &Path, subcommand: &str) -> Command {
    let mut config = operator_config();
    if matches!(subcommand, "blame" | "diff" | "status") {
        for key in repo_filter_keys(root) {
            let value = if key.as_encoded_bytes().ends_with(b".required") {
                "false"
            } else {
                ""
            };
            config.push((key, value.into()));
        }
    }
    let mut cmd = base_git(root, &config);
    cmd.arg(subcommand);
    if matches!(subcommand, "blame" | "diff" | "log" | "show") {
        cmd.args(["--no-ext-diff", "--no-textconv"]);
    }
    cmd
}

/// `git -C <root>` with the protective environment, arguments and `config`
/// (passed through the environment, so no key or value is ever re-parsed).
fn base_git(root: &Path, config: &[(OsString, OsString)]) -> Command {
    let mut cmd = Command::new("git");
    cmd.env_clear();
    set_absolute_path(&mut cmd);
    cmd.env("HOME", "/nonexistent")
        .env("LC_ALL", "C")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "none")
        .env("GIT_CONFIG_COUNT", config.len().to_string());
    for (i, (key, value)) in config.iter().enumerate() {
        cmd.env(format!("GIT_CONFIG_KEY_{i}"), key)
            .env(format!("GIT_CONFIG_VALUE_{i}"), value);
    }
    cmd.stdin(Stdio::null())
        .args(GIT_PROTECT)
        .arg("-C")
        .arg(root);
    cmd
}

/// Give `cmd` the process `PATH` without its relative entries, so a `git`
/// planted in the working directory is never picked up. With nothing left the
/// variable is absent (the system default path), not empty: an empty `PATH`
/// means the working directory.
fn set_absolute_path(cmd: &mut Command) {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let kept = std::env::join_paths(std::env::split_paths(&path).filter(|p| p.is_absolute()))
        .unwrap_or_default();
    if kept.is_empty() {
        cmd.env_remove("PATH");
    } else {
        cmd.env("PATH", kept);
    }
}

/// The operator's `safe.directory` entries, in git's own reading order (an
/// empty value resets the list, so order matters). Read once per process.
/// `GIT_DIR=/dev/null` keeps every repository's configuration out of the
/// answer, including one at the current directory.
fn operator_config() -> Vec<(OsString, OsString)> {
    static DIRS: OnceLock<Vec<OsString>> = OnceLock::new();
    DIRS.get_or_init(|| {
        let mut cmd = Command::new("git");
        set_absolute_path(&mut cmd);
        cmd.env("GIT_DIR", "/dev/null").stdin(Stdio::null()).args([
            "config",
            "--type=path",
            "-z",
            "--get-all",
            "safe.directory",
        ]);
        nul_separated(cmd.output())
    })
    .iter()
    .map(|dir| ("safe.directory".into(), dir.clone()))
    .collect()
}

/// Every `filter.<name>.*` key the repository's configuration defines.
/// Listing configuration runs nothing.
fn repo_filter_keys(root: &Path) -> Vec<OsString> {
    let mut cmd = base_git(root, &operator_config());
    cmd.args(["config", "-z", "--name-only", "--get-regexp", r"^filter\."]);
    nul_separated(cmd.output())
}

/// The NUL-terminated records of a successful run; none for any failure.
fn nul_separated(out: std::io::Result<Output>) -> Vec<OsString> {
    use std::os::unix::ffi::OsStrExt as _;
    let Ok(out) = out else { return Vec::new() };
    if !out.status.success() || out.stdout.is_empty() {
        return Vec::new();
    }
    let body = out.stdout.strip_suffix(b"\0").unwrap_or(&out.stdout);
    body.split(|b| *b == 0)
        .map(|v| OsStr::from_bytes(v).to_os_string())
        .collect()
}

/// Run a [`git_command`] off the async runtime's threads, killed when it
/// outlives the wall-clock budget (or when the caller goes away).
pub async fn git_output(cmd: Command) -> std::io::Result<Output> {
    let mut cmd = tokio::process::Command::from(cmd);
    cmd.kill_on_drop(true);
    match tokio::time::timeout(GIT_TIMEOUT, cmd.output()).await {
        Ok(out) => out,
        Err(_) => Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            format!("git did not finish within {}s", GIT_TIMEOUT.as_secs()),
        )),
    }
}

/// Walk up from `start` looking for a `.git` entry (a dir for a normal repo,
/// a file for a worktree/submodule). Returns the repo root, or `None` when
/// the path isn't under git. Canonicalises `start` first so `..` segments and
/// symlinks resolve before the walk. Cheap + synchronous — the daemon calls
/// it once per kb at bring-up and memoises the result on `KbContext`.
///
/// The returned root may be an *ancestor* of the kb's source dir (a corpus is
/// often a subdirectory of a larger repo), so callers compute the file's path
/// relative to THIS root for `git log`/`git show`, not the corpus-relative
/// path.
pub fn find_git_root(start: &Path) -> Option<PathBuf> {
    let mut dir = start.canonicalize().unwrap_or_else(|_| start.to_path_buf());
    loop {
        if dir.join(".git").exists() {
            return Some(dir);
        }
        if !dir.pop() {
            return None;
        }
    }
}

/// An explicit per-kb git binding (`[kb.*] git_dir` + `git_prefix`): the repo
/// root git is run against, plus where the corpus sits inside that repo. It
/// replaces the ancestor walk of [`find_git_root`] for a corpus whose mount
/// hides the repo (a bind-mounted subdirectory); stored paths, ids and
/// source slugs are untouched because only the git-side path is mapped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitBinding {
    /// Directory containing the repo's `.git`; every git call runs `git -C <root>`.
    pub root: PathBuf,
    /// The corpus directory (canonicalised) the prefix stands for.
    pub corpus: PathBuf,
    /// The corpus location inside the repo: `""` (repo root) or a clean
    /// relative path such as `docs/research`, no leading/trailing `/`.
    pub prefix: String,
}

impl GitBinding {
    /// The path of `abs` (a file under the corpus) as git knows it:
    /// `<prefix>/<abs relative to corpus>`. `None` when `abs` is outside the corpus.
    pub fn rel(&self, abs: &Path) -> Option<String> {
        let inner = abs.strip_prefix(&self.corpus).ok()?;
        let inner = inner.to_string_lossy().replace('\\', "/");
        if self.prefix.is_empty() {
            Some(inner)
        } else {
            Some(format!("{}/{}", self.prefix, inner))
        }
    }
}

/// Validate a `git_prefix`: relative, no `..`/`.` segments, no NUL, no
/// leading `/` or `\\`. Returns the normalised form (trailing `/` dropped,
/// empty segments collapsed; `""` = repo root).
pub fn normalize_git_prefix(raw: &str) -> Result<String, String> {
    if raw.contains('\0') {
        return Err("git_prefix contains a NUL byte".into());
    }
    if raw.starts_with('/') || raw.starts_with('\\') {
        return Err(format!(
            "git_prefix `{raw}` must be relative (no leading `/`)"
        ));
    }
    if raw.contains('\\') {
        return Err(format!("git_prefix `{raw}` must use `/` separators"));
    }
    let mut segs = Vec::new();
    for seg in raw.split('/') {
        match seg {
            "" => {}
            ".." | "." => {
                return Err(format!(
                    "git_prefix `{raw}` must not contain `{seg}` segments"
                ))
            }
            s => segs.push(s),
        }
    }
    Ok(segs.join("/"))
}

/// Resolve the `[kb.*] git_dir` / `git_prefix` pair against the corpus path.
/// `Ok(None)` when neither key is set (caller falls back to
/// [`find_git_root`], byte-identical to pre-binding behaviour). Errors when
/// `git_prefix` is invalid, is set without `git_dir`, or `git_dir` holds no
/// `.git`. No git command runs here and no config string is ever shelled.
pub fn bind_git(
    corpus: &Path,
    git_dir: Option<&Path>,
    git_prefix: Option<&str>,
) -> Result<Option<GitBinding>, String> {
    let prefix = git_prefix.map(normalize_git_prefix).transpose()?;
    let Some(dir) = git_dir else {
        return if prefix.is_some() {
            Err("git_prefix is set without git_dir".into())
        } else {
            Ok(None)
        };
    };
    let root = dir
        .canonicalize()
        .map_err(|e| format!("git_dir {}: {e}", dir.display()))?;
    if !root.join(".git").exists() {
        return Err(format!(
            "git_dir {} contains no `.git` (mount the repo's .git at <git_dir>/.git)",
            root.display()
        ));
    }
    let corpus = corpus
        .canonicalize()
        .unwrap_or_else(|_| corpus.to_path_buf());
    Ok(Some(GitBinding {
        root,
        corpus,
        prefix: prefix.unwrap_or_default(),
    }))
}

/// `git log --follow` for one file (path relative to `git_root`), parsed into
/// [`GitCommit`]s newest-first. Returns an empty vec — never an error — when
/// git is unavailable, the dir isn't a repo, or the file is untracked, so
/// callers degrade to index snapshots / an empty timeline instead of a 500.
pub async fn git_log(git_root: &Path, rel: &str) -> Vec<GitCommit> {
    // Unit Separator (0x1f) between fields, newline between records. Neither
    // appears in a commit subject's first line, so the split is unambiguous.
    const FMT: &str = "--format=%H%x1f%h%x1f%an%x1f%at%x1f%s";
    let mut cmd = git_command(git_root, "log");
    cmd.args(["--follow", FMT, "--"]).arg(rel);
    let output = match git_output(cmd).await {
        Ok(o) if o.status.success() => o,
        // Non-zero: not a repo, untracked path, or a repo with no commits.
        Ok(_) => return Vec::new(),
        Err(e) => {
            tracing::debug!(error = %e, "git log spawn failed; treating as no history");
            return Vec::new();
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut commits = Vec::new();
    for line in stdout.lines() {
        let mut f = line.split('\u{1f}');
        if let (Some(sha), Some(short), Some(author), Some(at), Some(subject)) =
            (f.next(), f.next(), f.next(), f.next(), f.next())
        {
            commits.push(GitCommit {
                sha: sha.to_string(),
                short_sha: short.to_string(),
                author: author.to_string(),
                ts_unix: at.parse().unwrap_or(0),
                subject: subject.to_string(),
            });
        }
    }
    commits
}

/// Read the file's bytes at a specific commit via `git show <sha>:<rel>`.
/// `sha` must be hex (4–64 chars) — anything else is rejected so a caller
/// can't smuggle a revision expression or a `git` option. Returns `Err` when
/// the blob doesn't exist at that revision or git is unavailable (the caller
/// maps it to a problem+json on the specific diff request).
pub async fn git_show(git_root: &Path, sha: &str, rel: &str) -> Result<Vec<u8>, String> {
    if !is_hex_sha(sha) {
        return Err(format!("not a commit hash: {sha:?}"));
    }
    let spec = format!("{sha}:{rel}");
    let mut cmd = git_command(git_root, "show");
    cmd.arg(&spec);
    let output = git_output(cmd)
        .await
        .map_err(|e| format!("git show: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "git show {spec}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout)
}

/// A full or abbreviated commit hash: 4 to 64 hex digits, so never an option,
/// a range or a revision expression.
pub fn is_hex_sha(s: &str) -> bool {
    (4..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The URL of a git remote (default `origin`) at `git_root`, via
/// `git remote get-url <remote>`. `None` when git is unavailable, the dir isn't
/// a repo, or the remote doesn't exist — provenance is best-effort, never fatal
/// (session export records `null` rather than failing). Used to stamp a session
/// bundle's origin + to warn on a mismatch at rehydrate. The URL is the
/// repository's own `remote.<name>.url`; `remote` follows `--`, so a name that
/// starts with `-` is a (missing) remote, never an option.
pub async fn git_remote_url(git_root: &Path, remote: &str) -> Option<String> {
    git_line(git_root, "remote", &["get-url", "--", remote]).await
}

/// The current `(branch, HEAD sha)` at `git_root` — `rev-parse --abbrev-ref
/// HEAD` + `rev-parse HEAD`. `branch` is `"HEAD"` on a detached checkout.
/// `None` when git is unavailable, the dir isn't a repo, or HEAD is unborn (a
/// fresh repo with no commit). Best-effort like [`git_remote_url`].
pub async fn git_head(git_root: &Path) -> Option<(String, String)> {
    let branch = git_line(git_root, "rev-parse", &["--abbrev-ref", "HEAD"]).await?;
    let sha = git_line(git_root, "rev-parse", &["HEAD"]).await?;
    Some((branch, sha))
}

/// Capture-time resolution of one commit sha a session's transcript detected
/// (`kb sessions capture`, W0.4). Best-effort — a missing/deleted repo, a sha
/// that's been rebased away, or a non-repo `cwd` all degrade to
/// `resolved: false` with every other field `None`/empty; this function
/// never returns an `Err`, so a capture with unresolvable git activity still
/// writes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ResolvedCommit {
    pub resolved: bool,
    /// Full 40/64-hex hash.
    pub sha_full: Option<String>,
    /// The `find_git_root` result the resolution ran against, when a repo was
    /// found at all (set even on an unresolvable sha, so the caller can tell
    /// "wrong sha" apart from "no repo").
    pub repo_root: Option<String>,
    /// The commit's TRUE subject (`%s`) — overwrites the transcript-guessed
    /// one when resolution succeeds.
    pub subject: Option<String>,
    /// `"Name <email>"` (`%an <%ae>`).
    pub author: Option<String>,
    pub parents: Option<u32>,
    /// Trailer lines verbatim (`"Key: value"`), in commit-message order —
    /// includes `Kb-Session` when W0.3's `prepare-commit-msg` hook stamped
    /// one (the exact session<->commit join source, invariant #11).
    pub trailers: Vec<String>,
}

/// Unit Separator between the fixed `%H%x1f%s%x1f%an <%ae>%x1f%P` fields,
/// Record Separator before the free-form (possibly multi-line) trailers
/// block — neither appears in a subject/author/trailer line, so the split is
/// unambiguous even when a trailer value is empty.
const COMMIT_FIELDS: &str = "%H%x1f%s%x1f%an <%ae>%x1f%P%x1e%(trailers:only,unfold)";

/// Read one [`COMMIT_FIELDS`] record. `None` when it is not one (`git show`
/// also prints trees and blobs, which ignore the format).
fn parse_commit(record: &str, root: &str) -> Option<ResolvedCommit> {
    let (head, trailers) = record.split_once('\u{1e}').unwrap_or((record, ""));
    let mut f = head.split('\u{1f}');
    let (sha_full, subject, author, parents) = (f.next()?, f.next()?, f.next()?, f.next()?);
    Some(ResolvedCommit {
        resolved: true,
        sha_full: Some(sha_full.to_string()),
        repo_root: Some(root.to_string()),
        subject: (!subject.is_empty()).then(|| subject.to_string()),
        author: (!author.is_empty()).then(|| author.to_string()),
        parents: Some(parents.split_whitespace().count() as u32),
        trailers: trailers
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect(),
    })
}

/// Resolve one detected commit sha via `git -C <cwd's repo root> show -s
/// <sha>`. `sha` need not be full (`git show` resolves any unambiguous
/// prefix); rejected outright when it isn't a plausible hex token
/// (`is_hex_sha`), so a caller can't smuggle a revision expression or a `git`
/// option through the transcript-detected string. For several shas of one
/// repo use [`resolve_commits`].
pub async fn resolve_commit(cwd: &Path, sha: &str) -> ResolvedCommit {
    if !is_hex_sha(sha) {
        return ResolvedCommit::default();
    }
    match find_git_root(cwd) {
        Some(root) => resolve_at(&root, sha).await,
        None => ResolvedCommit::default(),
    }
}

/// [`resolve_commit`] for a validated `sha` in a known repo root.
async fn resolve_at(root: &Path, sha: &str) -> ResolvedCommit {
    let repo = root.to_string_lossy();
    let mut cmd = git_command(root, "show");
    cmd.args(["-s", &format!("--format={COMMIT_FIELDS}"), sha, "--"]);
    let resolved = match git_output(cmd).await {
        Ok(o) if o.status.success() => parse_commit(&String::from_utf8_lossy(&o.stdout), &repo),
        // Non-zero: sha unresolvable (rebased away, ambiguous, never existed).
        Ok(_) => None,
        Err(e) => {
            tracing::debug!(error = %e, sha, "git show spawn failed; treating as unresolved");
            None
        }
    };
    resolved.unwrap_or_else(|| ResolvedCommit {
        repo_root: Some(repo.to_string()),
        ..Default::default()
    })
}

/// [`resolve_commit`] for many shas of one repo, with the same answers in the
/// same order. ONE `git show -s` covers every sha it can; a sha that call did
/// not answer for (missing, not a commit, or the whole call failed) is asked
/// for on its own.
pub async fn resolve_commits(cwd: &Path, shas: &[&str]) -> Vec<ResolvedCommit> {
    let mut wanted: Vec<&str> = shas.iter().copied().filter(|s| is_hex_sha(s)).collect();
    wanted.sort_unstable();
    wanted.dedup();
    let mut found = std::collections::HashMap::with_capacity(wanted.len());
    if !wanted.is_empty() {
        if let Some(root) = find_git_root(cwd) {
            let records = if wanted.len() > 1 {
                show_commits(&root, &wanted).await.unwrap_or_default()
            } else {
                Vec::new()
            };
            for sha in wanted {
                let commit = match record_for(&records, sha) {
                    Some(r) => r.clone(),
                    None => resolve_at(&root, sha).await,
                };
                found.insert(sha, commit);
            }
        }
    }
    shas.iter()
        .map(|sha| found.get(sha).cloned().unwrap_or_default())
        .collect()
}

/// The records of one `git show -s` over `shas` (validated hex). Git prints a
/// commit once however often it is named and leaves out a name it does not
/// know. `None` when git failed or printed anything but whole records.
async fn show_commits(root: &Path, shas: &[&str]) -> Option<Vec<ResolvedCommit>> {
    let mut cmd = git_command(root, "show");
    cmd.args(["-s", "--ignore-missing"])
        .arg(format!("--format=%x1d{COMMIT_FIELDS}%x1d"))
        .args(shas)
        .arg("--");
    let output = git_output(cmd).await.ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let repo = root.to_string_lossy();
    // Group Separators come in pairs around each record, with only line ends
    // outside them. A tree, a tag or a message that holds the separator breaks
    // that shape, and then no record is trusted.
    let mut parts = stdout.split('\u{1d}');
    let mut records = Vec::with_capacity(shas.len());
    loop {
        if !parts.next()?.trim().is_empty() {
            return None;
        }
        let Some(record) = parts.next() else {
            return Some(records);
        };
        records.push(parse_commit(record, &repo)?);
    }
}

/// The record `sha` (full or abbreviated) names; `None` when there is none or
/// when two different ones claim it.
fn record_for<'a>(records: &'a [ResolvedCommit], sha: &str) -> Option<&'a ResolvedCommit> {
    let prefix = sha.to_ascii_lowercase();
    let mut hits = records.iter().filter(|r| {
        r.sha_full
            .as_deref()
            .is_some_and(|full| full.starts_with(&prefix))
    });
    let first = hits.next()?;
    hits.all(|r| r == first).then_some(first)
}

/// MI-W4.6 — one file a commit touched, plus a best-effort "has anything
/// touched it again since" signal for the provenance thread's staleness
/// badge ("source file last touched Nd ago").
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TouchedFile {
    /// Path relative to the repo root, unquoted.
    pub path: String,
    /// Unix seconds of the most recent commit that touched `path`, at or
    /// after `sha` — either a LATER commit (when `changed_since` is
    /// `true`), or `sha`'s own commit time (when it's `false`). `None`
    /// when git couldn't answer (see [`commit_touched_files`]).
    pub last_touched_unix: Option<i64>,
    /// `true` when some commit strictly after `sha` also touched `path`
    /// (`git log <sha>..HEAD -- <path>` is non-empty). `None` — not
    /// `false` — when the answer is unknown (repo missing, sha
    /// unresolvable), so a caller never mistakes "couldn't check" for
    /// "confirmed unchanged".
    pub changed_since: Option<bool>,
}

/// Default cap on how many of a commit's touched files [`commit_touched_files`]
/// resolves staleness for — an on-demand provenance panel, not a list read on
/// every row, but still bounded against a commit that rewrote thousands of
/// files.
pub const TOUCHED_FILES_CAP: usize = 25;

/// The paths `sha` touched, relative to the repo root and unquoted, in
/// `git show`'s own order. Empty when git cannot answer.
pub async fn commit_paths(git_root: &Path, sha: &str) -> Vec<String> {
    if !is_hex_sha(sha) {
        return Vec::new();
    }
    let mut names = git_command(git_root, "show");
    // `-z`: names come back as they are, never quoted.
    names
        .args(["--name-only", "-z", "--pretty=format:"])
        .arg(sha);
    match git_output(names).await {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .split('\0')
            .map(|l| l.trim_start_matches('\n'))
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

/// The files `sha` touched ([`commit_paths`]), each annotated with
/// [`TouchedFile::changed_since`]/`last_touched_unix` (one extra `git log`
/// call per file, capped at `cap`). Returns `(files, truncated)` —
/// `truncated` is `true` when the commit touched more than `cap` files (only
/// the first `cap`, in `git show`'s own order, are resolved). Best-effort
/// throughout: an unresolvable `sha`, a missing/deleted repo, or git being
/// absent all degrade to `(Vec::new(), false)` rather than an error — this
/// backs a UI affordance, never a hard dependency.
pub async fn commit_touched_files(
    git_root: &Path,
    sha: &str,
    cap: usize,
) -> (Vec<TouchedFile>, bool) {
    let paths = commit_paths(git_root, sha).await;
    if paths.is_empty() {
        return (Vec::new(), false);
    }
    // The commit's OWN time — used as `last_touched_unix` for a file nothing
    // has touched again since. `None` (repo/sha unresolvable) propagates to
    // every file's `changed_since`/`last_touched_unix` staying `None` below,
    // never a wrong-but-present timestamp.
    let commit_ts: Option<i64> = git_line(git_root, "show", &["-s", "--format=%ct", sha])
        .await
        .and_then(|s| s.parse().ok());

    let truncated = paths.len() > cap;

    let mut files = Vec::with_capacity(paths.len().min(cap));
    for path in paths.into_iter().take(cap) {
        let range = format!("{sha}..HEAD");
        let mut since = git_command(git_root, "log");
        since.args(["--format=%ct", &range, "--"]).arg(&path);
        let (last_touched_unix, changed_since) = match git_output(since).await {
            Ok(o) if o.status.success() => {
                let stdout = String::from_utf8_lossy(&o.stdout);
                match stdout.lines().next() {
                    Some(first) => (first.parse::<i64>().ok(), Some(true)),
                    None => (commit_ts, Some(false)),
                }
            }
            _ => (None, None),
        };
        files.push(TouchedFile {
            path,
            last_touched_unix,
            changed_since,
        });
    }
    (files, truncated)
}

/// Run a read-only `git -C <root> <subcommand> <args…>` and return its trimmed
/// stdout, or `None` on any failure / empty output.
async fn git_line(git_root: &Path, subcommand: &str, args: &[&str]) -> Option<String> {
    let mut cmd = git_command(git_root, subcommand);
    cmd.args(args);
    let out = git_output(cmd).await.ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// Ensure a non-empty text ends with `\n` so `TextDiff::from_lines` treats its
/// final line the same whether or not more lines follow.
fn with_trailing_newline(s: &str) -> std::borrow::Cow<'_, str> {
    if s.is_empty() || s.ends_with('\n') {
        std::borrow::Cow::Borrowed(s)
    } else {
        std::borrow::Cow::Owned(format!("{s}\n"))
    }
}

// --- Diffing -----------------------------------------------------------------

/// Change kind for a single diff line.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffTag {
    /// Unchanged context line.
    Equal,
    /// Present only in the new text.
    Insert,
    /// Present only in the old text.
    Delete,
}

/// One line inside a [`DiffHunk`].
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiffLine {
    pub tag: DiffTag,
    /// 1-based line number in the OLD text (`None` for inserted lines).
    pub old_lineno: Option<usize>,
    /// 1-based line number in the NEW text (`None` for deleted lines).
    pub new_lineno: Option<usize>,
    pub text: String,
}

/// A contiguous run of changed lines plus a few lines of surrounding context,
/// like a unified-diff hunk.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiffHunk {
    /// 1-based first OLD-text line number covered by this hunk.
    pub old_start: usize,
    /// 1-based first NEW-text line number covered by this hunk.
    pub new_start: usize,
    pub lines: Vec<DiffLine>,
}

/// Unchanged context lines kept around each change.
const DIFF_CONTEXT: usize = 3;

/// Line-level diff of two texts, grouped into unified-diff hunks with
/// [`DIFF_CONTEXT`] lines of context. An **empty result means the texts are
/// identical** — which is exactly how a markup-only HTML change reads once
/// both sides are reduced to prose via [`crate::parser::text_blocks`].
pub fn diff_lines(old: &str, new: &str) -> Vec<DiffHunk> {
    // Normalise a trailing newline on both sides first: `from_lines` keeps
    // line endings, so a shorter text's last line ("x") would otherwise
    // mismatch the same line once it's mid-document ("x\n") — a spurious
    // delete+insert when a line is appended after it (caught dogfooding).
    let old_n = with_trailing_newline(old);
    let new_n = with_trailing_newline(new);
    let diff = TextDiff::from_lines(old_n.as_ref(), new_n.as_ref());
    let mut hunks = Vec::new();
    for group in diff.grouped_ops(DIFF_CONTEXT) {
        if group.is_empty() {
            continue;
        }
        let mut lines = Vec::new();
        let mut old_start = None;
        let mut new_start = None;
        for op in &group {
            for change in diff.iter_changes(op) {
                let old_i = change.old_index();
                let new_i = change.new_index();
                if old_start.is_none() {
                    old_start = old_i;
                }
                if new_start.is_none() {
                    new_start = new_i;
                }
                let tag = match change.tag() {
                    ChangeTag::Equal => DiffTag::Equal,
                    ChangeTag::Insert => DiffTag::Insert,
                    ChangeTag::Delete => DiffTag::Delete,
                };
                lines.push(DiffLine {
                    tag,
                    old_lineno: old_i.map(|i| i + 1),
                    new_lineno: new_i.map(|i| i + 1),
                    text: change.value().trim_end_matches(['\r', '\n']).to_string(),
                });
            }
        }
        hunks.push(DiffHunk {
            old_start: old_start.map(|i| i + 1).unwrap_or(1),
            new_start: new_start.map(|i| i + 1).unwrap_or(1),
            lines,
        });
    }
    hunks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::text_blocks;

    #[test]
    fn versions_mode_parse_and_roundtrip() {
        assert_eq!(VersionsMode::parse("auto"), Some(VersionsMode::Auto));
        assert_eq!(VersionsMode::parse("GIT"), Some(VersionsMode::Git));
        assert_eq!(VersionsMode::parse(" both "), Some(VersionsMode::Both));
        assert_eq!(VersionsMode::parse("index"), Some(VersionsMode::Index));
        assert_eq!(VersionsMode::parse("off"), Some(VersionsMode::Off));
        assert_eq!(VersionsMode::parse("none"), Some(VersionsMode::Off));
        assert_eq!(VersionsMode::parse("bogus"), None);
        assert_eq!(VersionsMode::default(), VersionsMode::Auto);
        assert_eq!(VersionsMode::Both.as_str(), "both");
        assert!(VersionsMode::Auto.uses_git() && VersionsMode::Auto.uses_index());
        assert!(VersionsMode::Git.uses_git() && !VersionsMode::Git.uses_index());
        assert!(!VersionsMode::Index.uses_git() && VersionsMode::Index.uses_index());
        assert!(!VersionsMode::Off.uses_git() && !VersionsMode::Off.uses_index());
    }

    #[test]
    fn is_hex_sha_accepts_only_hex() {
        assert!(is_hex_sha("9d3db99"));
        assert!(is_hex_sha(&"a".repeat(40)));
        assert!(!is_hex_sha("HEAD"));
        assert!(!is_hex_sha("9d3db99; rm -rf /"));
        assert!(!is_hex_sha("abc")); // too short (<4)
        assert!(!is_hex_sha(""));
    }

    #[test]
    fn find_git_root_walks_up_to_ancestor() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        std::fs::create_dir(root.join(".git")).unwrap();
        let sub = root.join("corpus/canon");
        std::fs::create_dir_all(&sub).unwrap();
        assert_eq!(find_git_root(&sub), Some(root.clone()));
        assert_eq!(find_git_root(&root), Some(root));
    }

    #[test]
    fn git_prefix_validation() {
        assert_eq!(
            normalize_git_prefix("docs/research").unwrap(),
            "docs/research"
        );
        assert_eq!(
            normalize_git_prefix("docs//research/").unwrap(),
            "docs/research"
        );
        assert_eq!(normalize_git_prefix("").unwrap(), "");
        for bad in ["/abs", "../up", "a/../b", "a/./b", "a\\b", "a\0b", "."] {
            assert!(
                normalize_git_prefix(bad).is_err(),
                "{bad:?} must be rejected"
            );
        }
    }

    #[test]
    fn bind_git_requires_dot_git_and_pairs_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let corpus = tmp.path().join("c");
        std::fs::create_dir_all(&corpus).unwrap();
        assert_eq!(bind_git(&corpus, None, None).unwrap(), None);
        assert!(
            bind_git(&corpus, None, Some("docs")).is_err(),
            "prefix needs git_dir"
        );
        assert!(
            bind_git(&corpus, Some(tmp.path()), None).is_err(),
            "no .git inside"
        );
        std::fs::create_dir(tmp.path().join(".git")).unwrap();
        assert!(bind_git(&corpus, Some(tmp.path()), Some("../x")).is_err());
        let b = bind_git(&corpus, Some(tmp.path()), Some("docs/research/"))
            .unwrap()
            .unwrap();
        assert_eq!(b.prefix, "docs/research");
        let f = b.corpus.join("sub/a.html");
        assert_eq!(b.rel(&f).as_deref(), Some("docs/research/sub/a.html"));
        assert_eq!(b.rel(Path::new("/elsewhere/a.html")), None);
        let b0 = bind_git(&corpus, Some(tmp.path()), None).unwrap().unwrap();
        assert_eq!(b0.rel(&f).as_deref(), Some("sub/a.html"));
    }

    #[test]
    fn find_git_root_none_outside_repo() {
        let tmp = tempfile::tempdir().unwrap();
        // A tempdir under /tmp is not itself a repo; /tmp has no .git either.
        assert_eq!(find_git_root(tmp.path()), None);
    }

    #[test]
    fn markup_only_change_yields_empty_prose_diff() {
        // Same words, different tags/attributes/whitespace → identical prose
        // → no diff. This is the "focus on text, not HTML code" guarantee.
        let a = text_blocks("<body><p>Hello world</p></body>");
        let b = text_blocks(r#"<body><div class="wrap"><p>Hello   world</p></div></body>"#);
        assert_eq!(a, b);
        assert!(diff_lines(&a, &b).is_empty());
    }

    #[test]
    fn prose_change_yields_diff_lines() {
        let a = text_blocks("<body><p>Hello world</p><p>second line</p></body>");
        let b = text_blocks("<body><p>Hello there</p><p>second line</p></body>");
        let hunks = diff_lines(&a, &b);
        assert!(!hunks.is_empty());
        let lines: Vec<&DiffLine> = hunks.iter().flat_map(|h| &h.lines).collect();
        assert!(lines
            .iter()
            .any(|l| l.tag == DiffTag::Delete && l.text.contains("Hello world")));
        assert!(lines
            .iter()
            .any(|l| l.tag == DiffTag::Insert && l.text.contains("Hello there")));
        // The unchanged paragraph is carried as context.
        assert!(lines
            .iter()
            .any(|l| l.tag == DiffTag::Equal && l.text.contains("second line")));
    }

    #[test]
    fn diff_lines_pure_insert_from_empty() {
        let hunks = diff_lines("", "new line one\nnew line two");
        let inserts: usize = hunks
            .iter()
            .flat_map(|h| &h.lines)
            .filter(|l| l.tag == DiffTag::Insert)
            .count();
        assert_eq!(inserts, 2);
    }

    #[test]
    fn appended_line_keeps_prior_line_as_context() {
        // Appending a line must not re-emit the previous last line as a
        // delete+insert — the trailing-newline normalisation. (Regression
        // for the dogfood finding.)
        let hunks = diff_lines("Title\nFirst para.", "Title\nFirst para.\nSecond para.");
        let lines: Vec<&DiffLine> = hunks.iter().flat_map(|h| &h.lines).collect();
        assert_eq!(
            lines.iter().filter(|l| l.tag == DiffTag::Delete).count(),
            0,
            "no deletes when only appending: {lines:?}"
        );
        let inserts: Vec<&&DiffLine> = lines.iter().filter(|l| l.tag == DiffTag::Insert).collect();
        assert_eq!(inserts.len(), 1);
        assert!(inserts[0].text.contains("Second para."));
        assert!(lines
            .iter()
            .any(|l| l.tag == DiffTag::Equal && l.text == "First para."));
    }

    // --- Git integration (uses the real `git` binary, present in dev/CI) ---

    fn run_git(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.email=test@kb",
                "-c",
                "user.name=kb-test",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .status()
            .expect("git runs");
        assert!(status.success(), "git {args:?} failed");
    }

    /// A repository whose own configuration names `script` everywhere git
    /// would run a program: pager, external diff, text conversion, clean
    /// filter, file-system monitor, signature check, hooks, and the transport
    /// a missing object is fetched through. HEAD is a signed commit. The
    /// script records that it ran in `marker`. Returns HEAD.
    fn hostile_repo(dir: &Path, root: &Path, marker: &Path) -> String {
        std::fs::create_dir(root).unwrap();
        run_git(root, &["init", "-q"]);
        std::fs::write(root.join(".gitattributes"), "*.txt diff=evil filter=evil\n").unwrap();
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        run_git(root, &["add", "."]);
        run_git(root, &["commit", "-q", "-m", "signed"]);

        let script = dir.join("ran.sh");
        // Written by a child, so no writable descriptor of ours can be open
        // when the script is executed. The last step replaces HEAD with a
        // signed copy of itself.
        let status = std::process::Command::new("sh")
            .arg("-ec")
            .arg(
                r#"
printf '#!/bin/sh\necho "$0 $*" >> "%s"\nexit 1\n' "$2" > "$1"
chmod 755 "$1"
cd "$3"
sha=$(git cat-file commit HEAD | awk '
  /^committer / && !done { print; print "gpgsig -----BEGIN PGP SIGNATURE-----"; print " "; print " x"; print " -----END PGP SIGNATURE-----"; done = 1; next }
  { print }' | git hash-object -t commit -w --stdin)
git update-ref HEAD "$sha"
"#,
            )
            .arg("sh")
            .arg(&script)
            .arg(marker)
            .arg(root)
            .status()
            .unwrap();
        assert!(status.success());
        let head = std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        let head = String::from_utf8(head.stdout).unwrap().trim().to_string();

        let script = script.to_str().unwrap();
        let transport = format!("ext::{script}");
        for (key, value) in [
            ("core.pager", script),
            ("core.fsmonitor", script),
            ("core.hooksPath", dir.to_str().unwrap()),
            ("diff.external", script),
            ("diff.evil.command", script),
            ("diff.evil.textconv", script),
            ("filter.evil.clean", script),
            ("filter.evil.required", "true"),
            ("log.showSignature", "true"),
            ("gpg.program", script),
            ("remote.origin.url", transport.as_str()),
            ("remote.origin.promisor", "true"),
            ("protocol.ext.allow", "always"),
            ("core.repositoryformatversion", "1"),
            ("extensions.partialClone", "origin"),
        ] {
            run_git(root, &["config", key, value]);
        }
        // Make the work tree differ from the index, so a reader of the work
        // tree has to look at the file.
        std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
        head
    }

    #[tokio::test]
    async fn no_git_call_runs_a_program_the_repository_names() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let root = dir.join("repo");
        let marker = dir.join("marker");
        let head = hostile_repo(&dir, &root, &marker);

        let log = git_log(&root, "a.txt").await;
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].sha, head);
        assert_eq!(git_show(&root, &head, "a.txt").await.unwrap(), b"one\n");
        assert_eq!(git_head(&root).await.unwrap().1, head);
        assert!(git_remote_url(&root, "origin")
            .await
            .unwrap()
            .starts_with("ext::"));
        let resolved = resolve_commit(&root, &head).await;
        assert!(resolved.resolved);
        assert_eq!(resolved.subject.as_deref(), Some("signed"));
        // A commit this repository does not have must not be fetched.
        let missing = "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef";
        assert!(!resolve_commit(&root, missing).await.resolved);
        let (files, _) = commit_touched_files(&root, &head, TOUCHED_FILES_CAP).await;
        assert_eq!(files.len(), 2, "{files:?}");
        assert!(files.iter().all(|f| f.changed_since == Some(false)));
        for (subcommand, args) in [
            ("blame", vec!["--porcelain", "--", "a.txt"]),
            ("diff", vec!["HEAD", "--", "a.txt"]),
            ("status", vec!["--porcelain"]),
            ("log", vec!["-p", "--", "a.txt"]),
        ] {
            let mut cmd = git_command(&root, subcommand);
            cmd.args(args);
            let out = git_output(cmd).await.unwrap();
            assert!(
                out.status.success() && !out.stdout.is_empty(),
                "git {subcommand}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        assert!(
            !marker.exists(),
            "a program named by the repository ran: {}",
            std::fs::read_to_string(&marker).unwrap_or_default()
        );

        // The fixture is live: plain git, same commit, does run it.
        let _ = std::process::Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["show", "-s", "--format=%H", &head])
            .output()
            .unwrap();
        assert!(marker.exists(), "the hostile configuration is inert");
    }

    #[tokio::test]
    async fn a_name_that_looks_like_an_option_is_never_one() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        run_git(&root, &["init", "-q"]);
        std::fs::write(root.join("a.txt"), "one").unwrap();
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "-q", "-m", "first"]);
        let out = root.join("written");
        let name = format!("--output={}", out.display());

        assert_eq!(
            resolve_commit(&root, &name).await,
            ResolvedCommit::default()
        );
        assert!(git_show(&root, &name, "a.txt").await.is_err());
        assert!(commit_touched_files(&root, &name, 5).await.0.is_empty());
        assert!(git_log(&root, &name).await.is_empty());
        assert!(git_remote_url(&root, &name).await.is_none());
        assert!(!out.exists());
    }

    /// Pathspec magic in a file name is just a file name.
    #[tokio::test]
    async fn a_file_name_is_never_read_as_a_pathspec() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        run_git(&root, &["init", "-q"]);
        std::fs::write(root.join("a.html"), "one").unwrap();
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "-q", "-m", "first"]);
        assert_eq!(git_log(&root, "a.html").await.len(), 1);
        for magic in ["*.html", ":(glob)**", ":/"] {
            assert!(git_log(&root, magic).await.is_empty(), "{magic}");
        }
    }

    #[tokio::test]
    async fn commit_touched_files_names_a_non_ascii_path_as_it_is() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        run_git(&root, &["init", "-q"]);
        std::fs::write(root.join("caff\u{e8}.txt"), "one").unwrap();
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "-q", "-m", "first"]);
        let first = git_head(&root).await.unwrap().1;
        std::fs::write(root.join("caff\u{e8}.txt"), "two").unwrap();
        run_git(&root, &["commit", "-qam", "second"]);
        let (files, _) = commit_touched_files(&root, &first, 5).await;
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "caff\u{e8}.txt");
        assert_eq!(files[0].changed_since, Some(true));
    }

    #[tokio::test]
    async fn git_log_and_show_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        run_git(root, &["init", "-q"]);

        let file = root.join("doc.html");
        std::fs::write(&file, "<body><p>Version one</p></body>").unwrap();
        run_git(root, &["add", "doc.html"]);
        run_git(root, &["commit", "-q", "-m", "first"]);

        std::fs::write(&file, "<body><p>Version two</p></body>").unwrap();
        run_git(root, &["add", "doc.html"]);
        run_git(root, &["commit", "-q", "-m", "second"]);

        let log = git_log(root, "doc.html").await;
        assert_eq!(log.len(), 2, "two commits touched the file");
        assert_eq!(log[0].subject, "second", "newest first");
        assert_eq!(log[1].subject, "first");
        assert_eq!(log[0].author, "kb-test");
        assert!(log[0].ts_unix > 0);

        let old_bytes = git_show(root, &log[1].sha, "doc.html").await.unwrap();
        assert_eq!(
            String::from_utf8_lossy(&old_bytes),
            "<body><p>Version one</p></body>"
        );

        // A prose diff between the two committed revisions shows the change.
        let old_prose = text_blocks(&String::from_utf8_lossy(&old_bytes));
        let new_prose = text_blocks("<body><p>Version two</p></body>");
        assert!(!diff_lines(&old_prose, &new_prose).is_empty());
    }

    #[tokio::test]
    async fn git_log_empty_for_non_repo() {
        let tmp = tempfile::tempdir().unwrap();
        // Not a git repo → empty history, not an error.
        assert!(git_log(tmp.path(), "whatever.html").await.is_empty());
    }

    #[tokio::test]
    async fn git_show_rejects_non_hex_revision() {
        let tmp = tempfile::tempdir().unwrap();
        let err = git_show(tmp.path(), "HEAD", "doc.html").await.unwrap_err();
        assert!(err.contains("not a commit hash"));
    }

    #[tokio::test]
    async fn git_head_and_remote_url_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        run_git(root, &["init", "-q"]);
        run_git(
            root,
            &["remote", "add", "origin", "https://example.com/x.git"],
        );
        // Unborn HEAD (no commit yet) → `rev-parse HEAD` fails → None.
        assert!(git_head(root).await.is_none());

        std::fs::write(root.join("f.txt"), "x").unwrap();
        run_git(root, &["add", "f.txt"]);
        run_git(root, &["commit", "-q", "-m", "first"]);

        let (branch, sha) = git_head(root).await.expect("head after a commit");
        assert!(!branch.is_empty(), "branch name resolved");
        assert!(is_hex_sha(&sha), "HEAD is a hex sha: {sha}");

        assert_eq!(
            git_remote_url(root, "origin").await.as_deref(),
            Some("https://example.com/x.git")
        );
        // A missing remote → None, not an error.
        assert!(git_remote_url(root, "upstream").await.is_none());
        // A non-repo dir → None for both.
        let empty = tempfile::tempdir().unwrap();
        assert!(git_head(empty.path()).await.is_none());
        assert!(git_remote_url(empty.path(), "origin").await.is_none());
    }

    // --- resolve_commit (W0.4) ---------------------------------------------

    #[tokio::test]
    async fn resolve_commit_recovers_full_sha_subject_author_parents_trailers() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        run_git(&root, &["init", "-q"]);

        std::fs::write(root.join("a.txt"), "one").unwrap();
        run_git(&root, &["add", "a.txt"]);
        run_git(&root, &["commit", "-q", "-m", "first"]);

        std::fs::write(root.join("a.txt"), "two").unwrap();
        run_git(&root, &["add", "a.txt"]);
        // A real Kb-Session trailer, exactly as W0.3's prepare-commit-msg
        // hook stamps it.
        run_git(
            &root,
            &[
                "commit",
                "-q",
                "-m",
                "feat: second\n\nKb-Session: abc-123-def",
            ],
        );

        let head = git_head(&root).await.unwrap().1;
        let short = &head[..7];

        let resolved = resolve_commit(&root, short).await;
        assert!(resolved.resolved);
        assert_eq!(resolved.sha_full.as_deref(), Some(head.as_str()));
        assert_eq!(resolved.subject.as_deref(), Some("feat: second"));
        assert_eq!(resolved.author.as_deref(), Some("kb-test <test@kb>"));
        assert_eq!(resolved.parents, Some(1));
        assert_eq!(
            resolved.trailers,
            vec!["Kb-Session: abc-123-def".to_string()]
        );
        assert_eq!(resolved.repo_root.as_deref(), Some(root.to_str().unwrap()));
    }

    #[tokio::test]
    async fn resolve_commit_root_has_no_parents() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        run_git(&root, &["init", "-q"]);
        std::fs::write(root.join("a.txt"), "one").unwrap();
        run_git(&root, &["add", "a.txt"]);
        run_git(&root, &["commit", "-q", "-m", "root commit"]);
        let head = git_head(&root).await.unwrap().1;

        let resolved = resolve_commit(&root, &head).await;
        assert!(resolved.resolved);
        assert_eq!(resolved.parents, Some(0));
        assert!(
            resolved.trailers.is_empty(),
            "no trailers on a plain message"
        );
    }

    #[tokio::test]
    async fn resolve_commit_unresolvable_sha_in_a_real_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        run_git(&root, &["init", "-q"]);
        std::fs::write(root.join("a.txt"), "one").unwrap();
        run_git(&root, &["add", "a.txt"]);
        run_git(&root, &["commit", "-q", "-m", "only commit"]);

        // A well-formed but never-existed sha (as if the branch was rebased
        // and this commit no longer exists in the repo).
        let resolved = resolve_commit(&root, "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef").await;
        assert!(!resolved.resolved);
        assert!(resolved.sha_full.is_none());
        assert!(resolved.subject.is_none());
        // The repo itself WAS found — distinguishable from "no repo at all".
        assert_eq!(resolved.repo_root.as_deref(), Some(root.to_str().unwrap()));
    }

    #[tokio::test]
    async fn resolve_commit_deleted_repo_dir_is_unresolved() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        run_git(&root, &["init", "-q"]);
        std::fs::write(root.join("a.txt"), "one").unwrap();
        run_git(&root, &["add", "a.txt"]);
        run_git(&root, &["commit", "-q", "-m", "only commit"]);
        let head = git_head(&root).await.unwrap().1;

        // The repo directory is gone by the time capture-time resolution
        // runs (e.g. a scratch worktree cleaned up between the session and
        // the capture).
        std::fs::remove_dir_all(&root).unwrap();

        let resolved = resolve_commit(&root, &head).await;
        assert!(!resolved.resolved);
        assert!(
            resolved.repo_root.is_none(),
            "no repo could be found at all"
        );
    }

    #[tokio::test]
    async fn resolve_commit_non_repo_cwd_is_unresolved() {
        let tmp = tempfile::tempdir().unwrap();
        let resolved = resolve_commit(tmp.path(), "abc1234").await;
        assert!(!resolved.resolved);
        assert!(resolved.repo_root.is_none());
    }

    #[tokio::test]
    async fn resolve_commit_rejects_non_hex_sha() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        run_git(&root, &["init", "-q"]);
        // A shell-injection-shaped "sha" must never reach the git subprocess
        // as anything but a rejected argument.
        let resolved = resolve_commit(&root, "HEAD; rm -rf /").await;
        assert_eq!(resolved, ResolvedCommit::default());
    }

    // --- resolve_commits ----------------------------------------------------

    #[tokio::test]
    async fn resolve_commits_equals_one_call_per_sha() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        run_git(&root, &["init", "-q"]);
        let mut heads = Vec::new();
        for (i, message) in [
            "first",
            "feat: second\n\nKb-Session: abc-123-def\nReviewed-by: A <a@kb>",
            "odd \u{1d} subject",
        ]
        .into_iter()
        .enumerate()
        {
            std::fs::write(root.join("a.txt"), i.to_string()).unwrap();
            run_git(&root, &["add", "a.txt"]);
            run_git(&root, &["commit", "-q", "-m", message]);
            heads.push(git_head(&root).await.unwrap().1);
        }
        let tree = git_line(&root, "rev-parse", &["HEAD^{tree}"])
            .await
            .unwrap();
        let (first, second, odd) = (heads[0].as_str(), heads[1].as_str(), heads[2].as_str());
        let upper = first.to_ascii_uppercase();
        let missing = "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef";

        let plain = [
            second,
            &first[..8],
            second,
            missing,
            &second[..12],
            "deadbeef",
            "HEAD; rm -rf /",
            "--output=x",
            "",
            &upper,
            first,
        ];
        let with = |extra| {
            let mut shas = plain.to_vec();
            shas.push(extra);
            shas
        };
        for (what, shas) in [
            ("plain", plain.to_vec()),
            ("a tree in the list", with(tree.as_str())),
            ("a separator in a message", with(odd)),
            ("one sha", vec![second]),
            ("one missing sha", vec![missing]),
            ("nothing", vec![]),
        ] {
            let batch = resolve_commits(&root, &shas).await;
            let mut single = Vec::new();
            for sha in &shas {
                single.push(resolve_commit(&root, sha).await);
            }
            assert_eq!(batch, single, "{what}");
        }

        let batch = resolve_commits(&root, &plain).await;
        let known: Vec<usize> = (0..plain.len()).filter(|&i| batch[i].resolved).collect();
        assert_eq!(known, [0, 1, 2, 4, 9, 10]);
        assert_eq!(batch[0].trailers.len(), 2);

        // No repository: every answer is the empty one, as for a single sha.
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(
            resolve_commits(empty.path(), &[first, second]).await,
            vec![ResolvedCommit::default(); 2]
        );
    }

    /// The point of the batch: one git call answers for every known commit,
    /// also when some names are unknown, so the per-sha path stays the
    /// exception.
    #[tokio::test]
    async fn one_show_call_answers_for_every_known_commit() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        run_git(&root, &["init", "-q"]);
        let mut heads = Vec::new();
        for text in ["one", "two"] {
            std::fs::write(root.join("a.txt"), text).unwrap();
            run_git(&root, &["add", "a.txt"]);
            run_git(&root, &["commit", "-q", "-m", text]);
            heads.push(git_head(&root).await.unwrap().1);
        }
        let missing = "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef";
        let names = [heads[0].as_str(), missing, "deadbeef", &heads[1][..8]];
        let records = show_commits(&root, &names).await.unwrap();
        let subjects: Vec<_> = records
            .iter()
            .filter_map(|r| r.subject.as_deref())
            .collect();
        assert_eq!(subjects, ["one", "two"]);
    }

    // --- commit_touched_files (MI-W4.6) -------------------------------------

    #[tokio::test]
    async fn commit_touched_files_reports_changed_since_and_stable() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        run_git(&root, &["init", "-q"]);

        std::fs::write(root.join("a.txt"), "one").unwrap();
        std::fs::write(root.join("b.txt"), "one").unwrap();
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "-q", "-m", "first"]);
        let first = git_head(&root).await.unwrap().1;

        // A later commit touches ONLY a.txt — b.txt is untouched since.
        std::fs::write(root.join("a.txt"), "two").unwrap();
        run_git(&root, &["add", "a.txt"]);
        run_git(&root, &["commit", "-q", "-m", "second"]);

        let (files, truncated) = commit_touched_files(&root, &first, TOUCHED_FILES_CAP).await;
        assert!(!truncated);
        assert_eq!(files.len(), 2);
        let a = files.iter().find(|f| f.path == "a.txt").unwrap();
        assert_eq!(a.changed_since, Some(true));
        assert!(a.last_touched_unix.unwrap() > 0);
        let b = files.iter().find(|f| f.path == "b.txt").unwrap();
        assert_eq!(b.changed_since, Some(false));
        assert!(
            b.last_touched_unix.unwrap() > 0,
            "falls back to the commit's own time"
        );
    }

    #[tokio::test]
    async fn commit_touched_files_caps_and_reports_truncated() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        run_git(&root, &["init", "-q"]);
        for i in 0..5 {
            std::fs::write(root.join(format!("f{i}.txt")), "x").unwrap();
        }
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "-q", "-m", "many files"]);
        let sha = git_head(&root).await.unwrap().1;

        let (files, truncated) = commit_touched_files(&root, &sha, 2).await;
        assert_eq!(files.len(), 2, "capped to 2 even though 5 files changed");
        assert!(truncated);
    }

    #[tokio::test]
    async fn commit_touched_files_unresolvable_sha_degrades_to_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        run_git(&root, &["init", "-q"]);
        std::fs::write(root.join("a.txt"), "one").unwrap();
        run_git(&root, &["add", "a.txt"]);
        run_git(&root, &["commit", "-q", "-m", "only commit"]);

        let (files, truncated) = commit_touched_files(
            &root,
            "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef",
            TOUCHED_FILES_CAP,
        )
        .await;
        assert!(files.is_empty());
        assert!(!truncated);
    }

    #[tokio::test]
    async fn commit_touched_files_rejects_non_hex_sha() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        run_git(&root, &["init", "-q"]);
        let (files, truncated) =
            commit_touched_files(&root, "HEAD; rm -rf /", TOUCHED_FILES_CAP).await;
        assert!(files.is_empty());
        assert!(!truncated);
    }

    #[tokio::test]
    async fn commit_touched_files_non_repo_degrades_to_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let (files, truncated) =
            commit_touched_files(tmp.path(), &"a".repeat(40), TOUCHED_FILES_CAP).await;
        assert!(files.is_empty());
        assert!(!truncated);
    }
}
