//! Push messages: a device is told that a terminal needs the operator while no
//! page of kb is open on it.
//!
//! A browser that turned it on in Settings > Terminal gives its subscription
//! to the daemon ([`store`]). [`spawn`] follows `session.state`, the same facts
//! the open page works on, and sends one message when a session in a terminal
//! asks something, and, where the device wants that too, when its turn ends.
//! After a restart of the machine it sends one that says how many terminals can
//! be reopened.
//!
//! * A message says a kind, the terminal's id, its name and its project. Never
//!   the question, a command, an answer or any other text of the session.
//! * It is encrypted for that browser ([`crypto`]): the push service of the
//!   browser's maker carries it and sees only that something was sent, and when.
//! * [`SETTLE`] passes between the event and the message, and the session is
//!   looked at again: a question answered meanwhile at the desk is no message.
//! * Nothing is sent, and nothing is dialled, before a device was registered.
//!
//! Routes (`/api/term-push[/{id}[/test]]`, beside `/api/term-launches`) are
//! terminal-tier routes: every handler runs [`gate`] or [`gate_read`] first.

pub(crate) mod crypto;
pub(crate) mod send;
pub(crate) mod store;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Path as AxPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use kb_core::paths::KbPaths;
use kb_core::sessions::live::LiveState;
use kb_core::terminal_pause::wire::TermEndReason;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::error::RecvError;
use tokio::task::{JoinHandle, JoinSet};

use super::gate::{gate, gate_read};
use super::prompts::{bad_request, no_store, parse_body, problem};
use super::wire::{RunnerReply, RunnerRequest};
use crate::middleware::Identity;
use crate::state::KbHandles;
use crypto::Sender;
use send::{Delivery, Outcome, Reach};
use store::{Book, Device, NewDevice, StoreError};

/// How long an event has to last before a device is told.
const SETTLE: Duration = Duration::from_secs(8);
/// A question of a session never seen before is news only when it is this
/// young: after a restart the daemon learns again of questions that wait.
const FRESH_SECS: i64 = 60;
/// Sessions remembered; over it all are forgotten, which can cost a message.
const SEEN_CAP: usize = 1024;
/// The push service keeps a question for a device that is off this long, and
/// the end of a turn.
const KEEP_ASK_SECS: u32 = 4 * 3600;
const KEEP_FINISHED_SECS: u32 = 3600;
/// Longest name and project in a message, in characters.
const NAME_CHARS: usize = 80;
const PROJECT_CHARS: usize = 40;

/// `urn:kb:errors:bad-push-device` — not a usable subscription (400).
pub(crate) const ERR_BAD_PUSH_DEVICE: &str = "urn:kb:errors:bad-push-device";
/// `urn:kb:errors:push-devices-full` — `MAX_DEVICES` are registered (409).
pub(crate) const ERR_PUSH_FULL: &str = "urn:kb:errors:push-devices-full";
/// `urn:kb:errors:push-device-not-found` — no such device (404).
pub(crate) const ERR_PUSH_NOT_FOUND: &str = "urn:kb:errors:push-device-not-found";
/// `urn:kb:errors:push-corrupt` — the file is unreadable or has an unknown
/// schema; it is left untouched (500).
pub(crate) const ERR_PUSH_CORRUPT: &str = "urn:kb:errors:push-corrupt";
/// `urn:kb:errors:push-io` — the file could not be read or written (500).
pub(crate) const ERR_PUSH_IO: &str = "urn:kb:errors:push-io";

// ---------------------------------------------------------------------------
// Wire types
// ---------------------------------------------------------------------------

// (Plain comments, not doc comments: ts-rs would copy a doc comment into the
// generated TS files.)

// `GET /api/term-push`: what a browser subscribes with, and who did.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct TermPush {
    pub public_key: String,
    pub devices: Vec<TermPushDevice>,
}

// One device. Its address and keys stay with the daemon.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct TermPushDevice {
    pub id: String,
    pub name: String,
    pub finished: bool,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub created_unix: i64,
}

