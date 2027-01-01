//! The routes of [`super::restart`]: what the last restart of the machine closed,
//! and the operator's presses.
//!
//! `GET /api/terms/restart` and `GET /api/terms/restart/{id}` are `gate_read`;
//! `POST /api/terms/restart/{reopen,go-on,done}` and
//! `PUT /api/terms/restart/auto` are `gate`: the FIRST statement of each handler.
//! No CLI verb, no way in from the reader or the guest Host. A GET starts nothing.
//!
//! The two reads carry text of a conversation: the operator's last message, the
//! last answer, an open question, a command's name. After a restart no binding can
//! be verified, so the session is the one kb saw in that terminal before the stop
//! (`bound` in the note), never one a client names; nothing later than the stop is
//! read; every text went through the secrets scrub; it is kept in memory only, and
//! no log line has it.
//!
//! The list has one line per row. What costs more, git and the files of the
//! helpers, is asked for one terminal when he opens its row: a machine that has
//! just come up has enough to do.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use kb_core::session_scrub::{scrub_transcript, ScrubOptions};
use kb_core::terminal_pause::ledger::{Folded, TermRecord};
use kb_core::terminal_pause::restart::{
    Item, TermRestartHold, TermRestartStep, TermRestartTold, TermRestartWas, TermRestartWhy,
};
use kb_core::terminal_pause::restart_words::Words;
use serde::{Deserialize, Serialize};

use super::agents::TermAgentState;
use super::agents_read::{agents_in, Bound};
use super::binding::is_valid_term_id;
use super::gate::{gate, gate_read};
use super::look::for_launch;
use super::wire::{Harness, Look, RunnerRequest, TermPlace};
use super::{pause, prompts, restart};
use crate::middleware::Identity;
use crate::routes::terms::{bad_request, no_store, not_found};
use crate::state::KbHandles;

/// Most terminals one press names.
const MAX_IDS: usize = 512;
const MAX_BODY_BYTES: usize = 32 * 1024;
/// Most helpers one row names.
const MAX_HELPERS: usize = 12;

// (Plain comments, not doc comments: ts-rs would copy a doc comment into the
// generated TS files.)

// What the last restart of the machine closed. `auto`: the operator's switch.
// `alone`: a page he looks at may ask for the round now, because the switch is on
// and it has not begun by itself yet. `round` is absent when there is none, and
// when he has put it away.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TermRestart {
    pub rev: u64,
    pub auto: bool,
    pub alone: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub round: Option<TermRestartRound>,
}

// `logout`: the login ended and the machine ran on; the times are then of the login.
// `stopped_unix`: the machine stopped in order then; without it it stopped without
// a warning, shortly after `seen_unix`. `started_unix`: when it was on again.
// `mem_bytes`: what they used together, absent when one is not known. `low`: it
// stopped because memory is short. `run`: how far the one that is under way is.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TermRestartRound {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub started_unix: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub stopped_unix: Option<i64>,
    pub logout: bool,
    pub seen_unix: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub mem_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub hold: Option<TermRestartHold>,
    pub low: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub run: Option<TermRestartRun>,
    pub rows: Vec<TermRestartRow>,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct TermRestartRun {
    pub n: u32,
    pub of: u32,
}

// One terminal. Its name, tool, project and place are on its row of the terminals
// list. `was`: absent when nobody can say. `go_on`: it can be told to. `went_on`:
// its conversation went on without that. `line`: the one thing its row says.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TermRestartRow {
    pub id: String,
    pub step: TermRestartStep,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub why: Option<TermRestartWhy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub was: Option<TermRestartWas>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub since_unix: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub told: Option<TermRestartTold>,
    pub went_on: bool,
    pub go_on: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub line: Option<TermRestartLine>,
}

// `asks`: its question. `tool`: the tool it worked with, or wanted to use, and on
// what. `command`: what ran beside it. `said`: its last answer.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TermRestartLine {
    Asks { text: String },
    Tool { tool: String, text: String },
    Command { text: String },
    Said { text: String },
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TermRestartQuestion {
    pub text: String,
    pub choices: Vec<String>,
}

// The opened row. What is not known is absent. `tool`: as in the line of the row.
// `helpers`: those whose end nobody recorded. `files`: how many files he had sent.
// `changed`: files that no commit has. `saved_unix`: the last record of the
// conversation.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TermRestartDetails {
    pub id: String,
    pub questions: Vec<TermRestartQuestion>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub prompt_unix: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub answer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub tool: Option<TermRestartTool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub command: Option<String>,
    pub helpers: Vec<String>,
    pub files: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub changed: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub saved_unix: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub started_unix: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub session_id: Option<String>,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TermRestartTool {
    pub tool: String,
    pub text: String,
}

// A press. `ids`: these, in this order; absent: all that are left. `look` and
// `own_theme` as at a launch. `auto`: the page asks by itself, because the switch
// is on; it does nothing when the round has begun so once.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermRestartPress {
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub ids: Option<Vec<String>>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "\"light\" | \"dark\""))]
    pub look: Option<Look>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub own_theme: Option<bool>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub auto: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SwitchBody {
    on: bool,
}

