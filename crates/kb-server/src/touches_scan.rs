//! TOUCHFIX — detached, single-flight transcript scans for
//! `GET /api/sessions/{id}/touches`.
//!
//! The scan reads a whole captured transcript and matches it against the
//! corpus; on a large capture that outlives any client's patience. Run inline
//! in the request future it was cancelled with the client and never reached the
//! cache, so the next request started over. Here the scan is its own spawned
//! task keyed `(kb, artifact_id, mtime_unix)`:
//!
//! * dropping a waiter never cancels the scan, and its result lands in the
//!   [`TouchesCache`] either way;
//! * concurrent callers for the same key share ONE scan;
//! * a caller waits a bounded time and gets [`Outcome::Pending`] when the scan
//!   is still running; the next request after it finishes is a cache hit.
//!
//! Everything here is memory-only (the in-flight map and the cache); nothing is
//! persisted and nothing feeds a ranking term (#11: surfaced, never scored).

use crate::touches_cache::{CachedTouches, TouchesCache};
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;

/// How long one request waits for a scan before answering `pending`. Under the
/// CLI's 10 s client timeout so a pending answer still reaches it.
pub const TOUCHES_WAIT: Duration = Duration::from_secs(6);

type Key = (String, String, i64);
/// `None` = the transcript could not be read (answered empty, never cached).
type ScanResult = Option<CachedTouches>;

/// What one wait produced.
#[derive(Debug, Clone)]
pub enum Outcome {
    /// The scan finished (or was already cached).
    Done(CachedTouches),
    /// The scan finished without a result (unreadable transcript, or the task
    /// panicked). Answered as an empty list and not cached.
    Failed,
    /// The bounded wait passed; the scan keeps running and will be cached.
    Pending,
}

/// The in-flight map. One per daemon, held on `KbHandles`.
pub struct TouchesFlights {
    map: Mutex<HashMap<Key, watch::Receiver<Option<ScanResult>>>>,
    wait: Duration,
    /// Pause before every scan starts. Zero in production; the integration
    /// tests set it (`KB_TOUCHES_SCAN_DELAY_MS`) so a pending answer is
    /// deterministic instead of a race against a fast scan.
    scan_delay: Duration,
}

impl TouchesFlights {
    pub fn new(wait: Duration) -> Self {
        Self {
            map: Mutex::new(HashMap::new()),
            wait,
            scan_delay: Duration::ZERO,
        }
    }

