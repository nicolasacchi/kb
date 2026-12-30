//! `POST /api/terms/search/past` (SEARCH): one text, looked for in the captured
//! conversations, so that it is also found when its terminal is long gone.
//!
//! The sibling of [`super::search`], with the same body, the same gate as its
//! FIRST statement and the same rule for the text: it is content, so it travels
//! in the body, and neither it nor a line found is logged, put on an event or
//! kept. The routes that search documents and sessions note what was asked;
//! this one calls the storage below them, which notes nothing, and an error of
//! the index is logged without its words. It needs no runner.
//!
//! Two steps. The keyword lane over the captures names the conversations that
//! may hold the text, each once: by its newest capture, a chain of parts as one
//! (invariant #11). It holds only a part of a long transcript and compares
//! words, so the captures themselves are then read for the text as it was
//! typed, upper and lower case alike. They are read best match first until
//! [`READ_TIME`] is over.
//!
//! What is searched is what was said, what the tools were told and what they
//! answered, read through the one interpreter (`kb_core::sessions::view`) after
//! the secrets scrub. Text that only kb or the program put into a prompt is not.
//!
//! What was left behind when a conversation went back is found too, and says so
//! on its line. No lane of the index holds that text, so the captures that have
//! some are looked at after the ones the words named.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, Response};
use axum::response::IntoResponse;
use axum::Extension;
use kb_core::invisible::is_format_char;
use kb_core::session_scrub::{scrub_transcript, ScrubOptions};
use kb_core::sessions::live::scrub_line_opt;
use kb_core::sessions::view::{
    rewound_turn_ids, view_append, view_finish, Item, Role, Turn, ViewCarry, ViewEvent,
};
use kb_core::sessions::{ProjectRule, LEFT_INDEX_WORD, MEMORY_SESSION_CATEGORY};
use kb_core::storage::lance::RowFilter;
use kb_core::storage::sqlite::SessionRow;
use regex::{Regex, RegexBuilder};
use serde::Serialize;
use serde_json::Value;

use crate::middleware::{error_to_problem_json, Identity};
use crate::routes::context::within_deadline;
use crate::routes::sessions::{display_name_of, project_rule};
use crate::routes::sessions_chain_view::{place, read_joined};
use crate::routes::terms::{bad_request, no_store};
use crate::routes::{buffered_join, CorpusFut};
use crate::state::{KbContext, KbHandles};
use crate::terminal::gate::gate;
use crate::terminal::open_terms::term_of_session;
use crate::terminal::search::text_of;

/// The answer's schema.
const SCHEMA: &str = "kb-term-search-past/1";

/// The most conversations one answer has.
const MAX_SESSIONS: usize = 12;
/// How many are looked at. The keyword lane compares single words, so some of
/// the best matches do not hold the text; the next ones take their places.
const LOOKED_AT: usize = 24;
/// How many conversations that went back are looked at besides, newest first.
const LEFT_LOOKED_AT: usize = 24;
/// How many captures the keyword lane names per corpus. One conversation can
/// have many.
const CAPTURES_PER_CORPUS: u32 = 120;
/// The most lines per conversation, and the longest line in characters.
const MAX_LINES: usize = 3;
const MAX_LINE_CHARS: usize = 240;
const MAX_TITLE_CHARS: usize = 160;

/// How long the keyword lane may take. A corpus that is slower is left out.
const INDEX_TIME: Duration = Duration::from_secs(5);
/// How long the captures of one request are read, all together.
const READ_TIME: Duration = Duration::from_secs(2);

// The wire types. No `Debug` where there is text: it must not be formatted into
// a log line or a panic message by accident. (Plain comments: ts-rs would copy
// doc comments into the generated TS files.)

// `more`: other conversations may hold the text too. `partial`: something could
// not be searched, or not in time.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize)]
pub struct TermSearchPastReply {
    pub schema: String,
    pub sessions: Vec<TermSearchPastSession>,
    pub more: bool,
    pub partial: bool,
}

// One conversation. `open_term`: the terminal it runs in now. No `lines`: it may
// hold the text, but was not read in time.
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
    pub lines: Vec<TermSearchPastLine>,
}

