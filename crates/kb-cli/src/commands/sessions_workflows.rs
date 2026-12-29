//! What `kb sessions capture` keeps between two captures about the agents of a
//! session's workflows (`kb_core::sessions::workflow_agents`).
//!
//! One small file per session in `workflow-agents` under kb's cache directory,
//! beside `capture-locks`: a capture runs at the end of a turn, and a session
//! can have more than a gigabyte of such agents. It holds names and sums, no
//! text of a transcript, and is safe to delete: the next captures read the
//! agents again. The file `since` there says when this host began to count.
//!
//! All of it is best effort. A capture is never refused for a count.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use kb_core::sessions::workflow_agents::{collect, Collected, FactsCache, ReadBudget};
use sha2::{Digest, Sha256};

/// Where the transcript's own session folder is, when the transcript is a copy
/// that lies elsewhere. A capture hook sets it for the LAST part of a session it
/// captures in parts, and for no other: the agents then count in one part only.
/// An environment variable and not a flag, so that an older `kb` ignores it.
const SESSION_DIR_ENV: &str = "KB_CAPTURE_SESSION_DIR";

/// Set by the capture hook's detached worker, which nobody waits for.
const DETACHED_ENV: &str = "KB_CAPTURE_DETACHED";

/// A session whose file no capture touched for this long is over.
const KEEP: Duration = Duration::from_secs(30 * 24 * 3600);

/// Where to look and what to remember it in.
#[derive(Debug, Clone, Default)]
pub(crate) struct WorkflowSource {
    /// `None`: nothing can be remembered, so nothing is read either.
    pub(crate) store: Option<PathBuf>,
    /// `None`: the folder beside the transcript, named after the session.
    pub(crate) session_dir: Option<PathBuf>,
    /// How much one capture reads.
    pub(crate) budget: ReadBudget,
}

impl WorkflowSource {
    pub(crate) fn from_env() -> Self {
        WorkflowSource {
            store: store_dir(),
            session_dir: env_path(SESSION_DIR_ENV).filter(|p| p.is_absolute()),
            budget: if std::env::var_os(DETACHED_ENV).is_some_and(|v| v == "1") {
                ReadBudget::detached()
            } else {
                ReadBudget::default()
            },
        }
    }

    /// Count the agents of the session `raw_sid`. `direct`: the ids that count
    /// as its own subagents already.
    pub(crate) fn count(
        &self,
        transcript: &Path,
        raw_sid: &str,
        direct: &HashSet<String>,
    ) -> Collected {
        let Some(store) = self.store.as_deref() else {
            return Collected::default();
        };
        let beside = || {
            // The id is text of the transcript: it may name a folder here and
            // nothing further away.
            kb_core::sessions::resume::is_plain_token(raw_sid)
                .then(|| transcript.parent().map(|dir| dir.join(raw_sid)))
                .flatten()
        };
        let Some(dir) = self.session_dir.clone().or_else(beside) else {
            return Collected::default();
        };
        // Most sessions have none: they cost this one look.
        if !dir.join("subagents").join("workflows").is_dir() {
            return Collected::default();
        }
        let file = store.join(format!("{}.json", key_of(&dir)));
        let before = std::fs::read_to_string(&file).ok();
        let known = FactsCache::parse(before.as_deref());
        let mut cache = known.clone();
        let since = counted_since(store);
        let found = collect(&dir, &mut cache, direct, since, self.budget);
        if found.block.is_some() && cache != known {
            if before.is_none() {
                drop_old(store);
            }
            if let Some(text) = cache.to_text() {
                if let Err(e) = kb_core::fsx::write_atomic_private(&file, text.as_bytes()) {
                    tracing::warn!(error = %e, "workflow agents are read again next time");
                }
            }
        }
        found
    }
}

fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// The cache directory the capture locks are in too (`publish_lock_dir`).
fn store_dir() -> Option<PathBuf> {
    let cache = env_path("KB_CACHE_DIR")
        .or_else(|| env_path("XDG_CACHE_HOME").map(|p| p.join("kb")))
        .or_else(|| env_path("HOME").map(|h| h.join(".cache").join("kb")))?;
    Some(cache.join("workflow-agents"))
}

/// The same for every way to write the path of one folder.
fn key_of(dir: &Path) -> String {
    use std::os::unix::ffi::OsStrExt as _;
    let real = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let mut hex = hex::encode(Sha256::digest(real.as_os_str().as_bytes()));
    hex.truncate(32);
    hex
}

/// When this host began to count, in unix seconds; written the first time.
fn counted_since(store: &Path) -> i64 {
    let file = store.join("since");
    let told = std::fs::read_to_string(&file)
        .ok()
        .and_then(|t| t.trim().parse::<i64>().ok());
    if let Some(since) = told {
        return since;
    }
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    if let Err(e) = kb_core::fsx::write_atomic_private(&file, now.to_string().as_bytes()) {
        tracing::warn!(error = %e, "the day workflow agents began to count is not kept");
    }
    now
}

/// Runs when a session gets its first file, so at most once per session.
fn drop_old(store: &Path) {
    let Ok(entries) = std::fs::read_dir(store) else {
        return;
    };
    for path in entries.filter_map(|e| e.ok()).map(|e| e.path()) {
        let old = path.extension().is_some_and(|x| x == "json")
            && std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|at| at.elapsed().ok())
                .is_some_and(|age| age > KEEP);
        if old {
            let _ = std::fs::remove_file(&path);
        }
    }
}
