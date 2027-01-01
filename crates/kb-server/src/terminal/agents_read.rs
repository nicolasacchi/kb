//! `GET /api/terms/{id}/agents` (`kb-agents/1`) and
//! `GET /api/terms/{id}/agents/{agent}/tail` (AGENTS): who works for this
//! terminal's session, and the turns of one of them.
//!
//! **The gate** is `gate::gate_read`, the FIRST statement of each handler, as
//! for the live tail (`conv_tail`): the tier enabled, the intent header, no
//! token callers, no loopback bypass. A refused or malformed request never
//! dials the runner. There is no CLI verb, and neither the reader nor the guest
//! Host has a way here.
//!
//! **Binding.** The session is the live registry's VERIFIED one for this
//! terminal, never the cwd hint and never a client value.
//!
//! **What a client may name.** The turns of an agent and what `agents_about`
//! says of one are the reads near the tail that take a name from the client. All
//! of them go through [`named_agent`]: a pair of run and agent is accepted only
//! when the runner's listing for this terminal's verified session, made for this
//! request or at most 2 s before, holds exactly that pair ([`Held::side_of`]).
//! Anything else is 404 and no file is read for it. This is
//! kept out of `conv_tail::bound_tail`, which the guest tier calls: a guest gets
//! the session's own turns and has no way to name an agent.
//!
//! **What leaves.** The runner answers file names and raw bytes; it interprets
//! nothing. Transcripts and journals go through the secrets scrub before they are
//! parsed. `agents_facts` keeps facts, short names and one sentence of an
//! agent's answer or error, and scrubs each text it keeps, whatever file it is
//! from. No request, no whole answer and no whole error is on the list: those
//! are for one agent at a time (`agents_about`), behind the same gate and the
//! same check of the name. The turns of one agent go through the live
//! tail's own [`Entry`], with the same scrub and the same interpreter. Nothing
//! is stored, no event is sent, and the log line has ids and counts.
//!
//! **Cost.** One listing in 2 s per terminal; polls of one terminal wait for
//! each other. A file is read only when it changed, from where the last read
//! ended, and at most 8 MiB are read per listing. So the figures of a session
//! with many agents fill in over a few polls (`partial`), and until then they
//! are absent. The facts of 8 terminals and the turns of 4 agents are kept, in a
//! cache of their own: a reader of agents never pushes out a terminal's tail.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Response};
use axum::response::IntoResponse;
use axum::Extension;
use serde::Deserialize;

use crate::middleware::Identity;
use crate::routes::terms::{bad_request, no_store, not_found, runner_for};
use crate::state::KbHandles;
use crate::terminal::agents::{
    TermAgentRef, TermAgentTailAnswer, TermAgentsAnswer, TermAgentsReason,
};
use crate::terminal::agents_about::About;
use crate::terminal::agents_facts::{is_token, AgentFacts, Held, JournalFacts, RunFacts, Wanted};
use crate::terminal::binding::is_valid_term_id;
use crate::terminal::conv_tail::{refresh, Source};
use crate::terminal::conv_tail_cache::{
    ConvTailCache, Entry, TailAnswer, REASON_NOT_FOUND, REASON_UNAVAILABLE, REASON_UNBOUND,
    REASON_UNSUPPORTED_HARNESS,
};
use crate::terminal::gate::gate_read;
use crate::terminal::runner_client::UnixRunner;
use crate::terminal::wire::{
    FsAgentsData, FsSide, FsTailData, Harness, RunnerReply, RunnerRequest,
};

/// What an old runner's `bad-request` message contains (serde's words for an op
/// it does not know).
const UNKNOWN_OP_MARKER: &str = "unknown variant `fs_agents`";
/// The files are listed at most this often per terminal.
const MIN_LIST_INTERVAL: Duration = Duration::from_secs(2);
/// Most bytes read after one listing.
pub(crate) const READ_BUDGET: u64 = 8 * 1024 * 1024;
/// What one read costs at least, so that many small files are bounded too.
pub(crate) const READ_COST_MIN: u64 = 64 * 1024;
/// How much is asked for when a file turns out to be another than the listed
/// one: that answer is not used.
pub(crate) const WINDOW_UNUSED: u64 = 1;
/// How many terminals' facts are kept.
const BOOK_CAPACITY: usize = 8;
/// How many agents' turns are kept.
const TAIL_CAPACITY: usize = 4;
/// How many agents are kept as `agents_about` tells them.
const ABOUT_CAPACITY: usize = 4;

