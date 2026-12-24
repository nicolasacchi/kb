//! In-memory cache of decoded session captures: the `/replay` timelines and the
//! `/view` interpretations.
//!
//! Decoding is the most expensive read in the sessions surface: the capture
//! HTML is read off disk (real captures reach ~33 MB), the `<pre>` transcript is
//! recovered, optionally scrubbed, and interpreted. The SPA re-fetches the same
//! session while the operator scrubs or pages, so without a cache each step pays
//! the whole pipeline again.
//!
//! A plain **process-local** cache: NOT a `StorageMsg`, never persisted, and it
//! never bumps the index generation (invariant #15). The std mutexes are never
//! held across an await.
//!
//! ### One entry per session and redaction posture
//!
//! A re-capture reuses its file name, so a session keeps its artifact id and
//! only its time moves. An entry is therefore found by [`CacheKey`]'s `kb`,
//! `identity` and `scrub`, and is served only when its `version` and
//! `mtime_unix` match exactly. A newer capture replaces the entry; an old build
//! that finishes late does not.
//!
//! `scrub` is the redaction posture tag. It is load-bearing for invariant #4: a
//! loopback request may legitimately build an UNREDACTED view, and a later
//! non-loopback request (whose secrets floor is forced on) must not be served
//! that entry. Different posture, different entry, a real rebuild.
//!
//! ### Bounds
//!
//! At most [`DEFAULT_CAPACITY`] entries and [`DEFAULT_MAX_BYTES`] of source
//! transcript, whichever is hit first. The newest entry always stays, so one
//! session larger than the bound is still decoded only once.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex, Weak};

/// Entries retained: covers "the operator reads a handful of sessions".
pub const DEFAULT_CAPACITY: usize = 32;

/// Transcript bytes retained. The decoded form is not measured; the transcript
/// it came from is the stand-in for its size.
pub const DEFAULT_MAX_BYTES: usize = 128 * 1024 * 1024;

/// What a cached value was decoded from, and for whom.
#[derive(Debug, Clone, Copy)]
pub struct CacheKey<'a> {
    pub kb: &'a str,
    /// The session: its capture's artifact id, or one id for a whole chain.
    pub identity: &'a str,
    /// Tells apart two states of `identity` that `mtime_unix` alone does not.
    pub version: &'a str,
    /// When the newest capture read was taken. Orders the states.
    pub mtime_unix: i64,
    /// The redaction posture tag (invariant #4).
    pub scrub: &'a str,
}

impl<'a> CacheKey<'a> {
    /// The key of one capture, whose time is its whole version.
    pub fn capture(kb: &'a str, artifact_id: &'a str, mtime_unix: i64, scrub: &'a str) -> Self {
        Self {
            kb,
            identity: artifact_id,
            version: "",
            mtime_unix,
            scrub,
        }
    }
}

struct Entry<V> {
    kb: String,
    identity: String,
    version: String,
    mtime_unix: i64,
    scrub: String,
    /// Bytes of the transcript `value` was decoded from.
    weight: usize,
    value: V,
}

impl<V> Entry<V> {
    /// The same session under the same posture, whatever its version.
    fn same_session(&self, key: &CacheKey<'_>) -> bool {
        self.identity == key.identity && self.kb == key.kb && self.scrub == key.scrub
    }

    fn is(&self, key: &CacheKey<'_>) -> bool {
        self.same_session(key) && self.mtime_unix == key.mtime_unix && self.version == key.version
    }
}

/// `(kb, identity, scrub)`: what is built by one caller at a time.
type GateKey = (String, String, String);

/// An LRU of decoded captures, bounded by count and by bytes.
///
/// Generic over the cached value so the cache stays free of any route type
/// (the daemon hands it an `Arc`, cheap to clone on a hit).
pub struct ReplayCache<V: Clone> {
    /// Most recently used first; at most one entry per session and posture.
    inner: Mutex<VecDeque<Entry<V>>>,
    /// Builds in flight. A gate lives only as long as someone holds it, so a
    /// dropped request leaves nothing behind.
    gates: Mutex<HashMap<GateKey, Weak<tokio::sync::Mutex<()>>>>,
    capacity: usize,
    max_bytes: usize,
}

impl<V: Clone> ReplayCache<V> {
    pub fn new(capacity: usize, max_bytes: usize) -> Self {
        Self {
            inner: Mutex::new(VecDeque::new()),
            gates: Mutex::new(HashMap::new()),
            capacity,
            max_bytes,
        }
    }

    /// The cached value of one capture; never builds.
    pub fn get(&self, kb: &str, artifact_id: &str, mtime_unix: i64, scrub: &str) -> Option<V> {
        self.lookup(&CacheKey::capture(kb, artifact_id, mtime_unix, scrub))
    }

