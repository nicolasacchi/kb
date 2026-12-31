//! kbt2 DISP41 (sessctl unit U4.1) — answer a Claude `AskUserQuestion` from
//! outside the terminal.
//!
//! The daemon half of the `kb-ask.sh` PreToolUse hook. The hook posts the
//! question, waits a short, bounded time and, only if an answer arrives,
//! prints Claude Code's `permissionDecision: allow` + `updatedInput` (S2:
//! the TUI then skips its own dialog and the model receives the answer).
//! Everything else leaves the native dialog in charge, so the human at the
//! terminal can always answer there.
//!
//! The flow, with the routes:
//!
//! 1. `POST /api/dispatch/question` (hook side) records ONE `ask` row: from
//!    and to the asking session (a CLAIMED label, never the operator), no
//!    body, `answers{tool: "AskUserQuestion", args_scrubbed: <questions>}`,
//!    consent `free`. The row is NEVER delivered anywhere (nothing in the
//!    delivery service reads it); it only sits `queued` so the board can
//!    offer it. A newer question of the same session cancels the older one.
//! 2. `POST /api/dispatch` `{kind:"answer", of:"d-N", options:[label,..]}`
//!    (`routes::dispatch_send` parses, [`do_answer`] runs): one `answer` row
//!    per attempt. The OPERATOR's tap is `free`. Any AGENT's answer is always
//!    `pending-operator`: the existing consent card names the agent and the
//!    chosen option, and only `dispatch_ops::approve` (zero edits) releases
//!    it. Labels are matched EXACTLY against the recorded set; free text
//!    ("Type something"), multi-select and a wrong number of labels are
//!    refused 400 `option-not-offered` / `question-unsupported`.
//! 3. `GET /api/dispatch/question/{id}?session_id=` (hook side, polled) says
//!    `pending`, `answered` (ONCE, with the labels), `stale` or `expired`.
//!    Delivering an answer writes `outcome{delivered, question-answered}` on
//!    the question; a second poll therefore reads `stale`.
//! 4. `POST /api/dispatch/question/{id}/giveup` (hook side, best effort on
//!    its timeout) closes the question `expired / hook-timeout`; it is a
//!    final poll, so an answer that landed in the last second is returned
//!    instead of lost.
//!
//! STALE-BLOCK: an answer whose question is not pending (answered natively
//! so the hook gave up, expired, superseded) is refused `stale-block`. At
//! request time that is a 409; for an answer that was waiting for the
//! operator, closing the question refuses its still-open answers
//! `outcome{refused, stale-block}` (this module, never `dispatch_ops`), so a
//! late Approve finds a refused act, not a deliverable one. A daemon task per
//! question expires it `ask_wait_secs + 10 s` after it was recorded.
//!
//! Posture: the three hook-side routes (record, poll, giveup) are
//! LOOPBACK-ONLY (the same `preflight` as the claim seam) and answer a
//! bodiless 404 unless `[dispatch] enabled` AND `[dispatch] ask_hook` are on.
//! The answer itself is `POST /api/dispatch kind=answer`, not a hook route. A
//! global pause refuses the record (503) and every answer; a hands-off
//! session refuses both. Question text is
//! scrubbed with the ledger's secrets floor and capped (2 KiB a question,
//! 4 questions, 8 options, 128 bytes a label). No LLM, no scoring: the rows
//! are surfaced, never ranked.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::Extension;
use kb_core::dispatch::{
    derive_state, Actor, Consent, DerivedState, DispatchLedger, FromKind, Kind, NewAnswers, NewRow,
    OutcomeState, Row, Strength, Target,
};
use serde::{Deserialize, Serialize};

use crate::dispatch_delivery::{AuditCtx, PolicyView};
use crate::live_asks::{AskKey, AskWhich};
use crate::middleware::Identity;
use crate::routes::dispatch_claim::{open_ledger, preflight, rate_check, ADMIT_SEAM};
use crate::routes::dispatch_send::{act_id_ok, base_refusal, refused, Cx};
use crate::routes::dispatch_start::{
    append_blocking, bad_request, bodiless_404, ensure_service, internal_problem, marker_id_ok,
    no_store_json, problem, read_rows, refuse_row, sender_harness, ERR_DISPATCH_PAUSED,
};
use crate::state::KbHandles;

/// The tool a question row names.
pub const TOOL: &str = "AskUserQuestion";

/// Most questions in one `AskUserQuestion` call.
const MAX_QUESTIONS: usize = 4;
/// Most options in one question.
const MAX_OPTIONS: usize = 8;
/// Most bytes of one question text.
const QUESTION_MAX_BYTES: usize = 2048;
/// Most bytes of a header or an option label.
const LABEL_MAX_BYTES: usize = 128;
/// A question outlives the hook's wait by this much, then it expires.
const GRACE_SECS: i64 = 10;

