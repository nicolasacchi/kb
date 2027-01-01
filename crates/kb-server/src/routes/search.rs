//! `GET /api/search?q=&mode=hybrid|semantic|keyword&kb=` (default `hybrid`
//! after v0.1 — topic 11 §B.1, this plan §"Decisions taken"). For
//! semantic/hybrid, the route embeds the query via the kb's Embedder
//! before calling lance. If the kb has no embedder configured (kb.toml
//! missing `embedding_model`), semantic/hybrid return 400.

use crate::middleware::error_to_problem_json;
use crate::routes::context::{DegradedLane, QueryErrorClass};
use crate::routes::memory::verdicts::{asking_name, Verdicts};
use crate::routes::search_place::mark_places;
use crate::routes::search_project::{FoundProject, OfProject};
use crate::state::{KbContext, KbHandles};
use axum::{
    body::Body,
    extract::{Extension, Path, Query, State},
    http::Response,
    response::IntoResponse,
    Json,
};
use kb_core::config::{CorpusKind, SearchRanking};
use kb_core::docs_query::DocRow;
use kb_core::fusion::{one_list, CorpusLanes, LaneWeights};
use kb_core::storage::lance::{DocSummary, RowFilter};
use kb_core::types::KbName;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

const DEFAULT_LIMIT: u32 = 20;

/// SQ2 — candidate-pool size per arm for Rust-side hybrid fusion. Each
/// arm (BM25, vector) is fetched at `max(limit, FUSION_POOL)` so a doc
/// ranked just past `limit` in one arm but strong in the other still
/// reaches fusion. lance fused at only `limit`; this lifts that ceiling.
const FUSION_POOL: usize = 150;

/// Q-track — deeper candidate pool when a metadata/read-state filter or a
/// non-relevance sort is active, so the post-filter/post-sort has enough
/// ranked rows to fill the page (a rare tag shouldn't return 3 hits just
/// because the top-150 were mostly other tags). Bounded by a constant, not
/// the request, so a hostile `?limit=` can't amplify the kNN work.
const FILTERED_POOL: u32 = 400;

/// SQ4 — how many fused candidates the cross-encoder reranker rescores.
/// The reranker runs a forward pass per candidate, so we cap it; the tail
/// below this keeps its fusion order.
const RERANK_CANDIDATES: usize = 50;

/// SQ5 — chunk over-fetch multiplier: to surface N distinct docs from the
/// chunk arm, fetch N×this chunks (a doc owns several near passages).
const CHUNK_OVERFETCH: u32 = 8;

/// Hard ceiling on the requested page size. Caps the candidate-pool and
/// chunk over-fetch work a single request can trigger (a hostile
/// `?limit=1000000` otherwise issues a million-row kNN, amplified 8× by
/// the chunk arm). A page far larger than this isn't a real UI need.
const SEARCH_MAX_LIMIT: u32 = 200;

/// Q-track (board B1) — cap on how many `history` 'open' rows a
/// read-during-window filter (`read_from`/`read_to`) scans per corpus. The
/// filter needs the FULL set of artifact ids opened in the window (not a
/// page), so this is wider than `history_opens_in_window`'s other caller
/// (the per-session readings route, 500) but still bounded: a window
/// matching more rows than this silently keeps only the newest
/// `READ_WINDOW_LIMIT` (the query is `ORDER BY started_at DESC`), biasing
/// toward recency — the same direction the feature already leans.
const READ_WINDOW_LIMIT: u32 = 5000;

/// FF-B — one boxed per-corpus future for [`super::buffered_join`], carrying the
/// owning kb name alongside that corpus's arm result `A`. Boxed so the helper
/// takes a uniform `dyn Future` over the per-corpus closures.
type ArmFut<'a, A> =
    std::pin::Pin<Box<dyn std::future::Future<Output = (&'a KbName, A)> + Send + 'a>>;

#[derive(Debug, Deserialize)]
pub struct Params {
    pub q: String,
    /// `hybrid` (default) | `keyword` | `semantic`. Other values → 400.
    #[serde(default = "default_mode")]
    pub mode: String,
    pub kb: Option<String>,
    pub limit: Option<u32>,
    /// SQ3 — `one` (default) searches a single kb; `all` fans out across
    /// every kb on the daemon and merges results by cross-kb RRF.
    #[serde(default = "default_scope")]
    pub scope: String,
    /// SQ2c / Q-track — structured filters applied to the ranked candidate
    /// pool. `category` matches `kb-category` exactly; `folder` keeps hits
    /// whose source-relative path is in that folder (descendant-inclusive).
    /// Every column these read is already in `SEARCH_PROJECTION`, so the
    /// pool needs no widening — only deepening (`FILTERED_POOL`) so the
    /// post-filter doesn't starve the page.
    pub category: Option<String>,
    pub folder: Option<String>,
    /// Q-track facets (csv where multi-valued). `tags`/`exclude_tags` are
    /// any-of include / none-of exclude on the effective tag set;
    /// `status`/`severity` are any-of on `kb-status`/`kb-severity`; `caps`
    /// is all-of capability (`svg,interactive,code,longread`); `session`
    /// matches `kb_session` exactly. `since` is a relative window
    /// (`day|week|month|year`) over `since_field` (`created|modified`,
    /// default `modified`).
    pub tags: Option<String>,
    pub exclude_tags: Option<String>,
    pub status: Option<String>,
    pub severity: Option<String>,
    pub caps: Option<String>,
    pub since: Option<String>,
    pub since_field: Option<String>,
    pub session: Option<String>,
    /// Q-track read-state facet (csv of `unread|in_progress|read`, any-of)
    /// and sort menu. `sort` ∈ `relevance` (default) `|opened|modified|
    /// created|indexed|title|words|progress`; `dir` ∈ `asc|desc` (default
    /// per-key). Read-state + `opened`/`progress` lean on the reading
    /// rollup; the rest sort `DocSummary` columns.
    pub read: Option<String>,
    pub sort: Option<String>,
    pub dir: Option<String>,
    /// Q-track (board B1) — read-during window: keep only hits whose
    /// artifact has a `history` 'open' row with `started_at` inside
    /// `[read_from, read_to]` (either bound optional — an open end
    /// defaults to the epoch / now). Independent of `?read=` (current
    /// read STATE): this is "was it opened during this window", combined
    /// with an implicit AND. Unix seconds; the CLI accepts calendar dates
    /// and converts before the request reaches here.
    pub read_from: Option<i64>,
    pub read_to: Option<i64>,
    /// Q-track — reading-list membership filter: keep only hits whose
    /// artifact is an entry of this list (per-kb). Resolved to an
    /// artifact-id set via `list_entries_for_list`.
    pub list: Option<String>,
    /// Full-search-page opt-in (track F). `detail=full` widens each `Hit`
    /// with the gallery-card metadata (summary, tags, counts, capability
    /// flags) in one round-trip. Absent — the fast `Cmd+K` popup — and
    /// every hit serializes byte-identically to the slim contract.
    pub detail: Option<String>,
    /// Optional federated-search budget in milliseconds. An arm that misses
    /// it is dropped and named in `degraded` (`error_class: timeout`);
    /// absent means no cap. `scope=one` does not swallow, so this only
    /// bounds the federated fan-out.
    pub deadline_ms: Option<u64>,
    /// `scope=all` only: ask just the corpora that hold one of these kinds
    /// (csv of `documents|files|memory|sessions`; another word → 400). The
    /// choice is made before the fan-out, so a corpus of another kind costs
    /// nothing, takes no place in the page and is not a `degraded` one.
    pub holds: Option<String>,
    /// `scope=all` only: corpora to leave out by name (csv). The search page
    /// has asked the corpus it is in already.
    pub except: Option<String>,
    /// Only what is of this project, by its id or by the label a list shows
    /// (`search_project.rs` says what is). Transcripts never are here: they
    /// have a search of their own. `narrowed` in the answer says that it was
    /// applied.
    pub project: Option<String>,
    /// Only what `since_field` puts at or after `since_unix` and before
    /// `until_unix` (unix seconds). With `since` too, the later start counts.
    pub since_unix: Option<i64>,
    pub until_unix: Option<i64>,
}

impl Params {
    fn asked_project(&self) -> Option<&str> {
        self.project
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
    }

    /// What the answer says of `project`, `since_unix` and `until_unix`.
    fn narrowed(&self, of: Option<&OfProject>, corpora: Vec<String>) -> Option<SearchNarrowed> {
        if of.is_none() && !self.has_period() {
            return None;
        }
        Some(SearchNarrowed {
            projects: of.map(|of| of.named.clone()),
            corpora: of.map(|_| corpora),
            since_unix: self.since_unix,
            until_unix: self.until_unix,
            cut: false,
        })
    }

    fn has_period(&self) -> bool {
        self.since_unix.is_some() || self.until_unix.is_some()
    }
}

fn default_mode() -> String {
    "hybrid".to_string()
}

fn default_scope() -> String {
    "one".to_string()
}

/// Which timestamp the `since` window filters on.
#[derive(Clone, Copy)]
enum SinceField {
    Created,
    Modified,
}

/// Q-track — the search page's structured metadata filters, parsed once
/// from the query params and applied to the relevance-ranked candidate
/// pool (single-kb + per-corpus federated) and to the browse listing. The
/// drift-prone predicate leaves (tag fallback, folder descendant rule,
/// capability roll-up) are REUSED from `kb_core::docs_query`
/// (`tags_for`, `folder_matches`, `Capability::matches`) so search can't
/// drift from the gallery; the equality + date checks are inline. Read-
/// state is NOT here — it needs the per-kb reading rollup and is applied
/// by the caller (Q4).
struct Filters {
    category: Option<String>,
    folder: Option<String>,
    tags: Vec<String>,
    exclude_tags: Vec<String>,
    status: Vec<String>,
    severity: Vec<String>,
    caps: Vec<kb_core::docs_query::Capability>,
    since_unix: Option<i64>,
    until_unix: Option<i64>,
    since_field: SinceField,
    session: Option<String>,
    /// The request names one corpus and it holds captured sessions, so its
    /// transcripts are results. Never set on a federated read (R0).
    sessions_corpus: bool,
}

/// Does this corpus hold captured sessions? The shared test,
/// [`kb_core::sessions::is_sessions_corpus`].
pub(super) fn is_sessions_corpus(kb: &KbName, default_category: Option<&str>) -> bool {
    kb_core::sessions::is_sessions_corpus(kb.as_str(), default_category)
}

impl Filters {
    fn from_params(p: &Params) -> Self {
        let norm = |s: &Option<String>| {
            s.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        let since_field = match p.since_field.as_deref() {
            Some("created") => SinceField::Created,
            _ => SinceField::Modified,
        };
        Filters {
            category: norm(&p.category),
            folder: p
                .folder
                .as_deref()
                .map(|s| s.trim().trim_matches('/'))
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            tags: split_csv(p.tags.as_deref()),
            exclude_tags: split_csv(p.exclude_tags.as_deref()),
            status: split_csv(p.status.as_deref()),
            severity: split_csv(p.severity.as_deref()),
            caps: parse_caps(p.caps.as_deref()),
            since_unix: parse_since(p.since.as_deref()).max(p.since_unix),
            until_unix: p.until_unix,
            since_field,
            session: norm(&p.session),
            sessions_corpus: false,
        }
    }

    /// True when any metadata filter is set — the signal to deepen the
    /// candidate pool so the post-filter doesn't starve the page.
    fn any(&self) -> bool {
        self.category.is_some()
            || self.folder.is_some()
            || !self.tags.is_empty()
            || !self.exclude_tags.is_empty()
            || !self.status.is_empty()
            || !self.severity.is_empty()
            || !self.caps.is_empty()
            || self.since_unix.is_some()
            || self.until_unix.is_some()
            || self.session.is_some()
    }

    /// The kind of row [`Self::keep`] can let through on a federated read:
    /// transcripts only when the caller asked for that category, documents
    /// otherwise (R0). Everything `keep` checks beyond that only narrows it.
    fn row_filter(&self) -> RowFilter {
        if self.category.as_deref() == Some(kb_core::sessions::MEMORY_SESSION_CATEGORY) {
            RowFilter::Transcripts
        } else {
            RowFilter::Documents
        }
    }

    /// Does this row pass every metadata filter? `source_path` is the kb's
    /// source root, needed to derive the row's folder (same derivation the
    /// gallery's `DocRow` uses).
    fn keep(&self, d: &kb_core::storage::lance::DocSummary, source_path: &std::path::Path) -> bool {
        use kb_core::docs_query::{folder_matches, tags_for};
        // R0 — session-transcript artifacts are an internal episodic store
        // (browsable via /api/sessions, semantically searchable via
        // `kb recollect`); they are NEVER document-search results. Drop them
        // unless the caller explicitly asked for them (`?category=memory-session`)
        // or named the sessions corpus itself.
        // The kb's own gallery already excludes them at the lance scan; this is
        // the equivalent gate for the relevance-ranked search pool.
        if d.kb_category.as_deref() == Some(kb_core::sessions::MEMORY_SESSION_CATEGORY)
            && self.category.as_deref() != Some(kb_core::sessions::MEMORY_SESSION_CATEGORY)
            && !self.sessions_corpus
        {
            return false;
        }
        if let Some(cat) = &self.category {
            if d.kb_category.as_deref() != Some(cat.as_str()) {
                return false;
            }
        }
        if let Some(fld) = &self.folder {
            let folder = kb_core::paths::doc_folder(&d.path, source_path);
            if !folder_matches(&folder, fld) {
                return false;
            }
        }
        if !self.tags.is_empty() || !self.exclude_tags.is_empty() {
            let row_tags = tags_for(d);
            if !self.tags.is_empty() && !row_tags.iter().any(|t| self.tags.iter().any(|q| q == t)) {
                return false;
            }
            if !self.exclude_tags.is_empty()
                && row_tags
                    .iter()
                    .any(|t| self.exclude_tags.iter().any(|x| x == t))
            {
                return false;
            }
        }
        // MI-W2.3 — a soft-forgotten memory (`kb-status: forgotten`, the
        // tombstone `DELETE …/artifacts/{id}` now writes by default) is
        // DELIBERATELY NOT auto-excluded here. `status` only ever narrows
        // when the caller explicitly asks for one (`?status=forgotten` or
        // any other value) — there is no default-exclude the way R0
        // hard-excludes `memory-session` above. This is a considered
        // choice, not an oversight: the entire point of a soft-forget
        // tombstone (vs. the old hard delete) is that the artifact still
        // EXISTS and stays findable — a trash can you can search, not a
        // silent hole. `recall` is the one surface that DOES drop it
        // (`rerank_with_policy_scored`'s `status == "forgotten"` filter,
        // invariant #10) because recall's whole contract is "current,
        // curated facts"; plain search's contract is "everything indexed
        // in this corpus", and a tombstoned memory is still indexed. The one
        // exception is a search that asks for memories by kind
        // (`holds=memory`): see `leave_forgotten` in `federated_search`.
        if !self.status.is_empty() {
            match d.kb_status.as_deref() {
                Some(s) if self.status.iter().any(|q| q == s) => {}
                _ => return false,
            }
        }
        if !self.severity.is_empty() {
            match d.kb_severity.as_deref() {
                Some(s) if self.severity.iter().any(|q| q == s) => {}
                _ => return false,
            }
        }
        for cap in &self.caps {
            if !cap.matches(d) {
                return false;
            }
        }
        if let Some(session) = &self.session {
            if d.kb_session.as_deref() != Some(session.as_str()) {
                return false;
            }
        }
        if self.since_unix.is_some() || self.until_unix.is_some() {
            let t = match self.since_field {
                SinceField::Created => d.created_unix,
                SinceField::Modified => d.mtime_unix,
            };
            let within = |t: i64| {
                self.since_unix.is_none_or(|since| t >= since)
                    && self.until_unix.is_none_or(|until| t < until)
            };
            if !t.is_some_and(within) {
                return false;
            }
        }
        true
    }
}

/// Split a csv param into trimmed, non-empty tokens.
fn split_csv(s: Option<&str>) -> Vec<String> {
    match s {
        Some(s) => s
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .collect(),
        None => Vec::new(),
    }
}

/// Parse a `caps` csv into capabilities, dropping unknown tokens. Mirrors
/// the gallery's `routes::docs::parse_caps`.
fn parse_caps(s: Option<&str>) -> Vec<kb_core::docs_query::Capability> {
    use kb_core::docs_query::Capability;
    match s {
        Some(s) => s
            .split(',')
            .filter_map(|tok| match tok.trim() {
                "svg" => Some(Capability::Svg),
                "interactive" => Some(Capability::Interactive),
                "code" => Some(Capability::Code),
                "longread" => Some(Capability::Longread),
                _ => None,
            })
            .collect(),
        None => Vec::new(),
    }
}

/// Resolve a relative `since` window to an absolute unix-seconds floor.
/// The search page's presets are `day|week|month|year` (the gallery uses
/// `7d|30d`); anything else (incl. "all") → no filter.
fn parse_since(s: Option<&str>) -> Option<i64> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs() as i64;
    match s? {
        "day" => Some(now - 86_400),
        "week" => Some(now - 7 * 86_400),
        "month" => Some(now - 30 * 86_400),
        "year" => Some(now - 365 * 86_400),
        _ => None,
    }
}

/// Parse the `read` csv into the set of read-states to keep. Unknown
/// tokens are dropped; an empty result means "no read-state filter".
fn parse_read(s: Option<&str>) -> Vec<kb_core::lists::ReadState> {
    use kb_core::lists::ReadState;
    match s {
        Some(s) => s
            .split(',')
            .filter_map(|t| match t.trim() {
                "unread" => Some(ReadState::Unread),
                "in_progress" => Some(ReadState::InProgress),
                "read" => Some(ReadState::Read),
                _ => None,
            })
            .collect(),
        None => Vec::new(),
    }
}

/// Q-track — the search-page sort axis. `Relevance` is the score order the
/// arms already produce (and the only one the rerank touches); the rest
/// re-order the filtered pool. `Opened`/`Progress` read the reading rollup.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SearchSort {
    Relevance,
    Opened,
    Modified,
    Created,
    Indexed,
    Title,
    Words,
    Progress,
}

