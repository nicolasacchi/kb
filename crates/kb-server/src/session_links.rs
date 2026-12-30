//! Which session was opened from which: the ledger of the acts, the look into
//! the captures for what the tools left there, and the one answer every surface
//! shows (`kb-session-link/1`, [`kb_core::sessions::links`]).
//!
//! - **The acts.** `<state>/session-links.jsonl`, append-only, one lock: a row
//!   BEFORE the act ([`plan`]), one with its terminal ([`opened_in`]) and one
//!   when the first verified session in that terminal is known ([`bound`], which
//!   every binding path reaches through `terminal::groups::bound`). A terminal
//!   that ends without a session is a failed act ([`settle`]). An act whose new
//!   session kb makes itself names it from the start ([`plan_named`]): only that
//!   one opens it, another one in the terminal is a failure, and the right one
//!   still counts when it comes later.
//! - **The files.** [`spawn_reader`] looks once at each new capture whose
//!   transcript does not say where it was copied from, in the captures of the
//!   same folder; bounded, and on the blocking pool.
//! - **What copies have in common.** The same reader compares the transcripts of
//!   a family once ([`share`]) and keeps it on the rows (V0055), so that a sum
//!   over sessions has it once ([`Shares`]).
//! - **The answer.** [`known`]: all of it together, kept for some seconds.
//!
//! Two lanes write, and the ROUTE says who: a launch the operator asked for is
//! `you`; [`report`], with the daemon's ordinary login, can only say `agent`,
//! and only for a sender the daemon has verified. It starts, types and reads
//! nothing in a terminal.
//!
//! No text of a message is written, logged or in an event. Nothing here ranks,
//! orders or filters a search or a recall (#11).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use axum::body::{Body, Bytes};
use axum::extract::{Query, State};
use axum::http::{Response, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use kb_core::sessions::card::SessionLink;
use kb_core::sessions::links::{
    compare, compare_with_parent, continued_in_of, fold_ledger, fold_rows, messages_of,
    parse_ledger, resolve, FileOrigin, LedgerRow, LeftAt, Link, LinkBy, LinkChild, LinkFrom,
    LinkKind, LinkProof, LinkRow, LinkState, Links, Messages, OriginFacts, OriginScan, SessionWay,
    Shared, Younger, LOOKED, SCHEMA,
};
use kb_core::sessions::shared::{
    keys_of, shared_parts, went_on, SharedAnswers, SharedPart, Shares, Twice,
};
use kb_core::sessions::work::WorkLink;
use kb_core::sessions::{resume::is_plain_token, HARNESSES, HARNESS_DEFAULT};
use kb_core::types::KbName;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::routes::sessions::{
    display_name_of, locate_capture, locate_captures, lookup_session, session_chain_parts,
    widen_session_ids, SessionOut,
};
use crate::routes::terms::TermItem;
use crate::state::KbHandles;
use crate::terminal::groups::{raw_session, Listed};
use crate::terminal::prompts::{bad_request, mint_id, no_store, parse_body, problem};
use crate::terminal::tell;

/// `urn:kb:errors:link-not-confirmed` — kb cannot confirm that the command comes
/// from the session in that terminal (409).
const ERR_NOT_CONFIRMED: &str = "urn:kb:errors:link-not-confirmed";
/// `urn:kb:errors:links-not-kept` — the ledger could not be read or written, or
/// has a schema this daemon does not know; it is left untouched (500).
const ERR_NOT_KEPT: &str = "urn:kb:errors:links-not-kept";

/// How long an answer of [`known`] is kept when nothing said it is old.
const KEEP: Duration = Duration::from_secs(10);
/// An act this young is not judged by a list of the runner: the list may be from
/// before its terminal.
const FRESH_SECS: i64 = 60;
/// An act that has no terminal after so long never got one.
const NO_TERMINAL_SECS: i64 = 600;
/// Most captures one new session is compared with, and most bytes read for it.
const LOOK_MOST: u32 = 20;
const LOOK_BYTES: u64 = 256 * 1024 * 1024;
/// Most sessions of one family that are compared with each other.
const SHARE_MOST: usize = 24;
/// When the families nobody compared yet are looked at after a start, and the
/// pause between two of them.
const SHARE_AFTER: Duration = Duration::from_secs(20);
const SHARE_PAUSE: Duration = Duration::from_secs(2);
/// Most copies compared again when their parent has a new capture.
const LOOK_AGAIN: usize = 5;
/// How much of the end of a transcript can hold the row that says where the
/// conversation goes on, how old it may be, and most files looked into.
const TAIL_BYTES: u64 = 64 * 1024;
const TAIL_AGE: Duration = Duration::from_secs(15 * 60);
const TAIL_FILES: usize = 20;
/// Longest name of a session on the wire.
const NAME_CHARS: usize = 120;
/// Captures one call of the backfill reads.
const BACKFILL_PAGE: u32 = 20;
const BACKFILL_PAGE_MOST: u32 = 100;

fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The ledger was not read or not written. The act itself goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NotKept;

/// On [`TerminalState`](crate::terminal::TerminalState).
#[derive(Default)]
pub(crate) struct LinksBook {
    /// Around every read-then-append of the ledger.
    lock: tokio::sync::Mutex<()>,
    /// The rows as they were read or written last; set only under `lock`.
    rows: Mutex<Option<Arc<Vec<LedgerRow>>>>,
    /// One reader builds the answer, the others wait for it.
    building: tokio::sync::Mutex<()>,
    known: Mutex<Option<(u64, Instant, Arc<Known>)>>,
    /// Grows with every change, over a restart too.
    rev: Mutex<u64>,
    /// Sessions whose known parent was already looked into for the point.
    tried: Mutex<HashSet<String>>,
    /// Those of them whose parent had nothing more in its capture: it may have
    /// been behind.
    behind: Mutex<HashSet<String>>,
    /// Families that were compared since the daemon started, by their sessions:
    /// one with a file that cannot be read is not read over and over.
    compared: Mutex<HashSet<String>>,
    /// There can be families nobody compared.
    uncompared: tokio::sync::Notify,
    /// Where the links stand in a conversation, by session.
    pub(crate) points: crate::routes::session_ways_at::PointsKept,
}

impl std::fmt::Debug for LinksBook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LinksBook")
    }
}

impl LinksBook {
    fn rows(&self) -> Option<Arc<Vec<LedgerRow>>> {
        held(&self.rows).clone()
    }

    fn rev(&self) -> u64 {
        *held(&self.rev)
    }

    /// What was answered is old now.
    pub(crate) fn touch(&self) -> u64 {
        let now = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(0);
        let mut rev = held(&self.rev);
        *rev = now.max(*rev + 1);
        *rev
    }

    fn fresh(&self) -> Option<Arc<Known>> {
        let rev = self.rev();
        let kept = held(&self.known);
        let (at_rev, at, known) = kept.as_ref()?;
        (*at_rev == rev && at.elapsed() < KEEP).then(|| Arc::clone(known))
    }
}

/// A link changed: the pages read again. No id and no text in it.
fn changed(state: &KbHandles) {
    let rev = state.terminals.links.touch();
    state.bus.emit("session.link", json!({ "rev": rev }));
}

// ---------------------------------------------------------------------------
// The ledger
// ---------------------------------------------------------------------------

fn load(path: &Path) -> Result<Vec<LedgerRow>, NotKept> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => {
            tracing::warn!("session links: ledger unreadable");
            return Err(NotKept);
        }
    };
    parse_ledger(&String::from_utf8_lossy(&bytes)).map_err(|_| {
        tracing::warn!("session links: ledger of an unknown schema, left untouched");
        NotKept
    })
}

/// Append whole lines. A line that an interrupted write left open is closed
/// first, so it spoils only itself.
fn append(path: &Path, lines: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true).append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    let mut bytes = Vec::with_capacity(lines.len() + 1);
    if file.metadata()?.len() > 0 {
        let mut last = [0u8; 1];
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;
        if last != *b"\n" {
            bytes.push(b'\n');
        }
    }
    bytes.extend_from_slice(lines);
    file.write_all(&bytes)?;
    file.sync_data()
}

/// The rows of the ledger; the caller holds the lock.
async fn rows_locked(state: &KbHandles) -> Result<Arc<Vec<LedgerRow>>, NotKept> {
    let book = &state.terminals.links;
    if let Some(rows) = book.rows() {
        return Ok(rows);
    }
    let path = state.paths.session_links_file();
    let read = tokio::task::spawn_blocking(move || load(&path)).await;
    let rows = Arc::new(read.unwrap_or(Err(NotKept))?);
    *held(&book.rows) = Some(Arc::clone(&rows));
    Ok(rows)
}