const ERR_UNKNOWN_ACT: &str = "urn:kb:errors:dispatch-unknown";
const ERR_STALE_BLOCK: &str = "urn:kb:errors:stale-block";
const ERR_OPTION_NOT_OFFERED: &str = "urn:kb:errors:option-not-offered";
const ERR_QUESTION_UNSUPPORTED: &str = "urn:kb:errors:question-unsupported";
const ERR_HANDS_OFF: &str = "urn:kb:errors:hands-off";

// ---------------------------------------------------------------------------
// Shapes
// ---------------------------------------------------------------------------

/// One recorded question: what the dialog would have shown. The stored
/// `args_scrubbed` of a question row is a JSON array of these.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionShape {
    #[serde(default)]
    pub header: String,
    pub question: String,
    pub options: Vec<String>,
}

/// The `question` field of an act on the board wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QuestionWire {
    pub questions: Vec<QuestionShape>,
}

/// `POST /api/dispatch/question` body.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordBody {
    session_id: String,
    questions: Vec<QuestionIn>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct QuestionIn {
    #[serde(default)]
    header: String,
    question: String,
    options: Vec<String>,
    #[serde(default)]
    multi_select: bool,
}

/// `200` body of a record.
#[derive(Debug, Serialize)]
pub struct RecordReply {
    pub id: String,
    pub wait_secs: u64,
    pub enabled: bool,
}

/// One chosen label, with the question it answers.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct AnswerItem {
    pub question: String,
    pub label: String,
}

/// `200` body of a poll or a giveup.
#[derive(Debug, Serialize)]
pub struct PollReply {
    pub id: String,
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answers: Option<Vec<AnswerItem>>,
}

/// Body of a giveup.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GiveupBody {
    session_id: String,
}

#[derive(Debug, Deserialize)]
pub struct PollQuery {
    #[serde(default)]
    pub session_id: Option<String>,
}

// ---------------------------------------------------------------------------
// Pure helpers (unit-tested)
// ---------------------------------------------------------------------------

/// True when `r` is a question row of this module: a body-less `ask` that
/// names [`TOOL`]. (A DISP36 side question always carries a body.)
pub(crate) fn is_question(r: &Row) -> bool {
    r.kind == Kind::Ask && r.body.is_none() && r.answers.as_ref().is_some_and(|a| a.tool == TOOL)
}

/// The recorded questions of a question row, or `None` when the stored text
/// does not parse (it never serves an answer then).
pub(crate) fn shapes(r: &Row) -> Option<Vec<QuestionShape>> {
    if !is_question(r) {
        return None;
    }
    let v: Vec<QuestionShape> = serde_json::from_str(&r.answers.as_ref()?.args_scrubbed).ok()?;
    (!v.is_empty()).then_some(v)
}

/// The board wire of a question row.
pub(crate) fn question_wire(r: &Row) -> Option<QuestionWire> {
    shapes(r).map(|questions| QuestionWire { questions })
}

/// Why `options` cannot answer `shapes`, or `Ok`: one label per question,
/// each EXACTLY one of that question's recorded labels.
pub(crate) fn match_options(shapes: &[QuestionShape], options: &[String]) -> Result<(), String> {
    if options.len() != shapes.len() {
        return Err(format!(
            "this question set needs exactly {} option label(s), one per question, in order",
            shapes.len()
        ));
    }
    for (i, (shape, label)) in shapes.iter().zip(options).enumerate() {
        if !shape.options.iter().any(|o| o == label) {
            return Err(format!(
                "option {} is not one of the offered labels (free text is not supported)",
                i + 1
            ));
        }
    }
    Ok(())
}

/// Where a question stands, derived from the ledger alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Status {
    /// Waiting for an answer.
    Pending,
    /// A released answer (the operator's tap, or an approved agent answer)
    /// that the hook has not taken yet.
    Answered {
        answer_id: String,
        labels: Vec<String>,
    },
    /// Answered already, superseded, or otherwise closed.
    Stale,
    /// Expired (the hook gave up, or the daemon's timer fired).
    Expired,
}

/// The answers of `qid` that can still be released or taken: derived
/// `pending-operator` or `queued`, in seq order.
fn open_answers<'a>(rows: &'a [Row], qid: &str) -> Vec<&'a Row> {
    let mut v: Vec<&Row> = rows
        .iter()
        .filter(|r| r.kind == Kind::Answer && r.of.as_deref() == Some(qid))
        .filter(|r| {
            matches!(
                derive_state(r.seq, rows),
                Some(DerivedState::PendingOperator | DerivedState::Queued)
            )
        })
        .collect();
    v.sort_by_key(|r| r.seq);
    v
}

/// The labels an answer row carries.
fn answer_labels(r: &Row) -> Option<Vec<String>> {
    serde_json::from_str(&r.answers.as_ref()?.args_scrubbed).ok()
}

