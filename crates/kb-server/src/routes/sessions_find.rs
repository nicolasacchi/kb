//! `POST /api/sessions/find`: the one search in past conversations, for the page
//! Search and for `kb search`.
//!
//! The words travel in the body and are written nowhere: no log line, no event,
//! no list of recent questions. A conversation found here never enters the
//! ranked search of documents nor recall (invariant #11 R0); this is a list of
//! its own, on request.
//!
//! Two lists, made at the same time. [`past_text`] has the conversations that
//! hold the words, with the lines, and [`past_names`] puts before them those that
//! a person gave such a name; no model is asked. Recollect has those that
//! are about the same thing. It may be late or fail without a loss for the
//! first, and is then named in `degraded`.

use std::collections::HashSet;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::Response;
use axum::response::IntoResponse;
use kb_core::find_words::Asked;
use kb_core::sessions::links::SessionWay;
use kb_core::sessions::live::scrub_line_opt;
use kb_core::sessions::ProjectRule;
use kb_core::storage::sqlite::SessionScope;
use serde::{Deserialize, Serialize};

use crate::middleware::error_to_problem_json;
use crate::routes::context::{degraded_of, within_deadline, DegradedLane, QueryErrorClass};
use crate::routes::past_names;
use crate::routes::past_text::{
    self, line_with_most, project_of, runs_among, title_of, MAX_LINE_CHARS,
};
use crate::routes::search_project::{projects_named, FoundProject};
use crate::routes::sessions::{
    project_rule, recollect_compose, session_rows_until, RecollectForFind, RecollectParams,
    RecollectWay,
};
use crate::routes::terms::no_store;
use crate::routes::{ask_text, check_ask, read_ask, refuse_ask, MAX_ASK_CHARS};
use crate::state::KbHandles;

/// The answer's schema.
const SCHEMA: &str = "kb-sessions-find/1";

/// The most conversations of one list when nothing is asked.
const DEFAULT_LIMIT: u32 = 12;
/// How many recollect gives at most.
const NEAR_LIMIT: u32 = 30;
/// How long recollect has, and how much longer its answer is waited for.
const NEAR_TIME: Duration = Duration::from_secs(3);
const NEAR_GRACE: Duration = Duration::from_millis(500);
/// How long its answer may take to learn which of them are runs.
const RUNS_TIME: Duration = Duration::from_millis(300);

const FIELDS: &str = "text, project, folder, tool, since_unix, until_unix, limit";

// What is asked. No `Debug`: the text must not reach a log line by accident.
// (Plain comments: ts-rs would copy doc comments into the generated TS file.)
//
// A field this daemon does not know is refused: a filter that is not applied
// must not look as if it were.
//
// `project`: the id or the label of a project, as a list shows it; of several
// with one name all are meant. `folder`: as the sessions list takes it. `tool`: a harness, such
// as `claude` or `omp`. `since_unix` (included) and `until_unix` (not included)
// are about the time of a message, not the start of its conversation.
// `limit`: the most conversations, 1 to 50.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionsFindRequest {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub since_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub until_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub limit: Option<u32>,
}

/// The question, checked; its text is one line. Or the refusal.
#[allow(clippy::result_large_err)]
fn question(body: &[u8]) -> Result<SessionsFindRequest, Response<Body>> {
    let mut ask: SessionsFindRequest = read_ask(body, FIELDS)?;
    ask.text = ask_text(&ask.text, MAX_ASK_CHARS)?;
    check_ask(
        ask.since_unix,
        ask.until_unix,
        ask.tool.as_deref(),
        ask.limit,
    )?;
    for (name, value) in [("project", &ask.project), ("folder", &ask.folder)] {
        if value.as_ref().is_some_and(|v| v.trim().is_empty()) {
            return Err(refuse_ask(format!("{name} is empty; leave it out")));
        }
    }
    Ok(ask)
}

// The wire types of the answer. No `Debug` where there is text.

