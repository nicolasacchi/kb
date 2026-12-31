//! The kb-termd runner: one private tmux holder per session behind a
//! 0600 `runner.sock`, launched in a fixed start order (tap, anchor,
//! release) and shut down by exit keys plus a cgroup/process-group kill.
//!
//! The runner keeps NO database. Discovery globs `<run-dir>/s/*.sock` and
//! reads the `@kb_*` user options each holder carries, so a runner restart
//! re-lists and re-adopts (re-anchoring) sessions it did not launch.
//!
//! Per-session runtime state (in memory, plus durable tmux options):
//! the anchor client (with responder pump), the viewers map
//! (`(id, viewer) -> Viewer`), the `paste_only` flag that gates the
//! composer Enter, and a paste-buffer sequence number. The viewer set
//! and `paste_only` are also recorded in the `@kb_viewers` /
//! `@kb_paste_only` holder options (see [`persist`]) so a runner
//! restart re-opens viewers and forgets no guard. The grid owner
//! lives in the tmux `@kb_owner_grid` option, so it survives restarts.

pub mod agents;
pub mod anchor;
pub mod browser;
pub mod changes;
pub mod composer;
pub mod config;
pub mod copies;
pub mod desktop;
pub mod diff;
pub mod discovery;
pub mod enter;
pub mod exec;
pub mod files;
pub mod folder;
pub mod from_repo;
pub mod grid;
pub mod holders;
pub mod ids;
pub mod keys;
pub mod kill;
pub mod launch;
pub mod load;
pub mod look;
pub mod media;
pub mod memory;
pub mod meta;
pub mod outside;
pub mod own_copy;
pub mod paste;
pub mod pause;
pub mod persist;
pub mod place;
pub mod recent;
pub mod records;
pub mod repo_address;
pub mod rpc;
pub mod search;
pub mod server;
pub mod stream;
pub mod supervisor;
pub mod tail;
pub mod term_sessions;
pub mod tmux;
pub mod upload;
pub mod usage_limits;
pub mod way;

pub use config::RunnerConfig;

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use tokio::sync::Mutex;

use crate::runner::anchor::Anchor;
use crate::runner::config::SupervisorKind;
use crate::runner::supervisor::{DirectSupervisor, Supervisor, SystemdSupervisor};
use crate::runner::tmux::RealTmux;
use crate::viewer::{spawn_tmux_client, Viewer};

/// Machine-readable failure categories for the runner RPC (wire `code`).
#[derive(Debug, Clone)]
pub enum RunnerError {
    /// An id failed [`ids::valid_id`].
    InvalidId,
    /// A harness name is outside the closed set.
    InvalidHarness(String),
    /// A request failed validation or used an unsupported op/field.
    BadRequest(String),
    /// The id names no live session.
    NotFound(String),
    /// No control-mode tap attached within `tap_ready_secs`.
    TapTimeout(String),
    /// A tmux or holder operation failed.
    TmuxFailed(String),
    /// The pinned tmux binary is not the expected version.
    TmuxVersion(String),
    /// Unknown session (T9 ops).
    NoSession(String),
    /// Unknown viewer for this session.
    NoViewer(String),
    /// Viewer id outside `[a-z0-9:_-]{1,64}`.
    BadViewer(String),
    /// Malformed input (e.g. base64, a named-key payload).
    BadInput(String),
    /// Named key outside the closed table.
    BadKey(String),
    /// Paste text contains forbidden bytes.
    BadText(String),
    /// Grid size or owner out of bounds.
    BadSize(String),
    /// Paste too large (or empty).
    TooLarge(String),
    /// Too many viewers for one session.
    TooManyViewers(String),
    /// Multi-line paste while bracketed paste is off.
    MultiLineRefused(String),
    /// Enter refused: the session is blocked.
    Blocked(String),
    /// Enter refused: the last paste was `paste_only`.
    PasteOnly(String),
    /// Enter refused: output never went quiet. Also a file open the kernel
    /// kept answering "try again" to.
    Busy(String),
    /// The hidden client's writer is busy / the pty is closed.
    BusyPty(String),
    /// The grid is owned by someone else.
    GridOwned(String),
    /// An upload whose bytes are not a picture of an allowed type, or whose
    /// declared mime disagrees with the sniffed one (T18).
    BadImage(String),
    /// An upload could not be written (short body, timeout, disk).
    Io(String),
    /// Anything else the runner could not complete.
    Internal(String),
    /// A file read or listing named something that is not a regular file
    /// (or, for a listing, not a directory): a symlink, fifo, socket or
    /// device (FXLS).
    NotAFile(String),
    /// A file read or listing named a place outside its root (FXLS).
    OutsideRoot(String),
    /// A file read or listing named a browse root the request did not
    /// carry (BROWSEROOT).
    UnknownRoot(String),
    /// A file read or listing named a path the hard deny list refuses:
    /// dotenv files, private key material, a git object store (BROWSEROOT).
    Denied(String),
    /// A reap-only request found a holder that answers (BPH-A4): nothing was
    /// removed.
    NotStale(String),
    /// A pause was refused by one of its guards (BPH-S1): nothing changed.
    PauseAborted(PauseAbort, String),
    /// A copy for another way of a conversation, or the change to one, was
    /// refused; the code is the first field, one of [`way`].
    Way(&'static str, String),
    /// A program outside kb was not ended, and got no signal.
    Outside(outside::No),
    /// Input or an attach arrived for a terminal that is being paused
    /// (BPH-S1): the typed refusal the browser turns into "your text is
    /// kept".
    Pausing(String),
    /// Something the shared browser refuses (BROWSER).
    Browser(crate::wire::BrowserRefusal),
}

/// The guard that stopped a pause (BPH-S1). Every variant has its own wire
/// code, `aborted:<guard>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseAbort {
    /// A client sent input inside the quiet window.
    Input,
    /// A viewer or stream is attached.
    Viewer,
    /// The unit used more CPU than the ceiling.
    Cpu,
    /// The pane's foreground command is not the harness.
    Foreground,
    /// The input line holds text, or could not be read, or the window has
    /// more than one pane.
    Composer,
    /// Another operation holds the terminal, or a record already exists.
    Busy,
}

impl PauseAbort {
    /// The wire code.
    pub fn code(self) -> &'static str {
        match self {
            PauseAbort::Input => "aborted:input",
            PauseAbort::Viewer => "aborted:viewer",
            PauseAbort::Cpu => "aborted:cpu",
            PauseAbort::Foreground => "aborted:foreground",
            PauseAbort::Composer => "aborted:composer",
            PauseAbort::Busy => "aborted:busy",
        }
    }
}