/// One terminal: its session, the last listing and what was read.
#[derive(Default)]
struct Slot {
    sid: String,
    held: Held,
    listed: Option<Instant>,
    listed_unix: i64,
    /// The files of the last listing were read as far as the budget went.
    read: bool,
    failure: Option<TermAgentsReason>,
}

type Shared<T> = Arc<tokio::sync::Mutex<T>>;

/// The values used last, by key. The lock of each makes the polls of one key
/// wait for each other.
struct Recent<T> {
    /// Least recently used first.
    slots: Mutex<VecDeque<(String, Shared<T>)>>,
    capacity: usize,
}

impl<T: Default> Recent<T> {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            slots: Mutex::new(VecDeque::new()),
            capacity,
        }
    }

    /// The slot of `key`, marked as used last.
    fn slot(&self, key: &str) -> Shared<T> {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        let at = slots.iter().position(|(k, _)| k == key);
        let slot = at
            .and_then(|i| slots.remove(i))
            .map(|(_, slot)| slot)
            .unwrap_or_default();
        slots.push_back((key.to_string(), slot.clone()));
        while slots.len() > self.capacity {
            slots.pop_front();
        }
        slot
    }

    fn len(&self) -> usize {
        self.slots.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

/// What is known of the agents of the terminals somebody looks at. In memory
/// only.
pub struct AgentsBook {
    terms: Recent<Slot>,
    tails: ConvTailCache,
    abouts: Recent<About>,
}

impl Default for AgentsBook {
    fn default() -> Self {
        Self {
            terms: Recent::with_capacity(BOOK_CAPACITY),
            tails: ConvTailCache::with_capacity(TAIL_CAPACITY),
            abouts: Recent::with_capacity(ABOUT_CAPACITY),
        }
    }
}

impl std::fmt::Debug for AgentsBook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentsBook")
            .field("terms", &self.terms.len())
            .field("tails", &self.tails)
            .field("abouts", &self.abouts.len())
            .finish()
    }
}

impl AgentsBook {
    /// What is known about one agent.
    pub(crate) fn about(&self, key: &str) -> Shared<About> {
        self.abouts.slot(key)
    }
}

/// `?run=` only.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentsQuery {
    /// Send the agents of this run too.
    run: Option<String>,
}

/// `?run=&cursor=` only.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentTailQuery {
    /// The run the agent is listed under.
    run: Option<String>,
    /// The `cursor` of the caller's last answer.
    cursor: Option<String>,
}

/// The session a terminal is bound to, as the live row names it.
pub(crate) struct Bound {
    pub harness: Harness,
    pub sid: String,
    pub cwd: String,
}

/// The VERIFIED binding of `term`, or why it has no agents to show.
fn bound(
    state: &KbHandles,
    term: &str,
    now_unix: i64,
) -> Result<Bound, (TermAgentsReason, Option<String>)> {
    let Some((row, _, _)) = state.live_registry.session_for_term(term, now_unix) else {
        return Err((TermAgentsReason::Unbound, None));
    };
    let harness = match row.harness.as_str() {
        "claude" => Harness::Claude,
        "omp" => Harness::Omp,
        _ => {
            return Err((TermAgentsReason::UnsupportedHarness, Some(row.session_id)));
        }
    };
    Ok(Bound {
        harness,
        sid: row.session_id.clone(),
        cwd: row.cwd.clone().unwrap_or_default(),
    })
}

/// An agent's name as a client may send it: what the runner takes as a part of a
/// file name.
fn is_agent_name(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && !s.starts_with('.')
        && !s.chars().any(|c| c == '/' || c == '\\' || c.is_control())
}

/// `GET /api/terms/{id}/agents`.
pub async fn agents(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    query: Result<Query<AgentsQuery>, QueryRejection>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    if !is_valid_term_id(&id) {
        return bad_request("invalid terminal id");
    }
    let Ok(Query(AgentsQuery { run })) = query else {
        return bad_request("invalid query");
    };
    if !run.as_deref().is_none_or(is_token) {
        return bad_request("invalid run id");
    }
    let answer = agents_of(&state, &id, run.as_deref()).await;
    no_store(axum::Json(answer).into_response())
}

