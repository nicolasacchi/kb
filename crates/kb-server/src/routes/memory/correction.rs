//! A memory that replaces another (`kb-supersedes`): what the new one keeps of
//! the old one, and the way back.
//!
//! [`take_over`] runs before the new memory is written: what the caller does
//! not name comes from the old one, so that a correction does not change who
//! gets a memory. [`undo`] is `DELETE /api/kb/{kb}/memories/{id}/replaces`.

use super::{own_tags, recall_corpora, verdicts::not_memories};
use crate::middleware::error_to_problem_json;
use crate::routes::artifacts::IngestBody;
use crate::routes::{buffered_join, resolve_kb, CorpusFut};
use crate::state::{KbContext, KbHandles};
use axum::{
    body::Body,
    extract::{Path, State},
    http::Response,
    response::IntoResponse,
    Json,
};
use kb_core::memory::{is_failed_outcome_tag, TrustSource, EVERYWHERE_TAGS};
use serde::Serialize;
use std::sync::Arc;

/// The words of `by_default` in the body of a new memory.
const REACH: &str = "reach";
const TAGS: &str = "tags";

/// What a new memory got from the one it replaces and its file cannot hold.
#[derive(Debug, Default)]
pub(in crate::routes) struct TakenOver {
    /// The old one's links as they are. A name among them may belong to a kb
    /// that is not there now.
    links: Option<(bool, Vec<String>)>,
    pin: bool,
}

impl TakenOver {
    /// The names the write may take without asking whether such a kb exists.
    pub(in crate::routes) fn known_links(&self) -> &[String] {
        self.links.as_ref().map_or(&[], |(_, names)| names)
    }

    /// Give the new memory its links and its pin. The file names the links too,
    /// but in the letters of a tag: `my_kb` would come back as `my-kb`.
    pub(in crate::routes) async fn give(self, ctx: &KbContext, id: &str) -> kb_core::Result<()> {
        let now = chrono::Utc::now().timestamp();
        if let Some((global, names)) = self.links {
            ctx.storage
                .memory_links_replace(id.to_string(), names, global, now)
                .await?;
            ctx.storage
                .memory_links_seeded_mark(id.to_string(), now)
                .await?;
        }
        if self.pin {
            ctx.storage.pinned_memory_add(id.to_string(), now).await?;
        }
        Ok(())
    }
}

/// Fill in what the caller did not name from the memory `body` replaces: who
/// gets it, its tags, its importance, its decay and its pin. `by_default` names
/// what the caller filled in without being asked (`reach`, `tags`): that counts
/// as not named, and stands when the old memory is not in this corpus.
///
/// Text from a web page takes over neither the pin nor "every project". The
/// verdicts of the old memory stay with it.
pub(in crate::routes) async fn take_over(
    ctx: &KbContext,
    body: &mut IngestBody,
    by_default: &[String],
) -> kb_core::Result<TakenOver> {
    let mut taken = TakenOver::default();
    let Some(old) = body
        .supersedes
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty() && ctx.memory_scope.is_some())
    else {
        return Ok(taken);
    };
    let (rows, _) = crate::routes::docs::gallery_snapshot(ctx).await?;
    let Some(old) = rows.iter().map(|r| &r.doc).find(|d| d.id == old) else {
        return Ok(taken);
    };
    let filled_in = |what: &str| by_default.iter().any(|word| word == what);
    let from_web = body
        .source
        .as_deref()
        .and_then(|s| TrustSource::parse(s.trim()))
        == Some(TrustSource::FetchedWeb);

    let names_reach = body.global.is_some() || !body.linked_kbs.is_empty();
    if !names_reach || filled_in(REACH) {
        let links = ctx.storage.memory_links_for(old.id.clone()).await?;
        let every = links.iter().any(|kb| kb == "*");
        let names: Vec<String> = links.into_iter().filter(|kb| kb != "*").collect();
        if !from_web {
            body.global = Some(every);
            body.linked_kbs = names.clone();
            taken.links = Some((every, names));
        } else {
            body.global = Some(false);
            if !names.is_empty() {
                body.linked_kbs = names.clone();
                taken.links = Some((false, names));
            }
        }
    }

    let names_tags = body.tags.iter().any(|t| !is_failed_outcome_tag(t));
    if !names_tags || filled_in(TAGS) {
        let kept: Vec<String> = own_tags(old)
            .iter()
            .filter(|t| !is_failed_outcome_tag(t))
            .filter(|t| !from_web || !EVERYWHERE_TAGS.contains(&t.as_str()))
            .cloned()
            .collect();
        if !kept.is_empty() {
            let failed = body.tags.drain(..).filter(|t| is_failed_outcome_tag(t));
            body.tags = kept.into_iter().chain(failed).collect();
        }
    }
    if body.salience.is_none() {
        body.salience = old.kb_salience;
    }
    if body.decay.is_none() {
        body.decay = old.kb_decay.clone();
    }
    taken.pin = !from_web && ctx.storage.pinned_memories_set().await?.contains(&old.id);
    Ok(taken)
}