impl RunnerError {
    /// The wire error code for this failure.
    pub fn code(&self) -> &'static str {
        match self {
            RunnerError::InvalidId => "invalid-id",
            RunnerError::InvalidHarness(_) => "invalid-harness",
            RunnerError::BadRequest(_) => "bad-request",
            RunnerError::NotFound(_) => "not-found",
            RunnerError::TapTimeout(_) => "tap-timeout",
            RunnerError::TmuxFailed(_) => "tmux-failed",
            RunnerError::TmuxVersion(_) => "tmux-version",
            RunnerError::NoSession(_) => "no-session",
            RunnerError::NoViewer(_) => "no-viewer",
            RunnerError::BadViewer(_) => "bad-viewer",
            RunnerError::BadInput(_) => "bad-input",
            RunnerError::BadKey(_) => "bad-key",
            RunnerError::BadText(_) => "bad-text",
            RunnerError::BadSize(_) => "bad-size",
            RunnerError::TooLarge(_) => "too-large",
            RunnerError::TooManyViewers(_) => "too-many-viewers",
            RunnerError::MultiLineRefused(_) => "multi-line-refused",
            RunnerError::Blocked(_) => "blocked",
            RunnerError::PasteOnly(_) => "paste-only",
            RunnerError::Busy(_) => "busy",
            RunnerError::BusyPty(_) => "busy-pty",
            RunnerError::GridOwned(_) => "grid-owned",
            RunnerError::BadImage(_) => "bad-image",
            RunnerError::Io(_) => "io",
            RunnerError::Internal(_) => "internal",
            RunnerError::NotAFile(_) => "not-a-file",
            RunnerError::OutsideRoot(_) => "outside-root",
            RunnerError::UnknownRoot(_) => "unknown-root",
            RunnerError::Denied(_) => "denied",
            RunnerError::NotStale(_) => "not-stale",
            RunnerError::PauseAborted(a, _) => a.code(),
            RunnerError::Way(code, _) => code,
            RunnerError::Outside(no) => no.code(),
            RunnerError::Pausing(_) => "pausing",
            RunnerError::Browser(why) => why.code(),
        }
    }

    /// Human-readable detail (never argv/env/secret-bearing text).
    pub fn message(&self) -> String {
        match self {
            RunnerError::InvalidId => "invalid session id".to_string(),
            RunnerError::InvalidHarness(h) => format!("unknown harness {h}"),
            RunnerError::Outside(no) => no.message().to_string(),
            RunnerError::Browser(why) => why.sentence().to_string(),
            RunnerError::BadRequest(m)
            | RunnerError::NotFound(m)
            | RunnerError::TapTimeout(m)
            | RunnerError::TmuxFailed(m)
            | RunnerError::TmuxVersion(m)
            | RunnerError::NoSession(m)
            | RunnerError::NoViewer(m)
            | RunnerError::BadViewer(m)
            | RunnerError::BadInput(m)
            | RunnerError::BadKey(m)
            | RunnerError::BadText(m)
            | RunnerError::BadSize(m)
            | RunnerError::TooLarge(m)
            | RunnerError::TooManyViewers(m)
            | RunnerError::MultiLineRefused(m)
            | RunnerError::Blocked(m)
            | RunnerError::PasteOnly(m)
            | RunnerError::Busy(m)
            | RunnerError::BusyPty(m)
            | RunnerError::GridOwned(m)
            | RunnerError::BadImage(m)
            | RunnerError::Io(m)
            | RunnerError::NotAFile(m)
            | RunnerError::OutsideRoot(m)
            | RunnerError::UnknownRoot(m)
            | RunnerError::Denied(m)
            | RunnerError::NotStale(m)
            | RunnerError::PauseAborted(_, m)
            | RunnerError::Way(_, m)
            | RunnerError::Pausing(m)
            | RunnerError::Internal(m) => m.clone(),
        }
    }
}

impl std::fmt::Display for RunnerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code(), self.message())
    }
}

impl std::error::Error for RunnerError {}

impl From<outside::No> for RunnerError {
    fn from(no: outside::No) -> Self {
        RunnerError::Outside(no)
    }
}

/// The per-id lock map: one `(mutex, live handles)` entry per session id.
type LockMap =
    std::sync::Arc<std::sync::Mutex<HashMap<String, (std::sync::Arc<Mutex<()>>, usize)>>>;

/// A refcounted per-id lock handle: dropping it removes the id's entry
/// from the [`Runner`] lock map when the last handle goes away, so the
/// map stays bounded by live sessions instead of growing one `Arc` per
/// id forever.
pub struct IdLock {
    map: LockMap,
    id: String,
    mutex: std::sync::Arc<Mutex<()>>,
}

impl IdLock {
    /// Lock the per-id mutex (serialises launch vs kill for one session).
    pub async fn lock(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.mutex.lock().await
    }

    /// Take the per-id mutex only if nobody holds it (the pause op refuses
    /// with `aborted:busy` instead of queueing behind another operation).
    pub fn try_lock(&self) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        self.mutex.try_lock().ok()
    }
}

impl Drop for IdLock {
    fn drop(&mut self) {
        let mut guard = self.map.lock().unwrap();
        if let Some((_, count)) = guard.get_mut(&self.id) {
            *count -= 1;
            if *count == 0 {
                guard.remove(&self.id);
            }
        }
    }
}

/// Which ids an operation (a launch, a kill, a pause) has a lock handle of
/// right now. Owns its share of the map, so a blocking task can carry it.
pub struct BusyIds(LockMap);

impl BusyIds {
    /// Whether an operation on `id` is under way or waiting.
    pub fn contains(&self, id: &str) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains_key(id)
    }
}

/// The runner. Generic over the supervisor so systemd and direct modes
/// compile without trait-object indirection on the async path.
type StreamSlots = std::sync::Arc<std::sync::Mutex<std::collections::HashSet<(String, String)>>>;

/// A stream's reserved viewer slot (FXSTREAM). Released on drop, so every
/// exit path of the stream (error, cancel, normal end) frees it.
#[derive(Debug)]
pub struct StreamSlot {
    slots: StreamSlots,
    key: (String, String),
    released: std::sync::Arc<tokio::sync::Notify>,
}

impl Drop for StreamSlot {
    fn drop(&mut self) {
        lock_slots(&self.slots).remove(&self.key);
        // Signal AFTER the key is gone, so a waiter that wakes sees the
        // slot free (tests wait on this instead of polling on a timer).
        self.released.notify_waiters();
    }
}

/// Lock the reserved-slot set, ignoring poison. The set is plain data
/// (insert/remove/count) that a panicking holder cannot leave half-written,
/// so recovering the guard is always sound; treating a poisoned lock as
/// "no slots" would make the viewer cap read 0 (fail open) and leak the
/// key of every slot dropped afterwards.
fn lock_slots(
    slots: &StreamSlots,
) -> std::sync::MutexGuard<'_, std::collections::HashSet<(String, String)>> {
    slots.lock().unwrap_or_else(|p| p.into_inner())
}

/// Removes a terminal's `pausing` mark on drop (BPH-S1).
pub(crate) struct PausingMark<'a, S: Supervisor> {
    runner: &'a Runner<S>,
    id: String,
}

impl<S: Supervisor> Drop for PausingMark<'_, S> {
    fn drop(&mut self) {
        self.runner
            .pausing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.id);
    }
}

/// Keys are held while this is alive ([`Runner::hold_keys`]).
pub(crate) struct HeldKeys<'a, S: Supervisor> {
    runner: &'a Runner<S>,
    id: String,
}

impl<S: Supervisor> Drop for HeldKeys<'_, S> {
    fn drop(&mut self) {
        self.runner
            .held
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.id);
    }
}

pub struct Runner<S: Supervisor> {
    pub cfg: RunnerConfig,
    pub tmux: RealTmux,
    pub supervisor: S,
    anchors: std::sync::Arc<Mutex<HashMap<String, Anchor>>>,
    /// Refcounted per-id locks: `(mutex, live handles)` per id. The map
    /// holds an entry only while an [`IdLock`] for it exists.
    locks: LockMap,
    viewers: std::sync::Arc<Mutex<HashMap<(String, String), Viewer>>>,
    /// Stream slots reserved at stream OPEN (FXSTREAM): `(session,
    /// viewer id)` pairs counted against `max_viewers_per_session` from
    /// the moment a `stream` is admitted until it ends, whether or not
    /// its lazily-opened hidden client exists yet.
    stream_slots: StreamSlots,
    /// Pulsed each time a [`StreamSlot`] is released.
    slot_released: std::sync::Arc<tokio::sync::Notify>,
    /// The taps that refuse a `viewer-open` with a `history`, by terminal: a
    /// running terminal keeps the tap it was launched with. The stamp says
    /// which tap it was, so the mark ends with that tap.
    old_taps: std::sync::Mutex<HashMap<String, stream::TapStamp>>,
    paste_only: Mutex<HashMap<String, bool>>,
    buffer_seqs: Mutex<HashMap<String, u64>>,
    /// The `exec` children alive right now, counted against
    /// [`exec::MAX_CONCURRENT`] for the whole runner.
    pub(crate) exec_slots: exec::ExecSlots,
    /// The last reading of the plans' limits, shared by every asker.
    pub(crate) usage_limits: usage_limits::UsageLimits,
    /// Where the folders of the terminals stand in git.
    pub(crate) places: std::sync::Arc<place::Places>,
    /// The separate copies that are made now, and what became of the last ones.
    pub(crate) own_copies: std::sync::Arc<own_copy::OwnCopies>,
    /// The repositories that are cloned now, and what became of the last ones.
    pub(crate) clones: std::sync::Arc<from_repo::Clones>,
    /// The last reading of who loads the host: the next one makes rates of it.
    pub(crate) load: load::LoadState,
    /// Peer-uid accepted by the runner socket (this process's uid).
    pub server_uid: u32,
    /// Terminals whose pause is under way (BPH-S1). Input and attaches for
    /// these are refused as `pausing` BEFORE they would wait on the per-id
    /// lock the pause holds.
    pausing: std::sync::Mutex<std::collections::HashSet<String>>,
    /// Terminals in which the runner itself types right now ([`way::swap`]): the
    /// keys of everybody else wait for it.
    held: std::sync::Mutex<std::collections::HashSet<String>>,
    /// The shared browsers of the terminals (BROWSER).
    pub browsers: std::sync::Arc<browser::Browsers>,
}