async fn rows(state: &KbHandles) -> Result<Arc<Vec<LedgerRow>>, NotKept> {
    if let Some(rows) = state.terminals.links.rows() {
        return Ok(rows);
    }
    let _guard = state.terminals.links.lock.lock().await;
    rows_locked(state).await
}

/// Append what `next` makes of the acts so far. The whole step runs to its end
/// in one detached task, whoever stops waiting for it. True when something was
/// written.
async fn step<F>(state: &Arc<KbHandles>, next: F) -> Result<bool, NotKept>
where
    F: FnOnce(&[LedgerRow]) -> Vec<LedgerRow> + Send + 'static,
{
    let owner = Arc::clone(state);
    let task = tokio::spawn(async move { step_now(&owner, next).await });
    task.await.unwrap_or(Err(NotKept))
}

async fn step_now<F>(state: &KbHandles, next: F) -> Result<bool, NotKept>
where
    F: FnOnce(&[LedgerRow]) -> Vec<LedgerRow>,
{
    let book = &state.terminals.links;
    let _guard = book.lock.lock().await;
    let have = rows_locked(state).await?;
    let new = next(&fold_ledger(&have));
    if new.is_empty() {
        return Ok(false);
    }
    let mut lines = Vec::new();
    for row in &new {
        serde_json::to_writer(&mut lines, row).map_err(|_| NotKept)?;
        lines.push(b'\n');
    }
    let path = state.paths.session_links_file();
    let wrote = tokio::task::spawn_blocking(move || append(&path, &lines)).await;
    if !matches!(wrote, Ok(Ok(()))) {
        tracing::warn!("session links: ledger write failed");
        // What the file says is not known any more.
        *held(&book.rows) = None;
        return Err(NotKept);
    }
    let all: Vec<LedgerRow> = have.iter().cloned().chain(new).collect();
    *held(&book.rows) = Some(Arc::new(all));
    changed(state);
    Ok(true)
}

/// An act that is about to happen.
#[derive(Debug, Clone)]
pub(crate) struct Act {
    pub kind: LinkKind,
    pub by: LinkBy,
    /// The session it is opened from.
    pub from: String,
    /// The tool of the new session.
    pub harness: String,
}

/// The tool a session is of, as far as kb knows it.
pub(crate) async fn harness_of(state: &Arc<KbHandles>, session: &str) -> String {
    let live = state.live_registry.snapshot(now_unix()).into_iter();
    let live = live.map(|(row, ..)| row).find(|r| r.session_id == session);
    if let Some(row) = live {
        return row.harness;
    }
    let saved = lookup_session(state, session).await;
    saved.map_or_else(|| HARNESS_DEFAULT.to_string(), |s| s.harness)
}

/// Write down an act before it happens. Its id, for the steps that follow.
pub(crate) async fn plan(state: &Arc<KbHandles>, act: Act) -> Result<String, NotKept> {
    let request = mint_id("l_").map_err(|_| NotKept)?;
    let from = raw_session(&act.from).to_string();
    let row = LedgerRow {
        schema: SCHEMA.to_string(),
        request: request.clone(),
        at: now_unix(),
        state: LinkState::Planned,
        kind: act.kind,
        by: act.by,
        proof: LinkProof::Act,
        child: LinkChild {
            harness: act.harness,
            ..LinkChild::default()
        },
        from: LinkFrom {
            harness: harness_of(state, &from).await,
            session_id: from,
        },
        left_at: LeftAt::default(),
    };
    step(state, move |_| vec![row]).await?;
    Ok(request)
}

/// An act of the operator that already names its new session, because kb makes
/// that one itself: another way of a conversation, or going back in it
/// ([`crate::terminal::way`]).
#[derive(Debug, Clone)]
pub(crate) struct NamedAct {
    pub request: String,
    pub kind: LinkKind,
    pub harness: String,
    pub from: String,
    pub child: String,
    /// The terminal it happens in, when that one runs already.
    pub term: Option<String>,
    pub left_at: LeftAt,
}

/// Write down such an act before it happens. One that failed can be tried again
/// under its request. An older one that still waits in the same terminal is over.
pub(crate) async fn plan_named(state: &Arc<KbHandles>, act: NamedAct) -> Result<(), NotKept> {
    let row = LedgerRow {
        schema: SCHEMA.to_string(),
        request: act.request,
        at: now_unix(),
        state: LinkState::Planned,
        kind: act.kind,
        by: LinkBy::You,
        proof: LinkProof::Act,
        child: LinkChild {
            harness: act.harness.clone(),
            session_id: Some(act.child),
            term: act.term,
        },
        from: LinkFrom {
            harness: act.harness,
            session_id: act.from,
        },
        left_at: act.left_at,
    };
    step(state, move |acts| {
        let there = acts.iter().find(|a| a.request == row.request);
        if there.is_some_and(|a| a.state != LinkState::Failed) {
            return Vec::new();
        }
        let same = |a: &&LedgerRow| {
            a.state == LinkState::Planned
                && a.child.term.is_some()
                && a.child.term == row.child.term
        };
        let over = acts.iter().filter(same).map(|a| LedgerRow {
            state: LinkState::Failed,
            at: row.at,
            ..a.clone()
        });
        let mut rows: Vec<LedgerRow> = over.collect();
        rows.push(row);
        rows
    })
    .await
    .map(drop)
}

/// The last message both have, once the copy says it.
pub(crate) async fn left_at(state: &Arc<KbHandles>, request: &str, key: Option<String>) {
    let id = request.to_string();
    let _ = step(state, move |acts| {
        next_row(acts, &id, |row| {
            if row.left_at.is_unknown() {
                row.left_at.message_key = key;
            }
        })
    })
    .await;
}

/// The acts that name their new session, the oldest first; `None` when the ledger
/// cannot be read.
pub(crate) async fn named_acts(state: &KbHandles) -> Option<Vec<LedgerRow>> {
    let mut acts = fold_ledger(&rows(state).await.ok()?);
    acts.retain(is_named);
    Some(acts)
}

fn is_named(act: &LedgerRow) -> bool {
    act.by == LinkBy::You && act.child.session_id.is_some()
}

/// The next row of an act that has not ended yet, or nothing.
fn next_row(
    acts: &[LedgerRow],
    request: &str,
    change: impl FnOnce(&mut LedgerRow),
) -> Vec<LedgerRow> {
    let planned = |a: &LedgerRow| a.state == LinkState::Planned;
    next_row_of(acts, request, planned, change)
}

fn next_row_of(
    acts: &[LedgerRow],
    request: &str,
    may: impl FnOnce(&LedgerRow) -> bool,
    change: impl FnOnce(&mut LedgerRow),
) -> Vec<LedgerRow> {
    let act = acts.iter().find(|a| a.request == request);
    let Some(act) = act.filter(|a| may(a)) else {
        return Vec::new();
    };
    let mut row = act.clone();
    change(&mut row);
    if row == *act {
        Vec::new()
    } else {
        row.at = now_unix();
        vec![row]
    }
}

/// The act got its terminal. A session can be in it already.
pub(crate) async fn opened_in(state: &Arc<KbHandles>, request: &str, term: &str) {
    let (id, to) = (request.to_string(), term.to_string());
    let wrote = step(state, move |acts| {
        next_row(acts, &id, |row| row.child.term = Some(to))
    });
    if wrote.await.is_err() {
        return;
    }
    let live = state.live_registry.session_for_term(term, now_unix());
    if let Some((row, _, _)) = live {
        bound(state, &row.session_id, term).await;
    }
}

/// Nothing was opened.
pub(crate) async fn failed(state: &Arc<KbHandles>, request: &str) {
    let id = request.to_string();
    let _ = step(state, move |acts| {
        next_row(acts, &id, |row| row.state = LinkState::Failed)
    })
    .await;
}

