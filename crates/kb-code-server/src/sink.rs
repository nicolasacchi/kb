//! W1.6 — the real [`mirror::MirrorSink`]: turns live-watcher observations
//! into store mutations via `ingest`, off the watcher's dedicated
//! `std::thread` (`mirror::MirrorWatcher::start`'s doc: that thread must
//! never block on parsing).
//!
//! # Shape
//!
//! [`IndexSink`] is a thin, synchronous producer — every `MirrorSink` method
//! is a `blocking_send` onto a bounded `tokio::mpsc` channel. `blocking_send`
//! is legal here for the exact reason
//! `kb_core::indexer::IngestSink::blocking_send` documents its own use: the
//! caller (`mirror`'s drain thread) is a plain OS thread, never a tokio
//! runtime worker, so blocking it to apply back-pressure is safe and
//! intentional — it is NOT called from async code anywhere in this crate.
//! [`spawn`] starts the async worker task that actually reads bytes, hashes
//! them, and writes the store; that task is where all the real I/O and
//! tree-sitter parsing happens, keeping the watcher's drain thread free to
//! keep draining `notify` events (including OTHER repos' git-diff/dirty-check
//! subprocess work) while a big file is being parsed.
//!
//! # Fairness (V77-P2, the E6 finding)
//!
//! Before this unit, `lib.rs::bind_and_spawn` ran a SECOND, unqueued walker:
//! a direct `spawn_blocking` task called straight into `ingest`, racing this
//! module's own worker for `Store`'s single connection with no scheduling
//! relationship between the two at all — a live edit made during that boot
//! walk could sit behind the ENTIRE walk (measured: ~9 minutes on a large
//! mirror) with `GET /api/repos` reporting nothing to explain why. There is
//! now exactly ONE walker (this worker) and exactly ONE queue, split into a
//! FAST lane ([`FastMsg`]: `Upsert`/`Remove`/`HeadMoved` — the live-edit
//! path, still bounded by [`QUEUE_CAPACITY`]) and a SLOW lane ([`SlowMsg`]:
//! `FullReconcile` and the boot walk's own `BootWalk`, bounded by
//! [`SLOW_QUEUE_CAPACITY`]). `bind_and_spawn`'s former direct call is now
//! just another SLOW-lane producer ([`IndexSink::enqueue_boot_walk`]) —
//! see that method's doc.
//!
//! A slow-lane message is never processed in one unbroken pass: it is
//! chunked into bounded sub-batches ([`RECONCILE_CHUNK_SIZE`] paths/files
//! per chunk, both for a `FullReconcile`'s changed/removed set and for the
//! boot walk's flattened file list — see [`ReconcileJob`]/[`BootJob`]).
//! [`worker`]'s scheduling loop always drains up to [`FAST_BURST_LIMIT`]
//! fast-lane messages BEFORE giving the active slow job its next chunk, on
//! every iteration — a FAIR interleave, not a strict priority: a live-edit
//! storm gets serviced promptly (bounded fast-message latency, regardless
//! of how large the queued slow job is) but can never livelock the slow
//! job forever, because the loop always attempts exactly one slow chunk
//! per burst regardless of how much fast-lane traffic remains. This is
//! queue-level fairness only — the one connection of `Store` that writes is
//! still the final serialization point every message (fast or slow) goes
//! through, unchanged.
//!
//! Ordering is preserved across the two lanes: `mirror::MirrorSink`'s
//! contract that a `head_moved` (fast) is always immediately followed by
//! its own `full_reconcile` (slow) call, from the SAME single producer
//! thread, means a `head_moved` is always already sitting in (or already
//! drained from) the fast lane by the time the worker picks up the paired
//! `full_reconcile` — and the scheduling loop always attempts a fast drain
//! immediately before processing ANY slow chunk (first or continuation),
//! so `repo.head_moved`'s bus event can never be observed after the first
//! `mirror.updated` chunk event for the same operation.
//!
//! [`RepoActivity`] is the resulting honesty signal: an in-memory,
//! per-repo `pending` counter incremented when a slow-lane message is
//! ENQUEUED and decremented when the worker finishes EVERY chunk of it —
//! `catching_up` is simply `pending > 0`. Scoped to the slow lane only (an
//! ordinary live edit completing in ~2.7s is not "catching up" on
//! anything); read by `routes::repos` for `GET /api/repos`'s
//! `catching_up`/`settled_at` fields, mirroring the unpersisted `rekey`
//! lifecycle flag's own "an honesty flag, never a capability" posture
//! (`routes.rs`). [`test_chunk_delay`] is an off-by-default test hook
//! (`KB_CODE_TEST_CHUNK_DELAY_MS`) letting the `boot_e2e` integration test
//! for this signal force a host-speed-independent walk duration — see that
//! function's own doc.
//!
//! # Backpressure choice
//!
//! [`QUEUE_CAPACITY`] bounds how far the watcher can get ahead of the
//! worker. When full, `blocking_send` blocks the watcher's drain thread —
//! deliberately NOT a `try_send`-and-drop: a dropped `upsert_path` is merely
//! stale (the next edit, or the watcher's own reconcile, re-reports it), but
//! a dropped `remove_path` would leave a `files` row for a path that's
//! genuinely gone with nothing left to correct it (reconcile's `removed` set
//! only re-derives from a fresh committed diff or a currently-`held` dirty
//! check — a path that was never held and whose single `remove_path` event
//! got dropped is invisible to every future reconcile). Mirrors
//! `kb_core::indexer::IngestSink`'s own documented choice for the same
//! reason. A directory that is moved in can hold more files than this; the
//! drain thread then waits, and later events wait in the debouncer's own
//! channel. Otherwise it is well above what a single debounced flush
//! produces (`notify-debouncer-full` already coalesces a burst within its
//! own debounce window; a `full_reconcile` batches an entire changed/removed
//! set into ONE message, not one per path) — a persistently-full queue
//! means the worker itself is the bottleneck (e.g. parsing a genuinely huge
//! churn), not a burst size this margin should have absorbed.
//! [`SLOW_QUEUE_CAPACITY`] is far smaller: a slow-lane message represents a
//! WHOLE repo's worth of work, not one path, so even a large configured
//! fleet plus a burst of concurrent gate-exit reconciles is nowhere near
//! this many outstanding at once — the same never-drop `blocking_send`/
//! `.send().await` choice applies regardless.
//!
//! # Events
//!
//! Every store mutation the worker performs also emits onto the shared
//! `kb_core::events::EventBus` (`GET /api/events`, `router.rs`): `"mirror.
//! updated" {repo, paths}` after an upsert/remove/reconcile CHUNK/boot-walk
//! CHUNK actually touches the store (V77-P2: a slow job now emits one such
//! event per completed chunk that touched at least one path, rather than a
//! single event at the very end — a live progress signal for any SSE
//! listener, and never claimed for a path the V77-P1 fingerprint fast path
//! merely skipped), and `"repo.head_moved" {repo, old, new}` for every
//! [`mirror::MirrorSink::head_moved`] call (mirrors `mirror::MirrorSink`'s
//! own contract: always followed by exactly one `full_reconcile`, so a
//! `repo.head_moved` frame is always followed by at least one `mirror.
//! updated` frame for the same operation, in that order, since both are
//! emitted from the SAME single-consumer worker loop — see "Fairness"
//! above).
//!
//! # Observability
//!
//! [`worker`] processes one fast message or one slow chunk at a time (see
//! "Fairness" above), so the only way to tell "keeping up" from "falling
//! behind" from the outside is to watch it: every [`SUMMARY_EVERY_MESSAGES`]-th
//! unit processed (or every [`SUMMARY_EVERY`] of wall time, whichever comes
//! first — so a quiet queue still gets a heartbeat) a `tracing::info!`
//! "progress summary" line reports the window's fast-queue-length
//! high-water mark (sampled via `Receiver::len()` right after each
//! dequeue, i.e. the backlog still waiting behind the message just taken)
//! against [`QUEUE_CAPACITY`], plus the max and average `spawn_blocking`
//! duration for units processed in that window. This is DETECTION
//! only — no throttling, no alerting wired from it yet — enough for an
//! operator or `kb-code fleet`-equivalent log scrape to notice a
//! bottleneck onset before the queue is actually full. [`ProgressWindow`]
//! is a plain struct so its arithmetic is unit-testable without a running
//! channel. `GET /api/repos`'s `catching_up`/`settled_at` (see "Fairness"
//! above) is the PER-REPO, always-on complement to this daemon-wide,
//! log-only signal.
//!
//! # Shutdown contract — the dropped `JoinHandle` is a decision, not an oversight
//!
//! [`spawn`]'s `JoinHandle` is discarded by every real caller (`lib.rs::
//! bind_and_spawn`) — the worker task runs detached, and whatever messages
//! are still queued (or mid-`spawn_blocking`) at process shutdown are simply
//! lost with it. This is intentionally NOT a graceful-drain-on-shutdown
//! design. It doesn't need to be: ADR-3's boot sequence (`lib.rs::
//! bind_and_spawn`, see that module's doc) already re-walks every
//! configured repo's `HEAD` tree on EVERY boot — once via this module's own
//! boot-walk slow-lane job, and again, redundantly but cheaply (ADR-2's
//! blob-hash cache skips re-parsing unchanged content), via the live
//! watcher's own startup reconcile. Any store mutation a dropped queued
//! message would have made is therefore re-derived from scratch on the very
//! next boot, with no replay log or drain barrier required to get there —
//! the same "distrust file events, reconcile-don't-replay" posture the rest
//! of `mirror` is built on, applied to the sink's own shutdown edge.

use crate::git::GitRepo;
use crate::ingest;
use crate::lang;
use crate::mirror::{is_gone, MirrorSink, RepoRef};
use crate::security::paths::ReadGate;
use crate::security::secrets::SecretPolicy;
use crate::store::{FileRow, Store};
use kb_core::events::EventBus;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TryRecvError;

/// See the module doc's "Backpressure choice" section — the FAST lane.
pub const QUEUE_CAPACITY: usize = 512;

/// See the module doc's "Backpressure choice" section — the SLOW lane.
const SLOW_QUEUE_CAPACITY: usize = 256;

/// V77-P2 (task 1) — fairness bound: the worker drains at most this many
/// fast-lane messages before giving the active slow job its next chunk (see
/// the module doc's "Fairness" section). Large enough that a live-edit
/// burst still feels effectively immediate between chunks; bounded so a
/// SUSTAINED fast-lane storm cannot livelock a slow job forever — every
/// iteration of the scheduling loop attempts exactly one slow chunk after
/// at most this many fast messages, regardless of how much fast-lane
/// traffic remains queued.
const FAST_BURST_LIMIT: usize = 32;

/// V77-P2 (task 1) — slow-lane chunk size: a `FullReconcile`/`BootWalk`
/// job's path list is processed at most this many entries at a time
/// between fast-lane drains. Small enough that a live edit queued behind
/// an in-progress slow job is never stuck for more than "one chunk's worth"
/// of wall time, matching the design note's own number.
const RECONCILE_CHUNK_SIZE: usize = 256;

/// Emit a progress summary at least this often, by message count — see the
/// module doc's "Observability" section. Small enough to surface a
/// bottleneck within a handful of seconds under real traffic; large enough
/// that the summary line itself is never a meaningful fraction of the
/// worker's own work.
const SUMMARY_EVERY_MESSAGES: u64 = 200;

/// ...or after this much wall time since the last summary, whichever comes
/// first — so a lightly-loaded queue (well under `SUMMARY_EVERY_MESSAGES`
/// traffic) still gets a periodic heartbeat instead of going silent.
const SUMMARY_EVERY: Duration = Duration::from_secs(60);

/// Rolling stats for the worker's periodic progress summary (see the module
/// doc). Plain bookkeeping, no I/O of its own, deliberately split out of
/// [`worker`] so its arithmetic is unit-testable without a running channel.
#[derive(Debug)]
struct ProgressWindow {
    started: Instant,
    messages: u64,
    /// Max fast-lane `Receiver::len()` observed at dequeue time this window
    /// — the backlog still waiting behind whatever message was just taken.
    queue_high_water: usize,
    max: Duration,
    total: Duration,
}

impl ProgressWindow {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            messages: 0,
            queue_high_water: 0,
            max: Duration::ZERO,
            total: Duration::ZERO,
        }
    }

    /// Record one processed unit (a fast message or one slow chunk):
    /// `queue_len` is the fast-lane backlog sampled at that moment,
    /// `elapsed` is that unit's own `spawn_blocking` duration.
    fn record(&mut self, queue_len: usize, elapsed: Duration) {
        self.messages += 1;
        self.queue_high_water = self.queue_high_water.max(queue_len);
        self.max = self.max.max(elapsed);
        self.total += elapsed;
    }

    /// `true` once this window has accumulated enough messages or enough
    /// wall time to be worth logging — see [`SUMMARY_EVERY_MESSAGES`]/
    /// [`SUMMARY_EVERY`].
    fn due(&self) -> bool {
        self.messages >= SUMMARY_EVERY_MESSAGES || self.started.elapsed() >= SUMMARY_EVERY
    }

    fn avg_ms(&self) -> f64 {
        if self.messages == 0 {
            0.0
        } else {
            self.total.as_secs_f64() * 1000.0 / self.messages as f64
        }
    }
}

/// The FAST lane (V77-P2) — the live-edit path: `Upsert`/`Remove` from the
/// watcher, `HeadMoved` from a HEAD change. Drained preferentially (see the
/// module doc's "Fairness" section) but never exclusively.
#[derive(Debug)]
enum FastMsg {
    Upsert {
        repo: RepoRef,
        path: PathBuf,
    },
    Remove {
        repo: RepoRef,
        path: PathBuf,
    },
    /// See [`MirrorSink::remove_skipped_paths`].
    RemoveSkipped {
        repo: RepoRef,
        paths: Vec<PathBuf>,
    },
    HeadMoved {
        repo: RepoRef,
        old: Option<gix::ObjectId>,
        new: gix::ObjectId,
    },
}

/// The SLOW lane (V77-P2) — chunked, bounded-throughput work: the
/// watcher's own `full_reconcile` calls, and (new in V77-P2)
/// [`IndexSink::enqueue_boot_walk`]'s boot HEAD-tree walk, which used to
/// bypass this queue entirely (see the module doc's "Fairness" section).
#[derive(Debug)]
enum SlowMsg {
    FullReconcile {
        repo: RepoRef,
        changed: Vec<PathBuf>,
        removed: Vec<PathBuf>,
    },
    BootWalk {
        repo_id: i64,
        repo_name: String,
        repo_root: PathBuf,
        occurrences_enabled: bool,
        is_rails: bool,
    },
}

