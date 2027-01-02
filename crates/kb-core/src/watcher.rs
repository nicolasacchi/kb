//! Filesystem watcher built on `notify` + `notify-debouncer-full`.
//!
//! Topic 03 §Decisions: 400 ms debounce window (configurable via
//! `KB_DEBOUNCE_MS`); recommended backend (inotify on Linux) with a
//! `PollWatcher` fallback for ENOSPC / WSL `/mnt/*` / SMB/NFS.
//!
//! Watches:
//! - the configured source folders (recursive)
//! - optionally the `kb.toml` config file itself (non-recursive), when a
//!   caller passes it to `with_config_file`. The daemon does not, so a
//!   `kb add` takes effect after a restart.
//!
//! Initial walk on startup: traverses each source with `walkdir`, emits a
//! synthetic `watch.create` for every existing `*.html` file. The indexer
//! treats those as bootstrap-or-resume — if the artifact id matches what's
//! already in lance, no-op; otherwise, index.
//!
//! A directory that is created or moved in while watching is walked once
//! (`send_new_dirs`): its watch starts after it appeared, so the files it
//! already held have no event.

use crate::follow::Rename;
use crate::indexer::{fs_id, IngestSink, RootDevice, WatchKind};
use crate::types::KbName;
use crate::Result;
use notify::event::{CreateKind, EventKind, EventKindMask, ModifyKind, RemoveKind, RenameMode};
use notify::RecursiveMode;
use notify_debouncer_full::{
    new_debouncer, new_debouncer_opt, DebounceEventResult, DebouncedEvent, RecommendedCache,
};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const DEFAULT_DEBOUNCE_MS: u64 = 400;
/// Poll interval for `watch_mode = "poll"`. Polling re-stats the tree, so
/// keep it coarse; the reconcile pass is the heavier backstop.
pub const DEFAULT_POLL_INTERVAL_MS: u64 = 2000;

/// Pause after a catch-up rescan. It reads the whole corpus, and what made the
/// queue overflow can go on for a while.
const RESCAN_PAUSE: Duration = Duration::from_secs(5 * 60);

/// Filesystem-watch backend selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WatchMode {
    /// Platform-native backend (inotify), with a WSL `/mnt/*` heads-up
    /// logged at startup.
    #[default]
    Auto,
    /// Pin the native backend, no WSL warning.
    Native,
    /// Force a polling watcher — for filesystems where native events don't
    /// fire: WSL2 `/mnt/*` (DrvFs/9p), SMB/NFS.
    Poll,
}

impl WatchMode {
    /// Parse from config (`auto` | `native` | `poll`); unknown → `Auto`.
    /// An UNRECOGNISED non-empty value logs a warning before defaulting — a
    /// silent fallback would defeat the knob's purpose (a WSL user who typo'd
    /// `watch_mode = "polling"` would get native, no events on `/mnt/*`, and
    /// no hint why).
    pub fn parse(s: &str) -> WatchMode {
        match s.trim().to_ascii_lowercase().as_str() {
            "poll" => WatchMode::Poll,
            "native" => WatchMode::Native,
            "auto" | "" => WatchMode::Auto,
            other => {
                tracing::warn!(
                    value = %other,
                    "unrecognised watch_mode; falling back to \"auto\" (valid: auto|native|poll)",
                );
                WatchMode::Auto
            }
        }
    }
}

/// What the watcher is looking at for a single kb.
#[derive(Debug, Clone)]
pub struct WatcherConfig {
    pub kb_name: KbName,
    /// Source folders to watch recursively for `*.html`.
    pub sources: Vec<PathBuf>,
    /// Optional path to the daemon's `kb.toml` — watched non-recursively so
    /// config edits trigger reload without SIGHUP.
    pub config_file: Option<PathBuf>,
    pub debounce: Duration,
    /// v0.7 — skip-pattern globs (subset of gitignore-style). A file
    /// whose source-relative path matches any pattern is excluded from
    /// the initial walk AND from live event dispatch. See
    /// `path_matches_skip_pattern` for the supported grammar.
    pub skip_patterns: Vec<String>,
    /// Watch backend (native vs poll). See [`WatchMode`].
    pub watch_mode: WatchMode,
    /// Re-stat interval when `watch_mode == Poll`.
    pub poll_interval: Duration,
    /// v0.24 SC1 — stored `(canonical path → mtime_unix)` snapshot, fetched
    /// once at kb bring-up (the same `list_reconcile_rows` projection the
    /// reconcile pass G5-dedups with). The initial walk skips emitting a
    /// file whose on-disk mtime matches its stored mtime, so a daemon
    /// restart over an already-indexed corpus emits (and downstream
    /// re-reads + re-hashes) ~nothing instead of ALL files. A map miss or
    /// mtime mismatch degrades to "emit anyway" — the indexer's
    /// content-hash pre-gate + conditional mtime heal own correctness.
    /// Empty by default (tests, `kb add` bootstrap): full emission,
    /// exactly the pre-SC1 behavior.
    pub known_mtimes: HashMap<PathBuf, i64>,
}

impl WatcherConfig {
    pub fn new(kb_name: KbName, sources: Vec<PathBuf>) -> Self {
        Self {
            kb_name,
            sources,
            config_file: None,
            debounce: Duration::from_millis(DEFAULT_DEBOUNCE_MS),
            skip_patterns: Vec::new(),
            watch_mode: WatchMode::default(),
            poll_interval: Duration::from_millis(DEFAULT_POLL_INTERVAL_MS),
            known_mtimes: HashMap::new(),
        }
    }

    pub fn with_watch_mode(mut self, mode: WatchMode) -> Self {
        self.watch_mode = mode;
        self
    }

    /// Override the `watch_mode = "poll"` re-stat interval (env
    /// `KB_POLL_INTERVAL_MS`). No effect under native backends.
    pub fn with_poll_interval(mut self, interval: Duration) -> Self {
        self.poll_interval = interval;
        self
    }

    pub fn with_config_file(mut self, path: PathBuf) -> Self {
        self.config_file = Some(path);
        self
    }

    pub fn with_debounce(mut self, debounce: Duration) -> Self {
        self.debounce = debounce;
        self
    }

    pub fn with_skip_patterns(mut self, patterns: Vec<String>) -> Self {
        self.skip_patterns = patterns;
        self
    }

    /// See [`WatcherConfig::known_mtimes`] (v0.24 SC1).
    pub fn with_known_mtimes(mut self, map: HashMap<PathBuf, i64>) -> Self {
        self.known_mtimes = map;
        self
    }
}

/// Active watcher — drop the value to stop watching.
///
/// The debouncer holds the `notify::Watcher`; the JoinHandle drains the
/// debouncer's mpsc into the `EventBus` from a blocking std::thread (the
/// debouncer's tx is std::sync::mpsc, not tokio).
pub struct Watcher {
    _debouncer: HeldDebouncer,
    _drain_thread: std::thread::JoinHandle<()>,
    /// Tells the drain thread that the end of its channel is intended.
    stopping: Arc<AtomicBool>,
}

impl Drop for Watcher {
    /// Runs before the fields drop, so the flag is up when dropping the
    /// debouncer closes the channel.
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
    }
}

/// The watcher backend is chosen at runtime (native vs poll), and the two
/// produce different `Debouncer<T, _>` types — held in this enum so the
/// `Watcher` struct can own either. Both are kept alive purely for RAII
/// (dropping stops watching).
// Held purely for RAII (dropping stops watching); the inner debouncer is
// never read back, hence `dead_code`.
#[allow(dead_code)]
enum HeldDebouncer {
    Native(notify_debouncer_full::Debouncer<notify::RecommendedWatcher, RecommendedCache>),
    Poll(notify_debouncer_full::Debouncer<notify::PollWatcher, RecommendedCache>),
}

/// Arm a debouncer: watch each source recursively + the config file
/// non-recursively. Generic over the watcher backend.
fn arm_debouncer<T: notify::Watcher>(
    debouncer: &mut notify_debouncer_full::Debouncer<T, RecommendedCache>,
    config: &WatcherConfig,
) -> Result<()> {
    for source in &config.sources {
        // A2 — tolerate a not-yet-created source dir. `notify`'s `watch()`
        // returns ENOENT on a missing path; propagating it used to fail the
        // whole daemon boot (and roll back EVERY corpus) the moment an operator
        // added a kb pointing at a folder that didn't exist yet. Skip-and-warn
        // instead: the kb boots empty (initial_walk already skips a missing
        // source), reconcile indexes files once the dir exists, and a restart
        // resumes live file-watching. Adding a kb can no longer brick the daemon.
        if !source.exists() {
            tracing::warn!(
                source = %source.display(),
                "kb source dir does not exist yet — live watching skipped; the kb \
                 boots empty and reconcile indexes files once the dir is created. \
                 Restart the daemon to resume native file-watching.",
            );
            continue;
        }
        debouncer
            .watch(source, RecursiveMode::Recursive)
            .map_err(|e| {
                crate::Error::Storage(format!("notify watch {}: {e}", source.display()))
            })?;
    }
    if let Some(cfg_path) = &config.config_file {
        debouncer
            .watch(cfg_path, RecursiveMode::NonRecursive)
            .map_err(|e| {
                crate::Error::Storage(format!("notify watch config {}: {e}", cfg_path.display()))
            })?;
    }
    Ok(())
}

/// The debouncer settings of the polling backend. Without access events, as
/// `new_debouncer` has it for the native one.
pub fn poll_debouncer_config(
    debounce: Duration,
    poll_interval: Duration,
) -> notify_debouncer_full::Config {
    notify_debouncer_full::Config::default()
        .with_timeout(debounce)
        .with_notify_config(
            notify::Config::default()
                .with_event_kinds(EventKindMask::CORE)
                .with_poll_interval(poll_interval),
        )
}