/// The one thing the row of `item` says.
fn line(item: &Item, said: &Words) -> Option<TermRestartLine> {
    let tool = || {
        said.tool.clone().map(|(tool, text)| {
            let text = first_line(&text);
            TermRestartLine::Tool { tool, text }
        })
    };
    let answer = || {
        said.answer.as_deref().map(|t| TermRestartLine::Said {
            text: first_sentence(t),
        })
    };
    match item.was? {
        TermRestartWas::Asked => {
            let asks = said.questions.first().map(|q| TermRestartLine::Asks {
                text: first_line(&q.text),
            });
            asks.or_else(tool).or_else(answer)
        }
        TermRestartWas::Working => tool().or_else(answer),
        TermRestartWas::Command => {
            let text = said.command.clone();
            let command = text.map(|text| TermRestartLine::Command { text });
            command.or_else(answer)
        }
        TermRestartWas::Finished => answer(),
    }
}

/// The longest text of a closed row: it is cut on the page anyway.
const LINE_CHARS: usize = 240;

fn first_line(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty());
    line.unwrap_or_default().chars().take(LINE_CHARS).collect()
}

fn first_sentence(text: &str) -> String {
    let line = first_line(text);
    let end = line
        .match_indices(['.', '!', '?'])
        .map(|(at, mark)| at + mark.len())
        .find(|end| line[*end..].starts_with(' '));
    line[..end.unwrap_or(line.len())].to_string()
}

/// The answer of every route here but the details.
async fn answer(state: &Arc<KbHandles>) -> TermRestart {
    let book = &state.terminals.restart;
    let doc = book.doc();
    let fold = pause::opened_view(state).await;
    let round = doc.open_round().map(|round| {
        let row = |item: &Item| {
            let said = book.words(&item.id).unwrap_or_default();
            // A wait of its own, for the end of a limit, goes on by itself.
            let held = state.terminals.go_on.waits_for(&item.id);
            TermRestartRow {
                id: item.id.clone(),
                step: item.step,
                why: item.why,
                was: item.was,
                since_unix: item.since,
                told: item.told,
                went_on: item.went_on,
                go_on: item.can_go_on() && !held,
                line: line(item, &said),
            }
        };
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        TermRestartRound {
            started_unix: round.started_unix,
            stopped_unix: round.stopped_unix,
            logout: round.logout,
            seen_unix: round.seen_unix,
            mem_bytes: round.mem(),
            hold: round.hold,
            low: book.is_low(),
            run: book.run().map(|(n, of)| TermRestartRun {
                n: count(n),
                of: count(of),
            }),
            rows: round
                .items
                .iter()
                .filter(|i| fold.removed_at(&i.id).is_none() || i.step == TermRestartStep::Open)
                .map(row)
                .collect(),
        }
    });
    TermRestart {
        rev: doc.rev,
        auto: doc.auto,
        alone: doc.may_begin_alone(),
        round,
    }
}

async fn answered(state: &Arc<KbHandles>) -> Response<Body> {
    no_store(axum::Json(answer(state).await).into_response())
}

fn parse(body: &Bytes) -> Result<TermRestartPress, &'static str> {
    if body.len() > MAX_BODY_BYTES {
        return Err("request body too large");
    }
    if body.is_empty() {
        return Ok(TermRestartPress::default());
    }
    let press: TermRestartPress =
        serde_json::from_slice(body).map_err(|_| "malformed request body")?;
    let ids = press.ids.as_deref().unwrap_or_default();
    if ids.len() > MAX_IDS || !ids.iter().all(|id| is_valid_term_id(id)) {
        return Err("invalid terminal ids");
    }
    Ok(press)
}

/// `GET /api/terms/restart`.
pub async fn get(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    answered(&state).await
}

/// `POST /api/terms/restart/reopen`.
pub async fn reopen(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let press = match parse(&body) {
        Ok(press) => press,
        Err(why) => return bad_request(why),
    };
    let look = match press.look {
        Some(_) => for_launch(&state, press.look, press.own_theme).await,
        None => None,
    };
    let alone = press.auto == Some(true);
    // Whole, also when the page goes away in the middle.
    let owner = Arc::clone(&state);
    let act = async move { restart::reopen(&owner, press.ids.as_deref(), look, alone).await };
    let _ = tokio::spawn(act).await;
    answered(&state).await
}

/// `POST /api/terms/restart/go-on`.
pub async fn go_on(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let press = match parse(&body) {
        Ok(press) => press,
        Err(why) => return bad_request(why),
    };
    let owner = Arc::clone(&state);
    let act = async move { restart::go_on(&owner, press.ids.as_deref()).await };
    let _ = tokio::spawn(act).await;
    answered(&state).await
}

/// `POST /api/terms/restart/done`: he is done with the round, or does not want it
/// now. It opens and closes nothing.
pub async fn done(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let owner = Arc::clone(&state);
    let _ = tokio::spawn(async move { restart::put_away(&owner).await }).await;
    answered(&state).await
}