    fn lookup(&self, key: &CacheKey<'_>) -> Option<V> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let pos = g.iter().position(|e| e.is(key))?;
        let entry = g.remove(pos)?;
        let value = entry.value.clone();
        g.push_front(entry);
        Some(value)
    }

    /// Keep `value`, decoded from `weight` bytes of transcript, in place of the
    /// session's older entry. Does nothing when a newer one is already held.
    pub fn put(&self, key: &CacheKey<'_>, weight: usize, value: V) {
        // Declared before the guard so large values are freed after unlocking.
        let mut dropped: Vec<Entry<V>> = Vec::new();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = g.iter().position(|e| e.same_session(key)) {
            if g[pos].mtime_unix > key.mtime_unix {
                return;
            }
            dropped.extend(g.remove(pos));
        }
        g.push_front(Entry {
            kb: key.kb.to_string(),
            identity: key.identity.to_string(),
            version: key.version.to_string(),
            mtime_unix: key.mtime_unix,
            scrub: key.scrub.to_string(),
            weight,
            value,
        });
        let mut bytes: usize = g.iter().map(|e| e.weight).sum();
        while g.len() > 1 && (g.len() > self.capacity || bytes > self.max_bytes) {
            let Some(oldest) = g.pop_back() else { break };
            bytes -= oldest.weight;
            dropped.push(oldest);
        }
    }

    /// The cached value of `key`, else what `build` makes of it, kept for the
    /// next caller. `build` answers `(transcript bytes, value)` and runs only on
    /// a miss, one at a time per session and posture: whoever waited for it
    /// reads its result. A failed build is not kept, and the next waiter tries
    /// for itself.
    pub async fn build_once<E>(
        &self,
        key: CacheKey<'_>,
        build: impl Future<Output = Result<(usize, V), E>>,
    ) -> Result<V, E> {
        if let Some(hit) = self.lookup(&key) {
            return Ok(hit);
        }
        let gate = self.gate(&key);
        let _building = gate.lock().await;
        if let Some(hit) = self.lookup(&key) {
            return Ok(hit);
        }
        let (weight, value) = build.await?;
        self.put(&key, weight, value.clone());
        Ok(value)
    }

    fn gate(&self, key: &CacheKey<'_>) -> Arc<tokio::sync::Mutex<()>> {
        let mut g = self.gates.lock().unwrap_or_else(|e| e.into_inner());
        g.retain(|_, gate| gate.strong_count() > 0);
        let session = (
            key.kb.to_string(),
            key.identity.to_string(),
            key.scrub.to_string(),
        );
        let slot = g.entry(session).or_default();
        if let Some(gate) = slot.upgrade() {
            return gate;
        }
        let gate = Arc::new(tokio::sync::Mutex::new(()));
        *slot = Arc::downgrade(&gate);
        gate
    }

