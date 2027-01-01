//! `POST /api/lookup`: what a pasted link, id, file name or post number is, over
//! every corpus, session, board and terminal of this daemon.
//!
//! `kb_core::found_ref` reads the text. Plain words are no reference, so they
//! are looked up nowhere, and the address in a link is never called. The text
//! travels in the body and is written nowhere: a link can hold private words. So
//! a part that fails is logged by its class only.
//!
//! This is no search: a thing is found by its whole name, id or number, or it is
//! not found. The one exception is the beginning of a session id, which many
//! sessions can share. Everything is found through reads that exist: the
//! document look-up ([`lookup`](crate::routes::lookup)), the rows of the
//! sessions, the sessions of a terminal
//! ([`sessions_of_terminal`]) and the ledgers of the boards.
//!
//! Whether a terminal is open only the runner knows, and only the terminal tier
//! may ask it (#4). A caller its gate refuses gets the conversations and
//! `not_asked: ["terminals"]`, whether the tier is off or closed to it.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, Response};
use axum::response::IntoResponse;
use axum::{Extension, Json};
use kb_core::found_ref::{self, is_joined_name, FoundRef, ENDINGS, MAX_CHARS};
use kb_core::sessions::{truncate_chars_ellipsis, ProjectRule, MEMORY_SESSION_CATEGORY};
use kb_core::slate::{Origin, SlateSlug};
use kb_core::storage::lance::DocSummary;
use kb_core::storage::sqlite::SessionRow;
use kb_core::types::KbName;
use serde::{Deserialize, Serialize};

use crate::middleware::Identity;
use crate::routes::context::{
    classify_query_error, degraded_of, within_deadline, DegradedLane, QueryErrorClass,
};
use crate::routes::lookup;
use crate::routes::memory::verdicts::Verdicts;
use crate::routes::sessions::{live_project, project_rule, sessions_of_terminal, SessionOut};
use crate::routes::terms::{no_store, terminal_exists};
use crate::routes::{ask_text, buffered_join, read_ask, CorpusFut};
use crate::state::{KbContext, KbHandles};
use crate::terminal::gate::gate_read;
use crate::terminal::open_terms;

/// How long one look-up may take. What has not answered by then is named.
const DEADLINE: Duration = Duration::from_secs(5);
/// How much of it the names of the projects may take. They are only words on a
/// row, so a corpus that is slow to say its own must not cost the look-up.
const PROJECTS_WAIT: Duration = Duration::from_secs(1);
/// How much of it stays for the rows of the conversations of a terminal, when
/// the runner or one corpus used up the rest.
const ROWS_WAIT: Duration = Duration::from_secs(1);
/// The most rows for one name or id: more are a search, not a thing to open.
const MAX_THINGS: usize = 5;
/// The most rows for a terminal, or for the beginning of a session id.
const MAX_CONVERSATIONS: usize = 3;
/// How many sessions of a corpus are compared for one beginning.
const START_SCAN: u32 = 500;
/// The longest title of a row, in characters.
const TITLE_CHARS: usize = 200;

// What is asked. No `Debug`: the text must not reach a log line by accident.
// (Plain comments: ts-rs would copy doc comments into the generated TS file.)
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LookupAllRequest {
    pub text: String,
}

// `conversation`: also a captured transcript that was named as a document.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FoundKind {
    Terminal,
    Conversation,
    Document,
    Memory,
    Post,
}

// One thing that can be opened. `ref` is what `kb_core::found_ref` prints for
// it, so it can be pasted again. `id`: the id of the terminal, session or
// document, the number of the post.
//
// `kb`: the corpus of a document or conversation; `board`: the board of a post.
// `place`: the section or the message the pasted text named; nobody looked
// whether it is there. `tool`: the harness; a post that a person wrote has none.
// `at_unix`: the last activity of a session, the change of a document, the time
// of a post, the start of a terminal. `parent`: the session that started this
// one as a helper. `set_aside`: the owner said that this memory is wrong.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize)]
pub struct FoundThing {
    pub kind: FoundKind,
    #[serde(rename = "ref")]
    pub reference: String,
    pub id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub kb: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub board: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub place: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub at_unix: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub parent: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<bool>", optional))]
    pub set_aside: bool,
}

