//! `GET /api/turn` — the turn block the recall hook builds from separate
//! client calls, composed in-process.
//!
//! Lanes are the functions `/api/memory/recall` and `/api/context` already
//! use (`recall_compose`, `context::compose`). A lane that errors, times out,
//! or returns a non-success response is named in `degraded` and does not
//! fail the request. Ranking is whatever `recall_compose` returns; this
//! route does not re-sort or re-score.
//!
//! The recall lane and the context pack's memories lane each run their own
//! recall. They ask for different depths, and the depth sets the candidate pool
//! the ranking is computed over, so one's hits are not a prefix of the other's.
//!
//! `project` / `visible_to` narrow the recall lane exactly as `kb recall`'s
//! auto scope does (`scope=all` + both fields on `RecallParams`); the CLI
//! derives them from its cwd with no network call and this route checks the
//! project against its own `[kb.*]` config (a sync map lookup, no storage
//! fan-out). An unknown project reads the global memories only, or everything
//! where no corpus is global (see `scope_of`). The same pair
//! goes to the context pack as `memory_project` / `memory_visible_to`, as
//! `kb context` sends it: without it the scent would count the memories of
//! every project and never name the caller's own slate. `lanes=`
//! (csv of `recall`, `context`) skips lanes the caller does not want.
//!
//! The `slate` lane (`lanes=slate`, or implied by `slate=<slug>` when
//! `lanes` is absent) is the hook's slate step in-process: with
//! `slate_since=<seq>` the delta since that cursor
//! (`kb slate delta --since N --budget 1500`), without it the hybrid seed
//! (`kb slate open --hybrid --budget 2000`) — both through
//! `slates::turn_slate`, the same projections the verbs call. Its text is
//! appended after the recall/scent block with a blank line between, as the
//! hook does, and `head_seq` is returned so the CLIENT advances its own
//! cursor file (the cursor stays client-side state; this route never writes
//! one). cwd -> slug resolution lives in the CLI, so the slug is a parameter.

use crate::middleware::error_to_problem_json;
use crate::routes::context::{
    self, deadline_at, degraded_of, remaining_ms, within_deadline, ContextParams, DegradedLane,
    EmbedMisses, QueryErrorClass,
};
use crate::routes::memory::{self, Params as RecallParams, RecallResult};
use crate::state::KbHandles;
use axum::body::to_bytes;
use axum::extract::{ConnectInfo, Extension, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use kb_core::memory::TrustSource;
use kb_core::sessions::view::RECALL_DATA_NOTICE;
use kb_core::storage::sqlite::ServedRecallRow;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Hook default (`kb recall … --limit 5`). Not a re-rank — the composer
/// already truncates to `limit` after its own ordering.
const RECALL_LIMIT: usize = 5;
/// v2 depth by served position, matching `kb-recall.sh`: hits 1–2 keep 320
/// summary chars, hit 3 keeps 200, hits 4+ are title-only.
const SUMMARY_CAP_TOP: usize = 320;
const SUMMARY_CAP_MID: usize = 200;
/// Longest printed title, in characters, the closing `…` included.
const TITLE_CAP: usize = 200;
/// How much of a stored title or summary is read at all, in characters.
const TEXT_INTAKE_CHARS: usize = 4096;

#[derive(Debug, Deserialize, Default)]
pub struct TurnParams {
    /// Task text. `prompt` is the hook payload's name for the same field.
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub prompt: String,
    pub session: Option<String>,
    pub cwd: Option<String>,
    /// Shared budget for both lanes. An arm that misses it is dropped and
    /// named `error_class: timeout`; absent means no cap.
    pub deadline_ms: Option<u64>,
    /// Memory corpus name to narrow recall to (`memory-<slug>`). Checked
    /// against the daemon's configured kbs; an unknown one leaves the global
    /// memories, or is ignored where no corpus is global.
    pub project: Option<String>,
    /// csv of slugs/corpus names always visible to this project's recall.
    /// Only honoured together with a `project` that narrows.
    pub visible_to: Option<String>,
    /// csv subset of `recall,context,slate`. Absent/blank ⇒ recall + context,
    /// plus slate when `slate=` is given.
    pub lanes: Option<String>,
    /// Slate slug for the slate lane (the CLI resolves cwd -> slug).
    pub slate: Option<String>,
    /// The caller's slate cursor: given ⇒ the delta since it, absent ⇒ the
    /// hybrid seed.
    pub slate_since: Option<u64>,
    /// SG-Q3 - `1`/`true`: drop recall hits already served to `session`.
    /// Only meaningful with `session=`; absent is today's response.
    pub dedup_session: Option<String>,
    /// SG-Q3 - unix seconds; only serves at or after it count (a compact
    /// resets the epoch). Absent = everything.
    pub served_after: Option<i64>,
}

/// Which lanes a request wants. `slate` is `None` when `lanes` did not say
/// (the caller's `slate=` then decides). `Err` carries the offending token.
#[derive(Debug, PartialEq, Eq)]
struct Lanes {
    recall: bool,
    context: bool,
    slate: Option<bool>,
}

fn parse_lanes(raw: Option<&str>) -> Result<Lanes, String> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(Lanes {
            recall: true,
            context: true,
            slate: None,
        });
    };
    let (mut recall, mut context, mut slate) = (false, false, false);
    for tok in raw.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        match tok {
            "recall" => recall = true,
            "context" => context = true,
            "slate" => slate = true,
            other => return Err(other.to_string()),
        }
    }
    Ok(Lanes {
        recall,
        context,
        slate: Some(slate),
    })
}

