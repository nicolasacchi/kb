//! The terminal WebSocket relay (`GET /api/terms/{id}/ws`, T12).
//!
//! kb-server is a thin, dumb, authenticated pipe between the browser
//! and the host-side runner/tap: it opens the upstream `stream` RPC
//! connection (see [`runner_client`](crate::terminal::runner_client))
//! BEFORE upgrading, then relays frames byte-for-byte. Server->browser
//! binary frames are the tap's raw frame bytes (8-byte BE offset
//! header + payload) — kb-server never re-chunks, re-orders, coalesces
//! or inspects the payload. Text frames are relayed verbatim, in
//! order, interleaved with binary frames (ordering is load-bearing).
//! A browser that asks with `deflate=1` gets the large binary frames
//! compressed, one by one ([`deflate`](crate::terminal::deflate)); any
//! other gets exactly the tap's bytes.
//!
//! # Handler-side gate
//!
//! The WS upgrade is a `GET`, so `origin_allowlist` (which skips
//! non-state-changing methods) checks nothing. Every check below runs
//! BEFORE `ws.on_upgrade(...)` and fails with a plain HTTP response,
//! in this order:
//! enabled (bodiless 404 for ANY request, malformed or not: the query
//! and upgrade extractors run as `Result`s so their rejections cannot
//! pre-empt it) -> id shape (400) -> exact Origin via
//! [`check_origin`](crate::terminal::gate::check_origin) (absent fails
//! closed; the loopback bypass does NOT apply — agents run on
//! loopback) -> caller class (403) -> a missing/invalid query or a
//! non-upgrade request (the extractors' own 4xx) ->
//! `from`/`epoch`/`mseq`/`history`/`profile` parse (400) -> socket
//! cap (reserve/release, 503) -> ticket consume (single-use, bound to
//! `{id}` + the caller's [`Identity`], 403) -> open the upstream
//! stream (404 no such terminal, 502 runner error) -> upgrade.
//! Neither a cap rejection nor a malformed `from` burns the ticket
//! (both run before the consume). A stream-open failure does consume
//! it: auth runs before any upstream dial, so an unauthenticated
//! probe cannot open runner streams.
//!
//! The ticket rides in the query string (browsers cannot set headers on
//! a WS handshake). It is consumed at the upgrade (replayed or logged
//! copies are dead), and this module never logs it or the raw URI.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message};
use axum::{
    body::Bytes,
    extract::{
        rejection::QueryRejection, ws::rejection::WebSocketUpgradeRejection, Path, Query, State,
        WebSocketUpgrade,
    },
    http::{HeaderMap, StatusCode},
    response::Response,
    Extension,
};
use futures::{Sink, SinkExt, StreamExt};
use tokio::sync::{mpsc, watch};

use super::binding::is_valid_term_id;
use super::deflate::Deflating;
use super::events;
use super::gate::{
    caller_class_verdict, check_origin, disabled, Problem, ERR_TERMINAL_CONFLICT,
    ERR_TERMINAL_ORIGIN_REFUSED,
};
use super::grid_browser::watch_leaving;
use super::operator_input::Typed;
use super::runner_client::{StreamError, StreamItem, StreamResume, TermStream, UnixRunner};
use super::ticket::{consume_ticket, TicketFor};
use super::wire::StreamProfile;
use crate::middleware::Identity;
use crate::state::KbHandles;

/// Daemon-wide live terminal sockets. A const (not a config key) so
/// there is no docs-test burden; over the cap the upgrade refuses 503
/// before consuming the ticket (reserve/release).
///
/// Sized for several browser windows that each keep a few hidden
/// terminals connected. An idle socket costs well under 1 MiB. A stalled
/// one holds at most one full queue of tap frames (64 of 64 KiB, about
/// 4 MiB) until it drains or [`SLOW_CONSUMER_AFTER`] ends it, so all 48
/// stalled at once hold about 200 MiB.
pub(crate) const MAX_TERM_SOCKETS: usize = 48;

/// Default relay timers (builder decisions: named consts, production
/// values live here — never `#[cfg(test)]`, because integration tests
/// under `tests/` link the lib without cfg(test)).
pub(crate) const PING_EVERY: Duration = Duration::from_secs(25);
pub(crate) const IDLE_CLOSE_AFTER: Duration = Duration::from_secs(75);
/// How long ONE data frame may wait for the browser before the socket
/// closes 1013. Every delivered frame starts a new wait. A close in the
/// middle of the seed makes the browser start the whole seed again, so a
/// phone that loses its link for some seconds must be waited for.
pub(crate) const SLOW_CONSUMER_AFTER: Duration = Duration::from_secs(30);
/// How long the queue of browser frames towards the tap may stay full
/// before the socket closes. That leg is a local socket, so a queue that
/// does not move means the runner is stuck.
pub(crate) const TAP_STUCK_AFTER: Duration = Duration::from_secs(2);

/// Close codes used by the relay.
pub(crate) const CLOSE_RESTART: u16 = 1012;
pub(crate) const CLOSE_SLOW_CONSUMER: u16 = 1013;
pub(crate) const CLOSE_UPSTREAM: u16 = 1011;
pub(crate) const CLOSE_IDLE: u16 = 1001;
pub(crate) const CLOSE_NORMAL: u16 = 1000;

/// Join-retry policy for an upstream `error{busy}` (FXBUSY). The tap
/// defers a join that cannot reach a quiescent frame boundary within
/// its own wait (3 s by default, `KB_TAP_JOIN_WAIT_MS`), answers
/// `error{busy}` and closes; its contract is that the CLIENT retries.
/// The relay is that client: it re-opens the upstream stream (same
/// terminal, same `from`) up to `BUSY_JOIN_ATTEMPTS` opens in total,
/// waiting `BUSY_RETRY_BACKOFF` doubled per retry (150 ms, 300 ms,
/// 600 ms) between them, and never shows the browser a busy frame it
/// is still retrying. The wait is a DEADLINE fixed when the busy frame
/// is seen, so browser input that cancels `recv()` cannot postpone it.
/// When the budget is spent the last busy frame is forwarded and the
/// socket closes 1011 like any other upstream end.
///
/// Worst-case silence before a surfaced busy (the browser sees no
/// frame at all): `BUSY_JOIN_ATTEMPTS` tap waits (4 x 3 s = 12 s with
/// the tap default) plus the 1.05 s of backoff, about 13 s, plus the
/// runner round trip of each re-open.
pub(crate) const BUSY_JOIN_ATTEMPTS: u32 = 4;
pub(crate) const BUSY_RETRY_BACKOFF: Duration = Duration::from_millis(150);
/// Browser frames held while a join retry is re-opening (input and
/// resize sent before the first frame); beyond this they are dropped.
const BUSY_QUEUE_CAP: usize = 64;

/// Query parameters on the upgrade. All but `ticket` and `deflate`
/// stay `String`s so a parse failure is this handler's 400, never an
/// extractor rejection. `epoch` (the tap stream epoch the client's
/// `from` belongs to, from its last `hello`) and `mseq` (the newest
/// marker sequence it applied) only mean something next to `from`.
/// `history`, the most history lines the browser wants of a full join,
/// and `profile`, the most it can keep, always count: a resume may still
/// end in one.
/// `deflate=1` says the browser reads compressed frames; any other value
/// means it does not.
#[derive(Debug, serde::Deserialize)]
pub(crate) struct WsQuery {
    pub(super) ticket: String,
    from: Option<String>,
    epoch: Option<String>,
    mseq: Option<String>,
    history: Option<String>,
    profile: Option<String>,
    pub(super) deflate: Option<String>,
}

/// Longest `epoch` the relay forwards (the tap mints 32 hex characters).
const MAX_EPOCH_LEN: usize = 64;

/// Largest `mseq` the tap accepts (`Number.MAX_SAFE_INTEGER`): a larger
/// value would be a tap `bad-frame`, so it is refused here instead.
const MAX_MSEQ: u64 = 9_007_199_254_740_991;

/// Parse the resume coordinates, the wanted history and the profile off the
/// upgrade query. `Err` carries the 400 detail. `epoch` is 1..=64 ASCII
/// alphanumerics / `-` / `_`; `mseq` is a decimal `u64` at most
/// [`MAX_MSEQ`]. Both are validated even when `from` is absent (a malformed
/// value is a client bug worth surfacing), but only forwarded with a
/// `from`: without an offset the join is full and an epoch has nothing to
/// resume. `history` is a decimal line count (`u32`; the tap caps it at
/// what it keeps). `profile` is `phone` or `desktop`; the second is the
/// default and is not forwarded, so a desktop's request stays as it was.
pub(super) fn parse_resume(q: &WsQuery) -> Result<StreamResume, &'static str> {
    let from = match q.from.as_deref() {
        None => None,
        Some(raw) => Some(raw.parse::<u64>().map_err(|_| "invalid `from` offset")?),
    };
    let epoch = match q.epoch.as_deref() {
        None => None,
        Some(e)
            if !e.is_empty()
                && e.len() <= MAX_EPOCH_LEN
                && e.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') =>
        {
            Some(e.to_string())
        }
        Some(_) => return Err("invalid `epoch`"),
    };
    let mseq = match q.mseq.as_deref() {
        None => None,
        Some(raw) => match raw.parse::<u64>() {
            Ok(v) if v <= MAX_MSEQ => Some(v),
            _ => return Err("invalid `mseq`"),
        },
    };
    let history = match q.history.as_deref() {
        None => None,
        Some(raw) => Some(raw.parse::<u32>().map_err(|_| "invalid `history`")?),
    };
    let profile = match q.profile.as_deref() {
        None | Some("desktop") => None,
        Some("phone") => Some(StreamProfile::Phone),
        Some(_) => return Err("invalid `profile`"),
    };
    Ok(match from {
        Some(_) => StreamResume {
            from,
            epoch,
            mseq,
            history,
            profile,
        },
        None => StreamResume {
            history,
            profile,
            ..StreamResume::default()
        },
    })
}

/// Largest browser text frame the relay forwards; a longer one is dropped.
const MAX_BROWSER_TEXT: usize = 64 * 1024;

/// Relay timers (see `PING_EVERY` / `IDLE_CLOSE_AFTER` /
/// `SLOW_CONSUMER_AFTER` / `TAP_STUCK_AFTER`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RelayTimers {
    pub ping_every: Duration,
    pub idle_close_after: Duration,
    pub slow_consumer_after: Duration,
    pub tap_stuck_after: Duration,
}

impl Default for RelayTimers {
    fn default() -> Self {
        Self {
            ping_every: PING_EVERY,
            idle_close_after: IDLE_CLOSE_AFTER,
            slow_consumer_after: SLOW_CONSUMER_AFTER,
            tap_stuck_after: TAP_STUCK_AFTER,
        }
    }
}

/// One relay event (the testable core's callback). The production
/// handler passes a closure that emits `term.ended` / `term.state`;
/// unit tests count them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RelayEvent {
    Exit {
        code: Option<i32>,
    },
    SizeChanged {
        cols: u16,
        rows: u16,
    },
    /// DRAFTQ: the browser sent an `input` frame, and whether it held
    /// something that prints or an Enter (the frame is forwarded untouched
    /// and its bytes are never kept).
    OperatorInput(Typed),
}

/// The upstream stream trait the relay core speaks (so unit tests drive
/// it with an in-memory pair). Implemented for `TermStream` below.
pub(crate) trait Upstream: Send {
    /// The next item, or `None` at the end of the stream. Must be
    /// cancel-safe: the relay drops a pending `recv` whenever the browser
    /// sends something, and an item taken off the stream must not be lost
    /// with it. (`TermStream` awaits only its socket read and keeps every
    /// byte it read in fields; `JoinRetry` keeps its progress in fields.)
    fn recv<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = Option<StreamItem>> + Send + 'a>>;
    /// Write one browser item. The relay runs it to completion or ends
    /// the stream, never in between.
    fn send<'a>(
        &'a mut self,
        item: StreamItem,
    ) -> Pin<Box<dyn Future<Output = Result<(), StreamError>> + Send + 'a>>;
}

impl Upstream for TermStream {
    fn recv<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = Option<StreamItem>> + Send + 'a>> {
        Box::pin(TermStream::recv(self))
    }
    fn send<'a>(
        &'a mut self,
        item: StreamItem,
    ) -> Pin<Box<dyn Future<Output = Result<(), StreamError>> + Send + 'a>> {
        Box::pin(TermStream::send(self, item))
    }
}

/// The one 403 body for every ticket failure (no oracle: unknown,
/// wrong session, wrong identity, expired, replayed are identical).
pub(super) fn ticket_forbidden() -> Response<axum::body::Body> {
    Problem::response(
        "urn:kb:errors:terminal-ticket-invalid",
        StatusCode::FORBIDDEN,
        "Forbidden",
        "invalid terminal ticket".to_string(),
    )
}

/// The answer for an upstream that did not open.
pub(super) fn stream_refused(e: StreamError) -> Response<axum::body::Body> {
    match e {
        StreamError::NotFound => Problem::response(
            "urn:kb:errors:terminal-not-found",
            StatusCode::NOT_FOUND,
            "Not Found",
            e.message().to_string(),
        ),
        StreamError::Unavailable => {
            // Spec 1.6: runner unreachable -> 502 (problem+json).
            // (The REST ops keep their urn to 503; this is the
            // stream-open arm only.)
            Problem::response(
                "urn:kb:errors:terminal-runner-unavailable",
                StatusCode::BAD_GATEWAY,
                "Bad Gateway",
                "runner unavailable".to_string(),
            )
        }
        StreamError::TooManyViewers => {
            // The runner's per-session viewer cap: its own refusal (409
            // conflict, the REST mapping of `too-many-viewers`), not a
            // generic bad reply.
            Problem::response(
                ERR_TERMINAL_CONFLICT,
                StatusCode::CONFLICT,
                "Conflict",
                e.message().to_string(),
            )
        }
        StreamError::BadReply => Problem::response(
            "urn:kb:errors:terminal-bad-reply",
            StatusCode::BAD_GATEWAY,
            "Bad Gateway",
            "bad runner reply".to_string(),
        ),
    }
}

/// The one 503 body for the socket cap.
pub(super) fn socket_cap() -> Response<axum::body::Body> {
    Problem::response(
        "urn:kb:errors:terminal-too-many-sockets",
        StatusCode::SERVICE_UNAVAILABLE,
        "Service Unavailable",
        "too many terminal sockets".to_string(),
    )
}

