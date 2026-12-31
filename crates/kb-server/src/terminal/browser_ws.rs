//! The view of a shared browser (BROWSER): `GET /api/terms/{id}/browser/ws`, the
//! pictures of the page on the way from the runner to the person. The contract is
//! `docs/kb-term.md` "The socket".
//!
//! Every check runs before the upgrade, in the order of the terminal socket
//! (`ws`): the tier (a bodiless 404), the exact Origin, the caller class, `[terminal]
//! browser`, the id, the query, the slot, the ticket (used up by any try, and only
//! one minted for a browser counts), and then the runner is dialled.
//!
//! The frames of the runner go on as they came. A frame of the page goes on only
//! when it is one of the two it may send. Nothing here reads a picture, and no log
//! line says more than the terminal. A picture the page has not confirmed for
//! [`ViewTimers::got_within`] ends the socket: nobody looks at it.

use std::collections::VecDeque;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::rejection::QueryRejection;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::Message;
use axum::extract::{Path, Query, State, WebSocketUpgrade};
use axum::http::{HeaderMap, Response, StatusCode};
use axum::response::IntoResponse;
use axum::Extension;
use futures::{Sink, SinkExt, Stream, StreamExt};
use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::watch;
use tokio::time::Instant;

use super::browser::{TermBrowserSay, MAX_BROWSER_SOCKETS, MAX_CLIENT_FRAME_BYTES, VIEW_PX};
use super::browser_routes::{is_view, refused, switched_on};
use super::gate::{
    caller_class_verdict, check_origin, disabled, Problem, ERR_TERMINAL_ORIGIN_REFUSED,
};
use super::runner_client::{decode_envelopes, RunnerError, ENV_BINARY, ENV_TEXT};
use super::ticket::{consume_ticket, TicketFor};
use super::wire::{RunnerReply, RunnerRequest};
use super::ws::{
    reserve_slot, send_close, shutdown_fired, socket_cap, ticket_forbidden, CLOSE_IDLE,
    CLOSE_NORMAL, CLOSE_RESTART, CLOSE_SLOW_CONSUMER, CLOSE_UPSTREAM, IDLE_CLOSE_AFTER, PING_EVERY,
    SLOW_CONSUMER_AFTER, TAP_STUCK_AFTER,
};
use crate::middleware::Identity;
use crate::routes::terms::{
    bad_request, no_store, runner_bad_reply, runner_down, runner_for, terminal_exists,
};
use crate::state::KbHandles;

/// The page sent a text frame that is none of the two.
const CLOSE_POLICY: u16 = 1008;
/// What axum reads of one message at most: over [`MAX_CLIENT_FRAME_BYTES`], so
/// that a frame that is too long gets its close code.
const MAX_READ_BYTES: usize = 4 * 1024;

/// The query of the upgrade.
#[derive(Deserialize)]
pub struct ViewQuery {
    ticket: String,
    w: u16,
    h: u16,
}