// `POST` body: a `PushSubscription` and what the device wants to hear of.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermPushAdd {
    pub name: String,
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    pub finished: bool,
}

// The answer to a `POST`: the id under which this browser is registered.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct TermPushAdded {
    pub id: String,
}

// The answer to a test message. `accepted`: the push service took it; `gone`:
// the subscription is over and the device was forgotten; `refused`,
// `unreachable`: it was not taken. `status` is the answer of a push service that refused.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TermPushOutcome {
    Accepted,
    Gone,
    Refused,
    Unreachable,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct TermPushTest {
    pub outcome: TermPushOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub status: Option<u16>,
}

/// What a device is told. The service worker (`web/public/push-sw.js`) makes
/// the sentence of it.
#[derive(Debug, PartialEq, Eq, Serialize)]
struct Message<'a> {
    v: u8,
    kind: Kind,
    /// Absent in a test, after a restart and when a timer started none.
    #[serde(skip_serializing_if = "Option::is_none")]
    term: Option<&'a str>,
    /// After a restart: how many terminals can be reopened.
    #[serde(skip_serializing_if = "Option::is_none")]
    count: Option<usize>,
    name: String,
    project: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Asks,
    Finished,
    Restarted,
    /// A saved launch with a timer did not start.
    Notstarted,
    /// It started, and its first message did not go.
    Unsent,
    Test,
}

// ---------------------------------------------------------------------------
// What is news
// ---------------------------------------------------------------------------

/// One thing a device may have to be told.
#[derive(Debug, Clone, PartialEq, Eq)]
struct News {
    kind: Kind,
    session: String,
    project: String,
}

#[derive(Debug, Clone, Copy)]
struct Was {
    blocked: bool,
    working: bool,
}

/// What each session was at its last `session.state`.
#[derive(Default)]
struct Seen(HashMap<String, Was>);

impl Seen {
    fn judge(&mut self, payload: &serde_json::Value, now_unix: i64) -> Option<News> {
        let session = payload.get("session_id")?.as_str()?;
        let state: LiveState = serde_json::from_value(payload.get("state")?.clone()).ok()?;
        let blocked = payload.get("blocked").and_then(|b| b.as_bool()) == Some(true);
        let since = payload
            .get("since_unix")
            .and_then(|s| s.as_i64())
            .unwrap_or(0);
        let over = matches!(state, LiveState::Finished | LiveState::PresumedEnded);
        let was = if over {
            self.0.remove(session)
        } else {
            if self.0.len() >= SEEN_CAP && !self.0.contains_key(session) {
                self.0.clear();
            }
            let working = matches!(state, LiveState::Working | LiveState::Stalled);
            self.0.insert(session.to_string(), Was { blocked, working })
        };
        let kind = match was {
            _ if over => None,
            Some(w) if blocked => (!w.blocked).then_some(Kind::Asks),
            None if blocked => (now_unix - since <= FRESH_SECS).then_some(Kind::Asks),
            Some(w) => (w.working && state == LiveState::Waiting).then_some(Kind::Finished),
            None => None,
        }?;
        Some(News {
            kind,
            session: session.to_string(),
            project: payload
                .get("project")
                .and_then(|p| p.as_str())
                .unwrap_or_default()
                .to_string(),
        })
    }
}

fn clip(text: &str, chars: usize) -> String {
    let clean: String = text.chars().filter(|c| !c.is_control()).collect();
    let clean = clean.trim();
    if clean.chars().count() <= chars {
        return clean.to_string();
    }
    let mut cut: String = clean.chars().take(chars - 1).collect();
    cut.push('…');
    cut
}

// ---------------------------------------------------------------------------
// The task
// ---------------------------------------------------------------------------