/// V77-P2 (task 2) — per-repo `catching_up`/`settled_at`, the answer to
/// E6's "queued behind a 20-minute walk, or broken?" question. In-memory
/// and per-boot ONLY — never persisted, never a capability, mirroring
/// `routes.rs`'s unpersisted `rekey` lifecycle flag ("an honesty flag,
/// never a capability") and root invariant #10's live-registry posture. A
/// restart re-derives the same state from a fresh boot walk regardless, so
/// there is nothing here worth surviving one.
///
/// `pending` counts OUTSTANDING slow-lane messages for a repo — incremented
/// by the PRODUCER at enqueue time (`IndexSink::full_reconcile`/
/// `enqueue_boot_walk`), decremented by the WORKER once every chunk of that
/// message has been processed. `catching_up` is simply `pending > 0`; the
/// FAST lane (individual live edits) never touches this counter at all — an
/// ordinary edit completing in a couple of seconds is not "catching up" on
/// anything, and counting it would make the signal noisy rather than
/// honest. `settled_at` is the unix timestamp of the last transition from
/// `pending > 0` to `pending == 0`; `None` while `pending > 0` (still
/// walking) and also `None` for a repo this sink has never seen slow-lane
/// work for at all — a valid, honest "nothing to catch up on" rather than a
/// missing-key default standing in for "settled".
#[derive(Debug, Default)]
pub struct RepoActivity {
    inner: parking_lot::Mutex<HashMap<String, ActivityState>>,
}

#[derive(Debug, Clone, Copy, Default)]
struct ActivityState {
    pending: u32,
    settled_at: Option<i64>,
}

impl RepoActivity {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn mark_busy(&self, repo_name: &str) {
        let mut map = self.inner.lock();
        let entry = map.entry(repo_name.to_string()).or_default();
        entry.pending += 1;
        entry.settled_at = None;
    }

    fn mark_drained(&self, repo_name: &str) {
        let mut map = self.inner.lock();
        if let Some(entry) = map.get_mut(repo_name) {
            entry.pending = entry.pending.saturating_sub(1);
            if entry.pending == 0 {
                entry.settled_at = Some(chrono::Utc::now().timestamp());
            }
        }
    }

    /// `(catching_up, settled_at)` for `GET /api/repos` — see this struct's
    /// own doc for the absent-key case.
    pub fn snapshot(&self, repo_name: &str) -> (bool, Option<i64>) {
        let map = self.inner.lock();
        match map.get(repo_name) {
            Some(entry) => (entry.pending > 0, entry.settled_at),
            None => (false, None),
        }
    }
}

/// The real sink — see the module doc. `Clone` is cheap (two `mpsc::Sender`
/// clones plus an `Arc`); `mirror::MirrorWatcher::start` takes `Arc<dyn
/// MirrorSink>`, so in practice only one clone is ever made that way, but
/// `bind_and_spawn` holds its own clone too (see [`IndexSink::
/// enqueue_boot_walk`]), and nothing stops a future caller from holding
/// another to push synthetic observations through the same pipeline.
#[derive(Clone)]
pub struct IndexSink {
    fast_tx: mpsc::Sender<FastMsg>,
    slow_tx: mpsc::Sender<SlowMsg>,
    activity: Arc<RepoActivity>,
}

impl MirrorSink for IndexSink {
    fn upsert_path(&self, repo: &RepoRef, path: &Path) {
        let _ = self.fast_tx.blocking_send(FastMsg::Upsert {
            repo: repo.clone(),
            path: path.to_path_buf(),
        });
    }

    fn remove_path(&self, repo: &RepoRef, path: &Path) {
        let _ = self.fast_tx.blocking_send(FastMsg::Remove {
            repo: repo.clone(),
            path: path.to_path_buf(),
        });
    }

    fn remove_skipped_paths(&self, repo: &RepoRef, paths: Vec<PathBuf>) {
        let _ = self.fast_tx.blocking_send(FastMsg::RemoveSkipped {
            repo: repo.clone(),
            paths,
        });
    }

    fn head_moved(&self, repo: &RepoRef, old: Option<gix::ObjectId>, new: gix::ObjectId) {
        let _ = self.fast_tx.blocking_send(FastMsg::HeadMoved {
            repo: repo.clone(),
            old,
            new,
        });
    }

    fn full_reconcile(&self, repo: &RepoRef, changed: Vec<PathBuf>, removed: Vec<PathBuf>) {
        self.activity.mark_busy(&repo.name);
        let _ = self.slow_tx.blocking_send(SlowMsg::FullReconcile {
            repo: repo.clone(),
            changed,
            removed,
        });
    }
}

impl IndexSink {
    /// V77-P2 (task 1) — enqueue the boot HEAD-tree walk for one repo onto
    /// the SAME slow lane `full_reconcile` uses, so `bind_and_spawn`'s boot
    /// task is no longer a second walker racing this worker for `Store`'s
    /// mutex outside any fairness scheme (see the module doc's "Fairness"
    /// section) — it is now just another producer of this one queue.
    /// `async`, not `blocking_send`: the only real caller is
    /// `bind_and_spawn` itself (already an async fn, never the watcher's
    /// `std::thread` drain loop that the `MirrorSink` methods above are
    /// written for), and this call is a cheap channel send, not real work —
    /// the actual walk happens inside [`worker`] once this message is
    /// dequeued.
    pub async fn enqueue_boot_walk(
        &self,
        repo_id: i64,
        repo_name: String,
        repo_root: PathBuf,
        occurrences_enabled: bool,
        is_rails: bool,
    ) {
        self.activity.mark_busy(&repo_name);
        let _ = self
            .slow_tx
            .send(SlowMsg::BootWalk {
                repo_id,
                repo_name,
                repo_root,
                occurrences_enabled,
                is_rails,
            })
            .await;
    }
}

/// Start the worker task and return the [`IndexSink`] handle plus the
/// shared [`RepoActivity`] registry `routes::repos` reads — `bind_and_spawn`
/// passes the sink to `mirror::MirrorWatcher::start` (and keeps its own
/// clone to drive [`IndexSink::enqueue_boot_walk`]) and lets the returned
/// `JoinHandle` run detached (a tokio task keeps running once spawned
/// regardless of whether its handle is held; the task's own exit condition
/// — every `IndexSink` clone dropped, closing both channels — only happens
/// at daemon shutdown, when the `MirrorWatcher` itself is dropped too).
/// `is_rails` (PRR-N3) is a per-repo-NAME map, resolved ONCE by the caller
/// (`lib.rs::bind_and_spawn`, via `frameworks::rails::detect_is_rails` +
/// `config::RailsLensSection::repo_enabled`) — a plain `HashMap` lookup per
/// message here, mirroring `repo_ids`'s own shape, deliberately NOT a
/// re-run of the (filesystem-touching) detection itself. See
/// `ingest::index_file`'s doc for why that detection must never happen
/// per-message: this worker drains ONE file-change event at a time, so a
/// `Gemfile`+`routes.rb` re-check on every keystroke-triggered save in an
/// active Rails repo would defeat the whole point of caching it.
/// `file_index` and `symbol_index` (V77-P2) are the SAME per-boot instances
/// `AppState` shares — the worker warms them for a repo right after that
/// repo's boot-walk job finishes, mirroring what `lib.rs`'s old direct
/// boot task used to do inline (see [`finish_boot_job`]).
/// `secret_policy` is the configured policy: a path it denies is never
/// stored, and a row stored for one before it was denied is deleted.
#[allow(clippy::too_many_arguments)]
pub fn spawn(
    store: Arc<Store>,
    repo_ids: HashMap<String, i64>,
    bus: Arc<EventBus>,
    occurrences: crate::config::OccurrencesSection,
    is_rails: HashMap<String, bool>,
    comment_keywords: crate::comments::KeywordSet,
    file_index: Arc<crate::search::FileIndex>,
    symbol_index: Arc<crate::search::SymbolIndex>,
    // V77-P3 (Task 1) — `[indexer] walk_workers` (already `.max(1)`-coerced
    // by `config::IndexerSection::resolved_walk_workers`), bounding the
    // boot walk's per-chunk parallel extraction fan-out.
    walk_workers: usize,
    secret_policy: SecretPolicy,
) -> (IndexSink, Arc<RepoActivity>, tokio::task::JoinHandle<()>) {
    let (fast_tx, fast_rx) = mpsc::channel(QUEUE_CAPACITY);
    let (slow_tx, slow_rx) = mpsc::channel(SLOW_QUEUE_CAPACITY);
    let activity = RepoActivity::new();
    let sink = IndexSink {
        fast_tx,
        slow_tx,
        activity: activity.clone(),
    };
    let handle = tokio::spawn(worker(
        fast_rx,
        slow_rx,
        store,
        Arc::new(repo_ids),
        bus,
        Arc::new(occurrences),
        Arc::new(is_rails),
        Arc::new(comment_keywords),
        file_index,
        symbol_index,
        activity.clone(),
        walk_workers,
        Arc::new(secret_policy),
    ));
    (sink, activity, handle)
}

/// One repo-relative path/oid pair operated on by a [`ReconcileJob`] chunk
/// — `Changed` re-reads and re-indexes (subject to the fs-mtime fast path,
/// V77-P1), `Removed` deletes.
enum ReconcileOp {
    Changed(PathBuf),
    Removed(PathBuf),
}

/// A `FullReconcile` message being processed a bounded chunk at a time
/// (V77-P2, task 1). `fingerprints` is fetched ONCE when the job starts
/// (`start_reconcile_job`) — the same "one query for the whole repo" shape
/// V77-P1 already established for this path — and shared (via `Arc`, cheap
/// to clone per chunk) across every chunk rather than re-queried.
struct ReconcileJob {
    repo: RepoRef,
    repo_id: i64,
    fingerprints: Arc<HashMap<String, FileRow>>,
    ops: VecDeque<ReconcileOp>,
    occurrences_enabled: bool,
    is_rails: bool,
    secret_policy: Arc<SecretPolicy>,
}

/// A boot HEAD-tree walk (V77-P2, task 1 — formerly `lib.rs`'s direct,
/// unqueued `initial_index_one` call) being processed a bounded chunk at a
/// time. `entries` is the flattened `(path, oid)` list from
/// `ingest::list_tree_files`, fetched ONCE when the job starts
/// (`start_boot_job`) — tree-object reads only, no blob content, the same
/// cheap read the old unchunked `walk_dir` always did before ever deciding
/// whether to read a blob. `stats` accumulates across chunks
/// (`WalkStats::merge`) so the final "kb-code initial index complete" log
/// line stays byte-identical in shape to the old single-pass total.
/// `derived_preload` (V77-P3, Task 0) is the same "one query, not one per
/// file" preload `fingerprints` already is, for the derived-status half of
/// the fast-path check — see `ingest::DerivedPreload`'s doc. `walk_workers`
/// (V77-P3, Task 1) bounds `step_boot_job`'s per-chunk parallel extraction
/// fan-out.
struct BootJob {
    repo_id: i64,
    repo_name: String,
    repo_root: PathBuf,
    occurrences_enabled: bool,
    is_rails: bool,
    fingerprints: Arc<HashMap<String, (String, String)>>,
    derived_preload: Arc<ingest::DerivedPreload>,
    entries: VecDeque<(String, String)>,
    stats: ingest::WalkStats,
    walk_workers: usize,
}

/// One slow-lane job in progress — see [`ReconcileJob`]/[`BootJob`].
enum SlowJob {
    Reconcile(ReconcileJob),
    Boot(BootJob),
}

impl SlowJob {
    fn repo_name(&self) -> &str {
        match self {
            SlowJob::Reconcile(j) => &j.repo.name,
            SlowJob::Boot(j) => &j.repo_name,
        }
    }
}

