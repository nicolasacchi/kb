//! v0.14 S3 — `/api/sessions/*` routes. The SPA's /sessions view is
//! built on these:
//!
//! - `GET  /api/sessions`                       cross-kb list, newest first
//! - `GET  /api/sessions/{session_id}`          single + memory id list
//! - `GET  /api/sessions/{session_id}/memories` ranked memory hits
//!
//! S4 `/touches` (transcript scan + LRU) lives here too. All routes fan out
//! across `state.kbs` in BTreeMap order; per-kb failures are logged
//! and skipped (one corrupted kb must not poison the cross-kb list).
//! The enrichment metadata lives in each kb's V0008 `sessions` sqlite
//! table; the per-row title is projected from lance at request time so
//! the response stays in sync with the live indexer.
//!
//! `memory_count` sums the per-session counts of every kb that holds
//! documents. Each kb's counts are kept in memory until it changes.

use super::sessions_chain_view::{read_transcript, CaptureError};
use crate::middleware::error_to_problem_json;
use crate::replay_cache::CacheKey;
use crate::routes::memory::about::MemoryAbout;
use crate::session_names::GivenNames;
use crate::state::KbHandles;
use crate::terminal::after_start::AfterStart;
use axum::{
    extract::{ConnectInfo, Path, Query, RawQuery, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use kb_core::sessions::{
    resume_command, CorpusProjects, FolderProject, ProjectFacts, ProjectFilter, ProjectRule,
};
use kb_core::storage::sqlite::{ProjectStatsRow, SessionScope};
// LSC-2 — the two-axis live-session vocabulary (LSC-1, reused verbatim: the
// beat route/registry never re-derive state logic).
use kb_core::sessions::live::{
    background_visible, derive_state, is_tool_label, tool_evidence_visible, tool_label,
    BackgroundCounts, BlockedRequest, Holder, LivePolicy, LiveState, LiveStatusInfo, NameSource,
    RunPlace, StateSource, ToldLine, BACKGROUND_COUNT_MAX,
};
use serde::{Deserialize, Serialize};
use std::collections::btree_map::Entry;
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::Arc;

/// T5 — default per-page cap on /api/sessions. Smaller than the
/// initial 200 because the SPA is now cursor-paginated; matches the
/// `kb sessions list` CLI default. Hard cap (`MAX_LIMIT`) prevents
/// an oversized `?limit=…` from blowing out the response.
///
/// W0.6 — bumped 500 → 1000: `kb sessions list --limit N`/`search` (the CLI
/// wrapper in `commands/sessions.rs`) never forwarded `--limit` to the
/// server, so every call silently capped at the OLD default-only response —
/// a `--limit 900` request returned 50 rows. Fixed to forward `?limit=`; this
/// bump gives the forwarded value real headroom.
const DEFAULT_LIMIT: u32 = 50;
const MAX_LIMIT: u32 = 1000;
/// Per-session memory-list cap. 100 is well past what any single
/// session is expected to produce; the SPA will paginate if needed.
const PER_SESSION_MEMORY_LIMIT: u32 = 100;

/// W0.6 — the shortest sha prefix `/api/sessions/by-commit` accepts. Below
/// this, a "prefix" is common enough across an active repo's history that a
/// match is more noise than signal; git's own abbreviation floor is similar.
const BY_COMMIT_MIN_PREFIX: usize = 7;
/// W0.6 — `/api/sessions/commit-map` pagination. Default mirrors the task's
/// "keep it flat and cheap" framing; `MAX` is generous since this is an
/// internal bulk feed (kb-code's wave-3 join precomputation), not a UI page.
const COMMIT_MAP_DEFAULT_LIMIT: u32 = 500;
const COMMIT_MAP_MAX_LIMIT: u32 = 5000;
/// W0.6 — federated `commit-map` pagination over-fetches each kb up to
/// `offset + limit` rows (mirrors the `sessions::list` overfetch-then-merge
/// pattern, invariant #28), capped here so a client-supplied huge `offset`
/// can't force an unbounded per-kb scan.
const COMMIT_MAP_MAX_PER_KB_FETCH: u32 = 50_000;

/// FF-D — where a capture lives: `(kb, artifact_id, transcript_path,
/// mtime_unix)`. Named so the fan-out future types stay under
/// `clippy::type_complexity`.
pub(crate) type LocatedSession = (String, String, std::path::PathBuf, i64);

#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "SessionRow")
)]
#[derive(Debug, Serialize)]
pub struct SessionOut {
    pub id: String,
    pub kb: String,
    pub artifact_id: String,
    pub session_id: String,
    pub started_at: i64,
    pub ended_at: i64,
    pub duration_ms: i64,
    pub message_count: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub first_user_prompt: Option<String>,
    pub memory_count: u64,
    pub source_relative: String,
    /// The name a person gave it, else the aiTitle from the persisted V0017
    /// `sessions.title` column. `None` when there is neither (old sessions /
    /// un-reindexed rows).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub title: Option<String>,
    /// A2/A3 — the row's readable name, server-computed so every surface
    /// (SPA, CLI) agrees: title → first_user_prompt → short session id.
    /// Never null.
    pub display_name: String,
    /// The name a person gave it; absent while it has an automatic one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub given_name: Option<String>,
    /// A1 — the session's modal working directory (full path), or `None`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub cwd: Option<String>,
    /// A1 — the folder label (basename of `cwd`) for the facet/badge.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub folder: Option<String>,
    /// First git branch the session ran on.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub git_branch: Option<String>,
    /// Count of files the session read.
    pub files_read_count: u32,
    /// Count of distinct files the session edited/wrote.
    pub files_edited_count: u32,
    /// S9 — total tokens (input + output).
    pub token_total: u64,
    /// S9 — number of tool calls.
    pub tool_calls: u32,
    /// S9 — the model the session ran on.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub model: Option<String>,
    /// S9 — count of detected error tool-results.
    pub error_count: u32,
    /// W0.2 — count of Agent/Task delegations that came back with real stats
    /// (a synchronous completion). See `subagent_launched_unstatted` for
    /// delegations that produced no numbers (the async/background default).
    pub subagent_count: u32,
    /// W0.2 — summed tokens over every completed-with-stats subagent.
    pub subagent_tokens: u64,
    /// W0.2 — summed tool-call counts over every completed-with-stats
    /// subagent.
    pub subagent_tool_calls: u32,
    /// W0.2 — summed edit-operation counts over every completed-with-stats
    /// subagent (detected, not ground truth).
    pub subagent_files_edited: u32,
    /// W0.2 — count of Agent/Task delegations with NO stats attached (an
    /// async stub, or any other agentId-bearing result missing
    /// `totalTokens`). Kept separate so a session that launched agents but
    /// got no numbers back never reads identically to a session that
    /// launched none.
    pub subagent_launched_unstatted: u32,
    /// V0029/R3 — server-capped (`OUTCOME_WIRE_MAX_CHARS`, 240 chars)
    /// preview of the persisted `last_assistant_text` column: the session's
    /// CLOSURE, the peer of `first_user_prompt`. `None` for a prose-less husk
    /// or an un-backfilled row.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub outcome: Option<String>,
    /// V0029/R5 — the harness that produced this capture
    /// (`kb_core::sessions::HARNESSES`'s closed set). Never empty — the
    /// column is `NOT NULL DEFAULT 'claude'`.
    pub harness: String,
    /// AH3 — the copy-only terminal command that resumes this session in its
    /// own harness, from `kb_core::sessions::resume_command` (the one table
    /// the CLI and live-status share; a segment part uses its raw id). An
    /// honest not-resumable sentence when no command is known. Never empty.
    pub resume: String,
    /// V0029/P1 — the derived project key (`claude_project_slug(root)`).
    /// `None` when the derivation ladder found neither a resolved commit's
    /// repo root nor a cwd.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub project_key: Option<String>,
    // The id of the project the session counts to (`ProjectRule`): the group
    // of `/api/sessions/projects` it is in, and what `?project=` takes. Filled
    // by the list and the detail route; absent when nothing is known of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub project: Option<String>,
    /// V0029/S1 — the deterministic triage enum
    /// (`"trivial"|"routine"|"substantive"`). `None` means un-backfilled;
    /// every filter-layer reader MUST treat `None` as `"substantive"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub substance: Option<String>,
    /// V0029/R6/D4 — the honest ACTIVE duration in seconds (per-delta
    /// clamped sum), vs. `duration_ms`'s wall-clock span.
    pub active_secs: i64,
    /// V0029/P2 — the honest "real prompts" count (wrapper-skipping), vs.
    /// `message_count`'s raw JSONL record count.
    pub user_turns: u32,
    /// W3.B/P10 — count of `kind="commit"` rows this capture wrote to
    /// `session_commits` (push/tag excluded). Was persisted (V0029) but
    /// never threaded onto the wire; the S1 list-row `✓N` commit badge and
    /// the S7 gallery card both need it here rather than a second
    /// `/commits` fetch per row.
    pub commit_count: u32,
    /// V0045/seg1 — the raw (part-1) session id this row is a continuation
    /// PART of (a harness session whose translation outgrew the segment
    /// target is captured as an ordered chain of ordinary sessions). Absent
    /// for ordinary sessions and for part 1 itself. Surfaced, never scored.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub segment_of: Option<String>,
    /// V0045/seg1 — 1-based part index. Stored for part k>=2; DERIVED as 1
    /// for part 1 of a chain that has more than one part (part 1 is never
    /// rewritten to carry metadata). Absent for ordinary sessions.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub segment_idx: Option<i64>,
    /// V0045/seg1 — DERIVED at read time: how many newest-capture parts the
    /// logical session has (`segment_of = ? AND is_newest = 1`, plus part
    /// 1). Absent for ordinary sessions; nothing about it is stored.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub segment_count: Option<u32>,
    /// OL IDEA3 -- the session evidence card: was the code checked after its
    /// last edit. DERIVED at read time from the persisted
    /// `sessions.evidence_json` (V0046) by `kb_core::sessions::checks`; always
    /// `Some` from `from_row` (a NULL or unreadable column reads as
    /// `not_extracted`). SURFACED, never scored: no route sorts, filters or
    /// ranks on it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub evidence: Option<SessionEvidenceOut>,
    /// V0047 — lineage, SURFACED never scored (invariant #11). `None` for
    /// a top-level session or an unstamped row; omitted on the wire so a
    /// lineage-less row serialises byte-identically.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub parent_session_id: Option<String>,
    /// V0047 — lineage, SURFACED never scored (invariant #11). The tree
    /// root's session id; roots are NOT self-referenced.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub root_session_id: Option<String>,
    /// A3 — how many children this row has, by the card predicate — the
    /// ONE definition both this list and the card use: a root counts its
    /// whole flood (`root_session_id = this id`, any depth); a non-root
    /// counts its direct children (`parent_session_id = this id`).
    /// Always present (0 for a leaf); filled per page by one batched
    /// read, surfaced never scored.
    pub child_count: u32,
    /// V0047 — lineage, SURFACED never scored (invariant #11). The capture
    /// cwd's repo slug; `None` when the cwd is gone.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub project_slug: Option<String>,
    /// V0048 — handoff lineage, SURFACED never scored (invariant #11): the
    /// session this one continues (`kb sessions handoff`), read from the
    /// marker on its first real prompt. Omitted for an ordinary session so
    /// a lineage-less row serialises byte-identically.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub continued_from: Option<kb_core::sessions::card::SessionLink>,
    // Which session it came from and which came from it, from the one record of
    // both (`kb-session-link/1`); `continued_from` is the older field of the same
    // fact. Filled by the list and the detail route. Shown, never scored.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub origin: Option<kb_core::sessions::links::SessionWay>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        feature = "ts-export",
        ts(as = "Option<Vec<kb_core::sessions::links::SessionWay>>", optional)
    )]
    pub ways: Vec<kb_core::sessions::links::SessionWay>,
    // How many ways the conversation has, from two on. A side question, and a way
    // in which nothing was said yet, is none.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub way_count: Option<u32>,
    // What it copied of an older session that is saved. Its own figures count
    // it, a sum over sessions does not.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub shared: Option<kb_core::sessions::shared::SharedAnswers>,
    // The files another way of it changed too after the two parted, by the
    // changes the tools recorded.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<Vec<String>>", optional))]
    pub changed_in_both: Vec<String>,
    // The same for every session of its conversation; absent for one without a
    // link.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub family: Option<String>,
    // A side question, or a way in which nothing was said yet: no row of its own
    // where a page lists what was done.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub aside: Option<bool>,
    /// The full parsed evidence, for the detail route's per-check list. Never
    /// serialised.
    #[serde(skip)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub evidence_full: Option<kb_core::sessions::checks::SessionEvidence>,
    /// Read by the project rule. Never serialised.
    #[serde(skip)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub repo_root: Option<String>,
    /// The folder the session was started in, where `cwd` is the one it was in
    /// most. Never serialised.
    #[serde(skip)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub started_in: Option<String>,
}

/// The first folder of a capture. `all_cwds` holds them in the order they were
/// entered, and is empty when `cwd` is the only one. One that cannot be read
/// says nothing: `cwd` may then be a later folder.
fn started_in(cwd: Option<&str>, all_cwds: Option<&str>) -> Option<String> {
    match all_cwds {
        None => cwd.map(str::to_string),
        Some(json) => serde_json::from_str::<Vec<String>>(json)
            .ok()?
            .into_iter()
            .next(),
    }
}

/// OL IDEA3 -- one check run, as the wire and every presenter show it. The
/// `text` is the server's own sentence (`checks::check_text`): the CLI and the
/// SPA print it, they do not re-derive it.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct SessionCheckOut {
    pub label: String,
    pub cmd: String,
    pub runners: Vec<String>,
    pub outcome: kb_core::sessions::checks::Outcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub basis: Option<kb_core::sessions::checks::Basis>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub why: Option<kb_core::sessions::checks::Why>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub at: Option<i64>,
    /// Did this run happen after the session's last counted edit (a
    /// gh-checks-only run also needs a push in between).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub after_last_edit: Option<bool>,
    pub text: String,
}

/// OL IDEA3 -- the derived verdict over a capture's evidence.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct SessionEvidenceOut {
    pub verdict: kb_core::sessions::checks::Verdict,
    /// The ONE sentence for the verdict (absent for `no_edits` and
    /// `not_extracted`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub phrase: Option<String>,
    /// The check the verdict rests on.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub deciding: Option<SessionCheckOut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub last_edit_at: Option<i64>,
    /// Checks the capture kept (the newest 16) are listed on the detail; this
    /// is the all-time count.
    pub checks_total: u32,
    pub checks_after_edit: u32,
    /// Edits to agent bookkeeping or scratch files that were not counted.
    pub edits_ignored: u32,
    /// Files were edited and no commit was detected in this session.
    pub uncommitted: bool,
}

pub(crate) fn check_out(
    ev: &kb_core::sessions::checks::SessionEvidence,
    c: &kb_core::sessions::checks::SessionCheck,
) -> SessionCheckOut {
    SessionCheckOut {
        label: c.label.clone(),
        cmd: c.cmd.clone(),
        runners: c.runners.clone(),
        outcome: c.outcome,
        basis: c.basis,
        why: c.why,
        exit_code: c.exit_code,
        at: c.at,
        after_last_edit: Some(kb_core::sessions::checks::is_after_last_edit(ev, c)),
        text: kb_core::sessions::checks::check_text(c),
    }
}

/// Derive the wire evidence from a persisted column. A NULL, unparseable or
/// future-versioned column is `not_extracted`, never a guessed verdict.
fn evidence_out(
    evidence_json: Option<&str>,
    files_edited_count: u32,
    commit_count: u32,
) -> (
    SessionEvidenceOut,
    Option<kb_core::sessions::checks::SessionEvidence>,
) {
    use kb_core::sessions::checks;
    let uncommitted = files_edited_count > 0 && commit_count == 0;
    match evidence_json.and_then(checks::parse_evidence) {
        Some(ev) => {
            let s = checks::summarize(&ev);
            let out = SessionEvidenceOut {
                verdict: s.verdict,
                phrase: s.phrase,
                deciding: s.deciding.as_ref().map(|c| check_out(&ev, c)),
                last_edit_at: ev.last_edit_at,
                checks_total: ev.checks_total,
                checks_after_edit: s.checks_after_edit,
                edits_ignored: ev.edits_ignored,
                uncommitted,
            };
            (out, Some(ev))
        }
        None => (
            SessionEvidenceOut {
                verdict: checks::Verdict::NotExtracted,
                phrase: None,
                deciding: None,
                last_edit_at: None,
                checks_total: 0,
                checks_after_edit: 0,
                edits_ignored: 0,
                uncommitted,
            },
            None,
        ),
    }
}

/// V0045/seg1 — the session ids a session-keyed MEMORY read (the `memories`
/// route, `memory_ids` on the detail, the `recalls` ledger) covers for
/// `session_id`: just itself for an ordinary session or a part asked by its
/// own id, but the WHOLE chain when `session_id` is the chain's raw id —
/// memory stamps and the recall hook carry the raw id, while later turns are
/// captured under the part ids. Pure over the parts a kb resolved; the
/// result starts with `session_id` and is de-duplicated. Surfaced, never
/// scored: it only widens which rows a read lists, it does not touch any
/// ranking input.
pub fn widen_session_ids(
    session_id: &str,
    parts: &[kb_core::storage::sqlite::SegmentPart],
) -> Vec<String> {
    let is_head = parts
        .first()
        .is_some_and(|p| p.session_id == session_id && p.idx == 1);
    let is_orphan_raw = !parts.is_empty() && parts.iter().all(|p| p.session_id != session_id);
    let mut out = vec![session_id.to_string()];
    if is_head || is_orphan_raw {
        for p in parts {
            if !out.contains(&p.session_id) {
                out.push(p.session_id.clone());
            }
        }
    }
    out
}

/// V0045/seg1 — the artifact ids a `memories-from` read covers for the
/// session artifact `artifact_id` (whose capture row says it is `session_id`):
/// itself, plus every other part's artifact when it is the chain's HEAD (raw
/// id, part 1) — a memory highlighted out of any part of a long session is
/// "from" that session when asked from its raw artifact. A part's own
/// artifact reads only itself. `parts` is the chain as
/// [`kb_core::storage::sqlite::Db::sessions_chain`] returns it. Pure.
pub fn widen_artifact_ids(
    artifact_id: &str,
    session_id: &str,
    parts: &[kb_core::storage::sqlite::SegmentPart],
) -> Vec<String> {
    let mut out = vec![artifact_id.to_string()];
    let is_head = parts
        .first()
        .is_some_and(|p| p.session_id == session_id && p.idx == 1);
    if is_head && parts.iter().any(|p| p.artifact_id == artifact_id) {
        for p in parts {
            if !out.contains(&p.artifact_id) {
                out.push(p.artifact_id.clone());
            }
        }
    }
    out
}

pub(crate) async fn session_read_ids(state: &Arc<KbHandles>, session_id: &str) -> Vec<String> {
    widen_session_ids(session_id, &session_chain_parts(state, session_id).await)
}

/// V0045/seg1 — the logical session's newest-capture parts across every kb,
/// in chain order (empty when no kb holds a capture of `session_id`).
pub(crate) async fn session_chain_parts(
    state: &Arc<KbHandles>,
    session_id: &str,
) -> Vec<kb_core::storage::sqlite::SegmentPart> {
    chain_parts(state, session_id).await.0
}

/// [`session_chain_parts`], plus whether every corpus asked answered.
pub(crate) async fn chain_parts(
    state: &Arc<KbHandles>,
    session_id: &str,
) -> (Vec<kb_core::storage::sqlite::SegmentPart>, bool) {
    let mut futs: Vec<super::CorpusFut<'_, Option<Vec<kb_core::storage::sqlite::SegmentPart>>>> =
        Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            ctx.storage
                .sessions_chain(session_id.to_string())
                .await
                .inspect_err(|e| tracing::warn!(kb = %kb_name, error = %e, "sessions_chain failed"))
                .ok()
        }));
    }
    let answers = super::buffered_join(futs, state.fanout_cap).await;
    let complete = answers.iter().all(Option::is_some);
    let mut parts: Vec<kb_core::storage::sqlite::SegmentPart> =
        answers.into_iter().flatten().flatten().collect();
    parts.sort_by(|a, b| {
        a.idx
            .cmp(&b.idx)
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    (parts, complete)
}

/// V0045/seg1 — `session-view/1`'s additive `segment` block: where this
/// capture sits in its chain. `None` for an ordinary (unsegmented) session.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionSegment {
    /// The chain's raw (part-1) session id.
    pub of: String,
    /// This part's 1-based index.
    pub idx: i64,
    /// How many parts the chain has right now (derived, never stored).
    pub count: u32,
    /// The previous part's session id; absent on part 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub prev: Option<String>,
    /// The next part's session id; absent on the last part.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub next: Option<String>,
}

/// Pure: the chain position of `session_id` within `parts` (chain order).
pub fn segment_links(
    session_id: &str,
    parts: &[kb_core::storage::sqlite::SegmentPart],
) -> Option<SessionSegment> {
    let pos = parts.iter().position(|p| p.session_id == session_id)?;
    let me = &parts[pos];
    if parts.len() < 2 && me.segment_of.is_none() {
        return None;
    }
    Some(SessionSegment {
        of: me
            .segment_of
            .clone()
            .unwrap_or_else(|| session_id.to_string()),
        idx: me.idx,
        count: parts.len() as u32,
        prev: pos.checked_sub(1).map(|i| parts[i].session_id.clone()),
        next: parts.get(pos + 1).map(|p| p.session_id.clone()),
    })
}

/// A2/A3 — the server-computed "display name" ladder: `title` →
/// `first_user_prompt` → short session id, all trim-checked for emptiness but
/// returned untrimmed. Shared by [`SessionOut::from_row`] and the W0.6
/// `by_commit` match resolver so every surface agrees. Never empty.
pub(crate) fn display_name_of(
    title: Option<&str>,
    first_user_prompt: Option<&str>,
    session_id: &str,
) -> String {
    title
        .filter(|t| !t.trim().is_empty())
        .or_else(|| first_user_prompt.filter(|p| !p.trim().is_empty()))
        .map(str::to_string)
        .unwrap_or_else(|| {
            let short: String = session_id.chars().take(8).collect();
            format!("session {short}")
        })
}

/// GLANCE1 — the ONE live-row name ladder, best rung first, always ending in
/// the fallback: native beat title (`native`) > kb title, then first prompt
/// (`derived`) > `<project> · <first 8 chars of id>` (`fallback`; the id alone
/// when the project is unknown). Every text rung goes through the 70-char
/// single-line scrub; a rung that is empty or carries a surviving token
/// pattern is skipped. The name a person gave (`operator`) comes before all of
/// these and is put there by [`GivenNames::put_first`]. The CLI and SPA render
/// the winner; nothing re-derives it.
pub(crate) fn live_name_rungs(
    native: Option<&str>,
    kb_title: Option<&str>,
    first_prompt: Option<&str>,
    project: Option<&str>,
    session_id: &str,
) -> Vec<(NameSource, String)> {
    use kb_core::sessions::live::{scrub_line_opt, LIVE_NAME_MAX_CHARS};
    let mut out: Vec<(NameSource, String)> = Vec::new();
    if let Some(n) = native.and_then(|t| scrub_line_opt(t, LIVE_NAME_MAX_CHARS)) {
        out.push((NameSource::Native, n));
    }
    for raw in [kb_title, first_prompt].into_iter().flatten() {
        if let Some(n) = scrub_line_opt(raw, LIVE_NAME_MAX_CHARS) {
            out.push((NameSource::Derived, n));
        }
    }
    out.push((NameSource::Fallback, fallback_name(project, session_id)));
    out
}

/// GLANCE1 — a Tier-0 (capture) row's ladder: it has no native title, so its
/// own kb title, then its first user prompt (both `derived`), else the fallback.
fn tier0_name_rungs(
    kb_title: Option<&str>,
    first_user_prompt: Option<&str>,
    project: Option<&str>,
    session_id: &str,
) -> Vec<(NameSource, String)> {
    live_name_rungs(None, kb_title, first_user_prompt, project, session_id)
}

/// GLANCE1 — the ladder's last rung.
pub(crate) fn fallback_name(project: Option<&str>, session_id: &str) -> String {
    let short: String = session_id.chars().take(8).collect();
    match project.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => {
            let p = kb_core::sessions::live::scrub_line_opt(p, 40).unwrap_or_default();
            if p.is_empty() {
                short
            } else {
                format!("{p} · {short}")
            }
        }
        None => short,
    }
}

impl SessionOut {
    /// Build the wire DTO from a persisted `SessionRow`. `display_name` and
    /// `folder` are computed here (once, server-side) so the SPA and CLI
    /// never re-derive them differently. `memory_count` is filled later by
    /// the cross-kb fan-out; `title` comes from the persisted column (no
    /// lance read).
    /// Every route builds its rows with [`Self::named`].
    fn from_row(kb: &str, row: kb_core::storage::sqlite::SessionRow) -> Self {
        // A3 — root-targeted resume: omp resumes only top-level sessions,
        // so a child row resumes its ROOT (then a segment chain head,
        // then its own id — the pre-A3 rule).
        let resume = kb_core::sessions::resume_command(
            if row.harness.is_empty() {
                kb_core::sessions::HARNESS_DEFAULT
            } else {
                &row.harness
            },
            row.root_session_id
                .as_deref()
                .or(row.segment_of.as_deref())
                .unwrap_or(&row.session_id),
            row.cwd.as_deref(),
        );
        let display_name = display_name_of(
            row.title.as_deref(),
            row.first_user_prompt.as_deref(),
            &row.session_id,
        );
        let folder = row.cwd.as_deref().map(|c| {
            c.trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or(c)
                .to_string()
        });
        let outcome = row.last_assistant_text.as_deref().map(|t| {
            kb_core::sessions::truncate_chars_ellipsis(t, kb_core::sessions::OUTCOME_WIRE_MAX_CHARS)
        });
        let (evidence, evidence_full) = evidence_out(
            row.evidence_json.as_deref(),
            row.files_edited_count,
            row.commit_count,
        );
        let started_in = started_in(row.cwd.as_deref(), row.all_cwds.as_deref());
        SessionOut {
            id: row.session_id.clone(),
            kb: kb.to_string(),
            artifact_id: row.artifact_id,
            session_id: row.session_id,
            started_at: row.started_at,
            ended_at: row.ended_at,
            duration_ms: (row.ended_at - row.started_at).max(0) * 1000,
            message_count: row.message_count,
            first_user_prompt: row.first_user_prompt,
            memory_count: 0,
            source_relative: row.source_relative,
            title: row.title,
            display_name,
            given_name: None,
            cwd: row.cwd,
            folder,
            git_branch: row.git_branch,
            files_read_count: row.files_read_count,
            files_edited_count: row.files_edited_count,
            token_total: row.token_total,
            tool_calls: row.tool_calls,
            model: row.model,
            error_count: row.error_count,
            subagent_count: row.subagent_count,
            subagent_tokens: row.subagent_tokens,
            subagent_tool_calls: row.subagent_tool_calls,
            subagent_files_edited: row.subagent_files_edited,
            subagent_launched_unstatted: row.subagent_launched_unstatted,
            outcome,
            harness: row.harness,
            resume,
            project_key: row.project_key,
            project: None,
            repo_root: row.repo_root,
            started_in,
            substance: row.substance,
            active_secs: row.active_secs,
            user_turns: row.user_turns,
            commit_count: row.commit_count,
            segment_of: row.segment_of,
            segment_idx: row.segment_idx,
            segment_count: None,
            evidence: Some(evidence),
            parent_session_id: row.parent_session_id,
            root_session_id: row.root_session_id,
            // Filled per page/get by `annotate_child_counts`; 0 until then.
            child_count: 0,
            project_slug: row.project_slug,
            continued_from: match (row.continued_from_harness, row.continued_from_session_id) {
                (Some(harness), Some(session_id)) => Some(kb_core::sessions::card::SessionLink {
                    harness,
                    session_id,
                }),
                _ => None,
            },
            origin: None,
            ways: Vec::new(),
            way_count: None,
            shared: None,
            changed_in_both: Vec::new(),
            family: None,
            aside: None,
            evidence_full,
        }
    }

    /// Fill what the row says of its conversation.
    pub(crate) fn is_of(&mut self, family: crate::session_links::OfFamily) {
        self.way_count = family.way_count;
        self.shared = family.shared;
        self.changed_in_both = family.changed_in_both;
        self.family = family.family;
        self.aside = family.aside.then_some(true);
    }

    /// The wire row of a session, under the name a person gave it when there is
    /// one.
    pub(crate) fn named(
        kb: &str,
        mut row: kb_core::storage::sqlite::SessionRow,
        names: &GivenNames,
    ) -> Self {
        let given = names.of(&row.session_id, row.segment_of.as_deref());
        let given = given.map(str::to_string);
        names.put_on(&mut row);
        let mut out = Self::from_row(kb, row);
        out.given_name = given;
        out
    }

    /// V0045/seg1 — the logical-session key: the chain's raw id for a
    /// continuation part, the row's own id otherwise.
    pub fn logical_key(&self) -> &str {
        self.segment_of.as_deref().unwrap_or(&self.session_id)
    }

    /// The conversation this one is a part of: that of its root when it is a
    /// helper, else of its chain, else itself.
    pub(super) fn conversation_key(&self) -> &str {
        self.root_session_id
            .as_deref()
            .unwrap_or_else(|| self.logical_key())
    }

    pub(super) fn project_facts(&self) -> ProjectFacts<'_> {
        ProjectFacts {
            key: self.project_key.as_deref(),
            repo_root: self.repo_root.as_deref(),
            cwd: self.cwd.as_deref(),
            slug: self.project_slug.as_deref(),
        }
    }

    pub(crate) fn name_project(&mut self, rule: &ProjectRule) {
        self.project = rule.project_of(self.project_facts()).map(|p| p.id);
    }
}

/// The rule that says which project a session is, over the corpora that hold
/// sessions. One read of a corpus after a session was written there, else
/// none. A corpus that fails leaves its slugs out: captures without one of
/// their own then count to their folder.
pub(crate) async fn project_rule(state: &KbHandles) -> ProjectRule {
    let mut futs: Vec<super::CorpusFut<'_, Option<Arc<CorpusProjects>>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            ctx.storage
                .session_projects()
                .await
                .inspect_err(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "session_projects failed");
                })
                .ok()
        }));
    }
    let corpora = super::buffered_join(futs, state.fanout_cap).await;
    ProjectRule::installed(corpora.into_iter().flatten().collect())
}

/// The project of a session that runs, by its directory alone, as the terminal in
/// it has it: a declared one, the main folder of its repository where a terminal is
/// or was there, what a capture made there says, else the name of the folder. For
/// callers that cannot wait: it knows what the corpora said when they were last
/// asked.
pub(crate) fn live_project(state: &KbHandles, cwd: Option<&str>) -> Option<String> {
    let of = cwd.and_then(|cwd| live_folder(state, cwd).id);
    of.or_else(|| derive_project(cwd))
}

/// The name the board of that project has.
pub(crate) fn live_slug(state: &KbHandles, cwd: Option<&str>) -> Option<String> {
    let of = cwd.and_then(|cwd| live_folder(state, cwd).slug);
    of.or_else(|| derive_project(cwd))
}

fn live_folder(state: &KbHandles, cwd: &str) -> FolderProject {
    let seen = state.session_kbs().into_iter();
    let seen = seen.filter_map(|(_, ctx)| ctx.storage.session_projects_seen());
    let rule = ProjectRule::installed(seen.collect());
    state.terminals.places.project_of(&rule, cwd)
}

/// V0045/seg1 — fill the DERIVED `segment_count` (and part 1's derived
/// `segment_idx = 1`) on a page of rows. One batched indexed lookup per kb
/// (fan-out, #28), over the page's logical keys only. An ordinary session
/// (count 1, no `segment_of`) is left exactly as it was, so a corpus with no
/// segmented session serialises byte-identically.
async fn annotate_segments(state: &Arc<KbHandles>, rows: &mut [SessionOut]) {
    if rows.is_empty() {
        return;
    }
    let keys: Vec<String> = {
        let mut k: Vec<String> = rows.iter().map(|r| r.logical_key().to_string()).collect();
        k.sort();
        k.dedup();
        k
    };
    let keys = &keys;
    let mut futs: Vec<super::CorpusFut<'_, Vec<(String, u32)>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            ctx.storage
                .sessions_segment_counts(keys.clone())
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "sessions_segment_counts failed");
                    Vec::new()
                })
        }));
    }
    let mut counts: HashMap<String, u32> = HashMap::new();
    for per_kb in super::buffered_join(futs, state.fanout_cap).await {
        for (k, n) in per_kb {
            *counts.entry(k).or_insert(0) += n;
        }
    }
    apply_segment_counts(rows, &counts);
}

/// Pure half of [`annotate_segments`] (unit-pinned).
fn apply_segment_counts(rows: &mut [SessionOut], counts: &HashMap<String, u32>) {
    for r in rows.iter_mut() {
        let n = counts.get(r.logical_key()).copied().unwrap_or(1);
        if r.segment_of.is_some() || n >= 2 {
            r.segment_count = Some(n.max(1));
            if r.segment_of.is_none() && r.segment_idx.is_none() {
                r.segment_idx = Some(1);
            }
        }
    }
}
/// A3 — fill the DERIVED `child_count` (this row's children by the card
/// predicate — see `SessionOut::child_count`) on a page. One batched
/// indexed lookup per kb (fan-out, #28), over the page's ids only.
/// half is [`apply_child_counts`] (unit-pinned). A failure folds to an
/// empty map, so an id renders 0 — same posture as `memory_count`.
async fn annotate_child_counts(state: &Arc<KbHandles>, rows: &mut [SessionOut]) {
    if rows.is_empty() {
        return;
    }
    let ids: Vec<String> = {
        let mut k: Vec<String> = rows.iter().map(|r| r.session_id.clone()).collect();
        k.sort();
        k.dedup();
        k
    };
    let ids = &ids;
    let mut futs: Vec<super::CorpusFut<'_, Vec<(String, u32)>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            ctx.storage
                .sessions_child_counts(ids.clone())
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "sessions_child_counts failed");
                    Vec::new()
                })
        }));
    }
    let mut counts: HashMap<String, u32> = HashMap::new();
    for per_kb in super::buffered_join(futs, state.fanout_cap).await {
        // First-wins by session id: the same parent captured in two kbs
        // (per-kb `is_newest` cannot see across DBs) contributes its
        // count once — summing would double-count its children.
        for (k, n) in per_kb {
            counts.entry(k).or_insert(n);
        }
    }
    apply_child_counts(rows, &counts);
}

/// Pure half of [`annotate_child_counts`] (unit-pinned).
fn apply_child_counts(rows: &mut [SessionOut], counts: &HashMap<String, u32>) {
    for r in rows.iter_mut() {
        r.child_count = counts.get(&r.session_id).copied().unwrap_or(0);
    }
}

/// V0045/seg1 — `?collapse=` grammar: absent/`none` = every part is its own
/// row (the default — nothing is hidden silently); `logical` = keep only the
/// last part of each segmented session. Anything else is a 400.
#[allow(clippy::result_large_err)]
fn parse_collapse(raw: Option<&str>) -> Result<bool, Response> {
    match raw.map(str::trim) {
        None | Some("") | Some("none") => Ok(false),
        Some("logical") => Ok(true),
        Some(other) => Err(error_to_problem_json(&kb_core::Error::BadRequest(format!(
            "unknown collapse value {other:?} (expected `logical` or `none`)"
        )))),
    }
}
/// A3 — `?tree=` grammar: absent | empty | `collapsed` = only rows with no
/// tree root (the DEFAULT — subagent children hide and trees read as their
/// roots); `flat` = every row; anything else is a 400 naming the allowed
/// values. An empty value (`?tree=`) is an alias for `collapsed`
/// (matches `?collapse=` treating empty as its default), pinned by
/// `parse_tree(Some("")) == Ok(true)`.
#[allow(clippy::result_large_err)]
fn parse_tree(raw: Option<&str>) -> Result<bool, Response> {
    match raw.map(str::trim) {
        None | Some("") | Some("collapsed") => Ok(true),
        Some("flat") => Ok(false),
        Some(other) => Err(error_to_problem_json(&kb_core::Error::BadRequest(format!(
            "unknown tree value {other:?} (expected `collapsed` or `flat`)"
        )))),
    }
}

#[derive(Debug, Deserialize, Default)]
pub struct ListParams {
    /// T5 — newest-first cursor: `started_at` of the last row of the
    /// previous page. Absent → page 1.
    pub cursor: Option<i64>,
    /// X1 — the compound half of the keyset cursor: `artifact_id` of the
    /// last row of the previous page. Paired with `cursor` so a page
    /// boundary inside a same-`started_at` group doesn't drop/duplicate
    /// rows. Absent (legacy) → strict `started_at < cursor`.
    pub cursor_id: Option<String>,
    /// T5 — per-page cap, clamped to MAX_LIMIT. Absent → DEFAULT_LIMIT.
    pub limit: Option<u32>,
    /// A1 — restrict to one working directory (the full `cwd` path, as
    /// returned by `/api/sessions/folders`). Applied per-kb in SQL before the
    /// cross-kb merge so keyset pagination within the folder stays coherent.
    pub folder: Option<String>,
    /// P6 — keyword filter (title / first prompt / cwd), case-insensitive.
    pub q: Option<String>,
    /// Restrict to one project (`ProjectRule::filter`): an id of
    /// `/api/sessions/projects`, or a raw `project_key` for one folder.
    /// `folder=` keeps working unchanged (a cwd filter), legacy inbound per
    /// R12/C-17.
    pub project: Option<String>,
    /// W3.A/S1 — csv over the triage enum (`trivial|routine|substantive`).
    /// Absent/empty = no filter (every session shown; `NULL` substance rows
    /// are NEVER hidden by omission).
    pub substance: Option<String>,
    /// W5/I — csv over `kb_core::sessions::HARNESSES`
    /// (`claude|codex|opencode|grok|omp`). Absent/empty = no filter.
    /// *OK1 amendment:* an EXPLICITLY provided token outside the closed set
    /// 400s (mirrors the beat route's "unknown beat harness" error) rather
    /// than silently dropping — a caller that typos (or targets a harness
    /// this build doesn't know about yet) deserves an honest error, not a
    /// query that quietly matched fewer harnesses than it asked for.
    pub harness: Option<String>,
    /// v0.44 F10 — `?undistilled=1`: the distill-debt queue. Newest capture
    /// (always), `commit_count > 0`, `memory_count = 0` and a non-`trivial`
    /// substance (a `NULL` substance passes, as under `?substance=`). A
    /// derived read over the fields this list already returns — nothing is
    /// stored and the daemon distils nothing (#10/#26). Composes (AND) with
    /// every other filter; an explicit `?substance=` is intersected with
    /// `routine,substantive` rather than overridden. Accepts `1|true|yes`.
    pub undistilled: Option<String>,
    /// v0.44 F10 — only sessions that STARTED at or after this unix second.
    /// The list is newest-first, so this is a stop condition for the keyset
    /// walk, not a post-filter: `next_cursor` is `None` once it is reached.
    pub since: Option<i64>,
    /// V0045/seg1 — `?collapse=logical` keeps only the LAST part of each
    /// segmented session (opt-in; the default shows every part with its
    /// `segment_*` fields so a long session is never silently hidden).
    /// `none`/absent = no collapse; any other value 400s.
    pub collapse: Option<String>,
    /// A3 — `?tree=collapsed` (the default) hides subagent children
    /// (`root_session_id IS NULL` in SQL); `tree=flat` shows every row;
    /// any other value 400s.
    pub tree: Option<String>,
    /// Only the sessions of one named group of terminals (`GET /api/groups`),
    /// open or closed: their parts through `segment_of`, their subagents through
    /// their root (seen with `tree=flat`), and one row per logical session
    /// (`collapse=logical` is implied). It selects rows and never orders or
    /// scores them (#11). An unknown id is 404 `group-not-found`.
    pub group: Option<String>,
}

/// `?undistilled=` truthiness: `1|true|yes` (case-insensitive) is on;
/// absent or anything else is off.
fn flag_on(raw: Option<&str>) -> bool {
    matches!(
        raw.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("1" | "true" | "yes")
    )
}

/// W5/I — parse a csv `?harness=` value into the set to filter by.
/// Absent/empty input parses to an empty `Vec` (== "no filter" — callers
/// only invoke this when `?harness=` was actually present, via
/// `Option::as_deref().map(...)`, so an absent param never reaches here).
/// *OK1 amendment (2026-08):* an EXPLICITLY provided token outside the
/// closed `kb_core::sessions::HARNESSES` set now 400s (`Err` carrying a
/// ready-to-return problem+json `Response`, mirroring `beat`'s "unknown
/// beat harness" error) instead of being silently dropped — the old
/// drop-unknown behaviour meant `?harness=omp` (a real, already-captured
/// harness the closed set hadn't caught up to yet) quietly degraded to
/// "no filter" rather than erroring or matching. Blank entries are still
/// dropped (mirrors [`parse_substance_csv`]'s blank-entry handling) since
/// they carry no signal to reject.
///
/// The `Err` variant is a fully-built `Response` (mirrors
/// `routes::resolve_kb`'s documented idiom) so callers can `return` it
/// directly; the error path is the rare malformed-token case, so the
/// `result_large_err` cost is accepted over boxing it at every call site.
#[allow(clippy::result_large_err)]
fn parse_harness_csv(raw: &str) -> Result<Vec<String>, Response> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            if kb_core::sessions::HARNESSES.contains(&s) {
                Ok(s.to_string())
            } else {
                Err(error_to_problem_json(&kb_core::Error::BadRequest(format!(
                    "unknown harness filter value {s:?} (expected one of: {:?})",
                    kb_core::sessions::HARNESSES
                ))))
            }
        })
        .collect()
}

/// W3.A — parse a csv `?substance=` value into the set `sessions_list`
/// filters on. Blank entries are dropped; an entirely-blank input parses to
/// an empty `Vec` (== "no filter").
fn parse_substance_csv(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod read_deeper_tests {
    use super::{read_deeper, Admitted, Reading};
    use super::{RECOLLECT_DEEPER_CAP, RECOLLECT_LIST_MAX, RECOLLECT_WANTED};
    use crate::routes::context::QueryErrorClass;
    use std::cell::RefCell;

    /// Read a corpus where every `one_in`th capture is a conversation of its
    /// own and `size` captures match. `(depths asked, captures read, more)`.
    async fn read(size: usize, one_in: usize) -> (Vec<u32>, usize, bool) {
        let asked = RefCell::new(Vec::new());
        let got = read_deeper(None, |depth| {
            asked.borrow_mut().push(depth);
            let found = size.min(depth as usize);
            async move {
                Ok(Reading {
                    hits: vec![depth; found],
                    conversations: found / one_in,
                    exhausted: found < depth as usize,
                })
            }
        });
        let (hits, more) = got.await.unwrap();
        (asked.into_inner(), hits.len(), more)
    }

    #[tokio::test]
    async fn it_reads_deeper_only_while_conversations_are_missing() {
        // A small corpus, and one where the first reading fills a page.
        assert_eq!(read(20, 1).await, (vec![60], 20, false));
        assert_eq!(read(5_000, 2).await, (vec![60], 60, false));
        // Nine of ten are helpers.
        assert_eq!(read(5_000, 8).await, (vec![60, 240], 240, false));
        assert_eq!(read(100, 10).await, (vec![60, 240], 100, false));
        // Stopped with fewer than a page: this is said.
        let few = 960 / (RECOLLECT_WANTED - 1);
        assert_eq!(read(5_000, few + 1).await, (vec![60, 240, 960], 960, true));
    }

    #[tokio::test]
    async fn a_deeper_reading_that_fails_keeps_what_was_read() {
        let one = |depth: u32, last_good: u32| async move {
            if depth > last_good {
                return Err(QueryErrorClass::Timeout);
            }
            Ok(Reading {
                hits: vec![depth],
                conversations: 1,
                exhausted: false,
            })
        };
        assert_eq!(
            read_deeper(None, |depth| one(depth, 240)).await,
            Ok((vec![240], true))
        );
        assert_eq!(
            read_deeper(None, |depth| one(depth, 0)).await,
            Err(QueryErrorClass::Timeout)
        );
    }

    /// The first reading answered. A deeper one that hangs holds it, and every
    /// other corpus, for a bounded time only, with a deadline and without one.
    #[tokio::test(start_paused = true)]
    async fn a_deeper_reading_that_hangs_does_not_hold_the_answer() {
        let half_minute = std::time::Duration::from_secs(30);
        for (left, at_most) in [
            (None, RECOLLECT_DEEPER_CAP),
            (Some(half_minute), RECOLLECT_DEEPER_CAP),
            (Some(RECOLLECT_DEEPER_CAP), RECOLLECT_DEEPER_CAP / 2),
        ] {
            let deadline = left.map(|l| std::time::Instant::now() + l);
            let began = tokio::time::Instant::now();
            let reading = read_deeper(deadline, |depth| async move {
                if depth > 60 {
                    std::future::pending::<()>().await;
                }
                Ok(Reading {
                    hits: vec![depth],
                    conversations: 1,
                    exhausted: false,
                })
            });
            let got = tokio::time::timeout(2 * half_minute, reading).await;
            assert_eq!(got, Ok(Ok((vec![60], true))), "{left:?}");
            let tick = std::time::Duration::from_millis(10);
            assert!(began.elapsed() <= at_most + tick, "{left:?}");
        }
    }

    #[test]
    fn a_long_list_of_captures_is_checked_instead_of_asked_for() {
        let ids = |n: usize| (0..n).map(|i| format!("c{i}")).collect::<Vec<_>>();
        assert!(matches!(
            Admitted::of(ids(RECOLLECT_LIST_MAX)),
            Admitted::Listed(_)
        ));
        let long = Admitted::of(ids(RECOLLECT_LIST_MAX + 1));
        assert!(matches!(long, Admitted::Checked(_)));
        assert_eq!(long.count(), Some(RECOLLECT_LIST_MAX + 1));
        assert!(long.has("c1000") && !long.has("other"));
        assert_eq!(Admitted::All.count(), None);
    }
}

#[cfg(test)]
mod fold_helpers_tests {
    use super::{fold_helpers, fold_ways, FoldedRow};

    fn ranked(rows: &[(&str, Option<&str>)]) -> Vec<(String, Option<String>)> {
        rows.iter()
            .map(|(s, r)| (s.to_string(), r.map(str::to_string)))
            .collect()
    }

    fn row(session_id: &str, best: usize, helper: Option<usize>) -> FoldedRow {
        FoldedRow {
            session_id: session_id.to_string(),
            best,
            helper,
        }
    }

    /// Helpers take their root's row, at the place of the best hit, and the
    /// best helper is the one named.
    #[test]
    fn helpers_fold_into_the_root_at_the_best_position() {
        let got = fold_helpers(&ranked(&[
            ("other", None),
            ("kid-a", Some("boss")),
            ("third", None),
            ("boss", None),
            ("kid-b", Some("boss")),
        ]));
        assert_eq!(
            got,
            vec![
                row("other", 0, None),
                row("boss", 1, Some(1)),
                row("third", 2, None),
            ]
        );
    }

    /// A root ranked above its helper keeps its own place and still names it.
    #[test]
    fn a_root_ranked_first_still_names_its_helper() {
        let got = fold_helpers(&ranked(&[("boss", None), ("kid", Some("boss"))]));
        assert_eq!(got, vec![row("boss", 0, Some(1))]);
    }

    /// No root to fold into: every hit stays as it is.
    #[test]
    fn hits_without_a_root_are_untouched() {
        let got = fold_helpers(&ranked(&[("a", None), ("b", None)]));
        assert_eq!(got, vec![row("a", 0, None), row("b", 1, None)]);
    }

    /// Two ways of one conversation are one row, at the place of the better one;
    /// it names the other, and what stood between them keeps its order.
    #[test]
    fn the_ways_of_a_conversation_are_one_row_at_the_place_of_the_best() {
        let hits = || {
            fold_helpers(&ranked(&[
                ("other", None),
                ("copy", None),
                ("third", None),
                ("first", None),
                ("last", None),
            ]))
        };
        let family = |sid: &str| match sid {
            "copy" => "first".to_string(),
            sid => sid.to_string(),
        };
        assert_eq!(
            fold_ways(hits(), family),
            vec![
                (row("other", 0, None), vec![]),
                (row("copy", 1, None), vec!["first".to_string()]),
                (row("third", 2, None), vec![]),
                (row("last", 4, None), vec![]),
            ]
        );
        // Conversations with one way stay as they are.
        let alone: Vec<FoldedRow> = fold_ways(hits(), str::to_string)
            .into_iter()
            .map(|(row, ways)| {
                assert!(ways.is_empty());
                row
            })
            .collect();
        assert_eq!(alone, hits());
    }
}

#[cfg(test)]
mod harness_csv_tests {
    use super::parse_harness_csv;

    /// OK1 — a csv of every closed-set member, INCLUDING `omp`, parses
    /// clean and every token survives: the regression this whole phase
    /// exists to fix was `?harness=omp` silently degrading to "no filter"
    /// (the token was dropped, not rejected) because `omp` wasn't yet a
    /// member of `kb_core::sessions::HARNESSES`. Now that it is, this pins
    /// that `omp` actually filters rather than vanishing from the set.
    #[test]
    fn every_closed_set_member_including_omp_survives_parsing() {
        let got = parse_harness_csv("claude,codex,opencode,grok,omp").unwrap();
        assert_eq!(got, vec!["claude", "codex", "opencode", "grok", "omp"]);
        // kimi support was removed: it is no longer a filter value.
        assert!(parse_harness_csv("kimi").is_err());
        // Single-token form too — the shape `?harness=omp` actually sends.
        assert_eq!(parse_harness_csv("omp").unwrap(), vec!["omp"]);
    }

    /// Absent-vs-empty stays "no filter": blank entries (including an
    /// entirely blank string) parse to an empty `Vec`, never an error.
    #[test]
    fn blank_and_empty_input_parses_to_no_filter() {
        assert_eq!(parse_harness_csv("").unwrap(), Vec::<String>::new());
        assert_eq!(parse_harness_csv(" , ,").unwrap(), Vec::<String>::new());
    }

    /// OK1 — an EXPLICITLY provided unknown token 400s (problem+json),
    /// rather than the old silent-drop-to-unfiltered behaviour. Mirrors the
    /// beat route's "unknown beat harness" error shape.
    #[test]
    fn unknown_explicit_token_400s_instead_of_silently_dropping() {
        let resp = parse_harness_csv("codex,bogus-harness").unwrap_err();
        assert_eq!(resp.status(), axum::http::StatusCode::BAD_REQUEST);
    }

    /// A known token alongside an unknown one still 400s the WHOLE
    /// request — never a partial "matched the known ones, dropped the
    /// rest" result, which would be just as silent a degrade as before.
    #[test]
    fn one_bad_token_rejects_the_whole_csv_even_with_good_tokens_present() {
        assert!(parse_harness_csv("claude,nope").is_err());
        assert!(parse_harness_csv("nope,claude").is_err());
    }
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct SessionsListResponse {
    pub sessions: Vec<SessionOut>,
    /// T5 — `started_at` of the last row in `sessions`. Absent when
    /// the page was empty OR shorter than the requested limit (no
    /// next page).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub next_cursor: Option<i64>,
    /// X1 — `artifact_id` of the last row; the compound half of the
    /// keyset cursor. Echoed back as `cursor_id` on the next request.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub next_cursor_id: Option<String>,
}

#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "SessionDetail")
)]
#[derive(Debug, Serialize)]
pub struct SessionDetailResponse {
    #[serde(flatten)]
    pub session: SessionOut,
    /// Lance artifact ids whose `kb_session` matches this session id.
    /// The full memory rows are served separately by
    /// `/api/sessions/{sid}/memories` — this list is a cheap "yes there
    /// are N memories, here are their ids" so the SPA can render
    /// nested-row affordances without a second request.
    pub memory_ids: Vec<String>,
    /// V0045/seg1 — the session ids of every part of this session's chain,
    /// in order (part 1 first), when it has more than one part. Absent for an
    /// ordinary session. Derived at read time; `kb sessions recover --chain`
    /// walks it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub segment_chain: Vec<String>,
    /// V0048 — handoff lineage, SURFACED never scored: the newest sessions
    /// (any kb) whose `continued_from` is this session. Absent when none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub continued_in: Vec<kb_core::sessions::card::SessionLink>,
    /// OL IDEA3 -- the newest 16 checks the capture's main transcript ran,
    /// oldest first, each flagged before or after the last edit. Absent when
    /// the capture has none (or is `not_extracted`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<SessionCheckOut>,
    /// OL IDEA3 -- basenames of counted edits the closing text never names
    /// (capped at 12; absent when none).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unnamed_edits: Vec<String>,
    /// OL IDEA3 -- the uncapped count behind `unnamed_edits`.
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub unnamed_edits_total: u32,
}

fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "SessionMemoryHit")
)]
#[derive(Debug, Serialize)]
pub struct MemoryHit {
    pub id: String,
    pub kb: String,
    pub title: String,
    pub path: String,
    pub source_relative: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub mtime_unix: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub kb_salience: Option<f32>,
    /// What a person reads of it. Absent when it is no memory any more, or its
    /// corpus did not answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub about: Option<MemoryAbout>,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct SessionMemoriesResponse {
    pub memories: Vec<MemoryHit>,
}

/// MI-W4.2c — one memory this session's `kb-recall` hook actually injected
/// (the PULL side, mirroring `MemoryHit`'s WRITE side above). Resolved from
/// the session's own `memory_recalls` ledger row (`memory_kb`/`memory_id`/
/// `turn_id`/`recalled_at`) plus a `get_by_ids` lookup into `memory_kb` for
/// display fields — a memory can be recalled from a DIFFERENT corpus than
/// the one capturing this session (invariant #28), so `title`/
/// `source_relative` are best-effort: `None` when that lookup fails (kb
/// unreachable/renamed, memory since hard-deleted) rather than dropping the
/// ledger row — the recall EVENT happened regardless of whether the memory
/// still resolves today.
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "SessionRecallHit")
)]
#[derive(Debug, Serialize)]
pub struct SessionRecallHit {
    pub kb: String,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub source_relative: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub turn_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub recalled_at: Option<i64>,
    /// CT-C5 (V0037) — did a LATER turn in this same session explicitly
    /// reference this memory (its id or title)? See
    /// `kb_core::sessions::view::DerivedRecall::used`'s doc comment for the
    /// exact definition (explicit reference only — an agent can act on a
    /// recalled fact without ever naming it, and that case reads as
    /// `false` here too). Display only, never a scoring input.
    pub used: bool,
    /// MR1 (V0040) — the hit's RANK in the pack that injected it, 1 = top.
    /// Absent when the capture's `kb-recall/1` marker carried no `pos=`
    /// (a pre-MR1 capture, a fallback-only parse, or a mangled value) —
    /// see `kb_core::sessions::view::DerivedRecall::pos` for why nothing
    /// infers one from the hit's position in the transcript. Display only,
    /// never a scoring input.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub pos: Option<u32>,
    /// What a person reads of it. Absent when it is no memory any more, or its
    /// corpus did not answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub about: Option<MemoryAbout>,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct SessionRecallsResponse {
    pub recalls: Vec<SessionRecallHit>,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct TouchesResponse {
    pub artifact_ids: Vec<String>,
    pub confidence: kb_core::sessions::TouchesConfidence,
    /// CT-A6 — same ids as `artifact_ids`, each tagged with the join-tier
    /// (`exact`|`fuzzy`) that found it. Additive: `artifact_ids` +
    /// aggregate `confidence` are unchanged, this just gives a consumer
    /// per-row precision instead of only a whole-scan rollup.
    pub artifacts: Vec<kb_core::sessions::TouchedArtifact>,
    /// TOUCHFIX — `true` only when the scan is still running after the bounded
    /// wait: the lists are then empty and the next request after the scan
    /// finishes is a cache hit. Absent (not `false`) on a completed answer, so
    /// completed responses are byte-identical to before.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub pending: Option<bool>,
}

/// `GET /api/sessions` — every memory-session row across every kb,
/// newest started_at first. One enrichment row per kb is joined with
/// its lance projection (for `title`) and the cross-kb memory counts
/// (for `memory_count`).
pub async fn list(
    State(state): State<Arc<KbHandles>>,
    Query(params): Query<ListParams>,
) -> Response {
    let limit = params.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    // W3.A — resolve `?project=` once
    // and parse `?substance=` once; both are threaded per-kb into SQL WHERE
    // (`sessions_list`) so the keyset cursor stays coherent (S-S1(b)).
    let rule = project_rule(&state).await;
    let project_filter = rule.filter(params.project.as_deref().unwrap_or_default());
    let mut substance: Vec<String> = params
        .substance
        .as_deref()
        .map(parse_substance_csv)
        .unwrap_or_default();
    let undistilled = flag_on(params.undistilled.as_deref());
    if undistilled {
        // Non-trivial in SQL (before LIMIT) so the keyset cursor stays
        // coherent; a NULL substance passes the non-empty filter (R4).
        substance = if substance.is_empty() {
            vec!["routine".to_string(), "substantive".to_string()]
        } else {
            substance
                .into_iter()
                .filter(|s| s != "trivial")
                .collect::<Vec<_>>()
        };
        if substance.is_empty() {
            // `?substance=trivial&undistilled=1` is the empty intersection.
            return Json(SessionsListResponse {
                sessions: Vec::new(),
                next_cursor: None,
                next_cursor_id: None,
            })
            .into_response();
        }
    }
    let harness: Vec<String> = match params.harness.as_deref().map(parse_harness_csv) {
        Some(Ok(h)) => h,
        Some(Err(resp)) => return resp,
        None => Vec::new(),
    };
    if let Err(resp) = parse_collapse(params.collapse.as_deref()) {
        return resp;
    }
    if let Err(resp) = parse_tree(params.tree.as_deref()) {
        return resp;
    }
    // Read once per request, so every page of a filtered walk sees one group.
    let only = match params.group.as_deref() {
        Some(id) => match crate::terminal::groups::sessions_of(&state, id).await {
            Ok(sids) => Some(sids),
            Err(resp) => return resp,
        },
        None => None,
    };
    if !undistilled && params.since.is_none() {
        let (out, had_more) = list_page(
            &state,
            &params,
            only.as_deref(),
            &rule,
            &project_filter,
            &substance,
            &harness,
            params.cursor,
            params.cursor_id.clone(),
            limit,
            false,
        )
        .await;
        let next = had_more
            .then(|| out.last().map(|s| (s.started_at, s.artifact_id.clone())))
            .flatten();
        return finish_list(out, next);
    }

    // v0.44 F10 — filtered walk. `commit_count > 0` and `memory_count = 0`
    // cannot be SQL WHEREs here (memory_count is a cross-kb lance count), so
    // walk the keyset pages and keep what passes until the page is full or
    // the walk is exhausted. The cursor handed back is the last row KEPT when
    // the page filled (rows after it in the same fetched page are rescanned
    // by the next call), or the last row SCANNED when the round budget ran
    // out first, so the next call never skips a row and never loops on a
    // run of dropped ones.
    const MAX_ROUNDS: usize = 40;
    let mut kept: Vec<SessionOut> = Vec::new();
    let mut cursor = params.cursor;
    let mut cursor_id = params.cursor_id.clone();
    let mut next: Option<(i64, String)> = None;
    let mut last_scanned: Option<(i64, String)> = None;
    'walk: for _ in 0..MAX_ROUNDS {
        let (page, had_more) = list_page(
            &state,
            &params,
            only.as_deref(),
            &rule,
            &project_filter,
            &substance,
            &harness,
            cursor,
            cursor_id.clone(),
            limit,
            undistilled,
        )
        .await;
        next = None;
        if page.is_empty() {
            break;
        }
        for s in page {
            last_scanned = Some((s.started_at, s.artifact_id.clone()));
            if params.since.is_some_and(|since| s.started_at < since) {
                next = None;
                break 'walk;
            }
            let keep = !undistilled || (s.commit_count > 0 && s.memory_count == 0);
            if keep {
                let key = (s.started_at, s.artifact_id.clone());
                kept.push(s);
                if kept.len() >= limit as usize {
                    // Unscanned rows of this page (if any) are re-served by
                    // the next call, which resumes after the last KEPT row.
                    next = Some(key);
                    break 'walk;
                }
            }
        }
        match &last_scanned {
            Some((at, id)) if had_more => {
                cursor = Some(*at);
                cursor_id = Some(id.clone());
                // Round budget spent before the page filled: resume after
                // the last row SCANNED so dropped rows are never rescanned.
                next = last_scanned.clone();
            }
            _ => break,
        }
    }
    finish_list(kept, next)
}

fn finish_list(out: Vec<SessionOut>, next: Option<(i64, String)>) -> Response {
    let (next_cursor, next_cursor_id) = match next {
        Some((at, id)) => (Some(at), Some(id)),
        None => (None, None),
    };
    Json(SessionsListResponse {
        sessions: out,
        next_cursor,
        next_cursor_id,
    })
    .into_response()
}

/// Session ids whose `memory_count` the page must fetch. After a write the
/// count costs a lance scan per corpus with documents, so
/// under `?undistilled=1` a row with no commits is skipped: the walk's keep
/// rule is `commit_count > 0 && memory_count == 0`, so such a row can never
/// survive and its count could not change the response. Every other listing
/// renders `memory_count` on each row and counts them all.
fn ids_needing_memory_count(rows: &[SessionOut], undistilled: bool) -> Vec<String> {
    rows.iter()
        .filter(|s| !undistilled || s.commit_count > 0)
        .map(|s| s.session_id.clone())
        .collect()
}

/// Observer for the session ids `list_page` asked the corpora to count
/// memories for. Empty in production (the hot path pays one `OnceLock::get`
/// and carries no state); a ROUTE-level test installs a sink with
/// [`set_memory_count_probe_sink`] to prove the `?undistilled=1` skip really
/// happens: the skipped rows are, by construction, never in the response, so
/// the response alone cannot tell "skipped" from "counted then filtered".
static MEMORY_COUNT_PROBE_SINK: std::sync::OnceLock<fn(&[String])> = std::sync::OnceLock::new();

/// Install the probe observer (first caller wins; later calls are no-ops).
pub fn set_memory_count_probe_sink(sink: fn(&[String])) {
    let _ = MEMORY_COUNT_PROBE_SINK.set(sink);
}

fn note_memory_count_probe(ids: &[String]) {
    if let Some(sink) = MEMORY_COUNT_PROBE_SINK.get() {
        sink(ids);
    }
}

/// One keyset page of the sessions list, cross-kb merged, truncated to
/// `limit`, with `memory_count` filled for the surviving rows. Returns
/// `(rows, had_more)`.
#[allow(clippy::too_many_arguments)]
async fn list_page(
    state: &Arc<KbHandles>,
    params: &ListParams,
    only: Option<&[String]>,
    rule: &ProjectRule,
    project_filter: &ProjectFilter,
    substance: &[String],
    harness: &[String],
    cursor: Option<i64>,
    cursor_id: Option<String>,
    limit: u32,
    undistilled: bool,
) -> (Vec<SessionOut>, bool) {
    // T5 — over-fetch per kb so the cross-kb merge can still serve a
    // full page even when one corpus dominates. Each per-kb fetch
    // honours the same `before` cursor so older pages stay coherent.
    let per_kb = limit.saturating_mul(2);
    // A3 — validated by `list` before this point; a malformed value can
    // only reach here through a future caller, where it reads as the
    // default (`collapsed`).
    let tree_collapsed = parse_tree(params.tree.as_deref()).unwrap_or(true);
    // V0045/seg1 — validated by `list` before this point; a malformed value
    // can only reach here through a future caller, where it reads as "off".
    // A group lists each logical session once.
    let collapse_logical =
        only.is_some() || parse_collapse(params.collapse.as_deref()).unwrap_or(false);
    // FF-D — fan out each kb's sessions_list concurrently (bounded,
    // submission-ordered), then flatten in BTreeMap order. Pure reads; the
    // deferred title/memory_count enrichment + final sort below are unchanged.
    // `title`/`memory_count` are display-only (NOT the cross-kb sort key
    // started_at/artifact_id) so they are deferred until after sort+truncate —
    // only the surviving page rows need them.
    let cursor_id = &cursor_id;
    let names = &state.session_names.seen();
    let named = &names.containing(params.q.as_deref().unwrap_or_default());
    let mut futs: Vec<super::CorpusFut<'_, Vec<SessionOut>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            let rows = match ctx
                .storage
                .sessions_list_of(
                    only.map(<[String]>::to_vec),
                    per_kb,
                    cursor,
                    cursor_id.clone(),
                    params.folder.clone(),
                    params.q.clone(),
                    named.clone(),
                    project_filter.clone(),
                    substance.to_vec(),
                    harness.to_vec(),
                    collapse_logical,
                    tree_collapsed,
                )
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!(kb = %kb_name, error = %e, "sessions_list failed");
                    return Vec::new();
                }
            };
            rows.into_iter()
                .map(|row| SessionOut::named(kb_name.as_str(), row, names))
                .collect()
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let mut out: Vec<SessionOut> = super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
        .collect();
    // Final cross-kb sort: newest-first by started_at, then by
    // artifact_id ASC for a deterministic tiebreak (matches the
    // sqlite ORDER BY inside each kb's `sessions_list`).
    out.sort_by(|a, b| {
        b.started_at
            .cmp(&a.started_at)
            .then_with(|| a.artifact_id.cmp(&b.artifact_id))
    });
    // T5 — truncate to the requested limit and compute the cursor.
    // The cursor is the last surfaced row's `started_at`, which the
    // next call passes back as `?cursor=`. When the over-fetch was
    // exhausted before hitting the limit there are no more pages →
    // `next_cursor: None`.
    let had_more = out.len() > limit as usize;
    out.truncate(limit as usize);
    out.iter_mut().for_each(|r| r.name_project(rule));
    annotate_segments(state, &mut out).await;
    annotate_child_counts(state, &mut out).await;
    crate::session_links::name_sessions(state, &mut out).await;
    // Second pass — the page is now fixed, so fill `memory_count` for the
    // surviving rows ONLY. Counts stay capture-independent (#11 — `kb_session`
    // is a doc column, not a capture row). `title` needs no per-row lance read:
    // it's the persisted V0017 column, projected by `SessionOut::from_row`
    // above (S4).
    let page_ids = ids_needing_memory_count(&out, undistilled);
    note_memory_count_probe(&page_ids);
    if !page_ids.is_empty() {
        let counts = memory_counts(state).await;
        let page_ids: std::collections::HashSet<String> = page_ids.into_iter().collect();
        for s in out.iter_mut().filter(|s| page_ids.contains(&s.session_id)) {
            s.memory_count = memories_of(&counts, &s.session_id);
        }
    }
    (out, had_more)
}

// ---------------------------------------------------------------------------
// v0.44 F10 — recall-hook coverage
// ---------------------------------------------------------------------------

pub(crate) const COVERAGE_DEFAULT_DAYS: u32 = kb_core::slo::RECALL_COVERAGE_DEFAULT_DAYS;
const COVERAGE_MAX_DAYS: u32 = kb_core::slo::RECALL_COVERAGE_MAX_DAYS;

#[derive(Debug, Deserialize, Default)]
pub struct RecallCoverageParams {
    /// Trailing window in days over the newest capture's `started_at`
    /// (default 7, clamped to 1..=365).
    pub days: Option<u32>,
}

/// One harness's (or the grand total's) recall-coverage tally.
#[derive(Debug, Serialize, PartialEq)]
pub struct RecallCoverageHarness {
    pub harness: String,
    /// Newest-capture MAIN sessions in the window. Every turn count and
    /// percentage below is over these only.
    pub sessions: u64,
    /// Subagent sessions recognised in the window (`root_session_id` set),
    /// a segmented one once. In no other number here.
    pub subagents: u64,
    /// `sessions.user_turns` summed.
    pub user_turns: u64,
    /// Distinct turns a capture parse found a memory injection on — the
    /// canonical "a recall happened" fact (M7).
    pub landed_turns: u64,
    /// Distinct live-serve instants no landed capture row covers: the hook
    /// answered but the harness's transcript never showed an injection.
    pub lost_turns: u64,
    /// `landed_turns / user_turns`, percent to one decimal; `null` when the
    /// window has no user turns. A FLOOR-style health read, not a target of
    /// 100: a turn with nothing relevant legitimately lands nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub landed_pct: Option<f64>,
    /// `lost_turns / (landed_turns + lost_turns)`, percent to one decimal;
    /// `null` when nothing was served or landed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lost_pct: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct RecallCoverageResponse {
    pub days: u32,
    pub since_unix: i64,
    /// Sessions skipped because the live registry still tracks them (not
    /// ended): capture lag would make their landed count read low.
    pub excluded_live: u64,
    pub harnesses: Vec<RecallCoverageHarness>,
    pub total: RecallCoverageHarness,
    /// Surfaced-never-scored: this read has no effect on recall ranking.
    pub note: &'static str,
}

fn pct1(num: u64, den: u64) -> Option<f64> {
    (den > 0).then(|| ((num as f64 / den as f64) * 1000.0).round() / 10.0)
}

fn coverage_entry(
    harness: &str,
    [sessions, u, l, x, subagents]: [u64; 5],
) -> RecallCoverageHarness {
    RecallCoverageHarness {
        harness: harness.to_string(),
        sessions,
        subagents,
        user_turns: u,
        landed_turns: l,
        lost_turns: x,
        landed_pct: pct1(l, u),
        lost_pct: pct1(x, l + x),
    }
}

/// Fold per-session rows into per-harness tallies (sorted by harness) plus a
/// grand total, skipping `live` sessions. Subagent rows are only counted
/// (`subagents`): the hooks serve memories to the main conversation, so their
/// turns would read as sessions that got none. Pure so the arithmetic is pinned
/// without a daemon. A session can appear in two kbs' rows only if both hold
/// a capture; the per-(harness) sums are then additive by design.
pub fn aggregate_recall_coverage(
    rows: &[kb_core::storage::sqlite::RecallCoverageRow],
    live: &std::collections::HashSet<String>,
) -> (Vec<RecallCoverageHarness>, RecallCoverageHarness, u64) {
    let mut by: std::collections::BTreeMap<String, [u64; 5]> = std::collections::BTreeMap::new();
    // V0045/seg1 — turn sums are per capture (a segmented session's parts
    // are disjoint slices, so they add), but a SESSION counts once however
    // many parts it has, and the live registry knows only the raw id. A row
    // whose `logical_id == session_id` (an ordinary session, or a chain's
    // part 1) always counts as itself — byte-identical to the pre-V0045
    // arithmetic, including the same session held by two kbs. A continuation
    // part counts only when no head row of its chain is in the window, and
    // then once per chain.
    let heads: std::collections::HashSet<&str> = rows
        .iter()
        .filter(|r| r.logical_id == r.session_id)
        .map(|r| r.logical_id.as_str())
        .collect();
    let mut counted: std::collections::HashSet<(&str, &str)> = std::collections::HashSet::new();
    let mut excluded = 0u64;
    for r in rows {
        let continuation = r.logical_id != r.session_id;
        let counts_as_session = !continuation
            || (!heads.contains(r.logical_id.as_str())
                && counted.insert((r.harness.as_str(), r.logical_id.as_str())));
        if r.is_subagent {
            let e = by.entry(r.harness.clone()).or_insert([0; 5]);
            e[4] += u64::from(counts_as_session);
            continue;
        }
        if live.contains(&r.logical_id) || live.contains(&r.session_id) {
            if counts_as_session {
                excluded += 1;
            }
            continue;
        }
        let e = by.entry(r.harness.clone()).or_insert([0; 5]);
        if counts_as_session {
            e[0] += 1;
        }
        e[1] += r.user_turns;
        e[2] += r.landed_turns;
        e[3] += r.lost_turns;
    }
    let mut tot = [0u64; 5];
    let harnesses: Vec<RecallCoverageHarness> = by
        .iter()
        .map(|(h, e)| {
            for (t, v) in tot.iter_mut().zip(e) {
                *t += v;
            }
            coverage_entry(h, *e)
        })
        .collect();
    let total = coverage_entry("all", tot);
    (harnesses, total, excluded)
}

/// Session ids the live registry still tracks (not finished, not presumed
/// ended): their capture may simply not have landed yet, so recall-coverage
/// surfaces (the route and the `recall_coverage_pct` SLO) exclude them.
pub(crate) fn live_session_ids(
    state: &KbHandles,
    now_unix: i64,
) -> std::collections::HashSet<String> {
    state
        .live_registry
        .snapshot(now_unix)
        .into_iter()
        .filter(|(_, st, _)| !matches!(st, LiveState::Finished | LiveState::PresumedEnded))
        .map(|(r, _, _)| r.session_id)
        .collect()
}

/// `GET /api/sessions/recall-coverage?days=7` — per harness, over the
/// trailing window and NEWEST captures of main sessions only (subagents are
/// counted apart): user turns vs turns where a
/// memory injection landed vs serves that never landed. Derived per request
/// from V0035/V0042 columns (no new table); sessions the live registry still
/// tracks are excluded (capture lag). Surfaced, never scored (#10).
pub async fn recall_coverage(
    State(state): State<Arc<KbHandles>>,
    Query(p): Query<RecallCoverageParams>,
) -> Response {
    let days = p
        .days
        .unwrap_or(COVERAGE_DEFAULT_DAYS)
        .clamp(1, COVERAGE_MAX_DAYS);
    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let since_unix = now_unix - i64::from(days) * 86_400;
    let mut futs: Vec<super::CorpusFut<'_, Vec<kb_core::storage::sqlite::RecallCoverageRow>>> =
        Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            ctx.storage
                .sessions_recall_coverage(since_unix)
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "sessions_recall_coverage failed");
                    Vec::new()
                })
        }));
    }
    let rows: Vec<_> = super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
        .collect();
    let live = live_session_ids(&state, now_unix);
    let (harnesses, total, excluded_live) = aggregate_recall_coverage(&rows, &live);
    Json(RecallCoverageResponse {
        days,
        since_unix,
        excluded_live,
        harnesses,
        total,
        note: "landed = turns with a captured memory injection; lost = serves no capture covers; a turn with no relevant memory legitimately lands nothing",
    })
    .into_response()
}

#[cfg(test)]
mod f10_tests {
    use super::*;
    use kb_core::storage::sqlite::RecallCoverageRow;

    fn row(sid: &str, h: &str, u: u64, l: u64, x: u64) -> RecallCoverageRow {
        RecallCoverageRow {
            session_id: sid.into(),
            logical_id: sid.into(),
            is_subagent: false,
            harness: h.into(),
            user_turns: u,
            landed_turns: l,
            lost_turns: x,
        }
    }

    /// The memory_count scan is skipped for rows the undistilled filter
    /// would drop on `commit_count` alone; ordinary listings count all rows.
    #[test]
    fn undistilled_counts_memories_only_for_rows_that_can_survive() {
        let out = |sid: &str, commits: u32| {
            SessionOut::from_row(
                "k",
                kb_core::storage::sqlite::SessionRow {
                    session_id: sid.into(),
                    commit_count: commits,
                    ..Default::default()
                },
            )
        };
        let rows = vec![out("with-commits", 2), out("no-commits", 0)];
        assert_eq!(
            ids_needing_memory_count(&rows, true),
            vec!["with-commits".to_string()]
        );
        assert_eq!(
            ids_needing_memory_count(&rows, false),
            vec!["with-commits".to_string(), "no-commits".to_string()],
            "a plain listing renders memory_count on every row"
        );
    }

    #[test]
    fn flag_on_accepts_only_truthy_spellings() {
        for on in ["1", "true", "TRUE", " yes "] {
            assert!(flag_on(Some(on)), "{on}");
        }
        for off in ["0", "false", "", "no", "undistilled"] {
            assert!(!flag_on(Some(off)), "{off}");
        }
        assert!(!flag_on(None));
    }

    /// Subagent transcripts never enter the headline: they are counted, a
    /// segmented one once, and a harness seen only through them still shows.
    #[test]
    fn recall_coverage_counts_subagents_apart() {
        let child = |sid: &str, logical: &str, h: &str| RecallCoverageRow {
            logical_id: logical.into(),
            is_subagent: true,
            ..row(sid, h, 7, 0, 2)
        };
        let rows = vec![
            row("main", "omp", 10, 9, 1),
            child("a", "a", "omp"),
            child("b", "b", "omp"),
            child("b-p02", "b", "omp"),
            child("c", "c", "codex"),
        ];
        let live: std::collections::HashSet<String> = ["a".to_string()].into();
        let (hs, total, excluded) = aggregate_recall_coverage(&rows, &live);
        assert_eq!(excluded, 0, "only main sessions are reported as excluded");
        assert_eq!(hs[0], coverage_entry("codex", [0, 0, 0, 0, 1]));
        assert_eq!(hs[1], coverage_entry("omp", [1, 10, 9, 1, 2]));
        assert_eq!(total, coverage_entry("all", [1, 10, 9, 1, 3]));
        assert_eq!(total.landed_pct, Some(90.0));
    }

    /// Per-harness tallies and the total add up, percentages are computed
    /// from the summed counts (not averaged), and a live session is excluded
    /// from every number and counted in `excluded_live`.
    #[test]
    fn recall_coverage_aggregates_per_harness_and_skips_live() {
        let rows = vec![
            row("s1", "claude", 10, 6, 1),
            row("s2", "claude", 10, 2, 0),
            row("s3", "codex", 5, 0, 3),
            row("live", "claude", 100, 0, 0),
        ];
        let live: std::collections::HashSet<String> = ["live".to_string()].into();
        let (hs, total, excluded) = aggregate_recall_coverage(&rows, &live);
        assert_eq!(excluded, 1);
        assert_eq!(hs.len(), 2);
        assert_eq!(hs[0], coverage_entry("claude", [2, 20, 8, 1, 0]));
        assert_eq!(hs[0].landed_pct, Some(40.0));
        assert_eq!(hs[1].harness, "codex");
        assert_eq!(hs[1].landed_pct, Some(0.0));
        assert_eq!(hs[1].lost_pct, Some(100.0));
        assert_eq!(total, coverage_entry("all", [3, 25, 8, 4, 0]));
        assert_eq!(total.landed_pct, Some(32.0));
    }

    #[test]
    fn recall_coverage_percentages_are_null_without_a_denominator() {
        let (hs, total, _) = aggregate_recall_coverage(
            &[row("s", "claude", 0, 0, 0)],
            &std::collections::HashSet::new(),
        );
        assert_eq!(hs[0].landed_pct, None);
        assert_eq!(hs[0].lost_pct, None);
        assert_eq!(total.landed_pct, None);
    }
}

/// One entry in the A1 folder facet.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct FolderOut {
    /// Full working-directory path — the value passed back as `?folder=`.
    pub folder: String,
    /// Display label (basename of the path).
    pub label: String,
    /// Sessions in this folder, summed across all corpora.
    pub count: u64,
    /// Most-recent session start in this folder (unix secs).
    pub latest: i64,
    /// P6 — earliest session start (the start of the project's span).
    pub earliest: i64,
    /// P6 — total files edited across the folder's sessions.
    pub edited_total: u64,
    /// P6 — total tokens across the folder's sessions.
    pub token_total: u64,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct SessionFoldersResponse {
    pub folders: Vec<FolderOut>,
}

/// `GET /api/sessions/folders` — the A1 folder facet: every distinct working
/// directory across all corpora with its session count + latest activity,
/// newest-active first. Counts for the same folder seen in multiple corpora
/// are summed. What a session copied of an older one is in the sums once.
pub async fn folders(State(state): State<Arc<KbHandles>>) -> impl IntoResponse {
    let twice = &crate::session_links::twice(&state).await;
    let mut futs: Vec<super::CorpusFut<'_, Vec<kb_core::storage::sqlite::FolderStats>>> =
        Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            let read = ctx.storage.sessions_folders(twice.clone()).await;
            read.unwrap_or_else(|e| {
                tracing::warn!(kb = %kb_name, error = %e, "sessions_folders failed");
                Vec::new()
            })
        }));
    }
    // Merge across corpora per distinct cwd: sum counts/edited/tokens, max
    // latest, min earliest.
    struct Agg {
        count: u64,
        latest: i64,
        earliest: i64,
        edited: u64,
        tokens: u64,
    }
    let mut by_folder: std::collections::BTreeMap<String, Agg> = std::collections::BTreeMap::new();
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    for s in super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
    {
        let e = by_folder.entry(s.cwd).or_insert(Agg {
            count: 0,
            latest: 0,
            earliest: i64::MAX,
            edited: 0,
            tokens: 0,
        });
        e.count += s.count as u64;
        e.latest = e.latest.max(s.latest);
        e.earliest = e.earliest.min(s.earliest);
        e.edited += s.edited_total as u64;
        e.tokens += s.token_total as u64;
    }
    let mut folders: Vec<FolderOut> = by_folder
        .into_iter()
        .map(|(folder, a)| {
            let label = folder
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or(&folder)
                .to_string();
            FolderOut {
                folder,
                label,
                count: a.count,
                latest: a.latest,
                earliest: if a.earliest == i64::MAX {
                    0
                } else {
                    a.earliest
                },
                edited_total: a.edited,
                token_total: a.tokens,
            }
        })
        .collect();
    // Newest-active first; basename tiebreak for determinism.
    folders.sort_by(|a, b| b.latest.cmp(&a.latest).then_with(|| a.label.cmp(&b.label)));
    Json(SessionFoldersResponse { folders })
}

// ---- W3.A/P4 — the projects facet -----------------------------------------

/// One project card (designs/projects.md P4/P6): a `[projects.*]` registry
/// entry OR an auto-project (`source: "derived"`), with its cross-corpus
/// rollup.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct ProjectOut {
    /// The value `?project=` accepts back: the registry id, or (for an
    /// auto-project) the slug of the repository, or the raw
    /// `COALESCE(project_key, cwd)` key of a folder that has none.
    pub project: String,
    pub label: String,
    /// `"registry" | "derived"`.
    pub source: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub kb: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub code_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub roots: Option<Vec<String>>,
    pub count: u64,
    pub latest: i64,
    pub earliest: i64,
    pub edited_total: u64,
    pub token_total: u64,
    pub commit_total: u64,
    pub error_sessions: u64,
    pub active_secs_total: i64,
    /// Harness label → session count, e.g. `{"claude": 40, "codex": 3}`.
    pub harness_mix: std::collections::BTreeMap<String, u64>,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct SessionsProjectsResponse {
    pub projects: Vec<ProjectOut>,
}

/// `GET /api/sessions/projects` (P4/P6) — one card per project as
/// [`ProjectRule`] names them: a declared `[projects.*]` entry, a repository
/// with all its working copies, or a folder that is neither. Federated (#28),
/// newest-capture scoped at the sqlite layer (#11). What a session copied of an
/// older one is in the sums once.
pub async fn projects(State(state): State<Arc<KbHandles>>) -> impl IntoResponse {
    let rule = project_rule(&state).await;
    let twice = &crate::session_links::twice(&state).await;
    let mut futs: Vec<super::CorpusFut<'_, Vec<ProjectStatsRow>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        let rule = rule.clone();
        futs.push(Box::pin(async move {
            ctx.storage
                .sessions_projects_stats(rule, twice.clone())
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "sessions_projects_stats failed");
                    Vec::new()
                })
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let mut by_id: std::collections::BTreeMap<String, ProjectStatsRow> =
        std::collections::BTreeMap::new();
    for row in super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
    {
        match by_id.entry(row.project.id.clone()) {
            Entry::Vacant(slot) => {
                slot.insert(row);
            }
            Entry::Occupied(mut held) => held.get_mut().add(row),
        }
    }

    let count = |n: i64| n.max(0) as u64;
    let mut projects: Vec<ProjectOut> = by_id
        .into_values()
        .map(|sum| {
            let def = rule.declared(&sum.project.id);
            let def = def.filter(|_| sum.project.source == "registry");
            ProjectOut {
                kb: def.and_then(|d| d.kb.clone()),
                code_url: def.and_then(|d| d.code_url.clone()),
                roots: def.map(|d| d.roots.clone()),
                project: sum.project.id,
                label: sum.project.label,
                source: sum.project.source,
                count: count(sum.count),
                latest: sum.latest,
                earliest: sum.earliest,
                edited_total: count(sum.edited_total),
                token_total: count(sum.token_total),
                commit_total: count(sum.commit_total),
                error_sessions: count(sum.error_sessions),
                active_secs_total: sum.active_secs_total,
                harness_mix: sum
                    .harness_mix
                    .into_iter()
                    .map(|(h, n)| (h, count(n)))
                    .collect(),
            }
        })
        .collect();
    // Newest-active first; label tiebreak for determinism.
    projects.sort_by(|a, b| b.latest.cmp(&a.latest).then_with(|| a.label.cmp(&b.label)));
    Json(SessionsProjectsResponse { projects })
}

// ---- R9 — research rollups + the activity funnel --------------------------

/// Basename of a working-directory path (the folder facet label).
fn folder_basename(cwd: &str) -> String {
    cwd.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(cwd)
        .to_string()
}

/// R9 — one `(kind, query)` research aggregate within a folder.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct ResearchRollupOut {
    pub kind: String,
    pub query: String,
    pub count: u64,
    pub sessions: u64,
}

/// R9 — a project folder + its top research queries.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct ResearchRollupFolderOut {
    pub folder: String,
    pub label: String,
    pub latest: i64,
    pub queries: Vec<ResearchRollupOut>,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct ResearchRollupResponse {
    pub folders: Vec<ResearchRollupFolderOut>,
}

#[derive(Debug, Deserialize, Default)]
pub struct RollupParams {
    pub folder: Option<String>,
    /// Restrict to one project, as in the sessions list.
    pub project: Option<String>,
    /// L1/F1 — csv over the triage enum (trivial|routine|substantive).
    pub substance: Option<String>,
    pub limit: Option<u32>,
}

const ROLLUP_DEFAULT_TOP_N: u32 = 5;
const ROLLUP_MAX_TOP_N: u32 = 50;

/// `GET /api/sessions/research-rollup?folder=&project=&limit=` (R9) — the top
/// research queries per project folder ("what has this project been
/// researching"), merged cross-corpus. Deterministic + LLM-free (#10): GROUP
/// BY over `session_research` joined to `sessions.cwd`. `?folder=` accepts
/// the full cwd or its basename; `?project=` is one project, as in the
/// sessions list — the two compose (AND) when both are given. Federated (#28).
pub async fn research_rollup(
    State(state): State<Arc<KbHandles>>,
    Query(p): Query<RollupParams>,
) -> impl IntoResponse {
    let top_n = p
        .limit
        .unwrap_or(ROLLUP_DEFAULT_TOP_N)
        .clamp(1, ROLLUP_MAX_TOP_N) as usize;
    let want_folder = p.folder.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let rule = project_rule(&state).await;
    let project_filter = rule.filter(p.project.as_deref().unwrap_or_default());
    let substance: Vec<String> = p
        .substance
        .as_deref()
        .map(|s| s.split(',').map(|x| x.to_string()).collect())
        .unwrap_or_default();

    let mut futs: Vec<super::CorpusFut<'_, Vec<kb_core::storage::sqlite::ResearchRollupRow>>> =
        Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        let substance_vec = substance.clone();
        let project = project_filter.clone();
        futs.push(Box::pin(async move {
            ctx.storage
                .sessions_research_rollup(project, substance_vec)
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "sessions_research_rollup failed");
                    Vec::new()
                })
        }));
    }
    // Merge cross-corpus: (cwd, kind, query) → (count, sessions, latest).
    type Key = (String, String, String);
    let mut merged: std::collections::BTreeMap<Key, (u64, u64, i64)> =
        std::collections::BTreeMap::new();
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    for r in super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
    {
        let e = merged.entry((r.cwd, r.kind, r.query)).or_insert((0, 0, 0));
        e.0 += r.count as u64;
        e.1 += r.sessions as u64;
        e.2 = e.2.max(r.latest);
    }
    // Group by folder; optional filter (full cwd/basename).
    let mut by_folder: std::collections::BTreeMap<String, (i64, Vec<ResearchRollupOut>)> =
        std::collections::BTreeMap::new();
    for ((cwd, kind, query), (count, sessions, latest)) in merged {
        if let Some(f) = want_folder {
            if cwd != f && folder_basename(&cwd) != f {
                continue;
            }
        }
        let entry = by_folder.entry(cwd).or_insert((0, Vec::new()));
        entry.0 = entry.0.max(latest);
        entry.1.push(ResearchRollupOut {
            kind,
            query,
            count,
            sessions,
        });
    }
    let mut folders: Vec<ResearchRollupFolderOut> = by_folder
        .into_iter()
        .map(|(folder, (latest, mut queries))| {
            // Top-N within the folder: count DESC, then query ASC.
            queries.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.query.cmp(&b.query)));
            queries.truncate(top_n);
            let label = folder_basename(&folder);
            ResearchRollupFolderOut {
                folder,
                label,
                latest,
                queries,
            }
        })
        .collect();
    folders.sort_by(|a, b| b.latest.cmp(&a.latest).then_with(|| a.label.cmp(&b.label)));
    Json(ResearchRollupResponse { folders })
}

/// R9 — one funnel stage's event + distinct-session counts.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct FunnelStageOut {
    pub stage: String,
    pub events: u64,
    pub sessions: u64,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct FunnelResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub folder: Option<String>,
    /// Ordered: searched → opened → edited → committed → commented.
    pub stages: Vec<FunnelStageOut>,
}

#[derive(Debug, Deserialize, Default)]
pub struct FunnelParams {
    pub folder: Option<String>,
    /// Restrict to one project, as in the sessions list,
    /// threaded into the SQL WHERE the same as `folder`. NOTE: the
    /// `commented` stage (below) is folder-scoped only — it loads review
    /// files per touched artifact via `session_files_in_folder`, which
    /// wasn't extended with a project axis this wave (a documented scope
    /// trim; `project=` alone still narrows the first four stages).
    pub project: Option<String>,
    /// L1/F1 — csv over the triage enum (trivial|routine|substantive).
    pub substance: Option<String>,
}

/// `GET /api/sessions/funnel?folder=&project=` (R9) — the activity funnel
/// searched → opened → edited → committed → commented, overall or per project.
/// Each stage carries total events + distinct sessions reaching it. The first
/// four stages are cheap cross-table COUNTs over the session_* tables; the
/// `commented` stage loads review files (#6). Deterministic + LLM-free (#10);
/// "detected, not ground truth" (the `opened` stage is a coarse signal).
pub async fn funnel(
    State(state): State<Arc<KbHandles>>,
    Query(p): Query<FunnelParams>,
) -> impl IntoResponse {
    let folder = p.folder.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let folder_owned = folder.map(|s| s.to_string());
    let rule = project_rule(&state).await;
    let project_filter = rule.filter(p.project.as_deref().unwrap_or_default());
    let substance: Vec<String> = p
        .substance
        .as_deref()
        .map(|s| s.split(',').map(|x| x.to_string()).collect())
        .unwrap_or_default();

    // a) the sqlite stages, summed across corpora.
    let folder_ref = &folder_owned;
    let project_ref = &project_filter;
    let substance_ref = &substance;
    let mut futs: Vec<super::CorpusFut<'_, kb_core::storage::sqlite::FunnelCounts>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        let substance_vec = substance_ref.clone();
        futs.push(Box::pin(async move {
            ctx.storage
                .sessions_funnel_counts(folder_ref.clone(), project_ref.clone(), substance_vec)
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "sessions_funnel_counts failed");
                    Default::default()
                })
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let agg = super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .fold(
            kb_core::storage::sqlite::FunnelCounts::default(),
            |mut a, c| {
                a.searched_events += c.searched_events;
                a.searched_sessions += c.searched_sessions;
                a.opened_events += c.opened_events;
                a.opened_sessions += c.opened_sessions;
                a.edited_events += c.edited_events;
                a.edited_sessions += c.edited_sessions;
                a.committed_events += c.committed_events;
                a.committed_sessions += c.committed_sessions;
                a
            },
        );

    // b) the commented stage from the review files.
    let (commented_events, commented_sessions) = funnel_commented(&state, &folder_owned).await;

    let stages = vec![
        FunnelStageOut {
            stage: "searched".into(),
            events: agg.searched_events as u64,
            sessions: agg.searched_sessions as u64,
        },
        FunnelStageOut {
            stage: "opened".into(),
            events: agg.opened_events as u64,
            sessions: agg.opened_sessions as u64,
        },
        FunnelStageOut {
            stage: "edited".into(),
            events: agg.edited_events as u64,
            sessions: agg.edited_sessions as u64,
        },
        FunnelStageOut {
            stage: "committed".into(),
            events: agg.committed_events as u64,
            sessions: agg.committed_sessions as u64,
        },
        FunnelStageOut {
            stage: "commented".into(),
            events: commented_events,
            sessions: commented_sessions,
        },
    ];
    Json(FunnelResponse {
        folder: folder_owned,
        stages,
    })
}

/// R9 — the funnel's `commented` stage: open comments on the in-corpus
/// artifacts a folder's sessions touched, and how many of those sessions
/// touched a commented artifact. Reuses the R5 review-load path (#6),
/// federated (#28).
async fn funnel_commented(state: &Arc<KbHandles>, folder: &Option<String>) -> (u64, u64) {
    let folder_ref = folder;
    let mut futs: Vec<super::CorpusFut<'_, Vec<(String, String, String)>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            ctx.storage
                .session_files_in_folder(folder_ref.clone())
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "session_files_in_folder failed");
                    Vec::new()
                })
        }));
    }
    // (kb, artifact_id) → the session ids that touched it.
    let mut by_artifact: std::collections::BTreeMap<
        (String, String),
        std::collections::BTreeSet<String>,
    > = std::collections::BTreeMap::new();
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    for (sid, kb, aid) in super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
    {
        by_artifact.entry((kb, aid)).or_default().insert(sid);
    }
    let by_artifact_ref = &by_artifact;
    let mut rfuts: Vec<super::CorpusFut<'_, (u64, std::collections::BTreeSet<String>)>> =
        Vec::new();
    for (kb_name, _ctx) in state.kbs.iter() {
        let review_dir = state.paths.kb_review_dir(kb_name);
        rfuts.push(Box::pin(async move {
            let mut events = 0u64;
            let mut sessions = std::collections::BTreeSet::new();
            for ((kb, aid), sids) in by_artifact_ref.iter() {
                if kb != kb_name.as_str() {
                    continue;
                }
                let Ok(Some(file)) = kb_core::review::load(&review_dir.join(format!("{aid}.json")))
                else {
                    continue;
                };
                // LEAK GUARD (agent-facing count) — this open count reaches
                // the agent as "events" on the session, so a private note
                // must not be counted: the count would otherwise prove one
                // exists. Public-only, no opt-in.
                let open = file
                    .visible(kb_core::review::Visibility::Public)
                    .into_iter()
                    .filter(|c| c.status == kb_core::review::CommentStatus::Open)
                    .count() as u64;
                if open > 0 {
                    events += open;
                    sessions.extend(sids.iter().cloned());
                }
            }
            (events, sessions)
        }));
    }
    let mut total_events = 0u64;
    let mut all_sessions: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    for (ev, sids) in super::buffered_join(rfuts, state.fanout_cap).await {
        total_events += ev;
        all_sessions.extend(sids);
    }
    (total_events, all_sessions.len() as u64)
}

// ─── W6 — the project ledger (moonshots M4) ────────────────────────────

/// Default/maximum window for `GET /api/sessions/ledger` — the ratified
/// shape (memo R12: "rides `project=` from day one"). A week by default; a
/// month is the ceiling (an e-ink-daycard-style glance, not a dashboard —
/// the non-goal fence M4 names explicitly).
const LEDGER_DEFAULT_DAYS: u32 = 7;
const LEDGER_MAX_DAYS: u32 = 31;
/// Upper bound on sessions scanned per kb — same reasoning + same number as
/// `THREAD_SCAN_CAP` (a personal corpus's 31-day window is well under this;
/// graceful truncation over an unbounded scan for the pathological case).
const LEDGER_SCAN_CAP: u32 = 2000;
/// Research topics kept per day — "top-3" (moonshots M4's exact wire shape).
const LEDGER_TOPICS_PER_DAY: usize = 3;

#[derive(Debug, Deserialize, Default)]
pub struct LedgerParams {
    /// One project, as in the sessions list.
    /// Absent = no project filter (every session in the window, across every
    /// project) — same "compose, don't require" posture as `funnel`/
    /// `research_rollup`.
    pub project: Option<String>,
    /// Trailing window size in UTC calendar days, INCLUSIVE of today.
    /// Clamped to `[1, LEDGER_MAX_DAYS]`; absent → `LEDGER_DEFAULT_DAYS`.
    pub days: Option<u32>,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct LedgerSessionOut {
    /// The session id (`SessionOut::id`) — the ledger's own stable handle,
    /// distinct from the underlying `artifact_id` (multi-capture, #11).
    pub sid: String,
    pub kb: String,
    pub display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub outcome: Option<String>,
    pub active_secs: i64,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct LedgerCommitOut {
    /// `"commit" | "push" | "tag"`.
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub subject: Option<String>,
    pub resolved: bool,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct LedgerDayOut {
    /// UTC calendar date, `YYYY-MM-DD`.
    pub date: String,
    /// Newest-first, same convention as every other sessions list.
    pub sessions: Vec<LedgerSessionOut>,
    pub commits: Vec<LedgerCommitOut>,
    pub decisions_count: u32,
    /// Up to `LEDGER_TOPICS_PER_DAY` research queries, ranked by frequency
    /// within the day (ties broken alphabetically — deterministic, #10).
    pub research_topics: Vec<String>,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize, Default)]
pub struct LedgerTotalsOut {
    pub sessions: u32,
    pub commits: u32,
    pub decisions: u32,
    pub active_secs: i64,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct LedgerResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub project: Option<String>,
    /// The resolved (clamped) window size — echoes what was actually
    /// applied, not the raw (possibly out-of-range) query param.
    pub days: u32,
    /// EXACTLY `days` entries, oldest first — every calendar day in the
    /// window is present even when empty (a complete, deterministic grid;
    /// the SPA/CLI never has to backfill gaps).
    pub days_out: Vec<LedgerDayOut>,
    pub totals: LedgerTotalsOut,
}

/// One session's ledger contribution, gathered inside its owning kb's
/// fan-out future (commits/decisions/research are per-session sqlite reads
/// on the SAME kb — no second fan-out layer needed, #28). `started_at` is
/// carried only for the newest-first sort within a day; it never reaches
/// the wire (see [`LedgerSessionOut`]).
struct LedgerSessionRow {
    date: String,
    started_at: i64,
    /// V0045/seg1 — `(kb, COALESCE(segment_of, session_id))`: the logical
    /// session, so `totals.sessions` counts a segmented session once while
    /// every part still lists as its own entry (commits/decisions/active
    /// seconds are per-part disjoint slices and simply add).
    logical: (String, String),
    session: LedgerSessionOut,
    commits: Vec<LedgerCommitOut>,
    decisions: u32,
    research: Vec<String>,
    /// Active seconds it only copied: in its own figure, not in the total.
    copied_secs: i64,
}

/// `GET /api/sessions/ledger?project=&days=` (moonshots M4) — a VIEW over
/// EXISTING primitives, the recorded daycard precedent
/// (`routes/daycard.rs`'s module doc: "a VIEW over EXISTING primitives...
/// deterministic given (corpus state, day)"): no new tables, no new
/// aggregation state. Groups the newest-capture-scoped (#11) sessions for
/// `project=` within the trailing `days=` UTC window by calendar day, each
/// day carrying its sessions (outcome + active time), the commits/decisions/
/// research those sessions produced. Federated (#28); a bare project=/days=
/// composition query, same posture as `funnel`/`research_rollup`. What a session
/// copied of an older one is that one's: a day and the totals have it once.
pub async fn ledger(
    State(state): State<Arc<KbHandles>>,
    Query(p): Query<LedgerParams>,
) -> impl IntoResponse {
    let days = p
        .days
        .unwrap_or(LEDGER_DEFAULT_DAYS)
        .clamp(1, LEDGER_MAX_DAYS);
    let rule = project_rule(&state).await;
    let project_filter = rule.filter(p.project.as_deref().unwrap_or_default());

    let today = chrono::Utc::now().date_naive();
    let start_date = today - chrono::Duration::days((days - 1) as i64);
    let window_start = start_date
        .and_hms_opt(0, 0, 0)
        .expect("valid midnight")
        .and_utc()
        .timestamp();

    let project_filter_ref = &project_filter;
    let known = crate::session_links::known(&state).await;
    let shares = &known.shares;
    let names = &state.session_names.seen();
    let mut futs: Vec<super::CorpusFut<'_, Vec<LedgerSessionRow>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            let rows = match ctx
                .storage
                .sessions_list(
                    LEDGER_SCAN_CAP,
                    None,
                    None,
                    None,
                    None,
                    project_filter_ref.clone(),
                    Vec::new(),
                    Vec::new(),
                )
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!(kb = %kb_name, error = %e, "sessions_list failed in ledger");
                    return Vec::new();
                }
            };
            // Collect in-window sessions first, then ONE batch call each for
            // commits/decisions/research (PSRV-1) — was 3×N serial awaits.
            // `sessions_list` is `ORDER BY started_at DESC` — the first row
            // older than the window means every remaining row is too
            // (`sessions_list_sorts_newest_first_with_id_tiebreak` pins it).
            let mut window_rows = Vec::new();
            for row in rows {
                if row.started_at < window_start {
                    break;
                }
                window_rows.push(row);
            }
            let session_ids: Vec<String> = window_rows
                .iter()
                .map(|r| r.session_id.clone())
                .collect();
            let mut commits_map = ctx
                .storage
                .session_commits_for_sessions(session_ids.clone())
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "session_commits_for_sessions failed in ledger");
                    Default::default()
                });
            let mut decisions_map = ctx
                .storage
                .session_decisions_for_sessions(session_ids.clone())
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "session_decisions_for_sessions failed in ledger");
                    Default::default()
                });
            let mut research_map = ctx
                .storage
                .session_research_for_sessions(session_ids)
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "session_research_for_sessions failed in ledger");
                    Default::default()
                });
            let mut out = Vec::with_capacity(window_rows.len());
            for row in window_rows {
                let date = chrono::DateTime::from_timestamp(row.started_at, 0)
                    .map(|dt| dt.date_naive().to_string())
                    .unwrap_or_default();
                let session_id = row.session_id.clone();
                let logical = (
                    kb_name.as_str().to_string(),
                    row.segment_of
                        .clone()
                        .unwrap_or_else(|| row.session_id.clone()),
                );
                let so = SessionOut::named(kb_name.as_str(), row, names);
                let commits = commits_map.remove(&session_id).unwrap_or_default();
                let commits = shares
                    .own_commits(&session_id, commits, commit_name)
                    .into_iter()
                    .map(|c| LedgerCommitOut {
                        kind: c.kind,
                        sha: c.sha,
                        subject: c.subject,
                        resolved: c.resolved,
                    })
                    .collect();
                let decisions = decisions_map
                    .remove(&session_id)
                    .map(|d| d.len() as u32)
                    .unwrap_or(0);
                let copied = shares.repeats(&session_id);
                let decisions = decisions.saturating_sub(copied.map_or(0, |c| c.decisions));
                let copied_secs = copied.map_or(0, |c| c.active_secs.min(so.active_secs));
                let research = research_map
                    .remove(&session_id)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|r| r.query)
                    .collect();
                out.push(LedgerSessionRow {
                    date,
                    started_at: so.started_at,
                    logical,
                    session: LedgerSessionOut {
                        sid: so.id,
                        kb: so.kb,
                        display_name: so.display_name,
                        outcome: so.outcome,
                        active_secs: so.active_secs,
                    },
                    commits,
                    decisions,
                    research,
                    copied_secs,
                });
            }
            out
        }));
    }

    // Pre-seed EVERY calendar day in the window (oldest-first) so the grid
    // is always exactly `days` entries — a day with no captures is empty,
    // not absent (the daycard determinism contract).
    type DayAcc = (
        Vec<(i64, LedgerSessionOut)>,
        Vec<LedgerCommitOut>,
        u32,
        Vec<String>,
    );
    let mut by_date: std::collections::BTreeMap<String, DayAcc> = std::collections::BTreeMap::new();
    for i in 0..days {
        let d = (start_date + chrono::Duration::days(i as i64)).to_string();
        by_date.insert(d, (Vec::new(), Vec::new(), 0, Vec::new()));
    }

    let mut logical_sessions: std::collections::BTreeSet<(String, String)> =
        std::collections::BTreeSet::new();
    let mut copied_secs = 0;
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    for row in super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
    {
        // A row's date can fall outside the pre-seeded grid only via clock
        // skew between `window_start`'s UTC-midnight truncation and a
        // session's own `started_at` — never in practice, but `entry(..).
        // or_default()` keeps this total rather than silently dropping data.
        logical_sessions.insert(row.logical);
        copied_secs += row.copied_secs;
        let entry = by_date.entry(row.date).or_default();
        entry.1.extend(row.commits);
        entry.2 += row.decisions;
        entry.3.extend(row.research);
        entry.0.push((row.started_at, row.session));
    }

    let mut totals = LedgerTotalsOut::default();
    let mut days_out = Vec::with_capacity(by_date.len());
    for (date, (mut sess_rows, commits, decisions_count, research)) in by_date {
        sess_rows.sort_by_key(|(started_at, _)| std::cmp::Reverse(*started_at)); // newest-first
        totals.commits += commits.len() as u32;
        totals.decisions += decisions_count;
        totals.active_secs += sess_rows.iter().map(|(_, s)| s.active_secs).sum::<i64>();
        days_out.push(LedgerDayOut {
            date,
            sessions: sess_rows.into_iter().map(|(_, s)| s).collect(),
            commits,
            decisions_count,
            research_topics: top_n_by_frequency(research, LEDGER_TOPICS_PER_DAY),
        });
    }

    // V0045/seg1 — a logical session counts once however many parts (and
    // days) it spans. For an unsegmented corpus every row is its own logical
    // session, so this equals the old per-row sum (a session id is unique
    // per kb in the newest-capture list).
    totals.sessions = logical_sessions.len() as u32;
    totals.active_secs -= copied_secs;

    Json(LedgerResponse {
        project: p.project,
        days,
        days_out,
        totals,
    })
}

/// By what a commit of a session is found again in what it copied.
pub(crate) fn commit_name(
    c: &kb_core::storage::sqlite::SessionCommitRow,
) -> (&str, Option<&str>, Option<&str>) {
    (c.kind.as_str(), c.sha.as_deref(), c.subject.as_deref())
}

/// Rank `items` by frequency (desc), ties broken alphabetically —
/// deterministic (#10) — and keep the top `n` distinct values.
fn top_n_by_frequency(items: Vec<String>, n: usize) -> Vec<String> {
    let mut counts: std::collections::BTreeMap<String, u32> = std::collections::BTreeMap::new();
    for item in items {
        *counts.entry(item).or_insert(0) += 1;
    }
    let mut ranked: Vec<(String, u32)> = counts.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked.into_iter().take(n).map(|(k, _)| k).collect()
}

#[cfg(test)]
mod ledger_tests {
    use super::top_n_by_frequency;

    // W6 (moonshots M4) — `routes/sessions.rs` has no existing test harness
    // (every other aggregate route here — funnel/research_rollup/threads —
    // is validated only via e2e, consistent with the rest of this file); the
    // one genuinely pure, easily-unit-tested piece of the ledger route is
    // its research-topics ranking, so that's what gets covered here rather
    // than introducing a bespoke axum-state test harness for one route.
    #[test]
    fn ranks_by_frequency_then_alphabetically() {
        let items = vec!["b", "a", "b", "c", "a", "a"]
            .into_iter()
            .map(String::from)
            .collect();
        // a:3, b:2, c:1 — top 2 = [a, b].
        assert_eq!(
            top_n_by_frequency(items, 2),
            vec!["a".to_string(), "b".to_string()]
        );
    }

    #[test]
    fn ties_break_alphabetically_deterministic() {
        let items = vec!["z", "a", "m"].into_iter().map(String::from).collect();
        assert_eq!(
            top_n_by_frequency(items, 3),
            vec!["a".to_string(), "m".to_string(), "z".to_string()]
        );
    }

    #[test]
    fn caps_at_n_even_with_more_distinct_values() {
        let items = vec!["a", "b", "c", "d"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(top_n_by_frequency(items, 3).len(), 3);
    }
}

/// A6 — `GET /api/sessions/work` (kb-session-work/1): sessions grouped
/// into pieces of work by a FIXED ladder of named terms
/// (`kb_core::sessions::work::TERMS`). A pure VIEW over existing
/// primitives — the daycard/ledger precedent: no new tables, nothing
/// persisted, derived per request. Newest-capture-scoped (#11),
/// federated (#28). Recency order only; no score, rank, weight,
/// confidence or relevance anywhere on the wire.
const WORK_DEFAULT_DAYS: i64 = 7;
const WORK_MAX_DAYS: i64 = 90;
const WORK_DEFAULT_LIMIT: u32 = 50;
const WORK_SCAN_CAP: u32 = 2000;
/// Distinct slate slugs read per work request (structure only).
const WORK_SLATE_CAP: usize = 8;

/// One per-kb scanned row for the work route: the session row plus its
/// job ulids, and whether that kb hit the scan cap.
type WorkScanned = (
    String,
    Vec<(kb_core::storage::sqlite::SessionRow, Vec<String>)>,
    bool,
);

#[derive(Debug, Deserialize)]
pub struct WorkParams {
    pub project: Option<String>,
    pub since: Option<i64>,
    pub limit: Option<u32>,
}

/// The single place that clamps the `since`/`limit` params: `since`
/// defaults to now-minus-`WORK_DEFAULT_DAYS` and never reaches further back
/// than now-minus-`WORK_MAX_DAYS`; `limit` defaults to 50 and clamps into
/// [1, 200]. Pure so the clamping is unit-testable without a handler.
fn work_params_clamp(p: &WorkParams, now: i64) -> (i64, u32) {
    let since = p
        .since
        .unwrap_or(now - WORK_DEFAULT_DAYS * 86_400)
        .max(now - WORK_MAX_DAYS * 86_400);
    let limit = p.limit.unwrap_or(WORK_DEFAULT_LIMIT).clamp(1, 200);
    (since, limit)
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct WorkResponse {
    pub schema: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub project: Option<String>,
    pub since: i64,
    pub scan_capped: bool,
    pub truncated: bool,
    pub groups: Vec<WorkGroupOut>,
    pub skipped: Vec<WorkSkippedOut>,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct WorkGroupOut {
    pub key: String,
    pub term: &'static str,
    pub terms: Vec<String>,
    pub started_at: i64,
    pub last_activity: i64,
    pub members: Vec<WorkMemberOut>,
    pub members_total: u32,
    pub counts: WorkCountsOut,
    // How many ways the conversation in it has, from two on.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub ways: Option<u32>,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct WorkMemberOut {
    pub kb: String,
    pub session_id: String,
    pub role: &'static str,
    pub via: &'static str,
    pub started_at: i64,
    pub ended_at: i64,
    pub harness: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub title: Option<String>,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct WorkCountsOut {
    pub logical_sessions: u32,
    pub subagents: u32,
    pub parts: u32,
    pub active_secs: i64,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct WorkSkippedOut {
    pub term: String,
    pub reason: String,
    pub detail: String,
}

/// The core → wire mapping, in one place so the golden test pins the
/// route's own mapping (field set, `terms` order, JSON shape).
pub fn work_outcome_to_response(
    outcome: kb_core::sessions::work::WorkOutcome,
    project: Option<String>,
    since: i64,
    scan_capped: bool,
    limit: u32,
) -> WorkResponse {
    let total = outcome.groups.len();
    let groups: Vec<WorkGroupOut> = outcome
        .groups
        .into_iter()
        .take(limit as usize)
        .map(|g| WorkGroupOut {
            key: g.key,
            term: g.term,
            terms: g.terms.iter().map(|t| (*t).to_string()).collect(),
            started_at: g.started_at,
            last_activity: g.last_activity,
            members: g
                .members
                .into_iter()
                .map(|m| WorkMemberOut {
                    kb: m.kb,
                    session_id: m.session_id,
                    role: m.role,
                    via: m.via,
                    started_at: m.started_at,
                    ended_at: m.ended_at,
                    harness: m.harness,
                    title: m.title,
                })
                .collect(),
            members_total: g.members_total,
            counts: WorkCountsOut {
                logical_sessions: g.counts.logical_sessions,
                subagents: g.counts.subagents,
                parts: g.counts.parts,
                active_secs: g.counts.active_secs,
            },
            ways: None,
        })
        .collect();
    WorkResponse {
        schema: "kb-session-work/1",
        project,
        since,
        scan_capped,
        truncated: total > groups.len(),
        groups,
        skipped: outcome
            .skipped
            .into_iter()
            .map(|s| WorkSkippedOut {
                term: s.term,
                reason: s.reason,
                detail: s.detail,
            })
            .collect(),
    }
}

/// Derive slate-takeover edges from slate STRUCTURE only — never from a
/// post's `line`, `body`, `topic` or `subject`. A `take` post replying
/// (`re == Some(n)`) to a `take`/`hand` post, both carrying a provenance
/// `session_id`, and the two ids differing, yields one `[TakeEdge]`.
/// Text fields are never read or emitted.
pub fn take_edges_from_posts(
    slug: &str,
    posts: &[kb_core::slate::Post],
) -> Vec<kb_core::sessions::work::TakeEdge> {
    let by_seq: std::collections::HashMap<u64, &kb_core::slate::Post> =
        posts.iter().map(|p| (p.seq, p)).collect();
    let mut edges: Vec<kb_core::sessions::work::TakeEdge> = Vec::new();
    for post in posts {
        if post.kind != kb_core::slate::Kind::Take {
            continue;
        }
        let Some(n) = post.re else { continue };
        let Some(target) = by_seq.get(&n) else {
            continue;
        };
        if !matches!(
            target.kind,
            kb_core::slate::Kind::Take | kb_core::slate::Kind::Hand
        ) {
            continue;
        }
        let (Some(to), Some(from)) = (
            post.prov.session_id.as_deref(),
            target.prov.session_id.as_deref(),
        ) else {
            continue;
        };
        if from == to {
            continue;
        }
        edges.push(kb_core::sessions::work::TakeEdge {
            slug: slug.to_string(),
            from_session: from.to_string(),
            to_session: to.to_string(),
        });
    }
    edges
}

/// `GET /api/sessions/work?project=&since=&limit=` — pieces of work by
/// the named ladder (see the module note above). Modelled on `ledger`:
/// same `auth_bearer` tree posture, same fan-out, same drop-on-error
/// posture (#28). No new admission rule (#4), no SSE kind (#24).
pub async fn work(
    State(state): State<Arc<KbHandles>>,
    Query(p): Query<WorkParams>,
) -> impl IntoResponse {
    let now = chrono::Utc::now().timestamp();
    let (since, limit) = work_params_clamp(&p, now);
    let rule = project_rule(&state).await;
    let project_filter = rule.filter(p.project.as_deref().unwrap_or_default());

    // One scanned row per kb: (row fields, job ulids, project slug).
    // `sessions_list` is `started_at DESC` — break at the first row older
    let project_filter_ref = &project_filter;
    let mut futs: Vec<super::CorpusFut<'_, WorkScanned>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            let rows = match ctx
                .storage
                .sessions_list(
                    WORK_SCAN_CAP,
                    None,
                    None,
                    None,
                    None,
                    project_filter_ref.clone(),
                    Vec::new(),
                    Vec::new(),
                )
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!(kb = %kb_name, error = %e, "sessions_list failed in work");
                    return (kb_name.as_str().to_string(), Vec::new(), false);
                }
            };
            let scan_capped = rows.len() as u32 == WORK_SCAN_CAP;
            let mut window_rows = Vec::new();
            for row in rows {
                if row.started_at < since {
                    break;
                }
                window_rows.push(row);
            }
            let session_ids: Vec<String> = window_rows
                .iter()
                .map(|r| r.session_id.clone())
                .collect();
            // Job ulids: one batch research read per kb (ledger pattern);
            // keep `grok_job` rows only, the ulid being the row's `query`.
            let research_map = ctx
                .storage
                .session_research_for_sessions(session_ids)
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "session_research_for_sessions failed in work");
                    Default::default()
                });
            let mut out = Vec::with_capacity(window_rows.len());
            for row in window_rows {
                let ulids: Vec<String> = research_map
                    .get(&row.session_id)
                    .map(|rs| {
                        rs.iter()
                            .filter(|r| r.kind == "grok_job")
                            .map(|r| r.query.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                out.push((row, ulids));
            }
            (kb_name.as_str().to_string(), out, scan_capped)
        }));
    }

    let mut scanned: Vec<(String, kb_core::storage::sqlite::SessionRow, Vec<String>)> = Vec::new();
    let mut scan_capped = false;
    let names = &state.session_names.seen();
    for (kb, per_kb, capped) in super::buffered_join(futs, state.fanout_cap).await {
        scan_capped |= capped;
        for (mut row, ulids) in per_kb {
            names.put_on(&mut row);
            scanned.push((kb.clone(), row, ulids));
        }
    }

    // Slate takeover edges: distinct non-empty project slugs of the
    // scanned rows, capped and sorted; structure only, read inside
    // `spawn_blocking` (slate file reads are blocking FS I/O).
    let mut slugs: Vec<String> = scanned
        .iter()
        .filter_map(|(_, row, _)| row.project_slug.clone())
        .filter(|s| !s.is_empty())
        .collect();
    slugs.sort();
    slugs.dedup();
    slugs.truncate(WORK_SLATE_CAP);
    let paths = state.paths.clone();
    let slate_posts: Vec<(String, Vec<kb_core::slate::Post>)> =
        tokio::task::spawn_blocking(move || {
            let mut out = Vec::new();
            for slug in slugs {
                let parsed = kb_core::slate::SlateSlug::new(slug.clone());
                let Ok(parsed) = parsed else { continue };
                if let Ok(posts) = crate::routes::slates::load_posts(&paths, &parsed) {
                    out.push((slug, posts));
                }
            }
            out
        })
        .await
        .unwrap_or_default();
    let mut takes: Vec<kb_core::sessions::work::TakeEdge> = Vec::new();
    for (slug, posts) in &slate_posts {
        takes.extend(take_edges_from_posts(slug, posts));
    }

    let known = crate::session_links::known(&state).await;
    // Row → core input. What a session copied is time of the older one.
    // Member titles use the sessions display-name
    // ladder (`display_name_of`, the same one `SessionOut::from_row`
    // uses): persisted title, then first user prompt, then
    // `session <8>`. Every member keeps a title, so the SPA never has
    // to fall back to a raw id.
    let work_sessions: Vec<kb_core::sessions::work::WorkSession> = scanned
        .into_iter()
        .map(|(kb, row, ulids)| kb_core::sessions::work::WorkSession {
            kb,
            session_id: row.session_id.clone(),
            segment_of: row.segment_of.clone(),
            root_session_id: row.root_session_id.clone(),
            parent_session_id: row.parent_session_id.clone(),
            started_at: row.started_at,
            ended_at: row.ended_at,
            active_secs: {
                let copied = known.shares.repeats(&row.session_id);
                row.active_secs - copied.map_or(0, |c| c.active_secs.min(row.active_secs))
            },
            harness: row.harness.clone(),
            cwd: row.cwd.clone(),
            title: Some(display_name_of(
                row.title.as_deref(),
                row.first_user_prompt.as_deref(),
                &row.session_id,
            )),
            job_ulids: ulids,
        })
        .collect();

    let links = known.work_links();
    let outcome = kb_core::sessions::work::group_work(&work_sessions, &takes, &links);
    let mut reply = work_outcome_to_response(outcome, p.project.clone(), since, scan_capped, limit);
    for group in &mut reply.groups {
        let ids = group.members.iter().map(|m| m.session_id.as_str());
        let ways = ids.filter_map(|id| known.of_family(id).way_count);
        group.ways = ways.max();
    }
    Json(reply)
}

#[cfg(test)]
mod work_tests {
    use super::{take_edges_from_posts, work_outcome_to_response, work_params_clamp, WorkParams};
    use kb_core::sessions::work::{
        group_work, SkippedTerm, TakeEdge, WorkCounts, WorkGroup, WorkMember, WorkOutcome,
        WorkSession,
    };

    fn params(since: Option<i64>, limit: Option<u32>) -> WorkParams {
        WorkParams {
            project: None,
            since,
            limit,
        }
    }

    #[test]
    fn work_params_clamp_since_and_limit() {
        let now = 1_800_000_000;
        // Defaults: now-7d, 50.
        let (since, limit) = work_params_clamp(&params(None, None), now);
        assert_eq!(since, now - 7 * 86_400);
        assert_eq!(limit, 50);
        // since older than 90d clamps to now-90d.
        let (since, _) = work_params_clamp(&params(Some(0), None), now);
        assert_eq!(since, now - 90 * 86_400);
        // limit clamps into [1, 200].
        let (_, limit) = work_params_clamp(&params(None, Some(0)), now);
        assert_eq!(limit, 1);
        let (_, limit) = work_params_clamp(&params(None, Some(500)), now);
        assert_eq!(limit, 200);
        let (_, limit) = work_params_clamp(&params(None, Some(10)), now);
        assert_eq!(limit, 10);
    }

    #[test]
    fn work_wire_golden() {
        let outcome = WorkOutcome {
            groups: vec![WorkGroup {
                key: "smoke:root-x".into(),
                term: "tree",
                terms: vec!["tree", "cwd_time"],
                members: vec![WorkMember {
                    kb: "smoke".into(),
                    session_id: "root-x".into(),
                    role: "root",
                    via: "tree",
                    started_at: 100,
                    ended_at: 500,
                    harness: "omp".into(),
                    title: Some("Root work".into()),
                }],
                members_total: 1,
                counts: WorkCounts {
                    logical_sessions: 1,
                    subagents: 0,
                    parts: 1,
                    active_secs: 400,
                },
                started_at: 100,
                last_activity: 500,
            }],
            skipped: vec![SkippedTerm {
                term: "job".into(),
                reason: "fanout_cap".into(),
                detail: "ulid-big on 51 sessions".into(),
            }],
        };
        let resp = work_outcome_to_response(outcome, Some("smoke".into()), 50, false, 50);
        let v = serde_json::to_value(&resp).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "schema": "kb-session-work/1",
                "project": "smoke",
                "since": 50,
                "scan_capped": false,
                "truncated": false,
                "groups": [{
                    "key": "smoke:root-x",
                    "term": "tree",
                    "terms": ["tree", "cwd_time"],
                    "started_at": 100,
                    "last_activity": 500,
                    "members": [{
                        "kb": "smoke",
                        "session_id": "root-x",
                        "role": "root",
                        "via": "tree",
                        "started_at": 100,
                        "ended_at": 500,
                        "harness": "omp",
                        "title": "Root work",
                    }],
                    "members_total": 1,
                    "counts": {"logical_sessions": 1, "subagents": 0, "parts": 1, "active_secs": 400},
                }],
                "skipped": [{
                    "term": "job",
                    "reason": "fanout_cap",
                    "detail": "ulid-big on 51 sessions",
                }],
            })
        );
        // The wire carries no scoring vocabulary.
        let text = serde_json::to_string(&resp).unwrap();
        for banned in ["score", "rank", "weight", "confidence", "relevance"] {
            assert!(!text.contains(banned), "wire contains `{banned}`: {text}");
        }
        // Key-set assertion: no score-like key anywhere in the structure.
        fn keys(v: &serde_json::Value, out: &mut Vec<String>) {
            if let serde_json::Value::Object(m) = v {
                for (k, val) in m {
                    out.push(k.clone());
                    keys(val, out);
                }
            } else if let serde_json::Value::Array(a) = v {
                for item in a {
                    keys(item, out);
                }
            }
        }
        let mut all_keys = Vec::new();
        keys(&v, &mut all_keys);
        for k in &all_keys {
            for banned in ["score", "rank", "weight", "confidence", "relevance"] {
                assert!(!k.contains(banned), "key `{k}` contains `{banned}`");
            }
        }
    }

    fn post(
        seq: u64,
        kind: kb_core::slate::Kind,
        re: Option<u64>,
        sid: &str,
        line: &str,
    ) -> kb_core::slate::Post {
        kb_core::slate::Post {
            seq,
            id: format!("e_{seq:012}"),
            at: seq as i64,
            kind,
            line: line.to_string(),
            body: None,
            topic: None,
            subject: None,
            refs: Vec::new(),
            re,
            supersedes: None,
            pin: None,
            anyway: false,
            over: None,
            abandoned: None,
            failed: None,
            to: None,
            prov: kb_core::slate::Prov {
                harness: "omp".into(),
                session_id: Some(sid.to_string()),
                model: None,
                ..Default::default()
            },
            carried: None,
        }
    }

    #[test]
    fn work_takes_edges_from_slate_structure_only() {
        use kb_core::slate::{parse_ledger, to_ledger_line, Kind};
        // Build a ledger through the crate's own serializer/parser.
        let posts = [
            post(1, Kind::Take, None, "sess-a", "LEAK-MARKER take"),
            post(
                2,
                Kind::Take,
                Some(1),
                "sess-b",
                "takeover body LEAK-MARKER",
            ),
            post(3, Kind::Hand, None, "sess-c", "hand LEAK-MARKER"),
            post(4, Kind::Take, Some(3), "sess-d", "takes over the hand"),
            post(5, Kind::Take, Some(2), "sess-b", "self-take is ignored"),
        ];
        let ledger = posts
            .iter()
            .map(|p| to_ledger_line(p).unwrap())
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        let parsed = parse_ledger(&ledger).unwrap();
        let edges = take_edges_from_posts("proj", &parsed);
        assert_eq!(edges.len(), 2, "{edges:?}");
        assert!(
            edges.contains(&TakeEdge {
                slug: "proj".into(),
                from_session: "sess-a".into(),
                to_session: "sess-b".into(),
            }),
            "{edges:?}"
        );
        assert!(
            edges.contains(&TakeEdge {
                slug: "proj".into(),
                from_session: "sess-c".into(),
                to_session: "sess-d".into(),
            }),
            "{edges:?}"
        );
        // No slate text ever reaches the serialized response: run the same
        // edges through the wire mapping and assert the marker is absent.
        let sessions = vec![
            WorkSession {
                kb: "smoke".into(),
                session_id: "sess-a".into(),
                segment_of: None,
                root_session_id: None,
                parent_session_id: None,
                started_at: 100,
                ended_at: 200,
                active_secs: 100,
                harness: "omp".into(),
                cwd: None,
                title: None,
                job_ulids: Vec::new(),
            },
            WorkSession {
                kb: "smoke".into(),
                session_id: "sess-b".into(),
                segment_of: None,
                root_session_id: None,
                parent_session_id: None,
                started_at: 300,
                ended_at: 400,
                active_secs: 100,
                harness: "omp".into(),
                cwd: None,
                title: None,
                job_ulids: Vec::new(),
            },
        ];
        let outcome = group_work(&sessions, &edges, &[]);
        let resp = work_outcome_to_response(outcome, None, 0, false, 50);
        let text = serde_json::to_string(&resp).unwrap();
        assert!(!text.contains("LEAK-MARKER"), "slate text leaked: {text}");
        assert!(!text.contains("takeover body"), "slate text leaked: {text}");
    }
    #[test]
    fn work_member_titles_use_display_name_ladder() {
        // Unit pin of the sessions-wide ladder itself. The route mapping
        // is pinned end-to-end by `sessions_work_member_titles_fall_back_
        // through_display_name_ladder` (tests/end_to_end.rs).
        use super::display_name_of;
        assert_eq!(display_name_of(Some("T"), Some("P"), "sid-12345678"), "T");
        assert_eq!(display_name_of(Some("  "), Some("P"), "sid-12345678"), "P");
        assert_eq!(display_name_of(None, Some("P"), "sid-12345678"), "P");
        assert_eq!(
            display_name_of(None, None, "sid-12345678"),
            "session sid-1234"
        );
    }
}

/// A narrative thread (P7) — a run of sessions in one folder that form a
/// continued effort (no gap larger than `THREAD_GAP_SECS`). Read-only +
/// deterministic; auto-clustered, a suggestion not a stored entity.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct ThreadOut {
    /// Full working-directory path.
    pub folder: String,
    /// Display label (basename of `folder`).
    pub label: String,
    /// Representative title — the newest session's display name.
    pub title: String,
    pub count: u64,
    /// Span: earliest start … latest end (unix secs).
    pub started_at: i64,
    pub ended_at: i64,
    /// The thread's sessions, newest-first.
    pub sessions: Vec<SessionOut>,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct ThreadsResponse {
    pub threads: Vec<ThreadOut>,
}

/// Upper bound on sessions scanned per kb when clustering threads. Generous;
/// a corpus with more sessions than this simply clusters its newest window.
const THREAD_SCAN_CAP: u32 = 1000;

/// `GET /api/sessions/threads` — sessions clustered into continued-effort
/// threads (P7): grouped by folder, then split on time gaps. Newest thread
/// first. Deterministic, LLM-free.
pub async fn threads(State(state): State<Arc<KbHandles>>) -> impl IntoResponse {
    // Gather all sessions (bounded), as SessionOut, across corpora.
    let names = &state.session_names.seen();
    let mut futs: Vec<super::CorpusFut<'_, Vec<SessionOut>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            ctx.storage
                .sessions_list(
                    THREAD_SCAN_CAP,
                    None,
                    None,
                    None,
                    None,
                    Default::default(),
                    Vec::new(),
                    Vec::new(),
                )
                .await
                .map(|rows| {
                    rows.into_iter()
                        .map(|r| SessionOut::named(kb_name.as_str(), r, names))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "sessions_list failed in threads");
                    Vec::new()
                })
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let mut all: Vec<SessionOut> = super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
        .collect();
    // Every serialized row carries `child_count` (same derivation as the
    // list and detail routes) — `from_row` leaves it at 0, so annotate
    // before clustering, exactly like `list_page`/`get` do.
    annotate_child_counts(&state, &mut all).await;
    crate::session_links::name_sessions(&state, &mut all).await;
    Json(ThreadsResponse {
        threads: cluster_threads(all),
    })
}
/// Cluster sessions into threads: group by `cwd`, sort each group ascending,
/// split on gaps via `kb_core::sessions::thread_boundaries`, emit newest-first.
fn cluster_threads(sessions: Vec<SessionOut>) -> Vec<ThreadOut> {
    let mut by_folder: std::collections::BTreeMap<String, Vec<SessionOut>> =
        std::collections::BTreeMap::new();
    for s in sessions {
        if let Some(cwd) = s.cwd.clone() {
            by_folder.entry(cwd).or_default().push(s);
        }
    }
    let mut threads: Vec<ThreadOut> = Vec::new();
    for (folder, mut group) in by_folder {
        group.sort_by_key(|s| s.started_at); // ascending for the gap walk
        let spans: Vec<(i64, i64)> = group.iter().map(|s| (s.started_at, s.ended_at)).collect();
        let bounds: std::collections::BTreeSet<usize> =
            kb_core::sessions::thread_boundaries(&spans, kb_core::sessions::THREAD_GAP_SECS)
                .into_iter()
                .collect();
        // Walk the ascending group, starting a new run at each boundary index.
        let mut run: Vec<SessionOut> = Vec::new();
        for (i, s) in group.into_iter().enumerate() {
            if bounds.contains(&i) && !run.is_empty() {
                threads.push(make_thread(&folder, std::mem::take(&mut run)));
            }
            run.push(s);
        }
        if !run.is_empty() {
            threads.push(make_thread(&folder, run));
        }
    }
    threads.sort_by(|a, b| {
        b.ended_at
            .cmp(&a.ended_at)
            .then_with(|| a.folder.cmp(&b.folder))
    });
    threads
}

/// Build a `ThreadOut` from one ascending run of sessions. Reverses to
/// newest-first; the title is the newest session's display name.
fn make_thread(folder: &str, mut run: Vec<SessionOut>) -> ThreadOut {
    let started_at = run.iter().map(|s| s.started_at).min().unwrap_or(0);
    let ended_at = run.iter().map(|s| s.ended_at).max().unwrap_or(0);
    let label = folder
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(folder)
        .to_string();
    run.reverse(); // newest-first
    let title = run
        .first()
        .map(|s| s.display_name.clone())
        .unwrap_or_default();
    let count = run.len() as u64;
    ThreadOut {
        folder: folder.to_string(),
        label,
        title,
        count,
        started_at,
        ended_at,
        sessions: run,
    }
}

/// P8 — body for materialising a thread into an editable kb-list/1 list.
#[derive(Debug, Deserialize)]
pub struct SaveThreadBody {
    /// The corpus the sessions live in (all of a thread's sessions share one).
    pub kb: String,
    /// The list title (the SPA passes the thread's representative title).
    pub title: String,
    /// The session artifact ids, in display order.
    pub artifact_ids: Vec<String>,
    /// CT-E5 — expand each session into its STORY instead of one entry per
    /// transcript: capture → files touched → memories produced → memories
    /// recalled (`kb_core::sessions::narrative`). **Opt-in**: the flat
    /// one-entry-per-session shape is the pinned pre-CT-E5 contract, so an
    /// existing caller that doesn't ask keeps exactly what it had.
    #[serde(default)]
    pub narrative: bool,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct SaveThreadResponse {
    pub kb: String,
    pub list_id: String,
}

/// CT-E5 — read ONE session's four narrative lanes off storage and hand them
/// to the pure orderer. Every read here is an EXISTING per-session read,
/// already newest-capture scoped (invariant #11); nothing new is queried and
/// nothing is cached.
///
/// * capture — the transcript artifact the caller named;
/// * touched — `session_files_for_session` (edits before reads, the manifest
///   order the `/sessions/{sid}/files` route already serves);
/// * produced — `list_docs_with_kb_session` (the `/sessions/{sid}/memories`
///   read), sorted OLDEST-first (the memories route sorts newest-first for a
///   feed; a story runs forwards) with an id tiebreak so the order is total;
/// * recalled — `memory_recalls_for_session` (the `/sessions/{sid}/recalls`
///   read), ledger order, oldest first.
///
/// The produced/recalled reads are deliberately scoped to THIS kb only
/// (`ctx`), not fanned out over `state.kbs`: a reading list is single-corpus
/// (`routes::lists::enrich_artifacts` resolves every entry against one
/// `KbContext`), so a foreign-corpus id could only ever render as a
/// tombstone. `narrative_entries` counts what that drops.
async fn session_lanes(
    ctx: &crate::state::KbContext,
    kb: &str,
    session_id: &str,
    capture_artifact_id: &str,
) -> kb_core::sessions::narrative::SessionLanes {
    use kb_core::sessions::narrative::{LaneItem, SessionLanes};

    let touched: Vec<LaneItem> = ctx
        .storage
        .session_files_for_session(session_id.to_string())
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(kb = %kb, session_id = %session_id, error = %e,
                "session_files_for_session failed in narrative save");
            Vec::new()
        })
        .into_iter()
        .filter(|r| r.in_corpus)
        .filter_map(|r| {
            let id = r.target_artifact_id?;
            // `target_kb` is the row's own resolution; absent ⇒ treat it as
            // this kb (the pre-V0026 shape), which the pure orderer then
            // filters against the list's kb anyway.
            let row_kb = r.target_kb.unwrap_or_else(|| kb.to_string());
            Some(LaneItem::with_detail(row_kb, id, r.action))
        })
        .collect();

    let mut produced_docs = ctx
        .storage
        .list_docs_with_kb_session(session_id.to_string(), PER_SESSION_MEMORY_LIMIT)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(kb = %kb, session_id = %session_id, error = %e,
                "list_docs_with_kb_session failed in narrative save");
            Vec::new()
        });
    produced_docs.sort_by(|a, b| {
        a.mtime_unix
            .unwrap_or(i64::MAX)
            .cmp(&b.mtime_unix.unwrap_or(i64::MAX))
            .then_with(|| a.id.cmp(&b.id))
    });
    let produced: Vec<LaneItem> = produced_docs
        .into_iter()
        .map(|d| LaneItem::new(kb, d.id))
        .collect();

    let recalled: Vec<LaneItem> = ctx
        .storage
        .memory_recalls_for_session(session_id.to_string())
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(kb = %kb, session_id = %session_id, error = %e,
                "memory_recalls_for_session failed in narrative save");
            Vec::new()
        })
        .into_iter()
        .map(|r| {
            // CT-C5 `used` is SURFACED, never scored — it only decorates the
            // note here; it changes no ordering.
            if r.used {
                LaneItem::with_detail(r.memory_kb, r.memory_id, "used")
            } else {
                LaneItem::new(r.memory_kb, r.memory_id)
            }
        })
        .collect();

    SessionLanes {
        capture: Some(LaneItem::new(kb, capture_artifact_id)),
        touched,
        produced,
        recalled,
    }
}

/// `POST /api/sessions/threads/save` — materialise a thread into an editable
/// kb-list/1 list (P8): create the list, then import the thread's sessions as
/// entries (one tx). The entries target session transcripts, so the lists view
/// suppresses their read-state (invariant #25, via `ListEntry::is_session`).
///
/// **CT-E5** — with `"narrative": true` the list is the session's STORY
/// instead of one entry per transcript: for each session, in the caller's
/// order, capture → files touched (edits before reads) → memories produced →
/// memories recalled, each entry noting its lane. The description carries the
/// ordering contract, each session's id + capture date, and — only when the
/// kb has an inert `[kb.*] code_url` configured — the kb-code session-diff
/// link (a rendered link; kb never calls kb-code, invariant #2). Default
/// `false` keeps the pre-CT-E5 flat shape, which has a pinned contract test.
pub async fn save_thread(
    State(state): State<Arc<KbHandles>>,
    axum::extract::Extension(identity): axum::extract::Extension<crate::middleware::Identity>,
    Json(body): Json<SaveThreadBody>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    use kb_core::sessions::narrative;
    let (kb_name, ctx) = match crate::routes::resolve_kb(&state, &body.kb) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let title = body.title.trim().to_string();
    if title.is_empty() || body.artifact_ids.is_empty() {
        return error_to_problem_json(&kb_core::Error::BadRequest(
            "thread save needs a title and at least one session".into(),
        ));
    }
    if body.narrative && body.artifact_ids.len() > narrative::SESSIONS_PER_SAVE_CAP {
        // Explicit over-cap refusal (the `?ids=` precedent, #35): never a
        // silently truncated story.
        return error_to_problem_json(&kb_core::Error::BadRequest(format!(
            "a narrative save expands at most {} sessions; got {}",
            narrative::SESSIONS_PER_SAVE_CAP,
            body.artifact_ids.len()
        )));
    }

    // CT-E5 — resolve the narrative entries + description BEFORE creating the
    // list, so a storage failure can't leave a titled-but-empty list behind.
    let mut narrative_plan: Vec<(String, Option<String>)> = Vec::new();
    let mut description: Option<String> = None;
    if body.narrative {
        let rows = match ctx
            .storage
            .sessions_get_by_artifact_ids(body.artifact_ids.clone())
            .await
        {
            Ok(r) => r,
            Err(e) => return error_to_problem_json(&e),
        };
        let by_artifact: std::collections::HashMap<String, kb_core::storage::sqlite::SessionRow> =
            rows.into_iter()
                .map(|r| (r.artifact_id.clone(), r))
                .collect();
        let mut stamps: Vec<narrative::SessionStamp> = Vec::new();
        let mut planned_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut skipped = 0usize;
        // Serial over the thread's sessions — this is a bounded write path,
        // not a `state.kbs` fan-out (#28 governs the latter).
        for aid in &body.artifact_ids {
            let Some(row) = by_artifact.get(aid) else {
                // The caller named an artifact this kb has no session row
                // for; nothing to tell about it, so no entry — honest over a
                // phantom "capture" pointing at a non-session.
                continue;
            };
            stamps.push(narrative::SessionStamp {
                session_id: row.session_id.clone(),
                started_at: row.started_at,
            });
            let lanes = session_lanes(ctx, kb_name.as_str(), &row.session_id, aid).await;
            let (entries, dropped) = narrative::narrative_entries(
                &lanes,
                kb_name.as_str(),
                narrative::ENTRIES_PER_SESSION_CAP,
            );
            skipped += dropped;
            for e in entries {
                // Across a multi-session thread the same artifact can recur
                // (one file touched twice). First telling wins — the import
                // tx would dedupe on `(artifact_id, anchor)` anyway; doing it
                // here keeps `skipped` truthful.
                if planned_ids.insert(e.artifact_id.clone()) {
                    narrative_plan.push((e.artifact_id, Some(e.note)));
                }
            }
        }
        // Every entry must name an artifact that still resolves in THIS kb —
        // the same rule `routes::lists::resolve_target` enforces on a manual
        // add ("refusing unknown targets keeps deliberate tombstones out").
        // A `memory_recalls` row whose memory was hard-deleted is real
        // history but a dead list entry, so it is counted, not listed.
        if !narrative_plan.is_empty() {
            let ids: Vec<String> = narrative_plan.iter().map(|(id, _)| id.clone()).collect();
            let resolvable: std::collections::HashSet<String> = ctx
                .storage
                .get_by_ids(ids)
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|d| d.id)
                .collect();
            let before = narrative_plan.len();
            narrative_plan.retain(|(id, _)| resolvable.contains(id));
            skipped += before - narrative_plan.len();
        }
        if narrative_plan.is_empty() {
            return error_to_problem_json(&kb_core::Error::BadRequest(
                "narrative save found no resolvable artifacts for those session ids".into(),
            ));
        }
        description = Some(narrative::narrative_description(
            &stamps,
            ctx.code_url.as_deref(),
            skipped,
        ));
    }

    let now = chrono::Utc::now().timestamp();
    let list = match ctx
        .storage
        .list_create(
            kb_core::lists::new_list_id(),
            title,
            description,
            false,
            now,
        )
        .await
    {
        Ok(l) => l,
        Err(e) => return error_to_problem_json(&e),
    };
    let planned: Vec<(String, Option<String>)> = if body.narrative {
        narrative_plan
    } else {
        body.artifact_ids
            .iter()
            .map(|aid| (aid.clone(), None))
            .collect()
    };
    let entries: Vec<kb_core::lists::NewListEntry> = planned
        .into_iter()
        .map(|(artifact_id, note)| kb_core::lists::NewListEntry {
            id: kb_core::lists::new_entry_id(),
            list_id: list.id.clone(),
            kb: kb_name.as_str().to_string(),
            artifact_id,
            anchor_json: None,
            note,
            words: None,
            read_override: None,
        })
        .collect();
    if let Err(e) = ctx
        .storage
        .list_import_entries(
            list.id.clone(),
            kb_core::lists::ImportMode::Append,
            entries,
            identity.user.clone(),
            now,
        )
        .await
    {
        return error_to_problem_json(&e);
    }
    ctx.bus.emit(
        "list.created",
        serde_json::json!({ "kb": kb_name.as_str(), "id": list.id, "title": list.title }),
    );
    Json(SaveThreadResponse {
        kb: kb_name.as_str().to_string(),
        list_id: list.id,
    })
    .into_response()
}

/// One file a session touched (A4/A6) — the wire shape of a `session_files`
/// row, with the in-corpus artifact resolved to a link target + title.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct SessionFileOut {
    /// Verbatim path from the transcript.
    pub path: String,
    /// Final path component (display + grouping).
    pub basename: String,
    /// `"read" | "write" | "edit"`.
    pub action: String,
    /// True when the path resolved under a kb mount (links to an artifact).
    pub in_corpus: bool,
    /// Resolved corpus name, when in-corpus.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub kb: Option<String>,
    /// Resolved artifact id, when in-corpus.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub target_artifact_id: Option<String>,
    /// Source-relative path of the target artifact (for the SPA `<Link>`),
    /// resolved only when the artifact still exists in lance.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub source_relative: Option<String>,
    /// Target artifact title, when resolvable.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub title: Option<String>,
    /// V0026/W0.5 — true when this touch was recovered from a subagent's own
    /// sidecar transcript rather than the main thread.
    pub via_subagent: bool,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct SessionFilesResponse {
    pub files: Vec<SessionFileOut>,
}

/// `GET /api/sessions/{session_id}/files` — the file-activity manifest for a
/// session (A4/A6): every file it read/edited/wrote, with in-corpus files
/// resolved to a link target + title and out-of-corpus files kept as plain
/// paths. Cheap indexed read of `session_files` (no transcript re-scan).
pub async fn files(
    State(state): State<Arc<KbHandles>>,
    Path(session_id): Path<String>,
) -> impl IntoResponse {
    let session_id = &session_id;
    // The session lives in one kb; fan out the lookup, others return empty.
    let mut futs: Vec<super::CorpusFut<'_, Vec<kb_core::storage::sqlite::SessionFileRow>>> =
        Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            ctx.storage
                .session_files_for_session(session_id.clone())
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "session_files_for_session failed");
                    Vec::new()
                })
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let rows: Vec<kb_core::storage::sqlite::SessionFileRow> =
        super::buffered_join(futs, state.fanout_cap)
            .await
            .into_iter()
            .flatten()
            .collect();

    // Resolve title + source_relative for in-corpus rows whose target still
    // exists in lance. Group targets by kb → one `get_by_ids` per kb (PSRV-7)
    // rather than one round-trip per row; fan out the per-kb batches through
    // buffered_join (submission-ordered, #28) and map results back by id.
    let mut files: Vec<SessionFileOut> = rows
        .iter()
        .map(|row| SessionFileOut {
            path: row.path.clone(),
            basename: row.basename.clone(),
            action: row.action.clone(),
            in_corpus: row.in_corpus,
            kb: row.target_kb.clone(),
            target_artifact_id: row.target_artifact_id.clone(),
            source_relative: None,
            title: None,
            via_subagent: row.via_subagent,
        })
        .collect();

    // Collect distinct target ids per kb (submission-order over state.kbs).
    // Per-kb batch result: kb name → { artifact id → (source_relative, title) }.
    type ResolvedTitles = std::collections::HashMap<String, (String, String)>;
    let mut resolve_futs: Vec<super::CorpusFut<'_, (String, ResolvedTitles)>> = Vec::new();
    for (kb_name, ctx) in state.kbs.iter() {
        let mut ids: Vec<String> = rows
            .iter()
            .filter(|r| r.target_kb.as_deref() == Some(kb_name.as_str()))
            .filter_map(|r| r.target_artifact_id.clone())
            .collect();
        ids.sort();
        ids.dedup();
        if ids.is_empty() {
            continue;
        }
        let kb_owned = kb_name.as_str().to_string();
        let source_path = ctx.source_path.clone();
        resolve_futs.push(Box::pin(async move {
            let docs = ctx.storage.get_by_ids(ids).await.unwrap_or_else(|e| {
                tracing::warn!(kb = %kb_owned, error = %e, "get_by_ids failed in session files");
                Vec::new()
            });
            let mut map = std::collections::HashMap::with_capacity(docs.len());
            for doc in docs {
                let rel = kb_core::paths::doc_rel_path(&doc.path, &source_path);
                map.insert(doc.id, (rel, doc.title));
            }
            (kb_owned, map)
        }));
    }
    let mut resolved: std::collections::HashMap<(String, String), (String, String)> =
        std::collections::HashMap::new();
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    for (kb, map) in super::buffered_join(resolve_futs, state.fanout_cap).await {
        for (aid, val) in map {
            resolved.insert((kb.clone(), aid), val);
        }
    }
    for out in &mut files {
        let Some(kb) = out.kb.as_ref() else {
            continue;
        };
        let Some(aid) = out.target_artifact_id.as_ref() else {
            continue;
        };
        if let Some((source_relative, title)) = resolved.get(&(kb.clone(), aid.clone())) {
            out.source_relative = Some(source_relative.clone());
            out.title = Some(title.clone());
        }
    }
    // Edits first, then by basename, for a stable manifest.
    files.sort_by(|a, b| {
        action_rank(&b.action)
            .cmp(&action_rank(&a.action))
            .then_with(|| a.basename.cmp(&b.basename))
    });
    Json(SessionFilesResponse { files })
}

/// One steering decision (S9) — an AskUserQuestion answer or plan approval.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct DecisionOut {
    /// `"question" | "plan"`.
    pub kind: String,
    pub prompt: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub answer: Option<String>,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct SessionDecisionsResponse {
    pub decisions: Vec<DecisionOut>,
}

/// `GET /api/sessions/{session_id}/decisions` — the per-session decisions log
/// (S9): every steering moment in order. Cheap indexed read.
pub async fn decisions(
    State(state): State<Arc<KbHandles>>,
    Path(session_id): Path<String>,
) -> impl IntoResponse {
    let session_id = &session_id;
    let mut futs: Vec<super::CorpusFut<'_, Vec<kb_core::storage::sqlite::SessionDecisionRow>>> =
        Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            ctx.storage
                .session_decisions_for_session(session_id.clone())
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "session_decisions_for_session failed");
                    Vec::new()
                })
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let mut rows: Vec<kb_core::storage::sqlite::SessionDecisionRow> =
        super::buffered_join(futs, state.fanout_cap)
            .await
            .into_iter()
            .flatten()
            .collect();
    rows.sort_by_key(|r| r.seq);
    let decisions = rows
        .into_iter()
        .map(|r| DecisionOut {
            kind: r.kind,
            prompt: r.prompt,
            answer: r.answer,
        })
        .collect();
    Json(SessionDecisionsResponse { decisions })
}

/// One git action a session produced (P5). V0025/W0.4 adds the capture-time
/// git resolution fields (`sha_full`/`repo_root`/`author`/`parents`/
/// `trailers`, `resolved` flags whether they were populated) — additive +
/// optional, `None`/empty on every pre-W0.4 row.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct CommitOut {
    /// `"commit" | "push" | "tag"`.
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub subject: Option<String>,
    /// Did `kb sessions capture`'s `git show -s` resolve this sha.
    pub resolved: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub sha_full: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub repo_root: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub author: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub parents: Option<i64>,
    /// Trailer lines (`"Key: value"`), split from the DB's newline-joined
    /// storage — includes `Kb-Session` when present. Empty when resolution
    /// found none or never ran.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub trailers: Vec<String>,
}

impl From<kb_core::storage::sqlite::SessionCommitRow> for CommitOut {
    fn from(r: kb_core::storage::sqlite::SessionCommitRow) -> Self {
        CommitOut {
            kind: r.kind,
            sha: r.sha,
            subject: r.subject,
            resolved: r.resolved,
            sha_full: r.sha_full,
            repo_root: r.repo_root,
            author: r.author,
            parents: r.parents,
            trailers: r
                .trailers
                .map(|t| t.lines().map(str::to_string).collect())
                .unwrap_or_default(),
        }
    }
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct SessionCommitsResponse {
    pub commits: Vec<CommitOut>,
}

/// `GET /api/sessions/{session_id}/commits` — the git actions a session
/// produced (P5), in order. "What shipped from this work."
pub async fn commits(
    State(state): State<Arc<KbHandles>>,
    Path(session_id): Path<String>,
) -> impl IntoResponse {
    let session_id = &session_id;
    let mut futs: Vec<super::CorpusFut<'_, Vec<kb_core::storage::sqlite::SessionCommitRow>>> =
        Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            ctx.storage
                .session_commits_for_session(session_id.clone())
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "session_commits_for_session failed");
                    Vec::new()
                })
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let mut rows: Vec<kb_core::storage::sqlite::SessionCommitRow> =
        super::buffered_join(futs, state.fanout_cap)
            .await
            .into_iter()
            .flatten()
            .collect();
    rows.sort_by_key(|r| r.seq);
    let commits = rows.into_iter().map(CommitOut::from).collect();
    Json(SessionCommitsResponse { commits })
}

// ---- MI-W4.6 — provenance thread: per-commit touched-file staleness ------
//
// The 3rd hop of the memory→session→commits→"has this changed since" thread
// (routes/memory.rs's provenance section, SPA side). A cheap, bounded,
// on-demand git read — `kb_core::vcs::commit_touched_files` does the actual
// shelling; this route just resolves WHICH repo_root/sha_full to run it
// against, off the session's own `session_commits` rows. No new storage.

/// One file `GET .../commits/{sha}/files` resolved staleness for.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export, optional_fields))]
#[derive(Debug, Serialize)]
pub struct TouchedFileOut {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_touched_unix: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changed_since: Option<bool>,
}

impl From<kb_core::vcs::TouchedFile> for TouchedFileOut {
    fn from(f: kb_core::vcs::TouchedFile) -> Self {
        TouchedFileOut {
            path: f.path,
            last_touched_unix: f.last_touched_unix,
            changed_since: f.changed_since,
        }
    }
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct CommitFilesResponse {
    /// `false` when the matching `session_commits` row is missing, or its
    /// capture-time resolution never ran/succeeded (no `repo_root`/
    /// `sha_full` to run git against) — the caller renders "unknown" rather
    /// than an empty-but-confident list. Never a 404: the session/commit
    /// pairing can be perfectly valid while only the git lookup is
    /// unavailable (a deleted worktree, an unresolvable sha).
    pub available: bool,
    pub files: Vec<TouchedFileOut>,
    /// `true` when the commit touched more files than
    /// `kb_core::vcs::TOUCHED_FILES_CAP` — only the first N were resolved.
    pub truncated: bool,
}

fn commit_files_unavailable() -> Json<CommitFilesResponse> {
    Json(CommitFilesResponse {
        available: false,
        files: Vec::new(),
        truncated: false,
    })
}
/// The touched files of one commit row. `None` when its capture-time git
/// resolution did not produce the repo root and full sha to run git against.
async fn touched_files_for_commit(
    row: &kb_core::storage::sqlite::SessionCommitRow,
) -> Option<(Vec<kb_core::vcs::TouchedFile>, bool)> {
    if !row.resolved {
        return None;
    }
    let repo_root = row.repo_root.as_deref()?;
    let sha_full = row.sha_full.as_deref()?;
    Some(
        kb_core::vcs::commit_touched_files(
            std::path::Path::new(repo_root),
            sha_full,
            kb_core::vcs::TOUCHED_FILES_CAP,
        )
        .await,
    )
}

/// `GET /api/sessions/{session_id}/commits/{sha}/files` — the files `sha`
/// (one of `session_id`'s recorded commits) touched, each annotated with
/// whether it's changed again since. Fans out across every kb exactly like
/// `commits` above (a session's commits can be recorded from any kb that
/// captured it); `sha` matches either the full or transcript-detected short
/// form recorded on the row.
pub async fn commit_files(
    State(state): State<Arc<KbHandles>>,
    Path((session_id, sha)): Path<(String, String)>,
) -> Json<CommitFilesResponse> {
    let mut futs: Vec<super::CorpusFut<'_, Vec<kb_core::storage::sqlite::SessionCommitRow>>> =
        Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        let session_id = session_id.clone();
        futs.push(Box::pin(async move {
            ctx.storage
                .session_commits_for_session(session_id)
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "session_commits_for_session failed");
                    Vec::new()
                })
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let rows: Vec<kb_core::storage::sqlite::SessionCommitRow> =
        super::buffered_join(futs, state.fanout_cap)
            .await
            .into_iter()
            .flatten()
            .collect();

    let matched = rows.into_iter().find(|r| {
        r.sha.as_deref() == Some(sha.as_str()) || r.sha_full.as_deref() == Some(sha.as_str())
    });
    let Some(matched) = matched else {
        return commit_files_unavailable();
    };
    let (files, truncated) = match touched_files_for_commit(&matched).await {
        Some(v) => v,
        None => return commit_files_unavailable(),
    };
    Json(CommitFilesResponse {
        available: true,
        files: files.into_iter().map(TouchedFileOut::from).collect(),
        truncated,
    })
}

// ---- W0.6 — sha→session reverse lookup + the bulk commit-map feed --------
//
// kb-code Wave 0's wedge instrument: given a git sha, which session produced
// it (`by_commit`); and a flat, paginated feed of every recorded commit for
// wave-3's offline join precomputation (`commit_map`). Both are
// newest-capture-scoped (#11) and cross-kb fanned out (#28).

/// One `session_commits` match for `GET /api/sessions/by-commit?sha=`.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct CommitMatchOut {
    pub kb: String,
    pub session_id: String,
    /// The session's NEWEST-capture artifact id (the row this match came
    /// from — #11).
    pub artifact_id: String,
    /// `"commit" | "push" | "tag"`.
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub sha_full: Option<String>,
    pub resolved: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub subject: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub trailers: Vec<String>,
    /// Server-computed display name (title → first_user_prompt → short id —
    /// the same ladder as [`SessionOut::from_row`]).
    pub display_name: String,
    pub started_at: i64,
    /// V0045/seg1 — the matched capture's chain id (the raw, part-1 session
    /// id) when it is a continuation part. A `Kb-Session:` trailer carries the
    /// RAW id, so a join that compares a trailer sid against a match matches
    /// on `session_id` OR `segment_of`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub segment_of: Option<String>,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct SessionsByCommitResponse {
    pub matches: Vec<CommitMatchOut>,
}

#[derive(Debug, Deserialize)]
pub struct ByCommitParams {
    pub sha: String,
    /// V0045/seg1 — optional session filter (a `Kb-Session:` trailer's id):
    /// keep only matches whose `session_id` OR `segment_of` equals it, so the
    /// raw id a trailer carries finds the PART that holds the commit.
    pub session: Option<String>,
}

/// `GET /api/sessions/by-commit?sha=<sha-or-prefix>` (kb-code Wave 0 / W0.6)
/// — the sha→session reverse lookup: every `session_commits` row across every
/// corpus whose `sha` OR `sha_full` (V0025) starts with the given prefix
/// (>=7 hex chars — shorter is 400, matching git's own abbreviation floor),
/// newest-capture-scoped (#11), cross-kb fanned out (#28). Newest-first. A copy of
/// the conversation that made the commit did not make it, so it is no match while
/// the one it was copied from is.
pub async fn by_commit(
    State(state): State<Arc<KbHandles>>,
    Query(params): Query<ByCommitParams>,
) -> Response {
    let prefix = params.sha.trim().to_ascii_lowercase();
    if prefix.chars().count() < BY_COMMIT_MIN_PREFIX
        || !prefix.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return error_to_problem_json(&kb_core::Error::BadRequest(format!(
            "sha must be at least {BY_COMMIT_MIN_PREFIX} hex characters (got {:?})",
            params.sha
        )));
    }
    let prefix = &prefix;
    let names = &state.session_names.seen();
    let mut futs: Vec<super::CorpusFut<'_, Vec<CommitMatchOut>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            let rows = match ctx
                .storage
                .session_commits_by_sha_prefix(prefix.clone())
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!(kb = %kb_name, error = %e, "session_commits_by_sha_prefix failed");
                    return Vec::new();
                }
            };
            rows.into_iter()
                .map(|mut m| {
                    names.put_on_title(
                        &m.commit.session_id,
                        m.segment_of.as_deref(),
                        &mut m.title,
                    );
                    let display_name = display_name_of(
                        m.title.as_deref(),
                        m.first_user_prompt.as_deref(),
                        &m.commit.session_id,
                    );
                    CommitMatchOut {
                        kb: kb_name.as_str().to_string(),
                        session_id: m.commit.session_id,
                        artifact_id: m.commit.artifact_id_session,
                        kind: m.commit.kind,
                        sha: m.commit.sha,
                        sha_full: m.commit.sha_full,
                        resolved: m.commit.resolved,
                        subject: m.commit.subject,
                        trailers: m
                            .commit
                            .trailers
                            .map(|t| t.lines().map(str::to_string).collect())
                            .unwrap_or_default(),
                        display_name,
                        started_at: m.started_at,
                        segment_of: m.segment_of,
                    }
                })
                .collect()
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let mut matches: Vec<CommitMatchOut> = super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
        .collect();
    if let Some(sid) = params
        .session
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        matches.retain(|m| m.session_id == sid || m.segment_of.as_deref() == Some(sid));
    }
    let known = crate::session_links::known(&state).await;
    let there: std::collections::HashSet<String> = matches
        .iter()
        .map(|m| m.segment_of.as_ref().unwrap_or(&m.session_id).clone())
        .collect();
    matches.retain(|m| {
        let mut older = known.shares.older(&m.session_id);
        !older.any(|c| there.contains(&c.with) && c.has_commit(&m.kind, m.sha.as_deref()))
    });
    matches.sort_by(|a, b| {
        b.started_at
            .cmp(&a.started_at)
            .then_with(|| a.kb.cmp(&b.kb))
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    Json(SessionsByCommitResponse { matches }).into_response()
}

/// One row of the `GET /api/sessions/commit-map` bulk feed: every
/// `session_commits` column, plus `kb`/`artifact_id`/`started_at`. Flattens
/// [`CommitOut`] so the shape stays lock-step with `/{session_id}/commits`.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct CommitMapRowOut {
    pub kb: String,
    pub session_id: String,
    /// The session's NEWEST-capture artifact id (#11).
    pub artifact_id: String,
    pub started_at: i64,
    #[serde(flatten)]
    pub commit: CommitOut,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct SessionsCommitMapResponse {
    pub commits: Vec<CommitMapRowOut>,
    pub limit: u32,
    pub offset: u32,
    /// `Some(offset + limit)` when the page came back full (there may be
    /// more); `None` on a short/empty page.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub next_offset: Option<u32>,
}

#[derive(Debug, Deserialize, Default)]
pub struct CommitMapParams {
    /// Floor on the owning session's `started_at` (unix seconds).
    pub since: Option<i64>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

/// `GET /api/sessions/commit-map?since=&limit=&offset=` (kb-code Wave 0 /
/// W0.6) — the flat bulk feed every `session_commits` row (newest-capture
/// only, #11), across every corpus, that kb-code's wave-3 sha→session join
/// precomputation consumes. Cross-kb fan-out (#28): each corpus's page is
/// over-fetched up to `offset + limit` rows (capped by
/// `COMMIT_MAP_MAX_PER_KB_FETCH`), merged newest-first with a deterministic
/// tiebreak, then sliced to the requested window — the same
/// overfetch-then-merge shape `sessions::list` uses for its keyset cursor,
/// adapted to a plain numeric offset.
pub async fn commit_map(
    State(state): State<Arc<KbHandles>>,
    Query(params): Query<CommitMapParams>,
) -> Response {
    let limit = params
        .limit
        .unwrap_or(COMMIT_MAP_DEFAULT_LIMIT)
        .clamp(1, COMMIT_MAP_MAX_LIMIT);
    let offset = params.offset.unwrap_or(0);
    let per_kb_fetch = offset
        .saturating_add(limit)
        .min(COMMIT_MAP_MAX_PER_KB_FETCH);
    let since = params.since;

    let mut futs: Vec<super::CorpusFut<'_, Vec<CommitMapRowOut>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            let rows = match ctx
                .storage
                .session_commits_page(since, per_kb_fetch, 0)
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!(kb = %kb_name, error = %e, "session_commits_page failed");
                    return Vec::new();
                }
            };
            rows.into_iter()
                .map(|r| CommitMapRowOut {
                    kb: kb_name.as_str().to_string(),
                    session_id: r.commit.session_id.clone(),
                    artifact_id: r.commit.artifact_id_session.clone(),
                    started_at: r.started_at,
                    commit: CommitOut::from(r.commit),
                })
                .collect()
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let mut merged: Vec<CommitMapRowOut> = super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
        .collect();
    merged.sort_by(|a, b| {
        b.started_at
            .cmp(&a.started_at)
            .then_with(|| a.session_id.cmp(&b.session_id))
            .then_with(|| a.kb.cmp(&b.kb))
    });
    let page: Vec<CommitMapRowOut> = merged
        .into_iter()
        .skip(offset as usize)
        .take(limit as usize)
        .collect();
    // A full page means there MIGHT be more (a hint, not a guarantee once
    // `per_kb_fetch` hit `COMMIT_MAP_MAX_PER_KB_FETCH`) — the caller pages
    // until a short/empty response, same contract as `offset`-paginated
    // `/api/kb/{kb}/docs` (`has_more`).
    let next_offset = (page.len() as u32 == limit).then(|| offset + limit);
    Json(SessionsCommitMapResponse {
        commits: page,
        limit,
        offset,
        next_offset,
    })
    .into_response()
}

/// R4 — one research / tool-usage signal a session produced.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct ResearchOut {
    /// `kb_search | web | skill | subagent | plan_span | artifact_open`.
    pub kind: String,
    pub query: String,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct SessionResearchResponse {
    pub research: Vec<ResearchOut>,
}

/// `GET /api/sessions/{session_id}/research` (R4) — the research / tool-usage
/// signals a session produced (kb & web searches, subagents, skills, plan
/// presentations), in order. "How kb was used / what was explored." Cheap
/// indexed read; detected, not ground truth (#10).
pub async fn research(
    State(state): State<Arc<KbHandles>>,
    Path(session_id): Path<String>,
) -> impl IntoResponse {
    let session_id = &session_id;
    let mut futs: Vec<super::CorpusFut<'_, Vec<kb_core::storage::sqlite::SessionResearchRow>>> =
        Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            ctx.storage
                .session_research_for_session(session_id.clone())
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "session_research_for_session failed");
                    Vec::new()
                })
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let mut rows: Vec<kb_core::storage::sqlite::SessionResearchRow> =
        super::buffered_join(futs, state.fanout_cap)
            .await
            .into_iter()
            .flatten()
            .collect();
    rows.sort_by_key(|r| r.seq);
    let research = rows
        .into_iter()
        .map(|r| ResearchOut {
            kind: r.kind,
            query: r.query,
        })
        .collect();
    Json(SessionResearchResponse { research })
}

// ---- R5 — session <-> comments link --------------------------------------

/// R5 — one open review comment on an artifact the session touched.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct SessionCommentOut {
    pub comment_id: String,
    pub author: String,
    /// Stored attribution of the row; `...@reader` marks a comment typed
    /// through a shared reader link, which is NOT the operator.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub user: Option<String>,
    pub body: String,
    pub file_label: String,
}

/// R5 — an in-corpus artifact the session touched + the open comments on it.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct SessionCommentArtifactOut {
    pub kb: String,
    pub artifact_id: String,
    pub title: String,
    /// Strongest action the session took on the artifact (edit > write > read).
    pub action: String,
    pub comments: Vec<SessionCommentOut>,
}

/// R8 — one comment RAISED during the session's time window (the temporal
/// dimension), possibly on an artifact the session never touched. `status` is
/// surfaced (a comment raised-then-resolved mid-session is still a signal),
/// never used to drop a row (#27). `touched` marks overlap with the structural
/// set. No "resolved during" — kb-comments/1 has no resolved_at (#6).
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct RaisedCommentOut {
    pub comment_id: String,
    pub kb: String,
    pub artifact_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub title: Option<String>,
    pub author: String,
    /// Stored attribution of the row; `...@reader` marks a comment typed
    /// through a shared reader link, which is NOT the operator.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub user: Option<String>,
    pub body: String,
    pub file_label: String,
    /// The comment's creation time (history.started_at).
    pub created_at: i64,
    /// `"open" | "resolved"` from the live review file.
    pub status: String,
    /// Also an artifact the session touched in-corpus.
    pub touched: bool,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct SessionCommentsResponse {
    /// R5 — OPEN comments on artifacts the session TOUCHED (structural join).
    pub artifacts: Vec<SessionCommentArtifactOut>,
    pub total: usize,
    /// R8 — comments RAISED during the session's [started_at, ended_at] window
    /// (temporal join), newest-first, across all corpora.
    pub raised: Vec<RaisedCommentOut>,
}

/// `GET /api/sessions/{session_id}/comments` (R5) — the session<->comments
/// link (the one link that didn't exist). A computed-on-read JOIN, no edge
/// table (comments mutate independently of the session): the session's
/// in-corpus touched artifacts (`session_files.target_artifact_id`) → their
/// review files via the canonical `review::load` (never parsing `.review/*`
/// by hand — invariant #6). Returns OPEN comments only (the actionable set),
/// grouped per artifact. Federated per corpus (#28); bounded by the
/// touched-artifact count.
pub async fn session_comments(
    State(state): State<Arc<KbHandles>>,
    Path(session_id): Path<String>,
) -> impl IntoResponse {
    // R8 — resolve the session for its window (and 404 a bogus id, matching
    // /readings & /why).
    let Some(session) = find_session(&state, &session_id).await else {
        return error_to_problem_json(&kb_core::Error::NotFound(format!("session {session_id}")));
    };
    let raised_from = session.started_at;
    let raised_to = if session.ended_at > session.started_at {
        session.ended_at
    } else {
        session.started_at + RAISED_WINDOW_FALLBACK_SECS
    };

    // 1. The session's file edges (it may be captured in any corpus).
    let session_id = &session_id;
    let mut futs: Vec<super::CorpusFut<'_, Vec<kb_core::storage::sqlite::SessionFileRow>>> =
        Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            ctx.storage
                .session_files_for_session(session_id.clone())
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "session_files_for_session failed");
                    Vec::new()
                })
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let rows: Vec<kb_core::storage::sqlite::SessionFileRow> =
        super::buffered_join(futs, state.fanout_cap)
            .await
            .into_iter()
            .flatten()
            .collect();

    // 2. In-corpus targets, deduped by (kb, artifact_id), strongest action.
    let mut by_kb: std::collections::BTreeMap<String, std::collections::BTreeMap<String, u8>> =
        std::collections::BTreeMap::new();
    for r in &rows {
        if !r.in_corpus {
            continue;
        }
        let (Some(kb), Some(aid)) = (&r.target_kb, &r.target_artifact_id) else {
            continue;
        };
        let e = by_kb
            .entry(kb.clone())
            .or_default()
            .entry(aid.clone())
            .or_insert(0);
        *e = (*e).max(action_rank(&r.action));
    }
    // (No early-return on an empty touched set — a session can still have
    // comments RAISED during its window on artifacts it never touched.)

    // 3. Per corpus: load each target's review file (canonical loader, #6) and
    //    collect its OPEN comments.
    let by_kb = &by_kb;
    let mut futs2: Vec<super::CorpusFut<'_, Vec<SessionCommentArtifactOut>>> = Vec::new();
    for (kb_name, ctx) in state.kbs.iter() {
        let review_dir = state.paths.kb_review_dir(kb_name);
        futs2.push(Box::pin(async move {
            let Some(ids) = by_kb.get(kb_name.as_str()) else {
                return Vec::new();
            };
            let mut out = Vec::new();
            for (aid, rank) in ids {
                let path = review_dir.join(format!("{aid}.json"));
                let Ok(Some(file)) = kb_core::review::load(&path) else {
                    continue;
                };
                // LEAK GUARD (agent-facing bodies) — this is the session's
                // comment text, handed to the agent verbatim, so private
                // notes are filtered BEFORE the map: a private note's body
                // must never reach `SessionCommentOut`. Public-only, no
                // opt-in parameter.
                let comments: Vec<SessionCommentOut> = file
                    .visible(kb_core::review::Visibility::Public)
                    .into_iter()
                    .filter(|c| c.status == kb_core::review::CommentStatus::Open)
                    .map(|c| SessionCommentOut {
                        comment_id: c.id.clone(),
                        author: match c.author {
                            kb_core::review::Author::You => "you",
                            kb_core::review::Author::Claude => "claude",
                        }
                        .to_string(),
                        user: c.user.clone(),
                        body: c.body.clone(),
                        file_label: c.file_label.clone(),
                    })
                    .collect();
                if comments.is_empty() {
                    continue;
                }
                let title = ctx
                    .storage
                    .get_by_id(aid.clone())
                    .await
                    .ok()
                    .flatten()
                    .map(|d| d.title)
                    .unwrap_or_else(|| file.artifact.title.clone());
                out.push(SessionCommentArtifactOut {
                    kb: kb_name.as_str().to_string(),
                    artifact_id: aid.clone(),
                    title,
                    action: rank_action(*rank).to_string(),
                    comments,
                });
            }
            out
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let mut artifacts: Vec<SessionCommentArtifactOut> =
        super::buffered_join(futs2, state.fanout_cap)
            .await
            .into_iter()
            .flatten()
            .collect();
    artifacts.sort_by(|a, b| {
        a.kb.cmp(&b.kb)
            .then_with(|| a.artifact_id.cmp(&b.artifact_id))
    });
    let total = artifacts.iter().map(|a| a.comments.len()).sum();

    // 4. R8 — comments RAISED during the session window, federated across each
    //    corpus's per-kb history table (#28). The touched set flags overlap.
    let touched: std::collections::HashSet<(String, String)> = by_kb
        .iter()
        .flat_map(|(kb, ids)| ids.keys().map(move |aid| (kb.clone(), aid.clone())))
        .collect();
    let touched_ref = &touched;
    let mut raised_futs: Vec<super::CorpusFut<'_, Vec<RaisedCommentOut>>> = Vec::new();
    for (kb_name, ctx) in state.kbs.iter() {
        let review_dir = state.paths.kb_review_dir(kb_name);
        raised_futs.push(Box::pin(async move {
            let rows = ctx
                .storage
                .history_comments_in_window(raised_from, raised_to, RAISED_SCAN_CAP)
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "history_comments_in_window failed");
                    Vec::new()
                });
            let mut out = Vec::new();
            // Memoise per artifact within this corpus's window: the review file
            // (a disk read + JSON parse) and its resolved title (a lance read)
            // are otherwise re-fetched for every raised comment sharing an
            // artifact. Read-only display cache, local to this future — never a
            // mutation (invariant #6 doesn't apply).
            let mut review_cache: std::collections::HashMap<
                String,
                Option<kb_core::review::ReviewFile>,
            > = std::collections::HashMap::new();
            let mut title_cache: std::collections::HashMap<String, String> =
                std::collections::HashMap::new();
            for r in rows {
                let (Some(aid), Some(cid)) = (r.artifact_id, r.comment_id) else {
                    continue;
                };
                if !review_cache.contains_key(&aid) {
                    let loaded = kb_core::review::load(&review_dir.join(format!("{aid}.json")))
                        .ok()
                        .flatten();
                    review_cache.insert(aid.clone(), loaded);
                }
                let Some(file) = review_cache.get(&aid).and_then(|f| f.as_ref()) else {
                    continue;
                };
                let Some(c) = file.comments.iter().find(|c| c.id == cid) else {
                    continue;
                };
                // LEAK GUARD (agent-facing bodies) — a `history` row is
                // written when a comment is RAISED. The public→private flip
                // deletes that row (`history_forget_comment`, called from
                // `set_comment_meta` and `apply_batch`), so a row can survive
                // only if that delete failed (logged at warn); this filter is
                // the backstop for that case. Drop the whole row here, not
                // just its body: the title row is itself an existence leak.
                if c.is_private() {
                    continue;
                }
                let title = Some(if let Some(t) = title_cache.get(&aid) {
                    t.clone()
                } else {
                    let t = match ctx.storage.get_by_id(aid.clone()).await {
                        Ok(Some(d)) => d.title,
                        _ => file.artifact.title.clone(),
                    };
                    title_cache.insert(aid.clone(), t.clone());
                    t
                });
                out.push(RaisedCommentOut {
                    comment_id: cid,
                    kb: kb_name.as_str().to_string(),
                    artifact_id: aid.clone(),
                    title,
                    author: match c.author {
                        kb_core::review::Author::You => "you",
                        kb_core::review::Author::Claude => "claude",
                    }
                    .to_string(),
                    user: c.user.clone(),
                    body: c.body.clone(),
                    file_label: c.file_label.clone(),
                    created_at: r.started_at_unix,
                    status: match c.status {
                        kb_core::review::CommentStatus::Open => "open",
                        kb_core::review::CommentStatus::Resolved => "resolved",
                    }
                    .to_string(),
                    touched: touched_ref.contains(&(kb_name.as_str().to_string(), aid)),
                });
            }
            out
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let mut raised: Vec<RaisedCommentOut> = super::buffered_join(raised_futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
        .collect();
    raised.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| a.kb.cmp(&b.kb))
            .then_with(|| a.comment_id.cmp(&b.comment_id))
    });

    Json(SessionCommentsResponse {
        artifacts,
        total,
        raised,
    })
    .into_response()
}

/// One session that touched a given artifact (A7, the reverse direction).
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct ArtifactSessionOut {
    pub session_id: String,
    pub kb: String,
    pub started_at: i64,
    pub display_name: String,
    /// Strongest action this session took on the artifact (edit > write > read);
    /// `authored`-only sessions (no file row) report `write` (creation). Kept for
    /// sort/back-compat — the SPA filters on the per-action booleans below.
    pub action: String,
    /// AS — the DISTINCT actions this session took on THIS artifact. A session
    /// that read then edited reports `read=true, edited=true` (not collapsed to a
    /// single strongest action), so the read/write filter is correct.
    pub read: bool,
    pub wrote: bool,
    pub edited: bool,
    /// AS — this session is the artifact's origin: `doc.kb_session == session_id`
    /// (the `<meta name="kb-session">` the artifact was born in). Unioned in even
    /// when the origin left no file row (e.g. authored via `kb remember`).
    pub authored: bool,
    /// AS — the session's opening prompt (cheap, from the persisted row).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub first_user_prompt: Option<String>,
    /// AS — steering decisions + git actions, populated only for the top
    /// mutating/authoring sessions (`REASONING_MAX`); empty for read-only rows.
    pub decisions: Vec<DecisionOut>,
    pub commits: Vec<CommitOut>,
}

/// AS — the distinct tool actions one session took on one artifact, folded from
/// its `session_files` rows. `strongest`/back-compat `action` is derived; the
/// booleans drive the SPA's read/write filter.
#[derive(Default)]
struct ArtifactActionSet {
    read: bool,
    wrote: bool,
    edited: bool,
}

/// AS — per-artifact reasoning enrichment cap (mirrors `WHY_MAX_SESSIONS`): a hot
/// artifact can't amplify into an unbounded per-session decisions/commits fan-out.
const REASONING_MAX: usize = 8;

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct ArtifactSessionsResponse {
    pub sessions: Vec<ArtifactSessionOut>,
    /// The one session that stands for this document; absent when no captured
    /// session wrote or edited it, and on a session capture.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub written_by: Option<super::session_documents::WrittenBy>,
}

/// `GET /api/artifacts/{kb}/{artifact_id}/sessions` — the sessions that
/// worked with this artifact (A7/AS), newest-first. Backed by the indexed
/// `session_files.target_artifact_id`; fans out across corpora because a
/// session captured in one kb edits files in another. Each session reports the
/// DISTINCT actions it took (read/wrote/edited — not collapsed to one), an
/// `authored` flag for the artifact's origin session (lance `kb_session`), and —
/// for the top mutating/authoring sessions — its steering decisions + commits.
///
/// A document that was moved also has the sessions of its earlier ids, each for
/// the time in which it had that id; the id of a document that moved away
/// answers for where it is now.
pub async fn artifact_sessions(
    State(state): State<Arc<KbHandles>>,
    Path((kb, artifact_id)): Path<(String, String)>,
) -> impl IntoResponse {
    let (target_kb, target_ctx) = match super::resolve_kb(&state, &kb) {
        Ok(found) => found,
        Err(resp) => return resp,
    };
    let live = |id: String| async move { target_ctx.storage.get_by_id(id).await.ok().flatten() };
    let mut artifact_id = artifact_id;
    let mut doc = live(artifact_id.clone()).await;
    if doc.is_none() {
        let moved = target_ctx.storage.moves_lookup(artifact_id.clone()).await;
        if let Ok(Some((now, _))) = moved {
            doc = live(now.clone()).await;
            artifact_id = now;
        }
    }
    let mut names = target_ctx
        .storage
        .moves_names_of(artifact_id.clone())
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(kb = %target_kb, error = %e, "moves_names_of failed");
            vec![kb_core::storage::sqlite::DocName {
                id: artifact_id.clone(),
                from: None,
                until: None,
            }]
        });
    if doc.is_none() {
        // Nothing lives here now, so all that is known is about what did.
        names[0].from = None;
    }

    // Each row with the index of the name it was found under.
    type NamedRow = (usize, kb_core::storage::sqlite::SessionFileRow);
    let (names_ref, target_kb_ref) = (&names, &target_kb);
    let mut futs: Vec<super::CorpusFut<'_, Vec<NamedRow>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            let mut out = Vec::new();
            for (at, name) in names_ref.iter().enumerate() {
                match ctx
                    .storage
                    .session_files_for_artifact(
                        target_kb_ref.as_str().to_string(),
                        name.id.clone(),
                    )
                    .await
                {
                    Ok(rows) => out.extend(rows.into_iter().map(|r| (at, r))),
                    Err(e) => {
                        tracing::warn!(kb = %kb_name, error = %e, "session_files_for_artifact failed")
                    }
                }
            }
            out
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let rows: Vec<NamedRow> = super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
        .collect();

    // Origin: the session this artifact was born in (`<meta kb-session>` → lance
    // `kb_session`, resolved against the path kb). Union it in even when it left
    // no file row, so "which session created this" is never silently missing.
    let is_capture = doc.as_ref().is_some_and(|d| {
        d.kb_category.as_deref() == Some(kb_core::sessions::MEMORY_SESSION_CATEGORY)
    });
    let kept = match &doc {
        Some(d) => super::session_left::kept_from(&state, &target_kb, target_ctx, &d.path).await,
        None => None,
    };
    let origin: Option<String> = doc.and_then(|d| d.kb_session);

    // Resolve every touching session's row (display_name/started_at/kb/prompt)
    // in ONE batched metadata fan-out — `sessions_get_many` per corpus, first-
    // wins in submission (BTreeMap) order — instead of a per-session
    // `lookup_session` fan-out awaited serially. Same result (sessions_get_many
    // returns the newest capture per id, #11); memory_count isn't surfaced here
    // so this skips the second per-session count fan-out too.
    let ids: Vec<String> = rows
        .iter()
        .map(|(_, r)| &r.session_id)
        .chain(&origin)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .cloned()
        .collect();
    let ids_ref = &ids;
    let given = &state.session_names.seen();
    let mut meta_futs: Vec<super::CorpusFut<'_, Vec<(String, SessionOut)>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        meta_futs.push(Box::pin(async move {
            ctx.storage
                .sessions_get_many(ids_ref.clone())
                .await
                .map(|rows| {
                    rows.into_iter()
                        .map(|row| {
                            let so = SessionOut::named(kb_name.as_str(), row, given);
                            (so.session_id.clone(), so)
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "sessions_get_many failed");
                    Vec::new()
                })
        }));
    }
    let mut meta: std::collections::BTreeMap<String, SessionOut> =
        std::collections::BTreeMap::new();
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    for (sid, so) in super::buffered_join(meta_futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
    {
        meta.entry(sid).or_insert(so); // first-wins in submission order
    }

    let known = crate::session_links::known(&state).await;
    // Fold per session into its distinct action set (read+edit stays
    // read+edit). A name counts only for the time it meant this document.
    let mut sets: std::collections::BTreeMap<String, ArtifactActionSet> =
        std::collections::BTreeMap::new();
    for (at, r) in &rows {
        let Some(so) = meta.get(&r.session_id) else {
            continue;
        };
        // It only copied the message in which the older session did it.
        if known
            .shares
            .repeats_change(&r.session_id, &r.path, &r.action)
        {
            continue;
        }
        let name = &names[*at];
        let ended = so.ended_at.max(so.started_at);
        if name.from.is_some_and(|t| ended < t) || name.until.is_some_and(|t| so.started_at > t) {
            continue;
        }
        let e = sets.entry(r.session_id.clone()).or_default();
        match r.action.as_str() {
            "read" => e.read = true,
            "write" => e.wrote = true,
            "edit" => e.edited = true,
            _ => {}
        }
    }
    if let Some(sid) = &origin {
        sets.entry(sid.clone()).or_default();
    }

    let written_by = if is_capture {
        None
    } else if kept.is_some() {
        kept
    } else {
        let touches = sets
            .iter()
            .filter_map(|(sid, set)| {
                Some(super::session_documents::Touch {
                    session: meta.get(sid)?,
                    wrote: set.wrote,
                    edited: set.edited,
                })
            })
            .collect();
        super::session_documents::written_by(
            &state,
            &target_kb,
            target_ctx,
            origin.as_deref(),
            touches,
        )
        .await
    };

    let mut out = Vec::with_capacity(sets.len());
    for (sid, set) in sets {
        let authored = origin.as_deref() == Some(sid.as_str());
        // Back-compat strongest: a creation-only origin reports `write`.
        let action = if set.edited {
            "edit"
        } else if set.wrote || authored {
            "write"
        } else {
            "read"
        };
        if let Some(so) = meta.remove(&sid) {
            out.push(ArtifactSessionOut {
                session_id: so.session_id,
                kb: so.kb,
                started_at: so.started_at,
                display_name: so.display_name,
                action: action.to_string(),
                read: set.read,
                wrote: set.wrote,
                edited: set.edited,
                authored,
                first_user_prompt: so.first_user_prompt,
                decisions: Vec::new(),
                commits: Vec::new(),
            });
        }
    }
    out.sort_by(|a, b| {
        b.started_at
            .cmp(&a.started_at)
            .then_with(|| a.session_id.cmp(&b.session_id))
    });

    // Reasoning, capped: enrich the top mutating/authoring sessions with their
    // steering decisions + git actions. Read-only sessions just consulted the
    // file — they carry no "why", so they're skipped (and don't burn the cap).
    let enrich_idxs: Vec<usize> = out
        .iter()
        .enumerate()
        .filter(|(_, s)| s.wrote || s.edited || s.authored)
        .map(|(i, _)| i)
        .take(REASONING_MAX)
        .collect();
    let enrich_ids: Vec<String> = enrich_idxs
        .iter()
        .map(|&i| out[i].session_id.clone())
        .collect();
    let (mut decisions, mut commits) = tokio::join!(
        fetch_decisions(&state, &enrich_ids),
        fetch_commits(&state, &enrich_ids)
    );
    for i in enrich_idxs {
        let row = &mut out[i];
        row.decisions = decisions.remove(&row.session_id).unwrap_or_default();
        row.commits = commits.remove(&row.session_id).unwrap_or_default();
    }

    Json(ArtifactSessionsResponse {
        sessions: out,
        written_by,
    })
    .into_response()
}

/// Action severity for collapsing/sorting: edit > write > read.
fn action_rank(action: &str) -> u8 {
    match action {
        "edit" => 3,
        "write" => 2,
        "read" => 1,
        _ => 0,
    }
}

fn rank_action(rank: u8) -> &'static str {
    match rank {
        3 => "edit",
        2 => "write",
        _ => "read",
    }
}

/// R2 — query params for `GET /api/why`.
#[derive(Debug, Deserialize)]
pub struct WhyParams {
    /// The file to explain (absolute or source-relative; the basename is the
    /// robust join key, refined to exact by path alignment).
    pub path: String,
}

/// R2 — one session that touched the queried file, with the reasoning the
/// transcript recorded. Ordered exact-first, then strongest action, then most
/// recent.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct WhySessionOut {
    pub session_id: String,
    pub kb: String,
    pub display_name: String,
    pub started_at: i64,
    /// Strongest action this session took on the file (edit > write > read).
    pub action: String,
    /// `"exact"` (the stored path aligns with the queried one) or `"fuzzy"`
    /// (only the basename matched — possibly a same-named file elsewhere).
    pub confidence: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub first_user_prompt: Option<String>,
    /// V0029/R3 — the closure (`SessionOut::outcome` verbatim), for the
    /// P10 `project:`/`closed:` header lines `kb why` prints per session.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub outcome: Option<String>,
    pub harness: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub project_key: Option<String>,
    // As `project` of the sessions list.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub project: Option<String>,
    pub decisions: Vec<DecisionOut>,
    pub commits: Vec<CommitOut>,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct WhyResponse {
    pub path: String,
    pub basename: String,
    pub sessions: Vec<WhySessionOut>,
}

/// R2 cap — the WHY assembler details at most this many touching sessions
/// (strongest + most-recent first), so a hot file can't trigger an unbounded
/// per-session decisions/commits fan-out.
const WHY_MAX_SESSIONS: usize = 8;

/// R8 — when a session's `ended_at` is missing/degenerate (a crashed session
/// whose transcript carried no event timestamps, so ended_at == started_at),
/// cap the "raised during" window forward from `started_at` by this much.
const RAISED_WINDOW_FALLBACK_SECS: i64 = 6 * 60 * 60;
/// R8 — per-corpus scan cap for the comment-creation history window.
const RAISED_SCAN_CAP: u32 = 500;

/// True when two file paths refer to the same file despite differing prefixes
/// (absolute vs source-relative): equal, or one is a path-COMPONENT suffix of
/// the other. Promotes a basename match to "exact". Component-aligned so
/// `parser.rs` is not treated as a suffix of `myparser.rs`.
fn paths_align(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        s.replace('\\', "/")
            .trim_start_matches("./")
            .trim_start_matches('/')
            .to_string()
    };
    let (a, b) = (norm(a), norm(b));
    if a == b {
        return true;
    }
    let suffix_aligned = |long: &str, short: &str| {
        long.len() > short.len()
            && long.ends_with(short)
            && long.as_bytes()[long.len() - short.len() - 1] == b'/'
    };
    suffix_aligned(&a, &b) || suffix_aligned(&b, &a)
}

/// Fan out one batched read over the session kbs and gather each session's rows:
/// corpora in `kbs` order, then a stable sort by `seq`, which is what one read
/// per session would give. A session without rows is absent; asking about no
/// session reads nothing.
async fn rows_by_session<'a, R, F>(
    state: &'a KbHandles,
    session_ids: &[String],
    read: impl Fn(&'a kb_core::types::KbName, &'a crate::state::KbContext) -> F,
    seq: impl Fn(&R) -> i64,
) -> HashMap<String, Vec<R>>
where
    R: Send + 'a,
    F: std::future::Future<Output = HashMap<String, Vec<R>>> + Send + 'a,
{
    if session_ids.is_empty() {
        return HashMap::new();
    }
    let mut futs: Vec<super::CorpusFut<'a, HashMap<String, Vec<R>>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(read(kb_name, ctx)));
    }
    let mut out: HashMap<String, Vec<R>> = HashMap::new();
    for per_kb in super::buffered_join(futs, state.fanout_cap).await {
        for (session_id, rows) in per_kb {
            out.entry(session_id).or_default().extend(rows);
        }
    }
    for rows in out.values_mut() {
        rows.sort_by_key(&seq);
    }
    out
}

/// R2 — the steering decisions of several sessions, in transcript order.
async fn fetch_decisions(
    state: &KbHandles,
    session_ids: &[String],
) -> HashMap<String, Vec<DecisionOut>> {
    rows_by_session(
        state,
        session_ids,
        move |kb_name, ctx| async move {
            ctx.storage
                .session_decisions_for_sessions(session_ids.to_vec())
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "session_decisions_for_sessions failed");
                    HashMap::new()
                })
        },
        |row: &kb_core::storage::sqlite::SessionDecisionRow| row.seq,
    )
    .await
    .into_iter()
    .map(|(session_id, rows)| {
        let decisions = rows
            .into_iter()
            .map(|r| DecisionOut {
                kind: r.kind,
                prompt: r.prompt,
                answer: r.answer,
            })
            .collect();
        (session_id, decisions)
    })
    .collect()
}

/// R2 — the git actions of several sessions, in transcript order.
async fn fetch_commits(
    state: &KbHandles,
    session_ids: &[String],
) -> HashMap<String, Vec<CommitOut>> {
    rows_by_session(
        state,
        session_ids,
        move |kb_name, ctx| async move {
            ctx.storage
                .session_commits_for_sessions(session_ids.to_vec())
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "session_commits_for_sessions failed");
                    HashMap::new()
                })
        },
        |row: &kb_core::storage::sqlite::SessionCommitRow| row.seq,
    )
    .await
    .into_iter()
    .map(|(session_id, rows)| (session_id, rows.into_iter().map(CommitOut::from).collect()))
    .collect()
}

/// `GET /api/why?path=<file>` (R2) — the WHY assembler. Finds the sessions
/// that touched a file (by basename, refined to exact/fuzzy by path
/// alignment), ordered exact-first then by action strength and recency, and
/// inlines each session's opening prompt + steering decisions + commits: a
/// deterministic "this file is like this because you asked X, decided Y, it
/// shipped as Z." Zero new index — pure joins over the session_* tables;
/// fans out per corpus (#28) and batches the session-metadata lookup so a hot
/// file can't amplify into a per-session fan-out.
pub async fn why(
    State(state): State<Arc<KbHandles>>,
    Query(params): Query<WhyParams>,
) -> impl IntoResponse {
    let path = params.path.trim().to_string();
    if path.is_empty() {
        return error_to_problem_json(&kb_core::Error::BadRequest("path is required".into()));
    }
    let basename = path
        .replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or(&path)
        .to_string();
    if basename.is_empty() {
        return error_to_problem_json(&kb_core::Error::BadRequest("path has no file name".into()));
    }

    // 1. Fan out the basename match across corpora (a session captured in one
    //    kb edits files anywhere).
    let bn = &basename;
    let mut futs: Vec<super::CorpusFut<'_, Vec<kb_core::storage::sqlite::SessionFileRow>>> =
        Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            ctx.storage
                .session_files_for_basename(bn.clone())
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "session_files_for_basename failed");
                    Vec::new()
                })
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let rows: Vec<kb_core::storage::sqlite::SessionFileRow> =
        super::buffered_join(futs, state.fanout_cap)
            .await
            .into_iter()
            .flatten()
            .collect();

    // 2. Collapse per session: strongest action + best confidence.
    struct Agg {
        action_rank: u8,
        exact: bool,
    }
    let mut by_session: std::collections::BTreeMap<String, Agg> = std::collections::BTreeMap::new();
    let known = crate::session_links::known(&state).await;
    for r in &rows {
        // It only copied the message in which the older session did it.
        if known
            .shares
            .repeats_change(&r.session_id, &r.path, &r.action)
        {
            continue;
        }
        let exact = paths_align(&r.path, &path);
        let e = by_session.entry(r.session_id.clone()).or_insert(Agg {
            action_rank: 0,
            exact: false,
        });
        e.action_rank = e.action_rank.max(action_rank(&r.action));
        e.exact = e.exact || exact;
    }
    if by_session.is_empty() {
        return Json(WhyResponse {
            path,
            basename,
            sessions: Vec::new(),
        })
        .into_response();
    }

    // 3. Batched session metadata (one IN-query per corpus; first-wins).
    let ids: Vec<String> = by_session.keys().cloned().collect();
    let ids_ref = &ids;
    let names = &state.session_names.seen();
    let mut meta_futs: Vec<super::CorpusFut<'_, Vec<(String, SessionOut)>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        meta_futs.push(Box::pin(async move {
            ctx.storage
                .sessions_get_many(ids_ref.clone())
                .await
                .map(|rows| {
                    rows.into_iter()
                        .map(|row| {
                            let so = SessionOut::named(kb_name.as_str(), row, names);
                            (so.session_id.clone(), so)
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, error = %e, "sessions_get_many failed");
                    Vec::new()
                })
        }));
    }
    let mut meta: std::collections::BTreeMap<String, SessionOut> =
        std::collections::BTreeMap::new();
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    for (sid, so) in super::buffered_join(meta_futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
    {
        meta.entry(sid).or_insert(so); // first-wins in submission order
    }

    // 4. Build + sort candidates (exact-first, action desc, recency desc), cap.
    let mut candidates: Vec<(String, Agg, SessionOut)> = Vec::new();
    for (sid, agg) in by_session {
        if let Some(so) = meta.remove(&sid) {
            candidates.push((sid, agg, so));
        }
    }
    candidates.sort_by(|a, b| {
        b.1.exact
            .cmp(&a.1.exact)
            .then_with(|| b.1.action_rank.cmp(&a.1.action_rank))
            .then_with(|| b.2.started_at.cmp(&a.2.started_at))
            .then_with(|| a.0.cmp(&b.0))
    });
    candidates.truncate(WHY_MAX_SESSIONS);

    // 5. Decisions + commits of the capped sessions, one batched read each.
    let ids: Vec<String> = candidates.iter().map(|(sid, _, _)| sid.clone()).collect();
    let (mut all_decisions, mut all_commits, rule) = tokio::join!(
        fetch_decisions(&state, &ids),
        fetch_commits(&state, &ids),
        project_rule(&state)
    );
    let mut sessions = Vec::with_capacity(candidates.len());
    for (sid, agg, mut so) in candidates {
        so.name_project(&rule);
        let decisions = all_decisions.remove(&sid).unwrap_or_default();
        let commits = all_commits.remove(&sid).unwrap_or_default();
        sessions.push(WhySessionOut {
            session_id: so.session_id,
            kb: so.kb,
            display_name: so.display_name,
            started_at: so.started_at,
            action: rank_action(agg.action_rank).to_string(),
            confidence: if agg.exact { "exact" } else { "fuzzy" }.to_string(),
            first_user_prompt: so.first_user_prompt,
            outcome: so.outcome,
            harness: so.harness,
            project_key: so.project_key,
            project: so.project,
            decisions,
            commits,
        });
    }

    Json(WhyResponse {
        path,
        basename,
        sessions,
    })
    .into_response()
}

// ---- R3 — `kb recollect` ---------------------------------------------------

const RECOLLECT_DEFAULT_LIMIT: u32 = 8;
const RECOLLECT_MAX_LIMIT: u32 = 30;
/// How many captures a corpus is asked for, one reading after the other. More
/// than a page, so a session ranked just past it still reaches the cross-kb
/// rerank. The next reading is made only while the one before gave fewer than
/// [`RECOLLECT_WANTED`] conversations, which happens when most of the captures
/// are helpers of a few, or belong to sessions a filter leaves out.
const RECOLLECT_DEPTHS: [u32; 3] = [60, 240, 960];
/// The longest the deeper readings of a corpus may take together, and never
/// more than half of what is left of the request's deadline. The answer of the
/// first reading waits for them, and so do the other corpora.
const RECOLLECT_DEEPER_CAP: std::time::Duration = std::time::Duration::from_secs(3);
/// The conversations of the largest page.
const RECOLLECT_WANTED: usize = RECOLLECT_MAX_LIMIT as usize;
/// Most ids a query is given as a list. A filter that keeps more captures is
/// checked on what each reading found.
const RECOLLECT_LIST_MAX: usize = 1_000;

#[derive(Debug, Deserialize)]
pub struct RecollectParams {
    /// Free-text query. Required UNLESS `similar_to` is set (exactly one).
    pub q: Option<String>,
    /// R7 — find sessions similar to THIS session: its indexed digest excerpt
    /// becomes the query and the source session is excluded from the results.
    /// Mutually exclusive with `q`.
    pub similar_to: Option<String>,
    /// Restrict to one project (the `folder` basename or full cwd).
    pub folder: Option<String>,
    /// Restrict to one project, as in the sessions list.
    /// Every filter composes (AND) with the others, and all of them are
    /// applied before the captures are counted.
    pub project: Option<String>,
    /// `day|week|month|year`, back from now. A session is in it when its last
    /// activity is, whenever it began.
    pub since: Option<String>,
    /// Csv of tools, as in the sessions list; an unknown one is a 400.
    pub harness: Option<String>,
    pub limit: Option<u32>,
    /// Optional recollect budget in milliseconds. An arm that misses it is
    /// dropped and named in `degraded` (`error_class: timeout`); absent
    /// means no cap.
    pub deadline_ms: Option<u64>,
    /// `collapsed` (the default) folds a matching sub-agent session into its
    /// root session's row; `flat` keeps every session on its own row. Same
    /// grammar as the sessions list.
    pub tree: Option<String>,
    /// Never a query parameter: the context pack shares one list between the
    /// lanes it composes.
    #[serde(skip)]
    pub(crate) embed_misses: crate::routes::context::EmbedMisses,
    /// Never a query parameter: what `POST /api/sessions/find` adds.
    #[serde(skip)]
    pub(crate) find: RecollectForFind,
}

/// What only `POST /api/sessions/find` asks of [`recollect_compose`].
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct RecollectForFind {
    /// A period in unix seconds, as [`SessionScope`] has it.
    pub from: Option<i64>,
    pub until: Option<i64>,
    /// An error can repeat the words it was asked with: say in the log that
    /// something failed, and not how.
    pub quiet: bool,
}

/// R3 — one recollected session: the match + the SURFACED signals the agent
/// weighs (recency/staleness, errors, commits) and the reasoning preview.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct RecollectSessionOut {
    pub session_id: String,
    pub kb: String,
    pub display_name: String,
    pub started_at: i64,
    pub score: f32,
    /// Whole-day age — a SURFACED staleness signal, never used to drop a hit.
    pub age_days: i64,
    /// `true` past the staleness threshold: the rationale may predate later
    /// rewrites of the same code. Surfaced, never filtered (#27).
    pub stale: bool,
    /// Coarse "did things go wrong" signal (detected error tool-results).
    pub error_count: u32,
    /// Git actions the session shipped (detected, not ground truth).
    pub commit_count: u32,
    pub committed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub first_user_prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub folder: Option<String>,
    /// The digest excerpt — what actually matched.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub summary: Option<String>,
    /// V0029/R3 — the closure (`SessionOut::outcome` verbatim), for the
    /// P10 `closed:` line `kb recollect` prints per hit.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub outcome: Option<String>,
    pub harness: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub project_key: Option<String>,
    // As `project` of the sessions list.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub project: Option<String>,
    /// The best-matching sub-agent session folded into this row, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub helper_session_id: Option<String>,
    /// Its display name.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub helper_name: Option<String>,
    // The other sessions of the same conversation that matched too, best first:
    // they have no row of their own.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<Vec<RecollectWay>>", optional))]
    pub ways: Vec<RecollectWay>,
    // The session it came from; only where `ways` are named.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub origin: Option<kb_core::sessions::links::SessionWay>,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct RecollectWay {
    pub session_id: String,
    pub display_name: String,
    // What matched in this one, and the session it came from.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub origin: Option<kb_core::sessions::links::SessionWay>,
}

/// One capture a search found, best first from 0 among those its filters keep.
pub(super) struct RecollectHit {
    /// #11 — always the CANONICAL (JSONL-recovered) sqlite id, never the raw
    /// lance `kb_session` meta.
    pub(super) session_id: String,
    kb: String,
    summary: Option<String>,
    pub(super) rank: usize,
}

/// The captures of one corpus a search may answer with.
enum Admitted {
    All,
    /// Few enough to be named in the query itself.
    Listed(Vec<String>),
    /// Checked on what the query found.
    Checked(HashSet<String>),
}

impl Admitted {
    fn of(ids: Vec<String>) -> Self {
        if ids.len() > RECOLLECT_LIST_MAX {
            Self::Checked(ids.into_iter().collect())
        } else {
            Self::Listed(ids)
        }
    }

    fn has(&self, id: &str) -> bool {
        match self {
            Self::All | Self::Listed(_) => true,
            Self::Checked(ids) => ids.contains(id),
        }
    }

    /// How many there are; `None` when nobody counted.
    fn count(&self) -> Option<usize> {
        match self {
            Self::All => None,
            Self::Listed(ids) => Some(ids.len()),
            Self::Checked(ids) => Some(ids.len()),
        }
    }
}

/// What one reading of a corpus gave.
struct Reading<T> {
    hits: Vec<T>,
    /// The distinct conversations among `hits`, helpers counted as their root.
    conversations: usize,
    /// No capture that could match is left.
    exhausted: bool,
}

/// Read a corpus deeper until there are enough conversations. `true`: it
/// stopped with fewer, and captures are left that nobody looked at. A deeper
/// reading that fails or is too late takes nothing from the one before it, and
/// all of them together get [`RECOLLECT_DEEPER_CAP`] at most.
async fn read_deeper<T, F>(
    deadline: Option<std::time::Instant>,
    mut read: impl FnMut(u32) -> F,
) -> Result<(Vec<T>, bool), crate::routes::context::QueryErrorClass>
where
    F: std::future::Future<Output = Result<Reading<T>, crate::routes::context::QueryErrorClass>>,
{
    use crate::routes::context::{within_deadline, QueryErrorClass};
    let mut found: Option<Vec<T>> = None;
    // The first reading has the whole deadline.
    let mut until = deadline;
    for depth in RECOLLECT_DEPTHS {
        let got = within_deadline(until, read(depth)).await;
        match got.unwrap_or(Err(QueryErrorClass::Timeout)) {
            Ok(r) if r.exhausted || r.conversations >= RECOLLECT_WANTED => {
                return Ok((r.hits, false));
            }
            Ok(r) => {
                if found.is_none() {
                    let now = std::time::Instant::now();
                    let share = deadline.map(|d| d.saturating_duration_since(now) / 2);
                    let share = share.map_or(RECOLLECT_DEEPER_CAP, |s| s.min(RECOLLECT_DEEPER_CAP));
                    until = Some(now + share);
                }
                found = Some(r.hits);
            }
            Err(class) => return found.map(|hits| (hits, true)).ok_or(class),
        }
    }
    Ok((found.unwrap_or_default(), true))
}

/// One corpus and what is searched for in it.
struct RecollectCorpus<'a> {
    kb: &'a kb_core::types::KbName,
    storage: &'a kb_core::storage::actor::StorageHandle,
    rows: kb_core::storage::lance::RowFilter,
    q: &'a str,
    /// `None`: words only.
    vector: Option<Vec<f32>>,
    admitted: Admitted,
    /// Count a helper as its root.
    fold: bool,
    /// Count the parts of a chain as one conversation.
    chains: bool,
    /// Count the ways of a conversation as one. `None`: each by itself.
    ways: Option<&'a kb_core::sessions::shared::Shares>,
    /// A session that is never in the answer.
    exclude: Option<&'a str>,
    /// A conversation that is short ([`kb_core::sessions::is_short_run`]) is
    /// given, and not counted: many of them are runs an agent started, and as
    /// many as are wanted would leave no place for the person's own.
    short_uncounted: bool,
    /// See [`RecollectForFind::quiet`].
    quiet: bool,
}

impl RecollectCorpus<'_> {
    async fn read(
        &self,
        depth: u32,
    ) -> Result<Reading<RecollectHit>, crate::routes::context::QueryErrorClass> {
        let q = self.q.to_string();
        let vector = self.vector.clone();
        let rows = match (&self.admitted, vector) {
            (Admitted::Listed(ids), vector) => {
                self.storage
                    .ranked_among(q, vector, depth, self.rows, ids.clone())
                    .await
            }
            (_, Some(vector)) => {
                self.storage
                    .hybrid_query_in(q, vector, depth, self.rows)
                    .await
            }
            (_, None) => self.storage.bm25_query_in(q, depth, false, self.rows).await,
        };
        let rows = rows.map_err(|e| {
            if self.quiet {
                tracing::warn!(kb = %self.kb, "a search in conversations failed");
            } else {
                tracing::warn!(kb = %self.kb, error = %e, "recollect query failed");
            }
            crate::routes::context::classify_query_error(&e.to_string())
        })?;
        let ran_out = rows.len() < depth as usize;
        // Keep only session digests, and dense-rank them. Identity is carried
        // as the lance artifact id — NOT `d.kb_session`, which is the raw
        // `<meta name="kb-session">` value and can be a capture-hook-dirty
        // hint (trailing dash / truncation, #11); the canonical session id
        // is resolved below via the sqlite `artifact_id` join.
        let found: Vec<(String, Option<String>)> = rows
            .into_iter()
            .filter(|d| {
                d.kb_category.as_deref() == Some(kb_core::sessions::MEMORY_SESSION_CATEGORY)
                    && self.admitted.has(&d.id)
            })
            .map(|d| (d.id, d.summary))
            .collect();
        let exhausted = ran_out || self.admitted.count().is_some_and(|n| found.len() >= n);
        if found.is_empty() {
            return Ok(Reading {
                hits: Vec::new(),
                conversations: 0,
                exhausted,
            });
        }
        let artifact_ids = found.iter().map(|(id, _)| id.clone()).collect();
        let captures = self.storage.sessions_get_by_artifact_ids(artifact_ids);
        let captures = captures.await.map_err(|e| {
            tracing::warn!(kb = %self.kb, error = %e, "sessions_get_by_artifact_ids failed");
            crate::routes::context::classify_query_error(&e.to_string())
        })?;
        let mut conversations: HashSet<String> = HashSet::new();
        let mut by_artifact: HashMap<String, String> = HashMap::new();
        for c in captures {
            let short = self.short_uncounted
                && c.segment_of.is_none()
                && c.root_session_id.is_none()
                && kb_core::sessions::is_short_run(u64::from(c.user_turns));
            if self.exclude != Some(c.session_id.as_str()) && !short {
                let root = c.root_session_id.filter(|root| {
                    self.fold && *root != c.session_id && self.exclude != Some(root.as_str())
                });
                let whole = root.or(c.segment_of.filter(|_| self.chains));
                let whole = whole.unwrap_or_else(|| c.session_id.clone());
                conversations.insert(match self.ways {
                    Some(ways) => ways.conversation(&whole),
                    None => whole,
                });
            }
            by_artifact.insert(c.artifact_id, c.session_id);
        }
        let hits = found
            .into_iter()
            .enumerate()
            .filter_map(|(rank, (artifact_id, summary))| {
                Some(RecollectHit {
                    session_id: by_artifact.get(&artifact_id)?.clone(),
                    kb: self.kb.as_str().to_string(),
                    summary,
                    rank,
                })
            })
            .collect();
        Ok(Reading {
            hits,
            conversations: conversations.len(),
            exhausted,
        })
    }
}

/// The captures of a corpus that `scope` keeps, once its search index is ready.
async fn admitted_captures(
    kb: &kb_core::types::KbName,
    storage: &kb_core::storage::actor::StorageHandle,
    scope: &SessionScope,
) -> Result<Admitted, crate::routes::context::QueryErrorClass> {
    // ensure_* returns Ok when the index already exists; a real Err
    // would make the query fail with a less-specific message. Skip
    // this corpus (invariant #28) rather than swallow-and-continue.
    storage.ensure_fts_index().await.map_err(|e| {
        tracing::warn!(kb = %kb, error = %e, "recollect: ensure_fts_index failed; skipping corpus");
        crate::routes::context::classify_query_error(&e.to_string())
    })?;
    if scope.keeps_all() {
        return Ok(Admitted::All);
    }
    let ids = storage.sessions_in_scope(scope.clone()).await;
    ids.map(Admitted::of).map_err(|e| {
        tracing::warn!(kb = %kb, error = %e, "recollect: sessions_in_scope failed; skipping corpus");
        crate::routes::context::classify_query_error(&e.to_string())
    })
}

/// What [`word_hits`] found.
#[derive(Default)]
pub(super) struct WordHits {
    /// Best first in each corpus, one corpus after the other.
    pub hits: Vec<RecollectHit>,
    /// The corpora that did not answer, as lane `words`.
    pub degraded: Vec<crate::routes::context::DegradedLane>,
    /// Captures are left that nobody looked at.
    pub more: bool,
    /// Every corpus asked was silent.
    pub silent: bool,
}

/// The word half of recollect by itself: the captures `scope` keeps that have
/// words of `q`, in every corpus, helpers counted as their root and the `ways` of
/// a conversation as one. No model has a part in it. Nothing of `q` reaches the
/// log.
pub(super) async fn word_hits(
    state: &KbHandles,
    q: &str,
    scope: &SessionScope,
    ways: &kb_core::sessions::shared::Shares,
    deadline: Option<std::time::Instant>,
) -> WordHits {
    use crate::routes::context::{degraded_of, within_deadline, QueryErrorClass};
    let transcripts = kb_core::storage::lance::RowFilter::Transcripts;
    let corpora = state
        .corpora_holding(state.kbs.iter().collect(), transcripts, deadline)
        .await;
    type Answer = Result<(Vec<RecollectHit>, bool), QueryErrorClass>;
    let mut futs: Vec<super::CorpusFut<'_, Answer>> = Vec::new();
    for &(kb, ctx, rows) in &corpora {
        futs.push(Box::pin(async move {
            let ready = admitted_captures(kb, &ctx.storage, scope);
            let admitted = within_deadline(deadline, ready)
                .await
                .unwrap_or(Err(QueryErrorClass::Timeout))?;
            if admitted.count() == Some(0) {
                return Ok((Vec::new(), false));
            }
            let corpus = RecollectCorpus {
                kb,
                storage: &ctx.storage,
                rows,
                q,
                vector: None,
                admitted,
                fold: true,
                chains: true,
                ways: Some(ways),
                exclude: None,
                short_uncounted: true,
                quiet: true,
            };
            read_deeper(deadline, |depth| corpus.read(depth)).await
        }));
    }
    let mut found = WordHits::default();
    for (answer, (kb, ..)) in super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .zip(&corpora)
    {
        match answer {
            Ok((hits, more)) => {
                found.hits.extend(hits);
                found.more |= more;
            }
            Err(class) => found
                .degraded
                .push(degraded_of(kb.as_str(), "words", class)),
        }
    }
    found.silent = !corpora.is_empty() && found.degraded.len() == corpora.len();
    found
}

/// One result row after folding: whose row it is, and which of the ranked
/// hits (by index) give its position and name its helper.
#[derive(Debug, PartialEq, Eq)]
struct FoldedRow {
    session_id: String,
    best: usize,
    helper: Option<usize>,
}

/// Fold helper hits into their root's row. `ranked` is best first, each entry
/// `(session_id, root to fold into)`. A row takes the place of its best hit,
/// so the order of rows is the order of the ranking.
fn fold_helpers(ranked: &[(String, Option<String>)]) -> Vec<FoldedRow> {
    let mut rows: Vec<FoldedRow> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    for (i, (sid, root)) in ranked.iter().enumerate() {
        let target = root.as_deref().unwrap_or(sid);
        let slot = match at.get(target) {
            Some(&slot) => slot,
            None => {
                rows.push(FoldedRow {
                    session_id: target.to_string(),
                    best: i,
                    helper: None,
                });
                at.insert(target, rows.len() - 1);
                rows.len() - 1
            }
        };
        if root.is_some() && rows[slot].helper.is_none() {
            rows[slot].helper = Some(i);
        }
    }
    rows
}

/// Put the rows of one conversation together, after the ranking: the first of
/// them keeps its place and names the others. No score changes, and the rows of
/// different conversations stay in their order.
fn fold_ways(
    rows: Vec<FoldedRow>,
    conversation: impl Fn(&str) -> String,
) -> Vec<(FoldedRow, Vec<String>)> {
    let mut out: Vec<(FoldedRow, Vec<String>)> = Vec::new();
    let mut at: std::collections::BTreeMap<String, usize> = Default::default();
    for row in rows {
        match at.entry(conversation(&row.session_id)) {
            Entry::Occupied(first) => out[*first.get()].1.push(row.session_id),
            Entry::Vacant(place) => {
                place.insert(out.len());
                out.push((row, Vec::new()));
            }
        }
    }
    out
}

/// Session rows by canonical id across every corpus that has them (one
/// IN-query per corpus; first wins).
async fn session_rows_by_id(
    state: &KbHandles,
    ids: &[String],
) -> std::collections::BTreeMap<String, SessionOut> {
    session_rows_until(state, ids, None, "").await.0
}

/// [`session_rows_by_id`], by `deadline`. When a row is missing, also the
/// corpora that did not answer, as lane `lane`: it may be theirs.
pub(super) async fn session_rows_until(
    state: &KbHandles,
    ids: &[String],
    deadline: Option<std::time::Instant>,
    lane: &str,
) -> (
    std::collections::BTreeMap<String, SessionOut>,
    Vec<crate::routes::context::DegradedLane>,
) {
    use crate::routes::context::{classify_query_error, degraded_of, within_deadline};
    use crate::routes::context::{DegradedLane, QueryErrorClass};
    type Answer = Result<Vec<(String, SessionOut)>, DegradedLane>;
    let names = &state.session_names.seen();
    let mut futs: Vec<super::CorpusFut<'_, Answer>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            let read = ctx.storage.sessions_get_many(ids.to_vec());
            let class = match within_deadline(deadline, read).await {
                Ok(Ok(rows)) => {
                    let named = rows.into_iter().map(|row| {
                        let so = SessionOut::named(kb_name.as_str(), row, names);
                        (so.session_id.clone(), so)
                    });
                    let named: Vec<(String, SessionOut)> = named.collect();
                    return Ok(named);
                }
                Ok(Err(e)) => classify_query_error(&e.to_string()),
                Err(()) => QueryErrorClass::Timeout,
            };
            tracing::warn!(kb = %kb_name, ?class, "session rows by id: no answer");
            Err(degraded_of(kb_name.as_str(), lane, class))
        }));
    }
    let mut out = std::collections::BTreeMap::new();
    let mut silent = Vec::new();
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    for answer in super::buffered_join(futs, state.fanout_cap).await {
        match answer {
            Ok(rows) => {
                for (sid, so) in rows {
                    out.entry(sid).or_insert(so);
                }
            }
            Err(lane) => silent.push(lane),
        }
    }
    if ids.iter().all(|id| out.contains_key(id)) {
        silent.clear();
    }
    (out, silent)
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct RecollectResponse {
    pub sessions: Vec<RecollectSessionOut>,
    pub ms: u64,
    /// Swallowed per-corpus failures. Absent when empty so a healthy
    /// recollect stays byte-identical.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        feature = "ts-export",
        ts(as = "Option<Vec<crate::routes::context::DegradedLane>>", optional)
    )]
    pub degraded: Vec<crate::routes::context::DegradedLane>,
    /// `true`: there are fewer conversations here than the largest page
    /// holds, and the search stopped before it had looked at every capture
    /// the filters keep. Others may match. Absent otherwise.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<bool>", optional))]
    pub more_not_read: bool,
}

fn since_window_secs(s: &str) -> Option<i64> {
    match s.trim() {
        "day" => Some(86_400),
        "week" => Some(7 * 86_400),
        "month" => Some(30 * 86_400),
        "year" => Some(365 * 86_400),
        _ => None,
    }
}

/// `POST /api/sessions/backfill-project-key[?apply=true]` — fill NULL
/// `sessions.project_key` from the path already on each row, in every
/// configured kb.
///
/// Dry-run unless `apply=true`. Every write goes through the kb's storage
/// actor (`StorageHandle::sessions_backfill_project_key`), so the daemon
/// stays the single writer of `index.db` and a run that changed rows bumps
/// the index generation. The CLI used to open each `index.db` itself while
/// the daemon was serving it; it now calls this route and keeps the direct
/// open only for "no daemon running".
#[derive(Debug, Deserialize, Default)]
pub struct BackfillProjectKeyParams {
    #[serde(default)]
    pub apply: bool,
}

#[derive(Debug, Serialize)]
pub struct BackfillProjectKeyKb {
    pub kb: String,
    pub would_change: u64,
    pub changed: u64,
}

#[derive(Debug, Serialize)]
pub struct BackfillProjectKeyResponse {
    pub apply: bool,
    pub would_change: u64,
    pub changed: u64,
    pub kbs: Vec<BackfillProjectKeyKb>,
    /// kbs whose backfill failed (closed error class, never the raw text).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub degraded: Vec<crate::routes::context::DegradedLane>,
}

/// V0047 — `POST /api/sessions/backfill-tree?apply=`: fill ONLY NULL
/// lineage columns (`parent_session_id` / `root_session_id` /
/// `project_slug`) on omp rows, from the CLI's host-side tree walk.
/// Cap 500 items/request (400 over cap, never truncation); 400 on unsafe
/// tokens. Counts: `would_change`/`changed` are rows, `unmatched` is
/// items. Same operator posture as `backfill-project-key`.
#[derive(Debug, Deserialize, Default)]
pub struct BackfillTreeParams {
    #[serde(default)]
    pub apply: bool,
}

#[derive(Debug, Deserialize)]
pub struct BackfillTreeItem {
    pub session_id: String,
    #[serde(default)]
    pub parent_session_id: Option<String>,
    #[serde(default)]
    pub root_session_id: Option<String>,
    #[serde(default)]
    pub project_slug: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct BackfillTreeBody {
    #[serde(default)]
    pub items: Vec<BackfillTreeItem>,
}

#[derive(Debug, Serialize)]
pub struct BackfillTreeKb {
    pub kb: String,
    pub would_change: u64,
    pub changed: u64,
    pub unmatched: u64,
}

#[derive(Debug, Serialize)]
pub struct BackfillTreeResponse {
    pub apply: bool,
    pub would_change: u64,
    pub changed: u64,
    pub unmatched: u64,
    pub kbs: Vec<BackfillTreeKb>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub degraded: Vec<crate::routes::context::DegradedLane>,
}

pub(crate) fn is_plain_token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.as_bytes()
            .iter()
            .all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b':' | b'-'))
}

/// V0047 — backfill-tree items after validation: one `(session_id,
/// parent, root, project_slug)` tuple per posted item.
type ValidatedTreeItems = Vec<(String, Option<String>, Option<String>, Option<String>)>;

fn validate_backfill_tree_body(
    body: &BackfillTreeBody,
) -> Result<ValidatedTreeItems, kb_core::Error> {
    if body.items.len() > 500 {
        return Err(kb_core::Error::BadRequest(
            "backfill-tree: at most 500 items per request".into(),
        ));
    }
    let mut out = Vec::with_capacity(body.items.len());
    for it in &body.items {
        if !is_plain_token(&it.session_id) {
            return Err(kb_core::Error::BadRequest(
                "backfill-tree: unsafe session_id".into(),
            ));
        }
        let check = |v: &Option<String>| -> Result<Option<String>, kb_core::Error> {
            match v {
                None => Ok(None),
                Some(s) => {
                    if is_plain_token(s) {
                        Ok(Some(s.clone()))
                    } else {
                        Err(kb_core::Error::BadRequest(
                            "backfill-tree: unsafe lineage token".into(),
                        ))
                    }
                }
            }
        };
        // `project_slug` is the capture slug charset ([a-z0-9._-]{1,64},
        // same as `meta_project_slug`), not the loose `is_plain_token`.
        let check_slug = |v: &Option<String>| -> Result<Option<String>, kb_core::Error> {
            match v {
                None => Ok(None),
                Some(s) => {
                    let valid = !s.is_empty()
                        && s.len() <= 64
                        && s.as_bytes().iter().all(|&c| {
                            c.is_ascii_lowercase()
                                || c.is_ascii_digit()
                                || matches!(c, b'.' | b'_' | b'-')
                        });
                    if valid {
                        Ok(Some(s.clone()))
                    } else {
                        Err(kb_core::Error::BadRequest(
                            "backfill-tree: unsafe project_slug".into(),
                        ))
                    }
                }
            }
        };
        out.push((
            it.session_id.clone(),
            check(&it.parent_session_id)?,
            check(&it.root_session_id)?,
            check_slug(&it.project_slug)?,
        ));
    }
    Ok(out)
}

pub async fn backfill_tree(
    State(state): State<Arc<KbHandles>>,
    Query(params): Query<BackfillTreeParams>,
    Json(body): Json<BackfillTreeBody>,
) -> impl IntoResponse {
    let apply = params.apply;
    let items = match validate_backfill_tree_body(&body) {
        Ok(v) => v,
        Err(e) => return error_to_problem_json(&e).into_response(),
    };
    type Part = (
        String,
        Result<(u64, u64, u64), crate::routes::context::QueryErrorClass>,
    );
    let mut futs: Vec<super::CorpusFut<'_, Part>> = Vec::new();
    for (kb_name, ctx) in state.kbs.iter() {
        let items = items.clone();
        futs.push(Box::pin(async move {
            let r = match ctx.storage.sessions_backfill_tree(apply, items).await {
                Ok(v) => Ok(v),
                Err(e) => {
                    tracing::warn!(kb = %kb_name, error = %e, "backfill-tree failed");
                    Err(crate::routes::context::classify_query_error(&e.to_string()))
                }
            };
            (kb_name.as_str().to_string(), r)
        }));
    }
    let mut resp = BackfillTreeResponse {
        apply,
        would_change: 0,
        changed: 0,
        unmatched: 0,
        kbs: Vec::new(),
        degraded: Vec::new(),
    };
    for (kb, r) in super::buffered_join(futs, state.fanout_cap).await {
        match r {
            Ok((would, did, unmatched)) => {
                resp.would_change += would;
                resp.changed += did;
                resp.unmatched += unmatched;
                resp.kbs.push(BackfillTreeKb {
                    kb,
                    would_change: would,
                    changed: did,
                    unmatched,
                });
            }
            Err(class) => resp.degraded.push(crate::routes::context::degraded_of(
                &kb,
                "backfill-tree",
                class,
            )),
        }
    }
    Json(resp).into_response()
}

pub async fn backfill_project_key(
    State(state): State<Arc<KbHandles>>,
    Query(params): Query<BackfillProjectKeyParams>,
) -> impl IntoResponse {
    let apply = params.apply;
    type Part = (
        String,
        Result<(u64, u64), crate::routes::context::QueryErrorClass>,
    );
    let mut futs: Vec<super::CorpusFut<'_, Part>> = Vec::new();
    for (kb_name, ctx) in state.kbs.iter() {
        futs.push(Box::pin(async move {
            let r = match ctx.storage.sessions_backfill_project_key(apply).await {
                Ok(v) => Ok(v),
                Err(e) => {
                    tracing::warn!(kb = %kb_name, error = %e, "backfill-project-key failed");
                    Err(crate::routes::context::classify_query_error(&e.to_string()))
                }
            };
            (kb_name.as_str().to_string(), r)
        }));
    }
    let mut resp = BackfillProjectKeyResponse {
        apply,
        would_change: 0,
        changed: 0,
        kbs: Vec::new(),
        degraded: Vec::new(),
    };
    for (kb, r) in super::buffered_join(futs, state.fanout_cap).await {
        match r {
            Ok((would, did)) => {
                resp.would_change += would;
                resp.changed += did;
                resp.kbs.push(BackfillProjectKeyKb {
                    kb,
                    would_change: would,
                    changed: did,
                });
            }
            Err(class) => resp.degraded.push(crate::routes::context::degraded_of(
                &kb,
                "backfill-project-key",
                class,
            )),
        }
    }
    Json(resp)
}

/// `GET /api/sessions/recollect?q=&folder=&project=&since=&harness=&limit=`
/// (R3) — semantic "has something like this been done?" over the R1 insight digests. Federated
/// hybrid (or BM25) search restricted to session digests, re-ranked
/// deterministically by relevance × recency with the success / error / recency
/// signals SURFACED (never buried) and a query-time staleness flag. Pull-only:
/// the agent invokes it deliberately; nothing is auto-injected.
pub async fn recollect(
    State(state): State<Arc<KbHandles>>,
    Query(params): Query<RecollectParams>,
) -> impl IntoResponse {
    match recollect_compose(state, params).await {
        Ok(out) => Json(out).into_response(),
        Err(resp) => resp,
    }
}

/// The recollect engine, split out of the axum handler so a SECOND
/// in-process caller can compose it without an HTTP round-trip: CT-D1's
/// `GET /api/context` pack (`routes::context`) uses it for the session
/// POINTERS lane. R0/R1/R3 are untouched by that reuse — this function
/// returns exactly what it always returned (digest excerpts + surfaced
/// signals, never transcript bodies), and the pack narrows it further
/// rather than widening it.
///
/// Takes its arguments OWNED, exactly as the extractors delivered them, so
/// the body below is unchanged from the handler it was lifted out of.
#[allow(clippy::result_large_err)]
pub(crate) async fn recollect_compose(
    state: Arc<KbHandles>,
    params: RecollectParams,
) -> Result<RecollectResponse, Response> {
    let started = std::time::Instant::now();
    // R7 — exactly one of `q` / `similar_to`. With `similar_to`, the source
    // session's indexed digest excerpt becomes the query (digest-vs-digest),
    // and the source is excluded from the results.
    let q_param = params.q.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let similar_to = params
        .similar_to
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let (q, exclude_session) = match (q_param, similar_to) {
        (Some(_), Some(_)) => {
            return Err(error_to_problem_json(&kb_core::Error::BadRequest(
                "pass exactly one of q / similar_to, not both".into(),
            )));
        }
        (Some(q), None) => (q.to_string(), None),
        (None, Some(sid)) => match resolve_session_digest_query(&state, sid).await {
            Some(text) if !text.trim().is_empty() => (text, Some(sid.to_string())),
            _ => {
                return Err(error_to_problem_json(&kb_core::Error::NotFound(format!(
                    "session {sid} has no indexed digest to compare against"
                ))));
            }
        },
        (None, None) => {
            return Err(error_to_problem_json(&kb_core::Error::BadRequest(
                "q or similar_to is required".into(),
            )));
        }
    };
    let limit = params
        .limit
        .unwrap_or(RECOLLECT_DEFAULT_LIMIT)
        .clamp(1, RECOLLECT_MAX_LIMIT) as usize;
    let tree_collapsed = parse_tree(params.tree.as_deref())?;
    let harness = parse_harness_csv(params.harness.as_deref().unwrap_or_default())?;

    let deadline = crate::routes::context::deadline_at(params.deadline_ms);
    if deadline.is_some_and(|d| {
        d.saturating_duration_since(std::time::Instant::now())
            .is_zero()
    }) {
        let degraded = state
            .kbs
            .keys()
            .map(|name| {
                crate::routes::context::degraded_of(
                    name.as_str(),
                    "recollect",
                    crate::routes::context::QueryErrorClass::Timeout,
                )
            })
            .collect();
        return Ok(RecollectResponse {
            sessions: Vec::new(),
            ms: started.elapsed().as_millis() as u64,
            degraded,
            more_not_read: false,
        });
    }

    // Only a corpus with transcripts can answer. The others are left out before
    // the embed below and the fan-out, and get no `degraded` entry.
    let corpora = state
        .corpora_holding(
            state.kbs.iter().collect(),
            kb_core::storage::lance::RowFilter::Transcripts,
            deadline,
        )
        .await;

    // Embed the query once per distinct embedder model (mirrors recall).
    let mut vec_by_model: std::collections::HashMap<&'static str, Vec<f32>> =
        std::collections::HashMap::new();
    // A3-5 — models whose query embed failed or was too slow; their
    // corpora fall back to BM25 and are named (lane `recollect.vector`).
    let mut embed_failures: std::collections::HashMap<
        &'static str,
        crate::routes::context::QueryErrorClass,
    > = std::collections::HashMap::new();
    for (_, ctx, _) in &corpora {
        if let Some(emb) = &ctx.embedder {
            let model = crate::embed_cache::embedder_model_name(emb);
            if embed_failures.contains_key(model) {
                continue;
            }
            if let std::collections::hash_map::Entry::Vacant(slot) = vec_by_model.entry(model) {
                match crate::routes::context::embed_within_share(
                    deadline,
                    &params.embed_misses,
                    model,
                    crate::embed_cache::embed_query_in_memory(&state.embed_cache, emb, &q),
                )
                .await
                {
                    Ok(Ok(out)) => {
                        slot.insert(out.vec);
                    }
                    Ok(Err(e)) => {
                        if params.find.quiet {
                            tracing::warn!(
                                model,
                                "a search in conversations: no embedding; words only"
                            );
                        } else {
                            tracing::warn!(model, error = %e, "recollect: query embed failed; falling back to keyword");
                        }
                        embed_failures
                            .insert(model, crate::routes::context::QueryErrorClass::Embed);
                    }
                    Err(()) => {
                        tracing::warn!(
                            model,
                            "recollect: query embed missed its share of deadline_ms; falling back to keyword"
                        );
                        embed_failures
                            .insert(model, crate::routes::context::QueryErrorClass::Timeout);
                    }
                }
            }
        }
    }

    // 1. Which sessions may answer, decided before any capture is counted.
    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let asked_project = params.project.as_deref().map(str::trim).unwrap_or_default();
    // Without a project to look for, the rule is only read for the rows found.
    let rule = if asked_project.is_empty() {
        None
    } else {
        Some(project_rule(&state).await)
    };
    let scope = SessionScope {
        project: rule
            .as_ref()
            .map(|r| r.asked(asked_project))
            .unwrap_or_default(),
        folder: params
            .folder
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        from: params
            .since
            .as_deref()
            .and_then(since_window_secs)
            .map(|w| now_unix - w)
            .or(params.find.from),
        until: params.find.until,
        harness,
    };

    // 2. Per-corpus search over the session digests.
    // R7 — the source session is never "similar to itself".
    let exclude = exclude_session.as_deref();
    let q_ref = q.as_str();
    let scope_ref = &scope;
    let vbm = &vec_by_model;
    let efm = &embed_failures;
    let quiet = params.find.quiet;
    // Which sessions are ways of one conversation. Late: each is its own.
    let known = crate::session_links::known(&state);
    let known = crate::routes::context::within_deadline(deadline, known)
        .await
        .unwrap_or_default();
    let shares = Some(&known.shares);
    type Answer = (
        Vec<RecollectHit>,
        Option<crate::routes::context::DegradedLane>,
        bool,
    );
    let mut futs: Vec<super::CorpusFut<'_, Answer>> = Vec::new();
    for &(kb_name, ctx, filter) in &corpora {
        futs.push(Box::pin(async move {
            let miss = |lane: &str, class: crate::routes::context::QueryErrorClass| {
                Some(crate::routes::context::degraded_of(
                    kb_name.as_str(),
                    lane,
                    class,
                ))
            };
            let ready = admitted_captures(kb_name, &ctx.storage, scope_ref);
            let admitted = crate::routes::context::within_deadline(deadline, ready)
                .await
                .unwrap_or(Err(crate::routes::context::QueryErrorClass::Timeout));
            let admitted = match admitted {
                Ok(a) if a.count() == Some(0) => return (Vec::new(), None, false),
                Ok(a) => a,
                Err(class) => return (Vec::new(), miss("recollect", class), false),
            };
            // Model name is cached beside the mutex, so no embedder guard
            // is taken here (and none can cross an await, #15).
            let model = ctx
                .embedder
                .as_ref()
                .map(crate::embed_cache::embedder_model_name);
            let re_embedding = ctx.re_embedding().await;
            let vector = model
                .filter(|_| !re_embedding)
                .and_then(|m| vbm.get(m).cloned());
            let embed_miss = match (model, &vector) {
                (Some(_), None) if re_embedding => miss(
                    "recollect.vector",
                    crate::routes::context::QueryErrorClass::Reembed,
                ),
                (Some(m), None) => miss(
                    "recollect.vector",
                    efm.get(m)
                        .copied()
                        .unwrap_or(crate::routes::context::QueryErrorClass::Embed),
                ),
                _ => None,
            };
            let corpus = RecollectCorpus {
                kb: kb_name,
                storage: &ctx.storage,
                rows: filter,
                q: q_ref,
                vector,
                admitted,
                fold: tree_collapsed,
                chains: quiet,
                ways: shares.filter(|_| tree_collapsed),
                exclude,
                short_uncounted: false,
                quiet,
            };
            match read_deeper(deadline, |depth| corpus.read(depth)).await {
                Ok((hits, more)) => (hits, embed_miss, more),
                Err(class) => (Vec::new(), miss("recollect", class), false),
            }
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let mut degraded = Vec::new();
    let mut raw_hits: Vec<RecollectHit> = Vec::new();
    let mut more_not_read = false;
    for (hits, lane, more) in super::buffered_join(futs, state.fanout_cap).await {
        raw_hits.extend(hits);
        degraded.extend(lane);
        more_not_read |= more;
    }
    if raw_hits.is_empty() {
        return Ok(RecollectResponse {
            sessions: Vec::new(),
            ms: started.elapsed().as_millis() as u64,
            degraded,
            more_not_read,
        });
    }

    // 3. Dedup by session id (best/lowest rank; first-wins on ties). The
    // source of `similar_to` is left out here, so it takes no result slot.
    let mut best: std::collections::BTreeMap<String, RecollectHit> =
        std::collections::BTreeMap::new();
    for h in raw_hits {
        if Some(h.session_id.as_str()) == exclude {
            continue;
        }
        match best.get(&h.session_id) {
            Some(prev) if prev.rank <= h.rank => {}
            _ => {
                best.insert(h.session_id.clone(), h);
            }
        }
    }

    // 4. Batch session metadata (one IN-query per corpus; first-wins) and
    // build the rerank candidates.
    let ids: Vec<String> = best.keys().cloned().collect();
    let mut meta = session_rows_by_id(&state, &ids).await;
    let rule = match rule {
        Some(rule) => rule,
        None => project_rule(&state).await,
    };
    let mut cands: Vec<kb_core::sessions::RecollectCandidate> = Vec::new();
    let mut joined: std::collections::BTreeMap<String, (RecollectHit, SessionOut)> =
        std::collections::BTreeMap::new();
    for (sid, hit) in best {
        let Some(so) = meta.remove(&sid) else {
            continue;
        };
        cands.push(kb_core::sessions::RecollectCandidate {
            session_id: sid.clone(),
            rank: hit.rank,
            started_at: so.started_at,
            error_count: so.error_count,
        });
        joined.insert(sid, (hit, so));
    }
    kb_core::sessions::recollect_order(&mut cands, now_unix);

    // 5. Fold helpers into their root, after ranking so the order is the
    // ranking's own, and before the cap so a page holds `limit` rows. A hit
    // whose root has no row stays as it is. So does a helper of the
    // `similar_to` source: that session is never returned.
    let root_of = |sid: &str| -> Option<String> {
        if !tree_collapsed {
            return None;
        }
        let root = joined.get(sid)?.1.root_session_id.as_deref()?;
        (root != sid && Some(root) != exclude).then(|| root.to_string())
    };
    let wanted: Vec<(String, Option<String>)> = cands
        .iter()
        .map(|c| (c.session_id.clone(), root_of(&c.session_id)))
        .collect();
    let mut missing: Vec<String> = wanted
        .iter()
        .filter_map(|(_, root)| root.clone())
        .filter(|root| !joined.contains_key(root))
        .collect();
    missing.sort();
    missing.dedup();
    let parents = if missing.is_empty() {
        std::collections::BTreeMap::new()
    } else {
        session_rows_by_id(&state, &missing).await
    };
    let ranked: Vec<(String, Option<String>)> = wanted
        .into_iter()
        .map(|(sid, root)| {
            let root = root.filter(|r| joined.contains_key(r) || parents.contains_key(r));
            (sid, root)
        })
        .collect();
    // The ways of one conversation repeat each other, so they are one row; the
    // same `tree=flat` keeps each on its own.
    let mut rows = fold_ways(fold_helpers(&ranked), |sid| {
        if tree_collapsed {
            known.shares.conversation(sid)
        } else {
            sid.to_string()
        }
    });
    // Another corpus may have filled the page.
    more_not_read &= rows.len() < RECOLLECT_WANTED;
    rows.truncate(limit);

    // 6. Capped set: commit count + staleness + assemble. Every session's
    // commits are read in one batch.
    let ids: Vec<String> = rows.iter().map(|(r, _)| r.session_id.clone()).collect();
    let commits_by_session = fetch_commits(&state, &ids).await;
    let mut sessions = Vec::with_capacity(rows.len());
    for (row, ways) in rows {
        // The hit that ranked the row: its score and matching excerpt.
        let c = &cands[row.best];
        let Some((hit, _)) = joined.get(&c.session_id) else {
            continue;
        };
        // The session the row is about, which is the hit's unless folded.
        let own = joined.get(&row.session_id);
        let Some(so) = own
            .map(|(_, so)| so)
            .or_else(|| parents.get(&row.session_id))
        else {
            continue;
        };
        let kb = own.map_or_else(|| so.kb.clone(), |(h, _)| h.kb.clone());
        let helper = row
            .helper
            .and_then(|i| joined.get(&cands[i].session_id))
            .map(|(_, h)| (h.session_id.clone(), h.display_name.clone()));
        let (helper_session_id, helper_name) = helper.unzip();
        let ways = ways.into_iter().filter_map(|id| {
            let hit = joined.get(&id);
            let so = hit.map(|(_, so)| so).or_else(|| parents.get(&id))?;
            Some(RecollectWay {
                display_name: so.display_name.clone(),
                summary: hit.and_then(|(h, _)| h.summary.clone()),
                origin: known.origin_of(&state, &id),
                session_id: id,
            })
        });
        let ways: Vec<RecollectWay> = ways.collect();
        let origin = if ways.is_empty() {
            None
        } else {
            known.origin_of(&state, &so.session_id)
        };
        let project = rule.project_of(so.project_facts()).map(|p| p.id);
        let commit_count = commits_by_session.get(&so.session_id).map_or(0, Vec::len);
        let age_days = kb_core::sessions::session_age_days(so.started_at, now_unix);
        sessions.push(RecollectSessionOut {
            session_id: so.session_id.clone(),
            kb,
            display_name: so.display_name.clone(),
            started_at: so.started_at,
            score: kb_core::sessions::recollect_score(c.rank, c.started_at, now_unix),
            age_days,
            stale: age_days > kb_core::sessions::RECOLLECT_STALE_AFTER_DAYS,
            error_count: so.error_count,
            commit_count: commit_count as u32,
            committed: commit_count > 0,
            first_user_prompt: so.first_user_prompt.clone(),
            folder: so.folder.clone(),
            summary: hit.summary.clone(),
            outcome: so.outcome.clone(),
            harness: so.harness.clone(),
            project_key: so.project_key.clone(),
            project,
            helper_session_id,
            helper_name,
            ways,
            origin,
        });
    }

    Ok(RecollectResponse {
        sessions,
        ms: started.elapsed().as_millis() as u64,
        degraded,
        more_not_read,
    })
}

/// `GET /api/sessions/{session_id}` — the enrichment + memory id list
/// for one session. 404 when no kb holds a matching row.
pub async fn get(
    State(state): State<Arc<KbHandles>>,
    Path(session_id): Path<String>,
) -> impl IntoResponse {
    let Some(mut session) = find_session(&state, &session_id).await else {
        return error_to_problem_json(&kb_core::Error::NotFound(format!("session {session_id}")));
    };
    session.name_project(&project_rule(&state).await);
    annotate_segments(&state, std::slice::from_mut(&mut session)).await;
    annotate_child_counts(&state, std::slice::from_mut(&mut session)).await;
    let known = crate::session_links::known(&state).await;
    session.is_of(known.of_family(&session.session_id));
    let ways = known.ways_of(&state, &session.session_id);
    let continued_in = ways.continued_in();
    session.continued_from = ways.continued_from();
    session.origin = ways.origin;
    session.ways = ways.ways;
    // memory_ids: scan every kb and concatenate. Bounded by
    // PER_SESSION_MEMORY_LIMIT per corpus so a runaway script can't
    // blow out the response. V0045/seg1 — for a chain's raw id the scan
    // covers every part id (memory stamps carry the raw id, the capture
    // hook may stamp a part's own id).
    let chain_parts = session_chain_parts(&state, &session_id).await;
    let read_ids = widen_session_ids(&session_id, &chain_parts);
    let segment_chain: Vec<String> = if chain_parts.len() >= 2 {
        chain_parts.iter().map(|p| p.session_id.clone()).collect()
    } else {
        Vec::new()
    };
    let read_ids = &read_ids;
    let mut futs: Vec<super::CorpusFut<'_, Vec<String>>> = Vec::new();
    for (_, ctx) in state.kbs.iter() {
        futs.push(Box::pin(async move {
            let mut ids: Vec<String> = Vec::new();
            for sid in read_ids {
                ids.extend(
                    ctx.storage
                        .list_docs_with_kb_session(sid.clone(), PER_SESSION_MEMORY_LIMIT)
                        .await
                        .map(|rows| rows.into_iter().map(|r| r.id).collect::<Vec<_>>())
                        .unwrap_or_default(),
                );
            }
            ids
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let mut memory_ids: Vec<String> = super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
        .collect();
    memory_ids.sort();
    memory_ids.dedup();
    let (checks, unnamed_edits, unnamed_edits_total) = match session.evidence_full.as_ref() {
        Some(ev) => (
            ev.checks.iter().map(|c| check_out(ev, c)).collect(),
            ev.unnamed_edits.clone(),
            ev.unnamed_edits_total,
        ),
        None => (Vec::new(), Vec::new(), 0),
    };
    Json(SessionDetailResponse {
        session,
        memory_ids,
        segment_chain,
        continued_in,
        checks,
        unnamed_edits,
        unnamed_edits_total,
    })
    .into_response()
}

/// `GET /api/sessions/{session_id}/memories` — full memory rows for
/// the session, projected through the same slim shape /api/recall
/// uses so the SPA can hand them to the existing memory-row renderer.
pub async fn memories(
    State(state): State<Arc<KbHandles>>,
    Path(session_id): Path<String>,
) -> impl IntoResponse {
    let read_ids = session_read_ids(&state, &session_id).await;
    let read_ids = &read_ids;
    let mut futs: Vec<super::CorpusFut<'_, Vec<MemoryHit>>> = Vec::new();
    for (kb_name, ctx) in state.kbs.iter() {
        futs.push(Box::pin(async move {
            let mut rows = Vec::new();
            for session_id in read_ids {
                match ctx
                    .storage
                    .list_docs_with_kb_session(session_id.clone(), PER_SESSION_MEMORY_LIMIT)
                    .await
                {
                    Ok(r) => rows.extend(r),
                    Err(e) => {
                        tracing::warn!(
                            kb = %kb_name,
                            session_id = %session_id,
                            error = %e,
                            "list_docs_with_kb_session failed",
                        );
                    }
                }
            }
            rows.into_iter()
                .map(|d| {
                    let source_relative = kb_core::paths::doc_rel_path(&d.path, &ctx.source_path);
                    MemoryHit {
                        id: d.id,
                        kb: kb_name.as_str().to_string(),
                        title: d.title,
                        path: d.path,
                        source_relative,
                        mtime_unix: d.mtime_unix,
                        kb_salience: d.kb_salience,
                        about: None,
                    }
                })
                .collect()
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let mut out: Vec<MemoryHit> = super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
        .collect();
    // Newest-first by mtime; falls back to id ascending for hits that
    // don't carry mtime (rows projected before the column existed).
    out.sort_by(|a, b| {
        b.mtime_unix
            .unwrap_or(i64::MIN)
            .cmp(&a.mtime_unix.unwrap_or(i64::MIN))
            .then_with(|| a.id.cmp(&b.id))
    });
    let keys: Vec<(String, String)> = out.iter().map(|m| (m.kb.clone(), m.id.clone())).collect();
    let mut known = super::memory::about::of(&state, &keys).await.rows;
    for (hit, key) in out.iter_mut().zip(&keys) {
        hit.about = known.remove(key).map(|k| k.about);
    }
    Json(SessionMemoriesResponse { memories: out })
}

/// `GET /api/sessions/{session_id}/recalls` — MI-W4.2c: every memory this
/// session's `kb-recall` hook actually injected — the PULL side of
/// `memories` above's WRITE side, so `SessionInspector` can show "Memories
/// recalled" beside "Memories produced". Reads the session's OWN
/// `memory_recalls` ledger row via `find_session`'s already-resolved
/// `SessionOut.kb` (the ledger lives with the RECALLING session's kb,
/// invariant #28's note) — a single-kb read, not a fan-out. Each ledger row
/// names a `memory_kb` that may differ from the session's own kb, so
/// display fields (title/source_relative) are resolved with one
/// `get_by_ids` batch PER distinct `memory_kb` the ledger actually
/// mentions — small in practice (a session usually recalls from one or two
/// memory corpora). A `memory_kb` that no longer resolves (unknown kb name,
/// daemon reconfigured since) or an id that no longer resolves (hard
/// deleted) leaves `title`/`source_relative` absent rather than dropping
/// the row — the recall EVENT is the ledger's own truth, independent of
/// whether the memory still exists today.
///
/// A session nobody captured yet has rows too: what a live recall served it
/// ([`super::memory::append_served`]), read where that is written. 404 only
/// when there is neither a session nor such a row.
pub async fn recalls(
    State(state): State<Arc<KbHandles>>,
    Path(session_id): Path<String>,
) -> impl IntoResponse {
    let session = find_session(&state, &session_id).await;
    let storage = match &session {
        Some(session) => kb_core::types::KbName::new(&session.kb)
            .ok()
            .and_then(|kb| state.kbs.get(&kb))
            .map(|ctx| ctx.storage.clone()),
        None => super::memory::sessions_storage(&state),
    };
    // V0045/seg1 — the raw id of a chain reads the ledger of EVERY part
    // (recall-hook serve rows carry the raw id; captured rows carry the part
    // id of the slice they landed in). One id → exactly the old single call.
    let read_ids = session_read_ids(&state, &session_id).await;
    let mut rows = Vec::new();
    for sid in &read_ids {
        let Some(storage) = &storage else { break };
        rows.extend(
            storage
                .memory_recalls_for_session(sid.clone())
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(
                        session_id = %sid,
                        error = %e,
                        "memory_recalls_for_session failed",
                    );
                    Vec::new()
                }),
        );
    }
    if session.is_none() && rows.is_empty() {
        return error_to_problem_json(&kb_core::Error::NotFound(format!("session {session_id}")));
    }
    if read_ids.len() > 1 {
        // Same ordering `memory_recalls_for_session` applies per id.
        rows.sort_by(|a, b| {
            a.recalled_at
                .is_none()
                .cmp(&b.recalled_at.is_none())
                .then_with(|| a.recalled_at.cmp(&b.recalled_at))
        });
    }

    let keys: Vec<(String, String)> = rows
        .iter()
        .map(|r| (r.memory_kb.clone(), r.memory_id.clone()))
        .collect();
    let known = super::memory::about::of(&state, &keys).await.rows;

    // Batch-resolve display fields, one `get_by_ids` per distinct
    // memory_kb the ledger names.
    let mut ids_by_kb: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for r in &rows {
        ids_by_kb
            .entry(r.memory_kb.clone())
            .or_default()
            .push(r.memory_id.clone());
    }
    let mut resolved: HashMap<(String, String), (String, String)> = HashMap::new();
    for (memory_kb, ids) in ids_by_kb {
        let Ok(kb_name) = kb_core::types::KbName::new(&memory_kb) else {
            continue;
        };
        let Some(mem_ctx) = state.kbs.get(&kb_name) else {
            continue;
        };
        let docs = mem_ctx.storage.get_by_ids(ids).await.unwrap_or_default();
        for d in docs {
            let source_relative = kb_core::paths::doc_rel_path(&d.path, &mem_ctx.source_path);
            resolved.insert(
                (memory_kb.clone(), d.id.clone()),
                (d.title, source_relative),
            );
        }
    }

    let recalls: Vec<SessionRecallHit> = rows
        .into_iter()
        .map(|r| {
            let key = (r.memory_kb.clone(), r.memory_id.clone());
            let display = resolved.get(&key);
            SessionRecallHit {
                kb: r.memory_kb,
                id: r.memory_id,
                title: display.map(|(t, _)| t.clone()),
                source_relative: display.map(|(_, sr)| sr.clone()),
                turn_id: r.turn_id,
                recalled_at: r.recalled_at,
                used: r.used,
                pos: r.pos,
                about: known.get(&key).map(|k| k.about.clone()),
            }
        })
        .collect();

    Json(SessionRecallsResponse { recalls }).into_response()
}

/// `GET /api/sessions/{session_id}/touches` — artifact ids the
/// session's transcript references. Result is `Exact` when every hit
/// came from a literal 12-hex id, `Fuzzy` when any hit came from a
/// source-relative path substring match.
///
/// TOUCHFIX — the scan runs as a DETACHED, single-flight task per
/// `(kb, artifact_id, mtime_unix)` (`crate::touches_scan`): a client that
/// gives up no longer cancels it, concurrent callers share one scan, and the
/// result always lands in the LRU. The request waits a bounded time
/// (`TOUCHES_WAIT`); when the scan is still running it answers 200 with
/// `pending: true` and empty lists, and the next request after completion is a
/// cache hit. A segmented session (V0045 chain of >= 2 captures, as CAPSEG
/// writes for a long Claude session) is scanned part by part and the results
/// are unioned, like `/view` and the card read the chain as one conversation.
pub async fn touches(
    State(state): State<Arc<KbHandles>>,
    Path(session_id): Path<String>,
) -> impl IntoResponse {
    // 1) Locate the session row. We need (kb, artifact_id, abs path,
    //    mtime_unix). 404 when no kb holds a matching row.
    // FF-D — fan out the session-row lookup; take the first match in BTreeMap
    // (submission) order, exactly as the serial break-on-first did.
    let session_id_ref = &session_id;
    let mut futs: Vec<super::CorpusFut<'_, Option<LocatedSession>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            match ctx.storage.sessions_get(session_id_ref.clone()).await {
                Ok(Some(row)) => {
                    let abs = ctx.source_path.join(&row.source_relative);
                    Some((
                        kb_name.as_str().to_string(),
                        row.artifact_id,
                        abs,
                        row.ended_at,
                    ))
                }
                Ok(None) => None,
                Err(e) => {
                    tracing::warn!(
                        kb = %kb_name, session_id = %session_id_ref, error = %e,
                        "sessions_get failed in touches handler",
                    );
                    None
                }
            }
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let located = super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
        .next();
    let Some(located) = located else {
        return error_to_problem_json(&kb_core::Error::NotFound(format!("session {session_id}")));
    };

    // 2) The chain: every capture of a segmented session, in the same kb.
    let mut targets: Vec<LocatedSession> = vec![located.clone()];
    if let Some(ctx) = kb_core::types::KbName::new(&located.0)
        .ok()
        .and_then(|n| state.kbs.get(&n))
    {
        let chain = ctx
            .storage
            .sessions_chain(session_id.clone())
            .await
            .unwrap_or_default();
        if chain.len() >= 2 {
            let mut parts: Vec<LocatedSession> = Vec::new();
            for p in &chain {
                if let Ok(Some(row)) = ctx.storage.sessions_get(p.session_id.clone()).await {
                    parts.push((
                        located.0.clone(),
                        row.artifact_id,
                        ctx.source_path.join(&row.source_relative),
                        row.ended_at,
                    ));
                }
            }
            if !parts.is_empty() {
                targets = parts;
            }
        }
    }

    // 3) One detached single-flight scan per part, awaited concurrently.
    let waits = targets.iter().map(|(kb, artifact_id, path, mtime)| {
        let scan_state = Arc::clone(&state);
        let scan_path = path.clone();
        let scan_kb = kb.clone();
        let scan_sid = session_id.clone();
        state.touches_flights.get_or_scan(
            &state.touches_cache,
            kb,
            artifact_id,
            *mtime,
            move || scan_transcript(scan_state, scan_kb, scan_sid, scan_path),
        )
    });
    let outcomes = futures::future::join_all(waits).await;

    if outcomes
        .iter()
        .any(|o| matches!(o, crate::touches_scan::Outcome::Pending))
    {
        return Json(TouchesResponse {
            artifact_ids: Vec::new(),
            confidence: kb_core::sessions::TouchesConfidence::Exact,
            artifacts: Vec::new(),
            pending: Some(true),
        })
        .into_response();
    }
    let mut done: Vec<crate::touches_cache::CachedTouches> = Vec::new();
    for o in outcomes {
        if let crate::touches_scan::Outcome::Done(v) = o {
            done.push(v);
        }
    }
    // A plain session (or a chain of one) answers exactly as before.
    if targets.len() == 1 {
        return match done.pop() {
            Some(c) => Json(TouchesResponse {
                artifact_ids: c.artifact_ids,
                confidence: c.confidence,
                artifacts: c.artifacts,
                pending: None,
            })
            .into_response(),
            None => Json(TouchesResponse {
                artifact_ids: Vec::new(),
                confidence: kb_core::sessions::TouchesConfidence::Exact,
                artifacts: Vec::new(),
                pending: None,
            })
            .into_response(),
        };
    }
    Json(union_touches(done)).into_response()
}

/// TOUCHFIX — union the per-part scans of a segmented session: ids deduped
/// (BTreeMap order, as a single scan), a row is `Exact` when ANY part proved
/// it literally, the aggregate is `Fuzzy` iff any part's aggregate was.
fn union_touches(parts: Vec<crate::touches_cache::CachedTouches>) -> TouchesResponse {
    use kb_core::sessions::{TouchedArtifact, TouchesConfidence};
    let mut by_id: std::collections::BTreeMap<String, TouchesConfidence> =
        std::collections::BTreeMap::new();
    let mut fuzzy = false;
    for p in parts {
        fuzzy |= p.confidence == TouchesConfidence::Fuzzy;
        for a in p.artifacts {
            let slot = by_id.entry(a.id).or_insert(a.confidence);
            if a.confidence == TouchesConfidence::Exact {
                *slot = TouchesConfidence::Exact;
            }
        }
    }
    let artifacts: Vec<TouchedArtifact> = by_id
        .into_iter()
        .map(|(id, confidence)| TouchedArtifact { id, confidence })
        .collect();
    TouchesResponse {
        artifact_ids: artifacts.iter().map(|a| a.id.clone()).collect(),
        confidence: if fuzzy {
            TouchesConfidence::Fuzzy
        } else {
            TouchesConfidence::Exact
        },
        artifacts,
        pending: None,
    }
}

/// The detached scan body for one capture: read the transcript off the tokio
/// worker, snapshot every kb's known docs from the gallery memo (PF-R1;
/// invariant #15's `docs::gallery_snapshot`; slim id + source_relative
/// projection, the full corpus, no body or embeddings), and run the pure
/// extractor on the blocking pool. `None` = the transcript could not be read
/// (answered empty, never cached).
async fn scan_transcript(
    state: Arc<KbHandles>,
    kb: String,
    session_id: String,
    transcript_path: std::path::PathBuf,
) -> Option<crate::touches_cache::CachedTouches> {
    let read_result =
        tokio::task::spawn_blocking(move || std::fs::read_to_string(&transcript_path)).await;
    let transcript = match read_result {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => {
            tracing::warn!(
                kb = %kb, session_id = %session_id, error = %e,
                "transcript read failed",
            );
            return None;
        }
        Err(join_err) => {
            tracing::warn!(
                kb = %kb, session_id = %session_id, error = %join_err,
                "spawn_blocking joined with error",
            );
            return None;
        }
    };

    let mut futs: Vec<super::CorpusFut<'_, Vec<kb_core::sessions::KnownDoc>>> = Vec::new();
    for (_, ctx) in state.kbs.iter() {
        futs.push(Box::pin(async move {
            let (rows, _edge_counts) = match crate::routes::docs::gallery_snapshot(ctx).await {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!(error = %e, "gallery_snapshot failed during touches scan");
                    return Vec::new();
                }
            };
            rows.iter()
                .map(|r| kb_core::sessions::KnownDoc {
                    id: r.doc.id.clone(),
                    source_relative: kb_core::paths::doc_rel_path(&r.doc.path, &ctx.source_path),
                })
                .collect()
        }));
    }
    let known: Vec<kb_core::sessions::KnownDoc> = super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
        .collect();

    let scanned = tokio::task::spawn_blocking(move || {
        kb_core::sessions::extract_touched_ids(&transcript, &known)
    })
    .await;
    let (artifacts, confidence) = match scanned {
        Ok(v) => v,
        Err(join_err) => {
            tracing::warn!(
                kb = %kb, session_id = %session_id, error = %join_err,
                "touches extraction joined with error",
            );
            return None;
        }
    };
    let artifact_ids: Vec<String> = artifacts.iter().map(|a| a.id.clone()).collect();
    Some(crate::touches_cache::CachedTouches {
        artifact_ids,
        confidence,
        artifacts,
    })
}

#[cfg(test)]
mod touches_wire_tests {
    use super::*;
    use kb_core::sessions::{TouchedArtifact, TouchesConfidence};

    // CT-A6 — `TouchesResponse` grew an additive `artifacts` field carrying
    // per-row join-tier confidence (`exact`|`fuzzy`) alongside the untouched
    // `artifact_ids` + aggregate `confidence`. Pinned so the wire shape
    // doesn't silently drift.
    #[test]
    fn touches_response_serializes_per_artifact_confidence() {
        let body = TouchesResponse {
            artifact_ids: vec!["abc123def456".to_string(), "000000000000".to_string()],
            confidence: TouchesConfidence::Fuzzy,
            artifacts: vec![
                TouchedArtifact {
                    id: "abc123def456".to_string(),
                    confidence: TouchesConfidence::Exact,
                },
                TouchedArtifact {
                    id: "000000000000".to_string(),
                    confidence: TouchesConfidence::Fuzzy,
                },
            ],
            pending: None,
        };
        let v = serde_json::to_value(&body).unwrap();
        assert_eq!(v["confidence"], serde_json::json!("fuzzy"));
        assert_eq!(v["artifacts"][0]["id"], serde_json::json!("abc123def456"));
        assert_eq!(v["artifacts"][0]["confidence"], serde_json::json!("exact"));
        assert_eq!(v["artifacts"][1]["id"], serde_json::json!("000000000000"));
        assert_eq!(v["artifacts"][1]["confidence"], serde_json::json!("fuzzy"));
    }

    #[test]
    fn pending_is_absent_unless_true() {
        let mut body = TouchesResponse {
            artifact_ids: Vec::new(),
            confidence: TouchesConfidence::Exact,
            artifacts: Vec::new(),
            pending: None,
        };
        let v = serde_json::to_value(&body).unwrap();
        assert!(v.get("pending").is_none(), "completed answer has no key");
        body.pending = Some(true);
        let v = serde_json::to_value(&body).unwrap();
        assert_eq!(v["pending"], serde_json::json!(true));
        assert_eq!(v["artifact_ids"], serde_json::json!([]));
    }

    #[test]
    fn chain_union_dedups_and_exact_wins() {
        let part = |rows: &[(&str, TouchesConfidence)]| crate::touches_cache::CachedTouches {
            artifact_ids: rows.iter().map(|r| r.0.to_string()).collect(),
            confidence: if rows.iter().any(|r| r.1 == TouchesConfidence::Fuzzy) {
                TouchesConfidence::Fuzzy
            } else {
                TouchesConfidence::Exact
            },
            artifacts: rows
                .iter()
                .map(|r| TouchedArtifact {
                    id: r.0.to_string(),
                    confidence: r.1,
                })
                .collect(),
        };
        let u = union_touches(vec![
            part(&[
                ("bbbbbbbbbbbb", TouchesConfidence::Fuzzy),
                ("aaaaaaaaaaaa", TouchesConfidence::Exact),
            ]),
            part(&[
                ("bbbbbbbbbbbb", TouchesConfidence::Exact),
                ("cccccccccccc", TouchesConfidence::Exact),
            ]),
        ]);
        assert_eq!(
            u.artifact_ids,
            vec!["aaaaaaaaaaaa", "bbbbbbbbbbbb", "cccccccccccc"]
        );
        assert!(u
            .artifacts
            .iter()
            .all(|a| a.confidence == TouchesConfidence::Exact));
        assert_eq!(u.confidence, TouchesConfidence::Fuzzy, "any part fuzzy");
        assert!(u.pending.is_none());
    }
}

/// Query for `GET /api/sessions/{id}/export`: which redaction layers to request.
/// A non-loopback client always gets at least `secrets` forced on (invariant
/// #4) — the raw transcript must never leave a public bind unredacted.
#[derive(Debug, Default, Deserialize)]
pub struct ExportQuery {
    /// Comma-separated: `secrets`, `paths`, `entropy`, or `all`.
    scrub: Option<String>,
}

fn parse_scrub_layers(spec: &Option<String>) -> kb_core::session_scrub::ScrubOptions {
    let mut o = kb_core::session_scrub::ScrubOptions::default();
    if let Some(s) = spec {
        for part in s.split(',') {
            match part.trim() {
                "secrets" => o.secrets = true,
                "paths" => o.paths = true,
                "entropy" => o.entropy = true,
                "all" => {
                    o.secrets = true;
                    o.paths = true;
                    o.entropy = true;
                }
                _ => {}
            }
        }
    }
    o
}

/// Keep only filename-safe chars for the download name (the canonical id is a
/// UUID, so this is a no-op in practice).
fn sanitize_filename_id(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// `GET /api/sessions/{session_id}/export` — stream a portable
/// `<sid>.kbsession.zip` (manifest.json + session.jsonl) for cross-machine
/// `claude -r` resume via `kb sessions pull`. Resolves the NEWEST capture
/// (invariant #11) by cross-kb fan-out, recovers the raw transcript, and builds
/// the SAME `kb_core::session_bundle` shape the CLI export produces.
///
/// **Fail-closed redaction (invariant #4/#11):** the raw transcript is
/// sensitive; a non-loopback client ALWAYS gets the `secrets` scrub floor
/// forced on (plus any `?scrub=` layers), so a public daemon never streams an
/// unredacted transcript. `x-kb-session-scrubbed` / `x-kb-redactions` headers
/// make the posture auditable.
pub async fn export(
    State(state): State<Arc<KbHandles>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Query(q): Query<ExportQuery>,
) -> Response {
    // Locate the newest-capture row across all kbs (BTreeMap order, first-wins),
    // capturing everything the bundle needs. `(kb, abs_path, session_id,
    // started_at, source_relative)`.
    type Located = (String, std::path::PathBuf, String, i64, String);
    let session_id_ref = &session_id;
    let mut futs: Vec<super::CorpusFut<'_, Option<Located>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            match ctx.storage.sessions_get(session_id_ref.clone()).await {
                Ok(Some(row)) => {
                    let abs = ctx.source_path.join(&row.source_relative);
                    Some((
                        kb_name.as_str().to_string(),
                        abs,
                        row.session_id,
                        row.started_at,
                        row.source_relative,
                    ))
                }
                Ok(None) => None,
                Err(e) => {
                    tracing::warn!(kb = %kb_name, session_id = %session_id_ref, error = %e, "sessions_get failed in export");
                    None
                }
            }
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let located = super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
        .next();
    let Some((kb, abs, row_sid, row_started, source_rel)) = located else {
        return error_to_problem_json(&kb_core::Error::NotFound(format!("session {session_id}")))
            .into_response();
    };

    // Read the capture HTML off the tokio worker (multi-MB), recover the JSONL.
    let read = tokio::task::spawn_blocking(move || std::fs::read_to_string(&abs)).await;
    let html = match read {
        Ok(Ok(s)) => s,
        _ => {
            return error_to_problem_json(&kb_core::Error::NotFound(format!(
                "capture unreadable for session {session_id}"
            )))
            .into_response()
        }
    };
    let Some(jsonl) = kb_core::sessions::recover_jsonl_from_capture(&html) else {
        return error_to_problem_json(&kb_core::Error::NotFound(format!(
            "no transcript in capture for session {session_id}"
        )))
        .into_response();
    };

    // Derive via the shared kb-core helpers (byte-compatible with the CLI).
    let canonical_id =
        kb_core::session_bundle::first_transcript_field(&jsonl, "sessionId").unwrap_or(row_sid);
    let started_at = kb_core::session_bundle::earliest_event_ts(&jsonl).unwrap_or(row_started);
    let cc_version = kb_core::session_bundle::first_transcript_field(&jsonl, "version");
    let origin = kb_core::session_bundle::BundleOrigin {
        kb: Some(kb),
        source_relative: Some(source_rel),
        exporter_version: Some(env!("CARGO_PKG_VERSION").to_string()),
    };

    // Scrub: honour `?scrub=`, and FORCE the secrets floor on a non-loopback
    // client (#4/#11). No git provenance server-side (the daemon box has no
    // user repos).
    let mut scrub = parse_scrub_layers(&q.scrub);
    if crate::scrub::looks_non_loopback(
        Some(peer.ip()),
        &headers,
        &state.origin.trusted_proxies.load(),
    ) {
        scrub.secrets = true;
    }
    let assembled = kb_core::session_bundle::assemble_bundle(
        &jsonl,
        canonical_id.clone(),
        Some(started_at),
        cc_version,
        origin,
        None,
        None,
        &scrub,
    );

    // Zip manifest.json + session.jsonl (deflate — the download-route pattern).
    use std::io::{Cursor, Write};
    use zip::write::{SimpleFileOptions, ZipWriter};
    let mut zip = ZipWriter::new(Cursor::new(Vec::<u8>::new()));
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let zipped: zip::result::ZipResult<()> = (|| {
        zip.start_file(kb_core::session_bundle::MANIFEST_ENTRY, opts)?;
        zip.write_all(assembled.manifest_json.as_bytes())?;
        zip.start_file(kb_core::session_bundle::TRANSCRIPT_ENTRY, opts)?;
        zip.write_all(assembled.transcript.as_bytes())?;
        Ok(())
    })();
    let buf = match zipped.and_then(|_| zip.finish()) {
        Ok(cur) => cur.into_inner(),
        Err(e) => {
            tracing::warn!(session_id = %session_id, error = %e, "session bundle zip failed");
            return (StatusCode::INTERNAL_SERVER_ERROR, "bundle assembly failed").into_response();
        }
    };

    let filename = format!("{}.kbsession.zip", sanitize_filename_id(&canonical_id));
    let mut resp = (StatusCode::OK, buf).into_response();
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/zip"),
    );
    if let Ok(v) = HeaderValue::from_str(&super::docs::attachment_disposition(&filename)) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    h.insert(
        "x-kb-session-scrubbed",
        HeaderValue::from_static(if assembled.manifest.scrubbed {
            "1"
        } else {
            "0"
        }),
    );
    if let Ok(v) = HeaderValue::from_str(&assembled.report.total.to_string()) {
        h.insert("x-kb-redactions", v);
    }
    resp
}

// --- W3.R-b — the session replay timeline -----------------------------------

/// Only artifacts that actually carry a ranged beat get their source read for
/// heading anchors, and never more than this many per request — a pathological
/// transcript must not turn one replay into hundreds of file reads.
const REPLAY_HEADING_SOURCE_CAP: usize = 64;

/// Query for `GET /api/sessions/{session_id}/replay`.
#[derive(Debug, Default, Deserialize)]
pub struct ReplayQuery {
    /// Keep only beats that resolved to this artifact id.
    artifact: Option<String>,
    /// R7/S6 — serve-window offset into the (post-`?artifact=`) matched beat
    /// list. Applied BEFORE `limit`. `None` = 0 (the head, behavior-compatible
    /// with pre-windowing clients on any session short enough that the old
    /// `REPLAY_MAX_EVENTS=2,000` compute cap never bit).
    from_seq: Option<usize>,
    /// Cap on returned beats, applied AFTER `?artifact=` and `?from_seq=`.
    /// This is a response WINDOW size, deliberately NOT
    /// `ReplayOptions::max_events` (now a 50k safety ceiling, not a serve
    /// window — R7) — the cached timeline is always built at the kb-core
    /// default so two clients windowing the same capture differently still
    /// share one build. `None` defaults to `REPLAY_DEFAULT_WINDOW`.
    limit: Option<usize>,
    /// Same comma-separated redaction-layer spec as `/export`
    /// (`secrets`,`paths`,`entropy`,`all`). A non-loopback client always gets
    /// at least `secrets` on top of whatever it asked for.
    scrub: Option<String>,
}

/// R7/S6 — the default `?limit=` when the caller doesn't set one: matches the
/// OLD compute cap so a short session's response is byte-shape-compatible
/// with pre-windowing clients (a session under 2,000 beats returns its full
/// timeline either way); a long session now serves its HEAD window by
/// default rather than silently losing its tail at compute time.
const REPLAY_DEFAULT_WINDOW: usize = 2_000;

/// The cache-key discriminator for a redaction posture. Load-bearing for
/// invariant #4 — see `crate::replay_cache`.
fn scrub_tag(o: &kb_core::session_scrub::ScrubOptions) -> String {
    let mut t = String::new();
    if o.secrets {
        t.push('s');
    }
    if o.paths {
        t.push('p');
    }
    if o.entropy {
        t.push('e');
    }
    t
}

/// One replay beat plus its corpus resolution.
///
/// The `beat` is the kb-core value VERBATIM (same bytes the CLI prints), so
/// the SPA and `kb sessions replay --json` can never drift. Everything the
/// daemon adds is resolution: which artifact the beat's raw path is, and which
/// heading a ranged read landed under.
///
/// A beat whose path is not in any corpus keeps its raw `beat.path` and
/// resolves to `None` here — that is CORRECT (the agent read a source file, a
/// config, `/etc/hosts`), and such a beat must be rendered as a plain path,
/// never dropped.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct ReplayBeatOut {
    pub beat: kb_core::sessions::replay::ReplayBeat,
    /// Owning kb, when the beat's path resolved to an indexed artifact.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub kb: Option<String>,
    /// Artifact id, when resolved. Canonical join: path → `resolve_corpus_path`
    /// → artifact id → storage. NEVER the lance `kb_session` column (#11).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub artifact_id: Option<String>,
    /// Source-relative path of the resolved artifact (permalink material).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub source_relative: Option<String>,
    /// Nearest preceding heading id for a beat carrying a `line_range` — the
    /// value the iframe runtime accepts as `kb:scroll-to-id`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub heading_slug: Option<String>,
}

/// The cached, fully-resolved replay for one capture + one redaction posture.
/// `?artifact=` / `?limit=` are pure filters applied to this on the way out,
/// so they never fragment the cache.
#[derive(Debug, Clone)]
pub struct ResolvedReplay {
    pub kb: String,
    pub artifact_id: String,
    pub beats: Vec<ReplayBeatOut>,
    pub started_at: Option<i64>,
    pub ended_at: Option<i64>,
    pub duration_secs: i64,
    pub records: usize,
    pub metadata_skipped: usize,
    pub out_of_order: usize,
    pub collapsed: usize,
    pub truncated: bool,
    pub dropped: usize,
    pub scrubbed: bool,
    pub redactions: u32,
}

/// `GET /api/sessions/{session_id}/replay` — the session-replay/1 timeline.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct SessionReplayResponse {
    /// Always `session-replay/1` — a consumer may refuse a shape it doesn't know.
    pub grammar: String,
    pub session_id: String,
    /// The kb holding the capture the timeline was built from.
    pub kb: String,
    /// The NEWEST capture's artifact id (invariant #11).
    pub artifact_id: String,
    pub beats: Vec<ReplayBeatOut>,
    /// First / last beat instant (`null` on an empty timeline) — always
    /// present on the wire, mirroring `ReplayTimeline`.
    pub started_at: Option<i64>,
    pub ended_at: Option<i64>,
    pub duration_secs: i64,
    pub records: usize,
    pub metadata_skipped: usize,
    pub out_of_order: usize,
    pub collapsed: usize,
    /// True when kb-core's `max_events` cap bit while building the timeline.
    pub truncated: bool,
    pub dropped: usize,
    /// Beats the timeline holds before `?artifact=` / `?from_seq=` /
    /// `?limit=` filtering.
    pub total_beats: usize,
    /// Beats matching `?artifact=` before `?from_seq=`/`?limit=` — so a
    /// client can see that its window is a window.
    pub matched: usize,
    /// R7/S6 — the serve-window actually returned, over the `matched` set
    /// (post-`?artifact=`, pre-slice). `returned == beats.len()`; present
    /// even when `?from_seq=`/`?limit=` were both absent (the default
    /// window), so a client always knows where in the timeline it's looking.
    pub window: ReplayWindow,
    /// Whether any redaction layer ran (mirrors `x-kb-session-scrubbed`).
    pub scrubbed: bool,
    /// How many redactions the scrub pass applied (mirrors `x-kb-redactions`).
    pub redactions: u32,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct ReplayWindow {
    pub from_seq: usize,
    pub returned: usize,
    /// The `matched` count (post-`?artifact=`) this window slices — repeated
    /// here (not just at the response's top level) so `window` alone is
    /// enough to render a pager ("beats {from_seq}–{from_seq+returned} of
    /// {total}").
    pub total: usize,
}

/// Pure: apply `?artifact=` then the `?from_seq=`/`?limit=` serve-window
/// (memo R7 — kb-core computes the FULL timeline; this is where it's
/// sliced). Returns `(window_beats, matched, window_meta)` where `matched`
/// counts everything that passed `?artifact=` (pre-slice), so a windowed
/// response is always visible as such.
fn filter_replay_beats<'a>(
    beats: &'a [ReplayBeatOut],
    artifact: Option<&str>,
    from_seq: usize,
    limit: usize,
) -> (Vec<&'a ReplayBeatOut>, usize, ReplayWindow) {
    let matched: Vec<&ReplayBeatOut> = beats
        .iter()
        .filter(|b| match artifact {
            Some(a) => b.artifact_id.as_deref() == Some(a),
            None => true,
        })
        .collect();
    let total = matched.len();
    let window: Vec<&ReplayBeatOut> = matched.into_iter().skip(from_seq).take(limit).collect();
    let meta = ReplayWindow {
        from_seq,
        returned: window.len(),
        total,
    };
    (window, total, meta)
}

/// Per-raw-path resolution, computed once per distinct path in the timeline.
#[derive(Debug, Clone, Default)]
struct BeatResolution {
    kb: Option<String>,
    artifact_id: Option<String>,
    source_relative: Option<String>,
    /// Canonical absolute path of the resolved artifact — the file the
    /// heading pass reads. Never serialised.
    doc_path: Option<String>,
}

/// Resolve every beat's raw path to `(kb, artifact_id, source_relative)` and,
/// for a beat carrying a `line_range`, to the nearest preceding heading id.
///
/// Two passes, both bounded:
///
/// 1. **Pure** `resolve_corpus_path(path, cwd, mounts)` per DISTINCT path —
///    no I/O, and it yields the same source-relative id the indexer assigned
///    (invariant #27). Confirmation is `get_by_id` against the OWNING kb's
///    storage: the canonical artifact_id→storage join. The lance `kb_session`
///    column is a hint and is never consulted here (invariant #11).
/// 2. **Heading anchors** for the artifacts that a ranged beat actually
///    touched, read off the tokio worker.
async fn resolve_replay_beats(
    state: &Arc<KbHandles>,
    cwd: Option<&str>,
    beats: Vec<kb_core::sessions::replay::ReplayBeat>,
) -> Vec<ReplayBeatOut> {
    let mounts = kb_core::sessions::corpus_mounts();

    // Pass 1a — pure path → (kb, id), deduped. BTreeMap keeps the fan-out
    // submission order deterministic (invariant #28).
    let mut candidates: std::collections::BTreeMap<String, (String, String)> =
        std::collections::BTreeMap::new();
    for b in &beats {
        let Some(p) = b.path.as_deref() else { continue };
        if candidates.contains_key(p) {
            continue;
        }
        let (in_corpus, kb, id) = kb_core::sessions::resolve_corpus_path(p, cwd, &mounts);
        if let (true, Some(kb), Some(id)) = (in_corpus, kb, id) {
            candidates.insert(p.to_string(), (kb, id));
        }
    }

    // Pass 1b — confirm each candidate exists, concurrently in submission
    // order. A miss (deleted / not yet indexed) folds to "unresolved", which
    // renders as the plain raw path.
    let keys: Vec<String> = candidates.keys().cloned().collect();
    let state_ref = state;
    let mut futs: Vec<super::CorpusFut<'_, Option<(String, String, String)>>> =
        Vec::with_capacity(keys.len());
    for key in &keys {
        let (kb, id) = candidates.get(key).cloned().expect("key from candidates");
        futs.push(Box::pin(async move {
            let (_, ctx) = state_ref.kbs.iter().find(|(n, _)| n.as_str() == kb)?;
            let doc = ctx.storage.get_by_id(id).await.ok().flatten()?;
            Some((
                kb,
                doc.id,
                kb_core::paths::doc_rel_path(&doc.path, &ctx.source_path),
            ))
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let confirmed = super::buffered_join(futs, state.fanout_cap).await;
    let mut resolved: std::collections::BTreeMap<String, BeatResolution> =
        std::collections::BTreeMap::new();
    for (key, hit) in keys.iter().zip(confirmed) {
        let Some((kb, id, source_relative)) = hit else {
            continue;
        };
        let doc_path = state
            .kbs
            .iter()
            .find(|(n, _)| n.as_str() == kb)
            .map(|(_, ctx)| {
                ctx.source_path
                    .join(&source_relative)
                    .to_string_lossy()
                    .to_string()
            });
        resolved.insert(
            key.clone(),
            BeatResolution {
                kb: Some(kb),
                artifact_id: Some(id),
                source_relative: Some(source_relative),
                doc_path,
            },
        );
    }

    // Pass 2 — heading anchors, only for artifacts a ranged beat touched.
    let mut heading_sources: Vec<String> = Vec::new();
    for b in &beats {
        if b.line_range.is_none() {
            continue;
        }
        let Some(p) = b.path.as_deref() else { continue };
        let Some(r) = resolved.get(p) else { continue };
        let Some(dp) = r.doc_path.as_deref() else {
            continue;
        };
        if !heading_sources.iter().any(|s| s == dp) {
            heading_sources.push(dp.to_string());
            if heading_sources.len() >= REPLAY_HEADING_SOURCE_CAP {
                break;
            }
        }
    }
    let anchors: std::collections::BTreeMap<String, Vec<kb_core::headings::HeadingAnchor>> =
        if heading_sources.is_empty() {
            std::collections::BTreeMap::new()
        } else {
            tokio::task::spawn_blocking(move || {
                heading_sources
                    .into_iter()
                    .filter_map(|p| {
                        let src = std::fs::read_to_string(&p).ok()?;
                        Some((p, kb_core::headings::heading_anchors(&src)))
                    })
                    .collect()
            })
            .await
            .unwrap_or_default()
        };

    beats
        .into_iter()
        .map(|beat| {
            let r = beat
                .path
                .as_deref()
                .and_then(|p| resolved.get(p))
                .cloned()
                .unwrap_or_default();
            let heading_slug = match (beat.line_range, r.doc_path.as_deref()) {
                (Some((start, _)), Some(dp)) => anchors
                    .get(dp)
                    .and_then(|a| kb_core::headings::slug_for_line(a, start))
                    .map(|s| s.to_string()),
                _ => None,
            };
            ReplayBeatOut {
                beat,
                kb: r.kb,
                artifact_id: r.artifact_id,
                source_relative: r.source_relative,
                heading_slug,
            }
        })
        .collect()
}

/// Build the HTTP response from a (cached or fresh) resolved replay.
fn replay_response(session_id: &str, resolved: &ResolvedReplay, q: &ReplayQuery) -> Response {
    let from_seq = q.from_seq.unwrap_or(0);
    let limit = q.limit.unwrap_or(REPLAY_DEFAULT_WINDOW);
    let (window, matched, window_meta) =
        filter_replay_beats(&resolved.beats, q.artifact.as_deref(), from_seq, limit);
    let body = SessionReplayResponse {
        grammar: kb_core::sessions::replay::REPLAY_GRAMMAR.to_string(),
        session_id: session_id.to_string(),
        kb: resolved.kb.clone(),
        artifact_id: resolved.artifact_id.clone(),
        beats: window.into_iter().cloned().collect(),
        started_at: resolved.started_at,
        ended_at: resolved.ended_at,
        duration_secs: resolved.duration_secs,
        records: resolved.records,
        metadata_skipped: resolved.metadata_skipped,
        out_of_order: resolved.out_of_order,
        collapsed: resolved.collapsed,
        truncated: resolved.truncated,
        dropped: resolved.dropped,
        total_beats: resolved.beats.len(),
        matched,
        window: window_meta,
        scrubbed: resolved.scrubbed,
        redactions: resolved.redactions,
    };
    let mut resp = Json(body).into_response();
    let h = resp.headers_mut();
    h.insert(
        "x-kb-session-scrubbed",
        HeaderValue::from_static(if resolved.scrubbed { "1" } else { "0" }),
    );
    if let Ok(v) = HeaderValue::from_str(&resolved.redactions.to_string()) {
        h.insert("x-kb-redactions", v);
    }
    resp
}

/// `GET /api/sessions/{session_id}/replay` — replay one captured session beat
/// by beat: prompts, tool calls, edits, commits, decisions, on the
/// transcript's own clock (`session-replay/1`).
///
/// Shaped exactly like [`export`], because it has exactly `export`'s hard
/// parts:
///
/// * the NEWEST capture is located by cross-kb fan-out through
///   `sessions_get` (invariant #11 — one long session accrues many `sessions`
///   rows and the newest is the SUPERSET; a bare session_id join would read an
///   older capture);
/// * the capture HTML (multi-MB; real ones reach ~33 MB) is read off the tokio
///   worker via `spawn_blocking`, then `recover_jsonl_from_capture`'d;
/// * **the redaction floor fails CLOSED** — the replay wire carries verbatim
///   prompt text, assistant prose and Edit snippets, which is precisely what
///   `/export` fail-closes on, so a non-loopback client always gets at least
///   `secrets` (invariant #4). The transcript is scrubbed BEFORE the timeline
///   is built, so every derived text field goes through the same
///   `scrub_transcript` path `/export` uses — there is no field a later beat
///   kind could add that would silently bypass it. `x-kb-session-scrubbed` /
///   `x-kb-redactions` make the posture auditable, mirroring `/export`.
/// * every per-corpus future is folded, never `?`-propagated (invariant #28).
///
/// The resolved timeline is memoised in `state.replay_cache` (process-local,
/// NOT a storage message, never bumps the index generation): one entry per
/// session and scrub posture, built by one request at a time.
pub async fn replay(
    State(state): State<Arc<KbHandles>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Query(q): Query<ReplayQuery>,
) -> Response {
    // 1) Locate the NEWEST capture across all kbs (BTreeMap order, first-wins).
    //    `(kb, artifact_id, abs_path, mtime_unix, cwd)`.
    type Located = (String, String, std::path::PathBuf, i64, Option<String>);
    let session_id_ref = &session_id;
    let mut futs: Vec<super::CorpusFut<'_, Option<Located>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            match ctx.storage.sessions_get(session_id_ref.clone()).await {
                Ok(Some(row)) => {
                    let abs = ctx.source_path.join(&row.source_relative);
                    Some((
                        kb_name.as_str().to_string(),
                        row.artifact_id,
                        abs,
                        row.ended_at,
                        row.cwd,
                    ))
                }
                Ok(None) => None,
                Err(e) => {
                    tracing::warn!(kb = %kb_name, session_id = %session_id_ref, error = %e, "sessions_get failed in replay");
                    None
                }
            }
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let located = super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
        .next();
    let Some((kb, artifact_id, abs, mtime_unix, cwd)) = located else {
        return error_to_problem_json(&kb_core::Error::NotFound(format!("session {session_id}")))
            .into_response();
    };

    // 2) Redaction posture — `?scrub=` plus the forced secrets floor on a
    //    non-loopback client (#4). Copied verbatim from `export`.
    let mut scrub = parse_scrub_layers(&q.scrub);
    if crate::scrub::looks_non_loopback(
        Some(peer.ip()),
        &headers,
        &state.origin.trusted_proxies.load(),
    ) {
        scrub.secrets = true;
    }
    let tag = scrub_tag(&scrub);

    // 3) Same capture + same posture ⇒ same bytes, decoded once. Everything
    //    that reads the multi-MB transcript runs off the tokio workers, and the
    //    scrub comes FIRST so every derived field is covered.
    let key = CacheKey::capture(&kb, &artifact_id, mtime_unix, &tag);
    let build = async {
        let decoded = tokio::task::spawn_blocking(move || {
            let (_, jsonl) = read_transcript(&abs)?;
            let bytes = jsonl.len();
            let (text, report) = if scrub.any() {
                kb_core::session_scrub::scrub_transcript(&jsonl, &scrub)
            } else {
                (jsonl, kb_core::session_scrub::ScrubReport::default())
            };
            let timeline = kb_core::sessions::replay::replay_timeline(
                &text,
                &kb_core::sessions::replay::ReplayOptions::default(),
            );
            Ok::<_, CaptureError>((bytes, timeline, report.total))
        })
        .await
        .map_err(|e| CaptureError::Failed(e.to_string()))?;
        let (bytes, timeline, redactions) = decoded?;
        // Resolve each beat's raw path against the corpus.
        let beats = resolve_replay_beats(&state, cwd.as_deref(), timeline.beats).await;
        let resolved = ResolvedReplay {
            kb: kb.clone(),
            artifact_id: artifact_id.clone(),
            beats,
            started_at: timeline.started_at,
            ended_at: timeline.ended_at,
            duration_secs: timeline.duration_secs,
            records: timeline.records,
            metadata_skipped: timeline.metadata_skipped,
            out_of_order: timeline.out_of_order,
            collapsed: timeline.collapsed,
            truncated: timeline.truncated,
            dropped: timeline.dropped,
            scrubbed: redactions > 0,
            redactions,
        };
        Ok::<_, CaptureError>((bytes, Arc::new(resolved)))
    };
    match state.replay_cache.build_once(key, build).await {
        Ok(resolved) => replay_response(&session_id, &resolved, &q),
        Err(e) => e.into_response(&session_id, "replay extraction"),
    }
}

// --- W2/R1 — session-view/1 (`/view`) + the decoded-JSONL twin (`/raw`) ----

/// Locate the NEWEST capture for `session_id` across every session kb
/// (invariant #11): `(kb, artifact_id, abs_path, mtime_unix)`. Shared by
/// `/view` and `/raw` — both need exactly this; `/replay` additionally needs
/// `cwd` for beat-corpus resolution, so it keeps its own inline fan-out.
/// `mtime_unix` = `row.ended_at` — the same proxy `replay`/`export` use (the
/// `sessions` row carries no real fs mtime; `ended_at` bumps on every
/// re-capture, which is exactly the cache-invalidation signal wanted).
pub(crate) async fn locate_capture(
    state: &Arc<KbHandles>,
    session_id: &str,
) -> Option<LocatedSession> {
    let ids = [session_id.to_string()];
    locate_captures(state, &ids).await.0.remove(session_id)
}

/// The capture `row` describes, as [`locate_capture`] reports it.
fn capture_place(
    kb: &str,
    ctx: &crate::state::KbContext,
    artifact_id: &str,
    source_relative: &str,
    ended_at: i64,
) -> LocatedSession {
    (
        kb.to_string(),
        artifact_id.to_string(),
        ctx.source_path.join(source_relative),
        ended_at,
    )
}

/// [`locate_capture`] for the session a [`lookup_session`] already resolved:
/// the same row, so no read. `None` when its kb is not served.
pub(crate) fn capture_of(state: &KbHandles, session: &SessionOut) -> Option<LocatedSession> {
    let ctx = kb_core::types::KbName::new(&session.kb)
        .ok()
        .and_then(|n| state.kbs.get(&n))?;
    Some(capture_place(
        &session.kb,
        ctx,
        &session.artifact_id,
        &session.source_relative,
        session.ended_at,
    ))
}

/// [`locate_capture`] for several sessions in one read per corpus, keyed by
/// session id, plus whether every corpus asked answered. An id captured in two
/// corpora is the first corpus's, in `kbs` order.
pub(crate) async fn locate_captures(
    state: &Arc<KbHandles>,
    session_ids: &[String],
) -> (HashMap<String, LocatedSession>, bool) {
    // Named so the fan-out future type stays under `clippy::type_complexity`.
    type Places = Vec<(String, LocatedSession)>;
    let mut futs: Vec<super::CorpusFut<'_, Option<Places>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            match ctx.storage.sessions_get_many(session_ids.to_vec()).await {
                Ok(rows) => Some(
                    rows.into_iter()
                        .map(|row| {
                            let place = capture_place(
                                kb_name.as_str(),
                                ctx,
                                &row.artifact_id,
                                &row.source_relative,
                                row.ended_at,
                            );
                            (row.session_id, place)
                        })
                        .collect(),
                ),
                Err(e) => {
                    tracing::warn!(kb = %kb_name, error = %e, "sessions_get_many failed locating captures");
                    None
                }
            }
        }));
    }
    let answers = super::buffered_join(futs, state.fanout_cap).await;
    let complete = answers.iter().all(Option::is_some);
    let mut places: HashMap<String, LocatedSession> = HashMap::new();
    for (session_id, place) in answers.into_iter().flatten().flatten() {
        places.entry(session_id).or_insert(place);
    }
    (places, complete)
}

/// PF-R1 — how many of the newest turns `GET …/view` returns when the
/// caller doesn't ask for a specific `?turns=` window. No prior ratified
/// constant existed for a turns window (checked every `sessions::view`/
/// `sessions.rs` const and `docs/architecture-invariants.md` §11) —
/// `REPLAY_DEFAULT_WINDOW` (2,000) windows `/replay`'s BEAT count from the
/// HEAD; a turn is a full rendered card (prose + tool detail, much heavier
/// per-item than a beat) and the default read pattern here is "what just
/// happened", so this windows from the TAIL instead. 50 is a generous
/// "what just happened" read without transferring a whole long session by
/// default; the escape hatch is `?turns=all`.
const VIEW_DEFAULT_TAIL_TURNS: usize = 50;

/// Query for `GET /api/sessions/{sid}/view`.
#[derive(Debug, Default, Deserialize)]
pub struct ViewQuery {
    /// Comma-separated subset of `header,turns,outline,tasks,subagents,
    /// minimap,stats`. Absent = every section (the full IR). `turns`
    /// implicitly carries `side_lanes` (meaningless without the turns they
    /// reference).
    fields: Option<String>,
    /// PF-R1 — how much of `turns`/`side_lanes` to return, applied to the
    /// cached FULL view (mirrors replay's post-cache `?limit=`, so two
    /// clients windowing the same capture differently still share one
    /// build). Grammar (`parse_turns_spec`): absent = the last
    /// `VIEW_DEFAULT_TAIL_TURNS` turns (the new default — a no-projection
    /// GET no longer returns the whole transcript); `all` = every turn
    /// (the escape hatch, byte-identical `turns`/`side_lanes` to the
    /// pre-PF-R1 no-param response); a bare unsigned int `k` = the last
    /// `k` turns; `A..B` = the W2/R1 ordinal-range window, unchanged. A
    /// malformed spec degrades to the default TAIL window — never to
    /// `all` (the wire-safety rule: an unrecognised `?turns=` must not
    /// silently hand back the whole transcript) and never a 400.
    turns: Option<String>,
    /// Same comma-separated redaction-layer spec as `/export`/`/replay`.
    scrub: Option<String>,
    /// CONVPROJ — `fields=conversation` window: rows with `n >= conv_from`
    /// (the client passes the LAST row it already holds, since that row can
    /// still grow). Malformed degrades to the default tail window.
    conv_from: Option<String>,
    /// CONVPROJ — page size, default 100, clamped 1..=200; malformed
    /// degrades to the default.
    conv_limit: Option<String>,
    /// CONVPROJ — the `capture_gen` the client already holds; equal to the
    /// current one answers `unchanged: true` with no rows.
    conv_gen: Option<String>,
    /// CONV3 — whole-session find over the SCRUBBED view: matching row ids
    /// with bounded excerpts ride the projection as an additive `find`
    /// block. Under 2 chars = ignored; over 100 is cut; never a 400. Only
    /// read with `fields=conversation`; absent = byte-identical response.
    conv_q: Option<String>,
    /// CONV3 — `prompt` limits the find to prompt text; anything else
    /// (or absent) searches prompt, final answer and asks.
    conv_q_in: Option<String>,
    /// `newest` lists the newest matches when there are more than the cap;
    /// anything else (or absent) the oldest. Their order stays that of time.
    conv_q_end: Option<String>,
    /// One subagent of the session, named by the `agent_id` of a
    /// `fields=subagents` row. The response is then that subagent's turns
    /// (windowed by `turns`, in the `lean` shape when `fields` names it) plus
    /// a `subagent` member; every other `fields` value is ignored. A value
    /// that names no row is a 404. Absent = byte-identical response.
    agent: Option<String>,
}

/// Which [`kb_core::sessions::view::SessionView`] sections `?fields=` asked
/// for. `all()` (the no-param default) mirrors the un-projected wire shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ViewFields {
    header: bool,
    turns: bool,
    outline: bool,
    tasks: bool,
    subagents: bool,
    minimap: bool,
    stats: bool,
    /// CONVPROJ — opt-in ONLY: excluded from `all()`/the no-param default so
    /// an un-projected response stays byte-identical.
    conversation: bool,
    /// TURNSLIM — opt-in ONLY (like `conversation`): the lean `turns` shape
    /// of `super::sessions_lean`. Excluded from `all()`, so the default body
    /// stays byte-identical; an older daemon ignores the unknown token.
    lean: bool,
}

impl ViewFields {
    fn all() -> Self {
        Self {
            header: true,
            turns: true,
            outline: true,
            tasks: true,
            subagents: true,
            minimap: true,
            stats: true,
            conversation: false,
            lean: false,
        }
    }

    fn parse(spec: &str) -> Self {
        let mut f = Self {
            header: false,
            turns: false,
            outline: false,
            tasks: false,
            subagents: false,
            minimap: false,
            stats: false,
            conversation: false,
            lean: false,
        };
        for part in spec.split(',') {
            match part.trim() {
                "header" => f.header = true,
                "turns" => f.turns = true,
                "outline" => f.outline = true,
                "tasks" => f.tasks = true,
                "subagents" => f.subagents = true,
                "minimap" => f.minimap = true,
                "stats" => f.stats = true,
                "conversation" => f.conversation = true,
                "lean" => f.lean = true,
                _ => {}
            }
        }
        f
    }

    fn from_query(spec: &Option<String>) -> Self {
        match spec.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => Self::parse(s),
            None => Self::all(),
        }
    }

    /// The projection of an `?agent=` read: the turns and nothing else.
    /// `lean` picks the shape of those turns, so it is the one token of
    /// `spec` still honoured.
    fn agent_turns(spec: &Option<String>) -> Self {
        Self {
            turns: true,
            lean: Self::from_query(spec).lean,
            ..Self::parse("")
        }
    }
}

/// `N` or `A..B` turn-ordinal window, inclusive, order-independent (`5..2`
/// behaves like `2..5`; bare `5` is `5..5`). `None` on a malformed spec
/// (the caller then serves the unwindowed section rather than erroring —
/// a mistyped `?turns=` degrades to "no window", never a 400). Shared
/// grammar lives in `kb_core::sessions::view::parse_turn_window`.
fn parse_turn_window(spec: &str) -> Option<(u32, u32)> {
    kb_core::sessions::view::parse_turn_window(spec)
}

/// PF-R1 — how `?turns=` windows the response's `turns`/`side_lanes`
/// sections (and the `turns_total`/`turns_returned` metadata, which is
/// always computed regardless of `?fields=`). See [`ViewQuery::turns`]'s
/// doc comment for the full grammar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TurnsSpec {
    /// Every turn — `?turns=all`, or an explicit ordinal range that
    /// happens to cover the whole session (not specially detected; that
    /// just falls out of `Ordinal`'s filter matching everything).
    All,
    /// The last `n` turns by position — the PF-R1 default
    /// (`VIEW_DEFAULT_TAIL_TURNS`) and a bare `?turns=<n>`.
    Tail(usize),
    /// `?turns=A..B`, the W2/R1 ordinal-range window (unchanged).
    Ordinal(u32, u32),
}

/// Parse `?turns=`. See [`ViewQuery::turns`] for the grammar; pure, so the
/// default/all/tail/ordinal/malformed cases are each directly
/// unit-testable (`turns_spec_tests`, below) without a daemon.
fn parse_turns_spec(spec: Option<&str>) -> TurnsSpec {
    match spec.map(str::trim).filter(|s| !s.is_empty()) {
        None => TurnsSpec::Tail(VIEW_DEFAULT_TAIL_TURNS),
        Some("all") => TurnsSpec::All,
        Some(s) => match s.parse::<usize>() {
            Ok(n) => TurnsSpec::Tail(n),
            Err(_) => match parse_turn_window(s) {
                Some((a, b)) => TurnsSpec::Ordinal(a, b),
                // Malformed — degrade to the default window, never to
                // `All` (the wire-safety rule) and never a 400.
                None => TurnsSpec::Tail(VIEW_DEFAULT_TAIL_TURNS),
            },
        },
    }
}

/// PF-R1 — apply a parsed `?turns=` spec to the FULL turn list, transcript
/// order preserved. Mirrors `filter_replay_beats`'s "the slice travels
/// with an honest count" discipline: the caller derives `turns_returned`
/// from `.len()` rather than this function reporting it separately.
fn window_turns_by_spec(
    turns: &[kb_core::sessions::view::Turn],
    spec: TurnsSpec,
) -> Vec<&kb_core::sessions::view::Turn> {
    match spec {
        TurnsSpec::All => turns.iter().collect(),
        TurnsSpec::Tail(n) => {
            let start = turns.len().saturating_sub(n);
            turns[start..].iter().collect()
        }
        TurnsSpec::Ordinal(a, b) => turns
            .iter()
            .filter(|t| t.ordinal >= a && t.ordinal <= b)
            .collect(),
    }
}

/// Keep only side lanes referencing at least one kept turn — one membership
/// test regardless of which `TurnsSpec` variant produced `kept_ids` (with
/// `TurnsSpec::All`, every turn's id is a member, so this is equivalent to
/// the pre-PF-R1 "no filtering at all" behavior).
fn window_side_lanes(
    lanes: &[kb_core::sessions::view::SideLane],
    kept_ids: &std::collections::HashSet<&str>,
) -> Vec<kb_core::sessions::view::SideLane> {
    lanes
        .iter()
        .filter(|l| l.turn_ids.iter().any(|id| kept_ids.contains(id.as_str())))
        .cloned()
        .collect()
}

#[cfg(test)]
mod view_fields_and_turn_window_tests {
    use super::{parse_turn_window, ViewFields};

    #[test]
    fn view_fields_parse_csv_subset_and_ignores_unknown() {
        let f = ViewFields::parse("header,turns,not-a-field,stats");
        assert!(f.header);
        assert!(f.turns);
        assert!(!f.outline);
        assert!(!f.tasks);
        assert!(!f.subagents);
        assert!(!f.minimap);
        assert!(f.stats);
    }

    #[test]
    fn view_fields_parse_empty_is_all_false() {
        let f = ViewFields::parse("");
        assert!(!f.header && !f.turns && !f.outline && !f.tasks);
        assert!(!f.subagents && !f.minimap && !f.stats);
    }

    #[test]
    fn view_fields_all_enables_every_section() {
        let f = ViewFields::all();
        assert!(f.header && f.turns && f.outline && f.tasks);
        assert!(f.subagents && f.minimap && f.stats);
    }

    #[test]
    fn fields_parse_conversation_token() {
        assert!(ViewFields::parse("conversation").conversation);
        let f = ViewFields::parse("header, conversation");
        assert!(f.header && f.conversation && !f.turns);
        assert!(!ViewFields::parse("header,turns").conversation);
    }

    #[test]
    fn fields_parse_lean_token_is_opt_in_and_unknown_tokens_are_ignored() {
        assert!(ViewFields::parse("turns,lean").lean);
        assert!(ViewFields::parse("lean").lean && !ViewFields::parse("lean").turns);
        assert!(!ViewFields::parse("turns,leaner").lean);
        assert!(!ViewFields::all().lean);
        assert!(!ViewFields::from_query(&None).lean);
        assert!(!ViewFields::from_query(&Some(String::new())).lean);
    }

    #[test]
    fn fields_all_excludes_conversation() {
        assert!(!ViewFields::all().conversation);
        assert!(!ViewFields::from_query(&None).conversation);
        assert!(!ViewFields::from_query(&Some(String::new())).conversation);
    }

    #[test]
    fn parse_turn_window_accepts_single_and_range() {
        assert_eq!(parse_turn_window("5"), Some((5, 5)));
        assert_eq!(parse_turn_window("5..7"), Some((5, 7)));
        assert_eq!(parse_turn_window("7..5"), Some((5, 7)));
        assert_eq!(parse_turn_window(""), None);
        assert_eq!(parse_turn_window("x..y"), None);
        assert_eq!(parse_turn_window("5.."), None);
    }
}

/// PF-R1 — the `?turns=` grammar + the pure turn/side-lane windowing it
/// drives. Mirrors `replay_tests`' convention of unit-testing the exact
/// pure functions the handler calls, with hand-built fixtures, rather than
/// standing up a daemon (no existing `/view`/`/replay` test in this file
/// does the latter).
#[cfg(test)]
mod turns_spec_tests {
    use super::{
        parse_turns_spec, window_side_lanes, window_turns_by_spec, TurnsSpec,
        VIEW_DEFAULT_TAIL_TURNS,
    };
    use kb_core::sessions::view::{Role, SideLane, Turn};

    fn turn(ordinal: u32) -> Turn {
        Turn {
            id: format!("t-{ordinal:012x}"),
            ordinal,
            role: Role::Human,
            ts: None,
            sidechain: false,
            agent_id: None,
            items: Vec::new(),
            raw_lines: Vec::new(),
        }
    }

    #[test]
    fn absent_is_the_default_tail_window() {
        assert_eq!(
            parse_turns_spec(None),
            TurnsSpec::Tail(VIEW_DEFAULT_TAIL_TURNS)
        );
        assert_eq!(
            parse_turns_spec(Some("")),
            TurnsSpec::Tail(VIEW_DEFAULT_TAIL_TURNS)
        );
    }

    #[test]
    fn all_is_the_escape_hatch() {
        assert_eq!(parse_turns_spec(Some("all")), TurnsSpec::All);
    }

    #[test]
    fn bare_int_is_a_tail_window_not_an_ordinal() {
        // PF-R1 redefines the pre-existing bare-number ORDINAL reading
        // (`parse_turn_window("5") == Some((5, 5))`) at this query-param
        // layer: nothing on the wire ever sent a bare `?turns=` number
        // (grepped web/src, kb-cli, tests/e2e — zero hits), so this is a
        // safe, deliberate reinterpretation.
        assert_eq!(parse_turns_spec(Some("5")), TurnsSpec::Tail(5));
        assert_eq!(parse_turns_spec(Some("0")), TurnsSpec::Tail(0));
    }

    #[test]
    fn ordinal_range_is_unchanged() {
        assert_eq!(parse_turns_spec(Some("5..7")), TurnsSpec::Ordinal(5, 7));
        assert_eq!(parse_turns_spec(Some("7..5")), TurnsSpec::Ordinal(5, 7));
    }

    #[test]
    fn malformed_degrades_to_the_default_window_never_to_all() {
        assert_eq!(
            parse_turns_spec(Some("x..y")),
            TurnsSpec::Tail(VIEW_DEFAULT_TAIL_TURNS)
        );
        assert_eq!(
            parse_turns_spec(Some("5..")),
            TurnsSpec::Tail(VIEW_DEFAULT_TAIL_TURNS)
        );
    }

    #[test]
    fn window_all_returns_everything() {
        let turns: Vec<_> = (1..=5).map(turn).collect();
        let kept = window_turns_by_spec(&turns, TurnsSpec::All);
        assert_eq!(kept.len(), 5, "?turns=all must match the old full response");
    }

    #[test]
    fn window_tail_keeps_only_the_last_n() {
        let turns: Vec<_> = (1..=10).map(turn).collect();
        let kept = window_turns_by_spec(&turns, TurnsSpec::Tail(3));
        assert_eq!(
            kept.iter().map(|t| t.ordinal).collect::<Vec<_>>(),
            vec![8, 9, 10],
            "a tail window keeps the LAST n turns, not the first"
        );
    }

    #[test]
    fn window_tail_larger_than_transcript_returns_everything() {
        let turns: Vec<_> = (1..=3).map(turn).collect();
        let kept = window_turns_by_spec(&turns, TurnsSpec::Tail(50));
        assert_eq!(
            kept.len(),
            3,
            "a window bigger than the session is a no-op, not a panic"
        );
    }

    #[test]
    fn window_tail_zero_returns_nothing() {
        let turns: Vec<_> = (1..=3).map(turn).collect();
        let kept = window_turns_by_spec(&turns, TurnsSpec::Tail(0));
        assert!(kept.is_empty());
    }

    #[test]
    fn window_ordinal_range_is_inclusive_both_ends() {
        let turns: Vec<_> = (1..=10).map(turn).collect();
        let kept = window_turns_by_spec(&turns, TurnsSpec::Ordinal(4, 6));
        assert_eq!(
            kept.iter().map(|t| t.ordinal).collect::<Vec<_>>(),
            vec![4, 5, 6]
        );
    }

    #[test]
    fn side_lanes_keep_only_lanes_touching_a_kept_turn() {
        let lanes = vec![
            SideLane {
                agent: None,
                turn_ids: vec!["t-a".to_string()],
                item_count: 1,
            },
            SideLane {
                agent: None,
                turn_ids: vec!["t-b".to_string(), "t-c".to_string()],
                item_count: 2,
            },
        ];
        let kept_ids: std::collections::HashSet<&str> = ["t-c"].into_iter().collect();
        let kept = window_side_lanes(&lanes, &kept_ids);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].turn_ids, vec!["t-b".to_string(), "t-c".to_string()]);
    }
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct SessionViewResponse {
    /// Always `session-view/1` — a consumer may refuse a shape it doesn't know.
    pub grammar: String,
    pub session_id: String,
    pub kb: String,
    pub artifact_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub header: Option<kb_core::sessions::view::ViewHeader>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub turns: Option<Vec<kb_core::sessions::view::Turn>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub side_lanes: Option<Vec<kb_core::sessions::view::SideLane>>,
    // FUBRANCH: ids of turns on a branch the conversation left (a rewound or
    // edited prompt), windowed like `turns`. Absent when nothing was rewound
    // or the chain cannot be trusted.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub rewound_turns: Option<Vec<String>>,
    // WAYS-LEFT: what the agent wrote about such a branch, windowed the same way.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub rewound_notes: Option<Vec<kb_core::sessions::view::RewoundNote>>,
    // WAYS-LEFT: the left turns that are NOT among `turns`, in the lean shape
    // alone: a reader that asks for the newest few keeps older ones it holds,
    // and going back changes what those are.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub rewound_elsewhere: Option<Vec<String>>,
    // WAYS-SEEN: where the other ways of this conversation stand in it. With
    // `turns` or `conversation`; absent when none has a known place.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub ways_at: Option<Vec<super::session_ways_at::WayPoint>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub outline: Option<Vec<kb_core::sessions::view::OutlineRow>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub tasks: Option<Vec<kb_core::sessions::view::TaskBoardRow>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub subagents: Option<Vec<kb_core::sessions::view::SubagentSummary>>,
    // The agents of the session's workflows; comes with `fields=subagents`,
    // absent when the capture has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub workflow_agents: Option<kb_core::sessions::workflow_agents::WorkflowAgents>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub minimap: Option<Vec<kb_core::sessions::view::MinimapPoint>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub stats: Option<kb_core::sessions::view::ViewStats>,
    /// CONVPROJ — the derived per-human-turn projection; present only when
    /// `?fields=` names `conversation`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub conversation: Option<kb_core::sessions::view::Conversation>,
    /// PF-R1 — how many turns the FULL capture has, independent of
    /// whatever `?turns=` this response actually windowed to (mirrors
    /// `SessionReplayResponse::total_beats`).
    pub turns_total: usize,
    /// V0045/seg1 — this capture's place in its segmented-session chain
    /// (`{of, idx, count, prev, next}`); absent for an ordinary session.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub segment: Option<SessionSegment>,
    /// PF-R1 — how many turns THIS response's `?turns=` spec kept, before
    /// `?fields=` decides whether `turns`/`side_lanes` are even
    /// serialized. `turns_returned == turns_total` whenever `?turns=all`
    /// was asked for, or the default window covers the whole (short)
    /// session — so a caller can tell "was I windowed?" from these two
    /// ints alone, without diffing arrays.
    pub turns_returned: usize,
    /// Whether any redaction layer ran (mirrors `x-kb-session-scrubbed`).
    pub scrubbed: bool,
    /// How many redactions the scrub pass applied (mirrors `x-kb-redactions`).
    pub redactions: u32,
    /// Present only on an `?agent=` read: which subagent the turns belong to.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub subagent: Option<kb_core::sessions::subagent_view::SubagentViewInfo>,
}

/// One subagent's turns, as an `?agent=` read of `/view` serves them.
struct SubagentTurns {
    view: kb_core::sessions::view::SessionView,
    info: kb_core::sessions::subagent_view::SubagentViewInfo,
    redactions: u32,
}

/// Find `agent` in a session's captures and interpret its stored transcript.
/// `captures` yields each capture's HTML, newest first; the first one that
/// stores text for the agent is the one read, so a sidecar captured again by
/// a later part of a chain is served as that part holds it. `Ok(None)` when
/// no capture has a row for the agent. A row without text in any capture is
/// an empty view with `available: false`. An unreadable capture is an error
/// unless the text was found before it was reached.
///
/// The stored lines go through the request's scrub layers and then through
/// `session_view`, the entry point the main transcript uses: this function
/// reads no record of its own. The subagent digest rows describe the
/// parent's sidecars, so the subagent's own view gets no tail blocks.
fn read_subagent(
    captures: impl Iterator<Item = std::io::Result<String>>,
    agent: &str,
    scrub: &kb_core::session_scrub::ScrubOptions,
) -> std::io::Result<Option<SubagentTurns>> {
    use kb_core::sessions::subagent_view::{subagent_text, SubagentText, SubagentViewInfo};
    use kb_core::sessions::view::{session_view, TailBlocks, ViewOptions};
    let interpret =
        |jsonl: &str| session_view(jsonl, &TailBlocks::default(), &ViewOptions::default());
    let mut row = false;
    let mut unreadable = None;
    for html in captures {
        let html = match html {
            Ok(html) => html,
            Err(e) => {
                if unreadable.is_none() {
                    unreadable = Some(e);
                }
                continue;
            }
        };
        match subagent_text(&html, agent) {
            SubagentText::NoRow => {}
            SubagentText::NoText => row = true,
            SubagentText::Stored { jsonl, truncated } => {
                drop(html);
                let (text, report) = if scrub.any() {
                    kb_core::session_scrub::scrub_transcript(&jsonl, scrub)
                } else {
                    (jsonl, kb_core::session_scrub::ScrubReport::default())
                };
                return Ok(Some(SubagentTurns {
                    view: interpret(&text),
                    info: SubagentViewInfo {
                        agent: agent.to_string(),
                        available: true,
                        truncated,
                    },
                    redactions: report.total,
                }));
            }
        }
    }
    if let Some(e) = unreadable {
        return Err(e);
    }
    Ok(row.then(|| SubagentTurns {
        view: interpret(""),
        info: SubagentViewInfo {
            agent: agent.to_string(),
            available: false,
            truncated: false,
        },
        redactions: 0,
    }))
}

/// The 404 of an `?agent=` that names no subagent row of the session.
fn subagent_not_found(session_id: &str, agent: &str) -> Response {
    error_to_problem_json(&kb_core::Error::NotFound(format!(
        "subagent {agent} of session {session_id}"
    )))
    .into_response()
}

/// The `?agent=` read of [`view`]: the subagent's turns, or the response
/// that refuses the request. `place` is where the main view reads from: the
/// session's own newest capture, or for a segmented session the chain members
/// it joins, so `agent` names a row of the same list `fields=subagents` serves.
///
/// Cost: every request reads a WHOLE capture file, the main transcript and
/// every agent's stored text included, and a segmented session reads its
/// parts newest first until one stores the agent's text. Only the wanted
/// agent's text is decoded, scrubbed and interpreted. The capture's own caps
/// bound the work: `CAPTURE_MAX_TRANSCRIPT_BYTES` for the transcript of one
/// file, `SIDECAR_TEXT_TOTAL_CAP_BYTES` (before escaping) for all the
/// sidecar text in it, and `SIDECAR_TEXT_AGENT_CAP_BYTES` for the one
/// transcript the engine walks. The reads and the build run on the blocking
/// pool, off the async executor. Nothing is cached: the view cache is sized
/// for main transcripts, and a subagent entry would evict one.
#[allow(clippy::result_large_err)]
async fn subagent_turns(
    place: &super::sessions_chain_view::SessionPlace,
    session_id: &str,
    agent: &str,
    scrub: kb_core::session_scrub::ScrubOptions,
) -> Result<SubagentTurns, Response> {
    let paths = match &place.chain {
        Some(m) => m.paths.clone(),
        None => vec![place.capture.2.clone()],
    };
    let wanted = agent.to_string();
    let read = tokio::task::spawn_blocking(move || {
        read_subagent(
            paths.iter().rev().map(std::fs::read_to_string),
            &wanted,
            &scrub,
        )
    })
    .await;
    match read {
        Ok(Ok(Some(turns))) => Ok(turns),
        Ok(Ok(None)) => Err(subagent_not_found(session_id, agent)),
        Ok(Err(_)) => Err(error_to_problem_json(&kb_core::Error::NotFound(format!(
            "capture unreadable for session {session_id}"
        )))
        .into_response()),
        Err(e) => {
            tracing::warn!(session_id = %session_id, error = %e, "subagent view build joined with error");
            Err(
                error_to_problem_json(&kb_core::Error::Internal(anyhow::anyhow!(
                    "view build failed: {e}"
                )))
                .into_response(),
            )
        }
    }
}

/// The `?agent=` read of `/view`, over the pure function the handler calls
/// with hand-built captures (the capture writer's own block renderers), as
/// `turns_spec_tests` does for the window grammar.
#[cfg(test)]
mod subagent_view_tests {
    use super::{read_subagent, subagent_not_found, SessionViewResponse, ViewFields};
    use kb_core::session_scrub::ScrubOptions;
    use kb_core::sessions::subagent_view::SubagentViewInfo;
    use kb_core::sessions::view::{session_view, TailBlocks, ViewOptions};
    use kb_core::sessions::{
        parse_subagent_jsonl, render_sidecar_text_block, replace_sidecar_text_block,
        replace_subagents_block,
    };
    use serde_json::json;

    /// A Claude Code sidecar of agent `a1`: a prompt, a call with its result,
    /// and `answer` as the final text.
    fn sidecar(answer: &str) -> String {
        [
            json!({"isSidechain": true, "agentId": "a1", "type": "user",
                   "message": {"role": "user", "content": "find the widget"},
                   "uuid": "aaaaaaaa-0000-4000-8000-000000000001"}),
            json!({"isSidechain": true, "agentId": "a1", "type": "assistant", "requestId": "r1",
                   "message": {"role": "assistant", "content": [
                       {"type": "tool_use", "id": "tu1", "name": "Read",
                        "input": {"file_path": "/work/widget.py"}}]},
                   "uuid": "aaaaaaaa-0000-4000-8000-000000000002"}),
            json!({"isSidechain": true, "agentId": "a1", "type": "user",
                   "message": {"role": "user", "content": [
                       {"type": "tool_result", "tool_use_id": "tu1", "content": "widget body"}]},
                   "uuid": "aaaaaaaa-0000-4000-8000-000000000003"}),
            json!({"isSidechain": true, "agentId": "a1", "type": "assistant", "requestId": "r2",
                   "message": {"role": "assistant", "content": [{"type": "text", "text": answer}]},
                   "uuid": "aaaaaaaa-0000-4000-8000-000000000004"}),
        ]
        .iter()
        .map(|v| format!("{v}\n"))
        .collect()
    }

    /// A capture whose digest block has the `a1` row, with or without the
    /// sidecar-text block.
    fn capture(raw: &str, with_text: bool) -> String {
        let base = "<html><body><pre>{}</pre>\n</body></html>";
        let digest = parse_subagent_jsonl(raw, "a1");
        let html = replace_subagents_block(base, std::slice::from_ref(&digest));
        if !with_text {
            return html;
        }
        let block = render_sidecar_text_block(&[(digest.agent_id, raw.to_string())]);
        replace_sidecar_text_block(&html, block)
    }

    fn engine_turns(jsonl: &str) -> serde_json::Value {
        let view = session_view(jsonl, &TailBlocks::default(), &ViewOptions::default());
        serde_json::to_value(&view.turns).unwrap()
    }

    fn read(captures: Vec<std::io::Result<String>>, agent: &str) -> Option<super::SubagentTurns> {
        read_subagent(captures.into_iter(), agent, &ScrubOptions::default())
            .expect("every capture was readable")
    }

    fn info(available: bool, truncated: bool) -> SubagentViewInfo {
        SubagentViewInfo {
            agent: "a1".to_string(),
            available,
            truncated,
        }
    }

    #[test]
    fn a_stored_sidecar_is_served_as_the_engine_turns_it() {
        let raw = sidecar("The widget is fine.");
        let got = read(vec![Ok(capture(&raw, true))], "a1").expect("the row has text");
        assert_eq!(got.info, info(true, false));
        assert_eq!(got.redactions, 0);
        let turns = serde_json::to_value(&got.view.turns).unwrap();
        assert_eq!(turns, engine_turns(&raw), "the engine's turns, unchanged");
        assert_eq!(turns.as_array().map(Vec::len), Some(3));
        assert!(
            got.view.subagents.is_empty(),
            "the parent's digest rows are not the subagent's"
        );
    }

    #[test]
    fn an_agent_that_names_no_row_is_a_404() {
        let raw = sidecar("done");
        assert!(read(vec![Ok(capture(&raw, true))], "nobody").is_none());
        assert!(read(Vec::new(), "a1").is_none());

        let resp = subagent_not_found("s1", "nobody");
        assert_eq!(resp.status(), axum::http::StatusCode::NOT_FOUND);
        assert_eq!(
            resp.headers()
                .get(axum::http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("application/problem+json")
        );
    }

    #[test]
    fn a_row_without_stored_text_is_unavailable_and_has_no_turns() {
        let raw = sidecar("done");
        let got = read(vec![Ok(capture(&raw, false))], "a1").expect("the row exists");
        assert_eq!(got.info, info(false, false));
        assert!(got.view.turns.is_empty());
        assert_eq!(got.redactions, 0);
    }

    #[test]
    fn the_newest_capture_that_stores_the_text_is_the_one_read() {
        let newer = sidecar("newer answer");
        let older = sidecar("older answer");
        let got = read(
            vec![Ok(capture(&newer, true)), Ok(capture(&older, true))],
            "a1",
        )
        .expect("both have text");
        assert_eq!(
            serde_json::to_value(&got.view.turns).unwrap(),
            engine_turns(&newer)
        );

        // A newer capture with the row alone does not hide the older text.
        let got = read(
            vec![Ok(capture(&newer, false)), Ok(capture(&older, true))],
            "a1",
        )
        .expect("the older capture has text");
        assert_eq!(got.info, info(true, false));
        assert_eq!(
            serde_json::to_value(&got.view.turns).unwrap(),
            engine_turns(&older)
        );
    }

    #[test]
    fn an_unreadable_capture_is_an_error_unless_the_text_was_already_found() {
        let gone = || std::io::Error::new(std::io::ErrorKind::NotFound, "gone");
        let raw = sidecar("done");
        let found = read_subagent(
            vec![Ok(capture(&raw, true)), Err(gone())].into_iter(),
            "a1",
            &ScrubOptions::default(),
        );
        assert!(matches!(found, Ok(Some(_))));

        // Nothing readable says the agent is unknown: that is not a 404 for
        // the agent, and not `available: false` either.
        let scrub = ScrubOptions::default();
        let unknown = read_subagent(vec![Err(gone())].into_iter(), "a1", &scrub);
        assert!(unknown.is_err());
        let row_only = vec![Ok(capture(&raw, false)), Err(gone())];
        assert!(read_subagent(row_only.into_iter(), "a1", &scrub).is_err());
    }

    /// Scrub first, then interpret (#4): the request's layers run over the
    /// subagent's stored lines exactly as they run over the main transcript.
    #[test]
    fn the_request_scrub_layers_run_before_the_engine() {
        let key = format!("{}{}", "AKIA", "ABCDEFGHIJKLMNOP");
        let raw = sidecar(&format!("the key is {key} today"));
        let html = capture(&raw, true);

        let plain = read(vec![Ok(html.clone())], "a1").expect("text");
        assert!(serde_json::to_string(&plain.view.turns)
            .unwrap()
            .contains(&key));

        let scrubbed = read_subagent(
            vec![Ok(html)].into_iter(),
            "a1",
            &ScrubOptions::secrets_only(),
        )
        .unwrap()
        .expect("text");
        assert!(scrubbed.redactions > 0);
        assert!(!serde_json::to_string(&scrubbed.view.turns)
            .unwrap()
            .contains(&key));
    }

    #[test]
    fn an_agent_read_serves_turns_only_and_keeps_the_lean_token() {
        let turns_only = ViewFields {
            turns: true,
            ..ViewFields::parse("")
        };
        assert_eq!(ViewFields::agent_turns(&None), turns_only);
        assert_eq!(
            ViewFields::agent_turns(&Some("header,subagents,conversation,stats".to_string())),
            turns_only
        );
        assert_eq!(
            ViewFields::agent_turns(&Some("subagents,lean".to_string())),
            ViewFields {
                lean: true,
                ..turns_only
            }
        );
    }

    fn response(subagent: Option<SubagentViewInfo>) -> SessionViewResponse {
        SessionViewResponse {
            grammar: "session-view/1".to_string(),
            session_id: "s1".to_string(),
            kb: "smoke".to_string(),
            artifact_id: "art".to_string(),
            header: None,
            turns: Some(Vec::new()),
            side_lanes: Some(Vec::new()),
            rewound_turns: None,
            rewound_notes: None,
            rewound_elsewhere: None,
            ways_at: None,
            outline: None,
            tasks: None,
            subagents: None,
            workflow_agents: None,
            minimap: None,
            stats: None,
            conversation: None,
            turns_total: 0,
            segment: None,
            turns_returned: 0,
            scrubbed: false,
            redactions: 0,
            subagent,
        }
    }

    /// The `fields=turns` body of a request without `agent` is the same bytes
    /// as before the member existed; with `agent` the member is appended last.
    #[test]
    fn the_subagent_member_is_absent_without_agent_and_last_with_it() {
        const BEFORE: &str = concat!(
            r#"{"grammar":"session-view/1","session_id":"s1","kb":"smoke","artifact_id":"art","#,
            r#""turns":[],"side_lanes":[],"turns_total":0,"turns_returned":0,"#,
            r#""scrubbed":false,"redactions":0}"#,
        );
        assert_eq!(serde_json::to_string(&response(None)).unwrap(), BEFORE);
        let with = serde_json::to_string(&response(Some(info(true, false)))).unwrap();
        let member = r#","subagent":{"agent":"a1","available":true,"truncated":false}}"#;
        assert_eq!(
            with,
            format!("{}{member}", BEFORE.strip_suffix('}').unwrap())
        );
    }
}

/// The interpreted transcript of the session `place` describes, under the
/// scrub posture `scrub` (`tag` is [`scrub_tag`] of it): the chain's one view
/// when the session is segmented and every member reads, else the newest
/// capture's, from the view cache or built (scrub FIRST, then interpret,
/// invariant #4). `GET …/view` and the guest tier's session read both call
/// this; there is no second path. An `Err` is the problem response the route
/// answers.
pub(crate) async fn captured_view(
    state: &Arc<KbHandles>,
    session_id: &str,
    place: &super::sessions_chain_view::SessionPlace,
    scrub: kb_core::session_scrub::ScrubOptions,
    tag: &str,
) -> Result<super::sessions_chain_view::ServedView, Response> {
    if let Some(m) = &place.chain {
        if let Some(joined) = super::sessions_chain_view::chain_view(state, m, scrub, tag).await {
            return Ok(joined);
        }
    }
    super::sessions_chain_view::single_view(state, &place.capture, scrub, tag)
        .await
        .map_err(|e| e.into_response(session_id, "view build"))
}

/// `GET /api/sessions/{session_id}/view?fields=&turns=&scrub=` — the
/// `session-view/1` interpreted IR (R1: ONE engine, three presenters — this
/// is the wire presenter). Newest-capture-scoped (`locate_capture`, #11),
/// scrub-FIRST then interpret (identical ordering to `/replay`, invariant
/// #4), LRU-cached, one entry per session and scrub posture — the
/// FULL view is what's cached; `?fields=`/`?turns=` are response-time
/// projections over the cache hit, exactly like `/replay`'s `?artifact=`/
/// `?limit=`, so two different projections of one capture share one build.
/// PF-R1: a no-projection GET is no longer the whole transcript — absent
/// `?turns=` now defaults to the last `VIEW_DEFAULT_TAIL_TURNS` turns; a
/// caller that needs everything must ask with `?turns=all` (see
/// [`ViewQuery`]'s doc comment for the full grammar). `turns_total`/
/// `turns_returned` are additive wire fields so a consumer can always tell
/// it was windowed.
pub async fn view(
    State(state): State<Arc<KbHandles>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Query(q): Query<ViewQuery>,
) -> Response {
    let Some(place) = super::sessions_chain_view::place(&state, &session_id).await else {
        return error_to_problem_json(&kb_core::Error::NotFound(format!("session {session_id}")))
            .into_response();
    };
    let (kb, artifact_id, _, mtime_unix) = place.capture.clone();

    let mut scrub = parse_scrub_layers(&q.scrub);
    if crate::scrub::looks_non_loopback(
        Some(peer.ip()),
        &headers,
        &state.origin.trusted_proxies.load(),
    ) {
        scrub.secrets = true;
    }
    let tag = scrub_tag(&scrub);

    // An `?agent=` read is built from that subagent's stored transcript and
    // never builds the main view.
    let sub = match q.agent.as_deref() {
        Some(agent) => match subagent_turns(&place, &session_id, agent, scrub).await {
            Ok(turns) => Some(turns),
            Err(resp) => return resp,
        },
        None => None,
    };

    let mut subagent = None;
    let served = match sub {
        Some(s) => {
            subagent = Some(s.info);
            super::sessions_chain_view::ServedView {
                view: Arc::new(s.view),
                mtime_unix,
                scrubbed: s.redactions > 0,
                redactions: s.redactions,
            }
        }
        // CAPSEG: a segmented session reads as ONE conversation (see the
        // module).
        None => match captured_view(&state, &session_id, &place, scrub, &tag).await {
            Ok(served) => served,
            Err(resp) => return resp,
        },
    };
    let super::sessions_chain_view::ServedView {
        view,
        mtime_unix,
        scrubbed,
        redactions,
    } = served;

    let fields = match subagent {
        Some(_) => ViewFields::agent_turns(&q.fields),
        None => ViewFields::from_query(&q.fields),
    };
    // PF-R1: `turns_total`/`turns_returned` are computed unconditionally
    // (cheap — a slice/filter over the already-in-memory IR, no I/O, no
    // cache implications) since they're additive top-level metadata, not
    // gated by `?fields=turns`.
    let turns_spec = parse_turns_spec(q.turns.as_deref());
    let turns_total = view.turns.len();
    let kept_turns = window_turns_by_spec(&view.turns, turns_spec);
    let turns_returned = kept_turns.len();

    let conversation = fields.conversation.then(|| {
        kb_core::sessions::view::conversation(
            &view,
            &kb_core::sessions::view::ConvOpts {
                from: q.conv_from.as_deref().and_then(|s| s.trim().parse().ok()),
                limit: q
                    .conv_limit
                    .as_deref()
                    .and_then(|s| s.trim().parse().ok())
                    .unwrap_or(kb_core::sessions::view::CONV_DEFAULT_LIMIT),
                capture_gen: format!("{mtime_unix}-{turns_total}"),
                client_gen: q.conv_gen.clone(),
                find: q
                    .conv_q
                    .as_ref()
                    .map(|text| kb_core::sessions::view::ConvFindOpts {
                        q: text.clone(),
                        prompt_only: q.conv_q_in.as_deref().map(str::trim) == Some("prompt"),
                        newest: q.conv_q_end.as_deref().map(str::trim) == Some("newest"),
                    }),
            },
        )
    });
    let segment = segment_links(&session_id, &place.parts);
    let kept_turn_ids: std::collections::HashSet<&str> =
        kept_turns.iter().map(|t| t.id.as_str()).collect();
    // Only what the kept turns are: absent when none of them was left behind.
    let rewound_turns: Option<Vec<&str>> = fields
        .turns
        .then(|| {
            let ids = view.rewound.iter().map(String::as_str);
            ids.filter(|id| kept_turn_ids.contains(id))
                .collect::<Vec<_>>()
        })
        .filter(|v| !v.is_empty());
    let rewound_notes = fields
        .turns
        .then(|| {
            let notes = view.rewound_notes.iter();
            notes
                .filter(|n| kept_turn_ids.contains(n.turn_id.as_str()))
                .collect::<Vec<_>>()
        })
        .filter(|v| !v.is_empty());

    let ways_at = if subagent.is_none() && (fields.turns || fields.conversation) {
        super::session_ways_at::ways_at(&state, &session_id, &place, &view).await
    } else {
        None
    };

    let mut resp = if fields.lean {
        // TURNSLIM: borrowed, typed serialization straight from the cached view; the
        // kept turns are never cloned. `turns=all` keeps every result body whole.
        Json(super::sessions_lean::LeanViewResponse {
            grammar: &view.grammar,
            session_id: &session_id,
            kb: &kb,
            artifact_id: &artifact_id,
            header: fields.header.then_some(&view.header),
            turns: fields.turns.then(|| super::sessions_lean::LeanTurns {
                turns: kept_turns,
                cap_raw: turns_spec != TurnsSpec::All,
            }),
            rewound_turns,
            rewound_notes,
            rewound_elsewhere: fields
                .turns
                .then(|| {
                    let ids = view.rewound.iter().map(String::as_str);
                    ids.filter(|id| !kept_turn_ids.contains(id))
                        .collect::<Vec<_>>()
                })
                .filter(|v| !v.is_empty()),
            ways_at,
            outline: fields.outline.then_some(view.outline.as_slice()),
            tasks: fields.tasks.then_some(view.tasks_final.as_slice()),
            subagents: fields.subagents.then_some(view.subagents.as_slice()),
            workflow_agents: view.workflow_agents.as_ref().filter(|_| fields.subagents),
            minimap: fields.minimap.then_some(view.minimap.as_slice()),
            stats: fields.stats.then_some(&view.stats),
            conversation,
            turns_total,
            segment,
            turns_returned,
            scrubbed,
            redactions,
            subagent,
        })
        .into_response()
    } else {
        let body = SessionViewResponse {
            grammar: view.grammar.clone(),
            session_id: session_id.clone(),
            kb,
            artifact_id,
            header: fields.header.then(|| view.header.clone()),
            turns: fields
                .turns
                .then(|| kept_turns.iter().map(|t| (*t).clone()).collect()),
            side_lanes: fields
                .turns
                .then(|| window_side_lanes(&view.side_lanes, &kept_turn_ids)),
            rewound_turns: rewound_turns.map(|v| v.into_iter().map(str::to_string).collect()),
            rewound_notes: rewound_notes.map(|v| v.into_iter().cloned().collect()),
            rewound_elsewhere: None,
            ways_at,
            outline: fields.outline.then(|| view.outline.clone()),
            tasks: fields.tasks.then(|| view.tasks_final.clone()),
            subagents: fields.subagents.then(|| view.subagents.clone()),
            workflow_agents: view.workflow_agents.clone().filter(|_| fields.subagents),
            minimap: fields.minimap.then(|| view.minimap.clone()),
            stats: fields.stats.then(|| view.stats.clone()),
            conversation,
            turns_total,
            segment,
            turns_returned,
            scrubbed,
            redactions,
            subagent,
        };
        Json(body).into_response()
    };
    let h = resp.headers_mut();
    h.insert(
        "x-kb-session-scrubbed",
        HeaderValue::from_static(if scrubbed { "1" } else { "0" }),
    );
    if let Ok(v) = HeaderValue::from_str(&redactions.to_string()) {
        h.insert("x-kb-redactions", v);
    }
    resp
}

/// `GET /api/sessions/{session_id}/raw?scrub=` — the decoded JSONL transcript,
/// `text/plain`, byte-identical to what `claude -r`/`kb sessions read --raw`
/// would see. The least-mediated surface kb serves (no interpretation layer
/// over it at all), so a non-loopback client's floor is STRICTER than
/// `/export`/`/replay`/`/view`'s secrets-only force: entropy is forced on
/// too (mirrors the export-route precedent's shape, `routes/sessions.rs`
/// `export`, one layer stronger). Newest-capture-scoped (#11).
/// `Cache-Control: no-store` — this is the rawest possible read of
/// (potentially still-sensitive) transcript text; never cached client-side.
pub async fn raw(
    State(state): State<Arc<KbHandles>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Query(q): Query<ExportQuery>,
) -> Response {
    let Some((_kb, _artifact_id, abs, _mtime_unix)) = locate_capture(&state, &session_id).await
    else {
        return error_to_problem_json(&kb_core::Error::NotFound(format!("session {session_id}")))
            .into_response();
    };
    let read = tokio::task::spawn_blocking(move || std::fs::read_to_string(&abs)).await;
    let html = match read {
        Ok(Ok(s)) => s,
        _ => {
            return error_to_problem_json(&kb_core::Error::NotFound(format!(
                "capture unreadable for session {session_id}"
            )))
            .into_response()
        }
    };
    let Some(jsonl) = kb_core::sessions::recover_jsonl_from_capture(&html) else {
        return error_to_problem_json(&kb_core::Error::NotFound(format!(
            "no transcript in capture for session {session_id}"
        )))
        .into_response();
    };

    let mut scrub = parse_scrub_layers(&q.scrub);
    if crate::scrub::looks_non_loopback(
        Some(peer.ip()),
        &headers,
        &state.origin.trusted_proxies.load(),
    ) {
        scrub.secrets = true;
        scrub.entropy = true;
    }
    let built = tokio::task::spawn_blocking(move || {
        if scrub.any() {
            kb_core::session_scrub::scrub_transcript(&jsonl, &scrub)
        } else {
            (jsonl, kb_core::session_scrub::ScrubReport::default())
        }
    })
    .await;
    let (text, report) = match built {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(session_id = %session_id, error = %e, "raw scrub joined with error");
            return error_to_problem_json(&kb_core::Error::Internal(anyhow::anyhow!(
                "raw scrub failed: {e}"
            )))
            .into_response();
        }
    };

    let mut resp = (StatusCode::OK, text).into_response();
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        "x-kb-session-scrubbed",
        HeaderValue::from_static(if report.total > 0 { "1" } else { "0" }),
    );
    if let Ok(v) = HeaderValue::from_str(&report.total.to_string()) {
        h.insert("x-kb-redactions", v);
    }
    resp
}

// --- W7 (sessions-rethink R15/LF-1/LF-3b) — live-follow ---------------------

/// A 403 that never leaks anything about WHY (LF-5's flat rule: refuse
/// non-loopback with 403, always `no-store` — unlike `/export`/`/view`'s
/// scrub-floor-and-serve posture, there is no redaction layer that makes
/// serving a live, mid-flight, unscrubbed transcript safe to a non-loopback
/// caller, so this is a hard refusal rather than a forced floor).
fn loopback_only_forbidden() -> Response {
    let mut resp = error_to_problem_json(&kb_core::Error::Forbidden(
        "the live-session lane (presence/live) is loopback-only in v1".to_string(),
    ));
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct PresenceEntry {
    pub session_id: String,
    pub mtime_unix: i64,
    pub bytes: u64,
    pub project_slug: String,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct PresenceResponse {
    /// `false` when `[sessions] live_transcripts_dir` is unconfigured — the
    /// stable, cheap answer every prod/phone deployment gets (LF-1).
    pub enabled: bool,
    pub live: Vec<PresenceEntry>,
}

/// `GET /api/sessions/presence` — LF-1's Tier-1 stat-only presence probe:
/// which live transcripts (under `[sessions] live_transcripts_dir`) have
/// been written to within `live_window_secs`. Static route, registered
/// BEFORE `/{session_id}` (router.rs ordering rule) — this can never be
/// shadowed by (or shadow) a real session id.
///
/// **Loopback-only HARD (LF-5)**: `project_slug` discloses filesystem path
/// structure, and unlike `/export`/`/view`/`/raw` there is no scrub layer
/// that makes this safe to serve non-loopback — a non-loopback request
/// 403s even with a valid bearer token (stricter than `auth_bearer`'s own
/// posture; invariant #4's fail-closed ethos extended to this lane).
///
/// Cheap by construction (LF-1 lesson #1, design archaeology from a
/// retired internal cockpit prototype): a bounded `readdir` walk, `stat` only — no
/// transcript file is ever opened here.
pub async fn presence(
    State(state): State<Arc<KbHandles>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    // Loopback gate FIRST (LF-5) — before any cache read or config await.
    if !crate::middleware::is_loopback_origin(
        Some(peer.ip()),
        &headers,
        &state.origin.trusted_proxies.load(),
    ) {
        return loopback_only_forbidden();
    }

    let sessions_cfg = state.config.read().await.sessions.clone();
    let Some(dir) = sessions_cfg.resolved_live_dir() else {
        return no_store_json(PresenceResponse {
            enabled: false,
            live: vec![],
        });
    };
    let window_secs = sessions_cfg.live_window_secs() as i64;

    // ~1s TTL in-process cache per live-dir path (PSRV-3). Guard is dropped
    // before the await (#15); a miss pays one readdir walk.
    if let Some(hit) = presence_cache_get(&dir, window_secs) {
        return no_store_json(PresenceResponse {
            enabled: true,
            live: hit,
        });
    }

    let dir_for_scan = dir.clone();
    let live = tokio::task::spawn_blocking(move || scan_live_presence(&dir_for_scan, window_secs))
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(error = %e, "presence scan join error");
            Vec::new()
        });
    presence_cache_put(dir, window_secs, live.clone());
    no_store_json(PresenceResponse {
        enabled: true,
        live,
    })
}

/// ~1s TTL snapshot of the last successful presence scan, keyed on
/// `(live_dir, window_secs)`. Process-local; never held across `.await`.
const PRESENCE_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(1);

struct PresenceCacheEntry {
    dir: std::path::PathBuf,
    window_secs: i64,
    at: std::time::Instant,
    live: Vec<PresenceEntry>,
}

fn presence_cache() -> &'static std::sync::Mutex<Option<PresenceCacheEntry>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Option<PresenceCacheEntry>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(None))
}

fn presence_cache_get(dir: &std::path::Path, window_secs: i64) -> Option<Vec<PresenceEntry>> {
    let guard = presence_cache().lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.as_ref()?;
    if entry.dir != dir || entry.window_secs != window_secs {
        return None;
    }
    if entry.at.elapsed() > PRESENCE_CACHE_TTL {
        return None;
    }
    Some(entry.live.clone())
}

fn presence_cache_put(dir: std::path::PathBuf, window_secs: i64, live: Vec<PresenceEntry>) {
    let mut guard = presence_cache().lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(PresenceCacheEntry {
        dir,
        window_secs,
        at: std::time::Instant::now(),
        live,
    });
}

fn no_store_json<T: Serialize>(body: T) -> Response {
    let mut resp = Json(body).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

/// Bounded `readdir` walk: `<dir>/*/*.jsonl`, depth 1, capped at
/// [`PRESENCE_SCAN_CAP`] entries total (LF-1). Blocking — the caller
/// `spawn_blocking`s this so a slow/huge directory never stalls the async
/// runtime.
const PRESENCE_SCAN_CAP: usize = 4096;

// `scanned` accumulates across BOTH loop levels (a global cap over every
// project subdirectory, not a per-directory `enumerate()`), so clippy's
// "use enumerate" suggestion doesn't apply here — it would reset the count
// at each project boundary instead of capping the whole walk.
#[allow(clippy::explicit_counter_loop)]
fn scan_live_presence(dir: &std::path::Path, window_secs: i64) -> Vec<PresenceEntry> {
    let mut out = Vec::new();
    let mut scanned = 0usize;
    let now = chrono::Utc::now().timestamp();
    let Ok(project_dirs) = std::fs::read_dir(dir) else {
        return out;
    };
    'outer: for proj in project_dirs.flatten() {
        let proj_path = proj.path();
        if !proj_path.is_dir() {
            continue;
        }
        let slug = proj.file_name().to_string_lossy().into_owned();
        let Ok(files) = std::fs::read_dir(&proj_path) else {
            continue;
        };
        for f in files.flatten() {
            if scanned >= PRESENCE_SCAN_CAP {
                break 'outer;
            }
            scanned += 1;
            let p = f.path();
            if p.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let Ok(meta) = f.metadata() else { continue };
            let Ok(modified) = meta.modified() else {
                continue;
            };
            let mtime_unix = modified
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            if now - mtime_unix > window_secs {
                continue;
            }
            let Some(sid) = p.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            out.push(PresenceEntry {
                session_id: sid.to_string(),
                mtime_unix,
                bytes: meta.len(),
                project_slug: slug.clone(),
            });
        }
    }
    out
}

/// Query for `GET /api/sessions/{sid}/live`.
#[derive(Debug, Default, Deserialize)]
pub struct LiveQuery {
    /// Byte offset to tail from. Absent (or a value with no matching cached
    /// carry) triggers a stateless bootstrap over the last 2 MiB — see
    /// `kb_core::sessions::tail::read_bootstrap_window`.
    from: Option<u64>,
    /// `raw=1` (or `true`/`on` — [`wants_raw_flag`]'s tolerant grammar,
    /// mirroring `routes::artifact::wants_raw`) returns decoded JSONL lines
    /// verbatim instead of interpreted `session-view/1` events — no carry,
    /// no bootstrap, no join state. A bare `bool` field would reject
    /// `raw=1` outright (`serde`'s bool deserializer only accepts the
    /// literal strings `"true"`/`"false"`), so this is a `String` parsed
    /// leniently instead.
    raw: Option<String>,
}

/// Lenient boolean query-flag parse — `"1"`, `"true"`, or `"on"` (mirrors
/// `routes::artifact::wants_raw`'s grammar). Anything else (including
/// absent) is `false`.
fn wants_raw_flag(v: &Option<String>) -> bool {
    matches!(v.as_deref(), Some("1") | Some("true") | Some("on"))
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct LiveDeltaResponse {
    pub sid: String,
    pub from: u64,
    pub next_from: u64,
    pub size: u64,
    /// `mtime(file) < live_window_secs` — a writer is active right now.
    pub live: bool,
    /// Advisory: a capture newer than the live file's last write exists AND
    /// `live` is false. The client's REAL stop signal is the
    /// `session.captured` SSE event, never this field.
    pub ended: bool,
    pub truncated_restart: bool,
    /// Lines that could never be interpreted at all this delta: unparseable
    /// complete JSONL lines (`ViewCarry::stats().unparsed`) plus an
    /// oversized unterminated fragment the tailer had to drop, if any.
    /// Always `0` in `raw` mode (nothing is parsed).
    pub parse_failures: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub events: Option<Vec<kb_core::sessions::view::ViewEvent>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub raw_lines: Option<Vec<String>>,
}

/// `GET /api/sessions/{sid}/live?from=&raw=` — LF-3b: a loopback-only,
/// request-response DELTA over the live JSONL transcript (`[sessions]
/// live_transcripts_dir`). No standing stream (#24) — the SPA follow-mode
/// panel and `kb sessions read --follow` both POLL this every few seconds
/// while actively following; each response is a complete-lines-only
/// consistent window the client loops over (bump `from` to `next_from`)
/// until `next_from == size`.
///
/// **Loopback-only HARD (LF-5)** — same posture as [`presence`], stricter
/// than `/export`/`/view`/`/raw`: a live transcript is unscrubbed,
/// mid-flight content the operator hasn't seen yet, so this refuses rather
/// than forces a redaction floor.
///
/// Flow: gate → 404 if Tier-1 isn't configured → resolve `sid` → path via
/// the SHARED [`kb_core::sessions::tail::resolve_live_transcript`] (the
/// SAME resolver `kb sessions read --live`/`--follow` calls, LF-4) → serve
/// either the interpreted delta (via the server-side
/// [`crate::live_tail_cache::LiveTailCache`], falling back to a stateless
/// bootstrap on any miss — the cache is NEVER load-bearing) or, under
/// `raw=1`, the decoded lines verbatim with no interpretation at all.
pub async fn live(
    State(state): State<Arc<KbHandles>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Query(q): Query<LiveQuery>,
) -> Response {
    if !crate::middleware::is_loopback_origin(
        Some(peer.ip()),
        &headers,
        &state.origin.trusted_proxies.load(),
    ) {
        return loopback_only_forbidden();
    }

    let sessions_cfg = state.config.read().await.sessions.clone();
    if sessions_cfg.resolved_live_dir().is_none() {
        let mut resp = no_store_json(serde_json::json!({"enabled": false}));
        *resp.status_mut() = StatusCode::NOT_FOUND;
        return resp;
    }

    // Best-effort: the newest capture's cwd (if any) sharpens the resolver's
    // first rung (`claude_project_slug`); a never-captured sid falls through
    // to its bounded glob fallback. `ended_at` feeds the advisory `ended`
    // field. ONE fan-out for both (not two `sessions_get` sweeps).
    let (newest_cwd, captured_ended_at) = locate_capture_cwd_and_ended(&state, &session_id).await;

    let sid_for_resolve = session_id.clone();
    let resolved = tokio::task::spawn_blocking(move || {
        kb_core::sessions::tail::resolve_live_transcript(
            &sid_for_resolve,
            &sessions_cfg,
            newest_cwd.as_deref(),
        )
    })
    .await
    .ok()
    .flatten();
    let Some(path) = resolved else {
        let mut resp = error_to_problem_json(&kb_core::Error::NotFound(format!(
            "no live transcript for session {session_id}"
        )));
        resp.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return resp;
    };

    let window_secs = { state.config.read().await.sessions.live_window_secs() as i64 };
    let from = q.from.unwrap_or(0);
    let raw_mode = wants_raw_flag(&q.raw);
    let sid = session_id.clone();
    let cache = state.live_tail_cache.clone();

    let built = tokio::task::spawn_blocking(move || -> std::io::Result<LiveDeltaResponse> {
        build_live_delta(
            &sid,
            &path,
            from,
            raw_mode,
            window_secs,
            captured_ended_at,
            &cache,
        )
    })
    .await;

    match built {
        Ok(Ok(body)) => no_store_json(body),
        Ok(Err(e)) => {
            tracing::warn!(session_id = %session_id, error = %e, "live delta read failed");
            // NotFound → 404 as before; every other IO kind → 500 with the
            // kind in the message (mirrors capture's PermissionDenied→Conflict
            // precedent — classify rather than collapse all IO to 404).
            let mut resp = if e.kind() == std::io::ErrorKind::NotFound {
                error_to_problem_json(&kb_core::Error::NotFound(format!(
                    "live transcript unreadable for session {session_id}"
                )))
            } else {
                error_to_problem_json(&kb_core::Error::Internal(anyhow::anyhow!(
                    "live transcript IO error for session {session_id}: {:?}",
                    e.kind()
                )))
            };
            resp.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            resp
        }
        Err(e) => {
            tracing::warn!(session_id = %session_id, error = %e, "live delta build joined with error");
            let mut resp = error_to_problem_json(&kb_core::Error::Internal(anyhow::anyhow!(
                "live delta build failed: {e}"
            )));
            resp.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            resp
        }
    }
}

/// The blocking half of [`live`]: all filesystem IO + the (de)serialization-
/// free interpretation pass. Pure enough to unit-test directly against a
/// scratch file (see the `tests` module).
#[allow(clippy::too_many_arguments)]
fn build_live_delta(
    sid: &str,
    path: &std::path::Path,
    from: u64,
    raw_mode: bool,
    window_secs: i64,
    captured_ended_at: Option<i64>,
    cache: &crate::live_tail_cache::LiveTailCache,
) -> std::io::Result<LiveDeltaResponse> {
    let meta = std::fs::metadata(path)?;
    let mtime_unix = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let now = chrono::Utc::now().timestamp();
    let live = now - mtime_unix <= window_secs;
    let ended = !live && captured_ended_at.is_some_and(|cap| cap > mtime_unix);

    if raw_mode {
        let reader = kb_core::sessions::tail::TailReader::new(path.to_path_buf(), from);
        let delta = reader.read_delta(kb_core::sessions::tail::LIVE_DELTA_MAX_BYTES)?;
        let raw_lines: Vec<String> = delta
            .complete_lines
            .lines()
            .map(|l| l.to_string())
            .collect();
        return Ok(LiveDeltaResponse {
            sid: sid.to_string(),
            from,
            next_from: delta.next_offset,
            size: delta.size,
            live,
            ended,
            truncated_restart: delta.truncated_restart,
            parse_failures: u32::from(delta.fragment_dropped),
            events: None,
            raw_lines: Some(raw_lines),
        });
    }

    let inode = crate::live_tail_cache::file_inode(&meta);

    // Try the incremental path: a cache hit at EXACTLY `from` lets us tail
    // just the new bytes and feed them into the existing carry.
    if let Some(carry) = cache.get(sid, inode, from) {
        let reader = kb_core::sessions::tail::TailReader::new(path.to_path_buf(), from);
        let delta = reader.read_delta(kb_core::sessions::tail::LIVE_DELTA_MAX_BYTES)?;
        if !delta.truncated_restart {
            let (events, new_carry) =
                kb_core::sessions::view::view_append(carry, &delta.complete_lines);
            let parse_failures = new_carry.stats().unparsed + u32::from(delta.fragment_dropped);
            cache.put(sid, inode, delta.next_offset, new_carry);
            return Ok(LiveDeltaResponse {
                sid: sid.to_string(),
                from,
                next_from: delta.next_offset,
                size: delta.size,
                live,
                ended,
                truncated_restart: false,
                parse_failures,
                events: Some(events),
                raw_lines: None,
            });
        }
        // Fall through to the stateless bootstrap below — the file was
        // truncated/rotated/rewritten out from under the cached carry.
    }

    // Stateless bootstrap fallback (LF-4: "always correct" — a cold start,
    // a `from` with no matching carry, or the truncation case above all
    // land here). Ignores the client's `from` for INTERPRETATION purposes
    // (the live view is a tail window, not the full document); `next_from`
    // reflects the real resumption point regardless of what was requested.
    let (window, resume_offset) = kb_core::sessions::tail::read_bootstrap_window(path)?;
    let carry = kb_core::sessions::view::view_bootstrap(&window);
    let parse_failures = carry.stats().unparsed;
    let size = std::fs::metadata(path)?.len();
    cache.put(sid, inode, resume_offset, carry);
    Ok(LiveDeltaResponse {
        sid: sid.to_string(),
        from,
        next_from: resume_offset,
        size,
        live,
        ended,
        truncated_restart: from > resume_offset,
        parse_failures,
        events: Some(Vec::new()),
        raw_lines: None,
    })
}

/// Same fan-out shape as [`locate_capture`], projected to just `(cwd,
/// ended_at)` — the `/live` route's two best-effort inputs (the resolver's
/// cwd→slug rung, and the advisory `ended` field) — in ONE `sessions_get`
/// sweep rather than two. A separate query rather than reusing
/// `locate_capture`'s tuple because that type is already named + used
/// elsewhere (`LocatedSession`-shaped call sites) without a `cwd` field.
async fn locate_capture_cwd_and_ended(
    state: &Arc<KbHandles>,
    session_id: &str,
) -> (Option<String>, Option<i64>) {
    type CwdEnded = (Option<String>, i64);
    let mut futs: Vec<super::CorpusFut<'_, Option<CwdEnded>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            match ctx.storage.sessions_get(session_id.to_string()).await {
                Ok(Some(row)) => Some((row.cwd, row.ended_at)),
                Ok(None) => None,
                Err(e) => {
                    tracing::warn!(kb = %kb_name, session_id = %session_id, error = %e, "sessions_get failed in locate_capture_cwd_and_ended");
                    None
                }
            }
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    match super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
        .next()
    {
        Some((cwd, ended_at)) => (cwd, Some(ended_at)),
        None => (None, None),
    }
}

// --- LSC-2 (docs/research/kb-live-sessions-cockpit-2026-08.html §6
// "Shaping the server") — the live-sessions cockpit's DAEMON side: beat
// intake into `state.live_registry` (`crate::live_registry` — storage is
// NOTHING, LF-7) and the merged read layering it over a Tier-0 degraded
// view rebuilt from landed captures. Daemon-wide, NOT per-kb (a beat
// arrives before any capture exists, so there is no kb to attribute it to
// yet) — unlike every other route in this file, neither route takes a
// `{kb}` path segment. `auth_bearer`, NOT loopback-only (the router.rs
// `/api` tree already layers it) — the one deliberate departure from
// `presence`/`live` above; see [`live_status`]'s doc comment for why that's
// safe. ------------------------------------------------------------------

/// `POST /api/sessions/beat` request body — MUST match `plugins/kb-memory/
/// hooks/kb-beat.sh`'s JSON exactly (LSC-3, already shipping beats at this
/// route before it existed — they 404'd until this landed). Every field
/// beyond `session_id`/`harness`/`event`/`at` really is optional: the hook
/// omits `title` entirely (only the design's wire example carries it), and
/// this struct must be just as liberal — an UNDECLARED JSON key is silently
/// ignored by serde's default behaviour (no `deny_unknown_fields`, on
/// purpose: the hook and the daemon will version-skew across deploys,
/// design §6/"WHAT TO BUILD" B).
#[derive(Debug, Deserialize)]
pub struct BeatBody {
    #[serde(default)]
    pub v: Option<i64>,
    pub session_id: String,
    pub harness: String,
    pub event: String,
    pub at: String,
    /// When the hook started, in unix milliseconds: two beats of one second
    /// have an order. A `Value`: what is no such number is dropped, and
    /// `at` counts then.
    #[serde(default)]
    pub at_ms: Option<serde_json::Value>,
    pub host: Option<String>,
    pub pid: Option<i64>,
    pub cwd: Option<String>,
    pub model: Option<String>,
    #[serde(default)]
    pub lease_secs: Option<i64>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub last_line: Option<String>,
    #[serde(default)]
    pub detail: Option<BeatDetail>,
    /// T13 — optional kb-term echo (`KB_TERM_ID`). Deliberately a `Value`,
    /// like `BeatDetail::paths`/`background`: a non-string claim (e.g.
    /// `{"term": 123}`) is dropped by [`verified_term`], never a reason to
    /// 400 the beat. Unknown/invalid/unverified string claims are likewise
    /// dropped silently; the beat is always accepted (never a 400).
    #[serde(default)]
    pub term: Option<serde_json::Value>,
    /// STATREG — the typed status of an `event == "status"` beat. A `Value`
    /// like `term`: a malformed shape is dropped by
    /// [`LiveStatusInfo::from_wire`], never a 400.
    #[serde(default)]
    pub status: Option<serde_json::Value>,
    /// GLANCE1 — a one-line hint of the operator's first prompt (<= 70 chars),
    /// sent once on the first `prompt` beat. Memory-only; scrubbed at intake
    /// by [`sanitize_first_prompt`] and used only as a name-ladder rung. On a
    /// `status` beat `title` carries the harness's native session name.
    #[serde(default)]
    pub first_prompt: Option<String>,
    /// The event an `event == "resend"` beat says again: see [`resent_event`].
    #[serde(default)]
    pub resent_event: Option<String>,
    /// On the `start` beat of a session omp made out of another one: `{session_id,
    /// kind}`. A `Value` like `term`: any other shape is dropped, never a 400.
    #[serde(default)]
    pub came_from: Option<serde_json::Value>,
}

/// The `200` body of a `status` beat.
#[derive(Serialize)]
struct StatusBeatResponse {
    ok: bool,
    session_id: String,
    applied: bool,
    changed: bool,
}

/// The `200` body of a `resend` beat.
#[derive(Serialize)]
struct ResendBeatResponse {
    ok: bool,
    session_id: String,
    applied: bool,
}

/// The `session.status` SSE payload: identity only, never values.
#[derive(Serialize)]
struct SessionStatusPayload<'a> {
    session_id: &'a str,
    harness: &'a str,
}

/// A page that shows the row reads its status again.
pub(crate) fn emit_session_status(state: &KbHandles, session_id: &str, harness: &str) {
    let payload = SessionStatusPayload {
        session_id,
        harness,
    };
    if let Ok(payload) = serde_json::to_value(payload) {
        state.bus.emit("session.status", payload);
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct BeatDetail {
    #[serde(default)]
    pub reason: Option<String>,
    /// The tool a beat names. On an `event == "tool"` write-tool beat
    /// (`Edit`/`Write`/`MultiEdit`/`NotebookEdit`) it is stored with each
    /// touch; on a `phase == "start"` tool beat it is the started tool
    /// (OL IDEA4, reduced to a `tool_label`); on a `blocked` beat it is
    /// the tool the permission prompt names.
    #[serde(default)]
    pub tool: Option<String>,
    /// OL IDEA4 — `"start"` marks a tool-START beat (Claude `PreToolUse`).
    /// Any other value, or none, is an ordinary beat.
    #[serde(default)]
    pub phase: Option<String>,
    /// OL PRES1 — absolute paths a write-tool beat touched. Only honoured
    /// on `event == "tool"`; see [`sanitize_touches`].
    /// Deliberately `Value`s: a non-string entry is dropped by
    /// [`sanitize_touches`], never a reason to reject the beat.
    #[serde(default)]
    pub paths: Vec<serde_json::Value>,
    /// The session's repo root (worktree top-level). Used ONLY to relativise
    /// `paths`; never stored, never returned.
    #[serde(default)]
    pub root: Option<String>,
    /// The session's project label (basename of the MAIN checkout).
    #[serde(default)]
    pub project: Option<String>,
    /// OL PRES2 — basename of the root's directory when the session runs in
    /// a LINKED worktree (absent for the main checkout). A label, never a
    /// path; an invalid one drops the beat's touches rather than letting a
    /// worktree edit read as an edit to the main checkout.
    #[serde(default)]
    pub worktree: Option<String>,
    /// AH7 — background work a `turn_end` beat reported still in flight:
    /// `{agent, shell, other}` counts. A `Value` for the same reason `paths`
    /// is: a malformed shape is dropped by [`sanitize_background`], never a
    /// reason to 400 the beat.
    #[serde(default)]
    pub background: Option<serde_json::Value>,
    /// BPH — a `turn_end` beat sets `true` when its in-flight count (including
    /// an absent one, meaning zero) is trustworthy. A `Value` for the same
    /// reason `background` is: anything but a boolean `true` reads as "not
    /// known", never a reason to 400 the beat.
    #[serde(default)]
    pub background_known: Option<serde_json::Value>,
    /// GLANCE1 — the pending request of a `blocked` beat. A `Value` for the
    /// same reason `background` is: a malformed shape is dropped by
    /// [`sanitize_request`], never a reason to 400 the beat.
    #[serde(default)]
    pub request: Option<serde_json::Value>,
    /// Why the turn of a `turn_end` beat failed: `{why, until?}`. A `Value` for
    /// the same reason `background` is; read by `terminal::go_on`.
    #[serde(default)]
    pub failed: Option<serde_json::Value>,
    /// The subagent a beat is about; absent for the main thread. This and the
    /// four below are `Value`s for the same reason `background` is, and are read
    /// by [`ask_beat`] alone.
    #[serde(default)]
    pub agent: Option<serde_json::Value>,
    /// Names the call that asks, on a `blocked` beat and on the `unblocked`
    /// one that ends it.
    #[serde(default)]
    pub call: Option<serde_json::Value>,
    /// What an `unblocked` beat ends: `"call"`, `"agent"`, else everything.
    #[serde(default)]
    pub scope: Option<serde_json::Value>,
    /// `true` on a `blocked` beat that only follows a question which should
    /// have been told of already.
    #[serde(default)]
    pub confirm: Option<serde_json::Value>,
    /// `true` on a `turn_end` beat: a person stopped the turn.
    #[serde(default)]
    pub stopped: Option<serde_json::Value>,
}

/// Longest path/root/project string a beat may carry (bytes).
const BEAT_PATH_MAX_BYTES: usize = 1024;
/// Most paths one beat may carry; the rest are dropped.
const BEAT_PATHS_MAX: usize = 8;

fn beat_str_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= BEAT_PATH_MAX_BYTES && !s.chars().any(|c| c.is_control())
}

/// Split an absolute path into its components. `None` when it is not
/// absolute, is over-long or carries a control character (NUL included), or
/// has a `..` segment. Empty and `.` segments are skipped.
fn abs_components(p: &str) -> Option<Vec<&str>> {
    if !beat_str_ok(p) || !p.starts_with('/') {
        return None;
    }
    let mut out = Vec::new();
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => return None,
            s => out.push(s),
        }
    }
    Some(out)
}

/// OL PRES1 — turn a beat's `detail` into the touches to remember. Paths are
/// honoured only on `event == "tool"`, only when the beat also carries a
/// valid `root` and `project`, and each path must lie component-wise under
/// `root`; what is kept is the path RELATIVE to `root`. Anything else
/// (non-absolute, over-long, control chars, a `..` segment, outside the
/// root, a 9th path) is dropped silently — the beat itself is always
/// accepted. The absolute path and the root are not retained.
fn sanitize_touches(
    event: &str,
    detail: Option<&BeatDetail>,
    now_unix: i64,
) -> Vec<crate::live_registry::Touch> {
    let Some(d) = detail else { return Vec::new() };
    if event != "tool" || d.paths.is_empty() {
        return Vec::new();
    }
    // A root of "/" (zero components) would make every absolute path
    // "inside" it, so the rel would be the whole path. Refuse it. Any other
    // root is trusted as the beat states it: the scrub is relative-path-only
    // (attribution, not authorization; invariant #4).
    let Some(root) = d
        .root
        .as_deref()
        .and_then(abs_components)
        .filter(|r| !r.is_empty())
    else {
        return Vec::new();
    };
    let project = d.project.as_deref().map(str::trim).unwrap_or("");
    if !beat_str_ok(project) || project.len() > 128 || project.contains('/') {
        return Vec::new();
    }
    let worktree = match d.worktree.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(w) if beat_str_ok(w) && w.len() <= 128 && !w.contains('/') => Some(w.to_string()),
        Some(_) => return Vec::new(),
    };
    let tool = d
        .tool
        .as_deref()
        .filter(|t| {
            !t.is_empty()
                && t.len() <= 32
                && t.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
        })
        .unwrap_or("unknown");
    d.paths
        .iter()
        .filter_map(serde_json::Value::as_str)
        .take(BEAT_PATHS_MAX)
        .filter_map(|p| {
            let comps = abs_components(p)?;
            if comps.len() <= root.len() || comps[..root.len()] != root[..] {
                return None;
            }
            Some(crate::live_registry::Touch {
                project: project.to_string(),
                worktree: worktree.clone(),
                rel: comps[root.len()..].join("/"),
                at_unix: now_unix,
                tool: tool.to_string(),
            })
        })
        .collect()
}

/// kb-beat.sh's own default (`KB_BEAT_LEASE_SECS`, design §5's example
/// value) — applied when a beat omits `lease_secs` entirely.
const DEFAULT_LEASE_SECS: i64 = 900;

/// LSC-2 Tier-0 — per-kb row bound for the "recent captures with no
/// registry entry" degraded layer (design §6). The activity window is what
/// normally limits the read; this caps a corpus where more sessions than
/// that were active inside it, keeping the most recently active ones.
const TIER0_SCAN_LIMIT: u32 = 500;

/// Map a beat's `event` to the [`Holder`] axis plus whether it's a
/// `blocked` beat — the ONLY interpretation the daemon does on intake
/// (design "WHAT TO BUILD" B): `start`/`prompt`/`tool`/`unblocked` →
/// `Agent`; `turn_end` → `Human`; `blocked` → `Agent` (+ the flag, so a
/// presenter can render a distinct waiting-lane reason without a new
/// `LiveState` variant); `end` → `Ended`. `None` for anything outside this
/// closed vocabulary — the caller 400s rather than guessing.
fn map_event(event: &str) -> Option<(Holder, bool)> {
    match event {
        "start" | "prompt" | "tool" | "unblocked" => Some((Holder::Agent, false)),
        "turn_end" => Some((Holder::Human, false)),
        "blocked" => Some((Holder::Agent, true)),
        "end" => Some((Holder::Ended, false)),
        _ => None,
    }
}

/// What a `resend` beat says again: the last event of a session that a
/// restarted daemon does not know, with its original `at`. It is an event name
/// of its own, not a flag on an ordinary beat, so an older daemon refuses it
/// (400, nothing recorded) instead of taking it for something new. Only how a
/// session stands can be said again; a start or an end cannot.
fn resent_event(named: Option<&str>) -> Option<&str> {
    named.filter(|e| matches!(*e, "prompt" | "turn_end" | "blocked"))
}

/// AH7 — the background counts a beat may carry: `turn_end` only, parsed by
/// the ONE [`BackgroundCounts::from_wire`]. Anything malformed is a silent
/// drop; the beat is always accepted.
fn sanitize_background(event: &str, detail: Option<&BeatDetail>) -> Option<BackgroundCounts> {
    if event != "turn_end" {
        return None;
    }
    detail?
        .background
        .as_ref()
        .and_then(BackgroundCounts::from_wire)
}

/// BPH — the `background_known` marker of a `turn_end` beat: a strict boolean
/// `true`, nothing else, read by the ONE kb-core parser (BPH-S4).
fn sanitize_background_known(event: &str, detail: Option<&BeatDetail>) -> bool {
    event == "turn_end"
        && kb_core::sessions::live::background_known_from_wire(
            detail.and_then(|d| d.background_known.as_ref()),
        )
}

/// GLANCE1 — the pending request a beat may carry: `blocked` only, parsed by
/// the ONE [`BlockedRequest::from_wire`] (strict shape, scrubbed, dropped
/// whole when a token pattern survives). Anything malformed is a silent drop;
/// the beat is always accepted.
fn sanitize_request(event: &str, detail: Option<&BeatDetail>) -> Option<BlockedRequest> {
    if event != "blocked" {
        return None;
    }
    detail?.request.as_ref().and_then(BlockedRequest::from_wire)
}

/// GLANCE1 — a beat's `first_prompt` / a status beat's native `title`:
/// single line, at most [`kb_core::sessions::live::LIVE_NAME_MAX_CHARS`]
/// chars, secrets-scrubbed, dropped whole when a token pattern survives.
fn sanitize_first_prompt(raw: Option<&str>) -> Option<String> {
    raw.and_then(|s| {
        kb_core::sessions::live::scrub_line_opt(s, kb_core::sessions::live::LIVE_NAME_MAX_CHARS)
    })
}

/// OL IDEA4 — what a beat does to the row's remembered last-started tool.
/// `start|prompt|turn_end|end` clear it (a turn boundary); a `tool` beat
/// with `detail.phase == "start"` starts it, the name reduced through
/// [`tool_label`] and the instant capped at `now`; everything else (a
/// heartbeat or write-tool `tool` beat, `blocked`, `unblocked`) keeps it.
fn tool_update_for(
    event: &str,
    detail: Option<&BeatDetail>,
    at_unix: i64,
    now_unix: i64,
) -> crate::live_registry::ToolUpdate {
    use crate::live_registry::{LastTool, ToolUpdate};
    match event {
        "start" | "prompt" | "turn_end" | "end" => ToolUpdate::Clear { at_unix },
        "tool" => match detail {
            Some(d) if d.phase.as_deref() == Some("start") => ToolUpdate::Started(LastTool {
                name: tool_label(d.tool.as_deref().unwrap_or("")),
                at_unix: at_unix.min(now_unix),
            }),
            _ => ToolUpdate::Keep,
        },
        _ => ToolUpdate::Keep,
    }
}

/// Longest blocked-reason text kept (chars). The reason is Claude's own UI
/// text, never transcript bytes; the forced scrub re-caps it to the same
/// bound for non-loopback callers.
const BLOCKED_REASON_MAX_CHARS: usize = 120;

/// What a beat does to the sticky blocked flag: `blocked` sets, a `tool`
/// heartbeat keeps, every other event clears.
pub(crate) fn block_effect(event: &str) -> crate::live_registry::BlockEffect {
    use crate::live_registry::BlockEffect;
    match event {
        "blocked" => BlockEffect::Set,
        "tool" => BlockEffect::Keep,
        _ => BlockEffect::Clear,
    }
}

/// A name a hook gives an agent or a call: at most `max` chars of
/// `[A-Za-z0-9_.:-]`.
fn hook_token(name: Option<&str>, max: usize) -> Option<String> {
    let t = name?;
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-');
    ((1..=max).contains(&t.len()) && t.chars().all(plain)).then(|| t.to_string())
}

/// A call name as the hooks send it, on a beat and on a dispatch request.
pub(crate) fn ask_call(name: Option<&str>) -> Option<String> {
    hook_token(name, 200)
}

/// What a beat says of the open questions (`crate::live_asks`). A hook that
/// knows none of the fields says it as it always did: its `blocked` with a
/// request asks, one without a request only follows, and its `unblocked` ends
/// everything.
fn ask_beat(
    event: &str,
    detail: Option<&BeatDetail>,
    at_ms: Option<&serde_json::Value>,
    at_unix: i64,
    now_ms: i64,
    has_request: bool,
) -> crate::live_asks::AskBeat {
    use crate::live_asks::{AskAct, AskBeat};
    let is_true = |v: Option<&serde_json::Value>| v.and_then(serde_json::Value::as_bool);
    let exact = at_ms.and_then(serde_json::Value::as_i64).filter(|n| *n > 0);
    let agent = hook_token(detail.and_then(|d| d.agent.as_ref()?.as_str()), 128);
    let call = ask_call(detail.and_then(|d| d.call.as_ref()?.as_str()));
    let scope = detail.and_then(|d| d.scope.as_ref()?.as_str());
    let confirms = is_true(detail.and_then(|d| d.confirm.as_ref())) == Some(true);
    let stopped = is_true(detail.and_then(|d| d.stopped.as_ref())) == Some(true);
    let act = match event {
        "tool" => AskAct::Keep,
        "prompt" | "turn_end" => AskAct::CloseMain,
        "blocked" if confirms => AskAct::Confirm,
        "blocked" if has_request || exact.is_some() || agent.is_some() || call.is_some() => {
            AskAct::Raise
        }
        "blocked" => AskAct::Confirm,
        "unblocked" => match (scope, &call) {
            (Some("call"), Some(_)) => AskAct::CloseCall,
            (Some("agent"), _) => AskAct::CloseAgent,
            _ => AskAct::CloseAll,
        },
        _ => AskAct::CloseAll,
    };
    AskBeat {
        act,
        agent: agent.unwrap_or_default(),
        call,
        // A clock that runs ahead must not make every later answer an old one.
        at_ms: exact.unwrap_or(at_unix.saturating_mul(1000)).min(now_ms),
        exact: exact.is_some(),
        heard_ms: now_ms,
        stopped: match event {
            "turn_end" => Some(stopped),
            "unblocked" => None,
            _ => Some(false),
        },
    }
}

/// A tool name safe to broadcast and render: 1..=128 chars of
/// `[A-Za-z0-9_.:-]`.
fn valid_tool_name(t: &str) -> bool {
    kb_core::sessions::live::is_beat_tool_name(t)
}

/// The `(detail_reason, blocked_tool)` a beat stores: on a `blocked` event
/// only, the reason as one secrets-scrubbed line capped at
/// [`BLOCKED_REASON_MAX_CHARS`] (dropped on a surviving token) and the tool
/// iff [`valid_tool_name`]; on every other event both are `None`. An invalid
/// tool never rejects the beat.
fn blocked_detail(event: &str, detail: Option<&BeatDetail>) -> (Option<String>, Option<String>) {
    if event != "blocked" {
        return (None, None);
    }
    let Some(d) = detail else { return (None, None) };
    let reason = d
        .reason
        .as_deref()
        .and_then(|s| kb_core::sessions::live::scrub_line_opt(s, BLOCKED_REASON_MAX_CHARS));
    let tool = d
        .tool
        .as_deref()
        .filter(|t| valid_tool_name(t))
        .map(str::to_string);
    (reason, tool)
}

/// The `session.state` SSE payload for one beat, or for a row that ended with
/// its terminal (`terminal::events`), or `None` when the derived
/// view `(state, blocked)`, the pending request's fingerprint, whether
/// background agents are reported (`agents_working`), which question is shown
/// of how many, whether kb is sure that it still waits AND whether the person
/// stopped the turn did not change (a changed request on an already-blocked row fires too, carrying
/// only the `request_kind` enum). Never carries free text
/// (`detail_reason`, `title`, `last_line`, `cwd`); `blocked_tool` is a
/// validated token and appears only on a blocked row.
fn session_state_payload(
    outcome: &crate::live_registry::RecordOutcome,
) -> Option<serde_json::Value> {
    let request_fp = outcome
        .row
        .request
        .as_ref()
        .map(BlockedRequest::fingerprint);
    if (outcome.previous_state, outcome.previous_blocked)
        == (Some(outcome.state), Some(outcome.row.blocked))
        && outcome.previous_request_fp == request_fp
        && outcome.previous_reports_agents == outcome.row.reports_agents()
        && outcome.previous_asks == Some(outcome.row.asks.mark())
    {
        return None;
    }
    Some(session_state_body(&outcome.row, outcome.state))
}

/// How a session stands, without any of its text.
fn session_state_body(row: &crate::live_registry::LiveRow, state: LiveState) -> serde_json::Value {
    let mut v = serde_json::json!({
        "session_id": row.session_id,
        "harness": row.harness,
        "state": state,
        "holder": row.holder,
        "project": derive_project(row.cwd.as_deref()),
        "since_unix": row.last_activity_unix,
        "blocked": row.blocked,
    });
    // BGDONE: a flag, never the count. The end of this turn is not news yet.
    if row.reports_agents() {
        v["agents_working"] = serde_json::Value::Bool(true);
    }
    if row.asks.stopped() {
        v["stopped"] = serde_json::Value::Bool(true);
    }
    if row.blocked {
        // The start of the question tells one from the next.
        if let Some(asked) = row.blocked_since_unix {
            v["asked_unix"] = asked.into();
        }
        if row.asks.unsure() {
            v["asks_unsure"] = serde_json::Value::Bool(true);
        }
        if let Some(t) = &row.blocked_tool {
            v["blocked_tool"] = serde_json::Value::String(t.clone());
        }
        // GLANCE1 — the closed enum word only; the request text never rides
        // SSE (a subscriber that wants it reads `live-status`).
        if let Some(r) = &row.request {
            v["request_kind"] = serde_json::Value::String(r.kind.as_str().to_string());
        }
    }
    v
}

/// The session told the operator something: a page that is open reads the live
/// rows again and finds it there. As for a changed request, the event says how
/// the session stands and nothing of the text, nor that there is one.
pub(crate) fn emit_session_told(
    state: &KbHandles,
    row: &crate::live_registry::LiveRow,
    live: LiveState,
) {
    let mut payload = session_state_body(row, live);
    payload["project"] = live_project(state, row.cwd.as_deref()).into();
    state.bus.emit("session.state", payload);
}

/// [`session_state_payload`] with the project a list shows for the session: the
/// payload itself knows only the folder it runs in.
pub(crate) fn session_state_event(
    state: &KbHandles,
    outcome: &crate::live_registry::RecordOutcome,
) -> Option<serde_json::Value> {
    let mut payload = session_state_payload(outcome)?;
    payload["project"] = live_project(state, outcome.row.cwd.as_deref()).into();
    Some(payload)
}

/// Tell the pages of a change that no beat brought: the daemon found out itself
/// that a question is over, or that it cannot see.
pub(crate) fn emit_asks(state: &KbHandles, outcome: Option<&crate::live_registry::RecordOutcome>) {
    if let Some(payload) = outcome.and_then(|o| session_state_event(state, o)) {
        state.bus.emit("session.state", payload);
    }
}

/// The same of what was so before this daemon began: `resent`, so that no device
/// is told of it once more.
pub(crate) fn emit_resent(
    state: &KbHandles,
    outcome: Option<&crate::live_registry::RecordOutcome>,
) {
    if let Some(mut payload) = outcome.and_then(|o| session_state_event(state, o)) {
        payload["resent"] = true.into();
        state.bus.emit("session.state", payload);
    }
}

/// Parse the beat's `at` field: RFC 3339 (`kb-beat.sh` emits `date -u
/// +%Y-%m-%dT%H:%M:%SZ`), falling back to a bare unix-seconds integer
/// (forward-compat for an adapter that skips the ISO round-trip). `None` on
/// anything else — the caller 400s.
fn parse_beat_at(at: &str) -> Option<i64> {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(at) {
        return Some(dt.timestamp());
    }
    at.trim().parse::<i64>().ok()
}

/// The name of the folder a session runs in, as `SessionOut::from_row`'s
/// `folder`: what a live row is called where no capture says which repository
/// the folder is a working copy of ([`live_project`]).
pub(crate) fn derive_project(cwd: Option<&str>) -> Option<String> {
    cwd.map(|c| {
        c.trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or(c)
            .to_string()
    })
}

/// T13 — verify a beat's `term` claim against the runner directory.
///
/// Never a 400: an unchecked or mismatched claim is simply dropped.
fn verified_term(
    dir: &crate::terminal::binding::TermDirectory,
    enabled: bool,
    raw: Option<&str>,
    pid: Option<i64>,
) -> Option<String> {
    if !enabled {
        return None;
    }
    let term = raw?;
    let pane_pid = dir.pane_pid(term);
    if crate::terminal::binding::claim_verified(term, pid, pane_pid) {
        Some(term.to_string())
    } else {
        None
    }
}

/// T13 — refresh the terminal directory from the runner, OFF the beat path.
///
/// Spawns at most one detached `tokio::spawn` task, guarded by an
/// in-flight `AtomicBool` and a 1 s minimum interval, calling the runner
/// `list` (500 ms timeout) then `directory.replace(..)` on success only.
/// The task selects against the shutdown watch so it never blocks an
/// in-process restart (#13). The beat route itself never awaits the runner.
fn maybe_refresh_term_dir(state: Arc<KbHandles>) {
    tokio::spawn(async move {
        crate::terminal::dir_refresh::refresh_term_dir(&state).await;
    });
}

/// T13 — extract `(id, pane_pid)` pairs from a runner `list` reply `data`.
///
/// Tolerates both wire shapes (a bare array or a `{"terms": array}`
/// envelope), mirroring `terms::list_contains`. `None` = malformed shape:
/// the caller must skip its success-only `replace` so the old directory is
/// kept untouched. A valid empty array is `Some(vec![])` and a replace with
/// it is correct (the runner really has no terms).
pub(crate) fn parse_term_items(data: &serde_json::Value) -> Option<Vec<(String, i64)>> {
    fn from_items(items: &[serde_json::Value]) -> Vec<(String, i64)> {
        items
            .iter()
            .filter_map(|item| {
                let id = item.get("id").and_then(|v| v.as_str())?.to_string();
                let pid = item.get("pane_pid").and_then(|v| v.as_i64())?;
                Some((id, pid))
            })
            .collect()
    }
    if let Some(items) = data.as_array() {
        return Some(from_items(items));
    }
    if let Some(items) = data.get("terms").and_then(|v| v.as_array()) {
        return Some(from_items(items));
    }
    None
}

/// `POST /api/sessions/beat` — LSC-2/3's push intake: map one lifecycle
/// EVENT (never a state — the daemon derives state, design §5's whole
/// discipline) into `state.live_registry`, then fire `session.state` iff
/// the derived state actually CHANGED (never once per beat, or a busy
/// fleet would flood every browser, invariant #24).
///
/// Cheap by construction: no storage-actor round trip, no disk IO — this
/// fires on every turn of every session (design §11's "hook latency" risk
/// list).
///
/// Liberal in what it accepts: an unknown-but-well-formed JSON key is
/// silently ignored (serde default, see [`BeatBody`]); an unknown `event`,
/// unknown `harness`, empty `session_id`, or unparseable `at` 400s with a
/// problem+json body. Never a panic, never a 500.
pub async fn beat(State(state): State<Arc<KbHandles>>, Json(mut body): Json<BeatBody>) -> Response {
    let resent = body.event == "resend";
    if resent {
        let Some(event) = resent_event(body.resent_event.as_deref()) else {
            return error_to_problem_json(&kb_core::Error::BadRequest(format!(
                "bad resent_event {:?} (expected one of: prompt, turn_end, blocked)",
                body.resent_event
            )));
        };
        body.event = event.to_string();
    }
    // STATREG: `status` is not a lifecycle event (it never maps to a holder);
    // it is handled below, after the shared validation.
    let is_status = body.event == "status";
    let mapped = map_event(&body.event);
    if mapped.is_none() && !is_status {
        return error_to_problem_json(&kb_core::Error::BadRequest(format!(
            "unknown beat event {:?} (expected one of: start, prompt, tool, \
             turn_end, blocked, unblocked, end, status, resend)",
            body.event
        )));
    }
    if !kb_core::sessions::HARNESSES.contains(&body.harness.as_str()) {
        return error_to_problem_json(&kb_core::Error::BadRequest(format!(
            "unknown beat harness {:?} (expected one of: {:?})",
            body.harness,
            kb_core::sessions::HARNESSES
        )));
    }
    if body.session_id.trim().is_empty() {
        return error_to_problem_json(&kb_core::Error::BadRequest(
            "beat session_id must not be empty".to_string(),
        ));
    }
    let Some(at_unix) = parse_beat_at(&body.at) else {
        return error_to_problem_json(&kb_core::Error::BadRequest(format!(
            "unparseable beat 'at' timestamp: {:?}",
            body.at
        )));
    };

    if is_status {
        // The windows of the plan Claude Code runs on belong to the login, not
        // to the session: they never enter the registry or `live-status`.
        if let Some(status) = body.status.as_ref().filter(|_| body.harness == "claude") {
            state
                .terminals
                .claude_windows
                .note(status, chrono::Utc::now().timestamp());
        }
        // GLANCE1 — a status beat may also carry the harness's native session
        // name as its top-level `title` (the statusLine `session_name`).
        let info = body.status.as_ref().and_then(LiveStatusInfo::from_wire);
        let native_title = sanitize_first_prompt(body.title.as_deref());
        let (applied, changed) = if info.is_none() && native_title.is_none() {
            (false, false)
        } else {
            let o = state.live_registry.record_status_with_title(
                &body.session_id,
                &body.harness,
                info,
                native_title,
            );
            (o.applied, o.changed)
        };
        if changed {
            emit_session_status(&state, &body.session_id, &body.harness);
        }
        return Json(StatusBeatResponse {
            ok: true,
            session_id: body.session_id,
            applied,
            changed,
        })
        .into_response();
    }
    let Some((holder, blocked)) = mapped else {
        return error_to_problem_json(&kb_core::Error::BadRequest(
            "unmappable beat event".to_string(),
        ));
    };

    let now_ms = chrono::Utc::now().timestamp_millis();
    let now_unix = now_ms / 1000;
    // A resent beat is never from the future: it could not be replaced then.
    let at_unix = if resent {
        at_unix.min(now_unix)
    } else {
        at_unix
    };
    // The start of the last answer is free text like `first_prompt`: one line,
    // scrubbed before it is capped, dropped whole on a surviving token.
    let last_line = body.last_line.as_deref().and_then(|s| {
        kb_core::sessions::live::scrub_line_opt(s, kb_core::sessions::OUTCOME_WIRE_MAX_CHARS)
    });
    let touches: std::collections::VecDeque<_> =
        sanitize_touches(&body.event, body.detail.as_ref(), now_unix).into();
    let (detail_reason, blocked_tool) = blocked_detail(&body.event, body.detail.as_ref());
    let effect = block_effect(&body.event);
    let tool_update = if resent {
        crate::live_registry::ToolUpdate::Keep
    } else {
        tool_update_for(&body.event, body.detail.as_ref(), at_unix, now_unix)
    };
    let background = sanitize_background(&body.event, body.detail.as_ref());
    let background_known = sanitize_background_known(&body.event, body.detail.as_ref());
    // Agents awaited for longer than that were told of before the restart, and
    // whether they still run is not known.
    let stale = resent
        && background.is_some()
        && now_unix - at_unix >= crate::live_registry::AGENTS_WAIT_SECS;
    let (background, background_known) = if stale {
        (None, false)
    } else {
        (background, background_known)
    };
    let request = sanitize_request(&body.event, body.detail.as_ref());
    let asks = crate::live_asks::Asks::of_beat(ask_beat(
        &body.event,
        body.detail.as_ref(),
        body.at_ms.as_ref(),
        at_unix,
        now_ms,
        request.is_some(),
    ));
    // Background shells do not count: a dev server never ends.
    let helpers = background.is_some_and(|b| b.agent > 0);
    let first_prompt = sanitize_first_prompt(body.first_prompt.as_deref());
    // The row's title is the same native-name hint as a status beat's: one
    // line, capped, scrubbed, dropped whole on a surviving token.
    let native_beat_title = sanitize_first_prompt(body.title.as_deref());
    let terminal_enabled = state.config.read().await.terminal.enabled();
    // A non-string `term` claim (a `Value`) extracts to `None` here, so it
    // is dropped like any other unverified claim — never a 400.
    let term_str = body.term.as_ref().and_then(serde_json::Value::as_str);
    let term = verified_term(
        &state.terminals.term_dir,
        terminal_enabled,
        term_str,
        body.pid,
    );
    // A resent beat takes no terminal, so its claim is not worth remembering.
    if terminal_enabled && term.is_none() && !resent {
        if let Some(raw) = term_str {
            let known = state.terminals.term_dir.pane_pid(raw);
            let refresh = crate::terminal::binding::is_valid_term_id(raw)
                && (known.is_none() || known != body.pid);
            tracing::debug!(
                session = %body.session_id,
                event = %body.event,
                term = %raw.chars().take(32).collect::<String>(),
                beat_pid = ?body.pid,
                dir_pid = ?known,
                refresh_queued = refresh,
                "term claim unverified at this beat"
            );
            // DISPBIND: remember the claim for seconds so the refresh below
            // can still bind it (a fresh child's single start beat).
            if let (Some(pid), "start" | "prompt" | "tool" | "turn_end" | "blocked" | "unblocked") =
                (body.pid, body.event.as_str())
            {
                state.live_registry.remember_claim(
                    &body.session_id,
                    raw,
                    pid,
                    body.event == "start",
                    now_unix,
                );
            }
            if refresh {
                maybe_refresh_term_dir(state.clone());
            }
        }
    }

    let row = crate::live_registry::LiveRow {
        session_id: body.session_id,
        harness: body.harness,
        holder,
        last_activity_unix: at_unix,
        lease_secs: body.lease_secs.unwrap_or(DEFAULT_LEASE_SECS).max(1),
        host: body.host,
        pid: body.pid,
        cwd: body.cwd,
        model: body.model,
        title: native_beat_title,
        last_line,
        blocked,
        detail_reason,
        blocked_tool,
        blocked_since_unix: None,
        touched_unix: now_unix,
        touches,
        tool_update,
        last_tool: None,
        background,
        background_known,
        term,
        term_bound_unix: None,
        claimed_since_unix: None,
        status: None,
        request,
        first_prompt,
        told: None,
        asks,
    };

    if resent {
        // How it stands, and nothing else: no turn ended now, so no message
        // goes out, no wait is over and no device is told.
        let session_id = row.session_id.clone();
        let outcome = state
            .live_registry
            .record_resent(row, now_unix, effect, term_str);
        let applied = outcome.is_some();
        let holds = state
            .live_registry
            .term_for_session(&session_id, now_unix)
            .filter(|_| applied);
        if let Some(term) = holds {
            crate::terminal::groups::follow(&state, &session_id, &term);
        }
        emit_resent(&state, outcome.as_ref());
        state.terminals.asks.wake();
        return Json(ResendBeatResponse {
            ok: true,
            session_id,
            applied,
        })
        .into_response();
    }

    if body.event == "start" {
        crate::session_links::began(
            &state,
            &row.session_id,
            &row.harness,
            row.cwd.as_deref(),
            body.came_from.as_ref(),
        );
    }

    // A turn that a person stopped failed nothing, and frees nobody's message.
    let stopped = row
        .asks
        .beat
        .as_ref()
        .is_some_and(|b| b.stopped == Some(true));
    let had_term_claim = term_str.is_some();
    let term_before = state
        .live_registry
        .term_for_session(&row.session_id, now_unix);
    let outcome = state.live_registry.record_beat_claimed(
        row,
        now_unix,
        effect,
        body.event == "start",
        term_str,
    );
    if outcome.late_end {
        // An older program of a session that another one goes on with: nothing
        // that belongs to the session ends with it.
        return beat_answer(&outcome);
    }
    if had_term_claim && outcome.row.term.is_none() && terminal_enabled {
        tracing::debug!(
            session = %outcome.row.session_id,
            "beat left the session without a bound terminal"
        );
    }

    if let Some(payload) = session_state_event(&state, &outcome) {
        state.bus.emit("session.state", payload);
    }

    // The session took a terminal it did not hold: the pages read the list
    // again, because a row names its session and a program title belongs to it.
    if let Some(term) = state
        .live_registry
        .term_for_session(&outcome.row.session_id, now_unix)
        .filter(|term| term_before.as_ref() != Some(term))
    {
        // It stands where its terminal does, or brings its own place.
        crate::terminal::groups::follow(&state, &outcome.row.session_id, &term);
        crate::terminal::events::emit_row_changed(&state, &term);
        // Its screen can be read from now on.
        state.terminals.asks.wake();
    }

    // Whose turn is over decides when a message marked "send when done" goes.
    // Only a session in a terminal can have one; its claim counts too, since
    // the terminal may be bound a moment after this beat.
    let ending = if had_term_claim || outcome.row.term.is_some() {
        state
            .terminals
            .when_done
            .beat(&outcome.row.session_id, &body.event, at_unix, helpers)
    } else {
        None
    };

    // How the turn ended, for the row of its terminal and for one that goes on
    // by itself after a failure.
    let bound = state
        .live_registry
        .term_for_session(&outcome.row.session_id, now_unix);
    if let Some(term) = bound {
        let failed = body.detail.as_ref().and_then(|d| d.failed.as_ref());
        let failed = failed.filter(|_| !stopped);
        let failed = failed.and_then(|f| crate::terminal::go_on::Failed::from_wire(f, now_unix));
        let sid = &outcome.row.session_id;
        // A clock that runs ahead must not make every later beat an old one.
        let at = at_unix.min(now_unix);
        let go_on = &state.terminals.go_on;
        // The session that was opened again after a restart of the machine still
        // stands where its turn failed.
        let returns =
            body.event == "start" && crate::terminal::restart::is_returning(&state, &term);
        if !returns && go_on.heard(&term, sid, &body.event, failed, at) {
            crate::terminal::events::emit_row_changed(&state, &term);
        }
        crate::terminal::restart::heard(&state, &term, &body.event, at);
    }

    // A new question takes one more key that is no text. A `prompt` beat says
    // nothing of the input line: in omp a wake or a claimed message sends one
    // too, over a half typed text.
    if body.event == "blocked" {
        if let Some(term) = state
            .live_registry
            .term_for_session(&outcome.row.session_id, now_unix)
        {
            state.terminals.operator_input.asked(&term);
        }
        state.terminals.asks.wake();
    }

    // kbt2 DISP23: a `prompt` or `turn_end` beat reaches the dispatch
    // delivery service, response-neutral and a no-op until the service has
    // been built. `on_beat` runs BEFORE `on_turn_end`, so the beat that
    // delivers a held message does not also mark it seen. The operator's own
    // marked messages come after dispatch: what it delivers now starts the
    // next turn, and the two never type into one terminal at the same time.
    let svc = matches!(body.event.as_str(), "prompt" | "turn_end")
        .then(|| state.dispatch_start.current())
        .flatten();
    if let Some(svc) = svc {
        let sid = outcome.row.session_id.clone();
        let turn_end = body.event == "turn_end";
        let state = state.clone();
        tokio::spawn(async move {
            svc.on_beat(&sid).await;
            if turn_end {
                let done = if stopped {
                    svc.on_turn_stopped(&sid).await
                } else {
                    svc.on_turn_end(&sid).await
                };
                let taken = done
                    .iter()
                    .any(|(_, o)| *o == crate::dispatch_delivery::SubmitOutcome::Delivered);
                if let Some(turn) = ending {
                    state.terminals.when_done.turn_over(&sid, turn, taken);
                }
            }
        });
    } else if let Some(turn) = ending {
        state
            .terminals
            .when_done
            .turn_over(&outcome.row.session_id, turn, false);
    }

    if body.event == "end" {
        if let Some(svc) = state.dispatch_start.current() {
            svc.forget_session(&outcome.row.session_id);
        }
    }

    // LIVEWORDS: a turn that is over writes nothing. The extension says so
    // itself; this covers one that could not.
    if matches!(body.event.as_str(), "turn_end" | "end") {
        state
            .terminals
            .words
            .forget_until(&outcome.row.session_id, at_unix);
    }
    let unsaved = &state.terminals.unsaved;
    match body.event.as_str() {
        "prompt" => unsaved.turn_began(&outcome.row.session_id, &outcome.row.harness, at_unix),
        "turn_end" => unsaved.turn_ended(&outcome.row.session_id, &outcome.row.harness, at_unix),
        "end" => unsaved.forget(&outcome.row.session_id),
        _ => {}
    }

    beat_answer(&outcome)
}

/// How the session stands after a beat.
fn beat_answer(outcome: &crate::live_registry::RecordOutcome) -> Response {
    Json(serde_json::json!({
        "ok": true,
        "session_id": outcome.row.session_id,
        "state": outcome.state,
        "holder": outcome.row.holder,
        "confidence": outcome.confidence,
    }))
    .into_response()
}

/// One row in `GET /api/sessions/live-status`'s response (design §5 "the
/// derived state" wire shape, reconciled to this route's actual field
/// names — see `kb_core::sessions::live::LiveSession`'s own doc comment for
/// why that pure/offline type doesn't try to match the wire verbatim
/// either). `kb`/`artifact_id` are populated ONLY for a Tier-0
/// capture-derived row (`source: "capture"`) — a registry-sourced row
/// (`source: "hook"`) carries neither: a beat arrives before any capture
/// exists to attribute it to, and the merge rule (design §6) is a registry
/// entry always WINS over a capture-derived row for the same `session_id`,
/// never an enrichment join between the two.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct LiveStatusRow {
    pub session_id: String,
    pub harness: String,
    pub holder: Holder,
    pub state: LiveState,
    pub source: StateSource,
    pub confidence: kb_core::sessions::live::Confidence,
    pub since_unix: i64,
    pub since_secs: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub title: Option<String>,
    pub resume: String,
    /// A3 — the id `resume` was built from (the tree root for a child,
    /// else the row's own id). Not serialised: a copy-paste command does
    /// not get its own id field; it exists so the non-loopback scrub can
    /// rebuild `resume` (without `--cwd`) against the same id.
    #[serde(skip)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub resume_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub last_line: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub kb: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub artifact_id: Option<String>,
    /// [`map_event`]'s holder mapping keeps `blocked` a flag on
    /// `Holder::Agent` rather than a new `LiveState` variant. It feeds the
    /// "Needs you" lane: at least one question of this session is open now
    /// (`crate::live_asks`). The fields below tell of the one that is shown.
    /// Never on a session that is presumed ended, nor on a Tier-0 row.
    pub blocked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub detail_reason: Option<String>,
    /// The tool the pending permission prompt names, when the hook parsed
    /// one (a validated `[A-Za-z0-9_.:-]` token). Blocked rows only.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub blocked_tool: Option<String>,
    /// Unix seconds of the beat that raised the shown question; it stays for
    /// the life of that question. Blocked rows only.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub blocked_since_unix: Option<i64>,
    /// `true` when kb cannot see whether that question still waits. Blocked
    /// rows only.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub asks_unsure: Option<bool>,
    /// How many more questions of this session are open. Blocked rows only.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub asks_more: Option<u32>,
    /// `true` when a person stopped the last turn and nothing began since.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub stopped: Option<bool>,
    /// The most recent tool this session STARTED that kb heard about (a
    /// name-only label, never arguments). Started is not running. Quiet
    /// agent-held hook rows only (OL IDEA4).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub last_tool: Option<String>,
    /// Unix seconds that tool was started. Present exactly when `last_tool` is.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub last_tool_at: Option<i64>,
    /// AH7: background work the harness reported still in flight at the turn
    /// end, counts only. Present on a `waiting` hook row only.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub background: Option<BackgroundCounts>,
    /// T13: the kb-term terminal bound to this session (an opaque id, `^[a-z0-9]{1,32}$`).
    /// Present only on the BOUND row (`LiveRegistry::session_for_term`) of a hook row, and only
    /// while `[terminal] enabled`. It names no path and no host; it grants nothing — attaching
    /// still needs the SPA-only gate (Origin + intent header + single-use ticket).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub term: Option<String>,
    /// Where the session runs, seen from kb's own terminals: `terminal` is the
    /// bound row, `inside` says it runs in one of them but is not its program
    /// (a helper), `outside` says it runs in none. For Claude and omp the
    /// runner says which program holds the session now, so it is there for as
    /// long as the session runs, however silent, and on a capture row too.
    /// Without that answer it is what the beats said, while they are not hours
    /// old. Absent = it does not run, or nobody knows where. Display only. It
    /// names no program, no terminal and no path, so it passes the non-loopback
    /// scrub.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub place: Option<RunPlace>,
    /// STATREG: the typed status a `status` beat merged into this hook row
    /// (model, context %, cost, permission mode, branch). Separate from the
    /// top-level `model` (the lifecycle beats' own field). Display only;
    /// re-validated by the non-loopback scrub floor.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub status: Option<LiveStatusInfo>,
    /// GLANCE1: the pending request of a blocked hook row (kind, tool, one-line
    /// summary, question, up to four options). Memory-only, display only,
    /// scrubbed at intake and re-scrubbed off loopback. Blocked hook rows only.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub request: Option<BlockedRequest>,
    /// The last line this session told the operator (`kb tell`) and when.
    /// Memory-only, display only, gone with the session, re-checked off
    /// loopback. Hook rows only.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub told: Option<ToldLine>,
    /// GLANCE1: the row's one display name from the daemon's ladder (native
    /// beat title, then kb title, then first prompt, then `<project> · <id8>`).
    /// Always present from the daemon; optional in the type so older fixtures
    /// compile.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub name: Option<String>,
    /// GLANCE1: which rung produced `name`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub name_source: Option<NameSource>,
    /// GLANCE1: the ladder's remaining candidates, best first, ending in the
    /// fallback. Not serialised: it exists so the non-loopback scrub can fall
    /// to the next rung when a name fails its re-scrub.
    #[serde(skip)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub name_rungs: Vec<(NameSource, String)>,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct LiveStatusResponse {
    pub sessions: Vec<LiveStatusRow>,
    // What kb cannot know yet after its start: a count of the rows that ask is
    // only complete without it.
    pub after_start: AfterStart,
}

/// Query for `GET /api/sessions/live-status`.
#[derive(Debug, Default, Deserialize)]
pub struct LiveStatusQuery {
    /// csv over the six-state wire vocabulary.
    pub state: Option<String>,
    /// csv over `kb_core::sessions::HARNESSES`.
    pub harness: Option<String>,
    /// Exact match (case-insensitive): the row's `project`, the project's id
    /// in `/api/sessions/projects`, or the name of the folder it runs in.
    pub project: Option<String>,
    /// Caps EACH lane independently — see [`order_and_cap_live_status_rows`].
    pub limit: Option<usize>,
    /// `1|true|on` — only rows blocked on the operator (and still inside
    /// the presumed-ended horizon). Skips the Tier-0 fan-out entirely: a
    /// capture-derived row can never be blocked, so this read is in-memory.
    pub blocked: Option<String>,
}

/// Whether the Tier-0 (capture-derived) fan-out is worth running for `q`.
fn tier0_wanted(q: &LiveStatusQuery) -> bool {
    !wants_raw_flag(&q.blocked)
}

/// `?blocked=1` keeps a row only while its claim is live: blocked AND not
/// yet `presumed_ended` (eight hours of silence ends the claim).
pub(crate) fn blocked_claim_live(blocked: bool, state: LiveState) -> bool {
    blocked && state != LiveState::PresumedEnded
}

/// csv over the six-state wire vocabulary. Unknown tokens are DROPPED
/// (never a 400) — this filter's own rule, UNCHANGED by the OK1 amendment
/// to [`parse_harness_csv`] (harness now 400s on an unknown EXPLICIT
/// token; this state filter was not in scope for that hardening and keeps
/// its original forward-compat-lenient behaviour).
fn parse_live_state_csv(raw: &str) -> Vec<LiveState> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter_map(|s| match s {
            "working" => Some(LiveState::Working),
            "stalled" => Some(LiveState::Stalled),
            "waiting" => Some(LiveState::Waiting),
            "cold" => Some(LiveState::Cold),
            "finished" => Some(LiveState::Finished),
            "presumed_ended" => Some(LiveState::PresumedEnded),
            _ => None,
        })
        .collect()
}

/// Design §7/§8's per-lane ordering, applied server-side so `GET
/// /api/sessions/live-status`'s response is already correctly ordered
/// (and, when `limit` is `Some`, already correctly capped) without every
/// consumer re-implementing the three-way split: working+stalled sort
/// most-recently-active-first, waiting sorts longest-wait-first, and
/// cold+finished+presumed_ended sort newest-first — concatenated in that
/// lane order so a flat consumer sees a sensible default too. `limit`, when
/// present, caps EACH lane independently (mirrors `kb sessions status
/// --local`'s `group_lanes`, design §8 — a small `--limit` still shows a
/// balanced snapshot rather than letting a busy IN PROGRESS lane crowd
/// WAITING out entirely).
fn order_and_cap_live_status_rows(
    rows: Vec<LiveStatusRow>,
    limit: Option<usize>,
) -> Vec<LiveStatusRow> {
    let mut in_progress: Vec<LiveStatusRow> = Vec::new();
    let mut waiting: Vec<LiveStatusRow> = Vec::new();
    let mut finished: Vec<LiveStatusRow> = Vec::new();
    for r in rows {
        match r.state {
            LiveState::Working | LiveState::Stalled => in_progress.push(r),
            LiveState::Waiting => waiting.push(r),
            LiveState::Cold | LiveState::Finished | LiveState::PresumedEnded => finished.push(r),
        }
    }
    in_progress.sort_by_key(|r| r.since_secs);
    waiting.sort_by_key(|r| std::cmp::Reverse(r.since_secs));
    finished.sort_by_key(|r| r.since_secs);
    if let Some(n) = limit {
        in_progress.truncate(n);
        waiting.truncate(n);
        finished.truncate(n);
    }
    in_progress
        .into_iter()
        .chain(waiting)
        .chain(finished)
        .collect()
}

/// LSC-2's "forced scrub" for a non-loopback caller (design §6's posture
/// note — this route is `auth_bearer`, NOT loopback-only, unlike
/// `presence`/`live` above; this is the redaction floor that makes that
/// safe): `cwd` collapses to its basename (a full path discloses
/// filesystem structure — exactly why `presence` is loopback-only HARD
/// today) and the free-text `last_line` and `detail_reason` go through the
/// same line scrub as at intake, which also re-caps them (a capture row's
/// `last_line` never passed intake). On loopback the row rides as stored —
/// see the caller.
pub(crate) fn redact_for_non_loopback(row: &mut LiveStatusRow) {
    // AH3 — the resume string must not re-leak what this floor removes: a grok
    // command carries `--cwd <full path>`, so a non-loopback reader gets it rebuilt
    // without one (invariant #11 LSC forced-scrub floor).
    // A3 — rebuild against the id the command was built from (the root),
    // never the row's own id.
    row.resume = resume_command(
        &row.harness,
        row.resume_id.as_deref().unwrap_or(&row.session_id),
        None,
    );
    if let Some(cwd) = row.cwd.take() {
        let base = std::path::Path::new(&cwd)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or(cwd);
        row.cwd = Some(base);
    }
    row.last_line = row.last_line.take().and_then(|s| {
        kb_core::sessions::live::scrub_line_opt(&s, kb_core::sessions::OUTCOME_WIRE_MAX_CHARS)
    });
    row.detail_reason = row
        .detail_reason
        .take()
        .and_then(|s| kb_core::sessions::live::scrub_line_opt(&s, BLOCKED_REASON_MAX_CHARS));
    // OL IDEA4 — defence in depth: the label grammar was applied at intake,
    // but a tool name that fails it must never leave this floor.
    if row.last_tool.as_deref().is_some_and(|t| !is_tool_label(t)) {
        row.last_tool = None;
        row.last_tool_at = None;
    }
    // AH7 — same posture: counts are validated at intake, but an out-of-range
    // or all-zero value must never leave this floor.
    if row.background.is_some_and(|b| {
        b.total() == 0
            || [b.agent, b.shell, b.other]
                .iter()
                .any(|&n| n > BACKGROUND_COUNT_MAX)
    }) {
        row.background = None;
    }
    // T13 — the opaque id survives the scrub (it names no path/host), but a
    // malformed one must never leave this floor either.
    if row
        .term
        .as_deref()
        .is_some_and(|t| !crate::terminal::binding::is_valid_term_id(t))
    {
        row.term = None;
    }
    // STATREG — re-run the status validators; an emptied status is dropped.
    row.status = row.status.take().and_then(|s| s.sanitized());
    // GLANCE1 — the pending request is re-validated, re-capped and RE-SCRUBBED
    // (every string); a surviving token pattern drops the whole request.
    row.request = row.request.take().and_then(|r| r.sanitized());
    row.told = row.told.take().and_then(|t| t.sanitized());
    // GLANCE1 — the raw `title` rides the same floor as `name`: a hook row's
    // native title is re-scrubbed and dropped whole when a token survives.
    if row.source == StateSource::Hook {
        row.title = row.title.take().and_then(|t| {
            kb_core::sessions::live::scrub_line_opt(
                &t,
                kb_core::sessions::live::LIVE_NAME_MAX_CHARS,
            )
        });
    }
    // GLANCE1 — the name falls to the next ladder rung when its re-scrub
    // finds a token; the fallback rung always survives.
    let candidates = if row.name_rungs.is_empty() {
        match (row.name.take(), row.name_source) {
            (Some(n), src) => vec![(src.unwrap_or(NameSource::Derived), n)],
            (None, _) => Vec::new(),
        }
    } else {
        std::mem::take(&mut row.name_rungs)
    };
    row.name_rungs = Vec::new();
    if row.name.is_some() || !candidates.is_empty() || row.name_source.is_some() {
        let picked = candidates.into_iter().find_map(|(src, n)| {
            kb_core::sessions::live::scrub_line_opt(
                &n,
                kb_core::sessions::live::LIVE_NAME_MAX_CHARS,
            )
            .map(|n| (src, n))
        });
        let (src, n) = picked.unwrap_or_else(|| {
            (
                NameSource::Fallback,
                fallback_name(row.project.as_deref(), &row.session_id),
            )
        });
        row.name = Some(n);
        row.name_source = Some(src);
    }
}
/// One `sessions_get_many` hit reduced to the name-ladder inputs:
/// `(session_id, kb title, first user prompt)`.
type NameLookup = (String, Option<String>, Option<String>);

/// GLANCE1 — fold the per-kb lookups (submission order) into one map. Merged
/// PER FIELD: the first kb with a title supplies it and the first kb with a
/// first prompt supplies that, so a kb that knows the session but has neither
/// never hides a usable rung held by a later kb.
fn merge_name_lookups(
    per_kb: Vec<Vec<NameLookup>>,
) -> HashMap<String, (Option<String>, Option<String>)> {
    let mut known: HashMap<String, (Option<String>, Option<String>)> = HashMap::new();
    for (sid, title, prompt) in per_kb.into_iter().flatten() {
        let e = known.entry(sid).or_insert((None, None));
        if e.0.is_none() {
            e.0 = title;
        }
        if e.1.is_none() {
            e.1 = prompt;
        }
    }
    known
}

/// GLANCE1 — pure half of the hook-row name pass: native title (the row's
/// carried beat title), then the kb title, then the beat `first_prompt` (else
/// the capture's first user prompt), then the fallback. Sets `name`,
/// `name_source` and the retained `name_rungs` on every hook row.
fn apply_hook_names(
    rows: &mut [LiveStatusRow],
    known: &HashMap<String, (Option<String>, Option<String>)>,
    beat_first: &HashMap<String, String>,
) {
    for r in rows.iter_mut() {
        if r.source != StateSource::Hook {
            continue;
        }
        let (kb_title, kb_prompt) = match known.get(&r.session_id) {
            Some((t, p)) => (t.as_deref(), p.as_deref()),
            None => (None, None),
        };
        let first = beat_first
            .get(&r.session_id)
            .map(String::as_str)
            .or(kb_prompt);
        let rungs = live_name_rungs(
            r.title.as_deref(),
            kb_title,
            first,
            r.project.as_deref(),
            &r.session_id,
        );
        r.name = rungs.first().map(|(_, n)| n.clone());
        r.name_source = rungs.first().map(|(s, _)| *s);
        r.name_rungs = rungs;
    }
}

/// A name a person gave is the first rung of every row, over what the program
/// calls the session.
fn apply_given_names(rows: &mut [LiveStatusRow], names: &GivenNames) {
    for r in rows.iter_mut() {
        if names.put_first(&r.session_id, &mut r.name_rungs) {
            r.name = r.name_rungs.first().map(|(_, n)| n.clone());
            r.name_source = Some(NameSource::Operator);
        }
    }
}

/// A3 — point every registry (hook) row at its `sessions_root_of` target
/// (its tree root, its segment head, else itself). A row with no lookup
/// result keeps the resume it was built with (drop-on-error). Pure half
/// of the live-status registry-root resolution (unit-pinned).
fn apply_registry_roots(rows: &mut [LiveStatusRow], roots: &HashMap<String, String>) {
    for r in rows.iter_mut() {
        if r.source != StateSource::Hook {
            continue;
        }
        if let Some(root) = roots.get(&r.session_id) {
            r.resume_id = Some(root.clone());
            r.resume = resume_command(&r.harness, root, r.cwd.as_deref());
        }
    }
}

/// V0045/seg1 — the Tier-0 rebuild's grouping step. A segmented session is
/// ONE live session however many parts it has captured: group the newest
/// captures by `COALESCE(segment_of, session_id)`, keep the part with the
/// latest activity (`max(ended_at, started_at)`; ties go to the higher part
/// index, then the lower artifact id), and report it under the logical (raw)
/// id — the id the harness's own hook beats under and `resume` needs. An
/// unsegmented row is its own group, so with no parts anywhere this is the
/// identity function (order preserved: groups keep first-seen order).
pub(crate) fn group_tier0_rows(
    rows: Vec<kb_core::storage::sqlite::SessionRow>,
) -> Vec<kb_core::storage::sqlite::SessionRow> {
    let activity = |r: &kb_core::storage::sqlite::SessionRow| r.ended_at.max(r.started_at);
    let idx = |r: &kb_core::storage::sqlite::SessionRow| r.segment_idx.unwrap_or(1);
    let mut order: Vec<String> = Vec::new();
    let mut best: HashMap<String, kb_core::storage::sqlite::SessionRow> = HashMap::new();
    for row in rows {
        let key = row
            .segment_of
            .clone()
            .unwrap_or_else(|| row.session_id.clone());
        match best.get(&key) {
            None => {
                order.push(key.clone());
                best.insert(key, row);
            }
            Some(cur) => {
                let better = (
                    activity(&row),
                    idx(&row),
                    std::cmp::Reverse(&row.artifact_id),
                ) > (activity(cur), idx(cur), std::cmp::Reverse(&cur.artifact_id));
                if better {
                    best.insert(key, row);
                }
            }
        }
    }
    order
        .into_iter()
        .filter_map(|k| {
            best.remove(&k).map(|mut r| {
                if r.segment_of.is_some() {
                    r.session_id = k;
                    r.segment_of = None;
                    r.segment_idx = None;
                }
                r
            })
        })
        .collect()
}

/// The instant Tier-0 reads activity after. `sessions_active_since` excludes
/// its bound, and a session active exactly [`ACTIVE_WINDOW_SECS`] ago is
/// still recent, hence the extra second.
///
/// [`ACTIVE_WINDOW_SECS`]: kb_core::sessions::ACTIVE_WINDOW_SECS
fn tier0_since(now_unix: i64) -> i64 {
    now_unix - kb_core::sessions::ACTIVE_WINDOW_SECS - 1
}

/// The Tier-0 rows out of a `sessions_active_since` read: put back in the
/// session list's order (newest start first), which decides both the order of
/// rows that tie in their lane and the group order, then grouped per logical
/// session. The part a group keeps is its most recently active one, which the
/// window read always includes.
fn tier0_rows(
    mut rows: Vec<kb_core::storage::sqlite::SessionRow>,
) -> Vec<kb_core::storage::sqlite::SessionRow> {
    rows.sort_by(|a, b| {
        b.started_at
            .cmp(&a.started_at)
            .then_with(|| a.artifact_id.cmp(&b.artifact_id))
    });
    group_tier0_rows(rows)
}

/// `list` with the captures of the sessions in `held` that it does not have.
/// Whole sessions: of a long one all its parts, so that [`tier0_rows`] keeps the
/// one saved last.
async fn with_held(
    ctx: &crate::state::KbContext,
    mut list: Vec<kb_core::storage::sqlite::SessionRow>,
    held: &[String],
) -> Vec<kb_core::storage::sqlite::SessionRow> {
    let mut ids: Vec<String> = Vec::new();
    for sid in held {
        let have = |r: &kb_core::storage::sqlite::SessionRow| {
            r.segment_of.as_ref().unwrap_or(&r.session_id) == sid
        };
        if list.iter().any(have) {
            continue;
        }
        match ctx.storage.sessions_chain(sid.clone()).await {
            Ok(parts) => ids.extend(parts.into_iter().map(|p| p.session_id)),
            Err(e) => tracing::warn!(error = %e, "sessions_chain failed in live_status"),
        }
    }
    if !ids.is_empty() {
        match ctx.storage.sessions_get_many(ids).await {
            Ok(rows) => list.extend(rows),
            Err(e) => tracing::warn!(error = %e, "sessions_get_many failed in live_status"),
        }
    }
    list
}

/// By session, the newest part of its capture: of those in `held`, and with
/// `since` of all that were active since then.
pub(crate) async fn captures(
    state: &KbHandles,
    since: Option<i64>,
    held: &[String],
) -> HashMap<String, kb_core::storage::sqlite::SessionRow> {
    if since.is_none() && held.is_empty() {
        return HashMap::new();
    }
    let mut futs: Vec<super::CorpusFut<'_, Vec<kb_core::storage::sqlite::SessionRow>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            let mut list = Vec::new();
            if let Some(since) = since {
                match ctx
                    .storage
                    .sessions_active_since(since, TIER0_SCAN_LIMIT)
                    .await
                {
                    Ok(rows) => list = rows,
                    Err(e) => {
                        tracing::warn!(kb = %kb_name, error = %e, "sessions_active_since failed")
                    }
                }
            }
            tier0_rows(with_held(ctx, list, held).await)
        }));
    }
    let mut out = HashMap::new();
    for row in super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
    {
        let sid = row
            .segment_of
            .clone()
            .unwrap_or_else(|| row.session_id.clone());
        out.entry(sid).or_insert(row);
    }
    out
}

/// `GET /api/sessions/live-status?state=&harness=&project=&limit=` —
/// LSC-2's merged cockpit read (design §6 "Routes"): every registry entry
/// (`source: "hook"`, `confidence: "observed"`) PLUS a Tier-0 degraded
/// layer built from landed captures that have NO registry entry
/// (`source: "capture"`, `confidence: "presumed"`) — so a freshly-restarted
/// daemon is honest rather than empty (design §6). Merge key is
/// `session_id`; a registry entry always wins (a Tier-0 row for a known
/// `session_id` is dropped, never merged/enriched).
///
/// **`auth_bearer`, NOT loopback-only** — the one deliberate departure from
/// `presence`/`live` above (design §6's posture note): this lane serves
/// METADATA ("session X, harness claude, human has held the ball for 49
/// minutes"), not raw transcript bytes, and kb already serves
/// `last_assistant_text` on ordinary authenticated routes. A non-loopback
/// caller gets the SAME rows through [`redact_for_non_loopback`]'s forced
/// scrub floor (design §6's "token + forced scrub" graduation, taken here
/// for the state lane only) rather than a 403 — `ConnectInfo` is read as an
/// axum extractor (the established house pattern for a route HANDLER, not
/// generic `Request`-taking middleware — see `presence` above; invariant
/// #3's "read from extensions" rule targets the latter).
pub async fn live_status(
    State(state): State<Arc<KbHandles>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(q): Query<LiveStatusQuery>,
) -> Response {
    let loopback = crate::middleware::is_loopback_origin(
        Some(peer.ip()),
        &headers,
        &state.origin.trusted_proxies.load(),
    );
    let wanted_states: Vec<LiveState> = q
        .state
        .as_deref()
        .map(parse_live_state_csv)
        .unwrap_or_default();
    let wanted_harness: Vec<String> = match q.harness.as_deref().map(parse_harness_csv) {
        Some(Ok(h)) => h,
        Some(Err(resp)) => return resp,
        None => Vec::new(),
    };
    let after_start = crate::terminal::after_start::view(&state).await;
    let rows = live_rows(
        &state,
        &LiveRowsOpts {
            states: wanted_states,
            harnesses: wanted_harness,
            project: q.project.clone(),
            blocked: wants_raw_flag(&q.blocked),
            tier0: tier0_wanted(&q),
            holders: true,
        },
    )
    .await;

    let mut rows = order_and_cap_live_status_rows(rows, q.limit);
    if !loopback {
        for r in rows.iter_mut() {
            redact_for_non_loopback(r);
        }
    }

    let mut resp = Json(LiveStatusResponse {
        sessions: rows,
        after_start,
    })
    .into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

/// What [`live_rows`] keeps. The default keeps everything and builds the
/// Tier-0 (capture-derived) layer.
#[derive(Debug, Clone)]
pub(crate) struct LiveRowsOpts {
    /// Keep only these states (empty = every state).
    pub states: Vec<LiveState>,
    /// Keep only these harnesses (empty = every harness).
    pub harnesses: Vec<String>,
    /// Keep only rows of this project, see [`LiveStatusQuery::project`].
    pub project: Option<String>,
    /// Only rows blocked on the operator, claim still live. A capture-derived
    /// row can never be blocked.
    pub blocked: bool,
    /// Build the Tier-0 layer (landed captures with no registry entry).
    pub tier0: bool,
    /// Ask the runner where the sessions run. Without it the place is what
    /// their beats said last.
    pub holders: bool,
}

impl Default for LiveRowsOpts {
    fn default() -> Self {
        Self {
            states: Vec::new(),
            harnesses: Vec::new(),
            project: None,
            blocked: false,
            tier0: true,
            holders: false,
        }
    }
}

/// The rows of `GET /api/sessions/live-status` BEFORE ordering, capping and
/// the non-loopback scrub: registry rows plus the Tier-0 layer, through the
/// root and name passes, filtered by `opts`. The handler and the guest tier
/// both call this; neither builds a row of its own. The rows are unredacted
/// (the full `cwd` included): a caller that is not loopback MUST run
/// [`redact_for_non_loopback`] on every row it keeps.
pub(crate) async fn live_rows(state: &Arc<KbHandles>, opts: &LiveRowsOpts) -> Vec<LiveStatusRow> {
    // Asked before the snapshot, so that no beat is older than the rows say.
    let look = if opts.holders {
        crate::terminal::holders::recent(state).await
    } else {
        None
    };
    let look = look.as_deref();
    let now_unix = chrono::Utc::now().timestamp();
    let runner_hosts = state.live_registry.terminal_hosts();

    // T13 — the terminal winners map, built ONCE from the snapshot.
    let terminal_enabled = state.config.read().await.terminal.enabled();
    let snap = state.live_registry.snapshot(now_unix);
    // A turn gone quiet may be a dead harness: have the runner asked, without
    // waiting for it. An end reaches the page as `session.state`.
    if terminal_enabled
        && snap.iter().any(|(r, live_state, _)| {
            crate::live_registry::quiet_turn_in_terminal(r, *live_state, now_unix)
        })
    {
        crate::terminal::dir_refresh::recheck_term_dir(state, now_unix);
    }
    let term_winners: std::collections::HashMap<String, String> = {
        use std::collections::HashMap;
        let mut best: HashMap<String, (i64, String)> = HashMap::new();
        for (r, live_state, _) in &snap {
            let Some(term) = &r.term else { continue };
            let Some(bound) = r.term_bound_unix else {
                continue;
            };
            if matches!(live_state, LiveState::Finished | LiveState::PresumedEnded) {
                continue;
            }
            match best.get(term) {
                None => {
                    best.insert(term.clone(), (bound, r.session_id.clone()));
                }
                Some((b, sid)) => {
                    if bound > *b || (bound == *b && r.session_id < *sid) {
                        best.insert(term.clone(), (bound, r.session_id.clone()));
                    }
                }
            }
        }
        best.into_iter().map(|(t, (_, sid))| (t, sid)).collect()
    };
    // Tier 1: every registry row, fresh-derived against now_unix.
    let known_ids = state.live_registry.known_session_ids();
    // GLANCE1 — the beat `first_prompt` hints, by session id (a name-ladder
    // rung; read nowhere else).
    let beat_first_prompts: HashMap<String, String> = snap
        .iter()
        .filter_map(|(r, _, _)| r.first_prompt.clone().map(|p| (r.session_id.clone(), p)))
        .collect();
    let rule = &project_rule(state).await;
    // `was` is what the row was called before working copies counted to their
    // repository: a filter that was saved then goes on working.
    let wanted = |facts: ProjectFacts<'_>, shown: Option<&str>, was: Option<&str>| {
        let Some(asked) = opts.project.as_deref() else {
            return true;
        };
        let of = rule.project_of(facts);
        let names = [shown, was, of.as_ref().map(|p| p.id.as_str())];
        let mut names = names.into_iter().flatten();
        names.any(|name| name.eq_ignore_ascii_case(asked))
    };
    let wanted = &wanted;
    let mut rows: Vec<LiveStatusRow> = snap
        .into_iter()
        .filter_map(|(mut r, live_state, confidence)| {
            // A row that runs knows its directory only.
            let folder = derive_project(r.cwd.as_deref());
            let places = &state.terminals.places;
            let of = r.cwd.as_deref().map(|cwd| places.project_of(rule, cwd));
            let of = of.unwrap_or_default();
            let project = of.id.or_else(|| folder.clone());
            let facts = ProjectFacts {
                cwd: r.cwd.as_deref(),
                slug: of.slug.as_deref(),
                ..Default::default()
            };
            if !wanted(facts, project.as_deref(), folder.as_deref()) {
                return None;
            }
            let since_secs = (now_unix - r.last_activity_unix).max(0);
            let evidence = r
                .last_tool
                .as_ref()
                .filter(|_| tool_evidence_visible(live_state, since_secs));
            let (last_tool, last_tool_at) = match evidence {
                Some(t) => (Some(t.name.clone()), Some(t.at_unix)),
                None => (None, None),
            };
            let bound = r
                .term
                .as_ref()
                .is_some_and(|t| term_winners.get(t) == Some(&r.session_id))
                || crate::terminal::holders::keeps_terminal(state, &r, look);
            let place = crate::terminal::holders::place_of(
                &r,
                bound,
                live_state,
                now_unix,
                look,
                &runner_hosts,
            )
            .filter(|_| terminal_enabled);
            let term = r.term.take().filter(|_| bound && terminal_enabled);
            Some(LiveStatusRow {
                resume: resume_command(&r.harness, &r.session_id, r.cwd.as_deref()),
                // A3 — resolved to the tree root (or left `None`) by the
                // batched `sessions_root_of` step before this returns.
                resume_id: None,
                session_id: r.session_id,
                harness: r.harness,
                holder: r.holder,
                state: live_state,
                source: StateSource::Hook,
                confidence,
                since_unix: r.last_activity_unix,
                since_secs,
                project,
                cwd: r.cwd,
                model: r.model,
                title: r.title,
                last_line: r.last_line,
                kb: None,
                artifact_id: None,
                blocked: r.blocked,
                detail_reason: r.detail_reason,
                blocked_tool: r.blocked_tool,
                blocked_since_unix: r.blocked_since_unix,
                asks_unsure: (r.blocked && r.asks.unsure()).then_some(true),
                asks_more: u32::try_from(r.asks.more())
                    .ok()
                    .filter(|n| r.blocked && *n > 0),
                stopped: r.asks.stopped().then_some(true),
                last_tool,
                last_tool_at,
                background: r.background.filter(|_| background_visible(live_state)),
                term,
                place,
                status: r.status,
                request: r.request.filter(|_| r.blocked),
                told: r.told,
                // GLANCE1 — filled by the name pass below, once the kb-title
                // lookup has run (one batched call for every hook row).
                name: None,
                name_source: None,
                name_rungs: Vec::new(),
            })
        })
        .collect();

    // Tier 0: recent captures with NO registry entry. Fanned out over
    // `session_kbs`, like the root and the name lookups below: all three read
    // only the `sessions` table. Via buffered_join (invariant #28, never a
    // serial await loop); each per-kb `sessions_active_since` call is already newest-
    // capture-scoped (invariant #11) and reads only sessions inside the
    // window, however many the corpus holds.
    let known_ids = &known_ids;
    // A session that a program holds has a row however long ago it was saved.
    let held: Vec<String> = look
        .map(|l| l.held_ids())
        .unwrap_or_default()
        .into_iter()
        .filter(|sid| !known_ids.contains(sid))
        .collect();
    let held = &held;
    let mut tier0_futs: Vec<super::CorpusFut<'_, Vec<LiveStatusRow>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs().into_iter().filter(|_| opts.tier0) {
        tier0_futs.push(Box::pin(async move {
            let list = match ctx
                .storage
                .sessions_active_since(tier0_since(now_unix), TIER0_SCAN_LIMIT)
                .await
            {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!(kb = %kb_name, error = %e, "sessions_active_since failed in live_status Tier-0 scan");
                    return Vec::new();
                }
            };
            let list = with_held(ctx, list, held).await;
            tier0_rows(list)
                .into_iter()
                .filter(|row| !known_ids.contains(&row.session_id))
                .filter_map(|row| {
                    let was = row.project_key.clone();
                    let was = was.or_else(|| derive_project(row.cwd.as_deref()));
                    let facts = row.project_facts();
                    let slug = rule.slug_of(facts).map(str::to_string);
                    let project = slug.or_else(|| was.clone());
                    if !wanted(facts, project.as_deref(), was.as_deref()) {
                        return None;
                    }
                    let policy = LivePolicy::default();
                    let last_activity = row.ended_at.max(row.started_at);
                    // A landed capture is, by default, a Stop-triggered
                    // digest write: the human just regained control
                    // (invariant #11's multi-capture rule: every Stop fires
                    // a capture). With an opted-in `KB_CAPTURE_LIVE=1` a
                    // capture can also land MID-turn (PostToolUse /
                    // PreCompact), so Human is a presumption here, which is
                    // exactly why this row carries `confidence: "presumed"`.
                    // It is the "holder/state derived from the capture's
                    // age" the design calls for (§6): Human, aged by
                    // `derive_state`'s ordinary waiting/cold threshold.
                    let (live_state, confidence) = derive_state(
                        Holder::Human,
                        last_activity,
                        now_unix,
                        StateSource::Capture,
                        &policy,
                    );
                    let last_line = row.last_assistant_text.as_deref().map(|t| {
                        kb_core::sessions::truncate_chars_ellipsis(
                            t,
                            kb_core::sessions::OUTCOME_WIRE_MAX_CHARS,
                        )
                    });
                    // A3 — a capture row resumes its root, not its own id.
                    let resume_id = row.root_session_id.clone();
                    let resume = resume_command(
                        &row.harness,
                        resume_id.as_deref().unwrap_or(&row.session_id),
                        row.cwd.as_deref(),
                    );
                    // GLANCE1 — a capture row names itself from its own kb
                    // title and first prompt (both `derived`), else the
                    // fallback; it has no native title.
                    let name_rungs = tier0_name_rungs(
                        row.title.as_deref(),
                        row.first_user_prompt.as_deref(),
                        project.as_deref(),
                        &row.session_id,
                    );
                    let place = look.and_then(|l| l.place(&row.harness, &row.session_id));
                    Some(LiveStatusRow {
                        resume,
                        resume_id,
                        session_id: row.session_id,
                        harness: row.harness,
                        holder: Holder::Human,
                        state: live_state,
                        source: StateSource::Capture,
                        confidence,
                        since_unix: last_activity,
                        since_secs: (now_unix - last_activity).max(0),
                        project,
                        cwd: row.cwd,
                        model: row.model,
                        title: row.title,
                        last_line,
                        kb: Some(kb_name.to_string()),
                        artifact_id: Some(row.artifact_id),
                        blocked: false,
                        detail_reason: None,
                        blocked_tool: None,
                        blocked_since_unix: None,
                        asks_unsure: None,
                        asks_more: None,
                        stopped: None,
                        // A capture is not live evidence.
                        last_tool: None,
                        last_tool_at: None,
                        background: None,
                        term: None,
                        place,
                        status: None,
                        request: None,
                        told: None,
                        name: name_rungs.first().map(|(_, n)| n.clone()),
                        name_source: name_rungs.first().map(|(s, _)| *s),
                        name_rungs,
                    })
                })
                .collect()
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let tier0: Vec<LiveStatusRow> = super::buffered_join(tier0_futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
        .collect();
    rows.extend(tier0);
    // A3 — registry (hook) rows have no capture row at hand: resolve their
    // resume target to the tree root through ONE batched
    // `sessions_root_of` across all kbs (drop-on-error → own id).
    {
        let hook_ids: Vec<String> = rows
            .iter()
            .filter(|r| r.source == StateSource::Hook)
            .map(|r| r.session_id.clone())
            .collect();
        if !hook_ids.is_empty() {
            let hook_ids_ref = &hook_ids;
            let mut futs: Vec<super::CorpusFut<'_, Vec<(String, String)>>> = Vec::new();
            for (kb_name, ctx) in state.session_kbs() {
                futs.push(Box::pin(async move {
                    ctx.storage
                        .sessions_root_of(hook_ids_ref.clone())
                        .await
                        .unwrap_or_else(|e| {
                            tracing::warn!(
                                kb = %kb_name,
                                error = %e,
                                "sessions_root_of failed in live_status"
                            );
                            Vec::new()
                        })
                }));
            }
            let mut roots: HashMap<String, String> = HashMap::new();
            for per_kb in super::buffered_join(futs, state.fanout_cap).await {
                for (sid, root) in per_kb {
                    roots.entry(sid).or_insert(root);
                }
            }
            apply_registry_roots(&mut rows, &roots);
        }
    }
    // GLANCE1 — the name ladder for hook rows: ONE batched `sessions_get_many`
    // across all kbs (drop-on-error), then the one ladder. The first kb that
    // knows a session wins, as for the root lookup above.
    {
        let hook_ids: Vec<String> = rows
            .iter()
            .filter(|r| r.source == StateSource::Hook)
            .map(|r| r.session_id.clone())
            .collect();
        if !hook_ids.is_empty() {
            let hook_ids_ref = &hook_ids;
            let mut futs: Vec<super::CorpusFut<'_, Vec<NameLookup>>> = Vec::new();
            for (kb_name, ctx) in state.session_kbs() {
                futs.push(Box::pin(async move {
                    match ctx.storage.sessions_get_many(hook_ids_ref.clone()).await {
                        Ok(found) => found
                            .into_iter()
                            .map(|r| (r.session_id, r.title, r.first_user_prompt))
                            .collect::<Vec<NameLookup>>(),
                        Err(e) => {
                            tracing::warn!(
                                kb = %kb_name,
                                error = %e,
                                "sessions_get_many failed in live_status name pass"
                            );
                            Vec::new()
                        }
                    }
                }));
            }
            let known = merge_name_lookups(super::buffered_join(futs, state.fanout_cap).await);
            apply_hook_names(&mut rows, &known, &beat_first_prompts);
        }
    }
    apply_given_names(&mut rows, &state.session_names.seen());

    if opts.blocked {
        // Eight hours of silence ends the claim, as for any agent row.
        rows.retain(|r| blocked_claim_live(r.blocked, r.state));
    }
    if !opts.states.is_empty() {
        rows.retain(|r| opts.states.contains(&r.state));
    }
    if !opts.harnesses.is_empty() {
        rows.retain(|r| opts.harnesses.contains(&r.harness));
    }
    rows
}

/// One row of `GET /api/sessions/live-touches` (kb-live-touches/1). Every
/// field is either a kb-chosen label or a path RELATIVE to a repo root the
/// daemon never kept; there is no cwd, title, last_line, model, host or
/// absolute path anywhere in this type, so none can reach the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LiveTouchRow {
    pub project: String,
    /// Basename of the linked worktree the edit happened in; the key is
    /// absent for the main checkout (so a pre-PRES2 payload is unchanged).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    pub rel: String,
    pub session_id: String,
    pub harness: String,
    pub state: LiveState,
    pub age_secs: i64,
    pub tool: String,
}

#[derive(Debug, Serialize)]
pub struct LiveTouchesResponse {
    pub schema: &'static str,
    pub touches: Vec<LiveTouchRow>,
    pub truncated: bool,
}

/// Hard cap on touches returned by one call.
const LIVE_TOUCHES_CAP: usize = 500;
/// `?project=` is repeatable up to this many times.
const LIVE_TOUCHES_MAX_PROJECTS: usize = 32;
const LIVE_TOUCHES_MAX_QUERY_BYTES: usize = 8 * 1024;
const LIVE_TOUCHES_DEFAULT_AGE_SECS: i64 = 900;

/// Pure core of the route: filter by project/harness/age, sort (freshest
/// first, then project, rel, session_id — a total order, so the output is
/// deterministic), cap at [`LIVE_TOUCHES_CAP`].
fn build_live_touches(
    snap: Vec<crate::live_registry::TouchSnapshot>,
    projects: &[String],
    harnesses: &[String],
    max_age_secs: i64,
    now_unix: i64,
) -> LiveTouchesResponse {
    let mut rows: Vec<LiveTouchRow> = Vec::new();
    for s in snap {
        if !harnesses.is_empty() && !harnesses.contains(&s.harness) {
            continue;
        }
        for t in s.touches {
            let age = (now_unix - t.at_unix).max(0);
            if age > max_age_secs {
                continue;
            }
            if !projects.is_empty() && !projects.iter().any(|p| p.eq_ignore_ascii_case(&t.project))
            {
                continue;
            }
            rows.push(LiveTouchRow {
                project: t.project,
                worktree: t.worktree,
                rel: t.rel,
                session_id: s.session_id.clone(),
                harness: s.harness.clone(),
                state: s.state,
                age_secs: age,
                tool: t.tool,
            });
        }
    }
    rows.sort_by(|a, b| {
        (a.age_secs, &a.project, &a.worktree, &a.rel, &a.session_id).cmp(&(
            b.age_secs,
            &b.project,
            &b.worktree,
            &b.rel,
            &b.session_id,
        ))
    });
    let truncated = rows.len() > LIVE_TOUCHES_CAP;
    rows.truncate(LIVE_TOUCHES_CAP);
    LiveTouchesResponse {
        schema: "kb-live-touches/1",
        touches: rows,
        truncated,
    }
}

/// `GET /api/sessions/live-touches?project=<name>&project=…&max_age_secs=&harness=`
/// — OL PRES1: which files agents are touching right now, for kb-code's
/// presence marks. Rides `auth_bearer` exactly like [`live_status`] (the LSC
/// "token + forced scrub" graduation, invariant #11) and is IDENTICAL for a
/// loopback and a bearer peer: the scrub is structural, not per-peer. The
/// registry kept only paths relative to a root the beat supplied, so the
/// response cannot contain an absolute path, and the caller supplies no
/// roots (a `root=/` style probe has nothing to widen). A non-loopback
/// request without a token never reaches this handler (the normal 401).
///
/// `project` is optional and repeatable (max 32); `max_age_secs` defaults to
/// 900 and clamps to 60..=3600; `harness` is a csv (unknown token => 400).
/// Clamp a caller's `max_age_secs` to the served window (60 s floor, 1 h ceiling).
fn clamp_touch_age(v: i64) -> i64 {
    v.clamp(60, 3600)
}

pub async fn live_touches(
    State(state): State<Arc<KbHandles>>,
    RawQuery(raw): RawQuery,
) -> Response {
    let raw = raw.unwrap_or_default();
    if raw.len() > LIVE_TOUCHES_MAX_QUERY_BYTES {
        return error_to_problem_json(&kb_core::Error::BadRequest(
            "live-touches query exceeds 8 KiB".to_string(),
        ));
    }
    let mut projects: Vec<String> = Vec::new();
    let mut harnesses: Vec<String> = Vec::new();
    let mut max_age = LIVE_TOUCHES_DEFAULT_AGE_SECS;
    for (k, v) in form_urlencoded::parse(raw.as_bytes()) {
        match k.as_ref() {
            "project" => {
                if v.is_empty() || v.len() > 256 || v.chars().any(|c| c.is_control()) {
                    return error_to_problem_json(&kb_core::Error::BadRequest(
                        "invalid project filter value".to_string(),
                    ));
                }
                projects.push(v.into_owned());
                if projects.len() > LIVE_TOUCHES_MAX_PROJECTS {
                    return error_to_problem_json(&kb_core::Error::BadRequest(format!(
                        "at most {LIVE_TOUCHES_MAX_PROJECTS} project filters"
                    )));
                }
            }
            "max_age_secs" => {
                max_age = v
                    .trim()
                    .parse::<i64>()
                    .unwrap_or(LIVE_TOUCHES_DEFAULT_AGE_SECS);
            }
            "harness" => match parse_harness_csv(&v) {
                Ok(h) => harnesses.extend(h),
                Err(resp) => return resp,
            },
            _ => {}
        }
    }
    let max_age = clamp_touch_age(max_age);
    let now_unix = chrono::Utc::now().timestamp();
    let snap = state.live_registry.touches_snapshot(now_unix);
    let mut resp = Json(build_live_touches(
        snap, &projects, &harnesses, max_age, now_unix,
    ))
    .into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

#[cfg(test)]
mod lsc2_tests {
    use super::*;

    #[test]
    fn redact_for_non_loopback_rebuilds_a_grok_resume_without_the_cwd() {
        let mut r = row(LiveState::Working, 10, "a");
        r.harness = "grok".to_string();
        r.cwd = Some("/w/deep/proj".to_string());
        r.resume = resume_command("grok", "a", r.cwd.as_deref());
        assert_eq!(r.resume, "grok -r a --cwd /w/deep/proj");
        redact_for_non_loopback(&mut r);
        assert_eq!(r.cwd.as_deref(), Some("proj"));
        assert_eq!(r.resume, "grok -r a");
    }

    fn row(state: LiveState, since_secs: i64, session_id: &str) -> LiveStatusRow {
        LiveStatusRow {
            session_id: session_id.to_string(),
            harness: "claude".to_string(),
            holder: match state {
                LiveState::Working | LiveState::Stalled => Holder::Agent,
                LiveState::Waiting | LiveState::Cold => Holder::Human,
                LiveState::Finished | LiveState::PresumedEnded => Holder::Ended,
            },
            state,
            source: StateSource::Hook,
            confidence: kb_core::sessions::live::Confidence::Observed,
            since_unix: 0,
            since_secs,
            project: Some("kb".to_string()),
            cwd: Some("/home/user/project/kb".to_string()),
            model: None,
            title: Some("t".to_string()),
            resume: format!("claude -r {session_id}"),
            resume_id: None,
            last_line: Some("hello world".to_string()),
            kb: None,
            artifact_id: None,
            blocked: false,
            detail_reason: None,
            blocked_tool: None,
            blocked_since_unix: None,
            asks_unsure: None,
            asks_more: None,
            stopped: None,
            last_tool: None,
            last_tool_at: None,
            background: None,
            term: None,
            place: None,
            status: None,
            request: None,
            told: None,
            name: None,
            name_source: None,
            name_rungs: Vec::new(),
        }
    }

    fn bd(tool: Option<&str>, phase: Option<&str>) -> BeatDetail {
        BeatDetail {
            tool: tool.map(str::to_string),
            phase: phase.map(str::to_string),
            ..Default::default()
        }
    }

    #[test]
    fn tool_update_for_covers_the_closed_event_vocabulary() {
        use crate::live_registry::{LastTool, ToolUpdate};
        let started = bd(Some("Bash"), Some("start"));
        // Turn boundaries clear, whatever the detail.
        for ev in ["start", "prompt", "turn_end", "end"] {
            assert_eq!(
                tool_update_for(ev, Some(&started), 90, 100),
                ToolUpdate::Clear { at_unix: 90 },
                "{ev}"
            );
            assert_eq!(
                tool_update_for(ev, None, 90, 100),
                ToolUpdate::Clear { at_unix: 90 },
                "{ev}"
            );
        }
        // A start-phase tool beat starts; `at` is capped at now.
        assert_eq!(
            tool_update_for("tool", Some(&started), 90, 100),
            ToolUpdate::Started(LastTool {
                name: "Bash".into(),
                at_unix: 90
            })
        );
        assert_eq!(
            tool_update_for("tool", Some(&started), 500, 100),
            ToolUpdate::Started(LastTool {
                name: "Bash".into(),
                at_unix: 100
            })
        );
        // The name goes through the label grammar.
        for (raw, want) in [("/etc/passwd leak-marker", "unknown"), ("mcp__x__y", "mcp")] {
            let d = bd(Some(raw), Some("start"));
            assert_eq!(
                tool_update_for("tool", Some(&d), 1, 2),
                ToolUpdate::Started(LastTool {
                    name: want.into(),
                    at_unix: 1
                })
            );
        }
        assert_eq!(
            tool_update_for("tool", Some(&bd(None, Some("start"))), 1, 2),
            ToolUpdate::Started(LastTool {
                name: "unknown".into(),
                at_unix: 1
            })
        );
        // Heartbeats, write-tool beats, blocked and unblocked keep.
        assert_eq!(tool_update_for("tool", None, 1, 2), ToolUpdate::Keep);
        assert_eq!(
            tool_update_for("tool", Some(&bd(Some("Edit"), None)), 1, 2),
            ToolUpdate::Keep
        );
        for ev in ["blocked", "unblocked"] {
            assert_eq!(
                tool_update_for(ev, Some(&started), 1, 2),
                ToolUpdate::Keep,
                "{ev}"
            );
        }
    }

    #[test]
    fn beat_body_accepts_a_pretool_beat_shape() {
        use crate::live_registry::ToolUpdate;
        let b: BeatBody = serde_json::from_value(serde_json::json!({
            "v": 1, "session_id": "s", "harness": "claude", "event": "tool",
            "at": "2026-08-21T20:41:02Z",
            "detail": {"tool": "Bash", "phase": "start"},
        }))
        .unwrap();
        let d = b.detail.as_ref().unwrap();
        assert_eq!(d.tool.as_deref(), Some("Bash"));
        assert_eq!(d.phase.as_deref(), Some("start"));
        assert!(matches!(
            tool_update_for(&b.event, b.detail.as_ref(), 10, 20),
            ToolUpdate::Started(_)
        ));
        // An unknown phase is an ordinary beat.
        let odd: BeatBody = serde_json::from_value(serde_json::json!({
            "session_id": "s", "harness": "claude", "event": "tool",
            "at": "2026-08-21T20:41:02Z",
            "detail": {"tool": "Bash", "phase": "end"},
        }))
        .unwrap();
        assert_eq!(
            tool_update_for(&odd.event, odd.detail.as_ref(), 10, 20),
            ToolUpdate::Keep
        );
    }

    #[test]
    fn live_status_row_omits_last_tool_when_absent() {
        let r = row(LiveState::Stalled, 3000, "a");
        let v = serde_json::to_value(&r).unwrap();
        assert!(v.get("last_tool").is_none() && v.get("last_tool_at").is_none());
        let mut r2 = r.clone();
        r2.last_tool = Some("Bash".to_string());
        r2.last_tool_at = Some(42);
        let v2 = serde_json::to_value(&r2).unwrap();
        assert_eq!(v2["last_tool"], serde_json::json!("Bash"));
        assert_eq!(v2["last_tool_at"], serde_json::json!(42));
    }

    #[test]
    fn redact_for_non_loopback_drops_a_last_tool_that_fails_the_label_grammar() {
        let mut bad = row(LiveState::Stalled, 3000, "a");
        bad.last_tool = Some("/etc/passwd leak".to_string());
        bad.last_tool_at = Some(1);
        redact_for_non_loopback(&mut bad);
        assert!(bad.last_tool.is_none() && bad.last_tool_at.is_none());
        let mut ok = row(LiveState::Stalled, 3000, "b");
        ok.last_tool = Some("Bash".to_string());
        ok.last_tool_at = Some(1);
        redact_for_non_loopback(&mut ok);
        assert_eq!(ok.last_tool.as_deref(), Some("Bash"));
        assert_eq!(ok.last_tool_at, Some(1));
    }

    #[test]
    fn map_event_still_rejects_status() {
        assert_eq!(map_event("status"), None);
    }

    #[test]
    fn redact_for_non_loopback_drops_an_invalid_status() {
        let mut r = row(LiveState::Working, 5, "a");
        r.status = Some(LiveStatusInfo {
            model: Some("x".repeat(80)),
            context_pct: Some(200),
            branch: Some("main".to_string()),
            ..Default::default()
        });
        redact_for_non_loopback(&mut r);
        let s = r.status.expect("branch survives");
        assert_eq!(s.model, None);
        assert_eq!(s.context_pct, None);
        assert_eq!(s.branch.as_deref(), Some("main"));
        let mut e = row(LiveState::Working, 5, "b");
        e.status = Some(LiveStatusInfo {
            context_pct: Some(101),
            ..Default::default()
        });
        redact_for_non_loopback(&mut e);
        assert!(e.status.is_none());
    }

    #[test]
    fn live_status_row_omits_status_when_absent() {
        let v = serde_json::to_value(row(LiveState::Working, 5, "a")).unwrap();
        assert!(v.get("status").is_none(), "{v}");
    }

    #[test]
    fn live_status_row_serializes_status_shape() {
        let mut r = row(LiveState::Working, 5, "a");
        r.model = Some("top".to_string());
        r.status = Some(LiveStatusInfo {
            model: Some("inner".to_string()),
            provider: None,
            context_pct: Some(42),
            cost_usd: Some(1.5),
            permission_mode: Some(kb_core::sessions::live::PermissionMode::Accept),
            branch: None,
            capture: None,
            save: None,
        });
        let v = serde_json::to_value(r).unwrap();
        assert_eq!(v["model"], "top");
        assert_eq!(
            v["status"],
            serde_json::json!({
                "model": "inner", "context_pct": 42, "cost_usd": 1.5, "permission_mode": "accept"
            })
        );
    }

    #[test]
    fn map_event_covers_the_closed_vocabulary_and_rejects_unknowns() {
        assert_eq!(map_event("start"), Some((Holder::Agent, false)));
        assert_eq!(map_event("prompt"), Some((Holder::Agent, false)));
        assert_eq!(map_event("tool"), Some((Holder::Agent, false)));
        assert_eq!(map_event("unblocked"), Some((Holder::Agent, false)));
        assert_eq!(map_event("turn_end"), Some((Holder::Human, false)));
        assert_eq!(map_event("blocked"), Some((Holder::Agent, true)));
        assert_eq!(map_event("end"), Some((Holder::Ended, false)));
        assert_eq!(map_event("bogus"), None);
        assert_eq!(map_event(""), None);
    }

    #[test]
    fn parse_beat_at_accepts_rfc3339_and_bare_unix_seconds() {
        assert_eq!(
            parse_beat_at("2026-08-21T20:41:02Z"),
            Some(
                chrono::DateTime::parse_from_rfc3339("2026-08-21T20:41:02Z")
                    .unwrap()
                    .timestamp()
            )
        );
        assert_eq!(parse_beat_at("1700000000"), Some(1_700_000_000));
        assert_eq!(parse_beat_at("not a timestamp"), None);
        assert_eq!(parse_beat_at(""), None);
    }

    #[test]
    fn derive_project_takes_the_cwd_basename() {
        assert_eq!(
            derive_project(Some("/home/user/project/kb")),
            Some("kb".to_string())
        );
        assert_eq!(
            derive_project(Some("/home/user/project/kb/")),
            Some("kb".to_string())
        );
        assert_eq!(derive_project(None), None);
    }

    #[test]
    fn parse_live_state_csv_drops_unknown_tokens_never_errors() {
        assert_eq!(
            parse_live_state_csv("waiting, cold, bogus"),
            vec![LiveState::Waiting, LiveState::Cold]
        );
        assert!(parse_live_state_csv("").is_empty());
    }

    #[test]
    fn order_and_cap_matches_the_cli_group_lanes_ordering() {
        let rows = vec![
            row(LiveState::Working, 600, "a"),
            row(LiveState::Stalled, 3_000, "b"),
            row(LiveState::Working, 30, "c"),
            row(LiveState::Waiting, 60, "d"),
            row(LiveState::Waiting, 3_000, "e"),
            row(LiveState::Cold, 40_000, "f"),
        ];
        let ordered = order_and_cap_live_status_rows(rows, None);
        let ids: Vec<&str> = ordered.iter().map(|r| r.session_id.as_str()).collect();
        // in_progress most-recently-active-first (c, a, b), then waiting
        // longest-wait-first (e, d), then finished newest-first (f).
        assert_eq!(ids, vec!["c", "a", "b", "e", "d", "f"]);
    }

    #[test]
    fn order_and_cap_limits_each_lane_independently() {
        let rows = vec![
            row(LiveState::Working, 10, "a"),
            row(LiveState::Working, 20, "b"),
            row(LiveState::Waiting, 100, "c"),
        ];
        let ordered = order_and_cap_live_status_rows(rows, Some(1));
        assert_eq!(ordered.len(), 2);
        assert_eq!(ordered[0].session_id, "a");
        assert_eq!(ordered[1].session_id, "c");
    }

    #[test]
    fn redact_for_non_loopback_collapses_cwd_to_basename_and_recaps_last_line() {
        let mut r = row(LiveState::Working, 10, "a");
        r.cwd = Some("/home/user/project/kb".to_string());
        r.last_line = Some("x".repeat(500));
        redact_for_non_loopback(&mut r);
        assert_eq!(r.cwd.as_deref(), Some("kb"));
        assert_eq!(
            r.last_line.as_ref().unwrap().chars().count(),
            kb_core::sessions::OUTCOME_WIRE_MAX_CHARS
        );
    }

    /// The two free-text fields get the secrets scrub off loopback, whatever
    /// put them on the row; one that still holds a token is dropped whole.
    #[test]
    fn redact_for_non_loopback_scrubs_last_line_and_detail_reason() {
        let key = format!("sk-{}", "EXAMPLE".repeat(4));
        let mut r = row(LiveState::Working, 10, "a");
        r.last_line = Some(format!("Your new key is {key}\nkeep it safe"));
        r.detail_reason = Some(format!("run with password={}", "EXAMPLE".repeat(2)));
        redact_for_non_loopback(&mut r);
        assert_eq!(
            r.last_line.as_deref(),
            Some("Your new key is [redacted:api-key] keep it safe")
        );
        assert_eq!(
            r.detail_reason.as_deref(),
            Some("run with password=[redacted:labeled-secret]")
        );
        r.last_line = Some(format!("try {}", glance_token()));
        r.detail_reason = Some(format!("allow {}?", glance_token()));
        redact_for_non_loopback(&mut r);
        assert_eq!((r.last_line, r.detail_reason), (None, None));
    }

    #[test]
    fn redact_for_non_loopback_is_a_noop_on_none_fields() {
        let mut r = row(LiveState::Working, 10, "a");
        r.cwd = None;
        r.last_line = None;
        redact_for_non_loopback(&mut r);
        assert_eq!(r.cwd, None);
        assert_eq!(r.last_line, None);
    }

    #[test]
    fn live_status_row_serializes_with_the_documented_shape() {
        let r = row(LiveState::Waiting, 120, "sid-1");
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["session_id"], serde_json::json!("sid-1"));
        assert_eq!(v["state"], serde_json::json!("waiting"));
        assert_eq!(v["holder"], serde_json::json!("human"));
        assert_eq!(v["source"], serde_json::json!("hook"));
        assert_eq!(v["confidence"], serde_json::json!("observed"));
        assert_eq!(v["resume"], serde_json::json!("claude -r sid-1"));
        // kb/artifact_id are None for a registry-sourced row and must be
        // OMITTED (skip_serializing_if), not emitted as null.
        assert!(v.get("kb").is_none());
        assert!(v.get("artifact_id").is_none());
        // OL IDEA1: the two blocked fields are omitted when None.
        assert!(v.get("blocked_tool").is_none());
        assert!(v.get("blocked_since_unix").is_none());
        let mut b = r.clone();
        b.blocked = true;
        b.blocked_tool = Some("Bash".to_string());
        b.blocked_since_unix = Some(42);
        let v = serde_json::to_value(&b).unwrap();
        assert_eq!(v["blocked_tool"], serde_json::json!("Bash"));
        assert_eq!(v["blocked_since_unix"], serde_json::json!(42));
    }

    #[test]
    fn block_effect_covers_all_seven_events() {
        use crate::live_registry::BlockEffect::{Clear, Keep, Set};
        for (ev, want) in [
            ("blocked", Set),
            ("tool", Keep),
            ("start", Clear),
            ("prompt", Clear),
            ("unblocked", Clear),
            ("turn_end", Clear),
            ("end", Clear),
        ] {
            assert_eq!(block_effect(ev), want, "{ev}");
        }
    }

    #[test]
    fn valid_tool_name_accepts_tokens_and_rejects_everything_else() {
        for ok in ["Bash", "mcp__github__create_issue", "plugin:x.y-z"] {
            assert!(valid_tool_name(ok), "{ok}");
        }
        let long = "a".repeat(129);
        for bad in [
            "",
            " ",
            "a b",
            "a/b",
            "a;b",
            "a\u{7}b",
            "caf\u{e9}",
            long.as_str(),
        ] {
            assert!(!valid_tool_name(bad), "{bad:?}");
        }
        assert!(valid_tool_name(&"a".repeat(128)));
    }

    #[test]
    fn blocked_detail_caps_the_reason_and_ignores_non_blocked_events() {
        let d = BeatDetail {
            reason: Some(format!("  {}  ", "x".repeat(300))),
            tool: Some("Bash".to_string()),
            ..Default::default()
        };
        let (reason, tool) = blocked_detail("blocked", Some(&d));
        assert_eq!(reason.unwrap().chars().count(), BLOCKED_REASON_MAX_CHARS);
        assert_eq!(tool.as_deref(), Some("Bash"));
        for ev in ["tool", "prompt", "turn_end", "unblocked", "start", "end"] {
            assert_eq!(blocked_detail(ev, Some(&d)), (None, None), "{ev}");
        }
        let bad = BeatDetail {
            reason: Some("r".to_string()),
            tool: Some("Bash; rm".to_string()),
            ..Default::default()
        };
        assert_eq!(
            blocked_detail("blocked", Some(&bad)),
            (Some("r".to_string()), None)
        );
        assert_eq!(blocked_detail("blocked", None), (None, None));
        // The reason is scrubbed before it is cut, so a key that straddles the
        // cap is a marker, never a fragment.
        let key = format!("sk-{}", "EXAMPLE".repeat(4));
        let with_key = BeatDetail {
            reason: Some(format!(
                "{} {key}",
                "x".repeat(BLOCKED_REASON_MAX_CHARS - 10)
            )),
            ..Default::default()
        };
        let reason = blocked_detail("blocked", Some(&with_key)).0.unwrap();
        assert!(!reason.contains("sk-"), "{reason}");
        assert!(reason.ends_with("[redacte…"), "{reason}");
    }

    /// What the `detail` of `event` says of the questions, heard at second 100.
    fn asks_of(
        event: &str,
        detail: serde_json::Value,
        at_ms: Option<serde_json::Value>,
    ) -> crate::live_asks::AskBeat {
        let detail: BeatDetail = serde_json::from_value(detail).unwrap();
        ask_beat(
            event,
            Some(&detail),
            at_ms.as_ref(),
            100,
            100_900,
            detail.request.is_some(),
        )
    }

    #[test]
    fn a_beat_says_which_questions_it_opens_and_ends() {
        use crate::live_asks::AskAct;
        let json = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
        let act = |event: &str, detail: &str| asks_of(event, json(detail), None).act;
        for (event, detail, want) in [
            ("blocked", r#"{"request": {"kind": "plan"}}"#, AskAct::Raise),
            ("blocked", r#"{"call": "toolu_1"}"#, AskAct::Raise),
            ("blocked", r#"{"agent": "a-1"}"#, AskAct::Raise),
            // An older hook sends its notification without a word.
            ("blocked", r#"{"reason": "needs you"}"#, AskAct::Confirm),
            (
                "blocked",
                r#"{"call": "toolu_1", "confirm": true}"#,
                AskAct::Confirm,
            ),
            (
                "unblocked",
                r#"{"call": "toolu_1", "scope": "call"}"#,
                AskAct::CloseCall,
            ),
            (
                "unblocked",
                r#"{"agent": "a-1", "scope": "agent"}"#,
                AskAct::CloseAgent,
            ),
            // No call, no scope, or one of tomorrow: everything, as before.
            ("unblocked", r#"{"scope": "call"}"#, AskAct::CloseAll),
            ("unblocked", r#"{"scope": 7}"#, AskAct::CloseAll),
            ("unblocked", "{}", AskAct::CloseAll),
            ("tool", "{}", AskAct::Keep),
            ("prompt", "{}", AskAct::CloseMain),
            ("turn_end", "{}", AskAct::CloseMain),
            ("start", "{}", AskAct::CloseAll),
            ("end", "{}", AskAct::CloseAll),
        ] {
            assert_eq!(act(event, detail), want, "{event} {detail}");
        }
    }

    #[test]
    fn a_malformed_field_of_a_beat_is_dropped_and_the_beat_stays() {
        let bad = serde_json::json!({
            "agent": "no spaces please", "call": {"id": 1}, "confirm": "yes",
            "stopped": "true", "scope": [],
        });
        let b = asks_of("turn_end", bad, Some("soon".into()));
        assert_eq!((b.agent.as_str(), b.call.as_deref()), ("", None));
        assert_eq!((b.at_ms, b.exact, b.stopped), (100_000, false, Some(false)));
        let b = asks_of(
            "turn_end",
            serde_json::json!({"stopped": true}),
            Some(100_250.into()),
        );
        assert_eq!((b.at_ms, b.exact, b.stopped), (100_250, true, Some(true)));
        // Of the future: not later than when it was heard.
        let b = asks_of("tool", serde_json::json!({}), Some(999_999_999.into()));
        assert_eq!(b.at_ms, 100_900);
        assert_eq!(ask_call(Some(&"a".repeat(200))).map(|c| c.len()), Some(200));
        assert_eq!(ask_call(Some(&"a".repeat(201))), None);
    }

    /// The fields that no beat of [`drive`] brings.
    #[test]
    fn a_stopped_turn_and_a_doubt_are_told_and_carry_no_text() {
        use crate::live_asks::{AskAct, AskBeat, AskWhich, Asks};
        let reg = crate::live_registry::LiveRegistry::new();
        drive_with(
            &reg,
            "blocked",
            Some("Bash"),
            1_000,
            Some(serde_json::json!({"kind": "permission", "tool": "Bash", "summary": "secret"})),
        )
        .unwrap();
        let out = reg.screen_said("s", None, Some(true), 1_005).unwrap();
        let doubt = session_state_payload(&out).expect("told");
        assert_eq!(doubt["asks_unsure"], serde_json::json!(true));
        assert_eq!(doubt["asked_unix"], serde_json::json!(1_000));
        assert!(!doubt.to_string().contains("secret"), "{doubt}");
        assert!(reg.screen_said("s", None, Some(true), 1_006).is_none());

        let closed = reg.close_questions("s", &AskWhich::All, i64::MAX, 1_007_000);
        let over = session_state_payload(&closed.unwrap()).expect("told");
        assert_eq!(over["blocked"], serde_json::json!(false));
        assert!(over.get("asked_unix").is_none() && over.get("asks_unsure").is_none());

        let mut row = reg.row_of("s").unwrap();
        row.holder = Holder::Human;
        row.asks = Asks::of_beat(AskBeat {
            act: AskAct::CloseMain,
            agent: String::new(),
            call: None,
            at_ms: 1_008_000,
            exact: true,
            heard_ms: 1_008_000,
            stopped: Some(true),
        });
        let end = session_state_payload(&reg.record_beat(row, 1_008)).expect("told");
        assert_eq!(end["stopped"], serde_json::json!(true));
        for payload in [&doubt, &over, &end] {
            for key in payload.as_object().unwrap().keys() {
                let known = super::super::schema::SESSION_STATE_KEYS;
                assert!(
                    known.iter().any(|k| k.trim_end_matches('?') == key),
                    "{key}"
                );
            }
        }
    }

    /// Drive one beat through the real registry + payload builder.
    fn drive(
        reg: &crate::live_registry::LiveRegistry,
        event: &str,
        tool: Option<&str>,
        at: i64,
    ) -> Option<serde_json::Value> {
        drive_with(reg, event, tool, at, None)
    }

    /// [`drive`] with a wire `detail.request` (parsed exactly like the route).
    fn drive_with(
        reg: &crate::live_registry::LiveRegistry,
        event: &str,
        tool: Option<&str>,
        at: i64,
        request: Option<serde_json::Value>,
    ) -> Option<serde_json::Value> {
        let (holder, blocked) = map_event(event).unwrap();
        let d = BeatDetail {
            reason: blocked.then(|| "Claude needs your permission to use Bash".to_string()),
            tool: tool.map(str::to_string),
            request,
            ..Default::default()
        };
        let request = sanitize_request(event, Some(&d));
        let (detail_reason, blocked_tool) = blocked_detail(event, Some(&d));
        let row = crate::live_registry::LiveRow {
            session_id: "s".to_string(),
            harness: "claude".to_string(),
            holder,
            last_activity_unix: at,
            lease_secs: 900,
            host: None,
            pid: None,
            cwd: Some("/w/proj".to_string()),
            model: None,
            title: Some("secret title".to_string()),
            last_line: Some("secret line".to_string()),
            blocked,
            detail_reason,
            blocked_tool,
            blocked_since_unix: None,
            touched_unix: at,
            touches: Default::default(),
            tool_update: Default::default(),
            last_tool: None,
            background: None,
            background_known: false,
            term: None,
            term_bound_unix: None,
            claimed_since_unix: None,
            status: None,
            request,
            first_prompt: None,
            told: None,
            asks: Default::default(),
        };
        let out = reg.record_beat_effect(row, at, block_effect(event));
        session_state_payload(&out)
    }

    #[test]
    fn session_state_fires_on_a_change_of_state_or_blocked_never_per_beat() {
        let reg = crate::live_registry::LiveRegistry::new();
        let first = drive(&reg, "start", None, 1_000).expect("first beat fires");
        assert_eq!(first["blocked"], serde_json::json!(false));
        assert!(first.get("blocked_tool").is_none());
        // prompt: same (working, not blocked) -> no frame.
        assert!(drive(&reg, "prompt", None, 1_001).is_none());
        // blocked edge: state unchanged (working), blocked flips.
        let b = drive(&reg, "blocked", Some("Bash"), 1_002).expect("blocked edge fires");
        assert_eq!(b["blocked"], serde_json::json!(true));
        assert_eq!(b["blocked_tool"], serde_json::json!("Bash"));
        assert_eq!(b["state"], serde_json::json!("working"));
        // tool keeps the flag: no frame.
        assert!(drive(&reg, "tool", None, 1_003).is_none());
        // a second blocked beat while blocked: no frame.
        assert!(drive(&reg, "blocked", Some("Bash"), 1_004).is_none());
        // unblocked clears: frame.
        let u = drive(&reg, "unblocked", None, 1_005).expect("unblock edge fires");
        assert_eq!(u["blocked"], serde_json::json!(false));
        assert!(u.get("blocked_tool").is_none());
        // blocked then turn_end: exactly one frame (state AND flag change together).
        drive(&reg, "blocked", Some("Bash"), 1_006).expect("blocked again");
        let te = drive(&reg, "turn_end", None, 1_007).expect("turn_end fires once");
        assert_eq!(te["state"], serde_json::json!("waiting"));
        assert_eq!(te["blocked"], serde_json::json!(false));
        assert!(drive(&reg, "turn_end", None, 1_008).is_none());
    }

    #[test]
    fn session_state_payload_never_carries_free_text() {
        let reg = crate::live_registry::LiveRegistry::new();
        drive(&reg, "start", None, 1_000);
        let b = drive(&reg, "blocked", Some("Bash"), 1_001).unwrap();
        let rq = drive_with(
            &reg,
            "blocked",
            Some("AskUserQuestion"),
            1_002,
            Some(serde_json::json!({
                "kind": "question", "tool": "AskUserQuestion",
                "summary": "request-summary-marker",
                "question": "request-question-marker?",
                "options": ["request-option-marker"],
            })),
        )
        .unwrap();
        assert_eq!(rq["request_kind"], serde_json::json!("question"));
        let text = format!("{b}{rq}");
        for banned in [
            "request-summary-marker",
            "request-question-marker",
            "request-option-marker",
            "\"options\"",
            "\"question\":",
            "detail_reason",
            "title",
            "last_line",
            "cwd",
            "needs your permission",
            "secret",
        ] {
            assert!(!text.contains(banned), "{banned} leaked into {text}");
        }
    }

    #[test]
    fn session_state_payload_keys_match_the_schema() {
        let reg = crate::live_registry::LiveRegistry::new();
        drive(&reg, "start", None, 1_000);
        let blocked = drive(&reg, "blocked", Some("Bash"), 1_001).unwrap();
        let plain = drive(&reg, "unblocked", None, 1_002).unwrap();
        let with_request = drive_with(
            &reg,
            "blocked",
            Some("AskUserQuestion"),
            1_003,
            Some(serde_json::json!({"kind": "question", "question": "Which db?"})),
        )
        .unwrap();
        let mut declared_all: Vec<String> = super::super::schema::SESSION_STATE_KEYS
            .iter()
            .map(|k| k.trim_end_matches('?').to_string())
            .collect();
        let mut declared_required: Vec<String> = super::super::schema::SESSION_STATE_KEYS
            .iter()
            .filter(|k| !k.ends_with('?'))
            .map(|k| k.to_string())
            .collect();
        let keys = |v: &serde_json::Value| {
            let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
            k.sort();
            k
        };
        declared_all.sort();
        declared_required.sort();
        // Only a turn that left background agents says so.
        let waits = session_state_payload(&drive_bg(
            &reg,
            "turn_end",
            serde_json::json!({"agent": 1}),
            1_004,
        ))
        .unwrap();
        assert_eq!(waits["agents_working"], serde_json::json!(true));
        // `resent` is set by the route, on what a restarted daemon hears again.
        // The other two are tested where they arise.
        let elsewhere = ["agents_working", "resent", "asks_unsure", "stopped"];
        declared_all.retain(|k| !elsewhere.contains(&k.as_str()));
        assert_eq!(keys(&with_request), declared_all);
        let mut without_request = declared_all.clone();
        without_request.retain(|k| k != "request_kind");
        assert_eq!(keys(&blocked), without_request);
        assert_eq!(keys(&plain), declared_required);
    }

    #[test]
    fn blocked_read_drops_presumed_ended_rows() {
        assert!(blocked_claim_live(true, LiveState::Working));
        assert!(blocked_claim_live(true, LiveState::Waiting));
        assert!(!blocked_claim_live(true, LiveState::PresumedEnded));
        assert!(!blocked_claim_live(false, LiveState::Working));
    }

    #[test]
    fn tier0_is_skipped_only_for_the_blocked_read() {
        let q = LiveStatusQuery::default();
        assert!(tier0_wanted(&q));
        for on in ["1", "true", "on"] {
            let q = LiveStatusQuery {
                blocked: Some(on.to_string()),
                ..Default::default()
            };
            assert!(!tier0_wanted(&q), "{on}");
        }
        let q = LiveStatusQuery {
            blocked: Some("0".to_string()),
            ..Default::default()
        };
        assert!(tier0_wanted(&q));
    }

    #[test]
    fn redact_for_non_loopback_recaps_the_blocked_reason() {
        let mut r = row(LiveState::Working, 10, "a");
        r.blocked = true;
        r.detail_reason = Some("y".repeat(400));
        redact_for_non_loopback(&mut r);
        assert_eq!(
            r.detail_reason.unwrap().chars().count(),
            BLOCKED_REASON_MAX_CHARS
        );
    }

    #[test]
    fn beat_body_ignores_unknown_top_level_fields() {
        let json = serde_json::json!({
            "v": 1, "session_id": "s1", "harness": "claude", "event": "prompt",
            "at": "2026-08-21T20:41:02Z", "lease_secs": 900,
            "future_field_from_a_newer_hook": {"nested": true},
        });
        let parsed: BeatBody = serde_json::from_value(json).unwrap();
        assert_eq!(parsed.session_id, "s1");
        assert_eq!(parsed.event, "prompt");
    }

    /// A synthetic classic-PAT-shaped token that survives the transcript
    /// scrub (shorter than its floor) but trips the intake lint.
    fn glance_token() -> String {
        format!("ghp_{}", "A1b2".repeat(6))
    }

    #[test]
    fn beat_detail_ignores_unknown_fields() {
        // An older daemon (or this one, facing a newer hook) must accept a
        // `detail` with keys it does not know: no `deny_unknown_fields`.
        let json = serde_json::json!({
            "v": 1, "session_id": "s1", "harness": "claude", "event": "blocked",
            "at": "2026-08-21T20:41:02Z",
            "detail": {"tool": "Bash", "future_detail_key": {"nested": [1, 2]}},
            "first_prompt": "hello",
        });
        let parsed: BeatBody = serde_json::from_value(json).unwrap();
        assert_eq!(parsed.detail.unwrap().tool.as_deref(), Some("Bash"));
        assert_eq!(parsed.first_prompt.as_deref(), Some("hello"));
    }

    #[test]
    fn blocked_request_is_accepted_on_blocked_beats_only_and_drops_malformed() {
        let d = BeatDetail {
            request: Some(serde_json::json!({"kind": "question", "question": "Which?"})),
            ..Default::default()
        };
        assert!(sanitize_request("blocked", Some(&d)).is_some());
        for ev in ["start", "prompt", "tool", "turn_end", "unblocked", "end"] {
            assert!(sanitize_request(ev, Some(&d)).is_none(), "{ev}");
        }
        assert!(sanitize_request("blocked", None).is_none());
        for bad in [
            serde_json::json!("question"),
            serde_json::json!({"kind": "weird"}),
            serde_json::json!({"kind": "question", "options": 4}),
        ] {
            let d = BeatDetail {
                request: Some(bad.clone()),
                ..Default::default()
            };
            assert!(sanitize_request("blocked", Some(&d)).is_none(), "{bad}");
        }
        let tok = glance_token();
        let d = BeatDetail {
            request: Some(
                serde_json::json!({"kind": "permission", "summary": format!("run {tok}")}),
            ),
            ..Default::default()
        };
        assert!(sanitize_request("blocked", Some(&d)).is_none());
    }

    #[test]
    fn first_prompt_and_status_title_are_single_line_capped_and_dropped_on_a_token() {
        assert_eq!(
            sanitize_first_prompt(Some("  fix\nthe\tlogin  ")).as_deref(),
            Some("fix the login")
        );
        let long = sanitize_first_prompt(Some(&"w".repeat(300))).unwrap();
        assert_eq!(
            long.chars().count(),
            kb_core::sessions::live::LIVE_NAME_MAX_CHARS
        );
        assert_eq!(sanitize_first_prompt(Some("   ")), None);
        assert_eq!(sanitize_first_prompt(None), None);
        assert_eq!(
            sanitize_first_prompt(Some(&format!("use {}", glance_token()))),
            None
        );
    }

    #[test]
    fn session_state_fires_on_a_changed_request_and_carries_only_the_kind() {
        let reg = crate::live_registry::LiveRegistry::new();
        let q = serde_json::json!({"kind": "question", "question": "Which database?", "options": ["pg", "sqlite"]});
        drive(&reg, "start", None, 1_000).expect("first beat");
        let b = drive_with(
            &reg,
            "blocked",
            Some("AskUserQuestion"),
            1_001,
            Some(q.clone()),
        )
        .expect("blocked edge fires");
        assert_eq!(b["request_kind"], serde_json::json!("question"));
        // the generic beat that follows keeps the request: no frame
        assert!(drive(&reg, "blocked", Some("AskUserQuestion"), 1_002).is_none());
        // an identical request again: no frame
        assert!(drive_with(&reg, "blocked", Some("AskUserQuestion"), 1_003, Some(q)).is_none());
        // a request that differs only in its OPTIONS (fingerprint-only
        // change: state and blocked are unchanged) fires, with the enum only
        let changed = serde_json::json!({"kind": "question", "question": "Which database?", "options": ["pg", "mysql"]});
        let c = drive_with(
            &reg,
            "blocked",
            Some("AskUserQuestion"),
            1_004,
            Some(changed),
        )
        .expect("a changed request fires");
        assert_eq!(c["request_kind"], serde_json::json!("question"));
        assert_eq!(c["blocked"], serde_json::json!(true));
        let text = c.to_string();
        for banned in ["Which database", "pg", "mysql", "options", "question\":"] {
            assert!(!text.contains(banned), "{banned} leaked into {text}");
        }
        // a different kind fires with the new word
        let p = drive_with(
            &reg,
            "blocked",
            Some("ExitPlanMode"),
            1_005,
            Some(serde_json::json!({"kind": "plan", "summary": "Proceed?"})),
        )
        .expect("kind change fires");
        assert_eq!(p["request_kind"], serde_json::json!("plan"));
        // unblocking clears it and carries no request_kind
        let u = drive(&reg, "unblocked", None, 1_006).expect("unblock edge fires");
        assert!(u.get("request_kind").is_none());
    }

    #[test]
    fn what_a_session_told_is_checked_again_off_loopback() {
        let told = |text: String| {
            let mut r = row(LiveState::Working, 10, "a");
            r.told = Some(ToldLine { text, at_unix: 7 });
            redact_for_non_loopback(&mut r);
            r.told.map(|t| t.text)
        };
        assert_eq!(told("It is live".into()).as_deref(), Some("It is live"));
        assert_eq!(told(format!("use {}", glance_token())), None);
    }

    #[test]
    fn request_with_secret_token_is_dropped_whole_off_loopback() {
        let tok = glance_token();
        let mut r = row(LiveState::Working, 10, "a");
        r.blocked = true;
        r.request = Some(BlockedRequest {
            kind: kb_core::sessions::live::RequestKind::Question,
            tool: None,
            asked_by: None,
            summary: Some(format!("curl {tok}")),
            question: Some("Which?".to_string()),
            options: Some(vec!["a".to_string()]),
            summary_redacted: false,
        });
        redact_for_non_loopback(&mut r);
        assert!(r.request.is_none());
        // a clean request survives with its shape, re-capped and flattened
        let mut ok = row(LiveState::Working, 10, "a");
        ok.blocked = true;
        ok.request = Some(BlockedRequest {
            kind: kb_core::sessions::live::RequestKind::Question,
            tool: Some("Ask".to_string()),
            asked_by: None,
            summary: None,
            question: Some(format!("a\nb {}", "q".repeat(400))),
            options: Some((0..9).map(|i| format!("o{i}")).collect()),
            summary_redacted: false,
        });
        redact_for_non_loopback(&mut ok);
        let req = ok.request.unwrap();
        assert_eq!(req.question.as_deref().unwrap().chars().count(), 240);
        assert!(req.question.as_deref().unwrap().starts_with("a b q"));
        assert_eq!(req.options.unwrap().len(), 4);
        // an out-of-grammar tool drops the request on the floor too
        let mut bad = row(LiveState::Working, 10, "a");
        bad.request = Some(BlockedRequest {
            kind: kb_core::sessions::live::RequestKind::Permission,
            tool: Some("bad tool".to_string()),
            asked_by: None,
            summary: None,
            question: None,
            options: None,
            summary_redacted: false,
        });
        redact_for_non_loopback(&mut bad);
        assert!(bad.request.is_none());
    }

    #[test]
    fn name_ladder_covers_all_four_rungs() {
        let rungs = live_name_rungs(
            Some("my name"),
            Some("kb title"),
            Some("first prompt"),
            Some("proj"),
            "0123456789abcdef",
        );
        assert_eq!(
            rungs,
            vec![
                (NameSource::Native, "my name".to_string()),
                (NameSource::Derived, "kb title".to_string()),
                (NameSource::Derived, "first prompt".to_string()),
                (NameSource::Fallback, "proj · 01234567".to_string()),
            ]
        );
        // rung 2 absent: the kb title wins; then the first prompt; then fallback
        let r = live_name_rungs(
            None,
            Some("kb title"),
            Some("fp"),
            Some("proj"),
            "0123456789ab",
        );
        assert_eq!(r[0], (NameSource::Derived, "kb title".to_string()));
        let r = live_name_rungs(None, None, Some("fp"), Some("proj"), "0123456789ab");
        assert_eq!(r[0], (NameSource::Derived, "fp".to_string()));
        let r = live_name_rungs(None, Some("  "), None, Some("proj"), "0123456789ab");
        assert_eq!(
            r,
            vec![(NameSource::Fallback, "proj · 01234567".to_string())]
        );
        // no project: the short id alone
        let r = live_name_rungs(None, None, None, None, "0123456789ab");
        assert_eq!(r, vec![(NameSource::Fallback, "01234567".to_string())]);
        // every text rung is single-line and capped at 70
        let r = live_name_rungs(
            Some(&format!("a\nb{}", "z".repeat(200))),
            None,
            None,
            None,
            "x",
        );
        assert_eq!(r[0].1.chars().count(), 70);
        assert!(!r[0].1.contains('\n'));
        // a token in a rung skips it (never a partial)
        let r = live_name_rungs(
            Some(&format!("k {}", glance_token())),
            Some("ok"),
            None,
            None,
            "x",
        );
        assert_eq!(r[0], (NameSource::Derived, "ok".to_string()));
        // `operator` is a given name (`apply_given_names`): no input makes one
        assert!(r.iter().all(|(s, _)| *s != NameSource::Operator));
    }

    #[test]
    fn merge_name_lookups_merges_per_field_first_kb_wins() {
        let merged = merge_name_lookups(vec![
            vec![
                ("s1".into(), None, None),
                ("s2".into(), Some("t-a".into()), None),
            ],
            vec![
                ("s1".into(), Some("t-b".into()), Some("p-b".into())),
                ("s2".into(), Some("t-b".into()), Some("p-b".into())),
            ],
            vec![("s1".into(), Some("t-c".into()), Some("p-c".into()))],
        ]);
        assert_eq!(merged["s1"], (Some("t-b".into()), Some("p-b".into())));
        assert_eq!(merged["s2"], (Some("t-a".into()), Some("p-b".into())));
    }

    /// Over what the program calls it, on a row of either kind; taken back, the
    /// automatic name is there again.
    #[test]
    fn a_given_name_wins_over_the_title_a_program_sets_later() {
        let names = GivenNames::test(&[("a", "Garden plan")]);
        for source in [StateSource::Hook, StateSource::Capture] {
            let live = || {
                let mut r = row(LiveState::Working, 10, "a");
                r.source = source;
                r.name_rungs = live_name_rungs(Some("set later"), None, None, None, "a");
                r.name = Some("set later".to_string());
                r.name_source = Some(NameSource::Native);
                vec![r, row(LiveState::Working, 10, "b")]
            };
            let mut rows = live();
            apply_given_names(&mut rows, &names);
            assert_eq!(rows[0].name.as_deref(), Some("Garden plan"));
            assert_eq!(rows[0].name_source, Some(NameSource::Operator));
            assert_eq!(rows[1].name, None);
            // Another machine sees it too.
            redact_for_non_loopback(&mut rows[0]);
            assert_eq!(rows[0].name.as_deref(), Some("Garden plan"));
            let mut rows = live();
            apply_given_names(&mut rows, &GivenNames::default());
            assert_eq!(rows[0].name.as_deref(), Some("set later"));
        }
    }

    #[test]
    fn tier0_name_rungs_use_kb_title_then_first_prompt_then_fallback() {
        let r = tier0_name_rungs(Some("kb t"), Some("first p"), Some("proj"), "abcdef0123");
        assert_eq!(r[0], (NameSource::Derived, "kb t".to_string()));
        assert_eq!(r[1], (NameSource::Derived, "first p".to_string()));
        let r = tier0_name_rungs(None, Some("first p"), Some("proj"), "abcdef0123");
        assert_eq!(r[0], (NameSource::Derived, "first p".to_string()));
        let r = tier0_name_rungs(None, None, Some("proj"), "abcdef0123");
        assert_eq!(
            r,
            vec![(NameSource::Fallback, "proj · abcdef01".to_string())]
        );
    }

    #[test]
    fn redact_for_non_loopback_drops_a_hook_title_carrying_a_token() {
        let mut r = row(LiveState::Working, 10, "a");
        r.title = Some(format!("deploy with ghp_{}", "A1b2".repeat(6)));
        redact_for_non_loopback(&mut r);
        assert_eq!(r.title, None);
        let mut ok = row(LiveState::Working, 10, "b");
        ok.title = Some("fix login".into());
        redact_for_non_loopback(&mut ok);
        assert_eq!(ok.title.as_deref(), Some("fix login"));
    }

    #[test]
    fn apply_hook_names_joins_the_kb_title_and_both_first_prompts() {
        let mk = |sid: &str, title: Option<&str>| {
            let mut r = row(LiveState::Working, 10, sid);
            r.title = title.map(str::to_string);
            r
        };
        let mut rows = vec![
            mk("a-native-0001", Some("nat")),
            mk("b-kbtitle-001", None),
            mk("c-beatfp-0001", None),
            mk("d-capfp-00001", None),
            mk("e-nothing-001", None),
        ];
        let mut cap = mk("f-capture-001", None);
        cap.source = StateSource::Capture;
        rows.push(cap);
        let mut known: HashMap<String, (Option<String>, Option<String>)> = HashMap::new();
        known.insert("a-native-0001".into(), (Some("kb a".into()), None));
        known.insert(
            "b-kbtitle-001".into(),
            (Some("kb b".into()), Some("cap b".into())),
        );
        known.insert("d-capfp-00001".into(), (None, Some("cap d".into())));
        let mut beat: HashMap<String, String> = HashMap::new();
        beat.insert("c-beatfp-0001".into(), "beat c".into());
        beat.insert("b-kbtitle-001".into(), "beat b".into());
        apply_hook_names(&mut rows, &known, &beat);
        let got: Vec<(String, NameSource)> = rows
            .iter()
            .map(|r| {
                (
                    r.name.clone().unwrap_or_default(),
                    r.name_source.unwrap_or(NameSource::Operator),
                )
            })
            .collect();
        assert_eq!(
            got,
            vec![
                ("nat".to_string(), NameSource::Native),
                ("kb b".to_string(), NameSource::Derived),
                ("beat c".to_string(), NameSource::Derived),
                ("cap d".to_string(), NameSource::Derived),
                ("kb · e-nothin".to_string(), NameSource::Fallback),
                // a capture row is the Tier-0 closure's business, untouched here
                (String::new(), NameSource::Operator),
            ]
        );
    }

    #[test]
    fn redact_falls_a_tainted_name_to_the_next_rung() {
        let tok = glance_token();
        let mut r = row(LiveState::Working, 10, "abcdefgh-ijkl");
        r.name_rungs = vec![
            (NameSource::Native, format!("deploy {tok}")),
            (NameSource::Derived, "fix login".to_string()),
            (NameSource::Fallback, "kb · abcdefgh".to_string()),
        ];
        r.name = Some(format!("deploy {tok}"));
        r.name_source = Some(NameSource::Native);
        redact_for_non_loopback(&mut r);
        assert_eq!(
            (r.name.as_deref(), r.name_source),
            (Some("fix login"), Some(NameSource::Derived))
        );
        assert!(r.name_rungs.is_empty());
        // every rung tainted: the fallback is rebuilt from project + id
        let mut all = row(LiveState::Working, 10, "abcdefgh-ijkl");
        all.name_rungs = vec![(NameSource::Native, format!("x {tok}"))];
        all.name = Some(format!("x {tok}"));
        all.name_source = Some(NameSource::Native);
        redact_for_non_loopback(&mut all);
        assert_eq!(
            (all.name.as_deref(), all.name_source),
            (Some("kb · abcdefgh"), Some(NameSource::Fallback))
        );
        // a row with no name at all is left without one (byte-identical wire)
        let mut none = row(LiveState::Working, 10, "z");
        redact_for_non_loopback(&mut none);
        assert!(none.name.is_none() && none.name_source.is_none());
    }

    #[test]
    fn live_status_row_wire_omits_new_fields_when_absent_and_names_the_present_ones() {
        let r = row(LiveState::Working, 10, "a");
        let v = serde_json::to_value(&r).unwrap();
        for k in ["request", "name", "name_source", "name_rungs"] {
            assert!(v.get(k).is_none(), "{k} must be absent when unset: {v}");
        }
        let mut n = row(LiveState::Working, 10, "a");
        n.name = Some("fix login".to_string());
        n.name_source = Some(NameSource::Derived);
        n.name_rungs = vec![(NameSource::Derived, "fix login".to_string())];
        let v = serde_json::to_value(&n).unwrap();
        assert_eq!(v["name"], "fix login");
        assert_eq!(v["name_source"], "derived");
        assert!(
            v.get("name_rungs").is_none(),
            "the rung list never rides the wire"
        );
    }

    #[test]
    fn beat_body_accepts_the_exact_kb_beat_sh_shape() {
        // Mirrors kb-beat.sh's `jq -n` body construction verbatim (minus
        // dynamic values) — this is the LSC-3 contract this route must
        // match exactly.
        let json = serde_json::json!({
            "v": 1,
            "session_id": "bf283e00-fa36-4a92-899a-980b2ea06d5c",
            "harness": "claude",
            "event": "turn_end",
            "at": "2026-08-21T20:41:02Z",
            "host": "devbox",
            "pid": 1820040,
            "cwd": "/home/user/project/kb",
            "model": "claude-fable-5",
            "lease_secs": 900,
            "last_line": "ping",
        });
        let parsed: BeatBody = serde_json::from_value(json).unwrap();
        assert_eq!(parsed.harness, "claude");
        assert_eq!(parsed.event, "turn_end");
        assert_eq!(parsed.last_line.as_deref(), Some("ping"));
        assert!(parsed.detail.is_none());
        assert!(parsed.title.is_none());
    }

    fn detail(paths: &[&str], root: Option<&str>, project: Option<&str>) -> BeatDetail {
        BeatDetail {
            tool: Some("Edit".to_string()),
            paths: paths.iter().map(|s| serde_json::json!(s)).collect(),
            root: root.map(str::to_string),
            project: project.map(str::to_string),
            ..Default::default()
        }
    }

    #[test]
    fn beat_detail_paths_accepted_only_on_tool_event() {
        let d = detail(
            &["/work/demo/repo/src/a.rs"],
            Some("/work/demo/repo"),
            Some("repo"),
        );
        let t = sanitize_touches("tool", Some(&d), 100);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].rel, "src/a.rs");
        assert_eq!(t[0].project, "repo");
        assert_eq!(t[0].tool, "Edit");
        assert_eq!(t[0].at_unix, 100);
        for ev in ["start", "prompt", "turn_end", "blocked", "unblocked", "end"] {
            assert!(sanitize_touches(ev, Some(&d), 100).is_empty(), "{ev}");
        }
        assert!(sanitize_touches("tool", None, 100).is_empty());
    }

    #[test]
    fn invalid_paths_are_dropped_without_rejecting_the_beat() {
        let long = format!("/work/demo/repo/{}", "a".repeat(1100));
        let d = detail(
            &[
                "/work/demo/repo/ok.rs",
                "relative/x.rs",
                "/work/demo/repo/../../etc/passwd",
                "/work/demo/repo/a\u{7}b",
                "/work/demo/repo/nul\u{0}x",
                "/work/demo/repo2/other.rs",
                "/etc/passwd",
                "/work/demo/repo",
                long.as_str(),
            ],
            Some("/work/demo/repo"),
            Some("repo"),
        );
        let t = sanitize_touches("tool", Some(&d), 1);
        assert_eq!(
            t.iter().map(|x| x.rel.as_str()).collect::<Vec<_>>(),
            ["ok.rs"]
        );
        // Missing/invalid root or project => no touches, still no error.
        assert!(sanitize_touches("tool", Some(&detail(&["/a/b"], None, Some("p"))), 1).is_empty());
        assert!(
            sanitize_touches("tool", Some(&detail(&["/a/b"], Some("rel"), Some("p"))), 1)
                .is_empty()
        );
        assert!(sanitize_touches("tool", Some(&detail(&["/a/b"], Some("/a"), None)), 1).is_empty());
        assert!(
            sanitize_touches("tool", Some(&detail(&["/a/b"], Some("/a"), Some("x/y"))), 1)
                .is_empty()
        );
        // The whole beat body still deserialises and maps.
        let json = serde_json::json!({
            "session_id": "s", "harness": "claude", "event": "tool",
            "at": "2026-08-21T20:41:02Z",
            "detail": {"tool": "Edit", "paths": ["/a/b", 5], "root": "/a"},
        });
        // A wrong-typed path entry must not reject the beat; it is dropped.
        let body: BeatBody = serde_json::from_value(json).unwrap();
        let t = sanitize_touches("tool", body.detail.as_ref(), 1);
        assert!(t.is_empty(), "no project => nothing stored");
        let json = serde_json::json!({
            "session_id": "s", "harness": "claude", "event": "tool",
            "at": "2026-08-21T20:41:02Z",
            "detail": {"tool": "Edit", "paths": ["/a/b", 5, null], "root": "/a", "project": "p"},
        });
        let body: BeatBody = serde_json::from_value(json).unwrap();
        let t = sanitize_touches("tool", body.detail.as_ref(), 1);
        assert_eq!(t.len(), 1);
    }

    #[test]
    fn ninth_path_is_dropped_and_rel_never_starts_with_slash() {
        let paths: Vec<String> = (0..9).map(|i| format!("/r/f{i}.rs")).collect();
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        let t = sanitize_touches("tool", Some(&detail(&refs, Some("/r"), Some("p"))), 1);
        assert_eq!(t.len(), 8);
        assert!(t.iter().all(|x| !x.rel.starts_with('/')));
        // Root "/" is refused: it would turn the whole absolute path into rel.
        let t = sanitize_touches("tool", Some(&detail(&["/x/y"], Some("/"), Some("p"))), 1);
        assert!(t.is_empty());
        let t = sanitize_touches("tool", Some(&detail(&["/x/y"], Some("/x"), Some("p"))), 1);
        assert_eq!(t[0].rel, "y");
    }

    #[test]
    fn worktree_label_is_carried_and_a_bad_one_drops_the_touches() {
        let mut d = detail(&["/w/x/src/a.rs"], Some("/w/x"), Some("repo"));
        assert_eq!(sanitize_touches("tool", Some(&d), 1)[0].worktree, None);
        d.worktree = Some("x".to_string());
        let t = sanitize_touches("tool", Some(&d), 1);
        assert_eq!(t[0].worktree.as_deref(), Some("x"));
        assert_eq!(t[0].rel, "src/a.rs");
        d.worktree = Some("  ".to_string());
        assert_eq!(sanitize_touches("tool", Some(&d), 1)[0].worktree, None);
        // A path-shaped, control-char or over-long label must not degrade to
        // "main checkout": the touches are dropped instead.
        for bad in ["a/b", "/abs", "a\u{1}b", &"w".repeat(129)] {
            d.worktree = Some(bad.to_string());
            assert!(sanitize_touches("tool", Some(&d), 1).is_empty(), "{bad:?}");
        }
        let body: BeatBody = serde_json::from_value(serde_json::json!({
            "session_id": "s", "harness": "claude", "event": "tool",
            "at": "2026-08-21T20:41:02Z",
            "detail": {"tool": "Edit", "paths": ["/w/x/a"], "root": "/w/x",
                       "project": "repo", "worktree": "x"},
        }))
        .unwrap();
        let t = sanitize_touches("tool", body.detail.as_ref(), 1);
        assert_eq!(t[0].worktree.as_deref(), Some("x"));
    }

    #[test]
    fn derive_state_is_identical_with_and_without_paths() {
        // map_event/derive_state never see the detail; the same event maps
        // to the same holder either way.
        assert_eq!(map_event("tool"), Some((Holder::Agent, false)));
        let with: BeatBody = serde_json::from_value(serde_json::json!({
            "session_id": "s", "harness": "claude", "event": "tool",
            "at": "2026-08-21T20:41:02Z",
            "detail": {"tool": "Edit", "paths": ["/r/a"], "root": "/r", "project": "p"},
        }))
        .unwrap();
        let without: BeatBody = serde_json::from_value(serde_json::json!({
            "session_id": "s", "harness": "claude", "event": "tool",
            "at": "2026-08-21T20:41:02Z",
        }))
        .unwrap();
        assert_eq!(map_event(&with.event), map_event(&without.event));
        let reg = crate::live_registry::LiveRegistry::new();
        let mk = |sid: &str, ts: Vec<crate::live_registry::Touch>| crate::live_registry::LiveRow {
            session_id: sid.to_string(),
            harness: "claude".to_string(),
            holder: Holder::Agent,
            last_activity_unix: 500,
            lease_secs: 900,
            host: None,
            pid: None,
            cwd: None,
            model: None,
            title: None,
            last_line: None,
            blocked: false,
            detail_reason: None,
            blocked_tool: None,
            blocked_since_unix: None,
            touched_unix: 500,
            touches: ts.into(),
            tool_update: Default::default(),
            last_tool: None,
            background: None,
            background_known: false,
            term: None,
            term_bound_unix: None,
            claimed_since_unix: None,
            status: None,
            request: None,
            first_prompt: None,
            told: None,
            asks: Default::default(),
        };
        let a = reg.record_beat(
            mk("a", sanitize_touches("tool", with.detail.as_ref(), 500)),
            500,
        );
        let b = reg.record_beat(mk("b", Vec::new()), 500);
        assert_eq!((a.state, a.confidence), (b.state, b.confidence));
    }

    fn snap(
        sid: &str,
        harness: &str,
        touches: Vec<(&str, &str, i64)>,
    ) -> crate::live_registry::TouchSnapshot {
        crate::live_registry::TouchSnapshot {
            session_id: sid.to_string(),
            harness: harness.to_string(),
            state: LiveState::Working,
            touches: touches
                .into_iter()
                .map(|(p, r, at)| crate::live_registry::Touch {
                    project: p.to_string(),
                    worktree: None,
                    rel: r.to_string(),
                    at_unix: at,
                    tool: "Edit".to_string(),
                })
                .collect(),
        }
    }

    fn wt_snap(
        sid: &str,
        worktree: Option<&str>,
        rel: &str,
        at: i64,
    ) -> crate::live_registry::TouchSnapshot {
        let mut s = snap(sid, "claude", vec![("demo", rel, at)]);
        s.touches[0].worktree = worktree.map(str::to_string);
        s
    }

    #[test]
    fn live_touches_worktree_is_a_separate_row_and_a_basename_only() {
        let now = 10_000;
        let r = build_live_touches(
            vec![
                wt_snap("s1", None, "src/a.rs", now - 5),
                wt_snap("s2", Some("v80-x"), "src/a.rs", now - 5),
            ],
            &[],
            &[],
            900,
            now,
        );
        assert_eq!(r.touches.len(), 2, "same rel, main vs worktree: two rows");
        let v = serde_json::to_value(&r).unwrap();
        let rows = v["touches"].as_array().unwrap();
        let main = rows.iter().find(|t| t["session_id"] == "s1").unwrap();
        let wt = rows.iter().find(|t| t["session_id"] == "s2").unwrap();
        assert!(main.get("worktree").is_none(), "main checkout: key absent");
        assert_eq!(wt["worktree"], "v80-x");
        assert!(!wt["worktree"].as_str().unwrap().contains('/'));
    }

    #[test]
    fn live_touches_project_filter_age_and_order() {
        let now = 10_000;
        let s = vec![
            snap("s2", "claude", vec![("beta", "b.rs", now - 5)]),
            snap(
                "s1",
                "claude",
                vec![("alpha", "z.rs", now - 10), ("alpha", "a.rs", now - 10)],
            ),
            snap("s3", "claude", vec![("alpha", "old.rs", now - 2000)]),
        ];
        let all = build_live_touches(s.clone(), &[], &[], 900, now);
        let order: Vec<_> = all.touches.iter().map(|t| t.rel.as_str()).collect();
        assert_eq!(
            order,
            ["b.rs", "a.rs", "z.rs"],
            "freshest first, then project/rel"
        );
        assert!(!all.truncated);
        let only_alpha = build_live_touches(s.clone(), &["ALPHA".to_string()], &[], 900, now);
        assert_eq!(only_alpha.touches.len(), 2);
        let wide = build_live_touches(s.clone(), &["alpha".to_string()], &[], 3600, now);
        assert_eq!(wide.touches.len(), 3);
        let codex = build_live_touches(s, &[], &["codex".to_string()], 900, now);
        assert!(codex.touches.is_empty());
    }

    #[test]
    fn live_touches_max_age_clamps_to_floor_ceiling_and_default() {
        assert_eq!(clamp_touch_age(0), 60);
        assert_eq!(clamp_touch_age(999_999), 3600);
        assert_eq!(clamp_touch_age(LIVE_TOUCHES_DEFAULT_AGE_SECS), 900);
        let now = 10_000;
        let s = vec![snap("s1", "claude", vec![("alpha", "old.rs", now - 3601)])];
        let r = build_live_touches(s, &[], &[], clamp_touch_age(999_999), now);
        assert!(
            r.touches.is_empty(),
            "3601 s old is past the 3600 s ceiling"
        );
    }

    #[test]
    fn live_touches_truncates_at_500() {
        let now = 10_000;
        let names: Vec<String> = (0..600).map(|i| format!("f{i:04}.rs")).collect();
        let touches: Vec<(&str, &str, i64)> =
            names.iter().map(|n| ("p", n.as_str(), now - 1)).collect();
        let r = build_live_touches(vec![snap("s", "claude", touches)], &[], &[], 900, now);
        assert_eq!(r.touches.len(), 500);
        assert!(r.truncated);
    }

    #[test]
    fn live_touches_key_set_is_pinned_and_has_no_absolute_path() {
        let now = 10_000;
        let r = build_live_touches(
            vec![snap("s", "claude", vec![("demo", "src/a.rs", now - 3)])],
            &[],
            &[],
            900,
            now,
        );
        let v = serde_json::to_value(&r).unwrap();
        let mut top: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        top.sort();
        assert_eq!(top, ["schema", "touches", "truncated"]);
        let mut keys: Vec<_> = v["touches"][0]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "age_secs",
                "harness",
                "project",
                "rel",
                "session_id",
                "state",
                "tool"
            ]
        );
        for row in v["touches"].as_array().unwrap() {
            assert!(!row["rel"].as_str().unwrap().starts_with('/'));
        }
    }

    /// The committed contract fixture (`tests/fixtures/live-touches-v1.json`).
    /// `KB_UPDATE_FIXTURES=1` rewrites it; otherwise the test asserts the
    /// serialised response equals the committed file.
    #[test]
    fn live_touches_fixture_matches() {
        let now = 1_800_000_000;
        let r = build_live_touches(
            vec![
                snap(
                    "11111111-aaaa-4bbb-8ccc-000000000001",
                    "claude",
                    vec![
                        ("demo", "src/lib.rs", now - 4),
                        ("demo", "docs/readme.md", now - 120),
                    ],
                ),
                snap(
                    "22222222-aaaa-4bbb-8ccc-000000000002",
                    "claude",
                    vec![("demo", "src/lib.rs", now - 30)],
                ),
                wt_snap(
                    "33333333-aaaa-4bbb-8ccc-000000000003",
                    Some("demo-feature"),
                    "src/lib.rs",
                    now - 60,
                ),
            ],
            &[],
            &[],
            900,
            now,
        );
        let got = serde_json::to_string_pretty(&r).unwrap() + "\n";
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/live-touches-v1.json");
        if std::env::var("KB_UPDATE_FIXTURES").as_deref() == Ok("1") {
            std::fs::write(&path, &got).unwrap();
        }
        let want = std::fs::read_to_string(&path).expect("tests/fixtures/live-touches-v1.json");
        assert_eq!(got, want, "run with KB_UPDATE_FIXTURES=1 to regenerate");
    }

    // ---- AH7: background counts on the turn_end beat ----------------------

    fn bg_detail(v: serde_json::Value) -> BeatDetail {
        BeatDetail {
            background: Some(v),
            ..Default::default()
        }
    }

    /// Drive a beat through `map_event` + `sanitize_background` +
    /// `record_beat_effect`, like `beat()` does.
    fn drive_bg(
        reg: &crate::live_registry::LiveRegistry,
        event: &str,
        background: serde_json::Value,
        at: i64,
    ) -> crate::live_registry::RecordOutcome {
        let (holder, blocked) = map_event(event).unwrap();
        let d = bg_detail(background);
        let row = crate::live_registry::LiveRow {
            session_id: "s".to_string(),
            harness: "claude".to_string(),
            holder,
            last_activity_unix: at,
            lease_secs: 900,
            host: None,
            pid: None,
            cwd: Some("/w/proj".to_string()),
            model: None,
            title: None,
            last_line: None,
            blocked,
            detail_reason: None,
            blocked_tool: None,
            blocked_since_unix: None,
            touched_unix: at,
            touches: Default::default(),
            tool_update: Default::default(),
            last_tool: None,
            background: sanitize_background(event, Some(&d)),
            background_known: false,
            term: None,
            term_bound_unix: None,
            claimed_since_unix: None,
            status: None,
            request: None,
            first_prompt: None,
            told: None,
            asks: Default::default(),
        };
        reg.record_beat_effect(row, at, block_effect(event))
    }

    #[test]
    fn background_known_is_a_strict_true_on_turn_end_only() {
        let known = |v: serde_json::Value| BeatDetail {
            background_known: Some(v),
            ..Default::default()
        };
        assert!(sanitize_background_known(
            "turn_end",
            Some(&known(serde_json::json!(true)))
        ));
        for bad in [
            serde_json::json!("true"),
            serde_json::json!(1),
            serde_json::json!(false),
            serde_json::Value::Null,
        ] {
            assert!(
                !sanitize_background_known("turn_end", Some(&known(bad.clone()))),
                "{bad}"
            );
        }
        assert!(!sanitize_background_known(
            "tool",
            Some(&known(serde_json::json!(true)))
        ));
        assert!(!sanitize_background_known("turn_end", None));
        assert!(!sanitize_background_known(
            "turn_end",
            Some(&BeatDetail::default())
        ));
    }

    #[test]
    fn sanitize_background_only_on_turn_end() {
        let d = bg_detail(serde_json::json!({"agent": 2}));
        assert_eq!(
            sanitize_background("turn_end", Some(&d)),
            Some(BackgroundCounts {
                agent: 2,
                shell: 0,
                other: 0
            })
        );
        for ev in ["start", "prompt", "tool", "blocked", "unblocked", "end"] {
            assert_eq!(sanitize_background(ev, Some(&d)), None, "{ev}");
        }
        assert_eq!(sanitize_background("turn_end", None), None);
        assert_eq!(
            sanitize_background("turn_end", Some(&BeatDetail::default())),
            None
        );
    }

    #[test]
    fn background_is_set_by_turn_end_and_cleared_by_every_other_beat() {
        let reg = crate::live_registry::LiveRegistry::new();
        let bg = serde_json::json!({"agent": 1, "shell": 2});
        let te = drive_bg(&reg, "turn_end", bg.clone(), 1_000);
        assert_eq!(te.row.background.map(|b| (b.agent, b.shell)), Some((1, 2)));
        for (i, ev) in ["tool", "prompt", "blocked", "unblocked", "start"]
            .iter()
            .enumerate()
        {
            drive_bg(&reg, "turn_end", bg.clone(), 1_100 + i as i64 * 10);
            // The beat carries background too, but only turn_end may keep it.
            let out = drive_bg(&reg, ev, bg.clone(), 1_105 + i as i64 * 10);
            assert_eq!(out.row.background, None, "{ev}");
        }
        drive_bg(&reg, "turn_end", bg.clone(), 1_200);
        let end = drive_bg(&reg, "end", bg, 1_210);
        assert_eq!(end.row.background, None);
    }

    #[test]
    fn background_changes_a_session_state_frame_only_by_the_agents_flag() {
        let with = crate::live_registry::LiveRegistry::new();
        let without = crate::live_registry::LiveRegistry::new();
        let bg = serde_json::json!({"agent": 2});
        let none = serde_json::Value::Null;
        let s1 = session_state_payload(&drive_bg(&with, "start", bg.clone(), 1_000));
        let s2 = session_state_payload(&drive_bg(&without, "start", none.clone(), 1_000));
        assert_eq!(s1, s2);
        let mut a = session_state_payload(&drive_bg(&with, "turn_end", bg, 1_010)).expect("frame");
        let b = session_state_payload(&drive_bg(&without, "turn_end", none, 1_010)).expect("frame");
        // BGDONE: agents add the flag, and nothing else.
        let flag = a.as_object_mut().unwrap().remove("agents_working");
        assert_eq!(flag, Some(serde_json::json!(true)));
        assert_eq!(a, b);
        assert!(a.get("background").is_none());
        // Another number of agents, or a shell beside them, is no frame.
        let same = serde_json::json!({"agent": 1, "shell": 5});
        let again = drive_bg(&with, "turn_end", same, 1_020);
        assert!(session_state_payload(&again).is_none());
        // The last agent is back: the flag flips, so one frame.
        let shells = serde_json::json!({"shell": 5});
        let back = drive_bg(&with, "turn_end", shells, 1_030);
        let back = session_state_payload(&back).expect("frame");
        assert!(back.get("agents_working").is_none());
        // Shells alone never make a frame.
        let fewer = serde_json::json!({"shell": 1});
        let more = drive_bg(&with, "turn_end", fewer, 1_040);
        assert!(session_state_payload(&more).is_none());
    }

    #[test]
    fn redact_for_non_loopback_drops_an_out_of_range_background() {
        let mut ok = row(LiveState::Waiting, 5, "a");
        ok.background = Some(BackgroundCounts {
            agent: 99,
            shell: 0,
            other: 1,
        });
        redact_for_non_loopback(&mut ok);
        assert!(ok.background.is_some());
        let mut big = row(LiveState::Waiting, 5, "b");
        big.background = Some(BackgroundCounts {
            agent: 100,
            shell: 0,
            other: 0,
        });
        redact_for_non_loopback(&mut big);
        assert!(big.background.is_none());
        let mut zero = row(LiveState::Waiting, 5, "c");
        zero.background = Some(BackgroundCounts::default());
        redact_for_non_loopback(&mut zero);
        assert!(zero.background.is_none());
    }

    #[test]
    fn beat_drops_term_when_the_terminal_surface_is_disabled() {
        let dir = crate::terminal::binding::TermDirectory::new();
        dir.replace([("abc123".to_string(), 4242)], 1_000_000);
        assert_eq!(verified_term(&dir, false, Some("abc123"), Some(4242)), None);
    }

    #[test]
    fn beat_drops_term_on_pid_mismatch() {
        let dir = crate::terminal::binding::TermDirectory::new();
        dir.replace([("abc123".to_string(), 4242)], 1_000_000);
        assert_eq!(verified_term(&dir, true, Some("abc123"), Some(9999)), None);
        assert_eq!(
            verified_term(&dir, true, Some("abc123"), Some(4242)),
            Some("abc123".to_string())
        );
        assert_eq!(verified_term(&dir, true, Some("abc123"), None), None);
    }

    #[test]
    fn beat_drops_a_term_the_runner_does_not_know() {
        let dir = crate::terminal::binding::TermDirectory::new();
        dir.replace([("other".to_string(), 4242)], 1_000_000);
        assert_eq!(verified_term(&dir, true, Some("abc123"), Some(4242)), None);
    }
    #[test]
    fn beat_drops_a_non_string_term_instead_of_400ing() {
        // `{"term": 123}` must deserialize (term is a `Value`) and the claim
        // extracts to `None` — the beat is accepted with no binding.
        let body: BeatBody = serde_json::from_value(serde_json::json!({
            "session_id": "s", "harness": "claude", "event": "start",
            "at": "2026-08-21T20:41:02Z", "term": 123,
        }))
        .expect("a non-string term must not reject deserialization");
        assert_eq!(body.term.as_ref().and_then(serde_json::Value::as_str), None);
        let dir = crate::terminal::binding::TermDirectory::new();
        dir.replace([("abc123".to_string(), 4242)], 1_000_000);
        assert_eq!(
            verified_term(
                &dir,
                true,
                body.term.as_ref().and_then(serde_json::Value::as_str),
                Some(4242)
            ),
            None
        );
    }

    #[test]
    fn malformed_runner_ok_never_replaces_the_directory() {
        // The success-only gate: None means the caller must skip replace.
        let dir = crate::terminal::binding::TermDirectory::new();
        dir.replace([("abc123".to_string(), 4242)], 1_000_000);
        assert!(parse_term_items(&serde_json::json!({"oops": 1})).is_none());
        assert_eq!(
            parse_term_items(&serde_json::json!([])),
            Some(Vec::new()),
            "valid empty array is Some (a real empty directory)"
        );
        assert_eq!(
            parse_term_items(&serde_json::json!({"terms": [{"id": "abc123", "pane_pid": 4242}]})),
            Some(vec![("abc123".to_string(), 4242)])
        );
        // …and the primed map still resolves since no replace ran.
        assert_eq!(dir.pane_pid("abc123"), Some(4242));
    }

    #[test]
    fn redact_for_non_loopback_keeps_a_valid_term_and_drops_a_malformed_one() {
        let mut ok = row(LiveState::Working, 10, "a");
        ok.term = Some("abc123".to_string());
        redact_for_non_loopback(&mut ok);
        assert_eq!(ok.term.as_deref(), Some("abc123"));
        for bad in ["Bad", "a b", "-x", &"a".repeat(33)] {
            let mut r = row(LiveState::Working, 10, "b");
            r.term = Some(bad.to_string());
            redact_for_non_loopback(&mut r);
            assert_eq!(r.term, None, "{bad:?} must be dropped");
        }
    }

    #[test]
    fn live_status_row_term_only_on_the_bound_row() {
        let reg = crate::live_registry::LiveRegistry::new();
        let now = 1_000_000;
        let mk = |sid: &str, term: Option<&str>, is_start: bool| {
            let r = crate::live_registry::LiveRow {
                session_id: sid.to_string(),
                harness: "claude".to_string(),
                holder: Holder::Agent,
                last_activity_unix: now,
                lease_secs: 900,
                host: None,
                pid: None,
                cwd: None,
                model: None,
                title: None,
                last_line: None,
                blocked: false,
                detail_reason: None,
                blocked_tool: None,
                blocked_since_unix: None,
                touched_unix: now,
                touches: std::collections::VecDeque::new(),
                tool_update: Default::default(),
                last_tool: None,
                background: None,
                background_known: false,
                term: term.map(str::to_string),
                term_bound_unix: None,
                claimed_since_unix: None,
                status: None,
                request: None,
                first_prompt: None,
                told: None,
                asks: Default::default(),
            };
            reg.record_beat_term(r, now, crate::live_registry::BlockEffect::Clear, is_start)
        };
        mk("main-1", Some("abc123"), true);
        // A second session claiming the same term on a prompt beat is dropped.
        let r = mk("sub-1", Some("abc123"), false);
        assert_eq!(r.row.term, None);
        // Winners derived the same way live_status does: only main-1 wins.
        assert_eq!(
            reg.session_for_term("abc123", now).unwrap().0.session_id,
            "main-1"
        );
        assert_eq!(
            reg.term_for_session("main-1", now).as_deref(),
            Some("abc123")
        );
        assert_eq!(reg.term_for_session("sub-1", now), None);
    }
}

#[cfg(test)]
mod live_follow_tests {
    use super::*;

    // Small smoke coverage lives here; the exhaustive tailer/resolver
    // behavior is pinned in `kb_core::sessions::tail`'s own test module —
    // this just confirms the route-layer glue (wire shape, loopback gate
    // wiring, wants_raw_flag) independently.

    #[test]
    fn wants_raw_flag_accepts_the_documented_grammar_only() {
        assert!(wants_raw_flag(&Some("1".to_string())));
        assert!(wants_raw_flag(&Some("true".to_string())));
        assert!(wants_raw_flag(&Some("on".to_string())));
        assert!(!wants_raw_flag(&Some("0".to_string())));
        assert!(!wants_raw_flag(&Some("false".to_string())));
        assert!(!wants_raw_flag(&None));
    }

    #[test]
    fn presence_response_serializes_with_the_documented_shape() {
        let body = PresenceResponse {
            enabled: true,
            live: vec![PresenceEntry {
                session_id: "sid-1".into(),
                mtime_unix: 100,
                bytes: 42,
                project_slug: "-home-user-project-kb".into(),
            }],
        };
        let v = serde_json::to_value(&body).unwrap();
        assert_eq!(v["enabled"], serde_json::json!(true));
        assert_eq!(v["live"][0]["session_id"], serde_json::json!("sid-1"));
        assert_eq!(
            v["live"][0]["project_slug"],
            serde_json::json!("-home-user-project-kb")
        );
    }

    #[test]
    fn scan_live_presence_finds_only_files_within_the_window() {
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path().join("-proj");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(proj.join("fresh.jsonl"), b"{}\n").unwrap();
        // A stale file, backdated past the window.
        let stale = proj.join("stale.jsonl");
        std::fs::write(&stale, b"{}\n").unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(10_000);
        let f = std::fs::OpenOptions::new()
            .write(true)
            .open(&stale)
            .unwrap();
        let _ = f.set_modified(old);

        let live = scan_live_presence(tmp.path(), 120);
        let sids: Vec<&str> = live.iter().map(|e| e.session_id.as_str()).collect();
        assert!(sids.contains(&"fresh"), "{sids:?}");
        assert!(!sids.contains(&"stale"), "{sids:?}");
    }

    #[test]
    fn build_live_delta_raw_mode_returns_decoded_lines_and_no_events() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("s.jsonl");
        std::fs::write(&p, b"{\"a\":1}\n{\"a\":2}\n").unwrap();
        let cache = crate::live_tail_cache::LiveTailCache::default();
        let resp = build_live_delta("sid-1", &p, 0, true, 120, None, &cache).unwrap();
        assert!(resp.events.is_none());
        assert_eq!(resp.raw_lines.unwrap().len(), 2);
        assert_eq!(resp.parse_failures, 0);
    }

    #[test]
    fn build_live_delta_raw_mode_swaps_inline_images() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("s.jsonl");
        // ~700 KiB of base64 (`A` decodes to zero bits) in one tool_result
        // image line: it exceeds the 512 KiB delta cap on its own.
        let data = "A".repeat(700 * 1024);
        let line = format!(
            r#"{{"type":"user","message":{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"toolu_1","content":[{{"type":"image","source":{{"type":"base64","media_type":"image/png","data":"{data}"}}}}]}}]}}}}"#
        );
        std::fs::write(&p, format!("{line}\n{{\"a\":1}}\n")).unwrap();
        let cache = crate::live_tail_cache::LiveTailCache::default();
        let resp = build_live_delta("sid-1", &p, 0, true, 120, None, &cache).unwrap();
        let raw = resp.raw_lines.unwrap();
        assert_eq!(raw.len(), 2);
        let total: usize = raw.iter().map(String::len).sum();
        assert!(total < 4096, "raw lines carry {total} bytes");
        assert!(raw[0].contains(r#""type":"ref""#));
        assert!(!raw[0].contains("AAAAAAAA"));
        // Offsets are source-file bytes, not the swapped text's length.
        assert_eq!(resp.next_from, resp.size);
        assert!(resp.size > 700 * 1024);
    }

    #[test]
    fn build_live_delta_interpreted_mode_bootstraps_on_a_cold_start() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("s.jsonl");
        std::fs::write(&p, b"not-json-at-all\n").unwrap();
        let cache = crate::live_tail_cache::LiveTailCache::default();
        let resp = build_live_delta("sid-1", &p, 0, false, 120, None, &cache).unwrap();
        // A cold bootstrap never replays events (LF-4: "the live view is a
        // tail window, not the full document" — the bootstrap only warms
        // the carry's join state).
        assert!(
            resp.events.as_ref().is_some_and(|v| v.is_empty()),
            "{:?}",
            resp.events
        );
        assert!(
            resp.next_from > 0,
            "bootstrap must advance past the seeded line"
        );
    }

    #[test]
    fn build_live_delta_incremental_hits_the_cache_and_emits_new_turns() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("s.jsonl");
        std::fs::write(&p, b"").unwrap();
        let cache = crate::live_tail_cache::LiveTailCache::default();

        // Seed a carry at offset 0 directly (as if a prior bootstrap landed
        // there with an empty file).
        cache.put(
            "sid-1",
            crate::live_tail_cache::file_inode(&std::fs::metadata(&p).unwrap()),
            0,
            kb_core::sessions::view::ViewCarry::default(),
        );

        // Append one user + one assistant record so a turn actually closes.
        let line1 = serde_json::json!({
            "type": "user",
            "uuid": "11111111-1111-1111-1111-111111111111",
            "timestamp": "2026-01-01T00:00:00Z",
            "message": {"role": "user", "content": "hello"}
        });
        let line2 = serde_json::json!({
            "type": "assistant",
            "uuid": "22222222-2222-2222-2222-222222222222",
            "timestamp": "2026-01-01T00:00:01Z",
            "message": {"role": "assistant", "content": [{"type": "text", "text": "hi"}]}
        });
        std::fs::write(&p, format!("{}\n{}\n", line1, line2)).unwrap();

        let resp = build_live_delta("sid-1", &p, 0, false, 120, None, &cache).unwrap();
        assert!(resp.next_from > 0);
        // At least the user turn must have closed (assistant may still be
        // "open" pending a later non-continuation record — either way this
        // must not error and must report SOME progress).
        assert!(resp.events.is_some());
    }

    /// QTEST-4 — seed the tail cache at offset N, truncate/rewrite the file
    /// shorter, then `build_live_delta` must surface `truncated_restart` and
    /// reboot the carry to a sane `next_from`.
    #[test]
    fn build_live_delta_truncated_restart_reboots_carry() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("s.jsonl");
        // Write a multi-line file so N is well above zero.
        let long = (0..20)
            .map(|i| format!(r#"{{"type":"user","uuid":"{i:032x}","message":{{"role":"user","content":"x{i}"}}}}"#))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        std::fs::write(&p, &long).unwrap();
        let size_n = std::fs::metadata(&p).unwrap().len();
        assert!(size_n > 0);

        let cache = crate::live_tail_cache::LiveTailCache::default();
        // Warm the cache at the end of the long file (as if a prior poll
        // advanced `next_from` to size).
        let cold = build_live_delta("sid-trunc", &p, 0, false, 120, None, &cache).unwrap();
        assert!(cold.next_from > 0);
        let from_n = cold.next_from;

        // Truncate + rewrite shorter under the same path (inode typically
        // preserved on Linux open/write truncate).
        std::fs::write(&p, b"{\"type\":\"user\",\"uuid\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"message\":{\"role\":\"user\",\"content\":\"short\"}}\n").unwrap();
        let new_size = std::fs::metadata(&p).unwrap().len();
        assert!(
            new_size < from_n,
            "rewrite must be shorter than prior offset"
        );

        let resp = build_live_delta("sid-trunc", &p, from_n, false, 120, None, &cache).unwrap();
        assert!(
            resp.truncated_restart,
            "truncate fallthrough must set truncated_restart; got {resp:?}"
        );
        // Carry rebooted: next_from is within the new file, not stuck at from_n.
        assert!(
            resp.next_from <= new_size,
            "next_from={} must be ≤ new size {new_size}",
            resp.next_from
        );
        assert!(
            resp.next_from > 0 || new_size == 0,
            "rebooted carry should advance past empty unless the file is empty"
        );
    }

    /// QTEST-11 — empty live dir → empty presence list.
    #[test]
    fn scan_live_presence_empty_dir_returns_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let live = scan_live_presence(tmp.path(), 120);
        assert!(live.is_empty(), "{live:?}");
    }

    /// QTEST-11 — multiple project slugs each contribute their own entries.
    #[test]
    fn scan_live_presence_aggregates_multiple_project_slugs() {
        let tmp = tempfile::tempdir().unwrap();
        for slug in ["-proj-a", "-proj-b"] {
            let proj = tmp.path().join(slug);
            std::fs::create_dir_all(&proj).unwrap();
            std::fs::write(proj.join("sid.jsonl"), b"{}\n").unwrap();
        }
        let live = scan_live_presence(tmp.path(), 120);
        let slugs: std::collections::BTreeSet<&str> =
            live.iter().map(|e| e.project_slug.as_str()).collect();
        assert_eq!(
            slugs,
            ["-proj-a", "-proj-b"].into_iter().collect(),
            "{live:?}"
        );
    }

    /// QTEST-11 — the global scan cap stops the walk after
    /// [`PRESENCE_SCAN_CAP`] directory entries (jsonl or not).
    #[test]
    fn scan_live_presence_respects_scan_cap() {
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path().join("-cap");
        std::fs::create_dir_all(&proj).unwrap();
        // Create more than the cap of tiny jsonl files — empty content is
        // enough; the cap counts directory entries, not bytes.
        let n = PRESENCE_SCAN_CAP + 64;
        for i in 0..n {
            std::fs::write(proj.join(format!("s{i}.jsonl")), b"{}\n").unwrap();
        }
        let live = scan_live_presence(tmp.path(), 120);
        assert!(
            live.len() <= PRESENCE_SCAN_CAP,
            "cap {PRESENCE_SCAN_CAP} exceeded: got {}",
            live.len()
        );
        // With every file fresh and jsonl, the walk should hit the cap and
        // return exactly that many (non-jsonl skips don't apply here).
        assert_eq!(live.len(), PRESENCE_SCAN_CAP);
    }
}

// --- W2/R11/C-16 — the by-artifact join -------------------------------------

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct ByArtifactResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub session: Option<SessionOut>,
    /// Whether `artifact_id` IS the session's newest capture (compare against
    /// `sessions_get(session_id)` — the SAME newest-capture subquery every
    /// other sessions read uses, invariant #11). `false` when a strictly
    /// newer capture superseded this artifact; always `false` when `session`
    /// is `None`.
    pub newest: bool,
}

/// `GET /api/sessions/by-artifact/{kb}/{artifact_id}` — the canonical
/// artifact→session join (`SessionsGetByArtifactIds`, #11), replacing the
/// SPA's old filename-regex `SessionSelfLink` sid recovery. Single-kb (no
/// fan-out — `kb` is in the path); 404 when the artifact is not a session
/// capture at all (a cheap, cacheable probe every reader-chrome load can
/// afford to make).
pub async fn by_artifact(
    State(state): State<Arc<KbHandles>>,
    Path((kb, artifact_id)): Path<(String, String)>,
) -> Response {
    let (kb_name, ctx) = match super::resolve_kb(&state, &kb) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let rows = ctx
        .storage
        .sessions_get_by_artifact_ids(vec![artifact_id.clone()])
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(kb = %kb_name, artifact_id = %artifact_id, error = %e, "sessions_get_by_artifact_ids failed");
            Vec::new()
        });
    let Some(row) = rows.into_iter().next() else {
        return error_to_problem_json(&kb_core::Error::NotFound(format!(
            "artifact {artifact_id} is not a session capture"
        )))
        .into_response();
    };
    let session_id = row.session_id.clone();
    let names = &state.session_names.seen();
    let mut session = SessionOut::named(kb_name.as_str(), row, names);
    session.memory_count = memories_of(&memory_counts(&state).await, &session_id);
    let newest = ctx
        .storage
        .sessions_get(session_id)
        .await
        .ok()
        .flatten()
        .map(|newest_row| newest_row.artifact_id == artifact_id)
        .unwrap_or(false);
    Json(ByArtifactResponse {
        session: Some(session),
        newest,
    })
    .into_response()
}

// --- W4/R8/ADD-2 — the grokclaude job join (`by-job`) -----------------------

/// Which side of the Claude Code ↔ grokclaude join this match came from.
/// `Driver` — a Claude Code session whose transcript INVOKED the job
/// (`parse_session_activity::extract_grok_job`'s Bash sniffer, live from W4).
/// `Child` — the grokclaude job's OWN capture recording the same ulid at
/// parse time (the grok-side adapter, W5) — the variant exists now so this
/// wire shape never has to change when W5 lands; nothing populates it yet.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum JobLinkRole {
    Driver,
    Child,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct JobLinkMatch {
    pub role: JobLinkRole,
    pub session_id: String,
    pub kb: String,
    pub artifact_id: String,
    pub display_name: String,
    pub started_at: i64,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct ByJobResponse {
    pub ulid: String,
    pub matches: Vec<JobLinkMatch>,
}

/// `GET /api/sessions/by-job/{ulid}` (memo R8/ADD-2) — the grokclaude job
/// join: every session whose transcript recorded a `session_research` row
/// `kind="grok_job"` `query=<ulid>` (today, exclusively the driver-side
/// sniffer — `kind_research::extract_grok_job`), fanned out per corpus (#28),
/// each hit resolved to its session's own newest capture (#11, matching the
/// `by_job`/`session_research_by_job` storage query's own newest-capture
/// scoping). Oldest-first (the driver session that STARTED the job usually
/// wants to sort first; a future multi-round job may accrue several).
/// Which side of a grokclaude job a matched session sits on. The capture
/// whose harness IS `grok` is the job's own transcript (its `grok_job` row
/// comes from the adapter-meta line, W5); any other harness DROVE the job
/// (its row comes from the W4 Bash sniffer). W4 shipped this hardcoded to
/// `Driver` ("child arrives in W5") and W5 added the rows without updating
/// the classification — fixed at the v0.31 milestone gate.
fn job_link_role(harness: &str) -> JobLinkRole {
    if harness == "grok" {
        JobLinkRole::Child
    } else {
        JobLinkRole::Driver
    }
}

pub async fn by_job(State(state): State<Arc<KbHandles>>, Path(ulid): Path<String>) -> Response {
    let ulid = ulid.trim().to_string();
    if ulid.is_empty() {
        return error_to_problem_json(&kb_core::Error::BadRequest("missing job ulid".into()))
            .into_response();
    }
    let ulid_ref = &ulid;
    let names = &state.session_names.seen();
    let mut futs: Vec<super::CorpusFut<'_, Vec<JobLinkMatch>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            let rows = ctx
                .storage
                .session_research_by_job(ulid_ref.clone())
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, ulid = %ulid_ref, error = %e, "session_research_by_job failed");
                    Vec::new()
                });
            // One `sessions_get_many` for the whole row set (PSRV-10) instead
            // of a per-row `sessions_get` — newest-capture already applied
            // inside both the research query and `sessions_get_many` (#11).
            let mut session_ids: Vec<String> =
                rows.iter().map(|r| r.session_id.clone()).collect();
            session_ids.sort();
            session_ids.dedup();
            let sessions = ctx
                .storage
                .sessions_get_many(session_ids)
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %kb_name, ulid = %ulid_ref, error = %e, "sessions_get_many failed in by_job");
                    Vec::new()
                });
            let by_sid: std::collections::HashMap<String, kb_core::storage::sqlite::SessionRow> =
                sessions
                    .into_iter()
                    .map(|r| (r.session_id.clone(), r))
                    .collect();
            let mut out = Vec::with_capacity(rows.len());
            for row in rows {
                let Some(session_row) = by_sid.get(&row.session_id).cloned() else {
                    continue;
                };
                let started_at = session_row.started_at;
                let session_id = session_row.session_id.clone();
                let role = job_link_role(&session_row.harness);
                let session = SessionOut::named(kb_name.as_str(), session_row, names);
                out.push(JobLinkMatch {
                    role,
                    session_id,
                    kb: kb_name.as_str().to_string(),
                    artifact_id: session.artifact_id,
                    display_name: session.display_name,
                    started_at,
                });
            }
            out
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let mut matches: Vec<JobLinkMatch> = super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
        .collect();
    matches.sort_by_key(|m| m.started_at);
    Json(ByJobResponse { ulid, matches }).into_response()
}

// --- the sessions of one kb terminal (`by-terminal`) -------------------------

/// How many captures per corpus the word of a terminal may match. A terminal
/// holds a handful of sessions; the rest of the room is for captures that only
/// quote the word and are dropped again.
const BY_TERMINAL_POOL: u32 = 200;

/// One session that ran in the terminal asked for.
#[derive(Debug, Serialize)]
pub struct TerminalSession {
    /// The newest captured part of a long session; any reader of a session id
    /// takes it.
    pub session_id: String,
    pub kb: String,
    pub artifact_id: String,
    pub display_name: String,
    pub harness: String,
    pub started_at: i64,
    pub ended_at: i64,
    /// The session that started this one. Shown, never sorted by (#11).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    /// A one-shot run (`claude -p`, `codex exec`, `omp -p`), not a session
    /// somebody was at.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub one_shot: bool,
}

#[derive(Debug, Serialize)]
pub struct ByTerminalResponse {
    pub term: String,
    /// One-shot runs last, else the last active one first.
    pub sessions: Vec<TerminalSession>,
    /// Corpora that could not be asked: without them an empty list is no "no".
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub degraded: Vec<crate::routes::context::DegradedLane>,
}

/// The order of [`ByTerminalResponse::sessions`]: the last active one first, one
/// entry per session, and one-shot runs behind all others: an agent starts them
/// in the terminal of the session somebody drives, and they inherit its id. The
/// parts of a long session are one session, one-shot only if all of them are.
fn rank_terminal_sessions(
    mut found: Vec<(Option<String>, TerminalSession)>,
) -> Vec<TerminalSession> {
    found.sort_by(|(_, a), (_, b)| {
        b.ended_at
            .cmp(&a.ended_at)
            .then_with(|| b.started_at.cmp(&a.started_at))
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    let mut at = HashMap::new();
    let mut sessions: Vec<TerminalSession> = Vec::new();
    for (whole, s) in found {
        match at.entry(whole.unwrap_or_else(|| s.session_id.clone())) {
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(sessions.len());
                sessions.push(s);
            }
            std::collections::hash_map::Entry::Occupied(e) => {
                sessions[*e.get()].one_shot &= s.one_shot;
            }
        }
    }
    // Stable, so the order by time holds on each side.
    sessions.sort_by_key(|s| s.one_shot);
    sessions
}

/// `GET /api/sessions/by-terminal/{term}` — the sessions whose newest capture
/// says it ran in this kb terminal, the last active one first and one-shot runs
/// last.
///
/// The full-text index names the candidates (`sessions::term_index_word`) and
/// the head of each capture file decides, so nothing is scanned and a transcript
/// that merely quotes the word is not an answer.
///
/// Behind the ordinary gate, not the terminal tier's: it reads captures, whose
/// sessions the same caller can list anyway, and it never asks the runner. It
/// does not say whether the terminal exists, runs or belongs to anybody. The id
/// in a capture is what the session's own environment said: good for finding a
/// session, never for deciding what a caller may do.
pub async fn by_terminal(
    State(state): State<Arc<KbHandles>>,
    Path(term): Path<String>,
) -> Response {
    if !kb_core::filestore::valid_term_id(&term) {
        return error_to_problem_json(&kb_core::Error::BadRequest("not a terminal id".into()))
            .into_response();
    }
    let (sessions, degraded) = sessions_of_terminal(&state, &term, None).await;
    Json(ByTerminalResponse {
        term,
        sessions,
        degraded,
    })
    .into_response()
}

/// The answer of [`by_terminal`] for a valid `term`, and the corpora that did
/// not give theirs by `deadline`.
pub(crate) async fn sessions_of_terminal(
    state: &KbHandles,
    term: &str,
    deadline: Option<std::time::Instant>,
) -> (
    Vec<TerminalSession>,
    Vec<crate::routes::context::DegradedLane>,
) {
    use crate::routes::context::{classify_query_error, within_deadline, QueryErrorClass};
    let corpora = state
        .corpora_holding(
            state.kbs.iter().collect(),
            kb_core::storage::lance::RowFilter::Transcripts,
            deadline,
        )
        .await;
    // Named so the fan-out future type stays under `clippy::type_complexity`.
    type Found = Result<Vec<(Option<String>, TerminalSession)>, QueryErrorClass>;
    let names = &state.session_names.seen();
    let mut futs: Vec<super::CorpusFut<'_, (String, Found)>> = Vec::new();
    for &(kb_name, ctx, filter) in &corpora {
        futs.push(Box::pin(async move {
            let read = terminal_sessions_of(kb_name.as_str(), ctx, filter, term, names);
            let found = match within_deadline(deadline, read).await {
                Ok(Ok(rows)) => Ok(rows),
                Ok(Err(e)) => {
                    // Without the error's own text: it can quote what was asked.
                    let class = classify_query_error(&e.to_string());
                    tracing::warn!(kb = %kb_name, ?class, "by_terminal failed");
                    Err(class)
                }
                Err(()) => Err(QueryErrorClass::Timeout),
            };
            (kb_name.as_str().to_string(), found)
        }));
    }
    let (mut found, mut degraded) = (Vec::new(), Vec::new());
    for (kb, answer) in super::buffered_join(futs, state.fanout_cap).await {
        match answer {
            Ok(rows) => found.extend(rows),
            Err(class) => degraded.push(crate::routes::context::degraded_of(
                &kb,
                "by_terminal",
                class,
            )),
        }
    }
    (rank_terminal_sessions(found), degraded)
}

/// The part of [`by_terminal`] for one corpus, each session with the id of the
/// whole it is a part of.
async fn terminal_sessions_of(
    kb: &str,
    ctx: &crate::state::KbContext,
    filter: kb_core::storage::lance::RowFilter,
    term: &str,
    names: &GivenNames,
) -> kb_core::Result<Vec<(Option<String>, TerminalSession)>> {
    ctx.storage.ensure_fts_index().await?;
    let word = kb_core::sessions::term_index_word(term);
    let hits: Vec<String> = ctx
        .storage
        .bm25_query_in(word, BY_TERMINAL_POOL, false, filter)
        .await?
        .into_iter()
        .map(|d| d.id)
        .collect();
    if hits.is_empty() {
        return Ok(Vec::new());
    }
    let mut session_ids: Vec<String> = ctx
        .storage
        .sessions_get_by_artifact_ids(hits)
        .await?
        .into_iter()
        .map(|r| r.session_id)
        .collect();
    session_ids.sort();
    session_ids.dedup();
    // The newest capture of each speaks for it (#11).
    let rows = ctx.storage.sessions_get_many(session_ids).await?;
    let root = ctx.source_path.clone();
    let term = term.to_string();
    let rows = tokio::task::spawn_blocking(move || {
        rows.into_iter()
            .filter_map(|r| {
                let file = root.join(&r.source_relative);
                (kb_core::sessions::capture_file_term(&file).as_deref() == Some(term.as_str()))
                    .then(|| (kb_core::sessions::capture_file_one_shot(&file), r))
            })
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|e| kb_core::Error::Internal(anyhow::anyhow!("capture heads: {e}")))?;
    Ok(rows
        .into_iter()
        .map(|(one_shot, row)| {
            let whole = row.segment_of.clone();
            let harness = row.harness.clone();
            let parent_session_id = row.parent_session_id.clone();
            let out = SessionOut::named(kb, row, names);
            let session = TerminalSession {
                session_id: out.session_id,
                kb: out.kb,
                artifact_id: out.artifact_id,
                display_name: out.display_name,
                harness,
                started_at: out.started_at,
                ended_at: out.ended_at,
                parent_session_id,
                one_shot,
            };
            (whole, session)
        })
        .collect())
}

#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "SessionReadingRow")
)]
#[derive(Debug, Serialize)]
pub struct ReadingRow {
    pub kb: String,
    pub artifact_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub source_relative: Option<String>,
    /// When the human opened the artifact (unix seconds), within the
    /// session's [started_at, ended_at] window.
    pub opened_at: i64,
    /// Furthest scroll % reached (RP-track), absent when no capture.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub read_pct: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub last_section: Option<String>,
}

#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "SessionReadingsResponse")
)]
#[derive(Debug, Serialize)]
pub struct ReadingsResponse {
    pub readings: Vec<ReadingRow>,
}

/// Artifacts and when each was opened: `(artifact id, opened at)`.
pub(crate) type Opens = Vec<(String, i64)>;

/// The artifacts of `rows` (newest open first), each once with its newest open.
pub(crate) fn newest_opens(rows: Vec<kb_core::storage::sqlite::HistoryRow>) -> Opens {
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    rows.into_iter()
        .filter_map(|row| Some((row.artifact_id?, row.started_at_unix)))
        .filter(|(artifact_id, _)| seen.insert(artifact_id.clone()))
        .collect()
}

/// One corpus's `opens` as reading rows, in the order given: titles and
/// reading progress in one lookup each. An artifact that is gone, or a lookup
/// that fails, keeps the row without those fields.
pub(crate) async fn resolve_readings(
    ctx: &crate::state::KbContext,
    kb: &kb_core::types::KbName,
    opens: Opens,
    operator: &str,
) -> Vec<ReadingRow> {
    if opens.is_empty() {
        return Vec::new();
    }
    let ids: Vec<String> = opens.iter().map(|(id, _)| id.clone()).collect();
    let progress = async {
        if !ctx.reading_progress {
            return HashMap::new();
        }
        ctx.storage
            .reading_latest_for_ids(ids.clone(), operator.to_string())
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(kb = %kb, error = %e, "reading_latest_for_ids failed for readings");
                HashMap::new()
            })
    };
    let (docs, mut progress) = tokio::join!(ctx.storage.get_by_ids(ids.clone()), progress);
    let mut docs: HashMap<String, (String, String)> = docs
        .unwrap_or_else(|e| {
            tracing::warn!(kb = %kb, error = %e, "get_by_ids failed for readings");
            Vec::new()
        })
        .into_iter()
        .map(|d| {
            let source_relative = kb_core::paths::doc_rel_path(&d.path, &ctx.source_path);
            (d.id, (d.title, source_relative))
        })
        .collect();
    opens
        .into_iter()
        .map(|(artifact_id, opened_at)| {
            let (title, source_relative) = docs.remove(&artifact_id).unzip();
            let (read_pct, last_section) = match progress.remove(&artifact_id) {
                Some((pct, last, _)) => (Some(pct), last),
                None => (None, None),
            };
            ReadingRow {
                kb: kb.as_str().to_string(),
                artifact_id,
                title,
                source_relative,
                opened_at,
                read_pct,
                last_section,
            }
        })
        .collect()
}

/// `GET /api/sessions/{session_id}/readings` — what the HUMAN read in the SPA
/// during the session's time window, the read-counterpart to `/touches`
/// (which is what the AGENT *referenced* in the transcript — a different
/// actor and a different source). Fans out `history_opens_in_window` across
/// every kb, enriches with title + reading %, dedups `(kb, artifact_id)`
/// keeping the newest, and returns newest-first. NOTE: `ended_at` is the
/// transcript's capture mtime, so the window is "session start → capture",
/// not a precise session end.
pub async fn readings(
    State(state): State<Arc<KbHandles>>,
    Path(session_id): Path<String>,
) -> impl IntoResponse {
    let Some(session) = find_session(&state, &session_id).await else {
        return error_to_problem_json(&kb_core::Error::NotFound(format!("session {session_id}")));
    };
    let (from, to) = (session.started_at, session.ended_at);
    // FF-D — fan out per kb; the (kb, artifact_id) dedup is per-corpus (kb is
    // constant within a corpus), so each future dedups its own opens by
    // artifact_id and the fold concatenates in BTreeMap order before the sort.
    // v0.34 Y1 — UNCHANGED all-users by design (narrates team reading).
    // Opens are not filtered by user; rollup enrichment uses the configured
    // operator as a display default for read% (not per-request Identity).
    let operator = state.operator_user().to_string();
    let mut futs: Vec<super::CorpusFut<'_, Vec<ReadingRow>>> = Vec::new();
    for (kb_name, ctx) in state.kbs.iter() {
        let operator = operator.clone();
        futs.push(Box::pin(async move {
            let opens = match ctx.storage.history_opens_in_window(from, to, 500).await {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!(kb = %kb_name, error = %e, "history_opens_in_window failed");
                    return Vec::new();
                }
            };
            resolve_readings(ctx, kb_name, newest_opens(opens), &operator).await
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let mut rows: Vec<ReadingRow> = super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
        .collect();
    rows.sort_by_key(|b| std::cmp::Reverse(b.opened_at));
    Json(ReadingsResponse { readings: rows }).into_response()
}

// --- helpers ---------------------------------------------------------------

/// One corpus's curated memories per session id.
type SessionCounts = Arc<HashMap<String, u64>>;

/// How many curated memories each session has, one map per corpus that holds
/// documents, in `kbs` order (#28). Answered from memory while a corpus is
/// unchanged. Transcripts are never counted, so a corpus of nothing else is not
/// asked. A corpus that errors is left out: its documents count 0.
async fn memory_counts(state: &Arc<KbHandles>) -> Vec<SessionCounts> {
    let corpora = state
        .corpora_holding(
            state.kbs.iter().collect(),
            kb_core::storage::lance::RowFilter::Documents,
            None,
        )
        .await;
    let mut futs: Vec<super::CorpusFut<'_, Option<SessionCounts>>> = Vec::new();
    for (kb_name, ctx, _) in corpora {
        futs.push(Box::pin(async move {
            match ctx.storage.memory_counts_by_session().await {
                Ok(counts) => Some(counts),
                Err(e) => {
                    tracing::warn!(kb = %kb_name, error = %e, "memory_counts_by_session failed");
                    None
                }
            }
        }));
    }
    super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
        .collect()
}

/// `session_id`'s total over the corpora of [`memory_counts`].
fn memories_of(counts: &[SessionCounts], session_id: &str) -> u64 {
    counts.iter().filter_map(|m| m.get(session_id)).sum()
}

/// R7 — the query text for `recollect --similar-to`: the source session's
/// indexed digest excerpt (`DocSummary.summary`, populated by R1 with
/// `session_digest_excerpt`). Resolved from the session's owning corpus
/// (`sessions_get` → `artifact_id` → `get_by_id(...).summary`), so it's the
/// exact representation the index matches against — no transcript re-read
/// (#27), deterministic + LLM-free (#10). `None` when no corpus holds the
/// session or its row carries no digest summary.
async fn resolve_session_digest_query(state: &Arc<KbHandles>, session_id: &str) -> Option<String> {
    let mut futs: Vec<super::CorpusFut<'_, Option<String>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            let row = match ctx.storage.sessions_get(session_id.to_string()).await {
                Ok(Some(r)) => r,
                Ok(None) => return None,
                Err(e) => {
                    tracing::warn!(kb = %kb_name, session_id, error = %e, "sessions_get failed");
                    return None;
                }
            };
            match ctx.storage.get_by_id(row.artifact_id.clone()).await {
                Ok(Some(doc)) => doc.summary,
                _ => None,
            }
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
        .next()
}

/// Look up the enrichment row for a session id, scanning every kb.
/// Returns the first match (by BTreeMap order, then by sqlite's
/// `sessions_get` tiebreak). Skips kbs that don't carry the row;
/// returns `None` only when every kb has been checked and none
/// matched.
/// Locate a session by id across all corpora WITHOUT the memory-count
/// fan-out. The reverse endpoint (`artifact_sessions`) calls this once per
/// touching session, so paying the second count fan-out per session (whose
/// result it then discards) would be pure waste.
pub(crate) async fn lookup_session(state: &Arc<KbHandles>, session_id: &str) -> Option<SessionOut> {
    // FF-D — fan out the lookup; take the first match in BTreeMap order (same
    // as the serial scan). `title` is the persisted V0017 column now (no lance
    // read); the non-owning corpora return None early.
    let names = &state.session_names.seen();
    let mut futs: Vec<super::CorpusFut<'_, Option<SessionOut>>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            let row = match ctx.storage.sessions_get(session_id.to_string()).await {
                Ok(Some(r)) => r,
                // Either no row in this kb (Ok(None)) or a transient
                // lookup error — skip this corpus either way.
                Ok(None) => return None,
                Err(e) => {
                    tracing::warn!(
                        kb = %kb_name,
                        session_id = %session_id,
                        error = %e,
                        "sessions_get failed",
                    );
                    return None;
                }
            };
            Some(SessionOut::named(kb_name.as_str(), row, names))
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
        .next()
}

/// Locate a session AND fill its `memory_count` (the cross-kb count fan-out).
/// Used by the single-session detail routes where the count is surfaced.
pub(crate) async fn find_session(state: &Arc<KbHandles>, session_id: &str) -> Option<SessionOut> {
    let mut found = lookup_session(state, session_id).await;
    if let Some(so) = found.as_mut() {
        so.memory_count = memories_of(&memory_counts(state).await, &so.session_id);
    }
    found
}

#[cfg(test)]
mod replay_tests {
    use super::*;
    use kb_core::sessions::replay::{ReplayBeat, ReplayKind};

    fn beat(seq: usize, kind: ReplayKind, path: Option<&str>) -> ReplayBeat {
        ReplayBeat {
            seq,
            ts_unix: 1_000 + seq as i64,
            delta_secs: if seq == 0 { 0 } else { 1 },
            kind,
            detail: format!("d{seq}"),
            path: path.map(|p| p.to_string()),
            line_range: None,
            snippet: None,
            count: 1,
            turn: None,
        }
    }

    fn out(seq: usize, artifact: Option<&str>) -> ReplayBeatOut {
        ReplayBeatOut {
            beat: beat(seq, ReplayKind::Read, Some("/p/a.html")),
            kb: artifact.map(|_| "docs".to_string()),
            artifact_id: artifact.map(|a| a.to_string()),
            source_relative: artifact.map(|_| "a.html".to_string()),
            heading_slug: None,
        }
    }

    #[test]
    fn no_filters_returns_everything() {
        let beats = vec![out(0, Some("aaa")), out(1, None), out(2, Some("bbb"))];
        let (w, matched, window) = filter_replay_beats(&beats, None, 0, usize::MAX);
        assert_eq!(w.len(), 3);
        assert_eq!(matched, 3);
        assert_eq!(window.from_seq, 0);
        assert_eq!(window.returned, 3);
        assert_eq!(window.total, 3);
    }

    #[test]
    fn artifact_filter_keeps_only_that_artifact() {
        let beats = vec![
            out(0, Some("aaa")),
            out(1, None),
            out(2, Some("bbb")),
            out(3, Some("aaa")),
        ];
        let (w, matched, _window) = filter_replay_beats(&beats, Some("aaa"), 0, usize::MAX);
        assert_eq!(matched, 2);
        assert_eq!(
            w.iter().map(|b| b.beat.seq).collect::<Vec<_>>(),
            vec![0, 3],
            "transcript order is preserved through the filter"
        );
    }

    /// An unresolved beat (out-of-corpus path) is never matched by
    /// `?artifact=`, but it is also never dropped from an unfiltered timeline.
    #[test]
    fn unresolved_beats_survive_but_never_match_an_artifact_filter() {
        let beats = vec![out(0, None), out(1, Some("aaa"))];
        let (all, _, _) = filter_replay_beats(&beats, None, 0, usize::MAX);
        assert_eq!(all.len(), 2);
        let (w, matched, _window) = filter_replay_beats(&beats, Some("aaa"), 0, usize::MAX);
        assert_eq!(matched, 1);
        assert_eq!(w[0].beat.seq, 1);
    }

    #[test]
    fn limit_windows_after_the_artifact_filter_and_matched_stays_honest() {
        let beats = vec![
            out(0, Some("aaa")),
            out(1, Some("bbb")),
            out(2, Some("aaa")),
        ];
        let (w, matched, window) = filter_replay_beats(&beats, Some("aaa"), 0, 1);
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].beat.seq, 0);
        assert_eq!(
            matched, 2,
            "matched counts pre-limit, so a window is visible as a window"
        );
        assert_eq!(window.returned, 1);
        assert_eq!(window.total, 2);
    }

    #[test]
    fn limit_zero_returns_no_beats_but_still_reports_matched() {
        let beats = vec![out(0, Some("aaa"))];
        let (w, matched, window) = filter_replay_beats(&beats, None, 0, 0);
        assert!(w.is_empty());
        assert_eq!(matched, 1);
        assert_eq!(window.returned, 0);
    }

    /// R7/S6 — `from_seq` slices AFTER the artifact filter but BEFORE limit:
    /// the serve-window offset into the matched set.
    #[test]
    fn from_seq_offsets_into_the_matched_set() {
        let beats = vec![
            out(0, Some("aaa")),
            out(1, Some("aaa")),
            out(2, Some("aaa")),
            out(3, Some("aaa")),
        ];
        let (w, matched, window) = filter_replay_beats(&beats, Some("aaa"), 2, usize::MAX);
        assert_eq!(w.iter().map(|b| b.beat.seq).collect::<Vec<_>>(), vec![2, 3]);
        assert_eq!(matched, 4);
        assert_eq!(window.from_seq, 2);
        assert_eq!(window.returned, 2);
        assert_eq!(window.total, 4);
    }

    /// The cache-key discriminator must be stable AND distinct per posture —
    /// invariant #4 leans on it (see `crate::replay_cache`).
    #[test]
    fn scrub_tag_is_stable_and_posture_distinct() {
        use kb_core::session_scrub::ScrubOptions;
        let none = ScrubOptions::default();
        let secrets = ScrubOptions::secrets_only();
        let all = ScrubOptions {
            secrets: true,
            paths: true,
            entropy: true,
        };
        assert_eq!(scrub_tag(&none), "");
        assert_eq!(scrub_tag(&secrets), "s");
        assert_eq!(scrub_tag(&all), "spe");
        assert_ne!(scrub_tag(&none), scrub_tag(&secrets));
        assert_eq!(
            scrub_tag(&secrets),
            scrub_tag(&ScrubOptions::secrets_only())
        );
    }

    #[test]
    fn job_link_role_classifies_by_harness() {
        // The grok-harness capture IS the job (child); everything else —
        // claude, codex, opencode, or any future harness — drove it.
        assert_eq!(job_link_role("grok"), JobLinkRole::Child);
        assert_eq!(job_link_role("claude"), JobLinkRole::Driver);
        assert_eq!(job_link_role("codex"), JobLinkRole::Driver);
        assert_eq!(job_link_role("opencode"), JobLinkRole::Driver);
    }
}

// ---------------------------------------------------------------------------
// v0.46 SEG-A — segmented capture, read side (pure halves)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod seg1_tests {
    use super::*;
    use kb_core::storage::sqlite::{SegmentPart, SessionRow};

    fn part(sid: &str, idx: i64, of: Option<&str>) -> SegmentPart {
        SegmentPart {
            session_id: sid.into(),
            artifact_id: format!("a-{sid}"),
            idx,
            started_at: idx * 100,
            ended_at: idx * 100 + 50,
            segment_of: of.map(String::from),
        }
    }

    fn chain() -> Vec<SegmentPart> {
        vec![
            part("raw", 1, None),
            part("raw-p02", 2, Some("raw")),
            part("raw-p03", 3, Some("raw")),
        ]
    }

    #[test]
    fn widen_covers_the_whole_chain_for_the_raw_id_only() {
        let c = chain();
        assert_eq!(widen_session_ids("raw", &c), ["raw", "raw-p02", "raw-p03"]);
        // A part asked by its own id reads just itself: nothing leaks sideways.
        assert_eq!(widen_session_ids("raw-p02", &c), ["raw-p02"]);
        // Ordinary session, or an id no capture holds: exactly itself.
        assert_eq!(
            widen_session_ids("solo", &[part("solo", 1, None)]),
            ["solo"]
        );
        assert_eq!(widen_session_ids("ghost", &[]), ["ghost"]);
        // The raw id of a chain whose part 1 is gone (re-plan in flight) still
        // widens to the parts that remain.
        let orphaned = vec![
            part("raw-p02", 2, Some("raw")),
            part("raw-p03", 3, Some("raw")),
        ];
        assert_eq!(
            widen_session_ids("raw", &orphaned),
            ["raw", "raw-p02", "raw-p03"]
        );
    }

    #[test]
    fn segment_links_name_prev_and_next_and_skip_ordinary_sessions() {
        let c = chain();
        let mid = segment_links("raw-p02", &c).unwrap();
        assert_eq!(
            (mid.of.as_str(), mid.idx, mid.count),
            ("raw", 2, 3),
            "{mid:?}"
        );
        assert_eq!(mid.prev.as_deref(), Some("raw"));
        assert_eq!(mid.next.as_deref(), Some("raw-p03"));
        let head = segment_links("raw", &c).unwrap();
        assert_eq!(
            (head.of.as_str(), head.idx, head.prev.clone()),
            ("raw", 1, None)
        );
        assert_eq!(head.next.as_deref(), Some("raw-p02"));
        let last = segment_links("raw-p03", &c).unwrap();
        assert_eq!(last.next, None);
        assert_eq!(segment_links("solo", &[part("solo", 1, None)]), None);
        assert_eq!(segment_links("ghost", &c), None);
        // A lone part (its siblings not captured yet) still names its chain.
        let lone = segment_links("raw-p02", &[part("raw-p02", 2, Some("raw"))]).unwrap();
        assert_eq!((lone.of.as_str(), lone.count, lone.prev), ("raw", 1, None));
    }

    fn out(sid: &str, of: Option<&str>, idx: Option<i64>) -> SessionOut {
        SessionOut::from_row(
            "k",
            SessionRow {
                session_id: sid.into(),
                segment_of: of.map(String::from),
                segment_idx: idx,
                ..Default::default()
            },
        )
    }

    #[test]
    fn segment_counts_leave_ordinary_sessions_byte_identical() {
        let mut rows = vec![
            out("raw", None, None),
            out("raw-p02", Some("raw"), Some(2)),
            out("solo", None, None),
        ];
        let counts: HashMap<String, u32> = [("raw".to_string(), 3), ("solo".to_string(), 1)].into();
        apply_segment_counts(&mut rows, &counts);
        assert_eq!(
            (rows[0].segment_idx, rows[0].segment_count),
            (Some(1), Some(3))
        );
        assert_eq!(
            rows[0].segment_of, None,
            "part 1 is never given a segment_of"
        );
        assert_eq!(
            (rows[1].segment_idx, rows[1].segment_count),
            (Some(2), Some(3))
        );
        assert_eq!(rows[1].segment_of.as_deref(), Some("raw"));
        let solo = serde_json::to_value(&rows[2]).unwrap();
        for key in ["segment_of", "segment_idx", "segment_count"] {
            assert!(
                solo.get(key).is_none(),
                "{key} must not serialise for an ordinary session"
            );
        }
        // A chain whose count read failed (empty map) keeps a continuation
        // part honest rather than inventing a count.
        let mut lone = vec![out("raw-p02", Some("raw"), Some(2))];
        apply_segment_counts(&mut lone, &HashMap::new());
        assert_eq!(lone[0].segment_count, Some(1));
    }

    #[test]
    fn collapse_grammar_is_closed() {
        assert!(!parse_collapse(None).unwrap());
        assert!(!parse_collapse(Some("")).unwrap());
        assert!(!parse_collapse(Some("none")).unwrap());
        assert!(parse_collapse(Some("logical")).unwrap());
        assert_eq!(
            parse_collapse(Some("everything")).unwrap_err().status(),
            axum::http::StatusCode::BAD_REQUEST
        );
    }

    fn row(sid: &str, of: Option<&str>, idx: Option<i64>, started: i64, ended: i64) -> SessionRow {
        SessionRow {
            artifact_id: format!("art-{sid}"),
            session_id: sid.into(),
            segment_of: of.map(String::from),
            segment_idx: idx,
            started_at: started,
            ended_at: ended,
            harness: "omp".into(),
            ..Default::default()
        }
    }

    #[test]
    fn session_row_resume_is_the_shared_table_for_every_harness() {
        for h in kb_core::sessions::HARNESSES {
            let out = SessionOut::from_row(
                "k",
                SessionRow {
                    session_id: "sid-1".into(),
                    harness: h.into(),
                    cwd: Some("/w/x".into()),
                    ..Default::default()
                },
            );
            assert_eq!(out.resume, resume_command(h, "sid-1", Some("/w/x")));
            assert!(!out.resume.contains("not resumable"), "{h}: {}", out.resume);
            if h == "grok" {
                assert_eq!(out.resume, "grok -r sid-1 --cwd /w/x");
            }
            if h == "omp" {
                assert_eq!(out.resume, "omp -r sid-1");
            }
        }
        let d = SessionOut::from_row(
            "k",
            SessionRow {
                session_id: "sid-1".into(),
                ..Default::default()
            },
        );
        assert_eq!(d.resume, "claude -r sid-1");
    }

    #[test]
    fn a_row_has_the_given_name_of_its_whole_session() {
        let names = GivenNames::test(&[("raw", "Garden plan")]);
        let of = |sid: &str, part_of: Option<&str>| {
            let row = SessionRow {
                session_id: sid.into(),
                segment_of: part_of.map(str::to_string),
                title: Some("set by the program".into()),
                ..Default::default()
            };
            let out = SessionOut::named("k", row, &names);
            assert_eq!(out.title.as_deref(), Some(out.display_name.as_str()));
            (out.display_name, out.given_name)
        };
        let given = ("Garden plan".to_string(), Some("Garden plan".to_string()));
        assert_eq!(of("raw", None), given);
        assert_eq!(of("raw-p02", Some("raw")), given);
        assert_eq!(of("other", None), ("set by the program".into(), None));
    }

    #[test]
    fn session_row_resume_of_a_segment_part_uses_the_raw_id_tier0_reports() {
        let part = SessionRow {
            session_id: "raw-p02".into(),
            segment_of: Some("raw".into()),
            segment_idx: Some(2),
            harness: "omp".into(),
            ..Default::default()
        };
        let out = SessionOut::from_row("k", part.clone());
        assert_eq!(out.resume, "omp -r raw");
        let t0 = group_tier0_rows(vec![part]);
        assert_eq!(
            out.resume,
            resume_command(&t0[0].harness, &t0[0].session_id, t0[0].cwd.as_deref())
        );
    }

    /// The live-status Tier-0 rebuild groups a chain's parts into ONE row under
    /// the raw id (the id the hook beats under and `resume` needs), taking the
    /// part with the latest activity; unsegmented rows pass through unchanged
    /// in their original order.
    #[test]
    fn tier0_rebuild_groups_a_chain_and_takes_the_latest_activity() {
        let rows = vec![
            row("solo", None, None, 900, 950),
            row("raw-p03", Some("raw"), Some(3), 800, 880),
            row("raw", None, None, 100, 200),
            row("raw-p02", Some("raw"), Some(2), 400, 500),
        ];
        let got = group_tier0_rows(rows.clone());
        let ids: Vec<&str> = got.iter().map(|r| r.session_id.as_str()).collect();
        assert_eq!(
            ids,
            ["solo", "raw"],
            "one row per logical session, first-seen order"
        );
        let chain = &got[1];
        assert_eq!(
            chain.artifact_id, "art-raw-p03",
            "the part with max(ended_at)"
        );
        assert_eq!(chain.ended_at, 880);
        assert_eq!((chain.segment_of.clone(), chain.segment_idx), (None, None));
        // Identity when nothing is segmented.
        let plain = vec![row("a", None, None, 1, 2), row("b", None, None, 3, 4)];
        let same = group_tier0_rows(plain.clone());
        assert_eq!(
            same.iter()
                .map(|r| r.artifact_id.clone())
                .collect::<Vec<_>>(),
            plain
                .iter()
                .map(|r| r.artifact_id.clone())
                .collect::<Vec<_>>()
        );
        // A registry entry for the RAW id now suppresses the chain's parts too
        // (the Tier-0 filter compares the grouped id against the registry).
        let known: std::collections::HashSet<String> = ["raw".to_string()].into();
        let remaining: Vec<String> = group_tier0_rows(rows)
            .into_iter()
            .filter(|r| !known.contains(&r.session_id))
            .map(|r| r.session_id)
            .collect();
        assert_eq!(remaining, ["solo"]);
    }

    /// Reading only the activity window yields exactly the rows, in exactly
    /// the order, that listing every session and filtering by age does.
    #[test]
    fn tier0_window_read_equals_listing_everything_and_filtering_by_age() {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = kb_core::storage::sqlite::Db::open(&tmp.path().join("index.db")).unwrap();
        let now = 1_700_000_000i64;
        let window = kb_core::sessions::ACTIVE_WINDOW_SECS;
        for r in [
            row("inside", None, None, now - 5_000, now - 10),
            row("edge", None, None, now - 5_000, now - window),
            row("outside", None, None, now - 5_000, now - window - 1),
            // An end that precedes its start: the start is the activity.
            row("clock", None, None, now - 30, now - window - 100),
            // Same start and same end: the artifact id decides the order.
            row("tie-b", None, None, now - 100, now - 50),
            row("tie-a", None, None, now - 100, now - 50),
            // A chain whose first part ended long ago.
            row("raw", None, None, now - 9_000, now - 8_000),
            row("raw-p02", Some("raw"), Some(2), now - 7_900, now - 20),
            // The stale capture ends inside the window, the newest does not.
            SessionRow {
                artifact_id: "art-multi-old".into(),
                ..row("multi", None, None, now - 4_000, now - 40)
            },
            row("multi", None, None, now - 3_000, now - 2_000),
        ] {
            db.sessions_upsert(&r).unwrap();
        }

        let everything = db
            .sessions_list(500, None, None, None, None, &Default::default(), &[], &[])
            .unwrap();
        assert_eq!(everything.len(), 9, "one row per captured session");
        let filtered: Vec<SessionRow> = group_tier0_rows(everything)
            .into_iter()
            .filter(|r| now - r.started_at.max(r.ended_at) <= window)
            .collect();
        let windowed = tier0_rows(
            db.sessions_active_since(tier0_since(now), TIER0_SCAN_LIMIT)
                .unwrap(),
        );
        assert_eq!(windowed, filtered);
        let ids: Vec<&str> = windowed.iter().map(|r| r.session_id.as_str()).collect();
        assert_eq!(ids, ["clock", "tie-a", "tie-b", "edge", "inside", "raw"]);
    }

    /// Recall coverage: turn sums add across parts, a SESSION counts once, and
    /// a live raw id excludes every part (the registry only knows the raw id).
    #[test]
    fn recall_coverage_counts_a_chain_once_and_excludes_it_when_live() {
        use kb_core::storage::sqlite::RecallCoverageRow;
        let r = |sid: &str, logical: &str, u: u64, l: u64, x: u64| RecallCoverageRow {
            session_id: sid.into(),
            logical_id: logical.into(),
            is_subagent: false,
            harness: "omp".into(),
            user_turns: u,
            landed_turns: l,
            lost_turns: x,
        };
        let rows = vec![
            r("raw", "raw", 10, 5, 1),
            r("raw-p02", "raw", 10, 3, 0),
            r("raw-p03", "raw", 4, 1, 0),
            r("solo", "solo", 6, 6, 0),
        ];
        let none = std::collections::HashSet::new();
        let (hs, total, excluded) = aggregate_recall_coverage(&rows, &none);
        assert_eq!(excluded, 0);
        assert_eq!(
            hs[0],
            coverage_entry("omp", [2, 30, 15, 1, 0]),
            "2 sessions, summed turns"
        );
        assert_eq!(total, coverage_entry("all", [2, 30, 15, 1, 0]));
        let live: std::collections::HashSet<String> = ["raw".to_string()].into();
        let (hs, _, excluded) = aggregate_recall_coverage(&rows, &live);
        assert_eq!(excluded, 1, "the chain is ONE excluded session");
        assert_eq!(hs[0], coverage_entry("omp", [1, 6, 6, 0, 0]));
        // Head row outside the window: the surviving continuation still counts
        // as the chain exactly once.
        let tail_only = vec![r("raw-p02", "raw", 10, 3, 0), r("raw-p03", "raw", 4, 1, 0)];
        let (hs, _, _) = aggregate_recall_coverage(&tail_only, &none);
        assert_eq!(hs[0], coverage_entry("omp", [1, 14, 4, 0, 0]));
    }

    #[test]
    fn memories_from_widens_a_head_artifact_to_every_part_artifact() {
        let c = chain();
        assert_eq!(
            widen_artifact_ids("a-raw", "raw", &c),
            ["a-raw", "a-raw-p02", "a-raw-p03"]
        );
        // A part's own artifact reads only itself.
        assert_eq!(
            widen_artifact_ids("a-raw-p02", "raw-p02", &c),
            ["a-raw-p02"]
        );
        // An ordinary session's artifact, or a chain read that failed: itself.
        assert_eq!(
            widen_artifact_ids("a-x", "x", &[part("x", 1, None)]),
            ["a-x"]
        );
        assert_eq!(widen_artifact_ids("a-x", "x", &[]), ["a-x"]);
        // A STALE capture's artifact (not the newest of the head) never widens.
        assert_eq!(widen_artifact_ids("a-old", "raw", &c), ["a-old"]);
    }
}

// ---------------------------------------------------------------------------
// OL IDEA3 -- the session evidence card on the wire.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod by_terminal_tests {
    use super::*;

    fn found(whole: Option<&str>, id: &str, ended_at: i64) -> (Option<String>, TerminalSession) {
        let session = TerminalSession {
            session_id: id.into(),
            kb: "sessions".into(),
            artifact_id: format!("art-{id}"),
            display_name: id.into(),
            harness: "claude".into(),
            started_at: 0,
            ended_at,
            parent_session_id: None,
            one_shot: id.starts_with("helper"),
        };
        (whole.map(str::to_string), session)
    }

    #[test]
    fn the_last_active_session_is_first_and_a_long_one_is_there_once() {
        let ranked = rank_terminal_sessions(vec![
            found(None, "long", 10),
            found(None, "other", 20),
            found(Some("long"), "long-p03", 30),
            found(Some("long"), "long-p02", 25),
            found(None, "tie-b", 5),
            found(None, "tie-a", 5),
        ]);
        let ids: Vec<&str> = ranked.iter().map(|s| s.session_id.as_str()).collect();
        assert_eq!(ids, ["long-p03", "other", "tie-a", "tie-b"]);
    }

    #[test]
    fn a_one_shot_run_is_behind_the_session_that_was_driven() {
        let ids = |f: Vec<(Option<String>, TerminalSession)>| -> Vec<String> {
            let ranked = rank_terminal_sessions(f);
            ranked.into_iter().map(|s| s.session_id).collect()
        };
        assert_eq!(
            ids(vec![
                found(None, "helper-a", 30),
                found(None, "driven", 10),
                found(None, "helper-b", 40),
            ]),
            ["driven", "helper-b", "helper-a"]
        );
        // Alone it is found, and a whole with a driven part is not one-shot.
        assert_eq!(ids(vec![found(None, "helper-a", 30)]), ["helper-a"]);
        assert_eq!(
            ids(vec![
                found(Some("w"), "helper-p02", 30),
                found(Some("w"), "p01", 20),
                found(None, "driven", 10),
            ]),
            ["helper-p02", "driven"]
        );
    }
}

#[cfg(test)]
mod evidence_wire_tests {
    use super::*;
    use kb_core::sessions::checks::{
        Basis, Outcome, SessionCheck, SessionEvidence, Verdict, EVIDENCE_VERSION,
    };
    use kb_core::storage::sqlite::SessionRow;

    fn check(seq: u32, label: &str, outcome: Outcome) -> SessionCheck {
        SessionCheck {
            seq,
            at: Some(1_700_000_000 + i64::from(seq)),
            runners: vec!["cargo-test".into()],
            label: label.into(),
            cmd: format!("{label} -p widget"),
            outcome,
            basis: Some(Basis::Exit),
            why: None,
            exit_code: Some(0),
        }
    }

    fn evidence(last_edit: u32, checks: Vec<SessionCheck>) -> SessionEvidence {
        SessionEvidence {
            v: EVIDENCE_VERSION,
            checks_total: checks.len() as u32,
            checks,
            edit_count: 2,
            edits_ignored: 3,
            last_edit_seq: Some(last_edit),
            last_edit_at: Some(1_700_000_002),
            first_push_after_edit_seq: None,
            unnamed_edits: vec!["render.rs".into()],
            unnamed_edits_total: 1,
            pulls: Vec::new(),
            merged: Vec::new(),
        }
    }

    fn row(json: Option<String>, edited: u32, commits: u32) -> SessionRow {
        SessionRow {
            session_id: "sid-ev".into(),
            artifact_id: "art-ev".into(),
            harness: "claude".into(),
            files_edited_count: edited,
            commit_count: commits,
            evidence_json: json,
            ..Default::default()
        }
    }

    #[test]
    fn from_row_maps_summary_and_phrase() {
        let ev = evidence(
            3,
            vec![
                check(2, "cargo test", Outcome::Pass),
                check(4, "cargo clippy", Outcome::Pass),
            ],
        );
        let out = SessionOut::from_row("k", row(Some(serde_json::to_string(&ev).unwrap()), 2, 0));
        let e = out.evidence.as_ref().expect("always Some from from_row");
        assert_eq!(e.verdict, Verdict::Verified);
        assert_eq!(
            e.phrase.as_deref(),
            Some("cargo clippy passed after the last edit")
        );
        let d = e.deciding.as_ref().expect("a deciding check");
        assert_eq!(d.cmd, "cargo clippy -p widget");
        assert_eq!(d.text, "passed");
        assert_eq!(d.after_last_edit, Some(true));
        assert_eq!(
            (
                e.last_edit_at,
                e.checks_total,
                e.checks_after_edit,
                e.edits_ignored
            ),
            (Some(1_700_000_002), 2, 1, 3)
        );
        assert!(e.uncommitted, "edited files and no commit detected");
        assert!(out.evidence_full.is_some());

        // A commit clears `uncommitted`; no edited files never sets it.
        let committed =
            SessionOut::from_row("k", row(Some(serde_json::to_string(&ev).unwrap()), 2, 1));
        assert!(!committed.evidence.unwrap().uncommitted);
        let read_only = SessionOut::from_row("k", row(None, 0, 0));
        assert!(!read_only.evidence.unwrap().uncommitted);

        // The wire carries the summary; the full evidence is never serialised.
        let v = serde_json::to_value(&out).unwrap();
        assert_eq!(v["evidence"]["verdict"], "verified");
        assert_eq!(v["evidence"]["deciding"]["after_last_edit"], true);
        assert!(v.get("evidence_full").is_none());
    }

    #[test]
    fn session_out_lineage_less_row_is_byte_identical_without_lineage_keys() {
        let out = SessionOut::from_row("k", row(None, 1, 0));
        let v = serde_json::to_value(&out).unwrap();
        assert!(v.get("parent_session_id").is_none());
        assert!(v.get("root_session_id").is_none());
        assert!(v.get("project_slug").is_none());
        let mut r = row(None, 1, 0);
        r.parent_session_id = Some("par1".to_string());
        r.root_session_id = Some("root1".to_string());
        r.project_slug = Some("my-proj".to_string());
        let out = SessionOut::from_row("k", r);
        let v = serde_json::to_value(&out).unwrap();
        assert_eq!(v["parent_session_id"], "par1");
        assert_eq!(v["root_session_id"], "root1");
        assert_eq!(v["project_slug"], "my-proj");
        // A3 — the ONE deliberate wire diff for any row: child_count.
        assert_eq!(v["child_count"], 0);
    }

    fn live_row(state: LiveState, since_secs: i64, session_id: &str) -> LiveStatusRow {
        LiveStatusRow {
            session_id: session_id.to_string(),
            harness: "claude".to_string(),
            holder: match state {
                LiveState::Working | LiveState::Stalled => Holder::Agent,
                LiveState::Waiting | LiveState::Cold => Holder::Human,
                LiveState::Finished | LiveState::PresumedEnded => Holder::Ended,
            },
            state,
            source: StateSource::Hook,
            confidence: kb_core::sessions::live::Confidence::Observed,
            since_unix: 0,
            since_secs,
            project: Some("kb".to_string()),
            cwd: Some("/home/user/project/kb".to_string()),
            model: None,
            title: Some("t".to_string()),
            resume: format!("claude -r {session_id}"),
            resume_id: None,
            last_line: Some("hello world".to_string()),
            kb: None,
            artifact_id: None,
            blocked: false,
            detail_reason: None,
            blocked_tool: None,
            blocked_since_unix: None,
            asks_unsure: None,
            asks_more: None,
            stopped: None,
            last_tool: None,
            last_tool_at: None,
            background: None,
            term: None,
            place: None,
            status: None,
            request: None,
            told: None,
            name: None,
            name_source: None,
            name_rungs: Vec::new(),
        }
    }

    #[test]
    fn resume_targets_the_root_for_omp_children() {
        let mut child = row(None, 1, 0);
        child.session_id = "child-1".into();
        child.harness = "omp".into();
        child.parent_session_id = Some("tree-root".into());
        child.root_session_id = Some("tree-root".into());
        let out = SessionOut::from_row("smoke", child);
        assert_eq!(
            out.resume, "omp -r tree-root",
            "an omp child must resume the root (omp resumes only top-level sessions)"
        );
        // A segment part without a root keeps its chain head.
        let mut part = row(None, 1, 0);
        part.session_id = "raw-p02".into();
        part.harness = "omp".into();
        part.segment_of = Some("raw".into());
        let out = SessionOut::from_row("smoke", part);
        assert_eq!(out.resume, "omp -r raw");
        // Neither root nor segment: its own id.
        let mut plain = row(None, 1, 0);
        plain.session_id = "plain-1".into();
        plain.harness = "omp".into();
        let out = SessionOut::from_row("smoke", plain);
        assert_eq!(out.resume, "omp -r plain-1");
    }

    #[test]
    fn tree_param_grammar_is_closed_and_collapsed_is_default() {
        assert!(parse_tree(None).unwrap());
        assert!(parse_tree(Some("")).unwrap());
        assert!(parse_tree(Some("collapsed")).unwrap());
        assert!(!parse_tree(Some("flat")).unwrap());
        let resp = parse_tree(Some("weird")).unwrap_err();
        assert_eq!(resp.status(), axum::http::StatusCode::BAD_REQUEST);
    }

    #[test]
    fn apply_registry_roots_points_hook_rows_at_their_root() {
        use kb_core::sessions::live::StateSource;
        let mut reg = live_row(LiveState::Working, 10, "child-1");
        reg.harness = "omp".into();
        reg.cwd = Some("/w/x".into());
        // A registry row with no lookup result keeps its own resume.
        let mut orphan = live_row(LiveState::Waiting, 5, "ghost");
        orphan.harness = "omp".into();
        let mut rows = vec![reg, orphan];
        let mut roots = HashMap::new();
        roots.insert("child-1".to_string(), "tree-root".to_string());
        apply_registry_roots(&mut rows, &roots);
        assert_eq!(rows[0].resume, "omp -r tree-root");
        assert_eq!(rows[0].resume_id.as_deref(), Some("tree-root"));
        assert_eq!(rows[1].resume, "claude -r ghost");
        assert_eq!(rows[1].resume_id, None);
        // Capture-sourced rows are never rewritten by this step.
        let mut cap = live_row(LiveState::Cold, 3, "child-2");
        cap.source = StateSource::Capture;
        cap.resume = "omp -r child-2".into();
        let mut roots2 = HashMap::new();
        roots2.insert("child-2".to_string(), "tree-root".to_string());
        apply_registry_roots(std::slice::from_mut(&mut cap), &roots2);
        assert_eq!(cap.resume, "omp -r child-2");
    }

    #[test]
    fn redact_rebuilds_a_rooted_resume_without_the_cwd() {
        let mut r = live_row(LiveState::Working, 9, "child-9");
        r.harness = "grok".into();
        r.cwd = Some("/some/deep/work tree".into());
        r.resume = resume_command("grok", "tree-root", Some("/some/deep/work tree"));
        assert!(r.resume.contains("--cwd"), "precondition: {:?}", r.resume);
        r.resume_id = Some("tree-root".into());
        redact_for_non_loopback(&mut r);
        assert_eq!(r.resume, "grok -r tree-root");
        // Without a resume_id the row's own id is used (drop-on-error).
        let mut r = live_row(LiveState::Working, 9, "own-9");
        r.harness = "grok".into();
        r.resume = resume_command("grok", "own-9", Some("/w/x"));
        redact_for_non_loopback(&mut r);
        assert_eq!(r.resume, "grok -r own-9");
    }

    #[test]
    fn apply_child_counts_fills_only_listed_rows() {
        let mut a = row(None, 1, 0);
        a.session_id = "a".into();
        let mut b = row(None, 1, 0);
        b.session_id = "b".into();
        let mut rows = vec![SessionOut::from_row("k", a), SessionOut::from_row("k", b)];
        let mut counts = HashMap::new();
        counts.insert("a".to_string(), 7u32);
        apply_child_counts(&mut rows, &counts);
        assert_eq!(rows[0].child_count, 7);
        assert_eq!(rows[1].child_count, 0);
    }

    #[test]
    fn null_column_is_not_extracted() {
        let out = SessionOut::from_row("k", row(None, 1, 0));
        let e = out.evidence.as_ref().expect("always Some");
        assert_eq!(e.verdict, Verdict::NotExtracted);
        assert!(e.phrase.is_none() && e.deciding.is_none());
        assert_eq!((e.checks_total, e.checks_after_edit), (0, 0));
        assert!(out.evidence_full.is_none());
        let v = serde_json::to_value(&out).unwrap();
        assert_eq!(v["evidence"]["verdict"], "not_extracted");
    }

    #[test]
    fn garbage_or_future_version_is_not_extracted() {
        let future = serde_json::to_string(&SessionEvidence {
            v: EVIDENCE_VERSION + 1,
            ..evidence(3, vec![check(4, "cargo test", Outcome::Pass)])
        })
        .unwrap();
        for bad in ["not json", "{}", "{\"v\":1}", "", future.as_str()] {
            let out = SessionOut::from_row("k", row(Some(bad.to_string()), 1, 0));
            assert_eq!(
                out.evidence.as_ref().unwrap().verdict,
                Verdict::NotExtracted,
                "column {bad:?} must read as not_extracted, never a guessed verdict"
            );
            assert!(out.evidence_full.is_none());
        }
    }

    // invariant:11 the server's ranking routes never read session evidence
    #[test]
    fn no_ranking_route_reads_session_evidence() {
        const RANKERS: &[(&str, &str)] = &[
            ("routes/search.rs", include_str!("search.rs")),
            ("routes/inbox.rs", include_str!("inbox.rs")),
            ("routes/resurface.rs", include_str!("resurface.rs")),
            ("routes/desk.rs", include_str!("desk.rs")),
            ("routes/context.rs", include_str!("context.rs")),
            ("routes/memory.rs", include_str!("memory.rs")),
        ];
        for (name, src) in RANKERS {
            for needle in [
                "checks::",
                "evidence_json",
                "EvidenceSummary",
                "SessionEvidenceOut",
                "LiveStatusInfo",
                "SaveNote",
            ] {
                assert!(
                    !src.contains(needle),
                    "{name} names `{needle}` -- session evidence is SURFACED, NEVER SCORED: \
                     it may be rendered beside a session row, never folded into a rank, \
                     a sort key or a filter"
                );
            }
        }
    }
}
