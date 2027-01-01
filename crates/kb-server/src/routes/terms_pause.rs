//! BPH-S2 — the terminal-tier routes of "Pause to free memory":
//! `POST /api/terms/{id}/pause`, `POST /api/terms/{id}/resume`,
//! `PUT|DELETE /api/terms/{id}/keep`, `GET /api/terms/memory` and
//! `GET /api/terms/typed`.
//!
//! Terminal tier (invariant #4): every mutation passes `gate`, every read
//! `gate_read`; token callers are refused, loopback does not bypass, and there
//! is no CLI verb. Replies are typed structs (never opaque JSON).

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use kb_core::sessions::live::{LiveState, SaveState};
use kb_core::terminal_pause::ledger::{Kind, Row};
use kb_core::terminal_pause::policy::Params;
use kb_core::terminal_pause::wire::{
    TermEndReason, TermEndedBy, TermMemoryState, TermMemoryView, TermPausePhase,
};
use serde::{Deserialize, Serialize};

use crate::middleware::Identity;
use crate::routes::terms::{bad_request, no_store, runner_bad_reply, runner_down};
use crate::state::KbHandles;
use crate::terminal::binding::is_valid_term_id;
use crate::terminal::gate::{gate, gate_read, Problem, ERR_TERMINAL_NOT_FOUND};
use crate::terminal::pause::{self, PauseFail, ResumeFail, RunnerFail, Trigger};
use crate::terminal::restart;
use crate::terminal::wire::{Look, RunnerRequest, TermTyped, TermTypedAnswer};

const ERR_PAUSE_IN_PROGRESS: &str = "urn:kb:errors:pause-in-progress";
const ERR_NOT_PAUSABLE: &str = "urn:kb:errors:not-pausable";
const ERR_PAUSE_ABORTED: &str = "urn:kb:errors:pause-aborted";
const ERR_RUNNER_TOO_OLD: &str = "urn:kb:errors:runner-too-old";
const ERR_RESUME_UNAVAILABLE: &str = "urn:kb:errors:resume-unavailable";
const ERR_RESUME_CWD_MISSING: &str = "urn:kb:errors:resume-cwd-missing";
const ERR_PAUSE_LEDGER: &str = "urn:kb:errors:pause-ledger";
const ERR_CONFIRM_WORKING: &str = "urn:kb:errors:confirm-working";
const ERR_CONFIRM_UNSAVED: &str = "urn:kb:errors:confirm-unsaved";

/// The most a pause or resume body may be (each carries two small fields).
const MAX_BODY_BYTES: usize = 4 * 1024;

fn conflict(urn: &'static str, title: &'static str, detail: String) -> Response<Body> {
    no_store(Problem::response(urn, StatusCode::CONFLICT, title, detail))
}

fn conflict_with_reason(
    urn: &'static str,
    title: &'static str,
    detail: String,
    reason: &'static str,
) -> Response<Body> {
    no_store(Problem::response_with_reason(
        urn,
        StatusCode::CONFLICT,
        title,
        detail,
        reason,
    ))
}

/// The closed set of guard words a runner `aborted:<word>` can carry.
fn abort_word(w: &str) -> &'static str {
    match w {
        "input" => "input",
        "viewer" => "viewer",
        "cpu" => "cpu",
        "foreground" => "foreground",
        "composer" => "composer",
        "busy" => "busy",
        _ => "unknown",
    }
}

/// The sentence a closed resume-unavailable word reads as.
fn resume_detail(reason: &str) -> &'static str {
    match reason {
        "no_sid" => "kb does not know which session ran in it",
        "harness_unsupported" => "what ran in it is not a tool with sessions",
        "sid_unverified" => "the recorded session id is not one a resume can use",
        "record_lost" => "the exit record that held the session id is gone",
        "already_open" => "its session runs somewhere else already",
        _ => "this terminal cannot be resumed",
    }
}

