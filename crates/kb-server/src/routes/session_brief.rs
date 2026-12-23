//! BRIEF13 (sessctl U1.3) - `GET /api/sessions/{session_id}/brief?budget=`
//! (`kb-session-brief/1`): a deterministic, budgeted, QUOTE-ONLY machine
//! summary of one session, assembled from the card's existing lane readers
//! plus the interpreted transcript (`session-view/1`), newest-capture
//! scoped and chain-aware.
//!
//! Same class as the card: derived per request, SURFACED, NEVER SCORED,
//! persisted nowhere, read by no ranking module. No in-daemon LLM and no
//! composed prose: every string on the wire is a stored value (possibly
//! char-truncated) or a fixed label from `kb_core::sessions::session_brief`.
//! The budgeter and the text renderer live there; this file only gathers.
//!
//! Off loopback every quoted string passes the secrets-only scrub, exactly
//! as `/view` forces `scrub.secrets`. A lane that fails degrades alone
//! (`available:false` + a reason, never a 500).

use crate::middleware::{error_to_problem_json, Identity};
use crate::routes::session_card::{
    commits_lane, decisions_lane, files_lane, live_lane, live_only_card, outcome_lane, summary_lane,
};
use crate::routes::sessions::{find_session, locate_capture, session_chain_parts, SessionOut};
use crate::state::KbHandles;
use axum::{
    extract::{ConnectInfo, Extension, Path, Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use kb_core::session_scrub::{scrub_transcript, ScrubOptions};
use kb_core::sessions::card::CAPTURE_PENDING_REASON;
use kb_core::sessions::checks::Outcome;
use kb_core::sessions::session_brief::*;
use kb_core::sessions::view::{
    conversation, session_view, ConvOpts, SessionView, TailBlocks, ViewOptions,
};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::sync::Arc;

/// Files / commits / decisions / checks kept before the budgeter runs.
const PRE_FIT_CAP: usize = 200;
/// Ambiguous-prefix candidates listed.
const CANDIDATE_CAP: usize = 10;
/// Shortest id prefix resolved server-side.
const PREFIX_MIN_CHARS: usize = 6;

#[derive(Debug, Deserialize, Default)]
pub struct BriefQuery {
    /// Kept a string so garbage means "default", never a 400.
    budget: Option<String>,
}

/// The off-loopback quote filter: the secrets-only scrub, then control-char
/// strip and a char cap. Loopback is unscrubbed.
struct Quoter {
    scrub: bool,
}

impl Quoter {
    fn q(&self, s: &str, cap: usize) -> String {
        if self.scrub {
            let (t, _) = scrub_transcript(s, &ScrubOptions::secrets_only());
            clean(&t, cap)
        } else {
            clean(s, cap)
        }
    }
    fn opt(&self, s: &Option<String>, cap: usize) -> Option<String> {
        s.as_deref()
            .map(|v| self.q(v, cap))
            .filter(|v| !v.is_empty())
    }
}

/// `[0-9a-zA-Z-]`, at least `PREFIX_MIN_CHARS` long.
fn prefix_ok(s: &str) -> bool {
    s.len() >= PREFIX_MIN_CHARS && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

#[derive(Debug, Serialize)]
struct Candidate {
    session_id: String,
    kb: String,
    harness: String,
    title: Option<String>,
}

#[derive(Debug, Serialize)]
struct AmbiguousProblem {
    r#type: &'static str,
    title: &'static str,
    status: u16,
    detail: String,
    candidates: Vec<Candidate>,
}

/// The 409 detail. `capped` = some kb returned its whole `CANDIDATE_CAP + 1`
/// window, so `total` is a lower bound, not a count.
fn ambiguous_detail(prefix: &str, total: usize, capped: bool) -> String {
    if capped {
        format!("session id prefix {prefix:?} matches at least {total} sessions")
    } else {
        format!("session id prefix {prefix:?} matches {total} sessions")
    }
}

fn ambiguous_response(
    prefix: &str,
    total: usize,
    capped: bool,
    candidates: Vec<Candidate>,
) -> Response {
    let body = AmbiguousProblem {
        r#type: "urn:kb:errors:ambiguous-session",
        title: "Conflict",
        status: 409,
        detail: ambiguous_detail(prefix, total, capped),
        candidates,
    };
    let mut resp = (StatusCode::CONFLICT, Json(body)).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    resp
}

enum Prefix {
    One(String),
    Many(Vec<Candidate>, usize, bool),
    None,
}

/// Newest-capture ids starting with `prefix` across every kb (a BINARY range
/// scan per kb), deduplicated by id (first kb wins), sorted by id.
async fn resolve_prefix(state: &Arc<KbHandles>, prefix: &str, q: &Quoter) -> Prefix {
    type Rows = Vec<(String, String, Option<String>)>;
    let mut futs: Vec<super::CorpusFut<'_, (String, Rows)>> = Vec::new();
    for (kb_name, ctx) in state.kbs.iter() {
        futs.push(Box::pin(async move {
            let rows = match ctx
                .storage
                .sessions_ids_with_prefix(prefix.to_string(), CANDIDATE_CAP as u32 + 1)
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!(kb = %kb_name, error = %e, "sessions_ids_with_prefix failed");
                    Vec::new()
                }
            };
            (kb_name.as_str().to_string(), rows)
        }));
    }
    let mut seen = std::collections::HashSet::new();
    let mut all: Vec<Candidate> = Vec::new();
    let mut capped = false;
    for (kb, rows) in super::buffered_join(futs, state.fanout_cap).await {
        capped |= rows.len() > CANDIDATE_CAP;
        for (session_id, harness, title) in rows {
            if seen.insert(session_id.clone()) {
                all.push(Candidate {
                    session_id,
                    kb: kb.clone(),
                    harness,
                    title: q.opt(&title, CAP_NAME),
                });
            }
        }
    }
    all.sort_by(|a, b| a.session_id.cmp(&b.session_id));
    match all.len() {
        0 => Prefix::None,
        1 => Prefix::One(all.remove(0).session_id),
        n => {
            all.truncate(CANDIDATE_CAP);
            Prefix::Many(all, n, capped)
        }
    }
}

/// The interpreted transcript of a session as `/view` builds it: the whole
/// chain for a segmented session, scrub FIRST then interpret, sharing the
/// view cache under the same posture tag (`s` = secrets).
async fn load_view(
    state: &Arc<KbHandles>,
    session_id: &str,
    parts: &[kb_core::storage::sqlite::SegmentPart],
    secrets: bool,
) -> Result<Arc<SessionView>, &'static str> {
    let Some((kb, artifact_id, abs, mtime_unix)) = locate_capture(state, session_id).await else {
        return Err(REASON_TRANSCRIPT_UNREADABLE);
    };
    let scrub = ScrubOptions {
        secrets,
        ..ScrubOptions::default()
    };
    let tag = if secrets { "s" } else { "" };
    if let Some(m) = super::sessions_chain_view::members(state, parts).await {
        if let Some(c) = super::sessions_chain_view::chain_view(state, &m, scrub, tag).await {
            return Ok(c.view);
        }
    }
    if let Some(hit) = state.view_cache.get(&kb, &artifact_id, mtime_unix, tag) {
        return Ok(hit);
    }
    let read = tokio::task::spawn_blocking(move || std::fs::read_to_string(&abs)).await;
    let Ok(Ok(html)) = read else {
        return Err(REASON_TRANSCRIPT_UNREADABLE);
    };
    let Some(jsonl) = kb_core::sessions::recover_jsonl_from_capture(&html) else {
        return Err(REASON_TRANSCRIPT_UNREADABLE);
    };
    let built = tokio::task::spawn_blocking(move || {
        let text = if scrub.any() {
            scrub_transcript(&jsonl, &scrub).0
        } else {
            jsonl
        };
        let tail = TailBlocks::from_html(&html);
        session_view(&text, &tail, &ViewOptions::default())
    })
    .await;
    let Ok(view) = built else {
        return Err(REASON_TRANSCRIPT_UNREADABLE);
    };
    let view = Arc::new(view);
    state
        .view_cache
        .put(&kb, &artifact_id, mtime_unix, tag, view.clone());
    Ok(view)
}

