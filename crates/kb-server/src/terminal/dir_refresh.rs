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
//! nothing is persisted (#11, LF-7). A session bound to a terminal the list
//! proves ended then ends with it (`events::end_sessions_from_list`).

use std::sync::atomic::Ordering;
use std::sync::Arc;

use crate::state::KbHandles;
use crate::terminal::runner_client::RunnerError;
use crate::terminal::wire::RunnerReply;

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
            // The running list may have ended between our check and the
            // store above, after it looked at the flag: then nobody is left
            // to serve it. Re-check; a duplicate wake-up is harmless (the
            // first to swap the flag runs the list, the other returns).
            if !state.terminals.refresh_inflight.load(Ordering::SeqCst) {
                spawn_extra(state.clone(), std::time::Duration::ZERO);
            }
        }
        Err(Skip::Throttled(wait)) => {
            if !state.terminals.refresh_pending.swap(true, Ordering::SeqCst) {
                tracing::debug!("term directory refresh throttled: one more queued");
                spawn_extra(state.clone(), wait);
            }
        }
    }
}

/// How long a turn must be silent before [`recheck_term_dir`] is worth it, and
/// the least time between two of its lists. Long on purpose: a session that
/// waits for the operator is silent for hours while the pages poll
/// `live-status` all the time, and one list costs the runner a tmux call per
/// terminal; without it a crashed harness reads as live for eight hours.
pub(crate) const RECHECK_SECS: i64 = 300;

/// Whether [`recheck_term_dir`] asks: no list was tried (`tried_ago`) nor
/// applied (`applied_at`, unix seconds) within [`RECHECK_SECS`]. A failed try
/// counts, so a runner that is down is not asked on every read.
fn recheck_due(
    tried_ago: Option<std::time::Duration>,
    applied_at: Option<i64>,
    now_unix: i64,
) -> bool {
    tried_ago.is_none_or(|ago| ago.as_secs() >= RECHECK_SECS as u64)
        && applied_at.is_none_or(|at| now_unix - at >= RECHECK_SECS)
}

/// Ask the runner, detached and at most once per [`RECHECK_SECS`], whether the
/// bound terminals still run. For a read that shows a turn which has gone
/// quiet: the harness may have died, and neither it nor the runner tells the
/// daemon.
pub(crate) fn recheck_term_dir(state: &Arc<KbHandles>, now_unix: i64) {
    let tried_ago = state
        .terminals
        .refresh_min
        .lock()
        .ok()
        .and_then(|g| *g)
        .map(|at| at.elapsed());
    if !recheck_due(tried_ago, state.terminals.term_dir.last_refresh(), now_unix) {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move { refresh_term_dir(&state).await });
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
    let runner = {
        let cfg = state.config.read().await;
        let terminal = &cfg.terminal;
        crate::terminal::runner_client::UnixRunner::new(
            terminal.resolved_runner_socket(),
            std::time::Duration::from_millis(500),
        )
    };
    run_started_with(state, || async move {
        runner
            .call(&crate::terminal::wire::RunnerRequest::List {})
            .await
    })
    .await;
}

/// [`run_started`] with the runner call injected. `started` is taken BEFORE
/// `list` is invoked, so a launch seed inserted while the list is in flight
/// is newer than it and survives its `replace_since`. Only the daemon's own
/// refresh is protected this way: the SPA `list` route still does a plain
/// `replace`, which can drop a launch seed until the next refresh.
async fn run_started_with<F, Fut>(state: &Arc<KbHandles>, list: F)
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<RunnerReply, RunnerError>>,
{
    let started = std::time::Instant::now();
    let mut shutdown = state.shutdown.subscribe();
    let reply = tokio::select! {
        reply = list() => reply,
        _ = shutdown.wait_for(|&d| d) => {
            state.terminals.refresh_inflight.store(false, Ordering::SeqCst);
            return;
        }
    };
    match reply {
        Ok(crate::terminal::wire::RunnerReply::Ok { data }) => {
            let now = chrono::Utc::now().timestamp();
            let bound = apply_list_data_since(
                &state.terminals.term_dir,
                &state.live_registry,
                &data,
                now,
                Some(started),
            );
            crate::terminal::open_terms::note_list(state, &data, now);
            let bound = bound.unwrap_or_default();
            crate::terminal::groups::follow_all(state, &bound, now);
            crate::terminal::events::emit_bound(state, &bound, now);
            crate::terminal::events::end_sessions_from_list(state, &data, now);
        }
        _ => tracing::debug!("term directory list failed; directory kept"),
    }
    // The running list is over: a caller that queued an extra list while it
    // ran (or lost the race below) is served by exactly one more.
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
    apply_list_data_since(dir, registry, data, now, None).is_some()
}