fn runner_fail(f: RunnerFail) -> Response<Body> {
    match f {
        RunnerFail::Down => runner_down(),
        RunnerFail::BadReply => runner_bad_reply(),
        RunnerFail::TooOld => conflict(
            ERR_RUNNER_TOO_OLD,
            "Runner Too Old",
            "the terminal runner predates this operation; update the runner".to_string(),
        ),
        RunnerFail::Refused { code, message } => {
            let detail = format!("{code}: {message}");
            no_store(Problem::response(
                crate::terminal::gate::ERR_TERMINAL_REFUSED,
                StatusCode::BAD_GATEWAY,
                "Runner Refused",
                detail,
            ))
        }
    }
}

fn ledger_fail(e: String) -> Response<Body> {
    tracing::warn!(error = %e, "pause ledger write failed");
    no_store(Problem::response(
        ERR_PAUSE_LEDGER,
        StatusCode::INTERNAL_SERVER_ERROR,
        "Pause Ledger",
        "the pause record could not be written".to_string(),
    ))
}

// A pause the daemon accepted: the stop runs in the background and its end
// arrives as `term.pause` (paused or failed) plus `term.ended`.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub(crate) struct TermPauseReply {
    pub(crate) id: String,
    pub(crate) phase: TermPausePhase,
    pub(crate) deadline_unix: i64,
}

// The pause request body: nothing but the operator's confirmations, that a
// working session may be stopped and that one which is not saved may lose what
// was said since.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PauseBody {
    #[serde(default)]
    confirm_working: bool,
    #[serde(default)]
    confirm_unsaved: bool,
}

// The resume request body, with the meaning both have at launch. A page that
// says nothing gets the terminal back as it was.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResumeBody {
    look: Option<Look>,
    own_theme: Option<bool>,
}

// A resumed terminal's reply. `already_running` is the idempotent repeat;
// `advisory` is `memory-tight` when the host is short on memory.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub(crate) struct TermResumeReply {
    pub(crate) id: String,
    pub(crate) already_running: bool,
    pub(crate) advisory: Option<String>,
}