/// Does `event` say that the file system under a watched path was unmounted?
///
/// inotify sends one for each watched directory. `notify` reports it as a
/// removal, but no file was deleted.
pub fn is_unmount(event: &notify::Event) -> bool {
    matches!(event.kind, EventKind::Remove(RemoveKind::Other)) && event.info() == Some("unmount")
}

/// Warn about the unmounts of one flush, once: a large tree sends thousands.
/// The watches went away with the file system.
pub fn warn_unmounted(events: &[DebouncedEvent]) {
    // A parent sorts before what is below it.
    let first = events
        .iter()
        .filter(|e| is_unmount(e))
        .filter_map(|e| e.paths.first())
        .min();
    if let Some(path) = first {
        tracing::warn!(
            path = %path.display(),
            "watcher: a file system was unmounted; its files are not taken for deleted, and \
             changes there are no longer seen live until a restart",
        );
    }
}

/// True when running under WSL (real Linux kernel, but `/mnt/*` Windows
/// drives don't deliver inotify events). Best-effort; reads `/proc/version`.
fn is_wsl() -> bool {
    std::fs::read_to_string("/proc/version")
        .map(|s| {
            let l = s.to_ascii_lowercase();
            l.contains("microsoft") || l.contains("wsl")
        })
        .unwrap_or(false)
}

impl Watcher {
    /// Start watching. Performs the initial walk first (so consumers see
    /// `watch.create` for existing files before any live events), then arms
    /// the debouncer.
    pub fn start(config: WatcherConfig, sink: IngestSink) -> Result<Self> {
        // 1. Arm the debouncer. (The initial walk runs first thing on the
        //    drain thread below, NOT here: the sink's `blocking_send` would
        //    panic on a tokio worker, and `start` is called from async
        //    context. Running it on the drain thread keeps the walk's creates
        //    ahead of any live event the debouncer queues in the meantime.)
        let (tx, rx) = std::sync::mpsc::channel::<DebounceEventResult>();
        let debouncer = if config.watch_mode == WatchMode::Poll {
            // Polling backend — re-stats the tree on `poll_interval`. For
            // filesystems where native events don't fire (WSL `/mnt/*`, SMB).
            let mut d = new_debouncer_opt::<_, notify::PollWatcher, _>(
                poll_debouncer_config(config.debounce, config.poll_interval),
                tx,
                RecommendedCache::new(),
            )
            .map_err(|e| crate::Error::Storage(format!("notify poll debouncer init: {e}")))?;
            arm_debouncer(&mut d, &config)?;
            HeldDebouncer::Poll(d)
        } else {
            let mut d = new_debouncer(config.debounce, None, tx)
                .map_err(|e| crate::Error::Storage(format!("notify debouncer init: {e}")))?;
            arm_debouncer(&mut d, &config)?;
            // WSL heads-up: native inotify silently never fires for sources on
            // Windows drives. Reconcile still catches changes on its interval.
            if config.watch_mode == WatchMode::Auto && is_wsl() {
                for s in &config.sources {
                    if s.starts_with("/mnt/") {
                        tracing::warn!(
                            source = %s.display(),
                            "WSL source under /mnt/* — native inotify does not fire on Windows \
                             drives; set [indexer] watch_mode = \"poll\" or move the corpus into \
                             the Linux filesystem. Reconcile still catches changes on its interval.",
                        );
                    }
                }
            }
            HeldDebouncer::Native(d)
        };

        // 2. Spawn blocking drain thread (runs the initial walk first, then
        // the live-event loop). When the debouncer is dropped, the mpsc
        // senders disconnect and the loop exits naturally. The sink's
        // `blocking_send` is safe here — this is a dedicated std::thread, not
        // a tokio runtime worker.
        let thread_name = format!("kb-watcher-{}", sink.kb());
        let sink_for_thread = sink.clone();
        let sources_for_thread = config.sources.clone();
        let skips_for_thread = config.skip_patterns.clone();
        // SC1 — moved (not cloned): at 20k+ artifacts the map is MBs, and
        // only the drain thread's initial walk consumes it.
        let known_for_thread = config.known_mtimes;
        let stopping = Arc::new(AtomicBool::new(false));
        let stopping_for_thread = stopping.clone();
        let kb_for_thread = sink.kb().clone();
        let drain_thread = std::thread::Builder::new()
            .name(thread_name)
            .spawn(move || {
                drain_loop(
                    rx,
                    sink_for_thread,
                    sources_for_thread,
                    skips_for_thread,
                    known_for_thread,
                );
                log_exit(&kb_for_thread, stopping_for_thread.load(Ordering::SeqCst));
            })
            .map_err(|e| crate::Error::Storage(format!("watcher thread spawn: {e}")))?;

        Ok(Self {
            _debouncer: debouncer,
            _drain_thread: drain_thread,
            stopping,
        })
    }
}

fn initial_walk(
    source: &Path,
    sink: &IngestSink,
    skip_patterns: &[String],
    known_mtimes: &HashMap<PathBuf, i64>,
) -> Result<()> {
    if !source.exists() {
        return Ok(());
    }
    // X2/D6 — a source paused at boot walks nothing; resuming later is caught
    // by the reconcile safety net (its next tick re-walks the source). The
    // per-item `prepare_doc` gate backstops any race regardless.
    if sink.gate().paused() {
        return Ok(());
    }
    for entry in walkdir::WalkDir::new(source)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        // X1 — the ingest gate is the sink's resolved extension map (default
        // set unless `bring_up_kb` installed a per-kb override).
        if !sink.extensions().is_indexable(path) {
            continue;
        }
        if is_skipped(path, source, skip_patterns) {
            continue;
        }
        // X2 — operator-excluded files never enter the ingest channel.
        if sink.gate().is_excluded(path, source) {
            continue;
        }
        // SC1 — G5-style producer-side dedup, the reconcile walk's exact
        // contract (`indexer::walk_core`): skip emitting a file whose
        // on-disk mtime matches the stored mtime from its last index. On a
        // restart over a fully-indexed corpus this walk emitted one create
        // per file — each a downstream read+hash, and (pre-SC1) a
        // full-table-scan `touch_mtime` UPDATE commit — the storm's feeder
        // #1. Stat-only (walkdir's cached metadata); a map miss or
        // mismatch emits as before, and the indexer's content-hash
        // pre-gate + conditional heal keep correctness downstream.
        if !known_mtimes.is_empty() {
            if let Some(&stored) = known_mtimes.get(path) {
                let disk_mtime = entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64);
                if disk_mtime == Some(stored) {
                    continue;
                }
            }
        }
        sink.blocking_send(WatchKind::Created, path.to_path_buf(), false);
    }
    Ok(())
}

/// True if `path`'s source-relative form matches any pattern in
/// `skip_patterns`. Empty patterns never match; returns false on empty
/// skip list.
pub fn is_skipped(path: &Path, source: &Path, skip_patterns: &[String]) -> bool {
    if skip_patterns.is_empty() {
        return false;
    }
    let Some(rel) = relative_str(path, source) else {
        return false;
    };
    let basename = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    skip_patterns
        .iter()
        .any(|pat| path_matches_skip_pattern(&rel, basename, pat))
}

/// Compute the forward-slash relative path of `abs` against `base`.
/// Returns None when `abs` isn't under `base`.
fn relative_str(abs: &Path, base: &Path) -> Option<String> {
    let rel = abs.strip_prefix(base).ok()?;
    Some(
        rel.components()
            .filter_map(|c| c.as_os_str().to_str())
            .collect::<Vec<_>>()
            .join("/"),
    )
}

/// Lightweight gitignore-ish matcher. Supported pattern shapes:
///
/// - `name`             — exact relative path OR exact basename match
/// - `*.ext`            — basename ends with `.ext`
/// - `prefix/**`        — relative path starts with `prefix/` (or equals `prefix`)
/// - `**/middle/**`     — relative path contains `/middle/` (or starts with `middle/`)
/// - `**/leaf`          — basename equals `leaf`
///
/// Everything else is matched as a literal substring against the relative
/// path. Wildcard semantics intentionally stop at the four common shapes
/// above; if you need a real gitignore engine, add the `ignore` crate.
pub fn path_matches_skip_pattern(rel: &str, basename: &str, pattern: &str) -> bool {
    let pat = pattern.trim();
    if pat.is_empty() {
        return false;
    }

    // Shape: `**/middle/**`  → contains `/middle/`.
    if let Some(inner) = pat.strip_prefix("**/").and_then(|s| s.strip_suffix("/**")) {
        if inner.is_empty() {
            return false;
        }
        let needle = format!("/{inner}/");
        let needle_no_lead = format!("{inner}/");
        return rel.contains(&needle) || rel.starts_with(&needle_no_lead) || rel == inner;
    }

    // Shape: `prefix/**`  → starts with `prefix/` or equals `prefix`.
    if let Some(prefix) = pat.strip_suffix("/**") {
        if prefix.is_empty() {
            return false;
        }
        return rel == prefix || rel.starts_with(&format!("{prefix}/"));
    }

    // Shape: `**/leaf`  → basename equals leaf.
    if let Some(leaf) = pat.strip_prefix("**/") {
        if leaf.is_empty() {
            return false;
        }
        return basename == leaf;
    }

    // Shape: `*.ext`  → basename ends with `.ext`. `len() > ext.len()`
    // (not `>= ext.len() + 1`): a file literally named `.tmp` — an empty
    // stem, basename len 4, ext "tmp" len 3 — should still match `*.tmp`
    // (v0.7.1 P2). The pre-P2 `> ext.len() + 1` rejected it.
    if let Some(ext) = pat.strip_prefix("*.") {
        return basename.len() > ext.len() && basename.ends_with(&format!(".{ext}"));
    }

    // Exact-name match: either the whole relative path or the basename.
    rel == pat || basename == pat
}