/// Project/visible_to as they go onto `RecallParams` (config lookup, no
/// storage), and `visible_to` only alongside a project.
fn confirmed_scope(
    state: &KbHandles,
    project: Option<&str>,
    visible_to: Option<&str>,
) -> (Option<String>, Option<String>) {
    let known = |p: &str| {
        kb_core::types::KbName::new(p)
            .ok()
            .is_some_and(|n| state.kbs.contains_key(&n))
    };
    let global = !memory::recall_corpora(state, "global", None).is_empty();
    scope_of(known, global, project, visible_to)
}

/// Pure core of [`confirmed_scope`]: `known` answers "is this a configured kb".
/// `project` is a csv of CANDIDATES, first match wins: `kb turn` sends both
/// the `project_slugs` alias and `memory-<slug>`, mirroring `kb recall`'s
/// `confirm_derived_project`, so an alias that is not a corpus on THIS daemon
/// still narrows to the derived one. When none is known the first one stays:
/// no corpus answers to it, so recall reads the `global` ones alone and
/// `visible_to` hides what is linked to other projects only. Without a global
/// corpus that would read nothing, so the scope is dropped instead.
fn scope_of(
    known: impl Fn(&str) -> bool,
    global: bool,
    project: Option<&str>,
    visible_to: Option<&str>,
) -> (Option<String>, Option<String>) {
    let candidates: Vec<&str> = project
        .into_iter()
        .flat_map(|p| p.split(','))
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    let first = candidates.first().filter(|_| global);
    let Some(project) = candidates.iter().find(|p| known(p)).or(first) else {
        return (None, None);
    };
    (
        Some(project.to_string()),
        visible_to
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string),
    )
}

#[derive(Debug, Serialize)]
pub struct RecalledHit {
    pub kb: String,
    pub id: String,
    pub pos: u32,
    pub title: String,
}

