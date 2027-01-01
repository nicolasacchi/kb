//! The routes of the shared browser (BROWSER), below `/api/terms/{id}/browser`:
//! how it is, take over, what the person does, give back, keep, forget and the
//! ticket of the view (`browser_ws`). The contract is `docs/kb-term.md` "The
//! shared browser".
//!
//! **Order of checks.** The terminal gate is the FIRST statement of every
//! handler (`gate_read` for the status, `gate` for the rest), so a refused
//! caller learns nothing here. Then `[terminal] browser` (off, the default, is a
//! typed 404), the id, the size and the shape of the body. Only then the runner
//! is dialled.
//!
//! **Nothing is kept.** What is typed, the address and the words of the page
//! pass through. They are on no log line, event or error: an error of serde
//! quotes its input and an unknown error of the runner may too, so both become
//! one fixed sentence. One line says that a terminal's browser was taken, and
//! one that it was given back.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Response, StatusCode};
use axum::response::IntoResponse;
use axum::Extension;
use serde::de::DeserializeOwned;
use serde::Serialize;

use super::binding::is_valid_term_id;
use super::browser::{
    TermBrowserDone, TermBrowserEvent, TermBrowserGive, TermBrowserGiven, TermBrowserInput,
    TermBrowserKeep, TermBrowserStatus, TermBrowserTake, TermBrowserTaken, ERR_BROWSER_DISABLED,
    ERR_BROWSER_TOO_OLD, MAX_BODY_BYTES, MAX_EVENTS, MAX_INPUT_BODY_BYTES, MAX_TEXT_BYTES,
    MAX_WHEEL, REFUSALS,
};
use super::gate::{gate, gate_read, Problem};
use super::ticket::TicketFor;
use super::wire::{RunnerReply, RunnerRequest};
use crate::middleware::Identity;
use crate::routes::terms::{
    bad_request, call, mint_ticket, no_store, not_found, payload_too_large, runner_bad_reply,
};
use crate::state::KbHandles;

/// How a runner that predates the ops begins its `bad-request` (serde's words
/// for an op it does not know).
const UNKNOWN_OP_MARKER: &str = "unknown variant `browser";
/// The most of a refusal's sentence that is passed on.
const SENTENCE_CHARS: usize = 200;
/// The longest hold that is passed on; the runner's have 32 characters.
const MAX_HOLD_LEN: usize = 64;

/// What comes right after the gate: `[terminal] browser` and the id.
pub(super) async fn switched_on(state: &KbHandles, id: &str) -> Result<(), Response<Body>> {
    if !state.config.read().await.terminal.browser() {
        let (urn, sentence) = ERR_BROWSER_DISABLED;
        return Err(no_store(Problem::response(
            urn,
            StatusCode::NOT_FOUND,
            "Not Found",
            sentence.to_string(),
        )));
    }
    if !is_valid_term_id(id) {
        return Err(bad_request("invalid terminal id"));
    }
    Ok(())
}

