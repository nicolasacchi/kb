//! Live-mirror watcher (W1.4) — kb-code design doc ADR-3: "watch `.git`,
//! distrust file events, reconcile-don't-replay on git operations."
//!
//! Three sub-steps, one per submodule:
//! - **(a) [`watchset`]** — which paths get registered with `notify`, and
//!   with what recursion mode (the working tree, gitignore-aware pruned,
//!   plus the worktree-correct git-internals set), and which working-tree
//!   events are DROPPED before the sink (`watchset::event_skip_patterns` —
//!   git-ignored directory churn like `.claude/worktrees/` or
//!   `apps/server/log/`, which registration's top-level-only pruning
//!   structurally cannot express).
//! - **(b) [`gate`]** — the per-repo suspend/resume state machine keyed on
//!   `rebase-merge`/`rebase-apply`/`MERGE_HEAD`/`CHERRY_PICK_HEAD`/
//!   `BISECT_LOG` markers, plus the classification that decides what a raw
//!   git-dir-domain path even means.
//! - **(c) [`reconcile`]** — on gate-exit or an idle HEAD move, one
//!   `git diff --name-status` subprocess for the committed delta plus a
//!   stat-then-hash dirty check over whatever working-tree paths were held
//!   during the operation, unioned into exactly one [`MirrorSink::full_reconcile`]
//!   call. The held buffer is always DROPPED after this, never replayed.
//!
//! # Decoupling
//!
//! This module never touches sqlite/lance — every observation crosses the
//! [`MirrorSink`] trait. The real index-backed sink (`crate::sink::
//! IndexSink`, store + `ingest`, wired into daemon boot via
//! `bind_and_spawn`) is W1.6's job; the integration matrix in
//! `tests/mirror_matrix.rs` still uses a recording sink — this module's
//! contract-level behavior (gate/reconcile/dedup) is exactly what that
//! matrix pins, independent of which sink is plugged in.
//!
//! # Suppressing a reconcile's own residual events — and the one case it can't
//!
//! A git operation writes its working-tree files FIRST and only moves
//! `HEAD` as its LAST step, so the two are never atomic with each other —
//! and `notify`'s event delivery can split them across debounce flushes
//! under load (measured: a plain `git checkout` occasionally split its
//! file-writes and its `HEAD` update across two flushes on a heavily loaded
//! box). `process_flush` processes every repo's git-dir-domain events
//! BEFORE its working-tree-domain events within a flush (the common
//! same-flush case is handled for free), and [`Reported`] extends that: for
//! [`POST_RECONCILE_QUIET`] after a reconcile (gate-exit or an idle HEAD
//! move), an event of a path that this reconcile reported, for a file that did
//! not change since, is dropped as a residue of the operation. Every other
//! event is work that goes on after the commit, and it counts at once.
//!
//! What this CANNOT catch, by construction: because the write-then-HEAD
//! order means the working-tree events for an operation can be fully
//! delivered and processed BEFORE the triggering HEAD event ever arrives,
//! there is nothing yet to suppress with — no gate transition and no
//! reconcile has happened yet that could have reported them. A plain
//! (non-marker) operation like `git checkout` therefore has no
//! PRE-signal (unlike a rebase, where the marker directory's creation
//! precedes the risky content writes and sets `suspended` before they can
//! leak — see `gate::RepoGate`). The follow-up reconcile is still always
//! authoritative and correct (it re-derives from `git diff`, not from
//! anything a stray event claimed), so a leaked pre-reconcile upsert is
//! REDUNDANT, never WRONG: it names a path whose on-disk content is already
//! the correct post-operation content. `tests/mirror_matrix.rs`'s checkout
//! case asserts exactly that weaker-but-real invariant (no unrelated path,
//! no repeats) rather than an unconditional zero, which is not achievable
//! under adversarial OS scheduling for an operation with no PRE-signal.
//!
//! # Directories that appear while running
//!
//! `notify` watches a new directory only after it appeared and reports
//! nothing for the files it already holds. [`scan_new_dirs`] therefore lists
//! those files once and sends them through the same skip, hold and residue
//! rules as live events. A top-level directory is first added to the watch
//! set, because the root watch is not recursive.
//!
//! # Lost events
//!
//! When the kernel queue overflows, `notify` sends one event that asks for a
//! rescan. [`recover_lost_events`] then arms the working tree again and
//! reports every tracked, untracked and deleted file to the sink.
//! [`Recoveries`] keeps recoveries apart when the queue overflows again and
//! again.
//!
//! # Unmounts
//!
//! `notify` reports an unmount as a removal of each watched directory. No file
//! was deleted, so these events are dropped and every row stays.

mod gate;
mod reconcile;
mod watchset;

pub use gate::{detect_op, OpDetail, RepoOp, MARKER_NAMES};
pub use kb_core::watcher::WatchMode;
pub(crate) use reconcile::working_tree_files;
pub use watchset::{git_dir_watch_set, working_tree_watch_set, WatchEntry};

use crate::git::GitRepo;
use anyhow::Context;
use gate::RepoGate;
use kb_core::watcher::{is_unmount, poll_debouncer_config, warn_unmounted};
use notify::event::{CreateKind, EventKind, ModifyKind, RenameMode};
use notify::RecursiveMode;
use notify_debouncer_full::{
    new_debouncer, new_debouncer_opt, DebounceEventResult, DebouncedEvent, RecommendedCache,
};
use parking_lot::Mutex;
use std::collections::{HashSet, VecDeque};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Default debounce window (`notify-debouncer-full`'s coalescing window).
pub const DEFAULT_DEBOUNCE_MS: u64 = 250;

/// Identifies one configured repo/worktree to the sink — carries enough
/// (name + canonical worktree root) for a downstream consumer (W1.6) to map
/// back to its own repo registry without re-deriving anything from a raw
/// filesystem path.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepoRef {
    pub name: String,
    pub root: PathBuf,
}

/// Decoupling contract: the watcher reports through this trait, never
/// touching sqlite/lance directly. A linked worktree and its main worktree
/// (matrix case 5) are DIFFERENT [`RepoRef`]s (different `root`s) even
/// though they share one git object database — every call names the
/// specific repo it's about.
pub trait MirrorSink: Send + Sync + 'static {
    /// This working-tree path should be (re)indexed — a plain edit, or one
    /// leaf of a reconcile's uncommitted-dirty set.
    fn upsert_path(&self, repo: &RepoRef, path: &Path);
    /// This working-tree path was removed: a file, or a directory with all it
    /// held. Something may be there again by now, so the disk decides.
    fn remove_path(&self, repo: &RepoRef, path: &Path);
    /// These paths were removed under a directory whose events are dropped.
    /// Such a path normally has nothing stored, so a sink that finds nothing
    /// does nothing.
    fn remove_skipped_paths(&self, _repo: &RepoRef, _paths: Vec<PathBuf>) {}
    /// `repo`'s resolved HEAD changed from `old` to `new`. `old` is `None`
    /// only at true startup (no prior observation exists yet). Always
    /// followed by exactly one [`Self::full_reconcile`] call for the same
    /// operation.
    fn head_moved(&self, repo: &RepoRef, old: Option<gix::ObjectId>, new: gix::ObjectId);
    /// The authoritative delta for one completed operation (gate-exit, an
    /// idle HEAD move, or the startup bootstrap) — union of the committed
    /// `git diff` delta and the uncommitted dirty check. Both `changed` and
    /// `removed` are repo-relative paths. Never a replay of intermediate
    /// per-file events; this is the ONLY call for that operation's delta.
    fn full_reconcile(&self, repo: &RepoRef, changed: Vec<PathBuf>, removed: Vec<PathBuf>);
}

/// One repo the watcher should mirror.
#[derive(Debug, Clone)]
pub struct RepoWatchConfig {
    pub name: String,
    /// Canonical worktree root (mirrors `kb-code.toml`'s own
    /// `resolve_repos` convention, invariant #27) — `GitRepo::open` is
    /// called on this path directly.
    pub root: PathBuf,
}

#[derive(Debug, Clone)]
pub struct MirrorConfig {
    pub repos: Vec<RepoWatchConfig>,
    pub debounce: Duration,
    pub mode: WatchMode,
    pub poll_interval: Duration,
}

impl MirrorConfig {
    pub fn new(repos: Vec<RepoWatchConfig>) -> Self {
        Self {
            repos,
            debounce: Duration::from_millis(DEFAULT_DEBOUNCE_MS),
            mode: WatchMode::default(),
            poll_interval: Duration::from_millis(kb_core::watcher::DEFAULT_POLL_INTERVAL_MS),
        }
    }

    pub fn with_mode(mut self, mode: WatchMode) -> Self {
        self.mode = mode;
        self
    }

    pub fn with_debounce(mut self, debounce: Duration) -> Self {
        self.debounce = debounce;
        self
    }

    pub fn with_poll_interval(mut self, interval: Duration) -> Self {
        self.poll_interval = interval;
        self
    }
}

/// Parse `kb-code.toml`'s `[watcher] mode` — vocabulary is
/// `"auto"|"notify"|"poll"` (deliberately distinct from `kb_core::watcher`'s
/// own `"auto"|"native"|"poll"`: "notify" names the backend crate this
/// daemon actually links, which reads clearer in kb-code's own config than
/// kb's historical "native"). Unknown/empty falls back to `Auto` with a
/// warning, same shape as `kb_core::watcher::WatchMode::parse`.
pub fn parse_watch_mode(s: &str) -> WatchMode {
    match s.trim().to_ascii_lowercase().as_str() {
        "poll" => WatchMode::Poll,
        "notify" => WatchMode::Native,
        "auto" | "" => WatchMode::Auto,
        other => {
            tracing::warn!(
                value = %other,
                "unrecognised [watcher] mode; falling back to \"auto\" (valid: auto|notify|poll)",
            );
            WatchMode::Auto
        }
    }
}

