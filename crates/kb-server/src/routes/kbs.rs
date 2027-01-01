//! `GET /api/kbs` — list configured kbs with doc counts (topic 11 §B.1).

use crate::state::KbHandles;
use axum::{
    extract::{Query, State},
    response::{IntoResponse, Response},
    Json,
};
use kb_core::config::CorpusKind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct KbSummary {
    pub name: String,
    pub path: String,
    pub doc_count: u64,
    pub last_index_at: Option<i64>,
    /// When the newest document arrived (first indexed, unix seconds). `None`
    /// for a corpus without documents. Lets the corpus menu list the corpora
    /// that still receive documents first.
    pub newest_doc_at: Option<i64>,
    /// v0.9 M2 — `"global"` | `"project"` when this is a memory corpus;
    /// `None` for ordinary artifact corpora. Lets the SPA render the
    /// `/memory` view distinct from kb-docs/research.
    pub memory_scope: Option<String>,
    /// What this corpus holds: `"documents"` | `"memory"` | `"sessions"` |
    /// `"files"`. For display only: it decides which list or page shows the
    /// corpus, never access, recall or ranking.
    pub kind: CorpusKind,
    /// R0-opt-in — `[kb.foo] default_search_category` (e.g.
    /// `"memory-session"` on a sessions corpus). `None` when this kb has no
    /// configured default. Lets the SPA offer a one-click "make searchable
    /// by default" affordance when this kb is directly scoped, and explain
    /// why session transcripts already show up without typing
    /// `?category=memory-session`.
    pub default_search_category: Option<String>,
    /// DCB — `[kb.foo] code_url` (e.g. `https://kbc.example.com`), the kb-code
    /// daemon that indexes the repos this corpus's docs cite. `None` when
    /// this kb isn't linked to one — the SPA's Code section then renders
    /// extracted refs as inert rows ("not linked to a code repo") instead of
    /// resolving them. kb itself never opens an HTTP client to this URL
    /// (invariant #2/#4 — one live call direction, kb-code→kb).
    pub code_url: Option<String>,
    /// CONVREADER — `[kb.foo] code_repos`: operator-declared absolute repo
    /// root -> kb-code repo name. OMITTED when empty (the response is
    /// byte-identical for a config without the key). Host absolute paths,
    /// exposed to the same callers and with the same trust as `path` above.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub code_repos: Option<BTreeMap<String, String>>,
    /// OL-P2 — the embedding model this kb's embedder runs (`None` when the kb
    /// has no embedder, i.e. no `embedding_model` resolved). Lets the search
    /// page disable hybrid/semantic up front instead of learning it from a
    /// refused request.
    pub embedding_model: Option<String>,
    /// Documents that still have the vector of an earlier model, after the
    /// model was changed. `kb reindex` makes them again. OMITTED at 0.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub vectors_behind: Option<u64>,
    /// ux-01 — `[kb.foo] project_slugs`: repo basenames aliased onto this
    /// corpus. Always an array, empty when unset (unlike `code_repos`, which
    /// is omitted), so a client can tell "daemon knows no alias" from "daemon
    /// predates the field".
    pub project_slugs: Vec<String>,
    /// The corpus is paused (`kb pause`): nothing is indexed until `kb
    /// resume`. Always present, so a client can tell "not paused" from
    /// "daemon predates the field".
    pub paused: bool,
}

/// `GET /api/kbs?counts=false` — config fields only. Same field names as
/// [`KbSummary`] minus `doc_count`/`last_index_at`/`newest_doc_at` (absent, not
/// zero: a zero would read as "empty corpus").
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct KbConfigSummary {
    pub name: String,
    pub path: String,
    pub memory_scope: Option<String>,
    /// See [`KbSummary::kind`].
    pub kind: CorpusKind,
    pub default_search_category: Option<String>,
    pub code_url: Option<String>,
    /// CONVREADER — see [`KbSummary::code_repos`]; omitted when empty.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code_repos: Option<BTreeMap<String, String>>,
    /// OL-P2 — the embedding model this kb's embedder runs (`None` when the kb
    /// has no embedder, i.e. no `embedding_model` resolved). Lets the search
    /// page disable hybrid/semantic up front instead of learning it from a
    /// refused request.
    pub embedding_model: Option<String>,
    /// ux-01 — `[kb.foo] project_slugs`: repo basenames aliased onto this
    /// corpus. Always an array, empty when unset (unlike `code_repos`, which
    /// is omitted), so a client can tell "daemon knows no alias" from "daemon
    /// predates the field".
    pub project_slugs: Vec<String>,
    /// See [`KbSummary::paused`]. Read from the in-memory ingest gate.
    pub paused: bool,
}

