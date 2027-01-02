//! Push messages: a device is told that a terminal needs the operator while no
//! page of kb is open on it.
//!
//! A browser that turned it on in Settings > Terminal gives its subscription
//! to the daemon ([`store`]). [`spawn`] follows `session.state`, the same facts
//! the open page works on, and sends one message when a session in a terminal
//! asks something, and, where the device wants that too, when its turn ends.
//! A turn that left background agents working is not over for this purpose: the
//! message goes with the end of the turn that hears from them, or after
//! [`crate::live_registry::AGENTS_WAIT_SECS`] if none comes.
//! After a restart of the machine it sends one that says how many terminals can
//! be reopened. And once in a while one that says how many memories wait for an
//! answer on the Memory page ([`super::tell`]).
//!
//! * A message says a kind, the terminal's id, its name, its project and the id
//!   of its group. Never
//!   the question, a command, an answer or any other text of the session. ONE
//!   exception: the line an agent addressed to the operator with `kb tell`
//!   ([`super::tell`]), which was checked for secrets before it got here.
//! * It is encrypted for that browser ([`crypto`]): the push service of the
//!   browser's maker carries it and sees only that something was sent, and when.
//! * [`SETTLE`] passes between the event and the message, and the session is
//!   looked at again: a question answered meanwhile at the desk is no message.
//! * Nothing is sent, and nothing is dialled, before a device was registered.
//! * In the operator's quiet hours ([`quiet`]) a device is told nothing. What
//!   came in is kept, by its ids, for one message at their end.
//!
//! [`say`] is the one way to a device, for this module and for any other part
//! of the daemon that has something to tell the operator.
//!
//! Routes (`/api/term-push[/{id}[/test]]` and `/api/term-push/quiet`, beside
//! `/api/term-launches`) are terminal-tier routes: every handler runs [`gate`]
//! or [`gate_read`] first.

pub(crate) mod crypto;
pub(crate) mod quiet;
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
use kb_core::sessions::live::{Holder, LiveState};
use kb_core::terminal_pause::wire::TermEndReason;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::error::RecvError;
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{Instant, MissedTickBehavior};

use super::gate::{gate, gate_read};
use super::go_on;
use super::prompts::{
    bad_request, no_store, parse_body, parse_if_match, problem, stale_problem, with_etag, IfMatch,
    ERR_PRECONDITION_REQUIRED,
};
use super::wire::{RunnerReply, RunnerRequest};
use crate::live_registry::LiveRow;
use crate::middleware::Identity;
use crate::routes::terms::TermItem;
use crate::session_names::GivenNames;
use crate::state::KbHandles;
use crypto::Sender;
use quiet::{Digest, Facts, Held, Stand, Step};
use send::{Delivery, Outcome, Reach};
use store::{Device, NewDevice, Settled, StoreError};

/// How long an event has to last before a device is told.
const SETTLE: Duration = Duration::from_secs(8);
/// Terminals that end with the machine or the login within this are one message.
const RESTART_BURST: Duration = Duration::from_secs(60);
/// How often it is looked whether somebody's quiet hours are over. Also the
/// time a session has after a start of the daemon to be heard of again.
const WAKE_EVERY: Duration = Duration::from_secs(60);
/// A question of a session never seen before is news only when it is this
/// young: after a restart the daemon learns again of questions that wait.
const FRESH_SECS: i64 = 60;
/// Sessions remembered; over it all are forgotten, which can cost a message.
const SEEN_CAP: usize = 1024;
/// The push service keeps a question for a device that is off this long, and
/// the end of a turn.
const KEEP_ASK_SECS: u32 = 4 * 3600;
const KEEP_FINISHED_SECS: u32 = 3600;
/// That memories wait is as true tomorrow.
const KEEP_TO_CHECK_SECS: u32 = 24 * 3600;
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
/// `urn:kb:errors:bad-quiet-hours` — the hours are not two different quarters
/// of an hour of a day (400).
pub(crate) const ERR_BAD_QUIET: &str = "urn:kb:errors:bad-quiet-hours";
/// `urn:kb:errors:quiet-hours-stale` — `If-Match` named an old revision (412).
pub(crate) const ERR_QUIET_STALE: &str = "urn:kb:errors:quiet-hours-stale";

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
    pub quiet: TermPushQuiet,
}

// The quiet hours of every device, each by its own clock. `from` and `to` are
// minutes after midnight in steps of 15; `from` later than `to` goes over
// midnight. `questions`: a question is told all the same.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermPushQuiet {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub rev: u64,
    pub on: bool,
    pub from: u16,
    pub to: u16,
    pub questions: bool,
}

// `PUT /api/term-push/quiet` body: all of it.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermPushQuietWrite {
    pub on: bool,
    pub from: u16,
    pub to: u16,
    pub questions: bool,
}

// The `term.quiet` SSE payload: the new revision. A client reads the hours.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct TermQuietEvent {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub rev: u64,
}

// One device. Its address and keys stay with the daemon.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct TermPushDevice {
    pub id: String,
    pub name: String,
    pub finished: bool,
    // The quiet hours are not for this one.
    pub always: bool,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub created_unix: i64,
}