fn drain_loop(
    rx: std::sync::mpsc::Receiver<DebounceEventResult>,
    mut sink: IngestSink,
    sources: Vec<PathBuf>,
    skip_patterns: Vec<String>,
    known_mtimes: HashMap<PathBuf, i64>,
) {
    let kb_name = sink.kb().clone();
    let mut roots: Vec<RootDevice> = sources.iter().map(|s| RootDevice::of(s)).collect();
    if let [root] = &roots[..] {
        sink = sink.seeing(root.clone());
    }

    // Initial walk — synthetic watch.create per existing indexable file,
    // minus skip_patterns, minus already-indexed-and-unchanged files (the
    // SC1 known_mtimes gate). Runs here (the drain thread) so the sink's
    // `blocking_send` back-pressures legally off the tokio runtime, and ahead
    // of the recv loop so existing-file creates precede any live event the
    // debouncer has already queued.
    for source in &sources {
        if let Err(e) = initial_walk(source, &sink, &skip_patterns, &known_mtimes) {
            tracing::warn!(kb = %kb_name, source = %source.display(), error = %e, "watcher initial walk failed");
        }
    }
    // The snapshot served the walk; free it before the long-lived recv loop.
    drop(known_mtimes);

    // The rescan covers the whole corpus, so it has its own thread and live
    // events keep flowing. The thread ends when `rescan` drops with this loop.
    let (rescan, rescan_requests) = std::sync::mpsc::sync_channel::<()>(1);
    {
        let sink = sink.clone();
        let sources = sources.clone();
        let skip_patterns = skip_patterns.clone();
        std::thread::spawn(move || {
            rescan_loop(&rescan_requests, RESCAN_PAUSE, || {
                for source in &sources {
                    // No mtime map: a missed change must not be skipped, and
                    // the indexer's content-hash gate keeps unchanged files
                    // cheap.
                    let sink = sink.clone().seeing(RootDevice::of(source));
                    crate::indexer::walk_send_work(&sink, source, &skip_patterns, false, None);
                }
            });
        });
    }

    while let Ok(result) = rx.recv() {
        match result {
            Ok(mut events) => {
                warn_unmounted(&events);
                drop_unmounted_removals(&kb_name, &mut roots, &mut events);
                // Once per flush: a full queue can block a send until after an
                // unmount, and a root read then would hide it.
                if let [root] = &roots[..] {
                    sink = sink.seeing(root.clone());
                }
                dispatch_flush(&sink, &events, &sources, &skip_patterns);
                // Backends report dropped events as a flagged event, never as
                // an error.
                if events.iter().any(|e| e.need_rescan()) {
                    report_overflow(&sink);
                    // A full channel already holds the request for the next walk.
                    let _ = rescan.try_send(());
                }
            }
            Err(errors) => {
                for e in errors {
                    tracing::warn!(kb = %kb_name, error = %e, "watcher error");
                }
            }
        }
    }
}

/// Say why the drain thread ended: the debouncer's mpsc senders disconnected.
///
/// Normally the `Watcher` value was dropped (`stopping`). If it happens while
/// the `Watcher` lives, the watcher is now dead and only the reconciliation
/// pass will pick up filesystem changes; log ERROR so the operator can see it
/// in `journalctl`/daemon logs.
fn log_exit(kb_name: &KbName, stopping: bool) {
    if stopping {
        tracing::info!(kb = %kb_name, "watcher stopped");
        return;
    }
    tracing::error!(
        kb = %kb_name,
        "watcher drain thread exiting (notify mpsc disconnected); reconciler is now the sole source of fs events",
    );
}

/// Drop the removals under a source root that is another directory than when
/// its files were last seen, and every event that only reports an unmount.
///
/// The polling backend compares two scans, so an unmount reads as the removal
/// of every file. inotify reports one for each watched directory
/// ([`is_unmount`]), and nothing when a bind mount goes. What was really
/// deleted goes with the next reconcile pass.
fn drop_unmounted_removals(
    kb_name: &KbName,
    roots: &mut [RootDevice],
    events: &mut Vec<DebouncedEvent>,
) {
    for root in roots {
        let id = fs_id(&root.path);
        if id == root.id {
            continue;
        }
        let before = events.len();
        events.retain(|e| {
            !(matches!(e.kind, EventKind::Remove(_))
                && e.paths.iter().any(|p| p.starts_with(&root.path)))
        });
        let dropped = before - events.len();
        if dropped > 0 {
            tracing::info!(
                kb = %kb_name,
                root = %root.path.display(),
                dropped,
                "watcher: the source root was replaced; its removals are left to reconcile",
            );
        } else if id.is_some_and(|(device, _)| {
            events.iter().flat_map(|e| e.paths.iter()).any(|p| {
                *p != root.path
                    && p.starts_with(&root.path)
                    && fs_id(p).is_some_and(|(d, _)| d == device)
            })
        }) {
            // Files arrive in the new directory: from now on it is the corpus.
            // They have to exist there. An event from just before the unmount
            // names a file that went away with the disk, and it comes a flush
            // ahead of the removals.
            root.id = id;
        }
    }
    // Also where the root is the same directory: a mount below it, or a disk
    // that is back already.
    events.retain(|e| !is_unmount(e));
}

/// Walk once per request, at least `pause` apart. Requests that come during a
/// walk or its pause share the next one. Ends with the sender.
fn rescan_loop(requests: &std::sync::mpsc::Receiver<()>, pause: Duration, mut walk: impl FnMut()) {
    use std::sync::mpsc::RecvTimeoutError;
    let mut wanted = requests.recv().is_ok();
    while wanted {
        walk();
        wanted = false;
        let end = Instant::now() + pause;
        loop {
            match requests.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(()) => wanted = true,
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        wanted = wanted || requests.recv().is_ok();
    }
}

/// Tell the operator and the bus that the backend dropped events.
fn report_overflow(sink: &IngestSink) {
    tracing::warn!(
        kb = %sink.kb(),
        "watcher queue overflow detected — triggering catch-up rescan",
    );
    // `watcher.lagged` is observability-only (not ingest), so it goes straight
    // to the bus, not the sink channel.
    sink.bus().emit(
        "watcher.lagged",
        json!({
            "kb": sink.kb().as_str(),
            "reason": "event queue overflow",
            "ts": std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0),
        }),
    );
}

/// Dispatch one debounced flush: its renames, each event, then the directories
/// that appeared in it.
fn dispatch_flush(
    sink: &IngestSink,
    events: &[DebouncedEvent],
    sources: &[PathBuf],
    skip_patterns: &[String],
) {
    send_renames(sink, events, sources, skip_patterns);
    for event in events {
        dispatch_event(sink, event, sources, skip_patterns);
    }
    send_new_dirs(sink, events, sources, skip_patterns);
}

/// Send every rename of which the backend saw both ends, so the indexer can
/// carry the documents over before it sees their new paths.
///
/// They go out together, so that `mv b c; mv a b` is taken in the right order. A
/// target that is not indexed is included, because the file is still there then.
///
/// The paths count in the order given. Comments follow this pair, so it is no
/// place to guess the ends as [`rename_ends`] does. A target that is gone was
/// renamed again or deleted. The event for that is still to come, and the
/// indexer needs this pair to tell which document it is about. No event comes
/// for a target that is not indexed, so there the old path is sent as a delete.
fn send_renames(
    sink: &IngestSink,
    events: &[DebouncedEvent],
    sources: &[PathBuf],
    skip_patterns: &[String],
) {
    let mut renames = Vec::new();
    let mut gone = Vec::new();
    for event in events {
        let (EventKind::Modify(ModifyKind::Name(RenameMode::Both)), [from, to]) =
            (&event.kind, event.paths.as_slice())
        else {
            continue;
        };
        let watched = if is_real_dir(to) {
            !sink.gate().paused()
        } else {
            is_live_document(sink, from, sources, skip_patterns)
        };
        if from == to || !watched {
            continue;
        }
        if to.exists() || sink.extensions().is_indexable(to) {
            renames.push(Rename::seen(from.clone(), to.clone()));
        } else {
            gone.push(from);
        }
    }
    sink.blocking_send_renames(renames);
    for from in gone {
        sink.blocking_send(WatchKind::Deleted, from.clone(), false);
    }
}

/// Send the files of every directory that was created or renamed into place.
///
/// A new directory is watched only after it appeared, so a file it held by
/// then has no event of its own. A write after that does have one, so a file
/// caught half-written here is sent again.
///
/// The documents of a directory renamed inside the corpus have moved along by
/// then ([`send_renames`]). What did not is left to the next reconcile pass.
///
/// Runs on the drain thread and waits for the indexer, as the events of a
/// copied tree do. One thread per flush would pile up while an archive is
/// unpacked.
fn send_new_dirs(
    sink: &IngestSink,
    events: &[DebouncedEvent],
    sources: &[PathBuf],
    skip_patterns: &[String],
) {
    let mut dirs: Vec<&Path> = Vec::new();
    for event in events {
        match &event.kind {
            EventKind::Create(CreateKind::File) => {}
            EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(RenameMode::To)) => {
                dirs.extend(
                    event
                        .paths
                        .iter()
                        .map(PathBuf::as_path)
                        .filter(|p| is_real_dir(p)),
                );
            }
            EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => {
                if let Some((_, to)) = rename_ends(&event.paths) {
                    if is_real_dir(to) {
                        dirs.push(to);
                    }
                }
            }
            _ => {}
        }
    }
    if dirs.is_empty() {
        return;
    }
    // A parent sorts right before everything below it, so dropping what is
    // below the last kept entry leaves each tree to be walked once.
    dirs.sort_unstable();
    dirs.dedup_by(|dir, kept| dir.starts_with(*kept));
    // A file with an event of its own in this flush has just been sent.
    let sent: HashSet<&Path> = events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::Create(_)
            | EventKind::Modify(
                ModifyKind::Data(_)
                | ModifyKind::Metadata(_)
                | ModifyKind::Any
                | ModifyKind::Other
                | ModifyKind::Name(RenameMode::To),
            ) => e.paths.first(),
            EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => {
                rename_ends(&e.paths).map(|(_, to)| to)
            }
            _ => None,
        })
        .map(PathBuf::as_path)
        .collect();
    for entry in dirs
        .iter()
        .flat_map(walkdir::WalkDir::new)
        .filter_map(|e| e.ok())
    {
        if entry.file_type().is_file()
            && sink.extensions().is_indexable(entry.path())
            && !sent.contains(entry.path())
        {
            emit_for_paths(
                sink,
                WatchKind::Created,
                &[entry.into_path()],
                sources,
                skip_patterns,
            );
        }
    }
}