/// `POST /api/terms/{id}/pause` — the operator's own pause. The plan is made
/// durable and the answer is `202`; the stop itself (the runner re-verifies its
/// guards, then stops the harness through its own exit steps) runs in the
/// background and is announced on `term.pause` / `term.ended`.
pub async fn pause_term(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !is_valid_term_id(&id) {
        return bad_request("invalid terminal id");
    }
    if body.len() > MAX_BODY_BYTES {
        return bad_request("request body too large");
    }
    let parsed: PauseBody = if body.is_empty() {
        PauseBody::default()
    } else {
        match serde_json::from_slice(&body) {
            Ok(b) => b,
            Err(_) => return bad_request("malformed pause body"),
        }
    };
    // A session that is working, stalled or blocked is not paused on a stray
    // click: the operator confirms, and nothing is planned until then.
    let now = pause::now_unix();
    if let Some((row, live, _)) = state.live_registry.session_for_term(&id, now) {
        let busy_session = matches!(live, LiveState::Working | LiveState::Stalled)
            || row.blocked
            || row.request.is_some();
        if busy_session && !parsed.confirm_working {
            return conflict(
                ERR_CONFIRM_WORKING,
                "Confirm Working",
                "the session is working; send confirm_working to pause it".to_string(),
            );
        }
        let save = state.live_registry.save_of(&row.session_id);
        let unsaved = matches!(save, Some(SaveState::Behind | SaveState::Missing));
        if unsaved && !parsed.confirm_unsaved {
            return conflict(
                ERR_CONFIRM_UNSAVED,
                "Confirm Unsaved",
                "the session is not saved: what was said since is lost when it stops; send \
                 confirm_unsaved to pause it"
                    .to_string(),
            );
        }
    }
    let ticket = match pause::begin_pause(
        &state,
        &id,
        TermEndReason::PausedManual,
        TermEndedBy::Operator,
        None,
        Trigger::manual(),
    )
    .await
    {
        Ok(t) => t,
        Err(PauseFail::InProgress) => {
            return conflict(
                ERR_PAUSE_IN_PROGRESS,
                "Pause In Progress",
                "a pause or resume is already running for this terminal".to_string(),
            )
        }
        Err(PauseFail::NotPausable { reason, detail }) => {
            return conflict_with_reason(
                ERR_NOT_PAUSABLE,
                "Not Pausable",
                detail.to_string(),
                reason,
            )
        }
        Err(PauseFail::NotFound) => {
            return no_store(Problem::response(
                ERR_TERMINAL_NOT_FOUND,
                StatusCode::NOT_FOUND,
                "Not Found",
                "no such terminal".to_string(),
            ))
        }
        Err(PauseFail::Aborted(code)) => {
            return conflict_with_reason(
                ERR_PAUSE_ABORTED,
                "Pause Aborted",
                format!("the terminal showed activity ({code}); it keeps running"),
                abort_word(&code),
            )
        }
        Err(PauseFail::Runner(f)) => return runner_fail(f),
        Err(PauseFail::Ledger(e)) => return ledger_fail(e),
    };
    let deadline_unix = ticket.deadline_unix;
    state.bus.emit(
        "term.pause",
        crate::terminal::events::term_pause_payload(
            &id,
            "pausing",
            Some(TermEndedBy::Operator.as_str()),
            Some(deadline_unix),
            None,
        ),
    );
    let st: Arc<KbHandles> = Arc::clone(&state);
    let task_id = id.clone();
    tokio::spawn(async move {
        let result = pause::execute(&st, ticket).await;
        pause::announce_pause_result(
            &st,
            &task_id,
            TermEndedBy::Operator,
            &result,
            &Trigger::manual(),
            None,
        );
    });
    let mut resp = Json(TermPauseReply {
        id,
        phase: TermPausePhase::Pausing,
        deadline_unix,
    })
    .into_response();
    *resp.status_mut() = StatusCode::ACCEPTED;
    no_store(resp)
}

/// `POST /api/terms/{id}/resume` — the same terminal id comes back.
pub async fn resume_term(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !is_valid_term_id(&id) {
        return bad_request("invalid terminal id");
    }
    if body.len() > MAX_BODY_BYTES {
        return bad_request("request body too large");
    }
    let parsed: ResumeBody = if body.is_empty() {
        ResumeBody::default()
    } else {
        match serde_json::from_slice(&body) {
            Ok(b) => b,
            Err(_) => return bad_request("malformed resume body"),
        }
    };
    // Only what the page itself names: the last look of another page is for
    // launches nobody asks for, and this terminal has one of its own.
    let look = match parsed.look {
        Some(_) => crate::terminal::look::for_launch(&state, parsed.look, parsed.own_theme).await,
        None => None,
    };
    // Whole, also when the page goes away in the middle: a round after a restart
    // of the machine must not go on saying that it is being opened.
    let (owner, term) = (Arc::clone(&state), id.clone());
    let act = async move {
        restart::before_resume(&owner, &term).await;
        let resumed = pause::do_resume(&owner, &term, look, TermEndedBy::Operator).await;
        restart::after_resume(&owner, &term, &resumed).await;
        resumed
    };
    let resumed = tokio::spawn(act).await;
    match resumed.unwrap_or_else(|e| Err(ResumeFail::Ledger(e.to_string()))) {
        Ok(done) => {
            let tight = state
                .terminals
                .pause
                .monitor
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .state()
                == TermMemoryState::Tight;
            no_store(
                Json(TermResumeReply {
                    id,
                    already_running: done.already_running,
                    advisory: (tight && !done.already_running).then(|| "memory-tight".to_string()),
                })
                .into_response(),
            )
        }
        Err(ResumeFail::InProgress) => conflict(
            ERR_PAUSE_IN_PROGRESS,
            "Pause In Progress",
            "a pause or resume is already running for this terminal".to_string(),
        ),
        Err(ResumeFail::NotFound) => no_store(Problem::response(
            ERR_TERMINAL_NOT_FOUND,
            StatusCode::NOT_FOUND,
            "Not Found",
            "no paused or ended terminal with this id".to_string(),
        )),
        Err(ResumeFail::Unavailable(reason)) => conflict_with_reason(
            ERR_RESUME_UNAVAILABLE,
            "Resume Unavailable",
            resume_detail(reason).to_string(),
            reason,
        ),
        Err(ResumeFail::Runs(held)) => conflict_with_reason(
            ERR_RESUME_UNAVAILABLE,
            "Resume Unavailable",
            held.sentence().to_string(),
            "already_open",
        ),
        Err(ResumeFail::CwdMissing) => conflict_with_reason(
            ERR_RESUME_CWD_MISSING,
            "Working Directory Missing",
            "the working directory no longer exists".to_string(),
            "cwd_missing",
        ),
        Err(ResumeFail::Runner(f)) => runner_fail(f),
        Err(ResumeFail::Ledger(e)) => ledger_fail(e),
    }
}

