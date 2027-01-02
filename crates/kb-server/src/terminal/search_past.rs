//! `POST /api/terms/search/past` (SEARCH): one text, looked for in the captured
//! conversations, so that it is also found when its terminal is long gone.
//!
//! The sibling of [`super::search`], with the same body, the same gate as its
//! FIRST statement and the same rule for the text: it is content, so it travels
//! in the body, and neither it nor a line found is logged, put on an event or
//! kept. It needs no runner.
//!
//! The search itself is the one of the page Search and of `kb search`
//! ([`past_names`]), so the same words name the same conversations. What is this
//! route's own is the gate, and the terminal each conversation runs in now.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, Response};
use axum::response::IntoResponse;
use axum::Extension;
use kb_core::find_words::Asked;
use kb_core::sessions::links::SessionWay;
use kb_core::storage::sqlite::SessionScope;
use serde::Serialize;

use crate::middleware::{error_to_problem_json, Identity};
use crate::routes::past_names;
use crate::routes::past_text::Found;
use crate::routes::sessions::project_rule;
use crate::routes::sessions_find::{FoundConversation, FoundHow, FoundLine, FoundRun, FoundWho};
use crate::routes::terms::{bad_request, no_store};
use crate::state::KbHandles;
use crate::terminal::gate::gate;
use crate::terminal::open_terms::term_of_session;
use crate::terminal::search::text_of;

/// The answer's schema.
const SCHEMA: &str = "kb-term-search-past/1";

/// The most conversations one answer has.
const MAX_SESSIONS: usize = 12;

// The wire types. No `Debug` where there is text: it must not be formatted into
// a log line or a panic message by accident. (Plain comments: ts-rs would copy
// doc comments into the generated TS files.)

// `runs`: the runs that worked by themselves; in no other list, and all of them.
// `more`: other conversations may hold the text too. `partial`: something could
// not be searched, or not in time.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize)]
pub struct TermSearchPastReply {
    pub schema: String,
    pub sessions: Vec<TermSearchPastSession>,
    pub runs: Vec<TermSearchPastSession>,
    pub more: bool,
    pub partial: bool,
}

// One conversation. `open_term`: the terminal it runs in now. `by_name`: a person
// gave it a name with these words. No `lines`: it may hold the text, but was not
// read in time; with `by_name` the text is only in the name.
// `run`, `started_by`: as the page Search has them.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize)]
pub struct TermSearchPastSession {
    pub session_id: String,
    pub kb: String,
    pub title: String,
    pub project: Option<String>,
    pub harness: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub ended_unix: i64,
    pub open_term: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub run: Option<FoundRun>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub started_by: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<bool>", optional))]
    pub by_name: bool,
    pub lines: Vec<TermSearchPastLine>,
    // The other ways of the same conversation that hold the text too, each with
    // its own lines: they have no place of their own in the list.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub ways: Option<Vec<TermSearchPastSession>>,
    // The session it came from; only where `ways` are named.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub origin: Option<SessionWay>,
}

// One line that holds the text, cut around it. `turn`: the turn it stands in, as
// the session page names it. `session_id`: the page of that turn when it is not
// the conversation's own: a helper's, or a later part's. `helper_agent`: the
// helper has no page; this names it in the conversation, or in `session_id` when
// that is there too (`?agent=` of the page).
// `helper`: its name. `left_behind`: the conversation went back and left it.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize)]
pub struct TermSearchPastLine {
    pub turn: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub helper_agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub helper: Option<String>,
    pub role: TermSearchPastRole,
    pub text: String,
    pub left_behind: bool,
}

// `brief`: what a run was asked. `kb`: a prompt that kb handed over. Nobody typed
// either there.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TermSearchPastRole {
    User,
    Assistant,
    Brief,
    Helper,
    Kb,
    Tool,
}

/// `POST /api/terms/search/past`.
pub async fn search(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let text = match text_of(&body) {
        Ok(text) => text,
        Err(e) => return e,
    };
    let Some(asked) = Asked::new(&text) else {
        return bad_request("this text cannot be searched");
    };
    let rule = project_rule(&state).await;
    let everything = SessionScope::default();
    let found = past_names::find(&state, &text, &asked, &everything, &rule, MAX_SESSIONS).await;
    let Some(found) = found.filter(|f| !f.silent) else {
        return no_store(error_to_problem_json(&kb_core::Error::Internal(
            anyhow::anyhow!("the past conversations could not be searched"),
        )));
    };
    let now = chrono::Utc::now().timestamp();
    let reply = reply(found, |session| runs_in(&state, session, now));
    no_store(axum::Json(reply).into_response())
}