/// Active watcher — drop the value to stop watching (mirrors
/// `kb_core::watcher::Watcher`'s RAII shape).
pub struct MirrorWatcher {
    _debouncer: Arc<Mutex<HeldDebouncer>>,
    _drain_thread: std::thread::JoinHandle<()>,
    armed: Arc<OnceLock<()>>,
}

enum HeldDebouncer {
    Native(notify_debouncer_full::Debouncer<notify::RecommendedWatcher, RecommendedCache>),
    Poll(notify_debouncer_full::Debouncer<notify::PollWatcher, RecommendedCache>),
}

impl HeldDebouncer {
    fn arm(&mut self, entries: &[WatchEntry]) {
        match self {
            HeldDebouncer::Native(d) => arm_entries(d, entries),
            HeldDebouncer::Poll(d) => arm_entries(d, entries),
        }
    }
}

/// The drain thread's access to the running debouncer. Weak, because the
/// thread ends only when the debouncer is dropped with [`MirrorWatcher`].
struct WatchHandle(Weak<Mutex<HeldDebouncer>>);

impl WatchHandle {
    /// Run `f` on the debouncer, or do nothing when it is already dropped.
    fn with(&self, f: impl FnOnce(&mut HeldDebouncer)) {
        if let Some(debouncer) = self.0.upgrade() {
            f(&mut debouncer.lock());
        }
    }

    fn arm(&self, entries: &[WatchEntry]) {
        self.with(|held| held.arm(entries));
    }

    /// Drop the watch of a removed top-level directory. Only the poll
    /// backend needs it: it reports an error on every pass for a watched
    /// path that is gone, while the native one drops the watch itself.
    fn forget(&self, path: &Path) {
        self.with(|held| {
            if let HeldDebouncer::Poll(d) = held {
                // Fails for a path that was a file, which has no watch.
                let _ = d.unwatch(path);
            }
        });
    }

    /// Return once the native backend has watched every directory whose
    /// creation it already reported. It adds those watches after it read the
    /// whole queue and answers requests only then; this request changes
    /// nothing.
    fn catch_up(&self) {
        self.with(|held| {
            if let HeldDebouncer::Native(d) = held {
                let _ = d.configure(notify::Config::default());
            }
        });
    }
}

impl MirrorWatcher {
    /// Start watching. Spawns a dedicated `std::thread` (not a tokio worker —
    /// the sink's calls are plain sync fns, and `gix::Repository` isn't
    /// `Send`, so each repo's `GitRepo` is opened fresh ON that thread, never
    /// moved into it) that computes the watch-set, arms the debouncer, runs
    /// the startup reconcile and then drains live events for the lifetime of
    /// the returned guard.
    ///
    /// Arming reads every directory of every repo, a minute from a cold disk,
    /// so it is not done before this returns: see [`Self::wait_armed`]. The
    /// reconcile comes after it and finds what changed in between.
    pub fn start(config: MirrorConfig, sink: Arc<dyn MirrorSink>) -> anyhow::Result<Self> {
        // Resolve git_dir/common_dir per repo up front on the CALLING
        // thread (a transient GitRepo — dropped before the spawn below, so
        // its non-`Send` `gix::Repository` never has to cross the thread
        // boundary). A repo that fails to open is skipped with a warning
        // rather than failing the whole watcher (mirrors kb-core's A2
        // tolerate-and-continue boot posture).
        let mut boot: Vec<(RepoWatchConfig, PathBuf, PathBuf)> = Vec::new();
        for repo in &config.repos {
            match GitRepo::open(&repo.root) {
                Ok(g) => boot.push((
                    repo.clone(),
                    g.git_dir().to_path_buf(),
                    g.common_dir().to_path_buf(),
                )),
                Err(e) => {
                    tracing::warn!(
                        name = %repo.name, path = %repo.root.display(), error = %e,
                        "mirror watcher: repo does not open — skipping",
                    );
                }
            }
        }

        let mut entries = Vec::new();
        for (repo, git_dir, common_dir) in &boot {
            entries.push(WatchEntry {
                path: repo.root.clone(),
                recursive: false,
            });
            entries.extend(watchset::git_dir_watch_set(git_dir, common_dir));
        }
        let (debouncer, rx) = new_held_debouncer(&config)?;
        let debouncer = Arc::new(Mutex::new(debouncer));
        let watches = WatchHandle(Arc::downgrade(&debouncer));
        let settle = config.debounce * 2;

        let armed = Arc::new(OnceLock::new());
        let on_armed = armed.clone();
        let drain_thread = std::thread::Builder::new()
            .name("kb-code-mirror".to_string())
            .spawn(move || {
                watches.arm(&watchset::dedup(entries));
                // Listed after the roots are watched, so a top-level directory
                // that appears in between is seen by one of the two.
                for (repo, ..) in &boot {
                    let mut dirs = watchset::working_tree_watch_set(&repo.root);
                    dirs.retain(|entry| entry.recursive);
                    watches.arm(&dirs);
                }
                let _ = on_armed.set(());
                drain_loop(rx, boot, sink, watches, settle)
            })
            .context("mirror watcher thread spawn")?;

        Ok(Self {
            _debouncer: debouncer,
            _drain_thread: drain_thread,
            armed,
        })
    }

    /// Block until every repo is watched. A test that changes a file right
    /// after the start needs it.
    pub fn wait_armed(&self) {
        self.armed.wait();
    }
}

fn new_held_debouncer(
    config: &MirrorConfig,
) -> anyhow::Result<(
    HeldDebouncer,
    std::sync::mpsc::Receiver<DebounceEventResult>,
)> {
    let (tx, rx) = std::sync::mpsc::channel::<DebounceEventResult>();
    let debouncer = if config.mode == WatchMode::Poll {
        let d = new_debouncer_opt::<_, notify::PollWatcher, _>(
            poll_debouncer_config(config.debounce, config.poll_interval),
            tx,
            RecommendedCache::new(),
        )
        .context("notify poll debouncer init")?;
        HeldDebouncer::Poll(d)
    } else {
        let d = new_debouncer(config.debounce, None, tx).context("notify debouncer init")?;
        HeldDebouncer::Native(d)
    };
    Ok((debouncer, rx))
}

fn arm_entries<T: notify::Watcher>(
    debouncer: &mut notify_debouncer_full::Debouncer<T, RecommendedCache>,
    entries: &[watchset::WatchEntry],
) {
    for entry in entries {
        if !entry.path.exists() {
            // e.g. `.git/logs` before the first ref update on a freshly
            // `git init`'d repo — the HEAD file itself (also watched, via
            // the parent `git_dir` entry) still catches subsequent moves;
            // reconcile is the backstop regardless.
            tracing::debug!(
                path = %entry.path.display(),
                "mirror watcher: watch path does not exist yet — skipping",
            );
            continue;
        }
        let mode = if entry.recursive {
            RecursiveMode::Recursive
        } else {
            RecursiveMode::NonRecursive
        };
        if let Err(e) = debouncer.watch(&entry.path, mode) {
            tracing::warn!(
                path = %entry.path.display(), error = %e,
                "mirror watcher: failed to arm watch",
            );
        }
    }
}

/// A reconcile's own delta is authoritative for the operation that
/// triggered it, but a residual working-tree event from that SAME
/// operation can arrive in a LATER debounce flush than the one that
/// contained the HEAD move/gate-exit (under load, or simply because a
/// real git operation's writes aren't atomic with its HEAD update) — see
/// the module doc's "same-flush coalescing" note. [`Reported`] bridges
/// that gap: until this long after the reconcile it knows which events are
/// already covered, so they are not replayed as individual upserts/removes.
/// This is best-effort NOISE SUPPRESSION: a residual event arriving after
/// this time still lands on an already-correct path (the reconcile
/// already reported it), so the worst case is a redundant, harmless
/// re-upsert — never a wrong or missing path. Under adversarial scheduling
/// (a starved git process can, in principle, take arbitrarily long between
/// writing files and updating `HEAD`) no finite window eliminates that
/// redundant re-upsert entirely; this value is sized for real local git
/// operations under ordinary load, not as a hard guarantee.
const POST_RECONCILE_QUIET: Duration = Duration::from_millis(3000);

/// File times come from a clock that only moves every few milliseconds, so a
/// file changed this shortly before a reconcile may as well have changed after
/// it began.
const FILE_CLOCK_SLACK: Duration = Duration::from_millis(50);

/// What the last reconcile handed to the sink.
struct Reported {
    /// See [`POST_RECONCILE_QUIET`].
    until: Instant,
    /// A file that did not change since then is as the reconcile saw it.
    before: SystemTime,
    changed: HashSet<PathBuf>,
    removed: HashSet<PathBuf>,
}

impl Reported {
    /// `began`: when the reconcile started to look at the repo.
    fn new(began: SystemTime, changed: &[PathBuf], removed: &[PathBuf]) -> Self {
        Self {
            until: Instant::now() + POST_RECONCILE_QUIET,
            before: began - FILE_CLOCK_SLACK,
            changed: changed.iter().cloned().collect(),
            removed: removed.iter().cloned().collect(),
        }
    }

    /// Did the reconcile report `path` as it is on disk now?
    fn covers(&self, root: &Path, path: &Path) -> bool {
        let Ok(rel) = path.strip_prefix(root) else {
            return false;
        };
        match path.symlink_metadata() {
            Ok(meta) => {
                self.changed.contains(rel) && !meta.is_dir() && changed_at(&meta) < self.before
            }
            Err(_) => self.removed.contains(rel) && is_gone(path),
        }
    }
}