async fn set_keep(state: &Arc<KbHandles>, id: &str, keep: bool) -> Response<Body> {
    let kind = if keep { Kind::Keep } else { Kind::Unkeep };
    let mut row = Row::new(kind, id, pause::now_unix());
    row.by = Some(TermEndedBy::Operator);
    match pause::append(state, row).await {
        Ok(_) => no_store(StatusCode::NO_CONTENT.into_response()),
        Err(e) => ledger_fail(e),
    }
}

/// `PUT /api/terms/{id}/keep` — never auto-pause this terminal.
pub async fn keep_on(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !is_valid_term_id(&id) {
        return bad_request("invalid terminal id");
    }
    set_keep(&state, &id, true).await
}

/// `DELETE /api/terms/{id}/keep`.
pub async fn keep_off(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !is_valid_term_id(&id) {
        return bad_request("invalid terminal id");
    }
    set_keep(&state, &id, false).await
}

/// The most terminals one `typed` request may name (the runner's own bound).
const TYPED_MAX_IDS: usize = 64;

/// The ids of `ids=a,b,c`, which is the whole query. `None` for anything else.
fn typed_ids(query: Option<&str>) -> Option<Vec<String>> {
    let list = query?.strip_prefix("ids=")?;
    let ids: Vec<String> = list.split(',').map(str::to_string).collect();
    (ids.len() <= TYPED_MAX_IDS && ids.iter().all(|id| is_valid_term_id(id))).then_some(ids)
}

/// What the runner's `memory` reply says about the input boxes of `ids`, in the
/// order asked. A terminal the reply does not tell about is `typed: null`.
fn typed_of(data: &serde_json::Value, ids: Vec<String>) -> Vec<TermTyped> {
    #[derive(Deserialize)]
    struct Reply {
        terms: Vec<Row>,
    }
    #[derive(Deserialize)]
    struct Row {
        id: String,
        tmux: Option<Facts>,
    }
    #[derive(Deserialize)]
    struct Facts {
        composer_empty: Option<bool>,
    }
    let rows = Reply::deserialize(data)
        .map(|r| r.terms)
        .unwrap_or_default();
    ids.into_iter()
        .map(|id| {
            let empty = rows
                .iter()
                .find(|r| r.id == id)
                .and_then(|r| r.tmux.as_ref())
                .and_then(|f| f.composer_empty);
            TermTyped {
                id,
                typed: empty.map(|e| !e),
            }
        })
        .collect()
}