// One line that holds the text, cut around it. `turn`: the turn it stands in, as
// the session page names it. `left_behind`: the conversation went back and left it.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize)]
pub struct TermSearchPastLine {
    pub turn: Option<String>,
    pub role: TermSearchPastRole,
    pub text: String,
    pub left_behind: bool,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TermSearchPastRole {
    User,
    Assistant,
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
    let Some(needle) = Needle::new(&text) else {
        return bad_request("this text cannot be searched");
    };
    let Some(found) = candidates(&state, &text).await else {
        return failed();
    };
    let (list, more, partial) = (found.list, found.more, found.partial);
    let end = Instant::now() + READ_TIME;
    let read = tokio::task::spawn_blocking(move || {
        read_captures(list, &needle, &|| Instant::now() >= end)
    });
    let Ok(mut reply) = read.await else {
        return failed();
    };
    reply.more |= more;
    reply.partial |= partial;
    no_store(axum::Json(reply).into_response())
}

fn failed() -> Response<Body> {
    no_store(error_to_problem_json(&kb_core::Error::Internal(
        anyhow::anyhow!("the past conversations could not be searched"),
    )))
}

/// A conversation that may hold the text, and the files it is in, in order.
struct Candidate {
    paths: Vec<PathBuf>,
    /// See [`Hit::guess`].
    guess: bool,
    session: TermSearchPastSession,
}

#[derive(Default)]
struct Found {
    /// Best match first.
    list: Vec<Candidate>,
    /// There were others.
    more: bool,
    /// A corpus gave no answer.
    partial: bool,
}

/// What the keyword lane found in one corpus.
struct Hit {
    rank: usize,
    /// The words are not in the index of it. It went back once, so the text may
    /// be in what it left behind.
    guess: bool,
    /// The conversation: the id of a chain's first part, else its own.
    key: String,
    /// The session the best capture is of: one part of a chain.
    member: String,
    row: SessionRow,
}

/// The conversations the keyword lane names for `text`. `None`: no corpus with
/// conversations answered.
async fn candidates(state: &Arc<KbHandles>, text: &str) -> Option<Found> {
    // The index has words only: there is nothing to ask it for.
    if !text.chars().any(char::is_alphanumeric) {
        return Some(Found::default());
    }
    let deadline = Some(Instant::now() + INDEX_TIME);
    let corpora = state
        .corpora_holding(state.kbs.iter().collect(), RowFilter::Transcripts, deadline)
        .await;
    let mut futs: Vec<CorpusFut<'_, Option<Vec<Hit>>>> = Vec::new();
    for &(kb, ctx, rows) in &corpora {
        futs.push(Box::pin(async move {
            let hits = within_deadline(deadline, corpus_hits(ctx, text, rows))
                .await
                .ok()
                .flatten();
            if hits.is_none() {
                tracing::warn!(kb = %kb, "past conversations: the keyword lane did not answer");
            }
            hits
        }));
    }
    let answers = buffered_join(futs, state.fanout_cap).await;
    let silent = answers.iter().filter(|a| a.is_none()).count();
    if silent > 0 && silent == answers.len() {
        return None;
    }
    let mut hits = best_first(answers.into_iter().flatten().flatten());
    let mut guesses = hits.split_off(hits.partition_point(|h| !h.guess));
    let more = hits.len() > LOOKED_AT || guesses.len() > LEFT_LOOKED_AT;
    hits.truncate(LOOKED_AT);
    guesses.truncate(LEFT_LOOKED_AT);
    hits.append(&mut guesses);

    let now = chrono::Utc::now().timestamp();
    let rule = project_rule(state).await;
    let mut futs: Vec<CorpusFut<'_, Option<Candidate>>> = Vec::new();
    for hit in hits {
        futs.push(Box::pin(candidate(state, hit, &rule, now)));
    }
    let list = buffered_join(futs, state.fanout_cap).await;
    Some(Found {
        list: list.into_iter().flatten().collect(),
        more,
        partial: silent > 0,
    })
}

/// The captures of one corpus that match `text`, as conversations. `None` when
/// it could not be asked.
async fn corpus_hits(ctx: &KbContext, text: &str, rows: RowFilter) -> Option<Vec<Hit>> {
    ctx.storage.ensure_fts_index().await.ok()?;
    let mut captures = captures_with(ctx, text, rows).await?;
    let named: HashSet<String> = captures.iter().cloned().collect();
    let left = captures_with(ctx, LEFT_INDEX_WORD, rows).await?;
    captures.extend(left.into_iter().filter(|id| !named.contains(id)));
    if captures.is_empty() {
        return Some(Vec::new());
    }
    let rows = ctx
        .storage
        .sessions_get_by_artifact_ids(captures.clone())
        .await
        .ok()?;
    let found = conversations(&captures, rows);
    // An older capture can be the one that matched: the newest one of the first
    // part is what names the conversation.
    let keys = found.iter().map(|(key, _)| key.clone()).collect();
    let mut newest: HashMap<String, SessionRow> = ctx
        .storage
        .sessions_get_many(keys)
        .await
        .ok()?
        .into_iter()
        .map(|r| (r.session_id.clone(), r))
        .collect();
    let hits = found.into_iter().enumerate().map(|(rank, (key, row))| {
        let guess = !named.contains(&row.artifact_id);
        Hit {
            // One guess is as good as another.
            rank: if guess { usize::MAX } else { rank },
            guess,
            member: row.session_id.clone(),
            row: newest.remove(&key).unwrap_or(row),
            key,
        }
    });
    Some(hits.collect())
}

/// The captures of one corpus that the keyword lane names for `words`, best
/// match first.
async fn captures_with(ctx: &KbContext, words: &str, rows: RowFilter) -> Option<Vec<String>> {
    let found = ctx
        .storage
        .bm25_query_in(words.to_string(), CAPTURES_PER_CORPUS, false, rows)
        .await
        .ok()?;
    let captures = found
        .into_iter()
        .filter(|d| d.kb_category.as_deref() == Some(MEMORY_SESSION_CATEGORY));
    Some(captures.map(|d| d.id).collect())
}

/// The conversation of each of `captures`, in their order, each once.
fn conversations(captures: &[String], rows: Vec<SessionRow>) -> Vec<(String, SessionRow)> {
    let mut rows: HashMap<String, SessionRow> = rows
        .into_iter()
        .map(|r| (r.artifact_id.clone(), r))
        .collect();
    let mut seen = HashSet::new();
    captures
        .iter()
        .filter_map(|id| rows.remove(id))
        .map(|r| {
            let key = r.segment_of.clone();
            (key.unwrap_or_else(|| r.session_id.clone()), r)
        })
        .filter(|(key, _)| seen.insert(key.clone()))
        .collect()
}

/// The hits of all corpora, best match first and newest first among equals; the
/// guesses are last. A conversation captured in two corpora is one.
fn best_first(hits: impl Iterator<Item = Hit>) -> Vec<Hit> {
    let mut hits: Vec<Hit> = hits.collect();
    hits.sort_by_key(|h| (h.rank, Reverse(h.row.ended_at), h.key.clone()));
    let mut seen = HashSet::new();
    hits.retain(|h| seen.insert(h.key.clone()));
    hits
}

/// Where the conversation of `hit` is, and what its row says. `None` when it
/// went away meanwhile.
async fn candidate(
    state: &Arc<KbHandles>,
    hit: Hit,
    rule: &ProjectRule,
    now: i64,
) -> Option<Candidate> {
    let Hit {
        key,
        member,
        row,
        guess,
        ..
    } = hit;
    let (session_id, at) = match place(state, &key).await {
        Some(at) => (key, at),
        // The first part of the chain was never captured.
        None => {
            let at = place(state, &member).await?;
            (member, at)
        }
    };
    let (kb, _, path, captured) = at.capture.clone();
    let (paths, ended_unix) = match &at.chain {
        Some(chain) => (chain.paths.clone(), chain.mtime_unix),
        None => (vec![path], captured),
    };
    let named = display_name_of(
        row.title.as_deref(),
        row.first_user_prompt.as_deref(),
        &session_id,
    );
    let title = scrub_line_opt(&named, MAX_TITLE_CHARS)
        .unwrap_or_else(|| display_name_of(None, None, &session_id));
    let project = rule.project_of(row.project_facts());
    let project = project.map(|p| p.label).filter(|p| !p.is_empty());
    // A subagent has no terminal of its own; it runs where its root does.
    let open_term = runs_in(state, &session_id, now)
        .or_else(|| runs_in(state, row.root_session_id.as_deref()?, now));
    Some(Candidate {
        paths,
        guess,
        session: TermSearchPastSession {
            session_id,
            kb,
            title,
            project,
            harness: row.harness,
            ended_unix,
            open_term,
            lines: Vec::new(),
        },
    })
}

/// The terminal `session` runs in. One that was quiet for long still does: a
/// second program on its transcript would write over the first.
fn runs_in(state: &KbHandles, session: &str, now: i64) -> Option<String> {
    let live = &state.live_registry;
    live.term_for_session(session, now)
        .or_else(|| live.bound_term_ignoring_silence(session))
        .or_else(|| term_of_session(state, session))
}

/// Blocking: look for the text in the captures of `list`, until `late` says that
/// the time is up. One that was read and does not hold it is left out.
fn read_captures(
    list: Vec<Candidate>,
    needle: &Needle,
    late: &dyn Fn() -> bool,
) -> TermSearchPastReply {
    let mut sessions: Vec<TermSearchPastSession> = Vec::new();
    let mut more = false;
    let mut partial = false;
    for (i, candidate) in list.into_iter().enumerate() {
        let Candidate {
            paths,
            guess,
            mut session,
        } = candidate;
        if sessions.len() == MAX_SESSIONS {
            more = true;
            break;
        }
        match lines_in(&paths, needle, late) {
            Some(lines) if lines.is_empty() => {}
            Some(lines) => {
                session.lines = lines;
                sessions.push(session);
            }
            // One of the best matches is named although it was not read.
            None if i < MAX_SESSIONS && !guess => {
                partial = true;
                sessions.push(session);
            }
            None => more = true,
        }
    }
    // All of them hold the text: the newest is the likeliest to be meant.
    sessions.sort_by(|a, b| {
        a.lines
            .is_empty()
            .cmp(&b.lines.is_empty())
            .then_with(|| b.ended_unix.cmp(&a.ended_unix))
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    TermSearchPastReply {
        schema: SCHEMA.to_string(),
        sessions,
        more,
        partial,
    }
}

/// The lines of one conversation that hold the text. `None` when it was not
/// read to its end: the time was up, or a file could not be read.
fn lines_in(
    paths: &[PathBuf],
    needle: &Needle,
    late: &dyn Fn() -> bool,
) -> Option<Vec<TermSearchPastLine>> {
    if late() {
        return None;
    }
    let (jsonl, _) = read_joined(paths).ok()?;
    if !needle.may_be_in(&jsonl) {
        return Some(Vec::new());
    }
    if late() {
        return None;
    }
    // Scrubbed first and then interpreted (invariant #4): a line is cut out of
    // text that has no secret left, so no cut can leave half of one.
    let (jsonl, _) = scrub_transcript(&jsonl, &ScrubOptions::secrets_only());
    if late() {
        return None;
    }
    let (mut events, mut carry) = view_append(ViewCarry::default(), &jsonl);
    events.extend(view_finish(&mut carry));
    let mut turns: Vec<Turn> = events
        .into_iter()
        .filter_map(|e| match e {
            ViewEvent::TurnClosed(turn) => Some(turn),
            ViewEvent::TaskUpdated(_) => None,
        })
        .collect();
    turns.sort_by_key(|t| t.ordinal);
    let mut lines = lines_of(&turns, &jsonl, needle);
    if !lines.is_empty() {
        let left: HashSet<String> = rewound_turn_ids(&jsonl, &turns).into_iter().collect();
        for line in &mut lines {
            line.left_behind = line.turn.as_ref().is_some_and(|id| left.contains(id));
        }
    }
    Some(lines)
}

/// The first lines of the conversation that hold the text: what was said comes
/// before what tools were told and answered.
fn lines_of(turns: &[Turn], jsonl: &str, needle: &Needle) -> Vec<TermSearchPastLine> {
    let records: Vec<&str> = jsonl.lines().collect();
    let mut said = Vec::new();
    let mut tools = Vec::new();
    for turn in turns {
        for (role, text) in texts_of(turn) {
            let lines = match role {
                TermSearchPastRole::Tool => &mut tools,
                _ => &mut said,
            };
            keep(lines, turn, role, text, needle);
        }
        if said.len() == MAX_LINES {
            return said;
        }
        if tools.len() == MAX_LINES {
            continue;
        }
        // The view shortens what a tool was told and writes its answer as JSON;
        // the turn's own records have both as they were.
        for n in &turn.raw_lines {
            let Some(record) = records.get(*n as usize).filter(|r| needle.may_be_in(r)) else {
                continue;
            };
            let Ok(record) = serde_json::from_str::<Value>(record) else {
                continue;
            };
            for text in tool_texts(&record) {
                keep(&mut tools, turn, TermSearchPastRole::Tool, text, needle);
            }
        }
    }
    // A question is both: the agent asked it, and it is what a tool was told.
    tools.retain(|t: &TermSearchPastLine| said.iter().all(|s| s.text != t.text));
    said.append(&mut tools);
    said.truncate(MAX_LINES);
    said
}

/// The searchable texts of a turn, but for those of its tools.
fn texts_of(turn: &Turn) -> Vec<(TermSearchPastRole, &str)> {
    use TermSearchPastRole::{Assistant, Tool, User};
    let said = match turn.role {
        // A subagent works for the conversation, it is not a side of it.
        _ if turn.sidechain => Tool,
        Role::Human => User,
        Role::Assistant => Assistant,
    };
    let mut texts: Vec<(TermSearchPastRole, &str)> = Vec::new();
    for item in &turn.items {
        match item {
            Item::Prose { text } => texts.push((said, text.as_str())),
            Item::Thinking {
                text: Some(text), ..
            } => texts.push((said, text.as_str())),
            Item::Command { args, stdout, .. } => {
                texts.extend(args.as_deref().map(|t| (said, t)));
                texts.extend(stdout.as_deref().map(|t| (Tool, t)));
            }
            Item::Decision { prompt, answer } => {
                texts.push((Assistant, prompt.as_str()));
                texts.extend(answer.as_deref().map(|t| (User, t)));
            }
            _ => {}
        }
    }
    texts
}

/// What the tools of one record were told and what they answered.
fn tool_texts(record: &Value) -> Vec<&str> {
    let mut texts = Vec::new();
    let blocks = record["message"]["content"].as_array();
    for block in blocks.into_iter().flatten() {
        if block["type"] == "tool_use" {
            strings_in(&block["input"], &mut texts);
        } else if block["type"] == "tool_result" {
            texts.extend(block["content"].as_str());
            let parts = block["content"].as_array().into_iter().flatten();
            texts.extend(parts.filter_map(|p| p["text"].as_str()));
        }
    }
    texts
}

fn strings_in<'v>(value: &'v Value, texts: &mut Vec<&'v str>) {
    match value {
        Value::String(text) => texts.push(text),
        Value::Array(items) => items.iter().for_each(|v| strings_in(v, texts)),
        Value::Object(fields) => fields.values().for_each(|v| strings_in(v, texts)),
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

/// Keep the first line of `text` that holds the needle, unless there are enough
/// or it is there already.
fn keep(
    lines: &mut Vec<TermSearchPastLine>,
    turn: &Turn,
    role: TermSearchPastRole,
    text: &str,
    needle: &Needle,
) {
    if lines.len() == MAX_LINES {
        return;
    }
    let Some(at) = needle.text.find(text) else {
        return;
    };
    let text = cut_around(text, at.range());
    if lines.iter().all(|l| l.text != text) {
        lines.push(TermSearchPastLine {
            turn: Some(turn.id.clone()),
            role,
            text,
            // `lines_in` knows.
            left_behind: false,
        });
    }
}

/// The line of `text` that `at` is on, at most [`MAX_LINE_CHARS`] characters of
/// it around `at`. Control and invisible characters are left out, a tab is one
/// blank, as in a line of a terminal.
fn cut_around(text: &str, at: Range<usize>) -> String {
    let start = text[..at.start].rfind('\n').map_or(0, |i| i + 1);
    let end = text[at.end..].find('\n').map_or(text.len(), |i| at.end + i);
    let shown = |s: &str| -> Vec<char> {
        s.chars()
            .map(|c| if c == '\t' { ' ' } else { c })
            .filter(|c| !c.is_control() && !is_format_char(*c))
            .collect()
    };
    let chars = shown(&text[start..end]);
    if chars.len() <= MAX_LINE_CHARS {
        return chars.into_iter().collect();
    }
    let before = shown(&text[start..at.start]).len();
    let lead = MAX_LINE_CHARS.saturating_sub(shown(&text[at]).len()) / 2;
    let from = before
        .saturating_sub(lead)
        .min(chars.len() - MAX_LINE_CHARS);
    let mut cut = chars[from..from + MAX_LINE_CHARS].to_vec();
    if from > 0 {
        cut[0] = '…';
    }
    if from + MAX_LINE_CHARS < chars.len() {
        cut[MAX_LINE_CHARS - 1] = '…';
    }
    cut.into_iter().collect()
}

/// The text to look for, whatever its case. No `Debug`: it is content.
struct Needle {
    text: Regex,
    /// The part of it that stands in a transcript file as it is typed.
    plain: Option<Regex>,
}

impl Needle {
    fn new(text: &str) -> Option<Self> {
        let any_case = |text: &str| {
            RegexBuilder::new(&regex::escape(text))
                .case_insensitive(true)
                .build()
                .ok()
        };
        let plain = match plain_part(text) {
            Some(part) => Some(any_case(part)?),
            None => None,
        };
        Some(Self {
            text: any_case(text)?,
            plain,
        })
    }

    /// Whether a transcript as it is in its file can hold the text. It spares
    /// most conversations that do not the scrub and the interpreter.
    fn may_be_in(&self, jsonl: &str) -> bool {
        self.plain.as_ref().is_none_or(|p| p.is_match(jsonl))
    }
}

/// The longest part of `text` that JSON writes as it is, whoever wrote it.
fn plain_part(text: &str) -> Option<&str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.')))
        .map(str::trim)
        .max_by_key(|part| part.len())
        .filter(|part| !part.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::iter::repeat_n;
    use std::path::Path;

    const KEY: &str = concat!("AKIA", "ABCDEFGHIJKLMNOP");

    fn uuid(n: u32) -> String {
        format!("{n:08x}-0000-4000-8000-000000000000")
    }

    fn turn_id(n: u32) -> String {
        kb_core::sessions::view::turn_id_from_uuid(&uuid(n))
    }

    fn user(n: u32, text: &str) -> Value {
        serde_json::json!({
            "type": "user", "sessionId": "s1", "promptSource": "typed", "uuid": uuid(n),
            "timestamp": format!("2026-06-01T10:{:02}:00Z", n % 60),
            "message": {"role": "user", "content": text},
        })
    }

    fn assistant(n: u32, content: Value) -> Value {
        serde_json::json!({
            "type": "assistant", "sessionId": "s1", "uuid": uuid(n),
            "timestamp": format!("2026-06-01T10:{:02}:30Z", n % 60),
            "message": {"id": format!("m{n}"), "role": "assistant", "content": content},
        })
    }

    fn says(n: u32, text: &str) -> Value {
        assistant(n, serde_json::json!([{"type": "text", "text": text}]))
    }

    fn capture(dir: &Path, name: &str, records: &[Value]) -> PathBuf {
        let jsonl: String = records.iter().map(|r| format!("{r}\n")).collect();
        let jsonl = jsonl
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let path = dir.join(name);
        std::fs::write(
            &path,
            format!("<html><body><pre>{jsonl}</pre></body></html>"),
        )
        .unwrap();
        path
    }

    fn candidate_of(id: &str, ended_unix: i64, paths: Vec<PathBuf>) -> Candidate {
        Candidate {
            paths,
            guess: false,
            session: TermSearchPastSession {
                session_id: id.to_string(),
                kb: "mem".to_string(),
                title: id.to_string(),
                project: None,
                harness: "claude".to_string(),
                ended_unix,
                open_term: None,
                lines: Vec::new(),
            },
        }
    }

    fn in_time() -> bool {
        false
    }

    fn needle(text: &str) -> Needle {
        Needle::new(text).unwrap()
    }

    /// `(role, turn, text)` of every line one conversation of `records` has.
    fn lines(records: &[Value], text: &str) -> Vec<(TermSearchPastRole, String, String)> {
        let tmp = tempfile::tempdir().unwrap();
        let path = capture(tmp.path(), "s.html", records);
        lines_in(&[path], &needle(text), &in_time)
            .expect("read to its end")
            .into_iter()
            .map(|l| (l.role, l.turn.unwrap(), l.text))
            .collect()
    }

    fn ids(reply: &TermSearchPastReply) -> Vec<(&str, usize)> {
        let sessions = reply.sessions.iter();
        sessions
            .map(|s| (s.session_id.as_str(), s.lines.len()))
            .collect()
    }

    #[test]
    fn a_line_is_found_in_any_case_with_its_turn_and_what_was_said_comes_first() {
        use TermSearchPastRole::{Assistant, Tool, User};
        let filler = "x\n".repeat(3000);
        let long = format!("{filler}the Needle & <co>\n{filler}");
        let records = [
            user(1, "start"),
            assistant(
                2,
                serde_json::json!([{"type": "tool_use", "id": "t1", "name": "Write",
                    "input": {"file_path": "/w/a.txt", "content": long}}]),
            ),
            serde_json::json!({
                "type": "user", "sessionId": "s1", "uuid": uuid(3),
                "timestamp": "2026-06-01T10:03:00Z",
                "message": {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "t1", "content": [
                        {"type": "text", "text": "done\nwrote \"a NEEDLE\" & <co>\n"}]}]},
            }),
            user(4, "where is\n  the needle & <co>?\nlast line"),
            says(5, "It is here: needle & <co>."),
        ];
        let got = lines(&records, "NEEDLE & <CO>");
        assert_eq!(
            got[..2],
            [
                (User, turn_id(4), "  the needle & <co>?".to_string()),
                (
                    Assistant,
                    turn_id(5),
                    "It is here: needle & <co>.".to_string()
                ),
            ]
        );
        // What a tool was told, although the view does not hold it whole.
        let told = (Tool, turn_id(2), "the Needle & <co>".to_string());
        assert_eq!(got[2..], [told]);
        // What it answered, as it was and not as JSON.
        let answered = lines(&records, "\"a needle\" &");
        let line = "wrote \"a NEEDLE\" & <co>".to_string();
        assert_eq!(answered, [(Tool, turn_id(2), line)]);
        assert!(lines(&records, "needle & <com>").is_empty());
    }

    /// A prompt, a branch that was left, and the prompt that took its place.
    fn went_back() -> Vec<Value> {
        let after = |parent: Option<u32>, mut record: Value| {
            record["parentUuid"] = parent.map(uuid).into();
            record
        };
        vec![
            after(None, user(1, "start")),
            after(Some(1), says(2, "ready")),
            after(Some(2), user(3, "try the teal needle")),
            after(Some(3), says(4, "teal it is")),
            after(Some(2), user(5, "try the red needle")),
            after(Some(5), says(6, "red it is")),
        ]
    }

    #[test]
    fn a_line_that_was_left_behind_is_found_and_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        let path = capture(tmp.path(), "s.html", &went_back());
        let found = lines_in(&[path], &needle("needle"), &in_time).unwrap();
        let got: Vec<(&str, bool)> = found
            .iter()
            .map(|l| (l.text.as_str(), l.left_behind))
            .collect();
        assert_eq!(
            got,
            [("try the teal needle", true), ("try the red needle", false)]
        );
    }

    #[test]
    fn a_guess_that_was_not_read_is_not_named() {
        let tmp = tempfile::tempdir().unwrap();
        let path = capture(tmp.path(), "s.html", &went_back());
        let guess = || {
            let mut one = candidate_of("back", 1, vec![path.clone()]);
            one.guess = true;
            vec![one]
        };
        let read = read_captures(guess(), &needle("teal needle"), &in_time);
        assert_eq!(ids(&read), [("back", 1)]);
        let late = read_captures(guess(), &needle("teal needle"), &|| true);
        assert!(late.sessions.is_empty());
        assert!(late.more && !late.partial);
    }

    #[test]
    fn at_most_three_lines_of_a_conversation_are_kept() {
        let records: Vec<Value> = (1..=5).map(|n| user(n, &format!("needle {n}"))).collect();
        let got = lines(&records, "needle");
        let texts: Vec<&str> = got.iter().map(|(_, _, t)| t.as_str()).collect();
        assert_eq!(texts, ["needle 1", "needle 2", "needle 3"]);
    }

    #[test]
    fn a_secret_leaves_in_no_line_and_is_not_found() {
        let records = [user(1, &format!("use {KEY} for the bucket"))];
        let got = lines(&records, "for the bucket");
        assert_eq!(got.len(), 1);
        assert!(!got[0].2.contains(KEY), "{}", got[0].2);
        assert!(got[0].2.starts_with("use ") && got[0].2.ends_with("for the bucket"));
        assert!(lines(&records, KEY).is_empty());
        assert!(lines(&records, &KEY[..12]).is_empty());
    }

    #[test]
    fn what_kb_put_into_a_prompt_is_not_the_conversation() {
        let mut reminder = user(1, "<system-reminder>\nneedle\n</system-reminder>");
        // Nobody typed it.
        reminder.as_object_mut().unwrap().remove("promptSource");
        assert!(lines(&[reminder, says(2, "done")], "needle").is_empty());
    }

    #[test]
    fn the_parts_of_a_chain_are_one_conversation() {
        let tmp = tempfile::tempdir().unwrap();
        let header = serde_json::json!({
            "sessionId": "s1-p02", "type": "adapter-meta", "harness": "claude",
            "segmentOf": "s1", "segmentIdx": 2, "rawSessionId": "s1",
        });
        let one = capture(tmp.path(), "1.html", &[user(1, "needle one")]);
        let two = capture(tmp.path(), "2.html", &[header, user(2, "needle two")]);
        let reply = read_captures(
            vec![candidate_of("s1", 1, vec![one, two])],
            &needle("needle"),
            &in_time,
        );
        assert_eq!(ids(&reply), [("s1", 2)]);
        assert_eq!(reply.sessions[0].lines[1].turn, Some(turn_id(2)));
    }

    #[test]
    fn what_is_not_read_in_time_is_named_and_the_answer_is_partial() {
        let tmp = tempfile::tempdir().unwrap();
        let one = |id: &str, ended: i64, text: &str| {
            let path = capture(tmp.path(), &format!("{id}.html"), &[user(1, text)]);
            candidate_of(id, ended, vec![path])
        };
        let list = || {
            vec![
                one("a", 1, "a needle"),
                one("b", 2, "nothing"),
                one("c", 3, "needle"),
            ]
        };
        let none = read_captures(list(), &needle("needle"), &|| true);
        assert_eq!(ids(&none), [("c", 0), ("b", 0), ("a", 0)]);
        assert!(none.partial && !none.more);

        // The time is up when the second one is to be read: the clock is asked
        // three times for the first.
        let asked = Cell::new(0);
        let first = read_captures(list(), &needle("needle"), &|| {
            asked.set(asked.get() + 1);
            asked.get() > 3
        });
        assert_eq!(ids(&first), [("a", 1), ("c", 0), ("b", 0)]);
        assert!(first.partial);

        let all = read_captures(list(), &needle("needle"), &in_time);
        assert_eq!(ids(&all), [("c", 1), ("a", 1)], "newest first");
        assert!(!all.partial && !all.more);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_taken_for_one_without_the_text() {
        let tmp = tempfile::tempdir().unwrap();
        let list = vec![candidate_of("gone", 1, vec![tmp.path().join("gone.html")])];
        let reply = read_captures(list, &needle("needle"), &in_time);
        assert_eq!(ids(&reply), [("gone", 0)]);
        assert!(reply.partial);
    }

    #[test]
    fn the_next_matches_take_the_places_of_those_without_the_text() {
        let tmp = tempfile::tempdir().unwrap();
        let yes = capture(tmp.path(), "yes.html", &[user(1, "a needle")]);
        let no = capture(tmp.path(), "no.html", &[user(1, "a pin")]);
        let list = |without: usize, with: usize| -> Vec<Candidate> {
            repeat_n(&no, without)
                .chain(repeat_n(&yes, with))
                .enumerate()
                .map(|(i, p)| candidate_of(&format!("s{i:02}"), 1, vec![p.clone()]))
                .collect()
        };
        let filled = read_captures(list(5, MAX_SESSIONS), &needle("needle"), &in_time);
        assert_eq!(filled.sessions.len(), MAX_SESSIONS);
        assert!(!filled.more && !filled.partial);

        let over = read_captures(list(0, MAX_SESSIONS + 1), &needle("needle"), &in_time);
        assert_eq!(over.sessions.len(), MAX_SESSIONS);
        assert!(over.more && !over.partial);

        // One beyond the best matches that is not reached is no named gap.
        let late = read_captures(list(0, MAX_SESSIONS + 1), &needle("needle"), &|| true);
        assert_eq!(late.sessions.len(), MAX_SESSIONS);
        let asked = Cell::new(0);
        let unread = read_captures(list(MAX_SESSIONS, 1), &needle("needle"), &|| {
            asked.set(asked.get() + 1);
            asked.get() > MAX_SESSIONS
        });
        assert!(unread.sessions.is_empty());
        assert!(unread.more && !unread.partial);
    }

    fn row(capture: &str, session: &str, segment_of: Option<&str>, ended_at: i64) -> SessionRow {
        SessionRow {
            artifact_id: capture.to_string(),
            session_id: session.to_string(),
            segment_of: segment_of.map(str::to_string),
            ended_at,
            ..Default::default()
        }
    }

    #[test]
    fn many_captures_and_many_parts_are_one_conversation_each() {
        let captures = ["c4", "c1", "c3", "c2", "unknown"].map(str::to_string);
        let rows = vec![
            row("c1", "long", None, 1),
            row("c2", "long", None, 2),
            row("c3", "chain", None, 3),
            row("c4", "chain-p02", Some("chain"), 4),
        ];
        let got = conversations(&captures, rows);
        let got: Vec<(&str, &str)> = got
            .iter()
            .map(|(key, r)| (key.as_str(), r.artifact_id.as_str()))
            .collect();
        assert_eq!(got, [("chain", "c4"), ("long", "c1")]);
    }

    #[test]
    fn the_best_match_is_first_and_the_newest_among_equals() {
        let hit = |rank: usize, key: &str, ended_at: i64| Hit {
            rank,
            guess: false,
            key: key.to_string(),
            member: key.to_string(),
            row: row(key, key, None, ended_at),
        };
        let hits = [
            hit(1, "both", 9),
            hit(0, "old", 1),
            hit(0, "both", 5),
            hit(2, "last", 99),
        ];
        let got = best_first(hits.into_iter());
        let got: Vec<&str> = got.iter().map(|h| h.key.as_str()).collect();
        assert_eq!(got, ["both", "old", "last"]);
    }

    #[test]
    fn a_long_line_is_cut_around_the_match() {
        let cut = |text: &str, find: &str| {
            let at = needle(find).text.find(text).unwrap().range();
            cut_around(text, at)
        };
        let count = |s: &str| s.chars().count();
        let line = format!(
            "before\n{}needle{}\nafter",
            "é".repeat(400),
            "é".repeat(400)
        );
        let middle = cut(&line, "NEEDLE");
        assert_eq!(count(&middle), MAX_LINE_CHARS);
        assert!(middle.starts_with("…é") && middle.ends_with("é…"));
        let at = middle.chars().position(|c| c == 'n').unwrap();
        assert_eq!(at, (MAX_LINE_CHARS - 6) / 2);
        let end = cut(&format!("{}needle", "a".repeat(400)), "needle");
        assert!(end.starts_with("…a") && end.ends_with("aneedle"));
        let longest = "b".repeat(200);
        let line = format!("{}{longest}{}", "a".repeat(300), "a".repeat(300));
        assert!(cut(&line, &longest).contains(&longest));
        assert_eq!(
            cut("one\n\ta\u{1b}[1m\u{202e} needle\r\ntwo", "needle"),
            " a[1m needle"
        );
    }

    #[test]
    fn a_text_json_may_write_differently_is_looked_for_by_its_plain_part() {
        for (text, part) in [
            ("a \"quoted name\" b", Some("quoted name")),
            ("path/to/file.rs", Some("file.rs")),
            ("città vecchia", Some("vecchia")),
            ("日本", None),
            ("=> ;", None),
        ] {
            assert_eq!(plain_part(text), part, "{text}");
        }
        assert!(needle("日本").may_be_in("anything"));
        assert_eq!(lines(&[user(1, "città vecchia")], "CITTÀ").len(), 1);
        assert_eq!(lines(&[user(1, "say \"hi\"\tnow")], "\"hi\"").len(), 1);
    }
}
