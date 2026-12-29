//! `GET /api/terms/{id}/agents` (`kb-agents/1`) and
//! `GET /api/terms/{id}/agents/{agent}/tail` (AGENTS): who works for this
//! terminal's session, and the turns of one of them.
//!
//! **The gate** is `gate::gate_read`, the FIRST statement of both handlers, as
//! for the live tail (`conv_tail`): the tier enabled, the intent header, no
//! token callers, no loopback bypass. A refused or malformed request never
//! dials the runner. There is no CLI verb, and neither the reader nor the guest
//! Host has a way here.
//!
//! **Binding.** The session is the live registry's VERIFIED one for this
//! terminal, never the cwd hint and never a client value.
//!
//! **What a client may name.** The turns of an agent are the one read near the
//! tail that takes a name from the client. A pair of run and agent is accepted
//! only when the runner's listing for this terminal's verified session, made for
//! this request or at most 2 s before, holds exactly that pair
//! ([`Held::side_of`]). Anything else is 404 and no file is read for it. This is
//! kept out of `conv_tail::bound_tail`, which the guest tier calls: a guest gets
//! the session's own turns and has no way to name an agent.
//!
//! **What leaves.** The runner answers file names and raw bytes; it interprets
//! nothing. Transcripts and journals go through the secrets scrub before they are
//! parsed. `agents_facts` keeps facts and short names only, and scrubs each text
//! it keeps, whatever file it is from. Prompts, results and error
//! texts are never on the list. The turns of one agent go through the live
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
use crate::terminal::agents::{TermAgentTailAnswer, TermAgentsAnswer, TermAgentsReason};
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
const READ_BUDGET: u64 = 8 * 1024 * 1024;
/// What one read costs at least, so that many small files are bounded too.
const READ_COST_MIN: u64 = 64 * 1024;
/// How much is asked for when a file turns out to be another than the listed
/// one: that answer is not used.
const WINDOW_UNUSED: u64 = 1;
/// How many terminals' facts are kept.
const BOOK_CAPACITY: usize = 8;
/// How many agents' turns are kept.
const TAIL_CAPACITY: usize = 4;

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

type SharedSlot = Arc<tokio::sync::Mutex<Slot>>;

/// What is known of the agents of the terminals somebody looks at. In memory
/// only.
pub struct AgentsBook {
    /// Least recently used first.
    slots: Mutex<VecDeque<(String, SharedSlot)>>,
    tails: ConvTailCache,
}

impl Default for AgentsBook {
    fn default() -> Self {
        Self {
            slots: Mutex::new(VecDeque::new()),
            tails: ConvTailCache::with_capacity(TAIL_CAPACITY),
        }
    }
}

impl std::fmt::Debug for AgentsBook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let slots = self.slots.lock().unwrap_or_else(|e| e.into_inner()).len();
        f.debug_struct("AgentsBook")
            .field("slots", &slots)
            .field("tails", &self.tails)
            .finish()
    }
}

impl AgentsBook {
    /// The slot of `term`, marked as used last. Its lock makes the polls of one
    /// terminal wait for each other.
    fn slot(&self, term: &str) -> SharedSlot {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        let at = slots.iter().position(|(t, _)| t == term);
        let slot = at
            .and_then(|i| slots.remove(i))
            .map_or_else(SharedSlot::default, |(_, slot)| slot);
        slots.push_back((term.to_string(), slot.clone()));
        while slots.len() > BOOK_CAPACITY {
            slots.pop_front();
        }
        slot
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
struct Bound {
    harness: Harness,
    sid: String,
    cwd: String,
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
    let slot = state.terminals.agents.slot(term);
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
    if !is_valid_term_id(&id) {
        return bad_request("invalid terminal id");
    }
    let Ok(Query(AgentTailQuery { run, cursor })) = query else {
        return bad_request("invalid query");
    };
    if !is_agent_name(&agent) || !run.as_deref().is_none_or(is_token) {
        return bad_request("invalid agent or run id");
    }

    let now_unix = chrono::Utc::now().timestamp();
    let session = match bound(&state, &id, now_unix) {
        Ok(session) => session,
        Err((reason, sid)) => {
            let answer = TailAnswer::unavailable(tail_reason(reason), sid);
            return respond_tail(&answer, now_unix);
        }
    };
    let runner = runner_for(&state).await;
    let side = match listed_agent(&state, &runner, &id, &session, run.as_deref(), &agent).await {
        Ok(Some(side)) => side,
        Ok(None) => return not_found("no such agent of this session"),
        Err((reason, as_of)) => {
            let answer = TailAnswer::unavailable(tail_reason(reason), Some(session.sid));
            return respond_tail(&answer, as_of);
        }
    };

    // Neither a terminal id nor a run id has a slash in it.
    let key = format!("{id}/{}/{agent}", run.as_deref().unwrap_or_default());
    let slot = state.terminals.agents.tails.slot(&key);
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

/// The file of the agent a client named, when the current listing of this
/// terminal's session holds exactly that pair of run and agent; `None` when it
/// does not. The one check between a client's name and a read.
async fn listed_agent(
    state: &KbHandles,
    runner: &UnixRunner,
    term: &str,
    session: &Bound,
    run: Option<&str>,
    agent: &str,
) -> Result<Option<FsSide>, (TermAgentsReason, i64)> {
    let slot = state.terminals.agents.slot(term);
    let mut slot = slot.lock().await;
    list(runner, &mut slot, session).await;
    if let Some(reason) = slot.failure {
        return Err((reason, slot.listed_unix));
    }
    let Some(side) = slot.held.side_of(run, agent) else {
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
    Ok((slot.held.is_agent(&key) == Some(true)).then_some(side))
}