/// The upgrade handler. Checks run in the documented order; the
/// shutdown watch is subscribed BEFORE `on_upgrade` so a socket
/// upgraded after shutdown closes immediately with 1012.
pub(crate) async fn upgrade(
    State(state): State<std::sync::Arc<KbHandles>>,
    Path(id): Path<String>,
    q: Result<Query<WsQuery>, QueryRejection>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response<axum::body::Body> {
    // 1. Enabled FIRST — bodiless 404 (same fn the REST gate uses), so a
    // disabled tier answers every request identically: no extractor
    // rejection or id-shape 400 may reveal it.
    let terminal = state.config.read().await.terminal.clone();
    if !terminal.enabled() {
        return disabled();
    }
    // 0. Id shape (before any state lookup past the enabled check).
    if !is_valid_term_id(&id) {
        return Problem::response(
            "urn:kb:errors:bad-request",
            StatusCode::BAD_REQUEST,
            "Bad Request",
            "invalid terminal id".to_string(),
        );
    }
    {
        // 2. Origin — exact parent origin or same-host (T11's check;
        // absent fails closed). Do NOT reuse `origin_allowed`.
        if check_origin(&headers, &state.origin).is_err() {
            return Problem::response(
                ERR_TERMINAL_ORIGIN_REFUSED,
                StatusCode::FORBIDDEN,
                "Forbidden",
                "terminal routes require an exact parent or same-host Origin".to_string(),
            );
        }
        // 2b. Caller class — refused like on REST (the ticket alone is
        // not the gate).
        if let Err(refusal) = caller_class_verdict(identity.source, terminal.refuse_token_callers())
        {
            return Problem::refusal(refusal);
        }
    }
    // 2c. Query / upgrade extractor rejections, after the gate checks
    // and before any cap reserve or ticket consume.
    let Query(q) = match q {
        Ok(q) => q,
        Err(rejection) => return axum::response::IntoResponse::into_response(rejection),
    };
    let ws = match ws {
        Ok(ws) => ws,
        Err(rejection) => return axum::response::IntoResponse::into_response(rejection),
    };
    // 5. `from` / `epoch` / `mseq` / `history` / `profile` parse (before the
    // ticket + cap steps so a malformed value never burns a single-use
    // ticket nor holds a socket slot).
    let resume = match parse_resume(&q) {
        Ok(r) => r,
        Err(detail) => {
            return Problem::response(
                "urn:kb:errors:bad-request",
                StatusCode::BAD_REQUEST,
                "Bad Request",
                detail.to_string(),
            );
        }
    };
    // Socket cap reserve FIRST, then the ticket consume: a cap
    // rejection must not consume the ticket, and any later failure
    // releases the reservation (the guard is dropped when the socket
    // closes).
    let guard = match reserve_slot(&state.terminals.sockets, MAX_TERM_SOCKETS) {
        Some(g) => g,
        None => return socket_cap(),
    };
    let browser = state.terminals.tickets.browser(&q.ticket);
    if !consume_ticket(&state, TicketFor::Terminal, &q.ticket, &id, &identity.user) {
        return ticket_forbidden();
    }
    // Open the upstream stream BEFORE upgrading.
    let terminal = state.config.read().await.terminal.clone();
    let runner = UnixRunner::new(
        terminal.resolved_runner_socket(),
        Duration::from_secs(terminal.runner_timeout_secs()),
    );
    let upstream = match runner.open_stream(&id, &resume).await {
        Ok(stream) => stream,
        Err(e) => return stream_refused(e),
    };
    // Subscribe to shutdown BEFORE the upgrade so a socket upgraded
    // after shutdown is closed at once with 1012 (watch::wait_for
    // resolves immediately when the flag is already true).
    let shutdown = state.shutdown.subscribe();
    let state2 = state.clone();
    let id2 = id.clone();
    let id3 = id2.clone();
    let reopen_runner = std::sync::Arc::new(runner);
    let reopen_id = id.clone();
    let upstream = JoinRetry::new(
        upstream,
        Box::new(move || {
            let runner = reopen_runner.clone();
            let id = reopen_id.clone();
            let resume = resume.clone();
            Box::pin(async move { runner.open_stream(&id, &resume).await })
        }),
        BusyRetry::default(),
    );
    let upstream = Deflating::new(upstream, q.deflate.as_deref() == Some("1"));
    let upgraded = ws
        .max_message_size(256 * 1024)
        .on_upgrade(move |socket| async move {
            let here = browser
                .as_deref()
                .map(|b| state.terminals.grid_browsers.join(&id2, b));
            run_relay(
                socket,
                upstream,
                shutdown,
                RelayTimers::default(),
                move |event: RelayEvent| {
                    on_relay_event(&state2, &id3, event);
                },
            )
            .await;
            tracing::info!(term = %id2, "terminal ws closed");
            drop(guard);
            drop(here);
            if let Some(browser) = browser {
                watch_leaving(&state, id2, browser);
            }
        });
    tracing::info!(term = %id, "terminal ws upgraded");
    upgraded
}

/// The relay's event callback: `exit` emits `term.ended` (once) and
/// `sizechanged` emits `term.state` (live). All other frames are
/// silent — `term.*` never fires per data frame.
pub(crate) fn on_relay_event(state: &KbHandles, id: &str, event: RelayEvent) {
    match event {
        RelayEvent::Exit { code } => {
            state.terminals.operator_input.forget(id);
            events::emit_ended(state, id, code);
        }
        RelayEvent::SizeChanged { cols, rows } => {
            events::emit_state(state, id, true, Some(cols), Some(rows), None);
        }
        RelayEvent::OperatorInput(what) => super::operator_input::note(state, id, what),
    }
}

/// Reserve one socket slot, or `None` when `most` are taken. The returned
/// guard releases on drop.
pub(super) fn reserve_slot(
    counter: &std::sync::Arc<AtomicUsize>,
    most: usize,
) -> Option<SlotGuard> {
    let mut current = counter.load(Ordering::SeqCst);
    loop {
        if current >= most {
            return None;
        }
        match counter.compare_exchange_weak(
            current,
            current + 1,
            Ordering::SeqCst,
            Ordering::SeqCst,
        ) {
            Ok(_) => {
                return Some(SlotGuard {
                    counter: std::sync::Arc::clone(counter),
                })
            }
            Err(next) => current = next,
        }
    }
}

/// RAII socket-slot guard: the increment is undone on drop.
pub(super) struct SlotGuard {
    counter: std::sync::Arc<AtomicUsize>,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Retry policy for [`JoinRetry`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BusyRetry {
    /// Total opens allowed (the first one included).
    pub attempts: u32,
    /// Sleep before the first retry; doubles for each later one.
    pub backoff: Duration,
}

impl Default for BusyRetry {
    fn default() -> Self {
        Self {
            attempts: BUSY_JOIN_ATTEMPTS,
            backoff: BUSY_RETRY_BACKOFF,
        }
    }
}

/// A re-open in flight.
type OpenFuture<U> = Pin<Box<dyn Future<Output = Result<U, StreamError>> + Send>>;

/// Re-opens the upstream stream for the same terminal and offset.
pub(crate) type Reopen<U> =
    Box<dyn Fn() -> Pin<Box<dyn Future<Output = Result<U, StreamError>> + Send>> + Send>;

/// The error frame's discriminator, parsed without touching anything
/// else in the text frame.
#[derive(serde::Deserialize)]
struct ErrFrame {
    t: Option<String>,
    code: Option<String>,
}

/// True for an `error` frame with exactly this `code`.
fn is_error_frame(text: &str, code: &str) -> bool {
    // Cheap reject: only a frame that names the code can match.
    if !text.contains(code) {
        return false;
    }
    match serde_json::from_str::<ErrFrame>(text) {
        Ok(f) => f.t.as_deref() == Some("error") && f.code.as_deref() == Some(code),
        Err(_) => false,
    }
}

fn is_busy_frame(text: &str) -> bool {
    is_error_frame(text, "busy")
}

/// The tap dropped this viewer because it lagged too far. Nothing more
/// will arrive on this stream, and the tap may leave it open.
fn is_too_far_behind_frame(text: &str) -> bool {
    is_error_frame(text, "too-far-behind")
}

/// True for the frames the tap writes once a join has been accepted:
/// `hello` (first frame of every join) and `seed`. After one of them
/// the tap cannot answer that join with `busy`.
fn completes_join(text: &str) -> bool {
    if !text.contains("hello") && !text.contains("seed") {
        return false;
    }
    match serde_json::from_str::<ErrFrame>(text) {
        Ok(f) => matches!(f.t.as_deref(), Some("hello") | Some("seed")),
        Err(_) => false,
    }
}

/// An [`Upstream`] that retries a join the tap deferred with
/// `error{busy}`.
///
/// The tap sends that frame (then closes) only from its join path,
/// before it has written anything of the join itself: `hello` is the
/// first frame the join writes (full join and resume alike), and the
/// join writes it synchronously with the rest (profile, imagedefs,
/// `seed`, seed bytes). So a busy is retryable exactly until the first
/// `hello`, `seed` or binary frame of the join has been handed to the
/// relay (the stream is then live, even when the seed is empty and no
/// binary frame ever follows). Before that point a busy frame is
/// swallowed and the stream is re-opened (fresh viewer, same `from`);
/// the browser sees only the retried stream's frames. After it every
/// item, a busy frame included, passes through untouched (a busy there
/// can only answer a browser-sent resume request, and the relay never
/// rewrites those).
///
/// Text frames that precede the busy frame on the same attempt are
/// forwarded as they arrive; on the tap that is at most an
/// `offset-ahead` notice for a resume (`?from=`) request, which a
/// retry can therefore repeat.
///
/// Browser items. While the busy frame is held (the old stream is
/// dead) items are queued, at most `BUSY_QUEUE_CAP` (64): the first 64
/// are kept in order and replayed onto the new stream, an item past
/// the cap is dropped (and `send` still answers `Ok`, so a flood never
/// ends the relay). Items that the old stream ACCEPTED before its busy
/// frame arrived (mid-join, not yet live) are NOT replayed: they are
/// lost with the busy close. That is harmless by construction, the tap
/// drops a joining viewer's input anyway, and a client resizes and
/// types again once the join lands. Only an item whose write to the
/// old stream FAILED mid-join is queued for the replay.
///
/// `recv` is cancel-safe in the way the relay needs (it sits in a
/// `select!` beside the browser queue, so a browser frame drops the
/// pending `recv` future): the busy frame, the `retry_at` deadline, the
/// IN-FLIGHT re-open future (`opening`) and the replay position (the
/// front of `queued`; an item leaves the queue only once its send has
/// completed) are all kept in fields. A dropped `recv` therefore resumes
/// the retry on the next call: it neither restarts the backoff, nor
/// restarts the re-open, nor loses or repeats a queued item. Items sent
/// while the replay runs join the back of the same queue, so order is
/// preserved. Delivery onto the new stream is AT-LEAST-ONCE: a replayed
/// send is cancelled and resumed at item granularity (an item leaves the
/// queue only after its send completed), so an item whose write had
/// already reached the stream when its send was cancelled is sent again.
/// The envelopes are small writes onto a local socket, and the tap drops
/// a joining viewer's input anyway.
///
/// A re-open the runner refuses with `too-many-viewers` is retried, not
/// failed: the old stream's viewer slot is released on the runner only when
/// its splice has ended (after the hidden client is closed), so a re-open
/// at the per-session cap can lose that race to the very stream it
/// replaces. Each refused attempt consumes one of the `attempts` and
/// backs off like any other, so the budget is unchanged; when it is spent
/// the held busy frame is surfaced as before. Any other re-open failure
/// still ends the retry at once.
pub(crate) struct JoinRetry<U: Upstream> {
    current: U,
    reopen: Reopen<U>,
    policy: BusyRetry,
    /// Opens made so far (the first one counts).
    opens: u32,
    /// True once a binary frame was delivered: the join completed.
    live: bool,
    /// A busy frame was seen and the re-open has not completed yet.
    /// While set, `send` queues instead of writing to the dead stream.
    held_busy: Option<String>,
    /// When the pending re-open may run; set once, when the busy frame
    /// is held, so a cancelled `recv` never restarts the wait.
    retry_at: Option<tokio::time::Instant>,
    queued: std::collections::VecDeque<StreamItem>,
    /// The re-open in flight (kept across a cancelled `recv`).
    opening: Option<OpenFuture<U>>,
    /// The re-open completed and `current` is the fresh stream; the
    /// queued items are being replayed onto it.
    reopened: bool,
    /// The last item has been handed out: `recv` now ends the stream.
    finished: bool,
}

impl<U: Upstream> JoinRetry<U> {
    pub(crate) fn new(current: U, reopen: Reopen<U>, policy: BusyRetry) -> Self {
        Self {
            current,
            reopen,
            policy,
            opens: 1,
            live: false,
            held_busy: None,
            retry_at: None,
            queued: std::collections::VecDeque::new(),
            opening: None,
            reopened: false,
            finished: false,
        }
    }

    /// Hold a busy frame and fix the instant its re-open may run:
    /// `backoff` doubled per retry already made.
    fn hold_busy(&mut self, text: String) {
        self.schedule_retry();
        self.held_busy = Some(text);
    }

    /// Fix the instant the next open may run: `backoff` doubled per
    /// attempt already made.
    fn schedule_retry(&mut self) {
        let shift = self.opens.saturating_sub(1).min(16);
        self.retry_at =
            Some(tokio::time::Instant::now() + self.policy.backoff.saturating_mul(1u32 << shift));
    }

    fn queue(&mut self, item: StreamItem) {
        if self.queued.len() < BUSY_QUEUE_CAP {
            self.queued.push_back(item);
        }
    }

    /// Run the pending retry: back off, re-open, replay queued items.
    /// `Ok(())` means `current` is the fresh stream; `Err(())` means
    /// the budget or the runner is gone and the held busy frame must
    /// be surfaced. Cancel-safe at every await: all progress lives in
    /// `self` (see the type docs).
    async fn retry_open(&mut self) -> Result<(), ()> {
        if !self.reopened {
            loop {
                if self.opening.is_none() {
                    if self.opens >= self.policy.attempts {
                        return Err(());
                    }
                    if let Some(at) = self.retry_at {
                        tokio::time::sleep_until(at).await;
                    }
                    self.opening = Some((self.reopen)());
                }
                let opened = match self.opening.as_mut() {
                    Some(fut) => fut.await,
                    None => return Err(()),
                };
                self.opening = None;
                match opened {
                    Ok(fresh) => {
                        self.current = fresh;
                        self.opens += 1;
                        self.reopened = true;
                        break;
                    }
                    // The runner's viewer cap: the slot of the stream being
                    // replaced may not be free yet. Count the attempt and
                    // schedule the next one (all state is in fields, so a
                    // cancelled `recv` resumes exactly here).
                    Err(StreamError::TooManyViewers) => {
                        self.opens += 1;
                        self.schedule_retry();
                    }
                    Err(_) => return Err(()),
                }
            }
        }
        // `held_busy` stays set through the replay so `send` keeps
        // queueing behind the replayed items (order).
        while let Some(item) = self.queued.front().cloned() {
            if self.current.send(item).await.is_err() {
                self.queued.clear();
                break;
            }
            self.queued.pop_front();
        }
        self.reopened = false;
        self.held_busy = None;
        self.retry_at = None;
        Ok(())
    }
}

impl<U: Upstream> Upstream for JoinRetry<U> {
    fn recv<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = Option<StreamItem>> + Send + 'a>> {
        Box::pin(async move {
            loop {
                if self.finished {
                    return None;
                }
                if self.held_busy.is_some() {
                    if self.retry_open().await.is_err() {
                        // Spent (or the runner is gone): surface the
                        // busy frame once, then end the stream.
                        self.finished = true;
                        return self.held_busy.take().map(StreamItem::Text);
                    }
                    continue;
                }
                match self.current.recv().await {
                    Some(StreamItem::Binary(bytes)) => {
                        self.live = true;
                        return Some(StreamItem::Binary(bytes));
                    }
                    Some(StreamItem::Text(text)) if !self.live && is_busy_frame(&text) => {
                        self.hold_busy(text);
                    }
                    Some(StreamItem::Text(text)) => {
                        if !self.live && completes_join(&text) {
                            self.live = true;
                        }
                        return Some(StreamItem::Text(text));
                    }
                    other => return other,
                }
            }
        })
    }

    fn send<'a>(
        &'a mut self,
        item: StreamItem,
    ) -> Pin<Box<dyn Future<Output = Result<(), StreamError>> + Send + 'a>> {
        Box::pin(async move {
            if self.held_busy.is_some() {
                self.queue(item);
                return Ok(());
            }
            if self.live {
                return self.current.send(item).await;
            }
            // Mid-join: a write that races the tap's busy close must not
            // end the relay before `recv` has seen the busy frame (a real
            // dead stream surfaces there as an EOF instead). Keep the
            // item for a replay onto a re-opened stream.
            if self.current.send(item.clone()).await.is_err() {
                self.queue(item);
            }
            Ok(())
        })
    }
}

