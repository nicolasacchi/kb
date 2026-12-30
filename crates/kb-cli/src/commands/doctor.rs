//! `kb doctor` — read-only diagnostics distinct from `kb daemon doctor`
//! (which probes the daemon's own HTTP health: identity/kbs/errors/stats/
//! embedder/bus). v0.38 CT-C6 adds the first mode, `--hooks`: the
//! provenance-chain integrity check. Four pieces wire together to make a
//! memory's provenance trustworthy, and every one of them fails SILENTLY:
//!
//!   1. the session marker files (`~/.cache/kb/current-session` +
//!      `current-session-repo-<slug>`) `kb-recall.sh` writes;
//!   2. the kb-memory plugin hooks themselves (SessionStart/UserPromptSubmit/
//!      Stop — `plugins/kb-memory/hooks/hooks.json`);
//!   3. the git `prepare-commit-msg` trailer dispatcher
//!      (`plugins/kb-memory/hooks/git-dispatch/`) that stamps `Kb-Session:`;
//!   4. the V0035 `memory_recalls` ledger fed by capture;
//!   5. kb-code's why-hook (`plugins/kb-code/hooks/kb-code-why.sh`), and
//!      whether its daemon answers it for this repo (child module `why_hook`).
//!
//! v0.44 F8 adds `cli-skew` (this binary's build stamp vs the daemon's
//! `build_sha`; a missing stamp is a WARN), per-kb `backup-age:<kb>` ids,
//! an off-host-copy finding, and `--strict`.
//!
//! v0.42 (D30) folds in one more check that ISN'T about provenance: session
//! marker files under `~/.cache/kb` never expire on their own
//! (`slate-cursor-`/`slate-topic-`, plus `context-scent-`, `beat-heartbeat-`,
//! `beat-tool-` and `waked-`). `--hooks` flags any older than 30 days — and `--fix`
//! removes THOSE ONLY. A cursor younger than 30 days, and the slate ledger,
//! are never removed. `--fix` also removes the temporary raw transcripts a
//! killed capture left in the private spool (`doctor/capture_files.rs`, older
//! than one hour). Every other check here stays read-only.
//!
//! Every check below prints PASS/WARN/SKIP/FAIL + a one-line fix, and is
//! explicit about what it couldn't verify (a SKIP is never silently
//! upgraded to a PASS — "detection is best-effort" means saying so, not
//! guessing). FAIL is a report status, not a process exit — unless `--strict`,
//! which exits 1 on any WARN or FAIL (SKIP never trips it). That includes
//! `cli-skew` and the off-host-copy WARN: a deliberately pinned CLI trips the
//! gate, by design — the report names the check, and a caller that wants to
//! ignore one gates on its JSON `status` instead. HTTP-backed
//! checks are split into a thin async fetch + a
//! pure decision fn (`decide_*`) so the interesting logic is unit-tested
//! without a live daemon.
//!
//! The status-lane group (`status-tee-claude`, `status-ext-omp`,
//! `status-samples-claude`, `status-samples-omp`; child module `term`) says
//! whether the claude `statusLine` tee wrapper and the omp extension are
//! installed and current on this host. It never writes a file; a harness that
//! is not installed is a SKIP.
//!
//! The terminal Files tier group (`term-enabled`, `term-files-kb`,
//! `term-runner`; child module `term_files`) reads `[terminal]` /
//! `[terminal.files]` from `GET /api/identity` + `GET /api/kbs` and asks the
//! local `kb-termd` binary (`--ops`, never its socket) whether it answers
//! `fs_diff` and `fs_recent`. It calls no terminal route (token callers are
//! refused there by design); an absent runner is a SKIP.
//!
//! `desk-corpus` (child module `desk_corpus`) says which corpus `kb desk` uses
//! without `--kb`, and warns when the key names none or when a reader or guest
//! link opens that corpus.
//!
//! `term-daemon-url`, `term-daemon-terminals` and `term-daemon-sessions`
//! (child module `term_daemon`) exist only while `KB_TERM_DAEMON_URL` is set:
//! both addresses, and whether the second daemon can serve the terminals.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

mod capture;
mod capture_files;
mod desk_corpus;
mod hook_gc;
mod term;
mod term_daemon;
mod term_files;
mod unsaved;
mod why_hook;

// ============================================================ status/render

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckStatus {
    Pass,
    Warn,
    Skip,
    /// A configured invariant is broken — still does not change the process
    /// exit code. `--hooks` stays a report; callers that want a gate read
    /// the JSON `status`.
    Fail,
}

impl CheckStatus {
    fn as_str(self) -> &'static str {
        match self {
            CheckStatus::Pass => "pass",
            CheckStatus::Warn => "warn",
            CheckStatus::Skip => "skip",
            CheckStatus::Fail => "fail",
        }
    }
    fn glyph(self) -> &'static str {
        match self {
            CheckStatus::Pass => "✓",
            CheckStatus::Warn => "⚠",
            CheckStatus::Skip => "○",
            CheckStatus::Fail => "✗",
        }
    }
}

#[derive(Debug, Clone)]
struct HookCheck {
    id: String,
    status: CheckStatus,
    detail: String,
    fix: Option<String>,
}

impl HookCheck {
    fn new(id: impl Into<String>, status: CheckStatus, detail: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            status,
            detail: detail.into(),
            fix: None,
        }
    }
    fn pass(id: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(id, CheckStatus::Pass, detail)
    }
    fn warn(id: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(id, CheckStatus::Warn, detail)
    }
    fn skip(id: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(id, CheckStatus::Skip, detail)
    }
    fn with_fix(mut self, fix: impl Into<String>) -> Self {
        self.fix = Some(fix.into());
        self
    }
}

/// v1 marker/hook probes only understand Claude Code's own shapes. The
/// recall-outcome check is the exception: it reads the sessions census for
/// every harness. Printed once, human mode only (also carried in `--json`'s
/// `notes`). The "Claude Code only" clause stays — older consumers pin it.
const HARNESS_SCOPE_NOTE: &str = "harness scope: v1 checks Claude Code only — \
     the codex capture + distill-nudge adapters exist but aren't probed \
     by the marker/hook checks; recall-outcome reads the sessions census for \
     every harness";

fn render_human(checks: &[HookCheck]) -> String {
    let mut out = String::new();
    out.push_str("kb doctor --hooks — provenance-chain integrity check\n\n");
    for c in checks {
        out.push_str(&format!(
            "  {} {:<28} {}\n",
            c.status.glyph(),
            c.id,
            c.detail
        ));
        if let Some(fix) = &c.fix {
            out.push_str(&format!("      fix: {fix}\n"));
        }
    }
    let pass = checks
        .iter()
        .filter(|c| c.status == CheckStatus::Pass)
        .count();
    let warn = checks
        .iter()
        .filter(|c| c.status == CheckStatus::Warn)
        .count();
    let fail = checks
        .iter()
        .filter(|c| c.status == CheckStatus::Fail)
        .count();
    let skip = checks
        .iter()
        .filter(|c| c.status == CheckStatus::Skip)
        .count();
    out.push_str(&format!(
        "\n{pass} pass, {warn} warn, {fail} fail, {skip} skip ({} checks total)\n",
        checks.len()
    ));
    out.push_str(&format!("\n{HARNESS_SCOPE_NOTE}\n"));
    out
}

fn to_json(checks: &[HookCheck]) -> serde_json::Value {
    let rows: Vec<serde_json::Value> = checks
        .iter()
        .map(|c| {
            let mut v = serde_json::json!({
                "id": c.id,
                "status": c.status.as_str(),
                "detail": c.detail,
            });
            if let Some(fix) = &c.fix {
                v["fix"] = serde_json::Value::String(fix.clone());
            }
            v
        })
        .collect();
    serde_json::json!({
        "checks": rows,
        "notes": [HARNESS_SCOPE_NOTE],
    })
}

// ================================================================ helpers

/// Coarse "how long ago" for an already-computed age in seconds
/// (`s`/`m`/`h`/`d`), clamped at 0 (never a negative age string) — mirrors
/// `commands::comments::fmt_age`'s bucketing but takes a delta rather than
/// a timestamp (every call site here already has one).
fn fmt_age(age_secs: i64) -> String {
    let d = age_secs.max(0);
    if d < 60 {
        format!("{d}s")
    } else if d < 3600 {
        format!("{}m", d / 60)
    } else if d < 86_400 {
        format!("{}h", d / 3600)
    } else {
        format!("{}d", d / 86_400)
    }
}

/// `${XDG_CACHE_HOME:-$HOME/.cache}` — same resolution `kb-recall.sh` /
/// `commands::memory::read_session_marker` use. `None` when neither env
/// var is set (can't resolve a cache dir at all).
fn resolve_cache_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
}

/// Same squeeze-and-lowercase slug `kb-recall.sh`/`trailer-logic.sh`'s
/// `kb_slugify()` compute (`tr '[:upper:]' '[:lower:]' | tr -cs 'a-z0-9'
/// '-'`, then trim leading/trailing `-`): every run of non-alphanumeric
/// bytes collapses to a single `-`. Byte-identical to the bash version for
/// ASCII paths (the overwhelmingly common case — repo paths on this box);
/// non-ASCII paths are NOT guaranteed to match bash's C-locale byte-wise
/// `tr` behaviour (out of scope for a diagnostic tool).
pub(crate) fn slugify_repo_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut prev_dash = false;
    for c in path.chars() {
        let lc = c.to_ascii_lowercase();
        if lc.is_ascii_alphanumeric() {
            out.push(lc);
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

/// Parse the repo-keyed marker's two-line body (session id, then a unix
/// timestamp) — mirrors `trailer-logic.sh`'s `sed -n '1p'`/`'2p'` read,
/// including its `marker_ts` fallback to `0` on anything non-numeric
/// (which then always reads as maximally stale, never fresh). `None` when
/// the first line (the session id) is blank.
pub(crate) fn parse_repo_marker(contents: &str) -> Option<(String, i64)> {
    let mut lines = contents.lines();
    let sid = lines.next().unwrap_or("").trim();
    if sid.is_empty() {
        return None;
    }
    let ts = lines
        .next()
        .unwrap_or("")
        .trim()
        .parse::<i64>()
        .unwrap_or(0);
    Some((sid.to_string(), ts))
}

/// `trailer-logic.sh`'s exact freshness test: `age = now - marker_ts`,
/// fresh iff `0 <= age <= max_age_secs` (a future-dated marker — negative
/// age, clock skew — reads as NOT fresh, same as the bash `-ge 0` guard).
pub(crate) fn marker_is_fresh(now: i64, marker_ts: i64, max_age_secs: i64) -> bool {
    let age = now - marker_ts;
    (0..=max_age_secs).contains(&age)
}

/// ~40 minutes — `trailer-logic.sh`'s `max_age=2400`.
pub(crate) const REPO_MARKER_MAX_AGE_SECS: i64 = 2400;

// ======================================================= a) plain marker

fn plain_marker_check(cache_dir: Option<&Path>, now: i64, env_sid: Option<&str>) -> HookCheck {
    let Some(cache_dir) = cache_dir else {
        return HookCheck::skip(
            "session-marker",
            "could not resolve a cache dir — neither XDG_CACHE_HOME nor HOME is set",
        );
    };
    let path = cache_dir.join("kb").join("current-session");
    match std::fs::read_to_string(&path) {
        Ok(raw) if !raw.trim().is_empty() => {
            // v0.44 F5 — the global marker is last-writer-wins across
            // concurrent sessions; when this shell's own session id
            // disagrees, anything still reading the marker is attributing
            // to someone else's session.
            if let Some(env_sid) = env_sid.map(str::trim).filter(|e| !e.is_empty()) {
                if raw.trim() != env_sid {
                    return HookCheck::warn(
                        "session-marker",
                        format!(
                            "{} holds {} but CLAUDE_CODE_SESSION_ID is {} — the marker is \
                             last-writer-wins across concurrent sessions; kb writers now \
                             prefer the env id, anything still reading the marker is \
                             attributing to another session",
                            path.display(),
                            raw.trim(),
                            env_sid
                        ),
                    );
                }
            }
            let age = std::fs::metadata(&path)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| now - d.as_secs() as i64);
            match age {
                Some(age) => HookCheck::pass(
                    "session-marker",
                    format!(
                        "{} present, age {} (informational)",
                        path.display(),
                        fmt_age(age)
                    ),
                ),
                None => HookCheck::pass(
                    "session-marker",
                    format!("{} present (mtime unavailable)", path.display()),
                ),
            }
        }
        Ok(_) => HookCheck::warn(
            "session-marker",
            format!("{} exists but is empty", path.display()),
        ),
        Err(_) => HookCheck::warn(
            "session-marker",
            format!(
                "{} not found — kb-recall.sh's UserPromptSubmit hook hasn't \
                 written it yet in this environment (no prompt run under the \
                 kb-memory plugin, or ~/.cache was cleared)",
                path.display()
            ),
        ),
    }
}

// ===================================================== b) repo-keyed marker

fn repo_marker_check(cache_dir: Option<&Path>, slug: &str, now: i64) -> HookCheck {
    let Some(cache_dir) = cache_dir else {
        return HookCheck::skip(
            "repo-session-marker",
            "could not resolve a cache dir — neither XDG_CACHE_HOME nor HOME is set",
        );
    };
    let path = cache_dir
        .join("kb")
        .join(format!("current-session-repo-{slug}"));
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return HookCheck::warn(
            "repo-session-marker",
            format!(
                "{} not found (slug `{slug}`) — the git Kb-Session trailer \
                 hook has no fallback session id for this repo until a \
                 prompt runs here",
                path.display()
            ),
        );
    };
    let Some((sid, ts)) = parse_repo_marker(&raw) else {
        return HookCheck::warn(
            "repo-session-marker",
            format!(
                "{} is malformed — couldn't parse a session id off its first line",
                path.display()
            ),
        );
    };
    let age = now - ts;
    if marker_is_fresh(now, ts, REPO_MARKER_MAX_AGE_SECS) {
        HookCheck::pass(
            "repo-session-marker",
            format!(
                "sid={sid} age={} (within the 40m freshness window)",
                fmt_age(age)
            ),
        )
    } else {
        HookCheck::warn(
            "repo-session-marker",
            format!(
                "sid={sid} age={} — stale (past trailer-logic.sh's 40m \
                 freshness window; the next commit here won't get a \
                 Kb-Session trailer from this marker)",
                fmt_age(age)
            ),
        )
    }
}

// ================================================= c) git trailer hook

enum GitHookState {
    NotGitRepo,
    Missing { hooks_dir: PathBuf },
    Other { path: PathBuf },
    Dispatcher { path: PathBuf },
}

fn run_git(repo: &Path, subcommand: &str, args: &[&str]) -> Option<String> {
    let out = kb_core::vcs::git_command(repo, subcommand)
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8(out.stdout).ok()?;
    let s = s.trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn git_common_dir(repo: &Path) -> Option<PathBuf> {
    // `--path-format=absolute` needs git >= 2.31; fall back to resolving a
    // possibly-relative `--git-common-dir` against `repo` on older git.
    if let Some(p) = run_git(
        repo,
        "rev-parse",
        &["--path-format=absolute", "--git-common-dir"],
    ) {
        return Some(PathBuf::from(p));
    }
    let p = run_git(repo, "rev-parse", &["--git-common-dir"])?;
    let pb = PathBuf::from(&p);
    Some(if pb.is_absolute() { pb } else { repo.join(pb) })
}

/// Resolve the repo's effective hooks dir + inspect `prepare-commit-msg`
/// (following a symlink transparently — `read_to_string` always does),
/// looking for the kb-memory dispatcher's own fingerprints
/// (`dispatch.sh`'s "Kb-Session" comment / its call to `trailer-logic.sh`).
/// Deliberately content-based rather than an exact-path match against
/// `install-git-trailer.sh`'s own idempotency check: the repo may have
/// been wired from a DIFFERENT kb checkout than the one running this
/// doctor, and an exact-path comparison would false-negative that case.
fn detect_git_trailer_hook(repo: &Path) -> GitHookState {
    if run_git(repo, "rev-parse", &["--is-inside-work-tree"]).as_deref() != Some("true") {
        return GitHookState::NotGitRepo;
    }
    // The one repository setting read on purpose: its hooks path is the answer
    // this check reports. `--local` reads the repository's own file, past the
    // `core.hooksPath` override `git_command` puts on the command line.
    let hooks_dir = match run_git(repo, "config", &["--local", "--get", "core.hooksPath"]) {
        Some(p) if !p.is_empty() => {
            let pb = PathBuf::from(&p);
            if pb.is_absolute() {
                pb
            } else {
                // A relative core.hooksPath resolves against the worktree
                // top-level (githooks(5)).
                run_git(repo, "rev-parse", &["--show-toplevel"])
                    .map(|t| PathBuf::from(t).join(&pb))
                    .unwrap_or_else(|| repo.join(&pb))
            }
        }
        _ => match git_common_dir(repo) {
            Some(common) => common.join("hooks"),
            None => return GitHookState::NotGitRepo,
        },
    };
    let candidate = hooks_dir.join("prepare-commit-msg");
    match std::fs::read_to_string(&candidate) {
        Ok(content) if content.contains("Kb-Session") || content.contains("trailer-logic.sh") => {
            GitHookState::Dispatcher { path: candidate }
        }
        Ok(_) => GitHookState::Other { path: candidate },
        Err(_) => GitHookState::Missing { hooks_dir },
    }
}

const INSTALL_GIT_TRAILER_HINT: &str =
    "plugins/kb-memory/hooks/install-git-trailer.sh <repo-path>  (see hooks/README.md \
     \"Kb-Session commit trailer\")";

fn decide_git_trailer_hook(state: GitHookState, repo: &Path) -> HookCheck {
    match state {
        GitHookState::NotGitRepo => HookCheck::skip(
            "git-trailer-hook",
            format!(
                "{} is not a git repository — nothing to check",
                repo.display()
            ),
        ),
        GitHookState::Missing { hooks_dir } => HookCheck::warn(
            "git-trailer-hook",
            format!(
                "no prepare-commit-msg hook at {} — commits made here won't \
                 carry a Kb-Session trailer",
                hooks_dir.display()
            ),
        )
        .with_fix(INSTALL_GIT_TRAILER_HINT),
        GitHookState::Other { path } => HookCheck::warn(
            "git-trailer-hook",
            format!(
                "a prepare-commit-msg hook exists at {} but doesn't look like \
                 the kb-memory dispatcher (no \"Kb-Session\"/trailer-logic.sh \
                 fingerprint) — Kb-Session trailers won't be stamped",
                path.display()
            ),
        )
        .with_fix(format!(
            "merge git-dispatch/trailer-logic.sh into that hook by hand, or \
             {INSTALL_GIT_TRAILER_HINT} if the existing hook isn't otherwise needed"
        )),
        GitHookState::Dispatcher { path } => HookCheck::pass(
            "git-trailer-hook",
            format!(
                "prepare-commit-msg is wired to the kb-memory dispatcher ({})",
                path.display()
            ),
        ),
    }
}

/// A6 — which env rung `trailer-logic.sh` resolves the commit trailer's
/// session id from. The check reports only variable NAMES, never id
/// values.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct TrailerEnv {
    claude: Option<String>,
    grok: Option<String>,
    kb_sid: Option<String>,
    kb_harness: Option<String>,
}

impl TrailerEnv {
    /// Read the four env vars. An empty string is treated as unset (bash
    /// `-z` semantics), exactly like the script does.
    fn from_env() -> Self {
        fn present(name: &str) -> Option<String> {
            std::env::var(name).ok().filter(|v| !v.is_empty())
        }
        Self {
            claude: present("CLAUDE_CODE_SESSION_ID"),
            grok: present("GROK_SESSION_ID"),
            kb_sid: present("KB_SESSION_ID"),
            kb_harness: present("KB_HARNESS"),
        }
    }
}

/// The same plain-token rule as `is_plain_token` in
/// `kb_core::sessions::resume` and `kb_plain_token` in
/// `trailer-logic.sh`: non-empty, at most 128 bytes, starts alphanumeric,
/// then alphanumerics or `.` `_` `:` `-`.
fn is_trailer_token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.as_bytes()
            .iter()
            .all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b':' | b'-'))
}

/// Decide `git-trailer-sid-source` from the env, in the bash ladder's
/// order (Claude, Grok, `KB_SESSION_ID`, marker). Claude/Grok values are
/// used raw like the script does; only the `KB_SESSION_ID` rung is
/// token-validated because the script validates it.
fn decide_trailer_sid_source(env: &TrailerEnv) -> HookCheck {
    // Empty strings read as unset (bash `-z`), here as well as in
    // `TrailerEnv::from_env`, so the decision never depends on how the
    // struct was built.
    fn present(s: &Option<String>) -> Option<&str> {
        s.as_deref().filter(|v| !v.is_empty())
    }
    if present(&env.claude).is_some() {
        return HookCheck::pass(
            "git-trailer-sid-source",
            "resolves from CLAUDE_CODE_SESSION_ID (Claude Code)",
        );
    }
    if present(&env.grok).is_some() {
        return HookCheck::pass(
            "git-trailer-sid-source",
            "resolves from GROK_SESSION_ID (Grok)",
        );
    }
    if let Some(sid) = present(&env.kb_sid) {
        if is_trailer_token(sid) {
            let harness = present(&env.kb_harness).unwrap_or("unknown");
            let mut detail = format!("resolves from KB_SESSION_ID (harness={harness})");
            if present(&env.kb_harness) == Some("omp") {
                detail.push_str(" — set by kb-omp.ts for the main agent");
            }
            return HookCheck::pass("git-trailer-sid-source", detail);
        }
        return HookCheck::warn(
            "git-trailer-sid-source",
            "KB_SESSION_ID is set but is not a plain token; trailer-logic.sh ignores it",
        )
        .with_fix("unset it or export the harness session id");
    }
    if present(&env.kb_harness) == Some("omp") {
        return HookCheck::warn(
            "git-trailer-sid-source",
            "KB_HARNESS=omp but no KB_SESSION_ID: kb-omp.ts did not publish an identity here (not loaded, or a subagent context); commits fall back to the repo marker",
        );
    }
    HookCheck::skip(
        "git-trailer-sid-source",
        "no session env in this shell; a commit made from a harness's own shell resolves via the rungs above, otherwise the repo marker (see repo-session-marker)",
    )
}

// ============================================= d/e/g) daemon-backed checks

#[derive(Debug, Clone, serde::Deserialize)]
struct KbLite {
    name: String,
    #[serde(default)]
    memory_scope: Option<String>,
    #[serde(default)]
    default_search_category: Option<String>,
    /// `[kb.*] code_url`. Absent on an older daemon, `null` when this corpus
    /// isn't linked to kb-code. Doclens is the consumer; kb never calls it.
    #[serde(default)]
    code_url: Option<String>,
    /// `[kb.*] project_slugs`. Absent on an older daemon.
    #[serde(default)]
    project_slugs: Vec<String>,
}