/// Pending asks of the conversation projection. `conversation()` marks an ask
/// pending only on the LAST row (a trailing `AskUserQuestion` / `ExitPlanMode`
/// call still without a result), so the one-row tail window is the whole
/// answer for any session length; the row's turn id is quoted with each ask.
fn pending_asks(view: &SessionView, q: &Quoter) -> Vec<BriefAsk> {
    let tail = conversation(
        view,
        &ConvOpts {
            from: None,
            limit: 1,
            capture_gen: String::new(),
            client_gen: None,
            find: None,
        },
    );
    let mut out = Vec::new();
    for r in &tail.rows {
        for a in r.asks.iter().filter(|a| a.pending) {
            out.push(BriefAsk {
                kind: q.q(&a.kind, CAP_ID),
                q: q.q(&a.q, CAP_PROMPT),
                options: a.options.iter().map(|o| q.q(o, CAP_OPTION)).collect(),
                turn_id: q.q(&r.id, CAP_ID),
            });
        }
    }
    out
}

fn action_bucket(action: &str) -> u8 {
    match action {
        "write" => 2,
        "edit" => 1,
        _ => 0,
    }
}

fn check_of(label: &str, outcome: Outcome, q: &Quoter) -> BriefCheck {
    BriefCheck {
        label: q.q(label, CAP_LABEL),
        outcome,
    }
}