impl Runner<DirectSupervisor> {
    /// Build a direct-mode runner (tests and CI: no `systemd --user`).
    pub fn direct(cfg: RunnerConfig) -> Self {
        let tmux = RealTmux::new(cfg.tmux_bin.clone());
        let supervisor = DirectSupervisor::new(
            cfg.tmux_bin.clone(),
            cfg.conf.clone(),
            cfg.run_dir.clone(),
            cfg.tap_bin.clone(),
        );
        Runner {
            browsers: browser::Browsers::new(&cfg),
            cfg,
            tmux,
            supervisor,
            anchors: std::sync::Arc::new(Mutex::new(HashMap::new())),
            locks: std::sync::Arc::new(std::sync::Mutex::new(HashMap::new())),
            viewers: std::sync::Arc::new(Mutex::new(HashMap::new())),
            stream_slots: StreamSlots::default(),
            slot_released: std::sync::Arc::default(),
            old_taps: std::sync::Mutex::default(),
            paste_only: Mutex::new(HashMap::new()),
            buffer_seqs: Mutex::new(HashMap::new()),
            exec_slots: exec::ExecSlots::default(),
            usage_limits: usage_limits::UsageLimits::default(),
            places: std::sync::Arc::default(),
            own_copies: std::sync::Arc::default(),
            clones: std::sync::Arc::default(),
            load: load::LoadState::default(),
            server_uid: unsafe { libc::getuid() },
            pausing: std::sync::Mutex::new(std::collections::HashSet::new()),
            held: std::sync::Mutex::default(),
        }
    }
}

impl Runner<SystemdSupervisor> {
    /// Build a systemd-mode runner (production on a systemd host).
    pub fn systemd(cfg: RunnerConfig) -> Self {
        let tmux = RealTmux::new(cfg.tmux_bin.clone());
        Runner {
            browsers: browser::Browsers::new(&cfg),
            cfg,
            tmux,
            supervisor: SystemdSupervisor,
            anchors: std::sync::Arc::new(Mutex::new(HashMap::new())),
            locks: std::sync::Arc::new(std::sync::Mutex::new(HashMap::new())),
            viewers: std::sync::Arc::new(Mutex::new(HashMap::new())),
            stream_slots: StreamSlots::default(),
            slot_released: std::sync::Arc::default(),
            old_taps: std::sync::Mutex::default(),
            paste_only: Mutex::new(HashMap::new()),
            buffer_seqs: Mutex::new(HashMap::new()),
            exec_slots: exec::ExecSlots::default(),
            usage_limits: usage_limits::UsageLimits::default(),
            places: std::sync::Arc::default(),
            own_copies: std::sync::Arc::default(),
            clones: std::sync::Arc::default(),
            load: load::LoadState::default(),
            server_uid: unsafe { libc::getuid() },
            pausing: std::sync::Mutex::new(std::collections::HashSet::new()),
            held: std::sync::Mutex::default(),
        }
    }
}

impl<S: Supervisor> Runner<S> {
    /// Build a runner around an arbitrary supervisor (unit tests inject a
    /// recording fake).
    #[cfg(test)]
    pub(crate) fn with_supervisor(cfg: RunnerConfig, supervisor: S) -> Self {
        let tmux = RealTmux::new(cfg.tmux_bin.clone());
        Runner {
            browsers: browser::Browsers::new(&cfg),
            cfg,
            tmux,
            supervisor,
            anchors: std::sync::Arc::new(Mutex::new(HashMap::new())),
            locks: std::sync::Arc::new(std::sync::Mutex::new(HashMap::new())),
            viewers: std::sync::Arc::new(Mutex::new(HashMap::new())),
            stream_slots: StreamSlots::default(),
            slot_released: std::sync::Arc::default(),
            old_taps: std::sync::Mutex::default(),
            paste_only: Mutex::new(HashMap::new()),
            buffer_seqs: Mutex::new(HashMap::new()),
            exec_slots: exec::ExecSlots::default(),
            usage_limits: usage_limits::UsageLimits::default(),
            places: std::sync::Arc::default(),
            own_copies: std::sync::Arc::default(),
            clones: std::sync::Arc::default(),
            load: load::LoadState::default(),
            server_uid: unsafe { libc::getuid() },
            pausing: std::sync::Mutex::new(std::collections::HashSet::new()),
            held: std::sync::Mutex::default(),
        }
    }

    /// Where `/proc` and the cgroup mount are (BPH-S1).
    pub fn roots(&self) -> memory::Roots {
        memory::Roots {
            proc: self.cfg.proc_root.clone(),
            cgroup: self.cfg.cgroup_root.clone(),
            block: self.cfg.block_root.clone(),
        }
    }

    /// Whether a pause of `id` is under way.
    pub fn is_pausing(&self, id: &str) -> bool {
        self.pausing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(id)
    }

