//! Ideas for a project: what an agent proposed and nobody started yet
//! (`kb-ideas/2`, `/3` while the line has hours, one daemon-owned file).
//!
//! An agent writes them (`kb idea add`), so does the page from the points of an
//! answer, and the operator starts one with a press: in a new session, or by
//! giving it to an agent that runs. The agent gets one line with the title and
//! how to read the rest (`kb idea show`), and closes it when it is done
//! (`kb idea done`).
//!
//! Reading and writing the list is for every caller the daemon lets in, as the
//! slate is. Starting one is a terminal-tier route ([`gate`]): token callers are
//! refused, so no agent starts another one here. So is putting one in line, which
//! lets kb start it by itself when its turn comes ([`super::idea_queue`]). The store follows
//! [`super::prompts`]: one daemon-wide async lock held across the
//! load-modify-write and the emit, the file IO on the blocking pool, the whole
//! mutation in one detached task. Titles and texts are never logged and never in
//! an event or a problem `detail`.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{Path as AxPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use kb_core::paths::KbPaths;
use serde::{Deserialize, Serialize};

use super::hours;
use super::launches::TermLaunch;
use super::prompts::{
    bad_request, is_minted_id, mint_id, no_store, parse_body, problem, write_private,
};
use super::rules::is_folder_name;
use super::say::{say, NotSaid};
use super::timers::first_prompt;
use super::wire::takes_model;
use crate::middleware::Identity;
use crate::routes::terms::{free_text, launch_for, name_terminal, parse_harness};
use crate::state::KbHandles;
use crate::terminal::gate::gate;

/// The on-disk schema string. An older one had no line ([`IdeaQueue`]).
pub const SCHEMA: &str = "kb-ideas/2";
const SCHEMA_V1: &str = "kb-ideas/1";
/// The schema string while the line has hours ([`IdeaHours`]). A daemon from before
/// them would start ideas at any time, so it must refuse the file.
pub const SCHEMA_V3: &str = "kb-ideas/3";
/// Longest title, in characters.
pub const MAX_TITLE_CHARS: usize = 160;
/// Longest text, in bytes.
pub const MAX_BODY_BYTES: usize = 4000;
/// Most ideas that are not done.
pub const MAX_OPEN: usize = 300;
/// The done ones that are kept, newest first.
const KEEP_DONE: usize = 40;
/// Longest label of a terminal.
const MAX_LABEL_CHARS: usize = 40;
/// Most agents the line keeps at work at the same time.
const MAX_AT_ONCE: u8 = 6;
const ID_PREFIX: &str = "i_";

/// `urn:kb:errors:bad-idea` — a field is not valid (400).
pub(crate) const ERR_BAD_IDEA: &str = "urn:kb:errors:bad-idea";
/// `urn:kb:errors:ideas-full` — `MAX_OPEN` are not done yet (409).
pub(crate) const ERR_IDEAS_FULL: &str = "urn:kb:errors:ideas-full";
/// `urn:kb:errors:idea-not-found` — no such idea (404).
pub(crate) const ERR_IDEA_NOT_FOUND: &str = "urn:kb:errors:idea-not-found";
/// `urn:kb:errors:idea-not-started` — no terminal started, or the one that was
/// named did not take it; `detail` says why (409).
pub(crate) const ERR_IDEA_NOT_STARTED: &str = "urn:kb:errors:idea-not-started";
/// `urn:kb:errors:ideas-corrupt` — the file is unreadable or has an unknown
/// schema; it is left untouched (500).
pub(crate) const ERR_IDEAS_CORRUPT: &str = "urn:kb:errors:ideas-corrupt";
/// `urn:kb:errors:ideas-io` — the file could not be read or written (500).
pub(crate) const ERR_IDEAS_IO: &str = "urn:kb:errors:ideas-io";

// ---------------------------------------------------------------------------
// Wire + stored types
// ---------------------------------------------------------------------------

// (Plain comments, not doc comments: ts-rs would copy a doc comment into the
// generated TS files.)

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IdeaState {
    Open,
    Started,
    Done,
}

// Who wrote it down.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdeaBy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub harness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub session: Option<String>,
}

// The terminal it was given to; empty while kb starts one. `unsent`: why its line
// did not go for sure. `by_line`: kb started it because its turn had come.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdeaStarted {
    pub term: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub unix: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub unsent: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<bool>", optional))]
    pub by_line: bool,
}

// `from` and `to` are minutes after midnight in steps of 15, on the clock of `zone`
// (absent: the daemon's own); `from` later than `to` goes over midnight.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdeaHours {
    pub from: u16,
    pub to: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub zone: Option<String>,
}

// The ideas that kb starts by itself, one after the other: `ids`, the next one
// first. `at_once`: how many agents it keeps at work. `hours`: only between them.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdeaQueue {
    pub on: bool,
    pub at_once: u8,
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub hours: Option<IdeaHours>,
    pub ids: Vec<String>,
}

impl Default for IdeaQueue {
    fn default() -> Self {
        Self {
            on: false,
            at_once: 1,
            harness: "claude".to_string(),
            model: None,
            hours: None,
            ids: Vec::new(),
        }
    }
}