async fn agents_of(state: &Arc<KbHandles>, term: &str, asked: Option<&str>) -> TermAgentsAnswer {
    let now_unix = chrono::Utc::now().timestamp();
    let session = match bound(state, term, now_unix) {
        Ok(session) => session,
        Err((reason, sid)) => return TermAgentsAnswer::unavailable(reason, sid, now_unix),
    };
    agents_in(state, term, session, asked).await
}

/// The agents of `session`, which runs in `term`, or ran in it when the machine
/// stopped ([`super::restart_api`]). Never a session a client named.
pub(super) async fn agents_in(
    state: &Arc<KbHandles>,
    term: &str,
    session: Bound,
    asked: Option<&str>,
) -> TermAgentsAnswer {
    let slot = state.terminals.agents.terms.slot(term);
    let mut slot = slot.lock().await;
    let runner = runner_for(state).await;
    list(&runner, &mut slot, &session).await;
    if let Some(reason) = slot.failure {
        return TermAgentsAnswer::unavailable(reason, Some(session.sid), slot.listed_unix);
    }
    if !slot.read {
        let bytes = read_due(&runner, &mut slot, &session, asked).await;
        slot.read = true;
        // The audit line: ids and counts, never a name or a line.
        tracing::debug!(term = %term, bytes, "agents read");
    }
    slot.held.answer(&session.sid, slot.listed_unix, asked)
}

/// Bring the listing of `slot` up to date: at most one in
/// [`MIN_LIST_INTERVAL`], and a fresh start for another session.
async fn list(runner: &UnixRunner, slot: &mut Slot, session: &Bound) {
    let omp = session.harness == Harness::Omp;
    if slot.sid != session.sid || slot.held.omp != omp {
        *slot = Slot {
            sid: session.sid.clone(),
            held: Held::new(omp),
            ..Slot::default()
        };
    }
    let now = Instant::now();
    if slot
        .listed
        .is_some_and(|at| now.saturating_duration_since(at) < MIN_LIST_INTERVAL)
    {
        return;
    }
    let req = RunnerRequest::FsAgents {
        harness: session.harness,
        session_id: session.sid.clone(),
        cwd: session.cwd.clone(),
    };
    let listed = match runner.call(&req).await {
        Ok(RunnerReply::Ok { data }) => {
            serde_json::from_value::<FsAgentsData>(data).map_err(|_| TermAgentsReason::Unavailable)
        }
        Ok(RunnerReply::Err { code, message }) => Err(refusal(&code, &message)),
        Err(_) => Err(TermAgentsReason::Unavailable),
    };
    slot.listed = Some(Instant::now());
    slot.listed_unix = chrono::Utc::now().timestamp();
    slot.read = false;
    slot.failure = match listed {
        Ok(data) => {
            slot.held.list(data.files, data.more);
            None
        }
        Err(reason) => Some(reason),
    };
}

fn refusal(code: &str, message: &str) -> TermAgentsReason {
    match code {
        "bad-request" if message.contains(UNKNOWN_OP_MARKER) => TermAgentsReason::RunnerTooOld,
        "not-found" => TermAgentsReason::NotFound,
        _ => TermAgentsReason::Unavailable,
    }
}

/// Read what changed, up to the budget. The journals first and alone: they say
/// which agents still have something to tell.
async fn read_due(
    runner: &UnixRunner,
    slot: &mut Slot,
    session: &Bound,
    asked: Option<&str>,
) -> u64 {
    let mut left = READ_BUDGET;
    for journals in [true, false] {
        for wanted in slot.held.wanted(slot.listed_unix, asked) {
            if journals != matches!(wanted, Wanted::Journal(_)) {
                continue;
            }
            if left == 0 {
                break;
            }
            if read_file(runner, &mut slot.held, session, &wanted, &mut left)
                .await
                .is_err()
            {
                // The runner is gone: the answer has what is known so far.
                return READ_BUDGET - left;
            }
        }
    }
    READ_BUDGET - left
}

/// The runner did not answer; asking for the next file is no use.
struct RunnerGone;