/// The connection to the runner: envelopes (length, kind, body) without a
/// viewer id in the body.
struct ViewLine<R, W> {
    read: R,
    write: W,
    /// Bytes that are no whole envelope yet.
    buf: VecDeque<u8>,
    whole: VecDeque<(u8, Vec<u8>)>,
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> ViewLine<R, W> {
    fn new(read: R, write: W, first: Vec<u8>) -> Self {
        Self {
            read,
            write,
            buf: first.into(),
            whole: VecDeque::new(),
        }
    }

    /// The next frame, or `None` at the end and for anything that is no
    /// envelope. Cancel-safe: it waits only for its read, and keeps what it read.
    async fn recv(&mut self) -> Option<Message> {
        let mut chunk = [0u8; 16 * 1024];
        loop {
            while let Some((kind, body)) = self.whole.pop_front() {
                match kind {
                    ENV_BINARY => return Some(Message::Binary(body.into())),
                    ENV_TEXT => {
                        return String::from_utf8(body)
                            .ok()
                            .map(|t| Message::Text(t.into()))
                    }
                    // A control envelope is not for the page.
                    _ => {}
                }
            }
            let mut whole = Vec::new();
            decode_envelopes(&mut self.buf, &mut whole).ok()?;
            if !whole.is_empty() {
                self.whole.extend(whole);
                continue;
            }
            match self.read.read(&mut chunk).await {
                Ok(0) | Err(_) => return None,
                Ok(n) => self.buf.extend(&chunk[..n]),
            }
        }
    }

    async fn send(&mut self, text: &str) -> std::io::Result<()> {
        let mut out = Vec::with_capacity(5 + text.len());
        out.extend_from_slice(&(1 + text.len() as u32).to_be_bytes());
        out.push(ENV_TEXT);
        out.extend_from_slice(text.as_bytes());
        self.write.write_all(&out).await
    }
}

/// How long things may take. The same for every view; a test names its own.
#[derive(Debug, Clone, Copy)]
struct ViewTimers {
    ping_every: Duration,
    idle_close_after: Duration,
    /// A picture that is not on the screen of the page after this long.
    got_within: Duration,
    /// The runner is a local socket: one that takes nothing for so long is stuck.
    runner_stuck_after: Duration,
}

impl Default for ViewTimers {
    fn default() -> Self {
        Self {
            ping_every: PING_EVERY,
            idle_close_after: IDLE_CLOSE_AFTER,
            got_within: SLOW_CONSUMER_AFTER,
            runner_stuck_after: TAP_STUCK_AFTER,
        }
    }
}

/// A frame of the page, or `None` for one it may not send.
fn say_of(text: &str) -> Option<TermBrowserSay> {
    if text.len() > MAX_CLIENT_FRAME_BYTES {
        return None;
    }
    let say = serde_json::from_str(text).ok()?;
    match say {
        TermBrowserSay::Size { w, h } if !VIEW_PX.contains(&w) || !VIEW_PX.contains(&h) => None,
        say => Some(say),
    }
}

/// `GET /api/terms/{id}/browser/ws?ticket=&w=&h=`.
pub async fn upgrade(
    State(state): State<Arc<KbHandles>>,
    Path(id): Path<String>,
    q: Result<Query<ViewQuery>, QueryRejection>,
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
    if let Err(e) = switched_on(&state, &id).await {
        return e;
    }
    let Query(ViewQuery { ticket, w, h }) = match q {
        Ok(q) => q,
        Err(_) => return bad_request("the view needs `ticket`, `w` and `h`"),
    };
    if !VIEW_PX.contains(&w) || !VIEW_PX.contains(&h) {
        return bad_request("a view has 160 to 2560 pixels each way");
    }
    let ws = match ws {
        Ok(ws) => ws,
        Err(rejection) => return no_store(rejection.into_response()),
    };
    // The slot first: a full house uses up no ticket.
    let Some(slot) = reserve_slot(&state.terminals.browser_sockets, MAX_BROWSER_SOCKETS) else {
        return socket_cap();
    };
    if !consume_ticket(&state, TicketFor::Browser, &ticket, &id, &identity.user) {
        return ticket_forbidden();
    }
    let line = match open(&state, &id, w, h).await {
        Ok(line) => line,
        Err(refusal) => return refusal,
    };
    // Before the upgrade: a socket that comes after the shutdown closes at once.
    let shutdown = state.shutdown.subscribe();
    ws.max_message_size(MAX_READ_BYTES)
        .on_upgrade(move |socket| async move {
            let (sink, stream) = socket.split();
            let ended = async { matches!(terminal_exists(&state, &id).await, Ok(false)) };
            run_view(sink, stream, line, shutdown, ViewTimers::default(), ended).await;
            drop(slot);
        })
}

/// Dial the view, or say why there is none.
async fn open(
    state: &Arc<KbHandles>,
    id: &str,
    w: u16,
    h: u16,
) -> Result<ViewLine<OwnedReadHalf, OwnedWriteHalf>, Response<Body>> {
    let runner = runner_for(state).await;
    let req = RunnerRequest::BrowserView {
        id: id.to_string(),
        w,
        h,
    };
    let (reply, first, conn) = runner.splice(&req).await.map_err(|e| match e {
        RunnerError::Unavailable | RunnerError::Timeout => runner_down(),
        RunnerError::TooLarge | RunnerError::BadReply => runner_bad_reply(),
    })?;
    match reply {
        RunnerReply::Err { code, message } => Err(refused(&code, &message)),
        RunnerReply::Ok { data } if data["view"].as_str().is_some_and(is_view) => {
            let (read, write) = conn.into_split();
            Ok(ViewLine::new(read, write, first))
        }
        RunnerReply::Ok { .. } => Err(runner_bad_reply()),
    }
}

/// The view, until one of the two sides ends it. `ended` is asked once, when the
/// runner hung up: whether that was because the terminal is gone.
async fn run_view<Si, St, R, W>(
    mut sink: Si,
    mut page: St,
    mut line: ViewLine<R, W>,
    mut shutdown: watch::Receiver<bool>,
    timers: ViewTimers,
    ended: impl Future<Output = bool>,
) where
    Si: Sink<Message> + Unpin,
    <Si as Sink<Message>>::Error: std::fmt::Debug,
    St: Stream<Item = Result<Message, axum::Error>> + Unpin,
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut last_seen = Instant::now();
    // The oldest picture the page has not confirmed.
    let mut unseen: Option<Instant> = None;
    let mut ping = tokio::time::interval(timers.ping_every);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ping.tick().await;
    let (code, why) = loop {
        let late = unseen.unwrap_or(last_seen) + timers.got_within;
        tokio::select! {
            biased;
            _ = shutdown_fired(&mut shutdown) => break (CLOSE_RESTART, "service restart"),
            frame = page.next() => {
                let Some(Ok(frame)) = frame else { return };
                last_seen = Instant::now();
                let text = match frame {
                    Message::Ping(_) | Message::Pong(_) => continue,
                    Message::Close(_) => return,
                    Message::Binary(_) => break (CLOSE_POLICY, "not a frame of this socket"),
                    Message::Text(text) => text,
                };
                match say_of(&text) {
                    None => break (CLOSE_POLICY, "not a frame of this socket"),
                    Some(TermBrowserSay::Got { .. }) => unseen = None,
                    Some(TermBrowserSay::Size { .. }) => {}
                }
                let sent = tokio::time::timeout(timers.runner_stuck_after, line.send(&text)).await;
                if !matches!(sent, Ok(Ok(()))) {
                    break (CLOSE_UPSTREAM, "upstream closed");
                }
            }
            item = line.recv() => {
                let Some(item) = item else {
                    let gone = tokio::select! {
                        _ = shutdown_fired(&mut shutdown) => break (CLOSE_RESTART, "service restart"),
                        gone = ended => gone,
                    };
                    break if gone {
                        (CLOSE_NORMAL, "normal")
                    } else {
                        (CLOSE_UPSTREAM, "upstream closed")
                    };
                };
                let picture = matches!(item, Message::Binary(_));
                tokio::select! {
                    biased;
                    _ = shutdown_fired(&mut shutdown) => break (CLOSE_RESTART, "service restart"),
                    sent = tokio::time::timeout(timers.got_within, sink.send(item)) => match sent {
                        Ok(Ok(())) => {}
                        Ok(Err(_)) => return,
                        Err(_) => break (CLOSE_SLOW_CONSUMER, "slow consumer"),
                    },
                }
                if picture && unseen.is_none() {
                    unseen = Some(Instant::now());
                }
            }
            _ = tokio::time::sleep_until(late), if unseen.is_some() => {
                break (CLOSE_SLOW_CONSUMER, "slow consumer");
            }
            _ = ping.tick() => {
                if last_seen.elapsed() >= timers.idle_close_after {
                    break (CLOSE_IDLE, "idle");
                }
                let _ = tokio::time::timeout(
                    Duration::from_millis(500),
                    sink.send(Message::Ping(Bytes::new())),
                )
                .await;
            }
        }
    };
    send_close(&mut sink, code, why).await;
}