pub(crate) fn status(rows: &[Row], q: &Row) -> Status {
    match derive_state(q.seq, rows) {
        Some(DerivedState::Queued) => {
            let want = shapes(q).map(|s| s.len());
            for a in open_answers(rows, &q.id) {
                if derive_state(a.seq, rows) != Some(DerivedState::Queued) {
                    continue;
                }
                match answer_labels(a) {
                    Some(labels) if Some(labels.len()) == want => {
                        return Status::Answered {
                            answer_id: a.id.clone(),
                            labels,
                        };
                    }
                    _ => {}
                }
            }
            Status::Pending
        }
        Some(DerivedState::Expired) => Status::Expired,
        _ => Status::Stale,
    }
}

/// True once a question has outlived its hook's wait plus the grace.
pub(crate) fn overdue(q: &Row, now: i64, wait_secs: u64) -> bool {
    now - q.at >= wait_secs as i64 + GRACE_SECS
}

/// The one-line form of a question for the board's `text`.
pub(crate) fn one_line(q: &str) -> String {
    let flat: String = q
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > 160 {
        let cut: String = flat.chars().take(157).collect();
        format!("{cut}...")
    } else {
        flat
    }
}

/// Validate and shape a record body. `Err` is the 400.
#[allow(clippy::result_large_err)]
fn validate(body: &RecordBody) -> Result<Vec<QuestionShape>, Response<Body>> {
    if body.questions.is_empty() || body.questions.len() > MAX_QUESTIONS {
        return Err(bad_request("a question set needs 1 to 4 questions"));
    }
    let mut out = Vec::new();
    for q in &body.questions {
        if q.multi_select {
            return Err(problem(
                ERR_QUESTION_UNSUPPORTED,
                StatusCode::BAD_REQUEST,
                "multi-select questions are not supported; the native dialog answers them",
            ));
        }
        if q.question.trim().is_empty() || q.question.len() > QUESTION_MAX_BYTES {
            return Err(bad_request("a question is empty or over 2 KiB"));
        }
        if q.header.len() > LABEL_MAX_BYTES {
            return Err(bad_request("a header is over 128 bytes"));
        }
        if q.options.is_empty() || q.options.len() > MAX_OPTIONS {
            return Err(bad_request("a question needs 1 to 8 options"));
        }
        if q.options
            .iter()
            .any(|o| o.trim().is_empty() || o.len() > LABEL_MAX_BYTES)
        {
            return Err(bad_request("an option label is empty or over 128 bytes"));
        }
        out.push(QuestionShape {
            header: q.header.clone(),
            question: q.question.clone(),
            options: q.options.clone(),
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Plumbing
// ---------------------------------------------------------------------------

fn daemon_actor() -> Actor {
    Actor {
        kind: FromKind::Unknown,
        id: "daemon".into(),
        harness: String::new(),
        strength: Strength::Claimed,
    }
}

fn unknown_act(id: &str) -> Response<Body> {
    problem(
        ERR_UNKNOWN_ACT,
        StatusCode::NOT_FOUND,
        format!("no dispatch question {id}"),
    )
}

/// `(on, wait_secs)`: the tier AND the ask hook are on, and the wait.
async fn gate_config(state: &Arc<KbHandles>) -> Option<u64> {
    let cfg = state.config.read().await;
    (cfg.dispatch.enabled() && cfg.dispatch.ask_hook()).then(|| cfg.dispatch.ask_wait_secs())
}

/// Append one daemon `outcome` row of `of`.
async fn append_outcome(
    state: &Arc<KbHandles>,
    ledger: &Arc<DispatchLedger>,
    of: &str,
    st: OutcomeState,
    reason: &str,
    now: i64,
) -> bool {
    let (of2, why) = (of.to_string(), reason.to_string());
    let res = append_blocking(state, ledger, move |l| {
        let mut row = NewRow::new(now, Kind::Outcome, daemon_actor());
        row.of = Some(of2);
        row.state = Some(st);
        row.reason = Some(why);
        row.consent = Consent::Free;
        l.append(row)
    })
    .await;
    if let Err(e) = &res {
        tracing::warn!(act = %of, error = %e, "dispatch question outcome row failed");
    }
    res.is_ok()
}

/// Refuse every still-open answer of `qid` except `keep`:
/// `outcome{refused, stale-block}`.
async fn refuse_open_answers(
    state: &Arc<KbHandles>,
    ledger: &Arc<DispatchLedger>,
    rows: &[Row],
    qid: &str,
    keep: Option<&str>,
    now: i64,
) {
    for a in open_answers(rows, qid) {
        if keep == Some(a.id.as_str()) {
            continue;
        }
        append_outcome(
            state,
            ledger,
            &a.id,
            OutcomeState::Refused,
            "stale-block",
            now,
        )
        .await;
    }
}

/// Close a pending question and refuse the answers still waiting on it.
async fn close_question(
    state: &Arc<KbHandles>,
    ledger: &Arc<DispatchLedger>,
    rows: &[Row],
    q: &Row,
    st: OutcomeState,
    reason: &str,
    now: i64,
) {
    append_outcome(state, ledger, &q.id, st, reason, now).await;
    refuse_open_answers(state, ledger, rows, &q.id, None, now).await;
    // The dialog of the program comes now.
    state.terminals.asks.gave_up(&q.from.id);
}

/// A daemon task that expires `id` `after` seconds from now when it is still
/// open. Nothing is spawned beyond this task; it ends with the daemon.
fn spawn_expiry(state: &Arc<KbHandles>, id: String, after: u64) {
    let st = state.clone();
    tokio::spawn(async move {
        let mut shutdown = st.shutdown.subscribe();
        tokio::select! {
            _ = async { let _ = shutdown.wait_for(|&d| d).await; } => {}
            _ = tokio::time::sleep(Duration::from_secs(after)) => {
                expire_if_open(&st, &id).await;
            }
        }
    });
}

/// While the hook of `q` waits, no dialog is on the screen: a look at it says
/// nothing of this question.
fn hold(state: &KbHandles, q: &Row, wait: u64) {
    let wait = i64::try_from(wait).unwrap_or_default();
    let until = (q.at + wait + GRACE_SECS).saturating_mul(1000);
    state.terminals.asks.hold(&q.from.id, until);
}

async fn expire_if_open(state: &Arc<KbHandles>, id: &str) {
    let Ok(ledger) = open_ledger(state).await else {
        return;
    };
    let _guard = state.dispatch_start.lock.lock().await;
    let Ok(rows) = read_rows(&ledger).await else {
        return;
    };
    let Some(q) = rows.iter().find(|r| r.id == id && is_question(r)) else {
        return;
    };
    if matches!(status(&rows, q), Status::Pending | Status::Answered { .. }) {
        let now = chrono::Utc::now().timestamp();
        close_question(state, &ledger, &rows, q, OutcomeState::Expired, "ttl", now).await;
    }
}

/// Boot: the daemon that held a question is gone, and with it the timer that
/// would have ended it. Whoever answered in the terminal meanwhile told nobody. So
/// every question still open is ended `expired / restart` now, not when the ledger
/// is used next: a hook that still waits then leaves, and its dialog opens.
pub(crate) async fn expire_on_boot(state: &Arc<KbHandles>) -> usize {
    if !state.config.read().await.dispatch.enabled() {
        return 0;
    }
    let Ok(ledger) = open_ledger(state).await else {
        return 0;
    };
    let _guard = state.dispatch_start.lock.lock().await;
    // A route was here first and has ended them; what is open is new.
    if state.dispatch_start.current().is_some() {
        return 0;
    }
    let Ok(rows) = read_rows(&ledger).await else {
        return 0;
    };
    let now = chrono::Utc::now().timestamp();
    let mut n = 0;
    for q in rows.iter().filter(|r| is_question(r)) {
        if !matches!(status(&rows, q), Status::Pending | Status::Answered { .. }) {
            continue;
        }
        state.terminals.after_start.hook_waited(&q.from.id);
        close_question(
            state,
            &ledger,
            &rows,
            q,
            OutcomeState::Expired,
            "restart",
            now,
        )
        .await;
        n += 1;
    }
    n
}

// ---------------------------------------------------------------------------
// Record
// ---------------------------------------------------------------------------

/// `POST /api/dispatch/question`.
pub async fn record(
    State(state): State<Arc<KbHandles>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    let Some(wait) = gate_config(&state).await else {
        return bodiless_404();
    };
    if let Err(e) = preflight(&state, peer, &headers, &body, &identity, ADMIT_SEAM).await {
        return e;
    }
    let parsed: RecordBody = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(_) => return bad_request("malformed question body"),
    };
    if !marker_id_ok(&parsed.session_id) {
        return bad_request("session_id must be a plain token");
    }
    let shapes = match validate(&parsed) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let args = match serde_json::to_string(&shapes) {
        Ok(a) => a,
        Err(_) => return internal_problem(),
    };
    let sid = parsed.session_id;
    let now = chrono::Utc::now().timestamp();
    let before = state.dispatch_start.claims.note_attempt(&sid, now);
    let Ok(ledger) = open_ledger(&state).await else {
        return internal_problem();
    };
    let _guard = state.dispatch_start.lock.lock().await;
    let _svc = ensure_service(&state, &ledger).await;
    let rows = match read_rows(&ledger).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "dispatch ledger could not be read");
            return internal_problem();
        }
    };
    let harness = match sender_harness(&state, &sid) {
        h if h.is_empty() => "claude".to_string(),
        h => h,
    };
    let actor = Actor {
        kind: FromKind::Session,
        id: sid.clone(),
        harness: harness.clone(),
        strength: Strength::Claimed,
    };
    if let Err(e) = rate_check(&rows, &actor, before, now) {
        return e;
    }
    let policy = PolicyView::from_rows(&rows);
    if policy.paused() {
        return problem(
            ERR_DISPATCH_PAUSED,
            StatusCode::SERVICE_UNAVAILABLE,
            "dispatch-paused: the native dialog decides",
        );
    }
    if policy.is_hands_off(&sid) {
        return problem(
            ERR_HANDS_OFF,
            StatusCode::CONFLICT,
            "hands-off: the native dialog decides",
        );
    }
    // A newer question of the same session cancels the older ones.
    for old in rows.iter().filter(|r| {
        is_question(r)
            && r.from.id == sid
            && derive_state(r.seq, &rows) == Some(DerivedState::Queued)
    }) {
        close_question(
            &state,
            &ledger,
            &rows,
            old,
            OutcomeState::Cancelled,
            "superseded",
            now,
        )
        .await;
    }
    let first = shapes
        .first()
        .map(|s| s.question.clone())
        .unwrap_or_default();
    let (from, to) = (
        actor,
        Target {
            session_id: Some(sid.clone()),
            term_id: None,
            harness,
            cwd_basename: String::new(),
        },
    );
    let res = append_blocking(&state, &ledger, move |l| {
        let mut row = NewRow::new(now, Kind::Ask, from);
        row.to = Some(to);
        row.answers = Some(NewAnswers {
            tool: TOOL,
            args_raw: &args,
            question: Some(&first),
        });
        row.consent = Consent::Free;
        l.append(row)
    })
    .await;
    let row = match res {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "dispatch question append failed");
            return internal_problem();
        }
    };
    spawn_expiry(&state, row.id.clone(), wait + GRACE_SECS as u64);
    hold(&state, &row, wait);
    no_store_json(
        StatusCode::OK,
        &RecordReply {
            id: row.id,
            wait_secs: wait,
            enabled: true,
        },
    )
}