/// Read one listed file from where the last read ended to its end, or until
/// `left` is used up. A file that cannot be read is given up until it changes.
async fn read_file(
    runner: &UnixRunner,
    held: &mut Held,
    session: &Bound,
    wanted: &Wanted,
    left: &mut u64,
) -> Result<(), RunnerGone> {
    let Some(inode) = held.file(wanted).map(|f| f.inode) else {
        return Ok(());
    };
    let side = match wanted {
        Wanted::Run(run) => Some(FsSide::Run { run: run.clone() }),
        Wanted::Journal(run) => Some(FsSide::Journal { run: run.clone() }),
        Wanted::Agent((run, id)) => held.side_of(run.as_deref(), id),
    };
    let Some(side) = side else {
        return Ok(());
    };
    loop {
        let read = match wanted {
            Wanted::Run(_) => None,
            Wanted::Journal(run) => held.journals.get(run).map(|r| (r.inode, r.offset)),
            Wanted::Agent(key) => held.agents.get(key).map(|r| (r.inode, r.offset)),
        };
        let from = read.filter(|(i, _)| *i == inode).map_or(0, |(_, at)| at);
        let req = RunnerRequest::FsTail {
            harness: session.harness,
            session_id: session.sid.clone(),
            cwd: session.cwd.clone(),
            from: Some(from),
            inode: Some(inode),
            max_bytes: Some(WINDOW_UNUSED),
            side: Some(side.clone()),
        };
        let data = match runner.call(&req).await {
            Ok(RunnerReply::Ok { data }) => match serde_json::from_value::<FsTailData>(data) {
                Ok(data) => data,
                Err(_) => return Ok(()),
            },
            Ok(RunnerReply::Err { code, .. }) => {
                if matches!(code.as_str(), "not-found" | "not-a-file" | "too-large") {
                    held.give_up(wanted);
                }
                return Ok(());
            }
            Err(_) => return Err(RunnerGone),
        };
        *left = left.saturating_sub((data.lines.len() as u64).max(READ_COST_MIN));
        if data.truncated_restart {
            // Another file than the listed one: the next listing has it.
            return Ok(());
        }
        let nothing_new = data.lines.is_empty() && !data.fragment_dropped;
        let whole = data.next_offset >= data.size || nothing_new;
        fold(held, wanted, inode, data, !whole).await;
        if whole || *left == 0 {
            return Ok(());
        }
    }
}

/// Run `add` over `lines` off the async workers: scrubbing and parsing half a
/// megabyte is CPU work. `None` when it failed; the facts are then gone.
async fn blocking<T: Send + 'static>(
    mut facts: T,
    lines: String,
    add: fn(&mut T, &str),
) -> Option<T> {
    tokio::task::spawn_blocking(move || {
        add(&mut facts, &lines);
        facts
    })
    .await
    .ok()
}

/// Fold what was read into the facts of its file. Facts that got lost on the way
/// are not put back, so the file is read again from its start.
async fn fold(held: &mut Held, wanted: &Wanted, inode: u64, data: FsTailData, behind: bool) {
    let (offset, size) = (data.next_offset, data.size);
    match wanted {
        Wanted::Run(run) => {
            let parse: fn(&mut Option<RunFacts>, &str) = |facts, text| {
                *facts = RunFacts::parse(text);
            };
            if let Some(facts) = blocking(None, data.lines, parse).await {
                let read = held.runs.entry(run.clone()).or_default();
                read.inode = inode;
                read.facts = facts;
                read.advance(offset, size, behind);
            }
        }
        Wanted::Journal(run) => {
            let read = held.journals.remove(run).filter(|r| r.inode == inode);
            let mut read = read.unwrap_or_default();
            let facts = std::mem::take(&mut read.facts);
            if let Some(facts) = blocking(facts, data.lines, JournalFacts::ingest).await {
                read.inode = inode;
                read.facts = facts;
                read.advance(offset, size, behind);
                held.journals.insert(run.clone(), read);
            }
        }
        Wanted::Agent(key) => {
            let read = held.agents.remove(key).filter(|r| r.inode == inode);
            let mut read = read.unwrap_or_default();
            let facts = std::mem::take(&mut read.facts);
            let add: fn(&mut AgentFacts, &str) = if held.omp {
                |facts, lines| facts.ingest(true, lines)
            } else {
                |facts, lines| facts.ingest(false, lines)
            };
            if let Some(facts) = blocking(facts, data.lines, add).await {
                read.inode = inode;
                read.facts = facts;
                read.advance(offset, size, behind);
                held.agents.insert(key.clone(), read);
            }
        }
    }
}

