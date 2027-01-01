//! Indexer pipeline — wires the watcher → parser → storage actor → events
//! bus. Subscribes to `watch.*` envelopes on the bus; for each, reads the
//! file, parses it, builds a `Doc`, and upserts via the storage actor.
//!
//! Discipline (discussion topic 10): skip + log + continue on parse failure;
//! retry on next event; quarantine after 3 consecutive failures with the
//! same content hash.
//!
//! Run lifecycle (topic 11 §B.3): a "run" wraps a logical batch — for v0.0.1
//! that means each `watch.*` event is its own one-file run, since there's
//! no external `POST .../reindex` API yet (deferred to v0.0.1 phase 15
//! where kb-server adds the route). The lifecycle is still useful: emits
//! `index.start` / `index.file` / `index.complete` per file so the SSE
//! consumer (TUI / SPA) sees granular progress.

use crate::embed::{cap_embed_input, Embedder};
use crate::enrich::LinkNames;
use crate::events::EventBus;
use crate::ids::{ArtifactId, RunId, SourceSlug};
use crate::parser;
use crate::storage::schema::Doc;
use crate::storage::sqlite::FollowUpRow;
use crate::storage::StorageHandle;
use crate::types::{ChangeKind, KbName};
use crate::watcher::is_skipped;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;

/// Shared per-kb embedder handle. Single-threaded fastembed model held
/// behind a sync Mutex (fastembed::TextEmbedding::embed is `&mut self`).
/// `Option` so v0.0.1-style indexing without embeddings still works for
/// tests + early integration runs.
pub type EmbedderHandle = Option<Arc<Mutex<Embedder>>>;

/// Quarantine threshold per discussion topic 10 (skip+log+continue;
/// quarantine after 3 consecutive failures with the same content hash).
pub const QUARANTINE_THRESHOLD: u32 = 3;

/// How often a document's follow-up work is taken up again before the document
/// is given up on. With the first try that makes [`QUARANTINE_THRESHOLD`]
/// failures in a row for the same bytes.
const FOLLOW_UP_RETRIES: u32 = QUARANTINE_THRESHOLD - 1;

/// Cap on chunk rows embedded per document (SQ5 chunk pass, below).
/// 2026-08-21 ci-host incident, defect 2: with the embed-input cap already in
/// place (ab6a05e9), a single oversized doc no longer OOMs the embedder
/// per call — but on a chunked corpus the SAME 5.09M-word doc still gets
/// chunked at the default 220-word stride (`DEFAULT_CHUNK_WORDS` minus
/// `DEFAULT_OVERLAP_WORDS`) into ~23,137 chunks, ~2,893 mini-batches at
/// `INDEX_EMBED_MINI_BATCH=8`, minutes of embedder IPC for one doc — a
/// cost the earlier OOM crash simply masked. 512 chunks ≈ the first
/// ~115K words at that stride, far beyond what ranking needs (chunk
/// max-pooling already saturates search relevance long before then). The
/// FIRST `MAX_CHUNKS_PER_DOC` chunks are kept — chunk-0 (title/headings)
/// included, since chunks are produced in reading order starting at idx
/// 0 — deterministic, honest: the doc is still fully searchable via its
/// doc-level embedding + BM25 over the complete body; this cap only
/// bounds the per-doc chunk-embed cost.
pub const MAX_CHUNKS_PER_DOC: usize = 512;

/// Outcome of a [`walk_emit_modify`] pass — the envelope count plus the
/// canonical set of on-disk paths walked. The reconciler uses the set
/// to diff against `storage.list_docs()` and emit synthetic
/// `watch.delete` envelopes for rows whose files vanished.
pub struct WalkOutcome {
    pub emitted: usize,
    pub seen_paths: HashSet<PathBuf>,
    /// FXLIVEFS — the EMITTED files whose mtime is inside the
    /// [`recent_window_for`] window (mtime or ctime) at walk time. The live watcher's debouncer folds a
    /// create+remove pair that lands inside one window into NOTHING, so a file
    /// this walk indexed (the watcher had not yet flushed its own `Create`)
    /// and that is then deleted inside the window never produces a `Deleted`
    /// event. The reconciler re-stats these once the window has passed
    /// ([`reverify_recent`]) instead of leaving the row to the next pass.
    pub recent_paths: Vec<PathBuf>,
}

/// FXLIVEFS — floor of the "recent" window: a walked file younger than this
/// (by mtime OR ctime, see [`meta_is_recent`]) is "recent": the watcher's
/// debounce window (400 ms default) may still be holding its `Create`, so a
/// remove inside that window is invisible to the watcher. The effective window
/// is [`recent_window_for`] (scales with a longer configured debounce).
pub const RECENT_FILE_SECS: u64 = 3;

/// FXLIVEFS — floor of how long after a walk the reconciler waits before
/// re-stating the walk's recent files. It must exceed the debounce window
/// (400 ms default) so that a file still present at the re-stat has had its
/// `Create` flushed: from then on any removal reaches the watcher as an
/// ordinary `Remove`. The effective delay is [`recent_recheck_delay_for`].
pub const RECENT_RECHECK_DELAY: std::time::Duration = std::time::Duration::from_secs(3);

/// FUINDEX — the recent window for a given watcher debounce: twice the
/// debounce, never below [`RECENT_FILE_SECS`]. (`KB_DEBOUNCE_MS` /
/// `[indexer] debounce_ms` are configurable, so the 3 s floor alone would be
/// shorter than the window of a slow-debounce kb.)
pub fn recent_window_for(debounce: std::time::Duration) -> std::time::Duration {
    std::time::Duration::from_secs(RECENT_FILE_SECS).max(debounce.saturating_mul(2))
}

/// FUINDEX — the recheck delay for a given watcher debounce: twice the
/// debounce, never below [`RECENT_RECHECK_DELAY`].
pub fn recent_recheck_delay_for(debounce: std::time::Duration) -> std::time::Duration {
    RECENT_RECHECK_DELAY.max(debounce.saturating_mul(2))
}

/// FUINDEX — the walk's clock and recent window, bundled so `walk_core` stays
/// under clippy's argument limit.
#[derive(Clone, Copy)]
struct RecentClock {
    now: SystemTime,
    window: std::time::Duration,
}

/// FUINDEX — is the instant `t` inside `window` of `now`? A future instant
/// counts as recent (clock skew / a copied-in mtime is not evidence of age);
/// exactly `window` old is NOT recent.
fn instant_is_recent(now: SystemTime, t: SystemTime, window: std::time::Duration) -> bool {
    match now.duration_since(t) {
        Ok(age) => age < window,
        Err(_) => true,
    }
}

/// FUINDEX — the status-change time of `meta`, where the platform has one.
#[cfg(unix)]
fn ctime_of(meta: &std::fs::Metadata) -> Option<SystemTime> {
    use std::os::unix::fs::MetadataExt;
    let secs = u64::try_from(meta.ctime()).ok()?;
    let nanos = u32::try_from(meta.ctime_nsec()).ok()?;
    Some(UNIX_EPOCH + std::time::Duration::new(secs, nanos))
}

#[cfg(not(unix))]
fn ctime_of(_meta: &std::fs::Metadata) -> Option<SystemTime> {
    None
}

/// FUINDEX — a walked file is "recent" when its mtime OR its ctime is inside
/// `window`. The ctime half catches a file that appears with an OLD mtime
/// (`mv`, `cp -p`, `rsync -t`): its mtime says "old", but the rename/creation
/// bumped the status-change time. An unreadable timestamp is not recent.
fn meta_is_recent(meta: &std::fs::Metadata, now: SystemTime, window: std::time::Duration) -> bool {
    let by_mtime = meta
        .modified()
        .ok()
        .is_some_and(|t| instant_is_recent(now, t, window));
    let by_ctime = ctime_of(meta).is_some_and(|t| instant_is_recent(now, t, window));
    by_mtime || by_ctime
}

/// FXLIVEFS — re-stat `paths` (files a walk indexed while they were fresh) and
/// push a `Deleted` for every one that has vanished since. Pure re-check, no
/// waiting: the caller owns the delay. A `try_exists` error is treated as
/// "still there" (never destroy on an ambiguous stat). Returns the number of
/// deletes pushed. `process_delete` re-checks existence again at the point of
/// action, so a file recreated meanwhile is left alone.
pub async fn reverify_recent(sink: &IngestSink, paths: &[PathBuf]) -> usize {
    let mut pushed = 0usize;
    for path in paths {
        if matches!(path.try_exists(), Ok(false)) {
            sink.send(WatchKind::Deleted, path.clone(), false).await;
            pushed += 1;
        }
    }
    pushed
}

/// FUINDEX — what releases the recent-file re-check. Production always uses
/// [`RecheckTrigger::After`]; tests use [`RecheckTrigger::Notified`] so the
/// re-check fires exactly when the test says (no race against a timer).
#[derive(Clone)]
pub enum RecheckTrigger {
    After(std::time::Duration),
    Notified(Arc<tokio::sync::Notify>),
}

/// FXLIVEFS — schedule [`reverify_recent`] once `trigger` fires, on a detached
/// task (the reconcile pass must not block on it). `None` for an empty list.
///
/// FUINDEX lifecycle: the task is bounded (one trigger, one pass) and is tied
/// to the indexer's lifetime through the ingest channel: when the receiver is
/// dropped (daemon shutdown, kb restart/reload) the task ends without
/// re-checking, so it cannot outlive the kb it belongs to by more than the
/// instant it takes to notice. Returns the number of deletes it pushed.
/// `process_delete` ignores them if the root was replaced or went away since
/// the walk ([`IngestSink::seeing`]).
fn schedule_recent_recheck(
    sink: &IngestSink,
    recent: Vec<PathBuf>,
    trigger: RecheckTrigger,
) -> Option<tokio::task::JoinHandle<usize>> {
    if recent.is_empty() {
        return None;
    }
    let sink = sink.clone();
    Some(tokio::spawn(async move {
        let wait = async {
            match trigger {
                RecheckTrigger::After(d) => tokio::time::sleep(d).await,
                RecheckTrigger::Notified(n) => n.notified().await,
            }
        };
        tokio::select! {
            _ = wait => {}
            _ = sink.tx.closed() => return 0,
        }
        let sink = sink.seeing_again();
        let n = reverify_recent(&sink, &recent).await;
        if n > 0 {
            tracing::info!(
                kb = %sink.kb(),
                deletes = n,
                "reconcile: recently-walked files vanished inside the watcher's debounce window; deleting their rows",
            );
        }
        n
    }))
}

/// A source root and the directory it was last seen to be.
///
/// An unmount leaves the mount point in place, so the path alone does not show
/// that the files went away with their disk. Device and inode do; the device
/// alone misses a bind mount.
#[derive(Debug, Clone)]
pub(crate) struct RootDevice {
    pub(crate) path: PathBuf,
    /// Device and inode, see [`fs_id`].
    pub(crate) id: Option<(u64, u64)>,
    /// When a sink started to send what it saw there ([`IngestSink::seeing`]).
    pub(crate) at: Instant,
}

impl RootDevice {
    pub(crate) fn of(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            id: fs_id(path),
            at: Instant::now(),
        }
    }

    /// Is the path another directory than it was, or gone?
    pub(crate) fn moved(&self) -> bool {
        fs_id(&self.path) != self.id
    }
}

/// Device and inode of `path`. `None` when it cannot be stat'ed, and always
/// off unix.
#[cfg(unix)]
pub(crate) fn fs_id(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
}

#[cfg(not(unix))]
pub(crate) fn fs_id(_path: &Path) -> Option<(u64, u64)> {
    None
}

/// Whether reconcile holds back the deletes of a corpus because its files went
/// missing in a way that does not look like deleting (see [`LostRoot`]).
///
/// It outlives the pass that set it: while a disk or a backup is copied back,
/// a later pass finds fewer files missing and would delete the rest. The
/// marker file carries it over a daemon restart.
#[derive(Default)]
struct DeleteHold {
    held: bool,
    marker: Option<PathBuf>,
}

impl DeleteHold {
    fn set(&mut self, held: bool) {
        if held == self.held {
            return;
        }
        self.held = held;
        let Some(marker) = &self.marker else {
            return;
        };
        let written = if held {
            crate::fsx::write_atomic_private(marker, b"")
        } else {
            std::fs::remove_file(marker).map_err(Into::into)
        };
        if let Err(e) = written {
            tracing::warn!(
                marker = %marker.display(),
                held,
                error = %e,
                "reconcile: could not store whether deletes are held; a daemon restart forgets it",
            );
        }
    }
}

/// Bound on the per-kb ingest channel (G7). The indexer drains one item at a
/// time (each ~170 ms embed), so this is how far a bulk producer (reconcile /
/// reindex walk) may run AHEAD of the indexer before back-pressure blocks it —
/// the property the old shared broadcast bus could not provide (it dropped
/// instead). Sized to the storage-actor channel for symmetry.
pub const INGEST_QUEUE_CAPACITY: usize = 1024;

/// GC-B7 — max `WatchWork` items opportunistically drained (via `try_recv`,
/// never blocking) past the first `rx.recv().await` into one storage
/// `upsert_docs` batch, so a live-watcher burst or a cold bulk import commits
/// ONE Lance fragment + manifest version for the whole group instead of one
/// per file. The 2026-07-11 20k-doc scale test traced the ingest cliff
/// (1.73 -> 0.36 docs/s by ~1,500 docs) directly to the one-fragment-
/// per-doc-upsert pattern. 32 is a modest cap: large enough to collapse most
/// of a reconcile/reindex backlog's per-file commits, small enough that a
/// single flush's `merge_insert` (and its all-or-nothing bisect retry on
/// failure, see `flush_prepared_batch`) never holds up the actor for long.
const INGEST_BATCH_MAX_DOCS: usize = 32;

/// Byte-budget companion to `INGEST_BATCH_MAX_DOCS`: stop growing a batch
/// once its accumulated body+html+raw bytes would exceed ~8 MB, so a
/// handful of oversized artifacts (a multi-MB session transcript) can't
/// blow up one flush's peak memory the way an unconditional 32-doc drain
/// could. 8 MB comfortably covers 32 average corpus artifacts (typically a
/// few KB to a few hundred KB each per the research corpus) while still
/// bounding the pathological case.
pub(crate) const INGEST_BATCH_MAX_BYTES: usize = 8 * 1024 * 1024;

/// Most mtime heals held back for one shared commit. A `git checkout` or a
/// restore touches thousands of files at once and re-emits every one; they
/// are collected until the queue runs dry or this many are waiting.
const MTIME_HEAL_BATCH_MAX: usize = 1024;

/// How long a corpus goes between orphan sweeps. Every delete cascades on its
/// own; the sweep only reclaims rows an older binary or a lost event left
/// behind, and it reads eleven tables to find them.
const ORPHAN_SWEEP_INTERVAL: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// Is the orphan sweep due at `now`? `last` is empty until the first sweep
/// after boot.
fn sweep_due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|t| now.saturating_duration_since(t) >= ORPHAN_SWEEP_INTERVAL)
}

/// One unit of indexer ingest work, delivered over the per-kb back-pressured
/// mpsc channel (G7). Replaces the broadcast `watch.*` envelope the indexer
/// used to filter off the shared observability bus.
#[derive(Debug, Clone)]
pub struct WatchWork {
    pub kind: WatchKind,
    pub path: PathBuf,
    /// Bypass the content-hash early return (operator reindex). Parse,
    /// edges, anchors, and coderefs still re-run. Does not by itself
    /// re-embed: when the content hash, resolved model, and dim match the
    /// stored row, the embed and chunk paths copy the stored vectors
    /// (perf-04). [`Self::re_embed`] is the hatch that forces a real embed.
    pub force: bool,
    /// Force a real embed even when the content hash matches. Set only by
    /// `POST .../reindex` with `re_embed=true` (query or JSON). Default
    /// false — a force reindex reuses stored vectors.
    pub re_embed: bool,
    /// X1 — for a `Deleted` unit only: route `process_delete` through
    /// [`crate::cascade::CascadeMode::KeepUserData`] instead of `Full`. Set
    /// ONLY by the reconciler when a stored row's file is still on disk but its
    /// extension left the resolved map (an X1 map SHRINK): the row must leave
    /// the index (the TRAP fix) but the `.review` comment sidecar + reading
    /// `history` must survive, because the file is still there and re-widening
    /// the map has to bring the comments back. `false` for every genuine
    /// delete (file vanished → the row AND its user data go).
    pub keep_user_data: bool,
    /// For a `Deleted` unit: the source root when the file was found missing.
    /// The unit can wait long in the queue, and an unmount meanwhile makes a
    /// file that was only being replaced look deleted.
    pub(crate) seen_on: Option<Arc<RootDevice>>,
    /// For a `Moved` unit: the renames, of files or whole folders.
    pub(crate) renames: Vec<crate::follow::Rename>,
}

/// The filesystem change a [`WatchWork`] represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchKind {
    Created,
    Modified,
    Deleted,
    /// The renames of one watcher flush, sent ahead of the new paths' own
    /// `Created` units. See [`WatchWork::renames`]; `path` is the first target.
    Moved,
}

impl WatchKind {
    /// The legacy bus event type, kept for the observability mirror so the
    /// TUI watcher heatmap + SPA event log keep seeing `watch.*` frames.
    fn bus_type(self) -> &'static str {
        match self {
            WatchKind::Created => "watch.create",
            WatchKind::Modified => "watch.modify",
            // A rename has always shown as a delete and a create.
            WatchKind::Deleted | WatchKind::Moved => "watch.delete",
        }
    }
}

/// The authoritative ingest path for one kb (G7). Every producer (live
/// watcher, reconciler walk + delete pass, operator reindex, route nudges)
/// pushes through a sink:
///
/// - **Authoritative:** the work goes onto the bounded mpsc the indexer
///   drains. `send`/`blocking_send` BLOCK when the channel is full — real
///   back-pressure, so a burst larger than the queue can't silently drop
///   `watch.*` the way the old broadcast bus did (deep-review HIGH).
/// - **Observability mirror:** the same event is emitted to the `EventBus`
///   as a `watch.*` frame. The indexer reads ONLY the mpsc and never the bus,
///   so the mirror is never re-consumed (no double-processing) — it exists
///   purely for the TUI heatmap / SPA event log / webhook subscribers.
#[derive(Clone)]
pub struct IngestSink {
    tx: mpsc::Sender<WatchWork>,
    bus: Arc<EventBus>,
    kb: KbName,
    /// X1 — the resolved indexable-extension map for this kb. THE carrier for
    /// every ingest-gate seam that already holds a `&IngestSink`: the walk
    /// (`walk_send_work`→`walk_core`), the reconciler delete pass, and the
    /// watcher (`initial_walk` / `emit_for_paths`). Defaults to
    /// [`crate::extmap::ExtensionMap::default`] (pre-X1 set) so the ~dozen
    /// existing `IngestSink::new` call sites need no change; production
    /// (`bring_up_kb`) installs the resolved map via [`Self::with_extensions`].
    extensions: crate::extmap::ExtensionMap,
    /// X2 — the kb's shared runtime enforcement gate (excluded rel paths +
    /// the D6 paused flag). Rides the sink for the same reason `extensions`
    /// does: every producer-side seam (walk, watcher, reconcile delete pass)
    /// already holds a sink. Cloning the sink shares the SAME gate (an `Arc`
    /// inside), so a runtime exclusion/pause is visible to every seam at
    /// once. Defaults to an empty gate; production installs the loaded one
    /// via [`Self::with_gate`].
    gate: crate::exclusions::IngestGate,
    /// FUINDEX — the watcher debounce window this kb runs with; the
    /// reconciler derives its recent-file window and re-check delay from it
    /// ([`recent_window_for`], [`recent_recheck_delay_for`]). Defaults to
    /// [`crate::watcher::DEFAULT_DEBOUNCE_MS`]; production installs the
    /// resolved value via [`Self::with_debounce`].
    debounce: std::time::Duration,
    /// When this corpus's last successful orphan sweep ran. Shared by every clone;
    /// a new sink (boot, config restart) starts empty, so it sweeps once.
    last_sweep: Arc<Mutex<Option<Instant>>>,
    /// See [`WatchWork::seen_on`]; stamped on everything this sink sends.
    seen_on: Option<Arc<RootDevice>>,
    /// Shared by all clones, and locked for a whole reconcile pass so that two
    /// passes never decide on each other's half-done state.
    hold: Arc<tokio::sync::Mutex<DeleteHold>>,
}

impl IngestSink {
    pub fn new(tx: mpsc::Sender<WatchWork>, bus: Arc<EventBus>, kb: KbName) -> Self {
        Self {
            tx,
            bus,
            kb,
            extensions: crate::extmap::ExtensionMap::default(),
            gate: crate::exclusions::IngestGate::default(),
            debounce: std::time::Duration::from_millis(crate::watcher::DEFAULT_DEBOUNCE_MS),
            last_sweep: Arc::new(Mutex::new(None)),
            seen_on: None,
            hold: Arc::default(),
        }
    }

    /// Mark what this sink sends as seen from now on, while `root` was the
    /// source root.
    pub(crate) fn seeing(mut self, mut root: RootDevice) -> Self {
        root.at = Instant::now();
        self.seen_on = Some(Arc::new(root));
        self
    }

    /// The same sink and root for what is seen missing only now. With the old
    /// time stamp the indexer would trust a search for moved files that ran
    /// before the file went.
    fn seeing_again(&self) -> Self {
        match self.seen_on.as_deref() {
            Some(root) => self.clone().seeing(root.clone()),
            None => self.clone(),
        }
    }

    /// Keep the state of held deletes in `marker` across restarts. A marker
    /// that cannot be checked counts as held.
    pub fn with_delete_hold(mut self, marker: PathBuf) -> Self {
        self.hold = Arc::new(tokio::sync::Mutex::new(DeleteHold {
            held: marker.try_exists().unwrap_or(true),
            marker: Some(marker),
        }));
        self
    }

    /// FUINDEX — install the watcher debounce this kb runs with.
    pub fn with_debounce(mut self, debounce: std::time::Duration) -> Self {
        self.debounce = debounce;
        self
    }

    /// FUINDEX — the watcher debounce window (see [`Self::with_debounce`]).
    pub fn debounce(&self) -> std::time::Duration {
        self.debounce
    }

    /// X1 — install the resolved per-kb extension map. Builder-style so the
    /// default-map `new` call sites stay untouched.
    pub fn with_extensions(mut self, extensions: crate::extmap::ExtensionMap) -> Self {
        self.extensions = extensions;
        self
    }

    /// X2 — install the kb's shared ingest gate (exclusions + paused).
    pub fn with_gate(mut self, gate: crate::exclusions::IngestGate) -> Self {
        self.gate = gate;
        self
    }

    /// The observability EventBus this sink mirrors to (for non-ingest events
    /// a producer also emits, e.g. `watcher.lagged`).
    pub fn bus(&self) -> &Arc<EventBus> {
        &self.bus
    }

    /// The kb this sink ingests for (logging).
    pub fn kb(&self) -> &KbName {
        &self.kb
    }

    /// X1 — the resolved extension map. Read by the walk gate + the
    /// reconciler delete pass + the watcher gates, all of which hold a sink.
    pub fn extensions(&self) -> &crate::extmap::ExtensionMap {
        &self.extensions
    }

    /// X2 — the shared ingest gate. Read by the same seams as `extensions`;
    /// written by the exclusion ops + the pause/resume route.
    pub fn gate(&self) -> &crate::exclusions::IngestGate {
        &self.gate
    }

    fn mirror(&self, kind: WatchKind, path: &Path, force: bool, re_embed: bool) {
        let mut payload = json!({
            "kb": self.kb.as_str(),
            "path": path.to_string_lossy(),
        });
        if force {
            payload["force"] = serde_json::Value::Bool(true);
        }
        if re_embed {
            payload["re_embed"] = serde_json::Value::Bool(true);
        }
        self.bus.emit(kind.bus_type(), payload);
    }

    /// Async push (route handlers, the reconciler's delete pass). Mirrors to
    /// the bus, then awaits channel space (back-pressure). A closed channel
    /// (indexer gone) is ignored — the daemon is tearing down.
    pub async fn send(&self, kind: WatchKind, path: PathBuf, force: bool) {
        self.mirror(kind, &path, force, false);
        let _ = self
            .tx
            .send(WatchWork {
                kind,
                path,
                force,
                re_embed: false,
                keep_user_data: false,
                seen_on: self.seen_on.clone(),
                renames: Vec::new(),
            })
            .await;
    }

    /// X1 — async push of an EXCLUSION-shaped delete: a still-present file
    /// whose extension left the resolved map (a map shrink). Same observability
    /// mirror as a normal `Deleted`, but flags `keep_user_data` so the cascade
    /// drops the index row while KEEPING the `.review` sidecar + reading
    /// history (the file is still on disk; re-widening the map restores it).
    /// The reconciler's delete pass is the only caller.
    pub async fn send_unmapped_delete(&self, path: PathBuf) {
        self.mirror(WatchKind::Deleted, &path, false, false);
        let _ = self
            .tx
            .send(WatchWork {
                kind: WatchKind::Deleted,
                path,
                force: false,
                re_embed: false,
                keep_user_data: true,
                seen_on: self.seen_on.clone(),
                renames: Vec::new(),
            })
            .await;
    }

    /// Sync push for blocking contexts — the watcher's std::thread drain and
    /// the `spawn_blocking` reconcile/reindex walk. `blocking_send` provides
    /// the same back-pressure from a non-async thread. MUST NOT be called on a
    /// tokio runtime worker (it would panic); both call sites are blocking
    /// threads.
    pub fn blocking_send(&self, kind: WatchKind, path: PathBuf, force: bool) {
        self.blocking_send_with(kind, path, force, false);
    }

    /// Sync push of the renames of one watcher flush. The bus sees a
    /// `watch.delete` for the old path of each file, as for any other rename.
    pub(crate) fn blocking_send_renames(&self, renames: Vec<crate::follow::Rename>) {
        let Some(first) = renames.first() else {
            return;
        };
        let path = first.to.clone();
        for rename in &renames {
            if !rename.to.is_dir() {
                self.mirror(WatchKind::Moved, &rename.from, false, false);
            }
        }
        let _ = self.tx.blocking_send(WatchWork {
            kind: WatchKind::Moved,
            path,
            force: false,
            re_embed: false,
            keep_user_data: false,
            seen_on: self.seen_on.clone(),
            renames,
        });
    }

    /// `blocking_send` plus the perf-04 re-embed hatch. `re_embed` is only
    /// meaningful with `force` (the operator reindex walk); other producers
    /// pass false.
    fn blocking_send_with(&self, kind: WatchKind, path: PathBuf, force: bool, re_embed: bool) {
        self.mirror(kind, &path, force, re_embed);
        let _ = self.tx.blocking_send(WatchWork {
            kind,
            path,
            force,
            re_embed,
            keep_user_data: false,
            seen_on: self.seen_on.clone(),
            renames: Vec::new(),
        });
    }
}

/// Bridge a broadcast `watch.*` stream into a [`WatchWork`] mpsc — used ONLY
/// by the back-compat [`run`] wrapper so the pre-G7 test/integration drivers
/// that `bus.emit("watch.create", …)` keep working. Production never uses this
/// (producers push to the sink directly); the indexer's `run_with_ingest`
/// reads the mpsc regardless of source.
async fn bridge_watch_to_ingest(
    mut rx: tokio::sync::broadcast::Receiver<crate::types::Envelope>,
    tx: mpsc::Sender<WatchWork>,
    kb_name: KbName,
) {
    use tokio::sync::broadcast::error::RecvError;
    loop {
        match rx.recv().await {
            Ok(env) => {
                if env.payload["kb"].as_str() != Some(kb_name.as_str()) {
                    continue;
                }
                let Some(path) = env.payload["path"].as_str() else {
                    continue;
                };
                let kind = match env.type_.as_str() {
                    "watch.create" => WatchKind::Created,
                    "watch.modify" => WatchKind::Modified,
                    "watch.delete" => WatchKind::Deleted,
                    _ => continue,
                };
                let force = env
                    .payload
                    .get("force")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let re_embed = env
                    .payload
                    .get("re_embed")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if tx
                    .send(WatchWork {
                        kind,
                        path: PathBuf::from(path),
                        force,
                        re_embed,
                        // The broadcast bridge is test-only and never carries
                        // an exclusion-shaped delete (only the reconciler
                        // produces those, via the sink directly).
                        keep_user_data: false,
                        seen_on: None,
                        renames: Vec::new(),
                    })
                    .await
                    .is_err()
                {
                    break; // indexer gone
                }
            }
            Err(RecvError::Closed) => break,
            // Best-effort bridge: tests don't overflow; a real overflow on the
            // bus is the reconciler's job to recover, not this shim's.
            Err(RecvError::Lagged(_)) => continue,
        }
    }
}

/// True for a Markdown source (`.md` / `.markdown`). Markdown artifacts are
/// rendered to HTML at serve time (see [`crate::markdown`]); the indexer
/// renders them once here to extract fields + link edges.
pub fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("md") || s.eq_ignore_ascii_case("markdown"))
}

/// True for the BUILT-IN default artifact set: HTML or Markdown
/// (`html`/`htm`/`md`/`markdown`). X1 note: the LIVE ingest gate is now the
/// per-kb [`crate::extmap::ExtensionMap`] (carried on the [`IngestSink`]), not
/// this free fn — a kb can map extra extensions (e.g. `.txt` → Markdown) or
/// narrow the set. This predicate is retained as the canonical default set
/// (it is exactly [`crate::extmap::ExtensionMap::default`]) for tests and any
/// caller that wants the default without a resolved map.
pub fn is_indexable(path: &Path) -> bool {
    crate::extmap::ExtensionMap::default().is_indexable(path)
}

/// Walk `source_root` and emit a `watch.modify` envelope for every
/// indexable (`.html`/`.htm`/`.md`) file found, skipping anything matched by
/// `skip_patterns` (same grammar as the watcher's live filter; see
/// [`crate::watcher::path_matches_skip_pattern`]).
///
/// Returns the count of envelopes plus the set of seen paths.
///
/// Synchronous + uses `walkdir`. Callers running inside a tokio
/// runtime should wrap the call in `tokio::task::spawn_blocking` to
/// keep the executor responsive on large corpora.
///
/// Used by:
/// - `routes/reindex.rs` — operator-triggered full rescan. Passes
///   `force = true` so the indexer bypasses the byte-identical early
///   return (parse, edges, anchors, and coderefs re-run). Embeddings are
///   reused unless the route sets `re_embed` ([`walk_send_reindex`]).
/// - [`reconcile`] — periodic safety net that catches files notify
///   missed (inotify queue overflow, NFS mounts, dropped broadcast lag,
///   dead drain thread). Passes `force = false` so byte-identical
///   files short-circuit cheaply and the pass is near-free when
///   nothing changed.
///
/// `skip_patterns` MUST be threaded from the kb's configured
/// `[kb.foo] skip_patterns` (kb_section.skip_patterns). Pre-v0.7.x the
/// reconciler omitted this, silently re-indexing user-excluded files
/// every interval.
pub fn walk_emit_modify(
    bus: &EventBus,
    kb_name: &KbName,
    source_root: &Path,
    skip_patterns: &[String],
    force: bool,
    known_mtimes: Option<&HashMap<PathBuf, i64>>,
) -> WalkOutcome {
    // X1 — the legacy bus-emit walk is test-only (production uses
    // `walk_send_work` via reconcile / reindex, which carries the resolved
    // map on the sink). It has no sink to read a per-kb map from, so it
    // always uses the built-in default set — enough for the default-behaviour
    // tests that exercise it. Same story for the X2 gate: no sink, so an
    // empty default gate (no exclusions, unpaused).
    let extensions = crate::extmap::ExtensionMap::default();
    let gate = crate::exclusions::IngestGate::default();
    walk_core(
        source_root,
        skip_patterns,
        force,
        known_mtimes,
        &extensions,
        &gate,
        RecentClock {
            now: SystemTime::now(),
            window: recent_window_for(std::time::Duration::from_millis(
                crate::watcher::DEFAULT_DEBOUNCE_MS,
            )),
        },
        |p| {
            let mut payload = json!({
                "kb": kb_name.as_str(),
                "path": p.to_string_lossy(),
            });
            if force {
                payload["force"] = serde_json::Value::Bool(true);
            }
            bus.emit("watch.modify", payload);
        },
    )
}

/// G7 back-pressured twin of [`walk_emit_modify`]: pushes each changed file
/// onto the per-kb ingest channel via the sink (which mirrors to the bus too)
/// instead of fire-and-forget bus emits. Runs in `spawn_blocking`, so the
/// sink's `blocking_send` blocks the walk when the indexer falls behind —
/// the bulk-walk back-pressure that stops a >queue burst from dropping work.
/// The reconciler uses this with `force = false`; operator `reindex` uses
/// [`walk_send_reindex`] so the re-embed hatch can ride the same walk.
/// The same G5 mtime dedup applies, so a no-op reconcile still pushes ~nothing.
pub fn walk_send_work(
    sink: &IngestSink,
    source_root: &Path,
    skip_patterns: &[String],
    force: bool,
    known_mtimes: Option<&HashMap<PathBuf, i64>>,
) -> WalkOutcome {
    walk_send_work_at(
        sink,
        source_root,
        skip_patterns,
        force,
        known_mtimes,
        SystemTime::now(),
    )
}

/// [`walk_send_work`] with the walk's "now" injectable (FUINDEX: lets a test
/// place a file's age without sleeping or faking a ctime).
pub(crate) fn walk_send_work_at(
    sink: &IngestSink,
    source_root: &Path,
    skip_patterns: &[String],
    force: bool,
    known_mtimes: Option<&HashMap<PathBuf, i64>>,
    now: SystemTime,
) -> WalkOutcome {
    // X1/X2 — the sink carries the kb's resolved extension map AND the shared
    // ingest gate; the walk reads both from there (no extra param on the
    // ~half-dozen call sites). `re_embed` stays false: this signature is
    // shared with the reconciler and the watcher rescan, which must not
    // grow a parameter (those callers live outside this file).
    walk_core(
        source_root,
        skip_patterns,
        force,
        known_mtimes,
        sink.extensions(),
        sink.gate(),
        RecentClock {
            now,
            window: recent_window_for(sink.debounce()),
        },
        |p| {
            sink.blocking_send(WatchKind::Modified, p.to_path_buf(), force);
        },
    )
}

/// Operator reindex walk. Always `force` (parse / edges / anchors / coderefs
/// re-run). `re_embed` forces a real embed even when the content hash
/// matches; the default (`false`) reuses stored vectors (perf-04).
pub fn walk_send_reindex(
    sink: &IngestSink,
    source_root: &Path,
    skip_patterns: &[String],
    re_embed: bool,
) -> WalkOutcome {
    walk_core(
        source_root,
        skip_patterns,
        true,
        None,
        sink.extensions(),
        sink.gate(),
        RecentClock {
            now: SystemTime::now(),
            window: recent_window_for(sink.debounce()),
        },
        |p| {
            sink.blocking_send_with(WatchKind::Modified, p.to_path_buf(), true, re_embed);
        },
    )
}

/// Every file under `root` that belongs in the index, without sending any.
pub(crate) fn walk_paths(
    root: &Path,
    extensions: &crate::extmap::ExtensionMap,
    gate: &crate::exclusions::IngestGate,
) -> HashSet<PathBuf> {
    walk_core(
        root,
        &gate.skip_patterns(),
        false,
        None,
        extensions,
        gate,
        RecentClock {
            now: SystemTime::now(),
            window: std::time::Duration::ZERO,
        },
        |_| {},
    )
    .seen_paths
}

/// Shared walk body for [`walk_emit_modify`] / [`walk_send_work`]. Walks
/// `source_root`, applies `is_indexable` + `skip_patterns` + the G5
/// producer-side mtime dedup, records EVERY surviving file in `seen_paths`
/// (existence — what the reconciler's delete pass diffs against), and invokes
/// `emit(path)` once per file that should be (re)indexed. `emitted` counts the
/// `emit` calls; `seen_paths` counts all files on disk.
// FUINDEX — 8 parameters: the walk gate (extensions + exclusions) and the
// recent clock are each one cohesive input; a wrapper struct would only move
// the count.
#[allow(clippy::too_many_arguments)]
fn walk_core(
    source_root: &Path,
    skip_patterns: &[String],
    force: bool,
    known_mtimes: Option<&HashMap<PathBuf, i64>>,
    // X1 — the resolved extension map is THE ingest gate. A file whose final
    // extension isn't mapped is skipped here (and so is absent from
    // `seen_paths`, which is what makes a map-SHRINK route a de-mapped-but-
    // existing file to the reconciler's delete pass — see `reconcile`).
    extensions: &crate::extmap::ExtensionMap,
    // X2 — the shared runtime gate (excluded rel paths + D6 paused). Excluded
    // files are treated exactly like de-mapped ones (skipped BEFORE
    // `seen_paths`, so the reconciler's delete pass produces the explicit
    // KeepUserData delete decision); paused suppresses EMISSION only, after
    // `seen_paths` (existence must keep being tracked or the delete pass
    // would misread paused as vanished).
    gate: &crate::exclusions::IngestGate,
    // FXLIVEFS/FUINDEX — the walk's clock and the recent window (see
    // [`recent_window_for`]); injected so freshness is testable without sleeps.
    recent: RecentClock,
    mut emit: impl FnMut(&Path),
) -> WalkOutcome {
    let paused = gate.paused();
    let mut emitted = 0usize;
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();
    let mut recent_paths: Vec<PathBuf> = Vec::new();
    for entry in walkdir::WalkDir::new(source_root)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let p = entry.path();
        if !extensions.is_indexable(p) {
            continue;
        }
        // Skip-patterns parity with the live watcher (`watcher::is_skipped`),
        // so a user who configured `skip_patterns = ["templates/**"]`
        // doesn't see those files resurrected by the reconciler.
        if is_skipped(p, source_root, skip_patterns) {
            continue;
        }
        // X2 — excluded files are invisible to the walk: not emitted AND
        // absent from `seen_paths`, so the reconciler's delete pass re-stats
        // any stored row for them and routes it through the explicit
        // KeepUserData delete (THE TRAP fix — absence alone deletes nothing).
        if gate.is_excluded(p, source_root) {
            continue;
        }
        let p_buf = p.to_path_buf();
        // Existence is tracked for the delete pass REGARDLESS of whether we
        // re-emit below — a byte-identical, unchanged file still EXISTS, so
        // omitting it from `seen_paths` would make the reconciler emit a
        // bogus `watch.delete` for it.
        seen_paths.insert(p_buf.clone());

        // X2/D6 — a paused source emits nothing for ingest (reconcile,
        // operator reindex, overflow rescan alike; resume + the next
        // reconcile tick catch the source back up). Existence tracking above
        // is deliberately unaffected.
        if paused {
            continue;
        }

        // G5 — producer-side dedup. On the safety-net pass (`!force`), skip
        // emitting for a file whose on-disk mtime equals the mtime stored at
        // last index. The indexer's content-hash PRE-gate (G4) already drops
        // such no-ops silently, but it still had to receive one item per file
        // per reconcile. Skipping here makes a truly-unchanged reconcile pass
        // push ~nothing. Cheap: stat-only (no read), reusing walkdir's cached
        // metadata. A touched-but-unchanged file (mtime bumped, bytes
        // identical) still emits and is caught downstream by the content-hash
        // gate, so correctness is unchanged; a map MISS (unknown path, or
        // path-representation mismatch with stored rows) degrades safely to
        // "emit anyway". `force` (operator reindex) always emits.
        if !force {
            if let Some(known) = known_mtimes {
                if let Some(&stored) = known.get(&p_buf) {
                    let disk_mtime = entry
                        .metadata()
                        .ok()
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs() as i64);
                    if disk_mtime == Some(stored) {
                        continue; // unchanged since last index — don't re-emit
                    }
                }
            }
        }

        // FXLIVEFS — remember fresh files (see `WalkOutcome::recent_paths`).
        // Fresh = mtime OR ctime inside the window ([`meta_is_recent`]); a
        // future timestamp counts as fresh; unreadable metadata does not.
        let fresh = entry
            .metadata()
            .ok()
            .is_some_and(|m| meta_is_recent(&m, recent.now, recent.window));
        if fresh {
            recent_paths.push(p_buf);
        }
        emit(p);
        emitted += 1;
    }
    WalkOutcome {
        emitted,
        seen_paths,
        recent_paths,
    }
}

/// R1 — summary of a single reconcile pass. Recorded by the
/// reconcile-loop in kb-server so `GET /api/kb/{kb}/stats` can surface
/// staleness ("last reconcile completed at T; emitted N watch.modify
/// for files on disk; detected D missing rows"). All four fields are
/// observed locally to `reconcile()` — they do NOT count downstream
/// indexer outcomes (parse failures, hash-dedup skips). For those, the
/// caller pairs the summary with `KbStats::open_errors` /
/// `KbStats::doc_count`.
#[derive(Debug, Clone, Copy)]
pub struct ReconcileSummary {
    /// Set when the pass deleted no vanished file because the source root
    /// itself looks lost. The caller warns when this changes, so a root that
    /// stays lost does not log on every pass.
    pub held_by: Option<LostRoot>,
    /// Rows kept for that reason although their file was not found.
    pub rows_held: u64,
    /// Wall-clock unix seconds when the pass completed.
    pub completed_at: i64,
    /// Indexable files seen on disk this pass. NOTE: since G5 this is the
    /// count of files SEEN (existence — what the delete pass checks against),
    /// NOT the count that re-emitted a `watch.modify`; the producer-side
    /// dedup skips emitting for unchanged-mtime files, so emits ≤ files_walked.
    pub files_walked: u64,
    /// Synthetic `watch.delete` events emitted for storage rows whose
    /// underlying file no longer exists.
    pub deletes_emitted: u64,
    /// Wall-clock duration of the pass in milliseconds.
    pub duration_ms: u64,
}

/// Why a reconcile pass took missing files for lost, not for deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LostRoot {
    /// The root does not exist or cannot be listed.
    Missing,
    /// The root is there but holds no indexable file. An unmounted disk leaves
    /// its mount point exactly like this.
    Empty,
    /// More files are missing than one pass deletes on its own
    /// ([`needs_confirmation`]), or some still are after a pass was held.
    Partial,
}

impl LostRoot {
    /// The value on the wire (`KbStats::last_reconcile_held_by`).
    pub fn as_str(self) -> &'static str {
        match self {
            LostRoot::Missing => "root_missing",
            LostRoot::Empty => "root_empty",
            LostRoot::Partial => "files_missing",
        }
    }
}

/// Are so many files `missing` that the operator has to confirm the deletes? A
/// renamed root that one new file recreated looks like this, and so does a disk
/// that is only partly copied back.
///
/// Compared with the files `on_disk`, not with the rows: the files of a renamed
/// folder are on disk at once but get their rows one by one, and the answer must
/// not depend on how far that is. A small corpus has too few files for that
/// comparison, so it is protected only while no document has its file left.
fn needs_confirmation(missing: usize, on_disk: usize, any_document_left: bool) -> bool {
    (missing > 10 && missing > on_disk) || (missing >= 3 && !any_document_left)
}

/// Can `root` be opened and listed as a directory?
async fn root_is_readable(root: &Path) -> bool {
    match tokio::fs::read_dir(root).await {
        Ok(mut dir) => dir.next_entry().await.is_ok(),
        Err(_) => false,
    }
}

/// Judge `root` after a walk that found the files in `walked`. `None` means
/// that one of them, a de-mapped file (`unmapped`) or an excluded one (paths
/// relative to the root) is still there.
async fn lost_root(
    root: &Path,
    walked: &HashSet<PathBuf>,
    unmapped: &[PathBuf],
    excluded: &[String],
) -> Option<LostRoot> {
    if !root_is_readable(root).await {
        return Some(LostRoot::Missing);
    }
    let there = |p: &Path| matches!(p.try_exists(), Ok(true));
    let any_left = walked.iter().any(|p| there(p))
        || unmapped.iter().any(|p| there(p))
        || excluded.iter().any(|rel| there(&root.join(rel)));
    (!any_left).then_some(LostRoot::Empty)
}

/// OL FX1 — remove duplicate document rows (one artifact id stored twice by
/// an older binary), keeping the newest per id. A [`reconcile`] pass, the one
/// of `POST …/reindex` included, runs it when its own listing shows a
/// duplicate; a clean table costs one narrow `id` scan. Best-effort: a failure
/// is logged and leaves the table as it was. Returns the number of rows removed.
pub async fn heal_duplicate_rows(storage: &StorageHandle, kb: &str, from: &str) -> u64 {
    match storage.dedupe_docs().await {
        Ok(0) => 0,
        Ok(n) => {
            tracing::warn!(
                kb = %kb,
                removed = n,
                "{from}: removed duplicate document rows (kept the newest per id)",
            );
            n
        }
        Err(e) => {
            tracing::warn!(kb = %kb, error = %e, "{from}: dedupe_docs failed");
            0
        }
    }
}

/// The rows the reconcile pass works on: `(id, path, mtime)`, one per document.
/// Duplicate rows are spotted in the listing itself, so a clean corpus is
/// scanned once per pass; only a corpus that has some is repaired and listed
/// again.
async fn list_healed_rows(
    storage: &StorageHandle,
    kb: &str,
) -> crate::Result<Vec<(String, String, Option<i64>)>> {
    let rows = storage.list_reconcile_rows().await?;
    let has_duplicate = {
        let mut seen: HashSet<&str> = HashSet::with_capacity(rows.len());
        !rows.iter().all(|(id, _, _)| seen.insert(id.as_str()))
    };
    if has_duplicate && heal_duplicate_rows(storage, kb, "reconcile").await > 0 {
        return storage.list_reconcile_rows().await;
    }
    Ok(rows)
}

/// OL ERR1 — dismiss every open error row whose path lives under one of
/// `roots` and no longer exists on disk (a rename/delete that outlived its
/// error row: nothing ever re-ingests a missing path, so the row would stay
/// open forever). A path that cannot be stat'ed (`Err`) is kept. Logs one line
/// per call when it resolves anything. Best-effort. Returns rows dismissed.
pub async fn resolve_vanished_errors(
    storage: &StorageHandle,
    kb_name: &KbName,
    roots: &[&Path],
) -> usize {
    // An unmounted / missing source root makes `try_exists` answer `false`
    // for every path under it; healing then would dismiss rows for files that
    // merely sit behind a dead mount. Only roots that exist count.
    let live: Vec<&Path> = roots
        .iter()
        .copied()
        .filter(|r| matches!(r.try_exists(), Ok(true)))
        .collect();
    if live.is_empty() {
        return 0;
    }
    let roots = &live[..];
    let rows = match storage.list_open_errors().await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(kb = %kb_name, error = %e, "reconcile: list_open_errors failed; vanished-path error heal skipped");
            return 0;
        }
    };
    let mut resolved = 0usize;
    for row in rows {
        if !roots.iter().any(|r| row.path.starts_with(r)) {
            continue;
        }
        if !matches!(row.path.try_exists(), Ok(false)) {
            continue;
        }
        let Ok(typed) = error_id_from_stored(&row.id) else {
            continue;
        };
        match storage.dismiss_error(typed).await {
            Ok(()) => resolved += 1,
            Err(e) => {
                tracing::warn!(kb = %kb_name, id = %row.id, error = %e, "dismiss vanished-path error failed (non-fatal)")
            }
        }
    }
    if resolved > 0 {
        tracing::info!(
            kb = %kb_name,
            resolved,
            "reconcile: resolved open ingest errors for paths that no longer exist",
        );
    }
    resolved
}

/// Full reconcile pass: walks the filesystem (emitting `watch.modify`
/// for every non-skipped HTML file), then queries storage for known
/// rows under `source_root` and emits a synthetic `watch.delete` for
/// each row whose file no longer exists on disk.
///
/// This is the W1 safety net: the live watcher misses delete events
/// (inotify queue overflow being the canonical case W1 was meant to
/// fix), and `walk_emit_modify` alone only re-asserts existence — it
/// leaves phantom rows in lance for any delete the watcher missed.
/// Per CLAUDE.md's W1 invariant the reconciler is the "self-healing"
/// layer; without delete propagation it isn't.
///
/// A pass that finds the source root missing or empty, or most of its files
/// missing, deletes nothing and sweeps nothing (see [`LostRoot`]): a delete
/// takes comments, history, pins and memory links along, and an unmounted disk
/// looks the same. Later passes hold too, until no file is missing or
/// [`reconcile_accepting_deletes`] runs.
///
/// The walk runs in `spawn_blocking` for the same reason as
/// `walk_emit_modify`; the storage query is awaited on the caller's
/// runtime.
///
/// R1: returns a `ReconcileSummary` instead of a bare tuple so callers
/// (the kb-server reconcile loop) can surface staleness on `kb status`.
pub async fn reconcile(
    sink: IngestSink,
    storage: StorageHandle,
    source_root: PathBuf,
    skip_patterns: Vec<String>,
) -> ReconcileSummary {
    let recheck = RecheckTrigger::After(recent_recheck_delay_for(sink.debounce()));
    reconcile_pass(sink, storage, source_root, skip_patterns, recheck, false).await
}

/// [`reconcile`] after the operator confirmed that the missing files were
/// deleted: this one pass deletes them, however many. A root that is missing
/// altogether still holds.
pub async fn reconcile_accepting_deletes(
    sink: IngestSink,
    storage: StorageHandle,
    source_root: PathBuf,
    skip_patterns: Vec<String>,
) -> ReconcileSummary {
    let recheck = RecheckTrigger::After(recent_recheck_delay_for(sink.debounce()));
    reconcile_pass(sink, storage, source_root, skip_patterns, recheck, true).await
}

/// [`reconcile`] with the FXLIVEFS recent-file re-check trigger injectable
/// (production always passes `After(recent_recheck_delay_for(debounce))`;
/// tests pass a `Notified` trigger and fire it deterministically).
pub async fn reconcile_with_recheck(
    sink: IngestSink,
    storage: StorageHandle,
    source_root: PathBuf,
    skip_patterns: Vec<String>,
    recheck: RecheckTrigger,
) -> ReconcileSummary {
    reconcile_pass(sink, storage, source_root, skip_patterns, recheck, false).await
}

async fn reconcile_pass(
    sink: IngestSink,
    storage: StorageHandle,
    source_root: PathBuf,
    skip_patterns: Vec<String>,
    recheck: RecheckTrigger,
    accept_deletes: bool,
) -> ReconcileSummary {
    let hold = Arc::clone(&sink.hold);
    let mut hold = hold.lock().await;
    let started = std::time::Instant::now();
    let kb_name = sink.kb().clone();

    // Canonicalise the source root once so the storage paths
    // (stored canonical) and the walked paths (also canonical via
    // walkdir's resolution) compare like-for-like. M5: async — runs
    // once per reconcile pass, but on NFS even one sync canonicalize
    // can block the runtime for seconds.
    let canonical_root = tokio::fs::canonicalize(&source_root)
        .await
        .unwrap_or_else(|_| source_root.clone());
    // Taken before the walk: every delete of this pass and of its re-check is
    // tied to the root the walk saw.
    let sink = sink.seeing(RootDevice::of(&canonical_root));

    // Fetch known rows UP FRONT, duplicates healed: their mtimes drive the G5
    // dedup in the walk, and the SAME list drives the delete pass below. On
    // a storage error we can neither dedup nor delete — fall back to a full
    // emit (no mtime map, so the safety net still re-asserts existence) and
    // skip the delete pass.
    //
    // Perf: reconcile only consumes each row's path (delete pass) and
    // mtime (dedup map), so it pulls the narrow `(path, mtime_unix)`
    // projection rather than the full `list_docs` slim scan (title/tags/
    // body-excerpt/atlas + an in-memory sort it never uses). This trims
    // the per-tick occupancy of the single-writer storage actor, which the
    // periodic reconcile loop otherwise contends against live search reads.
    let docs = match list_healed_rows(&storage, kb_name.as_str()).await {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!(
                kb = %kb_name,
                error = %e,
                "reconcile: list_reconcile_rows failed; full-emit fallback, skipping delete pass",
            );
            let sink_w = sink.clone();
            let root_w = canonical_root.clone();
            let skips_w = skip_patterns.clone();
            let walk = tokio::task::spawn_blocking(move || {
                walk_send_work(&sink_w, &root_w, &skips_w, false, None)
            })
            .await
            .unwrap_or(WalkOutcome {
                emitted: 0,
                seen_paths: HashSet::new(),
                recent_paths: Vec::new(),
            });
            let _ = schedule_recent_recheck(&sink, walk.recent_paths.clone(), recheck.clone());
            return ReconcileSummary {
                held_by: hold.held.then_some(LostRoot::Partial),
                rows_held: 0,
                completed_at: now_unix(),
                files_walked: walk.seen_paths.len() as u64,
                deletes_emitted: 0,
                duration_ms: started.elapsed().as_millis() as u64,
            };
        }
    };

    // Build path -> stored-mtime for rows under THIS source root (same
    // scoping as the delete pass). Keyed identically to the delete-pass
    // lookup (`PathBuf::from(&doc.path)`), so any path-representation
    // mismatch degrades to a map MISS → "emit anyway", never a wrong skip.
    let mut known_mtimes: HashMap<PathBuf, i64> = HashMap::new();
    for (_id, doc_path, mtime) in &docs {
        if let Some(mt) = mtime {
            let path = PathBuf::from(doc_path);
            if path.starts_with(&canonical_root) {
                known_mtimes.insert(path, *mt);
            }
        }
    }

    let sink_for_walk = sink.clone();
    // Walk the CANONICAL root so emitted/seen paths match the canonical
    // `Doc.path` we store (and the canonical_root prefix check below). With a
    // symlinked source root this is what makes vanished-file deletes fire.
    let root_for_walk = canonical_root.clone();
    let skips_for_walk = skip_patterns.clone();
    let walk = tokio::task::spawn_blocking(move || {
        walk_send_work(
            &sink_for_walk,
            &root_for_walk,
            &skips_for_walk,
            false,
            Some(&known_mtimes),
        )
    })
    .await
    .unwrap_or(WalkOutcome {
        emitted: 0,
        seen_paths: HashSet::new(),
        recent_paths: Vec::new(),
    });
    let _ = schedule_recent_recheck(&sink, walk.recent_paths, recheck);
    let seen_paths = Arc::new(walk.seen_paths);

    // Every row is stat'ed before the root is judged and before anything is
    // sent, so a root that goes away in the middle of the pass is noticed.
    let mut unmapped: Vec<PathBuf> = Vec::new();
    let mut vanished: Vec<PathBuf> = Vec::new();
    let mut any_document_left = false;
    let mut unknown = 0usize;
    for (_id, doc_path, _mtime) in &docs {
        let path = PathBuf::from(doc_path);
        // Only reconcile rows whose path lives under THIS kb's source
        // root — multi-kb daemons share the storage actor by kb_name,
        // but `list_reconcile_rows` returns every doc for the kb regardless
        // of source. Comparing under the source root avoids deleting rows
        // owned by sibling sources or by a previous source_path that
        // was rebound.
        if !path.starts_with(&canonical_root) {
            continue;
        }
        if seen_paths.contains(&path) {
            any_document_left = true;
            continue;
        }
        // The file is not in `seen_paths` (which only collects files that
        // PASSED `is_indexable` + the X2 exclusion gate in the walk). Three
        // reasons a stored row lands here: the file vanished, OR it still
        // exists but its extension is no longer in the resolved map (an X1
        // map SHRINK), OR it is EXCLUDED (X2 — typically excluded while the
        // daemon was down; the live exclude op cascades immediately). All
        // must drop the index row — but the pre-X1 guard
        // `if path.try_exists() { continue }` kept EVERY still-existing file,
        // so a de-mapped file's row/index lingered forever (THE TRAP).
        // Re-stat and decide:
        //   - exists + mapped + not excluded → transient `walkdir` miss
        //     (permission race); keep the row (under-delete, as before).
        //   - can't stat (Err)       → keep the row (the old `unwrap_or(true)`).
        //   - exists + de-mapped OR excluded → EXCLUSION-shaped: drop the row
        //     via the KeepUserData cascade so the `.review` comments + reading
        //     history SURVIVE (the file is still on disk; re-widening the map /
        //     re-including must bring them back — Full here would permanently
        //     destroy non-re-derivable comments).
        //   - vanished               → a real delete: the Full cascade reaps
        //     everything, user data included (the file is gone for good),
        //     unless the pass is held (below).
        // Both delete arms route the synthetic delete through the sink: it
        // mirrors `watch.delete` to the bus (observability + the reconcile-
        // delete test) AND pushes onto the back-pressured ingest channel for
        // `process_delete`, which runs the chosen cascade.
        match path.try_exists() {
            Ok(true)
                if sink.extensions().is_indexable(&path)
                    && !sink.gate().is_excluded(&path, &canonical_root) =>
            {
                any_document_left = true;
            }
            Err(_) => unknown += 1,
            // de-mapped or excluded but still on disk → KeepUserData
            Ok(true) => {
                any_document_left = true;
                unmapped.push(path);
            }
            // vanished → Full cascade
            Ok(false) => vanished.push(path),
        }
    }

    // Held rows stay as they are. Dropping them with KeepUserData would still
    // lose pins, memory links and session rows and re-embed the whole corpus
    // when the disk is back, while keeping the rows of files that were really
    // deleted only leaves stale search hits.
    let excluded = sink.gate().excluded_snapshot();
    let lost = lost_root(&canonical_root, &seen_paths, &unmapped, &excluded).await;
    // The walk above has sent the new path of a moved file, and the indexer
    // carries the document over when it gets there.
    if !vanished.is_empty() && lost.is_none() {
        any_document_left |= crate::follow::drop_followed(
            &storage,
            &canonical_root,
            &mut vanished,
            Arc::clone(&seen_paths),
        )
        .await;
    }
    // A row that could not be stat'ed may be missing too, so it does not end a
    // hold.
    let none_missing = vanished.is_empty() && !(hold.held && unknown > 0);
    let held_by = if docs.is_empty() {
        None
    } else if lost == Some(LostRoot::Missing) {
        lost
    } else if none_missing || accept_deletes {
        None
    } else if lost.is_some() {
        lost
    } else if hold.held || needs_confirmation(vanished.len(), seen_paths.len(), any_document_left) {
        Some(LostRoot::Partial)
    } else {
        None
    };
    hold.set(held_by.is_some());
    let mut rows_held = 0usize;
    if held_by.is_some() {
        rows_held = vanished.len();
        vanished.clear();
    }
    if held_by == Some(LostRoot::Missing) {
        unmapped.clear();
    }

    let deletes = unmapped.len() + vanished.len();
    for path in unmapped {
        sink.send_unmapped_delete(path).await;
    }
    let sink = if vanished.is_empty() {
        sink
    } else {
        // The watcher may hold the rename of one of these files for as long as
        // its debounce. It knows where an edited file went; this pass does not,
        // so its delete has to queue behind that. Not at shutdown: nobody takes
        // the delete any more.
        tokio::select! {
            _ = tokio::time::sleep(sink.debounce().saturating_mul(2)) => {}
            _ = sink.tx.closed() => {}
        }
        sink.seeing_again()
    };
    for path in vanished {
        sink.send(WatchKind::Deleted, path, false).await;
    }

    // After the deletes. A lost root has no seen path, so nothing is sent then.
    resend_follow_ups(&sink, &storage, &canonical_root, &seen_paths).await;

    // R2 — orphan backstop. After the existing delete pass, prune sqlite
    // dependents (edges / corkboard / pinned_memories / history +
    // reading_sections) that reference ids no longer in lance — reclaiming
    // leaks from pre-v0.24 deletes that never cascaded. `list_entries` is
    // deliberately NOT swept: an entry pointing at a deleted artifact is an
    // intentional tombstone. X2 — the exempt set is the gate's excluded
    // rel-path snapshot, so an excluded doc's KEPT history rows (the
    // KeepUserData cascade left them for re-include) are never swept as
    // orphans. A clean sweep still reads every one of those tables, so it runs
    // once after boot and then once a day ([`ORPHAN_SWEEP_INTERVAL`]); a
    // failed one is tried again on the next pass. Logs only when it reaps.
    // Skipped while the root looks lost or deletes are held: an id without a
    // row may belong to a file out of reach. It then stays due.
    let sweep_at = Instant::now();
    let last_sweep = *sink.last_sweep.lock().unwrap_or_else(|e| e.into_inner());
    if lost.is_none() && !hold.held && sweep_due(last_sweep, sweep_at) {
        // This list is older than the walk, so the sweep adds the ids stored
        // at that moment before it deletes anything.
        let live_ids: HashSet<String> = docs.into_iter().map(|(id, _, _)| id).collect();
        match crate::cascade::sweep_orphans(&storage, live_ids, &excluded).await {
            Ok(report) => {
                *sink.last_sweep.lock().unwrap_or_else(|e| e.into_inner()) = Some(sweep_at);
                if report.total_rows > 0 {
                    tracing::info!(
                        kb = %kb_name,
                        rows = report.total_rows,
                        "reconcile: swept orphaned sqlite dependents",
                    );
                }
            }
            Err(e) => {
                tracing::warn!(kb = %kb_name, error = %e, "reconcile: orphan sweep failed");
            }
        }
    }

    // OL ERR1 — open error rows for files that no longer exist close here,
    // unless documents are held: their neighbours are out of reach too.
    if !hold.held {
        resolve_vanished_errors(&storage, &kb_name, &[&canonical_root, &source_root]).await;
    }

    ReconcileSummary {
        held_by,
        rows_held: rows_held as u64,
        completed_at: now_unix(),
        files_walked: seen_paths.len() as u64,
        deletes_emitted: deletes as u64,
        duration_ms: started.elapsed().as_millis() as u64,
    }
}

/// Queue the documents whose follow-up work is owed and in nobody's hands: a
/// step of it failed, or the source was paused when the daemon started. The
/// walk passes them over, because their files did not change. Normally one read
/// of an empty table.
async fn resend_follow_ups(
    sink: &IngestSink,
    storage: &StorageHandle,
    canonical_root: &Path,
    seen_paths: &HashSet<PathBuf>,
) {
    if sink.gate().paused() {
        return;
    }
    let rows = match storage.follow_ups_waiting().await {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!(kb = %sink.kb(), error = %e, "reconcile: follow_ups_waiting failed");
            return;
        }
    };
    for row in rows {
        let path = canonical_root.join(&row.rel_path);
        // A file the walk did not see is gone, unmapped or excluded: its
        // document leaves the index, and what it owes leaves with it.
        if seen_paths.contains(&path) {
            sink.send(WatchKind::Modified, path, true).await;
        }
    }
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Build the indexer for one kb. Returns a future that runs until the bus
/// closes (i.e. `EventBus` is dropped).
///
/// The caller MUST subscribe to the bus and pass the receiver in — this
/// avoids the start-then-subscribe race where events fire before the
/// indexer task has a chance to subscribe.
/// `review_dir` (v0.3 G2): directory holding kb-comments/1 review
/// files. When `Some`, the post-upsert hook re-resolves each open
/// comment's anchor against the freshly-parsed HTML and emits
/// `comment.anchor_stale` for any that no longer bind. `None` disables
/// the check (used by tests that don't care about comments).
/// Back-compat wrapper around [`run_with_ingest`] (G7). Bridges a broadcast
/// `watch.*` receiver — the pre-G7 ingest source, still used by tests and any
/// broadcast-only driver — into the per-kb [`WatchWork`] mpsc the indexer now
/// consumes. Production (`bring_up_kb`) calls `run_with_ingest` directly, with
/// producers pushing to the [`IngestSink`]; only this shim reads ingest off
/// the bus.
///
/// `reconcile_secs` / `skip_patterns` are vestigial since the G3 Lagged→
/// re-walk escalation was removed (the bounded mpsc back-pressures instead of
/// dropping, so there's nothing to recover from). They're retained so the
/// pre-G7 call sites compile unchanged.
#[allow(clippy::too_many_arguments)]
pub async fn run(
    kb_name: KbName,
    source_slug: SourceSlug,
    storage: StorageHandle,
    bus: Arc<EventBus>,
    quarantine_dir: PathBuf,
    rx: tokio::sync::broadcast::Receiver<crate::types::Envelope>,
    embedder: EmbedderHandle,
    review_dir: Option<PathBuf>,
    artifact_host_suffix: String,
    versions_mode: crate::vcs::VersionsMode,
    _reconcile_secs: u64,
    _skip_patterns: Vec<String>,
) {
    let (tx, work_rx) = mpsc::channel(INGEST_QUEUE_CAPACITY);
    let bridge = tokio::spawn(bridge_watch_to_ingest(rx, tx, kb_name.clone()));
    run_with_ingest(
        kb_name,
        source_slug,
        storage,
        bus,
        quarantine_dir,
        work_rx,
        embedder,
        review_dir,
        // The broadcast-bridge shim is test-only; no comment lock to share.
        None,
        artifact_host_suffix,
        versions_mode,
        // The broadcast-bridge shim is test-only; it never surfaces metrics.
        Arc::new(crate::metrics::PipelineMetrics::disabled()),
        // Test shim never opts into chunking.
        false,
        // X1 — the legacy bridge wrapper uses the built-in default extension
        // map; production drives `run_with_ingest` directly with the resolved
        // per-kb map.
        crate::extmap::ExtensionMap::default(),
        // X2 — likewise an empty default gate (no exclusions, unpaused).
        crate::exclusions::IngestGate::default(),
        // Test-only bridge: private empty cache (no relocate peer).
        empty_dedup_cache(),
    )
    .await;
    bridge.abort();
}

/// Build the indexer for one kb. Consumes [`WatchWork`] from the per-kb
/// back-pressured ingest channel; producers (live watcher, reconciler walk +
/// delete pass, operator reindex, route nudges) push through an [`IngestSink`]
/// which also mirrors a `watch.*` frame to the observability bus. Runs until
/// every sender drops (channel closed = shutdown). The indexer reads ONLY this
/// channel, never the shared bus, so it can't lag on unrelated bus traffic.
#[allow(clippy::too_many_arguments)]
pub async fn run_with_ingest(
    kb_name: KbName,
    source_slug: SourceSlug,
    storage: StorageHandle,
    bus: Arc<EventBus>,
    quarantine_dir: PathBuf,
    mut rx: mpsc::Receiver<WatchWork>,
    embedder: EmbedderHandle,
    review_dir: Option<PathBuf>,
    // R2 — the kb's shared per-kb comment lock, held while the delete cascade
    // removes the `.review` sidecar + attachments (invariants #6 / #18). `None`
    // in tests / the broadcast-bridge shim, where nothing races a comment route.
    review_lock: Option<Arc<tokio::sync::Mutex<()>>>,
    artifact_host_suffix: String,
    versions_mode: crate::vcs::VersionsMode,
    metrics: Arc<crate::metrics::PipelineMetrics>,
    chunked: bool,
    // X1 — the kb's resolved extension map, used at the parse-dispatch seam in
    // `index_file` to pick Html vs Markdown. Per-kb-immutable for the task's
    // life (like `artifact_host_suffix` / `versions_mode` / `chunked`). The
    // sink-carried copy (used by the walk/watcher/reconcile gates) and this one
    // are the SAME resolved map — `bring_up_kb` builds it once.
    extensions: crate::extmap::ExtensionMap,
    // X2 — the kb's SHARED ingest gate (same `Arc` the sinks carry). Consulted
    // per item at the top of `prepare_doc` — the backstop seam that catches
    // whatever the producer-side gates (walk/watcher) let slip: an in-flight
    // event that raced an exclusion, or an operator reindex on a paused
    // source.
    gate: crate::exclusions::IngestGate,
    // FU1 — shared with relocate (`RelocateCtx.dedup`). Caller creates the
    // Arc; this task pre-populates it from lance below.
    indexed_hashes: DedupCache,
) {
    // Resolve the source root once. The indexer derives each artifact's
    // id by hashing its path relative to this root, so the id stays
    // stable across content edits. `upsert_source` always runs before
    // the indexer is spawned (daemon startup + test `setup()` alike);
    // the empty-path fallback indexes nothing, because no file can be
    // shown to lie inside an unknown root.
    //
    // Match on `raw_slug` (the DB string form): `SourceRow.slug` is a
    // hardcoded placeholder today — see `storage::sqlite::list_sources`.
    let source_root: PathBuf = storage
        .list_sources()
        .await
        .ok()
        .and_then(|rows| {
            rows.into_iter()
                .find(|s| s.raw_slug == source_slug.as_str())
        })
        .map(|s| s.path)
        .unwrap_or_default();
    // The stale-anchor set lives in a per-kb sidecar file (`crate::anchors`),
    // so a comment that went stale in a previous daemon process can still
    // resolve. The comment routes, a move and a delete change the same file:
    // the indexer keeps no copy that could bring a dropped row back.
    if let Some(dir) = review_dir.as_deref() {
        if let Err(e) = crate::anchors::reconcile(&storage, dir).await {
            tracing::warn!(kb = %kb_name, error = %e, "failed to clean the anchor-stale sidecar");
        }
    }

    // In-memory content-hash cache (artifact_id → [`IndexedMeta`]).
    // Skips the parse/embed/upsert/emit pipeline when a `watch.create`/
    // `watch.modify` arrives for a file whose bytes match the last
    // successfully-indexed version. Bytes-identical re-indexes used to
    // fire spurious `artifact.indexed` events whenever an editor's save
    // touched mtime without changing content, or a metadata-only fs
    // event slipped past the debouncer; the SPA detail view
    // (`web/src/routes/detail.tsx`) remounts its cross-origin iframe on
    // each such event, losing the user's scroll position.
    //
    // FU1 — the Arc is owned outside this task (created at daemon bring-up,
    // shared with relocate via the per-kb route context) so a move can
    // rekey old_id→new_id and the post-rename Created event hits this gate
    // without a redundant re-embed. This task still owns pre-population
    // and all runtime insert/heal/delete mutations.
    //
    // v0.16 — pre-populated at startup from the persisted `content_hash`
    // lance column. Before this, the cache started empty on every
    // restart, so the watcher's initial-walk `watch.create` events
    // re-embedded the entire corpus on every daemon start (kb-embedder
    // worker pegged at 100% CPU until the walk drained). Rows indexed
    // before v0.16 have NULL `content_hash` and aren't in the snapshot;
    // they take one more embed pass before being deduped on subsequent
    // restarts.
    //
    // v0.24 SC1 — each entry also carries the STORED `mtime_unix`, so the
    // dedup pre-gate's heal can compare disk vs stored instead of firing a
    // `touch_mtimes` write on every duplicate emission (the restart-with-
    // backlog storm; see `IndexedMeta`).
    let stored_known = match storage.list_content_hashes().await {
        Ok(rows) => {
            let mut guard = indexed_hashes.lock().unwrap_or_else(|e| e.into_inner());
            for (id, hash, mtime) in rows {
                guard.insert(
                    id,
                    IndexedMeta {
                        content_hash: hash,
                        mtime_unix: mtime,
                    },
                );
            }
            tracing::debug!(
                kb = %kb_name,
                cached = guard.len(),
                "indexer: pre-populated content-hash cache from lance",
            );
            true
        }
        Err(e) => {
            tracing::warn!(
                kb = %kb_name,
                error = %e,
                "indexer: list_content_hashes failed; startup re-embed unavoidable this run",
            );
            false
        }
    };

    // The hashes above say "unchanged" for a document an earlier run stored and
    // then did not get to finish. Those are known by name, and only they run
    // again.
    let mut resumed = resume_follow_ups(
        &kb_name,
        &source_slug,
        &source_root,
        &storage,
        &bus,
        &quarantine_dir,
        &indexed_hashes,
        stored_known,
        chunked,
        &extensions,
        &gate,
    )
    .await;

    // G7 — drain the per-kb ingest channel. `recv()` returns `None` only when
    // EVERY sender (watcher sink, reconciler, route sinks) has dropped, i.e.
    // the kb is being torn down. No `Lagged` (the channel back-pressures), no
    // kb-filter (the channel is per-kb), no Lagged→re-walk escalation (nothing
    // to recover — the bounded channel blocks producers instead of dropping).
    let mut mtime_heals: Vec<(String, i64)> = Vec::new();
    // Without a review dir (test shims) nobody could say whether a new path
    // has comments of its own. There the old row of a renamed file waits for
    // reconcile.
    let mut follower = review_dir.clone().map(|dir| {
        crate::follow::MoveFollower::new(
            crate::relocate::RelocateCtx {
                storage: storage.clone(),
                source_root: source_root.clone(),
                review_dir: dir,
                review_lock: review_lock.clone(),
                pending: crate::relocate::shared_pending(),
                dedup: Some(indexed_hashes.clone()),
                extensions: extensions.clone(),
                skip_patterns: gate.skip_patterns(),
                kb: kb_name.clone(),
            },
            gate.clone(),
            bus.clone(),
        )
    });
    loop {
        let (batch, single) = if resumed.is_empty() {
            let Some(work) = rx.recv().await else {
                break;
            };
            tracing::debug!(
                kb = %kb_name,
                kind = ?work.kind,
                path = %work.path.display(),
                "indexer recv",
            );
            match work.kind {
                // GC-B7 — opportunistically grow `work` into a batch of
                // same-kind pending items so their storage upserts share one
                // Lance commit. `drain_ingest_batch` never blocks (try_recv
                // only), so a live-watcher trickle still indexes one file at
                // a time with no added latency; only a genuine backlog
                // benefits.
                WatchKind::Created | WatchKind::Modified => drain_ingest_batch(work, &mut rx),
                WatchKind::Deleted | WatchKind::Moved => (Vec::new(), Some(work)),
            }
        } else {
            let rest = resumed.split_off(resumed.len().min(INGEST_BATCH_MAX_DOCS));
            (std::mem::replace(&mut resumed, rest), None)
        };
        // `force = true` bypasses the byte-identical early return — set by the
        // operator reindex walk and for resumed work — so parse, edges,
        // anchors, and coderefs re-run. It does not re-embed when hash, model,
        // and dim match (`re_embed` is the hatch). Live watcher events +
        // reconciler walks omit force.
        if !batch.is_empty() {
            if let Some(follower) = follower.as_mut() {
                for left in follower.before_index(&batch).await {
                    process_delete(
                        &kb_name,
                        &source_slug,
                        &source_root,
                        &storage,
                        &bus,
                        &left.path,
                        indexed_hashes.clone(),
                        review_dir.as_deref(),
                        review_lock.as_deref(),
                        left.keep_user_data,
                        None,
                    )
                    .await;
                }
            }
            process_ingest_batch(
                batch,
                &kb_name,
                &source_slug,
                &source_root,
                &storage,
                &bus,
                &quarantine_dir,
                embedder.as_ref(),
                review_dir.as_deref(),
                indexed_hashes.clone(),
                &artifact_host_suffix,
                versions_mode,
                &metrics,
                chunked,
                &extensions,
                &gate,
                &mut mtime_heals,
            )
            .await;
        }
        // A `Deleted` or `Moved` item that ended the drain runs AFTER the batch
        // it was drained alongside, preserving the original recv FIFO order (a
        // create-then-delete-same-path pair must still delete last).
        if let Some(work) = single {
            let moved = work.kind == WatchKind::Moved;
            let mut deletes = match follower.as_mut() {
                Some(follower) if moved => follower.follow(&work.renames).await,
                Some(follower) => follower.before_delete(&work).await,
                None => Vec::new(),
            };
            if !moved {
                deletes.push(crate::follow::Leftover {
                    path: work.path,
                    keep_user_data: work.keep_user_data,
                });
            }
            for delete in deletes {
                process_delete(
                    &kb_name,
                    &source_slug,
                    &source_root,
                    &storage,
                    &bus,
                    &delete.path,
                    indexed_hashes.clone(),
                    review_dir.as_deref(),
                    review_lock.as_deref(),
                    delete.keep_user_data,
                    work.seen_on.as_deref(),
                )
                .await;
            }
        }
        if rx.is_empty() || mtime_heals.len() >= MTIME_HEAL_BATCH_MAX {
            flush_mtime_heals(&mut mtime_heals, &kb_name, &storage, &indexed_hashes).await;
        }
    }
}

/// The documents an earlier run of the daemon stored without finishing their
/// follow-up work, as work to run first. They take the path of a forced
/// reindex: read, parse, copy the stored vectors, store, run every hook. A stop
/// or a crash leaves at most the batch in hand here.
///
/// A row whose document was never stored is dropped: nothing is owed for it,
/// and the walk meets the file as new. A document whose file is gone, unmapped
/// or excluded is left alone: the reconcile delete pass removes it, and its row
/// with it. One that stopped the daemon on every try is given up on.
#[allow(clippy::too_many_arguments)]
async fn resume_follow_ups(
    kb_name: &KbName,
    source_slug: &SourceSlug,
    source_root: &Path,
    storage: &StorageHandle,
    bus: &EventBus,
    quarantine_dir: &Path,
    indexed_hashes: &DedupCache,
    // `indexed_hashes` holds every stored document. `false` = it could not be
    // read, so a missing id proves nothing.
    stored_known: bool,
    chunked: bool,
    extensions: &crate::extmap::ExtensionMap,
    gate: &crate::exclusions::IngestGate,
) -> Vec<WatchWork> {
    let taken = match storage.follow_ups_take().await {
        Ok(taken) => taken,
        Err(e) => {
            tracing::warn!(kb = %kb_name, error = %e, "indexer: follow_ups_take failed");
            return Vec::new();
        }
    };
    let root = crate::paths::canonical_abs(source_root);
    if taken.check_due && stored_known {
        owe_half_indexed(kb_name, &root, storage, indexed_hashes).await;
    }
    if gate.paused() {
        // Everything found is waiting now; the first reconcile pass after the
        // source is resumed takes it up.
        return Vec::new();
    }
    let mut work = Vec::new();
    for row in taken.rows {
        let is_stored = !stored_known
            || indexed_hashes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains_key(&row.artifact_id);
        if !is_stored {
            // The passages are stored before the document (see
            // `commit_prepared_batch`).
            if chunked {
                if let Err(e) = storage
                    .upsert_chunks(row.artifact_id.clone(), Vec::new())
                    .await
                {
                    tracing::warn!(kb = %kb_name, error = %e, "upsert_chunks failed (non-fatal)");
                }
            }
            if let Err(e) = storage.follow_up_forget(row.artifact_id).await {
                tracing::warn!(kb = %kb_name, error = %e, "follow_up_forget failed");
            }
            continue;
        }
        let path = root.join(&row.rel_path);
        if !extensions.is_indexable(&path)
            || gate.is_excluded_rel(&row.rel_path)
            || !matches!(path.try_exists(), Ok(true))
        {
            continue;
        }
        if row.retries >= FOLLOW_UP_RETRIES {
            give_up_follow_up(
                kb_name,
                source_slug,
                storage,
                bus,
                quarantine_dir,
                &path,
                &row.artifact_id,
                &row.content_hash,
                "the daemon stopped every time it worked on this document",
            )
            .await;
            continue;
        }
        work.push(WatchWork {
            kind: WatchKind::Modified,
            path,
            force: true,
            re_embed: false,
            keep_user_data: false,
            renames: Vec::new(),
            seen_on: None,
        });
    }
    if !work.is_empty() {
        tracing::info!(
            kb = %kb_name,
            documents = work.len(),
            "finishing documents an earlier run stored but did not complete",
        );
    }
    work
}

/// Once per volume: find the documents a binary without `index_follow_ups` left
/// half done, and owe them. They are left to the reconcile passes and not run
/// at once, because nothing bounds how many there are.
async fn owe_half_indexed(
    kb_name: &KbName,
    canonical_root: &Path,
    storage: &StorageHandle,
    indexed_hashes: &DedupCache,
) {
    let nothing_stored = indexed_hashes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_empty();
    let rows = if nothing_stored {
        Vec::new()
    } else {
        match storage.list_reconcile_rows().await {
            Ok(rows) => rows,
            Err(e) => {
                tracing::warn!(
                    kb = %kb_name,
                    error = %e,
                    "indexer: the check for half indexed documents waits for the next start",
                );
                return;
            }
        }
    };
    let stored: Vec<FollowUpRow> = {
        let known = indexed_hashes.lock().unwrap_or_else(|e| e.into_inner());
        rows.into_iter()
            .filter_map(|(artifact_id, path, _mtime)| {
                let content_hash = known.get(&artifact_id)?.content_hash.clone();
                let rel_path = crate::paths::doc_rel_path_from_canonical(&path, canonical_root);
                (!rel_path.is_empty()).then_some(FollowUpRow {
                    artifact_id,
                    rel_path,
                    content_hash,
                    retries: 0,
                })
            })
            .collect()
    };
    match storage.follow_ups_add_unfinished(stored).await {
        Ok(0) => {}
        Ok(found) => tracing::info!(
            kb = %kb_name,
            documents = found,
            "found documents an older version left half indexed; reconcile finishes them",
        ),
        Err(e) => {
            tracing::warn!(kb = %kb_name, error = %e, "indexer: follow_ups_add_unfinished failed")
        }
    }
}

/// Stop trying to finish a stored document. It ends where every document ends
/// that fails [`QUARANTINE_THRESHOLD`] times on the same bytes: an open error
/// that counts as quarantined, and a copy in the quarantine folder. New bytes,
/// a reindex or a quarantine restore start over.
#[allow(clippy::too_many_arguments)]
async fn give_up_follow_up(
    kb_name: &KbName,
    source_slug: &SourceSlug,
    storage: &StorageHandle,
    bus: &EventBus,
    quarantine_dir: &Path,
    path: &Path,
    artifact_id: &str,
    content_hash: &str,
    reason: &str,
) {
    let message = format!(
        "follow-up: the document is stored, but its links, references or session data \
         are not complete: {reason}"
    );
    // The tries before this one left no error of their own, so the count that
    // means "quarantined" is made up here.
    for _ in 0..QUARANTINE_THRESHOLD {
        let _ = record_failure(
            kb_name,
            source_slug,
            storage,
            bus,
            quarantine_dir,
            path,
            "storage",
            message.clone(),
            Some(content_hash.to_string()),
        )
        .await;
        let recorded = storage
            .retry_count_for_path_hash(path.to_path_buf(), content_hash.to_string())
            .await
            .unwrap_or(0);
        if recorded + 1 >= QUARANTINE_THRESHOLD {
            break;
        }
    }
    if let Err(e) = storage.follow_up_forget(artifact_id.to_string()).await {
        tracing::warn!(kb = %kb_name, path = %path.display(), error = %e, "follow_up_forget failed");
    }
}

/// Store the collected `(artifact id, disk mtime)` heals in one commit and
/// teach the dedup cache the new values. On failure the cache keeps the old
/// ones, so the next emission of each file queues its heal again.
async fn flush_mtime_heals(
    heals: &mut Vec<(String, i64)>,
    kb_name: &KbName,
    storage: &StorageHandle,
    indexed_hashes: &DedupCache,
) {
    if heals.is_empty() {
        return;
    }
    let rows = std::mem::take(heals);
    match storage.touch_mtimes(rows.clone()).await {
        Ok(()) => {
            tracing::debug!(
                kb = %kb_name,
                files = rows.len(),
                "dedup pre-gate healed stale stored mtimes",
            );
            let mut guard = indexed_hashes.lock().unwrap_or_else(|e| e.into_inner());
            for (id, mtime) in rows {
                if let Some(meta) = guard.get_mut(&id) {
                    meta.mtime_unix = Some(mtime);
                }
            }
        }
        Err(e) => {
            tracing::debug!(kb = %kb_name, error = %e, "mtime heal failed (non-fatal)");
        }
    }
}

/// The keys the content-hash dedup gate compares: the path-based
/// `ArtifactId` (stable across content edits) and the content hash of the
/// file's bytes, plus the source-relative path the row is stored under.
/// Shared by `process_one`'s cheap pre-gate and `index_file`'s in-band
/// gate so the two can't silently diverge. Returns
/// `(artifact_id, content_hash, rel_path)`.
///
/// The empty-rel fallback (path not under `source_root`) shouldn't happen
/// for watcher-emitted paths, but if it did, hashing the absolute path
/// still yields a unique id.
/// Shared in-memory content-hash dedup cache (artifact_id → [`IndexedMeta`]).
///
/// Created once per kb at daemon bring-up, cloned onto the per-kb route
/// context and into the indexer task. Pre-populated from lance at indexer
/// startup (`list_content_hashes`), inserted at the success tail
/// (`finish_indexed_doc`), updated by the pre-gate's mtime heal, rekeyed by
/// the relocate engine on move (so the post-rename `Created` event hits the
/// gate — no re-embed), and invalidated on delete (`process_delete`).
///
/// Hold the `Mutex` only in short synchronous scopes — never across `.await`
/// (invariant #15).
pub type DedupCache = Arc<Mutex<HashMap<String, IndexedMeta>>>;

/// Empty shared cache (bring-up before lance pre-population; test fixtures).
pub fn empty_dedup_cache() -> DedupCache {
    Arc::new(Mutex::new(HashMap::new()))
}

fn identity_for(path: &Path, source_root: &Path, bytes: &[u8]) -> (ArtifactId, String, String) {
    let rel_path = crate::paths::doc_rel_path(&path.to_string_lossy(), source_root);
    let artifact_id = if rel_path.is_empty() {
        ArtifactId::from_path(&path.to_string_lossy())
    } else {
        ArtifactId::from_path(&rel_path)
    };
    let content_hash = ArtifactId::from_html_bytes(bytes).as_str().to_string();
    (artifact_id, content_hash, rel_path)
}

/// GC-B7 — opportunistically grow `first` into a same-kind (Created/
/// Modified) run of pending work so their storage upserts share one
/// `upsert_docs` batch instead of `INGEST_BATCH_MAX_DOCS` separate Lance
/// commits. `try_recv` never blocks — an empty channel just ends the batch
/// at whatever's already queued, so a slow live-watcher trickle (the common
/// case) still indexes one file at a time with no added latency; only a
/// genuine backlog (bulk cold-import, catch-up reconcile) benefits. Stops at a
/// `Deleted` or `Moved` item WITHOUT reordering it ahead of the batch — FIFO
/// recv order stays intact (a create-then-delete-same-path pair must still
/// delete last); the caller runs it right after the batch it's returned
/// alongside.
///
/// Several events for one path become one item: the file is read when the item
/// is processed, so a second pass would only index the same bytes again. The
/// merged item keeps every request made for the path (`force`, `re_embed`, and
/// `Created` over `Modified`). The pulls are bounded too, so a writer that
/// keeps repeating one path cannot hold the batch open.
fn drain_ingest_batch(
    first: WatchWork,
    rx: &mut mpsc::Receiver<WatchWork>,
) -> (Vec<WatchWork>, Option<WatchWork>) {
    use std::collections::hash_map::Entry;
    let mut position: HashMap<PathBuf, usize> = HashMap::new();
    position.insert(first.path.clone(), 0);
    let mut batch = vec![first];
    for _ in 0..INGEST_QUEUE_CAPACITY {
        if batch.len() >= INGEST_BATCH_MAX_DOCS {
            break;
        }
        match rx.try_recv() {
            Ok(next) if matches!(next.kind, WatchKind::Created | WatchKind::Modified) => {
                match position.entry(next.path.clone()) {
                    Entry::Occupied(at) => {
                        let queued = &mut batch[*at.get()];
                        queued.force |= next.force;
                        queued.re_embed |= next.re_embed;
                        if next.kind == WatchKind::Created {
                            queued.kind = WatchKind::Created;
                        }
                    }
                    Entry::Vacant(slot) => {
                        slot.insert(batch.len());
                        batch.push(next);
                    }
                }
            }
            Ok(next) => return (batch, Some(next)),
            Err(_) => break,
        }
    }
    (batch, None)
}

/// A file read once, for both the unchanged-file check and the index pass: the
/// two then speak about the same bytes, and a large file is not read twice.
struct Preread {
    /// The resolved path the bytes came from, already checked to lie inside
    /// the corpus. This is the path the row is stored under.
    canonical: PathBuf,
    bytes: Vec<u8>,
    /// Taken from the open file before its bytes. If the file is written in
    /// between, the stored mtime is the older one and the next reconcile pass
    /// looks again; the other order could hide the write for good.
    metadata: Option<std::fs::Metadata>,
    artifact_id: ArtifactId,
    content_hash: String,
    rel_path: String,
}

/// Read and hash `canonical` on the blocking pool. The caller has resolved the
/// path ([`crate::paths::canonical_in_root`]); nothing here resolves the
/// original one again.
async fn read_source(canonical: PathBuf, source_root: &Path) -> std::io::Result<Preread> {
    let source_root = source_root.to_path_buf();
    tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let mut file = std::fs::File::open(&canonical)?;
        let metadata = file.metadata().ok();
        let mut bytes = Vec::with_capacity(metadata.as_ref().map_or(0, |m| m.len() as usize));
        file.read_to_end(&mut bytes)?;
        let (artifact_id, content_hash, rel_path) = identity_for(&canonical, &source_root, &bytes);
        Ok(Preread {
            canonical,
            bytes,
            metadata,
            artifact_id,
            content_hash,
            rel_path,
        })
    })
    .await
    .unwrap_or_else(|e| Err(std::io::Error::other(e)))
}

/// Modification time in whole unix seconds, the resolution rows store.
fn mtime_secs(metadata: &std::fs::Metadata) -> Option<i64> {
    metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
}

/// One source file, parsed.
struct ParsedSource {
    /// The file's text as it is on disk.
    raw: Arc<String>,
    /// The HTML the document is read from: `raw` itself (the same buffer) for
    /// an HTML source, the rendered page for Markdown.
    html: Arc<String>,
    fields: parser::Fields,
    session_parse: Option<crate::sessions::SessionParse>,
}

/// The CPU half of [`prepare_doc`]: bytes to indexed fields. Synchronous and
/// free of storage, so it runs on the blocking pool, where a panic in a parser
/// is one failed document instead of a dead indexer task.
fn parse_source(
    bytes: Vec<u8>,
    path: &Path,
    use_markdown: bool,
    mtime_unix: i64,
) -> Result<ParsedSource, std::str::Utf8Error> {
    let raw = Arc::new(String::from_utf8(bytes).map_err(|e| e.utf8_error())?);
    #[cfg(test)]
    assert!(!raw.contains(tests::PARSER_PANIC), "planted parser panic");

    // Markdown sources render to an HTML fragment ONCE here (the same
    // `render_fragment` the serve path wraps), so `extract` and the link-edge
    // pass both see the rendered HTML; the flat frontmatter overrides
    // the metadata facets. HTML sources pass through untouched.
    let (mut fields, html) = if use_markdown {
        let (fields, rendered) = parser::extract_markdown(&raw);
        (fields, Arc::new(rendered))
    } else {
        (parser::extract(&raw), Arc::clone(&raw))
    };

    // R1 — a session transcript's parsed <body> is raw, multi-MB JSONL: it
    // retrieves badly for itself and would bury `kb recollect`. Replace the
    // index's view of the body + excerpt with a deterministic INSIGHT DIGEST
    // built from the already-parsed session activity. EVERY indexed view
    // derives from these two fields — the doc-vector embed, the BM25 `body`
    // column (`doc.body`), the SQ5 chunk source, and
    // the `body_text_excerpt` — so this single substitution covers them all.
    // The raw transcript on disk is untouched (invariant #27); only what the
    // index matches against changes. (R4 enriches the digest with extracted
    // research queries via the same shared parse.)
    // The parse is kept alive past the digest and lent to the enrichment
    // ctx, so the session-capture hook reuses it instead of JSON-
    // parsing the same multi-MB transcript a second time per capture.
    // (`parse_session_html_full`'s filename-derived fields strip any
    // directory prefix themselves, so passing `file_name()` here and
    // `rel_path` in the hook's fallback yields the same result.)
    let mut session_parse: Option<crate::sessions::SessionParse> = None;
    if fields.kb_category.as_deref() == Some(crate::sessions::MEMORY_SESSION_CATEGORY) {
        let filename = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let parse = crate::sessions::parse_session_html_full(&html, filename, mtime_unix);
        let digest = crate::sessions::session_digest(&parse);
        if !digest.trim().is_empty() {
            fields.body_text_excerpt = crate::sessions::session_digest_excerpt(&parse);
            fields.body = digest;
            // `fields.code` is LEFT AS THE PARSER SET IT, then CAPPED —
            // it is no longer overwritten to empty (operator decision,
            // 2026-07-21): `code` is the FULL-TEXT BM25 evidence lane for a
            // session — every exact token that ever appeared anywhere in it
            // should be findable — while `body`/embed/SQ5-chunks/excerpt
            // (above) stay the R1 digest, the small high-signal
            // ranking-rationale surface. The parser's `code_blocks` selector
            // (`pre code, pre`, parser.rs) is a document-wide CSS sweep, not
            // a `<body>`-scoped walk: it skips a `<pre>` under a
            // `<script>`/`<style>`/`<template>`/`<noscript>` ancestor (the
            // same skip as `body_text`), but a `hidden` attribute and a
            // `<section>`/`<details>` ancestor are invisible to it. So
            // `fields.code` ALREADY holds both the main
            // transcript `<pre>` AND every sidecar-text tail block's
            // `<details><pre>` (`sessions::SIDECAR_TEXT_BLOCK_ID`, present
            // only when the capture walked `agent-*.jsonl` sidecars) —
            // empirically pinned by
            // `parser::tests::code_field_includes_both_main_transcript_and_sidecar_text_pre_blocks`.
            //
            // W0.6 amendment (2026-07-22): the first ship left the MAIN
            // transcript portion completely uncapped (only the sidecar-text
            // block's own `SIDECAR_TEXT_AGENT_CAP_BYTES`/
            // `SIDECAR_TEXT_TOTAL_CAP_BYTES` budgets applied) — on the live
            // 916-row sessions corpus that let the corpus-wide sum of `code`
            // bytes exceed Arrow's `i32::MAX` (~2.147 GB) ceiling, panicking
            // `lance`'s `interleave_bytes` (`arrow-select`'s
            // `interleave.rs`) on `kb reindex`/every `recollect` call. `code`
            // is now capped WHOLE (main transcript + sidecar-text combined,
            // one guard, `sessions::truncate_code_field`) to
            // `sessions::SESSION_CODE_FIELD_CAP_BYTES` (32 KiB) — see that
            // constant's doc comment for the corpus-wide sizing arithmetic.
            // `code` carries no embedding weight (the embed reads
            // only `fields.body`), so this only affects BM25 exact-token
            // reach on `code` (`code` is one of `FTS_COLUMNS`), never vector
            // relevance.
            // The terminal a session ran in is looked up here too
            // (`GET /api/sessions/by-terminal/{id}`). It stands first, where the
            // cap never cuts, and stays out of the digest: it says nothing
            // about what the session was about.
            // WAYS-LEFT: what the conversation left behind is not evidence of
            // what the session did. One word says that there was some, so the
            // text search over captures can still look into this one.
            if parse.live.is_some() {
                fields.code = format!(
                    "{}\n{}",
                    crate::sessions::LEFT_INDEX_WORD,
                    crate::sessions::code_without_left_behind(&html, &fields.code)
                );
            }
            if let Some(term) = crate::sessions::meta_term(&html) {
                fields.code = format!(
                    "{}\n{}",
                    crate::sessions::term_index_word(&term),
                    fields.code
                );
            }
            fields.code = crate::sessions::truncate_code_field(&fields.code);
        }
        session_parse = Some(parse);
    }
    Ok(ParsedSource {
        raw,
        html,
        fields,
        session_parse,
    })
}

/// GC-B7 — one file's worth of parsed/embedded state, ready for a batched
/// storage commit. Produced by `prepare_doc` (read → parse → embed —
/// everything the drain-batching loop can safely do BEFORE the storage
/// commit); stored by `commit_prepared_batch`; consumed by
/// `finish_indexed_doc` (enrichment → events → dedup-cache — everything that
/// assumes the doc's row already exists). Splitting the old `index_file`
/// pipeline here is what lets N files share ONE Lance commit instead of N.
struct PreparedDoc {
    path: PathBuf,
    run_id: RunId,
    started: Instant,
    change_kind: ChangeKind,
    artifact_id: ArtifactId,
    content_hash: String,
    rel_path: String,
    /// The same buffer as `raw` for an HTML source.
    html: Arc<String>,
    raw: Arc<String>,
    session_parse: Option<crate::sessions::SessionParse>,
    doc: Doc,
    chunk_docs: Vec<crate::storage::schema::ChunkDoc>,
    enrich_category: Option<String>,
    enrich_mtime_unix: i64,
    seed_global: bool,
    seed_linked_kbs: Vec<String>,
    /// 2026-08-21 ci-host incident hotfix: set when the quarantine gate skipped
    /// this doc's embed (see `prepare_doc`'s `embed_gated`). `finish_
    /// indexed_doc`'s "successful index clears every open error for this
    /// path" step (below) must NOT run for a gated doc — the whole point of
    /// the gate is that the retry_count/quarantine state PERSISTS across
    /// reconcile passes for an unchanged content_hash, so a gated pass must
    /// leave the error row alone (a normal successful index is proof the
    /// failure condition is gone; a gated one is proof of nothing — the
    /// embed was never attempted).
    embed_gated: bool,
    /// Model that produced `doc.embedding`, when this pass can name it.
    /// `None` when the upsert writes a null vector (no embedder, or the
    /// quarantine gate skipped the embed). Recorded beside the vector only
    /// after the upsert commits — see `StorageMsg::UpsertDocs`.
    embedding_model: Option<String>,
    /// What `doc_embedding_model` held for this artifact when `prepare_doc`
    /// looked (it reads it anyway, for the reuse decision). `None` = the
    /// lookup FAILED (unknown: always write); `Some(None)` = no row;
    /// `Some(Some(m))` = recorded model. A record or clear that would change
    /// nothing is left out of the commit.
    stored_embedding_model: Option<Option<String>>,
    /// An earlier run stored these same bytes and did not finish the follow-up
    /// work. Set when the batch is committed.
    retried: bool,
    /// Steps of this run that failed and are worth another try.
    failed_steps: Vec<String>,
}

/// Does recording `new` over `stored` change anything? `stored == None` is
/// "lookup failed" and always writes; otherwise an unchanged value (same
/// model, or no model on both sides) needs no write. A reindex of a whole
/// corpus used to pay one write-lock DELETE per doc for the no-embedder case.
fn embedding_model_write_needed(new: Option<&str>, stored: Option<&Option<String>>) -> bool {
    let Some(stored) = stored else {
        return true;
    };
    new.map(str::trim).filter(|m| !m.is_empty()) != stored.as_deref().map(str::trim)
}

/// Per-file run-completion bookkeeping shared by every exit path (the
/// in-band dedup no-op, a prepare-stage failure, and a successfully
/// upserted doc) — verbatim the tail the pre-GC-B7 `process_one` ran inline
/// before the pipeline was split so multiple docs could share one storage
/// commit.
#[allow(clippy::too_many_arguments)]
async fn finish_run_tail(
    bus: &EventBus,
    storage: &StorageHandle,
    kb_name: &KbName,
    metrics: &crate::metrics::PipelineMetrics,
    run_id: &RunId,
    path: &Path,
    started: Instant,
    ok: bool,
    // The stored document whose follow-up work this run finished.
    followed_up: Option<&ArtifactId>,
) {
    let elapsed_ms = started.elapsed().as_millis() as u64;
    // TM-track — per-file index wall time (read→parse→embed→upsert→enrich).
    // Only reached for files that actually ran a full pass; the dedup
    // pre-gate bails before this, so unchanged files aren't counted.
    metrics.observe_index_file(elapsed_ms);
    let (ok_count, err_count) = if ok { (1, 0) } else { (0, 1) };
    bus.emit(
        "index.file",
        json!({
            "run": run_id.as_str(),
            "kb": kb_name.as_str(),
            "path": path.to_string_lossy(),
            "ms": elapsed_ms,
            "edges": 0,
            "ok": ok,
        }),
    );
    let closed = match followed_up {
        Some(id) => {
            let id = id.as_str().to_string();
            storage
                .finish_indexed_run(run_id.clone(), id, unix_now())
                .await
        }
        None => {
            storage
                .finish_run(run_id.clone(), ok_count, err_count, unix_now())
                .await
        }
    };
    if let Err(e) = closed {
        tracing::warn!(kb = %kb_name, path = %path.display(), error = %e, "closing the index run failed");
    }
    bus.emit(
        "index.complete",
        json!({
            "run": run_id.as_str(),
            "kb": kb_name.as_str(),
            "ok_count": ok_count,
            "err_count": err_count,
            "duration_ms": elapsed_ms,
        }),
    );
}

/// ops-06 — whether the unchanged-hash pre-gate may dismiss this open error.
///
/// An IO read failure is recorded with kind `"io"` and `content_hash: None`
/// (`prepare_doc`'s `record_failure`). `clear_errors_for_path` runs only from
/// `finish_indexed_doc`'s success tail, which this skip never reaches, so that
/// row stays open forever: reconcile hashes, sees no change, heals mtime, and
/// continues. Dismiss only that pair — NULL hash is not enough.
///
/// Edge writes (`EdgeRecordHook`) and failed deletes also store
/// `content_hash: None`, but with kind `"storage"`. An unchanged reconcile
/// must leave those for `clear_errors_for_path` on a real success; dismissing
/// them here drops the edge write or the delete without a retry. A row that
/// carries a content_hash is quarantine / embed-gate state and must survive
/// this arm. Empty string is a hash, not SQL NULL.
fn unchanged_pre_gate_dismisses(content_hash: Option<&str>, kind: &str) -> bool {
    content_hash.is_none() && kind == "io"
}

/// Open error ids for `path` that [`unchanged_pre_gate_dismisses`] selects.
fn null_hash_error_ids_for_path<'a>(
    path: &Path,
    rows: &'a [crate::storage::sqlite::ErrorRow],
) -> Vec<&'a str> {
    rows.iter()
        .filter(|row| {
            row.path == path
                && unchanged_pre_gate_dismisses(row.content_hash.as_deref(), row.kind.as_str())
        })
        .map(|row| row.id.as_str())
        .collect()
}

/// A failed `record_edges` write: kind `"storage"`, no content hash, message
/// prefixed with [`crate::enrich::EDGE_ERROR_PREFIX`]. Failed deletes share the
/// kind and the NULL hash but not the prefix, so they are NOT matched here.
fn is_edge_write_error(row: &crate::storage::sqlite::ErrorRow) -> bool {
    row.content_hash.is_none()
        && row.kind == "storage"
        && row.message.starts_with(crate::enrich::EDGE_ERROR_PREFIX)
}

/// Open edge-write error ids for `path`.
fn edge_error_ids_for_path<'a>(
    path: &Path,
    rows: &'a [crate::storage::sqlite::ErrorRow],
) -> Vec<&'a str> {
    rows.iter()
        .filter(|row| row.path == path && is_edge_write_error(row))
        .map(|row| row.id.as_str())
        .collect()
}

/// How many times an unchanged reconcile re-runs a failed edge write before
/// leaving the row open for `kb doctor`. Bounded so a persistently failing
/// storage actor cannot stall the ingest loop.
pub(crate) const EDGE_RETRY_ATTEMPTS: usize = 3;

/// Run `attempt` up to `max` times, stopping at the first `Ok`. Returns the
/// number of attempts made and the last result. `backoff` runs between
/// attempts (a no-op closure in tests).
pub(crate) async fn retry_bounded<F, Fut, B, BFut>(
    max: usize,
    mut attempt: F,
    mut backoff: B,
) -> (usize, Result<(), String>)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<(), String>>,
    B: FnMut(usize) -> BFut,
    BFut: std::future::Future<Output = ()>,
{
    let mut last = Err("no attempt made".to_string());
    for n in 1..=max {
        last = attempt().await;
        if last.is_ok() {
            return (n, last);
        }
        if n < max {
            backoff(n).await;
        }
    }
    (max, last)
}

/// `ErrorId`'s inner string is private. Stored ids round-trip through the
/// transparent serde impl — the same reconstruction the dismiss route uses.
fn error_id_from_stored(id: &str) -> Result<crate::ids::ErrorId, serde_json::Error> {
    serde_json::from_value(serde_json::Value::String(id.to_string()))
}

async fn load_null_hash_open_errors(
    storage: &StorageHandle,
    kb_name: &KbName,
) -> Vec<crate::storage::sqlite::ErrorRow> {
    match storage.list_open_errors().await {
        Ok(rows) => rows
            .into_iter()
            .filter(|row| {
                unchanged_pre_gate_dismisses(row.content_hash.as_deref(), row.kind.as_str())
                    || is_edge_write_error(row)
            })
            .collect(),
        Err(e) => {
            tracing::warn!(
                kb = %kb_name,
                error = %e,
                "list_open_errors failed; NULL-hash error heal skipped this batch"
            );
            Vec::new()
        }
    }
}

/// Dismiss open NULL-hash `"io"` errors for `path`. `cached` is loaded once per
/// ingest batch: a restart walk hits the unchanged arm for every
/// already-indexed file, and a per-file `list_open_errors` would serialize
/// that many actor reads ahead of real ingest (the same storm class as the
/// unconditional mtime heal this arm used to do).
async fn dismiss_null_hash_open_errors(
    storage: &StorageHandle,
    bus: &EventBus,
    kb_name: &KbName,
    path: &Path,
    cached: &mut Option<Vec<crate::storage::sqlite::ErrorRow>>,
) {
    if cached.is_none() {
        *cached = Some(load_null_hash_open_errors(storage, kb_name).await);
    }
    let Some(rows) = cached.as_ref() else {
        return;
    };
    let ids: Vec<String> = null_hash_error_ids_for_path(path, rows)
        .into_iter()
        .map(str::to_string)
        .collect();
    dismiss_error_ids(
        storage,
        bus,
        kb_name,
        path,
        ids,
        cached,
        "auto-cleared NULL-hash error on unchanged reconcile",
    )
    .await;
}

/// Dismiss the given stored error ids, drop them from the batch cache and
/// emit one `error.dismissed`.
async fn dismiss_error_ids(
    storage: &StorageHandle,
    bus: &EventBus,
    kb_name: &KbName,
    path: &Path,
    ids: Vec<String>,
    cached: &mut Option<Vec<crate::storage::sqlite::ErrorRow>>,
    reason: &str,
) {
    if ids.is_empty() {
        return;
    }
    let mut dismissed = 0usize;
    let mut dismissed_ids = Vec::new();
    for id in &ids {
        let typed = match error_id_from_stored(id) {
            Ok(id) => id,
            Err(e) => {
                tracing::warn!(
                    kb = %kb_name,
                    path = %path.display(),
                    error = %e,
                    id = %id,
                    "NULL-hash error id failed to decode (non-fatal)"
                );
                continue;
            }
        };
        match storage.dismiss_error(typed).await {
            Ok(()) => {
                dismissed += 1;
                dismissed_ids.push(id.clone());
            }
            Err(e) => tracing::warn!(
                kb = %kb_name,
                path = %path.display(),
                error = %e,
                id = %id,
                "dismiss NULL-hash error failed (non-fatal)"
            ),
        }
    }
    if let Some(rows) = cached.as_mut() {
        rows.retain(|row| !dismissed_ids.contains(&row.id));
    }
    if dismissed > 0 {
        tracing::debug!(
            kb = %kb_name,
            path = %path.display(),
            count = dismissed,
            "dedup pre-gate dismissed NULL-hash open errors",
        );
        bus.emit(
            "error.dismissed",
            json!({
                "kb": kb_name.as_str(),
                "path": path.to_string_lossy(),
                "count": dismissed,
                "reason": reason,
            }),
        );
    }
}

/// Unchanged-reconcile retry of a failed edge write. `record_edges` failures
/// leave a NULL-hash `"storage"` row that only a real index success clears;
/// but an unchanged file never reaches that success tail, so before this the
/// edges were lost until the file's bytes changed. Re-run the edge hook's work
/// (bounded) and dismiss the row only on success; a still-failing write
/// stays open and `kb doctor` names it.
#[allow(clippy::too_many_arguments)]
async fn retry_edge_errors_on_unchanged(
    storage: &StorageHandle,
    bus: &EventBus,
    kb_name: &KbName,
    source_slug: &SourceSlug,
    source_root: &Path,
    quarantine_dir: &Path,
    path: &Path,
    bytes: &[u8],
    artifact_id: &ArtifactId,
    rel_path: &str,
    content_hash: &str,
    artifact_host_suffix: &str,
    extensions: &crate::extmap::ExtensionMap,
    cached: &mut Option<Vec<crate::storage::sqlite::ErrorRow>>,
) {
    if cached.is_none() {
        *cached = Some(load_null_hash_open_errors(storage, kb_name).await);
    }
    let Some(rows) = cached.as_ref() else {
        return;
    };
    let ids: Vec<String> = edge_error_ids_for_path(path, rows)
        .into_iter()
        .map(str::to_string)
        .collect();
    if ids.is_empty() {
        return;
    }
    let Ok(raw) = std::str::from_utf8(bytes) else {
        return;
    };
    let md_html_owned: String;
    let html: &str = if matches!(
        extensions.pipeline(path),
        Some(crate::extmap::Pipeline::Markdown)
    ) {
        md_html_owned = parser::extract_markdown(raw).1;
        md_html_owned.as_str()
    } else {
        raw
    };
    let ctx = crate::enrich::EnrichCtx {
        kb_name,
        source_slug,
        storage,
        bus,
        quarantine_dir,
        source_root,
        path,
        artifact_id,
        rel_path,
        html,
        artifact_host_suffix,
        kb_category: None,
        mtime_unix: 0,
        now_unix: unix_now(),
        seed_global: false,
        seed_linked_kbs: &[],
        content_hash,
        raw_source: raw,
        versions_mode: crate::vcs::VersionsMode::Off,
        session_parse: None,
        session_view: None,
        link_names: None,
    };
    let (attempts, result) = retry_bounded(
        EDGE_RETRY_ATTEMPTS,
        || crate::enrich::edge_record_run(&ctx),
        |n| tokio::time::sleep(std::time::Duration::from_millis(50 * n as u64)),
    )
    .await;
    match result {
        Ok(()) => {
            dismiss_error_ids(
                storage,
                bus,
                kb_name,
                path,
                ids,
                cached,
                "edge write retried successfully on unchanged reconcile",
            )
            .await;
        }
        Err(e) => tracing::warn!(
            kb = %kb_name,
            path = %path.display(),
            attempts,
            error = %e,
            "edge write still failing after unchanged-reconcile retry; error row stays open"
        ),
    }
}

/// GC-B7 — drive a drained batch of same-kind `WatchWork` through the
/// prepare/upsert-batch/finish pipeline. Per-file bookkeeping (the dedup
/// pre-gate, `begin_run`/`index.start`, and the `finish_run_tail` every exit
/// path ends in) is unchanged from the pre-batching `process_one` — only
/// the storage commit itself is shared across the batch (`flush_prepared_batch`).
#[allow(clippy::too_many_arguments)]
async fn process_ingest_batch(
    items: Vec<WatchWork>,
    kb_name: &KbName,
    source_slug: &SourceSlug,
    source_root: &Path,
    storage: &StorageHandle,
    bus: &EventBus,
    quarantine_dir: &Path,
    embedder: Option<&Arc<Mutex<Embedder>>>,
    review_dir: Option<&Path>,
    indexed_hashes: DedupCache,
    artifact_host_suffix: &str,
    versions_mode: crate::vcs::VersionsMode,
    metrics: &crate::metrics::PipelineMetrics,
    chunked: bool,
    // X1 — forwarded verbatim to `prepare_doc` for the parse-pipeline dispatch.
    extensions: &crate::extmap::ExtensionMap,
    // X2 — forwarded verbatim to `prepare_doc` for the per-item gate check.
    gate: &crate::exclusions::IngestGate,
    // Heals found here; the caller stores them (`flush_mtime_heals`).
    mtime_heals: &mut Vec<(String, i64)>,
) {
    let mut prepared: Vec<PreparedDoc> = Vec::with_capacity(items.len());
    let mut pending_bytes: usize = 0;
    // First unchanged skip in this batch loads it; later skips reuse it.
    let mut null_hash_errors: Option<Vec<crate::storage::sqlite::ErrorRow>> = None;

    for work in items {
        // A path that leads out of the corpus is not corpus content, however
        // the event got here (a linked directory under the watcher, a route
        // nudge). Drop it before anything below opens the file.
        let canonical = match crate::paths::canonical_in_root(&work.path, source_root) {
            Ok(Some(canonical)) => Some(canonical),
            Ok(None) => {
                tracing::warn!(
                    kb = %kb_name,
                    path = %work.path.display(),
                    "not indexed: the path leads outside the corpus folder",
                );
                continue;
            }
            // Vanished or unreadable: `prepare_doc` looks again and decides.
            Err(_) => None,
        };
        let change_kind = if work.kind == WatchKind::Created {
            ChangeKind::Created
        } else {
            ChangeKind::Modified
        };

        // Dedup PRE-gate — unchanged from the pre-GC-B7 `process_one`: the
        // in-band gate inside `prepare_doc` (below) skips the embed/upsert
        // for byte-identical content, but it runs AFTER `begin_run` +
        // `index.start` — so on the safety-net reconcile pass (which
        // re-emits a `watch.modify` for EVERY file every `reconcile_secs`)
        // each unchanged file would still spin up a sqlite run row and a
        // full `index.start`/`index.file`/`index.complete` triple. Reading +
        // hashing here and bailing on a confirmed hit BEFORE `begin_run`
        // makes a no-op pass truly silent. A changed file hands what was read
        // on to `prepare_doc`. A failed read hands on nothing: that function
        // reads again and records the failure.
        let preread = match canonical {
            Some(canonical) if !work.force => read_source(canonical, source_root).await.ok(),
            _ => None,
        };
        if let Some(read) = &preread {
            let (unchanged, stored_mtime) = {
                let guard = indexed_hashes.lock().unwrap_or_else(|e| e.into_inner());
                match guard.get(read.artifact_id.as_str()) {
                    Some(cached) if cached.content_hash == read.content_hash => {
                        (true, cached.mtime_unix)
                    }
                    _ => (false, None),
                }
            };
            if unchanged {
                // Heal a stale stored mtime before bailing — see the
                // original rationale (a `git checkout`-touched-but-
                // unchanged file re-emits `watch.modify` forever
                // otherwise). v0.24 SC1: heal ONLY when the on-disk
                // mtime actually differs from the STORED one. This used
                // to fire unconditionally on every dedup-skip, turning
                // each duplicate emission of an unchanged file (restart
                // initial-walk, reconcile ticks over a live backlog,
                // overflow rescans) into a full-table-scan lance UPDATE
                // + one manifest commit, serialized on the single-writer
                // actor ahead of real ingest — the restart-with-backlog
                // quadratic storm (20k corpus: drain collapsed to
                // ~1 doc/s, manifests 269→1,994, 2 GB RSS in the scale
                // lab). Duplicates carry an unchanged mtime, so this
                // compare makes them write-free; a genuine touch still
                // heals exactly once (self-limiting, as before), in one
                // commit with the other files touched around it.
                if let Some(disk_mtime) = read.metadata.as_ref().and_then(mtime_secs) {
                    if stored_mtime != Some(disk_mtime) {
                        mtime_heals.push((read.artifact_id.as_str().to_string(), disk_mtime));
                    }
                }
                // ops-06 — beside the mtime heal, before continue. Only a
                // NULL-hash `"io"` row is dismissed. Storage/edge/delete
                // NULL-hash rows and hashed quarantine / embed-gate rows
                // stay until a real success. `force` never reaches this arm.
                dismiss_null_hash_open_errors(
                    storage,
                    bus,
                    kb_name,
                    &work.path,
                    &mut null_hash_errors,
                )
                .await;
                // A failed edge write is retried here (bounded), not just
                // left for a content change that may never come.
                retry_edge_errors_on_unchanged(
                    storage,
                    bus,
                    kb_name,
                    source_slug,
                    source_root,
                    quarantine_dir,
                    &work.path,
                    &read.bytes,
                    &read.artifact_id,
                    &read.rel_path,
                    &read.content_hash,
                    artifact_host_suffix,
                    extensions,
                    &mut null_hash_errors,
                )
                .await;
                continue;
            }
        }

        let started = Instant::now();
        let now_unix = unix_now();
        let run_id = match storage.begin_run(source_slug.clone(), now_unix).await {
            Ok(id) => id,
            Err(e) => {
                tracing::error!(kb = %kb_name, error = %e, "begin_run failed");
                continue;
            }
        };
        bus.emit(
            "index.start",
            json!({
                "run": run_id.as_str(),
                "kb": kb_name.as_str(),
                "src": source_slug.as_str(),
                "total": 1,
            }),
        );

        match prepare_doc(
            kb_name,
            source_slug,
            source_root,
            storage,
            bus,
            quarantine_dir,
            &work.path,
            change_kind,
            work.force,
            work.re_embed,
            embedder,
            &run_id,
            indexed_hashes.clone(),
            metrics,
            chunked,
            extensions,
            gate,
            preread,
        )
        .await
        {
            Ok(Some(p)) => {
                // Byte-budget the batch: a doc whose body+html+raw would
                // push the running total over INGEST_BATCH_MAX_BYTES
                // flushes what's already queued FIRST (see the const's
                // rationale).
                let cost = p.doc.body.len() + p.html.len() + p.raw.len();
                if !prepared.is_empty()
                    && pending_bytes.saturating_add(cost) > INGEST_BATCH_MAX_BYTES
                {
                    // A heal queued before a file changed must not land after
                    // the upsert that stores the newer mtime.
                    flush_mtime_heals(mtime_heals, kb_name, storage, &indexed_hashes).await;
                    flush_prepared_batch(
                        std::mem::take(&mut prepared),
                        kb_name,
                        source_slug,
                        source_root,
                        storage,
                        bus,
                        quarantine_dir,
                        review_dir,
                        indexed_hashes.clone(),
                        artifact_host_suffix,
                        versions_mode,
                        metrics,
                        chunked,
                    )
                    .await;
                    pending_bytes = 0;
                }
                pending_bytes += cost;
                prepared.push(p);
            }
            Ok(None) => {
                // In-band dedup gate hit (rare — the pre-gate above already
                // covers the common case): nothing to upsert, but the file
                // WAS successfully considered, so the run finishes `ok`.
                finish_run_tail(
                    bus, storage, kb_name, metrics, &run_id, &work.path, started, true, None,
                )
                .await;
            }
            Err(()) => {
                // `prepare_doc` already called `record_failure` internally.
                finish_run_tail(
                    bus, storage, kb_name, metrics, &run_id, &work.path, started, false, None,
                )
                .await;
            }
        }
    }

    if !prepared.is_empty() {
        flush_mtime_heals(mtime_heals, kb_name, storage, &indexed_hashes).await;
        flush_prepared_batch(
            prepared,
            kb_name,
            source_slug,
            source_root,
            storage,
            bus,
            quarantine_dir,
            review_dir,
            indexed_hashes,
            artifact_host_suffix,
            versions_mode,
            metrics,
            chunked,
        )
        .await;
    }
}

/// Store a prepared batch and return the documents that are stored now, in
/// order. `finish_indexed_doc` must follow for each of them. A stop may come at
/// any point in between, and then a later start has to be able to finish them:
///
/// 1. `index_follow_ups` notes, in one write for the batch, that the work is
///    owed. If that cannot be written, nothing is stored: a stored row without
///    the note would look complete for ever.
/// 2. The passage vectors, before the document row. They are the expensive
///    part, and once the row's hash is stored nobody would make them again. A
///    search drops passages without a document, so an early one is harmless.
/// 3. GC-B7 — all documents in ONE Lance `merge_insert`
///    (`storage::lance::Storage::upsert_docs`), with the models of their
///    vectors. `merge_insert` is a single atomic commit, so a failure doesn't
///    tell us WHICH doc was the problem (e.g. a stray schema/dim mismatch on
///    one embedding); the fallback retries singularly so one bad doc can't sink
///    the rest of the batch. That's the rare path — a healthy corpus never hits
///    it — so the extra per-doc round trips there are an acceptable cost for
///    full error isolation. The note of a document that fails here stays: its
///    passages may no longer fit its old row.
#[allow(clippy::too_many_arguments)]
async fn commit_prepared_batch(
    mut batch: Vec<PreparedDoc>,
    kb_name: &KbName,
    source_slug: &SourceSlug,
    storage: &StorageHandle,
    bus: &EventBus,
    quarantine_dir: &Path,
    metrics: &crate::metrics::PipelineMetrics,
    chunked: bool,
) -> Vec<PreparedDoc> {
    let owed: Vec<FollowUpRow> = batch
        .iter()
        .map(|p| FollowUpRow {
            artifact_id: p.artifact_id.as_str().to_string(),
            rel_path: p.rel_path.clone(),
            content_hash: p.content_hash.clone(),
            retries: 0,
        })
        .collect();
    let not_stored = |p: PreparedDoc, message: String| async move {
        let _ = record_failure(
            kb_name,
            source_slug,
            storage,
            bus,
            quarantine_dir,
            &p.path,
            "storage",
            message,
            Some(p.content_hash.clone()),
        )
        .await;
        finish_run_tail(
            bus, storage, kb_name, metrics, &p.run_id, &p.path, p.started, false, None,
        )
        .await;
    };
    let retried: HashSet<String> = match storage.follow_ups_open(owed).await {
        Ok(ids) => ids.into_iter().collect(),
        Err(e) => {
            for p in batch {
                not_stored(p, format!("upsert: follow-up note: {e}")).await;
            }
            return Vec::new();
        }
    };

    for p in &mut batch {
        let id = p.artifact_id.as_str();
        p.retried = retried.contains(id);
        // SQ5 — sync the doc's passage chunks. Gate on `chunked` (NOT on
        // chunk_docs being non-empty): when chunking is on but a chunk-embed
        // failed (or the doc is body-less), chunk_docs is empty and the empty
        // replace clears the doc's STALE chunks — otherwise old passages would
        // linger and surface in search. Non-fatal: until it is tried again,
        // search uses the doc-level vector arm.
        if chunked {
            let chunk_docs = std::mem::take(&mut p.chunk_docs);
            if let Err(e) = storage.upsert_chunks(id.to_string(), chunk_docs).await {
                tracing::warn!(kb = %kb_name, error = %e, "upsert_chunks failed (non-fatal)");
                p.failed_steps.push(format!("upsert_chunks: {e}"));
            }
        }
    }

    let models_of = |docs: &[PreparedDoc]| -> Vec<(String, Option<String>)> {
        docs.iter()
            .filter(|p| {
                embedding_model_write_needed(
                    p.embedding_model.as_deref(),
                    p.stored_embedding_model.as_ref(),
                )
            })
            .map(|p| {
                (
                    p.artifact_id.as_str().to_string(),
                    p.embedding_model.clone(),
                )
            })
            .collect()
    };
    let docs: Vec<Doc> = batch.iter().map(|p| p.doc.clone()).collect();
    if storage.index_docs(docs, models_of(&batch)).await.is_ok() {
        return batch;
    }

    let mut stored = Vec::with_capacity(batch.len());
    for p in batch {
        let models = models_of(std::slice::from_ref(&p));
        match storage.index_docs(vec![p.doc.clone()], models).await {
            Ok(()) => stored.push(p),
            Err(e) => {
                if chunked {
                    let id = p.artifact_id.as_str().to_string();
                    if let Err(e) = storage.upsert_chunks(id, Vec::new()).await {
                        tracing::warn!(kb = %kb_name, error = %e, "upsert_chunks failed (non-fatal)");
                    }
                }
                not_stored(p, format!("upsert: {e}")).await;
            }
        }
    }
    stored
}

/// Store a prepared batch, then do the follow-up work of each document.
#[allow(clippy::too_many_arguments)]
async fn flush_prepared_batch(
    batch: Vec<PreparedDoc>,
    kb_name: &KbName,
    source_slug: &SourceSlug,
    source_root: &Path,
    storage: &StorageHandle,
    bus: &EventBus,
    quarantine_dir: &Path,
    review_dir: Option<&Path>,
    indexed_hashes: DedupCache,
    artifact_host_suffix: &str,
    versions_mode: crate::vcs::VersionsMode,
    metrics: &crate::metrics::PipelineMetrics,
    chunked: bool,
) {
    let stored = commit_prepared_batch(
        batch,
        kb_name,
        source_slug,
        storage,
        bus,
        quarantine_dir,
        metrics,
        chunked,
    )
    .await;
    // Every row of the batch is stored by now, so one list of link targets
    // serves all of them, links between two of its notes included.
    let link_names = LinkNames::new();
    for p in stored {
        finish_indexed_doc(
            p,
            kb_name,
            source_slug,
            source_root,
            storage,
            bus,
            quarantine_dir,
            review_dir,
            indexed_hashes.clone(),
            artifact_host_suffix,
            versions_mode,
            metrics,
            &link_names,
        )
        .await;
    }
}

/// Query-priority lane (2026-07 tail-latency fix): before the indexer takes
/// the shared embedder for a doc vector or a chunk mini-batch, briefly yield
/// it to any query waiting to embed on the same model — those mark themselves
/// via [`crate::embed::QueryLaneGuard`]. A no-op (zero cost) when no query is
/// contending, which is the steady state. Bounded so a sustained query stream
/// delays — never indefinitely starves — background indexing.
async fn yield_to_pending_queries(model: &'static str) {
    // Query embeds are ~50–170 ms and drain fast, so a handful of waiters
    // clear well within the cap; the cap only bites under a relentless query
    // storm, where letting indexing inch forward is the right trade.
    const MAX_YIELD_MS: u64 = 500;
    let started = Instant::now();
    while crate::embed::pending_query_count(model) > 0 {
        if started.elapsed() >= std::time::Duration::from_millis(MAX_YIELD_MS) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
}

/// [`MAX_CHUNKS_PER_DOC`] enforcement, parameterised on `cap` — same house
/// pattern as `sessions::truncate_code_field_to`'s `budget` param — so a
/// unit test can exercise the truncation branch against a handful of
/// chunks instead of constructing 512+ real ones. Keeps the FIRST `cap`
/// chunks (reading order — chunk-0 survives whenever `cap >= 1`) and
/// returns the ORIGINAL count alongside the (possibly truncated) list, so
/// the caller can tell whether anything was capped without a second
/// `.len()` comparison against a moved-from vec.
fn cap_chunks_to(
    chunks: Vec<crate::chunk::Chunk>,
    cap: usize,
) -> (Vec<crate::chunk::Chunk>, usize) {
    let total = chunks.len();
    let mut chunks = chunks;
    if total > cap {
        chunks.truncate(cap);
    }
    (chunks, total)
}

/// perf-04 — chunk side of the reuse decision.
///
/// `NotChunked`: the chunk path is off, so there is no chunk vector to
/// diverge from the doc vector. `Aligned`: every parsed chunk has a stored
/// vector of the resolved dim for the same text. `Partial`: chunking is on
/// and at least one parsed chunk must be embedded, so the doc vector may be
/// copied only when the stored model is known to be the live one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChunkReuse {
    NotChunked,
    Aligned,
    Partial,
}

/// LEGACY sidecar beside the per-kb quarantine directory. The producer-model
/// record now lives in sqlite (`doc_embedding_model`, V0044); this file
/// format is only READ, once, by [`ensure_embedding_sidecar_imported`] to
/// carry an existing deployment's records over. A blank name or an unknown
/// schema version imports nothing ("no stored name" — today's reuse rule).
const EMBEDDING_MODEL_SIDECAR_VERSION: u64 = 1;

fn embedding_model_sidecar(quarantine_dir: &Path) -> PathBuf {
    match (quarantine_dir.parent(), quarantine_dir.file_name()) {
        (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => {
            parent.join(format!("{}.embedding-models.json", name.to_string_lossy()))
        }
        _ => quarantine_dir.join("embedding-models.json"),
    }
}

fn load_embedding_models(path: &Path) -> HashMap<String, String> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(_) => return HashMap::new(),
    };
    let value: serde_json::Value = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(
                path = %path.display(),
                error = %e,
                "corrupt embedding-models sidecar; treating stored names as missing"
            );
            return HashMap::new();
        }
    };
    if value.get("version").and_then(|n| n.as_u64()) != Some(EMBEDDING_MODEL_SIDECAR_VERSION) {
        tracing::warn!(
            path = %path.display(),
            "unknown embedding-models sidecar version; treating stored names as missing"
        );
        return HashMap::new();
    }
    let Some(obj) = value.get("models").and_then(|m| m.as_object()) else {
        return HashMap::new();
    };
    obj.iter()
        .filter_map(|(id, name)| {
            let name = name.as_str()?.trim();
            if id.is_empty() || name.is_empty() {
                None
            } else {
                Some((id.clone(), name.to_string()))
            }
        })
        .collect()
}

/// Paths whose legacy sidecar has been imported (or found absent) in this
/// process. Held across the import so the first callers serialise behind it
/// and none reads sqlite before the legacy records landed.
fn imported_sidecars() -> &'static tokio::sync::Mutex<HashSet<PathBuf>> {
    static IMPORTED: std::sync::LazyLock<tokio::sync::Mutex<HashSet<PathBuf>>> =
        std::sync::LazyLock::new(|| tokio::sync::Mutex::new(HashSet::new()));
    &IMPORTED
}

/// One-shot migration of the legacy JSON sidecar into sqlite
/// (`doc_embedding_model`, V0044). Imports with `INSERT OR IGNORE` (a row
/// already in sqlite is newer and wins), then renames the file to
/// `<name>.migrated` so it is never read again. A failed import keeps the
/// file for the next process and is not retried per doc.
async fn ensure_embedding_sidecar_imported(storage: &StorageHandle, quarantine_dir: &Path) {
    let path = embedding_model_sidecar(quarantine_dir);
    let mut done = imported_sidecars().lock().await;
    if done.contains(&path) {
        return;
    }
    done.insert(path.clone());
    let read_path = path.clone();
    let models = tokio::task::spawn_blocking(move || {
        if read_path.exists() {
            Some(load_embedding_models(&read_path))
        } else {
            None
        }
    })
    .await
    .unwrap_or(None);
    let Some(models) = models else {
        return;
    };
    let rows: Vec<(String, String)> = models.into_iter().collect();
    let n = rows.len();
    match storage.embedding_model_import(rows).await {
        Ok(inserted) => {
            let mut migrated = path.clone().into_os_string();
            migrated.push(".migrated");
            if let Err(e) = std::fs::rename(&path, PathBuf::from(migrated)) {
                tracing::warn!(
                    path = %path.display(),
                    error = %e,
                    "embedding-model sidecar imported but could not be renamed aside"
                );
            }
            tracing::info!(
                path = %path.display(),
                records = n,
                inserted,
                "imported legacy embedding-model sidecar into sqlite"
            );
        }
        Err(e) => tracing::warn!(
            path = %path.display(),
            error = %e,
            "failed to import legacy embedding-model sidecar; stored names treated as missing"
        ),
    }
}

/// Stored producer of this artifact's vector. `None` when no name is
/// recorded (or the lookup failed) — the caller keeps today's reuse rule.
/// (Production code uses [`stored_embedding_model_checked`] directly; this
/// flattened form is what the reuse tests read.)
#[cfg(test)]
async fn stored_embedding_model(
    storage: &StorageHandle,
    quarantine_dir: &Path,
    artifact_id: &str,
) -> Option<String> {
    stored_embedding_model_checked(storage, quarantine_dir, artifact_id)
        .await
        .flatten()
}

/// Like [`stored_embedding_model`] but keeps "the lookup failed" (`None`)
/// distinct from "no row" (`Some(None)`).
async fn stored_embedding_model_checked(
    storage: &StorageHandle,
    quarantine_dir: &Path,
    artifact_id: &str,
) -> Option<Option<String>> {
    ensure_embedding_sidecar_imported(storage, quarantine_dir).await;
    storage
        .embedding_model_get(artifact_id.to_string())
        .await
        .ok()
}

type EmbedderIdentityCache =
    HashMap<usize, (std::sync::Weak<Mutex<Embedder>>, &'static str, usize)>;

/// `(model_name, dim)` of a shared embedder WITHOUT taking its mutex on the
/// hot path. The mutex is held for the whole of any embed call, so reading
/// the name under it blocked a runtime worker behind another kb's
/// multi-second embed (A3.f8). Both values are fixed for an embedder's
/// lifetime; the cache keys on the Arc address and validates the entry with
/// a `Weak` so a freed address reused by a new embedder is never trusted.
/// Whoever makes an embedder calls this once before anything can hold its
/// mutex, so no later call waits.
pub fn embedder_identity(emb: &Arc<Mutex<Embedder>>) -> (&'static str, usize) {
    static CACHE: std::sync::LazyLock<Mutex<EmbedderIdentityCache>> =
        std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));
    let key = Arc::as_ptr(emb) as usize;
    {
        let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((weak, model, dim)) = cache.get(&key) {
            if weak.upgrade().is_some_and(|a| Arc::ptr_eq(&a, emb)) {
                return (*model, *dim);
            }
        }
    }
    let (model, dim) = {
        let guard = emb.lock().unwrap_or_else(|e| e.into_inner());
        (guard.model_name(), guard.dim())
    };
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.retain(|_, (w, _, _)| w.strong_count() > 0);
    cache.insert(key, (Arc::downgrade(emb), model, dim));
    (model, dim)
}

/// Inputs to [`reuse_stored_embedding`]. Pure so a unit test can pin the
/// embedder-call decision without a live embedder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EmbeddingReuseQuery<'a> {
    /// Explicit re-embed hatch. Wins over an unchanged input.
    re_embed: bool,
    /// Same file bytes as the last index, or changed bytes whose embedder
    /// input is that of the stored row (see [`embed_input_unchanged`]). Not
    /// proof that the stored vector was made from that text: after a parser
    /// or digest change a plain reindex writes the new body and keeps the
    /// old vector, and later metadata-only edits keep it too. `re_embed` is
    /// the remedy.
    input_unchanged: bool,
    /// Live embedder model (`Embedder::model_name`). `None` = no embedder.
    resolved_model: Option<&'a str>,
    /// Live embedder dim (`Embedder::dim`).
    resolved_dim: Option<usize>,
    /// Model that produced the stored vector, when the sidecar names it.
    ///
    /// `None` (missing file, blank name, row indexed before the sidecar
    /// existed) keeps today's rule: reuse only when the dim uniquely
    /// identifies `resolved` in the registry. A present name that differs
    /// refuses, including a same-dim swap (`bge-base-en-v1.5` ↔
    /// `jina-embeddings-v2-base-code`, both 768).
    stored_model: Option<&'a str>,
    /// `stored_doc.map(|v| v.len())`. `None` = no stored doc vector.
    stored_doc_dim: Option<usize>,
    chunks: ChunkReuse,
}

/// Whether an index pass may copy the stored doc vector instead of calling the
/// embedder.
///
/// The rule for one document: all its vectors come from ONE model. When the
/// stored model's name equals the live one, each vector may be copied or made
/// anew on its own. When the stored model is unknown and only inferred from the
/// dim, a copy next to a fresh vector could mix two models, so either every
/// vector is copied or none is (`ChunkReuse::Partial` refuses).
fn reuse_stored_embedding(q: &EmbeddingReuseQuery<'_>) -> bool {
    if q.re_embed || !q.input_unchanged {
        return false;
    }
    let (Some(model), Some(dim)) = (q.resolved_model, q.resolved_dim) else {
        return false;
    };
    if q.stored_doc_dim != Some(dim) {
        return false;
    }
    if !resolved_model_matches_stored(model, dim, q.stored_model) {
        return false;
    }
    match q.chunks {
        ChunkReuse::NotChunked | ChunkReuse::Aligned => true,
        ChunkReuse::Partial => q.stored_model == Some(model),
    }
}

/// Model identity for a vector copy. A dim mismatch or a different stored
/// model refuses. An unproven model is accepted only when the dim uniquely
/// identifies `resolved` in the registry — otherwise a same-dim swap would
/// copy the wrong model's vector. A model whose vectors were always recorded
/// made none of the unproven ones, so it is not counted
/// (`ModelInfo::always_recorded`). `kb model set --in-place` NULLs vectors
/// on the supported same-dim swap, so a missing vector (handled by the
/// caller) also refuses. A different-dim swap cannot open the dataset
/// (`Storage::open`); this check is the in-process guard.
fn resolved_model_matches_stored(
    resolved_model: &str,
    resolved_dim: usize,
    stored_model: Option<&str>,
) -> bool {
    let Some(info) = crate::embed::model_info(resolved_model) else {
        return false;
    };
    if info.dim != resolved_dim {
        return false;
    }
    if let Some(stored) = stored_model {
        return stored == resolved_model;
    }
    let mut makers = crate::embed::SUPPORTED_MODELS
        .iter()
        .filter(|m| m.dim == resolved_dim && !m.always_recorded);
    makers.next().is_some_and(|m| m.name == resolved_model) && makers.next().is_none()
}

/// Match parsed chunks to stored vectors by text: the vector was made from
/// exactly the text stored beside it, so equal text means an equal vector
/// wherever the chunk now sits. Returns the copied vectors by chunk idx and the
/// positions in `parsed` that have none.
fn split_chunk_reuse(
    parsed: &[crate::chunk::Chunk],
    stored: &[crate::storage::schema::ChunkDoc],
    dim: usize,
) -> (HashMap<u32, Vec<f32>>, Vec<usize>) {
    let by_text: HashMap<&str, &Vec<f32>> = stored
        .iter()
        .filter_map(|c| {
            let vector = c.embedding.as_ref().filter(|v| v.len() == dim)?;
            Some((c.text.as_str(), vector))
        })
        .collect();
    let mut reused = HashMap::with_capacity(parsed.len());
    let mut misses = Vec::new();
    for (position, chunk) in parsed.iter().enumerate() {
        match by_text.get(chunk.text.as_str()) {
            Some(vector) => {
                reused.insert(chunk.idx, (*vector).clone());
            }
            None => misses.push(position),
        }
    }
    (reused, misses)
}

fn passage_chunks(fields: &parser::Fields) -> (Vec<crate::chunk::Chunk>, usize) {
    let title = fields
        .title
        .clone()
        .or_else(|| fields.h1.clone())
        .unwrap_or_default();
    let chunks = crate::chunk::chunk_document_default(&title, &fields.headings, &fields.body);
    cap_chunks_to(chunks, MAX_CHUNKS_PER_DOC)
}

/// Whether the embedder would be given the same text as when the stored doc
/// vector was made. That text is the row's body up to the input cap, so the
/// capped texts are compared: an edit past the cap changes nothing the model
/// sees. A metadata-only edit (salience, tags, status) changes the file's hash
/// but not this either. A storage error or a missing row reads as "changed"
/// and falls through to a real embed. Chunk texts also carry the title and
/// headings; [`split_chunk_reuse`] compares those.
async fn embed_input_unchanged(
    storage: &StorageHandle,
    artifact_id: &ArtifactId,
    body: &str,
) -> bool {
    storage
        .get_bodies_by_ids(vec![artifact_id.as_str().to_string()])
        .await
        .is_ok_and(|rows| {
            rows.first()
                .is_some_and(|(_, stored)| cap_embed_input(stored) == cap_embed_input(body))
        })
}

/// What [`stored_vectors`] needs to know about the document being indexed.
struct ReuseInputs<'a> {
    body: &'a str,
    /// Parsed passage chunks; `None` when chunking is off.
    chunks: Option<&'a [crate::chunk::Chunk]>,
    /// The live embedder.
    model: &'a str,
    dim: usize,
    re_embed: bool,
    /// The file's bytes are those of the last index (a forced reindex).
    same_bytes: bool,
    /// The dedup cache knows the document, so there is a row to read.
    previously_indexed: bool,
    stored_model: Option<&'a str>,
}

/// Vectors an index pass takes over from the stored row.
#[derive(Default)]
struct StoredVectors {
    /// `None` = the document must be embedded.
    doc: Option<Vec<f32>>,
    /// By chunk idx.
    chunks: HashMap<u32, Vec<f32>>,
    /// Positions of the parsed chunks that must be embedded.
    chunk_misses: Vec<usize>,
}

/// Relocate's preserve-embedding path copies the stored vector onto the
/// upsert instead of re-embedding. This is that copy for a reindex: the doc
/// vector when its input is unchanged, and the chunk vectors whose text is
/// unchanged, under the one-model rule of [`reuse_stored_embedding`]. A storage
/// miss falls through to a real embed.
async fn stored_vectors(
    storage: &StorageHandle,
    artifact_id: &ArtifactId,
    q: &ReuseInputs<'_>,
) -> StoredVectors {
    let nothing = || StoredVectors {
        chunk_misses: (0..q.chunks.map_or(0, |c| c.len())).collect(),
        ..StoredVectors::default()
    };
    if q.re_embed || !q.previously_indexed {
        return nothing();
    }
    let stored_model = q.stored_model.map(str::trim).filter(|s| !s.is_empty());
    let same_model = stored_model == Some(q.model);
    let mut input_unchanged =
        q.same_bytes || embed_input_unchanged(storage, artifact_id, q.body).await;
    if !input_unchanged && (q.chunks.is_none() || !same_model) {
        return nothing();
    }
    let (chunks, chunk_misses) = match q.chunks {
        Some(parsed) => {
            let stored = storage
                .list_chunks_for_doc(artifact_id.as_str().to_string())
                .await
                .unwrap_or_default();
            split_chunk_reuse(parsed, &stored, q.dim)
        }
        None => (HashMap::new(), Vec::new()),
    };
    // Same bytes with other chunk texts: the parser changed since. Then the
    // body has to be compared before its vector is trusted.
    if q.same_bytes && !chunk_misses.is_empty() {
        input_unchanged = embed_input_unchanged(storage, artifact_id, q.body).await;
    }
    let mut doc = None;
    if input_unchanged {
        let stored = storage
            .embedding_by_id(artifact_id.as_str().to_string())
            .await
            .ok()
            .flatten();
        doc = stored.filter(|v| {
            reuse_stored_embedding(&EmbeddingReuseQuery {
                re_embed: q.re_embed,
                input_unchanged,
                resolved_model: Some(q.model),
                resolved_dim: Some(q.dim),
                stored_model,
                stored_doc_dim: Some(v.len()),
                chunks: match (q.chunks, chunk_misses.is_empty()) {
                    (None, _) => ChunkReuse::NotChunked,
                    (Some(_), true) => ChunkReuse::Aligned,
                    (Some(_), false) => ChunkReuse::Partial,
                },
            })
        });
    }
    if doc.is_none() && !same_model {
        return nothing();
    }
    StoredVectors {
        doc,
        chunks,
        chunk_misses,
    }
}

/// GC-B7 — phase 1 of the (former `index_file`) pipeline: read → parse →
/// embed → build the `Doc` + chunk vectors, everything the drain-batching
/// loop can safely do BEFORE the storage commit. Returns `Ok(Some(_))` when
/// there's a doc ready to upsert, `Ok(None)` on the in-band dedup-gate
/// no-op, and `Err(())` on a genuine failure (already recorded via
/// `record_failure` internally — the caller only needs to know pass/fail
/// for its own `finish_run_tail`). `commit_prepared_batch` stores what this
/// returns, and `finish_indexed_doc` is phase 2: enrichment → events →
/// dedup-cache, everything that assumes the row already exists in Lance.
#[allow(clippy::too_many_arguments)]
async fn prepare_doc(
    kb_name: &KbName,
    source_slug: &SourceSlug,
    source_root: &Path,
    storage: &StorageHandle,
    bus: &EventBus,
    quarantine_dir: &Path,
    path: &Path,
    change_kind: ChangeKind,
    force: bool,
    re_embed: bool,
    embedder: Option<&Arc<Mutex<Embedder>>>,
    run_id: &RunId,
    indexed_hashes: DedupCache,
    metrics: &crate::metrics::PipelineMetrics,
    chunked: bool,
    // X1 — the resolved extension map. Selects the parse pipeline below
    // (`map.pipeline(path)`), replacing the hardcoded `is_markdown` gate. D1:
    // it resolves to exactly Html or Markdown — no third arm, no new parser.
    extensions: &crate::extmap::ExtensionMap,
    // X2 — the shared ingest gate, checked FIRST (below).
    gate: &crate::exclusions::IngestGate,
    // What the pre-gate already read and hashed for this path. `None` = this
    // function resolves and reads the file itself.
    preread: Option<Preread>,
) -> Result<Option<PreparedDoc>, ()> {
    // X2/D6 — the per-item enforcement backstop, at the very TOP (before the
    // read): an excluded file, or ANY file of a paused source, exits through
    // the existing `Ok(None)` skip arm — the run finishes ok, nothing is
    // parsed/embedded/upserted. This is what makes a producer-side race
    // harmless: an event already in the ingest channel when the exclusion /
    // pause landed still can't re-enter the index. Bytes the pre-gate has read
    // are judged by the path they were read from as well.
    let read_excluded = |read: &Preread| gate.is_excluded_rel(&read.rel_path);
    if gate.paused()
        || gate.is_excluded(path, source_root)
        || preread.as_ref().is_some_and(read_excluded)
    {
        return Ok(None);
    }

    // The row stored below names the file that the edit, replace and purge
    // routes later act on, so it may only ever name a file inside the corpus.
    // The path is resolved ONCE, here or in the pre-gate, and everything below
    // uses the bytes and the path that came of it: a link swapped in between
    // cannot separate what was checked from what is indexed.
    //
    // Read. M5: on the blocking pool, so a slow filesystem (NFS, FUSE) doesn't
    // block the runtime thread that's also serving HTTP / SSE. The
    // reconciler can fan out hundreds of these per pass.
    let read = match preread {
        Some(read) => Ok(read),
        None => match crate::paths::canonical_in_root(path, source_root) {
            Ok(Some(canonical)) => read_source(canonical, source_root).await,
            Ok(None) => return Ok(None),
            Err(e) => Err(e),
        },
    };
    // Identity is the source-relative path (stable across content
    // edits); the content hash is kept separately, only for change /
    // retry detection.
    let Preread {
        canonical,
        bytes,
        metadata,
        artifact_id,
        content_hash,
        rel_path,
    } = match read {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // OL ERR1 — ENOENT during ingest is the rename/delete race (the
            // watcher or walk saw the path, the file was gone by read time),
            // i.e. skipped as a delete race, not an ingest failure. Record no
            // error and close any open row a prior binary left for it; the
            // watcher's own delete event / the reconcile delete pass drops
            // the index row. Other io errors still record below.
            if let Err(ce) = storage.clear_errors_for_path(path.to_path_buf()).await {
                tracing::warn!(
                    kb = %kb_name,
                    path = %path.display(),
                    error = %ce,
                    "clearing error rows for a vanished path failed (non-fatal)"
                );
            }
            return Ok(None);
        }
        Err(e) => {
            let _ = record_failure(
                kb_name,
                source_slug,
                storage,
                bus,
                quarantine_dir,
                path,
                "io",
                format!("read failed: {e}"),
                None,
            )
            .await;
            return Err(());
        }
    };

    // Content-hash dedup gate (in-band). `process_ingest_batch`'s PRE-gate
    // already short-circuits the common unchanged-file case before this
    // function is even called (so reconcile no-ops emit nothing); this
    // in-band copy remains the backstop for the paths that reach here
    // anyway — a file the pre-gate could not read, and any future caller
    // that skips the pre-gate. A `watch.modify` for byte-identical
    // content (mtime touch, editor save with no diff, perm change that
    // crossed `ModifyKind::Metadata`) used to fire a full reindex +
    // `artifact.indexed`. The SPA detail view remounts its cross-origin
    // iframe on every such event, losing scroll. Skip parse/embed/
    // upsert/edges/anchor/emit when the new hash matches the cache.
    //
    // v0.16 — gates BOTH `Created` and `Modified`. The cache is
    // pre-populated from lance at indexer startup (see
    // `storage.list_content_hashes` in `run`), so the watcher's
    // initial-walk `watch.create` envelopes for unchanged artifacts no
    // longer trigger a full re-embed on every daemon restart.
    // Rename-as-create is unaffected: artifact_id is path-based, so a
    // renamed file gets a fresh id and the cache misses naturally.
    //
    // `force` bypasses this early return — set by explicit operator reindex
    // routes (kb_post / post). Necessary because cross-artifact link
    // resolution can fail on initial walk (target not yet in storage) and
    // the operator's reindex is the recovery path: parse, edges, anchors,
    // and coderefs must re-run. It does NOT re-embed by itself (perf-04).
    // The hash is always computed above; when it (or the parsed body) matches
    // and the resolved model + dim match the stored vectors, the embed and
    // chunk paths below copy those vectors instead of calling the embedder.
    // `re_embed` is the escape hatch that forces a real embed. The reconciler's walk uses
    // force=false so byte-identical files still short-circuit cheaply on
    // the safety-net pass.
    //
    // Safety for !force: anchor-stale/resolved transitions are a
    // function of `(html bytes, anchor)`, so identical bytes → no
    // transition. Outbound edges are byte-derived too; identical bytes
    // → identical set (once both endpoints have been indexed at least
    // once). The dedup gate also skips the auto-dismiss-on-success path
    // — but a same-hash dedup-skip means the prior index for this
    // (path, hash) already cleared the error rows, so re-running it
    // wouldn't dismiss anything new. See plan
    // `/home/user/.claude/plans/while-i-m-reading-an-jaunty-shannon.md`
    // for the full rationale.
    let (previously_indexed, hash_matches) = {
        let guard = indexed_hashes.lock().unwrap_or_else(|e| e.into_inner());
        let cached = guard.get(artifact_id.as_str());
        (
            cached.is_some(),
            cached.is_some_and(|c| c.content_hash == content_hash),
        )
    };
    if !force && hash_matches {
        return Ok(None);
    }

    // size_kb / mtime / btime come from the file the bytes were read from.
    let size_kb = metadata
        .as_ref()
        .map(|m| (m.len() / 1024) as u32)
        .unwrap_or(0);
    let mtime_unix = metadata.as_ref().and_then(mtime_secs).unwrap_or(0);
    // v0.15 — filesystem birth time. `Metadata::created()` returns Err
    // on filesystems that don't track btime (some network mounts); we
    // store None there so the column round-trips truthfully.
    let created_unix = metadata
        .as_ref()
        .and_then(|m| m.created().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64);

    // X1 — pick the parse pipeline from the resolved extension map, NOT the
    // hardcoded `is_markdown` gate: a config-mapped extension (e.g. `.txt` →
    // Markdown) must render through `extract_markdown`. D1: the map resolves to
    // exactly Html or Markdown, so this stays a two-arm dispatch with no new
    // parser. An unmapped extension (defensive — the ingest gate should have
    // filtered it) falls through to the HTML pipeline, matching the pre-X1
    // `else` branch.
    let use_markdown = matches!(
        extensions.pipeline(path),
        Some(crate::extmap::Pipeline::Markdown)
    );
    // Parsing a long transcript is seconds of CPU, so it runs on the blocking
    // pool; a panic there comes back as an error and is recorded like any
    // other failed parse.
    let parse_path = path.to_path_buf();
    let parsed = tokio::task::spawn_blocking(move || {
        parse_source(bytes, &parse_path, use_markdown, mtime_unix)
    })
    .await
    .map_err(|e| format!("parser failed: {e}"))
    .and_then(|r| r.map_err(|e| format!("not valid utf-8: {e}")));
    let ParsedSource {
        raw,
        html,
        fields,
        session_parse,
    } = match parsed {
        Ok(parsed) => parsed,
        Err(message) => {
            let _ = record_failure(
                kb_name,
                source_slug,
                storage,
                bus,
                quarantine_dir,
                path,
                "parse",
                message,
                Some(content_hash),
            )
            .await;
            if hash_matches {
                // These bytes are stored, so an earlier version could parse
                // them, and no hook will run to count this try. Without the
                // count every reconcile pass would take the document up again.
                let id = artifact_id.as_str().to_string();
                let tries = storage.follow_up_retry(id.clone()).await.unwrap_or(0);
                if tries >= QUARANTINE_THRESHOLD {
                    if let Err(e) = storage.follow_up_forget(id).await {
                        tracing::warn!(kb = %kb_name, path = %path.display(), error = %e, "follow_up_forget failed");
                    }
                }
            }
            return Err(());
        }
    };

    // Quarantine gate (2026-08-21 ci-host incident): before this fix, a doc
    // already quarantined `QUARANTINE_THRESHOLD` times at this exact
    // content_hash still got a fresh doc-level + chunk embed attempt on
    // every hourly reconcile pass forever — the defect that let a 292MB
    // session HTML OOM-loop the embedder hourly (81 quarantine events,
    // RestartCount 198) even though it was quarantined after the first 3
    // failures. Query the SAME (path, content_hash) pair `record_failure`
    // uses so this reads the count it just wrote. `>=` (not `>`) because
    // `record_failure` already quarantines on the failure that makes
    // `retries + 1 >= QUARANTINE_THRESHOLD` true, so by the time the
    // stored count reaches the threshold the file is already quarantined.
    // Skips ONLY the embed passes below — the doc still indexes and is
    // BM25/keyword-searchable (the lance embedding column is nullable by
    // design, kb-core invariant #1). A content edit produces a different
    // content_hash, so the count resets to 0 and the doc gets a fresh
    // embed attempt — no extra state needed. `embed_gated` also travels on
    // `PreparedDoc` to `finish_indexed_doc`, which must skip its normal
    // "successful index clears every open error for this path" step for a
    // gated doc — otherwise that clear would wipe the very row this gate
    // reads, un-gating the doc on the next reconcile pass (see that
    // function's guard for the full rationale).
    let embed_gated = if embedder.is_some() {
        let retries = storage
            .retry_count_for_path_hash(path.to_path_buf(), content_hash.clone())
            .await
            .unwrap_or(0);
        let gated = retries >= QUARANTINE_THRESHOLD;
        if gated {
            bus.emit(
                "index.embed_skipped",
                json!({
                    "run": run_id.as_str(),
                    "kb": kb_name.as_str(),
                    "path": path.to_string_lossy(),
                    "retries": retries,
                }),
            );
            tracing::warn!(
                kb = %kb_name,
                path = %path.to_string_lossy(),
                retries,
                "skipping doc + chunk embed: already quarantined at this content_hash",
            );
        }
        gated
    } else {
        false
    };

    // perf-04 — parse always runs here. When the embed input is unchanged,
    // copy the stored vectors (relocate's preserve-embedding path) and do not
    // call the embedder. That is a force reindex of the same bytes, and also a
    // metadata-only edit: the hash differs, the parsed body does not (a body
    // edit still copies the chunks it did not touch). Re-embedding the latter
    // made N quick salience patches wait for N serial embeds, and recall kept
    // the old salience until the queue drained. The lookup is skipped for a
    // doc the dedup cache does not know, so a cold import pays nothing.
    // `re_embed` skips the copy. A copy does not emit `index.embedding` — that
    // event is the inference signal the TUI sums — and does not record embed
    // latency. Which vectors may be copied: `stored_vectors`.
    let resolved = embedder.map(embedder_identity);
    let stored_model_checked =
        stored_embedding_model_checked(storage, quarantine_dir, artifact_id.as_str()).await;
    // SQ5 — passage chunks (opt-in via `chunked`), with their number before
    // the per-document cap.
    let passages = (chunked && resolved.is_some()).then(|| passage_chunks(&fields));
    let mut stored = match resolved {
        Some((model, dim)) => {
            stored_vectors(
                storage,
                &artifact_id,
                &ReuseInputs {
                    body: &fields.body,
                    chunks: passages.as_ref().map(|(chunks, _)| chunks.as_slice()),
                    model,
                    dim,
                    re_embed,
                    same_bytes: hash_matches,
                    previously_indexed,
                    stored_model: stored_model_checked.as_ref().and_then(|m| m.as_deref()),
                },
            )
            .await
        }
        None => StoredVectors::default(),
    };
    let all_stored = stored.doc.is_some() && stored.chunk_misses.is_empty();
    if embed_gated && !all_stored {
        // Something is left to embed and this document may not be: store no
        // vector at all, as for a quarantined document without a stored row.
        stored = StoredVectors::default();
    }
    if all_stored {
        tracing::debug!(
            kb = %kb_name,
            path = %path.to_string_lossy(),
            "reusing stored doc+chunk embeddings (embed input, model, dim match)"
        );
    }

    // Embed (slow path: ~170 ms per doc on Kaby Lake per spike-fastembed).
    // P4 — the embed is a blocking IPC round-trip to the kb-embedder
    // subprocess; running it on `spawn_blocking` keeps this tokio worker
    // responsive instead of parking it for ~170 ms. We emit the
    // `index.embedding` event up front under a brief lock just to read the
    // (stable, per-kb) model_name, then do the embed on a blocking thread —
    // splitting the two can't mismatch model_name vs the result because the
    // model never changes for a given embedder.
    let embedding = if let Some(doc_vec) = stored.doc.take() {
        Some(doc_vec)
    } else if embed_gated {
        None
    } else if let Some(emb) = embedder {
        let model = {
            let model = embedder_identity(emb).0;
            bus.emit(
                "index.embedding",
                json!({
                    "run": run_id.as_str(),
                    "kb": kb_name.as_str(),
                    "path": path.to_string_lossy(),
                    "model": model,
                    // N9: body byte count for the about-to-embed text.
                    // The TUI sums these into a fleet bytes-embedded
                    // counter on TRAFFIC; small payload addition with
                    // no breaking schema change (consumers reading
                    // index.embedding ignore unknown fields).
                    "bytes": fields.body.len() as u64,
                }),
            );
            model
        };
        // Query-priority lane: yield the shared embedder to any query waiting
        // on this model before taking it for the doc vector (2026-07 tail-
        // latency fix; see crate::embed::QueryLaneGuard).
        yield_to_pending_queries(model).await;
        let emb = Arc::clone(emb);
        // Only what the model is given: a body can be megabytes.
        let embed_body = cap_embed_input(&fields.body).to_string();
        // TM-track — index-side embed latency (distinct from the query-side
        // `search.embed_ms` in kb-server). Recorded regardless of outcome; a
        // failed embed still consumed time.
        let embed_started = Instant::now();
        let result = tokio::task::spawn_blocking(move || {
            let mut guard = emb.lock().unwrap_or_else(|e| e.into_inner());
            guard.embed_one(&embed_body)
        })
        .await;
        metrics.observe_embed_index(embed_started.elapsed().as_millis() as u64, 1);
        match result {
            Ok(Ok(v)) => Some(v),
            Ok(Err(e)) => {
                let _ = record_failure(
                    kb_name,
                    source_slug,
                    storage,
                    bus,
                    quarantine_dir,
                    path,
                    "embed",
                    format!("embed failed: {e}"),
                    Some(content_hash),
                )
                .await;
                return Err(());
            }
            Err(join_err) => {
                let _ = record_failure(
                    kb_name,
                    source_slug,
                    storage,
                    bus,
                    quarantine_dir,
                    path,
                    "embed",
                    format!("embed task panicked: {join_err}"),
                    Some(content_hash),
                )
                .await;
                return Err(());
            }
        }
    } else {
        None
    };

    // SQ5 — passage chunks (opt-in via `chunked`). Embed each chunk so
    // semantic search sees the whole document, not just the first ~400
    // words. Best-effort: a chunk-embed failure logs + skips, and search
    // falls back to the doc-level vector arm. Built here while the
    // embedder is hot; the doc-level embedding above is kept regardless
    // (atlas reads it). Gated by the SAME `embed_gated` computed above the
    // doc-level embed — an already-quarantined doc skips this pass too. Only
    // the chunks without a stored vector are embedded.
    let chunk_docs: Vec<crate::storage::schema::ChunkDoc> = match (passages, embedder) {
        (Some((chunks, total_chunks)), Some(emb)) if !embed_gated || all_stored => {
            if total_chunks > MAX_CHUNKS_PER_DOC && !all_stored {
                bus.emit(
                    "index.chunks_capped",
                    json!({
                        "run": run_id.as_str(),
                        "kb": kb_name.as_str(),
                        "path": path.to_string_lossy(),
                        "total": total_chunks,
                        "kept": MAX_CHUNKS_PER_DOC,
                    }),
                );
                tracing::warn!(
                    kb = %kb_name,
                    path = %path.to_string_lossy(),
                    total = total_chunks,
                    kept = MAX_CHUNKS_PER_DOC,
                    "chunk list exceeds MAX_CHUNKS_PER_DOC; truncated to the first N chunks (chunk-0 kept)",
                );
            }
            let model = embedder_identity(emb).0;
            let mut vectors = stored.chunks;
            let mut embed_ok = true;
            // Query-priority lane: embed the chunk vectors in small
            // mini-batches, yielding the shared embedder between them
            // whenever a latency-sensitive query is waiting on the same
            // model. A single embed_batch over ALL chunks would hold the
            // mutex for the whole document — the reindex-vs-query
            // contention behind the 2026-07-03 recall stalls. A query now
            // waits at most one mini-batch (crate::embed::QueryLaneGuard +
            // INDEX_EMBED_MINI_BATCH).
            for mini in stored
                .chunk_misses
                .chunks(crate::embed::INDEX_EMBED_MINI_BATCH)
            {
                yield_to_pending_queries(model).await;
                let emb = Arc::clone(emb);
                let mini_texts: Vec<String> =
                    mini.iter().map(|&at| chunks[at].text.clone()).collect();
                let embedded = tokio::task::spawn_blocking(move || {
                    let mut guard = emb.lock().unwrap_or_else(|e| e.into_inner());
                    guard.embed_batch(&mini_texts)
                })
                .await;
                match embedded {
                    Ok(Ok(vecs)) if vecs.len() == mini.len() => {
                        vectors.extend(mini.iter().map(|&at| chunks[at].idx).zip(vecs));
                    }
                    _ => {
                        embed_ok = false;
                        break;
                    }
                }
            }
            if embed_ok {
                chunks
                    .into_iter()
                    .map(|c| crate::storage::schema::ChunkDoc {
                        chunk_id: format!("{}#{}", artifact_id.as_str(), c.idx),
                        doc_id: artifact_id.as_str().to_string(),
                        chunk_idx: c.idx,
                        embedding: vectors.remove(&c.idx),
                        text: c.text,
                    })
                    .collect()
            } else {
                tracing::warn!(
                    kb = %kb_name,
                    path = %path.to_string_lossy(),
                    "chunk embed failed; skipping chunks (doc-vector search unaffected)"
                );
                Vec::new()
            }
        }
        _ => Vec::new(),
    };

    let doc = Doc {
        id: artifact_id.as_str().to_string(),
        // Store the CANONICAL absolute path so a symlinked source root
        // (WSL/bind mounts) doesn't desync from
        // reconcile's canonical-root delete pass or `get_by_source_path`.
        // IDs are unaffected (derived from the source-relative path).
        path: canonical.to_string_lossy().to_string(),
        title: fields.title.or(fields.h1).unwrap_or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("untitled")
                .to_string()
        }),
        body: fields.body,
        headings: fields.headings,
        code: fields.code,
        prompt: fields.prompt,
        body_text_excerpt: fields.body_text_excerpt,
        embedding,
        kb_category: fields.kb_category,
        kb_status: fields.kb_status,
        kb_severity: fields.kb_severity,
        kb_salience: fields.kb_salience,
        kb_decay: fields.kb_decay,
        kb_supersedes: fields.kb_supersedes,
        kb_session: fields.kb_session,
        kb_summary: fields.kb_summary,
        kb_memory_type: fields.kb_memory_type,
        kb_source: fields.kb_source,
        kb_author: fields.kb_author,
        kb_source_kb: fields.kb_source_kb,
        kb_source_artifact: fields.kb_source_artifact,
        kb_source_anchor: fields.kb_source_anchor,
        prompt_size_bytes: fields.prompt_size_bytes,
        size_kb,
        js_loc: fields.js_loc.as_str().to_string(),
        css_loc: fields.css_loc.as_str().to_string(),
        svg_count: fields.svg_count,
        has_svg: fields.svg_count > 0,
        has_form: fields.has_form,
        has_canvas: fields.has_canvas,
        has_animation: fields.has_animation,
        has_details: fields.has_details,
        has_script: fields.has_script,
        has_drag: fields.has_drag,
        has_math: fields.has_math,
        mtime_unix,
        indexed_at_unix: unix_now(),
        // RA3 — a `kb-created` meta (memories) wins over filesystem btime, so a
        // memory's creation time (its decay basis) survives reindex. Non-memory
        // artifacts have no such meta and keep btime.
        created_unix: fields.kb_created.or(created_unix),
        table_count: fields.table_count,
        code_block_count: fields.code_block_count,
        word_count: fields.word_count,
        longread: fields.longread,
        tags_csv: {
            // v0.6 T1 — explicit `<meta name="kb-tags">` wins; fall back
            // to the path-derived heuristic so every artifact gets at
            // least one tag in the gallery without requiring authors
            // to retag their existing files.
            let mut t = fields.tags.clone();
            if t.is_empty() {
                t = crate::parser::path_derived_tags(&path.to_string_lossy());
            }
            t.join(",")
        },
        // v0.16 — persisted so the next daemon start can populate the
        // dedup cache from lance and skip embedding unchanged artifacts.
        content_hash: Some(content_hash.clone()),
        // N-track — task-list progress for the notes views; 0/0 for
        // artifacts without GFM task lists.
        task_done: Some(fields.task_done),
        task_total: Some(fields.task_total),
    };

    // GC-B7 — no storage write here anymore: `doc` + everything the finish
    // phase needs travels back to `process_ingest_batch` inside a
    // `PreparedDoc`, which batches the ACTUAL upsert across the whole
    // drained group (`flush_prepared_batch`). X2's snapshot-before-move
    // rationale still applies — these are captured from `doc` before it's
    // handed off, exactly as they were captured before the old singular
    // `upsert_doc` call.
    let enrich_category: Option<String> = doc.kb_category.clone();
    let enrich_mtime_unix = doc.mtime_unix;
    let seed_global = fields.kb_global;
    let seed_linked_kbs = fields.kb_linked_kbs.clone();
    let embedding_model = doc
        .embedding
        .as_ref()
        .and_then(|_| resolved.map(|(model, _)| model.to_string()));

    Ok(Some(PreparedDoc {
        path: path.to_path_buf(),
        run_id: run_id.clone(),
        started: Instant::now(),
        change_kind,
        artifact_id,
        content_hash,
        rel_path,
        html,
        raw,
        session_parse,
        doc,
        chunk_docs,
        enrich_category,
        enrich_mtime_unix,
        seed_global,
        seed_linked_kbs,
        embed_gated,
        embedding_model,
        stored_embedding_model: stored_model_checked,
        retried: false,
        failed_steps: Vec::new(),
    }))
}

/// GC-B7 — phase 2 of the (former `index_file`) pipeline, run AFTER the
/// doc's row already exists in Lance (batched or singular — the caller
/// doesn't distinguish): enrichment hooks, anchor re-resolution, the
/// `artifact.indexed` event, and the dedup-cache insert. Ends in the same
/// `finish_run_tail(ok=true)` every other exit path uses.
///
/// Running it again for the same bytes gives the same rows, because a stop can
/// come anywhere in it. When every step is done, the document's
/// `index_follow_ups` row goes with the run row. When one failed, the row stays
/// for the next reconcile pass, and after [`FOLLOW_UP_RETRIES`] of those the
/// document is given up on.
#[allow(clippy::too_many_arguments)]
async fn finish_indexed_doc(
    p: PreparedDoc,
    kb_name: &KbName,
    source_slug: &SourceSlug,
    source_root: &Path,
    storage: &StorageHandle,
    bus: &EventBus,
    quarantine_dir: &Path,
    review_dir: Option<&Path>,
    indexed_hashes: DedupCache,
    artifact_host_suffix: &str,
    versions_mode: crate::vcs::VersionsMode,
    metrics: &crate::metrics::PipelineMetrics,
    link_names: &LinkNames,
) {
    let PreparedDoc {
        path,
        run_id,
        started,
        change_kind,
        artifact_id,
        content_hash,
        rel_path,
        html,
        raw,
        session_parse,
        doc: _doc,
        chunk_docs: _,
        enrich_category,
        enrich_mtime_unix,
        seed_global,
        seed_linked_kbs,
        embed_gated,
        embedding_model: _,
        stored_embedding_model: _,
        retried,
        mut failed_steps,
    } = p;
    let path = path.as_path();
    // Another try is counted before it is made, so that work which stops the
    // daemon every time comes to an end too.
    let retries = if retried {
        match storage
            .follow_up_retry(artifact_id.as_str().to_string())
            .await
        {
            Ok(retries) => retries,
            Err(e) => {
                tracing::warn!(kb = %kb_name, path = %path.display(), error = %e, "follow_up_retry failed");
                0
            }
        }
    } else {
        0
    };
    let is_memory_session =
        enrich_category.as_deref() == Some(crate::sessions::MEMORY_SESSION_CATEGORY);

    // v0.33 X2 — stable first-indexed timestamp (sqlite `doc_first_seen`).
    // INSERT OR IGNORE so reindex never rewrites it. Only on the full
    // success tail (this function) — never on the hot dedup-skip path.
    {
        let ts = chrono::Utc::now().timestamp();
        if let Err(e) = storage
            .first_seen_insert_ignore(artifact_id.as_str().to_string(), ts)
            .await
        {
            tracing::warn!(
                kb = %kb_name,
                artifact_id = %artifact_id.as_str(),
                error = %e,
                "first_seen_insert_ignore failed (non-fatal)"
            );
            failed_steps.push(format!("first_seen_insert_ignore: {e}"));
        }
    }

    // Success: dismiss every open error row for this path. Pre-fix the
    // call was `clear_errors_for_path_hash(new_hash)` — it only cleared
    // rows for *other* hashes (i.e. the file content had to change for
    // the slate to be wiped). That left a stale-error footprint when a
    // failure was environmental (e.g. a lance OOM that fixed itself
    // after a config bump): the bytes were the same, so the old rows
    // lingered in the Errors tab even though the indexer was happily
    // re-indexing the file every reconcile. Successful indexing is
    // itself the proof that no open error applies — clear them all.
    //
    // The row is stored by now, so this runs BEFORE the enrichment below: what
    // a hook records there (a failed edge write) is news of this pass and must
    // stay open.
    //
    // 2026-08-21 ci-host incident hotfix: EXCEPT when this doc's embed was
    // quarantine-gated (`embed_gated`, `prepare_doc`). A gated doc still
    // reaches this success tail (it indexes fine — BM25/keyword-searchable),
    // so without this guard the auto-dismiss above would clear the very
    // error row the gate reads on the NEXT reconcile pass — un-gating the
    // doc, letting it take a real (OOM-repeating) embed attempt again, and
    // reproducing the original infinite loop through a side door. A gated
    // pass proves nothing about whether the failure condition is gone (the
    // embed was never attempted), so the row must survive untouched until a
    // genuine content change gives the doc a fresh content_hash.
    if !embed_gated {
        match storage.clear_errors_for_path(path.to_path_buf()).await {
            Ok(n) if n > 0 => {
                bus.emit(
                    "error.dismissed",
                    json!({
                        "kb": kb_name.as_str(),
                        "path": path.to_string_lossy(),
                        "count": n,
                        "reason": "auto-cleared on successful index",
                    }),
                );
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(
                kb = %kb_name,
                path = %path.display(),
                error = %e,
                "clear_errors_for_path failed (non-fatal)"
            ),
        }
    }

    // X2 — post-upsert enrichment. The three enrichers (session capture,
    // memory-link seed, edge recording) are now EnrichmentHook impls
    // (crate::enrich) run in registration order. An `Err` is a read or write
    // that failed: it never stops the hooks after it, and it keeps the
    // document's follow-up work open.
    // The next sessions-shaped feature is one new impl + one `default_hooks`
    // line instead of another inline branch here. Writes go through the
    // StorageHandle (single-writer-per-kb).
    //
    // A capture's transcript is interpreted ONCE, off the async workers, and
    // lent to the recall ledger and to the comment anchors below.
    let session_view = if is_memory_session {
        match crate::enrich::interpret_capture(Arc::clone(&html)).await {
            Ok(view) => Some(view),
            Err(message) => {
                // No content hash: the document itself is indexed, so this
                // must not count towards quarantine.
                let _ = record_failure(
                    kb_name,
                    source_slug,
                    storage,
                    bus,
                    quarantine_dir,
                    path,
                    "parse",
                    message,
                    None,
                )
                .await;
                None
            }
        }
    } else {
        None
    };
    let html = html.as_str();
    let raw = raw.as_str();
    {
        let enrich_ctx = crate::enrich::EnrichCtx {
            kb_name,
            source_slug,
            storage,
            bus,
            quarantine_dir,
            source_root,
            path,
            artifact_id: &artifact_id,
            rel_path: rel_path.as_str(),
            html,
            artifact_host_suffix,
            kb_category: enrich_category.as_deref(),
            mtime_unix: enrich_mtime_unix,
            // DCB W1.A (R4) — ONE wall-clock read per doc-finish, threaded
            // down so no hook reaches for a live clock itself.
            now_unix: now_unix(),
            seed_global,
            seed_linked_kbs: seed_linked_kbs.as_slice(),
            content_hash: content_hash.as_str(),
            raw_source: raw,
            versions_mode,
            session_parse: session_parse.as_ref(),
            session_view: session_view.as_ref(),
            link_names: Some(link_names),
        };
        for hook in crate::enrich::default_hooks() {
            if !hook.interested(&enrich_ctx) {
                continue;
            }
            if let Err(e) = hook.enrich(&enrich_ctx).await {
                tracing::warn!(
                    kb = %kb_name,
                    hook = hook.name(),
                    path = %path.display(),
                    error = %e,
                    "enrichment hook failed; it is tried again",
                );
                failed_steps.push(format!("{}: {e}", hook.name()));
            }
        }
    }

    // v0.3 G2 + v0.5 P4 — re-resolve open comment anchors against the
    // new HTML. Two events fire at the kb_core::review::Resolution
    // transitions, both keyed on the stale set in `.anchors-stale.json`:
    //   - missing → Stale  → insert key + emit `comment.anchor_stale`
    //   - Stale → Exact/Fuzzy → remove key + emit `comment.anchor_resolved`
    //   - missing → Exact/Fuzzy → no event (steady state)
    //   - Stale → Stale         → no event (already flagged)
    // Tests pass `review_dir = None` to skip the disk read entirely.
    if let Some(dir) = review_dir {
        // v0.7.1 H2 — migrate a pre-v0.7 review file (keyed on the old
        // content-hash id) to the path-based id, so comments authored
        // before the v0.7 id change keep loading. Fires only when the
        // artifact's current bytes still hash to the legacy stem; a
        // no-op otherwise, and idempotent once migrated.
        if let Err(e) = crate::review::migrate_legacy_id(dir, artifact_id.as_str(), &content_hash) {
            tracing::warn!(
                kb = %kb_name, path = %path.display(), error = %e,
                "failed to migrate legacy review file id"
            );
        }
        let review_path = dir.join(format!("{}.json", artifact_id.as_str()));
        if let Ok(Some(file)) = crate::review::load(&review_path) {
            let sidecar = crate::anchors::sidecar_path(dir);
            let stale_before = crate::anchors::load(&sidecar);
            // What this pass found, written in one go after the loop: the
            // comments that went stale, and those that resolve again.
            let mut went_stale = Vec::new();
            let mut resolved = Vec::new();
            // ONE parse of the html shared across every open comment's
            // re-resolution (the `_with` variant fills the slot on the first
            // DOM-needing anchor; File anchors never parse). `scraper::Html`
            // is !Send but this loop has no `.await`, and the slot drops at
            // the end of the enclosing `if let` block before any does.
            let mut anchor_dom: Option<crate::review::AnchorDom> = None;
            // M2 / memo R2 — the SAME sharing trick, for `memory-session`
            // captures: the `SessionView` built above is reused across every
            // comment on this document, so a review thread doesn't re-run the
            // whole session-view/1 engine per comment. `is_memory_session`
            // gates the WHOLE resolution rule per doc (indexer.rs's
            // `enrich_category` is the same value the enrich hooks already
            // gate on) — see `sessions::view::resolve_capture_anchor` for
            // why the raw-HTML resolver can never find a `t-<uuid12>`/
            // `#ses-outcome` id or rendered prose in the escaped `<pre>`
            // bytes it parses.
            for comment in file.comments.iter().filter(|c| c.is_open()) {
                let key = (artifact_id.as_str().to_string(), comment.id.clone());
                let resolution = match (is_memory_session, &session_view) {
                    (true, Some(view)) => {
                        crate::sessions::view::resolve_capture_anchor(view, html, &comment.anchor)
                    }
                    // The transcript could not be interpreted, so nothing is
                    // known about the anchor: its state stays as it was.
                    (true, None) => continue,
                    (false, _) => crate::review::fuzzy_resolve_anchor_with(
                        &mut anchor_dom,
                        html,
                        &comment.anchor,
                    ),
                };
                let was_stale = stale_before.contains_key(&key);
                match (&resolution, was_stale) {
                    (crate::review::Resolution::Stale, false) => {
                        // #4 — kind = anchor scope (file/chapter/section/
                        // selection); score = 0 for now (Resolution::Stale
                        // is a unit variant so the resolver doesn't yet
                        // report the best-tried similarity). The sidecar
                        // schema (v3) is ready to round-trip a richer
                        // value when the resolver grows that signal.
                        let kind = comment.anchor.scope_name().to_string();
                        let meta = crate::anchors::StaleAnchorEntry {
                            anchor_kind: kind.clone(),
                            fuzzy_score: 0.0,
                        };
                        went_stale.push((key, meta));
                        // v0.44 P2 (A2-6) — a PRIVATE note's staleness is
                        // recorded in the sidecar (operator-readable, a
                        // sanctioned non-filter) but NEVER published on the
                        // live bus: `kb push` hands every frame to an agent
                        // as "comment c_… on artifact …", which would give
                        // it the note's id and the moment it went stale.
                        if !comment.is_private() {
                            bus.emit(
                                "comment.anchor_stale",
                                json!({
                                    "kb": kb_name.as_str(),
                                    "artifact_id": artifact_id.as_str(),
                                    "comment_id": comment.id,
                                    "anchor_kind": kind,
                                    "fuzzy_score": 0.0,
                                    // Track U — carry the source-relative path
                                    // so the SPA's stale-anchors dashboard can
                                    // build the `/a/<kb>/<path>` deep-link from
                                    // a live event (not just the cold load).
                                    "source_relative": rel_path.as_str(),
                                }),
                            );
                        }
                    }
                    (crate::review::Resolution::Stale, true) => {
                        // Already flagged stale on a prior reindex; no
                        // event (the SPA already painted the badge).
                    }
                    (
                        crate::review::Resolution::Exact(_)
                        | crate::review::Resolution::Fuzzy(_, _),
                        true,
                    ) => {
                        resolved.push(key);
                        let score = match &resolution {
                            crate::review::Resolution::Fuzzy(_, s) => Some(*s),
                            _ => None,
                        };
                        // v0.44 P2 (A2-6) — same rule as `anchor_stale` above.
                        if !comment.is_private() {
                            bus.emit(
                                "comment.anchor_resolved",
                                json!({
                                    "kb": kb_name.as_str(),
                                    "artifact_id": artifact_id.as_str(),
                                    "comment_id": comment.id,
                                    "score": score,
                                }),
                            );
                        }
                    }
                    _ => {}
                }
            }
            // `retain_open` also drops rows no open comment owns (deleted or
            // resolved behind this pass's back). A review file that vanished
            // meanwhile means that a move or a delete took the comments: a row
            // added now would stay under an id nobody has.
            let saved = crate::anchors::update(&sidecar, |stale| {
                let mut changed = crate::anchors::retain_open(stale, artifact_id.as_str(), &file);
                for key in &resolved {
                    changed |= stale.remove(key).is_some();
                }
                if !went_stale.is_empty() && review_path.exists() {
                    stale.extend(went_stale);
                    changed = true;
                }
                changed
            });
            if let Err(e) = saved {
                tracing::warn!(
                    kb = %kb_name,
                    error = %e,
                    "failed to persist anchor-stale sidecar"
                );
            }
        }
    }

    bus.emit(
        "artifact.indexed",
        json!({
            "artifact_id": artifact_id.as_str(),
            "kb": kb_name.as_str(),
            "path": path.to_string_lossy(),
            "hash": content_hash.clone(),
            "mtime": enrich_mtime_unix,
            "change_kind": change_kind,
        }),
    );

    // Populate the dedup cache. Done at the success tail so a failed
    // parse/embed/upsert/edges path doesn't poison the cache — the next
    // event for this artifact retries cleanly through the full pipeline.
    // v0.24 SC1 — the entry carries the mtime that was just committed
    // (`doc.mtime_unix`, snapshotted as `enrich_mtime_unix`), so a later
    // duplicate emission of this unchanged file compares disk == stored
    // and skips the mtime heal entirely.
    indexed_hashes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(
            artifact_id.as_str().to_string(),
            IndexedMeta {
                content_hash: content_hash.clone(),
                mtime_unix: Some(enrich_mtime_unix),
            },
        );

    let done = failed_steps.is_empty();
    if !done {
        let id = artifact_id.as_str();
        if retries >= FOLLOW_UP_RETRIES {
            give_up_follow_up(
                kb_name,
                source_slug,
                storage,
                bus,
                quarantine_dir,
                path,
                id,
                &content_hash,
                &failed_steps.join("; "),
            )
            .await;
        } else if let Err(e) = storage.follow_up_defer(id.to_string()).await {
            // The next start takes it up.
            tracing::warn!(kb = %kb_name, path = %path.display(), error = %e, "follow_up_defer failed");
        }
    }
    finish_run_tail(
        bus,
        storage,
        kb_name,
        metrics,
        &run_id,
        path,
        started,
        true,
        done.then_some(&artifact_id),
    )
    .await;
}

// X2 — `pub(crate)` so the edge-record EnrichmentHook (crate::enrich) can
// surface an edge-write failure to the Errors tab exactly as the inline
// block did before the refactor.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn record_failure(
    kb_name: &KbName,
    source_slug: &SourceSlug,
    storage: &StorageHandle,
    bus: &EventBus,
    quarantine_dir: &Path,
    path: &Path,
    kind: &str,
    message: String,
    content_hash: Option<String>,
) -> Result<(), String> {
    let _id = storage
        .record_error(
            kind.to_string(),
            source_slug.clone(),
            path.to_path_buf(),
            message.clone(),
            content_hash.clone(),
            unix_now(),
        )
        .await
        .map_err(|e| format!("record_error: {e}"))?;

    bus.emit(
        "error",
        json!({
            "id": _id.as_str(),
            "kind": kind,
            "kb": kb_name.as_str(),
            "path": path.to_string_lossy(),
            "msg": message,
        }),
    );

    // Quarantine if retry_count crosses the threshold (only meaningful
    // when content_hash is set — IO errors without hash don't accumulate).
    if let Some(hash) = content_hash {
        let retries = storage
            .retry_count_for_path_hash(path.to_path_buf(), hash)
            .await
            .unwrap_or(0);
        if retries + 1 >= QUARANTINE_THRESHOLD {
            quarantine(quarantine_dir, path, &message);
        }
    }

    Err(message)
}

#[allow(clippy::too_many_arguments)]
async fn process_delete(
    kb_name: &KbName,
    source_slug: &SourceSlug,
    source_root: &Path,
    storage: &StorageHandle,
    bus: &EventBus,
    path: &Path,
    indexed_hashes: DedupCache,
    review_dir: Option<&Path>,
    review_lock: Option<&tokio::sync::Mutex<()>>,
    // X1 — when set (reconcile's exclusion-shaped delete for a de-mapped file
    // still on disk), keep the `.review` sidecar + reading history; the index
    // row still goes. `false` (a genuine delete) runs the Full cascade.
    keep_user_data: bool,
    seen_on: Option<&RootDevice>,
) {
    process_delete_inner(
        kb_name,
        source_slug,
        source_root,
        storage,
        bus,
        path,
        indexed_hashes,
        review_dir,
        review_lock,
        keep_user_data,
        seen_on,
        Some(crate::relocate::shared_pending()),
    )
    .await;
}

/// F3a test hook — same as the indexer delete path, with an injectable
/// pending-moves guard.
#[allow(clippy::too_many_arguments)]
pub async fn process_delete_for_test(
    kb_name: &KbName,
    source_slug: &SourceSlug,
    source_root: &Path,
    storage: &StorageHandle,
    bus: &EventBus,
    path: &Path,
    indexed_hashes: Arc<Mutex<HashMap<String, IndexedMeta>>>,
    review_dir: Option<&Path>,
    review_lock: Option<&tokio::sync::Mutex<()>>,
    keep_user_data: bool,
    pending: Option<Arc<crate::relocate::PendingMoves>>,
) {
    process_delete_inner(
        kb_name,
        source_slug,
        source_root,
        storage,
        bus,
        path,
        indexed_hashes,
        review_dir,
        review_lock,
        keep_user_data,
        None,
        pending,
    )
    .await;
}

/// One entry in the shared [`DedupCache`]: content hash + stored mtime.
///
/// Public so relocate (and its tests) can seed / rekey the real cache type
/// rather than a parallel id→hash map. Content bytes are unchanged by a
/// rename and rename(2) preserves mtime on Linux, so both fields stay valid
/// across a relocate rekey.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedMeta {
    pub content_hash: String,
    pub mtime_unix: Option<i64>,
}

#[allow(clippy::too_many_arguments)]
async fn process_delete_inner(
    kb_name: &KbName,
    source_slug: &SourceSlug,
    source_root: &Path,
    storage: &StorageHandle,
    bus: &EventBus,
    path: &Path,
    indexed_hashes: DedupCache,
    review_dir: Option<&Path>,
    review_lock: Option<&tokio::sync::Mutex<()>>,
    // X1 — when set (reconcile's exclusion-shaped delete for a de-mapped file
    // still on disk), keep the `.review` sidecar + reading history; the index
    // row still goes. `false` (a genuine delete) runs the Full cascade.
    keep_user_data: bool,
    // See [`WatchWork::seen_on`].
    seen_on: Option<&RootDevice>,
    pending_moves: Option<Arc<crate::relocate::PendingMoves>>,
) {
    // Match the CANONICAL path `index_file` stored (invariant #24): on a
    // symlinked source root the raw event path won't equal the stored row.
    // The file usually still exists for watcher events (canonicalises
    // cleanly); reconcile already emits canonical paths, and a genuinely
    // vanished file falls back to its raw form unchanged.
    let del_path = crate::paths::canonical_abs(path);
    // v0.7.1 P2 — derive the stable path-based id up front (pure — it doesn't
    // need the file to exist). The file is gone, but its path string is
    // intact, so `doc_rel_path`'s raw-prefix fallback still derives the right
    // rel path. Mirrors `index_file`'s id derivation. R2 needs the id BEFORE
    // the delete now (the sqlite cascade keys on it).
    let rel_path = crate::paths::doc_rel_path(&path.to_string_lossy(), source_root);
    let artifact_id = if rel_path.is_empty() {
        ArtifactId::from_path(&path.to_string_lossy())
    } else {
        ArtifactId::from_path(&rel_path)
    };

    // F3a — relocate race guard (in-memory pending + durable moves table).
    // A Debounced Deleted for the old path of a just-renamed artifact must
    // NOT cascade the migrated state. Checked before the try_exists recreate
    // gate so a completed rename (old path gone) is still suppressed.
    // A delete that keeps the comments cannot harm them, and suppressing it
    // would leave a row that a later pass deletes with its comments.
    if !keep_user_data
        && crate::relocate::should_suppress_delete(
            storage,
            pending_moves.as_deref(),
            path,
            source_root,
        )
        .await
    {
        tracing::info!(
            kb = %kb_name,
            path = %path.display(),
            artifact = %artifact_id.as_str(),
            "delete event suppressed: path is a pending/recent relocate source",
        );
        return;
    }

    // W0.8 — a Full cascade destroys the `.review` sidecar + attachments +
    // reading history (invariant #6), so it must never fire on a signal that
    // only LOOKS like a deletion. `keep_user_data=false` covers two shapes
    // that share no marker distinguishing them: reconcile's walk-confirmed
    // "the file is truly gone" delete, AND every live-watcher `Deleted` event
    // — including the Remove(+Create) pair `notify`/`notify-debouncer-full`
    // synthesizes for an atomic temp-file+rename replace, or for a burst of
    // rapid saves that changes the path's underlying file identity within one
    // debounce window. Root cause of the 2026-07-15 (13 Edit-tool saves to
    // corpus-a/dogfood-test-plan-2026-07.html) and 2026-07-17 (burst
    // edits + a `just ship` corpus rebuild on research/read-first-ide.html,
    // 7 resolved threads lost) incidents: this Deleted item can sit behind a
    // backlog on the back-pressured ingest channel (invariant #17) before
    // `process_delete` actually runs it, and by then the file is back — yet
    // the pre-fix code ran the Full cascade unconditionally on the EVENT
    // TYPE alone, never re-checking reality. Reconcile's own delete pass
    // already re-stats right before deciding Full vs KeepUserData
    // (`path.try_exists()` in `reconcile`); mirror that discipline HERE, at
    // the point of action, so it covers both origins: if the source exists
    // again by the time we're about to act, this was a transient churn, not
    // a real delete — skip the cascade entirely (no lance drop, no sidecar
    // touch, no `artifact.removed`) and let the trailing Created/Modified
    // event (already queued, or on its way) re-affirm the still-live row.
    // `try_exists` failing (e.g. a permission race) errs toward "still
    // there" — never destroy user data on an ambiguous stat.
    if !keep_user_data && path.try_exists().unwrap_or(true) {
        tracing::info!(
            kb = %kb_name,
            path = %path.display(),
            artifact = %artifact_id.as_str(),
            "delete event raced a recreate — source file exists again; \
             skipping the cascade so the review sidecar survives",
        );
        return;
    }

    // With the root gone or replaced (an empty mount point, a renamed root
    // whose watch keeps reporting the old paths) every path under it is
    // missing, so this says nothing about the one file. The next reconcile
    // pass decides. An empty root is fine if it is still the same directory:
    // the last file of a corpus can be deleted.
    if !keep_user_data
        && (seen_on.is_some_and(RootDevice::moved)
            || (!source_root.as_os_str().is_empty() && !root_is_readable(source_root).await))
    {
        tracing::info!(
            kb = %kb_name,
            path = %path.display(),
            artifact = %artifact_id.as_str(),
            "delete event ignored: the source root is missing, replaced or cannot be read",
        );
        return;
    }

    // Comments without a document were kept on purpose: the file was renamed to
    // a name that is not indexed, or over a document with comments of its own.
    // A second delete for the same path, for example from a reconcile pass that
    // ran meanwhile, must not take them.
    if !keep_user_data {
        let cached = indexed_hashes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(artifact_id.as_str());
        if !cached
            && matches!(
                storage.get_by_id(artifact_id.as_str().to_string()).await,
                Ok(None)
            )
        {
            return;
        }
    }

    // R2 — ONE systematic cascade replaces the pre-R2 ad-hoc sequence
    // (lance-by-path, then best-effort sessions/snapshots/memory_links). A
    // lance failure is a hard delete failure (record + return, exactly as
    // before, so `artifact.removed` doesn't fire on a row that's still there);
    // the sqlite dependents go atomically and the `.review` sidecar +
    // attachments are reaped under the comment lock.
    let mode = if keep_user_data {
        crate::cascade::CascadeMode::KeepUserData
    } else {
        crate::cascade::CascadeMode::Full
    };
    let report = match crate::cascade::delete_artifact(
        storage,
        &artifact_id,
        &del_path,
        mode,
        review_dir,
        review_lock,
    )
    .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(kb = %kb_name, path = %path.display(), error = %e, "delete failed");
            let _ = storage
                .record_error(
                    "storage".into(),
                    source_slug.clone(),
                    path.to_path_buf(),
                    format!("delete: {e}"),
                    None,
                    unix_now(),
                )
                .await;
            return;
        }
    };
    // Invalidate the content-hash dedup cache for this id. Removing the
    // entry is what makes a delete-then-recreate-with-same-bytes pair
    // re-index: since v0.16 the dedup gate applies to BOTH Created and
    // Modified, so without this removal the recreate's hash would match the
    // cached value and the gate would (wrongly) short-circuit it.
    indexed_hashes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(artifact_id.as_str());
    bus.emit(
        "artifact.removed",
        json!({
            "artifact_id": artifact_id.as_str(),
            "kb": kb_name.as_str(),
            "path": path.to_string_lossy(),
        }),
    );
    // v0.14 S2 — the cascade dropped any matching sessions enrichment row; fire
    // `session.deleted` only when it actually removed one (preserves the
    // pre-R2 SSE, which only emitted for real memory-session artifacts).
    if report.sessions_removed > 0 {
        bus.emit(
            "session.deleted",
            json!({
                "kb": kb_name.as_str(),
                "artifact_id": artifact_id.as_str(),
            }),
        );
    }
    // R2 — the cascade deliberately does NOT prune this artifact's reading-list
    // entries: they survive and render as tombstones (derived at read time from
    // the now-missing lance doc), and the SPA already learns of the deletion via
    // `artifact.removed` above, so no `list.updated` is needed.
}

fn quarantine(quarantine_dir: &Path, path: &Path, error_msg: &str) {
    // Best-effort, but NOT silent: this is a recovery mechanism, and the
    // pre-fix `let _ =` swallowed every failure then logged the success
    // line anyway — telling the operator a recovery copy existed when the
    // copy had failed (full disk, permissions, vanished source).
    if let Err(e) = std::fs::create_dir_all(quarantine_dir) {
        tracing::warn!(
            dir = %quarantine_dir.display(),
            error = %e,
            "quarantine dir creation failed; artifact NOT quarantined",
        );
        return;
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("artifact");
    let dst = quarantine_dir.join(format!("{stem}.html"));
    let sidecar = quarantine_dir.join(format!("{stem}.error.txt"));
    let copied = match std::fs::copy(path, &dst) {
        Ok(_) => true,
        Err(e) => {
            tracing::warn!(
                src = %path.display(),
                dst = %dst.display(),
                error = %e,
                "quarantine copy failed; only the error sidecar may exist",
            );
            false
        }
    };
    if let Err(e) = std::fs::write(
        &sidecar,
        format!("path: {}\nerror: {}\n", path.display(), error_msg),
    ) {
        tracing::warn!(
            sidecar = %sidecar.display(),
            error = %e,
            "quarantine error-sidecar write failed",
        );
    }
    if copied {
        tracing::warn!(quarantine = %dst.display(), "artifact quarantined after consecutive failures");
    }
}

// X2 — `pub(crate)` so the memory-link-seed EnrichmentHook (crate::enrich)
// stamps the same `now` the inline block used.
pub(crate) fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::StorageActor;
    use crate::types::KbName;
    use std::time::Duration;
    use tempfile::tempdir;
    use tokio::time::timeout;

    /// A source holding this makes `parse_source` panic.
    pub(super) const PARSER_PANIC: &str = "kb-test-planted-parser-panic";

    // --- SQ5 — per-doc chunk-count cap --------------------------------------

    fn fake_chunks(n: u32) -> Vec<crate::chunk::Chunk> {
        (0..n)
            .map(|idx| crate::chunk::Chunk {
                idx,
                text: format!("chunk {idx}"),
            })
            .collect()
    }

    #[test]
    fn cap_chunks_to_is_a_noop_at_and_under_the_cap() {
        let chunks = fake_chunks(5);
        let (kept, total) = cap_chunks_to(chunks.clone(), 5);
        assert_eq!(total, 5);
        assert_eq!(kept, chunks);

        let chunks = fake_chunks(3);
        let (kept, total) = cap_chunks_to(chunks.clone(), 5);
        assert_eq!(total, 3, "total reports the ORIGINAL count, not the cap");
        assert_eq!(kept, chunks, "under-cap list is untouched");
    }

    /// 2026-08-21 ci-host incident, defect 2 — a doc whose chunk list exceeds
    /// the cap gets exactly `cap` rows back, the FIRST ones in reading
    /// order (chunk-0 — the title/headings chunk in the real pipeline —
    /// survives). `total` still reports the ORIGINAL (uncapped) count so
    /// the caller can tell truncation happened and log it honestly.
    #[test]
    fn cap_chunks_to_truncates_to_the_first_n_and_reports_the_original_total() {
        let chunks = fake_chunks(20);
        let (kept, total) = cap_chunks_to(chunks, 7);
        assert_eq!(
            total, 20,
            "must report the ORIGINAL count for the event/log"
        );
        assert_eq!(kept.len(), 7, "MAX_CHUNKS_PER_DOC=7 (test-scale) rows kept");
        assert_eq!(
            kept,
            fake_chunks(7),
            "kept chunks are the FIRST 7 in reading order — idx 0 (chunk-0) survives"
        );
    }

    #[test]
    fn cap_chunks_to_handles_an_empty_list() {
        let (kept, total) = cap_chunks_to(Vec::new(), MAX_CHUNKS_PER_DOC);
        assert_eq!(total, 0);
        assert!(kept.is_empty());
    }

    // --- Query-priority lane: indexer-side yield ---------------------------

    #[tokio::test]
    async fn yield_to_pending_queries_is_a_noop_when_none_pending() {
        // Steady state (no query contending) must add ~zero latency to the
        // indexer's embed path.
        let started = Instant::now();
        yield_to_pending_queries("test-yield-none").await;
        assert!(
            started.elapsed() < Duration::from_millis(50),
            "no-op path took {:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn yield_to_pending_queries_returns_once_query_drains() {
        // A held QueryLaneGuard keeps the count > 0; dropping it (a query
        // finishing) lets the indexer proceed — well before the safety cap.
        let model = "test-yield-drain";
        let g = crate::embed::QueryLaneGuard::enter(model);
        let dropper = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            drop(g); // the "query" completes → pending count returns to 0
        });
        let started = Instant::now();
        yield_to_pending_queries(model).await;
        let elapsed = started.elapsed();
        dropper.await.unwrap();
        assert!(
            elapsed >= Duration::from_millis(30),
            "should have waited for the pending query: {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_millis(450),
            "should return once the query drained, well before the 500ms cap: {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn yield_to_pending_queries_is_bounded_by_the_cap() {
        // A query that never drains must NOT starve indexing forever — the
        // yield is capped so the indexer always makes progress.
        let model = "test-yield-cap";
        let _g = crate::embed::QueryLaneGuard::enter(model);
        let started = Instant::now();
        yield_to_pending_queries(model).await;
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_millis(500),
            "should yield up to the cap: {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_millis(2000),
            "but must return at the cap, not hang: {elapsed:?}"
        );
    }

    #[test]
    fn walk_emit_modify_finds_html_and_markdown_recursively() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join("a.html"), "<html></html>").unwrap();
        std::fs::write(root.join("b.htm"), "<html></html>").unwrap();
        std::fs::write(root.join("notes.md"), "# md").unwrap();
        std::fs::write(root.join("skip.txt"), "ignore").unwrap();
        std::fs::create_dir_all(root.join("sub/deep")).unwrap();
        std::fs::write(root.join("sub/c.html"), "<html></html>").unwrap();
        std::fs::write(root.join("sub/deep/d.HTML"), "<html></html>").unwrap();

        let bus = EventBus::default();
        let kb = KbName::new("smoke").unwrap();
        let mut rx = bus.subscribe();

        let outcome = walk_emit_modify(&bus, &kb, root, &[], false, None);
        assert_eq!(
            outcome.emitted, 5,
            "4 html/htm + 1 md indexed; the .txt skipped"
        );

        // Drain the bus and confirm every envelope is watch.modify with
        // the right kb tag.
        let mut paths: Vec<String> = Vec::new();
        for _ in 0..outcome.emitted {
            let env = rx.try_recv().expect("envelope present");
            assert_eq!(env.type_, "watch.modify");
            assert_eq!(env.payload["kb"].as_str(), Some("smoke"));
            paths.push(env.payload["path"].as_str().unwrap().to_string());
        }
        paths.sort();
        assert!(paths.iter().any(|p| p.ends_with("a.html")));
        assert!(
            paths.iter().any(|p| p.ends_with("notes.md")),
            "markdown indexed"
        );
        assert!(
            !paths.iter().any(|p| p.ends_with("skip.txt")),
            "txt skipped"
        );
    }

    #[test]
    fn walk_emit_modify_returns_zero_for_empty_or_missing_root() {
        let bus = EventBus::default();
        let kb = KbName::new("smoke").unwrap();
        let tmp = tempdir().unwrap();
        // Empty dir.
        assert_eq!(
            walk_emit_modify(&bus, &kb, tmp.path(), &[], false, None).emitted,
            0
        );
        // Non-existent dir — walkdir returns no entries (silently).
        let missing = tmp.path().join("does-not-exist");
        assert_eq!(
            walk_emit_modify(&bus, &kb, &missing, &[], false, None).emitted,
            0
        );
    }

    #[test]
    fn walk_emit_modify_honours_skip_patterns() {
        // K1 regression: the reconciler used to ignore the kb's
        // skip_patterns and silently re-emit `watch.modify` envelopes
        // for files the watcher correctly excluded. After the fix the
        // walk filters via `watcher::is_skipped`, matching the live path.
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("templates")).unwrap();
        std::fs::create_dir_all(root.join("drafts")).unwrap();
        std::fs::write(root.join("keep.html"), "<html></html>").unwrap();
        std::fs::write(root.join("templates/skip-me.html"), "<html></html>").unwrap();
        std::fs::write(root.join("drafts/wip.html"), "<html></html>").unwrap();

        let bus = EventBus::default();
        let kb = KbName::new("smoke").unwrap();
        let skips = vec!["templates/**".to_string(), "drafts/**".to_string()];

        let outcome = walk_emit_modify(&bus, &kb, root, &skips, false, None);
        assert_eq!(
            outcome.emitted, 1,
            "only keep.html should be walked; got {} paths: {:?}",
            outcome.emitted, outcome.seen_paths
        );
        assert!(outcome.seen_paths.iter().any(|p| p.ends_with("keep.html")));
        // Patterns hit:
        assert!(!outcome
            .seen_paths
            .iter()
            .any(|p| p.to_string_lossy().contains("templates/")));
        assert!(!outcome
            .seen_paths
            .iter()
            .any(|p| p.to_string_lossy().contains("drafts/")));
    }

    #[test]
    fn walk_emit_modify_skips_unchanged_mtime_but_still_sees_them() {
        // G5 producer-side dedup: on the !force safety-net pass, a file whose
        // on-disk mtime matches the stored mtime must NOT re-emit a
        // watch.modify — but it MUST still appear in seen_paths so the delete
        // pass doesn't mistake it for vanished. A file with a stale stored
        // mtime (a real edit) DOES re-emit; force=true ignores the map.
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let unchanged = root.join("unchanged.html");
        let changed = root.join("changed.html");
        std::fs::write(&unchanged, "<html></html>").unwrap();
        std::fs::write(&changed, "<html></html>").unwrap();

        let disk_mtime = |p: &Path| -> i64 {
            std::fs::metadata(p)
                .unwrap()
                .modified()
                .unwrap()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64
        };
        let mut known: HashMap<PathBuf, i64> = HashMap::new();
        known.insert(unchanged.clone(), disk_mtime(&unchanged)); // matches → skip
        known.insert(changed.clone(), disk_mtime(&changed) - 100); // stale → emit

        let bus = EventBus::default();
        let kb = KbName::new("smoke").unwrap();

        let outcome = walk_emit_modify(&bus, &kb, root, &[], false, Some(&known));
        assert_eq!(
            outcome.emitted, 1,
            "only the stale-mtime file should re-emit; got {:?}",
            outcome.seen_paths
        );
        // Both files are SEEN (existence tracked for the delete pass)...
        assert_eq!(outcome.seen_paths.len(), 2, "both files must be seen");
        assert!(outcome.seen_paths.contains(&unchanged));
        assert!(outcome.seen_paths.contains(&changed));

        // force=true ignores the mtime map entirely and re-emits both.
        let bus2 = EventBus::default();
        let forced = walk_emit_modify(&bus2, &kb, root, &[], true, Some(&known));
        assert_eq!(
            forced.emitted, 2,
            "force=true must emit every file regardless of stored mtime"
        );
    }

    #[tokio::test]
    async fn reconcile_emits_modify_for_file_not_yet_indexed() {
        // Simulates the bug class the reconciler is meant to fix: a file
        // appeared on disk without the watcher ever delivering a
        // `watch.create`. Calling `walk_emit_modify` after the fact
        // emits `watch.modify` and the indexer treats it like any other
        // modify — indexes the file. This is the seamless-recovery path.
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let indexer_rx = bus.subscribe();
        let bus_for_indexer = bus.clone();
        let storage_for_indexer = storage.clone();
        let kb_for_indexer = kb.clone();
        let slug_for_indexer = slug.clone();
        let quarantine_for_indexer = quarantine.clone();
        let _indexer = tokio::spawn(async move {
            run(
                kb_for_indexer,
                slug_for_indexer,
                storage_for_indexer,
                bus_for_indexer,
                quarantine_for_indexer,
                indexer_rx,
                None,
                None,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                0,
                Vec::new(),
            )
            .await
        });
        let mut rx = bus.subscribe();

        // Write a file directly to disk — no watcher, no synthetic
        // create envelope. The reconciler's walk is the only signal.
        let html_path = tmp.path().join("missed.html");
        std::fs::write(
            &html_path,
            "<html><title>Missed</title><body>x</body></html>",
        )
        .unwrap();

        let emitted = walk_emit_modify(&bus, &kb, tmp.path(), &[], false, None).emitted;
        assert_eq!(emitted, 1);

        // The indexer should produce an artifact.indexed for the missed
        // file within a reasonable window.
        let saw_indexed = timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "artifact.indexed" => {
                        let path = env.payload["path"].as_str().unwrap_or("");
                        if path.ends_with("missed.html") {
                            return true;
                        }
                    }
                    Ok(_) => continue,
                    Err(_) => return false,
                }
            }
        })
        .await
        .unwrap_or(false);
        assert!(
            saw_indexed,
            "reconciler emit → indexer should index the file"
        );
    }

    /// FXLIVEFS — the walk reports exactly the EMITTED files inside the recent
    /// window as `recent_paths`. The walk's clock is injected: at the real
    /// "now" a just-written file is recent; an hour later it is not (both its
    /// mtime and its ctime are old by then), though it is still emitted.
    #[tokio::test]
    async fn walk_reports_only_fresh_emitted_files_as_recent() {
        let (bus, _storage, kb, _slug, tmp) = setup().await;
        let src = tmp.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let fresh = src.join("fresh.html");
        std::fs::write(&fresh, "<html><title>Fresh</title><body>x</body></html>").unwrap();

        let (tx, _rx) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        let sink = IngestSink::new(tx, bus.clone(), kb.clone());
        let (s1, src1) = (sink.clone(), src.clone());
        let now_outcome = tokio::task::spawn_blocking(move || {
            walk_send_work_at(&s1, &src1, &[], false, None, SystemTime::now())
        })
        .await
        .unwrap();
        assert_eq!(now_outcome.emitted, 1);
        assert_eq!(now_outcome.recent_paths, vec![fresh.clone()]);

        let (s2, src2) = (sink.clone(), src.clone());
        let later = tokio::task::spawn_blocking(move || {
            walk_send_work_at(
                &s2,
                &src2,
                &[],
                false,
                None,
                SystemTime::now() + Duration::from_secs(3600),
            )
        })
        .await
        .unwrap();
        assert_eq!(later.emitted, 1, "an old file is still walked and emitted");
        assert!(later.recent_paths.is_empty(), "but it is not recent");

        // A file the G5 dedup skips (stored mtime == disk mtime) is not emitted
        // and so is never recent, however fresh.
        let disk_mtime = std::fs::metadata(&fresh)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let known: HashMap<PathBuf, i64> = HashMap::from([(fresh.clone(), disk_mtime)]);
        let (s3, src3) = (sink, src);
        let skipped = tokio::task::spawn_blocking(move || {
            walk_send_work_at(&s3, &src3, &[], false, Some(&known), SystemTime::now())
        })
        .await
        .unwrap();
        assert_eq!(skipped.emitted, 0);
        assert!(skipped.recent_paths.is_empty());
    }

    /// FUINDEX — a file that appears with an OLD mtime (`mv`, `cp -p`,
    /// `rsync -t`) is still recent by its ctime: the rename/creation bumped
    /// the status-change time even though the mtime says "an hour ago".
    #[cfg(unix)]
    #[tokio::test]
    async fn walk_treats_an_old_mtime_with_a_fresh_ctime_as_recent() {
        let (bus, _storage, kb, _slug, tmp) = setup().await;
        let src = tmp.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let moved = src.join("moved.html");
        std::fs::write(&moved, "<html><title>Moved</title><body>m</body></html>").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&moved)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3600))
            .unwrap();
        let meta = std::fs::metadata(&moved).unwrap();
        let now = SystemTime::now();
        assert!(
            !instant_is_recent(now, meta.modified().unwrap(), Duration::from_secs(3)),
            "precondition: the mtime alone says old"
        );
        assert!(meta_is_recent(&meta, now, Duration::from_secs(3)));
        assert!(
            !meta_is_recent(
                &meta,
                now + Duration::from_secs(3600),
                Duration::from_secs(3)
            ),
            "an hour later both clocks are old"
        );

        let (tx, _rx) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        let sink = IngestSink::new(tx, bus.clone(), kb.clone());
        let src_for_walk = src.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            walk_send_work_at(&sink, &src_for_walk, &[], false, None, SystemTime::now())
        })
        .await
        .unwrap();
        assert_eq!(outcome.recent_paths, vec![moved]);
    }

    /// FUINDEX — freshness boundaries: a future instant is recent, exactly
    /// the window old is NOT, a hair younger is.
    #[test]
    fn instant_is_recent_boundaries() {
        let now = SystemTime::now();
        let w = Duration::from_secs(RECENT_FILE_SECS);
        assert!(instant_is_recent(now, now, w), "zero age");
        assert!(
            instant_is_recent(now, now + Duration::from_secs(86_400), w),
            "a future instant counts as recent"
        );
        assert!(instant_is_recent(
            now,
            now - (w - Duration::from_millis(1)),
            w
        ));
        assert!(
            !instant_is_recent(now, now - w, w),
            "exactly RECENT_FILE_SECS old is not recent"
        );
        assert!(!instant_is_recent(
            now,
            now - w - Duration::from_millis(1),
            w
        ));
    }

    /// FUINDEX — the window and the re-check delay follow the configured
    /// debounce, with the FXLIVEFS constants as floors.
    #[test]
    fn recent_window_and_delay_scale_with_the_debounce() {
        let default = Duration::from_millis(crate::watcher::DEFAULT_DEBOUNCE_MS);
        assert_eq!(
            recent_window_for(default),
            Duration::from_secs(RECENT_FILE_SECS)
        );
        assert_eq!(recent_recheck_delay_for(default), RECENT_RECHECK_DELAY);
        assert_eq!(
            recent_window_for(Duration::from_millis(50)),
            Duration::from_secs(RECENT_FILE_SECS),
            "a tiny debounce never shrinks the floor"
        );
        let slow = Duration::from_secs(10);
        assert_eq!(recent_window_for(slow), Duration::from_secs(20));
        assert_eq!(recent_recheck_delay_for(slow), Duration::from_secs(20));
        assert!(recent_recheck_delay_for(slow) > slow);
        let (tx, _rx) = mpsc::channel::<WatchWork>(1);
        let bus = Arc::new(EventBus::default());
        let sink = IngestSink::new(tx, bus, KbName::new("smoke").unwrap());
        assert_eq!(sink.debounce(), default, "default debounce on the sink");
        assert_eq!(sink.with_debounce(slow).debounce(), slow);
    }

    /// FXLIVEFS — the ghost-row interleaving, forced without a timer: a file
    /// is indexed, then removed with NO `Deleted` ever reaching the sink (what
    /// the watcher's debouncer does to a create+remove inside one window).
    /// `reverify_recent` must delete the row of the vanished file and leave a
    /// still-present file alone.
    #[tokio::test]
    async fn reverify_recent_deletes_the_row_of_a_file_removed_unseen() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let gate = crate::exclusions::IngestGate::default();
        let (tx, _indexer) = spawn_gated_indexer(&bus, &storage, &kb, &slug, &tmp, gate.clone());
        let sink = IngestSink::new(tx, bus.clone(), kb.clone()).with_gate(gate);
        let mut rx = bus.subscribe();

        let ghost = tmp.path().join("ghost.html");
        let keeper = tmp.path().join("keeper.html");
        std::fs::write(&ghost, "<html><title>Ghost</title><body>g</body></html>").unwrap();
        std::fs::write(&keeper, "<html><title>Keeper</title><body>k</body></html>").unwrap();
        for p in [&ghost, &keeper] {
            sink.send(WatchKind::Created, p.clone(), false).await;
        }
        assert!(wait_event_for_path(&mut rx, "artifact.indexed", "ghost.html", SEC5).await);
        assert!(wait_event_for_path(&mut rx, "artifact.indexed", "keeper.html", SEC5).await);
        let ghost_key = crate::paths::canonical_abs(&ghost)
            .to_string_lossy()
            .into_owned();
        assert!(storage
            .get_by_source_path(ghost_key.clone())
            .await
            .unwrap()
            .is_some());

        std::fs::remove_file(&ghost).unwrap();
        let pushed = reverify_recent(&sink, &[ghost.clone(), keeper.clone()]).await;
        assert_eq!(pushed, 1, "only the vanished file gets a delete");
        assert!(wait_event_for_path(&mut rx, "artifact.removed", "ghost.html", SEC5).await);
        assert!(
            storage
                .get_by_source_path(ghost_key)
                .await
                .unwrap()
                .is_none(),
            "the ghost row is gone"
        );
        let keeper_key = crate::paths::canonical_abs(&keeper)
            .to_string_lossy()
            .into_owned();
        assert!(
            storage
                .get_by_source_path(keeper_key)
                .await
                .unwrap()
                .is_some(),
            "the present file keeps its row"
        );
    }

    /// FXLIVEFS — end to end through the reconciler: a reconcile pass indexes a
    /// fresh file, the file is then removed with no watcher event, and the
    /// pass's own re-check (not the NEXT pass) removes the row. FUINDEX: the
    /// re-check is released by a `Notify` AFTER the unlink, so there is no
    /// timer to lose a race against on a loaded runner.
    #[tokio::test]
    async fn reconcile_rechecks_a_fresh_walked_file_that_then_vanishes() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let gate = crate::exclusions::IngestGate::default();
        let (tx, _indexer) = spawn_gated_indexer(&bus, &storage, &kb, &slug, &tmp, gate.clone());
        let sink = IngestSink::new(tx, bus.clone(), kb.clone()).with_gate(gate);
        let mut rx = bus.subscribe();

        let src = tmp.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let probe = src.join("probe.html");
        std::fs::write(&probe, "<html><title>Probe</title><body>p</body></html>").unwrap();

        let release = Arc::new(tokio::sync::Notify::new());
        let _ = reconcile_with_recheck(
            sink,
            storage.clone(),
            src.clone(),
            Vec::new(),
            RecheckTrigger::Notified(release.clone()),
        )
        .await;
        assert!(wait_event_for_path(&mut rx, "artifact.indexed", "probe.html", SEC5).await);
        std::fs::remove_file(&probe).unwrap();
        // Only now does the re-check run.
        release.notify_one();

        assert!(
            wait_event_for_path(
                &mut rx,
                "artifact.removed",
                "probe.html",
                Duration::from_secs(10)
            )
            .await,
            "the recheck must delete a fresh file that vanished unseen"
        );
        let key = crate::paths::canonical_abs(&probe)
            .to_string_lossy()
            .into_owned();
        assert!(storage.get_by_source_path(key).await.unwrap().is_none());
    }

    /// FUINDEX — the `list_reconcile_rows` error fallback (the SECOND
    /// `schedule_recent_recheck` call site) also schedules the re-check: with
    /// storage gone the pass full-emits, and a fresh file removed afterwards
    /// still gets its `Deleted` when the trigger fires.
    #[tokio::test]
    async fn reconcile_fallback_path_also_rechecks_fresh_files() {
        let (bus, storage, kb, _slug, tmp) = setup().await;
        storage.shutdown().await;
        let mut failing = false;
        for _ in 0..100 {
            if storage.list_reconcile_rows().await.is_err() {
                failing = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(failing, "precondition: list_reconcile_rows errors");

        let src = tmp.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let probe = src.join("fallback.html");
        std::fs::write(&probe, "<html><title>F</title><body>f</body></html>").unwrap();

        let (tx, mut rx) = mpsc::channel::<WatchWork>(INGEST_QUEUE_CAPACITY);
        let sink = IngestSink::new(tx, bus.clone(), kb.clone());
        let release = Arc::new(tokio::sync::Notify::new());
        let summary = reconcile_with_recheck(
            sink,
            storage.clone(),
            src.clone(),
            Vec::new(),
            RecheckTrigger::Notified(release.clone()),
        )
        .await;
        assert_eq!(summary.deletes_emitted, 0, "fallback skips the delete pass");
        let first = timeout(SEC5, rx.recv()).await.unwrap().unwrap();
        assert_eq!(first.kind, WatchKind::Modified, "full-emit fallback");

        std::fs::remove_file(&probe).unwrap();
        release.notify_one();
        let second = timeout(SEC5, rx.recv()).await.unwrap().unwrap();
        assert_eq!(second.kind, WatchKind::Deleted);
        assert_eq!(
            second.path,
            std::fs::canonicalize(&src).unwrap().join("fallback.html")
        );
    }

    /// FUINDEX — `reverify_recent` never deletes on an ambiguous stat: a path
    /// whose `try_exists` is an ERROR (a component is a file, ENOTDIR) pushes
    /// nothing, while a real NotFound does.
    #[cfg(unix)]
    #[tokio::test]
    async fn reverify_recent_never_deletes_on_a_stat_error() {
        let (bus, _storage, kb, _slug, tmp) = setup().await;
        let (tx, mut rx) = mpsc::channel::<WatchWork>(INGEST_QUEUE_CAPACITY);
        let sink = IngestSink::new(tx, bus.clone(), kb.clone());
        let plain = tmp.path().join("plain.html");
        std::fs::write(&plain, "x").unwrap();
        let ambiguous = plain.join("child.html");
        assert!(
            ambiguous.try_exists().is_err(),
            "precondition: stat through a file is an error, not NotFound"
        );
        assert_eq!(
            reverify_recent(&sink, std::slice::from_ref(&ambiguous)).await,
            0
        );
        assert!(rx.try_recv().is_err(), "nothing was pushed");

        let gone = tmp.path().join("gone.html");
        assert_eq!(reverify_recent(&sink, std::slice::from_ref(&gone)).await, 1);
        assert_eq!(rx.try_recv().unwrap().kind, WatchKind::Deleted);
    }

    /// FUINDEX — a file recreated before the re-check keeps its row: the
    /// re-check sees it present, pushes nothing, and the row survives.
    #[tokio::test]
    async fn reverify_recent_leaves_a_recreated_file_indexed() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let gate = crate::exclusions::IngestGate::default();
        let (tx, _indexer) = spawn_gated_indexer(&bus, &storage, &kb, &slug, &tmp, gate.clone());
        let sink = IngestSink::new(tx, bus.clone(), kb.clone()).with_gate(gate);
        let mut rx = bus.subscribe();

        let doc = tmp.path().join("flicker.html");
        std::fs::write(&doc, "<html><title>Flicker</title><body>1</body></html>").unwrap();
        sink.send(WatchKind::Created, doc.clone(), false).await;
        assert!(wait_event_for_path(&mut rx, "artifact.indexed", "flicker.html", SEC5).await);

        std::fs::remove_file(&doc).unwrap();
        std::fs::write(&doc, "<html><title>Flicker</title><body>2</body></html>").unwrap();
        assert_eq!(reverify_recent(&sink, std::slice::from_ref(&doc)).await, 0);
        let key = crate::paths::canonical_abs(&doc)
            .to_string_lossy()
            .into_owned();
        assert!(
            storage.get_by_source_path(key).await.unwrap().is_some(),
            "the recreated file keeps its row"
        );
    }

    /// FUINDEX lifecycle — the detached re-check task ends when the indexer's
    /// ingest receiver goes away (daemon shutdown / kb reload), without
    /// waiting for its trigger and without pushing anything. The trigger is a
    /// `Notify` that is NEVER fired, so only the closed-channel branch can end
    /// the task.
    #[tokio::test]
    async fn recent_recheck_task_ends_when_the_ingest_receiver_is_dropped() {
        let (bus, _storage, kb, _slug, _tmp) = setup().await;
        let (tx, rx) = mpsc::channel::<WatchWork>(INGEST_QUEUE_CAPACITY);
        let sink = IngestSink::new(tx, bus.clone(), kb.clone());
        let never = Arc::new(tokio::sync::Notify::new());
        let handle = schedule_recent_recheck(
            &sink,
            vec![PathBuf::from("/nonexistent/never-checked.html")],
            RecheckTrigger::Notified(never),
        )
        .expect("a non-empty list schedules a task");
        assert!(!handle.is_finished(), "waiting on its trigger");
        drop(rx);
        let pushed = timeout(SEC5, handle).await.unwrap().unwrap();
        assert_eq!(pushed, 0, "ended without re-checking");
        assert!(
            schedule_recent_recheck(&sink, Vec::new(), RecheckTrigger::After(Duration::ZERO))
                .is_none()
        );
    }

    /// A corpus in `<tmp>/src` with a running indexer. Its first file,
    /// `doc.html`, carries everything a Full cascade takes away.
    struct RootFixture {
        bus: Arc<EventBus>,
        storage: StorageHandle,
        kb: KbName,
        slug: SourceSlug,
        tmp: tempfile::TempDir,
        src: PathBuf,
        review_dir: PathBuf,
        sink: IngestSink,
    }

    impl RootFixture {
        /// `others` are the files besides `doc.html`.
        async fn new(others: &[&str]) -> Self {
            let (bus, storage, kb, _slug, tmp) = setup().await;
            let src = std::fs::canonicalize(tmp.path()).unwrap().join("src");
            std::fs::create_dir(&src).unwrap();
            let slug = SourceSlug::from_path(&src);
            storage
                .upsert_source(slug.clone(), src.clone(), unix_now())
                .await
                .unwrap();
            let state = tmp.path().join("state");
            let review_dir = state.join(".review");
            std::fs::create_dir_all(&review_dir).unwrap();

            let (tx, rx) = mpsc::channel(INGEST_QUEUE_CAPACITY);
            tokio::spawn(run_with_ingest(
                kb.clone(),
                slug.clone(),
                storage.clone(),
                bus.clone(),
                tmp.path().join("quarantine"),
                rx,
                None,
                Some(review_dir.clone()),
                None,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                Arc::new(crate::metrics::PipelineMetrics::disabled()),
                false,
                crate::extmap::ExtensionMap::default(),
                crate::exclusions::IngestGate::default(),
                empty_dedup_cache(),
            ));
            let sink = IngestSink::new(tx, bus.clone(), kb.clone())
                .with_debounce(Duration::from_millis(80))
                .with_delete_hold(state.join(".deletes-held"));
            let mut events = bus.subscribe();
            for name in std::iter::once(&"doc.html").chain(others) {
                let path = src.join(name);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(
                    &path,
                    format!("<html><title>{name}</title><body>x</body></html>"),
                )
                .unwrap();
                sink.send(WatchKind::Created, path, false).await;
                assert!(wait_event_for_path(&mut events, "artifact.indexed", name, SEC5).await);
            }

            let id = ArtifactId::from_path("doc.html").as_str().to_string();
            write_comment(&review_dir, &kb, "doc.html");
            let blobs = state.join(".attachments").join(&id);
            std::fs::create_dir_all(&blobs).unwrap();
            std::fs::write(blobs.join("a_1"), "blob").unwrap();
            storage
                .history_record_open(id.clone(), unix_now(), None, "operator".into())
                .await
                .unwrap();
            storage.pinned_memory_add(id, unix_now()).await.unwrap();
            Self {
                bus,
                storage,
                kb,
                slug,
                tmp,
                src,
                review_dir,
                sink,
            }
        }

        /// `doc.html` and 19 more.
        async fn with_20_files() -> Self {
            let names: Vec<String> = (1..20).map(|i| format!("f{i:02}.html")).collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            Self::new(&names).await
        }

        /// Forget the state in memory, as a daemon restart does.
        fn restart(&mut self) {
            let marker = self.review_dir.with_file_name(".deletes-held");
            self.sink = self.sink.clone().with_delete_hold(marker);
        }

        async fn pass(&self) -> ReconcileSummary {
            self.pass_with(false).await
        }

        /// One reconcile pass whose recent-file re-check never fires.
        async fn pass_with(&self, accept_deletes: bool) -> ReconcileSummary {
            reconcile_pass(
                self.sink.clone(),
                self.storage.clone(),
                self.src.clone(),
                Vec::new(),
                RecheckTrigger::Notified(Arc::new(tokio::sync::Notify::new())),
                accept_deletes,
            )
            .await
        }

        /// Wait until the indexer is through with everything sent so far, which
        /// can be a dozen cascades.
        async fn settle(&self) {
            let wait = Duration::from_secs(30);
            let mut events = self.bus.subscribe();
            let last = self.src.join("last.html");
            // New content each time, or a second call would index nothing.
            static CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let call = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            std::fs::write(&last, format!("<html><title>Last {call}</title></html>")).unwrap();
            self.sink.send(WatchKind::Created, last, false).await;
            assert!(wait_event_for_path(&mut events, "artifact.indexed", "last.html", wait).await);
        }

        async fn has_row(&self, name: &str) -> bool {
            let id = ArtifactId::from_path(name).as_str().to_string();
            self.storage.get_by_id(id).await.unwrap().is_some()
        }

        async fn has_history(&self, id: &str) -> bool {
            self.storage
                .history_opens_in_window(0, i64::MAX, 100)
                .await
                .unwrap()
                .iter()
                .any(|h| h.artifact_id.as_deref() == Some(id))
        }

        /// What is left of `doc.html`.
        async fn left(&self) -> [bool; 5] {
            self.state_of("doc.html").await
        }

        /// What `name` has: row, comments, attachments, reading history, pin.
        async fn state_of(&self, name: &str) -> [bool; 5] {
            let id = ArtifactId::from_path(name).as_str().to_string();
            let blobs = self.review_dir.with_file_name(".attachments").join(&id);
            [
                self.has_row(name).await,
                self.review_dir.join(format!("{id}.json")).exists(),
                blobs.join("a_1").exists(),
                self.has_history(&id).await,
                self.storage
                    .pinned_memories_set()
                    .await
                    .unwrap()
                    .contains(&id),
            ]
        }

        /// The document whose comment `name` shows, see [`write_comment`].
        fn comment_of(&self, name: &str) -> Option<String> {
            let id = ArtifactId::from_path(name);
            let file = self.review_dir.join(format!("{}.json", id.as_str()));
            let review = crate::review::load(&file).unwrap()?;
            Some(review.comments[0].body.clone())
        }

        fn watch(&self) -> crate::watcher::Watcher {
            use crate::watcher::{Watcher, WatcherConfig};
            Watcher::start(
                WatcherConfig::new(self.kb.clone(), vec![self.src.clone()])
                    .with_debounce(Duration::from_millis(80)),
                self.sink.clone(),
            )
            .unwrap()
        }

        /// Rename files on disk, then report the renames as one watcher flush
        /// does: the pairs first, then each new path.
        async fn rename(&self, pairs: &[(&str, &str)]) {
            let pairs: Vec<_> = pairs
                .iter()
                .map(|(from, to)| (self.src.join(from), self.src.join(to)))
                .collect();
            for (from, to) in &pairs {
                std::fs::rename(from, to).unwrap();
            }
            self.report_renames(pairs).await;
        }

        async fn report_renames(&self, pairs: Vec<(PathBuf, PathBuf)>) {
            let renames = pairs
                .into_iter()
                .map(|(from, to)| crate::follow::Rename::seen(from, to))
                .collect();
            self.send_renames(renames).await;
        }

        async fn send_renames(&self, renames: Vec<crate::follow::Rename>) {
            let targets: Vec<_> = renames.iter().map(|r| r.to.clone()).collect();
            let sink = self.sink.clone();
            tokio::task::spawn_blocking(move || sink.blocking_send_renames(renames))
                .await
                .unwrap();
            for to in targets {
                if is_indexable(&to) {
                    self.sink.send(WatchKind::Created, to, false).await;
                }
            }
            self.settle().await;
        }

        /// How often the pipeline ran for `name`: a parse, and an embed where
        /// a model is configured.
        fn index_runs(&self, name: &str) -> usize {
            self.bus
                .snapshot_since(0)
                .iter()
                .filter(|e| {
                    e.type_ == "index.file"
                        && e.payload["path"].as_str().unwrap_or("").ends_with(name)
                })
                .count()
        }
    }

    /// Store one comment for `name` whose text is `name`.
    fn write_comment(review_dir: &Path, kb: &KbName, name: &str) {
        use crate::review::{Anchor, Author, Comment, CommentStatus, ReviewFile};
        let id = ArtifactId::from_path(name).as_str().to_string();
        let mut review = ReviewFile::empty_skeleton(kb, &id, name);
        review.comments.push(Comment {
            id: "c0".into(),
            status: CommentStatus::Open,
            file: id.clone(),
            file_label: "main".into(),
            anchor: Anchor::Section {
                id: "s1".into(),
                tag: Some("section".into()),
                snippet: None,
            },
            author: Author::You,
            body: name.into(),
            created_at: chrono::Utc::now(),
            edited_at: None,
            replies: vec![],
            choices: vec![],
            attachments: vec![],
            user: None,
            tags: Vec::new(),
            private: false,
        });
        let file = review_dir.join(format!("{id}.json"));
        crate::review::save_atomic(&file, &review, None).unwrap();
    }

    /// `mv` in a running corpus: everything follows the file, old links lead to
    /// it, and nothing is indexed again.
    #[tokio::test]
    async fn file_renamed_by_hand_takes_everything_along() {
        let fx = RootFixture::new(&["other.html"]).await;
        let mut events = fx.bus.subscribe();
        let _watcher = fx.watch();
        std::fs::rename(fx.src.join("doc.html"), fx.src.join("renamed.html")).unwrap();
        assert!(wait_event_for_path(&mut events, "artifact.indexed", "renamed.html", SEC5).await);
        fx.settle().await;

        assert_eq!(fx.state_of("renamed.html").await, [true; 5]);
        assert_eq!(fx.left().await, [false; 5]);
        let (_, rel) = crate::relocate::moves_lookup(&fx.storage, "doc.html")
            .await
            .unwrap()
            .expect("the old path resolves");
        assert_eq!(rel, "renamed.html");
        assert_eq!(fx.index_runs("renamed.html"), 0, "the content is the same");
    }

    /// The same for a folder with everything below it.
    #[tokio::test]
    async fn folder_renamed_by_hand_takes_everything_along() {
        let fx = RootFixture::new(&["old/a.html", "old/sub/b.html"]).await;
        for name in ["old/a.html", "old/sub/b.html"] {
            write_comment(&fx.review_dir, &fx.kb, name);
        }
        let mut events = fx.bus.subscribe();
        let _watcher = fx.watch();
        std::fs::rename(fx.src.join("old"), fx.src.join("new")).unwrap();
        assert!(wait_event_for_path(&mut events, "artifact.indexed", "b.html", SEC5).await);
        fx.settle().await;

        for (old, new) in [
            ("old/a.html", "new/a.html"),
            ("old/sub/b.html", "new/sub/b.html"),
        ] {
            assert!(fx.has_row(new).await && !fx.has_row(old).await, "{new}");
            assert_eq!(fx.comment_of(new).as_deref(), Some(old));
            assert_eq!(fx.comment_of(old), None);
            assert_eq!(fx.index_runs(new), 0, "{new}");
        }
        assert_eq!(fx.left().await, [true; 5], "a file outside the folder");
    }

    /// Nobody saw the move. The walk at the next start finds the file by its
    /// content.
    #[tokio::test]
    async fn file_moved_while_the_daemon_is_stopped_is_recognized() {
        let fx = RootFixture::new(&["other.html"]).await;
        std::fs::create_dir(fx.src.join("sub")).unwrap();
        std::fs::rename(fx.src.join("doc.html"), fx.src.join("sub/moved.html")).unwrap();
        let mut events = fx.bus.subscribe();
        let _watcher = fx.watch();
        assert!(wait_event_for_path(&mut events, "artifact.indexed", "moved.html", SEC5).await);
        fx.settle().await;
        assert_eq!(fx.state_of("sub/moved.html").await, [true; 5]);
        assert_eq!(fx.left().await, [false; 5]);
    }

    /// Every file of a corpus moved unseen, for example by a checkout. None of
    /// them is missing, so the pass neither deletes nor holds.
    #[tokio::test]
    async fn moved_corpus_is_followed_and_not_held() {
        let fx = RootFixture::with_20_files().await;
        std::fs::create_dir(fx.src.join("new")).unwrap();
        for entry in std::fs::read_dir(&fx.src).unwrap() {
            let entry = entry.unwrap();
            if entry.path().is_file() {
                let to = fx.src.join("new").join(entry.file_name());
                std::fs::rename(entry.path(), to).unwrap();
            }
        }
        let summary = fx.pass().await;
        assert_eq!(summary.held_by, None);
        assert_eq!(summary.deletes_emitted, 0);
        fx.settle().await;
        assert_eq!(fx.state_of("new/doc.html").await, [true; 5]);
        assert_eq!(fx.left().await, [false; 5]);
        assert!(fx.has_row("new/f19.html").await && !fx.has_row("f19.html").await);
    }

    /// The walk of a pass sends new files to the indexer, which may store one
    /// before the pass judges what is missing. That one does not vouch for the
    /// others. A document that was followed meanwhile does.
    #[tokio::test]
    async fn row_stored_during_a_pass_is_no_document_that_was_left() {
        let fx = RootFixture::new(&["a.html", "b.html", "c.html"]).await;
        let path = |name: &str| fx.src.join(name);
        for name in ["doc.html", "a.html", "b.html"] {
            std::fs::remove_file(path(name)).unwrap();
        }
        let mut events = fx.bus.subscribe();
        let new = path("new.html");
        std::fs::write(&new, "<html><title>New</title><body>x</body></html>").unwrap();
        fx.sink.send(WatchKind::Created, new.clone(), false).await;
        assert!(wait_event_for_path(&mut events, "artifact.indexed", "new.html", SEC5).await);

        let gone = ["doc.html", "a.html", "b.html"].map(path).to_vec();
        let mut vanished = gone.clone();
        let seen = Arc::new(HashSet::from([new.clone()]));
        let left = crate::follow::drop_followed(&fx.storage, &fx.src, &mut vanished, seen).await;
        assert!(!left);
        assert_eq!(vanished, gone);

        fx.rename(&[("c.html", "moved.html")]).await;
        vanished.push(path("c.html"));
        let seen = Arc::new(HashSet::from([new, path("moved.html")]));
        let left = crate::follow::drop_followed(&fx.storage, &fx.src, &mut vanished, seen).await;
        assert!(left);
        assert_eq!(vanished, gone);
    }

    /// Two new files with the content of the missing one: nobody can say which
    /// it is, so it counts as deleted and neither gets its comments.
    #[tokio::test]
    async fn two_candidates_are_not_a_move() {
        let fx = RootFixture::new(&["other.html"]).await;
        for copy in ["x.html", "y.html"] {
            std::fs::copy(fx.src.join("doc.html"), fx.src.join(copy)).unwrap();
        }
        std::fs::remove_file(fx.src.join("doc.html")).unwrap();
        assert_eq!(fx.pass().await.deletes_emitted, 1);
        fx.settle().await;
        assert_eq!(fx.left().await, [false; 5]);
        for copy in ["x.html", "y.html"] {
            let only_a_row = [true, false, false, false, false];
            assert_eq!(fx.state_of(copy).await, only_a_row, "{copy}");
        }
    }

    /// An editor saves by renaming a temporary file over the original.
    #[tokio::test]
    async fn save_through_a_temporary_file_keeps_everything() {
        let fx = RootFixture::new(&["other.html"]).await;
        let mut events = fx.bus.subscribe();
        let _watcher = fx.watch();
        let staged = fx.src.join("doc.html.tmp");
        std::fs::write(&staged, "<html><title>doc</title><body>v2</body></html>").unwrap();
        std::fs::rename(&staged, fx.src.join("doc.html")).unwrap();
        assert!(wait_event_for_path(&mut events, "artifact.indexed", "doc.html", SEC5).await);
        fx.settle().await;
        assert_eq!(fx.left().await, [true; 5]);
    }

    /// An editor renames the original to a backup and writes a new file under
    /// the old name. The document is the one that kept its name.
    #[tokio::test]
    async fn backup_rename_leaves_everything_with_the_name() {
        let fx = RootFixture::new(&["other.html"]).await;
        let (doc, backup) = (fx.src.join("doc.html"), fx.src.join("backup.html"));
        std::fs::rename(&doc, &backup).unwrap();
        std::fs::write(&doc, "<html><title>doc</title><body>v2</body></html>").unwrap();
        fx.report_renames(vec![(doc, backup)]).await;
        assert_eq!(fx.left().await, [true; 5]);
        assert_eq!(fx.comment_of("backup.html"), None);
    }

    /// Renamed over a document with comments: that one keeps them, and the
    /// others stay on disk under their old path.
    #[tokio::test]
    async fn rename_over_a_commented_document_mixes_nothing() {
        let fx = RootFixture::new(&["other.html"]).await;
        write_comment(&fx.review_dir, &fx.kb, "other.html");
        fx.rename(&[("doc.html", "other.html")]).await;
        assert_eq!(fx.comment_of("other.html").as_deref(), Some("other.html"));
        assert_eq!(fx.comment_of("doc.html").as_deref(), Some("doc.html"));
        let row_and_pin_gone = [false, true, true, true, false];
        assert_eq!(fx.left().await, row_and_pin_gone);
        assert!(fx.has_row("other.html").await);
    }

    /// `mv doc old; mv other doc` in one flush. Both names exist afterwards or
    /// did before, so only the content shows who went where.
    #[tokio::test]
    async fn rotated_names_keep_the_comments_with_their_content() {
        let fx = RootFixture::new(&["other.html"]).await;
        write_comment(&fx.review_dir, &fx.kb, "other.html");
        fx.rename(&[("doc.html", "old.html"), ("other.html", "doc.html")])
            .await;
        assert_eq!(fx.comment_of("old.html").as_deref(), Some("doc.html"));
        assert_eq!(fx.comment_of("doc.html").as_deref(), Some("other.html"));
        assert!(!fx.has_row("other.html").await);
    }

    /// `mv c3 c4; mv c2 c3; mv c1 c2` reported in two flushes. In the first one
    /// `c2` is occupied and nothing in it says by whom.
    #[tokio::test]
    async fn renumbering_over_two_flushes_keeps_the_comments_with_their_content() {
        let fx = RootFixture::new(&["c1.html", "c2.html", "c3.html"]).await;
        for name in ["c1.html", "c2.html", "c3.html"] {
            write_comment(&fx.review_dir, &fx.kb, name);
        }
        let pairs: Vec<_> = [(3, 4), (2, 3), (1, 2)]
            .map(|(from, to)| {
                let name = |n: i32| fx.src.join(format!("c{n}.html"));
                (name(from), name(to))
            })
            .into();
        for (from, to) in &pairs {
            std::fs::rename(from, to).unwrap();
        }
        fx.report_renames(pairs[..2].to_vec()).await;
        fx.report_renames(pairs[2..].to_vec()).await;

        for (now, before) in [("c4", "c3"), ("c3", "c2"), ("c2", "c1")] {
            let comment = fx.comment_of(&format!("{now}.html"));
            assert_eq!(comment, Some(format!("{before}.html")), "{now}");
        }
        assert_eq!(fx.comment_of("c1.html"), None);
        assert!(!fx.has_row("c1.html").await);
    }

    /// `rm c1; mv c2 c1; mv c3 c2`, all with comments. `c1` is really gone, so
    /// its comments make room instead of holding up all the others.
    #[tokio::test]
    async fn renumbering_downwards_replaces_the_deleted_first_document() {
        let fx = RootFixture::new(&["c1.html", "c2.html", "c3.html"]).await;
        for name in ["c1.html", "c2.html", "c3.html"] {
            write_comment(&fx.review_dir, &fx.kb, name);
        }
        std::fs::remove_file(fx.src.join("c1.html")).unwrap();
        fx.rename(&[("c2.html", "c1.html"), ("c3.html", "c2.html")])
            .await;

        assert_eq!(fx.comment_of("c1.html").as_deref(), Some("c2.html"));
        assert_eq!(fx.comment_of("c2.html").as_deref(), Some("c3.html"));
        assert_eq!(fx.comment_of("c3.html"), None);
        assert!(!fx.has_row("c3.html").await);
    }

    /// A renumbering over a document whose file still exists under another name:
    /// a backup copy, or a place no event has reported yet. Its comments stay.
    #[tokio::test]
    async fn renumbering_never_deletes_the_comments_of_a_file_that_exists() {
        for one_flush in [true, false] {
            let fx = RootFixture::new(&["c1.html", "c2.html", "c3.html"]).await;
            for name in ["c1.html", "c2.html", "c3.html"] {
                write_comment(&fx.review_dir, &fx.kb, name);
            }
            let backup = [("c1.html", "c1.html.bak")];
            let rest = [("c2.html", "c1.html"), ("c3.html", "c2.html")];
            if one_flush {
                fx.rename(&[backup[0], rest[0], rest[1]]).await;
            } else {
                fx.rename(&backup).await;
                fx.rename(&rest).await;
            }
            let mut left: Vec<String> = std::fs::read_dir(&fx.review_dir)
                .unwrap()
                .filter_map(|e| crate::review::load(&e.unwrap().path()).ok().flatten())
                .flat_map(|r| r.comments.into_iter().map(|c| c.body))
                .filter(|body| body != "doc.html")
                .collect();
            left.sort();
            assert_eq!(
                left,
                ["c1.html", "c2.html", "c3.html"],
                "one flush: {one_flush}"
            );
        }
    }

    /// The document at the new path was renamed as well, but its rename is
    /// reported a flush later (the watcher merges `mv b tmp; mv tmp d`).
    #[tokio::test]
    async fn renumbering_waits_for_a_document_whose_rename_is_not_reported_yet() {
        let fx = RootFixture::new(&["c2.html", "c3.html", "c4.html"]).await;
        for name in ["c2.html", "c3.html", "c4.html"] {
            write_comment(&fx.review_dir, &fx.kb, name);
        }
        let at = |name: &str| fx.src.join(name);
        std::fs::rename(at("c2.html"), at("tmp.html")).unwrap();
        std::fs::rename(at("c3.html"), at("c2.html")).unwrap();
        std::fs::rename(at("c4.html"), at("c3.html")).unwrap();
        std::fs::rename(at("tmp.html"), at("c4.html")).unwrap();
        fx.report_renames(vec![(at("c2.html"), at("c4.html"))])
            .await;
        fx.report_renames(vec![
            (at("c3.html"), at("c2.html")),
            (at("c4.html"), at("c3.html")),
        ])
        .await;
        let kept: Vec<_> = ["c2.html", "c3.html", "c4.html"]
            .iter()
            .filter_map(|name| fx.comment_of(name))
            .collect();
        assert_eq!(kept.len(), 3, "{kept:?}");
    }

    /// A reconcile pass that ran during the rename has a delete of its own in
    /// the queue. It finds no document any more and must leave the comments.
    #[tokio::test]
    async fn a_second_delete_leaves_comments_that_were_kept() {
        let fx = RootFixture::new(&["other.html"]).await;
        fx.rename(&[("doc.html", "doc.html.bak")]).await;
        let kept = fx.left().await;
        assert_eq!(kept, [false, true, true, true, false]);
        fx.sink
            .send(WatchKind::Deleted, fx.src.join("doc.html"), false)
            .await;
        fx.settle().await;
        assert_eq!(fx.left().await, kept);
    }

    /// `mv doc z; mv z doc; mv doc doc.bak`. The first move makes a delete of
    /// `doc.html` suspicious for a while; the last one still has to take the row
    /// out, or the next pass deletes it with its comments.
    #[tokio::test]
    async fn renamed_back_and_then_away_keeps_the_comments() {
        let fx = RootFixture::new(&["other.html"]).await;
        fx.rename(&[("doc.html", "z.html")]).await;
        fx.rename(&[("z.html", "doc.html")]).await;
        fx.rename(&[("doc.html", "doc.html.bak")]).await;
        assert!(!fx.has_row("doc.html").await);
        fx.pass().await;
        fx.settle().await;
        assert_eq!(fx.comment_of("doc.html").as_deref(), Some("doc.html"));
    }

    /// `mv a b; mv b c` in two flushes, and an edit, all before the indexer gets
    /// to the first. `b` is gone by then, and only the second rename shows that
    /// the document still exists.
    #[tokio::test]
    async fn renamed_twice_under_a_backlog_takes_everything_along() {
        let fx = RootFixture::new(&["other.html"]).await;
        let [a, b, c] = ["doc.html", "b.html", "c.html"].map(|n| fx.src.join(n));
        std::fs::rename(&a, &b).unwrap();
        std::fs::rename(&b, &c).unwrap();
        std::fs::write(&c, "<html><title>doc</title><body>v2</body></html>").unwrap();

        fx.report_renames(vec![(a, b.clone())]).await;
        assert_eq!(fx.left().await, [true; 5], "nothing says it was deleted");
        fx.report_renames(vec![(b, c)]).await;
        assert_eq!(fx.state_of("c.html").await, [true; 5]);
        assert_eq!(fx.left().await, [false; 5]);
    }

    /// `mv a b; rm b` under the same backlog: the delete names `b`, the document
    /// is still stored as `a`.
    #[tokio::test]
    async fn renamed_and_deleted_under_a_backlog_leaves_nothing() {
        let fx = RootFixture::new(&["other.html"]).await;
        let (a, b) = (fx.src.join("doc.html"), fx.src.join("b.html"));
        std::fs::remove_file(&a).unwrap();
        fx.report_renames(vec![(a, b.clone())]).await;
        fx.sink.send(WatchKind::Deleted, b, false).await;
        fx.settle().await;
        assert_eq!(fx.left().await, [false; 5]);
    }

    /// Two names swapped. The state cannot follow both, so none of it moves and
    /// each name keeps what it had.
    #[tokio::test]
    async fn swapped_names_move_nothing_and_lose_nothing() {
        let fx = RootFixture::new(&["other.html"]).await;
        write_comment(&fx.review_dir, &fx.kb, "other.html");
        let (doc, other) = (fx.src.join("doc.html"), fx.src.join("other.html"));
        let aside = fx.tmp.path().join("aside");
        std::fs::rename(&doc, &aside).unwrap();
        std::fs::rename(&other, &doc).unwrap();
        std::fs::rename(&aside, &other).unwrap();
        fx.report_renames(vec![(doc.clone(), other.clone()), (other, doc)])
            .await;

        assert_eq!(fx.left().await, [true; 5]);
        assert!(fx.has_row("other.html").await);
        for name in ["doc.html", "other.html"] {
            assert_eq!(fx.comment_of(name).as_deref(), Some(name));
            let moved = crate::relocate::moves_lookup(&fx.storage, name).await;
            assert_eq!(moved.unwrap(), None);
        }
    }

    /// Renamed, and a new file made under the old name while the indexer was
    /// still busy with something else. The state belongs to the renamed file.
    #[tokio::test]
    async fn new_file_at_the_old_name_does_not_get_the_comments() {
        let fx = RootFixture::new(&["other.html"]).await;
        let (doc, old) = (fx.src.join("doc.html"), fx.src.join("old.html"));
        std::fs::rename(&doc, &old).unwrap();
        let reported = crate::follow::Rename::seen(doc.clone(), old);
        std::fs::write(&doc, "<html><title>new</title><body>new</body></html>").unwrap();
        fx.send_renames(vec![reported]).await;
        fx.sink.send(WatchKind::Created, doc, false).await;
        fx.settle().await;

        assert_eq!(fx.state_of("old.html").await, [true; 5]);
        let only_a_row = [true, false, false, false, false];
        assert_eq!(fx.left().await, only_a_row);
    }

    /// `mv a b; rm b`: the delete right after the rename is a real one.
    #[tokio::test]
    async fn delete_right_after_a_rename_removes_everything() {
        let fx = RootFixture::new(&["other.html"]).await;
        fx.rename(&[("doc.html", "renamed.html")]).await;
        assert_eq!(fx.state_of("renamed.html").await, [true; 5]);
        let renamed = fx.src.join("renamed.html");
        std::fs::remove_file(&renamed).unwrap();
        fx.sink.send(WatchKind::Deleted, renamed, false).await;
        fx.settle().await;
        assert_eq!(fx.state_of("renamed.html").await, [false; 5]);
        assert_eq!(fx.left().await, [false; 5]);
    }

    /// A pass finds the old path of a renamed and edited file missing while the
    /// watcher still holds the rename. Only the rename shows where it went.
    #[tokio::test]
    async fn pass_does_not_overtake_a_rename_the_watcher_still_holds() {
        let fx = RootFixture::new(&["other.html"]).await;
        let (from, to) = (fx.src.join("doc.html"), fx.src.join("renamed.html"));
        std::fs::rename(&from, &to).unwrap();
        std::fs::write(&to, "<html><title>doc</title><body>v2</body></html>").unwrap();
        // The pass waits for twice the debounce, far longer than the report
        // below takes.
        let sink = fx.sink.clone().with_debounce(Duration::from_secs(1));
        let never = RecheckTrigger::Notified(Arc::new(tokio::sync::Notify::new()));
        let pass =
            reconcile_with_recheck(sink, fx.storage.clone(), fx.src.clone(), Vec::new(), never);
        let report = async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            fx.report_renames(vec![(from, to)]).await;
        };
        tokio::join!(pass, report);
        fx.settle().await;
        assert_eq!(fx.left().await, [false; 5]);
        assert_eq!(fx.comment_of("renamed.html").as_deref(), Some("doc.html"));
    }

    /// Renamed and edited before the watcher reported either.
    #[tokio::test]
    async fn rename_with_an_edit_takes_everything_along() {
        let fx = RootFixture::new(&["other.html"]).await;
        let (from, to) = (fx.src.join("doc.html"), fx.src.join("renamed.html"));
        std::fs::rename(&from, &to).unwrap();
        std::fs::write(&to, "<html><title>doc</title><body>v2</body></html>").unwrap();
        fx.report_renames(vec![(from, to)]).await;
        assert_eq!(fx.state_of("renamed.html").await, [true; 5]);
        assert_eq!(fx.left().await, [false; 5]);
        assert_eq!(fx.index_runs("renamed.html"), 1, "the edit is indexed");
    }

    /// A name that is not indexed takes the document out of the index. The file
    /// is still there, so its comments wait for the name to come back.
    #[tokio::test]
    async fn rename_to_an_unindexed_name_and_back_keeps_the_comments() {
        let fx = RootFixture::new(&["other.html"]).await;
        fx.rename(&[("doc.html", "doc.html~")]).await;
        assert_eq!(fx.left().await, [false, true, true, true, false]);
        fx.rename(&[("doc.html~", "doc.html")]).await;
        assert_eq!(fx.left().await, [true, true, true, true, false]);
    }

    /// Moved out of the corpus: gone, like any other delete.
    #[tokio::test]
    async fn file_moved_out_of_the_corpus_is_deleted() {
        let fx = RootFixture::new(&["other.html"]).await;
        let mut events = fx.bus.subscribe();
        let _watcher = fx.watch();
        std::fs::rename(fx.src.join("doc.html"), fx.tmp.path().join("doc.html")).unwrap();
        assert!(wait_event_for_path(&mut events, "artifact.removed", "doc.html", SEC5).await);
        assert_eq!(fx.left().await, [false; 5]);
    }

    /// A renamed (or unmounted) source root makes every path under it missing.
    /// Neither the reconcile pass nor a late watcher event may delete then.
    #[tokio::test]
    async fn renamed_root_keeps_every_document_until_it_is_back() {
        let fx = RootFixture::new(&["other.html"]).await;
        assert_eq!(fx.left().await, [true; 5], "setup");
        let away = fx.tmp.path().join("away");
        std::fs::rename(&fx.src, &away).unwrap();

        let gone = fx.pass().await;
        assert_eq!(gone.deletes_emitted, 0);
        assert_eq!(gone.held_by, Some(LostRoot::Missing));
        assert_eq!(gone.rows_held, 2);
        process_delete_for_test(
            &fx.kb,
            &fx.slug,
            &fx.src,
            &fx.storage,
            &fx.bus,
            &fx.src.join("doc.html"),
            empty_dedup_cache(),
            Some(&fx.review_dir),
            None,
            false,
            None,
        )
        .await;
        assert_eq!(fx.left().await, [true; 5], "while the root is away");

        std::fs::rename(&away, &fx.src).unwrap();
        let back = fx.pass().await;
        assert_eq!(back.deletes_emitted, 0);
        assert_eq!(back.held_by, None);
        assert_eq!(fx.left().await, [true; 5], "after the root came back");
        assert!(fx.has_row("other.html").await);
    }

    /// An unmounted disk leaves an empty mount point. Two passes over it,
    /// because a second one would sweep what a first one had unlinked. The
    /// orphan row shows that the sweep really rests and then runs again.
    #[tokio::test]
    async fn emptied_root_keeps_every_document_across_passes() {
        let fx = RootFixture::new(&["other.html"]).await;
        let orphan = ArtifactId::from_path("never-indexed.html")
            .as_str()
            .to_string();
        fx.storage
            .history_record_open(orphan.clone(), unix_now(), None, "operator".into())
            .await
            .unwrap();
        let away = fx.tmp.path().join("away");
        std::fs::rename(&fx.src, &away).unwrap();
        std::fs::create_dir(&fx.src).unwrap();

        for pass in 1..=2 {
            let empty = fx.pass().await;
            assert_eq!(empty.files_walked, 0, "pass {pass}");
            assert_eq!(empty.deletes_emitted, 0, "pass {pass}");
            assert_eq!(empty.held_by, Some(LostRoot::Empty), "pass {pass}");
            assert_eq!(empty.rows_held, 2, "pass {pass}");
            assert_eq!(fx.left().await, [true; 5], "pass {pass}");
            assert!(fx.has_history(&orphan).await, "no sweep in pass {pass}");
        }

        for name in ["doc.html", "other.html"] {
            std::fs::rename(away.join(name), fx.src.join(name)).unwrap();
        }
        let refilled = fx.pass().await;
        assert_eq!(refilled.files_walked, 2);
        assert_eq!(refilled.deletes_emitted, 0);
        assert_eq!(refilled.held_by, None);
        assert_eq!(fx.left().await, [true; 5], "after the files came back");
        assert!(fx.has_row("other.html").await);
        assert!(!fx.has_history(&orphan).await, "the sweep runs again");
    }

    /// One file deleted unseen from a corpus that still has others goes with
    /// everything tied to it.
    #[tokio::test]
    async fn single_missed_delete_still_removes_everything() {
        let fx = RootFixture::new(&["other.html"]).await;
        let mut events = fx.bus.subscribe();
        std::fs::remove_file(fx.src.join("doc.html")).unwrap();

        let summary = fx.pass().await;
        assert_eq!(summary.deletes_emitted, 1);
        assert_eq!(summary.held_by, None);
        assert!(wait_event_for_path(&mut events, "artifact.removed", "doc.html", SEC5).await);
        assert_eq!(fx.left().await, [false; 5]);
        assert!(fx.has_row("other.html").await, "the other file stays");
    }

    /// The last file of a corpus deleted while the watcher looks on: the event
    /// is proof enough, although it leaves the root empty.
    #[tokio::test]
    async fn last_file_deleted_live_still_removes_everything() {
        use crate::watcher::{Watcher, WatcherConfig};

        let fx = RootFixture::new(&[]).await;
        let mut events = fx.bus.subscribe();
        let _watcher = Watcher::start(
            WatcherConfig::new(fx.kb.clone(), vec![fx.src.clone()])
                .with_debounce(Duration::from_millis(80)),
            fx.sink.clone(),
        )
        .unwrap();
        std::fs::remove_file(fx.src.join("doc.html")).unwrap();

        assert!(wait_event_for_path(&mut events, "artifact.removed", "doc.html", SEC5).await);
        assert_eq!(fx.left().await, [false; 5]);
        let after = fx.pass().await;
        assert_eq!(after.held_by, None, "an empty corpus is not a lost one");
    }

    /// A delete can wait behind a full queue. If the disk is unmounted before
    /// its turn, the missing file proves nothing.
    #[cfg(unix)]
    #[tokio::test]
    async fn queued_delete_is_ignored_once_the_root_is_another_directory() {
        let fx = RootFixture::new(&["other.html"]).await;
        let mut root = RootDevice::of(&fx.src);
        root.id = root.id.map(|(dev, ino)| (dev, ino.wrapping_add(1)));
        let doc = fx.src.join("doc.html");
        std::fs::remove_file(&doc).unwrap();
        fx.sink
            .clone()
            .seeing(root)
            .send(WatchKind::Deleted, doc.clone(), false)
            .await;
        fx.settle().await;
        assert_eq!(fx.left().await, [true; 5]);

        let mut events = fx.bus.subscribe();
        fx.sink
            .clone()
            .seeing(RootDevice::of(&fx.src))
            .send(WatchKind::Deleted, doc, false)
            .await;
        assert!(wait_event_for_path(&mut events, "artifact.removed", "doc.html", SEC5).await);
        assert_eq!(fx.left().await, [false; 5], "same root: a real delete");
    }

    /// The re-check runs seconds after the walk. A disk unmounted in between
    /// makes every fresh file look deleted.
    #[cfg(unix)]
    #[tokio::test]
    async fn recheck_deletes_nothing_once_the_root_is_another_directory() {
        let fx = RootFixture::new(&[]).await;
        std::fs::write(
            fx.src.join("fresh.html"),
            "<html><title>Fresh</title><body>x</body></html>",
        )
        .unwrap();
        let mut events = fx.bus.subscribe();
        let release = Arc::new(tokio::sync::Notify::new());
        let _ = reconcile_with_recheck(
            fx.sink.clone(),
            fx.storage.clone(),
            fx.src.clone(),
            Vec::new(),
            RecheckTrigger::Notified(release.clone()),
        )
        .await;
        assert!(wait_event_for_path(&mut events, "artifact.indexed", "fresh.html", SEC5).await);

        std::fs::rename(&fx.src, fx.tmp.path().join("away")).unwrap();
        std::fs::create_dir(&fx.src).unwrap();
        release.notify_one();
        assert!(wait_event_for_path(&mut events, "watch.delete", "fresh.html", SEC5).await);
        fx.settle().await;
        assert!(fx.has_row("fresh.html").await, "the delete is ignored");
    }

    /// 11 of 20 files gone while nobody looked: kept until the operator says
    /// that they were deleted, then gone with everything tied to them.
    #[tokio::test]
    async fn mass_delete_waits_for_the_operator() {
        let fx = RootFixture::with_20_files().await;
        std::fs::remove_file(fx.src.join("doc.html")).unwrap();
        for i in 1..=10 {
            std::fs::remove_file(fx.src.join(format!("f{i:02}.html"))).unwrap();
        }

        let held = fx.pass().await;
        assert_eq!(held.deletes_emitted, 0);
        assert_eq!(held.held_by, Some(LostRoot::Partial));
        assert_eq!(held.rows_held, 11);
        assert_eq!(fx.left().await, [true; 5]);

        let accepted = fx.pass_with(true).await;
        assert_eq!(accepted.deletes_emitted, 11);
        assert_eq!(accepted.held_by, None);
        fx.settle().await;
        assert_eq!(fx.left().await, [false; 5]);
        assert!(fx.has_row("f11.html").await, "a file that is there stays");

        // One shot: the next loss is held again.
        for i in 11..=19 {
            std::fs::remove_file(fx.src.join(format!("f{i:02}.html"))).unwrap();
        }
        std::fs::remove_file(fx.src.join("last.html")).unwrap();
        let again = fx.pass().await;
        assert_eq!(again.deletes_emitted, 0);
        assert_eq!(again.held_by, Some(LostRoot::Empty));
    }

    /// An emptied corpus is released the same way.
    #[tokio::test]
    async fn emptied_corpus_is_deleted_once_the_operator_accepts() {
        let fx = RootFixture::new(&[]).await;
        std::fs::remove_file(fx.src.join("doc.html")).unwrap();
        assert_eq!(fx.pass().await.held_by, Some(LostRoot::Empty));
        let accepted = fx.pass_with(true).await;
        assert_eq!(accepted.deletes_emitted, 1);
        assert_eq!(accepted.held_by, None);
        fx.settle().await;
        assert_eq!(fx.left().await, [false; 5]);
    }

    /// Half of the files is not a mass delete.
    #[tokio::test]
    async fn half_of_the_files_is_deleted_without_asking() {
        let fx = RootFixture::with_20_files().await;
        std::fs::remove_file(fx.src.join("doc.html")).unwrap();
        for i in 1..=9 {
            std::fs::remove_file(fx.src.join(format!("f{i:02}.html"))).unwrap();
        }
        let summary = fx.pass().await;
        assert_eq!(summary.deletes_emitted, 10);
        assert_eq!(summary.held_by, None);
        fx.settle().await;
        assert_eq!(fx.left().await, [false; 5]);
    }

    /// While files are copied back, fewer and fewer are missing. A pass past
    /// the half mark must not delete the rest, not even after a restart.
    #[tokio::test]
    async fn refill_past_the_half_mark_is_still_held() {
        let mut fx = RootFixture::with_20_files().await;
        let away = fx.tmp.path().join("away");
        std::fs::rename(&fx.src, &away).unwrap();
        std::fs::create_dir(&fx.src).unwrap();
        assert_eq!(fx.pass().await.held_by, Some(LostRoot::Empty));

        for i in 1..=15 {
            let name = format!("f{i:02}.html");
            std::fs::rename(away.join(&name), fx.src.join(&name)).unwrap();
        }
        for restarted in [false, true] {
            if restarted {
                fx.restart();
            }
            let partial = fx.pass().await;
            assert_eq!(partial.deletes_emitted, 0, "restarted: {restarted}");
            assert_eq!(partial.held_by, Some(LostRoot::Partial));
            assert_eq!(partial.rows_held, 5);
        }
        assert_eq!(fx.left().await, [true; 5]);

        for entry in std::fs::read_dir(&away).unwrap() {
            let entry = entry.unwrap();
            std::fs::rename(entry.path(), fx.src.join(entry.file_name())).unwrap();
        }
        assert_eq!(fx.pass().await.held_by, None);
        assert_eq!(fx.left().await, [true; 5]);

        // The hold ended with the last file, so a single delete counts again.
        fx.restart();
        std::fs::remove_file(fx.src.join("doc.html")).unwrap();
        assert_eq!(fx.pass().await.deletes_emitted, 1);
    }

    /// A session capture or a memory write recreates a renamed root with one
    /// new file in it.
    #[tokio::test]
    async fn recreated_root_with_one_new_file_is_held() {
        let fx = RootFixture::with_20_files().await;
        std::fs::rename(&fx.src, fx.tmp.path().join("away")).unwrap();
        std::fs::create_dir(&fx.src).unwrap();
        fx.settle().await;

        let summary = fx.pass().await;
        assert_eq!(summary.files_walked, 1);
        assert_eq!(summary.deletes_emitted, 0);
        assert_eq!(summary.held_by, Some(LostRoot::Partial));
        assert_eq!(fx.left().await, [true; 5]);
    }

    /// A renamed folder: its files are missing under the old paths and on disk
    /// under the new ones. That is no loss, however many of them have rows yet.
    #[test]
    fn a_renamed_folder_needs_no_confirmation() {
        assert!(!needs_confirmation(300, 320, true));
        assert!(needs_confirmation(300, 299, true));
    }

    /// Too small for the limit above: held only if no document has its file
    /// left, and not for one or two.
    #[tokio::test]
    async fn small_corpus_is_held_when_none_of_its_files_is_left() {
        let eight = ["a", "b", "c", "d", "e", "f", "g"].map(|n| format!("{n}.html"));
        let eight = eight.each_ref().map(String::as_str);
        for (others, held) in [(&eight[..], true), (&["a.html"][..], false)] {
            let fx = RootFixture::new(others).await;
            std::fs::rename(&fx.src, fx.tmp.path().join("away")).unwrap();
            std::fs::create_dir(&fx.src).unwrap();
            std::fs::write(
                fx.src.join("new.html"),
                "<html><title>New</title><body>x</body></html>",
            )
            .unwrap();

            let rows = others.len() + 1;
            let summary = fx.pass().await;
            assert_eq!(summary.files_walked, 1);
            if held {
                assert_eq!(summary.held_by, Some(LostRoot::Partial), "{rows} rows");
                assert_eq!(summary.deletes_emitted, 0, "{rows} rows");
                assert_eq!(fx.left().await, [true; 5]);
            } else {
                assert_eq!(summary.held_by, None, "{rows} rows");
                assert_eq!(summary.deletes_emitted, 2, "{rows} rows");
            }
        }
    }

    /// The root is judged after the walk, so files the walk saw do not vouch
    /// for a root that went away since.
    #[tokio::test]
    async fn lost_root_is_judged_after_the_walk() {
        let tmp = tempdir().unwrap();
        let src = tmp.path().join("src");
        std::fs::create_dir(&src).unwrap();
        let file = src.join("a.html");
        std::fs::write(&file, "x").unwrap();
        let walked = HashSet::from([file.clone()]);
        let excluded = ["excluded.html".to_string()];

        assert_eq!(lost_root(&src, &walked, &[], &[]).await, None);
        std::fs::remove_file(&file).unwrap();
        let empty = lost_root(&src, &walked, &[], &excluded).await;
        assert_eq!(empty, Some(LostRoot::Empty));
        let other = src.join("excluded.html");
        std::fs::write(&other, "x").unwrap();
        assert_eq!(lost_root(&src, &walked, &[], &excluded).await, None);
        let unmapped = [other];
        assert_eq!(lost_root(&src, &walked, &unmapped, &[]).await, None);
        std::fs::remove_dir_all(&src).unwrap();
        let missing = lost_root(&src, &walked, &[], &[]).await;
        assert_eq!(missing, Some(LostRoot::Missing));
        std::fs::write(&src, "a file, not a directory").unwrap();
        let missing = lost_root(&src, &walked, &[], &[]).await;
        assert_eq!(missing, Some(LostRoot::Missing));
    }

    #[tokio::test]
    async fn reconcile_emits_synthetic_delete_for_vanished_file() {
        // K2 regression: the W1 reconciler used to call walk_emit_modify
        // only — re-asserting existence but never propagating deletes.
        // A file removed from disk left a phantom row in lance whenever
        // inotify dropped the Remove event (queue overflow being the
        // canonical case W1 was meant to handle).
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let indexer_rx = bus.subscribe();
        let bus_for_indexer = bus.clone();
        let storage_for_indexer = storage.clone();
        let kb_for_indexer = kb.clone();
        let slug_for_indexer = slug.clone();
        let quarantine_for_indexer = quarantine.clone();
        let _indexer = tokio::spawn(async move {
            run(
                kb_for_indexer,
                slug_for_indexer,
                storage_for_indexer,
                bus_for_indexer,
                quarantine_for_indexer,
                indexer_rx,
                None,
                None,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                0,
                Vec::new(),
            )
            .await
        });

        // Plant a file, let it index, then unlink while the watcher is
        // unaware. The reconcile() call must notice and emit synthetic
        // watch.delete; the indexer then removes the row.
        let html_path = tmp.path().join("vanishing.html");
        std::fs::write(
            &html_path,
            "<html><title>Vanishing</title><body>x</body></html>",
        )
        .unwrap();
        // A second file that stays: a root with no file left deletes nothing.
        let staying = tmp.path().join("staying.html");
        std::fs::write(
            &staying,
            "<html><title>Staying</title><body>y</body></html>",
        )
        .unwrap();

        // Drive an initial indexing via reconcile (it emits modify + the
        // indexer picks it up).
        let mut rx = bus.subscribe();
        // reconcile pushes to the sink's mpsc AND mirrors watch.* to the bus;
        // the spawned indexer reads the bus via the run() bridge wrapper, so
        // the mirror drives it. Keep _rx1 alive so blocking_send buffers
        // rather than erroring (the buffered copies are unused here).
        let (tx1, _rx1) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        let _ = reconcile(
            IngestSink::new(tx1, bus.clone(), kb.clone()),
            storage.clone(),
            tmp.path().to_path_buf(),
            Vec::new(),
        )
        .await;

        // Both files, in whatever order the walk sent them.
        let saw_indexed = timeout(Duration::from_secs(5), async {
            let mut missing = vec!["vanishing.html", "staying.html"];
            while !missing.is_empty() {
                match rx.recv().await {
                    Ok(env) if env.type_ == "artifact.indexed" => {
                        let path = env.payload["path"].as_str().unwrap_or("");
                        missing.retain(|name| !path.ends_with(name));
                    }
                    Ok(_) => continue,
                    Err(_) => return false,
                }
            }
            true
        })
        .await
        .unwrap_or(false);
        assert!(saw_indexed, "initial reconcile should index both files");

        // Now delete the file behind the watcher's back, then reconcile
        // again — must emit a synthetic watch.delete.
        std::fs::remove_file(&html_path).unwrap();
        let mut rx2 = bus.subscribe();
        let (tx2, _rx2) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        let summary = reconcile(
            IngestSink::new(tx2, bus.clone(), kb.clone()),
            storage.clone(),
            tmp.path().to_path_buf(),
            Vec::new(),
        )
        .await;
        assert_eq!(summary.files_walked, 1, "only the staying file is left");
        assert_eq!(
            summary.deletes_emitted, 1,
            "vanished file must produce one synthetic delete"
        );

        let saw_delete = timeout(Duration::from_secs(3), async {
            loop {
                match rx2.recv().await {
                    Ok(env) if env.type_ == "watch.delete" => {
                        let path = env.payload["path"].as_str().unwrap_or("");
                        if path.ends_with("vanishing.html") {
                            return true;
                        }
                    }
                    Ok(_) => continue,
                    Err(_) => return false,
                }
            }
        })
        .await
        .unwrap_or(false);
        assert!(
            saw_delete,
            "reconcile must emit a synthetic watch.delete for the unlinked file"
        );
        assert!(
            wait_event_for_path(&mut rx2, "artifact.removed", "vanishing.html", SEC5).await,
            "the vanished file's row must go"
        );
        let staying_key = crate::paths::canonical_abs(&staying)
            .to_string_lossy()
            .into_owned();
        assert!(
            storage
                .get_by_source_path(staying_key)
                .await
                .unwrap()
                .is_some(),
            "the staying file keeps its row"
        );
        assert_eq!(storage.count_rows().await.unwrap(), 1);
    }

    // Portability regression (P2): when the source root is a SYMLINK to the
    // real corpus dir — a symlinked source root, reproduced
    // deterministically here — reconcile must
    // still detect a vanished file. Before the fix it stored a raw `Doc.path`
    // but compared against the canonicalised root, so `starts_with` failed and
    // 0 deletes were emitted.
    // invariant:27 canonical-root
    #[cfg(unix)]
    #[tokio::test]
    async fn reconcile_emits_delete_through_a_symlinked_source_root() {
        let (bus, storage, kb, slug, tmp) = setup().await;

        // real_corpus/ holds the file; link_corpus -> real_corpus is the
        // path we reconcile against (the "raw, symlinked root"). Before the
        // fix the indexed path stayed raw (link_corpus/…) while reconcile
        // canonicalised the root (real_corpus/…), so the prefix check failed.
        let real = tmp.path().join("real_corpus");
        std::fs::create_dir_all(&real).unwrap();
        let link = tmp.path().join("link_corpus");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let quarantine = tmp.path().join("quarantine");
        let indexer_rx = bus.subscribe();
        let _indexer = tokio::spawn(run(
            kb.clone(),
            slug.clone(),
            storage.clone(),
            bus.clone(),
            quarantine,
            indexer_rx,
            None,
            None,
            crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
            crate::vcs::VersionsMode::Off,
            0,
            Vec::new(),
        ));

        let html_path = link.join("page.html");
        std::fs::write(
            &html_path,
            "<html><title>Linked</title><body>x</body></html>",
        )
        .unwrap();
        // A second file that stays: a root with no file left deletes nothing.
        let staying = link.join("staying.html");
        std::fs::write(
            &staying,
            "<html><title>Staying</title><body>y</body></html>",
        )
        .unwrap();

        let mut rx = bus.subscribe();
        let (tx1, _rx1) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        let _ = reconcile(
            IngestSink::new(tx1, bus.clone(), kb.clone()),
            storage.clone(),
            link.clone(),
            Vec::new(),
        )
        .await;
        // Both files, in whatever order the walk sent them.
        let saw_indexed = timeout(Duration::from_secs(5), async {
            let mut missing = vec!["page.html", "staying.html"];
            while !missing.is_empty() {
                match rx.recv().await {
                    Ok(env) if env.type_ == "artifact.indexed" => {
                        let path = env.payload["path"].as_str().unwrap_or("");
                        missing.retain(|name| !path.ends_with(name));
                    }
                    Ok(_) => continue,
                    Err(_) => return false,
                }
            }
            true
        })
        .await
        .unwrap_or(false);
        assert!(saw_indexed, "files under a symlinked root should index");

        std::fs::remove_file(&html_path).unwrap();
        let mut rx2 = bus.subscribe();
        let (tx2, _rx2) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        let summary = reconcile(
            IngestSink::new(tx2, bus.clone(), kb.clone()),
            storage.clone(),
            link.clone(),
            Vec::new(),
        )
        .await;
        assert_eq!(
            summary.deletes_emitted, 1,
            "vanished file under a symlinked root must still emit one delete"
        );
        assert!(
            wait_event_for_path(&mut rx2, "artifact.removed", "page.html", SEC5).await,
            "the vanished file's row must go"
        );
        let staying_key = crate::paths::canonical_abs(&staying)
            .to_string_lossy()
            .into_owned();
        assert!(
            storage
                .get_by_source_path(staying_key)
                .await
                .unwrap()
                .is_some(),
            "the staying file keeps its row"
        );
    }

    // Perf regression: reconcile pulls the narrow `(path, mtime_unix)`
    // projection (`list_reconcile_rows`) to build the producer-side dedup
    // map. This pins that the mtime half of the tuple still drives the G5
    // dedup end-to-end — an unchanged file must NOT re-emit `watch.modify`
    // on a second reconcile pass (if the projection dropped/misread mtime,
    // the map would be empty and every pass would re-emit).
    #[tokio::test]
    async fn reconcile_dedups_unchanged_file_via_narrow_mtime_projection() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let indexer_rx = bus.subscribe();
        let _indexer = tokio::spawn(run(
            kb.clone(),
            slug.clone(),
            storage.clone(),
            bus.clone(),
            quarantine,
            indexer_rx,
            None,
            None,
            crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
            crate::vcs::VersionsMode::Off,
            0,
            Vec::new(),
        ));

        let html_path = tmp.path().join("steady.html");
        std::fs::write(
            &html_path,
            "<html><title>Steady</title><body>x</body></html>",
        )
        .unwrap();

        // First reconcile: dedup MISS (no stored mtime yet) → emits modify;
        // the indexer indexes the file and stores its on-disk mtime.
        let mut rx = bus.subscribe();
        let (tx1, _rx1) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        let _ = reconcile(
            IngestSink::new(tx1, bus.clone(), kb.clone()),
            storage.clone(),
            tmp.path().to_path_buf(),
            Vec::new(),
        )
        .await;
        let saw_indexed = timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "artifact.indexed" => {
                        if env.payload["path"]
                            .as_str()
                            .unwrap_or("")
                            .ends_with("steady.html")
                        {
                            return true;
                        }
                    }
                    Ok(_) => continue,
                    Err(_) => return false,
                }
            }
        })
        .await
        .unwrap_or(false);
        assert!(saw_indexed, "initial reconcile should index the file");

        // Second reconcile, file byte- and mtime-unchanged: the stored mtime
        // (via list_reconcile_rows) must match disk and skip the re-emit.
        let mut rx2 = bus.subscribe();
        let (tx2, _rx2) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        let summary = reconcile(
            IngestSink::new(tx2, bus.clone(), kb.clone()),
            storage.clone(),
            tmp.path().to_path_buf(),
            Vec::new(),
        )
        .await;
        assert_eq!(summary.files_walked, 1, "the file is still on disk");
        assert_eq!(summary.deletes_emitted, 0, "nothing vanished");

        // No watch.modify for the unchanged file within a short window —
        // proof the narrow projection carried mtime and the dedup fired.
        let saw_modify = timeout(Duration::from_millis(500), async {
            loop {
                match rx2.recv().await {
                    Ok(env) if env.type_ == "watch.modify" => {
                        if env.payload["path"]
                            .as_str()
                            .unwrap_or("")
                            .ends_with("steady.html")
                        {
                            return true;
                        }
                    }
                    Ok(_) => continue,
                    Err(_) => return false,
                }
            }
        })
        .await
        .unwrap_or(false);
        assert!(
            !saw_modify,
            "unchanged file must be deduped (no re-emit) on the second reconcile"
        );
    }

    // ---- X1 (v0.24) — configurable indexable-extension map ----

    /// Build an [`ExtensionMap`] from `(ext, pipeline)` pairs (test helper).
    fn ext_map(pairs: &[(&str, &str)]) -> crate::extmap::ExtensionMap {
        crate::extmap::ExtensionMap::from_config(
            &pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        )
        .unwrap()
    }

    /// X1 (test b) — a `txt = "markdown"` mapping indexes a `.txt` file
    /// end-to-end THROUGH the Markdown pipeline: the walk gate accepts `.txt`
    /// (sink-carried map) and `index_file` renders it via `extract_markdown`
    /// (indexer-carried map), so the `# H1` becomes the doc title — which the
    /// HTML pipeline would never produce for raw markdown text.
    #[tokio::test]
    async fn txt_mapped_to_markdown_indexes_via_markdown_pipeline() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let map = ext_map(&[("txt", "markdown"), ("html", "html")]);

        // Drive `run_with_ingest` directly so the parse dispatch sees the
        // custom map; reconcile pushes through a sink carrying the SAME map.
        let (tx, rx) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        let indexer = tokio::spawn(run_with_ingest(
            kb.clone(),
            slug.clone(),
            storage.clone(),
            bus.clone(),
            quarantine,
            rx,
            None,
            None,
            None,
            crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
            crate::vcs::VersionsMode::Off,
            Arc::new(crate::metrics::PipelineMetrics::disabled()),
            false,
            map.clone(),
            crate::exclusions::IngestGate::default(),
            empty_dedup_cache(),
        ));

        let txt_path = tmp.path().join("note.txt");
        std::fs::write(&txt_path, "# Hello Txt\n\nbody of the note\n").unwrap();

        let mut rx_evt = bus.subscribe();
        let sink =
            IngestSink::new(tx.clone(), bus.clone(), kb.clone()).with_extensions(map.clone());
        let summary = reconcile(sink, storage.clone(), tmp.path().to_path_buf(), Vec::new()).await;
        assert_eq!(
            summary.files_walked, 1,
            "the .txt file must pass the extension-map ingest gate"
        );

        let indexed = timeout(Duration::from_secs(5), async {
            loop {
                match rx_evt.recv().await {
                    Ok(env)
                        if env.type_ == "artifact.indexed"
                            && env.payload["path"]
                                .as_str()
                                .unwrap_or("")
                                .ends_with("note.txt") =>
                    {
                        return true
                    }
                    Ok(_) => continue,
                    Err(_) => return false,
                }
            }
        })
        .await
        .unwrap_or(false);
        assert!(indexed, ".txt mapped to markdown must index end-to-end");

        // Proof of the Markdown pipeline: title derived from the `# H1`.
        storage.ensure_fts_index().await.unwrap();
        let hits = storage.bm25_query("hello".into(), 5, false).await.unwrap();
        assert!(
            hits.iter().any(|h| h.title == "Hello Txt"),
            "markdown pipeline must derive the title from the `# H1`; got {:?}",
            hits.iter().map(|h| h.title.clone()).collect::<Vec<_>>()
        );

        drop(tx);
        let _ = timeout(Duration::from_secs(5), indexer).await;
    }

    /// X1 (test c) — THE TRAP: shrinking the map must DELETE now-unindexable
    /// stored docs even though the file still exists on disk. A `.txt` indexed
    /// under a wide map, then a reconcile under the default map (no `txt`),
    /// must route the de-mapped-but-existing file to the R2 Full cascade
    /// (its lance row is gone afterwards) — the `try_exists` guard alone would
    /// keep it forever.
    #[tokio::test]
    async fn map_shrink_deletes_now_unindexable_doc() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let wide = ext_map(&[("txt", "markdown"), ("html", "html")]);

        // The running indexer's PARSE map can stay `wide` — the delete path
        // never consults it; the SHRINK is expressed by the reconcile sink's
        // map below.
        let (tx, rx) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        let indexer = tokio::spawn(run_with_ingest(
            kb.clone(),
            slug.clone(),
            storage.clone(),
            bus.clone(),
            quarantine,
            rx,
            None,
            None,
            None,
            crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
            crate::vcs::VersionsMode::Off,
            Arc::new(crate::metrics::PipelineMetrics::disabled()),
            false,
            wide.clone(),
            crate::exclusions::IngestGate::default(),
            empty_dedup_cache(),
        ));

        let txt_path = tmp.path().join("ephemeral.txt");
        std::fs::write(&txt_path, "# Ephemeral\n\nbody\n").unwrap();

        // Index it under the wide map.
        let mut rx_idx = bus.subscribe();
        let sink_wide =
            IngestSink::new(tx.clone(), bus.clone(), kb.clone()).with_extensions(wide.clone());
        let _ = reconcile(
            sink_wide,
            storage.clone(),
            tmp.path().to_path_buf(),
            Vec::new(),
        )
        .await;
        let indexed = timeout(Duration::from_secs(5), async {
            loop {
                match rx_idx.recv().await {
                    Ok(env)
                        if env.type_ == "artifact.indexed"
                            && env.payload["path"]
                                .as_str()
                                .unwrap_or("")
                                .ends_with("ephemeral.txt") =>
                    {
                        return true
                    }
                    Ok(_) => continue,
                    Err(_) => return false,
                }
            }
        })
        .await
        .unwrap_or(false);
        assert!(indexed, "the .txt must index under the wide map first");
        assert_eq!(storage.count_rows().await.unwrap(), 1, "one row present");

        // SHRINK: reconcile with the DEFAULT map (no `txt`). The walk now skips
        // ephemeral.txt, so it's absent from `seen_paths`; the delete pass sees
        // it exists-but-de-mapped and emits a synthetic delete. The file is
        // still on disk, so it routes through the KeepUserData cascade — the
        // lance ROW is still dropped (asserted below), which is all this test
        // (no comments) observes; the sidecar-survival property has its own
        // test (`map_shrink_keeps_review_sidecar_for_present_file`).
        let mut rx_del = bus.subscribe();
        let sink_default = IngestSink::new(tx.clone(), bus.clone(), kb.clone()); // default map
        let summary = reconcile(
            sink_default,
            storage.clone(),
            tmp.path().to_path_buf(),
            Vec::new(),
        )
        .await;
        assert_eq!(
            summary.files_walked, 0,
            "the de-mapped .txt is no longer walked as indexable"
        );
        assert_eq!(
            summary.deletes_emitted, 1,
            "a map shrink must emit one synthetic delete for the de-mapped file"
        );

        let removed = timeout(Duration::from_secs(5), async {
            loop {
                match rx_del.recv().await {
                    Ok(env)
                        if env.type_ == "artifact.removed"
                            && env.payload["path"]
                                .as_str()
                                .unwrap_or("")
                                .ends_with("ephemeral.txt") =>
                    {
                        return true
                    }
                    Ok(_) => continue,
                    Err(_) => return false,
                }
            }
        })
        .await
        .unwrap_or(false);
        assert!(removed, "the de-mapped doc must be removed via the cascade");
        assert_eq!(
            storage.count_rows().await.unwrap(),
            0,
            "map shrink must delete the now-unindexable row (THE TRAP fix)"
        );
        // The file itself is untouched on disk — only the index row is gone.
        assert!(
            txt_path.exists(),
            "the shrink deletes the ROW, not the file"
        );

        drop(tx);
        let _ = timeout(Duration::from_secs(5), indexer).await;
    }

    /// X1 (test d) — a map SHRINK of a file that is STILL ON DISK must NOT
    /// destroy its `.review` comment sidecar. The de-mapped-but-present file
    /// routes through the KeepUserData cascade (not Full), so the lance row
    /// leaves the index (the TRAP fix stands) while the non-re-derivable
    /// comments survive — re-widening the map brings the doc, and its comments,
    /// back. Without this, an operator who narrows a per-kb map (e.g. adds
    /// `txt = "markdown"` not realising per-kb REPLACES) would silently and
    /// permanently lose every existing artifact's comments.
    #[tokio::test]
    async fn map_shrink_keeps_review_sidecar_for_present_file() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let review_dir = tmp.path().join(".review");
        std::fs::create_dir_all(&review_dir).unwrap();
        let review_lock = Arc::new(tokio::sync::Mutex::new(()));
        let wide = ext_map(&[("txt", "markdown"), ("html", "html")]);

        // Indexer with the review_dir + review_lock wired so the cascade's fs
        // cleanup is ACTIVE (a Full cascade would reap the sidecar; KeepUserData
        // must not).
        let (tx, rx) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        let indexer = tokio::spawn(run_with_ingest(
            kb.clone(),
            slug.clone(),
            storage.clone(),
            bus.clone(),
            quarantine,
            rx,
            None,
            Some(review_dir.clone()),
            Some(review_lock.clone()),
            crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
            crate::vcs::VersionsMode::Off,
            Arc::new(crate::metrics::PipelineMetrics::disabled()),
            false,
            wide.clone(),
            crate::exclusions::IngestGate::default(),
            empty_dedup_cache(),
        ));

        let txt_path = tmp.path().join("commented.txt");
        std::fs::write(&txt_path, "# Commented\n\nbody\n").unwrap();

        // Index under the wide map, capturing the artifact_id the pipeline
        // assigns (the SAME id `process_delete` will derive for the sidecar).
        let mut rx_idx = bus.subscribe();
        let sink_wide =
            IngestSink::new(tx.clone(), bus.clone(), kb.clone()).with_extensions(wide.clone());
        let _ = reconcile(
            sink_wide,
            storage.clone(),
            tmp.path().to_path_buf(),
            Vec::new(),
        )
        .await;
        let artifact_id = timeout(Duration::from_secs(5), async {
            loop {
                match rx_idx.recv().await {
                    Ok(env)
                        if env.type_ == "artifact.indexed"
                            && env.payload["path"]
                                .as_str()
                                .unwrap_or("")
                                .ends_with("commented.txt") =>
                    {
                        return env.payload["artifact_id"].as_str().map(String::from);
                    }
                    Ok(_) => continue,
                    Err(_) => return None,
                }
            }
        })
        .await
        .ok()
        .flatten()
        .expect("the .txt must index under the wide map first");
        assert_eq!(storage.count_rows().await.unwrap(), 1);

        // Drop a `.review/<id>.json` comment sidecar for the indexed doc.
        let sidecar = review_dir.join(format!("{artifact_id}.json"));
        std::fs::write(&sidecar, "{\"schema\":\"kb-comments/1\"}").unwrap();
        assert!(sidecar.exists());

        // SHRINK: reconcile under the DEFAULT map (no `txt`). commented.txt is
        // still on disk but de-mapped → KeepUserData cascade.
        let mut rx_del = bus.subscribe();
        let sink_default = IngestSink::new(tx.clone(), bus.clone(), kb.clone());
        let summary = reconcile(
            sink_default,
            storage.clone(),
            tmp.path().to_path_buf(),
            Vec::new(),
        )
        .await;
        assert_eq!(summary.deletes_emitted, 1);

        let removed = timeout(Duration::from_secs(5), async {
            loop {
                match rx_del.recv().await {
                    Ok(env)
                        if env.type_ == "artifact.removed"
                            && env.payload["path"]
                                .as_str()
                                .unwrap_or("")
                                .ends_with("commented.txt") =>
                    {
                        return true
                    }
                    Ok(_) => continue,
                    Err(_) => return false,
                }
            }
        })
        .await
        .unwrap_or(false);
        assert!(removed, "the de-mapped doc must leave the index");
        assert_eq!(
            storage.count_rows().await.unwrap(),
            0,
            "the index row still goes (TRAP fix intact)"
        );
        // THE FIX: the comment sidecar SURVIVES — the file is still on disk and
        // re-widening the map must restore its comments. A Full cascade here
        // would have reaped it.
        assert!(
            sidecar.exists(),
            "a map shrink of a still-present file must KEEP its .review sidecar"
        );
        assert!(txt_path.exists(), "the file itself is untouched");

        drop(tx);
        let _ = timeout(Duration::from_secs(5), indexer).await;
    }

    /// W0.8 — regression for a LIVE DATA-LOSS bug: a genuine content edit
    /// (an atomic temp-file+rename replace, or a burst of rapid saves) must
    /// NEVER destroy the `.review` comment sidecar. Drives the REAL watcher
    /// (`crate::watcher::Watcher`, not a synthetic `bus.emit`) so the test
    /// exercises whatever event shape `notify`/`notify-debouncer-full`
    /// actually synthesizes for these two edit patterns — both are confirmed
    /// prod repros (2026-07-15: 13 Edit-tool saves to
    /// corpus-a/dogfood-test-plan-2026-07.html deleted its sidecar,
    /// unlogged, with reconcile's deletes=0 proving the drop was event-
    /// driven, not the reconcile walk; 2026-07-17: burst edits + a
    /// `just ship` corpus rebuild — temp-file+rename atomic replace —
    /// dropped a sidecar with 7 resolved threads on research/read-first-ide.html).
    #[tokio::test]
    async fn atomic_replace_and_burst_edits_preserve_review_sidecar() {
        use crate::review::{Anchor, Author, Comment, CommentStatus, ReviewFile};
        use crate::watcher::{Watcher, WatcherConfig};
        use chrono::Utc;

        let (bus, storage, kb, slug, tmp) = setup().await;
        let review_dir = tmp.path().join(".review");
        std::fs::create_dir_all(&review_dir).unwrap();
        let review_lock = Arc::new(tokio::sync::Mutex::new(()));

        let (tx, rx) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        let indexer = tokio::spawn(run_with_ingest(
            kb.clone(),
            slug.clone(),
            storage.clone(),
            bus.clone(),
            tmp.path().join("quarantine"),
            rx,
            None,
            Some(review_dir.clone()),
            Some(review_lock.clone()),
            crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
            crate::vcs::VersionsMode::Off,
            Arc::new(crate::metrics::PipelineMetrics::disabled()),
            false,
            crate::extmap::ExtensionMap::default(),
            crate::exclusions::IngestGate::default(),
            empty_dedup_cache(),
        ));

        let sink = IngestSink::new(tx.clone(), bus.clone(), kb.clone());
        let html_path = tmp.path().join("dogfood-test-plan-2026-07.html");
        std::fs::write(
            &html_path,
            "<html><body><section id=\"s1\"><h2>One</h2><p>v1</p></section></body></html>",
        )
        .unwrap();
        let id = crate::ids::ArtifactId::from_path("dogfood-test-plan-2026-07.html");

        // Real watcher, not a synthetic `bus.emit` — the whole point is to
        // exercise the actual fs-event shape a temp-file+rename replace and
        // a burst of rapid saves produce.
        let mut rx_bus = bus.subscribe();
        let _watcher = Watcher::start(
            WatcherConfig::new(kb.clone(), vec![tmp.path().to_path_buf()])
                .with_debounce(Duration::from_millis(80)),
            sink.clone(),
        )
        .unwrap();
        wait_for_indexed(&mut rx_bus, id.as_str()).await;

        // Seed a review file with 7 resolved threads (mirrors the 2026-07-17
        // incident) via the module API directly — no HTTP.
        let mut review = ReviewFile::empty_skeleton(&kb, id.as_str(), "dogfood");
        for i in 0..7 {
            review.comments.push(Comment {
                id: format!("c{i}"),
                status: CommentStatus::Resolved,
                file: id.as_str().to_string(),
                file_label: "main".into(),
                anchor: Anchor::Section {
                    id: "s1".into(),
                    tag: Some("section".into()),
                    snippet: None,
                },
                author: Author::You,
                body: format!("thread {i}"),
                created_at: Utc::now(),
                edited_at: None,
                replies: vec![],
                choices: vec![],
                attachments: vec![],
                user: None,
                tags: Vec::new(),
                private: false,
            });
        }
        let review_path = review_dir.join(format!("{}.json", id.as_str()));
        crate::review::save_atomic(&review_path, &review, None).unwrap();
        assert!(review_path.exists());

        // (a) burst-modify: several rapid in-place saves — the Edit-tool shape.
        for i in 0..8 {
            std::fs::write(
                &html_path,
                format!(
                    "<html><body><section id=\"s1\"><h2>One</h2><p>v{i}</p></section></body></html>"
                ),
            )
            .unwrap();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // (b) atomic temp-file + rename replace — the `just ship` build
        // pipeline shape (write to a sibling temp file, then rename it over
        // the target so readers never observe a torn write).
        let tmp_replace = tmp.path().join(".dogfood-test-plan-2026-07.html.tmp");
        std::fs::write(
            &tmp_replace,
            "<html><body><section id=\"s1\"><h2>One</h2><p>rebuilt</p></section></body></html>",
        )
        .unwrap();
        std::fs::rename(&tmp_replace, &html_path).unwrap();

        // Let the watcher/debouncer/indexer settle: wait for at least one
        // more artifact.indexed for this id after the rewrites, then give a
        // further margin for any trailing delete a coalesced event pair
        // might still queue behind it.
        let _ = timeout(Duration::from_secs(5), async {
            loop {
                match rx_bus.recv().await {
                    Ok(env)
                        if env.type_ == "artifact.indexed"
                            && env.payload["artifact_id"].as_str() == Some(id.as_str()) =>
                    {
                        return;
                    }
                    Ok(_) => continue,
                    Err(_) => return,
                }
            }
        })
        .await;
        tokio::time::sleep(Duration::from_millis(500)).await;

        assert!(
            review_path.exists(),
            "the review sidecar must survive a source rewrite via burst edits + an atomic \
             temp-file+rename replace (2026-07-15 / 2026-07-17 data-loss repro)"
        );
        let reloaded = crate::review::load(&review_path)
            .unwrap()
            .expect("review file must still parse");
        assert_eq!(
            reloaded.comments.len(),
            7,
            "all 7 resolved threads must survive intact"
        );
        assert!(
            reloaded
                .comments
                .iter()
                .all(|c| c.status == CommentStatus::Resolved),
            "thread resolution state must be unchanged"
        );

        drop(tx);
        let _ = timeout(SEC5, indexer).await;
    }

    /// W0.8 companion — a TRUE delete (the file is actually gone) must still
    /// run the Full cascade and reap the `.review` sidecar; the re-stat
    /// guard added for the bug above must not turn genuine deletes into
    /// silent no-ops (requirement: no behavior change for true deletions).
    #[tokio::test]
    async fn genuine_delete_still_removes_review_sidecar() {
        use crate::review::{Anchor, Author, Comment, CommentStatus, ReviewFile};
        use crate::watcher::{Watcher, WatcherConfig};
        use chrono::Utc;

        let (bus, storage, kb, slug, tmp) = setup().await;
        let review_dir = tmp.path().join(".review");
        std::fs::create_dir_all(&review_dir).unwrap();
        let review_lock = Arc::new(tokio::sync::Mutex::new(()));

        let (tx, rx) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        let indexer = tokio::spawn(run_with_ingest(
            kb.clone(),
            slug.clone(),
            storage.clone(),
            bus.clone(),
            tmp.path().join("quarantine"),
            rx,
            None,
            Some(review_dir.clone()),
            Some(review_lock.clone()),
            crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
            crate::vcs::VersionsMode::Off,
            Arc::new(crate::metrics::PipelineMetrics::disabled()),
            false,
            crate::extmap::ExtensionMap::default(),
            crate::exclusions::IngestGate::default(),
            empty_dedup_cache(),
        ));

        let sink = IngestSink::new(tx.clone(), bus.clone(), kb.clone());
        let html_path = tmp.path().join("doomed-for-real.html");
        std::fs::write(&html_path, "<html><body>bye</body></html>").unwrap();
        let id = crate::ids::ArtifactId::from_path("doomed-for-real.html");

        let mut rx_bus = bus.subscribe();
        let _watcher = Watcher::start(
            WatcherConfig::new(kb.clone(), vec![tmp.path().to_path_buf()])
                .with_debounce(Duration::from_millis(80)),
            sink.clone(),
        )
        .unwrap();
        wait_for_indexed(&mut rx_bus, id.as_str()).await;

        let mut review = ReviewFile::empty_skeleton(&kb, id.as_str(), "doomed");
        review.comments.push(Comment {
            id: "c0".into(),
            status: CommentStatus::Open,
            file: id.as_str().to_string(),
            file_label: "main".into(),
            anchor: Anchor::Section {
                id: "s1".into(),
                tag: Some("section".into()),
                snippet: None,
            },
            author: Author::You,
            body: "still open".into(),
            created_at: Utc::now(),
            edited_at: None,
            replies: vec![],
            choices: vec![],
            attachments: vec![],
            user: None,
            tags: Vec::new(),
            private: false,
        });
        let review_path = review_dir.join(format!("{}.json", id.as_str()));
        crate::review::save_atomic(&review_path, &review, None).unwrap();
        assert!(review_path.exists());

        std::fs::remove_file(&html_path).unwrap();

        let removed = timeout(Duration::from_secs(5), async {
            loop {
                match rx_bus.recv().await {
                    Ok(env)
                        if env.type_ == "artifact.removed"
                            && env.payload["artifact_id"].as_str() == Some(id.as_str()) =>
                    {
                        return true;
                    }
                    Ok(_) => continue,
                    Err(_) => return false,
                }
            }
        })
        .await
        .unwrap_or(false);
        assert!(removed, "a genuine unlink must still fire artifact.removed");

        // Give the fs a beat in case of a scheduling race with the assertion.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            !review_path.exists(),
            "a TRUE delete must still reap the review sidecar (no behavior regression)"
        );

        drop(tx);
        let _ = timeout(SEC5, indexer).await;
    }

    /// The comments of a folder's files follow it to its new name and back.
    #[tokio::test]
    async fn folder_rename_and_back_keeps_the_review_sidecar() {
        use crate::review::{Anchor, Author, Comment, CommentStatus, ReviewFile};
        use crate::watcher::{Watcher, WatcherConfig};
        use chrono::Utc;

        let (bus, storage, kb, slug, tmp) = setup().await;
        let review_dir = tmp.path().join(".review");
        std::fs::create_dir_all(&review_dir).unwrap();

        let (tx, rx) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        let indexer = tokio::spawn(run_with_ingest(
            kb.clone(),
            slug.clone(),
            storage.clone(),
            bus.clone(),
            tmp.path().join("quarantine"),
            rx,
            None,
            Some(review_dir.clone()),
            Some(Arc::new(tokio::sync::Mutex::new(()))),
            crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
            crate::vcs::VersionsMode::Off,
            Arc::new(crate::metrics::PipelineMetrics::disabled()),
            false,
            crate::extmap::ExtensionMap::default(),
            crate::exclusions::IngestGate::default(),
            empty_dedup_cache(),
        ));

        let old_dir = tmp.path().join("old");
        let new_dir = tmp.path().join("new");
        let loaded = |id: &crate::ids::ArtifactId| {
            crate::review::load(&review_dir.join(format!("{}.json", id.as_str()))).unwrap()
        };
        std::fs::create_dir(&old_dir).unwrap();
        std::fs::write(old_dir.join("a.html"), "<html><body>a</body></html>").unwrap();
        let old_id = crate::ids::ArtifactId::from_path("old/a.html");
        let new_id = crate::ids::ArtifactId::from_path("new/a.html");

        let mut rx_bus = bus.subscribe();
        let watcher = Watcher::start(
            WatcherConfig::new(kb.clone(), vec![tmp.path().to_path_buf()])
                .with_debounce(Duration::from_millis(80)),
            IngestSink::new(tx, bus.clone(), kb.clone()),
        )
        .unwrap();
        wait_for_indexed(&mut rx_bus, old_id.as_str()).await;

        let mut review = ReviewFile::empty_skeleton(&kb, old_id.as_str(), "a");
        review.comments.push(Comment {
            id: "c0".into(),
            status: CommentStatus::Open,
            file: old_id.as_str().to_string(),
            file_label: "main".into(),
            anchor: Anchor::Section {
                id: "s1".into(),
                tag: Some("section".into()),
                snippet: None,
            },
            author: Author::You,
            body: "keep me".into(),
            created_at: Utc::now(),
            edited_at: None,
            replies: vec![],
            choices: vec![],
            attachments: vec![],
            user: None,
            tags: Vec::new(),
            private: false,
        });
        let review_path = review_dir.join(format!("{}.json", old_id.as_str()));
        crate::review::save_atomic(&review_path, &review, None).unwrap();

        std::fs::rename(&old_dir, &new_dir).unwrap();
        wait_for_indexed(&mut rx_bus, new_id.as_str()).await;
        let there = loaded(&new_id).expect("the comments follow the folder");
        assert_eq!(there.comments[0].body, "keep me");
        assert_eq!(there.artifact.id, new_id.as_str());
        assert!(loaded(&old_id).is_none(), "nothing stays under the old id");

        std::fs::rename(&new_dir, &old_dir).unwrap();
        wait_for_indexed(&mut rx_bus, old_id.as_str()).await;
        let kept = loaded(&old_id).expect("the comments must survive the rename and back");
        assert_eq!(kept.comments.len(), 1);
        assert_eq!(kept.comments[0].body, "keep me");

        drop(watcher);
        let _ = timeout(SEC5, indexer).await;
    }

    async fn setup() -> (
        Arc<EventBus>,
        StorageHandle,
        KbName,
        SourceSlug,
        tempfile::TempDir,
    ) {
        let tmp = tempdir().unwrap();
        let lance = tmp.path().join("lance");
        let sqlite = tmp.path().join("index.db");
        let storage = StorageActor::spawn(lance, sqlite, None).await.unwrap();
        let bus = Arc::new(EventBus::default());
        let kb = KbName::new("smoke").unwrap();
        let slug = SourceSlug::from_path(tmp.path());
        storage
            .upsert_source(slug.clone(), tmp.path().to_path_buf(), unix_now())
            .await
            .unwrap();
        (bus, storage, kb, slug, tmp)
    }

    /// X2 test helper — spawn `run_with_ingest` with the default map and the
    /// given SHARED gate (the same one the test's sink carries).
    fn spawn_gated_indexer(
        bus: &Arc<EventBus>,
        storage: &StorageHandle,
        kb: &KbName,
        slug: &SourceSlug,
        tmp: &tempfile::TempDir,
        gate: crate::exclusions::IngestGate,
    ) -> (mpsc::Sender<WatchWork>, tokio::task::JoinHandle<()>) {
        let (tx, rx) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        let handle = tokio::spawn(run_with_ingest(
            kb.clone(),
            slug.clone(),
            storage.clone(),
            bus.clone(),
            tmp.path().join("quarantine"),
            rx,
            None,
            None,
            None,
            crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
            crate::vcs::VersionsMode::Off,
            Arc::new(crate::metrics::PipelineMetrics::disabled()),
            false,
            crate::extmap::ExtensionMap::default(),
            gate,
            empty_dedup_cache(),
        ));
        (tx, handle)
    }

    /// X2 test — generous positive-assertion timeout.
    const SEC5: Duration = Duration::from_secs(5);

    /// X2 test helper — await a bus event of `type_` whose payload `path`
    /// ends with `suffix`, within `wait`. `false` on timeout.
    async fn wait_event_for_path(
        rx: &mut tokio::sync::broadcast::Receiver<crate::types::Envelope>,
        type_: &str,
        suffix: &str,
        wait: Duration,
    ) -> bool {
        timeout(wait, async {
            loop {
                match rx.recv().await {
                    Ok(env)
                        if env.type_ == type_
                            && env.payload["path"].as_str().unwrap_or("").ends_with(suffix) =>
                    {
                        return true
                    }
                    Ok(_) => continue,
                    Err(_) => return false,
                }
            }
        })
        .await
        .unwrap_or(false)
    }

    /// X2 GOLDEN — the per-file exclusion lifecycle, end to end:
    /// exclude → the doc leaves the index (row count = gallery counts),
    /// search, and the dedup cache; a subsequent ingest event for it is
    /// IGNORED (the `prepare_doc` gate — the per-item backstop); un-exclude →
    /// the forced nudge reindexes it and search finds it again.
    #[tokio::test]
    async fn exclusion_lifecycle_excludes_ignores_events_and_reincludes() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let gate = crate::exclusions::IngestGate::default();
        let (tx, indexer) = spawn_gated_indexer(&bus, &storage, &kb, &slug, &tmp, gate.clone());
        let sink = IngestSink::new(tx.clone(), bus.clone(), kb.clone()).with_gate(gate.clone());

        let keep = tmp.path().join("keep.html");
        let excludee = tmp.path().join("drop.html");
        std::fs::write(
            &keep,
            "<html><title>Keep</title><body>evergreen body</body></html>",
        )
        .unwrap();
        std::fs::write(
            &excludee,
            "<html><title>Drop</title><body>ephemeralword body</body></html>",
        )
        .unwrap();

        let mut rx_idx = bus.subscribe();
        sink.send(WatchKind::Created, keep.clone(), false).await;
        sink.send(WatchKind::Created, excludee.clone(), false).await;
        assert!(
            wait_event_for_path(&mut rx_idx, "artifact.indexed", "keep.html", SEC5).await,
            "keep.html must index"
        );
        assert!(
            wait_event_for_path(&mut rx_idx, "artifact.indexed", "drop.html", SEC5).await,
            "drop.html must index"
        );
        assert_eq!(storage.count_rows().await.unwrap(), 2);
        storage.ensure_fts_index().await.unwrap();
        let hits = storage
            .bm25_query("ephemeralword".into(), 5, false)
            .await
            .unwrap();
        assert!(!hits.is_empty(), "excludee searchable before exclusion");

        // EXCLUDE — sqlite row + gate entry + the exclusion-shaped delete
        // through the ingest channel (KeepUserData cascade, artifact.removed).
        let mut rx_rm = bus.subscribe();
        let added = crate::exclusions::exclude_file(
            &storage,
            &sink,
            tmp.path(),
            "drop.html",
            Some("too noisy".into()),
        )
        .await
        .unwrap();
        assert!(added, "first exclusion reports added");
        assert!(
            wait_event_for_path(&mut rx_rm, "artifact.removed", "drop.html", SEC5).await,
            "exclusion must emit artifact.removed"
        );
        assert_eq!(
            storage.count_rows().await.unwrap(),
            1,
            "excluded doc leaves the index (gallery counts drop)"
        );
        let hits = storage
            .bm25_query("ephemeralword".into(), 5, false)
            .await
            .unwrap();
        assert!(hits.is_empty(), "excluded doc must vanish from search");
        let rows = storage.list_exclusions().await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].path, "drop.html");
        assert_eq!(rows[0].note.as_deref(), Some("too noisy"));

        // An ingest event for the excluded file is IGNORED: it flows to
        // `prepare_doc`, whose top gate returns the Ok(None) skip — no
        // artifact.indexed, no row.
        let mut rx_ig = bus.subscribe();
        sink.send(WatchKind::Modified, excludee.clone(), false)
            .await;
        assert!(
            !wait_event_for_path(
                &mut rx_ig,
                "artifact.indexed",
                "drop.html",
                Duration::from_millis(800)
            )
            .await,
            "an event for an excluded file must not reindex it"
        );
        assert_eq!(storage.count_rows().await.unwrap(), 1, "still excluded");

        // UN-EXCLUDE — row + gate entry go; the forced nudge reindexes.
        let mut rx_back = bus.subscribe();
        let removed = crate::exclusions::include_file(&storage, &sink, tmp.path(), "drop.html")
            .await
            .unwrap();
        assert!(removed, "include reports removal");
        assert!(
            wait_event_for_path(&mut rx_back, "artifact.indexed", "drop.html", SEC5).await,
            "re-include must trigger an immediate reindex"
        );
        assert_eq!(storage.count_rows().await.unwrap(), 2, "doc is back");
        assert!(storage.list_exclusions().await.unwrap().is_empty());
        let hits = storage
            .bm25_query("ephemeralword".into(), 5, false)
            .await
            .unwrap();
        assert!(!hits.is_empty(), "re-included doc searchable again");

        drop(sink);
        drop(tx);
        let _ = timeout(SEC5, indexer).await;
    }

    /// No event may index a file outside the corpus, forced or not: not a
    /// path that names one directly (a quarantine restore), not a link, not a
    /// file inside a linked directory. `prepare_doc` refuses on its own too.
    #[cfg(unix)]
    #[tokio::test]
    async fn events_for_paths_outside_the_corpus_create_no_row() {
        use std::os::unix::fs::symlink;
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("corpus");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let secret = outside.join("secret.html");
        std::fs::write(&secret, "<html><title>Secret</title></html>").unwrap();
        symlink(&secret, root.join("link.html")).unwrap();
        symlink(&outside, root.join("linked")).unwrap();
        let real = root.join("real.html");
        std::fs::write(&real, "<html><title>Real</title></html>").unwrap();

        let storage =
            StorageActor::spawn(tmp.path().join("lance"), tmp.path().join("index.db"), None)
                .await
                .unwrap();
        let bus = Arc::new(EventBus::default());
        let kb = KbName::new("smoke").unwrap();
        let slug = SourceSlug::from_path(&root);
        storage
            .upsert_source(slug.clone(), root.clone(), unix_now())
            .await
            .unwrap();
        let (tx, rx) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        let indexer = tokio::spawn(run_with_ingest(
            kb.clone(),
            slug.clone(),
            storage.clone(),
            bus.clone(),
            tmp.path().join("quarantine"),
            rx,
            None,
            None,
            None,
            crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
            crate::vcs::VersionsMode::Off,
            Arc::new(crate::metrics::PipelineMetrics::disabled()),
            false,
            crate::extmap::ExtensionMap::default(),
            crate::exclusions::IngestGate::default(),
            empty_dedup_cache(),
        ));
        let sink = IngestSink::new(tx, bus.clone(), kb.clone());
        let bad = [
            secret.clone(),
            root.join("link.html"),
            root.join("linked/secret.html"),
        ];

        let mut rx_evt = bus.subscribe();
        for p in &bad {
            sink.send(WatchKind::Created, p.clone(), false).await;
            sink.send(WatchKind::Modified, p.clone(), true).await;
        }
        // Same FIFO queue: once `real` is indexed, the others were handled.
        sink.send(WatchKind::Created, real.clone(), false).await;
        assert!(wait_event_for_path(&mut rx_evt, "artifact.indexed", "real.html", SEC5).await);
        let docs = storage.list_docs(u32::MAX).await.unwrap();
        assert_eq!(docs.len(), 1, "{docs:?}");
        assert_eq!(docs[0].path, real.canonicalize().unwrap().to_string_lossy());
        assert!(storage.list_open_errors().await.unwrap().is_empty());

        let run_id = storage.begin_run(slug.clone(), unix_now()).await.unwrap();
        for p in &bad {
            let prepared = prepare_doc(
                &kb,
                &slug,
                &root,
                &storage,
                &bus,
                &tmp.path().join("quarantine"),
                p,
                ChangeKind::Created,
                true,
                false,
                None,
                &run_id,
                empty_dedup_cache(),
                &crate::metrics::PipelineMetrics::disabled(),
                false,
                &crate::extmap::ExtensionMap::default(),
                &crate::exclusions::IngestGate::default(),
                None,
            )
            .await;
            assert!(matches!(prepared, Ok(None)), "{}", p.display());
        }

        drop(sink);
        let _ = timeout(SEC5, indexer).await;
    }

    /// X2/D6 GOLDEN — a paused source ingests NOTHING until unpaused
    /// (pre-v0.24 `sources.paused` was stored but silently ignored). The
    /// `prepare_doc` top gate is the seam exercised here (an event already in
    /// flight / pushed directly); the walk + watcher seams have their own
    /// tests.
    #[tokio::test]
    async fn paused_source_blocks_ingest_until_unpaused() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let gate = crate::exclusions::IngestGate::default();
        let (tx, indexer) = spawn_gated_indexer(&bus, &storage, &kb, &slug, &tmp, gate.clone());
        let sink = IngestSink::new(tx.clone(), bus.clone(), kb.clone()).with_gate(gate.clone());

        let p = tmp.path().join("waiting.html");
        std::fs::write(
            &p,
            "<html><title>Waiting</title><body>patient body</body></html>",
        )
        .unwrap();

        gate.set_paused(true);
        let mut rx_evt = bus.subscribe();
        sink.send(WatchKind::Created, p.clone(), false).await;
        assert!(
            !wait_event_for_path(
                &mut rx_evt,
                "artifact.indexed",
                "waiting.html",
                Duration::from_millis(800)
            )
            .await,
            "a paused source must not index"
        );
        assert_eq!(
            storage.count_rows().await.unwrap(),
            0,
            "no ingest while paused"
        );

        // Unpause + re-nudge (production: the resume route flips the gate and
        // the next reconcile tick re-walks the source).
        gate.set_paused(false);
        let mut rx_ok = bus.subscribe();
        sink.send(WatchKind::Created, p.clone(), false).await;
        assert!(
            wait_event_for_path(&mut rx_ok, "artifact.indexed", "waiting.html", SEC5).await,
            "after resume the file must index"
        );
        assert_eq!(storage.count_rows().await.unwrap(), 1);

        drop(sink);
        drop(tx);
        let _ = timeout(SEC5, indexer).await;
    }

    /// X2 — THE TRAP, self-heal arm: an exclusion recorded while the daemon
    /// was down (sqlite row exists, no live cascade ran) leaves an excluded-
    /// but-still-indexed row whose file is still on disk. Reconcile must
    /// produce the EXPLICIT delete decision (the walk's absence alone deletes
    /// nothing — `reconcile` keeps every present-and-mapped file), routing it
    /// through the KeepUserData cascade; and the orphan sweep must EXEMPT the
    /// excluded doc's kept history rows on subsequent passes.
    #[tokio::test]
    async fn reconcile_deletes_excluded_but_indexed_row_and_spares_kept_history() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let gate = crate::exclusions::IngestGate::default();
        let (tx, indexer) = spawn_gated_indexer(&bus, &storage, &kb, &slug, &tmp, gate.clone());
        let sink = IngestSink::new(tx.clone(), bus.clone(), kb.clone()).with_gate(gate.clone());

        let p = tmp.path().join("legacy.html");
        std::fs::write(
            &p,
            "<html><title>Legacy</title><body>old body</body></html>",
        )
        .unwrap();
        let mut rx_idx = bus.subscribe();
        sink.send(WatchKind::Created, p.clone(), false).await;
        assert!(
            wait_event_for_path(&mut rx_idx, "artifact.indexed", "legacy.html", SEC5).await,
            "seed index"
        );

        // Reading history for it — the user data the KeepUserData cascade
        // keeps and the sweep must not reap.
        let id = ArtifactId::from_path("legacy.html");
        storage
            .history_record_open(id.as_str().to_string(), unix_now(), None, "operator".into())
            .await
            .unwrap();

        // Simulate "excluded while the daemon was down": durable row + gate
        // entry, NO live cascade.
        storage
            .add_exclusion("legacy.html".into(), unix_now(), None)
            .await
            .unwrap();
        gate.add_excluded("legacy.html");

        let mut rx_rm = bus.subscribe();
        let summary = reconcile(
            sink.clone(),
            storage.clone(),
            tmp.path().to_path_buf(),
            Vec::new(),
        )
        .await;
        assert_eq!(
            summary.files_walked, 0,
            "the excluded file must be invisible to the walk"
        );
        assert_eq!(
            summary.deletes_emitted, 1,
            "reconcile must produce the explicit exclusion delete decision"
        );
        assert!(
            wait_event_for_path(&mut rx_rm, "artifact.removed", "legacy.html", SEC5).await,
            "the KeepUserData cascade must remove the row"
        );
        assert_eq!(storage.count_rows().await.unwrap(), 0, "row gone");
        assert!(
            p.exists(),
            "the FILE is untouched — exclusion deletes the row"
        );

        // Second pass: idempotent (row already gone) AND the orphan sweep
        // exempts the excluded doc's kept history (the gate snapshot feeds
        // `sweep_orphans`; without it the history row is a sweep candidate
        // since its id no longer exists in lance). A fresh sink, as after a
        // restart, or the sweep would not be due again today.
        let s2 = reconcile(
            IngestSink::new(tx.clone(), bus.clone(), kb.clone()).with_gate(gate.clone()),
            storage.clone(),
            tmp.path().to_path_buf(),
            Vec::new(),
        )
        .await;
        assert_eq!(s2.deletes_emitted, 0, "no repeat deletes for a gone row");
        let opens = storage
            .history_opens_in_window(0, i64::MAX, 100)
            .await
            .unwrap();
        assert!(
            opens
                .iter()
                .any(|h| h.artifact_id.as_deref() == Some(id.as_str())),
            "the excluded doc's kept history must survive the orphan sweep"
        );

        drop(sink);
        drop(tx);
        let _ = timeout(SEC5, indexer).await;
    }

    #[tokio::test]
    async fn create_event_indexes_file_and_emits_artifact_indexed() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");

        // Spawn the indexer.
        let indexer_rx = bus.subscribe();
        let bus_for_indexer = bus.clone();
        let storage_for_indexer = storage.clone();
        let kb_for_indexer = kb.clone();
        let slug_for_indexer = slug.clone();
        let quarantine_for_indexer = quarantine.clone();
        let _indexer = tokio::spawn(async move {
            run(
                kb_for_indexer,
                slug_for_indexer,
                storage_for_indexer,
                bus_for_indexer,
                quarantine_for_indexer,
                indexer_rx,
                None,
                None,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                0,
                Vec::new(),
            )
            .await
        });

        // Subscribe BEFORE emitting.
        let mut rx = bus.subscribe();

        // Simulate a watch.create event.
        let html_path = tmp.path().join("a.html");
        std::fs::write(
            &html_path,
            "<html><title>Hello</title><body>world</body></html>",
        )
        .unwrap();
        bus.emit(
            "watch.create",
            json!({
                "kb": kb.as_str(),
                "path": html_path.to_string_lossy(),
            }),
        );

        // Wait for artifact.indexed.
        let env = timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "artifact.indexed" => return env,
                    _ => continue,
                }
            }
        })
        .await
        .expect("timeout waiting for artifact.indexed");

        assert_eq!(env.payload["kb"].as_str().unwrap(), "smoke");
        assert_eq!(env.payload["change_kind"].as_str().unwrap(), "created");

        // BM25 query should find it.
        storage.ensure_fts_index().await.unwrap();
        let hits = storage.bm25_query("hello".into(), 5, false).await.unwrap();
        assert!(hits.iter().any(|h| h.title == "Hello"));
    }

    #[tokio::test]
    async fn successful_index_auto_dismisses_open_errors_for_path() {
        // A path that failed earlier (environmental error, content
        // unchanged) should have its open error rows dismissed when a
        // later index attempt succeeds. Pre-fix, only DIFFERENT-hash
        // rows were cleared, so a same-hash transient failure (e.g. a
        // lance OOM that fixed itself after a config bump) left stale
        // rows in the Errors tab indefinitely.
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let html_path = tmp.path().join("flaky.html");
        std::fs::write(
            &html_path,
            "<html><title>Flaky</title><body>retry me</body></html>",
        )
        .unwrap();

        // Pre-seed two open errors for this path: one with the same
        // content_hash we expect index_file to compute, one with None.
        // The kb_core::ids hash isn't directly exposed; the indexer
        // re-derives it anyway. We just need ANY hash here — the new
        // path-only clear doesn't filter by hash.
        storage
            .record_error(
                "storage".into(),
                slug.clone(),
                html_path.clone(),
                "synthetic pre-existing failure".into(),
                Some("stale-hash-aa".into()),
                unix_now(),
            )
            .await
            .unwrap();
        storage
            .record_error(
                "storage".into(),
                slug.clone(),
                html_path.clone(),
                "synthetic hashless failure".into(),
                None,
                unix_now() + 1,
            )
            .await
            .unwrap();
        assert_eq!(
            storage.list_open_errors().await.unwrap().len(),
            2,
            "two open errors before successful index"
        );

        let indexer_rx = bus.subscribe();
        let bus_for_indexer = bus.clone();
        let storage_for_indexer = storage.clone();
        let kb_for_indexer = kb.clone();
        let slug_for_indexer = slug.clone();
        let quarantine_for_indexer = quarantine.clone();
        let _indexer = tokio::spawn(async move {
            run(
                kb_for_indexer,
                slug_for_indexer,
                storage_for_indexer,
                bus_for_indexer,
                quarantine_for_indexer,
                indexer_rx,
                None,
                None,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                0,
                Vec::new(),
            )
            .await
        });

        let mut rx = bus.subscribe();
        bus.emit(
            "watch.create",
            json!({
                "kb": kb.as_str(),
                "path": html_path.to_string_lossy(),
            }),
        );

        // Collect events until we've seen both artifact.indexed AND
        // error.dismissed (order isn't guaranteed across mpsc fan-out).
        let mut saw_indexed = false;
        let mut saw_dismissed = false;
        let mut dismissed_count = 0u64;
        let mut dismissed_path: Option<String> = None;
        timeout(Duration::from_secs(5), async {
            while !(saw_indexed && saw_dismissed) {
                let env = rx.recv().await.expect("bus closed");
                match env.type_.as_str() {
                    "artifact.indexed" => saw_indexed = true,
                    "error.dismissed" => {
                        saw_dismissed = true;
                        dismissed_count = env.payload["count"].as_u64().unwrap_or(0);
                        dismissed_path = env.payload["path"].as_str().map(str::to_string);
                    }
                    _ => {}
                }
            }
        })
        .await
        .expect("timeout waiting for indexed + dismissed");

        assert_eq!(dismissed_count, 2, "both pre-seeded errors dismissed");
        assert_eq!(
            dismissed_path.as_deref(),
            Some(html_path.to_string_lossy().as_ref()),
        );
        let open = storage.list_open_errors().await.unwrap();
        assert!(
            open.is_empty(),
            "no open errors remain after successful index, got {open:?}"
        );
    }

    #[tokio::test]
    async fn delete_event_removes_row() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");

        let indexer_rx = bus.subscribe();
        let bus_for_indexer = bus.clone();
        let storage_for_indexer = storage.clone();
        let kb_for_indexer = kb.clone();
        let slug_for_indexer = slug.clone();
        let quarantine_for_indexer = quarantine.clone();
        let _indexer = tokio::spawn(async move {
            run(
                kb_for_indexer,
                slug_for_indexer,
                storage_for_indexer,
                bus_for_indexer,
                quarantine_for_indexer,
                indexer_rx,
                None,
                None,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                0,
                Vec::new(),
            )
            .await
        });

        // Index one file, then delete.
        let html_path = tmp.path().join("doomed.html");
        std::fs::write(&html_path, "<html><title>Doomed</title></html>").unwrap();

        let mut rx = bus.subscribe();
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );

        // Wait for artifact.indexed.
        timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "artifact.indexed" => return env,
                    _ => continue,
                }
            }
        })
        .await
        .expect("indexed timeout");
        assert_eq!(storage.count_rows().await.unwrap(), 1);

        // W0.8 — `process_delete` now re-stats the path right before running
        // the Full cascade (see the guard's comment), so a synthetic
        // `watch.delete` for a file that's still ON DISK is correctly treated
        // as a transient/spurious signal and skipped. Actually remove the
        // file so this test still exercises a REAL delete.
        std::fs::remove_file(&html_path).unwrap();

        // Now emit delete.
        bus.emit(
            "watch.delete",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );

        timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "artifact.removed" => return env,
                    _ => continue,
                }
            }
        })
        .await
        .expect("removed timeout");
        assert_eq!(storage.count_rows().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn modify_event_replaces_row_in_place() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");

        let indexer_rx = bus.subscribe();
        let bus_for_indexer = bus.clone();
        let storage_for_indexer = storage.clone();
        let kb_for_indexer = kb.clone();
        let slug_for_indexer = slug.clone();
        let quarantine_for_indexer = quarantine.clone();
        let _indexer = tokio::spawn(async move {
            run(
                kb_for_indexer,
                slug_for_indexer,
                storage_for_indexer,
                bus_for_indexer,
                quarantine_for_indexer,
                indexer_rx,
                None,
                None,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                0,
                Vec::new(),
            )
            .await
        });

        let html_path = tmp.path().join("v.html");
        std::fs::write(&html_path, "<html><title>v1</title></html>").unwrap();
        let mut rx = bus.subscribe();

        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );

        timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "artifact.indexed" => return env,
                    _ => continue,
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(storage.count_rows().await.unwrap(), 1);

        std::fs::write(&html_path, "<html><title>v2</title></html>").unwrap();
        bus.emit(
            "watch.modify",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );

        timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "artifact.indexed" => {
                        if env.payload["change_kind"].as_str() == Some("modified") {
                            return env;
                        }
                    }
                    _ => continue,
                }
            }
        })
        .await
        .unwrap();
        // Row replaced, not appended.
        assert_eq!(storage.count_rows().await.unwrap(), 1);
    }

    /// Dedup PRE-gate (`process_one` in this file): a `watch.modify` /
    /// reconcile re-emit for a file whose bytes are byte-identical to the
    /// last successfully-indexed version MUST be a complete no-op — no
    /// `artifact.indexed`, and (the v0.16 fix) no sqlite run row and no
    /// `index.start` / `index.file` / `index.complete` lifecycle triple
    /// either. The safety-net reconciler re-emits a `watch.modify` for
    /// EVERY file every `reconcile_secs`; before the pre-gate each
    /// unchanged file still spun up a run + a lifecycle triple, flooding
    /// SSE subscribers and overrunning the 1024-slot broadcast channel
    /// (the "indexer lagged: dropped envelopes" storm). The SPA detail
    /// view also remounts its cross-origin iframe on every event, losing
    /// the reader's scroll position — see `web/src/routes/detail.tsx`.
    ///
    /// A trailing create of a DISTINCT file is the in-order barrier: the
    /// indexer is a single consumer, so once the sentinel's
    /// `index.complete` lands the byte-identical modify ahead of it has
    /// already been fully processed — and must have produced nothing.
    #[tokio::test]
    async fn byte_identical_reindex_emits_no_run_or_lifecycle_events() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");

        let indexer_rx = bus.subscribe();
        let bus_for_indexer = bus.clone();
        let storage_for_indexer = storage.clone();
        let kb_for_indexer = kb.clone();
        let slug_for_indexer = slug.clone();
        let quarantine_for_indexer = quarantine.clone();
        let _indexer = tokio::spawn(async move {
            run(
                kb_for_indexer,
                slug_for_indexer,
                storage_for_indexer,
                bus_for_indexer,
                quarantine_for_indexer,
                indexer_rx,
                None,
                None,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                0,
                Vec::new(),
            )
            .await
        });

        let html_path = tmp.path().join("static.html");
        let html = "<html><title>Static</title><body>same bytes forever</body></html>";
        std::fs::write(&html_path, html).unwrap();
        let mut rx = bus.subscribe();

        // 1. Create — drain its FULL lifecycle so the window below starts
        //    clean. `index.complete` is the last event process_one emits.
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        let saw_create_indexed = timeout(Duration::from_secs(5), async {
            let mut indexed = false;
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "artifact.indexed" => indexed = true,
                    Ok(env) if env.type_ == "index.complete" => return indexed,
                    _ => continue,
                }
            }
        })
        .await
        .expect("create lifecycle timeout");
        assert!(saw_create_indexed, "create must index static.html");

        // 2. Re-write byte-identical content (simulates `touch` / a
        //    reconcile re-emit / editor save with no diff) — must be a
        //    total no-op.
        std::fs::write(&html_path, html).unwrap();
        bus.emit(
            "watch.modify",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );

        // 3. Trailing sentinel — a DISTINCT file that really indexes,
        //    giving an in-order barrier for the no-op modify ahead of it.
        let sentinel = tmp.path().join("sentinel.html");
        std::fs::write(
            &sentinel,
            "<html><title>Sentinel</title><body>distinct bytes</body></html>",
        )
        .unwrap();
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": sentinel.to_string_lossy()}),
        );

        // 4. Collect every event until the sentinel's `index.complete`
        //    (correlated by run id). The no-op modify must contribute
        //    nothing to the window.
        let window = timeout(Duration::from_secs(5), async {
            let mut events: Vec<(String, String)> = Vec::new();
            let mut sentinel_run: Option<String> = None;
            loop {
                let env = match rx.recv().await {
                    Ok(e) => e,
                    Err(_) => break,
                };
                let run = env
                    .payload
                    .get("run")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let path = env
                    .payload
                    .get("path")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if env.type_ == "index.file" && path.ends_with("sentinel.html") {
                    sentinel_run = run.clone();
                }
                let barrier =
                    env.type_ == "index.complete" && sentinel_run.is_some() && run == sentinel_run;
                events.push((env.type_.clone(), path));
                if barrier {
                    break;
                }
            }
            events
        })
        .await
        .expect("timed out waiting for sentinel index.complete");

        // Inspect only indexer-PRODUCED events. The `watch.*` entries in
        // the window are our own emitted stimuli echoed back over the same
        // bus, not indexer output — they're irrelevant to the contract.
        let produced: Vec<&(String, String)> = window
            .iter()
            .filter(|(t, _)| t.starts_with("index.") || t == "artifact.indexed")
            .collect();
        // No produced event may reference the unchanged file.
        assert!(
            !produced.iter().any(|(_, p)| p.ends_with("static.html")),
            "byte-identical modify must produce no events for static.html; window: {window:?}",
        );
        // Exactly one run's worth of lifecycle events — the sentinel's.
        // The no-op modify must add neither a start nor a complete.
        assert_eq!(
            produced.iter().filter(|(t, _)| t == "index.start").count(),
            1,
            "dedup pre-gate must suppress index.start on the no-op pass; window: {window:?}",
        );
        assert_eq!(
            produced
                .iter()
                .filter(|(t, _)| t == "index.complete")
                .count(),
            1,
            "dedup pre-gate must suppress index.complete on the no-op pass; window: {window:?}",
        );
        // Two rows: static + sentinel, each indexed exactly once.
        assert_eq!(storage.count_rows().await.unwrap(), 2);
    }

    /// ops-06 — the unchanged-hash pre-gate dismisses an open `"io"` error
    /// whose `content_hash` IS NULL. A NULL-hash non-io row (edge write /
    /// failed delete, kind `"storage"`) and a hashed row stay. The filter
    /// is path-scoped: another path's NULL-hash IO row is not this skip's.
    /// Empty string is a stored hash, not SQL NULL.
    #[test]
    fn unchanged_pre_gate_selects_only_null_hash_rows_for_path() {
        let path = std::path::PathBuf::from("/corpus/doc.html");
        let other = std::path::PathBuf::from("/corpus/other.html");
        let row = |id: &str, path: &std::path::Path, kind: &str, hash: Option<&str>| {
            crate::storage::sqlite::ErrorRow {
                id: id.into(),
                kind: kind.into(),
                source_slug: "src".into(),
                path: path.to_path_buf(),
                message: id.into(),
                content_hash: hash.map(str::to_string),
                retry_count: 0,
                created_at_unix: 0,
            }
        };
        let rows = vec![
            row("null", &path, "io", None),
            row("storage-null", &path, "storage", None),
            row("hashed", &path, "io", Some("kept-hash")),
            row("empty", &path, "io", Some("")),
            row("other-null", &other, "io", None),
        ];
        assert_eq!(null_hash_error_ids_for_path(&path, &rows), vec!["null"]);
        assert!(unchanged_pre_gate_dismisses(None, "io"));
        assert!(!unchanged_pre_gate_dismisses(None, "storage"));
        assert!(!unchanged_pre_gate_dismisses(Some("kept-hash"), "io"));
        assert!(!unchanged_pre_gate_dismisses(Some(""), "io"));
    }

    /// ops-06 — reconcile re-emits `watch.modify` for a byte-identical file.
    /// The pre-gate hashes, sees no change, and continues before
    /// `finish_indexed_doc`'s `clear_errors_for_path`. That skip must still
    /// dismiss an IO error recorded with kind `"io"` and `content_hash: None`
    /// after the last successful index, and must not dismiss a hashed error
    /// (quarantine / embed-gate state) or a NULL-hash non-io error (edge
    /// write / failed delete, kind `"storage"`). A sentinel indexes after the
    /// modify so the assert runs only once the skip has been processed.
    #[tokio::test]
    async fn unchanged_pre_gate_dismisses_null_hash_error_keeps_hashed() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");

        let indexer_rx = bus.subscribe();
        let bus_for_indexer = bus.clone();
        let storage_for_indexer = storage.clone();
        let kb_for_indexer = kb.clone();
        let slug_for_indexer = slug.clone();
        let quarantine_for_indexer = quarantine.clone();
        let _indexer = tokio::spawn(async move {
            run(
                kb_for_indexer,
                slug_for_indexer,
                storage_for_indexer,
                bus_for_indexer,
                quarantine_for_indexer,
                indexer_rx,
                None,
                None,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                0,
                Vec::new(),
            )
            .await
        });

        let html_path = tmp.path().join("static.html");
        let html = "<html><title>Static</title><body>same bytes forever</body></html>";
        std::fs::write(&html_path, html).unwrap();
        let mut rx = bus.subscribe();

        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "index.complete" => return,
                    _ => continue,
                }
            }
        })
        .await
        .expect("create lifecycle timeout");

        // After the success-path clear, so these rows are what the skip sees.
        storage
            .record_error(
                "io".into(),
                slug.clone(),
                html_path.clone(),
                "fd pressure".into(),
                None,
                unix_now(),
            )
            .await
            .unwrap();
        storage
            .record_error(
                "embed".into(),
                slug.clone(),
                html_path.clone(),
                "hashed failure".into(),
                Some("kept-hash".into()),
                unix_now(),
            )
            .await
            .unwrap();
        let other = tmp.path().join("other.html");
        storage
            .record_error(
                "io".into(),
                slug.clone(),
                other.clone(),
                "other path".into(),
                None,
                unix_now(),
            )
            .await
            .unwrap();
        // `record_error` dedups on (path, COALESCE(content_hash, '')), so the
        // failed-delete NULL-hash row cannot be seeded through it beside the IO
        // row. Insert directly. A real ErrorId so a mistaken dismiss would
        // actually close the row and fail the assert below.
        let storage_id = crate::ids::ErrorId::new();
        {
            let conn = rusqlite::Connection::open(tmp.path().join("index.db")).unwrap();
            conn.busy_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            conn.execute(
                "INSERT INTO errors (id, kind, source_slug, path, message, content_hash, created_at)
                 VALUES (?1, 'storage', ?2, ?3, ?4, NULL, ?5)",
                rusqlite::params![
                    storage_id.as_str(),
                    slug.as_str(),
                    html_path.to_string_lossy().into_owned(),
                    "delete: synthetic",
                    unix_now(),
                ],
            )
            .unwrap();
        }

        std::fs::write(&html_path, html).unwrap();
        bus.emit(
            "watch.modify",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        let sentinel = tmp.path().join("sentinel.html");
        std::fs::write(
            &sentinel,
            "<html><title>Sentinel</title><body>distinct bytes</body></html>",
        )
        .unwrap();
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": sentinel.to_string_lossy()}),
        );

        let window = timeout(Duration::from_secs(5), async {
            let mut events: Vec<String> = Vec::new();
            let mut sentinel_run: Option<String> = None;
            loop {
                let env = rx.recv().await.expect("bus closed");
                let event_type = env.type_.clone();
                let run = env
                    .payload
                    .get("run")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let path = env
                    .payload
                    .get("path")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if env.type_ == "index.file" && path.ends_with("sentinel.html") {
                    sentinel_run = run.clone();
                }
                let barrier =
                    env.type_ == "index.complete" && sentinel_run.is_some() && run == sentinel_run;
                if path.ends_with("static.html") {
                    events.push(event_type);
                }
                if barrier {
                    break;
                }
            }
            events
        })
        .await
        .expect("timed out waiting for sentinel index.complete");
        assert!(
            !window
                .iter()
                .any(|t| t == "artifact.indexed" || t == "index.start"),
            "pre-gate skip must not reindex static.html; saw {window:?}"
        );

        let open = storage.list_open_errors().await.unwrap();
        assert!(
            !open.iter().any(|row| {
                row.path == html_path && row.kind == "io" && row.content_hash.is_none()
            }),
            "NULL-hash IO error must be dismissed by the unchanged pre-gate, got {open:?}"
        );
        assert!(
            open.iter().any(|row| {
                row.path == html_path && row.kind == "storage" && row.content_hash.is_none()
            }),
            "NULL-hash non-io error must survive the unchanged pre-gate, got {open:?}"
        );
        assert!(
            open.iter().any(|row| {
                row.path == html_path && row.content_hash.as_deref() == Some("kept-hash")
            }),
            "hashed error must survive the unchanged pre-gate, got {open:?}"
        );
        assert!(
            open.iter()
                .any(|row| row.path == other && row.content_hash.is_none()),
            "NULL-hash error for another path must survive, got {open:?}"
        );
        assert_eq!(storage.count_rows().await.unwrap(), 2);
    }

    /// v044-X3 (I1 NB) — a reindex writes `doc_embedding_model` only when the
    /// record would change; an unknown stored state (failed lookup) writes.
    #[test]
    fn embedding_model_write_is_skipped_when_nothing_changes() {
        let none: Option<String> = None;
        let bge = Some("bge-small-en-v1.5".to_string());
        // no embedder, no row: the per-doc DELETE round trip is skipped
        assert!(!embedding_model_write_needed(None, Some(&none)));
        // same model recorded: skipped
        assert!(!embedding_model_write_needed(
            Some("bge-small-en-v1.5"),
            Some(&bge)
        ));
        assert!(!embedding_model_write_needed(
            Some(" bge-small-en-v1.5 "),
            Some(&bge)
        ));
        // a change in either direction writes
        assert!(embedding_model_write_needed(Some("jina"), Some(&bge)));
        assert!(embedding_model_write_needed(None, Some(&bge)));
        assert!(embedding_model_write_needed(
            Some("bge-small-en-v1.5"),
            Some(&none)
        ));
        // lookup failed: unknown, so write
        assert!(embedding_model_write_needed(None, None));
    }

    /// v044-X3 / A3.f10 — only a `record_edges:` NULL-hash storage row is an
    /// edge-write error; a failed delete shares kind + NULL hash but not the
    /// prefix and must never be selected for the retry.
    #[test]
    fn edge_write_error_selection_is_prefix_scoped() {
        let path = std::path::PathBuf::from("/corpus/doc.html");
        let row = |msg: &str, kind: &str, hash: Option<&str>| crate::storage::sqlite::ErrorRow {
            id: msg.into(),
            kind: kind.into(),
            source_slug: "src".into(),
            path: path.clone(),
            message: msg.into(),
            content_hash: hash.map(str::to_string),
            retry_count: 0,
            created_at_unix: 0,
        };
        let rows = vec![
            row("record_edges: boom", "storage", None),
            row("delete: boom", "storage", None),
            row("record_edges: hashed", "storage", Some("h")),
            row("record_edges: wrong kind", "io", None),
        ];
        assert_eq!(
            edge_error_ids_for_path(&path, &rows),
            vec!["record_edges: boom"]
        );
    }

    /// v044-X3 / A3.f10 — the retry is bounded (never more than `max`
    /// attempts), stops at the first success, and reports the last error.
    #[tokio::test]
    async fn retry_bounded_stops_at_first_success_and_caps_attempts() {
        let calls = std::cell::Cell::new(0usize);
        let (n, r) = retry_bounded(
            3,
            || {
                calls.set(calls.get() + 1);
                let ok = calls.get() == 2;
                async move {
                    if ok {
                        Ok(())
                    } else {
                        Err("down".to_string())
                    }
                }
            },
            |_| async {},
        )
        .await;
        assert_eq!((n, r), (2, Ok(())));

        let calls = std::cell::Cell::new(0usize);
        let (n, r) = retry_bounded(
            EDGE_RETRY_ATTEMPTS,
            || {
                calls.set(calls.get() + 1);
                async { Err("still down".to_string()) }
            },
            |_| async {},
        )
        .await;
        assert_eq!(n, EDGE_RETRY_ATTEMPTS);
        assert_eq!(calls.get(), EDGE_RETRY_ATTEMPTS);
        assert_eq!(r, Err("still down".to_string()));
    }

    /// v044-X3 / A3.f10 — a failed edge write on a file whose bytes never
    /// change used to stay open forever (the unchanged arm never reaches the
    /// success tail). The unchanged reconcile must now re-run the edge write
    /// and dismiss the `record_edges:` row, while leaving a failed-delete
    /// storage row on the same path alone.
    #[tokio::test]
    async fn unchanged_reconcile_retries_edge_write_and_dismisses_row() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let indexer_rx = bus.subscribe();
        let (b, st, k, sl, q) = (
            bus.clone(),
            storage.clone(),
            kb.clone(),
            slug.clone(),
            quarantine.clone(),
        );
        let _indexer = tokio::spawn(async move {
            run(
                k,
                sl,
                st,
                b,
                q,
                indexer_rx,
                None,
                None,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                0,
                Vec::new(),
            )
            .await
        });
        let html_path = tmp.path().join("edgy.html");
        let html = "<html><title>Edgy</title><body>same bytes forever</body></html>";
        std::fs::write(&html_path, html).unwrap();
        let mut rx = bus.subscribe();
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(env) = rx.recv().await {
                    if env.type_ == "index.complete" {
                        return;
                    }
                }
            }
        })
        .await
        .expect("create lifecycle timeout");

        let edge_id = crate::ids::ErrorId::new();
        let del_id = crate::ids::ErrorId::new();
        {
            let conn = rusqlite::Connection::open(tmp.path().join("index.db")).unwrap();
            conn.busy_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            for (id, msg) in [
                (edge_id.as_str(), "record_edges: synthetic"),
                (del_id.as_str(), "delete: synthetic"),
            ] {
                conn.execute(
                    "INSERT INTO errors (id, kind, source_slug, path, message, content_hash, created_at)
                     VALUES (?1, 'storage', ?2, ?3, ?4, NULL, ?5)",
                    rusqlite::params![
                        id,
                        slug.as_str(),
                        html_path.to_string_lossy().into_owned(),
                        msg,
                        unix_now(),
                    ],
                )
                .unwrap();
            }
        }

        std::fs::write(&html_path, html).unwrap();
        bus.emit(
            "watch.modify",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        // Poll: the retry is async behind the ingest loop.
        let cleared = timeout(Duration::from_secs(10), async {
            loop {
                let open = storage.list_open_errors().await.unwrap();
                if !open.iter().any(|r| r.message.starts_with("record_edges:")) {
                    return open;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("edge-write error row must be dismissed by the unchanged retry");
        assert!(
            cleared.iter().any(|r| r.message == "delete: synthetic"),
            "failed-delete row must survive the edge retry, got {cleared:?}"
        );
    }

    /// perf-04 — a reindex always re-parses, but the embedder runs only when
    /// the reuse decision is false. The embedder is not mockable here, so
    /// this pins the flag [`reuse_stored_embedding`] that `prepare_doc`
    /// consults before either embed call: true means the stored vectors are
    /// copied and the embedder is not called; false means it is.
    #[test]
    fn unchanged_input_model_dim_does_not_call_embedder_changed_input_does() {
        fn embedder_calls(q: &EmbeddingReuseQuery<'_>) -> u32 {
            if reuse_stored_embedding(q) {
                0
            } else if q.resolved_model.is_some() {
                1
            } else {
                0
            }
        }

        let unchanged = EmbeddingReuseQuery {
            re_embed: false,
            input_unchanged: true,
            resolved_model: Some("bge-large-en-v1.5"),
            resolved_dim: Some(1024),
            stored_model: Some("bge-large-en-v1.5"),
            stored_doc_dim: Some(1024),
            chunks: ChunkReuse::NotChunked,
        };
        assert!(
            reuse_stored_embedding(&unchanged),
            "matching input/model/dim must reuse"
        );
        assert_eq!(
            embedder_calls(&unchanged),
            0,
            "an unchanged input/model/dim must not call the embedder"
        );

        // A missing sidecar name keeps today's rule: a unique dim still
        // proves identity. A shared dim (768) stays unproven and refuses.
        let unproven_unique_dim = EmbeddingReuseQuery {
            stored_model: None,
            ..unchanged
        };
        assert_eq!(embedder_calls(&unproven_unique_dim), 0);

        let changed_input = EmbeddingReuseQuery {
            input_unchanged: false,
            ..unchanged
        };
        assert!(
            !reuse_stored_embedding(&changed_input),
            "a changed embed input must not reuse"
        );
        assert_eq!(
            embedder_calls(&changed_input),
            1,
            "a changed embed input must call the embedder"
        );

        let re_embed = EmbeddingReuseQuery {
            re_embed: true,
            ..unchanged
        };
        assert_eq!(
            embedder_calls(&re_embed),
            1,
            "re_embed=true must call the embedder even when the hash matches"
        );

        let wrong_model = EmbeddingReuseQuery {
            resolved_model: Some("bge-base-en-v1.5"),
            resolved_dim: Some(768),
            stored_model: Some("jina-embeddings-v2-base-code"),
            stored_doc_dim: Some(768),
            ..unchanged
        };
        assert_eq!(
            embedder_calls(&wrong_model),
            1,
            "a same-dim model change must not copy the stored vector"
        );

        let wrong_dim = EmbeddingReuseQuery {
            stored_doc_dim: Some(384),
            ..unchanged
        };
        assert_eq!(
            embedder_calls(&wrong_dim),
            1,
            "a dim mismatch must not copy the stored vector"
        );

        // 1024 is shared too, by bge-large and bge-m3. But bge-m3 never made a
        // vector without a record: such a one is bge-large's, for both.
        let unproven_for_m3 = EmbeddingReuseQuery {
            resolved_model: Some("bge-m3"),
            ..unproven_unique_dim
        };
        assert_eq!(embedder_calls(&unproven_for_m3), 1);
        let from_large = EmbeddingReuseQuery {
            resolved_model: Some("bge-m3"),
            ..unchanged
        };
        assert_eq!(embedder_calls(&from_large), 1);

        // 768 is shared by bge-base and jina. An unproven producer refuses.
        let ambiguous = EmbeddingReuseQuery {
            resolved_model: Some("bge-base-en-v1.5"),
            resolved_dim: Some(768),
            stored_model: None,
            stored_doc_dim: Some(768),
            ..unchanged
        };
        assert_eq!(embedder_calls(&ambiguous), 1);

        let some_chunks_missing = EmbeddingReuseQuery {
            chunks: ChunkReuse::Partial,
            ..unchanged
        };
        assert_eq!(
            embedder_calls(&some_chunks_missing),
            0,
            "a named, equal model lets the doc vector stay while chunks are embedded"
        );
        let unproven_with_missing_chunks = EmbeddingReuseQuery {
            stored_model: None,
            ..some_chunks_missing
        };
        assert_eq!(
            embedder_calls(&unproven_with_missing_chunks),
            1,
            "an inferred model must not sit beside freshly made vectors"
        );
        let both = EmbeddingReuseQuery {
            chunks: ChunkReuse::Aligned,
            ..unchanged
        };
        assert_eq!(
            embedder_calls(&both),
            0,
            "aligned chunk vectors reuse in lock-step with the doc vector"
        );
    }

    /// Record or clear the model of a stored vector, as the commit of a batch
    /// does.
    async fn record_embedding_model(storage: &StorageHandle, id: &str, model: Option<&str>) {
        let row = (id.to_string(), model.map(str::to_string));
        storage.index_docs(Vec::new(), vec![row]).await.unwrap();
    }

    /// The stored model name (sqlite `doc_embedding_model`) gates reuse. A
    /// present name that differs does not reuse; a missing name still reuses
    /// when the hash and a unique dim match.
    #[tokio::test]
    async fn embedding_model_record_mismatch_refuses_reuse_missing_name_reuses() {
        let (_bus, storage, _kb, _slug, tmp) = setup().await;
        let dir = tmp.path().join("quarantine");
        assert!(
            stored_embedding_model(&storage, &dir, "art-missing")
                .await
                .is_none(),
            "a missing record must stay missing"
        );
        let missing = EmbeddingReuseQuery {
            re_embed: false,
            input_unchanged: true,
            resolved_model: Some("bge-large-en-v1.5"),
            resolved_dim: Some(1024),
            stored_model: None,
            stored_doc_dim: Some(1024),
            chunks: ChunkReuse::NotChunked,
        };
        assert!(
            reuse_stored_embedding(&missing),
            "missing model name + matching hash and unique dim must reuse"
        );

        record_embedding_model(&storage, "art-swap", Some("jina-embeddings-v2-base-code")).await;
        let stored = stored_embedding_model(&storage, &dir, "art-swap").await;
        assert_eq!(stored.as_deref(), Some("jina-embeddings-v2-base-code"));
        let mismatch = EmbeddingReuseQuery {
            resolved_model: Some("bge-base-en-v1.5"),
            resolved_dim: Some(768),
            stored_model: stored.as_deref(),
            stored_doc_dim: Some(768),
            ..missing
        };
        assert!(
            !reuse_stored_embedding(&mismatch),
            "a stored model name that differs must not reuse the vector"
        );

        record_embedding_model(&storage, "art-same", Some("bge-base-en-v1.5")).await;
        let same = stored_embedding_model(&storage, &dir, "art-same").await;
        let matched = EmbeddingReuseQuery {
            stored_model: same.as_deref(),
            ..mismatch
        };
        assert!(
            reuse_stored_embedding(&matched),
            "a stored model name that matches must reuse when hash and dim match"
        );

        record_embedding_model(&storage, "art-same", None).await;
        assert!(stored_embedding_model(&storage, &dir, "art-same")
            .await
            .is_none());
    }

    /// A3-7 — recording N models must not write a JSON sidecar (the old
    /// path rewrote the whole map once per doc), and an existing legacy
    /// sidecar is imported exactly once into sqlite and renamed aside.
    #[tokio::test]
    async fn embedding_model_records_live_in_sqlite_and_legacy_sidecar_imports_once() {
        let (_bus, storage, _kb, _slug, tmp) = setup().await;
        let dir = tmp.path().join("quarantine");
        let sidecar = embedding_model_sidecar(&dir);
        std::fs::write(
            &sidecar,
            br#"{"version":1,"models":{"legacy-a":"bge-small-en-v1.5","legacy-b":"bge-base-en-v1.5"}}"#,
        )
        .unwrap();

        // First touch imports; the legacy record is visible.
        assert_eq!(
            stored_embedding_model(&storage, &dir, "legacy-a")
                .await
                .as_deref(),
            Some("bge-small-en-v1.5")
        );
        assert!(!sidecar.exists(), "legacy sidecar must be renamed aside");
        let mut migrated = sidecar.clone().into_os_string();
        migrated.push(".migrated");
        assert!(PathBuf::from(migrated).exists());

        // A sqlite row recorded after the import is never clobbered by it.
        record_embedding_model(&storage, "legacy-b", Some("jina-embeddings-v2-base-code")).await;
        for i in 0..50 {
            record_embedding_model(&storage, &format!("doc-{i}"), Some("bge-small-en-v1.5")).await;
        }
        assert!(
            !sidecar.exists(),
            "recording models must never (re)write the JSON sidecar"
        );
        assert_eq!(
            stored_embedding_model(&storage, &dir, "legacy-b")
                .await
                .as_deref(),
            Some("jina-embeddings-v2-base-code")
        );
        assert_eq!(
            stored_embedding_model(&storage, &dir, "doc-49")
                .await
                .as_deref(),
            Some("bge-small-en-v1.5")
        );
    }

    /// `force = true` (operator reindex) must bypass BOTH the pre-gate and
    /// the in-band gate: re-running an unchanged artifact is the recovery
    /// path for cross-artifact link resolution, so it must still produce a
    /// fresh `artifact.indexed` even though the bytes never changed.
    #[tokio::test]
    async fn forced_reindex_of_unchanged_bytes_still_runs() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");

        let indexer_rx = bus.subscribe();
        let bus_for_indexer = bus.clone();
        let storage_for_indexer = storage.clone();
        let kb_for_indexer = kb.clone();
        let slug_for_indexer = slug.clone();
        let quarantine_for_indexer = quarantine.clone();
        let _indexer = tokio::spawn(async move {
            run(
                kb_for_indexer,
                slug_for_indexer,
                storage_for_indexer,
                bus_for_indexer,
                quarantine_for_indexer,
                indexer_rx,
                None,
                None,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                0,
                Vec::new(),
            )
            .await
        });

        let html_path = tmp.path().join("doc.html");
        let html = "<html><title>Doc</title><body>frozen bytes</body></html>";
        std::fs::write(&html_path, html).unwrap();
        let mut rx = bus.subscribe();

        // Create + drain its lifecycle.
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "index.complete" => return,
                    _ => continue,
                }
            }
        })
        .await
        .expect("create lifecycle timeout");

        // Forced modify of byte-identical content — must re-emit
        // artifact.indexed despite the unchanged bytes. (If the pre-gate
        // wrongly swallowed force, we'd hit index.complete first.)
        bus.emit(
            "watch.modify",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy(), "force": true}),
        );
        let reindexed = timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "artifact.indexed" => return true,
                    Ok(env) if env.type_ == "index.complete" => return false,
                    _ => continue,
                }
            }
        })
        .await
        .expect("forced reindex timeout");
        assert!(
            reindexed,
            "force=true must re-emit artifact.indexed even for unchanged bytes",
        );
    }

    /// G7 — the decouple's core guarantee: a bulk push LARGER than the ingest
    /// channel bound is fully indexed with ZERO loss, because the bounded mpsc
    /// back-pressures the producer (`send().await` blocks when full) instead of
    /// dropping like the old broadcast bus. Drives `run_with_ingest` directly.
    // invariant:17 backpressure-mpsc
    #[tokio::test]
    async fn run_with_ingest_indexes_every_item_under_backpressure() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");

        // Deliberately tiny channel: a bulk burst of N >> 4 would overflow a
        // same-sized broadcast, but here it just back-pressures.
        let (tx, rx) = mpsc::channel::<WatchWork>(4);
        let bus_for_indexer = bus.clone();
        let storage_for_indexer = storage.clone();
        let kb_for_indexer = kb.clone();
        let slug_for_indexer = slug.clone();
        let quarantine_for_indexer = quarantine.clone();
        let indexer = tokio::spawn(async move {
            run_with_ingest(
                kb_for_indexer,
                slug_for_indexer,
                storage_for_indexer,
                bus_for_indexer,
                quarantine_for_indexer,
                rx,
                None,
                None,
                None,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                Arc::new(crate::metrics::PipelineMetrics::disabled()),
                false,
                crate::extmap::ExtensionMap::default(),
                crate::exclusions::IngestGate::default(),
                empty_dedup_cache(),
            )
            .await
        });

        const N: usize = 25;
        for i in 0..N {
            let p = tmp.path().join(format!("doc{i}.html"));
            std::fs::write(
                &p,
                format!("<html><title>Doc {i}</title><body>body {i}</body></html>"),
            )
            .unwrap();
            // Back-pressures once 4 are queued — the send awaits, never drops.
            tx.send(WatchWork {
                kind: WatchKind::Created,
                path: p,
                force: false,
                re_embed: false,
                keep_user_data: false,
                seen_on: None,
                renames: Vec::new(),
            })
            .await
            .unwrap();
        }
        drop(tx); // close the channel → run_with_ingest drains then returns

        // The indexer exits once every sender drops AND the queue is drained.
        timeout(Duration::from_secs(30), indexer)
            .await
            .expect("indexer did not drain + exit")
            .expect("indexer task panicked");

        assert_eq!(
            storage.count_rows().await.unwrap() as usize,
            N,
            "every pushed item must be indexed — no loss under back-pressure",
        );
    }

    /// GC-B7 — the scale-test regression this whole change targets: drive
    /// ~100 small docs through the REAL ingest pipeline via a channel large
    /// enough that every item is already queued before the indexer's first
    /// `rx.recv()`, so `drain_ingest_batch` always has a full backlog to
    /// opportunistically batch from (deterministic — no timing race).
    /// Asserts (a) every doc lands + one `artifact.indexed` fires per doc,
    /// (b) the Lance dataset's manifest-version count is FAR below the doc
    /// count (an upper bound that fails outright on the old one-commit-
    /// per-doc pattern), and (c) an explicit compact+reclaim pass (a
    /// zero-minute retention override — production's real window wouldn't
    /// see anything eligible yet in a fast test) shrinks it further while
    /// every row survives intact.
    #[tokio::test]
    async fn ingest_batching_shares_one_lance_commit_and_reclaims_disk() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");

        const N: usize = 100;
        let (tx, rx) = mpsc::channel::<WatchWork>(INGEST_QUEUE_CAPACITY);
        for i in 0..N {
            let p = tmp.path().join(format!("batch{i}.html"));
            std::fs::write(
                &p,
                format!("<html><title>Batch {i}</title><body>body {i}</body></html>"),
            )
            .unwrap();
            tx.send(WatchWork {
                kind: WatchKind::Created,
                path: p,
                force: false,
                re_embed: false,
                keep_user_data: false,
                seen_on: None,
                renames: Vec::new(),
            })
            .await
            .unwrap();
        }

        // Subscribe BEFORE the indexer starts draining so every
        // `artifact.indexed` is counted.
        let mut rx_events = bus.subscribe();
        let empty_table = storage.dataset_stats().await.unwrap().versions;

        let bus_for_indexer = bus.clone();
        let storage_for_indexer = storage.clone();
        let kb_for_indexer = kb.clone();
        let slug_for_indexer = slug.clone();
        let quarantine_for_indexer = quarantine.clone();
        let indexer = tokio::spawn(async move {
            run_with_ingest(
                kb_for_indexer,
                slug_for_indexer,
                storage_for_indexer,
                bus_for_indexer,
                quarantine_for_indexer,
                rx,
                None,
                None,
                None,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                Arc::new(crate::metrics::PipelineMetrics::disabled()),
                false,
                crate::extmap::ExtensionMap::default(),
                crate::exclusions::IngestGate::default(),
                empty_dedup_cache(),
            )
            .await
        });
        drop(tx); // close the channel → run_with_ingest drains then returns

        timeout(Duration::from_secs(60), indexer)
            .await
            .expect("indexer did not drain + exit")
            .expect("indexer task panicked");

        // (a) every doc landed, and one `artifact.indexed` fired per doc.
        assert_eq!(storage.count_rows().await.unwrap() as usize, N);
        let mut indexed_count = 0;
        loop {
            match timeout(Duration::from_millis(200), rx_events.recv()).await {
                Ok(Ok(env)) if env.type_ == "artifact.indexed" => indexed_count += 1,
                Ok(Ok(_)) => continue,
                _ => break,
            }
        }
        assert_eq!(
            indexed_count, N,
            "one artifact.indexed event must fire per doc, batching or not",
        );

        // (b) far below N Lance manifest versions — proof the docs landed
        // via a handful of batched `upsert_docs` commits, not N singular
        // ones. N=100 docs at the 32-doc cap is AT MOST ceil(100/32)=4
        // upsert commits; a generous upper bound still fails outright on
        // the pre-GC-B7 one-commit-per-doc pattern (which would show ~100).
        let before = storage.dataset_stats().await.unwrap();
        assert!(
            before.versions - empty_table <= 9,
            "expected far fewer than {N} manifest versions from batched \
             commits, got {}",
            before.versions - empty_table
        );

        // (c) compact + physical reclaim (zero-window override — the
        // production 5-minute retention would see nothing eligible yet in a
        // fast test) shrinks the version count further, with every row
        // surviving intact.
        storage
            .compact_all_with_retention(0, true)
            .await
            .expect("compact_all_with_retention should succeed");
        let after = storage.dataset_stats().await.unwrap();
        assert!(
            after.versions < before.versions,
            "compact+reclaim must reduce manifest versions ({} -> {})",
            before.versions,
            after.versions
        );
        assert_eq!(
            storage.count_rows().await.unwrap() as usize,
            N,
            "row data must survive compaction + reclaim intact"
        );
    }

    /// SC1 — the v0.24 restart-with-backlog stall: the dedup pre-gate's
    /// mtime heal used to write UNCONDITIONALLY on
    /// every dedup-skip, so every duplicate emission of an already-indexed
    /// unchanged file (the watcher's initial walk on EVERY restart, the
    /// periodic reconcile over a live backlog, overflow rescans) became a
    /// full-table-scan lance UPDATE + one manifest commit — O(N·fragments)
    /// quadratic, measured in the 20k scale lab as a collapse to ~1 doc/s.
    /// Pin the fix end-to-end through the REAL pipeline: a second indexer
    /// life (fresh in-memory cache, warmed from lance exactly as production
    /// does) re-fed the whole unchanged corpus must add ZERO lance commits.
    #[tokio::test]
    async fn restart_reemission_of_unchanged_corpus_adds_zero_lance_commits() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        const N: usize = 40;
        let mut paths = Vec::with_capacity(N);
        for i in 0..N {
            let p = tmp.path().join(format!("re{i}.html"));
            std::fs::write(
                &p,
                format!("<html><title>Re {i}</title><body>body {i}</body></html>"),
            )
            .unwrap();
            paths.push(p);
        }

        // Pass 1 — cold index (first daemon life).
        let (tx, handle) = spawn_gated_indexer(
            &bus,
            &storage,
            &kb,
            &slug,
            &tmp,
            crate::exclusions::IngestGate::default(),
        );
        for p in &paths {
            tx.send(WatchWork {
                kind: WatchKind::Created,
                path: p.clone(),
                force: false,
                re_embed: false,
                keep_user_data: false,
                seen_on: None,
                renames: Vec::new(),
            })
            .await
            .unwrap();
        }
        drop(tx);
        timeout(Duration::from_secs(60), handle)
            .await
            .expect("pass-1 indexer did not drain + exit")
            .expect("pass-1 indexer panicked");
        assert_eq!(storage.count_rows().await.unwrap() as usize, N);

        let before = storage.dataset_stats().await.unwrap();

        // Pass 2 — simulated restart: a FRESH indexer (its dedup cache
        // warmed from `list_content_hashes`, hashes AND stored mtimes, the
        // production startup path) re-fed every file — exactly what
        // `initial_walk` emits on every daemon start.
        let (tx, handle) = spawn_gated_indexer(
            &bus,
            &storage,
            &kb,
            &slug,
            &tmp,
            crate::exclusions::IngestGate::default(),
        );
        for p in &paths {
            tx.send(WatchWork {
                kind: WatchKind::Created,
                path: p.clone(),
                force: false,
                re_embed: false,
                keep_user_data: false,
                seen_on: None,
                renames: Vec::new(),
            })
            .await
            .unwrap();
        }
        drop(tx);
        timeout(Duration::from_secs(60), handle)
            .await
            .expect("pass-2 indexer did not drain + exit")
            .expect("pass-2 indexer panicked");

        let after = storage.dataset_stats().await.unwrap();
        assert_eq!(
            after.versions, before.versions,
            "re-emitting an unchanged corpus must be write-free; the old \
             unconditional mtime heal added one commit PER FILE \
             ({} -> {} manifest versions)",
            before.versions, after.versions,
        );
        assert_eq!(
            storage.count_rows().await.unwrap() as usize,
            N,
            "row set untouched by the duplicate pass"
        );
    }

    /// SC1 — the heal's ORIGINAL purpose survives the conditional gate: a
    /// touched-but-unchanged file (mtime bumped, bytes identical — the
    /// `git checkout` shape) must still get its stored mtime healed, but
    /// exactly ONCE — even when the duplicate emission arrives twice in the
    /// same life (the cache learns the disk value after the heal) — and a
    /// later restart (cache re-warmed from lance, now carrying the healed
    /// mtime) must add zero further commits.
    #[tokio::test]
    async fn touched_but_unchanged_file_heals_mtime_exactly_once() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let p = tmp.path().join("touch.html");
        std::fs::write(
            &p,
            "<html><title>Touch</title><body>same bytes</body></html>",
        )
        .unwrap();

        let spawn_life = || {
            spawn_gated_indexer(
                &bus,
                &storage,
                &kb,
                &slug,
                &tmp,
                crate::exclusions::IngestGate::default(),
            )
        };

        // Pass 1 — index it.
        let (tx, handle) = spawn_life();
        tx.send(WatchWork {
            kind: WatchKind::Created,
            path: p.clone(),
            force: false,
            re_embed: false,
            keep_user_data: false,
            seen_on: None,
            renames: Vec::new(),
        })
        .await
        .unwrap();
        drop(tx);
        timeout(Duration::from_secs(30), handle)
            .await
            .expect("pass-1 drain")
            .expect("pass-1 panic");

        let rows = storage.list_content_hashes().await.unwrap();
        assert_eq!(rows.len(), 1);
        let stored0 = rows[0].2.expect("a freshly indexed row stores its mtime");

        // Bump the on-disk mtime WITHOUT changing bytes.
        let bumped = stored0 + 10;
        std::fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(bumped as u64))
            .unwrap();

        let before = storage.dataset_stats().await.unwrap();

        // Pass 2 — restart; the SAME file emitted TWICE. First duplicate
        // heals (disk != stored), second is free (cache learned the value).
        let (tx, handle) = spawn_life();
        for _ in 0..2 {
            tx.send(WatchWork {
                kind: WatchKind::Modified,
                path: p.clone(),
                force: false,
                re_embed: false,
                keep_user_data: false,
                seen_on: None,
                renames: Vec::new(),
            })
            .await
            .unwrap();
        }
        drop(tx);
        timeout(Duration::from_secs(30), handle)
            .await
            .expect("pass-2 drain")
            .expect("pass-2 panic");

        let after = storage.dataset_stats().await.unwrap();
        assert_eq!(
            after.versions,
            before.versions + 1,
            "a genuine touch heals in exactly ONE commit (two duplicate \
             emissions must not double-heal)"
        );
        let rows = storage.list_content_hashes().await.unwrap();
        assert_eq!(
            rows[0].2,
            Some(bumped),
            "stored mtime healed to the bumped disk value"
        );
        assert_eq!(
            storage.count_rows().await.unwrap(),
            1,
            "no re-index — the byte-identity gate still holds"
        );

        // Pass 3 — another restart: the warm-up now carries the healed
        // mtime, so re-emitting the file is fully write-free.
        let (tx, handle) = spawn_life();
        tx.send(WatchWork {
            kind: WatchKind::Modified,
            path: p.clone(),
            force: false,
            re_embed: false,
            keep_user_data: false,
            seen_on: None,
            renames: Vec::new(),
        })
        .await
        .unwrap();
        drop(tx);
        timeout(Duration::from_secs(30), handle)
            .await
            .expect("pass-3 drain")
            .expect("pass-3 panic");
        let last = storage.dataset_stats().await.unwrap();
        assert_eq!(
            last.versions, after.versions,
            "the healed mtime persists across restarts — no further writes"
        );
    }

    /// Files touched together (a `git checkout`) are healed in one commit,
    /// also when they fill more than one ingest batch, and each row stores
    /// its own file's time. A file whose bytes changed as well keeps the
    /// time its upsert stored.
    #[tokio::test]
    async fn many_touched_files_heal_in_one_commit() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        const N: usize = INGEST_BATCH_MAX_DOCS + 8;
        let paths: Vec<PathBuf> = (0..N)
            .map(|i| tmp.path().join(format!("touch{i:02}.html")))
            .collect();
        for (i, p) in paths.iter().enumerate() {
            std::fs::write(
                p,
                format!("<html><title>T {i}</title><body>{i}</body></html>"),
            )
            .unwrap();
        }
        let set_mtime = |p: &Path, secs: u64| {
            std::fs::File::options()
                .write(true)
                .open(p)
                .unwrap()
                .set_modified(UNIX_EPOCH + Duration::from_secs(secs))
                .unwrap()
        };
        let run = |emit: Vec<PathBuf>| {
            let (tx, handle) = spawn_gated_indexer(
                &bus,
                &storage,
                &kb,
                &slug,
                &tmp,
                crate::exclusions::IngestGate::default(),
            );
            async move {
                for path in emit {
                    tx.send(WatchWork {
                        kind: WatchKind::Modified,
                        path,
                        force: false,
                        re_embed: false,
                        keep_user_data: false,
                        seen_on: None,
                        renames: Vec::new(),
                    })
                    .await
                    .unwrap();
                }
                drop(tx);
                timeout(Duration::from_secs(60), handle)
                    .await
                    .expect("indexer did not drain + exit")
                    .expect("indexer panicked");
            }
        };
        async fn stored(storage: &StorageHandle) -> Vec<i64> {
            let mut rows = storage.list_reconcile_rows().await.unwrap();
            rows.sort_by(|a, b| a.1.cmp(&b.1));
            rows.into_iter().map(|r| r.2.unwrap()).collect()
        }

        run(paths.clone()).await;
        assert_eq!(storage.count_rows().await.unwrap() as usize, N);

        for (i, p) in paths.iter().enumerate() {
            set_mtime(p, 1_600_000_000 + i as u64);
        }
        let before = storage.dataset_stats().await.unwrap().versions;
        run(paths.clone()).await;
        assert_eq!(
            storage.dataset_stats().await.unwrap().versions,
            before + 1,
            "{N} touched files must share one commit"
        );
        let want: Vec<i64> = (0..N as i64).map(|i| 1_600_000_000 + i).collect();
        assert_eq!(stored(&storage).await, want);

        // Two touched files around one whose content changed.
        set_mtime(&paths[0], 1_700_000_000);
        std::fs::write(
            &paths[1],
            "<html><title>T 1</title><body>edited</body></html>",
        )
        .unwrap();
        set_mtime(&paths[1], 1_700_000_001);
        set_mtime(&paths[2], 1_700_000_002);
        run(paths[..3].to_vec()).await;
        let got = stored(&storage).await;
        assert_eq!(got[..3], [1_700_000_000, 1_700_000_001, 1_700_000_002]);
        assert_eq!(got[3..], want[3..]);
    }

    /// GC-F2 — the GC-B7 fallback's error-isolation contract
    /// (`flush_prepared_batch`): the batched `upsert_docs` is ONE atomic
    /// Lance `merge_insert`, so a single poisoned doc fails the WHOLE batch
    /// without saying which doc sank it; the per-doc singular fallback must
    /// then (a) still land every healthy doc, (b) record the poison alone as
    /// a storage failure (errors table + `error` event, dedup cache left
    /// clean so its next watch event retries), and (c) return normally so
    /// the drain worker keeps processing subsequent batches.
    ///
    /// The poison is a dim-mismatched embedding — the exact stray the
    /// fallback's own comment names; that it fails `upsert_docs` is pinned
    /// at the storage level by
    /// `lance::upsert_with_wrong_dim_returns_storage_error_not_panic`. It
    /// cannot be staged through `run_with_ingest` end-to-end: with no
    /// embedder every prepared doc carries `embedding: None` (valid at any
    /// width), and a real wrong-dim embedder would poison every doc in the
    /// batch, not one. So each doc goes through the REAL `prepare_doc` and
    /// only the middle one's embedding is doctored — the same artifact a
    /// mismatched embedder output would produce — before the batch is
    /// flushed through the REAL `flush_prepared_batch`. The pre-flight
    /// assert proves the batched arm fails with the poison aboard, so every
    /// row that lands can ONLY have come through the fallback loop.
    #[tokio::test]
    async fn poisoned_doc_in_batch_falls_back_per_doc_and_only_it_fails() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let metrics = crate::metrics::PipelineMetrics::disabled();
        let extensions = crate::extmap::ExtensionMap::default();
        let indexed_hashes: DedupCache = Arc::new(Mutex::new(HashMap::new()));

        // Four real files through the REAL prepare stage (mirroring the
        // drain loop's per-file begin_run). Three form the poisoned batch;
        // the fourth is held back as the (c) follow-up batch.
        let mut prepared: Vec<PreparedDoc> = Vec::new();
        for i in 0..4 {
            let p = tmp.path().join(format!("iso{i}.html"));
            std::fs::write(
                &p,
                format!("<html><title>Iso {i}</title><body>body {i}</body></html>"),
            )
            .unwrap();
            let run_id = storage.begin_run(slug.clone(), unix_now()).await.unwrap();
            let doc = prepare_doc(
                &kb,
                &slug,
                tmp.path(),
                &storage,
                &bus,
                &quarantine,
                &p,
                ChangeKind::Created,
                false,
                false,
                None,
                &run_id,
                indexed_hashes.clone(),
                &metrics,
                false,
                &extensions,
                &crate::exclusions::IngestGate::default(),
                None,
            )
            .await
            .expect("prepare_doc must succeed for a healthy file")
            .expect("a fresh file must not hit the dedup gate");
            prepared.push(doc);
        }
        let followup = prepared.pop().unwrap();
        let healthy_ids = vec![
            prepared[0].artifact_id.as_str().to_string(),
            prepared[2].artifact_id.as_str().to_string(),
        ];
        let poison_id = prepared[1].artifact_id.as_str().to_string();
        let poison_path = prepared[1].path.clone();

        // Poison the MIDDLE doc: a 999-wide vector against the kb's fresh
        // 384-wide dataset (`Storage::open` with `config_dim: None`).
        prepared[1].doc.embedding = Some(vec![0.0; 999]);

        // Pre-flight: the batched arm MUST fail with the poison aboard —
        // otherwise this test never reaches the fallback branch.
        let batch_docs: Vec<Doc> = prepared.iter().map(|p| p.doc.clone()).collect();
        assert!(
            storage.upsert_docs(batch_docs).await.is_err(),
            "precondition: the atomic batch upsert must fail with a \
             dim-mismatched doc aboard",
        );
        assert_eq!(
            storage.count_rows().await.unwrap(),
            0,
            "the failed batch attempt must not commit any row",
        );

        // Subscribe BEFORE the flush so its event trail is captured.
        let mut rx_events = bus.subscribe();
        flush_prepared_batch(
            prepared,
            &kb,
            &slug,
            tmp.path(),
            &storage,
            &bus,
            &quarantine,
            None,
            indexed_hashes.clone(),
            crate::iframe::DEFAULT_HOST_SUFFIX,
            crate::vcs::VersionsMode::Off,
            &metrics,
            false,
        )
        .await;

        // (a) both healthy docs landed — only reachable via the singular
        // fallback (the batched arm was proven to fail above) — and the
        // poisoned row alone is absent.
        assert_eq!(
            storage.count_rows().await.unwrap(),
            2,
            "the two healthy docs must land despite the poisoned batch-mate",
        );
        for id in &healthy_ids {
            assert!(
                storage.get_by_id(id.clone()).await.unwrap().is_some(),
                "healthy doc {id} must be present after the fallback",
            );
        }
        assert!(
            storage
                .get_by_id(poison_id.clone())
                .await
                .unwrap()
                .is_none(),
            "the poisoned doc must NOT land",
        );

        // (b) the poison alone is recorded, with the fallback arm's message
        // shape — `format!("upsert: {e}")` exists only in that arm.
        let errs = storage.list_open_errors().await.unwrap();
        assert_eq!(errs.len(), 1, "exactly one recorded failure: {errs:?}");
        assert_eq!(errs[0].kind, "storage");
        assert_eq!(errs[0].path, poison_path);
        assert!(
            errs[0].message.starts_with("upsert:"),
            "must be the fallback's per-doc upsert failure, got: {}",
            errs[0].message
        );

        // The dedup cache holds ONLY the healthy hashes — the poison stays
        // retryable on its next watch event.
        {
            let cache = indexed_hashes.lock().unwrap();
            for id in &healthy_ids {
                assert!(cache.contains_key(id), "healthy {id} enters the cache");
            }
            assert!(
                !cache.contains_key(&poison_id),
                "a failed doc must not poison the dedup cache",
            );
        }

        // Event trail: one `artifact.indexed` per healthy doc, one `error`
        // (kind=storage) for the poison — the batching-or-not event
        // contract of the neighbouring test, minus the doc that failed.
        let mut indexed_ids: Vec<String> = Vec::new();
        let mut error_kinds: Vec<String> = Vec::new();
        loop {
            match timeout(Duration::from_millis(200), rx_events.recv()).await {
                Ok(Ok(env)) if env.type_ == "artifact.indexed" => indexed_ids.push(
                    env.payload["artifact_id"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                ),
                Ok(Ok(env)) if env.type_ == "error" => {
                    error_kinds.push(env.payload["kind"].as_str().unwrap_or_default().to_string())
                }
                Ok(Ok(_)) => continue,
                _ => break,
            }
        }
        indexed_ids.sort();
        let mut want = healthy_ids.clone();
        want.sort();
        assert_eq!(
            indexed_ids, want,
            "artifact.indexed fires for exactly the healthy docs",
        );
        assert_eq!(error_kinds, ["storage"], "one error event for the poison");

        // (c) no panic + the worker keeps going: a follow-up healthy batch
        // over the SAME storage lands cleanly after the poisoned one. (A
        // panic anywhere in the fallback would already have failed the
        // flush await above.)
        flush_prepared_batch(
            vec![followup],
            &kb,
            &slug,
            tmp.path(),
            &storage,
            &bus,
            &quarantine,
            None,
            indexed_hashes,
            crate::iframe::DEFAULT_HOST_SUFFIX,
            crate::vcs::VersionsMode::Off,
            &metrics,
            false,
        )
        .await;
        assert_eq!(
            storage.count_rows().await.unwrap(),
            3,
            "indexing must continue normally after a poisoned batch",
        );
    }

    // A fake kb-embedder that would succeed if it were ever invoked. Used by
    // `quarantined_doc_skips_embed_and_still_indexes` below: if the
    // quarantine gate is broken and an embed IS attempted, the doc ends up
    // WITH an embedding (a loud, immediate assertion failure) instead of the
    // test hanging on an unresponsive fake subprocess.
    #[cfg(unix)]
    const ALWAYS_OK_EMBEDDER: &str = r#"#!/bin/sh
printf '{"kind":"ready","model":"bge-small-en-v1.5","dim":3}\n'
while IFS= read -r line; do
  case "$line" in
    *'"kind":"shutdown"'*) exit 0 ;;
    *'"kind":"embed"'*)
      rid=$(printf '%s' "$line" | sed 's/.*"req_id":\([0-9][0-9]*\).*/\1/')
      printf '{"kind":"embed_ok","req_id":%s,"vectors":[[0.1,0.2,0.3]]}\n' "$rid"
      ;;
  esac
done
"#;

    /// 2026-08-21 ci-host incident hotfix, defect 3: before this fix, quarantine
    /// copied the offending file to the state dir but never gated FUTURE
    /// embed attempts — a 292MB session HTML kept getting a fresh doc-level
    /// embed on every hourly reconcile pass, OOM-looping the embedder (81
    /// quarantine events, RestartCount 198). Seeds the SAME `(path,
    /// content_hash)` failure state `record_failure` itself produces, then
    /// runs the doc through the REAL `prepare_doc` with a live (fake-
    /// subprocess) IPC embedder, and asserts: the doc still lands in the
    /// index (BM25/keyword-searchable — the embedding column is nullable by
    /// design), carries NO embedding, and the gated pass records no new
    /// error row (no counter inflation, no repeated quarantine copies).
    ///
    /// Seeding note: `record_error` dedups by `(path, content_hash)` — the
    /// FIRST call inserts `retry_count = 0`, and only LATER calls bump it
    /// (`storage/sqlite.rs::record_error`, pinned by
    /// `retry_count_returns_current_value`). So landing the STORED value at
    /// exactly `QUARANTINE_THRESHOLD` — the gate's own comparison — takes
    /// `QUARANTINE_THRESHOLD + 1` calls; this is the identical arithmetic
    /// `record_failure`'s own `retries + 1 >= QUARANTINE_THRESHOLD`
    /// quarantine check already relies on. The precondition assertion below
    /// pins the seeded value so a future change to that arithmetic fails
    /// here first, not via a confusing downstream assertion.
    #[cfg(unix)]
    #[tokio::test]
    async fn quarantined_doc_skips_embed_and_still_indexes() {
        use std::os::unix::fs::PermissionsExt;

        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let metrics = crate::metrics::PipelineMetrics::disabled();
        let extensions = crate::extmap::ExtensionMap::default();
        let indexed_hashes: DedupCache = Arc::new(Mutex::new(HashMap::new()));

        // `Embedder::spawn_ipc` is synchronous (blocking IO on a bounded
        // handshake thread) — no `.await` inside this block — so the
        // process-global `KB_EMBEDDER_BIN` mutation + the lock guarding it
        // stay entirely off the async call graph (clippy::await_holding_lock
        // forbids holding a `std::sync::Mutex` guard across an await point).
        // Shared with embed_ipc.rs's own fake-subprocess tests: both mutate
        // the SAME env var, so they must serialise on the SAME lock (see
        // that module's `ENV_LOCK` doc). The var is unset again before the
        // guard drops — nothing later in this test re-reads it (the gate
        // under test means the embedder is never actually invoked).
        let embedder: Arc<Mutex<Embedder>> = {
            let _env_guard = crate::embed_ipc::tests::ENV_LOCK
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let script = tmp.path().join("always-ok-embedder.sh");
            std::fs::write(&script, ALWAYS_OK_EMBEDDER).unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::env::set_var("KB_EMBEDDER_BIN", &script);
            let e = Embedder::spawn_ipc("bge-small-en-v1.5", tmp.path().to_path_buf(), 19).unwrap();
            std::env::remove_var("KB_EMBEDDER_BIN");
            Arc::new(Mutex::new(e))
        };

        let path = tmp.path().join("quarantined.html");
        std::fs::write(
            &path,
            "<html><title>Big</title><body>quarantine me</body></html>",
        )
        .unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let (_artifact_id, content_hash, _rel) = identity_for(&path, tmp.path(), &bytes);

        for i in 0..=QUARANTINE_THRESHOLD {
            storage
                .record_error(
                    "embed".to_string(),
                    slug.clone(),
                    path.clone(),
                    format!("embed failed: simulated OOM #{i}"),
                    Some(content_hash.clone()),
                    unix_now(),
                )
                .await
                .unwrap();
        }
        let seeded_retries = storage
            .retry_count_for_path_hash(path.clone(), content_hash.clone())
            .await
            .unwrap();
        assert_eq!(
            seeded_retries, QUARANTINE_THRESHOLD,
            "precondition: stored retry_count must reach QUARANTINE_THRESHOLD"
        );
        let errors_before = storage.list_open_errors().await.unwrap().len();

        // Subscribe BEFORE `prepare_doc` so its (synchronous) `index.
        // embed_skipped` emit is captured.
        let mut rx_events = bus.subscribe();

        let run_id = storage.begin_run(slug.clone(), unix_now()).await.unwrap();
        let prepared = prepare_doc(
            &kb,
            &slug,
            tmp.path(),
            &storage,
            &bus,
            &quarantine,
            &path,
            ChangeKind::Created,
            false,
            false,
            Some(&embedder),
            &run_id,
            indexed_hashes.clone(),
            &metrics,
            false,
            &extensions,
            &crate::exclusions::IngestGate::default(),
            None,
        )
        .await
        .expect("prepare_doc must succeed for an already-quarantined-but-readable file")
        .expect("a fresh dedup-cache entry must not hit the unchanged-content gate");

        assert!(
            prepared.doc.embedding.is_none(),
            "an already-quarantined doc must NOT get a fresh doc-level embedding"
        );
        let artifact_id_str = prepared.artifact_id.as_str().to_string();

        flush_prepared_batch(
            vec![prepared],
            &kb,
            &slug,
            tmp.path(),
            &storage,
            &bus,
            &quarantine,
            None,
            indexed_hashes,
            crate::iframe::DEFAULT_HOST_SUFFIX,
            crate::vcs::VersionsMode::Off,
            &metrics,
            false,
        )
        .await;

        assert!(
            storage
                .get_by_id(artifact_id_str.clone())
                .await
                .unwrap()
                .is_some(),
            "the doc IS in the index despite the gated embed"
        );
        assert!(
            storage
                .embedding_by_id(artifact_id_str)
                .await
                .unwrap()
                .is_none(),
            "the persisted row must carry NO embedding"
        );

        let errors_after = storage.list_open_errors().await.unwrap().len();
        assert_eq!(
            errors_after, errors_before,
            "the gated pass must not record a new error row (no counter inflation)"
        );

        let saw_skip_event = timeout(Duration::from_millis(500), async {
            loop {
                match rx_events.recv().await {
                    Ok(env) if env.type_ == "index.embed_skipped" => return true,
                    Ok(_) => continue,
                    Err(_) => return false,
                }
            }
        })
        .await
        .unwrap_or(false);
        assert!(
            saw_skip_event,
            "index.embed_skipped must fire for the gated doc"
        );
    }

    // A fake kb-embedder whose every vector is distinct (its first component
    // counts the embedded texts), so a test can tell a copied vector from a
    // freshly computed one. One vector per text; texts are counted by commas,
    // so the fixture must not contain any.
    #[cfg(unix)]
    const COUNTING_EMBEDDER: &str = r#"#!/bin/sh
printf '{"kind":"ready","model":"bge-small-en-v1.5","dim":384}\n'
tail=$(awk 'BEGIN{for(i=1;i<384;i++) printf ",0.5"}')
n=0
while IFS= read -r line; do
  case "$line" in
    *'"kind":"shutdown"'*) exit 0 ;;
    *'"kind":"embed"'*)
      rid=$(printf '%s' "$line" | sed 's/.*"req_id":\([0-9][0-9]*\).*/\1/')
      texts=$(printf '%s' "$line" | sed -n 's/.*"texts":\[\(.*\)\]}.*/\1/p' | tr -cd ',' | wc -c)
      vecs=""
      for _ in $(seq 0 "$texts"); do
        n=$((n+1))
        vecs="$vecs${vecs:+,}[$n$tail]"
      done
      printf '{"kind":"embed_ok","req_id":%s,"vectors":[%s]}\n' "$rid" "$vecs"
      ;;
  esac
done
"#;

    /// A metadata-only edit changes the file's hash but not the text the
    /// embedder reads, so the pass must refresh the row WITHOUT calling the
    /// embedder. Before the fix each salience patch cost one full embed, and a
    /// burst of patches kept recall on the old values until the serial embeds
    /// had drained. A body edit and the `re_embed` hatch must still embed.
    #[cfg(unix)]
    #[tokio::test]
    async fn metadata_only_edit_refreshes_the_row_without_calling_the_embedder() {
        use std::os::unix::fs::PermissionsExt;

        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let metrics = crate::metrics::PipelineMetrics::disabled();
        let extensions = crate::extmap::ExtensionMap::default();

        // Same env-lock discipline as `quarantined_doc_skips_embed_and_still_indexes`.
        let embedder: Arc<Mutex<Embedder>> = {
            let _env_guard = crate::embed_ipc::tests::ENV_LOCK
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let script = tmp.path().join("counting-embedder.sh");
            std::fs::write(&script, COUNTING_EMBEDDER).unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::env::set_var("KB_EMBEDDER_BIN", &script);
            let e = Embedder::spawn_ipc("bge-small-en-v1.5", tmp.path().to_path_buf(), 19).unwrap();
            std::env::remove_var("KB_EMBEDDER_BIN");
            Arc::new(Mutex::new(e))
        };

        let path = tmp.path().join("memory.html");
        let page = |salience: &str, body: &str| {
            format!(
                "<html><head><title>M</title>\
                 <meta name=\"kb-category\" content=\"memory-user\">\
                 <meta name=\"kb-salience\" content=\"{salience}\"></head>\
                 <body><p>{body}</p></body></html>"
            )
        };

        for chunked in [false, true] {
            let indexed_hashes: DedupCache = Arc::new(Mutex::new(HashMap::new()));
            // Index the file as it is on disk; return (salience, the doc
            // vector's distinguishing component, chunk vector components).
            let index = |re_embed: bool| {
                let (path, hashes) = (path.clone(), indexed_hashes.clone());
                let (kb, slug, storage, bus) = (&kb, &slug, &storage, &bus);
                let (root, quarantine) = (tmp.path(), &quarantine);
                let (embedder, metrics, extensions) = (&embedder, &metrics, &extensions);
                async move {
                    let run_id = storage.begin_run(slug.clone(), unix_now()).await.unwrap();
                    let prepared = prepare_doc(
                        kb,
                        slug,
                        root,
                        storage,
                        bus,
                        quarantine,
                        &path,
                        ChangeKind::Modified,
                        re_embed,
                        re_embed,
                        Some(embedder),
                        &run_id,
                        hashes.clone(),
                        metrics,
                        chunked,
                        extensions,
                        &crate::exclusions::IngestGate::default(),
                        None,
                    )
                    .await
                    .expect("prepare_doc must succeed")
                    .expect("changed bytes must not hit the dedup gate");
                    let id = prepared.artifact_id.as_str().to_string();
                    let chunk_vecs: Vec<f32> = prepared
                        .chunk_docs
                        .iter()
                        .map(|c| c.embedding.as_ref().unwrap()[0])
                        .collect();
                    flush_prepared_batch(
                        vec![prepared],
                        kb,
                        slug,
                        root,
                        storage,
                        bus,
                        quarantine,
                        None,
                        hashes,
                        crate::iframe::DEFAULT_HOST_SUFFIX,
                        crate::vcs::VersionsMode::Off,
                        metrics,
                        chunked,
                    )
                    .await;
                    let row = storage.list_docs(10).await.unwrap().remove(0);
                    let vec = storage.embedding_by_id(id).await.unwrap().unwrap();
                    (row.kb_salience, vec[0], chunk_vecs)
                }
            };

            std::fs::write(&path, page("0.5", "the quokka naps at noon")).unwrap();
            let (_, first, first_chunks) = index(false).await;
            assert_eq!(first_chunks.is_empty(), !chunked);

            std::fs::write(&path, page("0.1", "the quokka naps at noon")).unwrap();
            let (salience, vec, chunks) = index(false).await;
            assert_eq!(salience, Some(0.1), "the row must carry the new salience");
            assert_eq!(
                (vec, &chunks),
                (first, &first_chunks),
                "an unchanged body must keep its stored vectors (chunked={chunked})"
            );

            std::fs::write(&path, page("0.1", "the quokka wakes at dusk")).unwrap();
            let (_, edited, _) = index(false).await;
            assert_ne!(edited, first, "a changed body must be embedded again");

            let (_, forced, _) = index(true).await;
            assert_ne!(forced, edited, "re_embed must embed an unchanged body");
        }
    }

    #[tokio::test]
    async fn non_enoent_read_failure_still_emits_error_event() {
        // OL ERR1 — ENOENT is a delete (see
        // `enoent_during_ingest_is_a_delete_not_an_error`); any OTHER io
        // read failure (here EISDIR: the path is a directory) still records.
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");

        let indexer_rx = bus.subscribe();
        let bus_for_indexer = bus.clone();
        let storage_for_indexer = storage.clone();
        let kb_for_indexer = kb.clone();
        let slug_for_indexer = slug.clone();
        let quarantine_for_indexer = quarantine.clone();
        let _indexer = tokio::spawn(async move {
            run(
                kb_for_indexer,
                slug_for_indexer,
                storage_for_indexer,
                bus_for_indexer,
                quarantine_for_indexer,
                indexer_rx,
                None,
                None,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                0,
                Vec::new(),
            )
            .await
        });

        let mut rx = bus.subscribe();
        let missing = tmp.path().join("is-a-dir.html");
        std::fs::create_dir(&missing).unwrap();
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": missing.to_string_lossy()}),
        );

        let env = timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "error" => return env,
                    _ => continue,
                }
            }
        })
        .await
        .expect("error event timeout");
        assert_eq!(env.payload["kind"].as_str().unwrap(), "io");
        assert_eq!(env.payload["kb"].as_str().unwrap(), "smoke");
    }

    #[tokio::test]
    async fn other_kb_events_are_ignored() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");

        let indexer_rx = bus.subscribe();
        let bus_for_indexer = bus.clone();
        let storage_for_indexer = storage.clone();
        let kb_for_indexer = kb.clone();
        let slug_for_indexer = slug.clone();
        let quarantine_for_indexer = quarantine.clone();
        let _indexer = tokio::spawn(async move {
            run(
                kb_for_indexer,
                slug_for_indexer,
                storage_for_indexer,
                bus_for_indexer,
                quarantine_for_indexer,
                indexer_rx,
                None,
                None,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                0,
                Vec::new(),
            )
            .await
        });

        // Emit for a DIFFERENT kb.
        bus.emit(
            "watch.create",
            json!({"kb": "other-kb", "path": "/tmp/whatever.html"}),
        );

        // Give the indexer a beat to (not) react.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(storage.count_rows().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn run_lifecycle_emits_start_file_complete() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");

        let indexer_rx = bus.subscribe();
        let bus_for_indexer = bus.clone();
        let storage_for_indexer = storage.clone();
        let kb_for_indexer = kb.clone();
        let slug_for_indexer = slug.clone();
        let quarantine_for_indexer = quarantine.clone();
        let _indexer = tokio::spawn(async move {
            run(
                kb_for_indexer,
                slug_for_indexer,
                storage_for_indexer,
                bus_for_indexer,
                quarantine_for_indexer,
                indexer_rx,
                None,
                None,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                0,
                Vec::new(),
            )
            .await
        });

        let html_path = tmp.path().join("a.html");
        std::fs::write(&html_path, "<html><title>X</title></html>").unwrap();
        let mut rx = bus.subscribe();

        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );

        let mut saw_start = false;
        let mut saw_file = false;
        let mut saw_complete = false;

        timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) => match env.type_.as_str() {
                        "index.start" => saw_start = true,
                        "index.file" => saw_file = true,
                        "index.complete" => {
                            saw_complete = true;
                            break;
                        }
                        _ => {}
                    },
                    Err(_) => continue,
                }
            }
        })
        .await
        .unwrap();

        assert!(saw_start);
        assert!(saw_file);
        assert!(saw_complete);
    }

    // --- v0.3 G2 anchor-stale --------------------------------------------

    /// Block until an `artifact.indexed` envelope for `artifact_id` arrives
    /// (5s cap). The sidecar write precedes that emit, so the caller can
    /// inspect the persisted anchor-stale set immediately after.
    async fn wait_for_indexed(
        rx: &mut tokio::sync::broadcast::Receiver<crate::types::Envelope>,
        artifact_id: &str,
    ) {
        timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env)
                        if env.type_ == "artifact.indexed"
                            && env.payload["artifact_id"].as_str() == Some(artifact_id) =>
                    {
                        return
                    }
                    _ => continue,
                }
            }
        })
        .await
        .expect("artifact.indexed never fired");
    }

    #[tokio::test]
    async fn comment_anchor_stale_fires_when_section_id_disappears() {
        use crate::review::{Anchor, Author, Comment, CommentStatus, ReviewFile};
        use chrono::Utc;
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let review_dir = tmp.path().join(".review");
        std::fs::create_dir_all(&review_dir).unwrap();

        // The artifact_id is the source-relative path. Drop a review
        // file at <id>.json, index the HTML, and assert the open
        // comment's anchor (which doesn't bind to this content) fires
        // `comment.anchor_stale`.
        let html_path = tmp.path().join("regen.html");
        let final_html = "<html><body><section id=\"new-id\">\
             <h2>Rewritten</h2><p>different text entirely</p></section></body></html>";
        std::fs::write(&html_path, final_html).unwrap();
        let id = crate::ids::ArtifactId::from_path("regen.html");

        let mut review = ReviewFile::empty_skeleton(&kb, id.as_str(), "regen");
        review.comments.push(Comment {
            id: "c_stale".into(),
            status: CommentStatus::Open,
            file: id.as_str().to_string(),
            file_label: "main".into(),
            anchor: Anchor::Section {
                id: "vanishing-id".into(),
                tag: Some("section".into()),
                snippet: None,
            },
            author: Author::You,
            body: "anchor binds to a section the new HTML doesn't have".into(),
            created_at: Utc::now(),
            edited_at: None,
            replies: vec![],
            choices: vec![],
            attachments: vec![],
            user: None,
            tags: Vec::new(),
            private: false,
        });
        let review_path = review_dir.join(format!("{}.json", id.as_str()));
        crate::review::save_atomic(&review_path, &review, None).unwrap();

        // Spawn the indexer with the review_dir wired.
        let indexer_rx = bus.subscribe();
        let bus_for_indexer = bus.clone();
        let storage_for_indexer = storage.clone();
        let kb_for_indexer = kb.clone();
        let slug_for_indexer = slug.clone();
        let quarantine_for_indexer = quarantine.clone();
        let review_for_indexer = Some(review_dir.clone());
        let _indexer = tokio::spawn(async move {
            run(
                kb_for_indexer,
                slug_for_indexer,
                storage_for_indexer,
                bus_for_indexer,
                quarantine_for_indexer,
                indexer_rx,
                None,
                review_for_indexer,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                0,
                Vec::new(),
            )
            .await
        });

        let mut rx = bus.subscribe();
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );

        let stale = timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "comment.anchor_stale" => return env,
                    _ => continue,
                }
            }
        })
        .await
        .expect("comment.anchor_stale never fired");
        assert_eq!(stale.payload["kb"].as_str(), Some(kb.as_str()));
        assert_eq!(stale.payload["comment_id"].as_str(), Some("c_stale"));
        assert_eq!(stale.payload["artifact_id"].as_str(), Some(id.as_str()));
        // Track U — the event carries the source-relative path so the
        // SPA dashboard can build the path permalink from a live event.
        assert_eq!(
            stale.payload["source_relative"].as_str(),
            Some("regen.html")
        );
        // Storage should also have ingested the new doc.
        assert!(storage.count_rows().await.unwrap() >= 1);
    }

    /// v0.44 P2 (A2-6): a stale anchor on a PRIVATE note must not appear on
    /// the live bus (`kb push` forwards it to an agent), while the same
    /// staleness on a public comment in the SAME file still fires — so the
    /// test cannot pass because the indexer never got that far — and the
    /// note is still recorded in the operator-readable sidecar.
    #[tokio::test]
    async fn private_note_anchor_stale_is_not_published_but_is_recorded() {
        use crate::review::{Anchor, Author, Comment, CommentStatus, ReviewFile};
        use chrono::Utc;
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let review_dir = tmp.path().join(".review");
        std::fs::create_dir_all(&review_dir).unwrap();
        let html_path = tmp.path().join("notes.html");
        std::fs::write(
            &html_path,
            "<html><body><section id=\"new-id\"><h2>Rewritten</h2></section></body></html>",
        )
        .unwrap();
        let id = crate::ids::ArtifactId::from_path("notes.html");
        let mk = |cid: &str, private: bool| Comment {
            id: cid.into(),
            status: CommentStatus::Open,
            file: id.as_str().to_string(),
            file_label: "main".into(),
            anchor: Anchor::Section {
                id: "vanishing-id".into(),
                tag: Some("section".into()),
                snippet: None,
            },
            author: Author::You,
            body: "stale".into(),
            created_at: Utc::now(),
            edited_at: None,
            replies: vec![],
            choices: vec![],
            attachments: vec![],
            user: None,
            tags: Vec::new(),
            private,
        };
        let mut review = ReviewFile::empty_skeleton(&kb, id.as_str(), "notes");
        review.comments.push(mk("c_note", true));
        review.comments.push(mk("c_public", false));
        let review_path = review_dir.join(format!("{}.json", id.as_str()));
        crate::review::save_atomic(&review_path, &review, None).unwrap();

        let indexer_rx = bus.subscribe();
        let (bus2, storage2, kb2, slug2, q2) = (
            bus.clone(),
            storage.clone(),
            kb.clone(),
            slug.clone(),
            quarantine.clone(),
        );
        let review_for_indexer = Some(review_dir.clone());
        let _indexer = tokio::spawn(async move {
            run(
                kb2,
                slug2,
                storage2,
                bus2,
                q2,
                indexer_rx,
                None,
                review_for_indexer,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                0,
                Vec::new(),
            )
            .await
        });
        let mut rx = bus.subscribe();
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        let mut stale_ids: Vec<String> = Vec::new();
        let _ = timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "comment.anchor_stale" => {
                        stale_ids.push(env.payload["comment_id"].as_str().unwrap().to_string());
                        // The public comment fired: the pass has reached the
                        // anchor loop for this file. Give the (absent) note
                        // frame a beat to show up, then stop.
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        while let Ok(env) = rx.try_recv() {
                            if env.type_ == "comment.anchor_stale" {
                                stale_ids
                                    .push(env.payload["comment_id"].as_str().unwrap().to_string());
                            }
                        }
                        return;
                    }
                    _ => continue,
                }
            }
        })
        .await;
        assert_eq!(
            stale_ids,
            vec!["c_public".to_string()],
            "got: {stale_ids:?}"
        );
    }

    #[tokio::test]
    async fn deleted_comment_pruned_from_anchor_sidecar_on_reindex() {
        // R5 — when a comment is deleted (the DELETE handler removes it
        // from the review file + prunes the on-disk sidecar), the next
        // reindex must NOT resurrect its stale key. `anchors::retain_open`
        // drops keys for comments no longer in the file.
        use crate::review::{Anchor, Author, Comment, CommentStatus, ReviewFile};
        use chrono::Utc;
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let review_dir = tmp.path().join(".review");
        std::fs::create_dir_all(&review_dir).unwrap();

        let html_path = tmp.path().join("prune.html");
        std::fs::write(
            &html_path,
            "<html><body><section id=\"here\"><h2>One</h2><p>first</p></section></body></html>",
        )
        .unwrap();
        let id = crate::ids::ArtifactId::from_path("prune.html");

        // One open comment whose section anchor doesn't bind → goes stale.
        let mut review = ReviewFile::empty_skeleton(&kb, id.as_str(), "prune");
        review.comments.push(Comment {
            id: "c_stale".into(),
            status: CommentStatus::Open,
            file: id.as_str().to_string(),
            file_label: "main".into(),
            anchor: Anchor::Section {
                id: "no-such-id".into(),
                tag: Some("section".into()),
                snippet: None,
            },
            author: Author::You,
            body: "stale".into(),
            created_at: Utc::now(),
            edited_at: None,
            replies: vec![],
            choices: vec![],
            attachments: vec![],
            user: None,
            tags: Vec::new(),
            private: false,
        });
        let review_path = review_dir.join(format!("{}.json", id.as_str()));
        crate::review::save_atomic(&review_path, &review, None).unwrap();

        let indexer_rx = bus.subscribe();
        let bus_i = bus.clone();
        let storage_i = storage.clone();
        let kb_i = kb.clone();
        let slug_i = slug.clone();
        let quarantine_i = quarantine.clone();
        let review_i = Some(review_dir.clone());
        let _indexer = tokio::spawn(async move {
            run(
                kb_i,
                slug_i,
                storage_i,
                bus_i,
                quarantine_i,
                indexer_rx,
                None,
                review_i,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                0,
                Vec::new(),
            )
            .await
        });

        let mut rx = bus.subscribe();
        let sidecar = crate::anchors::sidecar_path(&review_dir);
        let key = (id.as_str().to_string(), "c_stale".to_string());

        // First index → the comment goes stale → sidecar holds the key.
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        wait_for_indexed(&mut rx, id.as_str()).await;
        assert!(
            crate::anchors::load(&sidecar).contains_key(&key),
            "sidecar should hold the stale key after first index"
        );

        // Simulate the DELETE handler: drop the comment from the review
        // file. Change the HTML too so the content-hash dedup gate doesn't
        // skip the reindex (the self-heal only runs when index_one runs).
        crate::review::save_atomic(
            &review_path,
            &ReviewFile::empty_skeleton(&kb, id.as_str(), "prune"),
            None,
        )
        .unwrap();
        std::fs::write(
            &html_path,
            "<html><body><section id=\"here\"><h2>Two</h2><p>second body</p></section></body></html>",
        )
        .unwrap();

        bus.emit(
            "watch.modify",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        wait_for_indexed(&mut rx, id.as_str()).await;
        assert!(
            !crate::anchors::load(&sidecar).contains_key(&key),
            "self-heal must prune the deleted comment's stale key on reindex"
        );
    }

    #[tokio::test]
    async fn the_indexer_does_not_bring_back_a_stale_mark_that_moved() {
        use crate::anchors::{rekey, sidecar_path, stale_keys, write_review};
        let rig = setup().await;
        let (bus, storage, kb, slug, tmp) = &rig;
        let review_dir = tmp.path().join(".review");
        let ids = ["one.html", "two.html"].map(id_of);
        for id in &ids {
            write_review(&review_dir, id, &[("c_1", "open")]);
        }
        let _indexer = tokio::spawn(run(
            kb.clone(),
            slug.clone(),
            storage.clone(),
            bus.clone(),
            tmp.path().join("quarantine"),
            bus.subscribe(),
            None,
            Some(review_dir.clone()),
            crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
            crate::vcs::VersionsMode::Off,
            0,
            Vec::new(),
        ));
        let mut rx = bus.subscribe();
        for (name, id) in ["one.html", "two.html"].iter().zip(&ids) {
            let page = tmp.path().join(name);
            std::fs::write(&page, format!("<html><p>{name}</p></html>")).unwrap();
            let path = page.to_string_lossy();
            bus.emit("watch.create", json!({"kb": kb.as_str(), "path": path}));
            wait_for_indexed(&mut rx, id).await;
            if name == &"one.html" {
                rekey(&sidecar_path(&review_dir), id, "moved").unwrap();
            }
        }
        let mut want = [("moved", "c_1"), (ids[1].as_str(), "c_1")]
            .map(|(a, c)| (a.to_string(), c.to_string()));
        want.sort();
        assert_eq!(stale_keys(&review_dir), want);
    }

    #[tokio::test]
    async fn legacy_content_hash_review_file_migrates_to_path_based_id() {
        // v0.7.1 H2 — a pre-v0.7 review file named `<content-hash>.json`
        // is renamed to `<path-id>.json` on the next index, and its
        // comments still load. Proof: an open comment with a dead anchor
        // fires `comment.anchor_stale` — which only happens if the
        // migrated file was actually read.
        use crate::review::{Anchor, Author, Comment, CommentStatus, ReviewFile};
        use chrono::Utc;
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let review_dir = tmp.path().join(".review");
        std::fs::create_dir_all(&review_dir).unwrap();

        let html_path = tmp.path().join("legacy.html");
        let html = "<html><body><section id=\"new\"><h2>Now</h2>\
             <p>fresh text</p></section></body></html>";
        std::fs::write(&html_path, html).unwrap();
        let path_id = crate::ids::ArtifactId::from_path("legacy.html");
        let content_hash = crate::ids::ArtifactId::from_html_bytes(html.as_bytes());
        assert_ne!(path_id.as_str(), content_hash.as_str());

        // Drop the review file under the OLD content-hash name.
        let mut review = ReviewFile::empty_skeleton(&kb, content_hash.as_str(), "legacy");
        review.comments.push(Comment {
            id: "c_legacy".into(),
            status: CommentStatus::Open,
            file: content_hash.as_str().to_string(),
            file_label: "main".into(),
            anchor: Anchor::Section {
                id: "gone".into(),
                tag: Some("section".into()),
                snippet: None,
            },
            author: Author::You,
            body: "anchored to a section the current HTML lacks".into(),
            created_at: Utc::now(),
            edited_at: None,
            replies: vec![],
            choices: vec![],
            attachments: vec![],
            user: None,
            tags: Vec::new(),
            private: false,
        });
        let legacy_path = review_dir.join(format!("{}.json", content_hash.as_str()));
        crate::review::save_atomic(&legacy_path, &review, None).unwrap();

        let indexer_rx = bus.subscribe();
        let _indexer = tokio::spawn(run(
            kb.clone(),
            slug.clone(),
            storage.clone(),
            bus.clone(),
            quarantine.clone(),
            indexer_rx,
            None,
            Some(review_dir.clone()),
            crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
            crate::vcs::VersionsMode::Off,
            0,
            Vec::new(),
        ));

        let mut rx = bus.subscribe();
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );

        let stale = timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "comment.anchor_stale" => return env,
                    _ => continue,
                }
            }
        })
        .await
        .expect("comment.anchor_stale never fired — migration likely didn't run");
        assert_eq!(stale.payload["comment_id"].as_str(), Some("c_legacy"));
        assert_eq!(
            stale.payload["artifact_id"].as_str(),
            Some(path_id.as_str())
        );

        // Filesystem: renamed to the path-based id, legacy name gone.
        assert!(
            review_dir
                .join(format!("{}.json", path_id.as_str()))
                .exists(),
            "review file should now be keyed on the path-based id"
        );
        assert!(
            !legacy_path.exists(),
            "legacy content-hash file should be gone after migration"
        );
    }

    #[tokio::test]
    async fn comment_anchor_stale_skipped_when_resolved() {
        // A `Resolved` comment must NOT trigger anchor_stale even when
        // its anchor wouldn't bind to the current HTML.
        use crate::review::{Anchor, Author, Comment, CommentStatus, ReviewFile};
        use chrono::Utc;
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let review_dir = tmp.path().join(".review");
        std::fs::create_dir_all(&review_dir).unwrap();

        let html_path = tmp.path().join("plain.html");
        let html = "<html><body><p>hello</p></body></html>";
        std::fs::write(&html_path, html).unwrap();
        let id = crate::ids::ArtifactId::from_path("plain.html");

        let mut review = ReviewFile::empty_skeleton(&kb, id.as_str(), "plain");
        review.comments.push(Comment {
            id: "c_resolved".into(),
            status: CommentStatus::Resolved,
            file: id.as_str().to_string(),
            file_label: "main".into(),
            anchor: Anchor::Section {
                id: "no-such-id".into(),
                tag: None,
                snippet: None,
            },
            author: Author::You,
            body: "resolved comments shouldn't fire anchor_stale".into(),
            created_at: Utc::now(),
            edited_at: None,
            replies: vec![],
            choices: vec![],
            attachments: vec![],
            user: None,
            tags: Vec::new(),
            private: false,
        });
        let review_path = review_dir.join(format!("{}.json", id.as_str()));
        crate::review::save_atomic(&review_path, &review, None).unwrap();

        let indexer_rx = bus.subscribe();
        let bus_for_indexer = bus.clone();
        let storage_for_indexer = storage.clone();
        let kb_for_indexer = kb.clone();
        let slug_for_indexer = slug.clone();
        let quarantine_for_indexer = quarantine.clone();
        let review_for_indexer = Some(review_dir.clone());
        let _indexer = tokio::spawn(async move {
            run(
                kb_for_indexer,
                slug_for_indexer,
                storage_for_indexer,
                bus_for_indexer,
                quarantine_for_indexer,
                indexer_rx,
                None,
                review_for_indexer,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                0,
                Vec::new(),
            )
            .await
        });

        let mut rx = bus.subscribe();
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );

        let result = timeout(Duration::from_millis(800), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "comment.anchor_stale" => return Some(env),
                    Ok(env) if env.type_ == "index.complete" => return None,
                    _ => continue,
                }
            }
        })
        .await
        .ok()
        .flatten();
        assert!(
            result.is_none(),
            "resolved comment must not fire anchor_stale"
        );
    }

    #[tokio::test]
    async fn no_anchor_stale_when_review_dir_is_none() {
        // Smoke: when the indexer is spawned without a review_dir, no
        // comment.anchor_stale should ever fire even if comments exist
        // on disk somewhere else.
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let html_path = tmp.path().join("plain.html");
        std::fs::write(&html_path, "<html><body><p>hi</p></body></html>").unwrap();

        let indexer_rx = bus.subscribe();
        let bus_for_indexer = bus.clone();
        let storage_for_indexer = storage.clone();
        let kb_for_indexer = kb.clone();
        let slug_for_indexer = slug.clone();
        let quarantine_for_indexer = quarantine.clone();
        let _indexer = tokio::spawn(async move {
            run(
                kb_for_indexer,
                slug_for_indexer,
                storage_for_indexer,
                bus_for_indexer,
                quarantine_for_indexer,
                indexer_rx,
                None,
                None, // <- review_dir = None
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                0,
                Vec::new(),
            )
            .await
        });

        let mut rx = bus.subscribe();
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );

        // Wait long enough for a hypothetical anchor_stale to land.
        let result = timeout(Duration::from_millis(800), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "comment.anchor_stale" => return Some(env),
                    Ok(env) if env.type_ == "index.complete" => return None,
                    _ => continue,
                }
            }
        })
        .await
        .ok()
        .flatten();
        assert!(result.is_none(), "expected no comment.anchor_stale");
    }

    // --- v0.5 P4 — anchor_resolved transition ----------------------------

    #[tokio::test]
    async fn comment_anchor_resolved_fires_on_stale_to_exact_transition() {
        // Reindex 1 — HTML missing the section → emits anchor_stale.
        // Reindex 2 — HTML has the section restored → emits anchor_resolved.
        // The in-process tracker carries the "was stale" state between
        // the two passes.
        use crate::review::{Anchor, Author, Comment, CommentStatus, ReviewFile};
        use chrono::Utc;
        let (bus, _storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let review_dir = tmp.path().join(".review");
        std::fs::create_dir_all(&review_dir).unwrap();

        let html_path = tmp.path().join("toggle.html");
        // Two HTML states for the same file. The artifact id is the
        // source-relative path, so it's the SAME id across both passes
        // — one review file covers both.
        let html_missing = "<html><body><p>no section here</p></body></html>";
        let html_present =
            "<html><body><section id=\"appendix\"><p>back!</p></section></body></html>";
        let id = crate::ids::ArtifactId::from_path("toggle.html");

        // Drop a review file at <id>.json so the anchor resolution
        // flips Stale → Exact when the HTML regains the section.
        let mut review = ReviewFile::empty_skeleton(&kb, id.as_str(), "toggle");
        review.comments.push(Comment {
            id: "c_toggle".into(),
            status: CommentStatus::Open,
            file: id.as_str().to_string(),
            file_label: "main".into(),
            anchor: Anchor::Section {
                id: "appendix".into(),
                tag: Some("section".into()),
                snippet: None,
            },
            author: Author::You,
            body: "anchor toggles between stale and resolved".into(),
            created_at: Utc::now(),
            edited_at: None,
            replies: vec![],
            choices: vec![],
            attachments: vec![],
            user: None,
            tags: Vec::new(),
            private: false,
        });
        let review_path = review_dir.join(format!("{}.json", id.as_str()));
        crate::review::save_atomic(&review_path, &review, None).unwrap();

        let indexer_rx = bus.subscribe();
        let bus_for_indexer = bus.clone();
        let storage_for_indexer = _storage.clone();
        let kb_for_indexer = kb.clone();
        let slug_for_indexer = slug.clone();
        let quarantine_for_indexer = quarantine.clone();
        let review_for_indexer = Some(review_dir.clone());
        let _indexer = tokio::spawn(async move {
            run(
                kb_for_indexer,
                slug_for_indexer,
                storage_for_indexer,
                bus_for_indexer,
                quarantine_for_indexer,
                indexer_rx,
                None,
                review_for_indexer,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                0,
                Vec::new(),
            )
            .await
        });

        let mut rx = bus.subscribe();

        // PASS 1: missing section. Expect anchor_stale.
        std::fs::write(&html_path, html_missing).unwrap();
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        let stale = timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "comment.anchor_stale" => return env,
                    _ => continue,
                }
            }
        })
        .await
        .expect("anchor_stale never fired on pass 1");
        assert_eq!(stale.payload["comment_id"].as_str(), Some("c_toggle"));

        // PASS 2: section restored. Expect anchor_resolved.
        std::fs::write(&html_path, html_present).unwrap();
        bus.emit(
            "watch.modify",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        let resolved = timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "comment.anchor_resolved" => return env,
                    _ => continue,
                }
            }
        })
        .await
        .expect("anchor_resolved never fired on pass 2");
        assert_eq!(resolved.payload["comment_id"].as_str(), Some("c_toggle"));
        assert_eq!(resolved.payload["kb"].as_str(), Some(kb.as_str()));
    }

    // --- W6 — memory-session anchor-resolution fix (moonshots M2 / memo R2) ---

    /// Minimal 3-entity escape mirroring `kb-capture.sh`'s `sed` pipeline —
    /// enough to build a synthetic capture doc inline for these tests
    /// without reaching for the real fixture corpus (`sessions/view.rs`'s
    /// unit tests already exercise those).
    fn escape_for_pre(s: &str) -> String {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }

    /// Build a minimal but real memory-session capture: one typed user
    /// prompt, one assistant prose reply, both carrying a `uuid` so the
    /// engine mints real `t-<uuid12>` turn ids.
    fn synthetic_capture_html() -> String {
        let jsonl = concat!(
            r#"{"type":"user","uuid":"11112222-3333-4444-5555-666677778888","timestamp":"2026-07-01T00:00:00Z","sessionId":"anchor-fix-test","message":{"role":"user","content":"turn-anchor fix test prompt"},"promptSource":"typed"}"#,
            "\n",
            r#"{"type":"assistant","uuid":"99998888-7777-6666-5555-444433332222","timestamp":"2026-07-01T00:00:05Z","sessionId":"anchor-fix-test","message":{"role":"assistant","model":"claude","content":[{"type":"text","text":"turn-anchor fix test reply"}]}}"#,
        );
        format!(
            "<html><head><meta name=\"kb-category\" content=\"memory-session\">\
             <meta name=\"kb-session\" content=\"anchor-fix-test\"></head>\
             <body><h1>anchor fix test</h1><pre>{}</pre></body></html>",
            escape_for_pre(jsonl)
        )
    }

    /// FAILING-FIRST PROOF (Section scope), exercised through the REAL
    /// indexer pipeline: before the category-gated branch in
    /// `finish_indexed_doc`, EVERY comment anchor — session captures
    /// included — resolved via `review::fuzzy_resolve_anchor_with(html, …)`
    /// against the raw `<pre>{escaped JSONL}</pre>` bytes. A
    /// `Section{id:"t-<uuid12>"}` id is byte-absent from those bytes (the
    /// renderer mints it at serve time from the record's own `uuid`), so
    /// EVERY reindex would flip this comment to Stale and this test's
    /// "no anchor_stale before artifact.indexed" assertion would fail. The
    /// fix (`is_memory_session` → `sessions::view::resolve_capture_anchor`)
    /// makes it resolve Fresh instead.
    #[tokio::test]
    async fn memory_session_section_turn_anchor_resolves_fresh_not_stale() {
        use crate::review::{Anchor, Author, Comment, CommentStatus, ReviewFile};
        use chrono::Utc;

        let (bus, _storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let review_dir = tmp.path().join(".review");
        std::fs::create_dir_all(&review_dir).unwrap();

        let html = synthetic_capture_html();
        // The REAL turn id the engine mints for the user turn — computed via
        // the exact function the fix calls, no hand-rolled uuid math.
        let view = crate::sessions::view::session_view_for_capture_html(&html);
        let turn_id = view
            .turns
            .first()
            .expect("synthetic capture has a user turn")
            .id
            .clone();
        assert!(turn_id.starts_with("t-"));

        let html_path = tmp.path().join("turn-anchor.html");
        std::fs::write(&html_path, &html).unwrap();
        let id = crate::ids::ArtifactId::from_path("turn-anchor.html");

        let mut review = ReviewFile::empty_skeleton(&kb, id.as_str(), "turn-anchor");
        review.comments.push(Comment {
            id: "c_turn".into(),
            status: CommentStatus::Open,
            file: id.as_str().to_string(),
            file_label: "main".into(),
            anchor: Anchor::Section {
                id: turn_id,
                tag: None,
                snippet: None,
            },
            author: Author::You,
            body: "flag this turn for the next session".into(),
            created_at: Utc::now(),
            edited_at: None,
            replies: vec![],
            choices: vec![],
            attachments: vec![],
            user: None,
            tags: Vec::new(),
            private: false,
        });
        let review_path = review_dir.join(format!("{}.json", id.as_str()));
        crate::review::save_atomic(&review_path, &review, None).unwrap();

        let indexer_rx = bus.subscribe();
        let _indexer = tokio::spawn(run(
            kb.clone(),
            slug.clone(),
            _storage.clone(),
            bus.clone(),
            quarantine.clone(),
            indexer_rx,
            None,
            Some(review_dir.clone()),
            crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
            crate::vcs::VersionsMode::Off,
            0,
            Vec::new(),
        ));

        let mut rx = bus.subscribe();
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        let mut saw_stale = false;
        timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "comment.anchor_stale" => {
                        saw_stale = true;
                    }
                    Ok(env)
                        if env.type_ == "artifact.indexed"
                            && env.payload["artifact_id"].as_str() == Some(id.as_str()) =>
                    {
                        return;
                    }
                    Ok(_) => continue,
                    Err(_) => return,
                }
            }
        })
        .await
        .expect("artifact.indexed never fired");
        assert!(
            !saw_stale,
            "Section{{id: t-<uuid12>}} anchor on a memory-session capture must \
             resolve Fresh — comment.anchor_stale fired (the pre-fix bug)"
        );
    }

    /// FAILING-FIRST PROOF (Selection scope), same shape as the Section
    /// test above: a Selection anchor quoting the assistant's RENDERED
    /// prose is byte-absent from the raw escaped `<pre>` (it's wrapped
    /// inside a JSON `content` string, not bare paragraph text — a
    /// capture's raw HTML has no `<p>`/`<li>`/… elements at all for the
    /// generic block-level DOM resolver to scan), so it too would flap
    /// Stale on every reindex before this fix.
    #[tokio::test]
    async fn memory_session_selection_anchor_resolves_fresh_not_stale() {
        use crate::review::{Anchor, Author, Comment, CommentStatus, ReviewFile};
        use chrono::Utc;

        let (bus, _storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let review_dir = tmp.path().join(".review");
        std::fs::create_dir_all(&review_dir).unwrap();

        let html = synthetic_capture_html();
        let html_path = tmp.path().join("selection-anchor.html");
        std::fs::write(&html_path, &html).unwrap();
        let id = crate::ids::ArtifactId::from_path("selection-anchor.html");

        let mut review = ReviewFile::empty_skeleton(&kb, id.as_str(), "selection-anchor");
        review.comments.push(Comment {
            id: "c_sel".into(),
            status: CommentStatus::Open,
            file: id.as_str().to_string(),
            file_label: "main".into(),
            anchor: Anchor::Selection {
                css_path: "body > main:nth-of-type(1) > p:nth-of-type(1)".into(),
                offset: 0,
                snippet: "turn-anchor fix test reply".into(),
            },
            author: Author::You,
            body: "quoting the assistant's reply".into(),
            created_at: Utc::now(),
            edited_at: None,
            replies: vec![],
            choices: vec![],
            attachments: vec![],
            user: None,
            tags: Vec::new(),
            private: false,
        });
        let review_path = review_dir.join(format!("{}.json", id.as_str()));
        crate::review::save_atomic(&review_path, &review, None).unwrap();

        let indexer_rx = bus.subscribe();
        let _indexer = tokio::spawn(run(
            kb.clone(),
            slug.clone(),
            _storage.clone(),
            bus.clone(),
            quarantine.clone(),
            indexer_rx,
            None,
            Some(review_dir.clone()),
            crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
            crate::vcs::VersionsMode::Off,
            0,
            Vec::new(),
        ));

        let mut rx = bus.subscribe();
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        let mut saw_stale = false;
        timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "comment.anchor_stale" => {
                        saw_stale = true;
                    }
                    Ok(env)
                        if env.type_ == "artifact.indexed"
                            && env.payload["artifact_id"].as_str() == Some(id.as_str()) =>
                    {
                        return;
                    }
                    Ok(_) => continue,
                    Err(_) => return,
                }
            }
        })
        .await
        .expect("artifact.indexed never fired");
        assert!(
            !saw_stale,
            "Selection anchor quoting rendered prose on a memory-session \
             capture must resolve Fresh — comment.anchor_stale fired (the \
             pre-fix bug)"
        );
    }

    /// PIN: `is_memory_session` gates the WHOLE new resolution rule — an
    /// ordinary (non-`memory-session`) artifact must keep resolving through
    /// `review::fuzzy_resolve_anchor_with` exactly as before, even when its
    /// section id happens to look like a turn id. If the category gate were
    /// ever inverted or dropped, this doc would start resolving through
    /// `sessions::view::resolve_capture_anchor` instead — which parses no
    /// `<pre>` JSONL from this doc at all, finds zero turns, and would call
    /// the SAME id Stale — so this test also acts as a regression trap for
    /// the gate itself, not just documentation of intent.
    #[tokio::test]
    async fn non_session_doc_section_anchor_still_uses_generic_resolver() {
        use crate::review::{Anchor, Author, Comment, CommentStatus, ReviewFile};
        use chrono::Utc;

        let (bus, _storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let review_dir = tmp.path().join(".review");
        std::fs::create_dir_all(&review_dir).unwrap();

        // No kb-category meta — an ordinary doc. The section id LOOKS like a
        // turn id but is a real DOM element id here, findable only by the
        // generic resolver.
        let html_path = tmp.path().join("ordinary.html");
        std::fs::write(
            &html_path,
            "<html><body><section id=\"t-aaaaaaaaaaaa\"><p>ordinary doc, not a capture</p></section></body></html>",
        )
        .unwrap();
        let id = crate::ids::ArtifactId::from_path("ordinary.html");

        let mut review = ReviewFile::empty_skeleton(&kb, id.as_str(), "ordinary");
        review.comments.push(Comment {
            id: "c_ord".into(),
            status: CommentStatus::Open,
            file: id.as_str().to_string(),
            file_label: "main".into(),
            anchor: Anchor::Section {
                id: "t-aaaaaaaaaaaa".into(),
                tag: Some("section".into()),
                snippet: None,
            },
            author: Author::You,
            body: "ordinary anchor".into(),
            created_at: Utc::now(),
            edited_at: None,
            replies: vec![],
            choices: vec![],
            attachments: vec![],
            user: None,
            tags: Vec::new(),
            private: false,
        });
        let review_path = review_dir.join(format!("{}.json", id.as_str()));
        crate::review::save_atomic(&review_path, &review, None).unwrap();

        let indexer_rx = bus.subscribe();
        let _indexer = tokio::spawn(run(
            kb.clone(),
            slug.clone(),
            _storage.clone(),
            bus.clone(),
            quarantine.clone(),
            indexer_rx,
            None,
            Some(review_dir.clone()),
            crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
            crate::vcs::VersionsMode::Off,
            0,
            Vec::new(),
        ));

        let mut rx = bus.subscribe();
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        let mut saw_stale = false;
        timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "comment.anchor_stale" => {
                        saw_stale = true;
                    }
                    Ok(env)
                        if env.type_ == "artifact.indexed"
                            && env.payload["artifact_id"].as_str() == Some(id.as_str()) =>
                    {
                        return;
                    }
                    Ok(_) => continue,
                    Err(_) => return,
                }
            }
        })
        .await
        .expect("artifact.indexed never fired");
        assert!(
            !saw_stale,
            "an ordinary doc's Section anchor must still resolve via the \
             generic DOM resolver (id genuinely present in the DOM)"
        );
    }

    #[tokio::test]
    async fn comment_anchor_resolved_does_not_fire_when_never_stale() {
        // Comment whose anchor binds on the first reindex never went
        // stale; the resolved event must NOT fire (we'd be telling
        // the SPA to clear a badge it never painted).
        use crate::review::{Anchor, Author, Comment, CommentStatus, ReviewFile};
        use chrono::Utc;
        let (bus, _storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let review_dir = tmp.path().join(".review");
        std::fs::create_dir_all(&review_dir).unwrap();

        let html_path = tmp.path().join("steady.html");
        let html = "<html><body><section id=\"hero\"><p>steady</p></section></body></html>";
        std::fs::write(&html_path, html).unwrap();
        let id = crate::ids::ArtifactId::from_path("steady.html");

        let mut review = ReviewFile::empty_skeleton(&kb, id.as_str(), "steady");
        review.comments.push(Comment {
            id: "c_steady".into(),
            status: CommentStatus::Open,
            file: id.as_str().to_string(),
            file_label: "main".into(),
            anchor: Anchor::Section {
                id: "hero".into(),
                tag: Some("section".into()),
                snippet: None,
            },
            author: Author::You,
            body: "anchor was never stale".into(),
            created_at: Utc::now(),
            edited_at: None,
            replies: vec![],
            choices: vec![],
            attachments: vec![],
            user: None,
            tags: Vec::new(),
            private: false,
        });
        let review_path = review_dir.join(format!("{}.json", id.as_str()));
        crate::review::save_atomic(&review_path, &review, None).unwrap();

        let indexer_rx = bus.subscribe();
        let bus_for_indexer = bus.clone();
        let storage_for_indexer = _storage.clone();
        let kb_for_indexer = kb.clone();
        let slug_for_indexer = slug.clone();
        let quarantine_for_indexer = quarantine.clone();
        let review_for_indexer = Some(review_dir.clone());
        let _indexer = tokio::spawn(async move {
            run(
                kb_for_indexer,
                slug_for_indexer,
                storage_for_indexer,
                bus_for_indexer,
                quarantine_for_indexer,
                indexer_rx,
                None,
                review_for_indexer,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                0,
                Vec::new(),
            )
            .await
        });

        let mut rx = bus.subscribe();
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );

        let result = timeout(Duration::from_millis(800), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "comment.anchor_resolved" => return Some(env),
                    Ok(env) if env.type_ == "index.complete" => return None,
                    _ => continue,
                }
            }
        })
        .await
        .ok()
        .flatten();
        assert!(
            result.is_none(),
            "anchor_resolved must NOT fire when no prior stale was seen"
        );
    }

    #[tokio::test]
    async fn anchor_stale_set_survives_indexer_restart() {
        // v0.7 P1: a comment that went stale under one indexer process
        // must still be able to emit `comment.anchor_resolved` after a
        // restart. Indexer #1 records the stale anchor + persists the
        // sidecar; indexer #2 (fresh in-process state, same review_dir)
        // rehydrates from the sidecar and fires anchor_resolved on the
        // resolve pass. Without the sidecar this would be silent.
        use crate::review::{Anchor, Author, Comment, CommentStatus, ReviewFile};
        use chrono::Utc;
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let review_dir = tmp.path().join(".review");
        std::fs::create_dir_all(&review_dir).unwrap();

        let html_path = tmp.path().join("restart.html");
        let html_missing = "<html><body><p>no section</p></body></html>";
        let html_present =
            "<html><body><section id=\"appendix\"><p>back!</p></section></body></html>";
        // Artifact id is the source-relative path, so it's the SAME
        // across both HTML states — one review file covers both passes.
        let id = crate::ids::ArtifactId::from_path("restart.html");

        // Generous hang-guards, not perf assertions. This test spawns TWO
        // indexer tasks in sequence (the restart), so under heavy CI
        // contention its sub-second event + sidecar operations can take
        // several seconds — the old 5 s budget flaked there (a tokio Elapsed
        // timeout under load, green in isolation). 30 s never trips for a
        // working pipeline but still bounds a genuine hang.
        const WAIT: Duration = Duration::from_secs(30);

        let mut review = ReviewFile::empty_skeleton(&kb, id.as_str(), "restart");
        review.comments.push(Comment {
            id: "c_restart".into(),
            status: CommentStatus::Open,
            file: id.as_str().to_string(),
            file_label: "main".into(),
            anchor: Anchor::Section {
                id: "appendix".into(),
                tag: Some("section".into()),
                snippet: None,
            },
            author: Author::You,
            body: "stale set must survive a restart".into(),
            created_at: Utc::now(),
            edited_at: None,
            replies: vec![],
            choices: vec![],
            attachments: vec![],
            user: None,
            tags: Vec::new(),
            private: false,
        });
        crate::review::save_atomic(
            &review_dir.join(format!("{}.json", id.as_str())),
            &review,
            None,
        )
        .unwrap();

        // --- Indexer #1: induce the stale anchor, then abort it. ---
        let indexer1 = tokio::spawn(run(
            kb.clone(),
            slug.clone(),
            storage.clone(),
            bus.clone(),
            quarantine.clone(),
            bus.subscribe(),
            None,
            Some(review_dir.clone()),
            crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
            crate::vcs::VersionsMode::Off,
            0,
            Vec::new(),
        ));
        let mut rx = bus.subscribe();
        std::fs::write(&html_path, html_missing).unwrap();
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        timeout(WAIT, async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "comment.anchor_stale" => return env,
                    _ => continue,
                }
            }
        })
        .await
        .expect("anchor_stale never fired under indexer #1");

        // The sidecar write happens synchronously right after the emit,
        // but the broadcast recv above can observe the event a hair
        // earlier — poll the sidecar until the id lands.
        let sidecar = crate::anchors::sidecar_path(&review_dir);
        let deadline = Instant::now() + WAIT;
        // v0.7.1 P2 — the sidecar is now keyed on `(artifact_id,
        // comment_id)`; check for the comment id on any artifact.
        while !crate::anchors::load(&sidecar)
            .keys()
            .any(|(_, cid)| cid == "c_restart")
        {
            assert!(
                Instant::now() < deadline,
                "stale comment id never persisted to the sidecar"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        indexer1.abort();

        // --- Indexer #2: fresh in-process state, same review_dir. ---
        let indexer2 = tokio::spawn(run(
            kb.clone(),
            slug.clone(),
            storage.clone(),
            bus.clone(),
            quarantine.clone(),
            bus.subscribe(),
            None,
            Some(review_dir.clone()),
            crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
            crate::vcs::VersionsMode::Off,
            0,
            Vec::new(),
        ));
        let mut rx2 = bus.subscribe();
        std::fs::write(&html_path, html_present).unwrap();
        bus.emit(
            "watch.modify",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        let resolved = timeout(WAIT, async {
            loop {
                match rx2.recv().await {
                    Ok(env) if env.type_ == "comment.anchor_resolved" => return env,
                    _ => continue,
                }
            }
        })
        .await
        .expect("anchor_resolved never fired after restart — sidecar not rehydrated");
        assert_eq!(resolved.payload["comment_id"].as_str(), Some("c_restart"));
        indexer2.abort();

        // After resolution the sidecar must no longer list the comment.
        let deadline = Instant::now() + WAIT;
        while crate::anchors::load(&sidecar)
            .keys()
            .any(|(_, cid)| cid == "c_restart")
        {
            assert!(
                Instant::now() < deadline,
                "resolved comment id never cleared from the sidecar"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// A relative `<a href="../sibling.html">` from one indexed file to
    /// another should land as an outbound edge in sqlite, keyed by the
    /// content-hash id of the target — even though the link itself
    /// carries no artifact id.
    #[tokio::test]
    async fn cross_artifact_relative_link_records_edge() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");

        let indexer_rx = bus.subscribe();
        let _indexer = tokio::spawn({
            let bus = bus.clone();
            let storage = storage.clone();
            let kb = kb.clone();
            let slug = slug.clone();
            let quarantine = quarantine.clone();
            async move {
                run(
                    kb,
                    slug,
                    storage,
                    bus,
                    quarantine,
                    indexer_rx,
                    None,
                    None,
                    crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                    crate::vcs::VersionsMode::Off,
                    0,
                    Vec::new(),
                )
                .await
            }
        });

        // Target file lives at <root>/incidents/checks/check.html;
        // source file lives at <root>/changelog/daily/log.html and
        // links to it via `../../incidents/checks/check.html`.
        let target_dir = tmp.path().join("incidents").join("checks");
        std::fs::create_dir_all(&target_dir).unwrap();
        let target_path = target_dir.join("check.html");
        std::fs::write(
            &target_path,
            "<html><title>Check</title><body>target body</body></html>",
        )
        .unwrap();

        let source_dir = tmp.path().join("changelog").join("daily");
        std::fs::create_dir_all(&source_dir).unwrap();
        let source_path = source_dir.join("log.html");
        std::fs::write(
            &source_path,
            r#"<html><title>Log</title><body><a href="../../incidents/checks/check.html">go</a></body></html>"#,
        )
        .unwrap();

        let mut rx = bus.subscribe();

        // Index target first so the cross-link can find it.
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": target_path.to_string_lossy()}),
        );
        timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "artifact.indexed" => return env,
                    _ => continue,
                }
            }
        })
        .await
        .expect("target indexed timeout");

        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": source_path.to_string_lossy()}),
        );
        let env = timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env)
                        if env.type_ == "artifact.indexed"
                            && env.payload["path"].as_str()
                                == Some(source_path.to_string_lossy().as_ref()) =>
                    {
                        return env
                    }
                    _ => continue,
                }
            }
        })
        .await
        .expect("source indexed timeout");

        let source_id = env.payload["artifact_id"]
            .as_str()
            .expect("artifact_id in payload")
            .to_string();

        // Pull the target's id by exact-path lookup (the indexer's own
        // canonical absolute path matches what we wrote into lance).
        let target_canon = target_path.canonicalize().unwrap();
        let target_summary = storage
            .get_by_source_path(target_canon.to_string_lossy().to_string())
            .await
            .unwrap()
            .expect("target row exists");

        // The edge must exist outbound from source → target.
        let edges = storage.edges_from(source_id.clone(), 1).await.unwrap();
        assert!(
            edges.iter().any(|e| e.to_id == target_summary.id),
            "expected outbound edge from {source_id} to {target}, got {edges:?}",
            target = target_summary.id
        );
    }

    /// L3 — re-seed immunity: once a memory artifact has been seeded
    /// into V0010 from its HTML metas, a subsequent Modified event
    /// (even one that adds/changes metas) must NOT re-import them.
    /// The V0011 tombstone is the source of truth; UI-driven mutations
    /// are durable across file rewrites.
    #[tokio::test]
    async fn memory_link_seed_is_one_shot_and_re_index_is_a_noop() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");

        let indexer_rx = bus.subscribe();
        let _indexer = tokio::spawn({
            let bus = bus.clone();
            let storage = storage.clone();
            let kb = kb.clone();
            let slug = slug.clone();
            let quarantine = quarantine.clone();
            async move {
                run(
                    kb,
                    slug,
                    storage,
                    bus,
                    quarantine,
                    indexer_rx,
                    None,
                    None,
                    crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                    crate::vcs::VersionsMode::Off,
                    0,
                    Vec::new(),
                )
                .await
            }
        });

        // Memory artifact with two explicit links + non-global. After
        // the first index, V0010 must contain exactly {kb-a, kb-b};
        // the V0011 tombstone must be set.
        let html_path = tmp.path().join("mem.html");
        let html = r#"<html><head>
            <meta name="kb-category" content="memory-user">
            <meta name="kb-linked-kbs" content="kb-a, kb-b">
            <title>Seed me</title>
        </head><body><p>x</p></body></html>"#;
        std::fs::write(&html_path, html).unwrap();
        let mut rx = bus.subscribe();
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "artifact.indexed" => return env,
                    _ => continue,
                }
            }
        })
        .await
        .expect("first index never landed");

        let id = ArtifactId::from_path("mem.html").as_str().to_string();
        assert!(storage.memory_links_seeded_has(id.clone()).await.unwrap());
        let mut links = storage.memory_links_for(id.clone()).await.unwrap();
        links.sort();
        assert_eq!(links, vec!["kb-a", "kb-b"]);

        // Simulate the user clearing every link via the UI (the
        // mutation routes do this directly through the actor).
        storage
            .memory_links_replace(id.clone(), Vec::new(), false, unix_now())
            .await
            .unwrap();
        assert!(storage
            .memory_links_for(id.clone())
            .await
            .unwrap()
            .is_empty());

        // Rewrite the file with DIFFERENT metas (would-be re-seed if
        // the tombstone didn't win). Re-index path must NOT touch
        // V0010.
        let html2 = r#"<html><head>
            <meta name="kb-category" content="memory-user">
            <meta name="kb-global" content="true">
            <meta name="kb-linked-kbs" content="kb-x,kb-y,kb-z">
            <title>Seed me v2</title>
        </head><body><p>different bytes</p></body></html>"#;
        std::fs::write(&html_path, html2).unwrap();
        bus.emit(
            "watch.modify",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env)
                        if env.type_ == "artifact.indexed"
                            && env.payload["change_kind"].as_str() == Some("modified") =>
                    {
                        return env
                    }
                    _ => continue,
                }
            }
        })
        .await
        .expect("modify-event index never landed");

        // V0010 must still be empty — the metas did NOT re-seed.
        assert!(
            storage
                .memory_links_for(id.clone())
                .await
                .unwrap()
                .is_empty(),
            "re-index re-seeded; tombstone failed to hold"
        );
    }

    /// L3 (revised) — `memory-session` artifacts (verbatim conversation
    /// transcripts dropped by `plugins/kb-memory/hooks/kb-capture.sh`) are deliberately
    /// excluded from the seed gate. They're per-session captures, not
    /// user-level memories; surfacing them via the for_kb-filtered
    /// /memory views and PreviewInspector Related-memories rails would
    /// be noise.
    #[tokio::test]
    async fn memory_session_artifacts_are_excluded_from_link_seeding() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");

        let indexer_rx = bus.subscribe();
        let _indexer = tokio::spawn({
            let bus = bus.clone();
            let storage = storage.clone();
            let kb = kb.clone();
            let slug = slug.clone();
            let quarantine = quarantine.clone();
            async move {
                run(
                    kb,
                    slug,
                    storage,
                    bus,
                    quarantine,
                    indexer_rx,
                    None,
                    None,
                    crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                    crate::vcs::VersionsMode::Off,
                    0,
                    Vec::new(),
                )
                .await
            }
        });

        // A session-transcript artifact stamped with kb-global=true +
        // explicit linked_kbs — the seed gate must skip it anyway
        // because category == "memory-session".
        let html_path = tmp.path().join("sess.html");
        let html = r#"<html><head>
            <meta name="kb-category" content="memory-session">
            <meta name="kb-global" content="true">
            <meta name="kb-linked-kbs" content="kb-a,kb-b">
            <meta name="kb-session" content="sess-xyz">
            <title>session transcript</title>
        </head><body><pre>{}</pre></body></html>"#;
        std::fs::write(&html_path, html).unwrap();
        let mut rx = bus.subscribe();
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "artifact.indexed" => return env,
                    _ => continue,
                }
            }
        })
        .await
        .expect("index of session transcript never landed");

        let id = ArtifactId::from_path("sess.html").as_str().to_string();
        // Neither the link rows nor the seeded tombstone should exist —
        // the gate skipped this artifact entirely.
        assert!(
            storage
                .memory_links_for(id.clone())
                .await
                .unwrap()
                .is_empty(),
            "memory-session must NOT seed link rows"
        );
        assert!(
            !storage.memory_links_seeded_has(id).await.unwrap(),
            "memory-session must NOT mark the seeded tombstone"
        );
    }

    /// W0.6 amendment (2026-07-22) — the Arrow-overflow fix, exercised
    /// through the REAL `prepare_doc` pipeline (not just the pure
    /// `sessions::truncate_code_field` unit tests): a synthetic session
    /// whose `<pre>` transcript is far larger than
    /// `sessions::SESSION_CODE_FIELD_CAP_BYTES` must come out with
    /// `doc.code` capped, not flowing through uncapped as it did in the
    /// W0.6 commit that first shipped `fields.code` retention. Also proves
    /// round-trip safety (invariant #27): `code` is an index-time-only
    /// derived field — `prepare_doc` never writes back to the source file,
    /// so the on-disk artifact bytes are byte-identical before and after,
    /// regardless of how aggressively `code` gets truncated for the index.
    #[tokio::test]
    async fn memory_session_code_field_is_capped_and_source_file_is_untouched() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let metrics = crate::metrics::PipelineMetrics::disabled();
        let extensions = crate::extmap::ExtensionMap::default();
        let indexed_hashes: DedupCache = Arc::new(Mutex::new(HashMap::new()));

        // A pathologically large main transcript — far over
        // SESSION_CODE_FIELD_CAP_BYTES (32 KiB) — modelling the
        // uncapped-main-transcript bug this fix closes. The first JSONL
        // record is a real typed user message so `session_digest` is
        // non-empty (the memory-session branch only runs the `code` cap
        // once it has a digest to substitute `body` with — see
        // `indexer::prepare_doc`); the second is padding to blow well past
        // the cap.
        let first_prompt = r#"{"type":"user","message":{"role":"user","content":"fix the huge bug"},"promptSource":"typed"}"#;
        let huge_line = "x".repeat(200_000);
        let html = format!(
            r#"<html><head><meta name="kb-category" content="memory-session"><meta name="kb-terminal" content="ab12cd34ef"></head>
            <body><pre>{first_prompt}
{{"line":"{huge_line}"}}</pre></body></html>"#
        );
        let path = tmp.path().join("huge-session.html");
        std::fs::write(&path, &html).unwrap();
        let original_bytes = std::fs::read(&path).unwrap();

        let run_id = storage.begin_run(slug.clone(), unix_now()).await.unwrap();
        let prepared = prepare_doc(
            &kb,
            &slug,
            tmp.path(),
            &storage,
            &bus,
            &quarantine,
            &path,
            ChangeKind::Created,
            false,
            false,
            None,
            &run_id,
            indexed_hashes,
            &metrics,
            false,
            &extensions,
            &crate::exclusions::IngestGate::default(),
            None,
        )
        .await
        .expect("prepare_doc must succeed")
        .expect("a fresh file must not hit the dedup gate");

        assert!(
            prepared.doc.code.len() <= crate::sessions::SESSION_CODE_FIELD_CAP_BYTES,
            "code field must be capped: got {} bytes",
            prepared.doc.code.len()
        );
        assert!(
            prepared.doc.code.contains("[kb-code: truncated"),
            "an over-cap transcript must leave the truncation marker in `code`"
        );
        assert!(
            prepared.doc.code.starts_with("kbtermab12cd34ef\n"),
            "the terminal's word must survive the cap"
        );
        assert!(
            !prepared.doc.body.contains("ab12cd34ef"),
            "and must stay out of the digest"
        );

        // Round-trip safety: prepare_doc must never write back to the
        // source file — the on-disk artifact is byte-identical before and
        // after, however aggressively `code` got capped for the index.
        let after_bytes = std::fs::read(&path).unwrap();
        assert_eq!(
            original_bytes, after_bytes,
            "capping the index-time `code` field must not touch the on-disk artifact"
        );
    }

    /// WAYS-LEFT - a message the conversation left behind is in no lane of the
    /// index, neither the digest nor `code`; the capture carries the one word
    /// that says it has some. The file keeps everything.
    #[tokio::test]
    async fn left_behind_messages_are_in_no_lane_and_the_capture_says_it_has_some() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let metrics = crate::metrics::PipelineMetrics::disabled();
        let line = |n: u32, role: &str, text: &str, left: bool| {
            let mut v = serde_json::json!({
                "sessionId": "s1", "type": role, "uuid": format!("{n:08x}-0000-4000-8000-000000000000"),
                "message": {"role": role, "content": [{"type": "text", "text": text}]},
            });
            if left {
                v["leftBehind"] = serde_json::json!({"after": null});
            }
            v.to_string()
        };
        let transcript = |marks: bool| {
            [
                r#"{"sessionId":"s1","type":"adapter-meta","harness":"omp"}"#.to_string(),
                line(1, "user", "forsaken opening", marks),
                line(2, "assistant", "forsaken answer & more", marks),
                line(3, "user", "cherished opening", false),
                line(4, "assistant", "cherished answer & more", false),
            ]
            .join("\n")
            .replace('&', "&amp;")
        };
        let index = |name: &str, transcript: String| {
            let html = format!(
                r#"<html><head><meta name="kb-category" content="memory-session"></head><body><pre>{transcript}</pre></body></html>"#
            );
            let path = tmp.path().join(name);
            std::fs::write(&path, html).unwrap();
            path
        };
        let marked = index("left.html", transcript(true));
        let plain = index("plain.html", transcript(false));
        let run_id = storage.begin_run(slug.clone(), unix_now()).await.unwrap();
        let mut docs = Vec::new();
        for path in [&marked, &plain] {
            let prepared = prepare_doc(
                &kb,
                &slug,
                tmp.path(),
                &storage,
                &bus,
                &quarantine,
                path,
                ChangeKind::Created,
                false,
                false,
                None,
                &run_id,
                Arc::new(Mutex::new(HashMap::new())),
                &metrics,
                false,
                &crate::extmap::ExtensionMap::default(),
                &crate::exclusions::IngestGate::default(),
                None,
            )
            .await
            .expect("prepare_doc must succeed")
            .expect("a fresh file must not hit the dedup gate");
            docs.push(prepared.doc);
        }
        let word = crate::sessions::LEFT_INDEX_WORD;
        let (left, all) = (&docs[0], &docs[1]);
        for lane in [&left.body, &left.code] {
            assert!(!lane.contains("forsaken"), "{lane}");
            assert!(lane.contains("cherished"), "{lane}");
        }
        assert!(left.code.starts_with(word), "{}", left.code);
        assert!(!left.body.contains(word), "{}", left.body);
        // The same capture without the marks: everything is there, no word.
        assert!(all.code.contains("forsaken") && all.body.contains("forsaken opening"));
        assert!(!all.code.contains(word));
        assert!(std::fs::read_to_string(&marked)
            .unwrap()
            .contains("forsaken"));
    }

    /// CT-A1 (U3 parse-back) — a highlight-born memory's provenance metas
    /// (`kb-author`/`kb-source-kb`/`kb-source-artifact`/`kb-source-anchor`)
    /// survive the FULL indexer path (`prepare_doc`, the same fn every
    /// `watch.create`/`watch.modify` event drives) and land on the `Doc`
    /// the storage actor upserts — then read back through the widened
    /// lance projection, mirroring `memory_metas_read_back_through_search_
    /// projection` in `storage/lance.rs`.
    #[tokio::test]
    async fn u3_provenance_survives_the_full_indexer_path() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let metrics = crate::metrics::PipelineMetrics::disabled();
        let extensions = crate::extmap::ExtensionMap::default();
        let indexed_hashes: DedupCache = Arc::new(Mutex::new(HashMap::new()));

        let provenance = crate::memory::MemoryProvenance {
            author: Some(crate::review::Author::You),
            source_kb: Some("kb-docs".into()),
            source_artifact: Some("a1b2c3d4e5f6".into()),
            source_anchor: Some(crate::review::Anchor::Section {
                id: "intro".into(),
                tag: None,
                snippet: None,
            }),
            source: None,
        };
        let html = crate::memory::render_artifact(
            "Highlighted claim",
            &crate::memory::text_to_body_html("the selection, verbatim"),
            "memory-user",
            &[],
            None,
            None,
            None,
            None,
            false,
            &[],
            None,
            None,
            Some(&provenance),
            None,
            None,
        );
        let path = tmp.path().join("highlight.html");
        std::fs::write(&path, &html).unwrap();

        let run_id = storage.begin_run(slug.clone(), unix_now()).await.unwrap();
        let prepared = prepare_doc(
            &kb,
            &slug,
            tmp.path(),
            &storage,
            &bus,
            &quarantine,
            &path,
            ChangeKind::Created,
            false,
            false,
            None,
            &run_id,
            indexed_hashes,
            &metrics,
            false,
            &extensions,
            &crate::exclusions::IngestGate::default(),
            None,
        )
        .await
        .expect("prepare_doc must succeed")
        .expect("a fresh file must not hit the dedup gate");

        assert_eq!(prepared.doc.kb_author.as_deref(), Some("you"));
        assert_eq!(prepared.doc.kb_source_kb.as_deref(), Some("kb-docs"));
        assert_eq!(
            prepared.doc.kb_source_artifact.as_deref(),
            Some("a1b2c3d4e5f6")
        );
        let anchor_json = prepared
            .doc
            .kb_source_anchor
            .clone()
            .expect("anchor must be parsed back");
        assert_eq!(
            anchor_json,
            crate::lists::anchor_to_json(&crate::review::Anchor::Section {
                id: "intro".into(),
                tag: None,
                snippet: None,
            })
        );

        // Upsert (same as the real pipeline) and read back through the
        // storage layer's widened projection — the actual read surface
        // `/memory/recall` and `/memory/census` query.
        storage
            .upsert_docs(vec![prepared.doc.clone()])
            .await
            .unwrap();
        let row = storage
            .get_by_id(prepared.doc.id.clone())
            .await
            .unwrap()
            .expect("row must be indexed");
        assert_eq!(row.id, prepared.doc.id);
    }

    // --- RL3 — reading-list entry anchor lifecycle -------------------------

    fn section_anchor(id: &str) -> crate::review::Anchor {
        crate::review::Anchor::Section {
            id: id.to_string(),
            tag: None,
            snippet: None,
        }
    }

    /// Insert one list + one entry anchored in `rel_path` through the storage
    /// handle, returning the list id and the entry id.
    async fn seed_list_entry(
        storage: &StorageHandle,
        rel_path: &str,
        anchor: crate::review::Anchor,
    ) -> (String, String) {
        let list = storage
            .list_create(
                crate::lists::new_list_id(),
                format!("Anchor test {rel_path}"),
                None,
                false,
                unix_now(),
            )
            .await
            .unwrap();
        let entry = storage
            .list_entry_add(
                crate::lists::NewListEntry {
                    id: crate::lists::new_entry_id(),
                    list_id: list.id.clone(),
                    kb: "smoke".into(),
                    artifact_id: crate::ids::ArtifactId::from_path(rel_path)
                        .as_str()
                        .to_string(),
                    anchor_json: Some(crate::lists::anchor_to_json(&anchor)),
                    note: None,
                    words: None,
                    read_override: None,
                },
                crate::lists::PositionSpec::Last,
                "operator".to_string(),
                unix_now(),
            )
            .await
            .unwrap();
        (list.id, entry.id)
    }

    fn spawn_indexer(
        bus: &Arc<EventBus>,
        storage: &StorageHandle,
        kb: &KbName,
        slug: &SourceSlug,
        quarantine: &std::path::Path,
    ) -> tokio::task::JoinHandle<()> {
        let indexer_rx = bus.subscribe();
        let bus_i = bus.clone();
        let storage_i = storage.clone();
        let kb_i = kb.clone();
        let slug_i = slug.clone();
        let quarantine_i = quarantine.to_path_buf();
        tokio::spawn(async move {
            run(
                kb_i,
                slug_i,
                storage_i,
                bus_i,
                quarantine_i,
                indexer_rx,
                None,
                None,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                0,
                Vec::new(),
            )
            .await
        })
    }

    #[tokio::test]
    async fn list_entry_anchor_stale_fires_when_section_disappears() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");

        let html_path = tmp.path().join("listed.html");
        std::fs::write(
            &html_path,
            "<html><body><h2 id=\"vanishing-id\">Held</h2><p>one two three</p></body></html>",
        )
        .unwrap();
        let (list_id, entry_id) =
            seed_list_entry(&storage, "listed.html", section_anchor("vanishing-id")).await;

        // First index: the anchor binds → no stale event, words refreshed.
        let _indexer = spawn_indexer(&bus, &storage, &kb, &slug, &quarantine);
        let mut rx = bus.subscribe();
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        wait_for_indexed(&mut rx, ArtifactId::from_path("listed.html").as_str()).await;
        let rows = storage
            .list_entries_for_artifact(ArtifactId::from_path("listed.html").as_str().to_string())
            .await
            .unwrap();
        assert!(!rows[0].anchor_stale, "binding anchor must not be stale");
        assert!(
            rows[0].words.is_some_and(|w| w > 0),
            "hook refreshes the section words estimate: {rows:?}"
        );

        // Regen WITHOUT the section id → 0→1 transition fires the event.
        let mut rx = bus.subscribe();
        std::fs::write(
            &html_path,
            "<html><body><h2 id=\"new-id\">Rewritten</h2><p>different</p></body></html>",
        )
        .unwrap();
        bus.emit(
            "watch.modify",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        let stale = timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "list.entry.anchor_stale" => return env,
                    _ => continue,
                }
            }
        })
        .await
        .expect("list.entry.anchor_stale never fired");
        assert_eq!(stale.payload["kb"].as_str(), Some(kb.as_str()));
        assert_eq!(stale.payload["list_id"].as_str(), Some(list_id.as_str()));
        assert_eq!(stale.payload["entry_id"].as_str(), Some(entry_id.as_str()));
        assert_eq!(stale.payload["anchor_kind"].as_str(), Some("section"));
        assert_eq!(
            stale.payload["source_relative"].as_str(),
            Some("listed.html")
        );
        // Persisted on the row (restart-safe by construction).
        let rows = storage
            .list_entries_for_artifact(ArtifactId::from_path("listed.html").as_str().to_string())
            .await
            .unwrap();
        assert!(rows[0].anchor_stale);
    }

    /// A list entry on a part of a paragraph follows the same rule as a
    /// comment there: it holds while the words are in the page, also a little
    /// edited, and not when only the page's own prompt still has them.
    #[tokio::test]
    async fn list_entry_on_selected_words_goes_stale_with_them() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let html_path = tmp.path().join("words.html");
        let words = "never deletes the original text";
        let anchor = crate::review::Anchor::Selection {
            css_path: "body > p:nth-of-type(1)".into(),
            offset: 12,
            snippet: words.into(),
        };
        seed_list_entry(&storage, "words.html", anchor).await;
        let id = ArtifactId::from_path("words.html").as_str().to_string();
        let _indexer = spawn_indexer(&bus, &storage, &kb, &slug, &quarantine);
        let prompt = format!("<template id=\"kb-prompt\"><p>It {words}.</p></template>");
        for (event, paragraph, stale) in [
            (
                "watch.create",
                "The cleaner never deletes the original text.",
                false,
            ),
            (
                "watch.modify",
                "Whatever else it does, the cleaner never deletes the origin text, it only \
                 writes a second file beside it.",
                false,
            ),
            ("watch.modify", "Completely other words here.", true),
        ] {
            let html = format!("<html><body>{prompt}<p>{paragraph}</p></body></html>");
            std::fs::write(&html_path, html).unwrap();
            let mut rx = bus.subscribe();
            bus.emit(
                event,
                json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
            );
            wait_for_indexed(&mut rx, &id).await;
            let rows = storage.list_entries_for_artifact(id.clone()).await.unwrap();
            assert_eq!(rows[0].anchor_stale, stale, "{paragraph}");
        }
    }

    #[tokio::test]
    async fn list_entry_anchor_resolved_fires_on_restore_via_fresh_indexer() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");

        let html_path = tmp.path().join("restore.html");
        // Starts WITHOUT the section → first index marks the entry stale.
        std::fs::write(
            &html_path,
            "<html><body><h2 id=\"other\">Other</h2></body></html>",
        )
        .unwrap();
        let (_list_id, entry_id) =
            seed_list_entry(&storage, "restore.html", section_anchor("wanted")).await;

        let indexer_a = spawn_indexer(&bus, &storage, &kb, &slug, &quarantine);
        let mut rx = bus.subscribe();
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "list.entry.anchor_stale" => return,
                    _ => continue,
                }
            }
        })
        .await
        .expect("stale never fired on first index");

        // Kill indexer A; a FRESH indexer (empty in-process state) must
        // still detect the 1→0 transition — the base state is the ROW.
        indexer_a.abort();
        let _indexer_b = spawn_indexer(&bus, &storage, &kb, &slug, &quarantine);
        let mut rx = bus.subscribe();
        std::fs::write(
            &html_path,
            "<html><body><h2 id=\"wanted\">Wanted</h2><p>four five six seven</p></body></html>",
        )
        .unwrap();
        bus.emit(
            "watch.modify",
            json!({"kb": kb.as_str(), "path": html_path.to_string_lossy()}),
        );
        let resolved = timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "list.entry.anchor_resolved" => return env,
                    _ => continue,
                }
            }
        })
        .await
        .expect("list.entry.anchor_resolved never fired");
        assert_eq!(
            resolved.payload["entry_id"].as_str(),
            Some(entry_id.as_str())
        );
        let rows = storage
            .list_entries_for_artifact(ArtifactId::from_path("restore.html").as_str().to_string())
            .await
            .unwrap();
        assert!(!rows[0].anchor_stale, "row state cleared after resolve");
        assert!(
            rows[0].words.is_some_and(|w| w > 0),
            "resolve refreshes words: {rows:?}"
        );
    }

    // OL FX1 — the startup/periodic reconcile owns duplicate-row repair:
    // rows planted twice for one id (as an older binary left them) are one
    // row per id after a pass, and the actor bumps the index generation.
    #[tokio::test]
    async fn reconcile_heals_duplicate_document_rows() {
        let tmp = tempdir().unwrap();
        let lance = tmp.path().join("lance");
        {
            let raw = crate::storage::lance::Storage::open(&lance, None)
                .await
                .unwrap();
            let mut old = crate::storage::schema::Doc::placeholder("dup", "/nowhere/dup.html");
            old.indexed_at_unix = 100;
            let mut new = crate::storage::schema::Doc::placeholder("dup", "/nowhere/dup.html");
            new.indexed_at_unix = 200;
            let solo = crate::storage::schema::Doc::placeholder("solo", "/nowhere/solo.html");
            raw.plant_raw_rows_for_test(&[old, new, solo]).await;
            assert_eq!(
                raw.count_rows().await.unwrap(),
                3,
                "setup: duplicate planted"
            );
        }
        let storage = StorageActor::spawn(lance, tmp.path().join("index.db"), None)
            .await
            .unwrap();
        let g0 = storage.index_generation();
        let src = tempdir().unwrap();
        let bus = Arc::new(EventBus::default());
        let (tx, _rx) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        let sink = IngestSink::new(tx, bus, KbName::new("smoke").unwrap());
        reconcile(sink, storage.clone(), src.path().to_path_buf(), Vec::new()).await;
        assert_eq!(
            storage.count_rows().await.unwrap(),
            2,
            "reconcile must leave one row per id"
        );
        assert!(
            storage.index_generation() > g0,
            "a repair bumps the generation"
        );
    }

    // --- one read, one parse, one listing per document or batch -------------

    /// What [`setup`] returns.
    type Rig = (
        Arc<EventBus>,
        StorageHandle,
        KbName,
        SourceSlug,
        tempfile::TempDir,
    );

    /// [`setup`] with every storage message counted.
    async fn tapped_setup() -> (Rig, Arc<crate::storage::actor::MessageTap>) {
        let tmp = tempdir().unwrap();
        let sqlite = tmp.path().join("index.db");
        let tap = crate::storage::actor::MessageTap::attach(&sqlite);
        let storage = StorageActor::spawn(tmp.path().join("lance"), sqlite, None)
            .await
            .unwrap();
        let slug = SourceSlug::from_path(tmp.path());
        storage
            .upsert_source(slug.clone(), tmp.path().to_path_buf(), unix_now())
            .await
            .unwrap();
        let bus = Arc::new(EventBus::default());
        let kb = KbName::new("smoke").unwrap();
        ((bus, storage, kb, slug, tmp), tap)
    }

    fn queued(kind: WatchKind, path: impl Into<PathBuf>) -> WatchWork {
        WatchWork {
            kind,
            path: path.into(),
            force: false,
            re_embed: false,
            keep_user_data: false,
            renames: Vec::new(),
            seen_on: None,
        }
    }

    /// Run the indexer over `work` until it is done and return the events it
    /// published. The queue is filled before the indexer starts, so the batches
    /// are the same on every run.
    async fn ingest(
        rig: &Rig,
        work: Vec<WatchWork>,
        embedder: EmbedderHandle,
        chunked: bool,
        review_dir: Option<PathBuf>,
    ) -> Vec<crate::types::Envelope> {
        let (bus, storage, kb, slug, tmp) = rig;
        let mut events = bus.subscribe();
        let (tx, rx) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        for item in work {
            tx.try_send(item).unwrap();
        }
        drop(tx);
        let indexer = tokio::spawn(run_with_ingest(
            kb.clone(),
            slug.clone(),
            storage.clone(),
            bus.clone(),
            tmp.path().join("quarantine"),
            rx,
            embedder,
            review_dir,
            None,
            crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
            crate::vcs::VersionsMode::Off,
            Arc::new(crate::metrics::PipelineMetrics::disabled()),
            chunked,
            crate::extmap::ExtensionMap::default(),
            crate::exclusions::IngestGate::default(),
            empty_dedup_cache(),
        ));
        timeout(Duration::from_secs(60), indexer)
            .await
            .expect("the indexer did not finish its queue")
            .expect("the indexer task died");
        let mut out = Vec::new();
        while let Ok(event) = events.try_recv() {
            out.push(event);
        }
        out
    }

    fn count_events(events: &[crate::types::Envelope], type_: &str) -> usize {
        events.iter().filter(|e| e.type_ == type_).count()
    }

    #[cfg(unix)]
    fn counting_embedder(dir: &Path) -> Arc<Mutex<Embedder>> {
        use std::os::unix::fs::PermissionsExt;
        // Same env-lock discipline as `quarantined_doc_skips_embed_and_still_indexes`.
        let _env_guard = crate::embed_ipc::tests::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let script = dir.join("counting-embedder.sh");
        std::fs::write(&script, COUNTING_EMBEDDER).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("KB_EMBEDDER_BIN", &script);
        let embedder = Embedder::spawn_ipc("bge-small-en-v1.5", dir.to_path_buf(), 19).unwrap();
        std::env::remove_var("KB_EMBEDDER_BIN");
        Arc::new(Mutex::new(embedder))
    }

    #[test]
    fn drain_merges_repeated_events_for_one_path() {
        let (tx, mut rx) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        let forced = |mut item: WatchWork| {
            item.force = true;
            item
        };
        let re_embedded = |mut item: WatchWork| {
            item.re_embed = true;
            item
        };
        for item in [
            queued(WatchKind::Modified, "/c/b.md"),
            forced(queued(WatchKind::Created, "/c/a.md")),
            re_embedded(queued(WatchKind::Modified, "/c/a.md")),
            queued(WatchKind::Deleted, "/c/a.md"),
            queued(WatchKind::Modified, "/c/c.md"),
        ] {
            tx.try_send(item).unwrap();
        }

        let first = queued(WatchKind::Modified, "/c/a.md");
        let (batch, trailing) = drain_ingest_batch(first, &mut rx);
        let seen: Vec<_> = batch
            .iter()
            .map(|w| (w.path.to_str().unwrap(), w.kind, w.force, w.re_embed))
            .collect();
        assert_eq!(
            seen,
            [
                ("/c/a.md", WatchKind::Created, true, true),
                ("/c/b.md", WatchKind::Modified, false, false),
            ],
            "one item per path, first seen first, with every request kept"
        );
        let trailing = trailing.expect("the delete ends the batch");
        assert_eq!(
            (trailing.kind, trailing.path.as_path()),
            (WatchKind::Deleted, Path::new("/c/a.md")),
            "the delete still runs after the writes queued before it"
        );
        assert_eq!(rx.try_recv().unwrap().path, Path::new("/c/c.md"));
    }

    #[test]
    fn drain_counts_paths_not_events_and_still_ends() {
        let (tx, mut rx) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        let first = || queued(WatchKind::Modified, "/c/0.md");
        for _ in 0..INGEST_BATCH_MAX_DOCS * 2 {
            tx.try_send(first()).unwrap();
        }
        for i in 1..=INGEST_BATCH_MAX_DOCS {
            tx.try_send(queued(WatchKind::Modified, format!("/c/{i}.md")))
                .unwrap();
        }
        let (batch, trailing) = drain_ingest_batch(first(), &mut rx);
        assert!(trailing.is_none());
        assert_eq!(batch.len(), INGEST_BATCH_MAX_DOCS, "repeats use no slot");

        // A full queue of repeats: the batch ends after a bounded number of
        // pulls and leaves nothing behind that it did not merge.
        while rx.try_recv().is_ok() {}
        for _ in 0..INGEST_QUEUE_CAPACITY {
            tx.try_send(first()).unwrap();
        }
        let (batch, _) = drain_ingest_batch(first(), &mut rx);
        assert_eq!(batch.len(), 1);
        assert!(rx.try_recv().is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn two_queued_events_for_one_file_are_one_pass_and_one_embed() {
        let rig = setup().await;
        let path = rig.4.path().join("twice.html");
        std::fs::write(&path, "<html><title>Twice</title><body>once</body></html>").unwrap();
        let events = ingest(
            &rig,
            vec![
                queued(WatchKind::Created, &path),
                queued(WatchKind::Modified, &path),
            ],
            Some(counting_embedder(rig.4.path())),
            false,
            None,
        )
        .await;
        for type_ in ["index.start", "index.embedding", "artifact.indexed"] {
            assert_eq!(count_events(&events, type_), 1, "{type_}");
        }
        let indexed = events
            .iter()
            .find(|e| e.type_ == "artifact.indexed")
            .unwrap();
        assert_eq!(indexed.payload["change_kind"], json!(ChangeKind::Created));
    }

    #[test]
    fn the_orphan_sweep_is_due_once_after_boot_and_then_daily() {
        let now = Instant::now();
        assert!(sweep_due(None, now));
        assert!(!sweep_due(Some(now), now));
        assert!(!sweep_due(
            Some(now),
            now + ORPHAN_SWEEP_INTERVAL - Duration::from_secs(1)
        ));
        assert!(sweep_due(Some(now), now + ORPHAN_SWEEP_INTERVAL));
    }

    /// A clean corpus costs one listing per pass; the sweep runs on the first
    /// pass only, and again after a restart (a new sink).
    #[tokio::test]
    async fn a_second_clean_reconcile_lists_once_and_does_not_sweep() {
        let ((bus, storage, kb, _slug, tmp), tap) = tapped_setup().await;
        // A folder without a document could be an unmounted disk: no pass
        // sweeps then. An old file is not looked at a second time.
        let root = tmp.path().join("corpus");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("page.html"), "<title>Page</title>").unwrap();
        std::fs::File::options()
            .write(true)
            .open(root.join("page.html"))
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000))
            .unwrap();
        let (tx, _rx) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        let sink = IngestSink::new(tx.clone(), bus.clone(), kb.clone());
        let restarted = IngestSink::new(tx, bus, kb);
        let mut upkeep = Vec::new();
        for sink in [sink.clone(), sink, restarted] {
            tap.take();
            reconcile(sink, storage.clone(), root.clone(), Vec::new()).await;
            upkeep.push(
                tap.take()
                    .into_iter()
                    .filter(|c| *c == crate::storage::actor::MessageClass::Upkeep)
                    .count(),
            );
        }
        assert_eq!(upkeep, [2, 1, 2], "listing plus sweep, listing, both again");
    }

    /// The bytes that passed the unchanged-file check are the bytes that are
    /// stored. The path is swapped for a link out of the corpus in between: the
    /// row holds what was checked, and nothing reads through the link.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_path_swapped_after_the_check_is_not_read_again() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let root = tmp.path().join("corpus");
        std::fs::create_dir_all(&root).unwrap();
        let outside = tmp.path().join("outside.html");
        std::fs::write(&outside, "<html><title>Outside</title></html>").unwrap();
        let path = root.join("doc.html");
        std::fs::write(&path, "<html><title>Inside</title></html>").unwrap();
        let canonical = crate::paths::canonical_in_root(&path, &root)
            .unwrap()
            .unwrap();
        let checked = read_source(canonical.clone(), &root).await.unwrap();
        let excluded_read = read_source(canonical.clone(), &root).await.unwrap();

        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&outside, &path).unwrap();

        let run_id = storage.begin_run(slug.clone(), unix_now()).await.unwrap();
        let open_gate = crate::exclusions::IngestGate::default();
        let closed_gate = crate::exclusions::IngestGate::default();
        closed_gate.add_excluded("doc.html");
        let mut titles = Vec::new();
        for (preread, gate) in [
            (Some(checked), &open_gate),
            (None, &open_gate),
            (Some(excluded_read), &closed_gate),
        ] {
            let prepared = prepare_doc(
                &kb,
                &slug,
                &root,
                &storage,
                &bus,
                &tmp.path().join("quarantine"),
                &path,
                ChangeKind::Created,
                false,
                false,
                None,
                &run_id,
                empty_dedup_cache(),
                &crate::metrics::PipelineMetrics::disabled(),
                false,
                &crate::extmap::ExtensionMap::default(),
                gate,
                preread,
            )
            .await
            .expect("no failure is recorded");
            titles.push(prepared.map(|p| (p.doc.title, p.doc.path)));
        }
        let title = "Inside".to_string();
        let stored_path = canonical.to_string_lossy().to_string();
        assert_eq!(
            titles,
            [Some((title, stored_path)), None, None],
            "the checked bytes, a refused link, and an exclusion that wins over a finished read"
        );
    }

    /// A panic in a parser is that document's failure, with the hash that
    /// counts towards quarantine; the documents queued behind it are indexed.
    #[tokio::test]
    async fn a_parser_panic_is_recorded_and_the_queue_goes_on() {
        let rig = setup().await;
        let broken = rig.4.path().join("broken.html");
        std::fs::write(&broken, format!("<html><p>{PARSER_PANIC}</p></html>")).unwrap();
        let good = rig.4.path().join("good.html");
        std::fs::write(&good, "<html><title>Good</title></html>").unwrap();
        let events = ingest(
            &rig,
            vec![
                queued(WatchKind::Created, &broken),
                queued(WatchKind::Created, &good),
            ],
            None,
            false,
            None,
        )
        .await;
        assert_eq!(count_events(&events, "artifact.indexed"), 1);
        assert_eq!(count_events(&events, "index.complete"), 2);
        let docs = rig.1.list_docs(10).await.unwrap();
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0].title, "Good");
        let open = rig.1.list_open_errors().await.unwrap();
        assert_eq!(open.len(), 1, "{open:?}");
        assert_eq!((open[0].kind.as_str(), &open[0].path), ("parse", &broken));
        assert!(open[0].content_hash.is_some(), "it counts as a retry");
    }

    /// A pass dismisses the errors of earlier passes, not the edge write that
    /// failed in this one: the open row is what gets the write tried again.
    #[tokio::test]
    async fn a_failed_edge_write_stays_open_after_its_own_pass() {
        let rig = setup().await;
        {
            let conn = rusqlite::Connection::open(rig.4.path().join("index.db")).unwrap();
            conn.busy_timeout(Duration::from_secs(5)).unwrap();
            conn.execute_batch("DROP TABLE edges").unwrap();
        }
        let path = rig.4.path().join("doc.html");
        std::fs::write(&path, "<html><title>Doc</title></html>").unwrap();
        // The second start queues nothing: it takes the document up by itself.
        for work in [vec![queued(WatchKind::Created, &path)], Vec::new()] {
            let events = ingest(&rig, work, None, false, None).await;
            assert_eq!(count_events(&events, "artifact.indexed"), 1);
            let open = rig.1.list_open_errors().await.unwrap();
            assert_eq!(open.len(), 1, "{open:?}");
            assert!(is_edge_write_error(&open[0]), "{open:?}");
        }
    }

    // --- a stop between storing documents and finishing them ----------------

    /// Index `names` in one batch as far as the commit, and stop there.
    async fn stop_at_commit(rig: &Rig, names: &[&str], embedder: EmbedderHandle, chunked: bool) {
        let (bus, storage, kb, slug, tmp) = rig;
        let quarantine = tmp.path().join("quarantine");
        let metrics = crate::metrics::PipelineMetrics::disabled();
        let mut batch = Vec::new();
        for name in names {
            let run_id = storage.begin_run(slug.clone(), unix_now()).await.unwrap();
            let prepared = prepare_doc(
                kb,
                slug,
                tmp.path(),
                storage,
                bus,
                &quarantine,
                &tmp.path().join(name),
                ChangeKind::Created,
                false,
                false,
                embedder.as_ref(),
                &run_id,
                empty_dedup_cache(),
                &metrics,
                chunked,
                &crate::extmap::ExtensionMap::default(),
                &crate::exclusions::IngestGate::default(),
                None,
            )
            .await
            .expect("no failure is recorded")
            .expect("the file is new");
            batch.push(prepared);
        }
        let stored = commit_prepared_batch(
            batch,
            kb,
            slug,
            storage,
            bus,
            &quarantine,
            &metrics,
            chunked,
        )
        .await;
        assert_eq!(stored.len(), names.len());
    }

    /// The names of the documents that still owe follow-up work.
    async fn owed(rig: &Rig) -> Vec<String> {
        let taken = rig.1.follow_ups_take().await.unwrap();
        taken.rows.into_iter().map(|r| r.rel_path).collect()
    }

    /// Run one reconcile pass over the rig's folder and return the work it
    /// queued.
    async fn reconcile_work(rig: &Rig, gate: &crate::exclusions::IngestGate) -> Vec<WatchWork> {
        let (bus, storage, kb, _slug, tmp) = rig;
        let (tx, mut rx) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        let sink = IngestSink::new(tx, bus.clone(), kb.clone()).with_gate(gate.clone());
        reconcile(sink, storage.clone(), tmp.path().to_path_buf(), Vec::new()).await;
        let mut work = Vec::new();
        while let Ok(item) = rx.try_recv() {
            work.push(item);
        }
        work
    }

    fn id_of(name: &str) -> String {
        ArtifactId::from_path(name).as_str().to_string()
    }

    /// Links, code references per page, the session row and its recall rows.
    type Derived = (
        Vec<(String, String)>,
        Vec<Vec<crate::storage::sqlite::CodeRefRow>>,
        Option<crate::storage::sqlite::SessionRow>,
        Vec<crate::storage::sqlite::MemoryRecallRow>,
    );

    /// Everything the hooks derive from the corpus of
    /// `a_stop_after_the_commit_is_finished_by_the_next_start`.
    async fn derived(rig: &Rig) -> Derived {
        let mut links = rig.1.link_pairs().await.unwrap();
        links.sort();
        let mut refs = Vec::new();
        for name in ["a.md", "b.html"] {
            let doc = rig.1.code_refs_of(id_of(name)).await.unwrap();
            refs.push(doc.map(|d| d.refs).unwrap_or_default());
        }
        let sid = "sess-cut".to_string();
        let session = rig.1.sessions_get(sid.clone()).await.unwrap();
        let recalls = rig.1.memory_recalls_for_session(sid).await.unwrap();
        (links, refs, session, recalls)
    }

    #[tokio::test]
    async fn a_stop_after_the_commit_is_finished_by_the_next_start() {
        const NAMES: [&str; 3] = ["a.md", "b.html", "cap.html"];
        let whole = setup().await;
        let cut = setup().await;
        for rig in [&whole, &cut] {
            let write = |name: &str, text: &str| {
                std::fs::write(rig.4.path().join(name), text).unwrap();
            };
            write("a.md", "# A\n\nsee [[b]] and `src/lib.rs:12`\n");
            write(
                "b.html",
                "<html><title>B</title><body><p><a href=\"a.md\">a</a> \
                 <code>src/main.rs</code></p></body></html>",
            );
            write("cap.html", &recall_capture_html("sess-cut", "go"));
        }
        let work = NAMES
            .map(|name| queued(WatchKind::Created, whole.4.path().join(name)))
            .to_vec();
        ingest(&whole, work, None, false, None).await;
        let want = derived(&whole).await;
        assert_eq!(want.0.len(), 2, "each page links to the other: {want:?}");
        assert!(want.1.iter().all(|refs| refs.len() == 1), "{want:?}");
        assert!(want.2.is_some() && want.3.len() == 1, "{want:?}");

        stop_at_commit(&cut, &NAMES, None, false).await;
        assert_eq!(cut.1.count_rows().await.unwrap(), 3);
        let nothing: Derived = (Vec::new(), vec![Vec::new(), Vec::new()], None, Vec::new());
        assert_eq!(derived(&cut).await, nothing);

        let events = ingest(&cut, Vec::new(), None, false, None).await;
        assert_eq!(count_events(&events, "artifact.indexed"), 3);
        assert_eq!(derived(&cut).await, want);
        assert_eq!(cut.1.count_rows().await.unwrap(), 3);

        let events = ingest(&cut, Vec::new(), None, false, None).await;
        assert_eq!(count_events(&events, "index.start"), 0, "done is done");
        assert!(owed(&cut).await.is_empty());
        assert!(owed(&whole).await.is_empty());
    }

    /// The document and its passages were embedded before the stop, so the
    /// start after it embeds nothing.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_document_taken_up_again_keeps_its_vectors() {
        let rig = setup().await;
        let embedder = counting_embedder(rig.4.path());
        let body: Vec<String> = (0..600).map(|i| format!("w{i}")).collect();
        let body = body.join(" ");
        let page = format!("<html><title>T</title><body><p>{body}</p></body></html>");
        std::fs::write(rig.4.path().join("long.html"), page).unwrap();

        stop_at_commit(&rig, &["long.html"], Some(embedder.clone()), true).await;
        let stored = numbers_of(&rig, "long.html").await;
        assert_eq!(stored, (1.0, vec![2.0, 3.0, 4.0, 5.0]));

        let events = ingest(&rig, Vec::new(), Some(embedder), true, None).await;
        assert_eq!(count_events(&events, "artifact.indexed"), 1);
        assert_eq!(count_events(&events, "index.embedding"), 0);
        assert_eq!(numbers_of(&rig, "long.html").await, stored);
        assert!(owed(&rig).await.is_empty());
    }

    /// A start over a finished corpus asks three things: the sources, the
    /// stored hashes, and whether any work is owed.
    #[tokio::test]
    async fn a_clean_start_asks_once_for_unfinished_work() {
        let (rig, tap) = tapped_setup().await;
        let path = rig.4.path().join("doc.html");
        std::fs::write(&path, "<html><title>Doc</title></html>").unwrap();
        let work = vec![queued(WatchKind::Created, &path)];
        ingest(&rig, work, None, false, None).await;
        tap.take();
        ingest(&rig, Vec::new(), None, false, None).await;
        assert_eq!(tap.take().len(), 3);
    }

    /// A step that fails every time is tried [`QUARANTINE_THRESHOLD`] times,
    /// then the document is in quarantine and nothing runs for it any more.
    #[tokio::test]
    async fn a_hook_that_always_fails_ends_in_quarantine() {
        let rig = setup().await;
        {
            let conn = rusqlite::Connection::open(rig.4.path().join("index.db")).unwrap();
            conn.busy_timeout(Duration::from_secs(5)).unwrap();
            conn.execute_batch("DROP TABLE edges").unwrap();
        }
        let path = rig.4.path().join("doc.html");
        std::fs::write(&path, "<html><title>Doc</title></html>").unwrap();
        let mut work = vec![queued(WatchKind::Created, &path)];
        let copy = rig.4.path().join("quarantine/doc.html");
        for _ in 0..QUARANTINE_THRESHOLD {
            assert!(!copy.exists());
            let events = ingest(&rig, std::mem::take(&mut work), None, false, None).await;
            assert_eq!(count_events(&events, "artifact.indexed"), 1);
        }
        assert!(copy.exists());
        let open = rig.1.list_open_errors().await.unwrap();
        let given_up: Vec<_> = open.iter().filter(|e| e.content_hash.is_some()).collect();
        assert_eq!(given_up.len(), 1, "{open:?}");
        assert!(given_up[0].retry_count + 1 >= QUARANTINE_THRESHOLD);
        assert!(given_up[0].message.contains("edge-record"), "{open:?}");

        let events = ingest(&rig, Vec::new(), None, false, None).await;
        assert_eq!(count_events(&events, "index.start"), 0);
        // This rig keeps its quarantine inside the corpus, where the walk would
        // meet the copy as a new file.
        std::fs::remove_file(&copy).unwrap();
        let open_gate = crate::exclusions::IngestGate::default();
        assert!(reconcile_work(&rig, &open_gate).await.is_empty());
    }

    /// Work that ends the daemon leaves no error behind. The tries are counted
    /// before they are made, so the start after the last one gives up.
    #[tokio::test]
    async fn work_that_stops_the_daemon_every_time_is_not_tried_for_ever() {
        let rig = setup().await;
        let page = "<html><title>Doc</title></html>";
        std::fs::write(rig.4.path().join("doc.html"), page).unwrap();
        stop_at_commit(&rig, &["doc.html"], None, false).await;
        for _ in 0..FOLLOW_UP_RETRIES {
            rig.1.follow_up_retry(id_of("doc.html")).await.unwrap();
        }
        let events = ingest(&rig, Vec::new(), None, false, None).await;
        assert_eq!(count_events(&events, "index.start"), 0);
        assert!(owed(&rig).await.is_empty());
        let open = rig.1.list_open_errors().await.unwrap();
        assert_eq!(open.len(), 1, "{open:?}");
        assert!(open[0].retry_count + 1 >= QUARANTINE_THRESHOLD);
    }

    /// Bytes an earlier version stored and this one cannot parse never reach a
    /// hook. Those tries count as well.
    #[tokio::test]
    async fn stored_bytes_that_no_longer_parse_are_not_tried_for_ever() {
        let rig = setup().await;
        let page = format!("<html><p>{PARSER_PANIC}</p></html>");
        let path = rig.4.path().join("broken.html");
        std::fs::write(&path, &page).unwrap();
        let hash = ArtifactId::from_html_bytes(page.as_bytes());
        let mut doc = Doc::placeholder(id_of("broken.html"), path.to_string_lossy());
        doc.content_hash = Some(hash.as_str().to_string());
        rig.1.upsert_doc(doc).await.unwrap();
        let row = FollowUpRow {
            artifact_id: id_of("broken.html"),
            rel_path: "broken.html".into(),
            content_hash: hash.as_str().to_string(),
            retries: 0,
        };
        rig.1.follow_ups_open(vec![row]).await.unwrap();

        // The start makes the first try. The delete between the other two keeps
        // them from being merged into one.
        let mut again = queued(WatchKind::Modified, &path);
        again.force = true;
        let other = queued(WatchKind::Deleted, rig.4.path().join("other.html"));
        let work = vec![again.clone(), other, again];
        let events = ingest(&rig, work, None, false, None).await;
        assert_eq!(count_events(&events, "index.start"), 3);
        assert!(owed(&rig).await.is_empty());
        let open = rig.1.list_open_errors().await.unwrap();
        assert_eq!(open.len(), 1, "{open:?}");
        assert!(open[0].retry_count + 1 >= QUARANTINE_THRESHOLD);

        let events = ingest(&rig, Vec::new(), None, false, None).await;
        assert_eq!(count_events(&events, "index.start"), 0);
    }

    #[tokio::test]
    async fn an_unfinished_document_that_is_deleted_leaves_nothing_behind() {
        let rig = setup().await;
        // Without one that stays, the pass would take the folder for an
        // unmounted disk and delete nothing.
        let stays = rig.4.path().join("stays.html");
        std::fs::write(&stays, "<html><title>Stays</title></html>").unwrap();
        let work = vec![queued(WatchKind::Created, &stays)];
        ingest(&rig, work, None, false, None).await;
        let path = rig.4.path().join("gone.html");
        std::fs::write(&path, "<html><title>Gone</title></html>").unwrap();
        stop_at_commit(&rig, &["gone.html"], None, false).await;
        std::fs::remove_file(&path).unwrap();
        // A second one never got as far as its own row.
        let never_stored = FollowUpRow {
            artifact_id: id_of("never.html"),
            rel_path: "never.html".into(),
            content_hash: "0123456789ab".into(),
            retries: 0,
        };
        rig.1.follow_ups_open(vec![never_stored]).await.unwrap();

        let events = ingest(&rig, Vec::new(), None, false, None).await;
        assert_eq!(count_events(&events, "index.start"), 0);
        assert_eq!(owed(&rig).await, ["gone.html"], "its row is still there");

        let work = reconcile_work(&rig, &crate::exclusions::IngestGate::default()).await;
        assert_eq!(work.len(), 1);
        assert_eq!(work[0].kind, WatchKind::Deleted);
        ingest(&rig, work, None, false, None).await;
        assert!(owed(&rig).await.is_empty());
        assert_eq!(rig.1.count_rows().await.unwrap(), 1, "the one that stays");
        let refs = rig.1.code_refs_of(id_of("gone.html")).await.unwrap();
        assert!(refs.is_none());
        assert!(rig.1.list_open_errors().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn an_unfinished_document_that_moves_is_finished_under_its_new_name() {
        let rig = setup().await;
        let target = rig.4.path().join("target.html");
        std::fs::write(&target, "<html><title>Target</title></html>").unwrap();
        let work = vec![queued(WatchKind::Created, &target)];
        ingest(&rig, work, None, false, None).await;
        let page = "<html><body><a href=\"target.html\">t</a></body></html>";
        std::fs::write(rig.4.path().join("old.html"), page).unwrap();
        stop_at_commit(&rig, &["old.html"], None, false).await;

        let ctx = crate::relocate::RelocateCtx {
            storage: rig.1.clone(),
            source_root: rig.4.path().to_path_buf(),
            review_dir: rig.4.path().join(".review"),
            review_lock: None,
            pending: crate::relocate::shared_pending(),
            dedup: None,
            extensions: crate::extmap::ExtensionMap::default(),
            skip_patterns: Vec::new(),
            kb: rig.2.clone(),
        };
        crate::relocate::relocate_doc(&ctx, "old.html", "new.html")
            .await
            .unwrap();
        assert_eq!(owed(&rig).await, ["new.html"]);

        ingest(&rig, Vec::new(), None, false, None).await;
        assert!(owed(&rig).await.is_empty());
        let links = rig.1.link_pairs().await.unwrap();
        assert_eq!(links, [(id_of("new.html"), id_of("target.html"))]);
        let old = rig.1.code_refs_of(id_of("old.html")).await.unwrap();
        assert!(old.is_none(), "nothing is written under the old id");
    }

    /// Nothing is indexed while the source is paused, at the start or later.
    /// The first reconcile pass after that queues the document, although its
    /// file did not change.
    #[tokio::test]
    async fn unfinished_work_of_a_paused_source_waits_for_a_reconcile() {
        let rig = setup().await;
        let page = "<html><title>Doc</title></html>";
        std::fs::write(rig.4.path().join("doc.html"), page).unwrap();
        stop_at_commit(&rig, &["doc.html"], None, false).await;
        let gate = crate::exclusions::IngestGate::default();
        gate.set_paused(true);
        let (bus, storage, kb, slug, tmp) = &rig;
        let (tx, indexer) = spawn_gated_indexer(bus, storage, kb, slug, tmp, gate.clone());
        drop(tx);
        timeout(Duration::from_secs(60), indexer)
            .await
            .expect("the indexer did not stop")
            .expect("the indexer task died");
        assert!(reconcile_work(&rig, &gate).await.is_empty());

        gate.set_paused(false);
        let work = reconcile_work(&rig, &gate).await;
        assert_eq!(work.len(), 1, "{work:?}");
        assert!(work[0].force);
        ingest(&rig, work, None, false, None).await;
        assert!(reconcile_work(&rig, &gate).await.is_empty());
        let refs = rig.1.code_refs_of(id_of("doc.html")).await.unwrap();
        assert!(refs.is_some());
    }

    /// Damage from a binary that kept no record: one document was never
    /// finished, one was finished for older bytes, two are fine, and one of
    /// those has no code-reference header because it predates them. The first
    /// start owes the first two, and only that start looks.
    #[tokio::test]
    async fn documents_an_older_version_left_half_indexed_are_found_once() {
        let rig = setup().await;
        let mut work = Vec::new();
        for name in ["never.html", "stale.html", "fine.html", "early.html"] {
            let path = rig.4.path().join(name);
            std::fs::write(&path, format!("<html><title>{name}</title></html>")).unwrap();
            work.push(queued(WatchKind::Created, path));
        }
        ingest(&rig, work, None, false, None).await;
        let change = |sql: &str, params: &[String]| {
            let conn = rusqlite::Connection::open(rig.4.path().join("index.db")).unwrap();
            conn.busy_timeout(Duration::from_secs(5)).unwrap();
            let changed = conn.execute(sql, rusqlite::params_from_iter(params));
            assert_eq!(changed.unwrap(), 1, "{sql}");
        };
        let unseen = "DELETE FROM doc_first_seen WHERE artifact_id = ?1";
        change(unseen, &[id_of("never.html")]);
        change(
            "UPDATE code_refs_docs SET doc_hash = 'before' WHERE artifact_id = ?1",
            &[id_of("stale.html")],
        );
        change(
            "DELETE FROM code_refs_docs WHERE artifact_id = ?1",
            &[id_of("early.html")],
        );
        change("INSERT INTO index_follow_ups_check (id) VALUES (1)", &[]);

        ingest(&rig, Vec::new(), None, false, None).await;
        let gate = crate::exclusions::IngestGate::default();
        let work = reconcile_work(&rig, &gate).await;
        let mut names: Vec<_> = work
            .iter()
            .map(|w| w.path.file_name().unwrap().to_str().unwrap().to_string())
            .collect();
        names.sort();
        assert_eq!(names, ["never.html", "stale.html"]);
        ingest(&rig, work, None, false, None).await;
        assert!(reconcile_work(&rig, &gate).await.is_empty());

        change(unseen, &[id_of("never.html")]);
        ingest(&rig, Vec::new(), None, false, None).await;
        assert!(owed(&rig).await.is_empty(), "the check runs once");
    }

    /// A capture in which one memory was injected, so its recall ledger has a
    /// row, with `prompt` as the user's turn.
    fn recall_capture_html(session: &str, prompt: &str) -> String {
        let jsonl = concat!(
            r#"{"sessionId":"SESSION","parentUuid":null,"isSidechain":false,"attachment":{"type":"hook_additional_context","content":["Relevant memories from kb (recall - these persist across sessions):\n- ingest retry cap (2026-05-02)  [notes]  (id 4c1d9a77bb21)"],"hookName":"UserPromptSubmit","toolUseID":"UserPromptSubmit","hookEvent":"UserPromptSubmit"},"type":"attachment","uuid":"33000001-0000-4000-8000-000000000001","timestamp":"2026-06-04T09:00:05.000Z"}"#,
            "\n",
            r#"{"sessionId":"SESSION","isSidechain":false,"type":"user","message":{"role":"user","content":"PROMPT"},"uuid":"33000002-0000-4000-8000-000000000002","parentUuid":"33000001-0000-4000-8000-000000000001","timestamp":"2026-06-04T09:00:25.000Z"}"#,
            "\n",
        )
        .replace("SESSION", session)
        .replace("PROMPT", prompt);
        format!(
            "<html><head><meta name=\"kb-category\" content=\"memory-session\"></head>\
             <body><h1>s</h1><pre>{}</pre></body></html>",
            escape_for_pre(&jsonl)
        )
    }

    /// Two open comments on `rel`'s capture, one on `section` and one on a turn
    /// that does not exist. Returns the review directory.
    fn comment_on_capture(rig: &Rig, rel: &str, section: &str) -> PathBuf {
        use crate::review::{Anchor, Author, Comment, CommentStatus, ReviewFile};
        let dir = rig.4.path().join(".review");
        std::fs::create_dir_all(&dir).unwrap();
        let id = ArtifactId::from_path(rel);
        let mut review = ReviewFile::empty_skeleton(&rig.2, id.as_str(), "capture");
        for (comment, anchor) in [("c_live", section), ("c_gone", "t-000000000000")] {
            review.comments.push(Comment {
                id: comment.into(),
                status: CommentStatus::Open,
                file: id.as_str().to_string(),
                file_label: "main".into(),
                anchor: Anchor::Section {
                    id: anchor.into(),
                    tag: None,
                    snippet: None,
                },
                author: Author::You,
                body: "look here".into(),
                created_at: chrono::Utc::now(),
                edited_at: None,
                replies: vec![],
                choices: vec![],
                attachments: vec![],
                user: None,
                tags: Vec::new(),
                private: false,
            });
        }
        let file = dir.join(format!("{}.json", id.as_str()));
        crate::review::save_atomic(&file, &review, None).unwrap();
        dir
    }

    /// The recall ledger and the comment anchors read one interpretation of a
    /// capture, and both still get their answer from it.
    #[tokio::test]
    async fn a_capture_is_interpreted_once_for_all_its_readers() {
        let rig = setup().await;
        let html = recall_capture_html("sess-one-view", "go");
        let view = crate::sessions::view::session_view_for_capture_html(&html);
        let turn = view.turns.last().expect("a turn").id.clone();
        let review_dir = comment_on_capture(&rig, "one-view.html", &turn);
        let path = rig.4.path().join("one-view.html");
        std::fs::write(&path, &html).unwrap();
        let events = ingest(
            &rig,
            vec![queued(WatchKind::Created, &path)],
            None,
            false,
            Some(review_dir),
        )
        .await;

        let interpretations = crate::enrich::INTERPRETED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|h| h.contains("sess-one-view"))
            .count();
        assert_eq!(interpretations, 1);

        let sid = "sess-one-view".to_string();
        assert!(rig.1.sessions_get(sid.clone()).await.unwrap().is_some());
        let recalls = rig.1.memory_recalls_for_session(sid).await.unwrap();
        assert_eq!(recalls.len(), 1);
        assert_eq!(recalls[0].memory_id, "4c1d9a77bb21");
        let stale: Vec<_> = events
            .iter()
            .filter(|e| e.type_ == "comment.anchor_stale")
            .map(|e| e.payload["comment_id"].as_str().unwrap())
            .collect();
        assert_eq!(stale, ["c_gone"], "only the turn that is not there");
    }

    /// A transcript the interpreter cannot read is still indexed. Nothing is
    /// claimed about its anchors, the failure stays visible, and the queue goes
    /// on.
    #[tokio::test]
    async fn an_interpreter_panic_leaves_the_capture_indexed_and_is_recorded() {
        let rig = setup().await;
        let review_dir = comment_on_capture(&rig, "odd.html", "t-111111111111");
        let odd = rig.4.path().join("odd.html");
        let html = recall_capture_html("sess-odd", crate::enrich::INTERPRETER_PANIC);
        std::fs::write(&odd, html).unwrap();
        let good = rig.4.path().join("good.html");
        std::fs::write(&good, "<html><title>Good</title></html>").unwrap();
        let events = ingest(
            &rig,
            vec![
                queued(WatchKind::Created, &odd),
                queued(WatchKind::Created, &good),
            ],
            None,
            false,
            Some(review_dir),
        )
        .await;
        assert_eq!(count_events(&events, "artifact.indexed"), 2);
        assert_eq!(count_events(&events, "comment.anchor_stale"), 0);
        let open = rig.1.list_open_errors().await.unwrap();
        assert_eq!(open.len(), 1, "{open:?}");
        assert_eq!((open[0].kind.as_str(), &open[0].path), ("parse", &odd));
        assert!(
            open[0].content_hash.is_none(),
            "an indexed document must not move towards quarantine"
        );
    }

    /// Ten notes that link to each other, indexed in one batch, list the corpus
    /// once and still find one another.
    #[tokio::test]
    async fn a_batch_of_linking_notes_lists_the_corpus_once() {
        const NOTES: usize = 10;
        let (rig, tap) = tapped_setup().await;
        let mut work = Vec::new();
        for i in 0..NOTES {
            let path = rig.4.path().join(format!("n{i}.md"));
            let next = (i + 1) % NOTES;
            std::fs::write(&path, format!("# Note {i}\n\nsee [[n{next}]]\n")).unwrap();
            work.push(queued(WatchKind::Created, path));
        }
        ingest(&rig, work, None, false, None).await;
        let listings = tap
            .take()
            .into_iter()
            .filter(|c| *c == crate::storage::actor::MessageClass::Listing)
            .count();
        assert_eq!(listings, 1);

        let id = |i: usize| {
            ArtifactId::from_path(&format!("n{i}.md"))
                .as_str()
                .to_string()
        };
        let mut want: Vec<_> = (0..NOTES).map(|i| (id(i), id((i + 1) % NOTES))).collect();
        want.sort();
        let mut got = rig.1.link_pairs().await.unwrap();
        got.sort();
        assert_eq!(got, want);
    }

    /// Index the file named by `item` and return what is then stored for it:
    /// the number the fake embedder gave its doc vector and those of its chunk
    /// vectors, in reading order. The numbers count embedded texts, so a copied
    /// vector keeps its old one.
    #[cfg(unix)]
    async fn stored_numbers(
        rig: &Rig,
        embedder: &Arc<Mutex<Embedder>>,
        item: WatchWork,
        chunked: bool,
    ) -> (f32, Vec<f32>) {
        let name = item.path.file_name().unwrap().to_str().unwrap().to_string();
        ingest(rig, vec![item], Some(embedder.clone()), chunked, None).await;
        numbers_of(rig, &name).await
    }

    /// What [`stored_numbers`] returns, for a document that is stored already.
    #[cfg(unix)]
    async fn numbers_of(rig: &Rig, name: &str) -> (f32, Vec<f32>) {
        let id = id_of(name);
        let doc = rig.1.embedding_by_id(id.clone()).await.unwrap().unwrap();
        let mut chunks = rig.1.list_chunks_for_doc(id).await.unwrap();
        chunks.sort_by_key(|c| c.chunk_idx);
        let chunks = chunks
            .iter()
            .map(|c| c.embedding.as_ref().unwrap()[0])
            .collect();
        (doc[0], chunks)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_appended_paragraph_embeds_only_the_passages_it_changed() {
        let rig = setup().await;
        let embedder = counting_embedder(rig.4.path());
        let path = rig.4.path().join("long.html");
        let write = |words: usize| {
            let body: Vec<String> = (0..words).map(|i| format!("w{i}")).collect();
            let body = body.join(" ");
            let page = format!("<html><title>T</title><body><p>{body}</p></body></html>");
            std::fs::write(&path, page).unwrap();
        };
        let edit = || queued(WatchKind::Modified, &path);

        // The title passage and three windows of the body.
        write(600);
        let stored = stored_numbers(&rig, &embedder, edit(), true).await;
        assert_eq!(stored, (1.0, vec![2.0, 3.0, 4.0, 5.0]));

        write(650);
        let stored = stored_numbers(&rig, &embedder, edit(), true).await;
        assert_eq!(
            stored,
            (6.0, vec![2.0, 3.0, 4.0, 7.0]),
            "the document and its last window are new, the rest is copied"
        );

        // Vectors of another model must not sit beside new ones.
        let id = ArtifactId::from_path("long.html");
        record_embedding_model(&rig.1, id.as_str(), Some("bge-base-en-v1.5")).await;
        write(660);
        let stored = stored_numbers(&rig, &embedder, edit(), true).await;
        assert_eq!(stored, (8.0, vec![9.0, 10.0, 11.0, 12.0]));

        let mut again = edit();
        again.force = true;
        let stored = stored_numbers(&rig, &embedder, again.clone(), true).await;
        assert_eq!(
            stored,
            (8.0, vec![9.0, 10.0, 11.0, 12.0]),
            "a plain reindex embeds nothing"
        );
        again.re_embed = true;
        let stored = stored_numbers(&rig, &embedder, again, true).await;
        assert_eq!(stored, (13.0, vec![14.0, 15.0, 16.0, 17.0]));
    }

    /// The model reads a bounded prefix of the body, so an edit behind it
    /// refreshes the row and keeps the vector.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_edit_past_the_embed_cap_keeps_the_vector() {
        let rig = setup().await;
        let embedder = counting_embedder(rig.4.path());
        let path = rig.4.path().join("huge.html");
        let write = |head: &str, tail: &str| {
            let filler = "word ".repeat(crate::embed::EMBED_INPUT_CAP_BYTES / 4);
            let page = format!("<html><body><p>{head} {filler}{tail}</p></body></html>");
            std::fs::write(&path, page).unwrap();
        };
        let edit = || queued(WatchKind::Modified, &path);

        write("alpha", "one");
        let (doc, _) = stored_numbers(&rig, &embedder, edit(), false).await;
        assert_eq!(doc, 1.0);
        write("alpha", "two");
        let (doc, _) = stored_numbers(&rig, &embedder, edit(), false).await;
        assert_eq!(doc, 1.0, "the model would have read the same text");
        let id = ArtifactId::from_path("huge.html").as_str().to_string();
        let bodies = rig.1.get_bodies_by_ids(vec![id]).await.unwrap();
        assert!(bodies[0].1.trim_end().ends_with("two"), "the row is new");
        write("beta", "two");
        let (doc, _) = stored_numbers(&rig, &embedder, edit(), false).await;
        assert_eq!(doc, 2.0);
    }

    /// OL ERR1 — a file that vanishes between the event and the read (ENOENT)
    /// is a delete: it records NO open error and closes one a prior binary
    /// left for the path. Non-vacuous: before the fix the read failure
    /// recorded a fresh `io` row (so `open` was non-empty).
    #[tokio::test]
    async fn enoent_during_ingest_is_a_delete_not_an_error() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let quarantine = tmp.path().join("quarantine");
        let indexer_rx = bus.subscribe();
        let (b, st, k, sl, q) = (
            bus.clone(),
            storage.clone(),
            kb.clone(),
            slug.clone(),
            quarantine.clone(),
        );
        let _indexer = tokio::spawn(async move {
            run(
                k,
                sl,
                st,
                b,
                q,
                indexer_rx,
                None,
                None,
                crate::iframe::DEFAULT_HOST_SUFFIX.to_string(),
                crate::vcs::VersionsMode::Off,
                0,
                Vec::new(),
            )
            .await
        });

        let ghost = tmp.path().join("ghost.html");
        storage
            .record_error(
                "io".into(),
                slug.clone(),
                ghost.clone(),
                "read failed: No such file or directory (os error 2)".into(),
                None,
                unix_now(),
            )
            .await
            .unwrap();
        let real = tmp.path().join("real.html");
        std::fs::write(&real, "<html><title>Real</title><body>x</body></html>").unwrap();

        let mut rx = bus.subscribe();
        bus.emit(
            "watch.modify",
            json!({"kb": kb.as_str(), "path": ghost.to_string_lossy()}),
        );
        // Same FIFO queue: once `real` is indexed, `ghost` was processed.
        bus.emit(
            "watch.create",
            json!({"kb": kb.as_str(), "path": real.to_string_lossy()}),
        );
        timeout(Duration::from_secs(10), async {
            loop {
                let env = rx.recv().await.expect("bus closed");
                if env.type_ == "artifact.indexed"
                    && env.payload["path"]
                        .as_str()
                        .unwrap_or("")
                        .ends_with("real.html")
                {
                    break;
                }
            }
        })
        .await
        .expect("timeout waiting for real.html to index");

        let open = storage.list_open_errors().await.unwrap();
        assert!(
            open.is_empty(),
            "ENOENT must not leave an open error: {open:?}"
        );
    }

    /// OL ERR1 — reconcile resolves open error rows whose file is gone and
    /// leaves rows for files that still exist.
    #[tokio::test]
    async fn reconcile_resolves_open_errors_for_missing_paths_only() {
        let (bus, storage, kb, slug, tmp) = setup().await;
        let gone = tmp.path().join("authors/old-agent.md");
        let alive = tmp.path().join("alive.html");
        std::fs::write(&alive, "<html><title>A</title><body>x</body></html>").unwrap();
        for p in [&gone, &alive] {
            storage
                .record_error(
                    "io".into(),
                    slug.clone(),
                    p.clone(),
                    "read failed: No such file or directory (os error 2)".into(),
                    None,
                    unix_now(),
                )
                .await
                .unwrap();
        }
        assert_eq!(storage.list_open_errors().await.unwrap().len(), 2);

        let (tx, _rx) = mpsc::channel(INGEST_QUEUE_CAPACITY);
        let _ = reconcile(
            IngestSink::new(tx, bus.clone(), kb.clone()),
            storage.clone(),
            tmp.path().to_path_buf(),
            Vec::new(),
        )
        .await;

        let open = storage.list_open_errors().await.unwrap();
        assert_eq!(
            open.len(),
            1,
            "only the existing path's row stays: {open:?}"
        );
        assert_eq!(open[0].path, alive);
    }

    /// OL ERR1 — a missing source root (dead mount) heals nothing.
    #[tokio::test]
    async fn resolve_vanished_errors_skips_a_missing_root() {
        let (_bus, storage, kb, slug, tmp) = setup().await;
        let root = tmp.path().join("unmounted");
        let row = root.join("a.md");
        storage
            .record_error(
                "io".into(),
                slug.clone(),
                row,
                "read failed: No such file or directory (os error 2)".into(),
                None,
                unix_now(),
            )
            .await
            .unwrap();
        let n = resolve_vanished_errors(&storage, &kb, &[root.as_path()]).await;
        assert_eq!(n, 0);
        assert_eq!(storage.list_open_errors().await.unwrap().len(), 1);
    }
}
