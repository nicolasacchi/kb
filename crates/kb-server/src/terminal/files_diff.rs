//! `GET /api/terms/{id}/diff?path=[&base=]` (CHGDIFF): the working-tree diff
//! of ONE file of a terminal's launch working directory against HEAD, or
//! against the base it names; and `GET /api/terms/{id}/changes?base=`: every
//! changed file of that directory, without its text.
//!
//! Like the sibling file routes these are pure relays. kb-server runs in a
//! container that cannot see the host's working directories, so the runner
//! (`kb-term`, `runner::diff` and `runner::changes`) resolves the path inside
//! the launch cwd with the kernel's containment, runs git with a fixed argv
//! under a deadline and a byte cap, and answers a typed state. This module
//! validates the request shape, asks the runner, and shapes the HTTP answer.
//! It reads no file and runs no git itself. `base` is `head` or `branch`:
//! two words, never a revision.
//!
//! **The gate is the shared GET gate** (`gate::gate_read`), the FIRST
//! statement of each handler: tier enabled (else a bodiless 404), the
//! `X-Kb-Intent: terminal` header, an exact-if-present `Origin`,
//! `Sec-Fetch-Site` of `same-origin`/`none` when present, no token callers,
//! no loopback bypass. A refused or malformed request never dials the runner.
//!
//! **Expected states are 200.** `diff`, `clean`, `untracked`, `binary`,
//! `too-large`, `not-a-repo`, `no-git`, `path-not-found` and (for the base
//! `branch`) `no-base` all come back as a typed [`TermDiffAnswer`]; only a
//! refusal is an error (`outside-root` 403, `not-a-file` 422, an unknown
//! session 404, runner down 503). The list answers a [`TermChangesAnswer`]
//! in the same way.
//!
//! **Version skew.** The runner deploys separately. A runner that predates
//! the op answers `bad-request` with a message starting
//! ``bad request: unknown variant `fs_diff` `` (kb-term pins that wording in
//! `an_unknown_op_answers_bad_request_naming_the_variant`); the relay turns
//! exactly that into a 200 `runner-too-old` so the SPA can say so. A runner
//! that knows the diff and not its `base` names the unknown field in the same
//! wording, which counts only for a request that carried one. Any other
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
use crate::terminal::wire::{
    ChangesBase, RunnerReply, RunnerRequest, TermChangesAnswer, TermDiffAnswer,
};

/// The state the relay itself answers when the runner predates `fs_diff`.
pub(crate) const STATE_RUNNER_TOO_OLD: &str = "runner-too-old";

/// What an old runner's `bad-request` message must contain (serde's
/// unknown-variant wording for the op name).
const UNKNOWN_OP_MARKER: &str = "unknown variant `fs_diff`";
/// The same of a runner that knows the diff and no base for it.
const UNKNOWN_BASE_MARKER: &str = "unknown field `base`";
/// The same for the list.
const UNKNOWN_LIST_MARKER: &str = "unknown variant `fs_changes`";

/// `?path=` and `?base=` only: there is no `root` (the diff is always of the
/// launch cwd), and any other parameter is a 400.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiffQuery {
    path: Option<String>,
    base: Option<ChangesBase>,
}

/// `?base=` only; absent it is the last commit.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangesQuery {
    base: Option<ChangesBase>,
}

/// True iff a runner `bad-request` is the old-runner answer to a diff.
fn is_unknown_op(code: &str, message: &str, with_base: bool) -> bool {
    code == "bad-request"
        && (message.contains(UNKNOWN_OP_MARKER)
            || (with_base && message.contains(UNKNOWN_BASE_MARKER)))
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
    let base = q.base;
    let request = RunnerRequest::FsDiff { id, path, base };
    match runner_for(&state).await.call(&request).await {
        Err(e) => failure(e),
        Ok(RunnerReply::Err { code, message }) => {
            if is_unknown_op(&code, &message, base.is_some()) {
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

/// `GET /api/terms/{id}/changes`.
pub async fn changes(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    query: Result<Query<ChangesQuery>, QueryRejection>,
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
    let base = q.base.unwrap_or(ChangesBase::Head);
    let request = RunnerRequest::FsChanges { id, base };
    let answer = match runner_for(&state).await.call(&request).await {
        Err(e) => return failure(e),
        Ok(RunnerReply::Err { code, message }) => {
            if code != "bad-request" || !message.contains(UNKNOWN_LIST_MARKER) {
                return runner_err(&code, &message);
            }
            TermChangesAnswer {
                state: STATE_RUNNER_TOO_OLD.to_string(),
                base_label: None,
                files: Vec::new(),
                more: 0,
                unnamed: 0,
                truncated: false,
            }
        }
        Ok(RunnerReply::Ok { data }) => match serde_json::from_value(data) {
            Ok(answer) => answer,
            Err(_) => return runner_bad_reply(),
        },
    };
    no_store(axum::Json(answer).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_fs_diff_unknown_variant_is_runner_too_old() {
        let old = "bad request: unknown variant `fs_diff`, expected one of `list`, `launch`";
        for with_base in [false, true] {
            assert!(is_unknown_op("bad-request", old, with_base));
            // Another op unknown, or another bad-request, stays a 400.
            let other = "bad request: unknown variant `other`, expected one of `list`";
            assert!(!is_unknown_op("bad-request", other, with_base));
            let nul = "path contains a NUL byte";
            assert!(!is_unknown_op("bad-request", nul, with_base));
            assert!(!is_unknown_op("not-found", old, with_base));
        }
        // The base is unknown only to a runner that was sent one.
        let older = "bad request: unknown field `base`, expected `id` or `path`";
        assert!(is_unknown_op("bad-request", older, true));
        assert!(!is_unknown_op("bad-request", older, false));
    }
}
