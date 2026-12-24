//! The guest tier's runtime (GCONF): everything a `/g/v1` surface needs at
//! request time, built once per boot by
//! [`KbHandles::with_config`](crate::state::KbHandles::with_config), plus the
//! ONE answer the guest Host gives until a surface unit replaces it
//! ([`not_found`]).
//!
//! `[guest]` is a THIRD trust boundary beside the operator tier and
//! `[reader]` (invariant #4). This module owns no route: the guest Host is
//! diverted before routing by `middleware::guest_boundary`, and the surface
//! unit swaps that layer's [`not_found`] for its handler. The runtime holds
//! every handle those units will need, so they add no field to `KbHandles`.
//!
//! No background task lives here (the token-store ticker and the access-log
//! sync timer belong to the surface unit).
//!
//! The module is `allow(dead_code)`: its consumers are the later surface and
//! API units, and the fields they read are `pub(crate)`.
#![allow(dead_code)]

use crate::middleware::normalize_host_label;
use crate::routes::boundary::KeyedLimiter;
use axum::body::Body;
use axum::http::{header, HeaderValue, Response, StatusCode};
use kb_core::config::{GuestSection, KbConfig};
use kb_core::guest::access::{AccessLog, Aggregates, WINDOW_SECS};
use kb_core::guest::acts::{
    drop_states, is_paused, pause_state, Act, ActsLedger, Conflict, DropStatus, NewAct, PauseView,
};
use kb_core::guest::drops::{id_ok, DropCaps, DropMeta, DropStore};
use kb_core::guest::render::Code;
use kb_core::paths::KbPaths;
use kb_core::reader_tokens::{self, TokenRecord, TokenStore};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

/// The access log rotates at this size...
pub const ACCESS_ROTATE_BYTES: u64 = 8 * 1024 * 1024;
/// ...and keeps at least this many generations (an older one is deleted only
/// once it is also past the 24 h window: retention is by age AND count).
pub const ACCESS_KEEP: usize = 16;
/// Last-use is flushed to disk at most this often.
const LAST_USED_FLUSH: Duration = Duration::from_secs(60);

/// The text cache's key, shaped like the reader's render memo:
/// `(kb, doc id, index generation, source mtime, source len, "")`.
pub type TextKey = (String, String, u64, i64, u64, String);

/// A converted document and the revision of its final text. Windows, the
/// outline and `rev` are all cut from this one value, so they always agree.
pub struct CachedText {
    pub text: kb_core::guest::text::GuestText,
    pub rev: String,
}

impl CachedText {
    /// What this entry costs the cache: the text, the outline and a flat
    /// allowance for the key and the structs around them.
    fn cost(&self) -> usize {
        self.text.text().len()
            + self
                .text
                .headings
                .iter()
                .map(|h| h.id.len() + h.text.len() + 48)
                .sum::<usize>()
            + self.rev.len()
            + 256
    }
}

/// A conversion's outcome, success or the refusal it ends in. A FAILED
/// conversion is cached too: a hostile document (too big once converted, or
/// one that does not render) would otherwise repeat its parses on every
/// request.
#[derive(Clone)]
pub enum TextEntry {
    Ok(Arc<CachedText>),
    Failed(Code),
}

impl TextEntry {
    fn cost(&self) -> usize {
        match self {
            Self::Ok(c) => c.cost(),
            Self::Failed(_) => 256,
        }
    }
}

/// Entries kept before the cache is dropped wholesale.
pub const TEXT_CACHE_MAX_ENTRIES: usize = 32;
/// Bytes kept before the cache is dropped wholesale. Entries alone are no
/// bound: 32 documents of up to `max_doc_bytes` converted at 4x is hundreds of
/// megabytes at the ceiling of that key.
pub const TEXT_CACHE_MAX_BYTES: usize = 32 * 1024 * 1024;

/// The converted-text cache: bounded by entries AND bytes. Crossing either
/// bound evicts everything (simple, and a cold cache only costs a reparse).
#[derive(Default)]
pub struct TextCache {
    map: HashMap<TextKey, TextEntry>,
    bytes: usize,
}

impl TextCache {
    pub fn get(&self, key: &TextKey) -> Option<TextEntry> {
        self.map.get(key).cloned()
    }

