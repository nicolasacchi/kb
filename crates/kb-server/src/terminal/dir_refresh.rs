//! DISPBIND — the ONE runner-`list` directory refresh.
//!
//! Shared by the beat route (a beat claimed a terminal the directory does not
//! know yet) and the dispatch delivery service (a terminal it just launched,
//! or a held start that is not bound yet). Same rules everywhere: at most one
//! refresh in flight, a 1 s minimum interval, a 500 ms list timeout, the
//! success-only `replace` (a failed or malformed list never wipes the map),
//! and a shutdown select so an in-process restart is never blocked (#13).
//! After every SUCCESSFUL replace the live registry re-evaluates the claims it
//! remembered (`LiveRegistry::reevaluate_claims`): binding stays fail-closed,
//! nothing is persisted (#11, LF-7).

use std::sync::atomic::Ordering;
use std::sync::Arc;

use crate::state::KbHandles;

/// Why a refresh did not run its own list (debug logs only).
enum Skip {
    InFlight,
    Throttled(std::time::Duration),
}

/// Refresh the terminal directory from the runner, awaiting the result.
/// A call that cannot run (a refresh is in flight, or the last one started
/// less than a second ago) is NOT lost (DISPBIND2): it sets
/// `refresh_pending`, and exactly one more list runs once the running one
/// ends or the interval has passed. One extra list per skipped burst, never
/// a loop: the extra list is itself an ordinary refresh.
pub(crate) async fn refresh_term_dir(state: &Arc<KbHandles>) {
    match try_start(state) {
        Ok(()) => run_started(state).await,
        Err(Skip::InFlight) => {
            state
                .terminals
                .refresh_pending
                .store(true, Ordering::SeqCst);
            tracing::debug!("term directory refresh skipped: one in flight, one more queued");
        }
        Err(Skip::Throttled(wait)) => {
            if !state.terminals.refresh_pending.swap(true, Ordering::SeqCst) {
                tracing::debug!("term directory refresh throttled: one more queued");
                spawn_extra(state.clone(), wait);
            }
        }
    }
}

/// Claim the in-flight slot and stamp the interval, or say why not.
fn try_start(state: &Arc<KbHandles>) -> Result<(), Skip> {
    if state
        .terminals
        .refresh_inflight
        .swap(true, Ordering::SeqCst)
    {
        return Err(Skip::InFlight);
    }
    if let Ok(mut guard) = state.terminals.refresh_min.lock() {
        if let Some(last) = *guard {
            let el = last.elapsed();
            if el < MIN_INTERVAL {
                drop(guard);
                state
                    .terminals
                    .refresh_inflight
                    .store(false, Ordering::SeqCst);
                return Err(Skip::Throttled(MIN_INTERVAL - el));
            }
        }
        *guard = Some(std::time::Instant::now());
    }
    Ok(())
}

const MIN_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

/// The one extra list a skipped refresh asked for, after `wait`. Whichever
/// scheduled wake-up finds the flag first consumes it (the others return), so
/// a burst of skips costs one list. A wake-up that is itself throttled
/// (another refresh started meanwhile) waits once more, at most three times.
fn spawn_extra(state: Arc<KbHandles>, mut wait: std::time::Duration) {
    tokio::spawn(async move {
        let mut shutdown = state.shutdown.subscribe();
        for _ in 0..3 {
            tokio::select! {
                _ = tokio::time::sleep(wait + std::time::Duration::from_millis(20)) => {}
                _ = shutdown.wait_for(|&d| d) => return,
            }
            if !state
                .terminals
                .refresh_pending
                .swap(false, Ordering::SeqCst)
            {
                return;
            }
            match try_start(&state) {
                Ok(()) => {
                    run_started(&state).await;
                    return;
                }
                Err(Skip::InFlight) => {
                    // The running list ends by looking at the flag again.
                    state
                        .terminals
                        .refresh_pending
                        .store(true, Ordering::SeqCst);
                    return;
                }
                Err(Skip::Throttled(w)) => {
                    state
                        .terminals
                        .refresh_pending
                        .store(true, Ordering::SeqCst);
                    wait = w;
                }
            }
        }
    });
}

