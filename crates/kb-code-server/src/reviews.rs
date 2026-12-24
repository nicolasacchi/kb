//! V3.R1 ("Review cockpit") — local Gerrit-lite review sessions.
//!
//! A review is a named `(base_ref, head_ref)` pair with ordered patchset
//! snapshots under `refs/kbc/review/<id>/ps<n>`, viewed-file tracking
//! (Reviewable-style `blob_sha` staleness), and open-annotation counts on
//! the change set. Single operator; no approvals, merge, or notifications.
//!
//! # Mutation surface (git)
//!
//! The ONLY refs this module writes are under `refs/kbc/review/<id>/ps<n>`:
//!
//! - `git rev-parse --verify <spec>^{commit}` — resolve tip / validate sha
//! - `git merge-base <base_ref> <tip>` — base_sha at capture
//! - `git update-ref refs/kbc/review/<id>/ps<n> <sha>` — pin a patchset
//! - `git update-ref -d refs/kbc/review/<id>/ps<n>` — GC / delete
//! - read-only: `diff --name-status/-numstat`, `rev-list --count`,
//!   `ls-tree`, `range-diff` (via `history::` helpers)
//!
//! V76-R1a adds, for the `start-pr` base ladder ONLY
//! ([`start_pr_base`]): `git fetch origin
//! +refs/heads/<b>:refs/remotes/origin/<b>` (refresh the remote-tracking ref
//! of whichever branch the ladder settled on — the PR's own target when the
//! forge named one, else the default branch — before merge-basing against
//! it; the only write outside `refs/kbc/`, and it is a remote-TRACKING ref,
//! never a local branch) and `git rev-list --left-right --count
//! <local>...<remote>` (the stale-mirror warning's ahead/behind probe).
//!
//! `id` and `n` are daemon-generated integers; shas are validated as
//! full 40-hex after `rev-parse` before any `update-ref`. User-supplied
//! ref names go through [`reject_user_ref`] (no leading `-`, no
//! whitespace/NUL/control chars) before any argv position.
//!
//! # Routes
//!
//! **Loopback-only** (beside `/api/checkout` / `/api/prs/fetch`):
//! `POST /api/reviews`, `POST /api/reviews/{id}/snapshot`,
//! `PATCH /api/reviews/{id}`, `DELETE /api/reviews/{id}`
//! (`?force=1` required when the review's verdict is published),
//! `POST /api/reviews/refs/gc` (V76-R1b — orphan `refs/kbc/{pr,review}/*`;
//! `?dry_run=1` default ON),
//! `PUT /api/reviews/{id}/viewed`, `DELETE /api/reviews/{id}/viewed/{path}`,
//! `POST /api/reviews/pr` ([`create_review_pr`], PRR-R2),
//! `PUT /api/reviews/{id}/report` ([`put_review_report`], PRR-R2).
//! V76-R1a: `POST /api/reviews/pr` stays synchronous by default and gains
//! an opt-in `?async=1` daemon-side job mode ([`crate::review_jobs`]) —
//! same loopback-only gate, one shared implementation
//! ([`create_review_pr_value`]).
//!
//! **Gated** (S2-B, `router.rs`'s `review_remote` sub-router — loopback
//! unconditionally, else `[review] remote_mutations`-gated bearer, default
//! OFF ⇒ 404 for a non-loopback caller, byte-identical to the loopback-only
//! posture above): `PUT`/`DELETE /api/reviews/{id}/verdict` (V4.C2). See
//! [`crate::review_gate::review_mutations_gate`] for the full admission
//! table this route (and four sibling routes in `crate::review_findings` /
//! `crate::review_github_export`) now shares.
//!
//! **Bearer** (reads): `GET /api/reviews`, `GET /api/reviews/refs` (V76-R1b — every
//! `refs/kbc/pr/*` and `refs/kbc/review/*` in the mirror, attributed to a
//! review or `orphan`), `GET /api/reviews/{id}`,
//! `GET /api/reviews/{id}/files`, `GET /api/reviews/{id}/interdiff`,
//! `GET /api/reviews/{id}/annotations`, `GET /api/reviews/{id}/comments`
//! ([`crate::review_comments`]), `GET /api/reviews/{id}/risk`,
//! `GET /api/reviews/{id}/map`, `GET /api/reviews/{id}/reading-order`
//! (map + reading-order live in [`crate::review_map`]), `GET
//! /api/reviews/{id}/distill` (CT-E7, [`crate::review_distill`]) — one
//! deterministic JSON dump of the review's full local record for the
//! AGENT layer to journal (kb-code itself never writes to kb). PRR-R2 adds
//! `GET /api/reviews/{id}/report` ([`get_review_report`]) and
//! `GET /api/reviews/{id}/artifact` ([`get_review_artifact`], the live,
//! unpersisted kb doc-hint verification — the ONE kb-code->kb call this
//! unit adds, via `join::kb_client::KbClient::doc_meta`). PRR-R4 adds
//! `GET /api/reviews/{id}/pr-status` ([`pr_status_route`], design doc §2
//! row 12 — the staleness probe) to this same bearer surface, and widens
//! `GET /api/reviews`/`GET /api/reviews/{id}`'s own response shape with the
//! R2-leftover additive PR-binding/report-summary fields (see
//! `pr_binding_and_report_fields`'s doc). `GET /api/reviews/inbox`
//! ([`crate::review_inbox::list_inbox_route`]) and
//! `GET /api/reviews/{id}/timeline`
//! ([`crate::review_timeline::review_timeline_route`]) are their own new
//! sibling modules, wired on the same bearer router in `router.rs`.

use crate::config::RepoEntry;
use crate::entities::RouteContract;
use crate::git::roots::{GitCtx, GitRoot, StoreRoot, WorkTreeRoot};
use crate::git::{user_git, GitRepo, Revspec};
use crate::history::{self, HistoryError};
use crate::review_base::capture::{
    pr_of_head, read_mapped_remotes, CaptureOpts, CaptureOutcome, Member, NewReview, Recapture,
    StoreCtx,
};
use crate::review_base::{
    base_out, effective_base, BaseStatus, BaseWarningOut, EffectiveBase, ReviewBaseOut,
};
use crate::routes::{find_repo, safe_rel_path, ApiError};
use crate::state::SharedState;
use crate::store::{
    ReviewPatchsetRow, ReviewPrBinding, ReviewReport, ReviewRow, ReviewViewedRow, Store,
    StoreBlocking,
};
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use kb_core::events::EventBus;
use serde::Deserialize;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const SCHEMA: &str = "reviews/1";
/// V76-R1b — `GET /api/reviews/refs` / `POST /api/reviews/refs/gc`.
pub const REFS_SCHEMA: &str = "review-refs/1";
/// Closed `start-pr` without `?on_closed=reopen|new`.
pub const ERR_REVIEW_CLOSED: &str = "urn:kb:errors:review-closed";
/// `DELETE /api/reviews/{id}` of a review whose verdict is published, without `force=1`.
pub const ERR_REVIEW_VERDICT_PUBLISHED: &str = "urn:kb:errors:review-verdict-published";
/// Cap on `for-each-ref` rows under `refs/kbc/{pr,review}/`. Over = refuse, never truncate.
pub const MAX_KBC_REFS: usize = 10_000;

/// Auto-capture debounce — a rebase moves the tip many times; capture
/// once when it settles for at least this long.
pub const AUTO_CAPTURE_DEBOUNCE: Duration = Duration::from_secs(5);

// --- pure decision (unit-tested) -------------------------------------------

/// Pure "should we capture a patchset now?" decision. Unit-tested so the
/// debounce / close / tip-equals / config gates stay honest without
/// spinning a daemon.
///
/// - `patchset_capture_enabled` — `[review] patchset_capture` master switch
///   (explicit `POST …/snapshot` ignores this; only auto-capture consults it)
/// - `review_is_open` — closed reviews never auto-capture
/// - `tip_equals_latest_ps` — skip when head_ref tip already matches the
///   latest patchset's `tip_sha`
/// - `debounce_settled` — tip has been stable for ≥ [`AUTO_CAPTURE_DEBOUNCE`]
pub fn should_auto_capture(
    patchset_capture_enabled: bool,
    review_is_open: bool,
    tip_equals_latest_ps: bool,
    debounce_settled: bool,
) -> bool {
    patchset_capture_enabled && review_is_open && !tip_equals_latest_ps && debounce_settled
}

// --- git guards + ref ops --------------------------------------------------

#[derive(Debug, thiserror::Error)]
pub enum ReviewGitError {
    #[error("could not run git: {0}")]
    Spawn(std::io::Error),
    #[error("git failed (exit {status}): {stderr}")]
    GitFailed { status: i32, stderr: String },
    /// A network fetch outlived its deadline and its process group was
    /// killed (`review_store::FailureClass::Timeout`).
    #[error("git fetch timed out after {secs}s (timeout); the process group was killed")]
    Timeout { secs: u64 },
    #[error("invalid ref name: {0:?}")]
    BadRef(String),
    #[error("invalid commit sha: {0:?}")]
    BadSha(String),
    #[error("could not resolve {0:?}")]
    Unresolved(String),
    #[error("no merge-base between {0:?} and {1:?}")]
    NoMergeBase(String, String),
    /// A6-1 — a PR-bound capture whose head the target tip already
    /// contains (the PR was merged): the patchset would be empty.
    #[error("the PR head {0} is already contained in the target tip (the PR was merged): capturing against the live target would mint an empty patchset; pin the merge-time base with --base <sha> to review what landed")]
    PrAlreadyMerged(String),
}

impl From<HistoryError> for ReviewGitError {
    fn from(e: HistoryError) -> Self {
        match e {
            HistoryError::Spawn(io) => ReviewGitError::Spawn(io),
            HistoryError::GitFailed { status, stderr } => {
                ReviewGitError::GitFailed { status, stderr }
            }
            HistoryError::BadRevspec(s) => ReviewGitError::BadRef(s),
            HistoryError::NotFound(s) => ReviewGitError::Unresolved(s),
            // V75-M3 — this module never opens a scratch ODB (nothing here
            // runs `merge-tree`), so this arm is unreachable in practice.
            // It folds into `GitFailed` rather than growing a
            // `ReviewGitError` variant nothing can produce: the review
            // error enum's job is to name the failures a REVIEW can have.
            e @ HistoryError::ScratchUnwritable { .. } => ReviewGitError::GitFailed {
                status: -1,
                stderr: e.to_string(),
            },
        }
    }
}

impl From<ReviewGitError> for ApiError {
    fn from(e: ReviewGitError) -> Self {
        match e {
            ReviewGitError::Spawn(_) => {
                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
            }
            ReviewGitError::GitFailed { .. } => ApiError::bad_request(e.to_string()),
            ReviewGitError::Timeout { .. } => {
                ApiError::new(StatusCode::GATEWAY_TIMEOUT, e.to_string())
            }
            ReviewGitError::BadRef(_) | ReviewGitError::BadSha(_) => {
                ApiError::bad_request(e.to_string())
            }
            ReviewGitError::Unresolved(s) => {
                ApiError::not_found(format!("could not resolve {s:?}"))
            }
            ReviewGitError::NoMergeBase(_, _) => ApiError::bad_request(e.to_string()),
            ReviewGitError::PrAlreadyMerged(_) => {
                ApiError::new(StatusCode::CONFLICT, e.to_string())
                    .with_problem_type(crate::review_base::URN_PR_ALREADY_MERGED)
            }
        }
    }
}

/// Reject a caller-supplied ref name before it ever reaches argv.
///
/// Mirrors `history::reject_dash_prefixed` (no leading `-` so git never
/// treats it as a flag) and additionally forbids whitespace / NUL /
/// control characters and empty strings. Does NOT validate that the ref
/// exists — that's `resolve_commit_sha`'s job.
pub fn reject_user_ref(name: &str) -> Result<(), ReviewGitError> {
    parse_user_ref(name).map(|_| ())
}

/// V70-A2 (SEC-17) — the TYPED form of [`reject_user_ref`]: the same
/// predicate, but it hands back a [`Revspec`] the caller can only have
/// obtained by passing it. New call sites take this; `reject_user_ref`
/// survives as the thin `()`-returning shim for the sites that only need
/// the gate, and delegates here so the two can never drift.
pub fn parse_user_ref(name: &str) -> Result<Revspec, ReviewGitError> {
    Revspec::parse(name).map_err(|e| ReviewGitError::BadRef(e.0))
}

/// A full 40-char lowercase hex object id — the ONLY shape we ever pass
/// to `git update-ref` as the new tip.
pub fn is_full_sha(s: &str) -> bool {
    s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// `refs/kbc/review/<id>/ps<n>` — built only from daemon-generated integers.
pub fn patchset_ref(review_id: i64, ps_number: i64) -> String {
    format!("refs/kbc/review/{review_id}/ps{ps_number}")
}

/// `refs/kbc/review/<id>/ps<n>-base` — the patchset's base-branch tip pin
/// (README §5.4/§5.5: written whenever `base_tip_sha` is non-NULL, because
/// unlike `base_sha` — the merge-base — it is not necessarily an ancestor
/// of the tip and so needs its own keep-alive ref). Built only from
/// daemon-generated integers, same discipline as [`patchset_ref`].
pub fn patchset_base_ref(review_id: i64, ps_number: i64) -> String {
    format!("refs/kbc/review/{review_id}/ps{ps_number}-base")
}

/// `refs/kbc/pr/<n>` — built only from a `u32` PR number (digits-only Display).
pub fn pr_ref(pr_number: u32) -> String {
    format!("refs/kbc/pr/{pr_number}")
}

/// `refs/kbc/prm/<n>` — the forge's test-merge ref (README §5.3/§7: input to
/// the Phase-2 target-branch inference; Phase 1 only needs it for store-wide
/// GC attribution, README §5.4). Built only from a `u32` PR number.
pub fn prm_ref(pr_number: u32) -> String {
    format!("refs/kbc/prm/{pr_number}")
}

/// `refs/kbc/hint/<repo_id>/<branch>` — a member's cached remote-tracking
/// branch, store-only (README §5.3 "via-work hint"). `repo_id` is a
/// daemon-generated integer; `branch` is validated with
/// `check-ref-format --branch` semantics (delegates to
/// [`crate::review_store::url::RefName::branch`], the ONE place that rule
/// lives — see `git/revspec.rs`'s module doc on why a validator must not be
/// re-derived) before the ref name can be built at all. `None` for a
/// branch that fails that check, or a non-positive `repo_id`.
pub fn hint_ref(repo_id: i64, branch: &str) -> Option<String> {
    if repo_id < 1 {
        return None;
    }
    crate::review_store::url::RefName::branch(branch).ok()?;
    Some(format!("refs/kbc/hint/{repo_id}/{branch}"))
}

/// A ref under the daemon-owned `refs/kbc/` namespace — the whole family
/// (README §5.1/§5.3): `pr/<n>`, `prm/<n>`, `review/<id>/ps<n>`,
/// `review/<id>/ps<n>-base`, `hint/<repo_id>/<branch>`. Parsed from
/// `git for-each-ref` output; reconstructed via [`KbcRef::as_refname`]
/// (which delegates to the `*_ref`/`hint_ref` builders) before any
/// `update-ref` so a hostile ref name never reaches argv. Not `Copy` (the
/// `Hint` branch name is caller-shaped text, not a daemon integer) —
/// `Clone` where a caller needs to keep both the enum and its rendered
/// name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KbcRef {
    Pr { number: u32 },
    Prm { number: u32 },
    Patchset { review_id: i64, ps_number: i64 },
    PatchsetBase { review_id: i64, ps_number: i64 },
    Hint { repo_id: i64, branch: String },
}

impl KbcRef {
    pub fn as_refname(&self) -> String {
        match self {
            KbcRef::Pr { number } => pr_ref(*number),
            KbcRef::Prm { number } => prm_ref(*number),
            KbcRef::Patchset {
                review_id,
                ps_number,
            } => patchset_ref(*review_id, *ps_number),
            KbcRef::PatchsetBase {
                review_id,
                ps_number,
            } => patchset_base_ref(*review_id, *ps_number),
            // `branch` was already validated by `parse_kbc_ref` (the only
            // safe way to build a `Hint`, short of `hint_ref` itself), so
            // this can only fail if that invariant is broken — fall back to
            // an empty string rather than panic; callers reject an empty
            // name the same way they reject any other malformed ref.
            KbcRef::Hint { repo_id, branch } => hint_ref(*repo_id, branch).unwrap_or_default(),
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            KbcRef::Pr { .. } => "pr",
            KbcRef::Prm { .. } => "prm",
            KbcRef::Patchset { .. } => "patchset",
            KbcRef::PatchsetBase { .. } => "patchset-base",
            KbcRef::Hint { .. } => "hint",
        }
    }
}

/// Strict digits-only parse shared by every numeric `refs/kbc/*` component:
/// no sign, no leading zero, `>= 1`. Anything else is `None` — never a
/// number we will format back into a ref.
fn parse_strict_u32(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u32 = s.parse().ok()?;
    (n >= 1 && s == n.to_string()).then_some(n)
}

/// [`parse_strict_u32`], `i64` form (review/repo ids).
fn parse_strict_i64(s: &str) -> Option<i64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: i64 = s.parse().ok()?;
    (n >= 1 && s == n.to_string()).then_some(n)
}

/// Strict parse of the whole daemon-owned `refs/kbc/` ref family (README
/// §5.1/§5.3): `pr/<n>`, `prm/<n>`, `review/<id>/ps<n>`,
/// `review/<id>/ps<n>-base`, `hint/<repo_id>/<branch>`. Digits-only, no
/// leading zeros, n/id ≥ 1; `branch` is `check-ref-format --branch`-valid.
/// Anything else is `None` — never a ref we will delete or attribute.
pub fn parse_kbc_ref(name: &str) -> Option<KbcRef> {
    if let Some(rest) = name.strip_prefix("refs/kbc/pr/") {
        return parse_strict_u32(rest).map(|number| KbcRef::Pr { number });
    }
    if let Some(rest) = name.strip_prefix("refs/kbc/prm/") {
        return parse_strict_u32(rest).map(|number| KbcRef::Prm { number });
    }
    if let Some(rest) = name.strip_prefix("refs/kbc/hint/") {
        let (id_s, branch) = rest.split_once('/')?;
        let repo_id = parse_strict_i64(id_s)?;
        if branch.is_empty() {
            return None;
        }
        crate::review_store::url::RefName::branch(branch).ok()?;
        return Some(KbcRef::Hint {
            repo_id,
            branch: branch.to_string(),
        });
    }
    let rest = name.strip_prefix("refs/kbc/review/")?;
    let (id_s, ps_s) = rest.split_once("/ps")?;
    let review_id = parse_strict_i64(id_s)?;
    if let Some(base_s) = ps_s.strip_suffix("-base") {
        let ps_number = parse_strict_i64(base_s)?;
        return Some(KbcRef::PatchsetBase {
            review_id,
            ps_number,
        });
    }
    let ps_number = parse_strict_i64(ps_s)?;
    Some(KbcRef::Patchset {
        review_id,
        ps_number,
    })
}

/// `?on_closed=reopen|new` on `POST /api/reviews/pr`. Absent = 409 a closed
/// existing review. Unknown value = 400 naming the vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnClosed {
    Reopen,
    New,
}

pub fn parse_on_closed(s: Option<&str>) -> Result<Option<OnClosed>, String> {
    match s {
        None | Some("") => Ok(None),
        Some("reopen") => Ok(Some(OnClosed::Reopen)),
        Some("new") => Ok(Some(OnClosed::New)),
        Some(other) => Err(format!(
            "on_closed must be reopen|new, got {other:?} — pass on_closed=reopen to reopen the closed review and add a patchset, or on_closed=new to mint a new review id"
        )),
    }
}

/// A published verdict (`verdict_published_at` set) blocks delete unless
/// `force` is true.
pub fn delete_blocked_by_published(verdict_published_at: Option<i64>, force: bool) -> bool {
    verdict_published_at.is_some() && !force
}

fn truthy_flag(v: &Option<String>) -> bool {
    matches!(v.as_deref(), Some("1") | Some("true") | Some("yes"))
}

/// `?dry_run=` default ON: omitted / `1` / `true` / `yes` → dry run;
/// `0` / `false` / `no` → apply.
pub fn dry_run_default_on(v: &Option<String>) -> bool {
    !matches!(v.as_deref(), Some("0") | Some("false") | Some("no"))
}

/// RS-U4 — takes a classified [`GitRoot`], never a bare `&Path` (see
/// `crate::git::roots`).
fn run_git(repo_root: &dyn GitRoot, args: &[&str]) -> Result<Vec<u8>, ReviewGitError> {
    let output = user_git(repo_root.git_path(), args)
        .envs(crate::git::roots::alternates_env(repo_root))
        .output()
        .map_err(ReviewGitError::Spawn)?;
    if !output.status.success() {
        return Err(ReviewGitError::GitFailed {
            status: output.status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(output.stdout)
}

/// `git rev-parse --verify <spec>^{commit}` → full 40-hex sha.
pub fn resolve_commit_sha(
    repo_root: &dyn GitRoot,
    spec: &Revspec,
) -> Result<String, ReviewGitError> {
    // V70-A2 (SEC-17) — the `reject_user_ref(spec)?` line that used to
    // open this fn is now the CONSTRUCTOR of the type it takes: there is
    // no longer a guard a caller (or this fn) can forget, and the
    // `{spec}^{{commit}}` interpolation below can only ever be fed a
    // validated revspec.
    let spec = spec.as_str();
    let out = run_git(
        repo_root,
        &["rev-parse", "--verify", &format!("{spec}^{{commit}}")],
    )
    .map_err(|e| match e {
        ReviewGitError::GitFailed { .. } => ReviewGitError::Unresolved(spec.to_string()),
        other => other,
    })?;
    let sha = String::from_utf8_lossy(&out).trim().to_string();
    if !is_full_sha(&sha) {
        return Err(ReviewGitError::BadSha(sha));
    }
    Ok(sha)
}

/// `git merge-base <a> <b>` — both sides must already be full shas.
pub fn merge_base_sha(
    repo_root: &dyn GitRoot,
    base_sha: &str,
    tip_sha: &str,
) -> Result<String, ReviewGitError> {
    if !is_full_sha(base_sha) {
        return Err(ReviewGitError::BadSha(base_sha.to_string()));
    }
    if !is_full_sha(tip_sha) {
        return Err(ReviewGitError::BadSha(tip_sha.to_string()));
    }
    let out = run_git(repo_root, &["merge-base", base_sha, tip_sha]).map_err(|e| match e {
        ReviewGitError::GitFailed { .. } => {
            ReviewGitError::NoMergeBase(base_sha.to_string(), tip_sha.to_string())
        }
        other => other,
    })?;
    let sha = String::from_utf8_lossy(&out).trim().to_string();
    if !is_full_sha(&sha) {
        return Err(ReviewGitError::BadSha(sha));
    }
    Ok(sha)
}

/// A6-1 — the MERGE-TIME base of a PR whose head `head_sha` is already
/// contained in `target_tip` (a merge-commit merge). Walks the target's
/// FIRST-PARENT chain to the oldest commit `M` that contains the head
/// (`git rev-list --first-parent --ancestry-path --reverse head..target`);
/// when `M` is a real merge (two or more parents), `M^1` is the target
/// tip the PR was merged INTO — the base the reviewer saw. `Ok(None)` = no
/// such merge (a fast-forward, or the head is not reachable from the
/// target's first-parent chain): the caller refuses honestly rather than
/// guessing. Git only: needs no forge.
pub fn merged_pr_base_sha(
    repo_root: &dyn GitRoot,
    target_tip: &str,
    head_sha: &str,
) -> Result<Option<String>, ReviewGitError> {
    if !is_full_sha(target_tip) {
        return Err(ReviewGitError::BadSha(target_tip.to_string()));
    }
    if !is_full_sha(head_sha) {
        return Err(ReviewGitError::BadSha(head_sha.to_string()));
    }
    let range = format!("{head_sha}..{target_tip}");
    let out = run_git(
        repo_root,
        &[
            "rev-list",
            "--first-parent",
            "--ancestry-path",
            "--reverse",
            "--parents",
            &range,
        ],
    )?;
    let text = String::from_utf8_lossy(&out);
    let Some(line) = text.lines().next() else {
        return Ok(None);
    };
    // `<M> <M^1> <M^2> …`
    let shas: Vec<&str> = line.split_whitespace().collect();
    if shas.len() < 3 {
        return Ok(None);
    }
    // The merge must have brought the head IN through its second parent: a
    // fast-forwarded PR followed by an unrelated merge on the target would
    // otherwise pin the base to the head itself (an empty diff).
    if !is_full_sha(shas[1]) || !is_full_sha(shas[2]) || !is_ancestor(repo_root, head_sha, shas[2])?
    {
        return Ok(None);
    }
    Ok(Some(shas[1].to_string()))
}

/// RS-U7 — `git merge-base --is-ancestor <a> <b>`: does `a` (a candidate
/// pin) sit in `b`'s (the retrack target's) history? Exit 0/1 are the
/// well-defined true/false answer; anything else (a bad object, an
/// unrelated history with no shared root at all) is a genuine error, never
/// silently folded into `false` — [`review_base::classify_retrack`] (RS-U7)
/// needs the three-way distinction to tell `custom` (unrelated pin) apart
/// from "could not even ask".
pub fn is_ancestor(repo_root: &dyn GitRoot, a: &str, b: &str) -> Result<bool, ReviewGitError> {
    if !is_full_sha(a) {
        return Err(ReviewGitError::BadSha(a.to_string()));
    }
    if !is_full_sha(b) {
        return Err(ReviewGitError::BadSha(b.to_string()));
    }
    let output = user_git(repo_root.git_path(), ["merge-base", "--is-ancestor", a, b])
        .envs(crate::git::roots::alternates_env(repo_root))
        .output()
        .map_err(ReviewGitError::Spawn)?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(ReviewGitError::GitFailed {
            status: output.status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        }),
    }
}

/// `git update-ref refs/kbc/review/<id>/ps<n> <sha>`.
///
/// `review_id` / `ps_number` are daemon integers (Display → digits only);
/// `sha` must be a full 40-hex string (validated BEFORE spawn). Never
/// passes user text into the ref path or the sha position.
pub fn update_patchset_ref(
    repo_root: &dyn GitRoot,
    review_id: i64,
    ps_number: i64,
    sha: &str,
) -> Result<(), ReviewGitError> {
    if !is_full_sha(sha) {
        return Err(ReviewGitError::BadSha(sha.to_string()));
    }
    if review_id < 1 || ps_number < 1 {
        return Err(ReviewGitError::BadRef(format!(
            "review_id={review_id} ps_number={ps_number}"
        )));
    }
    // Re-verify the sha resolves as a commit in THIS repo before writing
    // the ref (injection-safe: sha is already full-hex).
    let verified = run_git(
        repo_root,
        &["rev-parse", "--verify", &format!("{sha}^{{commit}}")],
    )?;
    let verified = String::from_utf8_lossy(&verified).trim().to_string();
    if verified != sha {
        return Err(ReviewGitError::BadSha(sha.to_string()));
    }
    let refname = patchset_ref(review_id, ps_number);
    // argv: update-ref <refname> <sha> — both positions shape-validated.
    run_git(repo_root, &["update-ref", &refname, sha])?;
    Ok(())
}

/// RS-U6 — `git update-ref refs/kbc/review/<id>/ps<n>-base <sha>`: the
/// patchset's base-branch tip pin (README §5.4: every `base_tip_sha` has
/// its `ps<n>-base` ref). Same shape discipline as [`update_patchset_ref`]:
/// daemon integers for the name, a verified full sha for the value.
pub fn update_patchset_base_ref(
    repo_root: &dyn GitRoot,
    review_id: i64,
    ps_number: i64,
    sha: &str,
) -> Result<(), ReviewGitError> {
    if !is_full_sha(sha) {
        return Err(ReviewGitError::BadSha(sha.to_string()));
    }
    if review_id < 1 || ps_number < 1 {
        return Err(ReviewGitError::BadRef(format!(
            "review_id={review_id} ps_number={ps_number}"
        )));
    }
    let verified = run_git(
        repo_root,
        &["rev-parse", "--verify", &format!("{sha}^{{commit}}")],
    )?;
    if String::from_utf8_lossy(&verified).trim() != sha {
        return Err(ReviewGitError::BadSha(sha.to_string()));
    }
    let refname = patchset_base_ref(review_id, ps_number);
    run_git(repo_root, &["update-ref", &refname, sha])?;
    Ok(())
}

/// RS-U6 — a member clone's remotes as `(name, url)`, read from its own
/// config (`remote.<name>.url`; read-only). Empty when it has none.
pub fn member_remotes(repo_root: &dyn GitRoot) -> Vec<(String, String)> {
    let Ok(out) = run_git(repo_root, &["config", "--get-regexp", r"^remote\..*\.url$"]) else {
        return Vec::new();
    };
    let mut rows: Vec<(String, String)> = Vec::new();
    for line in String::from_utf8_lossy(&out).lines() {
        let Some((k, v)) = line.split_once(' ') else {
            continue;
        };
        let Some(name) = k
            .strip_prefix("remote.")
            .and_then(|r| r.strip_suffix(".url"))
        else {
            continue;
        };
        // First url wins (git's own rule for a multi-valued `url`).
        if !rows.iter().any(|(n, _)| n == name) {
            rows.push((name.to_string(), v.trim().to_string()));
        }
    }
    rows
}

/// RS-U6 — the full ref name `spec` DWIM-resolves to in a member clone
/// (`feature` → `refs/heads/feature`, `origin/x` → `refs/remotes/origin/x`),
/// via `rev-parse --symbolic-full-name` (read-only). `None` for a sha, an
/// expression, or anything ambiguous/unresolvable.
pub fn symbolic_full_name(repo_root: &dyn GitRoot, spec: &Revspec) -> Option<String> {
    let out = run_git(
        repo_root,
        &["rev-parse", "--symbolic-full-name", spec.as_str()],
    )
    .ok()?;
    let name = String::from_utf8_lossy(&out).trim().to_string();
    (name.starts_with("refs/") && !name.contains('\n')).then_some(name)
}

/// RS-U6 — a member clone's local branch names (`refs/heads/*`, short
/// form), read-only.
pub fn member_branches(repo_root: &dyn GitRoot) -> Vec<String> {
    run_git(
        repo_root,
        &["for-each-ref", "--format=%(refname:strip=2)", "refs/heads/"],
    )
    .map(|out| {
        String::from_utf8_lossy(&out)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect()
    })
    .unwrap_or_default()
}

/// RS-U6 — `refs/heads/<branch>`'s configured upstream as a full ref
/// (`refs/remotes/origin/main`, `refs/heads/dev`), via `for-each-ref
/// --format=%(upstream)` (read-only). `None` when unset or `branch` is not
/// a valid branch name.
pub fn branch_upstream(repo_root: &dyn GitRoot, branch: &str) -> Option<String> {
    let r = crate::review_store::url::RefName::branch(branch).ok()?;
    let out = run_git(
        repo_root,
        &["for-each-ref", "--format=%(upstream)", r.as_str()],
    )
    .ok()?;
    let up = String::from_utf8_lossy(&out).trim().to_string();
    (!up.is_empty() && !up.contains('\n')).then_some(up)
}

/// `git update-ref -d refs/kbc/review/<id>/ps<n>`.
pub fn delete_patchset_ref(
    repo_root: &dyn GitRoot,
    review_id: i64,
    ps_number: i64,
) -> Result<(), ReviewGitError> {
    if review_id < 1 || ps_number < 1 {
        return Err(ReviewGitError::BadRef(format!(
            "review_id={review_id} ps_number={ps_number}"
        )));
    }
    let refname = patchset_ref(review_id, ps_number);
    // -d is a fixed flag we control; refname is digits-only.
    let output = user_git(repo_root.git_path(), ["update-ref", "-d", &refname])
        .output()
        .map_err(ReviewGitError::Spawn)?;
    // Missing ref is fine (already GC'd / never written) — treat non-zero
    // as soft when stderr mentions "unable to resolve" / "no such ref".
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).to_lowercase();
        if stderr.contains("unable to resolve")
            || stderr.contains("no such")
            || stderr.contains("cannot lock ref")
            || stderr.contains("doesn't exist")
        {
            return Ok(());
        }
        return Err(ReviewGitError::GitFailed {
            status: output.status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(())
}

/// `git update-ref -d refs/kbc/pr/<n>`. `n` is a `u32` so Display is digits.
pub fn delete_pr_ref(repo_root: &dyn GitRoot, pr_number: u32) -> Result<(), ReviewGitError> {
    if pr_number < 1 {
        return Err(ReviewGitError::BadRef(format!("pr_number={pr_number}")));
    }
    let refname = pr_ref(pr_number);
    let output = user_git(repo_root.git_path(), ["update-ref", "-d", &refname])
        .output()
        .map_err(ReviewGitError::Spawn)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).to_lowercase();
        if stderr.contains("unable to resolve")
            || stderr.contains("no such")
            || stderr.contains("cannot lock ref")
            || stderr.contains("doesn't exist")
        {
            return Ok(());
        }
        return Err(ReviewGitError::GitFailed {
            status: output.status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(())
}

/// `git update-ref -d <refname>` for a RECONSTRUCTED ref name (never a
/// caller-supplied string) — the mechanics don't depend on which `KbcRef`
/// shape it came from, so [`delete_kbc_ref`]'s three newer variants share
/// this rather than growing three more near-duplicate `delete_*_ref` fns.
fn delete_ref_by_name(repo_root: &dyn GitRoot, refname: &str) -> Result<(), ReviewGitError> {
    let output = user_git(repo_root.git_path(), ["update-ref", "-d", refname])
        .output()
        .map_err(ReviewGitError::Spawn)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).to_lowercase();
        if stderr.contains("cannot lock ref") {
            // RS-U5 review fix (nit) — unlike "ref never existed" (the
            // other three tolerated cases below), this means something
            // else is HOLDING the ref right now: real contention, not a
            // benign no-op. Still treated as success (best-effort delete,
            // same as always), but no longer silently.
            tracing::warn!(
                refname = refname,
                "kb-code: delete_ref_by_name: cannot lock ref (contention)"
            );
            return Ok(());
        }
        if stderr.contains("unable to resolve")
            || stderr.contains("no such")
            || stderr.contains("doesn't exist")
        {
            return Ok(());
        }
        return Err(ReviewGitError::GitFailed {
            status: output.status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(())
}

/// Delete a reconstructed [`KbcRef`] (never a caller-supplied string).
pub fn delete_kbc_ref(repo_root: &dyn GitRoot, parsed: KbcRef) -> Result<(), ReviewGitError> {
    match &parsed {
        KbcRef::Pr { number } => delete_pr_ref(repo_root, *number),
        KbcRef::Patchset {
            review_id,
            ps_number,
        } => delete_patchset_ref(repo_root, *review_id, *ps_number),
        KbcRef::Prm { .. } | KbcRef::PatchsetBase { .. } | KbcRef::Hint { .. } => {
            delete_ref_by_name(repo_root, &parsed.as_refname())
        }
    }
}

/// RS-U7 — `git update-ref --stdin` in a WORK TREE (README D19): the ONE
/// sanctioned user-clone ref WRITE besides `checkout::switch_repo`
/// (`router.rs:163`'s own doc names that the sole prior exception — this
/// is the second). Every `delete` line is old-value-guarded with the sha
/// the caller observed, so the WHOLE transaction refuses atomically if a
/// concurrent `git fetch`/checkout in the same clone moved any of them —
/// never a partial, silently-wrong delete. `deletes` entries are
/// `(refname, old_sha)`; both were already produced by
/// [`list_kbc_refs`]/[`parse_kbc_ref`] (a reconstructed name, a sha read
/// straight off `for-each-ref`), never caller text.
pub fn delete_refs_transactional(
    repo_root: &dyn GitRoot,
    deletes: &[(String, String)],
) -> Result<(), ReviewGitError> {
    if deletes.is_empty() {
        return Ok(());
    }
    let mut tx = String::new();
    for (name, old) in deletes {
        if !is_full_sha(old) {
            return Err(ReviewGitError::BadSha(old.clone()));
        }
        tx.push_str(&format!("delete {name} {old}\n"));
    }
    run_git_stdin(repo_root, &["update-ref", "--stdin"], tx.into_bytes())?;
    Ok(())
}

/// RS-U7 — `git update-ref <ref> <new> ''` (README §10 step 5,
/// `export-legacy`): the explicit empty old-value asserts the ref does
/// NOT currently exist, so this is create-only by construction — never an
/// overwrite, even racily (a ref that appears between the caller's own
/// pre-scan and this call just fails this one line, exactly like an
/// already-existing one). Each candidate is applied independently (never
/// one atomic transaction): every ref is a standalone restoration, so one
/// already-existing name must never sink the rest of the batch. Returns
/// the refnames actually created.
pub fn create_only_refs(repo_root: &dyn GitRoot, candidates: &[(String, String)]) -> Vec<String> {
    let mut created = Vec::with_capacity(candidates.len());
    for (name, sha) in candidates {
        if !is_full_sha(sha) {
            continue;
        }
        let output = user_git(repo_root.git_path(), ["update-ref", name, sha, ""])
            .envs(crate::git::roots::alternates_env(repo_root))
            .output();
        if matches!(output, Ok(o) if o.status.success()) {
            created.push(name.clone());
        }
    }
    created
}

/// `run_git` with an stdin payload (`update-ref --stdin`'s transaction
/// script) — the one shape [`run_git`] itself doesn't support.
fn run_git_stdin(
    repo_root: &dyn GitRoot,
    args: &[&str],
    stdin: Vec<u8>,
) -> Result<Vec<u8>, ReviewGitError> {
    let output = user_git(repo_root.git_path(), args)
        .envs(crate::git::roots::alternates_env(repo_root))
        .stdin(stdin)
        .output()
        .map_err(ReviewGitError::Spawn)?;
    if !output.status.success() {
        return Err(ReviewGitError::GitFailed {
            status: output.status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(output.stdout)
}

/// `git for-each-ref` over the two daemon-owned prefixes. Prefixes are
/// hardcoded — not caller text. Each name is re-parsed via [`parse_kbc_ref`]
/// before it can be deleted.
///
/// RS-U5 review fix — this is the WORK-TREE-scoped lister (the pre-store
/// legacy path, `list_review_refs`/`gc_review_refs`'s fallback branch).
/// `parse_kbc_ref` now also recognises `prm/<n>`, `ps<n>-base` and
/// `hint/<repo_id>/<branch>` — all STORE-ONLY shapes (README §5.1/§5.3)
/// that must stay exactly as invisible to a work-tree scan as an
/// unparseable name always was, or the fallback path (required to be
/// byte-identical to its pre-RS-U5 behaviour) would start reporting AND
/// deleting a `-base` ref that happens to sit in `refs/kbc/review/`'s
/// prefix match (the other two shapes structurally can't: neither
/// `refs/kbc/prm/`/`refs/kbc/hint/` is a prefix of the two globs below).
/// Only `Pr`/`Patchset` — the two shapes this function ever produced
/// before the ref family grew — are kept.
pub fn list_kbc_refs(
    repo_root: &dyn GitRoot,
) -> Result<Vec<(KbcRef, String, String)>, ReviewGitError> {
    let out = run_git(
        repo_root,
        &[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/kbc/pr/",
            "refs/kbc/review/",
        ],
    )?;
    let text = String::from_utf8_lossy(&out);
    let mut rows = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (name, sha) = line.split_once(' ').unwrap_or((line, ""));
        let Some(parsed) = parse_kbc_ref(name) else {
            continue;
        };
        if !matches!(parsed, KbcRef::Pr { .. } | KbcRef::Patchset { .. }) {
            continue;
        }
        let refname = parsed.as_refname();
        rows.push((parsed, refname, sha.trim().to_string()));
        if rows.len() > MAX_KBC_REFS {
            return Err(ReviewGitError::GitFailed {
                status: -1,
                stderr: format!(
                    "refs/kbc/ listing is {0} refs; the cap is {MAX_KBC_REFS} — refused, not truncated",
                    rows.len()
                ),
            });
        }
    }
    Ok(rows)
}

/// `git rev-list --count <base>..<tip>` — both full shas.
pub fn commit_count(
    repo_root: &dyn GitRoot,
    base_sha: &str,
    tip_sha: &str,
) -> Result<u64, ReviewGitError> {
    if !is_full_sha(base_sha) || !is_full_sha(tip_sha) {
        return Err(ReviewGitError::BadSha(format!("{base_sha}..{tip_sha}")));
    }
    let revspec = format!("{base_sha}..{tip_sha}");
    let out = run_git(repo_root, &["rev-list", "--count", &revspec])?;
    let s = String::from_utf8_lossy(&out).trim().to_string();
    s.parse().map_err(|_| ReviewGitError::GitFailed {
        status: -1,
        stderr: format!("malformed rev-list --count output: {s:?}"),
    })
}

/// Blob oid of `path` at `tip_sha`, or empty string if the path is absent
/// (deleted file). Uses `git ls-tree <tip> -- <path>` so the path never
/// sits in a revspec position.
pub fn blob_sha_at(
    repo_root: &dyn GitRoot,
    tip_sha: &str,
    path: &str,
) -> Result<String, ReviewGitError> {
    if !is_full_sha(tip_sha) {
        return Err(ReviewGitError::BadSha(tip_sha.to_string()));
    }
    // Path is a pathspec after `--`; still reject traversal / control.
    safe_rel_path(path).map_err(|_| ReviewGitError::BadRef(path.to_string()))?;
    let out = run_git(repo_root, &["ls-tree", tip_sha, "--", path])?;
    let text = String::from_utf8_lossy(&out);
    // `<mode> <type> <sha>\t<path>`
    let line = text.lines().next().unwrap_or("");
    if line.is_empty() {
        return Ok(String::new());
    }
    let meta = line.split('\t').next().unwrap_or("");
    let sha = meta.split_whitespace().nth(2).unwrap_or("");
    if sha.len() == 40 && sha.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(sha.to_string())
    } else {
        Ok(String::new())
    }
}

/// Diff files between two shas (`base_sha..tip_sha`) via `history::diff_files`.
///
/// RS-U4 (S6) — a review read: runs in the review store once it is ready,
/// falling back to the member work tree (`GitCtx::read_with_fallback`).
pub fn files_changed(
    ctx: &GitCtx,
    base_sha: &str,
    tip_sha: &str,
) -> Result<Vec<crate::numstat::FileChange>, ReviewGitError> {
    if !is_full_sha(base_sha) || !is_full_sha(tip_sha) {
        return Err(ReviewGitError::BadSha(format!("{base_sha}..{tip_sha}")));
    }
    let range = format!("{base_sha}..{tip_sha}");
    ctx.read_with_fallback(|root| history::diff_files(root, "diff", &["-M", &range]))
        .map_err(Into::into)
}

/// `(git root, base sha, tip sha)`. The two shas are immutable; the root is in
/// the key because the answer also depends on it: a repository's own config
/// (`diff.renameLimit`, `diff.relative`) shapes the diff, and a configured
/// entry may be a subdirectory of its repository.
type PathsKey = (PathBuf, String, String);

/// Past this many estimated bytes the memo is cleared (a memo, not a store).
/// There is deliberately no small cap on the NUMBER of entries: a list with
/// more reviews than the cap would clear the memo on every request and always
/// run cold.
const PATHS_MEMO_MAX_BYTES: usize = 16 * 1024 * 1024;
/// A path list above this is answered but not remembered.
const PATHS_MEMO_ENTRY_MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Default)]
struct PathsMemo {
    map: HashMap<PathsKey, Arc<Vec<String>>>,
    bytes: usize,
}

impl PathsMemo {
    /// Estimated bytes of one entry, a little generous. Never zero, so the
    /// byte bound limits the entry count too.
    fn weigh(key: &PathsKey, paths: &[String]) -> usize {
        256 + key.0.as_os_str().len() + paths.iter().map(|p| p.len() + 48).sum::<usize>()
    }

    fn put(&mut self, key: PathsKey, paths: Arc<Vec<String>>) {
        let w = Self::weigh(&key, &paths);
        if w > PATHS_MEMO_ENTRY_MAX_BYTES || self.map.contains_key(&key) {
            return;
        }
        if self.bytes + w > PATHS_MEMO_MAX_BYTES {
            self.map.clear();
            self.bytes = 0;
        }
        self.bytes += w;
        self.map.insert(key, paths);
    }
}

static PATHS_MEMO: LazyLock<Mutex<PathsMemo>> = LazyLock::new(Default::default);

/// The post-change path of every file [`files_changed`] would list, in the
/// same order, without the line counts: one git process instead of two, and
/// none when this diff was already read from the same root.
///
/// Only a successful read is remembered, under the root that answered it
/// ([`PathsKey`]), so an error is always retried and a store that becomes
/// ready is asked itself. What a restart is needed for: a change of the git
/// configuration (rename detection) or of `refs/replace`. No lock is held
/// across the git call.
fn changed_paths(
    ctx: &GitCtx,
    base_sha: &str,
    tip_sha: &str,
) -> Result<Arc<Vec<String>>, ReviewGitError> {
    if !is_full_sha(base_sha) || !is_full_sha(tip_sha) {
        return Err(ReviewGitError::BadSha(format!("{base_sha}..{tip_sha}")));
    }
    ctx.read_with_fallback(|root| {
        let key = (
            root.git_path().to_path_buf(),
            base_sha.to_string(),
            tip_sha.to_string(),
        );
        if let Some(hit) = PATHS_MEMO
            .lock()
            .ok()
            .and_then(|m| m.map.get(&key).cloned())
        {
            return Ok(hit);
        }
        let range = format!("{base_sha}..{tip_sha}");
        let out = run_git(root, &["diff", "--name-status", "-z", "-M", &range])?;
        let mut paths: Vec<String> = crate::numstat::parse_name_status_z(&out)
            .into_iter()
            .map(|(_, _, path)| path)
            .collect();
        // `collect` can reuse the parser's larger allocation, which the
        // memo's weight would not see.
        paths.shrink_to_fit();
        let paths = Arc::new(paths);
        if let Ok(mut m) = PATHS_MEMO.lock() {
            m.put(key, paths.clone());
        }
        Ok(paths)
    })
}

/// How many of one review's viewed marks still hold: the path is in THIS
/// review's own diff and the marked blob is still the tip's. `read_blob` is
/// one git process per call, so it is asked only for a marked path of the
/// diff, never for the rest of it.
fn count_viewed(
    paths: &[String],
    viewed: &[ReviewViewedRow],
    mut read_blob: impl FnMut(&str) -> String,
) -> usize {
    if viewed.is_empty() {
        return 0;
    }
    let in_diff: HashSet<&str> = paths.iter().map(String::as_str).collect();
    viewed
        .iter()
        .filter(|v| in_diff.contains(v.path.as_str()) && read_blob(&v.path) == v.blob_sha)
        .count()
}

/// V80-M0 — the set of paths a diff touches, BOTH endpoints of a rename
/// (`FileChange::path` is the post-change name; `old_path` is `Some` only
/// on a rename/copy) — the `review_comments::review_comments` `in_diff`
/// caption's data source. Pure post-processing over [`files_changed`]'s
/// own rows, never a second matcher.
pub fn changed_path_set_from(files: &[crate::numstat::FileChange]) -> HashSet<String> {
    let mut set = HashSet::with_capacity(files.len() * 2);
    for f in files {
        set.insert(f.path.clone());
        if let Some(old) = &f.old_path {
            set.insert(old.clone());
        }
    }
    set
}

/// [`files_changed`] + [`changed_path_set_from`] in one call — the ONE
/// shell-out `review_comments::review_comments` needs for `in_diff`.
/// `review_distill` already computes its own `files` (for its `files_out`
/// block) and calls `changed_path_set_from` directly on that instead, so
/// it never shells a SECOND `git diff` for the same patchset.
pub fn changed_path_set(
    repo_root: &GitCtx,
    base_sha: &str,
    tip_sha: &str,
) -> Result<HashSet<String>, ReviewGitError> {
    Ok(changed_path_set_from(&files_changed(
        repo_root, base_sha, tip_sha,
    )?))
}

/// Default branch name — same signal `/api/branches` uses
/// ([`crate::git::default_branch`]: `refs/remotes/origin/HEAD`, else
/// `GitRepo::head_info().branch`). Falls back to `"main"` when both
/// miss (detached/unborn, no origin HEAD).
pub fn default_base_ref(repo_root: &Path) -> String {
    match GitRepo::open(repo_root) {
        Ok(git) => crate::git::default_branch(&git).unwrap_or_else(|| "main".to_string()),
        Err(_) => "main".to_string(),
    }
}

// --- V76-R1a — the start-pr base ladder (explicit > merge-base > local-default) --

/// V76-R1a — the stale-mirror WARNING threshold. When `start-pr` is called
/// WITHOUT `--base` and the mirror's LOCAL default branch is behind the
/// just-fetched remote default by MORE than this many commits, the route
/// attaches a `stale-mirror` warning to the envelope, so the operator sees
/// that ps1 was based on a merge-base they never looked at. 50 is a
/// judgment call, not a measurement: a mirror a handful of commits behind is
/// the ordinary case (the merge-base default handles it correctly), a mirror
/// MONTHS behind is the incident this unit fixes.
///
/// RS-U6 removed the 409 this used to raise — ps1 is now based on the
/// freshly fetched remote tip either way, so a stale local default no longer
/// changes the diff. Only the warning survives.
pub const STALE_MIRROR_BEHIND_LIMIT: u64 = 50;

/// What fed ps1's `base_sha` on a `start-pr` review — reported on the
/// `POST /api/reviews/pr` envelope as `base_source` and merged into the
/// stored `pr_meta_json` snapshot when that snapshot exists (see
/// [`create_review_pr_value`]'s doc for why it is not its own column and
/// what that means when GitHub enrichment is unavailable).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseSource {
    /// `--base` was given (or `base_ref` rode the POST body).
    Explicit,
    /// No `--base`: ps1's base is the merge-base of the PR head against
    /// the freshly-fetched `refs/remotes/origin/<default>`.
    MergeBase,
    /// No `--base` and no usable remote default (no `origin` remote, the
    /// fetch failed, or the remote lacks the branch): the pre-V76
    /// behaviour, the mirror's LOCAL default branch.
    LocalDefault,
}

impl BaseSource {
    pub fn as_str(self) -> &'static str {
        match self {
            BaseSource::Explicit => "explicit",
            BaseSource::MergeBase => "merge-base",
            BaseSource::LocalDefault => "local-default",
        }
    }
}

/// `git config --get remote.origin.url` exits 1 when the key is unset, so
/// this is exactly "the repo has an `origin` remote configured".
fn has_origin_remote(repo_root: &dyn GitRoot) -> bool {
    run_git(repo_root, &["config", "--get", "remote.origin.url"]).is_ok()
}

/// `git fetch origin +refs/heads/<branch>:refs/remotes/origin/<branch>` —
/// refresh the ONE remote-tracking ref the merge-base rung needs. An
/// explicit refspec (rather than a bare `git fetch origin <branch>`) so the
/// remote-tracking ref updates regardless of the repo's configured fetch
/// refspec. `branch` is a validated [`Revspec`]; a `:` can never appear in a
/// real branch name, so its presence here is refused outright rather than
/// handed to git's refspec parser. The branch is whatever the ladder settled
/// on — the PR's own target when the forge named one, else the default
/// branch — NOT necessarily the default.
fn fetch_remote_base(repo_root: &dyn GitRoot, branch: &Revspec) -> Result<(), ReviewGitError> {
    fetch_remote_base_with(repo_root, branch, crate::github::WORK_TREE_FETCH_TIMEOUT)
}

/// [`fetch_remote_base`] with an explicit deadline: bounded, in its own
/// process group, prompts off (see [`crate::github::run_git_bounded`]) — the
/// start-pr fallback used to run a bare `Command` here with no deadline at
/// all, so a stalled remote held the job (and `repo_guard`) for hours.
pub(crate) fn fetch_remote_base_with(
    repo_root: &dyn GitRoot,
    branch: &Revspec,
    timeout: std::time::Duration,
) -> Result<(), ReviewGitError> {
    use crate::github::{fetch_origin_ref, BoundedGitError};
    let b = branch.as_str();
    if b.contains(':') {
        return Err(ReviewGitError::BadRef(b.to_string()));
    }
    fetch_origin_ref(
        repo_root.git_path(),
        crate::git::roots::alternates_env(repo_root),
        &format!("refs/heads/{b}"),
        &format!("refs/remotes/origin/{b}"),
        timeout,
    )
    .map_err(|e| match e {
        BoundedGitError::Spawn(io) => ReviewGitError::Spawn(io),
        BoundedGitError::Failed { status, stderr } => ReviewGitError::GitFailed { status, stderr },
        BoundedGitError::Timeout(d) => ReviewGitError::Timeout { secs: d.as_secs() },
    })
}

/// `git rev-list --left-right --count <local>...<remote>` → `(ahead,
/// behind)` of the LOCAL branch of the same name against the fetched remote
/// tip. Both endpoints are validated full shas, so the interpolated range
/// token can only ever be `<hex>...<hex>`.
/// Both endpoints are validated full shas, so the interpolated range token
/// can only ever be `<hex>...<hex>`.
fn ahead_behind(
    repo_root: &dyn GitRoot,
    local_sha: &str,
    remote_sha: &str,
) -> Result<(u64, u64), ReviewGitError> {
    if !is_full_sha(local_sha) || !is_full_sha(remote_sha) {
        return Err(ReviewGitError::BadSha(format!(
            "{local_sha}...{remote_sha}"
        )));
    }
    let range = format!("{local_sha}...{remote_sha}");
    let out = run_git(repo_root, &["rev-list", "--left-right", "--count", &range])?;
    let text = String::from_utf8_lossy(&out);
    let mut parts = text.split_whitespace();
    let ahead = parts
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| ReviewGitError::GitFailed {
            status: -1,
            stderr: format!("malformed rev-list --left-right --count output: {text:?}"),
        })?;
    let behind = parts
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| ReviewGitError::GitFailed {
            status: -1,
            stderr: format!("malformed rev-list --left-right --count output: {text:?}"),
        })?;
    Ok((ahead, behind))
}