    /// Store `entry`. An entry that alone exceeds the byte bound is not kept
    /// (the call that built it still serves it).
    pub fn insert(&mut self, key: TextKey, entry: TextEntry) {
        let cost = entry.cost();
        if cost > TEXT_CACHE_MAX_BYTES {
            return;
        }
        if let Some(old) = self.map.remove(&key) {
            self.bytes = self.bytes.saturating_sub(old.cost());
        } else if self.map.len() >= TEXT_CACHE_MAX_ENTRIES {
            self.map.clear();
            self.bytes = 0;
        }
        if self.bytes + cost > TEXT_CACHE_MAX_BYTES {
            self.map.clear();
            self.bytes = 0;
        }
        self.bytes += cost;
        self.map.insert(key, entry);
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

/// At most one log line per key per interval: refused traffic must not be
/// able to fill the daemon log. The rest go to debug at the call site.
#[derive(Default)]
pub struct LogGate {
    last: Mutex<HashMap<String, Instant>>,
}

impl LogGate {
    const INTERVAL: Duration = Duration::from_secs(60);
    const KEYS_MAX: usize = 1024;

    /// May a line for `key` be written at the INFO level now?
    pub fn allow(&self, key: &str) -> bool {
        self.allow_at(key, Instant::now())
    }

    pub fn allow_at(&self, key: &str, now: Instant) -> bool {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if last.len() >= Self::KEYS_MAX {
            last.retain(|_, t| now.saturating_duration_since(*t) < Self::INTERVAL);
            if last.len() >= Self::KEYS_MAX {
                // Every key is recent: a flood of distinct keys. Say nothing.
                return false;
            }
        }
        match last.get(key) {
            Some(t) if now.saturating_duration_since(*t) < Self::INTERVAL => false,
            _ => {
                last.insert(key.to_string(), now);
                true
            }
        }
    }
}

/// THE guest Host answer: status 404, empty body, `Cache-Control: no-store`,
/// no `Content-Type`, nothing else. Every request addressed to the guest Host
/// is answered with exactly this until a surface unit mounts its handler;
/// byte-identical by construction (one function, no input).
pub fn not_found() -> Response<Body> {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::NOT_FOUND;
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

/// How long a call waits for its grant's lock before it answers
/// `unavailable` (milliseconds). A body a guest never finishes holds the lock
/// for up to the body timeout; sixty such submits a minute must not build an
/// endless queue in front of the grant's own reads.
pub const GRANT_LOCK_WAIT_MS: u64 = 30_000;
/// The whole drop body must arrive within this long (milliseconds).
pub const DROP_BODY_TIMEOUT_MS: u64 = 20_000;

/// What a drop call needs to know about one filed drop without touching the
/// disk: who filed it, when, and its body's hash and size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedDrop {
    pub grant: String,
    pub created: i64,
    pub sha256: String,
    pub bytes: u64,
}

/// An in-memory index of every drop record in the store, built once at boot
/// and updated where a drop is created or discarded (always under
/// `drops_lock`). A submit's dedupe and quotas, identity and the list read this
/// instead of listing and parsing every meta file of every grant, so one
/// grant's drops never make another grant's calls slower, and one unreadable
/// meta file does not take the others down. It says nothing about STATE: that
/// comes from the acts ledger, and an entry with no `drop-submitted` act there
/// is ignored by every counter.
#[derive(Debug, Default)]
pub struct DropIndex {
    map: BTreeMap<String, IndexedDrop>,
    /// The ids of each grant, so a grant's calls never scan other grants' drops.
    by_grant: BTreeMap<String, BTreeSet<String>>,
}

impl DropIndex {
    /// Walk `dir` and index every readable `kb-guest-drop/1` record. A record
    /// that cannot be read is skipped with one WARN (the drop id and the I/O
    /// error only; the retention ticker looks again and heals the index); a
    /// directory that cannot be listed gives an empty index.
    pub fn build(store: &DropStore, dir: &Path) -> Self {
        let mut idx = Self::default();
        let rd = match std::fs::read_dir(dir) {
            Ok(rd) => rd,
            Err(e) => {
                tracing::warn!(target: "kb_server::guest", error = %e, "could not list the drop store to index it");
                return idx;
            }
        };
        for ent in rd.flatten() {
            let name = ent.file_name();
            let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".json")) else {
                continue;
            };
            if !id_ok(id) {
                continue;
            }
            match store.meta(id) {
                Ok(Some(m)) => idx.insert(&m),
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!(target: "kb_server::guest", drop_id = %id, error = %e, "a drop record could not be read and is not indexed");
                }
            }
        }
        idx
    }

    pub fn insert(&mut self, m: &DropMeta) {
        // An id re-inserted under another grant leaves its old grant's set.
        self.remove(&m.id);
        self.map.insert(
            m.id.clone(),
            IndexedDrop {
                grant: m.grant.clone(),
                created: m.created,
                sha256: m.sha256.clone(),
                bytes: m.bytes,
            },
        );
        self.by_grant
            .entry(m.grant.clone())
            .or_default()
            .insert(m.id.clone());
    }

    pub fn remove(&mut self, id: &str) {
        if let Some(old) = self.map.remove(id) {
            if let Some(set) = self.by_grant.get_mut(&old.grant) {
                set.remove(id);
                if set.is_empty() {
                    self.by_grant.remove(&old.grant);
                }
            }
        }
    }

    pub fn get(&self, id: &str) -> Option<IndexedDrop> {
        self.map.get(id).cloned()
    }

    pub fn contains(&self, id: &str) -> bool {
        self.map.contains_key(id)
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Every drop `grant` filed, as `(id, entry)`.
    pub fn of_grant(&self, grant: &str) -> Vec<(String, IndexedDrop)> {
        self.by_grant
            .get(grant)
            .into_iter()
            .flatten()
            .filter_map(|id| self.map.get(id).map(|d| (id.clone(), d.clone())))
            .collect()
    }

    // --- GAPI2: what the operator's drop list adds ---

    /// Every indexed drop as `(id, entry)`, in id order (a copy: the caller
    /// sorts and pages it without holding the index's mutex).
    pub fn all(&self) -> Vec<(String, IndexedDrop)> {
        self.map
            .iter()
            .map(|(id, d)| (id.clone(), d.clone()))
            .collect()
    }
}

/// What `[guest]` resolved to at boot.
pub enum GuestMount {
    /// `[guest]` absent or `enabled = false`: NOTHING is created on disk.
    Off,
    /// Enabled, but a hard `[guest]` problem (the same filter as
    /// `ReaderRuntime::from_config`) leaves it unmounted. The reasons are
    /// kept so the operator board can say why.
    Unmounted { problems: Vec<String> },
    /// Mounted.
    Mounted(Arc<GuestRuntime>),
}

impl GuestMount {
    /// The runtime, when mounted.
    pub fn runtime(&self) -> Option<&Arc<GuestRuntime>> {
        match self {
            Self::Mounted(rt) => Some(rt),
            _ => None,
        }
    }

    /// `true` for [`GuestMount::Off`].
    pub fn is_off(&self) -> bool {
        matches!(self, Self::Off)
    }
}

/// Pause and drop state derived from the acts ledger. Never stored: rebuilt
/// from `read_snapshot` at boot and after every append this process makes.
#[derive(Debug, Clone, Default)]
pub struct Derived {
    pub pause: PauseView,
    pub drops: BTreeMap<String, DropStatus>,
    /// Head seq of the ledger snapshot this was derived from.
    pub head: u64,
    /// `Some(reason)` when the ledger could not be read: EVERYTHING is
    /// paused (fail closed), whatever `pause` says.
    pub everything_paused: Option<String>,
}