impl SearchSort {
    fn parse(s: Option<&str>) -> Self {
        match s {
            Some("opened") => Self::Opened,
            Some("modified") => Self::Modified,
            Some("created") => Self::Created,
            Some("indexed") => Self::Indexed,
            Some("title") => Self::Title,
            Some("words") => Self::Words,
            Some("progress") => Self::Progress,
            _ => Self::Relevance,
        }
    }

    /// Default direction: title is A→Z (asc); everything else is
    /// newest/most-first (desc).
    fn default_desc(self) -> bool {
        !matches!(self, Self::Title)
    }
}

/// `None` sorts as the smallest value (matches `docs_query::cmp_rows` and
/// the SPA's `-Infinity`), so missing timestamps fall to the bottom on a
/// descending sort.
fn cmp_opt_time(a: Option<i64>, b: Option<i64>) -> std::cmp::Ordering {
    a.unwrap_or(i64::MIN).cmp(&b.unwrap_or(i64::MIN))
}

/// Compare two pool rows under a non-relevance sort. Mirrors
/// `docs_query::cmp_rows` for the `DocSummary` columns and reads the
/// reading rollup for `Opened`/`Progress`.
///
/// `a_key`/`b_key` are the rollup-map lookup keys AND the stable
/// tiebreak — separate from `a.id`/`b.id` because the single-kb caller and
/// the federated caller use different keyspaces over the SAME rollup-map
/// type: single-kb passes the plain id (unique within one corpus);
/// federated passes `hit_key(kb, id)` (ids collide across corpora, see
/// `hit_key`'s doc comment) so two corpora's same-id rows sort and
/// tie-break independently instead of colliding.
fn cmp_search(
    a: &kb_core::storage::lance::DocSummary,
    a_key: &str,
    b: &kb_core::storage::lance::DocSummary,
    b_key: &str,
    sort: SearchSort,
    desc: bool,
    rollup: &std::collections::HashMap<String, kb_core::reading::ReadRollup>,
) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let opened = |key: &str| rollup.get(key).and_then(|r| r.last_opened_unix);
    let progress = |key: &str| rollup.get(key).map(|r| r.completion_pct).unwrap_or(0);
    let ord = match sort {
        SearchSort::Relevance => Ordering::Equal,
        SearchSort::Modified => cmp_opt_time(a.mtime_unix, b.mtime_unix),
        SearchSort::Created => cmp_opt_time(a.created_unix, b.created_unix),
        SearchSort::Indexed => cmp_opt_time(a.indexed_at_unix, b.indexed_at_unix),
        SearchSort::Title => a.title.cmp(&b.title),
        SearchSort::Words => a.word_count.unwrap_or(0).cmp(&b.word_count.unwrap_or(0)),
        SearchSort::Opened => cmp_opt_time(opened(a_key), opened(b_key)),
        SearchSort::Progress => progress(a_key).cmp(&progress(b_key)),
    };
    let primary = if desc { ord.reverse() } else { ord };
    primary.then_with(|| a_key.cmp(b_key))
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct SearchResponse {
    pub hits: Vec<Hit>,
    /// Total server time in ms from the start of the handler to the
    /// final response — includes embedding, index queries, and
    /// serialization. Pre-v0.14 this only covered the lance query
    /// (post-embed), which under-reported wall time by 50–100 ms.
    pub ms: u64,
    /// Wall-time of the query-embedding step in ms. `0` when the
    /// embedding came from the daemon's LRU cache, or when the search
    /// mode didn't need an embedding (mode=keyword).
    pub embed_ms: u64,
    /// True when the query-embedding LRU served this request.
    pub cache_hit: bool,
    /// Swallowed per-corpus failures. Absent when empty so a healthy
    /// search stays byte-identical. Populated only by the federated fan-out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        feature = "ts-export",
        ts(as = "Option<Vec<crate::routes::context::DegradedLane>>", optional)
    )]
    pub degraded: Vec<crate::routes::context::DegradedLane>,
    /// Only for a request with `project`, `since_unix` or `until_unix`: what was
    /// applied. A daemon that does not know them says nothing here.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub narrowed: Option<SearchNarrowed>,
}

/// What `project`, `since_unix` and `until_unix` came to.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct SearchNarrowed {
    /// Every project that has the name that was asked for: a declared one, or
    /// one of a conversation. A corpus can be called so without any.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub projects: Option<Vec<FoundProject>>,
    /// Those of the corpora asked that have something of these projects.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub corpora: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub since_unix: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub until_unix: Option<i64>,
    /// More rows of a corpus have the words than were looked through, so one
    /// that fits can be missing.
    pub cut: bool,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Default, Serialize)]
pub struct Hit {
    pub id: String,
    pub title: String,
    /// Absolute on-disk path (what the indexer stored).
    pub path: String,
    /// Track U — source-root-relative path; the SPA builds the
    /// `/a/<kb>/<source_relative>` permalink from this.
    pub source_relative: String,
    pub kb_category: Option<String>,
    pub kb_status: Option<String>,
    pub kb_severity: Option<String>,
    /// SQ1 — relevance score (higher = more relevant) carried from the
    /// lance arm's score/distance column. Additive: lets clients debug
    /// ranking; `null` when the backend surfaced no score.
    pub score: Option<f32>,
    /// The passage of the document's own text that holds the most different
    /// words of the search, rare ones first; whitespace-collapsed, with an
    /// ellipsis where the text goes on. Absent when the words stand only in
    /// the title or in a list of contents, when no word stands anywhere (a
    /// hit by meaning), and without a query: `summary` is what to show then.
    /// On the slim and on the rich (`detail=full`) answer, for the returned
    /// page only.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
    /// The heading `snippet` stands under. Only of an HTML document, and not
    /// for the text under its title: there the document opens at the top.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub section: Option<HitSection>,
    /// No word of the search stands in the title or the text; the document is
    /// only near it in meaning. Words such as "the" or "della" do not count.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<bool>", optional))]
    pub by_meaning: bool,
    /// Where this hit stands (from 0) in the list of the hits by words, which
    /// `score` was made of. With `scope=all` that list is the one of all
    /// corpora, after the filters; under `[server] search_ranking =
    /// "per-corpus"` it is the one of its own corpus. Absent when the search by
    /// words did not run (`mode=semantic`) or did not find it.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bm25_rank: Option<u32>,
    /// Same as `bm25_rank`, for the hits by meaning. Corpora on different
    /// models have a list each. `?mode=keyword` never carries it.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vec_rank: Option<u32>,
    // --- Rich-hit metadata (track F — the full search page, `?detail=full`).
    // Populated ONLY when the flag is set; every field skips serialization
    // when None, so the fast-popup payload (no flag) stays byte-identical to
    // the slim contract. Field names + nullability mirror `DocResponse`
    // (`/api/kb/{kb}/docs/{id}`) so the SPA reuses its existing card
    // vocabulary; the `kb` field below is the template for this
    // absent-or-value wire shape (`ts(optional)` + `skip_serializing_if`).
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub word_count: Option<u32>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub longread: Option<bool>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mtime_unix: Option<i64>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indexed_at_unix: Option<i64>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_unix: Option<i64>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub svg_count: Option<u32>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table_count: Option<u32>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code_block_count: Option<u32>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_canvas: Option<bool>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_form: Option<bool>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_animation: Option<bool>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_details: Option<bool>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_math: Option<bool>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_drag: Option<bool>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub js_loc: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub css_loc: Option<String>,
    /// Q-track — server-derived read-state (`unread|in_progress|read`) from
    /// the per-kb reading rollup; works in federated scope (where the
    /// SPA's single-kb `useReadingProgress` can't reach). `read_pct` is the
    /// furthest point 0..100 for the reading chip; `last_opened_unix` is
    /// the most-recent open visit (backs the "opened …" chip + `sort=opened`).
    /// All three only populate when `detail=full` AND the artifact has been
    /// opened (or carries a list read-override), so the slim popup payload
    /// is untouched.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_state: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_pct: Option<u8>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_opened_unix: Option<i64>,
    /// SQ3 — corpus this hit came from. Omitted on single-kb
    /// (`scope=one`) responses (so they stay byte-identical); set on
    /// federated (`scope=all`) results so the client can build the
    /// `/a/<kb>/<source_relative>` permalink.
    /// ts: optional (absent-or-value on the wire), unlike the sibling
    /// Options above which serialize as explicit null.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kb: Option<String>,
    /// What that corpus holds, in the words of `holds=`: `files` is a file
    /// kept from a terminal. Set where `kb` is set.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<CorpusKind>,
    /// A memory that a newer one replaces, and which one. Only in the answer
    /// to a `scope=all` search whose `holds=` names `memory`. Such a hit stands
    /// after all others, unless the request names an order.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaced_by: Option<ReplacedBy>,
    /// The owner said that this memory is wrong, or, when the request names a
    /// `project`, that it is not for that one. Agents do not get it; a search
    /// still finds it, in its place.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<bool>", optional))]
    pub set_aside: bool,
}

/// A heading of a served document. `id` is its address there: the reader opens
/// the document at it with `?sec=`.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HitSection {
    pub id: String,
    pub heading: String,
}

/// The memory that stands in the place of a replaced one: the newest of the
/// chain that was not forgotten. It may be in another corpus.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReplacedBy {
    pub kb: String,
    pub id: String,
    pub title: String,
    /// For the permalink, as on [`Hit`].
    pub source_relative: String,
    /// Every memory of the chain was forgotten since; this is its last one.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<bool>", optional))]
    pub forgotten: bool,
}

/// Copy the rich gallery-card metadata off a `DocSummary` onto a `Hit`
/// when `detail=full` was requested; a no-op otherwise, so the fast-popup
/// payload stays byte-identical (every rich field skips serialization
/// while it's None). Shared by the single-kb and federated paths so the
/// two construction sites can never drift. The columns it reads are
/// projected by `Storage::SEARCH_PROJECTION` (lance); on an un-widened row
/// they decode to None and this stays a no-op.
fn apply_rich(hit: &mut Hit, r: &kb_core::storage::lance::DocSummary, rich: bool) {
    if !rich {
        return;
    }
    hit.summary = r.summary.clone();
    hit.tags = Some(r.tags.clone());
    hit.word_count = r.word_count;
    hit.longread = r.longread;
    hit.mtime_unix = r.mtime_unix;
    hit.indexed_at_unix = r.indexed_at_unix;
    hit.created_unix = r.created_unix;
    hit.svg_count = r.svg_count;
    hit.table_count = r.table_count;
    hit.code_block_count = r.code_block_count;
    hit.has_canvas = r.has_canvas;
    hit.has_form = r.has_form;
    hit.has_animation = r.has_animation;
    hit.has_details = r.has_details;
    hit.has_math = r.has_math;
    hit.has_drag = r.has_drag;
    hit.js_loc = r.js_loc.clone();
    hit.css_loc = r.css_loc.clone();
}

/// Q-track — stamp the server-derived read-state fields onto a `Hit` from
/// the reading rollup, when `rich`. A row absent from the rollup is Unread
/// (no pct / last-opened). No-op when not rich, so the slim Cmd+K payload
/// stays byte-identical.
fn apply_read(
    hit: &mut Hit,
    id: &str,
    rollup: &std::collections::HashMap<String, kb_core::reading::ReadRollup>,
    rich: bool,
) {
    if !rich {
        return;
    }
    match rollup.get(id) {
        Some(rr) => {
            hit.read_state = Some(rr.state.as_str().to_string());
            hit.read_pct = Some(rr.completion_pct);
            hit.last_opened_unix = rr.last_opened_unix;
        }
        None => hit.read_state = Some("unread".to_string()),
    }
}

/// Q-track (board B1) — per-arm rank map (id -> 0-based rank in THAT
/// arm's own result order), captured before RRF fusion overwrites
/// `DocSummary::score` with the fused value. Backs `Hit.bm25_rank`/
/// `vec_rank`.
fn rank_map(
    hits: &[kb_core::storage::lance::DocSummary],
) -> std::collections::HashMap<String, u32> {
    hits.iter()
        .enumerate()
        .map(|(i, d)| (d.id.clone(), i as u32))
        .collect()
}

/// Federated-only cross-corpus identity key. `DocSummary::id` is a hash of
/// the source-relative path (`kb_core::ids::ArtifactId::from_path`), NOT
/// globally unique — two kbs sharing a rel path (a shared root
/// `index.html` template is the common case) hash to the SAME id. Every
/// per-hit map `federated_search` builds ACROSS corpora (the merged read
/// rollup, `bm25_rank`/`vec_rank`) keys on
/// `hit_key(kb, id)` rather than `id` alone, so a later corpus's same-id
/// row never silently overwrites an earlier corpus's entry. `':'` is a
/// safe separator: kb names are `[a-z0-9_-]+` (`KbName::new`) and never
/// contain it.
fn hit_key(kb: &str, id: &str) -> String {
    format!("{kb}:{id}")
}