/// Follow the sessions and tell the registered devices. One task for the
/// daemon's life; it ends with the shutdown watch, and what still waits then is
/// dropped.
pub(crate) fn spawn(state: Arc<KbHandles>) -> JoinHandle<()> {
    let mut rx = state.bus.subscribe();
    let mut shutdown = state.shutdown.subscribe();
    tokio::spawn(async move {
        let mut seen = Seen::default();
        let mut waiting = JoinSet::new();
        let mut restart_told = false;
        loop {
            let env = tokio::select! {
                _ = shutdown.wait_for(|&d| d) => break,
                Some(_) = waiting.join_next() => continue,
                r = rx.recv() => match r {
                    Ok(env) => env,
                    Err(RecvError::Lagged(n)) => {
                        tracing::warn!(skipped = n, "push: events were missed");
                        continue;
                    }
                    Err(RecvError::Closed) => break,
                },
            };
            if env.type_ == "term.ended" && !restart_told && is_restart(&env.payload) {
                // The terminals of a restart end in one burst, once in the
                // daemon's life: the message waits for all of them.
                restart_told = true;
                let owner = Arc::clone(&state);
                waiting.spawn(async move {
                    tokio::time::sleep(SETTLE).await;
                    tell_restarted(&owner).await;
                });
            }
            if env.type_ != "session.state" {
                continue;
            }
            if let Some(news) = seen.judge(&env.payload, now_unix()) {
                let owner = Arc::clone(&state);
                waiting.spawn(async move {
                    tokio::time::sleep(SETTLE).await;
                    tell(&owner, news).await;
                });
            }
        }
    })
}

fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

/// The terminal the news is about, when it is still true.
fn still_true(state: &KbHandles, news: &News) -> Option<String> {
    let now = now_unix();
    let term = state.live_registry.term_for_session(&news.session, now)?;
    let gate = state.live_registry.term_gate(&term, now);
    let holds = match news.kind {
        Kind::Asks => gate.blocked,
        Kind::Finished => !gate.blocked && gate.state == Some(LiveState::Waiting),
        Kind::Restarted | Kind::Notstarted | Kind::Unsent | Kind::Test => false,
    };
    holds.then_some(term)
}

async fn tell(state: &Arc<KbHandles>, news: News) {
    if !state.config.read().await.terminal.enabled() {
        return;
    }
    let Some(term) = still_true(state, &news) else {
        return;
    };
    let Ok(Ok(Some(Book { sender, devices }))) = with_file(state, store::read).await else {
        return;
    };
    let devices: Vec<Device> = devices
        .into_iter()
        .filter(|d| news.kind == Kind::Asks || d.finished)
        .collect();
    if devices.is_empty() {
        return;
    }
    let message = Message {
        v: 1,
        kind: news.kind,
        term: Some(&term),
        count: None,
        name: clip(&name_of(state, &term, &news.session).await, NAME_CHARS),
        project: clip(&news.project, PROJECT_CHARS),
    };
    let delivery = Delivery {
        keep_secs: match news.kind {
            Kind::Asks => KEEP_ASK_SECS,
            _ => KEEP_FINISHED_SECS,
        },
        topic: &term,
    };
    post(state, &sender, devices, &message, delivery).await;
}

fn is_restart(payload: &serde_json::Value) -> bool {
    payload.get("reason").and_then(|r| r.as_str()) == Some(TermEndReason::HostRestart.as_str())
}

/// Every device that gets messages hears of a restart: nothing runs until
/// somebody reopens the terminals.
async fn tell_restarted(state: &Arc<KbHandles>) {
    let count = super::pause::view(state)
        .records()
        .filter_map(|r| r.ended_wire())
        .filter(|e| e.reason == TermEndReason::HostRestart && e.resume.available)
        .count();
    if count == 0 {
        return;
    }
    let Ok(Ok(Some(Book { sender, devices }))) = with_file(state, store::read).await else {
        return;
    };
    let message = Message {
        v: 1,
        kind: Kind::Restarted,
        term: None,
        count: Some(count),
        name: String::new(),
        project: String::new(),
    };
    let delivery = Delivery {
        keep_secs: KEEP_ASK_SECS,
        topic: "restarted",
    };
    post(state, &sender, devices, &message, delivery).await;
}