// `asked`: what the text was read as (`FoundRef::kind`); absent for plain
// words, which are looked up nowhere. `hits`: best first. `more`: there are
// more than are listed. `not_asked`: a part this caller may not ask
// (`terminals`). `degraded`: parts that failed or were late: without them an
// empty list is no "no". Its `kb` is the corpus, the board, or `terminals`.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Default, Serialize)]
pub struct LookupAllResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub asked: Option<&'static str>,
    pub hits: Vec<FoundThing>,
    pub more: bool,
    pub not_asked: Vec<&'static str>,
    pub degraded: Vec<DegradedLane>,
}

impl LookupAllResponse {
    /// Name a part that did not answer. The error itself can quote the text.
    /// Once is enough, however often it was asked.
    fn missed(&mut self, kb: &str, lane: &str, class: QueryErrorClass) {
        if self.degraded.iter().any(|d| d.kb == kb && d.lane == lane) {
            return;
        }
        tracing::warn!(kb, lane, ?class, "a part of a look-up did not answer");
        self.degraded.push(degraded_of(kb, lane, class));
    }

    /// Keep the first `max` hits, and say when there were more.
    fn cut(&mut self, max: usize) {
        self.more |= self.hits.len() > max;
        self.hits.truncate(max);
    }
}

/// What every part of one look-up needs.
struct Lookup<'a> {
    state: &'a Arc<KbHandles>,
    rule: ProjectRule,
    deadline: Option<Instant>,
}

impl Lookup<'_> {
    /// `read`, unless it fails or is late.
    async fn in_time<T>(
        &self,
        read: impl Future<Output = kb_core::Result<T>>,
    ) -> Result<T, QueryErrorClass> {
        match within_deadline(self.deadline, read).await {
            Ok(Ok(found)) => Ok(found),
            Ok(Err(e)) => Err(classify_query_error(&e.to_string())),
            Err(()) => Err(QueryErrorClass::Timeout),
        }
    }
}

/// The question, checked; its text is one line. Or the refusal.
#[allow(clippy::result_large_err)]
fn question(body: &[u8]) -> Result<LookupAllRequest, Response<Body>> {
    let mut ask: LookupAllRequest = read_ask(body, "text")?;
    ask.text = ask_text(&ask.text, MAX_CHARS)?;
    Ok(ask)
}

/// `POST /api/lookup`.
pub async fn lookup(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    let ask = match question(&body) {
        Ok(ask) => ask,
        Err(refused) => return refused,
    };
    let mut answer = LookupAllResponse::default();
    let Some(asked) = found_ref::parse(&ask.text) else {
        return no_store(Json(answer).into_response());
    };
    answer.asked = Some(asked.kind());
    let began = Instant::now();
    let look = Lookup {
        state: &state,
        rule: match &asked {
            // A post has no project.
            FoundRef::Post { .. } => ProjectRule::installed(Vec::new()),
            _ => projects(&state, began + PROJECTS_WAIT).await,
        },
        deadline: Some(began + DEADLINE),
    };
    match &asked {
        FoundRef::Document { kb, id, section } => {
            let wanted = Wanted::Id(id);
            documents(&look, kb.as_ref(), wanted, section.as_deref(), &mut answer).await;
        }
        FoundRef::File { kb, path, section } => {
            let wanted = match kb {
                Some(_) => Wanted::Path(path),
                None => Wanted::Name(path),
            };
            documents(&look, kb.as_ref(), wanted, section.as_deref(), &mut answer).await;
        }
        FoundRef::Conversation { id, turn } => {
            by_session_id(&look, id, turn.as_deref(), &mut answer).await;
        }
        FoundRef::ConversationStart { start } => by_beginning(&look, start, &mut answer).await,
        FoundRef::Terminal { id } => {
            let admitted = gate_read(&state, &headers, &identity).await.is_ok();
            by_terminal(&look, id, admitted, &mut answer).await;
        }
        FoundRef::Post { board, seq } => by_number(&look, board, *seq, &mut answer).await,
    }
    no_store(Json(answer).into_response())
}