impl Derived {
    fn paused_because(reason: String) -> Self {
        Self {
            everything_paused: Some(reason),
            ..Self::default()
        }
    }

    /// Is `grant` paused: by an unreadable ledger, the global mark, or its
    /// own mark.
    pub fn is_paused(&self, grant: &str) -> bool {
        self.everything_paused.is_some() || is_paused(&self.pause, grant)
    }
}

/// The cached derived view, with the highest head a SUCCESSFUL read has
/// reached. Two refreshes can finish out of order (the operator's append
/// lands between one thread's snapshot and its store), so a view derived at
/// an older head must never replace a newer one.
struct Cached {
    view: Derived,
    /// Head of the newest successful read stored so far.
    good_head: u64,
}

impl Cached {
    fn new(view: Derived) -> Self {
        let good_head = if view.everything_paused.is_some() {
            0
        } else {
            view.head
        };
        Self { view, good_head }
    }
}

/// Last-use bookkeeping: the in-memory map, and when it was last flushed.
struct LastUsed {
    map: BTreeMap<String, i64>,
    flushed_at: Option<Instant>,
}

/// Everything the guest surface needs at request time.
pub struct GuestRuntime {
    pub cfg: GuestSection,
    /// `[guest] corpora` minus every `KbConfig::guest_refusal`: the CEILING a
    /// token's own list is intersected with.
    pub allowed: BTreeSet<String>,
    /// `(kb, why)` for each corpus the ceiling lost to the exposure rule.
    pub blocked: Vec<(String, String)>,
    /// Non-fatal problems (an unreadable ledger, an access log that would not
    /// open), shown on the board.
    pub problems: Vec<String>,
    /// The GUEST token store over `tokens_dir`.
    pub store: Arc<TokenStore>,
    /// The acts ledger, or why it could not be opened. `Err` = everything
    /// paused.
    pub acts: Result<Arc<ActsLedger>, String>,
    derived: RwLock<Cached>,
    /// The access log, or why it could not be opened. `Err` = every call
    /// answers `unavailable` (nothing is served unlogged).
    pub access: Result<Arc<AccessLog>, String>,
    /// The 24 h rollup, rebuilt from the log at boot.
    pub aggregates: Mutex<Aggregates>,
    /// The drop store, or why it could not be opened.
    pub drops: Result<DropStore, String>,
    pub drop_caps: DropCaps,
    /// Serialises drop creation, withdrawal and promotion.
    pub drops_lock: tokio::sync::Mutex<()>,
    pub(crate) token_limiter: KeyedLimiter,
    pub(crate) fail_limiter: KeyedLimiter,
    state_dir: PathBuf,
    last_used: Mutex<LastUsed>,
    /// Pre-auth counters, "since restart".
    pub failures: AtomicU64,
    pub throttled: AtomicU64,
    pub dead_presentations: AtomicU64,
    /// Unix seconds these counters started at.
    pub since: i64,
    /// An operator token was presented on the guest Host: evidence of a
    /// bearer-injecting edge.
    pub edge_warning: AtomicBool,
    /// The token-store snapshot the ticker last saw, to diff against.
    pub last_snapshot: Mutex<Option<Arc<Vec<TokenRecord>>>>,
    /// Converted-text cache, shaped like the reader's render memo and bounded
    /// in entries and bytes.
    pub text_cache: Mutex<TextCache>,
    // --- GHOST1 region: what the read surface adds ---
    /// What budget ENFORCEMENT counts: like `aggregates`, but rebuilt without
    /// a grant's rows older than its last human resume, so a resume grants one
    /// fresh budget. `aggregates` (the board's numbers) is never reset.
    pub budget: Mutex<Aggregates>,
    /// Calls refused `rate-limited` per grant since restart (no access row is
    /// written for them, so the log cannot hold the count).
    pub grant_throttled: Mutex<BTreeMap<String, u64>>,
    /// The token store was unreadable at the ticker's last look.
    pub store_denied: AtomicBool,
    /// One async lock per grant: its calls are SERIALISED from the pause
    /// check to the stored access row (see `routes::guest` for the lock
    /// order). A grant id exists here only after its token validated.
    grant_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// `budget` has been built from the log and the ledger at least once.
    /// Until then enforcement has nothing to count, so calls that would be
    /// served answer `unavailable`.
    pub budget_built: AtomicBool,
    /// When each grant last made the daemon rebuild `budget` to confirm a
    /// trip (a rebuild scans the log: at most one per grant per interval),
    /// and whether that rebuild SUCCEEDED: inside the interval after a failed
    /// one the answer is `unavailable`, never an unconfirmed `paused`.
    pub(crate) budget_rebuilt_at: Mutex<HashMap<String, (Instant, bool)>>,
    /// How many times the budget rebuild began its scan of the access log
    /// (a counter for the tests and the board: the scan is the costly step).
    pub(crate) budget_scans: std::sync::atomic::AtomicU64,
    /// INFO-line limiters for refused traffic.
    pub(crate) dead_log: LogGate,
    pub(crate) throttle_log: LogGate,
    // --- GHOST2R region: what the review round adds ---
    /// The drop store's directory (the sweep and `discard_drop` name files in
    /// it; the store itself keeps its path private).
    pub(crate) drops_dir: PathBuf,
    /// What the drop calls read instead of the disk. A LEAF std mutex, taken
    /// under `drops_lock` (writes) or alone (reads), never across an `.await`.
    pub(crate) drop_index: Mutex<DropIndex>,
    /// The bound on waiting for a grant's lock (milliseconds); a field so a
    /// test can shorten it. Defaults to [`GRANT_LOCK_WAIT_MS`].
    pub(crate) grant_lock_wait_ms: AtomicU64,
    /// The bound on reading a whole drop body (milliseconds); a field so a
    /// test can shorten it. Defaults to [`DROP_BODY_TIMEOUT_MS`].
    pub(crate) drop_body_timeout_ms: AtomicU64,
    /// Limiter for the drop store's WARN lines (a full disk must not make a
    /// guest write sixty lines a minute). Keyed by message and grant or drop id.
    pub(crate) drop_log: LogGate,
    // --- GAPI1 region: what the operator API adds ---
    /// ONE permit: at most one overview / log disk read runs at a time (each
    /// is a scan of up to a whole log), and a request that waits for it has
    /// started nothing.
    pub(crate) operator_reads: Arc<tokio::sync::Semaphore>,
}

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