#[derive(Debug, Serialize)]
pub struct TurnResponse {
    /// The additionalContext string, recall markers included.
    pub text: String,
    pub recalled: Vec<RecalledHit>,
    /// The slate head the slate lane served up to (what the caller's cursor
    /// advances to). Absent when the lane did not run or the slate does not
    /// exist yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_seq: Option<u64>,
    /// Swallowed lane failures. Absent when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub degraded: Vec<DegradedLane>,
    /// SG-Q3 - hits `dedup_session=1` removed from the served page. Absent
    /// when zero.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub dedup_removed: usize,
    /// Shared memories found and not taken, because they are about something
    /// else. Absent when zero.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub left_out: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// The immediate TCP peer, from the request extensions. `None` (no
/// `ConnectInfo`) is treated as not-loopback downstream - invariant #3.
fn peer_ip(ext: &axum::http::Extensions) -> Option<std::net::IpAddr> {
    ext.get::<ConnectInfo<std::net::SocketAddr>>()
        .map(|ConnectInfo(addr)| addr.ip())
}

/// `GET /api/turn?q=&prompt=&session=&cwd=&deadline_ms=&project=&visible_to=&lanes=&slate=&slate_since=`
pub async fn get(
    State(state): State<Arc<KbHandles>>,
    headers: HeaderMap,
    Extension(identity): Extension<crate::middleware::Identity>,
    Query(params): Query<TurnParams>,
    // Invariant #3: ConnectInfo is read from the request EXTENSIONS, never as
    // an extractor (a missing one must fail CLOSED as not-loopback, not 500).
    // The body is unused; `Request` must be the last extractor.
    request: axum::extract::Request,
) -> Response {
    let peer = peer_ip(request.extensions());
    let q = non_empty(&params.q).unwrap_or_else(|| params.prompt.clone());
    let q = q.trim().to_string();
    if q.is_empty() {
        return error_to_problem_json(&kb_core::Error::BadRequest(
            "q or prompt is required".into(),
        ));
    }
    let lanes = match parse_lanes(params.lanes.as_deref()) {
        Ok(l) => l,
        Err(bad) => {
            return error_to_problem_json(&kb_core::Error::BadRequest(format!(
                "unknown lane {bad:?}; expected a csv of: recall, context, slate"
            )));
        }
    };
    let (want_recall, want_context) = (lanes.recall, lanes.context);
    let slate_slug = params.slate.as_deref().and_then(non_empty);
    let want_slate = lanes.slate.unwrap_or(slate_slug.is_some());
    let (project, visible_to) = confirmed_scope(
        &state,
        params.project.as_deref(),
        params.visible_to.as_deref(),
    );
    // The pack takes the pair by value too; nothing to copy without that lane.
    let (memory_project, memory_visible_to) = if want_context {
        (project.clone(), visible_to.clone())
    } else {
        (None, None)
    };
    let cwd = params.cwd.as_deref().and_then(non_empty);
    let session = params.session.as_deref().and_then(non_empty);
    let deadline = deadline_at(params.deadline_ms);
    let mut degraded: Vec<DegradedLane> = Vec::new();

    let dedup = if memory::flag_on(params.dedup_session.as_deref()) {
        session
            .as_deref()
            .and_then(accept_turn_session)
            .map(|session_id| memory::DedupSpec {
                session_id,
                served_after: params.served_after.unwrap_or(0),
            })
    } else {
        None
    };
    let mut dedup_removed = 0usize;
    let mut left_out = 0usize;
    // Before the pack, not beside it: both lanes embed the same text, and this
    // one leaves the vector in the cache, or its model here when it was too slow.
    let embed_misses = EmbedMisses::default();
    let hits = if !want_recall {
        Vec::new()
    } else {
        let asked = RecallParams {
            q: q.clone(),
            scope: "all".to_string(),
            // The caller's already-derived scope (see `confirmed_scope`);
            // absent keeps the served order equal to `recall_compose`'s
            // own ranking — this route does not re-rank.
            project,
            limit: Some(RECALL_LIMIT),
            for_kb: None,
            visible_to,
            no_floor: false,
            with_weekly: false,
            deadline_ms: remaining_ms(deadline),
            dedup,
            embed_misses: embed_misses.clone(),
        };
        match run_recall(&state, identity.clone(), asked, deadline).await {
            Ok(recall) => {
                extend_degraded(&mut degraded, recall.degraded);
                dedup_removed = recall.dedup_removed;
                left_out = recall.left_out;
                recall.hits
            }
            Err(class) => {
                push_degraded(&mut degraded, degraded_of("turn", "recall", class));
                Vec::new()
            }
        }
    };

    let scent = if !want_context {
        String::new()
    } else {
        let pack = ContextParams {
            q: q.clone(),
            cwd,
            session: session.clone(),
            memory_project,
            memory_visible_to,
            deadline_ms: remaining_ms(deadline),
            embed_misses,
            ..ContextParams::default()
        };
        match run_context(&state, identity, pack, deadline).await {
            Ok((scent, lanes)) => {
                extend_degraded(&mut degraded, lanes);
                scent
            }
            Err(class) => {
                push_degraded(&mut degraded, degraded_of("turn", "context", class));
                String::new()
            }
        }
    };
    // The slate lane runs last: its text rides after the recall/scent block.
    let mut slate_text = String::new();
    let mut head_seq: Option<u64> = None;
    if want_slate {
        match slate_slug.as_deref() {
            None => push_degraded(
                &mut degraded,
                degraded_of("turn", "slate", QueryErrorClass::Other),
            ),
            Some(slug) => {
                let loopback = crate::middleware::is_loopback_origin(
                    peer,
                    &headers,
                    &state.origin.trusted_proxies.load(),
                );
                match within_deadline(
                    deadline,
                    crate::routes::slates::turn_slate(
                        &state,
                        slug,
                        session.clone(),
                        params.slate_since,
                        loopback,
                    ),
                )
                .await
                {
                    Ok(Ok(Some(t))) => {
                        slate_text = t.text;
                        head_seq = Some(t.head_seq);
                    }
                    // No ledger yet: nothing to say, and not a failure.
                    Ok(Ok(None)) => {}
                    Ok(Err(e)) => {
                        tracing::warn!(slate = slug, error = %e, "turn: slate lane failed");
                        push_degraded(
                            &mut degraded,
                            degraded_of("turn", "slate", QueryErrorClass::Other),
                        );
                    }
                    Err(()) => push_degraded(
                        &mut degraded,
                        degraded_of("turn", "slate", QueryErrorClass::Timeout),
                    ),
                }
            }
        }
    }
    // Same served-recall rows as GET /api/memory/recall?session=.
    // routes::memory::record_served_recalls is private; this is the
    // smallest append. A write failure must not 500 the turn or drop
    // degraded[].
    if let Some(session_id) = session.as_deref() {
        record_served_turn(&state, session_id, &hits);
    }

    let recalled = recalled_of(&hits);
    let text = append_slate(compose_text(&hits, &scent), &slate_text);
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(TurnResponse {
            text,
            recalled,
            head_seq,
            degraded,
            dedup_removed,
            left_out,
        }),
    )
        .into_response()
}