/// `session` runs in `term`: the act that opened the terminal is done, once. A
/// session that was there before the act was opened again and came from nowhere.
pub(crate) async fn bound(state: &Arc<KbHandles>, session: &str, term: &str) {
    let session = raw_session(session);
    let Ok(rows) = rows(state).await else { return };
    let acts = fold_ledger(&rows);
    let here = |a: &&LedgerRow| a.child.term.as_deref() == Some(term);
    // The session such an act asked for: also when something else came up first.
    let asked = |a: &&LedgerRow| {
        is_named(a)
            && a.child.session_id.as_deref() == Some(session)
            && a.state != LinkState::Opened
    };
    let waits = |a: &&LedgerRow| a.state == LinkState::Planned;
    let act = acts.iter().rev().filter(here).find(asked);
    let act = act.or_else(|| acts.iter().rev().filter(here).find(waits));
    let Some(act) = act.cloned() else {
        return;
    };
    // Another one may have taken the terminal since.
    let holder = state.live_registry.session_for_term(term, now_unix());
    if holder.is_none_or(|(row, _, _)| raw_session(&row.session_id) != session) {
        return;
    }
    if is_named(&act) {
        let right = act.child.session_id.as_deref() == Some(session);
        // The one it starts from is still in the terminal: nothing happened yet.
        if !right && session == act.from.session_id {
            return;
        }
        let _ = step(state, move |acts| {
            let open = |a: &LedgerRow| a.state != LinkState::Opened;
            next_row_of(acts, &act.request, open, |row| {
                row.state = if right {
                    LinkState::Opened
                } else {
                    LinkState::Failed
                };
            })
        })
        .await;
        return;
    }
    let known = lookup_session(state, session).await;
    let was_there = session == act.from.session_id || known.is_some_and(|s| s.ended_at < act.at);
    let session = session.to_string();
    let _ = step(state, move |acts| {
        next_row(acts, &act.request, |row| {
            if was_there {
                row.state = LinkState::Failed;
            } else {
                row.state = LinkState::Opened;
                row.child.session_id = Some(session);
            }
        })
    })
    .await;
}

/// The acts whose terminal is over, by the list of the runner that was asked at
/// `at`, and in which no session ever began.
pub(crate) async fn settle(state: &Arc<KbHandles>, at: i64, listed: &[(String, Listed)]) {
    let Ok(rows) = rows(state).await else { return };
    if rows.is_empty() {
        return;
    }
    let runs: HashMap<&str, bool> = listed
        .iter()
        .map(|(id, is)| (id.as_str(), *is == Listed::Runs))
        .collect();
    let over = |a: &LedgerRow| match a.child.term.as_deref() {
        Some(term) => match runs.get(term) {
            Some(runs) => !runs,
            None => a.at < at - FRESH_SECS,
        },
        None => (a.child.session_id.is_none() || is_named(a)) && a.at < at - NO_TERMINAL_SECS,
    };
    let gone: Vec<String> = fold_ledger(&rows)
        .into_iter()
        .filter(|a| a.state == LinkState::Planned && over(a))
        .map(|a| a.request)
        .collect();
    for request in gone {
        failed(state, &request).await;
    }
}

/// What a tool said of its own new session. Once for each session; what somebody
/// did counts more when both are there ([`resolve`]).
async fn told(state: &Arc<KbHandles>, kind: LinkKind, from: LinkFrom, child: LinkChild) {
    let Some(session) = child.session_id.clone() else {
        return;
    };
    if session == from.session_id {
        return;
    }
    let row = LedgerRow {
        schema: SCHEMA.to_string(),
        request: format!("tool:{session}"),
        at: now_unix(),
        state: LinkState::Opened,
        kind,
        by: LinkBy::Tool,
        proof: LinkProof::ToolPointer,
        child,
        from,
        left_at: LeftAt::default(),
    };
    let _ = step(state, move |acts| {
        let there = acts.iter().any(|a| a.request == row.request);
        if there {
            Vec::new()
        } else {
            vec![row]
        }
    })
    .await;
}

// ---------------------------------------------------------------------------
// The answer
// ---------------------------------------------------------------------------

/// Every link kb knows, and the sessions at its ends that are saved.
#[derive(Debug, Default)]
pub(crate) struct Known {
    links: Links,
    rows: BTreeMap<String, LinkRow>,
    /// What each of them has only because it copied it.
    pub(crate) shares: Shares,
}

/// What a row says of its conversation, beside its links.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct OfFamily {
    /// Absent for a conversation with one way.
    pub way_count: Option<u32>,
    pub shared: Option<SharedAnswers>,
    /// The files another way changed too after the two parted.
    pub changed_in_both: Vec<String>,
    /// The same for every session of the conversation.
    pub family: Option<String>,
    /// A side question, or a way with nothing in it yet.
    pub aside: bool,
}

/// Where a session is from and what came from it, as the wire has it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Ways {
    pub origin: Option<SessionWay>,
    pub ways: Vec<SessionWay>,
}

impl Ways {
    /// The older field of the same fact: only where the conversation goes on.
    pub(crate) fn continued_from(&self) -> Option<SessionLink> {
        self.origin.as_ref().and_then(goes_on)
    }

    /// The same for what came from it, the newest first.
    pub(crate) fn continued_in(&self) -> Vec<SessionLink> {
        self.ways.iter().rev().filter_map(goes_on).collect()
    }
}

fn goes_on(way: &SessionWay) -> Option<SessionLink> {
    let session_id = way.session_id.clone().filter(|_| way.kind.goes_on())?;
    Some(SessionLink {
        harness: way.harness.clone(),
        session_id,
    })
}

impl Known {
    /// Whether the two hold the same messages up to some point: ways of one
    /// conversation.
    pub(crate) fn one_conversation(&self, a: &str, b: &str) -> bool {
        self.links.copies(a).iter().any(|id| id == b)
    }

    /// How many sessions hold a copy of this conversation, itself among them.
    pub(crate) fn copies(&self, session: &str) -> usize {
        self.links.copies(session).len().max(1)
    }

    pub(crate) fn name_of(&self, session: &str) -> Option<String> {
        let r = self.rows.get(session)?;
        let prompt = r.first_user_prompt.as_deref();
        let name = display_name_of(r.title.as_deref(), prompt, &r.session_id);
        // A name can come from what somebody typed.
        kb_core::sessions::live::scrub_line_opt(&name, NAME_CHARS)
    }

    /// The whole session a stored one is a part of.
    pub(crate) fn whole<'a>(&'a self, session: &'a str) -> &'a str {
        let row = self.rows.get(session);
        row.and_then(|r| r.segment_of.as_deref()).unwrap_or(session)
    }

    /// The tool of a saved session.
    pub(crate) fn tool_of(&self, session: &str) -> Option<&str> {
        self.rows.get(session).map(|r| r.harness.as_str())
    }

    /// The link a session came from alone.
    pub(crate) fn origin_of(&self, state: &KbHandles, session: &str) -> Option<SessionWay> {
        let link = self.links.origin(self.whole(session))?;
        Some(self.parent_end(state, link))
    }

    pub(crate) fn of_family(&self, session: &str) -> OfFamily {
        let whole = self.whole(session);
        let shared = self.shares.repeated_answers(whole);
        OfFamily {
            way_count: self.shares.way_count(whole),
            shared: shared.map(|(answers, with)| SharedAnswers {
                session_id: with.to_string(),
                title: self.name_of(with),
                answers,
            }),
            changed_in_both: self.shares.changed_in_both(whole),
            family: self.shares.family(whole),
            aside: self.shares.is_aside(whole),
        }
    }

    /// Which conversation each saved session with a link is of, for the pieces of
    /// work.
    pub(crate) fn work_links(&self) -> Vec<WorkLink> {
        let wholes = self.rows.values().filter(|r| r.segment_of.is_none());
        let link = |row: &LinkRow| WorkLink {
            session: row.session_id.clone(),
            conversation: self.shares.conversation(&row.session_id),
            member: !self.shares.is_aside(&row.session_id),
        };
        wholes.map(link).collect()
    }

    /// The other end of `link`: `session` of the tool `harness`.
    fn end(
        &self,
        state: &KbHandles,
        link: &Link,
        session: Option<&str>,
        harness: &str,
    ) -> SessionWay {
        let row = session.and_then(|s| self.rows.get(s));
        let title = session.and_then(|s| self.name_of(s));
        let term = match session {
            Some(_) if row.is_some() => None,
            Some(s) => state.live_registry.term_for_session(s, now_unix()),
            None => link.term.clone(),
        };
        SessionWay {
            kind: link.kind,
            harness: row.map_or_else(|| harness.to_string(), |r| r.harness.clone()),
            session_id: session.map(str::to_string),
            term,
            title,
            captured: row.is_some(),
            left_at: link.left_at.clone(),
            by: link.by,
            at_unix: link.at,
            state: link.state,
            proof: link.proof,
        }
    }

    fn parent_end(&self, state: &KbHandles, link: &Link) -> SessionWay {
        self.end(state, link, Some(&link.from), &link.from_harness)
    }

    pub(crate) fn ways_of(&self, state: &KbHandles, session: &str) -> Ways {
        let ways = self.links.ways(session).into_iter();
        Ways {
            origin: self
                .links
                .origin(session)
                .map(|link| self.parent_end(state, link)),
            ways: ways
                .map(|link| self.end(state, link, link.child.as_deref(), &link.child_harness))
                .collect(),
        }
    }
}