// `POST` body: a `PushSubscription` and what the device wants to hear of.
// `zone` is the browser's time zone (`Europe/Rome`); without it, or without
// `always`, a device that is registered keeps what it had.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermPushAdd {
    pub name: String,
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    pub finished: bool,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub zone: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub always: Option<bool>,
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
    // It is quiet on that device now: other messages wait.
    pub quiet: bool,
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
    /// After a restart: how many terminals can be reopened. Of a pull request:
    /// its number. Of [`Kind::Tocheck`]: how many memories.
    #[serde(skip_serializing_if = "Option::is_none")]
    count: Option<usize>,
    /// After a restart: how many of them had something running.
    #[serde(skip_serializing_if = "Option::is_none")]
    busy: Option<usize>,
    name: String,
    project: String,
    /// The id of its open group: on a phone that group can be an app of its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    group: Option<String>,
    /// Only of [`Kind::Told`]: what the agent addressed to the operator.
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<&'a str>,
}

/// What a message is about. A new kind needs its sentence in the service worker
/// and, for the quiet hours, a line in [`Kind::is_kept`] and, when it is kept, in
/// [`Facts`] (is it still news) and in [`Digest`] (how it is counted).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    Asks,
    Finished,
    /// Its agent has a line for the operator ([`super::tell`]).
    Told,
    /// Its turn ended because a limit is reached, and nobody goes on by himself.
    Limit,
    /// Its turn ended with an error, likewise.
    Failed,
    /// Its agent merged a pull request it was told to.
    Merged,
    Restarted,
    /// A saved launch with a timer did not start.
    Notstarted,
    /// It started, and its first message did not go.
    Unsent,
    /// Nothing of the session in this terminal comes in any more
    /// ([`super::unsaved`]).
    Unsaved,
    /// The machine runs out of memory, and this terminal would be stopped.
    Memory,
    /// Memories wait for an answer of the operator. About no terminal.
    Tocheck,
    Test,
    /// The one message at the end of the quiet hours ([`Digest`]).
    Quiet,
    /// Kept by a later daemon: this one does not know what it was.
    #[serde(other)]
    Unknown,
}

impl Kind {
    /// Whether the device asked to hear of it.
    fn wanted_by(self, device: &Device) -> bool {
        self != Kind::Finished || device.finished
    }

    /// Whether it waits for the end of the quiet hours. A spell without memory is
    /// over by then, and of a merge the terminal's row tells.
    fn is_kept(self) -> bool {
        match self {
            Kind::Asks
            | Kind::Finished
            | Kind::Told
            | Kind::Limit
            | Kind::Failed
            | Kind::Restarted
            | Kind::Notstarted
            | Kind::Unsent
            | Kind::Unsaved
            | Kind::Tocheck => true,
            Kind::Merged | Kind::Memory | Kind::Test | Kind::Quiet | Kind::Unknown => false,
        }
    }

    /// The name under which a message about no terminal takes the place of an
    /// older one that was not delivered yet.
    fn topic(self) -> &'static str {
        match self {
            Kind::Asks => "asks",
            Kind::Finished => "finished",
            Kind::Told => "told",
            Kind::Limit => "limit",
            Kind::Failed => "failed",
            Kind::Merged => "merged",
            Kind::Restarted => "restarted",
            Kind::Notstarted => "notstarted",
            Kind::Unsent => "unsent",
            Kind::Unsaved => "unsaved",
            Kind::Memory => "memory",
            Kind::Tocheck => "tocheck",
            Kind::Test => "test",
            Kind::Quiet => "quiet",
            Kind::Unknown => "unknown",
        }
    }
}

/// Something to tell the operator ([`say`]).
#[derive(Debug, Clone)]
pub(crate) struct Note {
    pub kind: Kind,
    /// The terminal a tap opens, and its session.
    pub term: Option<String>,
    pub session: Option<String>,
    /// `None`: the name the operator knows the terminal by.
    pub name: Option<String>,
    pub project: String,
    /// See [`Message::count`].
    pub count: Option<usize>,
    /// See [`Message::text`].
    pub text: Option<String>,
    /// When it happened: a later look at the session makes it no news.
    pub at_unix: i64,
}

impl Note {
    /// Under which name the push service lets a newer message take the place of
    /// one it could not deliver yet. Of a terminal the newest says how it stands;
    /// what an agent told is no such thing, and each line arrives.
    fn topic(&self) -> String {
        match (&self.term, self.kind) {
            // At most 32 characters are allowed.
            (Some(term), Kind::Told) => {
                let mut topic = format!("{:x}-{term}", self.at_unix);
                topic.truncate(32);
                topic
            }
            (Some(term), _) => term.clone(),
            (None, kind) => kind.topic().to_string(),
        }
    }
}

/// How many devices a note reached.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Reached {
    /// The push service took it for them.
    pub sent: usize,
    /// It is quiet there: they are told when that ends.
    pub waiting: usize,
    /// The first end of those quiet hours.
    pub until_unix: Option<i64>,
    /// It did not get to them.
    pub missed: usize,
}

impl Reached {
    fn count(&mut self, outcomes: &[Outcome]) {
        for outcome in outcomes {
            match outcome {
                Outcome::Accepted => self.sent += 1,
                Outcome::Refused(_) | Outcome::Unreachable => self.missed += 1,
                // It is a device no more.
                Outcome::Gone => {}
            }
        }
    }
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
    at_unix: i64,
}

#[derive(Debug, Clone, Copy)]
struct Was {
    blocked: bool,
    working: bool,
    /// Background agents were reported when its turn ended.
    agents: bool,
    /// When the shown question was asked; `None` from an event without it.
    asked: Option<i64>,
    /// The end of the turn that was last seen, by its time: a row goes back to
    /// it when a background agent has its answer.
    rested: Option<i64>,
}

/// What each session was at its last `session.state`.
#[derive(Default)]
struct Seen(HashMap<String, Was>);