/// When a file last changed in any way: its content, its name or its mode. Not
/// the mtime, which a file that is moved or copied into place can keep.
#[cfg(unix)]
fn changed_at(meta: &std::fs::Metadata) -> SystemTime {
    use std::os::unix::fs::MetadataExt;
    let secs = u64::try_from(meta.ctime()).unwrap_or(0);
    let nanos = u32::try_from(meta.ctime_nsec()).unwrap_or(0);
    UNIX_EPOCH + Duration::new(secs, nanos)
}

/// Unknown there, so no event counts as an echo.
#[cfg(not(unix))]
fn changed_at(_meta: &std::fs::Metadata) -> SystemTime {
    SystemTime::now()
}

/// An overflow reported this soon after a recovery is put down to it: arming
/// keeps the queue waiting.
const RECOVERY_ECHO: Duration = Duration::from_secs(1);
/// Pause between the end of a recovery and the next one.
const RECOVERY_PAUSE: Duration = Duration::from_secs(10);

/// Decides when lost events are recovered.
///
/// Arming reads every directory of a tree, on the one thread that also
/// handles the queue. So changes that come while a large tree is armed can
/// overflow it. Such an overflow is answered without arming.
#[derive(Default)]
struct Recoveries {
    /// When the latest overflow without an answer was reported.
    lost_at: Option<Instant>,
    /// Start and end of the last recovery.
    last: Option<(Instant, Instant)>,
}

impl Recoveries {
    /// Note an overflow. One from before the last recovery started is
    /// already answered by it.
    fn request(&mut self, lost_at: Instant) {
        if self.last.is_none_or(|(started, _)| lost_at > started) {
            self.lost_at = self.lost_at.max(Some(lost_at));
        }
    }

    /// When the next recovery is due, and whether it arms the watches.
    fn pending(&self) -> Option<(Instant, bool)> {
        let lost_at = self.lost_at?;
        Some(match self.last {
            None => (lost_at, true),
            Some((_, ended)) => (ended + RECOVERY_PAUSE, lost_at > ended + RECOVERY_ECHO),
        })
    }

    /// Start the recovery that is due at `now`, if any, and return whether
    /// it arms the watches.
    fn start(&mut self, now: Instant) -> Option<bool> {
        let (_, arm) = self.pending().filter(|(due, _)| *due <= now)?;
        self.lost_at = None;
        self.last = Some((now, now));
        Some(arm)
    }

    fn finish(&mut self, now: Instant) {
        if let Some((_, ended)) = &mut self.last {
            *ended = now;
        }
    }
}

/// Per-repo mutable runtime state — the gate plus whatever's needed to act
/// on it (the repo's own paths, the dirty-check cache, what the last
/// reconcile reported, the working-tree event skip patterns, and whether
/// events were lost since the last reconcile).
struct RepoRuntime {
    repo_ref: RepoRef,
    git_dir: PathBuf,
    common_dir: PathBuf,
    gate: RepoGate,
    dirty_cache: reconcile::DirtyCache,
    reported: Option<Reported>,
    /// Working-tree events under these path patterns are dropped before
    /// they can reach the sink (see `watchset::event_skip_patterns`'s doc —
    /// git-ignored directory churn: agent-session worktrees, log/, tmp/,
    /// nested build output). Read at watcher start and again before new
    /// directories are listed, so a directory ignored a moment before it was
    /// created is not indexed. Any other `.gitignore` edit takes effect at
    /// the next of these reads.
    event_skips: Vec<String>,
    /// The kernel dropped events, so the next reconcile looks at every file.
    events_lost: bool,
}

impl RepoRuntime {
    fn new(repo_ref: RepoRef, git_dir: PathBuf, common_dir: PathBuf) -> Self {
        let event_skips = watchset::event_skip_patterns(&repo_ref.root);
        Self {
            repo_ref,
            git_dir,
            common_dir,
            gate: RepoGate::new(),
            dirty_cache: reconcile::DirtyCache::new(),
            reported: None,
            event_skips,
            events_lost: false,
        }
    }

    /// Is an event of `path` only an echo of the operation reconciled last?
    fn is_residue(&self, path: &Path) -> bool {
        self.reported
            .as_ref()
            .is_some_and(|reported| reported.covers(&self.repo_ref.root, path))
    }
}

fn drain_loop(
    rx: std::sync::mpsc::Receiver<DebounceEventResult>,
    boot: Vec<(RepoWatchConfig, PathBuf, PathBuf)>,
    sink: Arc<dyn MirrorSink>,
    watches: WatchHandle,
    settle: Duration,
) {
    let mut runtimes: Vec<RepoRuntime> = Vec::new();
    for (cfg, git_dir, common_dir) in boot {
        let repo_ref = RepoRef {
            name: cfg.name.clone(),
            root: cfg.root.clone(),
        };
        match GitRepo::open(&cfg.root) {
            Ok(repo) => {
                let mut rt = RepoRuntime::new(repo_ref, git_dir, common_dir);
                // Startup does an initial full reconcile per repo — "HEAD
                // tree vs nothing = everything, but expressed as the same
                // call" (`committed_delta`'s `old = None` shape).
                startup_reconcile(&mut rt, &repo, sink.as_ref());
                runtimes.push(rt);
            }
            Err(e) => tracing::warn!(
                name = %cfg.name, error = %e,
                "mirror watcher: repo failed to reopen on drain thread",
            ),
        }
    }

    // Files from a scan, with the time to look at them again.
    let mut unsettled: VecDeque<(Instant, Vec<(usize, PathBuf)>)> = VecDeque::new();
    let mut recoveries = Recoveries::default();
    loop {
        while unsettled
            .front()
            .is_some_and(|(due, _)| *due <= Instant::now())
        {
            if let Some((_, files)) = unsettled.pop_front() {
                report_vanished(&mut runtimes, files, sink.as_ref());
            }
        }
        if let Some(arm) = recoveries.start(Instant::now()) {
            tracing::warn!(
                arm,
                "mirror watcher: the event queue overflowed; reconciling every repo",
            );
            for rt in &mut runtimes {
                recover_lost_events(rt, sink.as_ref(), &watches, arm);
            }
            recoveries.finish(Instant::now());
        }
        let recheck = unsettled.front().map(|(due, _)| *due);
        let recovery = recoveries.pending().map(|(due, _)| due);
        let result = match recheck.into_iter().chain(recovery).min() {
            Some(due) => match rx.recv_timeout(due.saturating_duration_since(Instant::now())) {
                Ok(result) => result,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            },
            None => match rx.recv() {
                Ok(result) => result,
                Err(_) => break,
            },
        };
        match result {
            Ok(events) => {
                let overflows = events.iter().filter(|event| event.need_rescan());
                if let Some(lost_at) = overflows.map(|event| event.time).max() {
                    recoveries.request(lost_at);
                }
                let scanned = process_flush(&mut runtimes, events, sink.as_ref(), &watches);
                if !scanned.is_empty() {
                    unsettled.push_back((Instant::now() + settle, scanned));
                }
            }
            Err(errors) => {
                for e in errors {
                    tracing::warn!(error = %e, "mirror watcher error");
                }
            }
        }
    }
    if watches.0.strong_count() == 0 {
        // Its owner dropped the debouncer: a normal stop.
        tracing::info!("mirror watcher stopped");
        return;
    }
    tracing::error!(
        "mirror watcher drain thread exiting (debouncer channel disconnected); no more live \
         events will be observed for any configured repo",
    );
}

fn startup_reconcile(rt: &mut RepoRuntime, repo: &GitRepo, sink: &dyn MirrorSink) {
    let Ok(new_head) = repo.resolve("HEAD") else {
        // Unborn HEAD (freshly `git init`'d, zero commits) — nothing to
        // reconcile; the first real commit will surface as an ordinary
        // idle HEAD move.
        tracing::debug!(
            repo = %rt.repo_ref.name,
            "mirror watcher: unborn HEAD at startup — nothing to reconcile yet",
        );
        return;
    };
    sink.head_moved(&rt.repo_ref, None, new_head);
    let (changed, _removed) = reconcile::committed_delta(repo, &rt.repo_ref.root, None, new_head);
    sink.full_reconcile(&rt.repo_ref, changed, Vec::new());
    rt.gate.last_head = Some(new_head);
}

