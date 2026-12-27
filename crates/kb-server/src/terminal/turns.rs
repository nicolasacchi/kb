//! The queue of heavy jobs (`kb-term turn`): `GET /api/terms/turns` shows it,
//! `POST /api/terms/turns/{id}` lets a waiting job go first or ends one.
//!
//! A relay like its siblings. The queue is a folder of files on the host that
//! the jobs keep themselves; the runner reads it and writes the wish of the
//! operator into the job's ticket. The daemon keeps nothing, emits no event and
//! logs no name: the page asks again while it is open. `id` is the id of a job,
//! never of a terminal.
//!
//! The gate is the first statement of both, [`gate_read`] for the list and
//! [`gate`] for the act, so token callers are refused, loopback does not bypass
//! and a refused request never dials the runner. A runner that does not know the
//! queue is a 409 `terminal-runner-too-old`.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Response, StatusCode};
use axum::response::IntoResponse;
use axum::{Extension, Json};
use serde::Deserialize;

use crate::middleware::Identity;
use crate::routes::terms::{
    bad_request, no_store, payload_too_large, runner_bad_reply, runner_down, runner_err,
};
use crate::state::KbHandles;
use crate::terminal::binding::is_valid_term_id;
use crate::terminal::files_read::ERR_TERMINAL_RUNNER_TOO_OLD;
use crate::terminal::gate::{gate, gate_read, Problem};
use crate::terminal::pause::{self, RunnerFail};
use crate::terminal::wire::{RunnerRequest, TermTurnAct, TermTurns};

/// The largest request body the route parses before a 413.
const MAX_BODY_BYTES: usize = 1024;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ActBody {
    act: TermTurnAct,
}

/// Ask the runner and answer the queue as it is then.
async fn relay(state: &Arc<KbHandles>, req: &RunnerRequest) -> Response<Body> {
    match pause::run(state, req).await {
        Ok(data) => match serde_json::from_value::<TermTurns>(data) {
            Ok(turns) => no_store(Json(turns).into_response()),
            Err(_) => runner_bad_reply(),
        },
        Err(RunnerFail::TooOld) => no_store(Problem::response(
            ERR_TERMINAL_RUNNER_TOO_OLD,
            StatusCode::CONFLICT,
            "Conflict",
            "this kb-term has no queue of heavy jobs; update kb-term on the host".to_string(),
        )),
        Err(RunnerFail::Down) => runner_down(),
        Err(RunnerFail::BadReply) => runner_bad_reply(),
        Err(RunnerFail::Refused { code, message }) => runner_err(&code, &message),
    }
}

/// `GET /api/terms/turns`.
pub async fn list(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    relay(&state, &RunnerRequest::Turns {}).await
}

/// `POST /api/terms/turns/{id}`, body `{"act": "first" | "stop"}`.
pub async fn act(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    // A job's id has the grammar of a terminal's.
    if !is_valid_term_id(&id) {
        return bad_request("invalid job id");
    }
    if body.len() > MAX_BODY_BYTES {
        return payload_too_large("request body over 1 KiB");
    }
    let Ok(ActBody { act }) = serde_json::from_slice(&body) else {
        return bad_request("act must be \"first\" or \"stop\"");
    };
    relay(&state, &RunnerRequest::TurnAct { id, act }).await
}
