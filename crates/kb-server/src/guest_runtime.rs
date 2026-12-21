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
    drop_states, is_paused, pause_state, Act, ActsLedger, DropStatus, NewAct, PauseView,
};
use kb_core::guest::drops::{DropCaps, DropStore};
use kb_core::paths::KbPaths;
use kb_core::reader_tokens::{self, TokenRecord, TokenStore};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

/// The access log rotates at this size...
pub const ACCESS_ROTATE_BYTES: u64 = 8 * 1024 * 1024;
/// ...and keeps this many generations.
pub const ACCESS_KEEP: usize = 16;
/// Last-use is flushed to disk at most this often.
const LAST_USED_FLUSH: Duration = Duration::from_secs(60);

/// The text cache's key, shaped like the reader's render memo:
/// `(kb, doc id, source mtime, source len, ...)`. The read unit fills it.
pub type TextKey = (String, String, u64, i64, u64, String);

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

/// Last-use bookkeeping: the in-memory map, and when it was last flushed.
struct LastUsed {
    map: BTreeMap<String, i64>,
    flushed_at: Option<Instant>,
}

/// Everything the guest surface needs at request time.
pub struct GuestRuntime {
    /// Normalised `[guest] hostname`.
    pub hostname: String,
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
    derived: RwLock<Derived>,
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
    /// Converted-text cache, shaped like the reader's render memo.
    pub text_cache: Mutex<HashMap<TextKey, Arc<String>>>,
}

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

/// `[reader] tokens_dir` as the reader runtime resolves it.
fn reader_tokens_dir(cfg: &KbConfig, state_dir: &Path) -> PathBuf {
    if cfg.reader.tokens_dir.trim().is_empty() {
        state_dir.join("reader-tokens")
    } else {
        PathBuf::from(cfg.reader.tokens_dir.trim())
    }
}

/// The same directory by canonical path, falling back to the lexical path
/// (with a trailing `/` dropped) for one that does not exist yet.
fn same_dir(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.components().collect());
    canon(a) == canon(b)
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
        let mut problems: Vec<String> = cfg
            .validate()
            .into_iter()
            .filter(|i| i.is_hard())
            .filter(|i| {
                i.pointer.starts_with("/guest") && !i.pointer.starts_with("/guest/corpora/")
            })
            .map(|i| format!("{}: {}", i.pointer, i.message))
            .collect();
        let hostname = normalize_host_label(&g.hostname);
        if hostname.is_none() {
            problems.push("/guest/hostname: `hostname` is unusable".to_string());
        }
        let tokens_dir = if g.tokens_dir.trim().is_empty() {
            paths.guest_tokens_dir()
        } else {
            PathBuf::from(g.tokens_dir.trim())
        };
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
        let Some(hostname) = hostname.filter(|_| problems.is_empty()) else {
            tracing::warn!(problems = ?problems, "[guest] is enabled but its configuration is invalid: the guest surface is NOT mounted");
            return Self::Unmounted { problems };
        };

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
        let drops = DropStore::open(&paths.guest_drops_dir()).map_err(|e| e.to_string());
        if let Err(why) = &drops {
            soft.push(format!("drop store: {why}"));
        }
        for p in &soft {
            tracing::warn!("[guest] {p}");
        }

        Self::Mounted(Arc::new(GuestRuntime {
            hostname,
            cfg: g.clone(),
            allowed,
            blocked,
            problems: soft,
            store: Arc::new(TokenStore::new(&reader_tokens::GUEST, tokens_dir)),
            acts,
            derived: RwLock::new(derived),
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
            text_cache: Mutex::new(HashMap::new()),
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
            .clone()
    }

    /// Is `grant` paused right now (own mark, the global mark, or an
    /// unreadable ledger)?
    pub fn is_paused(&self, grant: &str) -> bool {
        self.derived
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_paused(grant)
    }

    /// Re-derive from the ledger. A failed read flips the cache to
    /// "everything paused". BLOCKING (the ledger holds its mutex across file
    /// reads): call from `spawn_blocking`.
    pub fn refresh_derived(&self) {
        let next = match &self.acts {
            Ok(l) => derive(l),
            Err(why) => Derived::paused_because(why.clone()),
        };
        *self.derived.write().unwrap_or_else(|e| e.into_inner()) = next;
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
        assert_eq!(rt.hostname, "guest.example.com");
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
}
