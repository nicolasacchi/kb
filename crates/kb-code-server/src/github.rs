//! GitHub READ overlay (Phase G-server) — origin parsing, the PR list/
//! comments lanes (`GET /api/prs`, `GET /api/prs/{number}/comments`), and
//! the ONE ref-write this module performs (`POST /api/prs/fetch`,
//! loopback-only — see [`fetch_pr_ref`]'s doc).
//!
//! # Origin parsing
//!
//! [`github_repo`] reads the configured repo's `origin` remote URL (`git
//! config --get remote.origin.url` — PRR-R2: deliberately NOT `git remote
//! get-url origin`, see [`origin_url`]'s own doc for why) and
//! [`parse_github_origin`] extracts an `(owner, name)` pair from either the https
//! (`https://github.com/owner/repo[.git]`) or ssh (`git@github.com:owner/
//! repo[.git]`, `ssh://git@github.com/owner/repo[.git]`) form. A
//! non-GitHub origin (a different host, or a repo with no `origin`
//! configured at all) is [`GithubError::NotGithubOrigin`]/
//! [`GithubError::NoOrigin`] — every route in `routes.rs` maps both to a
//! clean 400 ("not a github origin"), never a panic.
//!
//! # Auth + degradation
//!
//! [`GithubClient`] mirrors `join::kb_client::KbClient`'s own federation
//! precedent: one pooled `reqwest::Client` built once at construction, a
//! fixed [`TIMEOUT`] (5s, no retries). The bearer token is resolved **at
//! request time** (never baked at boot, never logged) via
//! [`resolve_github_token`]:
//!
//! 1. `[github] token_file` — mode 0600 (or 0400); a missing, unreadable,
//!    empty, or group/world-readable file falls through to the next rung.
//! 2. env [`GITHUB_TOKEN_ENV`] (`KB_CODE_GITHUB_TOKEN`).
//! 3. CLI-supplied token (`review start-pr --gh-token-from-cli`) — the CLI
//!    runs `gh auth token` and sends it in the request body. Loopback-only,
//!    never persisted. [`admit_cli_github_token`] refuses it off loopback.
//! 4. none — an unauthenticated request still works for a PUBLIC repo
//!    (GitHub's lower unauthenticated rate limit); a private repo 404s
//!    and is reported as [`PrMetaUnavailableCode::NoCredentials`].
//!
//! # A store BOUND to a gh account (D12)
//!
//! The rungs above are the PRE-STORE posture and stay exactly as they are
//! when no review store is involved. A store that pins `gh_user`, or has
//! recorded a `cred_account`, is BOUND to that gh account — the same
//! `bound` predicate the fetch ladder uses
//! ([`review_store::cred::resolve_fetch_credential`]), where any gh
//! failure STOPS the ladder instead of falling through to
//! `token_file` → anonymous → `inherit`. The api slot obeys the same rule
//! through [`ApiBinding::Bound`]: `[github] token_file` and
//! `KB_CODE_GITHUB_TOKEN` are not rungs of a bound store, so an ambient
//! token can never answer for the account the store fetches as. What
//! remains is the store's own gh-cli read, and — because the operator
//! handed it in for THIS request, off loopback — the CLI-supplied token.
//! Neither being available means an unauthenticated read, never another
//! identity's.
//!
//! Every review-side GitHub read reaches this client through ONE helper,
//! `reviews::forge_ctx`: it picks the project (the store's `forge_slug`,
//! else the member's `origin`) AND the binding together, and a store lookup
//! that FAILS (DB error, join error, refused store credential) yields a
//! closed context — no project, a client bound to nothing — rather than the
//! `origin` + ambient-token fallback. [`ApiBinding`] has no `Default` for the
//! same reason: the permissive variant must be named at every site.
//!
//! A network failure or a non-2xx response is reported as a
//! [`GithubApiError`] the ROUTE then folds into a typed
//! [`PrMetaUnavailable`] (`no-credentials|not-found|forbidden|
//! rate-limited|network`) with an EMPTY result set and an ordinary
//! HTTP 200 — never a 5xx for "GitHub had a bad day" — mirroring how
//! `search::sessions`'s lane degrades kb-unreachable rather than failing
//! the whole Search-Everywhere box.
//!
//! `[github] api_base` (default [`GithubSection::DEFAULT_API_BASE`]
//! (`crate::config`)) is the ONLY seam this module's own tests (and
//! `tests/review_routes.rs`) use to redirect every call at a local mock
//! server instead of the real network — no test in this crate ever
//! reaches api.github.com.

// v0.44 F1 (P2/K2 carry-over): no swallowed `Result` in a security-posture
// module -- a failed check must be a named outcome, never a silent
// fall-through. Test code is exempt; `cfg_attr(not(test), ..)` keeps
// `--all-targets` clippy from judging fixture plumbing.
// scripts/check-posture-swallow.sh ratchets the `.ok()` / `unwrap_or(` forms
// this lint cannot see.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::config::GithubSection;
use crate::git::user_git;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

/// Env rung of the GitHub credential ladder. Read at request time, never
/// logged.
pub const GITHUB_TOKEN_ENV: &str = "KB_CODE_GITHUB_TOKEN";

/// Fixed, non-configurable — see the module doc. This lane must never be
/// the reason a `GET /api/prs`/`GET /api/prs/{n}/comments` request hangs.
pub const TIMEOUT: Duration = Duration::from_secs(5);

/// `GET /api/prs`'s cap — a plain fixed ceiling, not a paginated surface,
/// mirroring `history::compare::MAX_COMMITS`'s own convention.
pub const MAX_PRS: usize = 100;

/// `GET /api/prs/{n}/comments`'s cap (review + issue comments combined).
pub const MAX_COMMENTS: usize = 200;

/// PRR-R2 (design doc §2 row 3) — `GET /api/prs/{n}/checks`'s cap. Same
/// fixed-ceiling convention as [`MAX_PRS`]/[`MAX_COMMENTS`].
pub const MAX_CHECKS: usize = 50;

/// PRR addendum-2 §A — `GET /api/prs/{n}/reviews`'s cap on the number of
/// individual review submissions folded into the per-reviewer summary
/// (NOT a cap on distinct reviewers — many submissions can collapse to few
/// reviewers). Same fixed-ceiling convention as the others above.
pub const MAX_REVIEW_SUBMISSIONS: usize = 100;

// --- origin parsing --------------------------------------------------------

#[derive(Debug, thiserror::Error)]
pub enum GithubError {
    #[error("failed to spawn git: {0}")]
    Spawn(std::io::Error),
    #[error("git remote get-url origin failed: {0}")]
    NoOrigin(String),
    #[error("origin {0:?} is not a github repository")]
    NotGithubOrigin(String),
    #[error("git fetch failed: {0}")]
    FetchFailed(String),
}

pub type Result<T> = std::result::Result<T, GithubError>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GithubRepo {
    pub owner: String,
    pub name: String,
}