/// Every link, read again at most every [`KEEP`] or when one changed. A corpus
/// or a ledger that cannot be read leaves its links out.
pub(crate) async fn known(state: &KbHandles) -> Arc<Known> {
    let book = &state.terminals.links;
    if let Some(known) = book.fresh() {
        return known;
    }
    let _one = book.building.lock().await;
    if let Some(known) = book.fresh() {
        return known;
    }
    let rev = book.rev();
    let acts = rows(state).await.unwrap_or_default();
    let mut ids: Vec<String> = Vec::new();
    for act in acts.iter() {
        ids.push(act.from.session_id.clone());
        ids.extend(act.child.session_id.clone());
    }
    ids.sort();
    ids.dedup();
    let ids = &ids;
    // `(session, of its newest capture, what it shares)`.
    type Told = Vec<(String, bool, String)>;
    let mut futs: Vec<crate::routes::CorpusFut<'_, (Vec<LinkRow>, Told)>> = Vec::new();
    for (kb, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            let rows = ctx.storage.sessions_link_rows(ids.clone()).await;
            let rows = rows.unwrap_or_else(|e| {
                tracing::warn!(kb = %kb, error = %e, "sessions_link_rows failed");
                Vec::new()
            });
            let told = ctx.storage.sessions_shared_parts().await;
            let told = told.unwrap_or_else(|e| {
                tracing::warn!(kb = %kb, error = %e, "sessions_shared_parts failed");
                Vec::new()
            });
            (rows, told)
        }));
    }
    let found = crate::routes::buffered_join(futs, state.fanout_cap).await;
    let names = state.session_names.seen();
    let made = tokio::task::spawn_blocking(move || {
        let (rows, told): (Vec<_>, Vec<_>) = found.into_iter().unzip();
        let mut rows = fold_rows(rows.into_iter().flatten().collect());
        for row in rows.values_mut() {
            names.put_on_title(&row.session_id, row.segment_of.as_deref(), &mut row.title);
        }
        let mut told: Told = told.into_iter().flatten().collect();
        // A session in two corpora is known by its newest capture.
        told.sort_by_key(|(_, newest, _)| !newest);
        let told = told.into_iter();
        let parts = told.filter_map(|(id, _, text)| Some((id, SharedPart::from_column(&text)?)));
        let links = resolve(&acts, &rows);
        let shares = Shares::new(&links, &rows, parts.collect());
        Known {
            links,
            rows,
            shares,
        }
    });
    let known = Arc::new(made.await.unwrap_or_default());
    *held(&book.known) = Some((rev, Instant::now(), Arc::clone(&known)));
    known
}

#[cfg(test)]
pub(crate) async fn ways_of(state: &KbHandles, session: &str) -> Ways {
    known(state).await.ways_of(state, session)
}

/// What the sums over sessions leave out, by session.
pub(crate) async fn twice(state: &KbHandles) -> HashMap<String, Twice> {
    known(state).await.shares.twice()
}

/// Fill the links of a page of sessions, the two older fields too.
pub(crate) async fn name_sessions(state: &KbHandles, rows: &mut [SessionOut]) {
    if rows.is_empty() {
        return;
    }
    let known = known(state).await;
    for row in rows {
        let ways = known.ways_of(state, &row.session_id);
        row.continued_from = ways.continued_from();
        row.origin = ways.origin;
        row.ways = ways.ways;
        row.is_of(known.of_family(&row.session_id));
    }
}

/// Fill the links of the terminals list: of the session in a terminal, else of
/// the one it had, else of the act that opened it.
pub(crate) async fn name_rows(state: &KbHandles, items: &mut [TermItem]) {
    let known = known(state).await;
    for item in items {
        let ended = item.ended.as_ref();
        let ended = ended.and_then(|e| e.resume.resume_sid.clone());
        let session = item.session_id.clone().or(ended);
        let of = session.as_deref().map(raw_session);
        item.way_count = of.and_then(|s| known.shares.way_count(s));
        let ways = match session {
            Some(session) => known.ways_of(state, raw_session(&session)),
            None => Ways {
                origin: known
                    .links
                    .pending_in(&item.id)
                    .map(|link| known.parent_end(state, link)),
                ways: Vec::new(),
            },
        };
        // Never what the runner's reply had under these names.
        item.origin = ways.origin;
        item.ways = (!ways.ways.is_empty()).then_some(ways.ways);
    }
}

// ---------------------------------------------------------------------------
// What the tools say when a session begins
// ---------------------------------------------------------------------------

/// `came_from` of an omp start beat.
#[derive(Debug, Deserialize)]
struct CameFrom {
    session_id: String,
    kind: LinkKind,
}

/// A session began (its `start` beat). The omp extension names the session it
/// was copied from; for Claude Code the files next to it are looked at once, for
/// the row that says the old conversation goes on here.
pub(crate) fn began(
    state: &Arc<KbHandles>,
    session: &str,
    harness: &str,
    cwd: Option<&str>,
    came_from: Option<&Value>,
) {
    let child = LinkChild {
        harness: harness.to_string(),
        session_id: Some(session.to_string()),
        term: None,
    };
    if !is_plain_token(session) {
        return;
    }
    match harness {
        "omp" => {
            let said = came_from.and_then(|v| serde_json::from_value::<CameFrom>(v.clone()).ok());
            let Some(said) = said.filter(|s| is_plain_token(&s.session_id)) else {
                return;
            };
            let ours = matches!(
                said.kind,
                LinkKind::Way | LinkKind::Continued | LinkKind::Question
            );
            if ours {
                let from = LinkFrom {
                    harness: "omp".to_string(),
                    session_id: said.session_id,
                };
                let (state, kind) = (Arc::clone(state), said.kind);
                tokio::spawn(async move { told(&state, kind, from, child).await });
            }
        }
        "claude" => {
            let Some(cwd) = cwd.map(str::to_string) else {
                return;
            };
            let state = Arc::clone(state);
            let session = session.to_string();
            tokio::spawn(async move {
                // It is opened again: it came from nowhere now.
                if lookup_session(&state, &session).await.is_some() {
                    return;
                }
                let dir = state.config.read().await.sessions.resolved_live_dir();
                let Some(dir) = dir else { return };
                let look = move || named_by_a_neighbour(&dir, &cwd, &session);
                let found = tokio::task::spawn_blocking(look).await;
                if let Ok(Some((kind, from))) = found {
                    let from = LinkFrom {
                        harness: "claude".to_string(),
                        session_id: from,
                    };
                    told(&state, kind, from, child).await;
                }
            });
        }
        _ => {}
    }
}

/// The session a transcript says it goes on in, from its last rows.
fn goes_on_in(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(TAIL_BYTES)))
        .ok()?;
    let mut bytes = Vec::new();
    file.take(TAIL_BYTES).read_to_end(&mut bytes).ok()?;
    continued_in_of(String::from_utf8_lossy(&bytes).lines())
}

/// What Claude Code keeps beside its transcripts about a background copy: the
/// rows of a copy of a copy name the first session, only this names the last.
fn copied_in_background(dir: &Path, session: &str) -> Option<String> {
    let jobs = dir.parent()?.join("jobs");
    let short = session.get(..8).unwrap_or(session);
    for name in [session, short] {
        let Ok(file) = std::fs::File::open(jobs.join(name).join("state.json")) else {
            continue;
        };
        let mut text = String::new();
        if file.take(TAIL_BYTES * 4).read_to_string(&mut text).is_err() {
            continue;
        }
        let job: Value = serde_json::from_str(&text).unwrap_or_default();
        let parent = job.get("forkParentSessionId").and_then(Value::as_str);
        if let Some(parent) = parent.filter(|p| is_plain_token(p)) {
            return Some(parent.to_string());
        }
    }
    None
}

/// Who a new Claude Code session is from, by the files of its folder.
fn named_by_a_neighbour(dir: &Path, cwd: &str, session: &str) -> Option<(LinkKind, String)> {
    if let Some(parent) = copied_in_background(dir, session) {
        return Some((LinkKind::Way, parent));
    }
    let folder = dir.join(kb_core::session_bundle::claude_project_slug(cwd));
    let now = SystemTime::now();
    let mut files: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let at = e.metadata().ok().filter(|m| m.is_file())?.modified().ok()?;
            let young = now.duration_since(at).is_ok_and(|age| age < TAIL_AGE);
            let ours = path.extension().is_some_and(|x| x == "jsonl");
            (young && ours).then_some((at, path))
        })
        .collect();
    files.sort_by(|a, b| b.cmp(a));
    files.into_iter().take(TAIL_FILES).find_map(|(_, path)| {
        let old = path.file_stem()?.to_str()?.to_string();
        let here = old != session && goes_on_in(&path).as_deref() == Some(session);
        (here && is_plain_token(&old)).then_some((LinkKind::Continued, old))
    })
}

