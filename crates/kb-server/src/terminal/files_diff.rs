//! `GET /api/terms/{id}/diff?path=` (CHGDIFF): the working-tree diff of ONE
//! file of a terminal's launch working directory against HEAD.
//!
//! Like the sibling file routes this is a pure relay. kb-server runs in a
//! container that cannot see the host's working directories, so the runner
//! (`kb-term`, `runner::diff`) resolves the path inside the launch cwd with
//! the kernel's containment, runs git with a fixed argv under a deadline and
//! a byte cap, and answers a typed state. This module validates the request
//! shape, asks the runner, and shapes the HTTP answer. It reads no file and
//! runs no git itself.
//!
//! **The gate is the shared GET gate** (`gate::gate_read`), the FIRST
//! statement of the handler: tier enabled (else a bodiless 404), the
//! `X-Kb-Intent: terminal` header, an exact-if-present `Origin`,
//! `Sec-Fetch-Site` of `same-origin`/`none` when present, no token callers,
//! no loopback bypass. A refused or malformed request never dials the runner.
//!
//! **Expected states are 200.** `diff`, `clean`, `untracked`, `binary`,
//! `too-large`, `not-a-repo`, `no-git` and `path-not-found` all come back as
//! a typed [`TermDiffAnswer`]; only a refusal is an error (`outside-root`
//! 403, `not-a-file` 422, an unknown session 404, runner down 503).
//!
//! **Version skew.** The runner deploys separately. A runner that predates
//! the op answers `bad-request` with a message starting
//! ``bad request: unknown variant `fs_diff` `` (kb-term pins that wording in
//! `an_unknown_op_answers_bad_request_naming_the_variant`); the relay turns
//! exactly that into a 200 `runner-too-old` so the SPA can say so. Any other
//! `bad-request` stays a 400.
//!
//! The answer is `Cache-Control: no-store`; nothing is persisted and no SSE
//! event is emitted.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Response};
use axum::response::IntoResponse;
use axum::Extension;
use serde::Deserialize;

use crate::middleware::Identity;
use crate::routes::terms::{bad_request, no_store, runner_bad_reply, runner_err, runner_for};
use crate::state::KbHandles;
use crate::terminal::binding::is_valid_term_id;
use crate::terminal::files_read::{failure, PATH_MAX_BYTES};
use crate::terminal::gate::gate_read;
use crate::terminal::wire::{RunnerReply, RunnerRequest, TermDiffAnswer};

/// The state the relay itself answers when the runner predates `fs_diff`.
pub(crate) const STATE_RUNNER_TOO_OLD: &str = "runner-too-old";

/// What an old runner's `bad-request` message must contain (serde's
/// unknown-variant wording for the op name).
const UNKNOWN_OP_MARKER: &str = "unknown variant `fs_diff`";

/// `?path=` only: there is no `root` (the diff is always of the launch cwd),
/// and any other parameter is a 400.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiffQuery {
    path: Option<String>,
}

/// True iff a runner `bad-request` is the old-runner unknown-op answer.
fn is_unknown_op(code: &str, message: &str) -> bool {
    code == "bad-request" && message.contains(UNKNOWN_OP_MARKER)
}

/// `GET /api/terms/{id}/diff`.
pub async fn diff(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    query: Result<Query<DiffQuery>, QueryRejection>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    if !is_valid_term_id(&id) {
        return bad_request("invalid terminal id");
    }
    let Ok(Query(q)) = query else {
        return bad_request("invalid query");
    };
    let path = q.path.unwrap_or_default();
    if path.is_empty() {
        return bad_request("path is required");
    }
    if path.len() > PATH_MAX_BYTES {
        return bad_request("path is longer than 4096 bytes");
    }
    if path.contains('\0') {
        return bad_request("path contains a NUL byte");
    }
    let runner = runner_for(&state).await;
    match runner.call(&RunnerRequest::FsDiff { id, path }).await {
        Err(e) => failure(e),
        Ok(RunnerReply::Err { code, message }) => {
            if is_unknown_op(&code, &message) {
                no_store(
                    axum::Json(TermDiffAnswer {
                        state: STATE_RUNNER_TOO_OLD.to_string(),
                        diff: None,
                        bytes: 0,
                        truncated: false,
                    })
                    .into_response(),
                )
            } else {
                runner_err(&code, &message)
            }
        }
        Ok(RunnerReply::Ok { data }) => match serde_json::from_value::<TermDiffAnswer>(data) {
            Ok(answer) => no_store(axum::Json(answer).into_response()),
            Err(_) => runner_bad_reply(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_fs_diff_unknown_variant_is_runner_too_old() {
        let old = "bad request: unknown variant `fs_diff`, expected one of `list`, `launch`";
        assert!(is_unknown_op("bad-request", old));
        // Another op unknown, or another bad-request, stays a 400.
        assert!(!is_unknown_op(
            "bad-request",
            "bad request: unknown variant `other`, expected one of `list`"
        ));
        assert!(!is_unknown_op("bad-request", "path contains a NUL byte"));
        assert!(!is_unknown_op("not-found", old));
    }
}