/// The terminal `session` runs in. One that was quiet for long still does: a
/// second program on its transcript would write over the first.
fn runs_in(state: &KbHandles, session: &str, now: i64) -> Option<String> {
    let live = &state.live_registry;
    live.term_for_session(session, now)
        .or_else(|| live.bound_term_ignoring_silence(session))
        .or_else(|| term_of_session(state, session))
}

/// The answer of this page. Those that were not read stand last.
fn reply(found: Found, runs_in: impl Fn(&str) -> Option<String>) -> TermSearchPastReply {
    let partial = found.partial || !found.degraded.is_empty();
    let all = found.sessions.len() + found.unread.len();
    let sessions = found.sessions.into_iter().chain(found.unread);
    TermSearchPastReply {
        schema: SCHEMA.to_string(),
        sessions: sessions
            .take(MAX_SESSIONS)
            .map(|s| session(s, &runs_in))
            .collect(),
        runs: found
            .runs
            .into_iter()
            .map(|s| session(s, &runs_in))
            .collect(),
        more: found.more || all > MAX_SESSIONS,
        partial,
    }
}

fn session(
    s: FoundConversation,
    runs_in: &dyn Fn(&str) -> Option<String>,
) -> TermSearchPastSession {
    // A helper has no terminal of its own; it runs where its root does.
    let of_root = || s.helper_of.as_deref().and_then(runs_in);
    let open_term = runs_in(&s.session_id).or_else(of_root);
    let ways = s.ways;
    TermSearchPastSession {
        open_term,
        by_name: s.how == Some(FoundHow::Name),
        session_id: s.session_id,
        kb: s.kb,
        title: s.title,
        project: s.project,
        harness: s.harness,
        ended_unix: s.ended_unix,
        run: s.run,
        started_by: s.started_by,
        lines: s.lines.into_iter().map(line).collect(),
        ways: ways.map(|ways| ways.into_iter().map(|w| session(w, runs_in)).collect()),
        origin: s.origin,
    }
}