// ---------------------------------------------------------------------------
// What the captures say
// ---------------------------------------------------------------------------

/// The transcript in a capture, while the budget lasts.
fn transcript(path: &Path, budget: &mut u64) -> Option<String> {
    let size = std::fs::metadata(path).ok()?.len();
    *budget = budget.checked_sub(size)?;
    let html = std::fs::read_to_string(path).ok()?;
    kb_core::sessions::recover_jsonl_from_capture(&html)
}

/// A session as its captures have it: a long one is stored in parts, and only all
/// of them together are the conversation.
#[derive(Debug, Clone)]
struct Whole {
    session: String,
    harness: String,
    /// Of the first part: its row keeps where the session is from.
    artifact_id: String,
    paths: Vec<PathBuf>,
}

async fn whole(state: &Arc<KbHandles>, session: &str, harness: &str) -> Option<Whole> {
    let parts = session_chain_parts(state, session).await;
    let ids = widen_session_ids(session, &parts);
    let (mut places, _) = locate_captures(state, &ids).await;
    let artifact_id = places.get(session)?.1.clone();
    let paths = ids.iter().map(|id| Some(places.remove(id)?.2));
    Some(Whole {
        session: session.to_string(),
        harness: harness.to_string(),
        artifact_id,
        paths: paths.collect::<Option<Vec<_>>>()?,
    })
}

/// The text of a conversation as kb has it saved, all its parts; `None` when it is
/// not, or is larger than one look reads.
pub(crate) async fn saved_text(
    state: &Arc<KbHandles>,
    session: &str,
    harness: &str,
) -> Option<String> {
    let whole = whole(state, session, harness).await?;
    let read = tokio::task::spawn_blocking(move || {
        let mut budget = LOOK_BYTES;
        let mut text = String::new();
        for path in &whole.paths {
            text.push_str(&transcript(path, &mut budget)?);
            if !text.ends_with('\n') {
                text.push('\n');
            }
        }
        Some(text)
    });
    read.await.ok().flatten()
}

/// The messages of a session, and how many lines its first part has: a line of
/// its own is only named in that one.
struct Told {
    messages: Messages,
    first_part: i64,
}

impl Told {
    fn own_from(&self, shared: &Shared) -> Option<i64> {
        Some(shared.own_from_line).filter(|line| *line <= self.first_part + 1)
    }
}

/// With `key`: only of a session that holds this message, told by a plain search
/// first, because most neighbours have nothing in common.
fn told_by(whole: &Whole, key: Option<&str>, budget: &mut u64) -> Option<Told> {
    let mut jsonl = String::new();
    let mut first_part = 0;
    for path in &whole.paths {
        let part = transcript(path, budget)?;
        if jsonl.is_empty() {
            first_part = i64::try_from(part.lines().count()).ok()?;
        }
        jsonl.push_str(&part);
        if !jsonl.ends_with('\n') {
            jsonl.push('\n');
        }
    }
    // The time in the key of omp stands apart from the id.
    let id = key.map(|k| k.split('@').next().unwrap_or(k));
    id.is_none_or(|id| jsonl.contains(id)).then(|| Told {
        messages: messages_of(&whole.harness, &jsonl),
        first_part,
    })
}

/// An origin that was found, and whose it is.
#[derive(Debug, Clone, PartialEq)]
struct Found {
    session: String,
    artifact_id: String,
    origin: FileOrigin,
    own_from_line: Option<i64>,
}

fn found(child: &Whole, told: &Told, from: &Whole, shared: &Shared) -> Found {
    Found {
        session: child.session.clone(),
        artifact_id: child.artifact_id.clone(),
        origin: FileOrigin {
            kind: shared.kind,
            harness: from.harness.clone(),
            session_id: from.session.clone(),
            left_at: shared.left_at.clone(),
            proof: LinkProof::SharedMessages,
        },
        own_from_line: told.own_from(shared),
    }
}

/// Another session of the same folder, for [`among`].
#[derive(Debug, Clone)]
struct Near {
    whole: Whole,
    first_message_key: Option<String>,
    has_origin: bool,
}

/// Compare the transcript of `own` with its neighbours: where it is from, and
/// which of them is a copy of it.
fn among(own: &Whole, mine: &Told, near: Vec<Near>, budget: &mut u64) -> Vec<Found> {
    let Some(first) = mine.messages.list.first() else {
        return Vec::new();
    };
    let keys: HashSet<&str> = mine.messages.list.iter().map(|m| m.key.as_str()).collect();
    let mut parents: Vec<(i64, bool, Found)> = Vec::new();
    let mut copies = Vec::new();
    for other in near {
        let starts_here = other.first_message_key.as_deref();
        let starts_here = starts_here.filter(|k| keys.contains(k));
        let key = starts_here.unwrap_or(&first.key);
        let Some(theirs) = told_by(&other.whole, Some(key), budget) else {
            continue;
        };
        let Some(shared) = compare(&theirs.messages, &mine.messages) else {
            continue;
        };
        if shared.kind != LinkKind::Same && shared.younger == Younger::First {
            if !other.has_origin {
                copies.push(found(&other.whole, &theirs, own, &shared));
            }
            continue;
        }
        let from = found(own, mine, &other.whole, &shared);
        parents.push((shared.own_from_line, !other.has_origin, from));
    }
    // A copy of a copy shares messages with both: its own parent has the most.
    let parent = parents
        .into_iter()
        .max_by_key(|(line, first, _)| (*line, *first));
    copies.extend(parent.map(|(_, _, found)| found));
    copies
}

/// What `child` has in common with the session it is known to be from, and its
/// first own line.
async fn against(
    state: &Arc<KbHandles>,
    child: &Whole,
    parent: &str,
) -> Option<(Shared, Option<i64>)> {
    let parent = whole(state, parent, &child.harness).await?;
    let child = child.clone();
    let compared = tokio::task::spawn_blocking(move || {
        let mut budget = LOOK_BYTES;
        let theirs = told_by(&parent, None, &mut budget)?;
        let mine = told_by(&child, None, &mut budget)?;
        let shared = compare_with_parent(&theirs.messages, &mine.messages)?;
        let own = mine.own_from(&shared);
        Some((shared, own))
    });
    compared.await.ok()?
}

/// Look for what the captures of `session` do not say of it: the point where it
/// leaves the parent it names, or the parent. `said`: what was read from the
/// transcript just now, when it is not stored. With `write` the row keeps it.
async fn look(
    state: &Arc<KbHandles>,
    kb: &str,
    session: &str,
    said: Option<OriginFacts>,
    write: bool,
) -> Vec<Found> {
    look_at(state, kb, session, said, write)
        .await
        .unwrap_or_default()
}

async fn look_at(
    state: &Arc<KbHandles>,
    kb: &str,
    session: &str,
    said: Option<OriginFacts>,
    write: bool,
) -> Option<Vec<Found>> {
    let ctx = state.kbs.get(&KbName::new(kb).ok()?)?;
    let rows = ctx.storage.sessions_link_rows(vec![session.to_string()]);
    let row = fold_rows(rows.await.ok()?).remove(session)?;
    if row.segment_of.is_some() {
        return None;
    }
    let facts = said.unwrap_or_else(|| row.facts.clone());
    let origin = facts.origin.or(row.facts.origin);
    let looked = facts.own_from_line.or(row.facts.own_from_line);
    let saved = ctx.storage.sessions_get(session.to_string()).await.ok()??;
    // A helper has a root. A run that an agent started has a parent only, and can be
    // a copy of another session like any other.
    if saved.root_session_id.is_some() {
        return None;
    }
    let own = whole(state, session, &row.harness).await?;
    let found = match origin {
        Some(origin) => {
            let points = origin.proof == LinkProof::ToolPointer && origin.left_at.is_unknown();
            // A dry run is no try: what it found is not kept.
            let tried = write && held(&state.terminals.links.tried).contains(session);
            if !points || tried {
                return None;
            }
            locate_capture(state, &origin.session_id).await?;
            if write {
                held(&state.terminals.links.tried).insert(session.to_string());
            }
            let (shared, own_from_line) = against(state, &own, &origin.session_id).await?;
            if write && shared.kind == LinkKind::Continued {
                held(&state.terminals.links.behind).insert(session.to_string());
            }
            vec![Found {
                session: own.session,
                artifact_id: own.artifact_id,
                origin: FileOrigin {
                    left_at: shared.left_at,
                    ..origin
                },
                own_from_line,
            }]
        }
        None if matches!(row.harness.as_str(), "claude" | "omp") && looked.is_none() => {
            let from = own.clone();
            let mine =
                tokio::task::spawn_blocking(move || told_by(&from, None, &mut { LOOK_BYTES }));
            let mine = mine.await.ok()??;
            let since = mine.messages.list.first().map(|m| m.at.clone());
            let since = since.and_then(|at| kb_core::timeparse::parse_iso_utc(&at))?;
            let ids = ctx
                .storage
                .sessions_link_neighbours(session.to_string(), since, LOOK_MOST)
                .await
                .ok()?;
            let rows = ctx.storage.sessions_link_rows(ids.clone()).await.ok()?;
            let mut rows = fold_rows(rows);
            let mut near = Vec::new();
            for id in ids {
                let Some(other) = rows.remove(&id) else {
                    continue;
                };
                if let Some(whole) = whole(state, &id, &other.harness).await {
                    near.push(Near {
                        whole,
                        first_message_key: other.facts.first_message_key,
                        has_origin: other.facts.origin.is_some(),
                    });
                }
            }
            let from = own.clone();
            let found =
                tokio::task::spawn_blocking(move || among(&from, &mine, near, &mut { LOOK_BYTES }));
            let found = found.await.ok()?;
            if write && !found.iter().any(|f| f.session == session) {
                let nothing = OriginFacts {
                    own_from_line: Some(LOOKED),
                    ..OriginFacts::default()
                };
                let artifact = own.artifact_id.clone();
                let _ = ctx.storage.sessions_set_origin(artifact, nothing).await;
            }
            found
        }
        None => return None,
    };
    if write {
        for one in &found {
            keep(state, kb, one).await;
        }
        for one in &found {
            ends_in(state, one).await;
        }
    }
    Some(found)
}