// `sessions`: they hold the words, best first. `unread`: they may hold them, and
// were not read in time; no lines. `runs`: the runs that worked by themselves
// and hold the words, or may hold them (no lines); in no other list, and all of
// them, so that their number is what was found. `about`: about the same thing, none that is
// in the others. `more`: others may match and were not looked at. `partial`:
// something could not be searched, or not in time; `degraded` names the corpora
// (lane `words` for the first list, `recollect` and `recollect.vector` for
// `about`; the last one only lost the model and was answered by words).
// `projects`: every project that has the name that was asked for; empty when no
// project has it. Absent when none was asked for.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize)]
pub struct SessionsFindReply {
    pub schema: String,
    pub sessions: Vec<FoundConversation>,
    pub unread: Vec<FoundConversation>,
    pub runs: Vec<FoundConversation>,
    pub about: Vec<FoundAbout>,
    pub more: bool,
    pub partial: bool,
    pub degraded: Vec<DegradedLane>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub projects: Option<Vec<FoundProject>>,
}

// One conversation, whatever its tool. `helper_of`: it is a helper's own, and
// the one it worked for is not captured. `run`: it worked by itself, or maybe
// did. `started_by`: the session whose agent started the run, as the environment
// of the run said; often it is not known. `at_unix`: when its first line was said.
// `ended_unix`: its last activity. `ways`: other sessions of the same conversation
// that hold the words too, each with the lines that are its own: they have no
// place of their own in the list. One without lines was not read in time.
// `origin`: the session it came from; only where `ways` are named.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize)]
pub struct FoundConversation {
    pub session_id: String,
    pub kb: String,
    pub title: String,
    pub project: Option<String>,
    pub harness: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub helper_of: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub run: Option<FoundRun>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub started_by: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub at_unix: i64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub ended_unix: i64,
    pub how: Option<FoundHow>,
    pub lines: Vec<FoundLine>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub ways: Option<Vec<FoundConversation>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub origin: Option<SessionWay>,
}

// A run that worked by itself: nobody could go on talking to it. `recorded`: the
// capture says how it was started. `guess`: it does not, and its one request
// reads like a brief.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FoundRun {
    Recorded,
    Guess,
}

// How a conversation matches, the best first: by the name a person gave it (it
// can have no lines then), the whole phrase, all the words in one message, all
// the words but not in one message.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FoundHow {
    Name,
    Phrase,
    Message,
    Conversation,
}

// Whose words a line has, in the order they are shown: the operator's own in the
// main conversation, the agent's, what a recorded run was asked, a helper's (what
// it was asked included), what kb handed over, what a tool was told or answered.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FoundWho {
    You,
    Agent,
    Brief,
    Helper,
    Kb,
    Tool,
}

// One line with the words, cut around them. `turn` is the turn it stands in: of
// the conversation, or of `helper_session`, or of the helper `helper_agent` in
// the capture of the conversation (`?agent=` of its view). `helper`: its name.
// `part`: a long conversation is captured in parts, each with a page of its own;
// this is the session of the one that has the turn, when that is not the first.
// With `helper_agent`: the session whose capture has it, when that is a helper's.
// `left_behind`: the conversation went back from this message.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, Serialize)]
pub struct FoundLine {
    pub who: FoundWho,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub helper: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub helper_session: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub helper_agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub part: Option<String>,
    pub turn: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub at_unix: i64,
    pub text: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<bool>", optional))]
    pub left_behind: bool,
}

// A conversation about the same thing. `text`: a line of its digest, or of its
// first prompt; of the helper's when `helper` is there. `at_unix`: its last
// activity, not after the period asked for. `run`: as of a conversation; those
// that are one are last. `ways`, `origin`: as recollect has them, for the other
// sessions of the same conversation.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize)]
pub struct FoundAbout {
    pub session_id: String,
    pub kb: String,
    pub title: String,
    pub project: Option<String>,
    pub harness: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub at_unix: i64,
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub helper: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub helper_session: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub run: Option<FoundRun>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<Vec<RecollectWay>>", optional))]
    pub ways: Vec<RecollectWay>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub origin: Option<SessionWay>,
}

