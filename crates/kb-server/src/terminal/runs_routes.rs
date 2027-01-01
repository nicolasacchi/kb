//! The routes of the small terminals (RUNS), below `/api/terms/{id}/runs`: which
//! programs there are, the runs, start, go on, stop, close, size, the end of the
//! output and the ticket of the socket (`runs_ws`). The contract is
//! `docs/kb-term.md` "Running the commands of an answer".
//!
//! **Order of checks.** The terminal gate is the FIRST statement of every
//! handler (`gate_read` for the two reads, `gate` for the rest), so a refused
//! caller learns nothing here. Then `[terminal] exec` (off, the default, is a
//! typed 404), the ids, the size and the shape of the body, and the rule of the
//! commands. Only then the runner is dialled.
//!
//! **What was confirmed is what runs.** The texts go to the runner as they came;
//! nothing here trims, joins or completes one.
//!
//! **Nothing is kept.** A command and its output pass through. They are on no log
//! line, event or error: an error of serde quotes its input and an unknown error
//! of the runner may too, so both become one fixed sentence. One line says that a
//! run was started or stopped, with how many commands it has.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Response, StatusCode};
use axum::Extension;
use serde::de::DeserializeOwned;

use super::binding::is_valid_term_id;
use super::browser_routes::{answer, conflict};
use super::exec::exec_disabled;
use super::gate::{gate, gate_read};
use super::runs::{
    check_size, TermRun, TermRunClosed, TermRunGo, TermRunNames, TermRunPrograms, TermRunSize,
    TermRunStart, TermRunText, TermRuns, ERR_RUNS_TOO_OLD, MAX_BODY_BYTES, MAX_NAMES_BODY_BYTES,
    MAX_STEPS_BODY_BYTES, REFUSALS,
};
use super::ticket::TicketFor;
use super::wire::{RunnerReply, RunnerRequest};
use crate::middleware::Identity;
use crate::routes::terms::{
    bad_request, call, not_found, payload_too_large, runner_bad_reply, ticket_of,
};
use crate::state::KbHandles;

/// How a runner that predates the ops begins its `bad-request` (serde's words
/// for an op it does not know).
const UNKNOWN_OP_MARKER: &str = "unknown variant `run_";
/// The most of a refusal's sentence that is passed on.
const SENTENCE_CHARS: usize = 200;

/// What comes right after the gate: `[terminal] exec` and the ids.
pub(super) async fn switched_on(state: &KbHandles, ids: &[&str]) -> Result<(), Response<Body>> {
    if !state.config.read().await.terminal.exec() {
        return Err(exec_disabled());
    }
    if !ids.iter().all(|id| is_valid_term_id(id)) {
        return Err(bad_request("invalid terminal id"));
    }
    Ok(())
}

/// What the ticket of a run is bound to. No id holds a slash.
pub(super) fn ticket_key(id: &str, run: &str) -> String {
    format!("{id}/{run}")
}

/// A body, or the answer for one that is too large or not the shape. The words
/// of serde stay here.
#[allow(clippy::result_large_err)]
fn body_of<T: DeserializeOwned>(body: &[u8], most: usize) -> Result<T, Response<Body>> {
    if body.len() > most {
        return Err(payload_too_large("request body too large"));
    }
    serde_json::from_slice(body).map_err(|_| bad_request("malformed run body"))
}

/// The body of a route that takes none: empty, or an empty object.
#[allow(clippy::result_large_err)]
fn no_body(body: &[u8]) -> Result<(), Response<Body>> {
    if body.is_empty() {
        return Ok(());
    }
    body_of::<serde_json::Map<String, serde_json::Value>>(body, MAX_BODY_BYTES)?
        .is_empty()
        .then_some(())
        .ok_or_else(|| bad_request("this route takes no body"))
}

/// A refusal of the runner. Only the sentence of a code that is known is passed
/// on: it is one of a fixed list. Any other message may repeat what it refused.
fn refused(code: &str, message: &str) -> Response<Body> {
    if code == "bad-request" && message.contains(UNKNOWN_OP_MARKER) {
        let (urn, sentence) = ERR_RUNS_TOO_OLD;
        return conflict(urn, StatusCode::CONFLICT, sentence.to_string());
    }
    if let Some((_, urn)) = REFUSALS.iter().find(|(known, _)| *known == code) {
        let sentence = message.chars().take(SENTENCE_CHARS).collect();
        return conflict(urn, StatusCode::CONFLICT, sentence);
    }
    match code {
        "invalid-id" | "no-session" => not_found("no such terminal"),
        "not-found" => not_found("The folder of this terminal is gone."),
        "bad-request" | "bad-size" | "too-large" => {
            bad_request("the terminal runner did not accept that")
        }
        "busy" => conflict(
            "urn:kb:errors:terminal-conflict",
            StatusCode::CONFLICT,
            "The small terminal does not answer. Try again.".to_string(),
        ),
        "tmux-failed" | "tap-timeout" => conflict(
            "urn:kb:errors:terminal-bad-reply",
            StatusCode::BAD_GATEWAY,
            "The small terminal did not open.".to_string(),
        ),
        _ => runner_bad_reply(),
    }
}