/// The testable relay core: two tasks per socket (reader + biased
/// writer loop) over a generic sink/stream of axum `Message`s, so unit
/// tests drive it with an in-memory pair.
///
/// A stalled browser holds up only its own output. The reader keeps the
/// one item it could not queue and goes on forwarding input; the writer
/// goes on reading the browser and watching for a shutdown while a frame
/// is on its way out. So a Ctrl-C typed during a stall reaches the
/// terminal at once.
///
/// Close codes: shutdown -> 1012 `service restart`; slow consumer (one
/// data frame undelivered for `slow_consumer_after`, or a viewer the tap
/// dropped as `too-far-behind`) -> 1013 `slow consumer`; upstream
/// EOF/error -> 1011 `upstream closed`, unless an `exit` frame was the
/// last item (flushed, then 1000); idle (no sign of life from the
/// browser for `idle_close_after`) -> 1001.
pub(crate) async fn run_relay<S, U, F>(
    sink_stream: S,
    upstream: U,
    shutdown: watch::Receiver<bool>,
    timers: RelayTimers,
    on_event: F,
) where
    S: SinkExt<Message> + StreamExt<Item = Result<Message, axum::Error>> + Unpin + Send + 'static,
    U: Upstream + 'static,
    F: Fn(RelayEvent) + Send + 'static,
    <S as Sink<Message>>::Error: std::fmt::Debug,
{
    let (mut sink, mut stream) = sink_stream.split();
    let (upstream_tx, mut upstream_rx) = mpsc::channel::<StreamItem>(64);
    let (browser_tx, mut browser_rx) = mpsc::channel::<StreamItem>(64);
    let mut reader = tokio::spawn(async move {
        let mut up = upstream;
        // The one item the full queue had no room for. While it is held
        // nothing more is read from the tap: that is the back pressure,
        // and it needs no deadline here (the writer has one).
        //
        // Every branch may be dropped when another wins: the held item
        // lives outside `reserve()`, `Upstream::recv` is cancel-safe by
        // contract, and a dropped channel `recv()` has taken nothing.
        let mut held: Option<StreamItem> = None;
        loop {
            tokio::select! {
                room = upstream_tx.reserve(), if held.is_some() => {
                    let Ok(room) = room else { return };
                    if let Some(item) = held.take() {
                        room.send(item);
                    }
                }
                // The block keeps `recv()` from being called at all while
                // the branch is off (`select!` still builds its future).
                item = async { up.recv().await }, if held.is_none() => {
                    let Some(item) = item else { return };
                    match upstream_tx.try_send(item) {
                        Ok(()) => {}
                        Err(mpsc::error::TrySendError::Full(item)) => held = Some(item),
                        Err(mpsc::error::TrySendError::Closed(_)) => return,
                    }
                }
                item = browser_rx.recv() => {
                    let Some(item) = item else { return };
                    if up.send(item).await.is_err() {
                        break;
                    }
                }
            }
        }
        // The runner is gone, but the held item (it may be the `exit`
        // frame) was already read, so it is still delivered. The input
        // queue goes first: nobody drains it any more.
        drop(browser_rx);
        if let Some(item) = held {
            let _ = upstream_tx.send(item).await;
        }
    });

    let on_event = std::sync::Arc::new(on_event);
    let mut shutdown = shutdown;
    let mut last_seen = tokio::time::Instant::now();
    let mut ping = tokio::time::interval(timers.ping_every);
    // No ping goes out while output is queued. The default would send all
    // the missed ones in a row afterwards, each waiting up to 500 ms on a
    // slow link with input and shutdown unread.
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut exit_seen: Option<Option<i32>> = None;
    // Discard the first immediate tick (it would fire before any
    // browser frame could have arrived).
    ping.tick().await;

    // A paste of the browser that is still open: it may come in several frames.
    let mut pasting = false;
    loop {
        tokio::select! {
            biased;
            // (a) shutdown watch FIRST: close 1012 and return.
            _ = shutdown_fired(&mut shutdown) => {
                send_close(&mut sink, CLOSE_RESTART, "service restart").await;
                break;
            }
            // (b) browser -> upstream, verbatim. Every frame, Pong and
            // Ping included, refreshes last-seen.
            frame = next_browser_frame(&mut stream, &browser_tx, timers.tap_stuck_after) => {
                let Some((room, frame)) = frame else { break };
                last_seen = tokio::time::Instant::now();
                queue_browser_frame(room, frame, &mut pasting, &*on_event);
            }
            // (c) mpsc -> sink (upstream items verbatim, in order).
            // A data/text frame is handed to the sink or the socket is
            // closed: a stalled browser (no room for the frame within
            // `slow_consumer_after`) is closed 1013, never skipped (a
            // dropped binary frame breaks the byte-for-byte contract
            // and a dropped text frame cannot be detected at all). Only
            // the keep-alive Ping below is best-effort.
            item = upstream_rx.recv() => {
                let Some(item) = item else {
                    // Upstream EOF/error: 1011, unless an exit frame was
                    // already flushed (then close 1000).
                    let code = exit_seen.take().map(|_| CLOSE_NORMAL).unwrap_or(CLOSE_UPSTREAM);
                    let reason = if code == CLOSE_NORMAL { "normal" } else { "upstream closed" };
                    let _ = tokio::time::timeout(Duration::from_millis(500),
                        sink.send(Message::Close(Some(CloseFrame {
                            code,
                            reason: reason.into(),
                        })))).await;
                    break;
                };
                let mut too_far_behind = false;
                let msg = match item {
                    StreamItem::Text(text) => {
                        too_far_behind = is_too_far_behind_frame(&text);
                        if let Some(e) = parse_exit(&text) {
                            exit_seen = Some(e);
                            (on_event)(RelayEvent::Exit { code: e });
                        }
                        if let Some((cols, rows)) = parse_sizechanged(&text) {
                            (on_event)(RelayEvent::SizeChanged { cols, rows });
                        }
                        Message::Text(text.into())
                    }
                    StreamItem::Binary(bytes) => Message::Binary(bytes.into()),
                };
                // The send stays pinned across the loop and is dropped
                // only to close. A frame dropped half way stays buffered
                // in the sink ahead of the Close, so the browser still
                // gets a gapless prefix. The other two branches are
                // cancel-safe (see their functions).
                let mut waited = false;
                let handoff = {
                    let send = tokio::time::timeout(timers.slow_consumer_after, sink.send(msg));
                    tokio::pin!(send);
                    loop {
                        tokio::select! {
                            biased;
                            _ = shutdown_fired(&mut shutdown) => break Handoff::Shutdown,
                            sent = &mut send => break match sent {
                                Ok(Ok(())) => Handoff::Delivered,
                                Ok(Err(_)) => Handoff::Ended,
                                Err(_) => Handoff::Stalled,
                            },
                            // Polled only when the frame had to wait.
                            frame = async {
                                waited = true;
                                next_browser_frame(&mut stream, &browser_tx, timers.tap_stuck_after)
                                    .await
                            } => {
                                let Some((room, frame)) = frame else { break Handoff::Ended };
                                last_seen = tokio::time::Instant::now();
                                queue_browser_frame(room, frame, &mut pasting, &*on_event);
                            }
                        }
                    }
                };
                match handoff {
                    Handoff::Delivered => {
                        // A frame that waited for room and then went out
                        // means the browser took bytes. No ping goes out
                        // while the queue is never empty, so without this
                        // a long seed on a slow link would end as idle.
                        if waited {
                            last_seen = tokio::time::Instant::now();
                        }
                        // The browser learned why; the close is what makes
                        // it rejoin instead of showing a frozen screen.
                        if too_far_behind {
                            send_close(&mut sink, CLOSE_SLOW_CONSUMER, "slow consumer").await;
                            break;
                        }
                    }
                    Handoff::Ended => break,
                    // Nothing after this frame may be sent.
                    Handoff::Stalled => {
                        send_close(&mut sink, CLOSE_SLOW_CONSUMER, "slow consumer").await;
                        break;
                    }
                    Handoff::Shutdown => {
                        send_close(&mut sink, CLOSE_RESTART, "service restart").await;
                        break;
                    }
                }
            }
            // (d) ping + idle close. The idle close is 1001 (going
            // away): the browser is silent, not finished.
            _ = ping.tick() => {
                if last_seen.elapsed() >= timers.idle_close_after {
                    let _ = tokio::time::timeout(Duration::from_millis(500),
                        sink.send(Message::Close(Some(CloseFrame {
                            code: CLOSE_IDLE,
                            reason: "idle".into(),
                        })))).await;
                    break;
                }
                let _ = tokio::time::timeout(Duration::from_millis(500),
                    sink.send(Message::Ping(Bytes::new()))).await;
            }
        }
    }
    // Browser close/shutdown: drop the upstream (the runner tears down
    // this viewer's tap connection) and let the reader task end.
    drop(browser_tx);
    drop(upstream_rx);
    if tokio::time::timeout(Duration::from_millis(200), &mut reader)
        .await
        .is_err()
    {
        // Stuck writing to a runner that does not read: without this the
        // upstream (and its viewer slot) would outlive the socket.
        reader.abort();
    }
}

/// How the hand-over of one data frame to the browser ended.
enum Handoff {
    Delivered,
    /// Not delivered within `slow_consumer_after`.
    Stalled,
    /// The browser left, or the queue towards the tap is stuck.
    Ended,
    Shutdown,
}

/// Resolves once the daemon shuts down (or already has), or its sender is
/// gone. Cancel-safe, as `changed()` is. The `watch::Ref` is dropped
/// before the await, so the relay's future stays `Send`.
pub(super) async fn shutdown_fired(shutdown: &mut watch::Receiver<bool>) {
    let already = *shutdown.borrow();
    if !already {
        let _ = shutdown.changed().await;
    }
}

/// The next browser frame, with its place in the queue towards the tap.
/// `None` ends the relay: the browser left, or that queue stayed full for
/// `stuck_after`. The place itself is `None` once the reader has ended;
/// the browser is still read then, so the frames already queued for it go
/// out before the close.
///
/// The place is reserved BEFORE the frame is read. That makes a dropped
/// call harmless (a frame is taken only by the poll that returns it, and
/// a dropped reservation frees its place), and a burst of keys longer than
/// the queue waits in the socket instead of being lost.
async fn next_browser_frame<'q, St>(
    stream: &mut St,
    to_tap: &'q mpsc::Sender<StreamItem>,
    stuck_after: Duration,
) -> Option<(Option<mpsc::Permit<'q, StreamItem>>, Message)>
where
    St: futures::Stream<Item = Result<Message, axum::Error>> + Unpin,
{
    let room = match tokio::time::timeout(stuck_after, to_tap.reserve()).await {
        Ok(room) => room.ok(),
        Err(_) => return None,
    };
    match stream.next().await {
        None | Some(Err(_)) | Some(Ok(Message::Close(_))) => None,
        Some(Ok(frame)) => Some((room, frame)),
    }
}

/// Queue one browser frame for the tap, verbatim. Ping and Pong end here,
/// and an oversize text frame is dropped.
fn queue_browser_frame<F: Fn(RelayEvent)>(
    room: Option<mpsc::Permit<'_, StreamItem>>,
    frame: Message,
    pasting: &mut bool,
    on_event: &F,
) {
    let item = match frame {
        Message::Binary(bytes) => StreamItem::Binary(bytes.to_vec()),
        Message::Text(text) if text.len() <= MAX_BROWSER_TEXT => {
            if let Some(what) = typed_in(&text, pasting) {
                on_event(RelayEvent::OperatorInput(what));
            }
            StreamItem::Text(text.to_string())
        }
        _ => return,
    };
    if let Some(room) = room {
        room.send(item);
    }
}

/// Send one close frame, bounded so a silent peer cannot stall the
/// relay's teardown.
pub(super) async fn send_close<S>(
    sink: &mut S,
    code: axum::extract::ws::CloseCode,
    reason: &'static str,
) where
    S: SinkExt<Message> + Unpin,
    <S as Sink<Message>>::Error: std::fmt::Debug,
{
    let _ = tokio::time::timeout(
        Duration::from_millis(500),
        sink.send(Message::Close(Some(CloseFrame {
            code,
            reason: reason.into(),
        }))),
    )
    .await;
}

// -- exit / sizechanged sniffing (a COPY is parsed; the original is
// -- always forwarded untouched) ------------------------------------

/// DRAFTQ: what a browser text frame whose `t` is `input` (the keystroke
/// frame) leaves in the input line; `None` for any other frame. The `data` is
/// sorted ([`Typed::of_part`]) and dropped; `pasting` is the state of a paste
/// that comes in several frames.
fn typed_in(text: &str, pasting: &mut bool) -> Option<Typed> {
    #[derive(serde::Deserialize)]
    struct Frame<'a> {
        #[serde(borrow)]
        t: Option<std::borrow::Cow<'a, str>>,
        #[serde(default)]
        data: serde_json::Value,
    }
    let frame = serde_json::from_str::<Frame<'_>>(text).ok()?;
    (frame.t.as_deref() == Some("input")).then(|| {
        frame
            .data
            .as_str()
            .map_or(Typed::Nothing, |data| Typed::of_part(data, pasting))
    })
}

fn parse_exit(text: &str) -> Option<Option<i32>> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    if v.get("t").and_then(|t| t.as_str()) != Some("exit") {
        return None;
    }
    // An out-of-range `code` skips the code (it does not wrap the
    // exit status the SPA displays).
    Some(
        v.get("code")
            .and_then(|c| c.as_i64())
            .and_then(|c| i32::try_from(c).ok()),
    )
}