#[derive(Debug, Deserialize, Default)]
pub struct ListParams {
    /// The literal `false` skips the per-corpus `count_rows` + last-run reads
    /// (the storage-actor fan-out). Absent or ANY other value (`true`, `0`,
    /// empty, garbage) gives the full listing — deliberately a string, not a
    /// bool, so a non-boolean value is never a 400.
    pub counts: Option<String>,
}

/// `Some` only when the kb declares at least one `code_repos` entry, so an
/// unconfigured kb serialises without the key.
fn declared_repos(ctx: &crate::state::KbContext) -> Option<BTreeMap<String, String>> {
    (!ctx.code_repos.is_empty()).then(|| ctx.code_repos.clone())
}

/// Pure projection of `[kb.*]` config. Synchronous on purpose: with no
/// `.await` in scope it cannot reach a storage actor, which is the property
/// the per-prompt hot path depends on.
pub(crate) fn config_summaries(state: &KbHandles) -> Vec<KbConfigSummary> {
    state
        .kbs
        .iter()
        .map(|(name, ctx)| KbConfigSummary {
            name: name.to_string(),
            path: ctx.source_path.to_string_lossy().to_string(),
            memory_scope: ctx.memory_scope.clone(),
            kind: ctx.kind,
            default_search_category: ctx.default_search_category.clone(),
            code_url: ctx.code_url.clone(),
            code_repos: declared_repos(ctx),
            embedding_model: ctx
                .embedder
                .as_ref()
                .map(|e| crate::embed_cache::embedder_model_name(e).to_string()),
            project_slugs: ctx.project_slugs.clone(),
            paused: ctx.ingest.gate().paused(),
        })
        .collect()
}

pub async fn list(
    State(state): State<Arc<KbHandles>>,
    Query(params): Query<ListParams>,
) -> Response {
    if params.counts.as_deref() == Some("false") {
        return Json(config_summaries(&state)).into_response();
    }
    Json(list_with_counts(&state).await).into_response()
}

async fn list_with_counts(state: &Arc<KbHandles>) -> Vec<KbSummary> {
    // FF-E — fan out the per-kb summary reads concurrently (bounded), collecting
    // in BTreeMap order. Pure reads.
    let mut futs: Vec<super::CorpusFut<'_, KbSummary>> = Vec::new();
    for (name, ctx) in &state.kbs {
        futs.push(Box::pin(async move {
            let doc_count = ctx.storage.count_rows().await.unwrap_or(0);
            let last_index_at = ctx
                .storage
                .last_run_for_source(ctx.source_slug.clone())
                .await
                .ok()
                .flatten()
                .and_then(|r| r.finished_at_unix);
            let newest_doc_at = ctx.storage.newest_doc_at().await.unwrap_or(None);
            let (behind, _) = ctx.vectors_behind().await;
            KbSummary {
                name: name.to_string(),
                path: ctx.source_path.to_string_lossy().to_string(),
                doc_count,
                last_index_at,
                newest_doc_at,
                memory_scope: ctx.memory_scope.clone(),
                kind: ctx.kind,
                default_search_category: ctx.default_search_category.clone(),
                code_url: ctx.code_url.clone(),
                code_repos: declared_repos(ctx),
                embedding_model: ctx
                    .embedder
                    .as_ref()
                    .map(|e| crate::embed_cache::embedder_model_name(e).to_string()),
                vectors_behind: (behind > 0).then_some(behind),
                project_slugs: ctx.project_slugs.clone(),
                paused: ctx.ingest.gate().paused(),
            }
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    super::buffered_join(futs, state.fanout_cap).await
}
