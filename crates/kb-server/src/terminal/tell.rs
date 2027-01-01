//! One line from an agent to the operator (`kb tell`, `POST /api/tell`): he asked
//! to be told when something is ready, and is not at the terminal.
//!
//! The line goes to the devices he registered for push messages ([`push`]) and
//! onto the live row of its session, where the pages show it until he has looked
//! at the terminal. It is the one text of a session that a push message may
//! carry, so it is narrow: one line, for a terminal that has a live session, and
//! nothing the secrets scrub would change ([`ToldLine::parse`]).
//!
//! The route takes the posture of `POST /api/sessions/beat` (`auth_bearer`), not
//! that of the terminal tier: the CLI comes with the daemon's token, which that
//! tier refuses. It types nothing, starts nothing and reads nothing.
//!
//! The same route takes `{"memories": N}` (`kb tell --memories N`) from a timed run,
//! which is in no terminal: so many memories wait for an answer on the Memory page.
//! It carries a number and no word, and goes once an hour at most.
//!
//! Memory only (LF-7): the line is on the row, and of what was sent [`TellBook`]
//! keeps an hour of times and hashes. No log line, event or index has the text,
//! and no refusal repeats it.

use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use kb_core::sessions::live::{LiveState, NotALine, ToldLine};
use serde::{Deserialize, Serialize};

use super::prompts::{no_store, parse_body, problem};
use super::push::{self, Reached};
use super::rebind;
use crate::live_registry::LiveRow;
use crate::routes::sessions::emit_session_told;
use crate::state::KbHandles;

/// How many lines one session, and all of them together, may send in an hour.
const PER_SESSION: usize = 6;
const PER_HOUR: usize = 20;
const HOUR_SECS: i64 = 3600;
/// The same line of the same session is sent once in this time.
const SAME_SECS: i64 = 600;

/// `urn:kb:errors:bad-tell` — not one line of 1 to 160 visible characters (400).
const ERR_BAD_TELL: &str = "urn:kb:errors:bad-tell";
/// `urn:kb:errors:tell-secret` — the scrub found a secret in it (422).
const ERR_TELL_SECRET: &str = "urn:kb:errors:tell-secret";
/// `urn:kb:errors:tell-no-session` — no live session in that terminal (404).
const ERR_TELL_NO_SESSION: &str = "urn:kb:errors:tell-no-session";
/// `urn:kb:errors:tell-too-many` — the hour is full; `again_unix` says when the
/// next one goes (429).
const ERR_TELL_TOO_MANY: &str = "urn:kb:errors:tell-too-many";
/// `urn:kb:errors:tell-failed` — it is not known what became of it (500).
const ERR_TELL_FAILED: &str = "urn:kb:errors:tell-failed";

/// Under this name the book has what was said of the memories: no session id.
const OF_MEMORIES: &str = "(memories)";
/// Most memories one message counts: a weekly look brings three at most.
const MAX_MEMORIES: usize = 3;

/// `POST /api/tell` body. No `Debug`: it holds the text.
#[derive(Deserialize)]
#[serde(untagged)]
enum TellAsk {
    Line(LineAsk),
    Memories(MemoriesAsk),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LineAsk {
    term: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MemoriesAsk {
    memories: usize,
}

/// The answer: on how many devices the line is, and where it waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
struct TellAnswer {
    /// The push service took it for so many devices.
    sent: usize,
    /// On so many it is quiet now: they hear of it when that ends.
    waiting: usize,
    /// When the first of those quiet hours ends.
    #[serde(skip_serializing_if = "Option::is_none")]
    until_unix: Option<i64>,
    /// So many could not be reached.
    missed: usize,
}

impl From<Reached> for TellAnswer {
    fn from(reached: Reached) -> Self {
        let Reached {
            sent,
            waiting,
            until_unix,
            missed,
        } = reached;
        TellAnswer {
            sent,
            waiting,
            until_unix,
            missed,
        }
    }
}

/// Why nothing was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotTold {
    NoSession,
    TooMany(Full),
}

/// The hour is full.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Full {
    again_unix: i64,
    /// It is this session's own share that is used up.
    own: bool,
}

