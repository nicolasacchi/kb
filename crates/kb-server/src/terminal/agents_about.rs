//! `GET /api/terms/{id}/agents/{agent}/about`, `/asked` and `/steps`
//! (AGENTDATA): one agent at a glance. What it was asked, what it did, what it
//! gave back and what it stopped on, its whole request, and the steps of one
//! kind. The polling of the web page is in invariant #23.
//!
//! **Before a read** stand the same checks as for the agent's turns, in the same
//! order: `gate::gate_read` as the FIRST statement of each handler, then
//! [`named_agent`], which takes no session and no path from the client and
//! accepts only a name that is in the runner's listing of this terminal's own
//! session. There is no CLI verb, and neither the reader nor the guest Host has
//! a way here.
//!
//! **What leaves** is taken from the agent's log by rule, by the one fold in
//! `kb_core::sessions::agent_about`; no model reads it. The lines go through the
//! secrets scrub before the fold sees them, and each text that is kept goes
//! through it again as a whole. Nothing is stored, no event is sent, and the log
//! line has the terminal's id, a count and an outcome.
//!
//! **Cost.** A log is read once from its start and then from where the last read
//! ended, for the agents somebody looks at: [`About`] keeps the fold and not the
//! log. One request reads for 1.5 s and 8 MiB at the most, and at least once;
//! what is left is read by the next polls, with `partial` until then. What the
//! agent was asked is at the start of its log, so it is in the first answer.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Response};
use axum::response::IntoResponse;
use axum::Extension;
use kb_core::session_scrub::{scrub_transcript, ScrubOptions};
use kb_core::sessions::agent_about::{AgentAbout, TermAgentStepKind};
use serde::Deserialize;

use crate::middleware::Identity;
use crate::routes::terms::no_store;
use crate::state::KbHandles;
use crate::terminal::agents::{
    TermAgentAbout, TermAgentAsked, TermAgentAskedText, TermAgentRef, TermAgentSteps,
    TermAgentTrouble, TermAgentsReason, ASKED_SCHEMA, STEPS_SCHEMA,
};
use crate::terminal::agents_facts::why_of;
use crate::terminal::agents_read::{
    named_agent, quoted_results, Named, NoAgent, Quoted, READ_BUDGET, READ_COST_MIN, WINDOW_UNUSED,
};
use crate::terminal::conv_tail_cache::IDLE_TTL;
use crate::terminal::gate::gate_read;
use crate::terminal::wire::{FsTailData, Harness, RunnerReply, RunnerRequest};

/// One agent's log is read at most this often, unless a newer listing says that
/// it grew: see [`refresh`].
const MIN_READ_INTERVAL: Duration = Duration::from_secs(2);
/// One request reads no longer than this.
const READ_TIME: Duration = Duration::from_millis(1500);

/// Whose results stand in the agent's request.
#[derive(Default)]
struct After {
    refs: Vec<TermAgentRef>,
    /// How far the journal was read for it.
    journal: u64,
    /// It cannot change any more.
    known: bool,
    unread: bool,
}

/// What is known about one agent, and how far its log is read. In memory only.
#[derive(Default)]
pub(crate) struct About {
    sid: String,
    omp: bool,
    inode: u64,
    offset: u64,
    /// The size of the log at the last read, or as it was listed then.
    seen: u64,
    /// More is there than was read.
    behind: bool,
    fold: AgentAbout,
    after: After,
    read: Option<Instant>,
    read_unix: i64,
    failure: Option<TermAgentsReason>,
}

impl About {
    fn new(named: &Named, inode: u64) -> Self {
        let session = &named.session;
        let omp = session.harness == Harness::Omp;
        Self {
            sid: session.sid.clone(),
            omp,
            inode,
            fold: if omp {
                AgentAbout::omp(&session.sid, &session.cwd)
            } else {
                AgentAbout::claude()
            },
            ..Self::default()
        }
    }

    fn is_partial(&self) -> bool {
        self.behind || self.after.unread
    }

    /// Opaque to the client: another one means another answer.
    fn rev(&self) -> String {
        format!("{}-{}-{}", self.inode, self.offset, self.after.journal)
    }

    fn asked(&self) -> Option<TermAgentAsked> {
        let whole = self.fold.request()?;
        let shown = self.fold.request_shown()?;
        let (later, later_more) = self.fold.later();
        Some(TermAgentAsked {
            first: self.fold.request_first().unwrap_or_default(),
            text: shown.text,
            cut: shown.cut,
            chars: u32::try_from(whole.chars).unwrap_or(u32::MAX),
            operator: self.fold.operator(),
            context: self.fold.context(),
            later,
            later_more,
            after: self.after.refs.clone(),
        })
    }

