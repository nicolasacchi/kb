//! `GET` and `POST /api/terms/move/{sid}`: "Move here" for a session that runs in
//! none of kb's terminals. What it takes, and what is refused, is in
//! [`crate::terminal::move_in`].
//!
//! Terminal tier (invariant #4): the gate is the first statement of both,
//! [`gate_read`] for the look and [`gate`] for the press. Then comes `[terminal]
//! move_in`: off (the default) is a typed 404 and the runner is never asked. Every
//! outcome is a 200 or a 202 with a typed [`TermMove`]; only a refusal is an
//! error.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Response, StatusCode};
use axum::response::IntoResponse;
use axum::{Extension, Json};

use crate::middleware::Identity;
use crate::routes::terms::{bad_request, no_store, payload_too_large, plain_token};
use crate::state::KbHandles;
use crate::terminal::gate::{gate, gate_read, Problem};
use crate::terminal::move_in::{self, MoveBody};
use crate::terminal::wire::{TermMove, TermMoveWhy};

/// `[terminal] move_in` is off (404).
const ERR_TERMINAL_MOVE_DISABLED: &str = "urn:kb:errors:terminal-move-disabled";

/// The largest request body the route parses before a 413.
const MAX_BODY_BYTES: usize = 1024;

/// The switch, then the shape of the id.
async fn admitted(state: &Arc<KbHandles>, sid: &str) -> Result<(), Response<Body>> {
    if !state.config.read().await.terminal.move_in() {
        return Err(no_store(Problem::response(
            ERR_TERMINAL_MOVE_DISABLED,
            StatusCode::NOT_FOUND,
            "Not Found",
            "moving a session here is off on this machine".to_string(),
        )));
    }
    if !plain_token(sid) {
        return Err(bad_request("invalid session id"));
    }
    Ok(())
}

/// `GET /api/terms/move/{sid}`: whether it can be moved now, how a move stands,
/// and how the last one went.
pub async fn view(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    Path(sid): Path<String>,
    headers: HeaderMap,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = admitted(&state, &sid).await {
        return e;
    }
    let view = match move_in::whole_session(&state, &sid).await {
        Some(sid) => move_in::view(&state, &sid).await,
        None => TermMove::no(TermMoveWhy::NotSure),
    };
    no_store(Json(view).into_response())
}

/// `POST /api/terms/move/{sid}`: begin the move the person said yes to. The
/// answer comes at once; `GET` says how it goes.
pub async fn press(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    Path(sid): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = admitted(&state, &sid).await {
        return e;
    }
    if body.len() > MAX_BODY_BYTES {
        return payload_too_large("request body over 1 KiB");
    }
    let body = match serde_json::from_slice::<MoveBody>(&body) {
        Ok(body) if plain_token(&body.seen) => body,
        _ => return bad_request("malformed move body"),
    };
    let Some(sid) = move_in::whole_session(&state, &sid).await else {
        return no_store(Json(TermMove::no(TermMoveWhy::NotSure)).into_response());
    };
    let moving = move_in::begin(&state, &sid, body, &identity.user);
    no_store((StatusCode::ACCEPTED, Json(moving)).into_response())
}