fn non_empty(s: &str) -> Option<String> {
    let s = s.trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

async fn run_recall(
    state: &Arc<KbHandles>,
    identity: crate::middleware::Identity,
    asked: RecallParams,
    deadline: Option<std::time::Instant>,
) -> Result<memory::RecallResponse, QueryErrorClass> {
    if matches!(asked.deadline_ms, Some(0)) {
        return Err(QueryErrorClass::Timeout);
    }
    let composed = within_deadline(
        deadline,
        memory::recall_compose(Arc::clone(state), identity, asked),
    )
    .await;
    match composed {
        Err(()) => Err(QueryErrorClass::Timeout),
        Ok(Ok(recall)) => Ok(recall),
        Ok(Err(resp)) => Err(class_of_failure(resp).await),
    }
}

/// The pack's scent line and its swallowed failures.
async fn run_context(
    state: &Arc<KbHandles>,
    identity: crate::middleware::Identity,
    pack: ContextParams,
    deadline: Option<std::time::Instant>,
) -> Result<(String, Vec<DegradedLane>), QueryErrorClass> {
    if matches!(pack.deadline_ms, Some(0)) {
        return Err(QueryErrorClass::Timeout);
    }
    within_deadline(deadline, context::compose(state, identity, pack))
        .await
        .map(|pack| (pack.scent, pack.degraded))
        .map_err(|()| QueryErrorClass::Timeout)
}

async fn class_of_failure(resp: Response) -> QueryErrorClass {
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4096).await.unwrap_or_default();
    class_of_status(status, &bytes)
}

fn class_of_status(status: StatusCode, bytes: &[u8]) -> QueryErrorClass {
    if status == StatusCode::REQUEST_TIMEOUT || status == StatusCode::GATEWAY_TIMEOUT {
        return QueryErrorClass::Timeout;
    }
    let text = String::from_utf8_lossy(bytes);
    crate::routes::context::classify_query_error(&text)
}

fn extend_degraded(out: &mut Vec<DegradedLane>, lanes: Vec<DegradedLane>) {
    for lane in lanes {
        push_degraded(out, lane);
    }
}

fn push_degraded(out: &mut Vec<DegradedLane>, lane: DegradedLane) {
    if !out.iter().any(|d| d == &lane) {
        out.push(lane);
    }
}

fn recalled_of(hits: &[RecallResult]) -> Vec<RecalledHit> {
    hits.iter()
        .enumerate()
        .map(|(i, h)| RecalledHit {
            kb: h.kb.clone(),
            id: h.id.clone(),
            pos: u32::try_from(i).unwrap_or(u32::MAX).saturating_add(1),
            title: h.title.clone(),
        })
        .collect()
}

/// The hook joins the slate text to whatever block precedes it with ONE
/// blank line, and uses it bare when nothing precedes it.
fn append_slate(block: String, slate: &str) -> String {
    if slate.is_empty() {
        block
    } else if block.is_empty() {
        slate.to_string()
    } else {
        format!("{block}\n\n{slate}")
    }
}

/// Hook v2 block (the default layout) plus the scent line the hook appends.
/// Markers carry the served position, which is also `recalled[].pos`.
fn compose_text(hits: &[RecallResult], scent: &str) -> String {
    let mut block = render_recall(hits);
    let scent_line = scent_line(scent);
    if !block.is_empty() && !scent_line.is_empty() {
        block.push_str("\n\n");
        block.push_str(&scent_line);
    } else if block.is_empty() {
        block = scent_line;
    }
    block
}

fn render_recall(hits: &[RecallResult]) -> String {
    if hits.is_empty() {
        return String::new();
    }
    let mut lines = Vec::with_capacity(hits.len());
    for (i, hit) in hits.iter().enumerate() {
        let pos = u32::try_from(i).unwrap_or(u32::MAX).saturating_add(1);
        lines.push(v2_line(hit, pos));
    }
    // The header's first line opens the capture parser's recall gate, which
    // then skips the notice line.
    format!(
        "Relevant memories from kb (recall — these persist across sessions):\n{RECALL_DATA_NOTICE}\n{}",
        lines.join("\n")
    )
}

