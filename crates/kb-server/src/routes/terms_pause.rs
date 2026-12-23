//! BPH-S2 — the terminal-tier routes of "Pause to free memory":
//! `POST /api/terms/{id}/pause`, `POST /api/terms/{id}/resume`,
//! `PUT|DELETE /api/terms/{id}/keep` and `GET /api/terms/memory`.
//!
//! Terminal tier (invariant #4): every mutation passes `gate`, every read
//! `gate_read`; token callers are refused, loopback does not bypass, and there
//! is no CLI verb. Replies are typed structs (never opaque JSON).

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use kb_core::terminal_pause::ledger::{Kind, Row};
use kb_core::terminal_pause::wire::{TermEndReason, TermEndedBy, TermMemoryState, TermMemoryView};
use serde::Serialize;

use crate::middleware::Identity;
use crate::routes::terms::{bad_request, no_store, runner_bad_reply, runner_down};
use crate::state::KbHandles;
use crate::terminal::binding::is_valid_term_id;
use crate::terminal::gate::{gate, gate_read, Problem, ERR_TERMINAL_NOT_FOUND};
use crate::terminal::pause::{self, PauseFail, ResumeFail, RunnerFail};

const ERR_PAUSE_IN_PROGRESS: &str = "urn:kb:errors:pause-in-progress";
const ERR_NOT_PAUSABLE: &str = "urn:kb:errors:not-pausable";
const ERR_PAUSE_ABORTED: &str = "urn:kb:errors:pause-aborted";
const ERR_RUNNER_TOO_OLD: &str = "urn:kb:errors:runner-too-old";
const ERR_RESUME_UNAVAILABLE: &str = "urn:kb:errors:resume-unavailable";
const ERR_RESUME_CWD_MISSING: &str = "urn:kb:errors:resume-cwd-missing";
const ERR_PAUSE_LEDGER: &str = "urn:kb:errors:pause-ledger";

fn conflict(urn: &'static str, title: &'static str, detail: String) -> Response<Body> {
    no_store(Problem::response(urn, StatusCode::CONFLICT, title, detail))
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

// A paused terminal's reply.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub(crate) struct TermPauseReply {
    pub(crate) id: String,
    pub(crate) freed_bytes_est: Option<u64>,
    pub(crate) forced: bool,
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

/// `POST /api/terms/{id}/pause` — the operator's own pause.
pub async fn pause_term(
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
    match pause::do_pause(
        &state,
        &id,
        TermEndReason::PausedManual,
        TermEndedBy::Operator,
        None,
        None,
    )
    .await
    {
        Ok(done) => no_store(
            Json(TermPauseReply {
                id,
                freed_bytes_est: done.freed_bytes_est,
                forced: done.forced,
            })
            .into_response(),
        ),
        Err(PauseFail::InProgress) => conflict(
            ERR_PAUSE_IN_PROGRESS,
            "Pause In Progress",
            "a pause or resume is already running for this terminal".to_string(),
        ),
        Err(PauseFail::NotPausable(why)) => {
            conflict(ERR_NOT_PAUSABLE, "Not Pausable", why.to_string())
        }
        Err(PauseFail::NotFound) => no_store(Problem::response(
            ERR_TERMINAL_NOT_FOUND,
            StatusCode::NOT_FOUND,
            "Not Found",
            "no such terminal".to_string(),
        )),
        Err(PauseFail::Aborted(code)) => conflict(
            ERR_PAUSE_ABORTED,
            "Pause Aborted",
            format!("the terminal showed activity ({code}); it keeps running"),
        ),
        Err(PauseFail::Runner(f)) => runner_fail(f),
        Err(PauseFail::Ledger(e)) => ledger_fail(e),
    }
}

/// `POST /api/terms/{id}/resume` — the same terminal id comes back.
pub async fn resume_term(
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
    match pause::do_resume(&state, &id).await {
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
        Err(ResumeFail::Unavailable(why)) => {
            conflict(ERR_RESUME_UNAVAILABLE, "Resume Unavailable", why)
        }
        Err(ResumeFail::CwdMissing) => conflict(
            ERR_RESUME_CWD_MISSING,
            "Working Directory Missing",
            "the working directory no longer exists".to_string(),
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
    let mode = state.config.read().await.terminal.pause().mode();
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
    let v = pause::view(&state);
    let view = TermMemoryView {
        mode: mode.as_str().to_string(),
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
    };
    no_store(Json(view).into_response())
}
