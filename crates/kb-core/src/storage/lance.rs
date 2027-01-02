//! Per-kb lance dataset wrapper. Provides BM25 query (no vector path in
//! v0.0.1 since the embedding column stays nullable + empty). Schema lives
//! in the sibling `schema` module.
//!
//! lancedb features deliberately disabled (`default-features = false`) —
//! kb is local-only, no aws/gcs/azure/dynamodb/oss.

use crate::storage::schema::{
    chunk_schema, chunks_to_batches, docs_to_batches, schema, ChunkDoc, Doc,
};
use crate::Result;
use arrow::array::{Array, AsArray, BooleanArray};
use futures::TryStreamExt;
use lance::table::format::IndexMetadata;
use lance_index::scalar::{
    inverted::query::{FtsQuery, MatchQuery, MultiMatchQuery},
    BuiltinIndexType, FullTextSearchQuery, ScalarIndexParams,
};
use lancedb::{
    connect,
    index::{vector::IvfPqIndexBuilder, Index, IndexType},
    query::{ExecutableQuery, HasQuery, Query, QueryBase, QueryExecutionOptions, Select},
    rerankers::{rrf::RRFReranker, Reranker},
    table::{
        CompactionOptions, Duration, NaNVectorBehavior, NewColumnTransform, OptimizeAction,
        Table as LanceTable,
    },
    Connection,
};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const TABLE_NAME: &str = "artifacts";

/// SQ5 — sibling table holding per-passage embeddings (see `crate::chunk`).
const CHUNK_TABLE_NAME: &str = "artifact_chunks";

/// The columns lance computes for a ranked search: BM25 (higher is better) and
/// the vector distance (lower is better). See [`select_ranked`].
const BM25_SCORE: &str = "_score";
const VECTOR_DISTANCE: &str = "_distance";

/// FTS-indexed text columns. Topic 01 §B BM25 over title/body/headings/code/prompt.
const FTS_COLUMNS: &[&str] = &["title", "body", "headings", "code", "prompt"];

/// Columns that get a scalar BTree index so exact-match filters seek
/// instead of scanning the whole table: `id` (every lookup by artifact id),
/// `path` (used by `get_by_source_path` for cross-artifact link resolution)
/// and `kb_session` (used by the `/api/sessions/*` filter
/// `list_docs_with_kb_session`). They are
/// brought up to date together with the FTS indexes
/// ([`Storage::update_fts_index`]); rows an index does not cover yet are
/// found via lance's scan fallback.
///
/// A merge joined on an indexed column makes lance rewrite the touched columns
/// of whole fragments, so every merge on `id` here must say `use_index(false)`.
const SCALAR_INDEX_COLUMNS: &[&str] = &["id", "path", "kb_session"];

/// Rows per fragment production compaction aims for.
///
/// Lance's `CompactionOptions` default is `1024 * 1024`. No kb fragment
/// ever reaches that, so every fragment stays a compaction candidate and
/// each pass rewrites the whole corpus. 2048 is large enough that a
/// compacted fragment stops being a candidate and small enough that a
/// kb-scale corpus settles in a handful of fragments. `wants_compaction`
/// in kb-server reads this same constant.
pub const COMPACT_TARGET_ROWS_PER_FRAGMENT: usize = 2048;

/// Below this many rows, do not build an IVF-PQ index. PQ-quantised IVF
/// is a large-corpus tool; on the 1–5k row corpora kb actually holds, a
/// brute-force scan is exact and faster, and every retrain is a
/// `CreateIndex` transaction that races compaction.
///
/// A `[storage] vector_index_min_rows` knob is deferred because
/// `config.rs` is owned elsewhere this wave — this constant is the
/// stand-in.
pub const VECTOR_INDEX_MIN_ROWS: u64 = 20_000;

/// Name of the vector index on a table that has none yet. The one lance gives
/// by default, which every existing table has.
const VECTOR_INDEX_NAME: &str = "embedding_idx";

/// Partitions to train IVF-PQ over `rows` rows with: `round(sqrt(rows))`, not
/// the library default of 256 centroids (which left most clusters empty on kb
/// corpora).
fn ivf_pq_partitions(rows: u64) -> u32 {
    let n = (rows as f64).sqrt().round() as u64;
    n.clamp(1, u32::MAX as u64) as u32
}

/// What a table's vector index covers, read from the manifest alone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct VectorIndexState {
    /// `None` = the table has no vector index.
    name: Option<String>,
    /// Separate parts the index consists of. A search opens every one.
    segments: usize,
    rows: u64,
    /// Rows in fragments no part covers. A search scans them.
    unindexed: u64,
}

/// What to do about a table's vector index. See [`VectorIndexState::upkeep`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VectorUpkeep {
    Nothing,
    /// Remove the index. A scan of the vectors is exact.
    Drop,
    /// Train one index over the whole table with this many partitions, in
    /// place of whatever is there.
    Train(u32),
}

impl VectorIndexState {
    /// `min_rows` is [`VECTOR_INDEX_MIN_ROWS`] outside of tests.
    ///
    /// Never answers with a further part for the new rows, which is what
    /// lance's `optimize` makes: parts are only ever added that way, a search
    /// opens each of them, and a fragment with a part of its own can never be
    /// compacted ([`Storage::clear_vector_segments`]). Rows the index lacks are
    /// scanned exactly instead, up to a tenth of the table.
    fn upkeep(&self, min_rows: u64) -> VectorUpkeep {
        let indexed = self.segments > 0;
        // An index stays until the table has half the rows it takes to get one,
        // so a table around the limit does not train and drop in turn.
        let keep_from = if indexed { min_rows / 2 } else { min_rows };
        if self.rows < keep_from {
            return if indexed {
                VectorUpkeep::Drop
            } else {
                VectorUpkeep::Nothing
            };
        }
        if self.segments == 1 && self.unindexed <= (self.rows / 10).min(min_rows) {
            return VectorUpkeep::Nothing;
        }
        VectorUpkeep::Train(ivf_pq_partitions(self.rows))
    }
}

/// Whether an index build failed because the column holds too little data.
/// Queries scan an unindexed column exactly, and growth past the threshold
/// arrives with a write that marks the index behind again, so the caller
/// treats this as nothing to do. (Observed: "Not enough rows to train PQ.
/// Requires 256 rows but only 1 available"; and from a table of many rows none
/// of which has a vector, as in a daemon without an embedding model: "KMeans
/// cannot train 158 centroids with 0 vectors".)
fn refuses_sparse_data(message: &str) -> bool {
    let lower = message.to_lowercase();
    [
        "already exists",
        "not enough",
        "empty",
        "no rows",
        "zero",
        "at least",
        "kmeans cannot train",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase))
}

/// The on-disk version a full-text build writes today. An index recorded
/// with a lower one came from an older lance, whose tokenizer settings a
/// merge would carry forward, so it is trained again instead.
fn fts_index_version() -> i32 {
    crate::boundary_search::fts_index_params()
        .resolved_format_version()
        .index_version() as i32
}

/// How a column's index relates to the rows the table holds now, read from
/// the index entry in the manifest and the fragment list. See
/// [`Storage::index_coverages`].
#[derive(Debug, Clone, PartialEq, Eq)]
enum IndexCoverage {
    /// No index entry for the column.
    Missing,
    /// Covers every fragment, and no indexed row has been removed since.
    Current,
    /// The index of this name lacks fragments, or still counts rows that were
    /// removed or replaced after it was built, or both.
    Behind(String),
    /// Holds nothing worth keeping: never trained, written by an older lance,
    /// or over fragments that are all gone.
    Unusable,
}

/// The error of a step that reads or commits index entries.
fn index_error(e: impl std::fmt::Display) -> crate::Error {
    crate::Error::Storage(format!("lance index: {e}"))
}

fn refresh_failed(e: impl std::fmt::Display) -> crate::Error {
    crate::Error::Storage(format!("full-text index refresh: {e}"))
}

fn kb_compaction_options() -> CompactionOptions {
    CompactionOptions {
        target_rows_per_fragment: COMPACT_TARGET_ROWS_PER_FRAGMENT,
        ..CompactionOptions::default()
    }
}

/// (id, embedding) pair returned by `Storage::list_embeddings`. The embedding
/// width matches the kb's configured model dim — 384 for bge-small, 768 for
/// bge-base, 1024 for bge-large. Callers read width from the data, not from a
/// const.
pub type EmbeddingPair = (String, Vec<f32>);

/// Per-kb lance tuning, resolved by the daemon from `[storage]` in kb.toml
/// (`StorageSection`) and handed to [`Storage::open_with_options`]. All three
/// knobs share one opt-out convention: `0` restores the pre-knob lance
/// behavior (uncapped caches / rebuild-on-every-dirty).
///
/// Why the cache caps exist: lance 11.0.0's `Session` defaults are
/// byte-weighted caches of 6 GiB (index) + 1 GiB (metadata) PER
/// connection (`lance::dataset::DEFAULT_INDEX_CACHE_SIZE` /
/// `DEFAULT_METADATA_CACHE_SIZE`, dataset.rs:179/183), held for the table's lifetime — on a
/// multi-kb daemon with a churny corpus this alone grew the resident heap to
/// ~10 GB. The shipped defaults (256 / 64 MiB) cap that. Opens that resolve
/// to the same byte caps share one process-wide session, so the daemon pays
/// the cap once rather than once per kb.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LanceOptions {
    /// Cap for the lance index cache, in MiB. `0` → lance's own default
    /// (6 GiB). Both knobs `0` keeps one default session per connection;
    /// any other pair shares one process-wide session per resolved size.
    pub index_cache_mb: u64,
    /// Cap for the lance metadata cache, in MiB. `0` → lance's own default
    /// (1 GiB). Same share rule as [`Self::index_cache_mb`].
    pub metadata_cache_mb: u64,
    /// Minimum seconds between two updates of the FTS indexes, and
    /// independently of each vector index. Writes stay the trigger; this
    /// only spaces the updates. The first one after open is not held back.
    /// `0` → no spacing beyond the storage actor's settle delay.
    pub index_rebuild_min_secs: u64,
}

impl Default for LanceOptions {
    /// Shipped production defaults — capped caches + a 5-minute rebuild
    /// throttle. Mirrors `StorageSection::DEFAULT_*`; the daemon resolves
    /// those and constructs this explicitly, so this `Default` is only a
    /// convenience for callers that want the production shape without
    /// parsing kb.toml.
    fn default() -> Self {
        Self {
            index_cache_mb: 256,
            metadata_cache_mb: 64,
            index_rebuild_min_secs: 300,
        }
    }
}

impl LanceOptions {
    /// Pre-knob behavior: lance's own cache sizes and a rebuild on every
    /// dirty flag. `Storage::open` keeps this so the existing call sites
    /// (short-lived CLI reads, the storage test suite) behave byte-for-byte
    /// as before; the daemon path resolves `[storage]` and calls
    /// [`Storage::open_with_options`].
    pub fn unbounded() -> Self {
        Self {
            index_cache_mb: 0,
            metadata_cache_mb: 0,
            index_rebuild_min_secs: 0,
        }
    }
}

/// Process-wide lance session for one resolved cache size.
///
/// lancedb's connect builder already accepts a shared session
/// (`ConnectBuilder::session`). Lance prefixes cache keys with the dataset
/// URI, so one session can back every kb in this process. Keyed by the
/// byte caps the caller already resolved from [`LanceOptions`], so a
/// different per-open size still gets its own session and the `0`/`0`
/// opt-out (no custom session) is unchanged.
fn shared_lance_session(index_bytes: usize, metadata_bytes: usize) -> Arc<lancedb::Session> {
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex};
    type SessionMap = HashMap<(usize, usize), Arc<lancedb::Session>>;
    static SESSIONS: LazyLock<Mutex<SessionMap>> = LazyLock::new(|| Mutex::new(HashMap::new()));
    let map = &*SESSIONS;
    let mut guard = map.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    guard
        .entry((index_bytes, metadata_bytes))
        .or_insert_with(|| {
            Arc::new(lancedb::Session::new(
                index_bytes,
                metadata_bytes,
                Arc::new(lancedb::ObjectStoreRegistry::default()),
            ))
        })
        .clone()
}

/// Escape a value for safe interpolation into a lance filter *string
/// literal*. Lance's `only_if` / `delete` / `count_rows` predicate grammar
/// is SQL-flavoured, so a stray single quote in content- or
/// operator-derived data (an artifact path or wikilink id containing an
/// apostrophe, a caller-supplied `kb_session` id) would terminate the
/// literal early and — untreated — corrupt the predicate or inject filter
/// syntax. The only metacharacter inside a single-quoted SQL literal is the
/// quote itself; doubling it (`'` → `''`) is the standard escape.
///
/// This is the ONE place quote-escaping happens: every predicate that
/// interpolates a literal MUST route the value through here — directly for
/// compound (`… AND …`) or `IN (…)` predicates, or via [`filter_eq`] for the
/// common `col = 'literal'` shape — so a future call site can't forget it.
/// (The `get_by_id`/`get_by_ids` fast paths instead reject any non-`[A-Za-z0-9-]`
/// id up front, so no escaping is needed there — a deliberate allowlist.)
fn escape_literal(s: &str) -> String {
    s.replace('\'', "''")
}

/// Build an exact-match lance predicate `col = '<escaped>'`, escaping `val`
/// through [`escape_literal`]. `col` is always a hardcoded column name (never
/// caller input), so it is interpolated verbatim. Compound predicates and
/// `IN (…)` lists call [`escape_literal`] directly instead.
fn filter_eq(col: &str, val: &str) -> String {
    format!("{col} = '{}'", escape_literal(val))
}

/// [`filter_eq`] for any of several values: `col IN ('<escaped>', …)`.
fn filter_in(col: &str, vals: &[String]) -> String {
    let list: Vec<String> = vals
        .iter()
        .map(|v| format!("'{}'", escape_literal(v)))
        .collect();
    format!("{col} IN ({})", list.join(","))
}

/// Which rows a corpus-wide read may return, by category. Applied as a lance
/// prefilter, so a query's `limit` counts admitted rows only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowFilter {
    All,
    /// Everything but captured session transcripts. Uncategorised rows count.
    Documents,
    /// Captured session transcripts only.
    Transcripts,
}

impl RowFilter {
    fn predicate(self) -> Option<String> {
        let transcripts = crate::sessions::MEMORY_SESSION_CATEGORY;
        match self {
            Self::All => None,
            // `!=` is NULL, not true, for a NULL category.
            Self::Documents => Some(format!(
                "(kb_category IS NULL OR kb_category != '{}')",
                escape_literal(transcripts)
            )),
            Self::Transcripts => Some(filter_eq("kb_category", transcripts)),
        }
    }
}

/// The rows one memory recall may return from a corpus. Applied before the
/// limit, like [`RowFilter`], so a memory that cannot be served takes no place
/// among the candidates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecallFilter {
    pub rows: RowFilter,
    /// Ids to leave out: superseded memories, and those whose links hide them
    /// from the request.
    pub exclude: Vec<String>,
}

impl RecallFilter {
    fn predicate(&self) -> String {
        // `!=` and `NOT IN` are NULL, not true, for a NULL value; `id` has none.
        let live = format!(
            "(kb_status IS NULL OR kb_status != '{}')",
            escape_literal(crate::memory::STATUS_FORGOTTEN)
        );
        let excluded =
            (!self.exclude.is_empty()).then(|| format!("NOT ({})", filter_in("id", &self.exclude)));
        [self.rows.predicate(), Some(live), excluded]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" AND ")
    }
}

/// Where [`Storage::rows_with_word`] looks, and what it reads of a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WordIn {
    /// Every column a search looks in. No text is read.
    Anywhere,
    /// The title and the text of a document.
    Text,
    /// These, and what of a conversation only the word index has.
    Talk,
}

impl WordIn {
    fn columns(self) -> &'static [&'static str] {
        match self {
            Self::Anywhere => FTS_COLUMNS,
            Self::Text => &["title", "body"],
            Self::Talk => &["title", "body", "code"],
        }
    }
}

/// One look into the index for a word. No `Debug`: what was asked must not reach
/// a log line by accident.
#[derive(Clone)]
pub struct WordAsk {
    /// Any of these words.
    pub terms: String,
    /// How many letters may be more, less or other (0: the word itself).
    pub letters: u32,
    /// The first letter must be the same.
    pub same_start: bool,
    pub place: WordIn,
    pub rows: RowFilter,
    /// Leave out what was forgotten.
    pub live: bool,
    pub limit: u32,
}

/// A row that has the word, or one near it. `text` is empty for
/// [`WordIn::Anywhere`], and cut at [`crate::near_words::MAX_TEXT_BYTES`].
pub struct WordRow {
    pub id: String,
    pub text: String,
}

/// What a memory recall asks of one corpus.
#[derive(Debug, Clone)]
pub enum RecallQuery {
    /// Text and vector search, fused.
    Hybrid { q: String, query_vec: Vec<f32> },
    /// Text search alone: no embedder, or no vector for this query.
    Keyword { q: String },
    /// No query: the rows indexed last.
    Newest,
}

/// A recalled row, with why it was found. Both signals are raw and neither is
/// part of `doc.score`.
#[derive(Debug, Clone)]
pub struct RecallRow {
    pub doc: DocSummary,
    /// Distance to the query vector (see [`cosine_similarity`]). `None` when
    /// the row was not among the vector search's results.
    pub vector_distance: Option<f32>,
    /// Whether the text search returned the row. `None` without a query.
    pub text_match: Option<bool>,
}

/// The cosine similarity of two unit vectors at `distance`, the value lance
/// reports as `_distance`. No index or query here names a metric, so it
/// is lance's default, the SQUARED Euclidean distance, and
/// `|a - b|^2 = 2 - 2cos`. Every embedding kb stores has unit length.
pub fn cosine_similarity(distance: f32) -> f32 {
    1.0 - distance / 2.0
}

/// Which of the two row kinds a corpus holds. `false` is a promise that a read
/// of that kind returns nothing, which is what lets a caller skip the corpus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowKinds {
    pub documents: bool,
    pub transcripts: bool,
}

impl RowKinds {
    /// What to assume when the real answer could not be read: skips nothing.
    pub const BOTH: Self = Self {
        documents: true,
        transcripts: true,
    };

    /// The filter a read of `want` needs here: `None` when this corpus holds no
    /// such row, `All` when it holds nothing else, so the prefilter costs
    /// nothing unless the corpus is mixed.
    pub fn filter_for(self, want: RowFilter) -> Option<RowFilter> {
        let (wanted, others) = match want {
            RowFilter::All => return Some(RowFilter::All),
            RowFilter::Documents => (self.documents, self.transcripts),
            RowFilter::Transcripts => (self.transcripts, self.documents),
        };
        wanted.then_some(if others { want } else { RowFilter::All })
    }
}

/// Fix 3 — strict `_indices/<uuid>` dir-name check for the orphan GC: lance
/// names each index dir after its uuid (`8-4-4-4-12` hex). Anything that
/// doesn't match this shape EXACTLY is never deleted, no matter what.
fn is_uuid_dir_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (i, &b) in bytes.iter().enumerate() {
        match i {
            8 | 13 | 18 | 23 => {
                if b != b'-' {
                    return false;
                }
            }
            _ => {
                if !b.is_ascii_hexdigit() {
                    return false;
                }
            }
        }
    }
    true
}

/// Fix 3 — total size of a directory tree (best-effort: unreadable entries
/// count as 0). Used only for the orphan GC's reclaimed-bytes log line.
fn dir_size_bytes(path: &Path) -> u64 {
    walkdir::WalkDir::new(path)
        .into_iter()
        .flatten()
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

/// Per-kb lance handle. Wraps the connection + opened artifacts table. Each
/// kb captures its own embedding dim at `open` time — either from an existing
/// dataset's `embedding` `FixedSizeList<_, N>` field or from the kb's
/// configured `embedding_model` (resolved via `kb_core::embed::model_info`).
pub struct Storage {
    conn: Connection,
    table: LanceTable,
    dim: i32,
    /// Tuning knobs this Storage was opened with (cache caps + rebuild
    /// throttle) — see [`LanceOptions`].
    opts: LanceOptions,
    /// [`VECTOR_INDEX_MIN_ROWS`]. A field so that a test can have a large table
    /// without storing one.
    vector_index_min_rows: u64,
    /// The lance DB directory passed to `open` (the dir holding
    /// `<table>.lance/`), kept for the orphan `_indices` GC (Fix 3) which
    /// walks the table dirs on disk.
    base_path: PathBuf,
    /// `true` once every FTS column is known to have an index entry (see
    /// [`Storage::ensure_fts_index`]).
    fts_defined: std::sync::atomic::AtomicBool,
    /// `false` while the FTS indexes match the current row-set; set by any
    /// mutation that changes FTS-indexed content (upsert / delete). Set at
    /// open from what the indexes on disk record ([`Storage::index_coverages`]),
    /// never assumed. Queries do not depend on it: lance unions the index
    /// with a flat BM25 scan over the fragments the index lacks.
    fts_needs_build: std::sync::atomic::AtomicBool,
    /// Same gate for the vector index, except that the index may lack rows when
    /// it is `false` ([`VectorIndexState::upkeep`]). Dirtied by upsert / delete /
    /// `clear_embeddings`. Vector queries brute-force-scan what the index
    /// does not cover, so they stay correct between updates.
    vector_needs_build: std::sync::atomic::AtomicBool,
    /// Bumped by every mutation that marks an index behind. The storage actor
    /// compares it to tell a new write from work it already scheduled.
    index_writes: std::sync::atomic::AtomicU64,
    /// Count of actual FTS / vector index updates since open. Proves the gate
    /// skips the work on an unchanged row-set (tests) and is a cheap
    /// "index churn" observability hook.
    fts_build_count: std::sync::atomic::AtomicU64,
    vector_build_count: std::sync::atomic::AtomicU64,
    /// Full-text columns trained over the whole table since open, the part of
    /// an update whose cost grows with the corpus text.
    fts_training_count: std::sync::atomic::AtomicU64,
    /// Fix 2 — last successful FTS / vector update, for the
    /// `index_rebuild_min_secs` spacing. `None` until the first one after
    /// open (which is not held back). `Mutex<Option<Instant>>` because the
    /// file's atomic style can't hold an `Instant`; the lock is only ever
    /// held to read/replace the value, never across `.await` (#15).
    last_fts_build: std::sync::Mutex<Option<std::time::Instant>>,
    last_vector_build: std::sync::Mutex<Option<std::time::Instant>>,
    last_chunk_vector_build: std::sync::Mutex<Option<std::time::Instant>>,
    /// SQ5 — sibling table for passage embeddings, with its OWN IVF-PQ
    /// dirty gate so chunk writes never rebuild the doc-vector index (and
    /// vice-versa). Always opened; empty until a kb opts into chunking.
    chunk_table: LanceTable,
    chunk_vector_needs_build: std::sync::atomic::AtomicBool,
    chunk_vector_build_count: std::sync::atomic::AtomicU64,
    /// GC-B2 — typed-decode skip observability. `batches_to_summaries` /
    /// `batches_to_embeddings` warn+continue on a malformed batch (R1, commit
    /// 2ff019da) rather than panicking or erroring the whole read — a
    /// deliberate silent-shrinkage trade-off that had NO metric until now.
    decode_skips: DecodeSkipCounter,
}

/// GC-B2 — per-kb counter of the rows a typed decode had to drop, bundled
/// with a "have we warned yet" latch. The raw count is always bumped
/// (surfaced via `Storage::decode_skip_count` as `decode_skips` in
/// `/api/stats`); the WARN fires only once per `Storage` instance (i.e. once
/// per kb per process lifetime, since a kb's `Storage` is opened once at
/// boot/restart) so a burst of malformed batches doesn't spam the log
/// per-batch.
#[derive(Debug, Default)]
struct DecodeSkipCounter {
    /// Named in the WARN: a federated read asks many corpora at once.
    corpus: String,
    count: std::sync::atomic::AtomicU64,
    warned: std::sync::atomic::AtomicBool,
}

impl DecodeSkipCounter {
    fn new(corpus: String) -> Self {
        Self {
            corpus,
            ..Self::default()
        }
    }

    /// Count `rows` dropped rows and, the first time for this instance, log
    /// one WARN carrying `detail` (the specific decode failure). Every
    /// subsequent skip is counted silently.
    fn note(&self, rows: usize, detail: &str) {
        use std::sync::atomic::Ordering;
        self.count.fetch_add(rows as u64, Ordering::Relaxed);
        if !self.warned.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                kb = %self.corpus,
                "typed arrow decode: rows are missing from a result ({detail}); further \
                 skips of this kb are counted but not logged, see decode_skips in /api/stats",
            );
        }
    }
}

/// The corpus a table directory belongs to: kb keeps it at `<state>/<kb>/lance`.
fn corpus_of(path: &Path) -> String {
    path.parent()
        .and_then(Path::file_name)
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

impl Storage {
    /// Embedding dimension this kb was opened at. Used by `upsert_docs` to
    /// validate incoming `Doc::embedding` widths against the on-disk schema.
    pub fn dim(&self) -> i32 {
        self.dim
    }

    /// Mark BOTH search indexes behind after a change to the table, so the next
    /// [`Self::update_search_indexes`] picks the change up. Called by every
    /// content mutation (upsert / delete), and by the atlas-coord and mtime
    /// patches: those leave the full-text and vector indexes current, but take
    /// the patched fragments out of the `id` index ([`Self::patch_rows_by_id`]).
    fn mark_search_indexes_dirty(&self) {
        use std::sync::atomic::Ordering;
        self.fts_needs_build.store(true, Ordering::Relaxed);
        self.vector_needs_build.store(true, Ordering::Relaxed);
        self.index_writes.fetch_add(1, Ordering::Relaxed);
    }

    /// The chunk table's counterpart of [`Self::mark_search_indexes_dirty`].
    fn mark_chunk_index_dirty(&self) {
        use std::sync::atomic::Ordering;
        self.chunk_vector_needs_build.store(true, Ordering::Relaxed);
        self.index_writes.fetch_add(1, Ordering::Relaxed);
    }

    /// Fix 2 — how long `index_rebuild_min_secs` still holds the next update
    /// back. Zero before the first one after open, and always when the
    /// spacing is `0` (opt-out). A held-back update leaves its flag SET.
    fn update_held_for(
        &self,
        last_build: &std::sync::Mutex<Option<std::time::Instant>>,
    ) -> std::time::Duration {
        let last = *last_build.lock().unwrap_or_else(|e| e.into_inner());
        let spacing = std::time::Duration::from_secs(self.opts.index_rebuild_min_secs);
        last.map_or(std::time::Duration::ZERO, |t| {
            spacing.saturating_sub(t.elapsed())
        })
    }

    /// Writes that marked an index behind since open. Changes exactly when
    /// there is new index work to schedule.
    pub fn index_writes(&self) -> u64 {
        self.index_writes.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// `None` while every index is up to date; otherwise how long the
    /// configured spacing still holds the next update back.
    pub fn index_update_wait(&self) -> Option<std::time::Duration> {
        use std::sync::atomic::Ordering;
        [
            (&self.fts_needs_build, &self.last_fts_build),
            (&self.vector_needs_build, &self.last_vector_build),
            (
                &self.chunk_vector_needs_build,
                &self.last_chunk_vector_build,
            ),
        ]
        .into_iter()
        .filter(|(behind, _)| behind.load(Ordering::Relaxed))
        .map(|(_, last_build)| self.update_held_for(last_build))
        .min()
    }

    /// Number of real FTS index updates since open (0 while nothing changed).
    /// Observability + test hook.
    pub fn fts_rebuild_count(&self) -> u64 {
        self.fts_build_count
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Number of times a full-text column was read and tokenized whole since
    /// open. An edited row must not raise it. Observability + test hook.
    pub fn fts_training_count(&self) -> u64 {
        self.fts_training_count
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Number of real vector (IVF-PQ) index rebuilds since open.
    pub fn vector_rebuild_count(&self) -> u64 {
        self.vector_build_count
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// GC-B2 — number of rows dropped since open because their batch could not
    /// be decoded (a required column missing or of another type). A batch
    /// without rows drops nothing and is not counted.
    /// Observability for otherwise-silent result-set shrinkage.
    pub fn decode_skip_count(&self) -> u64 {
        self.decode_skips
            .count
            .load(std::sync::atomic::Ordering::Relaxed)
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DocSummary {
    pub id: String,
    pub title: String,
    pub path: String,
    pub kb_category: Option<String>,
    /// v0.3 — atlas coordinates. `None` when the row hasn't been
    /// included in an atlas recompute yet OR when the caller asked
    /// for the slim shape (`include_atlas = false`).
    pub atlas_x: Option<f32>,
    pub atlas_y: Option<f32>,
    pub atlas_cluster: Option<i16>,
    /// v0.6 B1 — time fields lifted directly from the indexed row.
    /// Both unix seconds; both populated on every doc the indexer
    /// has touched. Used by the SPA card's age + isNew dot.
    pub mtime_unix: Option<i64>,
    pub indexed_at_unix: Option<i64>,
    /// v0.6 B1 — short body excerpt the parser emits. Used as the
    /// SPA card summary line.
    pub summary: Option<String>,
    /// v0.6 B1 — capability indicators. All already in the parser;
    /// just plumbing through to the docs API.
    pub svg_count: Option<u32>,
    pub has_canvas: Option<bool>,
    pub has_form: Option<bool>,
    pub has_animation: Option<bool>,
    pub has_details: Option<bool>,
    pub has_math: Option<bool>,
    pub has_drag: Option<bool>,
    /// LoC bucket strings ("static" / "lo" / "med" / "hi"). The SPA
    /// rolls js_loc + has_canvas + has_form into the "interactive"
    /// glyph; css_loc currently isn't surfaced in the card but is
    /// included so the same DocSummary shape covers the detail
    /// view's needs in a follow-up phase.
    pub js_loc: Option<String>,
    pub css_loc: Option<String>,
    /// v0.6 I1 — counters that drive the gallery card glyph strip.
    /// All four are None on rows indexed before the migration ran.
    pub table_count: Option<u32>,
    pub code_block_count: Option<u32>,
    pub word_count: Option<u32>,
    pub longread: Option<bool>,
    /// v0.6 T1 — tag slugs. Empty Vec when the row was indexed
    /// before the migration ran (the SPA falls back to path-derived
    /// tags via `web/src/lib/derive.ts`).
    pub tags: Vec<String>,
    /// v0.7 S1 — status from `<meta name="kb-status">`. None when
    /// absent on the artifact OR when the row was indexed before
    /// the v0.7 columns were added.
    pub kb_status: Option<String>,
    /// v0.7 S1 — severity from `<meta name="kb-severity">`. Same
    /// nullability semantics as `kb_status`.
    pub kb_severity: Option<String>,
    /// v0.9 M1 — memory salience in 0..1. None unless the caller's
    /// projection selected `kb_salience` AND the row carries one.
    /// Read by `memory::rerank`.
    pub kb_salience: Option<f32>,
    /// v0.9 M1 — memory recency fade rate ("slow" | "fast"). Same
    /// projection-dependent nullability as `kb_salience`.
    pub kb_decay: Option<String>,
    /// v0.9 M1 — artifact id this memory supersedes. Same
    /// projection-dependent nullability.
    pub kb_supersedes: Option<String>,
    /// v0.14 S1 — Claude Code session id that produced this memory.
    /// Same projection-dependent nullability as the other memory metas;
    /// None unless the caller selected `kb_session` AND the row carries
    /// one.
    pub kb_session: Option<String>,
    /// RA4 — one-line memory summary distinct from the title, from
    /// `<meta name="kb-summary">`. Same opt-in projection nullability;
    /// None unless the caller selected `kb_summary` AND the row carries one.
    pub kb_summary: Option<String>,
    /// v0.15 — filesystem birth time (btime) of the source file, captured
    /// at index time. Same opt-in projection nullability as the other
    /// columns: present only when the caller selected `created_unix`.
    /// Always `None` for rows on btime-less filesystems or indexed
    /// before the v15 migration.
    pub created_unix: Option<i64>,
    /// N-track — GFM task-list progress. Present only when the caller's
    /// projection selected `task_done`/`task_total` (the notes list path);
    /// `None` for other projections or rows indexed before the v17 migration.
    pub task_done: Option<u32>,
    pub task_total: Option<u32>,
    /// SQ1 — relevance score for a ranked search hit (higher = more
    /// relevant). Opt-in like the columns above: populated only when the
    /// lance query projected a score column — `_relevance_score` (hybrid),
    /// `_score` (BM25), or `_distance` (vector, mapped to a similarity).
    /// `None` for list / gallery / get projections, which don't rank.
    pub score: Option<f32>,
    /// MI-W3.3a — optional CoALA-minimal type classification, projected
    /// opt-in like the other memory metas (present only when the caller's
    /// projection selected `kb_memory_type` AND the row carries one).
    pub kb_memory_type: Option<String>,
    /// MI-W3.4 — write-time trust tag, same opt-in projection nullability.
    pub kb_source: Option<String>,
    /// CT-A1 (U3 parse-back) — the `you`/`claude` role the memory was
    /// highlighted under, from `kb_author`. Same opt-in projection
    /// nullability as the other memory metas.
    pub kb_author: Option<String>,
    /// CT-A1 — kb name of the artifact this memory was highlighted FROM.
    /// Same opt-in projection nullability.
    pub kb_source_kb: Option<String>,
    /// CT-A1 — artifact id of that origin artifact. Same opt-in projection
    /// nullability.
    pub kb_source_artifact: Option<String>,
    /// CT-A1 — the origin selection's `review::Anchor` JSON text (via
    /// `lists::anchor_to_json`). Same opt-in projection nullability.
    pub kb_source_anchor: Option<String>,
}

/// Result of `Storage::compact_all`. Mirrors the bits of lancedb's
/// `OptimizeStats` we care about, projected into a Serialize-friendly
/// shape so the HTTP route + CLI can render it without pulling
/// lancedb types into the boundary.
#[derive(Debug, Clone, Default, Serialize)]
pub struct CompactStats {
    /// Number of small data fragments merged into larger ones. Zero
    /// when the dataset was already compact.
    pub fragments_removed: u64,
    /// Number of new (larger) data fragments produced by the merge.
    pub fragments_added: u64,
    /// Files unlinked as part of compaction (covers the per-fragment
    /// data files lance rewrote).
    pub files_removed: u64,
    /// Bytes freed by the old-version prune step. Zero when no
    /// versions were eligible (e.g. the default 7-day window).
    pub bytes_pruned: u64,
    /// Number of old manifest versions removed by the prune step.
    pub old_versions_removed: u64,
}

impl From<lancedb::table::OptimizeStats> for CompactStats {
    fn from(s: lancedb::table::OptimizeStats) -> Self {
        let mut out = CompactStats::default();
        if let Some(c) = s.compaction {
            out.fragments_removed = c.fragments_removed as u64;
            out.fragments_added = c.fragments_added as u64;
            out.files_removed = c.files_removed as u64;
        }
        if let Some(p) = s.prune {
            out.bytes_pruned = p.bytes_removed;
            out.old_versions_removed = p.old_versions;
        }
        out
    }
}

/// Fix 3 — what an orphan `_indices` GC pass reclaimed. Observability only
/// (INFO log + test assertions); the GC is best-effort and never fails its
/// caller, so this is informational, not an error channel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OrphanGcStats {
    /// Number of orphaned `_indices/<uuid>` dirs removed.
    pub dirs_removed: u64,
    /// Bytes those dirs held (walked before deletion).
    pub bytes_removed: u64,
}

/// Snapshot of dataset shape used by callers that need to decide
/// whether maintenance is overdue. Cheap — `Table::stats()` reads
/// manifest metadata, never row data.
#[derive(Debug, Clone, Default, Serialize)]
pub struct DatasetStats {
    pub rows: u64,
    pub fragments: u64,
    pub small_fragments: u64,
    pub indices: u64,
    pub versions: u64,
}

impl Storage {
    /// Open (or create) the lance dataset at `path`. Idempotent — reopens if
    /// the dataset exists; constructs an empty `artifacts` table if not.
    ///
    /// `config_dim` is the dim the kb's configured `embedding_model` resolves
    /// to (via `kb_core::embed::model_info(name).dim`). Mismatch policy:
    ///
    /// - **Existing dataset, `config_dim = Some(c)`**: read the on-disk
    ///   `embedding` field's `FixedSizeList<_, N>` width. If `N == c`, open
    ///   normally. If `N != c`, return `Error::Config` so the operator can
    ///   choose to reindex (changing the dim of an existing dataset on disk
    ///   would silently corrupt every still-valid row).
    /// - **Existing dataset, `config_dim = None`**: trust disk dim. This is
    ///   the embed-less kb path — the daemon opens it but never writes
    ///   vectors.
    /// - **Fresh dataset, `config_dim = Some(c)`**: build the schema at dim
    ///   `c` so future upserts match the configured model.
    /// - **Fresh dataset, `config_dim = None`**: build at
    ///   `kb_core::embed::default_model().dim` (384 today) so the schema is
    ///   well-formed even if the operator never wires up an embedder.
    pub async fn open(path: &Path, config_dim: Option<i32>) -> Result<Self> {
        // Legacy entry point — pre-knob behavior (uncapped lance caches, no
        // rebuild throttle) so the storage test suite + short-lived CLI reads
        // are byte-for-byte unchanged. The daemon resolves `[storage]` from
        // kb.toml and calls `open_with_options` with the capped defaults.
        Self::open_with_options(path, config_dim, LanceOptions::unbounded()).await
    }

    /// Like [`open`](Self::open) but with explicit [`LanceOptions`] — cache
    /// caps + index update spacing resolved from `[storage]` in kb.toml. A `0`
    /// cache knob restores lance's own default for that cache (6 GiB index /
    /// 1 GiB metadata).
    pub async fn open_with_options(
        path: &Path,
        config_dim: Option<i32>,
        opts: LanceOptions,
    ) -> Result<Self> {
        std::fs::create_dir_all(path)?;
        let builder = connect(&path.to_string_lossy());
        // Fix 1 — cap lance's byte-weighted heap caches. lancedb's default
        // `Session` (created per connection when none is supplied) sizes the
        // index cache at 6 GiB and the metadata cache at 1 GiB
        // (`lance::dataset::DEFAULT_*`); a long-lived daemon with several kbs
        // used to hold one of each PER kb, which is where the ~10 GB
        // anonymous-heap growth came from. Both knobs are in MiB; `0` maps
        // back to lance's default for that cache. When either cap is set,
        // opens that resolve to the same byte caps share one process-wide
        // session (`shared_lance_session`) — the builder already accepts it,
        // and lance URI-prefixes cache keys so corpora do not collide. The
        // `0`/`0` opt-out still lets lancedb build its own default session
        // per connection. The custom session is otherwise identical to the
        // default one (same default `ObjectStoreRegistry`) and is inherited
        // by every table opened from this connection, reads and writes alike
        // (lancedb `ListingDatabase::connect_with_options` threads
        // `request.session` through open/create).
        let conn = if opts.index_cache_mb == 0 && opts.metadata_cache_mb == 0 {
            builder
                .execute()
                .await
                .map_err(|e| crate::Error::Storage(format!("lance connect: {e}")))?
        } else {
            const MIB: u64 = 1024 * 1024;
            // lance 11.0.0 `dataset.rs:179/183` — mirrored here because the
            // consts aren't re-exported through lancedb.
            const LANCE_DEFAULT_INDEX_CACHE_BYTES: u64 = 6 * 1024 * MIB;
            const LANCE_DEFAULT_METADATA_CACHE_BYTES: u64 = 1024 * MIB;
            let index_bytes = if opts.index_cache_mb == 0 {
                LANCE_DEFAULT_INDEX_CACHE_BYTES
            } else {
                opts.index_cache_mb.saturating_mul(MIB)
            };
            let metadata_bytes = if opts.metadata_cache_mb == 0 {
                LANCE_DEFAULT_METADATA_CACHE_BYTES
            } else {
                opts.metadata_cache_mb.saturating_mul(MIB)
            };
            let session = shared_lance_session(index_bytes as usize, metadata_bytes as usize);
            builder
                .session(session)
                .execute()
                .await
                .map_err(|e| crate::Error::Storage(format!("lance connect: {e}")))?
        };

        let names = conn
            .table_names()
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance table_names: {e}")))?;

        let (table, dim) = if names.iter().any(|n| n == TABLE_NAME) {
            let t = conn
                .open_table(TABLE_NAME)
                .execute()
                .await
                .map_err(|e| crate::Error::Storage(format!("lance open_table: {e}")))?;
            let disk_dim = read_embedding_dim(&t).await?;
            if let Some(cfg) = config_dim {
                if cfg != disk_dim {
                    return Err(crate::Error::Config(format!(
                        "kb at {}: lance embedding dim {} ≠ configured-model dim {} \
                         (the embedding_model in kb.toml does not match the dataset on disk). \
                         Either revert the kb.toml change, or trigger a full reindex \
                         (drop the lance dataset + re-embed every artifact).",
                        path.display(),
                        disk_dim,
                        cfg
                    )));
                }
            }
            (t, disk_dim)
        } else {
            let fresh_dim = config_dim.unwrap_or_else(|| crate::embed::default_model().dim as i32);
            let t = conn
                .create_empty_table(TABLE_NAME, Arc::new(schema(fresh_dim)))
                .execute()
                .await
                .map_err(|e| crate::Error::Storage(format!("lance create_empty_table: {e}")))?;
            (t, fresh_dim)
        };

        // v0.3: ensure atlas_* columns exist. Lazy migration via
        // add_columns — cheap (metadata-only) when the table is empty,
        // small constant cost on populated datasets per spike-lance.
        ensure_atlas_columns(&table).await?;
        // v0.6 I1: gallery card counters. Same pattern as the atlas
        // migration; new rows populate via the indexer, old rows stay
        // NULL until a `kb reindex` pass.
        ensure_v6_columns(&table).await?;
        // v0.7 S1: kb-status + kb-severity meta facets. Same lazy
        // pattern. Existing rows stay NULL until reindex.
        ensure_v7_kb_meta_columns(&table).await?;
        // v0.9 M1: memory metas (salience/decay/supersedes). Same lazy
        // pattern; existing rows stay NULL until reindex.
        ensure_v9_memory_columns(&table).await?;
        // v0.14 S1: origin Claude Code session id (`kb_session`). Same
        // lazy add_columns shape; old rows stay NULL until a reindex
        // re-runs `parser::extract` and repopulates them.
        ensure_v14_session_column(&table).await?;
        // v0.15: filesystem btime captured at index time (`created_unix`).
        // Same lazy add_columns shape; old rows stay NULL until a
        // reindex repopulates them from `metadata.created()`.
        ensure_v15_created_column(&table).await?;
        // v0.16: persisted content hash for the startup dedup cache.
        // Same lazy add_columns shape; old rows stay NULL until a
        // reindex repopulates them. Until then those rows still pay
        // the embed cost on the next startup.
        ensure_v16_content_hash_column(&table).await?;
        // N-track: GFM task-list progress (`task_done`/`task_total`). Same
        // lazy add_columns shape; old rows stay NULL until a reindex
        // re-runs `parser::extract` and counts their checkboxes.
        ensure_v17_task_columns(&table).await?;
        // RA4: one-line memory summary (`kb_summary`). Same lazy add_columns
        // shape; old rows stay NULL until a reindex re-runs `parser::extract`
        // and reads their `<meta name="kb-summary">`.
        ensure_v18_summary_column(&table).await?;
        // MI-W3.3a / MI-W3.4: optional memory-type + trust-source metas
        // (`kb_memory_type`, `kb_source`). Same lazy add_columns shape; old
        // rows stay NULL until a reindex re-runs `parser::extract`.
        ensure_mi_w3_memory_type_and_source_columns(&table).await?;
        // CT-A1 (U3 parse-back): highlight-provenance metas (`kb_author`,
        // `kb_source_kb`, `kb_source_artifact`, `kb_source_anchor`). Same
        // lazy add_columns shape; old rows stay NULL until a reindex
        // re-runs `parser::extract` and re-reads the provenance metas
        // `render_artifact` already wrote.
        ensure_u3_provenance_columns(&table).await?;

        // SQ5 — sibling chunk table for passage embeddings. Created empty
        // (metadata-only) at the kb's dim; populated only when a kb opts
        // into `chunked_embeddings`. Always opened so `chunk_vector_query`
        // is safe to call (it returns nothing when the table is empty).
        let chunk_table = if names.iter().any(|n| n == CHUNK_TABLE_NAME) {
            conn.open_table(CHUNK_TABLE_NAME)
                .execute()
                .await
                .map_err(|e| crate::Error::Storage(format!("lance open chunk table: {e}")))?
        } else {
            conn.create_empty_table(CHUNK_TABLE_NAME, Arc::new(chunk_schema(dim)))
                .execute()
                .await
                .map_err(|e| crate::Error::Storage(format!("lance create chunk table: {e}")))?
        };
        for t in [&table, &chunk_table] {
            if let Err(e) = drop_lance_auto_cleanup(t).await {
                // Costs time on some writes, nothing else. The next open tries again.
                tracing::warn!(error = %e, "lance's own clean-up not switched off");
            }
        }

        let storage = Self {
            conn,
            table,
            dim,
            opts,
            vector_index_min_rows: VECTOR_INDEX_MIN_ROWS,
            base_path: path.to_path_buf(),
            fts_defined: std::sync::atomic::AtomicBool::new(false),
            fts_needs_build: std::sync::atomic::AtomicBool::new(false),
            vector_needs_build: std::sync::atomic::AtomicBool::new(false),
            index_writes: std::sync::atomic::AtomicU64::new(0),
            fts_build_count: std::sync::atomic::AtomicU64::new(0),
            vector_build_count: std::sync::atomic::AtomicU64::new(0),
            fts_training_count: std::sync::atomic::AtomicU64::new(0),
            last_fts_build: std::sync::Mutex::new(None),
            last_vector_build: std::sync::Mutex::new(None),
            last_chunk_vector_build: std::sync::Mutex::new(None),
            chunk_table,
            chunk_vector_needs_build: std::sync::atomic::AtomicBool::new(false),
            chunk_vector_build_count: std::sync::atomic::AtomicU64::new(0),
            decode_skips: DecodeSkipCounter::new(corpus_of(path)),
        };
        if let Err(e) = storage.ensure_fts_index().await {
            // The index update creates the missing entries too, so a corpus
            // on a momentarily unwritable volume still opens.
            tracing::warn!(error = %e, "full-text index entries not created at open");
        }
        storage.mark_behind_from_disk().await?;
        Ok(storage)
    }

    /// Set the dirty flags from what the indexes on disk record, so a restart
    /// over an up-to-date table has nothing to build. Clears none.
    async fn mark_behind_from_disk(&self) -> Result<()> {
        let fts = Self::index_coverages(&self.table, FTS_COLUMNS, fts_index_version()).await?;
        // A table written by an older build lacks the scalar indexes added
        // since. An empty one has nothing to index yet.
        let scalar = Self::index_coverages(&self.table, SCALAR_INDEX_COLUMNS, 0).await?;
        let behind = |c: &IndexCoverage| *c != IndexCoverage::Current;
        if self.vector_index_needs_work(&self.table).await?
            || fts.iter().any(behind)
            || (scalar.iter().any(behind) && self.count_rows().await? > 0)
        {
            self.mark_search_indexes_dirty();
        }
        if self.vector_index_needs_work(&self.chunk_table).await? {
            self.mark_chunk_index_dirty();
        }
        Ok(())
    }

    async fn vector_index_needs_work(&self, table: &LanceTable) -> Result<bool> {
        let state = Self::vector_index_state(table).await?;
        Ok(state.upkeep(self.vector_index_min_rows) != VectorUpkeep::Nothing)
    }

    /// The table at its current version.
    async fn snapshot(table: &LanceTable) -> Result<Arc<lance::Dataset>> {
        let Some(wrapper) = table.dataset() else {
            return Err(crate::Error::Storage(
                "lance table has no local dataset".into(),
            ));
        };
        wrapper
            .get()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance dataset: {e}")))
    }

    /// Compare each column's index with the table, from manifest metadata
    /// alone: no index file is opened and no row is read.
    ///
    /// An index entry records the fragments it covers and the table version it
    /// was trained on. Lance keeps the id of a fragment that has since been
    /// dropped in that list, and a fragment's deletion file records the version
    /// the deletion was made from; both show rows the index still counts.
    async fn index_coverages(
        table: &LanceTable,
        columns: &[&str],
        min_index_version: i32,
    ) -> Result<Vec<IndexCoverage>> {
        use lance::index::DatasetIndexExt;
        use std::collections::HashSet;

        let dataset = Self::snapshot(table).await?;
        let indices = dataset.load_indices().await.map_err(index_error)?;
        let fragments = dataset.fragments();
        let live: HashSet<u32> = fragments.iter().map(|f| f.id as u32).collect();
        let mut out = Vec::with_capacity(columns.len());
        for column in columns {
            let Some(field) = dataset.schema().field(column) else {
                return Err(crate::Error::Storage(format!(
                    "lance table has no column {column}"
                )));
            };
            let mut name = None;
            let mut trained_at = u64::MAX;
            let mut usable = true;
            let mut covered: HashSet<u32> = HashSet::new();
            for segment in indices
                .iter()
                .filter(|i| i.fields.first() == Some(&field.id))
            {
                name = Some(segment.name.clone());
                trained_at = trained_at.min(segment.dataset_version);
                usable &= segment.index_version >= min_index_version;
                match &segment.fragment_bitmap {
                    Some(bitmap) => covered.extend(bitmap.iter()),
                    None => usable = false,
                }
            }
            let removed_since_training = !covered.is_subset(&live)
                || fragments.iter().any(|f| {
                    f.deletion_file
                        .as_ref()
                        .is_some_and(|d| d.read_version >= trained_at)
                });
            out.push(match name {
                None => IndexCoverage::Missing,
                Some(_) if live.is_empty() && covered.is_empty() => IndexCoverage::Current,
                Some(_) if !usable || covered.is_disjoint(&live) => IndexCoverage::Unusable,
                Some(_) if !removed_since_training && covered.len() == live.len() => {
                    IndexCoverage::Current
                }
                Some(name) => IndexCoverage::Behind(name),
            });
        }
        Ok(out)
    }

    /// What `table`'s vector index covers. Opens no index file, reads no row.
    async fn vector_index_state(table: &LanceTable) -> Result<VectorIndexState> {
        use lance::index::DatasetIndexExt;
        use std::collections::HashSet;

        let rows = table
            .count_rows(None)
            .await
            .map_err(|e| crate::Error::Storage(format!("lance count_rows: {e}")))?;
        let dataset = Self::snapshot(table).await?;
        let indices = dataset.load_indices().await.map_err(index_error)?;
        let field = dataset.schema().field("embedding").map(|f| f.id);
        let mut state = VectorIndexState {
            rows: rows as u64,
            ..VectorIndexState::default()
        };
        let mut covered: HashSet<u32> = HashSet::new();
        for segment in indices
            .iter()
            .filter(|i| i.fields.first() == field.as_ref())
        {
            let name = state.name.get_or_insert_with(|| segment.name.clone());
            if *name != segment.name {
                continue;
            }
            state.segments += 1;
            if let Some(bitmap) = &segment.fragment_bitmap {
                covered.extend(bitmap.iter());
            }
        }
        state.unindexed = dataset
            .fragments()
            .iter()
            .filter(|f| !covered.contains(&(f.id as u32)))
            .map(|f| f.num_rows().or(f.physical_rows).unwrap_or(0) as u64)
            .sum();
        Ok(state)
    }

    /// Make sure a full-text query can answer from every FTS column, without
    /// building anything: the columns that have no index get an empty one
    /// (`train = false`), in one commit that reads no rows.
    ///
    /// That entry is what makes a query correct before the first build. Lance
    /// 11.0.0 (`dataset/scanner.rs`, `Scanner::plan_match_query`) unions the
    /// index with a flat BM25 scan of the fragments it does not cover, so a
    /// row is found as soon as it is written. The scan tokenizes the way the
    /// index is configured to; with no index on the column it would neither
    /// lowercase nor stem, and with no column named in the query
    /// (`fts_indexed_columns`) the column would not be searched at all.
    ///
    /// Runs at open; afterwards this is one atomic load, which is what lets
    /// request handlers call it.
    pub async fn ensure_fts_index(&self) -> Result<()> {
        use std::sync::atomic::Ordering;
        if self.fts_defined.load(Ordering::Relaxed) {
            return Ok(());
        }
        let coverage = Self::index_coverages(&self.table, FTS_COLUMNS, 0).await?;
        let dataset = Self::snapshot(&self.table).await?;
        let params = crate::boundary_search::fts_index_params();
        let mut entries = Vec::new();
        for (col, coverage) in FTS_COLUMNS.iter().zip(coverage) {
            if coverage == IndexCoverage::Missing {
                let kind = lance_index::IndexType::Inverted;
                entries.push(Self::build_index(&dataset, col, kind, &params, false).await?);
            }
        }
        Self::publish_indexes(&self.table, dataset, entries).await?;
        self.fts_defined.store(true, Ordering::Relaxed);
        Ok(())
    }

    /// Bring every index that a write left behind up to date. The storage
    /// actor runs this off its loop once writes settle; no request does.
    ///
    /// The vector index comes first: the parts an old table has collected are
    /// most of its manifest, and every commit writes the manifest whole.
    pub async fn update_search_indexes(&self) -> Result<()> {
        let vector = self.update_vector_index().await;
        let fts = self.update_fts_index().await;
        let chunks = self.update_chunk_vector_index().await;
        fts.and(vector).and(chunks)
    }

    /// Bring the FTS indexes and the scalar BTree indexes up to date with the
    /// rows on disk. A no-op while nothing changed, or while
    /// `index_rebuild_min_secs` holds the next update back.
    ///
    /// A full-text column gets its new rows added and the removed ones taken
    /// out (`refresh_fts_index`), which reads the text of the new rows alone:
    /// BM25 divides by the number of documents and their length, so leaving the
    /// removed ones in would make scores depend on how often a document had
    /// been edited. The text of the whole table is read only when there is no
    /// index to start from, or one built with other analyzer settings. The
    /// scalar columns are small, so theirs is simply trained again.
    ///
    /// However many columns changed, the table gets one commit, and none when
    /// no column did.
    pub async fn update_fts_index(&self) -> Result<()> {
        use std::sync::atomic::Ordering;
        if !self.fts_needs_build.load(Ordering::Relaxed)
            || !self.update_held_for(&self.last_fts_build).is_zero()
        {
            return Ok(());
        }
        let fts = Self::index_coverages(&self.table, FTS_COLUMNS, fts_index_version()).await?;
        let scalar = Self::index_coverages(&self.table, SCALAR_INDEX_COLUMNS, 0).await?;
        let fts_changed = fts.iter().any(|c| *c != IndexCoverage::Current);
        let dataset = Self::snapshot(&self.table).await?;
        let mut built = Vec::new();
        // One column that cannot be built must not keep the others back: they
        // are published, and the caller tries again for the rest.
        let mut failed = Ok(());
        for (col, coverage) in FTS_COLUMNS.iter().zip(fts) {
            let refreshed = match coverage {
                IndexCoverage::Current => continue,
                IndexCoverage::Behind(name) => {
                    // Training needs nothing from the old index, so it also
                    // replaces one whose files cannot be read any more.
                    Self::refresh_fts_index(&dataset, col, &name)
                        .await
                        .inspect_err(|e| {
                            tracing::warn!(column = %col, error = %e, "training the index again");
                        })
                        .ok()
                }
                IndexCoverage::Missing | IndexCoverage::Unusable => None,
            };
            let index = match refreshed {
                Some(index) => Ok(Some(index)),
                None => self.train_fts_index(&dataset, col).await,
            };
            match index {
                Ok(index) => built.extend(index),
                Err(e) => failed = failed.and(Err(e)),
            }
        }
        let btree = ScalarIndexParams::for_builtin(BuiltinIndexType::BTree);
        for (col, coverage) in SCALAR_INDEX_COLUMNS.iter().zip(scalar) {
            if coverage == IndexCoverage::Current {
                continue;
            }
            let kind = lance_index::IndexType::BTree;
            match Self::train_index(&dataset, col, kind, &btree).await {
                Ok(index) => built.extend(index),
                Err(e) => failed = failed.and(Err(e)),
            }
        }
        Self::publish_indexes(&self.table, dataset, built).await?;
        failed?;
        self.fts_needs_build.store(false, Ordering::Relaxed);
        if fts_changed {
            self.fts_build_count.fetch_add(1, Ordering::Relaxed);
            *self
                .last_fts_build
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
        }
        Ok(())
    }

    /// Bring the full-text index `name` on `column` up to date from what it
    /// already holds: drop the entries of rows that are gone, tokenize the
    /// fragments it lacks, and store the two as one index, for
    /// [`Self::publish_indexes`] to commit.
    ///
    /// The result scores exactly like an index trained over the whole table. It
    /// holds one entry per live row with the term counts and the length that
    /// training would store, and every number BM25 uses (documents, total
    /// length, documents per term) is a sum over those entries.
    ///
    /// Lance's `optimize` does not do this for kb's tables: it drops the
    /// entries of fragments that are gone, but a row deleted inside a surviving
    /// fragment stays counted. The merge underneath takes an exact list of the
    /// rows to keep, so this calls it directly.
    ///
    /// The merge also keeps the analyzer settings of the old index, so one
    /// built with others than [`crate::boundary_search::fts_index_params`] is
    /// an error here and the caller trains it.
    ///
    /// Boxed, so that callers do not have to see through lance's futures.
    fn refresh_fts_index<'a>(
        dataset: &'a lance::Dataset,
        column: &'a str,
        name: &'a str,
    ) -> futures::future::BoxFuture<'a, Result<IndexMetadata>> {
        use arrow::datatypes::UInt64Type;
        use futures::FutureExt;
        use lance::dataset::index::LanceIndexStoreExt;
        use lance::index::{DatasetIndexExt, DatasetIndexInternalExt};
        use lance_index::metrics::NoOpMetricsCollector;
        use lance_index::pbold::InvertedIndexDetails;
        use lance_index::scalar::inverted::InvertedIndex;
        use lance_index::scalar::lance_format::LanceIndexStore;
        use lance_index::scalar::OldIndexDataFilter;
        use std::collections::HashSet;

        async move {
            let field = dataset
                .schema()
                .field(column)
                .map(|f| f.id)
                .ok_or_else(|| refresh_failed(format!("no column {column}")))?;

            let segments = dataset
                .load_indices_by_name(name)
                .await
                .map_err(refresh_failed)?;
            let settings =
                InvertedIndexDetails::try_from(&crate::boundary_search::fts_index_params())
                    .map_err(refresh_failed)?;
            let mut old = Vec::with_capacity(segments.len());
            let mut covered: HashSet<u32> = HashSet::new();
            for segment in &segments {
                if let Some(bitmap) = &segment.fragment_bitmap {
                    covered.extend(bitmap.iter());
                }
                let opened = dataset
                    .open_scalar_index(column, &segment.uuid, &NoOpMetricsCollector)
                    .await
                    .map_err(refresh_failed)?;
                let index = opened
                    .as_any()
                    .downcast_ref::<InvertedIndex>()
                    .ok_or_else(|| refresh_failed(format!("{name} is not a full-text index")))?;
                let built_with =
                    InvertedIndexDetails::try_from(index.params()).map_err(refresh_failed)?;
                if built_with != settings {
                    return Err(refresh_failed(format!(
                        "{name} was built with other analyzer settings"
                    )));
                }
                old.push(Arc::new(index.clone()));
            }

            let fragments: Vec<u32> = dataset.fragments().iter().map(|f| f.id as u32).collect();
            let (kept, added): (Vec<_>, Vec<_>) = dataset
                .fragments()
                .iter()
                .cloned()
                .partition(|f| covered.contains(&(f.id as u32)));

            // Row ids alone: no data page is read. A deleted row is not listed.
            let mut scan = dataset.scan();
            scan.with_fragments(kept).with_row_id();
            scan.empty_project().map_err(refresh_failed)?;
            let batches: Vec<arrow::record_batch::RecordBatch> = scan
                .try_into_stream()
                .await
                .map_err(refresh_failed)?
                .try_collect()
                .await
                .map_err(refresh_failed)?;
            let mut live: Vec<u64> = Vec::new();
            for batch in &batches {
                let ids = batch
                    .column_by_name("_rowid")
                    .ok_or_else(|| refresh_failed("a scan returned no row ids"))?;
                live.extend_from_slice(ids.as_primitive::<UInt64Type>().values());
            }

            let mut scan = dataset.scan();
            scan.with_fragments(added).with_row_id();
            scan.project(&[column]).map_err(refresh_failed)?;
            let new_text = scan.try_into_stream().await.map_err(refresh_failed)?;

            let uuid = uuid::Uuid::new_v4();
            let store =
                LanceIndexStore::from_dataset_for_new(dataset, &uuid).map_err(refresh_failed)?;
            let built = InvertedIndex::merge_segments(
                &old,
                new_text.into(),
                &store,
                Some(OldIndexDataFilter::RowIds(live.into_iter().collect())),
                lance_index::progress::noop_progress(),
            )
            .await
            .map_err(refresh_failed)?;
            // Covers every fragment, so it replaces all the segments read above.
            Ok(IndexMetadata {
                uuid,
                fields: vec![field],
                covering_fields: Vec::new(),
                name: name.to_string(),
                dataset_version: dataset.version().version,
                fragment_bitmap: Some(fragments.into_iter().collect()),
                index_details: Some(Arc::new(built.index_details)),
                index_version: built.index_version as i32,
                created_at: Some(chrono::Utc::now()),
                base_id: None,
                files: Some(lance_index::scalar::index_files_to_table(built.files)),
            })
        }
        .boxed()
    }

    /// Train a full-text column over the text of the whole table.
    async fn train_fts_index(
        &self,
        dataset: &lance::Dataset,
        column: &str,
    ) -> Result<Option<IndexMetadata>> {
        self.fts_training_count
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let params = crate::boundary_search::fts_index_params();
        let kind = lance_index::IndexType::Inverted;
        Self::train_index(dataset, column, kind, &params).await
    }

    /// Train one column's index over the whole table. `None` when the column
    /// holds too little data for one.
    async fn train_index(
        dataset: &lance::Dataset,
        column: &str,
        kind: lance_index::IndexType,
        params: &dyn lance_index::IndexParams,
    ) -> Result<Option<IndexMetadata>> {
        match Self::build_index(dataset, column, kind, params, true).await {
            Ok(index) => Ok(Some(index)),
            Err(e) if refuses_sparse_data(&e.to_string()) => {
                tracing::debug!(column, error = %e, "index build skipped: too little data");
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    /// Write one column's index next to the table, empty unless `train`. It is
    /// part of no version until [`Self::publish_indexes`] commits it.
    async fn build_index(
        dataset: &lance::Dataset,
        column: &str,
        kind: lance_index::IndexType,
        params: &dyn lance_index::IndexParams,
        train: bool,
    ) -> Result<IndexMetadata> {
        let mut dataset = dataset.clone();
        let mut builder =
            lance::index::CreateIndexBuilder::new(&mut dataset, &[column], kind, params)
                .replace(true)
                .train(train);
        builder
            .execute_uncommitted()
            .await
            .map_err(|e| crate::Error::Storage(format!("index {column}: {e}")))
    }

    /// Put finished indexes in the place of the ones with the same names, all
    /// of them in one commit. Each commit writes the whole manifest, and the
    /// indexes of one edit belong together.
    async fn publish_indexes(
        table: &LanceTable,
        dataset: Arc<lance::Dataset>,
        built: Vec<IndexMetadata>,
    ) -> Result<()> {
        use futures::FutureExt;
        use lance::dataset::transaction::{Operation, Transaction};
        use lance::index::DatasetIndexExt;

        if built.is_empty() {
            return Ok(());
        }
        let replaced: Vec<IndexMetadata> = dataset
            .load_indices()
            .await
            .map_err(index_error)?
            .iter()
            .filter(|old| built.iter().any(|new| new.name == old.name))
            .cloned()
            .collect();
        let operation = Operation::CreateIndex {
            new_indices: built,
            removed_indices: replaced,
        };
        let transaction = Transaction::new(dataset.version().version, operation, None);
        let committed = lance::dataset::CommitBuilder::new(dataset)
            .execute(transaction)
            .boxed()
            .await
            .map_err(index_error)?;
        if let Some(wrapper) = table.dataset() {
            wrapper.update(committed);
        }
        Ok(())
    }

    /// Upsert documents by `id` via lance `merge_insert` — one atomic commit,
    /// so a concurrent reader never observes a row vanish mid-write. Matched
    /// rows are marked deleted where they are and written, together with the
    /// new ones, to a new fragment; the atlas columns, which the source does
    /// not carry, are copied over from the old row. Since v0.7 the id is the
    /// path hash (stable across content edits), so an edited file re-indexes
    /// onto its existing row.
    ///
    /// v0.7.1 H1: this replaced a non-atomic delete-by-id-then-add, whose
    /// window let a `get_by_id` racing a reindex see zero rows for an id
    /// that exists before and after.
    pub async fn upsert_docs(&self, docs: &[Doc]) -> Result<()> {
        if docs.is_empty() {
            return Ok(());
        }
        // OL FX1 — a merge_insert whose SOURCE repeats a key has no target
        // match to fold the repeats into, so lance INSERTS every copy. Keep
        // one row per id (the last occurrence wins, matching sequential
        // upserts) before the batch reaches lance.
        let deduped = last_wins_by_id(docs);
        let batches = docs_to_batches(&deduped, self.dim)?;
        let reader = arrow::record_batch::RecordBatchIterator::new(
            batches.into_iter().map(Ok),
            Arc::new(schema(self.dim)),
        );
        let mut merge = self.table.merge_insert(&["id"]);
        merge
            .when_matched_update_all(None)
            .when_not_matched_insert_all()
            // With the `id` index in play lance would patch columns instead,
            // which rewrites every row of each touched fragment.
            .use_index(false);
        merge
            .execute(Box::new(reader))
            .await
            .map_err(|e| crate::Error::Storage(format!("lance merge_insert: {e}")))?;
        // New / updated rows aren't in the FTS + vector indexes yet. Queries
        // scan them until the next index update picks them up.
        self.mark_search_indexes_dirty();
        Ok(())
    }

    /// OL FX1 — remove duplicate rows for one artifact id, keeping the
    /// newest (`indexed_at_unix`). Returns the number of surplus rows
    /// removed.
    ///
    /// Older binaries could leave two physical rows for one id (see
    /// [`last_wins_by_id`]); `doc_count` is a physical row count, so the
    /// corpus then served the artifact twice. Passage chunks key on
    /// `doc_id` and are left untouched. A clean table costs one narrow
    /// `id` scan.
    ///
    /// The newest row is never absent: only rows OLDER than it are deleted
    /// (`id = X AND indexed_at_unix < newest`), a single commit, so a reader
    /// or a crash never sees the id vanish and the kept row keeps its atlas
    /// coordinates and every other column in place. The one exception is an
    /// exact `indexed_at_unix` tie among the surviving rows (no column can
    /// then tell them apart): that residue is repaired by delete-then-add
    /// of one row, which is two commits — a reader can miss the id between
    /// them, a crash there loses the row until the next reconcile
    /// re-indexes the file (a non-file-backed artifact would not come
    /// back), and the re-add goes through [`Self::upsert_docs`], whose
    /// `Doc` carries no atlas coordinates, so they are recomputed on the
    /// next atlas pass. The originals are held in memory and restored if
    /// the re-add fails.
    pub async fn dedupe_docs(&self) -> Result<u64> {
        let stream = self
            .table
            .query()
            .select(Select::columns(&["id"]))
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance dedupe scan: {e}")))?;
        let batches: Vec<arrow::record_batch::RecordBatch> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance dedupe scan stream: {e}")))?;
        let mut seen = std::collections::HashSet::new();
        let mut dups = std::collections::BTreeSet::new();
        for batch in &batches {
            if let Some(col) = batch.column_by_name("id") {
                let arr = col.as_string::<i32>();
                for i in 0..batch.num_rows() {
                    let id = arr.value(i);
                    if !seen.insert(id.to_string()) {
                        dups.insert(id.to_string());
                    }
                }
            }
        }
        let mut removed = 0u64;
        for id in dups {
            if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                continue;
            }
            let rows = self.get_full_docs(std::slice::from_ref(&id)).await?;
            if rows.len() < 2 {
                continue;
            }
            let Some(newest) = rows.iter().map(|d| d.indexed_at_unix).max() else {
                continue;
            };
            // Older rows go in ONE delete; the newest is never touched.
            self.table
                .delete(&format!(
                    "{} AND indexed_at_unix < {newest}",
                    filter_eq("id", &id)
                ))
                .await
                .map_err(|e| crate::Error::Storage(format!("lance dedupe delete: {e}")))?;
            let older = rows.iter().filter(|d| d.indexed_at_unix < newest).count() as u64;
            removed += older;
            let tied: Vec<&Doc> = rows
                .iter()
                .filter(|d| d.indexed_at_unix == newest)
                .collect();
            if tied.len() < 2 {
                continue;
            }
            // Exact-tie residue: keep the later-scanned row.
            let keep = (*tied[tied.len() - 1]).clone();
            self.table
                .delete(&filter_eq("id", &id))
                .await
                .map_err(|e| crate::Error::Storage(format!("lance dedupe delete: {e}")))?;
            if let Err(e) = self.upsert_docs(std::slice::from_ref(&keep)).await {
                // Put the tied originals back so a failed repair loses nothing.
                for original in &tied {
                    let _ = self.add_raw_row(original).await;
                }
                return Err(e);
            }
            removed += tied.len() as u64 - 1;
        }
        if removed > 0 {
            self.mark_search_indexes_dirty();
        }
        Ok(removed)
    }

    async fn add_raw_row(&self, doc: &Doc) -> Result<()> {
        let batches = docs_to_batches(std::slice::from_ref(doc), self.dim)?;
        self.table
            .add(batches)
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance add: {e}")))?;
        Ok(())
    }

    /// Test-only: append rows verbatim with `table.add`, bypassing
    /// `upsert_docs`, to plant the duplicates older binaries left behind.
    #[cfg(test)]
    pub(crate) async fn plant_raw_rows_for_test(&self, docs: &[Doc]) {
        for d in docs {
            self.add_raw_row(d).await.unwrap();
        }
    }

    /// Test-only: `rows` documents and a vector index over them, then `parts`
    /// more, written one at a time and each given an index part of its own.
    /// Older builds left tables like that behind. The full-text indexes are
    /// current afterwards. See [`Self::doc_in_group_for_test`].
    #[cfg(test)]
    pub(crate) async fn plant_vector_segments_for_test(&self, rows: usize, parts: usize) {
        use lancedb::table::OptimizeOptions;
        let first: Vec<Doc> = (0..rows).map(Self::doc_in_group_for_test).collect();
        self.upsert_docs(&first).await.unwrap();
        self.table
            .create_index(
                &["embedding"],
                Index::IvfPq(IvfPqIndexBuilder::default().num_partitions(2)),
            )
            .execute()
            .await
            .unwrap();
        for i in rows..rows + parts {
            let doc = Self::doc_in_group_for_test(i);
            self.upsert_docs(&[doc]).await.unwrap();
            let one_more = OptimizeOptions::append().index_names(vec![VECTOR_INDEX_NAME.into()]);
            self.table
                .optimize(OptimizeAction::Index(one_more))
                .await
                .unwrap();
        }
        self.update_fts_index().await.unwrap();
        // The table came that way: nobody has asked for an update of its index.
        self.vector_needs_build
            .store(false, std::sync::atomic::Ordering::Relaxed);
    }

    /// Test-only: document `i`, 16 dimensions wide, in one of 32 groups far
    /// apart. The larger `i`, the further it is from the centre of its group.
    #[cfg(test)]
    pub(crate) fn doc_in_group_for_test(i: usize) -> Doc {
        let mut doc = Doc::placeholder(format!("v{i:04}"), format!("/tmp/v{i:04}.html"));
        doc.title = format!("Ballots number{i}");
        doc.embedding = Some(Self::group_centre_for_test(i % 32));
        if let Some(vector) = &mut doc.embedding {
            vector[15] += 0.001 * (i + 1) as f32;
        }
        doc
    }

    #[cfg(test)]
    pub(crate) fn group_centre_for_test(group: usize) -> Vec<f32> {
        (0..16)
            .map(|bit| if (group >> bit) & 1 == 1 { -1.0 } else { 1.0 })
            .collect()
    }

    /// Delete a single artifact by id.
    pub async fn delete_by_id(&self, id: &str) -> Result<()> {
        self.table
            .delete(&filter_eq("id", id))
            .await
            .map_err(|e| crate::Error::Storage(format!("lance delete: {e}")))?;
        self.mark_search_indexes_dirty();
        // SQ5 — cascade the doc's chunks.
        self.delete_chunks_for_doc(id).await;
        Ok(())
    }

    /// [`Self::delete_by_id`] for several artifacts, one commit per table.
    pub async fn delete_by_ids(&self, ids: &[String]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        self.table
            .delete(&filter_in("id", ids))
            .await
            .map_err(|e| crate::Error::Storage(format!("lance delete: {e}")))?;
        self.mark_search_indexes_dirty();
        let _ = self.chunk_table.delete(&filter_in("doc_id", ids)).await;
        self.mark_chunk_index_dirty();
        Ok(())
    }

    /// Delete every artifact whose `path` column matches. Used by
    /// `process_delete` on `watch.delete` — the file is gone, so there's
    /// no current content to derive an id from. The `watch.modify` path
    /// no longer needs this: since v0.7 the id is path-stable, so
    /// `upsert_docs`'s `merge_insert` re-indexes an edited file onto its
    /// existing row in one atomic step.
    pub async fn delete_by_path(&self, path: &str) -> Result<()> {
        // SQ5 — capture the ids at this path BEFORE deleting so we can
        // cascade their chunks (chunks key on doc_id, not path).
        let ids = self.ids_for_filter(&filter_eq("path", path)).await;
        self.table
            .delete(&filter_eq("path", path))
            .await
            .map_err(|e| crate::Error::Storage(format!("lance delete by path: {e}")))?;
        self.mark_search_indexes_dirty();
        for id in ids {
            self.delete_chunks_for_doc(&id).await;
        }
        Ok(())
    }

    /// Total row count.
    pub async fn count_rows(&self) -> Result<u64> {
        let n = self
            .table
            .count_rows(None)
            .await
            .map_err(|e| crate::Error::Storage(format!("lance count_rows: {e}")))?;
        Ok(n as u64)
    }

    /// Columns every ranked-search arm projects (bm25 / vector / hybrid /
    /// chunk-resolve). A superset of the slim search shape: it carries the
    /// rich gallery-card metadata so `?detail=full` can surface it in one
    /// round-trip (track F — the full search page), AND the memory-recall
    /// metas (`kb_salience` / `kb_decay` / `kb_supersedes` / `kb_session`)
    /// that recall reads off search hits (root invariant #10).
    /// `batches_to_summaries` decodes any unprojected column to `None`, so
    /// widening here is the only change needed to populate the rich fields;
    /// pinning all four arms to this one const keeps them in lock-step (a
    /// drifting arm would silently return empty rich fields for that mode —
    /// e.g. chunked kbs). Cost: ~16 extra narrow columns per candidate row,
    /// read off already-scanned fragments — negligible vs. kNN/FTS/embed.
    const SEARCH_PROJECTION: &'static [&'static str] = &[
        "id",
        "title",
        "path",
        "kb_category",
        "kb_status",
        "kb_severity",
        // body excerpt → `DocSummary.summary`; also the reranker's doc text.
        "body_text_excerpt",
        "mtime_unix",
        "indexed_at_unix",
        "created_unix",
        "word_count",
        "longread",
        "svg_count",
        "has_canvas",
        "has_form",
        "has_animation",
        "has_details",
        "has_math",
        "has_drag",
        "js_loc",
        "css_loc",
        "table_count",
        "code_block_count",
        "tags_csv",
        // memory-recall metas — recall re-rank reads these off search hits
        // (root invariant #10); must stay projected.
        "kb_salience",
        "kb_decay",
        "kb_supersedes",
        "kb_session",
        // RA4 — surfaced on recall hits as the memory's one-line gloss.
        "kb_summary",
        // MI-W3.3a / MI-W3.4 — surfaced on recall hits (display, never a
        // scoring input — see `RecallHit`, which carries neither field).
        "kb_memory_type",
        "kb_source",
        // CT-A1 (U3 parse-back) — highlight provenance, surfaced on recall
        // hits the same pass-through way as `kb_memory_type`/`kb_source`.
        "kb_author",
        "kb_source_kb",
        "kb_source_artifact",
        "kb_source_anchor",
    ];

    /// BM25 query over the FTS-indexed text columns. Returns top `limit`
    /// matches as `DocSummary`. Topic 11 v0.1: callers can also use
    /// `vector_query` (semantic) or `hybrid_query` (BM25 + vector via RRF).
    ///
    /// GC-D1 — `typo_tolerance` (default off; wired from `[kb.*.search]
    /// typo_tolerance`) is a FALLBACK, not a blanket rewrite: the exact
    /// query always runs first, unchanged; only when it comes back EMPTY
    /// does a second, fuzzy pass (max edit distance 1, [`Self::fuzzy_query`])
    /// run and supply the result instead. Bench evidence
    /// (docs/research/typo-tolerance-spike-2026-07.html) is why it's built
    /// this way and not as an always-on rewrite: fuzzing every term
    /// (including ones that already have an exact hit) floods the ranked
    /// set with weakly-related noise and measurably wrecks Recall@1/MRR
    /// even on well-formed, typo-free queries — a straight regression, not
    /// a wash. Gating on "the exact arm found nothing" keeps every
    /// already-working query (the overwhelming majority) byte-identical to
    /// `false`, and only spends the extra fuzzy round-trip on queries that
    /// would otherwise return nothing at all (kb's own "corpus-gap signal"
    /// territory — GC-B3 zero-hit tracking already treats this case as
    /// notable, not routine).
    ///
    /// `false` issues the exact same single query as before GC-D1 (byte-
    /// identical), so determinism (GC-B1, below) is untouched when off —
    /// and, by construction, whenever the exact arm finds anything at all
    /// with `true` too.
    ///
    /// GC-B1: lance's FTS scorer returns exactly-tied scores (common on
    /// short keyword queries, or docs sharing identical text) in physical
    /// scan order, which rides fragment layout and moves as fragments
    /// merge/compact — a determinism-audit finding (docs/research/
    /// search-determinism-settling-window-2026-07.html §3). `rank_sort`
    /// pins the tie-break to artifact id so the same corpus always returns
    /// the same order regardless of on-disk layout — true for both the
    /// exact and fuzzy query shapes below.
    pub async fn bm25_query(
        &self,
        q: &str,
        limit: u32,
        typo_tolerance: bool,
    ) -> Result<Vec<DocSummary>> {
        self.bm25_query_in(q, limit, typo_tolerance, RowFilter::All)
            .await
    }

    /// [`Self::bm25_query`] over the rows `rows` admits.
    pub async fn bm25_query_in(
        &self,
        q: &str,
        limit: u32,
        typo_tolerance: bool,
        rows: RowFilter,
    ) -> Result<Vec<DocSummary>> {
        let exact = self
            .run_fts_query(FullTextSearchQuery::new(q.into()), limit, rows.predicate())
            .await?;
        if typo_tolerance && exact.is_empty() {
            let fuzzy = self.fuzzy_query(q).await?;
            return self.run_fts_query(fuzzy, limit, rows.predicate()).await;
        }
        Ok(exact)
    }

    /// A query over the rows `rows` admits.
    fn rows_query(&self, rows: RowFilter) -> Query {
        self.filtered_query(rows.predicate())
    }

    fn filtered_query(&self, predicate: Option<String>) -> Query {
        let query = self.table.query();
        match predicate {
            Some(predicate) => query.only_if(predicate),
            None => query,
        }
    }

    /// Which row kinds the table holds. Each probe stops at its first match; a
    /// kind that is absent costs one scan of the category column.
    pub async fn row_kinds(&self) -> Result<RowKinds> {
        Ok(RowKinds {
            documents: self.has_row(RowFilter::Documents).await?,
            transcripts: self.has_row(RowFilter::Transcripts).await?,
        })
    }

    async fn has_row(&self, rows: RowFilter) -> Result<bool> {
        let stream = self
            .rows_query(rows)
            .select(Select::columns(&["id"]))
            .limit(1)
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance row kinds: {e}")))?;
        let batches: Vec<arrow::record_batch::RecordBatch> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;
        Ok(batches.iter().any(|b| b.num_rows() > 0))
    }

    /// Shared executor for [`Self::bm25_query`]'s exact and fuzzy arms —
    /// run the given FTS query, collect, and apply the same tie-break
    /// (GC-B1) either way.
    async fn run_fts_query(
        &self,
        query: FullTextSearchQuery,
        limit: u32,
        predicate: Option<String>,
    ) -> Result<Vec<DocSummary>> {
        let query = self.filtered_query(predicate).full_text_search(query);
        let stream = select_ranked(query, Self::SEARCH_PROJECTION, BM25_SCORE)
            .limit(limit as usize)
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance bm25 query: {e}")))?;

        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;

        let mut hits = batches_to_summaries(&batches, &self.decode_skips);
        rank_sort(&mut hits);
        Ok(hits)
    }

    /// GC-D1 — build the fuzzy (edit-distance-1) variant of `bm25_query`'s
    /// FTS query, across every `FTS_COLUMNS` entry that currently has a
    /// live FTS index built.
    ///
    /// A naive `FullTextSearchQuery::new_fuzzy(q, Some(1))` (column
    /// unset, letting lance auto-fill the indexed columns) turns out to
    /// silently revert to an EXACT match on any kb with more than one
    /// FTS-indexed column — title+body already qualifies. The auto-fill
    /// (`fill_fts_query_column`, triggered whenever a `MatchQuery`'s
    /// `column` is `None`) rebuilds a fresh `MatchQuery::new(..)` per
    /// column when there's more than one, which resets `fuzziness` to its
    /// exact-match default instead of cloning the caller's query — so the
    /// `with_fuzziness(Some(1))` we asked for never survives the fan-out.
    /// This method does that fan-out itself, setting fuzziness on each
    /// per-column leaf explicitly, over whichever columns the table
    /// currently reports as FTS-indexed (`list_indices`, the same source
    /// of truth lance's own auto-fill consults).
    ///
    /// Lance's flat scan of not-yet-indexed rows compares whole tokens and
    /// ignores fuzziness, so a typo reaches a new row only once the index
    /// update has run.
    async fn fuzzy_query(&self, q: &str) -> Result<FullTextSearchQuery> {
        let indexed: Vec<String> = self
            .table
            .list_indices()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance list_indices: {e}")))?
            .into_iter()
            .filter(|idx| idx.index_type == IndexType::FTS)
            .flat_map(|idx| idx.columns)
            .filter(|c| FTS_COLUMNS.contains(&c.as_str()))
            .collect();

        let fts_query = match indexed.len() {
            // No FTS index built yet — fall through with the same
            // column-less shape the exact-match arm would use; the
            // executor surfaces whatever empty-index behavior it already
            // does for that case.
            0 => FtsQuery::Match(MatchQuery::new(q.to_string()).with_fuzziness(Some(1))),
            1 => FtsQuery::Match(
                MatchQuery::new(q.to_string())
                    .with_fuzziness(Some(1))
                    .with_column(Some(indexed[0].clone())),
            ),
            _ => {
                let mut multi = MultiMatchQuery::try_new(q.to_string(), indexed)
                    .map_err(|e| crate::Error::Storage(format!("lance fuzzy multi-match: {e}")))?;
                multi.match_queries = multi
                    .match_queries
                    .into_iter()
                    .map(|m| m.with_fuzziness(Some(1)))
                    .collect();
                FtsQuery::MultiMatch(multi)
            }
        };
        Ok(FullTextSearchQuery::new_query(fts_query))
    }

    /// The rows with one of the words of `ask`, or with a word that is near one,
    /// best first. A look into the word list of the index that is there, and the
    /// text of at most `ask.limit` rows.
    ///
    /// A row the index does not cover yet is compared with the word itself only
    /// (see [`Self::fuzzy_query`]).
    pub async fn rows_with_word(&self, ask: &WordAsk) -> Result<Vec<WordRow>> {
        let fail = |e: &dyn std::fmt::Display| crate::Error::Storage(format!("lance word: {e}"));
        let indexed: Vec<String> = self
            .table
            .list_indices()
            .await
            .map_err(|e| fail(&e))?
            .into_iter()
            .filter(|idx| idx.index_type == IndexType::FTS)
            .flat_map(|idx| idx.columns)
            .collect();
        let columns = ask.place.columns();
        // The index compares the first BYTE, so it is asked for only where that
        // is a whole letter.
        let same_start = ask.same_start && ask.terms.starts_with(|c: char| c.is_ascii());
        // The index has only stems (`scaffold`), and lance compares a near word as
        // it was typed: `scafolding` is four letters away from it, its stem one.
        // Not for `Anywhere`, which says what a search finds.
        let mut terms = ask.terms.clone();
        if ask.letters > 0 && ask.place != WordIn::Anywhere {
            let stems = crate::boundary_search::Analyzer::new()?.query_terms(&ask.terms);
            let mut stems: Vec<String> = stems.into_iter().collect();
            stems.retain(|stem| ask.terms.split(' ').all(|t| t != stem));
            stems.sort_unstable();
            for stem in stems {
                terms.push(' ');
                terms.push_str(&stem);
            }
        }
        // Per column, for the reason given at `fuzzy_query`.
        let leaves: Vec<MatchQuery> = columns
            .iter()
            .filter(|c| indexed.iter().any(|i| i == *c))
            .map(|c| {
                MatchQuery::new(terms.clone())
                    .with_column(Some(c.to_string()))
                    .with_fuzziness(Some(ask.letters))
                    .with_prefix_length(u32::from(same_start))
            })
            .collect();
        if leaves.is_empty() {
            return Ok(Vec::new());
        }
        let query = FtsQuery::MultiMatch(MultiMatchQuery {
            match_queries: leaves,
        });
        let live = ask.live.then(|| {
            format!(
                "(kb_status IS NULL OR kb_status != '{}')",
                escape_literal(crate::memory::STATUS_FORGOTTEN)
            )
        });
        let predicate = [ask.rows.predicate(), live]
            .into_iter()
            .flatten()
            .reduce(|a, b| format!("{a} AND {b}"));
        let read = match ask.place {
            WordIn::Anywhere => &[][..],
            _ => columns,
        };
        let projection: Vec<&str> = std::iter::once("id").chain(read.iter().copied()).collect();
        let query = self
            .filtered_query(predicate)
            .full_text_search(FullTextSearchQuery::new_query(query));
        let stream = select_ranked(query, &projection, BM25_SCORE)
            .limit(ask.limit as usize)
            .execute()
            .await
            .map_err(|e| fail(&e))?;
        let batches: Vec<arrow::record_batch::RecordBatch> =
            stream.try_collect().await.map_err(|e| fail(&e))?;
        let mut rows = Vec::new();
        for batch in &batches {
            let Some([ids]) = required_strings(batch, ["id"], "rows_with_word", &self.decode_skips)
            else {
                continue;
            };
            let texts: Vec<_> = read
                .iter()
                .filter_map(|name| string_column(batch, name))
                .collect();
            for i in (0..batch.num_rows()).filter(|i| !ids.is_null(*i)) {
                let mut text = String::new();
                for column in texts.iter().filter(|c| !c.is_null(i)) {
                    text.push_str(crate::near_words::head(column.value(i)));
                    text.push('\n');
                }
                rows.push(WordRow {
                    id: ids.value(i).to_string(),
                    text,
                });
            }
        }
        Ok(rows)
    }

    /// GSEARCH — candidates for a search on a trust boundary, each with the
    /// indexed text it matched on, in the order the index ranks them.
    ///
    /// An EXACT match (no typo fallback) over the explicit column list
    /// [`crate::boundary_search::TEXT_COLUMNS`] (`title`, `body`) that currently
    /// has a live FTS index. `prompt`, `headings` and `code` are never queried
    /// and never read. Rows in a hidden category
    /// ([`crate::boundary_search::hidden_category_filter`]) are excluded by a
    /// predicate lance applies BEFORE the limit (lancedb's default is a
    /// prefilter; there is no `postfilter()` call here), so they cannot occupy
    /// the candidate window. The caller
    /// decides which candidates may be shown
    /// ([`crate::boundary_search::judge`]); this method only supplies them.
    /// The default match operator is "any term", so a candidate is a row that
    /// shares at least one term with the query.
    ///
    /// A row the index does not cover yet is a candidate too: lance scans it
    /// with the index's own analyzer and under the same predicate (see
    /// [`Self::ensure_fts_index`]).
    ///
    /// Separate from [`Self::bm25_query`] on purpose: the operator's search,
    /// memory recall and the CLI keep that method byte for byte.
    pub async fn boundary_candidates(
        &self,
        q: &str,
        limit: u32,
    ) -> Result<Vec<crate::boundary_search::BoundaryCandidate>> {
        use crate::boundary_search::{BoundaryCandidate, TEXT_COLUMNS};
        let indexed: Vec<String> = self
            .table
            .list_indices()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance list_indices: {e}")))?
            .into_iter()
            .filter(|idx| idx.index_type == IndexType::FTS)
            .flat_map(|idx| idx.columns)
            .collect();
        // Table order, so the query is stable; a column that has no index entry
        // (the caller's `ensure_fts_index` adds a missing one) is skipped, never
        // replaced by the column-less shape that would also search `prompt`.
        let columns: Vec<String> = TEXT_COLUMNS
            .iter()
            .filter(|c| indexed.iter().any(|i| i == **c))
            .map(|c| c.to_string())
            .collect();
        let fts_query = match columns.len() {
            0 => return Ok(Vec::new()),
            1 => FtsQuery::Match(
                MatchQuery::new(q.to_string()).with_column(Some(columns[0].clone())),
            ),
            _ => {
                FtsQuery::MultiMatch(MultiMatchQuery::try_new(q.to_string(), columns).map_err(
                    |e| crate::Error::Storage(format!("lance boundary multi-match: {e}")),
                )?)
            }
        };
        // `title` is already in the projection; `body` is the other text the
        // caller re-checks.
        let mut projection: Vec<&str> = Self::SEARCH_PROJECTION.to_vec();
        projection.push("body");
        let query = self
            .table
            .query()
            .full_text_search(FullTextSearchQuery::new_query(fts_query))
            .only_if(crate::boundary_search::hidden_category_filter());
        let stream = select_ranked(query, &projection, BM25_SCORE)
            .limit(limit as usize)
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance boundary query: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;

        // Text per id, decoded here rather than by position: a malformed batch
        // is skipped by `batches_to_summaries`, and a row whose text cannot be
        // read is dropped (it cannot be justified), never shown unchecked.
        let mut text: std::collections::HashMap<String, [String; 2]> =
            std::collections::HashMap::new();
        for batch in &batches {
            let Some([ids, title, body]) = required_strings(
                batch,
                ["id", "title", "body"],
                "boundary_candidates",
                &self.decode_skips,
            ) else {
                continue;
            };
            for i in 0..batch.num_rows() {
                if ids.is_null(i) {
                    continue;
                }
                let get = |a: &arrow::array::StringArray| {
                    if a.is_null(i) {
                        String::new()
                    } else {
                        a.value(i).to_string()
                    }
                };
                text.insert(ids.value(i).to_string(), [get(title), get(body)]);
            }
        }
        let mut hits = batches_to_summaries(&batches, &self.decode_skips);
        rank_sort(&mut hits);
        Ok(hits
            .into_iter()
            .filter_map(|summary| {
                let [title, body] = text.remove(&summary.id)?;
                Some(BoundaryCandidate {
                    summary,
                    title,
                    body,
                })
            })
            .collect())
    }

    /// Give the embedding column the vector index the table's size asks for:
    /// none on a small table, where a scan is exact and faster, and one IVF-PQ
    /// index in one part on a large one ([`VectorIndexState::upkeep`]).
    /// Idempotent.
    pub async fn update_vector_index(&self) -> Result<()> {
        self.keep_vector_index(
            &self.table,
            &self.vector_needs_build,
            &self.last_vector_build,
            &self.vector_build_count,
        )
        .await
    }

    /// [`Self::update_vector_index`] for either table, each with its own flag,
    /// spacing and count.
    async fn keep_vector_index(
        &self,
        table: &LanceTable,
        needs_build: &std::sync::atomic::AtomicBool,
        last_build: &std::sync::Mutex<Option<std::time::Instant>>,
        build_count: &std::sync::atomic::AtomicU64,
    ) -> Result<()> {
        use std::sync::atomic::Ordering;
        // Same gate and spacing as `update_fts_index`. Holding an update back
        // is safe: vector queries brute-force-scan the fragments the IVF-PQ
        // index doesn't cover.
        if !needs_build.load(Ordering::Relaxed) || !self.update_held_for(last_build).is_zero() {
            return Ok(());
        }
        let state = Self::vector_index_state(table).await?;
        match state.upkeep(self.vector_index_min_rows) {
            VectorUpkeep::Nothing => {}
            VectorUpkeep::Drop => Self::drop_vector_index(table, &state).await?,
            VectorUpkeep::Train(partitions) => {
                let index = IvfPqIndexBuilder::default().num_partitions(partitions);
                let name = state.name.as_deref().unwrap_or(VECTOR_INDEX_NAME);
                // Under the old name, so it takes the place of every part.
                let trained = table
                    .create_index(&["embedding"], Index::IvfPq(index))
                    .name(name.to_string())
                    .execute()
                    .await;
                match trained {
                    Ok(()) => {
                        build_count.fetch_add(1, Ordering::Relaxed);
                        *last_build.lock().unwrap_or_else(|e| e.into_inner()) =
                            Some(std::time::Instant::now());
                    }
                    // Too few vectors for an index, so none is worth keeping.
                    Err(e) if refuses_sparse_data(&e.to_string()) => {
                        Self::drop_vector_index(table, &state).await?;
                    }
                    Err(e) => {
                        return Err(crate::Error::Storage(format!(
                            "vector index of {}: {e}",
                            table.name()
                        )));
                    }
                }
            }
        }
        needs_build.store(false, Ordering::Relaxed);
        Ok(())
    }

    /// Remove the vector index `state` describes, every part in one commit.
    /// Queries then scan the vectors, which is exact.
    async fn drop_vector_index(table: &LanceTable, state: &VectorIndexState) -> Result<()> {
        let Some(name) = &state.name else {
            return Ok(());
        };
        table.drop_index(name).await.map_err(index_error)?;
        tracing::info!(
            table = table.name(),
            segments = state.segments,
            rows = state.rows,
            "vector index removed"
        );
        Ok(())
    }

    /// Remove a vector index that keeps a table from being compacted: one in
    /// several parts, or one the table is too small for.
    ///
    /// Lance joins only neighbouring fragments that the same index parts cover.
    /// Older builds added a part after each compaction, for just the fragment
    /// that compaction had written, so no two of those could ever be joined and
    /// the table came to hold one fragment and one part per pass. A large table
    /// gets its index back, in one part, from the next index update.
    async fn clear_vector_segments(&self, table: &LanceTable) -> Result<()> {
        let state = Self::vector_index_state(table).await?;
        if state.segments > 1 || state.upkeep(self.vector_index_min_rows) == VectorUpkeep::Drop {
            Self::drop_vector_index(table, &state).await?;
        }
        Ok(())
    }

    /// Retention window for the old-manifest prune step below.
    ///
    /// 24 hours (1440 minutes). The old policy — 5 minutes, paired with
    /// `delete_unverified: true` — treated the storage actor as the
    /// dataset's sole writer, so nothing else could be mid-transaction
    /// against these files. That is not safe: an in-flight `CreateIndex`
    /// / index rewrite writes data files before its transaction commits,
    /// and a compaction that prunes unverified files inside minutes
    /// unlinks them (lance-02 / lance-04). Lance's own
    /// `OptimizeAction::All` hardcodes 7 days and `delete_unverified:
    /// false` for this reason. 24 h is kb's default — a cheap accidental
    /// safety net; `kb backup` / `kb restore` is the documented rollback
    /// path. Tests that need deterministic reclaim call
    /// `compact_all_with_retention(0, true)` and are unchanged.
    pub(crate) const PRUNE_RETENTION_MINUTES: i64 = 24 * 60;

    /// Run compaction + a physical old-version reclaim.
    ///
    /// Production policy is [`Self::PRUNE_RETENTION_MINUTES`] (24 h) and
    /// `delete_unverified: false`. Fragment target is
    /// [`COMPACT_TARGET_ROWS_PER_FRAGMENT`] (2048), not lance's
    /// `1024 * 1024` default, which makes every kb fragment a permanent
    /// candidate.
    ///
    /// Why we need it: every `upsert_docs` is a `merge_insert` that
    /// commits a fresh manifest + a new data fragment. The indexer used to
    /// run one upsert per file (GC-B7 batches that — see
    /// `indexer::flush_prepared_batch`), so a corpus that's been reindexed
    /// a few times still accumulates fragments and stale manifest
    /// versions over time. Hybrid search then degrades from ~50 ms to many
    /// seconds because every query reads every fragment. The lance dataset
    /// docs call this out under "many small files hurt read perf";
    /// compaction is the official remediation for the fragments, and
    /// pruning is the remediation for the disk the stale versions leave
    /// behind (measured: 319 MB state for 1,619 docs, ~20x raw source,
    /// `old_versions_removed=0` every cycle under lance's own 7-day/
    /// unverified=false default).
    pub async fn compact_all(&self) -> Result<CompactStats> {
        self.compact_all_with_retention(Self::PRUNE_RETENTION_MINUTES, false)
            .await
    }

    /// Same as `compact_all` but with an explicit retention window +
    /// `delete_unverified` flag, so callers (and tests) can exercise the
    /// physical-reclaim path deterministically — production always goes
    /// through `compact_all`, which pins 24 h / `delete_unverified: false`.
    /// The zero-window + `delete_unverified: true` arguments tests pass
    /// are intentional and unchanged. The chunk table gets the same passes,
    /// best-effort. The index directories this supersedes stay on disk until
    /// [`Self::gc_orphan_index_dirs`]. Never runs
    /// concurrently with itself: the storage actor parks any other
    /// Lance-mutating message (`defers_during_maintenance`, `storage/actor.rs`)
    /// while a compaction is in flight, so at most one physical reclaim
    /// pass per compaction cycle.
    pub async fn compact_all_with_retention(
        &self,
        retention_minutes: i64,
        delete_unverified: bool,
    ) -> Result<CompactStats> {
        for table in [&self.table, &self.chunk_table] {
            if let Err(e) = self.clear_vector_segments(table).await {
                // Fewer fragments can be joined, nothing else.
                tracing::warn!(error = %e, table = table.name(), "old vector index not removed");
            }
        }
        let stats = Self::compact_table(&self.table, retention_minutes, delete_unverified).await?;
        // SQ5 — keep the chunk table compact too (best-effort; it
        // accumulates fragments per upsert just like the doc table).
        if let Err(e) =
            Self::compact_table(&self.chunk_table, retention_minutes, delete_unverified).await
        {
            tracing::debug!(error = %e, "compact_all: chunk table failed (non-fatal)");
        }
        // Lance moved the index entries along with the rows, so usually nothing
        // is behind. What is, a dropped vector index included, is left to the
        // next index update.
        if let Err(e) = self.mark_behind_from_disk().await {
            tracing::warn!(error = %e, "index state not read after a compaction");
        }
        Ok(stats)
    }

    /// Compact and prune one table. Separate `optimize` calls rather than
    /// `OptimizeAction::All`, which hardcodes lance's 7-day prune policy and its
    /// 1M-row fragment target; under that target every pass rewrites the whole
    /// table. It also ends with `OptimizeAction::Index`, which must stay out: it
    /// gives the fragment just written a vector index part of its own, and that
    /// fragment can then never be joined with another
    /// ([`Self::clear_vector_segments`]). The index update covers new rows.
    async fn compact_table(
        table: &LanceTable,
        retention_minutes: i64,
        delete_unverified: bool,
    ) -> Result<CompactStats> {
        let compaction = table
            .optimize(OptimizeAction::Compact {
                options: kb_compaction_options(),
                remap_options: None,
            })
            .await
            .map_err(|e| crate::Error::Storage(format!("lance compact: {e}")))?;
        let pruned = Self::prune_table(table, retention_minutes, delete_unverified).await?;
        let mut stats = CompactStats::from(compaction);
        stats.bytes_pruned = pruned.bytes_pruned;
        stats.old_versions_removed = pruned.old_versions_removed;
        Ok(stats)
    }

    /// Delete the versions of one table that are older than the window, and the
    /// files no other version uses.
    async fn prune_table(
        table: &LanceTable,
        retention_minutes: i64,
        delete_unverified: bool,
    ) -> Result<CompactStats> {
        table
            .optimize(OptimizeAction::Prune {
                older_than: Some(Duration::minutes(retention_minutes)),
                delete_unverified: Some(delete_unverified),
                error_if_tagged_old_versions: None,
            })
            .await
            .map(CompactStats::from)
            .map_err(|e| crate::Error::Storage(format!("lance prune: {e}")))
    }

    /// The prune half of [`Self::compact_all`] alone: no row moves and nothing
    /// is committed. For a corpus that is written to but never compacted, which
    /// otherwise keeps every version (see `PruneSchedule`, `storage/actor.rs`).
    ///
    /// Reads every manifest on disk. Must not run beside a read of an earlier
    /// version, whose files may be among the deleted ones.
    pub async fn prune_old_versions(&self, retention_minutes: i64) -> Result<CompactStats> {
        let stats = Self::prune_table(&self.table, retention_minutes, false).await?;
        if let Err(e) = Self::prune_table(&self.chunk_table, retention_minutes, false).await {
            tracing::debug!(error = %e, "prune: chunk table failed (non-fatal)");
        }
        Ok(stats)
    }

    /// Fix 3 — grace window for the orphan `_indices` GC below: a uuid dir
    /// younger than this is never deleted, so a just-finished (or still
    /// uploading) index build is never reaped even if a stale manifest read
    /// doesn't reference it yet. The storage actor is the dataset's sole
    /// writer (invariant #2), so an hour is far wider than any real lag.
    const INDEX_ORPHAN_GRACE_SECS: u64 = 60 * 60;

    /// Fix 3 — sweep orphaned `<table>.lance/_indices/<uuid>` dirs for BOTH
    /// tables (doc + chunk), using the production grace window. Lance's prune
    /// removes a superseded index dir only with the last version that names it,
    /// a day or more later, and until then they can outweigh the data.
    /// Best-effort: every failure is logged (WARN) and swallowed — the GC never
    /// fails its caller. Returns what was reclaimed (for the INFO log + tests).
    ///
    /// Not part of the passes that supersede an index: the age of a dir counts
    /// from when it was built, so an old one may still be open under a read
    /// that began before the pass committed. The storage actor calls this once
    /// those reads are done.
    pub async fn gc_orphan_index_dirs(&self) -> OrphanGcStats {
        self.gc_orphan_index_dirs_with_grace(Self::INDEX_ORPHAN_GRACE_SECS)
            .await
    }

    /// Same as [`gc_orphan_index_dirs`](Self::gc_orphan_index_dirs) but with
    /// an explicit grace window, so tests can exercise the delete path
    /// deterministically with `0` — the `compact_all_with_retention(0, true)`
    /// precedent.
    pub async fn gc_orphan_index_dirs_with_grace(&self, grace_secs: u64) -> OrphanGcStats {
        let mut total = OrphanGcStats::default();
        for (table, name) in [
            (&self.table, TABLE_NAME),
            (&self.chunk_table, CHUNK_TABLE_NAME),
        ] {
            let indices_dir = self
                .base_path
                .join(format!("{name}.lance"))
                .join("_indices");
            let stats = Self::gc_orphan_index_dirs_for(table, &indices_dir, grace_secs).await;
            total.dirs_removed += stats.dirs_removed;
            total.bytes_removed += stats.bytes_removed;
        }
        total
    }

    /// GC one table's `_indices` dir. The live set is the uuid of every index
    /// the dataset's CURRENT manifest references (`load_indices` — includes
    /// the system frag-reuse index); any uuid-shaped dir NOT in that set and
    /// older than the grace window is a superseded build lance forgot to
    /// reap. Anything else on disk (non-uuid names, files, un-ageable
    /// entries) is left strictly alone.
    async fn gc_orphan_index_dirs_for(
        table: &LanceTable,
        indices_dir: &Path,
        grace_secs: u64,
    ) -> OrphanGcStats {
        use lance::index::DatasetIndexExt;

        let mut stats = OrphanGcStats::default();
        let live: std::collections::HashSet<String> = {
            let Some(wrapper) = table.dataset() else {
                // Non-native (remote) table — never in kb, but don't GC blind.
                return stats;
            };
            match wrapper.get().await {
                Ok(dataset) => match dataset.load_indices().await {
                    // Lance leaves out an index it cannot read. Only a manifest
                    // without an index section says that there is none.
                    Ok(indices)
                        if indices.is_empty() && dataset.manifest().index_section.is_some() =>
                    {
                        return stats;
                    }
                    Ok(indices) => indices.iter().map(|m| m.uuid.to_string()).collect(),
                    Err(e) => {
                        tracing::warn!(error = %e, dir = %indices_dir.display(),
                            "orphan index GC: load_indices failed; skipping this table");
                        return stats;
                    }
                },
                Err(e) => {
                    tracing::warn!(error = %e, dir = %indices_dir.display(),
                        "orphan index GC: dataset handle failed; skipping this table");
                    return stats;
                }
            }
        };
        let Ok(entries) = std::fs::read_dir(indices_dir) else {
            return stats; // no _indices dir yet — nothing to do
        };
        let now = std::time::SystemTime::now();
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            if !is_uuid_dir_name(name) || live.contains(name) {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_dir() {
                continue;
            }
            let Ok(mtime) = meta.modified() else {
                continue; // can't age it — never delete blind
            };
            let age = now.duration_since(mtime).unwrap_or_default();
            if age < std::time::Duration::from_secs(grace_secs) {
                continue;
            }
            let bytes = dir_size_bytes(&entry.path());
            match std::fs::remove_dir_all(entry.path()) {
                Ok(()) => {
                    stats.dirs_removed += 1;
                    stats.bytes_removed += bytes;
                }
                Err(e) => {
                    tracing::warn!(error = %e, dir = %entry.path().display(),
                        "orphan index GC: remove failed (continuing)");
                }
            }
        }
        if stats.dirs_removed > 0 {
            tracing::info!(
                dir = %indices_dir.display(),
                dirs_removed = stats.dirs_removed,
                bytes_removed = stats.bytes_removed,
                "orphan index GC reclaimed superseded _indices dirs"
            );
        }
        stats
    }

    /// Cheap snapshot of dataset shape used by the auto-compact heuristics
    /// (startup and periodic). No row is scanned, and no manifest is read but
    /// the current one: the versions are counted by the names of their files.
    /// Listing them (`Table::list_versions`) opens every one, close to a
    /// gigabyte on a busy corpus, at each start.
    pub async fn dataset_stats(&self) -> Result<DatasetStats> {
        let stats = self
            .table
            .stats()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stats: {e}")))?;
        let versions = Self::snapshot(&self.table)
            .await?
            .count_versions()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance count_versions: {e}")))?;
        Ok(DatasetStats {
            rows: stats.num_rows as u64,
            fragments: stats.fragment_stats.num_fragments as u64,
            small_fragments: stats.fragment_stats.num_small_fragments as u64,
            indices: stats.num_indices as u64,
            versions,
        })
    }

    /// Vector-only semantic query — top-`limit` rows nearest to the query
    /// vector by lance's default distance (see [`cosine_similarity`]).
    /// Skips rows whose embedding column is null (v0.0.1 leftovers).
    pub async fn vector_query(&self, query_vec: &[f32], limit: u32) -> Result<Vec<DocSummary>> {
        self.vector_query_in(query_vec, limit, RowFilter::All).await
    }

    /// [`Self::vector_query`] over the rows `rows` admits.
    pub async fn vector_query_in(
        &self,
        query_vec: &[f32],
        limit: u32,
        rows: RowFilter,
    ) -> Result<Vec<DocSummary>> {
        // Guard the empty-corpus case: `nearest_to` on a zero-row table
        // panicked in an older lance (the brute-force path indexed
        // `batches[0]` with no batches present); not reproducible on the
        // pinned 0.27.2, so this is cheap defensive insurance. An empty
        // corpus has no hits anyway, and `count_rows` reads manifest
        // metadata (no scan), so the populated-path cost is negligible.
        if self.count_rows().await? == 0 {
            return Ok(Vec::new());
        }
        let query = self
            .rows_query(rows)
            .nearest_to(query_vec.to_vec())
            .map_err(|e| crate::Error::Storage(format!("lance nearest_to: {e}")))?;
        let stream = select_ranked(query, Self::SEARCH_PROJECTION, VECTOR_DISTANCE)
            .limit(limit as usize)
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance vector query: {e}")))?;

        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;

        // GC-B1 — same tie-break discipline as `bm25_query`: two rows at
        // an identical distance (duplicate/near-duplicate embeddings) must
        // not resolve via physical scan order.
        let mut hits = batches_to_summaries(&batches, &self.decode_skips);
        rank_sort(&mut hits);
        Ok(hits)
    }

    /// Hybrid query: BM25 over text columns + vector over the embedding
    /// column, fused via lancedb's RRF (k=60 default per topic 01 §Decisions).
    /// Both signals run; lancedb's reranker handles the merge.
    pub async fn hybrid_query(
        &self,
        q: &str,
        query_vec: &[f32],
        limit: u32,
    ) -> Result<Vec<DocSummary>> {
        self.hybrid_query_in(q, query_vec, limit, RowFilter::All)
            .await
    }

    /// [`Self::hybrid_query`] over the rows `rows` admits. Lance applies the
    /// prefilter to both arms.
    pub async fn hybrid_query_in(
        &self,
        q: &str,
        query_vec: &[f32],
        limit: u32,
        rows: RowFilter,
    ) -> Result<Vec<DocSummary>> {
        let found = self.hybrid_search(q, query_vec, limit, rows.predicate());
        Ok(found.await?.hits)
    }

    /// [`Self::hybrid_query_in`], or [`Self::bm25_query_in`] without a vector,
    /// over the rows of `ids` that `rows` admits. The ids are a prefilter, so
    /// no other row takes a place among the `limit`.
    pub async fn ranked_among(
        &self,
        q: &str,
        query_vec: Option<&[f32]>,
        limit: u32,
        rows: RowFilter,
        ids: &[String],
    ) -> Result<Vec<DocSummary>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let among = filter_in("id", ids);
        let predicate = Some(match rows.predicate() {
            Some(kind) => format!("{kind} AND {among}"),
            None => among,
        });
        match query_vec {
            Some(vec) => Ok(self.hybrid_search(q, vec, limit, predicate).await?.hits),
            None => {
                let query = FullTextSearchQuery::new(q.into());
                self.run_fts_query(query, limit, predicate).await
            }
        }
    }

    /// The rows a memory recall may use, best first. Same searches and scores
    /// as [`Self::hybrid_query_in`], [`Self::bm25_query_in`] and
    /// [`Self::list_docs_in`]; only the filter and the two signals are added.
    pub async fn recall_rows(
        &self,
        query: &RecallQuery,
        limit: u32,
        filter: &RecallFilter,
    ) -> Result<Vec<RecallRow>> {
        let predicate = Some(filter.predicate());
        let (hits, text_match) = match query {
            RecallQuery::Hybrid { q, query_vec } => {
                let found = self.hybrid_search(q, query_vec, limit, predicate).await?;
                let rows = found.hits.into_iter().map(|doc| RecallRow {
                    vector_distance: found.distances.get(&doc.id).copied(),
                    text_match: Some(found.text_ids.contains(&doc.id)),
                    doc,
                });
                return Ok(rows.collect());
            }
            RecallQuery::Keyword { q } => {
                let query = FullTextSearchQuery::new(q.clone());
                let hits = self.run_fts_query(query, limit, predicate).await?;
                (hits, Some(true))
            }
            RecallQuery::Newest => (self.list_docs_inner(limit, false, predicate).await?, None),
        };
        let rows = hits.into_iter().map(|doc| RecallRow {
            doc,
            vector_distance: None,
            text_match,
        });
        Ok(rows.collect())
    }

    async fn hybrid_search(
        &self,
        q: &str,
        query_vec: &[f32],
        limit: u32,
        predicate: Option<String>,
    ) -> Result<HybridHits> {
        // Same empty-corpus guard as `vector_query` — the hybrid path also
        // calls `nearest_to`, which has panicked on a zero-row table.
        if self.count_rows().await? == 0 {
            return Ok(HybridHits::default());
        }
        // The two searches run here and not as one lancedb hybrid query. That
        // one shares a projection between them, so neither can name its own
        // score column; it fails when only the text search matched; and when
        // neither matched it answers with a batch that lacks every column.
        let text = self
            .filtered_query(predicate.clone())
            .full_text_search(FullTextSearchQuery::new(q.into()));
        let text = select_ranked(text, Self::SEARCH_PROJECTION, BM25_SCORE)
            .limit(limit as usize)
            .with_row_id();
        let vector = self
            .filtered_query(predicate)
            .nearest_to(query_vec.to_vec())
            .map_err(|e| crate::Error::Storage(format!("lance hybrid nearest_to: {e}")))?;
        let vector = select_ranked(vector, Self::SEARCH_PROJECTION, VECTOR_DISTANCE)
            .limit(limit as usize)
            .with_row_id();
        // Boxed: two query plans are a large future to keep inline.
        let (text, vector) = futures::future::try_join(
            Box::pin(collect_hybrid_arm(text)),
            Box::pin(collect_hybrid_arm(vector)),
        )
        .await?;
        // The reranker keeps neither which search found a row nor its distance.
        let distances = distances_by_id(&vector);
        let text_ids = string_column(&text, "id")
            .map(|ids| ids.iter().flatten().map(str::to_string).collect())
            .unwrap_or_default();
        let fused = RRFReranker::default()
            .rerank_hybrid(q, vector, text)
            .await
            .map_err(|e| crate::Error::Storage(format!("lance hybrid rerank: {e}")))?;
        let fused = fused.slice(0, fused.num_rows().min(limit as usize));

        // GC-B1 — same tie-break as the two single-signal arms above; the
        // `rrf_fuse` (kb-core::fusion) tie-break relies on deterministic
        // arm order, so this arm must itself be canonical on ties.
        let mut hits = batches_to_summaries(&[fused], &self.decode_skips);
        rank_sort(&mut hits);
        Ok(HybridHits {
            hits,
            distances,
            text_ids,
        })
    }

    // ---- SQ5 — passage/chunk table -------------------------------------

    /// Replace a document's chunks: delete its existing chunk rows, then
    /// insert the new ones. Dirties ONLY the chunk-vector index (not the
    /// doc FTS/vector indexes) and never bumps the gallery generation —
    /// chunks are a search-only sidecar, invisible to the doc row-set
    /// (root invariant #15).
    pub async fn upsert_chunks(&self, doc_id: &str, chunks: &[ChunkDoc]) -> Result<()> {
        self.upsert_chunks_for_docs(&[doc_id.to_string()], chunks)
            .await
    }

    /// [`Self::upsert_chunks`] for several documents: `chunks` replaces every
    /// chunk of `doc_ids`.
    pub async fn upsert_chunks_for_docs(
        &self,
        doc_ids: &[String],
        chunks: &[ChunkDoc],
    ) -> Result<()> {
        if doc_ids.is_empty() {
            return Ok(());
        }
        self.chunk_table
            .delete(&filter_in("doc_id", doc_ids))
            .await
            .map_err(|e| crate::Error::Storage(format!("lance chunk delete: {e}")))?;
        if !chunks.is_empty() {
            // A plain append: the delete above took every row a merge could
            // match, and matching would join the whole table.
            self.chunk_table
                .add(chunks_to_batches(chunks, self.dim)?)
                .on_nan_vectors(NaNVectorBehavior::Keep)
                .execute()
                .await
                .map_err(|e| crate::Error::Storage(format!("lance chunk add: {e}")))?;
        }
        self.mark_chunk_index_dirty();
        Ok(())
    }

    /// Cascade helper: drop all chunks for a doc id (called on doc delete).
    /// Takes the RAW id and escapes internally via [`filter_eq`] — callers no
    /// longer pre-escape (a footgun the old `escaped_id` contract invited).
    async fn delete_chunks_for_doc(&self, doc_id: &str) {
        let _ = self.chunk_table.delete(&filter_eq("doc_id", doc_id)).await;
        self.mark_chunk_index_dirty();
    }

    /// Collect the `id`s matching a lance filter (for delete cascades).
    /// Best-effort: returns empty on any query error.
    async fn ids_for_filter(&self, filter: &str) -> Vec<String> {
        let Ok(stream) = self
            .table
            .query()
            .only_if(filter)
            .select(Select::columns(&["id"]))
            .execute()
            .await
        else {
            return Vec::new();
        };
        let batches: Vec<arrow::record_batch::RecordBatch> =
            stream.try_collect().await.unwrap_or_default();
        let mut ids = Vec::new();
        for batch in &batches {
            if let Some(col) = batch.column_by_name("id") {
                let arr = col.as_string::<i32>();
                for i in 0..batch.num_rows() {
                    ids.push(arr.value(i).to_string());
                }
            }
        }
        ids
    }

    /// [`Self::update_vector_index`] for the passage embeddings, with its OWN
    /// dirty flag so chunk writes never rebuild the doc index.
    pub async fn update_chunk_vector_index(&self) -> Result<()> {
        self.keep_vector_index(
            &self.chunk_table,
            &self.chunk_vector_needs_build,
            &self.last_chunk_vector_build,
            &self.chunk_vector_build_count,
        )
        .await
    }

    /// Number of real chunk-vector index rebuilds since open (observability).
    pub fn chunk_vector_rebuild_count(&self) -> u64 {
        self.chunk_vector_build_count
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Vector search over passage chunks, max-pooled to a per-document
    /// ranking — the SQ5 fix for whole-body embedding truncation. Over-fetch
    /// `over_fetch` chunks, keep the nearest chunk per doc, take the top
    /// `limit` docs, and resolve them to `DocSummary` (score =
    /// `1/(1+distance)`). Chunks whose doc no longer exists (path-delete
    /// orphans) drop at the resolve step. Empty table → empty (no panic).
    pub async fn chunk_vector_query(
        &self,
        query_vec: &[f32],
        over_fetch: u32,
        limit: u32,
    ) -> Result<Vec<DocSummary>> {
        if self
            .chunk_table
            .count_rows(None)
            .await
            .map_err(|e| crate::Error::Storage(format!("lance chunk count: {e}")))?
            == 0
        {
            return Ok(Vec::new());
        }
        let query = self
            .chunk_table
            .query()
            .nearest_to(query_vec.to_vec())
            .map_err(|e| crate::Error::Storage(format!("lance chunk nearest_to: {e}")))?;
        let stream = select_ranked(query, &["doc_id"], VECTOR_DISTANCE)
            .limit(over_fetch as usize)
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance chunk vector query: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance chunk stream: {e}")))?;

        // Max-pool: keep the best (min) distance per doc_id.
        let mut best: Vec<(String, f32)> = Vec::new();
        let mut pos: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for batch in &batches {
            // R1b — typed decode: a missing/drifted `doc_id` column used to
            // `.unwrap().as_string()`-panic on the storage-actor task. This fn
            // returns Result, so surface it as a storage error instead. The
            // same for the distance: without it every passage would rank equal.
            let dists = batch
                .column_by_name(VECTOR_DISTANCE)
                .and_then(|c| c.as_any().downcast_ref::<arrow::array::Float32Array>());
            let (Some(doc_ids), Some(dists)) = (string_column(batch, "doc_id"), dists) else {
                return Err(crate::Error::Storage(
                    "lance chunk_vector_query: `doc_id` or `_distance` column missing or of \
                     another type"
                        .into(),
                ));
            };
            for i in 0..batch.num_rows() {
                let id = doc_ids.value(i).to_string();
                let dist = dists.value(i);
                match pos.get(&id) {
                    Some(&p) => {
                        if dist < best[p].1 {
                            best[p].1 = dist;
                        }
                    }
                    None => {
                        pos.insert(id.clone(), best.len());
                        best.push((id, dist));
                    }
                }
            }
        }
        // GC-B1 — tie-break by doc id: two chunks landing at the exact
        // same pooled distance (duplicate passages) must not resolve via
        // the KNN stream's physical order, which is what decides which
        // survives `truncate` below.
        best.sort_by(|a, b| {
            a.1.partial_cmp(&b.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        best.truncate(limit as usize);
        if best.is_empty() {
            return Ok(Vec::new());
        }

        // Resolve winning doc_ids to DocSummary.
        let in_list = best
            .iter()
            .map(|(id, _)| format!("'{}'", escape_literal(id)))
            .collect::<Vec<_>>()
            .join(",");
        let stream = self
            .table
            .query()
            .only_if(format!("id IN ({in_list})"))
            .select(Select::columns(Self::SEARCH_PROJECTION))
            .limit(best.len())
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance chunk resolve: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance chunk resolve stream: {e}")))?;
        let mut summaries = batches_to_summaries(&batches, &self.decode_skips);

        // Order by chunk rank; set score = 1/(1+best_distance).
        let order: std::collections::HashMap<&str, (usize, f32)> = best
            .iter()
            .enumerate()
            .map(|(rank, (id, dist))| (id.as_str(), (rank, *dist)))
            .collect();
        summaries.sort_by_key(|s| {
            order
                .get(s.id.as_str())
                .map(|(r, _)| *r)
                .unwrap_or(usize::MAX)
        });
        for s in &mut summaries {
            if let Some((_, dist)) = order.get(s.id.as_str()) {
                s.score = Some(1.0 / (1.0 + dist));
            }
        }
        Ok(summaries)
    }

    /// Look up a single doc by exact id. Returns `Ok(None)` if no row
    /// matches. Used by the `/api/kb/{kb}/docs/{id}` endpoint and by the
    /// artifact subdomain handler when the host id is a content hash
    /// rather than a file stem.
    pub async fn get_by_id(&self, id: &str) -> Result<Option<DocSummary>> {
        // Lance SQL filter — `id = '<hex>'`. Hex is alphanumeric so no
        // escaping needed; we still reject anything non-alnum to be safe.
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Ok(None);
        }
        let stream = self
            .table
            .query()
            .only_if(format!("id = '{id}'"))
            .select(Select::columns(&[
                "id",
                "title",
                "path",
                "kb_category",
                "kb_status",
                "kb_severity",
                // AS — origin session id, so artifact→sessions can flag the
                // session the artifact was born in (`authored`). Opt-in column;
                // `batches_to_summaries` leaves it `None` when not selected.
                "kb_session",
                "kb_summary",
                "mtime_unix",
                "indexed_at_unix",
                "body_text_excerpt",
                "svg_count",
                "has_canvas",
                "has_form",
                "has_animation",
                "has_details",
                "has_math",
                "has_drag",
                "js_loc",
                "css_loc",
                "table_count",
                "code_block_count",
                "word_count",
                "longread",
                "tags_csv",
                "created_unix",
                "task_done",
                "task_total",
            ]))
            .limit(1)
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance get_by_id: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;
        Ok(batches_to_summaries(&batches, &self.decode_skips)
            .into_iter()
            .next())
    }

    const FULL_DOC_COLUMNS: &'static [&'static str] = &[
        "id",
        "path",
        "title",
        "body",
        "headings",
        "code",
        "prompt",
        "body_text_excerpt",
        "embedding",
        "kb_category",
        "prompt_size_bytes",
        "size_kb",
        "js_loc",
        "css_loc",
        "svg_count",
        "has_svg",
        "has_form",
        "has_canvas",
        "has_animation",
        "has_details",
        "has_script",
        "has_drag",
        "has_math",
        "mtime_unix",
        "indexed_at_unix",
        "table_count",
        "code_block_count",
        "word_count",
        "longread",
        "tags_csv",
        "kb_status",
        "kb_severity",
        "kb_salience",
        "kb_decay",
        "kb_supersedes",
        "kb_session",
        "created_unix",
        "content_hash",
        "task_done",
        "task_total",
        "kb_summary",
        "kb_memory_type",
        "kb_source",
        "kb_author",
        "kb_source_kb",
        "kb_source_artifact",
        "kb_source_anchor",
    ];

    /// F3a — load the full [`Doc`] row for relocate (id rekey): every column
    /// that `docs_to_batches` writes, including the embedding vector and
    /// body/code/prompt text. Returns `Ok(None)` when the id is absent.
    /// Atlas coordinates live in separate `add_columns` fields and are NOT
    /// part of [`Doc`] — a relocate leaves them behind on the old id (atlas
    /// recomputes). Chunks are a sibling table; use
    /// [`Self::list_chunks_for_doc`].
    pub async fn get_full_doc(&self, id: &str) -> Result<Option<Doc>> {
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Ok(None);
        }
        let cols = Self::FULL_DOC_COLUMNS;
        let stream = self
            .table
            .query()
            .only_if(format!("id = '{id}'"))
            .select(Select::columns(cols))
            .limit(1)
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance get_full_doc: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance get_full_doc stream: {e}")))?;
        Ok(batch_to_full_docs(&batches).into_iter().next())
    }

    /// Every physical row for `ids` (no limit), same projection as
    /// [`get_full_doc`](Self::get_full_doc). An id stored twice comes back
    /// twice, which [`dedupe_docs`](Self::dedupe_docs) relies on.
    pub async fn get_full_docs(&self, ids: &[String]) -> Result<Vec<Doc>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let cols = Self::FULL_DOC_COLUMNS;
        let stream = self
            .table
            .query()
            .only_if(filter_in("id", ids))
            .select(Select::columns(cols))
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance get_full_docs: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance get_full_docs stream: {e}")))?;
        Ok(batch_to_full_docs(&batches))
    }

    /// F3a — every passage chunk for `doc_id`, including stored embeddings.
    /// Empty when the doc has no chunks (never chunk-indexed, or already
    /// re-keyed away). Used by relocate to re-derive `chunk_id =
    /// "{new_id}#{idx}"` without re-embedding.
    pub async fn list_chunks_for_doc(&self, doc_id: &str) -> Result<Vec<ChunkDoc>> {
        self.list_chunks_for_docs(&[doc_id.to_string()]).await
    }

    /// [`Self::list_chunks_for_doc`] for several documents, in one scan.
    pub async fn list_chunks_for_docs(&self, doc_ids: &[String]) -> Result<Vec<ChunkDoc>> {
        if doc_ids.is_empty() {
            return Ok(Vec::new());
        }
        let stream = self
            .chunk_table
            .query()
            .only_if(filter_in("doc_id", doc_ids))
            .select(Select::columns(&[
                "chunk_id",
                "doc_id",
                "chunk_idx",
                "text",
                "embedding",
            ]))
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance list_chunks_for_doc: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance list_chunks stream: {e}")))?;
        Ok(batches_to_chunk_docs(&batches))
    }

    /// Batch variant of [`get_by_id`](Self::get_by_id): resolve many exact ids
    /// in a single `id IN (…)` scan instead of one round-trip per id. Returns
    /// the matched summaries in unspecified order (the caller keys them by
    /// `id`); ids that don't exist are simply absent. Used by the fleet inbox
    /// to resolve title/source-path for every commented artifact in one query
    /// — and (W2.3a) by the true-neighbors route to resolve a small
    /// (≤`SIMILAR_MAX_LIMIT`) neighbor id set's title/path/atlas coords in
    /// one round-trip. `atlas_x`/`atlas_y`/`atlas_cluster` are included in
    /// the projection (unlike `get_by_id`'s single-doc twin) so that route
    /// never needs a second, full-corpus `list_docs_with_atlas` scan just to
    /// find three columns for a handful of ids; the three extra narrow
    /// columns are negligible for every other caller (same reasoning as
    /// `SEARCH_PROJECTION`'s memory-recall metas above).
    pub async fn get_by_ids(&self, ids: &[String]) -> Result<Vec<DocSummary>> {
        // Same defensive id shape as get_by_id (hex/stem ids are alnum or '-').
        let in_list = ids
            .iter()
            .filter(|id| {
                !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            })
            .map(|id| format!("'{id}'"))
            .collect::<Vec<_>>()
            .join(",");
        if in_list.is_empty() {
            return Ok(Vec::new());
        }
        let stream = self
            .table
            .query()
            .only_if(format!("id IN ({in_list})"))
            .select(Select::columns(&[
                "id",
                "title",
                "path",
                "kb_category",
                "kb_status",
                "kb_severity",
                "kb_session",
                "kb_summary",
                "mtime_unix",
                "indexed_at_unix",
                "body_text_excerpt",
                "svg_count",
                "has_canvas",
                "has_form",
                "has_animation",
                "has_details",
                "has_math",
                "has_drag",
                "js_loc",
                "css_loc",
                "table_count",
                "code_block_count",
                "word_count",
                "longread",
                "tags_csv",
                "created_unix",
                "task_done",
                "task_total",
                "atlas_x",
                "atlas_y",
                "atlas_cluster",
            ]))
            .limit(ids.len())
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance get_by_ids: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance get_by_ids collect: {e}")))?;
        Ok(batches_to_summaries(&batches, &self.decode_skips))
    }

    /// Q-track (board B1) — batch FULL-body lookup for the search route's
    /// match-context snippet extraction. Unlike `get_by_ids` (which
    /// projects `body_text_excerpt`, capped ~400 chars — `DocSummary::
    /// summary`), this projects the raw `body` column so the snippet
    /// extractor can find a match anywhere in the document, not just its
    /// opening excerpt. Same id-allowlist defense as `get_by_ids` (ids
    /// outside `[A-Za-z0-9-]` are dropped from the IN-list rather than
    /// escaped — a deliberate allowlist, see `escape_literal`'s doc
    /// comment). Returns `(id, body)` pairs in unspecified order; ids that
    /// don't exist (or fail the allowlist) are simply absent — never an
    /// error, so one bad id can't fail the whole page's snippet pass.
    pub async fn get_bodies_by_ids(&self, ids: &[String]) -> Result<Vec<(String, String)>> {
        let in_list = ids
            .iter()
            .filter(|id| {
                !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            })
            .map(|id| format!("'{id}'"))
            .collect::<Vec<_>>()
            .join(",");
        if in_list.is_empty() {
            return Ok(Vec::new());
        }
        let stream = self
            .table
            .query()
            .only_if(format!("id IN ({in_list})"))
            .select(Select::columns(&["id", "body"]))
            .limit(ids.len())
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance get_bodies_by_ids: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;
        let mut out = Vec::new();
        for batch in &batches {
            let (Some(id_col), Some(body_col)) =
                (batch.column_by_name("id"), batch.column_by_name("body"))
            else {
                continue;
            };
            let ids_arr = id_col.as_string::<i32>();
            let bodies_arr = body_col.as_string::<i32>();
            for i in 0..batch.num_rows() {
                if ids_arr.is_null(i) || bodies_arr.is_null(i) {
                    continue;
                }
                out.push((
                    ids_arr.value(i).to_string(),
                    bodies_arr.value(i).to_string(),
                ));
            }
        }
        Ok(out)
    }

    /// W2.3a — fetch just the embedding vector for one id. Mirrors
    /// `get_by_id`'s shape (same defensive id allowlist, same `only_if("id =
    /// '<id>'")` scan) but projects `["id", "embedding"]` instead of the slim
    /// summary columns: the true-neighbors route's seed vector never needs
    /// the doc's other fields. Returns `Ok(None)` both when the id doesn't
    /// exist AND when the row's embedding column is null (never indexed with
    /// one, or a v0.0.1-era row) — the caller can't distinguish the two from
    /// this fn alone, which is fine, since both mean "no seed vector to
    /// query with" (`routes::atlas::similar` renders that as an honest
    /// `{neighbors: [], reason: "no-embedding"}`, not a 404).
    pub async fn embedding_by_id(&self, id: &str) -> Result<Option<Vec<f32>>> {
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Ok(None);
        }
        let stream = self
            .table
            .query()
            .only_if(format!("id = '{id}'"))
            .select(Select::columns(&["id", "embedding"]))
            .limit(1)
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance embedding_by_id: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance embedding_by_id stream: {e}")))?;
        Ok(batches_to_embeddings(&batches, &self.decode_skips)
            .into_iter()
            .next()
            .map(|(_, v)| v))
    }

    /// W2.3a — batch variant of [`embedding_by_id`](Self::embedding_by_id):
    /// resolve many ids' embedding vectors in one bounded `id IN (…)` scan
    /// (mirrors [`get_bodies_by_ids`](Self::get_bodies_by_ids)'s shape). Used
    /// by the true-neighbors route to fetch the handful of neighbor vectors
    /// (`limit`, capped small — never a corpus-wide pull like
    /// `list_embeddings`) it needs for an in-route cosine computation —
    /// lance's own `_distance` is never decoded onto the wire (see
    /// `vector_query`'s doc comment). Same allowlist-drop-not-escape
    /// discipline as `get_by_ids`; ids that don't exist (or have a null
    /// embedding) are simply absent.
    pub async fn embeddings_by_ids(&self, ids: &[String]) -> Result<Vec<EmbeddingPair>> {
        let in_list = ids
            .iter()
            .filter(|id| {
                !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            })
            .map(|id| format!("'{id}'"))
            .collect::<Vec<_>>()
            .join(",");
        if in_list.is_empty() {
            return Ok(Vec::new());
        }
        let stream = self
            .table
            .query()
            .only_if(format!("id IN ({in_list})"))
            .select(Select::columns(&["id", "embedding"]))
            .limit(ids.len())
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance embeddings_by_ids: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance embeddings_by_ids collect: {e}")))?;
        Ok(batches_to_embeddings(&batches, &self.decode_skips))
    }

    /// W2.11 — fetch just the stored generation prompt + its (index-time,
    /// 8 KiB-)capped byte size for one id. Mirrors `embedding_by_id`'s shape
    /// (same defensive id allowlist, same `only_if("id = '<id>'")` scan) but
    /// projects `["id", "prompt", "prompt_size_bytes"]` — the prompt-browse
    /// route (`GET /api/kb/{kb}/artifacts/{id}/prompt`) needs nothing else.
    /// Returns `Ok(None)` both when the id doesn't exist AND when the row's
    /// `prompt` column is null (no `<template id="kb-prompt">` in the
    /// source) — same "can't distinguish, and that's fine" contract as
    /// `embedding_by_id`: the caller (`kb_server::routes::prompt::get`) runs
    /// its own `get_by_id` existence check first (for the 404 case), so by
    /// the time this is called a `None` unambiguously means "no prompt to
    /// show" rather than "unknown id".
    pub async fn prompt_by_id(&self, id: &str) -> Result<Option<(String, u32)>> {
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Ok(None);
        }
        let stream = self
            .table
            .query()
            .only_if(format!("id = '{id}'"))
            .select(Select::columns(&["id", "prompt", "prompt_size_bytes"]))
            .limit(1)
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance prompt_by_id: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance prompt_by_id stream: {e}")))?;
        for batch in &batches {
            let (Some(prompt_col), Some(size_col)) = (
                batch.column_by_name("prompt"),
                batch.column_by_name("prompt_size_bytes"),
            ) else {
                continue;
            };
            let prompts = prompt_col.as_string::<i32>();
            let Some(sizes) = size_col
                .as_any()
                .downcast_ref::<arrow::array::UInt32Array>()
            else {
                continue;
            };
            for i in 0..batch.num_rows() {
                if prompts.is_null(i) {
                    continue;
                }
                return Ok(Some((prompts.value(i).to_string(), sizes.value(i))));
            }
        }
        Ok(None)
    }

    /// Look up a single doc by exact `path` (the absolute file path the
    /// indexer stored at upsert time — see `indexer.rs` where
    /// `path.to_string_lossy()` populates the row). Returns `Ok(None)`
    /// if no row matches. Used by the artifact subdomain handler's
    /// cross-artifact relative-link fallback: when a sub-path on
    /// `<id>.artifacts.localhost/<rel>` canonicalises to a file under
    /// the kb's source root, this lookup decides whether that file is
    /// itself an indexed artifact (→ trampoline) or a raw asset (→ 404).
    pub async fn get_by_source_path(&self, path: &str) -> Result<Option<DocSummary>> {
        if path.is_empty() {
            return Ok(None);
        }
        // `filter_eq` builds `path = 'literal'`, doubling embedded
        // apostrophes. Path strings may contain spaces and unicode —
        // Lance treats those as literal bytes inside the quoted form.
        let stream = self
            .table
            .query()
            .only_if(filter_eq("path", path))
            .select(Select::columns(&[
                "id",
                "title",
                "path",
                "kb_category",
                "kb_status",
                "kb_severity",
                "mtime_unix",
                "indexed_at_unix",
                "body_text_excerpt",
                "svg_count",
                "has_canvas",
                "has_form",
                "has_animation",
                "has_details",
                "has_math",
                "has_drag",
                "js_loc",
                "css_loc",
                "table_count",
                "code_block_count",
                "word_count",
                "longread",
                "tags_csv",
                "created_unix",
                "task_done",
                "task_total",
                "kb_summary",
            ]))
            .limit(1)
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance get_by_source_path: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;
        Ok(batches_to_summaries(&batches, &self.decode_skips)
            .into_iter()
            .next())
    }

    /// Batch variant of [`get_by_source_path`](Self::get_by_source_path):
    /// resolve many exact stored paths in one `path IN (…)` scan instead of
    /// one actor round-trip per path (the `path` column carries a scalar
    /// BTree index, so each stays a seek). Returns matched summaries in
    /// unspecified order (callers key them by `path`); paths with no row
    /// are simply absent. Used by the edge-record enrichment hook to
    /// resolve a hub page's relative hrefs in one query.
    pub async fn get_by_source_paths(&self, paths: &[String]) -> Result<Vec<DocSummary>> {
        // Same escaping as get_by_source_path: double embedded apostrophes;
        // spaces/unicode are literal bytes inside the quoted form.
        let in_list = paths
            .iter()
            .filter(|p| !p.is_empty())
            .map(|p| format!("'{}'", escape_literal(p)))
            .collect::<Vec<_>>()
            .join(",");
        if in_list.is_empty() {
            return Ok(Vec::new());
        }
        let stream = self
            .table
            .query()
            .only_if(format!("path IN ({in_list})"))
            .select(Select::columns(&[
                "id",
                "title",
                "path",
                "kb_category",
                "kb_status",
                "kb_severity",
                "mtime_unix",
                "indexed_at_unix",
                "body_text_excerpt",
                "svg_count",
                "has_canvas",
                "has_form",
                "has_animation",
                "has_details",
                "has_math",
                "has_drag",
                "js_loc",
                "css_loc",
                "table_count",
                "code_block_count",
                "word_count",
                "longread",
                "tags_csv",
                "created_unix",
                "task_done",
                "task_total",
                "kb_summary",
            ]))
            .limit(paths.len())
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance get_by_source_paths: {e}")))?;
        let batches: Vec<_> = stream.try_collect().await.map_err(|e| {
            crate::Error::Storage(format!("lance get_by_source_paths collect: {e}"))
        })?;
        Ok(batches_to_summaries(&batches, &self.decode_skips))
    }

    /// Every doc whose stored path ends with `/<suffix>`: a bare filename or a
    /// segment-aligned path tail, never part of a segment (`atlas.html` does
    /// not match `subatlas.html`). Most recently indexed first, id tiebreak.
    /// The predicate runs over ALL rows, so an empty result means no doc has
    /// that name and two rows mean it is ambiguous. `ends_with` rather than
    /// `LIKE`, where `_` and `%` in a filename are wildcards. Slim summaries:
    /// only id, title, path, category and `indexed_at_unix` are filled. Used by
    /// the `/lookup` filename arm.
    pub async fn list_docs_by_path_suffix(&self, suffix: &str) -> Result<Vec<DocSummary>> {
        if suffix.is_empty() {
            return Ok(Vec::new());
        }
        let stream = self
            .table
            .query()
            .only_if(format!("ends_with(path, '/{}')", escape_literal(suffix)))
            .select(Select::columns(&[
                "id",
                "title",
                "path",
                "kb_category",
                "indexed_at_unix",
            ]))
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance list_docs_by_path_suffix: {e}")))?;
        let batches: Vec<_> = stream.try_collect().await.map_err(|e| {
            crate::Error::Storage(format!("lance list_docs_by_path_suffix collect: {e}"))
        })?;
        let mut docs = batches_to_summaries(&batches, &self.decode_skips);
        docs.sort_by(|a, b| {
            b.indexed_at_unix
                .cmp(&a.indexed_at_unix)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(docs)
    }

    /// Every doc whose stored path starts with `dir`, taken literally: end it
    /// with `/`, or a sibling folder sharing the name matches too. An empty
    /// `dir` matches nothing. `starts_with` rather than `LIKE`, for the reason
    /// in [`Self::list_docs_by_path_suffix`]; the `path` index answers it. In no
    /// particular order. Only id, title, path, category, `mtime_unix` and
    /// `kb_session` are filled.
    pub async fn list_docs_by_path_prefix(&self, dir: &str) -> Result<Vec<DocSummary>> {
        if dir.is_empty() {
            return Ok(Vec::new());
        }
        let stream = self
            .table
            .query()
            .only_if(format!("starts_with(path, '{}')", escape_literal(dir)))
            .select(Select::columns(&[
                "id",
                "title",
                "path",
                "kb_category",
                "mtime_unix",
                "kb_session",
            ]))
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance list_docs_by_path_prefix: {e}")))?;
        let batches: Vec<_> = stream.try_collect().await.map_err(|e| {
            crate::Error::Storage(format!("lance list_docs_by_path_prefix collect: {e}"))
        })?;
        Ok(batches_to_summaries(&batches, &self.decode_skips))
    }

    /// `(id, path, title)` of every doc, in the order of [`Self::list_docs`]:
    /// a wikilink resolves to the first match, so the order decides the target.
    pub async fn list_link_names(&self) -> Result<Vec<(String, String, String)>> {
        use arrow::array::Int64Array;
        let stream = self
            .table
            .query()
            .select(Select::columns(&["id", "path", "title", "indexed_at_unix"]))
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance list_link_names: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;
        let mut rows = Vec::new();
        for batch in &batches {
            let Some([ids, paths, titles]) = required_strings(
                batch,
                ["id", "path", "title"],
                "list_link_names",
                &self.decode_skips,
            ) else {
                continue;
            };
            let indexed_at = batch
                .column_by_name("indexed_at_unix")
                .and_then(|c| c.as_any().downcast_ref::<Int64Array>());
            for i in 0..batch.num_rows() {
                let at = indexed_at
                    .filter(|a| !a.is_null(i))
                    .map_or(i64::MIN, |a| a.value(i));
                rows.push((
                    at,
                    (
                        ids.value(i).to_string(),
                        paths.value(i).to_string(),
                        titles.value(i).to_string(),
                    ),
                ));
            }
        }
        rows.sort_by(|(at_a, a), (at_b, b)| at_b.cmp(at_a).then_with(|| a.0.cmp(&b.0)));
        Ok(rows.into_iter().map(|(_, names)| names).collect())
    }

    /// Unfiltered scan returning up to `limit` doc summaries. Used by the
    /// SPA gallery's catch-all view (no search query, just enumerate).
    /// Lance has no offset on `query()` in 4.0.0, so pagination is "fetch
    /// up to N at once" — v0.1 caps at a few hundred which is enough for
    /// typical kbs. Larger corpora should use search.
    ///
    /// v0.3: defaults to NOT include atlas coords (saves response bytes
    /// + scan effort). Use `list_docs_with_atlas` to opt in.
    pub async fn list_docs(&self, limit: u32) -> Result<Vec<DocSummary>> {
        self.list_docs_in(limit, RowFilter::All).await
    }

    /// [`Self::list_docs`] over the rows `rows` admits.
    pub async fn list_docs_in(&self, limit: u32, rows: RowFilter) -> Result<Vec<DocSummary>> {
        self.list_docs_inner(limit, false, rows.predicate()).await
    }

    /// v0.3: same as `list_docs` but also reads the atlas_x/atlas_y/
    /// atlas_cluster columns. Used by `?include=atlas` on the docs route.
    pub async fn list_docs_with_atlas(&self, limit: u32) -> Result<Vec<DocSummary>> {
        self.list_docs_inner(limit, true, None).await
    }

    async fn list_docs_inner(
        &self,
        limit: u32,
        include_atlas: bool,
        predicate: Option<String>,
    ) -> Result<Vec<DocSummary>> {
        // v0.6 B1: every list_docs query carries the card-feeding fields
        // so the SPA gallery doesn't need a second round-trip per doc.
        // The columns are all present in the existing schema; this is
        // a SELECT widening, not a migration.
        let mut cols: Vec<&str> = vec![
            "id",
            "title",
            "path",
            "kb_category",
            "kb_status",
            "kb_severity",
            "mtime_unix",
            "indexed_at_unix",
            "body_text_excerpt",
            "svg_count",
            "has_canvas",
            "has_form",
            "has_animation",
            "has_details",
            "has_math",
            "has_drag",
            "js_loc",
            "css_loc",
            "table_count",
            "code_block_count",
            "word_count",
            "longread",
            "tags_csv",
            // v0.9 M7 — memory metas, so the recall endpoint's empty-query
            // timeline path (which uses list_docs) carries real salience /
            // decay instead of defaulting. Harmless for the gallery.
            "kb_salience",
            "kb_decay",
            "kb_supersedes",
            // v0.14 S1 — origin session id, used by
            // `/api/sessions/{sid}/memories` to filter the recall stream.
            "kb_session",
            // RA4 — one-line summary for the recall empty-query timeline.
            "kb_summary",
            // MI-W3.3a / MI-W3.4 — surfaced on census + the empty-query
            // recall timeline.
            "kb_memory_type",
            "kb_source",
            // CT-A1 (U3 parse-back) — surfaced on census + the empty-query
            // recall timeline, same as `kb_memory_type`/`kb_source` above.
            "kb_author",
            "kb_source_kb",
            "kb_source_artifact",
            "kb_source_anchor",
            // v0.15 — filesystem btime, used by the gallery's "created"
            // sort. Cheap to carry; NULL on rows indexed before v0.15.
            "created_unix",
            // N-track — task-list progress (NULL on non-task artifacts /
            // rows indexed before v17); the notes views read these.
            "task_done",
            "task_total",
        ];
        if include_atlas {
            cols.extend_from_slice(&["atlas_x", "atlas_y", "atlas_cluster"]);
        }
        // Fetch the full slim projection (no embeddings, no body), then
        // sort by `indexed_at_unix DESC` in memory before truncating to
        // `limit`. Lance's `Query::limit` returns rows in arbitrary
        // storage order, which made the dropped tail nondeterministic —
        // entire folders could vanish from the SPA gallery when the kb
        // grew past the SPA's request cap. The projection is small (no
        // body/embedding columns), so the full scan stays cheap up to
        // tens of thousands of rows.
        let stream = self
            .filtered_query(predicate)
            .select(Select::columns(&cols))
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance list_docs: {e}")))?;

        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;

        let mut summaries = batches_to_summaries(&batches, &self.decode_skips);
        // GC-B1 — id tiebreak: a bulk reindex commonly lands many rows at
        // the same `indexed_at_unix` second, and this order IS the served
        // gallery row-set (`gallery_snapshot` memoizes it verbatim, root
        // invariant #15) — an unbroken tie rides physical scan order and
        // can reorder the gallery across restarts/compaction.
        summaries.sort_by(|a, b| {
            b.indexed_at_unix
                .unwrap_or(i64::MIN)
                .cmp(&a.indexed_at_unix.unwrap_or(i64::MIN))
                .then_with(|| a.id.cmp(&b.id))
        });
        summaries.truncate(limit as usize);
        Ok(summaries)
    }

    /// Schema-evolution helper. Topic 01 §Decisions: `add_columns` is the
    /// safe path for new nullable facets. Spike-lance confirmed bug #3136
    /// is not present in lance 4.0.0. Not used in v0.0.1 — exposed for v0.1+.
    #[allow(dead_code)]
    pub async fn add_nullable_string_column(&self, name: &str) -> Result<()> {
        self.table
            .add_columns()
            .transform(NewColumnTransform::SqlExpressions(vec![(
                name.to_string(),
                "CAST(NULL AS STRING)".to_string(),
            )]))
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance add_columns: {e}")))?;
        Ok(())
    }

    /// Overwrite the columns `batch` carries on the rows whose `id` it names,
    /// in ONE commit whatever the number of rows. An id with no row is
    /// ignored; nothing is inserted. `id`s in `batch` must be unique.
    ///
    /// Writes only the carried columns, beside the fragments that already hold
    /// the rows (`RewriteColumns`): no row moves, so the search indexes keep
    /// covering all of them, and no body or embedding is rewritten. lancedb's
    /// own `merge_insert` builder has no way to ask for that and would copy
    /// each matched row whole into a new fragment.
    ///
    /// The one index that loses the patched fragments is the one on `id`: the
    /// key is written along with the patch, and lance takes a fragment out of
    /// every index over a rewritten column. Lookups scan those fragments until
    /// the next index update, which this asks for.
    async fn patch_rows_by_id(&self, batch: arrow::record_batch::RecordBatch) -> Result<()> {
        use lance::dataset::{
            MergeInsertBuilder, MergeInsertWriteMode, WhenMatched, WhenNotMatched,
        };
        let Some(wrapper) = self.table.dataset() else {
            return Err(crate::Error::Storage(
                "lance table has no local dataset".into(),
            ));
        };
        let dataset = wrapper
            .get()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance dataset: {e}")))?;
        let job = MergeInsertBuilder::try_new(dataset, vec!["id".to_string()])
            .and_then(|mut merge| {
                merge
                    .when_matched(WhenMatched::UpdateAll)
                    .when_not_matched(WhenNotMatched::DoNothing)
                    .write_mode(MergeInsertWriteMode::RewriteColumns)
                    .use_index(false)
                    .try_build()
            })
            .map_err(|e| crate::Error::Storage(format!("lance patch: {e}")))?;
        let (patched, _) = job
            .execute_batches(vec![batch])
            .await
            .map_err(|e| crate::Error::Storage(format!("lance patch: {e}")))?;
        wrapper.update(patched.as_ref().clone());
        self.mark_search_indexes_dirty();
        Ok(())
    }

    /// v0.3: write atlas coordinates for a batch of artifacts, in one commit.
    /// An id without a row is ignored; when an id repeats, its last tuple wins.
    ///
    /// M2: rows whose `x` or `y` aren't finite (NaN / ±Inf) are SKIPPED:
    /// stored, they break downstream SQL filters. `compute_layout` SHOULD
    /// never produce non-finite outputs from finite inputs; this is a guard
    /// for embeddings that were themselves NaN (rare, but documented in
    /// fastembed for empty inputs).
    pub async fn update_atlas(&self, rows: &[(String, f32, f32, i16)]) -> Result<()> {
        use arrow::array::{Float32Array, Int16Array, StringArray};
        use arrow::datatypes::{DataType, Field, Schema};
        let mut latest = std::collections::BTreeMap::new();
        for (id, x, y, cluster) in rows {
            if !x.is_finite() || !y.is_finite() {
                tracing::warn!(
                    artifact_id = %id,
                    x = %x,
                    y = %y,
                    "atlas update: skipping non-finite coords"
                );
                continue;
            }
            latest.insert(id.as_str(), (*x, *y, *cluster));
        }
        if latest.is_empty() {
            return Ok(());
        }
        let batch = arrow::record_batch::RecordBatch::try_new(
            Arc::new(Schema::new(vec![
                Field::new("id", DataType::Utf8, false),
                Field::new("atlas_x", DataType::Float32, true),
                Field::new("atlas_y", DataType::Float32, true),
                Field::new("atlas_cluster", DataType::Int16, true),
            ])),
            vec![
                Arc::new(StringArray::from_iter_values(latest.keys())),
                Arc::new(Float32Array::from_iter_values(latest.values().map(|r| r.0))),
                Arc::new(Float32Array::from_iter_values(latest.values().map(|r| r.1))),
                Arc::new(Int16Array::from_iter_values(latest.values().map(|r| r.2))),
            ],
        )
        .map_err(|e| crate::Error::Storage(format!("atlas batch: {e}")))?;
        self.patch_rows_by_id(batch).await
    }

    /// Heal stale `mtime_unix` values WITHOUT touching the rows' embedding,
    /// content, or any other column, in one commit. An id without a row is
    /// ignored; when an id repeats, its last value wins. The reconcile producer-side
    /// dedup (indexer) skips re-emitting a file only when its on-disk mtime
    /// equals this stored value; a file touched-but-unchanged (mtime bumped,
    /// bytes identical — e.g. a `git checkout` in the source repo) otherwise
    /// has disk_mtime != stored, so reconcile emits a `watch.modify` for it
    /// on EVERY pass — and the content-hash gate then drops the re-index
    /// without rewriting the Doc, so the mismatch never heals and the SSE
    /// event ring floods (the SPA pegs the CPU draining the replay).
    /// Persisting the disk mtime here is self-limiting: the next reconcile
    /// pass sees disk == stored and stops emitting.
    pub async fn touch_mtimes(&self, rows: &[(String, i64)]) -> Result<()> {
        use arrow::array::{Int64Array, StringArray};
        use arrow::datatypes::{DataType, Field, Schema};
        let latest: std::collections::BTreeMap<&str, i64> = rows
            .iter()
            .map(|(id, mtime)| (id.as_str(), *mtime))
            .collect();
        if latest.is_empty() {
            return Ok(());
        }
        let batch = arrow::record_batch::RecordBatch::try_new(
            Arc::new(Schema::new(vec![
                Field::new("id", DataType::Utf8, false),
                Field::new("mtime_unix", DataType::Int64, false),
            ])),
            vec![
                Arc::new(StringArray::from_iter_values(latest.keys())),
                Arc::new(Int64Array::from_iter_values(latest.values().copied())),
            ],
        )
        .map_err(|e| crate::Error::Storage(format!("mtime batch: {e}")))?;
        self.patch_rows_by_id(batch).await
    }

    /// v0.3 G4 — set the embedding column to NULL for every row in the
    /// table, and the content hash with it: the indexer skips a file whose
    /// hash it knows, vector or not, so with the hash left in place no start
    /// of the daemon would ever embed the document again. Used by `kb model set
    /// --in-place` for same-dim model swaps so we don't have to drop +
    /// re-create the lance table.
    ///
    /// Limitation: same-dim swaps only. Different-dim model swaps mean
    /// the new model embeds at a different width than `self.dim`; the
    /// `--in-place` CLI rejects this and `Storage::open` would refuse
    /// to re-open the kb anyway (dim-mismatch guard). For a different-
    /// dim swap, stand up a new kb against the same source dir — that
    /// pattern is what the bake-off bench is built around.
    pub async fn clear_embeddings(&self) -> Result<()> {
        self.table
            .update()
            .column("embedding", "NULL")
            .column("content_hash", "NULL")
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance clear_embeddings: {e}")))?;
        // The embeddings changed, and the update moved every row to a new
        // fragment, which leaves the FTS indexes covering none of them.
        self.mark_search_indexes_dirty();
        Ok(())
    }

    /// S5 admin — wipe every row from the lance table. Atlas coords +
    /// embeddings + capability flags + edges-in-lance all vanish. The
    /// table itself stays (schema preserved), so a subsequent reindex
    /// re-populates it on the existing layout without a re-open.
    /// `delete_by_path`/`delete_by_id` use the same `table.delete()`
    /// surface; a tautology predicate matches every row.
    pub async fn delete_all_rows(&self) -> Result<()> {
        self.table
            .delete("id IS NOT NULL")
            .await
            .map_err(|e| crate::Error::Storage(format!("lance delete_all: {e}")))?;
        self.mark_search_indexes_dirty();
        Ok(())
    }

    /// v0.3: read all (id, embedding) pairs for atlas recompute. Skips
    /// rows where embedding is null (the indexer hasn't reached them
    /// yet, or the kb runs without an embedder).
    ///
    /// GC-B1: sorted by id before returning. This is a plain `select`
    /// with no `only_if`/order clause — lance returns physical scan
    /// order, which is unsorted WalkDir/merge_insert insertion order, not
    /// id- or path-sorted (docs/research/
    /// atlas-input-order-determinism-2026-07.html §2). `compute_layout`
    /// (the sole consumer, via `atlas::recompute_for_kb_with` /
    /// `recluster_for_kb_with`) is proven order-sensitive — a reverse
    /// permutation moves every point — so this fn's own contract is now
    /// "id-ascending", not "whatever lance handed back".
    pub async fn list_embeddings(&self) -> Result<Vec<EmbeddingPair>> {
        let stream = self
            .table
            .query()
            .select(Select::columns(&["id", "embedding"]))
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance list_embeddings: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;
        let mut pairs = batches_to_embeddings(&batches, &self.decode_skips);
        pairs.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(pairs)
    }

    /// v0.16 — every non-null `(id, content_hash, mtime_unix)` triple
    /// across the table. The indexer pre-populates its in-memory dedup
    /// cache from this at startup so `watch.create` envelopes from the
    /// watcher's initial walk skip the embed pipeline when the on-disk
    /// bytes match what was last indexed. Rows indexed before v0.16 carry
    /// NULL and are filtered out (they'll get a hash on their next
    /// embed pass).
    ///
    /// v0.24 SC1 — the stored `mtime_unix` rides along (nullable — rows
    /// may predate the column) so the dedup pre-gate's mtime heal can
    /// compare disk vs stored and fire ONLY on a genuine touch. The
    /// unconditional heal turned every duplicate emission of an unchanged
    /// file (restart initial-walk, reconcile backlog twins) into a
    /// full-table-scan write + manifest commit — the
    /// restart-with-backlog quadratic storm the 20k scale lab measured.
    pub async fn list_content_hashes(&self) -> Result<Vec<(String, String, Option<i64>)>> {
        use arrow::array::Int64Array;
        let stream = self
            .table
            .query()
            .select(Select::columns(&["id", "content_hash", "mtime_unix"]))
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance list_content_hashes: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;
        let mut out = Vec::new();
        for batch in &batches {
            let (Some(id_col), Some(hash_col)) = (
                batch.column_by_name("id"),
                batch.column_by_name("content_hash"),
            ) else {
                continue;
            };
            let ids = id_col.as_string::<i32>();
            let hashes = hash_col.as_string::<i32>();
            let mtimes = batch
                .column_by_name("mtime_unix")
                .and_then(|c| c.as_any().downcast_ref::<Int64Array>());
            for i in 0..batch.num_rows() {
                if hashes.is_null(i) || ids.is_null(i) {
                    continue;
                }
                let h = hashes.value(i).trim();
                if h.is_empty() {
                    continue;
                }
                let mt = mtimes.and_then(|a| (!a.is_null(i)).then(|| a.value(i)));
                out.push((ids.value(i).to_string(), h.to_string(), mt));
            }
        }
        Ok(out)
    }

    /// v0.33 X2 — narrow projection for the `doc_first_seen` bring-up seed:
    /// `(id, created_unix, mtime_unix, indexed_at_unix)`. The seed uses
    /// `coalesce(created, mtime, indexed_at)` so existing corpora keep their
    /// current created-sort order; new docs get true first-index time from
    /// the indexer tail.
    pub async fn list_first_seen_seed_rows(
        &self,
    ) -> Result<Vec<(String, Option<i64>, Option<i64>, Option<i64>)>> {
        use arrow::array::Int64Array;
        let stream = self
            .table
            .query()
            .select(Select::columns(&[
                "id",
                "created_unix",
                "mtime_unix",
                "indexed_at_unix",
            ]))
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance list_first_seen_seed_rows: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;
        let mut out = Vec::new();
        for batch in &batches {
            let Some(id_col) = batch.column_by_name("id") else {
                continue;
            };
            let ids = id_col.as_string::<i32>();
            let created = batch
                .column_by_name("created_unix")
                .and_then(|c| c.as_any().downcast_ref::<Int64Array>());
            let mtimes = batch
                .column_by_name("mtime_unix")
                .and_then(|c| c.as_any().downcast_ref::<Int64Array>());
            let indexed = batch
                .column_by_name("indexed_at_unix")
                .and_then(|c| c.as_any().downcast_ref::<Int64Array>());
            for i in 0..batch.num_rows() {
                if ids.is_null(i) {
                    continue;
                }
                let c = created.and_then(|a| (!a.is_null(i)).then(|| a.value(i)));
                let m = mtimes.and_then(|a| (!a.is_null(i)).then(|| a.value(i)));
                let ix = indexed.and_then(|a| (!a.is_null(i)).then(|| a.value(i)));
                out.push((ids.value(i).to_string(), c, m, ix));
            }
        }
        Ok(out)
    }

    /// Every stored document id, and nothing else.
    pub async fn list_ids(&self) -> Result<Vec<String>> {
        let stream = self
            .table
            .query()
            .select(Select::columns(&["id"]))
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance list_ids: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;
        let mut out = Vec::new();
        for batch in &batches {
            // Not skipped: the orphan sweep reads an absent id as "delete".
            let id_col = batch
                .column_by_name("id")
                .ok_or_else(|| crate::Error::Storage("lance list_ids: no id column".into()))?;
            out.extend(
                id_col
                    .as_string::<i32>()
                    .iter()
                    .flatten()
                    .map(str::to_string),
            );
        }
        Ok(out)
    }

    /// Reconcile projection — every row's `(path, mtime_unix)` and nothing
    /// else. The periodic reconcile safety net only needs the stored path
    /// (to drive the vanished-file delete pass) and the stored mtime (to
    /// feed the producer-side dedup map). Selecting just these two columns
    /// avoids widening the scan to the full `list_docs` slim projection
    /// (title/tags/body-excerpt/atlas, ~33 columns) and the in-memory sort
    /// that `list_docs` does — neither of which reconcile consumes — so the
    /// per-pass actor occupancy stays proportional to the row count, not the
    /// payload width. `mtime_unix` is nullable (rows may predate the column);
    /// reconcile treats a `None` as "no dedup mtime", which degrades to
    /// "emit anyway", never a wrong skip.
    pub async fn list_reconcile_rows(&self) -> Result<Vec<(String, String, Option<i64>)>> {
        use arrow::array::Int64Array;
        let stream = self
            .table
            .query()
            .select(Select::columns(&["id", "path", "mtime_unix"]))
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance list_reconcile_rows: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;
        let mut out = Vec::new();
        for batch in &batches {
            let Some(path_col) = batch.column_by_name("path") else {
                continue;
            };
            let Some(id_col) = batch.column_by_name("id") else {
                continue;
            };
            let ids = id_col.as_string::<i32>();
            let paths = path_col.as_string::<i32>();
            let mtimes = batch
                .column_by_name("mtime_unix")
                .and_then(|c| c.as_any().downcast_ref::<Int64Array>());
            for i in 0..batch.num_rows() {
                if paths.is_null(i) || ids.is_null(i) {
                    continue;
                }
                let mt = mtimes.and_then(|a| (!a.is_null(i)).then(|| a.value(i)));
                out.push((ids.value(i).to_string(), paths.value(i).to_string(), mt));
            }
        }
        Ok(out)
    }

    /// v0.9 M3 — every non-null, non-empty `kb_supersedes` value across
    /// the table (the ids some memory claims to replace). Recall turns
    /// these into a tombstone set so a superseded memory drops from
    /// results even when the superseding memory wasn't retrieved in the
    /// hit window. Memory corpora are small; the scalar scan is cheap.
    pub async fn list_supersede_targets(&self) -> Result<Vec<String>> {
        let stream = self
            .table
            .query()
            .select(Select::columns(&["kb_supersedes"]))
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance list_supersede_targets: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;
        let mut out = Vec::new();
        for batch in &batches {
            if let Some(col) = batch.column_by_name("kb_supersedes") {
                let arr = col.as_string::<i32>();
                for i in 0..batch.num_rows() {
                    if !arr.is_null(i) {
                        let v = arr.value(i).trim();
                        if !v.is_empty() {
                            out.push(v.to_string());
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    /// MI-W2.4a — `kb memory log <id>`'s lineage-walk projection: just
    /// enough to render one hop of a supersede chain (title, the forward
    /// pointer, the tombstone flag, and the two timestamps a chain node
    /// needs) without pulling the FULL `get_by_id` shape (body excerpt,
    /// caps, tag csv, …) that a lineage walk never renders. `path` and
    /// `kb_category` MUST stay in this list even though the lineage walk
    /// itself never reads them — `batches_to_summaries` hard-requires all
    /// four of `id`/`title`/`path`/`kb_category` to decode ANY row at all
    /// (a narrower projection silently decodes to zero rows, counted as a
    /// decode-skip, not an error).
    const LINEAGE_PROJECTION: &'static [&'static str] = &[
        "id",
        "title",
        "path",
        "kb_category",
        "kb_status",
        "kb_supersedes",
        "created_unix",
        "mtime_unix",
    ];

    /// MI-W2.4a — one hop of the FORWARD direction: what does `id` itself
    /// say it supersedes (`kb_supersedes`)? A sibling of `get_by_id`
    /// narrowed to [`Self::LINEAGE_PROJECTION`] rather than widening the
    /// widely-used general lookup.
    pub async fn lineage_by_id(&self, id: &str) -> Result<Option<DocSummary>> {
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Ok(None);
        }
        let stream = self
            .table
            .query()
            .only_if(format!("id = '{id}'"))
            .select(Select::columns(Self::LINEAGE_PROJECTION))
            .limit(1)
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance lineage_by_id: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;
        Ok(batches_to_summaries(&batches, &self.decode_skips)
            .into_iter()
            .next())
    }

    /// MI-W2.4a — one hop of the REVERSE direction: which row(s) claim
    /// `kb_supersedes == target_id`? Ordinarily exactly one (a memory
    /// supersedes at most one predecessor by convention), but nothing
    /// enforces that, so this returns every match rather than silently
    /// picking one — ambiguous-chain handling is the CALLER's decision.
    /// `routes::memory::lineage` walks the first entry after sorting by
    /// `created_unix` ascending (nulls first) then `id`, so a genuine fork
    /// is at least a DETERMINISTIC choice rather than depending on lance's
    /// physical row order.
    pub async fn find_superseded_by(&self, target_id: &str) -> Result<Vec<DocSummary>> {
        if target_id.is_empty()
            || !target_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return Ok(Vec::new());
        }
        let escaped = escape_literal(target_id);
        let stream = self
            .table
            .query()
            .only_if(format!("kb_supersedes = '{escaped}'"))
            .select(Select::columns(Self::LINEAGE_PROJECTION))
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance find_superseded_by: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;
        let mut out = batches_to_summaries(&batches, &self.decode_skips);
        out.sort_by(|a, b| {
            a.created_unix
                .cmp(&b.created_unix)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(out)
    }

    /// How many documents name each session as their origin, for every session
    /// any of them names, in one scan of one column. Backs the `memory_count`
    /// field on /api/sessions: callers want "how many agent-curated memories
    /// did this session produce", so the transcripts themselves, which carry
    /// the same meta verbatim, are excluded. Counts are capture-independent
    /// (#11 — `kb_session` is a doc column, not a capture row). A session no
    /// document names is absent.
    pub async fn memory_counts_by_session(&self) -> Result<std::collections::HashMap<String, u64>> {
        let mut out = std::collections::HashMap::new();
        let stream = self
            .table
            .query()
            .only_if(
                "kb_session IS NOT NULL AND \
                 (kb_category IS NULL OR kb_category != 'memory-session')",
            )
            .select(Select::columns(&["kb_session"]))
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance memory_counts_by_session: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;
        for batch in &batches {
            let Some(col) = batch.column_by_name("kb_session") else {
                continue;
            };
            let arr = col.as_string::<i32>();
            for i in 0..batch.num_rows() {
                if arr.is_null(i) {
                    continue;
                }
                let sid = arr.value(i);
                if !sid.is_empty() {
                    *out.entry(sid.to_string()).or_insert(0) += 1;
                }
            }
        }
        Ok(out)
    }

    /// CT-F5 — every distinct non-empty `kb_session` value in this corpus,
    /// with how many docs carry it. Backs the orphan-kb_session SLO
    /// indicator: the caller asks each kb's `sessions` table which of these
    /// ids it knows, and the docs behind the ids nobody knows are the
    /// orphans.
    ///
    /// ONE deliberate difference from [`Self::memory_counts_by_session`]: it
    /// does NOT exclude `memory-session` transcripts. The sibling excludes
    /// them because it answers "how many MEMORIES did this session produce"
    /// and the transcript would always self-count. Here a transcript whose own
    /// `kb_session` resolves to nothing is precisely the signal wanted: either
    /// its capture never landed, or the hint is dirty (invariant #11's
    /// truncated-meta failure mode, which once broke `claude -r` corpus-wide
    /// and was invisible from every other surface). Both are a doc claiming an
    /// origin nothing can produce.
    pub async fn kb_session_doc_counts(&self) -> Result<std::collections::HashMap<String, u64>> {
        let mut out = std::collections::HashMap::new();
        let stream = self
            .table
            .query()
            .only_if("kb_session IS NOT NULL")
            .select(Select::columns(&["kb_session"]))
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance kb_session_doc_counts: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;
        for batch in &batches {
            let Some(col) = batch.column_by_name("kb_session") else {
                continue;
            };
            let arr = col.as_string::<i32>();
            for i in 0..batch.num_rows() {
                if arr.is_null(i) {
                    continue;
                }
                let sid = arr.value(i);
                // An empty string is not a session claim — the capture hook's
                // known failure mode writes one, and counting it as an orphan
                // would report a doc that never named a session at all.
                if sid.is_empty() {
                    continue;
                }
                *out.entry(sid.to_string()).or_insert(0) += 1;
            }
        }
        Ok(out)
    }

    /// v0.14 S3 — list rows whose `kb_session` matches a session id,
    /// **excluding the memory-session transcript itself** (see
    /// `memory_counts_by_session` for why). Returns the same slim
    /// `DocSummary` projection the recall + list routes use, so the
    /// /api/sessions/{sid}/memories endpoint can reuse the existing
    /// rendering shape.
    pub async fn list_docs_with_kb_session(
        &self,
        session_id: &str,
        limit: u32,
    ) -> Result<Vec<DocSummary>> {
        if session_id.is_empty() {
            return Ok(Vec::new());
        }
        let escaped = escape_literal(session_id);
        let stream = self
            .table
            .query()
            .only_if(format!(
                "kb_session = '{escaped}' AND \
                 (kb_category IS NULL OR kb_category != 'memory-session')"
            ))
            .select(Select::columns(&[
                "id",
                "title",
                "path",
                "kb_category",
                "kb_status",
                "kb_severity",
                "mtime_unix",
                "indexed_at_unix",
                "body_text_excerpt",
                "tags_csv",
                "kb_salience",
                "kb_decay",
                "kb_supersedes",
                "kb_session",
                "kb_summary",
            ]))
            .limit(limit as usize)
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance list by kb_session: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;
        Ok(batches_to_summaries(&batches, &self.decode_skips))
    }

    /// CT-A1 (U3 parse-back) — the reverse of `MemoryProvenance`: list rows
    /// whose `kb_source_kb`/`kb_source_artifact` name a given origin
    /// artifact. Mirrors `list_docs_with_kb_session`'s shape (a single
    /// equality filter, slim `DocSummary` projection). Filters on BOTH
    /// `source_kb` and `source_artifact` — an artifact id alone is only
    /// unique WITHIN its own kb's source root (invariant #27), so the pair
    /// is what actually identifies an origin doc uniquely across the
    /// daemon. Backs `GET /api/kb/{kb}/docs/{id}/memories-from`.
    pub async fn list_docs_with_kb_source_artifact(
        &self,
        source_kb: &str,
        source_artifact: &str,
        limit: u32,
    ) -> Result<Vec<DocSummary>> {
        if source_kb.is_empty() || source_artifact.is_empty() {
            return Ok(Vec::new());
        }
        let kb_escaped = escape_literal(source_kb);
        let id_escaped = escape_literal(source_artifact);
        let stream = self
            .table
            .query()
            .only_if(format!(
                "kb_source_kb = '{kb_escaped}' AND kb_source_artifact = '{id_escaped}'"
            ))
            .select(Select::columns(&[
                "id",
                "title",
                "path",
                "kb_category",
                "body_text_excerpt",
                "mtime_unix",
                "indexed_at_unix",
                "created_unix",
                "kb_summary",
                "kb_author",
                "kb_source_kb",
                "kb_source_artifact",
                "kb_source_anchor",
            ]))
            .limit(limit as usize)
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance list by kb_source_artifact: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;
        Ok(batches_to_summaries(&batches, &self.decode_skips))
    }

    /// SRVMIN — list rows of ONE `kb_category`, slim projection (id, title,
    /// path, category, mtime). The category is a pushed-down lance filter
    /// (escaped through `filter_eq`), so only matching rows are decoded and
    /// only five columns are read, unlike `list_docs`' full-width scan.
    /// `limit` bounds the row count but lance applies it in scan order, NOT
    /// newest-first: a caller that needs the newest N must read them all
    /// (`u32::MAX`) and sort by `mtime_unix` itself.
    pub async fn list_docs_by_category(
        &self,
        category: &str,
        limit: u32,
    ) -> Result<Vec<DocSummary>> {
        let stream = self
            .table
            .query()
            .only_if(filter_eq("kb_category", category))
            .select(Select::columns(&[
                "id",
                "title",
                "path",
                "kb_category",
                "mtime_unix",
            ]))
            .limit(limit as usize)
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance list_docs_by_category: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;
        Ok(batches_to_summaries(&batches, &self.decode_skips))
    }

    /// KEPTPERF — the newest `cap` rows of ONE `kb_category` as
    /// `(mtime_unix, id, path)`, in the order `mtime` descending then `id`
    /// ascending, plus whether more than `cap` rows matched. The category is
    /// a pushed-down filter and ONLY the three `NEWEST_PROJECTION` columns
    /// are read. Lance cannot order in the scan, so every matching row is
    /// still visited, but the stream is consumed batch by batch into a
    /// bounded heap (`NewestSelector`): no `Vec<DocSummary>` and never more
    /// than `cap + 1` rows live at once.
    pub async fn list_newest_by_category(&self, category: &str, cap: usize) -> Result<NewestRows> {
        use arrow::array::Int64Array;
        let mut stream = self
            .table
            .query()
            .only_if(filter_eq("kb_category", category))
            .select(Select::columns(&NEWEST_PROJECTION))
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance list_newest_by_category: {e}")))?;
        let mut sel = NewestSelector::new(cap);
        while let Some(batch) = stream
            .try_next()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream next: {e}")))?
        {
            let Some([ids, paths]) = required_strings(
                &batch,
                ["id", "path"],
                "list_newest_by_category",
                &self.decode_skips,
            ) else {
                continue;
            };
            let mtime = batch
                .column_by_name("mtime_unix")
                .and_then(|c| c.as_any().downcast_ref::<Int64Array>());
            for i in 0..batch.num_rows() {
                if ids.is_null(i) || paths.is_null(i) {
                    continue;
                }
                let m = mtime
                    .filter(|a| !a.is_null(i))
                    .map(|a| a.value(i))
                    .unwrap_or(0);
                sel.push((m, ids.value(i).to_string(), paths.value(i).to_string()));
            }
        }
        Ok(sel.finish())
    }

    /// N-track — list rows with `kb_category = 'note'`, slim projection
    /// (incl. `task_done`/`task_total`). Backs the per-kb + cross-kb notes
    /// list so the route filters server-side instead of scanning the whole
    /// gallery memo. Newest-first by `mtime_unix` is left to the route
    /// (it has the source root to derive folder + the cross-kb merge).
    pub async fn list_notes(&self, limit: u32) -> Result<Vec<DocSummary>> {
        let stream = self
            .table
            .query()
            .only_if("kb_category = 'note'")
            .select(Select::columns(&[
                "id",
                "title",
                "path",
                "kb_category",
                "kb_status",
                "kb_severity",
                "mtime_unix",
                "indexed_at_unix",
                "body_text_excerpt",
                "tags_csv",
                "task_done",
                "task_total",
            ]))
            .limit(limit as usize)
            .execute()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance list_notes: {e}")))?;
        let batches: Vec<_> = stream
            .try_collect()
            .await
            .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;
        // A note is Markdown + `kb-category: note`; the `kb_category='note'`
        // filter above is the cheap lance prefilter, but `note` is also a
        // legit content category on HTML artifacts, so post-filter to true
        // (Markdown) notes — see `notes::is_note`. Note volume is tiny.
        Ok(batches_to_summaries(&batches, &self.decode_skips)
            .into_iter()
            .filter(|d| crate::indexer::is_markdown(std::path::Path::new(&d.path)))
            .collect())
    }

    /// Direct connection accessor, for the storage actor's read-only paths.
    #[allow(dead_code)]
    pub fn connection(&self) -> &Connection {
        &self.conn
    }
}

/// GC-B1 — stable secondary sort for the ranked read paths (bm25/vector/
/// hybrid/chunk-resolve). Higher score wins; on an exact tie (common —
/// identical text, duplicate embeddings, or the empty-query/zero-score
/// case) the artifact id breaks it ascending. `DocSummary::id` is a
/// content-hash derived from the source-relative path (root invariant
/// #27), so this tie-break is itself corpus-content-derived and
/// reproducible across machines — unlike the lance physical scan order it
/// replaces (docs/research/search-determinism-settling-window-2026-07.html).
/// `sort_by` (not `sort_unstable_by`) so a caller that already produced a
/// meaningfully-ordered `score: None` sequence (there are none on these
/// paths today, but cheap insurance) keeps its relative order too.
fn rank_sort(hits: &mut [DocSummary]) {
    hits.sort_by(|a, b| {
        b.score
            .unwrap_or(f32::MIN)
            .partial_cmp(&a.score.unwrap_or(f32::MIN))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// KEPTPERF — the only columns `list_newest_by_category` reads.
pub(crate) const NEWEST_PROJECTION: [&str; 3] = ["id", "path", "mtime_unix"];

/// KEPTPERF — the newest rows of a category: `(mtime_unix, id, path)` in
/// `mtime` descending, `id` ascending order, at most the requested cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewestRows {
    pub rows: Vec<(i64, String, String)>,
    /// True when more rows matched than the cap.
    pub truncated: bool,
}

/// One heap entry. `Ord` makes the WORST row (oldest, then largest id) the
/// greatest, so a max-heap's top is the next row to evict.
#[derive(Debug, PartialEq, Eq)]
struct NewestEntry(i64, String, String);

impl Ord for NewestEntry {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other.0.cmp(&self.0).then_with(|| self.1.cmp(&other.1))
    }
}
impl PartialOrd for NewestEntry {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// KEPTPERF — bounded top-K selection: keeps the newest `cap + 1` rows seen
/// (the extra one only witnesses truncation), so memory is O(cap) however
/// many rows stream through.
pub(crate) struct NewestSelector {
    cap: usize,
    heap: std::collections::BinaryHeap<NewestEntry>,
    #[cfg(test)]
    max_live: usize,
}

impl NewestSelector {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            cap,
            heap: std::collections::BinaryHeap::with_capacity(cap.saturating_add(1).min(4096)),
            #[cfg(test)]
            max_live: 0,
        }
    }

    pub(crate) fn push(&mut self, row: (i64, String, String)) {
        self.heap.push(NewestEntry(row.0, row.1, row.2));
        if self.heap.len() > self.cap.saturating_add(1) {
            self.heap.pop();
        }
        #[cfg(test)]
        {
            self.max_live = self.max_live.max(self.heap.len());
        }
    }

    /// The most rows ever held at once.
    #[cfg(test)]
    pub(crate) fn max_live(&self) -> usize {
        self.max_live
    }

    pub(crate) fn finish(self) -> NewestRows {
        let truncated = self.heap.len() > self.cap;
        // Ascending `Ord` is best-first (newest first, then id ascending).
        let mut rows: Vec<(i64, String, String)> = self
            .heap
            .into_sorted_vec()
            .into_iter()
            .map(|e| (e.0, e.1, e.2))
            .collect();
        rows.truncate(self.cap);
        NewestRows { rows, truncated }
    }
}

/// A required `Utf8` column of `batch` by name, `None` when absent or of
/// another type (a decoder never panics on a drifted batch).
fn string_column<'a>(
    batch: &'a arrow::record_batch::RecordBatch,
    name: &str,
) -> Option<&'a arrow::array::StringArray> {
    batch.column_by_name(name)?.as_string_opt::<i32>()
}

/// The required `Utf8` columns of `batch`, in the order of `names`. `None`
/// when `reader` must pass the batch over: it has no rows, so nothing is lost
/// whatever its columns are, or a column cannot be read, which `skips` counts
/// and logs.
fn required_strings<'a, const N: usize>(
    batch: &'a arrow::record_batch::RecordBatch,
    names: [&str; N],
    reader: &str,
    skips: &DecodeSkipCounter,
) -> Option<[&'a arrow::array::StringArray; N]> {
    let rows = batch.num_rows();
    if rows == 0 {
        return None;
    }
    let columns: Vec<_> = names
        .iter()
        .filter_map(|name| string_column(batch, name))
        .collect();
    if let Ok(columns) = <[&arrow::array::StringArray; N]>::try_from(columns) {
        return Some(columns);
    }
    let faults: Vec<String> = names
        .iter()
        .filter(|name| string_column(batch, name).is_none())
        .map(|name| column_fault(batch, name, "Utf8"))
        .collect();
    skips.note(
        rows,
        &format!("{reader}: {rows} rows dropped, {}", faults.join(", ")),
    );
    None
}

/// Why column `name` of `batch` cannot be read as `expected`.
fn column_fault(batch: &arrow::record_batch::RecordBatch, name: &str, expected: &str) -> String {
    match batch.column_by_name(name) {
        Some(column) => format!("column `{name}` is {}, not {expected}", column.data_type()),
        None => format!("column `{name}` ({expected}) is missing"),
    }
}

/// Select `columns` and, by name, the column lance computes for a ranked
/// search. Today lance also adds that column unasked, with a warning for each
/// search, and says it will stop: a hit would then silently have no score.
fn select_ranked<Q: HasQuery>(query: Q, columns: &[&str], score: &str) -> Q {
    let mut projection = columns.to_vec();
    projection.push(score);
    let mut query = query.select(Select::columns(&projection));
    query.mut_query().disable_scoring_autoprojection = true;
    query
}

/// Run one search of a hybrid query into a single batch. A search that matched
/// nothing gives a batch without rows that still has every column, which the
/// reranker needs.
async fn collect_hybrid_arm(
    query: impl ExecutableQuery,
) -> Result<arrow::record_batch::RecordBatch> {
    let mut options = QueryExecutionOptions::default();
    // No cap: the batches are joined again below.
    options.max_batch_length = 0;
    let stream = query
        .execute_with_options(options)
        .await
        .map_err(|e| crate::Error::Storage(format!("lance hybrid query: {e}")))?;
    let schema = stream.schema();
    let batches: Vec<arrow::record_batch::RecordBatch> = stream
        .try_collect()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance stream collect: {e}")))?;
    arrow::compute::concat_batches(&schema, &batches)
        .map_err(|e| crate::Error::Storage(format!("lance hybrid concat: {e}")))
}

/// The fused hits of a hybrid search and what each of its two searches found,
/// by document id.
#[derive(Default)]
struct HybridHits {
    hits: Vec<DocSummary>,
    distances: HashMap<String, f32>,
    text_ids: HashSet<String>,
}

fn distances_by_id(vector: &arrow::record_batch::RecordBatch) -> HashMap<String, f32> {
    let distances = vector
        .column_by_name(VECTOR_DISTANCE)
        .and_then(|c| c.as_any().downcast_ref::<arrow::array::Float32Array>());
    let (Some(ids), Some(distances)) = (string_column(vector, "id"), distances) else {
        return HashMap::new();
    };
    let pairs = ids.iter().zip(distances.iter());
    pairs
        .filter_map(|(id, distance)| Some((id?.to_string(), distance?)))
        .collect()
}

fn batches_to_summaries(
    batches: &[arrow::record_batch::RecordBatch],
    skips: &DecodeSkipCounter,
) -> Vec<DocSummary> {
    use arrow::array::{Float32Array, Int16Array, Int64Array, UInt32Array};
    let mut hits = Vec::new();
    for batch in batches {
        // R1b — typed decode of the four REQUIRED string columns. Previously a
        // `.unwrap().as_string()` on any of them panicked (missing column or a
        // type drift) and killed the storage-actor task. This is an infallible
        // summarizer (returns a plain Vec), so a malformed batch is skipped with
        // a warn rather than aborting the whole read — matching the tolerant
        // opt-in idiom the rest of this fn already uses for optional columns.
        let Some([ids, titles, paths, categories]) = required_strings(
            batch,
            ["id", "title", "path", "kb_category"],
            "batches_to_summaries",
            skips,
        ) else {
            continue;
        };
        // Atlas columns may be absent (caller didn't ask) — handle both.
        let atlas_x = batch
            .column_by_name("atlas_x")
            .and_then(|c| c.as_any().downcast_ref::<Float32Array>());
        let atlas_y = batch
            .column_by_name("atlas_y")
            .and_then(|c| c.as_any().downcast_ref::<Float32Array>());
        let atlas_cluster = batch
            .column_by_name("atlas_cluster")
            .and_then(|c| c.as_any().downcast_ref::<Int16Array>());

        // v0.6 B1 — same opt-in pattern as the atlas columns: read if
        // present, leave None otherwise. Older callers (search hits)
        // still get the slim DocSummary they expect.
        let mtime = batch
            .column_by_name("mtime_unix")
            .and_then(|c| c.as_any().downcast_ref::<Int64Array>());
        let indexed_at = batch
            .column_by_name("indexed_at_unix")
            .and_then(|c| c.as_any().downcast_ref::<Int64Array>());
        let summary = batch
            .column_by_name("body_text_excerpt")
            .map(|c| c.as_string::<i32>());
        let svg_count = batch
            .column_by_name("svg_count")
            .and_then(|c| c.as_any().downcast_ref::<UInt32Array>());
        let has_canvas = batch
            .column_by_name("has_canvas")
            .and_then(|c| c.as_any().downcast_ref::<BooleanArray>());
        let has_form = batch
            .column_by_name("has_form")
            .and_then(|c| c.as_any().downcast_ref::<BooleanArray>());
        let has_animation = batch
            .column_by_name("has_animation")
            .and_then(|c| c.as_any().downcast_ref::<BooleanArray>());
        let has_details = batch
            .column_by_name("has_details")
            .and_then(|c| c.as_any().downcast_ref::<BooleanArray>());
        let has_math = batch
            .column_by_name("has_math")
            .and_then(|c| c.as_any().downcast_ref::<BooleanArray>());
        let has_drag = batch
            .column_by_name("has_drag")
            .and_then(|c| c.as_any().downcast_ref::<BooleanArray>());
        let js_loc = batch.column_by_name("js_loc").map(|c| c.as_string::<i32>());
        let css_loc = batch
            .column_by_name("css_loc")
            .map(|c| c.as_string::<i32>());
        let table_count = batch
            .column_by_name("table_count")
            .and_then(|c| c.as_any().downcast_ref::<UInt32Array>());
        let code_block_count = batch
            .column_by_name("code_block_count")
            .and_then(|c| c.as_any().downcast_ref::<UInt32Array>());
        let word_count = batch
            .column_by_name("word_count")
            .and_then(|c| c.as_any().downcast_ref::<UInt32Array>());
        let longread = batch
            .column_by_name("longread")
            .and_then(|c| c.as_any().downcast_ref::<BooleanArray>());
        let tags_csv = batch
            .column_by_name("tags_csv")
            .map(|c| c.as_string::<i32>());
        // v0.7 S1 — optional like the rest: callers that didn't select
        // them (or rows from before the migration) leave them None.
        let kb_statuses = batch
            .column_by_name("kb_status")
            .map(|c| c.as_string::<i32>());
        let kb_severities = batch
            .column_by_name("kb_severity")
            .map(|c| c.as_string::<i32>());
        // v0.9 M1 — memory metas. Same opt-in pattern: present only when
        // the caller's projection selected them.
        let kb_saliences = batch
            .column_by_name("kb_salience")
            .and_then(|c| c.as_any().downcast_ref::<Float32Array>());
        let kb_decays = batch
            .column_by_name("kb_decay")
            .map(|c| c.as_string::<i32>());
        let kb_supersedes_col = batch
            .column_by_name("kb_supersedes")
            .map(|c| c.as_string::<i32>());
        // v0.14 S1 — origin session id. Same opt-in pattern.
        let kb_sessions = batch
            .column_by_name("kb_session")
            .map(|c| c.as_string::<i32>());
        // RA4 — one-line summary. Same opt-in pattern.
        let kb_summaries = batch
            .column_by_name("kb_summary")
            .map(|c| c.as_string::<i32>());
        // MI-W3.3a / MI-W3.4 — memory type + trust source. Same opt-in
        // pattern: present only when the caller's projection selected them.
        let kb_memory_types = batch
            .column_by_name("kb_memory_type")
            .map(|c| c.as_string::<i32>());
        let kb_sources = batch
            .column_by_name("kb_source")
            .map(|c| c.as_string::<i32>());
        // CT-A1 (U3 parse-back) — highlight provenance. Same opt-in pattern:
        // present only when the caller's projection selected them.
        let kb_authors = batch
            .column_by_name("kb_author")
            .map(|c| c.as_string::<i32>());
        let kb_source_kbs = batch
            .column_by_name("kb_source_kb")
            .map(|c| c.as_string::<i32>());
        let kb_source_artifacts = batch
            .column_by_name("kb_source_artifact")
            .map(|c| c.as_string::<i32>());
        let kb_source_anchors = batch
            .column_by_name("kb_source_anchor")
            .map(|c| c.as_string::<i32>());
        // v0.15 — filesystem btime. Same opt-in pattern; nullable
        // because the column is itself nullable (btime-less filesystems,
        // pre-v15 rows).
        let created_unixes = batch
            .column_by_name("created_unix")
            .and_then(|c| c.as_any().downcast_ref::<Int64Array>());
        // N-track — task-list progress. Same opt-in pattern: present only
        // when the caller's projection selected them (the notes list path).
        let task_dones = batch
            .column_by_name("task_done")
            .and_then(|c| c.as_any().downcast_ref::<UInt32Array>());
        let task_totals = batch
            .column_by_name("task_total")
            .and_then(|c| c.as_any().downcast_ref::<UInt32Array>());
        // SQ1 — relevance score columns. `select_ranked` asks for `_score`
        // (BM25, higher=better) or `_distance` (vector, lower=better) on
        // the respective arms; the combined hybrid path yields
        // `_relevance_score` (higher=better). All opt-in: absent on
        // list/gallery projections, so `score` stays None there.
        let relevance_score = batch
            .column_by_name("_relevance_score")
            .and_then(|c| c.as_any().downcast_ref::<Float32Array>());
        let bm25_score = batch
            .column_by_name(BM25_SCORE)
            .and_then(|c| c.as_any().downcast_ref::<Float32Array>());
        let vec_distance = batch
            .column_by_name(VECTOR_DISTANCE)
            .and_then(|c| c.as_any().downcast_ref::<Float32Array>());

        for i in 0..batch.num_rows() {
            hits.push(DocSummary {
                id: ids.value(i).to_string(),
                title: titles.value(i).to_string(),
                path: paths.value(i).to_string(),
                kb_category: if categories.is_null(i) {
                    None
                } else {
                    Some(categories.value(i).to_string())
                },
                atlas_x: atlas_x.and_then(|a| (!a.is_null(i)).then(|| a.value(i))),
                atlas_y: atlas_y.and_then(|a| (!a.is_null(i)).then(|| a.value(i))),
                atlas_cluster: atlas_cluster.and_then(|a| (!a.is_null(i)).then(|| a.value(i))),
                // X1 — guard the null slot like every other nullable
                // column below; a bare `.value(i)` reads a null as 0
                // (epoch 1970) instead of None, which then sorts as a real
                // 1970 timestamp rather than "missing" and renders as
                // "55y ago" instead of blank.
                mtime_unix: mtime.and_then(|a| (!a.is_null(i)).then(|| a.value(i))),
                indexed_at_unix: indexed_at.and_then(|a| (!a.is_null(i)).then(|| a.value(i))),
                summary: summary.and_then(|a| {
                    if a.is_null(i) {
                        None
                    } else {
                        let s = a.value(i);
                        if s.is_empty() {
                            None
                        } else {
                            Some(s.to_string())
                        }
                    }
                }),
                svg_count: svg_count.map(|a| a.value(i)),
                has_canvas: has_canvas.map(|a| a.value(i)),
                has_form: has_form.map(|a| a.value(i)),
                has_animation: has_animation.map(|a| a.value(i)),
                has_details: has_details.map(|a| a.value(i)),
                has_math: has_math.map(|a| a.value(i)),
                has_drag: has_drag.map(|a| a.value(i)),
                js_loc: js_loc.and_then(|a| (!a.is_null(i)).then(|| a.value(i).to_string())),
                css_loc: css_loc.and_then(|a| (!a.is_null(i)).then(|| a.value(i).to_string())),
                table_count: table_count.and_then(|a| (!a.is_null(i)).then(|| a.value(i))),
                code_block_count: code_block_count
                    .and_then(|a| (!a.is_null(i)).then(|| a.value(i))),
                word_count: word_count.and_then(|a| (!a.is_null(i)).then(|| a.value(i))),
                longread: longread.and_then(|a| (!a.is_null(i)).then(|| a.value(i))),
                tags: tags_csv
                    .and_then(|a| {
                        if a.is_null(i) {
                            None
                        } else {
                            Some(
                                a.value(i)
                                    .split(',')
                                    .map(|s| s.trim())
                                    .filter(|s| !s.is_empty())
                                    .map(|s| s.to_string())
                                    .collect::<Vec<_>>(),
                            )
                        }
                    })
                    .unwrap_or_default(),
                kb_status: kb_statuses
                    .and_then(|a| (!a.is_null(i)).then(|| a.value(i).to_string())),
                kb_severity: kb_severities
                    .and_then(|a| (!a.is_null(i)).then(|| a.value(i).to_string())),
                kb_salience: kb_saliences.and_then(|a| (!a.is_null(i)).then(|| a.value(i))),
                kb_decay: kb_decays.and_then(|a| (!a.is_null(i)).then(|| a.value(i).to_string())),
                kb_supersedes: kb_supersedes_col
                    .and_then(|a| (!a.is_null(i)).then(|| a.value(i).to_string())),
                kb_session: kb_sessions
                    .and_then(|a| (!a.is_null(i)).then(|| a.value(i).to_string())),
                kb_summary: kb_summaries
                    .and_then(|a| (!a.is_null(i)).then(|| a.value(i).to_string())),
                kb_memory_type: kb_memory_types
                    .and_then(|a| (!a.is_null(i)).then(|| a.value(i).to_string())),
                kb_source: kb_sources.and_then(|a| (!a.is_null(i)).then(|| a.value(i).to_string())),
                kb_author: kb_authors.and_then(|a| (!a.is_null(i)).then(|| a.value(i).to_string())),
                kb_source_kb: kb_source_kbs
                    .and_then(|a| (!a.is_null(i)).then(|| a.value(i).to_string())),
                kb_source_artifact: kb_source_artifacts
                    .and_then(|a| (!a.is_null(i)).then(|| a.value(i).to_string())),
                kb_source_anchor: kb_source_anchors
                    .and_then(|a| (!a.is_null(i)).then(|| a.value(i).to_string())),
                created_unix: created_unixes.and_then(|a| (!a.is_null(i)).then(|| a.value(i))),
                task_done: task_dones.and_then(|a| (!a.is_null(i)).then(|| a.value(i))),
                task_total: task_totals.and_then(|a| (!a.is_null(i)).then(|| a.value(i))),
                // Prefer the fused hybrid score; else the BM25 score;
                // else map vector distance to a (0,1] similarity so the
                // exposed `score` is consistently higher=better.
                score: relevance_score
                    .and_then(|a| (!a.is_null(i)).then(|| a.value(i)))
                    .or_else(|| bm25_score.and_then(|a| (!a.is_null(i)).then(|| a.value(i))))
                    .or_else(|| {
                        vec_distance.and_then(|a| (!a.is_null(i)).then(|| 1.0 / (1.0 + a.value(i))))
                    }),
            });
        }
    }
    hits
}

fn batches_to_embeddings(
    batches: &[arrow::record_batch::RecordBatch],
    skips: &DecodeSkipCounter,
) -> Vec<EmbeddingPair> {
    use arrow::array::{FixedSizeListArray, Float32Array};
    let mut out = Vec::new();
    for batch in batches {
        // R1b — typed decode of the required columns. Infallible collector
        // (returns a plain Vec), so skip a malformed batch with a warn.
        let Some([ids]) = required_strings(batch, ["id"], "batches_to_embeddings", skips) else {
            continue;
        };
        let emb = batch
            .column_by_name("embedding")
            .and_then(|c| c.as_any().downcast_ref::<FixedSizeListArray>());
        let floats = emb.and_then(|e| e.values().as_any().downcast_ref::<Float32Array>());
        let (Some(emb), Some(floats)) = (emb, floats) else {
            let rows = batch.num_rows();
            let fault = column_fault(batch, "embedding", "a list of Float32");
            skips.note(
                rows,
                &format!("batches_to_embeddings: {rows} rows dropped, {fault}"),
            );
            continue;
        };
        let value_len = emb.value_length() as usize;
        for i in 0..batch.num_rows() {
            if emb.is_null(i) {
                continue;
            }
            let start = i * value_len;
            let mut v = Vec::with_capacity(value_len);
            for j in 0..value_len {
                v.push(floats.value(start + j));
            }
            out.push((ids.value(i).to_string(), v));
        }
    }
    out
}

/// Decode full [`Doc`] rows from a `get_full_doc` projection. Best-effort:
/// a batch missing a required non-null column is skipped.
fn batch_to_full_docs(batches: &[arrow::record_batch::RecordBatch]) -> Vec<Doc> {
    use arrow::array::{
        BooleanArray, FixedSizeListArray, Float32Array, Int64Array, StringArray, UInt32Array,
    };
    let mut out = Vec::new();
    for batch in batches {
        let id = batch.column_by_name("id").map(|c| c.as_string::<i32>());
        let path = batch.column_by_name("path").map(|c| c.as_string::<i32>());
        let title = batch.column_by_name("title").map(|c| c.as_string::<i32>());
        let body = batch.column_by_name("body").map(|c| c.as_string::<i32>());
        let headings = batch
            .column_by_name("headings")
            .map(|c| c.as_string::<i32>());
        let code = batch.column_by_name("code").map(|c| c.as_string::<i32>());
        let (Some(id), Some(path), Some(title), Some(body), Some(headings), Some(code)) =
            (id, path, title, body, headings, code)
        else {
            continue;
        };
        let prompt = batch.column_by_name("prompt").map(|c| c.as_string::<i32>());
        let body_excerpt = batch
            .column_by_name("body_text_excerpt")
            .map(|c| c.as_string::<i32>());
        let emb_col = batch
            .column_by_name("embedding")
            .and_then(|c| c.as_any().downcast_ref::<FixedSizeListArray>());
        let kb_category = batch
            .column_by_name("kb_category")
            .map(|c| c.as_string::<i32>());
        let prompt_size = batch
            .column_by_name("prompt_size_bytes")
            .and_then(|c| c.as_any().downcast_ref::<UInt32Array>());
        let size_kb = batch
            .column_by_name("size_kb")
            .and_then(|c| c.as_any().downcast_ref::<UInt32Array>());
        let js_loc = batch.column_by_name("js_loc").map(|c| c.as_string::<i32>());
        let css_loc = batch
            .column_by_name("css_loc")
            .map(|c| c.as_string::<i32>());
        let svg_count = batch
            .column_by_name("svg_count")
            .and_then(|c| c.as_any().downcast_ref::<UInt32Array>());
        let has_svg = batch
            .column_by_name("has_svg")
            .and_then(|c| c.as_any().downcast_ref::<BooleanArray>());
        let has_form = batch
            .column_by_name("has_form")
            .and_then(|c| c.as_any().downcast_ref::<BooleanArray>());
        let has_canvas = batch
            .column_by_name("has_canvas")
            .and_then(|c| c.as_any().downcast_ref::<BooleanArray>());
        let has_animation = batch
            .column_by_name("has_animation")
            .and_then(|c| c.as_any().downcast_ref::<BooleanArray>());
        let has_details = batch
            .column_by_name("has_details")
            .and_then(|c| c.as_any().downcast_ref::<BooleanArray>());
        let has_script = batch
            .column_by_name("has_script")
            .and_then(|c| c.as_any().downcast_ref::<BooleanArray>());
        let has_drag = batch
            .column_by_name("has_drag")
            .and_then(|c| c.as_any().downcast_ref::<BooleanArray>());
        let has_math = batch
            .column_by_name("has_math")
            .and_then(|c| c.as_any().downcast_ref::<BooleanArray>());
        let mtime = batch
            .column_by_name("mtime_unix")
            .and_then(|c| c.as_any().downcast_ref::<Int64Array>());
        let indexed_at = batch
            .column_by_name("indexed_at_unix")
            .and_then(|c| c.as_any().downcast_ref::<Int64Array>());
        let table_count = batch
            .column_by_name("table_count")
            .and_then(|c| c.as_any().downcast_ref::<UInt32Array>());
        let code_block_count = batch
            .column_by_name("code_block_count")
            .and_then(|c| c.as_any().downcast_ref::<UInt32Array>());
        let word_count = batch
            .column_by_name("word_count")
            .and_then(|c| c.as_any().downcast_ref::<UInt32Array>());
        let longread = batch
            .column_by_name("longread")
            .and_then(|c| c.as_any().downcast_ref::<BooleanArray>());
        let tags_csv = batch
            .column_by_name("tags_csv")
            .map(|c| c.as_string::<i32>());
        let kb_status = batch
            .column_by_name("kb_status")
            .map(|c| c.as_string::<i32>());
        let kb_severity = batch
            .column_by_name("kb_severity")
            .map(|c| c.as_string::<i32>());
        let kb_salience = batch
            .column_by_name("kb_salience")
            .and_then(|c| c.as_any().downcast_ref::<Float32Array>());
        let kb_decay = batch
            .column_by_name("kb_decay")
            .map(|c| c.as_string::<i32>());
        let kb_supersedes = batch
            .column_by_name("kb_supersedes")
            .map(|c| c.as_string::<i32>());
        let kb_session = batch
            .column_by_name("kb_session")
            .map(|c| c.as_string::<i32>());
        let created_unix = batch
            .column_by_name("created_unix")
            .and_then(|c| c.as_any().downcast_ref::<Int64Array>());
        let content_hash = batch
            .column_by_name("content_hash")
            .map(|c| c.as_string::<i32>());
        let task_done = batch
            .column_by_name("task_done")
            .and_then(|c| c.as_any().downcast_ref::<UInt32Array>());
        let task_total = batch
            .column_by_name("task_total")
            .and_then(|c| c.as_any().downcast_ref::<UInt32Array>());
        let kb_summary = batch
            .column_by_name("kb_summary")
            .map(|c| c.as_string::<i32>());
        let kb_memory_type = batch
            .column_by_name("kb_memory_type")
            .map(|c| c.as_string::<i32>());
        let kb_source = batch
            .column_by_name("kb_source")
            .map(|c| c.as_string::<i32>());
        let kb_author = batch
            .column_by_name("kb_author")
            .map(|c| c.as_string::<i32>());
        let kb_source_kb = batch
            .column_by_name("kb_source_kb")
            .map(|c| c.as_string::<i32>());
        let kb_source_artifact = batch
            .column_by_name("kb_source_artifact")
            .map(|c| c.as_string::<i32>());
        let kb_source_anchor = batch
            .column_by_name("kb_source_anchor")
            .map(|c| c.as_string::<i32>());

        let emb_floats = emb_col.and_then(|e| {
            e.values()
                .as_any()
                .downcast_ref::<Float32Array>()
                .map(|f| (e, f))
        });

        for i in 0..batch.num_rows() {
            let embedding = emb_floats.and_then(|(emb, floats)| {
                if emb.is_null(i) {
                    return None;
                }
                let value_len = emb.value_length() as usize;
                let start = i * value_len;
                let mut v = Vec::with_capacity(value_len);
                for j in 0..value_len {
                    v.push(floats.value(start + j));
                }
                Some(v)
            });
            let str_opt = |col: Option<&StringArray>| {
                col.and_then(|a| {
                    if a.is_null(i) {
                        None
                    } else {
                        Some(a.value(i).to_string())
                    }
                })
            };
            out.push(Doc {
                id: id.value(i).to_string(),
                path: path.value(i).to_string(),
                title: title.value(i).to_string(),
                body: body.value(i).to_string(),
                headings: headings.value(i).to_string(),
                code: code.value(i).to_string(),
                prompt: str_opt(prompt),
                body_text_excerpt: body_excerpt
                    .map(|a| {
                        if a.is_null(i) {
                            String::new()
                        } else {
                            a.value(i).to_string()
                        }
                    })
                    .unwrap_or_default(),
                embedding,
                kb_category: str_opt(kb_category),
                prompt_size_bytes: prompt_size.map(|a| a.value(i)).unwrap_or(0),
                size_kb: size_kb.map(|a| a.value(i)).unwrap_or(0),
                js_loc: js_loc
                    .map(|a| {
                        if a.is_null(i) {
                            "static".into()
                        } else {
                            a.value(i).to_string()
                        }
                    })
                    .unwrap_or_else(|| "static".into()),
                css_loc: css_loc
                    .map(|a| {
                        if a.is_null(i) {
                            "static".into()
                        } else {
                            a.value(i).to_string()
                        }
                    })
                    .unwrap_or_else(|| "static".into()),
                svg_count: svg_count.map(|a| a.value(i)).unwrap_or(0),
                has_svg: has_svg.map(|a| a.value(i)).unwrap_or(false),
                has_form: has_form.map(|a| a.value(i)).unwrap_or(false),
                has_canvas: has_canvas.map(|a| a.value(i)).unwrap_or(false),
                has_animation: has_animation.map(|a| a.value(i)).unwrap_or(false),
                has_details: has_details.map(|a| a.value(i)).unwrap_or(false),
                has_script: has_script.map(|a| a.value(i)).unwrap_or(false),
                has_drag: has_drag.map(|a| a.value(i)).unwrap_or(false),
                has_math: has_math.map(|a| a.value(i)).unwrap_or(false),
                mtime_unix: mtime.map(|a| a.value(i)).unwrap_or(0),
                indexed_at_unix: indexed_at.map(|a| a.value(i)).unwrap_or(0),
                table_count: table_count
                    .and_then(|a| (!a.is_null(i)).then(|| a.value(i)))
                    .unwrap_or(0),
                code_block_count: code_block_count
                    .and_then(|a| (!a.is_null(i)).then(|| a.value(i)))
                    .unwrap_or(0),
                word_count: word_count
                    .and_then(|a| (!a.is_null(i)).then(|| a.value(i)))
                    .unwrap_or(0),
                longread: longread
                    .and_then(|a| (!a.is_null(i)).then(|| a.value(i)))
                    .unwrap_or(false),
                tags_csv: tags_csv
                    .and_then(|a| {
                        if a.is_null(i) {
                            None
                        } else {
                            Some(a.value(i).to_string())
                        }
                    })
                    .unwrap_or_default(),
                kb_status: str_opt(kb_status),
                kb_severity: str_opt(kb_severity),
                kb_salience: kb_salience.and_then(|a| (!a.is_null(i)).then(|| a.value(i))),
                kb_decay: str_opt(kb_decay),
                kb_supersedes: str_opt(kb_supersedes),
                kb_session: str_opt(kb_session),
                created_unix: created_unix.and_then(|a| (!a.is_null(i)).then(|| a.value(i))),
                content_hash: str_opt(content_hash),
                task_done: task_done.and_then(|a| (!a.is_null(i)).then(|| a.value(i))),
                task_total: task_total.and_then(|a| (!a.is_null(i)).then(|| a.value(i))),
                kb_summary: str_opt(kb_summary),
                kb_memory_type: str_opt(kb_memory_type),
                kb_source: str_opt(kb_source),
                kb_author: str_opt(kb_author),
                kb_source_kb: str_opt(kb_source_kb),
                kb_source_artifact: str_opt(kb_source_artifact),
                kb_source_anchor: str_opt(kb_source_anchor),
            });
        }
    }
    out
}

/// Decode [`ChunkDoc`] rows (text + embedding) from a chunk-table projection.
fn batches_to_chunk_docs(batches: &[arrow::record_batch::RecordBatch]) -> Vec<ChunkDoc> {
    use arrow::array::{FixedSizeListArray, Float32Array, StringArray, UInt32Array};
    let mut out = Vec::new();
    for batch in batches {
        let Some(chunk_ids) = batch
            .column_by_name("chunk_id")
            .and_then(|c| c.as_any().downcast_ref::<StringArray>())
        else {
            continue;
        };
        let Some(doc_ids) = batch
            .column_by_name("doc_id")
            .and_then(|c| c.as_any().downcast_ref::<StringArray>())
        else {
            continue;
        };
        let Some(idxs) = batch
            .column_by_name("chunk_idx")
            .and_then(|c| c.as_any().downcast_ref::<UInt32Array>())
        else {
            continue;
        };
        let Some(texts) = batch
            .column_by_name("text")
            .and_then(|c| c.as_any().downcast_ref::<StringArray>())
        else {
            continue;
        };
        let emb_col = batch
            .column_by_name("embedding")
            .and_then(|c| c.as_any().downcast_ref::<FixedSizeListArray>());
        let emb_floats = emb_col.and_then(|e| {
            e.values()
                .as_any()
                .downcast_ref::<Float32Array>()
                .map(|f| (e, f))
        });
        for i in 0..batch.num_rows() {
            let embedding = emb_floats.and_then(|(emb, floats)| {
                if emb.is_null(i) {
                    return None;
                }
                let value_len = emb.value_length() as usize;
                let start = i * value_len;
                let mut v = Vec::with_capacity(value_len);
                for j in 0..value_len {
                    v.push(floats.value(start + j));
                }
                Some(v)
            });
            out.push(ChunkDoc {
                chunk_id: chunk_ids.value(i).to_string(),
                doc_id: doc_ids.value(i).to_string(),
                chunk_idx: idxs.value(i),
                text: texts.value(i).to_string(),
                embedding,
            });
        }
    }
    out
}

/// Bake-off A1: read the `embedding` column's `FixedSizeList<_, N>` width
/// from an opened lance table. Returns the dim as `i32` to match
/// `schema(dim)` / `docs_to_batches(_, dim)`. Returns `Error::Storage` if
/// the embedding column is missing or has an unexpected type — a sanity
/// guard against opening a table that wasn't built by this codebase.
async fn read_embedding_dim(table: &LanceTable) -> Result<i32> {
    let s = table
        .schema()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance schema: {e}")))?;
    let field = s.field_with_name("embedding").map_err(|e| {
        crate::Error::Storage(format!(
            "lance table missing `embedding` column (not built by this codebase?): {e}"
        ))
    })?;
    match field.data_type() {
        arrow::datatypes::DataType::FixedSizeList(_, n) => Ok(*n),
        other => Err(crate::Error::Storage(format!(
            "lance `embedding` column is {other:?}, expected FixedSizeList"
        ))),
    }
}

/// Take lance's own clean-up out of a table's settings.
///
/// Older versions of lance (4.0.0 for one) wrote it into every table they made:
/// on each twentieth commit remove the versions older than 14 days. Lance still
/// obeys that, and the commit then reads every manifest on disk before it
/// returns, inside the write that happened to be the twentieth. The storage
/// actor removes old versions sooner and beside the queue. Tables made by the
/// lance of today do not have the setting, and one that never had it or lost it
/// before costs no commit.
async fn drop_lance_auto_cleanup(table: &LanceTable) -> Result<()> {
    let Some(wrapper) = table.dataset() else {
        return Ok(());
    };
    let dataset = wrapper
        .get()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance dataset: {e}")))?;
    let settings: Vec<(String, Option<String>)> = dataset
        .config()
        .keys()
        .filter(|key| key.starts_with("lance.auto_cleanup."))
        .map(|key| (key.clone(), None))
        .collect();
    if settings.is_empty() {
        return Ok(());
    }
    let mut dataset = (*dataset).clone();
    dataset
        .update_config(settings)
        .await
        .map_err(|e| crate::Error::Storage(format!("lance update_config: {e}")))?;
    wrapper.update(dataset);
    Ok(())
}

/// v0.3: lazy schema migration. Lance `add_columns` is metadata-only
/// when the table is empty; on populated tables it scales with row
/// count but stays bounded (per spike-lance findings, lance 4.0.0 is
/// not affected by #3136). Idempotent — checks the schema first and
/// no-ops when all three columns are already present.
async fn ensure_atlas_columns(table: &LanceTable) -> Result<()> {
    let existing = table
        .schema()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance schema: {e}")))?;
    let names: std::collections::HashSet<&str> = existing
        .fields()
        .iter()
        .map(|f| f.name().as_str())
        .collect();
    let mut to_add: Vec<(String, String)> = Vec::new();
    if !names.contains("atlas_x") {
        to_add.push(("atlas_x".into(), "CAST(NULL AS FLOAT)".into()));
    }
    if !names.contains("atlas_y") {
        to_add.push(("atlas_y".into(), "CAST(NULL AS FLOAT)".into()));
    }
    if !names.contains("atlas_cluster") {
        to_add.push(("atlas_cluster".into(), "CAST(NULL AS SMALLINT)".into()));
    }
    if to_add.is_empty() {
        return Ok(());
    }
    table
        .add_columns()
        .transform(NewColumnTransform::SqlExpressions(to_add))
        .execute()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance atlas migration: {e}")))?;
    Ok(())
}

/// v0.6 I1 — add the gallery card counter columns. Idempotent (no-op
/// when all four columns are already present). The columns are
/// nullable so rows indexed before v0.6 stay valid; a `kb reindex`
/// pass populates them on rewrite.
async fn ensure_v6_columns(table: &LanceTable) -> Result<()> {
    let existing = table
        .schema()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance schema: {e}")))?;
    let names: std::collections::HashSet<&str> = existing
        .fields()
        .iter()
        .map(|f| f.name().as_str())
        .collect();
    let mut to_add: Vec<(String, String)> = Vec::new();
    if !names.contains("table_count") {
        to_add.push(("table_count".into(), "CAST(NULL AS INT UNSIGNED)".into()));
    }
    if !names.contains("code_block_count") {
        to_add.push((
            "code_block_count".into(),
            "CAST(NULL AS INT UNSIGNED)".into(),
        ));
    }
    if !names.contains("word_count") {
        to_add.push(("word_count".into(), "CAST(NULL AS INT UNSIGNED)".into()));
    }
    if !names.contains("longread") {
        to_add.push(("longread".into(), "CAST(NULL AS BOOLEAN)".into()));
    }
    if !names.contains("tags_csv") {
        to_add.push(("tags_csv".into(), "CAST(NULL AS STRING)".into()));
    }
    if to_add.is_empty() {
        return Ok(());
    }
    table
        .add_columns()
        .transform(NewColumnTransform::SqlExpressions(to_add))
        .execute()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance v6 migration: {e}")))?;
    Ok(())
}

/// v0.7 S1 — add the `kb_status` and `kb_severity` columns. Idempotent.
/// Both are nullable strings, populated via `<meta name="kb-status">` /
/// `<meta name="kb-severity">` on next index of each artifact.
async fn ensure_v7_kb_meta_columns(table: &LanceTable) -> Result<()> {
    let existing = table
        .schema()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance schema: {e}")))?;
    let names: std::collections::HashSet<&str> = existing
        .fields()
        .iter()
        .map(|f| f.name().as_str())
        .collect();
    let mut to_add: Vec<(String, String)> = Vec::new();
    if !names.contains("kb_status") {
        to_add.push(("kb_status".into(), "CAST(NULL AS STRING)".into()));
    }
    if !names.contains("kb_severity") {
        to_add.push(("kb_severity".into(), "CAST(NULL AS STRING)".into()));
    }
    if to_add.is_empty() {
        return Ok(());
    }
    table
        .add_columns()
        .transform(NewColumnTransform::SqlExpressions(to_add))
        .execute()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance v7 kb-meta migration: {e}")))?;
    Ok(())
}

/// v0.9 M1 — add the memory metas (`kb_salience` Float32, `kb_decay` +
/// `kb_supersedes` Utf8). Idempotent. Nullable, so rows indexed before
/// v0.9 stay valid; a `kb reindex` pass populates them on rewrite.
async fn ensure_v9_memory_columns(table: &LanceTable) -> Result<()> {
    let existing = table
        .schema()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance schema: {e}")))?;
    let names: std::collections::HashSet<&str> = existing
        .fields()
        .iter()
        .map(|f| f.name().as_str())
        .collect();
    let mut to_add: Vec<(String, String)> = Vec::new();
    if !names.contains("kb_salience") {
        to_add.push(("kb_salience".into(), "CAST(NULL AS FLOAT)".into()));
    }
    if !names.contains("kb_decay") {
        to_add.push(("kb_decay".into(), "CAST(NULL AS STRING)".into()));
    }
    if !names.contains("kb_supersedes") {
        to_add.push(("kb_supersedes".into(), "CAST(NULL AS STRING)".into()));
    }
    if to_add.is_empty() {
        return Ok(());
    }
    table
        .add_columns()
        .transform(NewColumnTransform::SqlExpressions(to_add))
        .execute()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance v9 memory migration: {e}")))?;
    Ok(())
}

/// v0.14 S1 — add the origin-session id column (`kb_session` Utf8).
/// Idempotent. Nullable, so rows indexed before v0.14 stay valid; a
/// `kb reindex` pass populates them on rewrite from the parser's
/// `<meta name="kb-session">` extraction.
async fn ensure_v14_session_column(table: &LanceTable) -> Result<()> {
    let existing = table
        .schema()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance schema: {e}")))?;
    let names: std::collections::HashSet<&str> = existing
        .fields()
        .iter()
        .map(|f| f.name().as_str())
        .collect();
    if names.contains("kb_session") {
        return Ok(());
    }
    table
        .add_columns()
        .transform(NewColumnTransform::SqlExpressions(vec![(
            "kb_session".into(),
            "CAST(NULL AS STRING)".into(),
        )]))
        .execute()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance v14 session migration: {e}")))?;
    Ok(())
}

/// v0.16 — add the persisted-content-hash column (`content_hash` Utf8).
/// Idempotent. Nullable: rows indexed before v0.16 stay NULL until a
/// reindex repopulates them. Used by the indexer's startup dedup cache
/// so `watch.create` envelopes from the watcher's initial walk no
/// longer re-embed unchanged artifacts on every daemon restart.
async fn ensure_v16_content_hash_column(table: &LanceTable) -> Result<()> {
    let existing = table
        .schema()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance schema: {e}")))?;
    let names: std::collections::HashSet<&str> = existing
        .fields()
        .iter()
        .map(|f| f.name().as_str())
        .collect();
    if names.contains("content_hash") {
        return Ok(());
    }
    table
        .add_columns()
        .transform(NewColumnTransform::SqlExpressions(vec![(
            "content_hash".into(),
            "CAST(NULL AS STRING)".into(),
        )]))
        .execute()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance v16 content_hash migration: {e}")))?;
    Ok(())
}

/// v0.15 — add the filesystem-btime column (`created_unix` Int64).
/// Idempotent. Nullable: rows on btime-less filesystems and rows
/// indexed before v0.15 stay NULL until a reindex captures
/// `metadata.created()` for them.
async fn ensure_v15_created_column(table: &LanceTable) -> Result<()> {
    let existing = table
        .schema()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance schema: {e}")))?;
    let names: std::collections::HashSet<&str> = existing
        .fields()
        .iter()
        .map(|f| f.name().as_str())
        .collect();
    if names.contains("created_unix") {
        return Ok(());
    }
    table
        .add_columns()
        .transform(NewColumnTransform::SqlExpressions(vec![(
            "created_unix".into(),
            "CAST(NULL AS BIGINT)".into(),
        )]))
        .execute()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance v15 created migration: {e}")))?;
    Ok(())
}

/// N-track — add the GFM task-list progress columns (`task_done`,
/// `task_total`, both nullable UInt32). Idempotent. Old rows stay NULL
/// until a reindex counts their checkboxes; notes get real counts on their
/// first index.
async fn ensure_v17_task_columns(table: &LanceTable) -> Result<()> {
    let existing = table
        .schema()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance schema: {e}")))?;
    let names: std::collections::HashSet<&str> = existing
        .fields()
        .iter()
        .map(|f| f.name().as_str())
        .collect();
    let mut to_add: Vec<(String, String)> = Vec::new();
    if !names.contains("task_done") {
        to_add.push(("task_done".into(), "CAST(NULL AS INT UNSIGNED)".into()));
    }
    if !names.contains("task_total") {
        to_add.push(("task_total".into(), "CAST(NULL AS INT UNSIGNED)".into()));
    }
    if to_add.is_empty() {
        return Ok(());
    }
    table
        .add_columns()
        .transform(NewColumnTransform::SqlExpressions(to_add))
        .execute()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance v17 task migration: {e}")))?;
    Ok(())
}

/// RA4 — add the one-line memory summary column (`kb_summary` Utf8).
/// Idempotent. Nullable, so rows indexed before RA4 stay valid; a
/// `kb reindex` pass populates them on rewrite from the parser's
/// `<meta name="kb-summary">` extraction.
async fn ensure_v18_summary_column(table: &LanceTable) -> Result<()> {
    let existing = table
        .schema()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance schema: {e}")))?;
    let names: std::collections::HashSet<&str> = existing
        .fields()
        .iter()
        .map(|f| f.name().as_str())
        .collect();
    if names.contains("kb_summary") {
        return Ok(());
    }
    table
        .add_columns()
        .transform(NewColumnTransform::SqlExpressions(vec![(
            "kb_summary".into(),
            "CAST(NULL AS STRING)".into(),
        )]))
        .execute()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance v18 summary migration: {e}")))?;
    Ok(())
}

/// MI-W3.3a / MI-W3.4 — add the optional memory-type + trust-source
/// columns (`kb_memory_type`, `kb_source`, both Utf8). Idempotent, same
/// bundled-columns shape as `ensure_v9_memory_columns`. Nullable, so rows
/// indexed before this migration stay valid; a `kb reindex` pass populates
/// them on rewrite from the parser's `<meta name="kb-memory-type">` /
/// `<meta name="kb-source">` extraction.
async fn ensure_mi_w3_memory_type_and_source_columns(table: &LanceTable) -> Result<()> {
    let existing = table
        .schema()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance schema: {e}")))?;
    let names: std::collections::HashSet<&str> = existing
        .fields()
        .iter()
        .map(|f| f.name().as_str())
        .collect();
    let mut to_add: Vec<(String, String)> = Vec::new();
    if !names.contains("kb_memory_type") {
        to_add.push(("kb_memory_type".into(), "CAST(NULL AS STRING)".into()));
    }
    if !names.contains("kb_source") {
        to_add.push(("kb_source".into(), "CAST(NULL AS STRING)".into()));
    }
    if to_add.is_empty() {
        return Ok(());
    }
    table
        .add_columns()
        .transform(NewColumnTransform::SqlExpressions(to_add))
        .execute()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance memory-type/source migration: {e}")))?;
    Ok(())
}

/// CT-A1 (U3 parse-back) — add the optional highlight-provenance columns
/// (`kb_author`, `kb_source_kb`, `kb_source_artifact`, `kb_source_anchor`,
/// all Utf8). Idempotent, same bundled-columns shape as
/// `ensure_mi_w3_memory_type_and_source_columns`. Nullable, so rows indexed
/// before this migration stay valid; a `kb reindex` pass populates them on
/// rewrite from the parser's `<meta name="kb-author">` /
/// `<meta name="kb-source-kb">` / `<meta name="kb-source-artifact">` /
/// `<meta name="kb-source-anchor">` extraction.
async fn ensure_u3_provenance_columns(table: &LanceTable) -> Result<()> {
    let existing = table
        .schema()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance schema: {e}")))?;
    let names: std::collections::HashSet<&str> = existing
        .fields()
        .iter()
        .map(|f| f.name().as_str())
        .collect();
    let mut to_add: Vec<(String, String)> = Vec::new();
    if !names.contains("kb_author") {
        to_add.push(("kb_author".into(), "CAST(NULL AS STRING)".into()));
    }
    if !names.contains("kb_source_kb") {
        to_add.push(("kb_source_kb".into(), "CAST(NULL AS STRING)".into()));
    }
    if !names.contains("kb_source_artifact") {
        to_add.push(("kb_source_artifact".into(), "CAST(NULL AS STRING)".into()));
    }
    if !names.contains("kb_source_anchor") {
        to_add.push(("kb_source_anchor".into(), "CAST(NULL AS STRING)".into()));
    }
    if to_add.is_empty() {
        return Ok(());
    }
    table
        .add_columns()
        .transform(NewColumnTransform::SqlExpressions(to_add))
        .execute()
        .await
        .map_err(|e| crate::Error::Storage(format!("lance U3 provenance migration: {e}")))?;
    Ok(())
}

/// OL FX1 — collapse a batch to one doc per `id`, the LAST occurrence
/// winning, keeping first-seen order for the surviving ids.
fn last_wins_by_id(docs: &[Doc]) -> Vec<Doc> {
    let mut last: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (i, d) in docs.iter().enumerate() {
        last.insert(d.id.as_str(), i);
    }
    if last.len() < docs.len() {
        tracing::warn!(
            batch = docs.len(),
            distinct = last.len(),
            "upsert_docs: batch repeated an artifact id; keeping the last occurrence per id",
        );
    }
    docs.iter()
        .enumerate()
        .filter(|(i, d)| last.get(d.id.as_str()) == Some(i))
        .map(|(_, d)| d.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::schema::Doc;

    fn fixture_doc(id: &str, title: &str, body: &str) -> Doc {
        let mut d = Doc::placeholder(id, format!("/tmp/{id}.html"));
        d.title = title.into();
        d.body = body.into();
        d
    }

    #[test]
    fn a_table_without_vectors_is_too_little_data_not_a_failure() {
        for said in [
            "lance error: Unprocessable: KMeans cannot train 158 centroids with 0 vectors; choose a smaller K (< 0)",
            "Not enough rows to train PQ. Requires 256 rows but only 1 available",
        ] {
            assert!(refuses_sparse_data(said), "{said}");
        }
        assert!(!refuses_sparse_data("lance error: IO error: disk is full"));
    }

    // OL FX1 — one artifact, one row. A single `merge_insert` whose SOURCE
    // carries the same key twice has no matched target row, so lance inserts
    // both: two concurrent walks of one path landing in one prepared batch
    // used to leave two physical rows for one id.
    #[tokio::test]
    async fn upsert_docs_with_a_repeated_id_in_one_batch_leaves_one_row() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let mut older = fixture_doc("dup", "Older", "old body");
        older.indexed_at_unix = 100;
        let mut newer = fixture_doc("dup", "Newer", "new body");
        newer.indexed_at_unix = 200;
        s.upsert_docs(&[older, fixture_doc("other", "Other", "x"), newer])
            .await
            .unwrap();
        assert_eq!(s.count_rows().await.unwrap(), 2, "one row per id");
        let kept = s.get_full_doc("dup").await.unwrap().unwrap();
        assert_eq!(kept.title, "Newer", "the last occurrence in the batch wins");
    }

    // OL FX1 — after ANY sequence of upserts there is one row per id.
    #[tokio::test]
    async fn sequential_upserts_of_one_id_keep_one_row() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        for i in 0..5 {
            s.upsert_docs(&[fixture_doc("same", &format!("T{i}"), "b")])
                .await
                .unwrap();
        }
        assert_eq!(s.count_rows().await.unwrap(), 1);
    }

    // OL FX1 — repair: a table that ALREADY holds duplicate rows (written
    // before the batch dedupe, planted here straight through `merge_insert`)
    // is healed by `dedupe_docs`, keeping the newest `indexed_at_unix`.
    #[tokio::test]
    async fn dedupe_docs_removes_existing_duplicate_rows_keeping_the_newest() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let mut older = fixture_doc("dup", "Older", "old body");
        older.indexed_at_unix = 100;
        let mut newer = fixture_doc("dup", "Newer", "new body");
        newer.indexed_at_unix = 200;
        let solo = fixture_doc("solo", "Solo", "s");
        s.plant_raw_rows_for_test(&[older, newer, solo]).await;
        assert_eq!(s.count_rows().await.unwrap(), 3, "setup: duplicate planted");

        assert_eq!(s.dedupe_docs().await.unwrap(), 1, "one surplus row removed");
        assert_eq!(s.count_rows().await.unwrap(), 2);
        let kept = s.get_full_doc("dup").await.unwrap().unwrap();
        assert_eq!(kept.title, "Newer");
        // Idempotent on a clean table.
        assert_eq!(s.dedupe_docs().await.unwrap(), 0);
    }

    // OL FX1 — rows with an exactly tied `indexed_at_unix` can only be told
    // apart by scan order; the repair still leaves one row, the later-scanned.
    #[tokio::test]
    async fn dedupe_docs_collapses_an_exact_timestamp_tie() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let mut a = fixture_doc("tie", "First", "a");
        a.indexed_at_unix = 50;
        let mut b = fixture_doc("tie", "Second", "b");
        b.indexed_at_unix = 50;
        let mut old = fixture_doc("tie", "Oldest", "o");
        old.indexed_at_unix = 10;
        s.plant_raw_rows_for_test(&[old, a, b]).await;
        assert_eq!(s.dedupe_docs().await.unwrap(), 2);
        assert_eq!(s.count_rows().await.unwrap(), 1);
        assert_eq!(
            s.get_full_doc("tie").await.unwrap().unwrap().title,
            "Second"
        );
    }

    // Q-track (board B1) — `get_bodies_by_ids` projects the FULL `body`
    // column, distinct from `get_by_ids`'s capped `body_text_excerpt`
    // (`DocSummary::summary`). Confirms both the projection and the
    // id-allowlist (a non-alnum/dash id is dropped, not errored).
    #[tokio::test]
    async fn get_bodies_by_ids_projects_full_body_not_the_excerpt() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let long_body = "word ".repeat(200); // far past the ~400-char excerpt cap
        s.upsert_docs(&[
            fixture_doc("a", "Doc A", &long_body),
            fixture_doc("b", "Doc B", "short body b"),
        ])
        .await
        .unwrap();

        let pairs = s
            .get_bodies_by_ids(&["a".to_string(), "b".to_string(), "missing".to_string()])
            .await
            .unwrap();
        assert_eq!(
            pairs.len(),
            2,
            "unknown id must be silently absent: {pairs:?}"
        );
        let by_id: std::collections::HashMap<_, _> = pairs.into_iter().collect();
        assert_eq!(
            by_id.get("a").unwrap(),
            &long_body,
            "full body, not truncated"
        );
        assert_eq!(by_id.get("b").unwrap(), "short body b");

        // An id outside the `[A-Za-z0-9-]` allowlist is dropped, not an error.
        let pairs = s
            .get_bodies_by_ids(&["a; DROP TABLE artifacts".to_string()])
            .await
            .unwrap();
        assert!(pairs.is_empty());
    }

    // W2.3a — `embedding_by_id` / `embeddings_by_ids`.

    #[tokio::test]
    async fn embedding_by_id_returns_the_vector_and_none_for_unknown_or_bad_id() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[doc_with_embedding("a", "Doc A", "alpha content")])
            .await
            .unwrap();

        let v = s.embedding_by_id("a").await.unwrap();
        assert_eq!(v.as_ref().map(|v| v.len()), Some(384));

        assert!(s.embedding_by_id("missing").await.unwrap().is_none());
        // Outside the `[A-Za-z0-9-]` allowlist — dropped, not an error.
        assert!(s
            .embedding_by_id("a; DROP TABLE artifacts")
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn embeddings_by_ids_resolves_many_in_one_scan() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[
            doc_with_embedding("a", "Doc A", "alpha content"),
            doc_with_embedding("b", "Doc B", "beta content"),
        ])
        .await
        .unwrap();

        let pairs = s
            .embeddings_by_ids(&["a".to_string(), "b".to_string(), "missing".to_string()])
            .await
            .unwrap();
        assert_eq!(pairs.len(), 2, "unknown id must be silently absent");
        let by_id: std::collections::HashMap<_, _> = pairs.into_iter().collect();
        assert_eq!(by_id.get("a").unwrap().len(), 384);
        assert_eq!(by_id.get("b").unwrap().len(), 384);
        assert_ne!(
            by_id.get("a").unwrap(),
            by_id.get("b").unwrap(),
            "distinct docs embed to distinct vectors"
        );

        // Empty input never scans.
        assert!(s.embeddings_by_ids(&[]).await.unwrap().is_empty());
    }

    // W2.11 — `prompt_by_id`.

    #[tokio::test]
    async fn prompt_by_id_projects_prompt_and_size_and_is_honest_about_absence() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let mut with_prompt = fixture_doc("a", "Doc A", "alpha content");
        with_prompt.prompt = Some("write a haiku about rust".into());
        with_prompt.prompt_size_bytes = with_prompt.prompt.as_ref().unwrap().len() as u32;
        let without_prompt = fixture_doc("b", "Doc B", "beta content"); // prompt: None by default
        s.upsert_docs(&[with_prompt, without_prompt]).await.unwrap();

        let (text, size) = s.prompt_by_id("a").await.unwrap().unwrap();
        assert_eq!(text, "write a haiku about rust");
        assert_eq!(size, text.len() as u32);

        // A doc that exists but never had a `<template id="kb-prompt">` —
        // the caller's own `get_by_id` existence check (not this fn)
        // distinguishes this from an unknown id; both surface `None` here.
        assert!(s.prompt_by_id("b").await.unwrap().is_none());
        assert!(s.prompt_by_id("missing").await.unwrap().is_none());
        // Outside the `[A-Za-z0-9-]` allowlist — dropped, not an error.
        assert!(s
            .prompt_by_id("a; DROP TABLE artifacts")
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn open_creates_dataset_if_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let storage = Storage::open(tmp.path(), None).await.unwrap();
        assert_eq!(storage.count_rows().await.unwrap(), 0);
        // No `embedding_model` configured → default-model dim (384) bakes
        // into the fresh schema so the column is well-formed.
        assert_eq!(storage.dim(), 384);
    }

    // ---- SQ5: passage/chunk table round-trip ----

    fn unit_vec(dim: usize, hot: usize) -> Vec<f32> {
        let mut v = vec![0.0f32; dim];
        v[hot] = 1.0;
        v
    }

    fn chunk(id: &str, idx: u32, emb: Vec<f32>) -> crate::storage::schema::ChunkDoc {
        crate::storage::schema::ChunkDoc {
            chunk_id: format!("{id}#{idx}"),
            doc_id: id.into(),
            chunk_idx: idx,
            text: format!("{id} passage {idx}"),
            embedding: Some(emb),
        }
    }

    #[tokio::test]
    async fn chunk_upsert_and_vector_query_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), Some(384)).await.unwrap();
        s.upsert_docs(&[
            fixture_doc("d1", "Doc One", "alpha"),
            fixture_doc("d2", "Doc Two", "beta"),
        ])
        .await
        .unwrap();
        let v1 = unit_vec(384, 0);
        let v2 = unit_vec(384, 1);
        s.upsert_chunks("d1", &[chunk("d1", 0, v1.clone())])
            .await
            .unwrap();
        s.upsert_chunks("d2", &[chunk("d2", 0, v2)]).await.unwrap();

        // Query near d1's chunk → d1 ranks first, carries a score.
        let hits = s.chunk_vector_query(&v1, 50, 10).await.unwrap();
        assert!(!hits.is_empty(), "chunk query returned no hits");
        assert_eq!(hits[0].id, "d1", "nearest chunk's doc should rank first");
        // Squared L2: 0 to its own vector, 2 to an orthogonal unit vector.
        let scores: Vec<f32> = hits.iter().map(|h| h.score.unwrap()).collect();
        assert_eq!(scores.len(), 2);
        assert!((scores[0] - 1.0).abs() < 1e-6, "{scores:?}");
        assert!((scores[1] - 1.0 / 3.0).abs() < 1e-6, "{scores:?}");
    }

    // SC2 (verify) — `finish_indexed_doc` calls `upsert_chunks` once PER
    // DOC (never batched across an ingest group, unlike GC-B7's
    // `upsert_docs`), and `upsert_chunks` itself does one append
    // per call. Confirms the `compact_all`'s own comment ("it accumulates
    // fragments per upsert just like the doc table") with a real fragment
    // count: N per-doc chunk upserts commit N chunk-table fragments,
    // mirroring the pre-GC-B7 doc-table growth
    // (`compact_all_round_trip`'s "each upsert creates its own fragment").
    // Reachability check, not a regression test — chunking is opt-in
    // (`chunked_embeddings` defaults to `false`, config.rs) and no kb in
    // the fleet's `kb.toml` turns it on, so this growth is currently
    // unexercised in prod; kept as a `#[ignore]`d instrument, not a gate.
    #[tokio::test]
    #[ignore = "instrumentation, not a regression gate — see SC2 phase notes"]
    async fn chunk_table_fragments_grow_one_per_doc_upsert() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), Some(384)).await.unwrap();
        const N: usize = 40;
        let docs: Vec<Doc> = (0..N)
            .map(|i| fixture_doc(&format!("d{i}"), &format!("Doc {i}"), &format!("body {i}")))
            .collect();
        // Doc rows land in ONE merge_insert (GC-B7 already batches this).
        s.upsert_docs(&docs).await.unwrap();
        // Chunk writes mirror `finish_indexed_doc`: one `upsert_chunks`
        // call per doc, each its own append.
        for i in 0..N {
            let id = format!("d{i}");
            let v = unit_vec(384, i % 384);
            s.upsert_chunks(&id, &[chunk(&id, 0, v)]).await.unwrap();
        }
        let chunk_stats = s
            .chunk_table
            .stats()
            .await
            .expect("chunk table stats")
            .fragment_stats;
        println!(
            "SC2 evidence: {N} per-doc upsert_chunks calls -> chunk_table fragments={} (rows={})",
            chunk_stats.num_fragments,
            s.chunk_table.count_rows(None).await.unwrap_or(0),
        );
        assert!(
            chunk_stats.num_fragments as usize >= N,
            "expected >= {N} chunk-table fragments (one per per-doc upsert_chunks call), got {}",
            chunk_stats.num_fragments
        );
    }

    // GC-B1 — the max-pooled `best` list (line ~1030) is built by iterating
    // the KNN stream and sorted by distance only; two docs whose nearest
    // chunk sits at the EXACT same pooled distance (identical chunk
    // embeddings here) must not resolve via the stream's physical order,
    // which decides who survives `truncate`.
    #[test]
    fn chunk_vector_tie_order_is_insertion_order_independent() {
        use crate::test_support::assert_order_independent;
        let rows = vec!["z_tie", "b_tie"];
        assert_order_independent(&rows, 6, |doc_ids| {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let tmp = tempfile::tempdir().unwrap();
                let s = Storage::open(tmp.path(), Some(384)).await.unwrap();
                let v = unit_vec(384, 0);
                for id in &doc_ids {
                    s.upsert_docs(&[fixture_doc(id, id, id)]).await.unwrap();
                    s.upsert_chunks(id, &[chunk(id, 0, v.clone())])
                        .await
                        .unwrap();
                }
                s.chunk_vector_query(&v, 50, 10)
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|h| h.id)
                    .collect::<Vec<_>>()
            })
        });
    }

    #[tokio::test]
    async fn chunk_query_empty_table_is_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), Some(384)).await.unwrap();
        assert!(s
            .chunk_vector_query(&unit_vec(384, 0), 50, 10)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn delete_by_id_cascades_chunks() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), Some(384)).await.unwrap();
        s.upsert_docs(&[fixture_doc("d1", "T", "b")]).await.unwrap();
        let v = unit_vec(384, 0);
        s.upsert_chunks("d1", &[chunk("d1", 0, v.clone())])
            .await
            .unwrap();
        assert!(!s.chunk_vector_query(&v, 50, 10).await.unwrap().is_empty());
        s.delete_by_id("d1").await.unwrap();
        assert!(
            s.chunk_vector_query(&v, 50, 10).await.unwrap().is_empty(),
            "delete_by_id must cascade the doc's chunks"
        );
    }

    #[tokio::test]
    async fn reupsert_chunks_replaces_not_appends() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), Some(384)).await.unwrap();
        s.upsert_docs(&[fixture_doc("d1", "T", "b")]).await.unwrap();
        let v = unit_vec(384, 0);
        // First: 3 chunks. Then re-upsert with 1 chunk → old 3 must be gone.
        s.upsert_chunks(
            "d1",
            &[
                chunk("d1", 0, v.clone()),
                chunk("d1", 1, v.clone()),
                chunk("d1", 2, v.clone()),
            ],
        )
        .await
        .unwrap();
        s.upsert_chunks("d1", &[chunk("d1", 0, v.clone())])
            .await
            .unwrap();
        // Only one doc resolves; no stale chunks blow up the resolve.
        let hits = s.chunk_vector_query(&v, 50, 10).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "d1");
        assert_eq!(s.list_chunks_for_doc("d1").await.unwrap().len(), 1);
    }

    async fn fragment_ids(table: &LanceTable) -> Vec<u64> {
        let dataset = table.dataset().unwrap().get().await.unwrap();
        dataset.fragments().iter().map(|f| f.id).collect()
    }

    /// A chunk fragment that has reached the target size is never written
    /// again: later passes merge only the small ones behind it.
    #[tokio::test]
    async fn compaction_leaves_full_chunk_fragments_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), Some(8)).await.unwrap();
        let v = unit_vec(8, 0);
        let full: Vec<ChunkDoc> = (0..COMPACT_TARGET_ROWS_PER_FRAGMENT as u32)
            .map(|i| chunk("big", i, v.clone()))
            .collect();
        s.upsert_chunks("big", &full).await.unwrap();
        s.compact_all().await.unwrap();
        let before = fragment_ids(&s.chunk_table).await;
        assert_eq!(before.len(), 1);

        for id in ["s1", "s2"] {
            s.upsert_chunks(id, &[chunk(id, 0, v.clone())])
                .await
                .unwrap();
        }
        s.compact_all().await.unwrap();
        let after = fragment_ids(&s.chunk_table).await;
        assert_eq!(after.len(), 2, "the two small fragments became one");
        assert!(after.contains(&before[0]), "the full one was not rewritten");

        s.compact_all().await.unwrap();
        assert_eq!(fragment_ids(&s.chunk_table).await, after);
        assert_eq!(
            s.chunk_table.count_rows(None).await.unwrap(),
            COMPACT_TARGET_ROWS_PER_FRAGMENT + 2
        );
    }

    // ---- Bake-off A1: dim guard / multi-dim round-trip ----

    #[tokio::test]
    async fn open_creates_768_dim_dataset_when_configured() {
        let tmp = tempfile::tempdir().unwrap();
        let storage = Storage::open(tmp.path(), Some(768)).await.unwrap();
        assert_eq!(storage.dim(), 768);
        // Schema must reflect the configured dim, not the default.
        let s = storage.table.schema().await.unwrap();
        let f = s.field_with_name("embedding").unwrap();
        match f.data_type() {
            arrow::datatypes::DataType::FixedSizeList(_, n) => assert_eq!(*n, 768),
            other => panic!("expected FixedSizeList(_, 768), got {other:?}"),
        }
    }

    #[tokio::test]
    async fn upsert_with_768_dim_doc_round_trips() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), Some(768)).await.unwrap();
        let mut d = fixture_doc("d768", "Hello", "world");
        d.embedding = Some(vec![0.1; 768]);
        s.upsert_docs(&[d]).await.unwrap();
        assert_eq!(s.count_rows().await.unwrap(), 1);
        let pairs = s.list_embeddings().await.unwrap();
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].1.len(), 768);
    }

    #[tokio::test]
    async fn upsert_with_1024_dim_doc_round_trips() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), Some(1024)).await.unwrap();
        let mut d = fixture_doc("d1024", "Hello", "world");
        d.embedding = Some(vec![0.2; 1024]);
        s.upsert_docs(&[d]).await.unwrap();
        assert_eq!(s.count_rows().await.unwrap(), 1);
        let pairs = s.list_embeddings().await.unwrap();
        assert_eq!(pairs[0].1.len(), 1024);
    }

    #[tokio::test]
    async fn open_rejects_when_disk_dim_mismatches_config_dim() {
        let tmp = tempfile::tempdir().unwrap();
        // Create at 384 first.
        {
            let _ = Storage::open(tmp.path(), Some(384)).await.unwrap();
        }
        // Reopening with a different config dim must refuse — the dataset
        // would silently corrupt on the next upsert if we let it through.
        // `Storage` doesn't implement Debug, so unwrap the Result by hand.
        let err = match Storage::open(tmp.path(), Some(768)).await {
            Ok(_) => panic!("dim mismatch should have been rejected"),
            Err(e) => e,
        };
        let msg = err.to_string();
        assert!(
            msg.contains("384") && msg.contains("768"),
            "error must surface both dims, got: {msg}"
        );
        assert!(
            matches!(err, crate::Error::Config(_)),
            "expected Error::Config, got {err:?}"
        );
    }

    #[tokio::test]
    async fn open_accepts_when_config_dim_is_none_regardless_of_disk_dim() {
        let tmp = tempfile::tempdir().unwrap();
        // Create at 768.
        {
            let _ = Storage::open(tmp.path(), Some(768)).await.unwrap();
        }
        // Reopening with None must trust the disk (the embed-less kb path
        // where the operator hasn't wired an embedder yet).
        let s = Storage::open(tmp.path(), None).await.unwrap();
        assert_eq!(s.dim(), 768);
    }

    #[tokio::test]
    async fn upsert_with_wrong_dim_returns_storage_error_not_panic() {
        // The kb is 384-dim on disk; passing a 768-dim doc must surface
        // as Error::Storage from `docs_to_batches`, NOT crash the actor.
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), Some(384)).await.unwrap();
        let mut d = fixture_doc("oops", "Hello", "world");
        d.embedding = Some(vec![0.0; 768]);
        let err = match s.upsert_docs(&[d]).await {
            Ok(_) => panic!("wrong-dim upsert should have failed"),
            Err(e) => e,
        };
        assert!(matches!(err, crate::Error::Storage(_)));
        let msg = err.to_string();
        assert!(msg.contains("oops"), "must name the offending doc: {msg}");
    }

    #[tokio::test]
    async fn open_then_reopen_preserves_rows() {
        let tmp = tempfile::tempdir().unwrap();
        {
            let s = Storage::open(tmp.path(), None).await.unwrap();
            s.upsert_docs(&[fixture_doc("a", "Hello", "world")])
                .await
                .unwrap();
            assert_eq!(s.count_rows().await.unwrap(), 1);
        }
        let s2 = Storage::open(tmp.path(), None).await.unwrap();
        assert_eq!(s2.count_rows().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn upsert_replaces_by_id() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[fixture_doc("a", "First", "v1")])
            .await
            .unwrap();
        s.upsert_docs(&[fixture_doc("a", "Second", "v2")])
            .await
            .unwrap();
        assert_eq!(s.count_rows().await.unwrap(), 1, "upsert, not append");
        // merge_insert updates the matched row in place — the surviving
        // row carries the v2 content, not a stale or missing one.
        let hit = s.get_by_id("a").await.unwrap().expect("row a present");
        assert_eq!(hit.title, "Second");
    }

    #[tokio::test]
    async fn upsert_mixed_insert_and_update_in_one_call() {
        // merge_insert: a batch that both updates an existing id and
        // inserts a new one lands atomically as one operation.
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[fixture_doc("a", "A1", "v1")])
            .await
            .unwrap();
        s.upsert_docs(&[fixture_doc("a", "A2", "v2"), fixture_doc("b", "B1", "v1")])
            .await
            .unwrap();
        assert_eq!(s.count_rows().await.unwrap(), 2);
        assert_eq!(
            s.get_by_id("a").await.unwrap().expect("a").title,
            "A2",
            "existing id updated"
        );
        assert_eq!(
            s.get_by_id("b").await.unwrap().expect("b").title,
            "B1",
            "new id inserted"
        );
    }

    #[tokio::test]
    async fn delete_by_id_removes_row() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[
            fixture_doc("a", "A", "alpha"),
            fixture_doc("b", "B", "beta"),
        ])
        .await
        .unwrap();
        s.delete_by_id("a").await.unwrap();
        assert_eq!(s.count_rows().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn get_by_source_path_round_trips() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[
            fixture_doc("a", "A", "alpha"),
            fixture_doc("b", "B", "beta"),
        ])
        .await
        .unwrap();
        let hit = s.get_by_source_path("/tmp/b.html").await.unwrap();
        assert_eq!(hit.map(|d| d.id), Some("b".into()));
    }

    #[tokio::test]
    async fn get_by_source_path_misses_when_no_row() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[fixture_doc("a", "A", "alpha")])
            .await
            .unwrap();
        assert!(s
            .get_by_source_path("/tmp/missing.html")
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn get_by_source_path_escapes_apostrophes() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let mut d = fixture_doc("q", "Quoted", "alpha");
        d.path = "/tmp/it's-fine.html".into();
        s.upsert_docs(&[d]).await.unwrap();
        let hit = s.get_by_source_path("/tmp/it's-fine.html").await.unwrap();
        assert_eq!(hit.map(|d| d.id), Some("q".into()));
    }

    #[tokio::test]
    async fn list_docs_by_path_suffix_is_literal_segment_aligned_and_uncapped() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        // 250 newer docs around the ones under test: a scan of the newest few
        // hundred rows would miss them.
        let mut docs: Vec<Doc> = (0..250)
            .map(|i| {
                let mut d = fixture_doc(&format!("filler{i}"), "Filler", "x");
                d.indexed_at_unix = 1_000 + i;
                d
            })
            .collect();
        for (id, path, at) in [
            ("one", "/kb/a/my_note.html", 1),
            ("wild", "/kb/a/myXnote.html", 2),
            ("part", "/kb/a/not-my_note.html", 3),
            ("quote", "/kb/a/it's.html", 4),
            ("old", "/kb/b/same.html", 5),
            ("new", "/kb/c/same.html", 6),
        ] {
            let mut d = fixture_doc(id, id, "x");
            d.path = path.into();
            d.indexed_at_unix = at;
            docs.push(d);
        }
        s.upsert_docs(&docs).await.unwrap();
        for (suffix, want) in [
            ("my_note.html", vec!["one"]),
            ("it's.html", vec!["quote"]),
            ("same.html", vec!["new", "old"]),
            ("b/same.html", vec!["old"]),
            ("absent.html", vec![]),
            ("", vec![]),
        ] {
            let got = s.list_docs_by_path_suffix(suffix).await.unwrap();
            let ids: Vec<&str> = got.iter().map(|d| d.id.as_str()).collect();
            assert_eq!(ids, want, "{suffix:?}");
        }
    }

    /// The prefix is a literal: a quote does not end it and `_` / `%` are not
    /// wildcards. The same rows come back with and without the `path` index.
    #[tokio::test]
    async fn list_docs_by_path_prefix_is_literal() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let docs: Vec<Doc> = [
            ("in1", "/kb/it's/hand_off/a.html"),
            ("in2", "/kb/it's/hand_off/deep/b.html"),
            ("sibling", "/kb/it's/hand_off_x/a.html"),
            ("wild", "/kb/it's/handXoff/a.html"),
            ("tail", "/other/kb/it's/hand_off/a.html"),
        ]
        .into_iter()
        .map(|(id, path)| {
            let mut d = fixture_doc(id, "Title", "x");
            d.path = path.into();
            d.mtime_unix = 7;
            d.kb_session = Some("s1".into());
            d
        })
        .collect();
        s.upsert_docs(&docs).await.unwrap();
        for indexed in [false, true] {
            if indexed {
                s.update_fts_index().await.unwrap();
            }
            for (dir, want) in [
                ("/kb/it's/hand_off/", vec!["in1", "in2"]),
                ("/kb/it's/hand%/", vec![]),
                ("/absent/", vec![]),
                ("", vec![]),
            ] {
                let mut got = s.list_docs_by_path_prefix(dir).await.unwrap();
                got.sort_by(|a, b| a.id.cmp(&b.id));
                let ids: Vec<&str> = got.iter().map(|d| d.id.as_str()).collect();
                assert_eq!(ids, want, "{dir:?}, indexed: {indexed}");
                for d in &got {
                    assert_eq!(
                        (d.mtime_unix, d.kb_session.as_deref()),
                        (Some(7), Some("s1"))
                    );
                }
            }
        }
    }

    /// The wikilink resolver takes the first match, so both listings must agree
    /// on the order, ties included.
    #[tokio::test]
    async fn list_link_names_follows_the_order_of_list_docs() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        for (id, at) in [("m", 5), ("z", 9), ("b", 5), ("a", 5), ("k", 1)] {
            let mut d = fixture_doc(id, &format!("title {id}"), "x");
            d.indexed_at_unix = at;
            s.upsert_docs(&[d]).await.unwrap();
        }
        let want: Vec<(String, String, String)> = s
            .list_docs(u32::MAX)
            .await
            .unwrap()
            .into_iter()
            .map(|d| (d.id, d.path, d.title))
            .collect();
        let got = s.list_link_names().await.unwrap();
        assert_eq!(got, want);
        let ids: Vec<&str> = got.iter().map(|r| r.0.as_str()).collect();
        assert_eq!(ids, ["z", "a", "b", "m", "k"]);
    }

    // ---- R4: centralized lance-filter literal escaping ----

    #[test]
    fn escape_literal_doubles_single_quotes() {
        assert_eq!(escape_literal("plain"), "plain");
        assert_eq!(escape_literal("it's"), "it''s");
        // Already-doubled input doubles again (it's a byte transform, not an
        // un-escape): two quotes → four.
        assert_eq!(escape_literal("a''b"), "a''''b");
        assert_eq!(escape_literal("'"), "''");
        assert_eq!(escape_literal(""), "");
        // Unicode + spaces pass through untouched — only the quote is special.
        assert_eq!(escape_literal("caffè d'oro"), "caffè d''oro");
        // A classic injection attempt is neutralised into an inert literal.
        assert_eq!(escape_literal("x' OR '1'='1"), "x'' OR ''1''=''1");
    }

    #[test]
    fn filter_eq_builds_escaped_equality() {
        assert_eq!(filter_eq("id", "abc"), "id = 'abc'");
        assert_eq!(
            filter_eq("path", "/tmp/it's.html"),
            "path = '/tmp/it''s.html'"
        );
        // The column name is hardcoded by callers and interpolated verbatim.
        assert_eq!(filter_eq("kb_session", "s'1"), "kb_session = 's''1'");
    }

    #[tokio::test]
    async fn delete_by_path_with_apostrophe_deletes_only_that_row() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let mut quoted = fixture_doc("q", "Quoted", "alpha");
        quoted.path = "/tmp/it's-fine.html".into();
        let mut plain = fixture_doc("p", "Plain", "beta");
        plain.path = "/tmp/plain.html".into();
        s.upsert_docs(&[quoted, plain]).await.unwrap();
        assert_eq!(s.count_rows().await.unwrap(), 2);

        // The escaped predicate must match EXACTLY the quote-containing row —
        // not error, not match everything, not miss.
        s.delete_by_path("/tmp/it's-fine.html").await.unwrap();
        assert_eq!(s.count_rows().await.unwrap(), 1);
        assert!(s
            .get_by_source_path("/tmp/it's-fine.html")
            .await
            .unwrap()
            .is_none());
        assert_eq!(
            s.get_by_source_path("/tmp/plain.html")
                .await
                .unwrap()
                .map(|d| d.id),
            Some("p".into())
        );
    }

    #[tokio::test]
    async fn bm25_returns_match() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[
            fixture_doc(
                "a",
                "Borrow Checker",
                "Drag and resolve lifetime conflicts in real time.",
            ),
            fixture_doc(
                "b",
                "Cost of Abstraction",
                "Iterators and closures cost nothing at runtime.",
            ),
            fixture_doc("c", "Field Guide to Errors", "Panics are not errors."),
        ])
        .await
        .unwrap();
        s.update_fts_index().await.unwrap();

        let hits = s.bm25_query("borrow", 5, false).await.unwrap();
        assert!(!hits.is_empty(), "expected at least one hit for 'borrow'");
        assert_eq!(hits[0].id, "a");
        assert_eq!(hits[0].title, "Borrow Checker");
    }

    #[tokio::test]
    async fn bm25_returns_empty_on_no_match() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[fixture_doc("a", "Hello", "world")])
            .await
            .unwrap();
        s.update_fts_index().await.unwrap();
        let hits = s
            .bm25_query("zxcvbnm-no-such-token", 5, false)
            .await
            .unwrap();
        assert!(hits.is_empty());
    }

    // GSEARCH — the boundary candidate query never searches the `prompt`
    // column: a term that exists only in a kb-prompt returns no candidate,
    // while the operator's `bm25_query` (unchanged) still finds that row.
    #[tokio::test]
    async fn boundary_candidates_never_search_the_prompt_column() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let mut with_prompt = fixture_doc("p", "Plain Title", "ordinary words");
        with_prompt.prompt = Some("xylophonic secretword".into());
        s.upsert_docs(&[with_prompt, fixture_doc("q", "Other", "unrelated text")])
            .await
            .unwrap();
        s.ensure_fts_index().await.unwrap();

        // Before the index update the rows are scanned, after it they are
        // looked up: neither may reach the prompt.
        for indexed in [false, true] {
            if indexed {
                s.update_fts_index().await.unwrap();
            }
            let operator = s.bm25_query("xylophonic", 5, false).await.unwrap();
            assert_eq!(
                operator.len(),
                1,
                "the operator search still sees the prompt (indexed: {indexed})"
            );
            let boundary = s.boundary_candidates("xylophonic", 5).await.unwrap();
            assert!(
                boundary.is_empty(),
                "a prompt-only term must not return a candidate: {boundary:?}"
            );
        }
    }

    // GSEARCH — candidates carry the indexed text they matched on (and only
    // the four boundary columns), exact match, in the index's order.
    #[tokio::test]
    async fn boundary_candidates_carry_their_text_and_match_exactly() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let mut a = fixture_doc("a", "Borrow Checker", "lifetime conflicts resolved");
        a.headings = "Ownership".into();
        a.code = "fn main() {}".into();
        a.prompt = Some("prompt text".into());
        // `headings` and `code` are not boundary columns: a word that lives
        // only there is not a candidate (older indexes filled them from
        // inside a kb-prompt template).
        s.upsert_docs(&[a, fixture_doc("b", "Cost", "iterators are free")])
            .await
            .unwrap();
        s.ensure_fts_index().await.unwrap();

        let hits = s.boundary_candidates("lifetime", 5).await.unwrap();
        assert_eq!(hits.len(), 1);
        let c = &hits[0];
        assert_eq!(c.summary.id, "a");
        assert_eq!(c.title, "Borrow Checker");
        assert_eq!(c.body, "lifetime conflicts resolved");
        for only_there in ["ownership", "main"] {
            assert!(
                s.boundary_candidates(only_there, 5)
                    .await
                    .unwrap()
                    .is_empty(),
                "`{only_there}` lives only in headings/code"
            );
        }
        // No typo tolerance: a near miss is not a candidate.
        assert!(s
            .boundary_candidates("lifetyme", 5)
            .await
            .unwrap()
            .is_empty());
        // A term found only in the title column still matches.
        assert_eq!(
            s.boundary_candidates("checker", 5).await.unwrap()[0]
                .summary
                .id,
            "a"
        );
    }

    // GSEARCH review R3 — rows in a hidden category are excluded BEFORE the
    // limit, so 120 of them cannot crowd a readable row out of a small window.
    // Deleting the `.only_if(hidden_category_filter())` line makes the window
    // all hidden rows and this fail.
    #[tokio::test]
    async fn boundary_candidates_exclude_hidden_rows_before_the_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let mut docs = Vec::new();
        // Short rows that outscore the long readable one on BM25.
        for i in 0..120 {
            let mut d = fixture_doc(&format!("h{i:03}"), "m", "zebra");
            d.kb_category = Some("memory-note".into());
            docs.push(d);
        }
        docs.push(fixture_doc(
            "readable",
            "Field notes",
            "a long page of ordinary words that mentions a zebra once among many other words",
        ));
        let mut none_cat = fixture_doc("uncat", "Plain", "zebra crossing");
        none_cat.kb_category = None;
        docs.push(none_cat);
        s.upsert_docs(&docs).await.unwrap();
        s.ensure_fts_index().await.unwrap();

        // The predicate holds for rows the index does not cover yet and for
        // rows it does.
        for indexed in [false, true] {
            if indexed {
                s.update_fts_index().await.unwrap();
            }
            let got = s.boundary_candidates("zebra", 5).await.unwrap();
            let mut ids: Vec<&str> = got.iter().map(|c| c.summary.id.as_str()).collect();
            ids.sort_unstable();
            assert_eq!(ids, ["readable", "uncat"], "indexed: {indexed}");
            // Same categories through both rules: what the storage predicate
            // keeps is exactly what `is_hidden_category` keeps.
            for c in &got {
                assert!(!crate::boundary_search::is_hidden_category(
                    c.summary.kb_category.as_deref()
                ));
            }
        }
    }

    #[tokio::test]
    async fn a_word_is_looked_up_by_itself_and_by_what_is_near() {
        let dir = tempfile::tempdir().unwrap();
        let s = Storage::open(dir.path(), None).await.unwrap();
        let mut gone = fixture_doc("c", "Gone", "a raspberry that was forgotten");
        gone.kb_status = Some(crate::memory::STATUS_FORGOTTEN.into());
        let mut talk = fixture_doc("d", "Talk", "words about jam");
        talk.kb_category = Some(crate::sessions::MEMORY_SESSION_CATEGORY.into());
        talk.code = "strawberry".into();
        s.upsert_docs(&[
            fixture_doc("a", "Fruit", "the raspberry is red"),
            fixture_doc("b", "Tools", "a hammer"),
            gone,
            talk,
        ])
        .await
        .unwrap();
        s.update_fts_index().await.unwrap();
        let ask = |terms: &str, letters: u32| WordAsk {
            terms: terms.into(),
            letters,
            same_start: false,
            place: WordIn::Text,
            rows: RowFilter::Documents,
            live: true,
            limit: 5,
        };
        let ids = |rows: Vec<WordRow>| rows.into_iter().map(|r| r.id).collect::<Vec<_>>();
        assert!(s
            .rows_with_word(&ask("rasberry", 0))
            .await
            .unwrap()
            .is_empty());
        let near = s.rows_with_word(&ask("rasberry", 1)).await.unwrap();
        assert!(near[0].text.contains("the raspberry is red"));
        assert_eq!(ids(near), ["a"], "a forgotten row is left out");
        let any = ask("hammer nowhere", 0);
        assert_eq!(ids(s.rows_with_word(&any).await.unwrap()), ["b"]);
        let two = WordAsk {
            same_start: true,
            ..ask("raspbarri", 2)
        };
        assert_eq!(ids(s.rows_with_word(&two).await.unwrap()), ["a"]);
        // What only the word index has of a conversation, and only when asked for.
        let of_talk = |place| WordAsk {
            place,
            rows: RowFilter::Transcripts,
            ..ask("strawbery", 1)
        };
        assert!(s
            .rows_with_word(&of_talk(WordIn::Text))
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            ids(s.rows_with_word(&of_talk(WordIn::Talk)).await.unwrap()),
            ["d"]
        );
        let anywhere = WordAsk {
            place: WordIn::Anywhere,
            rows: RowFilter::All,
            ..ask("strawberry", 0)
        };
        let there = s.rows_with_word(&anywhere).await.unwrap();
        assert!(there[0].text.is_empty());
        assert_eq!(ids(there), ["d"]);
    }

    // GC-D1 — the flag's whole reason to exist: a single-letter typo the
    // exact-match arm can't find at all becomes findable once fuzzy
    // matching is switched on.
    #[tokio::test]
    async fn bm25_typo_tolerance_off_misses_a_single_letter_typo() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[fixture_doc(
            "a",
            "Borrow Checker",
            "Drag and resolve lifetime conflicts in real time.",
        )])
        .await
        .unwrap();
        s.update_fts_index().await.unwrap();

        // "borow" (one dropped letter) — exact match finds nothing.
        let exact = s.bm25_query("borow", 5, false).await.unwrap();
        assert!(exact.is_empty(), "exact-match arm should miss the typo");
    }

    #[tokio::test]
    async fn bm25_typo_tolerance_on_finds_the_single_letter_typo() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[fixture_doc(
            "a",
            "Borrow Checker",
            "Drag and resolve lifetime conflicts in real time.",
        )])
        .await
        .unwrap();
        s.update_fts_index().await.unwrap();

        let fuzzy = s.bm25_query("borow", 5, true).await.unwrap();
        assert!(
            fuzzy.iter().any(|h| h.id == "a"),
            "fuzzy arm should find the typo'd doc, got {fuzzy:?}"
        );
    }

    // GC-D1 determinism: with the flag OFF, the query issued is byte-
    // identical to pre-GC-D1 behaviour — an exact query for an existing
    // term returns the exact same hit set/order it always did (GC-B1's
    // tie-break discipline is untouched).
    #[tokio::test]
    async fn bm25_typo_tolerance_off_is_unchanged_for_exact_queries() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[
            fixture_doc(
                "a",
                "Borrow Checker",
                "Drag and resolve lifetime conflicts in real time.",
            ),
            fixture_doc(
                "b",
                "Cost of Abstraction",
                "Iterators and closures cost nothing at runtime.",
            ),
        ])
        .await
        .unwrap();
        s.update_fts_index().await.unwrap();

        let off_ids: Vec<_> = s
            .bm25_query("borrow", 5, false)
            .await
            .unwrap()
            .into_iter()
            .map(|h| h.id)
            .collect();
        assert_eq!(off_ids, vec!["a".to_string()]);
    }

    // GC-D1 — the regression the bench run caught: an EARLIER version of
    // this flag ran the fuzzy query unconditionally (fuzzing every term,
    // even ones with a perfect exact hit already), which measurably
    // wrecked Recall@1/MRR on ordinary, typo-free queries by diluting the
    // ranked set with weakly-related noise. `typo_tolerance` must only
    // ever change the OUTCOME when the exact arm found nothing — so an
    // exact query that already has a hit is identical whether the flag is
    // on or off.
    #[tokio::test]
    async fn bm25_typo_tolerance_on_does_not_alter_results_when_exact_arm_already_hits() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[
            fixture_doc(
                "a",
                "Borrow Checker",
                "Drag and resolve lifetime conflicts in real time.",
            ),
            fixture_doc(
                "b",
                "Cost of Abstraction",
                "Iterators and closures cost nothing at runtime.",
            ),
        ])
        .await
        .unwrap();
        s.update_fts_index().await.unwrap();

        let off = s.bm25_query("borrow", 5, false).await.unwrap();
        let on = s.bm25_query("borrow", 5, true).await.unwrap();
        let off_ids: Vec<_> = off.iter().map(|h| h.id.clone()).collect();
        let on_ids: Vec<_> = on.iter().map(|h| h.id.clone()).collect();
        assert_eq!(
            off_ids, on_ids,
            "typo_tolerance must not touch a query the exact arm already answered"
        );
    }

    // GC-B1 — determinism-audit finding: `bm25_query` handed back lance's
    // top-k in physical scan order with no id tie-break, so two docs at an
    // EXACT score tie could swap rank across a compaction (docs/research/
    // search-determinism-settling-window-2026-07.html §3). Two docs here
    // carry byte-identical scored text (title+body), guaranteeing an
    // exact BM25 tie; `assert_order_independent` inserts them in every
    // shuffled order and asserts the returned id sequence is always the
    // same canonical (id-ascending) order — i.e. independent of insertion/
    // scan order, not just "stable run to run".
    #[test]
    fn bm25_tie_order_is_insertion_order_independent() {
        use crate::test_support::assert_order_independent;
        let rows = vec![
            (
                "z_tie",
                "Borrow Checker",
                "Drag and resolve lifetime conflicts.",
            ),
            (
                "b_tie",
                "Borrow Checker",
                "Drag and resolve lifetime conflicts.",
            ),
        ];
        assert_order_independent(&rows, 6, |docs| {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let tmp = tempfile::tempdir().unwrap();
                let s = Storage::open(tmp.path(), None).await.unwrap();
                let fixtures: Vec<Doc> = docs
                    .into_iter()
                    .map(|(id, title, body)| fixture_doc(id, title, body))
                    .collect();
                s.upsert_docs(&fixtures).await.unwrap();
                s.update_fts_index().await.unwrap();
                let hits = s.bm25_query("lifetime", 5, false).await.unwrap();
                hits.into_iter().map(|h| h.id).collect::<Vec<_>>()
            })
        });
    }

    #[tokio::test]
    async fn update_fts_index_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[fixture_doc("a", "Hello", "world")])
            .await
            .unwrap();
        s.update_fts_index().await.unwrap();
        assert_eq!(
            s.fts_rebuild_count(),
            1,
            "the first update builds the index"
        );
        // No mutation in between → the gate skips the build.
        s.update_fts_index().await.unwrap();
        s.update_fts_index().await.unwrap();
        assert_eq!(
            s.fts_rebuild_count(),
            1,
            "later updates on an unchanged row-set do nothing"
        );
    }

    #[tokio::test]
    async fn update_fts_index_follows_a_mutation_and_stays_fresh() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[fixture_doc("a", "Borrow checker", "lifetime conflicts")])
            .await
            .unwrap();
        s.update_fts_index().await.unwrap();
        assert_eq!(s.fts_rebuild_count(), 1);
        assert!(
            s.bm25_query("borrow", 10, false)
                .await
                .unwrap()
                .iter()
                .any(|h| h.id == "a"),
            "first doc is searchable"
        );

        // A NEW doc must become searchable: the upsert marks the index behind,
        // so the next update incorporates it.
        s.upsert_docs(&[fixture_doc("b", "Garbage collector", "tracing pauses")])
            .await
            .unwrap();
        s.update_fts_index().await.unwrap();
        assert_eq!(
            s.fts_rebuild_count(),
            2,
            "a mutation causes exactly one update"
        );
        assert!(
            s.bm25_query("garbage", 10, false)
                .await
                .unwrap()
                .iter()
                .any(|h| h.id == "b"),
            "newly-upserted doc is searchable after the update"
        );
        assert!(
            s.bm25_query("borrow", 10, false)
                .await
                .unwrap()
                .iter()
                .any(|h| h.id == "a"),
            "the original doc is still searchable after the update"
        );

        // With no intervening mutation there is nothing to update.
        s.update_fts_index().await.unwrap();
        assert_eq!(s.fts_rebuild_count(), 2, "a clean gate skips the update");
    }

    // --- Vector + hybrid query tests ---------------------------------------
    //
    // Use a deterministic toy embedding (hash → xorshift → L2-normalise) so
    // tests don't need a real embedder. Same shape as spike-lance; lifted
    // into a private test helper here.

    fn toy_embed(text: &str) -> Vec<f32> {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut h = DefaultHasher::new();
        text.hash(&mut h);
        let seed = h.finish();
        let mut state = seed.wrapping_add(0x9E3779B97F4A7C15);
        let mut out = Vec::with_capacity(384);
        for _ in 0..384 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let f = (state as i64 as f64) / (i64::MAX as f64);
            out.push(f as f32);
        }
        let norm: f32 = out.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-9);
        for v in &mut out {
            *v /= norm;
        }
        out
    }

    fn doc_with_embedding(id: &str, title: &str, body: &str) -> Doc {
        let mut d = fixture_doc(id, title, body);
        d.embedding = Some(toy_embed(&format!("{title} {body}")));
        d
    }

    #[tokio::test]
    async fn vector_query_finds_exact_match_top_one() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let docs = vec![
            doc_with_embedding("a", "Borrow Checker", "lifetime conflicts"),
            doc_with_embedding("b", "Cost of Abstraction", "iterators and closures"),
            doc_with_embedding("c", "Field Guide to Errors", "panics are not errors"),
        ];
        s.upsert_docs(&docs).await.unwrap();

        // Query with the exact embedding of doc "a" — it must rank top-1.
        let qvec = toy_embed("Borrow Checker lifetime conflicts");
        let hits = s.vector_query(&qvec, 3).await.unwrap();
        assert!(!hits.is_empty(), "expected at least one hit");
        assert_eq!(hits[0].id, "a", "exact-match embedding should rank top-1");
    }

    #[tokio::test]
    async fn vector_query_returns_three_when_three_indexed() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[
            doc_with_embedding("a", "alpha", "first"),
            doc_with_embedding("b", "beta", "second"),
            doc_with_embedding("c", "gamma", "third"),
        ])
        .await
        .unwrap();

        let q = toy_embed("anything");
        let hits = s.vector_query(&q, 10).await.unwrap();
        assert_eq!(hits.len(), 3, "limit=10 against 3 docs returns all 3");
    }

    /// 30 memories that match better than the 5 usable ones, more than the 20
    /// rows asked for: forgotten, or named in `exclude`.
    async fn recall_over_unusable_rows(forgotten: bool) -> (Storage, tempfile::TempDir) {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let mut docs = Vec::new();
        for i in 0..30 {
            let mut d = doc_with_embedding(&format!("it's-{i}"), "zorilla", "zorilla zorilla");
            d.kb_category = Some("memory-user".into());
            d.kb_status = forgotten.then(|| "forgotten".to_string());
            d.indexed_at_unix = 1_000 + i;
            docs.push(d);
        }
        for i in 0..5 {
            let body = format!("one zorilla was seen near the old mill on day {i}");
            let mut d = doc_with_embedding(&format!("live{i}"), "Field notes", &body);
            // Rows without a category and without a status stay, and so does
            // any status but the one of a forgotten memory.
            d.kb_category = (i % 2 == 0).then(|| "memory-user".to_string());
            d.kb_status = (i == 1).then(|| "shipped".to_string());
            docs.push(d);
        }
        s.upsert_docs(&docs).await.unwrap();
        s.ensure_fts_index().await.unwrap();
        (s, tmp)
    }

    fn recall_queries() -> [RecallQuery; 3] {
        [
            RecallQuery::Hybrid {
                q: "zorilla".into(),
                query_vec: toy_embed("zorilla zorilla zorilla"),
            },
            RecallQuery::Keyword {
                q: "zorilla".into(),
            },
            RecallQuery::Newest,
        ]
    }

    async fn recalled_ids(s: &Storage, q: &RecallQuery, exclude: Vec<String>) -> Vec<String> {
        let filter = RecallFilter {
            rows: RowFilter::Documents,
            exclude,
        };
        let rows = s.recall_rows(q, 20, &filter).await.unwrap();
        let mut ids: Vec<String> = rows.into_iter().map(|r| r.doc.id).collect();
        ids.sort();
        ids
    }

    const LIVE: [&str; 5] = ["live0", "live1", "live2", "live3", "live4"];

    #[tokio::test]
    async fn forgotten_memories_take_no_place_among_the_candidates() {
        let (s, _tmp) = recall_over_unusable_rows(true).await;
        for q in recall_queries() {
            assert_eq!(recalled_ids(&s, &q, Vec::new()).await, LIVE, "{q:?}");
        }
    }

    /// Superseded memories and those a link filter hides both arrive as ids.
    #[tokio::test]
    async fn excluded_memories_take_no_place_among_the_candidates() {
        let (s, _tmp) = recall_over_unusable_rows(false).await;
        let exclude: Vec<String> = (0..30).map(|i| format!("it's-{i}")).collect();
        for q in recall_queries() {
            assert_eq!(recalled_ids(&s, &q, exclude.clone()).await, LIVE, "{q:?}");
            let open = recalled_ids(&s, &q, Vec::new()).await;
            assert_eq!(open.len(), 20, "without the ids they crowd the page");
        }
    }

    /// The signals say which search found a row, and the similarity made from
    /// the distance is the cosine of the two vectors. The scores are those of
    /// the plain queries.
    #[tokio::test]
    async fn recall_rows_carry_the_raw_signals() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let mut far = fixture_doc("text-only", "Mill log", "a zorilla left before dawn");
        far.embedding = None;
        s.upsert_docs(&[
            doc_with_embedding("both", "zorilla", "seen twice"),
            doc_with_embedding("vector-only", "Harbour", "boats at night"),
            far,
        ])
        .await
        .unwrap();
        s.ensure_fts_index().await.unwrap();
        let query_vec = toy_embed("zorilla seen twice");
        let filter = RecallFilter {
            rows: RowFilter::All,
            exclude: Vec::new(),
        };
        let q = RecallQuery::Hybrid {
            q: "zorilla".into(),
            query_vec: query_vec.clone(),
        };
        let rows = s.recall_rows(&q, 10, &filter).await.unwrap();
        let of = |id: &str| rows.iter().find(|r| r.doc.id == id).unwrap();
        assert_eq!(of("both").text_match, Some(true));
        assert_eq!(of("vector-only").text_match, Some(false));
        assert_eq!(of("text-only").text_match, Some(true));
        assert!(of("both").vector_distance.unwrap().abs() < 1e-4);
        let other = toy_embed("Harbour boats at night");
        let cos: f32 = query_vec.iter().zip(&other).map(|(a, b)| a * b).sum();
        let got = cosine_similarity(of("vector-only").vector_distance.unwrap());
        assert!((got - cos).abs() < 1e-4, "{got} is not the cosine {cos}");

        let docs: Vec<DocSummary> = rows.into_iter().map(|r| r.doc).collect();
        let plain = s.hybrid_query("zorilla", &query_vec, 10).await.unwrap();
        assert_eq!(docs, plain);

        let q = RecallQuery::Keyword {
            q: "zorilla".into(),
        };
        let rows = s.recall_rows(&q, 10, &filter).await.unwrap();
        assert_eq!(rows.len(), 2);
        for row in &rows {
            assert_eq!((row.text_match, row.vector_distance), (Some(true), None));
        }
        let rows = s.recall_rows(&RecallQuery::Newest, 10, &filter).await;
        for row in rows.unwrap() {
            assert_eq!((row.text_match, row.vector_distance), (None, None));
        }
    }

    /// Rows that are not asked for take no place among the `limit`, however
    /// much better they match, with a vector and without one.
    #[tokio::test]
    async fn a_list_of_ids_is_applied_before_the_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let mut docs: Vec<Doc> = (0..6)
            .map(|i| doc_with_embedding(&format!("t{i}"), "zorilla", "zorilla zorilla"))
            .collect();
        for id in ["it's", "other"] {
            let text = "one zorilla was seen near the old mill by the river";
            docs.push(doc_with_embedding(id, "Field notes", text));
        }
        for d in &mut docs {
            d.kb_category = Some(crate::sessions::MEMORY_SESSION_CATEGORY.into());
        }
        s.upsert_docs(&docs).await.unwrap();
        s.ensure_fts_index().await.unwrap();

        let q = toy_embed("zorilla zorilla zorilla");
        let asked = ["it's".to_string(), "gone".to_string()];
        let nothing: [&str; 0] = [];
        for vector in [None, Some(q.as_slice())] {
            for (rows, ids, want) in [
                (RowFilter::All, &asked[..], &["it's"][..]),
                (RowFilter::Transcripts, &asked[..], &["it's"][..]),
                (RowFilter::Documents, &asked[..], &nothing[..]),
                (RowFilter::All, &asked[..0], &nothing[..]),
            ] {
                let hits = s.ranked_among("zorilla", vector, 2, rows, ids).await;
                let hits = hits.unwrap();
                let got: Vec<&str> = hits.iter().map(|d| d.id.as_str()).collect();
                assert_eq!(got, want, "{rows:?}, vector: {}", vector.is_some());
            }
        }
    }

    /// The category prefilter runs before `limit` in every ranked query and in
    /// the listing, admits uncategorised rows as documents, and leaves the
    /// scores of the rows it keeps alone. `All` is the unfiltered query.
    #[tokio::test]
    async fn row_filter_is_applied_before_the_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let mut docs = Vec::new();
        // Six transcripts that outrank the two documents on every arm.
        for i in 0..6 {
            let mut t = doc_with_embedding(&format!("t{i}"), "zorilla", "zorilla zorilla");
            t.kb_category = Some(crate::sessions::MEMORY_SESSION_CATEGORY.into());
            t.indexed_at_unix = 1_000 + i;
            docs.push(t);
        }
        docs.push(doc_with_embedding(
            "plain",
            "Field notes",
            "one zorilla was seen near the old mill by the river",
        ));
        let mut memory = doc_with_embedding(
            "memory",
            "Mill log",
            "the zorilla left before dawn and nobody saw it again",
        );
        memory.kb_category = Some("memory-user".into());
        docs.push(memory);
        s.upsert_docs(&docs).await.unwrap();
        s.ensure_fts_index().await.unwrap();

        let ids = |hits: &[DocSummary]| -> Vec<String> {
            let mut v: Vec<String> = hits.iter().map(|h| h.id.clone()).collect();
            v.sort();
            v
        };
        let q = toy_embed("zorilla zorilla zorilla");
        let docs_only = RowFilter::Documents;
        let bm25 = s.bm25_query_in("zorilla", 2, false, docs_only).await;
        let bm25 = bm25.unwrap();
        assert_eq!(ids(&bm25), ["memory", "plain"]);
        let vector = s.vector_query_in(&q, 2, docs_only).await.unwrap();
        assert_eq!(ids(&vector), ["memory", "plain"]);
        let hybrid = s.hybrid_query_in("zorilla", &q, 2, docs_only).await;
        assert_eq!(ids(&hybrid.unwrap()), ["memory", "plain"]);
        let listed = s.list_docs_in(2, docs_only).await.unwrap();
        assert_eq!(ids(&listed), ["memory", "plain"]);

        for hits in [
            s.bm25_query_in("zorilla", 8, false, RowFilter::Transcripts)
                .await
                .unwrap(),
            s.vector_query_in(&q, 8, RowFilter::Transcripts)
                .await
                .unwrap(),
            s.hybrid_query_in("zorilla", &q, 8, RowFilter::Transcripts)
                .await
                .unwrap(),
        ] {
            assert_eq!(ids(&hits), ["t0", "t1", "t2", "t3", "t4", "t5"]);
        }

        // Same relative order as filtering the unfiltered result by hand.
        let all = s.vector_query(&q, 8).await.unwrap();
        assert_eq!(all, s.vector_query_in(&q, 8, RowFilter::All).await.unwrap());
        let by_hand: Vec<&str> = all
            .iter()
            .filter(|d| d.kb_category.as_deref() != Some("memory-session"))
            .map(|d| d.id.as_str())
            .collect();
        let pushed: Vec<&str> = vector.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(pushed, by_hand);
    }

    #[tokio::test]
    async fn vector_query_empty_when_no_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let q = toy_embed("anything");
        let hits = s.vector_query(&q, 5).await.unwrap();
        assert!(hits.is_empty());
    }

    // GC-B1 — same audit finding as `bm25_tie_order_is_insertion_order_
    // independent`, for the vector arm: two rows with a BYTE-IDENTICAL
    // embedding (same title+body text fed through `toy_embed`) are
    // exactly equidistant from any query vector, so their relative order
    // rode lance's physical scan order pre-fix.
    #[test]
    fn vector_tie_order_is_insertion_order_independent() {
        use crate::test_support::assert_order_independent;
        let rows = vec![
            ("z_tie", "Borrow Checker", "lifetime conflicts"),
            ("b_tie", "Borrow Checker", "lifetime conflicts"),
        ];
        assert_order_independent(&rows, 6, |docs| {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let tmp = tempfile::tempdir().unwrap();
                let s = Storage::open(tmp.path(), None).await.unwrap();
                let fixtures: Vec<Doc> = docs
                    .into_iter()
                    .map(|(id, title, body)| doc_with_embedding(id, title, body))
                    .collect();
                s.upsert_docs(&fixtures).await.unwrap();
                let qvec = toy_embed("Borrow Checker lifetime conflicts");
                let hits = s.vector_query(&qvec, 5).await.unwrap();
                hits.into_iter().map(|h| h.id).collect::<Vec<_>>()
            })
        });
    }

    #[tokio::test]
    async fn hybrid_query_returns_results_combining_signals() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[
            doc_with_embedding(
                "a",
                "Borrow Checker",
                "Drag and resolve lifetime conflicts in real time.",
            ),
            doc_with_embedding(
                "b",
                "Cost of Abstraction",
                "Iterators and closures cost nothing at runtime.",
            ),
            doc_with_embedding("c", "Field Guide to Errors", "Panics are not errors."),
        ])
        .await
        .unwrap();
        s.update_fts_index().await.unwrap();

        let qvec = toy_embed("Borrow Checker lifetime conflicts");
        let hits = s.hybrid_query("borrow", &qvec, 5).await.unwrap();
        assert!(!hits.is_empty(), "hybrid query must return some hits");
        // The borrow-checker doc should be at the top — both BM25 and vector
        // signals point at it.
        assert_eq!(hits[0].id, "a");
    }

    /// The searches kb runs itself rank and score like lancedb's own hybrid
    /// query, also when the limit cuts the fused list.
    #[tokio::test]
    async fn hybrid_query_equals_the_hybrid_query_of_lancedb() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let exact = doc_with_embedding("exact", "Borrow Checker", "lifetime conflicts");
        let mut docs = vec![exact];
        for i in 0..12 {
            // Every second one matches the text search, each a bit less.
            let word = if i % 2 == 0 { "borrow" } else { "closure" };
            let body = format!("{word} {}", "filler ".repeat(i + 1));
            docs.push(doc_with_embedding(&format!("d{i}"), "Notes", &body));
        }
        s.upsert_docs(&docs).await.unwrap();
        s.update_fts_index().await.unwrap();

        let q = toy_embed("Borrow Checker lifetime conflicts");
        for limit in [3u32, 50] {
            let stream = s
                .table
                .query()
                .full_text_search(FullTextSearchQuery::new("borrow".into()))
                .nearest_to(q.clone())
                .unwrap()
                .select(Select::columns(Storage::SEARCH_PROJECTION))
                .limit(limit as usize)
                .execute()
                .await
                .unwrap();
            let batches: Vec<_> = stream.try_collect().await.unwrap();
            let mut want = batches_to_summaries(&batches, &s.decode_skips);
            rank_sort(&mut want);
            assert_eq!(want.len(), docs.len().min(limit as usize));

            let got = s.hybrid_query("borrow", &q, limit).await.unwrap();
            assert_eq!(got, want, "limit {limit}");
            assert_eq!(got[0].id, "exact");
        }
    }

    /// Documents that have no embedding yet are found by their text.
    #[tokio::test]
    async fn hybrid_query_finds_text_matches_when_no_row_has_an_embedding() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[
            fixture_doc("a", "Borrow Checker", "lifetime conflicts"),
            fixture_doc("b", "Cost of Abstraction", "iterators and closures"),
        ])
        .await
        .unwrap();
        s.update_fts_index().await.unwrap();

        let hits = s
            .hybrid_query("borrow", &toy_embed("borrow"), 5)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "a");
        assert_eq!(hits[0].score, Some(1.0 / 60.0));
    }

    /// A corpus where neither search matches a row has no hits and lost none.
    #[tokio::test]
    async fn hybrid_query_without_any_match_counts_no_dropped_row() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[doc_with_embedding("a", "Borrow Checker", "lifetimes")])
            .await
            .unwrap();
        s.update_fts_index().await.unwrap();

        let q = toy_embed("borrow");
        let hits = s
            .hybrid_query_in("borrow", &q, 5, RowFilter::Transcripts)
            .await
            .unwrap();
        assert!(hits.is_empty());
        assert_eq!(s.decode_skip_count(), 0);
    }

    /// lance gives a score only to a search that asks for it, and a hit
    /// without one still looks like a normal hit.
    #[tokio::test]
    async fn every_ranked_query_carries_its_score() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[
            doc_with_embedding("a", "Borrow Checker", "lifetime conflicts"),
            doc_with_embedding("b", "Field Guide", "borrow once, then many more words"),
        ])
        .await
        .unwrap();
        s.update_fts_index().await.unwrap();

        let scores = |hits: Vec<DocSummary>| -> Vec<f32> {
            assert_eq!(hits.len(), 2);
            hits.iter().map(|h| h.score.expect("a score")).collect()
        };
        let q = toy_embed("Borrow Checker lifetime conflicts");

        let bm25 = scores(s.bm25_query("borrow", 5, false).await.unwrap());
        assert!(bm25[0] > bm25[1] && bm25[1] > 0.0, "{bm25:?}");
        let fuzzy = scores(s.bm25_query("borow", 5, true).await.unwrap());
        assert!(fuzzy[1] > 0.0, "{fuzzy:?}");
        let boundary = s.boundary_candidates("borrow", 5).await.unwrap();
        let boundary = scores(boundary.into_iter().map(|c| c.summary).collect());
        assert!(boundary[1] > 0.0, "{boundary:?}");
        let vector = scores(s.vector_query(&q, 5).await.unwrap());
        assert!((vector[0] - 1.0).abs() < 1e-4, "distance 0: {vector:?}");
        assert!(vector[1] < 0.9, "{vector:?}");
        let hybrid = scores(s.hybrid_query("borrow", &q, 5).await.unwrap());
        assert!((hybrid[0] - 2.0 / 60.0).abs() < 1e-6, "{hybrid:?}");
        assert!(hybrid[1] < hybrid[0], "{hybrid:?}");
    }

    #[tokio::test]
    async fn update_vector_index_tolerates_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        // No rows yet; should not error.
        s.update_vector_index().await.unwrap();
    }

    #[tokio::test]
    async fn update_vector_index_tolerates_small_dataset() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[doc_with_embedding("a", "x", "y")])
            .await
            .unwrap();
        // 1 row is below IVF-PQ's training threshold; method must swallow.
        s.update_vector_index().await.unwrap();
    }

    #[test]
    fn ivf_pq_partitions_gates_below_min_rows_and_sizes_from_row_count() {
        let table = |rows: u64, unindexed: u64, segments: usize| VectorIndexState {
            name: (segments > 0).then(|| VECTOR_INDEX_NAME.to_string()),
            segments,
            rows,
            unindexed,
        };
        let upkeep = |state: VectorIndexState| state.upkeep(VECTOR_INDEX_MIN_ROWS);
        let bar = VECTOR_INDEX_MIN_ROWS;
        assert_eq!(upkeep(table(0, 0, 0)), VectorUpkeep::Nothing);
        assert_eq!(upkeep(table(bar - 1, bar - 1, 0)), VectorUpkeep::Nothing);
        let at = ivf_pq_partitions(bar);
        assert_eq!(upkeep(table(bar, bar, 0)), VectorUpkeep::Train(at));
        assert_ne!(
            at, 256,
            "must not train the library default of 256 centroids"
        );
        let sqrt = (bar as f64).sqrt().round() as u32;
        assert_eq!(at, sqrt);
        assert!(
            ivf_pq_partitions(bar * 4) > at,
            "partitions must grow with row count"
        );
    }

    /// What an index that exists needs, over rows, rows it lacks and parts.
    #[test]
    fn a_vector_index_is_trained_again_only_when_it_lacks_a_tenth_of_the_table() {
        let upkeep = |rows, unindexed, segments| {
            VectorIndexState {
                name: Some(VECTOR_INDEX_NAME.into()),
                segments,
                rows,
                unindexed,
            }
            .upkeep(1_000)
        };
        assert_eq!(upkeep(2_000, 0, 1), VectorUpkeep::Nothing);
        assert_eq!(upkeep(2_000, 200, 1), VectorUpkeep::Nothing);
        assert!(matches!(upkeep(2_000, 201, 1), VectorUpkeep::Train(_)));
        assert!(matches!(upkeep(2_000, 0, 2), VectorUpkeep::Train(_)));
        // However large the table, a search scans no more than a table without
        // an index may hold.
        assert_eq!(upkeep(100_000, 1_000, 1), VectorUpkeep::Nothing);
        assert!(matches!(upkeep(100_000, 1_001, 1), VectorUpkeep::Train(_)));
        // Rows that come and go around the limit do not train and drop in turn.
        assert_eq!(upkeep(999, 0, 1), VectorUpkeep::Nothing);
        assert_eq!(upkeep(500, 0, 1), VectorUpkeep::Nothing);
        assert_eq!(upkeep(499, 0, 1), VectorUpkeep::Drop);
        assert_eq!(upkeep(0, 0, 1), VectorUpkeep::Drop);
    }

    async fn vector_segments(s: &Storage) -> usize {
        Storage::vector_index_state(&s.table)
            .await
            .unwrap()
            .segments
    }

    /// For each group, the share of `per_group` hits that belong to it.
    async fn group_recall(s: &Storage, per_group: u32) -> f64 {
        let mut found = 0;
        for group in 0..32 {
            let centre = Storage::group_centre_for_test(group);
            for hit in s.vector_query(&centre, per_group).await.unwrap() {
                let i: usize = hit.id.trim_start_matches('v').parse().unwrap();
                found += usize::from(i % 32 == group);
            }
        }
        found as f64 / (32 * per_group) as f64
    }

    /// A small table that an older build gave a vector index loses it in one
    /// commit, once. Its vector search is exact from then on.
    #[tokio::test]
    async fn a_small_table_loses_its_old_vector_index_once() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), Some(16)).await.unwrap();
        s.plant_vector_segments_for_test(300, 12).await;
        assert_eq!(vector_segments(&s).await, 13);
        drop(s);

        let s = Storage::open(tmp.path(), Some(16)).await.unwrap();
        assert!(s.index_update_wait().is_some(), "seen at open");
        let before = s.table.version().await.unwrap();
        s.update_search_indexes().await.unwrap();
        assert_eq!(vector_segments(&s).await, 0);
        assert_eq!(s.table.version().await.unwrap(), before + 1);
        for group in 0..32 {
            let centre = Storage::group_centre_for_test(group);
            let hits = s.vector_query(&centre, 9).await.unwrap();
            let got: Vec<String> = hits.into_iter().map(|h| h.id).collect();
            let want: Vec<String> = (0..9)
                .map(|nth| format!("v{:04}", group + 32 * nth))
                .collect();
            assert_eq!(got, want, "group {group}");
        }
        drop(s);

        let s = Storage::open(tmp.path(), Some(16)).await.unwrap();
        assert_eq!(s.index_update_wait(), None, "once");
        assert_eq!(s.table.version().await.unwrap(), before + 1);
    }

    /// Lance joins only neighbours that the same index parts cover, so a table
    /// with one part per fragment stays in pieces until the parts are gone. A
    /// compaction sees to that itself: at a start it may come before the index
    /// update. It then settles: another one has nothing to do.
    #[tokio::test]
    async fn a_compaction_joins_the_fragments_of_a_table_full_of_vector_segments() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), Some(16)).await.unwrap();
        s.plant_vector_segments_for_test(300, 12).await;
        assert_eq!(fragment_ids(&s.table).await.len(), 13);
        s.table
            .optimize(OptimizeAction::Compact {
                options: kb_compaction_options(),
                remap_options: None,
            })
            .await
            .unwrap();
        assert_eq!(fragment_ids(&s.table).await.len(), 13, "lance alone");

        let stats = s.compact_all().await.unwrap();
        assert_eq!((stats.fragments_removed, stats.fragments_added), (13, 1));
        assert_eq!(fragment_ids(&s.table).await.len(), 1);
        assert_eq!(vector_segments(&s).await, 0);
        assert_eq!(s.count_rows().await.unwrap(), 312);
        assert!(all_current(&fts_coverage(&s).await), "moved with the rows");
        assert_eq!(s.index_update_wait(), None);
        assert_eq!(scored(&s, "number305").await.len(), 1);
        assert_eq!(group_recall(&s, 9).await, 1.0);

        let settled = s.table.version().await.unwrap();
        s.compact_all().await.unwrap();
        s.update_search_indexes().await.unwrap();
        assert_eq!(s.table.version().await.unwrap(), settled);
    }

    /// A table large enough for a vector index has one, in one part, whatever
    /// it came with and however it is written to, and finds as much with it.
    #[tokio::test]
    async fn a_large_table_keeps_its_vector_index_in_one_part() {
        let tmp = tempfile::tempdir().unwrap();
        let mut s = Storage::open(tmp.path(), Some(16)).await.unwrap();
        s.vector_index_min_rows = 256;
        s.plant_vector_segments_for_test(300, 12).await;
        assert_eq!(vector_segments(&s).await, 13);

        // The compaction takes the parts out, the update after it trains one.
        s.compact_all().await.unwrap();
        assert_eq!(fragment_ids(&s.table).await.len(), 1);
        assert_eq!(vector_segments(&s).await, 0);
        assert!(s.index_update_wait().is_some(), "an index is wanted");
        s.update_search_indexes().await.unwrap();
        assert_eq!(vector_segments(&s).await, 1);
        assert_eq!(s.vector_rebuild_count(), 1);
        let recall = group_recall(&s, 9).await;
        assert!(recall >= 0.9, "found {recall} of the nearest rows");

        // A few new rows are scanned. They cost no training, no part of their
        // own and no commit for the vector index.
        for i in 312..320 {
            let before = s.table.version().await.unwrap();
            let doc = Storage::doc_in_group_for_test(i);
            let vector = doc.embedding.clone().unwrap();
            s.upsert_docs(&[doc]).await.unwrap();
            s.update_search_indexes().await.unwrap();
            assert_eq!(s.table.version().await.unwrap(), before + 2);
            let nearest = s.vector_query(&vector, 1).await.unwrap();
            assert_eq!(nearest[0].id, format!("v{i:04}"));
        }
        s.compact_all().await.unwrap();
        assert_eq!(vector_segments(&s).await, 1);
        assert_eq!(fragment_ids(&s.table).await.len(), 2, "with and without");
        assert_eq!(s.vector_rebuild_count(), 1);

        // Many of them are worth a new index.
        let more: Vec<Doc> = (320..360).map(Storage::doc_in_group_for_test).collect();
        s.upsert_docs(&more).await.unwrap();
        s.update_search_indexes().await.unwrap();
        let state = Storage::vector_index_state(&s.table).await.unwrap();
        assert_eq!((state.segments, state.unindexed), (1, 0));
        assert_eq!(s.vector_rebuild_count(), 2);
        assert!(group_recall(&s, 9).await >= 0.9);
    }

    /// Each commit writes the manifest whole, so an edit makes two, its own and
    /// one for the eight indexes, and an update that finds nothing changed none.
    #[tokio::test]
    async fn an_edit_and_its_index_update_are_two_commits() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[
            fixture_doc("a", "one", "x"),
            fixture_doc("b", "two", "x"),
            fixture_doc("c", "three", "x"),
        ])
        .await
        .unwrap();
        s.update_search_indexes().await.unwrap();

        for what in ["an edited row", "a new row", "a deleted row"] {
            let before = s.table.version().await.unwrap();
            let done = match what {
                "an edited row" => s.upsert_docs(&[fixture_doc("a", "edited", "x")]).await,
                "a new row" => s.upsert_docs(&[fixture_doc("d", "new", "x")]).await,
                _ => s.delete_by_id("b").await,
            };
            done.unwrap();
            s.update_search_indexes().await.unwrap();
            assert_eq!(s.table.version().await.unwrap(), before + 2, "{what}");
            assert!(all_current(&fts_coverage(&s).await), "{what}");
            assert!(all_current(&scalar_coverage(&s).await), "{what}");

            s.mark_search_indexes_dirty();
            s.update_search_indexes().await.unwrap();
            assert_eq!(s.table.version().await.unwrap(), before + 2, "{what}");
        }
        let dataset = s.table.dataset().unwrap().get().await.unwrap();
        let indices = lance::index::DatasetIndexExt::load_indices(&*dataset)
            .await
            .unwrap();
        assert_eq!(
            indices.len(),
            FTS_COLUMNS.len() + SCALAR_INDEX_COLUMNS.len(),
            "each index was replaced, not added to"
        );
    }

    // --- v0.3: atlas migration + update + read round-trip --------------

    #[tokio::test]
    async fn open_creates_atlas_columns_on_empty_dataset() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let schema = s.table.schema().await.unwrap();
        let names: Vec<&str> = schema.fields().iter().map(|f| f.name().as_str()).collect();
        assert!(names.contains(&"atlas_x"));
        assert!(names.contains(&"atlas_y"));
        assert!(names.contains(&"atlas_cluster"));
    }

    #[tokio::test]
    async fn open_is_idempotent_on_atlas_columns() {
        let tmp = tempfile::tempdir().unwrap();
        // First open creates the table + adds atlas columns.
        let s1 = Storage::open(tmp.path(), None).await.unwrap();
        s1.upsert_docs(&[doc_with_embedding("a", "x", "y")])
            .await
            .unwrap();
        drop(s1);
        // Second open re-runs the migration; should no-op + not error.
        let s2 = Storage::open(tmp.path(), None).await.unwrap();
        let count = s2.count_rows().await.unwrap();
        assert_eq!(count, 1);
    }

    // --- v0.9 M1: memory-meta migration + projection round-trip --------

    #[tokio::test]
    async fn open_creates_memory_columns_on_empty_dataset() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let schema = s.table.schema().await.unwrap();
        let names: Vec<&str> = schema.fields().iter().map(|f| f.name().as_str()).collect();
        assert!(names.contains(&"kb_salience"));
        assert!(names.contains(&"kb_decay"));
        assert!(names.contains(&"kb_supersedes"));
    }

    #[tokio::test]
    async fn memory_metas_read_back_through_search_projection() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let mut d = doc_with_embedding("a", "alpha memory", "body text");
        d.kb_salience = Some(0.8);
        d.kb_decay = Some("fast".into());
        d.kb_supersedes = Some("dead00beef00".into());
        d.mtime_unix = 1_700_000_000;
        s.upsert_docs(&[d]).await.unwrap();

        // The widened search projection (M1) carries the memory metas +
        // mtime so `memory::rerank` can read them off a search hit.
        let qvec = toy_embed("alpha memory body text");
        let hits = s.vector_query(&qvec, 5).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].kb_salience, Some(0.8));
        assert_eq!(hits[0].kb_decay.as_deref(), Some("fast"));
        assert_eq!(hits[0].kb_supersedes.as_deref(), Some("dead00beef00"));
        assert_eq!(hits[0].mtime_unix, Some(1_700_000_000));
    }

    #[tokio::test]
    async fn open_creates_u3_provenance_columns_on_empty_dataset() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let schema = s.table.schema().await.unwrap();
        let names: Vec<&str> = schema.fields().iter().map(|f| f.name().as_str()).collect();
        assert!(names.contains(&"kb_author"));
        assert!(names.contains(&"kb_source_kb"));
        assert!(names.contains(&"kb_source_artifact"));
        assert!(names.contains(&"kb_source_anchor"));
    }

    // CT-A1 — storage round-trip: write a highlight-provenance memory
    // fixture through the same `upsert_docs` path the indexer uses, then
    // read it back through the widened `SEARCH_PROJECTION` (what recall
    // actually queries) AND `get_full_doc` (what relocate/F3a reads).
    #[tokio::test]
    async fn u3_provenance_read_back_through_search_projection_and_full_doc() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let mut d = doc_with_embedding("h1", "Highlighted claim", "the selection, verbatim");
        d.kb_author = Some("you".into());
        d.kb_source_kb = Some("kb-docs".into());
        d.kb_source_artifact = Some("a1b2c3d4e5f6".into());
        d.kb_source_anchor = Some(r#"{"kind":"section","id":"intro"}"#.into());
        s.upsert_docs(&[d]).await.unwrap();

        let qvec = toy_embed("Highlighted claim the selection, verbatim");
        let hits = s.vector_query(&qvec, 5).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].kb_author.as_deref(), Some("you"));
        assert_eq!(hits[0].kb_source_kb.as_deref(), Some("kb-docs"));
        assert_eq!(hits[0].kb_source_artifact.as_deref(), Some("a1b2c3d4e5f6"));
        assert_eq!(
            hits[0].kb_source_anchor.as_deref(),
            Some(r#"{"kind":"section","id":"intro"}"#)
        );

        let full = s.get_full_doc("h1").await.unwrap().expect("h1 exists");
        assert_eq!(full.kb_author.as_deref(), Some("you"));
        assert_eq!(full.kb_source_kb.as_deref(), Some("kb-docs"));
        assert_eq!(full.kb_source_artifact.as_deref(), Some("a1b2c3d4e5f6"));
        assert_eq!(
            full.kb_source_anchor.as_deref(),
            Some(r#"{"kind":"section","id":"intro"}"#)
        );
    }

    #[tokio::test]
    async fn list_docs_with_kb_source_artifact_matches_the_kb_and_id_pair() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let mut lifted = fixture_doc("mem1", "Lifted claim", "body");
        lifted.kb_source_kb = Some("kb-docs".into());
        lifted.kb_source_artifact = Some("a1b2c3d4e5f6".into());
        // Same artifact id, but from a DIFFERENT source kb — must not match
        // (invariant #27: an id alone isn't unique across kbs).
        let mut other_kb = fixture_doc("mem2", "Different origin kb", "body");
        other_kb.kb_source_kb = Some("kb-other".into());
        other_kb.kb_source_artifact = Some("a1b2c3d4e5f6".into());
        // Same source kb, but a different artifact id — must not match.
        let mut other_id = fixture_doc("mem3", "Different origin id", "body");
        other_id.kb_source_kb = Some("kb-docs".into());
        other_id.kb_source_artifact = Some("deadbeefcafe".into());
        // No provenance at all — an ordinary `kb remember` — must not match.
        let plain = fixture_doc("mem4", "No provenance", "body");
        s.upsert_docs(&[lifted, other_kb, other_id, plain])
            .await
            .unwrap();

        let rows = s
            .list_docs_with_kb_source_artifact("kb-docs", "a1b2c3d4e5f6", 10)
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "mem1");
        assert_eq!(rows[0].kb_source_kb.as_deref(), Some("kb-docs"));
        assert_eq!(rows[0].kb_source_artifact.as_deref(), Some("a1b2c3d4e5f6"));
    }

    #[tokio::test]
    async fn list_docs_with_kb_source_artifact_empty_inputs_yield_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        assert!(s
            .list_docs_with_kb_source_artifact("", "a1b2c3d4e5f6", 10)
            .await
            .unwrap()
            .is_empty());
        assert!(s
            .list_docs_with_kb_source_artifact("kb-docs", "", 10)
            .await
            .unwrap()
            .is_empty());
    }

    // --- MI-W2.4a: lineage-walk lance methods ---------------------------

    #[tokio::test]
    async fn lineage_by_id_reads_forward_pointer_and_status() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let mut old = fixture_doc("old1", "Old Fact", "body");
        old.kb_status = Some("forgotten".into());
        let mut new = fixture_doc("new1", "New Fact", "body");
        new.kb_supersedes = Some("old1".into());
        s.upsert_docs(&[old, new]).await.unwrap();

        let forward = s.lineage_by_id("new1").await.unwrap().expect("new1 exists");
        assert_eq!(forward.kb_supersedes.as_deref(), Some("old1"));

        let target = s.lineage_by_id("old1").await.unwrap().expect("old1 exists");
        assert_eq!(target.kb_status.as_deref(), Some("forgotten"));
        assert_eq!(target.kb_supersedes, None);

        assert!(s.lineage_by_id("doesnotexist0").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn find_superseded_by_reverse_lookup() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let old = fixture_doc("old2", "Old", "body");
        let mut new = fixture_doc("new2", "New", "body");
        new.kb_supersedes = Some("old2".into());
        s.upsert_docs(&[old, new]).await.unwrap();

        let matches = s.find_superseded_by("old2").await.unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].id, "new2");

        // A memory nothing supersedes → empty, not an error.
        assert!(s.find_superseded_by("new2").await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn find_superseded_by_sorts_ambiguous_matches_deterministically() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        // Two DIFFERENT memories both (unusually) claim to supersede the
        // same target — an ambiguous fork nothing prevents at write time.
        let old = fixture_doc("old3", "Old", "body");
        let mut a = fixture_doc("zzz-later", "A", "body");
        a.kb_supersedes = Some("old3".into());
        a.created_unix = Some(200);
        let mut b = fixture_doc("aaa-earlier", "B", "body");
        b.kb_supersedes = Some("old3".into());
        b.created_unix = Some(100);
        s.upsert_docs(&[old, a, b]).await.unwrap();

        let matches = s.find_superseded_by("old3").await.unwrap();
        assert_eq!(matches.len(), 2, "both branches returned, none dropped");
        // Sorted by created_unix ascending — the earlier claim first,
        // regardless of id/insertion order.
        assert_eq!(matches[0].id, "aaa-earlier");
        assert_eq!(matches[1].id, "zzz-later");
    }

    #[tokio::test]
    async fn update_atlas_writes_then_list_with_atlas_reads_back() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[
            doc_with_embedding("a", "alpha", "x"),
            doc_with_embedding("b", "beta", "y"),
        ])
        .await
        .unwrap();
        s.update_atlas(&[("a".into(), 0.25, 0.75, 1), ("b".into(), 0.6, 0.4, 2)])
            .await
            .unwrap();
        let mut docs = s.list_docs_with_atlas(10).await.unwrap();
        docs.sort_by(|a, b| a.id.cmp(&b.id));
        assert_eq!(docs.len(), 2);
        let a = &docs[0];
        assert_eq!(a.id, "a");
        assert!((a.atlas_x.unwrap() - 0.25).abs() < 1e-5);
        assert!((a.atlas_y.unwrap() - 0.75).abs() < 1e-5);
        assert_eq!(a.atlas_cluster, Some(1));
        let b = &docs[1];
        assert_eq!(b.atlas_cluster, Some(2));
    }

    /// A recompute is one commit whatever its size, touches only the atlas
    /// columns of rows that exist, and leaves the search indexes covering
    /// every row.
    #[tokio::test]
    async fn update_atlas_is_one_commit_and_moves_no_row() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let docs: Vec<Doc> = (0..50)
            .map(|i| doc_with_embedding(&format!("d{i:02}"), &format!("title {i}"), "body"))
            .collect();
        // Two fragments, the second patched only in part.
        s.upsert_docs(&docs[..30]).await.unwrap();
        s.upsert_docs(&docs[30..]).await.unwrap();
        s.update_fts_index().await.unwrap();

        let mut rows: Vec<(String, f32, f32, i16)> = docs
            .iter()
            .enumerate()
            .map(|(i, d)| {
                (
                    d.id.clone(),
                    i as f32 * 0.1,
                    -(i as f32) / 3.0,
                    i as i16 % 7,
                )
            })
            .collect();
        rows[40].1 = f32::NAN;
        rows[41].2 = f32::INFINITY;
        rows.push(("nobody".into(), 1.0, 1.0, 1));
        // A repeated id: the later tuple wins, as with one update per tuple.
        rows.push(("d05".into(), 9.0, 8.0, 3));

        let before = s.dataset_stats().await.unwrap();
        s.update_atlas(&rows).await.unwrap();
        let after = s.dataset_stats().await.unwrap();
        assert_eq!(after.versions, before.versions + 1);
        assert_eq!(after.fragments, before.fragments, "no row moved");
        assert_eq!(after.rows, 50, "no row inserted for an unknown id");

        let got: std::collections::HashMap<String, DocSummary> = s
            .list_docs_with_atlas(100)
            .await
            .unwrap()
            .into_iter()
            .map(|d| (d.id.clone(), d))
            .collect();
        for (i, (id, x, y, cluster)) in rows[..50].iter().enumerate() {
            let d = &got[id];
            let want = match i {
                40 | 41 => (None, None, None),
                5 => (Some(9.0), Some(8.0), Some(3)),
                _ => (Some(*x), Some(*y), Some(*cluster)),
            };
            assert_eq!((d.atlas_x, d.atlas_y, d.atlas_cluster), want, "{id}");
            assert_eq!(d.title, format!("title {i}"));
        }
        let kept = s.get_full_doc("d17").await.unwrap().unwrap();
        assert_eq!(kept.body, "body");
        assert_eq!(kept.embedding, docs[17].embedding);
        assert!(fts_coverage(&s)
            .await
            .iter()
            .all(|c| *c == IndexCoverage::Current));

        // Nothing left to write is no commit at all.
        s.update_atlas(&[("d00".into(), f32::NAN, 0.0, 0)])
            .await
            .unwrap();
        assert_eq!(s.dataset_stats().await.unwrap().versions, after.versions);
        // A second pass replaces the first one's values.
        s.update_atlas(&[("d00".into(), 4.5, 5.5, 6)])
            .await
            .unwrap();
        let d00 = &s.get_by_ids(&["d00".to_string()]).await.unwrap()[0];
        assert_eq!(
            (d00.atlas_x, d00.atlas_y, d00.atlas_cluster),
            (Some(4.5), Some(5.5), Some(6))
        );
    }

    /// Healing many file times is one commit and stores what one update per
    /// file stored.
    #[tokio::test]
    async fn touch_mtimes_is_one_commit() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let docs: Vec<Doc> = (0..20)
            .map(|i| {
                let mut d = fixture_doc(&format!("m{i:02}"), &format!("title {i}"), "body");
                d.mtime_unix = 1_000 + i;
                d
            })
            .collect();
        s.upsert_docs(&docs).await.unwrap();
        let mut rows: Vec<(String, i64)> = (1..20)
            .map(|i| (format!("m{i:02}"), 2_000_000_000_000 + i))
            .collect();
        rows.push(("nobody".into(), 5));

        let before = s.dataset_stats().await.unwrap().versions;
        s.touch_mtimes(&rows).await.unwrap();
        let after = s.dataset_stats().await.unwrap();
        assert_eq!(after.versions, before + 1);
        assert_eq!(after.rows, 20);
        let mut got = s.list_docs(100).await.unwrap();
        got.sort_by(|a, b| a.id.cmp(&b.id));
        for (i, d) in got.iter().enumerate() {
            let want = if i == 0 {
                1_000
            } else {
                2_000_000_000_000 + i as i64
            };
            assert_eq!(d.mtime_unix, Some(want), "{}", d.id);
            assert_eq!(d.title, format!("title {i}"));
        }
    }

    #[tokio::test]
    async fn list_docs_default_omits_atlas_fields() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[doc_with_embedding("a", "x", "y")])
            .await
            .unwrap();
        s.update_atlas(&[("a".into(), 0.1, 0.2, 3)]).await.unwrap();
        let docs = s.list_docs(10).await.unwrap();
        // The slim shape doesn't request the columns, so the helper
        // returns None for them.
        assert_eq!(docs.len(), 1);
        assert!(docs[0].atlas_x.is_none());
        assert!(docs[0].atlas_y.is_none());
        assert!(docs[0].atlas_cluster.is_none());
    }

    #[tokio::test]
    async fn list_docs_returns_most_recently_indexed_when_truncated() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let mut docs: Vec<Doc> = (0..5)
            .map(|i| {
                let mut d = doc_with_embedding(
                    &format!("d{i}"),
                    &format!("title-{i}"),
                    &format!("body-{i}"),
                );
                d.indexed_at_unix = 1_000 + i as i64;
                d
            })
            .collect();
        // Insert in reverse-time order so lance storage order can't
        // accidentally coincide with the indexed-time order.
        docs.reverse();
        s.upsert_docs(&docs).await.unwrap();

        let truncated = s.list_docs(2).await.unwrap();
        assert_eq!(truncated.len(), 2);
        assert_eq!(truncated[0].id, "d4");
        assert_eq!(truncated[1].id, "d3");

        let full = s.list_docs(10).await.unwrap();
        let ids: Vec<&str> = full.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids, ["d4", "d3", "d2", "d1", "d0"]);
    }

    // GC-B1 — a bulk reindex commonly lands many rows at the SAME
    // `indexed_at_unix` second; `gallery_snapshot` (kb-server) memoizes
    // `list_docs`'s row order verbatim as the served gallery (root
    // invariant #15), so an unbroken tie must not ride physical scan
    // order. All 3 docs here share one timestamp; the tie resolves
    // id-ascending regardless of insertion order.
    #[test]
    fn list_docs_tie_break_is_insertion_order_independent() {
        use crate::test_support::assert_order_independent;
        let rows = vec!["z", "a", "m"];
        assert_order_independent(&rows, 8, |ids| {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let tmp = tempfile::tempdir().unwrap();
                let s = Storage::open(tmp.path(), None).await.unwrap();
                let docs: Vec<Doc> = ids
                    .into_iter()
                    .map(|id| {
                        let mut d = doc_with_embedding(id, id, id);
                        d.indexed_at_unix = 1_000; // identical for every row
                        d
                    })
                    .collect();
                s.upsert_docs(&docs).await.unwrap();
                s.list_docs(10)
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|d| d.id)
                    .collect::<Vec<_>>()
            })
        });
    }

    #[tokio::test]
    async fn list_embeddings_returns_id_and_vector_pairs() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[
            doc_with_embedding("a", "alpha", "x"),
            doc_with_embedding("b", "beta", "y"),
        ])
        .await
        .unwrap();
        let embs = s.list_embeddings().await.unwrap();
        assert_eq!(embs.len(), 2);
        for (id, v) in &embs {
            assert!(id == "a" || id == "b");
            assert_eq!(v.len(), 384);
        }
    }

    #[tokio::test]
    async fn list_embeddings_is_sorted_by_id() {
        // GC-B1 — `list_embeddings` is a plain `select` with no ORDER BY;
        // lance returns physical scan order (unsorted WalkDir / merge_insert
        // insertion order — docs/research/
        // atlas-input-order-determinism-2026-07.html §2). It is the sole
        // input to the order-sensitive `compute_layout` (atlas recompute/
        // recluster), so its OWN contract is now "id-ascending", not
        // "whatever lance handed back". Insert out of id order and check.
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[
            doc_with_embedding("z", "zeta", "z"),
            doc_with_embedding("a", "alpha", "a"),
            doc_with_embedding("m", "mu", "m"),
        ])
        .await
        .unwrap();
        let pairs = s.list_embeddings().await.unwrap();
        let ids: Vec<&str> = pairs.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["a", "m", "z"],
            "list_embeddings must be id-ascending"
        );
    }

    // GC-B1 — the atlas input, over N seeded insertion orders: regardless
    // of which order the 3 docs are upserted in (each upsert is its own
    // tiny fragment/merge_insert commit), `list_embeddings` must always
    // return the same id-ascending sequence.
    #[test]
    fn list_embeddings_order_is_insertion_order_independent() {
        use crate::test_support::assert_order_independent;
        let rows = vec![
            ("z", "zeta", "z"),
            ("a", "alpha", "a"),
            ("m", "mu", "m"),
            ("q", "qux", "q"),
        ];
        assert_order_independent(&rows, 8, |docs| {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let tmp = tempfile::tempdir().unwrap();
                let s = Storage::open(tmp.path(), None).await.unwrap();
                let fixtures: Vec<Doc> = docs
                    .into_iter()
                    .map(|(id, title, body)| doc_with_embedding(id, title, body))
                    .collect();
                s.upsert_docs(&fixtures).await.unwrap();
                s.list_embeddings()
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|(id, _)| id)
                    .collect::<Vec<_>>()
            })
        });
    }

    #[tokio::test]
    async fn clear_embeddings_nulls_all_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[
            doc_with_embedding("a", "alpha", "x"),
            doc_with_embedding("b", "beta", "y"),
        ])
        .await
        .unwrap();
        s.table
            .update()
            .column("content_hash", "'abc'")
            .execute()
            .await
            .unwrap();
        assert_eq!(s.list_content_hashes().await.unwrap().len(), 2);
        assert_eq!(s.list_embeddings().await.unwrap().len(), 2);
        s.clear_embeddings().await.unwrap();
        // Or the next start would take both for done.
        assert!(s.list_content_hashes().await.unwrap().is_empty());
        // After clearing, list_embeddings (which skips nulls) returns
        // zero rows even though the rows themselves still exist.
        assert_eq!(s.list_embeddings().await.unwrap().len(), 0);
        assert_eq!(s.count_rows().await.unwrap(), 2);
    }

    // --- N-track: notes list + task columns ----------------------------

    #[tokio::test]
    async fn open_creates_task_columns_on_empty_dataset() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let schema = s.table.schema().await.unwrap();
        let names: Vec<&str> = schema.fields().iter().map(|f| f.name().as_str()).collect();
        assert!(names.contains(&"task_done"));
        assert!(names.contains(&"task_total"));
    }

    #[tokio::test]
    async fn list_notes_filters_to_category_note_with_task_counts() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let mut note = fixture_doc("n", "Deploy", "tasks");
        note.path = "/tmp/n.md".into(); // a real note is Markdown
        note.kb_category = Some("note".into());
        note.task_done = Some(1);
        note.task_total = Some(3);
        let mut research = fixture_doc("r", "Research", "prose");
        research.kb_category = Some("research".into());
        // Regression (the kb.example.com bug): an HTML artifact merely tagged
        // `kb-category: note` is NOT an editable note and must be filtered out
        // (else it pollutes /notes + vanishes from the gallery). `fixture_doc`
        // already gives it a `.html` path.
        let mut html_note = fixture_doc("h", "HTML write-up", "<p>prose</p>");
        html_note.kb_category = Some("note".into());
        s.upsert_docs(&[note, research, html_note]).await.unwrap();

        let notes = s.list_notes(u32::MAX).await.unwrap();
        assert_eq!(
            notes.len(),
            1,
            "only the Markdown kb_category=note row returns (HTML note excluded)"
        );
        assert_eq!(notes[0].id, "n");
        assert_eq!(notes[0].task_done, Some(1));
        assert_eq!(notes[0].task_total, Some(3));
    }

    #[tokio::test]
    async fn memory_counts_by_session_groups_and_skips_transcripts() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        assert!(s.memory_counts_by_session().await.unwrap().is_empty());

        let mut a = fixture_doc("a", "Memory A", "body");
        a.kb_session = Some("s1".into());
        let mut b = fixture_doc("b", "Memory B", "body");
        b.kb_session = Some("s1".into());
        let mut c = fixture_doc("c", "Memory C", "body");
        c.kb_session = Some("s2".into());
        // The memory-session transcript row itself is excluded, also when it
        // is the only row that names its session.
        let mut t = fixture_doc("t", "Transcript", "jsonl digest");
        t.kb_session = Some("s1".into());
        t.kb_category = Some("memory-session".into());
        let mut alone = fixture_doc("alone", "Transcript", "jsonl digest");
        alone.kb_session = Some("s0".into());
        alone.kb_category = Some("memory-session".into());
        // Documents of any other category count.
        let mut d = fixture_doc("d", "Memory D", "body");
        d.kb_session = Some("s3".into());
        d.kb_category = Some("memory-user".into());
        // No session, or an empty one — ignored.
        let plain = fixture_doc("p", "Plain", "body");
        let mut blank = fixture_doc("e", "Blank", "body");
        blank.kb_session = Some(String::new());
        s.upsert_docs(&[a, b, c, t, alone, d, plain, blank])
            .await
            .unwrap();

        let mut all: Vec<(String, u64)> = s
            .memory_counts_by_session()
            .await
            .unwrap()
            .into_iter()
            .collect();
        all.sort();
        let want = [("s1", 2u64), ("s2", 1), ("s3", 1)].map(|(sid, n)| (sid.to_string(), n));
        assert_eq!(all, want);
    }

    #[tokio::test]
    async fn task_columns_back_compat_null() {
        // A row written without task counts reads back None (not 0), so the
        // additive columns are backward-compatible with pre-v17 rows.
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let mut note = fixture_doc("n", "Old note", "x");
        note.path = "/tmp/n.md".into(); // a real note is Markdown
        note.kb_category = Some("note".into());
        // task_done/total left as None (placeholder default).
        s.upsert_docs(&[note]).await.unwrap();
        let notes = s.list_notes(u32::MAX).await.unwrap();
        assert_eq!(notes[0].task_done, None);
        assert_eq!(notes[0].task_total, None);
    }

    // ---- GC-B2: decode-skip observability ----

    fn malformed_batch() -> arrow::record_batch::RecordBatch {
        use arrow::array::Int64Array;
        use arrow::datatypes::{DataType, Field, Schema};
        // None of `id`/`title`/`path`/`kb_category` present — every required
        // string column is missing, so the typed decode must skip it.
        let schema = Arc::new(Schema::new(vec![Field::new(
            "unrelated_col",
            DataType::Int64,
            false,
        )]));
        arrow::record_batch::RecordBatch::try_new(schema, vec![Arc::new(Int64Array::from(vec![1]))])
            .unwrap()
    }

    /// KEPTPERF — reference: materialise everything, sort, truncate.
    fn newest_reference(
        rows: &[(i64, String, String)],
        cap: usize,
    ) -> (Vec<(i64, String, String)>, bool) {
        let mut v = rows.to_vec();
        v.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let truncated = v.len() > cap;
        v.truncate(cap);
        (v, truncated)
    }

    /// KEPTPERF — the bound is on rows held, not time: 10 000 rows with
    /// heavy mtime ties stream through a cap-7 selector and at no step does
    /// the heap hold more than cap + 1; the answer equals sort-then-truncate.
    #[test]
    fn newest_selector_never_holds_more_than_cap_plus_one() {
        let cap = 7;
        let mut sel = NewestSelector::new(cap);
        let mut all = Vec::new();
        for i in 0..10_000u64 {
            // Few distinct mtimes (ties) and ids that do not sort in insert order.
            let row = (
                (i % 13) as i64,
                format!("id{:05}", (i * 7919) % 10_000),
                format!("p{i}"),
            );
            all.push(row.clone());
            sel.push(row);
            assert!(
                sel.heap.len() <= cap + 1,
                "heap exceeded cap + 1 at row {i}"
            );
        }
        assert_eq!(sel.max_live(), cap + 1);
        let got = sel.finish();
        let (want, truncated) = newest_reference(&all, cap);
        assert_eq!(got.rows, want);
        assert_eq!(got.truncated, truncated);
        assert!(got.truncated);
    }

    #[test]
    fn newest_selector_edges_exact_cap_and_empty_and_zero() {
        let rows: Vec<(i64, String, String)> = (0..4)
            .map(|i| (i as i64 % 2, format!("i{}", 3 - i), "p".to_string()))
            .collect();
        let mut sel = NewestSelector::new(4);
        rows.iter().cloned().for_each(|r| sel.push(r));
        let got = sel.finish();
        assert!(!got.truncated, "exactly cap rows is not truncated");
        assert_eq!(got.rows, newest_reference(&rows, 4).0);
        assert!(!NewestSelector::new(3).finish().truncated);
        let mut z = NewestSelector::new(0);
        rows.iter().cloned().for_each(|r| z.push(r));
        let got = z.finish();
        assert!(got.rows.is_empty() && got.truncated);
    }

    /// KEPTPERF — a widened projection (title, body, vectors) would defeat
    /// the point of the slim read.
    #[test]
    fn newest_projection_is_exactly_id_path_mtime() {
        assert_eq!(NEWEST_PROJECTION, ["id", "path", "mtime_unix"]);
    }

    #[test]
    fn batches_to_summaries_skips_malformed_batch_and_counts_it() {
        let skips = DecodeSkipCounter::default();
        let hits = batches_to_summaries(&[malformed_batch()], &skips);
        assert!(hits.is_empty(), "malformed batch contributes no rows");
        assert_eq!(skips.count.load(std::sync::atomic::Ordering::Relaxed), 1);
    }

    #[test]
    fn batches_to_embeddings_skips_malformed_batch_and_counts_it() {
        let skips = DecodeSkipCounter::default();
        let pairs = batches_to_embeddings(&[malformed_batch()], &skips);
        assert!(pairs.is_empty(), "malformed batch contributes no rows");
        assert_eq!(skips.count.load(std::sync::atomic::Ordering::Relaxed), 1);
    }

    #[test]
    fn a_batch_without_rows_is_no_decode_skip() {
        let skips = DecodeSkipCounter::default();
        let empty = [malformed_batch().slice(0, 0)];
        assert!(batches_to_summaries(&empty, &skips).is_empty());
        assert!(batches_to_embeddings(&empty, &skips).is_empty());
        assert_eq!(skips.count.load(std::sync::atomic::Ordering::Relaxed), 0);
        assert!(!skips.warned.load(std::sync::atomic::Ordering::Relaxed));
    }

    /// The count is in rows, and the text tells a missing column from one of
    /// another type.
    #[test]
    fn a_decode_skip_counts_the_rows_and_names_the_column() {
        use arrow::array::{ArrayRef, Int64Array, StringArray};
        let ids: ArrayRef = Arc::new(StringArray::from(vec!["a", "b", "c"]));
        let titles: ArrayRef = Arc::new(Int64Array::from(vec![1, 2, 3]));
        let batch =
            arrow::record_batch::RecordBatch::try_from_iter([("id", ids), ("title", titles)])
                .unwrap();
        assert_eq!(
            column_fault(&batch, "title", "Utf8"),
            "column `title` is Int64, not Utf8"
        );
        assert_eq!(
            column_fault(&batch, "path", "Utf8"),
            "column `path` (Utf8) is missing"
        );

        let skips = DecodeSkipCounter::default();
        assert!(batches_to_summaries(std::slice::from_ref(&batch), &skips).is_empty());
        assert_eq!(skips.count.load(std::sync::atomic::Ordering::Relaxed), 3);
        // Readable ids, but no vectors: these rows are lost too.
        assert!(batches_to_embeddings(&[batch], &skips).is_empty());
        assert_eq!(skips.count.load(std::sync::atomic::Ordering::Relaxed), 6);
    }

    #[test]
    fn the_corpus_is_named_by_the_directory_above_the_table() {
        assert_eq!(corpus_of(Path::new("/state/notes/lance")), "notes");
        assert_eq!(corpus_of(Path::new("/")), "/");
    }

    #[test]
    fn decode_skip_counter_warns_once_but_counts_every_skip() {
        use std::sync::atomic::Ordering;
        let skips = DecodeSkipCounter::default();
        assert!(!skips.warned.load(Ordering::Relaxed));
        skips.note(1, "first skip");
        assert_eq!(skips.count.load(Ordering::Relaxed), 1);
        assert!(
            skips.warned.load(Ordering::Relaxed),
            "latch flips on first skip"
        );
        // A second (and third) skip keeps incrementing the count; the latch
        // just stays flipped (no re-warn, but this test only proves the
        // counter — the "only one WARN emitted" half is a log side-effect
        // this unit test doesn't capture).
        skips.note(1, "second skip");
        skips.note(1, "third skip");
        assert_eq!(skips.count.load(Ordering::Relaxed), 3);
    }

    #[tokio::test]
    async fn storage_decode_skip_count_starts_zero_and_reflects_the_counter() {
        // Wired through `Storage::decode_skip_count()` — the getter the
        // `/api/stats` route reads. A fresh dataset has decoded nothing
        // malformed yet, so it starts at 0; bumping the internal counter
        // (as the two skip sites above do) is reflected immediately.
        let tmp = tempfile::tempdir().unwrap();
        let lance = tmp.path().join("notes").join("lance");
        let s = Storage::open(&lance, None).await.unwrap();
        assert_eq!(s.decode_skips.corpus, "notes", "the log line names it");
        assert_eq!(s.decode_skip_count(), 0);
        s.decode_skips.note(2, "synthetic test skip");
        assert_eq!(s.decode_skip_count(), 2);
    }

    /// GC-B7 — `compact_all` (production defaults) never physically reclaims
    /// disk inside a fast test: the 24-hour retention window and
    /// `delete_unverified: false` exist so an in-flight index build is not
    /// unlinked, and every version here is milliseconds old. This test
    /// exercises the actual reclaim mechanism via `compact_all_with_retention`
    /// with a zero window + `delete_unverified: true` — the knobs `compact_all`
    /// can't expose without breaking that safety margin — proving the
    /// mechanism itself (not just that it's gated) actually frees old-version
    /// bytes instead of the `old_versions_removed=0` the 2026-07-11 scale test
    #[tokio::test]
    async fn compact_all_with_retention_reclaims_old_versions() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();

        // One `upsert_docs` call per doc (worst case: one manifest version
        // per doc, exactly the pre-GC-B7 ingest pattern) plus a second pass
        // that re-upserts every doc with a bigger body, so each id's FIRST
        // version becomes superseded — that's the disk this test proves gets
        // reclaimed.
        for i in 0..20 {
            let d = fixture_doc(&format!("r{i}"), &format!("doc {i}"), "small body");
            s.upsert_docs(std::slice::from_ref(&d)).await.unwrap();
        }
        for i in 0..20 {
            let d = fixture_doc(
                &format!("r{i}"),
                &format!("doc {i} revised"),
                &"revised body ".repeat(200),
            );
            s.upsert_docs(std::slice::from_ref(&d)).await.unwrap();
        }

        let before = s.dataset_stats().await.unwrap();
        assert_eq!(before.rows, 20);
        assert!(
            before.versions >= 40,
            "expected ≥40 manifest versions from 40 individual upserts, got {}",
            before.versions
        );

        let stats = s
            .compact_all_with_retention(0, true)
            .await
            .expect("compact_all_with_retention should succeed");
        assert!(
            stats.old_versions_removed > 0,
            "a 0-minute retention window with delete_unverified=true must reclaim \
             SOME old manifest versions, got stats: {stats:?}"
        );

        let after = s.dataset_stats().await.unwrap();
        assert_eq!(after.rows, 20, "row data must survive the reclaim intact");
        assert!(
            after.versions < before.versions,
            "expected fewer manifest versions after reclaim ({} → {})",
            before.versions,
            after.versions
        );

        // Every doc is still resolvable with its revised (post-supersede)
        // content — the reclaim pruned OLD versions, not live rows.
        let hit = s.get_by_id("r0").await.unwrap();
        assert!(
            hit.is_some_and(|d| d.title == "doc 0 revised"),
            "surviving row must be the latest (post-supersede) content"
        );
    }

    // ---- Fix 1/2/3: cache caps, rebuild throttle, orphan _indices GC ----
    #[test]
    fn shared_lance_session_reuses_matching_caps() {
        let a = shared_lance_session(1024, 512);
        let b = shared_lance_session(1024, 512);
        let c = shared_lance_session(2048, 512);
        assert!(Arc::ptr_eq(&a, &b), "same caps must share one session");
        assert!(
            !Arc::ptr_eq(&a, &c),
            "different caps must not collapse onto one session"
        );
    }

    /// Fix 1 — the capped-cache session path (`open_with_options` with a
    /// custom `lancedb::Session`) opens, writes, and searches exactly like
    /// the legacy uncapped path. 1 MiB caps prove a small-but-nonzero value
    /// works (lance evicts under pressure rather than erroring).
    #[tokio::test]
    async fn open_with_capped_caches_searches_normally() {
        let tmp = tempfile::tempdir().unwrap();
        let opts = LanceOptions {
            index_cache_mb: 1,
            metadata_cache_mb: 1,
            index_rebuild_min_secs: 0,
        };
        let s = Storage::open_with_options(tmp.path(), None, opts)
            .await
            .unwrap();
        s.upsert_docs(&[fixture_doc("a", "Borrow Checker", "lifetime conflicts")])
            .await
            .unwrap();
        s.update_fts_index().await.unwrap();
        let hits = s.bm25_query("borrow", 5, false).await.unwrap();
        assert!(hits.iter().any(|h| h.id == "a"));
    }

    /// Fix 2 — the `index_rebuild_min_secs` spacing: the first update after
    /// open is not held back, one inside the window is (dirty flag left set),
    /// and — the correctness half — the window still finds the new rows because
    /// lance unions the FTS index with a flat BM25 scan over unindexed
    /// fragments (`Scanner::plan_match_query`). Once the window elapses
    /// (simulated by aging the last-build stamp), the next update runs.
    #[tokio::test]
    async fn index_rebuild_throttle_suppresses_rebuild_within_interval() {
        let tmp = tempfile::tempdir().unwrap();
        let opts = LanceOptions {
            index_cache_mb: 0,
            metadata_cache_mb: 0,
            index_rebuild_min_secs: 3600,
        };
        let s = Storage::open_with_options(tmp.path(), None, opts)
            .await
            .unwrap();
        s.upsert_docs(&[fixture_doc("a", "Borrow checker", "lifetime conflicts")])
            .await
            .unwrap();
        // The whole pass, as the actor runs it: a write also marks the vector
        // index behind, and only its own update clears that on a small table.
        s.update_search_indexes().await.unwrap();
        assert_eq!(
            s.fts_rebuild_count(),
            1,
            "first update after open is not held back"
        );

        // A mutation re-dirties, but the rebuild is inside the throttle
        // window → suppressed.
        s.upsert_docs(&[fixture_doc("b", "Garbage collector", "tracing pauses")])
            .await
            .unwrap();
        s.update_search_indexes().await.unwrap();
        assert_eq!(
            s.fts_rebuild_count(),
            1,
            "a second update within the interval is held back"
        );
        let wait = s.index_update_wait().expect("the index is still behind");
        assert!(
            wait > std::time::Duration::from_secs(3000)
                && wait <= std::time::Duration::from_secs(3600),
            "the scheduler is told how long to wait, got {wait:?}"
        );
        assert!(
            s.bm25_query("garbage", 10, false)
                .await
                .unwrap()
                .iter()
                .any(|h| h.id == "b"),
            "throttled window still finds the new row via lance's flat-scan union"
        );

        // Window elapsed → the dirty flag (never cleared) triggers the build.
        *s.last_fts_build.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(std::time::Instant::now() - std::time::Duration::from_secs(3700));
        s.update_search_indexes().await.unwrap();
        assert_eq!(
            s.fts_rebuild_count(),
            2,
            "the first update after the window runs"
        );
        assert_eq!(s.index_update_wait(), None, "nothing left to schedule");
    }

    /// Fix 2 — `index_rebuild_min_secs = 0` opts out: no update is held back.
    #[tokio::test]
    async fn index_rebuild_throttle_zero_disables_throttling() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open_with_options(tmp.path(), None, LanceOptions::unbounded())
            .await
            .unwrap();
        s.upsert_docs(&[fixture_doc("a", "Borrow checker", "lifetime conflicts")])
            .await
            .unwrap();
        s.update_fts_index().await.unwrap();
        s.upsert_docs(&[fixture_doc("b", "Garbage collector", "tracing pauses")])
            .await
            .unwrap();
        s.update_fts_index().await.unwrap();
        assert_eq!(
            s.fts_rebuild_count(),
            2,
            "zero interval = no update held back"
        );
    }

    /// `(id, score)` of a full-text query, in rank order.
    async fn scored(s: &Storage, q: &str) -> Vec<(String, f32)> {
        s.bm25_query(q, 50, false)
            .await
            .unwrap()
            .into_iter()
            .map(|h| (h.id, h.score.expect("a BM25 hit carries its score")))
            .collect()
    }

    fn assert_same_ranking(got: &[(String, f32)], want: &[(String, f32)], when: &str) {
        let ids = |hits: &[(String, f32)]| hits.iter().map(|h| h.0.clone()).collect::<Vec<_>>();
        assert_eq!(ids(got), ids(want), "{when}: different hits");
        for ((id, a), (_, b)) in got.iter().zip(want) {
            assert!((a - b).abs() < 1e-4, "{when}: {id} scored {a}, want {b}");
        }
    }

    async fn fts_coverage(s: &Storage) -> Vec<IndexCoverage> {
        Storage::index_coverages(&s.table, FTS_COLUMNS, fts_index_version())
            .await
            .unwrap()
    }

    /// A row is found from the moment it is written, with no index build: the
    /// index entry made at open tells lance how to tokenize the rows it scans.
    /// "checker" only reaches "Checkers" if that scan lowercases and stems.
    #[tokio::test]
    async fn a_written_row_is_found_before_and_after_the_index_update() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        assert!(scored(&s, "checker").await.is_empty(), "empty corpus");

        let mut prompted = fixture_doc("p", "Unrelated", "nothing to see");
        prompted.prompt = Some("Summarise the ballots".into());
        s.upsert_docs(&[
            fixture_doc("a", "Borrow Checkers", "lifetime conflicts"),
            fixture_doc(
                "b",
                "Garbage Collector",
                "tracing pauses, checker mentioned once",
            ),
            prompted,
        ])
        .await
        .unwrap();
        let before = scored(&s, "checker").await;
        assert_eq!(before.len(), 2, "both rows found by scan: {before:?}");
        assert_eq!(
            scored(&s, "ballot").await.len(),
            1,
            "a column nothing was indexed for is searched too"
        );
        assert_eq!(s.fts_rebuild_count(), 0, "a query never builds an index");

        s.update_fts_index().await.unwrap();
        assert_eq!(s.fts_rebuild_count(), 1);
        assert_same_ranking(&scored(&s, "checker").await, &before, "after the build");

        s.upsert_docs(&[fixture_doc("c", "Type Checkers", "inference")])
            .await
            .unwrap();
        let pending = scored(&s, "checker").await;
        assert_eq!(pending.len(), 3, "indexed and scanned rows: {pending:?}");
        assert_eq!(s.fts_rebuild_count(), 1);
        s.update_fts_index().await.unwrap();
        assert_eq!(scored(&s, "checker").await.len(), 3);
    }

    /// The updated index scores like one trained at once over the same rows,
    /// after a merge of new rows and after an edit and a delete alike.
    #[tokio::test]
    async fn an_updated_index_scores_like_a_freshly_trained_one() {
        async fn trained_on(docs: &[Doc]) -> (tempfile::TempDir, Storage) {
            let tmp = tempfile::tempdir().unwrap();
            let s = Storage::open(tmp.path(), None).await.unwrap();
            s.upsert_docs(docs).await.unwrap();
            s.update_fts_index().await.unwrap();
            (tmp, s)
        }
        let doc = |id: &str, body: &str| fixture_doc(id, "note", body);
        let a = doc("a", "rust borrow rules and a long tail of other words here");
        let b = doc("b", "rust");
        let c = doc("c", "borrow a book from the library, then borrow another");
        let d = doc("d", "rust and rust again, never borrow");
        let e = doc("e", "library opening hours");

        let (_tmp, s) = trained_on(&[a.clone(), b.clone(), c.clone()]).await;
        s.upsert_docs(&[d.clone(), e.clone()]).await.unwrap();
        assert!(
            fts_coverage(&s)
                .await
                .iter()
                .all(|c| matches!(c, IndexCoverage::Behind(_))),
            "the new rows are missing"
        );
        s.update_fts_index().await.unwrap();
        assert!(fts_coverage(&s)
            .await
            .iter()
            .all(|c| *c == IndexCoverage::Current));
        let (_tmp2, fresh) = trained_on(&[a.clone(), b, c, d.clone(), e.clone()]).await;
        for q in ["rust", "borrow", "library", "note"] {
            assert_same_ranking(&scored(&s, q).await, &scored(&fresh, q).await, q);
        }

        let edited = doc("b", "the borrow checker, explained at some length");
        s.upsert_docs(std::slice::from_ref(&edited)).await.unwrap();
        s.delete_by_id("c").await.unwrap();
        assert!(
            fts_coverage(&s)
                .await
                .iter()
                .all(|c| matches!(c, IndexCoverage::Behind(_))),
            "the replaced and the deleted row are still counted"
        );
        s.update_fts_index().await.unwrap();
        let (_tmp3, fresh) = trained_on(&[a, edited, d, e]).await;
        for q in ["rust", "borrow", "library", "note"] {
            assert_same_ranking(&scored(&s, q).await, &scored(&fresh, q).await, q);
        }
    }

    /// The case of a corpus that is captured again all day: only the first
    /// build tokenizes the table, and after every round of edits, deletes and
    /// additions, with a compaction in between, the scores are those of an
    /// index trained at once over the rows that are left.
    #[tokio::test]
    async fn edited_rows_are_taken_out_of_the_index_without_training_it_again() {
        const WORDS: [&str; 7] = [
            "ballot", "harbor", "lantern", "meadow", "quarry", "saddle", "violin",
        ];
        // Length and words follow from the seed, so an edit moves the document
        // count, the average length and the documents per term.
        fn text(seed: usize) -> String {
            (0..3 + seed * 5 % 17)
                .map(|i| WORDS[(seed * 3 + i * i) % WORDS.len()])
                .collect::<Vec<_>>()
                .join(" ")
        }
        fn doc(id: usize, revision: usize) -> Doc {
            let seed = id * 11 + revision * 7;
            let mut d = fixture_doc(&format!("d{id:02}"), WORDS[id % WORDS.len()], &text(seed));
            d.headings = text(seed + 1);
            // An edit can empty a column or fill it again.
            d.code = if seed % 3 == 1 {
                String::new()
            } else {
                text(seed + 2)
            };
            d.prompt = (seed % 2 == 1).then(|| text(seed + 3));
            d
        }
        let columns = FTS_COLUMNS.len() as u64;

        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let mut rows: std::collections::BTreeMap<usize, Doc> =
            (0..12).map(|i| (i, doc(i, 0))).collect();
        let first: Vec<Doc> = rows.values().cloned().collect();
        s.upsert_docs(&first).await.unwrap();
        s.update_fts_index().await.unwrap();
        assert_eq!(s.fts_training_count(), columns, "the first build");

        for round in 1..=6 {
            // One row edited every time, so whole fragments go away too.
            for id in [0, round, round + 4] {
                let edited = doc(id, round);
                s.upsert_docs(std::slice::from_ref(&edited)).await.unwrap();
                rows.insert(id, edited);
            }
            if round % 2 == 0 {
                let gone = 5 + round;
                s.delete_by_id(&format!("d{gone:02}")).await.unwrap();
                rows.remove(&gone);
                let new = doc(20 + round, 0);
                s.upsert_docs(std::slice::from_ref(&new)).await.unwrap();
                rows.insert(20 + round, new);
            }
            assert!(!all_current(&fts_coverage(&s).await), "round {round}");
            if round == 3 {
                // Moves the rows the index points at before it is updated.
                s.compact_all().await.unwrap();
            }
            s.update_fts_index().await.unwrap();
            assert!(all_current(&fts_coverage(&s).await), "round {round}");
            assert_eq!(s.fts_training_count(), columns, "round {round}");

            let tmp = tempfile::tempdir().unwrap();
            let fresh = Storage::open(tmp.path(), None).await.unwrap();
            let left: Vec<Doc> = rows.values().cloned().collect();
            fresh.upsert_docs(&left).await.unwrap();
            fresh.update_fts_index().await.unwrap();
            for q in WORDS.into_iter().chain(["ballot quarry"]) {
                let when = format!("round {round}, {q}");
                let want = scored(&fresh, q).await;
                assert!(!want.is_empty(), "{when}");
                assert_same_ranking(&scored(&s, q).await, &want, &when);
            }
            // Typo tolerance looks words up in the dictionary of the index.
            let typo = |s: Vec<DocSummary>| s.into_iter().map(|d| d.id).collect::<Vec<_>>();
            let want = typo(fresh.bm25_query("lantirn", 50, true).await.unwrap());
            assert!(!want.is_empty(), "round {round}");
            assert_eq!(
                typo(s.bm25_query("lantirn", 50, true).await.unwrap()),
                want,
                "round {round}"
            );
        }

        // The state on disk is the one that was just checked.
        drop(s);
        let s = Storage::open(tmp.path(), None).await.unwrap();
        assert_eq!(s.index_update_wait(), None);
        assert_eq!(s.count_rows().await.unwrap(), rows.len() as u64);
    }

    /// A refresh keeps the analyzer settings of the index it starts from, so
    /// one built with others is trained again. Without that, a change of the
    /// settings would never reach a corpus that already has an index.
    #[tokio::test]
    async fn an_index_with_other_analyzer_settings_is_replaced_after_an_edit() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[
            fixture_doc("a", "Borrow Checkers", "lifetime conflicts"),
            fixture_doc("b", "Garbage Collector", "tracing pauses"),
        ])
        .await
        .unwrap();
        for col in FTS_COLUMNS {
            let unstemmed = crate::boundary_search::fts_index_params().stem(false);
            s.table
                .create_index(&[col], Index::FTS(unstemmed))
                .execute()
                .await
                .unwrap();
        }
        assert!(all_current(&fts_coverage(&s).await));
        assert!(scored(&s, "checker").await.is_empty(), "not stemmed");

        s.upsert_docs(&[fixture_doc("b", "Reference Counting", "no pauses")])
            .await
            .unwrap();
        s.update_fts_index().await.unwrap();
        assert_eq!(s.fts_training_count(), FTS_COLUMNS.len() as u64);
        assert!(all_current(&fts_coverage(&s).await));
        assert_eq!(scored(&s, "checker").await.len(), 1);
    }

    /// An index whose files cannot be read is trained again, as every edit used
    /// to do, rather than failing each update from then on.
    #[tokio::test]
    async fn an_unreadable_index_is_replaced_by_the_next_update() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[
            fixture_doc("a", "Borrow Checker", "lifetime conflicts"),
            fixture_doc("b", "Garbage Collector", "tracing pauses"),
        ])
        .await
        .unwrap();
        s.update_fts_index().await.unwrap();
        drop(s);

        // A new session, so nothing is answered from a cache.
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[fixture_doc("b", "Borrowed Time", "tracing pauses")])
            .await
            .unwrap();
        let indices = tmp
            .path()
            .join(format!("{TABLE_NAME}.lance"))
            .join("_indices");
        std::fs::remove_dir_all(&indices).unwrap();

        s.update_fts_index().await.unwrap();
        assert_eq!(s.fts_training_count(), FTS_COLUMNS.len() as u64);
        assert!(all_current(&fts_coverage(&s).await));
        assert_eq!(scored(&s, "borrow").await.len(), 2);
    }

    /// A restart reads the state of the index off the disk: nothing to do when
    /// it covers the table, exactly one update when it does not.
    #[tokio::test]
    async fn reopening_rebuilds_only_an_index_that_is_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        assert_eq!(s.index_update_wait(), None, "an empty table is up to date");
        s.upsert_docs(&[
            fixture_doc("a", "Borrow Checker", "lifetime conflicts"),
            fixture_doc("b", "Garbage Collector", "tracing pauses"),
        ])
        .await
        .unwrap();
        // Rows deleted before the build leave a deletion file behind; an index
        // trained afterwards is still current.
        s.delete_by_id("b").await.unwrap();
        s.update_fts_index().await.unwrap();
        drop(s);

        let s = Storage::open(tmp.path(), None).await.unwrap();
        assert_eq!(s.index_update_wait(), None, "current on disk");
        let versions = s.table.version().await.unwrap();
        s.update_search_indexes().await.unwrap();
        assert_eq!(s.fts_rebuild_count(), 0);
        assert_eq!(
            s.table.version().await.unwrap(),
            versions,
            "a restart over a current index commits nothing"
        );
        assert_eq!(scored(&s, "borrow").await.len(), 1);
        s.upsert_docs(&[fixture_doc("c", "Borrowed Time", "later")])
            .await
            .unwrap();
        drop(s);

        let s = Storage::open(tmp.path(), None).await.unwrap();
        assert!(s.index_update_wait().is_some(), "behind on disk");
        assert_eq!(scored(&s, "borrow").await.len(), 2, "found meanwhile");
        s.update_search_indexes().await.unwrap();
        s.update_search_indexes().await.unwrap();
        assert_eq!(s.fts_rebuild_count(), 1, "exactly one update");
        assert_eq!(s.index_update_wait(), None);
    }

    async fn scalar_coverage(s: &Storage) -> Vec<IndexCoverage> {
        Storage::index_coverages(&s.table, SCALAR_INDEX_COLUMNS, 0)
            .await
            .unwrap()
    }

    fn all_current(coverage: &[IndexCoverage]) -> bool {
        coverage.iter().all(|c| *c == IndexCoverage::Current)
    }

    /// Both id filters are answered from the index once it is built, and the
    /// answers are right before the build, with rows the index does not know
    /// yet, with a deleted one, and after the next build.
    #[tokio::test]
    async fn id_lookups_use_the_index_and_stay_correct_around_it() {
        async fn plan(s: &Storage, filter: &str) -> String {
            s.table
                .query()
                .only_if(filter)
                .select(Select::columns(&["id", "title"]))
                .explain_plan(true)
                .await
                .unwrap()
        }
        async fn titles(s: &Storage) -> Vec<(String, String)> {
            let ids = ["a", "b", "c", "d", "nobody"].map(String::from);
            let mut many: Vec<(String, String)> = s
                .get_by_ids(&ids)
                .await
                .unwrap()
                .into_iter()
                .map(|d| (d.id, d.title))
                .collect();
            many.sort();
            for id in &ids {
                let one = s.get_by_id(id).await.unwrap().map(|d| d.title);
                let batch = many.iter().find(|(i, _)| i == id).map(|(_, t)| t.clone());
                assert_eq!(one, batch, "{id}");
            }
            many
        }
        let want = |rows: &[(&str, &str)]| -> Vec<(String, String)> {
            rows.iter()
                .map(|(id, title)| (id.to_string(), title.to_string()))
                .collect()
        };

        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[
            fixture_doc("a", "one", "x"),
            fixture_doc("b", "two", "x"),
            fixture_doc("c", "three", "x"),
        ])
        .await
        .unwrap();
        let first = want(&[("a", "one"), ("b", "two"), ("c", "three")]);
        assert!(!plan(&s, "id = 'a'").await.contains("@id_idx"));
        assert_eq!(titles(&s).await, first);

        s.update_fts_index().await.unwrap();
        for filter in ["id = 'a'", "id IN ('a','c')"] {
            let plan = plan(&s, filter).await;
            assert!(plan.contains("@id_idx"), "{filter} scans:\n{plan}");
        }
        assert_eq!(titles(&s).await, first);

        s.upsert_docs(&[
            fixture_doc("a", "edited", "x"),
            fixture_doc("d", "new", "x"),
        ])
        .await
        .unwrap();
        s.delete_by_id("b").await.unwrap();
        let second = want(&[("a", "edited"), ("c", "three"), ("d", "new")]);
        assert_eq!(titles(&s).await, second);
        s.update_fts_index().await.unwrap();
        assert!(all_current(&scalar_coverage(&s).await));
        assert_eq!(titles(&s).await, second);
    }

    /// Hex text that does not compress away. One endless word, so the
    /// tokenizer drops it and the full-text index stays small.
    fn noise(seed: u64, chars: usize) -> String {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut out = String::with_capacity(chars + 16);
        while out.len() < chars {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            out.push_str(&format!("{state:016x}"));
        }
        out
    }

    /// Writing one document again costs about one document, also in a large
    /// fragment that the `id` index covers, and keeps its atlas coordinates.
    /// Joining through that index would write all 200 rows.
    #[tokio::test]
    async fn a_one_row_upsert_does_not_rewrite_its_fragment() {
        const ROW_BYTES: usize = 32 * 1024;
        let doc = |i: u64, title: &str| {
            let mut d = fixture_doc(&format!("d{i:03}"), title, "body");
            d.code = noise(i + 1, ROW_BYTES);
            d
        };
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        for start in [0, 100] {
            let docs: Vec<Doc> = (start..start + 100).map(|i| doc(i, "first")).collect();
            s.upsert_docs(&docs).await.unwrap();
        }
        s.update_atlas(&[("d007".into(), 0.25, 0.75, 3)])
            .await
            .unwrap();
        s.compact_all().await.unwrap();
        s.update_fts_index().await.unwrap();
        assert_eq!(fragment_ids(&s.table).await.len(), 1);
        assert!(all_current(&scalar_coverage(&s).await));

        let data = tmp.path().join(format!("{TABLE_NAME}.lance")).join("data");
        let before = dir_size_bytes(&data);
        assert!(before > 100 * ROW_BYTES as u64 / 2, "the rows are on disk");
        s.upsert_docs(&[doc(7, "second")]).await.unwrap();
        let added = dir_size_bytes(&data) - before;
        assert!(
            added < 8 * ROW_BYTES as u64,
            "one row of {ROW_BYTES} bytes cost {added} bytes"
        );

        assert_eq!(s.count_rows().await.unwrap(), 200);
        let d = &s.get_by_ids(&["d007".to_string()]).await.unwrap()[0];
        assert_eq!(d.title, "second");
        assert_eq!(
            (d.atlas_x, d.atlas_y, d.atlas_cluster),
            (Some(0.25), Some(0.75), Some(3))
        );

        // A row that was not there before has no coordinates yet.
        s.upsert_docs(&[doc(200, "new")]).await.unwrap();
        let d = &s.get_by_ids(&["d200".to_string()]).await.unwrap()[0];
        assert_eq!(d.title, "new");
        assert_eq!((d.atlas_x, d.atlas_y, d.atlas_cluster), (None, None, None));
    }

    /// A table made by an older lance loses that lance's clean-up setting on the
    /// first open, and nothing else: with it, each twentieth write would read
    /// every manifest on disk.
    #[tokio::test]
    async fn an_old_table_loses_lances_own_clean_up_once() {
        async fn make_old(table: &LanceTable) {
            let wrapper = table.dataset().unwrap();
            let mut dataset = (*wrapper.get().await.unwrap()).clone();
            dataset
                .update_config([
                    ("lance.auto_cleanup.interval", "20"),
                    ("lance.auto_cleanup.older_than", "14days"),
                    ("other", "kept"),
                ])
                .await
                .unwrap();
            wrapper.update(dataset);
        }
        async fn settings(table: &LanceTable) -> (bool, bool) {
            let dataset = table.dataset().unwrap().get().await.unwrap();
            let config = dataset.config();
            let cleans = config.keys().any(|k| k.starts_with("lance.auto_cleanup"));
            (cleans, config.contains_key("other"))
        }
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        assert_eq!(settings(&s.table).await, (false, false), "a new table");
        s.upsert_docs(&[fixture_doc("a", "one", "x")])
            .await
            .unwrap();
        make_old(&s.table).await;
        make_old(&s.chunk_table).await;
        assert_eq!(settings(&s.table).await, (true, true));
        drop(s);

        let s = Storage::open(tmp.path(), None).await.unwrap();
        assert_eq!(settings(&s.table).await, (false, true));
        assert_eq!(settings(&s.chunk_table).await, (false, true));
        assert_eq!(s.count_rows().await.unwrap(), 1);
        let version = s.table.version().await.unwrap();
        drop(s);

        let s = Storage::open(tmp.path(), None).await.unwrap();
        assert_eq!(s.table.version().await.unwrap(), version, "once");
    }

    /// A corpus where the same document is edited again and again never has
    /// enough fragments for a compaction. Its old versions go all the same, at
    /// the limit and not before, and take their data files with them.
    #[tokio::test]
    async fn old_versions_go_without_a_compaction() {
        let tmp = tempfile::tempdir().unwrap();
        let data_files = |table: &str| {
            let data = tmp.path().join(format!("{table}.lance/data"));
            std::fs::read_dir(data).unwrap().count()
        };
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[fixture_doc("a", "kept", "x")])
            .await
            .unwrap();
        for i in 0..5 {
            s.upsert_docs(&[fixture_doc("b", &format!("edit {i}"), "x")])
                .await
                .unwrap();
            s.upsert_chunks("b", &[chunk("b", 0, unit_vec(384, i))])
                .await
                .unwrap();
        }
        let fragments = fragment_ids(&s.table).await;
        assert_eq!(fragments.len(), 2, "each edit replaced its fragment");
        let versions = s.dataset_stats().await.unwrap().versions;
        assert_eq!(data_files(TABLE_NAME), 6);
        assert_eq!(data_files(CHUNK_TABLE_NAME), 5);

        let day = Storage::PRUNE_RETENTION_MINUTES;
        let stats = s.prune_old_versions(day).await.unwrap();
        assert_eq!(stats.old_versions_removed, 0);
        assert_eq!(s.dataset_stats().await.unwrap().versions, versions);

        let stats = s.prune_old_versions(0).await.unwrap();
        assert_eq!(stats.old_versions_removed, versions - 1);
        assert!(stats.bytes_pruned > 0);
        assert_eq!(s.dataset_stats().await.unwrap().versions, 1);
        assert_eq!(data_files(TABLE_NAME), 2);
        assert_eq!(data_files(CHUNK_TABLE_NAME), 1);
        assert_eq!(fragment_ids(&s.table).await, fragments, "no row moved");
        drop(s);

        let s = Storage::open(tmp.path(), None).await.unwrap();
        assert_eq!(s.count_rows().await.unwrap(), 2);
        let b = s.get_by_id("b").await.unwrap().unwrap();
        assert_eq!(b.title, "edit 4");
        assert_eq!(s.list_chunks_for_doc("b").await.unwrap().len(), 1);
    }

    /// A table from a build that did not index `id` gets that index once, on
    /// the first open, and its full-text indexes are left as they are.
    #[tokio::test]
    async fn an_old_table_gets_the_id_index_once() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[fixture_doc("a", "one", "x"), fixture_doc("b", "two", "x")])
            .await
            .unwrap();
        s.update_fts_index().await.unwrap();
        s.table.drop_index("id_idx").await.unwrap();
        drop(s);

        let s = Storage::open(tmp.path(), None).await.unwrap();
        assert_eq!(scalar_coverage(&s).await[0], IndexCoverage::Missing);
        assert!(s.index_update_wait().is_some());
        s.update_search_indexes().await.unwrap();
        assert!(all_current(&scalar_coverage(&s).await));
        assert_eq!(s.fts_rebuild_count(), 0);
        assert_eq!(s.index_update_wait(), None);
        drop(s);

        let s = Storage::open(tmp.path(), None).await.unwrap();
        assert_eq!(s.index_update_wait(), None, "built once");
    }

    /// Healing a file time takes the row's fragment out of the `id` index, and
    /// the next update puts it back without touching the full-text indexes.
    #[tokio::test]
    async fn a_healed_mtime_ends_with_the_id_index_current() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[fixture_doc("a", "one", "x")])
            .await
            .unwrap();
        s.upsert_docs(&[fixture_doc("b", "two", "x")])
            .await
            .unwrap();
        s.update_search_indexes().await.unwrap();
        assert_eq!(s.index_update_wait(), None);

        s.touch_mtimes(&[("a".into(), 77)]).await.unwrap();
        assert!(s.index_update_wait().is_some(), "an update is asked for");
        assert!(all_current(&fts_coverage(&s).await));
        for pending in [true, false] {
            for (id, title) in [("a", "one"), ("b", "two")] {
                let d = s.get_by_id(id).await.unwrap().unwrap();
                assert_eq!(d.title, title, "pending: {pending}");
            }
            s.update_search_indexes().await.unwrap();
        }
        assert!(all_current(&scalar_coverage(&s).await));
        assert_eq!(s.fts_rebuild_count(), 1, "only the first build");
        assert_eq!(s.index_update_wait(), None);
    }

    /// The versions are counted without opening them: a start over thousands of
    /// old ones must not read them all. One that cannot be read shows it.
    #[tokio::test]
    async fn dataset_stats_counts_versions_without_reading_them() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        for i in 0..5 {
            s.upsert_docs(&[fixture_doc(&format!("n{i}"), "more", "body")])
                .await
                .unwrap();
        }
        let listed = s.table.list_versions().await.unwrap().len() as u64;
        assert_eq!(s.dataset_stats().await.unwrap().versions, listed);

        let dir = tmp.path().join(format!("{TABLE_NAME}.lance/_versions"));
        let oldest = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "manifest"))
            .min_by_key(|path| path.metadata().unwrap().modified().unwrap())
            .unwrap();
        std::fs::write(oldest, b"unreadable").unwrap();
        assert!(s.table.list_versions().await.is_err(), "it is read there");
        assert_eq!(s.dataset_stats().await.unwrap().versions, listed);

        let s = Storage::open(tmp.path(), None).await.unwrap();
        assert_eq!(s.dataset_stats().await.unwrap().versions, listed);
        s.upsert_docs(&[fixture_doc("later", "one", "body")])
            .await
            .unwrap();
        assert_eq!(s.dataset_stats().await.unwrap().versions, listed + 1);
    }

    /// Train a vector index whatever the row count, as older builds did.
    async fn train_vector_index(table: &LanceTable) {
        table
            .create_index(
                &["embedding"],
                Index::IvfPq(IvfPqIndexBuilder::default().num_partitions(4)),
            )
            .execute()
            .await
            .unwrap();
    }

    fn index_dirs(root: &Path, table: &str) -> usize {
        std::fs::read_dir(root.join(format!("{table}.lance/_indices")))
            .map(|dirs| dirs.count())
            .unwrap_or(0)
    }

    /// The passage table has no index but the vector one. Once a small table
    /// has lost it, its directory goes too.
    #[tokio::test]
    async fn orphan_index_gc_cleans_a_table_that_lost_its_only_index() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let passages: Vec<ChunkDoc> = (0..300)
            .map(|i| chunk("d", i, toy_embed(&i.to_string())))
            .collect();
        s.upsert_chunks("d", &passages).await.unwrap();
        train_vector_index(&s.chunk_table).await;
        assert_eq!(index_dirs(tmp.path(), CHUNK_TABLE_NAME), 1);

        s.compact_all().await.unwrap();
        assert!(s.chunk_table.list_indices().await.unwrap().is_empty());
        s.gc_orphan_index_dirs_with_grace(0).await;
        assert_eq!(index_dirs(tmp.path(), CHUNK_TABLE_NAME), 0);
    }

    /// An index that this lance cannot read is not in the list it returns.
    /// When it is the only one, its directory is still in use.
    #[tokio::test]
    async fn orphan_index_gc_keeps_the_dir_of_an_index_it_cannot_read() {
        use lance::index::{DatasetIndexExt, IndexSegment};
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let passages: Vec<ChunkDoc> = (0..300)
            .map(|i| chunk("d", i, toy_embed(&i.to_string())))
            .collect();
        s.upsert_chunks("d", &passages).await.unwrap();
        train_vector_index(&s.chunk_table).await;

        let wrapper = s.chunk_table.dataset().unwrap();
        let mut dataset = (*wrapper.get().await.unwrap()).clone();
        let ours = dataset.load_indices().await.unwrap()[0].clone();
        let newer = IndexSegment::new(
            ours.uuid,
            ours.fragment_bitmap.clone().unwrap(),
            ours.fields.clone(),
            ours.index_details.clone().unwrap(),
            i32::MAX,
            ours.dataset_version,
            Vec::<i32>::new(),
        );
        dataset
            .commit_existing_index_segments(&ours.name, "embedding", vec![newer])
            .await
            .unwrap();
        wrapper.update(dataset);
        drop(s);

        // A new session, so the list is read from the manifest.
        let s = Storage::open(tmp.path(), None).await.unwrap();
        let listed = s.chunk_table.list_indices().await.unwrap();
        assert!(listed.is_empty(), "not listed: {listed:?}");
        s.gc_orphan_index_dirs_with_grace(0).await;
        assert_eq!(index_dirs(tmp.path(), CHUNK_TABLE_NAME), 1);
    }

    /// Fix 3 — the orphan `_indices` GC removes an unreferenced uuid dir
    /// (past the grace window), keeps manifest-referenced dirs, keeps dirs
    /// inside the grace window, and never touches non-uuid-shaped entries.
    #[tokio::test]
    async fn orphan_index_gc_removes_unreferenced_and_keeps_live_and_recent() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Storage::open(tmp.path(), None).await.unwrap();
        s.upsert_docs(&[fixture_doc("a", "Hello", "world")])
            .await
            .unwrap();
        s.update_fts_index().await.unwrap();
        // The build superseded the empty entries made at open.
        s.gc_orphan_index_dirs_with_grace(0).await;

        let indices_dir = tmp
            .path()
            .join(format!("{TABLE_NAME}.lance"))
            .join("_indices");
        let live_dirs: Vec<PathBuf> = std::fs::read_dir(&indices_dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        assert!(
            !live_dirs.is_empty(),
            "the FTS build should have produced live index dirs"
        );

        // An orphan: uuid-shaped, referenced by no manifest entry, with a
        // payload so reclaimed bytes are observable.
        let orphan = indices_dir.join("00000000-0000-0000-0000-000000000000");
        std::fs::create_dir_all(orphan.join("nested")).unwrap();
        std::fs::write(orphan.join("nested/part.bin"), vec![0u8; 4096]).unwrap();
        // Decoys the GC must never touch: a non-uuid dir and a non-uuid file.
        let decoy_dir = indices_dir.join("not-a-uuid");
        std::fs::create_dir_all(&decoy_dir).unwrap();
        let decoy_file = indices_dir.join("11111111-1111-1111-1111-111111111111.tmp");
        std::fs::write(&decoy_file, b"x").unwrap();

        // Production grace window: everything here is seconds old → nothing
        // is deletable, orphan included.
        let stats = s.gc_orphan_index_dirs().await;
        assert_eq!(
            stats,
            OrphanGcStats::default(),
            "dirs inside the grace window are never deleted"
        );
        assert!(orphan.exists());

        // Zero grace (the `compact_all_with_retention(0, ..)` precedent):
        // the orphan is reclaimed; live dirs + decoys survive.
        let stats = s.gc_orphan_index_dirs_with_grace(0).await;
        assert_eq!(stats.dirs_removed, 1, "exactly the orphan is removed");
        assert_eq!(stats.bytes_removed, 4096);
        assert!(!orphan.exists());
        assert!(decoy_dir.exists(), "non-uuid dir is never touched");
        assert!(decoy_file.exists(), "non-uuid file is never touched");
        for d in &live_dirs {
            assert!(d.exists(), "live index dir preserved: {}", d.display());
        }
    }

    /// Fix 3 — the uuid-shape gate itself: anything that isn't `8-4-4-4-12`
    /// hex is never a GC candidate.
    #[test]
    fn is_uuid_dir_name_accepts_only_canonical_uuid_shape() {
        assert!(is_uuid_dir_name("00000000-0000-0000-0000-000000000000"));
        assert!(is_uuid_dir_name("01234567-89ab-cdef-0123-456789abcdef"));
        assert!(is_uuid_dir_name("FFFFFFFF-FFFF-FFFF-FFFF-FFFFFFFFFFFF"));
        for bad in [
            "",
            "not-a-uuid",
            "00000000-0000-0000-0000-00000000000",   // 35 chars
            "00000000-0000-0000-0000-0000000000000", // 37 chars
            "00000000_0000-0000-0000-000000000000",  // wrong separator
            "00000000-0000-0000-0000-00000000000g",  // non-hex
            "00000000-0000-0000-0000-000000000000.tmp", // suffix
            " 00000000-0000-0000-0000-000000000000", // leading space
        ] {
            assert!(!is_uuid_dir_name(bad), "must reject: {bad:?}");
        }
    }
}