    /// [`TOUCHES_WAIT`], or `KB_TOUCHES_WAIT_MS` when set (test override,
    /// read once at daemon construction).
    pub fn from_env() -> Self {
        let wait = std::env::var("KB_TOUCHES_WAIT_MS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(Duration::from_millis)
            .unwrap_or(TOUCHES_WAIT);
        let mut f = Self::new(wait);
        if let Some(ms) = std::env::var("KB_TOUCHES_SCAN_DELAY_MS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
        {
            f.scan_delay = Duration::from_millis(ms);
        }
        f
    }

    pub fn wait(&self) -> Duration {
        self.wait
    }

    /// Scans currently in flight (tests).
    pub fn in_flight(&self) -> usize {
        self.map.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Cache hit, else join the scan for `(kb, artifact_id, mtime_unix)`
    /// (starting it with `scan` when none is running) and wait up to
    /// [`Self::wait`] for it.
    pub async fn get_or_scan<F, Fut>(
        self: &Arc<Self>,
        cache: &Arc<TouchesCache>,
        kb: &str,
        artifact_id: &str,
        mtime_unix: i64,
        scan: F,
    ) -> Outcome
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = ScanResult> + Send + 'static,
    {
        if let Some(hit) = cache.get(kb, artifact_id, mtime_unix) {
            return Outcome::Done(hit);
        }
        let key: Key = (kb.to_string(), artifact_id.to_string(), mtime_unix);
        let mut rx = {
            let mut g = self.map.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(rx) = g.get(&key) {
                rx.clone()
            } else if let Some(hit) = cache.get(kb, artifact_id, mtime_unix) {
                // The scan finished between the first check and the lock.
                return Outcome::Done(hit);
            } else {
                let (tx, rx) = watch::channel(None);
                g.insert(key.clone(), rx.clone());
                let flights = Arc::clone(self);
                let cache = Arc::clone(cache);
                let delay = self.scan_delay;
                tokio::spawn(async move {
                    // Removes the entry on every exit, a panic included.
                    let _guard = RemoveOnDrop {
                        flights,
                        key: key.clone(),
                    };
                    if !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                    }
                    let res = scan().await;
                    if let Some(v) = &res {
                        cache.put(&key.0, &key.1, key.2, v.clone());
                    }
                    tx.send_replace(Some(res));
                });
                rx
            }
        };
        let waited = tokio::time::timeout(self.wait, rx.wait_for(|v| v.is_some())).await;
        match waited {
            Ok(Ok(v)) => match v.clone().flatten() {
                Some(done) => Outcome::Done(done),
                None => Outcome::Failed,
            },
            // Sender dropped without a value: the task panicked.
            Ok(Err(_)) => Outcome::Failed,
            Err(_) => Outcome::Pending,
        }
    }
}

impl Default for TouchesFlights {
    fn default() -> Self {
        Self::from_env()
    }
}

struct RemoveOnDrop {
    flights: Arc<TouchesFlights>,
    key: Key,
}

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        self.flights
            .map
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::sessions::{TouchedArtifact, TouchesConfidence};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn value(id: &str) -> CachedTouches {
        CachedTouches {
            artifact_ids: vec![id.to_string()],
            confidence: TouchesConfidence::Exact,
            artifacts: vec![TouchedArtifact {
                id: id.to_string(),
                confidence: TouchesConfidence::Exact,
            }],
        }
    }

    fn setup(wait_ms: u64) -> (Arc<TouchesFlights>, Arc<TouchesCache>) {
        (
            Arc::new(TouchesFlights::new(Duration::from_millis(wait_ms))),
            Arc::new(TouchesCache::default()),
        )
    }

    #[tokio::test]
    async fn concurrent_callers_share_one_scan() {
        let (f, c) = setup(5_000);
        let runs = Arc::new(AtomicUsize::new(0));
        let mut hs = Vec::new();
        for _ in 0..16 {
            let (f, c, runs) = (f.clone(), c.clone(), runs.clone());
            hs.push(tokio::spawn(async move {
                f.get_or_scan(&c, "kb", "a", 1, move || async move {
                    runs.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    Some(value("x"))
                })
                .await
            }));
        }
        for h in hs {
            match h.await.unwrap() {
                Outcome::Done(v) => assert_eq!(v.artifact_ids, vec!["x"]),
                other => panic!("expected Done, got {other:?}"),
            }
        }
        assert_eq!(runs.load(Ordering::SeqCst), 1, "one scan for 16 callers");
        assert_eq!(f.in_flight(), 0, "entry removed after completion");
    }

    #[tokio::test]
    async fn dropping_the_waiter_does_not_cancel_the_scan() {
        let (f, c) = setup(5_000);
        let runs = Arc::new(AtomicUsize::new(0));
        let r = runs.clone();
        let first = f.get_or_scan(&c, "kb", "a", 1, move || async move {
            r.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(200)).await;
            Some(value("x"))
        });
        // The client gives up: the request future is dropped mid-wait.
        let _ = tokio::time::timeout(Duration::from_millis(30), first).await;
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(
            c.get("kb", "a", 1).is_some(),
            "scan finished into the cache"
        );
        let r2 = runs.clone();
        let again = f
            .get_or_scan(&c, "kb", "a", 1, move || async move {
                r2.fetch_add(1, Ordering::SeqCst);
                Some(value("other"))
            })
            .await;
        match again {
            Outcome::Done(v) => assert_eq!(v.artifact_ids, vec!["x"]),
            other => panic!("expected cache hit, got {other:?}"),
        }
        assert_eq!(runs.load(Ordering::SeqCst), 1, "the scan ran once");
    }

    #[tokio::test]
    async fn wait_expiry_answers_pending_and_the_scan_keeps_running() {
        let (f, c) = setup(20);
        let out = f
            .get_or_scan(&c, "kb", "a", 1, move || async move {
                tokio::time::sleep(Duration::from_millis(300)).await;
                Some(value("x"))
            })
            .await;
        assert!(matches!(out, Outcome::Pending), "{out:?}");
        assert_eq!(f.in_flight(), 1, "still running");
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(f.in_flight(), 0);
        match f
            .get_or_scan(
                &c,
                "kb",
                "a",
                1,
                move || async move { Some(value("never")) },
            )
            .await
        {
            Outcome::Done(v) => assert_eq!(v.artifact_ids, vec!["x"]),
            other => panic!("expected cache hit, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_panicking_scan_is_failed_and_its_entry_removed() {
        let (f, c) = setup(2_000);
        let out = f
            .get_or_scan(&c, "kb", "a", 1, move || async move {
                assert!(std::hint::black_box(false), "scan blew up");
                None
            })
            .await;
        assert!(matches!(out, Outcome::Failed), "{out:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(f.in_flight(), 0, "panic must not leak the entry");
        assert!(c.get("kb", "a", 1).is_none(), "a failure is never cached");
    }

    #[tokio::test]
    async fn an_unreadable_transcript_is_failed_and_not_cached() {
        let (f, c) = setup(2_000);
        let out = f
            .get_or_scan(&c, "kb", "a", 1, move || async move { None })
            .await;
        assert!(matches!(out, Outcome::Failed), "{out:?}");
        assert!(c.get("kb", "a", 1).is_none());
    }

    #[tokio::test]
    async fn a_new_mtime_is_a_new_scan() {
        let (f, c) = setup(2_000);
        for mtime in [1, 2] {
            let out = f
                .get_or_scan(&c, "kb", "a", mtime, move || async move {
                    Some(value(&format!("m{mtime}")))
                })
                .await;
            match out {
                Outcome::Done(v) => assert_eq!(v.artifact_ids, vec![format!("m{mtime}")]),
                other => panic!("{other:?}"),
            }
        }
    }
}