/// Ask the runner, and read its answer as `T`.
async fn ask<T: DeserializeOwned>(
    state: &Arc<KbHandles>,
    req: &RunnerRequest,
) -> Result<T, Response<Body>> {
    match call(state, req).await? {
        RunnerReply::Err { code, message } => Err(refused(&code, &message)),
        RunnerReply::Ok { data } => serde_json::from_value(data).map_err(|_| runner_bad_reply()),
    }
}

/// `POST /api/terms/{id}/runs/programs`: names only, and yes or no for each. It
/// changes nothing; the names are in a body to stay out of every address.
pub async fn programs(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = switched_on(&state, &[&id]).await {
        return e;
    }
    let asked: TermRunNames = match body_of(&body, MAX_NAMES_BODY_BYTES) {
        Ok(v) => v,
        Err(e) => return e,
    };
    if let Err(detail) = asked.check() {
        return bad_request(detail);
    }
    let names = asked.names;
    let asked = names.len();
    let found = ask::<TermRunPrograms>(&state, &RunnerRequest::RunPrograms { names }).await;
    match found {
        // One word for each name, or the page would read them of the wrong ones.
        Ok(TermRunPrograms { found }) if found.len() != asked => runner_bad_reply(),
        found => answer(found),
    }
}

/// `GET /api/terms/{id}/runs`.
pub async fn list(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = switched_on(&state, &[&id]).await {
        return e;
    }
    answer(ask::<TermRuns>(&state, &RunnerRequest::RunList { id }).await)
}

/// `POST /api/terms/{id}/runs`.
pub async fn start(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = switched_on(&state, &[&id]).await {
        return e;
    }
    let start: TermRunStart = match body_of(&body, MAX_STEPS_BODY_BYTES) {
        Ok(v) => v,
        Err(e) => return e,
    };
    if let Err(detail) = start.check() {
        return bad_request(detail);
    }
    let TermRunStart {
        block,
        shell,
        script,
        steps,
        cols,
        rows,
        look,
    } = start;
    let count = steps.len();
    let term = id.clone();
    let req = RunnerRequest::RunStart {
        id,
        block,
        shell,
        script,
        steps,
        cols,
        rows,
        look,
    };
    let started = ask::<TermRun>(&state, &req).await;
    if started.is_ok() {
        tracing::info!(term = %term, commands = count, "run started");
    }
    answer(started)
}

/// `POST /api/terms/{id}/runs/{run}/go`.
pub async fn go(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path((id, run)): Path<(String, String)>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = switched_on(&state, &[&id, &run]).await {
        return e;
    }
    let go: TermRunGo = match body_of(&body, MAX_STEPS_BODY_BYTES) {
        Ok(v) => v,
        Err(e) => return e,
    };
    if let Err(detail) = go.check() {
        return bad_request(detail);
    }
    let TermRunGo { from, steps } = go;
    let req = RunnerRequest::RunGo {
        id,
        run,
        from,
        steps,
    };
    answer(ask::<TermRun>(&state, &req).await)
}

/// `POST /api/terms/{id}/runs/{run}/stop`.
pub async fn stop(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path((id, run)): Path<(String, String)>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = switched_on(&state, &[&id, &run]).await {
        return e;
    }
    if let Err(e) = no_body(&body) {
        return e;
    }
    let term = id.clone();
    let stopped = ask::<TermRun>(&state, &RunnerRequest::RunStop { id, run }).await;
    if stopped.is_ok() {
        tracing::info!(term = %term, "run stopped");
    }
    answer(stopped)
}

/// `POST /api/terms/{id}/runs/{run}/close`.
pub async fn close(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path((id, run)): Path<(String, String)>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = switched_on(&state, &[&id, &run]).await {
        return e;
    }
    if let Err(e) = no_body(&body) {
        return e;
    }
    answer(ask::<TermRunClosed>(&state, &RunnerRequest::RunClose { id, run }).await)
}

/// `POST /api/terms/{id}/runs/{run}/size`.
pub async fn size(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path((id, run)): Path<(String, String)>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = switched_on(&state, &[&id, &run]).await {
        return e;
    }
    let TermRunSize { cols, rows } = match body_of(&body, MAX_BODY_BYTES) {
        Ok(v) => v,
        Err(e) => return e,
    };
    if let Err(detail) = check_size(cols, rows) {
        return bad_request(detail);
    }
    let req = RunnerRequest::RunSize {
        id,
        run,
        cols,
        rows,
    };
    answer(ask::<serde_json::Map<String, serde_json::Value>>(&state, &req).await)
}

/// `GET /api/terms/{id}/runs/{run}/text`: the end of the output for the message
/// to the agent, its secrets left out.
pub async fn text(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path((id, run)): Path<(String, String)>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = switched_on(&state, &[&id, &run]).await {
        return e;
    }
    let text = ask::<TermRunText>(&state, &RunnerRequest::RunText { id, run }).await;
    answer(text.map(TermRunText::scrubbed))
}

/// `POST /api/terms/{id}/runs/{run}/ticket`: it opens this small terminal and
/// nothing else. Whether there is one, the socket says.
pub async fn ticket(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path((id, run)): Path<(String, String)>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = switched_on(&state, &[&id, &run]).await {
        return e;
    }
    if let Err(e) = no_body(&body) {
        return e;
    }
    let key = ticket_key(&id, &run);
    ticket_of(&state, &identity, &headers, &id, &key, TicketFor::Run).await
}