/// `GET /api/terms/typed?ids=` — whether the input box of each named terminal
/// holds text, for the page read before the machine is switched off. One runner
/// call; yes, no or unknown, never a character of the screen.
pub async fn typed(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: axum::http::HeaderMap,
    RawQuery(query): RawQuery,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    let Some(ids) = typed_ids(query.as_deref()) else {
        return bad_request("typed takes ids=<terminal id>[,..], at most 64");
    };
    let req = RunnerRequest::Memory {
        detail_ids: Some(ids.clone()),
    };
    let answer = match pause::run(&state, &req).await {
        Ok(data) => TermTypedAnswer {
            available: true,
            terms: typed_of(&data, ids),
        },
        Err(RunnerFail::TooOld) => TermTypedAnswer {
            available: false,
            terms: Vec::new(),
        },
        Err(f) => return runner_fail(f),
    };
    no_store(Json(answer).into_response())
}

/// `GET /api/terms/memory` — the policy's own view: state, mode, brake, the
/// ranked candidates with their vetoes, the last acts. Read-only; answers
/// even when `mode = "off"` (the figures are the runner's, nothing is decided).
pub async fn memory(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: axum::http::HeaderMap,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    let (mode, notify, params) = {
        let p = state.config.read().await.terminal.pause();
        (p.mode(), p.notify(), Params::from_section(&p))
    };
    let now = pause::now_unix();
    let mem = match pause::sample_memory(&state, now).await {
        Ok(m) => m,
        Err(f) => return runner_fail(f),
    };
    let sample = mem.sample();
    let (mstate, brake) = {
        let m = state
            .terminals
            .pause
            .monitor
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        (m.state(), m.brake_active(now))
    };
    let v = pause::opened_view(&state).await;
    let view = TermMemoryView {
        mode: mode.as_str().to_string(),
        notify,
        state: mstate,
        brake,
        nothing_idle: state
            .terminals
            .pause
            .nothing_idle
            .load(std::sync::atomic::Ordering::Relaxed),
        psi_full_avg10: sample.psi_full_avg10,
        swap_pct: sample.swap_pct().map(|p| p.round() as u64),
        mem_available_bytes: sample.mem_available_bytes,
        mem_total_bytes: mem.host.mem_total_bytes,
        sessions: mem.terms.len() as u64,
        candidates: state
            .terminals
            .pause
            .candidates
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone(),
        last_acts: v.last_acts(),
        would_pause_7d: v.would_pause_7d(now),
        at_risk: (mstate == TermMemoryState::Tight)
            .then(|| mem.at_risk(sample.swap_armed(&params)))
            .flatten(),
        near_limit: mem.near_limit(),
        load: mem.load(),
    };
    no_store(Json(view).into_response())
}

#[cfg(test)]
mod typed_tests {
    use super::*;

    #[test]
    fn the_query_names_terminal_ids_and_nothing_else() {
        assert_eq!(
            typed_ids(Some("ids=ab12,cd34")),
            Some(vec!["ab12".to_string(), "cd34".to_string()])
        );
        for bad in ["", "ids=", "ids=AB", "ids=a,,b", "ids=a&x=1", "other=a"] {
            assert_eq!(typed_ids(Some(bad)), None, "{bad}");
        }
        assert_eq!(typed_ids(None), None);
        let many = format!("ids={}", vec!["a"; TYPED_MAX_IDS + 1].join(","));
        assert_eq!(typed_ids(Some(&many)), None);
    }

    #[test]
    fn a_screen_nobody_knows_is_never_counted_as_empty() {
        let data = serde_json::json!({"terms": [
            {"id": "a", "tmux": {"composer_empty": true}},
            {"id": "b", "tmux": {"composer_empty": false}},
            {"id": "c", "tmux": {}},
            {"id": "d"},
        ]});
        let ids = ["a", "b", "c", "d", "gone"].map(str::to_string).to_vec();
        let got: Vec<Option<bool>> = typed_of(&data, ids).iter().map(|t| t.typed).collect();
        assert_eq!(got, [Some(false), Some(true), None, None, None]);
    }
}