/// A body, or the answer for one that is too large or not the shape. The words
/// of serde stay here.
#[allow(clippy::result_large_err)]
fn body_of<T: DeserializeOwned>(body: &[u8], most: usize) -> Result<T, Response<Body>> {
    if body.len() > most {
        return Err(payload_too_large("request body too large"));
    }
    serde_json::from_slice(body).map_err(|_| bad_request("malformed browser body"))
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

pub(super) fn conflict(urn: &'static str, status: StatusCode, sentence: String) -> Response<Body> {
    no_store(Problem::response(
        urn,
        status,
        status.canonical_reason().unwrap_or("Error"),
        sentence,
    ))
}

/// A refusal of the runner. Only the sentence of a code that is known is passed
/// on: it is one of a fixed list. Any other message may repeat what it refused.
pub(super) fn refused(code: &str, message: &str) -> Response<Body> {
    if code == "bad-request" && message.contains(UNKNOWN_OP_MARKER) {
        let (urn, sentence) = ERR_BROWSER_TOO_OLD;
        return conflict(urn, StatusCode::CONFLICT, sentence.to_string());
    }
    if let Some((_, urn, status)) = REFUSALS.iter().find(|(known, _, _)| *known == code) {
        return conflict(urn, *status, message.chars().take(SENTENCE_CHARS).collect());
    }
    match code {
        "invalid-id" | "no-session" | "not-found" => not_found("no such terminal"),
        "bad-request" => bad_request("the terminal runner did not accept that"),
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

pub(super) fn answer<T: Serialize>(result: Result<T, Response<Body>>) -> Response<Body> {
    match result {
        Ok(value) => no_store(axum::Json(value).into_response()),
        Err(refusal) => refusal,
    }
}

/// `[a-z0-9]{8,16}`, the id of a view.
pub(super) fn is_view(view: &str) -> bool {
    (8..=16).contains(&view.len())
        && view
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

fn is_hold(hold: &str) -> bool {
    (1..=MAX_HOLD_LEN).contains(&hold.len()) && hold.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// What the runner would refuse too, said before it is dialled.
fn check_input(input: &TermBrowserInput) -> Result<(), &'static str> {
    if !is_hold(&input.hold.0) || input.seq == 0 {
        return Err("malformed browser body");
    }
    if input.events.is_empty() || input.events.len() > MAX_EVENTS {
        return Err("an input holds 1 to 32 events");
    }
    let mut text = 0;
    for event in &input.events {
        match event {
            TermBrowserEvent::Text { text: t } => text += t.0.len(),
            TermBrowserEvent::Wheel { dx, dy, .. }
                if !(-MAX_WHEEL..=MAX_WHEEL).contains(dx)
                    || !(-MAX_WHEEL..=MAX_WHEEL).contains(dy) =>
            {
                return Err("a wheel step has at most 4000 pixels");
            }
            _ => {}
        }
    }
    if text > MAX_TEXT_BYTES {
        return Err("an input holds at most 16 KiB of text");
    }
    Ok(())
}

/// `GET /api/terms/{id}/browser`.
pub async fn status(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = switched_on(&state, &id).await {
        return e;
    }
    answer(ask::<TermBrowserStatus>(&state, &RunnerRequest::BrowserStatus { id }).await)
}

/// `POST /api/terms/{id}/browser/take`.
pub async fn take(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = switched_on(&state, &id).await {
        return e;
    }
    let TermBrowserTake { view } = match body_of(&body, MAX_BODY_BYTES) {
        Ok(v) => v,
        Err(e) => return e,
    };
    if !is_view(&view) {
        return bad_request("malformed browser body");
    }
    let term = id.clone();
    let taken = ask::<TermBrowserTaken>(&state, &RunnerRequest::BrowserTake { id, view }).await;
    if taken.is_ok() {
        tracing::info!(term = %term, "browser taken over");
    }
    answer(taken)
}

/// `POST /api/terms/{id}/browser/give`.
pub async fn give(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = switched_on(&state, &id).await {
        return e;
    }
    let TermBrowserGive { hold } = match body_of(&body, MAX_BODY_BYTES) {
        Ok(v) => v,
        Err(e) => return e,
    };
    if !is_hold(&hold.0) {
        return bad_request("malformed browser body");
    }
    let term = id.clone();
    let given = ask::<TermBrowserGiven>(&state, &RunnerRequest::BrowserGive { id, hold }).await;
    if given.is_ok() {
        tracing::info!(term = %term, "browser given back");
    }
    answer(given)
}

/// `POST /api/terms/{id}/browser/input`.
pub async fn input(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = switched_on(&state, &id).await {
        return e;
    }
    let input: TermBrowserInput = match body_of(&body, MAX_INPUT_BODY_BYTES) {
        Ok(v) => v,
        Err(e) => return e,
    };
    if let Err(detail) = check_input(&input) {
        return bad_request(detail);
    }
    let TermBrowserInput {
        hold,
        seq,
        page,
        events,
    } = input;
    let req = RunnerRequest::BrowserInput {
        id,
        hold,
        seq,
        page,
        events,
    };
    answer(ask::<TermBrowserDone>(&state, &req).await)
}

/// `POST /api/terms/{id}/browser/keep`.
pub async fn keep(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = switched_on(&state, &id).await {
        return e;
    }
    let TermBrowserKeep { keep } = match body_of(&body, MAX_BODY_BYTES) {
        Ok(v) => v,
        Err(e) => return e,
    };
    answer(ask::<TermBrowserStatus>(&state, &RunnerRequest::BrowserKeep { id, keep }).await)
}

/// `POST /api/terms/{id}/browser/forget`.
pub async fn forget(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = switched_on(&state, &id).await {
        return e;
    }
    if let Err(e) = no_body(&body) {
        return e;
    }
    answer(ask::<TermBrowserStatus>(&state, &RunnerRequest::BrowserForget { id }).await)
}

/// `POST /api/terms/{id}/browser/ticket`: it opens the view and nothing else.
pub async fn ticket(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = switched_on(&state, &id).await {
        return e;
    }
    if let Err(e) = no_body(&body) {
        return e;
    }
    mint_ticket(&state, &identity, &headers, &id, TicketFor::Browser).await
}

#[cfg(test)]
mod tests {
    use super::super::browser::Hidden;
    use super::*;

    fn input(events: Vec<TermBrowserEvent>) -> TermBrowserInput {
        TermBrowserInput {
            hold: Hidden("5f0c2a9b".to_string()),
            seq: 1,
            page: 1,
            events,
        }
    }

    fn text(len: usize) -> TermBrowserEvent {
        TermBrowserEvent::Text {
            text: Hidden("a".repeat(len)),
        }
    }

    #[test]
    fn the_limits_of_an_input_are_exact() {
        let tap = || TermBrowserEvent::Tap { x: 0, y: 65535 };
        let many = |n: usize| input((0..n).map(|_| tap()).collect());
        assert!(check_input(&many(0)).is_err());
        assert!(check_input(&many(MAX_EVENTS)).is_ok());
        assert!(check_input(&many(MAX_EVENTS + 1)).is_err());
        assert!(check_input(&input(vec![text(MAX_TEXT_BYTES - 1), text(1)])).is_ok());
        assert!(check_input(&input(vec![text(MAX_TEXT_BYTES), text(1)])).is_err());
        let wheel = |dx: i32, dy: i32| input(vec![TermBrowserEvent::Wheel { x: 1, y: 1, dx, dy }]);
        assert!(check_input(&wheel(MAX_WHEEL, -MAX_WHEEL)).is_ok());
        assert!(check_input(&wheel(MAX_WHEEL + 1, 0)).is_err());
        assert!(check_input(&wheel(0, i32::MIN)).is_err());
        let mut none = many(1);
        none.seq = 0;
        assert!(check_input(&none).is_err());
        let mut odd = many(1);
        odd.hold = Hidden("a b".to_string());
        assert!(check_input(&odd).is_err());
    }

    #[test]
    fn a_view_id_is_the_runners() {
        assert!(is_view("v7k2m9qa"));
        for bad in ["", "short", "V7K2M9QA", "v7k2m9qa-1", "0123456789abcdefg"] {
            assert!(!is_view(bad), "{bad}");
        }
    }
}