/// Stored text as the block may print it: one line, no invisible or
/// bidirectional-control characters, and none of the three sequences that
/// could close the frame around the block or open a marker of its own. The
/// two shell hooks apply the same steps in the same order.
fn clean_text(raw: &str) -> String {
    let end = raw
        .char_indices()
        .nth(TEXT_INTAKE_CHARS)
        .map_or(raw.len(), |(i, _)| i);
    kb_core::invisible::one_line(&raw[..end])
        .replace("<!--", "< !--")
        .replace("-->", "-- >")
        .replace("</", "< /")
}

fn clean_title(raw: &str) -> String {
    let title = clean_text(raw);
    if title.chars().count() <= TITLE_CAP {
        return title;
    }
    title
        .chars()
        .take(TITLE_CAP - 1)
        .chain(std::iter::once('…'))
        .collect()
}

/// ` [fetched-web]` or ` [agent-inference]` when the memory says its text did
/// not come from the operator; empty otherwise.
fn source_label(source: Option<&str>) -> String {
    [TrustSource::FetchedWeb, TrustSource::AgentInference]
        .into_iter()
        .find(|t| source == Some(t.as_str()))
        .map(|t| format!(" [{}]", t.as_str()))
        .unwrap_or_default()
}

fn v2_line(hit: &RecallResult, pos: u32) -> String {
    let cap = if pos <= 2 {
        SUMMARY_CAP_TOP
    } else if pos == 3 {
        SUMMARY_CAP_MID
    } else {
        0
    };
    let mut pfx = String::new();
    if hit.flagged {
        pfx.push_str("⚠ disputed: ");
    }
    if hit.warns {
        pfx.push_str("✗ didn't work: ");
    }
    let drift = if hit.drift_open > 0 {
        format!(" [⚠ {} drift-flagged citation(s)]", hit.drift_open)
    } else {
        String::new()
    };
    let summary = summary_line(hit.summary.as_deref().unwrap_or(""), cap);
    format!(
        "- {pfx}{}  [{}]{}{drift}{summary}\n<!--kb-recall/1 kb={} id={} pos={pos}-->",
        clean_title(&hit.title),
        hit.kb,
        source_label(hit.source.as_deref()),
        hit.kb,
        hit.id
    )
}

fn summary_line(summary: &str, cap: usize) -> String {
    if cap == 0 || summary.is_empty() {
        return String::new();
    }
    // One line, always: the capture parser (`derive_memory_recalls`) reads
    // the injected block line by line, so a newline inside a summary would
    // split one hit into several lines.
    let clipped: String = clean_text(summary).chars().take(cap).collect();
    format!("\n    ↳ {clipped}")
}

/// The hook's turn-1 scent wrapper. `"no prior context"` is the route's
/// honest empty answer and is not injected.
fn scent_line(scent: &str) -> String {
    let scent = scent.trim();
    if scent.is_empty() || scent == "no prior context" {
        return String::new();
    }
    format!(
        "kb has prior context for this task — {scent}.\n\
Counts only (nothing episodic is auto-injected). Run `kb context \"<your task>\"` to pull the pack: prior-session pointers, open comments on matching artifacts, and the code paths those artifacts cite."
    )
}

/// Same caps as `routes::memory`'s serve-time ledger. Private there.
const TURN_SERVED_WRITE_CAP: usize = 50;
const TURN_SERVED_TITLE_CAP: usize = 240;
const TURN_SERVED_SESSION_CAP: usize = 128;

/// Record the hits this turn returned. Never fails the response: a bad
/// id, a missing sessions corpus, or a write error is logged and dropped.
/// Fire-and-forget (the same `tokio::spawn` `GET /api/memory/recall` uses):
/// the append queues behind the sessions corpus's write lane, which must
/// not sit on the turn's request path or outside its deadline.
/// INSERT only — never `memory_recalls_replace`.
fn record_served_turn(state: &KbHandles, session_id: &str, hits: &[RecallResult]) {
    let Some(session_id) = accept_turn_session(session_id) else {
        return;
    };
    let rows = served_turn_rows(hits);
    if rows.is_empty() {
        return;
    }
    let Some(storage) = sessions_storage(state) else {
        tracing::debug!(
            session_id,
            n = rows.len(),
            "served recall ledger skipped: no sessions corpus"
        );
        return;
    };
    tokio::spawn(async move {
        if let Err(e) = storage
            .memory_recalls_append(session_id.clone(), rows)
            .await
        {
            tracing::debug!(
                session_id,
                error = %e,
                "served recall ledger not written"
            );
        }
    });
}