/// `git -C repo_root config --get remote.origin.url`, trimmed.
///
/// PRR-R2 — deliberately NOT `git remote get-url origin`: per `git-remote(1)`,
/// `get-url` "expands" `url.<base>.insteadOf`/`pushInsteadOf` rewrites, so on
/// a repo using those (a corporate GitHub Enterprise mirror, or — the case
/// that actually surfaced this — this crate's OWN test fixtures, which use
/// `insteadOf` to redirect a `https://github.com/owner/repo.git` origin's
/// ACTUAL fetch traffic to a local bare repo while keeping the CONFIGURED
/// URL github-shaped) `get-url` would report the REWRITTEN target, which
/// [`parse_github_origin`] can never recognise as a GitHub host. `config
/// --get` reads the raw configured value — exactly "what GitHub repo does
/// this origin represent," which is what every caller of [`github_repo`]
/// actually wants, and is also MORE correct in the mirror case (an
/// `insteadOf`-redirected origin is still, semantically, the same GitHub
/// repo). `fetch_pr_ref`'s own `git fetch origin …` call is a SEPARATE git
/// invocation that keeps applying `insteadOf` internally regardless of how
/// this function reads the configured URL — the two are not coupled.
fn origin_url(repo_root: &Path) -> Result<String> {
    let out = user_git(repo_root, ["config", "--get", "remote.origin.url"])
        .output()
        .map_err(GithubError::Spawn)?;
    if !out.status.success() {
        return Err(GithubError::NoOrigin(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Parse a raw git remote URL into `(owner, name)` — see the module doc
/// for the accepted https/ssh forms. Pure (no I/O), directly unit-testable
/// against fixture strings. `None` for anything that isn't recognisably a
/// `github.com` origin.
pub fn parse_github_origin(url: &str) -> Option<GithubRepo> {
    let rest = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("http://github.com/"))
        .or_else(|| url.strip_prefix("git@github.com:"))
        .or_else(|| url.strip_prefix("ssh://git@github.com/"))?;
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let (owner, name) = rest.split_once('/')?;
    if owner.is_empty() || name.is_empty() || name.contains('/') {
        return None;
    }
    Some(GithubRepo {
        owner: owner.to_string(),
        name: name.to_string(),
    })
}

/// `repo_root`'s `origin` remote, resolved to a GitHub `(owner, name)` —
/// [`GithubError::NoOrigin`] when there's no `origin` remote configured at
/// all, [`GithubError::NotGithubOrigin`] when there IS one but it doesn't
/// point at `github.com`.
pub fn github_repo(repo_root: &Path) -> Result<GithubRepo> {
    let url = origin_url(repo_root)?;
    parse_github_origin(&url).ok_or_else(|| GithubError::NotGithubOrigin(url.clone()))
}

/// Is `url` a page of the forge: `https`, no user part, on `github.com` (the
/// only origin [`parse_github_origin`] accepts) or on the web host behind
/// `api_base`? What passes is stored and later rendered as a link, so
/// anything else is refused where it enters.
fn is_forge_web_url(api_base: &str, url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(url) else {
        return false;
    };
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    if host == "github.com" {
        return true;
    }
    let Ok(api) = reqwest::Url::parse(api_base) else {
        return false;
    };
    api.host_str()
        .is_some_and(|h| h == host || h.strip_prefix("api.") == Some(host))
}

// --- the ONE ref-write: `POST /api/prs/fetch` ------------------------------

/// `git fetch origin +refs/pull/<n>/head:refs/kbc/pr/<n>` — the operator-
/// approved ref-write namespace for a fetched PR head (plan §Architecture):
/// `refs/kbc/*` is deliberately NOT `refs/heads/*` (never surfaces as a
/// local branch a plain `git branch`/checkout would show, and can never
/// collide with an operator's own branch names) and is the ONE new git
/// ref-write this daemon performs outside `checkout::switch_repo` (W4.7's
/// "the ONLY working-tree mutation" ruling is unaffected — a ref-db write
/// under `refs/kbc/*` touches neither the working tree nor HEAD, so it
/// doesn't compete with that rule; it is a companion ruling for this ONE
/// additional ref-namespace, not a relaxation of it).
///
/// `number` is typed `u32` end-to-end (the route's JSON body deserializes
/// straight into a `u32`) — this is what makes the refspec injection-safe
/// BY CONSTRUCTION: a `u32`'s `Display` can only ever produce ASCII
/// digits, so `format!("+refs/pull/{number}/head:refs/kbc/pr/{number}")`
/// can never smuggle a `-`-prefixed flag, a `..`, or any other
/// revspec/refspec metacharacter into the argv this hands to `git fetch`.
pub fn fetch_pr_ref(repo_root: &Path, number: u32) -> Result<(String, String)> {
    fetch_pr_ref_with(repo_root, number, WORK_TREE_FETCH_TIMEOUT)
}

/// Deadline for a network fetch into a member's own clone (the `start-pr`
/// fallback and `prs/fetch`). Equal to the review store's default base-fetch
/// budget so the two paths agree on what "slow but alive" means; the point
/// is that it EXISTS — a stalled remote used to hold the job (and, behind
/// it, `repo_guard`) until the 6 h job horizon.
pub const WORK_TREE_FETCH_TIMEOUT: Duration = Duration::from_secs(1800);

/// Why a [`run_git_bounded`] call produced no stdout.
#[derive(Debug)]
pub(crate) enum BoundedGitError {
    Spawn(std::io::Error),
    Failed {
        status: i32,
        stderr: String,
    },
    /// The deadline fired and the child's whole process group was killed
    /// (`review_store::FailureClass::Timeout`).
    Timeout(Duration),
}

impl BoundedGitError {
    /// The class slug a timeout is reported under.
    pub(crate) fn timeout_message(d: Duration) -> String {
        format!(
            "git fetch timed out after {}s ({}); the process group was killed",
            d.as_secs(),
            crate::review_store::FailureClass::Timeout.slug()
        )
    }
}

/// Run `git -C <repo_root> <args>` with a hard deadline, in its own process
/// group (killed whole on expiry), with prompts disabled
/// (`GIT_TERMINAL_PROMPT=0`, `SSH_ASKPASS_REQUIRE=never`, ssh `BatchMode`
/// unless the user configured their own ssh command) and stdin closed.
/// Synchronous — call it under `spawn_blocking`.
pub(crate) fn run_git_bounded(
    repo_root: &Path,
    alternates: Option<(&'static str, &Path)>,
    args: &[&str],
    timeout: Duration,
) -> std::result::Result<Vec<u8>, BoundedGitError> {
    let mut cmd = user_git(repo_root, args);
    if let Some((k, v)) = alternates {
        cmd.env(k, v);
    }
    cmd.env("SSH_ASKPASS_REQUIRE", "never");
    if std::env::var_os("GIT_SSH_COMMAND").is_none() && !ssh_command_configured(repo_root) {
        cmd.env(
            "GIT_SSH_COMMAND",
            "ssh -o BatchMode=yes -o ConnectTimeout=10",
        );
    }
    let spec = crate::review_store::RunSpec {
        timeout,
        stdout_cap: 1 << 20,
        stderr_cap: 64 << 10,
        stdin: None,
    };
    let cap = crate::review_store::run_bounded(&mut cmd, &spec).map_err(BoundedGitError::Spawn)?;
    if cap.timed_out {
        return Err(BoundedGitError::Timeout(timeout));
    }
    match cap.status {
        Some(st) if st.success() => Ok(cap.stdout),
        Some(st) => Err(BoundedGitError::Failed {
            status: st.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&cap.stderr).trim().to_string(),
        }),
        None => Err(BoundedGitError::Timeout(timeout)),
    }
}

fn ssh_command_configured(repo_root: &Path) -> bool {
    user_git(repo_root, ["config", "--get", "core.sshCommand"])
        .output()
        .map(|o| o.status.success() && !o.stdout.iter().all(u8::is_ascii_whitespace))
        .unwrap_or(false)
}

/// The only ref namespaces a fetch into the operator's clone may write:
/// kb-code's own, and the remote-tracking branch a review base is measured
/// against.
const FETCH_DESTINATIONS: &[&str] = &["refs/kbc/", "refs/remotes/origin/"];

/// Fetch ONE ref from `origin` into the operator's clone and write exactly
/// one ref, `dst`. Without the flags git would also create a tag for every
/// tagged commit it brings in, rewrite `FETCH_HEAD`, fetch submodules, and
/// (`--refmap=`) update whatever remote-tracking refs the clone's own
/// `remote.origin.fetch` maps `src` to.
pub(crate) fn fetch_origin_ref(
    repo_root: &Path,
    alternates: Option<(&'static str, &Path)>,
    src: &str,
    dst: &str,
    timeout: Duration,
) -> std::result::Result<(), BoundedGitError> {
    let allowed = FETCH_DESTINATIONS.iter().any(|ns| dst.starts_with(ns));
    if !allowed || src.contains(':') || dst.contains(':') {
        return Err(BoundedGitError::Failed {
            status: -1,
            stderr: format!("refused to fetch {src:?} into {dst:?}"),
        });
    }
    let refspec = format!("+{src}:{dst}");
    run_git_bounded(
        repo_root,
        alternates,
        &[
            "fetch",
            "--no-tags",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "--refmap=",
            "origin",
            &refspec,
        ],
        timeout,
    )
    .map(drop)
}

/// [`fetch_pr_ref`] with an explicit deadline (the test seam: a remote that
/// accepts a connection and then stalls must fail within it).
pub fn fetch_pr_ref_with(
    repo_root: &Path,
    number: u32,
    timeout: Duration,
) -> Result<(String, String)> {
    let target_ref = format!("refs/kbc/pr/{number}");
    let src = format!("refs/pull/{number}/head");
    match fetch_origin_ref(repo_root, None, &src, &target_ref, timeout) {
        Ok(()) => {}
        Err(BoundedGitError::Spawn(e)) => return Err(GithubError::Spawn(e)),
        Err(BoundedGitError::Failed { stderr, .. }) => {
            return Err(GithubError::FetchFailed(stderr));
        }
        Err(BoundedGitError::Timeout(d)) => {
            return Err(GithubError::FetchFailed(BoundedGitError::timeout_message(
                d,
            )));
        }
    }

    let sha_out = user_git(repo_root, ["rev-parse", "--verify", &target_ref])
        .output()
        .map_err(GithubError::Spawn)?;
    if !sha_out.status.success() {
        return Err(GithubError::FetchFailed(format!(
            "fetch succeeded but {target_ref} could not be resolved: {}",
            String::from_utf8_lossy(&sha_out.stderr).trim()
        )));
    }
    let sha = String::from_utf8_lossy(&sha_out.stdout).trim().to_string();
    Ok((target_ref, sha))
}

// --- the GitHub REST API client --------------------------------------------

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PrOut {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub head_ref: String,
    pub base_ref: String,
    pub updated_at: String,
    pub draft: bool,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PrCommentOut {
    /// PRR addendum-2 §A — the comment's own GitHub id. Every prior
    /// consumer of this struct (`GET /api/prs/{n}/comments`) simply never
    /// read it; `GET /api/reviews/{id}/github-threads` needs it to nest
    /// replies (`in_reply_to`) and key its position cache.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub id: Option<u64>,
    pub author: String,
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub line: Option<u64>,
    /// PRR addendum-2 §A — GitHub's own `original_line`, kept SEPARATE
    /// from `line` (which already falls back to this below when `line`
    /// itself is null — an outdated inline comment) so a caller that needs
    /// to tell the two apart (`github-threads`' position mapper, which
    /// prefers `line` but falls back to this same value) still can.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub original_line: Option<u64>,
    /// PRR addendum-2 §A — `"LEFT"` (old file) | `"RIGHT"` (new file,
    /// GitHub's own default when the field is absent), verbatim.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub side: Option<String>,
    /// PRR addendum-2 §A — the unified-diff hunk GitHub anchors this
    /// comment to. `github-threads`' position mapper derives the anchored
    /// line's text from this hunk's LAST line.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub diff_hunk: Option<String>,
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub in_reply_to: Option<u64>,
    /// PRR addendum-2 §A — the comment's GitHub web URL. A GitHub-origin
    /// thread's "Reply" action deep-links here — the SPA never writes to
    /// GitHub.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub html_url: Option<String>,
}

/// PRR-R2 (design doc §2 row 2) — `GET /api/prs/{n}`'s shape. A SEPARATE
/// struct from [`PrOut`] (not an extension of it): the single-PR REST
/// endpoint (`GET /repos/{o}/{r}/pulls/{n}`) returns fields the LIST
/// endpoint (`list_pulls`'s `GET .../pulls?state=open`) never does —
/// `mergeable_state`/`merged`/`labels` are computed/populated lazily by
/// GitHub and are absent from the list response — so widening [`PrOut`]
/// would either lie about what `list_pulls` actually returns or force every
/// existing `PrOut` construction site to grow new `None`s for fields that
/// endpoint can never fill. Works for open, closed, AND merged PRs (unlike
/// `list_pulls`, which is `state=open`-only by design) — GitHub's single-PR
/// endpoint answers regardless of state.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PrDetailOut {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub head_ref: String,
    /// The PR head commit's sha, per GitHub — distinct from (but normally
    /// identical to) the sha a local `refs/kbc/pr/<n>` fetch resolves to.
    pub head_sha: String,
    pub base_ref: String,
    pub updated_at: String,
    pub draft: bool,
    /// `"open"` | `"closed"` — GitHub's own `state` field.
    pub state: String,
    pub merged: bool,
    pub labels: Vec<String>,
    /// PRR addendum-2 §Expansion-2 (operator "GitHub conversation in the
    /// Room" addition) — GitHub REST's `mergeable_state` (`clean` | `dirty`
    /// | `unstable` | `blocked` | `behind` | `draft` | `unknown` |
    /// `has_hooks`), surfaced verbatim under the name the design docs use
    /// for the concept (`mergeStateStatus`, GitHub's GraphQL name for the
    /// same idea). `None` only when GitHub's own response omits the field
    /// entirely (has not happened in practice, but the REST field is
    /// documented as computed asynchronously and can be genuinely absent on
    /// a very fresh PR) — never fabricated as `"unknown"` when the wire
    /// simply didn't say so.
    pub merge_state_status: Option<String>,
    /// V70-A3X — the PR's description body (GitHub's own `body`, raw
    /// markdown, verbatim). `None` when GitHub's response has `body: null`
    /// (an empty-description PR) — additive field, every existing
    /// `PrDetailOut` construction site (only [`GithubClient::get_pull`]
    /// itself) gained it in lock-step.
    pub body: Option<String>,
}

/// PRR-R2 (design doc §2 row 3) — one normalized GitHub Checks API run, the
/// shape both `GET /api/prs/{n}/checks` and `create_review_pr`'s embedded
/// `pr_meta_json.checks` snapshot (design doc §1.2) use. `status` is
/// NORMALIZED into the design doc's closed 4-set (`pass|fail|warn|pending`)
/// — see [`normalize_check_status`] — because GitHub's own two-axis
/// `status`/`conclusion` pair is not itself the vocabulary any consumer of
/// this crate's wire format wants to branch on.
// V73-K5 — `Deserialize` is ADDITIVE (this struct already documents the
// exact `pr_meta_json.checks` snapshot shape): `review_doc::routes::
// derive_ci` reads that shape BACK out of the stored snapshot to build the
// `ci:` block's derived entries, rather than re-parsing it into a THIRD,
// hand-rolled shape that could drift from this one.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckRunOut {
    pub name: String,
    /// `"pass"` | `"fail"` | `"warn"` | `"pending"` — see
    /// [`normalize_check_status`].
    pub status: String,
    /// GitHub's own raw `conclusion` (when `status="completed"`) or
    /// `status` (queued/in_progress) string — preserved verbatim beside the
    /// normalized field above so a caller that wants GitHub's own precision
    /// (e.g. distinguishing `skipped` from `neutral`, both normalized to
    /// `warn`) still can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub note: Option<String>,
    /// Seconds between `started_at` and `completed_at`, when GitHub
    /// reported both as parseable RFC3339 timestamps; `None` on a
    /// still-running check or an unparseable timestamp — never a guessed 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub duration: Option<i64>,
}

/// PRR addendum-2 §A — one reviewer's LATEST review state, `GET
/// /api/prs/{n}/reviews`'s per-reviewer summary row (raw read; the
/// `/github-threads` composition route that anchors these into the diff is
/// a LATER unit).
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReviewerStateOut {
    pub reviewer: String,
    /// GitHub's own review-state vocabulary, verbatim:
    /// `APPROVED | CHANGES_REQUESTED | COMMENTED | DISMISSED | PENDING`.
    pub state: String,
    pub submitted_at: Option<String>,
}

/// The client-side value `list_reviews` assembles. NOT the wire body: the
/// route wraps this in `PrReviewsResponse`, which adds `schema` and
/// `unavailable_reason` (routes.rs). It used to carry the
/// `ts(export)` attribute, which generated a `PrReviewsOut.ts` describing
/// only the three fields below — so the generated type and the hand-written
/// `web-code/src/api/types.ts` copy of the same NAME disagreed (the latter
/// carried `schema` + `unavailable_reason`, and made `review_decision`
/// optional where the generated one had it required). `gen-ts-code-check`
/// diffs only the generated dir, so it stayed green while the real client
/// type was wrong. The export now lives on `PrReviewsResponse`, which is
/// what actually crosses the wire; the file keeps this name so the
/// hand-written copy can be deleted and re-exported from `generated/`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PrReviewsOut {
    /// One row per reviewer who has SUBMITTED at least one review, folded
    /// down to their most-recently-submitted state (GitHub's own reviews
    /// list is append-only across re-review rounds — a reviewer can
    /// APPROVE, then a later push makes them re-review and DISMISS/re-
    /// APPROVE; only the latest state per login is meaningful).
    pub reviewers: Vec<ReviewerStateOut>,
    /// Logins with a PENDING review request who have not yet submitted
    /// anything (`GET .../requested_reviewers`) — distinct from a
    /// `"PENDING"` state in `reviewers` above (which GitHub only reports
    /// for an in-progress, not-yet-submitted review DRAFT by someone who
    /// HAS started one; requested-but-untouched reviewers never appear
    /// there at all).
    pub requested_reviewers: Vec<String>,
    /// A LOCAL, best-effort approximation of GitHub's GraphQL
    /// `reviewDecision` (`APPROVED | CHANGES_REQUESTED | REVIEW_REQUIRED |
    /// null`) — computed purely from `reviewers`' latest states (any
    /// CHANGES_REQUESTED wins; else any APPROVED; else `None`). This is
    /// NOT the authoritative branch-protection-aware value GitHub's GraphQL
    /// API computes (which additionally knows required-review-count rules
    /// this REST-only client has no way to see) — deliberately never
    /// reports `"REVIEW_REQUIRED"` (that would claim knowledge of branch
    /// protection rules this client doesn't have); an unresolved PR with no
    /// CHANGES_REQUESTED and no APPROVED is honestly `None`, not a guess.
    pub review_decision: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GhUser {
    login: String,
}

#[derive(Debug, Deserialize)]
struct GhRef {
    #[serde(rename = "ref")]
    r: String,
}

#[derive(Debug, Deserialize)]
struct GhPull {
    number: u64,
    title: String,
    user: Option<GhUser>,
    head: GhRef,
    base: GhRef,
    updated_at: String,
    #[serde(default)]
    draft: bool,
}

#[derive(Debug, Deserialize)]
struct GhReviewComment {
    #[serde(default)]
    id: Option<u64>,
    user: Option<GhUser>,
    body: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    line: Option<u64>,
    #[serde(default)]
    original_line: Option<u64>,
    /// PRR addendum-2 §A — `"LEFT"` | `"RIGHT"`.
    #[serde(default)]
    side: Option<String>,
    #[serde(default)]
    diff_hunk: Option<String>,
    created_at: String,
    #[serde(default)]
    in_reply_to_id: Option<u64>,
    #[serde(default)]
    html_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GhIssueComment {
    #[serde(default)]
    id: Option<u64>,
    user: Option<GhUser>,
    body: String,
    created_at: String,
    #[serde(default)]
    html_url: Option<String>,
}

/// `GET /repos/{o}/{r}/pulls/{n}`'s response — only the fields
/// [`PrDetailOut`] needs; every other field GitHub returns is unread.
#[derive(Debug, Deserialize)]
struct GhPullDetail {
    number: u64,
    title: String,
    user: Option<GhUser>,
    head: GhPullDetailHead,
    base: GhRef,
    updated_at: String,
    #[serde(default)]
    draft: bool,
    state: String,
    #[serde(default)]
    merged: bool,
    #[serde(default)]
    labels: Vec<GhLabel>,
    #[serde(default)]
    mergeable_state: Option<String>,
    /// V70-A3X.
    #[serde(default)]
    body: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GhPullDetailHead {
    #[serde(rename = "ref")]
    r: String,
    sha: String,
}

#[derive(Debug, Deserialize)]
struct GhLabel {
    name: String,
}

/// `GET /repos/{o}/{r}/commits/{sha}/check-runs`'s response envelope.
#[derive(Debug, Deserialize)]
struct GhCheckRunsResponse {
    #[serde(default)]
    check_runs: Vec<GhCheckRun>,
}

#[derive(Debug, Deserialize)]
struct GhCheckRun {
    name: String,
    /// `"queued"` | `"in_progress"` | `"completed"`.
    status: String,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    started_at: Option<String>,
    #[serde(default)]
    completed_at: Option<String>,
}

/// `GET /repos/{o}/{r}/pulls/{n}/reviews`'s response — one row per
/// SUBMITTED review (may include multiple rows per reviewer across
/// re-review rounds; [`GithubClient::list_reviews`] folds to latest-only).
#[derive(Debug, Deserialize)]
struct GhReview {
    user: Option<GhUser>,
    /// `APPROVED | CHANGES_REQUESTED | COMMENTED | DISMISSED | PENDING`.
    state: String,
    #[serde(default)]
    submitted_at: Option<String>,
}

/// `GET /repos/{o}/{r}/pulls/{n}/requested_reviewers`'s response — this
/// client only reads the individual-user half (`users`); team review
/// requests (`teams`) are a distinct GitHub concept this v1 doesn't surface.
#[derive(Debug, Deserialize)]
struct GhRequestedReviewers {
    #[serde(default)]
    users: Vec<GhUser>,
}

/// Normalize GitHub's two-axis `status`/`conclusion` pair into the design
/// doc's closed 4-set (`pass|fail|warn|pending`). `status != "completed"`
/// is always `"pending"` regardless of `conclusion` (GitHub only ever
/// populates `conclusion` once a run completes). A `"completed"` run with
/// no `conclusion` at all (a documented-but-rare GitHub inconsistency) maps
/// to `"warn"` rather than crashing or guessing pass/fail.
fn normalize_check_status(status: &str, conclusion: Option<&str>) -> &'static str {
    if status != "completed" {
        return "pending";
    }
    match conclusion {
        Some("success") => "pass",
        Some("failure") | Some("timed_out") | Some("action_required") | Some("cancelled") => "fail",
        Some("neutral") | Some("skipped") | Some("stale") | None => "warn",
        Some(_other) => "warn",
    }
}

/// Parse a GitHub `Link` response header (RFC 8288) for the `rel="next"`
/// target URL, if present. GitHub's own format: comma-separated
/// `<url>; rel="name"[; ...]` entries, e.g. `<https://api.github.com/
/// repositories/1/pulls/1/comments?page=2>; rel="next", <...>; rel="last"`.
/// `None` on the last page (no `next` entry) or a malformed header.
fn parse_link_next(header_value: &str) -> Option<String> {
    for entry in header_value.split(',') {
        let mut parts = entry.split(';').map(str::trim);
        let url_part = parts.next()?;
        let is_next = parts.any(|p| p == r#"rel="next""#);
        if is_next {
            let url = url_part.strip_prefix('<')?.strip_suffix('>')?;
            return Some(url.to_string());
        }
    }
    None
}

/// `started_at`/`completed_at` (RFC3339) → whole seconds, when both parse.
fn check_duration_secs(started_at: Option<&str>, completed_at: Option<&str>) -> Option<i64> {
    let started = chrono::DateTime::parse_from_rfc3339(started_at?).ok()?;
    let completed = chrono::DateTime::parse_from_rfc3339(completed_at?).ok()?;
    Some((completed - started).num_seconds())
}

#[derive(Debug, thiserror::Error)]
pub enum GithubApiError {
    #[error("build http client: {0}")]
    ClientBuild(String),
    #[error("github unreachable at {0}: {1}")]
    Unreachable(String, String),
    #[error("github unauthorized (401)")]
    Unauthorized,
    #[error("github rate-limited (403)")]
    RateLimited,
    #[error("github forbidden (403)")]
    Forbidden,
    #[error("github not found (404)")]
    NotFound,
    #[error("github returned {0}")]
    BadStatus(reqwest::StatusCode),
    #[error("parse github response: {0}")]
    Parse(String),
}

/// Typed `pr_meta_unavailable_reason` on the wire (V76-R1c). Always an
/// object `{code, hint}` so the Room header can show both a stable enum
/// and a sentence that names the fix.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrMetaUnavailable {
    pub code: PrMetaUnavailableCode,
    pub hint: String,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PrMetaUnavailableCode {
    NoCredentials,
    NotFound,
    Forbidden,
    RateLimited,
    Network,
}

impl PrMetaUnavailable {
    pub fn no_credentials() -> Self {
        Self {
            code: PrMetaUnavailableCode::NoCredentials,
            hint: "no GitHub credentials: set [github] token_file (mode 0600), \
                   export KB_CODE_GITHUB_TOKEN, or pass --gh-token-from-cli on \
                   `kb-code review start-pr` (loopback-only)"
                .to_string(),
        }
    }
    pub fn not_found(hint: impl Into<String>) -> Self {
        Self {
            code: PrMetaUnavailableCode::NotFound,
            hint: hint.into(),
        }
    }
    pub fn forbidden() -> Self {
        Self {
            code: PrMetaUnavailableCode::Forbidden,
            hint: "GitHub returned 403 forbidden (the token may lack repo scope)".to_string(),
        }
    }
    pub fn rate_limited() -> Self {
        Self {
            code: PrMetaUnavailableCode::RateLimited,
            hint: "GitHub rate-limited this token (X-RateLimit-Remaining is 0); wait and retry"
                .to_string(),
        }
    }
    pub fn network(hint: impl Into<String>) -> Self {
        Self {
            code: PrMetaUnavailableCode::Network,
            hint: hint.into(),
        }
    }
}

impl GithubApiError {
    /// Fold a GitHub API failure into the typed Room-header reason.
    /// A 404 without credentials is `no-credentials` (private repos 404
    /// rather than 401 so as not to leak existence); a 404 with credentials
    /// is `not-found`.
    pub fn to_pr_meta_unavailable(&self, had_credentials: bool) -> PrMetaUnavailable {
        match self {
            GithubApiError::Unauthorized => PrMetaUnavailable::no_credentials(),
            GithubApiError::RateLimited => PrMetaUnavailable::rate_limited(),
            GithubApiError::Forbidden => PrMetaUnavailable::forbidden(),
            GithubApiError::NotFound if !had_credentials => PrMetaUnavailable::no_credentials(),
            GithubApiError::NotFound => PrMetaUnavailable::not_found(
                "GitHub returned 404: no such pull request (or the token cannot see it)",
            ),
            GithubApiError::Unreachable(url, e) => {
                PrMetaUnavailable::network(format!("github unreachable at {url}: {e}"))
            }
            GithubApiError::ClientBuild(e) => {
                PrMetaUnavailable::network(format!("build http client: {e}"))
            }
            GithubApiError::Parse(e) => {
                PrMetaUnavailable::network(format!("parse github response: {e}"))
            }
            GithubApiError::BadStatus(s) => {
                PrMetaUnavailable::network(format!("github returned {s}"))
            }
        }
    }
}

/// Replace a secret with a constant token so a dry-run / Debug / log line
/// can never contain the credential. The input is unused on purpose.
pub fn redact_secret(_secret: &str) -> &'static str {
    "[redacted]"
}

/// Rung 1 of the credential ladder: the owner-only token file, read at
/// request time via the ONE token-file reader (`GithubSection::bearer_token`,
/// which enforces 0600/0400 and degrades to `None` so the next rung can run).
fn token_from_file(cfg: &GithubSection) -> Option<String> {
    cfg.bearer_token()
}

/// Is the api slot BOUND to a gh account (D12)?
///
/// [`Unbound`](Self::Unbound) is the pre-store posture: the ambient rungs
/// answer, in order. [`Bound`](Self::Bound) means a review store has pinned
/// `gh_user` or recorded a `cred_account`; see the module doc.
///
/// There is deliberately NO `Default`: the permissive variant must never be
/// what a forgotten value, a `.unwrap_or_default()` or a `#[derive(Default)]`
/// on a containing struct silently resolves to. Every site names its
/// binding, and a failure to determine it is [`Bound`](Self::Bound) with a
/// warning (fail closed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiBinding {
    Unbound,
    Bound,
}

/// Credential ladder: `token_file` (0600) > env `KB_CODE_GITHUB_TOKEN` >
/// CLI-supplied token > none. Pure in the env/cli arguments so tests do
/// not have to mutate process environment.
///
/// RS-U2: this is the review store's API slot. The CLI-supplied rung
/// (`--gh-token-from-cli` → `CreateReviewPrBody.gh_token`) is the
/// CALLER-SUPPLIED api credential
/// (`review_store::cred::ApiCredentialSource::CallerSupplied`) and stays
/// exactly as it is; the daemon's own `gh-cli` read
/// (`review_store::cred::ApiCredential::from_gh_cli`) is the store's rung.
/// Neither ever fills the store's FETCH slot.
pub fn resolve_github_token(
    cfg: &GithubSection,
    env_token: Option<&str>,
    cli_token: Option<&str>,
) -> Option<String> {
    resolve_github_token_with(cfg, env_token, None, cli_token, ApiBinding::Unbound)
}

/// The api slot's ladder under the store's account pin (README §8, D12):
/// `gh-cli` (the pinned/recorded account) first, and — unlike the unbound
/// ladder — the ambient rungs (`token_file`, `KB_CODE_GITHUB_TOKEN`) are
/// not consulted at all, exactly as the fetch ladder refuses to fall
/// through to `token_file`/anonymous/`inherit` once the store is bound.
/// `gh_cli_token` is `None` when the caller could not produce it; the
/// failure itself is a warning on the review envelope, never a silent
/// substitution of somebody else's token.
pub fn resolve_github_token_with(
    cfg: &GithubSection,
    env_token: Option<&str>,
    gh_cli_token: Option<&str>,
    cli_token: Option<&str>,
    binding: ApiBinding,
) -> Option<String> {
    if binding == ApiBinding::Bound {
        for t in [gh_cli_token, cli_token].into_iter().flatten() {
            let t = t.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
        return None;
    }
    if let Some(t) = token_from_file(cfg) {
        return Some(t);
    }
    for t in [env_token, gh_cli_token, cli_token].into_iter().flatten() {
        let t = t.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    None
}

/// The CLI `--gh-token-from-cli` body field is loopback-only. Off loopback
/// it is refused by name (even if the route later graduates off the
/// loopback-only sub-router).
pub fn admit_cli_github_token(
    is_loopback: bool,
    token: Option<&str>,
) -> std::result::Result<Option<String>, String> {
    match token.map(str::trim).filter(|s| !s.is_empty()) {
        Some(_) if !is_loopback => Err(
            "`gh_token` is loopback-only (the CLI --gh-token-from-cli path); refused off loopback"
                .to_string(),
        ),
        Some(t) => Ok(Some(t.to_string())),
        None => Ok(None),
    }
}

pub type ApiResult<T> = std::result::Result<T, GithubApiError>;

/// Per-boot GitHub REST API handle (`AppState::github`) — see the module
/// doc. The pooled HTTP client is built once; the bearer token is resolved
/// at request time (never stored, never logged). Unlike
/// `join::kb_client::KbClient` there is no cached snapshot to own here.
pub struct GithubClient {
    cfg: GithubSection,
    /// Set only by [`Self::with_cli_token`] for a single `start-pr` call.
    cli_token: Option<String>,
    /// RS-U6 — the daemon's own `gh-cli` api credential, set only by
    /// [`Self::with_api_credential`] for one request.
    api_cred: Option<crate::review_store::ApiCredential>,
    /// D12: whether the store this request belongs to is BOUND to a gh
    /// account. A bound client resolves the store's own rung first and
    /// never the ambient ones — see the module doc.
    api_binding: ApiBinding,
    /// Test-only override of the `KB_CODE_GITHUB_TOKEN` read, so a test is
    /// hermetic whatever the runner's environment holds.
    #[cfg(test)]
    env_override: Option<Option<String>>,
    client: std::result::Result<reqwest::Client, String>,
}

/// A clone shares the pooled HTTP client and carries the SAME credential
/// state (cli token, api credential, D12 binding) — it is a handle, not a
/// reset.
impl Clone for GithubClient {
    fn clone(&self) -> Self {
        self.with_cli_token(self.cli_token.clone())
    }
}

impl std::fmt::Debug for GithubClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GithubClient")
            .field("api_base", &self.cfg.api_base)
            .field("token_file", &self.cfg.token_file)
            .field(
                "cli_token",
                &self.cli_token.as_ref().map(|_| redact_secret("x")),
            )
            .field(
                "api_cred",
                &self.api_cred.as_ref().map(|c| c.source().clone()),
            )
            .field("api_binding", &self.api_binding)
            .finish()
    }
}

impl GithubClient {
    /// [`is_forge_web_url`] for the configured `[github] api_base`.
    pub(crate) fn is_web_url(&self, url: &str) -> bool {
        is_forge_web_url(&self.cfg.api_base, url)
    }

    pub fn new(cfg: &GithubSection) -> Self {
        let client = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .user_agent("kb-code-server")
            .build()
            .map_err(|e| e.to_string());
        Self {
            cfg: cfg.clone(),
            cli_token: None,
            api_cred: None,
            api_binding: ApiBinding::Unbound,
            #[cfg(test)]
            env_override: None,
            client,
        }
    }

    /// Overlay a loopback-only CLI token for one call. The file and env
    /// rungs still win if they resolve — unless the store is bound, where
    /// they are not rungs at all.
    pub fn with_cli_token(&self, token: Option<String>) -> Self {
        Self {
            cfg: self.cfg.clone(),
            cli_token: token,
            api_cred: self.api_cred.clone(),
            api_binding: self.api_binding,
            #[cfg(test)]
            env_override: self.env_override.clone(),
            client: self.client.clone(),
        }
    }

    /// RS-U6 — overlay the daemon's own `gh-cli` api credential (README
    /// §8) for one request, and record whether the store is BOUND to an
    /// account (D12): bound resolves the store's rung first and drops the
    /// ambient rungs, unbound keeps the whole ladder.
    pub fn with_api_credential(
        &self,
        cred: Option<crate::review_store::ApiCredential>,
        binding: ApiBinding,
    ) -> Self {
        Self {
            cfg: self.cfg.clone(),
            cli_token: self.cli_token.clone(),
            api_cred: cred,
            api_binding: binding,
            #[cfg(test)]
            env_override: self.env_override.clone(),
            client: self.client.clone(),
        }
    }

    fn env_token(&self) -> Option<String> {
        #[cfg(test)]
        if let Some(o) = &self.env_override {
            return o.clone();
        }
        std::env::var(GITHUB_TOKEN_ENV).ok()
    }

    /// Test-only: pin what `KB_CODE_GITHUB_TOKEN` reads as for this client
    /// (and every client derived from it), whatever the environment holds.
    #[cfg(test)]
    pub(crate) fn with_env_token_for_test(&self, token: Option<&str>) -> Self {
        let mut c = self.with_cli_token(self.cli_token.clone());
        c.env_override = Some(token.map(str::to_string));
        c
    }

    /// Is a file or env token configured (the rungs above `gh-cli` for an
    /// UNBOUND store)? Never consulted for a bound one.
    pub fn has_ambient_token(&self) -> bool {
        let env = self.env_token();
        resolve_github_token_with(&self.cfg, env.as_deref(), None, None, self.api_binding).is_some()
    }

    /// Request-time credential resolution (unbound: file > env > gh-cli >
    /// cli; bound: the store's gh-cli, then the caller's token — see the
    /// module doc).
    pub fn resolve_token(&self) -> Option<String> {
        let env = self.env_token();
        resolve_github_token_with(
            &self.cfg,
            env.as_deref(),
            self.api_cred.as_ref().map(|c| c.bearer_token()),
            self.cli_token.as_deref(),
            self.api_binding,
        )
    }

    pub fn has_credentials(&self) -> bool {
        self.resolve_token().is_some()
    }

    fn client(&self) -> ApiResult<&reqwest::Client> {
        self.client
            .as_ref()
            .map_err(|e| GithubApiError::ClientBuild(e.clone()))
    }

    fn get(&self, client: &reqwest::Client, path: &str) -> reqwest::RequestBuilder {
        self.get_url(
            client,
            &format!("{}{}", self.cfg.api_base.trim_end_matches('/'), path),
        )
    }

    /// Same header/auth application as [`Self::get`], but over an ALREADY
    /// absolute URL — V70-A3X's [`Self::fetch_paginated`] needs this: a
    /// GitHub `Link: rel="next"` target is a full URL (including whatever
    /// `page`/`per_page` params GitHub itself chose), never a path to
    /// re-prefix with `api_base`.
    fn get_url(&self, client: &reqwest::Client, url: &str) -> reqwest::RequestBuilder {
        let rb = client
            .get(url)
            .header("Accept", "application/vnd.github+json");
        match self.resolve_token() {
            Some(t) => rb.bearer_auth(t),
            None => rb,
        }
    }

    fn classify_status(resp: &reqwest::Response) -> ApiResult<()> {
        let status = resp.status();
        if status.is_success() {
            return Ok(());
        }
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(GithubApiError::Unauthorized);
        }
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(GithubApiError::NotFound);
        }
        if status == reqwest::StatusCode::FORBIDDEN {
            let remaining = resp
                .headers()
                .get("x-ratelimit-remaining")
                .and_then(|v| v.to_str().ok());
            if remaining == Some("0") {
                return Err(GithubApiError::RateLimited);
            }
            return Err(GithubApiError::Forbidden);
        }
        Err(GithubApiError::BadStatus(status))
    }

    /// GET `first_path` (relative, `api_base`-prefixed) and follow its
    /// `Link: rel="next"` response header (RFC 8288 — GitHub's own
    /// pagination convention) across subsequent ABSOLUTE-URL pages,
    /// accumulating JSON-array items until EITHER a page has no `next` link
    /// OR `budget` items have been collected — whichever comes first.
    /// Returns `(items, truncated)`: `items` is capped at `budget`;
    /// `truncated` is `true` iff more existed beyond it (a `next` link went
    /// unfollowed, or the very last page alone pushed past `budget`) — the
    /// honest signal a single-page, no-follow fetch (this fn's predecessor)
    /// could structurally never set once the caller's cap and GitHub's own
    /// `per_page` happened to be equal.
    ///
    /// `budget == 0` short-circuits with NO network call — a caller
    /// splitting one combined budget across multiple sources (`list_pull_
    /// comments`'s review+issue split) hits this once the first source
    /// alone already exhausted it.
    async fn fetch_paginated<T: serde::de::DeserializeOwned>(
        &self,
        client: &reqwest::Client,
        first_path: &str,
        budget: usize,
    ) -> ApiResult<(Vec<T>, bool)> {
        if budget == 0 {
            return Ok((Vec::new(), false));
        }
        let mut items: Vec<T> = Vec::new();
        let mut next_url = Some(format!(
            "{}{}",
            self.cfg.api_base.trim_end_matches('/'),
            first_path
        ));
        let mut truncated = false;
        while let Some(url) = next_url.take() {
            let resp = self
                .get_url(client, &url)
                .send()
                .await
                .map_err(|e| GithubApiError::Unreachable(url.clone(), e.to_string()))?;
            Self::classify_status(&resp)?;
            let link_next = resp
                .headers()
                .get(reqwest::header::LINK)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_link_next);
            let page: Vec<T> = resp
                .json()
                .await
                .map_err(|e| GithubApiError::Parse(e.to_string()))?;
            items.extend(page);
            if items.len() >= budget {
                truncated = items.len() > budget || link_next.is_some();
                items.truncate(budget);
                break;
            }
            next_url = link_next;
        }
        Ok((items, truncated))
    }

    /// `GET {api_base}/repos/{owner}/{repo}/pulls?state=open` — every open
    /// PR, mapped into [`PrOut`]. 403 is reported distinctly
    /// ([`GithubApiError::RateLimited`]) since that's the near-exclusive
    /// real-world cause for an otherwise-valid, existing repo (GitHub's
    /// documented behaviour for both real rate-limiting AND, confusingly,
    /// some permission failures — either way "back off, try later" is the
    /// honest framing for a caller).
    pub async fn list_pulls(&self, owner: &str, repo: &str) -> ApiResult<Vec<PrOut>> {
        let client = self.client()?;
        let path = format!("/repos/{owner}/{repo}/pulls?state=open&per_page=100");
        let url = format!("{}{}", self.cfg.api_base.trim_end_matches('/'), path);
        let resp = self
            .get(client, &path)
            .send()
            .await
            .map_err(|e| GithubApiError::Unreachable(url, e.to_string()))?;
        Self::classify_status(&resp)?;
        let body: Vec<GhPull> = resp
            .json()
            .await
            .map_err(|e| GithubApiError::Parse(e.to_string()))?;
        Ok(body
            .into_iter()
            .map(|p| PrOut {
                number: p.number,
                title: p.title,
                author: p.user.map(|u| u.login).unwrap_or_default(),
                head_ref: p.head.r,
                base_ref: p.base.r,
                updated_at: p.updated_at,
                draft: p.draft,
            })
            .collect())
    }

    /// `GET {api_base}/repos/{owner}/{repo}/pulls/{n}/comments` (inline
    /// review comments) + `GET .../issues/{n}/comments` (general PR
    /// discussion) merged into one list — review comments first, then
    /// issue comments; `path`'s presence is what distinguishes them on the
    /// wire (`PrCommentOut::path`), per the phase brief.
    ///
    /// V70-A3X: both sources now follow `Link: rel="next"` (via
    /// [`Self::fetch_paginated`]) rather than trusting a single
    /// `per_page=100` page, sharing ONE combined [`MAX_COMMENTS`] budget —
    /// review comments draw from it first, and whatever remains (possibly
    /// zero) is issue comments' budget. Returns `(comments, truncated)`:
    /// `truncated` is `true` iff EITHER source had more beyond its share of
    /// the budget — an honest signal the old single-page fetch could
    /// structurally never set (its two `per_page=100` pages summed to
    /// exactly `MAX_COMMENTS`, so "more than the cap" could never be
    /// observed even on a PR with hundreds of comments).
    pub async fn list_pull_comments(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
    ) -> ApiResult<(Vec<PrCommentOut>, bool)> {
        let client = self.client()?;

        let review_path = format!("/repos/{owner}/{repo}/pulls/{number}/comments?per_page=100");
        let (review, review_truncated): (Vec<GhReviewComment>, bool) = self
            .fetch_paginated(client, &review_path, MAX_COMMENTS)
            .await?;

        let remaining_budget = MAX_COMMENTS.saturating_sub(review.len());
        let issue_path = format!("/repos/{owner}/{repo}/issues/{number}/comments?per_page=100");
        let (issue, issue_truncated): (Vec<GhIssueComment>, bool) = self
            .fetch_paginated(client, &issue_path, remaining_budget)
            .await?;

        let truncated = review_truncated || issue_truncated;
        let mut out = Vec::with_capacity(review.len() + issue.len());
        for c in review {
            out.push(PrCommentOut {
                id: c.id,
                author: c.user.map(|u| u.login).unwrap_or_default(),
                body: c.body,
                path: c.path,
                line: c.line.or(c.original_line),
                original_line: c.original_line,
                side: c.side,
                diff_hunk: c.diff_hunk,
                created_at: c.created_at,
                in_reply_to: c.in_reply_to_id,
                html_url: c.html_url,
            });
        }
        for c in issue {
            out.push(PrCommentOut {
                id: c.id,
                author: c.user.map(|u| u.login).unwrap_or_default(),
                body: c.body,
                path: None,
                line: None,
                original_line: None,
                side: None,
                diff_hunk: None,
                created_at: c.created_at,
                in_reply_to: None,
                html_url: c.html_url,
            });
        }
        Ok((out, truncated))
    }

    /// `GET {api_base}/repos/{owner}/{repo}/pulls/{n}` (PRR-R2, design doc
    /// §2 row 2) — one PR's full detail, mapped into [`PrDetailOut`]. Unlike
    /// [`Self::list_pulls`] (`state=open`-only), this works for a PR in any
    /// state (open/closed/merged) — GitHub's single-PR endpoint always
    /// answers regardless. Same rate-limit/bad-status/parse degrade shape
    /// as every other method here.
    pub async fn get_pull(&self, owner: &str, repo: &str, number: u64) -> ApiResult<PrDetailOut> {
        let client = self.client()?;
        let path = format!("/repos/{owner}/{repo}/pulls/{number}");
        let url = format!("{}{}", self.cfg.api_base.trim_end_matches('/'), path);
        let resp = self
            .get(client, &path)
            .send()
            .await
            .map_err(|e| GithubApiError::Unreachable(url, e.to_string()))?;
        Self::classify_status(&resp)?;
        let p: GhPullDetail = resp
            .json()
            .await
            .map_err(|e| GithubApiError::Parse(e.to_string()))?;
        Ok(PrDetailOut {
            number: p.number,
            title: p.title,
            author: p.user.map(|u| u.login).unwrap_or_default(),
            head_ref: p.head.r,
            head_sha: p.head.sha,
            base_ref: p.base.r,
            updated_at: p.updated_at,
            draft: p.draft,
            state: p.state,
            merged: p.merged,
            labels: p.labels.into_iter().map(|l| l.name).collect(),
            merge_state_status: p.mergeable_state,
            body: p.body,
        })
    }

    /// `GET {api_base}/repos/{owner}/{repo}/commits/{sha}/check-runs` (PRR-R2,
    /// design doc §2 row 3) — every check-run reported against `sha`, mapped
    /// into [`CheckRunOut`] via [`normalize_check_status`]. Caps at
    /// [`MAX_CHECKS`] (the caller truncates; this method returns whatever
    /// GitHub's first page reports — same "one bounded page, not a paginated
    /// surface" convention as [`Self::list_pulls`]/[`Self::
    /// list_pull_comments`]).
    pub async fn list_checks(
        &self,
        owner: &str,
        repo: &str,
        sha: &str,
    ) -> ApiResult<Vec<CheckRunOut>> {
        let client = self.client()?;
        let path = format!("/repos/{owner}/{repo}/commits/{sha}/check-runs?per_page=100");
        let url = format!("{}{}", self.cfg.api_base.trim_end_matches('/'), path);
        let resp = self
            .get(client, &path)
            .send()
            .await
            .map_err(|e| GithubApiError::Unreachable(url, e.to_string()))?;
        Self::classify_status(&resp)?;
        let body: GhCheckRunsResponse = resp
            .json()
            .await
            .map_err(|e| GithubApiError::Parse(e.to_string()))?;
        Ok(body
            .check_runs
            .into_iter()
            .map(|c| {
                let status = normalize_check_status(&c.status, c.conclusion.as_deref());
                let note = if c.status == "completed" {
                    c.conclusion.clone()
                } else {
                    Some(c.status.clone())
                };
                let duration =
                    check_duration_secs(c.started_at.as_deref(), c.completed_at.as_deref());
                CheckRunOut {
                    name: c.name,
                    status: status.to_string(),
                    note,
                    duration,
                }
            })
            .collect())
    }

    /// `GET {api_base}/repos/{owner}/{repo}/pulls/{n}/reviews` +
    /// `GET .../pulls/{n}/requested_reviewers` (PRR addendum-2 §A) —
    /// per-reviewer LATEST state + pending review requests + a locally
    /// computed [`PrReviewsOut::review_decision`] approximation (see that
    /// field's own doc for why it is honestly NOT GitHub's authoritative
    /// `reviewDecision`). Raw reads only — the `/github-threads`
    /// composition route that anchors these into the diff is a LATER unit.
    /// Caps submissions at [`MAX_REVIEW_SUBMISSIONS`] BEFORE folding to
    /// latest-per-reviewer (so a very actively re-reviewed PR degrades by
    /// dropping its OLDEST submissions, never silently dropping a reviewer
    /// entirely — folding first then capping could drop a reviewer whose
    /// only submission was early).
    pub async fn list_reviews(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
    ) -> ApiResult<PrReviewsOut> {
        let client = self.client()?;

        let reviews_path = format!("/repos/{owner}/{repo}/pulls/{number}/reviews?per_page=100");
        let reviews_url = format!(
            "{}{}",
            self.cfg.api_base.trim_end_matches('/'),
            reviews_path
        );
        let reviews_resp = self
            .get(client, &reviews_path)
            .send()
            .await
            .map_err(|e| GithubApiError::Unreachable(reviews_url, e.to_string()))?;
        Self::classify_status(&reviews_resp)?;
        let mut raw: Vec<GhReview> = reviews_resp
            .json()
            .await
            .map_err(|e| GithubApiError::Parse(e.to_string()))?;
        raw.truncate(MAX_REVIEW_SUBMISSIONS);

        // Fold to latest-per-reviewer. GitHub returns reviews in
        // submission order (oldest first); the LAST occurrence per login
        // in that order is the latest state — a plain overwrite-on-iterate
        // into an order-preserving map gets this right without a separate
        // sort-by-timestamp (timestamps can tie or be absent for a
        // synthetic/dismissed entry).
        let mut latest: Vec<ReviewerStateOut> = Vec::new();
        let mut index_of: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        for r in raw {
            let login = r.user.map(|u| u.login).unwrap_or_default();
            let row = ReviewerStateOut {
                reviewer: login.clone(),
                state: r.state,
                submitted_at: r.submitted_at,
            };
            if let Some(&i) = index_of.get(&login) {
                latest[i] = row;
            } else {
                index_of.insert(login, latest.len());
                latest.push(row);
            }
        }

        let requested_path = format!("/repos/{owner}/{repo}/pulls/{number}/requested_reviewers");
        let requested_url = format!(
            "{}{}",
            self.cfg.api_base.trim_end_matches('/'),
            requested_path
        );
        let requested_resp = self
            .get(client, &requested_path)
            .send()
            .await
            .map_err(|e| GithubApiError::Unreachable(requested_url, e.to_string()))?;
        Self::classify_status(&requested_resp)?;
        let requested: GhRequestedReviewers = requested_resp
            .json()
            .await
            .map_err(|e| GithubApiError::Parse(e.to_string()))?;

        let review_decision = if latest.iter().any(|r| r.state == "CHANGES_REQUESTED") {
            Some("CHANGES_REQUESTED".to_string())
        } else if latest.iter().any(|r| r.state == "APPROVED") {
            Some("APPROVED".to_string())
        } else {
            None
        };

        Ok(PrReviewsOut {
            reviewers: latest,
            requested_reviewers: requested.users.into_iter().map(|u| u.login).collect(),
            review_decision,
        })
    }
}