/// Route + process one debounced flush. Every repo's git-dir-domain events
/// are handled BEFORE any working-tree-domain event in the SAME flush (see
/// the module doc) so a same-flush HEAD move/gate-exit can suppress that
/// flush's own working-tree events instead of emitting them individually.
///
/// Both domains are deduped by `(repo, path)` before processing — a single
/// `notify-debouncer-full` flush can legitimately carry MORE than one raw
/// event for the same path even after its own internal coalescing (e.g. a
/// checkout's content overwrite landing as separate `Data`/`Metadata`
/// kinds); without this, "each path reported once" (matrix case 1's burst
/// property) would only hold by accident of how many raw events the
/// backend happened to emit for a given operation. Last-write-wins per
/// path within the flush (a final Remove beats an earlier Touched, and
/// vice versa) — order-preserving so ties resolve the same way the events
/// themselves arrived.
///
/// A path that was removed and is there again is reported as removed first:
/// a new directory may lack files of the old one.
///
/// Returns the files that only a scan of a new directory reported, for
/// [`report_vanished`].
fn process_flush(
    runtimes: &mut [RepoRuntime],
    events: Vec<DebouncedEvent>,
    sink: &dyn MirrorSink,
    watches: &WatchHandle,
) -> Vec<(usize, PathBuf)> {
    // Order-preserving dedup by `(repo idx, path)` for BOTH domains: `order`
    // gets a push only the FIRST time a key is seen (the `seen`/`latest` map
    // is the dedup gate), preserving arrival order. This is NOT a cosmetic
    // choice for `git_dir_order` — a sort-based dedup was tried and reverted:
    // when a marker's creation (e.g. `git_dir/rebase-merge`) and a HEAD
    // write land in the SAME flush, their ARRIVAL order is exactly what
    // decides whether the HEAD write is seen while suspended or not (ADR-3's
    // "index zero of a rebase's N intermediate states" — a rebase's very
    // FIRST internal step is itself a HEAD move, and it must be seen as
    // already-suspended). Sorting by path (`"HEAD" < "rebase-merge"`
    // lexicographically) would silently process the HEAD write BEFORE the
    // marker that should have suspended it. `wt_latest` last-write-wins per
    // path within the flush (a final Remove beats an earlier Touched, and
    // vice versa) — also order-preserving.
    let mut git_dir_order: Vec<(usize, PathBuf)> = Vec::new();
    let mut git_dir_seen: std::collections::HashSet<(usize, PathBuf)> =
        std::collections::HashSet::new();
    let mut wt_order: Vec<(usize, PathBuf)> = Vec::new();
    let mut wt_latest: std::collections::HashMap<(usize, PathBuf), Seen> =
        std::collections::HashMap::new();
    let mut new_dirs: Vec<(usize, PathBuf)> = Vec::new();

    warn_unmounted(&events);
    for event in &events {
        let adds_entry = may_add_dir(&event.kind);
        for (path, op) in classify_event_paths(&event.event) {
            let dir = (adds_entry && op == PathOp::Touched).then(|| path.clone());
            let owner = route_path(
                runtimes,
                path,
                op,
                &mut git_dir_order,
                &mut git_dir_seen,
                &mut wt_order,
                &mut wt_latest,
            );
            if let (Some(idx), Some(dir)) = (owner, dir) {
                // The patterns come before the disk: they cost no system
                // call, and an install creates thousands of ignored
                // directories. The root itself is not a new directory, also
                // when it was gone for a moment.
                let rt = &runtimes[idx];
                if dir != rt.repo_ref.root && !is_dir_skipped(rt, &dir) && is_real_dir(&dir) {
                    new_dirs.push((idx, dir));
                }
            }
        }
    }

    for (idx, path) in git_dir_order {
        handle_git_dir_event(&mut runtimes[idx], &path, sink);
    }

    let now = Instant::now();
    for rt in runtimes.iter_mut() {
        rt.reported.take_if(|reported| reported.until <= now);
    }

    let mut upserts: Vec<(usize, PathBuf)> = Vec::new();
    let mut skipped_removes: Vec<(usize, PathBuf)> = Vec::new();
    let first_scanned = wt_order.len();
    for key in scan_new_dirs(runtimes, new_dirs, watches) {
        note_seen(&mut wt_order, &mut wt_latest, key, false);
    }

    for key in &wt_order {
        let seen = wt_latest[key];
        let (idx, path) = key;
        let rt = &mut runtimes[*idx];
        // Before the skip check, because a directory can become ignored
        // after it was watched. One that is back keeps its watch.
        let top_level = path.parent() == Some(rt.repo_ref.root.as_path());
        if seen.removed && top_level && is_gone(path) && !is_real_dir(path) {
            watches.forget(path);
        }
        if is_event_skipped(rt, path) {
            // Git-ignored directory churn (agent-session worktrees, log/,
            // tmp/, nested build output — see `watchset::event_skip_patterns`).
            // Dropped BEFORE the suspended/residue dispatch below: ignored
            // churn must neither reach the sink NOR fill the gate's held
            // buffer (which would only make the next reconcile's dirty
            // check stat-and-hash paths git will never report). Filtered
            // here rather than at watch registration because registration
            // can only express "skip this TOP-LEVEL dir" — never
            // `.claude/worktrees/` or `apps/server/log/`.
            //
            // A removal still counts, for a row stored before the directory
            // was ignored or for a tracked file inside it.
            if seen.removed && !rt.gate.suspended {
                skipped_removes.push(key.clone());
            }
            continue;
        }
        if rt.gate.suspended {
            // Held — deduped by path, dropped (never replayed) at the next
            // reconcile.
            rt.gate.held.insert(path.clone());
            continue;
        }
        if rt.is_residue(path) {
            tracing::trace!(
                repo = %rt.repo_ref.name, path = %path.display(),
                "mirror watcher: dropping a working-tree event that the last reconcile \
                 already reported",
            );
            continue;
        }
        if seen.was_removed {
            sink.remove_path(&rt.repo_ref, path);
        }
        if seen.removed {
            continue;
        }
        if path.is_dir() {
            // A directory's own mtime bump (PollWatcher notices a child was
            // added/removed and re-stats the parent too) is not a file
            // content event — never a valid upsert candidate. A REMOVE is
            // exempt from this check by construction: the path is already
            // gone, so `is_dir()` can't observe anything meaningful anyway.
            tracing::trace!(
                repo = %rt.repo_ref.name, path = %path.display(),
                "mirror watcher: dropping a directory-path event (not a file)",
            );
        } else {
            upserts.push(key.clone());
        }
    }
    send_upserts(runtimes, &upserts, sink);
    send_skipped_removes(runtimes, skipped_removes, sink);
    wt_order.split_off(first_scanned)
}

/// Send the files git does not ignore. [`is_event_skipped`] knows only the
/// plain directory rules of the root's `.gitignore`, at no cost; git is asked
/// once per repo about what is left.
fn send_upserts(runtimes: &[RepoRuntime], upserts: &[(usize, PathBuf)], sink: &dyn MirrorSink) {
    for (idx, rt) in runtimes.iter().enumerate() {
        let root = &rt.repo_ref.root;
        let paths = || upserts.iter().filter(|(i, _)| *i == idx).map(|(_, p)| p);
        let rels: Vec<&Path> = paths().filter_map(|p| p.strip_prefix(root).ok()).collect();
        let ignored = reconcile::ignored(root, &rels);
        for path in paths() {
            if path
                .strip_prefix(root)
                .is_ok_and(|rel| ignored.contains(rel))
            {
                tracing::trace!(
                    repo = %rt.repo_ref.name, path = %path.display(),
                    "mirror watcher: dropping an event of a git-ignored file",
                );
            } else {
                sink.upsert_path(&rt.repo_ref, path);
            }
        }
    }
}

/// One message per repo, and one path per removed tree: deleting a dependency
/// directory reports every file in it.
fn send_skipped_removes(
    runtimes: &[RepoRuntime],
    mut paths: Vec<(usize, PathBuf)>,
    sink: &dyn MirrorSink,
) {
    keep_outermost(&mut paths);
    for (idx, rt) in runtimes.iter().enumerate() {
        let paths: Vec<PathBuf> = paths
            .iter()
            .filter(|(i, _)| *i == idx)
            .map(|(_, path)| path.clone())
            .collect();
        if !paths.is_empty() {
            sink.remove_skipped_paths(&rt.repo_ref, paths);
        }
    }
}

/// What one flush said about a working-tree path.
#[derive(Clone, Copy)]
struct Seen {
    /// Its last event was a remove.
    removed: bool,
    /// Any of its events was a remove.
    was_removed: bool,
}

fn note_seen(
    order: &mut Vec<(usize, PathBuf)>,
    latest: &mut std::collections::HashMap<(usize, PathBuf), Seen>,
    key: (usize, PathBuf),
    removed: bool,
) {
    if let Some(seen) = latest.get_mut(&key) {
        seen.removed = removed;
        seen.was_removed |= removed;
    } else {
        order.push(key.clone());
        let was_removed = removed;
        latest.insert(
            key,
            Seen {
                removed,
                was_removed,
            },
        );
    }
}

/// No file is at `path` any more. An error that does not say so, such as a
/// missing permission, counts as still there.
pub(crate) fn is_gone(path: &Path) -> bool {
    match path.symlink_metadata() {
        Ok(meta) => !meta.is_file(),
        Err(e) => matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory),
    }
}

/// Whether an event of this kind can put a directory in place.
fn may_add_dir(kind: &EventKind) -> bool {
    match kind {
        EventKind::Create(kind) => *kind != CreateKind::File,
        EventKind::Modify(ModifyKind::Name(_)) => true,
        _ => false,
    }
}

/// A directory itself, not a link to one.
fn is_real_dir(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|meta| meta.is_dir())
}

/// Watch the directories that appeared in one flush where the watch set does
/// not cover them, and return the files they already hold. Each directory is
/// read at most once per flush.
fn scan_new_dirs(
    runtimes: &mut [RepoRuntime],
    mut dirs: Vec<(usize, PathBuf)>,
    watches: &WatchHandle,
) -> Vec<(usize, PathBuf)> {
    if dirs.is_empty() {
        return Vec::new();
    }
    keep_outermost(&mut dirs);
    // The watches come before the listing, so a file written in between is
    // seen by one of them.
    watches.catch_up();

    let mut files = Vec::new();
    let mut refreshed = None;
    for (idx, dir) in dirs {
        let rt = &mut runtimes[idx];
        if refreshed != Some(idx) {
            rt.event_skips = watchset::event_skip_patterns(&rt.repo_ref.root);
            refreshed = Some(idx);
        }
        if !belongs_to_repo(rt, &dir) {
            continue;
        }
        if dir.parent() == Some(rt.repo_ref.root.as_path()) {
            watches.arm(&[WatchEntry {
                path: dir.clone(),
                recursive: true,
            }]);
        }
        let found = watchset::files_under(dir, |sub| {
            is_dir_skipped(rt, sub) || watchset::is_foreign_dir(sub)
        });
        files.extend(found.into_iter().map(|file| (idx, file)));
    }
    files
}

/// Drop every directory that lies inside another one of the same repo.
fn keep_outermost(dirs: &mut Vec<(usize, PathBuf)>) {
    // Paths order by component, so a directory sorts right before its
    // descendants.
    dirs.sort();
    dirs.dedup_by(|dir, kept| dir.0 == kept.0 && dir.1.starts_with(&kept.1));
}

