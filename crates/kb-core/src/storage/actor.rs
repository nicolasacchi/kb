//! Single-writer-per-kb storage actor. mpsc-driven (NOT mutex) — fairer
//! under v0.1+ SPA load (the Plan agent's call) and avoids refactoring
//! later. The actor owns one lance `Storage` + one sqlite `Db`; all
//! operations cross a channel and the loop takes exactly one at
//! a time (single-writer-per-kb holds). SC4 splits the inbound flow into
//! TWO lanes — a read lane (searches/gets/lists/counts) and a write lane
//! (everything that mutates or is unsure) — and the loop drains the read
//! lane with priority (bounded so a read stream can't starve ingest), so a
//! foreground search never head-of-line-blocks behind a bulk-ingest write
//! backlog on the same actor. See `is_read_lane` + `next_from_lanes`.
//!
//! A message that only reads lance (`is_lance_read`) is handed to a task of its
//! own, so a slow scan does not hold up a sqlite lookup or another scan
//! (`start_read`). Such reads run beside each other, never beside a lance write:
//! every lance mutation waits for the ones already started (`drain_reads`).
//!
//! Storing documents runs on a task too (`store_docs`). It can take seconds on
//! a busy disk, and until it ends the loop answers the reads that need sqlite
//! alone (`is_sqlite_read`). Lance reads and every other write still wait.
//!
//! The other exceptions are the maintenance passes, which take seconds:
//! compaction (`compact_off_loop`), the search index update
//! (`update_indexes_off_loop`) and the removal of old versions
//! (`prune_off_loop`). Each runs on a spawned task while the loop
//! keeps servicing everything that doesn't mutate lance (`serve_while`), so
//! maintenance never head-of-line-blocks search.
//!
//! `run` awaits the pass it started and parks every lance mutation, a second
//! compaction included, until that pass returns (`defers_during_maintenance`).
//! So two passes, or a pass and a write, never overlap inside one actor.
//! There is no cross-process lock.
//!
//! No request builds an index. Writes mark the indexes behind; once they
//! settle the loop starts ONE update for the whole burst (`IndexSchedule`),
//! and until it lands lance scans the rows the index lacks, so a search is
//! correct at every point and only slower while the update is pending.

use crate::cascade::CascadeMode;
use crate::ids::{ArtifactId, ErrorId, RunId, SourceSlug};
use crate::lists::{ImportMode, NewListEntry, Patch, PositionSpec, ResolutionUpdate};
use crate::metrics::{PipelineMetrics, StorageKind};
use crate::queue_wait::QueueWait;
use crate::reading::{ReadMark, ReadingPlace, ReadingTurn};
use crate::sessions::links::{LinkRow, OriginFacts};
use crate::sessions::shared::Twice;
use crate::sessions::starts::StartRow;
use crate::sessions::CorpusProjects;
use crate::storage::lance::{
    CompactStats, DatasetStats, DocSummary, EmbeddingPair, RecallFilter, RecallQuery, RecallRow,
    RowFilter, RowKinds, Storage, WordAsk, WordRow,
};
use crate::storage::schema::{ChunkDoc, Doc};
use crate::storage::sqlite::{
    AtlasFramePoint, AtlasFrameRow, AtlasLabelRow, CascadeDbOutcome, CodeRefDoc, CodeRefHeaderRow,
    CodeRefRow, CommitMapRow, CorkboardRow, DayKindCount, Db, DocName, EdgeRow, ErrorRow,
    ExclusionRow, FolderStats, FollowUpRow, FollowUpsTaken, FunnelCounts, HistoryRow, ListEntryRow,
    ListRow, MemoryCommitRow, MemoryRecallCount, MemoryRecallRow, MemoryRecallWeeklyRow,
    MemoryRecalledByRow, MemoryVerdictKind, MemoryVerdictRow, MoveRow, NewAtlasFrame, OpenResult,
    ProjectStatsRow, ReadingResume, RecallCoverageRow, ResearchRollupRow, RunRow, SectionDwell,
    SegmentPart, ServedRecallRow, SessionCommitMatch, SessionCommitRow, SessionDecisionRow,
    SessionFileKey, SessionFileRow, SessionIdPrefixRow, SessionResearchRow, SessionRow,
    SessionScope, SessionUsageRow, ShareRow, SloSnapshotRow, SnapshotMeta, SourceRow,
    StoredFileLink, SweepOutcome,
};
use crate::{Error, Result};
use futures::FutureExt;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot, Semaphore};
use tokio::task::JoinSet;

/// Channel capacity. Topic 02's perf reality (slow embeds in v0.1+) means
/// the indexer can stall behind embed work; bound the queue so backpressure
/// surfaces as `try_send` errors rather than unbounded growth.
pub const CHANNEL_CAPACITY: usize = 1024;

/// Max lance mutations parked while an off-loop compaction is in flight.
/// Once hit, the drain loop stops pulling from the channel until the
/// optimize finishes, so a bulk-index storm during a compaction window
/// still backpressures through the bounded channel (the indexer's
/// `blocking_send` contract) instead of buffering unboundedly in memory.
const COMPACT_DEFER_CAP: usize = 512;

/// How long writes must pause before the search indexes are updated, so a
/// burst of commits causes one update.
const INDEX_SETTLE: Duration = Duration::from_secs(2);

/// Writes that never pause still get an update after this many settle
/// delays, so the part a query has to scan stays bounded.
const INDEX_SETTLE_MAX: u32 = 15;

/// Pause before repeating an index update that failed.
const INDEX_RETRY: Duration = Duration::from_secs(60);

/// Time between two removals of old versions ([`PruneSchedule`]). Each one
/// reads every manifest of the last day, so it does not follow every write; a
/// version may stay this much longer than the retention window.
const PRUNE_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// Index updates, and removals of old versions, that may run at once across
/// every corpus in the process.
/// Training tokenizes on many threads; without this a restart over many
/// corpora whose indexes are behind would run all of them together.
static INDEX_UPDATE_PERMITS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

/// SC4 — write-starvation bound for the read-priority lanes. The actor drains
/// the read lane ahead of the write lane so a foreground search never queues
/// behind a bulk-ingest backlog; after this many consecutive reads are served
/// with nothing else changing, the loop forces one write so a relentless read
/// stream can never starve ingest forever. Tuned to favour reads heavily
/// (reads are fast + latency-sensitive; writes tolerate a small delay) while
/// keeping the guaranteed write cadence tight (≥1 write per N reads).
const READ_STARVATION_BOUND: u32 = 16;

/// Lance reads of one corpus that run at the same time. Each may hold a decoded
/// result of its own, so this also bounds memory.
const READ_PERMITS: usize = 2;

/// Lance reads started and not finished, waiting for a permit included. At this
/// many the loop waits for one before it takes the next, so a write never waits
/// for more of them than the starvation bound promises.
const MAX_OPEN_READS: usize = READ_STARVATION_BOUND as usize;

/// One reconcile-projection row: `(id, path, mtime_unix)`. Narrow scan for
/// the reconcile safety net — `path`/`mtime` drive the delete + dedup passes,
/// `id` feeds the R2 orphan sweep — instead of the full `list_docs` slim scan.
pub type ReconcileRow = (String, String, Option<i64>);

/// F3a — one document to rekey, with its `moves` intent row.
#[derive(Debug, Clone)]
pub struct DocMove {
    pub moves_row_id: i64,
    pub old_id: String,
    pub new_id: String,
    pub old_rel: String,
    pub new_rel: String,
    /// Canonical absolute path stored on the lance row.
    pub new_path: String,
}

/// One dedup-cache warm-up row: `(id, content_hash, stored mtime_unix)`.
/// The indexer's startup cache pre-population pulls this once; the stored
/// mtime (nullable — rows may predate the column) is what lets the dedup
/// pre-gate's mtime heal fire only when disk != stored (v0.24 SC1).
pub type ContentHashRow = (String, String, Option<i64>);

/// The model that made one document's stored vector: `(artifact id, model)`,
/// `None` when the row has no vector or nobody can name the model.
pub type EmbeddingModelRow = (String, Option<String>);

/// v0.33 X2 — one `doc_first_seen` bring-up seed row:
/// `(id, created_unix, mtime_unix, indexed_at_unix)`.
pub type FirstSeenSeedRow = (String, Option<i64>, Option<i64>, Option<i64>);

/// Operations that mutate per-kb storage. Each variant carries a
/// `oneshot::Sender` so the caller awaits the result.
pub enum StorageMsg {
    UpsertSource {
        slug: SourceSlug,
        path: PathBuf,
        added_at_unix: i64,
        reply: oneshot::Sender<Result<()>>,
    },
    SetSourcePaused {
        slug: SourceSlug,
        paused: bool,
        reply: oneshot::Sender<Result<()>>,
    },
    ListSources {
        reply: oneshot::Sender<Result<Vec<SourceRow>>>,
    },
    /// X2 — record a per-file exclusion (source-relative path, pre-normalised
    /// by the caller). Replies `false` when the path was already excluded.
    AddExclusion {
        path: String,
        excluded_at_unix: i64,
        note: Option<String>,
        reply: oneshot::Sender<Result<bool>>,
    },
    /// X2 — drop a per-file exclusion. Replies `false` when it wasn't there.
    RemoveExclusion {
        path: String,
        reply: oneshot::Sender<Result<bool>>,
    },
    /// X2 — every excluded path, newest first.
    ListExclusions {
        reply: oneshot::Sender<Result<Vec<ExclusionRow>>>,
    },
    BeginRun {
        source_slug: SourceSlug,
        started_at_unix: i64,
        reply: oneshot::Sender<Result<RunId>>,
    },
    FinishRun {
        run_id: RunId,
        ok_count: u32,
        err_count: u32,
        finished_at_unix: i64,
        reply: oneshot::Sender<Result<()>>,
    },
    /// Close the run of a document whose follow-up work is done, and with it
    /// the note that the work is owed.
    FinishIndexedRun {
        run_id: RunId,
        artifact_id: String,
        finished_at_unix: i64,
        reply: oneshot::Sender<Result<()>>,
    },
    /// Note the follow-up work a batch is about to owe. Awaited before anything
    /// of the batch is stored.
    FollowUpsOpen {
        rows: Vec<FollowUpRow>,
        reply: oneshot::Sender<Result<Vec<String>>>,
    },
    FollowUpRetry {
        artifact_id: String,
        reply: oneshot::Sender<Result<u32>>,
    },
    FollowUpDefer {
        artifact_id: String,
        reply: oneshot::Sender<Result<()>>,
    },
    FollowUpForget {
        artifact_id: String,
        reply: oneshot::Sender<Result<()>>,
    },
    FollowUpsTake {
        reply: oneshot::Sender<Result<FollowUpsTaken>>,
    },
    FollowUpsWaiting {
        reply: oneshot::Sender<Result<Vec<FollowUpRow>>>,
    },
    FollowUpsAddUnfinished {
        stored: Vec<FollowUpRow>,
        reply: oneshot::Sender<Result<usize>>,
    },
    LastRunForSource {
        slug: SourceSlug,
        reply: oneshot::Sender<Result<Option<RunRow>>>,
    },
    RecordError {
        kind: String,
        source_slug: SourceSlug,
        path: PathBuf,
        message: String,
        content_hash: Option<String>,
        created_at_unix: i64,
        reply: oneshot::Sender<Result<ErrorId>>,
    },
    ClearErrorsForPathHash {
        path: PathBuf,
        new_content_hash: String,
        reply: oneshot::Sender<Result<usize>>,
    },
    ClearErrorsForPath {
        path: PathBuf,
        reply: oneshot::Sender<Result<usize>>,
    },
    DismissError {
        id: ErrorId,
        reply: oneshot::Sender<Result<()>>,
    },
    ListOpenErrors {
        reply: oneshot::Sender<Result<Vec<ErrorRow>>>,
    },
    RetryCountForPathHash {
        path: PathBuf,
        content_hash: String,
        reply: oneshot::Sender<Result<u32>>,
    },
    UpsertDoc {
        doc: Box<Doc>,
        reply: oneshot::Sender<Result<()>>,
    },
    /// GC-B7 — batched sibling of `UpsertDoc`: one Lance `merge_insert` /
    /// manifest commit for the WHOLE slice instead of one per doc. Wired by
    /// the indexer's drain-batching path (`indexer::flush_prepared_batch`)
    /// so a live-watcher burst or a cold bulk import doesn't shred the
    /// dataset into one fragment per file.
    UpsertDocs {
        docs: Vec<Doc>,
        /// Who made the vectors in `docs`, where that changed.
        models: Vec<EmbeddingModelRow>,
        reply: oneshot::Sender<Result<()>>,
    },
    DeleteDoc {
        id: ArtifactId,
        reply: oneshot::Sender<Result<()>>,
    },
    DeleteByPath {
        path: PathBuf,
        reply: oneshot::Sender<Result<()>>,
    },
    /// R2 — the storage side of the per-artifact delete cascade: lance
    /// doc+chunks (FIRST, mirroring `DropKbData`) then the sqlite dependent
    /// tables in ONE transaction, then one `bump_generation`. The filesystem
    /// side (`.review` sidecar + attachments) is NOT here — it can't reach the
    /// actor's stores and lives in `cascade::delete_artifact`.
    CascadeDeleteDoc {
        id: ArtifactId,
        path: PathBuf,
        mode: CascadeMode,
        reply: oneshot::Sender<Result<CascadeDbOutcome>>,
    },
    /// F3a — write a moves INTENT row (`completed_at` NULL) before the FS
    /// rename. Returns the row id for the subsequent [`StorageMsg::RelocateDocs`].
    MovesInsertIntent {
        old_id: String,
        new_id: String,
        old_rel: String,
        new_rel: String,
        moved_at: i64,
        reply: oneshot::Sender<Result<i64>>,
    },
    /// F3a — actor-atomic lance id rekey, sqlite rekey, moves.completed_at,
    /// and one generation bump, for one move or a batch. The FS rename and
    /// review/attachments rekey run outside the actor (under `review_lock`)
    /// before this message is sent. The reply has one entry per move: the
    /// DISTINCT list_ids whose entries were rekeyed.
    RelocateDocs {
        moves: Vec<DocMove>,
        completed_at: i64,
        reply: oneshot::Sender<Result<Vec<Result<Vec<String>>>>>,
    },
    /// F3a — chain-aware redirect lookup (old_id or old_rel → newest new).
    MovesLookup {
        key: String,
        reply: oneshot::Sender<Result<Option<(String, String)>>>,
    },
    /// The documents these ids named in a span of time
    /// (`Db::moves_named_between`).
    MovesNamedBetween {
        ids: Vec<String>,
        from: i64,
        until: i64,
        reply: oneshot::Sender<Result<Vec<(String, String)>>>,
    },
    /// Every id a document has had (`Db::moves_names_of`).
    MovesNamesOf {
        id: String,
        reply: oneshot::Sender<Result<Vec<DocName>>>,
    },
    /// F3a — durable delete-suppression check for the watcher race guard.
    MovesSuppressesDelete {
        old_rel: String,
        now_unix: i64,
        grace_secs: i64,
        reply: oneshot::Sender<Result<bool>>,
    },
    /// F3a — incomplete intent rows for startup replay.
    MovesListIncomplete {
        reply: oneshot::Sender<Result<Vec<MoveRow>>>,
    },
    /// F3a — abandon (or force-complete) an intent row without a full rekey.
    MovesMarkCompleted {
        row_id: i64,
        completed_at: i64,
        reply: oneshot::Sender<Result<()>>,
    },
    /// R2 — the reconcile orphan backstop: prune sqlite dependents whose
    /// artifact id isn't in `keep_ids` (every live lance id ∪ the exempt set).
    SweepOrphans {
        keep_ids: std::collections::HashSet<String>,
        reply: oneshot::Sender<Result<SweepOutcome>>,
    },
    /// Request-path check that a full-text query can answer. Builds nothing
    /// (see `Storage::ensure_fts_index`).
    EnsureFtsIndex {
        reply: oneshot::Sender<Result<()>>,
    },
    CountRows {
        reply: oneshot::Sender<Result<u64>>,
    },
    /// [`Storage::row_kinds`] plus the index generation it was read at.
    RowKinds {
        reply: oneshot::Sender<Result<(u64, RowKinds)>>,
    },
    /// GC-B2 — rows dropped because their batch could not be decoded, since
    /// this kb's `Storage` was opened. Observability for otherwise-silent
    /// result-set shrinkage; surfaced in `/api/stats`.
    DecodeSkipCount {
        reply: oneshot::Sender<Result<u64>>,
    },
    Bm25Query {
        q: String,
        limit: u32,
        /// GC-D1 — see `Storage::bm25_query`'s `typo_tolerance` param.
        typo_tolerance: bool,
        rows: RowFilter,
        reply: oneshot::Sender<Result<Vec<DocSummary>>>,
    },
    /// GSEARCH — candidates for a search on a trust boundary, with the text
    /// they matched on. See `Storage::boundary_candidates`.
    BoundaryCandidates {
        q: String,
        limit: u32,
        reply: oneshot::Sender<Result<Vec<crate::boundary_search::BoundaryCandidate>>>,
    },
    /// The rows with a word, or with one near it. See `Storage::rows_with_word`.
    RowsWithWord {
        ask: WordAsk,
        reply: oneshot::Sender<Result<Vec<WordRow>>>,
    },
    /// v0.1: vector-only semantic query. `query_vec` must match the kb's
    /// embedding model dimension (384 for bge-small).
    VectorQuery {
        query_vec: Vec<f32>,
        limit: u32,
        rows: RowFilter,
        reply: oneshot::Sender<Result<Vec<DocSummary>>>,
    },
    /// v0.1: hybrid BM25 + vector via lance RRF (k=60).
    HybridQuery {
        q: String,
        query_vec: Vec<f32>,
        limit: u32,
        rows: RowFilter,
        reply: oneshot::Sender<Result<Vec<DocSummary>>>,
    },
    /// A ranked query over the rows of a list. See `Storage::ranked_among`.
    RankedAmong {
        q: String,
        query_vec: Option<Vec<f32>>,
        limit: u32,
        rows: RowFilter,
        ids: Vec<String>,
        reply: oneshot::Sender<Result<Vec<DocSummary>>>,
    },
    /// The candidates of a memory recall. See `Storage::recall_rows`.
    RecallRows {
        query: RecallQuery,
        limit: u32,
        filter: RecallFilter,
        reply: oneshot::Sender<Result<Vec<RecallRow>>>,
    },
    /// Request-path check that a vector query can answer. Always `Ok`: lance
    /// compares unindexed rows exactly, so no index has to exist.
    EnsureVectorIndex {
        reply: oneshot::Sender<Result<()>>,
    },
    /// SQ5: replace a doc's passage chunks (search-only sidecar; does NOT
    /// bump the gallery generation).
    UpsertChunks {
        doc_id: String,
        chunks: Vec<ChunkDoc>,
        reply: oneshot::Sender<Result<()>>,
    },
    /// F3a — read-class listing of passage chunks for one doc (relocate
    /// tests + future admin). Does not mutate.
    ListChunksForDoc {
        doc_id: String,
        reply: oneshot::Sender<Result<Vec<ChunkDoc>>>,
    },
    /// SQ5: vector search over passage chunks, max-pooled per doc.
    ChunkVectorQuery {
        query_vec: Vec<f32>,
        over_fetch: u32,
        limit: u32,
        reply: oneshot::Sender<Result<Vec<DocSummary>>>,
    },
    /// SQ5: [`Self::EnsureVectorIndex`] for the chunk table.
    EnsureChunkVectorIndex {
        reply: oneshot::Sender<Result<()>>,
    },
    /// Run `Storage::compact_all`: join data fragments and prune old
    /// versions. The indexes move along with the rows; what they lack is
    /// left to the next index update. The actor runs the (multi-second)
    /// pass on a spawned task and keeps servicing non-lance-mutating messages
    /// meanwhile; lance mutations arriving during the window are parked
    /// and replayed FIFO after it completes, so single-writer-per-kb is
    /// preserved without freezing search behind maintenance.
    CompactAll {
        reply: oneshot::Sender<Result<CompactStats>>,
    },
    /// GC-B7 — same as `CompactAll` but lets the caller override the
    /// old-version retention window + `delete_unverified`, bypassing
    /// `compact_all`'s safe production default (`Storage::compact_all`'s
    /// `PRUNE_RETENTION_MINUTES`). Exists so tests (and an eventual ops
    /// "vacuum now" verb) can exercise the physical-reclaim mechanism
    /// deterministically instead of waiting out the real window. Routed
    /// through the same off-loop treatment as `CompactAll` — see
    /// `compact_off_loop`.
    CompactAllWithRetention {
        retention_minutes: i64,
        delete_unverified: bool,
        reply: oneshot::Sender<Result<CompactStats>>,
    },
    /// Cheap shape snapshot (rows / fragments / indices / versions) for
    /// the startup auto-compact heuristic. No data scan.
    DatasetStats {
        reply: oneshot::Sender<Result<DatasetStats>>,
    },
    /// v0.1: unfiltered scan returning up to `limit` doc summaries — the
    /// SPA gallery's "show me everything" view.
    ListDocs {
        limit: u32,
        rows: RowFilter,
        reply: oneshot::Sender<Result<Vec<DocSummary>>>,
    },
    /// v0.9 M3: every non-null `kb_supersedes` value across the table.
    /// Recall builds its supersede tombstone set from this so an old
    /// memory drops even when its superseder wasn't in the hit window.
    ListSupersedeTargets {
        reply: oneshot::Sender<Result<Vec<String>>>,
    },
    /// v0.16: every non-null (id, content_hash, mtime_unix) triple. The
    /// indexer pulls this once at startup to pre-populate its dedup cache
    /// so the watcher's initial-walk `watch.create` events skip the embed
    /// pipeline when bytes are unchanged; the stored mtime gates the
    /// pre-gate's heal to genuinely-touched files (v0.24 SC1).
    ListContentHashes {
        reply: oneshot::Sender<Result<Vec<ContentHashRow>>>,
    },
    /// v0.33 X2 — narrow seed projection for `doc_first_seen` bring-up:
    /// `(id, created_unix, mtime_unix, indexed_at_unix)`.
    ListFirstSeenSeedRows {
        reply: oneshot::Sender<Result<Vec<FirstSeenSeedRow>>>,
    },
    /// Reconcile projection: every row's `(path, mtime_unix)`. The periodic
    /// reconcile safety net pulls just these two columns (delete pass + dedup
    /// map) instead of the full `list_docs` slim projection, so a full-corpus
    /// reconcile tick occupies the single-writer actor for less time against
    /// live search/read traffic.
    ListReconcileRows {
        reply: oneshot::Sender<Result<Vec<ReconcileRow>>>,
    },
    /// v0.1: exact-id lookup. The artifact subdomain handler uses this
    /// to resolve a path-based artifact id to its row; /api/kb/{kb}/docs/{id}
    /// uses it instead of the BM25 + post-filter trick (which fails for
    /// hex IDs that don't tokenise as text).
    GetById {
        id: String,
        reply: oneshot::Sender<Result<Option<DocSummary>>>,
    },
    /// MI-W2.4a — `kb memory log <id>`'s FORWARD hop: what does `id` say
    /// it supersedes?
    LineageById {
        id: String,
        reply: oneshot::Sender<Result<Option<DocSummary>>>,
    },
    /// MI-W2.4a — `kb memory log <id>`'s REVERSE hop: which row(s) claim
    /// `kb_supersedes == target_id`?
    FindSupersededBy {
        target_id: String,
        reply: oneshot::Sender<Result<Vec<DocSummary>>>,
    },
    /// Batch exact-id lookup — resolve a slice of ids in one lance scan. The
    /// fleet inbox uses this to resolve every commented artifact's
    /// title/source-path without one actor round-trip per review file.
    GetByIds {
        ids: Vec<String>,
        reply: oneshot::Sender<Result<Vec<DocSummary>>>,
    },
    /// Q-track (board B1) — batch FULL-body lookup for the search route's
    /// match-context snippet extraction, bounded to the exact page of
    /// hits it's about to return (see `storage::lance::Storage::
    /// get_bodies_by_ids`, which projects `body` — distinct from
    /// `GetByIds`'s capped `body_text_excerpt`).
    GetBodiesByIds {
        ids: Vec<String>,
        reply: oneshot::Sender<Result<Vec<(String, String)>>>,
    },
    /// W2.3a — fetch one doc's embedding vector (see
    /// `storage::lance::Storage::embedding_by_id`). The true-neighbors
    /// route's seed-vector lookup.
    EmbeddingById {
        id: String,
        reply: oneshot::Sender<Result<Option<Vec<f32>>>>,
    },
    /// W2.3a — batch variant of `EmbeddingById` (see `storage::lance::
    /// Storage::embeddings_by_ids`). The true-neighbors route uses this to
    /// fetch its small (`limit`-bounded) neighbor set's vectors for an
    /// in-route cosine computation.
    EmbeddingsByIds {
        ids: Vec<String>,
        reply: oneshot::Sender<Result<Vec<EmbeddingPair>>>,
    },
    /// W2.11 — fetch one doc's stored generation prompt + its capped byte
    /// size (see `storage::lance::Storage::prompt_by_id`). The prompt-browse
    /// route's read; scrub-gating happens in `kb-server`, not here.
    PromptById {
        id: String,
        reply: oneshot::Sender<Result<Option<(String, u32)>>>,
    },
    /// Exact-path lookup over the lance `path` column. The artifact
    /// subdomain handler uses this for cross-artifact relative links:
    /// when a sub-path canonicalises to a file in the kb's source root,
    /// this answers "is that file itself an indexed artifact?".
    GetBySourcePath {
        path: String,
        reply: oneshot::Sender<Result<Option<DocSummary>>>,
    },
    /// Batch exact-path lookup — resolve a slice of stored paths in one
    /// `path IN (…)` scan. The edge-record enrichment hook uses this to
    /// resolve a link-heavy page's relative hrefs without one actor
    /// round-trip per href.
    GetBySourcePaths {
        paths: Vec<String>,
        reply: oneshot::Sender<Result<Vec<DocSummary>>>,
    },
    /// Every doc whose stored path ends with `/<suffix>` (see
    /// `storage::lance::Storage::list_docs_by_path_suffix`). The `/lookup`
    /// route's filename arm.
    ListDocsByPathSuffix {
        suffix: String,
        reply: oneshot::Sender<Result<Vec<DocSummary>>>,
    },
    /// Every doc whose stored path starts with `dir` (see
    /// `storage::lance::Storage::list_docs_by_path_prefix`).
    ListDocsByPathPrefix {
        dir: String,
        reply: oneshot::Sender<Result<Vec<DocSummary>>>,
    },
    /// `(id, path, title)` of every doc, in `ListDocs` order (see
    /// `storage::lance::Storage::list_link_names`).
    ListLinkNames {
        reply: oneshot::Sender<Result<Vec<(String, String, String)>>>,
    },
    /// v0.3: write a batch of (id, x, y, cluster) atlas tuples.
    UpdateAtlas {
        rows: Vec<(String, f32, f32, i16)>,
        reply: oneshot::Sender<Result<()>>,
    },
    /// W1.B: replace the whole `atlas_labels` table with a fresh c-TF-IDF
    /// label set (see `kb_core::atlas_labels`). Like `UpdateAtlas`, this
    /// never bumps the index generation (invariant #15) — it's a sqlite
    /// side table, not a lance row-set change.
    SetAtlasLabels {
        labels: Vec<AtlasLabelRow>,
        reply: oneshot::Sender<Result<()>>,
    },
    /// W1.B: read every stored atlas label, ordered `(cluster, rank)`.
    GetAtlasLabels {
        reply: oneshot::Sender<Result<Vec<AtlasLabelRow>>>,
    },
    /// W3 T-a: append one atlas time-lapse frame + its points (V0028), then
    /// prune to `DEFAULT_ATLAS_FRAMES_KEEP`. `Ok(None)` = the geometry was
    /// bit-identical to the newest frame, so nothing was written. WRITE-class
    /// and, like `SetAtlasLabels`, sqlite-only — it must NOT bump the index
    /// generation (invariant #15).
    AtlasSnapshotInsert {
        frame: Box<NewAtlasFrame>,
        points: Vec<AtlasFramePoint>,
        reply: oneshot::Sender<Result<Option<i64>>>,
    },
    /// W3 T-a: frame metadata, newest first, capped at `limit`.
    AtlasSnapshotsList {
        limit: u32,
        reply: oneshot::Sender<Result<Vec<AtlasFrameRow>>>,
    },
    /// W3 T-a: one frame's points, ordered by `artifact_id`.
    AtlasSnapshotPoints {
        snapshot_id: i64,
        reply: oneshot::Sender<Result<Vec<AtlasFramePoint>>>,
    },
    /// W3 T-a: drop all but the newest `keep` frames (explicit operator
    /// prune; the insert path already self-prunes). WRITE-class.
    AtlasSnapshotPrune {
        keep: u32,
        reply: oneshot::Sender<Result<usize>>,
    },
    /// Heal stale `(id, mtime_unix)` rows in one commit so the reconcile
    /// producer-side dedup stops re-emitting touched-but-unchanged files
    /// every pass.
    TouchMtimes {
        rows: Vec<(String, i64)>,
        reply: oneshot::Sender<Result<()>>,
    },
    /// OL FX1 — delete duplicate rows for one artifact id (keep the newest).
    /// WRITE-class: runs on the single writer, parked during a compaction.
    DedupeDocs {
        reply: oneshot::Sender<Result<u64>>,
    },
    /// v0.3: read all (id, embedding) pairs for atlas recompute.
    ListEmbeddings {
        reply: oneshot::Sender<Result<Vec<EmbeddingPair>>>,
    },
    /// v0.3: list all docs WITH atlas coords populated.
    ListDocsWithAtlas {
        limit: u32,
        reply: oneshot::Sender<Result<Vec<DocSummary>>>,
    },
    /// v0.3 F1: replace outbound edges from `from_id`.
    RecordEdges {
        from_id: String,
        to_kinds: Vec<(String, String)>,
        reply: oneshot::Sender<Result<()>>,
    },
    /// DCB W1.A — replace an artifact's code-ref extraction. `Ok(true)` = the
    /// set changed. NEVER bumps the index generation (see the handler).
    RecordCodeRefs {
        /// Boxed: 8 fields, and `StorageMsg`'s size is the per-message cost of
        /// every send on the channel.
        header: Box<CodeRefHeaderRow>,
        refs: Vec<CodeRefRow>,
        reply: oneshot::Sender<Result<bool>>,
    },
    /// DCB W1.A — one artifact's extraction (`None` = never scanned).
    CodeRefsOf {
        artifact_id: String,
        reply: oneshot::Sender<Result<Option<CodeRefDoc>>>,
    },
    /// Several artifacts' extractions in one message, keyed by artifact id. A
    /// doc that was never scanned is absent.
    CodeRefsOfMany {
        artifact_ids: Vec<String>,
        reply: oneshot::Sender<Result<HashMap<String, CodeRefDoc>>>,
    },
    /// DCB W1.A — keyset page over the corpus feed.
    CodeRefsFeed {
        after: Option<(i64, String)>,
        limit: u32,
        with_refs: bool,
        reply: oneshot::Sender<Result<Vec<CodeRefDoc>>>,
    },
    /// CT-B3 — every doc citing `path` (exact `path_hint` match). A
    /// complete resolution (no cursor), backing `?by_target=` on the feed
    /// route.
    CodeRefsByTarget {
        path: String,
        with_refs: bool,
        reply: oneshot::Sender<Result<Vec<CodeRefDoc>>>,
    },
    /// CT-F5 — `(total_hints, path_shaped_hints)` over `code_refs`.
    CodeRefShapeCounts {
        reply: oneshot::Sender<Result<(u64, u64)>>,
    },
    /// CT-F5 — distinct non-empty `kb_session` values with their doc counts
    /// (lance scan). Includes transcripts — see `kb_session_doc_counts`.
    KbSessionDocCounts {
        reply: oneshot::Sender<Result<std::collections::HashMap<String, u64>>>,
    },
    /// CT-F5 — which of these session ids have a `sessions` row here.
    SessionIdsPresent {
        session_ids: Vec<String>,
        reply: oneshot::Sender<Result<Vec<String>>>,
    },
    /// CT-F5 — newest `sessions.started_at`, or `None` on an empty table.
    SessionsNewestStartedAt {
        reply: oneshot::Sender<Result<Option<i64>>>,
    },
    /// CT-F5 — CT-A3 recall census sums over the newest capture per session.
    SessionsRecallCensusTotals {
        reply: oneshot::Sender<Result<(u64, u64, u64, u64)>>,
    },
    /// CT-F5 — write one capture's CT-A3 recall parse census (V0039).
    SessionsSetRecallCensus {
        artifact_id: String,
        marker_parsed: u32,
        fallback_parsed: u32,
        failed: u32,
        reply: oneshot::Sender<Result<usize>>,
    },
    /// v0.44 X3 (A4.f6) — fill NULL `sessions.project_key` from a path already
    /// on the row (`Db::sessions_backfill_project_key`). Routed through the
    /// actor so the daemon's single writer stays the only writer of
    /// `index.db`; a run that changed rows bumps the index generation.
    SessionsBackfillProjectKey {
        apply: bool,
        reply: oneshot::Sender<Result<(u64, u64)>>,
    },
    /// V0047 — fill NULL lineage columns from the CLI's tree walk
    /// (`Db::sessions_backfill_tree`). Items are
    /// `(session_id, parent, root, slug)`; bumps only on change.
    /// Returns `(would_change, changed, unmatched)`: rows; rows; items
    /// (see `Db::sessions_backfill_tree` for the units).
    SessionsBackfillTree {
        apply: bool,
        items: Vec<crate::storage::sqlite::BackfillTreeItem>,
        reply: oneshot::Sender<Result<(u64, u64, u64)>>,
    },
    /// CT-F5 — append one `kb slo snapshot` run (one row per indicator).
    SloSnapshotAppend {
        taken_at_unix: i64,
        indicators: Vec<crate::slo::SloIndicator>,
        reply: oneshot::Sender<Result<usize>>,
    },
    /// CT-F5 — newest-first page over the append-only snapshot log.
    SloSnapshotsList {
        limit: u32,
        reply: oneshot::Sender<Result<Vec<SloSnapshotRow>>>,
    },
    /// v0.3 F1: BFS outbound from `start_id` to `max_depth` (clamped to 1..=3).
    EdgesFrom {
        start_id: String,
        max_depth: u32,
        reply: oneshot::Sender<Result<Vec<EdgeRow>>>,
    },
    /// Inbound edges to `id` — every artifact linking here (depth 1).
    /// Backs the "Linked from" / "Referenced in notes" panels.
    BacklinksOf {
        id: String,
        reply: oneshot::Sender<Result<Vec<EdgeRow>>>,
    },
    /// v0.6 B2: per-artifact (outbound, inbound) edge counts. Returns
    /// a map keyed by artifact id; artifacts with zero edges are
    /// absent (callers treat missing as `(0, 0)`).
    EdgeCounts {
        reply: oneshot::Sender<Result<std::collections::HashMap<String, (u32, u32)>>>,
    },
    /// Bulk-fetch every `kind = 'link'` edge as `(src, dst)` pairs.
    /// Backs the SPA atlas view's edge layer.
    LinkPairs {
        reply: oneshot::Sender<Result<Vec<(String, String)>>>,
    },
    /// v0.3 G4: NULL the embedding column and the content hash on every row
    /// (`kb model set --in-place` drives this for same-dim swaps so the
    /// indexer's next pass repopulates them without dropping the table).
    ClearEmbeddings {
        reply: oneshot::Sender<Result<()>>,
    },
    /// v0.6+ H1: begin or resume an artifact-view visit (30-min gap
    /// rule). Returns `OpenResult { id, scroll_y, is_new_visit }` so the
    /// SPA can auto-resume on reopen and the HTTP layer can emit
    /// `history.recorded` only on new visits (not bumps).
    HistoryRecordOpen {
        artifact_id: String,
        now_unix: i64,
        /// GC-B5 — `Some("web")`/`Some("cli")`; `None` from any caller
        /// that predates the distinction.
        source: Option<String>,
        /// v0.34 X1 — attribution username (lowercase).
        user: String,
        reply: oneshot::Sender<Result<OpenResult>>,
    },
    /// v0.6+ H1: UPDATE scroll position on an open visit. Returns the
    /// rows-affected count (0 = visit_id not found / not an open row).
    HistoryUpdateScroll {
        visit_id: i64,
        scroll_y: i64,
        scroll_max: i64,
        now_unix: i64,
        reply: oneshot::Sender<Result<usize>>,
    },
    /// v0.6+ H1: record a search query (5-second dedup window).
    HistoryRecordSearch {
        query: String,
        now_unix: i64,
        user: String,
        reply: oneshot::Sender<Result<i64>>,
    },
    /// v0.6+ H1: record a new-comment event (always inserts; caller
    /// decides whether the upstream save was a new comment vs an edit).
    HistoryRecordComment {
        artifact_id: String,
        comment_id: String,
        now_unix: i64,
        user: String,
        reply: oneshot::Sender<Result<i64>>,
    },
    /// v0.40 TN2: delete one comment's ledger row (a comment flipped from
    /// public to a private note). Returns the rows deleted.
    HistoryForgetComment {
        artifact_id: String,
        comment_id: String,
        reply: oneshot::Sender<Result<usize>>,
    },
    /// v0.6+ H1: newest-first list with optional kind filter and
    /// `started_at < before_unix` cursor.
    HistoryList {
        limit: u32,
        before_unix: Option<i64>,
        kind_filter: Option<String>,
        /// `None` = all users (team timeline).
        user: Option<String>,
        reply: oneshot::Sender<Result<Vec<HistoryRow>>>,
    },
    /// RP-track — UPSERT per-section reading dwell for a visit (cumulative,
    /// max-merged). Returns rows written. Like all reading arms it is a
    /// sqlite side-channel that does NOT bump the index generation.
    ReadingUpsertSections {
        visit_id: i64,
        artifact_id: String,
        sections: Vec<SectionDwell>,
        now_unix: i64,
        reply: oneshot::Sender<Result<usize>>,
    },
    /// RP-track — set a visit's active_ms + stop-point. Rows-affected 0 =
    /// unknown visit (the reading endpoint's 404 gate).
    ReadingSetActive {
        visit_id: i64,
        active_ms: i64,
        last_section: Option<String>,
        now_unix: i64,
        reply: oneshot::Sender<Result<usize>>,
    },
    /// RP-track — a visit's resume baseline (seed-on-open).
    ReadingStateForVisit {
        visit_id: i64,
        reply: oneshot::Sender<Result<ReadingResume>>,
    },
    /// RP-track — section rows + visit roll-ups for an artifact's summary.
    /// `user = Some` scopes to that user's visits (v0.34 Y1).
    ReadingInputsForArtifact {
        artifact_id: String,
        user: Option<String>,
        #[allow(clippy::type_complexity)]
        reply: oneshot::Sender<
            Result<(
                Vec<crate::reading::ReadingSectionRow>,
                Vec<crate::reading::VisitRollup>,
            )>,
        >,
    },
    /// RP-track — batched section rows + visit roll-ups for a SET of
    /// artifacts in two grouped queries. Backs the reading-lists
    /// enrichment (collapses the per-entry `ReadingInputsForArtifact`
    /// fan-out into one actor round-trip per id set).
    /// `user = Some` scopes to that user's visits (v0.34 Y1).
    ReadingInputsForArtifacts {
        artifact_ids: Vec<String>,
        user: Option<String>,
        #[allow(clippy::type_complexity)]
        reply: oneshot::Sender<
            Result<
                std::collections::HashMap<
                    String,
                    (
                        Vec<crate::reading::ReadingSectionRow>,
                        Vec<crate::reading::VisitRollup>,
                    ),
                >,
            >,
        >,
    },
    /// v0.34 Y1 — distinct non-empty history.user values (GET /api/users).
    HistoryDistinctUsers {
        reply: oneshot::Sender<Result<Vec<String>>>,
    },
    /// RP-track — cheap (completion_pct, last_section, last_read_at) for
    /// recall enrichment.
    ReadingLatestForArtifact {
        artifact_id: String,
        user: String,
        #[allow(clippy::type_complexity)]
        reply: oneshot::Sender<Result<Option<(u8, Option<String>, i64)>>>,
    },
    /// RP-track — batched [`ReadingLatestForArtifact`] for a SET of ids in one
    /// window pass. Recall enrichment groups its hits by kb and issues one of
    /// these per kb instead of one round-trip per hit.
    ReadingLatestForIds {
        artifact_ids: Vec<String>,
        user: String,
        #[allow(clippy::type_complexity)]
        reply:
            oneshot::Sender<Result<std::collections::HashMap<String, (u8, Option<String>, i64)>>>,
    },
    /// Q-track — batched read-state rollup of every document the user has
    /// opened, read into or marked. Backs the library, the search read-state
    /// facet, the `opened` / `progress` sorts and the reader surface.
    ReadingRollup {
        user: String,
        reply:
            oneshot::Sender<Result<std::collections::HashMap<String, crate::reading::ReadRollup>>>,
    },
    /// Q-track — [`ReadingRollup`] scoped to a candidate id set (the search
    /// page consumes rollup entries only for the surviving hits), keeping the
    /// window scan proportional to the page, not the whole history table.
    ReadingRollupForIds {
        ids: Vec<String>,
        user: String,
        reply:
            oneshot::Sender<Result<std::collections::HashMap<String, crate::reading::ReadRollup>>>,
    },
    /// IDEA2 — the caller's own visits (website and reader surface) to one
    /// artifact, newest first (READ lane; input to
    /// `reading::since_visit_baseline`).
    HistoryWebVisits {
        artifact_id: String,
        user: String,
        limit: u32,
        reply: oneshot::Sender<Result<Vec<crate::reading::WebVisit>>>,
    },
    /// IDEA2 — per artifact, the `started_at` of `user`'s own newest open, on
    /// the website or the reader surface (READ lane; backs `?read=changed`).
    ReadingLastWebOpen {
        user: String,
        reply: oneshot::Sender<Result<std::collections::HashMap<String, i64>>>,
    },
    /// Per artifact, the end of `user`'s newest website visit (READ lane).
    ReadingLastWebsiteOpen {
        user: String,
        reply: oneshot::Sender<Result<std::collections::HashMap<String, i64>>>,
    },
    /// Where a user is in a set of documents (READ lane).
    ReadingPlaces {
        ids: Vec<String>,
        user: String,
        reply: oneshot::Sender<Result<std::collections::HashMap<String, ReadingPlace>>>,
    },
    /// End of a user's previous reading session (READ lane).
    ReadingLastSession {
        user: String,
        now_unix: i64,
        reply: oneshot::Sender<Result<Option<i64>>>,
    },
    /// One page turn of the reader surface, in one transaction.
    ReadingTurn {
        turn: ReadingTurn,
        reply: oneshot::Sender<Result<ReadingPlace>>,
    },
    /// Move the place after a website beacon was stored for this visit.
    ReadingPlaceFromVisit {
        visit_id: i64,
        reached_end: bool,
        now_unix: i64,
        reply: oneshot::Sender<Result<()>>,
    },
    /// Set or clear the read/unread mark of a document.
    ReadingMark {
        artifact_id: String,
        user: String,
        mark: Option<ReadMark>,
        now_unix: i64,
        reply: oneshot::Sender<Result<ReadingPlace>>,
    },
    /// Set a mark that was made at `at_unix` and is reported only now.
    ReadingMarkLate {
        artifact_id: String,
        user: String,
        mark: ReadMark,
        at_unix: i64,
        reply: oneshot::Sender<Result<ReadingPlace>>,
    },
    /// A document was opened on the reader surface.
    ReadingOpen {
        artifact_id: String,
        user: String,
        now_unix: i64,
        reply: oneshot::Sender<Result<()>>,
    },
    /// Whether the corpus records reading; decides if stored places are read.
    SetRecordsReading {
        on: bool,
        reply: oneshot::Sender<Result<()>>,
    },
    /// The replies in these documents have been seen up to `now_unix`.
    ReadingAnswersSeen {
        ids: Vec<String>,
        user: String,
        now_unix: i64,
        reply: oneshot::Sender<Result<()>>,
    },
    /// v0.33 X2 — INSERT OR IGNORE first-indexed timestamp for one artifact.
    FirstSeenInsertIgnore {
        artifact_id: String,
        ts: i64,
        reply: oneshot::Sender<Result<bool>>,
    },
    /// v0.33 X2 — batched first-indexed lookup for a page of ids.
    FirstSeenForIds {
        ids: Vec<String>,
        reply: oneshot::Sender<Result<std::collections::HashMap<String, i64>>>,
    },
    /// v0.33 X2 — bring-up bulk seed (one tx of INSERT OR IGNORE).
    FirstSeenSeed {
        rows: Vec<(String, i64)>,
        reply: oneshot::Sender<Result<usize>>,
    },
    /// v0.44 I1 (A3-7) — producer model of an artifact's stored vector.
    EmbeddingModelGet {
        artifact_id: String,
        reply: oneshot::Sender<Result<Option<String>>>,
    },
    /// Vectors recorded as made by `model`, and by any other.
    EmbeddingModelCounts {
        model: String,
        reply: oneshot::Sender<Result<(u64, u64)>>,
    },
    /// One-shot import of the legacy JSON sidecar (existing rows win).
    EmbeddingModelImport {
        rows: Vec<(String, String)>,
        reply: oneshot::Sender<Result<usize>>,
    },
    /// When the newest document arrived (`None` = no document).
    FirstSeenNewest {
        reply: oneshot::Sender<Result<Option<i64>>>,
    },
    /// v0.33 X2 — is `doc_first_seen` empty? (bring-up seed gate).
    FirstSeenIsEmpty {
        reply: oneshot::Sender<Result<bool>>,
    },
    /// v0.34 X1 — idempotent identity backfill (WRITE lane; no generation bump).
    IdentityBackfill {
        operator: String,
        now_unix: i64,
        reply: oneshot::Sender<Result<u64>>,
    },
    /// v0.34 X1 — set/clear per-user list read override (WRITE; no gen bump).
    ListEntrySetUserOverride {
        entry_id: String,
        user: String,
        override_: Option<String>,
        now_unix: i64,
        reply: oneshot::Sender<Result<()>>,
    },
    /// v0.34 X1 — per-user override map for a list's entries (READ lane).
    ListEntryUserOverridesForList {
        list_id: String,
        user: String,
        reply: oneshot::Sender<Result<std::collections::HashMap<String, String>>>,
    },
    /// RP-track — open-visits in a [from,to] window (session readings).
    HistoryOpensInWindow {
        from_unix: i64,
        to_unix: i64,
        limit: u32,
        reply: oneshot::Sender<Result<Vec<HistoryRow>>>,
    },
    /// R8 — comment-creation events in a time window ("raised during").
    HistoryCommentsInWindow {
        from_unix: i64,
        to_unix: i64,
        limit: u32,
        reply: oneshot::Sender<Result<Vec<HistoryRow>>>,
    },
    /// W2.10 — per-day, per-kind event counts in a [from,to] window (the
    /// activity-calendar density grid).
    HistoryCountsByDay {
        from_unix: i64,
        to_unix: i64,
        reply: oneshot::Sender<Result<Vec<DayKindCount>>>,
    },
    /// kb share registry (V0004): insert/upsert a share row keyed on name.
    /// Boxed — `ShareRow` is ~13 fields, kept off the hot enum.
    SharesInsert {
        row: Box<ShareRow>,
        reply: oneshot::Sender<Result<()>>,
    },
    /// kb share registry: all shares, newest-first.
    SharesList {
        reply: oneshot::Sender<Result<Vec<ShareRow>>>,
    },
    /// kb share registry: one share by name.
    SharesGet {
        name: String,
        reply: oneshot::Sender<Result<Option<ShareRow>>>,
    },
    /// kb share registry: most-recent share for a target (drives --update).
    SharesGetByTarget {
        target: String,
        reply: oneshot::Sender<Result<Option<ShareRow>>>,
    },
    /// kb share registry: delete a share by name (revoke). Rows affected.
    SharesDelete {
        name: String,
        reply: oneshot::Sender<Result<usize>>,
    },
    /// Corkboard (anchor bookmarks, V0005) — pin an artifact. Replies
    /// with `true` if a fresh row was inserted, `false` if the artifact
    /// was already pinned.
    CorkboardAdd {
        artifact_id: String,
        now_unix: i64,
        reply: oneshot::Sender<Result<bool>>,
    },
    /// Corkboard — unpin an artifact. Replies with `true` if a row was
    /// deleted, `false` if it wasn't pinned.
    CorkboardRemove {
        artifact_id: String,
        reply: oneshot::Sender<Result<bool>>,
    },
    /// Corkboard — read-only list, newest-first.
    CorkboardList {
        reply: oneshot::Sender<Result<Vec<CorkboardRow>>>,
    },
    /// Corkboard — cheap count for the Header anchor-pill badge.
    CorkboardCount {
        reply: oneshot::Sender<Result<u64>>,
    },
    /// Pinned memories (V0006) — pin a memory artifact in this kb.
    PinnedMemoryAdd {
        artifact_id: String,
        now_unix: i64,
        reply: oneshot::Sender<Result<bool>>,
    },
    /// Pinned memories — unpin.
    PinnedMemoryRemove {
        artifact_id: String,
        reply: oneshot::Sender<Result<bool>>,
    },
    /// Pinned memories — full set for the recall route's fan-out
    /// (HashSet for O(1) per-hit lookup).
    PinnedMemoriesSet {
        reply: oneshot::Sender<Result<std::collections::HashSet<String>>>,
    },
    /// Memory links (V0010) — full link set for one memory (including
    /// the `*` global sentinel when present).
    MemoryLinksFor {
        artifact_id: String,
        reply: oneshot::Sender<Result<Vec<String>>>,
    },
    /// Memory links — idempotent INSERT of one (artifact, kb) edge.
    MemoryLinkAdd {
        artifact_id: String,
        linked_kb: String,
        now_unix: i64,
        reply: oneshot::Sender<Result<bool>>,
    },
    /// Memory links — idempotent DELETE of one (artifact, kb) edge.
    MemoryLinkRemove {
        artifact_id: String,
        linked_kb: String,
        reply: oneshot::Sender<Result<bool>>,
    },
    /// Memory links — atomic replace of the entire link set for one
    /// memory. `global` toggles the `*` sentinel; an empty
    /// `linked_kbs` + `global = false` unlinks the memory entirely.
    MemoryLinksReplace {
        artifact_id: String,
        linked_kbs: Vec<String>,
        global: bool,
        now_unix: i64,
        reply: oneshot::Sender<Result<()>>,
    },
    /// Memory links — drop every edge for a memory + clear its seeded
    /// tombstone. Called by the indexer's `process_delete`.
    MemoryLinksRemoveAll {
        artifact_id: String,
        reply: oneshot::Sender<Result<()>>,
    },
    /// Memory links — bulk fetch for the recall fan-out. One scan per
    /// memory corpus per recall request.
    MemoryLinksAll {
        reply: oneshot::Sender<
            Result<std::collections::HashMap<String, std::collections::HashSet<String>>>,
        >,
    },
    /// Memory links seeded (V0011) — has this memory ever been seeded?
    MemoryLinksSeededHas {
        artifact_id: String,
        reply: oneshot::Sender<Result<bool>>,
    },
    /// Memory links seeded (V0011) — mark a memory as seeded so the
    /// indexer never re-imports its metas.
    MemoryLinksSeededMark {
        artifact_id: String,
        now_unix: i64,
        reply: oneshot::Sender<Result<()>>,
    },
    /// Memory verdicts (V0056) — keep one verdict of the owner; `true` when
    /// something changed.
    MemoryVerdictSet {
        row: MemoryVerdictRow,
        reply: oneshot::Sender<Result<bool>>,
    },
    /// Memory verdicts — take one back; `true` when there was one.
    MemoryVerdictRemove {
        artifact_id: String,
        project: String,
        verdict: MemoryVerdictKind,
        reply: oneshot::Sender<Result<bool>>,
    },
    /// Memory verdicts — every one of this kb, the newest first.
    MemoryVerdictsAll {
        reply: oneshot::Sender<Result<Vec<MemoryVerdictRow>>>,
    },
    /// Reading lists (V0015, RL-track) — create a list. `Conflict` on a
    /// case-insensitive title clash.
    ListCreate {
        id: String,
        title: String,
        description: Option<String>,
        pinned: bool,
        now_unix: i64,
        reply: oneshot::Sender<Result<ListRow>>,
    },
    /// Reading lists — single-list lookup.
    ListGet {
        id: String,
        reply: oneshot::Sender<Result<Option<ListRow>>>,
    },
    /// Reading lists — all lists, pinned-first then newest-touched.
    ListsAll {
        reply: oneshot::Sender<Result<Vec<ListRow>>>,
    },
    /// Reading lists — patch header fields. `Ok(None)` when missing.
    ListUpdate {
        id: String,
        title: Option<String>,
        description: Patch<String>,
        pinned: Option<bool>,
        archived: Option<bool>,
        now_unix: i64,
        reply: oneshot::Sender<Result<Option<ListRow>>>,
    },
    /// Reading lists — delete (entries cascade). `true` if removed.
    ListDelete {
        id: String,
        reply: oneshot::Sender<Result<bool>>,
    },
    /// Reading lists — insert one entry at a position.
    /// `user` stamps a read marker into `list_entry_user_state` when
    /// `entry.read_override` is set (legacy column frozen, v0.34 X1).
    ListEntryAdd {
        entry: NewListEntry,
        pos: PositionSpec,
        user: String,
        now_unix: i64,
        reply: oneshot::Sender<Result<ListEntryRow>>,
    },
    /// Reading lists — one list's entries in display order.
    ListEntriesForList {
        list_id: String,
        reply: oneshot::Sender<Result<Vec<ListEntryRow>>>,
    },
    /// Reading lists — every entry in the kb (cross-kb index roll-up).
    ListEntriesAll {
        reply: oneshot::Sender<Result<Vec<ListEntryRow>>>,
    },
    /// Reading lists — patch one entry's content (note/anchor/override).
    /// `read_override` routes to `list_entry_user_state` for `user`
    /// (legacy column frozen, v0.34 X1).
    ListEntryUpdate {
        entry_id: String,
        note: Patch<String>,
        anchor: Patch<(String, Option<i64>)>,
        read_override: Patch<String>,
        user: String,
        now_unix: i64,
        reply: oneshot::Sender<Result<Option<ListEntryRow>>>,
    },
    /// Reading lists — reorder one entry within its list.
    ListEntryMove {
        list_id: String,
        entry_id: String,
        pos: PositionSpec,
        now_unix: i64,
        reply: oneshot::Sender<Result<Option<ListEntryRow>>>,
    },
    /// Reading lists — remove one entry (returns the removed row).
    ListEntryRemove {
        list_id: String,
        entry_id: String,
        now_unix: i64,
        reply: oneshot::Sender<Result<Option<ListEntryRow>>>,
    },
    /// v0.33 X3 — bulk-remove entry ids from a list in ONE tx (prune).
    ListEntriesRemoveMany {
        list_id: String,
        entry_ids: Vec<String>,
        now_unix: i64,
        reply: oneshot::Sender<Result<Vec<ListEntryRow>>>,
    },
    /// Reading lists — entries targeting one artifact, across lists
    /// (the ListAnchorHook's per-reindex lookup).
    ListEntriesForArtifact {
        artifact_id: String,
        reply: oneshot::Sender<Result<Vec<ListEntryRow>>>,
    },
    /// Reading lists — the hook's machine write: refreshed anchor
    /// resolution + word estimates. Never touches `updated_at`.
    ListEntriesSyncResolution {
        updates: Vec<ResolutionUpdate>,
        reply: oneshot::Sender<Result<usize>>,
    },
    /// Reading lists — bulk import (one transaction). Returns inserted.
    /// Read markers land in `list_entry_user_state` for `user` (legacy
    /// column frozen, v0.34 X1).
    ListImportEntries {
        list_id: String,
        mode: ImportMode,
        entries: Vec<NewListEntry>,
        user: String,
        now_unix: i64,
        reply: oneshot::Sender<Result<usize>>,
    },
    /// Sessions enrichment (V0008) — upsert one row. The indexer
    /// calls this after the lance upsert for any doc with
    /// `kb_category = "memory-session"`.
    ///
    /// V0029 — `Box`ed: the row grew past `clippy::large_enum_variant`'s
    /// threshold once the project/harness/closure/substance columns landed
    /// (~450 bytes, mostly `Option<String>`s), which would otherwise size
    /// EVERY `StorageMsg` (even a cheap variant like a delete) to this
    /// variant's width.
    SessionsUpsert {
        row: Box<SessionRow>,
        reply: oneshot::Sender<Result<()>>,
    },
    /// Sessions enrichment — drop a row when its source file is
    /// unlinked (paired with the storage actor's `DeleteByPath`).
    SessionsDelete {
        artifact_id: String,
        reply: oneshot::Sender<Result<usize>>,
    },
    /// Sessions enrichment — newest-first list. The HTTP layer fans
    /// out across each kb's actor and merges by `started_at DESC`.
    /// T5 — `before` (exclusive) restricts to rows older than the
    /// caller's cursor; `None` is the page-1 case.
    SessionsList {
        /// Raw session ids the rows must be of; `None` is no such filter.
        only: Option<Vec<String>>,
        limit: u32,
        before: Option<i64>,
        before_id: Option<String>,
        /// A1 — optional working-directory (folder) filter; applied in SQL
        /// before LIMIT so keyset pagination within a folder stays coherent.
        folder: Option<String>,
        /// P6 — optional keyword filter (title/first_user_prompt/cwd).
        q: Option<String>,
        /// The sessions `q` finds by a name kept elsewhere.
        named: Vec<String>,
        /// W3.A — optional `?project=` filter (SQL WHERE, same coherence
        /// rule as `folder`).
        project: crate::sessions::ProjectFilter,
        /// W3.A/S1 — optional `?substance=` csv set (SQL WHERE).
        substance: Vec<String>,
        /// W5/I — optional `?harness=` csv set (SQL WHERE, closed-set
        /// validated at the route).
        harness: Vec<String>,
        /// V0045/seg1 — opt-in `?collapse=logical` (SQL WHERE term; absent =
        /// every part is its own row).
        collapse_logical: bool,
        /// A3 — `tree=collapsed` (SQL WHERE term; `false` = flat — every
        /// caller of the `sessions_list` wrapper).
        tree_collapsed: bool,
        reply: oneshot::Sender<Result<Vec<SessionRow>>>,
    },
    /// V0045/seg1 — the newest-capture parts of one logical session.
    SessionsChain {
        session_id: String,
        reply: oneshot::Sender<Result<Vec<SegmentPart>>>,
    },
    /// V0045/seg1 — part counts per logical session key.
    SessionsSegmentCounts {
        keys: Vec<String>,
        reply: oneshot::Sender<Result<Vec<(String, u32)>>>,
    },
    /// A3 — one page of a session's children (`Db::sessions_children_page`).
    SessionsChildrenPage {
        root_of: Option<String>,
        parent_of: Option<String>,
        after: Option<(i64, String)>,
        limit: u32,
        reply: oneshot::Sender<Result<Vec<SessionRow>>>,
    },
    /// A3 — the total number of a session's children
    /// (`Db::sessions_children_count`).
    SessionsChildrenCount {
        root_of: Option<String>,
        parent_of: Option<String>,
        reply: oneshot::Sender<Result<u64>>,
    },
    /// A3 — the ids of a session's children
    /// (`Db::sessions_children_ids`).
    SessionsChildrenIds {
        root_of: Option<String>,
        parent_of: Option<String>,
        reply: oneshot::Sender<Result<Vec<String>>>,
    },
    /// BRIEF13 — newest-capture session ids starting with a prefix
    /// (`Db::sessions_ids_with_prefix`).
    SessionsIdsWithPrefix {
        prefix: String,
        limit: u32,
        reply: oneshot::Sender<Result<Vec<SessionIdPrefixRow>>>,
    },
    /// A3 — resume targets per session id (`Db::sessions_root_of`).
    SessionsRootOf {
        ids: Vec<String>,
        reply: oneshot::Sender<Result<Vec<(String, String)>>>,
    },
    /// A3 — children counts per root session id
    /// (`Db::sessions_child_counts`).
    SessionsChildCounts {
        ids: Vec<String>,
        reply: oneshot::Sender<Result<Vec<(String, u32)>>>,
    },
    /// Sessions enrichment — the folder facet (distinct cwd + count + latest).
    SessionsFolders {
        twice: HashMap<String, Twice>,
        reply: oneshot::Sender<Result<Vec<FolderStats>>>,
    },
    /// v0.44 F10 — per-session recall-coverage inputs (derived, read-only).
    SessionsRecallCoverage {
        since_unix: i64,
        reply: oneshot::Sender<Result<Vec<RecallCoverageRow>>>,
    },
    /// W3.A/P4 — the `/api/sessions/projects` facet's per-project rollup.
    SessionsProjectsStats {
        rule: crate::sessions::ProjectRule,
        twice: HashMap<String, Twice>,
        reply: oneshot::Sender<Result<Vec<ProjectStatsRow>>>,
    },
    /// What the captures say about slugs (`Db::sessions_project_rows`).
    SessionsProjectRows {
        reply: oneshot::Sender<Result<Vec<crate::sessions::ProjectRow>>>,
    },
    /// The sessions a person was at (`Db::sessions_start_rows`).
    SessionsStartRows {
        reply: oneshot::Sender<Result<Vec<StartRow>>>,
    },
    /// R9 — research queries aggregated by (cwd, kind, query).
    SessionsResearchRollup {
        /// Optional `?project=` filter (SQL WHERE).
        project: crate::sessions::ProjectFilter,
        substance: Vec<String>,
        reply: oneshot::Sender<Result<Vec<ResearchRollupRow>>>,
    },
    /// R9 — the activity-funnel stage counts (optionally folder-scoped).
    SessionsFunnelCounts {
        folder: Option<String>,
        /// W3.A — optional `?project=` filter (SQL WHERE).
        project: crate::sessions::ProjectFilter,
        substance: Vec<String>,
        reply: oneshot::Sender<Result<FunnelCounts>>,
    },
    /// R9 — in-corpus (session_id, kb, artifact_id) touches for a folder
    /// (feeds the funnel's `commented` stage).
    SessionFilesInFolder {
        folder: Option<String>,
        reply: oneshot::Sender<Result<Vec<(String, String, String)>>>,
    },
    /// Sessions enrichment — lookup by Claude Code session id. Most
    /// kbs hold at most one row per session id; collisions return
    /// the most-recently-started row.
    SessionsGet {
        session_id: String,
        reply: oneshot::Sender<Result<Option<SessionRow>>>,
    },
    /// Session files (V0017) — replace the full edge set for one session
    /// artifact in one transaction. Written by the indexer's session-capture
    /// hook after parsing the transcript.
    SessionFilesReplace {
        artifact_id_session: String,
        files: Vec<SessionFileRow>,
        reply: oneshot::Sender<Result<()>>,
    },
    /// Session files — the per-session file manifest (`/sessions/{sid}/files`).
    SessionFilesForSession {
        session_id: String,
        reply: oneshot::Sender<Result<Vec<SessionFileRow>>>,
    },
    /// Session files — the reverse "sessions that touched this artifact"
    /// edge set (A7); in-corpus rows only.
    SessionFilesForArtifact {
        target_kb: String,
        target_artifact_id: String,
        reply: oneshot::Sender<Result<Vec<SessionFileRow>>>,
    },
    /// The corpus files each of these sessions wrote or edited in one kb
    /// (`Db::session_files_changed_in_kb`).
    SessionFilesChangedInKb {
        target_kb: String,
        session_ids: Vec<String>,
        reply: oneshot::Sender<Result<Vec<(String, String)>>>,
    },
    /// One page of stored touches for the relink pass
    /// (`Db::session_files_page`).
    SessionFilesPage {
        after: Option<SessionFileKey>,
        limit: u32,
        reply: oneshot::Sender<Result<Vec<StoredFileLink>>>,
    },
    /// Store recomputed links (`Db::session_files_relink`). `last` ends a pass
    /// that changed rows: the index generation moves once, not once per page.
    SessionFilesRelink {
        rows: Vec<StoredFileLink>,
        last: bool,
        reply: oneshot::Sender<Result<u64>>,
    },
    /// R2 (`kb why`) — session edges matching a file basename, the robust key
    /// for "which sessions touched this file" (most touched files aren't kb
    /// artifacts). The route refines each to Exact/Fuzzy by path alignment.
    SessionFilesForBasename {
        basename: String,
        reply: oneshot::Sender<Result<Vec<SessionFileRow>>>,
    },
    /// R2 (`kb why`) — batched session-metadata lookup for a set of ids (one
    /// `IN (...)` query, bounding the WHY assembler on a hot file).
    SessionsGetMany {
        session_ids: Vec<String>,
        reply: oneshot::Sender<Result<Vec<SessionRow>>>,
    },
    /// #11/recollect-R3 — resolve lance artifact ids to their sqlite session
    /// rows (the `sessions` table's PK is `artifact_id`, so this is the
    /// identity join recollect's candidate stage needs: the lance
    /// `kb_session` meta value is a dirty hint, never a join key).
    SessionsGetByArtifactIds {
        artifact_ids: Vec<String>,
        reply: oneshot::Sender<Result<Vec<SessionRow>>>,
    },
    /// The captures a search may answer with. See `Db::sessions_in_scope`.
    SessionsInScope {
        scope: SessionScope,
        reply: oneshot::Sender<Result<Vec<String>>>,
    },
    /// Session decisions (V0018/S9) — replace one session's decisions log.
    SessionDecisionsReplace {
        artifact_id_session: String,
        decisions: Vec<SessionDecisionRow>,
        reply: oneshot::Sender<Result<()>>,
    },
    /// Session decisions — the log for one session, in order.
    SessionDecisionsForSession {
        session_id: String,
        reply: oneshot::Sender<Result<Vec<SessionDecisionRow>>>,
    },
    /// Session decisions — batched form keyed by session_id (newest capture
    /// only, #11). One `IN (...)` query for the ledger's per-day fan-in.
    SessionDecisionsForSessions {
        session_ids: Vec<String>,
        reply: oneshot::Sender<Result<std::collections::HashMap<String, Vec<SessionDecisionRow>>>>,
    },
    /// Session commits (V0019/P5) — replace one session's commits list.
    SessionCommitsReplace {
        artifact_id_session: String,
        commits: Vec<SessionCommitRow>,
        reply: oneshot::Sender<Result<()>>,
    },
    /// Session commits — the list for one session, in order.
    SessionCommitsForSession {
        session_id: String,
        reply: oneshot::Sender<Result<Vec<SessionCommitRow>>>,
    },
    /// Session commits — batched form keyed by session_id (newest capture
    /// only, #11). One `IN (...)` query for the ledger's per-day fan-in.
    SessionCommitsForSessions {
        session_ids: Vec<String>,
        reply: oneshot::Sender<Result<std::collections::HashMap<String, Vec<SessionCommitRow>>>>,
    },
    /// kb-code Wave 0 (W0.6) — `GET /api/sessions/by-commit?sha=`: commits
    /// whose sha/sha_full starts with `prefix`, newest capture only.
    SessionCommitsBySha {
        prefix: String,
        reply: oneshot::Sender<Result<Vec<SessionCommitMatch>>>,
    },
    /// kb-code Wave 0 (W0.6) — `GET /api/sessions/commit-map`: the flat,
    /// offset-paginated bulk feed of every commit, newest capture only.
    SessionCommitsPage {
        since: Option<i64>,
        limit: u32,
        offset: u32,
        reply: oneshot::Sender<Result<Vec<CommitMapRow>>>,
    },
    /// OL IDEA5 — sessions with activity after `since_unix`, with `until_unix`
    /// only those that had started before it (read lane).
    SessionsActiveSince {
        since_unix: i64,
        until_unix: Option<i64>,
        limit: u32,
        reply: oneshot::Sender<Result<Vec<SessionRow>>>,
    },
    /// V0053 — store one capture's usage by time (`Db::sessions_set_usage`).
    SessionsSetUsage {
        artifact_id: String,
        usage_json: String,
        only_missing: bool,
        reply: oneshot::Sender<Result<usize>>,
    },
    /// V0054 — store what one capture says of its origin
    /// (`Db::sessions_set_origin`).
    SessionsSetOrigin {
        artifact_id: String,
        facts: Box<OriginFacts>,
        reply: oneshot::Sender<Result<usize>>,
    },
    /// V0055 — store what one capture shares with its family
    /// (`Db::sessions_set_shared`).
    SessionsSetShared {
        artifact_id: String,
        shared_json: String,
        reply: oneshot::Sender<Result<usize>>,
    },
    /// V0055 — every capture that was compared (read lane).
    SessionsSharedParts {
        reply: oneshot::Sender<Result<Vec<(String, bool, String)>>>,
    },
    /// V0054 — the captures with a link, and those of some ids (read lane).
    SessionsLinkRows {
        ids: Vec<String>,
        reply: oneshot::Sender<Result<Vec<LinkRow>>>,
    },
    /// V0054 — where a copy without a pointer is looked for (read lane).
    SessionsLinkNeighbours {
        session_id: String,
        since_unix: i64,
        limit: u32,
        reply: oneshot::Sender<Result<Vec<String>>>,
    },
    /// V0054 — a page of the walk over every capture (read lane).
    SessionsLinkCaptures {
        after: String,
        limit: u32,
        reply: oneshot::Sender<Result<Vec<(String, String, String)>>>,
    },
    /// V0053 — the usage of the sessions active since an instant (read lane).
    SessionsUsageSince {
        since_unix: i64,
        limit: u32,
        reply: oneshot::Sender<Result<Vec<SessionUsageRow>>>,
    },
    /// V0053 — which of them were never counted (read lane).
    SessionsUsageMissing {
        since_unix: i64,
        limit: u32,
        reply: oneshot::Sender<Result<Vec<(String, String)>>>,
    },
    /// R4 — session research: replace one session's research signals.
    SessionResearchReplace {
        artifact_id_session: String,
        research: Vec<SessionResearchRow>,
        reply: oneshot::Sender<Result<()>>,
    },
    /// R4 — session research: the signals for one session, in order.
    SessionResearchForSession {
        session_id: String,
        reply: oneshot::Sender<Result<Vec<SessionResearchRow>>>,
    },
    /// R4 — session research: batched form keyed by session_id (newest
    /// capture only, #11). One `IN (...)` query for the ledger's fan-in.
    SessionResearchForSessions {
        session_ids: Vec<String>,
        reply: oneshot::Sender<Result<std::collections::HashMap<String, Vec<SessionResearchRow>>>>,
    },
    /// W4/R8/ADD-2 — every `grok_job` research row (across every session)
    /// whose query equals this job ulid — the `by-job` join.
    SessionResearchByJob {
        ulid: String,
        reply: oneshot::Sender<Result<Vec<SessionResearchRow>>>,
    },
    /// MI-W1.1 (revised) — the memory-recall ledger (V0035): replace the
    /// full `memory_recalls` set for one CAPTURE (`artifact_id`) in one
    /// transaction (delete-then-insert — see `Db::memory_recalls_replace`'s
    /// doc comment; keyed the same way as `SessionFilesReplace`'s
    /// `artifact_id_session`, not `session_id`). Written by the
    /// `memory-recall-ledger` enrichment hook after parsing the
    /// just-captured transcript.
    MemoryRecallsReplace {
        artifact_id: String,
        rows: Vec<MemoryRecallRow>,
        reply: oneshot::Sender<Result<()>>,
    },
    /// V0042 — append one live-serve batch to `memory_recalls`. INSERT
    /// only (see `Db::memory_recalls_append`); not a capture replace.
    /// Write-class by `is_read_lane`'s default fallthrough — do not list
    /// it on the read lane.
    MemoryRecallsAppend {
        session_id: String,
        rows: Vec<ServedRecallRow>,
        reply: oneshot::Sender<Result<()>>,
    },
    /// MI-W1.1 — every recalled hit for one session id (test/debug read).
    MemoryRecallsForSession {
        session_id: String,
        reply: oneshot::Sender<Result<Vec<MemoryRecallRow>>>,
    },
    /// SG-Q3 — distinct `(memory_kb, memory_id)` pairs already served to one
    /// logical session since a cutoff. Read lane; an exclusion set only.
    MemoryRecallsServedToSession {
        logical_sid: String,
        since_unix: i64,
        reply: oneshot::Sender<Result<Vec<(String, String)>>>,
    },
    /// MI-W1.2/W1.3 — aggregate recall stats (count + last-recalled) for a
    /// batch of memory ids, scoped to THIS kb's `memory_recalls` table.
    /// `memory_kb` narrows to hits recalled from one memory corpus (the
    /// census route's `?kb=` scope); `None` counts a recall regardless of
    /// its recorded `memory_kb`. Callers wanting the true corpus-wide total
    /// fan out across every kb (invariant #28) and sum the partials.
    /// `until_unix` leaves out later recalls.
    MemoryRecallsCountsForIds {
        memory_kb: Option<String>,
        memory_ids: Vec<String>,
        until_unix: Option<i64>,
        reply: oneshot::Sender<Result<Vec<MemoryRecallCount>>>,
    },
    /// MI-W4.2a — per-week injection histogram for a batch of memory ids
    /// (the `/memory` row sparkline's data source); same scoping rules as
    /// `MemoryRecallsCountsForIds`, its per-week sibling.
    MemoryRecallsWeeklyForIds {
        memory_kb: Option<String>,
        memory_ids: Vec<String>,
        now_unix: i64,
        reply: oneshot::Sender<Result<Vec<MemoryRecallWeeklyRow>>>,
    },
    /// CT-B2 — the memory-side reverse read: every session that recalled
    /// ONE memory (`memory_kb`/`memory_id`) within THIS kb's
    /// `memory_recalls` table, newest-first. Powers `GET
    /// /api/kb/{kb}/memories/{id}/recalled-by`, which fans this out across
    /// every kb on the daemon (invariant #28 — the ledger lives with the
    /// RECALLING session's kb, not the memory's own).
    MemoryRecallsForMemory {
        memory_kb: String,
        memory_id: String,
        limit: u32,
        reply: oneshot::Sender<Result<Vec<MemoryRecalledByRow>>>,
    },
    /// CT-F1 — the memory↔commit exact-id join (V0038): replace THIS
    /// CAPTURE's `memory_commits` claims, parsed back out of the capture's
    /// own `Kb-Memory:` commit trailers by the `memory-commit-ledger`
    /// enrichment hook. Delete-by-capture + `INSERT OR REPLACE` on the
    /// `(memory_id, sha_full)` FACT — see `Db::memory_commits_replace`.
    MemoryCommitsReplace {
        artifact_id: String,
        rows: Vec<MemoryCommitRow>,
        reply: oneshot::Sender<Result<()>>,
    },
    /// CT-F1 — every commit that cited ONE memory within THIS kb's
    /// `memory_commits` table, newest-first. Powers `GET
    /// /api/kb/{kb}/memories/{id}/commits`, fanned out across every kb
    /// (invariant #28 — the rows live with the RECORDING session's kb, the
    /// same placement `memory_recalls` has).
    MemoryCommitsForMemory {
        memory_id: String,
        limit: u32,
        reply: oneshot::Sender<Result<Vec<MemoryCommitRow>>>,
    },
    /// Artifact snapshots (V0013, Track V) — latest stored content hash;
    /// the snapshot-capture hook's dedup gate.
    SnapshotLatestHash {
        artifact_id: String,
        reply: oneshot::Sender<Result<Option<String>>>,
    },
    /// Artifact snapshots — append one revision.
    SnapshotInsert {
        artifact_id: String,
        content_hash: String,
        raw_source: String,
        captured_at: i64,
        reply: oneshot::Sender<Result<()>>,
    },
    /// Artifact snapshots — newest-first metadata (no body) for the timeline.
    SnapshotList {
        artifact_id: String,
        limit: u32,
        reply: oneshot::Sender<Result<Vec<SnapshotMeta>>>,
    },
    /// Artifact snapshots — one revision's verbatim source, by row id.
    SnapshotRaw {
        artifact_id: String,
        id: i64,
        reply: oneshot::Sender<Result<Option<String>>>,
    },
    /// Artifact snapshots — prune to the newest `keep` per artifact.
    SnapshotPrune {
        artifact_id: String,
        keep: u32,
        reply: oneshot::Sender<Result<usize>>,
    },
    /// Artifact snapshots — drop all for an artifact (delete pass).
    SnapshotsDeleteForArtifact {
        artifact_id: String,
        reply: oneshot::Sender<Result<usize>>,
    },
    /// [`Storage::memory_counts_by_session`] plus the index generation it was
    /// read at. Backs the `memory_count` field on /api/sessions rows.
    MemoryCounts {
        reply: oneshot::Sender<Result<(u64, HashMap<String, u64>)>>,
    },
    /// v0.14 S3 — slim-projection list of lance rows whose
    /// `kb_session` matches. Powers /api/sessions/{sid}/memories.
    ListDocsWithKbSession {
        session_id: String,
        limit: u32,
        reply: oneshot::Sender<Result<Vec<DocSummary>>>,
    },
    /// CT-A1 (U3 parse-back) — slim-projection list of lance rows whose
    /// `kb_source_kb`/`kb_source_artifact` name a given origin artifact.
    /// Powers `GET /api/kb/{kb}/docs/{id}/memories-from`.
    ListDocsWithKbSourceArtifact {
        source_kb: String,
        source_artifact: String,
        limit: u32,
        reply: oneshot::Sender<Result<Vec<DocSummary>>>,
    },
    /// N-track — slim-projection list of `kb_category = 'note'` rows (incl.
    /// task counts). Powers the per-kb + cross-kb notes list. A read — it
    /// does NOT bump the index generation.
    ListNotes {
        limit: u32,
        reply: oneshot::Sender<Result<Vec<DocSummary>>>,
    },
    /// SRVMIN — slim list of the rows of one `kb_category`. A read: does NOT
    /// bump the index generation.
    ListDocsByCategory {
        category: String,
        limit: u32,
        reply: oneshot::Sender<Result<Vec<DocSummary>>>,
    },
    /// KEPTPERF — the newest `cap` rows of one `kb_category` (bounded
    /// top-K). A read: does NOT bump the index generation.
    ListNewestByCategory {
        category: String,
        cap: usize,
        reply: oneshot::Sender<Result<crate::storage::lance::NewestRows>>,
    },
    /// S5 admin — wipe the history table. Returns rows deleted.
    HistoryPurge {
        reply: oneshot::Sender<Result<usize>>,
    },
    /// R3 (v0.24) — opt-in age-based retention prune. Deletes history +
    /// reading_sections rows older than the given windows (each `None` =
    /// keep forever). Returns total rows deleted. See `Db::retention_prune`.
    RetentionPrune {
        now_unix: i64,
        history_max_age_secs: Option<i64>,
        reading_max_age_secs: Option<i64>,
        reply: oneshot::Sender<Result<usize>>,
    },
    /// S5 admin — drop every transient row for a kb (lance rows +
    /// sqlite history/errors/edges). Preserves shares + `.review/*`
    /// files (see the per-fn docs for why). Returns (lance_rows,
    /// sqlite_rows_deleted) for telemetry.
    DropKbData {
        reply: oneshot::Sender<Result<(u64, usize)>>,
    },
    Shutdown,
    /// R1e — test-only: deliberately panics inside `handle` to prove the
    /// per-message supervision loop survives a poisoned message. `#[cfg(test)]`
    /// gates it out of every production build, so there is zero prod surface.
    #[cfg(test)]
    PanicForTest {
        reply: oneshot::Sender<Result<()>>,
    },
    /// SC4 — test-only: a write-class message whose handler sleeps `ms`,
    /// standing in for a slow ingest write. Lets the read-priority latency test
    /// build a synthetic 500-write backlog that drains in a bounded, cheap,
    /// deterministic time (real lance upserts go superlinear at that depth).
    /// Write-class by `is_read_lane`'s default fallthrough. `#[cfg(test)]`.
    #[cfg(test)]
    SlowWriteForTest {
        ms: u64,
        reply: oneshot::Sender<Result<()>>,
    },
    /// Test-only: a lance read whose work is `work`, so a test decides when it
    /// ends, or how. Write lane by default, which keeps it in order with the
    /// writes around it.
    #[cfg(test)]
    ReadForTest {
        work: futures::future::BoxFuture<'static, ()>,
        reply: oneshot::Sender<Result<()>>,
    },
}

/// SC4 — is this message read-class (routed to the priority read lane)?
///
/// Read-class = searches, gets, lists, counts, and the search-support
/// `Ensure*Index` trio (they build nothing, and a search awaits them — so they
/// MUST ride the read lane or it still parks behind ingest). EVERYTHING else
/// — every mutation, every enrichment/history/reading write, every admin/meta
/// op, compaction, shutdown, and anything unlisted — is write-class.
///
/// The default is deliberately WRITE (the fallthrough `_ => false`): a message
/// misclassified as read could be pulled ahead of earlier-queued writes and
/// break write-FIFO, so the conservative direction is write. A NEW read-style
/// variant that someone forgets to list here merely loses the fast-lane
/// optimisation (still correct); a new write variant is correct by default.
/// The `read_lane_classification_is_conservative` test pins representatives.
///
/// This is INTENTIONALLY separate from [`StorageKind::from_msg`] (metrics):
/// that classifier's `_ => Read` fallthrough would route unlisted variants to
/// the read lane, the wrong (unsafe) default here.
fn is_read_lane(msg: &StorageMsg) -> bool {
    matches!(
        msg,
        // Searches — the latency-sensitive foreground reads.
        StorageMsg::Bm25Query { .. }
            | StorageMsg::BoundaryCandidates { .. }
            | StorageMsg::RowsWithWord { .. }
            | StorageMsg::VectorQuery { .. }
            | StorageMsg::HybridQuery { .. }
            | StorageMsg::RankedAmong { .. }
            | StorageMsg::RecallRows { .. }
            | StorageMsg::ChunkVectorQuery { .. }
            // Search-support checks: no build, no generation bump, and awaited
            // on the search path — read-class so a real `ensure_*_index →
            // query` search jumps the ingest backlog.
            | StorageMsg::EnsureFtsIndex { .. }
            | StorageMsg::EnsureVectorIndex { .. }
            | StorageMsg::EnsureChunkVectorIndex { .. }
            // Row/edge/count lookups.
            | StorageMsg::CountRows { .. }
            | StorageMsg::RowKinds { .. }
            | StorageMsg::MemoryCounts { .. }
            | StorageMsg::DecodeSkipCount { .. }
            | StorageMsg::DatasetStats { .. }
            | StorageMsg::ListDocs { .. }
            | StorageMsg::ListNotes { .. }
            | StorageMsg::ListDocsByCategory { .. }
            | StorageMsg::ListNewestByCategory { .. }
            | StorageMsg::ListSupersedeTargets { .. }
            | StorageMsg::ListContentHashes { .. }
            | StorageMsg::ListFirstSeenSeedRows { .. }
            | StorageMsg::ListReconcileRows { .. }
            | StorageMsg::GetById { .. }
            | StorageMsg::LineageById { .. }
            | StorageMsg::FindSupersededBy { .. }
            | StorageMsg::GetByIds { .. }
            | StorageMsg::GetBodiesByIds { .. }
            | StorageMsg::EmbeddingById { .. }
            | StorageMsg::EmbeddingsByIds { .. }
            | StorageMsg::PromptById { .. }
            | StorageMsg::GetBySourcePath { .. }
            | StorageMsg::GetBySourcePaths { .. }
            | StorageMsg::ListDocsByPathSuffix { .. }
            | StorageMsg::ListDocsByPathPrefix { .. }
            | StorageMsg::ListLinkNames { .. }
            | StorageMsg::ListEmbeddings { .. }
            | StorageMsg::ListDocsWithAtlas { .. }
            | StorageMsg::GetAtlasLabels { .. }
            | StorageMsg::MovesLookup { .. }
            | StorageMsg::MovesNamedBetween { .. }
            | StorageMsg::MovesNamesOf { .. }
            | StorageMsg::MovesSuppressesDelete { .. }
            | StorageMsg::MovesListIncomplete { .. }
            | StorageMsg::ListChunksForDoc { .. }
            // W3 T-a atlas time-lapse: the two FRAME READS are read-class.
            // `AtlasSnapshotInsert`/`AtlasSnapshotPrune` are deliberately
            // absent — they mutate sqlite and must stay write-lane (FIFO
            // with the `UpdateAtlas` write they follow).
            | StorageMsg::AtlasSnapshotsList { .. }
            | StorageMsg::AtlasSnapshotPoints { .. }
            | StorageMsg::EdgesFrom { .. }
            // DCB W1.A code-ref READS. `RecordCodeRefs` is deliberately
            // absent — write lane by the conservative default.
            | StorageMsg::CodeRefsOf { .. }
            | StorageMsg::CodeRefsOfMany { .. }
            | StorageMsg::CodeRefsFeed { .. }
            | StorageMsg::CodeRefsByTarget { .. }
            // CT-F5 SLO indicator READS — pure aggregates over existing
            // tables. `SloSnapshotAppend` + `SessionsSetRecallCensus` are
            // deliberately absent (write lane, conservative default).
            | StorageMsg::CodeRefShapeCounts { .. }
            | StorageMsg::KbSessionDocCounts { .. }
            | StorageMsg::SessionIdsPresent { .. }
            | StorageMsg::SessionsNewestStartedAt { .. }
            | StorageMsg::SessionsRecallCensusTotals { .. }
            | StorageMsg::SloSnapshotsList { .. }
            | StorageMsg::BacklinksOf { .. }
            | StorageMsg::EdgeCounts { .. }
            | StorageMsg::LinkPairs { .. }
            | StorageMsg::ListSources { .. }
            | StorageMsg::ListExclusions { .. }
            | StorageMsg::LastRunForSource { .. }
            | StorageMsg::ListOpenErrors { .. }
            | StorageMsg::RetryCountForPathHash { .. }
            // History / reading READS (the writes in these families are
            // write-class — see the mixed-family note in the test).
            | StorageMsg::HistoryList { .. }
            | StorageMsg::HistoryOpensInWindow { .. }
            | StorageMsg::HistoryCommentsInWindow { .. }
            | StorageMsg::HistoryCountsByDay { .. }
            | StorageMsg::ReadingStateForVisit { .. }
            | StorageMsg::ReadingInputsForArtifact { .. }
            | StorageMsg::ReadingInputsForArtifacts { .. }
            | StorageMsg::HistoryDistinctUsers { .. }
            | StorageMsg::ReadingLatestForArtifact { .. }
            | StorageMsg::ReadingLatestForIds { .. }
            | StorageMsg::ReadingRollup { .. }
            | StorageMsg::ReadingRollupForIds { .. }
            | StorageMsg::HistoryWebVisits { .. }
            | StorageMsg::ReadingLastWebOpen { .. }
            | StorageMsg::ReadingLastWebsiteOpen { .. }
            | StorageMsg::ReadingPlaces { .. }
            | StorageMsg::ReadingLastSession { .. }
            | StorageMsg::FirstSeenForIds { .. }
            | StorageMsg::FirstSeenIsEmpty { .. }
            | StorageMsg::FirstSeenNewest { .. }
            | StorageMsg::EmbeddingModelGet { .. }
            | StorageMsg::EmbeddingModelCounts { .. }
            | StorageMsg::ListEntryUserOverridesForList { .. }
            // Shares / corkboard / pins / memory-link READS.
            | StorageMsg::SharesList { .. }
            | StorageMsg::SharesGet { .. }
            | StorageMsg::SharesGetByTarget { .. }
            | StorageMsg::CorkboardList { .. }
            | StorageMsg::CorkboardCount { .. }
            | StorageMsg::PinnedMemoriesSet { .. }
            | StorageMsg::MemoryLinksFor { .. }
            | StorageMsg::MemoryLinksAll { .. }
            | StorageMsg::MemoryLinksSeededHas { .. }
            | StorageMsg::MemoryVerdictsAll { .. }
            // Reading-list READS.
            | StorageMsg::ListGet { .. }
            | StorageMsg::ListsAll { .. }
            | StorageMsg::ListEntriesForList { .. }
            | StorageMsg::ListEntriesAll { .. }
            | StorageMsg::ListEntriesForArtifact { .. }
            // Sessions READS.
            | StorageMsg::SessionsList { .. }
            | StorageMsg::SessionsChain { .. }
            | StorageMsg::SessionsSegmentCounts { .. }
            | StorageMsg::SessionsChildrenPage { .. }
            | StorageMsg::SessionsChildrenCount { .. }
            | StorageMsg::SessionsRootOf { .. }
            | StorageMsg::SessionsIdsWithPrefix { .. }
            | StorageMsg::SessionsChildCounts { .. }
            | StorageMsg::SessionsFolders { .. }
            | StorageMsg::SessionsRecallCoverage { .. }
            | StorageMsg::SessionsProjectsStats { .. }
            | StorageMsg::SessionsProjectRows { .. }
            | StorageMsg::SessionsStartRows { .. }
            | StorageMsg::SessionsResearchRollup { .. }
            | StorageMsg::SessionsFunnelCounts { .. }
            | StorageMsg::SessionFilesInFolder { .. }
            | StorageMsg::SessionsGet { .. }
            | StorageMsg::SessionsGetMany { .. }
            | StorageMsg::SessionsGetByArtifactIds { .. }
            | StorageMsg::SessionsInScope { .. }
            | StorageMsg::SessionFilesForSession { .. }
            | StorageMsg::SessionFilesForArtifact { .. }
            | StorageMsg::SessionFilesChangedInKb { .. }
            | StorageMsg::SessionFilesPage { .. }
            | StorageMsg::SessionFilesForBasename { .. }
            | StorageMsg::SessionDecisionsForSession { .. }
            | StorageMsg::SessionDecisionsForSessions { .. }
            | StorageMsg::SessionCommitsForSession { .. }
            | StorageMsg::SessionCommitsForSessions { .. }
            | StorageMsg::SessionCommitsBySha { .. }
            | StorageMsg::SessionCommitsPage { .. }
            | StorageMsg::SessionsActiveSince { .. }
            | StorageMsg::SessionsUsageSince { .. }
            | StorageMsg::SessionsUsageMissing { .. }
            | StorageMsg::SessionsLinkRows { .. }
            | StorageMsg::SessionsSharedParts { .. }
            | StorageMsg::SessionsLinkNeighbours { .. }
            | StorageMsg::SessionsLinkCaptures { .. }
            | StorageMsg::SessionResearchForSession { .. }
            | StorageMsg::SessionResearchForSessions { .. }
            | StorageMsg::SessionResearchByJob { .. }
            // MI-W1.2/W1.3 — the memory-recall ledger's aggregate read.
            // `MemoryRecallsReplace` and `MemoryRecallsAppend` are
            // deliberately absent — both are writes (default-write is the
            // conservative call per SC4's own doc comment).
            | StorageMsg::MemoryRecallsCountsForIds { .. }
            | StorageMsg::MemoryRecallsWeeklyForIds { .. }
            | StorageMsg::MemoryRecallsForSession { .. }
            | StorageMsg::MemoryRecallsServedToSession { .. }
            // CT-B2 — the memory-side reverse read.
            | StorageMsg::MemoryRecallsForMemory { .. }
            // CT-F1 — the memory↔commit exact-id read. Its write sibling
            // (`MemoryCommitsReplace`) stays on the default WRITE lane.
            | StorageMsg::MemoryCommitsForMemory { .. }
            // Snapshot / kb_session READS.
            | StorageMsg::SnapshotLatestHash { .. }
            | StorageMsg::SnapshotList { .. }
            | StorageMsg::SnapshotRaw { .. }
            | StorageMsg::ListDocsWithKbSession { .. }
            // CT-A1 (U3 parse-back) — reverse-provenance READ.
            | StorageMsg::ListDocsWithKbSourceArtifact { .. }
    )
}

/// Whether `msg` does nothing but read lance and may therefore run beside other
/// reads ([`StorageActor::start_read`]). Everything listed here is answered by
/// [`serve_lance_read`].
///
/// Not here, though they read lance too: `RowKinds` and `MemoryCounts`, which
/// pair the rows with the index generation and so need the loop to stand still,
/// and every message that also touches sqlite or may write (`RelocateDocs`,
/// `DropKbData`, `SweepOrphans`, `EnsureFtsIndex`).
fn is_lance_read(msg: &StorageMsg) -> bool {
    #[cfg(test)]
    {
        if matches!(msg, StorageMsg::ReadForTest { .. }) {
            return true;
        }
    }
    matches!(
        msg,
        StorageMsg::Bm25Query { .. }
            | StorageMsg::BoundaryCandidates { .. }
            | StorageMsg::RowsWithWord { .. }
            | StorageMsg::VectorQuery { .. }
            | StorageMsg::HybridQuery { .. }
            | StorageMsg::RankedAmong { .. }
            | StorageMsg::RecallRows { .. }
            | StorageMsg::ChunkVectorQuery { .. }
            | StorageMsg::CountRows { .. }
            | StorageMsg::ListDocs { .. }
            | StorageMsg::ListDocsWithAtlas { .. }
            | StorageMsg::ListNotes { .. }
            | StorageMsg::ListDocsByCategory { .. }
            | StorageMsg::ListNewestByCategory { .. }
            | StorageMsg::ListDocsByPathSuffix { .. }
            | StorageMsg::ListDocsByPathPrefix { .. }
            | StorageMsg::ListDocsWithKbSession { .. }
            | StorageMsg::ListDocsWithKbSourceArtifact { .. }
            | StorageMsg::ListLinkNames { .. }
            | StorageMsg::ListSupersedeTargets { .. }
            | StorageMsg::ListContentHashes { .. }
            | StorageMsg::ListFirstSeenSeedRows { .. }
            | StorageMsg::ListReconcileRows { .. }
            | StorageMsg::ListEmbeddings { .. }
            | StorageMsg::ListChunksForDoc { .. }
            | StorageMsg::GetById { .. }
            | StorageMsg::GetByIds { .. }
            | StorageMsg::GetBodiesByIds { .. }
            | StorageMsg::GetBySourcePath { .. }
            | StorageMsg::GetBySourcePaths { .. }
            | StorageMsg::LineageById { .. }
            | StorageMsg::FindSupersededBy { .. }
            | StorageMsg::EmbeddingById { .. }
            | StorageMsg::EmbeddingsByIds { .. }
            | StorageMsg::PromptById { .. }
            | StorageMsg::KbSessionDocCounts { .. }
    )
}

/// Whether `msg` is a read that never looks at a lance row, so that it may be
/// answered while documents are being stored ([`StorageActor::store_docs`]).
///
/// The answer is the one it would have had just before that write, and the read
/// lane may run ahead of a waiting write anyway ([`is_read_lane`]). The caller
/// of the write has no reply yet, so nobody can ask for a row they know is in.
fn is_sqlite_read(msg: &StorageMsg) -> bool {
    is_read_lane(msg)
        && !is_lance_read(msg)
        // Read-lane messages the loop answers from lance itself.
        && !matches!(
            msg,
            StorageMsg::RowKinds { .. }
                | StorageMsg::MemoryCounts { .. }
                | StorageMsg::DatasetStats { .. }
                | StorageMsg::EnsureFtsIndex { .. }
        )
}

/// Whether `msg`, handled on the loop, may change a document row: which rows
/// there are, or a column [`StorageHandle::docs_in_folder`] answers. Every lance
/// write counts unless it is named here, so a new one is on the safe side.
///
/// A document upsert is not on the loop: [`StorageActor::store_docs`] counts it
/// when it is done.
fn writes_doc_rows(msg: &StorageMsg) -> bool {
    StorageActor::defers_during_maintenance(msg)
        && !matches!(
            msg,
            StorageMsg::UpsertDoc { .. }
                | StorageMsg::UpsertDocs { .. }
                // Passages, map coordinates, vectors, and the same rows in
                // other files.
                | StorageMsg::UpsertChunks { .. }
                | StorageMsg::UpdateAtlas { .. }
                | StorageMsg::ClearEmbeddings { .. }
                | StorageMsg::CompactAll { .. }
                | StorageMsg::CompactAllWithRetention { .. }
        )
}

/// Whether `msg` may change `doc_first_seen`: a document that arrives, moves or
/// goes away. Not covered by the index generation, because a document's arrival
/// is recorded after its row is stored.
fn writes_first_seen(msg: &StorageMsg) -> bool {
    matches!(
        msg,
        StorageMsg::FirstSeenInsertIgnore { .. }
            | StorageMsg::FirstSeenSeed { .. }
            | StorageMsg::CascadeDeleteDoc { .. }
            | StorageMsg::RelocateDocs { .. }
            | StorageMsg::SweepOrphans { .. }
            | StorageMsg::DropKbData { .. }
    )
}

/// Answer one [`is_lance_read`] message. Never touches sqlite and never bumps
/// the index generation.
async fn serve_lance_read(storage: &Storage, msg: StorageMsg) {
    match msg {
        StorageMsg::Bm25Query {
            q,
            limit,
            typo_tolerance,
            rows,
            reply,
        } => {
            let _ = reply.send(storage.bm25_query_in(&q, limit, typo_tolerance, rows).await);
        }
        StorageMsg::BoundaryCandidates { q, limit, reply } => {
            let _ = reply.send(storage.boundary_candidates(&q, limit).await);
        }
        StorageMsg::RowsWithWord { ask, reply } => {
            let _ = reply.send(storage.rows_with_word(&ask).await);
        }
        StorageMsg::VectorQuery {
            query_vec,
            limit,
            rows,
            reply,
        } => {
            let _ = reply.send(storage.vector_query_in(&query_vec, limit, rows).await);
        }
        StorageMsg::HybridQuery {
            q,
            query_vec,
            limit,
            rows,
            reply,
        } => {
            let _ = reply.send(storage.hybrid_query_in(&q, &query_vec, limit, rows).await);
        }
        StorageMsg::RankedAmong {
            q,
            query_vec,
            limit,
            rows,
            ids,
            reply,
        } => {
            let found = storage.ranked_among(&q, query_vec.as_deref(), limit, rows, &ids);
            let _ = reply.send(found.await);
        }
        StorageMsg::RecallRows {
            query,
            limit,
            filter,
            reply,
        } => {
            let _ = reply.send(storage.recall_rows(&query, limit, &filter).await);
        }
        StorageMsg::ChunkVectorQuery {
            query_vec,
            over_fetch,
            limit,
            reply,
        } => {
            let _ = reply.send(
                storage
                    .chunk_vector_query(&query_vec, over_fetch, limit)
                    .await,
            );
        }
        StorageMsg::CountRows { reply } => {
            let _ = reply.send(storage.count_rows().await);
        }
        StorageMsg::ListDocs { limit, rows, reply } => {
            let _ = reply.send(storage.list_docs_in(limit, rows).await);
        }
        StorageMsg::ListDocsWithAtlas { limit, reply } => {
            let _ = reply.send(storage.list_docs_with_atlas(limit).await);
        }
        StorageMsg::ListNotes { limit, reply } => {
            let _ = reply.send(storage.list_notes(limit).await);
        }
        StorageMsg::ListDocsByCategory {
            category,
            limit,
            reply,
        } => {
            let _ = reply.send(storage.list_docs_by_category(&category, limit).await);
        }
        StorageMsg::ListNewestByCategory {
            category,
            cap,
            reply,
        } => {
            let _ = reply.send(storage.list_newest_by_category(&category, cap).await);
        }
        StorageMsg::ListDocsByPathSuffix { suffix, reply } => {
            let _ = reply.send(storage.list_docs_by_path_suffix(&suffix).await);
        }
        StorageMsg::ListDocsByPathPrefix { dir, reply } => {
            let _ = reply.send(storage.list_docs_by_path_prefix(&dir).await);
        }
        StorageMsg::ListDocsWithKbSession {
            session_id,
            limit,
            reply,
        } => {
            let _ = reply.send(storage.list_docs_with_kb_session(&session_id, limit).await);
        }
        StorageMsg::ListDocsWithKbSourceArtifact {
            source_kb,
            source_artifact,
            limit,
            reply,
        } => {
            let _ = reply.send(
                storage
                    .list_docs_with_kb_source_artifact(&source_kb, &source_artifact, limit)
                    .await,
            );
        }
        StorageMsg::ListLinkNames { reply } => {
            let _ = reply.send(storage.list_link_names().await);
        }
        StorageMsg::ListSupersedeTargets { reply } => {
            let _ = reply.send(storage.list_supersede_targets().await);
        }
        StorageMsg::ListContentHashes { reply } => {
            let _ = reply.send(storage.list_content_hashes().await);
        }
        StorageMsg::ListFirstSeenSeedRows { reply } => {
            let _ = reply.send(storage.list_first_seen_seed_rows().await);
        }
        StorageMsg::ListReconcileRows { reply } => {
            let _ = reply.send(storage.list_reconcile_rows().await);
        }
        StorageMsg::ListEmbeddings { reply } => {
            let _ = reply.send(storage.list_embeddings().await);
        }
        StorageMsg::ListChunksForDoc { doc_id, reply } => {
            let _ = reply.send(storage.list_chunks_for_doc(&doc_id).await);
        }
        StorageMsg::GetById { id, reply } => {
            let _ = reply.send(storage.get_by_id(&id).await);
        }
        StorageMsg::GetByIds { ids, reply } => {
            let _ = reply.send(storage.get_by_ids(&ids).await);
        }
        StorageMsg::GetBodiesByIds { ids, reply } => {
            let _ = reply.send(storage.get_bodies_by_ids(&ids).await);
        }
        StorageMsg::GetBySourcePath { path, reply } => {
            let _ = reply.send(storage.get_by_source_path(&path).await);
        }
        StorageMsg::GetBySourcePaths { paths, reply } => {
            let _ = reply.send(storage.get_by_source_paths(&paths).await);
        }
        StorageMsg::LineageById { id, reply } => {
            let _ = reply.send(storage.lineage_by_id(&id).await);
        }
        StorageMsg::FindSupersededBy { target_id, reply } => {
            let _ = reply.send(storage.find_superseded_by(&target_id).await);
        }
        StorageMsg::EmbeddingById { id, reply } => {
            let _ = reply.send(storage.embedding_by_id(&id).await);
        }
        StorageMsg::EmbeddingsByIds { ids, reply } => {
            let _ = reply.send(storage.embeddings_by_ids(&ids).await);
        }
        StorageMsg::PromptById { id, reply } => {
            let _ = reply.send(storage.prompt_by_id(&id).await);
        }
        StorageMsg::KbSessionDocCounts { reply } => {
            let _ = reply.send(storage.kb_session_doc_counts().await);
        }
        #[cfg(test)]
        StorageMsg::ReadForTest { work, reply } => {
            work.await;
            let _ = reply.send(Ok(()));
        }
        _ => unreachable!("is_lance_read admits only the messages above"),
    }
}

/// What metrics record about a message: its class, how long it queued, and when
/// its handler started. `None` while metrics are off.
type Timing = Option<(StorageKind, u64, Instant)>;

/// Taken before dispatch, so a message that panics is still timed.
fn start_timing(metrics: &PipelineMetrics, stamped: &Stamped) -> Timing {
    stamped.note_wait();
    metrics.is_enabled().then(|| {
        (
            StorageKind::from_msg(&stamped.msg),
            stamped.enqueued.elapsed().as_millis() as u64,
            Instant::now(),
        )
    })
}

/// Record a handled message, and log the panic its handler ended with, if any.
fn finish_handled(
    metrics: &PipelineMetrics,
    timing: Timing,
    outcome: std::result::Result<(), Box<dyn std::any::Any + Send>>,
) {
    if let Some((kind, queue_wait_ms, started)) = timing {
        let handler_ms = started.elapsed().as_millis() as u64;
        metrics.observe_storage(kind, queue_wait_ms, handler_ms);
    }
    if let Err(payload) = outcome {
        let detail = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("<non-string panic payload>");
        tracing::error!(
            panic = %detail,
            "storage actor handler panicked; the in-flight caller got a \
             reply-lost error and the actor survived to serve the next message",
        );
    }
}

/// SC4 — the outcome of a biased two-lane pull in [`StorageActor::next_from_lanes`].
enum Picked {
    Read(Option<Stamped>),
    Write(Option<Stamped>),
}

/// Channel envelope: a message plus the instant it was enqueued, so the actor
/// can measure per-message queue-wait time for [`PipelineMetrics`]. The stamp
/// is taken unconditionally at send (≈20ns); the observe is gated on the
/// metrics being enabled, in `run()`.
struct Stamped {
    enqueued: Instant,
    /// The sender's tally, when it keeps one.
    tally: Option<Arc<QueueWait>>,
    msg: StorageMsg,
}

impl Stamped {
    fn new(msg: StorageMsg) -> Self {
        Self {
            enqueued: Instant::now(),
            tally: QueueWait::current(),
            msg,
        }
    }

    /// The wait is over: tell the sender's tally. Called before the message is
    /// answered, so the sender finds the time there.
    fn note_wait(&self) {
        if let Some(tally) = &self.tally {
            tally.add(self.enqueued.elapsed());
        }
    }
}

/// Timing of the last successful compaction on this actor.
/// `None` until the first `CompactAll` / `CompactAllWithRetention` returns `Ok`.
#[derive(Debug, Clone, Copy)]
pub struct LastCompact {
    /// Wall time of the optimize itself, not queue wait.
    pub duration: Duration,
    /// When that pass finished.
    pub ended: Instant,
}

/// When the next background index update is due. Pure bookkeeping over the
/// instants it is handed; the actor loop owns the waiting.
struct IndexSchedule {
    settle: Duration,
    /// [`Storage::index_writes`] when last looked at.
    seen: u64,
    /// First write the next update will cover. `None` = nothing to do.
    behind_since: Option<Instant>,
    last_write: Instant,
    /// Set after a failed or refused pass.
    not_before: Option<Instant>,
}

impl IndexSchedule {
    fn new(settle: Duration, now: Instant) -> Self {
        Self {
            settle,
            seen: 0,
            behind_since: None,
            last_write: now,
            not_before: None,
        }
    }

    /// Note the writes that happened since the last call.
    fn observe(&mut self, writes: u64, now: Instant) {
        if writes != self.seen {
            self.seen = writes;
            self.last_write = now;
            self.behind_since = self.behind_since.or(Some(now));
        }
    }

    /// `held_for` is [`Storage::index_update_wait`]: `None` while no index is
    /// behind, otherwise how long the configured spacing still applies.
    fn due(&self, held_for: Option<Duration>, now: Instant) -> Option<Instant> {
        let since = self.behind_since?;
        let settled = (self.last_write + self.settle).min(since + self.settle * INDEX_SETTLE_MAX);
        let due = settled.max(now + held_for?);
        Some(self.not_before.map_or(due, |at| due.max(at)))
    }

    /// Start over after a pass. `still_behind` covers an index whose spacing
    /// held it back while another one was updated.
    fn finished(&mut self, still_behind: bool, retry_after: Option<Duration>, now: Instant) {
        self.behind_since = still_behind.then_some(now);
        self.last_write = now;
        self.not_before = retry_after.map(|after| now + after);
    }
}

/// When this corpus's old versions are removed next.
///
/// A compaction removes them as well, but it only comes when fragments pile up.
/// Where the same few documents are edited, each edit replaces the fragment of
/// the one before, so the count stays low and every version would be kept until
/// the next start.
struct PruneSchedule {
    due: Instant,
    every: Duration,
    /// Versions younger than this stay.
    keep_minutes: i64,
}

impl PruneSchedule {
    fn new(now: Instant) -> Self {
        Self {
            due: now + PRUNE_EVERY,
            every: PRUNE_EVERY,
            keep_minutes: Storage::PRUNE_RETENTION_MINUTES,
        }
    }

    fn done(&mut self, now: Instant) {
        self.due = now + self.every;
    }
}

/// Test-only witness for the off-loop maintenance spawns. Not a lock:
/// production does not carry one. `enter_guard` counts how many passes are
/// inside the lance call at once; the live tests assert the peak stays 1.
/// The guard drops when the lance call returns, before the task ends — the
/// end of the task is what lets `run` start the next pass.
#[cfg(test)]
struct CompactOverlap {
    in_flight: AtomicU64,
    max_in_flight: AtomicU64,
}

#[cfg(test)]
struct CompactOverlapGuard(Arc<CompactOverlap>);

#[cfg(test)]
impl Drop for CompactOverlapGuard {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
impl CompactOverlap {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            in_flight: AtomicU64::new(0),
            max_in_flight: AtomicU64::new(0),
        })
    }

    fn enter_guard(self: &Arc<Self>) -> CompactOverlapGuard {
        let now = self.in_flight.fetch_add(1, Ordering::AcqRel) + 1;
        self.max_in_flight.fetch_max(now, Ordering::AcqRel);
        CompactOverlapGuard(Arc::clone(self))
    }

    fn max_in_flight(&self) -> u64 {
        self.max_in_flight.load(Ordering::Acquire)
    }
}

/// What a message reads, coarse enough to count storage work by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageClass {
    /// A ranked query: BM25, boundary, vector, hybrid or passage-vector.
    Ranked,
    /// The reads that only ever accompany a ranked query.
    RankedSupport,
    /// The `sessions*` / `session_*` tables or the recall ledger.
    SessionTables,
    /// A listing of the whole corpus.
    Listing,
    /// The rows under one folder ([`StorageHandle::docs_in_folder`]).
    FolderListing,
    /// A [`StorageHandle::row_kinds`] miss.
    RowKinds,
    CodeRefs,
    /// The periodic reconcile: its listing and the orphan sweep.
    Upkeep,
    Other,
}

impl MessageClass {
    fn of(msg: &StorageMsg) -> Self {
        match msg {
            StorageMsg::RecallRows {
                query: RecallQuery::Newest,
                ..
            } => Self::Listing,
            StorageMsg::Bm25Query { .. }
            | StorageMsg::BoundaryCandidates { .. }
            | StorageMsg::RowsWithWord { .. }
            | StorageMsg::VectorQuery { .. }
            | StorageMsg::HybridQuery { .. }
            | StorageMsg::RankedAmong { .. }
            | StorageMsg::RecallRows { .. }
            | StorageMsg::ChunkVectorQuery { .. } => Self::Ranked,
            StorageMsg::EnsureFtsIndex { .. }
            | StorageMsg::EnsureVectorIndex { .. }
            | StorageMsg::EnsureChunkVectorIndex { .. }
            | StorageMsg::ListSupersedeTargets { .. }
            | StorageMsg::PinnedMemoriesSet { .. }
            | StorageMsg::MemoryLinksAll { .. }
            | StorageMsg::MemoryVerdictsAll { .. } => Self::RankedSupport,
            StorageMsg::SessionsList { .. }
            | StorageMsg::SessionsChain { .. }
            | StorageMsg::SessionsSegmentCounts { .. }
            | StorageMsg::SessionsChildrenPage { .. }
            | StorageMsg::SessionsChildrenCount { .. }
            | StorageMsg::SessionsChildrenIds { .. }
            | StorageMsg::SessionsRootOf { .. }
            | StorageMsg::SessionsIdsWithPrefix { .. }
            | StorageMsg::SessionsChildCounts { .. }
            | StorageMsg::SessionsFolders { .. }
            | StorageMsg::SessionsRecallCoverage { .. }
            | StorageMsg::SessionsProjectsStats { .. }
            | StorageMsg::SessionsProjectRows { .. }
            | StorageMsg::SessionsStartRows { .. }
            | StorageMsg::SessionsResearchRollup { .. }
            | StorageMsg::SessionsFunnelCounts { .. }
            | StorageMsg::SessionFilesInFolder { .. }
            | StorageMsg::SessionsGet { .. }
            | StorageMsg::SessionsGetMany { .. }
            | StorageMsg::SessionsGetByArtifactIds { .. }
            | StorageMsg::SessionsInScope { .. }
            | StorageMsg::SessionFilesForSession { .. }
            | StorageMsg::SessionFilesForArtifact { .. }
            | StorageMsg::SessionFilesChangedInKb { .. }
            | StorageMsg::SessionFilesPage { .. }
            | StorageMsg::SessionFilesForBasename { .. }
            | StorageMsg::SessionDecisionsForSession { .. }
            | StorageMsg::SessionDecisionsForSessions { .. }
            | StorageMsg::SessionCommitsForSession { .. }
            | StorageMsg::SessionCommitsForSessions { .. }
            | StorageMsg::SessionCommitsBySha { .. }
            | StorageMsg::SessionCommitsPage { .. }
            | StorageMsg::SessionResearchForSession { .. }
            | StorageMsg::SessionResearchForSessions { .. }
            | StorageMsg::SessionResearchByJob { .. }
            | StorageMsg::SessionsActiveSince { .. }
            | StorageMsg::SessionsUsageSince { .. }
            | StorageMsg::SessionsUsageMissing { .. }
            | StorageMsg::SessionsLinkRows { .. }
            | StorageMsg::SessionsSharedParts { .. }
            | StorageMsg::SessionsLinkNeighbours { .. }
            | StorageMsg::SessionsLinkCaptures { .. }
            | StorageMsg::MemoryRecallsCountsForIds { .. }
            | StorageMsg::MemoryRecallsWeeklyForIds { .. }
            | StorageMsg::MemoryRecallsServedToSession { .. }
            | StorageMsg::MemoryRecallsForSession { .. }
            | StorageMsg::MemoryRecallsForMemory { .. } => Self::SessionTables,
            StorageMsg::ListDocs { .. }
            | StorageMsg::ListDocsWithAtlas { .. }
            | StorageMsg::ListLinkNames { .. } => Self::Listing,
            StorageMsg::ListDocsByPathPrefix { .. } => Self::FolderListing,
            StorageMsg::ListReconcileRows { .. } | StorageMsg::SweepOrphans { .. } => Self::Upkeep,
            StorageMsg::RowKinds { .. } => Self::RowKinds,
            StorageMsg::CodeRefsOf { .. } | StorageMsg::CodeRefsOfMany { .. } => Self::CodeRefs,
            _ => Self::Other,
        }
    }
}

/// Records the class of every message one corpus's handles send, so a test can
/// pin how much storage work a route does. Production attaches none.
#[derive(Default)]
pub struct MessageTap {
    seen: Mutex<Vec<MessageClass>>,
    index_updates: AtomicU64,
}

/// Taps waiting for the actor that opens their database.
static MESSAGE_TAPS: Mutex<BTreeMap<PathBuf, Arc<MessageTap>>> = Mutex::new(BTreeMap::new());

impl MessageTap {
    /// Tap the actor that opens `sqlite_path`. Call before it is spawned.
    pub fn attach(sqlite_path: &Path) -> Arc<Self> {
        let tap = Arc::new(Self::default());
        MESSAGE_TAPS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(sqlite_path.to_path_buf(), Arc::clone(&tap));
        tap
    }

    /// The classes sent since the last call, in send order.
    pub fn take(&self) -> Vec<MessageClass> {
        std::mem::take(&mut *self.seen.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Background index passes the actor finished
    /// ([`StorageHandle::index_update_count`]): a test that compares scores
    /// waits for the first one, since BM25 depends on what is indexed.
    pub fn index_updates(&self) -> u64 {
        self.index_updates.load(Ordering::Acquire)
    }

    fn record(&self, msg: &StorageMsg) {
        self.seen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(MessageClass::of(msg));
    }
}

/// Documents per origin session id
/// ([`StorageHandle::memory_counts_by_session`]).
type SessionCounts = HashMap<String, u64>;

/// The last [`StorageHandle::docs_in_folder`] read.
struct FolderRows {
    /// [`StorageHandle::doc_writes`] before the read.
    writes: u64,
    dir: String,
    rows: Arc<Vec<DocSummary>>,
}

/// Small facts about one corpus that a handle answers without a message, so a
/// request can leave out a corpus that has nothing to say. Shared by the actor
/// and every handle.
#[derive(Default)]
struct CorpusFacts {
    /// The last [`RowKinds`] read and the index generation it holds for.
    row_kinds: Mutex<Option<(u64, RowKinds)>>,
    /// The last [`StorageHandle::memory_counts_by_session`] read and the index
    /// generation it holds for.
    memory_counts: Mutex<Option<(u64, Arc<SessionCounts>)>>,
    /// The last [`StorageHandle::count_rows`] read and an index generation it
    /// holds for.
    row_count: Mutex<Option<(u64, u64)>>,
    /// The last [`StorageHandle::newest_doc_at`] read and a
    /// [`StorageHandle::first_seen_writes`] number it holds for.
    newest_doc_at: Mutex<Option<(u64, Option<i64>)>>,
    /// See [`StorageHandle::first_seen_writes`].
    first_seen_writes: AtomicU64,
    /// See [`StorageHandle::has_session_rows`]. Only ever set, never cleared.
    has_session_rows: AtomicBool,
    /// See [`StorageHandle::session_epoch`].
    session_epoch: AtomicU64,
    /// The last [`StorageHandle::session_projects`] read and a session epoch
    /// it holds for.
    session_projects: Mutex<Option<(u64, Arc<CorpusProjects>)>>,
    /// The last [`StorageHandle::session_starts`] read and a session epoch it
    /// holds for.
    session_starts: Mutex<Option<(u64, Arc<Vec<StartRow>>)>>,
    /// See [`StorageHandle::doc_writes`].
    doc_writes: AtomicU64,
    folder_rows: Mutex<Option<FolderRows>>,
    tap: Option<Arc<MessageTap>>,
}

impl CorpusFacts {
    /// Note what `msg` is about to change. Runs BEFORE the message is handled:
    /// the loop takes no other message until a write listed here is done, so a
    /// read sent by a caller that already sees the new value is answered after
    /// the write. A document upsert is answered beside reads
    /// ([`StorageActor::store_docs`]), so nothing may be noted for one.
    fn note_write(&self, msg: &StorageMsg) {
        if writes_doc_rows(msg) {
            self.doc_writes.fetch_add(1, Ordering::Release);
        }
        if writes_first_seen(msg) {
            self.first_seen_writes.fetch_add(1, Ordering::Release);
        }
        match msg {
            StorageMsg::SessionsUpsert { .. } => {
                self.has_session_rows.store(true, Ordering::Release);
                self.session_epoch.fetch_add(1, Ordering::Release);
            }
            StorageMsg::MemoryRecallsReplace { .. } | StorageMsg::MemoryRecallsAppend { .. } => {
                self.has_session_rows.store(true, Ordering::Release);
            }
            StorageMsg::SessionsDelete { .. }
            | StorageMsg::SessionsBackfillTree { .. }
            | StorageMsg::SessionsBackfillProjectKey { .. }
            | StorageMsg::CascadeDeleteDoc { .. }
            | StorageMsg::RelocateDocs { .. }
            | StorageMsg::SweepOrphans { .. }
            | StorageMsg::DropKbData { .. } => {
                self.session_epoch.fetch_add(1, Ordering::Release);
            }
            _ => {}
        }
    }
}

/// Cheap-clone handle. Senders are Arc-cloneable; the path is for read-side
/// consumers that want to open their own lance connection (v0.1+).
#[derive(Clone)]
pub struct StorageHandle {
    /// SC4 — read-class lane (searches/gets/lists/counts). Drained with
    /// priority by the actor loop so a foreground read never parks behind a
    /// bulk-ingest write backlog. Routing is by [`is_read_lane`].
    read_tx: mpsc::Sender<Stamped>,
    /// SC4 — write-class lane (mutations, enrichment/history/reading writes,
    /// admin/meta, compaction, shutdown, and anything unsure). This is the
    /// back-pressure surface the indexer's ingest relies on (invariant #17).
    write_tx: mpsc::Sender<Stamped>,
    /// P1 — index-generation counter, shared with the owning actor. The
    /// actor bumps it on every mutation that changes what `list_docs` /
    /// `edge_counts` return (upsert, delete, edge-record, drop); read-side
    /// callers use it as a cheap cache key for the gallery row-set memo.
    /// A plain atomic load — no actor round-trip — so the hot read path is
    /// free even while the actor is saturated.
    generation: Arc<AtomicU64>,
    /// Last successful compact, shared with the actor so the off-loop
    /// optimize task can record it and callers can read it without a
    /// round-trip (kb-server's 10× re-compact backoff).
    last_compact: Arc<Mutex<Option<LastCompact>>>,
    /// Background index passes finished, shared with the actor.
    index_updates: Arc<AtomicU64>,
    /// See [`CorpusFacts`].
    facts: Arc<CorpusFacts>,
    /// Test-only peak concurrent maintenance passes. Absent in production:
    /// the actor loop already serialises them.
    #[cfg(test)]
    compact_overlap: Arc<CompactOverlap>,
}

impl StorageHandle {
    /// N8: approximate queue depth — how many messages are pending in
    /// the WRITE lane. The actor processes one msg at a time so this is
    /// the back-pressure signal: a non-zero value means writers are
    /// queuing faster than the actor drains. Capacity is
    /// `CHANNEL_CAPACITY` so depth / capacity is the load fraction.
    /// SC4 — the read lane is deliberately excluded: reads are drained with
    /// priority and clear near-instantly, so the ingest back-pressure gauge
    /// this feeds must reflect the write lane (where a backlog actually
    /// builds), matching N8's "writers are queuing" semantics.
    pub fn queue_depth(&self) -> usize {
        CHANNEL_CAPACITY.saturating_sub(self.write_tx.capacity())
    }

    /// N8: maximum queue depth (channel capacity). Pair with
    /// `queue_depth()` for the gauge ratio.
    pub fn queue_capacity() -> usize {
        CHANNEL_CAPACITY
    }

    /// P1 — the current index generation. Bumps whenever the lance
    /// row-set or the edges table changes; a stable value across two
    /// reads means a cached gallery snapshot taken at the first read is
    /// still valid. Acquire-ordered against the actor's release bumps.
    pub fn index_generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// Last successful compaction on this actor, if any. Sync load — the
    /// auto-compact ticker reads this before enqueueing another pass.
    pub fn last_compact(&self) -> Option<LastCompact> {
        *self.last_compact.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Background search index passes this actor has finished, for
    /// observability and tests.
    pub fn index_update_count(&self) -> u64 {
        self.index_updates.load(Ordering::Acquire)
    }

    /// Which row kinds this corpus holds. Cached against the index generation,
    /// so it costs a message only on the first read after a row-set change,
    /// and a row written before the call is always seen.
    pub async fn row_kinds(&self) -> Result<RowKinds> {
        let now = self.index_generation();
        let cached = *self
            .facts
            .row_kinds
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((generation, kinds)) = cached {
            if generation == now {
                return Ok(kinds);
            }
        }
        let read = self
            .send_and_await(|reply| StorageMsg::RowKinds { reply })
            .await?;
        *self
            .facts
            .row_kinds
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(read);
        Ok(read.1)
    }

    /// How many documents name each session as their origin, transcripts not
    /// counted (see [`Storage::memory_counts_by_session`]). Cached against the
    /// index generation like [`Self::row_kinds`], so a page of sessions looks
    /// its ids up here instead of scanning the corpus. A session no document
    /// names is absent.
    pub async fn memory_counts_by_session(&self) -> Result<Arc<HashMap<String, u64>>> {
        let now = self.index_generation();
        let cached = self
            .facts
            .memory_counts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some((generation, counts)) = cached {
            if generation == now {
                return Ok(counts);
            }
        }
        let (generation, counts) = self
            .send_and_await(|reply| StorageMsg::MemoryCounts { reply })
            .await?;
        let counts = Arc::new(counts);
        *self
            .facts
            .memory_counts
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some((generation, Arc::clone(&counts)));
        Ok(counts)
    }

    /// Whether a session-table read could return anything here: the corpus held
    /// a captured session or a recall-ledger row when it was opened, or was sent
    /// one since. Sync load. A row another process writes while the actor runs
    /// is noticed at the next open.
    pub fn has_session_rows(&self) -> bool {
        self.facts.has_session_rows.load(Ordering::Acquire)
    }

    /// Advances before every write that can change where a session's captures
    /// are. Equal across two reads means what the first one located still
    /// holds.
    pub fn session_epoch(&self) -> u64 {
        self.facts.session_epoch.load(Ordering::Acquire)
    }

    /// What the captures of this corpus say about slugs, for
    /// [`crate::sessions::ProjectRule`]. Kept until a session is written, so
    /// a list asks for it once and not once for each row, and a corpus at rest
    /// is not asked at all.
    pub async fn session_projects(&self) -> Result<Arc<CorpusProjects>> {
        let now = self.session_epoch();
        let kept = self
            .facts
            .session_projects
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some((epoch, known)) = kept {
            if epoch == now {
                return Ok(known);
            }
        }
        let rows = self
            .send_and_await(|reply| StorageMsg::SessionsProjectRows { reply })
            .await?;
        let known = Arc::new(CorpusProjects::from_rows(rows));
        *self
            .facts
            .session_projects
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some((now, Arc::clone(&known)));
        Ok(known)
    }

    /// The last [`Self::session_projects`] read, however old, for a caller that
    /// cannot wait. `None` until there was one.
    pub fn session_projects_seen(&self) -> Option<Arc<CorpusProjects>> {
        let kept = self
            .facts
            .session_projects
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        kept.as_ref().map(|(_, known)| Arc::clone(known))
    }

    /// The sessions a person was at, for [`crate::sessions::starts`]. Kept
    /// until a session is written, so opening the launcher reads nothing.
    pub async fn session_starts(&self) -> Result<Arc<Vec<StartRow>>> {
        let now = self.session_epoch();
        let kept = self
            .facts
            .session_starts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some((epoch, rows)) = kept {
            if epoch == now {
                return Ok(rows);
            }
        }
        let rows = self
            .send_and_await(|reply| StorageMsg::SessionsStartRows { reply })
            .await?;
        let rows = Arc::new(rows);
        *self
            .facts
            .session_starts
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some((now, Arc::clone(&rows)));
        Ok(rows)
    }

    /// Peak maintenance passes inside the off-loop spawn at once. `1` after
    /// two requests means they did not overlap. Test-only.
    #[cfg(test)]
    fn compact_max_in_flight(&self) -> u64 {
        self.compact_overlap.max_in_flight()
    }
}

/// The actor itself. Owns one `Storage` (lance) + one `Db` (sqlite).
/// The `Storage` sits behind an `Arc` so a spawned task can borrow it: a
/// maintenance pass, or a lance read. The pass is the only lance mutation off
/// the actor loop, and it is exclusive: `run` awaits it and parks every other
/// mutation (module doc). Reads are not parked.
pub struct StorageActor {
    storage: Arc<Storage>,
    db: Db,
    /// Lance reads handed to a task and not known to have finished.
    reads: JoinSet<()>,
    /// See [`READ_PERMITS`].
    read_permits: Arc<Semaphore>,
    /// SC4 — priority read lane (see [`StorageHandle::read_tx`]).
    read_rx: mpsc::Receiver<Stamped>,
    /// SC4 — write lane (see [`StorageHandle::write_tx`]).
    write_rx: mpsc::Receiver<Stamped>,
    /// P1 — shared with every [`StorageHandle`] clone (see its doc).
    /// Bumped in `handle` on row-set / edge mutations via
    /// [`StorageActor::bump_generation`].
    generation: Arc<AtomicU64>,
    /// TM-track — daemon-wide pipeline metrics. The actor records
    /// per-`StorageKind` queue-wait + handler time in `run()` when enabled.
    metrics: Arc<PipelineMetrics>,
    /// See [`StorageHandle::last_compact`].
    last_compact: Arc<Mutex<Option<LastCompact>>>,
    /// `None` = this actor never updates indexes on its own (see [`Self::spawn`]).
    index_schedule: Option<IndexSchedule>,
    /// `None` = only a compaction removes old versions, as above.
    prune: Option<PruneSchedule>,
    /// See [`StorageHandle::index_update_count`].
    index_updates: Arc<AtomicU64>,
    /// See [`CorpusFacts`].
    facts: Arc<CorpusFacts>,
    /// See [`CompactOverlap`]. Test-only.
    #[cfg(test)]
    compact_overlap: Arc<CompactOverlap>,
}

impl StorageActor {
    /// Open both backends and spawn the actor task. Returns the handle.
    ///
    /// `config_dim` is the dim the kb's configured `embedding_model`
    /// resolves to (via `kb_core::embed::model_info(name).dim as i32`).
    /// Forwarded to `Storage::open` for the dim-mismatch guard — see
    /// that fn's doc for the policy.
    ///
    /// Runs no background index update: its callers (tests, one-shot tools)
    /// are gone before one would pay off, and searches are correct without.
    pub async fn spawn(
        lance_path: PathBuf,
        sqlite_path: PathBuf,
        config_dim: Option<i32>,
    ) -> Result<StorageHandle> {
        Self::spawn_inner(
            lance_path,
            sqlite_path,
            config_dim,
            Arc::new(PipelineMetrics::disabled()),
            // Back-compat shim (tests + tools): pre-knob lance behavior, same
            // as `Storage::open`. The daemon passes its resolved `[storage]`
            // options through `spawn_with_metrics` directly.
            crate::storage::lance::LanceOptions::unbounded(),
            None,
        )
        .await
    }

    /// Like [`spawn`](Self::spawn) but wires a shared [`PipelineMetrics`] so
    /// the actor records per-`StorageKind` queue-wait + handler time
    /// (TM-track), and takes the daemon's resolved lance tuning (`[storage]`
    /// in kb.toml → `Storage::open_with_options`). `spawn` is the back-compat
    /// shim (disabled metrics + unbounded lance options) used by tests +
    /// tools that don't surface metrics; `bring_up_kb` calls this with the
    /// daemon's real metrics Arc + resolved options. Keeps the search indexes
    /// up to date in the background and removes old versions.
    pub async fn spawn_with_metrics(
        lance_path: PathBuf,
        sqlite_path: PathBuf,
        config_dim: Option<i32>,
        metrics: Arc<PipelineMetrics>,
        lance_options: crate::storage::lance::LanceOptions,
    ) -> Result<StorageHandle> {
        Self::spawn_inner(
            lance_path,
            sqlite_path,
            config_dim,
            metrics,
            lance_options,
            Some(INDEX_SETTLE),
        )
        .await
    }

    async fn spawn_inner(
        lance_path: PathBuf,
        sqlite_path: PathBuf,
        config_dim: Option<i32>,
        metrics: Arc<PipelineMetrics>,
        lance_options: crate::storage::lance::LanceOptions,
        index_settle: Option<Duration>,
    ) -> Result<StorageHandle> {
        let (actor, handle) = Self::open(
            lance_path,
            sqlite_path,
            config_dim,
            metrics,
            lance_options,
            index_settle,
        )
        .await?;
        tokio::spawn(actor.run());
        Ok(handle)
    }

    /// Open both backends without starting the loop.
    async fn open(
        lance_path: PathBuf,
        sqlite_path: PathBuf,
        config_dim: Option<i32>,
        metrics: Arc<PipelineMetrics>,
        lance_options: crate::storage::lance::LanceOptions,
        index_settle: Option<Duration>,
    ) -> Result<(Self, StorageHandle)> {
        let storage = Storage::open_with_options(&lance_path, config_dim, lance_options).await?;
        let db = Db::open(&sqlite_path)?;
        // SC4 — two lanes, each `CHANNEL_CAPACITY`. The write lane keeps the
        // ingest back-pressure contract (invariant #17); the read lane is
        // sized the same so a foreground read burst can enqueue without
        // blocking a caller mid-request.
        let (read_tx, read_rx) = mpsc::channel(CHANNEL_CAPACITY);
        let (write_tx, write_rx) = mpsc::channel(CHANNEL_CAPACITY);
        let generation = Arc::new(AtomicU64::new(0));
        let last_compact = Arc::new(Mutex::new(None));
        let index_updates = Arc::new(AtomicU64::new(0));
        let facts = Arc::new(CorpusFacts {
            // Unreadable counts as present: a wrong `false` would hide rows.
            has_session_rows: AtomicBool::new(db.has_session_rows().unwrap_or(true)),
            tap: MESSAGE_TAPS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&sqlite_path),
            ..CorpusFacts::default()
        });
        #[cfg(test)]
        let compact_overlap = CompactOverlap::new();
        let actor = Self {
            storage: Arc::new(storage),
            db,
            reads: JoinSet::new(),
            read_permits: Arc::new(Semaphore::new(READ_PERMITS)),
            read_rx,
            write_rx,
            generation: Arc::clone(&generation),
            metrics,
            last_compact: Arc::clone(&last_compact),
            index_schedule: index_settle.map(|settle| IndexSchedule::new(settle, Instant::now())),
            prune: index_settle.map(|_| PruneSchedule::new(Instant::now())),
            index_updates: Arc::clone(&index_updates),
            facts: Arc::clone(&facts),
            #[cfg(test)]
            compact_overlap: Arc::clone(&compact_overlap),
        };
        let handle = StorageHandle {
            read_tx,
            write_tx,
            generation,
            last_compact,
            index_updates,
            facts,
            #[cfg(test)]
            compact_overlap,
        };
        Ok((actor, handle))
    }

    async fn run(mut self) {
        // Lance mutations parked while an off-loop pass was in flight;
        // replayed FIFO ahead of any fresh channel pull (`serve_while`).
        let mut pending: VecDeque<Stamped> = VecDeque::new();
        // SC4 — read-lane messages served since the last write; drives the
        // write-starvation bound in `next_from_lanes`.
        let mut reads_since_write: u32 = 0;
        // SC4 — per-lane liveness. Every `StorageHandle` holds BOTH senders so
        // the lanes close together, but buffered messages can drain from one
        // after the other has already returned `None`; track each so a
        // closed-but-drained lane is never re-selected (recv on a closed mpsc
        // resolves instantly → a hot spin).
        let mut read_open = true;
        let mut write_open = true;
        loop {
            let index_due = self.index_update_due();
            let prune_due = self.prune.as_ref().map(|p| p.due);
            let stamped = match pending.pop_front() {
                // Deferred writes replay FIFO ahead of any fresh pull — this
                // preserves write ordering + read-your-writes for the deferred
                // batch; reset the read counter since a replayed message is
                // always a write.
                Some(s) => {
                    reads_since_write = 0;
                    s
                }
                // Checked before the lanes, so a steady stream of messages
                // cannot put a due update off.
                None if index_due.is_some_and(|at| at <= Instant::now()) => {
                    self.update_indexes_off_loop(&mut pending).await;
                    continue;
                }
                None if prune_due.is_some_and(|at| at <= Instant::now()) => {
                    self.prune_off_loop(&mut pending).await;
                    continue;
                }
                None => {
                    let lanes = self.next_from_lanes(
                        &mut reads_since_write,
                        &mut read_open,
                        &mut write_open,
                    );
                    let next = match [index_due, prune_due].into_iter().flatten().min() {
                        None => lanes.await,
                        Some(at) => tokio::select! {
                            biased;
                            next = lanes => next,
                            _ = tokio::time::sleep_until(at.into()) => continue,
                        },
                    };
                    match next {
                        Some(s) => s,
                        None => break, // both lanes closed + drained
                    }
                }
            };
            if matches!(stamped.msg, StorageMsg::Shutdown) {
                break;
            }
            if matches!(
                stamped.msg,
                StorageMsg::CompactAll { .. } | StorageMsg::CompactAllWithRetention { .. }
            ) {
                let kind = StorageKind::from_msg(&stamped.msg);
                stamped.note_wait();
                let Stamped { enqueued, msg, .. } = stamped;
                self.compact_off_loop(enqueued, kind, msg, &mut pending)
                    .await;
                continue;
            }
            if matches!(
                stamped.msg,
                StorageMsg::UpsertDoc { .. } | StorageMsg::UpsertDocs { .. }
            ) {
                self.store_docs(stamped, &mut reads_since_write).await;
                continue;
            }
            self.process(stamped).await;
        }
        // Dropping the set would abort reads that were taken before the
        // shutdown and whose callers still wait.
        self.drain_reads().await;
    }

    /// Hand a lance read to a task of its own, so the loop can go on. It is
    /// supervised like every other message (see [`Self::process`]). The time it
    /// waits for a permit counts as queue wait.
    async fn start_read(&mut self, stamped: Stamped) {
        while self.reads.try_join_next().is_some() {}
        while self.reads.len() >= MAX_OPEN_READS {
            self.reads.join_next().await;
        }
        let storage = Arc::clone(&self.storage);
        let permits = Arc::clone(&self.read_permits);
        let metrics = Arc::clone(&self.metrics);
        self.reads.spawn(async move {
            // The semaphore is never closed, so this cannot fail.
            let _permit = permits.acquire().await;
            let timing = start_timing(&metrics, &stamped);
            // Unwind safe: a read changes nothing it could leave half done.
            let outcome = AssertUnwindSafe(serve_lance_read(&storage, stamped.msg))
                .catch_unwind()
                .await;
            finish_handled(&metrics, timing, outcome);
        });
    }

    /// Wait for every lance read that was started. A lance write calls this
    /// first, so no read ever runs beside one.
    async fn drain_reads(&mut self) {
        while self.reads.join_next().await.is_some() {}
    }

    /// Store documents on a task of its own, answering sqlite reads meanwhile
    /// ([`is_sqlite_read`]). Any other read taken off the lane waits here until
    /// the write is done, so none runs beside it. The write lane is not read at
    /// all, so writes keep their order.
    ///
    /// At most [`READ_STARVATION_BOUND`] reads are set aside, and they count as
    /// reads served since this write, so the next write waits no longer.
    async fn store_docs(&mut self, stamped: Stamped, reads_since_write: &mut u32) {
        self.drain_reads().await;
        self.facts.note_write(&stamped.msg);
        let timing = start_timing(&self.metrics, &stamped);
        let (docs, models, reply) = match stamped.msg {
            StorageMsg::UpsertDoc { doc, reply } => (vec![*doc], Vec::new(), reply),
            StorageMsg::UpsertDocs {
                docs,
                models,
                reply,
            } => (docs, models, reply),
            _ => unreachable!("run() sends only document upserts here"),
        };
        let storage = Arc::clone(&self.storage);
        let mut write = tokio::spawn(async move { storage.upsert_docs(&docs).await });
        let mut set_aside = Vec::new();
        let mut pull = true;
        let written = loop {
            let room = set_aside.len() < READ_STARVATION_BOUND as usize;
            tokio::select! {
                biased;
                written = &mut write => break written,
                read = self.read_rx.recv(), if pull && room => {
                    match read {
                        None => pull = false,
                        Some(read) if is_sqlite_read(&read.msg) => self.process(read).await,
                        Some(read) => set_aside.push(read),
                    }
                }
            }
        };
        // Before the reply, and also after a failure: it may have stored rows.
        // Not before the write, or the kept rows would be no use while a busy
        // corpus stores documents.
        self.facts.doc_writes.fetch_add(1, Ordering::Release);
        let outcome = match written {
            // Supervised like a handler (see `process`).
            Ok(res) => std::panic::catch_unwind(AssertUnwindSafe(|| {
                if res.is_ok() {
                    self.bump_generation();
                    // In the message that stores the vectors: a caller that
                    // goes away while it waits must not leave them without
                    // their model, or the next pass embeds them again.
                    if let Err(e) = self.db.embedding_models_set(&models) {
                        tracing::warn!(error = %e, "failed to record embedding models");
                    }
                }
                let _ = reply.send(res);
            })),
            // The reply drops unsent, as for any handler that panics.
            Err(e) => e.try_into_panic().map_or(Ok(()), Err),
        };
        finish_handled(&self.metrics, timing, outcome);
        for read in set_aside {
            *reads_since_write += 1;
            self.process(read).await;
        }
    }

    /// SC4 — pull the next message, favouring the read lane so a foreground
    /// search never head-of-line-blocks behind a bulk-ingest write backlog on
    /// this actor. Returns `None` only when BOTH lanes are closed and drained.
    ///
    /// Fairness: while `reads_since_write < READ_STARVATION_BOUND` the biased
    /// select polls the read lane first (reads win every tie); once the bound
    /// is hit it flips to poll the write lane first, so a waiting write is
    /// served after at most `READ_STARVATION_BOUND` reads and the counter
    /// resets. If no write is waiting the read lane simply keeps draining (the
    /// counter runs past the bound harmlessly) and the very next write to
    /// arrive is served immediately — bounded starvation, never a stall.
    ///
    /// Both lanes feed the SAME serial loop, so single-writer-per-kb
    /// (invariant #2) is untouched; only the *dispatch order* changes.
    async fn next_from_lanes(
        &mut self,
        reads_since_write: &mut u32,
        read_open: &mut bool,
        write_open: &mut bool,
    ) -> Option<Stamped> {
        loop {
            let picked = match (*read_open, *write_open) {
                (false, false) => return None,
                // One lane closed — recv the survivor directly (selecting a
                // closed lane would busy-spin on instant `None`s).
                (true, false) => Picked::Read(self.read_rx.recv().await),
                (false, true) => Picked::Write(self.write_rx.recv().await),
                (true, true) => {
                    if *reads_since_write >= READ_STARVATION_BOUND {
                        tokio::select! {
                            biased;
                            w = self.write_rx.recv() => Picked::Write(w),
                            r = self.read_rx.recv() => Picked::Read(r),
                        }
                    } else {
                        tokio::select! {
                            biased;
                            r = self.read_rx.recv() => Picked::Read(r),
                            w = self.write_rx.recv() => Picked::Write(w),
                        }
                    }
                }
            };
            match picked {
                Picked::Read(Some(s)) => {
                    *reads_since_write += 1;
                    return Some(s);
                }
                Picked::Write(Some(s)) => {
                    *reads_since_write = 0;
                    return Some(s);
                }
                // A lane just closed AND drained: mark it and loop; the next
                // pass serves the survivor or returns `None` if both are gone.
                Picked::Read(None) => *read_open = false,
                Picked::Write(None) => *write_open = false,
            }
        }
    }

    /// Metrics-wrapped, panic-supervised dispatch of one message. Timing
    /// wraps AROUND handle() only — every bump_generation call stays inside
    /// handle or [`Self::store_docs`] (root CLAUDE.md invariant #15). When metrics are
    /// disabled the only cost is one relaxed load + the (already-paid) enqueue
    /// stamp. A message that was parked behind a maintenance pass keeps its
    /// original enqueue stamp, so queue-wait honestly includes that window.
    ///
    /// Every `handle()` call routes through here — both the steady-state
    /// `run()` loop and the messages serviced inline during a maintenance
    /// pass (`serve_while`) — so the panic supervision below is the
    /// single chokepoint that keeps the actor alive across a panicking arm.
    /// The exceptions are a lance read and a document upsert, which
    /// [`Self::start_read`] and [`Self::store_docs`] supervise.
    async fn process(&mut self, stamped: Stamped) {
        if is_lance_read(&stamped.msg) {
            self.start_read(stamped).await;
            return;
        }
        if Self::defers_during_maintenance(&stamped.msg) {
            self.drain_reads().await;
        }
        self.facts.note_write(&stamped.msg);
        let timing = start_timing(&self.metrics, &stamped);
        // R1a — per-message panic supervision. `AssertUnwindSafe` is sound
        // here: this actor is the SINGLE writer of its lance `Storage` +
        // sqlite `Db` (kb-core invariant #2), so no other task can ever
        // observe a half-updated `self` across an unwind. rusqlite rolls back
        // any open transaction when its statement/txn guard drops during
        // unwinding, and each lance call is internally transactional per call,
        // so a panic mid-arm leaves both stores at a consistent committed
        // boundary. The in-flight `oneshot::Sender` for this message drops
        // unsent as the arm's future unwinds → its caller gets the existing
        // `Error::Storage("storage actor reply lost")` (see `send_and_await`),
        // exactly as if the reply had been lost. So we catch, log, and keep the
        // loop alive instead of letting the panic kill the task — which would
        // 503 the whole kb until a daemon restart.
        let outcome = AssertUnwindSafe(self.handle(stamped.msg))
            .catch_unwind()
            .await;
        finish_handled(&self.metrics, timing, outcome);
    }

    /// True for messages that MUTATE the lance table(s) — parked while an
    /// off-loop maintenance pass is running so it never races a writer
    /// (kb-core CLAUDE.md invariant #2: single-writer-per-kb), and handled only
    /// once no lance read is running ([`Self::drain_reads`]). Any NEW
    /// lance-mutating variant MUST be added here. Everything else is
    /// serviced inline during the pass: sqlite-only work never touches lance,
    /// and lance reads see a consistent MVCC snapshot while it proceeds. The
    /// Ensure*Index trio builds nothing and is a read here too.
    fn defers_during_maintenance(msg: &StorageMsg) -> bool {
        matches!(
            msg,
            StorageMsg::UpsertDoc { .. }
                | StorageMsg::UpsertDocs { .. }
                | StorageMsg::DeleteDoc { .. }
                | StorageMsg::DeleteByPath { .. }
                | StorageMsg::CascadeDeleteDoc { .. }
                | StorageMsg::RelocateDocs { .. }
                | StorageMsg::UpsertChunks { .. }
                | StorageMsg::UpdateAtlas { .. }
                | StorageMsg::TouchMtimes { .. }
                | StorageMsg::DedupeDocs { .. }
                | StorageMsg::ClearEmbeddings { .. }
                | StorageMsg::DropKbData { .. }
                | StorageMsg::CompactAll { .. }
                | StorageMsg::CompactAllWithRetention { .. }
        )
    }

    /// When the next index update should start, after taking note of the
    /// writes handled since the last call. `None` = none is needed.
    fn index_update_due(&mut self) -> Option<Instant> {
        let schedule = self.index_schedule.as_mut()?;
        let now = Instant::now();
        schedule.observe(self.storage.index_writes(), now);
        schedule.due(self.storage.index_update_wait(), now)
    }

    /// Bring the search indexes up to date on a spawned task, servicing the
    /// lanes meanwhile (`serve_while`). A Shutdown drops the pass: nothing it
    /// did is visible before its commit, and the next start picks it up from
    /// the state on disk.
    async fn update_indexes_off_loop(&mut self, pending: &mut VecDeque<Stamped>) {
        let Ok(permit) = INDEX_UPDATE_PERMITS.try_acquire() else {
            // Waiting for a permit here would park writes behind another
            // corpus. Ask again after a settle delay.
            if let Some(schedule) = self.index_schedule.as_mut() {
                schedule.not_before = Some(Instant::now() + schedule.settle);
            }
            return;
        };
        let storage = Arc::clone(&self.storage);
        #[cfg(test)]
        let overlap = Arc::clone(&self.compact_overlap);
        let started = Instant::now();
        let task = tokio::spawn(async move {
            #[cfg(test)]
            let _overlap_guard = overlap.enter_guard();
            let _permit = permit;
            storage.update_search_indexes().await
        });
        let outcome = self.serve_while(task, true, pending).await;
        let took_ms = started.elapsed().as_millis() as u64;
        let ok = match outcome {
            Ok(Ok(())) => {
                tracing::debug!(took_ms, "search indexes updated");
                true
            }
            Ok(Err(e)) => {
                tracing::warn!(took_ms, error = %e, "search index update failed; will retry");
                false
            }
            Err(e) if e.is_cancelled() => false,
            Err(e) => {
                tracing::error!(took_ms, error = %e, "search index update panicked; will retry");
                false
            }
        };
        self.metrics
            .observe_storage(StorageKind::Maintenance, 0, took_ms);
        let still_behind = self.storage.index_update_wait().is_some();
        if let Some(schedule) = self.index_schedule.as_mut() {
            schedule.finished(still_behind, (!ok).then_some(INDEX_RETRY), Instant::now());
        }
        self.index_updates.fetch_add(1, Ordering::Release);
        if let Some(tap) = &self.facts.tap {
            tap.index_updates.fetch_add(1, Ordering::Release);
        }
        if ok {
            self.clean_index_dirs(pending).await;
        }
    }

    /// Delete the index directories a finished pass left without an owner. A
    /// read that began before the pass committed may still have one open, so
    /// those reads finish first. A read that begins now opens the new index, so
    /// the lanes keep moving meanwhile.
    async fn clean_index_dirs(&mut self, pending: &mut VecDeque<Stamped>) {
        if pending
            .iter()
            .any(|s| matches!(s.msg, StorageMsg::Shutdown))
        {
            // Nothing may be taken off the lanes any more. The next start's
            // first pass deletes them.
            return;
        }
        let mut earlier = std::mem::take(&mut self.reads);
        let storage = Arc::clone(&self.storage);
        let task = tokio::spawn(async move {
            while earlier.join_next().await.is_some() {}
            storage.gc_orphan_index_dirs().await;
        });
        if let Err(e) = self.serve_while(task, false, pending).await {
            tracing::error!(error = %e, "index directory clean-up did not finish");
        }
    }

    /// Remove the versions past the retention window on a spawned task,
    /// servicing the lanes meanwhile (`serve_while`). A Shutdown drops the pass;
    /// the current version uses none of the files it deletes.
    async fn prune_off_loop(&mut self, pending: &mut VecDeque<Stamped>) {
        let Some(schedule) = self.prune.as_mut() else {
            return;
        };
        let Ok(permit) = INDEX_UPDATE_PERMITS.try_acquire() else {
            // As for an index update: do not park writes behind another corpus.
            schedule.due = Instant::now() + INDEX_SETTLE;
            return;
        };
        let keep_minutes = schedule.keep_minutes;
        // A read that is running may be on a version that has aged out since it
        // was written. One that starts from here on is on the current version,
        // which stays.
        self.drain_reads().await;
        let storage = Arc::clone(&self.storage);
        #[cfg(test)]
        let overlap = Arc::clone(&self.compact_overlap);
        let started = Instant::now();
        let task = tokio::spawn(async move {
            #[cfg(test)]
            let _overlap_guard = overlap.enter_guard();
            let _permit = permit;
            storage.prune_old_versions(keep_minutes).await
        });
        let outcome = self.serve_while(task, true, pending).await;
        let took_ms = started.elapsed().as_millis() as u64;
        match outcome {
            Ok(Ok(stats)) if stats.old_versions_removed > 0 => tracing::info!(
                took_ms,
                old_versions_removed = stats.old_versions_removed,
                bytes_removed = stats.bytes_pruned,
                "old versions removed"
            ),
            Ok(Ok(_)) => tracing::debug!(took_ms, "no old version to remove"),
            Ok(Err(e)) => tracing::warn!(took_ms, error = %e, "old versions not removed"),
            Err(e) if e.is_cancelled() => {}
            Err(e) => tracing::error!(took_ms, error = %e, "removing old versions panicked"),
        }
        self.metrics
            .observe_storage(StorageKind::Maintenance, 0, took_ms);
        if let Some(schedule) = self.prune.as_mut() {
            schedule.done(Instant::now());
        }
    }

    /// Run `compact_all` on a spawned task instead of inline, so a
    /// multi-second pass never head-of-line-blocks the actor queue (measured:
    /// seconds of frozen search/gallery/reader traffic per compaction window). See
    /// [`Self::serve_while`] for what happens meanwhile. A second
    /// `CompactAll` / `CompactAllWithRetention` is in
    /// [`Self::defers_during_maintenance`], so it is parked rather than
    /// spawned beside the in-flight optimize.
    async fn compact_off_loop(
        &mut self,
        enqueued: Instant,
        kind: StorageKind,
        msg: StorageMsg,
        pending: &mut VecDeque<Stamped>,
    ) {
        self.drain_reads().await;
        let storage = Arc::clone(&self.storage);
        let metrics = Arc::clone(&self.metrics);
        let last_compact = Arc::clone(&self.last_compact);
        #[cfg(test)]
        let overlap = Arc::clone(&self.compact_overlap);
        let task = tokio::spawn(async move {
            // Count the lance call only, so a peak above 1 is a real
            // overlap rather than the handoff.
            #[cfg(test)]
            let overlap_guard = overlap.enter_guard();
            let queue_wait_ms = enqueued.elapsed().as_millis() as u64;
            let started = Instant::now();
            let succeeded = match msg {
                StorageMsg::CompactAll { reply } => {
                    let res = storage.compact_all().await;
                    let ok = res.is_ok();
                    let _ = reply.send(res);
                    ok
                }
                StorageMsg::CompactAllWithRetention {
                    retention_minutes,
                    delete_unverified,
                    reply,
                } => {
                    let res = storage
                        .compact_all_with_retention(retention_minutes, delete_unverified)
                        .await;
                    let ok = res.is_ok();
                    let _ = reply.send(res);
                    ok
                }
                _ => unreachable!("guarded by the matches! in run() before dispatch"),
            };
            #[cfg(test)]
            drop(overlap_guard);
            if succeeded {
                let duration = started.elapsed();
                *last_compact.lock().unwrap_or_else(|e| e.into_inner()) = Some(LastCompact {
                    duration,
                    ended: Instant::now(),
                });
            }
            if metrics.is_enabled() {
                let handler_ms = started.elapsed().as_millis() as u64;
                metrics.observe_storage(kind, queue_wait_ms, handler_ms);
            }
            succeeded
        });
        match self.serve_while(task, false, pending).await {
            Ok(true) => {
                if let Some(schedule) = self.prune.as_mut() {
                    schedule.done(Instant::now());
                }
                self.clean_index_dirs(pending).await;
            }
            Ok(false) => {}
            Err(e) => tracing::error!(error = %e, "compaction task did not finish"),
        }
    }

    /// Await a maintenance task while keeping the lanes moving: reads and
    /// sqlite-only writes are serviced, lance mutations are parked in
    /// `pending` (bounded by [`COMPACT_DEFER_CAP`]) and replayed FIFO by
    /// `run()` afterwards. The await is what keeps two passes from
    /// overlapping. Write callers still see reply-gated causality: a deferred
    /// write's oneshot fires only after it actually lands, exactly as when it
    /// queued behind an inline pass.
    ///
    /// `abandon_on_shutdown` cancels the task once a Shutdown arrives or every
    /// handle is gone; it is still awaited, so its last commit cannot race the
    /// writes that replay next.
    async fn serve_while<T>(
        &mut self,
        mut task: tokio::task::JoinHandle<T>,
        abandon_on_shutdown: bool,
        pending: &mut VecDeque<Stamped>,
    ) -> std::result::Result<T, tokio::task::JoinError> {
        // SC4 — keep servicing the read lane (those reads see a
        // consistent MVCC snapshot while the pass runs). `biased` keeps
        // done-first (fast exit) then reads (priority) then writes, mirroring
        // the steady-state read-priority ordering. Each `pull_*` goes false on
        // that lane's close; a parked Shutdown stops both (so writes enqueued
        // before it still land on replay, matching the FIFO shutdown
        // semantics).
        let mut pull_read = true;
        let mut pull_write = true;
        loop {
            tokio::select! {
                biased;
                done = &mut task => return done,
                r = self.read_rx.recv(), if pull_read => {
                    match r {
                        None => pull_read = false,
                        Some(stamped) => self.process(stamped).await,
                    }
                }
                w = self.write_rx.recv(), if pull_write && pending.len() < COMPACT_DEFER_CAP => {
                    match w {
                        None => {
                            pull_write = false;
                            if abandon_on_shutdown {
                                task.abort();
                            }
                        }
                        Some(stamped) => {
                            let is_shutdown = matches!(stamped.msg, StorageMsg::Shutdown);
                            if is_shutdown || Self::defers_during_maintenance(&stamped.msg) {
                                pending.push_back(stamped);
                                if is_shutdown {
                                    pull_read = false;
                                    pull_write = false;
                                    if abandon_on_shutdown {
                                        task.abort();
                                    }
                                }
                            } else {
                                self.process(stamped).await;
                            }
                        }
                    }
                }
            }
        }
    }

    /// P1 — advance the index generation. Called from `handle` and
    /// `store_docs` on every
    /// mutation that changes what `list_docs` / `edge_counts` return, so
    /// the gallery row-set memo invalidates exactly when — and only when —
    /// the corpus rows or the edges table actually change (atlas-coord,
    /// embedding-clear, and compaction writes deliberately do NOT bump).
    fn bump_generation(&self) {
        self.generation.fetch_add(1, Ordering::Release);
    }

    /// F3a — lance copy (preserve embedding) + chunk rekey + delete old ids
    /// (which cascades leftover old chunks) + one sqlite rekey tx per move +
    /// one bump. A batch costs as many lance commits as a single move, so a
    /// renamed folder does not leave a fragment per document. No move's new id
    /// may be another one's old id.
    ///
    /// Idempotent for startup replay: if `new_id` already exists with the
    /// **same** `content_hash` as `old_id`, the lance copy is skipped; a
    /// stale orphan under `new_id` with a different hash is overwritten so
    /// the moved doc's content/embedding is not lost. If `old_id` is already
    /// gone the delete is a no-op.
    ///
    /// Returns, per move, the DISTINCT list_ids rekeyed by the sqlite cascade.
    async fn handle_relocate_docs(
        &mut self,
        moves: &[DocMove],
        completed_at: i64,
    ) -> Result<Vec<Result<Vec<String>>>> {
        // 1. Lance: ensure each new-id row carries the old row's content +
        // embedding (skip only when new already matches by content_hash).
        let old_ids: Vec<String> = moves.iter().map(|m| m.old_id.clone()).collect();
        let new_ids: Vec<String> = moves.iter().map(|m| m.new_id.clone()).collect();
        let mut old_docs: HashMap<String, Doc> = self
            .storage
            .get_full_docs(&old_ids)
            .await?
            .into_iter()
            .map(|d| (d.id.clone(), d))
            .collect();
        let new_hashes: HashMap<String, Option<String>> = self
            .storage
            .get_full_docs(&new_ids)
            .await?
            .into_iter()
            .map(|d| (d.id, d.content_hash))
            .collect();
        let mut old_chunks: HashMap<String, Vec<ChunkDoc>> = HashMap::new();
        for c in self.storage.list_chunks_for_docs(&old_ids).await? {
            old_chunks.entry(c.doc_id.clone()).or_default().push(c);
        }
        let stored_old: Vec<String> = old_docs.keys().cloned().collect();

        let mut docs: Vec<Doc> = Vec::with_capacity(moves.len());
        // Moves whose new id gets the old chunks. For a copied doc they always
        // replace what is there (even with nothing), so a stale orphan's chunks
        // cannot linger after an overwrite.
        let mut rekey: Vec<&DocMove> = Vec::with_capacity(moves.len());
        // new_id present with matching hash (replay): only chunks that were
        // not migrated yet.
        let mut replayed: Vec<&DocMove> = Vec::new();
        // Tags the document does not declare come from its folders
        // (`path_derived_tags`), and the moved file is not indexed again while
        // its bytes are the same. So they follow here, or the old folder's name
        // would stay as a tag.
        let derived = |path: &str| crate::parser::path_derived_tags(path).join(",");
        for m in moves {
            let new_hash = new_hashes.get(&m.new_id);
            match old_docs.remove(&m.old_id) {
                Some(mut doc)
                    if doc.content_hash.is_none() || new_hash != Some(&doc.content_hash) =>
                {
                    if doc.tags_csv == derived(&doc.path) {
                        doc.tags_csv = derived(&m.new_path);
                    }
                    doc.id = m.new_id.clone();
                    doc.path = m.new_path.clone();
                    docs.push(doc);
                    rekey.push(m);
                }
                _ if new_hash.is_some() && old_chunks.contains_key(&m.old_id) => replayed.push(m),
                // Old already gone and new missing: sqlite rekey + complete
                // still run (partial crash after FS rename, before lance copy).
                _ => {}
            }
        }
        if !replayed.is_empty() {
            let ids: Vec<String> = replayed.iter().map(|m| m.new_id.clone()).collect();
            let migrated: std::collections::HashSet<String> = self
                .storage
                .list_chunks_for_docs(&ids)
                .await?
                .into_iter()
                .map(|c| c.doc_id)
                .collect();
            rekey.extend(
                replayed
                    .into_iter()
                    .filter(|m| !migrated.contains(&m.new_id)),
            );
        }
        self.storage.upsert_docs(&docs).await?;
        // Re-key chunks BEFORE deleting the old docs (the delete cascades
        // chunks for the deleted ids only).
        let mut chunks: Vec<ChunkDoc> = Vec::new();
        for m in &rekey {
            for c in old_chunks.remove(&m.old_id).unwrap_or_default() {
                chunks.push(ChunkDoc {
                    chunk_id: format!("{}#{}", m.new_id, c.chunk_idx),
                    doc_id: m.new_id.clone(),
                    chunk_idx: c.chunk_idx,
                    text: c.text,
                    embedding: c.embedding,
                });
            }
        }
        let chunk_ids: Vec<String> = rekey.iter().map(|m| m.new_id.clone()).collect();
        self.storage
            .upsert_chunks_for_docs(&chunk_ids, &chunks)
            .await?;

        // 2. Drop the old lance rows (cascades any remaining old-id chunks).
        self.storage.delete_by_ids(&stored_old).await?;

        // 3. Sqlite rekey + moves.completed_at in ONE transaction per move.
        let results = moves
            .iter()
            .map(|m| {
                self.db.cascade_relocate_doc(
                    &m.old_id,
                    &m.new_id,
                    &m.old_rel,
                    &m.new_rel,
                    m.moves_row_id,
                    completed_at,
                )
            })
            .collect();

        // 4. One generation bump for the row-set mutation (invariant #15).
        self.bump_generation();
        Ok(results)
    }

    async fn handle(&mut self, msg: StorageMsg) {
        match msg {
            // `process` hands these to a task before they get here. Listed
            // rather than caught by a wildcard, so a new message has to choose.
            msg @ (StorageMsg::Bm25Query { .. }
            | StorageMsg::BoundaryCandidates { .. }
            | StorageMsg::RowsWithWord { .. }
            | StorageMsg::VectorQuery { .. }
            | StorageMsg::HybridQuery { .. }
            | StorageMsg::RankedAmong { .. }
            | StorageMsg::RecallRows { .. }
            | StorageMsg::ChunkVectorQuery { .. }
            | StorageMsg::CountRows { .. }
            | StorageMsg::ListDocs { .. }
            | StorageMsg::ListDocsWithAtlas { .. }
            | StorageMsg::ListNotes { .. }
            | StorageMsg::ListDocsByCategory { .. }
            | StorageMsg::ListNewestByCategory { .. }
            | StorageMsg::ListDocsByPathSuffix { .. }
            | StorageMsg::ListDocsByPathPrefix { .. }
            | StorageMsg::ListDocsWithKbSession { .. }
            | StorageMsg::ListDocsWithKbSourceArtifact { .. }
            | StorageMsg::ListLinkNames { .. }
            | StorageMsg::ListSupersedeTargets { .. }
            | StorageMsg::ListContentHashes { .. }
            | StorageMsg::ListFirstSeenSeedRows { .. }
            | StorageMsg::ListReconcileRows { .. }
            | StorageMsg::ListEmbeddings { .. }
            | StorageMsg::ListChunksForDoc { .. }
            | StorageMsg::GetById { .. }
            | StorageMsg::GetByIds { .. }
            | StorageMsg::GetBodiesByIds { .. }
            | StorageMsg::GetBySourcePath { .. }
            | StorageMsg::GetBySourcePaths { .. }
            | StorageMsg::LineageById { .. }
            | StorageMsg::FindSupersededBy { .. }
            | StorageMsg::EmbeddingById { .. }
            | StorageMsg::EmbeddingsByIds { .. }
            | StorageMsg::PromptById { .. }
            | StorageMsg::KbSessionDocCounts { .. }) => serve_lance_read(&self.storage, msg).await,
            StorageMsg::UpsertSource {
                slug,
                path,
                added_at_unix,
                reply,
            } => {
                let _ = reply.send(self.db.upsert_source(&slug, &path, added_at_unix));
            }
            StorageMsg::SetSourcePaused {
                slug,
                paused,
                reply,
            } => {
                let _ = reply.send(self.db.set_source_paused(&slug, paused));
            }
            StorageMsg::ListSources { reply } => {
                let _ = reply.send(self.db.list_sources());
            }
            StorageMsg::AddExclusion {
                path,
                excluded_at_unix,
                note,
                reply,
            } => {
                let _ = reply.send(
                    self.db
                        .add_exclusion(&path, excluded_at_unix, note.as_deref()),
                );
            }
            StorageMsg::RemoveExclusion { path, reply } => {
                let _ = reply.send(self.db.remove_exclusion(&path));
            }
            StorageMsg::ListExclusions { reply } => {
                let _ = reply.send(self.db.list_exclusions());
            }
            StorageMsg::BeginRun {
                source_slug,
                started_at_unix,
                reply,
            } => {
                let _ = reply.send(self.db.start_run(&source_slug, started_at_unix));
            }
            StorageMsg::FinishRun {
                run_id,
                ok_count,
                err_count,
                finished_at_unix,
                reply,
            } => {
                let _ =
                    reply.send(
                        self.db
                            .finish_run(&run_id, ok_count, err_count, finished_at_unix),
                    );
            }
            StorageMsg::FinishIndexedRun {
                run_id,
                artifact_id,
                finished_at_unix,
                reply,
            } => {
                let _ = reply.send(self.db.finish_indexed_run(
                    &run_id,
                    &artifact_id,
                    finished_at_unix,
                ));
            }
            StorageMsg::FollowUpsOpen { rows, reply } => {
                let _ = reply.send(self.db.follow_ups_open(&rows));
            }
            StorageMsg::FollowUpRetry { artifact_id, reply } => {
                let _ = reply.send(self.db.follow_up_retry(&artifact_id));
            }
            StorageMsg::FollowUpDefer { artifact_id, reply } => {
                let _ = reply.send(self.db.follow_up_defer(&artifact_id));
            }
            StorageMsg::FollowUpForget { artifact_id, reply } => {
                let _ = reply.send(self.db.follow_up_forget(&artifact_id));
            }
            StorageMsg::FollowUpsTake { reply } => {
                let _ = reply.send(self.db.follow_ups_take());
            }
            StorageMsg::FollowUpsWaiting { reply } => {
                let _ = reply.send(self.db.follow_ups_waiting());
            }
            StorageMsg::FollowUpsAddUnfinished { stored, reply } => {
                let _ = reply.send(self.db.follow_ups_add_unfinished(&stored));
            }
            StorageMsg::LastRunForSource { slug, reply } => {
                let _ = reply.send(self.db.last_run_for_source(&slug));
            }
            StorageMsg::RecordError {
                kind,
                source_slug,
                path,
                message,
                content_hash,
                created_at_unix,
                reply,
            } => {
                let _ = reply.send(self.db.record_error(
                    &kind,
                    &source_slug,
                    &path,
                    &message,
                    content_hash.as_deref(),
                    created_at_unix,
                ));
            }
            StorageMsg::ClearErrorsForPathHash {
                path,
                new_content_hash,
                reply,
            } => {
                let _ = reply.send(self.db.clear_errors_for_path_hash(&path, &new_content_hash));
            }
            StorageMsg::ClearErrorsForPath { path, reply } => {
                let _ = reply.send(self.db.clear_errors_for_path(&path));
            }
            StorageMsg::DismissError { id, reply } => {
                let _ = reply.send(self.db.dismiss_error(&id));
            }
            StorageMsg::ListOpenErrors { reply } => {
                let _ = reply.send(self.db.list_open_errors());
            }
            StorageMsg::RetryCountForPathHash {
                path,
                content_hash,
                reply,
            } => {
                let _ = reply.send(self.db.retry_count_for_path_hash(&path, &content_hash));
            }
            StorageMsg::UpsertDoc { .. } | StorageMsg::UpsertDocs { .. } => {
                unreachable!("documents are stored by store_docs; dispatched in run()")
            }
            StorageMsg::DeleteDoc { id, reply } => {
                let res = self.storage.delete_by_id(id.as_str()).await;
                if res.is_ok() {
                    self.bump_generation();
                }
                let _ = reply.send(res);
            }
            StorageMsg::DeleteByPath { path, reply } => {
                let res = self.storage.delete_by_path(&path.to_string_lossy()).await;
                if res.is_ok() {
                    self.bump_generation();
                }
                let _ = reply.send(res);
            }
            StorageMsg::CascadeDeleteDoc {
                id,
                path,
                mode,
                reply,
            } => {
                // Lance FIRST (ordering precedent: `DropKbData`). A lance
                // failure is HARD — the caller records it and skips the SSE,
                // exactly as the pre-R2 `process_delete` did. Once lance
                // succeeds the row is gone, so bump the generation BEFORE the
                // sqlite tx (like `DropKbData`) — a spurious bump on a sqlite
                // failure only discards a valid cache; a missed one would serve
                // the just-deleted row. The sqlite tx is SOFT: on error we log
                // and return an empty outcome (the tx rolled back, so the
                // dependents are intact and the reconcile sweep reclaims them)
                // rather than suppressing `artifact.removed`.
                let res = match self.storage.delete_by_path(&path.to_string_lossy()).await {
                    Ok(()) => {
                        self.bump_generation();
                        match self.db.cascade_delete_doc(id.as_str(), mode) {
                            Ok(out) => Ok(out),
                            Err(e) => {
                                tracing::warn!(
                                    artifact_id = %id.as_str(),
                                    error = %e,
                                    "cascade sqlite tx failed; dependents intact, \
                                     reconcile sweep will reclaim",
                                );
                                Ok(CascadeDbOutcome::default())
                            }
                        }
                    }
                    Err(e) => Err(e),
                };
                let _ = reply.send(res);
            }
            StorageMsg::MovesInsertIntent {
                old_id,
                new_id,
                old_rel,
                new_rel,
                moved_at,
                reply,
            } => {
                let res = self
                    .db
                    .moves_insert_intent(&old_id, &new_id, &old_rel, &new_rel, moved_at);
                let _ = reply.send(res);
            }
            StorageMsg::RelocateDocs {
                moves,
                completed_at,
                reply,
            } => {
                let res = self.handle_relocate_docs(&moves, completed_at).await;
                // A move that failed half way may have changed rows already. A
                // needless bump only discards a valid cache.
                if res.is_err() {
                    self.bump_generation();
                }
                let _ = reply.send(res);
            }
            StorageMsg::MovesLookup { key, reply } => {
                let _ = reply.send(self.db.moves_lookup(&key));
            }
            StorageMsg::MovesNamedBetween {
                ids,
                from,
                until,
                reply,
            } => {
                let _ = reply.send(self.db.moves_named_between(&ids, from, until));
            }
            StorageMsg::MovesNamesOf { id, reply } => {
                let _ = reply.send(self.db.moves_names_of(&id));
            }
            StorageMsg::MovesSuppressesDelete {
                old_rel,
                now_unix,
                grace_secs,
                reply,
            } => {
                let _ = reply.send(
                    self.db
                        .moves_suppresses_delete(&old_rel, now_unix, grace_secs),
                );
            }
            StorageMsg::MovesListIncomplete { reply } => {
                let _ = reply.send(self.db.moves_list_incomplete());
            }
            StorageMsg::MovesMarkCompleted {
                row_id,
                completed_at,
                reply,
            } => {
                let _ = reply.send(self.db.moves_mark_completed(row_id, completed_at));
            }
            StorageMsg::SweepOrphans {
                mut keep_ids,
                reply,
            } => {
                // The caller listed the rows before it walked the source
                // folder. A document indexed or moved since then is missing
                // from its set, so its history, pins and recall rows would go
                // as orphans. Read the ids here, where nothing can change
                // between the read and the delete. A move that failed after the
                // index step left its sqlite rows under the old id, for the
                // startup replay to finish. No ids, no sweep.
                let current = self.storage.list_ids().await;
                let res = match (current, self.db.moves_list_incomplete()) {
                    (Ok(current), Ok(unfinished)) => {
                        keep_ids.extend(current);
                        keep_ids.extend(unfinished.into_iter().map(|m| m.old_id));
                        self.db.sweep_orphans(&keep_ids)
                    }
                    (Err(e), _) | (_, Err(e)) => Err(e),
                };
                // Removing orphaned edges / corkboard rows changes what
                // `edge_counts` + the gallery "anchored" projection return, so
                // bump the generation (invariant #15). list_entries removal
                // deliberately does NOT bump (invariant #25).
                if let Ok(out) = &res {
                    if out.edges_removed > 0 || out.corkboard_removed > 0 {
                        self.bump_generation();
                    }
                }
                let _ = reply.send(res);
            }
            StorageMsg::EnsureFtsIndex { reply } => {
                let _ = reply.send(self.storage.ensure_fts_index().await);
            }
            StorageMsg::RowKinds { reply } => {
                // Every row-set change goes through this loop, so nothing can
                // move the generation between the two reads.
                let generation = self.generation.load(Ordering::Acquire);
                let kinds = self.storage.row_kinds().await;
                let _ = reply.send(kinds.map(|k| (generation, k)));
            }
            StorageMsg::MemoryCounts { reply } => {
                // On the loop for the same reason as `RowKinds`.
                let generation = self.generation.load(Ordering::Acquire);
                let counts = self.storage.memory_counts_by_session().await;
                let _ = reply.send(counts.map(|c| (generation, c)));
            }
            StorageMsg::DecodeSkipCount { reply } => {
                let _ = reply.send(Ok(self.storage.decode_skip_count()));
            }
            StorageMsg::EnsureVectorIndex { reply }
            | StorageMsg::EnsureChunkVectorIndex { reply } => {
                let _ = reply.send(Ok(()));
            }
            StorageMsg::UpsertChunks {
                doc_id,
                chunks,
                reply,
            } => {
                // No bump_generation — chunks are invisible to the doc
                // row-set (root invariant #15).
                let _ = reply.send(self.storage.upsert_chunks(&doc_id, &chunks).await);
            }
            StorageMsg::CompactAll { .. } | StorageMsg::CompactAllWithRetention { .. } => {
                unreachable!("compaction runs off-loop; dispatched in run()")
            }
            StorageMsg::DatasetStats { reply } => {
                let _ = reply.send(self.storage.dataset_stats().await);
            }
            StorageMsg::UpdateAtlas { rows, reply } => {
                let _ = reply.send(self.storage.update_atlas(&rows).await);
            }
            StorageMsg::SetAtlasLabels { labels, reply } => {
                // Sqlite side table — no gallery-generation bump (invariant
                // #15), same as `UpdateAtlas` above.
                let _ = reply.send(self.db.set_atlas_labels(&labels));
            }
            StorageMsg::GetAtlasLabels { reply } => {
                let _ = reply.send(self.db.atlas_labels());
            }
            StorageMsg::AtlasSnapshotInsert {
                frame,
                points,
                reply,
            } => {
                // Sqlite side tables (V0028) — no gallery-generation bump
                // (invariant #15), same as `SetAtlasLabels`/`UpdateAtlas`
                // above. A frame write must never invalidate the gallery +
                // facets memos on every atlas recompute.
                let _ = reply.send(self.db.atlas_frame_insert(&frame, &points));
            }
            StorageMsg::AtlasSnapshotsList { limit, reply } => {
                let _ = reply.send(self.db.atlas_frames(limit));
            }
            StorageMsg::AtlasSnapshotPoints { snapshot_id, reply } => {
                let _ = reply.send(self.db.atlas_frame_points(snapshot_id));
            }
            StorageMsg::AtlasSnapshotPrune { keep, reply } => {
                // Deletes sqlite rows only — still no generation bump.
                let _ = reply.send(self.db.atlas_frames_prune(keep));
            }
            StorageMsg::TouchMtimes { rows, reply } => {
                let _ = reply.send(self.storage.touch_mtimes(&rows).await);
            }
            StorageMsg::DedupeDocs { reply } => {
                let res = self.storage.dedupe_docs().await;
                // A failed pass may have removed some rows before it stopped.
                if !matches!(res, Ok(0)) {
                    self.bump_generation();
                }
                let _ = reply.send(res);
            }
            StorageMsg::RecordEdges {
                from_id,
                to_kinds,
                reply,
            } => {
                let res = self.db.record_edges(&from_id, &to_kinds);
                // G8 — bump the gallery generation only when the edge set
                // ACTUALLY changed. Edge rows back the gallery's backlink/
                // outlink counts, memoised alongside the row-set; a reindex
                // whose links are identical leaves the table untouched, so the
                // snapshot stays valid. (This runs downstream of upsert_doc,
                // which already bumped for a genuinely-changed artifact —
                // gating here avoids a redundant second bump, and protects a
                // future bare record_edges caller from a spurious one.)
                if matches!(res, Ok(true)) {
                    self.bump_generation();
                }
                let _ = reply.send(res.map(|_| ()));
            }
            StorageMsg::RecordCodeRefs {
                header,
                refs,
                reply,
            } => {
                // NO bump_generation — code_refs are invisible to the doc row
                // set and to `edge_counts`, so bumping would invalidate the
                // whole gallery memo (invariant #15) for a signal the gallery
                // never renders. The precedent is `UpsertChunks` above ("chunks
                // are invisible to the doc row-set"), NOT `RecordEdges`, which
                // bumps precisely because edges back the backlink/outlink
                // counts.
                let _ = reply.send(self.db.record_code_refs(&header, &refs));
            }
            StorageMsg::CodeRefsOf { artifact_id, reply } => {
                let _ = reply.send(self.db.code_refs_of(&artifact_id));
            }
            StorageMsg::CodeRefsOfMany {
                artifact_ids,
                reply,
            } => {
                let mut docs = HashMap::with_capacity(artifact_ids.len());
                for id in artifact_ids {
                    match self.db.code_refs_of(&id) {
                        Ok(Some(doc)) => {
                            docs.insert(id, doc);
                        }
                        Ok(None) => {}
                        // One unreadable artifact must not cost the others
                        // their refs.
                        Err(e) => tracing::warn!(%id, error = %e, "code_refs_of failed"),
                    }
                }
                let _ = reply.send(Ok(docs));
            }
            StorageMsg::CodeRefsFeed {
                after,
                limit,
                with_refs,
                reply,
            } => {
                let after = after.as_ref().map(|(t, id)| (*t, id.as_str()));
                let _ = reply.send(self.db.code_refs_feed(after, limit, with_refs));
            }
            StorageMsg::CodeRefsByTarget {
                path,
                with_refs,
                reply,
            } => {
                let _ = reply.send(self.db.code_refs_by_target(&path, with_refs));
            }
            // --- CT-F5 corpus-health SLOs ---------------------------------
            // None of these bump the index generation: the reads mutate
            // nothing, and the two writes touch a side column + an
            // append-only log that no doc row-set consumer can see
            // (the `RecordCodeRefs`/`UpsertChunks` precedent, invariant #15).
            StorageMsg::CodeRefShapeCounts { reply } => {
                let _ = reply.send(self.db.code_ref_shape_counts());
            }
            StorageMsg::SessionIdsPresent { session_ids, reply } => {
                let _ = reply.send(self.db.session_ids_present(&session_ids));
            }
            StorageMsg::SessionsNewestStartedAt { reply } => {
                let _ = reply.send(self.db.sessions_newest_started_at());
            }
            StorageMsg::SessionsRecallCensusTotals { reply } => {
                let _ = reply.send(self.db.sessions_recall_census_totals());
            }
            StorageMsg::SessionsBackfillTree {
                apply,
                items,
                reply,
            } => {
                let result = self.db.sessions_backfill_tree(apply, &items);
                if matches!(result, Ok((_, changed, _)) if changed > 0) {
                    self.bump_generation();
                }
                let _ = reply.send(result);
            }
            StorageMsg::SessionsBackfillProjectKey { apply, reply } => {
                let result = self.db.sessions_backfill_project_key(apply);
                // `project_key` feeds the sessions lists/rollups that
                // memoise on the generation, so a run that wrote rows must
                // invalidate them. A dry run (or an already-filled corpus)
                // changes nothing and must not.
                if matches!(result, Ok((_, changed)) if changed > 0) {
                    self.bump_generation();
                }
                let _ = reply.send(result);
            }
            StorageMsg::SessionsSetRecallCensus {
                artifact_id,
                marker_parsed,
                fallback_parsed,
                failed,
                reply,
            } => {
                let _ = reply.send(self.db.sessions_set_recall_census(
                    &artifact_id,
                    marker_parsed,
                    fallback_parsed,
                    failed,
                ));
            }
            StorageMsg::SloSnapshotAppend {
                taken_at_unix,
                indicators,
                reply,
            } => {
                let _ = reply.send(self.db.slo_snapshot_append(taken_at_unix, &indicators));
            }
            StorageMsg::SloSnapshotsList { limit, reply } => {
                let _ = reply.send(self.db.slo_snapshots_list(limit));
            }
            StorageMsg::EdgesFrom {
                start_id,
                max_depth,
                reply,
            } => {
                let _ = reply.send(self.db.edges_from(&start_id, max_depth));
            }
            StorageMsg::BacklinksOf { id, reply } => {
                let _ = reply.send(self.db.backlinks_of(&id));
            }
            StorageMsg::EdgeCounts { reply } => {
                let _ = reply.send(self.db.edge_counts());
            }
            StorageMsg::LinkPairs { reply } => {
                let _ = reply.send(self.db.link_pairs());
            }
            StorageMsg::ClearEmbeddings { reply } => {
                let _ = reply.send(self.storage.clear_embeddings().await);
            }
            StorageMsg::HistoryRecordOpen {
                artifact_id,
                now_unix,
                source,
                user,
                reply,
            } => {
                let _ = reply.send(self.db.history_record_open(
                    &artifact_id,
                    now_unix,
                    source.as_deref(),
                    &user,
                ));
            }
            StorageMsg::HistoryUpdateScroll {
                visit_id,
                scroll_y,
                scroll_max,
                now_unix,
                reply,
            } => {
                let _ = reply.send(
                    self.db
                        .history_update_scroll(visit_id, scroll_y, scroll_max, now_unix),
                );
            }
            StorageMsg::HistoryRecordSearch {
                query,
                now_unix,
                user,
                reply,
            } => {
                let _ = reply.send(self.db.history_record_search(&query, now_unix, &user));
            }
            StorageMsg::HistoryRecordComment {
                artifact_id,
                comment_id,
                now_unix,
                user,
                reply,
            } => {
                let _ = reply.send(self.db.history_record_comment(
                    &artifact_id,
                    &comment_id,
                    now_unix,
                    &user,
                ));
            }
            StorageMsg::HistoryForgetComment {
                artifact_id,
                comment_id,
                reply,
            } => {
                let _ = reply.send(self.db.history_forget_comment(&artifact_id, &comment_id));
            }
            StorageMsg::HistoryList {
                limit,
                before_unix,
                kind_filter,
                user,
                reply,
            } => {
                let _ = reply.send(self.db.history_list(
                    limit,
                    before_unix,
                    kind_filter.as_deref(),
                    user.as_deref(),
                ));
            }
            // RP-track reading arms — sqlite side-channel only; NONE bump the
            // index generation (mirrors every History* arm, invariant #15).
            StorageMsg::ReadingUpsertSections {
                visit_id,
                artifact_id,
                sections,
                now_unix,
                reply,
            } => {
                let _ = reply.send(self.db.reading_upsert_sections(
                    visit_id,
                    &artifact_id,
                    &sections,
                    now_unix,
                ));
            }
            StorageMsg::ReadingSetActive {
                visit_id,
                active_ms,
                last_section,
                now_unix,
                reply,
            } => {
                let _ = reply.send(self.db.reading_set_active(
                    visit_id,
                    active_ms,
                    last_section.as_deref(),
                    now_unix,
                ));
            }
            StorageMsg::ReadingStateForVisit { visit_id, reply } => {
                let _ = reply.send(self.db.reading_state_for_visit(visit_id));
            }
            StorageMsg::ReadingInputsForArtifact {
                artifact_id,
                user,
                reply,
            } => {
                let _ = reply.send(
                    self.db
                        .reading_inputs_for_artifact(&artifact_id, user.as_deref()),
                );
            }
            StorageMsg::ReadingInputsForArtifacts {
                artifact_ids,
                user,
                reply,
            } => {
                let _ = reply.send(
                    self.db
                        .reading_inputs_for_artifacts(&artifact_ids, user.as_deref()),
                );
            }
            StorageMsg::HistoryDistinctUsers { reply } => {
                let _ = reply.send(self.db.history_distinct_users());
            }
            StorageMsg::ReadingLatestForArtifact {
                artifact_id,
                user,
                reply,
            } => {
                let _ = reply.send(self.db.reading_latest_for_artifact(&artifact_id, &user));
            }
            StorageMsg::ReadingLatestForIds {
                artifact_ids,
                user,
                reply,
            } => {
                let _ = reply.send(self.db.reading_latest_for_ids(&artifact_ids, &user));
            }
            StorageMsg::ReadingRollup { user, reply } => {
                let _ = reply.send(self.db.reading_rollup(&user));
            }
            StorageMsg::HistoryWebVisits {
                artifact_id,
                user,
                limit,
                reply,
            } => {
                let _ = reply.send(self.db.history_web_visits(&artifact_id, &user, limit));
            }
            StorageMsg::ReadingLastWebOpen { user, reply } => {
                let _ = reply.send(self.db.reading_last_web_open(&user));
            }
            StorageMsg::ReadingLastWebsiteOpen { user, reply } => {
                let _ = reply.send(self.db.reading_last_website_open(&user));
            }
            StorageMsg::ReadingPlaces { ids, user, reply } => {
                let _ = reply.send(self.db.reading_places(&ids, &user));
            }
            StorageMsg::ReadingLastSession {
                user,
                now_unix,
                reply,
            } => {
                let _ = reply.send(self.db.reading_last_session(&user, now_unix));
            }
            StorageMsg::ReadingTurn { turn, reply } => {
                let _ = reply.send(self.db.reading_turn(&turn));
            }
            StorageMsg::ReadingPlaceFromVisit {
                visit_id,
                reached_end,
                now_unix,
                reply,
            } => {
                let _ = reply.send(self.db.reading_place_from_visit(
                    visit_id,
                    reached_end,
                    now_unix,
                ));
            }
            StorageMsg::ReadingMark {
                artifact_id,
                user,
                mark,
                now_unix,
                reply,
            } => {
                let _ = reply.send(self.db.reading_mark(&artifact_id, &user, mark, now_unix));
            }
            StorageMsg::ReadingMarkLate {
                artifact_id,
                user,
                mark,
                at_unix,
                reply,
            } => {
                let _ = reply.send(
                    self.db
                        .reading_mark_late(&artifact_id, &user, mark, at_unix),
                );
            }
            StorageMsg::ReadingOpen {
                artifact_id,
                user,
                now_unix,
                reply,
            } => {
                let _ = reply.send(self.db.reading_open(&artifact_id, &user, now_unix));
            }
            StorageMsg::SetRecordsReading { on, reply } => {
                self.db.set_records_reading(on);
                let _ = reply.send(Ok(()));
            }
            StorageMsg::ReadingAnswersSeen {
                ids,
                user,
                now_unix,
                reply,
            } => {
                let _ = reply.send(self.db.reading_answers_seen(&ids, &user, now_unix));
            }
            StorageMsg::ReadingRollupForIds { ids, user, reply } => {
                let _ = reply.send(self.db.reading_rollup_for_ids(&ids, &user));
            }
            StorageMsg::FirstSeenInsertIgnore {
                artifact_id,
                ts,
                reply,
            } => {
                let _ = reply.send(self.db.first_seen_insert_ignore(&artifact_id, ts));
            }
            StorageMsg::FirstSeenForIds { ids, reply } => {
                let _ = reply.send(self.db.first_seen_for_ids(&ids));
            }
            StorageMsg::FirstSeenSeed { rows, reply } => {
                let _ = reply.send(self.db.first_seen_seed(&rows));
            }
            StorageMsg::EmbeddingModelGet { artifact_id, reply } => {
                let _ = reply.send(self.db.embedding_model_get(&artifact_id));
            }
            StorageMsg::EmbeddingModelCounts { model, reply } => {
                let _ = reply.send(self.db.embedding_model_counts(&model));
            }
            StorageMsg::EmbeddingModelImport { rows, reply } => {
                let _ = reply.send(self.db.embedding_model_import(&rows));
            }
            StorageMsg::FirstSeenIsEmpty { reply } => {
                let _ = reply.send(self.db.first_seen_is_empty());
            }
            StorageMsg::FirstSeenNewest { reply } => {
                let _ = reply.send(self.db.first_seen_newest());
            }
            StorageMsg::IdentityBackfill {
                operator,
                now_unix,
                reply,
            } => {
                // WRITE lane, no generation bump (sqlite side-channel only).
                let _ = reply.send(self.db.identity_backfill(&operator, now_unix));
            }
            StorageMsg::ListEntrySetUserOverride {
                entry_id,
                user,
                override_,
                now_unix,
                reply,
            } => {
                let _ = reply.send(self.db.list_entry_set_user_override(
                    &entry_id,
                    &user,
                    override_.as_deref(),
                    now_unix,
                ));
            }
            StorageMsg::ListEntryUserOverridesForList {
                list_id,
                user,
                reply,
            } => {
                let _ = reply.send(self.db.list_entry_user_overrides_for_list(&list_id, &user));
            }
            StorageMsg::HistoryOpensInWindow {
                from_unix,
                to_unix,
                limit,
                reply,
            } => {
                let _ = reply.send(self.db.history_opens_in_window(from_unix, to_unix, limit));
            }
            StorageMsg::HistoryCommentsInWindow {
                from_unix,
                to_unix,
                limit,
                reply,
            } => {
                let _ = reply.send(
                    self.db
                        .history_comments_in_window(from_unix, to_unix, limit),
                );
            }
            StorageMsg::HistoryCountsByDay {
                from_unix,
                to_unix,
                reply,
            } => {
                let _ = reply.send(self.db.history_counts_by_day(from_unix, to_unix));
            }
            StorageMsg::SharesInsert { row, reply } => {
                let _ = reply.send(self.db.shares_insert(&row));
            }
            StorageMsg::SharesList { reply } => {
                let _ = reply.send(self.db.shares_list());
            }
            StorageMsg::SharesGet { name, reply } => {
                let _ = reply.send(self.db.shares_get(&name));
            }
            StorageMsg::SharesGetByTarget { target, reply } => {
                let _ = reply.send(self.db.shares_get_by_target(&target));
            }
            StorageMsg::SharesDelete { name, reply } => {
                let _ = reply.send(self.db.shares_delete(&name));
            }
            StorageMsg::CorkboardAdd {
                artifact_id,
                now_unix,
                reply,
            } => {
                let _ = reply.send(self.db.corkboard_add(&artifact_id, now_unix));
            }
            StorageMsg::CorkboardRemove { artifact_id, reply } => {
                let _ = reply.send(self.db.corkboard_remove(&artifact_id));
            }
            StorageMsg::CorkboardList { reply } => {
                let _ = reply.send(self.db.corkboard_list());
            }
            StorageMsg::CorkboardCount { reply } => {
                let _ = reply.send(self.db.corkboard_count());
            }
            StorageMsg::PinnedMemoryAdd {
                artifact_id,
                now_unix,
                reply,
            } => {
                let _ = reply.send(self.db.pinned_memory_add(&artifact_id, now_unix));
            }
            StorageMsg::PinnedMemoryRemove { artifact_id, reply } => {
                let _ = reply.send(self.db.pinned_memory_remove(&artifact_id));
            }
            StorageMsg::PinnedMemoriesSet { reply } => {
                let _ = reply.send(self.db.pinned_memories_set());
            }
            StorageMsg::MemoryLinksFor { artifact_id, reply } => {
                let _ = reply.send(self.db.memory_links_for(&artifact_id));
            }
            StorageMsg::MemoryLinkAdd {
                artifact_id,
                linked_kb,
                now_unix,
                reply,
            } => {
                let _ = reply.send(self.db.memory_link_add(&artifact_id, &linked_kb, now_unix));
            }
            StorageMsg::MemoryLinkRemove {
                artifact_id,
                linked_kb,
                reply,
            } => {
                let _ = reply.send(self.db.memory_link_remove(&artifact_id, &linked_kb));
            }
            StorageMsg::MemoryLinksReplace {
                artifact_id,
                linked_kbs,
                global,
                now_unix,
                reply,
            } => {
                let _ = reply.send(self.db.memory_links_replace(
                    &artifact_id,
                    &linked_kbs,
                    global,
                    now_unix,
                ));
            }
            StorageMsg::MemoryLinksRemoveAll { artifact_id, reply } => {
                let _ = reply.send(self.db.memory_links_remove_all(&artifact_id));
            }
            StorageMsg::MemoryLinksAll { reply } => {
                let _ = reply.send(self.db.memory_links_all());
            }
            StorageMsg::MemoryLinksSeededHas { artifact_id, reply } => {
                let _ = reply.send(self.db.memory_links_seeded_has(&artifact_id));
            }
            StorageMsg::MemoryLinksSeededMark {
                artifact_id,
                now_unix,
                reply,
            } => {
                let _ = reply.send(self.db.memory_links_seeded_mark(&artifact_id, now_unix));
            }
            StorageMsg::MemoryVerdictSet { row, reply } => {
                let _ = reply.send(self.db.memory_verdict_set(&row));
            }
            StorageMsg::MemoryVerdictRemove {
                artifact_id,
                project,
                verdict,
                reply,
            } => {
                let _ = reply.send(
                    self.db
                        .memory_verdict_remove(&artifact_id, &project, verdict),
                );
            }
            StorageMsg::MemoryVerdictsAll { reply } => {
                let _ = reply.send(self.db.memory_verdicts_all());
            }
            // Reading lists (V0015) — all sqlite side-channel writes: no
            // bump_generation anywhere (the lance row-set and edges are
            // untouched; the gallery memo must survive list churn).
            StorageMsg::ListCreate {
                id,
                title,
                description,
                pinned,
                now_unix,
                reply,
            } => {
                let _ = reply.send(self.db.list_create(
                    &id,
                    &title,
                    description.as_deref(),
                    pinned,
                    now_unix,
                ));
            }
            StorageMsg::ListGet { id, reply } => {
                let _ = reply.send(self.db.list_get(&id));
            }
            StorageMsg::ListsAll { reply } => {
                let _ = reply.send(self.db.lists_all());
            }
            StorageMsg::ListUpdate {
                id,
                title,
                description,
                pinned,
                archived,
                now_unix,
                reply,
            } => {
                let _ = reply.send(self.db.list_update(
                    &id,
                    title.as_deref(),
                    &description,
                    pinned,
                    archived,
                    now_unix,
                ));
            }
            StorageMsg::ListDelete { id, reply } => {
                let _ = reply.send(self.db.list_delete(&id));
            }
            StorageMsg::ListEntryAdd {
                entry,
                pos,
                user,
                now_unix,
                reply,
            } => {
                let _ = reply.send(self.db.list_entry_add(&entry, &pos, &user, now_unix));
            }
            StorageMsg::ListEntriesForList { list_id, reply } => {
                let _ = reply.send(self.db.list_entries_for_list(&list_id));
            }
            StorageMsg::ListEntriesAll { reply } => {
                let _ = reply.send(self.db.list_entries_all());
            }
            StorageMsg::ListEntryUpdate {
                entry_id,
                note,
                anchor,
                read_override,
                user,
                now_unix,
                reply,
            } => {
                let _ = reply.send(self.db.list_entry_update(
                    &entry_id,
                    &note,
                    &anchor,
                    &read_override,
                    &user,
                    now_unix,
                ));
            }
            StorageMsg::ListEntryMove {
                list_id,
                entry_id,
                pos,
                now_unix,
                reply,
            } => {
                let _ = reply.send(self.db.list_entry_move(&list_id, &entry_id, &pos, now_unix));
            }
            StorageMsg::ListEntryRemove {
                list_id,
                entry_id,
                now_unix,
                reply,
            } => {
                let _ = reply.send(self.db.list_entry_remove(&list_id, &entry_id, now_unix));
            }
            StorageMsg::ListEntriesRemoveMany {
                list_id,
                entry_ids,
                now_unix,
                reply,
            } => {
                let _ = reply.send(
                    self.db
                        .list_entries_remove_many(&list_id, &entry_ids, now_unix),
                );
            }
            StorageMsg::ListEntriesForArtifact { artifact_id, reply } => {
                let _ = reply.send(self.db.list_entries_for_artifact(&artifact_id));
            }
            StorageMsg::ListEntriesSyncResolution { updates, reply } => {
                let _ = reply.send(self.db.list_entries_sync_resolution(&updates));
            }
            StorageMsg::ListImportEntries {
                list_id,
                mode,
                entries,
                user,
                now_unix,
                reply,
            } => {
                let _ = reply.send(
                    self.db
                        .list_import_entries(&list_id, mode, &entries, &user, now_unix),
                );
            }
            StorageMsg::SessionsUpsert { row, reply } => {
                let _ = reply.send(self.db.sessions_upsert(&row));
            }
            StorageMsg::SessionsDelete { artifact_id, reply } => {
                let _ = reply.send(self.db.sessions_delete(&artifact_id));
            }
            StorageMsg::SessionsList {
                only,
                limit,
                before,
                before_id,
                folder,
                q,
                named,
                project,
                substance,
                harness,
                collapse_logical,
                tree_collapsed,
                reply,
            } => {
                let _ = reply.send(self.db.sessions_list_of(
                    only.as_deref(),
                    limit,
                    before,
                    before_id,
                    folder.as_deref(),
                    q.as_deref(),
                    &named,
                    &project,
                    &substance,
                    &harness,
                    collapse_logical,
                    tree_collapsed,
                ));
            }
            StorageMsg::SessionsChain { session_id, reply } => {
                let _ = reply.send(self.db.sessions_chain(&session_id));
            }
            StorageMsg::SessionsSegmentCounts { keys, reply } => {
                let _ = reply.send(self.db.sessions_segment_counts(&keys));
            }
            StorageMsg::SessionsChildrenPage {
                root_of,
                parent_of,
                after,
                limit,
                reply,
            } => {
                let _ = reply.send(self.db.sessions_children_page(
                    root_of.as_deref(),
                    parent_of.as_deref(),
                    after.as_ref().map(|(a, s)| (*a, s.as_str())),
                    limit,
                ));
            }
            StorageMsg::SessionsChildrenCount {
                root_of,
                parent_of,
                reply,
            } => {
                let _ = reply.send(
                    self.db
                        .sessions_children_count(root_of.as_deref(), parent_of.as_deref()),
                );
            }
            StorageMsg::SessionsChildrenIds {
                root_of,
                parent_of,
                reply,
            } => {
                let _ = reply.send(
                    self.db
                        .sessions_children_ids(root_of.as_deref(), parent_of.as_deref()),
                );
            }
            StorageMsg::SessionsIdsWithPrefix {
                prefix,
                limit,
                reply,
            } => {
                let _ = reply.send(self.db.sessions_ids_with_prefix(&prefix, limit));
            }
            StorageMsg::SessionsRootOf { ids, reply } => {
                let _ = reply.send(self.db.sessions_root_of(&ids));
            }
            StorageMsg::SessionsChildCounts { ids, reply } => {
                let _ = reply.send(self.db.sessions_child_counts(&ids));
            }
            StorageMsg::SessionsFolders { twice, reply } => {
                let _ = reply.send(self.db.sessions_folders(&twice));
            }
            StorageMsg::SessionsRecallCoverage { since_unix, reply } => {
                let _ = reply.send(self.db.sessions_recall_coverage(since_unix));
            }
            StorageMsg::SessionsProjectsStats { rule, twice, reply } => {
                let _ = reply.send(self.db.sessions_projects_stats(&rule, &twice));
            }
            StorageMsg::SessionsProjectRows { reply } => {
                let _ = reply.send(self.db.sessions_project_rows());
            }
            StorageMsg::SessionsStartRows { reply } => {
                let _ = reply.send(self.db.sessions_start_rows());
            }
            StorageMsg::SessionsResearchRollup {
                project,
                substance,
                reply,
            } => {
                let _ = reply.send(self.db.sessions_research_rollup(&project, &substance));
            }
            StorageMsg::SessionsFunnelCounts {
                folder,
                project,
                substance,
                reply,
            } => {
                let _ = reply.send(self.db.sessions_funnel_counts(
                    folder.as_deref(),
                    &project,
                    &substance,
                ));
            }
            StorageMsg::SessionFilesInFolder { folder, reply } => {
                let _ = reply.send(self.db.session_files_in_folder(folder.as_deref()));
            }
            StorageMsg::SessionFilesReplace {
                artifact_id_session,
                files,
                reply,
            } => {
                let _ = reply.send(self.db.session_files_replace(&artifact_id_session, &files));
            }
            StorageMsg::SessionFilesForSession { session_id, reply } => {
                let _ = reply.send(self.db.session_files_for_session(&session_id));
            }
            StorageMsg::SessionFilesForArtifact {
                target_kb,
                target_artifact_id,
                reply,
            } => {
                let _ = reply.send(
                    self.db
                        .session_files_for_artifact(&target_kb, &target_artifact_id),
                );
            }
            StorageMsg::SessionFilesChangedInKb {
                target_kb,
                session_ids,
                reply,
            } => {
                let _ = reply.send(
                    self.db
                        .session_files_changed_in_kb(&target_kb, &session_ids),
                );
            }
            StorageMsg::SessionFilesPage {
                after,
                limit,
                reply,
            } => {
                let _ = reply.send(self.db.session_files_page(after.as_ref(), limit));
            }
            StorageMsg::SessionFilesRelink { rows, last, reply } => {
                let result = self.db.session_files_relink(&rows);
                if last {
                    self.bump_generation();
                }
                let _ = reply.send(result);
            }
            StorageMsg::SessionFilesForBasename { basename, reply } => {
                let _ = reply.send(self.db.session_files_for_basename(&basename));
            }
            StorageMsg::SessionsGetMany { session_ids, reply } => {
                let _ = reply.send(self.db.sessions_get_many(&session_ids));
            }
            StorageMsg::SessionsGetByArtifactIds {
                artifact_ids,
                reply,
            } => {
                let _ = reply.send(self.db.sessions_get_by_artifact_ids(&artifact_ids));
            }
            StorageMsg::SessionsInScope { scope, reply } => {
                let _ = reply.send(self.db.sessions_in_scope(&scope));
            }
            StorageMsg::SessionDecisionsReplace {
                artifact_id_session,
                decisions,
                reply,
            } => {
                let _ = reply.send(
                    self.db
                        .session_decisions_replace(&artifact_id_session, &decisions),
                );
            }
            StorageMsg::SessionDecisionsForSession { session_id, reply } => {
                let _ = reply.send(self.db.session_decisions_for_session(&session_id));
            }
            StorageMsg::SessionDecisionsForSessions { session_ids, reply } => {
                let _ = reply.send(self.db.session_decisions_for_sessions(&session_ids));
            }
            StorageMsg::SessionCommitsReplace {
                artifact_id_session,
                commits,
                reply,
            } => {
                let _ = reply.send(
                    self.db
                        .session_commits_replace(&artifact_id_session, &commits),
                );
            }
            StorageMsg::SessionCommitsForSession { session_id, reply } => {
                let _ = reply.send(self.db.session_commits_for_session(&session_id));
            }
            StorageMsg::SessionCommitsForSessions { session_ids, reply } => {
                let _ = reply.send(self.db.session_commits_for_sessions(&session_ids));
            }
            StorageMsg::SessionCommitsBySha { prefix, reply } => {
                let _ = reply.send(self.db.session_commits_by_sha_prefix(&prefix));
            }
            StorageMsg::SessionCommitsPage {
                since,
                limit,
                offset,
                reply,
            } => {
                let _ = reply.send(self.db.session_commits_page(since, limit, offset));
            }
            StorageMsg::SessionsActiveSince {
                since_unix,
                until_unix,
                limit,
                reply,
            } => {
                let _ = reply.send(match until_unix {
                    Some(until) => self.db.sessions_active_between(since_unix, until, limit),
                    None => self.db.sessions_active_since(since_unix, limit),
                });
            }
            StorageMsg::SessionsSetUsage {
                artifact_id,
                usage_json,
                only_missing,
                reply,
            } => {
                let result = self
                    .db
                    .sessions_set_usage(&artifact_id, &usage_json, only_missing);
                let _ = reply.send(result);
            }
            StorageMsg::SessionsSetOrigin {
                artifact_id,
                facts,
                reply,
            } => {
                let _ = reply.send(self.db.sessions_set_origin(&artifact_id, &facts));
            }
            StorageMsg::SessionsSetShared {
                artifact_id,
                shared_json,
                reply,
            } => {
                let _ = reply.send(self.db.sessions_set_shared(&artifact_id, &shared_json));
            }
            StorageMsg::SessionsSharedParts { reply } => {
                let _ = reply.send(self.db.sessions_shared_parts());
            }
            StorageMsg::SessionsLinkRows { ids, reply } => {
                let _ = reply.send(self.db.sessions_link_rows(&ids));
            }
            StorageMsg::SessionsLinkCaptures {
                after,
                limit,
                reply,
            } => {
                let _ = reply.send(self.db.sessions_link_captures(&after, limit));
            }
            StorageMsg::SessionsLinkNeighbours {
                session_id,
                since_unix,
                limit,
                reply,
            } => {
                let near = self
                    .db
                    .sessions_link_neighbours(&session_id, since_unix, limit);
                let _ = reply.send(near);
            }
            StorageMsg::SessionsUsageSince {
                since_unix,
                limit,
                reply,
            } => {
                let _ = reply.send(self.db.sessions_usage_since(since_unix, limit));
            }
            StorageMsg::SessionsUsageMissing {
                since_unix,
                limit,
                reply,
            } => {
                let _ = reply.send(self.db.sessions_usage_missing(since_unix, limit));
            }
            StorageMsg::SessionResearchReplace {
                artifact_id_session,
                research,
                reply,
            } => {
                let _ = reply.send(
                    self.db
                        .session_research_replace(&artifact_id_session, &research),
                );
            }
            StorageMsg::SessionResearchForSession { session_id, reply } => {
                let _ = reply.send(self.db.session_research_for_session(&session_id));
            }
            StorageMsg::SessionResearchForSessions { session_ids, reply } => {
                let _ = reply.send(self.db.session_research_for_sessions(&session_ids));
            }
            StorageMsg::SessionResearchByJob { ulid, reply } => {
                let _ = reply.send(self.db.session_research_by_job(&ulid));
            }
            StorageMsg::SessionsGet { session_id, reply } => {
                let _ = reply.send(self.db.sessions_get(&session_id));
            }
            StorageMsg::MemoryRecallsReplace {
                artifact_id,
                rows,
                reply,
            } => {
                let _ = reply.send(self.db.memory_recalls_replace(&artifact_id, &rows));
            }
            StorageMsg::MemoryRecallsAppend {
                session_id,
                rows,
                reply,
            } => {
                let _ = reply.send(self.db.memory_recalls_append(&session_id, &rows));
            }
            StorageMsg::MemoryRecallsCountsForIds {
                memory_kb,
                memory_ids,
                until_unix,
                reply,
            } => {
                let _ = reply.send(self.db.memory_recalls_counts_for_ids(
                    memory_kb.as_deref(),
                    &memory_ids,
                    until_unix,
                ));
            }
            StorageMsg::MemoryRecallsServedToSession {
                logical_sid,
                since_unix,
                reply,
            } => {
                let _ = reply.send(
                    self.db
                        .memory_recalls_served_to_session(&logical_sid, since_unix),
                );
            }
            StorageMsg::MemoryRecallsForSession { session_id, reply } => {
                let _ = reply.send(self.db.memory_recalls_for_session(&session_id));
            }
            StorageMsg::MemoryRecallsWeeklyForIds {
                memory_kb,
                memory_ids,
                now_unix,
                reply,
            } => {
                let _ = reply.send(self.db.memory_recalls_weekly_for_ids(
                    memory_kb.as_deref(),
                    &memory_ids,
                    now_unix,
                ));
            }
            StorageMsg::MemoryRecallsForMemory {
                memory_kb,
                memory_id,
                limit,
                reply,
            } => {
                let _ = reply.send(
                    self.db
                        .memory_recalls_for_memory(&memory_kb, &memory_id, limit),
                );
            }
            StorageMsg::MemoryCommitsReplace {
                artifact_id,
                rows,
                reply,
            } => {
                let _ = reply.send(self.db.memory_commits_replace(&artifact_id, &rows));
            }
            StorageMsg::MemoryCommitsForMemory {
                memory_id,
                limit,
                reply,
            } => {
                let _ = reply.send(self.db.memory_commits_for_memory(&memory_id, limit));
            }
            StorageMsg::SnapshotLatestHash { artifact_id, reply } => {
                let _ = reply.send(self.db.snapshot_latest_hash(&artifact_id));
            }
            StorageMsg::SnapshotInsert {
                artifact_id,
                content_hash,
                raw_source,
                captured_at,
                reply,
            } => {
                let _ = reply.send(self.db.snapshot_insert(
                    &artifact_id,
                    &content_hash,
                    &raw_source,
                    captured_at,
                ));
            }
            StorageMsg::SnapshotList {
                artifact_id,
                limit,
                reply,
            } => {
                let _ = reply.send(self.db.snapshot_list(&artifact_id, limit));
            }
            StorageMsg::SnapshotRaw {
                artifact_id,
                id,
                reply,
            } => {
                let _ = reply.send(self.db.snapshot_raw(&artifact_id, id));
            }
            StorageMsg::SnapshotPrune {
                artifact_id,
                keep,
                reply,
            } => {
                let _ = reply.send(self.db.snapshot_prune(&artifact_id, keep));
            }
            StorageMsg::SnapshotsDeleteForArtifact { artifact_id, reply } => {
                let _ = reply.send(self.db.snapshots_delete_for_artifact(&artifact_id));
            }
            StorageMsg::HistoryPurge { reply } => {
                let _ = reply.send(self.db.history_purge());
            }
            StorageMsg::RetentionPrune {
                now_unix,
                history_max_age_secs,
                reading_max_age_secs,
                reply,
            } => {
                let _ = reply.send(self.db.retention_prune(
                    now_unix,
                    history_max_age_secs,
                    reading_max_age_secs,
                ));
            }
            StorageMsg::DropKbData { reply } => {
                // Lance first — its deletes are append-only ops on the
                // table version log; sqlite's are committed in one
                // transaction. If lance fails the sqlite side never
                // runs (we'd otherwise leave the kb in a torn state
                // where the search index disagrees with the metadata).
                let result = async {
                    let lance_rows = self.storage.count_rows().await?;
                    self.storage.delete_all_rows().await?;
                    // The lance row-set is now emptied — bump BEFORE the
                    // sqlite purge so a purge failure (which makes this
                    // block `Err`) can't strand the gallery cache serving
                    // the just-dropped rows. Over-bumping on the err path
                    // is harmless (a spurious bump only discards a valid
                    // cache); a missed bump after a committed lance delete
                    // would serve stale rows until the next mutation.
                    self.bump_generation();
                    let sqlite_rows = self.db.purge_kb_data()?;
                    Ok((lance_rows, sqlite_rows))
                }
                .await;
                let _ = reply.send(result);
            }
            StorageMsg::Shutdown => unreachable!("handled in run()"),
            #[cfg(test)]
            StorageMsg::PanicForTest { reply: _reply } => {
                // Panic BEFORE replying: the `_reply` sender drops unsent as the
                // arm unwinds, so the caller sees the reply-lost path — exactly
                // the production failure mode R1a supervises.
                panic!("R1e deliberate handler panic");
            }
            #[cfg(test)]
            StorageMsg::SlowWriteForTest { ms, reply } => {
                // Occupies the single actor loop for `ms`, exactly as a slow
                // ingest write would — the whole point of the read-priority lane.
                tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
                let _ = reply.send(Ok(()));
            }
            #[cfg(test)]
            msg @ StorageMsg::ReadForTest { .. } => serve_lance_read(&self.storage, msg).await,
        }
    }
}

// --- Handle API --------------------------------------------------------------

impl StorageHandle {
    async fn send_and_await<T>(
        &self,
        build: impl FnOnce(oneshot::Sender<Result<T>>) -> StorageMsg,
    ) -> Result<T> {
        let (tx, rx) = oneshot::channel();
        let msg = build(tx);
        if let Some(tap) = &self.facts.tap {
            tap.record(&msg);
        }
        // SC4 — route to the read or write lane by message class. The caller
        // still awaits `rx` (which resolves only after the actor processes the
        // message), so this caller always reads its own write; only UNRELATED
        // concurrent reads may observe pre-backlog state (see the actor doc).
        let stamped = Stamped::new(msg);
        let lane = if is_read_lane(&stamped.msg) {
            &self.read_tx
        } else {
            &self.write_tx
        };
        lane.send(stamped)
            .await
            .map_err(|_| Error::Storage("storage actor closed".into()))?;
        rx.await
            .map_err(|_| Error::Storage("storage actor reply lost".into()))?
    }

    pub async fn upsert_source(
        &self,
        slug: SourceSlug,
        path: PathBuf,
        added_at_unix: i64,
    ) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::UpsertSource {
            slug,
            path,
            added_at_unix,
            reply,
        })
        .await
    }

    pub async fn set_source_paused(&self, slug: SourceSlug, paused: bool) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::SetSourcePaused {
            slug,
            paused,
            reply,
        })
        .await
    }

    pub async fn list_sources(&self) -> Result<Vec<SourceRow>> {
        self.send_and_await(|reply| StorageMsg::ListSources { reply })
            .await
    }

    /// X2 — record a per-file exclusion (source-relative, pre-normalised via
    /// [`crate::exclusions::normalize_rel`]). `false` = already excluded.
    pub async fn add_exclusion(
        &self,
        path: String,
        excluded_at_unix: i64,
        note: Option<String>,
    ) -> Result<bool> {
        self.send_and_await(|reply| StorageMsg::AddExclusion {
            path,
            excluded_at_unix,
            note,
            reply,
        })
        .await
    }

    /// X2 — drop a per-file exclusion. `false` = wasn't excluded.
    pub async fn remove_exclusion(&self, path: String) -> Result<bool> {
        self.send_and_await(|reply| StorageMsg::RemoveExclusion { path, reply })
            .await
    }

    /// X2 — every excluded path, newest first.
    pub async fn list_exclusions(&self) -> Result<Vec<ExclusionRow>> {
        self.send_and_await(|reply| StorageMsg::ListExclusions { reply })
            .await
    }

    pub async fn begin_run(&self, source_slug: SourceSlug, started_at_unix: i64) -> Result<RunId> {
        self.send_and_await(|reply| StorageMsg::BeginRun {
            source_slug,
            started_at_unix,
            reply,
        })
        .await
    }

    pub async fn finish_run(
        &self,
        run_id: RunId,
        ok_count: u32,
        err_count: u32,
        finished_at_unix: i64,
    ) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::FinishRun {
            run_id,
            ok_count,
            err_count,
            finished_at_unix,
            reply,
        })
        .await
    }

    /// [`Self::finish_run`] for one document that is stored and whose follow-up
    /// work is done: nothing is owed for it from here on.
    pub async fn finish_indexed_run(
        &self,
        run_id: RunId,
        artifact_id: String,
        finished_at_unix: i64,
    ) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::FinishIndexedRun {
            run_id,
            artifact_id,
            finished_at_unix,
            reply,
        })
        .await
    }

    /// Note the follow-up work of a batch before the batch is stored. Returns
    /// the ids that already owed it for the same bytes.
    pub async fn follow_ups_open(&self, rows: Vec<FollowUpRow>) -> Result<Vec<String>> {
        self.send_and_await(|reply| StorageMsg::FollowUpsOpen { rows, reply })
            .await
    }

    /// Count one more try at a document's follow-up work; returns the count.
    pub async fn follow_up_retry(&self, artifact_id: String) -> Result<u32> {
        self.send_and_await(|reply| StorageMsg::FollowUpRetry { artifact_id, reply })
            .await
    }

    /// Leave a document's follow-up work for the next reconcile pass.
    pub async fn follow_up_defer(&self, artifact_id: String) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::FollowUpDefer { artifact_id, reply })
            .await
    }

    /// Nothing is owed for this document any more.
    pub async fn follow_up_forget(&self, artifact_id: String) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::FollowUpForget { artifact_id, reply })
            .await
    }

    /// What an earlier run of the indexer left unfinished. For the indexer's
    /// start only: everything found is then marked as waiting.
    pub async fn follow_ups_take(&self) -> Result<FollowUpsTaken> {
        self.send_and_await(|reply| StorageMsg::FollowUpsTake { reply })
            .await
    }

    /// The follow-up work no run of the indexer has in hand.
    pub async fn follow_ups_waiting(&self) -> Result<Vec<FollowUpRow>> {
        self.send_and_await(|reply| StorageMsg::FollowUpsWaiting { reply })
            .await
    }

    /// Once per volume: owe the follow-up work of the `stored` documents an
    /// older binary left half done. Returns how many there are.
    pub async fn follow_ups_add_unfinished(&self, stored: Vec<FollowUpRow>) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::FollowUpsAddUnfinished { stored, reply })
            .await
    }

    pub async fn last_run_for_source(&self, slug: SourceSlug) -> Result<Option<RunRow>> {
        self.send_and_await(|reply| StorageMsg::LastRunForSource { slug, reply })
            .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn record_error(
        &self,
        kind: String,
        source_slug: SourceSlug,
        path: PathBuf,
        message: String,
        content_hash: Option<String>,
        created_at_unix: i64,
    ) -> Result<ErrorId> {
        self.send_and_await(|reply| StorageMsg::RecordError {
            kind,
            source_slug,
            path,
            message,
            content_hash,
            created_at_unix,
            reply,
        })
        .await
    }

    pub async fn clear_errors_for_path_hash(
        &self,
        path: PathBuf,
        new_content_hash: String,
    ) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::ClearErrorsForPathHash {
            path,
            new_content_hash,
            reply,
        })
        .await
    }

    pub async fn clear_errors_for_path(&self, path: PathBuf) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::ClearErrorsForPath { path, reply })
            .await
    }

    pub async fn dismiss_error(&self, id: ErrorId) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::DismissError { id, reply })
            .await
    }

    pub async fn list_open_errors(&self) -> Result<Vec<ErrorRow>> {
        self.send_and_await(|reply| StorageMsg::ListOpenErrors { reply })
            .await
    }

    pub async fn retry_count_for_path_hash(
        &self,
        path: PathBuf,
        content_hash: String,
    ) -> Result<u32> {
        self.send_and_await(|reply| StorageMsg::RetryCountForPathHash {
            path,
            content_hash,
            reply,
        })
        .await
    }

    pub async fn upsert_doc(&self, doc: Doc) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::UpsertDoc {
            doc: Box::new(doc),
            reply,
        })
        .await
    }

    /// GC-B7 — batched sibling of `upsert_doc`: one Lance `merge_insert` /
    /// manifest commit for the WHOLE slice instead of one per doc. See
    /// `StorageMsg::UpsertDocs` for the callers + rationale. `docs.is_empty()`
    /// is a cheap `Ok(())` (mirrors `Storage::upsert_docs`'s own guard).
    pub async fn upsert_docs(&self, docs: Vec<Doc>) -> Result<()> {
        if docs.is_empty() {
            return Ok(());
        }
        self.index_docs(docs, Vec::new()).await
    }

    /// [`Self::upsert_docs`] for the indexer: stores with the rows which model
    /// made their vectors.
    pub async fn index_docs(&self, docs: Vec<Doc>, models: Vec<EmbeddingModelRow>) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::UpsertDocs {
            docs,
            models,
            reply,
        })
        .await
    }

    pub async fn delete_doc(&self, id: ArtifactId) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::DeleteDoc { id, reply })
            .await
    }

    pub async fn delete_by_path(&self, path: PathBuf) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::DeleteByPath { path, reply })
            .await
    }

    /// R2 — cascade one artifact out of storage (lance + sqlite). The
    /// filesystem side is the caller's (`cascade::delete_artifact`).
    pub async fn cascade_delete_doc(
        &self,
        id: ArtifactId,
        path: PathBuf,
        mode: CascadeMode,
    ) -> Result<CascadeDbOutcome> {
        self.send_and_await(|reply| StorageMsg::CascadeDeleteDoc {
            id,
            path,
            mode,
            reply,
        })
        .await
    }

    /// F3a — append a moves intent row; returns its row id.
    pub async fn moves_insert_intent(
        &self,
        old_id: String,
        new_id: String,
        old_rel: String,
        new_rel: String,
        moved_at: i64,
    ) -> Result<i64> {
        self.send_and_await(|reply| StorageMsg::MovesInsertIntent {
            old_id,
            new_id,
            old_rel,
            new_rel,
            moved_at,
            reply,
        })
        .await
    }

    /// F3a — actor-atomic lance + sqlite rekey for one relocate or a batch in
    /// which no new id is another move's old id. Returns one result per move:
    /// the DISTINCT list_ids whose entries were rekeyed.
    pub async fn relocate_docs_storage(
        &self,
        moves: Vec<DocMove>,
        completed_at: i64,
    ) -> Result<Vec<Result<Vec<String>>>> {
        self.send_and_await(|reply| StorageMsg::RelocateDocs {
            moves,
            completed_at,
            reply,
        })
        .await
    }

    /// F3a — chain-aware moves lookup (old_id or old_rel → (new_id, new_rel)).
    pub async fn moves_lookup(&self, key: String) -> Result<Option<(String, String)>> {
        self.send_and_await(|reply| StorageMsg::MovesLookup { key, reply })
            .await
    }

    /// `(asked, id now)` of the documents these ids named between two times.
    pub async fn moves_named_between(
        &self,
        ids: Vec<String>,
        from: i64,
        until: i64,
    ) -> Result<Vec<(String, String)>> {
        self.send_and_await(|reply| StorageMsg::MovesNamedBetween {
            ids,
            from,
            until,
            reply,
        })
        .await
    }

    /// Every id the document that is now `id` has had, newest first.
    pub async fn moves_names_of(&self, id: String) -> Result<Vec<DocName>> {
        self.send_and_await(|reply| StorageMsg::MovesNamesOf { id, reply })
            .await
    }

    /// F3a — durable watcher-delete suppression for `old_rel`.
    pub async fn moves_suppresses_delete(
        &self,
        old_rel: String,
        now_unix: i64,
        grace_secs: i64,
    ) -> Result<bool> {
        self.send_and_await(|reply| StorageMsg::MovesSuppressesDelete {
            old_rel,
            now_unix,
            grace_secs,
            reply,
        })
        .await
    }

    /// F3a — incomplete moves rows (startup replay).
    pub async fn moves_list_incomplete(&self) -> Result<Vec<MoveRow>> {
        self.send_and_await(|reply| StorageMsg::MovesListIncomplete { reply })
            .await
    }

    /// F3a — mark a moves row completed (abandon path).
    pub async fn moves_mark_completed(&self, row_id: i64, completed_at: i64) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::MovesMarkCompleted {
            row_id,
            completed_at,
            reply,
        })
        .await
    }

    /// R2 — prune sqlite dependents whose artifact id is neither in `keep_ids`
    /// nor a document stored at the moment of the sweep.
    pub async fn sweep_orphans(
        &self,
        keep_ids: std::collections::HashSet<String>,
    ) -> Result<SweepOutcome> {
        self.send_and_await(|reply| StorageMsg::SweepOrphans { keep_ids, reply })
            .await
    }

    /// Check, before a full-text query, that it can answer from every column.
    /// Never builds an index and never waits for one: rows an index lacks are
    /// scanned, and the actor updates it in the background.
    pub async fn ensure_fts_index(&self) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::EnsureFtsIndex { reply })
            .await
    }

    /// Asked once per index generation: the listing of all corpora wants every
    /// count, and must not wait for the corpus that is busy storing documents.
    /// The generation is read before the count. A write in between moves it on,
    /// so the newer count is then kept under a number nobody asks for again.
    pub async fn count_rows(&self) -> Result<u64> {
        let generation = self.index_generation();
        let cached = *self
            .facts
            .row_count
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((_, rows)) = cached.filter(|(at, _)| *at == generation) {
            return Ok(rows);
        }
        let rows = self
            .send_and_await(|reply| StorageMsg::CountRows { reply })
            .await?;
        *self
            .facts
            .row_count
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some((generation, rows));
        Ok(rows)
    }

    /// Grows with every message that may have changed when a document arrived.
    /// Sync load.
    pub fn first_seen_writes(&self) -> u64 {
        self.facts.first_seen_writes.load(Ordering::Acquire)
    }

    /// When the newest document arrived (first indexed, unix seconds), `None`
    /// for an empty corpus. Kept like [`Self::count_rows`], and for the same
    /// listing, but by [`Self::first_seen_writes`]: the arrival is recorded
    /// after the row, so the index generation has moved on before it.
    pub async fn newest_doc_at(&self) -> Result<Option<i64>> {
        let writes = self.first_seen_writes();
        let kept = *self
            .facts
            .newest_doc_at
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((_, newest)) = kept.filter(|(at, _)| *at == writes) {
            return Ok(newest);
        }
        let newest = self
            .send_and_await(|reply| StorageMsg::FirstSeenNewest { reply })
            .await?;
        *self
            .facts
            .newest_doc_at
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some((writes, newest));
        Ok(newest)
    }

    /// GC-B2 — cumulative typed-decode skips since this kb's `Storage` was
    /// opened. See `StorageMsg::DecodeSkipCount`.
    pub async fn decode_skip_count(&self) -> Result<u64> {
        self.send_and_await(|reply| StorageMsg::DecodeSkipCount { reply })
            .await
    }

    /// GC-D1 — `typo_tolerance` see `Storage::bm25_query`. Existing callers
    /// (memory recall, recollect, the CLI) pass `false` to stay exact; the
    /// search route reads `[kb.*.search] typo_tolerance` off `KbContext`.
    pub async fn bm25_query(
        &self,
        q: String,
        limit: u32,
        typo_tolerance: bool,
    ) -> Result<Vec<DocSummary>> {
        self.bm25_query_in(q, limit, typo_tolerance, RowFilter::All)
            .await
    }

    /// [`Self::bm25_query`] over the rows `rows` admits.
    pub async fn bm25_query_in(
        &self,
        q: String,
        limit: u32,
        typo_tolerance: bool,
        rows: RowFilter,
    ) -> Result<Vec<DocSummary>> {
        self.send_and_await(|reply| StorageMsg::Bm25Query {
            q,
            limit,
            typo_tolerance,
            rows,
            reply,
        })
        .await
    }

    /// GSEARCH — see `Storage::boundary_candidates`. Exact match over the
    /// title and body columns, never `prompt`/`headings`/`code`, no typo fallback;
    /// the caller justifies each candidate before showing it.
    pub async fn boundary_candidates(
        &self,
        q: String,
        limit: u32,
    ) -> Result<Vec<crate::boundary_search::BoundaryCandidate>> {
        self.send_and_await(|reply| StorageMsg::BoundaryCandidates { q, limit, reply })
            .await
    }

    /// The rows with a word, or with one near it. See `Storage::rows_with_word`.
    pub async fn rows_with_word(&self, ask: WordAsk) -> Result<Vec<WordRow>> {
        self.send_and_await(|reply| StorageMsg::RowsWithWord { ask, reply })
            .await
    }

    pub async fn vector_query(&self, query_vec: Vec<f32>, limit: u32) -> Result<Vec<DocSummary>> {
        self.vector_query_in(query_vec, limit, RowFilter::All).await
    }

    /// [`Self::vector_query`] over the rows `rows` admits.
    pub async fn vector_query_in(
        &self,
        query_vec: Vec<f32>,
        limit: u32,
        rows: RowFilter,
    ) -> Result<Vec<DocSummary>> {
        self.send_and_await(|reply| StorageMsg::VectorQuery {
            query_vec,
            limit,
            rows,
            reply,
        })
        .await
    }

    pub async fn hybrid_query(
        &self,
        q: String,
        query_vec: Vec<f32>,
        limit: u32,
    ) -> Result<Vec<DocSummary>> {
        self.hybrid_query_in(q, query_vec, limit, RowFilter::All)
            .await
    }

    /// [`Self::hybrid_query`] over the rows `rows` admits.
    pub async fn hybrid_query_in(
        &self,
        q: String,
        query_vec: Vec<f32>,
        limit: u32,
        rows: RowFilter,
    ) -> Result<Vec<DocSummary>> {
        self.send_and_await(|reply| StorageMsg::HybridQuery {
            q,
            query_vec,
            limit,
            rows,
            reply,
        })
        .await
    }

    /// A ranked query over the rows of `ids`. See `Storage::ranked_among`.
    pub async fn ranked_among(
        &self,
        q: String,
        query_vec: Option<Vec<f32>>,
        limit: u32,
        rows: RowFilter,
        ids: Vec<String>,
    ) -> Result<Vec<DocSummary>> {
        self.send_and_await(|reply| StorageMsg::RankedAmong {
            q,
            query_vec,
            limit,
            rows,
            ids,
            reply,
        })
        .await
    }

    /// The rows a memory recall may use. See `Storage::recall_rows`.
    pub async fn recall_rows(
        &self,
        query: RecallQuery,
        limit: u32,
        filter: RecallFilter,
    ) -> Result<Vec<RecallRow>> {
        self.send_and_await(|reply| StorageMsg::RecallRows {
            query,
            limit,
            filter,
            reply,
        })
        .await
    }

    /// The vector counterpart of [`Self::ensure_fts_index`].
    pub async fn ensure_vector_index(&self) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::EnsureVectorIndex { reply })
            .await
    }

    pub async fn upsert_chunks(&self, doc_id: String, chunks: Vec<ChunkDoc>) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::UpsertChunks {
            doc_id,
            chunks,
            reply,
        })
        .await
    }

    /// F3a — list passage chunks for `doc_id` (including embeddings).
    pub async fn list_chunks_for_doc(&self, doc_id: String) -> Result<Vec<ChunkDoc>> {
        self.send_and_await(|reply| StorageMsg::ListChunksForDoc { doc_id, reply })
            .await
    }

    pub async fn chunk_vector_query(
        &self,
        query_vec: Vec<f32>,
        over_fetch: u32,
        limit: u32,
    ) -> Result<Vec<DocSummary>> {
        self.send_and_await(|reply| StorageMsg::ChunkVectorQuery {
            query_vec,
            over_fetch,
            limit,
            reply,
        })
        .await
    }

    /// The passage-vector counterpart of [`Self::ensure_fts_index`].
    pub async fn ensure_chunk_vector_index(&self) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::EnsureChunkVectorIndex { reply })
            .await
    }

    /// Block-on-completion wrapper around the actor's `CompactAll`. Held
    /// open until lance finishes compaction + version prune.
    /// Callers running this on startup typically spawn it on a
    /// background task so kb boot doesn't pay the wall-time.
    pub async fn compact_all(&self) -> Result<CompactStats> {
        self.send_and_await(|reply| StorageMsg::CompactAll { reply })
            .await
    }

    /// GC-B7 — same as `compact_all` but with an explicit retention window +
    /// `delete_unverified`, bypassing the safe production default. See
    /// `StorageMsg::CompactAllWithRetention` / `Storage::compact_all_with_retention`
    /// for the full rationale; exists for tests (and an eventual ops
    /// "vacuum now" verb) to exercise the physical-reclaim path
    /// deterministically.
    pub async fn compact_all_with_retention(
        &self,
        retention_minutes: i64,
        delete_unverified: bool,
    ) -> Result<CompactStats> {
        self.send_and_await(|reply| StorageMsg::CompactAllWithRetention {
            retention_minutes,
            delete_unverified,
            reply,
        })
        .await
    }

    pub async fn dataset_stats(&self) -> Result<DatasetStats> {
        self.send_and_await(|reply| StorageMsg::DatasetStats { reply })
            .await
    }

    pub async fn list_docs(&self, limit: u32) -> Result<Vec<DocSummary>> {
        self.list_docs_in(limit, RowFilter::All).await
    }

    /// [`Self::list_docs`] over the rows `rows` admits.
    pub async fn list_docs_in(&self, limit: u32, rows: RowFilter) -> Result<Vec<DocSummary>> {
        self.send_and_await(|reply| StorageMsg::ListDocs { limit, rows, reply })
            .await
    }

    /// N-track — slim list of `kb_category = 'note'` rows (incl. task
    /// counts). Read-only; does not bump the index generation.
    pub async fn list_notes(&self, limit: u32) -> Result<Vec<DocSummary>> {
        self.send_and_await(|reply| StorageMsg::ListNotes { limit, reply })
            .await
    }

    /// SRVMIN — slim list of the rows of one `kb_category` (id, title, path,
    /// category, mtime). Read-only; does not bump the index generation. The
    /// `limit` is applied in scan order, not newest-first.
    pub async fn list_docs_by_category(
        &self,
        category: &str,
        limit: u32,
    ) -> Result<Vec<DocSummary>> {
        let category = category.to_string();
        self.send_and_await(|reply| StorageMsg::ListDocsByCategory {
            category,
            limit,
            reply,
        })
        .await
    }

    /// KEPTPERF — the newest `cap` rows of one `kb_category` as
    /// `(mtime_unix, id, path)` (mtime descending, id ascending) plus whether
    /// more matched. Read-only; does not bump the index generation.
    pub async fn list_newest_by_category(
        &self,
        category: &str,
        cap: usize,
    ) -> Result<crate::storage::lance::NewestRows> {
        let category = category.to_string();
        self.send_and_await(|reply| StorageMsg::ListNewestByCategory {
            category,
            cap,
            reply,
        })
        .await
    }

    pub async fn list_supersede_targets(&self) -> Result<Vec<String>> {
        self.send_and_await(|reply| StorageMsg::ListSupersedeTargets { reply })
            .await
    }

    pub async fn list_content_hashes(&self) -> Result<Vec<ContentHashRow>> {
        self.send_and_await(|reply| StorageMsg::ListContentHashes { reply })
            .await
    }

    /// v0.33 X2 — seed projection for `doc_first_seen` bring-up.
    pub async fn list_first_seen_seed_rows(&self) -> Result<Vec<FirstSeenSeedRow>> {
        self.send_and_await(|reply| StorageMsg::ListFirstSeenSeedRows { reply })
            .await
    }

    /// Reconcile projection: every row's `(path, mtime_unix)`. Narrower than
    /// `list_docs` (path + mtime only, no sort) so the periodic reconcile
    /// pass's full-corpus scan occupies the single-writer actor for less
    /// time. Read-only; does not bump the index generation.
    pub async fn list_reconcile_rows(&self) -> Result<Vec<ReconcileRow>> {
        self.send_and_await(|reply| StorageMsg::ListReconcileRows { reply })
            .await
    }

    pub async fn get_by_id(&self, id: String) -> Result<Option<DocSummary>> {
        self.send_and_await(|reply| StorageMsg::GetById { id, reply })
            .await
    }

    /// MI-W2.4a — `kb memory log <id>`'s FORWARD hop (see
    /// `storage::lance::Storage::lineage_by_id`).
    pub async fn lineage_by_id(&self, id: String) -> Result<Option<DocSummary>> {
        self.send_and_await(|reply| StorageMsg::LineageById { id, reply })
            .await
    }

    /// MI-W2.4a — `kb memory log <id>`'s REVERSE hop (see
    /// `storage::lance::Storage::find_superseded_by`).
    pub async fn find_superseded_by(&self, target_id: String) -> Result<Vec<DocSummary>> {
        self.send_and_await(|reply| StorageMsg::FindSupersededBy { target_id, reply })
            .await
    }

    /// Batch exact-id lookup — one round-trip resolving many ids (see
    /// `storage::lance::Storage::get_by_ids`).
    pub async fn get_by_ids(&self, ids: Vec<String>) -> Result<Vec<DocSummary>> {
        self.send_and_await(|reply| StorageMsg::GetByIds { ids, reply })
            .await
    }

    /// Q-track (board B1) — batch FULL-body lookup for the search route's
    /// match-context snippet extraction (see `storage::lance::Storage::
    /// get_bodies_by_ids`).
    pub async fn get_bodies_by_ids(&self, ids: Vec<String>) -> Result<Vec<(String, String)>> {
        self.send_and_await(|reply| StorageMsg::GetBodiesByIds { ids, reply })
            .await
    }

    /// W2.3a — one doc's embedding vector (see `storage::lance::Storage::
    /// embedding_by_id`). The true-neighbors route's seed-vector lookup.
    pub async fn embedding_by_id(&self, id: String) -> Result<Option<Vec<f32>>> {
        self.send_and_await(|reply| StorageMsg::EmbeddingById { id, reply })
            .await
    }

    /// W2.3a — batch variant of `embedding_by_id` (see `storage::lance::
    /// Storage::embeddings_by_ids`).
    pub async fn embeddings_by_ids(&self, ids: Vec<String>) -> Result<Vec<EmbeddingPair>> {
        self.send_and_await(|reply| StorageMsg::EmbeddingsByIds { ids, reply })
            .await
    }

    /// W2.11 — one doc's stored generation prompt + capped byte size (see
    /// `storage::lance::Storage::prompt_by_id`). The prompt-browse route's
    /// read.
    pub async fn prompt_by_id(&self, id: String) -> Result<Option<(String, u32)>> {
        self.send_and_await(|reply| StorageMsg::PromptById { id, reply })
            .await
    }

    pub async fn get_by_source_path(&self, path: String) -> Result<Option<DocSummary>> {
        self.send_and_await(|reply| StorageMsg::GetBySourcePath { path, reply })
            .await
    }

    /// Batch exact-path lookup — one round-trip resolving many stored
    /// paths (see `storage::lance::Storage::get_by_source_paths`).
    pub async fn get_by_source_paths(&self, paths: Vec<String>) -> Result<Vec<DocSummary>> {
        self.send_and_await(|reply| StorageMsg::GetBySourcePaths { paths, reply })
            .await
    }

    /// Every doc whose stored path ends with `/<suffix>` (see
    /// `storage::lance::Storage::list_docs_by_path_suffix`).
    pub async fn list_docs_by_path_suffix(&self, suffix: String) -> Result<Vec<DocSummary>> {
        self.send_and_await(|reply| StorageMsg::ListDocsByPathSuffix { suffix, reply })
            .await
    }

    /// Every doc whose stored path starts with `dir`, taken literally; end it
    /// with `/` (see `storage::lance::Storage::list_docs_by_path_prefix`).
    pub async fn list_docs_by_path_prefix(&self, dir: String) -> Result<Vec<DocSummary>> {
        self.send_and_await(|reply| StorageMsg::ListDocsByPathPrefix { dir, reply })
            .await
    }

    /// Grows with every message that may have changed a document row. Unlike
    /// [`Self::index_generation`] it also moves when only an mtime is healed
    /// (`TouchMtimes`) and when a write fails, which can leave part of it
    /// behind, and it does not move for links. Sync load.
    pub fn doc_writes(&self) -> u64 {
        self.facts.doc_writes.load(Ordering::Acquire)
    }

    /// [`Self::list_docs_by_path_prefix`], kept until a document row changes:
    /// the Desk count is on every page and asks every corpus, most of which
    /// have an empty folder. One folder is kept, the last one asked for.
    ///
    /// The count is read before the rows. A write in between moves it on, so
    /// the newer rows are then kept under a number nobody asks for again.
    pub async fn docs_in_folder(&self, dir: String) -> Result<Arc<Vec<DocSummary>>> {
        let writes = self.doc_writes();
        {
            let kept = self
                .facts
                .folder_rows
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(kept) = kept.as_ref() {
                if kept.writes == writes && kept.dir == dir {
                    return Ok(Arc::clone(&kept.rows));
                }
            }
        }
        let rows = Arc::new(self.list_docs_by_path_prefix(dir.clone()).await?);
        *self
            .facts
            .folder_rows
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(FolderRows {
            writes,
            dir,
            rows: Arc::clone(&rows),
        });
        Ok(rows)
    }

    /// Drop what [`Self::docs_in_folder`], [`Self::count_rows`] and
    /// [`Self::newest_doc_at`] keep, so a test can compare a kept answer with a
    /// fresh one.
    #[doc(hidden)]
    pub fn forget_kept_rows(&self) {
        *self
            .facts
            .folder_rows
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        *self
            .facts
            .row_count
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        *self
            .facts
            .newest_doc_at
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// `(id, path, title)` of every doc, in the order of [`Self::list_docs`]
    /// (see `storage::lance::Storage::list_link_names`).
    pub async fn list_link_names(&self) -> Result<Vec<(String, String, String)>> {
        self.send_and_await(|reply| StorageMsg::ListLinkNames { reply })
            .await
    }

    pub async fn update_atlas(&self, rows: Vec<(String, f32, f32, i16)>) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::UpdateAtlas { rows, reply })
            .await
    }

    /// W1.B — replace the whole `atlas_labels` table with a fresh c-TF-IDF
    /// label set. See `crate::atlas_labels` for the compute + `Db::set_atlas_labels`
    /// for the storage shape.
    pub async fn set_atlas_labels(&self, labels: Vec<AtlasLabelRow>) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::SetAtlasLabels { labels, reply })
            .await
    }

    /// W1.B — every stored atlas label, ordered `(cluster, rank)`. Backs
    /// `GET /api/kb/{kb}/atlas/labels`.
    pub async fn atlas_labels(&self) -> Result<Vec<AtlasLabelRow>> {
        self.send_and_await(|reply| StorageMsg::GetAtlasLabels { reply })
            .await
    }

    /// W3 T-a — append one atlas time-lapse frame (V0028) and self-prune to
    /// `DEFAULT_ATLAS_FRAMES_KEEP`. `Ok(None)` means the geometry was
    /// bit-identical to the newest stored frame and nothing was written; see
    /// [`crate::storage::sqlite::Db::atlas_frame_insert`].
    pub async fn atlas_frame_insert(
        &self,
        frame: NewAtlasFrame,
        points: Vec<AtlasFramePoint>,
    ) -> Result<Option<i64>> {
        self.send_and_await(|reply| StorageMsg::AtlasSnapshotInsert {
            frame: Box::new(frame),
            points,
            reply,
        })
        .await
    }

    /// W3 T-a — frame metadata, newest first, capped at `limit`.
    pub async fn atlas_frames(&self, limit: u32) -> Result<Vec<AtlasFrameRow>> {
        self.send_and_await(|reply| StorageMsg::AtlasSnapshotsList { limit, reply })
            .await
    }

    /// W3 T-a — one frame's points, ordered by `artifact_id`.
    pub async fn atlas_frame_points(&self, snapshot_id: i64) -> Result<Vec<AtlasFramePoint>> {
        self.send_and_await(|reply| StorageMsg::AtlasSnapshotPoints { snapshot_id, reply })
            .await
    }

    /// W3 T-a — drop all but the newest `keep` frames. Returns frames
    /// deleted; their points cascade.
    pub async fn atlas_frames_prune(&self, keep: u32) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::AtlasSnapshotPrune { keep, reply })
            .await
    }

    /// Heal stale `(id, mtime_unix)` rows in one commit so the reconcile
    /// producer-side dedup stops re-emitting touched-but-unchanged files every
    /// pass. See [`crate::storage::lance::Storage::touch_mtimes`].
    pub async fn touch_mtimes(&self, rows: Vec<(String, i64)>) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::TouchMtimes { rows, reply })
            .await
    }

    /// OL FX1 — remove duplicate rows for one artifact id, keeping the
    /// newest; returns the surplus rows removed. See
    /// [`crate::storage::lance::Storage::dedupe_docs`].
    pub async fn dedupe_docs(&self) -> Result<u64> {
        self.send_and_await(|reply| StorageMsg::DedupeDocs { reply })
            .await
    }

    pub async fn list_embeddings(&self) -> Result<Vec<EmbeddingPair>> {
        self.send_and_await(|reply| StorageMsg::ListEmbeddings { reply })
            .await
    }

    pub async fn list_docs_with_atlas(&self, limit: u32) -> Result<Vec<DocSummary>> {
        self.send_and_await(|reply| StorageMsg::ListDocsWithAtlas { limit, reply })
            .await
    }

    pub async fn record_edges(
        &self,
        from_id: String,
        to_kinds: Vec<(String, String)>,
    ) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::RecordEdges {
            from_id,
            to_kinds,
            reply,
        })
        .await
    }

    /// DCB W1.A — replace an artifact's code-ref extraction; `Ok(true)` = the
    /// set actually changed (the caller uses it only for observability — the
    /// actor never bumps the index generation on this message).
    pub async fn record_code_refs(
        &self,
        header: CodeRefHeaderRow,
        refs: Vec<CodeRefRow>,
    ) -> Result<bool> {
        self.send_and_await(|reply| StorageMsg::RecordCodeRefs {
            header: Box::new(header),
            refs,
            reply,
        })
        .await
    }

    // --- CT-F5 corpus-health SLOs -----------------------------------------

    /// CT-F5 — `(total_hints, path_shaped_hints)` over `code_refs`. See
    /// `Db::code_ref_shape_counts` for the ONE definition of "path shaped".
    pub async fn code_ref_shape_counts(&self) -> Result<(u64, u64)> {
        self.send_and_await(|reply| StorageMsg::CodeRefShapeCounts { reply })
            .await
    }

    /// CT-F5 — distinct non-empty `kb_session` values in this corpus with
    /// their doc counts. Includes `memory-session` transcripts (unlike the
    /// `memory_count` reads) — see `Storage::kb_session_doc_counts`.
    pub async fn kb_session_doc_counts(&self) -> Result<std::collections::HashMap<String, u64>> {
        self.send_and_await(|reply| StorageMsg::KbSessionDocCounts { reply })
            .await
    }

    /// CT-F5 — which of `session_ids` have a `sessions` row in THIS kb.
    /// Callers fan this out across every kb on the daemon: `kb_session` is a
    /// cross-corpus hint (invariant #11), so a per-kb answer alone would call
    /// every memory an orphan.
    pub async fn session_ids_present(&self, session_ids: Vec<String>) -> Result<Vec<String>> {
        self.send_and_await(|reply| StorageMsg::SessionIdsPresent { session_ids, reply })
            .await
    }

    /// CT-F5 — newest `sessions.started_at`, `None` on an empty table.
    pub async fn sessions_newest_started_at(&self) -> Result<Option<i64>> {
        self.send_and_await(|reply| StorageMsg::SessionsNewestStartedAt { reply })
            .await
    }

    /// CT-F5 — `(marker_parsed, fallback_parsed, failed, censused_captures)`
    /// over the newest capture per session, NULL censuses excluded.
    pub async fn sessions_recall_census_totals(&self) -> Result<(u64, u64, u64, u64)> {
        self.send_and_await(|reply| StorageMsg::SessionsRecallCensusTotals { reply })
            .await
    }

    /// CT-F5 — persist one capture's CT-A3 recall parse census. Returns the
    /// rows updated; `0` (no `sessions` row for this artifact) is a designed
    /// no-op that leaves the census NULL.
    pub async fn sessions_set_recall_census(
        &self,
        artifact_id: String,
        marker_parsed: u32,
        fallback_parsed: u32,
        failed: u32,
    ) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::SessionsSetRecallCensus {
            artifact_id,
            marker_parsed,
            fallback_parsed,
            failed,
            reply,
        })
        .await
    }

    /// v0.44 X3 (A4.f6) — `(would_change, changed)` of the project-key
    /// backfill; `apply = false` writes nothing. See
    /// [`StorageMsg::SessionsBackfillProjectKey`].
    pub async fn sessions_backfill_project_key(&self, apply: bool) -> Result<(u64, u64)> {
        self.send_and_await(|reply| StorageMsg::SessionsBackfillProjectKey { apply, reply })
            .await
    }

    /// V0047 — `(would_change, changed, unmatched)` of the tree backfill
    /// (rows; rows; items); `apply = false` writes nothing. See
    /// [`StorageMsg::SessionsBackfillTree`].
    pub async fn sessions_backfill_tree(
        &self,
        apply: bool,
        items: Vec<crate::storage::sqlite::BackfillTreeItem>,
    ) -> Result<(u64, u64, u64)> {
        self.send_and_await(|reply| StorageMsg::SessionsBackfillTree {
            apply,
            items,
            reply,
        })
        .await
    }

    /// CT-F5 — append one snapshot run: one row per indicator, all sharing
    /// `taken_at_unix`. Append-only; there is no update or delete path.
    pub async fn slo_snapshot_append(
        &self,
        taken_at_unix: i64,
        indicators: Vec<crate::slo::SloIndicator>,
    ) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::SloSnapshotAppend {
            taken_at_unix,
            indicators,
            reply,
        })
        .await
    }

    /// CT-F5 — newest-first page over the append-only snapshot log.
    pub async fn slo_snapshots_list(&self, limit: u32) -> Result<Vec<SloSnapshotRow>> {
        self.send_and_await(|reply| StorageMsg::SloSnapshotsList { limit, reply })
            .await
    }

    /// DCB W1.A — one artifact's extraction. `None` = never scanned (distinct
    /// from a scan that found nothing).
    pub async fn code_refs_of(&self, artifact_id: String) -> Result<Option<CodeRefDoc>> {
        self.send_and_await(|reply| StorageMsg::CodeRefsOf { artifact_id, reply })
            .await
    }

    /// [`Self::code_refs_of`] for several artifacts in one message, keyed by
    /// id. Absent means never scanned, or unreadable (logged by the actor).
    pub async fn code_refs_of_many(
        &self,
        artifact_ids: Vec<String>,
    ) -> Result<HashMap<String, CodeRefDoc>> {
        self.send_and_await(|reply| StorageMsg::CodeRefsOfMany {
            artifact_ids,
            reply,
        })
        .await
    }

    /// DCB W1.A — keyset page over the corpus feed, ascending
    /// `(extracted_at, artifact_id)`.
    pub async fn code_refs_feed(
        &self,
        after: Option<(i64, String)>,
        limit: u32,
        with_refs: bool,
    ) -> Result<Vec<CodeRefDoc>> {
        self.send_and_await(|reply| StorageMsg::CodeRefsFeed {
            after,
            limit,
            with_refs,
            reply,
        })
        .await
    }

    /// CT-B3 — every doc citing `path` (exact `path_hint` match), complete
    /// (no cursor). Backs `?by_target=` on the feed route.
    pub async fn code_refs_by_target(
        &self,
        path: String,
        with_refs: bool,
    ) -> Result<Vec<CodeRefDoc>> {
        self.send_and_await(|reply| StorageMsg::CodeRefsByTarget {
            path,
            with_refs,
            reply,
        })
        .await
    }

    pub async fn edges_from(&self, start_id: String, max_depth: u32) -> Result<Vec<EdgeRow>> {
        self.send_and_await(|reply| StorageMsg::EdgesFrom {
            start_id,
            max_depth,
            reply,
        })
        .await
    }

    /// Inbound edges to `id` (depth 1) — the linkers. Reverse of the first
    /// hop of [`Self::edges_from`]; backs the backlink panels + CLI verbs.
    pub async fn backlinks_of(&self, id: String) -> Result<Vec<EdgeRow>> {
        self.send_and_await(|reply| StorageMsg::BacklinksOf { id, reply })
            .await
    }

    /// v0.6 B2 — bulk fetch (outbound, inbound) edge counts for every
    /// artifact that has at least one edge in this kb. The gallery's
    /// `list_docs` route joins the result into each `DocResponse`.
    pub async fn edge_counts(&self) -> Result<std::collections::HashMap<String, (u32, u32)>> {
        self.send_and_await(|reply| StorageMsg::EdgeCounts { reply })
            .await
    }

    /// All `kind = 'link'` edges in this kb as `(src, dst)` pairs.
    /// Backs the SPA atlas view's edge layer.
    pub async fn link_pairs(&self) -> Result<Vec<(String, String)>> {
        self.send_and_await(|reply| StorageMsg::LinkPairs { reply })
            .await
    }

    pub async fn clear_embeddings(&self) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::ClearEmbeddings { reply })
            .await
    }

    /// v0.6+ H1 — begin or resume an artifact-view visit. Returns
    /// `OpenResult { id, scroll_y, is_new_visit }`. The SPA detail route
    /// calls this on mount and posts the returned `scroll_y` to the
    /// iframe. The HTTP layer emits `history.recorded` SSE iff
    /// `is_new_visit`. `source` (GC-B5) is `Some("web")`/`Some("cli")`, or
    /// `None` to leave the column unset.
    pub async fn history_record_open(
        &self,
        artifact_id: String,
        now_unix: i64,
        source: Option<String>,
        user: String,
    ) -> Result<OpenResult> {
        self.send_and_await(|reply| StorageMsg::HistoryRecordOpen {
            artifact_id,
            now_unix,
            source,
            user,
            reply,
        })
        .await
    }

    /// v0.6+ H1 — UPDATE scroll position on an open visit. Returns
    /// rows-affected count; 0 means the visit_id doesn't exist or
    /// isn't an open-kind row (caller should 404).
    pub async fn history_update_scroll(
        &self,
        visit_id: i64,
        scroll_y: i64,
        scroll_max: i64,
        now_unix: i64,
    ) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::HistoryUpdateScroll {
            visit_id,
            scroll_y,
            scroll_max,
            now_unix,
            reply,
        })
        .await
    }

    /// v0.6+ H1 — record a search query with 5-second dedup.
    pub async fn history_record_search(
        &self,
        query: String,
        now_unix: i64,
        user: String,
    ) -> Result<i64> {
        self.send_and_await(|reply| StorageMsg::HistoryRecordSearch {
            query,
            now_unix,
            user,
            reply,
        })
        .await
    }

    /// v0.6+ H1 — record a new-comment event.
    pub async fn history_record_comment(
        &self,
        artifact_id: String,
        comment_id: String,
        now_unix: i64,
        user: String,
    ) -> Result<i64> {
        self.send_and_await(|reply| StorageMsg::HistoryRecordComment {
            artifact_id,
            comment_id,
            now_unix,
            user,
            reply,
        })
        .await
    }

    /// v0.40 TN2 — delete one comment's ledger row. Called on the single
    /// transition that must un-write history: a comment raised public and
    /// later flipped to a private note. Returns the rows deleted (0 = it
    /// never had one, the normal case for a note created private).
    pub async fn history_forget_comment(
        &self,
        artifact_id: String,
        comment_id: String,
    ) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::HistoryForgetComment {
            artifact_id,
            comment_id,
            reply,
        })
        .await
    }

    /// v0.6+ H1 — newest-first history list. `user = None` = all users.
    pub async fn history_list(
        &self,
        limit: u32,
        before_unix: Option<i64>,
        kind_filter: Option<String>,
        user: Option<String>,
    ) -> Result<Vec<HistoryRow>> {
        self.send_and_await(|reply| StorageMsg::HistoryList {
            limit,
            before_unix,
            kind_filter,
            user,
            reply,
        })
        .await
    }

    /// RP-track — UPSERT per-section reading dwell for a visit (cumulative,
    /// max-merged). Returns rows written.
    pub async fn reading_upsert_sections(
        &self,
        visit_id: i64,
        artifact_id: String,
        sections: Vec<SectionDwell>,
        now_unix: i64,
    ) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::ReadingUpsertSections {
            visit_id,
            artifact_id,
            sections,
            now_unix,
            reply,
        })
        .await
    }

    /// RP-track — set a visit's active_ms + stop-point. Rows-affected 0 =
    /// unknown visit (the reading endpoint's 404 gate).
    pub async fn reading_set_active(
        &self,
        visit_id: i64,
        active_ms: i64,
        last_section: Option<String>,
        now_unix: i64,
    ) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::ReadingSetActive {
            visit_id,
            active_ms,
            last_section,
            now_unix,
            reply,
        })
        .await
    }

    /// RP-track — a visit's resume baseline (seed-on-open).
    pub async fn reading_state_for_visit(&self, visit_id: i64) -> Result<ReadingResume> {
        self.send_and_await(|reply| StorageMsg::ReadingStateForVisit { visit_id, reply })
            .await
    }

    /// RP-track — section rows + visit roll-ups for an artifact's summary.
    /// `user = Some` scopes to that user's visits (v0.34 Y1).
    #[allow(clippy::type_complexity)]
    pub async fn reading_inputs_for_artifact(
        &self,
        artifact_id: String,
        user: Option<String>,
    ) -> Result<(
        Vec<crate::reading::ReadingSectionRow>,
        Vec<crate::reading::VisitRollup>,
    )> {
        self.send_and_await(|reply| StorageMsg::ReadingInputsForArtifact {
            artifact_id,
            user,
            reply,
        })
        .await
    }

    /// RP-track — batched section rows + visit roll-ups for a SET of
    /// artifacts, keyed by artifact id (ids with no reading rows are
    /// absent). One actor round-trip for the whole set; backs the
    /// reading-lists enrichment. `user = Some` scopes per-requester.
    #[allow(clippy::type_complexity)]
    pub async fn reading_inputs_for_artifacts(
        &self,
        artifact_ids: Vec<String>,
        user: Option<String>,
    ) -> Result<
        std::collections::HashMap<
            String,
            (
                Vec<crate::reading::ReadingSectionRow>,
                Vec<crate::reading::VisitRollup>,
            ),
        >,
    > {
        self.send_and_await(|reply| StorageMsg::ReadingInputsForArtifacts {
            artifact_ids,
            user,
            reply,
        })
        .await
    }

    /// v0.34 Y1 — distinct non-empty `history.user` values in this kb.
    pub async fn history_distinct_users(&self) -> Result<Vec<String>> {
        self.send_and_await(|reply| StorageMsg::HistoryDistinctUsers { reply })
            .await
    }

    /// RP-track — cheap reading state for recall enrichment.
    pub async fn reading_latest_for_artifact(
        &self,
        artifact_id: String,
        user: String,
    ) -> Result<Option<(u8, Option<String>, i64)>> {
        self.send_and_await(|reply| StorageMsg::ReadingLatestForArtifact {
            artifact_id,
            user,
            reply,
        })
        .await
    }

    /// RP-track — batched reading state for a set of ids (one
    /// window pass). Recall enrichment groups hits by kb and calls this once
    /// per kb instead of one round-trip per hit. Scoped to `user`.
    #[allow(clippy::type_complexity)]
    pub async fn reading_latest_for_ids(
        &self,
        artifact_ids: Vec<String>,
        user: String,
    ) -> Result<std::collections::HashMap<String, (u8, Option<String>, i64)>> {
        self.send_and_await(|reply| StorageMsg::ReadingLatestForIds {
            artifact_ids,
            user,
            reply,
        })
        .await
    }

    /// Q-track — batched read-state rollup for `user`: one entry per artifact
    /// they opened, read into or marked. State and percentage come from
    /// [`crate::reading::doc_state`].
    pub async fn reading_rollup(
        &self,
        user: String,
    ) -> Result<std::collections::HashMap<String, crate::reading::ReadRollup>> {
        self.send_and_await(|reply| StorageMsg::ReadingRollup { user, reply })
            .await
    }

    /// IDEA2 — the caller's own visits to one artifact, newest first
    /// by `(started_at, id)`, at most `limit`. READ lane, no generation bump.
    pub async fn history_web_visits(
        &self,
        artifact_id: String,
        user: String,
        limit: u32,
    ) -> Result<Vec<crate::reading::WebVisit>> {
        self.send_and_await(|reply| StorageMsg::HistoryWebVisits {
            artifact_id,
            user,
            limit,
            reply,
        })
        .await
    }

    /// IDEA2 — per artifact, the `started_at` of `user`'s own newest open, on
    /// the website or the reader surface. READ lane, no generation bump.
    pub async fn reading_last_web_open(
        &self,
        user: String,
    ) -> Result<std::collections::HashMap<String, i64>> {
        self.send_and_await(|reply| StorageMsg::ReadingLastWebOpen { user, reply })
            .await
    }

    /// Per artifact, the end of `user`'s newest visit on the website; reader
    /// visits do not count (they do not show new answers).
    pub async fn reading_last_website_open(
        &self,
        user: String,
    ) -> Result<std::collections::HashMap<String, i64>> {
        self.send_and_await(|reply| StorageMsg::ReadingLastWebsiteOpen { user, reply })
            .await
    }

    /// Tell the store whether this corpus records reading (`[kb.*]
    /// reading_progress`; on until told). Off, every read ignores the stored
    /// places. Called once at bring-up.
    pub async fn set_records_reading(&self, on: bool) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::SetRecordsReading { on, reply })
            .await
    }

    /// Where `user` is in one document. `None` without a row; after "mark as
    /// unread" the row shows the start of the document.
    pub async fn reading_place(
        &self,
        artifact_id: &str,
        user: &str,
    ) -> Result<Option<ReadingPlace>> {
        let ids = [artifact_id.to_string()];
        Ok(self.reading_places(&ids, user).await?.remove(artifact_id))
    }

    /// Batched [`Self::reading_place`]; an artifact without a row is absent.
    pub async fn reading_places(
        &self,
        ids: &[String],
        user: &str,
    ) -> Result<std::collections::HashMap<String, ReadingPlace>> {
        self.send_and_await(|reply| StorageMsg::ReadingPlaces {
            ids: ids.to_vec(),
            user: user.to_string(),
            reply,
        })
        .await
    }

    /// One page turn of the reader surface: visit, time, sections and place in
    /// one transaction. Safe to repeat. Returns the new place.
    pub async fn reading_turn(&self, turn: ReadingTurn) -> Result<ReadingPlace> {
        self.send_and_await(|reply| StorageMsg::ReadingTurn { turn, reply })
            .await
    }

    /// Move the person's place after a website beacon was stored for
    /// `visit_id` (the visit row names person and document).
    pub async fn reading_place_from_visit(
        &self,
        visit_id: i64,
        reached_end: bool,
        now_unix: i64,
    ) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::ReadingPlaceFromVisit {
            visit_id,
            reached_end,
            now_unix,
            reply,
        })
        .await
    }

    /// Set (`Some`) or clear (`None`) the read/unread mark of a document.
    /// Clearing an unread mark brings the earlier place back.
    pub async fn reading_mark(
        &self,
        artifact_id: &str,
        user: &str,
        mark: Option<ReadMark>,
        now: i64,
    ) -> Result<ReadingPlace> {
        self.send_and_await(|reply| StorageMsg::ReadingMark {
            artifact_id: artifact_id.to_string(),
            user: user.to_string(),
            mark,
            now_unix: now,
            reply,
        })
        .await
    }

    /// Set a mark that was made at `at` and is reported only now. A newer mark
    /// stays, and so does what was read since.
    pub async fn reading_mark_late(
        &self,
        artifact_id: &str,
        user: &str,
        mark: ReadMark,
        at: i64,
    ) -> Result<ReadingPlace> {
        self.send_and_await(|reply| StorageMsg::ReadingMarkLate {
            artifact_id: artifact_id.to_string(),
            user: user.to_string(),
            mark,
            at_unix: at,
            reply,
        })
        .await
    }

    /// Record a visit on the reader surface (source `reader`). Changes no
    /// place and no mark.
    pub async fn reading_open(&self, artifact_id: &str, user: &str, now: i64) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::ReadingOpen {
            artifact_id: artifact_id.to_string(),
            user: user.to_string(),
            now_unix: now,
            reply,
        })
        .await
    }

    /// Note that the replies in these documents have been seen up to `now`.
    pub async fn reading_answers_seen(&self, ids: &[String], user: &str, now: i64) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::ReadingAnswersSeen {
            ids: ids.to_vec(),
            user: user.to_string(),
            now_unix: now,
            reply,
        })
        .await
    }

    /// End of the newest visit that ended more than
    /// [`crate::reading::SESSION_GAP_SECS`] ago.
    pub async fn reading_last_session(&self, user: &str, now: i64) -> Result<Option<i64>> {
        self.send_and_await(|reply| StorageMsg::ReadingLastSession {
            user: user.to_string(),
            now_unix: now,
            reply,
        })
        .await
    }

    /// Q-track — [`Self::reading_rollup`] scoped to a candidate id set for
    /// `user`, so the search page's window scan is proportional to its page.
    pub async fn reading_rollup_for_ids(
        &self,
        ids: Vec<String>,
        user: String,
    ) -> Result<std::collections::HashMap<String, crate::reading::ReadRollup>> {
        self.send_and_await(|reply| StorageMsg::ReadingRollupForIds { ids, user, reply })
            .await
    }

    /// v0.34 X1 — idempotent identity backfill (WRITE; no generation bump).
    pub async fn identity_backfill(&self, operator: String, now_unix: i64) -> Result<u64> {
        self.send_and_await(|reply| StorageMsg::IdentityBackfill {
            operator,
            now_unix,
            reply,
        })
        .await
    }

    /// v0.34 X1 — set/clear per-user list read override.
    pub async fn list_entry_set_user_override(
        &self,
        entry_id: String,
        user: String,
        override_: Option<String>,
        now_unix: i64,
    ) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::ListEntrySetUserOverride {
            entry_id,
            user,
            override_,
            now_unix,
            reply,
        })
        .await
    }

    /// v0.34 X1 — per-user override map for a list (READ lane).
    pub async fn list_entry_user_overrides_for_list(
        &self,
        list_id: String,
        user: String,
    ) -> Result<std::collections::HashMap<String, String>> {
        self.send_and_await(|reply| StorageMsg::ListEntryUserOverridesForList {
            list_id,
            user,
            reply,
        })
        .await
    }

    /// v0.33 X2 — record first-indexed time (INSERT OR IGNORE).
    pub async fn first_seen_insert_ignore(&self, artifact_id: String, ts: i64) -> Result<bool> {
        self.send_and_await(|reply| StorageMsg::FirstSeenInsertIgnore {
            artifact_id,
            ts,
            reply,
        })
        .await
    }

    /// v0.33 X2 — batched first-indexed lookup.
    pub async fn first_seen_for_ids(
        &self,
        ids: Vec<String>,
    ) -> Result<std::collections::HashMap<String, i64>> {
        self.send_and_await(|reply| StorageMsg::FirstSeenForIds { ids, reply })
            .await
    }

    /// v0.33 X2 — bring-up bulk seed.
    pub async fn first_seen_seed(&self, rows: Vec<(String, i64)>) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::FirstSeenSeed { rows, reply })
            .await
    }

    /// v0.44 I1 (A3-7) — producer model of an artifact's stored vector.
    pub async fn embedding_model_get(&self, artifact_id: String) -> Result<Option<String>> {
        self.send_and_await(|reply| StorageMsg::EmbeddingModelGet { artifact_id, reply })
            .await
    }

    /// How many documents have no vector of `model` although they may have one
    /// of another ([`crate::embed::vectors_behind`]), and how many there are.
    /// The rows are counted first: a document is stored together with its
    /// record, so one that arrives in between is never counted as behind.
    pub async fn vectors_behind(&self, model: &crate::embed::ModelInfo) -> Result<(u64, u64)> {
        let docs = self.count_rows().await?;
        let name = model.name.to_string();
        let (live, other) = self
            .send_and_await(|reply| StorageMsg::EmbeddingModelCounts { model: name, reply })
            .await?;
        let behind = crate::embed::vectors_behind(model, docs, live, other);
        Ok((behind, docs))
    }

    /// v0.44 I1 (A3-7) — import the legacy sidecar map; returns rows inserted.
    pub async fn embedding_model_import(&self, rows: Vec<(String, String)>) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::EmbeddingModelImport { rows, reply })
            .await
    }

    /// v0.33 X2 — empty-table gate for the bring-up seed.
    pub async fn first_seen_is_empty(&self) -> Result<bool> {
        self.send_and_await(|reply| StorageMsg::FirstSeenIsEmpty { reply })
            .await
    }

    /// RP-track — open-visits in a [from,to] window (session readings).
    pub async fn history_opens_in_window(
        &self,
        from_unix: i64,
        to_unix: i64,
        limit: u32,
    ) -> Result<Vec<HistoryRow>> {
        self.send_and_await(|reply| StorageMsg::HistoryOpensInWindow {
            from_unix,
            to_unix,
            limit,
            reply,
        })
        .await
    }

    /// R8 — comment-creation events in a time window ("raised during").
    pub async fn history_comments_in_window(
        &self,
        from_unix: i64,
        to_unix: i64,
        limit: u32,
    ) -> Result<Vec<HistoryRow>> {
        self.send_and_await(|reply| StorageMsg::HistoryCommentsInWindow {
            from_unix,
            to_unix,
            limit,
            reply,
        })
        .await
    }

    /// W2.10 — per-day, per-kind event counts in a [from,to] window (the
    /// activity-calendar density grid). See `Db::history_counts_by_day` for
    /// the UTC-day grammar.
    pub async fn history_counts_by_day(
        &self,
        from_unix: i64,
        to_unix: i64,
    ) -> Result<Vec<DayKindCount>> {
        self.send_and_await(|reply| StorageMsg::HistoryCountsByDay {
            from_unix,
            to_unix,
            reply,
        })
        .await
    }

    /// kb share registry — insert or upsert a share row (keyed on name).
    pub async fn shares_insert(&self, row: ShareRow) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::SharesInsert {
            row: Box::new(row),
            reply,
        })
        .await
    }

    /// kb share registry — all shares, newest-first.
    pub async fn shares_list(&self) -> Result<Vec<ShareRow>> {
        self.send_and_await(|reply| StorageMsg::SharesList { reply })
            .await
    }

    /// kb share registry — one share by name.
    pub async fn shares_get(&self, name: String) -> Result<Option<ShareRow>> {
        self.send_and_await(|reply| StorageMsg::SharesGet { name, reply })
            .await
    }

    /// kb share registry — most-recent share for a target (drives --update).
    pub async fn shares_get_by_target(&self, target: String) -> Result<Option<ShareRow>> {
        self.send_and_await(|reply| StorageMsg::SharesGetByTarget { target, reply })
            .await
    }

    /// kb share registry — delete a share by name (revoke). Rows affected.
    pub async fn shares_delete(&self, name: String) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::SharesDelete { name, reply })
            .await
    }

    /// Corkboard (V0005) — pin an artifact. Returns `true` if a new row
    /// was inserted, `false` if the artifact was already pinned.
    pub async fn corkboard_add(&self, artifact_id: String, now_unix: i64) -> Result<bool> {
        self.send_and_await(|reply| StorageMsg::CorkboardAdd {
            artifact_id,
            now_unix,
            reply,
        })
        .await
    }

    /// Corkboard — unpin an artifact. Returns `true` if a row was
    /// deleted, `false` if it wasn't pinned.
    pub async fn corkboard_remove(&self, artifact_id: String) -> Result<bool> {
        self.send_and_await(|reply| StorageMsg::CorkboardRemove { artifact_id, reply })
            .await
    }

    /// Corkboard — read-only list, newest-first.
    pub async fn corkboard_list(&self) -> Result<Vec<CorkboardRow>> {
        self.send_and_await(|reply| StorageMsg::CorkboardList { reply })
            .await
    }

    /// Corkboard — cheap count for the Header anchor-pill badge.
    pub async fn corkboard_count(&self) -> Result<u64> {
        self.send_and_await(|reply| StorageMsg::CorkboardCount { reply })
            .await
    }

    /// Pinned memories (V0006) — pin a memory artifact in this kb.
    pub async fn pinned_memory_add(&self, artifact_id: String, now_unix: i64) -> Result<bool> {
        self.send_and_await(|reply| StorageMsg::PinnedMemoryAdd {
            artifact_id,
            now_unix,
            reply,
        })
        .await
    }

    /// Pinned memories — unpin.
    pub async fn pinned_memory_remove(&self, artifact_id: String) -> Result<bool> {
        self.send_and_await(|reply| StorageMsg::PinnedMemoryRemove { artifact_id, reply })
            .await
    }

    /// Pinned memories — full pinned-id set for the recall fan-out.
    pub async fn pinned_memories_set(&self) -> Result<std::collections::HashSet<String>> {
        self.send_and_await(|reply| StorageMsg::PinnedMemoriesSet { reply })
            .await
    }

    /// Memory links (V0010) — full link set for one memory.
    pub async fn memory_links_for(&self, artifact_id: String) -> Result<Vec<String>> {
        self.send_and_await(|reply| StorageMsg::MemoryLinksFor { artifact_id, reply })
            .await
    }

    /// Memory links — idempotent INSERT of one edge.
    pub async fn memory_link_add(
        &self,
        artifact_id: String,
        linked_kb: String,
        now_unix: i64,
    ) -> Result<bool> {
        self.send_and_await(|reply| StorageMsg::MemoryLinkAdd {
            artifact_id,
            linked_kb,
            now_unix,
            reply,
        })
        .await
    }

    /// Memory links — idempotent DELETE of one edge.
    pub async fn memory_link_remove(&self, artifact_id: String, linked_kb: String) -> Result<bool> {
        self.send_and_await(|reply| StorageMsg::MemoryLinkRemove {
            artifact_id,
            linked_kb,
            reply,
        })
        .await
    }

    /// Memory links — atomic replace of the link set.
    pub async fn memory_links_replace(
        &self,
        artifact_id: String,
        linked_kbs: Vec<String>,
        global: bool,
        now_unix: i64,
    ) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::MemoryLinksReplace {
            artifact_id,
            linked_kbs,
            global,
            now_unix,
            reply,
        })
        .await
    }

    /// Memory links — drop every edge + clear seeded tombstone for a
    /// memory. Paired with `process_delete` in the indexer.
    pub async fn memory_links_remove_all(&self, artifact_id: String) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::MemoryLinksRemoveAll { artifact_id, reply })
            .await
    }

    /// Memory links — bulk fetch (one scan per memory corpus per
    /// recall request).
    pub async fn memory_links_all(
        &self,
    ) -> Result<std::collections::HashMap<String, std::collections::HashSet<String>>> {
        self.send_and_await(|reply| StorageMsg::MemoryLinksAll { reply })
            .await
    }

    /// V0011 — has this memory ever been seeded?
    pub async fn memory_links_seeded_has(&self, artifact_id: String) -> Result<bool> {
        self.send_and_await(|reply| StorageMsg::MemoryLinksSeededHas { artifact_id, reply })
            .await
    }

    /// V0011 — mark a memory as seeded.
    pub async fn memory_links_seeded_mark(&self, artifact_id: String, now_unix: i64) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::MemoryLinksSeededMark {
            artifact_id,
            now_unix,
            reply,
        })
        .await
    }

    /// Memory verdicts (V0056) — keep one verdict of the owner.
    pub async fn memory_verdict_set(&self, row: MemoryVerdictRow) -> Result<bool> {
        self.send_and_await(|reply| StorageMsg::MemoryVerdictSet { row, reply })
            .await
    }

    /// Memory verdicts — take one back; `true` when there was one.
    pub async fn memory_verdict_remove(
        &self,
        artifact_id: String,
        project: String,
        verdict: MemoryVerdictKind,
    ) -> Result<bool> {
        self.send_and_await(|reply| StorageMsg::MemoryVerdictRemove {
            artifact_id,
            project,
            verdict,
            reply,
        })
        .await
    }

    /// Memory verdicts — every one of this kb, the newest first.
    pub async fn memory_verdicts_all(&self) -> Result<Vec<MemoryVerdictRow>> {
        self.send_and_await(|reply| StorageMsg::MemoryVerdictsAll { reply })
            .await
    }

    /// Reading lists (V0015) — create. `Conflict` on a title clash.
    pub async fn list_create(
        &self,
        id: String,
        title: String,
        description: Option<String>,
        pinned: bool,
        now_unix: i64,
    ) -> Result<ListRow> {
        self.send_and_await(|reply| StorageMsg::ListCreate {
            id,
            title,
            description,
            pinned,
            now_unix,
            reply,
        })
        .await
    }

    /// Reading lists — single-list lookup.
    pub async fn list_get(&self, id: String) -> Result<Option<ListRow>> {
        self.send_and_await(|reply| StorageMsg::ListGet { id, reply })
            .await
    }

    /// Reading lists — all lists, pinned-first then newest-touched.
    pub async fn lists_all(&self) -> Result<Vec<ListRow>> {
        self.send_and_await(|reply| StorageMsg::ListsAll { reply })
            .await
    }

    /// Reading lists — patch header fields. `Ok(None)` when missing.
    pub async fn list_update(
        &self,
        id: String,
        title: Option<String>,
        description: Patch<String>,
        pinned: Option<bool>,
        archived: Option<bool>,
        now_unix: i64,
    ) -> Result<Option<ListRow>> {
        self.send_and_await(|reply| StorageMsg::ListUpdate {
            id,
            title,
            description,
            pinned,
            archived,
            now_unix,
            reply,
        })
        .await
    }

    /// Reading lists — delete (entries cascade). `true` if removed.
    pub async fn list_delete(&self, id: String) -> Result<bool> {
        self.send_and_await(|reply| StorageMsg::ListDelete { id, reply })
            .await
    }

    /// Reading lists — insert one entry at a position.
    /// `user` stamps a read marker into `list_entry_user_state` when set.
    pub async fn list_entry_add(
        &self,
        entry: NewListEntry,
        pos: PositionSpec,
        user: String,
        now_unix: i64,
    ) -> Result<ListEntryRow> {
        self.send_and_await(|reply| StorageMsg::ListEntryAdd {
            entry,
            pos,
            user,
            now_unix,
            reply,
        })
        .await
    }

    /// Reading lists — one list's entries in display order.
    pub async fn list_entries_for_list(&self, list_id: String) -> Result<Vec<ListEntryRow>> {
        self.send_and_await(|reply| StorageMsg::ListEntriesForList { list_id, reply })
            .await
    }

    /// Reading lists — every entry in the kb.
    pub async fn list_entries_all(&self) -> Result<Vec<ListEntryRow>> {
        self.send_and_await(|reply| StorageMsg::ListEntriesAll { reply })
            .await
    }

    /// Reading lists — patch one entry's content fields.
    /// `read_override` routes to `list_entry_user_state` for `user`.
    pub async fn list_entry_update(
        &self,
        entry_id: String,
        note: Patch<String>,
        anchor: Patch<(String, Option<i64>)>,
        read_override: Patch<String>,
        user: String,
        now_unix: i64,
    ) -> Result<Option<ListEntryRow>> {
        self.send_and_await(|reply| StorageMsg::ListEntryUpdate {
            entry_id,
            note,
            anchor,
            read_override,
            user,
            now_unix,
            reply,
        })
        .await
    }

    /// Reading lists — reorder one entry within its list.
    pub async fn list_entry_move(
        &self,
        list_id: String,
        entry_id: String,
        pos: PositionSpec,
        now_unix: i64,
    ) -> Result<Option<ListEntryRow>> {
        self.send_and_await(|reply| StorageMsg::ListEntryMove {
            list_id,
            entry_id,
            pos,
            now_unix,
            reply,
        })
        .await
    }

    /// Reading lists — remove one entry (returns the removed row).
    pub async fn list_entry_remove(
        &self,
        list_id: String,
        entry_id: String,
        now_unix: i64,
    ) -> Result<Option<ListEntryRow>> {
        self.send_and_await(|reply| StorageMsg::ListEntryRemove {
            list_id,
            entry_id,
            now_unix,
            reply,
        })
        .await
    }

    /// v0.33 X3 — bulk-remove entry ids from a list in ONE transaction.
    pub async fn list_entries_remove_many(
        &self,
        list_id: String,
        entry_ids: Vec<String>,
        now_unix: i64,
    ) -> Result<Vec<ListEntryRow>> {
        self.send_and_await(|reply| StorageMsg::ListEntriesRemoveMany {
            list_id,
            entry_ids,
            now_unix,
            reply,
        })
        .await
    }

    /// Reading lists — entries targeting one artifact, across lists.
    pub async fn list_entries_for_artifact(
        &self,
        artifact_id: String,
    ) -> Result<Vec<ListEntryRow>> {
        self.send_and_await(|reply| StorageMsg::ListEntriesForArtifact { artifact_id, reply })
            .await
    }

    /// Reading lists — the ListAnchorHook's machine write (resolution
    /// state + word estimates). Never touches `updated_at`.
    pub async fn list_entries_sync_resolution(
        &self,
        updates: Vec<ResolutionUpdate>,
    ) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::ListEntriesSyncResolution { updates, reply })
            .await
    }

    /// Reading lists — bulk import in one transaction. Returns inserted.
    /// Read markers land in `list_entry_user_state` for `user`.
    pub async fn list_import_entries(
        &self,
        list_id: String,
        mode: ImportMode,
        entries: Vec<NewListEntry>,
        user: String,
        now_unix: i64,
    ) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::ListImportEntries {
            list_id,
            mode,
            entries,
            user,
            now_unix,
            reply,
        })
        .await
    }

    /// Sessions enrichment (V0008) — upsert one row. Best-effort
    /// caller: the indexer logs+drops on failure rather than failing
    /// the whole index pass (enrichment is a side-channel).
    pub async fn sessions_upsert(&self, row: SessionRow) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::SessionsUpsert {
            row: Box::new(row),
            reply,
        })
        .await
    }

    /// Sessions enrichment — drop a row. Paired with `delete_by_path`
    /// when a memory-session file is unlinked.
    pub async fn sessions_delete(&self, artifact_id: String) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::SessionsDelete { artifact_id, reply })
            .await
    }

    /// Sessions enrichment — newest-first list. `before`/`before_id` are
    /// the keyset cursor (see `Db::sessions_list`); `folder` (A1) narrows to
    /// one working directory; `q` (P6) is a keyword filter.
    // Same W3.A justification as `Db::sessions_list` (sqlite.rs) — this
    // wrapper mirrors its param list one-for-one.
    #[allow(clippy::too_many_arguments)]
    pub async fn sessions_list(
        &self,
        limit: u32,
        before: Option<i64>,
        before_id: Option<String>,
        folder: Option<String>,
        q: Option<String>,
        project: crate::sessions::ProjectFilter,
        substance: Vec<String>,
        harness: Vec<String>,
    ) -> Result<Vec<SessionRow>> {
        self.sessions_list_with(
            limit, before, before_id, folder, q, project, substance, harness, false, false,
        )
        .await
    }

    /// [`Self::sessions_list`] plus the V0045/seg1 `collapse_logical` switch
    /// (keep only the last part of each segmented session).
    #[allow(clippy::too_many_arguments)]
    pub async fn sessions_list_with(
        &self,
        limit: u32,
        before: Option<i64>,
        before_id: Option<String>,
        folder: Option<String>,
        q: Option<String>,
        project: crate::sessions::ProjectFilter,
        substance: Vec<String>,
        harness: Vec<String>,
        collapse_logical: bool,
        // A3 — `tree=collapsed` (see `Db::sessions_list_with`).
        tree_collapsed: bool,
    ) -> Result<Vec<SessionRow>> {
        self.sessions_list_of(
            None,
            limit,
            before,
            before_id,
            folder,
            q,
            Vec::new(),
            project,
            substance,
            harness,
            collapse_logical,
            tree_collapsed,
        )
        .await
    }

    /// [`Self::sessions_list_with`] over only the sessions `only` names (see
    /// `Db::sessions_list_of`).
    #[allow(clippy::too_many_arguments)]
    pub async fn sessions_list_of(
        &self,
        only: Option<Vec<String>>,
        limit: u32,
        before: Option<i64>,
        before_id: Option<String>,
        folder: Option<String>,
        q: Option<String>,
        named: Vec<String>,
        project: crate::sessions::ProjectFilter,
        substance: Vec<String>,
        harness: Vec<String>,
        collapse_logical: bool,
        tree_collapsed: bool,
    ) -> Result<Vec<SessionRow>> {
        self.send_and_await(|reply| StorageMsg::SessionsList {
            only,
            limit,
            before,
            before_id,
            folder,
            q,
            named,
            project,
            substance,
            harness,
            collapse_logical,
            tree_collapsed,
            reply,
        })
        .await
    }

    /// V0045/seg1 — the newest-capture parts of the logical session
    /// `session_id` belongs to, in chain order (see `Db::sessions_chain`).
    pub async fn sessions_chain(&self, session_id: String) -> Result<Vec<SegmentPart>> {
        self.send_and_await(|reply| StorageMsg::SessionsChain { session_id, reply })
            .await
    }

    /// V0045/seg1 — part counts per logical session key (see
    /// `Db::sessions_segment_counts`).
    pub async fn sessions_segment_counts(&self, keys: Vec<String>) -> Result<Vec<(String, u32)>> {
        self.send_and_await(|reply| StorageMsg::SessionsSegmentCounts { keys, reply })
            .await
    }
    /// A3 — one page of a session's children (see
    /// `Db::sessions_children_page`). Caller supplies exactly one of
    /// `root_of` / `parent_of`.
    #[allow(clippy::too_many_arguments)]
    pub async fn sessions_children_page(
        &self,
        root_of: Option<String>,
        parent_of: Option<String>,
        after: Option<(i64, String)>,
        limit: u32,
    ) -> Result<Vec<SessionRow>> {
        self.send_and_await(|reply| StorageMsg::SessionsChildrenPage {
            root_of,
            parent_of,
            after,
            limit,
            reply,
        })
        .await
    }

    /// A3 — the total number of a session's children (see
    /// `Db::sessions_children_count`).
    pub async fn sessions_children_count(
        &self,
        root_of: Option<String>,
        parent_of: Option<String>,
    ) -> Result<u64> {
        self.send_and_await(|reply| StorageMsg::SessionsChildrenCount {
            root_of,
            parent_of,
            reply,
        })
        .await
    }
    /// A3 — the ids of a session's children (see
    /// `Db::sessions_children_ids`).
    pub async fn sessions_children_ids(
        &self,
        root_of: Option<String>,
        parent_of: Option<String>,
    ) -> Result<Vec<String>> {
        self.send_and_await(|reply| StorageMsg::SessionsChildrenIds {
            root_of,
            parent_of,
            reply,
        })
        .await
    }

    /// BRIEF13 — `(session_id, harness, title)` of the newest-capture
    /// sessions whose id starts with `prefix` (see
    /// `Db::sessions_ids_with_prefix`).
    pub async fn sessions_ids_with_prefix(
        &self,
        prefix: String,
        limit: u32,
    ) -> Result<Vec<SessionIdPrefixRow>> {
        self.send_and_await(|reply| StorageMsg::SessionsIdsWithPrefix {
            prefix,
            limit,
            reply,
        })
        .await
    }

    /// A3 — resume targets per session id (see `Db::sessions_root_of`).
    pub async fn sessions_root_of(&self, ids: Vec<String>) -> Result<Vec<(String, String)>> {
        self.send_and_await(|reply| StorageMsg::SessionsRootOf { ids, reply })
            .await
    }

    /// A3 — children counts per root session id (see
    /// `Db::sessions_child_counts`).
    pub async fn sessions_child_counts(&self, ids: Vec<String>) -> Result<Vec<(String, u32)>> {
        self.send_and_await(|reply| StorageMsg::SessionsChildCounts { ids, reply })
            .await
    }

    /// Sessions enrichment — the folder facet: `(cwd, count, latest_started_at)`
    /// per distinct working directory, newest-active first. `twice` is what the
    /// sums leave out (see `Db::sessions_folders`).
    pub async fn sessions_folders(
        &self,
        twice: HashMap<String, Twice>,
    ) -> Result<Vec<FolderStats>> {
        self.send_and_await(|reply| StorageMsg::SessionsFolders { twice, reply })
            .await
    }

    /// v0.44 F10 — per-session recall-coverage inputs for sessions whose
    /// newest capture started at or after `since_unix`.
    pub async fn sessions_recall_coverage(
        &self,
        since_unix: i64,
    ) -> Result<Vec<RecallCoverageRow>> {
        self.send_and_await(|reply| StorageMsg::SessionsRecallCoverage { since_unix, reply })
            .await
    }

    /// W3.A/P4 — the `/api/sessions/projects` facet's per-project rollup.
    pub async fn sessions_projects_stats(
        &self,
        rule: crate::sessions::ProjectRule,
        twice: HashMap<String, Twice>,
    ) -> Result<Vec<ProjectStatsRow>> {
        self.send_and_await(|reply| StorageMsg::SessionsProjectsStats { rule, twice, reply })
            .await
    }

    /// R9 — research queries aggregated by (cwd, kind, query).
    pub async fn sessions_research_rollup(
        &self,
        project: crate::sessions::ProjectFilter,
        substance: Vec<String>,
    ) -> Result<Vec<ResearchRollupRow>> {
        self.send_and_await(|reply| StorageMsg::SessionsResearchRollup {
            project,
            substance,
            reply,
        })
        .await
    }

    /// R9 — the activity-funnel stage counts (optionally folder-scoped).
    pub async fn sessions_funnel_counts(
        &self,
        folder: Option<String>,
        project: crate::sessions::ProjectFilter,
        substance: Vec<String>,
    ) -> Result<FunnelCounts> {
        self.send_and_await(|reply| StorageMsg::SessionsFunnelCounts {
            folder,
            project,
            substance,
            reply,
        })
        .await
    }

    /// R9 — in-corpus touches for a folder (the funnel's `commented` stage).
    #[allow(clippy::type_complexity)]
    pub async fn session_files_in_folder(
        &self,
        folder: Option<String>,
    ) -> Result<Vec<(String, String, String)>> {
        self.send_and_await(|reply| StorageMsg::SessionFilesInFolder { folder, reply })
            .await
    }

    /// Sessions enrichment — lookup by Claude Code session id.
    pub async fn sessions_get(&self, session_id: String) -> Result<Option<SessionRow>> {
        self.send_and_await(|reply| StorageMsg::SessionsGet { session_id, reply })
            .await
    }

    /// Session files (V0017) — replace one session's edge set wholesale.
    /// Best-effort caller (the indexer's session-capture hook).
    pub async fn session_files_replace(
        &self,
        artifact_id_session: String,
        files: Vec<SessionFileRow>,
    ) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::SessionFilesReplace {
            artifact_id_session,
            files,
            reply,
        })
        .await
    }

    /// Session files — the per-session file manifest.
    pub async fn session_files_for_session(
        &self,
        session_id: String,
    ) -> Result<Vec<SessionFileRow>> {
        self.send_and_await(|reply| StorageMsg::SessionFilesForSession { session_id, reply })
            .await
    }

    /// Session files — the reverse "sessions that touched this artifact"
    /// lookup (A7) for one document of `target_kb`.
    pub async fn session_files_for_artifact(
        &self,
        target_kb: String,
        target_artifact_id: String,
    ) -> Result<Vec<SessionFileRow>> {
        self.send_and_await(|reply| StorageMsg::SessionFilesForArtifact {
            target_kb,
            target_artifact_id,
            reply,
        })
        .await
    }

    /// `(logical session id, target_artifact_id)` of every corpus file these
    /// sessions wrote or edited in `target_kb`.
    pub async fn session_files_changed_in_kb(
        &self,
        target_kb: String,
        session_ids: Vec<String>,
    ) -> Result<Vec<(String, String)>> {
        self.send_and_await(|reply| StorageMsg::SessionFilesChangedInKb {
            target_kb,
            session_ids,
            reply,
        })
        .await
    }

    /// One page of stored touches in primary-key order, for the relink pass.
    pub async fn session_files_page(
        &self,
        after: Option<SessionFileKey>,
        limit: u32,
    ) -> Result<Vec<StoredFileLink>> {
        self.send_and_await(|reply| StorageMsg::SessionFilesPage {
            after,
            limit,
            reply,
        })
        .await
    }

    /// Store recomputed links; returns how many rows changed. Pass `last` once,
    /// at the end of a pass that changed something: it moves the index
    /// generation.
    pub async fn session_files_relink(&self, rows: Vec<StoredFileLink>, last: bool) -> Result<u64> {
        self.send_and_await(|reply| StorageMsg::SessionFilesRelink { rows, last, reply })
            .await
    }

    /// R2 (`kb why`) — session edges matching a file basename.
    pub async fn session_files_for_basename(
        &self,
        basename: String,
    ) -> Result<Vec<SessionFileRow>> {
        self.send_and_await(|reply| StorageMsg::SessionFilesForBasename { basename, reply })
            .await
    }

    /// R2 (`kb why`) — batched session-metadata lookup for a set of ids.
    pub async fn sessions_get_many(&self, session_ids: Vec<String>) -> Result<Vec<SessionRow>> {
        self.send_and_await(|reply| StorageMsg::SessionsGetMany { session_ids, reply })
            .await
    }

    /// #11/recollect-R3 — resolve lance artifact ids to their sqlite session
    /// rows (the identity join; see [`StorageMsg::SessionsGetByArtifactIds`]).
    pub async fn sessions_get_by_artifact_ids(
        &self,
        artifact_ids: Vec<String>,
    ) -> Result<Vec<SessionRow>> {
        self.send_and_await(|reply| StorageMsg::SessionsGetByArtifactIds {
            artifact_ids,
            reply,
        })
        .await
    }

    /// The captures `scope` keeps. See `Db::sessions_in_scope`.
    pub async fn sessions_in_scope(&self, scope: SessionScope) -> Result<Vec<String>> {
        self.send_and_await(|reply| StorageMsg::SessionsInScope { scope, reply })
            .await
    }

    /// Session decisions (V0018/S9) — replace one session's decisions log.
    pub async fn session_decisions_replace(
        &self,
        artifact_id_session: String,
        decisions: Vec<SessionDecisionRow>,
    ) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::SessionDecisionsReplace {
            artifact_id_session,
            decisions,
            reply,
        })
        .await
    }

    /// Session decisions — the log for one session, in order.
    pub async fn session_decisions_for_session(
        &self,
        session_id: String,
    ) -> Result<Vec<SessionDecisionRow>> {
        self.send_and_await(|reply| StorageMsg::SessionDecisionsForSession { session_id, reply })
            .await
    }

    /// Session decisions — batched form (newest capture only, #11).
    pub async fn session_decisions_for_sessions(
        &self,
        session_ids: Vec<String>,
    ) -> Result<std::collections::HashMap<String, Vec<SessionDecisionRow>>> {
        self.send_and_await(|reply| StorageMsg::SessionDecisionsForSessions { session_ids, reply })
            .await
    }

    /// Session commits (V0019/P5) — replace one session's commits list.
    pub async fn session_commits_replace(
        &self,
        artifact_id_session: String,
        commits: Vec<SessionCommitRow>,
    ) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::SessionCommitsReplace {
            artifact_id_session,
            commits,
            reply,
        })
        .await
    }

    /// Session commits — the list for one session, in order.
    pub async fn session_commits_for_session(
        &self,
        session_id: String,
    ) -> Result<Vec<SessionCommitRow>> {
        self.send_and_await(|reply| StorageMsg::SessionCommitsForSession { session_id, reply })
            .await
    }

    /// Session commits — batched form (newest capture only, #11).
    pub async fn session_commits_for_sessions(
        &self,
        session_ids: Vec<String>,
    ) -> Result<std::collections::HashMap<String, Vec<SessionCommitRow>>> {
        self.send_and_await(|reply| StorageMsg::SessionCommitsForSessions { session_ids, reply })
            .await
    }

    /// kb-code Wave 0 (W0.6) — commits whose sha/sha_full starts with
    /// `prefix`, newest capture only (#11).
    pub async fn session_commits_by_sha_prefix(
        &self,
        prefix: String,
    ) -> Result<Vec<SessionCommitMatch>> {
        self.send_and_await(|reply| StorageMsg::SessionCommitsBySha { prefix, reply })
            .await
    }

    /// kb-code Wave 0 (W0.6) — the flat, offset-paginated `commit-map` bulk
    /// feed, newest capture only (#11).
    pub async fn session_commits_page(
        &self,
        since: Option<i64>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<CommitMapRow>> {
        self.send_and_await(|reply| StorageMsg::SessionCommitsPage {
            since,
            limit,
            offset,
            reply,
        })
        .await
    }

    /// OL IDEA5 — sessions with activity (`MAX(ended_at, started_at)`) after
    /// `since_unix`, newest activity first, newest capture only.
    pub async fn sessions_active_since(
        &self,
        since_unix: i64,
        limit: u32,
    ) -> Result<Vec<SessionRow>> {
        self.send_and_await(|reply| StorageMsg::SessionsActiveSince {
            since_unix,
            until_unix: None,
            limit,
            reply,
        })
        .await
    }

    /// The same for a window with an end: only sessions that had started
    /// before `until_unix`.
    pub async fn sessions_active_between(
        &self,
        since_unix: i64,
        until_unix: i64,
        limit: u32,
    ) -> Result<Vec<SessionRow>> {
        self.send_and_await(|reply| StorageMsg::SessionsActiveSince {
            since_unix,
            until_unix: Some(until_unix),
            limit,
            reply,
        })
        .await
    }

    /// V0053 — store one capture's usage by time; `only_missing` leaves a row
    /// that has it alone. Returns the rows written.
    pub async fn sessions_set_usage(
        &self,
        artifact_id: String,
        usage_json: String,
        only_missing: bool,
    ) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::SessionsSetUsage {
            artifact_id,
            usage_json,
            only_missing,
            reply,
        })
        .await
    }

    /// V0054 — store what one capture says of the session it was copied from
    /// (see `Db::sessions_set_origin`). Returns the rows written.
    pub async fn sessions_set_origin(
        &self,
        artifact_id: String,
        facts: OriginFacts,
    ) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::SessionsSetOrigin {
            artifact_id,
            facts: Box::new(facts),
            reply,
        })
        .await
    }

    /// V0055 — store what a capture shares with its family (see
    /// `Db::sessions_set_shared`).
    pub async fn sessions_set_shared(
        &self,
        artifact_id: String,
        shared_json: String,
    ) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::SessionsSetShared {
            artifact_id,
            shared_json,
            reply,
        })
        .await
    }

    /// V0055 — `(session_id, is_newest, shared_json)` of every capture that was
    /// compared (see `Db::sessions_shared_parts`).
    pub async fn sessions_shared_parts(&self) -> Result<Vec<(String, bool, String)>> {
        self.send_and_await(|reply| StorageMsg::SessionsSharedParts { reply })
            .await
    }

    /// V0054 — every capture with a link of any kind, of what it is linked to,
    /// and of `ids` (see `Db::sessions_link_rows`).
    pub async fn sessions_link_rows(&self, ids: Vec<String>) -> Result<Vec<LinkRow>> {
        self.send_and_await(|reply| StorageMsg::SessionsLinkRows { ids, reply })
            .await
    }

    /// V0054 — `(artifact_id, session_id, source_relative)` of the newest
    /// captures after `after`, a page at a time.
    pub async fn sessions_link_captures(
        &self,
        after: String,
        limit: u32,
    ) -> Result<Vec<(String, String, String)>> {
        self.send_and_await(|reply| StorageMsg::SessionsLinkCaptures {
            after,
            limit,
            reply,
        })
        .await
    }

    /// V0054 — the other sessions of the same tool and folder that were
    /// active since then (see `Db::sessions_link_neighbours`).
    pub async fn sessions_link_neighbours(
        &self,
        session_id: String,
        since_unix: i64,
        limit: u32,
    ) -> Result<Vec<String>> {
        self.send_and_await(|reply| StorageMsg::SessionsLinkNeighbours {
            session_id,
            since_unix,
            limit,
            reply,
        })
        .await
    }

    /// V0053 — the newest captures active at or after `since_unix` with their
    /// usage by time, latest activity first.
    pub async fn sessions_usage_since(
        &self,
        since_unix: i64,
        limit: u32,
    ) -> Result<Vec<SessionUsageRow>> {
        self.send_and_await(|reply| StorageMsg::SessionsUsageSince {
            since_unix,
            limit,
            reply,
        })
        .await
    }

    /// V0053 — `(artifact_id, source_relative)` of those never counted.
    pub async fn sessions_usage_missing(
        &self,
        since_unix: i64,
        limit: u32,
    ) -> Result<Vec<(String, String)>> {
        self.send_and_await(|reply| StorageMsg::SessionsUsageMissing {
            since_unix,
            limit,
            reply,
        })
        .await
    }

    /// R4 — session research: replace one session's research signals.
    pub async fn session_research_replace(
        &self,
        artifact_id_session: String,
        research: Vec<SessionResearchRow>,
    ) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::SessionResearchReplace {
            artifact_id_session,
            research,
            reply,
        })
        .await
    }

    /// R4 — session research: the signals for one session, in order.
    pub async fn session_research_for_session(
        &self,
        session_id: String,
    ) -> Result<Vec<SessionResearchRow>> {
        self.send_and_await(|reply| StorageMsg::SessionResearchForSession { session_id, reply })
            .await
    }

    /// R4 — session research: batched form (newest capture only, #11).
    pub async fn session_research_for_sessions(
        &self,
        session_ids: Vec<String>,
    ) -> Result<std::collections::HashMap<String, Vec<SessionResearchRow>>> {
        self.send_and_await(|reply| StorageMsg::SessionResearchForSessions { session_ids, reply })
            .await
    }

    /// W4/R8/ADD-2 — every `grok_job` research row (across every session in
    /// this kb) whose query equals `ulid` — the `by-job` join.
    pub async fn session_research_by_job(&self, ulid: String) -> Result<Vec<SessionResearchRow>> {
        self.send_and_await(|reply| StorageMsg::SessionResearchByJob { ulid, reply })
            .await
    }

    /// MI-W1.1 (revised) — replace one CAPTURE's full `memory_recalls` set
    /// (see `Db::memory_recalls_replace`'s doc comment). Best-effort caller
    /// (the `memory-recall-ledger` enrichment hook); `artifact_id` is that
    /// capture's own `sessions.artifact_id`, not the session id.
    pub async fn memory_recalls_replace(
        &self,
        artifact_id: String,
        rows: Vec<MemoryRecallRow>,
    ) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::MemoryRecallsReplace {
            artifact_id,
            rows,
            reply,
        })
        .await
    }

    /// V0042 — append one live-serve batch (see `Db::memory_recalls_append`).
    /// INSERT only; does not delete a capture's rows. Write-lane.
    pub async fn memory_recalls_append(
        &self,
        session_id: String,
        rows: Vec<ServedRecallRow>,
    ) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::MemoryRecallsAppend {
            session_id,
            rows,
            reply,
        })
        .await
    }

    /// MI-W1.1 — every recalled hit for one session id (test/debug read).
    pub async fn memory_recalls_for_session(
        &self,
        session_id: String,
    ) -> Result<Vec<MemoryRecallRow>> {
        self.send_and_await(|reply| StorageMsg::MemoryRecallsForSession { session_id, reply })
            .await
    }

    /// SG-Q3 — pairs already served to one logical session since `since_unix`.
    pub async fn memory_recalls_served_to_session(
        &self,
        logical_sid: String,
        since_unix: i64,
    ) -> Result<Vec<(String, String)>> {
        self.send_and_await(|reply| StorageMsg::MemoryRecallsServedToSession {
            logical_sid,
            since_unix,
            reply,
        })
        .await
    }

    /// MI-W1.2/W1.3 — aggregate recall stats for a batch of memory ids
    /// within THIS kb's `memory_recalls` table; `until_unix` leaves out later
    /// recalls.
    pub async fn memory_recalls_counts_for_ids(
        &self,
        memory_kb: Option<String>,
        memory_ids: Vec<String>,
        until_unix: Option<i64>,
    ) -> Result<Vec<MemoryRecallCount>> {
        self.send_and_await(|reply| StorageMsg::MemoryRecallsCountsForIds {
            memory_kb,
            memory_ids,
            until_unix,
            reply,
        })
        .await
    }

    /// MI-W4.2a — per-week injection histogram for a batch of memory ids
    /// within THIS kb's `memory_recalls` table (the `/memory` row
    /// sparkline's data source).
    pub async fn memory_recalls_weekly_for_ids(
        &self,
        memory_kb: Option<String>,
        memory_ids: Vec<String>,
        now_unix: i64,
    ) -> Result<Vec<MemoryRecallWeeklyRow>> {
        self.send_and_await(|reply| StorageMsg::MemoryRecallsWeeklyForIds {
            memory_kb,
            memory_ids,
            now_unix,
            reply,
        })
        .await
    }

    /// CT-B2 — every session that recalled ONE memory within THIS kb's
    /// `memory_recalls` table, newest-first. The `recalled-by` route fans
    /// this out across every kb on the daemon (invariant #28).
    pub async fn memory_recalls_for_memory(
        &self,
        memory_kb: String,
        memory_id: String,
        limit: u32,
    ) -> Result<Vec<MemoryRecalledByRow>> {
        self.send_and_await(|reply| StorageMsg::MemoryRecallsForMemory {
            memory_kb,
            memory_id,
            limit,
            reply,
        })
        .await
    }

    /// CT-F1 — replace THIS CAPTURE's `memory_commits` claims (V0038). The
    /// `memory-commit-ledger` enrichment hook's ONLY write, and like every
    /// hook it goes through the actor, never sqlite directly (kb-core
    /// invariant #2).
    pub async fn memory_commits_replace(
        &self,
        artifact_id: String,
        rows: Vec<MemoryCommitRow>,
    ) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::MemoryCommitsReplace {
            artifact_id,
            rows,
            reply,
        })
        .await
    }

    /// CT-F1 — every commit that cited ONE memory within THIS kb's
    /// `memory_commits` table, newest-first. The `commits` route fans this
    /// out across every kb on the daemon (invariant #28).
    pub async fn memory_commits_for_memory(
        &self,
        memory_id: String,
        limit: u32,
    ) -> Result<Vec<MemoryCommitRow>> {
        self.send_and_await(|reply| StorageMsg::MemoryCommitsForMemory {
            memory_id,
            limit,
            reply,
        })
        .await
    }

    /// Artifact snapshots (V0013, Track V) — latest stored content hash for
    /// an artifact (the capture hook's dedup gate). Best-effort caller.
    pub async fn snapshot_latest_hash(&self, artifact_id: String) -> Result<Option<String>> {
        self.send_and_await(|reply| StorageMsg::SnapshotLatestHash { artifact_id, reply })
            .await
    }

    /// Artifact snapshots — append one revision.
    pub async fn snapshot_insert(
        &self,
        artifact_id: String,
        content_hash: String,
        raw_source: String,
        captured_at: i64,
    ) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::SnapshotInsert {
            artifact_id,
            content_hash,
            raw_source,
            captured_at,
            reply,
        })
        .await
    }

    /// Artifact snapshots — newest-first metadata for the timeline list.
    pub async fn snapshot_list(
        &self,
        artifact_id: String,
        limit: u32,
    ) -> Result<Vec<SnapshotMeta>> {
        self.send_and_await(|reply| StorageMsg::SnapshotList {
            artifact_id,
            limit,
            reply,
        })
        .await
    }

    /// Artifact snapshots — one revision's verbatim source, by row id.
    /// `None` when the row belongs to another artifact.
    pub async fn snapshot_raw(&self, artifact_id: String, id: i64) -> Result<Option<String>> {
        self.send_and_await(|reply| StorageMsg::SnapshotRaw {
            artifact_id,
            id,
            reply,
        })
        .await
    }

    /// Artifact snapshots — prune to the newest `keep` per artifact.
    pub async fn snapshot_prune(&self, artifact_id: String, keep: u32) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::SnapshotPrune {
            artifact_id,
            keep,
            reply,
        })
        .await
    }

    /// Artifact snapshots — drop all for an artifact (delete pass).
    pub async fn snapshots_delete_for_artifact(&self, artifact_id: String) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::SnapshotsDeleteForArtifact { artifact_id, reply })
            .await
    }

    /// v0.14 S3 — list lance rows whose `kb_session` matches.
    pub async fn list_docs_with_kb_session(
        &self,
        session_id: String,
        limit: u32,
    ) -> Result<Vec<DocSummary>> {
        self.send_and_await(|reply| StorageMsg::ListDocsWithKbSession {
            session_id,
            limit,
            reply,
        })
        .await
    }

    /// CT-A1 (U3 parse-back) — list lance rows whose `kb_source_kb`/
    /// `kb_source_artifact` name a given origin artifact (the reverse of
    /// `MemoryProvenance`).
    pub async fn list_docs_with_kb_source_artifact(
        &self,
        source_kb: String,
        source_artifact: String,
        limit: u32,
    ) -> Result<Vec<DocSummary>> {
        self.send_and_await(|reply| StorageMsg::ListDocsWithKbSourceArtifact {
            source_kb,
            source_artifact,
            limit,
            reply,
        })
        .await
    }

    /// S5 admin — wipe the history table. Returns rows deleted.
    pub async fn history_purge(&self) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::HistoryPurge { reply })
            .await
    }

    /// R3 (v0.24) — opt-in age-based retention prune. Deletes history +
    /// reading_sections rows older than the given windows (each `None` =
    /// keep forever). Returns total rows deleted. See `Db::retention_prune`.
    pub async fn retention_prune(
        &self,
        now_unix: i64,
        history_max_age_secs: Option<i64>,
        reading_max_age_secs: Option<i64>,
    ) -> Result<usize> {
        self.send_and_await(|reply| StorageMsg::RetentionPrune {
            now_unix,
            history_max_age_secs,
            reading_max_age_secs,
            reply,
        })
        .await
    }

    /// S5 admin — drop every transient row for a kb (lance + sqlite
    /// history/errors/edges). Preserves shares + `.review/*` per the
    /// per-fn docs (external state + user state respectively).
    /// Returns `(lance_rows_deleted, sqlite_rows_deleted)`.
    pub async fn drop_kb_data(&self) -> Result<(u64, usize)> {
        self.send_and_await(|reply| StorageMsg::DropKbData { reply })
            .await
    }

    /// Best-effort shutdown signal; the actor breaks out of `run()` and the
    /// task returns. Subsequent sends fail with "storage actor closed".
    pub async fn shutdown(&self) {
        // SC4 — Shutdown rides the WRITE lane so it stays FIFO-ordered behind
        // writes enqueued before it (they land first); the read lane must not
        // let a later read jump ahead of a pending shutdown's write ordering.
        let _ = self.write_tx.send(Stamped::new(StorageMsg::Shutdown)).await;
    }

    /// R1e — test-only: dispatch the deliberately-panicking message and await
    /// its (lost) reply. Returns the reply-lost error the panic produces.
    #[cfg(test)]
    async fn panic_for_test(&self) -> Result<()> {
        self.send_and_await(|reply| StorageMsg::PanicForTest { reply })
            .await
    }

    /// SC4 test helper — enqueue a message onto its classified lane WITHOUT
    /// awaiting the reply, returning the receiver. Uses `try_send` (never
    /// awaits) so a `#[tokio::test]` current-thread runtime can stage a full,
    /// deterministic backlog before the actor task ever runs — the two-lane
    /// scheduling tests depend on nothing draining mid-enqueue.
    #[cfg(test)]
    fn send_no_wait<T>(
        &self,
        build: impl FnOnce(oneshot::Sender<Result<T>>) -> StorageMsg,
    ) -> oneshot::Receiver<Result<T>> {
        let (tx, rx) = oneshot::channel();
        let stamped = Stamped::new(build(tx));
        let lane = if is_read_lane(&stamped.msg) {
            &self.read_tx
        } else {
            &self.write_tx
        };
        lane.try_send(stamped)
            .unwrap_or_else(|_| panic!("send_no_wait: lane full (raise CHANNEL_CAPACITY)"));
        rx
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn handle() -> (StorageHandle, tempfile::TempDir) {
        let tmp = tempfile::tempdir().unwrap();
        let lance = tmp.path().join("lance");
        let sqlite = tmp.path().join("index.db");
        let h = StorageActor::spawn(lance, sqlite, None).await.unwrap();
        (h, tmp)
    }

    #[tokio::test]
    async fn round_trip_source_and_run() {
        let (h, _tmp) = handle().await;
        let slug = SourceSlug::from_path(std::path::Path::new("/tmp/canon"));

        h.upsert_source(slug.clone(), "/tmp/canon".into(), 1700000000)
            .await
            .unwrap();

        let sources = h.list_sources().await.unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].raw_slug, slug.as_str());

        let run = h.begin_run(slug.clone(), 1700000100).await.unwrap();
        h.finish_run(run.clone(), 5, 0, 1700000200).await.unwrap();

        let last = h.last_run_for_source(slug).await.unwrap().unwrap();
        assert_eq!(last.id, run.as_str());
        assert_eq!(last.ok_count, 5);
    }

    /// R1a/R1e — per-message panic supervision. A message whose handler
    /// panics must (a) surface the reply-lost error to its in-flight caller
    /// and (b) NOT kill the actor task: the very next operation on the same
    /// handle must still succeed, proving the `run()` loop caught the unwind
    /// and kept draining the channel (pre-R1 the task died and every later
    /// call got "storage actor closed" until daemon restart).
    #[tokio::test]
    async fn handler_panic_is_supervised_actor_survives() {
        let (h, _tmp) = handle().await;

        // A poisoned message: its caller sees the reply-lost path…
        let err = h.panic_for_test().await.unwrap_err();
        match err {
            Error::Storage(msg) => {
                assert!(
                    msg.contains("reply lost"),
                    "expected reply-lost error, got: {msg}"
                );
            }
            other => panic!("expected Error::Storage(reply lost), got {other:?}"),
        }

        // …and the actor is still alive: a normal roundtrip succeeds.
        h.upsert_doc(Doc::placeholder("survivor", "/tmp/s.html"))
            .await
            .expect("actor survived the panic and handled the next message");
        let docs = h.list_docs(10).await.expect("read after panic works");
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0].id, "survivor");
    }

    /// Tells when a [`gated`] read runs and lets it end.
    struct Gate {
        running: oneshot::Receiver<()>,
        open: oneshot::Sender<()>,
    }

    /// The work of a lance read that ends when told to.
    fn gated() -> (futures::future::BoxFuture<'static, ()>, Gate) {
        let (started, running) = oneshot::channel();
        let (open, opened) = oneshot::channel::<()>();
        let work = async move {
            let _ = started.send(());
            let _ = opened.await;
        };
        (Box::pin(work), Gate { running, open })
    }

    /// While one lance read runs, a sqlite read and a second lance read are
    /// answered, and a lance write is not begun until it has ended.
    #[tokio::test]
    async fn a_slow_read_holds_up_lance_writes_and_nothing_else() {
        let (h, _tmp) = handle().await;
        h.upsert_doc(Doc::placeholder("first", "/tmp/first.html"))
            .await
            .unwrap();
        let generation = h.index_generation();
        let (work, gate) = gated();
        let slow = h.send_no_wait(|reply| StorageMsg::ReadForTest { work, reply });
        gate.running.await.unwrap();

        assert!(h.list_sources().await.unwrap().is_empty());
        assert_eq!(h.count_rows().await.unwrap(), 1);

        let mut write = h.send_no_wait(|reply| StorageMsg::UpsertDoc {
            doc: Box::new(Doc::placeholder("second", "/tmp/second.html")),
            reply,
        });
        // Two such writes elsewhere take longer than one here would.
        let (other, _other_tmp) = handle().await;
        for id in ["a", "b"] {
            other
                .upsert_doc(Doc::placeholder(id, format!("/tmp/{id}.html")))
                .await
                .unwrap();
        }
        assert!(matches!(
            write.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        assert_eq!(h.index_generation(), generation);

        gate.open.send(()).unwrap();
        slow.await.unwrap().unwrap();
        write.await.unwrap().unwrap();
        assert_eq!(h.count_rows().await.unwrap(), 2);
    }

    /// The tally of a caller holds what its own messages waited, with the
    /// metrics off, and nothing of anybody else's.
    #[tokio::test]
    async fn a_tally_holds_the_wait_of_its_own_messages() {
        let (h, _tmp) = handle().await;
        let tally = Arc::new(QueueWait::default());
        let slow = h.send_no_wait(|reply| StorageMsg::SlowWriteForTest { ms: 120, reply });
        // A write, so it stands in line behind the slow one.
        Arc::clone(&tally)
            .track(h.upsert_doc(Doc::placeholder("a", "/tmp/a.html")))
            .await
            .unwrap();
        slow.await.unwrap().unwrap();
        let (total, longest) = (tally.total_ms(), tally.longest_ms());
        assert!(longest >= 100, "waited {longest} ms");
        assert_eq!(total, longest, "one message");

        let slow = h.send_no_wait(|reply| StorageMsg::SlowWriteForTest { ms: 50, reply });
        h.upsert_doc(Doc::placeholder("b", "/tmp/b.html"))
            .await
            .unwrap();
        slow.await.unwrap().unwrap();
        assert_eq!(tally.total_ms(), total);
    }

    /// While documents are stored, a read that needs sqlite alone is answered.
    /// A lance read waits for the write and sees its row, and so does a message
    /// that reads lance on the loop.
    #[tokio::test]
    async fn sqlite_reads_are_answered_while_documents_are_stored() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut actor, h) = StorageActor::open(
            tmp.path().join("lance"),
            tmp.path().join("index.db"),
            None,
            Arc::new(PipelineMetrics::disabled()),
            crate::storage::lance::LanceOptions::unbounded(),
            None,
        )
        .await
        .unwrap();
        let mut kinds = h.send_no_wait(|reply| StorageMsg::RowKinds { reply });
        let mut rows = h.send_no_wait(|reply| StorageMsg::CountRows { reply });
        let sources = h.send_no_wait(|reply| StorageMsg::ListSources { reply });
        let (reply, mut stored) = oneshot::channel();
        let upsert = Stamped::new(StorageMsg::UpsertDoc {
            doc: Box::new(Doc::placeholder("a", "/tmp/a.html")),
            reply,
        });
        let mut reads_since_write = 0;
        // One thread: the first poll of `store_docs` spawns the write, which
        // cannot run before that poll has emptied the read lane.
        let meanwhile = async {
            assert!(sources.await.unwrap().unwrap().is_empty());
            assert!(stored.try_recv().is_err(), "the write is still going on");
            assert!(rows.try_recv().is_err(), "a lance read waits");
            assert!(kinds.try_recv().is_err(), "and so does this one");
        };
        tokio::join!(actor.store_docs(upsert, &mut reads_since_write), meanwhile);
        actor.drain_reads().await;

        stored.await.unwrap().unwrap();
        assert_eq!(h.index_generation(), 1);
        assert_eq!(rows.await.unwrap().unwrap(), 1);
        let (generation, kinds) = kinds.await.unwrap().unwrap();
        assert!(generation == 1 && kinds.documents);
        assert_eq!(reads_since_write, 2, "the reads set aside are counted");
    }

    /// The row count costs one message until a row changes, and follows every
    /// kind of change.
    #[tokio::test]
    async fn the_row_count_is_cached_until_a_row_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let sqlite = tmp.path().join("index.db");
        let tap = MessageTap::attach(&sqlite);
        let h = StorageActor::spawn(tmp.path().join("lance"), sqlite, None)
            .await
            .unwrap();
        assert_eq!(h.count_rows().await.unwrap(), 0);
        for id in ["a", "b"] {
            h.upsert_doc(Doc::placeholder(id, format!("/tmp/{id}.html")))
                .await
                .unwrap();
        }
        assert_eq!(h.count_rows().await.unwrap(), 2);
        tap.take();
        assert_eq!(h.count_rows().await.unwrap(), 2);
        assert_eq!(h.clone().count_rows().await.unwrap(), 2);
        assert!(tap.take().is_empty(), "a warm count sends no message");

        h.delete_by_path("/tmp/a.html".into()).await.unwrap();
        assert_eq!(h.count_rows().await.unwrap(), 1);
        h.drop_kb_data().await.unwrap();
        assert_eq!(h.count_rows().await.unwrap(), 0);
    }

    /// The newest arrival costs one message until an arrival is recorded, which
    /// happens after the row is stored and does not move the index generation.
    #[tokio::test]
    async fn the_newest_arrival_is_kept_until_another_is_recorded() {
        let tmp = tempfile::tempdir().unwrap();
        let sqlite = tmp.path().join("index.db");
        let tap = MessageTap::attach(&sqlite);
        let h = StorageActor::spawn(tmp.path().join("lance"), sqlite, None)
            .await
            .unwrap();
        assert_eq!(h.newest_doc_at().await.unwrap(), None);
        let id = |name: &str| ArtifactId::from_path(&format!("{name}.html"));
        for (name, at) in [("a", 100), ("b", 200)] {
            let id = id(name);
            h.upsert_doc(Doc::placeholder(id.as_str(), format!("/tmp/{name}.html")))
                .await
                .unwrap();
            // Read between the row and its arrival, as a listing may.
            h.newest_doc_at().await.unwrap();
            h.first_seen_insert_ignore(id.as_str().into(), at)
                .await
                .unwrap();
            assert_eq!(h.newest_doc_at().await.unwrap(), Some(at));
        }
        tap.take();
        assert_eq!(h.newest_doc_at().await.unwrap(), Some(200));
        assert_eq!(h.clone().newest_doc_at().await.unwrap(), Some(200));
        assert!(tap.take().is_empty(), "a warm answer sends no message");

        // An older document arrives, then a known one is indexed again.
        h.first_seen_insert_ignore("c".into(), 50).await.unwrap();
        h.first_seen_insert_ignore(id("a").as_str().into(), 900)
            .await
            .unwrap();
        assert_eq!(h.newest_doc_at().await.unwrap(), Some(200));
        h.cascade_delete_doc(id("b"), "/tmp/b.html".into(), CascadeMode::Full)
            .await
            .unwrap();
        assert_eq!(h.newest_doc_at().await.unwrap(), Some(100));
    }

    /// A move that fails in sqlite has already moved the lance row, so what was
    /// cached before it must not be served any more.
    #[tokio::test]
    async fn a_move_that_fails_half_way_discards_what_was_cached() {
        let (h, tmp) = handle().await;
        h.upsert_doc(Doc::placeholder("old", "/tmp/old.html"))
            .await
            .unwrap();
        let before = h.index_generation();
        assert_eq!(h.docs_in_folder("/tmp/".into()).await.unwrap()[0].id, "old");
        rusqlite::Connection::open(tmp.path().join("index.db"))
            .unwrap()
            .execute_batch("DROP TABLE pinned_memories")
            .unwrap();

        let mv = DocMove {
            moves_row_id: 1,
            old_id: "old".into(),
            new_id: "new".into(),
            new_path: "/tmp/new.html".into(),
            old_rel: "old.html".into(),
            new_rel: "new.html".into(),
        };
        let moved = h
            .relocate_docs_storage(vec![mv], 1_700_000_000)
            .await
            .unwrap();
        assert!(moved[0].is_err());
        assert!(h.get_by_id("new".into()).await.unwrap().is_some());
        assert!(h.index_generation() > before);
        assert_eq!(h.docs_in_folder("/tmp/".into()).await.unwrap()[0].id, "new");
    }

    /// A read that panics costs its caller the reply and nobody else anything:
    /// its permit comes back, and a write after it does not wait for ever.
    #[tokio::test]
    async fn a_panicking_read_loses_only_its_own_reply() {
        async fn doomed() {
            panic!("deliberate panic in a lance read");
        }
        let (h, _tmp) = handle().await;
        h.upsert_doc(Doc::placeholder("first", "/tmp/first.html"))
            .await
            .unwrap();
        for _ in 0..READ_PERMITS + 1 {
            let err = h
                .send_and_await(|reply| StorageMsg::ReadForTest {
                    work: Box::pin(doomed()),
                    reply,
                })
                .await
                .unwrap_err();
            assert!(err.to_string().contains("reply lost"), "{err}");
        }
        assert_eq!(h.count_rows().await.unwrap(), 1);
        h.upsert_doc(Doc::placeholder("second", "/tmp/second.html"))
            .await
            .unwrap();
        assert_eq!(h.count_rows().await.unwrap(), 2);
    }

    /// A read taken before a shutdown still gets its answer.
    #[tokio::test]
    async fn a_running_read_outlives_a_shutdown() {
        let (h, _tmp) = handle().await;
        let (work, gate) = gated();
        let slow = h.send_no_wait(|reply| StorageMsg::ReadForTest { work, reply });
        gate.running.await.unwrap();
        h.shutdown().await;
        while h.queue_depth() > 0 {
            tokio::task::yield_now().await;
        }
        gate.open.send(()).unwrap();
        slow.await.unwrap().unwrap();
    }

    /// The clean-up after a maintenance pass waits for the reads that were
    /// running when the pass ended: one of them may still have a superseded
    /// index open.
    #[tokio::test]
    async fn index_directories_outlive_the_reads_that_may_use_them() {
        let tmp = tempfile::tempdir().unwrap();
        let lance = tmp.path().join("lance");
        let (mut actor, _h) = StorageActor::open(
            lance.clone(),
            tmp.path().join("index.db"),
            None,
            Arc::new(PipelineMetrics::disabled()),
            crate::storage::lance::LanceOptions::unbounded(),
            None,
        )
        .await
        .unwrap();
        let stale = lance
            .join(format!("{}.lance", crate::storage::lance::TABLE_NAME))
            .join("_indices/00000000-0000-0000-0000-000000000000");
        std::fs::create_dir_all(&stale).unwrap();
        // Past the grace window, so only the running read protects it.
        std::fs::File::open(&stale)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(7200))
            .unwrap();

        let (work, gate) = gated();
        let (reply, answered) = oneshot::channel();
        actor
            .start_read(Stamped::new(StorageMsg::ReadForTest { work, reply }))
            .await;
        let mut pending = VecDeque::new();
        let meanwhile = async {
            gate.running.await.unwrap();
            // Longer than a clean-up that does not wait would need.
            let (other, _other_tmp) = handle().await;
            other
                .upsert_doc(Doc::placeholder("a", "/tmp/a.html"))
                .await
                .unwrap();
            assert!(stale.exists(), "deleted under a running read");
            gate.open.send(()).unwrap();
        };
        tokio::join!(actor.clean_index_dirs(&mut pending), meanwhile);
        answered.await.unwrap().unwrap();
        assert!(!stale.exists(), "deleted once the read was done");
    }

    /// A message that pairs rows with the generation, or that writes lance,
    /// stays on the loop.
    #[test]
    fn only_pure_lance_reads_leave_the_loop() {
        fn msg<T>(build: impl FnOnce(oneshot::Sender<Result<T>>) -> StorageMsg) -> StorageMsg {
            build(oneshot::channel().0)
        }
        for on_loop in [
            msg(|reply| StorageMsg::RowKinds { reply }),
            msg(|reply| StorageMsg::MemoryCounts { reply }),
            msg(|reply| StorageMsg::EnsureFtsIndex { reply }),
            msg(|reply| StorageMsg::SweepOrphans {
                keep_ids: Default::default(),
                reply,
            }),
            msg(|reply| StorageMsg::DedupeDocs { reply }),
            msg(|reply| StorageMsg::DropKbData { reply }),
            msg(|reply| StorageMsg::ListSources { reply }),
        ] {
            assert!(!is_lance_read(&on_loop));
        }
        let count = msg(|reply| StorageMsg::CountRows { reply });
        assert!(is_lance_read(&count) && !StorageActor::defers_during_maintenance(&count));
    }

    /// SRVMIN — the category-pushed-down slim list returns only that
    /// category, honours the limit, reads the mtime, and treats a quote in the
    /// category as data (no filter injection, no error).
    #[tokio::test]
    async fn list_docs_by_category_filters_limits_and_escapes() {
        let (h, _tmp) = handle().await;
        for i in 0..5i64 {
            let mut d = Doc::placeholder(format!("up{i}"), format!("/tmp/up{i}.html"));
            d.kb_category = Some("upload".into());
            d.mtime_unix = 1_700_000_000 + i;
            h.upsert_doc(d).await.unwrap();
        }
        for (i, cat) in [Some("note"), None, Some("memory")].into_iter().enumerate() {
            let mut d = Doc::placeholder(format!("o{i}"), format!("/tmp/o{i}.html"));
            d.kb_category = cat.map(String::from);
            h.upsert_doc(d).await.unwrap();
        }
        let all = h.list_docs_by_category("upload", u32::MAX).await.unwrap();
        assert_eq!(all.len(), 5);
        assert!(all
            .iter()
            .all(|d| d.kb_category.as_deref() == Some("upload")));
        let mut m: Vec<i64> = all.iter().map(|d| d.mtime_unix.unwrap_or(0)).collect();
        m.sort();
        assert_eq!(m.first(), Some(&1_700_000_000));
        assert_eq!(m.last(), Some(&1_700_000_004));
        assert_eq!(h.list_docs_by_category("upload", 2).await.unwrap().len(), 2);
        for evil in ["upload' OR '1'='1", "x'", "' OR 1=1 --", "up'load"] {
            assert!(
                h.list_docs_by_category(evil, u32::MAX)
                    .await
                    .unwrap()
                    .is_empty(),
                "{evil:?} must match nothing"
            );
        }
    }

    /// KEPTPERF — the bounded top-K read equals the old materialise, sort,
    /// truncate path element for element, on a fixture with more rows than the
    /// cap, many equal mtimes and ids that do not sort in insert order.
    #[tokio::test]
    async fn list_newest_by_category_matches_sort_then_truncate_with_ties() {
        let (h, _tmp) = handle().await;
        for i in 0..20i64 {
            let mut d =
                Doc::placeholder(format!("u{:02}", (i * 7) % 20), format!("/tmp/u{i}.html"));
            d.kb_category = Some("upload".into());
            d.mtime_unix = 1_700_000_000 + (i % 4);
            h.upsert_doc(d).await.unwrap();
        }
        let mut other = Doc::placeholder("zz", "/tmp/zz.html");
        other.kb_category = Some("note".into());
        other.mtime_unix = 1_800_000_000;
        h.upsert_doc(other).await.unwrap();
        let mut old: Vec<(i64, String, String)> = h
            .list_docs_by_category("upload", u32::MAX)
            .await
            .unwrap()
            .into_iter()
            .map(|d| (d.mtime_unix.unwrap_or(0), d.id, d.path))
            .collect();
        old.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        assert_eq!(old.len(), 20);
        for cap in [7usize, 19, 20, 21, 1, 0] {
            let got = h.list_newest_by_category("upload", cap).await.unwrap();
            let mut want = old.clone();
            want.truncate(cap);
            assert_eq!(got.rows, want, "cap {cap}");
            assert_eq!(got.truncated, old.len() > cap, "cap {cap}");
        }
        for evil in ["upload' OR '1'='1", "x'", "' OR 1=1 --", "up'load", "note2"] {
            let got = h.list_newest_by_category(evil, 5).await.unwrap();
            assert!(got.rows.is_empty() && !got.truncated, "{evil:?}");
        }
    }

    #[tokio::test]
    async fn upsert_doc_then_search() {
        let (h, _tmp) = handle().await;
        let mut doc = Doc::placeholder("docid", "/tmp/x.html");
        doc.title = "Borrow Checker".into();
        doc.body = "lifetime conflicts in real time".into();

        h.upsert_doc(doc).await.unwrap();
        h.ensure_fts_index().await.unwrap();

        let hits = h.bm25_query("borrow".into(), 5, false).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "docid");
    }

    /// Reconcile dedup heal — a file touched-but-unchanged (mtime bumped,
    /// bytes identical) leaves `mtime_unix` stale, which made the reconcile
    /// producer-side dedup re-emit a `watch.modify` for it every pass forever
    /// (SSE storm → SPA 100% CPU). `touch_mtimes` updates JUST the mtime so the
    /// next pass sees disk == stored and stops; the rest of the row (id/title)
    /// is preserved (by-id column update, not a re-upsert).
    #[tokio::test]
    async fn touch_mtimes_heals_stale_mtime_only() {
        let (h, _tmp) = handle().await;
        let mut doc = Doc::placeholder("docid", "/tmp/x.html");
        doc.title = "Sprint 2026-06-01".into();
        doc.mtime_unix = 1_700_000_000;
        h.upsert_doc(doc).await.unwrap();

        let before = h.list_docs(10).await.unwrap();
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].mtime_unix, Some(1_700_000_000));

        // Heal to the newer on-disk mtime (the touched-but-unchanged case).
        h.touch_mtimes(vec![("docid".into(), 1_700_000_044)])
            .await
            .unwrap();

        let after = h.list_docs(10).await.unwrap();
        assert_eq!(after.len(), 1);
        assert_eq!(
            after[0].mtime_unix,
            Some(1_700_000_044),
            "mtime healed to disk value"
        );
        assert_eq!(after[0].id, "docid", "row preserved");
        assert_eq!(after[0].title, "Sprint 2026-06-01", "title preserved");

        // A non-matching id is a no-op, not an error.
        h.touch_mtimes(vec![("nope".into(), 1_700_000_999)])
            .await
            .unwrap();
        let still = h.list_docs(10).await.unwrap();
        assert_eq!(still.len(), 1);
        assert_eq!(still[0].mtime_unix, Some(1_700_000_044));
    }

    /// TM-track — with metrics enabled the actor records per-`StorageKind`
    /// handler time. One op of each class lands in its slot.
    #[tokio::test]
    async fn enabled_metrics_record_per_kind() {
        let tmp = tempfile::tempdir().unwrap();
        let lance = tmp.path().join("lance");
        let sqlite = tmp.path().join("index.db");
        let metrics = Arc::new(PipelineMetrics::new(true));
        let h = StorageActor::spawn_with_metrics(
            lance,
            sqlite,
            None,
            Arc::clone(&metrics),
            crate::storage::lance::LanceOptions::unbounded(),
        )
        .await
        .unwrap();

        h.upsert_doc(Doc::placeholder("docid", "/tmp/x.html"))
            .await
            .unwrap(); // Upsert
        h.ensure_fts_index().await.unwrap(); // Admin
        let _ = h.bm25_query("anything".into(), 5, false).await.unwrap(); // Query
        let _ = h.list_docs(10).await.unwrap(); // Read

        let snap = metrics.snapshot();
        let count_of = |k: &str| snap.storage.iter().find(|v| v.kind == k).unwrap().count;
        assert!(count_of("upsert") >= 1, "upsert recorded");
        assert!(count_of("admin") >= 1, "ensure_fts_index → admin recorded");
        assert!(count_of("query") >= 1, "bm25 → query recorded");
        assert!(count_of("read") >= 1, "list_docs → read recorded");
    }

    /// v0.44 X3 (A4.f6) — the project-key backfill is an ACTOR message (the
    /// daemon stays the single writer of index.db): a dry run writes nothing
    /// and does not bump the generation; an apply that fills rows bumps it
    /// exactly once; a second apply has nothing to do and does not bump.
    // invariant:15 generation-bump
    #[tokio::test]
    async fn sessions_backfill_tree_runs_in_the_actor_and_bumps_only_on_change() {
        let (h, _tmp) = handle().await;
        let row = SessionRow {
            artifact_id: "art-tree".into(),
            session_id: "sid-tree".into(),
            started_at: 1_700_000_000,
            ended_at: 1_700_000_600,
            harness: "omp".into(),
            ..Default::default()
        };
        h.sessions_upsert(row.clone()).await.unwrap();
        let g0 = h.index_generation();
        let items = vec![(
            "sid-tree".to_string(),
            Some("par1".to_string()),
            Some("root1".to_string()),
            None,
        )];
        let (would, changed, unmatched) = h
            .sessions_backfill_tree(false, items.clone())
            .await
            .unwrap();
        assert_eq!(would, 1);
        assert_eq!(changed, 0);
        assert_eq!(unmatched, 0);
        assert_eq!(h.index_generation(), g0, "a dry run must not bump");
        let (would, changed, unmatched) =
            h.sessions_backfill_tree(true, items.clone()).await.unwrap();
        assert_eq!(would, 1);
        assert_eq!(changed, 1);
        assert_eq!(unmatched, 0);
        assert!(h.index_generation() > g0, "an apply must bump");
        let g1 = h.index_generation();
        let (would, changed, _) = h.sessions_backfill_tree(true, items).await.unwrap();
        assert_eq!((would, changed), (0, 0));
        assert_eq!(h.index_generation(), g1, "a no-op apply must not bump");
    }

    #[tokio::test]
    async fn sessions_backfill_project_key_runs_in_the_actor_and_bumps_only_on_change() {
        let (h, _tmp) = handle().await;
        let row = SessionRow {
            artifact_id: "art-1".into(),
            session_id: "sid-1".into(),
            started_at: 1_700_000_000,
            ended_at: 1_700_000_600,
            message_count: 1,
            first_user_prompt: None,
            source_relative: "sessions/s.html".into(),
            title: None,
            cwd: Some("/tmp/kb/sub".into()),
            git_branch: None,
            files_read_count: 0,
            files_edited_count: 0,
            token_total: 0,
            tool_calls: 0,
            model: None,
            error_count: 0,
            subagent_count: 0,
            subagent_tokens: 0,
            subagent_tool_calls: 0,
            subagent_files_edited: 0,
            subagent_launched_unstatted: 0,
            project_key: None,
            repo_root: Some("/tmp/kb".into()),
            harness: "claude".into(),
            cc_version: None,
            last_assistant_text: None,
            all_cwds: None,
            commit_count: 0,
            user_turns: 1,
            active_secs: 1,
            substance: None,
            segment_of: None,
            segment_idx: None,
            evidence_json: None,
            ..Default::default()
        };
        h.sessions_upsert(row).await.unwrap();
        let g0 = h.index_generation();

        assert_eq!(
            h.sessions_backfill_project_key(false).await.unwrap(),
            (1, 0)
        );
        assert_eq!(h.index_generation(), g0, "a dry run must not bump");

        assert_eq!(h.sessions_backfill_project_key(true).await.unwrap(), (1, 1));
        assert_eq!(h.index_generation(), g0 + 1, "an applying run bumps once");

        assert_eq!(h.sessions_backfill_project_key(true).await.unwrap(), (0, 0));
        assert_eq!(h.index_generation(), g0 + 1, "a no-op apply must not bump");
    }

    #[tokio::test]
    async fn a_relink_pass_moves_the_generation_once_at_its_end() {
        let (h, _tmp) = handle().await;
        let g0 = h.index_generation();
        assert!(h.session_files_page(None, 10).await.unwrap().is_empty());
        assert_eq!(h.session_files_relink(Vec::new(), false).await.unwrap(), 0);
        assert_eq!(h.index_generation(), g0, "a page must not bump");
        h.session_files_relink(Vec::new(), true).await.unwrap();
        assert_eq!(h.index_generation(), g0 + 1);
    }

    fn transcript(id: &str) -> Doc {
        Doc {
            kb_category: Some(crate::sessions::MEMORY_SESSION_CATEGORY.into()),
            ..Doc::placeholder(id, format!("/tmp/{id}.html"))
        }
    }

    /// `row_kinds` costs one message per generation, and the first row of a kind
    /// is seen by the next call on the same handle.
    #[tokio::test]
    async fn row_kinds_are_cached_until_a_row_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let sqlite = tmp.path().join("index.db");
        let tap = MessageTap::attach(&sqlite);
        let h = StorageActor::spawn(tmp.path().join("lance"), sqlite, None)
            .await
            .unwrap();
        let kinds = |documents, transcripts| RowKinds {
            documents,
            transcripts,
        };
        assert_eq!(h.row_kinds().await.unwrap(), kinds(false, false));

        h.upsert_doc(transcript("t1")).await.unwrap();
        assert_eq!(h.row_kinds().await.unwrap(), kinds(false, true));
        tap.take();
        assert_eq!(h.row_kinds().await.unwrap(), kinds(false, true));
        assert_eq!(h.clone().row_kinds().await.unwrap(), kinds(false, true));
        assert!(tap.take().is_empty(), "a warm fact sends no message");

        // An uncategorised row is a document.
        h.upsert_doc(Doc::placeholder("d1", "/tmp/d1.html"))
            .await
            .unwrap();
        tap.take();
        assert_eq!(h.row_kinds().await.unwrap(), kinds(true, true));
        assert_eq!(tap.take(), vec![MessageClass::RowKinds]);

        h.delete_by_path("/tmp/t1.html".into()).await.unwrap();
        assert_eq!(h.row_kinds().await.unwrap(), kinds(true, false));
    }

    /// What is kept about the documents is what a fresh read says, after every
    /// message that writes a document row, and also after those that do not.
    #[tokio::test]
    async fn kept_rows_are_the_fresh_rows_after_every_write() {
        const DIR: &str = "/tmp/desk/";
        /// Compares, and leaves the kept answers warm for the next write.
        /// Answers the rows by title.
        async fn check(h: &StorageHandle, after: &str) -> Vec<DocSummary> {
            let sorted = |rows: &[DocSummary]| {
                let mut rows = rows.to_vec();
                rows.sort_by(|a, b| (&a.title, &a.id).cmp(&(&b.title, &b.id)));
                rows
            };
            let kept = h.docs_in_folder(DIR.into()).await.unwrap();
            let count = h.count_rows().await.unwrap();
            h.forget_kept_rows();
            let fresh = h.docs_in_folder(DIR.into()).await.unwrap();
            assert_eq!(sorted(&kept), sorted(&fresh), "rows after {after}");
            let fresh_count = h.count_rows().await.unwrap();
            assert_eq!(count, fresh_count, "count after {after}");
            sorted(&kept)
        }
        let titles =
            |rows: &[DocSummary]| -> Vec<String> { rows.iter().map(|d| d.title.clone()).collect() };
        let doc = |name: &str| {
            let id = ArtifactId::from_path(name);
            let mut doc = Doc::placeholder(id.as_str(), format!("{DIR}{name}.html"));
            doc.title = name.into();
            doc
        };

        let tmp = tempfile::tempdir().unwrap();
        let lance = tmp.path().join("lance");
        {
            let raw = crate::storage::lance::Storage::open(&lance, None)
                .await
                .unwrap();
            let (mut old, mut new) = (doc("dup"), doc("dup"));
            old.indexed_at_unix = 1;
            new.indexed_at_unix = 2;
            raw.plant_raw_rows_for_test(&[old, new]).await;
        }
        let sqlite = tmp.path().join("index.db");
        let tap = MessageTap::attach(&sqlite);
        let h = StorageActor::spawn(lance, sqlite, None).await.unwrap();

        assert_eq!(titles(&check(&h, "open").await), ["dup", "dup"]);
        assert_eq!(h.dedupe_docs().await.unwrap(), 1);
        assert_eq!(titles(&check(&h, "a dedupe").await), ["dup"]);

        h.upsert_doc(doc("a")).await.unwrap();
        assert_eq!(titles(&check(&h, "an upsert").await), ["a", "dup"]);
        h.upsert_docs(vec![doc("b"), doc("c"), doc("d")])
            .await
            .unwrap();
        let rows = check(&h, "a batch").await;
        assert_eq!(titles(&rows), ["a", "b", "c", "d", "dup"]);
        let mut edited = doc("a");
        edited.title = "a, edited".into();
        edited.kb_session = Some("s1".into());
        h.upsert_doc(edited).await.unwrap();
        let rows = check(&h, "an edit").await;
        assert_eq!(rows[0].title, "a, edited");
        assert_eq!(rows[0].kb_session.as_deref(), Some("s1"));

        // The index generation does not move for this one.
        let b = ArtifactId::from_path("b");
        h.touch_mtimes(vec![(b.as_str().into(), 1_700_000_044)])
            .await
            .unwrap();
        let rows = check(&h, "an mtime heal").await;
        assert_eq!(rows[1].mtime_unix, Some(1_700_000_044));

        let (old_id, new_id) = (b.as_str().to_string(), "b-moved".to_string());
        let (old_rel, new_rel) = ("desk/b.html".to_string(), "notes/b.html".to_string());
        let moves_row_id = h
            .moves_insert_intent(
                old_id.clone(),
                new_id.clone(),
                old_rel.clone(),
                new_rel.clone(),
                1_700_000_100,
            )
            .await
            .unwrap();
        let moved = h
            .relocate_docs_storage(
                vec![DocMove {
                    moves_row_id,
                    old_id,
                    new_id,
                    old_rel,
                    new_rel,
                    new_path: "/tmp/notes/b.html".into(),
                }],
                1_700_000_101,
            )
            .await
            .unwrap();
        assert!(moved.iter().all(|m| m.is_ok()), "{moved:?}");
        let rows = check(&h, "a move").await;
        assert_eq!(titles(&rows), ["a, edited", "c", "d", "dup"]);

        h.delete_doc(ArtifactId::from_path("dup")).await.unwrap();
        let rows = check(&h, "a delete by id").await;
        assert_eq!(titles(&rows), ["a, edited", "c", "d"]);
        h.delete_by_path("/tmp/desk/c.html".into()).await.unwrap();
        let rows = check(&h, "a delete by path").await;
        assert_eq!(titles(&rows), ["a, edited", "d"]);
        h.cascade_delete_doc(
            ArtifactId::from_path("d"),
            "/tmp/desk/d.html".into(),
            CascadeMode::Full,
        )
        .await
        .unwrap();
        let rows = check(&h, "a cascade").await;
        assert_eq!(titles(&rows), ["a, edited"]);

        // None of these changes what is kept, so nothing is read again.
        let a = rows[0].id.clone();
        tap.take();
        h.record_edges(a.clone(), vec![("b-moved".into(), "link".into())])
            .await
            .unwrap();
        h.update_atlas(vec![(a, 0.1, 0.2, 0)]).await.unwrap();
        h.clear_embeddings().await.unwrap();
        h.compact_all().await.unwrap();
        h.docs_in_folder(DIR.into()).await.unwrap();
        assert!(!tap.take().contains(&MessageClass::FolderListing));
        let rows = check(&h, "links, map, vectors, compaction").await;
        assert_eq!(titles(&rows), ["a, edited"]);

        // Another folder is not answered with the rows of this one.
        let other = h.docs_in_folder("/tmp/notes/".into()).await.unwrap();
        assert_eq!(titles(&other), ["b"]);
        let rows = check(&h, "a read of another folder").await;
        assert_eq!(titles(&rows), ["a, edited"]);

        h.drop_kb_data().await.unwrap();
        assert!(check(&h, "a drop").await.is_empty());
        assert_eq!(h.count_rows().await.unwrap(), 0);
    }

    /// Rows that were read before a write and arrive after it are not kept as
    /// the rows of now. A write that stored a row and then failed counts too.
    #[tokio::test]
    async fn rows_read_before_a_write_are_not_kept_past_it() {
        const DIR: &str = "/tmp/desk/";
        /// Answer the one read that waits on the lane.
        async fn answer(actor: &mut StorageActor) {
            let read = actor.read_rx.try_recv().expect("a read was asked for");
            actor.process(read).await;
            actor.drain_reads().await;
        }
        async fn store(actor: &mut StorageActor, doc: Doc) -> Result<()> {
            let (reply, stored) = oneshot::channel();
            let upsert = Stamped {
                enqueued: Instant::now(),
                tally: None,
                msg: StorageMsg::UpsertDoc {
                    doc: Box::new(doc),
                    reply,
                },
            };
            actor.store_docs(upsert, &mut 0).await;
            stored.await.unwrap()
        }
        let tmp = tempfile::tempdir().unwrap();
        // The loop does not run: the test decides what is handled when.
        let (mut actor, h) = StorageActor::open(
            tmp.path().join("lance"),
            tmp.path().join("index.db"),
            None,
            Arc::new(PipelineMetrics::disabled()),
            crate::storage::lance::LanceOptions::unbounded(),
            None,
        )
        .await
        .unwrap();

        // The rows are read, a document is stored, and only then does the
        // reader get to keep what it was sent.
        let mut early = Box::pin(h.docs_in_folder(DIR.into()));
        assert!(early.as_mut().now_or_never().is_none());
        answer(&mut actor).await;
        store(&mut actor, Doc::placeholder("a", "/tmp/desk/a.html"))
            .await
            .unwrap();
        assert!(early.await.unwrap().is_empty());

        let mut next = Box::pin(h.docs_in_folder(DIR.into()));
        assert!(next.as_mut().now_or_never().is_none(), "old rows were kept");
        answer(&mut actor).await;
        assert_eq!(next.await.unwrap().len(), 1);
        let kept = h.docs_in_folder(DIR.into()).now_or_never();
        assert_eq!(kept.expect("kept by now").unwrap().len(), 1);

        // A failed upsert that left a row behind: the row is planted, the
        // failure is a vector of the wrong length.
        let planted = Doc::placeholder("b", "/tmp/desk/b.html");
        actor.storage.plant_raw_rows_for_test(&[planted]).await;
        let generation = h.index_generation();
        let mut bad = Doc::placeholder("c", "/tmp/desk/c.html");
        bad.embedding = Some(vec![0.0; 3]);
        assert!(store(&mut actor, bad).await.is_err());
        assert_eq!(h.index_generation(), generation);

        let mut after = Box::pin(h.docs_in_folder(DIR.into()));
        assert!(
            after.as_mut().now_or_never().is_none(),
            "old rows were kept"
        );
        answer(&mut actor).await;
        assert_eq!(after.await.unwrap().len(), 2);
    }

    /// The counts cost one message per generation, leave transcripts out, and
    /// follow a write and a delete.
    #[tokio::test]
    async fn memory_counts_are_cached_until_a_row_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let sqlite = tmp.path().join("index.db");
        let tap = MessageTap::attach(&sqlite);
        let h = StorageActor::spawn(tmp.path().join("lance"), sqlite, None)
            .await
            .unwrap();
        let of_session = |doc: Doc| Doc {
            kb_session: Some("s1".into()),
            ..doc
        };
        let one = |n: u64| HashMap::from([("s1".to_string(), n)]);
        assert!(h.memory_counts_by_session().await.unwrap().is_empty());

        h.upsert_doc(of_session(Doc::placeholder("m1", "/tmp/m1.html")))
            .await
            .unwrap();
        h.upsert_doc(of_session(transcript("t1"))).await.unwrap();
        let counts = h.memory_counts_by_session().await.unwrap();
        assert_eq!(*counts, one(1));
        tap.take();
        let again = h.clone().memory_counts_by_session().await.unwrap();
        assert!(Arc::ptr_eq(&counts, &again));
        assert!(tap.take().is_empty(), "warm counts send no message");

        h.upsert_doc(of_session(Doc::placeholder("m2", "/tmp/m2.html")))
            .await
            .unwrap();
        assert_eq!(*h.memory_counts_by_session().await.unwrap(), one(2));
        h.delete_by_path("/tmp/m1.html".into()).await.unwrap();
        assert_eq!(*h.memory_counts_by_session().await.unwrap(), one(1));
    }

    #[test]
    fn row_kinds_choose_the_cheapest_sufficient_filter() {
        let kinds = |documents, transcripts| RowKinds {
            documents,
            transcripts,
        };
        for want in [RowFilter::Documents, RowFilter::Transcripts] {
            assert_eq!(kinds(false, false).filter_for(want), None);
            assert_eq!(RowKinds::BOTH.filter_for(want), Some(want));
        }
        assert_eq!(
            kinds(true, false).filter_for(RowFilter::Documents),
            Some(RowFilter::All)
        );
        assert_eq!(kinds(true, false).filter_for(RowFilter::Transcripts), None);
        assert_eq!(kinds(false, true).filter_for(RowFilter::Documents), None);
        assert_eq!(
            kinds(false, true).filter_for(RowFilter::Transcripts),
            Some(RowFilter::All)
        );
    }

    /// The session facts: false on an empty corpus, true from the first capture
    /// on and again after a reopen, and the epoch moves with every write that
    /// can move a capture but not with a recall-ledger append.
    #[tokio::test]
    async fn session_facts_follow_the_session_tables() {
        let tmp = tempfile::tempdir().unwrap();
        let sqlite = tmp.path().join("index.db");
        let h = StorageActor::spawn(tmp.path().join("lance"), sqlite.clone(), None)
            .await
            .unwrap();
        assert!(!h.has_session_rows());
        h.upsert_doc(Doc::placeholder("d1", "/tmp/d1.html"))
            .await
            .unwrap();
        assert!(!h.has_session_rows(), "a document is not a session");

        let e0 = h.session_epoch();
        h.sessions_upsert(SessionRow {
            artifact_id: "a1".into(),
            session_id: "s1".into(),
            ..Default::default()
        })
        .await
        .unwrap();
        assert!(h.has_session_rows());
        let e1 = h.session_epoch();
        assert!(e1 > e0, "a capture moves the epoch");

        h.memory_recalls_append("s1".into(), Vec::new())
            .await
            .unwrap();
        h.sessions_get("s1".into()).await.unwrap();
        assert_eq!(h.session_epoch(), e1, "reads and serves do not");
        h.sessions_delete("a1".into()).await.unwrap();
        assert!(h.session_epoch() > e1, "a delete does");

        h.sessions_upsert(SessionRow {
            artifact_id: "a2".into(),
            session_id: "s2".into(),
            ..Default::default()
        })
        .await
        .unwrap();
        drop(h);
        let again = StorageActor::spawn(tmp.path().join("lance2"), sqlite, None)
            .await
            .unwrap();
        assert!(again.has_session_rows(), "the fact is read back at open");
    }

    /// What the captures say about slugs is read once per change of the
    /// sessions, and a reader that cannot wait gets the last answer.
    #[tokio::test]
    async fn session_projects_are_kept_until_a_session_is_written() {
        let tmp = tempfile::tempdir().unwrap();
        let sqlite = tmp.path().join("index.db");
        let tap = MessageTap::attach(&sqlite);
        let h = StorageActor::spawn(tmp.path().join("lance"), sqlite, None)
            .await
            .unwrap();
        assert!(h.session_projects_seen().is_none());
        let capture = |slug: &str, at: i64| SessionRow {
            artifact_id: format!("a-{slug}"),
            session_id: format!("s-{slug}"),
            started_at: at,
            ended_at: at,
            cwd: Some("/t/tell".into()),
            project_slug: Some(slug.into()),
            ..Default::default()
        };
        let named = |known: Arc<CorpusProjects>| {
            let rule = crate::sessions::ProjectRule::new(Vec::new(), vec![known]);
            rule.slug_of_cwd("/t/tell").map(str::to_string)
        };
        h.sessions_upsert(capture("first", 1)).await.unwrap();
        tap.take();
        for _ in 0..3 {
            let known = h.session_projects().await.unwrap();
            assert_eq!(named(known).as_deref(), Some("first"));
        }
        assert_eq!(tap.take(), vec![MessageClass::SessionTables], "read once");

        h.sessions_upsert(capture("second", 2)).await.unwrap();
        let seen = h.session_projects_seen().unwrap();
        assert_eq!(named(seen).as_deref(), Some("first"));
        let known = h.session_projects().await.unwrap();
        assert_eq!(named(known).as_deref(), Some("second"));
        let seen = h.session_projects_seen().unwrap();
        assert_eq!(named(seen).as_deref(), Some("second"));
    }

    /// The launcher's rows are read once, and once more after a session is
    /// written.
    #[tokio::test]
    async fn session_starts_are_kept_until_a_session_is_written() {
        let tmp = tempfile::tempdir().unwrap();
        let sqlite = tmp.path().join("index.db");
        let tap = MessageTap::attach(&sqlite);
        let h = StorageActor::spawn(tmp.path().join("lance"), sqlite, None)
            .await
            .unwrap();
        let capture = |id: &str, at: i64| SessionRow {
            artifact_id: format!("a-{id}"),
            session_id: id.into(),
            started_at: at,
            ended_at: at,
            user_turns: 2,
            cwd: Some("/w/garden".into()),
            ..Default::default()
        };
        h.sessions_upsert(capture("first", 1)).await.unwrap();
        tap.take();
        for _ in 0..3 {
            assert_eq!(h.session_starts().await.unwrap().len(), 1);
        }
        assert_eq!(tap.take(), vec![MessageClass::SessionTables], "read once");

        h.sessions_upsert(capture("second", 2)).await.unwrap();
        tap.take();
        for _ in 0..2 {
            let rows = h.session_starts().await.unwrap();
            assert_eq!(rows[0].session_id, "second");
        }
        assert_eq!(tap.take(), vec![MessageClass::SessionTables], "once more");
    }

    /// The batch returns what one `code_refs_of` per id returns, in one message.
    #[tokio::test]
    async fn code_refs_of_many_matches_the_single_read() {
        let tmp = tempfile::tempdir().unwrap();
        let sqlite = tmp.path().join("index.db");
        let tap = MessageTap::attach(&sqlite);
        let h = StorageActor::spawn(tmp.path().join("lance"), sqlite, None)
            .await
            .unwrap();
        for id in ["a", "b"] {
            h.record_code_refs(
                CodeRefHeaderRow {
                    artifact_id: id.into(),
                    doc_hash: format!("hash-{id}"),
                    extracted_at: 1_700_000_000,
                    code_rev: None,
                    ref_count: 0,
                    group_count: 0,
                    ungrouped_count: 0,
                    truncated: false,
                },
                Vec::new(),
            )
            .await
            .unwrap();
        }
        tap.take();
        let many = h
            .code_refs_of_many(vec!["a".into(), "b".into(), "never-scanned".into()])
            .await
            .unwrap();
        assert_eq!(tap.take(), vec![MessageClass::CodeRefs]);
        assert_eq!(many.len(), 2);
        for id in ["a", "b"] {
            let one = h.code_refs_of(id.into()).await.unwrap().unwrap();
            assert_eq!(many[id].header.doc_hash, one.header.doc_hash);
            assert_eq!(many[id].refs.len(), one.refs.len());
        }
    }

    /// P1 — the index generation must bump on exactly the mutations that
    /// change what `list_docs` / `edge_counts` return (upsert, delete,
    /// record_edges, drop) and NOT on reads or on atlas-coord / embedding
    /// / compaction writes. The gallery row-set memo keys on this counter,
    /// so a missed bump serves stale rows and a spurious bump throws away
    /// a still-valid cache. Pins the bump set against accidental drift.
    // invariant:15 generation-bump
    #[tokio::test]
    async fn index_generation_bumps_only_on_row_set_and_edge_mutations() {
        let (h, _tmp) = handle().await;
        assert_eq!(h.index_generation(), 0, "fresh actor starts at 0");

        h.upsert_doc(Doc::placeholder("a", "/tmp/a.html"))
            .await
            .unwrap();
        let g1 = h.index_generation();
        assert_eq!(g1, 1, "upsert must bump");

        // Pure reads never bump.
        h.list_docs(u32::MAX).await.unwrap();
        h.list_notes(u32::MAX).await.unwrap();
        h.count_rows().await.unwrap();
        h.edge_counts().await.unwrap();
        assert_eq!(h.index_generation(), g1, "reads must not bump");

        // Edges back the gallery's backlink/outlink counts → bump.
        h.record_edges("a".into(), vec![("b".into(), "link".into())])
            .await
            .unwrap();
        let g2 = h.index_generation();
        assert_eq!(g2, g1 + 1, "record_edges must bump");

        // G8 — re-recording the IDENTICAL edge set is a no-op: the table is
        // unchanged, so the generation must NOT bump (else a links-unchanged
        // reindex would needlessly throw away a still-valid gallery cache).
        h.record_edges("a".into(), vec![("b".into(), "link".into())])
            .await
            .unwrap();
        assert_eq!(
            h.index_generation(),
            g2,
            "re-recording an identical edge set must NOT bump"
        );

        // Atlas coords, embedding clears, and compaction don't change the
        // gallery `list_docs` projection → must NOT bump (else every atlas
        // recompute would needlessly throw away the gallery cache).
        h.update_atlas(vec![("a".into(), 0.1, 0.2, 0)])
            .await
            .unwrap();
        h.clear_embeddings().await.unwrap();
        h.compact_all().await.unwrap();
        assert_eq!(
            h.index_generation(),
            g2,
            "atlas / clear_embeddings / compact must not bump"
        );

        // W1.B — atlas labels live in a sqlite side table, exactly like
        // `update_atlas`'s lance columns; writing them must not bump either
        // (invariant #15 — a label refresh must never discard a valid
        // gallery cache).
        h.set_atlas_labels(vec![AtlasLabelRow {
            cluster: 0,
            rank: 1,
            term: "test".into(),
            tf: 1.0,
            ft: 1.0,
            score: 0.5,
            computed_at: 1_700_000_000,
        }])
        .await
        .unwrap();
        assert_eq!(
            h.index_generation(),
            g2,
            "set_atlas_labels must not bump (invariant #15)"
        );

        // W3 T-a — atlas time-lapse frames (V0028) are sqlite side tables
        // too. Neither writing a frame nor pruning frames touches the lance
        // row-set, so neither may bump: a corpus time-lapse that discarded
        // every gallery + facets memo on each recompute would be a pure
        // regression (invariant #15).
        let frame_id = h
            .atlas_frame_insert(
                NewAtlasFrame {
                    created_at_unix: 1_700_000_000,
                    layout: "umap".into(),
                    provenance: crate::storage::sqlite::FrameProvenance::Recorded,
                },
                vec![AtlasFramePoint {
                    artifact_id: "a".into(),
                    x: 0.1,
                    y: 0.2,
                    cluster: 0,
                }],
            )
            .await
            .unwrap();
        assert!(frame_id.is_some(), "the first frame must land");
        assert_eq!(
            h.index_generation(),
            g2,
            "atlas_frame_insert must not bump (invariant #15)"
        );
        // Reads are reads.
        assert_eq!(h.atlas_frames(10).await.unwrap().len(), 1);
        assert_eq!(
            h.atlas_frame_points(frame_id.unwrap()).await.unwrap().len(),
            1
        );
        assert_eq!(h.index_generation(), g2, "frame reads must not bump");
        // And the prune (a DELETE) is still generation-neutral.
        assert_eq!(h.atlas_frames_prune(0).await.unwrap(), 1);
        assert_eq!(
            h.index_generation(),
            g2,
            "atlas_frames_prune must not bump (invariant #15)"
        );

        // Reading-list mutations live entirely in the sqlite side-channel —
        // the gallery `list_docs` projection is untouched, so NONE of them
        // may bump (a spurious bump would discard a valid gallery cache on
        // every list edit).
        let list = h
            .list_create(
                "l_pin".into(),
                "Pin test".into(),
                None,
                false,
                1_700_000_000,
            )
            .await
            .unwrap();
        let entry = h
            .list_entry_add(
                crate::lists::NewListEntry {
                    id: "le_pin".into(),
                    list_id: list.id.clone(),
                    kb: "canon".into(),
                    artifact_id: "abcdef012345".into(),
                    anchor_json: None,
                    note: None,
                    words: None,
                    read_override: None,
                },
                crate::lists::PositionSpec::Last,
                "operator".to_string(),
                1_700_000_001,
            )
            .await
            .unwrap();
        h.list_entry_update(
            entry.id.clone(),
            crate::lists::Patch::Set("note".into()),
            crate::lists::Patch::Keep,
            crate::lists::Patch::Keep,
            "operator".to_string(),
            1_700_000_002,
        )
        .await
        .unwrap();
        h.list_entry_move(
            list.id.clone(),
            entry.id.clone(),
            crate::lists::PositionSpec::First,
            1_700_000_003,
        )
        .await
        .unwrap();
        h.list_entries_sync_resolution(vec![crate::lists::ResolutionUpdate {
            entry_id: entry.id.clone(),
            anchor_stale: false,
            words: Some(10),
        }])
        .await
        .unwrap();
        h.list_import_entries(
            list.id.clone(),
            crate::lists::ImportMode::Append,
            vec![],
            "operator".to_string(),
            1_700_000_004,
        )
        .await
        .unwrap();
        h.list_entry_remove(list.id.clone(), entry.id.clone(), 1_700_000_005)
            .await
            .unwrap();
        h.lists_all().await.unwrap();
        h.list_entries_all().await.unwrap();
        h.list_delete(list.id.clone()).await.unwrap();
        assert_eq!(
            h.index_generation(),
            g2,
            "reading-list mutations must never bump (invariant #15)"
        );

        // Deletes bump.
        h.delete_by_path("/tmp/a.html".into()).await.unwrap();
        let g3 = h.index_generation();
        assert_eq!(g3, g2 + 1, "delete must bump");

        // Dropping all kb data bumps — and the bump fires the instant
        // lance is emptied (before the sqlite purge), so a torn drop can't
        // strand the gallery cache serving the dropped rows.
        h.upsert_doc(Doc::placeholder("c", "/tmp/c.html"))
            .await
            .unwrap();
        let g4 = h.index_generation();
        h.drop_kb_data().await.unwrap();
        assert_eq!(h.index_generation(), g4 + 1, "drop_kb_data must bump");
    }

    /// DCB W1.A — `code_refs` is a sibling side table the gallery never
    /// renders, so a code-ref write must be generation-NEUTRAL even when it
    /// genuinely changed the set. The contrast with `RecordEdges` (which DOES
    /// bump, because edges back the backlink/outlink counts) is the whole
    /// point: a corpus-wide reindex would otherwise discard the gallery memo
    /// once per doc for a signal it never shows.
    // invariant:2 no-generation-bump
    #[tokio::test]
    async fn record_code_refs_never_bumps_generation() {
        let (h, _tmp) = handle().await;
        h.upsert_doc(Doc::placeholder("a", "/tmp/a.html"))
            .await
            .unwrap();
        let g = h.index_generation();

        let header = CodeRefHeaderRow {
            artifact_id: "a".into(),
            doc_hash: "hash1".into(),
            extracted_at: 1_700_000_000,
            code_rev: None,
            ref_count: 1,
            group_count: 0,
            ungrouped_count: 1,
            truncated: false,
        };
        let row = CodeRefRow {
            ordinal: 0,
            kind: "path".into(),
            raw_text: "app/models/order.rb".into(),
            path_hint: Some("app/models/order.rb".into()),
            line_start: None,
            line_end: None,
            line_spans: None,
            symbol_container: None,
            symbol_member: None,
            context: String::new(),
            context_tokens: String::new(),
            group_key: None,
            group_label: None,
            group_anchor: None,
            declared: false,
        };
        assert!(
            h.record_code_refs(header.clone(), vec![row.clone()])
                .await
                .unwrap(),
            "first write changes the set"
        );
        assert_eq!(
            h.index_generation(),
            g,
            "a CHANGING code-ref write must not bump (invariant #2 / #15)"
        );
        // Reads are reads.
        let doc = h.code_refs_of("a".into()).await.unwrap().expect("scanned");
        assert_eq!(doc.refs, vec![row.clone()]);
        assert_eq!(h.code_refs_feed(None, 10, false).await.unwrap().len(), 1);
        assert_eq!(h.index_generation(), g, "code-ref reads must not bump");
        // And the unchanged path is a plain `false`, still no bump.
        assert!(!h.record_code_refs(header, vec![row]).await.unwrap());
        assert_eq!(h.index_generation(), g);
    }

    #[tokio::test]
    async fn delete_doc_removes_row() {
        let (h, _tmp) = handle().await;
        let doc = Doc::placeholder("a", "/tmp/a.html");
        h.upsert_doc(doc).await.unwrap();
        assert_eq!(h.count_rows().await.unwrap(), 1);
        h.delete_doc(ArtifactId::from_html_bytes(
            b"placeholder for id-equality test",
        ))
        .await
        .unwrap();
        // Different artifact id; deletion against unrelated id is a no-op.
        assert_eq!(h.count_rows().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn record_error_and_list() {
        let (h, _tmp) = handle().await;
        let slug = SourceSlug::from_path(std::path::Path::new("/tmp/canon"));
        h.upsert_source(slug.clone(), "/tmp/canon".into(), 1700000000)
            .await
            .unwrap();
        h.record_error(
            "parse".into(),
            slug.clone(),
            "/tmp/canon/bad.html".into(),
            "syntax".into(),
            Some("h1".into()),
            1700000100,
        )
        .await
        .unwrap();
        let errs = h.list_open_errors().await.unwrap();
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].kind, "parse");
    }

    #[tokio::test]
    async fn cloned_handle_targets_same_actor() {
        let (h, _tmp) = handle().await;
        let h2 = h.clone();
        let slug = SourceSlug::from_path(std::path::Path::new("/tmp/canon"));
        h.upsert_source(slug.clone(), "/tmp/canon".into(), 1700000000)
            .await
            .unwrap();
        // The clone should see the source.
        assert_eq!(h2.list_sources().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn vector_query_round_trip() {
        let (h, _tmp) = handle().await;
        let mut doc = Doc::placeholder("vec1", "/tmp/x.html");
        doc.title = "alpha".into();
        doc.body = "first doc".into();
        // Toy embedding (matches Storage tests).
        doc.embedding = Some(toy_embed("alpha first doc"));
        h.upsert_doc(doc).await.unwrap();

        let qvec = toy_embed("alpha first doc");
        let hits = h.vector_query(qvec, 3).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "vec1");
    }

    #[tokio::test]
    async fn hybrid_query_round_trip() {
        let (h, _tmp) = handle().await;
        let mut doc = Doc::placeholder("h1", "/tmp/x.html");
        doc.title = "Borrow".into();
        doc.body = "lifetime conflicts".into();
        doc.embedding = Some(toy_embed("Borrow lifetime conflicts"));
        h.upsert_doc(doc).await.unwrap();
        h.ensure_fts_index().await.unwrap();

        let qvec = toy_embed("Borrow lifetime conflicts");
        let hits = h.hybrid_query("borrow".into(), qvec, 3).await.unwrap();
        assert!(!hits.is_empty());
        assert_eq!(hits[0].id, "h1");
    }

    #[tokio::test]
    async fn ensure_vector_index_round_trip() {
        let (h, _tmp) = handle().await;
        // Empty table: must not error.
        h.ensure_vector_index().await.unwrap();
        // Idempotent.
        h.ensure_vector_index().await.unwrap();
    }

    #[tokio::test]
    async fn compact_all_round_trip() {
        // Drive enough upserts to give the optimize pass something to do.
        // Lance's compaction won't always coalesce a tiny dataset (rows
        // < threshold), so we assert on the no-error path plus on the
        // before/after fragment count shape from `dataset_stats`. The
        // important thing is the wire — actor msg → lance call → stats
        // back — not a specific minimum bytes_pruned.
        let (h, _tmp) = handle().await;
        for i in 0..12 {
            let mut doc = Doc::placeholder(format!("c{i}"), format!("/tmp/c{i}.html"));
            doc.title = format!("doc {i}");
            doc.body = format!("body content {i}");
            doc.embedding = Some(toy_embed(&format!("doc body {i}")));
            h.upsert_doc(doc).await.unwrap();
        }
        let before = h.dataset_stats().await.unwrap();
        assert_eq!(before.rows, 12);
        // Each upsert creates its own fragment, so we expect ≥ 12.
        assert!(
            before.fragments >= 12,
            "expected ≥12 fragments after 12 individual upserts, got {}",
            before.fragments
        );
        let stats = h.compact_all().await.unwrap();
        let after = h.dataset_stats().await.unwrap();
        // After the compaction the dataset should hold the same
        // logical rows but with strictly fewer fragments than the
        // pre-compact count.
        assert_eq!(after.rows, 12);
        assert!(
            after.fragments < before.fragments,
            "expected compaction to reduce fragments ({} → {}); stats: {:?}",
            before.fragments,
            after.fragments,
            stats
        );
    }

    /// Off-loop compaction: messages fired while a compact is in flight must
    /// all complete — reads are serviced inline, lance writes are parked and
    /// replayed FIFO after the optimize — and the deferred write's effects
    /// (row visible, exactly one generation bump) match the serial order.
    #[tokio::test]
    async fn compact_in_flight_defers_writes_and_serves_reads() {
        let (h, _tmp) = handle().await;
        for i in 0..12 {
            let mut doc = Doc::placeholder(format!("d{i}"), format!("/tmp/d{i}.html"));
            doc.title = format!("doc {i}");
            doc.body = format!("body content {i}");
            doc.embedding = Some(toy_embed(&format!("doc body {i}")));
            h.upsert_doc(doc).await.unwrap();
        }
        let gen_before = h.index_generation();

        // Fire the compact WITHOUT awaiting it, then immediately a write and
        // a read. Whatever the interleave (the optimize may finish before the
        // sends land), every reply must arrive — no deadlock, no lost message
        // — and the final state must equal the serial order's.
        let hc = h.clone();
        let compact = tokio::spawn(async move { hc.compact_all().await });
        let hw = h.clone();
        let write = tokio::spawn(async move {
            let mut doc = Doc::placeholder("d12".to_string(), "/tmp/d12.html".to_string());
            doc.title = "doc 12".into();
            doc.body = "body content 12".into();
            doc.embedding = Some(toy_embed("doc body 12"));
            hw.upsert_doc(doc).await
        });
        // Reads must not park behind the in-flight compact.
        let seen = h.list_docs(u32::MAX).await.unwrap();
        assert!(seen.len() >= 12, "read during compact lost rows");

        write.await.unwrap().unwrap();
        compact.await.unwrap().unwrap();
        assert_eq!(h.count_rows().await.unwrap(), 13);
        assert_eq!(
            h.index_generation(),
            gen_before + 1,
            "the deferred upsert must bump exactly once; compact never bumps"
        );
        // The doc written during the compaction window is queryable after.
        assert!(h.get_by_id("d12".to_string()).await.unwrap().is_some());
    }

    /// Two compact requests cannot overlap inside one actor, and a read
    /// is not parked behind that window.
    ///
    /// The actor loop serialises maintenance: `run` awaits the pass it
    /// started, and a second `CompactAll` / `CompactAllWithRetention` is
    /// write-class and `defers_during_maintenance`, so it is parked in
    /// `pending` rather than spawned. Reads are not in that set.
    #[tokio::test]
    async fn two_compact_requests_do_not_overlap() {
        let (tx, _rx) = oneshot::channel();
        let compact = StorageMsg::CompactAll { reply: tx };
        assert!(!is_read_lane(&compact), "compact is not a read");
        assert!(
            StorageActor::defers_during_maintenance(&compact),
            "a second CompactAll is parked, not spawned beside the in-flight pass"
        );
        let (tx, _rx) = oneshot::channel();
        let compact_ret = StorageMsg::CompactAllWithRetention {
            retention_minutes: 24 * 60,
            delete_unverified: false,
            reply: tx,
        };
        assert!(!is_read_lane(&compact_ret));
        assert!(
            StorageActor::defers_during_maintenance(&compact_ret),
            "CompactAllWithRetention shares the same exclusive window"
        );

        let (tx, _rx) = oneshot::channel();
        let read = StorageMsg::CountRows { reply: tx };
        assert!(is_read_lane(&read), "reads stay on the inline compact path");
        assert!(
            !StorageActor::defers_during_maintenance(&read),
            "reads must not be parked behind compact"
        );

        let (h, _tmp) = handle().await;
        for i in 0..12 {
            h.upsert_doc(Doc::placeholder(format!("o{i}"), format!("/tmp/o{i}.html")))
                .await
                .unwrap();
        }

        let h1 = h.clone();
        let h2 = h.clone();
        let first = tokio::spawn(async move { h1.compact_all().await });
        let second = tokio::spawn(async move {
            // Same 24h / delete_unverified=false policy as production
            // `compact_all`. Exercises the other compact variant on the
            // same exclusive spawn, without changing that default.
            h2.compact_all_with_retention(24 * 60, false).await
        });

        // Not parked behind either compact. A timeout so a regression
        // that deadlocks the read fails instead of hanging the suite.
        // Classification above is what proves the read is not deferred;
        // this is the live no-deadlock check.
        let rows = tokio::time::timeout(Duration::from_secs(30), h.count_rows())
            .await
            .expect("read parked behind compact")
            .unwrap();
        assert!(rows >= 12, "read during compact lost rows");

        first.await.unwrap().unwrap();
        second.await.unwrap().unwrap();
        assert_eq!(
            h.compact_max_in_flight(),
            1,
            "two compact passes overlapped inside one actor"
        );
    }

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

    #[tokio::test]
    async fn history_open_then_scroll_round_trip_via_actor() {
        let (h, _tmp) = handle().await;
        let first = h
            .history_record_open("artA".into(), 1_700_000_000, None, "operator".into())
            .await
            .unwrap();
        assert_eq!(first.scroll_y, 0);
        assert!(first.is_new_visit);
        let n = h
            .history_update_scroll(first.id, 768, 2400, 1_700_000_010)
            .await
            .unwrap();
        assert_eq!(n, 1);
        // Within the visit window — resume returns the saved scroll.
        let resumed = h
            .history_record_open("artA".into(), 1_700_000_300, None, "operator".into())
            .await
            .unwrap();
        assert_eq!(resumed.id, first.id);
        assert_eq!(resumed.scroll_y, 768);
        assert!(!resumed.is_new_visit);

        let rows = h.history_list(10, None, None, None).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, "open");
        assert_eq!(rows[0].scroll_y, 768);
    }

    #[tokio::test]
    async fn history_search_and_comment_via_actor() {
        let (h, _tmp) = handle().await;
        h.history_record_search("rust".into(), 1_700_000_000, "operator".into())
            .await
            .unwrap();
        h.history_record_comment(
            "artB".into(),
            "c-1".into(),
            1_700_000_050,
            "operator".into(),
        )
        .await
        .unwrap();
        let rows = h.history_list(10, None, None, None).await.unwrap();
        assert_eq!(rows.len(), 2);
        // Newest first.
        assert_eq!(rows[0].kind, "comment");
        assert_eq!(rows[1].kind, "search");
    }

    #[tokio::test]
    async fn shares_round_trip_via_actor() {
        let (h, _tmp) = handle().await;
        let row = ShareRow {
            name: "kb-share-z-1".into(),
            target: "research/z.html".into(),
            host: "cloudflare-pages".into(),
            deployed_url: "https://kb-share-z-1.pages.dev".into(),
            gate: Some("google".into()),
            cf_account_id: Some("acct".into()),
            pages_project: Some("kb-share-z-1".into()),
            cf_deployment_id: Some("dep".into()),
            access_app_id: Some("app".into()),
            access_policy_id: Some("pol".into()),
            github_repo: None,
            created_at_unix: 1_700_000_000,
            updated_at_unix: 1_700_000_000,
        };
        h.shares_insert(row.clone()).await.unwrap();
        let got = h.shares_get("kb-share-z-1".into()).await.unwrap().unwrap();
        assert_eq!(got, row);
        let by_target = h
            .shares_get_by_target("research/z.html".into())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(by_target.name, "kb-share-z-1");
        assert_eq!(h.shares_list().await.unwrap().len(), 1);
        assert_eq!(h.shares_delete("kb-share-z-1".into()).await.unwrap(), 1);
        assert!(h.shares_list().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn shutdown_closes_actor() {
        let (h, _tmp) = handle().await;
        h.shutdown().await;
        // Allow the task to process Shutdown and exit.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        // Subsequent op fails because the receiver dropped.
        let result = h.list_sources().await;
        assert!(result.is_err());
    }

    /// N8: queue_depth() reflects pending channel slots. With the actor
    /// freshly spawned and idle, depth is 0. Capacity matches the exposed
    /// `CHANNEL_CAPACITY` const (surfaced as the metrics queue gauge).
    #[tokio::test]
    async fn queue_depth_reports_zero_on_idle_handle() {
        let (h, _tmp) = handle().await;
        // Let the actor settle.
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        assert_eq!(h.queue_depth(), 0, "idle actor has no pending messages");
        assert_eq!(StorageHandle::queue_capacity(), CHANNEL_CAPACITY);
    }

    #[tokio::test]
    async fn corkboard_round_trip_via_actor() {
        let (h, _tmp) = handle().await;
        assert_eq!(h.corkboard_count().await.unwrap(), 0);
        assert!(h.corkboard_add("abc".into(), 1_700_000_000).await.unwrap());
        // Idempotent: second add returns false; count stays at 1.
        assert!(!h.corkboard_add("abc".into(), 1_700_999_999).await.unwrap());
        assert!(h.corkboard_add("zzz".into(), 1_700_000_500).await.unwrap());
        assert_eq!(h.corkboard_count().await.unwrap(), 2);

        let list = h.corkboard_list().await.unwrap();
        // Newest first.
        assert_eq!(list[0].artifact_id, "zzz");
        assert_eq!(list[1].artifact_id, "abc");
        // Idempotency preserved the original created_at on `abc`.
        assert_eq!(list[1].created_at_unix, 1_700_000_000);

        assert!(h.corkboard_remove("abc".into()).await.unwrap());
        assert!(!h.corkboard_remove("abc".into()).await.unwrap());
        assert_eq!(h.corkboard_count().await.unwrap(), 1);
    }

    /// SC4 — the read-lane classifier is conservative: searches/gets/lists/
    /// counts + the search-support `Ensure*Index` trio are read-class;
    /// EVERYTHING else — every mutation, the WRITE arms of the mixed
    /// history/reading families, admin/meta, and control — is write-class,
    /// including the default fallthrough. A write misclassified as read could
    /// jump earlier writes and break write-FIFO, so this pins the boundary.
    #[test]
    fn read_lane_classification_is_conservative() {
        fn lane<T>(build: impl FnOnce(oneshot::Sender<Result<T>>) -> StorageMsg) -> bool {
            let (tx, _rx) = oneshot::channel::<Result<T>>();
            is_read_lane(&build(tx))
        }

        // Reads (read lane).
        assert!(lane(|reply| StorageMsg::Bm25Query {
            q: "x".into(),
            limit: 5,
            typo_tolerance: false,
            rows: RowFilter::All,
            reply
        }));
        assert!(lane(|reply| StorageMsg::BoundaryCandidates {
            q: "x".into(),
            limit: 5,
            reply
        }));
        assert!(lane(|reply| StorageMsg::RowsWithWord {
            ask: WordAsk {
                terms: "x".into(),
                letters: 1,
                same_start: false,
                place: crate::storage::lance::WordIn::Text,
                rows: RowFilter::All,
                live: false,
                limit: 5,
            },
            reply
        }));
        assert!(lane(|reply| StorageMsg::RankedAmong {
            q: "x".into(),
            query_vec: None,
            limit: 5,
            rows: RowFilter::All,
            ids: vec!["a".into()],
            reply
        }));
        assert!(lane(|reply| StorageMsg::RecallRows {
            query: RecallQuery::Newest,
            limit: 5,
            filter: RecallFilter {
                rows: RowFilter::All,
                exclude: Vec::new(),
            },
            reply
        }));
        assert!(lane(|reply| StorageMsg::EnsureFtsIndex { reply }));
        assert!(lane(|reply| StorageMsg::EnsureVectorIndex { reply }));
        assert!(lane(|reply| StorageMsg::EnsureChunkVectorIndex { reply }));
        assert!(lane(|reply| StorageMsg::RowKinds { reply }));
        assert!(lane(|reply| StorageMsg::MemoryCounts { reply }));
        assert!(lane(|reply| StorageMsg::ListLinkNames { reply }));
        assert!(lane(|reply| StorageMsg::ListDocsByPathPrefix {
            dir: "/a/".into(),
            reply
        }));
        assert!(lane(|reply| StorageMsg::ListDocs {
            limit: 1,
            rows: RowFilter::All,
            reply
        }));
        assert!(lane(|reply| StorageMsg::GetById {
            id: "a".into(),
            reply
        }));
        // MI-W2.4a — the lineage-walk reads.
        assert!(lane(|reply| StorageMsg::LineageById {
            id: "a".into(),
            reply
        }));
        assert!(lane(|reply| StorageMsg::FindSupersededBy {
            target_id: "a".into(),
            reply
        }));
        // W2.3a — the true-neighbors route's embedding lookups.
        assert!(lane(|reply| StorageMsg::EmbeddingById {
            id: "a".into(),
            reply
        }));
        assert!(lane(|reply| StorageMsg::EmbeddingsByIds {
            ids: vec!["a".into()],
            reply
        }));
        // W2.11 — the prompt-browse route's read.
        assert!(lane(|reply| StorageMsg::PromptById {
            id: "a".into(),
            reply
        }));
        assert!(lane(|reply| StorageMsg::CountRows { reply }));
        // OL IDEA5 — the activity-window sessions read.
        assert!(lane(|reply| StorageMsg::SessionsActiveSince {
            since_unix: 0,
            until_unix: None,
            limit: 1,
            reply
        }));
        assert!(lane(|reply| StorageMsg::BacklinksOf {
            id: "a".into(),
            reply
        }));
        assert!(lane(|reply| StorageMsg::HistoryList {
            limit: 1,
            before_unix: None,
            kind_filter: None,
            user: None,
            reply
        }));
        // W2.10 — the calendar's day/kind aggregate is a read too.
        assert!(lane(|reply| StorageMsg::HistoryCountsByDay {
            from_unix: 0,
            to_unix: 1,
            reply
        }));
        // A reading READ that from_msg's History arm does NOT list (it falls to
        // StorageKind::Read) — must still be read-class here.
        assert!(lane(|reply| StorageMsg::ReadingRollup {
            user: "operator".into(),
            reply
        }));
        // IDEA2 — the since-visit reads are read-class too.
        assert!(lane(|reply| StorageMsg::HistoryWebVisits {
            artifact_id: "a".into(),
            user: "operator".into(),
            limit: 2,
            reply
        }));
        assert!(lane(|reply| StorageMsg::ReadingLastWebOpen {
            user: "operator".into(),
            reply
        }));
        assert!(lane(|reply| StorageMsg::ReadingPlaces {
            ids: vec!["a".into()],
            user: "operator".into(),
            reply
        }));
        assert!(lane(|reply| StorageMsg::SessionsGet {
            session_id: "s".into(),
            reply
        }));
        assert!(lane(|reply| StorageMsg::SessionsGetByArtifactIds {
            artifact_ids: vec!["a".into()],
            reply
        }));
        assert!(lane(|reply| StorageMsg::SessionsInScope {
            scope: SessionScope::default(),
            reply
        }));
        assert!(lane(|reply| StorageMsg::SessionsProjectRows { reply }));
        assert!(lane(|reply| StorageMsg::SessionsStartRows { reply }));
        assert!(lane(|reply| StorageMsg::ListsAll { reply }));
        assert!(lane(|reply| StorageMsg::GetAtlasLabels { reply }));
        // W3 T-a — the atlas time-lapse READS (V0028 frame list + points).
        assert!(lane(|reply| StorageMsg::AtlasSnapshotsList {
            limit: 1,
            reply
        }));
        assert!(lane(|reply| StorageMsg::AtlasSnapshotPoints {
            snapshot_id: 1,
            reply
        }));
        // MI-W1.2/W1.3 — the memory-recall ledger's aggregate read.
        assert!(lane(|reply| StorageMsg::MemoryRecallsCountsForIds {
            memory_kb: None,
            memory_ids: vec!["a".into()],
            until_unix: None,
            reply
        }));
        assert!(lane(|reply| StorageMsg::MemoryRecallsForSession {
            session_id: "s".into(),
            reply
        }));
        assert!(lane(|reply| StorageMsg::MemoryRecallsServedToSession {
            logical_sid: "s".into(),
            since_unix: 0,
            reply
        }));
        // MI-W4.2a — the per-week histogram sibling read.
        assert!(lane(|reply| StorageMsg::MemoryRecallsWeeklyForIds {
            memory_kb: None,
            memory_ids: vec!["a".into()],
            now_unix: 0,
            reply
        }));
        // CT-B2 — the memory-side reverse read.
        assert!(lane(|reply| StorageMsg::MemoryRecallsForMemory {
            memory_kb: "notes".into(),
            memory_id: "a".into(),
            limit: 50,
            reply
        }));
        // CT-F1 — the memory<->commit exact-id read.
        assert!(lane(|reply| StorageMsg::MemoryCommitsForMemory {
            memory_id: "a".into(),
            limit: 50,
            reply
        }));

        // Writes (write lane).
        assert!(!lane(|reply| StorageMsg::UpsertDoc {
            doc: Box::new(Doc::placeholder("a", "/a.html")),
            reply
        }));
        assert!(!lane(|reply| StorageMsg::DeleteByPath {
            path: "/a.html".into(),
            reply
        }));
        // Mixed-family WRITES: history/reading writes are NOT read-class.
        assert!(!lane(|reply| StorageMsg::HistoryRecordOpen {
            artifact_id: "a".into(),
            now_unix: 0,
            source: None,
            user: "operator".into(),
            reply
        }));
        assert!(!lane(|reply| StorageMsg::ReadingMark {
            artifact_id: "a".into(),
            user: "operator".into(),
            mark: None,
            now_unix: 0,
            reply
        }));
        assert!(!lane(|reply| StorageMsg::ReadingSetActive {
            visit_id: 1,
            active_ms: 0,
            last_section: None,
            now_unix: 0,
            reply
        }));
        assert!(!lane(|reply| StorageMsg::RecordEdges {
            from_id: "a".into(),
            to_kinds: vec![],
            reply
        }));
        // DCB W1.A — the code-ref WRITE stays write-lane (conservative
        // default); both READS are read-lane.
        assert!(!lane(|reply| StorageMsg::RecordCodeRefs {
            header: Box::new(CodeRefHeaderRow {
                artifact_id: "a".into(),
                doc_hash: "h".into(),
                extracted_at: 0,
                code_rev: None,
                ref_count: 0,
                group_count: 0,
                ungrouped_count: 0,
                truncated: false,
            }),
            refs: vec![],
            reply
        }));
        assert!(lane(|reply| StorageMsg::CodeRefsOf {
            artifact_id: "a".into(),
            reply
        }));
        assert!(lane(|reply| StorageMsg::CodeRefsOfMany {
            artifact_ids: vec!["a".into()],
            reply
        }));
        assert!(lane(|reply| StorageMsg::CodeRefsFeed {
            after: None,
            limit: 10,
            with_refs: false,
            reply
        }));
        assert!(lane(|reply| StorageMsg::CodeRefsByTarget {
            path: "a.rb".into(),
            with_refs: false,
            reply
        }));
        assert!(!lane(|reply| StorageMsg::DedupeDocs { reply }));
        assert!(!lane(|reply| StorageMsg::TouchMtimes {
            rows: vec![],
            reply
        }));
        assert!(!lane(|reply| StorageMsg::UpdateAtlas {
            rows: vec![],
            reply
        }));
        assert!(!lane(|reply| StorageMsg::SetAtlasLabels {
            labels: vec![],
            reply
        }));
        // W3 T-a — the atlas time-lapse WRITES. Sqlite-only, but still
        // write-class: pulling a frame insert ahead of the `UpdateAtlas`
        // write it follows would break write-FIFO.
        assert!(!lane(|reply| StorageMsg::AtlasSnapshotInsert {
            frame: Box::new(NewAtlasFrame {
                created_at_unix: 0,
                layout: "umap".into(),
                provenance: crate::storage::sqlite::FrameProvenance::Recorded,
            }),
            points: vec![],
            reply
        }));
        assert!(!lane(|reply| StorageMsg::AtlasSnapshotPrune {
            keep: 1,
            reply
        }));
        assert!(!lane(|reply| StorageMsg::CompactAll { reply }));
        // MI-W1.1 — the memory-recall ledger's write is write-class too.
        assert!(!lane(|reply| StorageMsg::MemoryRecallsReplace {
            artifact_id: "cap-1".into(),
            rows: vec![],
            reply
        }));
        // V0042 — a live-serve append is a write. Not on the read lane.
        assert!(!lane(|reply| StorageMsg::MemoryRecallsAppend {
            session_id: "sid".into(),
            rows: vec![],
            reply
        }));
        // CT-F1 — so is the memory<->commit ledger's.
        assert!(!lane(|reply| StorageMsg::MemoryCommitsReplace {
            artifact_id: "cap-1".into(),
            rows: vec![],
            reply
        }));
        // Control + the test-only panic default to write.
        assert!(!is_read_lane(&StorageMsg::Shutdown));
        assert!(!lane(|reply| StorageMsg::PanicForTest { reply }));
    }

    /// An actor that updates its indexes `settle` after the last write, with
    /// no spacing between two updates.
    async fn indexing_handle(lance: PathBuf, sqlite: PathBuf, settle: Duration) -> StorageHandle {
        StorageActor::spawn_inner(
            lance,
            sqlite,
            None,
            Arc::new(PipelineMetrics::disabled()),
            crate::storage::lance::LanceOptions::unbounded(),
            Some(settle),
        )
        .await
        .unwrap()
    }

    async fn wait_for_index_update(h: &StorageHandle) {
        tokio::time::timeout(Duration::from_secs(120), async {
            while h.index_update_count() == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the index update never ran");
    }

    fn titled(i: usize) -> Doc {
        let mut doc = Doc::placeholder(format!("t{i}"), format!("/tmp/t{i}.html"));
        doc.title = format!("Ballots number{i}");
        doc
    }

    /// The whole path a search route takes builds nothing: the row written a
    /// moment ago is found, and the table is at the same version afterwards.
    /// The `Ensure*Index` checks are reads, a maintenance pass included.
    // invariant: no request performs index maintenance.
    #[tokio::test]
    async fn a_search_right_after_a_write_finds_the_row_and_builds_nothing() {
        for msg in [
            StorageMsg::EnsureFtsIndex {
                reply: oneshot::channel().0,
            },
            StorageMsg::EnsureVectorIndex {
                reply: oneshot::channel().0,
            },
            StorageMsg::EnsureChunkVectorIndex {
                reply: oneshot::channel().0,
            },
        ] {
            assert!(is_read_lane(&msg) && !StorageActor::defers_during_maintenance(&msg));
        }

        let tmp = tempfile::tempdir().unwrap();
        // The update stays pending for the whole test.
        let h = indexing_handle(
            tmp.path().join("lance"),
            tmp.path().join("index.db"),
            Duration::from_secs(3600),
        )
        .await;
        h.upsert_doc(titled(0)).await.unwrap();
        let before = h.dataset_stats().await.unwrap().versions;

        h.ensure_fts_index().await.unwrap();
        h.ensure_vector_index().await.unwrap();
        h.ensure_chunk_vector_index().await.unwrap();
        let hits = h.bm25_query("ballot".into(), 5, false).await.unwrap();
        assert_eq!(hits.len(), 1, "found while the update is pending");
        assert_eq!(hits[0].id, "t0");
        assert_eq!(h.dataset_stats().await.unwrap().versions, before);
        assert_eq!(h.index_update_count(), 0);
    }

    /// Many writes in a row cause one update, which runs by itself.
    #[tokio::test]
    async fn a_burst_of_writes_causes_a_bounded_number_of_index_updates() {
        let tmp = tempfile::tempdir().unwrap();
        let h = indexing_handle(
            tmp.path().join("lance"),
            tmp.path().join("index.db"),
            Duration::from_secs(1),
        )
        .await;
        const WRITES: usize = 24;
        let mut replies = Vec::with_capacity(WRITES);
        for i in 0..WRITES {
            replies.push(h.send_no_wait(|reply| StorageMsg::UpsertDoc {
                doc: Box::new(titled(i)),
                reply,
            }));
        }
        for reply in replies {
            reply.await.unwrap().unwrap();
        }
        wait_for_index_update(&h).await;
        // Long enough for a second one to start if anything still asked for it.
        tokio::time::sleep(Duration::from_secs(3)).await;
        let updates = h.index_update_count();
        assert!(
            (1..=2).contains(&updates),
            "{WRITES} writes caused {updates} index updates"
        );
        let hits = h.bm25_query("ballot".into(), 50, false).await.unwrap();
        assert_eq!(hits.len(), WRITES, "every row is found afterwards");
    }

    /// Updates that keep starting while writes and searches arrive lose
    /// neither, and never overlap each other or a compaction.
    #[tokio::test]
    async fn index_updates_interleave_with_writes_searches_and_compaction() {
        let tmp = tempfile::tempdir().unwrap();
        let h = indexing_handle(
            tmp.path().join("lance"),
            tmp.path().join("index.db"),
            Duration::from_millis(1),
        )
        .await;
        let mut compact = None;
        for i in 0..8 {
            h.upsert_doc(titled(i)).await.unwrap();
            let hits = h.bm25_query(format!("number{i}"), 5, false).await.unwrap();
            assert_eq!(hits.len(), 1, "write {i} is found at once");
            if i == 3 {
                let h = h.clone();
                compact = Some(tokio::spawn(async move { h.compact_all().await }));
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        compact.expect("started at i == 3").await.unwrap().unwrap();
        wait_for_index_update(&h).await;
        assert_eq!(h.count_rows().await.unwrap(), 8);
        let hits = h.bm25_query("ballot".into(), 50, false).await.unwrap();
        assert_eq!(hits.len(), 8);
        assert_eq!(h.compact_max_in_flight(), 1, "two passes overlapped");
    }

    /// A restart over a table whose indexes are behind updates them once; the
    /// restart after that has nothing to do.
    #[tokio::test]
    async fn a_restart_schedules_an_index_update_only_when_one_is_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let lance = tmp.path().join("lance");
        let raw = Storage::open(&lance, None).await.unwrap();
        raw.upsert_docs(&[titled(0), titled(1)]).await.unwrap();
        drop(raw);

        let settle = Duration::from_millis(50);
        let h = indexing_handle(lance.clone(), tmp.path().join("first.db"), settle).await;
        wait_for_index_update(&h).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(h.index_update_count(), 1, "exactly one update");
        h.shutdown().await;

        let h = indexing_handle(lance, tmp.path().join("second.db"), settle).await;
        let versions = h.dataset_stats().await.unwrap().versions;
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(h.index_update_count(), 0, "the index on disk is current");
        assert_eq!(h.dataset_stats().await.unwrap().versions, versions);
        let hits = h.bm25_query("ballot".into(), 5, false).await.unwrap();
        assert_eq!(hits.len(), 2);
    }

    /// A table that an older build left with a vector index part per write is
    /// put right by the one update after a start, while searches are answered,
    /// and its fragments can be joined from then on. The next start finds
    /// nothing to do.
    #[tokio::test]
    async fn a_start_repairs_a_table_full_of_vector_segments_once() {
        let tmp = tempfile::tempdir().unwrap();
        let lance = tmp.path().join("lance");
        let raw = Storage::open(&lance, Some(16)).await.unwrap();
        raw.plant_vector_segments_for_test(300, 6).await;
        drop(raw);

        let settle = Duration::from_millis(50);
        let h = indexing_handle(lance.clone(), tmp.path().join("first.db"), settle).await;
        assert_eq!(h.dataset_stats().await.unwrap().fragments, 7);
        let centre = Storage::group_centre_for_test(3);
        let found = h.vector_query(centre.clone(), 9).await.unwrap();
        assert_eq!(found.len(), 9, "answered before or during the repair");
        wait_for_index_update(&h).await;
        let exact: Vec<String> = (0..9).map(|n| format!("v{:04}", 3 + 32 * n)).collect();
        let hits = h.vector_query(centre, 9).await.unwrap();
        assert_eq!(hits.into_iter().map(|d| d.id).collect::<Vec<_>>(), exact);
        h.compact_all().await.unwrap();
        assert_eq!(h.dataset_stats().await.unwrap().fragments, 1);
        assert_eq!(h.index_update_count(), 1, "the compaction asks for none");
        assert_eq!(h.compact_max_in_flight(), 1, "two passes overlapped");
        h.shutdown().await;

        let h = indexing_handle(lance, tmp.path().join("second.db"), settle).await;
        let versions = h.dataset_stats().await.unwrap().versions;
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(h.index_update_count(), 0);
        assert_eq!(h.dataset_stats().await.unwrap().versions, versions);
    }

    /// An actor that keeps no old version at all, with the first removal due
    /// now, over a table where one document was edited a few times.
    async fn pruning_actor(tmp: &Path) -> (StorageActor, StorageHandle) {
        let (mut actor, h) = StorageActor::open(
            tmp.join("lance"),
            tmp.join("index.db"),
            None,
            Arc::new(PipelineMetrics::disabled()),
            crate::storage::lance::LanceOptions::unbounded(),
            // No index update while the test runs.
            Some(Duration::from_secs(3600)),
        )
        .await
        .unwrap();
        for _ in 0..4 {
            actor.storage.upsert_docs(&[titled(0)]).await.unwrap();
        }
        actor.prune = Some(PruneSchedule {
            due: Instant::now(),
            every: Duration::from_secs(3600),
            keep_minutes: 0,
        });
        (actor, h)
    }

    /// Old versions go by themselves, on a corpus that no compaction ever runs
    /// on, and the rows stay.
    #[tokio::test]
    async fn old_versions_are_removed_without_a_compaction() {
        let tmp = tempfile::tempdir().unwrap();
        let (actor, h) = pruning_actor(tmp.path()).await;
        let before = actor.storage.dataset_stats().await.unwrap();
        assert!(before.versions > 4, "{before:?}");
        tokio::spawn(actor.run());

        tokio::time::timeout(Duration::from_secs(120), async {
            while h.dataset_stats().await.unwrap().versions > 1 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the old versions were never removed");
        let after = h.dataset_stats().await.unwrap();
        assert_eq!((after.rows, after.fragments), (1, before.fragments));
        assert!(h.last_compact().is_none());
        let doc = h.get_by_id("t0".into()).await.unwrap().unwrap();
        assert_eq!(doc.title, titled(0).title);

        // The next one is an hour away, so new versions stay for now.
        h.upsert_doc(titled(1)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(h.dataset_stats().await.unwrap().versions, 2);
    }

    /// A compaction has just removed the old versions, so the removal on the
    /// timer starts counting again.
    #[tokio::test]
    async fn a_compaction_puts_the_next_removal_off() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut actor, _h) = pruning_actor(tmp.path()).await;
        let started = Instant::now();
        let (reply, compacted) = oneshot::channel();
        actor
            .compact_off_loop(
                started,
                StorageKind::Maintenance,
                StorageMsg::CompactAll { reply },
                &mut VecDeque::new(),
            )
            .await;
        compacted.await.unwrap().unwrap();
        let due = actor.prune.as_ref().unwrap().due;
        assert!(due >= started + Duration::from_secs(3600));
    }

    /// The timing rules, without a clock: a burst moves one deadline, a
    /// stream of writes cannot move it for ever, the configured spacing and a
    /// failure push it out, and nothing is due when nothing is behind.
    #[test]
    fn index_schedule_coalesces_writes_and_honours_the_limits() {
        let settle = Duration::from_secs(2);
        let t0 = Instant::now();
        let at = |secs: u64| t0 + Duration::from_secs(secs);
        let free = Some(Duration::ZERO);

        let mut s = IndexSchedule::new(settle, t0);
        s.observe(0, at(1));
        assert_eq!(s.due(free, at(1)), None, "no write yet");
        s.observe(1, at(1));
        assert_eq!(s.due(free, at(1)), Some(at(3)));
        s.observe(7, at(2));
        assert_eq!(s.due(free, at(2)), Some(at(4)), "one deadline, moved");
        s.observe(7, at(3));
        assert_eq!(s.due(free, at(3)), Some(at(4)), "no new write, not moved");
        assert_eq!(s.due(None, at(3)), None, "no index is behind");
        assert_eq!(
            s.due(Some(Duration::from_secs(300)), at(3)),
            Some(at(303)),
            "held back by the spacing"
        );

        for sec in 4..60 {
            s.observe(100 + sec, at(sec));
        }
        assert_eq!(s.due(free, at(31)), Some(at(31)), "writes never paused");

        s.finished(false, None, at(61));
        assert_eq!(s.due(free, at(61)), None);
        s.observe(1_000, at(70));
        s.finished(true, Some(INDEX_RETRY), at(71));
        assert_eq!(s.due(free, at(71)), Some(at(71) + INDEX_RETRY));
    }

    /// SC4 (1) — a foreground read must not park behind a bulk-ingest write
    /// backlog on the same actor. A synthetic 500-deep write backlog (each write
    /// occupies the actor for 1 ms, standing in for slow ingest) is staged before
    /// the read; under one FIFO queue the read would be answered with none of it
    /// left. What is counted is the backlog, not time: a slow machine slows the
    /// read and the writes alike, and once failed a limit in milliseconds.
    #[tokio::test]
    async fn read_jumps_ingest_backlog() {
        let (h, _tmp) = handle().await;
        h.upsert_doc(Doc::placeholder("seed", "/tmp/seed.html"))
            .await
            .unwrap();

        // Stage the backlog with NOTHING draining yet: the current-thread test
        // runtime can't run the actor task while this loop never awaits.
        const BACKLOG: usize = 500;
        let mut staged = Vec::with_capacity(BACKLOG);
        for _ in 0..BACKLOG {
            staged.push(h.send_no_wait(|reply| StorageMsg::SlowWriteForTest { ms: 1, reply }));
        }
        assert_eq!(
            h.queue_depth(),
            BACKLOG,
            "the 500 writes are staged in the write lane, undrained"
        );

        h.list_docs(10).await.unwrap();
        // The writes go on while the read runs, so some are gone by now.
        let left = h.queue_depth();
        assert!(
            left > BACKLOG / 2,
            "the read jumped the backlog: {left} of {BACKLOG} writes still wait"
        );
        // Keep the staged receivers alive until here so the actor's replies
        // aren't dropped mid-drain (handlers still run regardless).
        drop(staged);
    }

    /// SC4 (2) — writes stay FIFO among themselves even while reads jump the
    /// queue. We interleave a priority read before each append to the same
    /// list; the read-lane priority must never reorder the writes, so the
    /// entries land in exact append order.
    #[tokio::test]
    async fn write_lane_preserves_fifo_under_interleaved_reads() {
        let (h, _tmp) = handle().await;
        let list = h
            .list_create("L".into(), "L".into(), None, false, 1_700_000_000)
            .await
            .unwrap();

        const N: usize = 20;
        let mut entry_rxs = Vec::with_capacity(N);
        for i in 0..N {
            // A read jumps ahead (dropped — we don't need its reply)…
            let _read = h.send_no_wait(|reply| StorageMsg::CountRows { reply });
            drop(_read);
            // …but this append must keep its FIFO slot among the writes.
            let entry = crate::lists::NewListEntry {
                id: format!("e{i:02}"),
                list_id: list.id.clone(),
                kb: "canon".into(),
                artifact_id: format!("aid{i}"),
                anchor_json: None,
                note: None,
                words: None,
                read_override: None,
            };
            entry_rxs.push(h.send_no_wait(|reply| StorageMsg::ListEntryAdd {
                entry,
                pos: crate::lists::PositionSpec::Last,
                now_unix: 1_700_000_100 + i as i64,
                user: "operator".into(),
                reply,
            }));
        }
        for rx in entry_rxs {
            rx.await.unwrap().unwrap();
        }

        let entries = h.list_entries_for_list(list.id.clone()).await.unwrap();
        let got: Vec<String> = entries.into_iter().map(|e| e.id).collect();
        let expected: Vec<String> = (0..N).map(|i| format!("e{i:02}")).collect();
        assert_eq!(
            got, expected,
            "appends must land in FIFO order despite interleaved priority reads"
        );
    }

    /// SC4 (3) — the write-starvation bound holds: a relentless read stream
    /// cannot defer a waiting write forever. One write (an upsert taking the
    /// row count 1→2) is staged behind 2×BOUND reads. `count_rows` reads that
    /// run before the write observe 1, those after observe 2. The fairness
    /// counter is reset to 0 by the seed write (the last op before staging, so
    /// no stray read bumps it), so exactly `READ_STARVATION_BOUND` reads are
    /// served before the write is forced — and at least one runs first, so the
    /// earlier-staged write really was overtaken (read priority, bounded).
    #[tokio::test]
    async fn write_starvation_is_bounded() {
        let (h, _tmp) = handle().await;
        // Seed one row. This is a WRITE and the LAST op before staging, so the
        // actor's persistent read counter is 0 when the batch below drains
        // (a read here — e.g. a count_rows sanity check — would bump it).
        h.upsert_doc(Doc::placeholder("seed", "/tmp/seed.html"))
            .await
            .unwrap();

        let k = READ_STARVATION_BOUND as usize;
        // Stage the single write FIRST, then 2K reads — all before any drain
        // (current-thread runtime + no awaits ⇒ the actor stays parked).
        let write_rx = h.send_no_wait(|reply| StorageMsg::UpsertDoc {
            doc: Box::new(Doc::placeholder("second", "/tmp/second.html")),
            reply,
        });
        let mut read_rxs = Vec::with_capacity(2 * k);
        for _ in 0..(2 * k) {
            read_rxs.push(h.send_no_wait(|reply| StorageMsg::CountRows { reply }));
        }

        write_rx.await.unwrap().unwrap();
        let mut counts = Vec::with_capacity(2 * k);
        for rx in read_rxs {
            counts.push(rx.await.unwrap().unwrap());
        }
        let before = counts.iter().filter(|&&c| c == 1).count();
        let after = counts.iter().filter(|&&c| c == 2).count();
        assert!(
            (1..=k).contains(&before),
            "read priority + bounded starvation: 1..={k} reads precede the \
             earlier-staged write, got {before}"
        );
        assert_eq!(
            before, k,
            "exactly READ_STARVATION_BOUND reads run before the starved write is forced"
        );
        assert_eq!(after, k, "the remaining reads run after the write lands");
    }

    // OL FX1 — `DedupeDocs` bumps the index generation only when it removed
    // rows (a clean table must not invalidate the gallery cache).
    #[tokio::test]
    async fn dedupe_docs_bumps_generation_only_when_it_removed_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let lance = tmp.path().join("lance");
        {
            let raw = crate::storage::lance::Storage::open(&lance, None)
                .await
                .unwrap();
            let mut a = Doc::placeholder("dup", "/tmp/dup.html");
            a.indexed_at_unix = 1;
            let mut b = Doc::placeholder("dup", "/tmp/dup.html");
            b.indexed_at_unix = 2;
            raw.plant_raw_rows_for_test(&[a, b]).await;
        }
        let h = StorageActor::spawn(lance, tmp.path().join("index.db"), None)
            .await
            .unwrap();
        let g0 = h.index_generation();
        assert_eq!(h.dedupe_docs().await.unwrap(), 1);
        let g1 = h.index_generation();
        assert_eq!(g1, g0 + 1, "removing rows bumps");
        assert_eq!(h.dedupe_docs().await.unwrap(), 0);
        assert_eq!(h.index_generation(), g1, "a clean table must not bump");
    }
}