fn accept_turn_session(raw: &str) -> Option<String> {
    let id = raw.trim();
    if id.is_empty() || id.chars().count() > TURN_SERVED_SESSION_CAP {
        return None;
    }
    if id.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    Some(id.to_string())
}

fn served_turn_rows(hits: &[RecallResult]) -> Vec<ServedRecallRow> {
    let served_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    hits.iter()
        .take(TURN_SERVED_WRITE_CAP)
        .enumerate()
        .map(|(i, hit)| {
            let title_chars = hit.title.chars().count();
            let summary_chars = hit
                .summary
                .as_deref()
                .map(|s| s.chars().count())
                .unwrap_or(0);
            ServedRecallRow {
                memory_kb: hit.kb.clone(),
                memory_id: hit.id.clone(),
                pos: (i as u32).saturating_add(1),
                title: clip_chars(&hit.title, TURN_SERVED_TITLE_CAP),
                injected_chars: u32::try_from(title_chars.saturating_add(summary_chars))
                    .unwrap_or(u32::MAX),
                served_at,
            }
        })
        .collect()
}

fn clip_chars(s: &str, cap: usize) -> String {
    if s.chars().count() <= cap {
        s.to_string()
    } else {
        s.chars().take(cap).collect()
    }
}

/// Sessions corpus: `default_search_category = "memory-session"`, else a
/// kb named `sessions`. Same lookup as the recall route.
fn sessions_storage(state: &KbHandles) -> Option<kb_core::storage::StorageHandle> {
    let by_category = state
        .kbs
        .iter()
        .find(|(_, ctx)| ctx.default_search_category.as_deref() == Some("memory-session"));
    let (_, ctx) = by_category.or_else(|| {
        state
            .kbs
            .iter()
            .find(|(name, _)| name.as_str() == "sessions")
    })?;
    Some(ctx.storage.clone())
}

#[cfg(test)]
mod summary_line_tests {
    use super::summary_line;

    /// A memory summary with a blank line in it must still render as ONE
    /// `↳` line: the capture parser walks the injected block line by line.
    #[test]
    fn summary_line_flattens_newlines() {
        let out = summary_line("Fix:\n\nuse X\r\nnow", 160);
        assert_eq!(out, "\n    ↳ Fix: use X now");
        assert!(!out[1..].contains('\n'));
        assert!(!out.contains('\r'));
    }
}

#[cfg(test)]
mod scope_tests {
    use super::scope_of;

    fn known(p: &str) -> bool {
        p == "memory-a"
    }

    #[test]
    fn known_project_passes_project_and_visible_to() {
        assert_eq!(
            scope_of(known, true, Some(" memory-a "), Some("a, memory-a")),
            (Some("memory-a".into()), Some("a, memory-a".into()))
        );
        assert_eq!(
            scope_of(known, false, Some("memory-a"), Some("  ")),
            (Some("memory-a".into()), None)
        );
    }

    /// `kb turn` sends the alias AND `memory-<slug>`; the first KNOWN
    /// candidate wins, so an alias missing on this daemon still narrows to
    /// the derived corpus.
    #[test]
    fn first_known_project_candidate_wins() {
        assert_eq!(
            scope_of(
                known,
                true,
                Some("memory-alias,memory-a"),
                Some("a,memory-a")
            ),
            (Some("memory-a".into()), Some("a,memory-a".into()))
        );
        assert_eq!(
            scope_of(known, true, Some("memory-a,memory-b"), None),
            (Some("memory-a".into()), None)
        );
    }

    #[test]
    fn an_unknown_project_keeps_its_first_name_when_a_corpus_is_global() {
        assert_eq!(
            scope_of(known, true, Some("memory-x, memory-y"), Some("a,memory-y")),
            (Some("memory-x".into()), Some("a,memory-y".into()))
        );
    }

    #[test]
    fn an_unknown_project_yields_no_scope_without_a_global_corpus() {
        assert_eq!(
            scope_of(known, false, Some("memory-x, memory-y"), Some("a")),
            (None, None)
        );
    }

    #[test]
    fn visible_to_is_dropped_without_a_project() {
        assert_eq!(scope_of(known, true, None, Some("a")), (None, None));
        assert_eq!(scope_of(known, true, Some(""), Some("a")), (None, None));
    }
}

#[cfg(test)]
mod lanes_tests {
    use super::{append_slate, parse_lanes, Lanes};

    fn l(recall: bool, context: bool, slate: Option<bool>) -> Lanes {
        Lanes {
            recall,
            context,
            slate,
        }
    }