fn line(l: FoundLine) -> TermSearchPastLine {
    TermSearchPastLine {
        turn: l.turn,
        session_id: l.part.or(l.helper_session),
        helper_agent: l.helper_agent,
        helper: l.helper,
        role: match l.who {
            FoundWho::You => TermSearchPastRole::User,
            FoundWho::Agent => TermSearchPastRole::Assistant,
            FoundWho::Brief => TermSearchPastRole::Brief,
            FoundWho::Helper => TermSearchPastRole::Helper,
            FoundWho::Kb => TermSearchPastRole::Kb,
            FoundWho::Tool => TermSearchPastRole::Tool,
        },
        text: l.text,
        left_behind: l.left_behind,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found_line(who: FoundWho) -> FoundLine {
        FoundLine {
            who,
            helper: None,
            helper_session: None,
            helper_agent: None,
            part: None,
            turn: Some("t-1".into()),
            at_unix: 1,
            text: "a needle".into(),
            left_behind: false,
        }
    }

    fn conversation(id: &str, lines: Vec<FoundLine>) -> FoundConversation {
        FoundConversation {
            session_id: id.into(),
            kb: "mem".into(),
            title: id.into(),
            project: None,
            harness: "omp".into(),
            helper_of: None,
            run: None,
            started_by: None,
            at_unix: 1,
            ended_unix: 2,
            how: (!lines.is_empty()).then_some(FoundHow::Phrase),
            lines,
            ways: None,
            origin: None,
        }
    }

    #[test]
    fn what_was_not_read_is_last_and_too_many_are_more() {
        let ids = |n: usize| (0..n).map(|i| conversation(&format!("s{i:02}"), Vec::new()));
        let answer = |sessions: usize, unread: usize| {
            let found = Found {
                sessions: ids(sessions).collect(),
                unread: ids(unread).collect(),
                ..Default::default()
            };
            let reply = reply(found, |_| None);
            (reply.sessions.len(), reply.more, reply.partial)
        };
        assert_eq!(answer(2, 1), (3, false, false));
        assert_eq!(answer(MAX_SESSIONS, 0), (MAX_SESSIONS, false, false));
        assert_eq!(answer(MAX_SESSIONS, 1), (MAX_SESSIONS, true, false));
    }

    #[test]
    fn a_run_is_not_among_the_conversations_and_takes_no_place_of_theirs() {
        let run = |id: &str| FoundConversation {
            run: Some(FoundRun::Recorded),
            started_by: Some("boss".into()),
            ..conversation(id, vec![found_line(FoundWho::Brief)])
        };
        let own = (0..MAX_SESSIONS).map(|i| conversation(&format!("s{i:02}"), Vec::new()));
        let found = Found {
            sessions: own.collect(),
            runs: vec![run("r1"), run("r2")],
            ..Default::default()
        };
        let reply = reply(found, |_| None);
        assert_eq!((reply.sessions.len(), reply.more), (MAX_SESSIONS, false));
        let ids: Vec<&str> = reply.runs.iter().map(|r| r.session_id.as_str()).collect();
        assert_eq!(ids, ["r1", "r2"]);
        let first = serde_json::to_value(&reply.runs[0]).unwrap();
        assert_eq!(first["run"], "recorded");
        assert_eq!(first["started_by"], "boss");
        assert_eq!(first["lines"][0]["role"], "brief");
        let own = serde_json::to_value(&reply.sessions[0]).unwrap();
        assert!(own.get("run").is_none() && own.get("started_by").is_none());
    }

    #[test]
    fn another_way_stands_under_its_conversation_with_its_own_terminal() {
        let mut first = conversation("s1", vec![found_line(FoundWho::You)]);
        first.ways = Some(vec![conversation("s2", vec![found_line(FoundWho::Agent)])]);
        let found = Found {
            sessions: vec![first],
            ..Default::default()
        };
        let reply = reply(found, |s| (s == "s2").then(|| "term".to_string()));
        assert_eq!((reply.sessions.len(), reply.more), (1, false));
        assert_eq!(reply.sessions[0].open_term, None);
        let ways = reply.sessions[0].ways.as_deref().unwrap_or_default();
        assert_eq!(ways.len(), 1);
        assert_eq!(ways[0].open_term.as_deref(), Some("term"));
        assert_eq!(ways[0].lines.len(), 1);
    }

    #[test]
    fn a_conversation_that_is_called_so_says_it_and_no_other_does() {
        let mut called = conversation("a", Vec::new());
        called.how = Some(FoundHow::Name);
        let found = Found {
            sessions: vec![called, conversation("b", vec![found_line(FoundWho::You)])],
            ..Default::default()
        };
        let reply = serde_json::to_value(reply(found, |_| None)).unwrap();
        assert_eq!(reply["sessions"][0]["by_name"], true);
        assert!(reply["sessions"][1].get("by_name").is_none());
    }

    #[test]
    fn a_line_leads_to_the_page_that_has_it_and_a_helper_runs_where_its_root_does() {
        let own = FoundLine {
            helper_session: Some("kid".into()),
            ..found_line(FoundWho::Helper)
        };
        let later = FoundLine {
            part: Some("kid-p02".into()),
            ..own.clone()
        };
        let beside = FoundLine {
            helper: Some("Look".into()),
            helper_agent: Some("a1".into()),
            left_behind: true,
            ..found_line(FoundWho::Tool)
        };
        let mut alone = conversation("kid", vec![own, later, beside, found_line(FoundWho::You)]);
        alone.helper_of = Some("root".into());
        let found = Found {
            sessions: vec![alone],
            ..Default::default()
        };
        let reply = reply(found, |s| (s == "root").then(|| "term".to_string()));
        assert_eq!(reply.sessions[0].open_term.as_deref(), Some("term"));
        assert_eq!(
            serde_json::to_value(&reply.sessions[0].lines).unwrap(),
            serde_json::json!([
                {"turn": "t-1", "session_id": "kid", "role": "helper", "text": "a needle",
                    "left_behind": false},
                {"turn": "t-1", "session_id": "kid-p02", "role": "helper", "text": "a needle",
                    "left_behind": false},
                {"turn": "t-1", "helper_agent": "a1", "helper": "Look", "role": "tool",
                    "text": "a needle", "left_behind": true},
                {"turn": "t-1", "role": "user", "text": "a needle", "left_behind": false},
            ])
        );
    }
}