#[cfg(test)]
mod tests {
    //! The view between two ends in memory, under a clock that stands still
    //! until everybody waits.

    use super::*;
    use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
    use tokio::io::{duplex, split, DuplexStream, ReadHalf, WriteHalf};

    fn envelope(kind: u8, body: &[u8]) -> Vec<u8> {
        let mut out = (1 + body.len() as u32).to_be_bytes().to_vec();
        out.push(kind);
        out.extend_from_slice(body);
        out
    }

    struct Ends {
        /// What the page sends.
        page: UnboundedSender<Result<Message, axum::Error>>,
        /// What the page gets.
        got: UnboundedReceiver<Message>,
        runner: DuplexStream,
        down: watch::Sender<bool>,
        view: tokio::task::JoinHandle<()>,
    }

    impl Ends {
        fn start(first: Vec<u8>, gone: bool) -> Self {
            let (page, from_page) = unbounded();
            let (to_page, got) = unbounded();
            let (runner, ours) = duplex(64 * 1024);
            let (read, write): (ReadHalf<DuplexStream>, WriteHalf<DuplexStream>) = split(ours);
            let (down, shutdown) = watch::channel(false);
            let line = ViewLine::new(read, write, first);
            let view = tokio::spawn(run_view(
                to_page,
                from_page,
                line,
                shutdown,
                ViewTimers::default(),
                async move { gone },
            ));
            Self {
                page,
                got,
                runner,
                down,
                view,
            }
        }