type FileRow = kb_core::storage::sqlite::SessionFileRow;
type CommitRow = kb_core::storage::sqlite::SessionCommitRow;

/// The stored per-session readers, folded over the whole chain of a
/// segmented session (every part's rows, deduplicated, so a part boundary
/// never double counts). Each family fails alone: `Err` carries the card
/// lane's own reason.
struct Stored {
    files: Result<Vec<FileRow>, String>,
    commits: Result<Vec<CommitRow>, String>,
    decisions: Result<(Vec<kb_core::sessions::card::DecisionItem>, u32), String>,
}

async fn stored_lanes(state: &Arc<KbHandles>, session: &SessionOut, ids: &[String]) -> Stored {
    let mut files: Vec<FileRow> = Vec::new();
    let mut files_err: Option<String> = None;
    let mut commits: Vec<CommitRow> = Vec::new();
    let mut commits_err: Option<String> = None;
    let mut decisions: Vec<kb_core::sessions::card::DecisionItem> = Vec::new();
    let mut decisions_total = 0u32;
    let mut decisions_err: Option<String> = None;
    for id in ids {
        let (fl, fr, fok) = files_lane(state, session, id).await;
        if fok {
            for r in fr {
                if !files
                    .iter()
                    .any(|x| x.path == r.path && x.action == r.action)
                {
                    files.push(r);
                }
            }
        } else if files_err.is_none() {
            files_err = Some(fl.reason.unwrap_or_else(|| "files unreadable".into()));
        }
        let (cl, cr, cok) = commits_lane(state, session, id).await;
        if cok {
            for r in cr {
                let dup =
                    r.sha.is_some() && commits.iter().any(|x| x.kind == r.kind && x.sha == r.sha);
                if !dup {
                    commits.push(r);
                }
            }
        } else if commits_err.is_none() {
            commits_err = Some(cl.reason.unwrap_or_else(|| "commits unreadable".into()));
        }
        let dl = decisions_lane(state, session, id).await;
        if dl.available {
            decisions.extend(dl.decisions);
            decisions_total += dl.total;
        } else if decisions_err.is_none() {
            decisions_err = Some(dl.reason.unwrap_or_else(|| "decisions unreadable".into()));
        }
    }
    Stored {
        files: files_err.map_or(Ok(files), Err),
        commits: commits_err.map_or(Ok(commits), Err),
        decisions: decisions_err.map_or(Ok((decisions, decisions_total)), Err),
    }
}