// `project` is the name of its folder, `cwd` the folder itself.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectIdea {
    pub id: String,
    pub project: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub by: Option<IdeaBy>,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub created_unix: i64,
    pub state: IdeaState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub started: Option<IdeaStarted>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub done_unix: Option<i64>,
}

impl std::fmt::Debug for ProjectIdea {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProjectIdea")
            .field("id", &self.id)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

// In the order they were written down. `waits`: why nothing of the line starts now.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct IdeaList {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub rev: u64,
    pub ideas: Vec<ProjectIdea>,
    pub queue: IdeaQueue,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub waits: Option<String>,
}

// `POST` body.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdeaAdd {
    pub project: String,
    pub title: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub body: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub cwd: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub by: Option<IdeaBy>,
}

// `PATCH` body: "done", or "open" for one that is to be started again.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdeaPatch {
    pub state: IdeaState,
}

// `PUT /api/ideas/queue` body, all of it: how the line is worked through.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdeaQueueSet {
    pub on: bool,
    pub at_once: u8,
    pub harness: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub model: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub hours: Option<IdeaHours>,
}

// `PUT …/line` body: at the end of the line, or before all others.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdeaInLine {
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<bool>", optional))]
    pub first: bool,
}

// `POST …/start` body: `term` gives it to an agent that runs, else a new session
// of `harness` (Claude or omp) starts, in `cwd` or the idea's own folder.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdeaStart {
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub term: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub harness: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub model: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub cwd: Option<String>,
}

// ---------------------------------------------------------------------------
// The store (sync; the caller holds the daemon-wide lock around it)
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
pub(super) struct Doc {
    schema: String,
    pub(super) rev: u64,
    pub(super) ideas: Vec<ProjectIdea>,
    #[serde(default)]
    pub(super) queue: IdeaQueue,
}

impl Doc {
    fn find(&self, id: &str) -> Option<&ProjectIdea> {
        self.ideas.iter().find(|i| i.id == id)
    }

    /// The ones in line, the next one first.
    pub(super) fn line(&self) -> impl Iterator<Item = &ProjectIdea> {
        self.queue.ids.iter().filter_map(|id| self.find(id))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum StoreError {
    Bad(&'static str),
    Full,
    NotFound,
    Corrupt,
    Io,
}

/// One mutation.
pub(super) enum Op {
    Add(IdeaAdd),
    State(String, IdeaState),
    Started(String, IdeaStarted),
    Delete(String),
    /// Put it in line, before all others or behind them.
    Line(String, bool),
    OutOfLine(String),
    /// Its turn has come: out of the line, and a terminal is being started for
    /// it. No change when somebody was faster.
    Take(String, i64),
    /// No terminal started: to the end of the line.
    Back(String),
    Queue(IdeaQueueSet),
}

/// `idea`: the one it was about, as it is now; none for the line's settings.
/// `changed` is false for a no-op.
#[derive(Debug)]
pub(super) struct Applied {
    rev: u64,
    idea: Option<ProjectIdea>,
    pub(super) changed: bool,
}

/// The schema string this line is written under, derived from it at every write.
fn schema_for(queue: &IdeaQueue) -> &'static str {
    if queue.hours.is_some() {
        SCHEMA_V3
    } else {
        SCHEMA
    }
}

fn load_doc(paths: &KbPaths) -> Result<Doc, StoreError> {
    let bytes = match std::fs::read(paths.ideas_file()) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Doc {
                schema: SCHEMA.to_string(),
                rev: 0,
                ideas: Vec::new(),
                queue: IdeaQueue::default(),
            })
        }
        Err(_) => {
            tracing::warn!("ideas: file unreadable");
            return Err(StoreError::Io);
        }
    };
    // The serde error is dropped on purpose: it could quote a text.
    match serde_json::from_slice::<Doc>(&bytes) {
        Ok(doc)
            if [SCHEMA, SCHEMA_V1, SCHEMA_V3].contains(&doc.schema.as_str())
                && (doc.queue.hours.as_ref())
                    .is_none_or(|h| hours::check(h.from, h.to).is_ok()) =>
        {
            Ok(doc)
        }
        _ => {
            tracing::warn!("ideas: file refused (corrupt or unknown schema), left untouched");
            Err(StoreError::Corrupt)
        }
    }
}

fn save_doc(paths: &KbPaths, doc: &Doc) -> Result<(), StoreError> {
    let bytes = serde_json::to_vec(doc).map_err(|_| StoreError::Io)?;
    write_private(&paths.ideas_file(), &bytes).map_err(|_| {
        tracing::warn!("ideas: file write failed");
        StoreError::Io
    })
}