// ---------------------------------------------------------------------------
// Poll + giveup
// ---------------------------------------------------------------------------

/// Settle one question for its asker: deliver an answer (once), expire an
/// overdue or abandoned question, or report where it stands. Called with the
/// start lock held.
async fn settle(
    state: &Arc<KbHandles>,
    ledger: &Arc<DispatchLedger>,
    rows: &[Row],
    q: &Row,
    wait: u64,
    final_poll: bool,
    now: i64,
) -> Result<PollReply, Response<Body>> {
    let mut st = status(rows, q);
    if st == Status::Pending && (final_poll || overdue(q, now, wait)) {
        let reason = if final_poll { "hook-timeout" } else { "ttl" };
        close_question(state, ledger, rows, q, OutcomeState::Expired, reason, now).await;
        st = Status::Expired;
    }
    let reply = |word: &'static str, answers: Option<Vec<AnswerItem>>| PollReply {
        id: q.id.clone(),
        state: word,
        answers,
    };
    Ok(match st {
        Status::Pending => {
            // Also after a restart, which forgot it.
            hold(state, q, wait);
            reply("pending", None)
        }
        Status::Expired => reply("expired", None),
        Status::Stale => reply("stale", None),
        Status::Answered { answer_id, labels } => {
            let Some(shapes) = shapes(q) else {
                return Ok(reply("stale", None));
            };
            // The question first: a second poll must read `stale`.
            if !append_outcome(
                state,
                ledger,
                &q.id,
                OutcomeState::Delivered,
                "question-answered",
                now,
            )
            .await
            {
                return Err(internal_problem());
            }
            append_outcome(
                state,
                ledger,
                &answer_id,
                OutcomeState::Delivered,
                "question-answered",
                now,
            )
            .await;
            refuse_open_answers(state, ledger, rows, &q.id, Some(&answer_id), now).await;
            let which = AskWhich::Of(AskKey {
                tool: TOOL.to_string(),
                ..AskKey::default()
            });
            let now_ms = chrono::Utc::now().timestamp_millis();
            let registry = &state.live_registry;
            let closed = registry.close_questions(&q.from.id, &which, i64::MAX, now_ms);
            crate::routes::sessions::emit_asks(state, closed.as_ref());
            state.terminals.asks.release(&q.from.id);
            let items = shapes
                .iter()
                .zip(labels)
                .map(|(s, label)| AnswerItem {
                    question: s.question.clone(),
                    label,
                })
                .collect();
            reply("answered", Some(items))
        }
    })
}