/// The full-fidelity brief of a capture-backed session (before the budget).
async fn build_capture_brief(
    state: &Arc<KbHandles>,
    session: &SessionOut,
    budget: usize,
    q: &Quoter,
) -> SessionBrief {
    let sid = session.session_id.clone();
    let parts = session_chain_parts(state, &sid).await;
    let ids: Vec<String> = if parts.len() >= 2 {
        parts.iter().map(|p| p.session_id.clone()).collect()
    } else {
        vec![sid.clone()]
    };
    let (summary, stored, view) = tokio::join!(
        summary_lane(state, session, &sid, &parts),
        stored_lanes(state, session, &ids),
        load_view(state, &sid, &parts, q.scrub),
    );
    // A chain's evidence (verdict, checks) is the TAIL part's: the last
    // slice holds the most recent edits and the checks that followed them.
    let tail_session = match ids.last() {
        Some(last) if ids.len() >= 2 && *last != sid => find_session(state, last).await,
        _ => None,
    };
    let no_files: Vec<FileRow> = Vec::new();
    let no_commits: Vec<CommitRow> = Vec::new();
    let outcome = outcome_lane(
        tail_session.as_ref().unwrap_or(session),
        stored.files.as_ref().unwrap_or(&no_files),
        stored.commits.as_ref().unwrap_or(&no_commits),
        stored.files.is_ok(),
        stored.commits.is_ok(),
        state.fanout_cap,
    )
    .await;
    let live = live_lane(state, &sid);

    let mut b = SessionBrief::shell(&sid, budget);
    b.kb = session.kb.clone();
    b.artifact_id = session.artifact_id.clone();
    b.scrubbed = q.scrub;
    b.header = BriefHeader {
        title: q.opt(&session.title, CAP_NAME),
        display_name: q.q(&session.display_name, CAP_NAME),
        harness: session.harness.clone(),
        project_slug: q.opt(&session.project_slug, CAP_NAME),
        started_at: session.started_at,
        ended_at: session.ended_at,
    };
    b.pointers = pointers_for(&sid, &session.resume);
    b.live = live;

    // did ---------------------------------------------------------------
    let (opening, user_turns) = match &view {
        Ok(v) => (
            v.header.opening.as_ref().and_then(|a| {
                let t = q.q(&a.text, CAP_OPENING);
                (!t.is_empty()).then(|| Quote {
                    text: t,
                    turn_id: q.opt(&a.turn_id, CAP_ID),
                })
            }),
            v.header.turns_human,
        ),
        Err(_) => (
            q.opt(&session.first_user_prompt, CAP_OPENING)
                .map(|t| Quote {
                    text: t,
                    turn_id: None,
                }),
            session.user_turns,
        ),
    };
    let mut did = DidLane {
        available: true,
        opening,
        user_turns,
        ..Default::default()
    };
    match &stored.files {
        Ok(rows) => {
            let mut sorted: Vec<&FileRow> = rows.iter().collect();
            sorted.sort_by(|a, c| {
                action_bucket(&c.action)
                    .cmp(&action_bucket(&a.action))
                    .then_with(|| a.path.cmp(&c.path))
            });
            for r in &sorted {
                match action_bucket(&r.action) {
                    2 => did.files_wrote += 1,
                    1 => did.files_edited += 1,
                    _ => did.files_read += 1,
                }
            }
            did.files_total = sorted.len() as u32;
            did.files = sorted
                .into_iter()
                .take(PRE_FIT_CAP)
                .map(|r| BriefFile {
                    path: q.q(&r.path, CAP_PATH),
                    action: r.action.clone(),
                })
                .collect();
        }
        Err(reason) => did.files_reason = Some(reason.clone()),
    }
    match &stored.commits {
        Ok(rows) => {
            did.commits_total = rows.len() as u32;
            did.commits = rows
                .iter()
                .take(PRE_FIT_CAP)
                .map(|c| BriefCommit {
                    kind: q.q(&c.kind, CAP_ID),
                    sha: q.opt(&c.sha, CAP_ID),
                    subject: q.opt(&c.subject, CAP_SUBJECT),
                    resolved: c.resolved,
                })
                .collect();
        }
        Err(reason) => did.commits_reason = Some(reason.clone()),
    }
    if outcome.available {
        did.verdict = Some(outcome.verdict);
        did.checks = outcome
            .checks
            .iter()
            .take(PRE_FIT_CAP)
            .map(|c| check_of(&c.label, c.outcome, q))
            .collect();
        did.checks_total = outcome.checks.len() as u32;
    }
    b.did = did;

    // decided -----------------------------------------------------------
    b.decided = match &stored.decisions {
        Ok((items, total)) => DecidedLane {
            available: true,
            reason: None,
            items: items
                .iter()
                .take(PRE_FIT_CAP)
                .map(|d| BriefDecision {
                    kind: q.q(&d.kind, CAP_ID),
                    prompt: q.q(&d.prompt, CAP_PROMPT),
                    answer: q.opt(&d.answer, CAP_ANSWER),
                })
                .collect(),
            total: *total,
            truncated: false,
        },
        Err(reason) => DecidedLane::unavailable(reason.clone()),
    };

    // open --------------------------------------------------------------
    let mut open = OpenLane {
        available: true,
        ..Default::default()
    };
    match &view {
        Ok(v) => {
            let asks = pending_asks(v, q);
            open.pending_asks_total = asks.len() as u32;
            open.pending_asks = asks;
        }
        Err(reason) => open.asks_reason = Some((*reason).to_string()),
    }
    open.not_committed = outcome.not_committed.as_ref().map(|n| BriefNotCommitted {
        files: n
            .files
            .iter()
            .take(PRE_FIT_CAP)
            .map(|f| q.q(f, CAP_PATH))
            .collect(),
        total: n.files.len() as u32,
        truncated: false,
        caption: q.opt(&n.caption, CAP_PROMPT),
    });
    let failing: Vec<BriefCheck> = outcome
        .checks
        .iter()
        .filter(|c| c.outcome == Outcome::Fail)
        .map(|c| check_of(&c.label, c.outcome, q))
        .collect();
    open.failing_checks_total = failing.len() as u32;
    open.failing_checks = failing.into_iter().take(PRE_FIT_CAP).collect();
    b.open = open;

    // closed ------------------------------------------------------------
    b.closed = match &view {
        Ok(v) => match v.header.outcome.as_ref() {
            Some(o) => {
                let text = q.q(&o.text, CAP_CLOSED);
                if text.is_empty() {
                    ClosedLane::unavailable(REASON_NO_PROSE)
                } else {
                    ClosedLane {
                        available: true,
                        reason: None,
                        text_truncated: o.text.chars().count() > CAP_CLOSED,
                        text: Some(text),
                        turn_id: q.opt(&o.turn_id, CAP_ID),
                        stop_reason: q.opt(&o.stop_reason, CAP_ID),
                        source: Some(SOURCE_VIEW.to_string()),
                    }
                }
            }
            None => ClosedLane::unavailable(REASON_NO_PROSE),
        },
        Err(_) => match q.opt(&session.outcome, CAP_CLOSED) {
            Some(text) => ClosedLane {
                available: true,
                reason: None,
                text: Some(text),
                text_truncated: false,
                turn_id: None,
                stop_reason: None,
                source: Some(SOURCE_STORED.to_string()),
            },
            None => ClosedLane::unavailable(REASON_NO_PROSE),
        },
    };

    // lineage -----------------------------------------------------------
    b.lineage = if summary.available {
        LineageLane {
            available: true,
            reason: None,
            root_session_id: q.opt(&summary.root_session_id, CAP_ID),
            parent_session_id: q.opt(&summary.parent_session_id, CAP_ID),
            segment_total: summary.segment_chain.len() as u32,
            segment_truncated: summary.segment_chain.len() > SEGMENT_LIST_CAP,
            segment_chain: summary
                .segment_chain
                .iter()
                .take(SEGMENT_LIST_CAP)
                .map(|id| q.q(id, CAP_ID))
                .collect(),
            child_total: summary.child_total,
            continued_from: summary.continued_from.as_ref().map(|f| {
                kb_core::sessions::card::SessionLink {
                    harness: q.q(&f.harness, CAP_ID),
                    session_id: q.q(&f.session_id, CAP_ID),
                }
            }),
            continued_in_total: summary.continued_in.len() as u32,
        }
    } else {
        LineageLane::unavailable(
            summary
                .reason
                .clone()
                .unwrap_or_else(|| "lineage unreadable".into()),
        )
    };
    b
}