/// Put what was found on the row of the capture it is about.
async fn keep(state: &Arc<KbHandles>, kb: &str, one: &Found) {
    let Some(ctx) = KbName::new(kb).ok().and_then(|n| state.kbs.get(&n)) else {
        return;
    };
    let facts = OriginFacts {
        origin: Some(one.origin.clone()),
        first_message_key: None,
        own_from_line: one.own_from_line,
    };
    let artifact = one.artifact_id.clone();
    if let Err(e) = ctx.storage.sessions_set_origin(artifact, facts).await {
        tracing::warn!(kb = %kb, error = %e, "sessions_set_origin failed");
    }
}

/// `parent` has a new capture. A copy that was compared with the one before it
/// may have been made of more than that held, and what looked like the end of
/// the parent is none when the person wrote on in it.
async fn look_again(state: &Arc<KbHandles>, parent: &str) -> Vec<Found> {
    let parent = raw_session(parent);
    let known = known(state).await;
    let mut copies: Vec<(String, String, FileOrigin)> = Vec::new();
    for row in known.rows.values() {
        let Some(origin) = row.facts.origin.as_ref() else {
            continue;
        };
        let open = match origin.proof {
            LinkProof::SharedMessages => origin.kind == LinkKind::Continued,
            _ => held(&state.terminals.links.behind).contains(&row.session_id),
        };
        if origin.session_id == parent && open {
            copies.push((row.session_id.clone(), row.harness.clone(), origin.clone()));
        }
    }
    let mut out = Vec::new();
    for (session, harness, was) in copies.into_iter().take(LOOK_AGAIN) {
        let Some((kb, ..)) = locate_capture(state, &session).await else {
            continue;
        };
        let Some(child) = whole(state, &session, &harness).await else {
            continue;
        };
        let Some((shared, own_from_line)) = against(state, &child, parent).await else {
            continue;
        };
        if shared.kind == LinkKind::Same || shared.younger != Younger::Second {
            continue;
        }
        if shared.kind != LinkKind::Continued {
            held(&state.terminals.links.behind).remove(&session);
        }
        let now = FileOrigin {
            kind: match was.proof {
                LinkProof::SharedMessages => shared.kind,
                _ => was.kind,
            },
            left_at: shared.left_at,
            ..was.clone()
        };
        if now == was {
            continue;
        }
        let one = Found {
            session,
            artifact_id: child.artifact_id,
            origin: now,
            own_from_line,
        };
        keep(state, &kb, &one).await;
        out.push(one);
    }
    out
}

/// The parent's own file is read once more: the row that says where it goes on is
/// written after its last capture.
async fn ends_in(state: &Arc<KbHandles>, found: &Found) {
    if found.origin.harness != "claude" {
        return;
    }
    let sessions = state.config.read().await.sessions.clone();
    let parent = found.origin.session_id.clone();
    let cwd = lookup_session(state, &parent).await.and_then(|s| s.cwd);
    let look = move || {
        let cwd = cwd.as_deref();
        let path = kb_core::sessions::tail::resolve_live_transcript(&parent, &sessions, cwd)?;
        goes_on_in(&path)
    };
    let next = tokio::task::spawn_blocking(look).await.ok().flatten();
    if next.as_deref() != Some(found.session.as_str()) {
        return;
    }
    let from = LinkFrom {
        harness: "claude".to_string(),
        session_id: found.origin.session_id.clone(),
    };
    let child = LinkChild {
        harness: "claude".to_string(),
        session_id: Some(found.session.clone()),
        term: None,
    };
    told(state, LinkKind::Continued, from, child).await;
}

/// One stored part of a session.
#[derive(Debug, Clone)]
struct Piece {
    session: String,
    kb: String,
    artifact_id: String,
    path: PathBuf,
}

/// The stored parts of a whole session, or `None` when one of them is not there.
async fn pieces(state: &Arc<KbHandles>, session: &str) -> Option<Vec<Piece>> {
    let parts = session_chain_parts(state, session).await;
    let ids = widen_session_ids(session, &parts);
    let (mut places, _) = locate_captures(state, &ids).await;
    let piece = |id: String| {
        let (kb, artifact_id, path, _) = places.remove(&id)?;
        Some(Piece {
            session: id,
            kb,
            artifact_id,
            path,
        })
    };
    ids.into_iter().map(piece).collect()
}

fn texts_of(pieces: &[Piece], budget: &mut u64) -> Option<Vec<String>> {
    let text = |p: &Piece| transcript(&p.path, budget);
    pieces.iter().map(text).collect()
}

async fn keep_shared(state: &Arc<KbHandles>, pieces: Vec<Piece>, parts: Vec<SharedPart>) {
    for (piece, part) in pieces.into_iter().zip(parts) {
        let ctx = KbName::new(&piece.kb).ok().and_then(|n| state.kbs.get(&n));
        let (Some(ctx), Some(column)) = (ctx, part.to_column()) else {
            continue;
        };
        let stored = ctx.storage.sessions_set_shared(piece.artifact_id, column);
        if let Err(e) = stored.await {
            tracing::warn!(kb = %piece.kb, error = %e, "sessions_set_shared failed");
        }
    }
}

/// Find what the family of `session` has in common, and keep it on the rows.
///
/// All of them are read when one is not compared with each of the others yet, or
/// when the older one was captured only up to a place before the copy was made.
/// Else a new capture has only more of its own: with `new`, that one is read.
async fn share(state: &Arc<KbHandles>, session: &str, new: bool) {
    let known = known(state).await;
    let whole = known.whole(session).to_string();
    let family = known.links.copies(&whole);
    let mut family: Vec<String> = family
        .into_iter()
        .filter(|id| known.rows.contains_key(id))
        .collect();
    if family.len() < 2 {
        return;
    }
    if family.len() > SHARE_MOST {
        tracing::warn!("session links: a family of more sessions than are compared");
        family.truncate(SHARE_MOST);
    }
    let shares = &known.shares;
    let mut again = false;
    if new && family.contains(&whole) {
        again = goes_on_alone(state, &known, &whole, &family).await;
    }
    let lacks = |a: &String| family.iter().any(|b| a != b && !shares.compared(a, b));
    if !again {
        if !family.iter().any(lacks) {
            return;
        }
        let book = &state.terminals.links;
        let first = held(&book.compared).insert(family.join(" "));
        // Its file could not be read then; this is a new one.
        if !(first || (new && shares.is_empty(&whole))) {
            return;
        }
    }
    let mut all: Vec<(String, String, Vec<Piece>)> = Vec::new();
    for id in family {
        let harness = known.rows[&id].harness.clone();
        if let Some(pieces) = pieces(state, &id).await {
            all.push((id, harness, pieces));
        }
    }
    let compared = tokio::task::spawn_blocking(move || compare_all(all, &mut { LOOK_BYTES }));
    for (pieces, parts) in compared.await.unwrap_or_default() {
        keep_shared(state, pieces, parts).await;
    }
    state.terminals.links.touch();
}