impl Seen {
    fn judge(&mut self, payload: &serde_json::Value, now_unix: i64) -> Option<News> {
        let session = payload.get("session_id")?.as_str()?;
        let state: LiveState = serde_json::from_value(payload.get("state")?.clone()).ok()?;
        let blocked = payload.get("blocked").and_then(|b| b.as_bool()) == Some(true);
        let agents = payload.get("agents_working").and_then(|a| a.as_bool()) == Some(true);
        let since = payload
            .get("since_unix")
            .and_then(|s| s.as_i64())
            .unwrap_or(0);
        let asked = payload.get("asked_unix").and_then(|a| a.as_i64());
        let stopped = payload.get("stopped").and_then(|s| s.as_bool()) == Some(true);
        let over = matches!(state, LiveState::Finished | LiveState::PresumedEnded);
        let was = if over {
            self.0.remove(session)
        } else {
            if self.0.len() >= SEEN_CAP && !self.0.contains_key(session) {
                self.0.clear();
            }
            let working = matches!(state, LiveState::Working | LiveState::Stalled);
            let before = self.0.get(session).and_then(|w| w.rested);
            let now = Was {
                blocked,
                working,
                agents,
                asked,
                rested: if state == LiveState::Waiting && !agents {
                    Some(since)
                } else {
                    before
                },
            };
            self.0.insert(session.to_string(), now)
        };
        // Said again after a restart of the daemon: it was told of then.
        if payload.get("resent").and_then(|r| r.as_bool()) == Some(true) {
            return None;
        }
        let kind = match was {
            _ if over => None,
            // By when it was asked: the next question is news, the late report
            // of the one that was told is not.
            Some(w) if blocked => {
                (!w.blocked || (asked.is_some() && w.asked != asked)).then_some(Kind::Asks)
            }
            None if blocked => (now_unix - since <= FRESH_SECS).then_some(Kind::Asks),
            // While agents work it is not finished. The turn that hears from
            // them can be too short to be seen working.
            // A turn that a person stopped is no news to him, and one that was
            // told of before a question of a background agent is none again.
            Some(w) => ((w.working || w.agents)
                && !agents
                && !stopped
                && state == LiveState::Waiting
                && !(w.blocked && w.rested == Some(since)))
            .then_some(Kind::Finished),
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
            at_unix: now_unix,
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

/// Follow the sessions and the quiet hours and tell the registered devices. One
/// task for the daemon's life; it ends with the shutdown watch, and what still
/// waits then is dropped.
pub(crate) fn spawn(state: Arc<KbHandles>) -> JoinHandle<()> {
    let mut rx = state.bus.subscribe();
    let mut shutdown = state.shutdown.subscribe();
    let clock = follow_clock(Arc::clone(&state));
    let sessions = async move {
        let mut seen = Seen::default();
        let mut waiting = JoinSet::new();
        let mut restart_told: Option<Instant> = None;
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
            let told = restart_told.is_some_and(|at| at.elapsed() < RESTART_BURST);
            if env.type_ == "term.ended" && !told && is_restart(&env.payload) {
                // The terminals of a restart, or of a login that ended, go in one
                // burst: the message waits for all of them. A daemon that runs on
                // can see more than one logout.
                restart_told = Some(Instant::now());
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
    };
    tokio::spawn(async move {
        tokio::join!(sessions, clock);
    })
}

/// The sessions whose background agents have been awaited for
/// [`crate::live_registry::AGENTS_WAIT_SECS`] with nothing more heard: the harness may never wake, so
/// the end of the turn is news after all. Once for each such end; `told` keeps
/// when it was, by session.
fn overdue<'a>(
    rows: &'a [LiveRow],
    told: &mut HashMap<String, i64>,
    now_unix: i64,
) -> Vec<&'a LiveRow> {
    told.retain(|sid, at| {
        rows.iter()
            .any(|r| r.session_id == *sid && r.last_activity_unix == *at)
    });
    let due = |r: &&LiveRow| {
        r.reports_agents()
            && !r.blocked
            && !r.awaits_agents(now_unix)
            && told.get(&r.session_id) != Some(&r.last_activity_unix)
    };
    let found: Vec<&LiveRow> = rows.iter().filter(due).collect();
    for r in &found {
        told.insert(r.session_id.clone(), r.last_activity_unix);
    }
    found
}

async fn tell_overdue(state: &Arc<KbHandles>, told: &mut HashMap<String, i64>) {
    let rows = rows(state);
    let now = now_unix();
    let news: Vec<News> = overdue(&rows, told, now)
        .into_iter()
        .map(|row| News {
            kind: Kind::Finished,
            session: row.session_id.clone(),
            project: crate::routes::sessions::live_project(state, row.cwd.as_deref())
                .unwrap_or_default(),
            at_unix: now,
        })
        .collect();
    for one in news {
        tell(state, one).await;
    }
}

/// One [`wake`] after the other, never two at once.
async fn follow_clock(state: Arc<KbHandles>) {
    let mut shutdown = state.shutdown.subscribe();
    let mut minute = tokio::time::interval_at(Instant::now() + WAKE_EVERY, WAKE_EVERY);
    minute.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut told = HashMap::new();
    loop {
        let round = async {
            minute.tick().await;
            tell_overdue(&state, &mut told).await;
            wake(&state).await;
        };
        tokio::select! {
            _ = shutdown.wait_for(|&d| d) => break,
            () = round => {}
        }
    }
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
        Kind::Finished => {
            let row = state.live_registry.session_for_term(&term, now);
            !gate.blocked
                && gate.state == Some(LiveState::Waiting)
                && !row.is_some_and(|(row, _, _)| row.awaits_agents(now) || row.asks.stopped())
        }
        Kind::Told
        | Kind::Limit
        | Kind::Failed
        | Kind::Merged
        | Kind::Restarted
        | Kind::Notstarted
        | Kind::Unsent
        | Kind::Unsaved
        | Kind::Memory
        | Kind::Tocheck
        | Kind::Test
        | Kind::Quiet
        | Kind::Unknown => false,
    };
    holds.then_some(term)
}

async fn tell(state: &Arc<KbHandles>, news: News) {
    let Some(term) = still_true(state, &news) else {
        return;
    };
    let kind = match (news.kind, state.terminals.go_on.ended(&term)) {
        // It is told when kb gives up.
        (Kind::Finished, go_on::Ended::GoesOn) => return,
        (Kind::Finished, go_on::Ended::Failed(why)) => go_on::kind_of(why),
        (kind, _) => kind,
    };
    let note = Note {
        kind,
        term: Some(term),
        session: Some(news.session),
        name: None,
        project: news.project,
        count: None,
        text: None,
        at_unix: news.at_unix,
    };
    say(state, note).await;
}

/// Tell every registered device that wants this kind. One whose quiet hours it
/// is gets nothing: the ids, the kind and the time are kept for the message at
/// their end, where it is left out if it is no news any more. Does nothing while
/// the terminal tier is off or no device is registered.
pub(crate) async fn say(state: &Arc<KbHandles>, note: Note) -> Reached {
    let mut reached = Reached::default();
    if !state.config.read().await.terminal.enabled() {
        return reached;
    }
    let Ok(Ok(Some(book))) = with_file(state, store::read).await else {
        return reached;
    };
    let (devices, quiet) = quiet::split(&book.quiet, note.kind, book.devices, now_unix());
    if !quiet.is_empty() {
        let waiting = quiet.len();
        let until = quiet.iter().map(|(_, end)| *end).min();
        let held = Held {
            kind: note.kind,
            term: note.term.clone(),
            session: note.session.clone(),
            at_unix: note.at_unix,
        };
        // A failure is logged by the store, and is one line less in the morning.
        match change(state, move |paths| store::hold(paths, &quiet, &held)).await {
            Ok(()) => {
                reached.waiting = waiting;
                reached.until_unix = until;
            }
            Err(_) => reached.missed = waiting,
        }
    }
    if devices.is_empty() {
        return reached;
    }
    let topic = note.topic();
    let name = match (note.name, &note.term) {
        (Some(name), _) => name,
        (None, Some(term)) => {
            let rows = rows(state);
            let terms = listed(state).await;
            let names = state.session_names.seen();
            name_of(
                &names,
                &rows,
                terms.as_deref(),
                term,
                note.session.as_deref(),
            )
        }
        (None, None) => String::new(),
    };
    let group = match &note.term {
        Some(term) => super::groups::group_of(state, note.session.as_deref(), term).await,
        None => None,
    };
    let message = Message {
        v: 1,
        kind: note.kind,
        term: note.term.as_deref(),
        count: note.count,
        busy: match note.kind {
            Kind::Restarted => {
                Some(super::restart::had_something_running(state)).filter(|n| *n > 0)
            }
            _ => None,
        },
        name: clip(&name, NAME_CHARS),
        project: clip(&note.project, PROJECT_CHARS),
        group,
        text: note.text.as_deref(),
    };
    let Ok(message) = serde_json::to_vec(&message) else {
        reached.missed += devices.len();
        return reached;
    };
    let delivery = Delivery {
        keep_secs: match note.kind {
            Kind::Finished => KEEP_FINISHED_SECS,
            Kind::Tocheck => KEEP_TO_CHECK_SECS,
            _ => KEEP_ASK_SECS,
        },
        topic: &topic,
    };
    let outcomes = post(state, &book.sender, &devices, &message, delivery).await;
    reached.count(&outcomes);
    reached
}

/// Look after what was kept in the quiet hours: what was answered or looked at
/// meanwhile goes, and a device whose hours are over is told the rest, once.
async fn wake(state: &Arc<KbHandles>) {
    if !state.config.read().await.terminal.enabled() {
        return;
    }
    let Ok(Ok(Some(book))) = with_file(state, store::read).await else {
        return;
    };
    let (rule, sender) = (book.quiet, book.sender);
    let mut devices = book.devices;
    devices.retain(|d| !d.held.is_empty());
    if devices.is_empty() {
        return;
    }
    let now = now_unix();
    // The runner is asked only when somebody is to be told.
    let over = devices
        .iter()
        .any(|d| quiet::until(&rule, d, now).is_none());
    let terms = if over { listed(state).await } else { None };
    let restarted = devices
        .iter()
        .any(|d| d.held.iter().any(|h| h.kind == Kind::Restarted));
    let looks = match with_file(state, super::looked::read_list).await {
        Ok(Ok(list)) => list.looks,
        _ => Vec::new(),
    };
    let rows = rows(state);
    let facts = Facts {
        sessions: rows
            .iter()
            .map(|r| (r.session_id.clone(), stand_of(r, now)))
            .collect(),
        looks: looks.into_iter().map(|l| (l.session, l.at)).collect(),
        running: terms.as_ref().map(|terms| {
            let running = terms.iter().filter(|t| !t.pane_dead);
            running.map(|t| t.id.clone()).collect()
        }),
        reopen: if restarted { can_reopen(state) } else { 0 },
        timer: match with_file(state, super::launches::read_list).await {
            Ok(Ok(list)) => list.items.iter().any(super::timers::is_news),
            _ => true,
        },
    };
    let names = state.session_names.seen();
    let mut settled = Vec::new();
    for device in devices {
        let (gone, until) = match quiet::step(&rule, &device, &facts, now) {
            Step::Wait { gone, until } => {
                if gone.is_empty() && device.quiet_until == Some(until) {
                    continue;
                }
                (gone, Some(until))
            }
            Step::Tell(left) => {
                let mut digest = Digest::of(&left, facts.reopen, |h| {
                    let term = h.term.as_deref().unwrap_or_default();
                    let session = h.session.as_deref();
                    let name = name_of(&names, &rows, terms.as_deref(), term, session);
                    clip(&name, NAME_CHARS)
                });
                let place = match digest.alone(&left) {
                    Some((term, session)) => {
                        let row = rows.iter().find(|r| Some(r.session_id.as_str()) == session);
                        let cwd = row.and_then(|r| r.cwd.as_deref());
                        let project = crate::routes::sessions::live_project(state, cwd);
                        let group = super::groups::group_of(state, session, term).await;
                        (group, project.map(|p| clip(&p, PROJECT_CHARS)))
                    }
                    None => (None, None),
                };
                (digest.group, digest.project) = place;
                let Ok(message) = serde_json::to_vec(&digest) else {
                    continue;
                };
                let delivery = Delivery {
                    keep_secs: KEEP_ASK_SECS,
                    topic: Kind::Quiet.topic(),
                };
                let one = std::slice::from_ref(&device);
                let sent = post(state, &sender, one, &message, delivery).await;
                // The network may not be back yet: again in a minute.
                if sent == [Outcome::Unreachable] {
                    continue;
                }
                (device.held, None)
            }
            Step::Forget => (device.held, None),
        };
        settled.push(Settled {
            device: device.id,
            gone,
            until,
        });
    }
    if !settled.is_empty() {
        let _ = change(state, move |paths| store::settle(paths, &settled)).await;
    }
}

fn stand_of(row: &LiveRow, now_unix: i64) -> Stand {
    Stand {
        asks: row.blocked && row.holder != Holder::Ended,
        rests: !row.blocked
            && row.holder == Holder::Human
            && !row.awaits_agents(now_unix)
            && !row.asks.stopped(),
    }
}

fn is_restart(payload: &serde_json::Value) -> bool {
    payload.get("reason").and_then(|r| r.as_str()) == Some(TermEndReason::HostRestart.as_str())
}

/// How many terminals ended with the machine and can be reopened.
fn can_reopen(state: &KbHandles) -> usize {
    super::pause::view(state)
        .records()
        .filter_map(|r| r.ended_wire())
        .filter(|e| e.reason == TermEndReason::HostRestart && e.resume.available)
        .count()
}

/// Every device that gets messages hears of a restart: nothing runs until
/// somebody reopens the terminals.
async fn tell_restarted(state: &Arc<KbHandles>) {
    let count = can_reopen(state);
    if count == 0 {
        return;
    }
    let note = Note {
        kind: Kind::Restarted,
        term: None,
        session: None,
        name: None,
        project: String::new(),
        count: Some(count),
        text: None,
        at_unix: now_unix(),
    };
    say(state, note).await;
}

/// Something about a terminal that is no event of its session.
pub(super) async fn say_of_terminal(state: &Arc<KbHandles>, kind: Kind, term: &str, now: i64) {
    say_with(state, kind, term, None, now).await;
}

/// [`say_of_terminal`], about the pull request `number`.
pub(super) async fn say_number(
    state: &Arc<KbHandles>,
    kind: Kind,
    term: &str,
    number: u64,
    now: i64,
) {
    say_with(state, kind, term, usize::try_from(number).ok(), now).await;
}

async fn say_with(state: &Arc<KbHandles>, kind: Kind, term: &str, count: Option<usize>, now: i64) {
    let row = state.live_registry.session_for_term(term, now);
    let row = row.map(|(row, _, _)| row);
    let cwd = row.as_ref().and_then(|r| r.cwd.as_deref());
    let project = crate::routes::sessions::live_project(state, cwd);
    let note = Note {
        kind,
        term: Some(term.to_string()),
        project: project.unwrap_or_default(),
        session: row.map(|r| r.session_id),
        name: None,
        count,
        text: None,
        at_unix: now,
    };
    say(state, note).await;
}

/// The one line of a session that may leave the host: `text` is what its agent
/// addressed to the operator, checked by [`super::tell`].
pub(super) async fn say_told(
    state: &Arc<KbHandles>,
    term: &str,
    row: &LiveRow,
    text: &str,
    now: i64,
) -> Reached {
    let project = crate::routes::sessions::live_project(state, row.cwd.as_deref());
    let note = Note {
        kind: Kind::Told,
        term: Some(term.to_string()),
        session: Some(row.session_id.clone()),
        name: None,
        project: project.unwrap_or_default(),
        count: None,
        text: Some(text.to_string()),
        at_unix: now,
    };
    say(state, note).await
}

/// So many memories wait for an answer: a number and no word of them.
pub(super) async fn say_to_check(state: &Arc<KbHandles>, count: usize, now: i64) -> Reached {
    let note = Note {
        kind: Kind::Tocheck,
        term: None,
        session: None,
        name: None,
        project: String::new(),
        count: Some(count),
        text: None,
        at_unix: now,
    };
    say(state, note).await
}

/// A timed launch did not go as wanted, and nobody was there to see it. `name` is
/// the one of the saved launch, `term` its terminal if one started.
pub(super) async fn say_timer(
    state: &Arc<KbHandles>,
    name: &str,
    term: Option<&str>,
    unsent: bool,
) {
    let note = Note {
        kind: if unsent {
            Kind::Unsent
        } else {
            Kind::Notstarted
        },
        term: term.map(str::to_string),
        session: None,
        name: Some(name.to_string()),
        project: String::new(),
        count: None,
        text: None,
        at_unix: now_unix(),
    };
    say(state, note).await;
}

/// One message to each device, and what became of each. A device whose
/// subscription is over is forgotten.
async fn post(
    state: &Arc<KbHandles>,
    sender: &Sender,
    devices: &[Device],
    message: &[u8],
    delivery: Delivery<'_>,
) -> Vec<Outcome> {
    let now = now_unix();
    let mut sends = Vec::with_capacity(devices.len());
    for device in devices {
        sends.push(send::send(
            device,
            sender,
            message,
            delivery,
            now,
            Reach::Public,
        ));
    }
    let sent = futures::future::join_all(sends).await;
    let gone: Vec<String> = devices
        .iter()
        .zip(&sent)
        .filter(|(_, outcome)| **outcome == Outcome::Gone)
        .map(|(d, _)| d.id.clone())
        .collect();
    if !gone.is_empty() {
        tracing::info!(
            devices = gone.len(),
            "push: forgot devices whose subscription is over"
        );
        let _ = change(state, move |paths| store::remove(paths, &gone)).await;
    }
    sent
}

/// The name the operator knows the terminal by: the one given to its session,
/// else the label, else the session's title, else the agent.
fn name_of(
    names: &GivenNames,
    rows: &[LiveRow],
    terms: Option<&[TermItem]>,
    term: &str,
    session: Option<&str>,
) -> String {
    let item = terms.and_then(|terms| terms.iter().find(|t| t.id == term));
    let label = item
        .and_then(|t| t.extra.get("label"))
        .and_then(|l| l.as_str())
        .map(str::trim);
    let row = session.and_then(|s| rows.iter().find(|r| r.session_id == s));
    let title = row.and_then(|r| r.title.as_deref());
    let given = session.and_then(|s| names.of_live(s));
    let agent = row
        .map(|r| r.harness.as_str())
        .or(item.and_then(|t| t.harness.as_deref()));
    [given, label, title, agent]
        .into_iter()
        .flatten()
        .find(|name| !name.trim().is_empty())
        .unwrap_or("A terminal")
        .to_string()
}

fn rows(state: &KbHandles) -> Vec<LiveRow> {
    let all = state.live_registry.snapshot(now_unix());
    all.into_iter().map(|(row, _, _)| row).collect()
}

/// The runner's terminals; `None` when it does not answer.
async fn listed(state: &Arc<KbHandles>) -> Option<Vec<TermItem>> {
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
    crate::routes::terms::parse_term_items(&data)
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
        StoreError::BadHours(why) => {
            problem(ERR_BAD_QUIET, StatusCode::BAD_REQUEST, "Bad Request", why)
        }
        StoreError::Stale(rev) => {
            with_etag(stale_problem(ERR_QUIET_STALE, "the quiet hours", rev), rev)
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

/// `GET /api/term-push` — the key to subscribe with (made at the first call),
/// the devices and the quiet hours.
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
                        always: d.always,
                        created_unix: d.created_unix,
                    })
                    .collect(),
                quiet: book.quiet,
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
        zone: new.zone,
        always: new.always,
    };
    match change(&state, move |paths| store::add(paths, new, now_unix())).await {
        Ok(id) => answer(StatusCode::OK, TermPushAdded { id }),
        Err(e) => refused(e),
    }
}