/// Whether the files of `dir` are this repo's own: nothing on the way down
/// from the root is ignored, a link, or a checkout of its own.
fn belongs_to_repo(rt: &RepoRuntime, dir: &Path) -> bool {
    let Ok(rel) = dir.strip_prefix(&rt.repo_ref.root) else {
        return false;
    };
    if is_dir_skipped(rt, dir) {
        return false;
    }
    let mut at = rt.repo_ref.root.clone();
    rel.components().all(|part| {
        at.push(part);
        is_real_dir(&at) && !watchset::is_foreign_dir(&at)
    })
}

/// Report scanned files that are gone again. Their directory may have no
/// watch, when the limit of watches is reached for example, and then no event
/// tells that they went.
fn report_vanished(
    runtimes: &mut [RepoRuntime],
    files: Vec<(usize, PathBuf)>,
    sink: &dyn MirrorSink,
) {
    for (idx, path) in files {
        if !is_gone(&path) {
            continue;
        }
        let rt = &mut runtimes[idx];
        if rt.gate.suspended {
            rt.gate.held.insert(path);
        } else {
            sink.remove_path(&rt.repo_ref, &path);
        }
    }
}

/// The kernel dropped events, so any of them may be missing: a new
/// directory, a HEAD move, a marker or an edit. During a git operation the
/// reconcile waits for its end, as always. See [`Recoveries`] for `arm`.
fn recover_lost_events(
    rt: &mut RepoRuntime,
    sink: &dyn MirrorSink,
    watches: &WatchHandle,
    arm: bool,
) {
    if arm {
        watches.arm(&working_tree_watch_set(&rt.repo_ref.root));
    }
    rt.events_lost = true;
    rt.gate.suspended = gate::markers_present(&rt.git_dir);
    if !rt.gate.suspended {
        reconcile_now(rt, sink);
    }
}

/// Attribute one raw path to the repo(s)/domain it belongs to. Git-dir
/// domain (private `git_dir` OR shared `common_dir`) is checked first and
/// can match MULTIPLE repos (the linked-worktree shared-common-dir shape);
/// working-tree domain picks exactly one owner — the longest-prefix
/// `root` match, so a pathologically nested repo root doesn't double-count.
/// Returns that owner, or `None` for a git-dir path and a path of no repo.
fn route_path(
    runtimes: &[RepoRuntime],
    path: PathBuf,
    op: PathOp,
    git_dir_order: &mut Vec<(usize, PathBuf)>,
    git_dir_seen: &mut std::collections::HashSet<(usize, PathBuf)>,
    wt_order: &mut Vec<(usize, PathBuf)>,
    wt_latest: &mut std::collections::HashMap<(usize, PathBuf), Seen>,
) -> Option<usize> {
    let mut matched_git_dir = false;
    for (idx, rt) in runtimes.iter().enumerate() {
        if path.starts_with(&rt.git_dir) || path.starts_with(&rt.common_dir) {
            let key = (idx, path.clone());
            if git_dir_seen.insert(key.clone()) {
                git_dir_order.push(key);
            }
            matched_git_dir = true;
        }
    }
    if matched_git_dir {
        return None;
    }
    let (idx, _) = runtimes
        .iter()
        .enumerate()
        .filter(|(_, rt)| path.starts_with(&rt.repo_ref.root))
        .max_by_key(|(_, rt)| rt.repo_ref.root.as_os_str().len())?;
    note_seen(wt_order, wt_latest, (idx, path), op == PathOp::Removed);
    Some(idx)
}

/// `true` if a working-tree event for `path` (absolute) falls under one of
/// the repo's git-ignored directory patterns — see
/// `watchset::event_skip_patterns`'s doc for the grammar and the sources.
/// The match runs on the repo-relative, forward-slash path (the same
/// convention `sink::relativize` uses) via `kb_core::watcher`'s ONE
/// skip-pattern matcher, so the mirror never grows a second pattern
/// dialect. A path that doesn't strip to a repo-relative form is never
/// skipped here (it will be rejected downstream by `sink::relativize`
/// anyway).
fn is_event_skipped(rt: &RepoRuntime, path: &Path) -> bool {
    let skipped = matches_event_skip(rt, path, "");
    if skipped {
        tracing::trace!(
            repo = %rt.repo_ref.name, path = %path.display(),
            "mirror watcher: dropping working-tree event under a git-ignored directory",
        );
    }
    skipped
}

/// `true` if [`is_event_skipped`] would drop every file inside the directory
/// `dir`. An any-depth pattern matches only what lies below its directory,
/// hence the slash.
fn is_dir_skipped(rt: &RepoRuntime, dir: &Path) -> bool {
    matches_event_skip(rt, dir, "/")
}

fn matches_event_skip(rt: &RepoRuntime, path: &Path, suffix: &str) -> bool {
    let Ok(rel) = path.strip_prefix(&rt.repo_ref.root) else {
        return false;
    };
    let mut rel = rel.to_string_lossy().into_owned();
    if cfg!(windows) {
        rel = rel.replace('\\', "/");
    }
    rel.push_str(suffix);
    let basename = rel.rsplit('/').next().unwrap_or(rel.as_str());
    rt.event_skips
        .iter()
        .any(|pat| kb_core::watcher::path_matches_skip_pattern(&rel, basename, pat))
}

fn handle_git_dir_event(rt: &mut RepoRuntime, path: &Path, sink: &dyn MirrorSink) {
    match gate::classify_git_dir_path(&rt.git_dir, &rt.common_dir, path) {
        gate::GitDirSignal::IndexLockNoise | gate::GitDirSignal::Ignored => {}
        gate::GitDirSignal::Marker => {
            let now_present = gate::markers_present(&rt.git_dir);
            let was_suspended = rt.gate.suspended;
            rt.gate.suspended = now_present;
            if was_suspended && !now_present {
                // Suspended → Idle: gate-exit. Reconcile now, unconditionally
                // (even if HEAD ends up unchanged — e.g. an aborted merge —
                // the held buffer may still carry genuinely dirty paths).
                reconcile_now(rt, sink);
            }
            // Idle → Suspended: nothing else to do here — `last_head`
            // already holds the pre-op boundary (the last time this gate
            // resolved HEAD while idle).
        }
        gate::GitDirSignal::HeadCandidate => {
            if rt.gate.suspended {
                // Distrust every intermediate HEAD during an op — ADR-3:
                // "index zero of a rebase's N intermediate states."
                return;
            }
            let Ok(repo) = GitRepo::open(&rt.repo_ref.root) else {
                return;
            };
            let Ok(new_head) = repo.resolve("HEAD") else {
                return; // still unborn, or a transient resolve race
            };
            if Some(new_head) != rt.gate.last_head {
                let old = rt.gate.last_head;
                sink.head_moved(&rt.repo_ref, old, new_head);
                do_reconcile(rt, &repo, old, new_head, sink);
                rt.gate.last_head = Some(new_head);
            }
        }
    }
}

/// Gate-exit reconcile: resolve the repo's current HEAD (post-operation)
/// and reconcile against whatever it was before the op started
/// (`rt.gate.last_head`, untouched throughout the suspension).
fn reconcile_now(rt: &mut RepoRuntime, sink: &dyn MirrorSink) {
    let Ok(repo) = GitRepo::open(&rt.repo_ref.root) else {
        rt.gate.held.clear();
        return;
    };
    let new_head = repo.resolve("HEAD").ok();
    let old = rt.gate.last_head;
    match new_head {
        Some(new) => {
            if old != Some(new) {
                sink.head_moved(&rt.repo_ref, old, new);
            }
            do_reconcile(rt, &repo, old, new, sink);
            rt.gate.last_head = Some(new);
        }
        None => {
            // The op left the repo unborn (pathological — an aborted
            // rebase/cherry-pick on a repo with zero commits). Nothing to
            // diff against; drop the held buffer, the next real commit
            // will surface as an ordinary idle HEAD move.
            rt.gate.held.clear();
        }
    }
}