/// Read the new capture of `whole` for what is its own. True when that shows that
/// an older capture of it had less than its copy: then the two are to be compared
/// again.
async fn goes_on_alone(
    state: &Arc<KbHandles>,
    known: &Known,
    whole: &str,
    family: &[String],
) -> bool {
    let Some(pieces) = pieces(state, whole).await else {
        return false;
    };
    let was: Option<Vec<SharedPart>> = pieces
        .iter()
        .map(|p| known.shares.part(&p.session).cloned())
        .collect();
    let Some(was) = was else {
        // A new part, or it was never compared.
        return !known.shares.is_empty(whole);
    };
    let read = pieces.clone();
    let now = tokio::task::spawn_blocking(move || {
        let texts = texts_of(&read, &mut { LOOK_BYTES })?;
        Some(went_on(&texts, &was))
    });
    let Ok(Some(now)) = now.await else {
        return false;
    };
    let behind = now.iter().flat_map(|part| &part.common).any(|mine| {
        let theirs = known.shares.common(&mine.with, whole);
        let same = |c: &&kb_core::sessions::shared::Common| c.since == mine.since;
        family.contains(&mine.with) && mine.since.is_some() && theirs.filter(same).is_some()
    });
    if !behind {
        keep_shared(state, pieces, now).await;
        state.terminals.links.touch();
    }
    behind
}

/// Compare each with all the others; the texts of one session are in memory at a
/// time. One that cannot be read is left out.
fn compare_all(
    all: Vec<(String, String, Vec<Piece>)>,
    budget: &mut u64,
) -> Vec<(Vec<Piece>, Vec<SharedPart>)> {
    let mut read = Vec::new();
    for (id, harness, pieces) in all {
        let Some(texts) = texts_of(&pieces, budget) else {
            continue;
        };
        let keys = texts.iter().flat_map(|t| keys_of(&harness, t));
        let keys: HashSet<String> = keys.collect();
        read.push((id, harness, pieces, keys));
    }
    let mut keys: Vec<(String, HashSet<String>)> = Vec::new();
    for (id, _, _, of) in &mut read {
        keys.push((id.clone(), std::mem::take(of)));
    }
    let mut out = Vec::new();
    let mut budget = LOOK_BYTES;
    for (id, harness, pieces, _) in read {
        let Some(texts) = texts_of(&pieces, &mut budget) else {
            continue;
        };
        let at = keys.iter().position(|(other, _)| *other == id);
        let own = at.map(|at| keys.swap_remove(at));
        let parts = shared_parts(&harness, &texts, &keys);
        keys.extend(own);
        out.push((pieces, parts));
    }
    out
}

/// Compare the families nobody compared yet: once after a start, slowly, and when
/// new links were found without a capture.
async fn share_the_rest(state: &Arc<KbHandles>) {
    tokio::time::sleep(SHARE_AFTER).await;
    loop {
        let known = known(state).await;
        let mut seen: HashSet<String> = HashSet::new();
        for (session, link) in known.links.origins() {
            if !link.kind.copies() {
                continue;
            }
            let family = known.links.copies(session);
            let saved = family.iter().filter(|id| known.rows.contains_key(*id));
            if saved.count() < 2 || !seen.insert(family[0].clone()) {
                continue;
            }
            let lacks = |a: &String| {
                let others = family.iter().filter(|b| known.rows.contains_key(*b));
                let mut others = others.filter(|b| *b != a);
                known.rows.contains_key(a) && others.any(|b| !known.shares.compared(a, b))
            };
            if family.iter().any(lacks) {
                let before = known.of_family(session);
                share(state, session, false).await;
                if crate::session_links::known(state).await.of_family(session) != before {
                    changed(state);
                }
                tokio::time::sleep(SHARE_PAUSE).await;
            }
        }
        state.terminals.links.uncompared.notified().await;
    }
}

/// What an event is about: one per change, none for a capture that says the same.
type Said = (String, LinkKind, LeftAt);

fn says(link: &Link) -> Said {
    (link.from.clone(), link.kind, link.left_at.clone())
}

/// Looks at every new capture (`session.captured`). Ends with the daemon and is
/// joined in `teardown_tasks` (#13).
pub(crate) fn spawn_reader(state: Arc<KbHandles>) -> tokio::task::JoinHandle<()> {
    use tokio::sync::broadcast::error::RecvError;
    let mut events = state.bus.subscribe();
    let mut shutdown = state.shutdown.subscribe();
    tokio::spawn(async move {
        let read = async {
            let known = known(&state).await;
            let mut before: HashMap<String, Said> = HashMap::new();
            for (child, link) in known.links.origins() {
                before.insert(child.clone(), says(link));
            }
            loop {
                let event = match events.recv().await {
                    Ok(event) if event.type_ == "session.captured" => event,
                    Ok(_) => continue,
                    Err(RecvError::Lagged(_)) => {
                        state.terminals.links.touch();
                        state.terminals.links.uncompared.notify_one();
                        continue;
                    }
                    Err(RecvError::Closed) => return,
                };
                let field = |name: &str| event.payload[name].as_str().map(str::to_string);
                let (Some(kb), Some(session)) = (field("kb"), field("session_id")) else {
                    continue;
                };
                captured(&state, &kb, &session, &mut before).await;
            }
        };
        // Beside the captures, not between them.
        let both = async { tokio::join!(read, share_the_rest(&state)) };
        tokio::select! {
            _ = shutdown.wait_for(|&down| down) => {}
            _ = both => {}
        }
    })
}

/// `before`: what each session was said to be from.
async fn captured(
    state: &Arc<KbHandles>,
    kb: &str,
    session: &str,
    before: &mut HashMap<String, Said>,
) {
    let mut found = look(state, kb, session, None, true).await;
    state.terminals.links.touch();
    let again = look_again(state, session).await;
    if !again.is_empty() {
        found.extend(again);
        state.terminals.links.touch();
    }
    let family = known(state).await.of_family(session);
    share(state, session, true).await;
    let known = known(state).await;
    let mut changes = known.of_family(session) != family;
    for one in found.iter().map(|f| f.session.as_str()).chain([session]) {
        let now = known.links.origin(one).map(says);
        if before.get(one) != now.as_ref() {
            changes = true;
            match now {
                Some(now) => before.insert(one.to_string(), now),
                None => before.remove(one),
            };
        }
    }
    if changes {
        changed(state);
    }
}

// ---------------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------------

/// One end of a link in [`LinkReport`].
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportEnd {
    harness: String,
    session_id: String,
}

impl ReportEnd {
    fn is_ok(&self) -> bool {
        HARNESSES.contains(&self.harness.as_str()) && is_plain_token(&self.session_id)
    }
}

/// `POST /api/sessions/links` body. There is no field for who did it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkReport {
    /// The terminal the command runs in, and its session when the environment
    /// has it.
    term: String,
    #[serde(default)]
    session: Option<String>,
    /// The id of the act: the same one twice is one link.
    request: String,
    kind: LinkKind,
    state: LinkState,
    from: ReportEnd,
    child: ReportEnd,
}

#[derive(Debug, Serialize)]
struct LinkReported {
    changed: bool,
}

/// `POST /api/sessions/links` — an agent says which session its command opened
/// from which: before it does, and how it went. With the daemon's ordinary login,
/// always written as `agent`, and only for the verified session of a terminal.
pub async fn report(State(state): State<Arc<KbHandles>>, body: Bytes) -> Response<Body> {
    let ask: LinkReport = match parse_body(&body) {
        Ok(ask) => ask,
        Err(resp) => return resp,
    };
    let kind_ok = matches!(
        ask.kind,
        LinkKind::Way | LinkKind::Handover | LinkKind::Started | LinkKind::Question
    );
    let ends = ask.from.is_ok() && ask.child.is_ok();
    if !kind_ok || !ends || ask.request.len() > 64 || !is_plain_token(&ask.request) {
        return bad_request("no such link");
    }
    if raw_session(&ask.from.session_id) == raw_session(&ask.child.session_id) {
        return bad_request("a session is not from itself");
    }
    let sender = tell::session_in(&state, &ask.term).await;
    let sender = sender.map(|(row, _)| raw_session(&row.session_id).to_string());
    let sent = ask.session.as_deref().map(raw_session);
    let Some(sender) = sender.filter(|s| sent.is_none_or(|sent| sent == s)) else {
        return problem(
            ERR_NOT_CONFIRMED,
            StatusCode::CONFLICT,
            "Conflict",
            "kb cannot confirm that this comes from the session in that terminal",
        );
    };
    let row = LedgerRow {
        schema: SCHEMA.to_string(),
        // Of this sender alone: it cannot be the act of anybody else.
        request: format!("agent:{sender}:{}", ask.request),
        at: now_unix(),
        state: ask.state,
        kind: ask.kind,
        by: LinkBy::Agent,
        proof: LinkProof::Act,
        child: LinkChild {
            harness: ask.child.harness,
            session_id: Some(ask.child.session_id),
            term: None,
        },
        from: LinkFrom {
            harness: ask.from.harness,
            session_id: raw_session(&ask.from.session_id).to_string(),
        },
        left_at: LeftAt::default(),
    };
    let wrote = step(&state, move |acts| {
        match acts.iter().find(|a| a.request == row.request) {
            None => vec![row],
            Some(_) => next_row(acts, &row.request, |act| act.state = row.state),
        }
    });
    match wrote.await {
        Ok(changed) => no_store(Json(LinkReported { changed }).into_response()),
        Err(NotKept) => problem(
            ERR_NOT_KEPT,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal Server Error",
            "the link was not written down",
        ),
    }
}

