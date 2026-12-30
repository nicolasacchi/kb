//! `POST /api/terms/files/keep`: keep a document that a session left in its
//! folder (KEEPPLANS). The door beside `POST /api/terms/{id}/files/keep`
//! ([`super::upload::terms_files_keep`]) for a session that may have ended: it
//! names a session, not a terminal.
//!
//! **What can be asked for.** Only a file on the session's own list
//! ([`crate::routes::session_left`]), which is read again here from the
//! capture. The folder comes from that capture too, never from the caller.
//!
//! **Who reads.** The terminal runner (`fs_doc`): below that folder only, with
//! the containment and the hard denies of every other file read, one Markdown
//! or HTML file, whole. Nothing is read before somebody presses the button.
//!
//! **What is stored.** The document itself, not a stub, so that it reads and is
//! searched like any other. It is stored word for word or not at all: when the
//! secrets scrub finds anything, the file is refused (422) and nothing is
//! written. No file name and no content rides a log line.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::rejection::JsonRejection;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use serde::Deserialize;

use kb_core::filestore::{store_document, FileStoreError, FILES_QUOTA_BYTES};
use kb_core::session_scrub::{scrub_transcript, ScrubOptions};

use crate::middleware::Identity;
use crate::routes::session_left::{files_corpus, kept_copy, left_file};
use crate::routes::terms::{
    bad_request, no_store, not_found, payload_too_large, runner_bad_reply, runner_err, runner_for,
};
use crate::state::KbHandles;
use crate::terminal::files_read::{failure, runner_too_old, PATH_MAX_BYTES};
use crate::terminal::gate::gate;
use crate::terminal::runner_client::FsGetReply;
use crate::terminal::upload::{
    keep_problem, quota_full, ERR_TERMINAL_FILES_NOT_CONFIGURED, ERR_TERMINAL_KEEP_FAILED,
    KEEP_PERMITS,
};

/// `urn:kb:errors:terminal-keep-secret`: the secrets scrub found something, so
/// the document was not kept.
pub(crate) const ERR_TERMINAL_KEEP_SECRET: &str = "urn:kb:errors:terminal-keep-secret";

/// What an old runner's `bad-request` says to the `fs_doc` op.
const UNKNOWN_OP: &str = "unknown variant `fs_doc`";

/// The request. Unknown fields are refused.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeepLeftRequest {
    session_id: String,
    /// Below the folder of the session, as the card lists it.
    path: String,
}

fn keep_failed() -> Response<Body> {
    keep_problem(
        ERR_TERMINAL_KEEP_FAILED,
        StatusCode::INTERNAL_SERVER_ERROR,
        "the file could not be stored in the files corpus",
    )
}

/// Why a document was not stored.
enum NotStored {
    NotText,
    Secret,
    Store(FileStoreError),
}

pub async fn keep_left(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Result<axum::Json<KeepLeftRequest>, JsonRejection>,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let req = match body {
        Ok(axum::Json(r)) => r,
        Err(rej) if rej.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            return payload_too_large("keep request over 4 KiB");
        }
        Err(_) => return bad_request("invalid keep request"),
    };
    if req.path.is_empty() || req.path.len() > PATH_MAX_BYTES || req.path.contains('\0') {
        return bad_request("path must be 1 to 4096 bytes without a NUL byte");
    }
    let Some((kb, root)) = files_corpus(&state).await else {
        return keep_problem(
            ERR_TERMINAL_FILES_NOT_CONFIGURED,
            StatusCode::CONFLICT,
            "no files corpus is configured ([terminal.files] kb)",
        );
    };
    let Some(file) = left_file(&state, &req.session_id, &req.path).await else {
        return not_found("no such file on the list of this session");
    };

    let runner = runner_for(&state).await;
    let (head, bytes) = match runner.fs_doc(&file.folder, &req.path).await {
        Err(e) => return failure(e),
        Ok(FsGetReply::Err { code, message }) => {
            return match code.as_str() {
                "bad-request" if message.contains(UNKNOWN_OP) => runner_too_old(),
                "not-found" => not_found("the file is no longer in the folder"),
                _ => runner_err(&code, &message),
            };
        }
        Ok(FsGetReply::Chunk { head, bytes }) => (head, bytes),
    };
    if bytes.len() as u64 != head.size {
        return runner_bad_reply();
    }
    if bytes.is_empty() {
        return bad_request("file is empty");
    }

    let Ok(_permit) = KEEP_PERMITS.acquire().await else {
        return keep_failed();
    };
    let stored = tokio::task::spawn_blocking(move || {
        let text = std::str::from_utf8(&bytes)
            .ok()
            .filter(|t| !t.contains('\0'))
            .ok_or(NotStored::NotText)?;
        let (_, found) = scrub_transcript(text, &ScrubOptions::secrets_only());
        if found.total > 0 {
            return Err(NotStored::Secret);
        }
        store_document(&root, &file.owner, &req.path, &bytes, FILES_QUOTA_BYTES)
            .map_err(NotStored::Store)?;
        kept_copy(&kb, &root, &file.owner, &req.path)
            .ok_or_else(|| NotStored::Store(FileStoreError::Io("not there".to_string())))
    })
    .await;
    match stored {
        Ok(Ok(copy)) => no_store(axum::Json(copy).into_response()),
        Ok(Err(NotStored::NotText)) => bad_request("the file is not text"),
        Ok(Err(NotStored::Secret)) => keep_problem(
            ERR_TERMINAL_KEEP_SECRET,
            StatusCode::UNPROCESSABLE_ENTITY,
            "the file seems to hold a password or a key, so it was not kept",
        ),
        Ok(Err(NotStored::Store(FileStoreError::Quota { .. }))) => {
            quota_full("the files corpus is full")
        }
        Ok(Err(NotStored::Store(_))) | Err(_) => {
            tracing::warn!("keeping a document of a session in the files corpus failed");
            keep_failed()
        }
    }
}