/// The rule that names the project of a conversation. When a corpus is late, what
/// the corpora said the last time has to do.
async fn projects(state: &KbHandles, until: Instant) -> ProjectRule {
    match within_deadline(Some(until), project_rule(state)).await {
        Ok(rule) => rule,
        Err(()) => {
            let corpora = state.session_kbs().into_iter();
            let known = corpora.filter_map(|(_, ctx)| ctx.storage.session_projects_seen());
            ProjectRule::installed(known.collect())
        }
    }
}

// --- documents ---------------------------------------------------------------

#[derive(Clone, Copy)]
enum Wanted<'a> {
    Id(&'a str),
    /// The path in its corpus.
    Path(&'a str),
    /// A file name, the end of a path, a path on some disk, or a name without
    /// its ending.
    Name(&'a str),
}

/// How well a row fits: `EXACT`, or the number of path parts it shares.
type Fit = usize;
const EXACT: Fit = usize::MAX;

/// The documents, in the order of the corpora. Two corpora can both have one.
async fn documents(
    look: &Lookup<'_>,
    kb: Option<&KbName>,
    wanted: Wanted<'_>,
    section: Option<&str>,
    answer: &mut LookupAllResponse,
) {
    type Rows = Result<Vec<(Fit, FoundThing)>, QueryErrorClass>;
    let mut futs: Vec<CorpusFut<'_, (&KbName, Rows)>> = Vec::new();
    for (name, ctx) in look.state.kbs.iter() {
        if kb.is_some_and(|kb| kb != name) {
            continue;
        }
        futs.push(Box::pin(async move {
            let read = documents_of(look, name, ctx, wanted, section);
            (name, look.in_time(read).await)
        }));
    }
    let mut found = Vec::new();
    for (name, rows) in buffered_join(futs, look.state.fanout_cap).await {
        match rows {
            Ok(rows) => found.extend(rows),
            Err(class) => answer.missed(name.as_str(), "lookup.documents", class),
        }
    }
    let best = found.iter().map(|(fit, _)| *fit).max();
    let fitting = found.into_iter().filter(|(fit, _)| Some(*fit) == best);
    answer.hits.extend(fitting.map(|(_, thing)| thing));
    answer.cut(MAX_THINGS);
    mark_set_aside(look, answer).await;
}

/// Marks the memories the owner called wrong. A memory is still opened when
/// what he said cannot be read: the answer names the corpus.
async fn mark_set_aside(look: &Lookup<'_>, answer: &mut LookupAllResponse) {
    for (name, ctx) in look.state.kbs.iter() {
        let of_kb =
            |t: &FoundThing| t.kind == FoundKind::Memory && t.kb.as_deref() == Some(name.as_str());
        if !answer.hits.iter().any(of_kb) {
            continue;
        }
        match look.in_time(ctx.storage.memory_verdicts_all()).await {
            Ok(rows) => {
                let said = Verdicts::of(rows);
                for thing in answer.hits.iter_mut().filter(|t| of_kb(t)) {
                    thing.set_aside = said.sets_aside(&thing.id, None);
                }
            }
            Err(class) => answer.missed(name.as_str(), "lookup.verdicts", class),
        }
    }
}

async fn documents_of(
    look: &Lookup<'_>,
    kb: &KbName,
    ctx: &KbContext,
    wanted: Wanted<'_>,
    section: Option<&str>,
) -> kb_core::Result<Vec<(Fit, FoundThing)>> {
    let one = |row: Option<DocSummary>| -> Vec<(Fit, DocSummary)> {
        row.map(|r| (EXACT, r)).into_iter().collect()
    };
    let rows: Vec<(Fit, DocSummary)> = match wanted {
        Wanted::Id(id) => match ctx.storage.get_by_id(id.to_string()).await? {
            Some(row) => vec![(EXACT, row)],
            None => one(lookup::moved(ctx, id).await?),
        },
        Wanted::Path(path) => one(lookup::exact(ctx, path).await?),
        Wanted::Name(name) => named(ctx, name).await?,
    };
    let is_capture = |row: &DocSummary| row.kb_category.as_deref() == Some(MEMORY_SESSION_CATEGORY);
    let captures: Vec<String> = rows
        .iter()
        .filter(|(_, row)| is_capture(row))
        .map(|(_, row)| row.id.clone())
        .collect();
    let mut sessions: HashMap<String, SessionRow> = HashMap::new();
    if !captures.is_empty() {
        let found = ctx.storage.sessions_get_by_artifact_ids(captures).await?;
        sessions.extend(found.into_iter().map(|s| (s.artifact_id.clone(), s)));
    }
    let things = rows.into_iter().map(|(fit, row)| {
        let thing = match sessions.remove(&row.id) {
            Some(session) => conversation(look, kb, session, None),
            None => document(kb, row, section),
        };
        (fit, thing)
    });
    Ok(things.collect())
}

/// The documents of one corpus with the name `asked`, compared as a whole and
/// over all of them, not only the newest.
async fn named(ctx: &KbContext, asked: &str) -> kb_core::Result<Vec<(Fit, DocSummary)>> {
    let rel = lookup::source_rel(asked);
    let file = rel.rsplit('/').next().unwrap_or(&rel).to_string();
    let mut rows = ctx.storage.list_docs_by_path_suffix(rel.clone()).await?;
    if rows.is_empty() && !file.contains('.') {
        for ending in ENDINGS {
            let suffix = format!("{rel}.{ending}");
            rows.extend(ctx.storage.list_docs_by_path_suffix(suffix).await?);
        }
    }
    if rows.is_empty() {
        rows.extend(lookup::moved(ctx, &rel).await?);
    }
    let mut rows: Vec<(Fit, DocSummary)> = rows.into_iter().map(|r| (EXACT, r)).collect();
    if rows.is_empty() && rel.contains('/') {
        // A path as another machine, container or folder sees it: the corpus is
        // mounted somewhere else there, so only the end of the path is the same.
        // The file name alone is enough only when it says something: every
        // folder has a README.
        let stem = file
            .rsplit_once('.')
            .map_or(file.as_str(), |(stem, _)| stem);
        let enough = if is_joined_name(stem) { 1 } else { 2 };
        let same_name = ctx.storage.list_docs_by_path_suffix(file).await?;
        rows = same_name
            .into_iter()
            .map(|row| (shared_end(&row.path, &rel), row))
            .filter(|(shared, _)| *shared >= enough)
            .collect();
        rows.sort_by_key(|(shared, _)| std::cmp::Reverse(*shared));
    }
    // One more than are shown, so that `more` can be said. The rows by name are
    // slim; the whole ones know when the file changed.
    rows.truncate(MAX_THINGS + 1);
    for (_, row) in &mut rows {
        if let Some(whole) = ctx.storage.get_by_id(row.id.clone()).await? {
            *row = whole;
        }
    }
    Ok(rows)
}

/// How many parts two paths have in common, counted from the end.
fn shared_end(a: &str, b: &str) -> usize {
    let pairs = a.rsplit('/').zip(b.rsplit('/'));
    pairs.take_while(|(a, b)| a == b && !a.is_empty()).count()
}

fn document(kb: &KbName, row: DocSummary, section: Option<&str>) -> FoundThing {
    let memory = row
        .kb_category
        .as_deref()
        .is_some_and(|c| c.starts_with("memory-") && c != MEMORY_SESSION_CATEGORY);
    let file = row.path.rsplit('/').next().unwrap_or_default();
    let reference = FoundRef::Document {
        kb: Some(kb.clone()),
        id: row.id.clone(),
        section: section.map(str::to_string),
    };
    FoundThing {
        kind: if memory {
            FoundKind::Memory
        } else {
            FoundKind::Document
        },
        reference: reference.to_string(),
        title: shown(&row.title, file),
        id: row.id,
        kb: Some(kb.to_string()),
        board: None,
        place: section.map(str::to_string),
        project: None,
        tool: None,
        at_unix: row.mtime_unix.or(row.indexed_at_unix),
        parent: None,
        set_aside: false,
    }
}

// --- conversations -----------------------------------------------------------

fn conversation(look: &Lookup<'_>, kb: &KbName, row: SessionRow, turn: Option<&str>) -> FoundThing {
    let names = look.state.session_names.seen();
    let mut session = SessionOut::named(kb.as_str(), row, &names);
    session.name_project(&look.rule);
    let reference = FoundRef::Conversation {
        id: session.session_id.clone(),
        turn: turn.map(str::to_string),
    };
    FoundThing {
        kind: FoundKind::Conversation,
        reference: reference.to_string(),
        title: shown(&session.display_name, &session.session_id),
        id: session.session_id,
        kb: Some(kb.to_string()),
        board: None,
        place: turn.map(str::to_string),
        project: session.project,
        tool: Some(session.harness).filter(|h| !h.is_empty()),
        at_unix: Some(session.ended_at.max(session.started_at)).filter(|at| *at > 0),
        parent: session.parent_session_id,
        set_aside: false,
    }
}

/// The session with this id. One session can be in two corpora; it is one page,
/// so the first corpus speaks for it.
async fn by_session_id(
    look: &Lookup<'_>,
    id: &str,
    turn: Option<&str>,
    answer: &mut LookupAllResponse,
) {
    type Row = Result<Option<SessionRow>, QueryErrorClass>;
    let mut futs: Vec<CorpusFut<'_, (&KbName, Row)>> = Vec::new();
    for (name, ctx) in look.state.session_kbs() {
        futs.push(Box::pin(async move {
            (name, look.in_time(session_of(ctx, id)).await)
        }));
    }
    let mut found = None;
    for (name, row) in buffered_join(futs, look.state.fanout_cap).await {
        match row {
            Ok(row) => {
                found = found.or_else(|| row.map(|row| conversation(look, name, row, turn)));
            }
            Err(class) => answer.missed(name.as_str(), "lookup.sessions", class),
        }
    }
    answer.hits.extend(found);
}

/// The newest capture of a session, or the last part of a long one whose first
/// part is gone.
async fn session_of(ctx: &KbContext, id: &str) -> kb_core::Result<Option<SessionRow>> {
    if let Some(row) = ctx.storage.sessions_get(id.to_string()).await? {
        return Ok(Some(row));
    }
    match ctx.storage.sessions_chain(id.to_string()).await?.pop() {
        Some(part) => ctx.storage.sessions_get(part.session_id).await,
        None => Ok(None),
    }
}

/// The sessions whose id begins with `start`: those a person started before
/// their helpers, then the last active first.
async fn by_beginning(look: &Lookup<'_>, start: &str, answer: &mut LookupAllResponse) {
    type Rows = Result<(bool, Vec<SessionRow>), QueryErrorClass>;
    let mut futs: Vec<CorpusFut<'_, (&KbName, Rows)>> = Vec::new();
    for (name, ctx) in look.state.session_kbs() {
        futs.push(Box::pin(async move {
            (name, look.in_time(beginning_with(ctx, start)).await)
        }));
    }
    let mut found: Vec<(&KbName, SessionRow)> = Vec::new();
    for (name, rows) in buffered_join(futs, look.state.fanout_cap).await {
        match rows {
            Ok((full, rows)) => {
                answer.more |= full;
                found.extend(rows.into_iter().map(|row| (name, row)));
            }
            Err(class) => answer.missed(name.as_str(), "lookup.sessions", class),
        }
    }
    for (name, row) in main_first(found).into_iter().take(MAX_CONVERSATIONS + 1) {
        answer.hits.push(conversation(look, name, row, None));
    }
    answer.cut(MAX_CONVERSATIONS);
}

/// The rows of one corpus for [`by_beginning`]; `true` when there may be more.
async fn beginning_with(ctx: &KbContext, start: &str) -> kb_core::Result<(bool, Vec<SessionRow>)> {
    let ids = ctx
        .storage
        .sessions_ids_with_prefix(start.to_string(), START_SCAN)
        .await?;
    let full = ids.len() >= START_SCAN as usize;
    let ids = ids.into_iter().map(|(id, _, _)| id).collect();
    Ok((full, ctx.storage.sessions_get_many(ids).await?))
}

/// The order of [`by_beginning`], each session once: the parts of a long one
/// share their beginning, and so do its copies in two corpora.
fn main_first(mut found: Vec<(&KbName, SessionRow)>) -> Vec<(&KbName, SessionRow)> {
    found.sort_by(|(_, a), (_, b)| {
        let helper = |s: &SessionRow| s.parent_session_id.is_some();
        helper(a)
            .cmp(&helper(b))
            .then_with(|| b.ended_at.cmp(&a.ended_at))
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    let mut seen = HashSet::new();
    found.retain(|(_, s)| {
        let whole = s.segment_of.as_ref().unwrap_or(&s.session_id);
        seen.insert(whole.clone())
    });
    found
}

// --- terminals ---------------------------------------------------------------

/// The terminal while it is open, then the conversations that ran in it, the
/// last active first. `admitted`: the gate of the terminal tier let the caller
/// in; without it nothing the runner or the terminal tier knows is used.
async fn by_terminal(look: &Lookup<'_>, id: &str, admitted: bool, answer: &mut LookupAllResponse) {
    // The page's own grammar is wider than an id can be.
    if !kb_core::filestore::valid_term_id(id) {
        return;
    }
    let known = if admitted {
        open_terms::last_known(look.state, id)
    } else {
        answer.not_asked.push("terminals");
        None
    };
    // Side by side, and done before the time is: neither a busy runner nor one
    // slow corpus may cost what the others found.
    let until = look.deadline.map(|deadline| deadline - ROWS_WAIT);
    let is_open = async {
        if !admitted {
            return Ok(false);
        }
        // The refusal of a runner is a whole response; only that it failed counts.
        let asked = async { terminal_exists(look.state, id).await.map_err(|_| ()) };
        match within_deadline(until, asked).await {
            Ok(Ok(open)) => Ok(open),
            Ok(Err(())) => Err(QueryErrorClass::Other),
            Err(()) => Err(QueryErrorClass::Timeout),
        }
    };
    let (is_open, (mut ran, late)) =
        tokio::join!(is_open, sessions_of_terminal(look.state, id, until));
    match is_open {
        Ok(true) => {
            let label = known.as_ref().and_then(|t| t.label.as_deref());
            let cwd = known.as_ref().and_then(|t| t.cwd.as_deref());
            let project = live_project(look.state, cwd);
            let name = project.clone().unwrap_or_else(|| format!("Terminal {id}"));
            answer.hits.push(FoundThing {
                kind: FoundKind::Terminal,
                reference: FoundRef::Terminal { id: id.to_string() }.to_string(),
                id: id.to_string(),
                title: shown(label.unwrap_or_default(), &name),
                kb: None,
                board: None,
                place: None,
                project,
                tool: known.as_ref().and_then(|t| t.harness.clone()),
                at_unix: known.as_ref().and_then(|t| t.started_unix),
                parent: None,
                set_aside: false,
            });
        }
        Ok(false) => {}
        Err(class) => answer.missed("terminals", "lookup.terminals", class),
    }
    for part in late {
        answer.missed(&part.kb, "lookup.sessions", part.error_class);
    }
    // A run without anybody at it inherits the terminal of the agent that
    // started it. It counts only when nothing else ran there.
    if ran.iter().any(|s| !s.one_shot) {
        ran.retain(|s| !s.one_shot);
    }
    // Captures made before kb kept the terminal in them do not name it.
    if ran.is_empty() {
        if let Some(id) = known.and_then(|t| t.session_id) {
            by_session_id(look, &id, None, answer).await;
        }
        return;
    }
    let room = MAX_CONVERSATIONS - answer.hits.len();
    answer.more |= ran.len() > room;
    // Each from the corpus that named it, so no other one is waited for.
    for s in ran.iter().take(room) {
        let corpus = look.state.kbs.iter().find(|(kb, _)| kb.as_str() == s.kb);
        let Some((kb, ctx)) = corpus else { continue };
        match look.in_time(session_of(ctx, &s.session_id)).await {
            Ok(row) => {
                let row = row.map(|row| conversation(look, kb, row, None));
                answer.hits.extend(row);
            }
            Err(class) => answer.missed(&s.kb, "lookup.sessions", class),
        }
    }
}

// --- boards ------------------------------------------------------------------

/// The post with this number, also a closed, dropped or archived one. Its line
/// is the one that has the number, not a later edit of it.
async fn by_number(look: &Lookup<'_>, board: &SlateSlug, seq: u64, answer: &mut LookupAllResponse) {
    let (paths, slug) = (look.state.paths.clone(), board.clone());
    let read = async {
        tokio::task::spawn_blocking(move || crate::routes::slates::find_post(&paths, &slug, seq))
            .await
            .unwrap_or_else(|e| Err(kb_core::Error::Internal(anyhow::anyhow!("board read: {e}"))))
    };
    let post = match look.in_time(read).await {
        Ok(Some(post)) => post,
        Ok(None) => return,
        Err(class) => return answer.missed(board.as_str(), "lookup.boards", class),
    };
    let reference = FoundRef::Post {
        board: board.clone(),
        seq,
    };
    answer.hits.push(FoundThing {
        kind: FoundKind::Post,
        reference: reference.to_string(),
        id: seq.to_string(),
        title: shown(&post.line, &format!("#{seq}")),
        kb: None,
        board: Some(board.to_string()),
        place: None,
        project: None,
        tool: Some(post.prov.harness)
            .filter(|h| post.prov.origin != Origin::Human && !h.is_empty()),
        at_unix: Some(post.at),
        parent: None,
        set_aside: false,
    });
}

/// `text` as the title of a row: one line, its secrets removed, not too long.
/// `otherwise` when nothing is left of it.
fn shown(text: &str, otherwise: &str) -> String {
    // A prompt can stand in for a title. The cut before the scrub is far behind
    // the one after it, so half a secret is never what remains.
    let start: String = text.chars().take(TITLE_CHARS * 20).collect();
    let line = kb_core::invisible::one_line(&start);
    let line = kb_core::session_scrub::scrub_text(line.trim()).map(|(line, _)| line);
    match line.as_deref().map(str::trim) {
        None | Some("") => otherwise.to_string(),
        Some(line) => truncate_chars_ellipsis(line, TITLE_CHARS),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    #[test]
    fn a_link_may_be_longer_than_a_question() {
        let text = |n: usize| format!(r#"{{"text": "{}"}}"#, "x".repeat(n));
        assert!(question(text(MAX_CHARS).as_bytes()).is_ok());
        for refused in [
            text(MAX_CHARS + 1),
            text(0),
            "{}".to_string(),
            r#"{"text": "x", "kb": "notes"}"#.to_string(),
        ] {
            let status = question(refused.as_bytes()).err().map(|r| r.status());
            assert_eq!(status, Some(StatusCode::BAD_REQUEST));
        }
    }

    #[test]
    fn paths_are_compared_by_whole_parts_from_the_end() {
        assert_eq!(
            shared_end("/srv/notes/ops/plan.md", "home/x/notes/ops/plan.md"),
            3
        );
        assert_eq!(shared_end("/srv/notes/ops/plan.md", "x/shops/plan.md"), 1);
        assert_eq!(shared_end("/plan.md", "/plan.md"), 1);
        assert_eq!(shared_end("/a/b.md", "/a/c.md"), 0);
    }

    #[test]
    fn a_title_is_one_short_line_without_secrets() {
        let key = concat!("AKIA", "ABCDEFGHIJKLMNOP");
        let line = shown(&format!("deploy\nwith {key} now"), "-");
        assert!(line.starts_with("deploy with "), "{line}");
        assert!(!line.contains(key), "{line}");
        assert_eq!(shown(" \n ", "plan.md"), "plan.md");
        assert!(shown(&"x".repeat(5_000), "-").chars().count() <= TITLE_CHARS + 1);
    }

    #[test]
    fn late_or_failed_parts_and_cut_lists_are_said() {
        let thing = |n: u32| FoundThing {
            kind: FoundKind::Document,
            reference: n.to_string(),
            id: n.to_string(),
            title: n.to_string(),
            kb: None,
            board: None,
            place: None,
            project: None,
            tool: None,
            at_unix: None,
            parent: None,
            set_aside: false,
        };
        let mut answer = LookupAllResponse::default();
        answer.hits.extend((0..3).map(thing));
        answer.cut(3);
        assert!(!answer.more);
        answer.cut(2);
        for _ in 0..2 {
            answer.missed("notes", "lookup.documents", QueryErrorClass::Timeout);
        }
        let said = serde_json::to_value(&answer).unwrap();
        assert_eq!(said["more"], true);
        assert_eq!(said["hits"].as_array().unwrap().len(), 2);
        assert_eq!(said["degraded"].as_array().unwrap().len(), 1);
        assert_eq!(said["degraded"][0]["kb"], "notes");
        assert_eq!(said["degraded"][0]["error_class"], "timeout");
    }
}