fn parse_sizechanged(text: &str) -> Option<(u16, u16)> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    if v.get("t").and_then(|t| t.as_str()) != Some("sizechanged") {
        return None;
    }
    // An out-of-range dimension skips the event instead of wrapping
    // the grid the SPA draws (the frame is still forwarded).
    let cols = v
        .get("cols")
        .and_then(|c| c.as_u64())
        .and_then(|c| u16::try_from(c).ok())?;
    let rows = v
        .get("rows")
        .and_then(|c| c.as_u64())
        .and_then(|c| u16::try_from(c).ok())?;
    Some((cols, rows))
}

#[cfg(test)]
mod relay_tests {
    //! The relay core over an in-memory sink/stream pair. Tests of the
    //! long deadlines run the production timers under a paused clock; the
    //! others shrink the timers.

    use super::*;
    use futures::Stream;
    use std::task::{Context, Poll};

    /// An in-memory upstream: a canned queue of items; `send` records
    /// browser->upstream bytes. `recv_count` bounds the reader's pull
    /// rate (the backpressure pin: a relay that drains the queue
    /// instantly is not backpressuring anything).
    struct MemUpstream {
        items: std::collections::VecDeque<StreamItem>,
        sent: std::sync::Arc<std::sync::Mutex<Vec<StreamItem>>>,
        recv_count: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        block: bool,
        /// When set, every `send` pends this long (virtual time under a
        /// paused clock) BEFORE recording the item, so a send cancelled
        /// during the wait records nothing.
        send_delay: Option<Duration>,
    }

    impl MemUpstream {
        fn new(items: std::collections::VecDeque<StreamItem>, block: bool) -> Self {
            Self {
                items,
                sent: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
                recv_count: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                block,
                send_delay: None,
            }
        }
    }