/// The PR's target could not be used as ps1's base — the forge did not name
/// one, or the one it named could not be fetched. `assumed` is the branch ps1
/// is actually based on; `why` says which of the two it was. Reuses the
/// chain's own [`crate::review_base::warn::PR_TARGET_ASSUMED`] code (the
/// store path's rung-4 code) so one vocabulary covers both paths, and never
/// a new one: an operator reading either path learns the same thing.
fn pr_target_assumed(assumed: &str, why: &str) -> BaseWarningOut {
    crate::review_base::warning(
        crate::review_base::warn::PR_TARGET_ASSUMED,
        format!(
            "the PR's target branch could not be used as the base ({why}); ps1 is based on \
             {assumed:?} — pass --base <branch> (or retrack) if the PR targets something else"
        ),
    )
}

/// V76-R1a — the `start-pr` base ladder: **explicit > the PR's own target
/// (README §6 rung 2, the forge API's `base.ref`) > merge-base against the
/// default branch > local-default**, for a repo whose review store is NOT
/// ready yet (the pre-store fallback; a ready store runs `review_base`'s
/// resolution chain and capture instead). Returns the `base_ref` to store on
/// the review row, the [`BaseSource`] for the envelope, and `warnings[]`.
/// Spawns git — call it from the blocking pool.
///
/// - `explicit` (`--base`) wins outright and is validated exactly as before.
/// - `forge_base_ref` is the PR's target as the FORGE reported it — already
///   read by the caller (`github.get_pull`, the same call the store path
///   makes and the same answer `pr_enrichment` reuses, so the fallback costs
///   no second round trip). It is the chain's FORGE rung, not a user
///   `--base`: the stored `base_ref` is `refs/remotes/origin/<target>`, which
///   reads back as `track(<target>)` with `set_by=auto` (D15 retarget-follow
///   and D18's auto-close keep working) — never as a `user` pin. The head's
///   own branch is never an answer, exactly as in
///   [`crate::review_base::resolve_pr_base`].
/// - Whichever branch the ladder settles on is FETCHED first (`git fetch
///   origin +refs/heads/<b>:refs/remotes/origin/<b>`), so ps1's `base_sha`
///   is the merge-base of the PR head against the FRESH remote tip, never
///   the mirror's local branch. The candidates are tried best-first (the
///   target, then the default branch), so a target that cannot be fetched
///   falls through to the default rung exactly as it did before the forge
///   rung existed.
/// - RS-U6: the old stale-mirror REFUSAL is gone — the base above already
///   comes from the freshly fetched remote tip, so a stale local branch no
///   longer affects the diff. It is reported as a `stale-mirror` WARNING
///   instead (design-general "Envelopes"), and the 409 URN is no longer
///   produced on the wire at all.
/// - When the PR's TARGET was known but is not what ps1 ended up based on
///   (unusable name, the PR's own head branch, an unfetchable branch), or
///   when the forge named no target at all, the envelope carries a
///   `pr-target-assumed` WARNING naming both. Basing a PR on a branch it
///   does not target is the one degradation that must never be silent. A
///   repo with no `origin` remote, or no candidate that could be fetched,
///   still degrades to the pre-V76 answer (the mirror's local default
///   branch) with `base_source: local-default`.
pub fn start_pr_base(
    repo_root: &dyn GitRoot,
    explicit: Option<&str>,
    forge_base_ref: Option<&str>,
    pr_head_branch: Option<&str>,
) -> Result<(String, BaseSource, Vec<BaseWarningOut>), ApiError> {
    if let Some(b) = explicit {
        reject_user_ref(b)?;
        return Ok((b.to_string(), BaseSource::Explicit, vec![]));
    }
    let local_default = default_base_ref(repo_root.git_path());
    let mut warnings = Vec::new();
    // README §6 rung 2 — the forge named a target and it is usable as a
    // base. Anything else (no answer, a name this crate's validator refuses,
    // or the PR's own head branch) falls through to the default branch.
    let target = forge_base_ref
        .map(str::trim)
        .filter(|b| crate::review_base::valid_branch_name(b))
        .filter(|b| Some(*b) != pr_head_branch)
        .map(str::to_string);
    // The candidates, best first: the PR's target, then the default branch.
    // A target that cannot be FETCHED is not the end of the ladder — the
    // default branch may still be, exactly as it was before the forge rung
    // existed — so this is a loop and not an early return.
    let mut candidates: Vec<&str> = Vec::with_capacity(2);
    if let Some(t) = target.as_deref() {
        candidates.push(t);
    }
    if !candidates.contains(&local_default.as_str()) {
        candidates.push(&local_default);
    }
    if target.is_none() {
        warnings.push(pr_target_assumed(
            &local_default,
            "the forge did not name a usable target branch",
        ));
    }
    if !has_origin_remote(repo_root) {
        return Ok((local_default, BaseSource::LocalDefault, warnings));
    }
    for candidate in candidates {
        // A branch name this crate's own validator cannot carry never
        // reaches a fetch argv.
        let Ok(branch) = parse_user_ref(candidate) else {
            continue;
        };
        if fetch_remote_base(repo_root, &branch).is_err() {
            if target.as_deref() == Some(candidate) {
                warnings.push(pr_target_assumed(
                    &local_default,
                    &format!("origin/{candidate} could not be fetched"),
                ));
            }
            continue;
        }
        let remote_ref = format!("refs/remotes/origin/{}", branch.as_str());
        let Ok(remote_spec) = parse_user_ref(&remote_ref) else {
            continue;
        };
        let Ok(remote_sha) = resolve_commit_sha(repo_root, &remote_spec) else {
            continue;
        };
        let local_ref = format!("refs/heads/{}", branch.as_str());
        if let Ok(local_spec) = parse_user_ref(&local_ref) {
            if let Ok(local_sha) = resolve_commit_sha(repo_root, &local_spec) {
                if let Ok((ahead, behind)) = ahead_behind(repo_root, &local_sha, &remote_sha) {
                    if behind > STALE_MIRROR_BEHIND_LIMIT {
                        warnings.push(crate::review_base::warning(
                            crate::review_base::warn::STALE_MIRROR,
                            format!(
                                "the local {branch:?} branch is {behind} commits behind the \
                                 fetched origin/{branch} ({ahead} ahead); ps1 is based on the \
                                 fetched origin/{branch}, not the local branch"
                            ),
                        ));
                    }
                }
            }
        }
        return Ok((remote_ref, BaseSource::MergeBase, warnings));
    }
    Ok((local_default, BaseSource::LocalDefault, warnings))
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn short_sha(sha: &str) -> String {
    sha.chars().take(12).collect()
}

/// V4.C2 — every `review.changed` emission carries an additive `reason`
/// (`patchset` | `meta` | `deleted` | `verdict` | `pr_bound` |
/// `pr_refreshed` — PRR-R8 adds the last one). Existing consumers ignore
/// unknown fields. `pub(crate)` (PRR-R8) — `review_sweep` reuses this
/// rather than a second `review.changed` composition, so the event shape
/// can never drift between the two emitters.
pub(crate) fn emit_review_changed(
    bus: &EventBus,
    review_id: i64,
    repo: &str,
    reason: &str,
    deleted: bool,
) {
    let mut body = serde_json::json!({
        "review_id": review_id,
        "repo": repo,
        "reason": reason,
    });
    if deleted {
        body["deleted"] = serde_json::json!(true);
    }
    bus.emit("review.changed", body);
}

/// Wire verdict block + `verdict_stale`. Stale iff a verdict is set
/// AND `verdict_ps < latest_ps`. False when there is no verdict or no
/// newer patchset.
///
/// `pub(crate)` — CT-E7's `review_distill` reuses this so the distill
/// document's verdict block is byte-identical to `get_review`'s.
pub(crate) fn verdict_block(
    review: &ReviewRow,
    latest_ps: Option<i64>,
) -> (serde_json::Value, bool) {
    let Some(state) = review.verdict.as_deref() else {
        return (serde_json::Value::Null, false);
    };
    let stale = match (review.verdict_ps, latest_ps) {
        (Some(vp), Some(lp)) => vp < lp,
        _ => false,
    };
    (
        serde_json::json!({
            "state": state,
            "note": review.verdict_note,
            "at": review.verdict_at,
            "ps": review.verdict_ps,
        }),
        stale,
    )
}

/// RS-U7 (D20) — a SECOND, additive verdict signal alongside
/// [`verdict_block`]'s `verdict_stale`: `true` iff a verdict is set, a
/// later patchset exists (`verdict_ps < latest_ps`, [`verdict_block`]'s own
/// staleness condition), AND that later patchset carries the SAME tip —
/// i.e. only the BASE moved (a `retrack`/`base-moved` capture), the diff's
/// CONTENT didn't. `verdict_stale`'s own definition is untouched (this
/// function changes no existing behaviour; a caller that ignores it sees
/// byte-identical output) — design-general.md's "Verdicts" section
/// documents the same fact ("a later patchset with the same tip sets
/// `verdict_scope_changed=true` instead [of stale]"), but RS-U6 shipped
/// only the tip-agnostic `verdict_stale`, so this is surfaced as a NEW
/// field rather than a change to `verdict_block`'s tuple, keeping every
/// existing call site (list rows, distill, sweep, inbox) untouched.
/// `verdict_tip` / `latest_tip` are the two patchsets' OWN `tip_sha` —
/// callers that already loaded the patchset list (`get_review`, retrack's
/// own response) pass them through with no extra query.
pub(crate) fn verdict_scope_changed(
    review: &ReviewRow,
    latest_ps: Option<i64>,
    verdict_tip: Option<&str>,
    latest_tip: Option<&str>,
) -> bool {
    let (Some(vp), Some(lp)) = (review.verdict_ps, latest_ps) else {
        return false;
    };
    if vp >= lp {
        return false;
    }
    match (verdict_tip, latest_tip) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// PRR-R4 — the R2-leftover additive fields every review READ surface
/// (`GET /api/reviews`, `GET /api/reviews/{id}`) gains: the PR binding
/// (parsed `pr_meta`, not the raw JSON string), the artifact hint pair
/// (flat `artifact_hint_kb`/`artifact_hint_id`, matching `patch_review`'s
/// own response shape rather than a nested object), and a cheap report
/// summary (`has_report` + `report_risk_score`, the LATTER a bare parse of
/// the stored `report_json` blob's own `risk_score` key — never a
/// re-computation of `GET /reviews/{id}/risk`'s live composite, and never a
/// daemon-authored verdict of its own: whatever value is there is exactly
/// what the report's author already wrote). Every key here is NEW; nothing
/// existing is touched, so a pre-R4 consumer parsing this JSON is
/// unaffected by these fields' presence.
fn pr_binding_and_report_fields(
    binding: &ReviewPrBinding,
    report: &ReviewReport,
) -> serde_json::Value {
    let pr_meta: Option<serde_json::Value> = binding
        .pr_meta_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok());
    let has_report = report.report_json.is_some();
    let report_risk_score = report
        .report_json
        .as_deref()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        .and_then(|v| v.get("risk_score").cloned())
        .unwrap_or(serde_json::Value::Null);
    serde_json::json!({
        "pr_number": binding.pr_number,
        "pr_repo_slug": binding.pr_repo_slug,
        "pr_head_sha": binding.pr_head_sha,
        "pr_meta": pr_meta,
        "pr_meta_fetched_at": binding.pr_meta_fetched_at,
        "artifact_hint_kb": binding.artifact_hint_kb,
        "artifact_hint_id": binding.artifact_hint_id,
        "has_report": has_report,
        "report_risk_score": report_risk_score,
    })
}

/// The stored report's OWN `risk_score` key, as a NUMBER — `pub(crate)` so
/// `review_doc::routes`'s `{{risk_score}}` render placeholder (V73-K5, gap
/// 6) sources it the same way [`pr_binding_and_report_fields`] does,
/// rather than a second hand-rolled parse of `report_json` that could
/// drift from it. Deliberately narrower than that function's own
/// `report_risk_score` field: this one is for a render PLACEHOLDER, which
/// needs an arithmetic value to print, not an arbitrary JSON value to pass
/// through — a non-numeric `risk_score` (e.g. a string) degrades to `None`
/// here rather than a display artifact.
pub(crate) fn report_risk_score_numeric(report_json: Option<&str>) -> Option<f64> {
    report_json
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        .and_then(|v| v.get("risk_score").and_then(serde_json::Value::as_f64))
}

/// When a PR-bound review has no stored `pr_meta`, surface a typed
/// `pr_meta_unavailable_reason` so the Room header can say why. Computed
/// at read time — never persisted.
///
/// Asking for the credentials can start `gh`, so it happens only when one of
/// `rows` needs the text.
async fn attach_live_pr_meta_reasons(
    state: &SharedState,
    repo: &crate::config::RepoEntry,
    rows: &mut [serde_json::Value],
    gh: crate::review_store::GhCli,
) {
    let needs_reason = |row: &serde_json::Value| {
        let pr_bound = row.get("pr_number").map(|v| !v.is_null()).unwrap_or(false);
        let meta_missing = row.get("pr_meta").map(|v| v.is_null()).unwrap_or(true);
        pr_bound && meta_missing
    };
    if !rows.iter().any(needs_reason) {
        return;
    }
    let reason = if forge_credentials_for_display(state, repo, gh).await {
        crate::github::PrMetaUnavailable::not_found(
            "PR metadata was not stored at bind time (GitHub returned 404 or the fetch failed)",
        )
    } else {
        crate::github::PrMetaUnavailable::no_credentials()
    };
    let Ok(reason) = serde_json::to_value(reason) else {
        return;
    };
    for row in rows.iter_mut().filter(|r| needs_reason(r)) {
        row["pr_meta_unavailable_reason"] = reason.clone();
    }
}

/// Would [`forge_ctx`] find a credential for `repo`? The answer of a store is
/// reused for a few minutes ([`crate::review_store::ReviewStores::forge_answer`]),
/// so this is for a text on the screen ONLY: whoever reads the forge takes
/// [`forge_ctx`], which resolves the credential and checks its account (D12)
/// on every call.
async fn forge_credentials_for_display(
    state: &SharedState,
    repo: &crate::config::RepoEntry,
    gh: crate::review_store::GhCli,
) -> bool {
    let client = ambient(state).with_cli_token(None);
    match look_up_forge_store(state, repo).await {
        // `forge_ctx` fails closed here: a client bound to nothing.
        Err(_) => false,
        Ok(None) => client.has_credentials(),
        Ok(Some((handle, row))) => {
            let stores = &state.review_stores;
            if let Some(yes) = row
                .as_ref()
                .and_then(|r| stores.forge_answer(r, &repo.name))
            {
                return yes;
            }
            let (client, _) =
                github_with_gh_cli_warned(state, client, &handle, &repo.name, gh).await;
            let yes = client.has_credentials();
            if let Some(r) = &row {
                stores.keep_forge_answer(r, &repo.name, yes);
            }
            yes
        }
    }
}

/// Splice [`pr_binding_and_report_fields`]'s keys into an existing review
/// JSON object in place — `list_reviews`/`get_review` build their base
/// shape via the `json!` macro (a `serde_json::Value::Object`), so this
/// just extends that map rather than requiring every call site to
/// hand-merge two objects.
fn merge_pr_binding_and_report_fields(
    value: &mut serde_json::Value,
    binding: &ReviewPrBinding,
    report: &ReviewReport,
) {
    if let (serde_json::Value::Object(dst), serde_json::Value::Object(src)) =
        (value, pr_binding_and_report_fields(binding, report))
    {
        dst.extend(src);
    }
}

const VERDICT_STATES: &[&str] = &["comment", "approve", "request-changes"];

/// `pub(crate)` (V70-R) so [`crate::review_findings::compose_review_route`]
/// can validate a `compose` body's optional review-level verdict with the
/// SAME rule [`put_verdict`] enforces, rather than a second copy of
/// [`VERDICT_STATES`].
pub(crate) fn parse_verdict_state(s: &str) -> Result<(), ApiError> {
    if VERDICT_STATES.contains(&s) {
        Ok(())
    } else {
        Err(ApiError::bad_request(format!(
            "verdict state must be comment|approve|request-changes, got {s:?}"
        )))
    }
}

// --- capture core ----------------------------------------------------------

/// Capture a patchset for `review` in the MEMBER clone — the pre-store
/// fallback (README §10 step 1: until a repo's review store is `ready`,
/// capture is exactly today's work-tree behaviour). Returns the new (or,
/// when nothing was minted, the latest) patchset row.
///
/// RS-U6: the merge-base is computed FIRST and dedup is on the
/// `(tip, merge-base)` PAIR (README D13), through the one capture
/// primitive [`crate::review_base::capture::capture_at`];
/// `skip_if_same = false` keeps the old always-mint behaviour (review
/// creation, `snapshot --force`). A ready store captures through
/// [`crate::review_base::capture::StoreCtx`] instead and never writes the
/// user clone.
pub fn capture_patchset(
    store: &Store,
    bus: &EventBus,
    repo_root: &dyn GitRoot,
    review: &ReviewRow,
    max_patchsets: u32,
    skip_if_same: bool,
) -> Result<ReviewPatchsetRow, ReviewGitError> {
    capture_patchset_outcome(store, bus, repo_root, review, max_patchsets, !skip_if_same)
        .map(|o| o.ps)
}

/// [`capture_patchset`], returning the full outcome (`minted`, `kind`).
pub fn capture_patchset_outcome(
    store: &Store,
    bus: &EventBus,
    repo_root: &dyn GitRoot,
    review: &ReviewRow,
    max_patchsets: u32,
    force: bool,
) -> Result<CaptureOutcome, ReviewGitError> {
    let tip_sha = resolve_commit_sha(repo_root, &parse_user_ref(&review.head_ref)?)?;
    let base_resolved = resolve_commit_sha(repo_root, &parse_user_ref(&review.base_ref)?)?;
    crate::review_base::capture::capture_at(
        store,
        bus,
        repo_root,
        review,
        &tip_sha,
        &base_resolved,
        false,
        &CaptureOpts {
            force,
            kind_hint: None,
        },
        max_patchsets,
    )
}

// --- RS-U6 — store-mode plumbing -------------------------------------------

fn join_error(e: tokio::task::JoinError) -> ApiError {
    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

/// A store refusal (seeding, locked by another daemon) as an [`ApiError`]
/// (RFC 7807 `urn:kb:errors:store-*`).
pub(crate) fn store_refusal_error(r: crate::review_store::StoreRefusal) -> ApiError {
    use crate::review_store::StoreUnavailable as U;
    match r.0 {
        U::Seeding => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            format!(
                "the review store for this repo is seeding; retry in {}s",
                crate::review_store::SEEDING_RETRY_AFTER_SECS
            ),
        )
        .with_problem_type(crate::review_store::URN_STORE_SEEDING),
        U::LockedElsewhere => ApiError::new(
            StatusCode::CONFLICT,
            "the review store is held by another kb-code daemon",
        )
        .with_problem_type("urn:kb:errors:store-locked"),
        // A5-5: a store that could not be classified right now (git probe
        // could not run, DB read failed) refuses the write retryably; the
        // write never falls through to the user clone.
        U::Error { .. } => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            format!(
                "the review store could not be checked right now; retry in {}s",
                crate::review_store::SEEDING_RETRY_AFTER_SECS
            ),
        )
        .with_problem_type("urn:kb:errors:store-error"),
        other => ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("review store unavailable: {}", other.code()),
        )
        .with_problem_type("urn:kb:errors:store-error"),
    }
}

/// RS-U6 — mutation admission (README §10 steps 1–2): `Some(handle)` when
/// the repo's review store is ready (and this member imported) — capture
/// runs in the store; `None` = today's work-tree behaviour; a seeding
/// store refuses with 503 `store-seeding`.
pub(crate) async fn admit_store(
    state: &SharedState,
    repo: &str,
) -> Result<Option<crate::review_store::StoreHandle>, ApiError> {
    let st = state.clone();
    let name = repo.to_string();
    crate::review_jobs::spawn_blocking_tracked(move || {
        st.review_stores.admit_mutation(&st.store, &name)
    })
    .await
    .map_err(join_error)?
    .map_err(store_refusal_error)
}

/// RS-U6 review fix — the git root a review WRITE path must use for
/// `repo_name`: the store when a mutation is admitted against it, the
/// user work tree otherwise.
///
/// Resolved through [`crate::review_store::ReviewStores::admit_mutation`]
/// — the crate's ONE verdict on "is this repo's store usable for a
/// write", and the same one capture runs ([`admit_store`], and the
/// auto-capture worker). Asking [`GitCtx::is_fallback`] instead reads
/// only `review_stores.state == "ready"` plus the member-import flag and
/// never consults `unavailable_reason()`, so a `Disabled` store (or
/// `GitTooOld`) still resolved to the STORE here while capture — which
/// DOES consult it — had minted the patchset ref into the user clone.
/// Delete/GC then swept a store that never held the ref and dropped the
/// row, stranding the clone's `refs/kbc/review/<id>/ps<n>` forever, with
/// reads and writes resolving to two different roots for one repo.
///
/// A refusal (seeding, or held by another daemon) is PROPAGATED, never
/// folded into "no store": treating it as `Ok(None)` here would
/// re-create exactly that split. The legacy work tree is therefore taken
/// exactly when `admit_mutation` says there is no usable store.
struct WriteRoot {
    /// The admitted store — `Some` exactly when a store root was admitted.
    store: Option<StoreRoot>,
    /// The member's user clone, the root on the no-store branch.
    work: WorkTreeRoot,
    /// The admitted store's row id — the `ops` lock key, and `None` when
    /// there is no store (nothing to serialize against).
    store_id: Option<i64>,
}

impl WriteRoot {
    fn primary(&self) -> &dyn GitRoot {
        match &self.store {
            Some(s) => s,
            None => &self.work,
        }
    }

    /// Whether a store was actually admitted — the only condition under
    /// which a store-wide ref namespace applies.
    fn store_primary(&self) -> bool {
        self.store.is_some()
    }

    /// This root's store `ops` lock, or `None` on the legacy work-tree
    /// branch. Keyed off the admitted handle's own id, never a re-lookup
    /// that could name a different store.
    fn ops_lock(
        &self,
        review_stores: &crate::review_store::ReviewStores,
    ) -> Option<Arc<tokio::sync::Mutex<()>>> {
        self.store_id.map(|id| review_stores.ops_lock(id))
    }
}