pub async fn get(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<crate::middleware::Identity>,
    Query(params): Query<Params>,
) -> Response<Body> {
    if !matches!(params.mode.as_str(), "hybrid" | "keyword" | "semantic") {
        let err = kb_core::Error::BadRequest(format!(
            "unsupported mode {:?}; expected one of: hybrid, keyword, semantic",
            params.mode
        ));
        return error_to_problem_json(&err);
    }
    if !matches!(params.scope.as_str(), "one" | "all") {
        return error_to_problem_json(&kb_core::Error::BadRequest(format!(
            "unsupported scope {:?}; expected one of: one, all",
            params.scope
        )));
    }
    if let Err(refused) = super::check_ask(params.since_unix, params.until_unix, None, None) {
        return refused;
    }
    // Capture before any fan-out (invariant #28) — identity is Attribution.
    let user = identity.user.clone();
    // SQ3 — federated fan-out. Branch BEFORE the single-kb resolution so
    // `scope=one` keeps its exact path (incl. the no-embedder→400 below).
    if params.scope == "all" {
        return federated_search(&state, &params, user).await;
    }

    // Resolve kb. If unspecified and exactly one kb is configured, use it.
    // Borrow `params.kb` (don't move it) so `Filters::from_params(&params)`
    // can still take a whole-struct borrow below.
    let kb_name: KbName = match params.kb.as_deref() {
        Some(s) => match KbName::new(s) {
            Ok(k) => k,
            Err(e) => return error_to_problem_json(&e),
        },
        None if state.kbs.len() == 1 => state.kbs.keys().next().unwrap().clone(),
        None => {
            let err = kb_core::Error::BadRequest(
                "must specify ?kb= when daemon serves multiple kbs".into(),
            );
            return error_to_problem_json(&err);
        }
    };

    let Some(ctx) = state.kbs.get(&kb_name) else {
        let err = kb_core::Error::NotFound(format!("kb {kb_name}"));
        return error_to_problem_json(&err);
    };

    let limit = params.limit.unwrap_or(DEFAULT_LIMIT).min(SEARCH_MAX_LIMIT);
    let ranking = state.config.read().await.server.search_ranking;
    // Track F — opt-in rich hit payload (the full search page).
    let rich = params.detail.as_deref() == Some("full");

    // SQ2c / Q-track — structured metadata filters over the candidate pool.
    let mut filters = Filters::from_params(&params);
    // R0-opt-in — a `?category`-less request against a kb configured with
    // `default_search_category` (e.g. the sessions corpus's
    // "memory-session") defaults `Filters.category` to it, so a user who
    // has directly scoped to that kb doesn't have to type/remember the
    // category every time. Fires ONLY on genuine absence — an explicit
    // `?category=` (any value, including "memory-session" itself) always
    // passes through `Filters::from_params` unchanged. `scope=all` never
    // reaches this branch (it returns via `federated_search` above), so R0
    // stays default-exclude for the federated path (architecture invariant
    // #11).
    if params.category.is_none() {
        if let Some(default_cat) = &ctx.default_search_category {
            filters.category = Some(default_cat.clone());
        }
    }
    // Lets transcripts through without narrowing to them, so the corpus's
    // other documents stay findable.
    filters.sessions_corpus = is_sessions_corpus(&kb_name, ctx.default_search_category.as_deref());
    let project = match params.asked_project() {
        Some(asked) => {
            let memories = memory_rows(&state, ctx.kind == CorpusKind::Memory, None).await;
            Some(OfProject::of(&state, asked, &memories, None).await)
        }
        None => None,
    };
    let project = project.as_ref();
    let of_project = |d: &DocSummary| project.is_none_or(|of| of.keeps(kb_name.as_str(), &d.id));
    let mut narrowed = params.narrowed(project, {
        let has = project.is_some_and(|of| of.has(kb_name.as_str()));
        has.then(|| kb_name.to_string()).into_iter().collect()
    });
    let unread_links = project.map(|of| of.degraded.clone()).unwrap_or_default();
    let has_filter = filters.any() || project.is_some();
    // Q-track — read-state facet + sort menu.
    let read_filter = parse_read(params.read.as_deref());
    let sort = SearchSort::parse(params.sort.as_deref());
    let desc = match params.dir.as_deref() {
        Some("asc") => false,
        Some("desc") => true,
        _ => sort.default_desc(),
    };
    // Q-track — reading-list membership filter: resolve the list's entries
    // to an artifact-id set once, then keep only hits in it.
    let list_ids: Option<std::collections::HashSet<String>> = match params
        .list
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(lid) => ctx
            .storage
            .list_entries_for_list(lid.to_string())
            .await
            .ok()
            .map(|es| es.into_iter().map(|e| e.artifact_id).collect()),
        None => None,
    };
    // Q-track (board B1) — read-during window: resolve to the set of
    // artifact ids with a `history` 'open' row inside [read_from, read_to]
    // once per request (an open bound defaults to the epoch / now). Reused
    // by both the browse and query paths below.
    let read_window_ids: Option<std::collections::HashSet<String>> =
        match (params.read_from, params.read_to) {
            (None, None) => None,
            (from, to) => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                Some(
                    ctx.storage
                        .history_opens_in_window(
                            from.unwrap_or(0),
                            to.unwrap_or(now),
                            READ_WINDOW_LIMIT,
                        )
                        .await
                        .unwrap_or_default()
                        .into_iter()
                        .filter_map(|r| r.artifact_id)
                        .collect(),
                )
            }
        };
    // The reading rollup is needed to decorate rich cards, to apply the
    // read-state facet, and for the opened/progress sorts. The popup (no
    // rich, no read, relevance sort) never fetches it.
    let needs_rollup = rich
        || !read_filter.is_empty()
        || matches!(sort, SearchSort::Opened | SearchSort::Progress);
    // Deepen the pool whenever a filter, the read facet, the read-during
    // window, the list filter, or a non-relevance sort will thin/reorder it
    // before truncation — so the page isn't starved (hybrid over-fetches on
    // its own path regardless).
    let deepen = has_filter
        || list_ids.is_some()
        || read_window_ids.is_some()
        || !read_filter.is_empty()
        || sort != SearchSort::Relevance;
    let fetch_limit = if deepen {
        (limit).max(FILTERED_POOL)
    } else {
        limit
    };

    // Q-track — BROWSE mode. An empty query has no relevance signal, so skip
    // the embed + lance arms entirely and serve a filtered/sorted listing
    // (like the gallery), defaulting the sort to Modified. This makes the
    // search page a unified query+browse surface.
    if params.q.trim().is_empty() {
        let started = Instant::now();
        let rows = match crate::routes::docs::gallery_snapshot(ctx).await {
            Ok((rows, _edge_counts)) => rows,
            Err(_) => Arc::default(),
        };
        let rollup = if needs_rollup {
            ctx.storage
                .reading_rollup(user.clone())
                .await
                .unwrap_or_default()
        } else {
            std::collections::HashMap::new()
        };
        let mut filtered: Vec<&kb_core::storage::lance::DocSummary> = rows
            .iter()
            .map(|r| &r.doc)
            .filter(|r| filters.keep(r, &ctx.source_path) && of_project(r))
            .filter(|r| list_ids.as_ref().is_none_or(|s| s.contains(&r.id)))
            .filter(|r| read_window_ids.as_ref().is_none_or(|s| s.contains(&r.id)))
            .collect();
        if !read_filter.is_empty() {
            filtered.retain(|r| {
                let st = rollup
                    .get(&r.id)
                    .map(|x| x.state)
                    .unwrap_or(kb_core::lists::ReadState::Unread);
                read_filter.contains(&st)
            });
        }
        // No relevance to preserve — Relevance falls back to Modified DESC.
        let (bsort, bdesc) = if sort == SearchSort::Relevance {
            (SearchSort::Modified, true)
        } else {
            (sort, desc)
        };
        filtered.sort_by(|a, b| cmp_search(a, &a.id, b, &b.id, bsort, bdesc, &rollup));
        let mut hits: Vec<Hit> = filtered
            .into_iter()
            .take(limit as usize)
            .map(|r| {
                let mut hit = Hit {
                    id: r.id.clone(),
                    title: r.title.clone(),
                    source_relative: kb_core::paths::doc_rel_path(&r.path, &ctx.source_path),
                    path: r.path.clone(),
                    kb_category: r.kb_category.clone(),
                    kb_status: r.kb_status.clone(),
                    kb_severity: r.kb_severity.clone(),
                    score: None,
                    kb: None,
                    ..Default::default()
                };
                apply_rich(&mut hit, r, rich);
                apply_read(&mut hit, &r.id, &rollup, rich);
                hit
            })
            .collect();
        let mut degraded = unread_links;
        mark_set_aside(
            &state,
            params.asked_project(),
            Some(&kb_name),
            None,
            &mut hits,
            &mut degraded,
        )
        .await;
        let ms = started.elapsed().as_millis() as u64;
        return Json(SearchResponse {
            hits,
            ms,
            embed_ms: 0,
            cache_hit: false,
            degraded,
            narrowed,
        })
        .into_response();
    }

    // Start the wall-time clock here so `ms` reflects what the user
    // actually waits for, including the embedding step. Pre-v0.14 the
    // clock started AFTER `embed_one` returned, which made the
    // response look ~80 ms faster than it really was.
    let started = Instant::now();

    // Idempotent ensure for whichever index path we'll use. ensure_*
    // are cheap when the index already exists (per
    // kb_core::storage::lance findings on "Index already exists" → Ok).
    // Surface a real Err as problem+json rather than continuing into a
    // less-specific BM25/vector failure downstream.
    if let Err(e) = ctx.storage.ensure_fts_index().await {
        return error_to_problem_json(&e);
    }

    let needs_vector = matches!(params.mode.as_str(), "hybrid" | "semantic");
    let mut query_vec: Option<Vec<f32>> = None;
    let mut embed_ms: u64 = 0;
    let mut cache_hit: bool = false;
    let mut embed_miss: Option<crate::routes::context::QueryErrorClass> = None;
    if needs_vector {
        // Demand an embedder; if absent, surface a clean 400.
        let Some(emb) = &ctx.embedder else {
            let err = kb_core::Error::BadRequest(format!(
                "kb {kb_name} has no embedding_model configured; \
                 semantic + hybrid search require one. Run \
                 `kb model set <model> --kb {kb_name}` to enable."
            ));
            return error_to_problem_json(&err);
        };
        // SQ5 — ensure the index the vector arm will actually query.
        let ensure_vec = if ctx.chunked {
            ctx.storage.ensure_chunk_vector_index().await
        } else {
            ctx.storage.ensure_vector_index().await
        };
        if let Err(e) = ensure_vec {
            return error_to_problem_json(&e);
        }
        if ctx.re_embedding().await {
            embed_miss = Some(crate::routes::context::QueryErrorClass::Reembed);
        }
        let embedded = match embed_miss {
            Some(_) => None,
            None => Some(crate::embed_cache::embed_query(&state.embed_cache, emb, &params.q).await),
        };
        match embedded {
            None => {}
            Some(Ok(out)) => {
                embed_ms = out.embed_ms;
                cache_hit = out.cache_hit;
                query_vec = Some(out.vec);
            }
            Some(Err(e)) => {
                // v0.44 X6 — a dead query embedder degrades to BM25 and is
                // NAMED in `degraded[]`, exactly like the federated path
                // (it used to be a hard problem+json on scope=one only).
                tracing::warn!(kb = %kb_name, error = %e, "search: query embed failed; falling back to keyword");
                embed_miss = Some(crate::routes::context::QueryErrorClass::Embed);
            }
        }
        // TM-track — record the query-side embed stage (only on a real
        // embed; a cache hit did no model work).
        if !cache_hit && query_vec.is_some() {
            state
                .metrics
                .observe_search_stage(crate::state::SearchStage::Embed, embed_ms);
        }
    }

    // v0.7.1 P2 — match the mode AND the embedding together so the
    // semantic/hybrid arms bind the vector by pattern instead of
    // `query_vec.unwrap()`. The validation above guarantees a vector is
    // present for those modes, but a structural `unwrap()` in a request
    // handler is a panic waiting on a future refactor; the catch-all
    // arm returns a 400 instead.
    // TM-track — time the query stage in isolation (excludes embed) and
    // attribute it to the mode's storage path.
    let q_started = Instant::now();
    // Q-track (board B1) — per-arm rank maps for the honest arm
    // decomposition (`Hit.bm25_rank`/`vec_rank`). Populated inside
    // whichever mode arm(s) below actually ran; empty otherwise (e.g. a
    // pure `semantic` request never populates `bm25_rank_by_id`).
    let mut bm25_rank_by_id: std::collections::HashMap<String, u32> =
        std::collections::HashMap::new();
    let mut vec_rank_by_id: std::collections::HashMap<String, u32> =
        std::collections::HashMap::new();
    // A failed query embed runs the keyword arm (the named degradation above).
    let effective_mode: &str = if embed_miss.is_some() {
        "keyword"
    } else {
        params.mode.as_str()
    };
    let (stage, result) = match (effective_mode, query_vec) {
        ("keyword", _) => {
            let r = ctx
                .storage
                .bm25_query(params.q.clone(), fetch_limit, ctx.typo_tolerance)
                .await;
            if let Ok(hits) = &r {
                bm25_rank_by_id = rank_map(hits);
            }
            (crate::state::SearchStage::Bm25, r)
        }
        ("semantic", Some(v)) => {
            let r = if ctx.chunked {
                ctx.storage
                    .chunk_vector_query(v, fetch_limit.saturating_mul(CHUNK_OVERFETCH), fetch_limit)
                    .await
            } else {
                ctx.storage.vector_query(v, fetch_limit).await
            };
            if let Ok(hits) = &r {
                vec_rank_by_id = rank_map(hits);
            }
            (crate::state::SearchStage::Vector, r)
        }
        ("hybrid", Some(v)) => {
            // SQ2 — fuse in Rust over an over-fetched candidate pool
            // instead of lance's blind top-`limit` RRF. Storage's own
            // `hybrid_query` is left untouched (memory recall depends on
            // it; root invariant #10/#11). Vector arm is passed first so
            // equal-score ties resolve the same way lance's
            // `[vector, fts]` reranker does.
            // Over-fetch at least FUSION_POOL; deepen to FILTERED_POOL when a
            // filter/sort will thin the pool before truncation.
            let pool = (fetch_limit as usize).max(FUSION_POOL) as u32;
            let vec_res = if ctx.chunked {
                ctx.storage
                    .chunk_vector_query(v, pool.saturating_mul(CHUNK_OVERFETCH), pool)
                    .await
            } else {
                ctx.storage.vector_query(v, pool).await
            };
            let bm_res = ctx
                .storage
                .bm25_query(params.q.clone(), pool, ctx.typo_tolerance)
                .await;
            let fused = match (vec_res, bm_res) {
                // ONERANK: one corpus is a list of one, so a search here and a
                // search everywhere weigh a document the same way.
                (Ok(meaning), Ok(words)) if ranking == SearchRanking::OneList => {
                    let corpus = CorpusLanes {
                        kb: (),
                        space: (!meaning.is_empty()).then(|| (String::new(), ctx.chunked)),
                        bonus: graph_bonus(ctx, &meaning, &words).await,
                        meaning,
                        words,
                        docs: 0,
                    };
                    let mut listed = one_list(
                        vec![corpus],
                        LaneWeights::for_search(&params.q),
                        Some(&params.q),
                    );
                    // Nothing is cut before the filters: a hit by words only
                    // stands behind many near ones, and must still be there
                    // when they are filtered out. Another order than relevance
                    // is made of the best ones, as always.
                    if sort != SearchSort::Relevance && narrowed.is_none() {
                        listed.truncate(pool as usize);
                    }
                    for l in &listed {
                        if let Some(rank) = l.words_rank {
                            bm25_rank_by_id.insert(l.doc.id.clone(), rank);
                        }
                        if let Some(rank) = l.meaning_rank {
                            vec_rank_by_id.insert(l.doc.id.clone(), rank);
                        }
                    }
                    Ok(listed.into_iter().map(|l| l.doc).collect::<Vec<_>>())
                }
                (Ok(vec_hits), Ok(bm_hits)) => {
                    // Q-track (board B1) — capture each arm's OWN rank
                    // before fusion overwrites `DocSummary::score` with
                    // the fused RRF value below.
                    vec_rank_by_id = rank_map(&vec_hits);
                    bm25_rank_by_id = rank_map(&bm_hits);
                    // Fuse the full over-fetched pool and apply the
                    // title-match boost. Filtering + truncation to `limit`
                    // happen uniformly after the match (SQ2c), so a boosted
                    // or filtered hit ranked past `limit` can still surface.
                    let mut f = kb_core::fusion::rrf_fuse(
                        vec![vec_hits, bm_hits],
                        kb_core::fusion::RRF_K,
                        fuse_arm_to(pool, narrowed.is_some()),
                    );
                    kb_core::fusion::apply_title_boost(
                        &mut f,
                        &params.q,
                        kb_core::fusion::TITLE_BOOST,
                    );
                    // GS-track — opt-in graph-degree boost, same placement
                    // contract as the title boost (full pool, pre-filter,
                    // pre-truncation). Non-relevance sorts re-order later
                    // and the SQ4 reranker overwrites scores, so the flag
                    // needs no extra gating here.
                    if let Some(w) = ctx.graph_boost {
                        let degrees = ctx.storage.edge_counts().await.unwrap_or_default();
                        kb_core::fusion::apply_graph_boost(&mut f, &degrees, w);
                    }
                    Ok(f)
                }
                (Err(e), _) | (_, Err(e)) => Err(e),
            };
            (crate::state::SearchStage::Hybrid, fused)
        }
        (mode, _) => {
            return error_to_problem_json(&kb_core::Error::BadRequest(format!(
                "search mode {mode:?} reached the query stage without an embedding"
            )));
        }
    };
    state
        .metrics
        .observe_search_stage(stage, q_started.elapsed().as_millis() as u64);
    let ms = started.elapsed().as_millis() as u64;

    let rows = match result {
        Ok(rows) => rows,
        Err(e) => return error_to_problem_json(&e),
    };
    if let Some(narrowed) = &mut narrowed {
        let words = match effective_mode {
            "semantic" => vec_rank_by_id.len(),
            _ => bm25_rank_by_id.len(),
        };
        let all = project.is_none_or(|of| of.has_all(kb_name.as_str()));
        narrowed.cut = words >= fetch_limit as usize && (params.has_period() || !all);
    }
    // SQ2c / Q-track — apply structured metadata filters to the pool. The
    // folder rule now goes through `docs_query::folder_matches` (via
    // `Filters::keep`), so search folder filtering is identical to the
    // gallery's descendant-inclusive semantics.
    let mut filtered: Vec<kb_core::storage::lance::DocSummary> = rows
        .into_iter()
        .filter(|r| filters.keep(r, &ctx.source_path) && of_project(r))
        .filter(|r| list_ids.as_ref().is_none_or(|s| s.contains(&r.id)))
        .filter(|r| read_window_ids.as_ref().is_none_or(|s| s.contains(&r.id)))
        .collect();
    // Q-track — read-state rollup backs the read facet, the opened/progress
    // sorts, and rich-card decoration. Scope it to the filtered candidate ids
    // (≤ FILTERED_POOL): the rollup is consumed only for these hits, so the
    // window scan stays proportional to the page instead of the whole
    // (append-only) history table. Empty (no fetch) when nothing needs it, so
    // the popup path does zero extra work.
    let rollup = if needs_rollup {
        // In the order of relevance only the head can be on the page: the
        // reranker moves nothing from below `RERANK_CANDIDATES`.
        let head = if sort == SearchSort::Relevance && read_filter.is_empty() {
            (limit as usize).max(RERANK_CANDIDATES)
        } else {
            filtered.len()
        };
        let ids: Vec<String> = filtered.iter().take(head).map(|r| r.id.clone()).collect();
        ctx.storage
            .reading_rollup_for_ids(ids, user.clone())
            .await
            .unwrap_or_default()
    } else {
        std::collections::HashMap::new()
    };
    if !read_filter.is_empty() {
        filtered.retain(|r| {
            let st = rollup
                .get(&r.id)
                .map(|x| x.state)
                .unwrap_or(kb_core::lists::ReadState::Unread);
            read_filter.contains(&st)
        });
    }
    // SQ4 — rerank ONLY for relevance sort: a cross-encoder reorders by
    // relevance, which would fight an explicit date/title/read sort. The
    // rerank runs before truncation so a strong-but-low hit can be lifted.
    if sort == SearchSort::Relevance {
        if let Some(reranker) = &ctx.reranker {
            rerank_hits(reranker, &params.q, &mut filtered).await;
        }
    } else {
        filtered.sort_by(|a, b| cmp_search(a, &a.id, b, &b.id, sort, desc, &rollup));
    }
    // Truncate to the page size and project to the wire shape.
    let mut hits: Vec<Hit> = filtered
        .into_iter()
        .take(limit as usize)
        .map(|r| {
            // Clone the slim fields so `r` stays whole for `apply_rich`'s
            // borrow (the rich fields are read, not moved). ≤200 rows.
            let mut hit = Hit {
                id: r.id.clone(),
                title: r.title.clone(),
                source_relative: kb_core::paths::doc_rel_path(&r.path, &ctx.source_path),
                path: r.path.clone(),
                kb_category: r.kb_category.clone(),
                kb_status: r.kb_status.clone(),
                kb_severity: r.kb_severity.clone(),
                score: r.score,
                bm25_rank: bm25_rank_by_id.get(&r.id).copied(),
                vec_rank: vec_rank_by_id.get(&r.id).copied(),
                kb: None,
                ..Default::default()
            };
            apply_rich(&mut hit, &r, rich);
            apply_read(&mut hit, &r.id, &rollup, rich);
            hit
        })
        .collect();

    // PLACE — for exactly the returned page: never widens the candidate pool.
    let unplaced = mark_places(&state, &params.q, Some(&kb_name), None, &mut hits).await;
    let mut unread_verdicts = Vec::new();
    mark_set_aside(
        &state,
        params.asked_project(),
        Some(&kb_name),
        None,
        &mut hits,
        &mut unread_verdicts,
    )
    .await;

    // Emit query event on the kb's bus.
    ctx.bus.emit(
        "query",
        serde_json::json!({
            "kb": kb_name.as_str(),
            "q": params.q,
            "mode": params.mode,
            "hits": hits.len(),
            "ms": ms,
            "embed_ms": embed_ms,
            "cache_hit": cache_hit,
        }),
    );

    Json(SearchResponse {
        hits,
        ms,
        embed_ms,
        cache_hit,
        degraded: embed_miss
            .map(|class| {
                crate::routes::context::degraded_of(kb_name.as_str(), "search.vector", class)
            })
            .into_iter()
            .chain(unplaced)
            .chain(unread_links)
            .chain(unread_verdicts)
            .collect(),
        narrowed,
    })
    .into_response()
}