/// Every device that gets messages hears of a timed launch that did not go as
/// wanted: nobody was there to see it. `name` is the one of the saved launch.
pub(super) async fn tell_timer(
    state: &Arc<KbHandles>,
    name: &str,
    term: Option<&str>,
    started: bool,
) {
    if !state.config.read().await.terminal.enabled() {
        return;
    }
    let Ok(Ok(Some(Book { sender, devices }))) = with_file(state, store::read).await else {
        return;
    };
    let message = Message {
        v: 1,
        kind: if started {
            Kind::Unsent
        } else {
            Kind::Notstarted
        },
        term,
        count: None,
        name: clip(name, NAME_CHARS),
        project: String::new(),
    };
    let delivery = Delivery {
        keep_secs: KEEP_ASK_SECS,
        topic: term.unwrap_or("timer"),
    };
    post(state, &sender, devices, &message, delivery).await;
}

/// One message to each device. A device whose subscription is over is forgotten.
async fn post(
    state: &Arc<KbHandles>,
    sender: &Sender,
    devices: Vec<Device>,
    message: &Message<'_>,
    delivery: Delivery<'_>,
) {
    let Ok(message) = serde_json::to_vec(message) else {
        return;
    };
    let now = now_unix();
    let mut sends = Vec::with_capacity(devices.len());
    for device in &devices {
        sends.push(send::send(
            device,
            sender,
            &message,
            delivery,
            now,
            Reach::Public,
        ));
    }
    let sent = futures::future::join_all(sends).await;
    let gone: Vec<String> = devices
        .into_iter()
        .zip(sent)
        .filter(|(_, outcome)| *outcome == Outcome::Gone)
        .map(|(d, _)| d.id)
        .collect();
    if !gone.is_empty() {
        tracing::info!(
            devices = gone.len(),
            "push: forgot devices whose subscription is over"
        );
        let _ = change(state, move |paths| store::remove(paths, &gone)).await;
    }
}

/// The name the operator knows the terminal by: the label, else the session's
/// title, else the agent.
async fn name_of(state: &Arc<KbHandles>, term: &str, session: &str) -> String {
    let row = state
        .live_registry
        .snapshot(now_unix())
        .into_iter()
        .map(|(row, _, _)| row)
        .find(|row| row.session_id == session);
    if let Some(label) = label_of(state, term).await {
        return label;
    }
    let title = row.as_ref().and_then(|r| r.title.clone());
    let title = title.filter(|t| !t.trim().is_empty());
    title
        .or(row.map(|r| r.harness))
        .unwrap_or_else(|| "A terminal".to_string())
}

async fn label_of(state: &Arc<KbHandles>, term: &str) -> Option<String> {
    let runner = {
        let cfg = state.config.read().await;
        super::runner_client::UnixRunner::new(
            cfg.terminal.resolved_runner_socket(),
            Duration::from_millis(500),
        )
    };
    let Ok(RunnerReply::Ok { data }) = runner.call(&RunnerRequest::List {}).await else {
        return None;
    };
    let item = crate::routes::terms::parse_term_items(&data)?
        .into_iter()
        .find(|t| t.id == term)?;
    let label = item.extra.get("label")?.as_str()?.trim();
    (!label.is_empty()).then(|| label.to_string())
}

// ---------------------------------------------------------------------------
// The file, off the runtime
// ---------------------------------------------------------------------------

/// A read. A rename is atomic, so no lock is taken.
async fn with_file<T: Send + 'static>(
    state: &Arc<KbHandles>,
    f: impl FnOnce(&KbPaths) -> T + Send + 'static,
) -> Result<T, tokio::task::JoinError> {
    let paths = Arc::clone(&state.paths);
    tokio::task::spawn_blocking(move || f(&paths)).await
}