// ── RS-U10b (review sync/status) — begin ──

/// RS-U10b — the PR facts `kb-code review sync` / `review status` compare a
/// review against: GitHub's own state, target, head and file count. NOT
/// ts-exported (it rides the sync/status `serde_json` envelopes, whose
/// shapes are documented in `crate::review_sync`), so adding it changes no
/// generated binding. `changed_files` is `None` on a LIST answer (GitHub
/// only computes it on the single-PR endpoint).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PrSyncOut {
    pub number: u64,
    pub title: String,
    /// `open` | `closed` (GitHub's own field; merged PRs are `closed` +
    /// `merged: true`).
    pub state: String,
    pub merged: bool,
    pub merged_at: Option<String>,
    pub head_sha: String,
    pub head_ref: String,
    pub base_ref: String,
    pub changed_files: Option<u64>,
    /// RS-U10b review fix — GitHub's `updated_at` (RFC 3339): the closed
    /// listing is sorted by it, and a merge inside a `--merged-since`
    /// window always updates it, so paging stops once it falls behind.
    pub updated_at: Option<String>,
}

/// `GET /repos/{o}/{r}/pulls/{n}` AND each element of the list endpoint,
/// read for [`PrSyncOut`]. Every field beyond the identity is defaulted so
/// the one struct serves both endpoints (the list omits `merged` and
/// `changed_files`; `merged_at` is on both).
#[derive(Debug, Deserialize)]
struct GhPullSync {
    number: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    merged: Option<bool>,
    #[serde(default)]
    merged_at: Option<String>,
    head: GhPullDetailHead,
    base: GhRef,
    #[serde(default)]
    changed_files: Option<u64>,
    #[serde(default)]
    updated_at: Option<String>,
}

