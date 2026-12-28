//! CT-E7 — review distill: `GET /api/reviews/{id}/distill`.
//!
//! One deterministic JSON dump of a completed review's full LOCAL record
//! — review meta, every patchset, files touched at the latest patchset,
//! the verdict (with `verdict_ps` + staleness), every comment thread
//! (open and resolved, re-resolved against the latest patchset via the
//! same carry-forward ladder [`crate::review_comments`] uses), every
//! finding with its rationale, its human disposition and the revision that
//! was current at the ruling ([`compose_findings`]), and every stored suggestion (with its
//! applied-audit trail). Composed STRICTLY
//! from existing local tables/refs — no new storage, no kb call. A
//! review evaporates at GC leaving only commits (see `crate::reviews`'s
//! module doc); this route is how an agent can capture its record BEFORE
//! that happens.
//!
//! # Pure read, deterministic
//!
//! Every input is either immutable (patchset shas/refs, comment anchors)
//! or read fresh at request time (verdict row, suggestion rows, the
//! working blob at each patchset's pinned sha). Re-distilling the same
//! review at the same patchset state yields a byte-identical document
//! apart from `generated_at`.
//!
//! # The kb hand-off is an AGENT-layer decision, never this daemon's
//!
//! kb-code exports data; whether a completed review becomes a kb note or
//! memory is judged by the calling agent, which runs `kb-code review
//! distill <id> --json` and, if it decides the review is worth keeping,
//! authors the artifact itself (`kb notes new` / `kb remember`) citing
//! this review's id + head sha. This route (and its CLI wrapper) never
//! calls kb and never writes anything — ONE call direction stays
//! kb-code→kb, and this route doesn't even use that lane.