fn do_reconcile(
    rt: &mut RepoRuntime,
    repo: &GitRepo,
    old: Option<gix::ObjectId>,
    new: gix::ObjectId,
    sink: &dyn MirrorSink,
) {
    let began = SystemTime::now();
    let held: Vec<PathBuf> = rt.gate.held.drain().collect();
    let (mut changed, mut removed) = reconcile::committed_delta(repo, &rt.repo_ref.root, old, new);
    let (dirty_changed, dirty_removed) = reconcile::dirty_check(
        &rt.repo_ref.root,
        &held,
        &mut rt.dirty_cache,
        &changed,
        &removed,
    );
    let dirty: Vec<&Path> = dirty_changed.iter().map(PathBuf::as_path).collect();
    let ignored = reconcile::ignored(&rt.repo_ref.root, &dirty);
    // `dirty_check` left out what the committed delta already holds.
    changed.extend(dirty_changed.into_iter().filter(|p| !ignored.contains(p)));
    removed.extend(dirty_removed);
    if std::mem::take(&mut rt.events_lost) {
        // Any file may have changed unseen. The sink skips the ones whose
        // size and mtime it already knows.
        let root = &rt.repo_ref.root;
        let known: HashSet<PathBuf> = changed.iter().chain(&removed).cloned().collect();
        for rel in reconcile::working_tree_files(root) {
            let path = root.join(&rel);
            if is_event_skipped(rt, &path) {
                continue;
            }
            if is_gone(&path) {
                // Not through `removed`, which deletes without another look
                // at the disk: the file may be back by then.
                sink.remove_path(&rt.repo_ref, &path);
            } else if !known.contains(&rel) {
                changed.push(rel);
            }
        }
    }
    rt.reported = Some(Reported::new(began, &changed, &removed));
    sink.full_reconcile(&rt.repo_ref, changed, removed);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathOp {
    Touched,
    Removed,
}

/// Adapted from `kb_core::watcher::dispatch_event`'s hardened
/// Create/Modify/Rename/Remove handling (the v0.7.1 P2 stat-based
/// rename-pair disambiguation, the non-2-path `RenameMode::Both` guard) —
/// collapsed to two outcomes since [`MirrorSink`] only distinguishes
/// upsert vs remove, not create vs modify.
fn classify_event_paths(event: &notify::Event) -> Vec<(PathBuf, PathOp)> {
    match &event.kind {
        EventKind::Create(_) => touched(&event.paths),
        EventKind::Modify(ModifyKind::Data(_))
        | EventKind::Modify(ModifyKind::Metadata(_))
        | EventKind::Modify(ModifyKind::Any)
        | EventKind::Modify(ModifyKind::Other) => touched(&event.paths),
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) if event.paths.len() == 2 => {
            let (a, b) = (&event.paths[0], &event.paths[1]);
            let (delete, create) = match (a.exists(), b.exists()) {
                (true, false) => (b, a),
                (false, true) => (a, b),
                _ => (a, b),
            };
            vec![
                (delete.clone(), PathOp::Removed),
                (create.clone(), PathOp::Touched),
            ]
        }
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => {
            tracing::warn!(
                paths = ?event.paths,
                "mirror watcher: dropping RenameMode::Both with non-2 path count",
            );
            Vec::new()
        }
        EventKind::Modify(ModifyKind::Name(RenameMode::From)) => removed(&event.paths),
        EventKind::Modify(ModifyKind::Name(RenameMode::To)) => touched(&event.paths),
        // The files are out of reach, not deleted.
        EventKind::Remove(_) if is_unmount(event) => Vec::new(),
        EventKind::Remove(_) => removed(&event.paths),
        _ => Vec::new(),
    }
}

fn touched(paths: &[PathBuf]) -> Vec<(PathBuf, PathOp)> {
    paths
        .iter()
        .cloned()
        .map(|p| (p, PathOp::Touched))
        .collect()
}