impl From<GhPullSync> for PrSyncOut {
    fn from(p: GhPullSync) -> Self {
        // The list endpoint carries no `merged` flag: `merged_at` set IS
        // the merge on that shape.
        let merged = p.merged.unwrap_or(p.merged_at.is_some());
        Self {
            number: p.number,
            title: p.title,
            state: p.state,
            merged,
            merged_at: p.merged_at,
            head_sha: p.head.sha,
            head_ref: p.head.r,
            base_ref: p.base.r,
            changed_files: p.changed_files,
            updated_at: p.updated_at,
        }
    }
}

/// How many PRs one `review sync --open` listing reads at most (per state).
pub const MAX_SYNC_PULLS: usize = 300;

impl GithubClient {
    /// RS-U10b — `GET {api_base}/repos/{owner}/{repo}/pulls/{n}` as
    /// [`PrSyncOut`] (incl. `changed_files`, `merged_at`). Same
    /// degrade/refusal classification as [`Self::get_pull`].
    pub async fn get_pull_sync(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
    ) -> ApiResult<PrSyncOut> {
        let client = self.client()?;
        let path = format!("/repos/{owner}/{repo}/pulls/{number}");
        let url = format!("{}{}", self.cfg.api_base.trim_end_matches('/'), path);
        let resp = self
            .get(client, &path)
            .send()
            .await
            .map_err(|e| GithubApiError::Unreachable(url, e.to_string()))?;
        Self::classify_status(&resp)?;
        let p: GhPullSync = resp
            .json()
            .await
            .map_err(|e| GithubApiError::Parse(e.to_string()))?;
        Ok(p.into())
    }