/// `PUT /api/terms/restart/auto`: next time, a page he looks at asks by itself.
pub async fn auto(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let Ok(SwitchBody { on }) = serde_json::from_slice(&body) else {
        return bad_request("malformed request body");
    };
    if !restart::set_auto(&state, on).await {
        return prompts::problem(
            "urn:kb:errors:term-restart-io",
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal Server Error",
            "This could not be saved: after a restart of kb it is as before.",
        );
    }
    answered(&state).await
}

/// `GET /api/terms/restart/{id}`: the opened row.
pub async fn details(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    if !is_valid_term_id(&id) {
        return bad_request("invalid terminal id");
    }
    let doc = state.terminals.restart.doc();
    let Some(item) = doc.open_round().and_then(|r| r.item(&id)) else {
        return not_found("no such terminal in the last restart");
    };
    let fold = pause::opened_view(&state).await;
    let details = details_of(&state, item, &fold).await;
    // The audit line: an id, never a word.
    tracing::debug!(term = %id, "how a terminal stood was read");
    no_store(axum::Json(details).into_response())
}

async fn details_of(state: &Arc<KbHandles>, item: &Item, fold: &Folded) -> TermRestartDetails {
    let said = state.terminals.restart.words(&item.id).unwrap_or_default();
    let record = fold.get(&item.id);
    let cwd = record.and_then(|r| r.cwd.clone());
    let git = async {
        match cwd.clone() {
            Some(cwd) => tokio::join!(branch(state, cwd.clone()), changed(state, cwd)),
            None => (None, None),
        }
    };
    let (helpers, (branch, changed)) = tokio::join!(helpers(state, item, record), git);
    let questions = said.questions.iter().map(|q| TermRestartQuestion {
        text: q.text.clone(),
        choices: q.choices.clone(),
    });
    let busy = matches!(
        item.was,
        Some(TermRestartWas::Working | TermRestartWas::Asked)
    );
    let tool = said.tool.clone().filter(|_| busy);
    TermRestartDetails {
        id: item.id.clone(),
        questions: questions.collect(),
        prompt: said.prompt.as_ref().map(|(text, _)| text.clone()),
        prompt_unix: said.prompt.as_ref().and_then(|(_, at)| *at),
        answer: said.answer.clone(),
        tool: tool.map(|(tool, text)| TermRestartTool { tool, text }),
        command: said
            .command
            .clone()
            .filter(|_| item.beside || item.was == Some(TermRestartWas::Command)),
        helpers,
        files: said.files,
        branch,
        changed,
        saved_unix: said.last_unix,
        started_unix: record.and_then(|r| r.started_unix),
        session_id: record.and_then(|r| r.session_id.clone()),
    }
}

/// The branch the folder is on now.
async fn branch(state: &Arc<KbHandles>, cwd: String) -> Option<String> {
    let said = pause::run(state, &RunnerRequest::Place { cwd })
        .await
        .ok()?;
    serde_json::from_value::<TermPlace>(said).ok()?.branch
}

/// How many files there have what no commit has. An older runner does not say.
async fn changed(state: &Arc<KbHandles>, cwd: String) -> Option<u32> {
    #[derive(Deserialize)]
    struct Said {
        files: Option<u32>,
    }
    let said = pause::run(state, &RunnerRequest::Changed { cwd })
        .await
        .ok()?;
    serde_json::from_value::<Said>(said).ok()?.files
}

/// The helpers that nobody saw end. Only while the agent itself has not gone on:
/// then they are the live ones, and its own page shows them.
async fn helpers(state: &Arc<KbHandles>, item: &Item, record: Option<&TermRecord>) -> Vec<String> {
    let busy = matches!(
        item.was,
        Some(TermRestartWas::Working | TermRestartWas::Command | TermRestartWas::Asked)
    );
    let session = record.and_then(|r| {
        Some(Bound {
            harness: match r.harness.as_deref()? {
                "claude" => Harness::Claude,
                "omp" => Harness::Omp,
                _ => return None,
            },
            sid: r.session_id.clone()?,
            cwd: r.cwd.clone().unwrap_or_default(),
        })
    });
    let same = |s: &Bound| item.bound && item.session.as_ref() == Some(&s.sid);
    let session = session.filter(|s| busy && same(s) && !item.went_on && item.told.is_none());
    let Some(session) = session else {
        return Vec::new();
    };
    let agents = agents_in(state, &item.id, session, None).await;
    let runs = agents.runs.into_iter().flat_map(|r| r.agents);
    let all = agents.direct.into_iter().chain(runs);
    let open = all.filter(|a| a.state == TermAgentState::Open);
    let named = open.take(MAX_HELPERS).map(|a| {
        let (clean, _) = scrub_transcript(&a.label, &ScrubOptions::secrets_only());
        first_line(&clean)
    });
    named.filter(|n| !n.is_empty()).collect()
}

#[cfg(test)]
#[path = "restart_tests.rs"]
mod tests;
