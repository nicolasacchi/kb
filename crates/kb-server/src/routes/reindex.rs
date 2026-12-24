//! `POST /api/kb/{kb}/sources/{src}/reindex` — async reindex command
//! (topic 11 §B.3). Returns 202 + `{run, events}` per the async pattern.
//!
//! v0.0.1 implementation: walks the source folder via the EventBus by
//! emitting synthetic `watch.create` envelopes (the indexer treats them
//! the same as live FS events and re-indexes idempotently).

use crate::middleware::error_to_problem_json;
use crate::state::KbHandles;
use axum::{
    body::{Body, Bytes},
    extract::{Path, Query, State},
    http::{Response, StatusCode},
    response::IntoResponse,
    Json,
};
use kb_core::ids::RunId;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Serialize)]
pub struct ReindexResponse {
    pub run: String,
    pub events: String,
}

pub async fn post(
    State(state): State<Arc<KbHandles>>,
    Path((kb, src)): Path<(String, String)>,
    Query(params): Query<ReindexParams>,
    body: Bytes,
) -> Response<Body> {
    let (_kb_name, ctx) = match crate::routes::resolve_kb(&state, &kb) {
        Ok(v) => v,
        Err(resp) => return resp,
    };

    if src != ctx.source_slug.as_str() {
        let err = kb_core::Error::NotFound(format!("source {src}"));
        return error_to_problem_json(&err);
    }

    let params = match requested(params, &body) {
        Ok(v) => v,
        Err(resp) => return *resp,
    };
    spawn_walk(ctx, params).await
}

/// v0.6 — kb-level reindex shortcut. Each kb currently has a single
/// source so this is just the per-source endpoint without requiring
/// the caller to know the slug. Used by the SPA's "populate v0.6
/// fields" affordance + by anyone scripting against the API.
///
/// LOW (deep-review): SINGLE-SOURCE ASSUMPTION marker. When kb gains
/// multi-source-per-kb (no current milestone owns this), this route
/// either needs a `src` parameter or has to walk every configured
/// source. Today `spawn_walk` walks `ctx.source_path` (the kb's lone
/// source). If a second source were added without revisiting this
/// route, only the FIRST would reindex on `POST /api/kb/{kb}/reindex`.
pub async fn kb_post(
    State(state): State<Arc<KbHandles>>,
    Path(kb): Path<String>,
    Query(params): Query<ReindexParams>,
    body: Bytes,
) -> Response<Body> {
    let (_kb_name, ctx) = match crate::routes::resolve_kb(&state, &kb) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let params = match requested(params, &body) {
        Ok(v) => v,
        Err(resp) => return *resp,
    };
    spawn_walk(ctx, params).await
}

/// Options of a reindex, each a query param or a JSON field. Either `true`
/// turns it on; both default to off. The CLI sends them as query params
/// (`kb reindex --re-embed`, `--accept-deletes`).
#[derive(Debug, Default, Deserialize)]
pub struct ReindexParams {
    /// Force a real embed instead of reusing stored vectors.
    #[serde(default)]
    re_embed: bool,
    /// Delete the documents whose file is missing even if reconcile holds
    /// them back. Good for this one run.
    #[serde(default)]
    accept_deletes: bool,
}

fn requested(query: ReindexParams, body: &[u8]) -> Result<ReindexParams, Box<Response<Body>>> {
    if body.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(query);
    }
    let parsed: ReindexParams = serde_json::from_slice(body).map_err(|e| {
        Box::new(error_to_problem_json(&kb_core::Error::BadRequest(format!(
            "reindex body: {e}"
        ))))
    })?;
    Ok(ReindexParams {
        re_embed: query.re_embed || parsed.re_embed,
        accept_deletes: query.accept_deletes || parsed.accept_deletes,
    })
}

async fn spawn_walk(ctx: &crate::state::KbContext, params: ReindexParams) -> Response<Body> {
    let ReindexParams {
        re_embed,
        accept_deletes,
    } = params;
    // A missing folder is never taken for deleted files, so say so instead of
    // accepting a request that would do nothing.
    if accept_deletes && tokio::fs::read_dir(&ctx.source_path).await.is_err() {
        return error_to_problem_json(&kb_core::Error::Conflict(format!(
            "source folder {} is missing; mount or recreate it first",
            ctx.source_path.display()
        )));
    }
    let run = RunId::new();

    // Spawn a background walk that pushes a force `WatchWork` for each
    // existing artifact through the ingest sink. The indexer drains the
    // sink's channel and re-indexes. walkdir is sync — `spawn_blocking`
    // keeps the tokio executor responsive, and the sink's `blocking_send`
    // back-pressures the walk so a corpus larger than the channel can't
    // drop work (G7: the force path no longer overflows the broadcast).
    //
    // `skip_patterns` are threaded from the kb's config so the operator's
    // "don't index this" rule is honoured on explicit reindex too — not
    // just on live-watcher events.
    let ingest = ctx.ingest.clone();
    let path = ctx.source_path.clone();
    let skips = ctx.skip_patterns.clone();
    let storage = ctx.storage.clone();
    let kb = ctx.kb_name.clone();
    let last_reconcile = ctx.last_reconcile.clone();
    tokio::spawn(async move {
        // The walk only finds files. A reconcile pass also removes the rows of
        // files that are gone (with `reconcile_secs = 0` nothing else does) and
        // duplicate rows. It goes first: the walk can block on the queue for
        // minutes, and the operator accepted what is missing now.
        let (sink, root, patterns) = (ingest.clone(), path.clone(), skips.clone());
        let summary = if accept_deletes {
            kb_core::indexer::reconcile_accepting_deletes(sink, storage, root, patterns).await
        } else {
            kb_core::indexer::reconcile(sink, storage, root, patterns).await
        };
        crate::record_reconcile(&kb, &path, &last_reconcile, summary);
        let _ = tokio::task::spawn_blocking(move || {
            // `force = true`: explicit operator reindex bypasses the indexer's
            // byte-identical early return so parse, edges, anchors, and
            // coderefs re-run. It does not re-embed when the content hash,
            // model, and dim match — `re_embed` is that hatch (perf-04).
            // No mtime map: the operator wants the parse pipeline for every file.
            kb_core::indexer::walk_send_reindex(&ingest, &path, &skips, re_embed);
        })
        .await;
    });

    let mut resp = (
        StatusCode::ACCEPTED,
        Json(ReindexResponse {
            run: run.to_string(),
            events: format!("/api/events?filter=run:{run}"),
        }),
    )
        .into_response();
    resp.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    );
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deleting on request must be asked for, and by the right name.
    #[test]
    fn accept_deletes_is_off_unless_the_query_or_the_body_asks() {
        let accepts = |query: bool, body: &str| {
            let query = ReindexParams {
                re_embed: false,
                accept_deletes: query,
            };
            requested(query, body.as_bytes()).unwrap().accept_deletes
        };
        assert!(!accepts(false, ""));
        assert!(!accepts(false, r#"{"re_embed":true}"#));
        assert!(accepts(false, r#"{"accept_deletes":true}"#));
        assert!(accepts(true, ""));
        assert!(accepts(true, "{}"));
    }
}