// ---------------------------------------------------------------------------
// What was sent in the last hour
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct Sent {
    at_unix: i64,
    session: String,
    /// Enough to know the same line again.
    text_hash: u64,
    answer: TellAnswer,
}

#[derive(Debug, PartialEq, Eq)]
enum Look {
    Goes,
    /// It went already; this was the answer.
    Again(TellAnswer),
    Waits(Full),
}

/// The lines of the last hour, the oldest first; never more than [`PER_HOUR`].
#[derive(Debug, Default)]
pub(crate) struct TellBook(VecDeque<Sent>);

fn hash(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

impl TellBook {
    /// Whether `text` of `session` goes at `now`.
    fn look(&mut self, session: &str, text: &str, now: i64) -> Look {
        self.0.retain(|s| now - s.at_unix < HOUR_SECS);
        let text_hash = hash(text);
        let mut own = self.0.iter().filter(|s| s.session == session);
        let same = |s: &&Sent| s.text_hash == text_hash && now - s.at_unix < SAME_SECS;
        if let Some(sent) = own.clone().find(same) {
            return Look::Again(sent.answer);
        }
        // Room is there again when the oldest one is an hour old.
        let own_full = own.clone().count() >= PER_SESSION;
        let own_again = own.next().filter(|_| own_full);
        let all_again = self.0.front().filter(|_| self.0.len() >= PER_HOUR);
        let again = |s: &Sent| s.at_unix + HOUR_SECS;
        match (own_again.map(again), all_again.map(again)) {
            (None, None) => Look::Goes,
            (own, all) => Look::Waits(Full {
                again_unix: own.max(all).unwrap_or(now),
                own: own >= all,
            }),
        }
    }

    /// The answer to what was last said for `session` within the hour.
    fn lately(&self, session: &str, now: i64) -> Option<TellAnswer> {
        let mut own = self.0.iter().rev().filter(|s| s.session == session);
        own.find(|s| now - s.at_unix < HOUR_SECS).map(|s| s.answer)
    }

    fn note(&mut self, session: &str, text: &str, now: i64, answer: TellAnswer) {
        self.0.push_back(Sent {
            at_unix: now,
            session: session.to_string(),
            text_hash: hash(text),
            answer,
        });
    }
}

// ---------------------------------------------------------------------------
// The route
// ---------------------------------------------------------------------------

fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

/// The live session in `term`, as the daemon has verified it.
pub(crate) async fn session_in(state: &Arc<KbHandles>, term: &str) -> Option<(LiveRow, LiveState)> {
    if !state.config.read().await.terminal.enabled() || !super::binding::is_valid_term_id(term) {
        return None;
    }
    let find = || {
        let found = state.live_registry.session_for_term(term, now_unix());
        found.map(|(row, live, _)| (row, live))
    };
    if let Some(found) = find() {
        return Some(found);
    }
    // "It is live" is often said of this very daemon, seconds after its restart,
    // when it knows no session yet: then the runner says who is in the terminal.
    let entry = rebind::attested(state, term).await.ok()??;
    let sid = entry.session_id?;
    rebind::rebind_for(state, &sid, None, std::time::Duration::ZERO).await;
    find()
}

async fn deliver(
    state: &Arc<KbHandles>,
    term: &str,
    line: ToldLine,
) -> Result<TellAnswer, NotTold> {
    let Some((row, live)) = session_in(state, term).await else {
        return Err(NotTold::NoSession);
    };
    // Held over the sending: the same line at the same moment waits here for the
    // answer of the first one.
    let mut book = state.terminals.tells.lock().await;
    let now = now_unix();
    let sid = &row.session_id;
    match book.look(sid, &line.text, now) {
        Look::Goes => {}
        Look::Again(answer) => return Ok(answer),
        Look::Waits(full) => return Err(NotTold::TooMany(full)),
    }
    let line = ToldLine {
        at_unix: now,
        ..line
    };
    // First on the row: a page that is in front shows it instead of the device.
    if !state.live_registry.tell(sid, line.clone()) {
        return Err(NotTold::NoSession);
    }
    emit_session_told(state, &row, live);
    let reached = push::say_told(state, term, &row, &line.text, now).await;
    let answer = TellAnswer::from(reached);
    book.note(sid, &line.text, now, answer);
    tracing::info!(
        term = %term,
        sent = answer.sent,
        waiting = answer.waiting,
        missed = answer.missed,
        "tell: a line for the operator"
    );
    Ok(answer)
}

/// So many memories wait for an answer. Once an hour: asked again it says what
/// became of the first one.
async fn deliver_memories(state: &Arc<KbHandles>, count: usize) -> Result<TellAnswer, NotTold> {
    let mut book = state.terminals.tells.lock().await;
    let now = now_unix();
    if let Some(answer) = book.lately(OF_MEMORIES, now) {
        return Ok(answer);
    }
    if let Look::Waits(full) = book.look(OF_MEMORIES, "", now) {
        return Err(NotTold::TooMany(full));
    }
    let answer = TellAnswer::from(push::say_to_check(state, count, now).await);
    book.note(OF_MEMORIES, "", now, answer);
    tracing::info!(
        sent = answer.sent,
        waiting = answer.waiting,
        missed = answer.missed,
        "tell: memories wait for an answer"
    );
    Ok(answer)
}

fn no_line(why: NotALine) -> Response<Body> {
    let bad = |what| problem(ERR_BAD_TELL, StatusCode::BAD_REQUEST, "Bad Request", what);
    match why {
        NotALine::Empty => bad("there is nothing to tell: the text is empty"),
        NotALine::Long => bad("the text is longer than 160 characters"),
        NotALine::Unprintable => bad("the text must be one line without control characters"),
        NotALine::Secret => problem(
            ERR_TELL_SECRET,
            StatusCode::UNPROCESSABLE_ENTITY,
            "Unprocessable Entity",
            "the text looks like it holds a secret, so it was not sent",
        ),
    }
}

#[derive(Serialize)]
struct TooManyBody<'a> {
    r#type: &'static str,
    title: &'static str,
    status: u16,
    detail: &'a str,
    again_unix: i64,
}