/// What the graph boost adds to the hits of one corpus; nothing when it is off.
async fn graph_bonus(
    ctx: &KbContext,
    meaning: &[DocSummary],
    words: &[DocSummary],
) -> HashMap<String, f32> {
    let Some(weight) = ctx.graph_boost else {
        return HashMap::new();
    };
    let degrees = ctx.storage.edge_counts().await.unwrap_or_default();
    let ids = meaning.iter().chain(words).map(|d| d.id.as_str());
    kb_core::fusion::graph_bonuses(ids, &degrees, weight)
}

/// What one corpus gives to a `scope=all` search.
enum ArmHits {
    /// `search_ranking = "one-list"`: the hits of the two searches as they came,
    /// for [`one_list`]. The order is made when every corpus has answered.
    Lanes {
        meaning: Vec<DocSummary>,
        words: Vec<DocSummary>,
        space: Option<(String, bool)>,
        bonus: HashMap<String, f32>,
    },
    /// `search_ranking = "per-corpus"`: already in this corpus's own order.
    Ordered(Vec<DocSummary>),
}

impl ArmHits {
    fn by_words(ranking: SearchRanking, words: Vec<DocSummary>) -> Self {
        match ranking {
            SearchRanking::OneList => Self::Lanes {
                meaning: Vec::new(),
                words,
                space: None,
                bonus: HashMap::new(),
            },
            SearchRanking::PerCorpus => Self::Ordered(words),
        }
    }

    fn retain(&mut self, keep: impl Fn(&DocSummary) -> bool) {
        match self {
            Self::Lanes { meaning, words, .. } => {
                meaning.retain(&keep);
                words.retain(&keep);
            }
            Self::Ordered(hits) => hits.retain(&keep),
        }
    }

    /// Every document once.
    fn ids(&self) -> Vec<String> {
        let ids: std::collections::BTreeSet<&str> = match self {
            Self::Lanes { meaning, words, .. } => {
                let both = meaning.iter().chain(words);
                both.map(|d| d.id.as_str()).collect()
            }
            Self::Ordered(hits) => hits.iter().map(|d| d.id.as_str()).collect(),
        };
        ids.into_iter().map(str::to_string).collect()
    }
}

/// RANK1/RANK3 — may the fuse of `search_ranking = "per-corpus"` weight by raw
/// per-corpus scores?
///
/// What an arm's `DocSummary::score` actually is, per mode:
/// * `keyword` — raw BM25 (corpus-local IDF: a bounded heuristic across
///   corpora, but one kind).
/// * `hybrid` — the per-corpus `rrf_fuse` of the vector and BM25 rankings
///   (`1/(K+rank)` per lane) plus title/graph boost. It is derived from RANKS,
///   never from a raw cosine, so the embedding model that produced the vector
///   ranking does not change its scale: arms on different models are
///   comparable. Only an arm that fell back to plain BM25 (no embedder,
///   failed/late embed) carries a different kind.
/// * `semantic` — the raw vector similarity itself, which is only comparable
///   between arms on ONE model.
///
/// `contributing` / `vector_arms` / `distinct_models` are derived from arms
/// that returned at least one hit: an empty or skipped arm has no score and
/// must not affect comparability.
fn fed_scores_comparable(
    mode: &str,
    contributing: usize,
    vector_arms: usize,
    distinct_models: usize,
) -> bool {
    match mode {
        "hybrid" => contributing > 0 && vector_arms == contributing,
        "semantic" => contributing > 0 && vector_arms == contributing && distinct_models == 1,
        _ => true,
    }
}

/// FILESIDX — the files-corpus federation guard. Returns the name of the
/// `[terminal.files] kb` corpus when a `scope=all` read must skip it:
/// `federated` is off (the default) and the request does not name that kb
/// (`kb=`). A search that asks for its kind (`holds=files`) does not ask here.
/// Mirrors R0's transcript exclusion; the corpus is dropped BEFORE
/// the fan-out, so ranking and the `(kb, id)` merge are untouched (#28) and
/// the skip is not a failure (no `degraded[]` entry).
pub(crate) fn federation_excluded<'a>(
    cfg: &'a kb_core::config::KbConfig,
    requested_kb: Option<&str>,
) -> Option<&'a str> {
    let name = cfg.terminal.files_kb()?;
    if cfg.terminal.files_kb_federated() || requested_kb.map(str::trim) == Some(name) {
        return None;
    }
    Some(name)
}

fn is_forgotten(d: &DocSummary) -> bool {
    d.kb_status.as_deref() == Some(kb_core::memory::STATUS_FORGOTTEN)
}

/// How many rows of one corpus the fuse of its two arms keeps. The words of a
/// request with a project or a period are looked for in all that both arms
/// gave: the arm by meaning is always full, and must not push them out.
fn fuse_arm_to(pool: u32, narrowed: bool) -> usize {
    let arms = if narrowed { 2 } else { 1 };
    pool as usize * arms
}

/// The rows of one memory corpus, or why they could not be read.
pub(super) struct MemoryRows<'a> {
    pub(super) kb: &'a str,
    source_path: &'a std::path::Path,
    pub(super) rows: Result<Arc<Vec<DocRow>>, QueryErrorClass>,
}

/// The rows of every memory corpus, from the shared gallery memos (#15), or
/// nothing when `wanted` is false. All of them, also one that the request
/// leaves out: a memory is often replaced from another corpus.
pub(super) async fn memory_rows(
    state: &KbHandles,
    wanted: bool,
    deadline: Option<Instant>,
) -> Vec<MemoryRows<'_>> {
    let mut futs: Vec<super::CorpusFut<'_, MemoryRows<'_>>> = Vec::new();
    for (name, ctx) in &state.kbs {
        if !wanted || ctx.kind != CorpusKind::Memory {
            continue;
        }
        futs.push(Box::pin(async move {
            let read = crate::routes::docs::gallery_snapshot(ctx);
            let rows = match crate::routes::context::within_deadline(deadline, read).await {
                Ok(Ok((rows, _edge_counts))) => Ok(rows),
                Ok(Err(e)) => {
                    tracing::warn!(kb = %name, error = %e, "federated search: memory rows unreadable; what replaces what is not known here");
                    Err(crate::routes::context::classify_query_error(&e.to_string()))
                }
                Err(()) => Err(QueryErrorClass::Timeout),
            };
            MemoryRows {
                kb: name.as_str(),
                source_path: &ctx.source_path,
                rows,
            }
        }));
    }
    super::buffered_join(futs, state.fanout_cap).await
}

/// Which memory says it replaces which (`kb-supersedes`), over the corpora in
/// hand.
pub(super) struct Replacements<'a> {
    /// Replaced id → the memories that name it, with their corpora.
    claims: HashMap<&'a str, Vec<(&'a str, &'a DocSummary)>>,
    /// Every (corpus, id) there is.
    known: HashSet<(&'a str, &'a str)>,
}

impl<'a> Replacements<'a> {
    pub(super) fn of(corpora: &'a [MemoryRows<'a>]) -> Self {
        let mut claims: HashMap<&str, Vec<(&str, &DocSummary)>> = HashMap::new();
        let mut known = HashSet::new();
        for c in corpora {
            let Ok(rows) = &c.rows else { continue };
            for row in rows.iter() {
                known.insert((c.kb, row.doc.id.as_str()));
                let old = row.doc.kb_supersedes.as_deref().unwrap_or("").trim();
                if !old.is_empty() {
                    claims.entry(old).or_default().push((c.kb, &row.doc));
                }
            }
        }
        Self { claims, known }
    }

    /// The memory that replaces `id` of `kb` directly. The claim is a bare id,
    /// and ids are not unique across corpora: it means the claimant's own
    /// corpus when that has the id, any other otherwise. Of several, one that
    /// was not forgotten, then one of the same corpus, then the oldest (the
    /// rule of `Storage::find_superseded_by`).
    fn successor(&self, kb: &str, id: &str) -> Option<(&'a str, &'a DocSummary)> {
        self.claims
            .get(id)?
            .iter()
            .copied()
            .filter(|&(by, d)| {
                (by, d.id.as_str()) != (kb, id) && (by == kb || !self.known.contains(&(by, id)))
            })
            .min_by_key(|&(by, d)| (is_forgotten(d), by != kb, d.created_unix, d.id.as_str(), by))
    }

    /// The end of the chain that starts at `id`: the last memory that was not
    /// forgotten, or the last one when all were. A ring ends where it closes.
    pub(super) fn newest(&self, kb: &'a str, id: &'a str) -> Option<(&'a str, &'a DocSummary)> {
        let mut seen = HashSet::from([(kb, id)]);
        let (mut at, mut last, mut standing) = ((kb, id), None, None);
        while let Some((by, d)) = self.successor(at.0, at.1) {
            at = (by, d.id.as_str());
            if !seen.insert(at) {
                break;
            }
            last = Some((by, d));
            if !is_forgotten(d) {
                standing = last;
            }
        }
        standing.or(last)
    }

    /// The end of that chain ([`Self::newest`]) as it goes on the wire.
    pub(super) fn replaced_by(
        &self,
        corpora: &[MemoryRows<'_>],
        kb: &'a str,
        id: &'a str,
    ) -> Option<ReplacedBy> {
        self.newest(kb, id).map(|(by, d)| ReplacedBy {
            kb: by.to_string(),
            id: d.id.clone(),
            title: d.title.clone(),
            source_relative: corpora
                .iter()
                .find(|c| c.kb == by)
                .map(|c| kb_core::paths::doc_rel_path(&d.path, c.source_path))
                .unwrap_or_else(|| d.path.clone()),
            forgotten: is_forgotten(d),
        })
    }
}