/// `[reader] tokens_dir` as the reader runtime resolves it.
pub fn reader_tokens_dir(cfg: &KbConfig, state_dir: &Path) -> PathBuf {
    if cfg.reader.tokens_dir.trim().is_empty() {
        state_dir.join("reader-tokens")
    } else {
        PathBuf::from(cfg.reader.tokens_dir.trim())
    }
}

/// The same directory by canonical path, falling back to the lexical path
/// (with a trailing `/` dropped) for one that does not exist yet.
pub fn same_dir(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.components().collect());
    canon(a) == canon(b)
}

/// The `[guest]` problems that leave the surface unmounted, as the daemon
/// words them: every hard validation issue under `/guest` except a single
/// refused corpus (`/guest/corpora/N`, which is just dropped from the
/// ceiling). The CLI calls this too, so the two never disagree.
pub fn hard_guest_problems(cfg: &KbConfig) -> Vec<String> {
    cfg.validate()
        .into_iter()
        .filter(|i| i.is_hard())
        .filter(|i| i.pointer.starts_with("/guest") && !i.pointer.starts_with("/guest/corpora/"))
        .map(|i| format!("{}: {}", i.pointer, i.message))
        .collect()
}

/// `[guest] tokens_dir` as the daemon resolves it: the configured path,
/// else `<state>/guest-tokens`.
pub fn guest_tokens_dir(cfg: &KbConfig, paths: &KbPaths) -> PathBuf {
    if cfg.guest.tokens_dir.trim().is_empty() {
        paths.guest_tokens_dir()
    } else {
        PathBuf::from(cfg.guest.tokens_dir.trim())
    }
}

impl GuestMount {
    /// Resolve `[guest]`. Never creates anything when off or unmounted.
    pub fn from_config(cfg: &KbConfig, paths: &KbPaths) -> Self {
        let g = &cfg.guest;
        if !g.enabled {
            return Self::Off;
        }
        // Config validation is advisory on a first boot (only a reload gates
        // on it), so the daemon re-checks here: ANY hard `[guest]` problem
        // other than a single refused corpus (which is just dropped from the
        // ceiling below) leaves the surface unmounted.
        let mut problems = hard_guest_problems(cfg);
        let hostname = normalize_host_label(&g.hostname);
        if hostname.is_none() {
            problems.push("/guest/hostname: `hostname` is unusable".to_string());
        }
        let tokens_dir = guest_tokens_dir(cfg, paths);
        // The guest store must never read the reader's directory: validation
        // compares the two configured strings, this compares the resolved
        // directories (an empty `[reader] tokens_dir` is `<state>/reader-tokens`).
        if same_dir(&tokens_dir, &reader_tokens_dir(cfg, &paths.state)) {
            problems.push(
                "/guest/tokens_dir: resolves to the reader's token directory; a guest token \
                 store never shares a directory with reader links"
                    .to_string(),
            );
        }
        if hostname.is_none() || !problems.is_empty() {
            if problems.iter().any(|p| p.starts_with("/guest/hostname")) {
                // The Host is not recorded (see `OriginConfig::with_guest_config`):
                // the name keeps answering as it did before `[guest]`.
                tracing::warn!(problems = ?problems, "[guest] is enabled but its hostname is unusable or already owned: the guest surface is NOT mounted and no Host is diverted");
            } else {
                tracing::warn!(host = %g.hostname.trim(), problems = ?problems, "[guest] is enabled but its configuration is invalid: the guest surface is NOT mounted and the Host {} answers 404 on every path until the listed problems are fixed", g.hostname.trim());
            }
            return Self::Unmounted { problems };
        }

        let mut allowed = BTreeSet::new();
        let mut blocked = Vec::new();
        for name in &g.corpora {
            match cfg.guest_refusal(name) {
                None => {
                    allowed.insert(name.clone());
                }
                Some(why) => {
                    tracing::warn!(kb = %name, "[guest] corpus is NOT exposed: {why}");
                    blocked.push((name.clone(), why));
                }
            }
        }

        let mut soft: Vec<String> = Vec::new();
        let acts = ActsLedger::shared(&paths.guest_acts_dir()).map_err(|e| e.to_string());
        let derived = match &acts {
            Ok(l) => derive(l),
            Err(why) => {
                soft.push(format!("acts ledger: {why}"));
                Derived::paused_because(why.clone())
            }
        };
        if let Some(why) = &derived.everything_paused {
            if acts.is_ok() {
                soft.push(format!("acts ledger: {why}"));
            }
        }

        let now = now_secs();
        let mut aggregates = Aggregates::default();
        let access = AccessLog::shared(&paths.guest_access_dir(), ACCESS_ROTATE_BYTES, ACCESS_KEEP)
            .map_err(|e| e.to_string())
            .and_then(|log| {
                let rows = log
                    .scan_since(now - WINDOW_SECS)
                    .map_err(|e| e.to_string())?;
                aggregates = Aggregates::rebuild(&rows, now);
                Ok(log)
            });
        if let Err(why) = &access {
            soft.push(format!("access log: {why}"));
        }
        let drops_dir = paths.guest_drops_dir();
        let drops = DropStore::open(&drops_dir).map_err(|e| e.to_string());
        if let Err(why) = &drops {
            soft.push(format!("drop store: {why}"));
        }
        let drop_index = match &drops {
            Ok(store) => DropIndex::build(store, &drops_dir),
            Err(_) => DropIndex::default(),
        };
        for p in &soft {
            tracing::warn!("[guest] {p}");
        }

        Self::Mounted(Arc::new(GuestRuntime {
            cfg: g.clone(),
            allowed,
            blocked,
            problems: soft,
            store: Arc::new(TokenStore::new(&reader_tokens::GUEST, tokens_dir)),
            acts,
            derived: RwLock::new(Cached::new(derived)),
            access,
            aggregates: Mutex::new(aggregates),
            drops,
            drop_caps: DropCaps {
                max_bytes: usize::try_from(g.max_drop_bytes).unwrap_or(usize::MAX),
            },
            drops_lock: tokio::sync::Mutex::new(()),
            token_limiter: KeyedLimiter::new(g.rate_per_minute, Duration::from_secs(60)),
            fail_limiter: KeyedLimiter::new(g.fail_per_minute, Duration::from_secs(60)),
            state_dir: paths.state.clone(),
            last_used: Mutex::new(LastUsed {
                map: reader_tokens::read_last_used(&reader_tokens::GUEST, &paths.state),
                flushed_at: None,
            }),
            failures: AtomicU64::new(0),
            throttled: AtomicU64::new(0),
            dead_presentations: AtomicU64::new(0),
            since: now,
            edge_warning: AtomicBool::new(false),
            last_snapshot: Mutex::new(None),
            text_cache: Mutex::new(TextCache::default()),
            budget: Mutex::new(Aggregates::default()),
            grant_throttled: Mutex::new(BTreeMap::new()),
            store_denied: AtomicBool::new(false),
            grant_locks: Mutex::new(HashMap::new()),
            budget_built: AtomicBool::new(false),
            budget_rebuilt_at: Mutex::new(HashMap::new()),
            budget_scans: std::sync::atomic::AtomicU64::new(0),
            dead_log: LogGate::default(),
            throttle_log: LogGate::default(),
            drops_dir,
            drop_index: Mutex::new(drop_index),
            grant_lock_wait_ms: AtomicU64::new(GRANT_LOCK_WAIT_MS),
            drop_body_timeout_ms: AtomicU64::new(DROP_BODY_TIMEOUT_MS),
            drop_log: LogGate::default(),
            operator_reads: Arc::new(tokio::sync::Semaphore::new(1)),
        }))
    }
}