/// One list with the in-flight slot already claimed; releases it, then runs
/// the one extra list a skip asked for (detached, so a caller awaiting this
/// never waits for it).
async fn run_started(state: &Arc<KbHandles>) {
    let started = std::time::Instant::now();
    let mut shutdown = state.shutdown.subscribe();
    let runner = {
        let cfg = state.config.read().await;
        let terminal = &cfg.terminal;
        crate::terminal::runner_client::UnixRunner::new(
            terminal.resolved_runner_socket(),
            std::time::Duration::from_millis(500),
        )
    };
    let reply = tokio::select! {
        reply = runner.call(&crate::terminal::wire::RunnerRequest::List {}) => reply,
        _ = shutdown.wait_for(|&d| d) => {
            state.terminals.refresh_inflight.store(false, Ordering::SeqCst);
            return;
        }
    };
    match reply {
        Ok(crate::terminal::wire::RunnerReply::Ok { data }) => {
            apply_list_data_since(
                &state.terminals.term_dir,
                &state.live_registry,
                &data,
                chrono::Utc::now().timestamp(),
                Some(started),
            );
        }
        _ => tracing::debug!("term directory list failed; directory kept"),
    }
    state
        .terminals
        .refresh_inflight
        .store(false, Ordering::SeqCst);
    if state.terminals.refresh_pending.load(Ordering::SeqCst) {
        let wait = state
            .terminals
            .refresh_min
            .lock()
            .ok()
            .and_then(|g| *g)
            .map(|l| MIN_INTERVAL.saturating_sub(l.elapsed()))
            .unwrap_or_default();
        spawn_extra(state.clone(), wait);
    }
}

/// The success-only half of a refresh: a malformed `Ok` shape must never wipe
/// the directory nor evaluate a remembered claim; only a parseable list does
/// the `replace` and then the re-evaluation. Returns whether it applied.
#[cfg(test)]
pub(crate) fn apply_list_data(
    dir: &crate::terminal::binding::TermDirectory,
    registry: &crate::live_registry::LiveRegistry,
    data: &serde_json::Value,
    now: i64,
) -> bool {
    apply_list_data_since(dir, registry, data, now, None)
}

/// [`apply_list_data`] for a list whose runner call started at `started`: a
/// launch seed newer than that survives it (DISPBIND2, `replace_since`).
pub(crate) fn apply_list_data_since(
    dir: &crate::terminal::binding::TermDirectory,
    registry: &crate::live_registry::LiveRegistry,
    data: &serde_json::Value,
    now: i64,
    started: Option<std::time::Instant>,
) -> bool {
    let Some(items) = crate::routes::sessions::parse_term_items(data) else {
        return false;
    };
    match started {
        Some(at) => {
            dir.replace_since(items, now, at);
        }
        None => dir.replace(items, now),
    }
    registry.reevaluate_claims(dir, now);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_registry::LiveRegistry;
    use crate::terminal::binding::TermDirectory;
    use serde_json::json;

    #[test]
    fn a_failed_or_malformed_list_never_replaces_and_a_newer_seed_survives_a_good_one() {
        let dir = TermDirectory::new();
        let reg = LiveRegistry::new();
        let started = std::time::Instant::now();
        std::thread::sleep(std::time::Duration::from_millis(5));
        dir.insert("seed0001", 42);
        // A malformed reply: the map is untouched.
        assert!(!apply_list_data_since(
            &dir,
            &reg,
            &json!({"nope": 1}),
            10,
            Some(started)
        ));
        assert_eq!(dir.pane_pid("seed0001"), Some(42));
        assert_eq!(dir.last_refresh(), None);
        // A good list that started before the seed does not carry it: kept.
        assert!(apply_list_data_since(
            &dir,
            &reg,
            &json!([{"id": "lst00002", "pane_pid": 7}]),
            11,
            Some(started)
        ));
        assert_eq!(dir.pane_pid("seed0001"), Some(42));
        assert_eq!(dir.pane_pid("lst00002"), Some(7));
        // The same list WITHOUT a start instant is a plain replace.
        assert!(apply_list_data(
            &dir,
            &reg,
            &json!([{"id": "lst00002", "pane_pid": 7}]),
            12
        ));
        assert_eq!(dir.pane_pid("seed0001"), None);
    }
}