/// [`WriteRoot`] for `repo_name` — see its doc for why the write paths
/// ask [`crate::review_store::ReviewStores::admit_mutation`] and not
/// `GitCtx`.
fn admit_write_root(
    review_stores: &crate::review_store::ReviewStores,
    store: &Store,
    repo_name: &str,
    work: WorkTreeRoot,
) -> Result<WriteRoot, ApiError> {
    let handle = review_stores
        .admit_mutation(store, repo_name)
        .map_err(store_refusal_error)?;
    Ok(match handle {
        Some(h) => WriteRoot {
            store: Some(StoreRoot::from_handle(&h)),
            work,
            store_id: Some(h.id),
        },
        None => WriteRoot {
            store: None,
            work,
            store_id: None,
        },
    })
}

pub(crate) fn store_member(state: &SharedState, repo: &str) -> Result<Member, ApiError> {
    state
        .review_stores
        .repo(repo)
        .map(|r| Member {
            id: r.id,
            name: r.name.clone(),
            root: r.root.clone(),
        })
        .ok_or_else(|| ApiError::not_found(format!("unknown repo: {repo}")))
}

/// Run `f` against a [`StoreCtx`] on the blocking pool.
pub(crate) async fn with_store_ctx<T, F>(
    state: &SharedState,
    handle: crate::review_store::StoreHandle,
    member: Member,
    f: F,
) -> Result<T, ApiError>
where
    T: Send + 'static,
    F: FnOnce(&StoreCtx<'_>) -> T + Send + 'static,
{
    let st = state.clone();
    crate::review_jobs::spawn_blocking_tracked(move || {
        let ctx = StoreCtx {
            rs: &st.review_stores,
            store: &st.store,
            bus: &st.bus,
            handle: &handle,
            member,
            max_patchsets: st.review.max_patchsets,
        };
        f(&ctx)
    })
    .await
    .map_err(join_error)
}

/// RS-U6 — the additive `base{…}` block + `warnings[]` for a stored review
/// (README §12). A legacy row is classified ON READ ([`effective_base`] →
/// `legacy_spec`) and nothing is written. Blocking.
pub(crate) fn review_base_block(
    store: &Store,
    review: &ReviewRow,
    root: &Path,
    merge_base: Option<&str>,
) -> (ReviewBaseOut, Vec<BaseWarningOut>) {
    let base_row = store.get_review_base(review.id).ok().flatten();
    let binding = store
        .get_review_pr_binding(review.id)
        .ok()
        .flatten()
        .unwrap_or_default();
    let meta_base: Option<String> = binding
        .pr_meta_json
        .as_deref()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        .and_then(|v| {
            v.get("base_ref")
                .and_then(|b| b.as_str())
                .map(str::to_string)
        });
    let mapped = read_mapped_remotes(store, &review.repo, root);
    let status = BaseStatus::parse(base_row.as_ref().and_then(|b| b.base_status.as_deref()));
    let set_by = base_row
        .as_ref()
        .map(|b| b.base_set_by.clone())
        .unwrap_or_else(|| "legacy".into());
    let class = effective_base(
        &review.base_ref,
        base_row.as_ref().and_then(|b| b.base_mode.as_deref()),
        base_row.as_ref().and_then(|b| b.base_branch.as_deref()),
        base_row.as_ref().and_then(|b| b.base_member),
        &set_by,
        status.source.as_deref(),
        pr_of_head(&review.head_ref).is_some(),
        meta_base.as_deref(),
        &mapped,
    );
    (
        base_out(&class.effective, &set_by, &status, merge_base),
        class.warnings,
    )
}

/// [`review_base_block`] from async context.
async fn review_base_block_async(
    state: &SharedState,
    review: &ReviewRow,
    root: &Path,
    merge_base: Option<String>,
) -> (ReviewBaseOut, Vec<BaseWarningOut>) {
    let review = review.clone();
    let root = root.to_path_buf();
    state
        .store
        .run_blocking(move |store| review_base_block(store, &review, &root, merge_base.as_deref()))
        .await
}

/// RS-U6 — the api slot's `gh-cli` rung (README §8, D12): when no
/// file/env token is configured and the review store's forge is GitHub
/// with an `auto`/`gh-cli` credential, the daemon's own `gh` login answers
/// GETs (pinned `gh_user`, the store's recorded account). Held in memory
/// for this request only; never logged, never persisted. A
/// `credential-account-mismatch` is dropped here — callers that can carry
/// a warning use [`github_with_gh_cli_warned`].
#[allow(dead_code)] // the no-warning form, kept for RS-U7/U10b callers
pub(crate) async fn github_with_gh_cli(
    state: &SharedState,
    github: crate::github::GithubClient,
    handle: &crate::review_store::StoreHandle,
    repo_name: &str,
) -> crate::github::GithubClient {
    github_with_gh_cli_warned(
        state,
        github,
        handle,
        repo_name,
        crate::review_store::GhCli::from_process_env(),
    )
    .await
    .0
}

/// [`github_with_gh_cli`] with an explicit `gh` and the D12 surface.
///
/// A store BOUND to a gh account — `gh_user` pinned, or a `cred_account`
/// recorded — is the same `bound` predicate the fetch ladder uses
/// ([`crate::review_store::cred::resolve_fetch_credential`]). For such a
/// store an ambient token (`[github] token_file`, `KB_CODE_GITHUB_TOKEN`)
/// is not a rung at all: the daemon FETCHES as the pinned account and must
/// not READ the forge as somebody else, so the ambient short-circuit does
/// not fire and the request resolves through the store's own gh-cli
/// credential alone. Every way that credential can fail to appear — a
/// different account answering (`credential-account-mismatch`), gh missing,
/// gh logged out, a locked keyring, a refused scope — is a WARNING naming
/// the [`FailureClass`](crate::review_store::FailureClass), never a silent
/// fall-through to "no credentials".
/// An UNBOUND store keeps the pre-store posture exactly: the ambient token
/// is honoured, and a gh failure simply leaves the rung unused.
pub(crate) async fn github_with_gh_cli_warned(
    state: &SharedState,
    github: crate::github::GithubClient,
    handle: &crate::review_store::StoreHandle,
    repo_name: &str,
    gh: crate::review_store::GhCli,
) -> (crate::github::GithubClient, Vec<BaseWarningOut>) {
    use crate::github::ApiBinding;
    use crate::review_store::{ApiCredential, CredentialPin, RemoteUrl};
    if handle.forge_kind.as_deref() != Some("github") {
        return (github, vec![]);
    }
    let Some(url) = handle
        .base_url
        .as_deref()
        .and_then(|u| RemoteUrl::parse_remote(u).ok())
    else {
        return (github, vec![]);
    };
    let settings = state.review_stores.settings().repo(repo_name);
    if !matches!(
        settings.credential,
        CredentialPin::Auto | CredentialPin::GhCli
    ) {
        return (github, vec![]);
    }
    // Read before the rung runs: whether an ambient token may answer at all
    // is decided by the store's binding, not by the token's presence.
    let has_ambient = github.has_ambient_token();
    let st = state.clone();
    let id = handle.id;
    let res = crate::review_jobs::spawn_blocking_tracked(move || {
        // D12: a failed read of the recorded account is "we cannot tell
        // whether this store is bound", which must NEVER be answered as
        // "unbound" (that re-admits the ambient token). Without a pinned
        // `gh_user` to fall back on it fails closed with a named warning.
        let (recorded, lookup_err) = match st.store.get_review_store(id) {
            Ok(r) => (r.and_then(|r| r.cred_account), None),
            Err(e) => (None, Some(e.to_string())),
        };
        if let Some(e) = lookup_err.as_ref() {
            if settings.gh_user.is_none() {
                return (
                    ApiBinding::Bound,
                    None,
                    vec![crate::review_base::warning(
                        BINDING_UNKNOWN,
                        format!(
                            "the store's recorded credential account could not be read ({e}); \
                             the forge API was NOT read with an ambient token, because the store \
                             may be bound to an account"
                        ),
                    )],
                );
            }
        }
        let bound = settings.gh_user.is_some() || recorded.is_some();
        let binding = if bound {
            ApiBinding::Bound
        } else {
            ApiBinding::Unbound
        };
        if !bound && has_ambient {
            return (binding, None, vec![]);
        }
        let account = settings.gh_user.as_deref().or(recorded.as_deref());
        let (cred, warnings) = match ApiCredential::from_gh_cli(
            &gh,
            &url,
            settings.gh_user.as_deref(),
            recorded.as_deref(),
        ) {
            Ok(c) => (Some(c), vec![]),
            // Unbound: a gh fault is a skip, exactly as before.
            Err(_) if !bound => (None, vec![]),
            Err(e) => (None, vec![bound_gh_warning(&e, account, url.host())]),
        };
        (binding, cred, warnings)
    })
    .await;
    // A panicked or cancelled task is not "unbound" either: fail closed.
    let (binding, cred, warnings) = res.unwrap_or_else(|e| {
        (
            ApiBinding::Bound,
            None,
            vec![crate::review_base::warning(
                BINDING_UNKNOWN,
                format!(
                    "the store's credential binding could not be resolved ({e}); the forge \
                     API was NOT read with an ambient token"
                ),
            )],
        )
    });
    (github.with_api_credential(cred, binding), warnings)
}

/// D12 — the warning a BOUND store's api slot carries when its gh-cli rung
/// could not answer. The code IS the
/// [`FailureClass`](crate::review_store::FailureClass) slug, the same
/// vocabulary the fetch ladder records a skip with, and `is_auth` separates
/// "your gh login could not be read" from "that was not a credential fault
/// at all" — both of which stop the rung for a bound store, and neither of
/// which may be answered with another identity's token.
fn bound_gh_warning(
    e: &crate::review_store::CredError,
    account: Option<&str>,
    host: &str,
) -> BaseWarningOut {
    let class = e.class();
    let who = account.unwrap_or("<unrecorded>");
    let why = if class.is_auth() {
        "the forge API was NOT read as another account, and not anonymously either"
    } else {
        "not a credential fault, but a store bound to an account may not fall through"
    };
    crate::review_base::warning(
        class.slug(),
        format!(
            "gh could not produce a token for the store's account {who:?} on {host} \
             ({}: {e}) — {why}. Fix: `gh auth login --hostname {host} --git-protocol https --account {who}`",
            class.slug()
        ),
    )
}

/// The capability to reach the process-wide ambient GitHub client
/// ([`crate::state::AmbientGithub`]). The tuple field is private to this
/// module, so ONLY `reviews` can mint one: every other module is held off
/// the ambient client by the compiler and reaches GitHub through
/// [`forge_ctx`] / [`forge_access`] (the store's `forge_slug` + the D12
/// binding) instead.
pub(crate) struct ForgeKey(());

fn ambient(state: &SharedState) -> &crate::github::GithubClient {
    state.github.with_key(&ForgeKey(()))
}

/// What a PR-lane route may do for a repo (K2 carry): talk to the forge
/// project the repo's review store (or, with no store, its `origin`) names,
/// with the credential ladder + D12 binding [`forge_ctx`] applies — or
/// degrade with the reason nothing may be read.
pub(crate) enum ForgeAccess {
    Ready {
        repo: crate::github::GithubRepo,
        client: crate::github::GithubClient,
    },
    Unavailable(String),
}

/// Is `url` a page of the configured forge? A question about the address
/// alone: no forge call, no credential, so no [`ForgeKey`].
pub(crate) fn is_forge_web_url(state: &SharedState, url: &str) -> bool {
    state.github.is_web_url(url)
}

/// [`forge_ctx`] for the read-only PR lanes. A repo that is not a GitHub
/// project is a caller error (400, resolved BEFORE any network call); a
/// refused context (store lookup failed, or a bound store's gh login did not
/// produce a credential) degrades to [`ForgeAccess::Unavailable`].
pub(crate) async fn forge_access(
    state: &SharedState,
    repo: &crate::config::RepoEntry,
) -> Result<ForgeAccess, ApiError> {
    let ctx = forge_ctx(state, repo, None).await;
    if let Some(reason) = ctx.refused_reason() {
        return Ok(ForgeAccess::Unavailable(reason));
    }
    match ctx.repo {
        Some(r) => Ok(ForgeAccess::Ready {
            repo: r,
            client: ctx.client,
        }),
        None => Err(ApiError::bad_request("not a github origin")),
    }
}

/// [`forge_pr_base_ref`] with the ambient credential ladder and the process
/// `gh` — the form every caller outside this module uses.
pub(crate) async fn forge_pr_base_ref_ambient(
    state: &SharedState,
    handle: &crate::review_store::StoreHandle,
    repo_name: &str,
    n: u32,
) -> (Option<String>, Vec<BaseWarningOut>) {
    forge_pr_base_ref(
        state,
        handle,
        repo_name,
        n,
        ambient(state).with_cli_token(None),
        crate::review_store::GhCli::from_process_env(),
    )
    .await
}

/// D12 — the store's credential binding could not be determined (a failed
/// DB read or task), so the ambient token is NOT consulted. The code a
/// caller sees on the envelope's `warnings[]`.
pub(crate) const BINDING_UNKNOWN: &str = "credential-binding-unknown";

/// D12 — the review store lookup itself failed (DB error, join error, a
/// refused store credential), which is "we cannot tell whether a store
/// answers for this repo". Never read as "no store".
pub(crate) const FORGE_STORE_UNAVAILABLE: &str = "forge-store-unavailable";

/// The ONE way to reach GitHub for a repo (A6.f1): which forge project,
/// which client (credential ladder + D12 binding), and which warnings.
///
/// * a ready review store: the STORE's `forge_slug` (never the member's
///   `origin`, which may be a fork) and the store's binding via
///   [`github_with_gh_cli_warned`];
/// * no store (never registered, disabled, seeding, absent, broken): the
///   member's `origin` and the unbound ambient client — the pre-store
///   posture;
/// * the lookup itself FAILED: no repo and a client bound to nothing —
///   [`ForgeCtx::closed`] is set and nothing may be read, persisted or
///   closed off the answer.
#[derive(Debug, Clone)]
pub(crate) struct ForgeCtx {
    pub repo: Option<crate::github::GithubRepo>,
    pub client: crate::github::GithubClient,
    pub warnings: Vec<BaseWarningOut>,
    /// `Some(detail)` when the store lookup failed closed.
    pub closed: Option<String>,
    /// Why `repo` is `None` when it is not a closed failure (the origin's
    /// parse error, or "the store is not a GitHub project").
    pub repo_err: Option<String>,
}

impl ForgeCtx {
    pub(crate) fn failed_closed(client: &crate::github::GithubClient, detail: String) -> Self {
        let warnings = vec![crate::review_base::warning(
            FORGE_STORE_UNAVAILABLE,
            format!(
                "the review store lookup failed ({detail}); the forge API was NOT read with \
                 the member's origin or an ambient token"
            ),
        )];
        Self {
            repo: None,
            client: client.with_api_credential(None, crate::github::ApiBinding::Bound),
            warnings,
            closed: Some(detail),
            repo_err: None,
        }
    }

    /// The project to read, or the reason nothing may be read: a refused
    /// context ([`Self::refused_reason`]), else the missing-project detail.
    pub(crate) fn repo_or_reason(&self) -> Result<crate::github::GithubRepo, String> {
        if let Some(r) = self.refused_reason() {
            return Err(r);
        }
        self.repo.clone().ok_or_else(|| {
            self.repo_err
                .clone()
                .unwrap_or_else(|| "no GitHub project for this repo".to_string())
        })
    }

    /// `Some(reason)` when a read must not happen or must not be trusted:
    /// the lookup failed closed, or a BOUND store's gh rung produced a
    /// warning and left the client with no credential at all (D12: not
    /// another account, and not anonymously either).
    pub(crate) fn refused_reason(&self) -> Option<String> {
        if let Some(d) = &self.closed {
            return Some(format!("store-unavailable: {d}"));
        }
        if !self.warnings.is_empty() && !self.client.has_credentials() {
            return Some(format!(
                "{}: {}",
                self.warnings[0].code, self.warnings[0].message
            ));
        }
        None
    }
}

/// Pure classification of a store lookup. `Ok(None)` means "no store
/// answers for this repo" (not registered, disabled, seeding, absent,
/// broken, locked, pending); `Err` is a lookup that FAILED and must fail
/// closed (a DB error, or a store credential the operator configured that
/// was refused).
pub(crate) fn classify_store_lookup(
    r: Result<crate::review_store::StoreHandle, crate::review_store::StoreUnavailable>,
) -> Result<Option<crate::review_store::StoreHandle>, String> {
    use crate::review_store::StoreUnavailable as U;
    match r {
        Ok(h) => Ok(Some(h)),
        Err(U::Error { detail }) => Err(format!("store lookup failed: {detail}")),
        Err(U::CredentialRefused { class, detail }) => Err(format!(
            "the store's credential was refused ({class}: {detail})"
        )),
        Err(_) => Ok(None),
    }
}

/// [`forge_ctx_with_gh`] with the process `gh`.
pub(crate) async fn forge_ctx(
    state: &SharedState,
    repo: &crate::config::RepoEntry,
    gh_token: Option<String>,
) -> ForgeCtx {
    forge_ctx_with_gh(
        state,
        repo,
        gh_token,
        crate::review_store::GhCli::from_process_env(),
    )
    .await
}

/// The ready store that answers for a repo, with its row; `Ok(None)` when
/// none does, `Err` when that could not be told (see [`classify_store_lookup`]).
type ForgeStoreLookup = Result<
    Option<(
        crate::review_store::StoreHandle,
        Option<crate::store::ReviewStoreRow>,
    )>,
    String,
>;

async fn look_up_forge_store(
    state: &SharedState,
    repo: &crate::config::RepoEntry,
) -> ForgeStoreLookup {
    let st = state.clone();
    let name = repo.name.clone();
    crate::review_jobs::spawn_blocking_tracked(move || -> ForgeStoreLookup {
        let Some(handle) =
            classify_store_lookup(st.review_stores.handle_for_repo(&st.store, &name))?
        else {
            return Ok(None);
        };
        let row = st
            .store
            .get_review_store(handle.id)
            .map_err(|e| format!("store row read failed: {e}"))?;
        Ok(Some((handle, row)))
    })
    .await
    .unwrap_or_else(|e| Err(format!("store lookup task failed: {e}")))
}

pub(crate) async fn forge_ctx_with_gh(
    state: &SharedState,
    repo: &crate::config::RepoEntry,
    gh_token: Option<String>,
    gh: crate::review_store::GhCli,
) -> ForgeCtx {
    let client = ambient(state).with_cli_token(gh_token);
    match look_up_forge_store(state, repo).await {
        Err(detail) => ForgeCtx::failed_closed(&client, detail),
        Ok(Some((handle, row))) => {
            forge_ctx_for_store(state, client, &handle, row, &repo.name, gh).await
        }
        Ok(None) => {
            let root = repo.path.clone();
            match crate::review_jobs::spawn_blocking_tracked(move || {
                crate::github::github_repo(&root)
            })
            .await
            {
                Ok(r) => ForgeCtx {
                    repo_err: r.as_ref().err().map(|e| e.to_string()),
                    repo: r.ok(),
                    client,
                    warnings: vec![],
                    closed: None,
                },
                Err(e) => {
                    ForgeCtx::failed_closed(&client, format!("origin lookup task failed: {e}"))
                }
            }
        }
    }
}

/// The ready-store half of [`forge_ctx_with_gh`]: the project is the
/// store row's `forge_slug`, the client carries the store's D12 binding.
pub(crate) async fn forge_ctx_for_store(
    state: &SharedState,
    client: crate::github::GithubClient,
    handle: &crate::review_store::StoreHandle,
    row: Option<crate::store::ReviewStoreRow>,
    repo_name: &str,
    gh: crate::review_store::GhCli,
) -> ForgeCtx {
    let repo = row.as_ref().and_then(store_github_repo);
    let (client, warnings) = github_with_gh_cli_warned(state, client, handle, repo_name, gh).await;
    ForgeCtx {
        repo_err: repo
            .is_none()
            .then(|| "the review store is not a GitHub project".to_string()),
        repo,
        client,
        warnings,
        closed: None,
    }
}

/// RS-U6 — the forge project (`owner/name`) of a GitHub review store, from
/// the store row's `forge_slug` — NEVER the member's `origin`, which may be
/// a fork (asking the fork's API for PR #N reads a different PR).
pub(crate) fn store_github_repo(
    row: &crate::store::ReviewStoreRow,
) -> Option<crate::github::GithubRepo> {
    if row.forge_kind.as_deref() != Some("github") {
        return None;
    }
    let (owner, name) = row.forge_slug.as_deref()?.split_once('/')?;
    (!owner.is_empty() && !name.is_empty() && !name.contains('/')).then(|| {
        crate::github::GithubRepo {
            owner: owner.to_string(),
            name: name.to_string(),
        }
    })
}

async fn store_row(
    state: &SharedState,
    handle: &crate::review_store::StoreHandle,
) -> Result<Option<crate::store::ReviewStoreRow>, String> {
    let id = handle.id;
    state
        .store
        .run_blocking(move |store| store.get_review_store(id))
        .await
        .map_err(|e| format!("store row read failed: {e}"))
}

/// The forge read of PR `n`'s `base.ref` failed (rate limit, 404, lapsed
/// login, network). Carried on `warnings[]` so a caller can tell "the PR
/// has no readable target" from "this store has no forge project" — the
/// retrack path must NOT mint a default-branch guess off it.
pub(crate) const FORGE_BASE_UNREAD: &str = "forge-base-unread";

/// RS-U6 — the forge API's `base.ref` for PR `n` of the STORE's project
/// (the PR target rung, README §6; D15 retarget-follow reads it on every
/// fetch), plus any D12 warning. `None` when the store is not a GitHub
/// project or the API cannot answer; a failed read carries a
/// [`FORGE_BASE_UNREAD`] warning naming the error instead of vanishing.
pub(crate) async fn forge_pr_base_ref(
    state: &SharedState,
    handle: &crate::review_store::StoreHandle,
    repo_name: &str,
    n: u32,
    github: crate::github::GithubClient,
    gh: crate::review_store::GhCli,
) -> (Option<String>, Vec<BaseWarningOut>) {
    let row = match store_row(state, handle).await {
        Ok(r) => r,
        Err(detail) => {
            let ctx = ForgeCtx::failed_closed(&github, detail);
            return (None, ctx.warnings);
        }
    };
    let ctx = forge_ctx_for_store(state, github, handle, row, repo_name, gh).await;
    let ForgeCtx {
        repo,
        client,
        mut warnings,
        ..
    } = ctx;
    let Some(gh_repo) = repo else {
        return (None, warnings);
    };
    match client
        .get_pull(&gh_repo.owner, &gh_repo.name, n as u64)
        .await
    {
        Ok(p) => (Some(p.base_ref), warnings),
        Err(e) => {
            warnings.push(crate::review_base::warning(
                FORGE_BASE_UNREAD,
                format!("the forge API could not read PR #{n}'s target branch ({e})"),
            ));
            (None, warnings)
        }
    }
}

/// Where [`delete_review_with_refs`] deletes `refs/kbc/pr/<n>` from, if at
/// all — RS-U5, since a shared store's `pr/<n>` is a CROSS-MEMBER namespace
/// (README §5.1) and a single repo's binding count can no longer answer
/// "is this ref still needed" once other members may bind it too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrRefScope {
    /// Today's work-tree behaviour (V76-R1b): drop `refs/kbc/pr/<n>` when
    /// no remaining review in `review.repo` still binds that PR (a `--new`
    /// successor keeps the ref).
    PerRepo,
    /// A ready store: the store's OWN (shared) `refs/kbc/pr/<n>` is never
    /// touched here. "Don't delete" is always the safe direction — the
    /// store-wide GC pass ([`crate::review_store::maint::run_gc_pass`],
    /// the only route that can apply a store-wide ref delete at all —
    /// `review_store::gc::apply` is `pub(crate)` and reachable only
    /// behind a guard token `review_store` mints) computes the keep-set
    /// across EVERY member and cleans up what this call correctly
    /// declined to.
    StoreWide,
}

/// Delete every patchset ref for a review (best-effort), then the row.
/// V76-R1b: also drop `refs/kbc/pr/<n>` when no remaining review in this
/// repo still binds that PR (a `--new` successor keeps the PR ref).
///
/// RS-U5: `repo_root` may now be a [`crate::git::roots::StoreRoot`], and
/// every patchset's `-base` pin (`KbcRef::PatchsetBase`, store-only,
/// README §5.4/§8) is deleted alongside its `ps<n>` ref — a harmless
/// no-op on a work tree, which never carries one. The store's shared
/// `refs/kbc/pr/<n>` is only ever deleted under [`PrRefScope::PerRepo`]
/// (see that type's doc).
///
/// `repo_root` is the ONE root this ever writes: the store, when a
/// mutation was admitted against it (`WriteRoot`), otherwise the member's
/// work tree. The user clone is never a SECOND root — a ready store's
/// delete must not write it (D19), and the legacy `refs/kbc/*` copies a
/// pre-RS-U6 capture left there are reclaimed by the explicit, MANUAL
/// `store legacy-refs` ([`crate::review_store::legacy_refs`]), the one
/// sanctioned user-clone ref write beside `checkout::switch_repo` (see
/// [`delete_refs_transactional`]'s own doc for that inventory).
///
/// RS-U5 briefly took a second `legacy_work_tree: Option<&WorkTreeRoot>`
/// root for exactly that clone-side sweep. RS-U6 made it unreachable from
/// every production route: capture and the PR-head fetch write ONLY the
/// store once it is ready, so no new clone copy can appear, and on the
/// no-store branch `repo_root` already IS the work tree. With no caller
/// that could pass `Some`, the parameter and both clone-side arms are
/// gone (2026-09-26 review).
pub fn delete_review_with_refs(
    store: &Store,
    bus: &EventBus,
    repo_root: &dyn GitRoot,
    review: &ReviewRow,
    pr_ref_scope: PrRefScope,
) -> Result<(), ReviewGitError> {
    let pss = store.list_patchsets(review.id).unwrap_or_default();
    for ps in &pss {
        let _ = delete_patchset_ref(repo_root, review.id, ps.ps_number);
        let _ = delete_kbc_ref(
            repo_root,
            KbcRef::PatchsetBase {
                review_id: review.id,
                ps_number: ps.ps_number,
            },
        );
    }
    let pr_number = store
        .get_review_pr_binding(review.id)
        .ok()
        .flatten()
        .and_then(|b| b.pr_number);
    store
        .delete_review(review.id)
        .map_err(|e| ReviewGitError::GitFailed {
            status: -1,
            stderr: e.to_string(),
        })?;
    if let Some(n) = pr_number {
        if n > 0 && n <= u32::MAX as i64 {
            let remaining = store
                .count_reviews_by_pr_binding(&review.repo, n)
                .unwrap_or(0);
            if remaining == 0 && pr_ref_scope == PrRefScope::PerRepo {
                let _ = delete_pr_ref(repo_root, n as u32);
            }
        }
    }
    emit_review_changed(bus, review.id, &review.repo, "deleted", true);
    Ok(())
}

/// GC oldest patchsets for one review (or every review when `review_id`
/// is `None`) down to `max_patchsets`. Used by `kb-code review gc` and
/// the capture path.
///
/// RS-U6 review fix — one [`WriteRoot`] per repo (the store, once a
/// mutation is ADMITTED against it; the member's work tree otherwise),
/// memoized so N reviews of the same repo share one store lookup. This is
/// the crate's ONE verdict, the same `admit_mutation` capture runs, so GC
/// can never sweep a store that a `Disabled` (or `GitTooOld`) verdict
/// already excluded — the case where capture minted `ps<n>` into the user
/// clone and GC then deleted the row without reclaiming it. A refusal
/// propagates as a 503; it is never folded into "no store".
///
/// Also drops the patchset's `-base` pin ([`KbcRef::PatchsetBase`])
/// alongside its `ps<n>` ref. Each review's delete loop runs under that
/// store's `ops` lock (`review_stores`), so a concurrent capture/GC can't
/// race it.
///
/// RS-U6: with capture now writing ONLY the store once it is admitted, the
/// RS-U5 interim "also delete the work-tree copy" is gone — GC writes
/// exactly one root, the one admission chose (BUILD-BRIEF §3 gate 2 lists
/// GC). Legacy `refs/kbc/*` copies captured before the store was admitted
/// stay in the clone until the explicit `store legacy-refs` (D19).
pub fn gc_patchsets(
    store: &Store,
    review_stores: &crate::review_store::ReviewStores,
    repos: &[RepoEntry],
    review_id: Option<i64>,
    max_patchsets: u32,
) -> Result<u32, ApiError> {
    let max = max_patchsets.max(1);
    let mut deleted = 0u32;
    let reviews: Vec<ReviewRow> = if let Some(id) = review_id {
        store.get_review(id).ok().flatten().into_iter().collect()
    } else {
        // All reviews (open + closed) — GC is about disk, not state.
        let mut all = Vec::new();
        // Walk every known repo name from the store's open list + closed
        // via a broad list: re-list per configured repo.
        for r in repos {
            if let Ok(rows) = store.list_reviews(&r.name, None) {
                all.extend(rows);
            }
        }
        all
    };
    let mut root_cache: HashMap<String, WriteRoot> = HashMap::new();
    for review in reviews {
        let Some(repo) = repos.iter().find(|r| r.name == review.repo) else {
            continue;
        };
        // RS-U6 review fix — the crate's ONE verdict on store
        // usability for a write, so GC resolves the SAME root capture
        // did; a `Disabled` store (or `GitTooOld`) no longer makes GC
        // sweep a store that never held the ref while the user's clone
        // keeps it. A refusal propagates — see `WriteRoot`.
        let root = match root_cache.entry(repo.name.clone()) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => {
                let r = admit_write_root(
                    review_stores,
                    store,
                    &repo.name,
                    WorkTreeRoot::user_clone(&repo.path),
                )?;
                e.insert(r)
            }
        };
        // One ops-lock acquisition per review's delete loop below — cheap
        // (`blocking_lock`, we're already on a blocking thread) and holds
        // for exactly the span it protects. `None` on the work-tree
        // branch: no store, nothing to serialize against.
        let ops_lock = root.ops_lock(review_stores);
        let _ops_guard = ops_lock.as_ref().map(|l| l.blocking_lock());
        while store.patchset_count(review.id).unwrap_or(0) as u32 > max {
            let Some(old) = store.oldest_patchset(review.id).ok().flatten() else {
                break;
            };
            let _ = delete_patchset_ref(root.primary(), review.id, old.ps_number);
            let _ = delete_kbc_ref(
                root.primary(),
                KbcRef::PatchsetBase {
                    review_id: review.id,
                    ps_number: old.ps_number,
                },
            );
            if store
                .delete_patchset(review.id, old.ps_number)
                .unwrap_or(false)
            {
                deleted += 1;
            } else {
                break;
            }
        }
    }
    Ok(deleted)
}

// --- auto-capture worker ---------------------------------------------------

/// Background worker: listens for `repo.head_moved` on the EventBus and
/// auto-captures patchsets for open reviews on that repo, debounced.
/// Capture work is spawn_blocking so it never sits on the mirror's hot
/// path (the mirror only publishes the event; we consume it here).
///
/// RS-U6 — a repo whose review store is ready captures IN THE STORE
/// ([`StoreCtx::recapture`] with `network: false`: the member's
/// `work-<id>` heads are imported locally, the base comes from what the
/// store already holds — auto-capture never touches the network, README
/// §5.3); a seeding store is skipped (the next head move retries).
pub fn spawn_auto_capture_worker(
    store: Arc<Store>,
    bus: Arc<EventBus>,
    repos: Vec<RepoEntry>,
    max_patchsets: u32,
    patchset_capture: bool,
    review_stores: Arc<crate::review_store::ReviewStores>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if !patchset_capture {
            tracing::info!(
                "kb-code: [review] patchset_capture = false — auto-capture idle \
                 (explicit POST /api/reviews/{{id}}/snapshot still works)"
            );
            return;
        }
        let mut rx = bus.subscribe();
        // review_id → last observed tip_sha that was different from latest ps
        let mut pending: HashMap<i64, (String, tokio::time::Instant)> = HashMap::new();
        let mut ticker = tokio::time::interval(Duration::from_secs(1));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                msg = rx.recv() => {
                    match msg {
                        Ok(env) if env.type_ == "repo.head_moved" => {
                            let repo_name = env.payload
                                .get("repo")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            if repo_name.is_empty() {
                                continue;
                            }
                            let Some(repo_entry) = repos.iter().find(|r| r.name == repo_name).cloned() else {
                                continue;
                            };
                            let store2 = store.clone();
                            let open = match crate::review_jobs::spawn_blocking_tracked(move || {
                                store2.list_open_reviews_for_repo(&repo_name)
                            }).await {
                                Ok(Ok(rows)) => rows,
                                _ => continue,
                            };
                            for review in open {
                                let root = repo_entry.path.clone();
                                let head_ref = review.head_ref.clone();
                                let tip = match crate::review_jobs::spawn_blocking_tracked(move || {
                                    resolve_commit_sha(&WorkTreeRoot::user_clone(&root), &parse_user_ref(&head_ref)?)
                                }).await {
                                    Ok(Ok(s)) => s,
                                    _ => continue,
                                };
                                let store3 = store.clone();
                                let rid = review.id;
                                let latest_tip = crate::review_jobs::spawn_blocking_tracked(move || {
                                    store3.latest_patchset(rid).ok().flatten().map(|p| p.tip_sha)
                                })
                                .await
                                .unwrap_or_default();
                                let equals = latest_tip.as_deref() == Some(tip.as_str());
                                if !should_auto_capture(true, true, equals, false) {
                                    // tip equal → clear any pending
                                    if equals {
                                        pending.remove(&review.id);
                                    } else {
                                        // tip moved: (re)arm debounce
                                        pending.insert(review.id, (tip, tokio::time::Instant::now()));
                                    }
                                }
                            }
                        }
                        Ok(_) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
                _ = ticker.tick() => {
                    let now = tokio::time::Instant::now();
                    let ready: Vec<(i64, String)> = pending
                        .iter()
                        .filter(|(_, (_, t0))| now.duration_since(*t0) >= AUTO_CAPTURE_DEBOUNCE)
                        .map(|(id, (tip, _))| (*id, tip.clone()))
                        .collect();
                    for (id, tip) in ready {
                        pending.remove(&id);
                        let store4 = store.clone();
                        let bus4 = bus.clone();
                        let repos4 = repos.clone();
                        let rs4 = review_stores.clone();
                        let max = max_patchsets;
                        tokio::spawn(async move {
                            let _ = crate::review_jobs::spawn_blocking_tracked(move || {
                                let Some(review) = store4.get_review(id).ok().flatten() else {
                                    return;
                                };
                                if review.state != "open" {
                                    return;
                                }
                                let Some(repo) = repos4.iter().find(|r| r.name == review.repo) else {
                                    return;
                                };
                                // Re-check tip still matches the pending one
                                // and still differs from latest ps.
                                let current = match parse_user_ref(&review.head_ref)
                                    .and_then(|r| resolve_commit_sha(&WorkTreeRoot::user_clone(&repo.path), &r))
                                {
                                    Ok(s) => s,
                                    Err(_) => return,
                                };
                                if current != tip {
                                    return; // moved again; another arm will fire
                                }
                                let latest = store4.latest_patchset(id).ok().flatten();
                                let equals = latest.as_ref().map(|p| p.tip_sha.as_str()) == Some(tip.as_str());
                                if !should_auto_capture(true, true, equals, true) {
                                    return;
                                }
                                match rs4.admit_mutation(&store4, &review.repo) {
                                    Ok(Some(handle)) => {
                                        let Some(r) = rs4.repo(&review.repo) else {
                                            return;
                                        };
                                        let ctx = StoreCtx {
                                            rs: &rs4,
                                            store: &store4,
                                            bus: &bus4,
                                            handle: &handle,
                                            member: Member {
                                                id: r.id,
                                                name: r.name.clone(),
                                                root: r.root.clone(),
                                            },
                                            max_patchsets: max,
                                        };
                                        match ctx.recapture(&review, &Recapture::default()) {
                                            Ok(out) if out.outcome.minted => tracing::info!(
                                                review_id = id,
                                                ps = out.outcome.ps.ps_number,
                                                tip = %short_sha(&out.outcome.ps.tip_sha),
                                                "kb-code: auto-captured review patchset in the review store"
                                            ),
                                            Ok(_) => {}
                                            Err(e) => tracing::warn!(
                                                review_id = id,
                                                error = %e,
                                                "kb-code: auto-capture in the review store failed"
                                            ),
                                        }
                                        return;
                                    }
                                    Ok(None) => {}
                                    // Seeding / held elsewhere: skip; the next head move retries.
                                    Err(_) => return,
                                }
                                match capture_patchset(&store4, &bus4, &WorkTreeRoot::user_clone(&repo.path), &review, max, true) {
                                    Ok(ps) => tracing::info!(
                                        review_id = id,
                                        ps = ps.ps_number,
                                        tip = %short_sha(&ps.tip_sha),
                                        "kb-code: auto-captured review patchset"
                                    ),
                                    Err(e) => tracing::warn!(
                                        review_id = id,
                                        error = %e,
                                        "kb-code: auto-capture failed"
                                    ),
                                }
                            }).await;
                        });
                    }
                }
            }
        }
    })
}