    fn answer(&self) -> TermAgentAbout {
        let trouble = self.fold.trouble().map(|t| TermAgentTrouble {
            why: why_of(t.limit),
            at_unix: t.at_unix,
            text: t.text.clone(),
        });
        TermAgentAbout {
            rev: Some(self.rev()),
            partial: self.is_partial(),
            asked: self.asked(),
            did: Some(self.fold.did()),
            gave: self.fold.gave(),
            words: self.fold.words(),
            trouble,
            ..TermAgentAbout::empty(self.read_unix)
        }
    }
}

/// How much one request may still read.
struct Budget {
    left: u64,
    until: Instant,
    bytes: u64,
}

impl Budget {
    /// Take one read off it; whether there may be another one.
    fn spend(&mut self, bytes: u64) -> bool {
        self.bytes += bytes;
        self.left = self.left.saturating_sub(bytes.max(READ_COST_MIN));
        self.left > 0 && Instant::now() < self.until
    }
}

/// Bring what is known about the agent up to date, unless that was done a moment
/// ago.
///
/// A log that grew since is read all the same when the listing says so. The page
/// asks one last time as soon as the list says that the agent ended: the answer
/// of a moment before would leave out what it gave back, and nobody would ask
/// again. A listing is made at most every 2 s, so this is one more read per
/// listing and not one per request.
async fn refresh(state: &KbHandles, named: &Named, about: &mut About) {
    let now = Instant::now();
    let since = |at: Instant| now.saturating_duration_since(at);
    let omp = named.session.harness == Harness::Omp;
    let is_idle = about.read.is_some_and(|at| since(at) >= IDLE_TTL);
    if about.sid != named.session.sid || about.omp != omp || about.read.is_none() || is_idle {
        *about = About::new(named, named.inode);
    }
    let has_grown = named.size > about.seen;
    if !has_grown && about.read.is_some_and(|at| since(at) < MIN_READ_INTERVAL) {
        return;
    }
    let mut budget = Budget {
        left: READ_BUDGET,
        until: now + READ_TIME,
        bytes: 0,
    };
    let read = read_log(named, about, &mut budget).await;
    let outcome = match &read {
        Ok(()) if about.behind => "partial",
        Ok(()) => "whole",
        Err(_) => "failed",
    };
    about.failure = read.err();
    if about.failure.is_none() {
        read_after(state, named, about, &mut budget).await;
    }
    // The listed size too: a file that cannot be read, or got shorter, is no
    // reason to read again with every request.
    about.seen = about.seen.max(named.size);
    about.read = Some(Instant::now());
    about.read_unix = chrono::Utc::now().timestamp();
    // The audit line: never the agent's name, a path or a line.
    tracing::debug!(term = %named.term, bytes = budget.bytes, outcome, "agent read");
}

/// Read the log on, from where the last read ended to its end or as far as the
/// budget goes.
async fn read_log(
    named: &Named,
    about: &mut About,
    budget: &mut Budget,
) -> Result<(), TermAgentsReason> {
    let session = &named.session;
    let mut restarted = false;
    loop {
        let request = RunnerRequest::FsTail {
            harness: session.harness,
            session_id: session.sid.clone(),
            cwd: session.cwd.clone(),
            from: Some(about.offset),
            inode: Some(about.inode),
            max_bytes: Some(WINDOW_UNUSED),
            side: Some(named.side.clone()),
        };
        let data = match named.runner.call(&request).await {
            Ok(RunnerReply::Ok { data }) => serde_json::from_value::<FsTailData>(data)
                .map_err(|_| TermAgentsReason::Unavailable)?,
            Ok(RunnerReply::Err { code, .. }) if code == "not-found" => {
                return Err(TermAgentsReason::NotFound);
            }
            Ok(RunnerReply::Err { .. }) | Err(_) => return Err(TermAgentsReason::Unavailable),
        };
        let goes_on = budget.spend(data.lines.len() as u64);
        if data.truncated_restart {
            // Another file, or a shorter one: nothing that is known is of it.
            *about = About::new(named, data.inode);
            about.behind = true;
            if restarted {
                return Ok(());
            }
            restarted = true;
            continue;
        }
        // A line that is too long for one read comes back as no lines and a
        // place after it: that is progress too.
        let nothing_new = data.lines.is_empty() && !data.fragment_dropped;
        about.behind = data.next_offset < data.size && !nothing_new;
        if !data.lines.is_empty() {
            let fold = std::mem::take(&mut about.fold);
            let Some(fold) = folded(fold, data.lines).await else {
                *about = About::new(named, data.inode);
                return Err(TermAgentsReason::Unavailable);
            };
            about.fold = fold;
        }
        about.offset = data.next_offset;
        about.seen = data.size;
        if !about.behind || !goes_on {
            return Ok(());
        }
    }
}

/// Scrub `lines` and fold them in, off the async workers. `None` when that
/// failed; the fold is then gone.
async fn folded(mut fold: AgentAbout, lines: String) -> Option<AgentAbout> {
    let work = tokio::task::spawn_blocking(move || {
        let (lines, _) = scrub_transcript(&lines, &ScrubOptions::secrets_only());
        fold.push(&lines);
        fold
    });
    work.await.ok()
}