    impl Upstream for MemUpstream {
        fn recv<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = Option<StreamItem>> + Send + 'a>> {
            // Take one item if queued; with `block`, park forever (the
            // relay's shutdown/idle arms end the test). The item is taken
            // by the poll that returns it: a `recv` dropped before that
            // loses nothing, as the trait demands.
            Box::pin(async move {
                if let Some(item) = self.items.pop_front() {
                    self.recv_count
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    return Some(item);
                }
                if self.block {
                    std::future::pending::<()>().await;
                }
                None
            })
        }
        fn send<'a>(
            &'a mut self,
            item: StreamItem,
        ) -> Pin<Box<dyn Future<Output = Result<(), StreamError>> + Send + 'a>> {
            let sent = self.sent.clone();
            let delay = self.send_delay;
            Box::pin(async move {
                if let Some(d) = delay {
                    tokio::time::sleep(d).await;
                }
                sent.lock().unwrap().push(item);
                Ok(())
            })
        }
    }

    /// The in-memory sink end. Ungated, `start_send` never blocks and
    /// never fails (a try_send onto the test's drain channel records
    /// everything). Gated (`gated: true`), `poll_ready` pends while
    /// the drain channel is full and registers a waker the test taps
    /// after every drain, so a sink nobody drains genuinely stalls
    /// the writer — the slow-consumer pin.
    struct MemSinkStream {
        to_test: mpsc::Sender<Message>,
        from_test: mpsc::Receiver<Result<Message, axum::Error>>,
        gated: bool,
        ready: std::sync::Arc<std::sync::Mutex<Option<std::task::Waker>>>,
    }

    impl MemSinkStream {
        fn new(
            to_test: mpsc::Sender<Message>,
            from_test: mpsc::Receiver<Result<Message, axum::Error>>,
            gated: bool,
        ) -> Self {
            Self {
                to_test,
                from_test,
                gated,
                ready: std::sync::Arc::new(std::sync::Mutex::new(None)),
            }
        }
    }

    impl Stream for MemSinkStream {
        type Item = Result<Message, axum::Error>;
        fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            self.get_mut().from_test.poll_recv(cx)
        }
    }

    impl Sink<Message> for MemSinkStream {
        type Error = std::convert::Infallible;
        fn poll_ready(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
            if !self.gated || self.to_test.capacity() > 0 {
                Poll::Ready(Ok(()))
            } else {
                *self.ready.lock().unwrap() = Some(cx.waker().clone());
                Poll::Pending
            }
        }
        fn start_send(self: Pin<&mut Self>, item: Message) -> Result<(), Self::Error> {
            let _ = self.to_test.try_send(item);
            Ok(())
        }
        fn poll_flush(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }
        fn poll_close(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }
    }

    /// `n` binary items whose payload is their index.
    fn numbered(n: u64) -> Vec<StreamItem> {
        (0..n)
            .map(|i| StreamItem::Binary(i.to_be_bytes().to_vec()))
            .collect()
    }

    #[tokio::test(start_paused = true)]
    async fn slow_consumer_closes_1013_and_reader_is_backpressured() {
        // The gated sink takes 4 messages and is then left alone, so the
        // fifth frame waits out the writer's deadline while the flood
        // behind it fills the queue and stops the reader.
        let (to_test, mut out) = mpsc::channel::<Message>(4);
        let (_into, from_relay) = mpsc::channel::<Result<Message, axum::Error>>(64);
        let sink = MemSinkStream::new(to_test, from_relay, true);
        let ready = sink.ready.clone();
        let frames = numbered(500);
        let upstream = MemUpstream::new(frames.iter().cloned().collect(), false);
        let pulled = upstream.recv_count.clone();
        let (_tx, shutdown) = watch::channel(false);
        let relay = tokio::spawn(async move {
            run_relay(sink, upstream, shutdown, RelayTimers::default(), |_| {}).await;
        });
        // One second before the deadline the socket is still open, and the
        // reader took only what the sink, the queue and the two items in
        // hand can hold.
        tokio::time::sleep(SLOW_CONSUMER_AFTER - Duration::from_secs(1)).await;
        assert!(!relay.is_finished(), "no close before the deadline");
        assert!(
            pulled.load(Ordering::SeqCst) <= 4 + 64 + 8,
            "the reader must be backpressured at a bounded prefix"
        );
        // Just past it the relay is trying to close: make room for that.
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let mut delivered = Vec::new();
        let close = loop {
            let msg = tokio::time::timeout(Duration::from_secs(5), out.recv())
                .await
                .expect("the 1013 close must arrive once drained");
            if let Some(w) = ready.lock().unwrap().take() {
                w.wake();
            }
            match msg {
                Some(Message::Binary(b)) => delivered.push(StreamItem::Binary(b.to_vec())),
                Some(Message::Close(frame)) => break frame,
                other => panic!("only frames and the close are expected, got {other:?}"),
            }
        };
        let close = close.expect("the close carries a frame");
        assert_eq!(close.code, CLOSE_SLOW_CONSUMER);
        assert_eq!(
            close.reason.as_str(),
            "slow consumer",
            "the 1013 close names its cause"
        );
        assert!(
            (4..=5).contains(&delivered.len()),
            "nothing past the stalled frame: {}",
            delivered.len()
        );
        assert_eq!(
            delivered,
            frames[..delivered.len()].to_vec(),
            "delivered frames are a gapless prefix"
        );
        tokio::time::timeout(Duration::from_secs(5), relay)
            .await
            .expect("the relay ends after its close")
            .unwrap();
        assert!(
            pulled.load(Ordering::SeqCst) <= 4 + 64 + 8,
            "the reader must never drain the whole flood"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_but_steady_browser_is_never_closed() {
        // One frame every 20 s: each is inside the 30 s deadline, the
        // whole takes far longer than it, and longer than the 75 s idle
        // limit. No ping can go out while frames are queued and the
        // browser says nothing, so only the drained frames prove it alive.
        let (to_test, mut out) = mpsc::channel::<Message>(1);
        let (_into, from_relay) = mpsc::channel::<Result<Message, axum::Error>>(8);
        let sink = MemSinkStream::new(to_test, from_relay, true);
        let ready = sink.ready.clone();
        let frames = numbered(8);
        let upstream = MemUpstream::new(frames.iter().cloned().collect(), true);
        let (_tx, shutdown) = watch::channel(false);
        let relay = tokio::spawn(async move {
            run_relay(sink, upstream, shutdown, RelayTimers::default(), |_| {}).await;
        });
        for (i, want) in frames.iter().enumerate() {
            tokio::time::sleep(Duration::from_secs(20)).await;
            match out.try_recv() {
                Ok(Message::Binary(b)) => {
                    assert_eq!(&StreamItem::Binary(b.to_vec()), want, "frame {i}")
                }
                other => panic!("frame {i} must be next, got {other:?}"),
            }
            if let Some(w) = ready.lock().unwrap().take() {
                w.wake();
            }
        }
        assert!(!relay.is_finished(), "a draining browser stays connected");
    }

    /// A sink that stalls (`poll_ready` Pending, timer-woken) for
    /// `stall` starting at the first `poll_ready` after its first data
    /// frame, then turns Ready again. Records every message.
    struct StallSink {
        to_test: mpsc::UnboundedSender<Message>,
        from_test: mpsc::Receiver<Result<Message, axum::Error>>,
        data_sent: usize,
        stall: Duration,
        stall_until: Option<tokio::time::Instant>,
    }

    impl Stream for StallSink {
        type Item = Result<Message, axum::Error>;
        fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            self.get_mut().from_test.poll_recv(cx)
        }
    }

    impl Sink<Message> for StallSink {
        type Error = std::convert::Infallible;
        fn poll_ready(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
            let this = self.get_mut();
            if this.data_sent >= 1 {
                let until = *this
                    .stall_until
                    .get_or_insert_with(|| tokio::time::Instant::now() + this.stall);
                if tokio::time::Instant::now() < until {
                    let waker = cx.waker().clone();
                    tokio::spawn(async move {
                        tokio::time::sleep_until(until).await;
                        waker.wake();
                    });
                    return Poll::Pending;
                }
            }
            Poll::Ready(Ok(()))
        }
        fn start_send(self: Pin<&mut Self>, item: Message) -> Result<(), Self::Error> {
            let this = self.get_mut();
            if matches!(item, Message::Binary(_) | Message::Text(_)) {
                this.data_sent += 1;
            }
            let _ = this.to_test.send(item);
            Ok(())
        }
        fn poll_flush(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }
        fn poll_close(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }
    }

    /// A relay with the production timers over a [`StallSink`].
    struct StallRig {
        out: mpsc::UnboundedReceiver<Message>,
        input: mpsc::Sender<Result<Message, axum::Error>>,
        shutdown: watch::Sender<bool>,
        events: std::sync::Arc<std::sync::Mutex<Vec<RelayEvent>>>,
        relay: tokio::task::JoinHandle<()>,
    }

    fn stall_rig(stall: Duration, upstream: MemUpstream) -> StallRig {
        let (to_test, out) = mpsc::unbounded_channel::<Message>();
        let (input, from_test) = mpsc::channel::<Result<Message, axum::Error>>(128);
        let sink = StallSink {
            to_test,
            from_test,
            data_sent: 0,
            stall,
            stall_until: None,
        };
        let (shutdown_tx, shutdown) = watch::channel(false);
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let events2 = events.clone();
        let relay = tokio::spawn(async move {
            run_relay(sink, upstream, shutdown, RelayTimers::default(), move |e| {
                events2.lock().unwrap().push(e);
            })
            .await;
        });
        StallRig {
            out,
            input,
            shutdown: shutdown_tx,
            events,
            relay,
        }
    }

    /// Read `n` binary frames, skipping pings.
    async fn read_binaries(
        out: &mut mpsc::UnboundedReceiver<Message>,
        n: usize,
    ) -> Vec<StreamItem> {
        let mut got = Vec::new();
        while got.len() < n {
            match tokio::time::timeout(Duration::from_secs(60), out.recv()).await {
                Ok(Some(Message::Binary(b))) => got.push(StreamItem::Binary(b.to_vec())),
                Ok(Some(Message::Ping(_))) => {}
                other => panic!("expected frame {} of {n}, got {other:?}", got.len()),
            }
        }
        got
    }

    #[tokio::test(start_paused = true)]
    async fn a_five_second_stall_delivers_every_frame_in_order() {
        // More frames than the queue holds, so the reader waits too.
        let frames = numbered(200);
        let mut rig = stall_rig(
            Duration::from_secs(5),
            MemUpstream::new(frames.iter().cloned().collect(), true),
        );
        let start = tokio::time::Instant::now();
        assert_eq!(read_binaries(&mut rig.out, frames.len()).await, frames);
        assert!(
            start.elapsed() >= Duration::from_secs(5),
            "the stall really happened"
        );
        assert!(!rig.relay.is_finished(), "the socket survives the stall");
    }

    #[tokio::test(start_paused = true)]
    async fn input_typed_during_a_stall_reaches_the_upstream_before_it_ends() {
        let frames = numbered(200);
        let upstream = MemUpstream::new(frames.iter().cloned().collect(), true);
        let sent = upstream.sent.clone();
        let mut rig = stall_rig(Duration::from_secs(20), upstream);
        tokio::time::sleep(Duration::from_secs(1)).await;
        // A burst longer than the queue (keys held back by the same bad
        // link arrive together), then Ctrl-C.
        let mut keys: Vec<String> = (0..99)
            .map(|i| format!(r#"{{"t":"input","data":"{i}"}}"#))
            .collect();
        keys.push(r#"{"t":"input","data":"\u0003"}"#.to_string());
        for key in &keys {
            rig.input
                .send(Ok(Message::Text(key.clone().into())))
                .await
                .unwrap();
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert_eq!(
            sent.lock().unwrap().clone(),
            keys.iter()
                .cloned()
                .map(StreamItem::Text)
                .collect::<Vec<_>>(),
            "every key arrives, once and in order"
        );
        let events = rig.events.lock().unwrap().clone();
        assert_eq!(events.len(), keys.len());
        assert!(events
            .iter()
            .all(|e| matches!(e, RelayEvent::OperatorInput(_))));
        assert!(matches!(rig.out.try_recv(), Ok(Message::Binary(_))));
        assert!(rig.out.try_recv().is_err(), "the browser is still stalled");
        // The keys cost no output: the rest follows once the stall ends.
        assert_eq!(
            read_binaries(&mut rig.out, frames.len() - 1).await,
            frames[1..].to_vec()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_shutdown_during_a_stall_closes_within_500_ms() {
        // The shutdown comes 1 s into the stall. When the browser wakes up
        // 200 ms later it still gets the 1012; when it does not, the relay
        // ends anyway.
        for (stall, gets_close) in [
            (Duration::from_millis(1200), true),
            (Duration::from_secs(20), false),
        ] {
            let mut rig = stall_rig(
                stall,
                MemUpstream::new(numbered(200).into_iter().collect(), true),
            );
            tokio::time::sleep(Duration::from_secs(1)).await;
            let at = tokio::time::Instant::now();
            rig.shutdown.send(true).unwrap();
            tokio::time::timeout(Duration::from_secs(5), &mut rig.relay)
                .await
                .expect("the relay must end")
                .unwrap();
            // The paused clock rounds each timer up by under 1 ms.
            assert!(
                at.elapsed() <= Duration::from_millis(505),
                "stall {stall:?}: ended after {:?}",
                at.elapsed()
            );
            let mut close = None;
            while let Ok(msg) = rig.out.try_recv() {
                assert!(close.is_none(), "nothing follows the close");
                if let Message::Close(Some(frame)) = msg {
                    close = Some(frame.code);
                }
            }
            assert_eq!(close, gets_close.then_some(CLOSE_RESTART), "{stall:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_stuck_upstream_ends_the_relay_on_the_short_limit_even_during_a_stall() {
        // The upstream never finishes its first write, so the queue fills
        // and stays full. The long browser deadline must not apply to it.
        let mut upstream = MemUpstream::new(numbered(2).into_iter().collect(), true);
        upstream.send_delay = Some(Duration::from_secs(3600));
        let sent = upstream.sent.clone();
        let mut rig = stall_rig(Duration::from_secs(20), upstream);
        let start = tokio::time::Instant::now();
        for _ in 0..100 {
            rig.input
                .send(Ok(Message::Text(r#"{"t":"input","data":"a"}"#.into())))
                .await
                .unwrap();
        }
        tokio::time::timeout(Duration::from_secs(10), &mut rig.relay)
            .await
            .expect("a full queue must end the relay")
            .unwrap();
        let took = start.elapsed();
        assert!(
            took >= TAP_STUCK_AFTER && took <= TAP_STUCK_AFTER + Duration::from_millis(500),
            "ended after {took:?}"
        );
        assert!(sent.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn too_far_behind_is_delivered_and_then_closes_1013() {
        // The tap sends this and then nothing more, with the stream open.
        // An error that only mentions the code changes nothing.
        let other = r#"{"t":"error","code":"offset-ahead","msg":"not too-far-behind"}"#;
        let dropped =
            r#"{"t":"error","code":"too-far-behind","msg":"viewer dropped: too-far-behind"}"#;
        let (to_test, mut out) = mpsc::channel::<Message>(1024);
        let (_into, from_relay) = mpsc::channel::<Result<Message, axum::Error>>(8);
        let sink = MemSinkStream::new(to_test, from_relay, false);
        let upstream = MemUpstream::new(
            [
                StreamItem::Text(other.to_string()),
                StreamItem::Binary(vec![0; 8]),
                StreamItem::Text(dropped.to_string()),
            ]
            .into_iter()
            .collect(),
            true,
        );
        let (_tx, shutdown) = watch::channel(false);
        let relay = tokio::spawn(async move {
            run_relay(sink, upstream, shutdown, RelayTimers::default(), |_| {}).await;
        });
        tokio::time::timeout(Duration::from_secs(5), relay)
            .await
            .expect("the relay must close, not wait on the open stream")
            .unwrap();
        let mut got = Vec::new();
        while let Ok(msg) = out.try_recv() {
            got.push(msg);
        }
        assert_eq!(got.len(), 4, "three frames and the close: {got:?}");
        assert!(matches!(&got[0], Message::Text(t) if t.as_str() == other));
        assert!(matches!(&got[1], Message::Binary(_)));
        assert!(matches!(&got[2], Message::Text(t) if t.as_str() == dropped));
        assert!(matches!(
            &got[3],
            Message::Close(Some(f))
                if f.code == CLOSE_SLOW_CONSUMER && f.reason.as_str() == "slow consumer"
        ));
    }

    #[tokio::test]
    async fn stalled_browser_never_loses_a_frame_in_the_middle() {
        // The sink stalls ~800 ms (longer than the 100 ms deadline plus
        // the close's 500 ms) at the second data frame. A relay that drops
        // the timed-out frame and carries on would deliver B2 without
        // B1. The contract: delivered data frames are a PREFIX of the
        // upstream order, and a stalled socket is closed 1013.
        let (to_test, mut out) = mpsc::unbounded_channel::<Message>();
        let (to_relay, from_relay) = mpsc::channel::<Result<Message, axum::Error>>(8);
        let _into = to_relay;
        let sink = StallSink {
            to_test,
            from_test: from_relay,
            data_sent: 0,
            stall: Duration::from_millis(800),
            stall_until: None,
        };
        let frames: Vec<Vec<u8>> = (0u8..3)
            .map(|i| vec![0, 0, 0, 0, 0, 0, 0, i, b'A' + i])
            .collect();
        let upstream = MemUpstream::new(
            frames.iter().cloned().map(StreamItem::Binary).collect(),
            true,
        );
        let (_tx, shutdown) = watch::channel(false);
        let timers = RelayTimers {
            slow_consumer_after: Duration::from_millis(100),
            ..RelayTimers::default()
        };
        let relay = tokio::spawn(async move {
            run_relay(sink, upstream, shutdown, timers, |_| {}).await;
        });
        tokio::time::timeout(Duration::from_secs(5), relay)
            .await
            .expect("the relay must end within a few seconds of a stalled browser")
            .unwrap();
        let mut delivered: Vec<Vec<u8>> = Vec::new();
        let mut close_code = None;
        while let Ok(msg) = out.try_recv() {
            match msg {
                Message::Binary(b) => delivered.push(b.to_vec()),
                Message::Close(Some(f)) => close_code = Some(f.code),
                _ => {}
            }
        }
        assert_eq!(
            delivered,
            frames[..delivered.len()].to_vec(),
            "delivered frames must be a prefix of the upstream order (no gap): {delivered:?}"
        );
        assert!(
            delivered.len() < frames.len(),
            "the stall must cut the stream"
        );
        if let Some(code) = close_code {
            assert_eq!(code, CLOSE_SLOW_CONSUMER);
        }
    }

    #[tokio::test]
    async fn pings_arrive_and_silent_peer_closes_1001() {
        let (to_test, out_rx) = mpsc::channel::<Message>(1024);
        let (to_relay, from_relay) = mpsc::channel::<Result<Message, axum::Error>>(64);
        let mut out = out_rx;
        let _into = to_relay;
        let sink = MemSinkStream::new(to_test, from_relay, false);
        let upstream = MemUpstream::new(std::collections::VecDeque::new(), true);
        let (_tx, shutdown) = watch::channel(false);
        let timers = RelayTimers {
            ping_every: Duration::from_millis(50),
            idle_close_after: Duration::from_millis(250),
            ..RelayTimers::default()
        };
        let relay = tokio::spawn(async move {
            run_relay(sink, upstream, shutdown, timers, |_| {}).await;
        });
        // Never send anything from the browser: expect pings, then 1001.
        let mut pings = 0;
        let mut saw_1001 = false;
        while !saw_1001 {
            match tokio::time::timeout(Duration::from_secs(3), out.recv()).await {
                Err(_) => break,
                Ok(None) => break,
                Ok(Some(Message::Ping(_))) => pings += 1,
                Ok(Some(Message::Close(Some(frame)))) => {
                    if frame.code == CLOSE_IDLE {
                        saw_1001 = true;
                        assert_eq!(
                            frame.reason.as_str(),
                            "idle",
                            "the 1001 close names its cause"
                        );
                    }
                }
                Ok(Some(_)) => {}
            }
        }
        let _ = tokio::time::timeout(Duration::from_secs(5), relay).await;
        assert!(pings >= 1, "pings must arrive at ping_every");
        assert!(
            saw_1001,
            "a silent peer must close 1001 after idle_close_after"
        );
    }

    #[tokio::test]
    async fn upstream_frames_are_relayed_verbatim_in_order() {
        let (to_test, out_rx) = mpsc::channel::<Message>(1024);
        let (to_relay, from_relay) = mpsc::channel::<Result<Message, axum::Error>>(64);
        let mut out = out_rx;
        let _into = to_relay;
        let sink = MemSinkStream::new(to_test, from_relay, false);
        let binary08 = {
            let mut v = Vec::new();
            v.extend_from_slice(&0u64.to_be_bytes());
            v.extend_from_slice(b"abc");
            v
        };
        let binary3 = {
            let mut v = Vec::new();
            v.extend_from_slice(&3u64.to_be_bytes());
            v.extend_from_slice(b"def");
            v
        };
        let upstream = MemUpstream::new(
            [
                StreamItem::Text(r#"{"t":"hello","proto":"kb-term/1"}"#.to_string()),
                StreamItem::Binary(binary08.clone()),
                StreamItem::Text(
                    r#"{"t":"resize","seq":1,"offset":3,"cols":120,"rows":40}"#.to_string(),
                ),
                StreamItem::Binary(binary3.clone()),
                StreamItem::Text(r#"{"t":"exit","seq":2,"code":0,"offset":6}"#.to_string()),
            ]
            .into_iter()
            .collect(),
            false,
        );
        let (_tx, shutdown) = watch::channel(false);
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let events2 = events.clone();
        let relay = tokio::spawn(async move {
            run_relay(sink, upstream, shutdown, RelayTimers::default(), move |e| {
                events2.lock().unwrap().push(e);
            })
            .await;
        });
        // Read the five frames, then the close (1000 after exit).
        let mut frames: Vec<Message> = Vec::new();
        let mut closed = false;
        while !closed && frames.len() < 10 {
            match tokio::time::timeout(Duration::from_secs(5), out.recv()).await {
                Err(_) => break,
                Ok(None) => break,
                Ok(Some(Message::Close(Some(frame)))) => {
                    assert_eq!(frame.code, CLOSE_NORMAL, "after exit the close is 1000");
                    closed = true;
                }
                Ok(Some(msg)) => frames.push(msg),
            }
        }
        let _ = tokio::time::timeout(Duration::from_secs(5), relay).await;
        assert_eq!(frames.len(), 5, "five upstream frames, verbatim");
        match &frames[0] {
            Message::Text(t) => assert_eq!(t.as_str(), r#"{"t":"hello","proto":"kb-term/1"}"#),
            other => panic!("frame 0 must be the hello text, got {other:?}"),
        }
        match &frames[1] {
            Message::Binary(b) => assert_eq!(b.as_ref(), &binary08[..]),
            other => panic!("frame 1 must be the binary, got {other:?}"),
        }
        match &frames[2] {
            Message::Text(t) => assert!(t.contains("resize"), "frame 2 is the resize text"),
            other => panic!("frame 2 must be the resize text, got {other:?}"),
        }
        match &frames[3] {
            Message::Binary(b) => assert_eq!(b.as_ref(), &binary3[..]),
            other => panic!("frame 3 must be the second binary, got {other:?}"),
        }
        match &frames[4] {
            Message::Text(t) => {
                assert_eq!(t.as_str(), r#"{"t":"exit","seq":2,"code":0,"offset":6}"#)
            }
            other => panic!("frame 4 must be the exit text, got {other:?}"),
        }
        let ev = events.lock().unwrap();
        assert_eq!(ev.len(), 1, "exactly one exit event (term.ended)");
        assert_eq!(ev[0], RelayEvent::Exit { code: Some(0) });
    }

    #[test]
    fn close_codes_are_the_spec_numbers() {
        assert_eq!(CLOSE_RESTART, 1012);
        assert_eq!(CLOSE_SLOW_CONSUMER, 1013);
        assert_eq!(CLOSE_UPSTREAM, 1011);
        assert_eq!(CLOSE_IDLE, 1001);
        assert_eq!(CLOSE_NORMAL, 1000);
    }

    #[test]
    fn term_id_validator_is_the_one_kb_side_grammar() {
        // R6: the WS gate uses binding.rs's validator (`^[a-z0-9]{1,32}$`).
        // An id inside the grammar that the runner never minted (7 or 13
        // chars) passes the shape check and is a runner 404 downstream,
        // never a 400 here and never a 502.
        assert!(super::is_valid_term_id("abcd123"), "len 7 is in grammar");
        assert!(
            super::is_valid_term_id("abcd1234wxyz1"),
            "len 13 is in grammar"
        );
        assert!(super::is_valid_term_id("a"), "len 1");
        assert!(super::is_valid_term_id(&"a".repeat(32)), "len 32");
        assert!(!super::is_valid_term_id(&"a".repeat(33)), "len 33");
        assert!(!super::is_valid_term_id("ABCD1234"), "uppercase");
        assert!(!super::is_valid_term_id(""), "empty");
        assert!(!super::is_valid_term_id("abcd 1234"), "space");
        assert!(!super::is_valid_term_id("abcd-123"), "dash");
    }

    #[test]
    fn oversize_dimensions_and_codes_skip_the_event_not_the_frame() {
        assert_eq!(
            super::parse_sizechanged(r#"{"t":"sizechanged","cols":70000,"rows":40}"#),
            None,
            "cols > u16::MAX must skip, not wrap to 4464"
        );
        assert_eq!(
            super::parse_sizechanged(r#"{"t":"sizechanged","cols":65535,"rows":40}"#),
            Some((65535, 40))
        );
        assert_eq!(
            super::parse_exit(r#"{"t":"exit","code":30000000000}"#),
            Some(None),
            "an out-of-range exit code skips the code, not the exit"
        );
        assert_eq!(
            super::parse_exit(r#"{"t":"exit","code":-1}"#),
            Some(Some(-1))
        );
    }

    #[tokio::test]
    async fn upstream_eof_without_exit_closes_1011() {
        let (to_test, out_rx) = mpsc::channel::<Message>(1024);
        let (to_relay, from_relay) = mpsc::channel::<Result<Message, axum::Error>>(64);
        let mut out = out_rx;
        let _into = to_relay;
        let sink = MemSinkStream::new(to_test, from_relay, false);
        let upstream = MemUpstream::new(
            {
                let mut v = std::collections::VecDeque::new();
                v.push_back(StreamItem::Binary(vec![0u8; 8]));
                v
            },
            false,
        );
        let (_tx, shutdown) = watch::channel(false);
        let relay = tokio::spawn(async move {
            run_relay(sink, upstream, shutdown, RelayTimers::default(), |_| {}).await;
        });
        // One binary frame, then EOF with no exit: 1011.
        match tokio::time::timeout(Duration::from_secs(5), out.recv()).await {
            Ok(Some(Message::Binary(_))) => {}
            other => panic!("the binary must relay first, got {other:?}"),
        }
        match tokio::time::timeout(Duration::from_secs(5), out.recv()).await {
            Ok(Some(Message::Close(Some(frame)))) => {
                assert_eq!(frame.code, CLOSE_UPSTREAM, "EOF without exit is 1011");
                assert_eq!(frame.reason.as_str(), "upstream closed");
            }
            other => panic!("EOF must close 1011, got {other:?}"),
        }
        let _ = tokio::time::timeout(Duration::from_secs(5), relay).await;
    }

    #[tokio::test]
    async fn sizechanged_emits_one_live_state_and_data_emits_none() {
        let (to_test, out_rx) = mpsc::channel::<Message>(1024);
        let (to_relay, from_relay) = mpsc::channel::<Result<Message, axum::Error>>(64);
        let mut out = out_rx;
        let _into = to_relay;
        let sink = MemSinkStream::new(to_test, from_relay, false);
        // `block: true`: the upstream parks after the three frames.
        // A finite (EOF-closing) stream would close 1011 possibly
        // before the test reads the frames — a scheduling race.
        let upstream = MemUpstream::new(
            [
                StreamItem::Binary(vec![0u8; 8]),
                StreamItem::Text(r#"{"t":"sizechanged","cols":120,"rows":40}"#.to_string()),
                StreamItem::Binary(vec![8u8; 8]),
            ]
            .into_iter()
            .collect(),
            true,
        );
        let (tx, shutdown) = watch::channel(false);
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let events2 = events.clone();
        let relay = tokio::spawn(async move {
            run_relay(sink, upstream, shutdown, RelayTimers::default(), move |e| {
                events2.lock().unwrap().push(e);
            })
            .await;
        });
        // Exactly the three frames arrive, in order, with no
        // close: the parked upstream keeps the stream open until
        // the test flips shutdown, which closes 1012.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let mut frames: Vec<Message> = Vec::new();
        let mut saw_close = false;
        while frames.len() < 3 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "deadline: three frames must arrive (got {frames:?})"
            );
            match tokio::time::timeout(Duration::from_secs(5), out.recv()).await {
                Err(_) | Ok(None) => break,
                Ok(Some(Message::Ping(_))) => {}
                Ok(Some(Message::Close(_))) => {
                    saw_close = true;
                    break;
                }
                Ok(Some(msg)) => frames.push(msg),
            }
        }
        assert_eq!(
            frames.len(),
            3,
            "all three frames relay verbatim, got {frames:?}"
        );
        assert!(!saw_close, "no close before shutdown: the stream is open");
        let _ = tx.send(true);
        match tokio::time::timeout(Duration::from_secs(5), out.recv()).await {
            Ok(Some(Message::Close(Some(frame)))) => {
                assert_eq!(frame.code, CLOSE_RESTART, "shutdown arm preempts");
                assert_eq!(
                    frame.reason.as_str(),
                    "service restart",
                    "the 1012 close names its cause"
                );
            }
            other => panic!("shutdown must close 1012, got {other:?}"),
        }
        let _ = tokio::time::timeout(Duration::from_secs(5), relay).await;
        let ev = events.lock().unwrap();
        assert_eq!(
            *ev,
            vec![RelayEvent::SizeChanged {
                cols: 120,
                rows: 40
            }],
            "exactly one live state event; the two binary data frames emit none"
        );
    }

    #[tokio::test]
    async fn oversize_browser_text_is_dropped_not_forwarded() {
        let (to_test, out_rx) = mpsc::channel::<Message>(1024);
        let (to_relay, from_relay) = mpsc::channel::<Result<Message, axum::Error>>(64);
        let mut out = out_rx;
        let sink = MemSinkStream::new(to_test, from_relay, false);
        let upstream = MemUpstream::new(std::collections::VecDeque::new(), true);
        let sent = upstream.sent.clone();
        let (tx, shutdown) = watch::channel(false);
        let relay = tokio::spawn(async move {
            run_relay(sink, upstream, shutdown, RelayTimers::default(), |_| {}).await;
        });
        let big = "x".repeat(64 * 1024 + 1);
        to_relay.send(Ok(Message::Text(big.into()))).await.unwrap();
        to_relay
            .send(Ok(Message::Text(r#"{"t":"ping"}"#.into())))
            .await
            .unwrap();
        // Wait until the small frame reaches the upstream (or the
        // deadline says it never will).
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            {
                let got = sent.lock().unwrap().clone();
                if !got.is_empty() {
                    assert_eq!(
                        got,
                        vec![StreamItem::Text(r#"{"t":"ping"}"#.to_string())],
                        "the >64 KiB text must be dropped; the small one forwarded"
                    );
                    break;
                }
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the small text must reach the upstream"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // The relay is still alive: shutdown closes it 1012.
        let _ = tx.send(true);
        match tokio::time::timeout(Duration::from_secs(5), out.recv()).await {
            Ok(Some(Message::Close(Some(frame)))) => {
                assert_eq!(frame.code, CLOSE_RESTART, "shutdown arm preempts");
            }
            other => panic!("shutdown must close 1012, got {other:?}"),
        }
        let _ = tokio::time::timeout(Duration::from_secs(5), relay).await;
    }

    /// DRAFTQ: the production callback stamps the book on an input event
    /// and drops the entry when the terminal exits.
    #[test]
    fn the_relay_callback_stamps_and_forgets_the_operator_input_book() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = std::sync::Arc::new(kb_core::paths::KbPaths::rooted_at(tmp.path(), "wsin"));
        let state = KbHandles::new("wsin".into(), paths, chrono::Utc::now());
        assert_eq!(state.terminals.operator_input.last("abc123"), None);
        on_relay_event(&state, "abc123", RelayEvent::OperatorInput(Typed::Nothing));
        assert!(state.terminals.operator_input.last("abc123").is_some());
        assert!(!state.terminals.operator_input.holds_line("abc123"));
        on_relay_event(&state, "abc123", RelayEvent::OperatorInput(Typed::Text));
        assert!(state.terminals.operator_input.holds_line("abc123"));
        on_relay_event(
            &state,
            "other1",
            RelayEvent::SizeChanged { cols: 80, rows: 24 },
        );
        assert_eq!(
            state.terminals.operator_input.last("other1"),
            None,
            "a resize is not operator input"
        );
        on_relay_event(&state, "abc123", RelayEvent::Exit { code: Some(0) });
        assert_eq!(state.terminals.operator_input.last("abc123"), None);
        assert!(!state.terminals.operator_input.holds_line("abc123"));
    }

    #[test]
    fn only_an_input_frame_is_operator_input() {
        for (frame, want) in [
            (r#"{"t":"input","data":"a"}"#, Some(Typed::One)),
            (r#"{"data":"a\u001b[A","t":"input"}"#, Some(Typed::One)),
            (r#"{"t":"input","data":"\r"}"#, Some(Typed::Enter)),
            (r#"{"t":"input"}"#, Some(Typed::Nothing)),
            (r#"{"t":"resize","cols":80,"rows":24}"#, None),
            (r#"{"t":"ping"}"#, None),
            ("not json", None),
            (r#"{"data":"input"}"#, None),
        ] {
            assert_eq!(typed_in(frame, &mut false), want, "{frame}");
        }
    }

    /// DRAFTQ: a browser `input` frame raises exactly one OperatorInput
    /// event (and is still forwarded verbatim); resize, ping and an
    /// oversize frame raise none.
    #[tokio::test]
    async fn an_input_frame_raises_one_operator_input_event() {
        let (to_test, out_rx) = mpsc::channel::<Message>(1024);
        let (to_relay, from_relay) = mpsc::channel::<Result<Message, axum::Error>>(64);
        let mut out = out_rx;
        let sink = MemSinkStream::new(to_test, from_relay, false);
        let upstream = MemUpstream::new(std::collections::VecDeque::new(), true);
        let sent = upstream.sent.clone();
        let (tx, shutdown) = watch::channel(false);
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let events2 = events.clone();
        let relay = tokio::spawn(async move {
            run_relay(sink, upstream, shutdown, RelayTimers::default(), move |e| {
                events2.lock().unwrap().push(e);
            })
            .await;
        });
        let big = format!(r#"{{"t":"input","data":"{}"}}"#, "x".repeat(64 * 1024));
        for frame in [
            r#"{"t":"resize","cols":80,"rows":24}"#.to_string(),
            r#"{"t":"ping"}"#.to_string(),
            big,
            r#"{"t":"input","data":"a"}"#.to_string(),
        ] {
            to_relay
                .send(Ok(Message::Text(frame.into())))
                .await
                .unwrap();
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            if sent.lock().unwrap().len() >= 3 {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "three frames reach the upstream"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(
            sent.lock().unwrap().last(),
            Some(&StreamItem::Text(r#"{"t":"input","data":"a"}"#.to_string())),
            "the input frame is forwarded untouched"
        );
        assert_eq!(
            *events.lock().unwrap(),
            vec![RelayEvent::OperatorInput(Typed::One)],
            "one event for one input frame"
        );
        let _ = tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(5), out.recv()).await;
        let _ = tokio::time::timeout(Duration::from_secs(5), relay).await;
    }

    #[tokio::test]
    async fn pong_refreshes_the_idle_deadline() {
        let (to_test, out_rx) = mpsc::channel::<Message>(1024);
        let (to_relay, from_relay) = mpsc::channel::<Result<Message, axum::Error>>(64);
        let mut out = out_rx;
        let sink = MemSinkStream::new(to_test, from_relay, false);
        let upstream = MemUpstream::new(std::collections::VecDeque::new(), true);
        let (tx, shutdown) = watch::channel(false);
        let timers = RelayTimers {
            ping_every: Duration::from_millis(50),
            idle_close_after: Duration::from_millis(250),
            ..RelayTimers::default()
        };
        let relay = tokio::spawn(async move {
            run_relay(sink, upstream, shutdown, timers, |_| {}).await;
        });
        // Pong every 40 ms for longer than the idle deadline: the
        // peer must stay alive (no 1001) because Pong refreshes
        // last-seen.
        let mut saw_close = false;
        let mut saw_ping = false;
        for _ in 0..16 {
            to_relay
                .send(Ok(Message::Pong(Bytes::new())))
                .await
                .unwrap();
            while let Ok(msg) = out.try_recv() {
                match msg {
                    Message::Ping(_) => saw_ping = true,
                    Message::Close(_) => saw_close = true,
                    _ => {}
                }
            }
            assert!(
                !saw_close,
                "Pong must keep the peer alive past idle_close_after"
            );
            tokio::time::sleep(Duration::from_millis(40)).await;
            while let Ok(msg) = out.try_recv() {
                match msg {
                    Message::Ping(_) => saw_ping = true,
                    Message::Close(_) => saw_close = true,
                    _ => {}
                }
            }
            assert!(
                !saw_close,
                "Pong must keep the peer alive past idle_close_after"
            );
        }
        assert!(saw_ping, "relay pings must arrive during the keep-alive");
        let _ = tx.send(true);
        match tokio::time::timeout(Duration::from_secs(5), out.recv()).await {
            Ok(Some(Message::Close(Some(frame)))) => {
                assert_eq!(frame.code, CLOSE_RESTART, "relay alive until shutdown");
            }
            other => panic!("shutdown must close 1012, got {other:?}"),
        }
        let _ = tokio::time::timeout(Duration::from_secs(5), relay).await;
    }

    #[tokio::test]
    async fn shutdown_already_true_closes_1012_immediately() {
        // Spec 8 #12 twin, pinned deterministically at the relay core:
        // a socket whose shutdown watch is ALREADY true closes at
        // once with 1012 (watch::wait_for resolves immediately). The
        // integration form (POST /api/shutdown, then a fresh TCP
        // connect) is a race by construction — axum's graceful
        // shutdown stops accepting new connections the moment the
        // signal fires — so the mechanism is pinned here and the
        // live form in `ws_shutdown_sends_close_1012_and_drain_finishes_fast`.
        let (to_test, out_rx) = mpsc::channel::<Message>(1024);
        let (to_relay, from_relay) = mpsc::channel::<Result<Message, axum::Error>>(64);
        let mut out = out_rx;
        let _into = to_relay;
        let sink = MemSinkStream::new(to_test, from_relay, false);
        let upstream = MemUpstream::new(std::collections::VecDeque::new(), true);
        let (tx, shutdown) = watch::channel(true);
        let relay = tokio::spawn(async move {
            run_relay(sink, upstream, shutdown, RelayTimers::default(), |_| {}).await;
        });
        match tokio::time::timeout(Duration::from_secs(5), out.recv()).await {
            Ok(Some(Message::Close(Some(frame)))) => {
                assert_eq!(frame.code, CLOSE_RESTART, "already-shutdown closes 1012");
                assert_eq!(frame.reason.as_str(), "service restart");
            }
            other => panic!("already-shutdown must close 1012 at once, got {other:?}"),
        }
        let _ = tokio::time::timeout(Duration::from_secs(5), relay).await;
        drop(tx);
    }

    // ---- FXBUSY: the join retry (JoinRetry) ---------------------------

    const BUSY: &str = r#"{"t":"error","code":"busy","msg":"join deferred: frame in progress"}"#;
    const HELLO: &str = r#"{"t":"hello","proto":"kb-term/1"}"#;

    fn mem(items: Vec<StreamItem>) -> MemUpstream {
        MemUpstream::new(items.into_iter().collect(), false)
    }

    /// A reopen that hands out the queued upstreams in order and counts
    /// how many times it was called (`Err(Unavailable)` once empty).
    fn scripted_reopen(
        queue: Vec<MemUpstream>,
        calls: std::sync::Arc<AtomicUsize>,
    ) -> Reopen<MemUpstream> {
        let queue = std::sync::Arc::new(std::sync::Mutex::new(
            queue.into_iter().collect::<std::collections::VecDeque<_>>(),
        ));
        Box::new(move || {
            calls.fetch_add(1, Ordering::SeqCst);
            let next = queue.lock().unwrap().pop_front();
            Box::pin(async move { next.ok_or(StreamError::Unavailable) })
        })
    }

    fn fast(attempts: u32) -> BusyRetry {
        BusyRetry {
            attempts,
            backoff: Duration::from_millis(1),
        }
    }

    #[tokio::test]
    async fn busy_before_the_first_binary_is_retried_and_never_surfaced() {
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let first = mem(vec![StreamItem::Text(BUSY.to_string())]);
        let second = mem(vec![
            StreamItem::Text(HELLO.to_string()),
            StreamItem::Binary(vec![0, 0, 0, 0, 0, 0, 0, 0, b'x']),
        ]);
        let mut up = JoinRetry::new(first, scripted_reopen(vec![second], calls.clone()), fast(4));
        assert_eq!(up.recv().await, Some(StreamItem::Text(HELLO.to_string())));
        assert_eq!(
            up.recv().await,
            Some(StreamItem::Binary(vec![0, 0, 0, 0, 0, 0, 0, 0, b'x']))
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1, "exactly one re-open");
    }

    #[tokio::test]
    async fn busy_on_every_open_is_surfaced_once_after_the_budget_then_ends() {
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let busy = || mem(vec![StreamItem::Text(BUSY.to_string())]);
        let mut up = JoinRetry::new(
            busy(),
            scripted_reopen(vec![busy(), busy(), busy(), busy()], calls.clone()),
            fast(3),
        );
        assert_eq!(up.recv().await, Some(StreamItem::Text(BUSY.to_string())));
        assert_eq!(up.recv().await, None, "then the stream ends (1011)");
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "3 opens in total = the first + 2 re-opens"
        );
    }

    #[tokio::test]
    async fn a_failed_reopen_surfaces_the_busy_frame_and_ends() {
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let mut up = JoinRetry::new(
            mem(vec![StreamItem::Text(BUSY.to_string())]),
            scripted_reopen(vec![], calls.clone()),
            fast(4),
        );
        assert_eq!(up.recv().await, Some(StreamItem::Text(BUSY.to_string())));
        assert_eq!(up.recv().await, None);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn busy_after_the_stream_is_live_passes_through_untouched() {
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let mut up = JoinRetry::new(
            mem(vec![
                StreamItem::Binary(vec![0; 8]),
                StreamItem::Text(BUSY.to_string()),
            ]),
            scripted_reopen(vec![mem(vec![])], calls.clone()),
            fast(4),
        );
        assert_eq!(up.recv().await, Some(StreamItem::Binary(vec![0; 8])));
        assert_eq!(up.recv().await, Some(StreamItem::Text(BUSY.to_string())));
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "a live stream never re-opens"
        );
    }

    #[tokio::test]
    async fn other_error_frames_are_not_retried() {
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let other = r#"{"t":"error","code":"offset-ahead","msg":"busy is not the code"}"#;
        let mut up = JoinRetry::new(
            mem(vec![StreamItem::Text(other.to_string())]),
            scripted_reopen(vec![], calls.clone()),
            fast(4),
        );
        assert_eq!(up.recv().await, Some(StreamItem::Text(other.to_string())));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn browser_items_during_a_retry_replay_onto_the_new_stream() {
        // The relay's reader selects `recv` against the browser queue, so
        // a browser item can cancel a `recv` mid-retry. The held busy
        // frame must survive that, the item must be queued (not written
        // to the dead stream, which would end the relay), and it must
        // reach the re-opened stream.
        let gate = std::sync::Arc::new(tokio::sync::Notify::new());
        let fresh = mem(vec![
            StreamItem::Text(HELLO.to_string()),
            StreamItem::Binary(vec![1; 8]),
        ]);
        let fresh_sent = fresh.sent.clone();
        let slot = std::sync::Arc::new(std::sync::Mutex::new(Some(fresh)));
        let (gate2, slot2) = (gate.clone(), slot.clone());
        let reopen: Reopen<MemUpstream> = Box::new(move || {
            let (gate, slot) = (gate2.clone(), slot2.clone());
            Box::pin(async move {
                gate.notified().await;
                slot.lock().unwrap().take().ok_or(StreamError::Unavailable)
            })
        });
        let mut up = JoinRetry::new(
            mem(vec![StreamItem::Text(BUSY.to_string())]),
            reopen,
            fast(4),
        );
        // First recv: sees busy, then parks on the gate; cancel it.
        assert!(
            tokio::time::timeout(Duration::from_millis(100), up.recv())
                .await
                .is_err(),
            "the retry is parked on the re-open"
        );
        let resize = StreamItem::Text(r#"{"t":"resize","cols":100,"rows":30}"#.to_string());
        up.send(resize.clone()).await.expect("queued, not an error");
        gate.notify_one();
        assert_eq!(
            up.recv().await,
            Some(StreamItem::Text(HELLO.to_string())),
            "the cancelled retry resumed; busy was not lost or shown"
        );
        assert_eq!(fresh_sent.lock().unwrap().clone(), vec![resize]);
    }

    /// A reopen that records the (paused-clock) instant of every call
    /// and hands out `fresh` upstreams in order.
    fn timed_reopen(
        queue: Vec<MemUpstream>,
        times: std::sync::Arc<std::sync::Mutex<Vec<tokio::time::Instant>>>,
    ) -> Reopen<MemUpstream> {
        let queue = std::sync::Arc::new(std::sync::Mutex::new(
            queue.into_iter().collect::<std::collections::VecDeque<_>>(),
        ));
        Box::new(move || {
            times.lock().unwrap().push(tokio::time::Instant::now());
            let next = queue.lock().unwrap().pop_front();
            Box::pin(async move { next.ok_or(StreamError::Unavailable) })
        })
    }

    #[tokio::test(start_paused = true)]
    async fn steady_browser_input_does_not_postpone_the_reopen() {
        // The relay's `select!` cancels `recv()` on every browser frame.
        // A frame every 20 ms during the 150 ms backoff used to restart
        // a local sleep each time, so the re-open never ran.
        let times = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let second = mem(vec![
            StreamItem::Text(HELLO.to_string()),
            StreamItem::Binary(vec![0; 8]),
        ]);
        let mut up = JoinRetry::new(
            mem(vec![StreamItem::Text(BUSY.to_string())]),
            timed_reopen(vec![second], times.clone()),
            BusyRetry::default(),
        );
        let start = tokio::time::Instant::now();
        let mut ticks = tokio::time::interval(Duration::from_millis(20));
        let got = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                tokio::select! {
                    item = up.recv() => break item,
                    _ = ticks.tick() => {}
                }
            }
        })
        .await
        .expect("the retry must complete despite the cancelling input");
        assert_eq!(got, Some(StreamItem::Text(HELLO.to_string())));
        let times = times.lock().unwrap().clone();
        assert_eq!(times.len(), 1, "exactly one re-open");
        // The paused clock rounds each timer up to a whole millisecond.
        let at = times[0].duration_since(start).as_millis();
        assert!(
            (150..=151).contains(&at),
            "re-opened at the scheduled 150 ms, not later: {at} ms"
        );
    }

    /// FXSTREAM: a re-open that takes ~100 ms, with a browser item every
    /// 20 ms cancelling `recv()` throughout. The in-flight open is held
    /// in a field, so it is called once and completes within its own
    /// duration; and every item sent while it ran (queued, then replayed
    /// while the cancelling input keeps coming) reaches the fresh stream
    /// exactly once, in order.
    #[tokio::test(start_paused = true)]
    async fn a_slow_reopen_and_the_replay_survive_steady_cancelling_input() {
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let fresh = mem(vec![
            StreamItem::Text(HELLO.to_string()),
            StreamItem::Binary(vec![0; 8]),
        ]);
        let fresh_sent = fresh.sent.clone();
        let slot = std::sync::Arc::new(std::sync::Mutex::new(Some(fresh)));
        let calls2 = calls.clone();
        let reopen: Reopen<MemUpstream> = Box::new(move || {
            calls2.fetch_add(1, Ordering::SeqCst);
            let slot = slot.clone();
            Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(100)).await;
                slot.lock().unwrap().take().ok_or(StreamError::Unavailable)
            })
        });
        let mut up = JoinRetry::new(
            mem(vec![StreamItem::Text(BUSY.to_string())]),
            reopen,
            fast(4),
        );
        let start = tokio::time::Instant::now();
        let mut ticks =
            tokio::time::interval_at(start + Duration::from_millis(20), Duration::from_millis(20));
        let mut sent_items = Vec::new();
        let got = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                tokio::select! {
                    item = up.recv() => break item,
                    _ = ticks.tick() => {
                        let item = StreamItem::Text(format!("{{\"t\":\"k\",\"n\":{}}}", sent_items.len()));
                        sent_items.push(item.clone());
                        up.send(item).await.expect("queued or sent, never an error");
                    }
                }
            }
        })
        .await
        .expect("the re-open must complete despite the cancelling input");
        assert_eq!(got, Some(StreamItem::Text(HELLO.to_string())));
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "one re-open, never restarted"
        );
        assert!(
            start.elapsed() <= Duration::from_millis(110),
            "1 ms backoff + the 100 ms open, not restarted per frame: {:?}",
            start.elapsed()
        );
        assert!(sent_items.len() >= 4, "the input really kept coming");
        assert_eq!(
            fresh_sent.lock().unwrap().clone(),
            sent_items,
            "every item sent during the re-open is replayed exactly once, in order"
        );
    }

    /// A reopen handing out scripted results in order (`Unavailable` once
    /// empty) and counting its calls.
    fn result_reopen(
        results: Vec<Result<MemUpstream, StreamError>>,
        calls: std::sync::Arc<AtomicUsize>,
    ) -> Reopen<MemUpstream> {
        let queue = std::sync::Arc::new(std::sync::Mutex::new(
            results
                .into_iter()
                .collect::<std::collections::VecDeque<_>>(),
        ));
        Box::new(move || {
            calls.fetch_add(1, Ordering::SeqCst);
            let next = queue.lock().unwrap().pop_front();
            Box::pin(async move { next.unwrap_or(Err(StreamError::Unavailable)) })
        })
    }

    /// FXMINTERM: a re-open refused `too-many-viewers` (the replaced
    /// stream's slot is not free yet) is retried inside the attempt budget
    /// instead of ending the relay; the item queued while the retry was
    /// pending still reaches the stream that finally opens, once.
    #[tokio::test(start_paused = true)]
    async fn a_reopen_refused_too_many_viewers_is_retried_and_loses_no_queued_item() {
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let fresh = mem(vec![
            StreamItem::Text(HELLO.to_string()),
            StreamItem::Binary(vec![0; 8]),
        ]);
        let fresh_sent = fresh.sent.clone();
        let policy = BusyRetry {
            attempts: 4,
            backoff: Duration::from_millis(10),
        };
        let mut up = JoinRetry::new(
            mem(vec![StreamItem::Text(BUSY.to_string())]),
            result_reopen(
                vec![Err(StreamError::TooManyViewers), Ok(fresh)],
                calls.clone(),
            ),
            policy,
        );
        // Park the retry on its backoff (10 ms) and cancel that recv.
        assert!(
            tokio::time::timeout(Duration::from_millis(2), up.recv())
                .await
                .is_err(),
            "the retry is waiting out its backoff"
        );
        let resize = StreamItem::Text(r#"{"t":"resize","cols":100,"rows":30}"#.to_string());
        up.send(resize.clone()).await.expect("queued, not an error");
        assert_eq!(
            up.recv().await,
            Some(StreamItem::Text(HELLO.to_string())),
            "the second re-open succeeded; the refusal was not surfaced"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2, "refused once, then opened");
        assert_eq!(
            fresh_sent.lock().unwrap().clone(),
            vec![resize],
            "the queued item reached the stream that opened, exactly once"
        );
    }

    /// The `too-many-viewers` retry spends the SAME attempt budget: with 3
    /// attempts (the first open + 2 re-opens) two refusals surface the held
    /// busy frame, then the stream ends.
    #[tokio::test(start_paused = true)]
    async fn a_reopen_refused_too_many_viewers_every_time_surfaces_busy_after_the_budget() {
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let mut up = JoinRetry::new(
            mem(vec![StreamItem::Text(BUSY.to_string())]),
            result_reopen(
                vec![
                    Err(StreamError::TooManyViewers),
                    Err(StreamError::TooManyViewers),
                    Ok(mem(vec![StreamItem::Text(HELLO.to_string())])),
                ],
                calls.clone(),
            ),
            fast(3),
        );
        assert_eq!(up.recv().await, Some(StreamItem::Text(BUSY.to_string())));
        assert_eq!(up.recv().await, None);
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "no attempt past the budget"
        );
    }

    /// FXMINTERM: the replay survives a fresh upstream whose `send` itself
    /// pends (30 ms per item) under 20 ms cancelling ticks: every cancel
    /// drops the in-flight send, the next `recv` resumes the SAME front
    /// item, and each queued item reaches the stream in order, exactly once
    /// at item granularity (this mock records only a completed send, so a
    /// duplicate here would be a replay bug; a real send cancelled after
    /// its write landed is re-sent, hence "at-least-once" in the type docs).
    #[tokio::test(start_paused = true)]
    async fn a_replay_with_a_pending_send_under_cancelling_ticks_delivers_each_item_once_in_order()
    {
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let mut fresh = mem(vec![
            StreamItem::Text(HELLO.to_string()),
            StreamItem::Binary(vec![0; 8]),
        ]);
        fresh.send_delay = Some(Duration::from_millis(30));
        let fresh_sent = fresh.sent.clone();
        let slot = std::sync::Arc::new(std::sync::Mutex::new(Some(fresh)));
        let calls2 = calls.clone();
        // The re-open takes 50 ms, so the first ticks queue items behind it.
        let reopen: Reopen<MemUpstream> = Box::new(move || {
            calls2.fetch_add(1, Ordering::SeqCst);
            let slot = slot.clone();
            Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(50)).await;
                slot.lock().unwrap().take().ok_or(StreamError::Unavailable)
            })
        });
        let mut up = JoinRetry::new(
            mem(vec![StreamItem::Text(BUSY.to_string())]),
            reopen,
            fast(4),
        );
        let start = tokio::time::Instant::now();
        let mut ticks =
            tokio::time::interval_at(start + Duration::from_millis(20), Duration::from_millis(20));
        let mut sent_items = Vec::new();
        let mut ticked = 0;
        let got = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                // Six ticks (20..=120 ms) keep cancelling the replay's
                // pending send; after that the replay runs undisturbed.
                if ticked >= 6 {
                    break up.recv().await;
                }
                tokio::select! {
                    item = up.recv() => break item,
                    _ = ticks.tick() => {
                        ticked += 1;
                        let item = StreamItem::Text(format!("{{\"t\":\"k\",\"n\":{}}}", sent_items.len()));
                        sent_items.push(item.clone());
                        up.send(item).await.expect("queued, never an error");
                    }
                }
            }
        })
        .await
        .expect("the replay must finish once the ticks stop");
        assert_eq!(got, Some(StreamItem::Text(HELLO.to_string())));
        assert_eq!(sent_items.len(), 6, "all six ticks fired");
        assert_eq!(calls.load(Ordering::SeqCst), 1, "one re-open");
        assert_eq!(
            fresh_sent.lock().unwrap().clone(),
            sent_items,
            "every queued item arrived once, in order, despite the cancelled sends"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_backoff_schedule_is_150_300_600_then_the_busy_surfaces() {
        let times = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let busy = || mem(vec![StreamItem::Text(BUSY.to_string())]);
        let mut up = JoinRetry::new(
            busy(),
            timed_reopen(vec![busy(), busy(), busy()], times.clone()),
            BusyRetry::default(),
        );
        let start = tokio::time::Instant::now();
        assert_eq!(up.recv().await, Some(StreamItem::Text(BUSY.to_string())));
        let ms = |t: &tokio::time::Instant| t.duration_since(start).as_millis();
        let times = times.lock().unwrap().clone();
        // The paused clock rounds each timer up to a whole millisecond
        // (under 1 ms per step), hence the 3 ms window.
        let near = |got: u128, want: u128| (want..=want + 3).contains(&got);
        let got: Vec<u128> = times.iter().map(ms).collect();
        assert_eq!(got.len(), 3, "three re-opens: {got:?}");
        assert!(
            near(got[0], 150) && near(got[1], 450) && near(got[2], 1050),
            "re-opens at 150, 150+300 and 150+300+600 ms: {got:?}"
        );
        let end = tokio::time::Instant::now()
            .duration_since(start)
            .as_millis();
        assert!(
            near(end, got[2]),
            "the busy frame surfaces right after the last open, no extra wait: {end} ms"
        );
        assert_eq!(up.recv().await, None);
    }

    #[tokio::test]
    async fn an_empty_seed_join_is_live_so_a_later_busy_is_not_retried() {
        // seed.len == 0: hello, profile, `seed{len:0}` and no binary frame.
        for frames in [
            vec![HELLO],
            vec![HELLO, r#"{"t":"seed","offset":0,"len":0}"#],
            vec![r#"{"t":"seed","offset":0,"len":0}"#],
        ] {
            let calls = std::sync::Arc::new(AtomicUsize::new(0));
            let mut items: Vec<StreamItem> = frames
                .iter()
                .map(|f| StreamItem::Text((*f).to_string()))
                .collect();
            items.push(StreamItem::Text(BUSY.to_string()));
            let mut up = JoinRetry::new(
                mem(items),
                scripted_reopen(vec![mem(vec![])], calls.clone()),
                fast(4),
            );
            for f in &frames {
                assert_eq!(up.recv().await, Some(StreamItem::Text((*f).to_string())));
            }
            assert_eq!(
                up.recv().await,
                Some(StreamItem::Text(BUSY.to_string())),
                "busy after {frames:?} passes through"
            );
            assert_eq!(
                calls.load(Ordering::SeqCst),
                0,
                "no re-open after {frames:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_text_frame_that_only_mentions_hello_does_not_make_the_stream_live() {
        // An offset-ahead notice precedes a join; it must not defeat the
        // retry (only a real `hello`/`seed` frame does).
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let notice = r#"{"t":"error","code":"offset-ahead","msg":"hello seed"}"#;
        let mut up = JoinRetry::new(
            mem(vec![
                StreamItem::Text(notice.to_string()),
                StreamItem::Text(BUSY.to_string()),
            ]),
            scripted_reopen(
                vec![mem(vec![StreamItem::Text(HELLO.to_string())])],
                calls.clone(),
            ),
            fast(4),
        );
        assert_eq!(up.recv().await, Some(StreamItem::Text(notice.to_string())));
        assert_eq!(up.recv().await, Some(StreamItem::Text(HELLO.to_string())));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    /// Park a retry on a gated re-open so `send` takes the held-busy
    /// queue path; returns the fresh stream's sent log.
    async fn parked_retry(
        gate: std::sync::Arc<tokio::sync::Notify>,
    ) -> (
        JoinRetry<MemUpstream>,
        std::sync::Arc<std::sync::Mutex<Vec<StreamItem>>>,
    ) {
        let fresh = mem(vec![StreamItem::Text(HELLO.to_string())]);
        let fresh_sent = fresh.sent.clone();
        let slot = std::sync::Arc::new(std::sync::Mutex::new(Some(fresh)));
        let reopen: Reopen<MemUpstream> = Box::new(move || {
            let (gate, slot) = (gate.clone(), slot.clone());
            Box::pin(async move {
                gate.notified().await;
                slot.lock().unwrap().take().ok_or(StreamError::Unavailable)
            })
        });
        let mut up = JoinRetry::new(
            mem(vec![StreamItem::Text(BUSY.to_string())]),
            reopen,
            fast(4),
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(100), up.recv())
                .await
                .is_err(),
            "the retry is parked on the re-open"
        );
        (up, fresh_sent)
    }

    #[tokio::test]
    async fn the_held_queue_keeps_the_first_64_in_order_and_drops_the_rest() {
        let gate = std::sync::Arc::new(tokio::sync::Notify::new());
        let (mut up, fresh_sent) = parked_retry(gate.clone()).await;
        let item = |i: usize| StreamItem::Text(format!(r#"{{"t":"resize","cols":{i},"rows":30}}"#));
        for i in 0..(BUSY_QUEUE_CAP + 1) {
            up.send(item(i))
                .await
                .expect("an item past the cap is dropped, never an error");
        }
        gate.notify_one();
        assert_eq!(up.recv().await, Some(StreamItem::Text(HELLO.to_string())));
        let sent = fresh_sent.lock().unwrap().clone();
        assert_eq!(sent.len(), BUSY_QUEUE_CAP, "item 65 was dropped");
        assert_eq!(sent, (0..BUSY_QUEUE_CAP).map(item).collect::<Vec<_>>());
    }

    /// An upstream whose `send` can be made to fail.
    struct Flaky {
        inner: MemUpstream,
        fail_send: bool,
    }

    impl Upstream for Flaky {
        fn recv<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = Option<StreamItem>> + Send + 'a>> {
            self.inner.recv()
        }
        fn send<'a>(
            &'a mut self,
            item: StreamItem,
        ) -> Pin<Box<dyn Future<Output = Result<(), StreamError>> + Send + 'a>> {
            if self.fail_send {
                Box::pin(async { Err(StreamError::Unavailable) })
            } else {
                self.inner.send(item)
            }
        }
    }

    #[tokio::test]
    async fn a_mid_join_send_failure_is_queued_and_replayed_not_fatal() {
        let fresh = Flaky {
            inner: mem(vec![StreamItem::Text(HELLO.to_string())]),
            fail_send: false,
        };
        let fresh_sent = fresh.inner.sent.clone();
        let slot = std::sync::Arc::new(std::sync::Mutex::new(Some(fresh)));
        let reopen: Reopen<Flaky> = Box::new(move || {
            let slot = slot.clone();
            Box::pin(async move { slot.lock().unwrap().take().ok_or(StreamError::Unavailable) })
        });
        let mut up = JoinRetry::new(
            Flaky {
                inner: mem(vec![StreamItem::Text(BUSY.to_string())]),
                fail_send: true,
            },
            reopen,
            fast(4),
        );
        let input = StreamItem::Text(r#"{"t":"resize","cols":90,"rows":20}"#.to_string());
        // The write races the tap's busy close and fails: not an error
        // for the relay (recv has yet to see the busy frame)...
        up.send(input.clone())
            .await
            .expect("must not end the relay");
        // ...and the item reaches the re-opened stream.
        assert_eq!(up.recv().await, Some(StreamItem::Text(HELLO.to_string())));
        assert_eq!(fresh_sent.lock().unwrap().clone(), vec![input]);
    }

    #[tokio::test]
    async fn a_retried_resume_repeats_the_offset_ahead_notice_once_per_attempt() {
        // The tap answers a `?from=` ahead of its offset with an
        // `offset-ahead` notice on EVERY open, before the join defers with
        // busy. The notice precedes the busy frame so it is forwarded as it
        // arrives; the retry then re-asks the same `from` and the browser
        // sees the notice again. Documented (see `JoinRetry`), pinned here:
        // exactly one notice per attempt, none swallowed, none extra, and the
        // busy frame itself is never surfaced.
        let notice = r#"{"t":"error","code":"offset-ahead","msg":"from is ahead"}"#;
        let attempt = |tail: &str| {
            mem(vec![
                StreamItem::Text(notice.to_string()),
                StreamItem::Text(tail.to_string()),
            ])
        };
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let mut up = JoinRetry::new(
            attempt(BUSY),
            scripted_reopen(vec![attempt(BUSY), attempt(HELLO)], calls.clone()),
            fast(4),
        );
        let mut seen = Vec::new();
        while let Some(item) = up.recv().await {
            seen.push(item);
        }
        let text = |s: &str| StreamItem::Text(s.to_string());
        assert_eq!(
            seen,
            vec![text(notice), text(notice), text(notice), text(HELLO)],
            "one notice per attempt (3 opens), the busy frames swallowed"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2, "two re-opens");
    }

    /// A stream that, like the tap holding a join, stays silent for `wait`
    /// and then answers busy once.
    struct SilentThenBusy {
        wait: Duration,
        spent: bool,
    }

    impl Upstream for SilentThenBusy {
        fn recv<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = Option<StreamItem>> + Send + 'a>> {
            let wait = self.wait;
            let first = !self.spent;
            self.spent = true;
            Box::pin(async move {
                if first {
                    tokio::time::sleep(wait).await;
                    Some(StreamItem::Text(BUSY.to_string()))
                } else {
                    None
                }
            })
        }
        fn send<'a>(
            &'a mut self,
            _item: StreamItem,
        ) -> Pin<Box<dyn Future<Output = Result<(), StreamError>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_worst_case_silence_before_a_surfaced_busy_follows_the_constants() {
        // The tap's own join wait (`DEFAULT_JOIN_WAIT_MS` in the tap's
        // viewers.ts, 3 s). Every attempt spends all of it, then answers busy.
        const TAP_JOIN_WAIT: Duration = Duration::from_secs(3);
        let policy = BusyRetry::default();
        assert_eq!(policy.attempts, BUSY_JOIN_ATTEMPTS);
        assert_eq!(policy.backoff, BUSY_RETRY_BACKOFF);
        // Derived, not hand-copied: one tap wait per attempt plus the
        // doubling backoff between attempts (150 + 300 + 600 ms).
        let backoff_total: Duration = (0..policy.attempts - 1)
            .map(|i| policy.backoff * (1 << i))
            .sum();
        let expected = TAP_JOIN_WAIT * policy.attempts + backoff_total;
        assert!(
            expected >= Duration::from_secs(13) && expected < Duration::from_secs(14),
            "the documented bound is about 13 s: {expected:?}"
        );
        let silent = || SilentThenBusy {
            wait: TAP_JOIN_WAIT,
            spent: false,
        };
        let reopen: Reopen<SilentThenBusy> =
            Box::new(move || Box::pin(async move { Ok(silent()) }));
        let mut up = JoinRetry::new(silent(), reopen, policy);
        let start = tokio::time::Instant::now();
        assert_eq!(up.recv().await, Some(StreamItem::Text(BUSY.to_string())));
        let silence = tokio::time::Instant::now().duration_since(start);
        // The paused clock rounds each timer up by under 1 ms per step.
        assert!(
            silence >= expected && silence <= expected + Duration::from_millis(10),
            "first frame the browser sees arrives after {silence:?}, expected {expected:?}"
        );
        assert_eq!(up.recv().await, None);
    }
}

#[cfg(test)]
mod resume_query_tests {
    //! The `from` / `epoch` / `mseq` / `history` / `profile` upgrade-query
    //! grammar.

    use super::*;

    fn q(from: Option<&str>, epoch: Option<&str>, mseq: Option<&str>) -> WsQuery {
        WsQuery {
            ticket: "t".to_string(),
            from: from.map(str::to_string),
            epoch: epoch.map(str::to_string),
            mseq: mseq.map(str::to_string),
            history: None,
            profile: None,
            deflate: None,
        }
    }

    #[test]
    fn parse_resume_keeps_the_history_with_and_without_an_offset() {
        let with = |from: Option<&str>, history: &str| {
            parse_resume(&WsQuery {
                history: Some(history.to_string()),
                ..q(from, None, None)
            })
        };
        for from in [None, Some("5")] {
            let r = with(from, "2000").unwrap();
            assert_eq!(r.history, Some(2000), "from {from:?}");
            assert_eq!(r.from.is_some(), from.is_some());
            assert_eq!(with(from, "0").unwrap().history, Some(0));
            // An older browser names none: all of it, as before.
            assert_eq!(parse_resume(&q(from, None, None)).unwrap().history, None);
            for bad in ["", "-1", "all", "1.5", "4294967296"] {
                assert_eq!(with(from, bad), Err("invalid `history`"), "{bad:?}");
            }
        }
    }

    #[test]
    fn parse_resume_keeps_the_profile_with_and_without_an_offset() {
        let with = |from: Option<&str>, profile: &str| {
            parse_resume(&WsQuery {
                profile: Some(profile.to_string()),
                ..q(from, None, None)
            })
        };
        for from in [None, Some("5")] {
            let r = with(from, "phone").unwrap();
            assert_eq!(r.profile, Some(StreamProfile::Phone), "from {from:?}");
            assert_eq!(r.from.is_some(), from.is_some());
            // The default is not forwarded.
            assert_eq!(with(from, "desktop").unwrap().profile, None);
            for bad in ["", "Phone", "tablet"] {
                assert_eq!(with(from, bad), Err("invalid `profile`"), "{bad:?}");
            }
        }
    }

    #[test]
    fn parse_resume_forwards_a_well_formed_epoch_and_mseq_with_from() {
        let r = parse_resume(&q(Some("1234"), Some("0123abcd-_Z"), Some("7"))).unwrap();
        assert_eq!(r.from, Some(1234));
        assert_eq!(r.epoch.as_deref(), Some("0123abcd-_Z"));
        assert_eq!(r.mseq, Some(7));
        // A bare resume (the pre-FXEPOCH shape) is still accepted.
        let r = parse_resume(&q(Some("5"), None, None)).unwrap();
        assert_eq!((r.from, r.epoch, r.mseq), (Some(5), None, None));
    }

    #[test]
    fn parse_resume_drops_epoch_and_mseq_without_from() {
        let r = parse_resume(&q(None, Some("0123abcd"), Some("7"))).unwrap();
        assert_eq!(r, StreamResume::default(), "no offset: a full join");
    }

    #[test]
    fn parse_resume_refuses_malformed_values() {
        let long = "a".repeat(MAX_EPOCH_LEN + 1);
        for bad in ["", "a b", "a/b", "a\"b", "\u{e9}", long.as_str()] {
            assert_eq!(
                parse_resume(&q(Some("1"), Some(bad), None)),
                Err("invalid `epoch`"),
                "epoch {bad:?}"
            );
        }
        let max = "a".repeat(MAX_EPOCH_LEN);
        assert!(parse_resume(&q(Some("1"), Some(&max), None)).is_ok());
        for bad in ["", "-1", "x", "9007199254740992", "18446744073709551616"] {
            assert_eq!(
                parse_resume(&q(Some("1"), None, Some(bad))),
                Err("invalid `mseq`"),
                "mseq {bad:?}"
            );
        }
        assert_eq!(
            parse_resume(&q(Some("abc"), None, None)),
            Err("invalid `from` offset")
        );
        // Malformed values are refused even without a `from`.
        assert!(parse_resume(&q(None, Some("a b"), None)).is_err());
    }

    /// ONE epoch grammar, three implementations (kb-server here, kb-term's
    /// `wire::is_valid_epoch`, the tap's `validEpoch`): the same golden
    /// table drives all three.
    #[test]
    fn epoch_grammar_matches_the_golden_table_and_kb_terms_validator() {
        let table: serde_json::Value = serde_json::from_str(include_str!(
            "../../../kb-term/tests/fixtures/epoch-grammar.json"
        ))
        .unwrap();
        let list = |k: &str| -> Vec<String> {
            table[k]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect()
        };
        // The runner's bare-resume marker (`""`) is the tap's alone: a
        // client-supplied epoch is never empty.
        let (accept, mut reject) = (list("accept"), list("reject"));
        reject.extend(list("runner_sentinel"));
        assert!(
            accept.len() >= 8 && reject.len() >= 8,
            "table not truncated"
        );
        for e in &accept {
            assert!(
                parse_resume(&q(Some("1"), Some(e), None)).is_ok(),
                "kb-server accepts {e:?}"
            );
            assert!(kb_term::wire::is_valid_epoch(e), "kb-term accepts {e:?}");
        }
        for e in &reject {
            assert_eq!(
                parse_resume(&q(Some("1"), Some(e), None)),
                Err("invalid `epoch`"),
                "kb-server rejects {e:?}"
            );
            assert!(!kb_term::wire::is_valid_epoch(e), "kb-term rejects {e:?}");
        }
    }
}
