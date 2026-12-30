//! `POST /api/term-folders`: make the folder of a new project, so that one can
//! be started from the page alone.
//!
//! A terminal-tier mutation beside `POST /api/terms`: [`gate`] is the FIRST
//! statement of the handler, so token callers are refused and loopback does not
//! bypass. There is no CLI verb. It is a request of its own and no field of a
//! launch: a start that fails after it leaves a folder the page knows of, and the
//! next start has nothing to do with making it.
//!
//! The runner makes the folder ([`RunnerRequest::MakeFolder`], where the rules
//! are: one level, a plain name, nothing that is there is touched). The daemon
//! only passes the words on, and refuses them where launching is off
//! (`max_terms = 0`). The same request twice does no harm: the second answer is
//! `created: false`.
//!
//! The path and the name are never logged and never on an event. The one log line
//! says who asked and what came of it.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;

use super::files_read::ERR_TERMINAL_RUNNER_TOO_OLD;
use super::gate::{gate, Problem};
use super::launch_guard::cap_refusal;
use super::wire::{RunnerReply, RunnerRequest, TermFolder};
use crate::middleware::Identity;
use crate::routes::terms::{bad_request, call, free_text, no_store, runner_bad_reply, runner_err};
use crate::state::KbHandles;

/// What an older runner's `bad-request` says to the op.
const UNKNOWN_OP: &str = "unknown variant `make_folder`";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FolderBody {
    parent: String,
    name: String,
    #[serde(default)]
    git: bool,
}

/// `POST /api/term-folders`: 201 with a new folder, 200 with one that was there.
pub async fn make(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let Ok(FolderBody { parent, name, git }) = serde_json::from_slice(&body) else {
        return bad_request("send `parent` and `name`");
    };
    if !free_text(&parent) || !free_text(&name) {
        return bad_request("`parent` and `name` are plain text of at most 512 bytes");
    }
    if state.config.read().await.terminal.max_terms() == 0 {
        return cap_refusal(0, 0);
    }
    let made = call(&state, &RunnerRequest::MakeFolder { parent, name, git }).await;
    let (resp, outcome) = match made {
        Err(e) => (e, "runner-error"),
        Ok(RunnerReply::Err { code, message })
            if code == "bad-request" && message.contains(UNKNOWN_OP) =>
        {
            (too_old(), "runner-too-old")
        }
        Ok(RunnerReply::Err { code, message }) => (runner_err(&code, &message), "refused"),
        Ok(RunnerReply::Ok { data }) => match serde_json::from_value::<TermFolder>(data) {
            Err(_) => (runner_bad_reply(), "runner-error"),
            Ok(folder) => {
                let (status, outcome) = if folder.created {
                    (StatusCode::CREATED, "made")
                } else {
                    (StatusCode::OK, "was-there")
                };
                let resp = no_store((status, Json(folder)).into_response());
                (resp, outcome)
            }
        },
    };
    tracing::info!(identity = ?identity.user, outcome, "terminal folder request");
    resp
}

fn too_old() -> Response<Body> {
    no_store(Problem::response(
        ERR_TERMINAL_RUNNER_TOO_OLD,
        StatusCode::CONFLICT,
        "Conflict",
        "update kb-termd".to_string(),
    ))
}