    /// RS-U10b — the OPEN PR list for `review sync --open`. Follows
    /// `Link: rel="next"` up to [`MAX_SYNC_PULLS`]; `truncated` says more
    /// open PRs existed than one sync reads.
    pub async fn list_open_pulls_sync(
        &self,
        owner: &str,
        repo: &str,
    ) -> ApiResult<(Vec<PrSyncOut>, bool)> {
        let client = self.client()?;
        let path = format!("/repos/{owner}/{repo}/pulls?state=open&per_page=100");
        let (rows, truncated): (Vec<GhPullSync>, bool) =
            self.fetch_paginated(client, &path, MAX_SYNC_PULLS).await?;
        Ok((rows.into_iter().map(PrSyncOut::from).collect(), truncated))
    }

    /// RS-U10b — the CLOSED PRs updated at or after `since` (unix seconds),
    /// most recently updated first, for `review sync --open --merged-since`.
    /// Pages stop as soon as a page reaches a PR updated BEFORE the window
    /// (a merge inside the window always bumps `updated_at`, so nothing
    /// older can qualify). `truncated` = the [`MAX_SYNC_PULLS`] cap cut the
    /// listing while still INSIDE the window.
    pub async fn list_closed_pulls_since(
        &self,
        owner: &str,
        repo: &str,
        since: i64,
    ) -> ApiResult<(Vec<PrSyncOut>, bool)> {
        let client = self.client()?;
        let mut next_url = Some(format!(
            "{}/repos/{owner}/{repo}/pulls?state=closed&sort=updated&direction=desc&per_page=100",
            self.cfg.api_base.trim_end_matches('/')
        ));
        let mut out: Vec<PrSyncOut> = Vec::new();
        while let Some(url) = next_url.take() {
            let resp = self
                .get_url(client, &url)
                .send()
                .await
                .map_err(|e| GithubApiError::Unreachable(url.clone(), e.to_string()))?;
            Self::classify_status(&resp)?;
            let link_next = resp
                .headers()
                .get(reqwest::header::LINK)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_link_next);
            let page: Vec<GhPullSync> = resp
                .json()
                .await
                .map_err(|e| GithubApiError::Parse(e.to_string()))?;
            let mut left_window = false;
            for p in page {
                let p = PrSyncOut::from(p);
                if !updated_within(p.updated_at.as_deref(), since) {
                    left_window = true;
                    break;
                }
                if out.len() >= MAX_SYNC_PULLS {
                    return Ok((out, true));
                }
                out.push(p);
            }
            if left_window {
                break;
            }
            next_url = link_next;
        }
        Ok((out, false))
    }
}

/// Is an RFC 3339 `updated_at` at or after `since`? An unparseable or
/// missing stamp counts as inside (never silently skip a PR). Pure.
pub fn updated_within(updated_at: Option<&str>, since: i64) -> bool {
    match updated_at.map(chrono::DateTime::parse_from_rfc3339) {
        Some(Ok(d)) => d.timestamp() >= since,
        _ => true,
    }
}

// ── RS-U10b — end ──

#[cfg(test)]
mod tests {
    use super::*;

    // --- parse_github_origin: https / ssh / non-github --------------------

    #[test]
    fn parses_https_with_dot_git_suffix() {
        let r = parse_github_origin("https://github.com/octocat/hello-world.git").unwrap();
        assert_eq!(r.owner, "octocat");
        assert_eq!(r.name, "hello-world");
    }

    #[test]
    fn parses_https_without_dot_git_suffix() {
        let r = parse_github_origin("https://github.com/octocat/hello-world").unwrap();
        assert_eq!(r.owner, "octocat");
        assert_eq!(r.name, "hello-world");
    }

    #[test]
    fn parses_https_with_a_trailing_slash() {
        let r = parse_github_origin("https://github.com/octocat/hello-world/").unwrap();
        assert_eq!(r.owner, "octocat");
        assert_eq!(r.name, "hello-world");
    }

    #[test]
    fn parses_scp_like_ssh_form() {
        let r = parse_github_origin("git@github.com:octocat/hello-world.git").unwrap();
        assert_eq!(r.owner, "octocat");
        assert_eq!(r.name, "hello-world");
    }

    #[test]
    fn parses_ssh_url_form() {
        let r = parse_github_origin("ssh://git@github.com/octocat/hello-world.git").unwrap();
        assert_eq!(r.owner, "octocat");
        assert_eq!(r.name, "hello-world");
    }

    #[test]
    fn rejects_a_non_github_https_origin() {
        assert!(parse_github_origin("https://gitlab.com/octocat/hello-world.git").is_none());
    }

    #[test]
    fn rejects_a_non_github_ssh_origin() {
        assert!(parse_github_origin("git@gitlab.com:octocat/hello-world.git").is_none());
    }

    #[test]
    fn rejects_a_bare_local_path() {
        assert!(parse_github_origin("/home/user/some/repo").is_none());
        assert!(parse_github_origin("../relative/repo.git").is_none());
    }

    #[test]
    fn rejects_a_url_missing_the_repo_name() {
        assert!(parse_github_origin("https://github.com/octocat").is_none());
        assert!(parse_github_origin("https://github.com/").is_none());
    }

    // --- github_repo: real git subprocess -----------------------------------

    fn git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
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