#[derive(Debug, Deserialize)]
pub struct BackfillLinksQuery {
    #[serde(default)]
    apply: bool,
    /// Go on after this capture of this corpus: what the last answer said.
    kb: Option<String>,
    after: Option<String>,
    limit: Option<u32>,
}

/// What the header of an omp file says, read where the files are.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OmpHeaderLink {
    session_id: String,
    kind: LinkKind,
    from: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackfillLinksBody {
    #[serde(default)]
    omp: Vec<OmpHeaderLink>,
}

#[derive(Debug, Serialize)]
struct BackfillLink {
    session_id: String,
    from: String,
    kind: LinkKind,
    proof: LinkProof,
    #[serde(skip_serializing_if = "Option::is_none")]
    n: Option<u32>,
}

#[derive(Debug, Serialize)]
struct BackfillNext {
    kb: String,
    after: String,
}

#[derive(Debug, Serialize)]
struct BackfillLinksResponse {
    apply: bool,
    /// Captures read by this call.
    read: u32,
    links: Vec<BackfillLink>,
    /// Absent when every capture was read.
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<BackfillNext>,
}

/// `POST /api/sessions/backfill-links?apply=&kb=&after=&limit=` — read the stored
/// captures once for where each session is from, a page at a time; without
/// `apply` nothing is written. Behind `kb sessions backfill-tree --links`.
pub async fn backfill(
    State(state): State<Arc<KbHandles>>,
    Query(query): Query<BackfillLinksQuery>,
    body: Bytes,
) -> Response<Body> {
    let body: BackfillLinksBody = if body.is_empty() {
        BackfillLinksBody::default()
    } else {
        match serde_json::from_slice(&body) {
            Ok(body) => body,
            Err(_) => return bad_request("malformed request body"),
        }
    };
    let limit = query.limit.unwrap_or(BACKFILL_PAGE);
    let mut left = limit.clamp(1, BACKFILL_PAGE_MOST);
    let mut out = BackfillLinksResponse {
        apply: query.apply,
        read: 0,
        links: Vec::new(),
        next: None,
    };
    for said in body.omp {
        out.links.extend(omp_said(&state, said, query.apply).await);
    }
    // From the corpus and the capture where the last call stopped.
    let mut after = query.after.unwrap_or_default();
    let start = query.kb.unwrap_or_default();
    for (kb, ctx) in state.session_kbs() {
        let kb = kb.as_str();
        if kb < start.as_str() {
            continue;
        }
        let from = if kb == start {
            std::mem::take(&mut after)
        } else {
            String::new()
        };
        if left == 0 {
            // Another corpus is still to be read, from its beginning.
            out.next = Some(BackfillNext {
                kb: kb.to_string(),
                after: String::new(),
            });
            break;
        }
        let page = match ctx.storage.sessions_link_captures(from, left).await {
            Ok(page) => page,
            Err(e) => {
                tracing::warn!(kb = %kb, error = %e, "sessions_link_captures failed");
                continue;
            }
        };
        let full = page.len() as u32 == left;
        let last = page.last().map(|(artifact, ..)| artifact.clone());
        for (artifact, session, source_relative) in page {
            out.read += 1;
            left -= 1;
            let path = ctx.source_path.join(source_relative);
            let links = read_capture(&state, kb, artifact, session, path, query.apply).await;
            out.links.extend(links);
        }
        if let Some(after) = last.filter(|_| full) {
            out.next = Some(BackfillNext {
                kb: kb.to_string(),
                after,
            });
            break;
        }
    }
    if query.apply && !out.links.is_empty() {
        changed(&state);
        state.terminals.links.uncompared.notify_one();
    }
    no_store(Json(out).into_response())
}

fn backfilled(session: &str, origin: &FileOrigin) -> BackfillLink {
    BackfillLink {
        session_id: session.to_string(),
        from: origin.session_id.clone(),
        kind: origin.kind,
        proof: origin.proof,
        n: origin.left_at.n,
    }
}

/// The links one stored capture has to tell.
async fn read_capture(
    state: &Arc<KbHandles>,
    kb: &str,
    artifact_id: String,
    session: String,
    path: PathBuf,
    apply: bool,
) -> Vec<BackfillLink> {
    let read = tokio::task::spawn_blocking(move || {
        let jsonl = transcript(&path, &mut { LOOK_BYTES })?;
        let mut scan = OriginScan::default();
        for line in jsonl.lines() {
            match serde_json::from_str::<Value>(line) {
                Ok(v) => scan.feed(&v),
                Err(_) => scan.skip(),
            }
        }
        Some(scan.finish())
    });
    let Ok(Some(facts)) = read.await else {
        return Vec::new();
    };
    if apply && facts != OriginFacts::default() {
        let ctx = KbName::new(kb).ok().and_then(|n| state.kbs.get(&n));
        if let Some(ctx) = ctx {
            let stored = ctx.storage.sessions_set_origin(artifact_id, facts.clone());
            if let Err(e) = stored.await {
                tracing::warn!(kb = %kb, error = %e, "sessions_set_origin failed");
            }
        }
    }
    let said = facts.origin.clone();
    let looked = look(state, kb, &session, Some(facts), apply).await;
    let mut out: Vec<BackfillLink> = looked
        .iter()
        .map(|f| backfilled(&f.session, &f.origin))
        .collect();
    if let Some(origin) = said.filter(|_| !out.iter().any(|l| l.session_id == session)) {
        out.push(backfilled(&session, &origin));
    }
    out
}

async fn omp_said(
    state: &Arc<KbHandles>,
    said: OmpHeaderLink,
    apply: bool,
) -> Option<BackfillLink> {
    let kind_ok = matches!(
        said.kind,
        LinkKind::Way | LinkKind::Continued | LinkKind::Question
    );
    let ids_ok = is_plain_token(&said.session_id) && is_plain_token(&said.from);
    if !kind_ok || !ids_ok || said.session_id == said.from {
        return None;
    }
    let saved = lookup_session(state, &said.session_id).await?;
    if saved.harness != "omp" {
        return None;
    }
    let origin = FileOrigin {
        kind: said.kind,
        harness: "omp".to_string(),
        session_id: said.from,
        left_at: LeftAt::default(),
        proof: LinkProof::ToolPointer,
    };
    let link = backfilled(&said.session_id, &origin);
    if apply {
        let ctx = state.kbs.get(&KbName::new(&saved.kb).ok()?)?;
        let facts = OriginFacts {
            origin: Some(origin),
            ..OriginFacts::default()
        };
        let stored = ctx.storage.sessions_set_origin(saved.artifact_id, facts);
        stored.await.ok()?;
    }
    Some(link)
}

/// For the tests of who sums: `new` is another way of `old`, with `common` in
/// both. `saved`: the ones that are.
#[cfg(test)]
pub(crate) fn copied(common: kb_core::sessions::shared::Common, saved: &[&str]) -> Shares {
    let origin = || FileOrigin {
        kind: LinkKind::Way,
        harness: "claude".to_string(),
        session_id: "old".to_string(),
        left_at: LeftAt::default(),
        proof: LinkProof::ToolPointer,
    };
    let mut rows = Vec::new();
    let mut parts = Vec::new();
    for id in saved {
        rows.push(LinkRow {
            session_id: id.to_string(),
            harness: "claude".to_string(),
            facts: OriginFacts {
                origin: (*id == "new").then(origin),
                ..OriginFacts::default()
            },
            ..LinkRow::default()
        });
        let mut common = common.clone();
        let with = if *id == "new" { "old" } else { "new" };
        common.with = with.to_string();
        let part = SharedPart {
            common: vec![common],
            changes: Vec::new(),
        };
        parts.push((id.to_string(), part));
    }
    let rows = fold_rows(rows);
    Shares::new(&resolve(&[], &rows), &rows, parts)
}

#[cfg(test)]
#[path = "session_links_tests.rs"]
mod tests;