    #[test]
    fn lanes_default_to_both_and_parse_subsets() {
        assert_eq!(parse_lanes(None), Ok(l(true, true, None)));
        assert_eq!(parse_lanes(Some("  ")), Ok(l(true, true, None)));
        assert_eq!(parse_lanes(Some("recall")), Ok(l(true, false, Some(false))));
        assert_eq!(
            parse_lanes(Some("context, recall")),
            Ok(l(true, true, Some(false)))
        );
        assert_eq!(
            parse_lanes(Some("context")),
            Ok(l(false, true, Some(false)))
        );
    }

    /// v044-X3: `slate` is a lane now; `lanes=slate` alone must parse.
    #[test]
    fn slate_is_a_lane() {
        assert_eq!(parse_lanes(Some("slate")), Ok(l(false, false, Some(true))));
        assert_eq!(
            parse_lanes(Some("recall,slate")),
            Ok(l(true, false, Some(true)))
        );
    }

    /// A word that is no lane is still an error, not a silent no-op.
    #[test]
    fn unknown_lane_is_refused() {
        assert_eq!(parse_lanes(Some("recall,bogus")), Err("bogus".to_string()));
    }

    /// The hook's join: one blank line after a preceding block, bare when
    /// alone, a no-op when the lane produced nothing.
    #[test]
    fn slate_text_joins_like_the_hook() {
        assert_eq!(append_slate("a".into(), "s"), "a\n\ns");
        assert_eq!(append_slate(String::new(), "s"), "s");
        assert_eq!(append_slate("a".into(), ""), "a");
    }
}

#[cfg(test)]
mod hook_parity_tests {
    use super::{compose_text, scent_line, RecallResult, RECALL_DATA_NOTICE, TITLE_CAP};

    /// `test-recall-turn.sh` pins the hook's own turn-1 line to the same file.
    #[test]
    fn the_turn_one_line_is_the_one_the_hook_writes() {
        let golden = include_str!(
            "../../../../plugins/kb-memory/hooks/tests/fixtures/recall-scent-line.txt"
        );
        assert_eq!(
            scent_line("2 prior sessions · 1 slate item in play"),
            golden.trim_end_matches('\n')
        );
    }

    fn hit(
        kb: &str,
        id: &str,
        title: &str,
        summary: Option<String>,
        flagged: bool,
        warns: bool,
        drift_open: u32,
    ) -> RecallResult {
        RecallResult {
            id: id.to_string(),
            kb: kb.to_string(),
            title: title.to_string(),
            path: format!("/{id}.html"),
            source_relative: format!("{id}.html"),
            score: 1.0,
            salience: 0.5,
            pinned: false,
            session_id: None,
            summary,
            memory_type: None,
            source: None,
            author: None,
            source_kb: None,
            source_artifact: None,
            source_anchor: None,
            global: false,
            linked_kbs: Vec::new(),
            read_pct: None,
            last_read_at: None,
            stopped_at: None,
            rank: None,
            rel: None,
            decay: None,
            age_days: None,
            recall_count: 0,
            last_recalled_at: None,
            recall_used_count: 0,
            relevance_factor: None,
            stability: None,
            decay_k: None,
            recall_weekly: Vec::new(),
            flagged,
            warns,
            code_hints: Vec::new(),
            code_hints_total: 0,
            drift_open,
            vector_distance: None,
            text_match: None,
        }
    }