/// What poll and giveup share once the question is found.
struct Open<'a> {
    /// The start lock, held for the whole request.
    _guard: tokio::sync::MutexGuard<'a, ()>,
    ledger: Arc<DispatchLedger>,
    rows: Vec<Row>,
    q: Row,
    wait: u64,
}

/// The shared front of poll and giveup: gate, preflight, ids, lock, rows,
/// the question and its asker. `Err` is the answer.
#[allow(clippy::result_large_err)]
async fn open_question<'a>(
    state: &'a Arc<KbHandles>,
    peer: SocketAddr,
    headers: &HeaderMap,
    body: &Bytes,
    identity: &Identity,
    id: &str,
    sid: Option<&str>,
) -> Result<Open<'a>, Response<Body>> {
    let Some(wait) = gate_config(state).await else {
        return Err(bodiless_404());
    };
    preflight(state, peer, headers, body, identity, ADMIT_SEAM).await?;
    let Some(sid) = sid else {
        return Err(bad_request("session_id is required"));
    };
    if !marker_id_ok(sid) {
        return Err(bad_request("session_id must be a plain token"));
    }
    if !act_id_ok(id) {
        return Err(unknown_act(id));
    }
    let Ok(ledger) = open_ledger(state).await else {
        return Err(internal_problem());
    };
    let guard = state.dispatch_start.lock.lock().await;
    let _svc = ensure_service(state, &ledger).await;
    let rows = match read_rows(&ledger).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "dispatch ledger could not be read");
            return Err(internal_problem());
        }
    };
    let Some(q) = rows
        .iter()
        .find(|r| r.id == id && is_question(r) && r.from.id == sid)
        .cloned()
    else {
        return Err(unknown_act(id));
    };
    Ok(Open {
        _guard: guard,
        ledger,
        rows,
        q,
        wait,
    })
}

