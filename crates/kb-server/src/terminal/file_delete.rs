//! `DELETE /api/terms/{id}/files/{name}`: delete one file that was sent into a
//! terminal (FILEDELETE).
//!
//! `name` is the stored name, as the listing of the upload folder shows it, and
//! never a path. The runner removes the file (`upload_remove`): only of a
//! terminal that runs, only from that terminal's own upload folder, with the
//! containment of the reads. A paused terminal keeps its files, because it goes
//! on with them, and an ended one has none: both are 404 and nothing changes.
//!
//! **The copy in kb goes too**, when this terminal's upload made it
//! ([`kb_core::filestore::copies_of_upload`]); the same bytes sent to another
//! terminal have a copy of their own, which is never looked at. It stays when
//! something needs it: another file of this terminal that shares the copy, a
//! document that links to it, a reading list that holds it, or a comment file of
//! it. Whether there is a comment file is all that is asked: a private note
//! counts, and the answer never says which of these it was. What cannot be
//! looked up is never read as "nobody needs it".
//!
//! The runner's file goes first: when the copy cannot follow, the answer says
//! so and the copy is still among the kept files. Both steps run to their end
//! when the client goes away meanwhile. There is no undo. No name
//! rides a log line or an event.

use std::path::Path as FsPath;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use serde::Serialize;

use kb_core::filestore::{copies_of_upload, UploadCopy};

use crate::middleware::Identity;
use crate::routes::capture::problem;
use crate::routes::session_left::files_corpus;
use crate::routes::terms::{bad_request, no_store, runner_bad_reply, runner_err, runner_for};
use crate::state::{KbContext, KbHandles};
use crate::terminal::binding::is_valid_term_id;
use crate::terminal::files_read::{failure, runner_too_old};
use crate::terminal::gate::gate;
use crate::terminal::wire::{RunnerReply, RunnerRequest, UploadRemoveData};

/// The runner's word that `upload_remove` is there (`ping.capabilities`).
pub(crate) const CAPABILITY: &str = "file_delete";

/// What an old runner's `bad-request` says to the op.
const UNKNOWN_OP: &str = "unknown variant `upload_remove`";

// What became of the file. `kb` tells of its copy in the files corpus:
// `removed`, `none` (there was none), `needed` (something in kb needs it, so it
// stays) or `failed` (it could not be deleted, so it stays).
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct FileDeleteAnswer {
    pub name: String,
    pub kb: String,
}

/// What became of the copy in kb.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KbCopy {
    Removed,
    Absent,
    Needed,
    Failed,
}

impl KbCopy {
    fn as_str(self) -> &'static str {
        match self {
            KbCopy::Removed => "removed",
            KbCopy::Absent => "none",
            KbCopy::Needed => "needed",
            KbCopy::Failed => "failed",
        }
    }
}

/// The shape of a stored name; the runner has the exact rule. What fails here
/// never dials it.
fn is_plain_name(name: &str) -> bool {
    (1..=255).contains(&name.len())
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

pub async fn delete_file(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path((id, name)): Path<(String, String)>,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !is_valid_term_id(&id) {
        return bad_request("invalid terminal id");
    }
    if !is_plain_name(&name) {
        return bad_request("not the name of an uploaded file");
    }
    // Detached: a client that goes away never leaves the copy in kb behind a
    // file that is gone, which no later press could take.
    let task = tokio::spawn(async move { delete_sent(&state, id, name).await });
    match task.await {
        Ok(answer) => answer,
        Err(_) => no_store(problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "it is not known whether the file was deleted",
        )),
    }
}

/// The runner's file, then the copy in kb.
async fn delete_sent(state: &Arc<KbHandles>, id: String, name: String) -> Response<Body> {
    let req = RunnerRequest::UploadRemove {
        id: id.clone(),
        name,
    };
    let gone: UploadRemoveData = match runner_for(state).await.call(&req).await {
        Err(e) => return failure(e),
        Ok(RunnerReply::Err { code, message }) => {
            return if code == "bad-request" && message.contains(UNKNOWN_OP) {
                runner_too_old()
            } else {
                runner_err(&code, &message)
            };
        }
        Ok(RunnerReply::Ok { data }) => match serde_json::from_value(data) {
            Ok(gone) => gone,
            Err(_) => return runner_bad_reply(),
        },
    };
    let kb = delete_copy(state, &id, &gone).await;
    if kb == KbCopy::Failed {
        tracing::warn!("a deleted terminal file left its copy in the files corpus");
    }
    let answer = FileDeleteAnswer {
        name: gone.name,
        kb: kb.as_str().to_string(),
    };
    no_store(axum::Json(answer).into_response())
}