    #[cfg(test)]
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

impl<V: Clone> Default for ReplayCache<V> {
    fn default() -> Self {
        Self::new(DEFAULT_CAPACITY, DEFAULT_MAX_BYTES)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::convert::Infallible;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn cache() -> ReplayCache<String> {
        ReplayCache::default()
    }

    fn put(c: &ReplayCache<String>, id: &str, mtime: i64, scrub: &str, weight: usize, v: &str) {
        c.put(
            &CacheKey::capture("kb1", id, mtime, scrub),
            weight,
            v.to_string(),
        );
    }

    #[test]
    fn a_hit_needs_the_same_kb_capture_and_time() {
        let c = cache();
        put(&c, "art-a", 100, "", 1, "beats");
        assert_eq!(c.get("kb1", "art-a", 100, "").unwrap(), "beats");
        assert!(c.get("kb1", "art-a", 101, "").is_none());
        assert!(c.get("kb2", "art-a", 100, "").is_none());
    }

    /// Invariant #4: an unscrubbed (loopback) entry must NEVER be served to a
    /// request whose redaction posture differs, and neither evicts the other.
    #[test]
    fn miss_on_scrub_posture_mismatch() {
        let c = cache();
        put(&c, "art-a", 100, "", 1, "raw prompt text");
        assert!(
            c.get("kb1", "art-a", 100, "s").is_none(),
            "a secrets-floor request must not read the unredacted entry"
        );
        put(&c, "art-a", 100, "s", 1, "redacted");
        assert_eq!(c.get("kb1", "art-a", 100, "s").unwrap(), "redacted");
        assert_eq!(
            c.get("kb1", "art-a", 100, "").unwrap(),
            "raw prompt text",
            "both postures coexist as distinct entries"
        );
    }

    #[test]
    fn a_newer_capture_replaces_the_entry_and_a_late_old_build_does_not() {
        let c = cache();
        put(&c, "art-a", 100, "", 1, "old");
        put(&c, "art-a", 200, "", 1, "new");
        assert_eq!(c.len(), 1, "one entry per session and posture");
        assert!(c.get("kb1", "art-a", 100, "").is_none());

        put(&c, "art-a", 100, "", 1, "old, finished late");
        assert_eq!(c.len(), 1);
        assert_eq!(c.get("kb1", "art-a", 200, "").unwrap(), "new");
        assert!(c.get("kb1", "art-a", 100, "").is_none());
    }

    /// A chain can change without its newest time moving.
    #[test]
    fn the_version_tells_two_states_of_the_same_time_apart() {
        let c = cache();
        let key = |version| CacheKey {
            version,
            ..CacheKey::capture("kb1", "chain:a", 100, "")
        };
        c.put(&key("a@1,b@100"), 1, "first".to_string());
        assert!(c.lookup(&key("a@2,b@100")).is_none());
        c.put(&key("a@2,b@100"), 1, "second".to_string());
        assert_eq!(c.lookup(&key("a@2,b@100")).unwrap(), "second");
        assert_eq!(c.len(), 1);
    }

    #[test]
    fn the_least_recently_used_entry_goes_first() {
        let c: ReplayCache<String> = ReplayCache::new(2, usize::MAX);
        put(&c, "a", 1, "", 1, "a");
        put(&c, "b", 1, "", 1, "b");
        let _ = c.get("kb1", "a", 1, "");
        put(&c, "c", 1, "", 1, "c");
        assert_eq!(c.len(), 2);
        assert!(c.get("kb1", "a", 1, "").is_some(), "'a' was just read");
        assert!(c.get("kb1", "b", 1, "").is_none(), "'b' was evicted");
        assert!(c.get("kb1", "c", 1, "").is_some());
    }

    #[test]
    fn the_byte_bound_evicts_but_always_keeps_the_newest() {
        let c: ReplayCache<String> = ReplayCache::new(32, 100);
        put(&c, "a", 1, "", 40, "a");
        put(&c, "b", 1, "", 60, "b");
        assert_eq!(c.len(), 2, "exactly at the bound");
        put(&c, "c", 1, "", 10, "c");
        assert!(c.get("kb1", "a", 1, "").is_none());
        assert_eq!(c.len(), 2, "one eviction was enough");
        put(&c, "huge", 1, "", 500, "huge");
        assert_eq!(c.len(), 1);
        assert_eq!(c.get("kb1", "huge", 1, "").unwrap(), "huge");
        // Replacing an entry gives its bytes back.
        put(&c, "huge", 2, "", 50, "smaller");
        put(&c, "d", 1, "", 50, "d");
        assert_eq!(c.len(), 2);
    }

    async fn ask(c: &ReplayCache<String>, builds: &AtomicUsize, scrub: &str) -> String {
        let key = CacheKey::capture("kb1", "art-a", 100, scrub);
        let built = c.build_once(key, async {
            builds.fetch_add(1, Ordering::SeqCst);
            // Lets every other caller in before this build is done.
            tokio::task::yield_now().await;
            Ok::<_, Infallible>((1, format!("view{scrub}")))
        });
        built.await.unwrap()
    }

    #[tokio::test]
    async fn cold_callers_of_one_key_share_one_build() {
        let c = cache();
        let builds = AtomicUsize::new(0);
        let (a, b, scrubbed) = tokio::join!(
            ask(&c, &builds, ""),
            ask(&c, &builds, ""),
            ask(&c, &builds, "s"),
        );
        assert_eq!((a.as_str(), b.as_str()), ("view", "view"));
        assert_eq!(scrubbed, "views");
        assert_eq!(builds.load(Ordering::SeqCst), 2, "one per posture");
        assert_eq!(ask(&c, &builds, "").await, "view");
        assert_eq!(builds.load(Ordering::SeqCst), 2, "then from memory");
    }

    #[tokio::test]
    async fn a_failed_build_is_not_kept_and_the_next_caller_builds() {
        let c = cache();
        let key = CacheKey::capture("kb1", "art-a", 100, "");
        let failed = c.build_once(key, async { Err::<(usize, String), _>("unreadable") });
        assert_eq!(failed.await, Err("unreadable"));
        let built = c.build_once(key, async { Ok::<_, &str>((1, "view".to_string())) });
        assert_eq!(built.await.unwrap(), "view");
    }

    /// A client that goes away mid-build must not lock the session for others.
    #[tokio::test]
    async fn an_abandoned_build_releases_its_gate() {
        let c = cache();
        let key = CacheKey::capture("kb1", "art-a", 100, "");
        {
            let stuck = c.build_once(key, std::future::pending::<Result<_, Infallible>>());
            tokio::pin!(stuck);
            tokio::select! {
                biased;
                _ = &mut stuck => unreachable!("the build never finishes"),
                _ = tokio::task::yield_now() => {}
            }
        }
        let built = c.build_once(key, async { Ok::<_, Infallible>((1, "view".to_string())) });
        assert_eq!(built.await.unwrap(), "view");
    }
}