    fn init_repo() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        git(tmp.path(), &["init", "-q", "-b", "main"]);
        tmp
    }

    #[test]
    fn github_repo_resolves_a_configured_github_origin() {
        let tmp = init_repo();
        git(
            tmp.path(),
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/octocat/hello-world.git",
            ],
        );
        let r = github_repo(tmp.path()).unwrap();
        assert_eq!(r.owner, "octocat");
        assert_eq!(r.name, "hello-world");
    }

    #[test]
    fn github_repo_errors_cleanly_with_no_origin_configured() {
        let tmp = init_repo();
        let err = github_repo(tmp.path()).unwrap_err();
        assert!(matches!(err, GithubError::NoOrigin(_)), "got: {err:?}");
    }

    #[test]
    fn github_repo_errors_cleanly_for_a_non_github_origin() {
        let tmp = init_repo();
        git(
            tmp.path(),
            &["remote", "add", "origin", "https://gitlab.com/a/b.git"],
        );
        let err = github_repo(tmp.path()).unwrap_err();
        assert!(
            matches!(err, GithubError::NotGithubOrigin(_)),
            "got: {err:?}"
        );
    }

    #[test]
    fn a_recorded_link_must_be_an_https_page_of_the_forge() {
        let cloud = GithubSection::DEFAULT_API_BASE;
        let own = "https://git.example.com/api/v3";
        for (api, url) in [
            (
                cloud,
                "https://github.com/acme/widgets/pull/7#discussion_r1",
            ),
            (own, "https://git.example.com/acme/widgets/pull/7"),
            (own, "https://github.com/acme/widgets/pull/7"),
        ] {
            assert!(is_forge_web_url(api, url), "{url}");
        }
        for url in [
            "http://github.com/acme/widgets/pull/7",
            "https://example.com/acme/widgets/pull/7",
            "https://github.com.example.com/x",
            "https://github.com@example.com/x",
            "https://user@github.com/x",
            "https://git.example.com/acme/widgets/pull/7",
            "javascript:alert(1)//github.com",
            "data:text/html,x",
            "//github.com/x",
            "",
        ] {
            assert!(!is_forge_web_url(cloud, url), "{url}");
        }
    }

    // --- fetch_pr_ref: a local bare repo acting as its own "origin" --------

    /// Simulates a GitHub PR by creating `refs/pull/<n>/head` directly in a
    /// bare repo acting as `origin` (real GitHub only ever lets you FETCH
    /// that ref, never push to it directly — this fixture reproduces the
    /// same shape locally without any network dependency).
    #[test]
    fn fetch_pr_ref_creates_the_refs_kbc_namespace_and_resolves_a_sha() {
        let bare_tmp = tempfile::tempdir().unwrap();
        let bare_dir = bare_tmp.path().join("origin.git");
        std::fs::create_dir_all(&bare_dir).unwrap();
        git(&bare_dir, &["init", "-q", "--bare", "-b", "main"]);

        // A working checkout to populate the bare "origin" with a commit
        // and a simulated PR head ref.
        let work_tmp = tempfile::tempdir().unwrap();
        let work_dir = work_tmp.path();
        git(work_dir, &["init", "-q", "-b", "main"]);
        git(work_dir, &["config", "user.email", "test@example.com"]);
        git(work_dir, &["config", "user.name", "Test"]);
        std::fs::write(work_dir.join("a.txt"), "hello\n").unwrap();
        git(work_dir, &["add", "-A"]);
        git(work_dir, &["commit", "-q", "-m", "pr commit"]);
        let pr_sha = String::from_utf8(
            std::process::Command::new("git")
                .arg("-C")
                .arg(work_dir)
                .args(["rev-parse", "HEAD"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_string();
        git(
            work_dir,
            &[
                "push",
                "-q",
                bare_dir.to_str().unwrap(),
                "HEAD:refs/pull/42/head",
            ],
        );

        // The repo under test: `origin` points at the bare fixture.
        let repo_tmp = tempfile::tempdir().unwrap();
        let repo_dir = repo_tmp.path();
        git(repo_dir, &["init", "-q", "-b", "main"]);
        git(repo_dir, &["config", "user.email", "test@example.com"]);
        git(repo_dir, &["config", "user.name", "Test"]);
        std::fs::write(repo_dir.join("base.txt"), "base\n").unwrap();
        git(repo_dir, &["add", "-A"]);
        git(repo_dir, &["commit", "-q", "-m", "base"]);
        git(
            repo_dir,
            &["remote", "add", "origin", bare_dir.to_str().unwrap()],
        );

        let (target_ref, sha) = fetch_pr_ref(repo_dir, 42).unwrap();
        assert_eq!(target_ref, "refs/kbc/pr/42");
        assert_eq!(sha, pr_sha);

        // The ref must actually resolve in the repo's OWN ref-db now.
        let verify = std::process::Command::new("git")
            .arg("-C")
            .arg(repo_dir)
            .args(["rev-parse", "--verify", "refs/kbc/pr/42"])
            .output()
            .unwrap();
        assert!(verify.status.success());
    }

    /// The fetch writes the one ref it names: no tag of a fetched commit, no
    /// remote-tracking ref, no `FETCH_HEAD`.
    #[test]
    fn a_fetch_into_the_clone_writes_only_the_named_ref() {
        let bare = tempfile::tempdir().unwrap();
        git(bare.path(), &["init", "-q", "--bare", "-b", "main"]);
        let work = init_repo();
        git(work.path(), &["config", "user.email", "test@example.com"]);
        git(work.path(), &["config", "user.name", "Test"]);
        std::fs::write(work.path().join("a.txt"), "hello\n").unwrap();
        git(work.path(), &["add", "-A"]);
        git(work.path(), &["commit", "-q", "-m", "pr commit"]);
        git(work.path(), &["tag", "v1"]);
        let bare_url = bare.path().to_str().unwrap();
        git(
            work.path(),
            &[
                "push",
                "-q",
                bare_url,
                "HEAD:refs/pull/42/head",
                "HEAD:refs/heads/main",
                "v1",
            ],
        );

        let clone = init_repo();
        git(clone.path(), &["remote", "add", "origin", bare_url]);
        let refs = || {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(clone.path())
                .args(["for-each-ref", "--format=%(refname)"])
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        fetch_pr_ref(clone.path(), 42).unwrap();
        assert_eq!(refs(), "refs/kbc/pr/42\n");
        assert!(!clone.path().join(".git/FETCH_HEAD").exists());

        // `refs/heads/main` maps to a remote-tracking ref in the clone's own
        // configuration; a fetch that names another destination leaves it be.
        let into = |dst: &str| {
            fetch_origin_ref(
                clone.path(),
                None,
                "refs/heads/main",
                dst,
                WORK_TREE_FETCH_TIMEOUT,
            )
        };
        into("refs/kbc/pr/43").unwrap();
        assert_eq!(refs(), "refs/kbc/pr/42\nrefs/kbc/pr/43\n");

        for dst in [
            "refs/heads/main",
            "refs/tags/v1",
            "refs/remotes/upstream/main",
            "refs/kbc/pr/1:refs/heads/x",
        ] {
            assert!(
                matches!(into(dst), Err(BoundedGitError::Failed { .. })),
                "{dst}"
            );
        }
        assert_eq!(refs(), "refs/kbc/pr/42\nrefs/kbc/pr/43\n");
    }

    /// A remote that accepts the TCP connection and then says nothing — the
    /// shape of a stalled forge. Returns the port and a stop flag.
    fn stalled_remote() -> (u16, std::sync::Arc<std::sync::atomic::AtomicBool>) {
        use std::sync::atomic::{AtomicBool, Ordering};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        std::thread::spawn(move || {
            let mut held = Vec::new();
            while !stop2.load(Ordering::SeqCst) {
                if let Ok((s, _)) = listener.accept() {
                    held.push(s);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        (port, stop)
    }

    /// A6.f3 / M3: `fetch_pr_ref` used to run a bare `Command` with no
    /// deadline, so a stalled remote held the start-pr job (and
    /// `repo_guard`) for hours. Now it fails within the deadline, names the
    /// `timeout` class, and kills the git it started.
    #[test]
    fn fetch_pr_ref_against_a_stalled_remote_fails_within_the_deadline() {
        let (port, stop) = stalled_remote();
        let tmp = init_repo();
        git(
            tmp.path(),
            &[
                "remote",
                "add",
                "origin",
                &format!("git://127.0.0.1:{port}/acme/widget.git"),
            ],
        );
        let t0 = std::time::Instant::now();
        let err = fetch_pr_ref_with(tmp.path(), 7, Duration::from_secs(2)).unwrap_err();
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(
            t0.elapsed() < Duration::from_secs(30),
            "the deadline did not bound the fetch: {:?}",
            t0.elapsed()
        );
        match err {
            GithubError::FetchFailed(m) => {
                assert!(m.contains("timed out") && m.contains("timeout"), "{m}")
            }
            other => panic!("expected a timeout, got {other:?}"),
        }
    }

    #[test]
    fn fetch_pr_ref_reports_a_clean_error_for_an_unknown_pr_number() {
        let tmp = init_repo();
        // No origin at all configured — `git fetch origin` fails cleanly.
        let err = fetch_pr_ref(tmp.path(), 999).unwrap_err();
        assert!(matches!(err, GithubError::FetchFailed(_)), "got: {err:?}");
    }

    // --- GithubClient: mocked GitHub API (never touches the real network) -

    use crate::join::kb_client::test_support::mock_kb_server;
    use axum::routing::get;
    use axum::{Json, Router};

    fn test_cfg(api_base: String) -> GithubSection {
        GithubSection {
            token_file: None,
            api_base,
        }
    }

    #[tokio::test]
    async fn list_pulls_parses_a_mocked_open_pr_list() {
        let router = Router::new().route(
            "/repos/acme/widget/pulls",
            get(|| async {
                Json(serde_json::json!([
                    {
                        "number": 7,
                        "title": "Add feature",
                        "user": {"login": "octocat"},
                        "head": {"ref": "feature-branch"},
                        "base": {"ref": "main"},
                        "updated_at": "2024-01-01T00:00:00Z",
                        "draft": false
                    }
                ]))
            }),
        );
        let (addr, _server) = mock_kb_server(router).await;
        let client = GithubClient::new(&test_cfg(format!("http://{addr}")));
        let prs = client.list_pulls("acme", "widget").await.unwrap();
        assert_eq!(prs.len(), 1);
        assert_eq!(prs[0].number, 7);
        assert_eq!(prs[0].title, "Add feature");
        assert_eq!(prs[0].author, "octocat");
        assert_eq!(prs[0].head_ref, "feature-branch");
        assert_eq!(prs[0].base_ref, "main");
        assert!(!prs[0].draft);
    }

    #[tokio::test]
    async fn list_pulls_reports_forbidden_on_403_without_rate_limit_header() {
        let router = Router::new().route(
            "/repos/acme/widget/pulls",
            get(|| async { axum::http::StatusCode::FORBIDDEN }),
        );
        let (addr, _server) = mock_kb_server(router).await;
        let client = GithubClient::new(&test_cfg(format!("http://{addr}")));
        let err = client.list_pulls("acme", "widget").await.unwrap_err();
        assert!(matches!(err, GithubApiError::Forbidden));
    }

    #[tokio::test]
    async fn list_pulls_unreachable_is_reported_not_panicked() {
        let client = GithubClient::new(&test_cfg("http://127.0.0.1:0".to_string()));
        let err = client.list_pulls("acme", "widget").await.unwrap_err();
        assert!(matches!(err, GithubApiError::Unreachable(_, _)));
    }

    #[tokio::test]
    async fn list_pull_comments_merges_review_and_issue_comments() {
        let router = Router::new()
            .route(
                "/repos/acme/widget/pulls/7/comments",
                get(|| async {
                    Json(serde_json::json!([
                        {
                            "user": {"login": "reviewer"},
                            "body": "nit: rename this",
                            "path": "src/lib.rs",
                            "line": 42,
                            "created_at": "2024-01-01T00:00:00Z",
                            "in_reply_to_id": null
                        }
                    ]))
                }),
            )
            .route(
                "/repos/acme/widget/issues/7/comments",
                get(|| async {
                    Json(serde_json::json!([
                        {
                            "user": {"login": "author"},
                            "body": "thanks for the review!",
                            "created_at": "2024-01-02T00:00:00Z"
                        }
                    ]))
                }),
            );
        let (addr, _server) = mock_kb_server(router).await;
        let client = GithubClient::new(&test_cfg(format!("http://{addr}")));
        let (comments, truncated) = client
            .list_pull_comments("acme", "widget", 7)
            .await
            .unwrap();
        assert_eq!(comments.len(), 2);
        assert!(!truncated);
        assert_eq!(comments[0].path.as_deref(), Some("src/lib.rs"));
        assert_eq!(comments[0].line, Some(42));
        assert_eq!(comments[1].path, None, "an issue comment has no path");
        assert_eq!(comments[1].author, "author");
    }

    #[tokio::test]
    async fn list_pull_comments_follows_link_next_across_pages() {
        // V70-A3X — a single `per_page=100` page used to be the whole
        // story; this pins that a `Link: rel="next"` on page 1 is actually
        // followed, and that the item from page 2 shows up in the merged
        // result. Binds the listener FIRST (not via `mock_kb_server`) so
        // the Link header can bake in the mock's own real address — a
        // GitHub `Link` target is always absolute.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = Router::new()
            .route(
                "/repos/acme/widget/pulls/7/comments",
                get({
                    let next = format!(
                        r#"<http://{addr}/repos/acme/widget/pulls/7/comments2>; rel="next""#
                    );
                    move || {
                        let next = next.clone();
                        async move {
                            (
                                [(axum::http::header::LINK, next)],
                                Json(serde_json::json!([
                                    {
                                        "user": {"login": "reviewer"},
                                        "body": "page 1 comment",
                                        "path": "src/lib.rs",
                                        "line": 1,
                                        "created_at": "2024-01-01T00:00:00Z"
                                    }
                                ])),
                            )
                        }
                    }
                }),
            )
            .route(
                "/repos/acme/widget/pulls/7/comments2",
                get(|| async {
                    Json(serde_json::json!([
                        {
                            "user": {"login": "reviewer"},
                            "body": "page 2 comment",
                            "path": "src/lib.rs",
                            "line": 2,
                            "created_at": "2024-01-01T00:01:00Z"
                        }
                    ]))
                }),
            )
            .route(
                "/repos/acme/widget/issues/7/comments",
                get(|| async { Json(serde_json::json!([])) }),
            );
        let _server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });

        let client = GithubClient::new(&test_cfg(format!("http://{addr}")));
        let (comments, truncated) = client
            .list_pull_comments("acme", "widget", 7)
            .await
            .unwrap();
        assert_eq!(comments.len(), 2, "got {comments:?}");
        assert!(!truncated, "under budget — never actually truncated");
        assert_eq!(comments[0].body, "page 1 comment");
        assert_eq!(comments[1].body, "page 2 comment");
    }

    #[tokio::test]
    async fn fetch_paginated_reports_truncated_when_the_budget_cuts_a_followed_page_short() {
        // V70-A3X — direct unit test of the pagination primitive with a
        // deliberately tiny budget (avoids needing 200+ live items to
        // exercise `MAX_COMMENTS` end-to-end): 2 pages of 2 items each, a
        // budget of 3, must return exactly 3 items AND report `truncated`.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = Router::new()
            .route(
                "/repos/acme/widget/issues/7/comments",
                get({
                    let next =
                        format!(r#"<http://{addr}/repos/acme/widget/issues/7/comments2>; rel="next""#);
                    move || {
                        let next = next.clone();
                        async move {
                            (
                                [(axum::http::header::LINK, next)],
                                Json(serde_json::json!([
                                    {"user": {"login": "a"}, "body": "1", "created_at": "2024-01-01T00:00:00Z"},
                                    {"user": {"login": "a"}, "body": "2", "created_at": "2024-01-01T00:00:01Z"}
                                ])),
                            )
                        }
                    }
                }),
            )
            .route(
                "/repos/acme/widget/issues/7/comments2",
                get(|| async {
                    Json(serde_json::json!([
                        {"user": {"login": "a"}, "body": "3", "created_at": "2024-01-01T00:00:02Z"},
                        {"user": {"login": "a"}, "body": "4", "created_at": "2024-01-01T00:00:03Z"}
                    ]))
                }),
            );
        let _server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });

        let client = GithubClient::new(&test_cfg(format!("http://{addr}")));
        let http = client.client().unwrap();
        let (items, truncated): (Vec<GhIssueComment>, bool) = client
            .fetch_paginated(http, "/repos/acme/widget/issues/7/comments", 3)
            .await
            .unwrap();
        assert_eq!(items.len(), 3, "got {items:?}");
        assert!(truncated, "4 items existed across 2 pages, budget was 3");
        assert_eq!(items[0].body, "1");
        assert_eq!(items[2].body, "3");
    }

    #[test]
    fn parse_link_next_extracts_the_next_url_and_ignores_other_rels() {
        let header = r#"<https://api.github.com/x?page=2>; rel="next", <https://api.github.com/x?page=5>; rel="last""#;
        assert_eq!(
            parse_link_next(header).as_deref(),
            Some("https://api.github.com/x?page=2")
        );
    }

    #[test]
    fn parse_link_next_is_none_on_the_last_page() {
        let header = r#"<https://api.github.com/x?page=1>; rel="prev", <https://api.github.com/x?page=1>; rel="first""#;
        assert_eq!(parse_link_next(header), None);
    }

    // --- origin_url via `git config --get` survives an insteadOf rewrite --

    /// PRR-R2 — the regression this crate's own `origin_url` switch guards:
    /// with an `insteadOf` rule redirecting `origin`'s ACTUAL fetch traffic
    /// to a local bare repo, `git remote get-url origin` would report the
    /// rewritten (local) target, but `github_repo` must still resolve the
    /// CONFIGURED github.com URL — this is the exact fixture shape
    /// `tests/review/review_routes.rs`'s `create_review_pr` happy-path test
    /// depends on.
    #[test]
    fn github_repo_resolves_the_configured_url_even_under_an_insteadof_rewrite() {
        let bare_tmp = tempfile::tempdir().unwrap();
        let bare_dir = bare_tmp.path().join("origin.git");
        std::fs::create_dir_all(&bare_dir).unwrap();
        git(&bare_dir, &["init", "-q", "--bare", "-b", "main"]);

        let repo_tmp = tempfile::tempdir().unwrap();
        let repo_dir = repo_tmp.path();
        git(repo_dir, &["init", "-q", "-b", "main"]);
        git(
            repo_dir,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/acme/widget.git",
            ],
        );
        git(
            repo_dir,
            &[
                "config",
                &format!("url.{}.insteadOf", bare_dir.to_str().unwrap()),
                "https://github.com/acme/widget.git",
            ],
        );

        // Sanity: `remote get-url` really does show the rewritten target
        // (the behaviour this function must NOT rely on).
        let get_url = std::process::Command::new("git")
            .arg("-C")
            .arg(repo_dir)
            .args(["remote", "get-url", "origin"])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&get_url.stdout).trim(),
            bare_dir.to_str().unwrap(),
            "insteadOf must actually be in effect for this test to prove anything"
        );

        let r = github_repo(repo_dir).unwrap();
        assert_eq!(r.owner, "acme");
        assert_eq!(r.name, "widget");
    }

    // --- GithubClient::get_pull ---------------------------------------------

    #[tokio::test]
    async fn get_pull_parses_a_mocked_merged_pr_with_merge_state_status() {
        let router = Router::new().route(
            "/repos/acme/widget/pulls/7",
            get(|| async {
                Json(serde_json::json!({
                    "number": 7,
                    "title": "Add feature",
                    "user": {"login": "octocat"},
                    "head": {"ref": "feature-branch", "sha": "deadbeef"},
                    "base": {"ref": "main"},
                    "updated_at": "2024-01-01T00:00:00Z",
                    "draft": false,
                    "state": "closed",
                    "merged": true,
                    "labels": [{"name": "bug"}, {"name": "priority-1"}],
                    "mergeable_state": "clean"
                }))
            }),
        );
        let (addr, _server) = mock_kb_server(router).await;
        let client = GithubClient::new(&test_cfg(format!("http://{addr}")));
        let pr = client.get_pull("acme", "widget", 7).await.unwrap();
        assert_eq!(pr.number, 7);
        assert_eq!(pr.head_sha, "deadbeef");
        assert_eq!(pr.state, "closed");
        assert!(pr.merged);
        assert_eq!(pr.labels, vec!["bug", "priority-1"]);
        assert_eq!(pr.merge_state_status.as_deref(), Some("clean"));
    }

    #[tokio::test]
    async fn get_pull_works_for_an_open_pr_missing_mergeable_state() {
        let router = Router::new().route(
            "/repos/acme/widget/pulls/8",
            get(|| async {
                Json(serde_json::json!({
                    "number": 8,
                    "title": "WIP",
                    "user": null,
                    "head": {"ref": "wip-branch", "sha": "abc123"},
                    "base": {"ref": "main"},
                    "updated_at": "2024-01-01T00:00:00Z",
                    "draft": true,
                    "state": "open",
                    "merged": false
                }))
            }),
        );
        let (addr, _server) = mock_kb_server(router).await;
        let client = GithubClient::new(&test_cfg(format!("http://{addr}")));
        let pr = client.get_pull("acme", "widget", 8).await.unwrap();
        assert_eq!(pr.author, "", "a null user degrades to an empty author");
        assert!(pr.draft);
        assert!(!pr.merged);
        assert!(pr.labels.is_empty());
        assert_eq!(pr.merge_state_status, None);
    }

    #[tokio::test]
    async fn get_pull_reports_forbidden_on_403_without_rate_limit_header() {
        let router = Router::new().route(
            "/repos/acme/widget/pulls/7",
            get(|| async { axum::http::StatusCode::FORBIDDEN }),
        );
        let (addr, _server) = mock_kb_server(router).await;
        let client = GithubClient::new(&test_cfg(format!("http://{addr}")));
        let err = client.get_pull("acme", "widget", 7).await.unwrap_err();
        assert!(matches!(err, GithubApiError::Forbidden));
    }

    #[tokio::test]
    async fn get_pull_reports_rate_limited_when_remaining_is_zero() {
        let router = Router::new().route(
            "/repos/acme/widget/pulls/7",
            get(|| async {
                (
                    axum::http::StatusCode::FORBIDDEN,
                    [("x-ratelimit-remaining", "0")],
                )
            }),
        );
        let (addr, _server) = mock_kb_server(router).await;
        let client = GithubClient::new(&test_cfg(format!("http://{addr}")));
        let err = client.get_pull("acme", "widget", 7).await.unwrap_err();
        assert!(matches!(err, GithubApiError::RateLimited));
    }

    // --- GithubClient::list_checks -------------------------------------------

    #[tokio::test]
    async fn list_checks_normalizes_status_and_computes_duration() {
        let router = Router::new().route(
            "/repos/acme/widget/commits/deadbeef/check-runs",
            get(|| async {
                Json(serde_json::json!({
                    "check_runs": [
                        {
                            "name": "build",
                            "status": "completed",
                            "conclusion": "success",
                            "started_at": "2024-01-01T00:00:00Z",
                            "completed_at": "2024-01-01T00:01:30Z"
                        },
                        {
                            "name": "lint",
                            "status": "completed",
                            "conclusion": "failure",
                            "started_at": "2024-01-01T00:00:00Z",
                            "completed_at": "2024-01-01T00:00:10Z"
                        },
                        {
                            "name": "flaky",
                            "status": "completed",
                            "conclusion": "skipped"
                        },
                        {
                            "name": "e2e",
                            "status": "in_progress",
                            "conclusion": null
                        }
                    ]
                }))
            }),
        );
        let (addr, _server) = mock_kb_server(router).await;
        let client = GithubClient::new(&test_cfg(format!("http://{addr}")));
        let checks = client
            .list_checks("acme", "widget", "deadbeef")
            .await
            .unwrap();
        assert_eq!(checks.len(), 4);
        assert_eq!(checks[0].status, "pass");
        assert_eq!(checks[0].duration, Some(90));
        assert_eq!(checks[1].status, "fail");
        assert_eq!(checks[1].duration, Some(10));
        assert_eq!(checks[2].status, "warn");
        assert_eq!(checks[2].duration, None, "no timestamps -> no duration");
        assert_eq!(checks[3].status, "pending");
        assert_eq!(checks[3].note.as_deref(), Some("in_progress"));
    }

    #[tokio::test]
    async fn list_checks_reports_rate_limited_on_403() {
        let router = Router::new().route(
            "/repos/acme/widget/commits/deadbeef/check-runs",
            get(|| async { axum::http::StatusCode::FORBIDDEN }),
        );
        let (addr, _server) = mock_kb_server(router).await;
        let client = GithubClient::new(&test_cfg(format!("http://{addr}")));
        let err = client
            .list_checks("acme", "widget", "deadbeef")
            .await
            .unwrap_err();
        assert!(matches!(err, GithubApiError::Forbidden));
    }

    // --- GithubClient::list_reviews ------------------------------------------

    #[tokio::test]
    async fn list_reviews_folds_to_latest_per_reviewer_and_computes_decision() {
        let router = Router::new()
            .route(
                "/repos/acme/widget/pulls/7/reviews",
                get(|| async {
                    Json(serde_json::json!([
                        {"user": {"login": "alice"}, "state": "APPROVED", "submitted_at": "2024-01-01T00:00:00Z"},
                        {"user": {"login": "bob"}, "state": "CHANGES_REQUESTED", "submitted_at": "2024-01-01T01:00:00Z"},
                        // alice re-reviews after a push — this later entry
                        // must win over her earlier APPROVED.
                        {"user": {"login": "alice"}, "state": "COMMENTED", "submitted_at": "2024-01-02T00:00:00Z"}
                    ]))
                }),
            )
            .route(
                "/repos/acme/widget/pulls/7/requested_reviewers",
                get(|| async {
                    Json(serde_json::json!({"users": [{"login": "carol"}], "teams": []}))
                }),
            );
        let (addr, _server) = mock_kb_server(router).await;
        let client = GithubClient::new(&test_cfg(format!("http://{addr}")));
        let out = client.list_reviews("acme", "widget", 7).await.unwrap();
        assert_eq!(out.reviewers.len(), 2, "alice folds to one row");
        let alice = out
            .reviewers
            .iter()
            .find(|r| r.reviewer == "alice")
            .unwrap();
        assert_eq!(alice.state, "COMMENTED", "latest submission wins");
        let bob = out.reviewers.iter().find(|r| r.reviewer == "bob").unwrap();
        assert_eq!(bob.state, "CHANGES_REQUESTED");
        assert_eq!(out.requested_reviewers, vec!["carol"]);
        assert_eq!(
            out.review_decision.as_deref(),
            Some("CHANGES_REQUESTED"),
            "a CHANGES_REQUESTED latest state wins over an unrelated APPROVED"
        );
    }

    #[tokio::test]
    async fn list_reviews_reports_approved_decision_with_no_outstanding_requests() {
        let router = Router::new()
            .route(
                "/repos/acme/widget/pulls/9/reviews",
                get(|| async {
                    Json(serde_json::json!([
                        {"user": {"login": "alice"}, "state": "APPROVED", "submitted_at": "2024-01-01T00:00:00Z"}
                    ]))
                }),
            )
            .route(
                "/repos/acme/widget/pulls/9/requested_reviewers",
                get(|| async { Json(serde_json::json!({"users": [], "teams": []})) }),
            );
        let (addr, _server) = mock_kb_server(router).await;
        let client = GithubClient::new(&test_cfg(format!("http://{addr}")));
        let out = client.list_reviews("acme", "widget", 9).await.unwrap();
        assert_eq!(out.review_decision.as_deref(), Some("APPROVED"));
        assert!(out.requested_reviewers.is_empty());
    }

    #[tokio::test]
    async fn list_reviews_with_no_submissions_reports_no_decision_not_a_guess() {
        let router = Router::new()
            .route(
                "/repos/acme/widget/pulls/10/reviews",
                get(|| async { Json(serde_json::json!([])) }),
            )
            .route(
                "/repos/acme/widget/pulls/10/requested_reviewers",
                get(|| async {
                    Json(serde_json::json!({"users": [{"login": "dave"}], "teams": []}))
                }),
            );
        let (addr, _server) = mock_kb_server(router).await;
        let client = GithubClient::new(&test_cfg(format!("http://{addr}")));
        let out = client.list_reviews("acme", "widget", 10).await.unwrap();
        assert!(out.reviewers.is_empty());
        assert_eq!(out.requested_reviewers, vec!["dave"]);
        assert_eq!(out.review_decision, None);
    }

    #[tokio::test]
    async fn list_reviews_reports_rate_limited_on_403() {
        let router = Router::new().route(
            "/repos/acme/widget/pulls/7/reviews",
            get(|| async { axum::http::StatusCode::FORBIDDEN }),
        );
        let (addr, _server) = mock_kb_server(router).await;
        let client = GithubClient::new(&test_cfg(format!("http://{addr}")));
        let err = client.list_reviews("acme", "widget", 7).await.unwrap_err();
        assert!(matches!(err, GithubApiError::Forbidden));
    }

    // --- V76-R1c: credential ladder + typed unavailability + redaction -----

    #[test]
    fn token_file_wins_over_env_and_cli() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("token");
        std::fs::write(&path, "file-token\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut p = std::fs::metadata(&path).unwrap().permissions();
            p.set_mode(0o600);
            std::fs::set_permissions(&path, p).unwrap();
        }
        let cfg = GithubSection {
            token_file: Some(path),
            api_base: GithubSection::DEFAULT_API_BASE.to_string(),
        };
        assert_eq!(
            resolve_github_token(&cfg, Some("env-token"), Some("cli-token")).as_deref(),
            Some("file-token")
        );
    }

    #[test]
    fn missing_token_file_falls_through_to_env() {
        let cfg = GithubSection {
            token_file: Some(std::path::PathBuf::from("/no/such/github-token-file")),
            api_base: GithubSection::DEFAULT_API_BASE.to_string(),
        };
        assert_eq!(
            resolve_github_token(&cfg, Some("env-token"), Some("cli-token")).as_deref(),
            Some("env-token")
        );
    }

    #[cfg(unix)]
    #[test]
    fn world_readable_token_file_falls_through_to_env() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("token");
        std::fs::write(&path, "file-token\n").unwrap();
        let mut p = std::fs::metadata(&path).unwrap().permissions();
        p.set_mode(0o644);
        std::fs::set_permissions(&path, p).unwrap();
        let cfg = GithubSection {
            token_file: Some(path),
            api_base: GithubSection::DEFAULT_API_BASE.to_string(),
        };
        assert_eq!(
            resolve_github_token(&cfg, Some("env-token"), None).as_deref(),
            Some("env-token"),
            "a group/world-readable token file is skipped, not used"
        );
    }

    #[test]
    fn cli_token_is_the_last_rung() {
        let cfg = GithubSection {
            token_file: None,
            api_base: GithubSection::DEFAULT_API_BASE.to_string(),
        };
        assert_eq!(
            resolve_github_token(&cfg, None, Some("cli-token")).as_deref(),
            Some("cli-token")
        );
        assert!(resolve_github_token(&cfg, None, None).is_none());
    }

    /// D12 — a store BOUND to a gh account does not read GitHub with the
    /// ambient token. The api slot's own rung answers first, and when it
    /// could not be produced there is no fall-through to `token_file` →
    /// env → anonymous: the request goes out with no credential at all,
    /// which the caller already reports as `no-credentials`. The UNBOUND
    /// ladder beside it is unchanged (pre-store posture).
    #[cfg(unix)]
    #[test]
    fn a_bound_store_never_answers_with_the_ambient_token() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("token");
        std::fs::write(&path, "file-token\n").unwrap();
        let mut p = std::fs::metadata(&path).unwrap().permissions();
        p.set_mode(0o600);
        std::fs::set_permissions(&path, p).unwrap();
        let cfg = GithubSection {
            token_file: Some(path),
            api_base: GithubSection::DEFAULT_API_BASE.to_string(),
        };
        let bound = |gh: Option<&str>| {
            resolve_github_token_with(
                &cfg,
                Some("env-token"),
                gh,
                Some("cli-token"),
                ApiBinding::Bound,
            )
        };
        assert_eq!(
            bound(Some("gh-token")).as_deref(),
            Some("gh-token"),
            "the store's own account answers, not token_file"
        );
        assert_eq!(
            bound(None).as_deref(),
            Some("cli-token"),
            "the caller's own token is the only rung left, and it is explicit"
        );
        assert!(
            resolve_github_token_with(&cfg, Some("env-token"), None, None, ApiBinding::Bound)
                .is_none(),
            "a bound store with no gh-cli credential must not fall through \
             to token_file/env — that is the fetch ladder's forbidden swap"
        );
        // Control: the same inputs, unbound, keep the pre-store order.
        assert_eq!(
            resolve_github_token_with(
                &cfg,
                Some("env-token"),
                Some("gh-token"),
                None,
                ApiBinding::Unbound
            )
            .as_deref(),
            Some("file-token")
        );
    }

    #[test]
    fn an_unbound_store_keeps_the_pre_store_ladder() {
        let cfg = GithubSection {
            token_file: None,
            api_base: GithubSection::DEFAULT_API_BASE.to_string(),
        };
        assert_eq!(
            resolve_github_token_with(
                &cfg,
                Some("env-token"),
                Some("gh-token"),
                Some("cli-token"),
                ApiBinding::Unbound
            )
            .as_deref(),
            Some("env-token")
        );
        assert_eq!(
            resolve_github_token_with(
                &cfg,
                None,
                Some("gh-token"),
                Some("cli-token"),
                ApiBinding::Unbound
            )
            .as_deref(),
            Some("gh-token")
        );
    }

    #[test]
    fn cli_token_is_refused_off_loopback() {
        assert!(admit_cli_github_token(false, Some("ghp_secret")).is_err());
        assert_eq!(
            admit_cli_github_token(true, Some("ghp_secret"))
                .unwrap()
                .as_deref(),
            Some("ghp_secret")
        );
        assert!(admit_cli_github_token(false, None).unwrap().is_none());
    }

    #[test]
    fn pr_meta_unavailable_reason_enum_round_trips_on_the_wire() {
        for (reason, code) in [
            (PrMetaUnavailable::no_credentials(), "no-credentials"),
            (PrMetaUnavailable::not_found("gone"), "not-found"),
            (PrMetaUnavailable::forbidden(), "forbidden"),
            (PrMetaUnavailable::rate_limited(), "rate-limited"),
            (PrMetaUnavailable::network("timeout"), "network"),
        ] {
            let v = serde_json::to_value(&reason).unwrap();
            assert_eq!(v["code"], code, "{v}");
            assert!(v["hint"].as_str().unwrap().len() >= 3, "{v}");
        }
        let err = GithubApiError::NotFound;
        assert_eq!(
            err.to_pr_meta_unavailable(false).code,
            PrMetaUnavailableCode::NoCredentials
        );
        assert_eq!(
            err.to_pr_meta_unavailable(true).code,
            PrMetaUnavailableCode::NotFound
        );
    }

    #[test]
    fn dry_run_never_emits_a_token_shaped_string() {
        const TOKEN: &str = "ghp_thisIsAFakeTokenValueForTheDryRunTest0001";
        let line = format!("dry-run: would POST with gh_token={}", redact_secret(TOKEN));
        assert!(!line.contains(TOKEN), "{line}");
        assert!(line.contains("[redacted]"), "{line}");
        let client = GithubClient::new(&test_cfg("http://127.0.0.1:9".into()))
            .with_cli_token(Some(TOKEN.to_string()));
        let dbg = format!("{client:?}");
        assert!(!dbg.contains(TOKEN), "{dbg}");
        assert!(dbg.contains("[redacted]"), "{dbg}");
    }

    // --- GithubClient::list_closed_pulls_since (RS-U10b) ---------------------
    //
    // `review sync --open --merged-since DATE` is the ONLY consumer of
    // this listing and the ONLY place the `truncated_merged` flag on the
    // wire comes from. The integration test
    // (`tests/review/rs_u10b_sync.rs`) mocks a single page with NO `Link`
    // header, so without these two tests the multi-page continuation and
    // the `MAX_SYNC_PULLS` cap are both unpinned: revert either one to a
    // single `per_page=100` fetch and the whole suite stays green.

    /// A closed-PR row as the list endpoint returns it. `GhPullSync`
    /// requires only `number`, `head` and `base`; the rest default.
    fn closed_pull(n: u64, updated_at: &str) -> serde_json::Value {
        serde_json::json!({
            "number": n,
            "state": "closed",
            "merged_at": updated_at,
            "updated_at": updated_at,
            "head": { "ref": format!("feature-{n}"), "sha": format!("{n:040x}") },
            "base": { "ref": "main" },
        })
    }

    /// The `--merged-since` window every case below pages inside.
    const WINDOW: &str = "2026-09-24T00:00:00Z";

    fn window_start() -> i64 {
        chrono::DateTime::parse_from_rfc3339(WINDOW)
            .unwrap()
            .timestamp()
    }

    /// Serve `router` on an ALREADY-bound `listener` and hand back the
    /// base URL it is reachable at — a GitHub `Link` target is always
    /// ABSOLUTE, so the caller has to know the port before it can bake
    /// the header, which is why these bind the listener themselves
    /// rather than going through `mock_kb_server`.
    async fn serve_with_listener(listener: tokio::net::TcpListener, router: Router) -> String {
        let addr = listener.local_addr().unwrap();
        let _server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        format!("http://{addr}")
    }

    /// Page 1 carries `Link: rel="next"` to page 2; page 2 carries none,
    /// so the walk must stop there. The rows on page 2 can ONLY have come
    /// from following the header, which is what makes this fixture
    /// load-bearing.
    ///
    /// The header is the MULTI-VALUE `prev`/`next`/`last`/`first` form
    /// real GitHub sends, not a lone `rel="next"` entry: a single-entry
    /// header would still pass if [`parse_link_next`] had lost its comma
    /// split, and that regression silently caps EVERY paginated read in
    /// this crate at one page.
    fn two_page_router(
        addr: std::net::SocketAddr,
        page1: Vec<serde_json::Value>,
        page2: Vec<serde_json::Value>,
    ) -> Router {
        let page1_url = format!("http://{addr}/repos/acme/widget/pulls?page=1");
        let page2_url = format!("http://{addr}/repos/acme/widget/pulls2");
        let link_header = format!(
            r#"<{page1_url}>; rel="prev", <{page2_url}>; rel="next", <{page2_url}>; rel="last", <{page1_url}>; rel="first""#
        );
        Router::new()
            .route(
                "/repos/acme/widget/pulls",
                get(move || {
                    let next = link_header.clone();
                    let page = serde_json::Value::Array(page1.clone());
                    async move { ([(axum::http::header::LINK, next)], Json(page)) }
                }),
            )
            .route(
                "/repos/acme/widget/pulls2",
                get(move || {
                    let page = serde_json::Value::Array(page2.clone());
                    async move { Json(page) }
                }),
            )
    }

    #[tokio::test]
    async fn list_closed_pulls_since_follows_link_next_to_the_last_page() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = two_page_router(
            addr,
            vec![
                closed_pull(7, "2026-09-25T00:00:00Z"),
                closed_pull(6, WINDOW),
            ],
            vec![closed_pull(5, WINDOW)],
        );
        let base = serve_with_listener(listener, router).await;

        let client = GithubClient::new(&test_cfg(base));
        let (prs, truncated) = client
            .list_closed_pulls_since("acme", "widget", window_start())
            .await
            .unwrap();
        let numbers: Vec<u64> = prs.iter().map(|p| p.number).collect();
        assert_eq!(numbers, [7, 6, 5], "PR 5 exists only on page 2");
        assert!(!truncated, "the window closed before the cap: {numbers:?}");
    }

    #[tokio::test]
    async fn list_closed_pulls_since_stops_reading_once_a_page_leaves_the_window() {
        // The listing is sorted by `updated_at` DESC, so the first PR
        // behind the window ends the walk. Page 3 is a trap: if the walk
        // did not break, it would be fetched and its PR (in-window, and
        // so the one thing a caller must NOT silently lose) counted.
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits2 = hits.clone();
        let hits3 = hits.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let next2 = format!(r#"<http://{addr}/repos/acme/widget/pulls2>; rel="next""#);
        let next3 = format!(r#"<http://{addr}/repos/acme/widget/pulls3>; rel="next""#);
        let router = Router::new()
            .route(
                "/repos/acme/widget/pulls",
                get(move || {
                    let next2 = next2.clone();
                    async move {
                        (
                            [(axum::http::header::LINK, next2)],
                            Json(serde_json::json!([closed_pull(7, "2026-09-25T00:00:00Z")])),
                        )
                    }
                }),
            )
            .route(
                "/repos/acme/widget/pulls2",
                get(move || {
                    let next3 = next3.clone();
                    let hits = hits2.clone();
                    async move {
                        hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        (
                            [(axum::http::header::LINK, next3)],
                            // A day older than the window: the walk stops
                            // here. The second row is unreachable in
                            // practice (the list is sorted), and pinning
                            // that it is NOT read is the contract.
                            Json(serde_json::json!([
                                closed_pull(6, "2026-09-23T00:00:00Z"),
                                closed_pull(5, WINDOW),
                            ])),
                        )
                    }
                }),
            )
            .route(
                "/repos/acme/widget/pulls3",
                get(move || {
                    let hits = hits3.clone();
                    async move {
                        hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        Json(serde_json::json!([closed_pull(4, WINDOW)]))
                    }
                }),
            );
        let base = serve_with_listener(listener, router).await;

        let client = GithubClient::new(&test_cfg(base));
        let (prs, truncated) = client
            .list_closed_pulls_since("acme", "widget", window_start())
            .await
            .unwrap();
        let numbers: Vec<u64> = prs.iter().map(|p| p.number).collect();
        assert_eq!(
            numbers,
            [7],
            "the out-of-window row ends the walk: {numbers:?}"
        );
        assert_eq!(
            hits.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "page 2 was read, page 3 was never requested"
        );
        assert!(!truncated, "leaving the window is not truncation");
    }

    #[tokio::test]
    async fn list_closed_pulls_since_reports_truncated_when_the_cap_cuts_inside_the_window() {
        // One page of `MAX_SYNC_PULLS + 1` in-window rows: the cap fires
        // on the 301st, so the caller is told the answer is partial
        // (`truncated_merged` on the wire) rather than handed a silent
        // 300-row window.
        let rows: Vec<serde_json::Value> = (0..=MAX_SYNC_PULLS as u64)
            .map(|i| closed_pull(i + 1, WINDOW))
            .collect();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let router = Router::new().route(
            "/repos/acme/widget/pulls",
            get(move || {
                let rows = serde_json::Value::Array(rows.clone());
                async move { Json(rows) }
            }),
        );
        let base = serve_with_listener(listener, router).await;

        let client = GithubClient::new(&test_cfg(base));
        let (prs, truncated) = client
            .list_closed_pulls_since("acme", "widget", window_start())
            .await
            .unwrap();
        assert_eq!(prs.len(), MAX_SYNC_PULLS);
        assert!(
            truncated,
            "{} rows existed inside the window",
            MAX_SYNC_PULLS + 1
        );
    }

    #[tokio::test]
    async fn list_closed_pulls_since_is_not_truncated_at_exactly_the_cap() {
        // The other side of the same predicate: a listing that ends
        // exactly ON the cap is complete, and reporting it truncated
        // would send every caller hunting a PR that does not exist.
        let rows: Vec<serde_json::Value> = (0..MAX_SYNC_PULLS as u64)
            .map(|i| closed_pull(i + 1, WINDOW))
            .collect();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let router = Router::new().route(
            "/repos/acme/widget/pulls",
            get(move || {
                let rows = serde_json::Value::Array(rows.clone());
                async move { Json(rows) }
            }),
        );
        let base = serve_with_listener(listener, router).await;

        let client = GithubClient::new(&test_cfg(base));
        let (prs, truncated) = client
            .list_closed_pulls_since("acme", "widget", window_start())
            .await
            .unwrap();
        assert_eq!(prs.len(), MAX_SYNC_PULLS);
        assert!(!truncated, "the last row is the cap, not past it");
    }
}