/// True for a directory itself. A link to one is not followed, as in the walks.
fn is_real_dir(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
}

/// `(from, to)` of a two-path rename, `None` for any other path count.
///
/// `notify` does not promise the order on every backend: the path that exists
/// is the destination. If both or neither exist, the order given counts.
fn rename_ends(paths: &[PathBuf]) -> Option<(&PathBuf, &PathBuf)> {
    let [a, b] = paths else {
        return None;
    };
    if a.exists() && !b.exists() {
        Some((b, a))
    } else {
        Some((a, b))
    }
}

fn dispatch_event(
    sink: &IngestSink,
    event: &notify::Event,
    sources: &[PathBuf],
    skip_patterns: &[String],
) {
    tracing::debug!(
        kb = %sink.kb(),
        kind = ?event.kind,
        paths = ?event.paths,
        "watcher dispatch",
    );
    match &event.kind {
        EventKind::Create(_) => emit_for_paths(
            sink,
            WatchKind::Created,
            &event.paths,
            sources,
            skip_patterns,
        ),
        // `Data`/`Metadata` are what inotify emits for a write. The
        // `Any`/`Other` arms are defensive catch-alls for a coarse backend
        // (e.g. `PollWatcher`'s `Modify(Data(Any))`, or a future notify
        // rev that coalesces a write into a bare `Modify(Any)`/`Modify(Other)`)
        // so such a write isn't silently dropped (`_ => {}`) until the
        // reconcile pass. inotify never emits a bare `Any`, so the extra
        // arms don't change Linux behaviour; re-index is content-hash
        // idempotent, so an over-broad match is harmless even if one
        // fires spuriously.
        EventKind::Modify(ModifyKind::Data(_))
        | EventKind::Modify(ModifyKind::Metadata(_))
        | EventKind::Modify(ModifyKind::Any)
        | EventKind::Modify(ModifyKind::Other) => {
            emit_for_paths(
                sink,
                WatchKind::Modified,
                &event.paths,
                sources,
                skip_patterns,
            );
        }
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => {
            // `send_renames` has sent the old path.
            let Some((_, to)) = rename_ends(&event.paths) else {
                // LOW (deep-review): some `notify` backends deliver a Both
                // rename with 1 path or 3+ paths (rare). On Linux/inotify
                // it's always 2, but we don't want to silently swallow the
                // off-path case — the reconciler will eventually catch up,
                // but the operator should know it happened.
                tracing::warn!(
                    kb = %sink.kb(),
                    paths = ?event.paths,
                    "watcher: dropping RenameMode::Both with non-2 path count (unhandled by linux/inotify path)"
                );
                return;
            };
            emit_for_paths(
                sink,
                WatchKind::Created,
                std::slice::from_ref(to),
                sources,
                skip_patterns,
            );
        }
        EventKind::Modify(ModifyKind::Name(RenameMode::From)) => {
            emit_for_paths(
                sink,
                WatchKind::Deleted,
                &event.paths,
                sources,
                skip_patterns,
            );
        }
        EventKind::Modify(ModifyKind::Name(RenameMode::To)) => {
            emit_for_paths(
                sink,
                WatchKind::Created,
                &event.paths,
                sources,
                skip_patterns,
            );
        }
        EventKind::Remove(_) => emit_for_paths(
            sink,
            WatchKind::Deleted,
            &event.paths,
            sources,
            skip_patterns,
        ),
        _ => {} // Access, Other, Any — ignored
    }
}

fn emit_for_paths(
    sink: &IngestSink,
    kind: WatchKind,
    paths: &[PathBuf],
    sources: &[PathBuf],
    skip_patterns: &[String],
) {
    for path in paths {
        // X1 — the ingest gate is the sink's resolved extension map. Config
        // files (kb.toml/daemons.toml) remain a SEPARATE concern: they're
        // never artifacts but the daemon must react to their edits regardless
        // of the map, so `is_config_file` keeps its own bypass (see #7 below).
        let indexable = sink.extensions().is_indexable(path);
        if !indexable && !is_config_file(path) {
            continue;
        }
        // Config files bypass skip_patterns AND the X2 gate below since
        // they're not artifacts and the daemon needs to react to their
        // changes regardless of any path filter or pause.
        if indexable {
            if !is_live_document(sink, path, sources, skip_patterns) {
                continue;
            }
            // The walks take regular files only and never follow a link; a
            // live event must not let in what they leave out. A path that
            // cannot be statted passes: it was deleted, and the indexer
            // handles that.
            if kind != WatchKind::Deleted && path.symlink_metadata().is_ok_and(|m| !m.is_file()) {
                continue;
            }
        }
        sink.blocking_send(kind, path.to_path_buf(), false);
    }
}

/// Do live events of `path` count? It has to be a name this kb indexes that no
/// skip pattern covers.
///
/// X2/D6 — a paused source's live events (deletes included) are dropped
/// wholesale: paused freezes the kb's pipeline; resume + the next reconcile tick
/// heal anything that changed meanwhile. X2 — events for operator-excluded files
/// are ignored.
fn is_live_document(
    sink: &IngestSink,
    path: &Path,
    sources: &[PathBuf],
    skip_patterns: &[String],
) -> bool {
    sink.extensions().is_indexable(path)
        && !path_skipped_under_any_source(path, sources, skip_patterns)
        && !sink.gate().paused()
        && !sink.gate().is_excluded_under_any(path, sources)
}

/// True if `path` matches `skip_patterns` relative to ANY source root.
/// Live notify events arrive with absolute paths; the watcher pairs them
/// with the configured sources to compute the source-relative form.
fn path_skipped_under_any_source(
    path: &Path,
    sources: &[PathBuf],
    skip_patterns: &[String],
) -> bool {
    if skip_patterns.is_empty() {
        return false;
    }
    sources
        .iter()
        .any(|source| is_skipped(path, source, skip_patterns))
}

