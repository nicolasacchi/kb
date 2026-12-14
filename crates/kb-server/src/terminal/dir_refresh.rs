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

/// Refresh the terminal directory from the runner, awaiting the result.
/// A no-op when a refresh is already in flight or the last one started less
/// than a second ago.
pub(crate) async fn refresh_term_dir(state: &Arc<KbHandles>) {
    if state
        .terminals
        .refresh_inflight
        .swap(true, Ordering::SeqCst)
    {
        return;
    }
    if let Ok(guard) = state.terminals.refresh_min.lock() {
        if let Some(last) = *guard {
            if last.elapsed() < std::time::Duration::from_secs(1) {
                drop(guard);
                state
                    .terminals
                    .refresh_inflight
                    .store(false, Ordering::SeqCst);
                return;
            }
        }
    }
    if let Ok(mut guard) = state.terminals.refresh_min.lock() {
        *guard = Some(std::time::Instant::now());
    }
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
    if let Ok(crate::terminal::wire::RunnerReply::Ok { data }) = reply {
        apply_list_data(
            &state.terminals.term_dir,
            &state.live_registry,
            &data,
            chrono::Utc::now().timestamp(),
        );
    }
    state
        .terminals
        .refresh_inflight
        .store(false, Ordering::SeqCst);
}

/// The success-only half of a refresh: a malformed `Ok` shape must never wipe
/// the directory nor evaluate a remembered claim; only a parseable list does
/// the `replace` and then the re-evaluation. Returns whether it applied.
pub(crate) fn apply_list_data(
    dir: &crate::terminal::binding::TermDirectory,
    registry: &crate::live_registry::LiveRegistry,
    data: &serde_json::Value,
    now: i64,
) -> bool {
    let Some(items) = crate::routes::sessions::parse_term_items(data) else {
        return false;
    };
    dir.replace(items, now);
    registry.reevaluate_claims(dir, now);
    true
}
