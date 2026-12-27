//! Ideas for a project: what an agent proposed and nobody started yet
//! (`kb-ideas/1`, one daemon-owned file).
//!
//! An agent writes them (`kb idea add`), so does the page from the points of an
//! answer, and the operator starts one with a press: in a new session, or by
//! giving it to an agent that runs. The agent gets one line with the title and
//! how to read the rest (`kb idea show`), and closes it when it is done
//! (`kb idea done`).
//!
//! Reading and writing the list is for every caller the daemon lets in, as the
//! slate is. Starting one is a terminal-tier route ([`gate`]): token callers are
//! refused, so no agent starts another one here. The store follows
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

use super::launches::TermLaunch;
use super::prompts::{
    bad_request, is_minted_id, mint_id, no_store, parse_body, problem, write_private,
};
use super::rules::is_folder_name;
use super::say::{say, NotSaid};
use super::timers::first_prompt;
use crate::middleware::Identity;
use crate::routes::terms::{free_text, launch_for, name_terminal, parse_harness};
use crate::state::KbHandles;
use crate::terminal::gate::gate;

/// The on-disk schema string.
pub const SCHEMA: &str = "kb-ideas/1";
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

// The terminal it was given to. `unsent`: why its line did not go for sure.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdeaStarted {
    pub term: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub unix: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub unsent: Option<String>,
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

// In the order they were written down.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct IdeaList {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub rev: u64,
    pub ideas: Vec<ProjectIdea>,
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
    pub cwd: Option<String>,
}

// ---------------------------------------------------------------------------
// The store (sync; the caller holds the daemon-wide lock around it)
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct Doc {
    schema: String,
    rev: u64,
    ideas: Vec<ProjectIdea>,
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
enum Op {
    Add(IdeaAdd),
    State(String, IdeaState),
    Started(String, IdeaStarted),
    Delete(String),
}

/// `idea`: the one it was about, as it is now. `changed` is false for a no-op.
struct Applied {
    rev: u64,
    idea: ProjectIdea,
    changed: bool,
}

fn load_doc(paths: &KbPaths) -> Result<Doc, StoreError> {
    let bytes = match std::fs::read(paths.ideas_file()) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Doc {
                schema: SCHEMA.to_string(),
                rev: 0,
                ideas: Vec::new(),
            })
        }
        Err(_) => {
            tracing::warn!("ideas: file unreadable");
            return Err(StoreError::Io);
        }
    };
    // The serde error is dropped on purpose: it could quote a text.
    match serde_json::from_slice::<Doc>(&bytes) {
        Ok(doc) if doc.schema == SCHEMA => Ok(doc),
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
                Some(known) => (known.clone(), false),
                None => {
                    let waiting = |i: &&ProjectIdea| i.state != IdeaState::Done;
                    if doc.ideas.iter().filter(waiting).count() >= MAX_OPEN {
                        return Err(StoreError::Full);
                    }
                    doc.ideas.push(new.clone());
                    (new, true)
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
            (idea.clone(), *idea != was)
        }
        Op::Started(id, started) => {
            let at = position(&doc, &id)?;
            let idea = &mut doc.ideas[at];
            // An agent may have closed it before the line about it was judged.
            if idea.state != IdeaState::Done {
                idea.state = IdeaState::Started;
            }
            idea.started = Some(started);
            (idea.clone(), true)
        }
        Op::Delete(id) => {
            let at = position(&doc, &id)?;
            (doc.ideas.remove(at), true)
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
        doc.rev += 1;
        save_doc(paths, &doc)?;
    }
    Ok(Applied {
        rev: doc.rev,
        idea,
        changed,
    })
}