/// `PUT /api/term-push/quiet` — set the quiet hours; `If-Match` required.
/// Answers them as they are then, with their `ETag`.
pub async fn set_quiet(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let seen = match parse_if_match(&headers) {
        IfMatch::Rev(rev) => rev,
        IfMatch::Absent => {
            return problem(
                ERR_PRECONDITION_REQUIRED,
                StatusCode::PRECONDITION_REQUIRED,
                "Precondition Required",
                "PUT requires an `If-Match` header carrying the quiet hours' `rev`",
            )
        }
        IfMatch::Malformed => return bad_request("malformed If-Match header"),
    };
    let new: TermPushQuietWrite = match parse_body(&body) {
        Ok(p) => p,
        Err(e) => return e,
    };
    // Detached, as the write itself is: a client that goes away never leaves
    // the change made and the other pages not told.
    let owner = Arc::clone(&state);
    let task = tokio::spawn(async move {
        let done = change(&owner, move |paths| store::set_quiet(paths, seen, new)).await;
        if let Ok((quiet, true)) = &done {
            let event = TermQuietEvent { rev: quiet.rev };
            owner.bus.emit(
                "term.quiet",
                serde_json::to_value(event).unwrap_or(serde_json::Value::Null),
            );
        }
        done
    });
    match task.await.unwrap_or(Err(StoreError::Io)) {
        Ok((quiet, _)) => with_etag(answer(StatusCode::OK, quiet), quiet.rev),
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

/// `POST /api/term-push/{id}/test` — send that device a test message now, also
/// in its quiet hours.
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
        busy: None,
        name: String::new(),
        project: String::new(),
        group: None,
        text: None,
    };
    let Ok(message) = serde_json::to_vec(&message) else {
        return refused(StoreError::Io);
    };
    let delivery = Delivery {
        keep_secs: 60,
        topic: Kind::Test.topic(),
    };
    let pressed = now_unix();
    let quiet = quiet::until(&book.quiet, device, pressed).is_some();
    let outcome = send::send(
        device,
        &book.sender,
        &message,
        delivery,
        pressed,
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
    let tested = TermPushTest {
        outcome,
        status,
        quiet,
    };
    answer(StatusCode::OK, tested)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_registry::AGENTS_WAIT_SECS;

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

    /// `(state, background agents reported)`, in order.
    #[test]
    fn the_end_of_a_turn_waits_for_its_background_agents() {
        let run = |events: &[(&str, bool)]| -> Vec<Option<Kind>> {
            let mut seen = Seen::default();
            events
                .iter()
                .map(|(s, agents)| {
                    let mut payload = event(s, false, 1_000);
                    if *agents {
                        payload["agents_working"] = true.into();
                    }
                    seen.judge(&payload, 1_000).map(|n| n.kind)
                })
                .collect()
        };
        // The turn that hears from them was not seen working.
        assert_eq!(
            run(&[("working", false), ("waiting", true), ("waiting", false)]),
            [None, None, Some(Kind::Finished)]
        );
        assert_eq!(
            run(&[
                ("working", false),
                ("waiting", true),
                ("working", false),
                ("waiting", false),
            ]),
            [None, None, None, Some(Kind::Finished)]
        );
    }

    fn question(since: i64, asked: i64) -> serde_json::Value {
        let mut payload = event("working", true, since);
        payload["asked_unix"] = asked.into();
        payload
    }

    /// The first was answered and the next one asked before anything was told.
    #[test]
    fn the_next_question_is_news_and_a_late_report_of_the_same_is_not() {
        let mut seen = Seen::default();
        let mut hears = |p: serde_json::Value| seen.judge(&p, 1_010).map(|n| n.kind);
        assert_eq!(hears(event("working", false, 1_000)), None);
        assert_eq!(hears(question(1_001, 1_001)), Some(Kind::Asks));
        // Its notification, and kb that is not sure of it.
        let mut late = question(1_007, 1_001);
        late["asks_unsure"] = true.into();
        assert_eq!(hears(late), None);
        assert_eq!(hears(question(1_009, 1_009)), Some(Kind::Asks));
    }

    #[test]
    fn a_turn_that_a_person_stopped_is_no_news_to_him() {
        let mut seen = Seen::default();
        assert_eq!(seen.judge(&event("working", false, 1_000), 1_000), None);
        let mut stopped = event("waiting", false, 1_001);
        stopped["stopped"] = true.into();
        assert_eq!(seen.judge(&stopped, 1_001), None);
        // The next turn is told of when it ends.
        assert_eq!(seen.judge(&event("working", false, 1_002), 1_002), None);
        let done = seen.judge(&event("waiting", false, 1_003), 1_003);
        assert_eq!(done.map(|n| n.kind), Some(Kind::Finished));
    }

    /// A background agent asked after the end of the turn, and has its answer:
    /// the row rests again since that end, which was told of.
    #[test]
    fn an_answered_background_question_does_not_finish_the_turn_again() {
        let mut seen = Seen::default();
        let mut hears = |p: serde_json::Value| seen.judge(&p, 1_010).map(|n| n.kind);
        assert_eq!(hears(event("working", false, 1_000)), None);
        let over = event("waiting", false, 1_001);
        assert_eq!(hears(over.clone()), Some(Kind::Finished));
        assert_eq!(hears(question(1_005, 1_005)), Some(Kind::Asks));
        assert_eq!(hears(over), None);
    }

    /// What the digest after the quiet hours counts.
    #[test]
    fn only_an_open_question_stands_as_one() {
        use crate::live_asks::{AskAct, AskBeat, AskWhich, Asks};
        let beat = |act, stopped| {
            Asks::of_beat(AskBeat {
                act,
                agent: String::new(),
                call: None,
                at_ms: 1_000_000,
                exact: true,
                heard_ms: 1_000_000,
                stopped: Some(stopped),
            })
        };
        let reg = crate::live_registry::LiveRegistry::new();
        let mut asks = row("s1", 0, 0);
        asks.holder = Holder::Agent;
        asks.asks = beat(AskAct::Raise, false);
        let open = reg.record_beat(asks, 1_000).row;
        assert!(stand_of(&open, 1_000).asks);
        let closed = reg.close_questions("s1", &AskWhich::All, 1_001_000, 1_001_000);
        assert!(!stand_of(&closed.expect("it was open").row, 1_001).asks);
        let mut end = row("s1", 0, 0);
        end.asks = beat(AskAct::CloseMain, true);
        let stopped = reg.record_beat(end, 1_000).row;
        assert!(!stand_of(&stopped, 1_001).rests, "he knows that it stopped");
    }

    fn row(sid: &str, agents: u8, shell: u8) -> LiveRow {
        LiveRow {
            session_id: sid.to_string(),
            harness: "claude".to_string(),
            holder: Holder::Human,
            last_activity_unix: 1_000,
            lease_secs: 900,
            host: None,
            pid: None,
            cwd: None,
            model: None,
            title: None,
            last_line: None,
            blocked: false,
            detail_reason: None,
            blocked_tool: None,
            blocked_since_unix: None,
            touched_unix: 1_000,
            touches: Default::default(),
            tool_update: Default::default(),
            last_tool: None,
            background: Some(kb_core::sessions::live::BackgroundCounts {
                agent: agents,
                shell,
                other: 0,
            }),
            background_known: false,
            term: None,
            term_bound_unix: None,
            claimed_since_unix: None,
            status: None,
            request: None,
            first_prompt: None,
            told: None,
            asks: Default::default(),
        }
    }

    #[test]
    fn agents_that_never_report_are_told_of_after_an_hour_once() {
        let rows = [row("agents", 1, 0), row("shell", 0, 1)];
        let mut told = HashMap::new();
        let late = 1_000 + AGENTS_WAIT_SECS;
        assert!(rows[0].awaits_agents(late - 1));
        assert!(!rows[1].awaits_agents(1_001));
        assert!(overdue(&rows, &mut told, late - 1).is_empty());
        let due = overdue(&rows, &mut told, late);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].session_id, "agents");
        assert!(overdue(&rows, &mut told, late + 60).is_empty());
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

    /// A session says again how it stands: no news, whatever was known of it,
    /// but what happens next is judged against it.
    #[test]
    fn what_is_said_again_after_a_restart_is_no_news() {
        let again = |state: &str, blocked: bool| {
            let mut payload = event(state, blocked, 1_000);
            payload["resent"] = true.into();
            payload
        };
        // A question of a second ago, of a session nobody knew.
        let mut seen = Seen::default();
        assert_eq!(seen.judge(&again("working", true), 1_001), None);
        assert_eq!(seen.judge(&event("working", false, 1_002), 1_002), None);
        let next = seen.judge(&event("working", true, 1_003), 1_003).unwrap();
        assert_eq!(next.kind, Kind::Asks);
        // In the place of what the sweep of the terminals guessed.
        let mut seen = Seen::default();
        assert_eq!(seen.judge(&event("waiting", false, 1_000), 1_000), None);
        assert_eq!(seen.judge(&again("working", true), 1_001), None);
        // The end of a turn, after work was seen.
        let mut seen = Seen::default();
        assert_eq!(seen.judge(&event("working", false, 1_000), 1_000), None);
        assert_eq!(seen.judge(&again("waiting", false), 1_001), None);
        // And the turn after it is told of when it ends.
        assert_eq!(seen.judge(&event("working", false, 1_002), 1_002), None);
        let done = seen.judge(&event("waiting", false, 1_003), 1_003).unwrap();
        assert_eq!(done.kind, Kind::Finished);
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

    #[test]
    fn a_terminal_is_named_by_its_label_then_its_title_then_its_agent() {
        let item = |label: &str| -> TermItem {
            serde_json::from_value(serde_json::json!({
                "id": "t1", "harness": "claude", "label": label,
            }))
            .unwrap()
        };
        let none = GivenNames::default();
        let named = |label: &str| name_of(&none, &[], Some(&[item(label)]), "t1", Some("s1"));
        assert_eq!(named(" My task "), "My task");
        assert_eq!(named(" "), "claude");
        assert_eq!(name_of(&none, &[], None, "t1", None), "A terminal");
        // The label can be of an earlier session of the terminal.
        let names = GivenNames::test(&[("s1", "Garden plan")]);
        let given = |session| name_of(&names, &[], Some(&[item("Old")]), "t1", Some(session));
        assert_eq!(given("s1"), "Garden plan");
        assert_eq!(given("s2"), "Old");
    }

    #[test]
    fn the_event_says_the_revision_and_nothing_else() {
        let v = serde_json::to_value(TermQuietEvent { rev: 3 }).unwrap();
        let got: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(got, crate::routes::schema::TERM_QUIET_KEYS);
    }

    /// The whole of what leaves the host.
    #[test]
    fn a_message_is_a_kind_a_terminal_and_its_name() {
        let message = Message {
            v: 1,
            kind: Kind::Asks,
            term: Some("t1"),
            count: None,
            busy: None,
            name: clip("Synthetic\u{1b}[31m task", NAME_CHARS),
            project: clip(&"p".repeat(90), PROJECT_CHARS),
            group: None,
            text: None,
        };
        let value = serde_json::to_value(&message).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "v": 1, "kind": "asks", "term": "t1",
                "name": "Synthetic[31m task", "project": format!("{}…", "p".repeat(39)),
            })
        );
        // The one kind with a text.
        let told = Message {
            kind: Kind::Told,
            name: "Task".into(),
            project: "demo".into(),
            group: Some("g_0123456789ab".into()),
            text: Some("It is live"),
            ..message
        };
        assert_eq!(
            serde_json::to_value(&told).unwrap(),
            serde_json::json!({
                "v": 1, "kind": "told", "term": "t1", "name": "Task",
                "project": "demo", "group": "g_0123456789ab",
                "text": "It is live",
            })
        );
    }

    /// An undelivered message gives way to a newer one about the same terminal.
    /// What an agent told gives way to nothing, and nothing gives way to it.
    #[test]
    fn what_was_told_takes_the_place_of_no_other_message() {
        let note = |kind: Kind, term: &str, at_unix: i64| Note {
            kind,
            term: Some(term.to_string()),
            session: None,
            name: None,
            project: String::new(),
            count: None,
            text: None,
            at_unix,
        };
        let topic = |kind, at| note(kind, "t1", at).topic();
        assert_eq!(topic(Kind::Asks, 1), topic(Kind::Finished, 2));
        assert_ne!(topic(Kind::Told, 1), topic(Kind::Told, 2));
        assert_ne!(topic(Kind::Told, 1), topic(Kind::Finished, 1));
        let longest = note(Kind::Told, &"a".repeat(32), 1_800_000_000).topic();
        assert_eq!(longest.len(), 32, "the most a push service takes");
    }

    #[test]
    fn a_device_counts_as_reached_only_when_the_push_service_took_it() {
        let mut reached = Reached::default();
        reached.count(&[
            Outcome::Accepted,
            Outcome::Gone,
            Outcome::Refused(429),
            Outcome::Unreachable,
            Outcome::Accepted,
        ]);
        assert_eq!((reached.sent, reached.missed), (2, 2));
        assert_eq!((reached.waiting, reached.until_unix), (0, None));
    }
}