// --- wire shapes + routes --------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct CreateReviewBody {
    pub repo: String,
    pub head_ref: String,
    #[serde(default)]
    pub base_ref: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PatchReviewBody {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    /// PRR-R2 (design doc §2 row 6 / §4.2) — the artifact↔review join hint.
    /// A plain `Option<String>` (not the double-`Option` "was this key
    /// present at all" idiom `update_review`'s own `title` handling uses) —
    /// this route treats "field present with a string" as SET and "field
    /// absent (or present-but-null)" as UNCHANGED for `title`/`state`
    /// already, and `artifact_hint_kb`/`artifact_hint_id` follow the SAME
    /// convention for consistency, not a new one. The two fields are
    /// written TOGETHER as a pair (`Store::set_review_artifact_hint`
    /// overwrites both columns at once — a `kb`+`id` hint is one join, not
    /// two independent fields): sending only one clears the other. Never
    /// resolved/verified here — kb-code has no business validating a kb doc
    /// id against a schema it doesn't own (design doc §4.2); verification
    /// is `GET /api/reviews/{id}/artifact`'s live, unpersisted job.
    #[serde(default)]
    pub artifact_hint_kb: Option<String>,
    #[serde(default)]
    pub artifact_hint_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ViewedBody {
    pub path: String,
    pub blob_sha: String,
}

/// V73-K2a — `PUT /api/reviews/{id}/hunk-viewed`. `hunk_id` is the SPA's
/// own `kbc-hunkid/1` content address, opaque to this daemon (see
/// `migrations/V0031__review_hunk_viewed.sql`); `path` is stored for
/// attribution only and is never part of the identity.
#[derive(Debug, Deserialize)]
pub struct HunkViewedBody {
    pub hunk_id: String,
    pub path: String,
}

#[derive(Debug, Deserialize)]
pub struct ListReviewsParams {
    pub repo: String,
    #[serde(default)]
    pub state: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct FilesParams {
    #[serde(default)]
    pub ps: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct InterdiffParams {
    pub from: i64,
    pub to: i64,
}

// 2026-08-31 incident (store/mod.rs module doc) — `get_review` runs on the
// blocking pool via `run_blocking`; `state` stays borrowed across the
// `.await` (its own reference, not moved), so `find_repo`'s in-memory
// (non-store) lookup afterward still returns a borrow tied to `state`'s
// lifetime exactly as before. Every call site just gained `.await`.
pub(crate) async fn require_review(
    state: &SharedState,
    id: i64,
) -> Result<(ReviewRow, &RepoEntry, i64), ApiError> {
    let review = state
        .store
        .run_blocking(move |store| store.get_review(id))
        .await?
        .ok_or_else(|| ApiError::not_found(format!("no such review: {id}")))?;
    let (repo, repo_id) = find_repo(state, &review.repo)?;
    Ok((review, repo, repo_id))
}

/// `POST /api/reviews[?async=1]` — create + capture ps1. Loopback-only.
/// `?async=1` runs the creation as a daemon job (X1/K3, the start-pr
/// pattern): 202 + `job_id`, polled on `GET /api/reviews/jobs/{id}`; the job
/// settles with the 201 body as its `result`. The job's number slot carries a
/// stable hash of the head ref, so two different heads of one repo run
/// concurrently while a repeated request for the same head attaches.
pub async fn create_review(
    State(state): State<SharedState>,
    Query(params): Query<crate::review_retrack::AsyncParams>,
    Json(body): Json<CreateReviewBody>,
) -> Result<axum::response::Response, ApiError> {
    if params.wants_async() {
        find_repo(&state, &body.repo)?;
        let key = format!(
            "{}|{}",
            body.head_ref,
            body.base_ref.as_deref().unwrap_or("")
        );
        let (repo, slot) = (
            body.repo.clone(),
            crate::review_jobs::key_slot(&body.head_ref),
        );
        return crate::review_jobs::start_job(
            state,
            "start",
            repo,
            slot,
            key,
            move |st, _handle| async move {
                Ok((StatusCode::CREATED, create_review_value(&st, body).await?))
            },
        )
        .await;
    }
    let value = create_review_value(&state, body).await?;
    Ok((
        StatusCode::CREATED,
        [(header::CACHE_CONTROL, "no-store")],
        Json(value),
    )
        .into_response())
}

/// The body of [`create_review`], returning the JSON VALUE rather than a
/// response.
///
/// V75-M3 split this out so `branches::start_branch_review` can compose
/// review creation (with a CLASSED base) without re-implementing any of
/// it — the alternative was a second creation path, which is how two
/// creation paths drift. The handler above is now a three-line wrapper and
/// the wire shape is byte-identical.
pub(crate) async fn create_review_value(
    state: &SharedState,
    body: CreateReviewBody,
) -> Result<serde_json::Value, ApiError> {
    create_review_value_inner(state, body, None).await
}

/// RS-U6 — [`create_review_value`] for a base the DAEMON detected
/// (`branch review --base auto`): on a ready store `body.base_ref` is NOT
/// treated as a `--base` (which would record `set_by=user`,
/// `source=explicit`) — the store's resolution chain runs instead, with
/// `stack_parent` as its stack rung. The pre-store fallback uses
/// `body.base_ref` verbatim, exactly as before.
pub(crate) async fn create_review_value_auto(
    state: &SharedState,
    body: CreateReviewBody,
    stack_parent: Option<String>,
) -> Result<serde_json::Value, ApiError> {
    create_review_value_inner(state, body, Some(stack_parent)).await
}

async fn create_review_value_inner(
    state: &SharedState,
    body: CreateReviewBody,
    auto: Option<Option<String>>,
) -> Result<serde_json::Value, ApiError> {
    let state = state.clone();
    let (repo, _repo_id) = find_repo(&state, &body.repo)?;
    reject_user_ref(&body.head_ref)?;
    // RS-U6 — a ready review store: the `--base` grammar + resolution
    // chain, fetch into the store, capture there (the user clone is never
    // written). A seeding store refuses with 503 `store-seeding`.
    if let Some(handle) = admit_store(&state, &body.repo).await? {
        return create_review_in_store(&state, handle, body, auto).await;
    }
    if let Some(b) = body.base_ref.as_deref() {
        reject_user_ref(b)?;
    }
    let base_ref = body
        .base_ref
        .clone()
        .unwrap_or_else(|| default_base_ref(&repo.path));
    // Pre-resolve both ends so we fail clean before inserting a row.
    let root = repo.path.clone();
    let head = body.head_ref.clone();
    let base = base_ref.clone();
    crate::review_jobs::spawn_blocking_tracked(move || {
        resolve_commit_sha(&WorkTreeRoot::user_clone(&root), &parse_user_ref(&head)?)?;
        resolve_commit_sha(&WorkTreeRoot::user_clone(&root), &parse_user_ref(&base)?)?;
        Ok::<(), ReviewGitError>(())
    })
    .await
    .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;

    let now = now_unix();
    let repo_name = body.repo.clone();
    let title = body.title.clone();
    let base_ref_c = base_ref.clone();
    let head_ref = body.head_ref.clone();
    let session_id = body.session_id.clone();
    // 2026-08-31 incident (store/mod.rs module doc): coarse-wrap the two
    // sequential store calls (insert + re-fetch) in one blocking-pool trip.
    let review = state
        .store
        .run_blocking(move |store| -> Result<ReviewRow, ApiError> {
            let id = store.create_review(
                &repo_name,
                title.as_deref(),
                &base_ref_c,
                &head_ref,
                session_id.as_deref(),
                now,
            )?;
            store
                .get_review(id)?
                .ok_or_else(|| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "review vanished"))
        })
        .await?;

    let store = state.store.clone();
    let bus = state.bus.clone();
    let root = repo.path.clone();
    let max = state.review.max_patchsets;
    let review2 = review.clone();
    let out = crate::review_jobs::spawn_blocking_tracked(move || {
        capture_patchset_outcome(
            &store,
            &bus,
            &WorkTreeRoot::user_clone(&root),
            &review2,
            max,
            true,
        )
    })
    .await
    .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
    .and_then(|r| r.map_err(ApiError::from));
    // A6.f4 — a failed first capture (NoMergeBase, ...) must not leave the
    // just-inserted row behind.
    let out = discard_on_err(&state, review.id, out).await?;
    let (base, warnings) =
        review_base_block_async(&state, &review, &repo.path, Some(out.ps.base_sha.clone())).await;
    let ps = out.ps;

    Ok(serde_json::json!({
        "schema": SCHEMA,
        "id": review.id,
        "repo": review.repo,
        "title": review.title,
        "base_ref": review.base_ref,
        "head_ref": review.head_ref,
        "session_id": review.session_id,
        "state": review.state,
        "created_at": review.created_at,
        "updated_at": review.updated_at,
        "latest_ps": ps.ps_number,
        "tip_sha": ps.tip_sha,
        "base_sha": ps.base_sha,
        // RS-U6 — additive (README §12).
        "base": base,
        "warnings": warnings,
        "minted": out.minted,
        "kind": out.kind,
        "base_tip_sha": out.base_tip_sha,
    }))
}

/// RS-U6 — [`create_review_value`] against a ready review store.
async fn create_review_in_store(
    state: &SharedState,
    handle: crate::review_store::StoreHandle,
    body: CreateReviewBody,
    auto: Option<Option<String>>,
) -> Result<serde_json::Value, ApiError> {
    let member = store_member(state, &body.repo)?;
    let (base_input, stack_parent) = match auto {
        None => (body.base_ref.clone(), None),
        Some(stack_parent) => (None, stack_parent),
    };
    let nr = NewReview {
        head_ref: body.head_ref.clone(),
        base_input,
        stack_parent,
        ..NewReview::default()
    };
    let prepared = with_store_ctx(state, handle.clone(), member.clone(), move |ctx| {
        ctx.prepare_new(&nr)
    })
    .await??;
    let review = insert_store_review(
        state,
        &body.repo,
        body.title.clone(),
        &prepared,
        body.head_ref.clone(),
        body.session_id.clone(),
        None,
    )
    .await?;
    let out = capture_new_in_store(state, handle, member, &review, &prepared).await?;
    let base = base_out(
        &EffectiveBase::Policy(prepared.policy.clone()),
        prepared.policy.set_by.as_str(),
        &prepared.status,
        Some(&out.ps.base_sha),
    );
    Ok(serde_json::json!({
        "schema": SCHEMA,
        "id": review.id,
        "repo": review.repo,
        "title": review.title,
        "base_ref": review.base_ref,
        "head_ref": review.head_ref,
        "session_id": review.session_id,
        "state": review.state,
        "created_at": review.created_at,
        "updated_at": review.updated_at,
        "latest_ps": out.ps.ps_number,
        "tip_sha": out.ps.tip_sha,
        "base_sha": out.ps.base_sha,
        "base": base,
        "warnings": prepared.warnings,
        "minted": out.minted,
        "kind": out.kind,
        "base_tip_sha": out.base_tip_sha,
    }))
}

/// The PR binding written WITH the row by [`Store::create_review_atomic`]
/// (owned values, so it can cross into the blocking closure).
#[derive(Debug, Clone)]
pub(crate) struct PrBindingInput {
    pub(crate) number: i64,
    pub(crate) repo_slug: String,
    pub(crate) head_sha: String,
    pub(crate) meta_json: Option<String>,
}

/// Insert a store-mode review row with its resolved policy and, for a PR
/// review, its PR binding — ONE transaction (A6.f4): no half-created row
/// (policy-less, or unbound and so duplicated by the next sync) can exist.
pub(crate) async fn insert_store_review(
    state: &SharedState,
    repo: &str,
    title: Option<String>,
    prepared: &crate::review_base::capture::Prepared,
    head_ref: String,
    session_id: Option<String>,
    pr: Option<PrBindingInput>,
) -> Result<ReviewRow, ApiError> {
    let now = now_unix();
    let repo_name = repo.to_string();
    let base_ref = prepared.base_ref.clone();
    let policy = prepared.policy.clone();
    let status_json = prepared.status.to_json();
    state
        .store
        .run_blocking(move |store| -> Result<ReviewRow, ApiError> {
            let base = crate::store::NewReviewBase {
                mode: policy.mode.as_str(),
                branch: policy.branch.as_deref(),
                member: policy.member,
                set_by: policy.set_by.as_str(),
                status_json: Some(&status_json),
            };
            let pr_cols = pr.as_ref().map(|p| crate::store::NewReviewPr {
                number: p.number,
                repo_slug: &p.repo_slug,
                head_sha: Some(&p.head_sha),
                meta_json: p.meta_json.as_deref(),
            });
            let id = store.create_review_atomic(
                &repo_name,
                title.as_deref(),
                &base_ref,
                &head_ref,
                session_id.as_deref(),
                now,
                Some(&base),
                pr_cols.as_ref(),
            )?;
            store
                .get_review(id)?
                .ok_or_else(|| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "review vanished"))
        })
        .await
}

/// Capture ps1 of a just-inserted store-mode review; a failure deletes the
/// row again so no half-created review survives.
pub(crate) async fn capture_new_in_store(
    state: &SharedState,
    handle: crate::review_store::StoreHandle,
    member: Member,
    review: &ReviewRow,
    prepared: &crate::review_base::capture::Prepared,
) -> Result<CaptureOutcome, ApiError> {
    let review2 = review.clone();
    let eff = EffectiveBase::Policy(prepared.policy.clone());
    let joined = with_store_ctx(state, handle, member, move |ctx| {
        ctx.capture(
            &review2,
            &eff,
            &CaptureOpts {
                force: true,
                kind_hint: None,
            },
        )
    })
    .await;
    // A6.f4 — a JoinError / task failure is a failure too: the row must go
    // on EVERY error path, not only on a clean `BaseError`.
    let res = match joined {
        Ok(r) => r,
        Err(e) => {
            discard_half_created(state, review.id).await;
            return Err(e);
        }
    };
    match res {
        Ok(out) => Ok(out),
        Err(e) => {
            discard_half_created(state, review.id).await;
            Err(e.into())
        }
    }
}

/// Delete a review row whose creation did not complete, so no unbound,
/// patchset-less orphan survives for the next sync to duplicate.
async fn discard_half_created(state: &SharedState, id: i64) {
    let _ = state
        .store
        .run_blocking(move |store| store.delete_review(id))
        .await;
}

/// [`discard_half_created`] when `r` is an error; `r` passes through.
pub(crate) async fn discard_on_err<T>(
    state: &SharedState,
    id: i64,
    r: Result<T, ApiError>,
) -> Result<T, ApiError> {
    if r.is_err() {
        discard_half_created(state, id).await;
    }
    r
}

/// `POST /api/reviews/{id}/snapshot` body (all optional; an empty body is
/// accepted). RS-U6 (README D13): a snapshot SKIPS an identical capture
/// (the `(tip, merge-base)` pair is unchanged) by default — `force: true`
/// keeps the old always-mint behaviour; `fetch: false` skips the network
/// base/PR-head fetch a ready review store otherwise runs first.
#[derive(Debug, Default, Deserialize)]
pub struct SnapshotBody {
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub fetch: Option<bool>,
}

/// `POST /api/reviews/{id}/snapshot[?async=1]` — explicit capture.
/// Loopback-only. `?async=1` runs it as a daemon job (X1/K3, the start-pr
/// pattern): 202 + `job_id`, polled on `GET /api/reviews/jobs/{id}`; the job's
/// number slot carries the REVIEW id.
pub async fn snapshot_review(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<i64>,
    Query(params): Query<crate::review_retrack::AsyncParams>,
    raw: axum::body::Bytes,
) -> Result<axum::response::Response, ApiError> {
    let opts: SnapshotBody = if raw.iter().all(u8::is_ascii_whitespace) {
        SnapshotBody::default()
    } else {
        serde_json::from_slice(&raw)
            .map_err(|e| ApiError::bad_request(format!("invalid snapshot body: {e}")))?
    };
    if params.wants_async() {
        let (review, _, _) = require_review(&state, id).await?;
        let key = format!("{}|{}", opts.force, opts.fetch.unwrap_or(true));
        return crate::review_jobs::start_job(
            state,
            "snapshot",
            review.repo,
            u32::try_from(id).unwrap_or(0),
            key,
            move |st, _handle| async move {
                Ok((StatusCode::OK, snapshot_value(&st, id, opts).await?))
            },
        )
        .await;
    }
    let body = snapshot_value(&state, id, opts).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response())
}

/// The snapshot's body, shared by the synchronous route and the job.
async fn snapshot_value(
    state: &SharedState,
    id: i64,
    opts: SnapshotBody,
) -> Result<serde_json::Value, ApiError> {
    let state = state.clone();
    let (review, repo, _) = require_review(&state, id).await?;
    let body = if let Some(handle) = admit_store(&state, &review.repo).await? {
        let network = opts.fetch.unwrap_or(true);
        let (forge_base_ref, api_warnings) = match (network, pr_of_head(&review.head_ref)) {
            (true, Some(n)) => forge_pr_base_ref_ambient(&state, &handle, &review.repo, n).await,
            _ => (None, vec![]),
        };
        let member = store_member(&state, &review.repo)?;
        let review2 = review.clone();
        let rc = Recapture {
            network,
            force: opts.force,
            forge_base_ref,
            api_warnings,
            ..Recapture::default()
        };
        let r = with_store_ctx(&state, handle, member, move |ctx| {
            ctx.recapture(&review2, &rc)
        })
        .await??;
        let set_by = r
            .effective
            .policy()
            .map(|p| p.set_by.as_str())
            .unwrap_or("legacy");
        let base = base_out(
            &r.effective,
            set_by,
            &r.status,
            Some(&r.outcome.ps.base_sha),
        );
        snapshot_json(id, &r.outcome, serde_json::json!(base), r.warnings)
    } else {
        let store = state.store.clone();
        let bus = state.bus.clone();
        let root = repo.path.clone();
        let max = state.review.max_patchsets;
        let review2 = review.clone();
        let force = opts.force;
        let out = crate::review_jobs::spawn_blocking_tracked(move || {
            capture_patchset_outcome(
                &store,
                &bus,
                &WorkTreeRoot::user_clone(&root),
                &review2,
                max,
                force,
            )
        })
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
        let (base, warnings) =
            review_base_block_async(&state, &review, &repo.path, Some(out.ps.base_sha.clone()))
                .await;
        snapshot_json(id, &out, serde_json::json!(base), warnings)
    };
    Ok(body)
}

fn snapshot_json(
    id: i64,
    out: &CaptureOutcome,
    base: serde_json::Value,
    warnings: Vec<BaseWarningOut>,
) -> serde_json::Value {
    serde_json::json!({
        "schema": SCHEMA,
        "review_id": id,
        "ps_number": out.ps.ps_number,
        "tip_sha": out.ps.tip_sha,
        "base_sha": out.ps.base_sha,
        "captured_at": out.ps.captured_at,
        // RS-U6 (README D13) — `false` when the `(tip, merge-base)` pair
        // was unchanged and nothing was minted (`force` overrides).
        "minted": out.minted,
        "kind": out.kind,
        "base_tip_sha": out.base_tip_sha,
        "base": base,
        "warnings": warnings,
    })
}

/// `PATCH /api/reviews/{id}` — title / state. Loopback-only.
pub async fn patch_review(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<i64>,
    Json(body): Json<PatchReviewBody>,
) -> Result<impl IntoResponse, ApiError> {
    let (review, _, _) = require_review(&state, id).await?;
    if let Some(ref s) = body.state {
        if s != "open" && s != "closed" {
            return Err(ApiError::bad_request(format!(
                "state must be open|closed, got {s:?}"
            )));
        }
    }
    let title_owned = body.title.clone();
    let state_owned = body.state.clone();
    let now = now_unix();
    let ok = state
        .store
        .run_blocking(move |store| {
            let title = if title_owned.is_some() {
                Some(title_owned.as_deref())
            } else {
                None
            };
            store.update_review(id, title, state_owned.as_deref(), now)
        })
        .await?;
    if !ok {
        return Err(ApiError::not_found(format!("no such review: {id}")));
    }
    // PRR-R2 (design doc §2 row 6) — the artifact hint pair, written
    // together (see `PatchReviewBody::artifact_hint_kb`'s own doc).
    if body.artifact_hint_kb.is_some() || body.artifact_hint_id.is_some() {
        let hint_kb = body.artifact_hint_kb.clone();
        let hint_id = body.artifact_hint_id.clone();
        state
            .store
            .run_blocking(move |store| {
                store.set_review_artifact_hint(id, hint_kb.as_deref(), hint_id.as_deref())
            })
            .await?;
    }
    emit_review_changed(&state.bus, id, &review.repo, "meta", false);
    let (updated, binding) = state
        .store
        .run_blocking(move |store| -> Result<_, ApiError> {
            let updated = store
                .get_review(id)?
                .ok_or_else(|| ApiError::not_found(format!("no such review: {id}")))?;
            let binding = store.get_review_pr_binding(id)?.unwrap_or_default();
            Ok((updated, binding))
        })
        .await?;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({
            "schema": SCHEMA,
            "id": updated.id,
            "repo": updated.repo,
            "title": updated.title,
            "base_ref": updated.base_ref,
            "head_ref": updated.head_ref,
            "session_id": updated.session_id,
            "state": updated.state,
            "created_at": updated.created_at,
            "updated_at": updated.updated_at,
            "artifact_hint_kb": binding.artifact_hint_kb,
            "artifact_hint_id": binding.artifact_hint_id,
        })),
    ))
}

#[derive(Debug, Deserialize)]
pub struct SetVerdictBody {
    pub state: String,
    #[serde(default)]
    pub note: Option<String>,
}

/// `PUT /api/reviews/{id}/verdict` — set the review-pass verdict. S2-B
/// GATED (`review_mutations_gate`: loopback unconditionally, else `[review]
/// remote_mutations`, default OFF — see [`crate::review_gate::
/// review_mutations_gate`]). Allowed on closed reviews. A review with zero
/// patchsets is `400`. Identical `(state, note, ps)` is a no-op
/// (`{changed:false}`, no SSE).
pub async fn put_verdict(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<i64>,
    Json(body): Json<SetVerdictBody>,
) -> Result<impl IntoResponse, ApiError> {
    let (review, _, _) = require_review(&state, id).await?;
    parse_verdict_state(&body.state)?;
    let verdict_state = body.state.clone();
    let note = body.note.clone();
    let now = now_unix();
    let changed = state
        .store
        .run_blocking(move |store| -> Result<bool, ApiError> {
            let latest = store
                .latest_patchset(id)?
                .ok_or_else(|| ApiError::bad_request(format!("review {id} has no patchsets")))?;
            store
                .set_review_verdict(id, &verdict_state, note.as_deref(), now, latest.ps_number)?
                .ok_or_else(|| ApiError::not_found(format!("no such review: {id}")))
        })
        .await?;
    if changed {
        emit_review_changed(&state.bus, id, &review.repo, "verdict", false);
    }
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({ "changed": changed })),
    ))
}

/// `DELETE /api/reviews/{id}/verdict` — clear the four verdict columns.
/// S2-B GATED, same as [`put_verdict`] above. `{changed:false}` + no SSE
/// when already unset.
pub async fn delete_verdict(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let (review, _, _) = require_review(&state, id).await?;
    let changed = state
        .store
        .run_blocking(move |store| -> Result<bool, ApiError> {
            store
                .clear_review_verdict(id)?
                .ok_or_else(|| ApiError::not_found(format!("no such review: {id}")))
        })
        .await?;
    if changed {
        emit_review_changed(&state.bus, id, &review.repo, "verdict", false);
    }
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({ "changed": changed })),
    ))
}

#[derive(Debug, Deserialize, Default)]
pub struct DeleteReviewParams {
    /// `1`/`true`/`yes` — required when `verdict_published_at` is set.
    #[serde(default)]
    pub force: Option<String>,
}

/// `DELETE /api/reviews/{id}` — rows + refs. Loopback-only.
/// A published verdict (`POST …/verdict/published`) 409s
/// `urn:kb:errors:review-verdict-published` unless `?force=1`.
pub async fn delete_review(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<i64>,
    Query(params): Query<DeleteReviewParams>,
) -> Result<Response, ApiError> {
    let (review, repo, _) = require_review(&state, id).await?;
    let published = state
        .store
        .run_blocking(move |store| store.get_review_verdict_published(id))
        .await?
        .and_then(|(at, _url)| at);
    if delete_blocked_by_published(published, truthy_flag(&params.force)) {
        return Ok(review_verdict_published_error(id));
    }
    let store = state.store.clone();
    let review_stores = state.review_stores.clone();
    let bus = state.bus.clone();
    let repo_name = review.repo.clone();
    let work_path = repo.path.clone();
    // The closure yields two error types — `ApiError` from
    // `admit_write_root` and `ReviewGitError` from
    // `delete_review_with_refs` — so name the result type and let the
    // `From<ReviewGitError> for ApiError` impl above (reviews.rs:186) do
    // the conversion, exactly as this route reported git failures before.
    crate::review_jobs::spawn_blocking_tracked(move || -> Result<(), ApiError> {
        // RS-U6 review fix — the store, once a mutation is ADMITTED
        // against it (never a user-clone-ONLY write when it is); the work
        // tree otherwise, exactly as before. `admit_mutation` is the ONE
        // verdict capture also runs and the one `GitCtx` never applied:
        // it consults `unavailable_reason()` first, so a `Disabled` store
        // (or `GitTooOld`) resolves to the work tree HERE too, and the
        // patchset ref capture put in the clone is actually reclaimed.
        // A refusal (seeding / held elsewhere) propagates as a 503 rather
        // than being read as "no store" — see `WriteRoot`.
        let write_root = admit_write_root(
            &review_stores,
            &store,
            &repo_name,
            WorkTreeRoot::user_clone(&work_path),
        )?;
        // Store-wide only when a store root was actually admitted: the
        // shared `refs/kbc/pr/<n>` namespace is the store's, and a
        // per-repo binding count cannot answer for it.
        let scope = if write_root.store_primary() {
            PrRefScope::StoreWide
        } else {
            PrRefScope::PerRepo
        };
        // RS-U5 review fix — hold the store's `ops` lock across the whole
        // delete when the store is primary: a capture/GC racing this
        // review's deletion must not interleave with it (same discipline
        // as the store-wide GC route). Keyed off the admitted handle's
        // own id; `None` on the work-tree branch, where there is no store
        // to serialize against.
        let ops_lock = write_root.ops_lock(&review_stores);
        let _ops_guard = ops_lock.as_ref().map(|l| l.blocking_lock());
        // ONE root, never two: the admitted store when there is one, the
        // work tree otherwise. The user clone is never written by this
        // route — not even to sweep the `ps<n>`/`pr/<n>` copies a
        // pre-RS-U6 capture left there; those wait for the explicit,
        // MANUAL `store legacy-refs` (D19 — see
        // `delete_review_with_refs`' doc).
        delete_review_with_refs(&store, &bus, write_root.primary(), &review, scope)?;
        Ok(())
    })
    .await
    .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok(StatusCode::NO_CONTENT.into_response())
}

fn review_verdict_published_error(id: i64) -> Response {
    let body = serde_json::json!({
        "type": ERR_REVIEW_VERDICT_PUBLISHED,
        "title": "Conflict",
        "status": 409,
        "error": format!(
            "review {id} has a published verdict; pass force=1 (CLI: --force) to delete anyway"
        ),
        "existing_review_id": id,
    });
    let mut resp = (StatusCode::CONFLICT, Json(body)).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    resp
}

fn review_closed_error_body(id: i64) -> serde_json::Value {
    serde_json::json!({
        "type": ERR_REVIEW_CLOSED,
        "title": "Conflict",
        "status": 409,
        "error": format!(
            "review {id} is closed; pass on_closed=reopen to reopen and add a patchset, or on_closed=new to mint a new review id"
        ),
        "existing_review_id": id,
        "options": ["reopen", "new"],
    })
}

/// `PUT /api/reviews/{id}/viewed` — mark a path viewed at blob_sha. Loopback.
pub async fn put_viewed(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<i64>,
    Json(body): Json<ViewedBody>,
) -> Result<impl IntoResponse, ApiError> {
    let (_review, _, _) = require_review(&state, id).await?;
    safe_rel_path(&body.path)?;
    if !body.blob_sha.is_empty() && !is_full_sha(&body.blob_sha) {
        return Err(ApiError::bad_request(format!(
            "blob_sha must be empty or 40-hex, got {:?}",
            body.blob_sha
        )));
    }
    let path = body.path.clone();
    let blob_sha = body.blob_sha.clone();
    let now = now_unix();
    state
        .store
        .run_blocking(move |store| store.upsert_viewed(id, &path, &blob_sha, now))
        .await?;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({
            "review_id": id,
            "path": body.path,
            "blob_sha": body.blob_sha,
        })),
    ))
}

/// `DELETE /api/reviews/{id}/viewed/{path}` — path is a single URL-encoded
/// segment. Loopback-only.
pub async fn delete_viewed(
    State(state): State<SharedState>,
    AxumPath((id, path)): AxumPath<(i64, String)>,
) -> Result<impl IntoResponse, ApiError> {
    let (_review, _, _) = require_review(&state, id).await?;
    // axum already percent-decodes path params.
    safe_rel_path(&path)?;
    let path_c = path.clone();
    let ok = state
        .store
        .run_blocking(move |store| store.delete_viewed(id, &path_c))
        .await?;
    if !ok {
        return Err(ApiError::not_found(format!(
            "no viewed entry for path {path:?}"
        )));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// V73-K2a — the id an opaque content address may take, checked here so a
/// caller cannot use this column as a free-text side channel: 1..=64 chars
/// of `[0-9a-z]` (today's `kbc-hunkid/1` is exactly 16 lowercase hex, and
/// the wider alphabet leaves room for a future scheme without a migration).
pub(crate) fn is_hunk_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// `PUT /api/reviews/{id}/hunk-viewed` — mark ONE hunk viewed. Loopback-
/// only, the same unconditional gate `PUT .../viewed` rides (this is the
/// same review-mutation family; `review_gate`'s `remote_mutations` never
/// reaches it — see that module's "what this gate does NOT touch" list,
/// which names `viewed`).
pub async fn put_hunk_viewed(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<i64>,
    Json(body): Json<HunkViewedBody>,
) -> Result<impl IntoResponse, ApiError> {
    let (_review, _, _) = require_review(&state, id).await?;
    safe_rel_path(&body.path)?;
    if !is_hunk_id(&body.hunk_id) {
        return Err(ApiError::bad_request(format!(
            "hunk_id must be 1-64 lowercase alphanumerics, got {:?}",
            body.hunk_id
        )));
    }
    let hunk_id = body.hunk_id.clone();
    let path = body.path.clone();
    let now = now_unix();
    state
        .store
        .run_blocking(move |store| store.upsert_hunk_viewed(id, &hunk_id, &path, now))
        .await?;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({
            "review_id": id,
            "hunk_id": body.hunk_id,
            "path": body.path,
        })),
    ))
}

/// `DELETE /api/reviews/{id}/hunk-viewed/{hunk_id}` — loopback-only.
/// 404s an id that was never marked, exactly as `delete_viewed` does for a
/// path: "nothing to unmark" is a miss, not a silent success.
pub async fn delete_hunk_viewed(
    State(state): State<SharedState>,
    AxumPath((id, hunk_id)): AxumPath<(i64, String)>,
) -> Result<impl IntoResponse, ApiError> {
    let (_review, _, _) = require_review(&state, id).await?;
    if !is_hunk_id(&hunk_id) {
        return Err(ApiError::bad_request(format!(
            "hunk_id must be 1-64 lowercase alphanumerics, got {hunk_id:?}"
        )));
    }
    let id_c = hunk_id.clone();
    let ok = state
        .store
        .run_blocking(move |store| store.delete_hunk_viewed(id, &id_c))
        .await?;
    if !ok {
        return Err(ApiError::not_found(format!(
            "no viewed entry for hunk {hunk_id:?}"
        )));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/reviews/gc` — manual GC (same logic capture uses). Loopback.
#[derive(Debug, Deserialize)]
pub struct GcBody {
    #[serde(default)]
    pub review_id: Option<i64>,
}

pub async fn gc_reviews(
    State(state): State<SharedState>,
    Json(body): Json<GcBody>,
) -> Result<impl IntoResponse, ApiError> {
    let store = state.store.clone();
    let review_stores = state.review_stores.clone();
    let repos = state.repos.clone();
    let max = state.review.max_patchsets;
    let deleted = crate::review_jobs::spawn_blocking_tracked(move || {
        gc_patchsets(&store, &review_stores, &repos, body.review_id, max)
    })
    .await
    .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({
            "schema": SCHEMA,
            "deleted": deleted,
            "max_patchsets": max,
        })),
    ))
}

/// The store+git compute behind `GET /api/reviews` — pure w.r.t. its
/// caller's async machinery (takes `&Store` + an already-fetched `rows`,
/// no `SharedState`/HTTP), so it runs entirely inside ONE `run_blocking`
/// trip AND is directly measurable/testable without a daemon (same "pure
/// composition, thin route" shape `review_inbox::compose_rows` /
/// `review_findings::recurring_findings` already establish in this crate).
///
/// PF-K1 — replaces the old per-review sequential-await loop (2026-08-31
/// incident doc, superseded here): `latest_patchset` / `get_review_pr_
/// binding` / `get_review_report` / `list_viewed` were each their own
/// round trip PER ROW. Every review id in `rows` is now batched through
/// ONE `IN (…)` query each (`store::latest_patchsets` /
/// `get_review_pr_bindings` / `get_review_reports` / `list_viewed_batch`).
/// The git work stays per review (distinct `(base_sha, tip_sha)` pairs) and
/// runs synchronously in THIS one call. The changed paths come from
/// [`changed_paths`]: one git process for a diff this daemon has not read
/// yet, none afterwards. A blob is read only for a path that carries a viewed
/// mark ([`count_viewed`]), and memoized by `(path, tip_sha)` in
/// `blob_sha_cache` for this request alone: unlike a diff, `ls-tree` resolves
/// the path against the directory it runs in, so the answer must not outlive
/// the root it came from. The VIEWED-credit GATE is each review's OWN diff
/// paths, so a mark can never leak credit into a review that doesn't have
/// that path in its own diff, even if two reviews share a `tip_sha`.
/// `repo_id` is a single value for the whole call (`list_reviews` scopes
/// to one repo), so `open_annotations` is computed as ONE `open_annotation_
/// counts_by_path` call over the UNION of every review's changed paths,
/// then summed per review over its own DEDUPED path set — `IN (…)`
/// counting semantics never double-count a duplicate path, so dedup before
/// summing is required for byte-identical parity with the old per-review
/// `COUNT(*) … path IN (…)` call.
pub fn compose_review_list_rows(
    store: &Store,
    repo_root: &GitCtx,
    repo_id: i64,
    rows: Vec<ReviewRow>,
) -> Result<Vec<serde_json::Value>, ApiError> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let review_ids: Vec<i64> = rows.iter().map(|r| r.id).collect();

    let latest_map = store.latest_patchsets(&review_ids)?;
    let binding_map = store.get_review_pr_bindings(&review_ids)?;
    let report_map = store.get_review_reports(&review_ids)?;
    let viewed_map = store.list_viewed_batch(&review_ids)?;

    let mut blob_sha_cache: HashMap<(String, String), String> = HashMap::new();
    #[derive(Default)]
    struct DiffInfo {
        paths: Arc<Vec<String>>,
        viewed_count: usize,
    }
    let mut diffs: HashMap<i64, DiffInfo> = HashMap::with_capacity(rows.len());
    for review in &rows {
        let Some(ps) = latest_map.get(&review.id) else {
            continue;
        };
        let paths = changed_paths(repo_root, &ps.base_sha, &ps.tip_sha).unwrap_or_default();
        let viewed = viewed_map.get(&review.id).map_or(&[][..], Vec::as_slice);
        let viewed_count = count_viewed(&paths, viewed, |p| {
            blob_sha_cache
                .entry((p.to_string(), ps.tip_sha.clone()))
                .or_insert_with(|| {
                    repo_root
                        .read_with_fallback(|r| blob_sha_at(r, &ps.tip_sha, p))
                        .unwrap_or_default()
                })
                .clone()
        });
        diffs.insert(
            review.id,
            DiffInfo {
                paths,
                viewed_count,
            },
        );
    }

    // ONE open-annotation-count query over the union of every review's
    // changed paths (same `repo_id` for the whole request) instead of one
    // per review.
    let mut union_paths: Vec<String> = diffs
        .values()
        .flat_map(|d| d.paths.iter().cloned())
        .collect();
    union_paths.sort_unstable();
    union_paths.dedup();
    let ann_counts = store.open_annotation_counts_by_path(repo_id, &union_paths)?;

    let mut out = Vec::with_capacity(rows.len());
    for review in rows {
        let latest = latest_map.get(&review.id).cloned();
        let diff = diffs.remove(&review.id).unwrap_or_default();
        let mut unique_paths: Vec<&String> = diff.paths.iter().collect();
        unique_paths.sort_unstable();
        unique_paths.dedup();
        let open_ann: i64 = unique_paths
            .iter()
            .map(|p| ann_counts.get(*p).copied().unwrap_or(0))
            .sum();

        let (verdict, verdict_stale) = verdict_block(&review, latest.as_ref().map(|p| p.ps_number));
        // PRR-R4 (R2 leftover) — surface the PR binding + report summary on
        // every list row too, not just `GET /reviews/{id}` (see
        // `pr_binding_and_report_fields`'s own doc).
        let binding = binding_map.get(&review.id).cloned().unwrap_or_default();
        let report = report_map.get(&review.id).cloned().unwrap_or_default();

        let mut row = serde_json::json!({
            "id": review.id,
            "repo": review.repo,
            "title": review.title,
            "base_ref": review.base_ref,
            "head_ref": review.head_ref,
            "session_id": review.session_id,
            "state": review.state,
            "created_at": review.created_at,
            "updated_at": review.updated_at,
            "latest_ps": latest.as_ref().map(|p| p.ps_number),
            "files_count": diff.paths.len(),
            "viewed_count": diff.viewed_count,
            "open_annotations": open_ann,
            "verdict": verdict,
            "verdict_stale": verdict_stale,
        });
        merge_pr_binding_and_report_fields(&mut row, &binding, &report);
        out.push(row);
    }
    Ok(out)
}

/// `GET /api/reviews?repo=[&state=]`
pub async fn list_reviews(
    State(state): State<SharedState>,
    Query(params): Query<ListReviewsParams>,
) -> Result<impl IntoResponse, ApiError> {
    list_reviews_with_gh(
        state,
        params,
        crate::review_store::GhCli::from_process_env(),
    )
    .await
}

/// [`list_reviews`] with an explicit `gh`.
pub(crate) async fn list_reviews_with_gh(
    state: SharedState,
    params: ListReviewsParams,
    gh: crate::review_store::GhCli,
) -> Result<impl IntoResponse, ApiError> {
    let (repo, repo_id) = find_repo(&state, &params.repo)?;
    if let Some(s) = params.state.as_deref() {
        if s != "open" && s != "closed" {
            return Err(ApiError::bad_request(format!(
                "state must be open|closed, got {s:?}"
            )));
        }
    }
    let repo_name = params.repo.clone();
    let state_filter = params.state.clone();
    let root = GitCtx::resolve_entry(&state.store, repo).await;
    // PF-K1 (2026-08-31 incident doc, store/mod.rs) — the whole list compose
    // (store batch fan-out + per-review git diff + CPU-only aggregation)
    // is now ONE blocking-pool trip, down from one initial fetch plus up
    // to three more PER REVIEW.
    let mut out = state
        .store
        .run_blocking(move |store| -> Result<_, ApiError> {
            let rows = store.list_reviews(&repo_name, state_filter.as_deref())?;
            compose_review_list_rows(store, &root, repo_id, rows)
        })
        .await?;
    attach_live_pr_meta_reasons(&state, repo, &mut out, gh).await;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({
            "schema": SCHEMA,
            "reviews": out,
        })),
    ))
}