/// `POST /api/sessions/find`.
pub async fn find(State(state): State<Arc<KbHandles>>, body: Bytes) -> Response<Body> {
    let ask = match question(&body) {
        Ok(ask) => ask,
        Err(refused) => return refused,
    };
    let Some(asked) = Asked::new(&ask.text) else {
        return refuse_ask("this text cannot be searched");
    };
    let limit = ask.limit.unwrap_or(DEFAULT_LIMIT) as usize;
    let rule = project_rule(&state).await;
    let scope = SessionScope {
        project: rule.asked(ask.project.as_deref().unwrap_or_default()),
        folder: ask.folder.as_deref().map(|f| f.trim().to_string()),
        from: ask.since_unix,
        until: ask.until_unix,
        harness: ask.tool.iter().cloned().collect(),
    };
    let (words, near) = both(
        Box::pin(past_names::find(
            &state, &ask.text, &asked, &scope, &rule, limit,
        )),
        Box::pin(nearby(&state, &ask, &asked, &rule)),
        NEAR_TIME + NEAR_GRACE,
    )
    .await;
    let near = near.unwrap_or_else(|| Nearby::missed(&state, QueryErrorClass::Timeout));
    let no_words = words.as_ref().is_none_or(|w| w.silent);
    if no_words && near.about.is_empty() && !near.degraded.is_empty() {
        return no_store(error_to_problem_json(&kb_core::Error::Internal(
            anyhow::anyhow!("the past conversations could not be searched"),
        )));
    }

    let mut found = words.unwrap_or_else(|| past_text::Found {
        degraded: missed(&state, "words", QueryErrorClass::Other),
        ..Default::default()
    });
    let mut about = not_named(near.about, &mut found.named);
    let more = found.more
        || near.more
        || (near.full && about.len() < limit)
        || found.sessions.len() > limit
        || about.len() > limit;
    found.sessions.truncate(limit);
    about.truncate(limit);
    found.degraded.extend(near.degraded);
    let reply = SessionsFindReply {
        schema: SCHEMA.to_string(),
        sessions: found.sessions,
        unread: found.unread,
        runs: found.runs,
        about,
        more,
        partial: found.partial || !found.degraded.is_empty(),
        degraded: found.degraded,
        projects: ask.project.as_deref().map(|p| projects_named(&rule, p)),
    };
    no_store(axum::Json(reply).into_response())
}

/// The answers of two searches that run at the same time. The second gets `time`
/// and never holds up the first beyond it: `None` when it was late.
async fn both<A, B>(
    words: impl Future<Output = A>,
    near: impl Future<Output = B>,
    time: Duration,
) -> (A, Option<B>) {
    let near = within_deadline(Some(Instant::now() + time), near);
    let (words, near) = tokio::join!(words, near);
    (words, near.ok())
}

/// What recollect gave.
#[derive(Default)]
struct Nearby {
    /// Best first, each with the key of its conversation.
    about: Vec<(String, FoundAbout)>,
    degraded: Vec<DegradedLane>,
    /// Captures are left that nobody looked at.
    more: bool,
    /// It gave as many as it can.
    full: bool,
}

impl Nearby {
    fn missed(state: &KbHandles, class: QueryErrorClass) -> Self {
        Self {
            degraded: missed(state, "recollect", class),
            ..Default::default()
        }
    }
}

/// Those of `about` whose conversation is not in `named` yet, each once.
/// Recollect lists the parts of a chain one by one.
fn not_named<T>(about: Vec<(String, T)>, named: &mut HashSet<String>) -> Vec<T> {
    let new = about
        .into_iter()
        .filter(|(key, _)| named.insert(key.clone()));
    new.map(|(_, found)| found).collect()
}