/// Names the successor on every memory that was replaced. A corpus whose rows
/// could not be read is named as `search.replaced`: its hits are there, but
/// what it replaces is not known. `last` moves the replaced ones behind the
/// others, which keep their order.
fn mark_replaced(
    hits: &mut [Hit],
    corpora: &[MemoryRows<'_>],
    last: bool,
    degraded: &mut Vec<DegradedLane>,
) {
    for c in corpora {
        if let Err(class) = &c.rows {
            degraded.push(crate::routes::context::degraded_of(
                c.kb,
                "search.replaced",
                *class,
            ));
        }
    }
    let replacements = Replacements::of(corpora);
    for hit in hits.iter_mut() {
        if hit.kind != Some(CorpusKind::Memory) {
            continue;
        }
        let Some(kb) = hit.kb.as_deref() else {
            continue;
        };
        let by = replacements.replaced_by(corpora, kb, &hit.id);
        hit.replaced_by = by;
    }
    if last {
        hits.sort_by_key(|h| h.replaced_by.is_some());
    }
}

/// Marks the memories the owner set aside: `wrong` always, `not_here` only for
/// the `project` the search names. `one` is the corpus of hits that name none. It
/// moves and removes nothing. Where what he said cannot be read, the corpus is
/// named as `search.verdicts`.
async fn mark_set_aside(
    state: &KbHandles,
    project: Option<&str>,
    one: Option<&KbName>,
    deadline: Option<Instant>,
    hits: &mut [Hit],
    degraded: &mut Vec<DegradedLane>,
) {
    let corpus_of = |hit: &Hit| match one {
        Some(kb) => Some(kb.to_string()),
        None => hit.kb.clone(),
    };
    let shown: HashSet<String> = hits.iter().filter_map(corpus_of).collect();
    let mut futs: Vec<super::CorpusFut<'_, (&str, Result<Verdicts, QueryErrorClass>)>> = Vec::new();
    for (name, ctx) in &state.kbs {
        if ctx.memory_scope.is_none() || !shown.contains(name.as_str()) {
            continue;
        }
        futs.push(Box::pin(async move {
            let read = ctx.storage.memory_verdicts_all();
            let said = match crate::routes::context::within_deadline(deadline, read).await {
                Ok(Ok(rows)) => Ok(Verdicts::of(rows)),
                Ok(Err(e)) => {
                    tracing::warn!(kb = %name, error = %e, "search: what is set aside could not be read");
                    Err(QueryErrorClass::Storage)
                }
                Err(()) => Err(QueryErrorClass::Timeout),
            };
            (name.as_str(), said)
        }));
    }
    let project = project.and_then(asking_name);
    let project = project.as_deref();
    for (kb, said) in super::buffered_join(futs, state.fanout_cap).await {
        let said = match said {
            Ok(said) => said,
            Err(class) => {
                degraded.push(crate::routes::context::degraded_of(
                    kb,
                    "search.verdicts",
                    class,
                ));
                continue;
            }
        };
        for hit in hits.iter_mut() {
            if corpus_of(hit).as_deref() == Some(kb) {
                hit.set_aside = said.sets_aside(&hit.id, project);
            }
        }
    }
}

/// `holds=` as the kinds it names, or the first word that names none.
fn parse_holds(s: Option<&str>) -> Result<Vec<CorpusKind>, String> {
    split_csv(s)
        .into_iter()
        .map(|word| match word.as_str() {
            "documents" => Ok(CorpusKind::Documents),
            "files" => Ok(CorpusKind::Files),
            "memory" => Ok(CorpusKind::Memory),
            "sessions" => Ok(CorpusKind::Sessions),
            _ => Err(word),
        })
        .collect()
}

/// SQ3 — federated search across every kb on the daemon (`scope=all`).
/// Mirrors the memory-recall fan-out: per-corpus over-fetch, embed once
/// per model via the shared cache, keyword fallback for embedder-less
/// corpora, then one order over all of them ([`one_list`], or under `[server]
/// search_ranking = "per-corpus"` a cross-kb Reciprocal Rank Fusion of the
/// corpora's own lists). Artifact ids are a
/// hash of the source-relative path (`ArtifactId::from_path`), NOT
/// globally unique — two kbs sharing a rel path (e.g. a shared root
/// `index.html` template) hash to the SAME id, so every cross-corpus
/// merge below (the order itself, and the rollup/`bm25_rank`/`vec_rank`
/// maps via `hit_key`) is keyed on `(kb, id)`, never `id`
/// alone — otherwise a later corpus's same-id hit silently overwrites an
/// earlier corpus's entry instead of surfacing as its own row.
/// `scope=one` never reaches here.
async fn federated_search(state: &Arc<KbHandles>, params: &Params, user: String) -> Response<Body> {
    let started = Instant::now();
    let holds = match parse_holds(params.holds.as_deref()) {
        Ok(kinds) => kinds,
        Err(word) => {
            return error_to_problem_json(&kb_core::Error::BadRequest(format!(
                "unsupported holds {word:?}; expected any of: documents, files, memory, sessions"
            )));
        }
    };
    // FILESIDX — the terminal files corpus is left out of a federated read
    // unless the request asks for it, by its name (`kb=`) or by its kind
    // (`holds=files`), or `[terminal.files] federated` is on. Read once,
    // clone, drop the guard before any fan-out await (#15).
    let (files_kb, ranking): (Option<String>, SearchRanking) = {
        let cfg = state.config.read().await;
        let excluded = if holds.contains(&CorpusKind::Files) {
            None
        } else {
            federation_excluded(&cfg, params.kb.as_deref()).map(str::to_owned)
        };
        (excluded, cfg.server.search_ranking)
    };
    let except = split_csv(params.except.as_deref());
    let deadline = crate::routes::context::deadline_at(params.deadline_ms);
    // Whose documents and memories: known before any corpus is asked. The rows
    // of the memories serve again at the end, to name what is replaced.
    let wants_memory = holds.is_empty() || holds.contains(&CorpusKind::Memory);
    let (project, memories) = match params.asked_project() {
        Some(asked) => {
            let memories = memory_rows(state, wants_memory, deadline).await;
            let of = OfProject::of(state, asked, &memories, deadline).await;
            (Some(of), Some(memories))
        }
        None => (None, None),
    };
    let project = project.as_ref();
    let unread_links = |to: &mut Vec<DegradedLane>| {
        to.extend(project.into_iter().flat_map(|of| of.degraded.clone()));
    };
    // Every corpus the request does not want, by its own words or by default.
    let asked = |name: &KbName, ctx: &KbContext| {
        project.is_none_or(|of| of.has(name.as_str()))
            && files_kb.as_deref() != Some(name.as_str())
            && !except.iter().any(|e| e == name.as_str())
            && (holds.is_empty() || holds.contains(&ctx.kind))
    };
    let limit = params.limit.unwrap_or(DEFAULT_LIMIT).min(SEARCH_MAX_LIMIT);
    // Track F — opt-in rich hit payload (the full search page); same flag
    // as the single-kb path so federated cards carry the same metadata.
    let rich = params.detail.as_deref() == Some("full");
    // Q-track — structured metadata filters, applied per corpus before the
    // cross-kb merge (each corpus has its own source root for folder
    // derivation). Single-kb-only facets (tags/folder/session) are reset by
    // the SPA on scope=all, but the backend still honours any that arrive.
    let filters = Filters::from_params(params);
    let has_filter = filters.any() || project.is_some();
    // KEPTREPL — who asks for memories by kind wants what holds now: forgotten
    // ones are gone (unless `status=` asks for them) and replaced ones name
    // their successor. Every other search still finds the tombstones, as
    // `Filters::keep` explains.
    let asks_memory = holds.contains(&CorpusKind::Memory);
    let leave_forgotten = asks_memory && filters.status.is_empty();
    // What is of another project than the one that was asked for is gone too.
    let gone = move |ctx: &KbContext, d: &DocSummary| {
        (leave_forgotten && ctx.kind == CorpusKind::Memory && is_forgotten(d))
            || project.is_some_and(|of| !of.keeps(ctx.kb_name.as_str(), &d.id))
    };
    // The rows of the memories, read above or read now beside the search.
    let memories = async {
        match memories {
            Some(_) if !asks_memory => Vec::new(),
            Some(memories) => memories,
            None => memory_rows(state, asks_memory, deadline).await,
        }
    };
    let mut narrowed = params.narrowed(project, {
        let kbs = state.kbs.iter().filter(|(name, ctx)| asked(name, ctx));
        kbs.map(|(name, _)| name.to_string()).collect()
    });
    let kinds: HashMap<&str, CorpusKind> = state
        .kbs
        .iter()
        .map(|(name, ctx)| (name.as_str(), ctx.kind))
        .collect();
    // Q-track — read-state facet + sort menu (whole-library, cross-corpus).
    let read_filter = parse_read(params.read.as_deref());
    let sort = SearchSort::parse(params.sort.as_deref());
    let desc = match params.dir.as_deref() {
        Some("asc") => false,
        Some("desc") => true,
        _ => sort.default_desc(),
    };
    let needs_rollup = rich
        || !read_filter.is_empty()
        || matches!(sort, SearchSort::Opened | SearchSort::Progress);
    // Q-track (board B1) — read-during window bounds (unix seconds). The
    // actual artifact-id SET is resolved per corpus below (each corpus's
    // `history` table is its own), but the [from, to] bounds are global.
    let read_window: Option<(i64, i64)> = match (params.read_from, params.read_to) {
        (None, None) => None,
        (from, to) => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            Some((from.unwrap_or(0), to.unwrap_or(now)))
        }
    };
    let deepen = has_filter
        || !read_filter.is_empty()
        || read_window.is_some()
        || sort != SearchSort::Relevance;
    // Over-fetch per corpus so a strong hit ranked low in a busy corpus
    // survives the global merge (mirrors recall's per_corpus); deepen it
    // when a filter/sort will thin or reorder each arm before the merge.
    let filtered = match narrowed {
        Some(_) => FILTERED_POOL,
        None => limit.saturating_mul(8).clamp(100, FILTERED_POOL),
    };
    let per_corpus = if deepen {
        filtered
    } else {
        limit.saturating_mul(4).clamp(20, 50)
    };

    // FF-B / DCB — arms are TAGGED (owning kb name) so the order is made
    // over (kb, id), never `id` alone (see the doc comment above).
    let mut arms: Vec<(String, Vec<kb_core::storage::lance::DocSummary>)> = Vec::new();
    let mut src_paths: std::collections::HashMap<String, std::path::PathBuf> =
        std::collections::HashMap::new();
    // Merged reading rollup across every corpus, keyed by `hit_key(kb,
    // id)` — NOT plain id (ids collide across corpora, see above) — so the
    // read facet, the opened/progress sorts, and rich-card decoration
    // never conflate two corpora's same-id docs.
    let mut rollup: std::collections::HashMap<String, kb_core::reading::ReadRollup> =
        std::collections::HashMap::new();
    let mut total_embed_ms: u64 = 0;
    let mut any_cache_hit = false;
    if deadline.is_some_and(|d| {
        d.saturating_duration_since(std::time::Instant::now())
            .is_zero()
    }) {
        let mut degraded: Vec<DegradedLane> = state
            .kbs
            .iter()
            .filter(|(name, ctx)| asked(name, ctx))
            .map(|(name, _)| {
                crate::routes::context::degraded_of(
                    name.as_str(),
                    "search",
                    crate::routes::context::QueryErrorClass::Timeout,
                )
            })
            .collect();
        unread_links(&mut degraded);
        return Json(SearchResponse {
            hits: Vec::new(),
            ms: started.elapsed().as_millis() as u64,
            embed_ms: 0,
            cache_hit: false,
            degraded,
            narrowed,
        })
        .into_response();
    }

    // A corpus none of whose rows can pass `filters` is left out before any
    // embed or fan-out. Not a failure, so no `degraded` entry.
    let corpora = state
        .corpora_holding(
            state
                .kbs
                .iter()
                .filter(|(name, ctx)| asked(name, ctx))
                .collect(),
            filters.row_filter(),
            deadline,
        )
        .await;

    // Q-track — federated BROWSE (empty query): list+filter+sort across every
    // corpus, merged by the chosen sort (no relevance signal). Mirrors the
    // single-kb browse path; `list` ids are unique per kb so a corpus without
    // the list resolves to an empty set and drops out.
    if params.q.trim().is_empty() {
        // FF-B — fan the per-corpus list+filter out concurrently (bounded,
        // submission-ordered), then fold in BTreeMap order so the merge
        // order stays byte-identical to the serial path (invariant #28).
        // Each corpus future is a pure read (invariant 15).
        struct BrowseArm {
            source_path: std::path::PathBuf,
            rollup: Option<std::collections::HashMap<String, kb_core::reading::ReadRollup>>,
            /// The corpus's shared gallery rows, and which of them passed.
            rows: Arc<Vec<kb_core::docs_query::DocRow>>,
            kept: Vec<usize>,
            degraded: Option<crate::routes::context::DegradedLane>,
        }
        let filters = &filters;
        let mut futs: Vec<ArmFut<'_, BrowseArm>> = Vec::new();
        for &(name, ctx, _) in &corpora {
            let user = user.clone();
            futs.push(Box::pin(async move {
                let work = async move {
                let rollup = if needs_rollup {
                    ctx.storage.reading_rollup(user).await.ok()
                } else {
                    None
                };
                let list_ids: Option<std::collections::HashSet<String>> = match params
                    .list
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    Some(lid) => ctx
                        .storage
                        .list_entries_for_list(lid.to_string())
                        .await
                        .ok()
                        .map(|es| es.into_iter().map(|e| e.artifact_id).collect()),
                    None => None,
                };
                // Q-track (board B1) — this corpus's own read-during-window
                // id set (per-corpus `history` table; see the single-kb path).
                let read_window_ids: Option<std::collections::HashSet<String>> =
                    if let Some((from, to)) = read_window {
                        Some(
                            ctx.storage
                                .history_opens_in_window(from, to, READ_WINDOW_LIMIT)
                                .await
                                .unwrap_or_default()
                                .into_iter()
                                .filter_map(|r| r.artifact_id)
                                .collect(),
                        )
                    } else {
                        None
                    };
                let listed = crate::routes::docs::gallery_snapshot(ctx).await;
                let (rows, kept, list_degraded) = match listed {
                    Ok((rows, _edge_counts)) => {
                        let mut kept = Vec::new();
                        for (i, row) in rows.iter().enumerate() {
                            let r = &row.doc;
                            if !filters.keep(r, &ctx.source_path) || gone(ctx, r) {
                                continue;
                            }
                            if list_ids.as_ref().is_some_and(|s| !s.contains(&r.id)) {
                                continue;
                            }
                            if read_window_ids.as_ref().is_some_and(|s| !s.contains(&r.id)) {
                                continue;
                            }
                            kept.push(i);
                        }
                        (rows, kept, None)
                    }
                    Err(e) => {
                        tracing::warn!(kb = %name, error = %e, "federated search: list_docs failed; skipping corpus");
                        (
                            Arc::default(),
                            Vec::new(),
                            Some(crate::routes::context::degraded_of(
                                name.as_str(),
                                "search",
                                crate::routes::context::classify_query_error(&e.to_string()),
                            )),
                        )
                    }
                };
                (
                    name,
                    BrowseArm {
                        source_path: ctx.source_path.clone(),
                        rollup,
                        rows,
                        kept,
                        degraded: list_degraded,
                    },
                )
                };
                match crate::routes::context::within_deadline(deadline, work).await {
                    Ok(v) => v,
                    Err(()) => (
                        name,
                        BrowseArm {
                            source_path: ctx.source_path.clone(),
                            rollup: None,
                            rows: Arc::default(),
                            kept: Vec::new(),
                            degraded: Some(crate::routes::context::degraded_of(
                                name.as_str(),
                                "search",
                                crate::routes::context::QueryErrorClass::Timeout,
                            )),
                        },
                    ),
                }
            }));
        }
        // PF-R1 — the operator-configurable `[server] fanout_cap` (default
        // 8, byte-identical to the old hardcoded `super::FANOUT_CAP`).
        let (mut arms, memories) =
            tokio::join!(super::buffered_join(futs, state.fanout_cap), memories);
        let mut degraded = Vec::new();
        unread_links(&mut degraded);
        for (name, arm) in &mut arms {
            let kb = name.as_str();
            if let Some(d) = arm.degraded.take() {
                degraded.push(d);
            }
            src_paths.insert(kb.to_string(), std::mem::take(&mut arm.source_path));
            if let Some(r) = arm.rollup.take() {
                rollup.extend(r.into_iter().map(|(id, rr)| (hit_key(kb, &id), rr)));
            }
        }
        // Each row is paired with its OWNING kb right here, at fold time —
        // no separate `id_to_kb` lookup map (and no first-wins collision
        // when two corpora share an id) is needed downstream. The rows stay
        // borrowed from the shared memos.
        let mut merged: Vec<(&str, &kb_core::storage::lance::DocSummary)> = Vec::new();
        for (name, arm) in &arms {
            for &i in &arm.kept {
                merged.push((name.as_str(), &arm.rows[i].doc));
            }
        }
        if !read_filter.is_empty() {
            merged.retain(|(kb, r)| {
                let st = rollup
                    .get(&hit_key(kb, &r.id))
                    .map(|x| x.state)
                    .unwrap_or(kb_core::lists::ReadState::Unread);
                read_filter.contains(&st)
            });
        }
        let (bsort, bdesc) = if sort == SearchSort::Relevance {
            (SearchSort::Modified, true)
        } else {
            (sort, desc)
        };
        merged.sort_by(|(ak, a), (bk, b)| {
            cmp_search(
                a,
                &hit_key(ak, &a.id),
                b,
                &hit_key(bk, &b.id),
                bsort,
                bdesc,
                &rollup,
            )
        });
        merged.truncate(limit as usize);
        let mut hits: Vec<Hit> = merged
            .into_iter()
            .map(|(kb, r)| {
                let source_relative = src_paths
                    .get(kb)
                    .map(|sp| kb_core::paths::doc_rel_path(&r.path, sp))
                    .unwrap_or_else(|| r.path.clone());
                let key = hit_key(kb, &r.id);
                let mut hit = Hit {
                    id: r.id.clone(),
                    title: r.title.clone(),
                    source_relative,
                    path: r.path.clone(),
                    kb_category: r.kb_category.clone(),
                    kb_status: r.kb_status.clone(),
                    kb_severity: r.kb_severity.clone(),
                    score: None,
                    kb: Some(kb.to_string()),
                    kind: kinds.get(kb).copied(),
                    ..Default::default()
                };
                apply_rich(&mut hit, r, rich);
                apply_read(&mut hit, &key, &rollup, rich);
                hit
            })
            .collect();
        let last = sort == SearchSort::Relevance;
        mark_replaced(&mut hits, &memories, last, &mut degraded);
        let asked = params.asked_project();
        mark_set_aside(state, asked, None, deadline, &mut hits, &mut degraded).await;
        let ms = started.elapsed().as_millis() as u64;
        return Json(SearchResponse {
            hits,
            ms,
            embed_ms: 0,
            cache_hit: false,
            degraded,
            narrowed,
        })
        .into_response();
    }

    // FF-B — embed each distinct (model, query) ONCE up front (mirrors recall's
    // vec_by_model). Done before the fan-out so N corpora don't race N misses
    // through the shared QueryEmbedCache std-Mutex LRU. A federated request must
    // never 400 because one corpus lacks a model — corpora without an embedder
    // fall back to keyword inside the fan-out below.
    let wants_vector = matches!(params.mode.as_str(), "hybrid" | "semantic");
    let mut vec_by_model: std::collections::HashMap<String, Vec<f32>> =
        std::collections::HashMap::new();
    // A3-5 — a requested vector embed that FAILED (or was too slow)
    // for a model. Each corpus on that model falls back to BM25 below and
    // names the fallback in `degraded[]` instead of returning a silently
    // shorter, still-"hybrid" 200.
    let mut embed_failures: std::collections::HashMap<
        String,
        crate::routes::context::QueryErrorClass,
    > = std::collections::HashMap::new();
    let embed_misses = crate::routes::context::EmbedMisses::default();
    if wants_vector {
        for (_, ctx, _) in &corpora {
            if let Some(emb) = &ctx.embedder {
                // Cached beside the mutex; do not lock just to read the name.
                // A cold slot's guard drops inside the helper, before the await.
                let model_name = crate::embed_cache::embedder_model_name(emb);
                let model = model_name.to_string();
                if embed_failures.contains_key(&model) {
                    continue;
                }
                if let std::collections::hash_map::Entry::Vacant(slot) =
                    vec_by_model.entry(model.clone())
                {
                    // The embed gets a share of the request's `deadline_ms`
                    // (the IPC timeout alone is 60 s), so the keyword arms
                    // below still have time to answer.
                    match crate::routes::context::embed_within_share(
                        deadline,
                        &embed_misses,
                        model_name,
                        crate::embed_cache::embed_query(&state.embed_cache, emb, &params.q),
                    )
                    .await
                    {
                        Ok(Ok(out)) => {
                            total_embed_ms += out.embed_ms;
                            any_cache_hit |= out.cache_hit;
                            slot.insert(out.vec);
                        }
                        Ok(Err(e)) => {
                            tracing::warn!(model = %model, error = %e, "federated search: query embed failed; vector arms fall back to keyword");
                            embed_failures
                                .insert(model, crate::routes::context::QueryErrorClass::Embed);
                        }
                        Err(()) => {
                            tracing::warn!(model = %model, "federated search: query embed missed its share of deadline_ms; vector arms fall back to keyword");
                            embed_failures
                                .insert(model, crate::routes::context::QueryErrorClass::Timeout);
                        }
                    }
                }
            }
        }
    }

    // FF-B — fan out the per-corpus search arms (bounded, submission-ordered),
    // then fold in BTreeMap order: src_paths/rollup always, the arm pushed
    // (tagged with its kb name) only on success (skip-on-error preserved). No
    // std::sync::Mutex guard is held across an await (invariant 15): the
    // model name comes from the cache beside the embedder mutex, so this
    // fan-out never locks it.
    struct HybridArm {
        source_path: std::path::PathBuf,
        rollup: Option<std::collections::HashMap<String, kb_core::reading::ReadRollup>>,
        hits: Option<ArmHits>,
        /// ONERANK — how many documents this corpus has; 0 with `per-corpus`.
        docs: u64,
        /// Q-track (board B1) — this corpus's own per-arm ranks, captured
        /// before fusion (empty when the mode never ran that arm here).
        bm25_rank: std::collections::HashMap<String, u32>,
        vec_rank: std::collections::HashMap<String, u32>,
        degraded: Option<crate::routes::context::DegradedLane>,
        /// RANK1 — the embedding model whose vector arm actually ran for this
        /// corpus (None = keyword-only: no embedder, failed embed, or a skipped
        /// corpus). Feeds the score-kind comparability check at the fuse.
        vector_model: Option<String>,
    }
    let filters = &filters;
    let vec_by_model = &vec_by_model;
    let embed_failures = &embed_failures;
    let is_narrowed = narrowed.is_some();
    let mut futs: Vec<ArmFut<'_, HybridArm>> = Vec::new();
    for &(name, ctx, row_filter) in &corpora {
        let user = user.clone();
        // Leaving out the forgotten is a filter like any other: the best rows
        // may all be forgotten, so this corpus is read as deep as for one.
        let per_corpus = if leave_forgotten && ctx.kind == CorpusKind::Memory {
            filtered
        } else {
            per_corpus
        };
        futs.push(Box::pin(async move {
            let work = async move {
            // Fan-out: ensure Err skips this corpus (invariant #28 — one
            // corpus never 500s the fleet) rather than swallowing into a
            // less-specific query failure. Single-kb path surfaces via
            // error_to_problem_json above.
            if let Err(e) = ctx.storage.ensure_fts_index().await {
                tracing::warn!(kb = %name, error = %e, "federated search: ensure_fts_index failed; skipping corpus");
                return (
                    name,
                    HybridArm {
                        source_path: ctx.source_path.clone(),
                        rollup: None,
                        hits: None,
                        docs: 0,
                        bm25_rank: std::collections::HashMap::new(),
                        vec_rank: std::collections::HashMap::new(),
                        vector_model: None,
                        degraded: Some(crate::routes::context::degraded_of(
                            name.as_str(),
                            "search",
                            crate::routes::context::classify_query_error(&e.to_string()),
                        )),
                    },
                );
            }
            let mut embed_miss: Option<crate::routes::context::QueryErrorClass> = None;
            let mut arm_model: Option<String> = None;
            let query_vec: Option<Vec<f32>> = if wants_vector {
                if let Some(emb) = &ctx.embedder {
                    // SQ5 — ensure the index the vector arm queries.
                    let ensure_vec = if ctx.chunked {
                        ctx.storage.ensure_chunk_vector_index().await
                    } else {
                        ctx.storage.ensure_vector_index().await
                    };
                    if let Err(e) = ensure_vec {
                        tracing::warn!(kb = %name, error = %e, "federated search: ensure_vector_index failed; skipping corpus");
                        return (
                            name,
                            HybridArm {
                                source_path: ctx.source_path.clone(),
                                rollup: None,
                                hits: None,
                                docs: 0,
                                bm25_rank: std::collections::HashMap::new(),
                                vec_rank: std::collections::HashMap::new(),
                                vector_model: None,
                                degraded: Some(crate::routes::context::degraded_of(
                                    name.as_str(),
                                    "search",
                                    crate::routes::context::classify_query_error(&e.to_string()),
                                )),
                            },
                        );
                    }
                    let model = crate::embed_cache::embedder_model_name(emb).to_string();
                    let re_embedding = ctx.re_embedding().await;
                    let v = vec_by_model
                        .get(&model)
                        .filter(|_| !re_embedding)
                        .cloned();
                    arm_model = Some(model.clone());
                    if re_embedding {
                        embed_miss = Some(crate::routes::context::QueryErrorClass::Reembed);
                    } else if v.is_none() {
                        embed_miss = Some(
                            embed_failures
                                .get(&model)
                                .copied()
                                .unwrap_or(crate::routes::context::QueryErrorClass::Embed),
                        );
                    }
                    v
                } else {
                    None
                }
            } else {
                None
            };

            // Q-track (board B1) — this corpus's own per-arm ranks, captured
            // before fusion (mirrors the single-kb path).
            let mut bm25_rank: std::collections::HashMap<String, u32> =
                std::collections::HashMap::new();
            let mut vec_rank: std::collections::HashMap<String, u32> =
                std::collections::HashMap::new();
            let vector_ran = query_vec.is_some();
            // A corpus that has no vectors yet says so by finding nothing: the
            // search by meaning always finds the nearest ones.
            let space_of = |meaning: &[DocSummary]| {
                let model = arm_model.as_ref().filter(|_| !meaning.is_empty())?;
                Some((model.clone(), ctx.chunked))
            };
            let result = match (params.mode.as_str(), query_vec) {
                ("semantic", Some(v)) => {
                    let r = if ctx.chunked {
                        ctx.storage
                            .chunk_vector_query(
                                v,
                                per_corpus.saturating_mul(CHUNK_OVERFETCH),
                                per_corpus,
                            )
                            .await
                    } else {
                        ctx.storage.vector_query_in(v, per_corpus, row_filter).await
                    };
                    if let Ok(h) = &r {
                        vec_rank = rank_map(h);
                    }
                    r.map(|meaning| match ranking {
                        SearchRanking::OneList => ArmHits::Lanes {
                            space: space_of(&meaning),
                            meaning,
                            words: Vec::new(),
                            bonus: HashMap::new(),
                        },
                        SearchRanking::PerCorpus => ArmHits::Ordered(meaning),
                    })
                }
                ("hybrid", Some(v)) => {
                    let vr = if ctx.chunked {
                        ctx.storage
                            .chunk_vector_query(
                                v,
                                per_corpus.saturating_mul(CHUNK_OVERFETCH),
                                per_corpus,
                            )
                            .await
                    } else {
                        ctx.storage.vector_query_in(v, per_corpus, row_filter).await
                    };
                    let br = ctx
                        .storage
                        .bm25_query_in(
                            params.q.clone(),
                            per_corpus,
                            ctx.typo_tolerance,
                            row_filter,
                        )
                        .await;
                    match (vr, br) {
                        (Ok(vh), Ok(bh)) if ranking == SearchRanking::OneList => {
                            vec_rank = rank_map(&vh);
                            bm25_rank = rank_map(&bh);
                            Ok(ArmHits::Lanes {
                                space: space_of(&vh),
                                bonus: graph_bonus(ctx, &vh, &bh).await,
                                meaning: vh,
                                words: bh,
                            })
                        }
                        (Ok(vh), Ok(bh)) => {
                            vec_rank = rank_map(&vh);
                            bm25_rank = rank_map(&bh);
                            let mut f = kb_core::fusion::rrf_fuse(
                                vec![vh, bh],
                                kb_core::fusion::RRF_K,
                                fuse_arm_to(per_corpus, is_narrowed),
                            );
                            kb_core::fusion::apply_title_boost(
                                &mut f,
                                &params.q,
                                kb_core::fusion::TITLE_BOOST,
                            );
                            // GS-track — per-corpus graph boost, mirroring
                            // the single-kb site (each corpus boosts against
                            // its own in-degree map before the cross-kb RRF).
                            if let Some(w) = ctx.graph_boost {
                                let degrees = ctx.storage.edge_counts().await.unwrap_or_default();
                                kb_core::fusion::apply_graph_boost(&mut f, &degrees, w);
                            }
                            Ok(ArmHits::Ordered(f))
                        }
                        (Err(e), _) | (_, Err(e)) => Err(e),
                    }
                }
                // keyword, or vector wanted but this corpus has no embedder.
                _ => {
                    let r = ctx
                        .storage
                        .bm25_query_in(
                            params.q.clone(),
                            per_corpus,
                            ctx.typo_tolerance,
                            row_filter,
                        )
                        .await;
                    if let Ok(h) = &r {
                        bm25_rank = rank_map(h);
                    }
                    r.map(|words| ArmHits::by_words(ranking, words))
                }
            };

            // Read from memory while the corpus does not change.
            let result = match result {
                Ok(hits) if ranking == SearchRanking::OneList => {
                    ctx.storage.count_rows().await.map(|docs| (hits, docs))
                }
                other => other.map(|hits| (hits, 0)),
            };
            let (mut hits, docs) = match result {
                Ok(h) => h,
                // A corpus that errors is skipped, not fatal to the fan-out.
                Err(e) => {
                    tracing::warn!(kb = %name, error = %e, "federated search: query failed; skipping corpus");
                    return (
                        name,
                        HybridArm {
                            source_path: ctx.source_path.clone(),
                            // No hits from this corpus → none of its ids can be
                            // looked up in the merged rollup, so skip the scan.
                            rollup: None,
                            hits: None,
                            docs: 0,
                            bm25_rank: std::collections::HashMap::new(),
                            vec_rank: std::collections::HashMap::new(),
                            vector_model: None,
                            degraded: Some(crate::routes::context::degraded_of(
                                name.as_str(),
                                "search",
                                crate::routes::context::classify_query_error(&e.to_string()),
                            )),
                        },
                    );
                }
            };
            // R0 — `keep` ALWAYS runs here (the single-kb path already does):
            // its session-transcript exclusion is unconditional — a
            // memory-session row is never a document-search result unless the
            // caller opts in via ?category=memory-session. `row_filter` has
            // already left the other kind out of a mixed corpus's pool, except
            // from the passage arm, whose table knows no category. The pool was only
            // DEEPENED when has_filter/list/read/sort is set; `keep` itself is
            // O(1) per row when no explicit metadata filter is present, so
            // running it unconditionally costs nothing on the common path.
            hits.retain(|r| filters.keep(r, &ctx.source_path) && !gone(ctx, r));
            // Per-corpus reading-list membership filter (list ids unique per kb).
            if let Some(lid) = params
                .list
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let ids: std::collections::HashSet<String> = ctx
                    .storage
                    .list_entries_for_list(lid.to_string())
                    .await
                    .map(|es| es.into_iter().map(|e| e.artifact_id).collect())
                    .unwrap_or_default();
                hits.retain(|r| ids.contains(&r.id));
            }
            // Q-track (board B1) — read-during window, this corpus's own
            // `history` table (mirrors the browse arm above).
            if let Some((from, to)) = read_window {
                let ids: std::collections::HashSet<String> = ctx
                    .storage
                    .history_opens_in_window(from, to, READ_WINDOW_LIMIT)
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|r| r.artifact_id)
                    .collect();
                hits.retain(|r| ids.contains(&r.id));
            }
            // Read-state rollup scoped to THIS corpus's surviving hit ids — the
            // merged rollup is only ever looked up by a fused hit id (all of
            // which came from some arm's hits), so scoping per arm keeps each
            // window scan proportional to the page, not the whole history table.
            let rollup = if needs_rollup {
                let ids = hits.ids();
                ctx.storage.reading_rollup_for_ids(ids, user).await.ok()
            } else {
                None
            };
            (
                name,
                HybridArm {
                    source_path: ctx.source_path.clone(),
                    rollup,
                    hits: Some(hits),
                    docs,
                    bm25_rank,
                    vec_rank,
                    vector_model: if vector_ran { arm_model } else { None },
                    // A3-5 — the hits are real (keyword fallback) but the
                    // requested vector lane did not run for this corpus.
                    degraded: embed_miss.map(|class| {
                        crate::routes::context::degraded_of(name.as_str(), "search.vector", class)
                    }),
                },
            )
            };
            match crate::routes::context::within_deadline(deadline, work).await {
                Ok(v) => v,
                Err(()) => (
                    name,
                    HybridArm {
                        source_path: ctx.source_path.clone(),
                        rollup: None,
                        hits: None,
                        docs: 0,
                        bm25_rank: std::collections::HashMap::new(),
                        vec_rank: std::collections::HashMap::new(),
                        vector_model: None,
                        degraded: Some(crate::routes::context::degraded_of(
                            name.as_str(),
                            "search",
                            crate::routes::context::QueryErrorClass::Timeout,
                        )),
                    },
                ),
            }
        }));
    }
    // Q-track (board B1) — global per-arm rank maps, merged across corpora.
    // Keyed on `hit_key(kb, id)` — a flat `.extend()` on plain id would
    // collide when two corpora's arms both rank a same-id hit.
    let mut bm25_rank_by_id: std::collections::HashMap<String, u32> =
        std::collections::HashMap::new();
    let mut vec_rank_by_id: std::collections::HashMap<String, u32> =
        std::collections::HashMap::new();
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let (arms_out, memories) = tokio::join!(super::buffered_join(futs, state.fanout_cap), memories);
    let mut degraded = Vec::new();
    unread_links(&mut degraded);
    // RANK1 — which arms contributed hits, and which of those ran a vector lane.
    let mut contributing = 0usize;
    let mut vector_arms = 0usize;
    let mut vector_models: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut lanes: Vec<CorpusLanes<String>> = Vec::new();
    for (name, arm) in arms_out {
        let kb = name.to_string();
        if let Some(d) = arm.degraded {
            degraded.push(d);
        }
        if let Some(narrowed) = &mut narrowed {
            let words = match params.mode.as_str() {
                "semantic" if arm.bm25_rank.is_empty() => arm.vec_rank.len(),
                _ => arm.bm25_rank.len(),
            };
            let all = project.is_none_or(|of| of.has_all(&kb));
            narrowed.cut |= words >= filtered as usize && (params.has_period() || !all);
        }
        src_paths.insert(kb.clone(), arm.source_path);
        if let Some(r) = arm.rollup {
            rollup.extend(r.into_iter().map(|(id, rr)| (hit_key(&kb, &id), rr)));
        }
        if ranking == SearchRanking::PerCorpus {
            bm25_rank_by_id.extend(
                arm.bm25_rank
                    .into_iter()
                    .map(|(id, r)| (hit_key(&kb, &id), r)),
            );
            vec_rank_by_id.extend(
                arm.vec_rank
                    .into_iter()
                    .map(|(id, r)| (hit_key(&kb, &id), r)),
            );
        }
        // RANK3 — an arm with no hits has no score kind: it must not count as
        // contributing (an empty corpus or a sessions corpus whose transcripts
        // R0 excluded used to zero the weight for the whole fleet).
        match arm.hits {
            Some(ArmHits::Lanes {
                meaning,
                words,
                space,
                bonus,
            }) => lanes.push(CorpusLanes {
                kb,
                meaning,
                words,
                docs: arm.docs,
                space,
                bonus,
            }),
            Some(ArmHits::Ordered(hits)) => {
                if !hits.is_empty() {
                    contributing += 1;
                    if let Some(m) = arm.vector_model {
                        vector_arms += 1;
                        vector_models.insert(m);
                    }
                }
                arms.push((kb, hits));
            }
            None => {}
        }
    }

    // `search_ranking = "per-corpus"`: each corpus is a TAGGED arm contributing 1/(K+rank) —
    // `rrf_fuse_keyed` dedups on (kb, id), so two corpora's same-id hits
    // never merge into one row (DCB / ARTIFACT HOST GRAMMAR v2: ids are
    // NOT globally unique). Fuse to a deeper pool when a read facet /
    // non-relevance sort will thin or reorder the merged list before
    // truncation to `limit`.
    let fuse_to = if deepen {
        (limit).max(FILTERED_POOL) as usize
    } else {
        limit as usize
    };
    // RANK1/RANK3 — score-weighted only when the CONTRIBUTING arms' scores are
    // one kind (see `fed_scores_comparable`). Contributing = returned at least
    // one hit, so skipped, errored, empty and R0-emptied corpora never disable
    // weighting. `hybrid` scores are rank-derived, so mixed embedding models
    // are fine there; a corpus that fell back to keyword (no embedder,
    // failed/late embed) or `semantic` across several models is rank-only
    // (weight 0). Conservative: SQ5-chunked vs unchunked corpora are not
    // distinguished.
    let rel_ok = fed_scores_comparable(
        params.mode.as_str(),
        contributing,
        vector_arms,
        vector_models.len(),
    );
    let mut fused: Vec<(String, DocSummary)> = match ranking {
        // ONERANK: every hit of every corpus in one order. The places it was
        // made of are what the hit says of itself.
        SearchRanking::OneList => {
            let (weights, title_of) = match params.mode.as_str() {
                "semantic" => (LaneWeights::MEANING_ONLY, None),
                "keyword" => (LaneWeights::WORDS_ONLY, None),
                _ => (LaneWeights::for_search(&params.q), Some(params.q.as_str())),
            };
            one_list(lanes, weights, title_of)
                .into_iter()
                .take(fuse_arm_to(fuse_to as u32, narrowed.is_some()))
                .map(|l| {
                    let key = hit_key(&l.kb, &l.doc.id);
                    if let Some(rank) = l.words_rank {
                        bm25_rank_by_id.insert(key.clone(), rank);
                    }
                    if let Some(rank) = l.meaning_rank {
                        vec_rank_by_id.insert(key, rank);
                    }
                    (l.kb, l.doc)
                })
                .collect()
        }
        SearchRanking::PerCorpus => kb_core::fusion::rrf_fuse_keyed_scored(
            arms,
            kb_core::fusion::RRF_K,
            fuse_to,
            if rel_ok {
                kb_core::fusion::FED_SCORE_WEIGHT
            } else {
                0.0
            },
        ),
    };
    // Q-track — whole-library read-state facet + sort over the merged list.
    if !read_filter.is_empty() {
        fused.retain(|(kb, r)| {
            let st = rollup
                .get(&hit_key(kb, &r.id))
                .map(|x| x.state)
                .unwrap_or(kb_core::lists::ReadState::Unread);
            read_filter.contains(&st)
        });
    }
    if sort != SearchSort::Relevance {
        fused.sort_by(|(ak, a), (bk, b)| {
            cmp_search(
                a,
                &hit_key(ak, &a.id),
                b,
                &hit_key(bk, &b.id),
                sort,
                desc,
                &rollup,
            )
        });
    }
    fused.truncate(limit as usize);

    let mut hits: Vec<Hit> = fused
        .into_iter()
        .map(|(kb, r)| {
            let source_relative = src_paths
                .get(&kb)
                .map(|sp| kb_core::paths::doc_rel_path(&r.path, sp))
                .unwrap_or_else(|| r.path.clone());
            let key = hit_key(&kb, &r.id);
            let mut hit = Hit {
                id: r.id.clone(),
                title: r.title.clone(),
                source_relative,
                path: r.path.clone(),
                kb_category: r.kb_category.clone(),
                kb_status: r.kb_status.clone(),
                kb_severity: r.kb_severity.clone(),
                score: r.score,
                bm25_rank: bm25_rank_by_id.get(&key).copied(),
                vec_rank: vec_rank_by_id.get(&key).copied(),
                kind: kinds.get(kb.as_str()).copied(),
                kb: Some(kb),
                ..Default::default()
            };
            apply_rich(&mut hit, &r, rich);
            apply_read(&mut hit, &key, &rollup, rich);
            hit
        })
        .collect();
    // PLACE — after the merge and the cut, so only the documents of this page
    // are looked at. It reads the hits and changes neither them nor their order.
    degraded.extend(mark_places(state, &params.q, None, deadline, &mut hits).await);
    // After the page is cut: a replaced memory that belongs on it stays on it,
    // at its end. An order the person chose is kept.
    let last = sort == SearchSort::Relevance;
    mark_replaced(&mut hits, &memories, last, &mut degraded);
    let asked = params.asked_project();
    mark_set_aside(state, asked, None, deadline, &mut hits, &mut degraded).await;

    let ms = started.elapsed().as_millis() as u64;
    Json(SearchResponse {
        hits,
        ms,
        embed_ms: total_embed_ms,
        cache_hit: any_cache_hit,
        degraded,
        narrowed,
    })
    .into_response()
}