/// Look for the results that the request quotes, once it is known, until the
/// journal has said all it can.
async fn read_after(state: &KbHandles, named: &Named, about: &mut About, budget: &mut Budget) {
    if about.after.known || named.run.is_none() {
        return;
    }
    let Some(request) = about.fold.request() else {
        return;
    };
    let operator = about.fold.operator();
    let operator = operator.as_ref().map(|t| t.text.as_str());
    let more = |bytes| budget.spend(bytes);
    let (quoted, journal) = quoted_results(state, named, &request.text, operator, more).await;
    let (refs, known, unread) = match quoted {
        Quoted::Known(refs) => (refs, true, false),
        Quoted::Nothing => (Vec::new(), false, false),
        Quoted::Unread => (Vec::new(), false, true),
    };
    about.after = After {
        refs,
        journal,
        known,
        unread,
    };
}

fn respond(answer: impl serde::Serialize) -> Response<Body> {
    no_store(axum::Json(answer).into_response())
}

/// `?run=&rev=` only.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AboutQuery {
    /// The run the agent is listed under.
    run: Option<String>,
    /// The `rev` of the caller's last answer.
    rev: Option<String>,
}

/// `?run=` only.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AskedQuery {
    run: Option<String>,
}

/// `?run=&kind=` only.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepsQuery {
    run: Option<String>,
    /// The group whose steps are asked for.
    kind: String,
}

/// `GET /api/terms/{id}/agents/{agent}/about`.
pub async fn about(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path((id, agent)): Path<(String, String)>,
    query: Result<Query<AboutQuery>, QueryRejection>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    let query = query.ok().map(|Query(q)| (q.run, q.rev));
    let (named, rev) = match named_agent(&state, id, agent, query).await {
        Ok(named) => named,
        Err(NoAgent::Refused(response)) => return *response,
        Err(NoAgent::Unavailable { reason, as_of, .. }) => {
            return respond(TermAgentAbout::unavailable(reason, as_of));
        }
    };
    let slot = state.terminals.agents.about(&named.key());
    let mut about = slot.lock().await;
    refresh(&state, &named, &mut about).await;
    if let Some(reason) = about.failure {
        return respond(TermAgentAbout::unavailable(reason, about.read_unix));
    }
    let now = about.rev();
    if !about.is_partial() && rev.as_deref() == Some(now.as_str()) {
        return respond(TermAgentAbout::unchanged(now, about.read_unix));
    }
    respond(about.answer())
}

/// `GET /api/terms/{id}/agents/{agent}/asked`.
pub async fn asked(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path((id, agent)): Path<(String, String)>,
    query: Result<Query<AskedQuery>, QueryRejection>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    let query = query.ok().map(|Query(q)| (q.run, ()));
    let (named, ()) = match named_agent(&state, id, agent, query).await {
        Ok(named) => named,
        Err(NoAgent::Refused(response)) => return *response,
        Err(NoAgent::Unavailable { reason, as_of, .. }) => {
            return respond(TermAgentAskedText::unavailable(reason, as_of));
        }
    };
    let slot = state.terminals.agents.about(&named.key());
    let mut about = slot.lock().await;
    refresh(&state, &named, &mut about).await;
    if let Some(reason) = about.failure {
        return respond(TermAgentAskedText::unavailable(reason, about.read_unix));
    }
    let request = about.fold.request();
    respond(TermAgentAskedText {
        schema: ASKED_SCHEMA.to_string(),
        available: true,
        reason: None,
        as_of_unix: about.read_unix,
        text: request.map(|r| r.text.clone()),
        cut: request.is_some_and(|r| r.cut),
    })
}

/// `GET /api/terms/{id}/agents/{agent}/steps`.
pub async fn steps(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path((id, agent)): Path<(String, String)>,
    query: Result<Query<StepsQuery>, QueryRejection>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    let query = query.ok().and_then(|Query(q)| {
        let kind = TermAgentStepKind::named(&q.kind)?;
        Some((q.run, kind))
    });
    let (named, kind) = match named_agent(&state, id, agent, query).await {
        Ok(named) => named,
        Err(NoAgent::Refused(response)) => return *response,
        Err(NoAgent::Unavailable { reason, as_of, .. }) => {
            return respond(TermAgentSteps::unavailable(reason, as_of));
        }
    };
    let slot = state.terminals.agents.about(&named.key());
    let mut about = slot.lock().await;
    refresh(&state, &named, &mut about).await;
    if let Some(reason) = about.failure {
        return respond(TermAgentSteps::unavailable(reason, about.read_unix));
    }
    let (steps, total) = about.fold.steps(kind);
    respond(TermAgentSteps {
        schema: STEPS_SCHEMA.to_string(),
        available: true,
        reason: None,
        as_of_unix: about.read_unix,
        partial: about.is_partial(),
        kind: Some(kind),
        total,
        more: total.saturating_sub(steps.len() as u32),
        steps,
    })
}