use crate::git::roots::GitCtx;
use crate::review_comments::build_comment_groups;
use crate::reviews::{
    changed_path_set_from, files_changed, require_review, resolve_ps, verdict_block,
};
use crate::routes::ApiError;
use crate::state::SharedState;
use crate::store::{ReviewFindingRow, ReviewPatchsetRow, ReviewRow};
use axum::extract::{Path as AxumPath, State};
use axum::http::{header, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

pub const SCHEMA: &str = "review-distill/1";

/// Most findings one document carries. What does not fit is counted in
/// `findings_omitted`, never dropped in silence.
pub const MAX_FINDINGS: usize = 200;

/// Most characters of one finding's rationale. A cut one says so in
/// `rationale_truncated`; `GET /reviews/{id}/findings` has the full text.
pub const MAX_RATIONALE_CHARS: usize = 4000;

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// `GET /api/reviews/{id}/distill` — same gate as the rest of the review
/// READ surface (ordinary `auth_bearer`; loopback bypasses per #4). 404 on
/// an unknown id (`require_review`); 404 "review has no patchsets" on a
/// GC'd-to-zero / never-captured review (the same honest-error convention
/// `resolve_ps`/`review_annotations` already use) — distill has nothing
/// to compose without at least one patchset.
pub async fn review_distill_route(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let (review, repo, _repo_id) = require_review(&state, id).await?;
    let root = GitCtx::resolve_entry(&state.store, repo).await;

    // `repo`'s borrow of `state` ends at the clone above, so `state`
    // itself (an `Arc`) can move into the closure — no extra clone.
    // 2026-08-31 incident (store/mod.rs module doc): `resolve_ps` folded into
    // this EXISTING spawn_blocking (already the sanctioned off-worker
    // path per store/mod.rs's doc) rather than a second `run_blocking` trip —
    // it's a plain `&Store` call, safe on the blocking pool either way.
    let out = crate::exec::spawn_blocking(move || {
        let latest_ps = resolve_ps(&state.store, id, None)?;
        compose_distill(&state, &review, &root, &latest_ps)
    })
    .await
    .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;

    Ok(([(header::CACHE_CONTROL, "no-store")], Json(out)))
}

fn compose_distill(
    state: &SharedState,
    review: &ReviewRow,
    repo_root: &GitCtx,
    latest_ps: &ReviewPatchsetRow,
) -> Result<serde_json::Value, ApiError> {
    let patchset_rows = state.store.list_patchsets(review.id)?;
    let patchsets: Vec<serde_json::Value> = patchset_rows
        .iter()
        .map(|ps| {
            serde_json::json!({
                "ps_number": ps.ps_number,
                "tip_sha": ps.tip_sha,
                "base_sha": ps.base_sha,
                "captured_at": ps.captured_at,
            })
        })
        .collect();

    let files = files_changed(repo_root, &latest_ps.base_sha, &latest_ps.tip_sha)?;
    let files_out: Vec<serde_json::Value> = files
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

    let (verdict, verdict_stale) = verdict_block(review, Some(latest_ps.ps_number));

    // Every thread, open AND resolved — a distilled snapshot, not a live
    // triage queue — re-resolved against the latest patchset.
    let rows = state.store.list_review_annotations(review.id, true)?;
    let parent_meta: Vec<(String, String)> = rows
        .iter()
        .filter(|r| r.parent_id.is_none())
        .map(|r| (r.id.clone(), r.path.clone()))
        .collect();
    let thread_count = parent_meta.len();
    let unresolved_count = rows
        .iter()
        .filter(|r| r.parent_id.is_none() && !r.resolved)
        .count();

    // The patchset each finding's anchor is bound to NOW, read before `rows`
    // moves into the comment groups.
    let anchored_ps: HashMap<String, i64> = rows
        .iter()
        .filter_map(|r| r.ps_number.map(|ps| (r.id.clone(), ps)))
        .collect();

    // V80-M0 — reuse the `files` this fn already fetched above (for
    // `files_out`) rather than a second `git diff` shell-out for the SAME
    // patchset.
    let changed_paths = changed_path_set_from(&files);
    let comments = build_comment_groups(
        &state.store,
        repo_root,
        latest_ps,
        rows,
        &{
            // V76-B3 (kbc-prose/1) — the refs ctx every comment body resolves
            // against: this review's repo + slug space.
            let repo_id = state
                .store
                .repo_id(&review.repo)?
                .ok_or_else(|| ApiError::not_found(format!("no such repo: {:?}", review.repo)))?;
            crate::prose_refs::RefCtx {
                repo_id,
                review_id: Some(review.id),
                ps_number: Some(latest_ps.ps_number),
            }
        },
        Some(&changed_paths),
    )?;

    // Superseded rows are read too: a finding the human disputed and the
    // agent then left out of its re-import keeps the human's reason.
    let (finding_rows, findings_omitted) = order_and_bound(
        state.store.list_review_findings(review.id, None, true)?,
        MAX_FINDINGS,
    );
    let findings = compose_findings(&finding_rows, &patchset_rows, &anchored_ps, &comments);

    // Flat suggestion list with the FULL applied-audit trail
    // (`applied_head_sha`) — the per-comment `suggestion` block above is
    // the read-only wire shape `/comments` already commits to and does
    // not carry it; this is the one place that does.
    let mut suggestions = Vec::with_capacity(parent_meta.len());
    for (annotation_id, path) in &parent_meta {
        if let Some(s) = state.store.get_annotation_suggestion(annotation_id)? {
            suggestions.push(serde_json::json!({
                "annotation_id": annotation_id,
                "path": path,
                "digest": s.digest(),
                "replacement": s.replacement,
                "original": s.original,
                "applied": s.applied,
                "applied_at": s.applied_at,
                "applied_head_sha": s.applied_head_sha,
            }));
        }
    }
    let suggestions_applied_count = suggestions
        .iter()
        .filter(|s| s["applied"].as_bool().unwrap_or(false))
        .count();

    Ok(serde_json::json!({
        "schema": SCHEMA,
        "review": {
            "id": review.id,
            "repo": review.repo,
            "title": review.title,
            "base_ref": review.base_ref,
            "head_ref": review.head_ref,
            "session_id": review.session_id,
            "state": review.state,
            "created_at": review.created_at,
            "updated_at": review.updated_at,
        },
        "patchsets": patchsets,
        "latest_ps": latest_ps.ps_number,
        "revision": {
            "ps": latest_ps.ps_number,
            "head_sha": latest_ps.tip_sha,
            "base_sha": latest_ps.base_sha,
        },
        "files": files_out,
        "verdict": verdict,
        "verdict_stale": verdict_stale,
        "comments": comments,
        "thread_count": thread_count,
        "unresolved_count": unresolved_count,
        "findings": findings,
        "findings_total": finding_rows.len() + findings_omitted,
        "findings_omitted": findings_omitted,
        "suggestions": suggestions,
        "suggestions_applied_count": suggestions_applied_count,
        "generated_at": now_unix(),
    }))
}

/// The findings in the order the document carries them, cut at `cap`, and
/// how many the cut left out. Findings a human has ruled on come first, then
/// live before superseded, then blockers first; the store's own order
/// (created, id) breaks ties. A cut therefore drops undecided notes before
/// it drops a human's reason. Pure.
fn order_and_bound(mut rows: Vec<ReviewFindingRow>, cap: usize) -> (Vec<ReviewFindingRow>, usize) {
    rows.sort_by_key(|f| {
        (
            f.disposition.is_none(),
            f.superseded,
            crate::tree::project::severity_rank(&f.severity),
        )
    });
    let omitted = rows.len().saturating_sub(cap);
    rows.truncate(cap);
    (rows, omitted)
}

/// One object per finding. `location` is the claim as it was stored,
/// `resolution` is where that anchor sits at the latest patchset: the SAME
/// value the finding's own thread carries in `comments`, so the two can
/// never disagree (`null` when the thread is missing). The rationale is
/// carried here because the thread does not have it: a finding's annotation
/// holds only the title.
///
/// `anchored_on` is the patchset the anchor is bound to now. It is NOT where
/// the finding was first raised: a re-import that moves the location, or a
/// re-anchor by hand, rebinds it. `disposition.decided_on` is the newest
/// patchset that existed when the human ruled (see [`patchset_at`]).
///
/// `changed_after_disposition`: an import wrote the finding again after the
/// ruling (new text, severity or location, or back after it was dropped).
/// An import keeps the disposition, so the human may not have seen the claim
/// as it reads now. Times are whole seconds; a tie counts as changed.
fn compose_findings(
    rows: &[ReviewFindingRow],
    patchsets: &[ReviewPatchsetRow],
    anchored_ps: &HashMap<String, i64>,
    comments: &[serde_json::Value],
) -> Vec<serde_json::Value> {
    let head_of: HashMap<i64, &str> = patchsets
        .iter()
        .map(|ps| (ps.ps_number, ps.tip_sha.as_str()))
        .collect();
    let resolution_of: HashMap<&str, &serde_json::Value> = comments
        .iter()
        .filter_map(|g| g["comments"].as_array())
        .flatten()
        .filter_map(|c| c["id"].as_str().map(|id| (id, &c["resolution"])))
        .collect();
    rows.iter()
        .map(|f| {
            let lines: Option<serde_json::Value> = f
                .location_lines
                .as_deref()
                .and_then(|s| serde_json::from_str(s).ok());
            let disposition = f.disposition.as_deref().map(|state| {
                serde_json::json!({
                    "state": state,
                    "note": f.disposition_note,
                    "by": f.disposition_by,
                    "at": f.disposition_at,
                    "decided_on": f
                        .disposition_at
                        .and_then(|at| patchset_at(patchsets, at))
                        .map(|ps| serde_json::json!({
                            "ps": ps.ps_number,
                            "head_sha": ps.tip_sha,
                        })),
                })
            });
            let anchored_on = anchored_ps
                .get(&f.annotation_id)
                .map(|ps| serde_json::json!({ "ps": ps, "head_sha": head_of.get(ps) }));
            let (rationale, rationale_truncated) = bounded_rationale(&f.rationale);
            serde_json::json!({
                "slug": f.slug,
                "severity": f.severity,
                "category": f.category,
                "title": f.title,
                "rationale": rationale,
                "rationale_truncated": rationale_truncated,
                "location": {
                    "kind": f.location_kind,
                    "path": f.location_path,
                    "lines": lines,
                    "removed": f.location_removed,
                },
                "resolution": resolution_of.get(f.annotation_id.as_str()),
                "origin": f.origin,
                "disposition": disposition,
                "content_updated_at": f.content_updated_at,
                "changed_after_disposition": changed_after_disposition(f),
                "anchored_on": anchored_on,
                "superseded": f.superseded,
                "superseded_reason": f.superseded_reason,
                "annotation_id": f.annotation_id,
            })
        })
        .collect()
}

/// The newest patchset captured at or before `at`: the one that was current
/// then. `None` when no patchset that old is left. Pure.
fn patchset_at(patchsets: &[ReviewPatchsetRow], at: i64) -> Option<&ReviewPatchsetRow> {
    patchsets
        .iter()
        .filter(|ps| ps.captured_at <= at)
        .max_by_key(|ps| ps.ps_number)
}

/// See `changed_after_disposition` in [`compose_findings`]. Pure.
fn changed_after_disposition(f: &ReviewFindingRow) -> bool {
    match (&f.disposition, f.disposition_at, f.content_updated_at) {
        (Some(_), Some(ruled), Some(written)) => written >= ruled,
        _ => false,
    }
}

/// `text` cut at [`MAX_RATIONALE_CHARS`] characters, and whether it was cut.
fn bounded_rationale(text: &str) -> (&str, bool) {
    match text.char_indices().nth(MAX_RATIONALE_CHARS) {
        Some((end, _)) => (&text[..end], true),
        None => (text, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(
        id: i64,
        severity: &str,
        disposition: Option<&str>,
        superseded: bool,
    ) -> ReviewFindingRow {
        ReviewFindingRow {
            id,
            review_id: 1,
            annotation_id: format!("ann_{id}"),
            slug: format!("f-{id}"),
            severity: severity.to_string(),
            category: "correctness".to_string(),
            location_kind: "single".to_string(),
            location_path: "a.rs".to_string(),
            location_lines: Some("[1]".to_string()),
            location_removed: false,
            title: format!("finding {id}"),
            rationale: "why".to_string(),
            recommendation: None,
            evidence_lang: None,
            evidence_source: None,
            origin: "import".to_string(),
            author: None,
            disposition: disposition.map(str::to_string),
            disposition_note: None,
            disposition_by: None,
            disposition_at: None,
            content_updated_at: None,
            published_state: "unpublished".to_string(),
            published_at: None,
            published_url: None,
            superseded,
            superseded_at: None,
            superseded_reason: None,
            import_batch_id: "batch_1".to_string(),
            created_at: 0,
            updated_at: 0,
            act: "issue".to_string(),
            blocking: false,
            cites_json: None,
            fingerprint: None,
            superseded_by: None,
            reanchor_json: None,
        }
    }

    #[test]
    fn a_cut_drops_undecided_findings_before_a_human_ruling_and_counts_them() {
        let rows = vec![
            row(1, "ok", None, false),
            row(2, "blocker", None, true),
            row(3, "blocker", None, false),
            row(4, "ok", Some("dispute"), true),
            row(5, "concern", Some("waive"), false),
            row(6, "blocker", None, false),
        ];
        let slugs = |rows: &[ReviewFindingRow]| -> Vec<String> {
            rows.iter().map(|f| f.slug.clone()).collect()
        };
        let (all, omitted) = order_and_bound(rows.clone(), 200);
        assert_eq!(slugs(&all), ["f-5", "f-4", "f-3", "f-6", "f-1", "f-2"]);
        assert_eq!(omitted, 0);

        let (kept, omitted) = order_and_bound(rows, 2);
        assert_eq!(slugs(&kept), ["f-5", "f-4"]);
        assert_eq!(omitted, 4);
    }

    #[test]
    fn a_ruling_names_the_patchset_that_was_current_and_flags_a_later_import() {
        let ps = |ps_number: i64, captured_at: i64| ReviewPatchsetRow {
            id: ps_number,
            review_id: 1,
            ps_number,
            tip_sha: format!("head{ps_number}"),
            base_sha: "base".to_string(),
            captured_at,
        };
        let patchsets = [ps(1, 100), ps(2, 200), ps(3, 300)];
        let mut f = row(1, "concern", Some("waive"), false);
        f.disposition_at = Some(250);
        f.content_updated_at = Some(240);
        // A re-import on ps3 rebound the anchor; the ruling was still on ps2.
        let anchored = HashMap::from([(f.annotation_id.clone(), 3)]);
        let one = |f: &ReviewFindingRow| {
            compose_findings(std::slice::from_ref(f), &patchsets, &anchored, &[]).remove(0)
        };
        let out = one(&f);
        assert_eq!(
            out["disposition"]["decided_on"],
            serde_json::json!({ "ps": 2, "head_sha": "head2" })
        );
        assert_eq!(
            out["anchored_on"],
            serde_json::json!({ "ps": 3, "head_sha": "head3" })
        );
        assert_eq!(out["changed_after_disposition"], false);

        f.content_updated_at = Some(310);
        assert_eq!(one(&f)["changed_after_disposition"], true);
        // Older than every patchset that is left: unknown, never a guess.
        f.disposition_at = Some(50);
        assert!(one(&f)["disposition"]["decided_on"].is_null());
        // No ruling, nothing for an import to outdate.
        f.disposition = None;
        assert_eq!(one(&f)["changed_after_disposition"], false);
    }

    #[test]
    fn a_long_rationale_is_cut_between_characters_and_says_so() {
        let fits = "\u{e9}".repeat(MAX_RATIONALE_CHARS);
        assert_eq!(bounded_rationale(&fits), (fits.as_str(), false));
        let long = format!("{fits}x");
        assert_eq!(bounded_rationale(&long), (fits.as_str(), true));
    }
}