fn too_many(full: Full, now: i64) -> Response<Body> {
    let status = StatusCode::TOO_MANY_REQUESTS;
    let body = TooManyBody {
        r#type: ERR_TELL_TOO_MANY,
        title: "Too Many Requests",
        status: status.as_u16(),
        detail: if full.own {
            "this session has sent 6 lines within an hour, which is the most"
        } else {
            "the sessions have sent 20 lines within an hour, which is the most"
        },
        again_unix: full.again_unix,
    };
    let payload = serde_json::to_string(&body).unwrap_or_else(|_| "{}".to_string());
    let wait = (full.again_unix - now).max(1).to_string();
    let headers = [
        (header::CONTENT_TYPE, "application/problem+json".to_string()),
        (header::RETRY_AFTER, wait),
    ];
    no_store((status, headers, payload).into_response())
}

/// `POST /api/tell` — one line to the operator's devices and onto the row of the
/// terminal it is from; or that memories wait for an answer.
pub async fn tell(State(state): State<Arc<KbHandles>>, body: Bytes) -> Response<Body> {
    let ask: TellAsk = match parse_body(&body) {
        Ok(ask) => ask,
        Err(e) => return e,
    };
    // Detached: a client that goes away never leaves a line sent and not noted.
    let task = match ask {
        TellAsk::Memories(MemoriesAsk { memories }) => {
            if !(1..=MAX_MEMORIES).contains(&memories) {
                return problem(
                    ERR_BAD_TELL,
                    StatusCode::BAD_REQUEST,
                    "Bad Request",
                    "memories must be 1 to 3",
                );
            }
            tokio::spawn(async move { deliver_memories(&state, memories).await })
        }
        TellAsk::Line(LineAsk { term, text }) => {
            let line = match ToldLine::parse(&text, now_unix()) {
                Ok(line) => line,
                Err(why) => return no_line(why),
            };
            tokio::spawn(async move { deliver(&state, &term, line).await })
        }
    };
    match task.await {
        Ok(Ok(answer)) => no_store(axum::Json(answer).into_response()),
        Ok(Err(NotTold::NoSession)) => problem(
            ERR_TELL_NO_SESSION,
            StatusCode::NOT_FOUND,
            "Not Found",
            "no session that kb knows runs in this terminal",
        ),
        Ok(Err(NotTold::TooMany(full))) => too_many(full, now_unix()),
        Err(_) => problem(
            ERR_TELL_FAILED,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal Server Error",
            "it is not known whether the line was sent",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::push::store::{self, NewDevice};
    use crate::terminal::push::TermPushQuietWrite;
    use crate::terminal::when_done::tests::{beat, rig, SID, TERM};

    const P256DH: &str =
        "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";

    const NOBODY: TellAnswer = TellAnswer {
        sent: 0,
        waiting: 0,
        until_unix: None,
        missed: 0,
    };

    #[test]
    fn a_session_has_six_an_hour_and_all_of_them_twenty() {
        let mut book = TellBook::default();
        let mut send = |session: &str, text: &str, now: i64| {
            let look = book.look(session, text, now);
            if look == Look::Goes {
                book.note(session, text, now, NOBODY);
            }
            look
        };
        let waits = |again_unix, own| Look::Waits(Full { again_unix, own });
        for n in 0..6 {
            assert_eq!(send("a", &format!("line {n}"), 1_000 + n), Look::Goes);
        }
        assert_eq!(send("a", "one more", 1_010), waits(4_600, true));
        // Another session has its own six.
        assert_eq!(send("b", "one more", 1_010), Look::Goes);
        // A refused one does not count: at the hour there is room for one.
        assert_eq!(send("a", "one more", 4_599), waits(4_600, true));
        assert_eq!(send("a", "one more", 4_600), Look::Goes);
        assert_eq!(send("a", "and another", 4_600), waits(4_601, true));

        let mut book = TellBook::default();
        for n in 0..20 {
            let session = format!("s{}", n / 5);
            assert_eq!(book.look(&session, &format!("{n}"), 100 + n), Look::Goes);
            book.note(&session, &format!("{n}"), 100 + n, NOBODY);
        }
        assert_eq!(book.look("new", "x", 200), waits(3_700, false));
        assert_eq!(book.look("new", "x", 3_700), Look::Goes);
    }

    #[test]
    fn the_same_line_again_is_answered_like_the_first() {
        let mut book = TellBook::default();
        let first = TellAnswer { sent: 2, ..NOBODY };
        book.note("a", "It is live", 1_000, first);
        assert_eq!(book.look("a", "It is live", 1_599), Look::Again(first));
        assert_eq!(book.look("a", "It is live", 1_600), Look::Goes);
        assert_eq!(book.look("a", "It is live!", 1_001), Look::Goes);
        assert_eq!(book.look("b", "It is live", 1_001), Look::Goes);
        // Also when the hour is full.
        for n in 0..5 {
            book.note("a", &format!("{n}"), 1_001, NOBODY);
        }
        assert_eq!(book.look("a", "It is live", 1_002), Look::Again(first));
        // What is kept of it is no text.
        assert!(!format!("{book:?}").contains("live"));
    }

    async fn post(state: &Arc<KbHandles>, term: &str, text: &str) -> (u16, serde_json::Value) {
        let body = serde_json::json!({ "term": term, "text": text }).to_string();
        let resp = tell(State(Arc::clone(state)), Bytes::from(body)).await;
        assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
        let status = resp.status();
        if status == StatusCode::TOO_MANY_REQUESTS {
            assert!(resp.headers().contains_key(header::RETRY_AFTER));
        }
        let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024).await;
        let body = serde_json::from_slice(&bytes.unwrap()).unwrap();
        (status.as_u16(), body)
    }

    fn told(state: &KbHandles) -> Option<String> {
        let rows = state.live_registry.snapshot(now_unix());
        let row = rows.into_iter().find(|(r, _, _)| r.session_id == SID)?.0;
        row.told.map(|t| t.text)
    }

    #[tokio::test]
    async fn it_stands_on_the_row_until_the_session_ends_and_no_event_has_it() {
        let rig = rig().await;
        let state = &rig.state;
        beat(state, SID, "start");
        let mut events = state.bus.subscribe();
        let nobody = serde_json::json!({"sent": 0, "waiting": 0, "missed": 0});
        assert_eq!(post(state, TERM, " It is live ").await, (200, nobody));
        assert_eq!(told(state).as_deref(), Some("It is live"));

        // One event, which says how the session stands: a page reads the row.
        let mut kinds = Vec::new();
        while let Ok(event) = events.try_recv() {
            assert!(!event.payload.to_string().contains("live"), "{event:?}");
            kinds.push(event.type_);
        }
        assert_eq!(kinds, ["session.state"]);

        beat(state, SID, "prompt");
        beat(state, SID, "turn_end");
        assert_eq!(told(state).as_deref(), Some("It is live"));
        beat(state, SID, "end");
        assert_eq!(told(state), None);
        let (status, body) = post(state, TERM, "It is live").await;
        assert_eq!((status, &body["type"]), (404, &ERR_TELL_NO_SESSION.into()));
    }

    #[tokio::test]
    async fn what_is_refused_is_not_repeated_and_changes_nothing() {
        let rig = rig().await;
        let state = &rig.state;
        beat(state, SID, "start");
        let secret = format!("the key is ghp_{}", "a1B2".repeat(9));
        let long = "synthetic".repeat(18);
        for (term, text, status, urn) in [
            (TERM, "  ", 400, ERR_BAD_TELL),
            (TERM, long.as_str(), 400, ERR_BAD_TELL),
            (TERM, "synthetic\nline", 400, ERR_BAD_TELL),
            (TERM, "synthetic \u{202E}line", 400, ERR_BAD_TELL),
            (TERM, secret.as_str(), 422, ERR_TELL_SECRET),
            ("otherone", "synthetic", 404, ERR_TELL_NO_SESSION),
            ("NOT AN ID", "synthetic", 404, ERR_TELL_NO_SESSION),
        ] {
            let (got, body) = post(state, term, text).await;
            assert_eq!((got, &body["type"]), (status, &urn.into()), "{urn}");
            let body = body.to_string();
            assert!(!body.contains("synthetic") && !body.contains("ghp_"));
        }
        for body in ["", "{}", r#"{"term":"abcd1234","text":"x","to":"y"}"#] {
            let resp = tell(State(Arc::clone(state)), Bytes::from(body)).await;
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{body}");
        }
        assert_eq!(told(state), None);
        // None of them counted: all six are left.
        for n in 0..6 {
            assert_eq!(post(state, TERM, &format!("line {n}")).await.0, 200);
        }
        let (status, body) = post(state, TERM, "line 6").await;
        assert_eq!((status, &body["type"]), (429, &ERR_TELL_TOO_MANY.into()));
        let again = body["again_unix"].as_i64().unwrap() - now_unix();
        assert!((3_500..=3_600).contains(&again), "{again}");
        assert_eq!(told(state).as_deref(), Some("line 5"));
        assert_eq!(post(state, TERM, "line 5").await.0, 200, "it went already");

        state.config.write().await.terminal.enabled = Some(false);
        assert_eq!(post(state, TERM, "line 5").await.0, 404);
    }

    /// Quiet hours that began a while ago and go on for hours, whenever it runs.
    fn around(now: i64) -> TermPushQuietWrite {
        let quarter = (now.rem_euclid(86_400) / 900) as u16;
        TermPushQuietWrite {
            on: true,
            from: (quarter + 92) % 96 * 15,
            to: (quarter + 8) % 96 * 15,
            questions: true,
        }
    }

    #[tokio::test]
    async fn in_the_quiet_hours_it_is_kept_by_its_ids_and_the_answer_says_until_when() {
        let rig = rig().await;
        let state = &rig.state;
        beat(state, SID, "start");
        let device = NewDevice {
            name: "Synthetic phone".into(),
            endpoint: "https://push.example.net/synthetic".into(),
            p256dh: P256DH.into(),
            auth: "BTBZMqHH6r4Tts7J_aSIgg".into(),
            finished: false,
            zone: Some("UTC".into()),
            always: None,
        };
        let now = now_unix();
        store::add(&state.paths, device, now).unwrap();
        store::set_quiet(&state.paths, 0, around(now)).unwrap();

        let (status, body) = post(state, TERM, "It is live").await;
        assert_eq!(status, 200);
        assert_eq!((&body["sent"], &body["waiting"]), (&0.into(), &1.into()));
        let until = body["until_unix"].as_i64().unwrap();
        assert!(until > now && until <= now + 2 * 3600, "{until}");
        assert_eq!(until % 900, 0);
        // Answered like the first one, and kept once.
        assert_eq!(post(state, TERM, "It is live").await, (200, body));

        let file = std::fs::read_to_string(state.paths.term_push_file()).unwrap();
        assert!(!file.contains("It is live"), "a text is never written");
        let mut book = store::read(&state.paths).unwrap().unwrap();
        let held = book.devices.remove(0).held;
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].kind, push::Kind::Told);
        assert_eq!(held[0].term.as_deref(), Some(TERM));
        assert_eq!(held[0].session.as_deref(), Some(SID));
        assert_eq!(told(state).as_deref(), Some("It is live"));
    }

    async fn post_memories(state: &Arc<KbHandles>, body: &str) -> (u16, serde_json::Value) {
        let resp = tell(State(Arc::clone(state)), Bytes::from(body.to_string())).await;
        let status = resp.status().as_u16();
        let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024).await;
        (status, serde_json::from_slice(&bytes.unwrap()).unwrap())
    }

    #[tokio::test]
    async fn memories_that_wait_need_no_terminal_and_are_said_once_an_hour() {
        let rig = rig().await;
        let state = &rig.state;
        // A number from 1 to 3, and nothing beside it.
        for body in [
            r#"{"memories":0}"#,
            r#"{"memories":4}"#,
            r#"{"memories":-1}"#,
            r#"{"memories":1,"text":"x"}"#,
            r#"{"memories":1,"term":"abcd1234","text":"x"}"#,
        ] {
            assert_eq!(post_memories(state, body).await.0, 400, "{body}");
        }
        let nobody = serde_json::json!({"sent": 0, "waiting": 0, "missed": 0});
        let said = post_memories(state, r#"{"memories":2}"#).await;
        assert_eq!(said, (200, nobody.clone()));
        let again = post_memories(state, r#"{"memories":3}"#).await;
        assert_eq!(again, (200, nobody));
        let book = state.terminals.tells.lock().await;
        assert_eq!(book.0.len(), 1, "the second one was not sent");
        let at = book.0[0].at_unix;
        assert!(book.lately(OF_MEMORIES, at + HOUR_SECS - 1).is_some());
        assert!(book.lately(OF_MEMORIES, at + HOUR_SECS).is_none());
    }
}