fn is_config_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s == "kb.toml" || s == "daemons.toml")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::EventBus;
    use std::fs;
    use tokio::time::timeout;

    fn kb() -> KbName {
        KbName::new("smoke").unwrap()
    }

    /// `tests/watcher_stop.rs` has the other half, a real watcher that is
    /// dropped.
    #[test]
    fn a_channel_that_closes_under_a_live_watcher_is_an_error() {
        let level = |stopping| {
            let log = tempfile::NamedTempFile::new().unwrap();
            let subscriber = tracing_subscriber::fmt()
                .with_writer(Arc::new(log.reopen().unwrap()))
                .with_ansi(false)
                .finish();
            tracing::subscriber::with_default(subscriber, || log_exit(&kb(), stopping));
            fs::read_to_string(log.path()).unwrap()
        };
        assert!(level(false).contains(" ERROR "));
        assert!(level(true).contains(" INFO "));
    }

    #[test]
    fn watch_mode_parse_handles_case_whitespace_and_unknown() {
        assert_eq!(WatchMode::parse("poll"), WatchMode::Poll);
        assert_eq!(WatchMode::parse("  POLL "), WatchMode::Poll);
        assert_eq!(WatchMode::parse("Native"), WatchMode::Native);
        assert_eq!(WatchMode::parse("auto"), WatchMode::Auto);
        // empty + unrecognised both fall back to Auto (the latter also warns).
        assert_eq!(WatchMode::parse(""), WatchMode::Auto);
        assert_eq!(WatchMode::parse("polling"), WatchMode::Auto);
    }

    #[test]
    fn with_poll_interval_overrides_default() {
        let cfg = WatcherConfig::new(kb(), vec![])
            .with_watch_mode(WatchMode::Poll)
            .with_poll_interval(Duration::from_millis(250));
        assert_eq!(cfg.poll_interval, Duration::from_millis(250));
        assert_eq!(cfg.watch_mode, WatchMode::Poll);
    }

    /// An `IngestSink` for watcher tests. These assert on the bus MIRROR (the
    /// sink emits `watch.*` to the bus before pushing to the channel), so the
    /// ingest receiver is intentionally dropped — `blocking_send` then fails
    /// silently after the mirror has already fired. (A real consumer is tested
    /// separately in `indexer.rs`.)
    fn test_sink(bus: &Arc<EventBus>) -> IngestSink {
        let (tx, _rx) = tokio::sync::mpsc::channel(crate::indexer::INGEST_QUEUE_CAPACITY);
        IngestSink::new(tx, bus.clone(), kb())
    }

    /// Wait up to 5 s for an envelope of the given type to appear.
    async fn next_typed(
        rx: &mut tokio::sync::broadcast::Receiver<crate::types::Envelope>,
        type_: &str,
    ) -> Option<crate::types::Envelope> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            match timeout(Duration::from_millis(200), rx.recv()).await {
                Ok(Ok(env)) if env.type_ == type_ => return Some(env),
                Ok(Ok(_)) => continue,
                Ok(Err(_)) | Err(_) => continue,
            }
        }
        None
    }

    #[tokio::test]
    async fn initial_walk_emits_create_for_existing_html() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("a.html"), "<html></html>").unwrap();
        fs::write(tmp.path().join("b.html"), "<html></html>").unwrap();
        fs::write(tmp.path().join("ignore.txt"), "no").unwrap();

        let bus = Arc::new(EventBus::default());
        let _w = Watcher::start(
            WatcherConfig::new(kb(), vec![tmp.path().to_path_buf()])
                .with_debounce(Duration::from_millis(50)),
            test_sink(&bus),
        )
        .unwrap();

        // The initial walk now runs on the watcher's drain thread (so the
        // sink's blocking_send back-pressures off the tokio runtime). Poll the
        // bus replay ring until both creates land.
        let creates = timeout(Duration::from_secs(5), async {
            loop {
                let n = bus
                    .snapshot_since(0)
                    .iter()
                    .filter(|e| e.type_ == "watch.create")
                    .count();
                if n >= 2 {
                    return n;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("initial-walk creates did not appear");
        assert_eq!(creates, 2, "two .html files should yield two creates");
    }

    /// X2 — the watcher's initial walk skips operator-excluded files (the
    /// gate rides the sink, exactly like skip_patterns ride the config).
    #[tokio::test]
    async fn initial_walk_skips_excluded_files() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("keep.html"), "<html></html>").unwrap();
        fs::write(tmp.path().join("drop.html"), "<html></html>").unwrap();

        let bus = Arc::new(EventBus::default());
        let gate = crate::exclusions::IngestGate::default();
        gate.add_excluded("drop.html");
        let _w = Watcher::start(
            WatcherConfig::new(kb(), vec![tmp.path().to_path_buf()])
                .with_debounce(Duration::from_millis(50)),
            test_sink(&bus).with_gate(gate),
        )
        .unwrap();

        let creates = timeout(Duration::from_secs(5), async {
            loop {
                let creates: Vec<_> = bus
                    .snapshot_since(0)
                    .into_iter()
                    .filter(|e| e.type_ == "watch.create")
                    .collect();
                if !creates.is_empty() {
                    return creates;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("initial-walk create did not appear");
        assert_eq!(creates.len(), 1, "the excluded file must not walk");
        assert!(creates[0].payload["path"]
            .as_str()
            .unwrap()
            .ends_with("keep.html"));
    }

    /// SC1 — the initial walk's known-mtimes gate (the restart storm's
    /// feeder #1): a file whose disk mtime matches its stored mtime is
    /// NOT emitted; a mismatched or unknown file still is. Pre-SC1 every
    /// restart emitted ALL files, each one a downstream read+hash and an
    /// unconditional `touch_mtime` UPDATE commit.
    #[tokio::test]
    async fn initial_walk_skips_files_with_matching_stored_mtime() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["same.html", "touched.html", "unknown.html"] {
            fs::write(tmp.path().join(name), "<html></html>").unwrap();
        }
        let mtime_of = |name: &str| -> i64 {
            fs::metadata(tmp.path().join(name))
                .unwrap()
                .modified()
                .unwrap()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64
        };
        let mut known = HashMap::new();
        // Matches disk → must be skipped.
        known.insert(tmp.path().join("same.html"), mtime_of("same.html"));
        // Stored ≠ disk (the git-checkout / genuinely-touched shape) → emits.
        known.insert(
            tmp.path().join("touched.html"),
            mtime_of("touched.html") - 7,
        );
        // unknown.html absent from the map → emits.

        let bus = Arc::new(EventBus::default());
        let _w = Watcher::start(
            WatcherConfig::new(kb(), vec![tmp.path().to_path_buf()])
                .with_debounce(Duration::from_millis(50))
                .with_known_mtimes(known),
            test_sink(&bus),
        )
        .unwrap();

        let creates = timeout(Duration::from_secs(5), async {
            loop {
                let creates: Vec<_> = bus
                    .snapshot_since(0)
                    .into_iter()
                    .filter(|e| e.type_ == "watch.create")
                    .collect();
                if creates.len() >= 2 {
                    return creates;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("expected creates did not appear");
        // Settle briefly: a late (wrong) emit for same.html would land now.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let paths: Vec<String> = bus
            .snapshot_since(0)
            .into_iter()
            .filter(|e| e.type_ == "watch.create")
            .map(|e| e.payload["path"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            paths.len(),
            2,
            "exactly the mismatched + unknown files emit: {paths:?}"
        );
        assert!(paths.iter().any(|p| p.ends_with("touched.html")));
        assert!(paths.iter().any(|p| p.ends_with("unknown.html")));
        assert!(
            !paths.iter().any(|p| p.ends_with("same.html")),
            "an unchanged already-indexed file must not re-emit on restart"
        );
        drop(creates);
    }

    /// X2/D6 — a paused source's watcher is quiet: no initial walk, no live
    /// events; resuming (a live gate flip) lets subsequent events flow.
    #[tokio::test]
    async fn paused_source_watches_silently_until_resumed() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("preexisting.html"), "<html></html>").unwrap();

        let bus = Arc::new(EventBus::default());
        let gate = crate::exclusions::IngestGate::default();
        gate.set_paused(true);
        let _w = Watcher::start(
            WatcherConfig::new(kb(), vec![tmp.path().to_path_buf()])
                .with_debounce(Duration::from_millis(50)),
            test_sink(&bus).with_gate(gate.clone()),
        )
        .unwrap();

        // While paused: neither the initial walk nor a live create emits.
        fs::write(tmp.path().join("while-paused.html"), "<html></html>").unwrap();
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(
            bus.snapshot_since(0)
                .iter()
                .all(|e| !e.type_.starts_with("watch.")),
            "a paused source must emit no watch.* at all"
        );

        // Resume (live flip — same Arc the drain thread reads) → new events flow.
        gate.set_paused(false);
        fs::write(tmp.path().join("after-resume.html"), "<html></html>").unwrap();
        let ok = timeout(Duration::from_secs(5), async {
            loop {
                if bus.snapshot_since(0).iter().any(|e| {
                    e.type_ == "watch.create"
                        && e.payload["path"]
                            .as_str()
                            .unwrap_or("")
                            .ends_with("after-resume.html")
                }) {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or(false);
        assert!(ok, "after resume, live events must flow again");
    }

    /// X2 — live events for an excluded path are dropped at `emit_for_paths`.
    #[tokio::test]
    async fn live_event_for_excluded_file_is_ignored() {
        let tmp = tempfile::tempdir().unwrap();
        let bus = Arc::new(EventBus::default());
        let gate = crate::exclusions::IngestGate::default();
        gate.add_excluded("drop.html");
        let _w = Watcher::start(
            WatcherConfig::new(kb(), vec![tmp.path().to_path_buf()])
                .with_debounce(Duration::from_millis(50)),
            test_sink(&bus).with_gate(gate),
        )
        .unwrap();

        // The excluded file first, then the keeper: both land in the same
        // debounce flush, so if the excluded one were going to emit it would
        // be present by the time the keeper's create appears.
        fs::write(tmp.path().join("drop.html"), "<html></html>").unwrap();
        fs::write(tmp.path().join("keep.html"), "<html></html>").unwrap();

        let creates = timeout(Duration::from_secs(5), async {
            loop {
                let creates: Vec<_> = bus
                    .snapshot_since(0)
                    .into_iter()
                    .filter(|e| e.type_ == "watch.create")
                    .collect();
                if creates.iter().any(|e| {
                    e.payload["path"]
                        .as_str()
                        .unwrap_or("")
                        .ends_with("keep.html")
                }) {
                    return creates;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("keeper create did not appear");
        assert!(
            !creates.iter().any(|e| e.payload["path"]
                .as_str()
                .unwrap_or("")
                .ends_with("drop.html")),
            "the excluded file's live event must be dropped"
        );
    }

    /// A link created in a watched corpus is treated the way the walks treat
    /// it: skipped, wherever it points. A regular file still emits.
    #[cfg(unix)]
    #[test]
    fn live_event_for_a_link_is_ignored() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("corpus");
        fs::create_dir_all(root.join("dir.html")).unwrap();
        let outside = tmp.path().join("outside.html");
        fs::write(&outside, "<html></html>").unwrap();
        fs::write(root.join("real.html"), "<html></html>").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("out.html")).unwrap();
        std::os::unix::fs::symlink(root.join("real.html"), root.join("alias.html")).unwrap();

        let bus = Arc::new(EventBus::default());
        let sink = test_sink(&bus);
        let sources = vec![root.clone()];
        let paths: Vec<PathBuf> = ["out.html", "alias.html", "dir.html", "real.html"]
            .iter()
            .map(|n| root.join(n))
            .collect();
        for kind in [WatchKind::Created, WatchKind::Modified] {
            emit_for_paths(&sink, kind, &paths, &sources, &[]);
        }
        let emitted: Vec<String> = bus
            .snapshot_since(0)
            .iter()
            .map(|e| e.payload["path"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(emitted.len(), 2, "{emitted:?}");
        assert!(emitted.iter().all(|p| p.ends_with("real.html")));

        // Deletes are not filtered: the path is gone or replaced either way.
        emit_for_paths(&sink, WatchKind::Deleted, &paths[..1], &sources, &[]);
        assert!(bus
            .snapshot_since(0)
            .iter()
            .any(|e| e.type_ == "watch.delete"));
    }

    /// Source-relative paths of every `type_` event so far, sorted.
    fn emitted(bus: &EventBus, root: &Path, type_: &str) -> Vec<String> {
        let mut paths: Vec<String> = bus
            .snapshot_since(0)
            .iter()
            .filter(|e| e.type_ == type_)
            .map(|e| {
                Path::new(e.payload["path"].as_str().unwrap())
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        paths.sort();
        paths
    }

    /// Wait until the paths of the `type_` events are exactly `expected`.
    /// Repeats are allowed: a real backend may report a path twice.
    fn wait_for_paths(bus: &EventBus, root: &Path, type_: &str, expected: &[&str]) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let mut paths = emitted(bus, root, type_);
            paths.dedup();
            if paths == expected {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{type_}: got {paths:?}, expected {expected:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Write `rel` under `root`, with its parent directories.
    fn seed(root: &Path, rel: &str) {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "<html></html>").unwrap();
    }

    /// A debounced event as the backend would deliver it, without waiting for
    /// one: the files under a new directory get none here, which is the race.
    fn debounced(kind: EventKind, paths: &[PathBuf]) -> DebouncedEvent {
        let event = paths
            .iter()
            .fold(notify::Event::new(kind), |e, p| e.add_path(p.clone()));
        DebouncedEvent::new(event, Instant::now())
    }

    const NEW_DIR: EventKind = EventKind::Create(CreateKind::Folder);
    const RENAMED: EventKind = EventKind::Modify(ModifyKind::Name(RenameMode::Both));
    const MOVED_IN: EventKind = EventKind::Modify(ModifyKind::Name(RenameMode::To));

    /// A directory moved in from outside is reported by one event for the
    /// directory. Its files must be sent all the same.
    #[test]
    fn a_filled_directory_moved_in_sends_its_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("corpus");
        seed(&root, "first.html");
        seed(tmp.path(), "outside/a.html");
        seed(tmp.path(), "outside/sub/b.md");

        let bus = Arc::new(EventBus::default());
        let _w = Watcher::start(
            WatcherConfig::new(kb(), vec![root.clone()]).with_debounce(Duration::from_millis(50)),
            test_sink(&bus),
        )
        .unwrap();
        // The initial walk must be over, or it could be what finds the files.
        wait_for_paths(&bus, &root, "watch.create", &["first.html"]);
        fs::rename(tmp.path().join("outside"), root.join("batch")).unwrap();

        wait_for_paths(
            &bus,
            &root,
            "watch.create",
            &["batch/a.html", "batch/sub/b.md", "first.html"],
        );
    }

    /// A directory renamed inside the corpus sends the new path of each file.
    #[test]
    fn a_directory_renamed_inside_the_corpus_sends_its_new_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        seed(&root, "old/a.html");
        seed(&root, "old/sub/b.md");

        let bus = Arc::new(EventBus::default());
        let _w = Watcher::start(
            WatcherConfig::new(kb(), vec![root.clone()]).with_debounce(Duration::from_millis(50)),
            test_sink(&bus),
        )
        .unwrap();
        // The initial walk must be over, or it could be what finds the new paths.
        let old = ["old/a.html", "old/sub/b.md"];
        wait_for_paths(&bus, &root, "watch.create", &old);
        fs::rename(root.join("old"), root.join("new")).unwrap();

        wait_for_paths(
            &bus,
            &root,
            "watch.create",
            &["new/a.html", "new/sub/b.md", "old/a.html", "old/sub/b.md"],
        );
    }

    /// One flush can report a directory, one inside it and files in there that
    /// were written, renamed or moved in. Each indexable file is sent once, and
    /// nothing else is.
    #[test]
    fn a_new_directory_sends_each_indexable_file_once() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        for rel in [
            "a/top.html",
            "a/arrived.html",
            "a/b/missed.md",
            "a/b/renamed.html",
            "a/b/seen.html",
            "a/notes.txt",
            "a/kb.toml",
        ] {
            seed(&root, rel);
        }

        let bus = Arc::new(EventBus::default());
        let events = [
            debounced(NEW_DIR, &[root.join("a/b")]),
            debounced(NEW_DIR, &[root.join("a")]),
            debounced(
                EventKind::Create(CreateKind::File),
                &[root.join("a/b/seen.html")],
            ),
            debounced(
                RENAMED,
                &[root.join("old.html"), root.join("a/b/renamed.html")],
            ),
            debounced(MOVED_IN, &[root.join("a/arrived.html")]),
        ];
        dispatch_flush(&test_sink(&bus), &events, std::slice::from_ref(&root), &[]);

        assert_eq!(
            emitted(&bus, &root, "watch.create"),
            [
                "a/arrived.html",
                "a/b/missed.md",
                "a/b/renamed.html",
                "a/b/seen.html",
                "a/top.html"
            ]
        );
    }

    /// Comments follow a rename, so its ends are never guessed. A target that
    /// is not there makes it a delete, which the indexer checks again. Only a
    /// target whose own events are sent goes out as a rename, in the order
    /// reported: they will tell where the file went.
    #[test]
    fn a_rename_without_its_target_is_not_guessed() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        seed(&root, "a.html");
        let a = root.join("a.html");
        let sent = |target: &str| {
            let (tx, mut rx) = tokio::sync::mpsc::channel(8);
            let sink = IngestSink::new(tx, Arc::new(EventBus::default()), kb());
            let events = [debounced(RENAMED, &[a.clone(), root.join(target)])];
            dispatch_flush(&sink, &events, std::slice::from_ref(&root), &[]);
            drop(sink);
            std::iter::from_fn(|| rx.blocking_recv()).collect::<Vec<_>>()
        };

        let unindexed = sent("gone.tmp");
        assert_eq!(unindexed[0].kind, WatchKind::Deleted);
        assert_eq!(unindexed[0].path, a);
        assert!(unindexed.iter().all(|w| w.kind != WatchKind::Moved));

        let indexed = sent("gone.html");
        assert_eq!(indexed[0].kind, WatchKind::Moved);
        let [rename] = indexed[0].renames.as_slice() else {
            panic!("one rename: {:?}", indexed[0].renames);
        };
        assert_eq!(rename.from, a);
        assert_eq!(rename.to, root.join("gone.html"));
        assert!(indexed.iter().all(|w| w.kind != WatchKind::Deleted));
    }

    /// Skip patterns and exclusions are relative to the source root, not to the
    /// new directory, and a paused source sends nothing.
    #[test]
    fn a_new_directory_goes_through_the_live_event_gates() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        for rel in [
            "templates/new/skipped.html",
            "notes/excluded.html",
            "notes/kept.html",
        ] {
            seed(&root, rel);
        }
        let events = [
            debounced(NEW_DIR, &[root.join("templates/new")]),
            debounced(NEW_DIR, &[root.join("notes")]),
        ];
        let sources = [root.clone()];
        let skips = ["templates/**".to_string()];
        let gate = crate::exclusions::IngestGate::default();
        gate.add_excluded("notes/excluded.html");
        let bus = Arc::new(EventBus::default());
        let sink = test_sink(&bus).with_gate(gate.clone());

        gate.set_paused(true);
        dispatch_flush(&sink, &events, &sources, &skips);
        assert!(emitted(&bus, &root, "watch.create").is_empty());

        gate.set_paused(false);
        dispatch_flush(&sink, &events, &sources, &skips);
        assert_eq!(emitted(&bus, &root, "watch.create"), ["notes/kept.html"]);
    }

    /// The scan follows no link: not when the new entry is one, and not when a
    /// new directory holds one.
    #[cfg(unix)]
    #[test]
    fn a_new_directory_scan_follows_no_link() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("corpus");
        seed(tmp.path(), "outside/secret.html");
        seed(&root, "real/page.html");
        let outside = tmp.path().join("outside");
        symlink(&outside, root.join("linked")).unwrap();
        symlink(&outside, root.join("real/linked")).unwrap();
        symlink(outside.join("secret.html"), root.join("real/alias.html")).unwrap();

        let bus = Arc::new(EventBus::default());
        let events = [
            debounced(MOVED_IN, &[root.join("linked")]),
            debounced(MOVED_IN, &[root.join("real")]),
        ];
        dispatch_flush(&test_sink(&bus), &events, std::slice::from_ref(&root), &[]);

        assert_eq!(emitted(&bus, &root, "watch.create"), ["real/page.html"]);
    }

    fn overflow() -> DebouncedEvent {
        DebouncedEvent::new(
            notify::Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan),
            Instant::now(),
        )
    }

    /// notify reports dropped events as a flagged event. It must reach
    /// subscribers and start a walk, once per flush.
    #[test]
    fn a_flagged_event_reports_the_overflow_and_rescans() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        seed(&root, "missed.html");

        let bus = Arc::new(EventBus::default());
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(Ok(vec![overflow(), overflow()])).unwrap();
        // With the sender gone the loop ends after this flush.
        drop(tx);
        drain_loop(
            rx,
            test_sink(&bus),
            vec![root.clone()],
            Vec::new(),
            HashMap::new(),
        );

        let lagged = bus
            .snapshot_since(0)
            .iter()
            .filter(|e| e.type_ == "watcher.lagged")
            .count();
        assert_eq!(lagged, 1);
        // The initial walk sends creates; only the rescan sends a modify.
        wait_for_paths(&bus, &root, "watch.modify", &["missed.html"]);
    }

    /// Overflows during a rescan neither get lost nor start a walk each: one
    /// more walk follows for all of them.
    #[test]
    fn overflows_during_a_rescan_share_one_more_walk() {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        tx.try_send(()).unwrap();
        let mut tx = Some(tx);
        let mut walks = 0;
        rescan_loop(&rx, Duration::ZERO, || {
            walks += 1;
            if walks == 1 {
                let tx = tx.as_ref().unwrap();
                assert!(tx.try_send(()).is_ok());
                assert!(tx.try_send(()).is_err(), "one request is enough");
            } else {
                // Without a sender the loop ends.
                tx = None;
            }
        });
        assert_eq!(walks, 2);
    }

    /// The queue can overflow again during a rescan. The walk this asks for waits out
    /// the pause, and the loop ends in that pause when the sender goes.
    #[test]
    fn a_rescan_requested_by_a_rescan_waits_for_the_pause() {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        tx.try_send(()).unwrap();
        let mut tx = Some(tx);
        let mut walks = 0;
        rescan_loop(&rx, RESCAN_PAUSE, || {
            walks += 1;
            if let Some(tx) = tx.take() {
                tx.try_send(()).unwrap();
            }
        });
        assert_eq!(walks, 1);
    }

    /// Two overflows, then the watcher stops: one walk runs, and the rescan
    /// thread lets go of the ingest channel instead of sitting out its pause.
    #[test]
    fn the_rescan_thread_ends_with_the_watcher() {
        let tmp = tempfile::tempdir().unwrap();
        seed(tmp.path(), "a.html");
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        let sink = IngestSink::new(tx, Arc::new(EventBus::default()), kb());
        let (flushes, flushed) = std::sync::mpsc::channel();
        flushes.send(Ok(vec![overflow()])).unwrap();
        flushes.send(Ok(vec![overflow()])).unwrap();
        drop(flushes);
        drain_loop(
            flushed,
            sink,
            vec![tmp.path().to_path_buf()],
            Vec::new(),
            HashMap::new(),
        );

        // The channel closes once the thread has dropped its sender. The
        // initial walk sends a create, a rescan a modify.
        let mut kinds = Vec::new();
        while let Some(work) = rx.blocking_recv() {
            kinds.push(work.kind);
        }
        assert_eq!(kinds, [WatchKind::Created, WatchKind::Modified]);
    }

    /// An unmount seen by the polling backend: the removals must not reach the
    /// indexer, over any number of flushes, until files arrive again.
    #[cfg(unix)]
    #[test]
    fn removals_after_an_unmount_are_dropped() {
        use notify::event::MetadataKind;

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let file = root.join("a.html");
        // How many events of a one-event flush are left.
        let left = |roots: &mut [RootDevice], kind: EventKind, path: &Path| {
            let mut events = one_event(kind, path);
            drop_unmounted_removals(&kb(), roots, &mut events);
            events.len()
        };
        let removed = EventKind::Remove(RemoveKind::Any);
        let touched = EventKind::Modify(ModifyKind::Metadata(MetadataKind::WriteTime));
        let created = EventKind::Create(CreateKind::Any);

        let here = RootDevice::of(&root);
        let mut roots = [here.clone()];
        assert_eq!(left(&mut roots, removed, &file), 1, "an ordinary delete");

        // As if the root had been a mounted disk, or a bind mount of the same
        // disk, when the watch started.
        let (dev, ino) = here.id.unwrap();
        for before in [(dev.wrapping_add(1), ino), (dev, ino.wrapping_add(1))] {
            roots[0].id = Some(before);
            assert_eq!(left(&mut roots, removed, &file), 0, "after the unmount");
            // Neither the root itself nor a file written just before the
            // unmount shows that files are back.
            assert_eq!(left(&mut roots, touched, &root), 1);
            assert_eq!(left(&mut roots, touched, &file), 1);
            assert_eq!(left(&mut roots, removed, &file), 0, "a later flush");

            fs::write(&file, "<html></html>").unwrap();
            assert_eq!(left(&mut roots, created, &file), 1, "arrivals pass");
            fs::remove_file(&file).unwrap();
            assert_eq!(left(&mut roots, removed, &file), 1, "deletes count again");
        }
    }

    #[cfg(unix)]
    fn one_event(kind: EventKind, path: &Path) -> Vec<DebouncedEvent> {
        vec![DebouncedEvent::new(
            notify::Event::new(kind).add_path(path.to_path_buf()),
            Instant::now(),
        )]
    }

    /// An unmount as `notify` reports it on inotify.
    fn unmounted(path: PathBuf) -> DebouncedEvent {
        let event = notify::Event::new(EventKind::Remove(RemoveKind::Other))
            .add_path(path)
            .set_info("unmount");
        DebouncedEvent::new(event, Instant::now())
    }

    /// inotify reports an unmount as a removal of each watched path. None of
    /// them is a delete, whatever the path is named and also when the root is
    /// the same directory again. A real delete in the same flush counts.
    #[test]
    fn an_unmount_deletes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        seed(&root, "sub.html/a.html");
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let sink = IngestSink::new(tx, Arc::new(EventBus::default()), kb());
        let (flushes, flushed) = std::sync::mpsc::channel();
        let sources = vec![root.clone()];
        let event_loop = std::thread::spawn(move || {
            drain_loop(flushed, sink, sources, Vec::new(), HashMap::new())
        });
        assert_eq!(rx.blocking_recv().unwrap().kind, WatchKind::Created);

        let deleted = root.join("deleted.html");
        flushes
            .send(Ok(vec![
                unmounted(root.join("sub.html/deep")),
                unmounted(root.join("sub.html")),
                unmounted(root.join("kb.toml")),
                unmounted(root.clone()),
                debounced(
                    EventKind::Remove(RemoveKind::File),
                    std::slice::from_ref(&deleted),
                ),
            ]))
            .unwrap();
        drop(flushes);
        event_loop.join().unwrap();

        let sent = rx.blocking_recv().expect("the real delete is sent");
        assert_eq!((sent.kind, sent.path), (WatchKind::Deleted, deleted));
        assert!(rx.blocking_recv().is_none(), "no unmount is sent");
    }

    /// Only the unmount is left out: the polling backend reports the removal
    /// of a link or a socket with the same kind.
    #[test]
    fn a_removal_of_another_kind_is_not_an_unmount() {
        let path = PathBuf::from("/corpus/a");
        assert!(is_unmount(&unmounted(path.clone())));
        for kind in [RemoveKind::Other, RemoveKind::Folder, RemoveKind::Any] {
            let event = debounced(EventKind::Remove(kind), std::slice::from_ref(&path));
            assert!(!is_unmount(&event));
        }
    }

    /// The event loop itself drops such removals, and marks a delete it does
    /// send with the root it was seen on.
    #[cfg(unix)]
    #[test]
    fn the_event_loop_distrusts_deletes_under_a_replaced_root() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("src");
        fs::create_dir(&root).unwrap();
        let file = root.join("a.html");
        fs::write(&file, "<html></html>").unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let sink = IngestSink::new(tx, Arc::new(EventBus::default()), kb());
        let (flushes, flushed) = std::sync::mpsc::channel();
        let sources = vec![root.clone()];
        let event_loop = std::thread::spawn(move || {
            drain_loop(flushed, sink, sources, Vec::new(), HashMap::new())
        });
        // Sent by the initial walk, so the loop knows the root by now.
        assert_eq!(rx.blocking_recv().unwrap().kind, WatchKind::Created);

        // An empty mount point where the disk was.
        fs::rename(&root, tmp.path().join("away")).unwrap();
        fs::create_dir(&root).unwrap();
        let removed = EventKind::Remove(RemoveKind::Any);
        let renamed = EventKind::Modify(ModifyKind::Name(RenameMode::From));
        flushes.send(Ok(one_event(removed, &file))).unwrap();
        flushes.send(Ok(one_event(renamed, &file))).unwrap();
        drop(flushes);
        event_loop.join().unwrap();

        let sent = rx.blocking_recv().expect("the rename is sent");
        assert_eq!(sent.kind, WatchKind::Deleted);
        assert!(sent.seen_on.unwrap().moved());
        assert!(rx.blocking_recv().is_none(), "the removal is not");
    }

    #[tokio::test]
    async fn start_tolerates_missing_source_dir() {
        // A2 — adding a kb that points at a folder which doesn't exist yet must
        // NOT fail the daemon boot. arm_debouncer used to propagate notify's
        // ENOENT, which rolled back EVERY corpus. Now it skip-and-warns: the
        // watcher arms, the kb boots empty.
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("does-not-exist-yet");
        assert!(!missing.exists());

        let bus = Arc::new(EventBus::default());
        let started = Watcher::start(
            WatcherConfig::new(kb(), vec![missing]).with_debounce(Duration::from_millis(50)),
            test_sink(&bus),
        );
        assert!(
            started.is_ok(),
            "watcher must boot (skip-and-warn) on a missing source dir, not error",
        );
    }

    #[tokio::test]
    async fn create_event_after_start_is_published() {
        let tmp = tempfile::tempdir().unwrap();
        let bus = Arc::new(EventBus::default());
        let mut rx = bus.subscribe();

        let _w = Watcher::start(
            WatcherConfig::new(kb(), vec![tmp.path().to_path_buf()])
                .with_debounce(Duration::from_millis(50)),
            test_sink(&bus),
        )
        .unwrap();

        fs::write(tmp.path().join("new.html"), "<html></html>").unwrap();

        let env = next_typed(&mut rx, "watch.create")
            .await
            .expect("no create");
        let path = env.payload["path"].as_str().unwrap();
        assert!(path.ends_with("new.html"));
        assert_eq!(env.payload["kb"].as_str().unwrap(), "smoke");
    }

    #[tokio::test]
    async fn modify_event_after_start_is_published() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("file.html");
        fs::write(&p, "<html>v1</html>").unwrap();

        let bus = Arc::new(EventBus::default());
        let _w = Watcher::start(
            WatcherConfig::new(kb(), vec![tmp.path().to_path_buf()])
                .with_debounce(Duration::from_millis(50)),
            test_sink(&bus),
        )
        .unwrap();

        // Drain the initial-walk create.
        let mut rx = bus.subscribe();

        // Sleep a beat so the watcher's inotify subscription is live before
        // we mutate. (notify's setup is async-ish on Linux.)
        tokio::time::sleep(Duration::from_millis(150)).await;
        fs::write(&p, "<html>v2</html>").unwrap();

        let env = next_typed(&mut rx, "watch.modify")
            .await
            .expect("no modify");
        let path = env.payload["path"].as_str().unwrap();
        assert!(path.ends_with("file.html"));
    }

    /// v0.44 X4 — `kb sessions capture` and `kb sessions rescrub --apply`
    /// replace a capture by writing `<name>.html.tmp` and renaming it over the
    /// live file. The watcher must publish the FINAL path (so the daemon
    /// re-indexes the rewritten bytes) and never the `.tmp` sibling.
    #[tokio::test]
    async fn atomic_tmp_rename_over_an_existing_file_republishes_the_final_path() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("session.html");
        fs::write(&p, "<html>v1</html>").unwrap();

        let bus = Arc::new(EventBus::default());
        let _w = Watcher::start(
            WatcherConfig::new(kb(), vec![tmp.path().to_path_buf()])
                .with_debounce(Duration::from_millis(50)),
            test_sink(&bus),
        )
        .unwrap();
        let mut rx = bus.subscribe();
        tokio::time::sleep(Duration::from_millis(150)).await;

        let staged = tmp.path().join("session.html.tmp");
        fs::write(&staged, "<html>v2</html>").unwrap();
        fs::rename(&staged, &p).unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut final_seen = false;
        while Instant::now() < deadline && !final_seen {
            if let Ok(Ok(env)) = timeout(Duration::from_millis(200), rx.recv()).await {
                let path = env.payload["path"].as_str().unwrap_or("");
                assert!(!path.ends_with(".tmp"), "tmp sibling leaked: {path}");
                if (env.type_ == "watch.create" || env.type_ == "watch.modify")
                    && path.ends_with("session.html")
                {
                    final_seen = true;
                }
            }
        }
        assert!(final_seen, "no create/modify for the renamed-over file");
    }

    // The Poll backend (`watch_mode = "poll"`, `HeldDebouncer::Poll`) is
    // otherwise only compile-checked. Drive a real `notify::PollWatcher` with a
    // short re-stat interval and assert a live CREATE is published end-to-end —
    // this is the backend WSL `/mnt/*` + SMB/NFS users actually run, and a new
    // file is the change `PollWatcher` detects most deterministically (a
    // metadata-only modify depends on mtime granularity). Polling is
    // backend-agnostic. The reconcile pass is the correctness backstop
    // regardless of live delivery.
    #[tokio::test]
    async fn poll_backend_publishes_live_create() {
        let tmp = tempfile::tempdir().unwrap();
        // One pre-existing file so the watcher's first scan has a baseline.
        fs::write(tmp.path().join("seed.html"), "<html>seed</html>").unwrap();

        let bus = Arc::new(EventBus::default());
        let _w = Watcher::start(
            WatcherConfig::new(kb(), vec![tmp.path().to_path_buf()])
                .with_watch_mode(WatchMode::Poll)
                .with_poll_interval(Duration::from_millis(100))
                .with_debounce(Duration::from_millis(50)),
            test_sink(&bus),
        )
        .unwrap();

        let mut rx = bus.subscribe();
        // Let the poll watcher establish its baseline scan before adding a file.
        tokio::time::sleep(Duration::from_millis(300)).await;
        fs::write(tmp.path().join("late.html"), "<html>added</html>").unwrap();

        // Wait specifically for the LIVE create of late.html — ignore the
        // initial-walk create of seed.html that may still be draining.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_late = false;
        while Instant::now() < deadline {
            match timeout(Duration::from_millis(200), rx.recv()).await {
                Ok(Ok(env))
                    if env.type_ == "watch.create"
                        && env.payload["path"]
                            .as_str()
                            .is_some_and(|p| p.ends_with("late.html")) =>
                {
                    saw_late = true;
                    break;
                }
                Ok(_) => continue,
                Err(_) => continue,
            }
        }
        assert!(
            saw_late,
            "poll backend did not deliver a live create for late.html"
        );
    }

    #[tokio::test]
    async fn delete_event_after_start_is_published() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("doomed.html");
        fs::write(&p, "<html></html>").unwrap();

        let bus = Arc::new(EventBus::default());
        let _w = Watcher::start(
            WatcherConfig::new(kb(), vec![tmp.path().to_path_buf()])
                .with_debounce(Duration::from_millis(50)),
            test_sink(&bus),
        )
        .unwrap();

        let mut rx = bus.subscribe();
        tokio::time::sleep(Duration::from_millis(150)).await;
        fs::remove_file(&p).unwrap();

        let env = next_typed(&mut rx, "watch.delete")
            .await
            .expect("no delete");
        let path = env.payload["path"].as_str().unwrap();
        assert!(path.ends_with("doomed.html"));
    }

    #[tokio::test]
    async fn non_html_files_are_ignored() {
        let tmp = tempfile::tempdir().unwrap();
        let bus = Arc::new(EventBus::default());
        let mut rx = bus.subscribe();

        let _w = Watcher::start(
            WatcherConfig::new(kb(), vec![tmp.path().to_path_buf()])
                .with_debounce(Duration::from_millis(50)),
            test_sink(&bus),
        )
        .unwrap();

        tokio::time::sleep(Duration::from_millis(150)).await;
        fs::write(tmp.path().join("notes.txt"), "hi").unwrap();

        // Should NOT see a watch.create for the .txt file.
        let result = timeout(Duration::from_millis(800), async {
            loop {
                match rx.recv().await {
                    Ok(env) if env.type_ == "watch.create" => return Some(env),
                    Ok(_) => continue,
                    Err(_) => return None,
                }
            }
        })
        .await;
        assert!(
            result.is_err() || result.unwrap().is_none(),
            ".txt file should not produce watch.create"
        );
    }

    #[test]
    fn ingest_gate_recognises_html_and_markdown() {
        use crate::indexer::is_indexable;
        assert!(is_indexable(Path::new("/x/y.html")));
        assert!(is_indexable(Path::new("/x/y.HTML")));
        assert!(is_indexable(Path::new("/x/y.htm")));
        assert!(is_indexable(Path::new("/x/y.md")));
        assert!(is_indexable(Path::new("/x/y.markdown")));
        assert!(!is_indexable(Path::new("/x/y.txt")));
        assert!(!is_indexable(Path::new("/x/y")));
    }

    #[test]
    fn is_config_file_recognises() {
        assert!(is_config_file(Path::new("/etc/kb/kb.toml")));
        assert!(is_config_file(Path::new("/x/daemons.toml")));
        assert!(!is_config_file(Path::new("/x/random.toml")));
    }

    #[test]
    fn skip_pattern_prefix_glob() {
        assert!(path_matches_skip_pattern(
            "templates/report-daily.html",
            "report-daily.html",
            "templates/**"
        ));
        assert!(path_matches_skip_pattern(
            "templates",
            "templates",
            "templates/**"
        ));
        assert!(!path_matches_skip_pattern(
            "ideas/templates/sample.html",
            "sample.html",
            "templates/**"
        ));
    }

    #[test]
    fn skip_pattern_recursive_middle() {
        assert!(!path_matches_skip_pattern(
            "features/archive/legacy/x.html",
            "x.html",
            "**/.git/**"
        ));
        assert!(path_matches_skip_pattern(
            "a/.git/HEAD",
            "HEAD",
            "**/.git/**"
        ));
        assert!(path_matches_skip_pattern(".git/foo", "foo", "**/.git/**"));
        assert!(path_matches_skip_pattern(
            "nested/deep/.git/bar",
            "bar",
            "**/.git/**"
        ));
    }

    #[test]
    fn skip_pattern_leaf_basename() {
        assert!(path_matches_skip_pattern(
            "foo/.DS_Store",
            ".DS_Store",
            "**/.DS_Store"
        ));
        assert!(path_matches_skip_pattern(
            ".DS_Store",
            ".DS_Store",
            "**/.DS_Store"
        ));
        assert!(!path_matches_skip_pattern(
            "foo/regular.html",
            "regular.html",
            "**/.DS_Store"
        ));
    }

    #[test]
    fn skip_pattern_extension_glob() {
        assert!(path_matches_skip_pattern(
            "scratch/tmp.tmp",
            "tmp.tmp",
            "*.tmp"
        ));
        assert!(path_matches_skip_pattern("a.tmp", "a.tmp", "*.tmp"));
        assert!(!path_matches_skip_pattern(
            "real.html",
            "real.html",
            "*.tmp"
        ));
        // v0.7.1 P2 — a file literally named `.tmp` (empty stem) matches
        // `*.tmp`; a file named `tmp` (no extension) does not.
        assert!(path_matches_skip_pattern("scratch/.tmp", ".tmp", "*.tmp"));
        assert!(!path_matches_skip_pattern("scratch/tmp", "tmp", "*.tmp"));
    }

    #[test]
    fn skip_pattern_literal_name() {
        // No wildcards: matches whole rel path OR basename.
        assert!(path_matches_skip_pattern(".git", ".git", ".git"));
        assert!(path_matches_skip_pattern("project/.git", ".git", ".git"));
        assert!(!path_matches_skip_pattern("git", "git", ".git"));
    }

    #[test]
    fn skip_pattern_empty_returns_false() {
        assert!(!path_matches_skip_pattern("a/b", "b", ""));
        assert!(!path_matches_skip_pattern("a/b", "b", "   "));
    }

    #[test]
    fn is_skipped_combines_patterns() {
        let base = Path::new("/kb");
        let templates_file = Path::new("/kb/templates/report-daily.html");
        let normal_file = Path::new("/kb/ideas/foo.html");
        let patterns = vec!["templates/**".to_string(), "**/.git/**".to_string()];
        assert!(is_skipped(templates_file, base, &patterns));
        assert!(!is_skipped(normal_file, base, &patterns));
    }

    #[test]
    fn is_skipped_empty_list_passes_everything() {
        let base = Path::new("/kb");
        let path = Path::new("/kb/whatever.html");
        assert!(!is_skipped(path, base, &[]));
    }

    #[tokio::test]
    async fn initial_walk_honours_skip_patterns() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("templates")).unwrap();
        fs::create_dir_all(tmp.path().join("ideas")).unwrap();
        fs::write(tmp.path().join("templates/skel.html"), "<html></html>").unwrap();
        fs::write(tmp.path().join("ideas/real.html"), "<html></html>").unwrap();

        let bus = Arc::new(EventBus::default());
        let _w = Watcher::start(
            WatcherConfig::new(kb(), vec![tmp.path().to_path_buf()])
                .with_debounce(Duration::from_millis(50))
                .with_skip_patterns(vec!["templates/**".to_string()]),
            test_sink(&bus),
        )
        .unwrap();

        // Initial walk runs on the drain thread now; poll until it settles.
        let creates = timeout(Duration::from_secs(5), async {
            loop {
                let creates: Vec<_> = bus
                    .snapshot_since(0)
                    .into_iter()
                    .filter(|e| e.type_ == "watch.create")
                    .collect();
                // Wait for at least one; templates/ must stay excluded.
                if !creates.is_empty() {
                    return creates;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("initial-walk create did not appear");
        assert_eq!(
            creates.len(),
            1,
            "templates/ skipped → 1 create for ideas/real.html"
        );
        let path = creates[0].payload["path"].as_str().unwrap();
        assert!(path.ends_with("ideas/real.html"));
    }
}