async fn fetch_kbs(client: &reqwest::Client, base: &str) -> Result<Vec<KbLite>> {
    let url = format!("{base}/api/kbs?counts=false");
    let resp = client
        .get(&url)
        .send()
        .await
        .with_context(|| format!("GET {url}"))?
        .error_for_status()
        .with_context(|| format!("GET {url}"))?;
    resp.json::<Vec<KbLite>>()
        .await
        .with_context(|| format!("parse JSON from {url}"))
}

fn decide_daemon_sessions_kb(kbs: &[KbLite]) -> HookCheck {
    if kbs.is_empty() {
        return HookCheck::warn(
            "daemon-sessions-kb",
            "daemon reachable but no kbs are configured",
        )
        .with_fix("kb add <path>");
    }
    if let Some(k) = kbs
        .iter()
        .find(|k| k.default_search_category.as_deref() == Some("memory-session"))
    {
        return HookCheck::pass(
            "daemon-sessions-kb",
            format!(
                "daemon reachable; sessions corpus = {} (default_search_category=memory-session)",
                k.name
            ),
        );
    }
    if let Some(k) = kbs.iter().find(|k| k.name.eq_ignore_ascii_case("sessions")) {
        return HookCheck::pass(
            "daemon-sessions-kb",
            format!(
                "daemon reachable; found a kb named '{}' (name heuristic — \
                 no default_search_category=memory-session configured to confirm it)",
                k.name
            ),
        );
    }
    let names: Vec<&str> = kbs.iter().map(|k| k.name.as_str()).collect();
    HookCheck::warn(
        "daemon-sessions-kb",
        format!(
            "daemon reachable ({} kb(s): {}) but none looks like a sessions \
             corpus (no default_search_category=memory-session, none named 'sessions')",
            kbs.len(),
            names.join(", ")
        ),
    )
    .with_fix("add `default_search_category = \"memory-session\"` to the [kb.<name>] stanza capturing transcripts")
}

/// Corpus the daemon's `GET /api/kbs` aliases `slug` onto, if any.
fn served_alias<'a>(kbs: &'a [KbLite], slug: &str) -> Option<&'a str> {
    kbs.iter()
        .find(|k| k.project_slugs.iter().any(|s| s.trim() == slug))
        .map(|k| k.name.as_str())
}

/// ux-01 — name a derived `memory-<slug>` that is not a corpus and has no
/// `project_slugs` alias. The caller skips this entirely when the daemon
/// is unreachable (same as the provenance checks); a down daemon is not a
/// failure of this check.
fn decide_memory_project_corpus(slug: &str, names: &[&str], alias: Option<&str>) -> HookCheck {
    if slug.is_empty() {
        return HookCheck::skip(
            "memory-project-corpus",
            "no git repo slug — no derived memory-<slug> to check",
        );
    }
    let derived = format!("memory-{slug}");
    if let Some(name) = alias {
        if names.contains(&name) {
            return HookCheck::pass(
                "memory-project-corpus",
                format!("repo slug {slug} maps to corpus {name} via project_slugs"),
            );
        }
    }
    if names.contains(&derived.as_str()) {
        return HookCheck::pass(
            "memory-project-corpus",
            format!("derived project corpus {derived} exists"),
        );
    }
    let detail = match alias {
        Some(name) => format!(
            "derived project corpus {derived} has no matching corpus (project_slugs points at {name}, also absent)"
        ),
        None => format!(
            "derived project corpus {derived} has no matching corpus and no project_slugs alias"
        ),
    };
    HookCheck::warn("memory-project-corpus", detail).with_fix(format!(
        "add `{slug}` to [kb.<corpus>] project_slugs, or create a corpus named {derived}"
    ))
}

#[derive(Debug, Clone, serde::Deserialize)]
struct SessionLite {
    session_id: String,
    started_at: i64,
}
#[derive(Debug, Clone, serde::Deserialize)]
struct SessionsListLite {
    #[serde(default)]
    sessions: Vec<SessionLite>,
}
#[derive(Debug, Clone, serde::Deserialize)]
struct RecallsLite {
    #[serde(default)]
    recalls: Vec<serde_json::Value>,
}

/// A session started within this window counts as "recent" for the
/// parse-gap heuristic below — tight enough that a 0-recall reading is
/// actually informative (a long-dead session's ledger tells us nothing
/// about whether recall injection is working NOW).
const LEDGER_RECENCY_SECS: i64 = 6 * 3600;

async fn ledger_liveness_check(client: &reqwest::Client, base: &str) -> HookCheck {
    let url = format!("{base}/api/sessions?limit=1");
    let list: SessionsListLite = match client.get(&url).send().await {
        Ok(r) if r.status().is_success() => match r.json().await {
            Ok(v) => v,
            Err(e) => {
                return HookCheck::warn(
                    "ledger-liveness",
                    format!("GET {url} returned an unparsable body: {e}"),
                )
            }
        },
        Ok(r) => {
            return HookCheck::warn("ledger-liveness", format!("GET {url}: HTTP {}", r.status()))
        }
        Err(e) => {
            return HookCheck::warn(
                "ledger-liveness",
                format!("kb daemon unreachable at {url}: {e}"),
            )
        }
    };
    let Some(latest) = list.sessions.first() else {
        return HookCheck::skip(
            "ledger-liveness",
            "no captured sessions yet (GET /api/sessions is empty) — nothing to check",
        );
    };
    let now = chrono::Utc::now().timestamp();
    let recalls_url = format!(
        "{base}/api/sessions/{}/recalls",
        crate::http::encode_path_segment(&latest.session_id)
    );
    let recall_count = match client.get(&recalls_url).send().await {
        Ok(r) if r.status().is_success() => match r.json::<RecallsLite>().await {
            Ok(v) => Some(v.recalls.len()),
            Err(_) => None,
        },
        _ => None,
    };
    decide_ledger_liveness(now - latest.started_at, recall_count)
}

fn decide_ledger_liveness(age_secs: i64, recall_count: Option<usize>) -> HookCheck {
    let recent = (0..=LEDGER_RECENCY_SECS).contains(&age_secs);
    match recall_count {
        None => HookCheck::warn(
            "ledger-liveness",
            "could not fetch the latest session's /recalls ledger (network or parse failure)",
        ),
        Some(0) if recent => HookCheck::warn(
            "ledger-liveness",
            format!(
                "the latest session (age {}) has 0 memory_recalls rows",
                fmt_age(age_secs)
            ),
        )
        .with_fix(
            "if memories were injected this may be the parse-gap failure — \
             grep daemon logs for \"memory recall injection parse gap\"",
        ),
        Some(0) => HookCheck::skip(
            "ledger-liveness",
            format!(
                "the latest session is {} old (outside the {} recency window) \
                 — 0 recalls is inconclusive this far out, skipping the parse-gap heuristic",
                fmt_age(age_secs),
                fmt_age(LEDGER_RECENCY_SECS)
            ),
        ),
        Some(n) => HookCheck::pass(
            "ledger-liveness",
            format!(
                "the latest session (age {}) recalled {n} memor{} — ledger alive",
                fmt_age(age_secs),
                if n == 1 { "y" } else { "ies" }
            ),
        ),
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
struct CensusRowLite {
    /// Always sent by `GET /api/memory/census`; `Option` only so a shape
    /// change can't make the whole page unparsable for a diagnostic.
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
    /// CT-A1 (U3 parse-back) — the origin artifact a highlight-born memory
    /// was lifted from. Absent for the vast majority of the corpus (an
    /// ordinary `kb remember` records no provenance) AND absent entirely on
    /// a pre-CT-A1 daemon — both read as "nothing to check", never a WARN.
    #[serde(default)]
    source_kb: Option<String>,
    #[serde(default)]
    source_artifact: Option<String>,
}
#[derive(Debug, Clone, serde::Deserialize)]
struct CensusLite {
    #[serde(default)]
    rows: Vec<CensusRowLite>,
}

/// g) provenance-lint — cap on how many `session_id`s we probe against
/// `GET /api/sessions/{sid}` per the WORK ORDER's "cap 5 checks".
const ORPHAN_SAMPLE_CAP: usize = 5;

/// One corpus's census page, or `None` when it couldn't be fetched/parsed
/// at all (unreachable daemon, non-2xx, unexpected body). Shared by both
/// halves of the provenance lint (g) so they cost ONE census request per
/// memory corpus between them, and so "couldn't read the census" means the
/// same thing to both.
async fn fetch_census_page(
    client: &reqwest::Client,
    base: &str,
    kb: &str,
) -> Option<Vec<CensusRowLite>> {
    let url = format!(
        "{base}/api/memory/census?kb={}",
        crate::http::encode_path_segment(kb)
    );
    let resp = client.get(&url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<CensusLite>().await.ok().map(|b| b.rows)
}

async fn session_exists(client: &reqwest::Client, base: &str, sid: &str) -> Option<bool> {
    let url = format!(
        "{base}/api/sessions/{}",
        crate::http::encode_path_segment(sid)
    );
    match client.get(&url).send().await {
        Ok(r) if r.status().is_success() => Some(true),
        Ok(r) if r.status() == reqwest::StatusCode::NOT_FOUND => Some(false),
        _ => None,
    }
}

async fn orphan_origin_check(
    client: &reqwest::Client,
    base: &str,
    memory_kbs: &[&str],
) -> HookCheck {
    if memory_kbs.is_empty() {
        return HookCheck::skip(
            "provenance-orphan-origin",
            "no memory-scoped kb configured (no [kb.*] with memory_scope) — nothing to sample",
        );
    }
    let mut candidates: Vec<String> = Vec::new();
    'outer: for kb in memory_kbs {
        let Some(rows) = fetch_census_page(client, base, kb).await else {
            continue;
        };
        for row in rows {
            if let Some(sid) = row.session_id {
                candidates.push(sid);
                if candidates.len() >= ORPHAN_SAMPLE_CAP {
                    break 'outer;
                }
            }
        }
    }
    if candidates.is_empty() {
        return HookCheck::skip(
            "provenance-orphan-origin",
            "no memory rows in the sampled census page(s) carry a kb-session origin — nothing to check",
        );
    }
    let mut results: Vec<(String, bool)> = Vec::new();
    for sid in &candidates {
        if let Some(exists) = session_exists(client, base, sid).await {
            results.push((sid.clone(), exists));
        }
    }
    if results.is_empty() {
        return HookCheck::warn(
            "provenance-orphan-origin",
            format!(
                "sampled {} memory row(s) with a session_id, but every \
                 GET /api/sessions/{{id}} probe failed (network) — inconclusive",
                candidates.len()
            ),
        );
    }
    decide_orphan_origin(&results)
}

fn decide_orphan_origin(results: &[(String, bool)]) -> HookCheck {
    let total = results.len();
    let orphans: Vec<&str> = results
        .iter()
        .filter(|(_, ok)| !ok)
        .map(|(id, _)| id.as_str())
        .collect();
    if orphans.is_empty() {
        HookCheck::pass(
            "provenance-orphan-origin",
            format!("{total}/{total} sampled memory origin session_id(s) resolve"),
        )
    } else {
        HookCheck::warn(
            "provenance-orphan-origin",
            format!(
                "{}/{total} sampled memory origin session_id(s) are orphaned \
                 (the session was hard-deleted or never existed): {}",
                orphans.len(),
                orphans.join(", ")
            ),
        )
    }
}

/// The other half of step (g) — dangling highlight origin: a memory whose
/// `kb-source-artifact` names an artifact that no longer resolves.
///
/// CT-C6 shipped this as a permanent SKIP on a stale premise ("the U3
/// provenance metas are write-only, so no read API exposes them"). CT-A1
/// parses all five back and surfaces `source_kb`/`source_artifact` on
/// `GET /api/memory/census`'s rows (and adds the reverse
/// `…/docs/{id}/memories-from`), so the check is implementable with the
/// EXISTING routes: sample census rows that carry an origin, then probe
/// `GET /api/kb/{source_kb}/docs/{artifact}`.
///
/// Cap on how many origins are probed — same "cap 5" discipline as
/// [`ORPHAN_SAMPLE_CAP`]; this is a smoke check, not an audit sweep
/// (`/kb-verify` owns sweeps).
const DANGLING_SAMPLE_CAP: usize = 5;

/// `Some(true)` = the artifact resolves (including via F3b's moves chain —
/// reqwest follows the 301 to the relocated id, so a MOVED artifact is not
/// dangling). `Some(false)` = a clean 404 on a kb this daemon does serve.
/// `None` = anything else (network, 5xx, auth) — inconclusive, and never
/// counted as dangling.
async fn artifact_resolves(
    client: &reqwest::Client,
    base: &str,
    kb: &str,
    id: &str,
) -> Option<bool> {
    let url = format!(
        "{base}/api/kb/{}/docs/{}",
        crate::http::encode_path_segment(kb),
        crate::http::encode_path_segment(id)
    );
    match client.get(&url).send().await {
        Ok(r) if r.status().is_success() => Some(true),
        Ok(r) if r.status() == reqwest::StatusCode::NOT_FOUND => Some(false),
        _ => None,
    }
}

async fn dangling_highlight_check(
    client: &reqwest::Client,
    base: &str,
    memory_kbs: &[&str],
    served_kbs: &[&str],
) -> HookCheck {
    if memory_kbs.is_empty() {
        return HookCheck::skip(
            "provenance-dangling-highlight",
            "no memory-scoped kb configured (no [kb.*] with memory_scope) — nothing to sample",
        );
    }
    // (memory id, source kb, source artifact id) for rows that carry a
    // highlight origin THIS daemon can resolve; rows naming a kb it doesn't
    // serve are counted separately (they may well live on another daemon —
    // "can't check from here" is not "dangling").
    let mut probes: Vec<(String, String, String)> = Vec::new();
    let mut unprobeable = 0usize;
    'outer: for kb in memory_kbs {
        let Some(rows) = fetch_census_page(client, base, kb).await else {
            continue;
        };
        for row in rows {
            let Some(artifact) = row.source_artifact.filter(|s| !s.is_empty()) else {
                continue;
            };
            let mem_id = row.id.unwrap_or_else(|| "?".to_string());
            match row.source_kb.filter(|s| !s.is_empty()) {
                Some(src_kb)
                    if served_kbs
                        .iter()
                        .any(|k| k.eq_ignore_ascii_case(src_kb.as_str())) =>
                {
                    probes.push((mem_id, src_kb, artifact));
                }
                _ => unprobeable += 1,
            }
            if probes.len() >= DANGLING_SAMPLE_CAP {
                break 'outer;
            }
        }
    }
    let mut results: Vec<(String, bool)> = Vec::new();
    let mut probe_failures = 0usize;
    for (mem_id, src_kb, artifact) in &probes {
        match artifact_resolves(client, base, src_kb, artifact).await {
            Some(ok) => results.push((format!("{mem_id} → {src_kb}/{artifact}"), ok)),
            None => probe_failures += 1,
        }
    }
    decide_dangling_highlight(&results, unprobeable, probe_failures)
}

/// Pure verdict for [`dangling_highlight_check`]. Every "we couldn't look"
/// branch is a SKIP — an unreadable census, an origin on a kb this daemon
/// doesn't serve, and an inconclusive probe are all silence, never a WARN
/// (a false "dangling" would send an operator hunting a memory that is
/// perfectly intact somewhere else).
fn decide_dangling_highlight(
    results: &[(String, bool)],
    unprobeable: usize,
    probe_failures: usize,
) -> HookCheck {
    let aside = |extra: &str| -> String {
        let mut parts: Vec<String> = Vec::new();
        if unprobeable > 0 {
            parts.push(format!(
                "{unprobeable} more name a source kb this daemon doesn't serve (or none at all) — not checked"
            ));
        }
        if probe_failures > 0 {
            parts.push(format!(
                "{probe_failures} probe(s) were inconclusive (network/HTTP error), NOT counted as dangling"
            ));
        }
        if parts.is_empty() {
            extra.to_string()
        } else if extra.is_empty() {
            parts.join("; ")
        } else {
            format!("{extra}; {}", parts.join("; "))
        }
    };
    if results.is_empty() {
        let detail = if probe_failures > 0 || unprobeable > 0 {
            aside("no highlight origin could actually be probed")
        } else {
            "no memory row in the sampled census page(s) carries a kb-source-artifact \
             origin (an ordinary `kb remember` records none, and a pre-CT-A1 daemon \
             doesn't surface them) — nothing to check"
                .to_string()
        };
        return HookCheck::skip("provenance-dangling-highlight", detail);
    }
    let total = results.len();
    let dangling: Vec<&str> = results
        .iter()
        .filter(|(_, ok)| !ok)
        .map(|(label, _)| label.as_str())
        .collect();
    if dangling.is_empty() {
        HookCheck::pass(
            "provenance-dangling-highlight",
            aside(&format!(
                "{total}/{total} sampled highlight origin artifact(s) resolve"
            )),
        )
    } else {
        HookCheck::warn(
            "provenance-dangling-highlight",
            aside(&format!(
                "{}/{total} sampled memory highlight origin(s) no longer resolve \
                 (the artifact was deleted, or moved outside the relocate engine — \
                 invariant #27/F3): {}",
                dangling.len(),
                dangling.join(", ")
            )),
        )
        .with_fix(
            "open the memory and re-anchor or drop its kb-source-artifact meta; if the \
             artifact was moved by hand, `kb mv` is the only path that keeps ids resolvable",
        )
    }
}

// ================================================== f) kb-code why-hook

/// Same case-insensitive kill-switch values `kb-code-why.sh` matches
/// (`case "$kill_switch" in off | 1 | true | yes)`).
fn why_hook_disabled(raw: Option<&str>) -> bool {
    match raw.map(|s| s.to_ascii_lowercase()) {
        Some(v) => matches!(v.as_str(), "off" | "1" | "true" | "yes"),
        None => false,
    }
}

fn claude_settings_path() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".claude").join("settings.json"))
}

/// Best-effort: any `"kb-code@…": true` key in the global
/// `enabledPlugins` map. A project-level `.claude/settings.json` could
/// still enable it even when this reads `false` — noted in the WARN text
/// rather than silently assumed.
fn kb_code_plugin_enabled(settings: &serde_json::Value) -> bool {
    settings
        .get("enabledPlugins")
        .and_then(|v| v.as_object())
        .map(|m| {
            m.iter()
                .any(|(k, v)| k.starts_with("kb-code@") && v.as_bool() == Some(true))
        })
        .unwrap_or(false)
}

/// The program of a hook command: its first word, without quotes.
fn hook_program(cmd: &str) -> String {
    let mut word = String::new();
    let mut quote = None;
    for c in cmd.trim_start().chars() {
        match quote {
            Some(q) if c == q => quote = None,
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c.is_whitespace() => break,
            _ => word.push(c),
        }
    }
    word
}

/// The hook wired by hand (plugins/kb-code/README.md): a `PreToolUse` command
/// in `settings.json` whose PROGRAM is a `kb-code-why.sh` that is there and
/// may be executed. A command that only names the file is not one.
fn kb_code_why_hook_wired(settings: &serde_json::Value, home: &Path) -> bool {
    settings
        .pointer("/hooks/PreToolUse")
        .and_then(|groups| groups.as_array())
        .into_iter()
        .flatten()
        .filter_map(|group| group.get("hooks")?.as_array())
        .flatten()
        .filter_map(|hook| {
            let program = hook_program(hook.get("command")?.as_str()?);
            term::resolve_home_path(&program, home)
        })
        .any(|p| p.file_name().is_some_and(|n| n == "kb-code-why.sh") && term::is_executable(&p))
}

/// `plugin_enabled` is `None` when settings.json could not be read; `wired`
/// is [`kb_code_why_hook_wired`].
fn decide_kb_code_why_hook(
    raw: Option<&str>,
    plugin_enabled: Option<bool>,
    wired: bool,
) -> HookCheck {
    if why_hook_disabled(raw) {
        return HookCheck::warn(
            "kb-code-why-hook",
            format!(
                "KB_CODE_WHY_HOOK={} disables the why-hook kill switch in this process's env",
                raw.unwrap_or_default()
            ),
        )
        .with_fix("unset KB_CODE_WHY_HOOK (or set it to anything other than off/1/true/yes) if this wasn't intentional");
    }
    match plugin_enabled {
        Some(true) => HookCheck::pass(
            "kb-code-why-hook",
            "kill switch not set in this process's env; kb-code is enabled in ~/.claude/settings.json",
        ),
        Some(false) if wired => HookCheck::pass(
            "kb-code-why-hook",
            "kill switch not set in this process's env; the hook is wired by hand in \
             ~/.claude/settings.json (PreToolUse)",
        ),
        Some(false) => HookCheck::warn(
            "kb-code-why-hook",
            "kill switch not set, but ~/.claude/settings.json neither has kb-code in \
             enabledPlugins nor runs an executable kb-code-why.sh from a PreToolUse hook \
             (global config only — a project-level settings.json could still enable it)",
        )
        .with_fix("enable the kb-code plugin (`/plugin`) or wire hooks.json manually per plugins/kb-code/README.md"),
        None => HookCheck::skip(
            "kb-code-why-hook",
            "kill switch not set in this process's env; couldn't read/parse \
             ~/.claude/settings.json to check plugin enablement (best-effort — \
             installed-plugin state isn't a stable public format)",
        ),
    }
}

fn claude_settings() -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(claude_settings_path()?).ok()?;
    serde_json::from_str(&text).ok()
}

fn kb_code_why_hook_check(settings: Option<&serde_json::Value>) -> HookCheck {
    let raw = std::env::var("KB_CODE_WHY_HOOK").ok();
    let wired = settings
        .zip(std::env::var_os("HOME"))
        .is_some_and(|(v, home)| kb_code_why_hook_wired(v, Path::new(&home)));
    decide_kb_code_why_hook(raw.as_deref(), settings.map(kb_code_plugin_enabled), wired)
}

// ============================================ h) slate marker GC (D30, v0.42)
//
// `kb slate open`/`delta` leave two client-side markers per session id
// (`slate-cursor-<sid>`, `slate-topic-<sid>`, `commands::slate`'s module
// doc point 3) that never expire on their own — a long-lived box
// accumulates one pair per session forever. D30 closes the design's open
// question by putting the GC here, beside every other `--hooks` check:
// a lint by default, `--fix` removes them.

/// 30 days — D30's marker-GC threshold.
const SLATE_MARKER_MAX_AGE_SECS: i64 = 30 * 86_400;

/// A stale slate marker file plus how old it is.
#[derive(Debug, Clone)]
struct StaleSlateMarker {
    path: PathBuf,
    age_secs: i64,
}