/// [`apply_list_data`] for a list whose runner call started at `started`: a
/// launch seed newer than that survives it (DISPBIND2, `replace_since`).
/// Returns the sessions the re-evaluation bound, `None` when the list was
/// malformed and nothing was applied.
pub(crate) fn apply_list_data_since(
    dir: &crate::terminal::binding::TermDirectory,
    registry: &crate::live_registry::LiveRegistry,
    data: &serde_json::Value,
    now: i64,
    started: Option<std::time::Instant>,
) -> Option<Vec<String>> {
    let items = crate::routes::sessions::parse_term_items(data)?;
    match started {
        Some(at) => {
            dir.replace_since(items, now, at);
        }
        None => dir.replace(items, now),
    }
    Some(registry.reevaluate_claims(dir, now))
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
        assert!(
            apply_list_data_since(&dir, &reg, &json!({"nope": 1}), 10, Some(started)).is_none()
        );
        assert_eq!(dir.pane_pid("seed0001"), Some(42));
        assert_eq!(dir.last_refresh(), None);
        // A good list that started before the seed does not carry it: kept.
        assert!(apply_list_data_since(
            &dir,
            &reg,
            &json!([{"id": "lst00002", "pane_pid": 7}]),
            11,
            Some(started)
        )
        .is_some());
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

    fn test_state() -> (tempfile::TempDir, Arc<KbHandles>) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Arc::new(kb_core::paths::KbPaths::rooted_at(tmp.path(), "dirref"));
        let state = Arc::new(KbHandles::new("dirref".into(), paths, chrono::Utc::now()));
        (tmp, state)
    }

    /// The wiring of `started`: it is taken before the runner call and handed
    /// to the replace, so a terminal seeded while the list is in flight
    /// survives a list that cannot carry it. Fails if `run_started_with`
    /// passes no instant or takes it after the call.
    #[tokio::test]
    async fn a_seed_made_while_the_list_is_in_flight_survives_it() {
        let (_tmp, state) = test_state();
        assert!(try_start(&state).is_ok());
        let st = state.clone();
        run_started_with(&state, || async move {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            st.terminals.term_dir.insert("seed0001", 42);
            Ok(crate::terminal::wire::RunnerReply::Ok {
                data: json!([{"id": "lst00002", "pane_pid": 7}]),
            })
        })
        .await;
        let dir = &state.terminals.term_dir;
        assert!(dir.last_refresh().is_some(), "the list was applied");
        assert_eq!(dir.pane_pid("lst00002"), Some(7), "the list landed");
        assert_eq!(dir.pane_pid("seed0001"), Some(42), "the seed survived");
        assert!(dir.knows("seed0001"));
        assert!(
            !state.terminals.refresh_inflight.load(Ordering::SeqCst),
            "the slot is released"
        );
    }

    /// A start beat may come before the daemon knows the terminal. The list
    /// that binds its claim tells the pages, once: they show the session of a
    /// terminal from the list they have.
    #[tokio::test]
    async fn a_claim_the_list_binds_is_announced_once() {
        use axum::extract::{Json, State};
        let (tmp, state) = test_state();
        {
            let mut cfg = state.config.write().await;
            cfg.terminal.enabled = Some(true);
            cfg.terminal.runner_socket = Some(tmp.path().join("absent.sock"));
        }
        let beat = json!({
            "v": 1,
            "session_id": "s1",
            "harness": "claude",
            "event": "start",
            "at": chrono::Utc::now().to_rfc3339(),
            "term": "term0001",
            "pid": 42,
        });
        let body = Json(serde_json::from_value(beat).unwrap());
        crate::routes::sessions::beat(State(state.clone()), body).await;
        for _ in 0..2 {
            run_started_with(&state, || async {
                Ok(crate::terminal::wire::RunnerReply::Ok {
                    data: json!([{"id": "term0001", "pane_pid": 42}]),
                })
            })
            .await;
        }
        let told: Vec<_> = state
            .bus
            .snapshot_since(0)
            .into_iter()
            .filter(|e| e.type_ == "term.state")
            .map(|e| e.payload)
            .collect();
        assert_eq!(told, [json!({"id": "term0001", "state": "live"})]);
    }

    /// The daemon's own list ends the session of a dead pane, says so once on
    /// the kind the pages listen to, and leaves the other terminal's alone.
    #[tokio::test]
    async fn a_dead_pane_in_the_list_ends_its_session_and_announces_it_once() {
        let (_tmp, state) = test_state();
        let now = chrono::Utc::now().timestamp();
        for (term, pid, sid) in [("dead0001", 42, "s-dead"), ("live0001", 43, "s-live")] {
            state
                .live_registry
                .bind_attested(term, pid, sid, "claude", None, now)
                .unwrap();
        }
        for _ in 0..2 {
            run_started_with(&state, || async {
                Ok(crate::terminal::wire::RunnerReply::Ok {
                    data: json!([
                        {"id": "dead0001", "pane_pid": null, "pane_dead": true},
                        {"id": "live0001", "pane_pid": 43, "pane_dead": false},
                    ]),
                })
            })
            .await;
        }
        let events = state.bus.snapshot_since(0);
        let told: Vec<_> = events
            .iter()
            .filter(|e| e.type_ == "session.state")
            .map(|e| (&e.payload["session_id"], &e.payload["state"]))
            .collect();
        assert_eq!(told, vec![(&json!("s-dead"), &json!("finished"))]);
        assert!(events.iter().all(|e| e.type_ != "term.ended"));
        assert_eq!(
            state.live_registry.bound_terms(),
            vec![("live0001".to_string(), now)]
        );
    }

    #[test]
    fn a_recheck_waits_five_minutes_after_any_list_or_try() {
        let secs = std::time::Duration::from_secs;
        assert!(recheck_due(None, None, 1_000));
        assert!(recheck_due(Some(secs(300)), Some(700), 1_000));
        assert!(!recheck_due(Some(secs(299)), Some(1), 1_000));
        assert!(!recheck_due(None, Some(701), 1_000));
    }

    /// A seed that predates the list's start is the list's to replace.
    #[tokio::test]
    async fn a_seed_older_than_the_list_is_replaced_by_it() {
        let (_tmp, state) = test_state();
        state.terminals.term_dir.insert("seed0001", 42);
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        assert!(try_start(&state).is_ok());
        run_started_with(&state, || async {
            Ok(crate::terminal::wire::RunnerReply::Ok {
                data: json!([{"id": "lst00002", "pane_pid": 7}]),
            })
        })
        .await;
        assert_eq!(state.terminals.term_dir.pane_pid("seed0001"), None);
    }
}