    /// A title or summary that tries to close the frame, open a marker or
    /// hide text, a memory saved from a web page, and a 500-character title:
    /// the fixture is the block `kb-recall.sh` is pinned to for the same pack.
    #[test]
    fn hostile_text_is_rendered_inside_the_frame_like_the_hook_does() {
        let pack: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../plugins/kb-memory/hooks/tests/fixtures/recall-hostile-pack.json"
        ))
        .unwrap();
        let hits: Vec<RecallResult> = pack["hits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| {
                let text = |k: &str| h[k].as_str().map(str::to_string);
                RecallResult {
                    source: text("source"),
                    ..hit(
                        h["kb"].as_str().unwrap(),
                        h["id"].as_str().unwrap(),
                        h["title"].as_str().unwrap(),
                        text("summary"),
                        false,
                        false,
                        h["drift_open"].as_u64().unwrap_or(0) as u32,
                    )
                }
            })
            .collect();
        let golden = include_str!(
            "../../../../plugins/kb-memory/hooks/tests/fixtures/recall-hostile-v2.txt"
        );
        let text = compose_text(&hits, "no prior context");
        assert_eq!(text, golden.trim_end_matches('\n'));

        assert!(text.contains("  [main] [fetched-web] "), "{text}");
        assert!(!text.contains("</") && !text.contains("user-dictated"));
        assert_eq!(text.matches("<!--").count(), hits.len());
        assert_eq!(text.matches("-->").count(), hits.len());
        assert!(!text.chars().any(kb_core::invisible::is_format_char));
        let long = text.lines().find(|l| l.starts_with("- ttt")).unwrap();
        assert_eq!(
            long.chars().count(),
            "- ".len() + TITLE_CAP + "  [kb] [agent-inference]".len()
        );
    }

    /// The hooks cannot link the shared table, so each carries it as one jq
    /// array literal. A range added on the Rust side has to reach both.
    #[test]
    fn both_hooks_carry_the_shared_invisible_table_and_the_notice() {
        let table = kb_core::invisible::FORMAT_RANGES
            .iter()
            .map(|(lo, hi)| format!("[{lo},{hi}]"))
            .collect::<Vec<_>>()
            .join(",");
        let table = format!("def hidden_ranges: [{table}];");
        for (name, hook) in [
            (
                "kb-recall.sh",
                include_str!("../../../../plugins/kb-memory/hooks/kb-recall.sh"),
            ),
            (
                "kb-wake.sh",
                include_str!("../../../../plugins/kb-memory/hooks/kb-wake.sh"),
            ),
        ] {
            assert!(hook.contains(&table), "{name} must carry:\n{table}");
            assert!(hook.contains(RECALL_DATA_NOTICE), "{name}: notice line");
        }
    }

    /// The route's recall block must be the bytes `kb-recall.sh` (layout v2,
    /// the default) injects for the same pack. The fixture was captured from
    /// the hook itself; `test-recall-layout.sh` pins the hook side of it.
    #[test]
    fn compose_text_matches_the_v2_hook_golden() {
        let hits = vec![
        hit(
            "kb",
            "a1b2c3d4e5f6",
            "demo-repo build cache setup",
            Some("installed 2026-08-01; measured a modest speedup of roughly 15% (not the hoped-for 60%) because the build host is disk-bound not compute-bound; the parallel-jobs convention only helps once the scheduler is tuned, and the stale-lock gotcha bites when a build is killed mid-link rather than left to finish naturally.".to_string()),
            false,
            false,
            0,
        ),
        hit(
            "main",
            "0f0f0f0f0f0f",
            "Wrong port for the staging service",
            Some("the staging service binds 127.0.0.1:9000 in the demo env and a spare port everywhere else; never curl 9000 from a test, and never bind it either — the demo container owns it and a bind fails closed, not shared.".to_string()),
            true,
            false,
            1,
        ),
        hit(
            "kb",
            "111111111111",
            "demo-repo fixture builds are IO-bound, not CPU-bound",
            Some("the demo-repo build tree and its fixture corpus share one disk, so a parallel build starves the test run; tuned by pruning a background index job, switching the disk scheduler and lowering swap use.".to_string()),
            false,
            false,
            0,
        ),
        hit(
            "kb",
            "222222222222",
            "demo-repo CI workflow facts",
            Some("sign-off needs a signed commit; the lint step runs before tests so a lint failure masks test failures; the main workflow only triggers on PRs to main, so stacked PRs run signature checks only.".to_string()),
            false,
            true,
            0,
        ),
        hit(
            "main",
            "333333333333",
            "Demo service file-descriptor ceiling",
            Some("a long soak run exhausted the demo service's file descriptors and every request failed with too many open files; the fix is raising the descriptor limit and restarting the service.".to_string()),
            false,
            false,
            0,
        ),
        ];
        let golden =
            include_str!("../../../../plugins/kb-memory/hooks/tests/fixtures/recall-layout-v2.txt");
        assert_eq!(
            compose_text(&hits, "no prior context"),
            golden.trim_end_matches('\n')
        );
    }
}

#[cfg(test)]
mod peer_tests {
    use super::*;

    /// v0.44 X6 - the peer is read from request extensions; a request that
    /// carries no `ConnectInfo` yields `None`, which `is_loopback_origin`
    /// treats as NOT loopback (fail closed, invariant #3). The old extractor
    /// form turned that same request into a 500 instead.
    #[test]
    fn missing_connect_info_fails_closed_instead_of_extracting() {
        let mut ext = axum::http::Extensions::new();
        assert_eq!(peer_ip(&ext), None);
        assert!(!crate::middleware::is_loopback_origin(
            peer_ip(&ext),
            &HeaderMap::new(),
            &[]
        ));
        ext.insert(ConnectInfo(std::net::SocketAddr::from((
            [127, 0, 0, 1],
            4000,
        ))));
        assert_eq!(peer_ip(&ext), Some("127.0.0.1".parse().unwrap()));
        assert!(crate::middleware::is_loopback_origin(
            peer_ip(&ext),
            &HeaderMap::new(),
            &[]
        ));
    }
}