/// The correction that was taken back.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct MemoryRestoredResponse {
    pub id: String,
    /// The memory that stands again. Absent when it was taken back before.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub restored: Option<String>,
}

/// `DELETE /api/kb/{kb}/memories/{id}/replaces`: the Undo of a correction, on
/// the NEW memory. It is forgotten and replaces nothing any more, in one write
/// of its file, so the old one is given again as it was before, a set-aside
/// included. 409 when `id` has been replaced itself: a newer memory says what
/// is right, and it stands on this one. A second call changes nothing.
///
/// `kb forget` of a correction does not do this: it brings nothing back.
pub async fn undo(
    State(state): State<Arc<KbHandles>>,
    Path((kb, id)): Path<(String, String)>,
) -> Response<Body> {
    match taken_back(&state, &kb, id).await {
        Ok(done) => Json(done).into_response(),
        Err(resp) => resp,
    }
}

#[allow(clippy::result_large_err)]
async fn taken_back(
    state: &KbHandles,
    kb: &str,
    id: String,
) -> Result<MemoryRestoredResponse, Response<Body>> {
    let refuse = |e: kb_core::Error| error_to_problem_json(&e);
    let (kb_name, ctx) = resolve_kb(state, kb)?;
    if ctx.memory_scope.is_none() {
        return Err(refuse(not_memories(kb_name.as_str())));
    }
    let gone = || kb_core::Error::NotFound(format!("artifact {id} in kb {kb_name}"));
    let doc = ctx
        .storage
        .get_by_id(id.clone())
        .await
        .map_err(refuse)?
        .ok_or_else(|| refuse(gone()))?;
    crate::routes::boundary::confine_source(&ctx.source_path, &doc).map_err(refuse)?;
    let path = std::path::Path::new(&doc.path);
    let src = tokio::fs::read_to_string(path)
        .await
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => refuse(gone()),
            _ => refuse(kb_core::Error::Storage(format!("read {id}: {e}"))),
        })?;
    let is_md = ctx.ext_map.is_markdown(path);
    // Its file, not the index: the press can come before the next reindex.
    let fields = if is_md {
        kb_core::parser::extract_markdown(&src).0
    } else {
        kb_core::parser::extract(&src)
    };
    let old = fields
        .kb_supersedes
        .map(|old| old.trim().to_string())
        .filter(|old| !old.is_empty());
    let Some(old) = old else {
        if fields.kb_status.as_deref() == Some(kb_core::memory::STATUS_FORGOTTEN) {
            return Ok(MemoryRestoredResponse { id, restored: None });
        }
        return Err(refuse(kb_core::Error::Conflict(format!(
            "{id} replaces no other memory"
        ))));
    };
    if let Some(newer) = newer_than(state, &id).await.map_err(refuse)? {
        return Err(refuse(kb_core::Error::Conflict(format!(
            "{id} was replaced itself, by {newer}"
        ))));
    }
    let now = chrono::Utc::now().timestamp();
    let undone = kb_core::memory::take_back_correction(&src, is_md, now);
    kb_core::fsx::write_atomic(path, undone.as_bytes()).map_err(refuse)?;
    ctx.bus.emit(
        "memory.forgotten",
        serde_json::json!({ "kb": kb_name.as_str(), "id": id.as_str(), "purged": false }),
    );
    Ok(MemoryRestoredResponse {
        id,
        restored: Some(old),
    })
}

/// A memory of any corpus that says it replaces `id`, as recall counts them.
async fn newer_than(state: &KbHandles, id: &str) -> kb_core::Result<Option<String>> {
    let mut futs: Vec<CorpusFut<'_, kb_core::Result<Option<String>>>> = Vec::new();
    for (_, ctx) in recall_corpora(state, "all", None) {
        futs.push(Box::pin(async move {
            let claims = ctx.storage.find_superseded_by(id.to_string()).await?;
            Ok(claims.into_iter().map(|d| d.id).next())
        }));
    }
    for found in buffered_join(futs, state.fanout_cap).await {
        if let Some(newer) = found? {
            return Ok(Some(newer));
        }
    }
    Ok(None)
}