/// The conversations about the same thing, as recollect ranks them.
async fn nearby(
    state: &Arc<KbHandles>,
    ask: &SessionsFindRequest,
    asked: &Asked,
    rule: &ProjectRule,
) -> Nearby {
    let params = RecollectParams {
        q: Some(ask.text.clone()),
        similar_to: None,
        folder: ask.folder.clone(),
        project: ask.project.clone(),
        since: None,
        harness: ask.tool.clone(),
        limit: Some(NEAR_LIMIT),
        deadline_ms: Some(NEAR_TIME.as_millis() as u64),
        tree: None,
        embed_misses: Default::default(),
        find: RecollectForFind {
            from: ask.since_unix,
            until: ask.until_unix,
            quiet: true,
        },
    };
    let Ok(got) = recollect_compose(Arc::clone(state), params).await else {
        return Nearby::missed(state, QueryErrorClass::Other);
    };
    let ids: Vec<String> = got.sessions.iter().map(|s| s.session_id.clone()).collect();
    let full = ids.len() >= NEAR_LIMIT as usize;
    let (rows, silent) = session_rows_until(state, &ids, None, "recollect").await;
    let runs = within_deadline(Some(Instant::now() + RUNS_TIME), runs_among(state, &rows));
    let runs = runs.await.unwrap_or_default();
    let known = crate::session_links::known(state).await;
    // The line with the words, else the text itself.
    let line_of = |t: String| {
        let line = line_with_most(&t, asked).unwrap_or(t);
        scrub_line_opt(&line, MAX_LINE_CHARS)
    };
    let about = got.sessions.into_iter().filter_map(|s| {
        let row = rows.get(&s.session_id)?;
        let ended = row.ended_at.max(row.started_at);
        let texts = [s.summary.as_deref(), s.first_user_prompt.as_deref()];
        let mut texts = texts.into_iter().flatten();
        let text = texts
            .clone()
            .find_map(|t| line_with_most(t, asked))
            .or_else(|| texts.next().map(str::to_string));
        let found = FoundAbout {
            title: title_of(row, &s.session_id),
            project: project_of(row, rule),
            at_unix: ask.until_unix.map_or(ended, |until| ended.min(until - 1)),
            text: text.and_then(|t| scrub_line_opt(&t, MAX_LINE_CHARS)),
            helper: s
                .helper_name
                .and_then(|n| scrub_line_opt(&n, MAX_LINE_CHARS)),
            helper_session: s.helper_session_id,
            run: runs.contains(&s.session_id).then_some(FoundRun::Recorded),
            ways: s
                .ways
                .into_iter()
                .map(|w| RecollectWay {
                    display_name: scrub_line_opt(&w.display_name, MAX_LINE_CHARS)
                        .unwrap_or_default(),
                    summary: w.summary.and_then(line_of),
                    ..w
                })
                .collect(),
            origin: s.origin,
            session_id: s.session_id,
            kb: s.kb,
            harness: s.harness,
        };
        let one = known.shares.conversation(row.conversation_key());
        Some((one, found))
    });
    let mut about: Vec<(String, FoundAbout)> = about.collect();
    about.sort_by_key(|(_, found)| found.run.is_some());
    let mut degraded = got.degraded;
    degraded.extend(silent);
    Nearby {
        about,
        degraded,
        more: got.more_not_read,
        full,
    }
}

/// Every corpus with conversations, as one that did not answer.
fn missed(state: &KbHandles, lane: &str, class: QueryErrorClass) -> Vec<DegradedLane> {
    let corpora = state.session_kbs().into_iter();
    corpora
        .map(|(kb, _)| degraded_of(kb.as_str(), lane, class))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A model that never answers costs the word list nothing but the wait, and
    /// a failure of the second list is not one of the first.
    #[tokio::test]
    async fn the_word_list_comes_when_the_other_one_is_late() {
        let time = Duration::from_millis(20);
        let got = both(async { "words" }, std::future::pending::<()>(), time).await;
        assert_eq!(got, ("words", None));
        let slow_words = async {
            tokio::time::sleep(Duration::from_millis(60)).await;
            "words"
        };
        let got = both(slow_words, async { "near" }, time).await;
        assert_eq!(got, ("words", Some("near")));
    }

    #[test]
    fn a_conversation_that_is_named_is_not_about_the_same_thing_too() {
        let about = [("chain", 1), ("new", 2), ("new", 3)];
        let about = about.map(|(key, part)| (key.to_string(), part));
        let mut named = HashSet::from(["chain".to_string()]);
        assert_eq!(not_named(about.into(), &mut named), [2]);
    }

    fn status(body: &str) -> Option<u16> {
        question(body.as_bytes()).err().map(|r| r.status().as_u16())
    }

    #[test]
    fn a_question_is_checked_and_an_unknown_choice_is_not_dropped() {
        let ask = question(br#"{"text": " two\n words ", "tool": "omp"}"#).ok();
        assert_eq!(ask.map(|a| a.text), Some("two  words".to_string()));
        for refused in [
            "",
            "{}",
            r#"{"text": " "}"#,
            r#"{"text": "x", "projekt": "notes"}"#,
            r#"{"text": "x", "project": " "}"#,
            r#"{"text": "x", "folder": ""}"#,
            r#"{"text": "x", "tool": "emacs"}"#,
            r#"{"text": "x", "limit": 0}"#,
            r#"{"text": "x", "since_unix": 9, "until_unix": 9}"#,
        ] {
            assert_eq!(status(refused), Some(400), "{refused}");
        }
    }
}
