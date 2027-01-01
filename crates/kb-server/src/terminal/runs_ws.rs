//! The socket of a small terminal (RUNS): `GET /api/terms/{id}/runs/{run}/ws`.
//! The query, the frames and the close codes are the ones of the terminal socket
//! (`ws`), and so is the relay. What is typed goes straight to the program that
//! waits for it.
//!
//! Every check runs before the upgrade, in the order of `ws`: the tier (a
//! bodiless 404), the exact Origin, the caller class, `[terminal] exec`, the ids,
//! the query, the slot, the ticket (used up by any try, and only one minted for
//! this run counts), and then the runner is dialled.
//!
//! What the relay tells of a terminal is dropped here: a run is no session, so
//! nothing is put on the event bus and nothing counts as typed to the agent.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::rejection::QueryRejection;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::{Path, Query, State, WebSocketUpgrade};
use axum::http::{HeaderMap, Response, StatusCode};
use axum::response::IntoResponse;
use axum::Extension;

use super::deflate::Deflating;
use super::gate::{
    caller_class_verdict, check_origin, disabled, Problem, ERR_TERMINAL_ORIGIN_REFUSED,
};
use super::runner_client::UnixRunner;
use super::runs::MAX_RUN_SOCKETS;
use super::runs_routes::{switched_on, ticket_key};
use super::ticket::{consume_ticket, TicketFor};
use super::ws::{
    parse_resume, reserve_slot, run_relay, socket_cap, stream_refused, ticket_forbidden, BusyRetry,
    JoinRetry, RelayTimers, WsQuery,
};
use crate::middleware::Identity;
use crate::routes::terms::{bad_request, no_store};
use crate::state::KbHandles;

/// `GET /api/terms/{id}/runs/{run}/ws?ticket=`.
pub(crate) async fn upgrade(
    State(state): State<Arc<KbHandles>>,
    Path((id, run)): Path<(String, String)>,
    q: Result<Query<WsQuery>, QueryRejection>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response<Body> {
    let terminal = state.config.read().await.terminal.clone();
    if !terminal.enabled() {
        return disabled();
    }
    if check_origin(&headers, &state.origin).is_err() {
        return Problem::response(
            ERR_TERMINAL_ORIGIN_REFUSED,
            StatusCode::FORBIDDEN,
            "Forbidden",
            "terminal routes require an exact parent or same-host Origin".to_string(),
        );
    }
    if let Err(refusal) = caller_class_verdict(identity.source, terminal.refuse_token_callers()) {
        return Problem::refusal(refusal);
    }
    if let Err(e) = switched_on(&state, &[&id, &run]).await {
        return e;
    }
    let Query(q) = match q {
        Ok(q) => q,
        Err(_) => return bad_request("the socket needs a `ticket`"),
    };
    let resume = match parse_resume(&q) {
        Ok(resume) => resume,
        Err(detail) => return bad_request(detail),
    };
    let ws = match ws {
        Ok(ws) => ws,
        Err(rejection) => return no_store(rejection.into_response()),
    };
    // The slot first: a full house uses up no ticket.
    let Some(slot) = reserve_slot(&state.terminals.run_sockets, MAX_RUN_SOCKETS) else {
        return socket_cap();
    };
    let key = ticket_key(&id, &run);
    if !consume_ticket(&state, TicketFor::Run, &q.ticket, &key, &identity.user) {
        return ticket_forbidden();
    }
    let runner = Arc::new(UnixRunner::new(
        terminal.resolved_runner_socket(),
        Duration::from_secs(terminal.runner_timeout_secs()),
    ));
    let first = match runner.open_run_stream(&id, &run, &resume).await {
        Ok(stream) => stream,
        Err(e) => return stream_refused(e),
    };
    // Before the upgrade: a socket that comes after the shutdown closes at once.
    let shutdown = state.shutdown.subscribe();
    let upstream = JoinRetry::new(
        first,
        Box::new(move || {
            let (runner, resume) = (runner.clone(), resume.clone());
            let (id, run) = (id.clone(), run.clone());
            Box::pin(async move { runner.open_run_stream(&id, &run, &resume).await })
        }),
        BusyRetry::default(),
    );
    let upstream = Deflating::new(upstream, q.deflate.as_deref() == Some("1"));
    ws.max_message_size(256 * 1024)
        .on_upgrade(move |socket| async move {
            run_relay(socket, upstream, shutdown, RelayTimers::default(), |_| {}).await;
            drop(slot);
        })
}