/// The worker loop (V77-P2 rewrite — see the module doc's "Fairness"
/// section for the scheduling contract this implements). Real work
/// (fs/ODB reads, tree-sitter parsing, sqlite writes) always runs via
/// `spawn_blocking`, never inline on this task's own async worker thread —
/// see the pre-V77-P2 module doc note this carries forward: a single slow
/// chunk can still be a couple hundred files, and processing that with no
/// `.await` point in between would starve every OTHER task sharing this
/// runtime's worker threads, HTTP request handling included.
#[allow(clippy::too_many_arguments)]
async fn worker(
    mut fast_rx: mpsc::Receiver<FastMsg>,
    mut slow_rx: mpsc::Receiver<SlowMsg>,
    store: Arc<Store>,
    repo_ids: Arc<HashMap<String, i64>>,
    bus: Arc<EventBus>,
    occurrences: Arc<crate::config::OccurrencesSection>,
    is_rails: Arc<HashMap<String, bool>>,
    // V72-J1 — `[comments] keywords`, resolved ONCE at boot (same
    // no-live-reload posture as `[occurrences]`/`[scopes]`) and threaded to
    // every `index_file` call this worker makes, so the annotation
    // vocabulary can never differ between the boot walk and a later
    // watcher event.
    comment_keywords: Arc<crate::comments::KeywordSet>,
    file_index: Arc<crate::search::FileIndex>,
    symbol_index: Arc<crate::search::SymbolIndex>,
    activity: Arc<RepoActivity>,
    // V77-P3 (Task 1) — `[indexer] walk_workers`, resolved ONCE at boot
    // (same no-live-reload posture as `comment_keywords`/`occurrences`) and
    // threaded to every `BootJob` this worker starts.
    walk_workers: usize,
    secret_policy: Arc<SecretPolicy>,
) {
    let mut processed_total: u64 = 0;
    let mut window = ProgressWindow::new();
    let mut current_job: Option<SlowJob> = None;
    let mut fast_closed = false;
    let mut slow_closed = false;

    loop {
        // 1. Drain up to FAST_BURST_LIMIT fast-lane messages, or until the
        //    lane is momentarily empty — see the module doc's "Fairness"
        //    section.
        for _ in 0..FAST_BURST_LIMIT {
            match fast_rx.try_recv() {
                Ok(msg) => {
                    let queue_len = fast_rx.len();
                    let started = Instant::now();
                    process_fast(
                        msg,
                        &store,
                        &repo_ids,
                        &bus,
                        &occurrences,
                        &is_rails,
                        &comment_keywords,
                        &secret_policy,
                    )
                    .await;
                    processed_total += 1;
                    window.record(queue_len, started.elapsed());
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    fast_closed = true;
                    break;
                }
            }
        }

        // 2. If there's no active slow job, try to pick one up
        //    (non-blocking — an empty slow lane must never stall the fast
        //    lane's own next burst).
        if current_job.is_none() {
            match slow_rx.try_recv() {
                Ok(SlowMsg::FullReconcile {
                    repo,
                    changed,
                    removed,
                }) => {
                    current_job = Some(SlowJob::Reconcile(
                        start_reconcile_job(
                            &store,
                            &repo_ids,
                            &occurrences,
                            &is_rails,
                            &secret_policy,
                            repo,
                            changed,
                            removed,
                        )
                        .await,
                    ));
                }
                Ok(SlowMsg::BootWalk {
                    repo_id,
                    repo_name,
                    repo_root,
                    occurrences_enabled,
                    is_rails: is_rails_flag,
                }) => {
                    match start_boot_job(
                        &store,
                        repo_id,
                        repo_name.clone(),
                        repo_root,
                        occurrences_enabled,
                        is_rails_flag,
                        walk_workers,
                        &secret_policy,
                    )
                    .await
                    {
                        Some(job) => current_job = Some(SlowJob::Boot(job)),
                        None => activity.mark_drained(&repo_name),
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => slow_closed = true,
            }
            if current_job.is_some() {
                // A job picked up here gets its FIRST chunk only after the
                // next iteration's fast drain: a paired `head_moved` that
                // landed in the fast lane between step 1 and this pick-up
                // must still be observed before the reconcile's first
                // `mirror.updated` chunk — the ordering the module doc's
                // "Fairness" section promises for first AND continuation
                // chunks alike.
                continue;
            }
        }

        // 3. If a slow job is active, give it exactly one chunk this
        //    iteration — always attempted, regardless of how much fast-lane
        //    traffic step 1 just drained (the livelock guard).
        if let Some(job) = current_job.as_mut() {
            let started = Instant::now();
            let done = step_slow_job(job, &store, &bus, &comment_keywords).await;
            processed_total += 1;
            window.record(fast_rx.len(), started.elapsed());
            if done {
                let job = current_job.take().expect("just matched Some");
                let repo_name = job.repo_name().to_string();
                match job {
                    SlowJob::Reconcile(_) => {}
                    SlowJob::Boot(job) => {
                        finish_boot_job(job, &store, &file_index, &symbol_index).await
                    }
                }
                activity.mark_drained(&repo_name);
            }
        } else if !(fast_closed && slow_closed) {
            // Nothing to do right now — block on whichever lane produces
            // something next, rather than spinning.
            tokio::select! {
                biased;
                msg = fast_rx.recv(), if !fast_closed => match msg {
                    Some(msg) => {
                        let queue_len = fast_rx.len();
                        let started = Instant::now();
                        process_fast(msg, &store, &repo_ids, &bus, &occurrences, &is_rails, &comment_keywords, &secret_policy).await;
                        processed_total += 1;
                        window.record(queue_len, started.elapsed());
                    }
                    None => fast_closed = true,
                },
                msg = slow_rx.recv(), if !slow_closed => match msg {
                    Some(SlowMsg::FullReconcile { repo, changed, removed }) => {
                        current_job = Some(SlowJob::Reconcile(
                            start_reconcile_job(&store, &repo_ids, &occurrences, &is_rails, &secret_policy, repo, changed, removed).await,
                        ));
                    }
                    Some(SlowMsg::BootWalk { repo_id, repo_name, repo_root, occurrences_enabled, is_rails: is_rails_flag }) => {
                        match start_boot_job(&store, repo_id, repo_name.clone(), repo_root, occurrences_enabled, is_rails_flag, walk_workers, &secret_policy).await {
                            Some(job) => current_job = Some(SlowJob::Boot(job)),
                            None => activity.mark_drained(&repo_name),
                        }
                    }
                    None => slow_closed = true,
                },
            }
        } else {
            break;
        }

        if window.due() {
            tracing::info!(
                processed_total,
                window_messages = window.messages,
                queue_high_water = window.queue_high_water,
                queue_capacity = QUEUE_CAPACITY,
                window_max_ms = window.max.as_secs_f64() * 1000.0,
                window_avg_ms = window.avg_ms(),
                "kb-code sink worker: progress summary",
            );
            window = ProgressWindow::new();
        }
    }
    tracing::info!(
        "kb-code index sink worker exiting (every IndexSink clone dropped — normal at shutdown; \
         see the module doc's Shutdown-contract section for why queued work isn't drained here)"
    );
}

/// Process exactly one [`FastMsg`] via `spawn_blocking` — unchanged
/// per-message dispatch shape from the pre-V77-P2 worker, just scoped to
/// the fast lane's three variants.
#[allow(clippy::too_many_arguments)]
async fn process_fast(
    msg: FastMsg,
    store: &Arc<Store>,
    repo_ids: &Arc<HashMap<String, i64>>,
    bus: &Arc<EventBus>,
    occurrences: &Arc<crate::config::OccurrencesSection>,
    is_rails: &Arc<HashMap<String, bool>>,
    comment_keywords: &Arc<crate::comments::KeywordSet>,
    secret_policy: &Arc<SecretPolicy>,
) {
    let store = store.clone();
    let repo_ids = repo_ids.clone();
    let bus = bus.clone();
    let occurrences = occurrences.clone();
    let is_rails = is_rails.clone();
    let comment_keywords = comment_keywords.clone();
    let secret_policy = secret_policy.clone();
    let outcome = crate::exec::spawn_blocking(move || match msg {
        FastMsg::Upsert { repo, path } => {
            let occurrences_enabled = occurrences.repo_enabled(&repo.name);
            let is_rails_flag = is_rails.get(&repo.name).copied().unwrap_or(false);
            handle_upsert(
                &store,
                &repo_ids,
                &bus,
                &repo,
                &path,
                occurrences_enabled,
                is_rails_flag,
                &comment_keywords,
                &secret_policy,
            )
        }
        FastMsg::Remove { repo, path } => {
            handle_remove(&store, &repo_ids, &bus, &repo, &path, &secret_policy)
        }
        FastMsg::RemoveSkipped { repo, paths } => {
            for path in &paths {
                if has_rows(&store, &repo_ids, &repo, path) {
                    handle_remove(&store, &repo_ids, &bus, &repo, path, &secret_policy);
                }
            }
        }
        FastMsg::HeadMoved { repo, old, new } => handle_head_moved(&bus, &repo, old, new),
    })
    .await;
    if let Err(e) = outcome {
        // Only a panic inside the closure (or a runtime shutdown race)
        // reaches here — every `handle_*` fn already logs its own errors
        // internally and never propagates a `Result`.
        tracing::warn!(error = %e, "kb-code sink worker: blocking task panicked");
    }
}

/// Give the active slow job exactly one chunk of work. Returns `true` once
/// the job has no more chunks left (the caller then runs any per-job
/// finish step and marks the repo drained in [`RepoActivity`]).
async fn step_slow_job(
    job: &mut SlowJob,
    store: &Arc<Store>,
    bus: &Arc<EventBus>,
    comment_keywords: &Arc<crate::comments::KeywordSet>,
) -> bool {
    let done = match job {
        SlowJob::Reconcile(job) => step_reconcile_job(job, store, bus, comment_keywords).await,
        SlowJob::Boot(job) => step_boot_job(job, store, bus, comment_keywords).await,
    };
    let delay = test_chunk_delay();
    if !delay.is_zero() {
        tokio::time::sleep(delay).await;
    }
    done
}

/// V77-P2 (task 4) test hook — an artificial per-chunk delay, off by
/// default (`Duration::ZERO` unless `KB_CODE_TEST_CHUNK_DELAY_MS` is set to
/// a non-zero, valid `u64`). Exists SOLELY so `tests/boot_e2e`'s
/// `catching_up_is_true_during_the_boot_walk_and_settles_once_drained` (an
/// EXTERNAL integration-test binary — it links this crate as an ordinary
/// dependency, so it cannot reach a `#[cfg(test)]`-gated knob defined
/// inside this crate's own unit-test module) can force the boot walk to
/// take a controlled, host-speed-INDEPENDENT amount of wall time, rather
/// than relying solely on a large fixture file count to "buy enough time"
/// to observe the mid-walk `catching_up: true` state — which flaked hard
/// on a heavily contended shared dev box (measured: real per-file
/// throughput fell from an expected high rate to low single digits/s under
/// concurrent sibling builds fighting for the same disk, blowing even a
/// multi-minute deadline for a several-thousand-file fixture). An env var
/// (rather than a new `spawn` parameter or Cargo feature) is the cheapest
/// way to cross that crate boundary — it needs no threading through
/// `spawn`'s already-long parameter list and every real deployment simply
/// never sets it, so this is a pure no-op (`Duration::ZERO`, one cheap
/// `std::env::var` lookup per chunk) outside that one test. Read fresh
/// per chunk rather than cached once at `spawn` time — the value never
/// changes mid-process in practice (only ever set once, before a test's
/// `boot_with_repo` call), so the repeated lookup costs nothing that
/// matters and avoids adding a field purely for a test's benefit.
fn test_chunk_delay() -> Duration {
    std::env::var("KB_CODE_TEST_CHUNK_DELAY_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .map(Duration::from_millis)
        .unwrap_or_default()
}

/// Resolve `repo_id`/`occurrences_enabled`/`is_rails` for `repo` exactly as
/// the pre-V77-P2 `worker`'s own `match msg` arm did, then fetch the
/// whole-repo fingerprint map ONCE (V77-P1's own "one query, not one per
/// file" shape) and build the chunked job state for one `FullReconcile`
/// message. An unregistered repo (a race against a config change between
/// boot and this message's send — the pre-V77-P2 code's own edge case)
/// yields a job with an EMPTY op queue rather than one that would try to
/// write under a bogus id: `step_reconcile_job` sees zero ops and reports
/// the job done on its very first (only) step.
#[allow(clippy::too_many_arguments)]
async fn start_reconcile_job(
    store: &Arc<Store>,
    repo_ids: &Arc<HashMap<String, i64>>,
    occurrences: &Arc<crate::config::OccurrencesSection>,
    is_rails: &Arc<HashMap<String, bool>>,
    secret_policy: &Arc<SecretPolicy>,
    repo: RepoRef,
    changed: Vec<PathBuf>,
    removed: Vec<PathBuf>,
) -> ReconcileJob {
    let occurrences_enabled = occurrences.repo_enabled(&repo.name);
    let is_rails_flag = is_rails.get(&repo.name).copied().unwrap_or(false);
    let Some(&repo_id) = repo_ids.get(&repo.name) else {
        tracing::warn!(
            repo = %repo.name,
            "kb-code sink: reconcile for an unregistered repo — skipping",
        );
        return ReconcileJob {
            repo,
            repo_id: -1,
            fingerprints: Arc::new(HashMap::new()),
            ops: VecDeque::new(),
            occurrences_enabled,
            is_rails: is_rails_flag,
            secret_policy: secret_policy.clone(),
        };
    };

    let store2 = store.clone();
    let fingerprints: HashMap<String, FileRow> = crate::exec::spawn_blocking(move || {
        store2
            .list_files(repo_id)
            .map(|rows| rows.into_iter().map(|f| (f.path.clone(), f)).collect())
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default();

    let mut ops = VecDeque::with_capacity(changed.len() + removed.len());
    ops.extend(changed.into_iter().map(ReconcileOp::Changed));
    ops.extend(removed.into_iter().map(ReconcileOp::Removed));

    ReconcileJob {
        repo,
        repo_id,
        fingerprints: Arc::new(fingerprints),
        ops,
        occurrences_enabled,
        is_rails: is_rails_flag,
        secret_policy: secret_policy.clone(),
    }
}

/// One chunk of a [`ReconcileJob`]. Returns `true` once `ops` is empty.
async fn step_reconcile_job(
    job: &mut ReconcileJob,
    store: &Arc<Store>,
    bus: &Arc<EventBus>,
    comment_keywords: &Arc<crate::comments::KeywordSet>,
) -> bool {
    let take = job.ops.len().min(RECONCILE_CHUNK_SIZE);
    let chunk: Vec<ReconcileOp> = job.ops.drain(..take).collect();
    if chunk.is_empty() {
        return true;
    }
    let repo = job.repo.clone();
    let repo_id = job.repo_id;
    let fingerprints = job.fingerprints.clone();
    let occurrences_enabled = job.occurrences_enabled;
    let is_rails = job.is_rails;
    let store2 = store.clone();
    let comment_keywords2 = comment_keywords.clone();
    let secret_policy = job.secret_policy.clone();
    let touched = crate::exec::spawn_blocking(move || {
        let gate = ReadGate::new(&repo.root, &secret_policy);
        let mut touched = Vec::new();
        for op in chunk {
            match op {
                ReconcileOp::Changed(rel) => reconcile_one_changed(
                    &store2,
                    &repo,
                    repo_id,
                    &rel,
                    &gate,
                    &fingerprints,
                    occurrences_enabled,
                    is_rails,
                    &comment_keywords2,
                    &mut touched,
                ),
                ReconcileOp::Removed(rel) => {
                    reconcile_one_removed(&store2, &repo, repo_id, &rel, &gate, &mut touched)
                }
            }
        }
        touched
    })
    .await
    .unwrap_or_default();
    if !touched.is_empty() {
        emit_mirror_updated(bus, &job.repo.name, &touched);
    }
    job.ops.is_empty()
}

/// List the repo's tracked files ONCE (tree-object reads only — no blob
/// content, V77-P2) and build the chunked boot-walk job state. `None` on
/// any failure to open the repo or list its tree (an unborn HEAD, a
/// vanished repo root, …) — logged, matching the old direct boot task's
/// blanket "log and skip this repo" posture.
///
/// Rows the index should not hold are deleted here, before the walk: one
/// under a path the policy denies, one under a path `HEAD` holds as a
/// symbolic link, and one of a file that is neither in `HEAD` nor in the work
/// tree as git sees it. The last kind is build output indexed before it was
/// ignored, or by a version that did not ask git, and files deleted while the
/// daemon was down. Nothing else would ever remove them: no event comes for a
/// file that does not change. They go in small transactions, because the store
/// has one connection.
#[allow(clippy::too_many_arguments)]
async fn start_boot_job(
    store: &Arc<Store>,
    repo_id: i64,
    repo_name: String,
    repo_root: PathBuf,
    occurrences_enabled: bool,
    is_rails: bool,
    walk_workers: usize,
    secret_policy: &Arc<SecretPolicy>,
) -> Option<BootJob> {
    let store2 = store.clone();
    let repo_root2 = repo_root.clone();
    let secret_policy = secret_policy.clone();
    let outcome = crate::exec::spawn_blocking(move || -> ingest::Result<_> {
        // Before anything that can fail on the repository's own state: a
        // repo with no `HEAD` yet can still have stored rows to drop.
        let mut fingerprints: HashMap<String, (String, String)> = HashMap::new();
        for f in store2.list_files(repo_id)? {
            if secret_policy.matched(&f.path).is_some() {
                store2.delete_file(repo_id, &f.path)?;
            } else {
                fingerprints.insert(f.path, (f.blob_hash, f.lang));
            }
        }
        let git_repo = GitRepo::open(&repo_root2)?;
        // V77-P3 (Task 0) — the derived-status preload alongside the
        // fingerprint map: one MORE query, not one per file. See
        // `ingest::DerivedPreload`'s doc.
        let derived_preload =
            ingest::DerivedPreload::from_rows(store2.derived_status_for_current_salts()?);
        let tree = ingest::list_tree_files(&git_repo, "HEAD", "", &secret_policy)?;
        for path in &tree.symlinks {
            if fingerprints.remove(path).is_some() {
                store2.delete_file(repo_id, path)?;
            }
        }
        // Empty when git could not list them, and then nothing is known. A
        // directory without a `.git` gets the answer of a repository around it:
        // it lost its own, or it is configured as a part of that repository.
        // The two look the same here, so the second is not swept either.
        let listed = match repo_root2.join(".git").symlink_metadata() {
            Ok(_) => crate::mirror::working_tree_files(&repo_root2),
            Err(_) => Vec::new(),
        };
        if !listed.is_empty() {
            let here: HashSet<&str> = tree
                .files
                .iter()
                .map(|(path, _)| path.as_str())
                .chain(listed.iter().filter_map(|path| path.to_str()))
                .collect();
            let strays: Vec<String> = fingerprints
                .extract_if(|path, _| !here.contains(path.as_str()))
                .map(|(path, _)| path)
                .collect();
            if !strays.is_empty() {
                tracing::info!(
                    repo_id,
                    files = strays.len(),
                    "kb-code sink: dropping rows of files that are ignored or gone",
                );
                for step in strays.chunks(RECONCILE_CHUNK_SIZE) {
                    store2.delete_files(repo_id, step)?;
                }
            }
        }
        Ok((fingerprints, derived_preload, tree.files))
    })
    .await;

    match outcome {
        Ok(Ok((fingerprints, derived_preload, entries))) => Some(BootJob {
            repo_id,
            repo_name,
            repo_root,
            occurrences_enabled,
            is_rails,
            fingerprints: Arc::new(fingerprints),
            derived_preload: Arc::new(derived_preload),
            entries: entries.into(),
            stats: ingest::WalkStats::default(),
            walk_workers,
        }),
        Ok(Err(e)) => {
            tracing::warn!(
                repo = %repo_name, error = %e,
                "kb-code sink: boot walk failed to start — skipping",
            );
            None
        }
        Err(e) => {
            tracing::warn!(
                repo = %repo_name, error = %e,
                "kb-code sink: boot walk start task panicked",
            );
            None
        }
    }
}

/// V77-P3 (Task 1) — sequential, store-free triage of one [`step_boot_job`]
/// chunk's `(path, oid)` list into two buckets. No I/O: only the
/// whole-repo fingerprint map (already resident on `BootJob`) and a fresh,
/// CHUNK-scoped claim set — the claim only needs to live for one chunk
/// because a chunk's single writer always finishes applying it (primaries
/// THEN the fast bucket, see below) before the next chunk's plan is built;
/// a duplicate blob spanning two DIFFERENT chunks is instead caught by the
/// ordinary LIVE `Store::is_derived` read inside `index_one_tree_file`/
/// `extract_pure`, since by then the earlier chunk's write has already
/// landed.
///
/// - `fast` — every file whose oid still matches its stored fingerprint (a
///   CANDIDATE for the Task-0 skip; [`index_one_tree_file`] makes the final
///   call once it actually runs, since only it — with the store in hand —
///   knows whether both derived families are still marked) PLUS every file
///   whose blob_hash duplicates an EARLIER `primary` entry within this same
///   chunk. Both cases are handled by the ordinary sequential
///   `index_one_tree_file`, applied AFTER every primary in `step_boot_job`,
///   so a duplicate's own `is_derived` check always observes its primary's
///   write already landed — this is what closes the is_derived TOCTOU a
///   naive "just run every file in `walk_workers` parallel tasks" scheme
///   would reopen.
/// - `primary` — the first, not-yet-claimed occurrence of a blob that
///   actually changed (or is new) in this chunk — dispatched to
///   `ingest::extract_pure` in parallel by the caller.
fn plan_boot_chunk(
    chunk: &[(String, String)],
    fingerprints: &HashMap<String, (String, String)>,
) -> BootChunkPlan {
    let mut claimed: HashSet<String> = HashSet::new();
    let mut fast = Vec::new();
    let mut primary = Vec::new();
    for (path, oid) in chunk {
        let unchanged = fingerprints
            .get(path)
            .is_some_and(|(prev_hash, _)| prev_hash == oid);
        // A fingerprint-unchanged file AND a within-chunk duplicate blob
        // both land in `fast` (for different reasons, spelled out in this
        // fn's own doc) — `claimed.insert` must not run at all for an
        // `unchanged` file (it never touches the claim set), which is
        // exactly what short-circuiting `||` gives for free.
        if unchanged || !claimed.insert(oid.clone()) {
            fast.push((path.clone(), oid.clone()));
        } else {
            primary.push((path.clone(), oid.clone()));
        }
    }
    (fast, primary)
}

/// `(fast, primary)` — see [`plan_boot_chunk`]'s own doc.
type BootChunkPlan = (Vec<(String, String)>, Vec<(String, String)>);

/// One parallel-extraction group's result: `(path, oid, extraction)`, with
/// `extraction` `None` on a per-file failure (logged at the call site,
/// dropped rather than failing the whole chunk).
type ExtractGroupResult = Vec<(String, String, Option<ingest::PureExtraction>)>;

/// One chunk of a [`BootJob`]. Returns `true` once `entries` is empty.
///
/// V77-P3 (Task 1) — the chunk's PURE per-blob work (read + parse/extract +
/// highlight, `ingest::extract_pure`) is fanned out across `walk_workers`
/// bounded blocking tasks (`crate::fanout::buffered_join`, invariant #28's
/// submission-order-preserving ethos — though order doesn't matter for
/// correctness here, only boundedness does); the Store WRITES for the
/// whole chunk still happen from ONE final blocking call, applying every
/// `primary` result FIRST and the `fast` bucket (see
/// [`plan_boot_chunk`]'s doc) second, so `Store`'s single connection never
/// sees two writers and a within-chunk duplicate blob is never parsed
/// twice.
async fn step_boot_job(
    job: &mut BootJob,
    store: &Arc<Store>,
    bus: &Arc<EventBus>,
    comment_keywords: &Arc<crate::comments::KeywordSet>,
) -> bool {
    let take = job.entries.len().min(RECONCILE_CHUNK_SIZE);
    let chunk: Vec<(String, String)> = job.entries.drain(..take).collect();
    if chunk.is_empty() {
        return true;
    }
    let (fast, primary) = plan_boot_chunk(&chunk, &job.fingerprints);

    let repo_root = job.repo_root.clone();
    let repo_id = job.repo_id;
    let occurrences_enabled = job.occurrences_enabled;
    let is_rails = job.is_rails;
    let repo_name = job.repo_name.clone();

    // V77-P3 (Task 1) — the parallel extraction fan-out: split `primary`
    // into `walk_workers` roughly-equal groups (one `GitRepo::open` per
    // GROUP, not per file — "cheap to reopen", `GitRepo::open`'s own doc)
    // and run each group's `extract_pure` calls sequentially WITHIN the
    // group, concurrently ACROSS groups. A per-file failure is logged and
    // dropped (matching the pre-P3 per-file `Err` handling below) rather
    // than failing the whole chunk.
    let n_workers = job.walk_workers.max(1).min(primary.len().max(1));
    let group_size = primary.len().div_ceil(n_workers).max(1);
    let futs: Vec<futures::future::BoxFuture<'_, ExtractGroupResult>> = primary
        .chunks(group_size)
        .map(|group| {
            let store = store.clone();
            let repo_root = repo_root.clone();
            let repo_name = repo_name.clone();
            let group: Vec<(String, String)> = group.to_vec();
            Box::pin(async move {
                crate::exec::spawn_blocking(move || {
                    let mut out = Vec::with_capacity(group.len());
                    match GitRepo::open(&repo_root) {
                        Ok(repo) => {
                            for (path, oid) in group {
                                match ingest::extract_pure(&store, &repo, "HEAD", &path, &oid) {
                                    Ok(extraction) => out.push((path, oid, Some(extraction))),
                                    Err(e) => {
                                        tracing::warn!(
                                            repo = %repo_name, path = %path, error = %e,
                                            "kb-code sink: boot walk parallel extract failed",
                                        );
                                        out.push((path, oid, None));
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            tracing::warn!(
                                repo = %repo_name, error = %e,
                                "kb-code sink: boot walk parallel extract failed to open repo",
                            );
                            for (path, oid) in group {
                                out.push((path, oid, None));
                            }
                        }
                    }
                    out
                })
                .await
                .unwrap_or_default()
            }) as futures::future::BoxFuture<'_, _>
        })
        .collect();
    let extracted: Vec<(String, String, ingest::PureExtraction)> =
        crate::fanout::buffered_join(futs, n_workers)
            .await
            .into_iter()
            .flatten()
            .filter_map(|(path, oid, extraction)| extraction.map(|e| (path, oid, e)))
            .collect();

    // Single writer: apply every primary's ALREADY-COMPUTED extraction
    // first, then the fast/reuse bucket via the ordinary sequential path —
    // see `plan_boot_chunk`'s doc for why this ordering is what closes the
    // is_derived TOCTOU.
    let fingerprints = job.fingerprints.clone();
    let derived_preload = job.derived_preload.clone();
    let store2 = store.clone();
    let comment_keywords2 = comment_keywords.clone();
    let repo_name2 = job.repo_name.clone();
    let (touched, delta) = crate::exec::spawn_blocking(move || {
        let mut stats = ingest::WalkStats::default();
        let mut touched = Vec::new();

        for (path, oid, extraction) in extracted {
            match ingest::apply_precomputed_file(
                &store2,
                repo_id,
                &path,
                &oid,
                extraction,
                occurrences_enabled,
                is_rails,
                &comment_keywords2,
            ) {
                Ok(outcome) => {
                    stats.files += 1;
                    stats.symbols += outcome.symbol_count;
                    stats.record_highlight(outcome.highlight_cache);
                    if outcome.cache_hit {
                        stats.cache_hits += 1;
                    } else if lang::for_id(outcome.tier).is_some() {
                        stats.parsed += 1;
                    } else {
                        stats.skipped_tier += 1;
                    }
                    touched.push(path);
                }
                Err(e) => tracing::warn!(
                    repo = %repo_name2, path = %path, error = %e,
                    "kb-code sink: boot walk primary apply failed",
                ),
            }
        }

        match GitRepo::open(&repo_root) {
            Ok(repo) => {
                for (path, oid) in &fast {
                    match ingest::index_one_tree_file(
                        &store2,
                        &repo,
                        repo_id,
                        "HEAD",
                        path,
                        oid,
                        occurrences_enabled,
                        is_rails,
                        &mut stats,
                        &comment_keywords2,
                        &fingerprints,
                        &derived_preload,
                    ) {
                        Ok(true) => touched.push(path.clone()),
                        Ok(false) => {}
                        Err(e) => tracing::warn!(
                            repo = %repo_name2, path = %path, error = %e,
                            "kb-code sink: boot walk file failed",
                        ),
                    }
                }
            }
            Err(e) => tracing::warn!(
                repo = %repo_name2, error = %e,
                "kb-code sink: boot walk chunk failed to reopen the repo",
            ),
        }
        (touched, stats)
    })
    .await
    .unwrap_or_default();

    job.stats.merge(delta);
    if !touched.is_empty() {
        emit_mirror_updated(bus, &job.repo_name, &touched);
    }
    job.entries.is_empty()
}

/// Run once a [`BootJob`] has processed every chunk — mirrors what the old
/// direct boot task (`lib.rs`) used to do inline, right after its own
/// unchunked `ingest::index_repo_working_tree` call returned: rebuild
/// import edges (the walk's own W1.6 "second pass"), log the same
/// completion summary, and warm the shared `FileIndex` and `SymbolIndex` for
/// this repo.
/// `RepoActivity::mark_drained` is the caller's job, not this fn's — it
/// runs regardless of which `SlowJob` variant just finished (see
/// `worker`'s step 3).
async fn finish_boot_job(
    job: BootJob,
    store: &Arc<Store>,
    file_index: &Arc<crate::search::FileIndex>,
    symbol_index: &Arc<crate::search::SymbolIndex>,
) {
    let store2 = store.clone();
    let repo_id = job.repo_id;
    match crate::exec::spawn_blocking(move || {
        ingest::rebuild_import_edges_for_repo(&store2, repo_id)
    })
    .await
    {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::warn!(
            repo = %job.repo_name, error = %e,
            "kb-code: boot walk import-edge rebuild failed",
        ),
        Err(e) => tracing::warn!(
            repo = %job.repo_name, error = %e,
            "kb-code: boot walk import-edge rebuild task panicked",
        ),
    }
    tracing::info!(
        repo = %job.repo_name,
        files = job.stats.files,
        parsed = job.stats.parsed,
        cache_hits = job.stats.cache_hits,
        // V77-P3 (Task 0) — the boot fast path's own tally, previously
        // computed but never emitted here despite this module's doc
        // documenting it as part of this log line.
        skipped_unchanged = job.stats.skipped_unchanged,
        symbols = job.stats.symbols,
        // V72-H2b — the INDEPENDENT highlight gate's own tally, so the cost
        // of a `highlight_salt` bump is a number in the boot log rather
        // than an inference from wall clock.
        highlight_hits = job.stats.highlight_hits,
        highlight_misses = job.stats.highlight_misses,
        highlight_skipped = job.stats.highlight_skipped,
        "kb-code initial index complete",
    );
    let store3 = store.clone();
    let (file_index2, symbol_index2) = (file_index.clone(), symbol_index.clone());
    let repo_id2 = job.repo_id;
    let warm = move || {
        file_index2.warm(&store3, repo_id2)?;
        symbol_index2.warm(&store3, repo_id2)?;
        crate::search::remember_counts(&file_index2, &symbol_index2, &store3, repo_id2)
    };
    match crate::exec::spawn_blocking(warm).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::warn!(
            repo = %job.repo_name, error = %e,
            "kb-code: boot-time symbol cache warm failed",
        ),
        Err(e) => tracing::warn!(
            repo = %job.repo_name, error = %e,
            "kb-code: boot-time symbol cache warm task panicked",
        ),
    }
}

/// Repo-relative path as a forward-slash string — the `files.path` /
/// `mirror.updated` payload convention (matches W1.5's own tree-walk, which
/// always produces `/`-joined relative paths regardless of host OS).
fn relativize<'a>(repo: &RepoRef, abs: &'a Path) -> Option<std::borrow::Cow<'a, str>> {
    abs.strip_prefix(&repo.root).ok().map(|rel| {
        if cfg!(windows) {
            std::borrow::Cow::Owned(rel.to_string_lossy().replace('\\', "/"))
        } else {
            rel.to_string_lossy()
        }
    })
}

/// V77-P1 (E6) — the fs-read fast path shared by `handle_upsert` and
/// `reconcile_one_changed`. `row` is the stored fingerprint for this
/// exact path (from `Store::get_file`/`list_files`, both of which now
/// carry `mtime`); `meta` is a `fs::metadata` call the caller already made
/// (never a second stat — see each call site). `true` means "the content
/// is provably unchanged since the write that produced `row`; skip the
/// read+hash+`index_file` entirely."
///
/// `row.mtime == 0` ("unknown" — see `V0044__files_mtime.sql`) can never
/// match: every ODB tree-walk write (`Store::upsert_file`) leaves it at
/// that default, so a file only ever visited through the boot walk before
/// its first live-mirror touch correctly always takes the slow path here
/// once. `Store::is_derived_pair`'s own doc covers the residual TOCTOU
/// between this check succeeding and the caller acting on it.
fn fs_fingerprint_unchanged(store: &Store, row: &FileRow, meta: &std::fs::Metadata) -> bool {
    if row.mtime == 0 {
        return false;
    }
    let Some(mtime) = ingest::mtime_unix_secs(meta) else {
        return false;
    };
    if mtime != row.mtime || meta.len() != row.size {
        return false;
    }
    match crate::lang::for_id(&row.lang) {
        Some(info) => store
            .is_derived_pair(&row.blob_hash, info.symbol_salt, info.highlight_salt)
            .unwrap_or(false),
        // A TIER_* marker (no registered language) has nothing derived to
        // verify — the stored `files` row is already the honest answer.
        None => true,
    }
}

/// Drop the row stored for a path the index may no longer hold
/// ([`ReadGate::indexable`]). `true` when there was one, so a caller
/// announces a change only when something changed.
fn drop_unindexable(store: &Store, repo: &RepoRef, repo_id: i64, rel: &str) -> bool {
    let dropped = store.get_file(repo_id, rel).and_then(|row| match row {
        Some(_) => store.delete_file(repo_id, rel).map(|()| true),
        None => Ok(false),
    });
    match dropped {
        Ok(dropped) => dropped,
        Err(e) => {
            tracing::warn!(
                repo = %repo.name, path = %rel, error = %e,
                "kb-code sink: dropping an unindexable path's row failed",
            );
            false
        }
    }
}

/// Read the file at `abs` and store its row and derived data. `Ok(false)` when
/// the store refused it, which is logged here.
///
/// A file above the parse limit gets a row and nothing else, so it is hashed
/// without being read into memory.
#[allow(clippy::too_many_arguments)]
fn index_from_disk(
    store: &Store,
    repo: &RepoRef,
    repo_id: i64,
    rel: &str,
    abs: &Path,
    meta: Option<&std::fs::Metadata>,
    occurrences_enabled: bool,
    is_rails: bool,
    comment_keywords: &crate::comments::KeywordSet,
) -> std::io::Result<bool> {
    let mtime = meta.and_then(ingest::mtime_unix_secs).unwrap_or(0);
    let size = meta.map_or(0, std::fs::Metadata::len);
    let stored = if size > ingest::MAX_PARSE_BYTES {
        let blob_hash = ingest::git_blob_hash_of_file(abs, size)?;
        let tier = ingest::TIER_TOO_LARGE;
        store
            .upsert_file_with_mtime(repo_id, rel, &blob_hash, tier, size, mtime)
            .map_err(ingest::IngestError::from)
    } else {
        let bytes = std::fs::read(abs)?;
        ingest::index_file_with_mtime(
            store,
            repo_id,
            rel,
            &bytes,
            &ingest::git_blob_hash(&bytes),
            mtime,
            occurrences_enabled,
            is_rails,
            comment_keywords,
        )
        .map(|_| ())
    };
    if let Err(e) = &stored {
        tracing::warn!(repo = %repo.name, path = %rel, error = %e, "kb-code sink: indexing a file failed");
    }
    Ok(stored.is_ok())
}

#[allow(clippy::too_many_arguments)]
fn handle_upsert(
    store: &Store,
    repo_ids: &HashMap<String, i64>,
    bus: &EventBus,
    repo: &RepoRef,
    abs_path: &Path,
    occurrences_enabled: bool,
    is_rails: bool,
    comment_keywords: &crate::comments::KeywordSet,
    secret_policy: &SecretPolicy,
) {
    let Some(&repo_id) = repo_ids.get(&repo.name) else {
        tracing::warn!(repo = %repo.name, "kb-code sink: upsert for an unregistered repo — skipping");
        return;
    };
    let Some(rel) = relativize(repo, abs_path) else {
        tracing::warn!(
            repo = %repo.name, path = %abs_path.display(),
            "kb-code sink: upsert path is not under the repo root — skipping",
        );
        return;
    };

    // Every `std::fs` call below follows links, and the watcher reports
    // events inside a linked directory under the link's own name, so the
    // whole path is checked and not only its last component.
    if !ReadGate::new(&repo.root, secret_policy).indexable(&rel) {
        if drop_unindexable(store, repo, repo_id, &rel) {
            emit_mirror_updated(bus, &repo.name, std::slice::from_ref(&rel.to_string()));
        }
        return;
    }

    // V77-P1 — stat BEFORE read, once. On a fingerprint match this avoids
    // the read+hash entirely; on a miss (or no prior row) the SAME
    // metadata's mtime is reused below when writing the fresh fingerprint,
    // so this is never a second syscall for one upsert.
    let meta = std::fs::metadata(abs_path).ok();
    if let Some(meta) = &meta {
        if let Ok(Some(row)) = store.get_file(repo_id, &rel) {
            if fs_fingerprint_unchanged(store, &row, meta) {
                tracing::debug!(
                    repo = %repo.name, path = %rel,
                    "kb-code sink: upsert fingerprint unchanged — skipping read+hash",
                );
                return;
            }
        }
    }

    match index_from_disk(
        store,
        repo,
        repo_id,
        &rel,
        abs_path,
        meta.as_ref(),
        occurrences_enabled,
        is_rails,
        comment_keywords,
    ) {
        Ok(true) => emit_mirror_updated(bus, &repo.name, std::slice::from_ref(&rel.to_string())),
        Ok(false) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // Raced: gone again by the time the worker got to it (e.g. a
            // rapid create-then-delete split across two debounce flushes).
            // A subsequent remove_path/reconcile will clean up the store;
            // nothing to do here.
            tracing::debug!(
                repo = %repo.name, path = %rel,
                "kb-code sink: upsert path vanished before read — skipping",
            );
        }
        Err(e) => {
            tracing::warn!(repo = %repo.name, path = %rel, error = %e, "kb-code sink: read failed");
        }
    }
}

/// The disk no longer has a file of this repo at `rel`.
fn is_stale(repo: &RepoRef, gate: &ReadGate<'_>, rel: &str) -> bool {
    is_gone(&repo.root.join(rel)) || !gate.indexable(rel)
}

/// The stored paths below `rel` that are stale. A removed directory is one
/// event for all it held, and it may be back with other files by now.
fn stale_below(
    store: &Store,
    repo: &RepoRef,
    repo_id: i64,
    rel: &str,
    gate: &ReadGate<'_>,
) -> Vec<String> {
    let mut paths = store.paths_below(repo_id, rel).unwrap_or_else(|e| {
        tracing::warn!(repo = %repo.name, path = %rel, error = %e, "kb-code sink: paths_below failed");
        Vec::new()
    });
    paths.retain(|path| is_stale(repo, gate, path));
    paths
}

/// Is anything stored at `abs_path` or below it?
fn has_rows(
    store: &Store,
    repo_ids: &HashMap<String, i64>,
    repo: &RepoRef,
    abs_path: &Path,
) -> bool {
    let (Some(&repo_id), Some(rel)) = (repo_ids.get(&repo.name), relativize(repo, abs_path)) else {
        return false;
    };
    store.get_file(repo_id, &rel).is_ok_and(|row| row.is_some())
        || store
            .paths_below(repo_id, &rel)
            .is_ok_and(|paths| !paths.is_empty())
}

fn handle_remove(
    store: &Store,
    repo_ids: &HashMap<String, i64>,
    bus: &EventBus,
    repo: &RepoRef,
    abs_path: &Path,
    secret_policy: &SecretPolicy,
) {
    let Some(&repo_id) = repo_ids.get(&repo.name) else {
        tracing::warn!(repo = %repo.name, "kb-code sink: remove for an unregistered repo — skipping");
        return;
    };
    let Some(rel) = relativize(repo, abs_path) else {
        tracing::warn!(
            repo = %repo.name, path = %abs_path.display(),
            "kb-code sink: remove path is not under the repo root — skipping",
        );
        return;
    };
    let gate = ReadGate::new(&repo.root, secret_policy);
    let mut gone = stale_below(store, repo, repo_id, &rel, &gate);
    if is_stale(repo, &gate, &rel) {
        gone.push(rel.to_string());
    }
    if gone.is_empty() {
        return;
    }
    if let Err(e) = store.delete_files(repo_id, &gone) {
        tracing::warn!(repo = %repo.name, path = %rel, error = %e, "kb-code sink: delete_files failed");
        return;
    }
    emit_mirror_updated(bus, &repo.name, &gone);
}

fn handle_head_moved(
    bus: &EventBus,
    repo: &RepoRef,
    old: Option<gix::ObjectId>,
    new: gix::ObjectId,
) {
    bus.emit(
        "repo.head_moved",
        serde_json::json!({
            "repo": repo.name,
            "old": old.map(|o| o.to_string()),
            "new": new.to_string(),
        }),
    );
}

/// One `Changed` op from a [`ReconcileJob`] chunk — extracted from the
/// pre-V77-P2 `handle_full_reconcile`'s per-path loop body, unchanged in
/// substance, so it can run per-chunk instead of over the whole
/// `changed` set in one pass.
#[allow(clippy::too_many_arguments)]
fn reconcile_one_changed(
    store: &Store,
    repo: &RepoRef,
    repo_id: i64,
    rel: &Path,
    gate: &ReadGate<'_>,
    fingerprints: &HashMap<String, FileRow>,
    occurrences_enabled: bool,
    is_rails: bool,
    comment_keywords: &crate::comments::KeywordSet,
    touched: &mut Vec<String>,
) {
    let rel_str = rel.to_string_lossy().to_string();
    if !gate.indexable(&rel_str) {
        if drop_unindexable(store, repo, repo_id, &rel_str) {
            touched.push(rel_str);
        }
        return;
    }
    let abs = repo.root.join(rel);

    // Stat BEFORE read, once — reused below for the write's mtime on a
    // miss, exactly as `handle_upsert` does.
    let meta = std::fs::metadata(&abs).ok();
    if let (Some(row), Some(meta)) = (fingerprints.get(&rel_str), meta.as_ref()) {
        if fs_fingerprint_unchanged(store, row, meta) {
            return;
        }
    }

    match index_from_disk(
        store,
        repo,
        repo_id,
        &rel_str,
        &abs,
        meta.as_ref(),
        occurrences_enabled,
        is_rails,
        comment_keywords,
    ) {
        Ok(true) => touched.push(rel_str),
        Ok(false) => {}
        Err(e) => {
            // git reported this path as changed but it isn't readable
            // right now — a rapid follow-up delete, or a path kind ingest
            // doesn't read as file content (a submodule gitlink, reported
            // as its own leaf path per the mirror module's doc, has
            // nothing to read). Not worth surfacing loudly.
            tracing::debug!(
                repo = %repo.name, path = %rel_str, error = %e,
                "kb-code sink: reconcile changed-path read failed — skipping",
            );
        }
    }
}

/// One `Removed` op from a [`ReconcileJob`] chunk — extracted from the
/// pre-V77-P2 `handle_full_reconcile`'s per-path loop body. `rel` can be a
/// directory that was removed during a git operation.
fn reconcile_one_removed(
    store: &Store,
    repo: &RepoRef,
    repo_id: i64,
    rel: &Path,
    gate: &ReadGate<'_>,
    touched: &mut Vec<String>,
) {
    let rel_str = rel.to_string_lossy().to_string();
    let mut gone = stale_below(store, repo, repo_id, &rel_str, gate);
    gone.push(rel_str);
    if let Err(e) = store.delete_files(repo_id, &gone) {
        tracing::warn!(
            repo = %repo.name, path = %rel.display(), error = %e,
            "kb-code sink: reconcile delete_files failed",
        );
        return;
    }
    touched.extend(gone);
}

/// One event per [`RECONCILE_CHUNK_SIZE`] paths: a removed directory can
/// name very many.
fn emit_mirror_updated(bus: &EventBus, repo: &str, paths: &[String]) {
    for paths in paths.chunks(RECONCILE_CHUNK_SIZE) {
        bus.emit(
            "mirror.updated",
            serde_json::json!({
                "repo": repo,
                "paths": paths,
            }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    // --- ProgressWindow (A3 observability) ---------------------------------

    #[test]
    fn progress_window_tracks_high_water_and_duration_stats() {
        let mut w = ProgressWindow::new();
        w.record(3, Duration::from_millis(10));
        w.record(7, Duration::from_millis(30));
        w.record(1, Duration::from_millis(20));

        assert_eq!(w.messages, 3);
        // High-water is the MAX queue length seen, not the last or first.
        assert_eq!(w.queue_high_water, 7);
        assert_eq!(w.max, Duration::from_millis(30));
        assert_eq!(w.avg_ms(), 20.0);
    }

    #[test]
    fn progress_window_avg_ms_is_zero_with_no_messages() {
        let w = ProgressWindow::new();
        assert_eq!(w.avg_ms(), 0.0);
        assert!(!w.due());
    }

    #[test]
    fn progress_window_is_due_once_the_message_threshold_is_hit() {
        let mut w = ProgressWindow::new();
        for _ in 0..SUMMARY_EVERY_MESSAGES - 1 {
            w.record(0, Duration::ZERO);
            assert!(!w.due());
        }
        w.record(0, Duration::ZERO);
        assert!(w.due());
    }

    // --- RepoActivity (V77-P2, task 2) --------------------------------------

    #[test]
    fn repo_activity_reports_settled_for_a_repo_never_marked_busy() {
        let activity = RepoActivity::new();
        assert_eq!(activity.snapshot("never-seen"), (false, None));
    }

    #[test]
    fn repo_activity_tracks_busy_and_settles_once_drained() {
        let activity = RepoActivity::new();
        activity.mark_busy("r");
        let (catching_up, settled_at) = activity.snapshot("r");
        assert!(catching_up);
        assert_eq!(settled_at, None, "still walking — settled_at must be null");

        activity.mark_drained("r");
        let (catching_up, settled_at) = activity.snapshot("r");
        assert!(!catching_up);
        assert!(settled_at.is_some(), "drained — settled_at must be set");
    }

    #[test]
    fn repo_activity_stays_busy_while_a_second_job_is_outstanding() {
        // Two overlapping slow-lane messages for the same repo (e.g. a
        // boot walk still running when a live gate-exit reconcile lands) —
        // draining ONE must not report settled while the other is still
        // outstanding.
        let activity = RepoActivity::new();
        activity.mark_busy("r");
        activity.mark_busy("r");
        activity.mark_drained("r");
        assert!(activity.snapshot("r").0, "one job still outstanding");
        activity.mark_drained("r");
        assert!(!activity.snapshot("r").0);
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn init_repo(dir: &Path) {
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["config", "user.email", "t@example.com"]);
        git(dir, &["config", "user.name", "T"]);
    }

    fn setup() -> (tempfile::TempDir, Arc<Store>, HashMap<String, i64>, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let repo_dir = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
        std::fs::create_dir(&repo_dir).unwrap();
        init_repo(&repo_dir);
        std::fs::write(repo_dir.join("a.rs"), b"fn a() {}\n").unwrap();
        git(&repo_dir, &["add", "-A"]);
        git(&repo_dir, &["commit", "-q", "-m", "c1"]);

        let store = Arc::new(Store::open(&tmp.path().join("index.db")).unwrap());
        let repo_id = store
            .upsert_repo("fixture", repo_dir.to_str().unwrap())
            .unwrap();
        let mut repo_ids = HashMap::new();
        repo_ids.insert("fixture".to_string(), repo_id);
        // The directory holds the repo and the index: the caller keeps it.
        (tmp, store, repo_ids, repo_dir)
    }

    /// Every test in this module spawns the SAME shape of sink — a fresh
    /// `SymbolIndex` (never asserted on directly here; `search::symbols`'s
    /// own tests cover `warm`) threaded through so `spawn`'s signature
    /// match is exercised the same way `lib.rs::bind_and_spawn` calls it.
    fn spawn_test_sink(
        store: Arc<Store>,
        repo_ids: HashMap<String, i64>,
        bus: Arc<EventBus>,
    ) -> (IndexSink, Arc<RepoActivity>, tokio::task::JoinHandle<()>) {
        spawn(
            store,
            repo_ids,
            bus,
            crate::config::OccurrencesSection::default(),
            HashMap::new(),
            crate::comments::KeywordSet::defaults(),
            Arc::new(crate::search::FileIndex::new()),
            Arc::new(crate::search::SymbolIndex::new()),
            // V77-P3 — a small, deterministic fixed worker count for tests
            // (never `IndexerSection::default_walk_workers`'s host-core-
            // dependent value): every boot-walk test here uses a handful of
            // files, so 2 is enough to exercise the parallel fan-out
            // without making the tests themselves core-count-sensitive.
            2,
            SecretPolicy::default(),
        )
    }

    /// `IndexSink`'s `MirrorSink` methods use `blocking_send` (see the
    /// module doc) and MUST NOT be called directly from a tokio runtime
    /// worker — exactly what a `#[tokio::test]` body's own thread is.
    /// Routes every test call through `spawn_blocking`, mirroring how the
    /// REAL caller (`mirror`'s drain thread — a plain `std::thread`, never
    /// a tokio worker) invokes it.
    async fn call_blocking(f: impl FnOnce() + Send + 'static) {
        crate::exec::spawn_blocking(f).await.unwrap();
    }

    #[tokio::test]
    async fn upsert_path_indexes_new_content_and_emits_mirror_updated() {
        let (_repo_tmp, store, repo_ids, repo_dir) = setup();
        let bus = Arc::new(EventBus::default());
        let mut rx = bus.subscribe();
        let (sink, _activity, _handle) =
            spawn_test_sink(store.clone(), repo_ids.clone(), bus.clone());
        let repo_ref = RepoRef {
            name: "fixture".to_string(),
            root: repo_dir.clone(),
        };

        std::fs::write(repo_dir.join("b.rs"), b"fn b() {}\n").unwrap();
        let (sink2, repo_ref2, path) = (sink.clone(), repo_ref.clone(), repo_dir.join("b.rs"));
        call_blocking(move || sink2.upsert_path(&repo_ref2, &path)).await;

        let repo_id = *repo_ids.get("fixture").unwrap();
        // `setup()` only commits "a.rs" to git — it's never pushed through
        // the sink or any walk in THIS test, so the store's only row here
        // is the one this test's own `upsert_path` call produces.
        let ok = wait_for(|| store.file_count(repo_id).unwrap() == 1).await;
        assert!(ok, "expected b.rs to be indexed");
        let file = store.get_file(repo_id, "b.rs").unwrap().unwrap();
        assert_eq!(file.lang, "rust");

        let env = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
            .await
            .expect("event received")
            .unwrap();
        assert_eq!(env.type_, "mirror.updated");
        assert_eq!(env.payload["repo"], "fixture");
        assert_eq!(env.payload["paths"][0], "b.rs");
    }

    /// Push `path` through the live upsert lane, then `sentinel.rs`, and
    /// return once the sentinel is stored: the worker is a single consumer
    /// draining in order, so `path` has been fully handled by then.
    async fn upsert_then_settle(
        sink: &IndexSink,
        store: &Store,
        repo_id: i64,
        repo_ref: &RepoRef,
        path: &str,
    ) {
        let sentinel = repo_ref.root.join("sentinel.rs");
        std::fs::write(&sentinel, b"fn s() {}\n").unwrap();
        store.delete_file(repo_id, "sentinel.rs").unwrap();
        let (sink, repo_ref) = (sink.clone(), repo_ref.clone());
        let path = repo_ref.root.join(path);
        call_blocking(move || {
            sink.upsert_path(&repo_ref, &path);
            sink.upsert_path(&repo_ref, &sentinel);
        })
        .await;
        assert!(wait_for(|| store.get_file(repo_id, "sentinel.rs").unwrap().is_some()).await);
    }

    #[tokio::test]
    async fn a_denied_path_changed_on_disk_is_not_stored() {
        let (_repo_tmp, store, repo_ids, repo_dir) = setup();
        let bus = Arc::new(EventBus::default());
        let (sink, _activity, _handle) = spawn_test_sink(store.clone(), repo_ids.clone(), bus);
        let repo_ref = RepoRef {
            name: "fixture".to_string(),
            root: repo_dir.clone(),
        };
        let repo_id = *repo_ids.get("fixture").unwrap();

        std::fs::write(repo_dir.join(".env"), b"TOKEN=one\n").unwrap();
        upsert_then_settle(&sink, &store, repo_id, &repo_ref, ".env").await;
        assert!(store.get_file(repo_id, ".env").unwrap().is_none());

        // A row an earlier version stored goes away on the next event.
        store
            .upsert_file(repo_id, ".env", "h", "unknown", 10)
            .unwrap();
        upsert_then_settle(&sink, &store, repo_id, &repo_ref, ".env").await;
        assert!(store.get_file(repo_id, ".env").unwrap().is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_live_mirror_does_not_follow_a_symlink() {
        let (_repo_tmp, store, repo_ids, repo_dir) = setup();
        let bus = Arc::new(EventBus::default());
        let (sink, _activity, _handle) = spawn_test_sink(store.clone(), repo_ids.clone(), bus);
        let repo_ref = RepoRef {
            name: "fixture".to_string(),
            root: repo_dir.clone(),
        };
        let repo_id = *repo_ids.get("fixture").unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("private.txt"), b"private\n").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("private.txt"),
            repo_dir.join("notes.txt"),
        )
        .unwrap();
        std::os::unix::fs::symlink(outside.path(), repo_dir.join("linked")).unwrap();

        for path in ["notes.txt", "linked/private.txt"] {
            upsert_then_settle(&sink, &store, repo_id, &repo_ref, path).await;
            assert!(store.get_file(repo_id, path).unwrap().is_none(), "{path}");
        }

        // The reconcile lane: a stored regular file that is a link now
        // loses its row, and the ordinary file beside it is indexed.
        store
            .upsert_file(repo_id, "notes.txt", "h", "unknown", 8)
            .unwrap();
        std::fs::write(repo_dir.join("c.rs"), b"fn c() {}\n").unwrap();
        let sink2 = sink.clone();
        call_blocking(move || {
            MirrorSink::full_reconcile(
                &sink2,
                &repo_ref,
                vec![PathBuf::from("notes.txt"), PathBuf::from("c.rs")],
                Vec::new(),
            )
        })
        .await;
        assert!(wait_for(|| store.get_file(repo_id, "c.rs").unwrap().is_some()).await);
        assert!(store.get_file(repo_id, "notes.txt").unwrap().is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_boot_walk_drops_rows_it_would_not_write() {
        let (_repo_tmp, store, repo_ids, repo_dir) = setup();
        let repo_id = *repo_ids.get("fixture").unwrap();
        std::fs::write(repo_dir.join("prod.enc"), b"ciphertext\n").unwrap();
        std::os::unix::fs::symlink("a.rs", repo_dir.join("link.rs")).unwrap();
        git(&repo_dir, &["add", "-A"]);
        git(&repo_dir, &["commit", "-q", "-m", "c2"]);
        for path in ["a.rs", ".env", "prod.enc", "link.rs"] {
            store
                .upsert_file(repo_id, path, "h", "unknown", 10)
                .unwrap();
        }

        let policy = Arc::new(SecretPolicy::new(&["*.enc".to_string()]));
        let job = start_boot_job(
            &store,
            repo_id,
            "fixture".to_string(),
            repo_dir.clone(),
            true,
            false,
            2,
            &policy,
        )
        .await
        .expect("start_boot_job");

        let queued: Vec<&str> = job.entries.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(queued, vec!["a.rs"]);
        let stored: Vec<String> = store
            .list_files(repo_id)
            .unwrap()
            .into_iter()
            .map(|f| f.path)
            .collect();
        assert_eq!(stored, vec!["a.rs"]);
    }

    fn store_rows<P: AsRef<str>>(store: &Store, repo_id: i64, paths: &[P]) {
        for path in paths {
            let path = path.as_ref();
            store.upsert_file(repo_id, path, "h", "unknown", 1).unwrap();
        }
    }

    /// The rows left when the boot walk of `repo_dir` is about to begin.
    async fn rows_at_boot(store: &Arc<Store>, repo_id: i64, repo_dir: &Path) -> Vec<String> {
        start_boot_job(
            store,
            repo_id,
            "fixture".to_string(),
            repo_dir.to_path_buf(),
            true,
            false,
            2,
            &Arc::new(SecretPolicy::default()),
        )
        .await;
        let rows = store.list_files(repo_id).unwrap();
        rows.into_iter().map(|f| f.path).collect()
    }

    /// One transaction for all of them would hold the only connection for
    /// minutes when a large directory is gone.
    #[tokio::test]
    async fn the_boot_walk_drops_many_rows_in_small_steps() {
        let (_repo_tmp, store, repo_ids, repo_dir) = setup();
        let repo_id = *repo_ids.get("fixture").unwrap();
        let old: Vec<String> = (0..RECONCILE_CHUNK_SIZE * 2 + 1)
            .map(|i| format!("old/{i}.rs"))
            .collect();
        store_rows(&store, repo_id, &old);
        let before = store.generation();

        assert!(rows_at_boot(&store, repo_id, &repo_dir).await.is_empty());
        // Every transaction that deletes counts one up.
        assert_eq!(store.generation() - before, 3);
    }

    /// A broken index, and a directory that lost its `.git`: the repository
    /// around it answers for that one, by its own ignore rules.
    #[tokio::test]
    async fn the_boot_walk_drops_nothing_when_the_repository_cannot_be_read() {
        let (_repo_tmp, store, repo_ids, outer) = setup();
        let repo_id = *repo_ids.get("fixture").unwrap();
        std::fs::write(outer.join(".gitignore"), "*.rs\n").unwrap();
        let lost = outer.join("lost");
        std::fs::create_dir(&lost).unwrap();
        for name in ["here.rs", "notes.txt"] {
            std::fs::write(lost.join(name), "x\n").unwrap();
        }
        store_rows(&store, repo_id, &["gone.rs", "here.rs"]);

        let kept = rows_at_boot(&store, repo_id, &lost).await;
        assert_eq!(kept, ["gone.rs", "here.rs"]);

        std::fs::write(outer.join(".git/index"), b"not an index").unwrap();
        let kept = rows_at_boot(&store, repo_id, &outer).await;
        assert_eq!(kept, ["gone.rs", "here.rs"]);
    }

    #[tokio::test]
    async fn a_removal_below_a_skipped_directory_deletes_only_what_is_stored() {
        let (_repo_tmp, store, repo_ids, repo_dir) = setup();
        let repo_id = *repo_ids.get("fixture").unwrap();
        store_rows(&store, repo_id, &["node_modules/p/index.js", "z.rs"]);
        let bus = Arc::new(EventBus::default());
        let mut events = bus.subscribe();
        let (sink, _activity, _handle) = spawn_test_sink(store.clone(), repo_ids.clone(), bus);
        let repo_ref = RepoRef {
            name: "fixture".to_string(),
            root: repo_dir.clone(),
        };
        call_blocking(move || {
            let at = |path: &str| repo_dir.join(path);
            sink.remove_skipped_paths(&repo_ref, vec![at("target"), at("node_modules")]);
            // The sentinel: handled after the message above.
            sink.remove_path(&repo_ref, &at("z.rs"));
        })
        .await;
        assert!(wait_for(|| store.get_file(repo_id, "z.rs").unwrap().is_none()).await);
        let row = store.get_file(repo_id, "node_modules/p/index.js").unwrap();
        assert!(row.is_none());
        let first = events.recv().await.unwrap();
        let paths = &first.payload["paths"];
        assert_eq!(paths[0], "node_modules/p/index.js", "nothing for `target`");
    }

    #[tokio::test]
    async fn the_boot_walk_drops_rows_of_ignored_and_vanished_files() {
        let (_repo_tmp, store, repo_ids, repo_dir) = setup();
        let repo_id = *repo_ids.get("fixture").unwrap();
        std::fs::write(repo_dir.join(".gitignore"), "dist/\n").unwrap();
        git(&repo_dir, &["add", "-A"]);
        git(&repo_dir, &["commit", "-q", "-m", "c2"]);
        std::fs::create_dir(repo_dir.join("dist")).unwrap();
        std::fs::write(repo_dir.join("dist/bundle.js"), "function f() {}\n").unwrap();
        // Not committed and not ignored: the work tree has it.
        std::fs::write(repo_dir.join("draft.rs"), "fn draft() {}\n").unwrap();
        // Committed and deleted by hand: the walk indexes what HEAD has.
        std::fs::remove_file(repo_dir.join("a.rs")).unwrap();
        for path in ["a.rs", "draft.rs", "dist/bundle.js", "gone.rs"] {
            store.upsert_file(repo_id, path, "h", "rust", 10).unwrap();
        }

        start_boot_job(
            &store,
            repo_id,
            "fixture".to_string(),
            repo_dir.clone(),
            true,
            false,
            2,
            &Arc::new(SecretPolicy::default()),
        )
        .await
        .expect("start_boot_job");

        let files = store.list_files(repo_id).unwrap();
        let stored: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(stored, ["a.rs", "draft.rs"]);
    }

    #[tokio::test]
    async fn remove_path_deletes_the_files_row() {
        let (_repo_tmp, store, repo_ids, repo_dir) = setup();
        let bus = Arc::new(EventBus::default());
        let (sink, _activity, _handle) = spawn_test_sink(store.clone(), repo_ids.clone(), bus);
        let repo_ref = RepoRef {
            name: "fixture".to_string(),
            root: repo_dir.clone(),
        };
        let repo_id = *repo_ids.get("fixture").unwrap();

        // Seed via upsert first.
        let (sink2, repo_ref2, path) = (sink.clone(), repo_ref.clone(), repo_dir.join("a.rs"));
        call_blocking(move || sink2.upsert_path(&repo_ref2, &path)).await;
        assert!(wait_for(|| store.get_file(repo_id, "a.rs").unwrap().is_some()).await);

        std::fs::remove_file(repo_dir.join("a.rs")).unwrap();
        let (sink2, repo_ref2, path) = (sink.clone(), repo_ref.clone(), repo_dir.join("a.rs"));
        call_blocking(move || sink2.remove_path(&repo_ref2, &path)).await;
        assert!(wait_for(|| store.get_file(repo_id, "a.rs").unwrap().is_none()).await);
    }

    /// Store a row for each of `rows`, report `removed` as removed, and return
    /// the paths that still have a row.
    fn rows_after_remove(
        setup: &(tempfile::TempDir, Arc<Store>, HashMap<String, i64>, PathBuf),
        rows: &[&str],
        removed: &str,
    ) -> Vec<String> {
        let (_repo_tmp, store, repo_ids, repo_dir) = setup;
        let repo_id = repo_ids["fixture"];
        for path in rows {
            store.upsert_file(repo_id, path, "h", "unknown", 1).unwrap();
        }
        let repo_ref = RepoRef {
            name: "fixture".to_string(),
            root: repo_dir.clone(),
        };
        handle_remove(
            store,
            repo_ids,
            &EventBus::default(),
            &repo_ref,
            &repo_dir.join(removed),
            &SecretPolicy::default(),
        );
        let files = store.list_files(repo_id).unwrap();
        files.into_iter().map(|f| f.path).collect()
    }

    /// Nothing here is on disk, so only the query protects the siblings.
    #[test]
    fn a_removed_directory_loses_its_rows_and_its_siblings_keep_theirs() {
        let setup = setup();
        let left = rows_after_remove(
            &setup,
            &[
                "my_dir/a.rs",
                "my_dir/deep/b.rs",
                "my_dir.rs",
                "my_dir-x/c.rs",
                "my_dir0",
                "My_dir/d.rs",
                "myXdir/e.rs",
            ],
            "my_dir",
        );
        assert_eq!(
            left,
            [
                "My_dir/d.rs",
                "myXdir/e.rs",
                "my_dir-x/c.rs",
                "my_dir.rs",
                "my_dir0",
            ]
        );
    }

    #[test]
    fn a_directory_moved_away_loses_the_rows_of_its_old_name_only() {
        let setup = setup();
        std::fs::create_dir(setup.3.join("new")).unwrap();
        std::fs::write(setup.3.join("new/a.rs"), "x").unwrap();
        let left = rows_after_remove(&setup, &["old/a.rs", "new/a.rs"], "old");
        assert_eq!(left, ["new/a.rs"]);
    }

    #[test]
    fn a_directory_replaced_by_a_file_loses_its_rows() {
        let setup = setup();
        std::fs::write(setup.3.join("src"), "x").unwrap();
        let left = rows_after_remove(&setup, &["src", "src/a.rs"], "src");
        assert_eq!(left, ["src"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_replaced_by_a_link_loses_its_rows() {
        let setup = setup();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("a.rs"), "x").unwrap();
        std::os::unix::fs::symlink(outside.path(), setup.3.join("src")).unwrap();
        let left = rows_after_remove(&setup, &["src/a.rs"], "src");
        assert_eq!(left, Vec::<String>::new());
    }

    #[test]
    fn a_directory_that_came_back_keeps_the_rows_of_the_files_it_has() {
        let setup = setup();
        std::fs::create_dir(setup.3.join("src")).unwrap();
        std::fs::write(setup.3.join("src/kept.rs"), "x").unwrap();
        let left = rows_after_remove(&setup, &["src/kept.rs", "src/lost.rs"], "src");
        assert_eq!(left, ["src/kept.rs"]);
    }

    #[tokio::test]
    async fn full_reconcile_indexes_changed_and_deletes_removed() {
        let (_repo_tmp, store, repo_ids, repo_dir) = setup();
        let bus = Arc::new(EventBus::default());
        let (sink, _activity, _handle) = spawn_test_sink(store.clone(), repo_ids.clone(), bus);
        let repo_ref = RepoRef {
            name: "fixture".to_string(),
            root: repo_dir.clone(),
        };
        let repo_id = *repo_ids.get("fixture").unwrap();

        // Seed a second file that reconcile will report as removed.
        let (sink2, repo_ref2, path) = (sink.clone(), repo_ref.clone(), repo_dir.join("a.rs"));
        call_blocking(move || sink2.upsert_path(&repo_ref2, &path)).await;
        assert!(wait_for(|| store.get_file(repo_id, "a.rs").unwrap().is_some()).await);

        std::fs::write(repo_dir.join("c.rs"), b"fn c() {}\n").unwrap();
        std::fs::remove_file(repo_dir.join("a.rs")).unwrap();

        let (sink2, repo_ref2) = (sink.clone(), repo_ref.clone());
        call_blocking(move || {
            MirrorSink::full_reconcile(
                &sink2,
                &repo_ref2,
                vec![PathBuf::from("c.rs")],
                vec![PathBuf::from("a.rs")],
            )
        })
        .await;

        assert!(wait_for(|| store.get_file(repo_id, "c.rs").unwrap().is_some()).await);
        assert!(wait_for(|| store.get_file(repo_id, "a.rs").unwrap().is_none()).await);
    }

    #[tokio::test]
    async fn head_moved_emits_the_expected_payload() {
        let (_repo_tmp, store, repo_ids, repo_dir) = setup();
        let bus = Arc::new(EventBus::default());
        let mut rx = bus.subscribe();
        let (sink, _activity, _handle) = spawn_test_sink(store.clone(), repo_ids.clone(), bus);
        let repo_ref = RepoRef {
            name: "fixture".to_string(),
            root: repo_dir.clone(),
        };
        let new = gix::ObjectId::from_hex(b"0123456789abcdef0123456789abcdef01234567").unwrap();
        let (sink2, repo_ref2) = (sink.clone(), repo_ref.clone());
        call_blocking(move || MirrorSink::head_moved(&sink2, &repo_ref2, None, new)).await;

        let env = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
            .await
            .expect("event received")
            .unwrap();
        assert_eq!(env.type_, "repo.head_moved");
        assert_eq!(env.payload["repo"], "fixture");
        assert!(env.payload["old"].is_null());
        assert_eq!(env.payload["new"], new.to_string());
    }

    async fn wait_for(mut f: impl FnMut() -> bool) -> bool {
        // Generous — `spawn_blocking` work (both the test's own `call_blocking`
        // and the worker's per-message dispatch) queues onto tokio's shared
        // blocking thread pool, which can see real scheduling delay under a
        // heavily loaded CI box.
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            if f() {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return f();
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    // --- V77-P1: `fs_fingerprint_unchanged` (task 6) ------------------------

    fn open_bare_store() -> (tempfile::TempDir, Store) {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("index.db")).unwrap();
        (tmp, store)
    }

    fn tmp_file_row(dir: &Path, name: &str, contents: &[u8]) -> (std::path::PathBuf, FileRow) {
        let path = dir.join(name);
        std::fs::write(&path, contents).unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        let row = FileRow {
            path: name.to_string(),
            blob_hash: ingest::git_blob_hash(contents),
            lang: "rust".to_string(),
            size: meta.len(),
            mtime: ingest::mtime_unix_secs(&meta).unwrap(),
        };
        (path, row)
    }

    #[test]
    fn fs_fingerprint_same_mtime_size_and_derived_matches() {
        let (_store_tmp, store) = open_bare_store();
        let tmp = tempfile::tempdir().unwrap();
        let (path, row) = tmp_file_row(tmp.path(), "a.rs", b"fn a() {}\n");
        store
            .mark_derived(
                &row.blob_hash,
                crate::lang::SaltFamily::Symbol,
                crate::lang::RUST.symbol_salt,
                1,
            )
            .unwrap();
        store
            .mark_derived(
                &row.blob_hash,
                crate::lang::SaltFamily::Highlight,
                crate::lang::RUST.highlight_salt,
                0,
            )
            .unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        assert!(fs_fingerprint_unchanged(&store, &row, &meta));
    }

    #[test]
    fn fs_fingerprint_changed_mtime_forces_reread() {
        let (_store_tmp, store) = open_bare_store();
        let tmp = tempfile::tempdir().unwrap();
        let (path, mut row) = tmp_file_row(tmp.path(), "a.rs", b"fn a() {}\n");
        store
            .mark_derived(
                &row.blob_hash,
                crate::lang::SaltFamily::Symbol,
                crate::lang::RUST.symbol_salt,
                1,
            )
            .unwrap();
        store
            .mark_derived(
                &row.blob_hash,
                crate::lang::SaltFamily::Highlight,
                crate::lang::RUST.highlight_salt,
                0,
            )
            .unwrap();
        row.mtime = row.mtime.saturating_add(12345);
        let meta = std::fs::metadata(&path).unwrap();
        assert!(!fs_fingerprint_unchanged(&store, &row, &meta));
    }

    #[test]
    fn fs_fingerprint_mtime_zero_never_matches() {
        let (_store_tmp, store) = open_bare_store();
        let tmp = tempfile::tempdir().unwrap();
        let (path, mut row) = tmp_file_row(tmp.path(), "a.rs", b"fn a() {}\n");
        store
            .mark_derived(
                &row.blob_hash,
                crate::lang::SaltFamily::Symbol,
                crate::lang::RUST.symbol_salt,
                1,
            )
            .unwrap();
        store
            .mark_derived(
                &row.blob_hash,
                crate::lang::SaltFamily::Highlight,
                crate::lang::RUST.highlight_salt,
                0,
            )
            .unwrap();
        row.mtime = 0;
        let meta = std::fs::metadata(&path).unwrap();
        assert!(
            !fs_fingerprint_unchanged(&store, &row, &meta),
            "mtime=0 (\"unknown\") must never be treated as a match"
        );
    }

    #[test]
    fn fs_fingerprint_missing_one_derived_family_forces_reread() {
        let (_store_tmp, store) = open_bare_store();
        let tmp = tempfile::tempdir().unwrap();
        let (path, row) = tmp_file_row(tmp.path(), "a.rs", b"fn a() {}\n");
        // Only the symbol family is marked — highlights never derived.
        store
            .mark_derived(
                &row.blob_hash,
                crate::lang::SaltFamily::Symbol,
                crate::lang::RUST.symbol_salt,
                1,
            )
            .unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        assert!(!fs_fingerprint_unchanged(&store, &row, &meta));
    }

    /// V77-P1 (task 6), end to end: a second `upsert_path` call for a
    /// completely unchanged file must not re-emit `mirror.updated` (proof
    /// that `handle_upsert` actually took the fast path and returned before
    /// ever writing the store or the bus) — proven via a sentinel write
    /// processed strictly AFTER it, since the sink worker is a single
    /// consumer draining its queue in order (module doc).
    #[tokio::test]
    async fn upsert_path_skips_reread_when_fingerprint_is_unchanged() {
        let (_repo_tmp, store, repo_ids, repo_dir) = setup();
        let bus = Arc::new(EventBus::default());
        let mut rx = bus.subscribe();
        let (sink, _activity, _handle) =
            spawn_test_sink(store.clone(), repo_ids.clone(), bus.clone());
        let repo_ref = RepoRef {
            name: "fixture".to_string(),
            root: repo_dir.clone(),
        };
        let repo_id = *repo_ids.get("fixture").unwrap();

        std::fs::write(repo_dir.join("b.rs"), b"fn b() {}\n").unwrap();
        let (sink2, repo_ref2, path) = (sink.clone(), repo_ref.clone(), repo_dir.join("b.rs"));
        call_blocking(move || sink2.upsert_path(&repo_ref2, &path)).await;
        assert!(wait_for(|| store.get_file(repo_id, "b.rs").unwrap().is_some()).await);
        let row1 = store.get_file(repo_id, "b.rs").unwrap().unwrap();
        assert_ne!(row1.mtime, 0, "the fs-read path must record a real mtime");
        // Drain the first upsert's own event before the assertion window.
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv()).await;

        // Second upsert of the SAME unchanged file — should be a no-op.
        let (sink3, repo_ref3, path3) = (sink.clone(), repo_ref.clone(), repo_dir.join("b.rs"));
        call_blocking(move || sink3.upsert_path(&repo_ref3, &path3)).await;

        // A sentinel write, strictly ordered AFTER the call above by the
        // worker's single-consumer queue — once its event lands, the
        // second b.rs upsert has already been fully processed.
        std::fs::write(repo_dir.join("sentinel.rs"), b"fn s() {}\n").unwrap();
        let (sink4, repo_ref4, path4) =
            (sink.clone(), repo_ref.clone(), repo_dir.join("sentinel.rs"));
        call_blocking(move || sink4.upsert_path(&repo_ref4, &path4)).await;

        let mut seen_paths: Vec<String> = Vec::new();
        loop {
            let env = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
                .await
                .expect("sentinel event never arrived")
                .unwrap();
            if env.type_ != "mirror.updated" {
                continue;
            }
            let p = env.payload["paths"][0].as_str().unwrap().to_string();
            seen_paths.push(p.clone());
            if p == "sentinel.rs" {
                break;
            }
        }
        assert!(
            !seen_paths.contains(&"b.rs".to_string()),
            "an unchanged fingerprint must not re-emit mirror.updated for b.rs; saw {seen_paths:?}"
        );

        let row2 = store.get_file(repo_id, "b.rs").unwrap().unwrap();
        assert_eq!(row1, row2, "the unchanged file's row must be untouched");
    }

    // --- V77-P2 (task 1): fairness ------------------------------------------

    /// A fast-lane `Upsert` for an UNRELATED path, sent right after a large
    /// `FullReconcile`, must be reflected (its own `mirror.updated` event
    /// observed) before the reconcile's LAST chunk's own event — proof that
    /// the fast lane isn't stuck behind the whole slow job, only behind at
    /// most `FAST_BURST_LIMIT` fast messages' worth of scheduling per slow
    /// chunk. Deterministic given the scheduling algorithm (see the module
    /// doc's "Fairness" section): it does not depend on any specific wall
    /// time, only on the fast message being enqueued before the reconcile
    /// job's chunks finish draining, which a many-chunk reconcile makes an
    /// extremely generous window.
    #[tokio::test]
    async fn a_fast_upsert_lands_before_an_earlier_queued_reconcile_finishes() {
        let (_repo_tmp, store, repo_ids, repo_dir) = setup();
        let bus = Arc::new(EventBus::default());
        let mut rx = bus.subscribe();
        let (sink, _activity, _handle) =
            spawn_test_sink(store.clone(), repo_ids.clone(), bus.clone());
        let repo_ref = RepoRef {
            name: "fixture".to_string(),
            root: repo_dir.clone(),
        };

        // A reconcile spanning several chunks (a.rs plus enough new files to
        // exceed one RECONCILE_CHUNK_SIZE-sized chunk several times over).
        let total = RECONCILE_CHUNK_SIZE * 3 + 5;
        let mut changed: Vec<PathBuf> = Vec::with_capacity(total);
        for i in 0..total {
            let name = format!("gen_{i}.rs");
            std::fs::write(repo_dir.join(&name), format!("fn f{i}() {{}}\n")).unwrap();
            changed.push(PathBuf::from(name));
        }
        let (sink2, repo_ref2, changed2) = (sink.clone(), repo_ref.clone(), changed.clone());
        call_blocking(move || MirrorSink::full_reconcile(&sink2, &repo_ref2, changed2, Vec::new()))
            .await;

        // Enqueued immediately after — nothing about the reconcile has been
        // dequeued by the worker yet, so this is as early as a live edit
        // realistically arrives relative to a just-started boot/reconcile.
        std::fs::write(repo_dir.join("live_edit.rs"), b"fn live() {}\n").unwrap();
        let (sink3, repo_ref3) = (sink.clone(), repo_ref.clone());
        call_blocking(move || sink3.upsert_path(&repo_ref3, &repo_dir.join("live_edit.rs"))).await;

        let mut seen_reconcile_paths = 0usize;
        let mut live_edit_index: Option<usize> = None;
        let mut events_seen = 0usize;
        loop {
            let env = tokio::time::timeout(std::time::Duration::from_secs(30), rx.recv())
                .await
                .expect("event stream ended before the live edit was observed")
                .unwrap();
            if env.type_ != "mirror.updated" {
                continue;
            }
            events_seen += 1;
            let paths: Vec<String> = env.payload["paths"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect();
            if paths.iter().any(|p| p == "live_edit.rs") {
                live_edit_index = Some(events_seen);
            }
            seen_reconcile_paths += paths.iter().filter(|p| p.starts_with("gen_")).count();
            if live_edit_index.is_some() || seen_reconcile_paths >= total {
                break;
            }
        }

        assert!(
            live_edit_index.is_some(),
            "the live edit's own event never arrived"
        );
        assert!(
            seen_reconcile_paths < total,
            "the live edit landed only after the ENTIRE reconcile had already drained \
             ({seen_reconcile_paths}/{total} paths already touched) — fairness regressed"
        );
    }

    /// The K bound (`FAST_BURST_LIMIT`) holds under a sustained fast-lane
    /// flood: a slow job still gets its chunks processed, rather than
    /// waiting for the whole flood to drain first. The flood re-upserts the
    /// SAME already-indexed, unchanged path 10,000 times — each hit is the
    /// V77-P1 fingerprint skip path (a true no-op that never touches the
    /// store or the bus), so any `mirror.updated` this test observes can
    /// only be the reconcile job's own chunk progress. The reconcile is sent
    /// into a fast lane that is already backed up, and its progress must
    /// arrive while the flood is still being sent: a worker that drained the
    /// flood first would report the same progress, only later.
    #[tokio::test]
    async fn a_10k_fast_burst_still_lets_a_slow_chunk_through() {
        let (_repo_tmp, store, repo_ids, repo_dir) = setup();
        let bus = Arc::new(EventBus::default());
        let mut rx = bus.subscribe();
        let (sink, _activity, worker_task) =
            spawn_test_sink(store.clone(), repo_ids.clone(), bus.clone());
        let repo_ref = RepoRef {
            name: "fixture".to_string(),
            root: repo_dir.clone(),
        };
        let repo_id = *repo_ids.get("fixture").unwrap();
        let a_path = repo_dir.join("a.rs");

        // Index a.rs for real once, so every later re-upsert of it is a
        // true no-op (the V77-P1 fingerprint fast path).
        let (sink2, repo_ref2, path2) = (sink.clone(), repo_ref.clone(), a_path.clone());
        call_blocking(move || sink2.upsert_path(&repo_ref2, &path2)).await;
        assert!(wait_for(|| store.get_file(repo_id, "a.rs").unwrap().is_some()).await);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv()).await;

        // A reconcile with a few chunks' worth of NEW files. They share one
        // content, so its symbols and highlights are extracted once: the
        // schedule is under test here, not the extraction.
        let total = RECONCILE_CHUNK_SIZE * 2 + 5;
        let mut changed: Vec<PathBuf> = Vec::with_capacity(total);
        for i in 0..total {
            let name = format!("gen_{i}.rs");
            std::fs::write(repo_dir.join(&name), "fn generated() {}\n").unwrap();
            changed.push(PathBuf::from(name));
        }

        // Flood the fast lane, concurrently, with 10,000 no-op upserts —
        // mirrors the real producer shape (the watcher's own drain
        // thread hammering `blocking_send` in a tight loop), run on a
        // blocking-pool thread so it genuinely races the worker rather
        // than the test's own async task starving it via cooperative
        // scheduling.
        let flood_sink = sink.clone();
        let flood_repo_ref = repo_ref.clone();
        let flood_path = a_path.clone();
        let flood = crate::exec::spawn_blocking(move || {
            for _ in 0..10_000 {
                flood_sink.upsert_path(&flood_repo_ref, &flood_path);
            }
        });
        assert!(
            wait_for(|| sink.fast_tx.capacity() < QUEUE_CAPACITY / 2).await,
            "the flood never backed up the fast lane"
        );

        let (sink3, repo_ref3) = (sink.clone(), repo_ref.clone());
        call_blocking(move || MirrorSink::full_reconcile(&sink3, &repo_ref3, changed, Vec::new()))
            .await;

        let mut saw_reconcile_progress = false;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv()).await {
                Ok(Ok(env)) if env.type_ == "mirror.updated" => {
                    let is_reconcile_progress = env.payload["paths"]
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .any(|p| p.as_str().is_some_and(|s| s.starts_with("gen_")))
                        })
                        .unwrap_or(false);
                    if is_reconcile_progress {
                        saw_reconcile_progress = true;
                        break;
                    }
                }
                // Any other event, a lagged broadcast receiver, or a
                // one-second timeout tick — keep polling up to the outer
                // deadline.
                Ok(Ok(_)) | Ok(Err(_)) | Err(_) => {}
            }
        }
        let flood_still_running = !flood.is_finished();
        assert!(
            saw_reconcile_progress,
            "a slow-lane chunk should still complete during a 10k-message fast-lane flood",
        );
        assert!(
            flood_still_running,
            "the slow lane only got its chunk after the whole flood had been taken",
        );
        // Both answers are in. Without the worker the remaining sends fail at
        // once, so the flood ends without thousands of no-ops being processed.
        worker_task.abort();
        flood.await.unwrap();
    }

    // --- V77-P3: `plan_boot_chunk` (Task 1's claim/dedup pre-pass) ----------

    #[test]
    fn plan_boot_chunk_routes_a_within_chunk_duplicate_blob_to_the_fast_bucket() {
        let mut fingerprints = HashMap::new();
        fingerprints.insert(
            "unchanged.rs".to_string(),
            ("sameoid".to_string(), "rust".to_string()),
        );
        let chunk = vec![
            ("unchanged.rs".to_string(), "sameoid".to_string()),
            ("first.rs".to_string(), "dupoid".to_string()),
            ("second.rs".to_string(), "dupoid".to_string()),
            ("other.rs".to_string(), "distinctoid".to_string()),
        ];
        let (fast, primary) = plan_boot_chunk(&chunk, &fingerprints);

        assert_eq!(
            primary,
            vec![
                ("first.rs".to_string(), "dupoid".to_string()),
                ("other.rs".to_string(), "distinctoid".to_string()),
            ],
            "only the FIRST occurrence of a not-yet-claimed changed blob is a primary",
        );
        assert_eq!(
            fast,
            vec![
                ("unchanged.rs".to_string(), "sameoid".to_string()),
                ("second.rs".to_string(), "dupoid".to_string()),
            ],
            "the fingerprint-unchanged file AND the later duplicate both land in `fast`",
        );
    }

    #[test]
    fn plan_boot_chunk_treats_a_never_seen_path_as_primary() {
        let fingerprints = HashMap::new();
        let chunk = vec![("new.rs".to_string(), "oid1".to_string())];
        let (fast, primary) = plan_boot_chunk(&chunk, &fingerprints);
        assert!(fast.is_empty());
        assert_eq!(primary, vec![("new.rs".to_string(), "oid1".to_string())]);
    }

    #[test]
    fn plan_boot_chunk_treats_a_changed_oid_at_a_known_path_as_primary() {
        let mut fingerprints = HashMap::new();
        fingerprints.insert(
            "edited.rs".to_string(),
            ("old_oid".to_string(), "rust".to_string()),
        );
        let chunk = vec![("edited.rs".to_string(), "new_oid".to_string())];
        let (fast, primary) = plan_boot_chunk(&chunk, &fingerprints);
        assert!(fast.is_empty());
        assert_eq!(
            primary,
            vec![("edited.rs".to_string(), "new_oid".to_string())]
        );
    }

    // --- V77-P3: the parallel boot walk vs the sequential walk --------------

    /// The parallel boot-walk job (`start_boot_job` + `step_boot_job`, real
    /// `walk_workers > 1`) must produce the SAME `files`/`symbols`/
    /// `highlights` rows as the plain sequential `ingest::
    /// index_repo_working_tree` walk over the identical repo — order
    /// independence: this asserts SET equality, never an exact processing
    /// order, since the two walks are free to visit files in different
    /// sequences internally. The fixture deliberately includes two files
    /// with IDENTICAL content (`a_dup1.rs`/`b_dup2.rs`) to exercise
    /// `plan_boot_chunk`'s within-chunk claim/dedup path.
    #[tokio::test]
    async fn parallel_boot_walk_matches_the_sequential_walk() {
        let repo_tmp = tempfile::tempdir().unwrap();
        let repo_dir = std::fs::canonicalize(repo_tmp.path()).unwrap();
        init_repo(&repo_dir);
        let dup_body: &[u8] = b"pub fn shared() -> i32 { 42 }\n";
        std::fs::write(repo_dir.join("a_dup1.rs"), dup_body).unwrap();
        std::fs::write(repo_dir.join("b_dup2.rs"), dup_body).unwrap();
        std::fs::write(
            repo_dir.join("c.py"),
            b"def greet(name):\n    return f\"hi {name}\"\n",
        )
        .unwrap();
        std::fs::write(
            repo_dir.join("d.rs"),
            b"pub struct Widget;\nimpl Widget {\n    pub fn new() -> Self {\n        Self\n    }\n}\n",
        )
        .unwrap();
        git(&repo_dir, &["add", "-A"]);
        git(&repo_dir, &["commit", "-q", "-m", "c1"]);

        // --- sequential reference ---
        let seq_tmp = tempfile::tempdir().unwrap();
        let seq_store = Store::open(&seq_tmp.path().join("index.db")).unwrap();
        let seq_repo_id = seq_store
            .upsert_repo("fixture", repo_dir.to_str().unwrap())
            .unwrap();
        let git_repo = GitRepo::open(&repo_dir).unwrap();
        ingest::index_repo_working_tree(
            &seq_store,
            &git_repo,
            seq_repo_id,
            "HEAD",
            true,
            false,
            &crate::comments::KeywordSet::defaults(),
        )
        .unwrap();

        // --- parallel boot-walk path, real fan-out (walk_workers = 3) ---
        let par_tmp = tempfile::tempdir().unwrap();
        let par_store = Arc::new(Store::open(&par_tmp.path().join("index.db")).unwrap());
        let par_repo_id = par_store
            .upsert_repo("fixture", repo_dir.to_str().unwrap())
            .unwrap();
        let mut job = start_boot_job(
            &par_store,
            par_repo_id,
            "fixture".to_string(),
            repo_dir.clone(),
            true,
            false,
            3,
            &Arc::new(SecretPolicy::default()),
        )
        .await
        .expect("start_boot_job");
        let bus = Arc::new(EventBus::default());
        let comment_keywords = Arc::new(crate::comments::KeywordSet::defaults());
        loop {
            let done = step_boot_job(&mut job, &par_store, &bus, &comment_keywords).await;
            if done {
                break;
            }
        }

        // --- compare: `files` rows (mtime is always 0 on an ODB walk —
        // excluded from the comparison as a non-signal) ---
        let mut seq_files: Vec<(String, String, String, u64)> = seq_store
            .list_files(seq_repo_id)
            .unwrap()
            .into_iter()
            .map(|f| (f.path, f.blob_hash, f.lang, f.size))
            .collect();
        let mut par_files: Vec<(String, String, String, u64)> = par_store
            .list_files(par_repo_id)
            .unwrap()
            .into_iter()
            .map(|f| (f.path, f.blob_hash, f.lang, f.size))
            .collect();
        seq_files.sort();
        par_files.sort();
        assert_eq!(
            seq_files, par_files,
            "files rows must match as a SET regardless of walk shape"
        );
        assert!(
            seq_files.len() >= 4,
            "fixture sanity: expected at least 4 files rows, got {seq_files:?}"
        );

        // --- compare: symbols + highlights per distinct blob_hash (the
        // dup pair shares ONE blob_hash, so this also proves the claim/
        // dedup path never produced two divergent derivations for it) ---
        let mut blob_hashes: Vec<String> = seq_files.iter().map(|f| f.1.clone()).collect();
        blob_hashes.sort();
        blob_hashes.dedup();
        for blob_hash in blob_hashes {
            let lang = seq_files
                .iter()
                .find(|f| f.1 == blob_hash)
                .map(|f| f.2.clone())
                .unwrap();
            let Some(info) = lang::for_id(&lang) else {
                continue;
            };
            let seq_symbols = seq_store
                .symbols_for_blob(&blob_hash, info.symbol_salt)
                .unwrap();
            let par_symbols = par_store
                .symbols_for_blob(&blob_hash, info.symbol_salt)
                .unwrap();
            assert_eq!(
                seq_symbols, par_symbols,
                "symbols must match for blob_hash {blob_hash} ({lang})"
            );
            let seq_highlights = seq_store
                .highlights_for_blob(&blob_hash, info.highlight_salt)
                .unwrap();
            let par_highlights = par_store
                .highlights_for_blob(&blob_hash, info.highlight_salt)
                .unwrap();
            assert_eq!(
                seq_highlights, par_highlights,
                "highlights must match for blob_hash {blob_hash} ({lang})"
            );
        }
    }
}