fn is_token(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

fn check(add: IdeaAdd, now: i64) -> Result<ProjectIdea, StoreError> {
    if !is_folder_name(&add.project) {
        return Err(StoreError::Bad("a project is named like its folder"));
    }
    // One line: it is in the line an agent gets.
    let title = add.title.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.is_empty() || title.chars().any(char::is_control) {
        return Err(StoreError::Bad("the title must be one line of text"));
    }
    if title.chars().count() > MAX_TITLE_CHARS {
        return Err(StoreError::Bad("the title is over 160 characters"));
    }
    let body = add
        .body
        .map(|b| b.replace("\r\n", "\n").trim().to_string())
        .filter(|b| !b.is_empty());
    if let Some(body) = &body {
        if body.len() > MAX_BODY_BYTES {
            return Err(StoreError::Bad("the text is over 4000 bytes"));
        }
        if body
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
        {
            return Err(StoreError::Bad(
                "the text must not contain control characters",
            ));
        }
    }
    let absolute = |cwd: &str| free_text(cwd) && std::path::Path::new(cwd).is_absolute();
    if add.cwd.as_deref().is_some_and(|cwd| !absolute(cwd)) {
        return Err(StoreError::Bad("cwd must be an absolute path"));
    }
    let by = add.by.map(|by| IdeaBy {
        harness: by.harness.filter(|h| parse_harness(h).is_some()),
        session: by.session.filter(|s| is_token(s)),
    });
    Ok(ProjectIdea {
        id: mint_id(ID_PREFIX).map_err(|_| StoreError::Io)?,
        project: add.project,
        title,
        body,
        cwd: add.cwd,
        by: by.filter(|by| by.harness.is_some() || by.session.is_some()),
        created_unix: now,
        state: IdeaState::Open,
        started: None,
        done_unix: None,
    })
}

/// Apply one mutation. The CALLER holds the lock.
fn apply(paths: &KbPaths, op: Op, now: i64) -> Result<Applied, StoreError> {
    let mut doc = load_doc(paths)?;
    let position = |doc: &Doc, id: &str| {
        let at = doc.ideas.iter().position(|i| i.id == id);
        at.ok_or(StoreError::NotFound)
    };
    let (idea, changed) = match op {
        Op::Add(add) => {
            let new = check(add, now)?;
            // An agent that proposes the same again adds nothing.
            let known = doc.ideas.iter().find(|i| {
                i.state != IdeaState::Done
                    && i.project == new.project
                    && i.title.to_lowercase() == new.title.to_lowercase()
            });
            match known {
                Some(known) => (Some(known.clone()), false),
                None => {
                    let waiting = |i: &&ProjectIdea| i.state != IdeaState::Done;
                    if doc.ideas.iter().filter(waiting).count() >= MAX_OPEN {
                        return Err(StoreError::Full);
                    }
                    doc.ideas.push(new.clone());
                    (Some(new), true)
                }
            }
        }
        Op::State(id, state) => {
            let at = position(&doc, &id)?;
            let idea = &mut doc.ideas[at];
            let was = idea.clone();
            idea.state = state;
            idea.done_unix = (state == IdeaState::Done).then_some(was.done_unix.unwrap_or(now));
            if state == IdeaState::Open {
                idea.started = None;
            }
            (Some(idea.clone()), *idea != was)
        }
        Op::Started(id, started) => {
            let at = position(&doc, &id)?;
            let idea = &mut doc.ideas[at];
            // An agent may have closed it before the line about it was judged.
            if idea.state != IdeaState::Done {
                idea.state = IdeaState::Started;
            }
            idea.started = Some(started);
            (Some(idea.clone()), true)
        }
        Op::Delete(id) => {
            let at = position(&doc, &id)?;
            (Some(doc.ideas.remove(at)), true)
        }
        Op::Line(id, first) => {
            let idea = doc.ideas[position(&doc, &id)?].clone();
            if idea.state != IdeaState::Open {
                return Err(StoreError::Bad(
                    "only an idea that is open can wait in line",
                ));
            }
            if idea.cwd.is_none() {
                return Err(StoreError::Bad("kb does not know the folder of this idea"));
            }
            let was = doc.queue.ids.clone();
            doc.queue.ids.retain(|i| *i != id);
            let at = if first { 0 } else { doc.queue.ids.len() };
            doc.queue.ids.insert(at, id);
            (Some(idea), doc.queue.ids != was)
        }
        Op::OutOfLine(id) => {
            let idea = doc.ideas[position(&doc, &id)?].clone();
            let before = doc.queue.ids.len();
            doc.queue.ids.retain(|i| *i != id);
            (Some(idea), doc.queue.ids.len() != before)
        }
        Op::Take(id, unix) => {
            let at = position(&doc, &id)?;
            let idea = &mut doc.ideas[at];
            let waits = idea.state == IdeaState::Open && doc.queue.ids.contains(&id);
            if waits {
                idea.state = IdeaState::Started;
                idea.started = Some(IdeaStarted {
                    term: String::new(),
                    unix,
                    unsent: None,
                    by_line: true,
                });
            }
            (Some(idea.clone()), waits)
        }
        Op::Back(id) => {
            let at = position(&doc, &id)?;
            let idea = &mut doc.ideas[at];
            // Somebody may have closed it meanwhile.
            let starts = |s: &IdeaStarted| s.term.is_empty();
            let waits =
                idea.state == IdeaState::Started && idea.started.as_ref().is_some_and(starts);
            if waits {
                idea.state = IdeaState::Open;
                idea.started = None;
                doc.queue.ids.push(id);
            }
            (Some(doc.ideas[at].clone()), waits)
        }
        Op::Queue(set) => {
            let queue = check_queue(set, doc.queue.ids.clone())?;
            let differs = queue != doc.queue;
            doc.queue = queue;
            (None, differs)
        }
    };
    if changed {
        let mut done: Vec<i64> = doc.ideas.iter().filter_map(|i| i.done_unix).collect();
        if done.len() > KEEP_DONE {
            done.sort_unstable_by(|a, b| b.cmp(a));
            let oldest = done[KEEP_DONE - 1];
            doc.ideas
                .retain(|i| i.done_unix.is_none_or(|at| at >= oldest));
        }
        // What was started, closed or deleted waits no more.
        let open: std::collections::HashSet<&str> = doc
            .ideas
            .iter()
            .filter(|i| i.state == IdeaState::Open)
            .map(|i| i.id.as_str())
            .collect();
        doc.queue.ids.retain(|id| open.contains(id.as_str()));
        doc.rev += 1;
        doc.schema = schema_for(&doc.queue).to_string();
        save_doc(paths, &doc)?;
    }
    Ok(Applied {
        rev: doc.rev,
        idea,
        changed,
    })
}

fn check_queue(set: IdeaQueueSet, ids: Vec<String>) -> Result<IdeaQueue, StoreError> {
    if !(1..=MAX_AT_ONCE).contains(&set.at_once) {
        return Err(StoreError::Bad("at_once is a number from 1 to 6"));
    }
    if !answers_first(&set.harness) {
        return Err(StoreError::Bad("harness is claude or omp"));
    }
    if !is_model(&set.harness, set.model.as_deref()) {
        return Err(StoreError::Bad("the model is not a name"));
    }
    if let Some(h) = &set.hours {
        hours::check(h.from, h.to).map_err(StoreError::Bad)?;
        if hours::known_zone(h.zone.clone()) != h.zone {
            return Err(StoreError::Bad("the time zone is not known"));
        }
    }
    Ok(IdeaQueue {
        on: set.on,
        at_once: set.at_once,
        harness: set.harness,
        model: set.model,
        hours: set.hours,
        ids,
    })
}

/// The tools that say when they are ready for their first message.
fn answers_first(harness: &str) -> bool {
    matches!(harness, "claude" | "omp")
}

fn is_model(harness: &str, model: Option<&str>) -> bool {
    let harness = parse_harness(harness);
    model.is_none_or(|m| harness.is_some_and(|h| takes_model(h, m)))
}

/// The one line an agent gets. `alone`: kb started it, nobody may be there.
pub(super) fn line_for(idea: &ProjectIdea, alone: bool) -> String {
    let alone = if alone {
        "Nobody may be at the screen: decide yourself what you can. "
    } else {
        ""
    };
    format!(
        "Work on this idea from kb's list: {title} (kb idea show {id} has all of it). \
         {alone}When it is done, close it: kb idea done {id}",
        title = idea.title,
        id = idea.id
    )
}

/// Start a session of `harness` for `idea` in `cwd`, named after it. The id of its
/// terminal, or why none started.
pub(super) async fn open_for(
    state: &Arc<KbHandles>,
    idea: &ProjectIdea,
    harness: &str,
    model: Option<String>,
    cwd: String,
    by: &str,
) -> Result<String, String> {
    let launch = TermLaunch {
        id: String::new(),
        name: idea.title.clone(),
        harness: harness.to_string(),
        cwd,
        renderer: None,
        prompt: None,
        model,
        timer: None,
        timer_set_unix: None,
        last: None,
        next_unix: None,
    };
    let term = launch_for(state, &launch, by).await?;
    let label: String = idea.title.chars().take(MAX_LABEL_CHARS).collect();
    name_terminal(state, &term, label.trim_end()).await;
    Ok(term)
}

/// Give `line` to the agent of the terminal that has just started, once it is
/// ready. When it did not go, the idea says why, and so does the answer.
pub(super) async fn tell_first(
    state: &Arc<KbHandles>,
    id: &str,
    harness: &str,
    line: &str,
    started: IdeaStarted,
) -> Result<(), &'static str> {
    let told = first_prompt(state, harness, line, &started.term).await;
    if let Err(why) = told {
        let unsent = IdeaStarted {
            unsent: Some(why.to_string()),
            ..started
        };
        let _ = change(state, Op::Started(id.to_string(), unsent)).await;
    }
    told
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

fn json<T: Serialize>(status: StatusCode, value: &T) -> Response<Body> {
    no_store((status, axum::Json(value)).into_response())
}

fn refused(e: StoreError) -> Response<Body> {
    let internal = StatusCode::INTERNAL_SERVER_ERROR;
    match e {
        StoreError::Bad(why) => problem(ERR_BAD_IDEA, StatusCode::BAD_REQUEST, "Bad Request", why),
        StoreError::Full => problem(
            ERR_IDEAS_FULL,
            StatusCode::CONFLICT,
            "Conflict",
            "there are already 300 ideas that are not done; close some first",
        ),
        StoreError::NotFound => problem(
            ERR_IDEA_NOT_FOUND,
            StatusCode::NOT_FOUND,
            "Not Found",
            "no such idea",
        ),
        StoreError::Corrupt => problem(
            ERR_IDEAS_CORRUPT,
            internal,
            "Internal Server Error",
            "the ideas are unreadable or have an unknown schema; the file was left untouched",
        ),
        StoreError::Io => problem(
            ERR_IDEAS_IO,
            internal,
            "Internal Server Error",
            "the ideas could not be read or written",
        ),
    }
}

/// The answer to a mutation of one idea.
fn answer(status: StatusCode, applied: Result<Applied, StoreError>) -> Response<Body> {
    match applied {
        Ok(Applied {
            idea: Some(idea), ..
        }) => json(status, &idea),
        Ok(_) => no_store(StatusCode::NO_CONTENT.into_response()),
        Err(e) => refused(e),
    }
}

/// Run one mutation to completion in ONE detached task (see [`super::prompts`]).
pub(super) async fn change(state: &Arc<KbHandles>, op: Op) -> Result<Applied, StoreError> {
    let owner = Arc::clone(state);
    let task = tokio::spawn(async move {
        let guard = owner.terminals.ideas_lock.lock().await;
        let paths = Arc::clone(&owner.paths);
        let now = chrono::Utc::now().timestamp();
        let joined = tokio::task::spawn_blocking(move || apply(&paths, op, now)).await;
        let out = joined.unwrap_or(Err(StoreError::Io));
        if let Ok(applied) = &out {
            if applied.changed {
                announce(&owner, applied.rev);
                owner.terminals.idea_queue.wake();
            }
        }
        drop(guard);
        out
    });
    task.await.unwrap_or(Err(StoreError::Io))
}

/// The ideas read differently now.
pub(super) fn announce(state: &KbHandles, rev: u64) {
    let rev = serde_json::json!({ "rev": rev });
    state.bus.emit("ideas.changed", rev);
}

pub(super) async fn read(state: &Arc<KbHandles>) -> Result<Doc, StoreError> {
    // A rename is atomic, so a reader never sees a torn file; no lock.
    let paths = Arc::clone(&state.paths);
    let read = tokio::task::spawn_blocking(move || load_doc(&paths));
    read.await.unwrap_or(Err(StoreError::Io))
}

#[allow(clippy::result_large_err)]
fn check_id(id: &str) -> Result<(), Response<Body>> {
    if is_minted_id(ID_PREFIX, id) {
        Ok(())
    } else {
        Err(bad_request("invalid idea id"))
    }
}

#[derive(Deserialize)]
pub struct ListQuery {
    project: Option<String>,
}

/// `GET /api/ideas[?project=]` — all of them, or one project's.
pub async fn list(
    State(state): State<Arc<KbHandles>>,
    Query(query): Query<ListQuery>,
) -> Response<Body> {
    match read(&state).await {
        Ok(Doc {
            rev,
            mut ideas,
            queue,
            ..
        }) => {
            if let Some(project) = query.project {
                ideas.retain(|i| i.project == project);
            }
            let list = IdeaList {
                rev,
                ideas,
                queue,
                waits: state.terminals.idea_queue.waits(),
            };
            json(StatusCode::OK, &list)
        }
        Err(e) => refused(e),
    }
}

/// `POST /api/ideas` — write one down: 201 and the idea, 200 and the one that is
/// there when the project has it already.
pub async fn add(State(state): State<Arc<KbHandles>>, body: Bytes) -> Response<Body> {
    let parsed: IdeaAdd = match parse_body(&body) {
        Ok(p) => p,
        Err(e) => return e,
    };
    let applied = change(&state, Op::Add(parsed)).await;
    let new = applied.as_ref().is_ok_and(|a| a.changed);
    let status = if new {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    answer(status, applied)
}

/// `PATCH /api/ideas/{id}` — it is done, or to be started again.
pub async fn patch(
    State(state): State<Arc<KbHandles>>,
    AxPath(id): AxPath<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = check_id(&id) {
        return e;
    }
    let parsed: IdeaPatch = match parse_body(&body) {
        Ok(p) => p,
        Err(e) => return e,
    };
    if parsed.state == IdeaState::Started {
        return bad_request("an idea is started by POST /api/ideas/{id}/start");
    }
    answer(
        StatusCode::OK,
        change(&state, Op::State(id, parsed.state)).await,
    )
}

/// `DELETE /api/ideas/{id}` — it is not wanted.
pub async fn delete(
    State(state): State<Arc<KbHandles>>,
    AxPath(id): AxPath<String>,
) -> Response<Body> {
    if let Err(e) = check_id(&id) {
        return e;
    }
    match change(&state, Op::Delete(id)).await {
        Ok(_) => no_store(StatusCode::NO_CONTENT.into_response()),
        Err(e) => refused(e),
    }
}

/// `PUT /api/ideas/queue` — whether kb works through the line, and how (204).
pub async fn set_queue(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let set: IdeaQueueSet = match parse_body(&body) {
        Ok(p) => p,
        Err(e) => return e,
    };
    let applied = change(&state, Op::Queue(set)).await;
    state.terminals.idea_queue.try_again();
    answer(StatusCode::OK, applied)
}

/// `PUT /api/ideas/{id}/line` — kb may start it by itself when its turn comes.
pub async fn into_line(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    AxPath(id): AxPath<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = check_id(&id) {
        return e;
    }
    match parse_body::<IdeaInLine>(&body) {
        Ok(p) => answer(StatusCode::OK, change(&state, Op::Line(id, p.first)).await),
        Err(e) => e,
    }
}

/// `DELETE /api/ideas/{id}/line` — it waits for a press again.
pub async fn out_of_line(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    AxPath(id): AxPath<String>,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = check_id(&id) {
        return e;
    }
    answer(StatusCode::OK, change(&state, Op::OutOfLine(id)).await)
}

/// `POST /api/ideas/{id}/start` — give it to an agent. In a new session the line
/// goes once the agent is ready, after the answer; `started.unsent` then says
/// when it did not.
pub async fn start(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    AxPath(id): AxPath<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if let Err(e) = check_id(&id) {
        return e;
    }
    let parsed: IdeaStart = match parse_body(&body) {
        Ok(p) => p,
        Err(e) => return e,
    };
    let idea = match read(&state).await {
        Ok(doc) => doc.ideas.into_iter().find(|i| i.id == id),
        Err(e) => return refused(e),
    };
    let Some(idea) = idea else {
        return refused(StoreError::NotFound);
    };
    let not_started =
        |why: &str| problem(ERR_IDEA_NOT_STARTED, StatusCode::CONFLICT, "Conflict", why);
    // Pressed on another device already.
    if idea.state != IdeaState::Open {
        return not_started("This idea was started or closed already. Nothing was started.");
    }
    let line = line_for(&idea, false);
    let (term, harness) = match parsed.term {
        Some(term) => match say(&state, &term, &line).await {
            Ok(()) => (term, None),
            Err(NotSaid::Unlinked) => {
                return not_started("No session is linked to that terminal. Nothing was sent.")
            }
            Err(why) => return not_started(why.words()),
        },
        None => {
            let Some(harness) = parsed.harness.filter(|h| answers_first(h)) else {
                return bad_request("a new session needs `harness`, claude or omp");
            };
            if !is_model(&harness, parsed.model.as_deref()) {
                return bad_request("the model is not a name");
            }
            let Some(cwd) = parsed.cwd.or_else(|| idea.cwd.clone()) else {
                return bad_request("the idea has no folder: `cwd` is needed");
            };
            let by = &identity.user;
            match open_for(&state, &idea, &harness, parsed.model, cwd, by).await {
                Ok(term) => (term, Some(harness)),
                Err(why) => return not_started(&why),
            }
        }
    };
    let started = IdeaStarted {
        term,
        unix: chrono::Utc::now().timestamp(),
        unsent: None,
        by_line: false,
    };
    let applied = change(&state, Op::Started(id.clone(), started.clone())).await;
    if let Some(harness) = harness {
        let owner = Arc::clone(&state);
        tokio::spawn(async move { tell_first(&owner, &id, &harness, &line, started).await });
    }
    answer(StatusCode::OK, applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, KbPaths) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "smoke");
        (tmp, paths)
    }

    fn idea(project: &str, title: &str) -> IdeaAdd {
        IdeaAdd {
            project: project.to_string(),
            title: title.to_string(),
            body: None,
            cwd: None,
            by: None,
        }
    }

    fn added(paths: &KbPaths, add: IdeaAdd) -> String {
        let applied = apply(paths, Op::Add(add), 1).unwrap();
        applied.idea.unwrap().id
    }

    #[test]
    fn an_idea_is_written_down_once_and_reads_as_one_line() {
        let (_tmp, paths) = fixture();
        let by = IdeaBy {
            harness: Some("omp".into()),
            session: Some("not a token".into()),
        };
        let add = IdeaAdd {
            body: Some(" Why:\r\nit saves time \n".into()),
            cwd: Some("/srv/demo".into()),
            by: Some(by),
            ..idea("demo", "  A list\n of ideas ")
        };
        let first = apply(&paths, Op::Add(add), 10).unwrap();
        let first = first.idea.unwrap();
        assert_eq!(first.title, "A list of ideas");
        assert_eq!(first.body.as_deref(), Some("Why:\nit saves time"));
        let by = first.by.as_ref().unwrap();
        assert_eq!(
            (by.harness.as_deref(), by.session.as_deref()),
            (Some("omp"), None)
        );
        let line = line_for(&first, true);
        assert!(!line.contains('\n') && line.contains(&format!("kb idea done {}", first.id)));

        let again = apply(&paths, Op::Add(idea("demo", "a LIST of ideas")), 11).unwrap();
        assert_eq!((again.changed, again.rev), (false, 1));
        assert_eq!(again.idea.unwrap().id, first.id);
        assert!(
            apply(&paths, Op::Add(idea("other", "a list of ideas")), 12)
                .unwrap()
                .changed
        );
    }

    #[test]
    fn what_is_no_idea_is_refused_whole() {
        let (_tmp, paths) = fixture();
        let long = "x".repeat(MAX_TITLE_CHARS + 1);
        for bad in [
            idea("a/b", "x"),
            idea("demo", " \n "),
            idea("demo", &long),
            idea("demo", "a\u{1b}[31m"),
            IdeaAdd {
                body: Some("x".repeat(MAX_BODY_BYTES + 1)),
                ..idea("demo", "x")
            },
            IdeaAdd {
                cwd: Some("demo".into()),
                ..idea("demo", "x")
            },
        ] {
            assert!(matches!(
                apply(&paths, Op::Add(bad), 1),
                Err(StoreError::Bad(_))
            ));
        }
        assert!(!paths.ideas_file().exists());
    }

    #[test]
    fn one_that_was_started_is_done_once_and_can_be_opened_again() {
        let (_tmp, paths) = fixture();
        let id = added(&paths, idea("demo", "x"));
        let started = |unsent: Option<&str>| IdeaStarted {
            term: "abcd1234".into(),
            unix: 2,
            unsent: unsent.map(str::to_string),
            by_line: false,
        };
        let does = |op: Op, now: i64| {
            let applied = apply(&paths, op, now).unwrap();
            (applied.idea.unwrap(), applied.changed)
        };
        let (got, _) = does(Op::Started(id.clone(), started(None)), 2);
        assert_eq!(got.state, IdeaState::Started);
        let (done, _) = does(Op::State(id.clone(), IdeaState::Done), 3);
        assert_eq!((done.state, done.done_unix), (IdeaState::Done, Some(3)));
        let (twice, changed) = does(Op::State(id.clone(), IdeaState::Done), 9);
        assert_eq!((changed, twice.done_unix), (false, Some(3)));
        // What is learned late about its line does not open it again.
        let (late, _) = does(Op::Started(id.clone(), started(Some("no"))), 9);
        assert_eq!(late.state, IdeaState::Done);
        let (open, _) = does(Op::State(id.clone(), IdeaState::Open), 10);
        assert_eq!((open.started, open.done_unix), (None, None));
        apply(&paths, Op::Delete(id.clone()), 11).unwrap();
        assert_eq!(
            apply(&paths, Op::Delete(id), 12).err(),
            Some(StoreError::NotFound)
        );
    }

    #[test]
    fn only_the_newest_done_ones_are_kept() {
        let (_tmp, paths) = fixture();
        for n in 0..(KEEP_DONE as i64 + 5) {
            let add = Op::Add(idea("demo", &format!("idea {n}")));
            let id = apply(&paths, add, n).unwrap().idea.unwrap().id;
            apply(&paths, Op::State(id, IdeaState::Done), n).unwrap();
        }
        let left = load_doc(&paths).unwrap().ideas;
        assert_eq!(left.len(), KEEP_DONE);
        assert_eq!(left[0].title, "idea 5");
    }

    #[test]
    fn the_line_keeps_its_order_and_only_what_is_open() {
        let (_tmp, paths) = fixture();
        let here = |title: &str| IdeaAdd {
            cwd: Some("/srv/demo".into()),
            ..idea("demo", title)
        };
        let ids: Vec<String> = ["a", "b", "c", "d"]
            .map(|t| added(&paths, here(t)))
            .to_vec();
        let nowhere = added(&paths, idea("demo", "no folder"));
        let does = |op: Op| apply(&paths, op, 5).map(|a| a.changed);
        let line = || load_doc(&paths).unwrap().queue.ids;
        for id in &ids[..3] {
            assert_eq!(does(Op::Line(id.clone(), false)), Ok(true));
        }
        assert_eq!(
            does(Op::Line(ids[2].clone(), false)),
            Ok(false),
            "it is the last"
        );
        assert!(matches!(
            does(Op::Line(nowhere, false)),
            Err(StoreError::Bad(_))
        ));
        assert_eq!(does(Op::Line(ids[2].clone(), true)), Ok(true));
        assert_eq!(line(), [&ids[2], &ids[0], &ids[1]].map(Clone::clone));

        // Its turn comes once; when no terminal started it waits behind the others.
        assert_eq!(does(Op::Take(ids[2].clone(), 7)), Ok(true));
        assert_eq!(does(Op::Take(ids[2].clone(), 7)), Ok(false));
        let taken = load_doc(&paths).unwrap().ideas[2].clone();
        assert_eq!(taken.state, IdeaState::Started);
        assert!(taken
            .started
            .is_some_and(|s| s.by_line && s.term.is_empty()));
        assert!(
            does(Op::Line(ids[2].clone(), false)).is_err(),
            "it is not open"
        );
        assert_eq!(does(Op::Back(ids[2].clone())), Ok(true));
        assert_eq!(line(), [&ids[0], &ids[1], &ids[2]].map(Clone::clone));
        assert_eq!(
            does(Op::Back(ids[3].clone())),
            Ok(false),
            "it was not taken"
        );

        does(Op::State(ids[0].clone(), IdeaState::Done)).unwrap();
        does(Op::Delete(ids[1].clone())).unwrap();
        assert_eq!(line(), [ids[2].clone()]);
        assert_eq!(does(Op::OutOfLine(ids[2].clone())), Ok(true));
        assert!(line().is_empty());
    }

    #[test]
    fn how_the_line_is_worked_through_is_checked_and_keeps_the_line() {
        let (_tmp, paths) = fixture();
        let set = |at_once: u8, harness: &str, model: Option<&str>| {
            Op::Queue(IdeaQueueSet {
                on: true,
                at_once,
                harness: harness.into(),
                model: model.map(str::to_string),
                hours: None,
            })
        };
        for bad in [
            set(0, "omp", None),
            set(7, "omp", None),
            set(1, "codex", None),
            set(1, "omp", Some("--yolo")),
        ] {
            assert!(matches!(apply(&paths, bad, 1), Err(StoreError::Bad(_))));
        }
        let here = IdeaAdd {
            cwd: Some("/srv/demo".into()),
            ..idea("demo", "x")
        };
        let id = added(&paths, here);
        apply(&paths, Op::Line(id.clone(), false), 1).unwrap();
        assert!(
            apply(&paths, set(2, "omp", Some("opus")), 1)
                .unwrap()
                .changed
        );
        assert!(
            !apply(&paths, set(2, "omp", Some("opus")), 1)
                .unwrap()
                .changed
        );
        let queue = load_doc(&paths).unwrap().queue;
        assert!(queue.on && queue.at_once == 2 && queue.ids == [id]);
    }

    fn night() -> IdeaHours {
        IdeaHours {
            from: 23 * 60,
            to: 7 * 60,
            zone: Some("Europe/Rome".into()),
        }
    }

    fn only_in(hours: Option<IdeaHours>) -> Op {
        Op::Queue(IdeaQueueSet {
            on: true,
            at_once: 2,
            harness: "omp".into(),
            model: None,
            hours,
        })
    }

    #[test]
    fn a_line_without_hours_is_saved_as_before_and_one_with_hours_as_another_schema() {
        let (_tmp, paths) = fixture();
        std::fs::create_dir_all(paths.ideas_file().parent().unwrap()).unwrap();
        let file = |rev: u64, at_once: u8| {
            format!(
                r#"{{"schema":"kb-ideas/2","rev":{rev},"ideas":[],"queue":{{"on":true,"at_once":{at_once},"harness":"omp","ids":[]}}}}"#
            )
        };
        let on_disk = || std::fs::read_to_string(paths.ideas_file()).unwrap();
        std::fs::write(paths.ideas_file(), file(4, 1)).unwrap();
        apply(&paths, only_in(None), 1).unwrap();
        assert_eq!(on_disk(), file(5, 2));

        assert!(apply(&paths, only_in(Some(night())), 1).unwrap().changed);
        assert!(!apply(&paths, only_in(Some(night())), 1).unwrap().changed);
        let raw = on_disk();
        assert!(
            raw.starts_with(r#"{"schema":"kb-ideas/3","rev":6,"#),
            "{raw}"
        );
        assert_eq!(load_doc(&paths).unwrap().queue.hours, Some(night()));
        // Another change of the file keeps them.
        added(&paths, idea("demo", "x"));
        assert!(on_disk().starts_with(r#"{"schema":"kb-ideas/3","rev":7,"#));

        apply(&paths, only_in(None), 1).unwrap();
        let raw = on_disk();
        assert!(
            raw.starts_with(r#"{"schema":"kb-ideas/2","rev":8,"#),
            "{raw}"
        );
        assert!(!raw.contains("hours"));
    }

    #[test]
    fn hours_that_are_none_are_refused_in_a_body_and_in_the_file() {
        let (_tmp, paths) = fixture();
        let with = |from: u16, to: u16, zone: Option<&str>| IdeaHours {
            from,
            to,
            zone: zone.map(str::to_string),
        };
        for bad in [
            with(1440, 0, None),
            with(10, 60, None),
            with(60, 60, None),
            with(60, 120, Some("Synthetic/Nowhere")),
        ] {
            let refused = apply(&paths, only_in(Some(bad)), 1);
            assert!(matches!(refused, Err(StoreError::Bad(_))));
        }
        assert!(!paths.ideas_file().exists());
        apply(&paths, only_in(Some(with(60, 120, None))), 1).unwrap();
        let raw = std::fs::read_to_string(paths.ideas_file()).unwrap();
        let bad = raw.replace(r#""to":120"#, r#""to":60"#);
        assert_ne!(raw, bad);
        std::fs::write(paths.ideas_file(), bad).unwrap();
        assert_eq!(load_doc(&paths).err(), Some(StoreError::Corrupt));
    }

    #[test]
    fn a_file_from_before_the_line_is_read_and_written_anew() {
        let (_tmp, paths) = fixture();
        std::fs::create_dir_all(paths.ideas_file().parent().unwrap()).unwrap();
        let old = br#"{"schema":"kb-ideas/1","rev":4,"ideas":[]}"#;
        std::fs::write(paths.ideas_file(), old).unwrap();
        assert_eq!(load_doc(&paths).unwrap().queue, IdeaQueue::default());
        added(&paths, idea("demo", "x"));
        let raw = std::fs::read(paths.ideas_file()).unwrap();
        let raw: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(raw["schema"], SCHEMA);
        assert_eq!(raw["rev"], 5);
    }

    #[test]
    fn a_file_of_another_schema_is_left_as_it_is() {
        let (_tmp, paths) = fixture();
        let theirs = br#"{"schema":"kb-ideas/9","rev":4,"ideas":[]}"#;
        std::fs::create_dir_all(paths.ideas_file().parent().unwrap()).unwrap();
        std::fs::write(paths.ideas_file(), theirs).unwrap();
        let add = apply(&paths, Op::Add(idea("demo", "x")), 1);
        assert_eq!(add.err(), Some(StoreError::Corrupt));
        assert_eq!(std::fs::read(paths.ideas_file()).unwrap(), theirs);
    }
}