/// The live tail's word for the same reason. An old runner has none there: the
/// list is where the operator is told to update it.
fn tail_reason(reason: TermAgentsReason) -> &'static str {
    match reason {
        TermAgentsReason::Unbound => REASON_UNBOUND,
        TermAgentsReason::UnsupportedHarness => REASON_UNSUPPORTED_HARNESS,
        TermAgentsReason::NotFound => REASON_NOT_FOUND,
        TermAgentsReason::RunnerTooOld | TermAgentsReason::Unavailable => REASON_UNAVAILABLE,
    }
}

fn respond_tail(answer: &TailAnswer, as_of_unix: i64) -> Response<Body> {
    let body = TermAgentTailAnswer::new(answer, as_of_unix);
    no_store(axum::Json(body).into_response())
}

/// `GET /api/terms/{id}/agents/{agent}/tail`.
pub async fn agent_tail(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path((id, agent)): Path<(String, String)>,
    query: Result<Query<AgentTailQuery>, QueryRejection>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    let query = query.ok().map(|Query(q)| (q.run, q.cursor));
    let (named, cursor) = match named_agent(&state, id, agent, query).await {
        Ok(named) => named,
        Err(NoAgent::Refused(response)) => return *response,
        Err(NoAgent::Unavailable { reason, sid, as_of }) => {
            let answer = TailAnswer::unavailable(tail_reason(reason), sid);
            return respond_tail(&answer, as_of);
        }
    };
    let slot = state.terminals.agents.tails.slot(&named.key());
    let Named {
        term: id,
        session,
        runner,
        side,
        ..
    } = named;
    let mut entry = slot.lock().await;
    let now = Instant::now();
    let omp = session.harness == Harness::Omp;
    if entry.sid() != session.sid || entry.idle_expired(now) || entry.is_omp() != omp {
        *entry = if omp {
            Entry::new_omp(&session.sid, &session.cwd)
        } else {
            Entry::new(&session.sid)
        };
    }
    if entry.read_due(now) {
        let source = Source {
            harness: session.harness,
            sid: &session.sid,
            cwd: &session.cwd,
            side: Some(&side),
        };
        // No capture is joined, so nothing asks for a longer first window.
        let r = refresh(&runner, &mut entry, source, None).await;
        entry.mark_read(Instant::now(), chrono::Utc::now().timestamp());
        entry.set_failure(r.failure);
        tracing::debug!(
            term = %id,
            bytes = r.bytes,
            outcome = r.outcome,
            "agent tail polled"
        );
    }
    if let Some(reason) = entry.failure() {
        let answer = TailAnswer::unavailable(reason, Some(session.sid));
        return respond_tail(&answer, entry.read_unix());
    }
    let answer = entry.compose_since(None, cursor.as_deref());
    respond_tail(&answer, entry.read_unix())
}

/// The agent that a client named, after every check that stands before a read.
pub(crate) struct Named {
    pub term: String,
    pub run: Option<String>,
    pub agent: String,
    pub session: Bound,
    pub runner: UnixRunner,
    pub side: FsSide,
    /// The file as it was listed.
    pub inode: u64,
    pub size: u64,
}

impl Named {
    /// The key of what is kept of it. Neither a terminal id nor a run id has a
    /// slash in it.
    pub(crate) fn key(&self) -> String {
        let run = self.run.as_deref().unwrap_or_default();
        format!("{}/{run}/{}", self.term, self.agent)
    }
}

/// Why a request that names an agent has no agent.
pub(crate) enum NoAgent {
    /// Malformed, or not in the listing.
    Refused(Box<Response<Body>>),
    /// An expected state, which is an answer.
    Unavailable {
        reason: TermAgentsReason,
        sid: Option<String>,
        as_of: i64,
    },
}

/// The one way from a name in a request to an agent, for every route that takes
/// one: the ids, the VERIFIED binding, the listing. The caller has gone through
/// `gate_read` before. `query`: the run and what else the route takes, `None`
/// when it is malformed.
pub(crate) async fn named_agent<Q>(
    state: &Arc<KbHandles>,
    term: String,
    agent: String,
    query: Option<(Option<String>, Q)>,
) -> Result<(Named, Q), NoAgent> {
    let refused = |response: Response<Body>| Err(NoAgent::Refused(Box::new(response)));
    if !is_valid_term_id(&term) {
        return refused(bad_request("invalid terminal id"));
    }
    let Some((run, rest)) = query else {
        return refused(bad_request("invalid query"));
    };
    if !is_agent_name(&agent) || !run.as_deref().is_none_or(is_token) {
        return refused(bad_request("invalid agent or run id"));
    }
    let now_unix = chrono::Utc::now().timestamp();
    let session = match bound(state, &term, now_unix) {
        Ok(session) => session,
        Err((reason, sid)) => {
            return Err(NoAgent::Unavailable {
                reason,
                sid,
                as_of: now_unix,
            });
        }
    };
    let runner = runner_for(state).await;
    let listed = listed_agent(state, &runner, &term, &session, run.as_deref(), &agent).await;
    let (side, inode, size) = match listed {
        Ok(Some(found)) => found,
        Ok(None) => return refused(not_found("no such agent of this session")),
        Err((reason, as_of)) => {
            return Err(NoAgent::Unavailable {
                reason,
                sid: Some(session.sid),
                as_of,
            });
        }
    };
    let named = Named {
        term,
        run,
        agent,
        session,
        runner,
        side,
        inode,
        size,
    };
    Ok((named, rest))
}