/// `GET /api/dispatch/question/{id}?session_id=`.
pub async fn poll(
    State(state): State<Arc<KbHandles>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<PollQuery>,
) -> Response<Body> {
    let open = match open_question(
        &state,
        peer,
        &headers,
        &Bytes::new(),
        &identity,
        &id,
        q.session_id.as_deref(),
    )
    .await
    {
        Ok(o) => o,
        Err(e) => return e,
    };
    let now = chrono::Utc::now().timestamp();
    match settle(
        &state,
        &open.ledger,
        &open.rows,
        &open.q,
        open.wait,
        false,
        now,
    )
    .await
    {
        Ok(r) => no_store_json(StatusCode::OK, &r),
        Err(e) => e,
    }
}

/// `POST /api/dispatch/question/{id}/giveup`.
pub async fn giveup(
    State(state): State<Arc<KbHandles>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    let parsed: GiveupBody = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(_) => {
            // The gate answers first: a disabled daemon never says more, and
            // a page that is not the app's own is refused as for a good body.
            if gate_config(&state).await.is_none() {
                return bodiless_404();
            }
            if let Err(e) = crate::routes::dispatch_start::page_origin_gate(&state, &headers) {
                return e;
            }
            return bad_request("malformed giveup body");
        }
    };
    let open = match open_question(
        &state,
        peer,
        &headers,
        &body,
        &identity,
        &id,
        Some(&parsed.session_id),
    )
    .await
    {
        Ok(o) => o,
        Err(e) => return e,
    };
    let now = chrono::Utc::now().timestamp();
    match settle(
        &state,
        &open.ledger,
        &open.rows,
        &open.q,
        open.wait,
        true,
        now,
    )
    .await
    {
        Ok(r) => no_store_json(StatusCode::OK, &r),
        Err(e) => e,
    }
}

// ---------------------------------------------------------------------------
// Answer (called from `routes::dispatch_send::handle`)
// ---------------------------------------------------------------------------