/// SQ4 — reorder the top [`RERANK_CANDIDATES`] of `hits` in place using a
/// cross-encoder reranker, writing the rerank score onto each moved hit.
/// Runs the model in `spawn_blocking` (ONNX off the async threads) and
/// degrades to the input order on any error, so an unhealthy reranker
/// never breaks search. Document text is `title + body excerpt`.
async fn rerank_hits(
    reranker: &Arc<std::sync::Mutex<kb_core::embed_ipc::RerankerClient>>,
    query: &str,
    hits: &mut Vec<kb_core::storage::lance::DocSummary>,
) {
    let n = hits.len().min(RERANK_CANDIDATES);
    if n == 0 {
        return;
    }
    let texts: Vec<String> = hits[..n]
        .iter()
        .map(|h| match &h.summary {
            Some(s) if !s.is_empty() => format!("{}\n{}", h.title, s),
            _ => h.title.clone(),
        })
        .collect();
    let q = query.to_string();
    let reranker = reranker.clone();
    let ranked = tokio::task::spawn_blocking(move || {
        // Recover a poisoned lock rather than cascading panics: one prior
        // rerank panic must not permanently break this kb's search (we'd
        // still degrade to fusion order, but every later request would
        // log a panic). ONNX rerank holds no cross-call invariant.
        let mut g = reranker.lock().unwrap_or_else(|e| e.into_inner());
        g.rerank(&q, &texts, n)
    })
    .await;
    let order = match ranked {
        Ok(Ok(o)) if !o.is_empty() => o,
        _ => return, // degrade: keep the fusion order on any error
    };
    let mut reordered: Vec<kb_core::storage::lance::DocSummary> = Vec::with_capacity(hits.len());
    let mut used = vec![false; n];
    for (idx, score) in &order {
        if *idx < n && !used[*idx] {
            let mut d = hits[*idx].clone();
            d.score = Some(*score);
            reordered.push(d);
            used[*idx] = true;
        }
    }
    // Any top-N hit the reranker omitted keeps its place after the ranked set.
    for (i, u) in used.iter().enumerate() {
        if !*u {
            reordered.push(hits[i].clone());
        }
    }
    // The tail beyond the reranked window is untouched.
    reordered.extend_from_slice(&hits[n..]);
    *hits = reordered;
}

