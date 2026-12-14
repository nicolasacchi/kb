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
    // A malformed `Ok` shape must never wipe the directory: only a
    // parseable list (Some) triggers the success-only `replace`.
    if let Ok(crate::terminal::wire::RunnerReply::Ok { data }) = reply {
        if let Some(items) = crate::routes::sessions::parse_term_items(&data) {
            let now = chrono::Utc::now().timestamp();
            state.terminals.term_dir.replace(items, now);
            state
                .live_registry
                .reevaluate_claims(&state.terminals.term_dir, now);
        }
    }
    state
        .terminals
        .refresh_inflight
        .store(false, Ordering::SeqCst);
}