/// A load-modify-write, to its end in a detached task: a client that goes away
/// never leaves half of one, and two never meet.
async fn change<T: Send + 'static>(
    state: &Arc<KbHandles>,
    f: impl FnOnce(&KbPaths) -> Result<T, StoreError> + Send + 'static,
) -> Result<T, StoreError> {
    let owner = Arc::clone(state);
    let task = tokio::spawn(async move {
        let _guard = owner.terminals.push_lock.lock().await;
        with_file(&owner, f).await
    });
    match task.await {
        Ok(Ok(done)) => done,
        _ => Err(StoreError::Io),
    }
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

fn refused(e: StoreError) -> Response<Body> {
    let internal = StatusCode::INTERNAL_SERVER_ERROR;
    match e {
        StoreError::BadDevice(why) => {
            problem(ERR_BAD_PUSH_DEVICE, StatusCode::BAD_REQUEST, "Bad Request", why)
        }
        StoreError::Full => problem(
            ERR_PUSH_FULL,
            StatusCode::CONFLICT,
            "Conflict",
            "there are already 20 devices; remove one first",
        ),
        StoreError::NotFound => {
            problem(ERR_PUSH_NOT_FOUND, StatusCode::NOT_FOUND, "Not Found", "no such device")
        }
        StoreError::Corrupt => problem(
            ERR_PUSH_CORRUPT,
            internal,
            "Internal Server Error",
            "the list of devices is unreadable or has an unknown schema; the file was left untouched",
        ),
        StoreError::Io => problem(
            ERR_PUSH_IO,
            internal,
            "Internal Server Error",
            "the list of devices could not be read or written",
        ),
    }
}

fn answer<T: Serialize>(status: StatusCode, body: T) -> Response<Body> {
    no_store((status, axum::Json(body)).into_response())
}

/// `GET /api/term-push` — the key to subscribe with (made at the first call)
/// and the devices.
pub async fn list(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    match change(&state, store::read_or_create).await {
        Err(e) => refused(e),
        Ok(book) => answer(
            StatusCode::OK,
            TermPush {
                public_key: book.sender.public_key(),
                devices: book
                    .devices
                    .into_iter()
                    .map(|d| TermPushDevice {
                        id: d.id,
                        name: d.name,
                        finished: d.finished,
                        created_unix: d.created_unix,
                    })
                    .collect(),
            },
        ),
    }
}

/// `POST /api/term-push` — register this browser, or change what it wants.
pub async fn add(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let new: TermPushAdd = match parse_body(&body) {
        Ok(p) => p,
        Err(e) => return e,
    };
    let new = NewDevice {
        name: new.name,
        endpoint: new.endpoint,
        p256dh: new.p256dh,
        auth: new.auth,
        finished: new.finished,
    };
    match change(&state, move |paths| store::add(paths, new, now_unix())).await {
        Ok(id) => answer(StatusCode::OK, TermPushAdded { id }),
        Err(e) => refused(e),
    }
}

/// `DELETE /api/term-push/{id}` — forget a device.
pub async fn delete(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    AxPath(id): AxPath<String>,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !store::is_device_id(&id) {
        return bad_request("invalid device id");
    }
    match change(&state, move |paths| store::remove(paths, &[id])).await {
        Ok(true) => no_store(StatusCode::NO_CONTENT.into_response()),
        Ok(false) => refused(StoreError::NotFound),
        Err(e) => refused(e),
    }
}

/// `POST /api/term-push/{id}/test` — send that device a test message now.
pub async fn test(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    AxPath(id): AxPath<String>,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !store::is_device_id(&id) {
        return bad_request("invalid device id");
    }
    let book = match with_file(&state, store::read).await {
        Ok(Ok(Some(book))) => book,
        Ok(Ok(None)) => return refused(StoreError::NotFound),
        Ok(Err(e)) => return refused(e),
        Err(_) => return refused(StoreError::Io),
    };
    let Some(device) = book.devices.iter().find(|d| d.id == id) else {
        return refused(StoreError::NotFound);
    };
    let message = Message {
        v: 1,
        kind: Kind::Test,
        term: None,
        count: None,
        name: String::new(),
        project: String::new(),
    };
    let Ok(message) = serde_json::to_vec(&message) else {
        return refused(StoreError::Io);
    };
    let delivery = Delivery {
        keep_secs: 60,
        topic: "test",
    };
    let outcome = send::send(
        device,
        &book.sender,
        &message,
        delivery,
        now_unix(),
        Reach::Public,
    )
    .await;
    if outcome == Outcome::Gone {
        if let Err(e) = change(&state, move |paths| store::remove(paths, &[id])).await {
            return refused(e);
        }
    }
    let (outcome, status) = match outcome {
        Outcome::Accepted => (TermPushOutcome::Accepted, None),
        Outcome::Gone => (TermPushOutcome::Gone, None),
        Outcome::Refused(status) => (TermPushOutcome::Refused, Some(status)),
        Outcome::Unreachable => (TermPushOutcome::Unreachable, None),
    };
    answer(StatusCode::OK, TermPushTest { outcome, status })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(state: &str, blocked: bool, since: i64) -> serde_json::Value {
        serde_json::json!({
            "session_id": "s1", "state": state, "blocked": blocked,
            "since_unix": since, "project": "demo", "request_kind": "question",
        })
    }

    /// The kinds of news in a run of `(state, blocked)` events at one moment.
    fn kinds(events: &[(&str, bool)]) -> Vec<Option<Kind>> {
        let mut seen = Seen::default();
        events
            .iter()
            .map(|(s, b)| seen.judge(&event(s, *b, 1_000), 1_000).map(|n| n.kind))
            .collect()
    }

    #[test]
    fn a_question_is_news_once_and_the_end_of_a_turn_after_work() {
        assert_eq!(
            kinds(&[
                ("working", false),
                ("working", true),
                ("working", true),
                ("working", false),
                ("working", true),
                ("waiting", false),
                ("waiting", false),
            ]),
            [
                None,
                Some(Kind::Asks),
                None,
                None,
                Some(Kind::Asks),
                Some(Kind::Finished),
                None,
            ]
        );
    }

    #[test]
    fn a_session_that_ended_or_was_never_seen_at_work_is_no_news() {
        assert_eq!(kinds(&[("waiting", false)]), [None]);
        assert_eq!(
            kinds(&[("working", false), ("finished", false)]),
            [None, None]
        );
        assert_eq!(kinds(&[("working", false), ("cold", false)]), [None, None]);
        // Its next life starts from nothing.
        assert_eq!(
            kinds(&[("working", false), ("finished", false), ("waiting", false)]),
            [None, None, None]
        );
    }

    /// After a restart the daemon learns again of the questions that wait.
    #[test]
    fn an_old_question_of_an_unknown_session_is_no_news() {
        let old = event("working", true, 1_000);
        assert_eq!(Seen::default().judge(&old, 1_000 + FRESH_SECS + 1), None);
        let news = Seen::default().judge(&old, 1_000 + FRESH_SECS).unwrap();
        assert_eq!((news.kind, news.project.as_str()), (Kind::Asks, "demo"));
    }

    #[test]
    fn what_is_not_a_session_state_is_passed_over() {
        let mut seen = Seen::default();
        for payload in [
            serde_json::json!({}),
            serde_json::json!({"session_id": "s1"}),
            serde_json::json!({"session_id": "s1", "state": "synthetic"}),
        ] {
            assert_eq!(seen.judge(&payload, 1), None);
        }
    }

    /// The whole of what leaves the host.
    #[test]
    fn a_message_is_a_kind_a_terminal_and_its_name() {
        let message = Message {
            v: 1,
            kind: Kind::Asks,
            term: Some("t1"),
            count: None,
            name: clip("Synthetic\u{1b}[31m task", NAME_CHARS),
            project: clip(&"p".repeat(90), PROJECT_CHARS),
        };
        let value = serde_json::to_value(&message).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "v": 1, "kind": "asks", "term": "t1",
                "name": "Synthetic[31m task", "project": format!("{}…", "p".repeat(39)),
            })
        );
    }
}