/// `GET /api/kb/{kb}/queries?limit=N` — v0.6 R1. Newest-first list of
/// recent search queries from the per-kb queries ring.
///
/// GC-B3 — `?zero_hit=true[&min_count=N]` switches the response to the
/// corpus-gap signal instead: every zero-hit query in the ring, grouped
/// by [`kb_core::history::normalize_query`], with occurrence counts
/// (`kb_core::history::ZeroHitGroup`). `limit` still applies, now as a
/// cap on the number of GROUPS returned (top-N by count) rather than
/// raw rows — the ring only holds `DEFAULT_CAPACITY` entries, so a
/// group count can never legitimately exceed it.
const QUERIES_DEFAULT_LIMIT: usize = 50;
const QUERIES_MAX_LIMIT: usize = kb_core::history::DEFAULT_CAPACITY;

#[derive(Debug, Deserialize)]
pub struct QueriesQuery {
    pub limit: Option<usize>,
    #[serde(default)]
    pub zero_hit: bool,
    pub min_count: Option<u64>,
}

pub async fn queries_list(
    State(state): State<Arc<KbHandles>>,
    Path(kb): Path<String>,
    Query(q): Query<QueriesQuery>,
) -> Response<Body> {
    let (_kb_name, ctx) = match crate::routes::resolve_kb(&state, &kb) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let n = q
        .limit
        .unwrap_or(QUERIES_DEFAULT_LIMIT)
        .clamp(1, QUERIES_MAX_LIMIT);
    if q.zero_hit {
        let entries = ctx.queries.snapshot_all();
        let groups = kb_core::history::zero_hit_groups(&entries, q.min_count.unwrap_or(1));
        return Json(groups.into_iter().take(n).collect::<Vec<_>>()).into_response();
    }
    Json(ctx.queries.snapshot(n)).into_response()
}

/// `GET /api/queries/zero-hit?min_count=N&limit=M` — GC-B3, cross-kb
/// fan-out (invariant #28): every kb's zero-hit query groups, submission
/// order preserved (`state.kbs` is a `BTreeMap`), `buffered_join` bounds
/// concurrency, and a per-corpus panic/error never 500s the fleet view
/// (the future has no fallible step here, but the shape stays consistent
/// with every other scope=all handler).
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct KbZeroHit {
    pub kb: String,
    pub groups: Vec<kb_core::history::ZeroHitGroup>,
}

pub async fn queries_zero_hit_all(
    State(state): State<Arc<KbHandles>>,
    Query(q): Query<QueriesQuery>,
) -> Response<Body> {
    let n = q
        .limit
        .unwrap_or(QUERIES_DEFAULT_LIMIT)
        .clamp(1, QUERIES_MAX_LIMIT);
    let min_count = q.min_count.unwrap_or(1);

    let mut futs: Vec<super::CorpusFut<'_, KbZeroHit>> = Vec::new();
    for (name, ctx) in &state.kbs {
        futs.push(Box::pin(async move {
            let entries = ctx.queries.snapshot_all();
            let groups = kb_core::history::zero_hit_groups(&entries, min_count);
            KbZeroHit {
                kb: name.to_string(),
                groups: groups.into_iter().take(n).collect(),
            }
        }));
    }
    // PF-R1 — the operator-configurable `[server] fanout_cap` (default 8,
    // byte-identical to the old hardcoded `super::FANOUT_CAP`).
    let kbs = super::buffered_join(futs, state.fanout_cap).await;
    Json(kbs).into_response()
}

#[cfg(test)]
mod tests {
    #[test]
    fn federation_excluded_guard_matrix() {
        use kb_core::config::{KbConfig, TerminalFilesSection, TerminalSection};
        let mk = |kb: Option<&str>, federated: bool| KbConfig {
            terminal: TerminalSection {
                files: Some(TerminalFilesSection {
                    kb: kb.map(str::to_string),
                    federated,
                    ..Default::default()
                }),
                ..Default::default()
            },
            ..Default::default()
        };
        // No files corpus configured: nothing excluded.
        assert_eq!(federation_excluded(&KbConfig::default(), None), None);
        assert_eq!(federation_excluded(&mk(None, false), None), None);
        // Default: excluded; naming it or the opt-in lifts the exclusion.
        assert_eq!(
            federation_excluded(&mk(Some("files"), false), None),
            Some("files")
        );
        assert_eq!(
            federation_excluded(&mk(Some("files"), false), Some("other")),
            Some("files")
        );
        assert_eq!(
            federation_excluded(&mk(Some("files"), false), Some(" files ")),
            None
        );
        assert_eq!(federation_excluded(&mk(Some("files"), true), None), None);
    }