/// `GET /api/reviews/{id}`
pub async fn get_review(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<i64>,
) -> Result<impl IntoResponse, ApiError> {
    get_review_with_gh(state, id, crate::review_store::GhCli::from_process_env()).await
}

/// [`get_review`] with an explicit `gh`.
pub(crate) async fn get_review_with_gh(
    state: SharedState,
    id: i64,
    gh: crate::review_store::GhCli,
) -> Result<impl IntoResponse, ApiError> {
    let (review, repo, _) = require_review(&state, id).await?;
    let pss = state
        .store
        .run_blocking(move |store| store.list_patchsets(id))
        .await?;
    let root = GitCtx::resolve_entry(&state.store, repo).await;
    let mut patchsets = Vec::with_capacity(pss.len());
    for ps in pss {
        let root2 = root.clone();
        let base = ps.base_sha.clone();
        let tip = ps.tip_sha.clone();
        let count = crate::review_jobs::spawn_blocking_tracked(move || {
            root2.read_with_fallback(|r| commit_count(r, &base, &tip))
        })
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .unwrap_or(0);
        // RS-U6 — additive per-patchset `kind` / `base_tip_sha` (NULL on a
        // legacy patchset).
        let n = ps.ps_number;
        let fields = state
            .store
            .run_blocking(move |store| store.get_patchset_base(id, n))
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
        patchsets.push(serde_json::json!({
            "ps_number": ps.ps_number,
            "tip_sha": short_sha(&ps.tip_sha),
            "tip_sha_full": ps.tip_sha,
            "base_sha": short_sha(&ps.base_sha),
            "base_sha_full": ps.base_sha,
            "captured_at": ps.captured_at,
            "commit_count": count,
            "kind": fields.kind,
            "base_tip_sha": fields.base_tip_sha,
        }));
    }
    let latest_ps = patchsets
        .last()
        .and_then(|p| p.get("ps_number"))
        .and_then(|v| v.as_i64());
    let (verdict, verdict_stale) = verdict_block(&review, latest_ps);
    // RS-U7 (D20) — additive; see `verdict_scope_changed`'s own doc. Both
    // tips come from the SAME `patchsets` vec built above, so this costs no
    // extra query.
    let verdict_tip = review.verdict_ps.and_then(|vp| {
        patchsets
            .iter()
            .find(|p| p.get("ps_number").and_then(|v| v.as_i64()) == Some(vp))
            .and_then(|p| p.get("tip_sha_full"))
            .and_then(|v| v.as_str())
    });
    let latest_tip = patchsets
        .last()
        .and_then(|p| p.get("tip_sha_full"))
        .and_then(|v| v.as_str());
    let verdict_scope_changed_val =
        verdict_scope_changed(&review, latest_ps, verdict_tip, latest_tip);
    // PRR-R4 (R2 leftover) — see `pr_binding_and_report_fields`'s own doc.
    let (binding, report) = state
        .store
        .run_blocking(move |store| -> Result<_, ApiError> {
            let binding = store.get_review_pr_binding(id)?.unwrap_or_default();
            let report = store.get_review_report(id)?.unwrap_or_default();
            Ok((binding, report))
        })
        .await?;
    let mut body = serde_json::json!({
        "schema": SCHEMA,
        "id": review.id,
        "repo": review.repo,
        "title": review.title,
        "base_ref": review.base_ref,
        "head_ref": review.head_ref,
        "session_id": review.session_id,
        "state": review.state,
        "created_at": review.created_at,
        "updated_at": review.updated_at,
        "patchsets": patchsets,
        "verdict": verdict,
        "verdict_stale": verdict_stale,
        "verdict_scope_changed": verdict_scope_changed_val,
    });
    merge_pr_binding_and_report_fields(&mut body, &binding, &report);
    attach_live_pr_meta_reasons(&state, repo, std::slice::from_mut(&mut body), gh).await;
    // RS-U6 — additive `base{…}` + `warnings[]` (README §12). Legacy rows
    // are classified on read, never rewritten.
    let latest_mb = patchsets
        .last()
        .and_then(|p| p.get("base_sha_full"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let (base, warnings) = review_base_block_async(&state, &review, &repo.path, latest_mb).await;
    body["base"] = serde_json::json!(base);
    body["warnings"] = serde_json::json!(warnings);
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(body)))
}

/// Resolve `?ps=` (or latest). Shared by `/files`, `/risk`, `/map`, `/reading-order`.
pub(crate) fn resolve_ps(
    store: &Store,
    review_id: i64,
    ps: Option<&str>,
) -> Result<ReviewPatchsetRow, ApiError> {
    match ps {
        None | Some("latest") | Some("") => store
            .latest_patchset(review_id)?
            .ok_or_else(|| ApiError::not_found("review has no patchsets")),
        Some(s) => {
            let n: i64 = s
                .parse()
                .map_err(|_| ApiError::bad_request(format!("invalid ps: {s:?}")))?;
            store
                .get_patchset(review_id, n)?
                .ok_or_else(|| ApiError::not_found(format!("no patchset {n}")))
        }
    }
}

/// `GET /api/reviews/{id}/files?ps=`
pub async fn review_files(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<i64>,
    Query(params): Query<FilesParams>,
) -> Result<impl IntoResponse, ApiError> {
    let (_review, repo, repo_id) = require_review(&state, id).await?;
    let ps_param = params.ps.clone();
    let ps = state
        .store
        .run_blocking(move |store| resolve_ps(store, id, ps_param.as_deref()))
        .await?;
    let git_ctx = GitCtx::resolve_entry(&state.store, repo).await;
    let root = git_ctx.clone();
    let base = ps.base_sha.clone();
    let tip = ps.tip_sha.clone();
    let files =
        crate::review_jobs::spawn_blocking_tracked(move || files_changed(&root, &base, &tip))
            .await
            .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;

    let paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
    // V73-K2a — `hunks_viewed` rides the SAME single `run_blocking` hop as
    // the file-level viewed map and the annotation counts: a third round
    // trip for a set this small would be the N+1 shape the perf sweep
    // spent a milestone removing.
    let (viewed, hunk_viewed, ann_counts) = state
        .store
        .run_blocking(move |store| -> Result<_, ApiError> {
            let viewed = store.list_viewed(id)?;
            let hunk_viewed = store.list_hunk_viewed(id)?;
            let ann_counts = store.open_annotation_counts_by_path(repo_id, &paths)?;
            Ok((viewed, hunk_viewed, ann_counts))
        })
        .await?;
    let viewed_map: HashMap<String, String> =
        viewed.into_iter().map(|v| (v.path, v.blob_sha)).collect();

    let mut out = Vec::with_capacity(files.len());
    for f in &files {
        let root = git_ctx.clone();
        let tip = ps.tip_sha.clone();
        let path = f.path.clone();
        let blob = crate::review_jobs::spawn_blocking_tracked(move || {
            root.read_with_fallback(|r| blob_sha_at(r, &tip, &path))
        })
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .unwrap_or_default();
        let viewed_blob = viewed_map.get(&f.path);
        let (viewed_flag, viewed_stale) = match viewed_blob {
            Some(vb) if vb == &blob => (true, false),
            Some(_) => (true, true), // row exists but content changed
            None => (false, false),
        };
        out.push(serde_json::json!({
            "path": f.path,
            "old_path": f.old_path,
            "status": f.status,
            "additions": f.insertions,
            "deletions": f.deletions,
            "blob_sha": blob,
            "viewed": viewed_flag,
            "viewed_stale": viewed_stale,
            "open_annotations": ann_counts.get(&f.path).copied().unwrap_or(0),
        }));
    }
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({
            "schema": SCHEMA,
            "review_id": id,
            "ps_number": ps.ps_number,
            "base_sha": ps.base_sha,
            "tip_sha": ps.tip_sha,
            "files": out,
            // V73-K2a — ADDITIVE. The per-hunk viewed set for this whole
            // review, path-then-hunk ordered. It is NOT scoped to `ps`:
            // a hunk id is a content address (`kbc-hunkid/1`), so the same
            // change carries its own viewed mark across patchsets by
            // construction — which is the entire reason the id is content-
            // addressed rather than positional. A client that does not know
            // this field reads exactly what it read before.
            "hunks_viewed": hunk_viewed
                .iter()
                .map(|h| serde_json::json!({ "hunk_id": h.hunk_id, "path": h.path }))
                .collect::<Vec<_>>(),
        })),
    ))
}

/// `GET /api/reviews/{id}/interdiff?from=&to=`
pub async fn review_interdiff(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<i64>,
    Query(params): Query<InterdiffParams>,
) -> Result<impl IntoResponse, ApiError> {
    let (_review, repo, _) = require_review(&state, id).await?;
    let (from, to) = (params.from, params.to);
    let (from_ps, to_ps) = state
        .store
        .run_blocking(move |store| -> Result<_, ApiError> {
            let from_ps = store
                .get_patchset(id, from)?
                .ok_or_else(|| ApiError::not_found(format!("no patchset {from}")))?;
            let to_ps = store
                .get_patchset(id, to)?
                .ok_or_else(|| ApiError::not_found(format!("no patchset {to}")))?;
            Ok((from_ps, to_ps))
        })
        .await?;

    let root = GitCtx::resolve_entry(&state.store, repo).await;
    let from_tip = from_ps.tip_sha.clone();
    let to_tip = to_ps.tip_sha.clone();
    let files = {
        let r = root.clone();
        let a = from_tip.clone();
        let b = to_tip.clone();
        crate::review_jobs::spawn_blocking_tracked(move || {
            // Interdiff files = name-status+numstat between the two TIPs.
            if !is_full_sha(&a) || !is_full_sha(&b) {
                return Err(ReviewGitError::BadSha(format!("{a}..{b}")));
            }
            let range = format!("{a}..{b}");
            r.read_with_fallback(|g| history::diff_files(g, "diff", &["-M", &range]))
                .map_err(Into::into)
        })
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??
    };

    let range_diff = {
        let r = root.clone();
        // Four daemon-resolved shas from the patchset rows — never caller
        // text, so `Revspec::trusted` (V70-A2, SEC-17) is the honest
        // constructor; the ranges are still assembled by `RefRange`
        // rather than by hand.
        let old_range = crate::git::RefRange::new(
            crate::git::Revspec::trusted(from_ps.base_sha.clone()),
            crate::git::Revspec::trusted(from_ps.tip_sha.clone()),
            false,
        );
        let new_range = crate::git::RefRange::new(
            crate::git::Revspec::trusted(to_ps.base_sha.clone()),
            crate::git::Revspec::trusted(to_ps.tip_sha.clone()),
            false,
        );
        crate::review_jobs::spawn_blocking_tracked(move || {
            r.read_with_fallback(|g| history::range_diff::range_diff(g, &old_range, &new_range))
        })
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| ApiError::bad_request(e.to_string()))?
    };

    let files_out: Vec<_> = files
        .iter()
        .map(|f| {
            serde_json::json!({
                "path": f.path,
                "old_path": f.old_path,
                "status": f.status,
                "additions": f.insertions,
                "deletions": f.deletions,
            })
        })
        .collect();

    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({
            "schema": SCHEMA,
            "review_id": id,
            "from": params.from,
            "to": params.to,
            "from_tip": from_ps.tip_sha,
            "to_tip": to_ps.tip_sha,
            "files": files_out,
            "range_diff": {
                "pairs": range_diff.pairs,
                "truncated": range_diff.truncated,
            },
        })),
    ))
}

/// `GET /api/reviews/{id}/annotations` — open annotations on latest
/// patchset's change set. Carry-forward = existing live re-anchoring
/// (`stale` → exposed as `orphaned` for the review surface).
pub async fn review_annotations(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let (review, repo, repo_id) = require_review(&state, id).await?;
    let ps = state
        .store
        .run_blocking(move |store| store.latest_patchset(id))
        .await?
        .ok_or_else(|| ApiError::not_found("review has no patchsets"))?;
    let root = GitCtx::resolve_entry(&state.store, repo).await;
    let base = ps.base_sha.clone();
    let tip = ps.tip_sha.clone();
    let files =
        crate::review_jobs::spawn_blocking_tracked(move || files_changed(&root, &base, &tip))
            .await
            .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    let paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
    let rows = state
        .store
        .run_blocking(move |store| store.list_open_annotations_on_paths(repo_id, &paths))
        .await?;

    // Group by path; expose orphaned (= stale from live re-anchor) if we
    // can resolve cheaply. For the review surface we re-resolve against
    // the working tree like list_open_annotations does.
    let mut by_path: HashMap<String, Vec<serde_json::Value>> = HashMap::new();
    let mut content_cache: HashMap<String, String> = HashMap::new();
    for row in rows {
        let content = if let Some(c) = content_cache.get(&row.path) {
            c.clone()
        } else {
            // V70-A2 (SEC-13) — same containment as `routes`' annotation
            // re-anchor read: a stored path is a once-user-supplied path.
            let c = crate::routes::anchor_text(&repo.path, &row.path);
            content_cache.insert(row.path.clone(), c.clone());
            c
        };
        // Resolve via annotations::resolve when there's a selection anchor.
        let orphaned = if let Some(anchor_json) = row.anchor.as_deref() {
            if let Ok(anchor) = serde_json::from_str::<kb_core::review::Anchor>(anchor_json) {
                let r = crate::annotations::resolve(&content, &anchor);
                r.stale
            } else {
                false
            }
        } else {
            false
        };
        by_path
            .entry(row.path.clone())
            .or_default()
            .push(serde_json::json!({
                "id": row.id,
                "path": row.path,
                "intent": row.intent,
                "body": row.body,
                "author": row.author,
                "created_at": row.created_at,
                "orphaned": orphaned,
            }));
    }

    let groups: Vec<_> = by_path
        .into_iter()
        .map(|(path, annotations)| serde_json::json!({ "path": path, "annotations": annotations }))
        .collect();

    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({
            "schema": SCHEMA,
            "review_id": id,
            "repo": review.repo,
            "ps_number": ps.ps_number,
            "groups": groups,
        })),
    ))
}

// --- V3.2-B2 review-risk composite ----------------------------------------

pub const RISK_SCHEMA: &str = "review-risk/1";

/// `GET /api/reviews/{id}/risk` — per-file attention composite over the
/// latest patchset. Counters only at query time (path_stats / author_stats /
/// session_signals); one git diff for the change set (same as `/files`).
/// Never a quality verdict — terms are the substance.
pub async fn review_risk_route(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let (review, repo, repo_id) = require_review(&state, id).await?;
    let ps = state
        .store
        .run_blocking(move |store| resolve_ps(store, id, None))
        .await?;
    let root = GitCtx::resolve_entry(&state.store, repo).await;
    let base = ps.base_sha.clone();
    let tip = ps.tip_sha.clone();
    let store = state.store.clone();
    let repo_name = review.repo.clone();
    let session_id = review.session_id.clone();

    let out = crate::review_jobs::spawn_blocking_tracked(move || {
        review_risk_sync(
            &store,
            repo_id,
            &root,
            &repo_name,
            id,
            ps.ps_number,
            &base,
            &tip,
            session_id.as_deref(),
        )
    })
    .await
    .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;

    Ok(([(header::CACHE_CONTROL, "no-store")], Json(out)))
}

#[allow(clippy::too_many_arguments)] // pure fan-in from one route; a struct would just rename locals
fn review_risk_sync(
    store: &Store,
    repo_id: i64,
    repo_root: &GitCtx,
    repo_name: &str,
    review_id: i64,
    ps_number: i64,
    base_sha: &str,
    tip_sha: &str,
    review_session_id: Option<&str>,
) -> Result<serde_json::Value, ApiError> {
    use crate::behavioral::{
        hotspot_rank_norm, is_session_author, pain_from_signals, relative_churn, review_risk_score,
        session_id_from_author, stored_fail_term, RiskTermInputs, MAJOR_SHARE_THRESHOLD,
    };

    let files = files_changed(repo_root, base_sha, tip_sha)?;

    // Hotspot ranks from path_stats counters only (no git history walk).
    let path_rows = store.list_path_stats(repo_id)?;
    let churns: Vec<u64> = path_rows
        .iter()
        .map(|r| (r.lines_added + r.lines_deleted).max(0) as u64)
        .collect();
    let ranks = crate::behavioral::dense_ranks_desc(&churns);
    let total_paths = path_rows.len();
    let rank_by_path: HashMap<String, u32> = path_rows
        .iter()
        .enumerate()
        .map(|(i, r)| (r.path.clone(), ranks[i]))
        .collect();

    let mut file_out = Vec::with_capacity(files.len());
    for f in &files {
        let loc = crate::behavioral::complexity_for_path(repo_root.work_tree().path(), &f.path).loc;
        let rel_churn = relative_churn(f.insertions as i64, f.deletions as i64, loc);

        let authors = store.author_stats_for(repo_id, &f.path).unwrap_or_default();
        let humans: Vec<_> = authors
            .iter()
            .filter(|a| !is_session_author(&a.author))
            .collect();
        let total_h: i64 = humans.iter().map(|a| a.commits).sum();
        let ownership_minor = if total_h <= 0 {
            None
        } else {
            let minor_share: f64 = humans
                .iter()
                .map(|a| a.commits as f64 / total_h as f64)
                .filter(|&s| s <= MAJOR_SHARE_THRESHOLD)
                .sum();
            Some(minor_share.clamp(0.0, 1.0))
        };

        let hotspot_rank = rank_by_path
            .get(&f.path)
            .map(|&r| hotspot_rank_norm(r, total_paths));

        // agent_first_touch: producing session is the earliest session:* row.
        let agent_first_touch = match review_session_id {
            Some(sid) => {
                let earliest = store
                    .earliest_session_author(repo_id, &f.path)
                    .ok()
                    .flatten();
                match earliest {
                    Some((author, _)) => Some(session_id_from_author(&author) == Some(sid)),
                    None => {
                        // No session authors on path at all.
                        let has_this = authors
                            .iter()
                            .any(|a| session_id_from_author(&a.author) == Some(sid));
                        if has_this {
                            Some(true)
                        } else {
                            None
                        }
                    }
                }
            }
            None => None,
        };

        let session_pain = match review_session_id {
            Some(sid) => store
                .session_signals_for(repo_id, sid)
                .ok()
                .flatten()
                .map(|s| pain_from_signals(s.error_count, stored_fail_term(s.fail_count)).score),
            None => None,
        };

        let inputs = RiskTermInputs {
            relative_churn: rel_churn,
            ownership_minor,
            hotspot_rank,
            agent_first_touch,
            session_pain,
        };
        let risk = review_risk_score(&inputs);
        let (risk_json, inputs_missing) = match risk {
            Some(r) => {
                let missing: Vec<String> =
                    r.inputs_missing.iter().map(|s| (*s).to_string()).collect();
                (
                    serde_json::json!({
                        "score": r.score,
                        "terms": {
                            "relative_churn": r.terms.relative_churn,
                            "ownership_minor": r.terms.ownership_minor,
                            "hotspot_rank": r.terms.hotspot_rank,
                            "agent_first_touch": r.terms.agent_first_touch,
                            "session_pain": r.terms.session_pain,
                        },
                    }),
                    missing,
                )
            }
            None => (
                serde_json::Value::Null,
                vec![
                    "relative_churn".into(),
                    "ownership_minor".into(),
                    "hotspot_rank".into(),
                    "agent_first_touch".into(),
                    "session_pain".into(),
                ],
            ),
        };

        file_out.push(serde_json::json!({
            "path": f.path,
            "risk": risk_json,
            "inputs_missing": inputs_missing,
        }));
    }

    Ok(serde_json::json!({
        "schema": RISK_SCHEMA,
        "review_id": review_id,
        "repo": repo_name,
        "ps_number": ps_number,
        "files": file_out,
        "note": "Ranks ATTENTION for review triage — not code quality. \
                 Terms are the substance; score is a documented weighted sum \
                 of AVAILABLE terms only, renormalized over what exists. \
                 Missing inputs are named in inputs_missing; risk is null \
                 when nothing is computable (never a default 0 that reads as fine).",
    }))
}

// ── PRR-R2: PR binding routes + report + artifact hint ──────────────────
//
// kb v0.39 "The PR Room" (T2), unit R2 — Phase 2 of design-server.md
// (routes 1–7) plus the addendum-2 GitHub-conversation raw reads
// (`list_reviews`/`mergeStateStatus`, wired in `github.rs`/`routes.rs`).
// Builds ON PRR-R1's store layer (`get_review_pr_binding`/
// `set_review_pr_binding`/`set_review_pr_meta`/`set_review_artifact_hint`/
// `get_review_report`/`set_review_report`, already shipped) — this unit
// adds ONLY the HTTP surface + one new store lookup
// (`get_review_by_pr_binding`, the duplicate-binding pre-check).
//
// Design fill-in (flagged here for a later phase to revisit if wrong):
// `create_review_pr`'s git-fetch step (`fetch_pr_ref`, reused from
// `prs_fetch_route`) is LOAD-BEARING but deliberately does NOT gate on
// `github::github_repo` succeeding — mirroring `prs_fetch_route`'s own
// documented precedent ("the fetch mechanics themselves are host-agnostic").
// `github_repo` resolution is instead used ONLY to decide (a) `pr_repo_slug`
// (falls back to the raw configured origin URL, or `"unknown"` with no
// origin at all, when it isn't recognisably GitHub) and (b) whether the
// GitHub metadata-enrichment call is attempted at all (skipped, degrading
// exactly like any other enrichment failure, when the origin isn't
// GitHub-shaped). This lets `create_review_pr` bind a review to a PR number
// fetched from ANY git host — same flexibility `prs_fetch_route` already
// has — while GitHub-specific metadata naturally only works when the origin
// really is github.com.

/// `POST /api/reviews/pr` body (design doc §2 row 1).
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Deserialize)]
pub struct CreateReviewPrBody {
    pub repo: String,
    pub pr_number: u32,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub base_ref: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub title: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub session_id: Option<String>,
    /// RS-U6 — the PR's target branch as the CALLER knows it (an agent
    /// that already holds `gh`): the resolution chain's `caller` rung,
    /// below the forge API and above the assumed default branch.
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub caller_base_ref: Option<String>,
    /// V76-R1c — the CLI `--gh-token-from-cli` path. The CLI runs
    /// `gh auth token` itself and sends the value here. Loopback-only,
    /// never persisted, never logged. Refused off loopback even if this
    /// route later graduates off the loopback-only sub-router.
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub gh_token: Option<String>,
}

/// V76-R1a `?async=` + V76-R1b `?on_closed=reopen|new` on `POST /api/reviews/pr`.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Deserialize, Default)]
pub struct StartPrParams {
    #[serde(default, rename = "async")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub async_: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub on_closed: Option<String>,
}

impl StartPrParams {
    /// `?async=1`/`true`/`yes` opt into the daemon-side job
    /// (`crate::review_jobs`); everything else — absent, `0`, `false` —
    /// keeps the synchronous behaviour byte-identical to the pre-V76
    /// route. The server cannot know a fetch's cost ahead of time, so
    /// "the fetch will take time" is the CALLER's statement: `kb-code
    /// review start-pr` always sends `?async=1` and polls the job.
    pub fn wants_async(&self) -> bool {
        matches!(
            self.async_.as_deref(),
            Some("1") | Some("true") | Some("yes")
        )
    }
}

/// Reuse an existing PR-bound review: fetch the PR ref, capture a patchset
/// if the `(tip, merge-base)` pair moved, stamp `pr_head_sha`, and —
/// `reopen` — reopen a closed review. Returns 200 with `reused: true`.
/// Lives inside [`create_review_pr_value`] so the async job path gets the
/// same behaviour. RS-U6: with a ready review store the fetch (base branch +
/// PR head) lands in the store, a PR retarget is followed when `set_by=auto`
/// (D15), and `minted` is the pair dedup's own answer.
///
/// RS-U10b review fix: the reopen is written only AFTER a successful
/// capture — a failed fetch or a typed refusal (`base-vanished`) leaves the
/// review closed. `known_forge_base` = the forge's `base.ref` the caller
/// already read (`review sync`), so the API is not asked twice; `None` =
/// read it here.
pub(crate) async fn reuse_pr_review(
    state: &SharedState,
    repo: &RepoEntry,
    existing: ReviewRow,
    pr_number: u32,
    reopen: bool,
    github: &crate::github::GithubClient,
    known_forge_base: Option<Option<String>>,
) -> Result<(StatusCode, serde_json::Value), ApiError> {
    let id = existing.id;
    let reopen = reopen && existing.state != "open";

    if let Some(handle) = admit_store(state, &existing.repo).await? {
        let review = state
            .store
            .run_blocking(move |store| {
                store
                    .get_review(id)?
                    .ok_or_else(|| ApiError::not_found(format!("no such review: {id}")))
            })
            .await?;
        let (forge_base_ref, api_warnings) = match known_forge_base {
            Some(known) => (known, vec![]),
            None => {
                forge_pr_base_ref(
                    state,
                    &handle,
                    &repo.name,
                    pr_number,
                    github.with_api_credential(None, crate::github::ApiBinding::Unbound),
                    crate::review_store::GhCli::from_process_env(),
                )
                .await
            }
        };
        let member = store_member(state, &review.repo)?;
        let review2 = review.clone();
        let rc = Recapture {
            network: true,
            forge_base_ref,
            api_warnings,
            ..Recapture::default()
        };
        let r = with_store_ctx(state, handle, member, move |ctx| {
            ctx.recapture(&review2, &rc)
        })
        .await??;
        let set_by = r
            .effective
            .policy()
            .map(|p| p.set_by.as_str())
            .unwrap_or("legacy");
        let base = base_out(
            &r.effective,
            set_by,
            &r.status,
            Some(&r.outcome.ps.base_sha),
        );
        if reopen {
            reopen_review(state, &existing).await?;
        }
        return reuse_envelope(state, id, pr_number, &r.outcome, base, r.warnings).await;
    }

    let root_for_fetch = repo.path.clone();
    let (_target_ref, fetched_sha) = crate::review_jobs::spawn_blocking_tracked(move || {
        crate::github::fetch_pr_ref(&root_for_fetch, pr_number)
    })
    .await
    .map_err(|e| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("fetch task panicked: {e}"),
        )
    })?
    .map_err(|e| ApiError::bad_request(format!("PR fetch failed: {e}")))?;

    let review = state
        .store
        .run_blocking(move |store| {
            store
                .get_review(id)?
                .ok_or_else(|| ApiError::not_found(format!("no such review: {id}")))
        })
        .await?;

    // D15 (A6-5 completion) — the no-store path follows a PR retarget too:
    // when the forge's `base.ref` no longer matches the branch the stored
    // fallback `base_ref` tracks and kb (not a person) chose that base, the
    // review moves to the new target before the refresh + capture below.
    let mut review = review;
    let mut retarget_warning: Option<BaseWarningOut> = None;
    let forge_base: Option<String> = match known_forge_base {
        Some(known) => known,
        None => {
            let ctx = forge_ctx(state, repo, None).await;
            match ctx.repo_or_reason() {
                Ok(gh) => github
                    .get_pull(&gh.owner, &gh.name, pr_number as u64)
                    .await
                    .ok()
                    .map(|p| p.base_ref),
                Err(_) => None,
            }
        }
    };
    if let Some(forge_base) = forge_base.as_deref() {
        let recorded_source: Option<String> = {
            let id = review.id;
            state
                .store
                .run_blocking(move |store| store.get_review_pr_binding(id))
                .await?
                .and_then(|b| b.pr_meta_json)
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
                .and_then(|v| {
                    v.get("base_source")
                        .and_then(|b| b.as_str())
                        .map(str::to_string)
                })
        };
        if let Some(new_ref) =
            retarget_follow_ref(&review.base_ref, recorded_source.as_deref(), forge_base)
        {
            let root_c = repo.path.clone();
            let new_ref_c = new_ref.clone();
            let fetch_err = crate::review_jobs::spawn_blocking_tracked(move || {
                refresh_origin_base(&WorkTreeRoot::user_clone(&root_c), &new_ref_c)
            })
            .await
            .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            if fetch_err.is_none() {
                let (rid, nr) = (review.id, new_ref.clone());
                state
                    .store
                    .run_blocking(move |store| store.set_review_base_ref(rid, &nr))
                    .await?;
                retarget_warning = Some(crate::review_base::warning(
                    crate::review_base::warn::RETARGETED,
                    format!(
                        "the PR now targets {forge_base:?} (was {:?}); the review follows it",
                        origin_branch_of_base_ref(&review.base_ref).unwrap_or("")
                    ),
                ));
                review.base_ref = new_ref;
            } else {
                retarget_warning = Some(crate::review_base::warning(
                    crate::review_base::warn::PR_TARGET_DIFFERS,
                    format!(
                        "the PR targets {forge_base:?} but origin/{forge_base} could not be fetched; the review keeps {:?}",
                        review.base_ref
                    ),
                ));
            }
        }
    }

    // A6-5 — refresh the base branch too, before measuring the merge-base.
    let root_for_base = repo.path.clone();
    let base_ref_for_fetch = review.base_ref.clone();
    let base_refresh_warning = crate::review_jobs::spawn_blocking_tracked(move || {
        refresh_origin_base(
            &WorkTreeRoot::user_clone(&root_for_base),
            &base_ref_for_fetch,
        )
    })
    .await
    .map_err(|e| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("base fetch task panicked: {e}"),
        )
    })?;

    let store = state.store.clone();
    let bus = state.bus.clone();
    let root = repo.path.clone();
    let max = state.review.max_patchsets;
    let review2 = review.clone();
    let out = crate::review_jobs::spawn_blocking_tracked(move || {
        capture_patchset_outcome(
            &store,
            &bus,
            &WorkTreeRoot::user_clone(&root),
            &review2,
            max,
            false,
        )
    })
    .await
    .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;

    let fetched_sha_c = fetched_sha.clone();
    let now = now_unix();
    state
        .store
        .run_blocking(move |store| {
            let binding = store.get_review_pr_binding(id)?.unwrap_or_default();
            store.set_review_pr_meta(
                id,
                Some(&fetched_sha_c),
                binding.pr_meta_json.as_deref(),
                now,
            )
        })
        .await?;
    let (base, mut warnings) =
        review_base_block_async(state, &review, &repo.path, Some(out.ps.base_sha.clone())).await;
    if let Some(msg) = base_refresh_warning {
        warnings.push(crate::review_base::warning(
            crate::review_base::warn::BASE_REFRESH_FAILED,
            msg,
        ));
    }
    warnings.extend(retarget_warning);
    if reopen {
        reopen_review(state, &existing).await?;
    }
    reuse_envelope(state, id, pr_number, &out, base, warnings).await
}

/// D15 (no-store path) — the new `refs/remotes/origin/<forge_base>` a
/// stored fallback `base_ref` should move to when the PR was retargeted on
/// the forge, or `None` (nothing to follow). Only the daemon-chosen
/// `refs/remotes/origin/<b>` shape follows; a base a person set (`--base`,
/// recorded as `base_source: explicit`) never moves, and neither does a
/// pinned sha or local branch.
pub(crate) fn retarget_follow_ref(
    base_ref: &str,
    recorded_source: Option<&str>,
    forge_base: &str,
) -> Option<String> {
    if recorded_source == Some("explicit") || !crate::review_base::valid_branch_name(forge_base) {
        return None;
    }
    let current = origin_branch_of_base_ref(base_ref)?;
    (current != forge_base).then(|| format!("refs/remotes/origin/{forge_base}"))
}

/// A6-5 — the branch a stored fallback `base_ref` (`refs/remotes/origin/<b>`,
/// written by [`start_pr_base`]) tracks, or `None` for any other shape (a
/// pinned sha, a local branch, an explicit user ref — nothing to refresh).
fn origin_branch_of_base_ref(base_ref: &str) -> Option<&str> {
    base_ref
        .strip_prefix("refs/remotes/origin/")
        .filter(|b| !b.is_empty())
}

/// A6-5 — refresh the remote-tracking base a no-store review compares
/// against, with the same bounded fetch creation uses ([`fetch_remote_base`]).
/// `fetch_pr_ref` only moves `refs/kbc/pr/<n>`: without this a rebased PR is
/// diffed against the origin tip the clone last happened to fetch, and the
/// patchset swallows every target commit in between. A failure is returned as
/// a warning message (the capture still runs against what is there).
fn refresh_origin_base(repo_root: &dyn GitRoot, base_ref: &str) -> Option<String> {
    let b = origin_branch_of_base_ref(base_ref)?;
    let spec = match parse_user_ref(b) {
        Ok(s) => s,
        Err(e) => return Some(format!("base {base_ref} not refreshed: {e}")),
    };
    fetch_remote_base(repo_root, &spec).err().map(|e| {
        format!("origin/{b} could not be refreshed ({e}); the diff uses the last fetched tip")
    })
}

/// Reopen a closed review (the V76-R1b `on_closed=reopen` write). A unique
/// violation = another OPEN review already binds this PR → 409.
async fn reopen_review(state: &SharedState, existing: &ReviewRow) -> Result<(), ApiError> {
    let id = existing.id;
    let now = now_unix();
    let opened = state
        .store
        .run_blocking(move |store| -> Result<bool, ApiError> {
            match store.update_review(id, None, Some("open"), now) {
                Ok(v) => Ok(v),
                Err(e) => {
                    let msg = e.to_string();
                    if msg.to_ascii_lowercase().contains("unique") {
                        Err(ApiError::new(
                            StatusCode::CONFLICT,
                            format!(
                                "cannot reopen review {id}: another OPEN review is already bound to this PR — close or delete it first, or pass on_closed=new"
                            ),
                        )
                        .with_problem_type(ERR_REVIEW_CLOSED))
                    } else {
                        Err(e.into())
                    }
                }
            }
        })
        .await?;
    if !opened {
        return Err(ApiError::not_found(format!("no such review: {id}")));
    }
    emit_review_changed(&state.bus, id, &existing.repo, "meta", false);
    Ok(())
}

/// The 200 `reused: true` envelope (shared by both reuse paths).
async fn reuse_envelope(
    state: &SharedState,
    id: i64,
    pr_number: u32,
    out: &CaptureOutcome,
    base: ReviewBaseOut,
    warnings: Vec<BaseWarningOut>,
) -> Result<(StatusCode, serde_json::Value), ApiError> {
    let (updated, binding) = state
        .store
        .run_blocking(move |store| -> Result<_, ApiError> {
            let updated = store
                .get_review(id)?
                .ok_or_else(|| ApiError::not_found(format!("no such review: {id}")))?;
            let binding = store.get_review_pr_binding(id)?.unwrap_or_default();
            Ok((updated, binding))
        })
        .await?;

    let pr_meta_value: Option<serde_json::Value> = binding
        .pr_meta_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok());

    Ok((
        StatusCode::OK,
        serde_json::json!({
            "schema": SCHEMA,
            "id": updated.id,
            "repo": updated.repo,
            "title": updated.title,
            "base_ref": updated.base_ref,
            "head_ref": updated.head_ref,
            "session_id": updated.session_id,
            "state": updated.state,
            "created_at": updated.created_at,
            "updated_at": updated.updated_at,
            "latest_ps": out.ps.ps_number,
            "tip_sha": out.ps.tip_sha,
            "base_sha": out.ps.base_sha,
            "pr_number": pr_number,
            "pr_repo_slug": binding.pr_repo_slug,
            "pr_head_sha": binding.pr_head_sha,
            "pr_meta": pr_meta_value,
            "pr_meta_unavailable_reason": serde_json::Value::Null,
            "reused": true,
            // RS-U6 (D13) — the `(tip, merge-base)` pair dedup's answer.
            "minted": out.minted,
            "kind": out.kind,
            "base_tip_sha": out.base_tip_sha,
            "base": base,
            "warnings": warnings,
        }),
    ))
}

/// `POST /api/reviews/pr` — create a review bound to a GitHub PR + capture
/// ps1 off the fetched ref. LOOPBACK-ONLY (see the module doc + `router.rs`).
/// See the PRR-R2 section doc above for the git-fetch/github_repo decoupling.
///
/// V76-R1a: synchronous by default; `?async=1` runs the same flow as a
/// daemon-side job (`crate::review_jobs`).
///
/// V76-R1b: an OPEN existing (repo, PR) review is reused (200, capture if
/// the fetched head moved). A CLOSED existing review 409s
/// [`ERR_REVIEW_CLOSED`] unless `?on_closed=reopen` (reopen + capture) or
/// `?on_closed=new` (mint a new review id; the closed row keeps its
/// binding). Both the sync route and the async job share this via
/// [`create_review_pr_value`].
pub async fn create_review_pr(
    State(state): State<SharedState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: axum::http::HeaderMap,
    Query(params): Query<StartPrParams>,
    Json(mut body): Json<CreateReviewPrBody>,
) -> Result<axum::response::Response, ApiError> {
    // V76-R1c — the CLI-supplied GitHub token (`gh_token`, loopback-only)
    // is admitted ONCE here, ahead of BOTH the synchronous path and the
    // `?async=1` job path (the job keeps the body in memory only —
    // `review_jobs` persists nothing — and the token is never echoed).
    let is_loopback = kb_server::middleware::is_loopback_origin(
        Some(peer.ip()),
        &headers,
        &state.auth.trusted_proxies.load(),
    );
    body.gh_token =
        match crate::github::admit_cli_github_token(is_loopback, body.gh_token.as_deref()) {
            Ok(t) => t,
            Err(msg) => return Err(ApiError::bad_request(msg)),
        };
    let on_closed = parse_on_closed(params.on_closed.as_deref()).map_err(ApiError::bad_request)?;
    if params.wants_async() {
        return crate::review_jobs::start_or_attach(state, body, on_closed).await;
    }
    // RS-U10b review fix — the same per-repo lock `review sync` holds, so
    // the duplicate-binding check-then-insert cannot race a sync.
    let _serial = crate::review_sync::repo_guard(&state, &body.repo).await;
    let (status, value) = create_review_pr_value(&state, body, None, on_closed).await?;
    Ok(start_pr_value_response(status, value))
}