/// The one line an agent gets.
fn line_for(idea: &ProjectIdea) -> String {
    format!(
        "Work on this idea from kb's list: {title} (kb idea show {id} has all of it). \
         When it is done, close it: kb idea done {id}",
        title = idea.title,
        id = idea.id
    )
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

/// Run one mutation to completion in ONE detached task (see [`super::prompts`]).
async fn change(state: &Arc<KbHandles>, op: Op) -> Result<Applied, StoreError> {
    let owner = Arc::clone(state);
    let task = tokio::spawn(async move {
        let guard = owner.terminals.ideas_lock.lock().await;
        let paths = Arc::clone(&owner.paths);
        let now = chrono::Utc::now().timestamp();
        let joined = tokio::task::spawn_blocking(move || apply(&paths, op, now)).await;
        let out = joined.unwrap_or(Err(StoreError::Io));
        if let Ok(applied) = &out {
            if applied.changed {
                let rev = serde_json::json!({ "rev": applied.rev });
                owner.bus.emit("ideas.changed", rev);
            }
        }
        drop(guard);
        out
    });
    task.await.unwrap_or(Err(StoreError::Io))
}

async fn read(state: &Arc<KbHandles>) -> Result<Doc, StoreError> {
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
        Ok(Doc { rev, mut ideas, .. }) => {
            if let Some(project) = query.project {
                ideas.retain(|i| i.project == project);
            }
            json(StatusCode::OK, &IdeaList { rev, ideas })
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
    match change(&state, Op::Add(parsed)).await {
        Ok(a) if a.changed => json(StatusCode::CREATED, &a.idea),
        Ok(a) => json(StatusCode::OK, &a.idea),
        Err(e) => refused(e),
    }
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
    match change(&state, Op::State(id, parsed.state)).await {
        Ok(a) => json(StatusCode::OK, &a.idea),
        Err(e) => refused(e),
    }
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
    let line = line_for(&idea);
    let (term, harness) = match parsed.term {
        Some(term) => match say(&state, &term, &line).await {
            Ok(()) => (term, None),
            Err(NotSaid::Unlinked) => {
                return not_started("No session is linked to that terminal. Nothing was sent.")
            }
            Err(why) => return not_started(why.words()),
        },
        None => {
            let Some(harness) = parsed
                .harness
                .filter(|h| matches!(h.as_str(), "claude" | "omp"))
            else {
                return bad_request("a new session needs `harness`, claude or omp");
            };
            let Some(cwd) = parsed.cwd.or_else(|| idea.cwd.clone()) else {
                return bad_request("the idea has no folder: `cwd` is needed");
            };
            let launch = TermLaunch {
                id: String::new(),
                name: idea.title.clone(),
                harness: harness.clone(),
                cwd,
                renderer: None,
                prompt: None,
                model: None,
                timer: None,
                timer_set_unix: None,
                last: None,
                next_unix: None,
            };
            let term = match launch_for(&state, &launch, &identity.user).await {
                Ok(term) => term,
                Err(why) => return not_started(&why),
            };
            let label: String = idea.title.chars().take(MAX_LABEL_CHARS).collect();
            name_terminal(&state, &term, label.trim_end()).await;
            (term, Some(harness))
        }
    };
    let started = IdeaStarted {
        term: term.clone(),
        unix: chrono::Utc::now().timestamp(),
        unsent: None,
    };
    let applied = change(&state, Op::Started(id.clone(), started.clone())).await;
    if let Some(harness) = harness {
        let owner = Arc::clone(&state);
        tokio::spawn(async move {
            if let Err(why) = first_prompt(&owner, &harness, &line, &term).await {
                let unsent = IdeaStarted {
                    unsent: Some(why.to_string()),
                    ..started
                };
                let _ = change(&owner, Op::Started(id, unsent)).await;
            }
        });
    }
    match applied {
        Ok(a) => json(StatusCode::OK, &a.idea),
        Err(e) => refused(e),
    }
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
        assert_eq!(first.idea.title, "A list of ideas");
        assert_eq!(first.idea.body.as_deref(), Some("Why:\nit saves time"));
        let by = first.idea.by.as_ref().unwrap();
        assert_eq!(
            (by.harness.as_deref(), by.session.as_deref()),
            (Some("omp"), None)
        );
        let line = line_for(&first.idea);
        assert!(!line.contains('\n') && line.contains(&format!("kb idea done {}", first.idea.id)));

        let again = apply(&paths, Op::Add(idea("demo", "a LIST of ideas")), 11).unwrap();
        assert_eq!((again.changed, again.rev), (false, 1));
        assert_eq!(again.idea.id, first.idea.id);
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
        let id = apply(&paths, Op::Add(idea("demo", "x")), 1)
            .unwrap()
            .idea
            .id;
        let started = |unsent: Option<&str>| IdeaStarted {
            term: "abcd1234".into(),
            unix: 2,
            unsent: unsent.map(str::to_string),
        };
        let got = apply(&paths, Op::Started(id.clone(), started(None)), 2).unwrap();
        assert_eq!(got.idea.state, IdeaState::Started);
        let done = apply(&paths, Op::State(id.clone(), IdeaState::Done), 3).unwrap();
        assert_eq!(
            (done.idea.state, done.idea.done_unix),
            (IdeaState::Done, Some(3))
        );
        let twice = apply(&paths, Op::State(id.clone(), IdeaState::Done), 9).unwrap();
        assert_eq!((twice.changed, twice.idea.done_unix), (false, Some(3)));
        // What is learned late about its line does not open it again.
        let late = apply(&paths, Op::Started(id.clone(), started(Some("no"))), 9).unwrap();
        assert_eq!(late.idea.state, IdeaState::Done);
        let open = apply(&paths, Op::State(id.clone(), IdeaState::Open), 10).unwrap();
        assert_eq!((open.idea.started, open.idea.done_unix), (None, None));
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
            let id = apply(&paths, add, n).unwrap().idea.id;
            apply(&paths, Op::State(id, IdeaState::Done), n).unwrap();
        }
        let left = load_doc(&paths).unwrap().ideas;
        assert_eq!(left.len(), KEEP_DONE);
        assert_eq!(left[0].title, "idea 5");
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