    /// `(id, what it replaces, forgotten)` as the rows of one memory corpus.
    /// Each row is one second younger than the one before it.
    fn memories(kb: &'static str, rows: &[(&str, &str, bool)]) -> MemoryRows<'static> {
        let rows = rows
            .iter()
            .enumerate()
            .map(|(at, &(id, old, forgotten))| DocRow {
                doc: DocSummary {
                    kb_supersedes: (!old.is_empty()).then(|| old.to_string()),
                    kb_status: forgotten.then(|| "forgotten".to_string()),
                    created_unix: Some(at as i64),
                    ..doc(id, &format!("/src/{id}.html"))
                },
                folder: String::new(),
            })
            .collect();
        MemoryRows {
            kb,
            source_path: Path::new("/src"),
            rows: Ok(Arc::new(rows)),
        }
    }

    #[test]
    fn a_replaced_memory_leads_to_the_newest_one_that_stands() {
        let corpora = [
            memories(
                "g",
                &[
                    ("c", "b", false),
                    ("withdrawn", "c", true),
                    ("late", "lone", true),
                    ("ring-2", "ring-1", false),
                    ("self", "self", false),
                ],
            ),
            memories(
                "p",
                &[
                    ("a", "", false),
                    ("b", "a", false),
                    ("lone", "", false),
                    ("ring-1", "ring-2", false),
                ],
            ),
        ];
        let known = Replacements::of(&corpora);
        let end = |kb, id| known.newest(kb, id).map(|(by, d)| (by, d.id.as_str()));
        // Over the corpora, past the one in the middle, not to a forgotten one.
        assert_eq!(end("p", "a"), Some(("g", "c")));
        assert_eq!(end("p", "b"), Some(("g", "c")));
        // Its only successor was forgotten: it is still a replaced memory.
        assert_eq!(end("p", "lone"), Some(("g", "late")));
        // A ring and a memory that names itself come to an end.
        assert_eq!(end("p", "ring-1"), Some(("g", "ring-2")));
        assert_eq!(end("g", "self"), None);
        assert_eq!(end("g", "late"), None);
    }

    #[test]
    fn a_claim_means_the_id_of_its_own_corpus_first() {
        let corpora = [
            memories("g", &[("same", "", false), ("new", "same", false)]),
            memories("p", &[("same", "", false)]),
        ];
        let known = Replacements::of(&corpora);
        assert!(known.newest("g", "same").is_some());
        assert!(
            known.newest("p", "same").is_none(),
            "the id of another corpus is another memory"
        );
    }

    #[test]
    fn of_two_successors_the_one_that_stands_is_named_then_the_older() {
        let corpora = [memories(
            "g",
            &[
                ("old", "", false),
                ("first", "old", true),
                ("second", "old", false),
                ("third", "old", false),
            ],
        )];
        let known = Replacements::of(&corpora);
        let (_, by) = known.newest("g", "old").unwrap();
        assert_eq!(by.id, "second");
    }

    #[test]
    fn a_memory_corpus_that_cannot_be_read_is_named() {
        let corpora = [
            memories("g", &[("new", "old", false)]),
            MemoryRows {
                kb: "p",
                source_path: Path::new("/src"),
                rows: Err(QueryErrorClass::Timeout),
            },
        ];
        let hit = |id: &str, kind| Hit {
            id: id.to_string(),
            kb: Some("p".to_string()),
            kind: Some(kind),
            ..Default::default()
        };
        let mut hits = [
            hit("old", CorpusKind::Memory),
            hit("old", CorpusKind::Documents),
            hit("other", CorpusKind::Memory),
        ];
        let mut degraded = Vec::new();
        mark_replaced(&mut hits, &corpora, true, &mut degraded);
        let lanes: Vec<_> = degraded.iter().map(|d| (&*d.kb, &*d.lane)).collect();
        assert_eq!(lanes, [("p", "search.replaced")]);
        // Only the memory was replaced; it goes behind the other two.
        assert_eq!(hits[0].kind, Some(CorpusKind::Documents));
        assert_eq!(hits[1].id, "other");
        assert!(hits[..2].iter().all(|h| h.replaced_by.is_none()));
        let by = hits[2].replaced_by.as_ref().unwrap();
        assert_eq!((&*by.kb, &*by.id), ("g", "new"));
        assert_eq!(by.source_relative, "new.html");
        assert!(!by.forgotten);
    }

    /// `row_filter` decides which corpora are skipped, so it must never leave
    /// out a kind of row `keep` would let through.
    #[test]
    fn row_filter_admits_every_kind_keep_admits() {
        let transcripts = kb_core::sessions::MEMORY_SESSION_CATEGORY;
        let row = |category: Option<&str>| DocSummary {
            kb_category: category.map(str::to_string),
            ..doc("a", "/src/a.html")
        };
        for (asked, want) in [
            (None, RowFilter::Documents),
            (Some("memory-user"), RowFilter::Documents),
            (Some(transcripts), RowFilter::Transcripts),
        ] {
            let filters = Filters::from_params(&Params {
                category: asked.map(str::to_string),
                ..params()
            });
            assert_eq!(filters.row_filter(), want, "category={asked:?}");
            let keeps = |category| filters.keep(&row(category), Path::new("/src"));
            assert_eq!(
                keeps(Some(transcripts)),
                want == RowFilter::Transcripts,
                "category={asked:?}"
            );
            if want == RowFilter::Transcripts {
                assert!(!keeps(None) && !keeps(Some("memory-user")));
            }
        }
    }

    use super::*;
    use kb_core::lists::ReadState;
    use kb_core::reading::ReadRollup;
    use std::path::Path;

    #[test]
    fn fed_scores_comparable_pins_every_branch() {
        // keyword: always comparable (one score kind).
        assert!(fed_scores_comparable("keyword", 3, 0, 0));
        // hybrid: rank-derived RRF, so models do not matter ...
        assert!(fed_scores_comparable("hybrid", 2, 2, 1));
        assert!(fed_scores_comparable("hybrid", 3, 3, 2));
        // ... but an arm that fell back to plain BM25 is a different kind.
        assert!(!fed_scores_comparable("hybrid", 2, 1, 1));
        assert!(!fed_scores_comparable("hybrid", 2, 0, 0));
        assert!(!fed_scores_comparable("hybrid", 0, 0, 0));
        // semantic: raw similarity, one model only.
        assert!(fed_scores_comparable("semantic", 2, 2, 1));
        assert!(!fed_scores_comparable("semantic", 2, 2, 2));
        assert!(!fed_scores_comparable("semantic", 2, 1, 1));
        assert!(!fed_scores_comparable("semantic", 0, 0, 0));
    }

    fn doc(id: &str, path: &str) -> DocSummary {
        DocSummary {
            id: id.into(),
            title: id.into(),
            path: path.into(),
            ..Default::default()
        }
    }

    // A Params with everything defaulted — tests override single fields.
    fn params() -> Params {
        Params {
            q: String::new(),
            mode: default_mode(),
            kb: None,
            limit: None,
            scope: default_scope(),
            category: None,
            folder: None,
            tags: None,
            exclude_tags: None,
            status: None,
            severity: None,
            caps: None,
            since: None,
            since_field: None,
            session: None,
            read: None,
            sort: None,
            dir: None,
            read_from: None,
            read_to: None,
            list: None,
            detail: None,
            deadline_ms: None,
            holds: None,
            except: None,
            project: None,
            since_unix: None,
            until_unix: None,
        }
    }

    #[test]
    fn holds_names_kinds_and_refuses_another_word() {
        assert_eq!(parse_holds(None), Ok(vec![]));
        assert_eq!(
            parse_holds(Some("documents, files")),
            Ok(vec![CorpusKind::Documents, CorpusKind::Files])
        );
        assert_eq!(parse_holds(Some("memory,notes")), Err("notes".to_string()));
    }

    #[test]
    fn filters_tags_any_of_with_exclude() {
        let root = Path::new("/srv/kb");
        let mut d = doc("a", "/srv/kb/x.html");
        d.tags = vec!["rust".into(), "async".into()];

        let mut p = params();
        p.tags = Some("rust,go".into()); // any-of → matches on rust
        assert!(Filters::from_params(&p).keep(&d, root));

        p.tags = Some("python".into());
        assert!(!Filters::from_params(&p).keep(&d, root));

        // exclude wins even when include matches.
        let mut p = params();
        p.tags = Some("rust".into());
        p.exclude_tags = Some("async".into());
        assert!(!Filters::from_params(&p).keep(&d, root));
    }

    #[test]
    fn filters_status_severity_session_category() {
        let root = Path::new("/srv/kb");
        let mut d = doc("a", "/srv/kb/x.html");
        d.kb_status = Some("open".into());
        d.kb_severity = Some("high".into());
        d.kb_session = Some("sess-1".into());
        d.kb_category = Some("incident".into());

        let mut p = params();
        p.status = Some("open,closed".into());
        p.severity = Some("high".into());
        p.session = Some("sess-1".into());
        p.category = Some("incident".into());
        assert!(Filters::from_params(&p).keep(&d, root));

        let mut p = params();
        p.session = Some("sess-2".into());
        assert!(!Filters::from_params(&p).keep(&d, root));

        let mut p = params();
        p.status = Some("closed".into());
        assert!(!Filters::from_params(&p).keep(&d, root));
    }

    /// MI-W2.3 — a soft-forgotten (`kb-status: forgotten`) memory is NOT
    /// auto-excluded from a plain `kb search` (no `?status=` filter at
    /// all) — see the doc comment on this exact `if` in `keep`. The
    /// caller can still explicitly filter it OUT (`?status=<anything but
    /// forgotten>`) or IN (`?status=forgotten`), same as any other status
    /// value; there's no special-cased default-exclude the way R0
    /// hard-excludes `memory-session`.
    #[test]
    fn filters_forgotten_status_is_not_auto_excluded() {
        let root = Path::new("/srv/kb");
        let mut d = doc("a", "/srv/kb/x.html");
        d.kb_status = Some("forgotten".into());

        // No status filter at all → plain search still surfaces it.
        let p = params();
        assert!(Filters::from_params(&p).keep(&d, root));

        // An explicit opt-in filter also surfaces it.
        let mut p = params();
        p.status = Some("forgotten".into());
        assert!(Filters::from_params(&p).keep(&d, root));

        // An explicit filter for something else still excludes it, same
        // as any other status mismatch.
        let mut p = params();
        p.status = Some("open".into());
        assert!(!Filters::from_params(&p).keep(&d, root));
    }

    #[test]
    fn filters_caps_all_of_and_folder_descendant() {
        let root = Path::new("/srv/kb");
        let mut d = doc("a", "/srv/kb/pm/sub/incident.html");
        d.svg_count = Some(2);
        d.code_block_count = Some(1);

        // caps is all-of: both svg AND code must hold.
        let mut p = params();
        p.caps = Some("svg,code".into());
        assert!(Filters::from_params(&p).keep(&d, root));
        p.caps = Some("svg,interactive".into()); // interactive absent
        assert!(!Filters::from_params(&p).keep(&d, root));

        // folder is descendant-inclusive: "pm" matches "pm/sub/…".
        let mut p = params();
        p.folder = Some("pm".into());
        assert!(Filters::from_params(&p).keep(&d, root));
        p.folder = Some("other".into());
        assert!(!Filters::from_params(&p).keep(&d, root));
    }

    #[test]
    fn filters_since_field_picks_created_or_modified() {
        let root = Path::new("/srv/kb");
        let mut d = doc("a", "/srv/kb/x.html");
        d.mtime_unix = Some(2_000_000_000); // recent
        d.created_unix = Some(1_000); // ancient

        // since=year on modified → kept (mtime is recent).
        let mut p = params();
        p.since = Some("year".into());
        assert!(Filters::from_params(&p).keep(&d, root));

        // since=year on created → dropped (created is ancient).
        p.since_field = Some("created".into());
        assert!(!Filters::from_params(&p).keep(&d, root));
    }

    #[test]
    fn a_period_has_its_start_and_not_its_end_and_a_row_without_a_date_is_out() {
        let root = Path::new("/srv/kb");
        let mut d = doc("a", "/srv/kb/x.html");
        let keep = |d: &DocSummary, since: Option<i64>, until: Option<i64>| {
            let mut p = params();
            (p.since_unix, p.until_unix) = (since, until);
            let filters = Filters::from_params(&p);
            assert_eq!(filters.any(), since.is_some() || until.is_some());
            filters.keep(d, root)
        };
        d.mtime_unix = Some(100);
        assert!(keep(&d, Some(100), Some(101)));
        assert!(!keep(&d, Some(101), None));
        assert!(!keep(&d, None, Some(100)));
        d.mtime_unix = None;
        assert!(keep(&d, None, None));
        assert!(!keep(&d, Some(0), None) && !keep(&d, None, Some(9)));
    }

    #[test]
    fn parse_read_and_search_sort() {
        assert_eq!(
            parse_read(Some("unread, read , bogus")),
            vec![ReadState::Unread, ReadState::Read]
        );
        assert!(parse_read(None).is_empty());
        assert!(matches!(
            SearchSort::parse(Some("opened")),
            SearchSort::Opened
        ));
        assert!(matches!(SearchSort::parse(None), SearchSort::Relevance));
        assert!(matches!(
            SearchSort::parse(Some("bogus")),
            SearchSort::Relevance
        ));
        assert!(!SearchSort::Title.default_desc());
        assert!(SearchSort::Modified.default_desc());
    }

    #[test]
    fn cmp_search_modified_title_and_rollup_axes() {
        use std::cmp::Ordering;
        let mut a = doc("a", "/k/a.html");
        let mut b = doc("b", "/k/b.html");
        a.mtime_unix = Some(100);
        b.mtime_unix = Some(200);
        a.word_count = Some(50);
        b.word_count = Some(10);

        let empty: HashMap<String, ReadRollup> = HashMap::new();
        // Modified desc → newer (b) first.
        assert_eq!(
            cmp_search(&a, &a.id, &b, &b.id, SearchSort::Modified, true, &empty),
            Ordering::Greater
        );
        // Words desc → more (a) first.
        assert_eq!(
            cmp_search(&a, &a.id, &b, &b.id, SearchSort::Words, true, &empty),
            Ordering::Less
        );
        // Title asc → "a" before "b".
        assert_eq!(
            cmp_search(&a, &a.id, &b, &b.id, SearchSort::Title, false, &empty),
            Ordering::Less
        );

        // opened/progress read the rollup; a missing row sorts last on desc.
        let mut roll = HashMap::new();
        roll.insert(
            "a".to_string(),
            ReadRollup {
                last_opened_unix: Some(500),
                completion_pct: 80,
                state: ReadState::InProgress,
            },
        );
        // a has an open time, b does not → a first on desc.
        assert_eq!(
            cmp_search(&a, &a.id, &b, &b.id, SearchSort::Opened, true, &roll),
            Ordering::Less
        );
        assert_eq!(
            cmp_search(&a, &a.id, &b, &b.id, SearchSort::Progress, true, &roll),
            Ordering::Less
        );
    }

    /// Federated-only: two colliding-id docs from different corpora get
    /// DISTINCT rollup lookups/tie-breaks when keyed by `hit_key(kb, id)`
    /// instead of the (shared) plain id.
    #[test]
    fn cmp_search_uses_explicit_keys_not_the_docs_shared_id() {
        use std::cmp::Ordering;
        // Same id, same mtime — a plain `a.id`-keyed rollup lookup couldn't
        // tell them apart at all; the composite key must.
        let a = doc("0eb547304658", "/alpha/index.html");
        let b = doc("0eb547304658", "/beta/index.html");
        let mut roll: HashMap<String, ReadRollup> = HashMap::new();
        roll.insert(
            hit_key("alpha", "0eb547304658"),
            ReadRollup {
                last_opened_unix: Some(500),
                completion_pct: 80,
                state: ReadState::InProgress,
            },
        );
        // alpha's copy has an open time; beta's (same doc id, no rollup row
        // under the beta-keyed key) does not → alpha first on desc.
        assert_eq!(
            cmp_search(
                &a,
                &hit_key("alpha", &a.id),
                &b,
                &hit_key("beta", &b.id),
                SearchSort::Opened,
                true,
                &roll,
            ),
            Ordering::Less
        );
        // The tie-break itself must also use the composite key (never
        // `a.id`/`b.id`, which are equal here and couldn't order them).
        assert_eq!(
            cmp_search(
                &a,
                &hit_key("alpha", &a.id),
                &b,
                &hit_key("beta", &b.id),
                SearchSort::Relevance,
                false,
                &HashMap::new(),
            ),
            "alpha:0eb547304658".cmp("beta:0eb547304658")
        );
    }

    // ---- Q-track (board B1) — arm-decomposition rank map ----

    #[test]
    fn rank_map_indexes_by_position_not_id_order() {
        let hits = vec![doc("z", "/k/z.html"), doc("a", "/k/a.html")];
        let ranks = rank_map(&hits);
        assert_eq!(ranks.get("z"), Some(&0));
        assert_eq!(ranks.get("a"), Some(&1));
        assert_eq!(ranks.get("missing"), None);
    }

    // ---- Q-track (board B1) — read-during window param defaults ----

    #[test]
    fn params_read_window_defaults_to_none() {
        let p = params();
        assert!(p.read_from.is_none());
        assert!(p.read_to.is_none());
    }
}