        fn say(&self, text: &str) {
            self.page
                .unbounded_send(Ok(Message::Text(text.to_string().into())))
                .unwrap();
        }

        /// The next frame that is no ping.
        async fn next(&mut self) -> Message {
            loop {
                match self.got.next().await.expect("the view goes on") {
                    Message::Ping(_) => {}
                    other => return other,
                }
            }
        }

        async fn close_code(&mut self) -> u16 {
            loop {
                if let Message::Close(frame) = self.next().await {
                    return frame.expect("a close says why").code;
                }
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn frames_pass_unchanged_and_whole_in_their_order() {
        let picture = vec![9u8; 100_000];
        let mut all = envelope(ENV_TEXT, br#"{"t":"state"}"#);
        all.extend(envelope(ENV_BINARY, &picture));
        // The first frame and a part of the second come with the reply line.
        let rest = all.split_off(60);
        let mut ends = Ends::start(all, false);
        ends.runner.write_all(&rest).await.unwrap();
        assert_eq!(
            ends.next().await,
            Message::Text(r#"{"t":"state"}"#.to_string().into())
        );
        assert_eq!(ends.next().await, Message::Binary(picture.into()));
        ends.say(r#"{"t":"got","frame":1}"#);
        let want = envelope(ENV_TEXT, br#"{"t":"got","frame":1}"#);
        let mut sent = vec![0u8; want.len()];
        ends.runner.read_exact(&mut sent).await.unwrap();
        assert_eq!(sent, want);
    }

    #[tokio::test(start_paused = true)]
    async fn a_page_may_send_two_kinds_of_frame_and_nothing_else() {
        let long = format!(r#"{{"t":"got","frame":1{}}}"#, " ".repeat(256));
        for bad in [
            "hello",
            r#"{"t":"input","text":"x"}"#,
            r#"{"t":"size","w":10,"h":900}"#,
            r#"{"t":"got","frame":1,"more":1}"#,
            long.as_str(),
        ] {
            let mut ends = Ends::start(Vec::new(), false);
            ends.say(bad);
            assert_eq!(ends.close_code().await, CLOSE_POLICY, "{bad}");
            // The runner saw none of it.
            ends.view.await.unwrap();
            let mut seen = Vec::new();
            ends.runner.read_to_end(&mut seen).await.unwrap();
            assert!(seen.is_empty(), "{bad}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_picture_nobody_confirms_ends_the_view_after_thirty_seconds() {
        let mut ends = Ends::start(envelope(ENV_BINARY, &[1; 32]), false);
        let from = Instant::now();
        // The page lives: it answers the pings, and says its size.
        ends.say(r#"{"t":"size","w":800,"h":600}"#);
        assert_eq!(ends.close_code().await, CLOSE_SLOW_CONSUMER);
        assert_eq!(from.elapsed().as_secs(), SLOW_CONSUMER_AFTER.as_secs());
        // One that is confirmed does not: the view then ends for its silence.
        let mut ends = Ends::start(envelope(ENV_BINARY, &[1; 32]), false);
        let from = Instant::now();
        assert!(matches!(ends.next().await, Message::Binary(_)));
        ends.say(r#"{"t":"got","frame":1}"#);
        assert_eq!(ends.close_code().await, CLOSE_IDLE);
        assert!(from.elapsed() >= IDLE_CLOSE_AFTER);
    }

    #[tokio::test(start_paused = true)]
    async fn the_end_of_the_runner_says_whether_the_terminal_is_gone() {
        for (gone, code) in [(true, CLOSE_NORMAL), (false, CLOSE_UPSTREAM)] {
            let mut ends = Ends::start(Vec::new(), gone);
            ends.runner.shutdown().await.unwrap();
            assert_eq!(ends.close_code().await, code);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_restart_closes_1012() {
        let mut ends = Ends::start(Vec::new(), false);
        ends.down.send(true).unwrap();
        assert_eq!(ends.close_code().await, CLOSE_RESTART);
    }
}