    /// Hold the keys of every viewer of `id` until the returned guard drops.
    /// `None` when they are held already.
    pub(crate) fn hold_keys(&self, id: &str) -> Option<HeldKeys<'_, S>> {
        let mut set = self.held.lock().unwrap_or_else(|p| p.into_inner());
        set.insert(id.to_string()).then(|| HeldKeys {
            runner: self,
            id: id.to_string(),
        })
    }

    /// Wait while the keys of `id` are held: they arrive afterwards, in order.
    pub(crate) async fn keys_free(&self, id: &str) -> Result<(), RunnerError> {
        let until = tokio::time::Instant::now() + way::HOLD_MAX;
        while self
            .held
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(id)
        {
            if tokio::time::Instant::now() >= until {
                return Err(RunnerError::Busy(format!("terminal {id} takes no keys")));
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        Ok(())
    }

    /// Mark `id` as being paused; the mark is removed when the returned
    /// guard drops, whatever way the pause ends. `None` when it is already
    /// marked (a second pause of the same terminal).
    pub(crate) fn begin_pausing(&self, id: &str) -> Option<PausingMark<'_, S>> {
        let mut set = self.pausing.lock().unwrap_or_else(|p| p.into_inner());
        set.insert(id.to_string()).then(|| PausingMark {
            runner: self,
            id: id.to_string(),
        })
    }

    /// Refuse with the typed `pausing` error while a pause of `id` runs.
    pub fn refuse_if_pausing(&self, id: &str) -> Result<(), RunnerError> {
        if self.is_pausing(id) {
            Err(RunnerError::Pausing(format!(
                "terminal {id} is being paused to free memory"
            )))
        } else {
            Ok(())
        }
    }

    /// Viewer slots in use for `id` (registered viewers plus reserved
    /// stream slots).
    pub async fn viewer_slots(&self, id: &str) -> usize {
        self.slots_in_use(id, None).await
    }

    /// The `<run-dir>/s` directory that holds per-session sockets and dirs.
    pub fn sessions_dir(&self) -> std::path::PathBuf {
        self.cfg.run_dir.join("s")
    }

    /// The socket of the holder for `id` (the id must already be validated).
    pub fn holder_socket(&self, id: &str) -> std::path::PathBuf {
        self.sessions_dir().join(format!("{id}.sock"))
    }

    /// Acquire the per-id lock serialising launch vs kill for one session.
    /// Holding the returned [`IdLock`] keeps the entry; dropping it
    /// removes the entry, so the map stays bounded by live sessions.
    pub async fn id_lock(&self, id: &str) -> IdLock {
        let mutex = {
            let mut guard = self.locks.lock().unwrap();
            guard
                .entry(id.to_string())
                .and_modify(|(_, count)| *count += 1)
                .or_insert_with(|| (std::sync::Arc::new(Mutex::new(())), 1))
                .0
                .clone()
        };
        IdLock {
            map: self.locks.clone(),
            id: id.to_string(),
            mutex,
        }
    }

    /// The ids an operation works on, asked live (see [`BusyIds`]).
    pub fn busy_ids(&self) -> BusyIds {
        BusyIds(self.locks.clone())
    }

    /// Insert (or replace) the anchor for a session, and arm the
    /// anchor-closed watcher: a background task that polls the anchor
    /// pump's `is_closed()` and, on the transition, closes the session's
    /// viewers promptly (spec 5) without waiting for the next RPC. The
    /// watcher reaps only if the closed pump is still the session's
    /// current anchor, so a replaced anchor (re-adoption) is not reaped
    /// by the stale task.
    pub async fn store_anchor(&self, id: &str, anchor: Anchor) {
        let pump = anchor.pump().clone();
        // Weak, not Arc: the watcher must not keep the maps (and hence the
        // anchor masters, i.e. the SIGHUP path) alive after the runner is
        // dropped. With Arc this was a reference cycle: map holds the
        // anchor -> master open -> pump open -> watcher alive.
        let anchors = std::sync::Arc::downgrade(&self.anchors);
        let viewers = std::sync::Arc::downgrade(&self.viewers);
        let id = id.to_string();
        self.anchors.lock().await.insert(id.clone(), anchor);
        tokio::spawn(async move {
            while !pump.is_closed() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let (Some(anchors), Some(viewers)) = (anchors.upgrade(), viewers.upgrade()) else {
                return;
            };
            let current_is_this = {
                let guard = anchors.lock().await;
                match guard.get(&id) {
                    None => true,
                    Some(current) => current.pump().is_same(&pump),
                }
            };
            if current_is_this {
                let mut viewers = viewers.lock().await;
                viewers.retain(|(sid, _), _| sid != &id);
            }
        });
    }

    /// Take the anchor for a session, closing its master (the anchor client
    /// receives SIGHUP; the session survives).
    pub async fn take_anchor(&self, id: &str) -> Option<Anchor> {
        self.anchors.lock().await.remove(id)
    }

    /// The anchor client's pid.
    pub async fn anchor_pid(&self, id: &str) -> Option<u32> {
        self.anchors.lock().await.get(id).map(Anchor::pid)
    }

    /// The colours a new client of the session answers with: its anchor's,
    /// so no process is needed to learn the look.
    pub async fn client_colours(&self, id: &str) -> crate::responder::ResponderCfg {
        let anchors = self.anchors.lock().await;
        anchors
            .get(id)
            .map_or_else(|| self.cfg.responder_cfg(), |a| a.pump().colours())
    }

    /// Every client of the session answers with `colours` from now on. The
    /// anchor's pump, if there is one, is given back to speak through.
    pub async fn set_client_colours(
        &self,
        id: &str,
        colours: &crate::responder::ResponderCfg,
    ) -> Option<crate::responder::PumpHandle> {
        for ((sid, _), viewer) in self.viewers.lock().await.iter() {
            if sid == id {
                viewer.client.pump().set_colours(colours.clone());
            }
        }
        let anchors = self.anchors.lock().await;
        let pump = anchors.get(id)?.pump();
        pump.set_colours(colours.clone());
        Some(pump.clone())
    }

    /// The anchor's current pty winsize: (cols, rows, pixel_w, pixel_h).
    pub async fn anchor_winsize(
        &self,
        id: &str,
    ) -> Option<Result<(u16, u16, u16, u16), RunnerError>> {
        let anchors = self.anchors.lock().await;
        anchors.get(id).map(Anchor::winsize)
    }

    /// Apply a new winsize to the anchor pty (resize RPC).
    pub async fn anchor_set_winsize(
        &self,
        id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(), RunnerError> {
        let anchors = self.anchors.lock().await;
        if let Some(anchor) = anchors.get(id) {
            anchor.set_winsize(cols, rows)?;
        }
        Ok(())
    }

    /// The viewer's hidden-client pty winsize:
    /// (cols, rows, pixel_w, pixel_h), for tests/diagnostics.
    pub async fn viewer_winsize(
        &self,
        id: &str,
        viewer: &str,
    ) -> Option<Result<(u16, u16, u16, u16), RunnerError>> {
        let viewers = self.viewers.lock().await;
        viewers
            .get(&(id.to_string(), viewer.to_string()))
            .map(|v| v.client.winsize())
    }

    /// Whether the runner owns a live anchor master for `id`.
    pub async fn has_anchor(&self, id: &str) -> bool {
        self.anchors.lock().await.contains_key(id)
    }

    /// Close every anchor master (runner shutdown: holders are left alone).
    pub async fn close_all_anchors(&self) {
        self.anchors.lock().await.clear();
    }

    /// The anchor's pump quiet duration (the Enter quiet clock for `id`).
    pub async fn anchor_quiet_for(&self, id: &str) -> Option<Duration> {
        let anchors = self.anchors.lock().await;
        anchors.get(id).and_then(|anchor| anchor.pump().quiet_for())
    }

    /// Number of viewers registered for `id`.
    pub async fn viewer_count(&self, id: &str) -> usize {
        let viewers = self.viewers.lock().await;
        viewers.keys().filter(|(sid, _)| sid == id).count()
    }

    /// Close the session's viewers when its anchor reports closed (spec
    /// 5: all viewers for a session are closed when the session's anchor
    /// reports closed). The anchor-closed watcher armed by
    /// [`Runner::store_anchor`] fires promptly on the `is_closed()`
    /// transition; this dispatch-time reap is the fallback for any
    /// window before the watcher runs. (The kill path closes viewers
    /// directly.)
    pub async fn reap_anchor_closed_viewers(&self, id: &str) {
        let anchor_closed = {
            let anchors = self.anchors.lock().await;
            anchors
                .get(id)
                .map(|a| a.pump().is_closed())
                .unwrap_or(false)
        };
        if anchor_closed {
            self.close_viewers_for(id).await;
        }
    }

    /// Open (or re-open, idempotently) a hidden client for a CLI or REST
    /// viewer: a registration that is written into the durable
    /// `@kb_viewers` set and re-opened after a runner restart.
    pub async fn viewer_open(
        &self,
        id: &str,
        viewer: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(), RunnerError> {
        self.open_viewer(id, viewer, cols, rows, false).await
    }

    /// Open (or re-open, idempotently) the hidden client of a `stream`
    /// splice's own viewer. Marked as a stream viewer on its record, so it
    /// is never persisted, whatever its id looks like.
    pub async fn stream_viewer_open(
        &self,
        id: &str,
        viewer: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(), RunnerError> {
        self.open_viewer(id, viewer, cols, rows, true).await
    }

    /// The notifier pulsed whenever a stream slot is released (after the slot
    /// is free). Create the `notified()` future BEFORE checking the
    /// condition so a release in between is not missed.
    pub fn slot_released(&self) -> std::sync::Arc<tokio::sync::Notify> {
        self.slot_released.clone()
    }

    /// Whether session `id` is at the per-session viewer cap
    /// (`max_viewers_per_session`, shared by every kind of viewer).
    /// Streams count from their reserved slot, not from their hidden
    /// client (see [`Runner::reserve_stream_slot`]).
    pub async fn viewers_full(&self, id: &str) -> bool {
        self.slots_in_use(id, None).await >= self.cfg.max_viewers_per_session
    }

    /// Viewer slots in use for `id`: registered non-stream viewers plus
    /// reserved stream slots, except `skip` (a stream's own slot).
    async fn slots_in_use(&self, id: &str, skip: Option<&str>) -> usize {
        let registered = {
            let viewers = self.viewers.lock().await;
            viewers
                .iter()
                .filter(|((sid, _), v)| sid == id && !v.stream)
                .count()
        };
        let reserved = lock_slots(&self.stream_slots)
            .iter()
            .filter(|(sid, w)| sid == id && Some(w.as_str()) != skip)
            .count();
        registered + reserved
    }

    /// Reserve a slot for stream viewer `viewer` of session `id`, or
    /// refuse with `too-many-viewers` when the session is full. Serialized
    /// with `open_viewer` by the per-id lock, so two concurrent opens can
    /// never both take the last slot.
    pub async fn reserve_stream_slot(
        &self,
        id: &str,
        viewer: &str,
    ) -> Result<StreamSlot, RunnerError> {
        self.refuse_if_pausing(id)?;
        let _lock = self.id_lock(id).await;
        let _guard = _lock.lock().await;
        if self.slots_in_use(id, None).await >= self.cfg.max_viewers_per_session {
            return Err(RunnerError::TooManyViewers(format!(
                "session {id} already has {} viewers",
                self.cfg.max_viewers_per_session
            )));
        }
        let key = (id.to_string(), viewer.to_string());
        lock_slots(&self.stream_slots).insert(key.clone());
        Ok(StreamSlot {
            slots: self.stream_slots.clone(),
            key,
            released: self.slot_released.clone(),
        })
    }

    /// The std Mutex guard is never held across an `.await`. The per-id
    /// lock (see [`Runner::id_lock`]) serializes cap-check / spawn /
    /// insert per session so two concurrent opens cannot both pass the
    /// cap check and insert 2 (cap 8 -> 9); `spawn_tmux_client` is
    /// synchronous, so no await spans the guard here.
    async fn open_viewer(
        &self,
        id: &str,
        viewer: &str,
        cols: u16,
        rows: u16,
        stream: bool,
    ) -> Result<(), RunnerError> {
        // When the anchor reports closed, its session is gone: the
        // viewers of that session close with it.
        self.refuse_if_pausing(id)?;
        self.reap_anchor_closed_viewers(id).await;
        if !crate::viewer::valid_viewer(viewer) {
            return Err(RunnerError::BadViewer(format!("bad viewer id `{viewer}`")));
        }
        let _lock = self.id_lock(id).await;
        let lock = _lock.lock().await;
        // A pause or a kill may have held the lock and ended the terminal
        // meanwhile. A key that waited for it must not attach a client to a
        // holder that is gone.
        if !self.holder_socket(id).exists() {
            return Err(RunnerError::NoSession(format!("no session {id}")));
        }
        {
            let mut viewers = self.viewers.lock().await;
            let key = (id.to_string(), viewer.to_string());
            if let Some(open) = viewers.get_mut(&key) {
                if !open.client.pump().is_closed() {
                    open.last_input = tokio::time::Instant::now();
                    drop(lock);
                    return Ok(());
                }
                // Its client ended while the terminal lives on, and a closed
                // pty never takes a key again: open a new one in its place.
                viewers.remove(&key);
            }
            drop(viewers);
            // A stream's own hidden client rides the slot it reserved at
            // open (skipped here); everything else counts registered
            // non-stream viewers plus every reserved stream slot.
            if self.slots_in_use(id, stream.then_some(viewer)).await
                >= self.cfg.max_viewers_per_session
            {
                return Err(RunnerError::TooManyViewers(format!(
                    "session {id} already has {} viewers",
                    self.cfg.max_viewers_per_session
                )));
            }
        }
        let (cell_w, cell_h) = self.cfg.cell_px_dims();
        let colours = self.client_colours(id).await;
        // `spawn_tmux_client` is synchronous (no .await inside), so
        // holding the per-id lock across it cannot stall the runtime.
        let client = spawn_tmux_client(
            &self.cfg.tmux_bin,
            &self.holder_socket(id),
            cols,
            rows,
            cell_w,
            cell_h,
            &colours,
            true,
        )?;
        let mut viewers = self.viewers.lock().await;
        // The per-id lock makes a concurrent insert impossible; the
        // entry API still discards a same-key race as defence in depth.
        viewers
            .entry((id.to_string(), viewer.to_string()))
            .or_insert(Viewer {
                client,
                stream,
                last_input: tokio::time::Instant::now(),
            });
        drop(viewers);
        // The durable set never names a stream viewer, so opening one leaves
        // it as it is and the first key saves a tmux process.
        if !stream {
            // The per-id lock is still held here on purpose: the durable
            // write is serialized with other opens/closes for this session.
            self.persist_viewers(id).await;
        }
        drop(lock);
        Ok(())
    }

    /// Snapshot the session's viewer set into the durable `@kb_viewers`
    /// option (best-effort). Callers hold no locks.
    async fn persist_viewers(&self, id: &str) {
        let set: Vec<String> = {
            let viewers = self.viewers.lock().await;
            persistable_viewers(
                viewers
                    .iter()
                    .map(|((sid, w), v)| (sid.as_str(), w.as_str(), v.stream)),
                id,
            )
        };
        if let Err(e) = persist::write_viewers(&self.tmux, &self.holder_socket(id), &set).await {
            tracing::warn!(id, %e, "could not persist viewer set");
        }
    }

    /// Close one viewer's hidden client (SIGHUP + reap, drop the pump).
    /// Deregisters: the durable `@kb_viewers` is rewritten, unless the viewer
    /// was a stream's own and so was never in it.
    pub async fn viewer_close(&self, id: &str, viewer: &str) -> Result<(), RunnerError> {
        let stream = {
            let mut viewers = self.viewers.lock().await;
            match viewers.remove(&(id.to_string(), viewer.to_string())) {
                Some(closed) => closed.stream,
                None => {
                    return Err(RunnerError::NoViewer(format!(
                        "no viewer `{viewer}` for {id}"
                    )));
                }
            }
        };
        if !stream {
            self.persist_viewers(id).await;
        }
        Ok(())
    }

    /// Close every REST and stream hidden client that has had no input for
    /// [`IDLE_CLOSE_AFTER`](crate::viewer::IDLE_CLOSE_AFTER); never a local
    /// attach. A REST viewer is deregistered, which frees its viewer slot. A
    /// stream keeps its slot and its socket. The next key opens either again.
    ///
    /// The candidates are found without the per-id lock and checked again
    /// under it. The last word is the time read under the viewers lock, where
    /// [`Runner::viewer_pump_for_input`] also writes it: a key either comes
    /// first and keeps the client, or finds no client and opens a new one. A
    /// terminal whose lock is taken (launch, kill, pause, an open) waits for
    /// the next pass instead of holding up the others.
    pub async fn close_idle_viewers(&self) {
        let due: std::collections::BTreeSet<String> = {
            let viewers = self.viewers.lock().await;
            viewers
                .iter()
                .filter(|((_, name), v)| v.idle_close_due(name))
                .map(|((sid, _), _)| sid.clone())
                .collect()
        };
        for id in due {
            let lock = self.id_lock(&id).await;
            let Some(_held) = lock.try_lock() else {
                continue;
            };
            let mut deregistered = false;
            {
                let mut viewers = self.viewers.lock().await;
                viewers.retain(|(sid, name), v| {
                    if *sid != id || !v.idle_close_due(name) {
                        return true;
                    }
                    tracing::info!(%id, viewer = %name, "idle hidden client closed");
                    deregistered |= !v.stream;
                    false
                });
            }
            if deregistered {
                self.persist_viewers(&id).await;
            }
        }
    }

    /// Close every viewer of a session (kill; anchor-closed cleanup).
    ///
    /// The durable `@kb_viewers` is left untouched on purpose: the set
    /// is a registration of opened viewers, and anchor-close/shutdown
    /// teardown must not deregister it (the anchor-closed watcher fires
    /// at shutdown, before a restart re-opens the registered set). Only
    /// `viewer_close` and the idle close deregister. A killed session's
    /// holder is destroyed with it, so its option dies too.
    pub async fn close_viewers_for(&self, id: &str) {
        let mut viewers = self.viewers.lock().await;
        viewers.retain(|(sid, _), _| sid != id);
    }

    /// Whether a viewer is registered.
    pub async fn has_viewer(&self, id: &str, viewer: &str) -> bool {
        let viewers = self.viewers.lock().await;
        viewers.contains_key(&(id.to_string(), viewer.to_string()))
    }

    /// The pump handle of a live viewer (keys/Enter writer + stats).
    pub async fn viewer_pump(
        &self,
        id: &str,
        viewer: &str,
    ) -> Option<crate::responder::PumpHandle> {
        let viewers = self.viewers.lock().await;
        viewers
            .get(&(id.to_string(), viewer.to_string()))
            .map(|v| v.client.pump_handle())
    }

    /// [`Runner::viewer_pump`] for a caller that is about to type. It records
    /// the time in the same step, so the idle close cannot take the client
    /// before the bytes are written.
    pub async fn viewer_pump_for_input(
        &self,
        id: &str,
        viewer: &str,
    ) -> Option<crate::responder::PumpHandle> {
        let mut viewers = self.viewers.lock().await;
        viewers
            .get_mut(&(id.to_string(), viewer.to_string()))
            .map(|v| {
                v.last_input = tokio::time::Instant::now();
                v.client.pump_handle()
            })
    }

    /// Pump stats for a viewer: `(bytes_drained, queries_answered)`.
    pub async fn viewer_stats(&self, id: &str, viewer: &str) -> Option<(u64, u64)> {
        self.viewer_pump(id, viewer)
            .await
            .map(|p| (p.bytes_drained(), p.queries_answered()))
    }

    /// Close every viewer of every session (runner shutdown).
    ///
    /// The durable `@kb_viewers` is left intact on purpose: shutdown
    /// must not deregister the set, so a restart re-opens it (the
    /// anchor-closed watcher would otherwise clear it via
    /// `close_viewers_for`).
    pub async fn close_viewers_for_all(&self) {
        let mut viewers = self.viewers.lock().await;
        viewers.clear();
    }

    /// Pump stats for the anchor: `(bytes_drained, queries_answered)`.
    pub async fn anchor_stats(&self, id: &str) -> Option<(u64, u64)> {
        let anchors = self.anchors.lock().await;
        anchors
            .get(id)
            .map(|a| (a.pump().bytes_drained(), a.pump().queries_answered()))
    }

    /// Apply a new winsize to the anchor and every hidden client.
    pub async fn apply_client_winsizes(
        &self,
        id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(), RunnerError> {
        {
            let anchors = self.anchors.lock().await;
            if let Some(anchor) = anchors.get(id) {
                anchor.set_winsize(cols, rows)?;
            }
        }
        {
            let viewers = self.viewers.lock().await;
            for ((sid, _), viewer) in viewers.iter() {
                if sid == id {
                    viewer.client.set_winsize(cols, rows)?;
                }
            }
        }
        Ok(())
    }

    /// The current `paste_only` flag for a session (lazily hydrated
    /// from the durable `@kb_paste_only` option after a restart).
    pub async fn paste_only(&self, id: &str) -> bool {
        let cached = self.paste_only.lock().await.get(id).copied();
        if let Some(value) = cached {
            return value;
        }
        let value = persist::read_paste_only(&self.tmux, &self.holder_socket(id)).await;
        self.paste_only.lock().await.insert(id.to_string(), value);
        value
    }

    /// Why the anchor pump closed, for tests/diagnostics:
    /// `Some((reason_code, errno))` — see `PumpShared` reason codes.
    /// `None` if the anchor is unknown or the pump is still open.
    pub async fn anchor_close_reason(&self, id: &str) -> Option<(u32, i32)> {
        let anchors = self.anchors.lock().await;
        anchors.get(id).and_then(|anchor| {
            let pump = anchor.pump();
            if pump.is_closed() {
                Some((pump.closed_reason(), pump.closed_errno()))
            } else {
                None
            }
        })
    }

    /// Record the `paste_only` flag: memory plus the durable option
    /// (best-effort; a failed write warns but never fails the RPC).
    pub async fn set_paste_only(&self, id: &str, value: bool) {
        self.paste_only.lock().await.insert(id.to_string(), value);
        if let Err(e) = persist::write_paste_only(&self.tmux, &self.holder_socket(id), value).await
        {
            tracing::warn!(id, %e, "could not persist paste_only");
        }
    }

    /// Next paste-buffer sequence number for the session (monotonic).
    pub async fn next_buffer_seq(&self, id: &str) -> u64 {
        let mut seqs = self.buffer_seqs.lock().await;
        let entry = seqs.entry(id.to_string()).or_insert(0);
        *entry += 1;
        *entry
    }

    /// The grid to start a viewer client of session `id` at, or `None` when
    /// `id` names no live holder: one tmux process answers both. A live
    /// holder that reports no size gives the configured default.
    ///
    /// The same answer carries the durable `paste_only` flag. It fills the
    /// in-memory one when that is still unread, so the first keystroke of
    /// the new viewer reads nothing; a value already in memory is newer
    /// and stays.
    pub async fn current_grid(&self, id: &str) -> Option<(u16, u16)> {
        let described = crate::runner::discovery::describe_session(self, id)
            .await
            .filter(|d| !d.entry.stale)?;
        self.paste_only
            .lock()
            .await
            .entry(id.to_string())
            .or_insert(described.paste_only);
        Some(
            described
                .entry
                .cols
                .zip(described.entry.rows)
                .unwrap_or((self.cfg.default_cols, self.cfg.default_rows)),
        )
    }

    /// Whether session `id` names a live (non-stale) holder. Asks that
    /// holder alone: at most one tmux process, none when it has no socket.
    pub async fn session_live(&self, id: &str) -> bool {
        crate::runner::discovery::describe_session(self, id)
            .await
            .is_some_and(|d| !d.entry.stale)
    }
}

/// The viewer ids of session `id` that belong in the durable
/// `@kb_viewers` set: every registered viewer except the transient
/// stream viewers (the third tuple field), whose hidden client dies with
/// its splice. The flag comes from the viewer record, not from its name.
pub(crate) fn persistable_viewers<'a>(
    viewers: impl Iterator<Item = (&'a str, &'a str, bool)>,
    id: &str,
) -> Vec<String> {
    viewers
        .filter(|(sid, _, stream)| *sid == id && !stream)
        .map(|(_, w, _)| w.to_string())
        .collect()
}

/// Ensure `<run-dir>`, `s/` and `runner/` exist with the tmpfiles.d modes
/// in direct mode; in systemd mode fail naming the tmpfiles lines.
pub async fn ensure_layout(cfg: &RunnerConfig) -> Result<(), RunnerError> {
    let need = [
        (cfg.run_dir.join("s"), 0o700),
        (cfg.run_dir.join("runner"), 0o700),
    ];
    if cfg.supervisor == SupervisorKind::Direct {
        for (dir, mode) in &need {
            tokio::fs::create_dir_all(dir)
                .await
                .map_err(|e| RunnerError::Internal(format!("create {}: {e}", dir.display())))?;
            set_mode(dir, *mode)?;
        }
        set_mode(&cfg.run_dir, 0o755)?;
        Ok(())
    } else {
        for (dir, _) in &need {
            if !dir.exists() {
                return Err(RunnerError::Internal(format!(
                    "missing {}: create it with the tmpfiles.d lines \
                     `d /run/kb-term/s 0700 <user> <user> -` and \
                     `d /run/kb-term/runner 0700 <user> <user> -`",
                    dir.display()
                )));
            }
        }
        Ok(())
    }
}

fn set_mode(path: &Path, mode: u32) -> Result<(), RunnerError> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|e| RunnerError::Internal(format!("chmod {}: {e}", path.display())))
}

/// Boot the version check: `<tmux-bin> -V` must print exactly
/// `tmux <expected>` or the runner refuses to start.
pub async fn check_tmux_version<T: tmux::Tmux>(
    tmux: &T,
    expected: &str,
) -> Result<(), RunnerError> {
    let out = tmux.version().await.map_err(RunnerError::TmuxFailed)?;
    if out.trim() == format!("tmux {expected}") {
        Ok(())
    } else {
        Err(RunnerError::TmuxVersion(format!(
            "expected `tmux {expected}`, pinned tmux reports `{}`",
            out.trim()
        )))
    }
}

/// Adopt every live session: an anchor whose pid is dead, or unknown to
/// `list-clients`, is recreated and `@kb_anchor_pid` rewritten. The
/// durable `@kb_viewers` set is then replayed: every recorded viewer is
/// re-opened (best-effort, so a failing spawn warns instead of failing
/// boot), restoring the T9 typing path after a restart. `paste_only`
/// needs no boot work: it hydrates lazily from `@kb_paste_only`.
///
/// One broken session never aborts the boot: its adopt failure is logged
/// and the loop continues with the next session. Boot fails only on the
/// layout and tmux-version checks, which run before this.
pub async fn adopt_anchors<S: Supervisor>(runner: &Runner<S>) -> Result<(), RunnerError> {
    let entries = crate::runner::discovery::list_sessions(runner).await;
    for entry in entries {
        // A pause the previous runner started is finished (or finalised)
        // before anything else, and the terminal is not adopted: it is going
        // away on purpose (BPH-S1).
        if crate::runner::pause::adopt_pausing(runner, &entry).await {
            continue;
        }
        if entry.stale {
            continue;
        }
        let needs_new = match entry.anchor_pid {
            Some(pid) => {
                !pid_alive(pid)
                    || !crate::runner::discovery::client_pids(runner, &entry.id)
                        .await
                        .contains(&pid)
            }
            None => true,
        };
        let cols = entry.cols.unwrap_or(runner.cfg.default_cols);
        let rows = entry.rows.unwrap_or(runner.cfg.default_rows);
        if needs_new {
            if let Err(e) = crate::runner::launch::spawn_anchor_and_wait(
                runner, &entry.id, cols, rows, entry.look,
            )
            .await
            {
                tracing::warn!(
                    error = %e,
                    id = %entry.id,
                    "anchor adopt failed; continuing with the next session"
                );
                continue;
            }
            // The pane keeps its colour report, and that report wins over the
            // new anchor. Say it again: a change that was cut off may have
            // left the pane in the other look.
            if entry.look.is_some() {
                let colours = runner.cfg.responder_for(entry.look);
                look::report_colours(runner, &entry.id, &colours).await;
            }
        }
        for viewer in persist::read_viewers(&runner.tmux, &runner.holder_socket(&entry.id)).await {
            if let Err(e) = runner.viewer_open(&entry.id, &viewer, cols, rows).await {
                tracing::warn!(id = %entry.id, %viewer, %e, "could not re-open viewer on adoption");
            }
        }
    }
    Ok(())
}

/// Is `pid` a live (non-zombie) process? `EPERM` (another user's process
/// or a process we may not signal) still means ALIVE: only `ESRCH`
/// means dead.
pub fn pid_alive(pid: u32) -> bool {
    // A zombie answers kill(pid, 0) but is not alive for our purposes.
    if let Ok(state) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        if state
            .rsplit(')')
            .next()
            .and_then(|s| s.split_whitespace().next())
            == Some("Z")
        {
            return false;
        }
    }
    unsafe {
        if libc::kill(pid as i32, 0) == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
}

/// Signal a whole process group (the pane child is its own session leader).
///
/// Pids 0 and 1 are never valid targets: `kill(0)` would signal the
/// runner's own process group and `kill(-1)` every process this user can
/// signal. A parsed-zero/one pane or server pid therefore means "absent".
pub fn kill_group(pid: u32, sig: i32) {
    if pid <= 1 {
        return;
    }
    unsafe {
        libc::kill(-(pid as i32), sig);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::discovery::fake_host::{FakeHost, IDS};
    use crate::runner::tmux::fake::FakeTmux;

    /// The liveness and grid questions ask the one holder they are about,
    /// once, and a holder that does not answer is not live.
    #[tokio::test]
    async fn liveness_and_grid_ask_one_holder_once() {
        let host = FakeHost::new(&[]);
        assert!(host.runner.session_live(IDS[1]).await);
        assert_eq!(host.runner.current_grid(IDS[1]).await, Some((132, 37)));
        let calls = host.calls();
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(
            calls
                .iter()
                .all(|c| c.contains(&format!("{}.sock", IDS[1]))),
            "{calls:?}"
        );
        host.drop_panes();
        assert_eq!(
            host.runner.current_grid(IDS[1]).await,
            Some((120, 40)),
            "a live holder with no size starts a client at the default"
        );
        host.stop_answering();
        assert!(!host.runner.session_live(IDS[1]).await);
        assert_eq!(host.runner.current_grid(IDS[1]).await, None);
        assert!(!host.runner.session_live("dddd4444").await, "no socket");
        assert_eq!(host.calls().len(), 5, "an absent socket starts nothing");
    }

    /// The grid answer fills an unread `paste_only` flag and never replaces
    /// one already in memory.
    #[tokio::test]
    async fn the_grid_answer_fills_only_an_unread_paste_only_flag() {
        let host = FakeHost::new(&[("@kb_paste_only", "1")]);
        host.runner.current_grid(IDS[0]).await.unwrap();
        assert_eq!(host.calls().len(), 1);
        assert!(host.runner.paste_only(IDS[0]).await);
        assert_eq!(host.calls().len(), 1, "the flag needed no read of its own");
        host.runner.set_paste_only(IDS[0], false).await;
        host.runner.current_grid(IDS[0]).await.unwrap();
        assert!(
            !host.runner.paste_only(IDS[0]).await,
            "the newer value in memory stays"
        );
    }

    /// The idle close takes REST and stream clients and never a local attach,
    /// whose registration stays in the durable set.
    #[tokio::test]
    async fn the_idle_close_never_takes_a_local_attach() {
        let host = FakeHost::new(&[]);
        let runner = &host.runner;
        let id = IDS[0];
        for viewer in ["local:4242", "spa"] {
            runner.viewer_open(id, viewer, 80, 24).await.unwrap();
        }
        runner
            .stream_viewer_open(id, "ws-aaaa1111bb", 80, 24)
            .await
            .unwrap();
        crate::viewer::pass_time(crate::viewer::IDLE_CLOSE_AFTER * 6).await;
        runner.close_idle_viewers().await;
        assert!(runner.has_viewer(id, "local:4242").await);
        assert!(!runner.has_viewer(id, "spa").await);
        assert!(!runner.has_viewer(id, "ws-aaaa1111bb").await);
        let calls = host.calls();
        let durable = calls.iter().rfind(|c| c.contains("@kb_viewers"));
        assert!(
            durable.is_some_and(|c| c.ends_with("@kb_viewers local:4242")),
            "{calls:?}"
        );
    }

    /// A terminal that a launch, a kill or a pause holds is left alone and
    /// does not hold up the pass; the next pass closes its idle client.
    #[tokio::test]
    async fn the_idle_close_skips_a_terminal_whose_lock_is_taken() {
        let host = FakeHost::new(&[]);
        let runner = &host.runner;
        for id in [IDS[0], IDS[1]] {
            runner.viewer_open(id, "spa", 80, 24).await.unwrap();
        }
        crate::viewer::pass_time(crate::viewer::IDLE_CLOSE_AFTER).await;
        let lock = runner.id_lock(IDS[0]).await;
        let held = lock.lock().await;
        runner.close_idle_viewers().await;
        assert!(runner.has_viewer(IDS[0], "spa").await, "left alone");
        assert!(!runner.has_viewer(IDS[1], "spa").await);
        drop(held);
        runner.close_idle_viewers().await;
        assert!(!runner.has_viewer(IDS[0], "spa").await);
    }

    #[tokio::test]
    async fn tmux_version_mismatch_refuses() {
        let fake = FakeTmux {
            version_out: std::sync::Mutex::new("tmux 9.9\n".to_string()),
            ..FakeTmux::default()
        };
        let err = check_tmux_version(&fake, "3.7c").await.unwrap_err();
        assert_eq!(
            err.code(),
            "tmux-version",
            "a non-matching -V must refuse at boot: {err}"
        );
        // The default fake reports the pinned version and passes.
        let matching = FakeTmux::new();
        check_tmux_version(&matching, "3.7c")
            .await
            .expect("tmux 3.7c must satisfy expected 3.7c");
    }

    #[test]
    fn stream_viewers_never_enter_the_durable_viewer_set() {
        let keys = [
            ("abcd1234", "ws-aaaa1111bb", true),
            ("abcd1234", "phone:1", false),
            ("abcd1234", "web", false),
            // A CLI/REST viewer that merely LOOKS like a stream viewer is
            // still a durable registration.
            ("abcd1234", "ws-x", false),
            ("zzzz9999", "other", false),
        ];
        let mut got = persistable_viewers(keys.iter().copied(), "abcd1234");
        got.sort();
        assert_eq!(
            got,
            vec![
                "phone:1".to_string(),
                "web".to_string(),
                "ws-x".to_string()
            ],
            "a stream viewer must not be re-opened after a runner restart, but a REST viewer named ws-x must"
        );
    }

    #[test]
    fn kill_group_ignores_pid_zero_and_one() {
        // Without the guard, kill(0, SIGTERM) would terminate this test
        // process's own group and kill(-1, SIGTERM) would signal every
        // process this user can signal. Survival proves the no-op.
        let me = std::process::id();
        assert!(pid_alive(me));
        kill_group(0, libc::SIGTERM);
        kill_group(1, libc::SIGTERM);
        assert!(pid_alive(me), "kill_group(0/1) must be a no-op");
    }

    /// Dropping the last [`IdLock`] handle removes the id's entry: the
    /// map is bounded by live sessions, not by every id ever seen.
    #[tokio::test]
    async fn id_lock_entries_are_removed_when_handles_drop() {
        let runner = Runner::direct(RunnerConfig::test_config(
            std::path::PathBuf::from("/tmp/kb-term-test"),
            "/bin/true".to_string(),
            std::path::PathBuf::from("/dev/null"),
        ));
        let len = runner.locks.lock().unwrap().len();
        assert_eq!(len, 0, "map starts empty");
        let a = runner.id_lock("abcd1234").await;
        let b = runner.id_lock("abcd1234").await;
        assert_eq!(
            runner.locks.lock().unwrap().len(),
            1,
            "two handles, one entry"
        );
        drop(a);
        assert_eq!(
            runner.locks.lock().unwrap().len(),
            1,
            "still one live handle"
        );
        drop(b);
        assert_eq!(
            runner.locks.lock().unwrap().len(),
            0,
            "last handle removes the entry"
        );
    }

    /// One broken session does not abort the boot: its anchor-adopt
    /// failure is logged and the next session is still adopted.
    #[tokio::test]
    async fn adopt_continues_past_a_broken_session() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake_tmux.sh");
        crate::write_script::write_script(
            &script,
            "#!/bin/sh\n\
             sock=\"\"\n\
             prev=\"\"\n\
             for a in \"$@\"; do\n\
             if [ \"$prev\" = \"-S\" ]; then sock=\"$a\"; fi\n\
             prev=\"$a\"\n\
             done\n\
             case \"$*\" in\n\
             *attach-session*) echo $$ > \"$(dirname \"$0\")/anchor_pid\"; exit 0 ;;\n\
             esac\n\
             case \"$sock\" in\n\
             *broken*)\n\
             case \"$*\" in *list-clients*) exit 1 ;; esac\n\
             ;;\n\
             esac\n\
             case \"$*\" in\n\
             *list-clients*) printf '%s %s\\n' \"$(cat \"$(dirname \"$0\")/anchor_pid\")\" \"kb-term/1\" ;;\n\
             *set-option*) echo \"$*\" >> \"$(dirname \"$0\")/set_options\" ;;\n\
             *show-options*) case \"$*\" in *@kb_anchor_pid*) echo 3 ;; esac ;;\n\
             esac\n\
             exit 0\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let run_dir = dir.path().join("run");
        std::fs::create_dir_all(run_dir.join("s")).unwrap();
        std::fs::create_dir_all(run_dir.join("runner")).unwrap();
        // Two holder sockets: `broken123` (adopt will fail: list-clients
        // exits 1, so its anchor never appears) and `good12345` (adopt
        // succeeds). Entries are processed in sorted order.
        std::fs::write(run_dir.join("s").join("broken123.sock"), b"").unwrap();
        std::fs::write(run_dir.join("s").join("good12345.sock"), b"").unwrap();
        let cfg = RunnerConfig::test_config(
            run_dir,
            script.to_string_lossy().into_owned(),
            std::path::PathBuf::from("/dev/null"),
        );
        let runner = Runner::direct(cfg);
        adopt_anchors(&runner)
            .await
            .expect("a broken session must not abort the boot");
        let recorded = std::fs::read_to_string(dir.path().join("set_options")).unwrap_or_default();
        assert!(
            recorded.contains("@kb_anchor_pid"),
            "the healthy session must still be adopted: {recorded}"
        );
    }

    /// FXMINTERM: a reserved-slot set whose lock was poisoned by a panic
    /// must still COUNT its slots (the cap must not read 0 and fail open)
    /// and must still release a slot on drop (no leaked key).
    #[tokio::test]
    async fn a_poisoned_slot_lock_neither_fails_open_nor_leaks_the_key() {
        let (mut runner, _dir) = {
            let dir = tempfile::tempdir().unwrap();
            let cfg = RunnerConfig::test_config(
                dir.path().join("run"),
                "/bin/true".to_string(),
                std::path::PathBuf::from("/dev/null"),
            );
            (Runner::direct(cfg), dir)
        };
        runner.cfg.max_viewers_per_session = 1;
        let id = "abcd1234";
        let slot = runner
            .reserve_stream_slot(id, "ws-aaaa1111bb")
            .await
            .expect("an empty session has a free slot");
        // Poison the lock: a thread panics while holding the guard.
        let slots = runner.stream_slots.clone();
        let poisoner = std::thread::spawn(move || {
            let _guard = slots.lock().unwrap();
            panic!("poison the slot lock");
        });
        assert!(poisoner.join().is_err());
        assert!(runner.stream_slots.is_poisoned(), "precondition: poisoned");
        assert!(
            runner.viewers_full(id).await,
            "a poisoned lock still counts the reserved slot (cap 1)"
        );
        let err = runner
            .reserve_stream_slot(id, "ws-bbbb2222cc")
            .await
            .expect_err("the full session must refuse while poisoned");
        assert_eq!(err.code(), "too-many-viewers", "{err}");
        drop(slot);
        assert!(
            !runner.viewers_full(id).await,
            "dropping the slot removes its key even through a poisoned lock"
        );
        runner
            .reserve_stream_slot(id, "ws-cccc3333dd")
            .await
            .expect("the released slot is reusable");
    }
}