/// A session with a registry row and no capture yet: header, live and
/// pointers from the registry row under the live-status scrub floor (no cwd
/// path, no `last_line`); every capture-backed lane says why it is absent.
fn build_live_only_brief(
    card: kb_core::sessions::card::SessionCard,
    budget: usize,
    q: &Quoter,
) -> SessionBrief {
    let sid = card.session_id.clone();
    let mut b = SessionBrief::shell(&sid, budget);
    b.capture_pending = true;
    b.scrubbed = q.scrub;
    b.header = BriefHeader {
        title: q.opt(&card.summary.title, CAP_NAME),
        display_name: q.q(&card.summary.display_name, CAP_NAME),
        harness: card.summary.harness.clone(),
        project_slug: q.opt(&card.summary.project_slug, CAP_NAME),
        started_at: 0,
        ended_at: 0,
    };
    b.pointers = pointers_for(&sid, &card.summary.resume);
    b.live = card.live.clone();
    b.did = DidLane::unavailable(CAPTURE_PENDING_REASON);
    b.decided = DecidedLane::unavailable(CAPTURE_PENDING_REASON);
    b.open = OpenLane::unavailable(CAPTURE_PENDING_REASON);
    b.closed = ClosedLane::unavailable(CAPTURE_PENDING_REASON);
    b.lineage = LineageLane::unavailable(CAPTURE_PENDING_REASON);
    b
}