/// `POST /api/dispatch` `kind=answer`. The `[dispatch]`-off 404, the size cap
/// and the caller classification are already done. An unknown question or an
/// option that was not offered is a 400/404 with NOTHING written; every
/// other refusal writes the answer row first and then `outcome{refused}`.
pub(crate) async fn do_answer(cx: &Cx<'_>, of: &str, options: &[String]) -> Response<Body> {
    let ask_on = cx.state.config.read().await.dispatch.ask_hook();
    if !ask_on {
        return bodiless_404();
    }
    let Some(q) = cx
        .rows
        .iter()
        .find(|r| r.id == of && is_question(r))
        .cloned()
    else {
        return unknown_act(of);
    };
    let Some(shapes) = shapes(&q) else {
        return problem(
            ERR_QUESTION_UNSUPPORTED,
            StatusCode::BAD_REQUEST,
            "the recorded question cannot be read back",
        );
    };
    if let Err(why) = match_options(&shapes, options) {
        return problem(ERR_OPTION_NOT_OFFERED, StatusCode::BAD_REQUEST, why);
    }
    let consent = if cx.operator {
        Consent::Free
    } else {
        // An agent's answer ALWAYS goes through the operator's tap.
        Consent::Operator
    };
    let args = match serde_json::to_string(options) {
        Ok(a) => a,
        Err(_) => return internal_problem(),
    };
    let first = shapes
        .first()
        .map(|s| s.question.clone())
        .unwrap_or_default();
    let (from, at) = (cx.actor.clone(), cx.now);
    let to = Target {
        session_id: Some(q.from.id.clone()),
        term_id: None,
        harness: q.from.harness.clone(),
        cwd_basename: String::new(),
    };
    let (qid, depth, root) = (
        q.id.clone(),
        q.depth,
        Some(q.root.clone().unwrap_or_else(|| q.id.clone())),
    );
    let res = append_blocking(cx.state, cx.ledger, move |l| {
        let mut row = NewRow::new(at, Kind::Answer, from);
        row.to = Some(to);
        row.parent = Some(qid.clone());
        row.depth = depth;
        row.root = root;
        row.of = Some(qid);
        row.answers = Some(NewAnswers {
            tool: TOOL,
            args_raw: &args,
            question: Some(&first),
        });
        row.consent = consent;
        l.append(row)
    })
    .await;
    let act = match res {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "dispatch answer append failed");
            return internal_problem();
        }
    };
    // Pause and the per-sender rate cap first (an answer types into a
    // session), then who may answer what.
    if let Some(reason) = base_refusal(cx, true) {
        return refused(cx, &act, reason, None).await;
    }
    if !cx.operator {
        if cx.sender_sid.as_deref() == Some(q.from.id.as_str()) {
            return refused(cx, &act, "self-direction", None).await;
        }
        if PolicyView::from_rows(&cx.rows).is_hands_off(&q.from.id) {
            return refused(cx, &act, "hands-off", None).await;
        }
    }
    let wait = cx.state.config.read().await.dispatch.ask_wait_secs();
    if status(&cx.rows, &q) != Status::Pending || overdue(&q, cx.now, wait) {
        refuse_row(cx.state, cx.ledger, &act, "stale-block", cx.now).await;
        return problem(
            ERR_STALE_BLOCK,
            StatusCode::CONFLICT,
            format!("{of} is no longer waiting for an answer (answered, expired or replaced)"),
        );
    }
    if consent == Consent::Operator {
        AuditCtx::from_row(&act).emit("pending-operator");
        return crate::routes::dispatch_send::accepted(
            cx,
            &act.id,
            Some(
                "waiting for the operator: an agent's answer to a question always needs their \
                 tap, and the question closes soon after it was asked",
            ),
        )
        .await;
    }
    crate::routes::dispatch_send::accepted(
        cx,
        &act.id,
        Some("recorded; the asking session's hook takes it on its next poll"),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::dispatch::Body as RowBody;

    fn actor(kind: FromKind, id: &str) -> Actor {
        Actor {
            kind,
            id: id.into(),
            harness: "claude".into(),
            strength: Strength::Claimed,
        }
    }

    fn shape(q: &str, opts: &[&str]) -> QuestionShape {
        QuestionShape {
            header: "H".into(),
            question: q.into(),
            options: opts.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn question(seq: u64, at: i64, shapes: &[QuestionShape]) -> Row {
        Row {
            seq,
            id: format!("d-{seq}"),
            at,
            kind: Kind::Ask,
            from: actor(FromKind::Session, "s-1"),
            to: None,
            parent: None,
            depth: 0,
            root: None,
            body: None,
            answers: Some(kb_core::dispatch::Answers {
                tool: TOOL.into(),
                args_scrubbed: serde_json::to_string(shapes).unwrap(),
                args_sha: String::new(),
                question: None,
            }),
            rule_id: None,
            of: None,
            state: None,
            reason: None,
            consent: Consent::Free,
        }
    }

    fn answer(seq: u64, of: &str, labels: &[&str], consent: Consent) -> Row {
        let mut r = question(seq, 1_000, &[]);
        r.kind = Kind::Answer;
        r.of = Some(of.into());
        r.consent = consent;
        r.from = actor(FromKind::Operator, "op");
        r.answers.as_mut().unwrap().args_scrubbed = serde_json::to_string(labels).unwrap();
        r
    }

    fn outcome(seq: u64, of: &str, st: OutcomeState, reason: &str) -> Row {
        let mut r = question(seq, 1_000, &[]);
        r.kind = Kind::Outcome;
        r.answers = None;
        r.of = Some(of.into());
        r.state = Some(st);
        r.reason = Some(reason.into());
        r
    }

    fn approve(seq: u64, of: &str) -> Row {
        let mut r = outcome(seq, of, OutcomeState::Queued, "");
        r.kind = Kind::Approve;
        r.state = None;
        r.reason = None;
        r.from = actor(FromKind::Operator, "op");
        r
    }

    #[test]
    fn a_question_row_is_a_bodiless_ask_naming_the_tool() {
        let q = question(1, 1_000, &[shape("Pick?", &["Red", "Green"])]);
        assert!(is_question(&q));
        let mut with_body = q.clone();
        with_body.body = Some(RowBody {
            scrubbed: "x".into(),
            sha256: String::new(),
            len: 1,
        });
        assert!(!is_question(&with_body), "a side question carries a body");
        let mut other_tool = q.clone();
        other_tool.answers.as_mut().unwrap().tool = "Bash".into();
        assert!(!is_question(&other_tool));
        let mut send = q;
        send.kind = Kind::Send;
        assert!(!is_question(&send));
    }

    #[test]
    fn options_match_by_exact_label_one_per_question() {
        let s = vec![shape("A?", &["Red", "Green"]), shape("B?", &["Yes", "No"])];
        let ok =
            |o: &[&str]| match_options(&s, &o.iter().map(|x| x.to_string()).collect::<Vec<_>>());
        assert!(ok(&["Green", "No"]).is_ok());
        assert!(ok(&["Green"]).is_err(), "one label per question");
        assert!(ok(&["Green", "No", "Yes"]).is_err());
        assert!(ok(&["green", "No"]).is_err(), "exact, case-sensitive");
        assert!(
            ok(&["Type something", "No"]).is_err(),
            "free text is not offered"
        );
        assert!(
            ok(&["Red", "Green"]).is_err(),
            "a label of another question"
        );
    }

    #[test]
    fn status_walks_pending_answered_stale_expired() {
        let q = question(1, 1_000, &[shape("Pick?", &["Red", "Green"])]);
        assert_eq!(status(std::slice::from_ref(&q), &q), Status::Pending);

        // The operator's free answer is released at once.
        let a = answer(2, "d-1", &["Green"], Consent::Free);
        let rows = vec![q.clone(), a.clone()];
        assert_eq!(
            status(&rows, &q),
            Status::Answered {
                answer_id: "d-2".into(),
                labels: vec!["Green".into()]
            }
        );

        // An agent's answer is pending-operator until the approve row.
        let ag = answer(2, "d-1", &["Green"], Consent::Operator);
        let rows = vec![q.clone(), ag.clone()];
        assert_eq!(
            status(&rows, &q),
            Status::Pending,
            "an unapproved answer is not an answer"
        );
        let rows = vec![q.clone(), ag, approve(3, "d-2")];
        assert!(matches!(status(&rows, &q), Status::Answered { .. }));

        // Delivered question: stale. Expired: expired. Cancelled: stale.
        let rows = vec![
            q.clone(),
            a,
            outcome(3, "d-1", OutcomeState::Delivered, "question-answered"),
        ];
        assert_eq!(status(&rows, &q), Status::Stale);
        let rows = vec![q.clone(), outcome(2, "d-1", OutcomeState::Expired, "ttl")];
        assert_eq!(status(&rows, &q), Status::Expired);
        let rows = vec![
            q.clone(),
            outcome(2, "d-1", OutcomeState::Cancelled, "superseded"),
        ];
        assert_eq!(status(&rows, &q), Status::Stale);
    }

    #[test]
    fn a_denied_agent_answer_leaves_the_question_pending() {
        let q = question(1, 1_000, &[shape("Pick?", &["Red", "Green"])]);
        let ag = answer(2, "d-1", &["Green"], Consent::Operator);
        let mut deny = approve(3, "d-2");
        deny.kind = Kind::Deny;
        let rows = vec![q.clone(), ag, deny];
        assert_eq!(status(&rows, &q), Status::Pending);
    }

    #[test]
    fn overdue_is_the_wait_plus_the_grace() {
        let q = question(1, 1_000, &[shape("Pick?", &["Red"])]);
        assert!(!overdue(&q, 1_000 + 29, 20));
        assert!(overdue(&q, 1_000 + 30, 20));
    }

    #[test]
    fn validation_caps_and_refuses_multi_select() {
        let ok = |q: QuestionIn| RecordBody {
            session_id: "s".into(),
            questions: vec![q],
        };
        let q = |question: &str, options: Vec<&str>, multi: bool| QuestionIn {
            header: "h".into(),
            question: question.into(),
            options: options.into_iter().map(String::from).collect(),
            multi_select: multi,
        };
        assert!(validate(&ok(q("Pick?", vec!["a", "b"], false))).is_ok());
        let status_of = |b: &RecordBody| validate(b).err().map(|r| r.status());
        assert_eq!(
            status_of(&ok(q("Pick?", vec!["a", "b"], true))),
            Some(StatusCode::BAD_REQUEST)
        );
        assert!(status_of(&ok(q(&"x".repeat(2049), vec!["a"], false))).is_some());
        assert!(status_of(&ok(q("Pick?", vec!["a"; 9], false))).is_some());
        let long_label = "y".repeat(129);
        assert!(status_of(&ok(q("Pick?", vec![long_label.as_str()], false))).is_some());
        assert!(status_of(&ok(q("", vec!["a"], false))).is_some());
        let five = RecordBody {
            session_id: "s".into(),
            questions: (0..5).map(|_| q("Pick?", vec!["a"], false)).collect(),
        };
        assert!(status_of(&five).is_some());
    }

    #[test]
    fn one_line_flattens_and_caps() {
        assert_eq!(one_line("a\nb\t c"), "a b c");
        let long = "x".repeat(400);
        assert_eq!(one_line(&long).chars().count(), 160);
        assert!(one_line(&long).ends_with("..."));
    }
}
