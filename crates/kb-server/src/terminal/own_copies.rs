//! `/api/term-copies`: a separate copy of a project for a new session, on a
//! branch of its own ("Work in a separate copy" in New session).
//!
//! - `GET ?cwd=&name=`: whether one can be made and what it would be. Read-only.
//! - `POST`: make it, or say how far it is. It answers after some seconds at most;
//!   the same body asks again. The caller's `key` stands for ONE copy, so a request
//!   that is repeated by a bad connection makes no second one.
//!
//! Both are of the terminal tier: [`gate_read`] and [`gate`] are the FIRST
//! statement, so token callers are refused and loopback does not bypass. There is no
//! CLI verb. The runner makes the copy ([`RunnerRequest::MakeCopy`], where the rules
//! are: it only adds, and no program of the project runs). The daemon passes the
//! words on, and refuses them where launching is off (`max_terms = 0`). It starts
//! nothing: that is a launch as any other, with the folder of the copy.
//!
//! No path, name or branch is logged or on an event. The one log line says who
//! asked and what came of it.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;

use super::files_diff::STATE_RUNNER_TOO_OLD;
use super::files_read::ERR_TERMINAL_RUNNER_TOO_OLD;
use super::gate::{gate, gate_read, Problem};
use super::launch_guard::cap_refusal;
use super::wire::{RunnerReply, RunnerRequest, TermCopyPlan, TermOwnCopy};
use crate::middleware::Identity;
use crate::routes::terms::{bad_request, call, free_text, no_store, runner_bad_reply, runner_err};
use crate::state::KbHandles;

/// What an older runner's `bad-request` says to each op.
const UNKNOWN_PLAN: &str = "unknown variant `copy_plan`";
const UNKNOWN_MAKE: &str = "unknown variant `make_copy`";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanQuery {
    cwd: String,
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CopyBody {
    cwd: String,
    #[serde(default)]
    name: Option<String>,
    key: String,
}

fn plain_words(cwd: &str, name: Option<&str>) -> bool {
    cwd.starts_with('/') && free_text(cwd) && name.is_none_or(free_text)
}

/// `GET /api/term-copies?cwd=&name=`: 200, with `state: "runner-too-old"` for a
/// runner that knows no copies.
pub async fn plan(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    query: Result<Query<PlanQuery>, QueryRejection>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    let Ok(Query(PlanQuery { cwd, name })) = query else {
        return bad_request("send `cwd`, and `name` for a name");
    };
    if !plain_words(&cwd, name.as_deref()) {
        return bad_request("`cwd` is an absolute path and `name` plain text");
    }
    let answer = match call(&state, &RunnerRequest::CopyPlan { cwd, name }).await {
        Err(e) => return e,
        Ok(RunnerReply::Err { code, message }) => {
            if code != "bad-request" || !message.contains(UNKNOWN_PLAN) {
                return runner_err(&code, &message);
            }
            TermCopyPlan {
                state: STATE_RUNNER_TOO_OLD.to_string(),
                main: None,
                name: None,
                from: None,
                changed: None,
            }
        }
        Ok(RunnerReply::Ok { data }) => match serde_json::from_value(data) {
            Ok(plan) => plan,
            Err(_) => return runner_bad_reply(),
        },
    };
    no_store(Json(answer).into_response())
}

/// `POST /api/term-copies`: 201 with a copy that is there, 202 with one that is
/// being made, 200 with one that failed and why.
pub async fn make(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let Ok(CopyBody { cwd, name, key }) = serde_json::from_slice(&body) else {
        return bad_request("send `cwd` and `key`, and `name` for a name");
    };
    if !plain_words(&cwd, name.as_deref()) || !free_text(&key) {
        return bad_request("`cwd` is an absolute path, `name` and `key` plain text");
    }
    if state.config.read().await.terminal.max_terms() == 0 {
        return cap_refusal(0, 0);
    }
    let asked = call(&state, &RunnerRequest::MakeCopy { cwd, name, key }).await;
    let (resp, outcome) = match asked {
        Err(e) => (e, "runner-error"),
        Ok(RunnerReply::Err { code, message })
            if code == "bad-request" && message.contains(UNKNOWN_MAKE) =>
        {
            (too_old(), "runner-too-old")
        }
        Ok(RunnerReply::Err { code, message }) => (runner_err(&code, &message), "refused"),
        Ok(RunnerReply::Ok { data }) => match serde_json::from_value::<TermOwnCopy>(data) {
            Err(_) => (runner_bad_reply(), "runner-error"),
            Ok(copy) => {
                let (status, outcome) = match copy.state.as_str() {
                    "made" => (StatusCode::CREATED, "made"),
                    "making" => (StatusCode::ACCEPTED, "making"),
                    _ => (StatusCode::OK, "failed"),
                };
                (no_store((status, Json(copy)).into_response()), outcome)
            }
        },
    };
    tracing::info!(identity = ?identity.user, outcome, "terminal copy request");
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