/// Fold the ledger into pause and drop state. An unreadable ledger is
/// "everything paused", never an empty (all clear) view.
fn derive(ledger: &ActsLedger) -> Derived {
    match ledger.read_snapshot() {
        Ok((rows, head)) => Derived {
            pause: pause_state(&rows),
            drops: drop_states(&rows),
            head,
            everything_paused: None,
        },
        Err(e) => Derived::paused_because(e.to_string()),
    }
}

impl GuestRuntime {
    /// The derived pause and drop state as of the last refresh.
    pub fn derived(&self) -> Derived {
        self.derived
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .view
            .clone()
    }

    /// Is `grant` paused right now (own mark, the global mark, or an
    /// unreadable ledger)?
    pub fn is_paused(&self, grant: &str) -> bool {
        self.derived
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .view
            .is_paused(grant)
    }

    /// Re-derive from the ledger and store the result. BLOCKING (the ledger
    /// holds its mutex across file reads): call from `spawn_blocking`.
    pub fn refresh_derived(&self) {
        let next = match &self.acts {
            Ok(l) => derive(l),
            Err(why) => Derived::paused_because(why.clone()),
        };
        self.store_derived(next);
    }

    /// The ONE place a derived view is stored. A view read at a head older
    /// than the stored one is dropped (a slow refresh finishing after a
    /// newer append must not roll the cache back: a pause would read as
    /// lifted). A failed read always stores "everything paused" (fail
    /// closed), and only a successful read at a head at or past the last
    /// good one replaces that state.
    pub(crate) fn store_derived(&self, next: Derived) {
        let mut cur = self.derived.write().unwrap_or_else(|e| e.into_inner());
        if next.everything_paused.is_some() {
            cur.view = next;
            return;
        }
        let floor = if cur.view.everything_paused.is_some() {
            cur.good_head
        } else {
            cur.view.head
        };
        if next.head >= floor {
            cur.good_head = next.head;
            cur.view = next;
        }
    }

    /// Append an act, then refresh the derived cache whether or not the
    /// append succeeded (a failed append may still have changed the file).
    /// BLOCKING. `Err` when the ledger is not open or the append failed.
    pub fn append_act(&self, new: NewAct) -> Result<Act, String> {
        let ledger = self.acts.as_ref().map_err(|e| e.clone())?;
        let res = ledger.append(new).map_err(|e| e.to_string());
        self.refresh_derived();
        res
    }

    /// [`append_act`](Self::append_act) guarded by the head the caller read
    /// the state at (`ActsLedger::append_if`): a row that landed since is a
    /// `Conflict::HeadMoved`. The cache is refreshed either way. BLOCKING.
    pub fn append_act_if(&self, expected_head: u64, new: NewAct) -> Result<Act, Conflict> {
        let ledger = self
            .acts
            .as_ref()
            .map_err(|e| Conflict::Failed(kb_core::error::Error::Storage(e.clone())))?;
        let res = ledger.append_if(expected_head, new);
        self.refresh_derived();
        res
    }

    /// Note that token `id` was used `now`, and persist the map at most once
    /// per flush interval. Returns the map to write when a flush is due.
    pub fn touch(&self, id: &str, now: i64) -> Option<BTreeMap<String, i64>> {
        let mut lu = self.last_used.lock().unwrap_or_else(|e| e.into_inner());
        lu.map.insert(id.to_string(), now);
        let due = lu.flushed_at.is_none_or(|t| t.elapsed() >= LAST_USED_FLUSH);
        if due {
            lu.flushed_at = Some(Instant::now());
            Some(lu.map.clone())
        } else {
            None
        }
    }

    /// When token `id` last called, from the persisted last-use map (loaded at
    /// boot, so it reaches back past the 24 h the aggregate is rebuilt from).
    /// Read-only.
    pub fn last_used_at(&self, id: &str) -> Option<i64> {
        self.last_used
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map
            .get(id)
            .copied()
    }