/// Delete the copy of the upload `gone` of terminal `term_id`, unless it is
/// needed. With several (one a month, or one made by Keep) the answer is the
/// one that matters most to the reader: what stays before what went.
async fn delete_copy(state: &Arc<KbHandles>, term_id: &str, gone: &UploadRemoveData) -> KbCopy {
    let Some((kb, root)) = files_corpus(state).await else {
        return KbCopy::Absent;
    };
    let Some((kb_name, ctx)) = state.kbs.iter().find(|(name, _)| name.as_str() == kb) else {
        return KbCopy::Absent;
    };
    let (dir, term, stored) = (root.clone(), term_id.to_string(), gone.name.clone());
    let found = tokio::task::spawn_blocking(move || copies_of_upload(&dir, &term, &stored)).await;
    let Ok(Ok(copies)) = found else {
        return KbCopy::Failed;
    };
    let mut all = KbCopy::Absent;
    for copy in copies {
        let one = if gone.same.iter().any(|other| copy.is_of(other)) {
            KbCopy::Needed
        } else {
            // A comment is written under this lock too: none can arrive
            // between the look and the removal.
            let lock = state.review_lock_for(kb_name);
            let _guard = lock.lock().await;
            let comments = state.paths.kb_review_file(kb_name, copy.id().as_str());
            let needed = is_needed(state, ctx, &copy, &comments).await;
            match needed {
                Some(false) => remove_copy(ctx, &root, copy).await,
                Some(true) => KbCopy::Needed,
                None => KbCopy::Failed,
            }
        };
        all = match (all, one) {
            (KbCopy::Failed, _) | (_, KbCopy::Failed) => KbCopy::Failed,
            (KbCopy::Needed, _) | (_, KbCopy::Needed) => KbCopy::Needed,
            _ => one,
        };
    }
    all
}

/// Whether something in kb needs the copy; `None` when that cannot be known.
async fn is_needed(
    state: &Arc<KbHandles>,
    files: &KbContext,
    copy: &UploadCopy,
    comments: &FsPath,
) -> Option<bool> {
    if comments.try_exists().ok()? {
        return Some(true);
    }
    let id = copy.id().as_str().to_string();
    let lists = files.storage.list_entries_for_artifact(id.clone()).await;
    if !lists.ok()?.is_empty() {
        return Some(true);
    }
    // A link is recorded where the document that holds it lives.
    let mut asks: Vec<crate::routes::CorpusFut<'_, Option<bool>>> = Vec::new();
    for ctx in state.kbs.values() {
        let id = id.clone();
        asks.push(Box::pin(async move {
            let links = ctx.storage.backlinks_of(id).await;
            Some(!links.ok()?.is_empty())
        }));
    }
    let linked = crate::routes::buffered_join(asks, state.fanout_cap).await;
    if linked.contains(&Some(true)) {
        return Some(true);
    }
    (!linked.contains(&None)).then_some(false)
}

/// Delete the files and take the page out of the index now; the watcher then
/// clears what else hangs on it.
async fn remove_copy(ctx: &KbContext, root: &FsPath, copy: UploadCopy) -> KbCopy {
    let page = root.join(&copy.stub_rel);
    let root = root.to_path_buf();
    let gone = tokio::task::spawn_blocking(move || copy.remove(&root)).await;
    if !matches!(gone, Ok(Ok(()))) {
        return KbCopy::Failed;
    }
    let _ = ctx.storage.delete_by_path(page).await;
    KbCopy::Removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_file_name_reaches_the_runner() {
        for yes in ["0123456789ab-notes.md", "a", "A_b-c.PNG"] {
            assert!(is_plain_name(yes), "{yes}");
        }
        let long = "a".repeat(256);
        for no in [
            "",
            ".tmp-up-1",
            "..",
            "a/b",
            "a b",
            "a\0",
            "\u{e8}.md",
            &long,
        ] {
            assert!(!is_plain_name(no), "{no}");
        }
    }
}