/// Explicit prefixes of session-marker files under `~/.cache/kb` that never
/// expire on their own. An explicit list, not a glob: a name matches only
/// when it starts with one of these literals.
///
/// `context-scent-` (`kb-recall.sh`), `beat-heartbeat-` (`kb-beat-throttle.sh`),
/// `beat-tool-` (`kb-beat-pretool.sh`, the last tool-start name sent),
/// `status-` (`kb-status-tee.sh`, the last status sent and looked at),
/// `save-` (`kb-beat.sh`, the transcript size it compares turn by turn),
/// `distill-nudged-` and `distill-scan-` (the distill nudges: already asked,
/// and how far the transcript was read), `distill-keep-` (the save reminder's
/// state, rewritten on every stop, and its pending line) and `waked-` (the `waked-kimi-<sid>` files the removed kimi wake hook left
/// behind; nothing writes them any more) are the other
/// per-session files that accumulate forever beside the slate cursor/topic
/// pair. The slate ledger is not in this list and is never touched. Files
/// younger than [`SLATE_MARKER_MAX_AGE_SECS`] are not selected — a live
/// session's cursor stays.
const SESSION_MARKER_PREFIXES: &[&str] = &[
    "slate-cursor-",
    "slate-topic-",
    "context-scent-",
    "beat-heartbeat-",
    "beat-tool-",
    "status-",
    "save-",
    "distill-nudged-",
    "distill-scan-",
    "distill-keep-",
    "waked-",
];

fn is_slate_marker_name(name: &str) -> bool {
    SESSION_MARKER_PREFIXES
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

/// Scan `kb_dir` (`~/.cache/kb`) for session-marker files whose mtime is
/// at least [`SLATE_MARKER_MAX_AGE_SECS`] old. Names come from
/// [`SESSION_MARKER_PREFIXES`] — an explicit list, not a glob. A cursor or
/// topic file younger than 30 days is never selected, and the slate ledger
/// is not a marker name so it is never selected. PURE over an
/// already-resolved directory and `now`, so the selection is unit-tested
/// with a tempdir and an explicit clock rather than the real one.
/// Best-effort: an unreadable directory, a non-file entry, or a file whose
/// mtime can't be read is skipped rather than erroring — this is a lint,
/// not a required check. Sorted by path for a stable report.
fn find_stale_slate_markers(kb_dir: &Path, now: i64) -> Vec<StaleSlateMarker> {
    let Ok(entries) = std::fs::read_dir(kb_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !is_slate_marker_name(name) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Some(age_secs) = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| now - d.as_secs() as i64)
        else {
            continue;
        };
        if age_secs >= SLATE_MARKER_MAX_AGE_SECS {
            out.push(StaleSlateMarker { path, age_secs });
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// `--fix`: remove every marker [`find_stale_slate_markers`] flags.
/// Best-effort per file (an unremovable file — permissions, a race with
/// another process — is skipped, not a hard error: this is GC, not a
/// transaction) and returns the count actually removed.
fn gc_stale_slate_markers(kb_dir: &Path, now: i64) -> usize {
    find_stale_slate_markers(kb_dir, now)
        .iter()
        .filter(|m| std::fs::remove_file(&m.path).is_ok())
        .count()
}

/// The `slate-marker-gc` check. `removed` is `Some(n)` only when `--fix`
/// ran (n may be 0); the caller always re-scans AFTER any removal, so a
/// clean result reads the same whether nothing was ever stale or `--fix`
/// just cleaned it up — the difference is which sentence is printed.
fn slate_marker_gc_check(cache_dir: Option<&Path>, now: i64, removed: Option<usize>) -> HookCheck {
    let Some(cache_dir) = cache_dir else {
        return HookCheck::skip(
            "slate-marker-gc",
            "could not resolve a cache dir — neither XDG_CACHE_HOME nor HOME is set",
        );
    };
    let kb_dir = cache_dir.join("kb");
    let stale = find_stale_slate_markers(&kb_dir, now);
    if let Some(n) = removed.filter(|n| *n > 0) {
        return HookCheck::pass(
            "slate-marker-gc",
            format!("removed {n} stale session marker(s) older than 30d (--fix)"),
        );
    }
    if stale.is_empty() {
        return HookCheck::pass(
            "slate-marker-gc",
            "no slate-cursor/slate-topic/context-scent/beat-heartbeat/beat-tool/waked marker older than 30d",
        );
    }
    let mut detail = format!(
        "{} stale session marker(s) older than 30d in {}:",
        stale.len(),
        kb_dir.display()
    );
    for m in stale.iter().take(5) {
        detail.push_str(&format!(
            "\n      {} ({})",
            m.path.display(),
            fmt_age(m.age_secs)
        ));
    }
    if stale.len() > 5 {
        detail.push_str(&format!("\n      … and {} more", stale.len() - 5));
    }
    HookCheck::warn("slate-marker-gc", detail).with_fix("kb doctor --hooks --fix removes them")
}
/// v0.44 X6 - queued work the hooks/CLI promised and has not yet delivered:
/// `kb remember` writes spooled while the daemon was slow/down
/// (`<cache>/kb/outbox/*.json`, `.rejected` = refused for good) and raw
/// transcripts parked by a failed capture (`capture-spool/*.jsonl`). Silence
/// here used to mean "all delivered" and "never looked" alike.
fn outbox_check(cache_dir: Option<&Path>) -> HookCheck {
    let Some(cache_dir) = cache_dir else {
        return HookCheck::skip(
            "outbox",
            "could not resolve a cache dir - neither XDG_CACHE_HOME nor HOME is set",
        );
    };
    let count = |dir: &Path, ext: &str| -> usize {
        std::fs::read_dir(dir)
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.path().extension().is_some_and(|x| x == ext))
                    .count()
            })
            .unwrap_or(0)
    };
    let outbox = cache_dir.join("kb").join("outbox");
    let spool = crate::commands::sessions_capture::spool_dir()
        .unwrap_or_else(|| cache_dir.join("kb").join("capture-spool"));
    let pending = count(&outbox, "json");
    let rejected = count(&outbox, "rejected");
    let spooled = count(&spool, "jsonl");
    if pending + rejected + spooled == 0 {
        return HookCheck::pass(
            "outbox",
            "no queued `kb remember` writes, no spooled captures",
        );
    }
    let mut parts = Vec::new();
    if pending > 0 {
        parts.push(format!("{pending} queued `kb remember` write(s)"));
    }
    if rejected > 0 {
        parts.push(format!("{rejected} refused write(s) parked as .rejected"));
    }
    if spooled > 0 {
        parts.push(format!(
            "{spooled} spooled capture(s) in {}",
            spool.display()
        ));
    }
    let c = HookCheck::warn("outbox", parts.join("; "));
    match outbox_fix(pending, spooled) {
        Some(fix) => c.with_fix(fix),
        None => c.with_fix("inspect/delete the .rejected files under the outbox dir"),
    }
}

/// The `outbox` fix text for `pending` queued writes and `spooled` captures.
/// A spooled capture is NOT only a manual job: the capture hook drains a spool
/// too large for its own slice in the background, so the text says so.
fn outbox_fix(pending: usize, spooled: usize) -> Option<String> {
    let mut fixes = Vec::new();
    if pending > 0 {
        fixes.push("`kb outbox flush`");
    }
    if spooled > 0 {
        fixes.push(
            "`kb sessions capture --replay-spool` (or wait: the next capture drains a large spool in the background)",
        );
    }
    (!fixes.is_empty()).then(|| fixes.join(" / "))
}

// ============================================ i) recall-outcome census
//
// `kb doctor --hooks` used to probe Claude's marker files and could PASS
// while codex/grok/omp captures carried no `<!--kb-recall/1` markers.
// The census is the three V0039 columns (`recall_marker_parsed` /
// `recall_fallback_parsed` / `recall_failed`), summed per harness over the
// newest capture. No HTTP route exposes that breakdown, so a loopback
// daemon is read from its own sessions sqlite (read-only). A down daemon
// is a SKIP, never a failure — silence is not evidence.

/// 48 hours. A tarball younger than this is fresh; exactly this age is not.
const BACKUP_FRESH_MAX_SECS: i64 = 48 * 3_600;

#[derive(Debug, Clone, PartialEq, Eq)]
struct HarnessRecallCensus {
    harness: String,
    /// Main-session captures; every number below is over these only.
    captures: u64,
    /// Subagent captures (`root_session_id` set): no memory is injected into
    /// them, so they are counted and not judged.
    subagents: u64,
    /// Newest captures whose `recall_marker_parsed` is non-NULL. NULL is
    /// "not yet censused", not a measured zero.
    censused: u64,
    marker_parsed: u64,
    fallback: u64,
    failed: u64,
}

/// Harnesses that run a `UserPromptSubmit` hook but discard an allowing hook's
/// output (per the hooks manual shipped with grok 1.0.13), so their transcripts
/// cannot carry a `kb-recall/1` marker. Remove an entry when a release delivers
/// that context.
const HARNESSES_WITHOUT_PROMPT_INJECTION: &[&str] = &["grok"];

/// A measured zero that is expected. Any fallback or failed hit makes the row
/// judged normally (a real parse gap); an uncensused row is not a zero at all.
fn expected_zero(r: &HarnessRecallCensus) -> bool {
    HARNESSES_WITHOUT_PROMPT_INJECTION.contains(&r.harness.as_str())
        && r.captures > 0
        && r.censused > 0
        && r.marker_parsed == 0
        && r.fallback == 0
        && r.failed == 0
}

/// ` (+N subagent captures, not judged)`, or nothing.
fn subagent_note(n: u64) -> String {
    if n == 0 {
        String::new()
    } else {
        format!(" (+{n} subagent captures, not judged)")
    }
}