    /// The grant's call lock (created on first use). Cloned out of the map so
    /// the std mutex is released before anyone awaits the async one.
    pub fn grant_lock(&self, id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut m = self.grant_locks.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(m.entry(id.to_string()).or_default())
    }

    /// How long a call waits for its grant's lock.
    pub fn grant_lock_wait(&self) -> Duration {
        Duration::from_millis(self.grant_lock_wait_ms.load(Ordering::Relaxed))
    }

    /// How long a drop body may take to arrive.
    pub fn drop_body_timeout(&self) -> Duration {
        Duration::from_millis(self.drop_body_timeout_ms.load(Ordering::Relaxed))
    }

    /// The daemon state directory (where last-use is persisted).
    pub fn state_dir(&self) -> &Path {
        &self.state_dir
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::guest::acts::{ActKind, Via};

    const BASE: &str = r#"
[kb.alpha]
path = "/tmp/guest-rt-alpha"
[kb.beta]
path = "/tmp/guest-rt-beta"
[kb.mem]
path = "/tmp/guest-rt-mem"
memory_scope = "global"
"#;

    fn cfg(extra: &str) -> KbConfig {
        KbConfig::from_toml_str(&format!("{BASE}\n{extra}")).expect("config parses")
    }

    fn on(extra: &str) -> String {
        format!(
            "[guest]\nenabled = true\nhostname = \"guest.example.com\"\ncorpora = [\"beta\"]\n{extra}"
        )
    }

    fn tree(root: &Path) -> Vec<String> {
        let mut out = Vec::new();
        fn walk(dir: &Path, out: &mut Vec<String>) {
            if let Ok(rd) = std::fs::read_dir(dir) {
                for e in rd.flatten() {
                    out.push(e.path().display().to_string());
                    if e.path().is_dir() {
                        walk(&e.path(), out);
                    }
                }
            }
        }
        walk(root, &mut out);
        out
    }

    fn mounted(m: GuestMount) -> Arc<GuestRuntime> {
        match m {
            GuestMount::Mounted(rt) => rt,
            GuestMount::Off => panic!("expected Mounted, got Off"),
            GuestMount::Unmounted { problems } => {
                panic!("expected Mounted, got Unmounted: {problems:?}")
            }
        }
    }

    #[test]
    fn the_guest_answer_is_an_empty_404_with_only_no_store() {
        let r = not_found();
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        let names: Vec<_> = r.headers().keys().map(|k| k.as_str().to_string()).collect();
        assert_eq!(names, vec!["cache-control"]);
        assert_eq!(r.headers()[header::CACHE_CONTROL], "no-store");
        assert!(r.headers().get(header::CONTENT_TYPE).is_none());
    }

    #[test]
    fn off_creates_nothing_on_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "t");
        // Absent section, and a disabled one with every other key set.
        for extra in [
            "",
            "[guest]\nenabled = false\nhostname = \"guest.example.com\"\ncorpora = [\"beta\"]\ndrops = true\n",
        ] {
            let m = GuestMount::from_config(&cfg(extra), &paths);
            assert!(m.is_off());
            assert!(m.runtime().is_none());
        }
        assert!(tree(tmp.path()).is_empty(), "{:?}", tree(tmp.path()));
    }

    #[test]
    fn a_hard_guest_problem_is_unmounted_with_its_reason() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "t");
        let c = cfg("[guest]\nenabled = true\ncorpora = [\"beta\"]\n");
        match GuestMount::from_config(&c, &paths) {
            GuestMount::Unmounted { problems } => {
                assert!(
                    problems.iter().any(|p| p.starts_with("/guest/hostname")),
                    "{problems:?}"
                );
            }
            _ => panic!("a missing hostname must leave the guest unmounted"),
        }
        let c = cfg(&on("rate_per_minute = 0\n"));
        assert!(matches!(
            GuestMount::from_config(&c, &paths),
            GuestMount::Unmounted { .. }
        ));
        assert!(tree(tmp.path()).is_empty(), "{:?}", tree(tmp.path()));
    }

    #[test]
    fn a_refused_corpus_is_dropped_from_the_ceiling_and_listed_as_blocked() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "t");
        let c = cfg(
            "[guest]\nenabled = true\nhostname = \"guest.example.com\"\ncorpora = [\"beta\", \"mem\"]\n",
        );
        let rt = mounted(GuestMount::from_config(&c, &paths));
        assert_eq!(rt.allowed.iter().collect::<Vec<_>>(), vec!["beta"]);
        assert_eq!(rt.blocked.len(), 1);
        assert_eq!(rt.blocked[0].0, "mem");
        assert!(rt.blocked[0].1.contains("memory_scope"), "{:?}", rt.blocked);
    }

    #[test]
    fn an_unreadable_acts_ledger_mounts_paused_not_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "t");
        std::fs::create_dir_all(paths.guest_acts_dir()).unwrap();
        // A complete-looking line that cannot decode is damage, not a torn tail.
        std::fs::write(
            paths.guest_acts_dir().join("acts.jsonl"),
            b"{\"not\":\"an act\"}\n",
        )
        .unwrap();
        let rt = mounted(GuestMount::from_config(&cfg(&on("")), &paths));
        assert!(
            rt.is_paused("any-grant"),
            "a damaged ledger pauses everything"
        );
        assert!(rt.derived().everything_paused.is_some());
        assert!(
            rt.problems.iter().any(|p| p.starts_with("acts ledger")),
            "{:?}",
            rt.problems
        );
    }

    #[test]
    fn the_guest_store_never_reads_the_reader_token_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "t");
        // Both set and equal: validation refuses.
        let c = cfg(&format!(
            "[reader]\ntokens_dir = \"{0}/shared\"\n{1}tokens_dir = \"{0}/shared\"\n",
            tmp.path().display(),
            on("")
        ));
        assert!(matches!(
            GuestMount::from_config(&c, &paths),
            GuestMount::Unmounted { .. }
        ));
        // The guest names the reader's DEFAULT directory while `[reader]`
        // leaves its own empty: only the resolved-path check can see it.
        let c = cfg(&on(&format!(
            "tokens_dir = \"{}/reader-tokens/\"\n",
            paths.state.display()
        )));
        match GuestMount::from_config(&c, &paths) {
            GuestMount::Unmounted { problems } => assert!(
                problems
                    .iter()
                    .any(|p| p.contains("reader's token directory")),
                "{problems:?}"
            ),
            _ => panic!("sharing the reader's default directory must not mount"),
        }
        // A distinct default: the guest store sits on its own directory.
        let rt = mounted(GuestMount::from_config(&cfg(&on("")), &paths));
        assert_eq!(rt.store.dir(), paths.guest_tokens_dir());
        assert_ne!(rt.store.dir(), paths.state.join("reader-tokens"));
        assert_eq!(rt.store.family().prefix, "kbg_");
    }

    #[test]
    fn mounting_opens_only_the_guest_state_and_not_the_token_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "t");
        let _rt = mounted(GuestMount::from_config(&cfg(&on("")), &paths));
        assert!(paths.guest_acts_dir().is_dir());
        assert!(paths.guest_access_dir().is_dir());
        assert!(paths.guest_drops_dir().is_dir());
        assert!(!paths.guest_tokens_dir().exists());
    }

    #[test]
    fn the_derived_state_refreshes_after_every_append_and_survives_a_rebuild() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "t");
        let c = cfg(&on(""));
        let rt = mounted(GuestMount::from_config(&c, &paths));
        assert!(!rt.is_paused("abcd1234"));
        let mut n = NewAct::new(1_000, ActKind::Paused, "op", Via::Api);
        n.grant = Some("*".to_string());
        n.why = Some("test".to_string());
        rt.append_act(n).unwrap();
        assert!(rt.is_paused("abcd1234"), "append refreshes the cache");
        assert_eq!(rt.derived().head, 1);
        // An in-process restart gets the SAME ledger back while the old
        // runtime still holds it, and reads the pause from disk.
        let rt2 = mounted(GuestMount::from_config(&c, &paths));
        assert!(Arc::ptr_eq(
            rt.acts.as_ref().unwrap(),
            rt2.acts.as_ref().unwrap()
        ));
        assert!(rt2.is_paused("abcd1234"));
        assert!(rt2.derived().pause.all.is_some());
    }

    /// Y3: a name the operator (or the reader) already owns is never diverted:
    /// the mount is `Unmounted` with the hostname problem and the boot-site
    /// recorder leaves the Host to its owner. A non-hostname problem (an
    /// empty ceiling) keeps the divert.
    #[test]
    fn a_guest_hostname_the_operator_already_owns_is_never_diverted() {
        use crate::state::{Boundary, OriginConfig};
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "t");
        let guest = |host: &str| {
            format!("[guest]\nenabled = true\nhostname = \"{host}\"\ncorpora = [\"beta\"]\n")
        };
        for (what, host, extra) in [
            ("loopback", "localhost", String::new()),
            (
                "parent_origin",
                "kb.example.org",
                "[server]\nparent_origin = \"https://kb.example.org\"\n".to_string(),
            ),
            (
                "hostnames",
                "ops.example.org",
                "[server]\nhostnames = [\"ops.example.org\"]\n".to_string(),
            ),
            (
                "reader",
                "reader.example.org",
                "[reader]\nenabled = true\nhostname = \"reader.example.org\"\ncorpora = [\"beta\"]\n"
                    .to_string(),
            ),
        ] {
            let c = cfg(&format!("{extra}{}", guest(host)));
            match GuestMount::from_config(&c, &paths) {
                GuestMount::Unmounted { problems } => assert!(
                    problems.iter().any(|p| p.starts_with("/guest/hostname")),
                    "{what}: {problems:?}"
                ),
                _ => panic!("{what}: a colliding hostname must leave the guest unmounted"),
            }
            let origin = OriginConfig::default()
                .with_reader(&c.reader)
                .with_guest_config(&c);
            assert_ne!(
                origin.boundary_of(Some(host)),
                Boundary::Guest,
                "{what}: the owner's Host must not be diverted"
            );
        }
        // Another hard problem (no corpora) still diverts the Host.
        let c = cfg("[guest]\nenabled = true\nhostname = \"guest.example.com\"\n");
        assert!(matches!(
            GuestMount::from_config(&c, &paths),
            GuestMount::Unmounted { .. }
        ));
        let origin = OriginConfig::default().with_guest_config(&c);
        assert_eq!(
            origin.boundary_of(Some("guest.example.com")),
            Boundary::Guest
        );
        // A valid section is diverted, and a disabled one never.
        let c = cfg(&on(""));
        let origin = OriginConfig::default().with_guest_config(&c);
        assert_eq!(
            origin.boundary_of(Some("guest.example.com")),
            Boundary::Guest
        );
    }

    /// Y4: a view derived at an older head, stored late, must not roll the
    /// cache back (a pause would read as lifted).
    #[test]
    fn a_view_derived_at_an_older_head_never_replaces_a_newer_one() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "t");
        let rt = mounted(GuestMount::from_config(&cfg(&on("")), &paths));
        let at = |head: u64, paused: bool| {
            let mut d = Derived {
                head,
                ..Derived::default()
            };
            if paused {
                d.pause.all = Some(kb_core::guest::acts::PauseMark {
                    at: 1,
                    by: "op".into(),
                    via: Via::Api,
                    why: "t".into(),
                });
            }
            d
        };
        rt.store_derived(at(6, true));
        rt.store_derived(at(5, false));
        assert_eq!(rt.derived().head, 6);
        assert!(rt.is_paused("abcd1234"), "the head-6 pause survives");
        // An error state is replaced only by a good read at or past the last good head.
        rt.store_derived(Derived::paused_because("boom".into()));
        assert!(rt.derived().everything_paused.is_some());
        rt.store_derived(at(5, false));
        assert!(
            rt.derived().everything_paused.is_some(),
            "an older good read does not lift the error state"
        );
        rt.store_derived(at(6, true));
        assert!(rt.derived().everything_paused.is_none());
        assert_eq!(rt.derived().head, 6);
    }

    #[tokio::test]
    async fn with_config_rebuilds_the_runtime_on_an_in_process_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Arc::new(KbPaths::rooted_at(tmp.path(), "t"));
        let c = cfg(&on(""));
        let build = |c: &KbConfig| {
            crate::state::KbHandles::new("t".to_string(), paths.clone(), chrono::Utc::now())
                .with_config(c.clone(), tmp.path().join("kb.toml"))
        };
        let h1 = build(&c);
        let h2 = build(&c);
        let (a, b) = (
            h1.guest.runtime().expect("mounted"),
            h2.guest.runtime().expect("mounted"),
        );
        assert!(!Arc::ptr_eq(a, b), "a restart builds a fresh runtime");
        assert!(Arc::ptr_eq(
            a.acts.as_ref().unwrap(),
            b.acts.as_ref().unwrap()
        ));
        // Turning the section off on the next boot leaves nothing mounted.
        let off = build(&cfg(""));
        assert!(off.guest.is_off());
    }

    fn key(n: usize) -> TextKey {
        ("k".into(), format!("d{n}"), 1, 1, 1, String::new())
    }

    fn converted(bytes: usize) -> CachedText {
        let html = format!("<p>{}</p>", "x".repeat(bytes));
        let links = HashMap::new();
        let text = kb_core::guest::text::to_text(
            &html,
            &kb_core::guest::text::TextCtx {
                kb: "k",
                links: &links,
                redact: None,
            },
        )
        .unwrap();
        CachedText {
            text,
            rev: "r".into(),
        }
    }

    #[test]
    fn the_text_cache_stays_under_its_byte_bound_whatever_the_entry_count() {
        let mut c = TextCache::default();
        // Each entry is a few MiB: a handful cross 32 MiB long before 32 entries.
        // Converting megabytes is slow in a debug build and the cache charges
        // every entry in full, so one conversion serves all twelve keys.
        let five_mib = Arc::new(converted(5 * 1024 * 1024));
        assert!(five_mib.text.text().len() >= 5 * 1024 * 1024);
        for n in 0..12 {
            c.insert(key(n), TextEntry::Ok(Arc::clone(&five_mib)));
            assert!(
                c.bytes() <= TEXT_CACHE_MAX_BYTES,
                "{} bytes held after {n} inserts",
                c.bytes()
            );
        }
        assert!(c.len() < 12, "the bound evicted something");
        assert!(c.get(&key(11)).is_some(), "the newest entry is kept");
        // one entry larger than the whole bound is not kept at all: the same
        // text, with a revision that takes the two together one byte past it
        let text = five_mib.text.clone();
        let rev = "r".repeat(TEXT_CACHE_MAX_BYTES + 1 - text.text().len());
        let mut c = TextCache::default();
        c.insert(key(0), TextEntry::Ok(Arc::new(CachedText { text, rev })));
        assert_eq!(c.len(), 0);
        assert_eq!(c.bytes(), 0);
    }

    #[test]
    fn the_text_cache_keeps_a_failure_and_bounds_entries() {
        let mut c = TextCache::default();
        c.insert(key(0), TextEntry::Failed(Code::TooLarge));
        assert!(matches!(
            c.get(&key(0)),
            Some(TextEntry::Failed(Code::TooLarge))
        ));
        for n in 1..=TEXT_CACHE_MAX_ENTRIES + 3 {
            c.insert(key(n), TextEntry::Failed(Code::NotFound));
            assert!(c.len() <= TEXT_CACHE_MAX_ENTRIES);
        }
    }

    fn meta_of(id: &str, grant: &str) -> DropMeta {
        DropMeta {
            schema: "kb-guest-drop/1".into(),
            id: id.into(),
            grant: grant.into(),
            label: "l".into(),
            title: "t".into(),
            note: None,
            tags: Vec::new(),
            sha256: "00".into(),
            bytes: 1,
            created: 1,
            net: "n".into(),
        }
    }

    /// E8: the index is keyed by grant, and removing or re-granting an id keeps
    /// the per-grant sets true. Stop pruning `by_grant` in `remove` and the
    /// empty-set assertion fails.
    #[test]
    fn the_drop_index_answers_a_grant_from_its_own_set() {
        let mut ix = DropIndex::default();
        ix.insert(&meta_of("d-00000001", "aaaaaaaa"));
        ix.insert(&meta_of("d-00000002", "aaaaaaaa"));
        ix.insert(&meta_of("d-00000003", "bbbbbbbb"));
        let ids = |ix: &DropIndex, g: &str| -> Vec<String> {
            ix.of_grant(g).into_iter().map(|(i, _)| i).collect()
        };
        assert_eq!(ids(&ix, "aaaaaaaa"), vec!["d-00000001", "d-00000002"]);
        assert_eq!(ids(&ix, "bbbbbbbb"), vec!["d-00000003"]);
        assert!(ids(&ix, "cccccccc").is_empty());
        ix.remove("d-00000001");
        assert_eq!(ids(&ix, "aaaaaaaa"), vec!["d-00000002"]);
        // the same id filed again under another grant leaves the first set
        ix.insert(&meta_of("d-00000002", "bbbbbbbb"));
        assert!(ids(&ix, "aaaaaaaa").is_empty());
        assert!(
            !ix.by_grant.contains_key("aaaaaaaa"),
            "an empty set is dropped"
        );
        assert_eq!(ix.len(), 2);
    }

    #[test]
    fn the_log_gate_lets_one_line_per_key_per_minute_through() {
        let g = LogGate::default();
        let t0 = Instant::now();
        assert!(g.allow_at("a", t0));
        assert!(!g.allow_at("a", t0 + Duration::from_secs(59)));
        assert!(g.allow_at("b", t0 + Duration::from_secs(1)), "per key");
        assert!(g.allow_at("a", t0 + Duration::from_secs(61)));
    }
}