/// Render [`create_review_pr_value`]'s `(status, body)` as the HTTP
/// response. The closed-binding 409 is RFC 7807 problem+json
/// ([`ERR_REVIEW_CLOSED`]); everything else is ordinary JSON.
fn start_pr_value_response(status: StatusCode, value: serde_json::Value) -> Response {
    let problem = value.get("type").and_then(|v| v.as_str()) == Some(ERR_REVIEW_CLOSED);
    let mut resp = (status, [(header::CACHE_CONTROL, "no-store")], Json(value)).into_response();
    if problem {
        resp.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/problem+json"),
        );
    }
    resp
}

/// The whole start-pr flow as one value-producing coroutine — the body of
/// the pre-V76 `create_review_pr` handler, extracted so the synchronous
/// route and [`crate::review_jobs`]' async runner share ONE implementation
/// (and therefore one base ladder, one refusal, one envelope shape).
/// `job`, when `Some`, gets coarse stage updates for
/// `GET /api/reviews/jobs/{id}`'s `progress.stage`.
///
/// V76-R1a — the response envelope carries `base_source`
/// (`explicit`/`merge-base`/`local-default`, [`start_pr_base`]'s ladder);
/// the same value is merged into the stored `pr_meta_json` snapshot when
/// that snapshot exists. `pr_meta_json` is the review row's only JSON blob
/// (no migration), and it is wholesale-replaced by `review sweep` — which
/// therefore carries `base_source` FORWARD across refreshes
/// (`review_sweep.rs`). When GitHub enrichment is unavailable there is no
/// `pr_meta_json` at all and `base_source` lives ONLY on this envelope —
/// recorded here rather than silently fabricated into a snapshot the
/// degraded-metadata contract says is `null`.
///
/// V76-R1b — `on_closed` is the parsed `?on_closed=reopen|new` query. An
/// OPEN existing (repo, PR) review is reused; a CLOSED one 409s
/// [`ERR_REVIEW_CLOSED`] unless reopen/new. This lives HERE so the async
/// job cannot diverge from the sync route.
pub(crate) async fn create_review_pr_value(
    state: &SharedState,
    body: CreateReviewPrBody,
    job: Option<crate::review_jobs::JobHandle>,
    on_closed: Option<OnClosed>,
) -> Result<(StatusCode, serde_json::Value), ApiError> {
    create_review_pr_value_known(state, body, job, on_closed, None).await
}

/// [`create_review_pr_value`] with the forge's `base.ref` already read by
/// the caller (`review sync`, RS-U10b): the reuse path does not ask the API
/// again. `None` = read it here, as start-pr does.
pub(crate) async fn create_review_pr_value_known(
    state: &SharedState,
    body: CreateReviewPrBody,
    job: Option<crate::review_jobs::JobHandle>,
    on_closed: Option<OnClosed>,
    known_forge_base: Option<Option<String>>,
) -> Result<(StatusCode, serde_json::Value), ApiError> {
    // V76-R1c — request-time credential ladder (file > env > the admitted
    // CLI token > none); the same client serves the sync and the job path.
    let github = ambient(state).with_cli_token(body.gh_token.clone());
    let (repo, _repo_id) = find_repo(state, &body.repo)?;
    let repo_root = repo.path.clone();

    // Duplicate-binding pre-check. OPEN → reuse. CLOSED → 409 unless
    // on_closed=reopen|new. R1a's old "already bound" 409 is replaced by
    // this R1b ladder so both the sync route and the async job agree.
    let dup_repo = body.repo.clone();
    let dup_pr_number = body.pr_number as i64;
    if let Some(existing) = state
        .store
        .run_blocking(move |store| store.get_review_by_pr_binding(&dup_repo, dup_pr_number))
        .await?
    {
        if existing.state == "open" {
            return reuse_pr_review(
                state,
                repo,
                existing,
                body.pr_number,
                false,
                &github,
                known_forge_base,
            )
            .await;
        }
        match on_closed {
            None => {
                return Ok((StatusCode::CONFLICT, review_closed_error_body(existing.id)));
            }
            Some(OnClosed::Reopen) => {
                return reuse_pr_review(
                    state,
                    repo,
                    existing,
                    body.pr_number,
                    true,
                    &github,
                    known_forge_base,
                )
                .await;
            }
            Some(OnClosed::New) => {
                // Fall through and mint a new review id. The closed row
                // keeps its pr_number (V0042 open-only unique).
            }
        }
    }

    // Resolve owner/repo up front — used for `pr_repo_slug` and to decide
    // whether metadata enrichment is attempted at all (see the section doc).
    let repo_root_for_origin = repo_root.clone();
    let gh_repo_result = crate::review_jobs::spawn_blocking_tracked(move || {
        crate::github::github_repo(&repo_root_for_origin)
    })
    .await
    .map_err(|e| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("origin lookup task panicked: {e}"),
        )
    })?;
    let (gh_repo, pr_repo_slug) = match gh_repo_result {
        Ok(r) => {
            let slug = format!("{}/{}", r.owner, r.name);
            (Some(r), slug)
        }
        Err(crate::github::GithubError::NotGithubOrigin(url)) => (None, url),
        Err(_) => (None, "unknown".to_string()),
    };

    // RS-U6 — a ready review store: forge API first (the PR target rung,
    // README §6), then the resolution chain + ONE fetch of base branch and
    // PR head into the store, capture there. The user clone is never
    // written.
    if let Some(handle) = admit_store(state, &body.repo).await? {
        return create_review_pr_in_store(state, body, job, handle, github, gh_repo, pr_repo_slug)
            .await;
    }

    // The git fetch is LOAD-BEARING — 400 on failure, before any row is
    // written (design doc §2 row 1). Deliberately NOT `?` through
    // `impl From<GithubError> for ApiError` (that impl maps `FetchFailed`
    // to a 500 for `prs_fetch_route`'s own established contract) — here a
    // failed fetch is caller-attributable (bad PR number / unreachable
    // repo), so it is mapped to 400 explicitly for THIS route only.
    let number = body.pr_number;
    let root_for_fetch = repo_root.clone();
    let (target_ref, fetched_sha) = crate::review_jobs::spawn_blocking_tracked(move || {
        crate::github::fetch_pr_ref(&root_for_fetch, number)
    })
    .await
    .map_err(|e| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("fetch task panicked: {e}"),
        )
    })?
    .map_err(|e| ApiError::bad_request(format!("PR fetch failed: {e}")))?;

    crate::review_jobs::set_stage(&job, "base");

    // The PR's own target branch, read from the forge BEFORE the base is
    // resolved (README §6 rung 2) — the same `get_pull` the store path
    // makes, and the SAME answer `pr_enrichment` below reuses, so hoisting
    // it here costs no extra round trip. It was previously read only AFTER
    // capture, which is why this path could not use it: without it the
    // ladder defaulted to the mirror's default branch and a PR targeting
    // `develop` was diffed against `main` with nothing on the envelope
    // saying so.
    let pull = match &gh_repo {
        Some(gh) => Some(github.get_pull(&gh.owner, &gh.name, number as u64).await),
        None => None,
    };
    let (forge_base_ref, pr_head_branch) = match &pull {
        Some(Ok(p)) => (Some(p.base_ref.clone()), Some(p.head_ref.clone())),
        _ => (None, None),
    };

    // V76-R1a — the base ladder (explicit > the PR's target > merge-base
    // against the default > local-default), [`start_pr_base`]. Runs in the
    // blocking pool: it spawns git (the base-branch fetch, the ahead/behind
    // probe). The forge rung keeps `set_by=auto` (D15/D18 still apply);
    // RS-U6: a stale local branch is a `stale-mirror` WARNING now, never a
    // 409, and an unusable target is a `pr-target-assumed` WARNING.
    let root_for_base = repo.path.clone();
    let explicit_base = body.base_ref.clone();
    let (base_ref, base_source, base_warnings) =
        crate::review_jobs::spawn_blocking_tracked(move || {
            start_pr_base(
                &WorkTreeRoot::user_clone(&root_for_base),
                explicit_base.as_deref(),
                forge_base_ref.as_deref(),
                pr_head_branch.as_deref(),
            )
        })
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;

    // Pre-resolve base so we fail clean before inserting (mirrors
    // `create_review`'s own precedent).
    let root_for_resolve = repo.path.clone();
    let base_for_resolve = base_ref.clone();
    crate::review_jobs::spawn_blocking_tracked(move || {
        resolve_commit_sha(
            &WorkTreeRoot::user_clone(&root_for_resolve),
            &parse_user_ref(&base_for_resolve)?,
        )
    })
    .await
    .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;

    // A6.f4 — the enrichment (forge reads) runs BEFORE the row exists, so a
    // transient forge error only degrades `pr_meta`; the row and its PR
    // binding then land in ONE transaction, and only a failed CAPTURE (the
    // one step that can leave nothing reviewable) removes the row again.
    crate::review_jobs::set_stage(&job, "enrich");
    let had_credentials = github.has_credentials();
    // The `get_pull` already made above for the base rung — passing it here
    // is what keeps the hoist free: one API call, not two.
    let (pr_meta_json, pr_meta_unavailable_reason) = pr_enrichment(
        &github,
        gh_repo.as_ref(),
        pull,
        number,
        had_credentials,
        base_source.as_str(),
    )
    .await;

    let now = now_unix();
    let repo_name = body.repo.clone();
    let title = body.title.clone();
    let base_ref_c = base_ref.clone();
    let target_ref_c = target_ref.clone();
    let session_id = body.session_id.clone();
    let slug_c = pr_repo_slug.clone();
    let fetched_c = fetched_sha.clone();
    let meta_c = pr_meta_json.clone();
    // 2026-08-31 incident (store/mod.rs module doc): coarse-wrap the sequential
    // store calls (insert + bind + re-fetch) in one blocking-pool trip.
    let review = state
        .store
        .run_blocking(move |store| -> Result<ReviewRow, ApiError> {
            let pr_cols = crate::store::NewReviewPr {
                number: number as i64,
                repo_slug: &slug_c,
                head_sha: Some(&fetched_c),
                meta_json: meta_c.as_deref(),
            };
            let id = store.create_review_atomic(
                &repo_name,
                title.as_deref(),
                &base_ref_c,
                &target_ref_c,
                session_id.as_deref(),
                now,
                None,
                Some(&pr_cols),
            )?;
            store
                .get_review(id)?
                .ok_or_else(|| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "review vanished"))
        })
        .await?;

    crate::review_jobs::set_stage(&job, "patchset");
    let store = state.store.clone();
    let bus = state.bus.clone();
    let root = repo.path.clone();
    let max = state.review.max_patchsets;
    let review2 = review.clone();
    let out = crate::review_jobs::spawn_blocking_tracked(move || {
        capture_patchset_outcome(
            &store,
            &bus,
            &WorkTreeRoot::user_clone(&root),
            &review2,
            max,
            true,
        )
    })
    .await
    .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
    .and_then(|r| r.map_err(ApiError::from));
    // A failed first capture leaves an unbound-looking, patchset-less row
    // that the next sync would duplicate: it goes.
    let out = discard_on_err(state, review.id, out).await?;

    let (base, mut warnings) =
        review_base_block_async(state, &review, &repo.path, Some(out.ps.base_sha.clone())).await;
    warnings.extend(base_warnings);
    Ok(respond_bound_pr(
        state,
        &review,
        number,
        &pr_repo_slug,
        &fetched_sha,
        pr_meta_json,
        pr_meta_unavailable_reason,
        base_source.as_str(),
        &out,
        serde_json::json!(base),
        warnings,
    ))
}

/// RS-U6 — [`create_review_pr_value`] against a ready review store.
#[allow(clippy::too_many_arguments)]
async fn create_review_pr_in_store(
    state: &SharedState,
    body: CreateReviewPrBody,
    job: Option<crate::review_jobs::JobHandle>,
    handle: crate::review_store::StoreHandle,
    github: crate::github::GithubClient,
    gh_repo: Option<crate::github::GithubRepo>,
    pr_repo_slug: String,
) -> Result<(StatusCode, serde_json::Value), ApiError> {
    let number = body.pr_number;
    crate::review_jobs::set_stage(&job, "base");
    // RS-U6 — every API call on the store path targets the STORE's forge
    // project (`review_stores.forge_slug`), never the member's `origin`,
    // which may be a fork.
    let row = store_row(state, &handle).await.map_err(|e| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("{e}; the member's origin is not a substitute for the store's project"),
        )
    })?;
    let gh_repo = match row.as_ref() {
        Some(r) => store_github_repo(r),
        None => gh_repo,
    };
    let pr_repo_slug = gh_repo
        .as_ref()
        .map(|g| format!("{}/{}", g.owner, g.name))
        .unwrap_or(pr_repo_slug);
    let (github, gh_warnings) = github_with_gh_cli_warned(
        state,
        github,
        &handle,
        &body.repo,
        crate::review_store::GhCli::from_process_env(),
    )
    .await;
    let had_credentials = github.has_credentials();
    let pull = match &gh_repo {
        Some(gh) => Some(github.get_pull(&gh.owner, &gh.name, number as u64).await),
        None => None,
    };
    let (forge_base_ref, pr_head_branch) = match &pull {
        Some(Ok(p)) => (Some(p.base_ref.clone()), Some(p.head_ref.clone())),
        _ => (None, None),
    };
    let member = store_member(state, &body.repo)?;
    let nr = NewReview {
        pr: Some(number),
        base_input: body.base_ref.clone(),
        forge_base_ref,
        caller_base_ref: body.caller_base_ref.clone(),
        pr_head_branch,
        ..NewReview::default()
    };
    let mut prepared = with_store_ctx(state, handle.clone(), member.clone(), move |ctx| {
        ctx.prepare_new(&nr)
    })
    .await??;
    if !gh_warnings.is_empty() {
        // The envelope's code is the gh failure's own class slug (the
        // account mismatch, or whatever else stopped a bound store's rung).
        prepared.status.code = Some(gh_warnings[0].code.clone());
        prepared.warnings.extend(gh_warnings);
    }
    // A6.f4 — the enrichment (forge reads) runs BEFORE the row exists, so a
    // transient forge error can only degrade `pr_meta`, never cost a review
    // that already captured a good patchset; the row, its base policy and
    // its PR binding then land in ONE transaction.
    crate::review_jobs::set_stage(&job, "enrich");
    let base_source = prepared.policy.legacy_base_source();
    let (pr_meta_json, pr_meta_unavailable_reason) = pr_enrichment(
        &github,
        gh_repo.as_ref(),
        pull,
        number,
        had_credentials,
        base_source,
    )
    .await;
    let review = insert_store_review(
        state,
        &body.repo,
        body.title.clone(),
        &prepared,
        pr_ref(number),
        body.session_id.clone(),
        Some(PrBindingInput {
            number: number as i64,
            repo_slug: pr_repo_slug.clone(),
            head_sha: prepared.head_sha.clone(),
            meta_json: pr_meta_json.clone(),
        }),
    )
    .await?;
    crate::review_jobs::set_stage(&job, "patchset");
    // `capture_new_in_store` removes the row again on ANY capture failure.
    let out = capture_new_in_store(state, handle, member, &review, &prepared).await?;
    let base = base_out(
        &EffectiveBase::Policy(prepared.policy.clone()),
        prepared.policy.set_by.as_str(),
        &prepared.status,
        Some(&out.ps.base_sha),
    );
    Ok(respond_bound_pr(
        state,
        &review,
        number,
        &pr_repo_slug,
        &prepared.head_sha,
        pr_meta_json,
        pr_meta_unavailable_reason,
        base_source,
        &out,
        serde_json::json!(base),
        prepared.warnings.clone(),
    ))
}

/// Best-effort GitHub metadata enrichment (design doc §2 row 1 / §1.2's
/// `pr_meta_json` shape). Only attempted when the origin resolved as
/// GitHub; any failure (including "not GitHub") degrades to
/// `pr_meta_json=null` + a reason — the review is already created either
/// way. `pull` = an already-made `get_pull` answer — BOTH creation paths
/// read the API BEFORE base resolution (README §6 rung 2) and reuse it here,
/// so `pr_meta_json`'s snapshot and the base decision describe the same
/// moment in the PR's life.
pub(crate) async fn pr_enrichment(
    github: &crate::github::GithubClient,
    gh_repo: Option<&crate::github::GithubRepo>,
    pull: Option<Result<crate::github::PrDetailOut, crate::github::GithubApiError>>,
    number: u32,
    had_credentials: bool,
    base_source: &str,
) -> (Option<String>, Option<crate::github::PrMetaUnavailable>) {
    let Some(gh) = gh_repo else {
        return (
            None,
            Some(crate::github::PrMetaUnavailable::not_found(
                "repo origin is not a recognized GitHub remote; metadata enrichment skipped",
            )),
        );
    };
    let pull = match pull {
        Some(p) => p,
        None => github.get_pull(&gh.owner, &gh.name, number as u64).await,
    };
    match pull {
        Ok(pull) => {
            let checks = match github
                .list_checks(&gh.owner, &gh.name, &pull.head_sha)
                .await
            {
                Ok(mut list) => {
                    list.truncate(crate::github::MAX_CHECKS);
                    list
                }
                // Checks are a SUB-part of the enrichment snapshot — a
                // failure here degrades to an empty checks array rather
                // than sinking the whole (already-successful) PR
                // metadata fetch.
                Err(_) => Vec::new(),
            };
            let meta = serde_json::json!({
                "title": pull.title,
                "author": pull.author,
                "head_ref": pull.head_ref,
                "base_ref": pull.base_ref,
                "draft": pull.draft,
                "state": pull.state,
                "merged": pull.merged,
                "labels": pull.labels,
                "merge_state_status": pull.merge_state_status,
                // V70-A3X — kept in lock-step with `review_sweep.rs`'s
                // own `meta` snapshot below.
                "body": pull.body,
                "checks": checks,
                // V76-R1a — the daemon-recorded base ladder answer
                // (NOT GitHub metadata; `review_sweep` carries it
                // forward across refreshes for that reason).
                "base_source": base_source,
            });
            // Serialising a `json!` value cannot fail in practice; if it
            // ever did, the snapshot degrades like any other enrichment
            // failure rather than costing the (already capturable) review.
            match serde_json::to_string(&meta) {
                Ok(meta_str) => (Some(meta_str), None),
                Err(e) => (
                    None,
                    Some(crate::github::PrMetaUnavailable::not_found(format!(
                        "PR metadata could not be serialised: {e}"
                    ))),
                ),
            }
        }
        Err(e) => (None, Some(e.to_pr_meta_unavailable(had_credentials))),
    }
}

/// Compose the 201 envelope of a PR review whose row + PR binding were
/// written TOGETHER by [`Store::create_review_atomic`] (A6.f4), and announce
/// the binding. `pr_head_sha` is always the FETCHED ref's sha (guaranteed
/// available — the fetch is load-bearing) rather than solely GitHub's own
/// reported `head.sha`: they are the same commit by construction, and this
/// way the column is never null just because metadata enrichment degraded.
#[allow(clippy::too_many_arguments)]
fn respond_bound_pr(
    state: &SharedState,
    review: &ReviewRow,
    number: u32,
    pr_repo_slug: &str,
    fetched_sha: &str,
    pr_meta_json: Option<String>,
    pr_meta_unavailable_reason: Option<crate::github::PrMetaUnavailable>,
    base_source: &str,
    out: &CaptureOutcome,
    base: serde_json::Value,
    warnings: Vec<BaseWarningOut>,
) -> (StatusCode, serde_json::Value) {
    emit_review_changed(&state.bus, review.id, &review.repo, "pr_bound", false);

    let pr_meta_value: Option<serde_json::Value> = pr_meta_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok());

    (
        StatusCode::CREATED,
        serde_json::json!({
            "schema": SCHEMA,
            "id": review.id,
            "repo": review.repo,
            "title": review.title,
            "base_ref": review.base_ref,
            "head_ref": review.head_ref,
            "session_id": review.session_id,
            "state": review.state,
            "created_at": review.created_at,
            "updated_at": review.updated_at,
            "latest_ps": out.ps.ps_number,
            "tip_sha": out.ps.tip_sha,
            "base_sha": out.ps.base_sha,
            // V76-R1a — which rung of the base ladder produced
            // `base_ref`/`base_sha` (`explicit` > `merge-base` >
            // `local-default`; RS-U6 maps the new sources onto these).
            "base_source": base_source,
            "pr_number": number,
            "pr_repo_slug": pr_repo_slug,
            "pr_head_sha": fetched_sha,
            "pr_meta": pr_meta_value,
            "pr_meta_unavailable_reason": pr_meta_unavailable_reason,
            // A fresh review always captures ps1.
            "minted": out.minted,
            "kind": out.kind,
            "base_tip_sha": out.base_tip_sha,
            "base": base,
            "warnings": warnings,
        }),
    )
}

/// `GET /api/reviews/{id}/report` (design doc §2 row 4) — the agent-authored
/// review report (`report_json`), read back verbatim. `{report: null}` when
/// none has been authored yet. Bearer.
pub async fn get_review_report(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let (_review, _repo, repo_id) = require_review(&state, id).await?;
    let report = state
        .store
        .run_blocking(move |store| store.get_review_report(id))
        .await?
        .ok_or_else(|| ApiError::not_found(format!("no such review: {id}")))?;
    let value: Option<serde_json::Value> = report
        .report_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok());
    // V76-B3 (kbc-prose/1) — the report's prose fields carry their refs,
    // additively, as `<field>_refs` keys beside the field. Per request,
    // never persisted; the stored `report_json` bytes are untouched.
    let prose = value.as_ref().map(|v| {
        ["deck", "summary", "verdict_body"]
            .into_iter()
            .filter_map(|field| {
                v.get(field)
                    .and_then(|s| s.as_str())
                    .map(|text| (field, text.to_string()))
            })
            .collect::<Vec<_>>()
    });
    let mut value = value;
    if let (Some(v), Some(prose)) = (value.as_mut(), prose) {
        let refs = state
            .store
            .run_blocking(move |store| -> Result<_, ApiError> {
                let ctx = crate::prose_refs::RefCtx {
                    repo_id,
                    review_id: Some(id),
                    ps_number: None,
                };
                let mut m = serde_json::Map::new();
                for (field, text) in prose {
                    m.insert(
                        format!("{field}_refs"),
                        serde_json::to_value(crate::prose_refs::field_refs(store, &ctx, &text)?)
                            .map_err(|e| {
                                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
                            })?,
                    );
                }
                Ok(m)
            })
            .await?;
        if let Some(obj) = v.as_object_mut() {
            obj.extend(refs);
        }
    }
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(value.unwrap_or_else(|| serde_json::json!({ "report": null }))),
    ))
}

/// kb-code-server/review-report/1 (V70-A3X) — the RATIFIED flat schema
/// `PUT /reviews/{id}/report` stores, and the ONLY top-level keys it
/// accepts: `verdict` (a STATE string, e.g. `"pass"`/`"concerns"` — always
/// optional), `verdict_headline`, `verdict_body`, `summary`, `deck`,
/// `risk_score`, `stats`, plus `generated_at` (server-stamped — see
/// [`put_review_report`], accepted-but-always-overwritten so re-PUTting a
/// previous `GET` response never 400s on its own echoed timestamp). Before
/// this ratification, the route stored whatever opaque object it was
/// handed verbatim: the operator's report GENERATOR wrote a NESTED
/// `verdict: {headline, body}`, while the SPA's Report tab always rendered
/// the FLAT `verdict_headline`/`verdict_body` fields — so a
/// generator-authored report silently degraded to "Unset" on read. See
/// [`normalize_report_shape`] for how both shapes are now accepted and
/// folded into this one before storing.
const REPORT_ALLOWED_KEYS: &[&str] = &[
    "verdict",
    "verdict_headline",
    "verdict_body",
    "summary",
    "deck",
    "risk_score",
    "stats",
    "generated_at",
    // A self-describing `"kbc-review-report/1"`-style tag — same pervasive
    // `schema` convention every OTHER wire response in this crate carries
    // (`BranchesResponse::schema`, `PrsResponse::schema`, …), optional
    // here (the route itself never reads it), but a legitimate producer
    // field, not noise to reject.
    "schema",
];

/// 400 problem+json (RFC 7807), `urn:kb:errors:report-shape` (V70-A3X) —
/// mirrors kb-server's own `urn:kb:errors:not-owner` precedent
/// (`kb_server::routes::comments::forbid_if_not_owner`): same shape, same
/// manual `Content-Type` override (axum's `Json` extractor always sets
/// `application/json`, so the problem+json content type has to be applied
/// AFTER `.into_response()`).
fn report_shape_error(detail: impl Into<String>) -> Response {
    let body = serde_json::json!({
        "type": "urn:kb:errors:report-shape",
        "title": "invalid report shape",
        "status": 400,
        "detail": detail.into(),
    });
    let mut resp = (StatusCode::BAD_REQUEST, Json(body)).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    resp
}

/// Normalise a `PUT /reviews/{id}/report` body to the [`REPORT_ALLOWED_KEYS`]
/// flat schema, accepting EITHER shape a producer might send — see that
/// const's own doc for the "why both" history:
///
/// - the FLAT shape (`verdict` a plain state STRING, `verdict_headline`/
///   `verdict_body` already top-level) — what the SPA's Report tab renders;
/// - the NESTED shape (`verdict: {headline, body, ...}`) — what the
///   operator's report generator writes.
///
/// A nested `verdict` OBJECT has its `headline`/`body` sub-fields folded
/// into the top-level `verdict_headline`/`verdict_body` keys — WITHOUT
/// overwriting an explicit top-level value the caller ALSO sent (the more
/// specific flat field wins on a genuine conflict) — and the `verdict` key
/// itself is then DROPPED: a nested object is not a valid value for the
/// flat schema's `verdict: string` slot, and there is no "state" to
/// preserve from it. A plain STRING `verdict` (or its total absence)
/// passes through unchanged.
///
/// Returns `Err` (a ready-to-return problem+json [`Response`], `Box`ed per
/// `clippy::result_large_err` — a bare `axum::http::Response<Body>` is
/// 128+ bytes, too large to carry unboxed in a `Result` this crate's own
/// lint gate treats as an error) for: a non-object body, a `verdict` value
/// that's neither a string, an object, nor null, or ANY top-level key
/// outside [`REPORT_ALLOWED_KEYS`] — named explicitly in the error
/// `detail`, never a bare "invalid body". `pub(crate)` (V70-R) — reused
/// verbatim by [`crate::review_findings::compose_review_route`] so
/// `review compose`'s report half is normalised through the exact SAME
/// function `PUT /report` uses, never a second copy of the rules.
pub(crate) fn normalize_report_shape(
    mut body: serde_json::Value,
) -> Result<serde_json::Value, Box<Response>> {
    let Some(obj) = body.as_object_mut() else {
        return Err(Box::new(report_shape_error(
            "report body must be a JSON object",
        )));
    };

    if let Some(verdict) = obj.get("verdict").cloned() {
        match verdict {
            serde_json::Value::Object(nested) => {
                if !obj.contains_key("verdict_headline") {
                    if let Some(h) = nested.get("headline") {
                        obj.insert("verdict_headline".to_string(), h.clone());
                    }
                }
                if !obj.contains_key("verdict_body") {
                    if let Some(b) = nested.get("body") {
                        obj.insert("verdict_body".to_string(), b.clone());
                    }
                }
                obj.remove("verdict");
            }
            serde_json::Value::String(_) | serde_json::Value::Null => {}
            other => {
                return Err(Box::new(report_shape_error(format!(
                    "\"verdict\" must be a string (state) or an object \
                     ({{headline, body}}), got {other}"
                ))));
            }
        }
    }

    if let Some(bad_key) = obj
        .keys()
        .find(|k| !REPORT_ALLOWED_KEYS.contains(&k.as_str()))
    {
        return Err(Box::new(report_shape_error(format!(
            "unknown report field: {bad_key:?}"
        ))));
    }

    Ok(body)
}

/// `PUT /api/reviews/{id}/report` (design doc §2 row 5) — wholesale-replace
/// the report (never a partial merge — same "one owner writes it whole"
/// posture as `pr_meta_json`). `400` when the review has zero patchsets
/// (same rule `put_verdict` enforces). The body is normalised to
/// [`REPORT_ALLOWED_KEYS`]'s flat schema first (V70-A3X —
/// [`normalize_report_shape`]'s own doc has the full contract; an unknown
/// key or malformed `verdict` 400s as `urn:kb:errors:report-shape`
/// problem+json, BEFORE the patchset-existence check or any store write).
/// `generated_at` is server-stamped, overwriting anything the caller sent
/// for that key. The NORMALISED report (not the caller's raw body) is what
/// gets stored and echoed back. LOOPBACK-ONLY. Emits
/// `review.changed{reason:"report"}`.
pub async fn put_review_report(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<i64>,
    Json(body): Json<serde_json::Value>,
) -> Result<Response, ApiError> {
    let mut body = match normalize_report_shape(body) {
        Ok(b) => b,
        Err(problem) => return Ok(*problem),
    };

    let (review, _, _) = require_review(&state, id).await?;
    state
        .store
        .run_blocking(move |store| -> Result<(), ApiError> {
            store
                .latest_patchset(id)?
                .ok_or_else(|| ApiError::bad_request(format!("review {id} has no patchsets")))?;
            Ok(())
        })
        .await?;
    let now = now_unix();
    body.as_object_mut()
        .expect("normalize_report_shape guarantees an object")
        .insert("generated_at".to_string(), serde_json::json!(now));

    let report_json = serde_json::to_string(&body)
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let ok = state
        .store
        .run_blocking(move |store| store.set_review_report(id, &report_json, now))
        .await?;
    if !ok {
        return Err(ApiError::not_found(format!("no such review: {id}")));
    }
    emit_review_changed(&state.bus, id, &review.repo, "report", false);
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response())
}

/// `GET /api/reviews/{id}/artifact` (design doc §2 row 7 / §4.2) — live,
/// UNPERSISTED verification of the review's `artifact_hint_*` against kb.
/// `{hint: null, verified: false}` when no hint is set. Never resolved or
/// cached — kb-sibling/1's "never cache an unreached probe" (invariant
/// #2/#4). Bearer.
pub async fn get_review_artifact(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let _ = require_review(&state, id).await?;
    let binding = state
        .store
        .run_blocking(move |store| store.get_review_pr_binding(id))
        .await?
        .ok_or_else(|| ApiError::not_found(format!("no such review: {id}")))?;
    let (Some(kb), Some(doc_id)) = (
        binding.artifact_hint_kb.as_deref(),
        binding.artifact_hint_id.as_deref(),
    ) else {
        return Ok((
            [(header::CACHE_CONTROL, "no-store")],
            Json(serde_json::json!({ "hint": null, "verified": false })),
        ));
    };

    // A stored hint is NEVER validated at write time (design doc §4.2) — so
    // this read-time verification must degrade honestly on a malformed
    // stored value too, rather than 400ing an otherwise-fine GET request or
    // handing an unvalidated string straight into a URL path.
    if crate::doclens::validate_kb_segment(kb).is_err()
        || crate::doclens::validate_doc_segment(doc_id).is_err()
    {
        return Ok((
            [(header::CACHE_CONTROL, "no-store")],
            Json(serde_json::json!({
                "hint": { "kb": kb, "id": doc_id },
                "verified": false,
                "unavailable_reason": "stored artifact hint fails segment validation",
            })),
        ));
    }

    let body = match state.kb_client.doc_meta(kb, doc_id).await {
        Ok(Some(doc)) => serde_json::json!({
            "hint": { "kb": kb, "id": doc_id },
            "verified": true,
            "doc": {
                "title": doc.title,
                "source_relative": doc.source_relative,
                "kb_tags": doc.kb_tags,
                "kb_category": doc.kb_category,
            },
        }),
        Ok(None) => serde_json::json!({
            "hint": { "kb": kb, "id": doc_id },
            "verified": false,
            "unavailable_reason": "kb reports no such doc",
        }),
        Err(e) => serde_json::json!({
            "hint": { "kb": kb, "id": doc_id },
            "verified": false,
            "unavailable_reason": e.to_string(),
        }),
    };
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(body)))
}

// ── PRR-R4: pr-status probe ──────────────────────────────────────────────
//
// kb v0.39 "The PR Room" (T2), unit R4 — Phase 4 of design-server.md (§2
// row 12) + the R2 read-surface leftover (additive PR-binding/report
// fields on `list_reviews`/`get_review`, above). `GET /reviews/inbox`
// ([`crate::review_inbox`]) and `GET /reviews/{id}/timeline`
// ([`crate::review_timeline`]) are their own new sibling modules — this
// route stays here because it reuses `require_review`/`resolve_commit_sha`/
// `commit_count`, all module-private to this file.

pub const PR_STATUS_SCHEMA: &str = "review-pr-status/1";

/// The LOCAL half of the pr-status probe, pulled out as a pure fn so it is
/// unit-testable without a repo/daemon (`local_matches_pr`, `stale`). See
/// [`pr_status_route`]'s own doc for the full semantics.
fn local_pr_status(
    review_snapshot_head_sha: Option<&str>,
    latest_local_ps_tip_sha: &str,
) -> (bool, bool) {
    let local_matches_pr = review_snapshot_head_sha == Some(latest_local_ps_tip_sha);
    (local_matches_pr, !local_matches_pr)
}

/// `GET /api/reviews/{id}/pr-status` (design doc §2 row 12) — the staleness
/// probe. Bearer.
///
/// The LOCAL half always answers once the review is PR-bound with at least
/// one patchset — it needs no network and cannot itself fail:
/// `review_snapshot_head_sha` is the STORED `pr_head_sha` binding column
/// (whatever GitHub reported at the last successful bind/fetch — set once
/// by `create_review_pr`, refreshable later via `Store::set_review_pr_meta`,
/// a re-fetch route a later phase may add); `latest_local_ps_tip_sha` is
/// this review's current latest captured patchset tip; `local_matches_pr`
/// is that comparison and `stale` is its negation, surfaced as its own
/// named boolean (mirrors `verdict_block`'s own "the comparison is the
/// substance, the boolean is a convenience" shape).
///
/// The LIVE half (`pr_head_sha` — a FRESH `get_pull` call — and
/// `commits_behind`) degrades to `unavailable_reason` on any GitHub-side or
/// origin-resolution failure — same "degrade, don't fail" posture every
/// other `github.rs` read uses (never a 5xx for "GitHub had a bad day").
/// Owner/repo is resolved FRESH via `github::github_repo` each call (the
/// SAME pattern `create_review_pr` uses) rather than parsed back out of the
/// stored `pr_repo_slug` string, which can be a raw origin URL or the
/// literal `"unknown"` (design doc §2 row 1's own fallback) and is not
/// reliably an `owner/name` pair to split on. `commits_behind` additionally
/// requires the freshly reported head to already be resolvable in the
/// LOCAL repo (`git rev-list --count <local ps tip>..<live head>` — the
/// live head must already be a commit this repo has fetched, e.g. via a
/// prior `kb-code pr fetch`); when the live call succeeds but the head
/// isn't locally fetchable yet, `pr_head_sha` is still populated but
/// `commits_behind` stays `null` — a SILENT degrade (no `unavailable_
/// reason`), since the live call itself did succeed; `unavailable_reason`
/// is reserved for describing why the live call (or origin resolution)
/// itself failed.
///
/// `400` when the review is not PR-bound, or has zero patchsets (same
/// "review {id} has no patchsets" rule `put_verdict`/`put_review_report`
/// enforce).
pub async fn pr_status_route(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let (review, repo, _) = require_review(&state, id).await?;
    let binding = state
        .store
        .run_blocking(move |store| store.get_review_pr_binding(id))
        .await?
        .ok_or_else(|| ApiError::not_found(format!("no such review: {id}")))?;
    let Some(pr_number) = binding.pr_number else {
        return Err(ApiError::bad_request(format!(
            "review {id} is not bound to a PR"
        )));
    };
    let latest_ps = state
        .store
        .run_blocking(move |store| store.latest_patchset(id))
        .await?
        .ok_or_else(|| ApiError::bad_request(format!("review {id} has no patchsets")))?;

    let review_snapshot_head_sha = binding.pr_head_sha.clone();
    let latest_local_ps_tip_sha = latest_ps.tip_sha.clone();
    let (local_matches_pr, stale) = local_pr_status(
        review_snapshot_head_sha.as_deref(),
        &latest_local_ps_tip_sha,
    );

    // LIVE half — see this route's own doc for why owner/repo is resolved
    // fresh rather than parsed from the stored slug.
    // A6-2 / D12 — the ONE forge context ([`forge_ctx`]): the store's
    // project and account when a store is ready, the member's `origin` only
    // without one, and a closed answer when the store lookup failed.
    let forge = forge_ctx(&state, repo, None).await;
    let gh_repo_result = forge.repo_or_reason();
    let github = forge.client;

    let mut pr_head_sha: Option<String> = None;
    let mut commits_behind: Option<i64> = None;
    let mut unavailable_reason: Option<String> = None;

    match gh_repo_result {
        Ok(gh) => {
            match github.get_pull(&gh.owner, &gh.name, pr_number as u64).await {
                Ok(pull) => {
                    pr_head_sha = Some(pull.head_sha.clone());
                    // RS-U4 (S6) — the PR head and the base..head count are
                    // review reads: store first once it is ready.
                    let git_ctx = GitCtx::resolve_entry(&state.store, repo).await;
                    let root = git_ctx.clone();
                    let head_sha = pull.head_sha.clone();
                    let resolved = crate::review_jobs::spawn_blocking_tracked(move || {
                        // A GitHub-reported head sha — caller-adjacent
                        // text, so it goes through the same validator.
                        let spec = parse_user_ref(&head_sha)?;
                        root.read_with_fallback(|r| resolve_commit_sha(r, &spec))
                    })
                    .await
                    .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                    if let Ok(resolved_sha) = resolved {
                        let root2 = git_ctx.clone();
                        let base = latest_local_ps_tip_sha.clone();
                        let count = crate::review_jobs::spawn_blocking_tracked(move || {
                            root2.read_with_fallback(|r| commit_count(r, &base, &resolved_sha))
                        })
                        .await
                        .map_err(|e| {
                            ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
                        })?;
                        commits_behind = count.ok().map(|n| n as i64);
                    }
                    // `resolved.is_err()` (head not locally fetchable yet):
                    // `commits_behind` stays `None` silently — see the doc.
                }
                Err(e) => unavailable_reason = Some(e.to_string()),
            }
        }
        Err(e) => unavailable_reason = Some(e),
    }

    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({
            "schema": PR_STATUS_SCHEMA,
            "review_id": id,
            "repo": review.repo,
            "pr_number": pr_number,
            "pr_head_sha": pr_head_sha,
            "review_snapshot_head_sha": review_snapshot_head_sha,
            "latest_local_ps_tip_sha": latest_local_ps_tip_sha,
            "local_matches_pr": local_matches_pr,
            "stale": stale,
            "commits_behind": commits_behind,
            "unavailable_reason": unavailable_reason,
        })),
    ))
}