/// What the journal of the agent's run says about whose results it works on.
pub(crate) enum Quoted {
    /// This, and it stays so.
    Known(Vec<TermAgentRef>),
    /// Nothing to say, at least until the journal grows.
    Nothing,
    /// More of the journal is still to be read.
    Unread,
}

/// Read what is new in the journal of the agent's run, while `more` allows it,
/// and look for the results in it that `request` quotes. Answers how far the
/// journal is read, too.
pub(crate) async fn quoted_results(
    state: &KbHandles,
    named: &Named,
    request: &str,
    operator: Option<&str>,
    mut more: impl FnMut(u64) -> bool,
) -> (Quoted, u64) {
    let Some(run) = named.run.as_deref() else {
        return (Quoted::Nothing, 0);
    };
    let slot = state.terminals.agents.terms.slot(&named.term);
    let mut slot = slot.lock().await;
    if slot.sid != named.session.sid {
        // Another session took the terminal: the next poll sees it.
        return (Quoted::Nothing, 0);
    }
    let held = &mut slot.held;
    let wanted = Wanted::Journal(run.to_string());
    let place = |held: &Held| held.journals.get(run).map(|r| (r.inode, r.offset));
    let mut stuck = false;
    while !stuck && held.journal_due(run) {
        let before = place(held);
        // Used up after one read, so that `more` is asked between two of them.
        let mut one_read = 1;
        let read = read_file(&named.runner, held, &named.session, &wanted, &mut one_read).await;
        let got = place(held).map_or(0, |(_, to)| to);
        let from = before.map_or(0, |(_, at)| at);
        stuck = read.is_err() || place(held) == before;
        if !more(got.saturating_sub(from)) {
            break;
        }
    }
    let offset = place(held).map_or(0, |(_, at)| at);
    match held.quoted_in(run, &named.agent, request, operator) {
        Some(refs) => (Quoted::Known(refs), offset),
        None if held.journal_due(run) && !stuck => (Quoted::Unread, offset),
        None => (Quoted::Nothing, offset),
    }
}

/// The file of the agent a client named, when the current listing of this
/// terminal's session holds exactly that pair of run and agent, with its inode
/// and size there; `None` when it does not. The one check between a client's
/// name and a read.
async fn listed_agent(
    state: &KbHandles,
    runner: &UnixRunner,
    term: &str,
    session: &Bound,
    run: Option<&str>,
    agent: &str,
) -> Result<Option<(FsSide, u64, u64)>, (TermAgentsReason, i64)> {
    let slot = state.terminals.agents.terms.slot(term);
    let mut slot = slot.lock().await;
    list(runner, &mut slot, session).await;
    if let Some(reason) = slot.failure {
        return Err((reason, slot.listed_unix));
    }
    let held = &slot.held;
    let listed = held.side_of(run, agent).zip(held.place_of(run, agent));
    let Some((side, (inode, size))) = listed else {
        return Ok(None);
    };
    let key = (run.map(str::to_string), agent.to_string());
    if slot.held.is_agent(&key).is_none() {
        // omp has other files beside its agents, and nobody asked for the list
        // yet: the start of the file tells.
        let mut one_read = 1;
        let wanted = Wanted::Agent(key.clone());
        if read_file(runner, &mut slot.held, session, &wanted, &mut one_read)
            .await
            .is_err()
        {
            return Err((TermAgentsReason::Unavailable, slot.listed_unix));
        }
    }
    Ok((slot.held.is_agent(&key) == Some(true)).then_some((side, inode, size)))
}