/// `GET /api/sessions/{session_id}/brief?budget=` - see the module doc.
/// `{session_id}` is an exact id, else (>= 6 chars of `[0-9a-zA-Z-]`) a
/// unique prefix of a newest-capture id: several matches answer 409
/// (`urn:kb:errors:ambiguous-session`) with up to 10 candidates, none 404.
pub async fn brief(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(raw_id): Path<String>,
    Query(query): Query<BriefQuery>,
) -> Response {
    let budget = clamp_budget(query.budget.as_deref());
    let quoter = Quoter {
        scrub: crate::scrub::looks_non_loopback(
            Some(peer.ip()),
            &headers,
            &state.origin.trusted_proxies.load(),
        ),
    };
    let not_found =
        || error_to_problem_json(&kb_core::Error::NotFound(format!("session {raw_id}")));

    let session = match find_session(&state, &raw_id).await {
        Some(s) => s,
        None => {
            if let Some(card) = live_only_card(&state, Some(peer.ip()), identity.source, &raw_id) {
                let mut b = build_live_only_brief(card, budget, &quoter);
                fit(&mut b);
                return Json(b).into_response();
            }
            if !prefix_ok(&raw_id) {
                return not_found();
            }
            match resolve_prefix(&state, &raw_id, &quoter).await {
                Prefix::None => return not_found(),
                Prefix::Many(candidates, total, capped) => {
                    return ambiguous_response(&raw_id, total, capped, candidates)
                }
                Prefix::One(full) => match find_session(&state, &full).await {
                    Some(s) => s,
                    None => return not_found(),
                },
            }
        }
    };
    let mut b = build_capture_brief(&state, &session, budget, &quoter).await;
    fit(&mut b);
    Json(b).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_grammar() {
        assert!(prefix_ok("abcdef"));
        assert!(prefix_ok("abc-12"));
        assert!(!prefix_ok("abcde"), "shorter than 6 is exact-only");
        assert!(!prefix_ok("abc/ef"));
        assert!(!prefix_ok("abc_ef"));
        assert!(!prefix_ok("abc%20f"));
    }

    #[test]
    fn quoter_scrubs_only_off_loopback() {
        let secret = "ghp_0123456789abcdefghijklmnopqrstuvwxyzAB";
        let loop_q = Quoter { scrub: false };
        let off_q = Quoter { scrub: true };
        let s = format!("key {secret} end");
        assert!(loop_q.q(&s, 200).contains(secret));
        let out = off_q.q(&s, 200);
        assert!(!out.contains(secret), "{out}");
        assert!(out.contains("redacted"), "{out}");
    }

    #[test]
    fn ambiguous_detail_says_at_least_when_capped() {
        assert_eq!(
            ambiguous_detail("abcdef", 11, true),
            "session id prefix \"abcdef\" matches at least 11 sessions"
        );
        assert_eq!(
            ambiguous_detail("abcdef", 3, false),
            "session id prefix \"abcdef\" matches 3 sessions"
        );
    }

    #[test]
    fn quoter_cuts_id_fields_and_is_idempotent() {
        let q = Quoter { scrub: false };
        let once = q.q("end_turn\n  - [fake] injected line", CAP_ID);
        assert!(!once.contains('\n'), "{once:?}");
        let long = "x".repeat(200);
        let cut = q.q(&long, CAP_ID);
        assert_eq!(cut.chars().count(), CAP_ID);
        assert_eq!(
            clean(&cut, CAP_ID),
            cut,
            "clean is idempotent on a cut value"
        );
    }

    #[test]
    fn action_buckets_order_writes_first() {
        assert!(action_bucket("write") > action_bucket("edit"));
        assert!(action_bucket("edit") > action_bucket("read"));
        assert_eq!(action_bucket("other"), 0);
    }
}