fn removed(paths: &[PathBuf]) -> Vec<(PathBuf, PathOp)> {
    paths
        .iter()
        .cloned()
        .map(|p| (p, PathOp::Removed))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_watch_mode_handles_kb_code_vocabulary() {
        assert_eq!(parse_watch_mode("poll"), WatchMode::Poll);
        assert_eq!(parse_watch_mode("  NOTIFY "), WatchMode::Native);
        assert_eq!(parse_watch_mode("auto"), WatchMode::Auto);
        assert_eq!(parse_watch_mode(""), WatchMode::Auto);
        assert_eq!(parse_watch_mode("native"), WatchMode::Auto); // kb's own vocab, not kb-code's
    }

    #[test]
    fn mirror_config_defaults() {
        let cfg = MirrorConfig::new(vec![]);
        assert_eq!(cfg.debounce, Duration::from_millis(DEFAULT_DEBOUNCE_MS));
        assert_eq!(cfg.mode, WatchMode::Auto);
        assert!(cfg.repos.is_empty());
    }

    // --- working-tree event skip filter (git-ignored dir churn) -----------

    /// Minimal recording sink — the same shape `tests/mirror_matrix.rs`
    /// uses, re-declared here since integration-test helpers aren't
    /// importable from a unit test.
    #[derive(Default)]
    struct RecordingSink {
        upserts: std::sync::Mutex<Vec<PathBuf>>,
        removes: std::sync::Mutex<Vec<PathBuf>>,
        skipped_removes: std::sync::Mutex<Vec<PathBuf>>,
        reconciles: std::sync::Mutex<Vec<(Vec<PathBuf>, Vec<PathBuf>)>>,
    }

    impl RecordingSink {
        fn sorted_upserts(&self) -> Vec<PathBuf> {
            let mut upserts = self.upserts.lock().unwrap().clone();
            upserts.sort();
            upserts
        }
    }

    impl MirrorSink for RecordingSink {
        fn upsert_path(&self, _repo: &RepoRef, path: &Path) {
            self.upserts.lock().unwrap().push(path.to_path_buf());
        }
        fn remove_path(&self, _repo: &RepoRef, path: &Path) {
            self.removes.lock().unwrap().push(path.to_path_buf());
        }
        fn remove_skipped_paths(&self, _repo: &RepoRef, paths: Vec<PathBuf>) {
            self.skipped_removes.lock().unwrap().extend(paths);
        }
        fn head_moved(&self, _repo: &RepoRef, _old: Option<gix::ObjectId>, _new: gix::ObjectId) {}
        fn full_reconcile(&self, _repo: &RepoRef, changed: Vec<PathBuf>, removed: Vec<PathBuf>) {
            self.reconciles.lock().unwrap().push((changed, removed));
        }
    }

    fn runtime(root: &Path) -> RepoRuntime {
        RepoRuntime::new(
            RepoRef {
                name: "fixture".to_string(),
                root: root.to_path_buf(),
            },
            root.join(".git"),
            root.join(".git"),
        )
    }

    /// `process_flush` with no running watcher behind it.
    fn flush(
        runtimes: &mut [RepoRuntime],
        events: Vec<DebouncedEvent>,
        sink: &RecordingSink,
    ) -> Vec<(usize, PathBuf)> {
        process_flush(runtimes, events, sink, &WatchHandle(Weak::new()))
    }

    fn event(kind: EventKind, path: PathBuf) -> DebouncedEvent {
        DebouncedEvent::new(notify::Event::new(kind).add_path(path), Instant::now())
    }

    fn wt_modify_event(path: PathBuf) -> DebouncedEvent {
        event(
            EventKind::Modify(ModifyKind::Data(notify::event::DataChange::Any)),
            path,
        )
    }

    fn dir_event(path: PathBuf) -> DebouncedEvent {
        event(EventKind::Create(CreateKind::Folder), path)
    }

    fn write(path: PathBuf) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "x\n").unwrap();
    }

    #[test]
    fn process_flush_drops_events_under_git_ignored_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        // The observed shape: a multi-segment agent-worktree pattern plus a
        // bare log/ churn dir — neither expressible at watch registration.
        std::fs::write(root.join(".gitignore"), ".claude/worktrees/\nlog/\n").unwrap();
        let mut runtimes = vec![runtime(&root)];
        let sink = RecordingSink::default();

        flush(
            &mut runtimes,
            vec![
                wt_modify_event(root.join(".claude/worktrees/agent-x/src/lib.rs")),
                wt_modify_event(root.join("log/app.log")),
                wt_modify_event(root.join("src/lib.rs")),
            ],
            &sink,
        );

        assert_eq!(
            *sink.upserts.lock().unwrap(),
            vec![root.join("src/lib.rs")],
            "only the non-ignored source file may reach the sink",
        );
        assert!(sink.removes.lock().unwrap().is_empty());
    }

    #[test]
    fn process_flush_neither_holds_nor_replays_ignored_churn_during_a_git_op() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        std::fs::write(root.join(".gitignore"), ".claude/worktrees/\n").unwrap();
        let mut rt = runtime(&root);
        rt.gate.suspended = true;
        let sink = RecordingSink::default();
        let mut runtimes = vec![rt];

        flush(
            &mut runtimes,
            vec![wt_modify_event(
                root.join(".claude/worktrees/agent-x/src/lib.rs"),
            )],
            &sink,
        );

        // Not held for the post-op dirty check, not sent to the sink.
        assert!(runtimes[0].gate.held.is_empty());
        assert!(sink.upserts.lock().unwrap().is_empty());
    }

    #[test]
    fn process_flush_drops_events_under_a_submodule_working_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        // No .gitignore line covers a submodule — the `legacy/` submodule leak seen on a production host:
        // notify descends into the checked-out submodule and reports its
        // churn as ordinary working-tree events.
        std::fs::write(
            root.join(".gitmodules"),
            "[submodule \"legacy\"]\n\tpath = legacy\n\turl = https://example.com/legacy.git\n",
        )
        .unwrap();
        let mut runtimes = vec![runtime(&root)];
        let sink = RecordingSink::default();

        flush(
            &mut runtimes,
            vec![
                wt_modify_event(root.join("legacy/hotel/old.rb")),
                wt_modify_event(root.join("src/lib.rs")),
            ],
            &sink,
        );

        assert_eq!(
            *sink.upserts.lock().unwrap(),
            vec![root.join("src/lib.rs")],
            "submodule churn must not reach the sink; the gitlink leaf is reconcile's job",
        );
    }

    #[test]
    fn process_flush_asks_git_about_ignore_rules_the_patterns_do_not_know() {
        let (_tmp, root, rt) = committed_repo();
        std::fs::write(root.join(".gitignore"), "*.log\n!keep.log\n").unwrap();
        write(root.join("site/.gitignore"));
        std::fs::write(root.join("site/.gitignore"), "/dist\n").unwrap();
        write(root.join("site/dist/tracked.js"));
        git(&root, &["add", "-f", "site/dist/tracked.js"]);
        let mut runtimes = vec![rt];
        let sink = RecordingSink::default();
        let names = [
            "a.rs",
            "keep.log",
            "new.rs",
            "site/dist/bundle.js",
            "site/dist/tracked.js",
            "site/server.log",
        ];
        for name in names {
            write(root.join(name));
        }

        let events = names.map(|name| wt_modify_event(root.join(name)));
        flush(&mut runtimes, events.into(), &sink);

        let expected = ["a.rs", "keep.log", "new.rs", "site/dist/tracked.js"];
        assert_eq!(sink.sorted_upserts(), expected.map(|name| root.join(name)));
    }

    #[test]
    fn a_reconcile_leaves_out_ignored_files_that_changed_during_the_operation() {
        let (_tmp, root, mut rt) = committed_repo();
        write(root.join("site/.gitignore"));
        std::fs::write(root.join("site/.gitignore"), "dist\n").unwrap();
        write(root.join("site/dist/bundle.js"));
        write(root.join("new.rs"));
        rt.gate.held = ["site/dist/bundle.js", "new.rs"]
            .map(|name| root.join(name))
            .into_iter()
            .collect();
        let sink = RecordingSink::default();

        reconcile_now(&mut rt, &sink);

        let (changed, _) = sink.reconciles.lock().unwrap().remove(0);
        assert_eq!(changed, vec![PathBuf::from("new.rs")]);
    }

    #[test]
    fn a_removal_below_a_skipped_directory_is_reported_once_per_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let mut runtimes = vec![runtime(&root)];
        let sink = RecordingSink::default();
        let removed = |name: &str| {
            event(
                EventKind::Remove(notify::event::RemoveKind::Any),
                root.join(name),
            )
        };
        let events = || {
            vec![
                removed("node_modules/p/index.js"),
                removed("node_modules/p"),
                removed("app/target/x.o"),
            ]
        };

        flush(&mut runtimes, events(), &sink);
        assert!(sink.removes.lock().unwrap().is_empty());
        assert_eq!(
            *sink.skipped_removes.lock().unwrap(),
            vec![root.join("app/target/x.o"), root.join("node_modules/p")],
        );

        // The files may be back when the operation ends.
        sink.skipped_removes.lock().unwrap().clear();
        runtimes[0].gate.suspended = true;
        flush(&mut runtimes, events(), &sink);
        assert!(sink.skipped_removes.lock().unwrap().is_empty());
    }

    // --- directories that appear while running ----------------------------

    #[test]
    fn a_new_directory_reports_its_own_files_and_nothing_ignored_or_foreign() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let mut runtimes = vec![runtime(&root)];
        // Written after the watcher started, as a tool does that ignores a
        // directory and then creates it.
        std::fs::write(root.join(".gitignore"), "log/\n/dist\n").unwrap();
        write(root.join("new/a.rs"));
        write(root.join("new/deep/er/b.rs"));
        write(root.join("new/log/app.log"));
        write(root.join("new/node_modules/pkg/index.js"));
        write(root.join("dist/bundle.js"));
        write(root.join("node_modules/pkg/index.js"));
        // A linked worktree has a `.git` file at its top.
        write(root.join("new/checkout/.git"));
        write(root.join("new/checkout/src/lib.rs"));
        write(root.join(".venv/lib/site.py"));
        std::fs::write(root.join(".venv/.gitignore"), "# Created by venv\n*\n").unwrap();
        let sink = RecordingSink::default();

        flush(
            &mut runtimes,
            vec![
                dir_event(root.join("new")),
                dir_event(root.join("dist")),
                dir_event(root.join("node_modules")),
                dir_event(root.join(".venv")),
                // Reported on its own, without its parents in this flush.
                dir_event(root.join("new/node_modules/pkg")),
            ],
            &sink,
        );
        assert_eq!(
            sink.sorted_upserts(),
            vec![root.join("new/a.rs"), root.join("new/deep/er/b.rs")],
        );

        sink.upserts.lock().unwrap().clear();
        flush(
            &mut runtimes,
            vec![dir_event(root.join("new/checkout/src"))],
            &sink,
        );
        assert_eq!(
            sink.sorted_upserts(),
            Vec::<PathBuf>::new(),
            "a directory inside another checkout is not this repo's",
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_new_directory_is_not_listed_through_a_link() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let outside = tempfile::tempdir().unwrap();
        write(outside.path().join("sub/secret.rs"));
        write(root.join("new/a.rs"));
        std::os::unix::fs::symlink(outside.path(), root.join("new/linked")).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("linked")).unwrap();
        let mut runtimes = vec![runtime(&root)];
        let sink = RecordingSink::default();

        let scanned = flush(
            &mut runtimes,
            vec![
                dir_event(root.join("new")),
                dir_event(root.join("linked")),
                dir_event(root.join("linked/sub")),
            ],
            &sink,
        );

        assert_eq!(scanned, vec![(0, root.join("new/a.rs"))]);
    }

    #[test]
    fn keep_outermost_leaves_one_entry_per_new_tree() {
        let mut dirs: Vec<(usize, PathBuf)> = [
            (0, "/r/a/b/c"),
            (0, "/r/a-b"),
            (0, "/r/a"),
            (1, "/r/a/b"),
            (0, "/r/a/b"),
            (0, "/r/a"),
        ]
        .into_iter()
        .map(|(idx, path)| (idx, PathBuf::from(path)))
        .collect();

        keep_outermost(&mut dirs);

        assert_eq!(
            dirs,
            vec![
                (0, PathBuf::from("/r/a")),
                (0, PathBuf::from("/r/a-b")),
                (1, PathBuf::from("/r/a/b")),
            ],
        );
    }

    #[test]
    fn a_new_directory_during_a_git_op_is_held_and_one_after_it_adds_what_is_new() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        write(root.join("new/a.rs"));
        let mut runtimes = vec![runtime(&root)];
        runtimes[0].gate.suspended = true;
        let sink = RecordingSink::default();

        flush(&mut runtimes, vec![dir_event(root.join("new"))], &sink);
        assert!(
            runtimes[0].gate.held.contains(&root.join("new/a.rs")),
            "the reconcile at the end of the operation must check the file",
        );
        assert!(sink.upserts.lock().unwrap().is_empty());

        runtimes[0].gate.suspended = false;
        std::thread::sleep(FILE_CLOCK_SLACK * 2);
        let ended = SystemTime::now();
        runtimes[0].reported = Some(Reported::new(ended, &["new/a.rs".into()], &[]));
        write(root.join("new/b.rs"));
        flush(&mut runtimes, vec![dir_event(root.join("new"))], &sink);
        assert_eq!(
            sink.sorted_upserts(),
            vec![root.join("new/b.rs")],
            "the reconcile that just ran already reported the other file",
        );
    }

    /// The events of a commit and those of the work after it come within the
    /// same seconds. Only the first are old news.
    #[test]
    fn work_right_after_a_commit_counts_and_the_echo_of_the_commit_does_not() {
        let (_tmp, root, rt) = committed_repo();
        for name in ["b.rs", "c.rs", "d.rs"] {
            write(root.join(name));
        }
        git(&root, &["rm", "-q", "--cached", "a.rs"]);
        std::fs::remove_file(root.join("a.rs")).unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "c2"]);
        std::thread::sleep(FILE_CLOCK_SLACK * 2);
        let mut runtimes = vec![rt];
        let sink = RecordingSink::default();
        let removed = |name: &str| {
            event(
                EventKind::Remove(notify::event::RemoveKind::File),
                root.join(name),
            )
        };

        let echo = ["b.rs", "c.rs", "d.rs"].map(|name| wt_modify_event(root.join(name)));
        let mut events = vec![wt_modify_event(root.join(".git/HEAD")), removed("a.rs")];
        events.extend(echo.clone());
        flush(&mut runtimes, events, &sink);
        assert_eq!(sink.reconciles.lock().unwrap().len(), 1);
        flush(&mut runtimes, echo.into(), &sink);
        assert_eq!(sink.sorted_upserts(), Vec::<PathBuf>::new());
        assert!(sink.removes.lock().unwrap().is_empty());

        // An edit, a delete, a new file, a file that comes back, and one that
        // is moved in and keeps its old mtime.
        write(root.join("b.rs"));
        std::fs::remove_file(root.join("c.rs")).unwrap();
        write(root.join("new.rs"));
        write(root.join("a.rs"));
        let elsewhere = tempfile::tempdir_in(root.parent().unwrap()).unwrap();
        let old = elsewhere.path().join("old.rs");
        write(old.clone());
        let past = SystemTime::now() - Duration::from_secs(3600);
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(past)
            .unwrap();
        std::fs::rename(&old, root.join("d.rs")).unwrap();
        let written = ["a.rs", "b.rs", "d.rs", "new.rs"].map(|name| root.join(name));
        let mut events = Vec::from(written.clone().map(wt_modify_event));
        events.push(removed("c.rs"));
        flush(&mut runtimes, events, &sink);
        assert_eq!(sink.sorted_upserts(), written);
        assert_eq!(*sink.removes.lock().unwrap(), vec![root.join("c.rs")]);
    }

    #[test]
    fn a_scanned_file_that_vanished_without_an_event_is_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        write(root.join("new/kept.rs"));
        write(root.join("new/short-lived.tmp"));
        let mut runtimes = vec![runtime(&root)];
        let sink = RecordingSink::default();
        let scanned = flush(&mut runtimes, vec![dir_event(root.join("new"))], &sink);

        std::fs::remove_file(root.join("new/short-lived.tmp")).unwrap();
        report_vanished(&mut runtimes, scanned, &sink);

        assert_eq!(
            *sink.removes.lock().unwrap(),
            vec![root.join("new/short-lived.tmp")],
        );
    }

    /// A missing permission says nothing about the file. A user it does not
    /// apply to sees the file, so the result is the same for root.
    #[cfg(unix)]
    #[test]
    fn a_scanned_file_that_cannot_be_checked_is_kept() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let dir = root.join("new");
        write(dir.join("a.rs"));
        let mut runtimes = vec![runtime(&root)];
        let sink = RecordingSink::default();
        let scanned = flush(&mut runtimes, vec![dir_event(dir.clone())], &sink);

        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();
        report_vanished(&mut runtimes, scanned, &sink);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();

        assert!(sink.removes.lock().unwrap().is_empty());
    }

    #[test]
    fn a_path_removed_and_back_in_one_flush_is_reported_as_removed_too() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        write(root.join("dir/a.rs"));
        write(root.join("was-a-dir"));
        let mut runtimes = vec![runtime(&root)];
        let sink = RecordingSink::default();
        let removed = EventKind::Remove(notify::event::RemoveKind::Folder);

        flush(
            &mut runtimes,
            vec![
                event(removed, root.join("dir")),
                dir_event(root.join("dir")),
                event(removed, root.join("was-a-dir")),
                event(EventKind::Create(CreateKind::File), root.join("was-a-dir")),
            ],
            &sink,
        );

        assert_eq!(
            *sink.removes.lock().unwrap(),
            vec![root.join("dir"), root.join("was-a-dir")],
        );
        assert_eq!(
            sink.sorted_upserts(),
            vec![root.join("dir/a.rs"), root.join("was-a-dir")],
        );
    }

    /// inotify reports an unmount as a removal of each watched directory: the
    /// root, what is below it, `.git`. A real removal in the same flush counts,
    /// also one of a link, which poll mode reports with the same kind.
    #[test]
    fn an_unmount_removes_nothing() {
        let (_tmp, root, rt) = committed_repo();
        let mut runtimes = vec![rt];
        let sink = RecordingSink::default();
        let other = EventKind::Remove(notify::event::RemoveKind::Other);
        let unmounted = |path: PathBuf| {
            let event = notify::Event::new(other).add_path(path).set_info("unmount");
            DebouncedEvent::new(event, Instant::now())
        };
        let events = || {
            vec![
                unmounted(root.join("src/deep")),
                unmounted(root.join("src")),
                unmounted(root.join("node_modules")),
                unmounted(root.join(".git")),
                unmounted(root.clone()),
                event(other, root.join("link")),
            ]
        };

        flush(&mut runtimes, events(), &sink);
        assert_eq!(*sink.removes.lock().unwrap(), vec![root.join("link")]);
        assert!(sink.skipped_removes.lock().unwrap().is_empty());
        assert!(sink.reconciles.lock().unwrap().is_empty());

        // Nor is it kept for the end of a git operation, which would find the
        // files missing.
        runtimes[0].gate.suspended = true;
        flush(&mut runtimes, events(), &sink);
        assert_eq!(runtimes[0].gate.held, HashSet::from([root.join("link")]));
    }

    /// Poll mode reports the root as created when a mount comes back.
    #[test]
    fn a_root_that_comes_back_does_not_hide_its_new_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        write(root.join("new/a.rs"));
        let mut runtimes = vec![runtime(&root)];
        let sink = RecordingSink::default();

        flush(
            &mut runtimes,
            vec![dir_event(root.clone()), dir_event(root.join("new"))],
            &sink,
        );

        assert_eq!(sink.sorted_upserts(), vec![root.join("new/a.rs")]);
    }

    // --- lost events ------------------------------------------------------

    /// A repo with one commit that holds `a.rs`, and the runtime of a
    /// watcher that already reconciled it.
    fn committed_repo() -> (tempfile::TempDir, PathBuf, RepoRuntime) {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        write(root.join("a.rs"));
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.email", "t@example.com"],
            &["config", "user.name", "T"],
            &["add", "-A"],
            &["commit", "-q", "-m", "c1"],
        ] {
            git(&root, args);
        }
        let mut rt = runtime(&root);
        rt.gate.last_head = Some(GitRepo::open(&root).unwrap().resolve("HEAD").unwrap());
        (tmp, root, rt)
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git runs");
        assert!(out.status.success(), "git {args:?} failed");
    }

    fn recover(rt: &mut RepoRuntime, sink: &RecordingSink) {
        recover_lost_events(rt, sink, &WatchHandle(Weak::new()), true);
    }

    fn overflow_event() -> DebouncedEvent {
        DebouncedEvent::new(
            notify::Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan),
            Instant::now(),
        )
    }

    #[test]
    fn a_recovery_reconciles_every_file_and_keeps_live_events_flowing() {
        let (_tmp, root, rt) = committed_repo();
        write(root.join("staged.rs"));
        git(&root, &["add", "staged.rs"]);
        write(root.join("new/untracked.rs"));
        write(root.join("node_modules/pkg/index.js"));
        // A clone inside the repo, which git lists as `clone/`.
        write(root.join("clone/x.rs"));
        git(&root.join("clone"), &["init", "-q"]);
        let mut runtimes = vec![rt];
        let sink = RecordingSink::default();

        recover(&mut runtimes[0], &sink);
        let (mut changed, removed) = sink.reconciles.lock().unwrap().remove(0);
        changed.sort();
        assert_eq!(
            changed,
            ["a.rs", "new/untracked.rs", "staged.rs"].map(PathBuf::from)
        );
        assert!(removed.is_empty());

        write(root.join("a.rs"));
        flush(
            &mut runtimes,
            vec![wt_modify_event(root.join("a.rs"))],
            &sink,
        );
        assert_eq!(sink.sorted_upserts(), vec![root.join("a.rs")]);
    }

    #[test]
    fn a_recovery_removes_a_tracked_file_that_is_deleted() {
        let (_tmp, root, mut rt) = committed_repo();
        std::fs::remove_file(root.join("a.rs")).unwrap();
        let sink = RecordingSink::default();

        recover(&mut rt, &sink);

        assert_eq!(*sink.removes.lock().unwrap(), vec![root.join("a.rs")]);
    }

    /// The boot walk stores such a file from `HEAD`, so its row stays.
    #[test]
    fn a_recovery_keeps_a_file_that_a_sparse_checkout_leaves_out() {
        let (_tmp, root, mut rt) = committed_repo();
        git(&root, &["update-index", "--skip-worktree", "a.rs"]);
        std::fs::remove_file(root.join("a.rs")).unwrap();
        let sink = RecordingSink::default();

        recover(&mut rt, &sink);

        assert!(sink.removes.lock().unwrap().is_empty());
    }

    #[test]
    fn overflow_events_from_before_a_recovery_share_it() {
        let (_tmp, root, _rt) = committed_repo();
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(Ok(vec![overflow_event()])).unwrap();
        tx.send(Ok(vec![overflow_event()])).unwrap();
        drop(tx);
        let sink = Arc::new(RecordingSink::default());
        let cfg = RepoWatchConfig {
            name: "fixture".to_string(),
            root: root.clone(),
        };
        let boot = vec![(cfg, root.join(".git"), root.join(".git"))];

        // Returns once the channel is empty.
        drain_loop(
            rx,
            boot,
            sink.clone(),
            WatchHandle(Weak::new()),
            Duration::ZERO,
        );

        let reconciles = sink.reconciles.lock().unwrap().len();
        assert_eq!(reconciles, 2, "one at startup and one for both overflows");
    }

    /// The channel closes when the owner drops the debouncer, which is a
    /// normal stop, or under a debouncer that is still held, which is not.
    #[test]
    fn only_a_channel_that_closes_under_a_live_watcher_is_an_error() {
        let config = MirrorConfig::new(Vec::new());
        let (held, _events) = new_held_debouncer(&config).unwrap();
        let held = Arc::new(Mutex::new(held));
        let logged = |watches| {
            let log = tempfile::NamedTempFile::new().unwrap();
            let subscriber = tracing_subscriber::fmt()
                .with_writer(Arc::new(log.reopen().unwrap()))
                .with_ansi(false)
                .finish();
            let (_, rx) = std::sync::mpsc::channel();
            let sink = Arc::new(RecordingSink::default());
            tracing::subscriber::with_default(subscriber, || {
                drain_loop(rx, Vec::new(), sink, WatchHandle(watches), Duration::ZERO);
            });
            std::fs::read_to_string(log.path()).unwrap()
        };

        assert!(logged(Arc::downgrade(&held)).contains(" ERROR "));
        drop(held);
        let stopped = logged(Weak::new());
        assert!(stopped.contains("mirror watcher stopped"), "{stopped}");
        assert!(!stopped.contains(" ERROR "), "{stopped}");
    }

    #[test]
    fn an_overflow_during_arming_does_not_arm_again() {
        let secs = Duration::from_secs;
        let t0 = Instant::now();
        let mut recoveries = Recoveries::default();
        recoveries.request(t0);
        assert_eq!(recoveries.start(t0), Some(true));
        recoveries.finish(t0 + secs(5));

        // Both are put down to arming: one while it ran, one right after it.
        recoveries.request(t0 + secs(3));
        recoveries.request(t0 + secs(5));
        assert_eq!(recoveries.start(t0 + secs(14)), None);
        assert_eq!(recoveries.start(t0 + secs(15)), Some(false));
        recoveries.finish(t0 + secs(16));
        assert_eq!(recoveries.start(t0 + secs(60)), None, "both are answered");

        // One that no recovery caused arms again, after the same pause.
        recoveries.request(t0 + secs(18));
        assert_eq!(recoveries.start(t0 + secs(25)), None);
        assert_eq!(recoveries.start(t0 + secs(26)), Some(true));
    }

    #[test]
    fn an_overflow_during_a_git_op_reconciles_when_the_op_ends() {
        let (_tmp, root, rt) = committed_repo();
        let mut runtimes = vec![rt];
        let sink = RecordingSink::default();
        // The event for this marker is among the lost ones.
        let marker = root.join(".git/MERGE_HEAD");
        std::fs::write(&marker, "x").unwrap();

        recover(&mut runtimes[0], &sink);
        assert!(sink.reconciles.lock().unwrap().is_empty());

        std::fs::remove_file(&marker).unwrap();
        let ended = event(EventKind::Remove(notify::event::RemoveKind::File), marker);
        flush(&mut runtimes, vec![ended], &sink);
        assert_eq!(
            *sink.reconciles.lock().unwrap(),
            vec![(vec![PathBuf::from("a.rs")], Vec::new())],
        );
    }
}