// ── V76-R1b: review refs list + gc ──────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct ReviewRefsParams {
    pub repo: String,
}

#[derive(Debug, Deserialize)]
pub struct ReviewRefsGcParams {
    pub repo: String,
    /// Default ON. `0`/`false`/`no` applies; anything else (including
    /// omitted) is a dry run.
    #[serde(default)]
    pub dry_run: Option<String>,
}

pub fn review_refs_params_accept_without(omit: &str) -> bool {
    let mut map = serde_json::Map::new();
    if omit != "repo" {
        map.insert("repo".into(), serde_json::Value::String("r".into()));
    }
    serde_json::from_value::<ReviewRefsParams>(serde_json::Value::Object(map)).is_ok()
}

pub const REVIEW_REFS_ROUTE: RouteContract = RouteContract {
    path: "/api/reviews/refs",
    handler: "reviews::list_review_refs",
    required_params: &["repo"],
    params_accept_without: review_refs_params_accept_without,
};

/// GET only — `POST /api/reviews/refs/gc` is a loopback mutation, same
/// exclusion `boards::V74_L1_ROUTES` records for apply.
pub const V76_R1B_ROUTES: &[RouteContract] = &[REVIEW_REFS_ROUTE];

struct AttributedRef {
    parsed: KbcRef,
    name: String,
    sha: String,
    review_id: Option<i64>,
    status: &'static str,
}

fn attribute_kbc_refs(
    listed: Vec<(KbcRef, String, String)>,
    pr_bound: &[(i64, i64, String)],
    patchset_keys: &HashSet<(i64, i64)>,
) -> Vec<AttributedRef> {
    let mut pr_to_review: HashMap<i64, i64> = HashMap::new();
    for (id, pr_number, _state) in pr_bound {
        pr_to_review.entry(*pr_number).or_insert(*id);
    }
    let mut out = Vec::with_capacity(listed.len());
    for (parsed, name, sha) in listed {
        let (review_id, status) = match &parsed {
            KbcRef::Pr { number } => match pr_to_review.get(&(*number as i64)) {
                Some(id) => (Some(*id), "bound"),
                None => (None, "orphan"),
            },
            KbcRef::Patchset {
                review_id,
                ps_number,
            } => {
                if patchset_keys.contains(&(*review_id, *ps_number)) {
                    (Some(*review_id), "bound")
                } else {
                    (None, "orphan")
                }
            }
            // RS-U5 — `prm/<n>`, `ps<n>-base` and `hint/<repo_id>/<branch>`
            // are store-only namespaces (README §5.1/§5.3): a user clone
            // never carries them, and `list_kbc_refs` (this function's ONLY
            // caller) explicitly drops these three shapes even when its
            // `refs/kbc/review/` prefix scan happens to match one — see its
            // own doc. This arm exists for match-exhaustiveness, never
            // because it fires; the store-wide GC (`review_store::gc`)
            // attributes these shapes for real, against the whole store.
            KbcRef::Prm { .. } | KbcRef::PatchsetBase { .. } | KbcRef::Hint { .. } => {
                (None, "orphan")
            }
        };
        out.push(AttributedRef {
            parsed,
            name,
            sha,
            review_id,
            status,
        });
    }
    out
}

/// The raw `refs/kbc/*` listing and the store-wide
/// [`crate::review_store::gc::GcKeepSet`] for `row`'s store. `ctx` must
/// NOT be a fallback (every caller checks `ctx.is_fallback()` first). The
/// caller already resolved `row` (RS-U5 review fix). Synchronous — call
/// from `spawn_blocking`.
///
/// READ-ONLY, and deliberately NOT a GC apply path: [`gc_review_refs_inner`]
/// no longer gathers candidates through here at all — it delegates to
/// [`crate::review_store::maint::run_gc_pass`], which re-derives them under
/// the store's own ops lock so the guards run against exactly the
/// classification they were decided on. This now serves only the
/// read-only view in [`review_refs_view`], which takes no lock because it
/// mutates nothing.
///
/// RS-U5 review fix (BLOCKER 1) — `crate::review_store::gc::keep_set` is
/// DB-only (`row.id` + `Store::store_members`), never resolving member
/// repo NAMEs by filtering the live `[[repos]]` config: a member whose
/// `repo_stores` row (and reviews) still exist but has since left config
/// must never be dropped from the keep-set. See `keep_set`'s own doc.
fn store_refs_and_keep_set(
    state: &SharedState,
    row: &crate::store::ReviewStoreRow,
    ctx: &GitCtx,
) -> Result<(Vec<(String, String)>, crate::review_store::gc::GcKeepSet), ApiError> {
    let git = state.review_stores.git().ok_or_else(|| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "review store git spawner unavailable",
        )
    })?;
    let store_root = ctx
        .store_root()
        .expect("caller already checked ctx is not a fallback");
    let refs = crate::review_store::seed::list_refs(git, store_root.git_dir(), &["refs/kbc/"])
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let member_ids = state.store.store_members(row.id)?;
    let keep = crate::review_store::gc::keep_set(&state.store, row.id, &member_ids)?;
    Ok((refs, keep))
}

/// The store row for `repo_name`, or a `500` naming the DB desync (a
/// `GitCtx` that just resolved this repo's store as `ready` implies a
/// `review_stores` row exists — a `None` here means it vanished between
/// the two reads, extremely unlikely but never silently swallowed).
fn require_store_row(
    state: &SharedState,
    repo_name: &str,
) -> Result<crate::store::ReviewStoreRow, ApiError> {
    state.store.store_for_repo_name(repo_name)?.ok_or_else(|| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "review store row vanished mid-request",
        )
    })
}

/// The attributed rows, as [`list_review_refs`] and [`gc_review_refs`]'s
/// dry-run half both render. RS-U5: the STORE, store-wide (README §5.4),
/// once the repo's store is `ready` — every member's `refs/kbc/*`,
/// attributed against every member's DB rows; the legacy per-repo work
/// tree otherwise (today's behaviour, byte for byte). Synchronous — call
/// from `spawn_blocking`.
fn review_refs_view(
    state: &SharedState,
    repo_name: &str,
    work_root: &Path,
) -> Result<Vec<serde_json::Value>, ApiError> {
    let ctx = GitCtx::for_repo(&state.store, repo_name, WorkTreeRoot::user_clone(work_root));
    if ctx.is_fallback() {
        let listed = list_kbc_refs(&WorkTreeRoot::user_clone(work_root))?;
        let pr_bound = state.store.list_pr_bound_reviews(repo_name)?;
        let patch_keys = state.store.list_patchset_keys_for_repo(repo_name)?;
        let patchset_keys: HashSet<(i64, i64)> = patch_keys.into_iter().collect();
        let attributed = attribute_kbc_refs(listed, &pr_bound, &patchset_keys);
        return Ok(attributed
            .into_iter()
            .map(|r| {
                serde_json::json!({
                    "ref": r.name,
                    "sha": r.sha,
                    "kind": r.parsed.kind(),
                    "review_id": r.review_id,
                    "status": r.status,
                })
            })
            .collect());
    }
    let row = require_store_row(state, repo_name)?;
    let (refs, keep) = store_refs_and_keep_set(state, &row, &ctx)?;
    let attributed = crate::review_store::gc::attribute(&refs, &keep);
    Ok(attributed
        .into_iter()
        .map(|r| {
            serde_json::json!({
                "ref": r.refname,
                "sha": r.oid,
                "kind": r.kind,
                "review_id": r.review_id,
                "status": r.status,
            })
        })
        .collect())
}

/// `GET /api/reviews/refs?repo=` — every `refs/kbc/*` ref, attributed to a
/// review or `orphan`. Bearer. RS-U5: reads the store, store-wide, once
/// the repo's store is `ready` — see [`review_refs_view`].
pub async fn list_review_refs(
    State(state): State<SharedState>,
    Query(params): Query<ReviewRefsParams>,
) -> Result<impl IntoResponse, ApiError> {
    let (repo, _) = find_repo(&state, &params.repo)?;
    let root = repo.path.clone();
    let repo_name = params.repo.clone();
    let st = state.clone();
    let refs = crate::review_jobs::spawn_blocking_tracked(move || {
        review_refs_view(&st, &repo_name, &root)
    })
    .await
    .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({
            "schema": REFS_SCHEMA,
            "repo": params.repo,
            "refs": refs,
        })),
    ))
}

/// What one pass decided, as the route renders it. `candidates` is the
/// refname list this pass classified — the response's `deleted` array and
/// `deleted_count`, EXACTLY as before, so `kb-code review refs gc`'s
/// dry-run wording and its per-ref output are unchanged. `applied` /
/// `reason` / `detail` are ADDED so a guard that REFUSED the apply is
/// visible instead of being reported as a clean success.
struct GcReviewRefsOutcome {
    candidates: Vec<String>,
    applied: bool,
    /// [`crate::review_store::maint::GcRunReport::reason`]'s vocabulary on
    /// the store branch, so the two report the same reasons the same way.
    reason: &'static str,
    detail: Option<String>,
}

/// Synchronous body of [`gc_review_refs`]. RS-U5: store-wide (README §5.4)
/// when a mutation is ADMITTED against the repo's store — the same
/// `admit_mutation` verdict capture and the other two write paths use; the
/// legacy per-repo work-tree GC otherwise, unchanged.
///
/// The store branch is NOT a second GC engine: it hands the whole pass to
/// [`crate::review_store::maint::run_gc_pass`] — the same entry point
/// `kb-code store gc --yes` uses — which takes the store's `ops` lock
/// itself for the whole list -> keep-set -> classify -> guard-check ->
/// bundle -> apply -> timestamp sequence, and the only PRODUCTION route to a
/// ref-delete apply at all: `review_store::gc::apply` is `pub(crate)` and
/// takes a guard token only `review_store` mints, so this module could not
/// call it directly even if it tried.
/// RS-U5 originally called `gc::apply` from here directly, which meant this
/// route deleted refs across the
/// WHOLE store with no pre-apply bundle, no restore-guard check, no
/// DB-truth high-water check, and without recording
/// `state_json.last_gc_apply` (so the monthly cruft cooldown was judged
/// from a stale timestamp). `bypass_guard` is `false`: this route has no
/// `--yes`, and an operator acknowledgement belongs to `store gc`.
fn gc_review_refs_inner(
    state: &SharedState,
    repo_name: &str,
    work_root: &Path,
    dry_run: bool,
) -> Result<GcReviewRefsOutcome, ApiError> {
    // RS-U6 review fix — the store branch is chosen by `admit_mutation`,
    // the crate's ONE verdict and the one capture runs, NOT by
    // `GitCtx::is_fallback` (which reads only `state == "ready"` and
    // never consults `unavailable_reason()`). A `Disabled` store, or a
    // `GitTooOld` one, therefore takes the SAME legacy work-tree branch
    // capture's writes did — instead of a store-wide pass over a store
    // that never held the ref, while the clone kept it. A refusal
    // (seeding / held elsewhere) propagates as a 503; it is never read
    // as "no store" — see `WriteRoot`.
    let admitted = state
        .review_stores
        .admit_mutation(&state.store, repo_name)
        .map_err(store_refusal_error)?;
    let Some(handle) = admitted else {
        // No usable store (absent / not registered / disabled): the legacy
        // per-repo work-tree pass, byte for byte as before.
        let listed = list_kbc_refs(&WorkTreeRoot::user_clone(work_root))?;
        let pr_bound = state.store.list_pr_bound_reviews(repo_name)?;
        let patch_keys = state.store.list_patchset_keys_for_repo(repo_name)?;
        let patchset_keys: HashSet<(i64, i64)> = patch_keys.into_iter().collect();
        let attributed = attribute_kbc_refs(listed, &pr_bound, &patchset_keys);
        let orphans: Vec<AttributedRef> = attributed
            .into_iter()
            .filter(|r| r.status == "orphan")
            .collect();
        let would: Vec<String> = orphans.iter().map(|r| r.name.clone()).collect();
        if !dry_run {
            for r in &orphans {
                delete_kbc_ref(&WorkTreeRoot::user_clone(work_root), r.parsed.clone())?;
            }
        }
        let n = would.len();
        return Ok(GcReviewRefsOutcome {
            candidates: would,
            applied: !dry_run && n > 0,
            reason: if n == 0 {
                "nothing-to-do"
            } else if dry_run {
                "dry-run"
            } else {
                "applied"
            },
            detail: None,
        });
    };
    // The handle carries the admitted store's own id/uuid, so the row is
    // keyed by THAT — never re-resolved by repo name, which could name a
    // different store than the one just admitted. `run_gc_pass` re-reads
    // it under the ops lock anyway and refuses if it is no longer ready.
    let row = state.store.get_review_store(handle.id)?.ok_or_else(|| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "review store row vanished mid-request",
        )
    })?;
    // `run_gc_pass` takes the ops lock ITSELF, for the whole
    // list -> keep-set -> classify -> guard -> apply sequence — a
    // blocking acquire is safe and expected here: we are already running
    // inside `spawn_blocking` (`seed::verify_connectivity` does the same).
    // A capture minting a patchset ref, or `start-pr` binding a new PR,
    // racing the scan must not invalidate a decision this pass already
    // made; a dry run takes the lock too — a torn snapshot would make for
    // a dishonest report. Re-deriving the candidates here instead of
    // passing them in is deliberate: the guards must run against exactly
    // the classification they were decided on, under one lock.
    let (report, candidates) = crate::review_store::maint::run_gc_pass(
        &state.review_stores,
        &state.store,
        &row,
        !dry_run,
        false,
        chrono::Utc::now().timestamp(),
    )
    .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(GcReviewRefsOutcome {
        candidates,
        applied: report.applied,
        reason: report.reason,
        detail: report.detail,
    })
}

/// `POST /api/reviews/refs/gc?repo=&dry_run=` — delete orphan refs and
/// refs of deleted reviews. LOOPBACK-ONLY. `dry_run` default ON. RS-U5:
/// store-wide once the repo's store is `ready` — see
/// [`gc_review_refs_inner`], which applies store-wide candidates ONLY
/// through the guarded [`crate::review_store::maint::run_gc_pass`] pass.
///
/// `deleted` / `deleted_count` keep their pre-wave meaning: the refs this
/// pass classified as delete candidates (a dry run reports the same list
/// without deleting it). `applied` / `reason` / `detail` are the
/// ADDITIONAL honest half — a store pass refused by the restore guard or
/// by the high-water check reports `applied: false` with the reason and
/// detail, never a bare success.
pub async fn gc_review_refs(
    State(state): State<SharedState>,
    Query(params): Query<ReviewRefsGcParams>,
) -> Result<impl IntoResponse, ApiError> {
    let (repo, _) = find_repo(&state, &params.repo)?;
    let dry_run = dry_run_default_on(&params.dry_run);
    let root = repo.path.clone();
    let repo_name = params.repo.clone();
    let st = state.clone();
    let out = crate::review_jobs::spawn_blocking_tracked(move || {
        gc_review_refs_inner(&st, &repo_name, &root, dry_run)
    })
    .await
    .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    let deleted_count = out.candidates.len();
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({
            "schema": REFS_SCHEMA,
            "repo": params.repo,
            "dry_run": dry_run,
            "deleted": out.candidates,
            "deleted_count": deleted_count,
            "applied": out.applied,
            "reason": out.reason,
            "detail": out.detail,
        })),
    ))
}