fn decide_recall_outcomes(rows: &[HarnessRecallCensus]) -> HookCheck {
    if rows.iter().all(|r| r.captures == 0) {
        let subagents = subagent_note(rows.iter().map(|r| r.subagents).sum());
        let main = if subagents.is_empty() {
            ""
        } else {
            "main-session "
        };
        return HookCheck::skip(
            "recall-outcomes",
            format!("sessions census has no {main}captures{subagents} — nothing to check"),
        );
    }
    let (exempt, judged): (Vec<&HarnessRecallCensus>, Vec<&HarnessRecallCensus>) = rows
        .iter()
        .filter(|r| r.captures > 0)
        .partition(|r| expected_zero(r));
    let note = exempt
        .iter()
        .map(|r| {
            format!(
                "{}: {} captures; this harness does not add hook output to the prompt, \
                 so no recall marker is expected",
                r.harness, r.captures
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    if judged.is_empty() {
        return HookCheck::skip("recall-outcomes", note);
    }
    let noted = |detail: String| {
        if note.is_empty() {
            detail
        } else {
            format!("{detail}; {note}")
        }
    };
    let silent: Vec<&HarnessRecallCensus> = judged
        .iter()
        .copied()
        .filter(|r| r.censused > 0 && r.marker_parsed == 0)
        .collect();
    if !silent.is_empty() {
        let detail = silent
            .iter()
            .map(|r| {
                format!(
                    "{}: {} captures{}, marker_parsed={}, fallback={}, failed={}",
                    r.harness,
                    r.captures,
                    subagent_note(r.subagents),
                    r.marker_parsed,
                    r.fallback,
                    r.failed
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        return HookCheck::warn(
            "recall-outcomes",
            noted(format!(
                "harness with captures but zero parsed recall markers: {detail}"
            )),
        )
        .with_fix(
            "wire that harness's recall hook so captures carry <!--kb-recall/1 \
             markers (plugins/kb-memory/hooks); this check does not stop capture",
        );
    }
    if judged.iter().all(|r| r.censused == 0) {
        let names = judged
            .iter()
            .map(|r| r.harness.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        return HookCheck::skip(
            "recall-outcomes",
            noted(format!(
                "{names}: captures exist but none carry a recall census yet \
                 (recall_marker_parsed is NULL — not a measured zero)"
            )),
        );
    }
    let (marker_parsed, fallback, failed) = judged.iter().fold((0u64, 0u64, 0u64), |acc, r| {
        (
            acc.0 + r.marker_parsed,
            acc.1 + r.fallback,
            acc.2 + r.failed,
        )
    });
    let harnesses: Vec<&str> = judged
        .iter()
        .filter(|r| r.marker_parsed > 0)
        .map(|r| r.harness.as_str())
        .collect();
    let subagents = subagent_note(rows.iter().map(|r| r.subagents).sum());
    HookCheck::pass(
        "recall-outcomes",
        noted(format!(
            "{} harness(es) with captures have parsed recall markers ({}; \
             marker_parsed={marker_parsed}, fallback={fallback}, failed={failed}){subagents}",
            harnesses.len(),
            harnesses.join(", ")
        )),
    )
}

fn daemon_base_is_loopback(base: &str) -> bool {
    let rest = base
        .trim()
        .trim_end_matches('/')
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    let host = rest.split('/').next().unwrap_or("");
    let host = if let Some(inner) = host.strip_prefix('[') {
        inner.split(']').next().unwrap_or("")
    } else {
        host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host)
    };
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

/// The state dir of the daemon this command was asked about: its name comes
/// from the `--config` file when one is given, else from the default one.
fn resolve_kb_paths(config: Option<&PathBuf>) -> Option<kb_core::paths::KbPaths> {
    let cfg_path = crate::commands::resolve_config_path(config).ok()?;
    let cfg = crate::commands::load_config_or_default(&cfg_path).ok()?;
    let name = cfg.daemon.name.unwrap_or_else(|| "default".to_string());
    kb_core::paths::KbPaths::new(name).ok()
}

/// Read-only `sqlite3 -json`. Never creates a database: the file is checked
/// first, and `-readonly` is the backstop.
fn sqlite_json(db: &Path, sql: &str) -> Result<serde_json::Value, String> {
    if !db.is_file() {
        return Err(format!("no sqlite file at {}", db.display()));
    }
    let output = std::process::Command::new("sqlite3")
        // Not `-noinit` and `-ifexists`: an sqlite3 of 2024 refuses both.
        .arg("-init")
        .arg("/dev/null")
        .arg("-readonly")
        .arg("-json")
        .arg("-bail")
        .arg("-cmd")
        .arg(".timeout 2000")
        .arg(db)
        .arg(sql)
        .output()
        .map_err(|e| format!("sqlite3: {e}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        let err = err.trim();
        return Err(if err.is_empty() {
            format!("sqlite3 {} exited {}", db.display(), output.status)
        } else {
            format!("sqlite3 {}: {err}", db.display())
        });
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let text = text.trim();
    if text.is_empty() {
        return Ok(serde_json::Value::Array(Vec::new()));
    }
    serde_json::from_str(text).map_err(|e| format!("parse sqlite3 json: {e}"))
}

fn u64_from_json(v: &serde_json::Value) -> u64 {
    v.as_u64()
        .or_else(|| v.as_i64().map(|n| n.max(0) as u64))
        .unwrap_or(0)
}

fn query_harness_census(db: &Path) -> Result<Vec<HarnessRecallCensus>, String> {
    let value = sqlite_json(
        db,
        "SELECT harness, \
                SUM(CASE WHEN root_session_id IS NULL THEN 1 ELSE 0 END) AS captures, \
                SUM(CASE WHEN root_session_id IS NULL THEN 0 ELSE 1 END) AS subagents, \
                SUM(CASE WHEN root_session_id IS NULL AND recall_marker_parsed IS NOT NULL THEN 1 ELSE 0 END) AS censused, \
                COALESCE(SUM(CASE WHEN root_session_id IS NULL THEN recall_marker_parsed END), 0) AS marker_parsed, \
                COALESCE(SUM(CASE WHEN root_session_id IS NULL THEN recall_fallback_parsed END), 0) AS fallback, \
                COALESCE(SUM(CASE WHEN root_session_id IS NULL THEN recall_failed END), 0) AS failed \
         FROM sessions \
         WHERE is_newest = 1 \
         GROUP BY harness",
    )?;
    let Some(rows) = value.as_array() else {
        return Err(format!(
            "sessions census from {} was not a JSON array",
            db.display()
        ));
    };
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let harness = row
            .get("harness")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();
        out.push(HarnessRecallCensus {
            harness,
            captures: row.get("captures").map(u64_from_json).unwrap_or(0),
            subagents: row.get("subagents").map(u64_from_json).unwrap_or(0),
            censused: row.get("censused").map(u64_from_json).unwrap_or(0),
            marker_parsed: row.get("marker_parsed").map(u64_from_json).unwrap_or(0),
            fallback: row.get("fallback").map(u64_from_json).unwrap_or(0),
            failed: row.get("failed").map(u64_from_json).unwrap_or(0),
        });
    }
    Ok(out)
}

fn merge_census(into: &mut Vec<HarnessRecallCensus>, rows: Vec<HarnessRecallCensus>) {
    for row in rows {
        if let Some(existing) = into.iter_mut().find(|e| e.harness == row.harness) {
            existing.captures += row.captures;
            existing.subagents += row.subagents;
            existing.censused += row.censused;
            existing.marker_parsed += row.marker_parsed;
            existing.fallback += row.fallback;
            existing.failed += row.failed;
        } else {
            into.push(row);
        }
    }
    into.sort_by(|a, b| a.harness.cmp(&b.harness));
}

fn read_harness_census(
    paths: &kb_core::paths::KbPaths,
    kbs: &[KbLite],
) -> Result<Vec<HarnessRecallCensus>, String> {
    let mut merged = Vec::new();
    let mut errors = Vec::new();
    let mut queried = 0usize;
    for kb in kbs {
        let Ok(name) = kb_core::types::KbName::new(kb.name.as_str()) else {
            continue;
        };
        let db = paths.kb_sqlite(&name);
        if !db.is_file() {
            continue;
        }
        queried += 1;
        match query_harness_census(&db) {
            Ok(rows) => merge_census(&mut merged, rows),
            Err(e) => errors.push(format!("{}: {e}", kb.name)),
        }
    }
    if merged.is_empty() && queried > 0 && errors.len() == queried {
        return Err(errors.join("; "));
    }
    Ok(merged)
}

fn recall_outcomes_check(
    kbs: &[KbLite],
    base: &str,
    config: Option<&PathBuf>,
    daemon: &Result<DaemonStamp, String>,
) -> HookCheck {
    if !daemon_base_is_loopback(base) {
        return HookCheck::skip(
            "recall-outcomes",
            format!(
                "daemon at {base} is not loopback — the per-harness sessions \
                 census is this box's sessions sqlite, not an HTTP route"
            ),
        );
    }
    let Some(paths) = resolve_kb_paths(config) else {
        return HookCheck::warn(
            "recall-outcomes",
            "daemon is up but the state dir could not be resolved — sessions census unread",
        );
    };
    recall_outcomes_report(&paths, kbs, base, daemon)
}

/// The census of `paths` (the state dir THIS host can read). A loopback daemon
/// may still keep its state elsewhere (a container with its own volume): the
/// local sessions database is then a leftover and says nothing about it, so it
/// is not read. Same marker comparison as `backup_age_report`.
fn recall_outcomes_report(
    paths: &kb_core::paths::KbPaths,
    kbs: &[KbLite],
    base: &str,
    daemon: &Result<DaemonStamp, String>,
) -> HookCheck {
    if decide_state_ownership(daemon, paths.read_state_instance().as_deref())
        == StateOwnership::Elsewhere
    {
        return HookCheck::skip(
            "recall-outcomes",
            format!(
                "the daemon at {base} keeps its state elsewhere (its state-instance marker differs from this host's <state>/), so this host's sessions database was not read; `kb slo status --kb <sessions corpus>` asks the daemon itself"
            ),
        );
    }
    match read_harness_census(paths, kbs) {
        Ok(rows) => decide_recall_outcomes(&rows),
        Err(e) => HookCheck::warn(
            "recall-outcomes",
            format!("daemon is up but the sessions census could not be read: {e}"),
        ),
    }
}

// ============================================ i2) harness capture memories
//
// Item 17 remainder: one row per harness that captured in the last 7 days
// and wrote zero successful memories (`memory_count` on GET /api/sessions).
// WARN, never FAIL. A down sessions corpus is a SKIP — the same posture as
// the other daemon-down checks. The fetch copies `ledger_liveness_check`'s
// client.get / status / json shape; it does not open sqlite.

/// Captures started at or after `now - 7d` are in the window.
const HARNESS_MEMORY_WINDOW_SECS: i64 = 7 * 24 * 3_600;
const HARNESS_MEMORY_PAGE: &str = "200";
const HARNESS_MEMORY_MAX_PAGES: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
struct HarnessMemoryRow {
    harness: String,
    captures: u64,
    /// Subagent sessions under those captures (the list's `child_count`; the
    /// default list hides their own rows).
    subagents: u64,
    memories: u64,
}

#[derive(Debug, Clone, serde::Deserialize)]
struct SessionCaptureLite {
    #[serde(default)]
    harness: String,
    started_at: i64,
    #[serde(default)]
    memory_count: u64,
    #[serde(default)]
    child_count: u64,
}

#[derive(Debug, Clone, serde::Deserialize)]
struct SessionsCapturePage {
    #[serde(default)]
    sessions: Vec<SessionCaptureLite>,
    #[serde(default)]
    next_cursor: Option<i64>,
    #[serde(default)]
    next_cursor_id: Option<String>,
}

fn fold_harness_memories(sessions: &[SessionCaptureLite], now: i64) -> Vec<HarnessMemoryRow> {
    let cutoff = now.saturating_sub(HARNESS_MEMORY_WINDOW_SECS);
    let mut rows: Vec<HarnessMemoryRow> = Vec::new();
    for s in sessions {
        if s.started_at < cutoff {
            continue;
        }
        let harness = if s.harness.is_empty() {
            "unknown".to_string()
        } else {
            s.harness.clone()
        };
        if let Some(row) = rows.iter_mut().find(|r| r.harness == harness) {
            row.captures += 1;
            row.subagents = row.subagents.saturating_add(s.child_count);
            row.memories = row.memories.saturating_add(s.memory_count);
        } else {
            rows.push(HarnessMemoryRow {
                harness,
                captures: 1,
                subagents: s.child_count,
                memories: s.memory_count,
            });
        }
    }
    rows.sort_by(|a, b| a.harness.cmp(&b.harness));
    rows
}

/// `window_complete` is false when the probe stopped while every fetched
/// capture was still inside 7 days and another page remained. A named
/// silent harness is still a WARN — that row was observed. A clean sample
/// that did not cover the window is a SKIP, not a pass.
fn decide_harness_memories(rows: &[HarnessMemoryRow], window_complete: bool) -> HookCheck {
    let silent: Vec<&HarnessMemoryRow> = rows
        .iter()
        .filter(|r| r.captures > 0 && r.memories == 0)
        .collect();
    if !silent.is_empty() {
        let mut detail =
            String::from("harness with captures in the last 7 days and zero successful memories:");
        for r in &silent {
            detail.push_str(&format!(
                "\n      {}: {} captures{}, 0 memories",
                r.harness,
                r.captures,
                subagent_note(r.subagents)
            ));
        }
        return HookCheck::warn("harness-memories", detail);
    }
    if !window_complete {
        return HookCheck::skip(
            "harness-memories",
            "sessions list exceeded the 7-day probe cap — harness outcomes inconclusive",
        );
    }
    if rows.iter().all(|r| r.captures == 0) {
        return HookCheck::skip(
            "harness-memories",
            "no captures in the last 7 days — nothing to check",
        );
    }
    HookCheck::pass(
        "harness-memories",
        "every harness with captures in the last 7 days has at least one successful memory",
    )
}

fn skip_sessions_down(detail: impl Into<String>) -> HookCheck {
    HookCheck::skip("harness-memories", detail)
}

async fn harness_memories_check(client: &reqwest::Client, base: &str, now: i64) -> HookCheck {
    let cutoff = now.saturating_sub(HARNESS_MEMORY_WINDOW_SECS);
    let mut cursor: Option<i64> = None;
    let mut cursor_id: Option<String> = None;
    let mut seen: Vec<SessionCaptureLite> = Vec::new();
    let mut window_complete = false;
    for page in 0..HARNESS_MEMORY_MAX_PAGES {
        let mut url = format!("{base}/api/sessions?limit={HARNESS_MEMORY_PAGE}");
        if let Some(c) = cursor {
            url.push_str(&format!("&cursor={c}"));
        }
        if let Some(id) = &cursor_id {
            url.push_str("&cursor_id=");
            url.push_str(&crate::http::encode_path_segment(id));
        }
        let list: SessionsCapturePage = match client.get(&url).send().await {
            Ok(r) if r.status().is_success() => match r.json().await {
                Ok(v) => v,
                Err(e) => {
                    return skip_sessions_down(format!(
                        "sessions corpus at {url} returned an unparsable body ({e}) — skipping harness outcomes"
                    ));
                }
            },
            Ok(r) => {
                return skip_sessions_down(format!(
                    "sessions corpus down at {url}: HTTP {} — not probing harness outcomes",
                    r.status()
                ));
            }
            Err(e) => {
                return skip_sessions_down(format!(
                    "sessions corpus down at {url}: {e} — not probing harness outcomes"
                ));
            }
        };
        let exhausted = list.sessions.iter().any(|s| s.started_at < cutoff);
        let next_cursor = list.next_cursor;
        let next_id = list.next_cursor_id.filter(|s| !s.is_empty());
        seen.extend(list.sessions);
        if exhausted || next_cursor.is_none() {
            window_complete = true;
            break;
        }
        if page + 1 == HARNESS_MEMORY_MAX_PAGES {
            break;
        }
        cursor = next_cursor;
        cursor_id = next_id;
    }
    decide_harness_memories(&fold_harness_memories(&seen, now), window_complete)
}

// ============================================ j) unwired doclens consumer
//
// kb extracts code-ref HINTS whether or not a kb-code daemon is configured
// (invariant #2). This check only NAMES a corpus whose refs have nowhere to
// go (`code_refs` exist, `code_url` is null). It does not gate extraction.

#[derive(Debug, Clone, PartialEq, Eq)]
struct DoclensCorpus {
    kb: String,
    code_url: Option<String>,
    /// `None` = couldn't count. `Some(0)` = extracted nothing. `Some(n)` = n rows.
    code_refs: Option<u64>,
}

fn code_url_wired(url: &Option<String>) -> bool {
    url.as_deref().is_some_and(|s| !s.trim().is_empty())
}

fn decide_doclens_consumer(rows: &[DoclensCorpus]) -> HookCheck {
    let unwired: Vec<&DoclensCorpus> = rows
        .iter()
        .filter(|r| r.code_refs.is_some_and(|n| n > 0) && !code_url_wired(&r.code_url))
        .collect();
    if !unwired.is_empty() {
        let names = unwired
            .iter()
            .map(|r| {
                format!(
                    "{} (code_refs={}, code_url is null)",
                    r.kb,
                    r.code_refs.unwrap_or(0)
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        return HookCheck::warn(
            "doclens-consumer",
            format!("doclens unwired for {names}; extraction is not gated"),
        )
        .with_fix(
            "set [kb.<name>] code_url to the kb-code daemon doclens reads — \
             extraction keeps running either way; this check does not gate it",
        );
    }
    if rows.is_empty() {
        return HookCheck::skip("doclens-consumer", "no corpora to check");
    }
    let inconclusive = rows.iter().filter(|r| r.code_refs.is_none()).count();
    let with_refs = rows
        .iter()
        .filter(|r| r.code_refs.is_some_and(|n| n > 0))
        .count();
    if with_refs == 0 && inconclusive == rows.len() {
        return HookCheck::skip(
            "doclens-consumer",
            "could not tell whether code_refs exist — not gating extraction",
        );
    }
    if with_refs == 0 {
        return HookCheck::pass(
            "doclens-consumer",
            "no extracted code refs — doclens has nothing to consume; extraction is not gated",
        );
    }
    HookCheck::pass(
        "doclens-consumer",
        format!("{with_refs} corpus(es) with code_refs have a code_url; extraction is not gated"),
    )
}

fn query_code_ref_count(db: &Path) -> Result<u64, String> {
    let value = sqlite_json(db, "SELECT COUNT(*) AS n FROM code_refs")?;
    let n = value
        .as_array()
        .and_then(|rows| rows.first())
        .and_then(|row| row.get("n"))
        .map(u64_from_json)
        .ok_or_else(|| format!("code_refs count from {} was not a row", db.display()))?;
    Ok(n)
}

#[derive(Debug, serde::Deserialize)]
struct CodeRefsFeedLite {
    #[serde(default)]
    docs: Vec<CodeRefsDocLite>,
    #[serde(default)]
    next_cursor: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
struct CodeRefsDocLite {
    #[serde(default)]
    ref_count: u64,
}

/// Existence probe when the local sqlite can't be read. Stops at the first
/// page that has a ref. Exhausting the feed with a zero sum is an honest
/// zero; hitting the page cap with more pages left is inconclusive (`None`),
/// never a fabricated "no refs".
async fn code_refs_via_http(client: &reqwest::Client, base: &str, kb: &str) -> Option<u64> {
    let mut cursor: Option<String> = None;
    let mut seen = 0u64;
    for _ in 0..4 {
        let mut url = format!(
            "{base}/api/kb/{}/code-refs?limit=50&refs=0",
            crate::http::encode_path_segment(kb)
        );
        if let Some(c) = &cursor {
            url.push_str("&cursor=");
            url.push_str(&crate::http::encode_path_segment(c));
        }
        let feed: CodeRefsFeedLite = match client.get(&url).send().await {
            Ok(r) if r.status().is_success() => match r.json().await {
                Ok(v) => v,
                Err(_) => return None,
            },
            _ => return None,
        };
        for doc in &feed.docs {
            seen = seen.saturating_add(doc.ref_count);
        }
        if seen > 0 {
            return Some(seen);
        }
        match feed.next_cursor {
            Some(next) if !next.is_empty() => cursor = Some(next),
            _ => return Some(0),
        }
    }
    None
}

async fn count_code_refs(
    client: &reqwest::Client,
    base: &str,
    kb: &KbLite,
    paths: Option<&kb_core::paths::KbPaths>,
) -> Option<u64> {
    if let Some(paths) = paths {
        if let Ok(name) = kb_core::types::KbName::new(kb.name.as_str()) {
            let db = paths.kb_sqlite(&name);
            if db.is_file() {
                if let Ok(n) = query_code_ref_count(&db) {
                    return Some(n);
                }
            }
        }
    }
    code_refs_via_http(client, base, &kb.name).await
}

async fn doclens_consumer_check(
    client: &reqwest::Client,
    base: &str,
    kbs: &[KbLite],
    config: Option<&PathBuf>,
) -> HookCheck {
    let paths = resolve_kb_paths(config);
    let mut rows = Vec::with_capacity(kbs.len());
    for kb in kbs {
        let code_refs = count_code_refs(client, base, kb, paths.as_ref()).await;
        rows.push(DoclensCorpus {
            kb: kb.name.clone(),
            code_url: kb.code_url.clone(),
            code_refs,
        });
    }
    decide_doclens_consumer(&rows)
}

// ============================================ k) backup age
//
// Evaluated PER KB. A kb is any `<state>/<kb>/` that holds an `index.db`;
// its backup is the newest `<kb>-YYYYMMDD-HHMMSS.tar.gz` under
// `<state>/exports/` (the name both the CLI and the daemon schedule write,
// `kb_core::storage::backup::newest_scheduled_tarball`). A stray file, an
// `--out` tarball or another kb's export never counts, and a zero-byte
// file is not a backup. The check does not shell out to backup.
//
//   * no tarball, or an empty one      -> FAIL, naming the kb
//   * newest older than 48h            -> WARN, naming the kb, UNLESS no
//     packed source changed since it (the same stat probe the scheduler
//     uses): an idle kb is skipped on purpose and is not stale
//   * otherwise                        -> PASS
//
// The fix is always `kb backup --all`. An unresolvable state dir is a SKIP.

/// `Some(age)` is the newest tarball's age in seconds (negative = clock
/// skew, treated as fresh). `None` is a kb with no tarball.
fn classify_backup_age(newest_age_secs: Option<i64>) -> CheckStatus {
    match newest_age_secs {
        Some(age) if age < BACKUP_FRESH_MAX_SECS => CheckStatus::Pass,
        Some(_) => CheckStatus::Warn,
        None => CheckStatus::Fail,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum KbExport {
    /// No `<kb>-<stamp>.tar.gz` at all.
    None,
    /// The newest one is zero bytes (a failed write or a truncation).
    Empty {
        name: String,
    },
    /// Newest tarball exists and nothing it packs has changed since.
    Idle {
        age_secs: i64,
        name: String,
    },
    Newest {
        age_secs: i64,
        name: String,
    },
}

#[derive(Debug, PartialEq, Eq)]
struct KbExportRow {
    kb: String,
    export: KbExport,
    /// The newest tarball has its `.uploaded` marker (the off-host copy
    /// landed). Meaningless for `KbExport::None`.
    uploaded: bool,
}

/// One row per kb with state, sorted by name. `Err` is an unreadable
/// state dir. `configured` (the daemon's own kb list, when reachable)
/// restricts the scan to the kbs the schedule actually backs up, so the
/// kb that carries the daemon-scope members is chosen from the same set,
/// through the same helper (`daemon_scope_kb`), as the schedule and
/// `kb backup --all`.
fn scan_kb_exports(
    paths: &kb_core::paths::KbPaths,
    now: i64,
    configured: Option<&[String]>,
) -> Result<Vec<KbExportRow>, String> {
    let entries = match std::fs::read_dir(&paths.state) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
    };
    let mut kbs: Vec<kb_core::types::KbName> = entries
        .flatten()
        .filter(|e| e.path().join("index.db").is_file())
        .filter_map(|e| {
            e.file_name()
                .to_str()
                .and_then(|n| kb_core::types::KbName::new(n).ok())
        })
        .filter(|k| configured.is_none_or(|c| c.iter().any(|n| n == k.as_str())))
        .collect();
    kbs.sort();
    let daemon_scope = kb_core::storage::backup::daemon_scope_kb(kbs.iter().map(|k| k.as_str()))
        .map(str::to_string);
    let mut rows = Vec::with_capacity(kbs.len());
    for kb in kbs.iter() {
        let carries_daemon = daemon_scope.as_deref() == Some(kb.as_str());
        let mut uploaded = false;
        let export =
            match kb_core::storage::backup::newest_scheduled_tarball(&paths.exports, kb.as_str()) {
                None => KbExport::None,
                Some((path, mtime)) => {
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or_default()
                        .to_string();
                    let len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                    uploaded = kb_core::storage::backup::is_uploaded(&path);
                    let age_secs = mtime
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| now - d.as_secs() as i64)
                        .unwrap_or(0);
                    if len == 0 {
                        KbExport::Empty { name }
                    } else if kb_core::storage::backup::should_skip_scheduled_backup(
                        paths,
                        kb,
                        carries_daemon,
                    ) {
                        KbExport::Idle { age_secs, name }
                    } else {
                        KbExport::Newest { age_secs, name }
                    }
                }
            };
        rows.push(KbExportRow {
            kb: kb.as_str().to_string(),
            export,
            uploaded,
        });
    }
    Ok(rows)
}

const BACKUP_FIX: &str = "kb backup --all";
const OFFHOST_FIX: &str =
    "check [backup] remote_cmd/remote_dest; the daemon schedule retries an un-uploaded tarball each tick";

fn worse(a: CheckStatus, b: CheckStatus) -> CheckStatus {
    match (a, b) {
        (CheckStatus::Fail, _) | (_, CheckStatus::Fail) => CheckStatus::Fail,
        (CheckStatus::Warn, _) | (_, CheckStatus::Warn) => CheckStatus::Warn,
        _ => CheckStatus::Pass,
    }
}

/// One check per kb, id `backup-age:<kb>` (stable, so a script can key on
/// it). `offhost_expected` is `[backup]` having a complete remote copy
/// configured: only then does a tarball without its `.uploaded` marker mean
/// "never made it off the host" — otherwise local-only is the operator's
/// choice and not a finding.
fn decide_backup_age(
    view: Result<Vec<KbExportRow>, String>,
    offhost_expected: bool,
) -> Vec<HookCheck> {
    let rows = match view {
        Err(err) => {
            return vec![
                HookCheck::warn("backup-age", format!("could not read <state>/: {err}"))
                    .with_fix(BACKUP_FIX),
            ]
        }
        Ok(rows) => rows,
    };
    if rows.is_empty() {
        return vec![HookCheck::skip(
            "backup-age",
            "no kb state under <state>/ — nothing to back up",
        )];
    }
    rows.iter()
        .map(|row| {
            let id = format!("backup-age:{}", row.kb);
            let (age_status, mut detail) = match &row.export {
                KbExport::None => (
                    CheckStatus::Fail,
                    format!("no <state>/exports/{}-<stamp>.tar.gz", row.kb),
                ),
                KbExport::Empty { name } => {
                    (CheckStatus::Fail, format!("newest tarball {name} is empty"))
                }
                KbExport::Idle { age_secs, name } => (
                    CheckStatus::Pass,
                    format!(
                        "idle, {name} ({} old) still covers it",
                        fmt_age((*age_secs).max(0))
                    ),
                ),
                KbExport::Newest { age_secs, name } => {
                    let status = classify_backup_age(Some(*age_secs));
                    let what = if status == CheckStatus::Pass {
                        format!("{name} is {} old", fmt_age((*age_secs).max(0)))
                    } else {
                        format!(
                            "STALE, {name} is {} old (older than 48h) and the kb changed since",
                            fmt_age((*age_secs).max(0))
                        )
                    };
                    (status, what)
                }
            };
            let have_tarball =
                matches!(row.export, KbExport::Idle { .. } | KbExport::Newest { .. });
            let not_offhost = offhost_expected && have_tarball && !row.uploaded;
            let mut status = age_status;
            if not_offhost {
                status = worse(status, CheckStatus::Warn);
                detail.push_str("; the newest tarball never reached the off-host target");
            }
            let check = HookCheck::new(id, status, detail);
            match (age_status != CheckStatus::Pass, not_offhost) {
                (true, true) => check.with_fix(format!("{BACKUP_FIX}; {OFFHOST_FIX}")),
                (true, false) => check.with_fix(BACKUP_FIX),
                (false, true) => check.with_fix(OFFHOST_FIX),
                (false, false) => check,
            }
        })
        .collect()
}

/// Whether the state dir THIS CLI reads is the one the daemon it reached
/// uses. Decided from positive evidence only: the daemon's `state_instance`
/// marker (`GET /api/identity`) against the marker in the local state dir.
#[derive(Debug, Clone, PartialEq, Eq)]
enum StateOwnership {
    /// Same marker: the local `<state>/` IS the daemon's.
    Same,
    /// The daemon served a marker and the local state dir has a different one
    /// (or none): the daemon keeps its state somewhere this host cannot see.
    Elsewhere,
    /// The daemon predates the marker (or could not persist one): nothing to
    /// compare, so nothing is claimed either way.
    NotVerified,
    /// The daemon could not be asked.
    Unreachable(String),
}

fn decide_state_ownership(
    daemon: &Result<DaemonStamp, String>,
    local_marker: Option<&str>,
) -> StateOwnership {
    match daemon {
        Err(e) => StateOwnership::Unreachable(e.clone()),
        Ok(d) => match d.state_instance.as_deref().filter(|m| !m.is_empty()) {
            None => StateOwnership::NotVerified,
            Some(theirs) if local_marker == Some(theirs) => StateOwnership::Same,
            Some(_) => StateOwnership::Elsewhere,
        },
    }
}

/// The single `backup-age` SKIP for a daemon whose state lives elsewhere.
/// `--strict` never trips on a SKIP.
fn backup_age_elsewhere_skip(base: &str) -> HookCheck {
    HookCheck::skip(
        "backup-age",
        format!(
            "the daemon at {base} keeps its state elsewhere (its state-instance marker differs from this host's <state>/), so backup age is not reported from here; check backups where the daemon runs, e.g. `kb doctor --hooks` inside its container"
        ),
    )
}

/// The note that rides beside the local-state findings when the ownership
/// could not be established (legacy daemon, daemon down).
fn backup_age_origin_note(ownership: &StateOwnership, base: &str) -> Option<HookCheck> {
    match ownership {
        StateOwnership::NotVerified => Some(HookCheck::skip(
            "backup-age-origin",
            format!(
                "the daemon at {base} reports no state-instance marker (an older daemon), so it was not verified that this host's <state>/ is the state it uses"
            ),
        )),
        StateOwnership::Unreachable(e) => Some(HookCheck::skip(
            "backup-age-origin",
            format!(
                "the daemon at {base} is unreachable ({e}): reporting this host's local <state>/, not verified to be the state the daemon uses"
            ),
        )),
        StateOwnership::Same | StateOwnership::Elsewhere => None,
    }
}

fn backup_age_checks(
    now: i64,
    config: Option<&PathBuf>,
    configured: Option<&[String]>,
    daemon: &Result<DaemonStamp, String>,
    base: &str,
) -> Vec<HookCheck> {
    let Some(paths) = resolve_kb_paths(config) else {
        return vec![HookCheck::skip(
            "backup-age",
            "could not resolve the state dir — not checking <state>/exports/",
        )];
    };
    let loaded = crate::commands::resolve_config_path(config)
        .and_then(|p| crate::commands::load_config_or_default(&p));
    backup_age_report(&paths, now, loaded, configured, daemon, base)
}

/// The `backup-age` findings for `paths` (the state dir THIS host can read),
/// given what the daemon at `base` said about its own state dir.
///
/// A daemon whose state-instance marker differs from `paths`' own is keeping
/// its state somewhere else (a container, another host): the local
/// `<state>/exports` is then a dead leftover, so it is not scanned and one
/// SKIP says where to look instead. Same marker = byte-identical to the
/// pre-marker behaviour; a legacy or unreachable daemon keeps reporting the
/// local state and adds a `backup-age-origin` SKIP saying that was not verified.
fn backup_age_report(
    paths: &kb_core::paths::KbPaths,
    now: i64,
    loaded: Result<kb_core::config::KbConfig>,
    configured: Option<&[String]>,
    daemon: &Result<DaemonStamp, String>,
    base: &str,
) -> Vec<HookCheck> {
    let ownership = decide_state_ownership(daemon, paths.read_state_instance().as_deref());
    if ownership == StateOwnership::Elsewhere {
        return vec![backup_age_elsewhere_skip(base)];
    }
    // A config that cannot be read is NOT "no off-host copy configured": that
    // would silently turn the off-host finding off for the one machine whose
    // config is broken. Say it could not be verified (a SKIP, which `--strict`
    // does not trip on) and run the local-age checks without the off-host half.
    let (offhost_expected, config_skip) = offhost_expectation(loaded);
    let mut checks = decide_backup_age(scan_kb_exports(paths, now, configured), offhost_expected);
    checks.extend(config_skip);
    checks.extend(backup_age_origin_note(&ownership, base));
    checks
}

/// `(offhost_expected, skip)` from the config load: a load failure yields
/// `false` PLUS a `backup-offhost` SKIP naming why, never a bare `false`.
fn offhost_expectation(loaded: Result<kb_core::config::KbConfig>) -> (bool, Option<HookCheck>) {
    match loaded {
        Ok(c) => (c.backup.is_configured(), None),
        Err(e) => (
            false,
            Some(HookCheck::skip(
                "backup-offhost",
                format!(
                    "could not load the kb config ({e:#}) — whether an off-host backup copy is expected was not verified"
                ),
            )),
        ),
    }
}

// ============================================================ l) cli skew
//
// The CLI's identity is its kb-buildstamp; the daemon's is `build_sha` on
// `GET /api/identity`. Hooks run from the repo and the daemon is redeployed
// from images, so the host binary drifts silently and hook features that
// need newer CLI code do nothing. This names it. A missing stamp is a WARN
// ("stamp missing"), never a quiet pass: a binary that cannot say what it
// is cannot be compared. Detection only; nothing is updated.

#[derive(Debug, Clone, Default, serde::Deserialize)]
struct DaemonStamp {
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    build_sha: Option<String>,
    /// The daemon's per-state-dir instance marker (`GET /api/identity`
    /// `state_instance`). Absent (a daemon from before the field) and `null`
    /// (it could not persist one) both read as "not verified".
    #[serde(default)]
    state_instance: Option<String>,
    /// The `[terminal]` block (`GET /api/identity` `terminal`: names and flags
    /// only). Absent on a daemon from before the field (TERMDOC).
    #[serde(default)]
    terminal: Option<term_files::TerminalLite>,
    /// `[server.capture] desk_kb` and who else may read that corpus. Absent on
    /// a daemon from before the field.
    #[serde(default)]
    desk: Option<desk_corpus::DeskLite>,
}

async fn fetch_identity(client: &reqwest::Client, base: &str) -> Result<DaemonStamp> {
    let url = format!("{base}/api/identity");
    let resp = client
        .get(&url)
        .send()
        .await
        .with_context(|| format!("GET {url}"))?
        .error_for_status()
        .with_context(|| format!("GET {url}"))?;
    resp.json::<DaemonStamp>()
        .await
        .with_context(|| format!("parse JSON from {url}"))
}

pub(crate) fn sha_unknown(s: &str) -> bool {
    let b = s.strip_suffix("-dirty").unwrap_or(s);
    b.is_empty() || b == "unknown"
}

/// Commits the daemon has that the CLI lacks, and the reverse, when `git`
/// can resolve both stamps in the checkout. `None` otherwise.
fn commit_divergence(repo: &Path, cli_sha: &str, daemon_sha: &str) -> Option<(usize, usize)> {
    let cli = cli_sha.strip_suffix("-dirty").unwrap_or(cli_sha);
    let daemon = daemon_sha.strip_suffix("-dirty").unwrap_or(daemon_sha);
    // The daemon's stamp is whatever the other end sent.
    if !kb_core::vcs::is_hex_sha(cli) || !kb_core::vcs::is_hex_sha(daemon) {
        return None;
    }
    let count = |range: String| -> Option<usize> {
        run_git(repo, "rev-list", &["--count", &range])?
            .parse()
            .ok()
    };
    Some((
        count(format!("{cli}..{daemon}"))?,
        count(format!("{daemon}..{cli}"))?,
    ))
}

const CLI_SKEW_FIX: &str = "install the daemon's build (e.g. copy the kb binary out of the daemon image, or run scripts/install.sh); a CLI pinned on purpose can ignore this";
/// CLI older than the daemon.
const CLI_SKEW_FIX_BEHIND: &str = CLI_SKEW_FIX;
/// CLI newer than the daemon: the daemon is the side to update.
const CLI_SKEW_FIX_AHEAD: &str = "redeploy the daemon from this build (the CLI is the newer side, so installing the daemon's build would downgrade it); a daemon pinned on purpose can ignore this";
/// Direction unknown or diverged: say so instead of guessing.
const CLI_SKEW_FIX_UNKNOWN: &str = "update whichever side is older (compare the two stamps above): install the daemon's build for an old CLI, redeploy the daemon for an old daemon; a pin on purpose can ignore this";

fn decide_cli_skew(
    cli_describe: &str,
    cli_sha: &str,
    daemon: Result<DaemonStamp, String>,
    divergence: Option<(usize, usize)>,
) -> HookCheck {
    const ID: &str = "cli-skew";
    if crate::commands::version::stamp_missing(cli_describe, cli_sha) {
        return HookCheck::warn(
            ID,
            format!(
                "stamp missing: this kb binary ({cli_describe}) carries no build stamp, so it cannot be compared with the daemon"
            ),
        )
        .with_fix(CLI_SKEW_FIX);
    }
    let daemon = match daemon {
        Ok(d) => d,
        Err(e) => {
            return HookCheck::skip(
                ID,
                format!("kb daemon unreachable — cannot read its build_sha: {e}"),
            )
        }
    };
    let daemon_sha = daemon.build_sha.unwrap_or_default();
    let daemon_version = daemon.version.unwrap_or_default();
    if sha_unknown(&daemon_sha) {
        return HookCheck::warn(
            ID,
            format!(
                "stamp missing: the daemon ({}) reports no build_sha, so the CLI ({cli_describe}) cannot be compared with it",
                if daemon_version.is_empty() { "version unknown" } else { daemon_version.as_str() }
            ),
        );
    }
    let c = cli_sha.strip_suffix("-dirty").unwrap_or(cli_sha);
    let d = daemon_sha.strip_suffix("-dirty").unwrap_or(&daemon_sha);
    let same = c.starts_with(d) || d.starts_with(c);
    let dirty = cli_sha.ends_with("-dirty") || daemon_sha.ends_with("-dirty");
    if same && !dirty {
        return HookCheck::pass(ID, format!("CLI and daemon are the same build ({c})"));
    }
    if same {
        return HookCheck::warn(
            ID,
            format!(
                "CLI ({cli_sha}) and daemon ({daemon_sha}) share a commit but at least one was built from a dirty tree"
            ),
        )
        .with_fix(CLI_SKEW_FIX);
    }
    // WHICH side is older decides both the consequence and the remedy: a CLI
    // BEHIND the daemon leaves hook features inert (install the daemon's
    // build); a CLI AHEAD of the daemon means hooks may call flags or routes
    // the daemon does not have yet (redeploy the daemon). Telling an ahead
    // CLI to "install the daemon's build" would downgrade it.
    let (how, consequence, fix) = match divergence {
        Some((behind, 0)) if behind > 0 => (
            format!(", the CLI is {behind} commit(s) behind"),
            "hook features that need newer CLI code are inert",
            CLI_SKEW_FIX_BEHIND,
        ),
        Some((0, ahead)) if ahead > 0 => (
            format!(", the CLI is {ahead} commit(s) ahead of the daemon"),
            "hooks may call flags or routes the daemon does not have yet",
            CLI_SKEW_FIX_AHEAD,
        ),
        Some((behind, ahead)) => (
            format!(
                ", built from diverged histories ({behind} commit(s) behind and {ahead} ahead)"
            ),
            "features on either side may be missing from the other",
            CLI_SKEW_FIX_UNKNOWN,
        ),
        None => (
            ", direction unknown (no git checkout resolves both stamps)".to_string(),
            "features on the older side are missing from the newer one",
            CLI_SKEW_FIX_UNKNOWN,
        ),
    };
    HookCheck::warn(
        ID,
        format!(
            "CLI {cli_describe} ({cli_sha}) differs from daemon {daemon_version} ({daemon_sha}){how}; {consequence}"
        ),
    )
    .with_fix(fix)
}

async fn cli_skew_check(client: &reqwest::Client, base: &str, repo: &Path) -> HookCheck {
    let (describe, sha) = crate::commands::version::stamp();
    let daemon = fetch_identity(client, base)
        .await
        .map_err(|e| format!("{e:#}"));
    let divergence = match &daemon {
        Ok(d) => d
            .build_sha
            .as_deref()
            .filter(|s| !sha_unknown(s) && !crate::commands::version::stamp_missing(describe, sha))
            .and_then(|ds| commit_divergence(repo, sha, ds)),
        Err(_) => None,
    };
    decide_cli_skew(describe, sha, daemon, divergence)
}

/// v0.44 F7b — data-at-rest audit of the local sessions corpus: how many
/// captures still hold a secret the floor would redact, per harness and lane
/// (transcript / structured digest / sidecar text). Filesystem-only; reads
/// `$KB_SESSIONS_DIR` (the capture hooks' own target). Warn, not fail: the
/// fix is `kb sessions rescrub --apply`.
fn decide_unscrubbed_captures(audit: &super::sessions_scrub::DirAudit) -> HookCheck {
    if audit.captures == 0 {
        return HookCheck::pass("capture-scrub", "no captures on disk to audit");
    }
    let table = super::sessions_scrub::render_lane_table(audit);
    // A capped audit must say so: "none hold a secret" over the newest N is
    // not a claim about the corpus.
    let mut scope = if audit.skipped > 0 {
        format!(
            "{} newest of {} capture(s) audited ({} older left out; KB_DOCTOR_SCRUB_LIMIT=0 audits all, `kb sessions rescrub` is the exact count)",
            audit.captures, audit.total_captures, audit.skipped
        )
    } else {
        format!("{} capture(s) audited", audit.captures)
    };
    if audit.oversize > 0 || audit.out_of_time > 0 {
        scope.push_str(&format!(
            " [PARTIAL: {} over the per-file size cap and {} not reached before the time budget were NOT audited; KB_DOCTOR_SCRUB_MAX_FILE_MB / KB_DOCTOR_SCRUB_BUDGET_SECS raise or (0) lift the bounds, `kb sessions rescrub` is the exact count]",
            audit.oversize, audit.out_of_time
        ));
    }
    if audit.unscrubbed_captures == 0 {
        return HookCheck::pass(
            "capture-scrub",
            format!(
                "{scope}, none hold an unredacted secret\n{}",
                indent_table(&table)
            ),
        );
    }
    HookCheck::warn(
        "capture-scrub",
        format!(
            "{} of {} audited capture(s) hold secrets the floor would redact ({scope})\n{}",
            audit.unscrubbed_captures,
            audit.captures,
            indent_table(&table)
        ),
    )
    .with_fix("kb sessions rescrub            # dry run: per-lane counts\n      kb sessions rescrub --apply    # rewrite the affected captures")
}

fn indent_table(t: &str) -> String {
    t.lines()
        .map(|l| format!("      {l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn unscrubbed_captures_check() -> HookCheck {
    match std::env::var_os("KB_SESSIONS_DIR") {
        Some(v) if !v.is_empty() && Path::new(&v).is_dir() => {
            decide_unscrubbed_captures(&super::sessions_scrub::scan_dir_limited(
                Path::new(&v),
                super::sessions_scrub::audit_limit_from_env(),
                super::sessions_scrub::AuditBudget::from_env(),
            ))
        }
        _ => HookCheck::skip(
            "capture-scrub",
            "KB_SESSIONS_DIR is unset or not a directory — not auditing captures at rest",
        ),
    }
}

// ==================================================================== run

fn git_toplevel(repo: &Path) -> Option<PathBuf> {
    run_git(repo, "rev-parse", &["--show-toplevel"]).map(PathBuf::from)
}

/// `kb doctor --public-mirror` (v0.45 N9): lint the resolved kb.toml against
/// the posture in docs/public-mirror.md. File-only; returns the exit code
/// (0 clean, 1 findings).
pub fn public_mirror(config: Option<&PathBuf>, json_out: bool) -> Result<i32> {
    let path = super::resolve_config_path(config)?;
    if !path.exists() {
        anyhow::bail!("config file not found: {}", path.display());
    }
    let cfg = super::load_config_or_default(&path)?;
    let findings = kb_core::public_mirror::public_mirror_findings(&cfg);
    if json_out {
        let v = serde_json::json!({"ok": findings.is_empty(), "findings": findings});
        println!("{}", serde_json::to_string_pretty(&v)?);
    } else if findings.is_empty() {
        println!("public-mirror: {} - clean", path.display());
    } else {
        println!(
            "public-mirror: {} - {} finding(s)",
            path.display(),
            findings.len()
        );
        for f in &findings {
            println!("  ✗ {}  {}  -  {}", f.rule, f.subject, f.message);
        }
    }
    Ok(if findings.is_empty() { 0 } else { 1 })
}

pub async fn hooks(
    repo: Option<PathBuf>,
    daemon: Option<&str>,
    json_out: bool,
    bearer: Option<&str>,
    fix: bool,
    strict: bool,
    config: Option<&PathBuf>,
) -> Result<i32> {
    let repo_path = match repo {
        Some(p) => p,
        None => std::env::current_dir().context("resolve current directory")?,
    };
    let now = chrono::Utc::now().timestamp();
    let cache_dir = resolve_cache_dir();
    let mut checks: Vec<HookCheck> = Vec::new();

    // a) plain session marker.
    let env_sid = std::env::var("CLAUDE_CODE_SESSION_ID").ok();
    checks.push(plain_marker_check(
        cache_dir.as_deref(),
        now,
        env_sid.as_deref(),
    ));

    // b) repo-keyed marker.
    let slug_root = git_toplevel(&repo_path).unwrap_or_else(|| repo_path.clone());
    let slug = slugify_repo_path(&slug_root.to_string_lossy());
    checks.push(repo_marker_check(cache_dir.as_deref(), &slug, now));

    // c) git prepare-commit-msg trailer hook.
    checks.push(decide_git_trailer_hook(
        detect_git_trailer_hook(&repo_path),
        &repo_path,
    ));

    // c2) which env rung resolves the trailer's session id.
    checks.push(decide_trailer_sid_source(&TrailerEnv::from_env()));

    // d/e/g) daemon-backed checks.
    let base = daemon
        .map(str::to_string)
        .unwrap_or_else(|| "http://127.0.0.1:4000".to_string());
    let client = crate::http::client_with_timeout_and_bearer(8, bearer)?;

    let kbs = fetch_kbs(&client, &base).await;
    match &kbs {
        Ok(list) => checks.push(decide_daemon_sessions_kb(list)),
        Err(e) => checks.push(
            HookCheck::warn(
                "daemon-sessions-kb",
                format!("kb daemon unreachable at {base}/api/kbs: {e}"),
            )
            .with_fix("start it (`kb daemon`) or pass --daemon <url>"),
        ),
    }

    checks.push(ledger_liveness_check(&client, &base).await);

    match &kbs {
        Ok(list) => {
            let memory_kbs: Vec<&str> = list
                .iter()
                .filter(|k| k.memory_scope.is_some())
                .map(|k| k.name.as_str())
                .collect();
            let served_kbs: Vec<&str> = list.iter().map(|k| k.name.as_str()).collect();
            checks.push(orphan_origin_check(&client, &base, &memory_kbs).await);
            // CT-C6 follow-up — the other half of (g), now implementable:
            // CT-A1 parses the U3 provenance metas back and surfaces
            // `source_kb`/`source_artifact` on the census rows this scan
            // already reads.
            checks.push(dangling_highlight_check(&client, &base, &memory_kbs, &served_kbs).await);
        }
        Err(_) => {
            checks.push(HookCheck::skip(
                "provenance-orphan-origin",
                "kb daemon unreachable — cannot scan GET /api/memory/census",
            ));
            checks.push(HookCheck::skip(
                "provenance-dangling-highlight",
                "kb daemon unreachable — cannot scan GET /api/memory/census",
            ));
        }
    }

    // ux-01 — derived memory-<slug> vs the corpora the daemon actually has.
    // Skip when the daemon is down; neighboring provenance checks already
    // skip, and a down daemon must not become a hard failure here.
    match &kbs {
        Ok(list) => {
            let slug = crate::commands::memory::current_repo_slug_in(&repo_path);
            let aliases = crate::commands::memory::local_project_slug_aliases();
            let names: Vec<&str> = list.iter().map(|k| k.name.as_str()).collect();
            // The daemon's own aliases win; the local config fills what an
            // older daemon omits.
            let served = served_alias(list, &slug);
            checks.push(decide_memory_project_corpus(
                &slug,
                &names,
                served.or_else(|| aliases.get(&slug).map(String::as_str)),
            ));
        }
        Err(_) => checks.push(HookCheck::skip(
            "memory-project-corpus",
            "kb daemon unreachable — cannot compare derived memory-<slug> to GET /api/kbs",
        )),
    }
    // What the daemon says about itself: read by the recall census and the
    // backup age, which both look at this host's state dir.
    let identity = fetch_identity(&client, &base)
        .await
        .map_err(|e| format!("{e:#}"));
    // Recall census. Skip, do not fail, when the daemon is down — a down
    // daemon is not evidence that a harness recorded no markers.
    match &kbs {
        Ok(list) => checks.push(recall_outcomes_check(list, &base, config, &identity)),
        Err(_) => checks.push(HookCheck::skip(
            "recall-outcomes",
            "kb daemon unreachable — not reading the sessions census",
        )),
    }
    // Per-harness capture outcomes. Skip, do not fail, when the daemon or
    // the sessions corpus is down — silence is not evidence of zero memories.
    match &kbs {
        Ok(_) => checks.push(harness_memories_check(&client, &base, now).await),
        Err(_) => checks.push(HookCheck::skip(
            "harness-memories",
            "kb daemon unreachable — sessions corpus down, not probing per-harness capture outcomes",
        )),
    }

    // Unwired doclens consumer. Names corpora with code_refs and a null
    // code_url. Extraction is not gated. Skip when the daemon is down.
    match &kbs {
        Ok(list) => checks.push(doclens_consumer_check(&client, &base, list, config).await),
        Err(_) => checks.push(HookCheck::skip(
            "doclens-consumer",
            "kb daemon unreachable — cannot tell whether code_refs exist",
        )),
    }

    // Backup age. Filesystem, not daemon-gated. Skip only when the state
    // dir itself cannot be resolved.
    let configured: Option<Vec<String>> = kbs
        .as_ref()
        .ok()
        .map(|l| l.iter().map(|k| k.name.clone()).collect());
    checks.extend(backup_age_checks(
        now,
        config,
        configured.as_deref(),
        &identity,
        &base,
    ));

    // CLI vs daemon build skew (v0.44 F8).
    checks.push(cli_skew_check(&client, &base, &repo_path).await);

    // f) kb-code why-hook: wired here, and does its daemon answer for this repo.
    let settings = claude_settings();
    let why_hook = kb_code_why_hook_check(settings.as_ref());
    let wired = why_hook.status == CheckStatus::Pass;
    checks.push(why_hook);
    if wired {
        checks.extend(why_hook::why_hook_probe(&repo_path, settings.as_ref()).await);
    }

    // i) captures at rest: any lane still holding a redactable secret.
    checks.push(unscrubbed_captures_check());

    // h) slate marker GC (D30, v0.42) — one of the two checks `--fix` acts on.
    let removed = fix.then(|| {
        let kb_dir = cache_dir
            .as_deref()
            .map(|d| d.join("kb"))
            .unwrap_or_default();
        gc_stale_slate_markers(&kb_dir, now)
    });
    checks.push(slate_marker_gc_check(cache_dir.as_deref(), now, removed));
    // The capture lock directory; `--fix` removes the idle sets.
    let locks = crate::commands::sessions_capture::publish_lock_dir();
    let removed = fix.then(|| locks.as_deref().map_or(0, |d| hook_gc::sweep(d, now)));
    checks.push(hook_gc::lock_dir_check(locks.as_deref(), now, removed));
    // i) queued remember writes + spooled captures (v0.44 X6).
    checks.push(outbox_check(cache_dir.as_deref()));
    // What a killed capture left behind; `--fix` removes the staging copies.
    let spool = crate::commands::sessions_capture::spool_dir();
    let spool = spool.as_deref();
    let removed = fix.then(|| spool.map_or(0, |d| capture_files::gc_spool_tmp(d, now)));
    checks.push(capture_files::spool_tmp_check(spool, now, removed));
    checks.push(capture_files::intent_check(
        crate::commands::sessions_capture::publish_lock_dir().as_deref(),
        now,
    ));
    // CAPFIX: refused / failed / lagging captures, from the hook's host-local markers.
    checks.extend(capture::capture_checks(cache_dir.as_deref(), now));
    // Sessions the agent no longer writes to its own file.
    checks.extend(unsaved::unsaved_checks(
        crate::commands::sessions_unsaved::unsaved_dir().as_deref(),
        now,
    ));

    // j) terminal status lane: host-side tee/extension installed + current,
    // and whether live sessions carry a status. Read-only; prints the fix.
    let lane_env = term::StatusLaneEnv::from_env(&repo_path);
    let lane_live = match &kbs {
        Ok(_) => term::LiveProbes {
            claude: term::probe_harness(&client, &base, "claude").await,
            omp: term::probe_harness(&client, &base, "omp").await,
        },
        Err(_) => term::LiveProbes {
            claude: term::LiveProbe::Unreachable,
            omp: term::LiveProbe::Unreachable,
        },
    };
    checks.extend(term::status_lane_checks(&lane_env, &lane_live));

    // k) terminal Files tier: what the daemon reports for [terminal] /
    // [terminal.files] (identity + kbs, both already read above) and whether
    // the local runner answers fs_diff + fs_recent. Calls no terminal route.
    let term_probe = match &identity {
        Err(_) => term_files::TerminalProbe::Unreachable,
        Ok(s) => match &s.terminal {
            Some(t) => term_files::TerminalProbe::Reported(t.clone()),
            None => term_files::TerminalProbe::Predates,
        },
    };
    let runner_probe = term_files::probe_runner(std::env::var_os("PATH"));
    checks.extend(term_files::files_tier_checks(
        &term_probe,
        configured.as_deref(),
        &runner_probe,
    ));
    // Where `kb desk` puts drafts, and whether outsiders can read them there.
    checks.push(desk_corpus::check(
        identity.as_ref().ok().map(|s| s.desk.as_ref()),
        configured.as_deref(),
        identity
            .as_ref()
            .ok()
            .and_then(|s| s.terminal.as_ref()?.files.as_ref())
            .map(|f| f.kb.as_str()),
    ));
    // Terminals on a daemon of their own; no row while they are not.
    checks.extend(
        term_daemon::checks(
            &crate::term_lane::TermEnv::from_env(),
            &base,
            identity.as_ref().ok(),
            bearer,
        )
        .await,
    );

    if json_out {
        println!("{}", serde_json::to_string_pretty(&to_json(&checks))?);
    } else {
        print!("{}", render_human(&checks));
    }
    Ok(strict_exit_code(&checks, strict))
}

/// `--fix --gc-only`: the removals of `--fix` and nothing else - no check, no
/// daemon, no output. The session-start hook runs it once a day.
pub fn gc_hook_state() {
    let now = chrono::Utc::now().timestamp();
    if let Some(cache) = resolve_cache_dir() {
        gc_stale_slate_markers(&cache.join("kb"), now);
    }
    if let Some(dir) = crate::commands::sessions_capture::publish_lock_dir() {
        hook_gc::sweep(&dir, now);
    }
    if let Some(dir) = crate::commands::sessions_capture::spool_dir() {
        capture_files::gc_spool_tmp(&dir, now);
    }
}

/// How many files `--fix` would remove from the marker directory `kb_dir` and
/// the capture lock directory: what `kb chores` counts.
pub(crate) fn stale_hook_state(kb_dir: &Path, locks: Option<&Path>, now: i64) -> usize {
    find_stale_slate_markers(kb_dir, now).len() + locks.map_or(0, |d| hook_gc::removable(d, now))
}

/// `--strict`: 1 when any check is WARN or FAIL, else 0. A SKIP (could not
/// verify) never trips it, and without `--strict` the report is exit 0.
fn strict_exit_code(checks: &[HookCheck], strict: bool) -> i32 {
    let bad = checks
        .iter()
        .any(|c| matches!(c.status, CheckStatus::Warn | CheckStatus::Fail));
    i32::from(strict && bad)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_scrub_check_warns_with_a_per_lane_table_and_passes_when_clean() {
        use super::super::sessions_scrub::{DirAudit, HarnessAudit, LaneHits};
        let mut audit = DirAudit {
            captures: 3,
            unscrubbed_captures: 1,
            ..Default::default()
        };
        audit.by_harness.insert(
            "codex".into(),
            HarnessAudit {
                captures: 3,
                unscrubbed_captures: 1,
                hits: LaneHits {
                    transcript: 2,
                    digest: 0,
                    sidecar_text: 1,
                },
            },
        );
        let c = decide_unscrubbed_captures(&audit);
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(
            c.detail.contains("1 of 3") && c.detail.contains("codex"),
            "{}",
            c.detail
        );
        assert!(c.fix.as_deref().unwrap().contains("rescrub --apply"));
        audit.unscrubbed_captures = 0;
        assert_eq!(decide_unscrubbed_captures(&audit).status, CheckStatus::Pass);
    }

    /// v0.44 X4 — a capped audit says so, in both the pass and warn shapes:
    /// "none hold a secret" over the newest N must never read as a claim about
    /// the whole corpus.
    #[test]
    fn capped_audit_names_the_sample_and_how_to_get_the_exact_count() {
        use super::super::sessions_scrub::DirAudit;
        let mut audit = DirAudit {
            captures: 500,
            total_captures: 1200,
            skipped: 700,
            ..Default::default()
        };
        let c = decide_unscrubbed_captures(&audit);
        assert_eq!(c.status, CheckStatus::Pass);
        assert!(
            c.detail.contains("500 newest of 1200") && c.detail.contains("700 older left out"),
            "{}",
            c.detail
        );
        assert!(c.detail.contains("KB_DOCTOR_SCRUB_LIMIT=0"), "{}", c.detail);
        audit.unscrubbed_captures = 2;
        let c = decide_unscrubbed_captures(&audit);
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.contains("500 newest of 1200"), "{}", c.detail);
    }

    /// FXDOCTOR — a budget-bounded audit never reads as exact.
    #[test]
    fn budgeted_audit_says_partial() {
        use super::super::sessions_scrub::DirAudit;
        let audit = DirAudit {
            captures: 3,
            total_captures: 10,
            oversize: 5,
            out_of_time: 2,
            ..Default::default()
        };
        let c = decide_unscrubbed_captures(&audit);
        assert!(c.detail.contains("PARTIAL"), "{}", c.detail);
        assert!(
            c.detail.contains("5 over the per-file size cap"),
            "{}",
            c.detail
        );
        assert!(c.detail.contains("2 not reached"), "{}", c.detail);
    }

    // --- slugify_repo_path ------------------------------------------------

    #[test]
    fn slugify_matches_bash_kb_slugify_for_ascii_paths() {
        assert_eq!(
            slugify_repo_path("/home/user/project/kb"),
            "home-user-project-kb"
        );
        assert_eq!(
            slugify_repo_path("/home/user/.claude/worktrees/wf_c2af9297-edc-4"),
            "home-user-claude-worktrees-wf-c2af9297-edc-4"
        );
        assert_eq!(
            slugify_repo_path("/home/user/My Project_v2.0"),
            "home-user-my-project-v2-0"
        );
        assert_eq!(slugify_repo_path("/a__b--c"), "a-b-c");
    }

    // --- parse_repo_marker / marker_is_fresh -------------------------------

    #[test]
    fn parse_repo_marker_reads_sid_and_timestamp() {
        assert_eq!(
            parse_repo_marker("sess-abc\n1700000000\n"),
            Some(("sess-abc".to_string(), 1_700_000_000))
        );
    }

    #[test]
    fn parse_repo_marker_bad_timestamp_falls_back_to_zero() {
        assert_eq!(
            parse_repo_marker("sess-abc\nnot-a-number\n"),
            Some(("sess-abc".to_string(), 0))
        );
    }

    #[test]
    fn parse_repo_marker_missing_second_line_falls_back_to_zero() {
        assert_eq!(
            parse_repo_marker("sess-abc\n"),
            Some(("sess-abc".to_string(), 0))
        );
    }

    #[test]
    fn parse_repo_marker_blank_sid_is_none() {
        assert_eq!(parse_repo_marker("\n1700000000\n"), None);
        assert_eq!(parse_repo_marker(""), None);
    }

    #[test]
    fn marker_freshness_boundaries() {
        let now = 1_700_100_000;
        assert!(marker_is_fresh(now, now, 2400)); // age 0
        assert!(marker_is_fresh(now, now - 2400, 2400)); // age == max, inclusive
        assert!(!marker_is_fresh(now, now - 2401, 2400)); // one second stale
        assert!(!marker_is_fresh(now, now + 1, 2400)); // future timestamp, clock skew
    }

    // --- plain_marker_check (file fixtures) --------------------------------

    #[test]
    fn plain_marker_check_pass_when_present_and_nonempty() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("kb");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("current-session"), "sess-xyz\n").unwrap();
        let c = plain_marker_check(Some(tmp.path()), chrono::Utc::now().timestamp(), None);
        assert_eq!(c.status, CheckStatus::Pass);
        assert!(c.detail.contains("present"));
    }

    #[test]
    fn plain_marker_check_warns_when_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let c = plain_marker_check(Some(tmp.path()), chrono::Utc::now().timestamp(), None);
        assert_eq!(c.status, CheckStatus::Warn);
    }

    #[test]
    fn plain_marker_check_warns_when_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("kb");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("current-session"), "\n  \n").unwrap();
        let c = plain_marker_check(Some(tmp.path()), chrono::Utc::now().timestamp(), None);
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.contains("empty"));
    }

    #[test]
    fn plain_marker_check_skips_when_no_cache_dir() {
        let c = plain_marker_check(None, 0, None);
        assert_eq!(c.status, CheckStatus::Skip);
    }

    #[test]
    fn plain_marker_check_warns_when_env_session_disagrees() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("kb")).unwrap();
        std::fs::write(tmp.path().join("kb/current-session"), "other-sid\n").unwrap();
        let now = chrono::Utc::now().timestamp();
        let c = plain_marker_check(Some(tmp.path()), now, Some("my-sid"));
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.contains("other-sid") && c.detail.contains("my-sid"));
        // agreeing env id stays an informational pass
        assert_eq!(
            plain_marker_check(Some(tmp.path()), now, Some("other-sid")).status,
            CheckStatus::Pass
        );
    }

    // --- repo_marker_check (file fixtures) ----------------------------------

    #[test]
    fn repo_marker_check_pass_when_fresh() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("kb");
        std::fs::create_dir_all(&dir).unwrap();
        let now = 1_700_100_000;
        std::fs::write(
            dir.join("current-session-repo-myslug"),
            format!("sess-1\n{}\n", now - 100),
        )
        .unwrap();
        let c = repo_marker_check(Some(tmp.path()), "myslug", now);
        assert_eq!(c.status, CheckStatus::Pass);
    }

    #[test]
    fn repo_marker_check_warns_when_stale() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("kb");
        std::fs::create_dir_all(&dir).unwrap();
        let now = 1_700_100_000;
        std::fs::write(
            dir.join("current-session-repo-myslug"),
            format!("sess-1\n{}\n", now - 3000),
        )
        .unwrap();
        let c = repo_marker_check(Some(tmp.path()), "myslug", now);
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.contains("stale"));
    }

    #[test]
    fn repo_marker_check_warns_when_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let c = repo_marker_check(Some(tmp.path()), "myslug", 1_700_100_000);
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.contains("not found"));
    }

    // --- git trailer hook (temp git repos, mirrors test-git-trailer.sh) ------

    fn init_repo(dir: &Path) {
        let run = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .status()
                .expect("git available");
            assert!(status.success(), "git {args:?} failed");
        };
        run(&["init", "-q"]);
        run(&["config", "user.email", "test@example.com"]);
        run(&["config", "user.name", "Test User"]);
    }

    #[test]
    fn git_trailer_hook_skips_non_git_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let state = detect_git_trailer_hook(tmp.path());
        let check = decide_git_trailer_hook(state, tmp.path());
        assert_eq!(check.status, CheckStatus::Skip);
    }

    #[test]
    fn git_trailer_hook_warns_when_no_hookspath_set() {
        let tmp = tempfile::tempdir().unwrap();
        init_repo(tmp.path());
        let state = detect_git_trailer_hook(tmp.path());
        let check = decide_git_trailer_hook(state, tmp.path());
        assert_eq!(check.status, CheckStatus::Warn);
        assert!(check.fix.is_some());
    }

    #[test]
    fn git_trailer_hook_passes_when_dispatcher_installed() {
        let tmp = tempfile::tempdir().unwrap();
        init_repo(tmp.path());
        let hooks_dir = tmp.path().join("fake-git-dispatch");
        std::fs::create_dir_all(&hooks_dir).unwrap();
        std::fs::write(
            hooks_dir.join("prepare-commit-msg"),
            "#!/bin/sh\n# runs trailer-logic.sh (the Kb-Session commit trailer)\n",
        )
        .unwrap();
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(tmp.path())
            .args(["config", "--local", "core.hooksPath"])
            .arg(&hooks_dir)
            .status()
            .unwrap();
        assert!(status.success());
        let state = detect_git_trailer_hook(tmp.path());
        let check = decide_git_trailer_hook(state, tmp.path());
        assert_eq!(check.status, CheckStatus::Pass);
    }

    /// A6 — one test per `decide_trailer_sid_source` decision.
    fn trailer_env(
        claude: Option<&str>,
        grok: Option<&str>,
        kb_sid: Option<&str>,
        kb_harness: Option<&str>,
    ) -> TrailerEnv {
        TrailerEnv {
            claude: claude.map(str::to_string),
            grok: grok.map(str::to_string),
            kb_sid: kb_sid.map(str::to_string),
            kb_harness: kb_harness.map(str::to_string),
        }
    }

    #[test]
    fn trailer_sid_source_claude_passes() {
        let c = decide_trailer_sid_source(&trailer_env(Some("claude-sid"), None, None, None));
        assert_eq!(c.status, CheckStatus::Pass);
        assert_eq!(c.id, "git-trailer-sid-source");
        assert!(c.detail.contains("CLAUDE_CODE_SESSION_ID"), "{}", c.detail);
        // The detail never carries the id value.
        assert!(!c.detail.contains("claude-sid"), "{}", c.detail);
    }

    #[test]
    fn trailer_sid_source_claude_unvalidated_still_passes() {
        // Bash uses CLAUDE_CODE_SESSION_ID raw (no token validation), so
        // doctor mirrors it: even a non-token value resolves here.
        let c = decide_trailer_sid_source(&trailer_env(Some("not a token!"), None, None, None));
        assert_eq!(c.status, CheckStatus::Pass);
        assert!(c.detail.contains("CLAUDE_CODE_SESSION_ID"), "{}", c.detail);
    }

    #[test]
    fn trailer_sid_source_claude_beats_grok_and_kb() {
        // The top rung: with Claude, Grok, KB_SESSION_ID and the
        // harness ALL set, Claude wins (bash ladder order).
        let c = decide_trailer_sid_source(&trailer_env(
            Some("claude-sid"),
            Some("grok-sid"),
            Some("kb-sid"),
            Some("omp"),
        ));
        assert_eq!(c.status, CheckStatus::Pass, "{}", c.detail);
        assert!(c.detail.contains("CLAUDE_CODE_SESSION_ID"), "{}", c.detail);
        assert!(!c.detail.contains("GROK_SESSION_ID"), "{}", c.detail);
        assert!(!c.detail.contains("claude-sid"), "{}", c.detail);
    }

    #[test]
    fn trailer_sid_source_grok_passes() {
        let c = decide_trailer_sid_source(&trailer_env(
            None,
            Some("grok-sid"),
            Some("kb-sid"),
            Some("omp"),
        ));
        assert_eq!(c.status, CheckStatus::Pass);
        assert!(c.detail.contains("GROK_SESSION_ID"), "{}", c.detail);
        assert!(!c.detail.contains("grok-sid"), "{}", c.detail);
    }

    #[test]
    fn trailer_sid_source_kb_omp_passes_with_omp_note() {
        let c =
            decide_trailer_sid_source(&trailer_env(None, None, Some("omp-main-1"), Some("omp")));
        assert_eq!(c.status, CheckStatus::Pass);
        assert!(c.detail.contains("KB_SESSION_ID"), "{}", c.detail);
        assert!(c.detail.contains("harness=omp"), "{}", c.detail);
        assert!(c.detail.contains("set by kb-omp.ts"), "{}", c.detail);
        assert!(!c.detail.contains("omp-main-1"), "{}", c.detail);
    }

    #[test]
    fn trailer_sid_source_kb_unknown_harness_passes() {
        let c = decide_trailer_sid_source(&trailer_env(None, None, Some("sid-1"), None));
        assert_eq!(c.status, CheckStatus::Pass);
        assert!(c.detail.contains("harness=unknown"), "{}", c.detail);
    }

    #[test]
    fn trailer_sid_source_invalid_token_warns() {
        let c = decide_trailer_sid_source(&trailer_env(None, None, Some("x y"), Some("omp")));
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.contains("not a plain token"), "{}", c.detail);
        assert!(c.fix.is_some());
    }

    #[test]
    fn trailer_sid_source_omp_without_id_warns() {
        let c = decide_trailer_sid_source(&trailer_env(None, None, None, Some("omp")));
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.contains("KB_HARNESS=omp"), "{}", c.detail);
        assert!(c.detail.contains("KB_SESSION_ID"), "{}", c.detail);
    }

    #[test]
    fn trailer_sid_source_nothing_skips() {
        let c = decide_trailer_sid_source(&trailer_env(None, None, None, None));
        assert_eq!(c.status, CheckStatus::Skip, "{}", c.detail);
        assert!(c.detail.contains("repo marker"), "{}", c.detail);
    }

    #[test]
    fn trailer_sid_source_empty_strings_are_unset() {
        // bash `-z` semantics: empty strings behave exactly like absence.
        let env = trailer_env(Some(""), Some(""), Some(""), Some(""));
        let c = decide_trailer_sid_source(&env);
        assert_eq!(c.status, CheckStatus::Skip, "{}", c.detail);
    }

    #[test]
    fn trailer_sid_source_empty_harness_displays_unknown() {
        // A hand-built env with an empty harness prints harness=unknown,
        // never harness= (the same empty-as-unset rule as the other rungs).
        let c = decide_trailer_sid_source(&trailer_env(None, None, Some("sid-1"), Some("")));
        assert_eq!(c.status, CheckStatus::Pass);
        assert!(c.detail.contains("harness=unknown"), "{}", c.detail);
        assert!(!c.detail.contains("harness=)"), "{}", c.detail);
    }

    #[test]
    fn is_trailer_token_matches_the_resume_rule() {
        for ok in [
            "550e8400-e29b-41d4-a716-446655440000",
            "ses_x",
            "a-p02",
            "omp-main-1",
            "a",
            &"a".repeat(128),
        ] {
            assert!(is_trailer_token(ok), "{ok:?} should be a plain token");
        }
        for bad in [
            "x;rm",
            "-rf",
            "",
            &"a".repeat(129),
            "x y",
            "x\ny",
            "é",
            ".x",
        ] {
            assert!(
                !is_trailer_token(bad),
                "{bad:?} should not be a plain token"
            );
        }
    }

    #[test]
    fn git_trailer_hook_warns_when_other_hook_installed() {
        let tmp = tempfile::tempdir().unwrap();
        init_repo(tmp.path());
        let hooks_dir = tmp.path().join("husky-style");
        std::fs::create_dir_all(&hooks_dir).unwrap();
        std::fs::write(
            hooks_dir.join("prepare-commit-msg"),
            "#!/bin/sh\necho unrelated hook\n",
        )
        .unwrap();
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(tmp.path())
            .args(["config", "--local", "core.hooksPath"])
            .arg(&hooks_dir)
            .status()
            .unwrap();
        assert!(status.success());
        let state = detect_git_trailer_hook(tmp.path());
        let check = decide_git_trailer_hook(state, tmp.path());
        assert_eq!(check.status, CheckStatus::Warn);
        assert!(check.detail.contains("doesn't look like"));
    }

    #[test]
    fn served_alias_reads_the_daemon_project_slugs() {
        let kbs: Vec<KbLite> = serde_json::from_str(
            r#"[{"name":"memory-core","project_slugs":["acme-iac"]},{"name":"notes"}]"#,
        )
        .unwrap();
        assert_eq!(served_alias(&kbs, "acme-iac"), Some("memory-core"));
        assert_eq!(served_alias(&kbs, "other"), None);
    }

    // --- decide_daemon_sessions_kb -----------------------------------------

    #[test]
    fn decide_daemon_sessions_kb_finds_via_category() {
        let kbs = vec![KbLite {
            name: "sessions-corpus".into(),
            memory_scope: None,
            default_search_category: Some("memory-session".into()),
            code_url: None,
            project_slugs: Vec::new(),
        }];
        let c = decide_daemon_sessions_kb(&kbs);
        assert_eq!(c.status, CheckStatus::Pass);
        assert!(c.detail.contains("sessions-corpus"));
    }

    #[test]
    fn decide_daemon_sessions_kb_finds_via_name_heuristic() {
        let kbs = vec![KbLite {
            name: "Sessions".into(),
            memory_scope: None,
            default_search_category: None,
            code_url: None,
            project_slugs: Vec::new(),
        }];
        let c = decide_daemon_sessions_kb(&kbs);
        assert_eq!(c.status, CheckStatus::Pass);
        assert!(c.detail.contains("heuristic"));
    }

    #[test]
    fn decide_daemon_sessions_kb_warns_when_no_candidate() {
        let kbs = vec![KbLite {
            name: "notes".into(),
            memory_scope: None,
            default_search_category: None,
            code_url: None,
            project_slugs: Vec::new(),
        }];
        let c = decide_daemon_sessions_kb(&kbs);
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.fix.is_some());
    }

    #[test]
    fn decide_daemon_sessions_kb_warns_when_empty() {
        let c = decide_daemon_sessions_kb(&[]);
        assert_eq!(c.status, CheckStatus::Warn);
    }

    #[test]
    fn memory_project_corpus_names_a_missing_derived_slug_unless_aliased() {
        let missing = decide_memory_project_corpus("storefront", &["memory", "memory-acme"], None);
        assert_eq!(missing.status, CheckStatus::Warn);
        assert!(missing.detail.contains("memory-storefront"));
        assert!(missing.detail.contains("no matching corpus"));
        assert!(missing.detail.contains("no project_slugs alias"));

        let aliased = decide_memory_project_corpus(
            "storefront",
            &["memory", "memory-acme"],
            Some("memory-acme"),
        );
        assert_eq!(aliased.status, CheckStatus::Pass);

        let exact = decide_memory_project_corpus("kb", &["memory-kb"], None);
        assert_eq!(exact.status, CheckStatus::Pass);
    }

    // --- decide_ledger_liveness ---------------------------------------------

    #[test]
    fn decide_ledger_liveness_warns_on_recent_zero_recalls() {
        let c = decide_ledger_liveness(60, Some(0));
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.fix.unwrap().contains("memory recall injection parse gap"));
    }

    #[test]
    fn decide_ledger_liveness_skips_on_stale_zero_recalls() {
        let c = decide_ledger_liveness(LEDGER_RECENCY_SECS + 1, Some(0));
        assert_eq!(c.status, CheckStatus::Skip);
    }

    #[test]
    fn decide_ledger_liveness_passes_on_nonzero_recalls() {
        let c = decide_ledger_liveness(60, Some(3));
        assert_eq!(c.status, CheckStatus::Pass);
        assert!(c.detail.contains("3 memories"));
    }

    #[test]
    fn decide_ledger_liveness_warns_when_recalls_unfetchable() {
        let c = decide_ledger_liveness(60, None);
        assert_eq!(c.status, CheckStatus::Warn);
    }

    // --- decide_orphan_origin ------------------------------------------------

    #[test]
    fn decide_orphan_origin_passes_when_all_resolve() {
        let c = decide_orphan_origin(&[("s1".into(), true), ("s2".into(), true)]);
        assert_eq!(c.status, CheckStatus::Pass);
    }

    #[test]
    fn decide_orphan_origin_warns_on_a_404() {
        let c = decide_orphan_origin(&[("s1".into(), true), ("s2".into(), false)]);
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.contains("s2"));
    }

    // --- decide_dangling_highlight (CT-C6 follow-up) --------------------------

    #[test]
    fn decide_dangling_highlight_passes_when_every_origin_resolves() {
        let c = decide_dangling_highlight(
            &[("m1 → docs/a1".into(), true), ("m2 → docs/a2".into(), true)],
            0,
            0,
        );
        assert_eq!(c.status, CheckStatus::Pass);
        assert!(c.detail.contains("2/2"));
    }

    #[test]
    fn decide_dangling_highlight_warns_and_names_the_dangling_origin() {
        let c = decide_dangling_highlight(
            &[
                ("m1 → docs/a1".into(), true),
                ("m2 → docs/gone".into(), false),
            ],
            0,
            0,
        );
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.contains("m2 → docs/gone"));
        assert!(!c.detail.contains("m1"), "only the broken origin is named");
        assert!(c.fix.is_some());
    }

    /// A daemon that doesn't serve the provenance fields (pre-CT-A1) — or a
    /// corpus where no memory was born from a highlight — must SKIP, never
    /// invent a clean PASS or a WARN.
    #[test]
    fn decide_dangling_highlight_skips_when_nothing_carries_an_origin() {
        let c = decide_dangling_highlight(&[], 0, 0);
        assert_eq!(c.status, CheckStatus::Skip);
        assert!(c.detail.contains("kb-source-artifact"));
    }

    /// Every probe failed (network/5xx) — inconclusive is SKIP, never a
    /// false "dangling" WARN.
    #[test]
    fn decide_dangling_highlight_skips_when_every_probe_was_inconclusive() {
        let c = decide_dangling_highlight(&[], 0, 3);
        assert_eq!(c.status, CheckStatus::Skip);
        assert!(c.detail.contains("inconclusive"));
        assert!(c.detail.contains('3'));
    }

    /// An origin naming a kb this daemon doesn't serve is unreachable from
    /// HERE — reported as an aside on the surviving verdict, never counted
    /// as dangling.
    #[test]
    fn decide_dangling_highlight_reports_unprobeable_origins_as_an_aside() {
        let c = decide_dangling_highlight(&[("m1 → docs/a1".into(), true)], 2, 1);
        assert_eq!(c.status, CheckStatus::Pass);
        assert!(c.detail.contains("1/1"));
        assert!(c.detail.contains("2 more"));
        assert!(c.detail.contains("1 probe(s) were inconclusive"));

        // With nothing probed at all it degrades to SKIP, not PASS.
        let c = decide_dangling_highlight(&[], 4, 0);
        assert_eq!(c.status, CheckStatus::Skip);
        assert!(c.detail.contains("4 more"));
    }

    #[test]
    fn census_row_lite_parses_the_ct_a1_provenance_fields_and_tolerates_their_absence() {
        let with = serde_json::json!({
            "id": "m1", "session_id": "s1",
            "source_kb": "docs", "source_artifact": "a1"
        });
        let row: CensusRowLite = serde_json::from_value(with).unwrap();
        assert_eq!(row.source_kb.as_deref(), Some("docs"));
        assert_eq!(row.source_artifact.as_deref(), Some("a1"));
        // Pre-CT-A1 shape: the fields simply aren't there.
        let without = serde_json::json!({ "id": "m1", "session_id": "s1" });
        let row: CensusRowLite = serde_json::from_value(without).unwrap();
        assert!(row.source_kb.is_none());
        assert!(row.source_artifact.is_none());
        assert_eq!(row.id.as_deref(), Some("m1"));
    }

    // --- kb-code why-hook -----------------------------------------------------

    #[test]
    fn why_hook_disabled_matches_bash_case_values() {
        assert!(why_hook_disabled(Some("off")));
        assert!(why_hook_disabled(Some("OFF")));
        assert!(why_hook_disabled(Some("1")));
        assert!(why_hook_disabled(Some("true")));
        assert!(why_hook_disabled(Some("yes")));
        assert!(!why_hook_disabled(Some("0")));
        assert!(!why_hook_disabled(Some("")));
        assert!(!why_hook_disabled(None));
    }

    #[test]
    fn decide_kb_code_why_hook_warns_when_kill_switch_set() {
        let c = decide_kb_code_why_hook(Some("off"), Some(true), true);
        assert_eq!(c.status, CheckStatus::Warn);
    }

    #[test]
    fn decide_kb_code_why_hook_pass_when_enabled() {
        let c = decide_kb_code_why_hook(None, Some(true), false);
        assert_eq!(c.status, CheckStatus::Pass);
    }

    #[test]
    fn decide_kb_code_why_hook_warns_when_plugin_disabled() {
        let c = decide_kb_code_why_hook(None, Some(false), false);
        assert_eq!(c.status, CheckStatus::Warn);
    }

    #[test]
    fn decide_kb_code_why_hook_skips_when_undetectable() {
        let c = decide_kb_code_why_hook(None, None, false);
        assert_eq!(c.status, CheckStatus::Skip);
    }

    #[test]
    fn kb_code_plugin_enabled_reads_enabled_plugins_map() {
        let v =
            serde_json::json!({"enabledPlugins": {"kb-code@kb-plugins": true, "other@x": true}});
        assert!(kb_code_plugin_enabled(&v));
        let v2 = serde_json::json!({"enabledPlugins": {"kb-code@kb-plugins": false}});
        assert!(!kb_code_plugin_enabled(&v2));
        let v3 = serde_json::json!({"enabledPlugins": {}});
        assert!(!kb_code_plugin_enabled(&v3));
    }

    /// The manual install of plugins/kb-code/README.md counts; a command that
    /// only mentions the script, or names one that cannot run, does not.
    #[cfg(unix)]
    #[test]
    fn a_hand_wired_why_hook_counts_when_its_program_can_run() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("my home");
        let dir = home.join(".claude/hooks");
        std::fs::create_dir_all(&dir).unwrap();
        let script = |name: &str, mode: u32| {
            let p = dir.join(name);
            std::fs::write(&p, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
            p.display().to_string()
        };
        let abs = script("kb-code-why.sh", 0o755);
        script("my-kb-code-why.sh", 0o755);
        let wired_as = |event: &str, cmd: &str| {
            let v = serde_json::json!({"hooks": {event: [
                {"matcher": "Bash", "hooks": [{"type": "command", "command": "true"}]},
                {"matcher": "Edit|Write", "hooks": [
                    {"type": "command", "command": cmd, "timeout": 8}
                ]},
            ]}});
            kb_code_why_hook_wired(&v, &home)
        };
        let wired = |cmd: &str| wired_as("PreToolUse", cmd);
        assert!(wired("~/.claude/hooks/kb-code-why.sh"));
        assert!(wired("~/.claude/hooks/kb-code-why.sh --flag"));
        assert!(wired("\"$HOME\"/.claude/hooks/kb-code-why.sh"));
        assert!(wired(&format!("\"{abs}\"")));

        assert!(!wired("echo ~/.claude/hooks/kb-code-why.sh"));
        assert!(!wired("~/.claude/hooks/my-kb-code-why.sh"));
        assert!(!wired("~/.claude/elsewhere/kb-code-why.sh"));
        assert!(!wired_as("PostToolUse", "~/.claude/hooks/kb-code-why.sh"));
        assert!(!kb_code_why_hook_wired(&serde_json::json!({}), &home));
        script("kb-code-why.sh", 0o644);
        assert!(!wired("~/.claude/hooks/kb-code-why.sh"), "not executable");

        let c = decide_kb_code_why_hook(None, Some(false), true);
        assert_eq!(c.status, CheckStatus::Pass, "{}", c.detail);
    }

    // --- render/json ------------------------------------------------------

    #[test]
    fn render_human_includes_glyphs_and_summary() {
        let checks = vec![
            HookCheck::pass("a", "ok"),
            HookCheck::warn("b", "meh").with_fix("do x"),
            HookCheck::skip("c", "dunno"),
        ];
        let s = render_human(&checks);
        assert!(s.contains('✓'));
        assert!(s.contains('⚠'));
        assert!(s.contains('○'));
        assert!(s.contains("fix: do x"));
        assert!(s.contains("1 pass, 1 warn, 0 fail, 1 skip (3 checks total)"));
        assert!(s.contains("harness scope"));
    }

    #[test]
    fn to_json_shape_has_id_status_detail_and_optional_fix() {
        let checks = vec![
            HookCheck::pass("a", "ok"),
            HookCheck::warn("b", "meh").with_fix("do x"),
        ];
        let v = to_json(&checks);
        let rows = v["checks"].as_array().unwrap();
        assert_eq!(rows[0]["id"], "a");
        assert_eq!(rows[0]["status"], "pass");
        assert_eq!(rows[0]["detail"], "ok");
        assert!(rows[0].get("fix").is_none());
        assert_eq!(rows[1]["fix"], "do x");
        assert!(v["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n.as_str().unwrap().contains("Claude Code only")));
    }

    // --- D30 slate marker GC ----------------------------------------------

    /// Backdate a file's mtime by `age_secs` (std only — no `filetime`
    /// dependency needed: `File::set_modified` has been stable since
    /// Rust 1.75, well under this workspace's 1.91 MSRV).
    fn touch_with_age(path: &Path, contents: &str, age_secs: u64) {
        std::fs::write(path, contents).unwrap();
        let ts = std::time::SystemTime::now() - std::time::Duration::from_secs(age_secs);
        std::fs::File::open(path).unwrap().set_modified(ts).unwrap();
    }

    const THIRTY_ONE_DAYS_SECS: u64 = 31 * 86_400;

    #[test]
    fn is_slate_marker_name_matches_the_explicit_session_marker_prefixes() {
        assert!(is_slate_marker_name("slate-cursor-sess-a"));
        assert!(is_slate_marker_name("slate-topic-sess-a"));
        assert!(is_slate_marker_name("context-scent-sess-a"));
        assert!(is_slate_marker_name("beat-heartbeat-sess-a"));
        assert!(is_slate_marker_name("beat-tool-sess-a"));
        assert!(is_slate_marker_name("status-checked-sess-a"));
        assert!(is_slate_marker_name("save-base-sess-a"));
        assert!(is_slate_marker_name("distill-scan-omp-sess-a"));
        assert!(is_slate_marker_name("distill-keep-omp-sess-a"));
        assert!(is_slate_marker_name("waked-kimi-sess-a"));
        // A non-marker is not selected. The slate ledger is not a marker
        // name, and a prefix without the trailing hyphen is not either.
        assert!(!is_slate_marker_name("current-session"));
        assert!(!is_slate_marker_name("current-session-repo-kb"));
        assert!(!is_slate_marker_name("ledger.jsonl"));
        assert!(!is_slate_marker_name("slate-ledger.jsonl"));
        assert!(!is_slate_marker_name("waked"));
        // A mid-write `.tmp` sibling (write_marker's atomic-rename source)
        // still starts with the prefix, so it is swept too once stale —
        // that is the intended behaviour, not an edge case to special-case.
        assert!(is_slate_marker_name("slate-cursor-sess-a.tmp"));
    }

    #[test]
    fn find_stale_slate_markers_selects_old_slate_files_only() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let now = chrono::Utc::now().timestamp();
        let twenty_nine_days = 29 * 86_400;

        // Fresh and 29-day cursors — younger than 30d, NOT selected.
        touch_with_age(&dir.join("slate-cursor-fresh"), "10\n", 0);
        touch_with_age(&dir.join("slate-cursor-young"), "10\n", twenty_nine_days);
        touch_with_age(&dir.join("context-scent-young"), "1\n", twenty_nine_days);
        // Old session markers, every explicit prefix — selected.
        touch_with_age(&dir.join("slate-cursor-old"), "5\n", THIRTY_ONE_DAYS_SECS);
        touch_with_age(&dir.join("slate-topic-old"), "v7\n", THIRTY_ONE_DAYS_SECS);
        touch_with_age(&dir.join("context-scent-old"), "1\n", THIRTY_ONE_DAYS_SECS);
        touch_with_age(&dir.join("beat-heartbeat-old"), "1\n", THIRTY_ONE_DAYS_SECS);
        touch_with_age(&dir.join("waked-kimi-old"), "1\n", THIRTY_ONE_DAYS_SECS);
        // Old, but not a marker name — NOT selected. Includes a slate-ledger
        // lookalike so GC never sweeps the ledger by accident.
        touch_with_age(
            &dir.join("current-session-repo-kb"),
            "sess-x\n1\n",
            THIRTY_ONE_DAYS_SECS,
        );
        touch_with_age(&dir.join("ledger.jsonl"), "{}\n", THIRTY_ONE_DAYS_SECS);
        touch_with_age(
            &dir.join("slate-ledger.jsonl"),
            "{}\n",
            THIRTY_ONE_DAYS_SECS,
        );
        // Old directory that happens to match the name — NOT selected
        // (is_file() gate).
        std::fs::create_dir(dir.join("slate-cursor-adir")).unwrap();

        let stale = find_stale_slate_markers(dir, now);
        let names: Vec<String> = stale
            .iter()
            .map(|m| m.path.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(
            names,
            vec![
                "beat-heartbeat-old",
                "context-scent-old",
                "slate-cursor-old",
                "slate-topic-old",
                "waked-kimi-old",
            ]
        );
        assert!(stale
            .iter()
            .all(|m| m.age_secs >= SLATE_MARKER_MAX_AGE_SECS));
        assert!(!names
            .iter()
            .any(|n| n.contains("young") || n.contains("ledger")));
    }

    #[test]
    fn find_stale_slate_markers_is_empty_on_a_missing_or_fresh_dir() {
        let now = chrono::Utc::now().timestamp();
        assert!(find_stale_slate_markers(Path::new("/does/not/exist"), now).is_empty());

        let tmp = tempfile::tempdir().unwrap();
        touch_with_age(&tmp.path().join("slate-cursor-fresh"), "1\n", 0);
        assert!(find_stale_slate_markers(tmp.path(), now).is_empty());
    }

    #[test]
    fn gc_stale_slate_markers_removes_only_the_stale_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let now = chrono::Utc::now().timestamp();
        let fresh = dir.join("slate-cursor-fresh");
        let old = dir.join("slate-topic-old");
        touch_with_age(&fresh, "1\n", 0);
        touch_with_age(&old, "v7\n", THIRTY_ONE_DAYS_SECS);

        let removed = gc_stale_slate_markers(dir, now);
        assert_eq!(removed, 1);
        assert!(fresh.exists(), "a fresh marker must survive the GC");
        assert!(!old.exists(), "a stale marker must be removed by --fix");

        // Idempotent: nothing left to remove on a second pass.
        assert_eq!(gc_stale_slate_markers(dir, now), 0);
    }

    /// The `--fix` help is hand-written clap text, so it is pinned to the one
    /// prefix list the code removes by: every prefix must be named in the doc
    /// comment of `fix` in main.rs and in docs/cli.md, so a new prefix cannot
    /// ship with stale help.
    #[test]
    fn fix_help_and_docs_name_every_marker_prefix_the_code_removes() {
        let main_rs = include_str!("../main.rs");
        let at = main_rs
            .find("/// Remove the per-session marker files")
            .expect("the --fix doc comment");
        let help: String = main_rs[at..]
            .lines()
            .take_while(|l| l.trim_start().starts_with("///"))
            .collect::<Vec<_>>()
            .join(" ");
        let help = help.replace("/// ", "");
        let cli_md = include_str!("../../../../docs/cli.md");
        for prefix in SESSION_MARKER_PREFIXES {
            let glob = format!("`{prefix}*`");
            assert!(help.contains(&glob), "--fix help omits {glob}: {help}");
            assert!(cli_md.contains(&glob), "docs/cli.md omits {glob}");
        }
    }

    #[test]
    fn outbox_check_counts_queued_writes_rejected_and_spooled_captures() {
        let tmp = tempfile::tempdir().unwrap();
        let clean = outbox_check(Some(tmp.path()));
        assert_eq!(clean.status, CheckStatus::Pass, "{}", clean.detail);

        let outbox = tmp.path().join("kb").join("outbox");
        std::fs::create_dir_all(&outbox).unwrap();
        std::fs::write(outbox.join("aaaaaaaa.json"), "{}").unwrap();
        std::fs::write(outbox.join("bbbbbbbb.json"), "{}").unwrap();
        std::fs::write(outbox.join("cccccccc.rejected"), "{}").unwrap();
        let c = outbox_check(Some(tmp.path()));
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.contains("2 queued"), "{}", c.detail);
        assert!(c.detail.contains("1 refused"), "{}", c.detail);
        assert!(c.fix.as_deref().unwrap().contains("kb outbox flush"));
        // A spooled capture: the manual command is no longer the only path.
        let fix = outbox_fix(0, 2).unwrap();
        assert!(fix.contains("--replay-spool"), "{fix}");
        assert!(
            fix.contains("drains a large spool in the background"),
            "{fix}"
        );
        assert!(!fix.contains("outbox flush"), "{fix}");
        assert_eq!(outbox_fix(1, 0).unwrap(), "`kb outbox flush`");
        assert!(outbox_fix(0, 0).is_none());
        assert_eq!(outbox_check(None).status, CheckStatus::Skip);
    }

    #[test]
    fn slate_marker_gc_check_passes_on_a_clean_cache_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let now = chrono::Utc::now().timestamp();
        let c = slate_marker_gc_check(Some(tmp.path()), now, None);
        assert_eq!(c.status, CheckStatus::Pass);
        assert!(c.detail.contains("no slate-cursor"));
    }

    #[test]
    fn slate_marker_gc_check_warns_and_names_the_fix_when_stale_markers_exist() {
        let tmp = tempfile::tempdir().unwrap();
        // `slate_marker_gc_check` joins "kb" onto the cache dir itself
        // (the same `<XDG_CACHE_HOME>/kb` every other check here uses).
        let kb_dir = tmp.path().join("kb");
        std::fs::create_dir_all(&kb_dir).unwrap();
        touch_with_age(
            &kb_dir.join("slate-cursor-old"),
            "5\n",
            THIRTY_ONE_DAYS_SECS,
        );
        let now = chrono::Utc::now().timestamp();
        let c = slate_marker_gc_check(Some(tmp.path()), now, None);
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.contains("1 stale"), "{}", c.detail);
        assert_eq!(
            c.fix.as_deref(),
            Some("kb doctor --hooks --fix removes them")
        );
    }

    #[test]
    fn slate_marker_gc_check_reports_the_removed_count_after_fix() {
        let tmp = tempfile::tempdir().unwrap();
        let now = chrono::Utc::now().timestamp();
        // After --fix already removed 2, the re-scan is clean; `removed`
        // is what makes the message say "removed" rather than "no markers".
        let c = slate_marker_gc_check(Some(tmp.path()), now, Some(2));
        assert_eq!(c.status, CheckStatus::Pass);
        assert!(c.detail.contains("removed 2"), "{}", c.detail);
    }

    #[test]
    fn slate_marker_gc_check_skips_with_no_resolvable_cache_dir() {
        let now = chrono::Utc::now().timestamp();
        assert_eq!(
            slate_marker_gc_check(None, now, None).status,
            CheckStatus::Skip
        );
    }

    // --- recall outcomes / doclens / backup age ----------------------------

    fn census(
        harness: &str,
        captures: u64,
        censused: u64,
        marker: u64,
        fallback: u64,
        failed: u64,
    ) -> HarnessRecallCensus {
        HarnessRecallCensus {
            harness: harness.into(),
            captures,
            subagents: 0,
            censused,
            marker_parsed: marker,
            fallback,
            failed,
        }
    }

    /// A harness seen only through subagent captures is not a silent one, and
    /// the census SQL keeps their markers out of the main numbers.
    #[test]
    fn recall_outcomes_counts_subagent_captures_apart() {
        let mut only_subagents = census("omp", 0, 0, 0, 0, 0);
        only_subagents.subagents = 40;
        let c = decide_recall_outcomes(std::slice::from_ref(&only_subagents));
        assert_eq!(c.status, CheckStatus::Skip);
        assert!(
            c.detail
                .contains("no main-session captures (+40 subagent captures, not judged)"),
            "{}",
            c.detail
        );
        let c = decide_recall_outcomes(&[census("claude", 2, 2, 3, 0, 0), only_subagents]);
        assert_eq!(c.status, CheckStatus::Pass, "{}", c.detail);
        assert!(c.detail.contains("+40 subagent captures"), "{}", c.detail);

        if std::process::Command::new("sqlite3")
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("s.sqlite");
        let made = std::process::Command::new("sqlite3")
            .arg(&db)
            .arg(
                "CREATE TABLE sessions (harness TEXT, is_newest INT, root_session_id TEXT, \
                 recall_marker_parsed INT, recall_fallback_parsed INT, recall_failed INT); \
                 INSERT INTO sessions VALUES ('omp', 1, NULL, 2, 0, 0), \
                 ('omp', 1, 'r', 0, 0, 5), ('omp', 1, 'r', NULL, NULL, NULL);",
            )
            .status()
            .unwrap();
        assert!(made.success());
        let rows = query_harness_census(&db).unwrap();
        let mut want = census("omp", 1, 1, 2, 0, 0);
        want.subagents = 2;
        assert_eq!(rows, vec![want]);
    }

    #[test]
    fn recall_outcomes_warns_when_a_harness_has_captures_and_zero_markers() {
        let c = decide_recall_outcomes(&[
            census("claude", 4, 4, 9, 1, 0),
            census("codex", 12, 12, 0, 0, 4),
        ]);
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.contains("codex"), "{}", c.detail);
        assert!(c.detail.contains("marker_parsed=0"), "{}", c.detail);
        assert!(c.detail.contains("fallback=0"), "{}", c.detail);
        assert!(c.detail.contains("failed=4"), "{}", c.detail);
        assert!(
            !c.detail.contains("claude:"),
            "a harness that parsed markers is not the warning: {}",
            c.detail
        );
    }

    #[test]
    fn recall_outcomes_passes_when_every_captured_harness_parsed_markers() {
        let c = decide_recall_outcomes(&[census("claude", 2, 2, 3, 0, 0)]);
        assert_eq!(c.status, CheckStatus::Pass);
        assert!(c.detail.contains("marker_parsed=3"), "{}", c.detail);
    }

    #[test]
    fn recall_outcomes_does_not_treat_an_uncensused_capture_as_a_measured_zero() {
        // NULL census (censused == 0) is not "zero parsed markers".
        let c = decide_recall_outcomes(&[census("grok", 5, 0, 0, 0, 0)]);
        assert_eq!(c.status, CheckStatus::Skip);
        assert!(c.detail.contains("not a measured zero"), "{}", c.detail);
    }

    const NO_MARKER_EXPECTED: &str = "grok: 5 captures; this harness does not add hook output";

    #[test]
    fn recall_outcomes_passes_when_the_only_silent_harness_discards_hook_output() {
        let c = decide_recall_outcomes(&[
            census("claude", 4, 4, 9, 1, 0),
            census("grok", 5, 5, 0, 0, 0),
        ]);
        assert_eq!(c.status, CheckStatus::Pass, "{}", c.detail);
        assert!(c.detail.contains("marker_parsed=9"), "{}", c.detail);
        assert!(c.detail.contains(NO_MARKER_EXPECTED), "{}", c.detail);
    }

    #[test]
    fn recall_outcomes_skips_without_a_fix_when_no_harness_can_carry_a_marker() {
        let c = decide_recall_outcomes(&[census("grok", 5, 5, 0, 0, 0)]);
        assert_eq!(c.status, CheckStatus::Skip, "{}", c.detail);
        assert_eq!(c.fix, None);
        assert!(c.detail.contains(NO_MARKER_EXPECTED), "{}", c.detail);
    }

    #[test]
    fn recall_outcomes_still_warns_on_failed_or_fallback_hits_of_an_exempt_harness() {
        for (fallback, failed) in [(0, 2), (2, 0)] {
            let c = decide_recall_outcomes(&[census("grok", 5, 5, 0, fallback, failed)]);
            assert_eq!(c.status, CheckStatus::Warn, "{}", c.detail);
        }
    }

    #[test]
    fn recall_outcomes_names_only_the_harness_that_should_have_markers() {
        let c = decide_recall_outcomes(&[
            census("codex", 12, 12, 0, 0, 0),
            census("grok", 5, 5, 0, 0, 0),
        ]);
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.contains("codex: 12 captures"), "{}", c.detail);
        assert!(
            !c.detail.contains("grok: 5 captures, marker_parsed=0"),
            "{}",
            c.detail
        );
    }

    #[test]
    fn recall_outcomes_stays_unmeasured_when_only_the_exempt_harness_is_censused() {
        let c = decide_recall_outcomes(&[
            census("claude", 3, 0, 0, 0, 0),
            census("grok", 5, 5, 0, 0, 0),
        ]);
        assert_eq!(c.status, CheckStatus::Skip, "{}", c.detail);
        assert!(c.detail.contains("not a measured zero"), "{}", c.detail);
    }

    #[test]
    fn harnesses_without_prompt_injection_are_known_harnesses() {
        for h in HARNESSES_WITHOUT_PROMPT_INJECTION {
            assert!(kb_core::sessions::HARNESSES.contains(h), "{h}");
        }
    }

    #[test]
    fn doclens_warns_when_code_refs_exist_and_code_url_is_null() {
        let c = decide_doclens_consumer(&[DoclensCorpus {
            kb: "notes".into(),
            code_url: None,
            code_refs: Some(12),
        }]);
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.contains("notes"), "{}", c.detail);
        assert!(c.detail.contains("code_url is null"), "{}", c.detail);
        assert!(c.detail.contains("extraction is not gated"), "{}", c.detail);
        assert_ne!(c.status, CheckStatus::Fail);
        let wired = decide_doclens_consumer(&[DoclensCorpus {
            kb: "notes".into(),
            code_url: Some("https://kbc.example".into()),
            code_refs: Some(12),
        }]);
        assert_eq!(wired.status, CheckStatus::Pass);
    }

    #[test]
    fn classify_backup_age_is_fresh_under_48h_and_warns_when_older() {
        let just_under = BACKUP_FRESH_MAX_SECS - 1;
        assert_eq!(classify_backup_age(Some(0)), CheckStatus::Pass);
        assert_eq!(classify_backup_age(Some(just_under)), CheckStatus::Pass);
        // A future mtime (clock skew) is younger than 48h, not stale.
        assert_eq!(classify_backup_age(Some(-30)), CheckStatus::Pass);
        assert_eq!(
            classify_backup_age(Some(BACKUP_FRESH_MAX_SECS)),
            CheckStatus::Warn
        );
        assert_eq!(
            classify_backup_age(Some(BACKUP_FRESH_MAX_SECS + 1)),
            CheckStatus::Warn
        );
    }

    #[test]
    fn classify_backup_age_fails_when_exports_are_missing_or_empty() {
        assert_eq!(classify_backup_age(None), CheckStatus::Fail);
    }

    fn row(kb: &str, export: KbExport) -> KbExportRow {
        KbExportRow {
            kb: kb.into(),
            export,
            uploaded: true,
        }
    }

    fn by_id<'a>(checks: &'a [HookCheck], id: &str) -> &'a HookCheck {
        checks
            .iter()
            .find(|c| c.id == id)
            .unwrap_or_else(|| panic!("no check {id} in {checks:?}"))
    }

    /// v0.44 B1 / A4-2(a) — a fresh tarball of ONE kb used to make the
    /// whole check PASS while another kb had none for months. F8 (A4.f4):
    /// each kb is its own check with a stable `backup-age:<kb>` id.
    #[test]
    fn one_fresh_kb_does_not_hide_a_stale_one() {
        let checks = decide_backup_age(
            Ok(vec![
                row(
                    "memory",
                    KbExport::Newest {
                        age_secs: 60,
                        name: "memory-x.tar.gz".into(),
                    },
                ),
                row(
                    "sessions",
                    KbExport::Newest {
                        age_secs: BACKUP_FRESH_MAX_SECS,
                        name: "sessions-old.tar.gz".into(),
                    },
                ),
            ]),
            false,
        );
        assert_eq!(checks.len(), 2);
        assert_eq!(
            by_id(&checks, "backup-age:memory").status,
            CheckStatus::Pass
        );
        let c = by_id(&checks, "backup-age:sessions");
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.contains("STALE"), "{}", c.detail);
        assert_eq!(c.fix.as_deref(), Some("kb backup --all"));
    }

    #[test]
    fn a_kb_with_no_tarball_fails_under_its_own_id() {
        let checks = decide_backup_age(Ok(vec![row("docs", KbExport::None)]), false);
        let c = by_id(&checks, "backup-age:docs");
        assert_eq!(c.status, CheckStatus::Fail);
        assert_eq!(c.fix.as_deref(), Some("kb backup --all"));
    }

    /// A4-2(c) — an idle kb is skipped on purpose; its old tarball is not stale.
    #[test]
    fn an_idle_kb_with_an_old_tarball_passes() {
        let checks = decide_backup_age(
            Ok(vec![row(
                "archive",
                KbExport::Idle {
                    age_secs: BACKUP_FRESH_MAX_SECS * 10,
                    name: "archive-x.tar.gz".into(),
                },
            )]),
            false,
        );
        let c = by_id(&checks, "backup-age:archive");
        assert_eq!(c.status, CheckStatus::Pass, "{}", c.detail);
        assert!(c.detail.contains("idle"), "{}", c.detail);
    }

    #[test]
    fn no_kb_state_is_a_skip_not_a_pass() {
        let checks = decide_backup_age(Ok(vec![]), false);
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].id, "backup-age");
        assert_eq!(checks[0].status, CheckStatus::Skip);
    }

    /// A13.f11 — with a complete `[backup]` remote configured, a tarball
    /// whose `.uploaded` marker is missing never left the host. Without the
    /// remote configured, local-only is a choice and not a finding.
    #[test]
    fn a_tarball_that_never_reached_the_offhost_target_is_named() {
        let mut r = row(
            "docs",
            KbExport::Newest {
                age_secs: 60,
                name: "docs-x.tar.gz".into(),
            },
        );
        r.uploaded = false;
        let checks = decide_backup_age(Ok(vec![r]), true);
        let c = by_id(&checks, "backup-age:docs");
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.contains("off-host"), "{}", c.detail);
        assert!(c.fix.as_deref().unwrap().contains("remote_cmd"));

        let mut local_only = row(
            "docs",
            KbExport::Newest {
                age_secs: 60,
                name: "docs-x.tar.gz".into(),
            },
        );
        local_only.uploaded = false;
        let checks = decide_backup_age(Ok(vec![local_only]), false);
        assert_eq!(
            by_id(&checks, "backup-age:docs").status,
            CheckStatus::Pass,
            "no remote configured: local-only is not a finding"
        );
    }

    /// F8 — `--strict` is a gate: WARN and FAIL trip it, SKIP does not, and
    /// without the flag the exit code is always 0.
    #[test]
    fn strict_exit_code_trips_on_warn_and_fail_only() {
        let pass = HookCheck::pass("a", "x");
        let skip = HookCheck::skip("b", "x");
        let warn = HookCheck::warn("c", "x");
        let fail = HookCheck::new("d", CheckStatus::Fail, "x");
        assert_eq!(strict_exit_code(&[pass.clone(), skip.clone()], true), 0);
        assert_eq!(strict_exit_code(&[pass.clone(), warn.clone()], true), 1);
        assert_eq!(strict_exit_code(&[pass, fail.clone()], true), 1);
        assert_eq!(strict_exit_code(&[warn, fail], false), 0);
    }

    fn daemon_stamp(sha: &str) -> Result<DaemonStamp, String> {
        Ok(DaemonStamp {
            version: Some("0.43-193-g9e1ac65".into()),
            build_sha: Some(sha.into()),
            ..Default::default()
        })
    }

    #[test]
    fn cli_skew_missing_cli_stamp_is_a_warn_not_a_pass() {
        let c = decide_cli_skew("0.0.0-dev", "unknown", daemon_stamp("9e1ac65aaaaa"), None);
        assert_eq!(c.id, "cli-skew");
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.contains("stamp missing"), "{}", c.detail);
        // Even with the daemon down: the CLI's own stamp is checkable.
        let c = decide_cli_skew("0.0.0-dev", "unknown", Err("down".into()), None);
        assert_eq!(c.status, CheckStatus::Warn);
    }

    #[test]
    fn cli_skew_same_build_passes_and_a_different_one_warns_with_distance() {
        let same = decide_cli_skew(
            "0.44-1-gabc",
            "9e1ac65aaaaa",
            daemon_stamp("9e1ac65aaaaa"),
            None,
        );
        assert_eq!(same.status, CheckStatus::Pass, "{}", same.detail);

        let behind = decide_cli_skew(
            "0.43-1-g111",
            "111111111111",
            daemon_stamp("9e1ac65aaaaa"),
            Some((193, 0)),
        );
        assert_eq!(behind.status, CheckStatus::Warn);
        assert!(
            behind.detail.contains("193 commit(s) behind"),
            "{}",
            behind.detail
        );
        assert!(behind.fix.is_some());

        let no_git = decide_cli_skew(
            "0.43-1-g111",
            "111111111111",
            daemon_stamp("9e1ac65aaaaa"),
            None,
        );
        assert_eq!(no_git.status, CheckStatus::Warn);
        assert!(!no_git.detail.contains("behind"), "{}", no_git.detail);
    }

    #[test]
    fn cli_skew_dirty_or_unstamped_daemon_and_down_daemon() {
        let dirty = decide_cli_skew(
            "0.44-1-gabc",
            "9e1ac65aaaaa-dirty",
            daemon_stamp("9e1ac65aaaaa"),
            None,
        );
        assert_eq!(dirty.status, CheckStatus::Warn);
        assert!(dirty.detail.contains("dirty"), "{}", dirty.detail);

        let unstamped =
            decide_cli_skew("0.44-1-gabc", "9e1ac65aaaaa", daemon_stamp("unknown"), None);
        assert_eq!(unstamped.status, CheckStatus::Warn);
        assert!(
            unstamped.detail.contains("stamp missing"),
            "{}",
            unstamped.detail
        );

        let down = decide_cli_skew("0.44-1-gabc", "9e1ac65aaaaa", Err("refused".into()), None);
        assert_eq!(down.status, CheckStatus::Skip);
    }

    /// v044-X3 — the skew message and remedy name the side that is OLDER. An
    /// ahead CLI must not be told to install the daemon's (older) build, and
    /// the "features inert" consequence belongs to a behind CLI only.
    #[test]
    fn cli_skew_wording_branches_on_behind_ahead_diverged_unknown() {
        let go = |div| {
            decide_cli_skew(
                "0.44-1-gabc",
                "111111111111",
                daemon_stamp("9e1ac65aaaaa"),
                div,
            )
        };
        let behind = go(Some((7, 0)));
        assert!(
            behind.detail.contains("7 commit(s) behind"),
            "{}",
            behind.detail
        );
        assert!(behind.detail.contains("inert"), "{}", behind.detail);
        assert_eq!(behind.fix.as_deref(), Some(CLI_SKEW_FIX_BEHIND));

        let ahead = go(Some((0, 4)));
        assert!(
            ahead.detail.contains("4 commit(s) ahead of the daemon"),
            "{}",
            ahead.detail
        );
        assert!(!ahead.detail.contains("behind"), "{}", ahead.detail);
        assert!(!ahead.detail.contains("inert"), "{}", ahead.detail);
        let fix = ahead.fix.as_deref().unwrap();
        assert!(fix.contains("redeploy the daemon"), "{fix}");
        assert!(!fix.starts_with("install the daemon's build"), "{fix}");

        let diverged = go(Some((3, 2)));
        assert!(diverged.detail.contains("diverged"), "{}", diverged.detail);
        assert_eq!(diverged.fix.as_deref(), Some(CLI_SKEW_FIX_UNKNOWN));

        let unknown = go(None);
        assert!(
            unknown.detail.contains("direction unknown"),
            "{}",
            unknown.detail
        );
        assert!(!unknown.detail.contains("behind"), "{}", unknown.detail);
        assert_eq!(unknown.status, CheckStatus::Warn);
    }

    /// v044-X3 — an unreadable config is a SKIP naming the cause, never a
    /// silent `offhost_expected = false`; a readable one adds nothing.
    #[test]
    fn unreadable_config_skips_the_offhost_half_loudly() {
        let (expected, skip) = offhost_expectation(Err(anyhow::anyhow!("toml: bad key at line 3")));
        assert!(!expected);
        let skip = skip.expect("a load failure must be reported");
        assert_eq!(skip.id, "backup-offhost");
        assert_eq!(skip.status, CheckStatus::Skip);
        assert!(skip.detail.contains("bad key at line 3"), "{}", skip.detail);
        // SKIP never trips --strict.
        assert_eq!(strict_exit_code(&[skip], true), 0);

        let (expected, skip) = offhost_expectation(Ok(kb_core::config::KbConfig::default()));
        assert!(!expected);
        assert!(skip.is_none());
    }

    // ---- FUDOCTOR: backup-age must not report a state dir the daemon does
    // not use. The daemon's `state_instance` marker (GET /api/identity) is
    // compared with the marker in the state dir this host can read.

    const MARKER_A: &str = "0123456789abcdef0123456789abcdef";
    const MARKER_B: &str = "fedcba9876543210fedcba9876543210";

    /// A state dir with one kb that has state but NO export: on the unguarded
    /// path that is `FAIL backup-age:docs` with the `kb backup --all` fix.
    fn leftover_state(marker: Option<&str>) -> (tempfile::TempDir, kb_core::paths::KbPaths) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = kb_core::paths::KbPaths::rooted_at(tmp.path(), "d");
        let dir = paths.state.join("docs");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.db"), b"db").unwrap();
        if let Some(m) = marker {
            std::fs::write(paths.state_instance_file(), m).unwrap();
        }
        (tmp, paths)
    }

    /// One-shot-per-connection HTTP server answering every request with
    /// `body` as JSON on a spare loopback port (never the prod daemon's).
    fn fake_identity_daemon(body: &'static str) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        assert_ne!(addr.port(), 4000);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { break };
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes());
            }
        });
        format!("http://{addr}")
    }

    async fn report_against(base: &str, paths: &kb_core::paths::KbPaths) -> Vec<HookCheck> {
        let daemon = fetch_identity(&reqwest::Client::new(), base)
            .await
            .map_err(|e| format!("{e:#}"));
        let cfg = kb_core::config::KbConfig::default();
        backup_age_report(paths, 1_800_000_000, Ok(cfg), None, &daemon, base)
    }

    /// A daemon whose marker differs from the local state dir's keeps its
    /// state elsewhere: ONE `backup-age` SKIP, no per-kb FAIL from leftovers,
    /// and `--strict` does not trip.
    #[tokio::test]
    async fn backup_age_skips_when_the_daemon_keeps_its_state_elsewhere() {
        let (_t, paths) = leftover_state(Some(MARKER_A));
        let base = fake_identity_daemon(
            r#"{"name":"kb","version":"x","build_sha":"abc","state_instance":"fedcba9876543210fedcba9876543210"}"#,
        );
        let checks = report_against(&base, &paths).await;
        assert_eq!(checks.len(), 1, "{checks:?}");
        assert_eq!(checks[0].id, "backup-age");
        assert_eq!(checks[0].status, CheckStatus::Skip);
        assert!(
            checks[0].detail.contains("keeps its state elsewhere")
                && checks[0].detail.contains(&base)
                && checks[0].detail.contains("inside its container"),
            "{}",
            checks[0].detail
        );
        assert!(!checks.iter().any(|c| c.id.starts_with("backup-age:")));
        assert_eq!(strict_exit_code(&checks, true), 0);
    }

    /// The census reads the same state dir, so the same mismatch is a SKIP and
    /// never "none carry a recall census" about a database the daemon does not
    /// use. With equal markers, or none to compare, the local one is read.
    #[tokio::test]
    async fn recall_outcomes_does_not_judge_a_state_dir_that_is_not_the_daemons() {
        let (_t, paths) = leftover_state(Some(MARKER_A));
        for (body, elsewhere) in [
            (
                r#"{"name":"kb","state_instance":"fedcba9876543210fedcba9876543210"}"#,
                true,
            ),
            (
                r#"{"name":"kb","state_instance":"0123456789abcdef0123456789abcdef"}"#,
                false,
            ),
            (r#"{"name":"kb"}"#, false),
        ] {
            let base = fake_identity_daemon(body);
            let daemon = fetch_identity(&reqwest::Client::new(), &base)
                .await
                .map_err(|e| format!("{e:#}"));
            let c = recall_outcomes_report(&paths, &[], &base, &daemon);
            assert_eq!(c.id, "recall-outcomes");
            assert_eq!(
                c.detail.contains("keeps its state elsewhere"),
                elsewhere,
                "{body}: {}",
                c.detail
            );
            if elsewhere {
                assert_eq!(c.status, CheckStatus::Skip);
                assert!(c.detail.contains("kb slo status"), "{}", c.detail);
                assert!(!c.detail.contains("none carry"), "{}", c.detail);
            }
        }
    }

    /// A local state dir with NO marker at all (a dead leftover from an old
    /// host daemon) against a daemon that serves one is also "elsewhere".
    #[tokio::test]
    async fn backup_age_skips_when_the_local_state_has_no_marker_but_the_daemon_does() {
        let (_t, paths) = leftover_state(None);
        let base = fake_identity_daemon(
            r#"{"name":"kb","state_instance":"fedcba9876543210fedcba9876543210"}"#,
        );
        let checks = report_against(&base, &paths).await;
        assert_eq!(checks.len(), 1, "{checks:?}");
        assert_eq!(checks[0].status, CheckStatus::Skip);
    }

    /// Same marker = the same-host install: the per-kb findings are exactly
    /// what `decide_backup_age(scan_kb_exports(..))` gives, with no extra row.
    #[tokio::test]
    async fn backup_age_reports_the_local_state_when_the_markers_match() {
        let (_t, paths) = leftover_state(Some(MARKER_A));
        let base = fake_identity_daemon(
            r#"{"name":"kb","state_instance":"0123456789abcdef0123456789abcdef"}"#,
        );
        let checks = report_against(&base, &paths).await;
        let expected = decide_backup_age(scan_kb_exports(&paths, 1_800_000_000, None), false);
        assert_eq!(
            checks.iter().map(|c| (&c.id, c.status)).collect::<Vec<_>>(),
            expected
                .iter()
                .map(|c| (&c.id, c.status))
                .collect::<Vec<_>>()
        );
        let c = by_id(&checks, "backup-age:docs");
        assert_eq!(c.status, CheckStatus::Fail);
        assert_eq!(c.fix.as_deref(), Some("kb backup --all"));
        assert!(!checks.iter().any(|c| c.id == "backup-age-origin"));
    }

    /// A daemon from before the marker: not verified, never a false mismatch.
    /// The local state is still reported, with an explicit note.
    #[tokio::test]
    async fn backup_age_grandfathers_a_daemon_without_a_marker() {
        for body in [
            r#"{"name":"kb","build_sha":"abc"}"#,
            r#"{"name":"kb","state_instance":null}"#,
        ] {
            let (_t, paths) = leftover_state(Some(MARKER_A));
            let base = fake_identity_daemon(body);
            let checks = report_against(&base, &paths).await;
            assert_eq!(
                by_id(&checks, "backup-age:docs").status,
                CheckStatus::Fail,
                "{body}: {checks:?}"
            );
            let n = by_id(&checks, "backup-age-origin");
            assert_eq!(n.status, CheckStatus::Skip);
            assert!(n.detail.contains("not verified"), "{}", n.detail);
        }
    }

    /// Daemon down: keep reporting the local state and say so in the output.
    #[tokio::test]
    async fn backup_age_keeps_the_local_state_and_says_so_when_the_daemon_is_unreachable() {
        let (_t, paths) = leftover_state(Some(MARKER_A));
        // A port nothing listens on: bind then drop.
        let dead = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://{}", l.local_addr().unwrap())
        };
        let checks = report_against(&dead, &paths).await;
        assert_eq!(by_id(&checks, "backup-age:docs").status, CheckStatus::Fail);
        let n = by_id(&checks, "backup-age-origin");
        assert_eq!(n.status, CheckStatus::Skip);
        assert!(
            n.detail.contains("unreachable") && n.detail.contains("local <state>/"),
            "{}",
            n.detail
        );
    }

    #[test]
    fn state_ownership_is_decided_from_the_two_markers_only() {
        let daemon = |m: Option<&str>| -> Result<DaemonStamp, String> {
            Ok(DaemonStamp {
                state_instance: m.map(str::to_string),
                ..Default::default()
            })
        };
        assert_eq!(
            decide_state_ownership(&daemon(Some(MARKER_A)), Some(MARKER_A)),
            StateOwnership::Same
        );
        assert_eq!(
            decide_state_ownership(&daemon(Some(MARKER_A)), Some(MARKER_B)),
            StateOwnership::Elsewhere
        );
        assert_eq!(
            decide_state_ownership(&daemon(Some(MARKER_A)), None),
            StateOwnership::Elsewhere
        );
        assert_eq!(
            decide_state_ownership(&daemon(None), Some(MARKER_A)),
            StateOwnership::NotVerified
        );
        assert_eq!(
            decide_state_ownership(&daemon(Some("")), Some(MARKER_A)),
            StateOwnership::NotVerified
        );
        assert!(matches!(
            decide_state_ownership(&Err("down".into()), Some(MARKER_A)),
            StateOwnership::Unreachable(_)
        ));
    }

    /// F8 / A13.f11 — the scan covers exactly the kbs the daemon serves (the
    /// set the schedule backs up), so the kb chosen to carry the daemon-scope
    /// members (`daemon_scope_kb`, shared with the schedule) is chosen from
    /// the same set. An unconfigured state dir is not scanned.
    #[test]
    fn doctor_scan_restricts_to_the_configured_kbs() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = kb_core::paths::KbPaths::rooted_at(tmp.path(), "d");
        for kb in ["aaa-unconfigured", "docs", "memory"] {
            let dir = paths.state.join(kb);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("index.db"), b"db").unwrap();
        }
        let configured = vec!["memory".to_string(), "docs".to_string()];
        let rows = scan_kb_exports(&paths, 1_800_000_000, Some(&configured)).unwrap();
        let names: Vec<&str> = rows.iter().map(|r| r.kb.as_str()).collect();
        assert_eq!(names, ["docs", "memory"]);
        let all = scan_kb_exports(&paths, 1_800_000_000, None).unwrap();
        assert_eq!(all.len(), 3);
    }

    fn set_mtime(path: &Path, secs: u64) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs))
            .unwrap();
    }

    /// A4-2(b) / A4-1 — only `<kb>-<stamp>.tar.gz` counts: a stray file, a
    /// sibling kb's export and a truncated (empty) tarball do not.
    #[test]
    fn scan_counts_only_this_kbs_nonempty_scheduled_tarball() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = kb_core::paths::KbPaths::rooted_at(tmp.path(), "d");
        let now = 1_800_000_000;
        for kb in ["docs", "memory", "sessions"] {
            let dir = paths.state.join(kb);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("index.db"), b"db").unwrap();
            set_mtime(&dir.join("index.db"), 1_700_000_000);
        }
        std::fs::create_dir_all(&paths.exports).unwrap();
        // docs: a stray file only.
        std::fs::write(paths.exports.join("notes.txt"), "x").unwrap();
        // memory: a good, fresh tarball.
        let good = paths.exports.join("memory-20260101-000000.tar.gz");
        std::fs::write(&good, b"tar").unwrap();
        set_mtime(&good, now as u64 - 60);
        // sessions: a truncated, empty tarball.
        let empty = paths.exports.join("sessions-20260101-000000.tar.gz");
        std::fs::write(&empty, b"").unwrap();
        set_mtime(&empty, now as u64 - 60);

        let rows = scan_kb_exports(&paths, now, None).unwrap();
        let by_kb = |k: &str| &rows.iter().find(|r| r.kb == k).unwrap().export;
        assert_eq!(
            by_kb("docs"),
            &KbExport::None,
            "a stray file is not a backup"
        );
        assert!(matches!(
            by_kb("memory"),
            KbExport::Idle { .. } | KbExport::Newest { .. }
        ));
        assert_eq!(
            by_kb("sessions"),
            &KbExport::Empty {
                name: "sessions-20260101-000000.tar.gz".into()
            }
        );
        let checks = decide_backup_age(Ok(rows), false);
        assert_eq!(by_id(&checks, "backup-age:docs").status, CheckStatus::Fail);
        assert_eq!(
            by_id(&checks, "backup-age:sessions").status,
            CheckStatus::Fail
        );
    }

    fn capture(harness: &str, started_at: i64, memories: u64) -> SessionCaptureLite {
        SessionCaptureLite {
            harness: harness.into(),
            started_at,
            memory_count: memories,
            child_count: 0,
        }
    }

    #[test]
    fn harness_memories_warns_and_names_a_harness_with_captures_and_no_memories() {
        let now = 1_700_000_000;
        let rows = fold_harness_memories(
            &[
                capture("claude", now - 3600, 2),
                capture("grok", now - 7200, 0),
                capture("grok", now - 86_400, 0),
                // Outside the 7-day window — must not create a row.
                capture("codex", now - HARNESS_MEMORY_WINDOW_SECS - 1, 0),
            ],
            now,
        );
        let c = decide_harness_memories(&rows, true);
        assert_eq!(c.status, CheckStatus::Warn);
        assert_ne!(c.status, CheckStatus::Fail);
        assert!(c.detail.contains("grok"), "{}", c.detail);
        assert!(c.detail.contains("2 captures"), "{}", c.detail);
        assert!(c.detail.contains("0 memories"), "{}", c.detail);
        assert!(
            !c.detail.contains("claude"),
            "a harness with memories is not the warning: {}",
            c.detail
        );
        assert!(
            !c.detail.contains("codex"),
            "a capture older than 7 days is not in the window: {}",
            c.detail
        );
    }

    #[test]
    fn harness_memories_names_the_subagents_apart_from_the_captures() {
        let now = 1_700_000_000;
        let mut main = capture("omp", now - 60, 0);
        main.child_count = 310;
        let c = decide_harness_memories(&fold_harness_memories(&[main], now), true);
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(
            c.detail
                .contains("omp: 1 captures (+310 subagent captures, not judged), 0 memories"),
            "{}",
            c.detail
        );
    }

    #[test]
    fn harness_memories_passes_when_every_recent_harness_wrote_a_memory() {
        let now = 1_700_000_000;
        let rows = fold_harness_memories(&[capture("omp", now - 60, 1)], now);
        let c = decide_harness_memories(&rows, true);
        assert_eq!(c.status, CheckStatus::Pass);
        assert!(c.detail.contains("successful memory"), "{}", c.detail);
    }

    #[test]
    fn harness_memories_skips_when_the_window_has_no_captures() {
        let c = decide_harness_memories(&[], true);
        assert_eq!(c.status, CheckStatus::Skip);
        assert!(c.detail.contains("no captures"), "{}", c.detail);
    }
}