// --- unit tests ------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// A6.f3 / M3, the `start-pr` fallback's base fetch: a stalled remote
    /// is a `Timeout` within the deadline, not a hang.
    #[test]
    fn fetch_remote_base_against_a_stalled_remote_times_out_within_the_deadline() {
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
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        });
        let tmp = tempfile::tempdir().unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec![
                "remote",
                "add",
                "origin",
                &format!("git://127.0.0.1:{port}/acme/widget.git"),
            ],
        ] {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(tmp.path())
                .args(&args)
                .output()
                .unwrap();
            assert!(out.status.success());
        }
        let root = crate::git::roots::WorkTreeRoot::user_clone(tmp.path());
        let branch = parse_user_ref("main").unwrap();
        let t0 = std::time::Instant::now();
        let err =
            fetch_remote_base_with(&root, &branch, std::time::Duration::from_secs(2)).unwrap_err();
        stop.store(true, Ordering::SeqCst);
        assert!(t0.elapsed() < std::time::Duration::from_secs(30));
        assert!(
            matches!(err, ReviewGitError::Timeout { secs: 2 }),
            "{err:?}"
        );
        assert!(err.to_string().contains("timeout"), "{err}");
    }

    /// A6.f1: the files that talk to GitHub on a review's behalf reach it
    /// ONLY through `forge_ctx` — a bare `state.github` read there skips
    /// both the store's `forge_slug` and the D12 binding.
    #[test]
    fn review_surfaces_reach_github_only_through_forge_ctx() {
        for (name, src) in [
            ("review_sweep.rs", include_str!("review_sweep.rs")),
            ("review_sync.rs", include_str!("review_sync.rs")),
            (
                "review_github_threads.rs",
                include_str!("review_github_threads.rs"),
            ),
        ] {
            let code: String = src
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            assert!(
                !code.contains("state.github") && !code.contains("github::github_repo("),
                "{name} reads GitHub outside reviews::forge_ctx"
            );
        }
    }

    /// K2 carry — the ambient GitHub client is unreachable outside
    /// `reviews::forge_ctx`: `state.github` is an `AmbientGithub` whose only
    /// non-test accessor takes a `ForgeKey`, and `ForgeKey` can be minted
    /// only in this module. This scans EVERY source file for the two ways
    /// around it (a bare origin parse, or minting/using the key elsewhere).
    #[test]
    fn the_ambient_github_client_and_origin_parse_live_only_in_forge_ctx() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        walk(&src, &mut files);
        assert!(files.len() > 50, "walked the source tree");
        for f in files {
            let rel = f.strip_prefix(&src).unwrap().to_string_lossy().to_string();
            // Definitions / the one sanctioned home.
            if matches!(rel.as_str(), "reviews.rs" | "github.rs" | "state.rs")
                || rel.ends_with("tests.rs")
            {
                continue;
            }
            let text = std::fs::read_to_string(&f).unwrap();
            let code: String = text
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            for needle in ["github_repo(", "ForgeKey", ".with_key(", "state.github"] {
                assert!(
                    !code.contains(needle),
                    "{rel} reaches GitHub outside reviews::forge_ctx ({needle})"
                );
            }
        }
    }

    #[test]
    fn should_auto_capture_requires_all_gates() {
        assert!(should_auto_capture(true, true, false, true));
        assert!(!should_auto_capture(false, true, false, true)); // config off
        assert!(!should_auto_capture(true, false, false, true)); // closed
        assert!(!should_auto_capture(true, true, true, true)); // tip same
        assert!(!should_auto_capture(true, true, false, false)); // debounce
    }

    #[test]
    fn reject_user_ref_blocks_injection_shapes() {
        assert!(reject_user_ref("main").is_ok());
        assert!(reject_user_ref("feature/x").is_ok());
        assert!(reject_user_ref("--output=/tmp/x").is_err());
        assert!(reject_user_ref("-u").is_err());
        assert!(reject_user_ref("").is_err());
        assert!(reject_user_ref("a b").is_err());
        assert!(reject_user_ref("a..b").is_err());
    }

    #[test]
    fn is_full_sha_accepts_only_40_hex() {
        assert!(is_full_sha("0123456789abcdef0123456789abcdef01234567"));
        assert!(!is_full_sha("abc"));
        assert!(!is_full_sha("0123456789abcdef0123456789abcdef0123456g"));
    }

    #[test]
    fn patchset_ref_is_digits_only_namespace() {
        assert_eq!(patchset_ref(3, 2), "refs/kbc/review/3/ps2");
    }

    #[test]
    fn parse_kbc_ref_accepts_only_the_daemon_owned_shapes() {
        assert_eq!(
            parse_kbc_ref("refs/kbc/pr/42"),
            Some(KbcRef::Pr { number: 42 })
        );
        assert_eq!(
            parse_kbc_ref("refs/kbc/review/3/ps2"),
            Some(KbcRef::Patchset {
                review_id: 3,
                ps_number: 2
            })
        );
        assert_eq!(
            parse_kbc_ref("refs/kbc/pr/42").unwrap().as_refname(),
            "refs/kbc/pr/42"
        );
        for bad in [
            "refs/kbc/pr/0",
            "refs/kbc/pr/042",
            "refs/kbc/pr/-1",
            "refs/kbc/pr/42/extra",
            "refs/heads/main",
            "refs/kbc/review/3/ps",
            "refs/kbc/review/3/ps01",
            "refs/kbc/review/foo/ps1",
            "refs/kbc/review/3/ps2/x",
            "--output=/tmp/x",
            "",
        ] {
            assert!(parse_kbc_ref(bad).is_none(), "{bad:?} must not parse");
        }
    }

    /// RS-U5 — the ref family `parse_kbc_ref` grew: `prm/<n>`,
    /// `review/<id>/ps<n>-base`, `hint/<repo_id>/<branch>`. Every accepted
    /// shape round-trips through `as_refname`; the existing `pr`/`ps<n>`
    /// shapes (above) stay byte-compatible — this test only adds coverage,
    /// it never loosens the old one.
    #[test]
    fn parse_kbc_ref_round_trips_every_new_shape() {
        let cases: &[(&str, KbcRef)] = &[
            ("refs/kbc/prm/42", KbcRef::Prm { number: 42 }),
            (
                "refs/kbc/review/3/ps2-base",
                KbcRef::PatchsetBase {
                    review_id: 3,
                    ps_number: 2,
                },
            ),
            (
                "refs/kbc/hint/7/main",
                KbcRef::Hint {
                    repo_id: 7,
                    branch: "main".into(),
                },
            ),
            (
                "refs/kbc/hint/7/release/2026.09",
                KbcRef::Hint {
                    repo_id: 7,
                    branch: "release/2026.09".into(),
                },
            ),
        ];
        for (name, want) in cases {
            let got = parse_kbc_ref(name).unwrap_or_else(|| panic!("{name} must parse"));
            assert_eq!(&got, want, "{name}");
            assert_eq!(got.as_refname(), *name, "{name} must round-trip");
        }
    }

    /// The negative half of the same coverage: every shape a hostile or
    /// malformed name could take, across every new prefix.
    #[test]
    fn parse_kbc_ref_rejects_every_malformed_new_shape() {
        for bad in [
            // prm: same digit discipline as pr.
            "refs/kbc/prm/0",
            "refs/kbc/prm/042",
            "refs/kbc/prm/-1",
            "refs/kbc/prm/",
            "refs/kbc/prm/42/extra",
            // ps<n>-base: the suffix must be exact, and the number strict.
            "refs/kbc/review/3/ps-base",
            "refs/kbc/review/3/ps02-base",
            "refs/kbc/review/3/ps2-basex",
            "refs/kbc/review/3/ps2-Base",
            "refs/kbc/review/03/ps2-base",
            // hint: repo_id strict, branch check-ref-format-valid.
            "refs/kbc/hint/0/main",
            "refs/kbc/hint/07/main",
            "refs/kbc/hint/-1/main",
            "refs/kbc/hint/7/",
            "refs/kbc/hint/7",
            "refs/kbc/hint/7/.hidden",
            "refs/kbc/hint/7/a..b",
            "refs/kbc/hint/7/a b",
            "refs/kbc/hint/7/x.lock",
            "refs/kbc/hint/foo/main",
            // `pr/42m` must not be silently accepted as `pr/42`.
            "refs/kbc/pr/42m",
        ] {
            assert!(parse_kbc_ref(bad).is_none(), "{bad:?} must not parse");
        }
    }

    #[test]
    fn hint_ref_validates_the_branch_and_repo_id() {
        assert_eq!(hint_ref(7, "main").as_deref(), Some("refs/kbc/hint/7/main"));
        assert_eq!(
            hint_ref(7, "release/2026.09").as_deref(),
            Some("refs/kbc/hint/7/release/2026.09")
        );
        assert_eq!(hint_ref(0, "main"), None);
        assert_eq!(hint_ref(-1, "main"), None);
        assert_eq!(hint_ref(7, ""), None);
        assert_eq!(hint_ref(7, ".hidden"), None);
        assert_eq!(hint_ref(7, "a..b"), None);
        assert_eq!(hint_ref(7, "a b"), None);
        assert_eq!(hint_ref(7, "x.lock"), None);
        // A branch shaped like an option is still safe: the assembled ref
        // starts with `refs/`, never with `-` (see `RefName::branch`'s own
        // test for why this is fine as a git argv token).
        assert!(hint_ref(7, "--upload-pack=x")
            .as_deref()
            .is_some_and(|r| r.starts_with("refs/kbc/hint/7/")));
    }

    #[test]
    fn patchset_base_ref_is_digits_only_namespace() {
        assert_eq!(patchset_base_ref(3, 2), "refs/kbc/review/3/ps2-base");
    }

    #[test]
    fn prm_ref_is_digits_only_namespace() {
        assert_eq!(prm_ref(42), "refs/kbc/prm/42");
    }

    #[test]
    fn parse_on_closed_names_the_vocabulary() {
        assert_eq!(parse_on_closed(None).unwrap(), None);
        assert_eq!(
            parse_on_closed(Some("reopen")).unwrap(),
            Some(OnClosed::Reopen)
        );
        assert_eq!(parse_on_closed(Some("new")).unwrap(), Some(OnClosed::New));
        let err = parse_on_closed(Some("reuse")).unwrap_err();
        assert!(err.contains("reopen|new"), "{err}");
    }

    #[test]
    fn delete_blocked_by_published_only_when_stamped_and_unforced() {
        assert!(delete_blocked_by_published(Some(1), false));
        assert!(!delete_blocked_by_published(Some(1), true));
        assert!(!delete_blocked_by_published(None, false));
        assert!(!delete_blocked_by_published(None, true));
    }

    #[test]
    fn dry_run_default_on_treats_omitted_as_true() {
        assert!(dry_run_default_on(&None));
        assert!(dry_run_default_on(&Some("1".into())));
        assert!(!dry_run_default_on(&Some("0".into())));
        assert!(!dry_run_default_on(&Some("false".into())));
    }

    #[test]
    fn attribute_kbc_refs_marks_unreferenced_as_orphan() {
        let listed = vec![
            (
                KbcRef::Pr { number: 7 },
                "refs/kbc/pr/7".into(),
                "a".repeat(40),
            ),
            (
                KbcRef::Patchset {
                    review_id: 9,
                    ps_number: 1,
                },
                "refs/kbc/review/9/ps1".into(),
                "b".repeat(40),
            ),
            (
                KbcRef::Patchset {
                    review_id: 9,
                    ps_number: 2,
                },
                "refs/kbc/review/9/ps2".into(),
                "c".repeat(40),
            ),
        ];
        let pr_bound = vec![(3, 7, "open".into())];
        let mut keys = HashSet::new();
        keys.insert((9, 1));
        let out = attribute_kbc_refs(listed, &pr_bound, &keys);
        assert_eq!(out[0].status, "bound");
        assert_eq!(out[0].review_id, Some(3));
        assert_eq!(out[1].status, "bound");
        assert_eq!(out[1].review_id, Some(9));
        assert_eq!(out[2].status, "orphan");
        assert_eq!(out[2].review_id, None);
    }

    /// RS-U5 review fix — the fallback (pre-store) path must stay
    /// byte-identical: a `-base` ref (store-only, README §5.4/§8, never
    /// legitimately written into a work tree) must stay INVISIBLE to
    /// `list_kbc_refs`, exactly as it was before `parse_kbc_ref` learned to
    /// recognise the shape — not newly surfaced and deleted as an orphan.
    #[test]
    fn list_kbc_refs_never_surfaces_store_only_shapes() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fn git(dir: &Path, args: &[&str]) {
            let out = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["config", "user.email", "t@e.com"]);
        git(dir, &["config", "user.name", "T"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", "c1"]);
        let sha = String::from_utf8(
            Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["rev-parse", "HEAD"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_string();
        git(dir, &["update-ref", &patchset_ref(3, 1), &sha]);
        git(dir, &["update-ref", &patchset_base_ref(3, 1), &sha]);
        let listed = list_kbc_refs(&WorkTreeRoot::user_clone(dir)).unwrap();
        let names: Vec<String> = listed.iter().map(|(_, name, _)| name.clone()).collect();
        assert!(names.contains(&patchset_ref(3, 1)), "{names:?}");
        assert!(
            !names.contains(&patchset_base_ref(3, 1)),
            "a -base ref must stay invisible to the work-tree lister: {names:?}"
        );
    }

    // --- V76-R1a: start_pr_base (the base ladder) ---------------------------

    fn lgit(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn lgit_out(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git runs");
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    /// A (repo, bare `origin`) pair sharing one base commit on `main`,
    /// where origin's `main` then advances `extra` empty commits past the
    /// local one (via a second clone), and a PR ref `refs/pull/<n>/head`
    /// carries one commit on top of the base. Returns the three tempdirs
    /// (alive for the whole test), the repo dir, the base sha, the PR head
    /// sha and the advanced remote tip.
    fn ladder_fixture(
        pr_number: u32,
        extra: u32,
    ) -> (
        tempfile::TempDir,
        tempfile::TempDir,
        tempfile::TempDir,
        std::path::PathBuf,
        String,
        String,
        String,
    ) {
        let bare_tmp = tempfile::tempdir().unwrap();
        let bare_dir = bare_tmp.path().join("origin.git");
        std::fs::create_dir_all(&bare_dir).unwrap();
        lgit(&bare_dir, &["init", "-q", "--bare", "-b", "main"]);

        let repo_tmp = tempfile::tempdir().unwrap();
        let repo_dir = repo_tmp.path().to_path_buf();
        lgit(&repo_dir, &["init", "-q", "-b", "main"]);
        lgit(&repo_dir, &["config", "user.email", "t@e.com"]);
        lgit(&repo_dir, &["config", "user.name", "T"]);
        std::fs::write(repo_dir.join("base.txt"), "base\n").unwrap();
        lgit(&repo_dir, &["add", "-A"]);
        lgit(&repo_dir, &["commit", "-q", "-m", "base"]);
        let base_sha = lgit_out(&repo_dir, &["rev-parse", "HEAD"]);
        lgit(
            &repo_dir,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/acme/widget.git",
            ],
        );
        lgit(
            &repo_dir,
            &[
                "config",
                &format!("url.{}.insteadOf", bare_dir.display()),
                "https://github.com/acme/widget.git",
            ],
        );
        // Origin gets main at the base commit…
        lgit(&repo_dir, &["push", "-q", "origin", "HEAD:refs/heads/main"]);

        // …then a second clone advances origin's main past the local one.
        let clone_tmp = tempfile::tempdir().unwrap();
        let clone_dir = clone_tmp.path().join("clone");
        lgit(
            repo_tmp.path(),
            &[
                "clone",
                "-q",
                bare_dir.to_str().unwrap(),
                clone_dir.to_str().unwrap(),
            ],
        );
        lgit(&clone_dir, &["config", "user.email", "t@e.com"]);
        lgit(&clone_dir, &["config", "user.name", "T"]);
        for i in 0..extra {
            lgit(
                &clone_dir,
                &[
                    "commit",
                    "-q",
                    "--allow-empty",
                    "-m",
                    &format!("remote {i}"),
                ],
            );
        }
        lgit(
            &clone_dir,
            &["push", "-q", "origin", "HEAD:refs/heads/main"],
        );
        let remote_tip = lgit_out(&clone_dir, &["rev-parse", "HEAD"]);

        // The PR branch forks from the BASE commit (so the merge-base
        // answer is exactly `base_sha`).
        lgit(&repo_dir, &["checkout", "-q", "-b", "pr-branch"]);
        std::fs::write(repo_dir.join("feature.txt"), "feature\n").unwrap();
        lgit(&repo_dir, &["add", "-A"]);
        lgit(&repo_dir, &["commit", "-q", "-m", "pr commit"]);
        let pr_sha = lgit_out(&repo_dir, &["rev-parse", "HEAD"]);
        lgit(
            &repo_dir,
            &[
                "push",
                "-q",
                "origin",
                &format!("HEAD:refs/pull/{pr_number}/head"),
            ],
        );
        lgit(&repo_dir, &["checkout", "-q", "main"]);

        (
            repo_tmp, bare_tmp, clone_tmp, repo_dir, base_sha, pr_sha, remote_tip,
        )
    }

    /// The ladder fixture with the PR targeting a NON-DEFAULT branch
    /// (`develop`) — the shape the fallback used to get wrong. `develop`
    /// forks at the base commit and gets its own commit BEFORE the PR
    /// branches off it, so the PR's true fork point is NOT reachable from
    /// `main` at all; a base taken against `main` therefore yields a
    /// DIFFERENT sha, which is what makes this a consumer-visible defect
    /// rather than a labelling one. Both branches then advance on origin,
    /// so the fetch is load-bearing too.
    struct DevelopTarget {
        // Keep the tempdirs alive for the whole test.
        _repo_tmp: tempfile::TempDir,
        _bare_tmp: tempfile::TempDir,
        _clone_tmp: tempfile::TempDir,
        dir: std::path::PathBuf,
        /// The commit both branches forked from — the merge-base a
        /// `main`-based base produces.
        fork_sha: String,
        /// The PR's own true fork point, on `develop`.
        develop_fork_sha: String,
        pr_sha: String,
        /// `origin/develop`'s advanced tip.
        develop_tip: String,
    }

    fn ladder_fixture_targeting_develop(pr_number: u32) -> DevelopTarget {
        let bare_tmp = tempfile::tempdir().unwrap();
        let bare_dir = bare_tmp.path().join("origin.git");
        std::fs::create_dir_all(&bare_dir).unwrap();
        lgit(&bare_dir, &["init", "-q", "--bare", "-b", "main"]);

        let repo_tmp = tempfile::tempdir().unwrap();
        let repo_dir = repo_tmp.path().to_path_buf();
        lgit(&repo_dir, &["init", "-q", "-b", "main"]);
        lgit(&repo_dir, &["config", "user.email", "t@e.com"]);
        lgit(&repo_dir, &["config", "user.name", "T"]);
        std::fs::write(repo_dir.join("base.txt"), "base\n").unwrap();
        lgit(&repo_dir, &["add", "-A"]);
        lgit(&repo_dir, &["commit", "-q", "-m", "base"]);
        let fork_sha = lgit_out(&repo_dir, &["rev-parse", "HEAD"]);
        lgit(
            &repo_dir,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/acme/widget.git",
            ],
        );
        lgit(
            &repo_dir,
            &[
                "config",
                &format!("url.{}.insteadOf", bare_dir.display()),
                "https://github.com/acme/widget.git",
            ],
        );
        lgit(&repo_dir, &["push", "-q", "origin", "HEAD:refs/heads/main"]);

        // `develop` forks at the base commit and gets its own commit, so
        // the PR's true fork point is NOT reachable from `main`.
        lgit(&repo_dir, &["checkout", "-q", "-b", "develop"]);
        std::fs::write(repo_dir.join("dev.txt"), "dev\n").unwrap();
        lgit(&repo_dir, &["add", "-A"]);
        lgit(&repo_dir, &["commit", "-q", "-m", "develop commit"]);
        let develop_fork_sha = lgit_out(&repo_dir, &["rev-parse", "HEAD"]);
        lgit(
            &repo_dir,
            &["push", "-q", "origin", "HEAD:refs/heads/develop"],
        );

        // The PR branches off `develop`'s tip.
        lgit(&repo_dir, &["checkout", "-q", "-b", "pr-branch"]);
        std::fs::write(repo_dir.join("feature.txt"), "feature\n").unwrap();
        lgit(&repo_dir, &["add", "-A"]);
        lgit(&repo_dir, &["commit", "-q", "-m", "pr commit"]);
        let pr_sha = lgit_out(&repo_dir, &["rev-parse", "HEAD"]);
        lgit(
            &repo_dir,
            &[
                "push",
                "-q",
                "origin",
                &format!("HEAD:refs/pull/{pr_number}/head"),
            ],
        );
        lgit(&repo_dir, &["checkout", "-q", "main"]);

        // A second clone advances BOTH branches on origin, so the base
        // rung's fetch is load-bearing and the mirror's own `main` is
        // stale.
        let clone_tmp = tempfile::tempdir().unwrap();
        let clone_dir = clone_tmp.path().join("clone");
        lgit(
            repo_tmp.path(),
            &[
                "clone",
                "-q",
                bare_dir.to_str().unwrap(),
                clone_dir.to_str().unwrap(),
            ],
        );
        lgit(&clone_dir, &["config", "user.email", "t@e.com"]);
        lgit(&clone_dir, &["config", "user.name", "T"]);
        lgit(
            &clone_dir,
            &["commit", "-q", "--allow-empty", "-m", "main moves"],
        );
        lgit(
            &clone_dir,
            &["push", "-q", "origin", "HEAD:refs/heads/main"],
        );
        lgit(
            &clone_dir,
            &["checkout", "-q", "-B", "develop", "origin/develop"],
        );
        lgit(
            &clone_dir,
            &["commit", "-q", "--allow-empty", "-m", "develop moves"],
        );
        let develop_tip = lgit_out(&clone_dir, &["rev-parse", "HEAD"]);
        lgit(
            &clone_dir,
            &["push", "-q", "origin", "HEAD:refs/heads/develop"],
        );

        DevelopTarget {
            _repo_tmp: repo_tmp,
            _bare_tmp: bare_tmp,
            _clone_tmp: clone_tmp,
            dir: repo_dir,
            fork_sha,
            develop_fork_sha,
            pr_sha,
            develop_tip,
        }
    }

    #[test]
    fn start_pr_base_without_a_remote_keeps_the_local_default() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        lgit(dir, &["init", "-q", "-b", "main"]);
        lgit(dir, &["config", "user.email", "t@e.com"]);
        lgit(dir, &["config", "user.name", "T"]);
        std::fs::write(dir.join("a.txt"), "x\n").unwrap();
        lgit(dir, &["add", "-A"]);
        lgit(dir, &["commit", "-q", "-m", "c1"]);

        let (base_ref, source, _) = start_pr_base(
            &WorkTreeRoot::user_clone(dir),
            None,
            Some("main"),
            Some("pr-branch"),
        )
        .unwrap();
        assert_eq!(base_ref, "main");
        assert_eq!(source, BaseSource::LocalDefault);
    }

    /// A6-5 — the no-store reuse path refreshes the base branch: a stale
    /// `refs/remotes/origin/main` is moved to origin's tip (it used to stay
    /// where the clone last fetched it, so a rebased PR's diff swallowed
    /// every target commit in between).
    #[test]
    fn refresh_origin_base_moves_a_stale_remote_tracking_base() {
        let (_r, _b, _c, dir, base_sha, _pr_sha, remote_tip) = ladder_fixture(7, 2);
        assert_ne!(base_sha, remote_tip);
        lgit(&dir, &["update-ref", "refs/remotes/origin/main", &base_sha]);
        let root = WorkTreeRoot::user_clone(&dir);
        assert_eq!(refresh_origin_base(&root, "refs/remotes/origin/main"), None);
        assert_eq!(
            lgit_out(&dir, &["rev-parse", "refs/remotes/origin/main"]),
            remote_tip
        );
        // Shapes that name no origin branch are left alone.
        assert_eq!(origin_branch_of_base_ref("main"), None);
        assert_eq!(origin_branch_of_base_ref(&base_sha), None);
        assert_eq!(origin_branch_of_base_ref("refs/remotes/origin/"), None);
        assert_eq!(refresh_origin_base(&root, &base_sha), None);
    }

    /// A6-1 (no-store path) — `capture_patchset_outcome` is what creation,
    /// reuse and snapshot call on a repo WITHOUT a ready store. After a real
    /// `--no-ff` merge the target contains the PR head, and the capture used
    /// to mint an empty patchset (then 409 `pr-already-merged`); it now pins
    /// the merge-time base (`M^1`) so the merged PR keeps its real diff. A
    /// FAST-FORWARD merge has no merge commit to name that base, so it is
    /// still refused with the typed 409.
    #[test]
    fn a_merged_pr_is_pinned_to_its_merge_time_base_on_the_no_store_capture_path() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        lgit(dir, &["init", "-q", "-b", "main"]);
        lgit(dir, &["config", "user.email", "t@e.com"]);
        lgit(dir, &["config", "user.name", "T"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        lgit(dir, &["add", "-A"]);
        lgit(dir, &["commit", "-q", "-m", "c1"]);
        let c1 = lgit_out(dir, &["rev-parse", "HEAD"]);
        lgit(dir, &["checkout", "-q", "-b", "pr-branch"]);
        std::fs::write(dir.join("b.txt"), "two\n").unwrap();
        lgit(dir, &["add", "-A"]);
        lgit(dir, &["commit", "-q", "-m", "c2"]);
        let head = lgit_out(dir, &["rev-parse", "HEAD"]);
        lgit(dir, &["update-ref", &pr_ref(7), &head]);
        lgit(dir, &["checkout", "-q", "main"]);

        let db = tempfile::tempdir().unwrap();
        let store = Store::open(&db.path().join("i.db")).unwrap();
        let bus = EventBus::default();
        let id = store
            .create_review("r", Some("t"), "main", &pr_ref(7), None, 1)
            .unwrap();
        let review = store.get_review(id).unwrap().unwrap();
        let root = WorkTreeRoot::user_clone(dir);
        // Open PR: a normal, non-empty capture.
        let ps = capture_patchset_outcome(&store, &bus, &root, &review, 50, true).unwrap();
        assert_ne!(ps.ps.base_sha, ps.ps.tip_sha);

        lgit(
            dir,
            &["merge", "--no-ff", "-q", "-m", "Merge PR 7", "pr-branch"],
        );
        let merged = capture_patchset_outcome(&store, &bus, &root, &review, 50, true)
            .expect("a merged PR is captured against its merge-time base");
        assert_eq!(merged.ps.tip_sha, head);
        assert_eq!(
            merged.ps.base_sha, c1,
            "base = the target the PR merged into"
        );
        assert_ne!(
            merged.ps.base_sha, merged.ps.tip_sha,
            "not an empty patchset"
        );
    }

    /// A6-1 — a SQUASH merge never reaches the pr-already-merged refusal: the
    /// squash commit is new, so the PR head is NOT contained in the target
    /// and the ordinary merge-base capture yields a real, non-empty diff.
    /// This pins that, so no forge `merge_commit_sha` lookup is needed.
    #[test]
    fn a_squash_merged_pr_is_not_refused_and_captures_a_non_empty_diff() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        lgit(dir, &["init", "-q", "-b", "main"]);
        lgit(dir, &["config", "user.email", "t@e.com"]);
        lgit(dir, &["config", "user.name", "T"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        lgit(dir, &["add", "-A"]);
        lgit(dir, &["commit", "-q", "-m", "c1"]);
        lgit(dir, &["checkout", "-q", "-b", "pr-branch"]);
        std::fs::write(dir.join("b.txt"), "two\n").unwrap();
        lgit(dir, &["add", "-A"]);
        lgit(dir, &["commit", "-q", "-m", "c2"]);
        let head = lgit_out(dir, &["rev-parse", "HEAD"]);
        lgit(dir, &["update-ref", &pr_ref(7), &head]);
        lgit(dir, &["checkout", "-q", "main"]);
        lgit(dir, &["merge", "--squash", "-q", "pr-branch"]);
        lgit(dir, &["commit", "-q", "-m", "squash PR 7"]);

        let db = tempfile::tempdir().unwrap();
        let store = Store::open(&db.path().join("i.db")).unwrap();
        let bus = EventBus::default();
        let id = store
            .create_review("r", Some("t"), "main", &pr_ref(7), None, 1)
            .unwrap();
        let review = store.get_review(id).unwrap().unwrap();
        let root = WorkTreeRoot::user_clone(dir);
        let ps = capture_patchset_outcome(&store, &bus, &root, &review, 50, true)
            .expect("a squash-merged PR is not refused");
        assert_eq!(ps.ps.tip_sha, head);
        assert_ne!(ps.ps.base_sha, ps.ps.tip_sha, "not an empty patchset");
    }

    /// A6-1 — a PR fast-forwarded into the target and then followed by an
    /// UNRELATED merge: that merge's second parent does not contain the
    /// head, so it must not be taken as the PR's merge (base == head, an
    /// empty diff); the typed 409 stands.
    #[test]
    fn an_unrelated_later_merge_is_not_taken_as_the_prs_merge() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        lgit(dir, &["init", "-q", "-b", "main"]);
        lgit(dir, &["config", "user.email", "t@e.com"]);
        lgit(dir, &["config", "user.name", "T"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        lgit(dir, &["add", "-A"]);
        lgit(dir, &["commit", "-q", "-m", "c1"]);
        lgit(dir, &["checkout", "-q", "-b", "pr-branch"]);
        std::fs::write(dir.join("b.txt"), "two\n").unwrap();
        lgit(dir, &["add", "-A"]);
        lgit(dir, &["commit", "-q", "-m", "c2"]);
        let head = lgit_out(dir, &["rev-parse", "HEAD"]);
        lgit(dir, &["checkout", "-q", "main"]);
        lgit(dir, &["merge", "--ff-only", "-q", "pr-branch"]);
        lgit(dir, &["checkout", "-q", "-b", "other", "HEAD~1"]);
        std::fs::write(dir.join("c.txt"), "three\n").unwrap();
        lgit(dir, &["add", "-A"]);
        lgit(dir, &["commit", "-q", "-m", "c3"]);
        lgit(dir, &["checkout", "-q", "main"]);
        lgit(
            dir,
            &["merge", "--no-ff", "-q", "-m", "Merge other", "other"],
        );
        let tip = lgit_out(dir, &["rev-parse", "HEAD"]);
        let root = WorkTreeRoot::user_clone(dir);
        assert_eq!(merged_pr_base_sha(&root, &tip, &head).unwrap(), None);
    }

    /// A6-1 — the refusal that remains: a fast-forward merge leaves no merge
    /// commit, so there is no base to name and the typed 409 stands.
    #[test]
    fn a_fast_forward_merged_pr_is_refused_on_the_no_store_capture_path() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        lgit(dir, &["init", "-q", "-b", "main"]);
        lgit(dir, &["config", "user.email", "t@e.com"]);
        lgit(dir, &["config", "user.name", "T"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        lgit(dir, &["add", "-A"]);
        lgit(dir, &["commit", "-q", "-m", "c1"]);
        lgit(dir, &["checkout", "-q", "-b", "pr-branch"]);
        std::fs::write(dir.join("b.txt"), "two\n").unwrap();
        lgit(dir, &["add", "-A"]);
        lgit(dir, &["commit", "-q", "-m", "c2"]);
        let head = lgit_out(dir, &["rev-parse", "HEAD"]);
        lgit(dir, &["update-ref", &pr_ref(7), &head]);
        lgit(dir, &["checkout", "-q", "main"]);

        let db = tempfile::tempdir().unwrap();
        let store = Store::open(&db.path().join("i.db")).unwrap();
        let bus = EventBus::default();
        let id = store
            .create_review("r", Some("t"), "main", &pr_ref(7), None, 1)
            .unwrap();
        let review = store.get_review(id).unwrap().unwrap();
        let root = WorkTreeRoot::user_clone(dir);
        capture_patchset_outcome(&store, &bus, &root, &review, 50, true).unwrap();

        lgit(dir, &["merge", "--ff-only", "-q", "pr-branch"]);
        let before = store.list_patchsets(id).unwrap().len();
        let err = capture_patchset_outcome(&store, &bus, &root, &review, 50, true)
            .expect_err("a fast-forwarded PR has no merge-time base");
        assert!(matches!(err, ReviewGitError::PrAlreadyMerged(_)), "{err}");
        let api = ApiError::from(err);
        assert_eq!(api.status_code(), StatusCode::CONFLICT);
        assert_eq!(
            api.problem_type(),
            Some(crate::review_base::URN_PR_ALREADY_MERGED)
        );
        assert_eq!(store.list_patchsets(id).unwrap().len(), before);
    }

    #[test]
    fn start_pr_base_against_a_slightly_ahead_origin_uses_the_merge_base_rung() {
        let (_r, _b, _c, dir, base_sha, pr_sha, remote_tip) = ladder_fixture(7, 2);

        let (base_ref, source, warnings) = start_pr_base(
            &WorkTreeRoot::user_clone(&dir),
            None,
            Some("main"),
            Some("pr-branch"),
        )
        .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(source, BaseSource::MergeBase);
        assert_eq!(base_ref, "refs/remotes/origin/main");
        // The fetch really refreshed the remote-tracking ref…
        assert_eq!(
            lgit_out(&dir, &["rev-parse", "refs/remotes/origin/main"]),
            remote_tip
        );
        // …and ps1's base_sha (merge-based in `capture_patchset`) is the
        // TRUE fork point, not the stale local main's own tip — same sha
        // here only because the fixture's local main never moved; what
        // pins the behaviour is that the merge-base ran against
        // `remote_tip`.
        assert_eq!(
            merge_base_sha(&WorkTreeRoot::user_clone(&dir), &remote_tip, &pr_sha).unwrap(),
            base_sha
        );
    }

    /// THE DEFECT: a PR targeting `develop`, on a repo with no ready store.
    /// The forge rung must win over the default branch, or ps1 is captured
    /// as the `main` delta — a different review entirely, silently.
    #[test]
    fn start_pr_base_bases_a_develop_targeting_pr_on_develop_not_the_default() {
        let fx = ladder_fixture_targeting_develop(7);

        let (base_ref, source, warnings) = start_pr_base(
            &WorkTreeRoot::user_clone(&fx.dir),
            None,
            Some("develop"),
            Some("pr-branch"),
        )
        .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(source, BaseSource::MergeBase);
        assert_eq!(base_ref, "refs/remotes/origin/develop");
        // The fetch really refreshed the TARGET's remote-tracking ref…
        assert_eq!(
            lgit_out(&fx.dir, &["rev-parse", "refs/remotes/origin/develop"]),
            fx.develop_tip
        );
        // …and ps1's base_sha is the PR's true fork point on `develop`.
        assert_eq!(
            merge_base_sha(
                &WorkTreeRoot::user_clone(&fx.dir),
                &fx.develop_tip,
                &fx.pr_sha
            )
            .unwrap(),
            fx.develop_fork_sha
        );
        // …and NOT the answer this path used to produce. `origin/main`'s
        // tip is not in the mirror yet (that is the point of the fetch
        // rung), so bring it in and merge-base against it: `main` never
        // saw the `develop` commit, so the answer is a DIFFERENT — and
        // wrong — base_sha. That difference is the whole defect: the
        // review's diff would have included develop's changes.
        lgit(
            &fx.dir,
            &[
                "fetch",
                "-q",
                "origin",
                "+refs/heads/main:refs/remotes/origin/main",
            ],
        );
        assert_ne!(fx.fork_sha, fx.develop_fork_sha);
        assert_eq!(
            merge_base_sha(
                &WorkTreeRoot::user_clone(&fx.dir),
                &lgit_out(&fx.dir, &["rev-parse", "refs/remotes/origin/main"]),
                &fx.pr_sha
            )
            .unwrap(),
            fx.fork_sha
        );
    }

    /// The PR's head branch is never an answer — a PR that "targets" its
    /// own head branch must fall through to the default branch and SAY so.
    #[test]
    fn start_pr_base_refuses_the_prs_own_head_branch_as_a_base() {
        let fx = ladder_fixture_targeting_develop(7);

        let (base_ref, source, warnings) = start_pr_base(
            &WorkTreeRoot::user_clone(&fx.dir),
            None,
            Some("pr-branch"),
            Some("pr-branch"),
        )
        .unwrap();
        assert_eq!(base_ref, "refs/remotes/origin/main");
        assert_eq!(source, BaseSource::MergeBase);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(
            warnings[0].code,
            crate::review_base::warn::PR_TARGET_ASSUMED
        );
    }

    #[test]
    fn start_pr_base_warns_on_a_stale_mirror_instead_of_refusing() {
        // RS-U6 — the old 409 is gone: the base already comes from the
        // freshly fetched remote tip, so a stale LOCAL default branch is a
        // `stale-mirror` warning, never a refusal.
        let extra = super::STALE_MIRROR_BEHIND_LIMIT + 10;
        let (_r, _b, _c, dir, _base_sha, _pr, _tip) = ladder_fixture(7, extra as u32);

        let (base_ref, source, warnings) = start_pr_base(
            &WorkTreeRoot::user_clone(&dir),
            None,
            Some("main"),
            Some("pr-branch"),
        )
        .unwrap();
        assert_eq!(base_ref, "refs/remotes/origin/main");
        assert_eq!(source, BaseSource::MergeBase);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(warnings[0].code, crate::review_base::warn::STALE_MIRROR);
        assert!(
            warnings[0]
                .message
                .contains(&format!("{extra} commits behind")),
            "{warnings:?}"
        );
    }

    #[test]
    fn start_pr_base_explicit_bypasses_the_stale_mirror_refusal() {
        let extra = super::STALE_MIRROR_BEHIND_LIMIT + 10;
        let (_r, _b, _c, dir, _base, _pr, _tip) = ladder_fixture(7, extra as u32);

        let (base_ref, source, _) = start_pr_base(
            &WorkTreeRoot::user_clone(&dir),
            Some("main"),
            Some("main"),
            Some("pr-branch"),
        )
        .unwrap();
        assert_eq!(base_ref, "main");
        assert_eq!(source, BaseSource::Explicit);
    }

    #[test]
    fn start_pr_base_degrades_to_local_default_when_the_remote_lacks_the_branch() {
        // An origin that exists (the PR fetch needs one) but has no
        // `main` branch at all: the default-branch fetch fails and the
        // ladder falls to the pre-V76 answer, honestly labelled.
        let bare_tmp = tempfile::tempdir().unwrap();
        let bare_dir = bare_tmp.path().join("origin.git");
        std::fs::create_dir_all(&bare_dir).unwrap();
        lgit(&bare_dir, &["init", "-q", "--bare", "-b", "main"]);

        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        lgit(&dir, &["init", "-q", "-b", "main"]);
        lgit(&dir, &["config", "user.email", "t@e.com"]);
        lgit(&dir, &["config", "user.name", "T"]);
        std::fs::write(dir.join("a.txt"), "x\n").unwrap();
        lgit(&dir, &["add", "-A"]);
        lgit(&dir, &["commit", "-q", "-m", "c1"]);
        lgit(
            &dir,
            &["remote", "add", "origin", bare_dir.to_str().unwrap()],
        );

        let (base_ref, source, _) = start_pr_base(
            &WorkTreeRoot::user_clone(&dir),
            None,
            Some("main"),
            Some("pr-branch"),
        )
        .unwrap();
        assert_eq!(base_ref, "main");
        assert_eq!(source, BaseSource::LocalDefault);
    }

    /// Honesty: when the forge named a target that cannot be fetched, ps1
    /// ends up on the default branch — and the envelope must say the PR's
    /// target was NOT used. Silently basing on `main` is the defect.
    #[test]
    fn start_pr_base_warns_when_the_forge_target_cannot_be_fetched() {
        // An origin with a `main` but no `develop`: the PR targets
        // `develop`, whose fetch fails, so the ladder falls to `main`.
        let (_r, _b, _c, dir, _base, _pr, _tip) = ladder_fixture(7, 0);

        let (base_ref, source, warnings) = start_pr_base(
            &WorkTreeRoot::user_clone(&dir),
            None,
            Some("develop"),
            Some("pr-branch"),
        )
        .unwrap();
        assert_eq!(base_ref, "refs/remotes/origin/main");
        assert_eq!(source, BaseSource::MergeBase);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(
            warnings[0].code,
            crate::review_base::warn::PR_TARGET_ASSUMED
        );
        assert!(
            warnings[0].message.contains("develop"),
            "the warning must name the target that was not used: {warnings:?}"
        );
    }

    /// The forge said nothing usable — the ladder assumes the default
    /// branch, and says THAT, not something else.
    #[test]
    fn start_pr_base_warns_when_the_forge_named_no_target() {
        let (_r, _b, _c, dir, _base, _pr, _tip) = ladder_fixture(7, 2);

        let (base_ref, source, warnings) =
            start_pr_base(&WorkTreeRoot::user_clone(&dir), None, None, None).unwrap();
        assert_eq!(base_ref, "refs/remotes/origin/main");
        assert_eq!(source, BaseSource::MergeBase);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(
            warnings[0].code,
            crate::review_base::warn::PR_TARGET_ASSUMED
        );
    }

    // --- normalize_report_shape (V70-A3X) -----------------------------

    #[test]
    fn normalize_report_shape_passes_a_flat_body_through_unchanged() {
        let body = serde_json::json!({
            "verdict": "pass",
            "verdict_headline": "Ships it",
            "verdict_body": "Clean diff, no blockers.",
            "summary": "ok",
            "risk_score": 1,
        });
        let out = normalize_report_shape(body.clone()).unwrap();
        assert_eq!(out, body);
    }

    #[test]
    fn normalize_report_shape_folds_a_nested_verdict_object_into_flat_fields() {
        let body = serde_json::json!({
            "verdict": {"headline": "Ships it", "body": "Clean diff, no blockers."},
            "summary": "ok",
        });
        let out = normalize_report_shape(body).unwrap();
        assert!(out.get("verdict").is_none(), "got {out}");
        assert_eq!(out["verdict_headline"], "Ships it");
        assert_eq!(out["verdict_body"], "Clean diff, no blockers.");
        assert_eq!(out["summary"], "ok");
    }

    #[test]
    fn normalize_report_shape_nested_verdict_never_overwrites_an_explicit_flat_field() {
        let body = serde_json::json!({
            "verdict": {"headline": "from nested", "body": "from nested body"},
            "verdict_headline": "explicit wins",
        });
        let out = normalize_report_shape(body).unwrap();
        assert_eq!(out["verdict_headline"], "explicit wins");
        // `verdict_body` had no explicit top-level value, so the nested
        // one still fills it in.
        assert_eq!(out["verdict_body"], "from nested body");
    }

    #[test]
    fn normalize_report_shape_rejects_an_unknown_top_level_key() {
        let body = serde_json::json!({"summary": "ok", "totally_made_up_field": 1});
        let err = normalize_report_shape(body).unwrap_err();
        assert_eq!(err.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            err.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/problem+json"
        );
    }

    #[test]
    fn normalize_report_shape_rejects_a_verdict_that_is_neither_string_nor_object() {
        let body = serde_json::json!({"verdict": 42});
        assert!(normalize_report_shape(body).is_err());
    }

    #[test]
    fn normalize_report_shape_rejects_a_non_object_body() {
        let err = normalize_report_shape(serde_json::json!("just a string")).unwrap_err();
        assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn normalize_report_shape_accepts_a_string_verdict_and_null_verdict_unchanged() {
        let with_string = serde_json::json!({"verdict": "concerns"});
        assert_eq!(
            normalize_report_shape(with_string.clone()).unwrap(),
            with_string
        );
        let with_null = serde_json::json!({"verdict": null, "summary": "x"});
        let out = normalize_report_shape(with_null).unwrap();
        assert_eq!(out["verdict"], serde_json::Value::Null);
    }

    #[test]
    fn verdict_stale_is_false_without_a_verdict_or_newer_ps() {
        let base = ReviewRow {
            id: 1,
            repo: "r".into(),
            title: None,
            base_ref: "main".into(),
            head_ref: "feature".into(),
            session_id: None,
            state: "open".into(),
            created_at: 0,
            updated_at: 0,
            verdict: None,
            verdict_note: None,
            verdict_at: None,
            verdict_ps: None,
        };
        let (v, stale) = verdict_block(&base, Some(2));
        assert!(v.is_null());
        assert!(!stale);

        let set = ReviewRow {
            verdict: Some("approve".into()),
            verdict_ps: Some(1),
            ..base.clone()
        };
        let (v, stale) = verdict_block(&set, Some(2));
        assert_eq!(v["state"], "approve");
        assert!(stale);
        let (_, fresh) = verdict_block(&set, Some(1));
        assert!(!fresh);
        let (_, none) = verdict_block(&set, None);
        assert!(!none);
    }

    #[test]
    fn capture_and_gc_on_a_real_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fn git(dir: &Path, args: &[&str]) {
            let out = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["config", "user.email", "t@e.com"]);
        git(dir, &["config", "user.name", "T"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", "c1"]);
        git(dir, &["checkout", "-q", "-b", "feature"]);
        std::fs::write(dir.join("a.txt"), "two\n").unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", "c2"]);

        let db = tempfile::tempdir().unwrap();
        let store = Store::open(&db.path().join("i.db")).unwrap();
        let bus = EventBus::default();
        let id = store
            .create_review("r", Some("t"), "main", "feature", None, 1)
            .unwrap();
        let review = store.get_review(id).unwrap().unwrap();
        let ps1 = capture_patchset(
            &store,
            &bus,
            &WorkTreeRoot::user_clone(dir),
            &review,
            50,
            false,
        )
        .unwrap();
        assert_eq!(ps1.ps_number, 1);
        // ref exists
        let show = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["show-ref", "--verify", &patchset_ref(id, 1)])
            .output()
            .unwrap();
        assert!(show.status.success());

        // amend → ps2
        std::fs::write(dir.join("a.txt"), "three\n").unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "--amend", "-m", "c2b"]);
        let ps2 = capture_patchset(
            &store,
            &bus,
            &WorkTreeRoot::user_clone(dir),
            &review,
            50,
            false,
        )
        .unwrap();
        assert_eq!(ps2.ps_number, 2);
        assert_ne!(ps1.tip_sha, ps2.tip_sha);

        // max_patchsets=1 → next capture GCs ps1
        std::fs::write(dir.join("a.txt"), "four\n").unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "--amend", "-m", "c2c"]);
        let ps3 = capture_patchset(
            &store,
            &bus,
            &WorkTreeRoot::user_clone(dir),
            &review,
            1,
            false,
        )
        .unwrap();
        assert_eq!(ps3.ps_number, 3);
        assert!(store.get_patchset(id, 1).unwrap().is_none());
        let show1 = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["show-ref", "--verify", &patchset_ref(id, 1)])
            .output()
            .unwrap();
        assert!(!show1.status.success(), "ps1 ref must be gone after GC");
    }

    // -- PRR-R4: pr-status local half + additive read fields -------------

    #[test]
    fn local_pr_status_matches_when_snapshot_equals_latest_ps_tip() {
        let (matches, stale) = local_pr_status(Some("abc123"), "abc123");
        assert!(matches);
        assert!(!stale);
    }

    #[test]
    fn local_pr_status_is_stale_when_ps_tip_diverges_from_the_snapshot() {
        let (matches, stale) = local_pr_status(Some("abc123"), "def456");
        assert!(!matches);
        assert!(stale);
    }

    #[test]
    fn local_pr_status_is_stale_when_there_is_no_stored_snapshot_at_all() {
        // Should be unreachable in practice (`create_review_pr` always
        // stamps `pr_head_sha`), but a missing snapshot must never read as
        // a false "matches" — same "an unknown never reads as fine"
        // discipline as the rest of this crate's degrade posture.
        let (matches, stale) = local_pr_status(None, "def456");
        assert!(!matches);
        assert!(stale);
    }

    #[test]
    fn pr_binding_and_report_fields_are_additive_and_parse_cheaply() {
        let binding = ReviewPrBinding {
            pr_number: Some(7),
            pr_repo_slug: Some("acme/widget".into()),
            pr_head_sha: Some("deadbeef".into()),
            pr_meta_json: Some(r#"{"title":"x","draft":false}"#.into()),
            pr_meta_fetched_at: Some(1_000),
            artifact_hint_kb: Some("platform".into()),
            artifact_hint_id: Some("doc123".into()),
        };
        let report = ReviewReport {
            report_json: Some(r#"{"summary":"ok","risk_score":0.42}"#.into()),
            report_updated_at: Some(2_000),
        };
        let fields = pr_binding_and_report_fields(&binding, &report);
        assert_eq!(fields["pr_number"], 7);
        assert_eq!(fields["pr_repo_slug"], "acme/widget");
        assert_eq!(fields["pr_head_sha"], "deadbeef");
        assert_eq!(fields["pr_meta"]["title"], "x");
        assert_eq!(fields["artifact_hint_kb"], "platform");
        assert_eq!(fields["artifact_hint_id"], "doc123");
        assert_eq!(fields["has_report"], true);
        assert_eq!(fields["report_risk_score"], 0.42);
    }

    #[test]
    fn pr_binding_and_report_fields_degrade_honestly_when_unbound_and_unreported() {
        let binding = ReviewPrBinding::default();
        let report = ReviewReport::default();
        let fields = pr_binding_and_report_fields(&binding, &report);
        assert!(fields["pr_number"].is_null());
        assert!(fields["pr_meta"].is_null());
        assert_eq!(fields["has_report"], false);
        assert!(fields["report_risk_score"].is_null());
    }

    #[test]
    fn merge_pr_binding_and_report_fields_extends_an_existing_object_in_place() {
        let mut row = serde_json::json!({ "id": 1, "repo": "r" });
        let binding = ReviewPrBinding {
            pr_number: Some(9),
            ..ReviewPrBinding::default()
        };
        let report = ReviewReport::default();
        merge_pr_binding_and_report_fields(&mut row, &binding, &report);
        // Existing keys survive untouched; new keys are additive.
        assert_eq!(row["id"], 1);
        assert_eq!(row["repo"], "r");
        assert_eq!(row["pr_number"], 9);
        assert_eq!(row["has_report"], false);
    }

    /// D12 — a BOUND store's api slot reports a gh failure in the fetch
    /// ladder's own vocabulary (the `FailureClass` slug) and names the
    /// account it could not produce, instead of falling through to "no
    /// credentials" with nothing on the envelope.
    #[test]
    fn a_bound_gh_failure_warns_with_the_failure_class_and_the_account() {
        use crate::review_store::CredError;
        let w = bound_gh_warning(
            &CredError::GhNotLoggedIn {
                host: "github.com".into(),
            },
            Some("alice"),
            "github.com",
        );
        assert_eq!(w.code, "credential-unavailable");
        assert!(w.message.contains("\"alice\""), "{}", w.message);
        assert!(w.message.contains("github.com"), "{}", w.message);
        assert!(
            w.message.contains("NOT read as another account"),
            "{}",
            w.message
        );
        let m = bound_gh_warning(
            &CredError::AccountMismatch {
                host: "github.com".into(),
                expected: "alice".into(),
                found: "mallory".into(),
            },
            Some("alice"),
            "github.com",
        );
        assert_eq!(m.code, "credential-account-mismatch");
        assert!(m.message.contains("mallory"), "{}", m.message);
    }

    // --- the review list's git reads ----------------------------------------

    /// A repo whose `feature` branch adds, changes, deletes and renames files
    /// and puts a directory where a file was; the store holds one review of
    /// it. The tempdir is dropped with the fixture.
    struct ListFixture {
        tmp: tempfile::TempDir,
        store: Store,
        repo_id: i64,
        review_id: i64,
        base: String,
        tip: String,
    }

    impl ListFixture {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().join("repo");
            std::fs::create_dir_all(dir.join("sub")).unwrap();
            lgit(&dir, &["init", "-q", "-b", "main"]);
            lgit(&dir, &["config", "user.email", "t@e.com"]);
            lgit(&dir, &["config", "user.name", "T"]);
            for f in ["changed.txt", "deleted.txt", "becomes_dir", "sub/in.txt"] {
                std::fs::write(dir.join(f), format!("{f}\n")).unwrap();
            }
            std::fs::write(dir.join("old_name.txt"), "a line to match\n".repeat(20)).unwrap();
            lgit(&dir, &["add", "-A"]);
            lgit(&dir, &["commit", "-q", "-m", "base"]);
            let base = lgit_out(&dir, &["rev-parse", "HEAD"]);
            std::fs::write(dir.join("changed.txt"), "two\n").unwrap();
            std::fs::write(dir.join("sub/in.txt"), "two\n").unwrap();
            std::fs::write(dir.join("added.txt"), "new\n").unwrap();
            std::fs::remove_file(dir.join("deleted.txt")).unwrap();
            std::fs::remove_file(dir.join("becomes_dir")).unwrap();
            std::fs::create_dir(dir.join("becomes_dir")).unwrap();
            std::fs::write(dir.join("becomes_dir/x.txt"), "x\n").unwrap();
            std::fs::rename(dir.join("old_name.txt"), dir.join("new_name.txt")).unwrap();
            lgit(&dir, &["add", "-A"]);
            lgit(&dir, &["commit", "-q", "-m", "tip"]);
            let tip = lgit_out(&dir, &["rev-parse", "HEAD"]);

            let store = Store::open(&tmp.path().join("i.db")).unwrap();
            let repo_id = store.upsert_repo("r", dir.to_str().unwrap()).unwrap();
            let review_id = store
                .create_review("r", Some("t"), "main", "feature", None, 1)
                .unwrap();
            store.insert_patchset(review_id, 1, &tip, &base, 1).unwrap();
            Self {
                tmp,
                store,
                repo_id,
                review_id,
                base,
                tip,
            }
        }

        fn repo(&self) -> PathBuf {
            self.tmp.path().join("repo")
        }

        fn ctx(&self) -> GitCtx {
            GitCtx::work_tree_only(WorkTreeRoot::user_clone(self.repo()))
        }

        fn row_in(&self, ctx: &GitCtx) -> serde_json::Value {
            let rows = self.store.list_reviews("r", None).unwrap();
            compose_review_list_rows(&self.store, ctx, self.repo_id, rows)
                .unwrap()
                .remove(0)
        }

        fn row(&self) -> serde_json::Value {
            self.row_in(&self.ctx())
        }

        fn hide_repo(&self) {
            std::fs::rename(self.repo(), self.tmp.path().join("away")).unwrap();
        }

        fn restore_repo(&self) {
            std::fs::rename(self.tmp.path().join("away"), self.repo()).unwrap();
        }
    }

    /// The list reads a diff once per daemon, not once per request: with the
    /// repository gone, the second answer is still the first one.
    #[test]
    fn a_listed_diff_is_not_read_from_git_again() {
        let fx = ListFixture::new();
        let first = fx.row();
        assert_eq!(first["files_count"], 7, "{first}");
        fx.hide_repo();
        assert_eq!(fx.row(), first);
    }

    /// A failed read answers an empty diff for that one request; the next
    /// request asks git again.
    #[test]
    fn a_failed_diff_is_not_remembered() {
        let fx = ListFixture::new();
        fx.hide_repo();
        assert_eq!(fx.row()["files_count"], 0);
        fx.restore_repo();
        assert_eq!(fx.row()["files_count"], 7);
    }

    #[test]
    fn a_new_patchset_changes_the_listed_row_at_once() {
        let fx = ListFixture::new();
        assert_eq!(fx.row()["files_count"], 7);
        let dir = fx.repo();
        std::fs::write(dir.join("later.txt"), "later\n").unwrap();
        lgit(&dir, &["add", "-A"]);
        lgit(&dir, &["commit", "-q", "-m", "ps2"]);
        let tip = lgit_out(&dir, &["rev-parse", "HEAD"]);
        fx.store
            .insert_patchset(fx.review_id, 2, &tip, &fx.base, 2)
            .unwrap();
        let row = fx.row();
        assert_eq!(
            (&row["latest_ps"], &row["files_count"]),
            (&2.into(), &8.into())
        );
    }

    #[test]
    fn changed_paths_are_the_paths_of_files_changed() {
        let fx = ListFixture::new();
        let full: Vec<String> = files_changed(&fx.ctx(), &fx.base, &fx.tip)
            .unwrap()
            .into_iter()
            .map(|f| f.path)
            .collect();
        assert!(full.contains(&"new_name.txt".to_string()), "{full:?}");
        assert!(!full.contains(&"old_name.txt".to_string()), "{full:?}");
        assert_eq!(*changed_paths(&fx.ctx(), &fx.base, &fx.tip).unwrap(), full);
        assert!(changed_paths(&fx.ctx(), "main", &fx.tip).is_err());
    }

    /// A configured entry may be a subdirectory of its repository, and git can
    /// answer it differently (here `diff.relative`). Neither entry may be
    /// served the other's answer, whichever was read first.
    #[test]
    fn a_subdirectory_entry_and_its_root_do_not_share_an_answer() {
        for sub_first in [false, true] {
            let fx = ListFixture::new();
            lgit(&fx.repo(), &["config", "diff.relative", "true"]);
            let sub = GitCtx::work_tree_only(WorkTreeRoot::user_clone(fx.repo().join("sub")));
            if sub_first {
                fx.row_in(&sub);
            }
            for _ in 0..2 {
                assert_eq!(fx.row()["files_count"], 7, "sub_first={sub_first}");
                assert_eq!(fx.row_in(&sub)["files_count"], 1, "sub_first={sub_first}");
            }
        }
    }

    /// The marks that count: the tip's blob, and the empty sha of a deleted
    /// file. The ones that don't: an old blob, a path outside the diff.
    #[test]
    fn listed_viewed_count_follows_the_tip_blob() {
        let fx = ListFixture::new();
        let blob = lgit_out(&fx.repo(), &["rev-parse", "HEAD:changed.txt"]);
        for (path, sha) in [
            ("changed.txt", blob.as_str()),
            ("deleted.txt", ""),
            ("added.txt", blob.as_str()),
            ("not_in_the_diff.txt", ""),
        ] {
            fx.store.upsert_viewed(fx.review_id, path, sha, 1).unwrap();
        }
        assert_eq!(fx.row()["viewed_count"], 2);
        assert_eq!(fx.row()["viewed_count"], 2);
    }

    #[test]
    fn a_blob_is_read_only_for_a_marked_path_of_the_diff() {
        let paths: Vec<String> = (0..500).map(|i| format!("f{i}")).collect();
        let mark = |path: &str| ReviewViewedRow {
            review_id: 1,
            path: path.to_string(),
            blob_sha: "b".into(),
            viewed_at: 1,
        };
        let mut asked = Vec::new();
        let n = count_viewed(&paths, &[mark("f7"), mark("elsewhere")], |p| {
            asked.push(p.to_string());
            "b".into()
        });
        assert_eq!((n, asked), (1, vec!["f7".to_string()]));
    }

    #[test]
    fn the_paths_memo_is_bounded_in_bytes_and_holds_a_long_list() {
        let key = |i: usize| (PathBuf::from("/r"), format!("{i:040x}"), "t".repeat(40));
        let mut memo = PathsMemo::default();
        // A list far longer than a small entry cap would hold stays whole.
        for i in 0..2_000 {
            memo.put(key(i), Arc::new(vec![format!("dir/file{i}.txt"); 12]));
        }
        assert_eq!(memo.map.len(), 2_000);
        // The same key again neither replaces nor counts twice.
        let bytes = memo.bytes;
        memo.put(key(0), Arc::new(vec!["other".into()]));
        assert_eq!((memo.map.len(), memo.bytes), (2_000, bytes));
        // One giant diff is not remembered and evicts nothing.
        let long = "p".repeat(1024);
        memo.put(key(9_000), Arc::new(vec![long.clone(); 3 * 1024]));
        assert_eq!(memo.map.len(), 2_000);
        // Past the total the memo starts over, never above its bound.
        for i in 10_000..10_040 {
            memo.put(key(i), Arc::new(vec![long.clone(); 1024]));
            assert!(memo.bytes <= PATHS_MEMO_MAX_BYTES);
        }
        assert!(memo.map.len() < 2_000);
        assert!(memo.map.contains_key(&key(10_039)));
    }
}
