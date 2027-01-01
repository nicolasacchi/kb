//! Another way of a conversation, and going back in it (`docs/kb-term.md`).
//!
//! Both start from an exact copy of the tool's own session file, up to just
//! before one message of the operator, which the host makes under an id that is
//! chosen here. **Another way** opens the copy in a new terminal, through the
//! launch route (`way_from`). **Going back** opens it in the terminal the
//! conversation is in, and **returning** opens the earlier one there again; the
//! runner types `/resume` for that, on an empty prompt only. The files of the
//! project are not touched, and the earlier way stays as it is.
//!
//! - **Written down first.** The link is in the ledger as planned before
//!   anything happens ([`crate::session_links::plan_named`]), with the id the
//!   caller gave its press: the same press twice is one act. The id of the copy
//!   follows from what it is a copy of, so a copy that was made and never opened
//!   is used by the next press.
//! - **It succeeded when the session says so.** Only the verified start of the
//!   expected session in the terminal opens the link ([`bound`]). Another one
//!   that comes up is a failure with its own sentence; nothing at all is still
//!   waiting, and a late start completes it. Until then the runner goes on
//!   resuming the earlier one.
//! - **A terminal is changed only when nothing can be lost** ([`why_not_here`]):
//!   not while it works or asks, not with text on its prompt or a message on its
//!   way, not while something it started may still run, not while the same
//!   conversation is open twice, and not before kb has saved the last answer.
//!   What cannot be told is a refusal, and each has one plain sentence
//!   ([`TermWayWhy::words`]).
//!
//! - **One program for each session** ([`super::holders`]). A copy is made for its
//!   start, so the question "does it run already" is not asked of it; one that a
//!   program outside has is never taken. The earlier way is not opened while
//!   another program has it.
//!
//! Terminal tier (invariant #4): [`gate`] or [`gate_read`] is the first statement
//! of each route. No text of a message, a prompt or a command is logged, in an
//! event or in the ledger.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use kb_core::sessions::handoff::exact_copy::{place_of, Place};
use kb_core::sessions::links::{LedgerRow, LeftAt, LinkKind, LinkState};
use kb_core::sessions::live::{LiveState, SaveState};
use kb_core::sessions::shared::changed_since;
use kb_core::sessions::turn_open::{broken_off, last_answer, started_beside, turn_open};
use kb_core::terminal_pause::policy::{background_for, Background};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::OwnedMutexGuard;

use super::binding::is_valid_term_id;
use super::gate::{gate, gate_read};
use super::groups::raw_session;
use super::open_terms::label_of;
use super::pause::{self, RunnerFail};
use super::prompts::{bad_request, no_store, parse_body, problem};
use super::when_done::{dispatch_text_in, Stands};
use super::wire::{FsTailData, Harness, RunnerRequest, WayCopyData};
use super::{ask, holders, rules};
use crate::live_registry::LiveRow;
use crate::middleware::Identity;
use crate::routes::sessions::lookup_session;
use crate::routes::terms::{parse_harness, parse_term_items, plain_token, screen_text, TermItem};
use crate::session_links::{self, NamedAct};
use crate::state::KbHandles;

/// The runner's word that it copies and changes conversations
/// (`kb_term::wire::RUNNER_CAPABILITIES`).
const CAPABILITY: &str = "ways";

/// `urn:kb:errors:no-way` — it is not possible now; `reason` says why (409).
pub(crate) const ERR_NO_WAY: &str = "urn:kb:errors:no-way";
/// `urn:kb:errors:way-not-kept` — it could not be written down, so nothing was
/// done (500).
const ERR_NOT_KEPT: &str = "urn:kb:errors:way-not-kept";

/// From here on a start that did not come is said to take long.
const SLOW_SECS: i64 = 20;
/// The screen of a start is looked at after this long: before, it is not drawn.
const LOOK_AFTER_SECS: i64 = 4;
/// How much of the end of the tool's own file is read.
const TAIL_BYTES: u64 = 2 * 1024 * 1024;
/// More terminals than this are not remembered.
const STEPS_MAX: usize = 256;
/// Longest name a new way takes over.
const NAME_CHARS: usize = 60;
/// How long the program of a terminal counts as on its way to a session.
const OPENS_SECS: i64 = 120;
/// Most ways of one message whose copies were all opened already.
const COPIES_MAX: u32 = 200;

fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

// ---------------------------------------------------------------------------
// The wire
// ---------------------------------------------------------------------------

// (Plain comments on what is exported: ts-rs would copy doc comments into the
// generated TS files.)

// Why it is not possible now. The words are on [`TermWayNo`].
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TermWayWhy {
    TooOld,
    NoRunner,
    First,
    NotOpen,
    OpenTwice,
    OpenElsewhere,
    Pausing,
    Asks,
    Works,
    WorksNow,
    Beside,
    BesideUnknown,
    Queued,
    Text,
    Unread,
    Changed,
    Left,
    Saving,
    NoFile,
    NoEarlierFile,
    NoFolder,
    NotRecognised,
    OpenCall,
    NoMessage,
    TooLarge,
    TwoPlaces,
    NotCopied,
    OtherSession,
    AsksAtStart,
    Slow,
}

impl TermWayWhy {
    pub(crate) fn words(self) -> &'static str {
        use TermWayWhy as W;
        match self {
            W::TooOld => "Needs the newer kb and kb-term on this computer.",
            W::NoRunner => "The terminals do not answer now. Try again in a moment.",
            W::First => "This is the first message, so there is nothing to go back to.",
            W::NotOpen => "This conversation is not open in a terminal.",
            W::OpenTwice => "This conversation is open in two terminals. Close one first.",
            W::OpenElsewhere => "The earlier way is open in another terminal.",
            W::Pausing => "This terminal is being paused.",
            W::Asks => "The program is asking something. Answer it first.",
            W::Works => "It is working. Stop it first, or try another way.",
            W::WorksNow => "It is working. This is possible when it stops.",
            W::Beside => "A command is still running in the background. Wait or stop it first.",
            W::BesideUnknown => {
                "kb cannot see whether something still runs in the background here. \
                 It knows after the next answer."
            }
            W::Queued => "A message is waiting to be sent here. Send it or remove it first.",
            W::Text => "There is text on the prompt. Send it or clear it first.",
            W::Unread => {
                "kb cannot see whether the prompt is empty, so it does not touch this terminal."
            }
            W::Changed => "Text came on the prompt meanwhile. Nothing was changed.",
            W::Left => {
                "kb could not see its own text on the prompt, so it did not send it. \
                 Clear the prompt and try again."
            }
            W::Saving => "kb is still saving this conversation. Try again in a moment.",
            W::NoFile => {
                "The original file of this conversation is no longer on this computer. \
                 You can continue it with Hand over."
            }
            W::NoEarlierFile => {
                "The original file of the earlier way is no longer on this computer. \
                 You can still read it in kb."
            }
            W::NoFolder => "The folder of this conversation is no longer there.",
            W::NotRecognised => {
                "kb does not recognise this version's files, so it did not copy anything."
            }
            W::OpenCall => "A command before this point never ended, so kb did not copy anything.",
            W::NoMessage => {
                "kb did not find this message in the original file of the conversation."
            }
            W::TooLarge => "The file of this conversation is too large to copy.",
            W::TwoPlaces => {
                "This conversation is on this computer in two places, so kb did not copy anything."
            }
            W::NotCopied => "kb could not copy the conversation on this computer.",
            W::OtherSession => {
                "The terminal opened a different conversation. The earlier way is still here."
            }
            W::AsksAtStart => "The program is asking something. Answer it in the terminal.",
            W::Slow => "It is taking longer than usual. The earlier way is safe.",
        }
    }
}

// `term`: the terminal the words are about, when it is another one.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TermWayNo {
    pub why: TermWayWhy,
    pub words: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub term: Option<String>,
}

impl From<TermWayWhy> for TermWayNo {
    fn from(why: TermWayWhy) -> Self {
        TermWayNo {
            why,
            words: why.words().to_string(),
            term: None,
        }
    }
}

// What the two actions would do at one message, and why not. `n` and `after`
// count the person's messages: its own number, and those behind it. Both are
// absent for a message that was left behind, or that kb has not saved yet.
// `changed_files`: the ones kb knows of, changed since the message; absent when
// kb cannot tell. `works`: the conversation goes on now. `stopped`: its last
// answer was broken off, and what it wrote may not be in kb.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TermWayPlan {
    pub session_id: String,
    pub harness: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub turn_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub term: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub n: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub after: Option<u32>,
    pub first: bool,
    pub in_a_turn: bool,
    pub pictures: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub changed_files: Option<Vec<String>>,
    pub works: bool,
    pub stopped: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub no_way: Option<TermWayNo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub no_back: Option<TermWayNo>,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TermWayAct {
    Way,
    Back,
    Return,
}

// The last change of a terminal's conversation, and how it stands. `planned`:
// the session has not said that it began; `no` then says what to do, or that it
// takes long. `failed`: another one came up, or none was opened. `turn_id`: the
// message the act was at, as long as the daemon that heard the press runs.
// `fresh`: nothing was sent in the new session yet.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TermWayStep {
    pub act: TermWayAct,
    pub request: String,
    pub term: String,
    pub state: LinkState,
    pub from_session_id: String,
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub turn_id: Option<String>,
    pub fresh: bool,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub at_unix: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub no: Option<TermWayNo>,
}

// What a launch with `way_from` adds to the answer of a launch. `session_id` is
// absent for the first message: a new session begins there. `again`: this press
// was heard before, and the terminal is that one.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TermWayMade {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub session_id: Option<String>,
    pub from_last_step: bool,
    pub again: bool,
}

// ---------------------------------------------------------------------------
// What is remembered
// ---------------------------------------------------------------------------

/// The last change of one terminal's conversation, in memory: a restart keeps
/// what the ledger has of it.
#[derive(Debug, Clone)]
struct Step {
    act: TermWayAct,
    /// As the ledger has it.
    request: String,
    from: String,
    /// Absent for a new session at the first message, until it began.
    to: Option<String>,
    /// The message it was at.
    turn: Option<String>,
    at: i64,
    state: LinkState,
    why: Option<TermWayWhy>,
}

/// On [`TerminalState`](super::TerminalState). In memory only.
#[derive(Debug, Default)]
pub(crate) struct WaysBook {
    /// One act of a conversation at a time.
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    steps: Mutex<HashMap<String, Step>>,
}

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl WaysBook {
    async fn one(&self, session: &str) -> OwnedMutexGuard<()> {
        let lock = {
            let mut locks = held(&self.locks);
            locks.retain(|_, lock| Arc::strong_count(lock) > 1);
            Arc::clone(locks.entry(session.to_string()).or_default())
        };
        lock.lock_owned().await
    }

    fn note(&self, term: &str, step: Step) {
        let mut steps = held(&self.steps);
        if steps.len() >= STEPS_MAX && !steps.contains_key(term) {
            steps.clear();
        }
        steps.insert(term.to_string(), step);
    }

    fn of(&self, term: &str) -> Option<Step> {
        held(&self.steps).get(term).cloned()
    }

    fn of_request(&self, request: &str) -> Option<(String, Step)> {
        let steps = held(&self.steps);
        let found = steps.iter().find(|(_, s)| s.request == request);
        found.map(|(term, step)| (term.clone(), step.clone()))
    }

    /// It did not happen.
    fn fail(&self, term: &str, request: &str, why: TermWayWhy) {
        if let Some(step) = held(&self.steps).get_mut(term) {
            if step.request == request && step.state != LinkState::Opened {
                step.state = LinkState::Failed;
                step.why = Some(why);
            }
        }
    }
}

/// The terminal, other than `except`, whose program was told to open `session` and
/// has not said yet that it did.
pub(crate) fn opens_in(state: &KbHandles, session: &str, except: Option<&str>) -> Option<String> {
    let since = now_unix() - OPENS_SECS;
    let steps = held(&state.terminals.ways.steps);
    let mut waits = steps.iter().filter(|(term, step)| {
        let to_it = step.to.as_deref() == Some(session);
        to_it
            && step.state == LinkState::Planned
            && step.at >= since
            && Some(term.as_str()) != except
    });
    waits.next().map(|(term, _)| term.clone())
}

/// `session` holds `term` now (every binding path leads here, through
/// [`super::groups::bound`]). A terminal whose conversation kb changed resumes
/// what is open in it from now on, unless something else came up than was asked
/// for.
pub(crate) async fn bound(state: &Arc<KbHandles>, session: &str, term: &str) {
    let session = raw_session(session);
    // Another one may have taken the terminal since.
    let holder = state.live_registry.session_for_term(term, now_unix());
    if holder.is_none_or(|(row, ..)| raw_session(&row.session_id) != session) {
        return;
    }
    let noted = {
        let mut steps = held(&state.terminals.ways.steps);
        steps.get_mut(term).map(|step| {
            // At the first message a new session begins, and nobody knows its name.
            let right = step.to.as_deref().is_none_or(|to| to == session);
            if right {
                step.state = LinkState::Opened;
                step.why = None;
                // From now on every page of the terminal can be told of it.
                step.to.get_or_insert_with(|| session.to_string());
            } else if step.state == LinkState::Planned && session != step.from {
                step.state = LinkState::Failed;
                step.why = Some(TermWayWhy::OtherSession);
            }
            (step.act, step.state)
        })
    };
    let changed_here = match noted {
        Some((TermWayAct::Way, _)) => return super::events::emit_row_changed(state, term),
        Some((_, stands)) => stands == LinkState::Opened,
        // After a restart of kb only the ledger knows it.
        None => {
            let back = |a: &LedgerRow| {
                a.kind == LinkKind::Back
                    && a.state == LinkState::Opened
                    && a.child.term.as_deref() == Some(term)
            };
            let acts = session_links::named_acts(state).await;
            if !acts.is_some_and(|acts| acts.iter().any(back)) {
                return;
            }
            true
        }
    };
    if changed_here {
        let req = RunnerRequest::Swapped {
            id: term.to_string(),
            to_sid: session.to_string(),
        };
        if let Err(e) = pause::run(state, &req).await {
            tracing::warn!(term = %term, error = ?e, "the runner did not take the new session");
        }
    }
    super::events::emit_row_changed(state, term);
}

// ---------------------------------------------------------------------------
// What stands in the way
// ---------------------------------------------------------------------------

fn of_runner(fail: RunnerFail) -> TermWayWhy {
    match fail {
        RunnerFail::TooOld => TermWayWhy::TooOld,
        _ => TermWayWhy::NoRunner,
    }
}

/// A refusal of the runner's `copy` or `swap`, by its code alone: what the host
/// wrote is not passed on.
fn of_refusal(fail: RunnerFail) -> TermWayWhy {
    use TermWayWhy as W;
    let RunnerFail::Refused { code, .. } = fail else {
        return of_runner(fail);
    };
    match code.as_str() {
        "copy:too_old" => W::TooOld,
        "copy:first_message" => W::First,
        "copy:no_message" => W::NoMessage,
        "copy:not_recognised" => W::NotRecognised,
        "copy:open_call" => W::OpenCall,
        "copy:no_file" => W::NoFile,
        "copy:ambiguous" => W::TwoPlaces,
        "copy:too_large" => W::TooLarge,
        "way:busy" | "pausing" => W::Pausing,
        "way:text" => W::Text,
        "way:unread" | "way:foreground" => W::Unread,
        "way:changed" => W::Changed,
        "way:left" => W::Left,
        "not-found" => W::NotOpen,
        c if c.starts_with("copy:") => W::NotCopied,
        _ => W::NoRunner,
    }
}

async fn terminals(state: &Arc<KbHandles>) -> Result<Vec<TermItem>, TermWayWhy> {
    let mut data = pause::run(state, &RunnerRequest::List {})
        .await
        .map_err(of_runner)?;
    pause::split_pause_facts(&mut data);
    parse_term_items(&data).ok_or(TermWayWhy::NoRunner)
}

/// Every terminal that has `session` open: the one it is bound to, and any that
/// was started with it and shows no other.
fn open_in(state: &KbHandles, items: &[TermItem], session: &str) -> Vec<String> {
    let now = now_unix();
    let bound = state.live_registry.term_for_session(session, now);
    let mut out: Vec<String> = bound.into_iter().collect();
    for item in items.iter().filter(|i| !i.stale && !i.pane_dead) {
        let resumed = item.resume_sid.as_deref().map(raw_session);
        if resumed != Some(session) || out.contains(&item.id) {
            continue;
        }
        let shows = state.live_registry.session_for_term(&item.id, now);
        if shows.is_none_or(|(row, ..)| raw_session(&row.session_id) == session) {
            out.push(item.id.clone());
        }
    }
    out
}

/// The end of the tool's own file of `session`. All that is taken from it is
/// whether a turn is open and the id of a message, so it is not scrubbed; it goes
/// nowhere.
async fn end_of_file(
    state: &Arc<KbHandles>,
    harness: &str,
    session: &str,
    cwd: &str,
    bytes: u64,
) -> Result<FsTailData, TermWayWhy> {
    let harness = match harness {
        "claude" => Harness::Claude,
        "omp" => Harness::Omp,
        _ => return Err(TermWayWhy::NotOpen),
    };
    let req = RunnerRequest::FsTail {
        harness,
        session_id: session.to_string(),
        cwd: cwd.to_string(),
        from: None,
        inode: None,
        max_bytes: Some(bytes),
        side: None,
    };
    let data = pause::run(state, &req).await.map_err(|fail| match fail {
        RunnerFail::Refused { code, .. } if code == "not-found" => TermWayWhy::NoFile,
        fail => of_runner(fail),
    })?;
    serde_json::from_value(data).map_err(|_| TermWayWhy::NoRunner)
}

/// Whether the prompt of `term` is empty, as the runner reads the screen.
pub(super) async fn prompt_is_empty(
    state: &Arc<KbHandles>,
    term: &str,
) -> Result<Option<bool>, TermWayWhy> {
    #[derive(Deserialize)]
    struct Reply {
        terms: Vec<Row>,
    }
    #[derive(Deserialize)]
    struct Row {
        id: String,
        tmux: Option<Facts>,
    }
    #[derive(Deserialize)]
    struct Facts {
        composer_empty: Option<bool>,
    }
    let req = RunnerRequest::Memory {
        detail_ids: Some(vec![term.to_string()]),
    };
    let data = pause::run(state, &req).await.map_err(of_runner)?;
    let reply: Reply = serde_json::from_value(data).map_err(|_| TermWayWhy::NoRunner)?;
    let row = reply.terms.into_iter().find(|t| t.id == term);
    Ok(row.and_then(|t| t.tmux).and_then(|f| f.composer_empty))
}

/// How the conversation in a terminal stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    Works,
    /// Nothing was said since it began.
    Fresh,
    /// It is the person's turn. `beside`: what may still run in the background;
    /// `None` when that cannot be told. `stopped`: he broke the last answer off.
    Over {
        beside: Option<bool>,
        stopped: bool,
    },
}

/// The beats say it; the tool's own file does when they cannot. An answer that
/// was broken off with Escape has no beat, and after a restart none was heard.
fn turn_of(stands: Stands, runs: bool, live: LiveState, row: &LiveRow, file: Option<&str>) -> Turn {
    let works = matches!(live, LiveState::Working | LiveState::Stalled);
    let stopped = file.is_some_and(|lines| broken_off(&row.harness, lines));
    match stands {
        Stands::Begun if !runs => return Turn::Fresh,
        Stands::Over { helpers } => {
            let total = row.background.map(|b| b.total());
            let known = background_for(&row.harness, None, row.background_known, total);
            let beside = match known {
                _ if helpers => Some(true),
                Background::Unreported => None,
                Background::Total(n) => Some(n > 0),
            };
            return Turn::Over { beside, stopped };
        }
        Stands::Begun | Stands::Works | Stands::Unheard => {}
    }
    let heard = stands != Stands::Unheard;
    match file.map(|lines| (turn_open(&row.harness, lines), lines)) {
        Some((Some(false), lines)) => {
            // Of omp only its own count says what it started.
            let none = row.harness == "claude" && !started_beside(lines);
            Turn::Over {
                beside: none.then_some(false),
                stopped,
            }
        }
        Some((Some(true), _)) => Turn::Works,
        Some((None, _)) | None if heard || works => Turn::Works,
        Some((None, _)) | None => Turn::Over {
            beside: None,
            stopped: false,
        },
    }
}

/// The conversation in a terminal, as far as an act has to know it.
struct Here {
    row: LiveRow,
    turn: Turn,
    asks: bool,
    /// The end of the tool's own file, when it was read.
    file: Option<Result<String, TermWayWhy>>,
}

async fn look_at(state: &Arc<KbHandles>, term: &str, items: &[TermItem]) -> Option<Here> {
    let (row, live, _) = state.live_registry.session_for_term(term, now_unix())?;
    let session = raw_session(&row.session_id).to_string();
    let stands = state.terminals.when_done.stands(&row.session_id);
    let runs = state.terminals.unsaved.runs(&row.session_id);
    let file = if stands == Stands::Begun && !runs {
        None
    } else {
        let started = items.iter().find(|i| i.id == term);
        let cwd = started.and_then(|i| i.cwd.clone()).or(row.cwd.clone());
        let cwd = cwd.unwrap_or_default();
        let read = end_of_file(state, &row.harness, &session, &cwd, TAIL_BYTES).await;
        Some(read.map(|tail| tail.lines))
    };
    let lines = file.as_ref().and_then(|f| f.as_deref().ok());
    let turn = turn_of(stands, runs, live, &row, lines);
    Some(Here {
        asks: row.blocked || row.request.is_some(),
        row,
        turn,
        file,
    })
}

/// Whether kb has saved what was said in `session` up to its last answer: then
/// the earlier way can be read in kb when the terminal has left it.
async fn is_saved(state: &Arc<KbHandles>, session: &str, here: &Here, saved: Option<&str>) -> bool {
    let said = state.live_registry.save_of(&here.row.session_id);
    if matches!(said, Some(SaveState::Behind | SaveState::Missing)) {
        return false;
    }
    // Where no session was ever saved there is nothing to wait for.
    if !state.kbs.values().any(|c| c.storage.has_session_rows()) {
        return true;
    }
    let Some(saved) = saved else { return false };
    let Some(Ok(lines)) = &here.file else {
        return false;
    };
    match last_answer(&here.row.harness, session, lines) {
        Some(id) => saved.contains(&id),
        // It is further back than what was read, behind an answer that was
        // stopped, or the tool gave it no id.
        None => {
            let stopped = matches!(here.turn, Turn::Over { stopped: true, .. });
            stopped || place_of(&here.row.harness, saved, None).is_some_and(|p| p.answered)
        }
    }
}

/// Why the conversation in `term` cannot be changed for another one now. `saved`
/// is its text in kb.
async fn why_not_here(
    state: &Arc<KbHandles>,
    term: &str,
    session: &str,
    items: &[TermItem],
    here: Option<&Here>,
    saved: Option<&str>,
) -> Option<TermWayWhy> {
    use TermWayWhy as W;
    let Some(here) = here.filter(|h| raw_session(&h.row.session_id) == session) else {
        return Some(W::NotOpen);
    };
    if open_in(state, items, session).iter().any(|t| t != term) {
        return Some(W::OpenTwice);
    }
    let planned = held(&state.terminals.pause.planned).contains_key(term);
    if planned || pause::is_busy(state, term) {
        return Some(W::Pausing);
    }
    if here.asks {
        return Some(W::Asks);
    }
    match here.turn {
        Turn::Works => return Some(W::Works),
        Turn::Over { beside: None, .. } => return Some(W::BesideUnknown),
        Turn::Over {
            beside: Some(true), ..
        } => return Some(W::Beside),
        Turn::Over { .. } | Turn::Fresh => {}
    }
    let sends = &state.terminals.when_done;
    let goes_on = state.terminals.go_on.waits_for(term);
    if sends.waits_for(term) || sends.sends_to(term) || goes_on || dispatch_text_in(state, term) {
        return Some(W::Queued);
    }
    match prompt_is_empty(state, term).await {
        Err(why) => return Some(why),
        Ok(None) => return Some(W::Unread),
        Ok(Some(false)) => return Some(W::Text),
        Ok(Some(true)) => {}
    }
    if let Some(Err(why)) = here.file {
        return Some(why);
    }
    if here.turn != Turn::Fresh && !is_saved(state, session, here, saved).await {
        return Some(W::Saving);
    }
    None
}

/// Whether the whole conversation can be copied: not while it is being written.
async fn why_not_now(
    state: &Arc<KbHandles>,
    session: &str,
    here: Option<&Here>,
) -> Option<TermWayWhy> {
    use TermWayWhy as W;
    match here {
        Some(here) if here.asks => Some(W::Asks),
        Some(here) => (here.turn == Turn::Works).then_some(W::WorksNow),
        // Perhaps it runs outside the terminals.
        None => {
            let live = state.live_registry.snapshot(now_unix());
            let works = live.iter().any(|(row, stands, _)| {
                raw_session(&row.session_id) == session && *stands == LiveState::Working
            });
            works.then_some(W::WorksNow)
        }
    }
}

// ---------------------------------------------------------------------------
// The copy
// ---------------------------------------------------------------------------

/// The id of the `nth` copy of a conversation up to one place. The same place
/// has the same id until that copy was opened, so no copy is made in vain.
/// `press` is part of it for the end of a conversation, which moves.
fn copy_id(kind: LinkKind, from: &str, turn: Option<&str>, press: &str, nth: u32) -> String {
    let press = if turn.is_none() { press } else { "" };
    let mut hash = Sha256::new();
    for part in ["kb-way/1", kind.as_str(), from, turn.unwrap_or(""), press] {
        hash.update(part.as_bytes());
        hash.update([0u8]);
    }
    hash.update(nth.to_be_bytes());
    let mut b: [u8; 16] = [0; 16];
    b.copy_from_slice(&hash.finalize()[..16]);
    // The shape of a random UUID.
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex = hex::encode(b);
    let parts = [
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
    ];
    parts.join("-")
}

/// The first copy of that place that nobody has opened, in kb or outside.
async fn unopened(
    state: &Arc<KbHandles>,
    acts: &[LedgerRow],
    kind: LinkKind,
    from: &str,
    turn: Option<&str>,
    press: &str,
) -> Option<String> {
    let outside = holders::held_outside(state).await;
    for nth in 0..COPIES_MAX {
        let id = copy_id(kind, from, turn, press, nth);
        let of_it = |a: &&LedgerRow| a.child.session_id.as_deref() == Some(id.as_str());
        let opened = acts
            .iter()
            .filter(of_it)
            .any(|a| a.state == LinkState::Opened);
        if opened
            || outside.contains(&id)
            || state
                .live_registry
                .term_for_session(&id, now_unix())
                .is_some()
        {
            continue;
        }
        if lookup_session(state, &id).await.is_none() {
            return Some(id);
        }
    }
    None
}

async fn copy(
    state: &Arc<KbHandles>,
    from: &str,
    to: &str,
    before: Option<&str>,
) -> Result<WayCopyData, TermWayWhy> {
    let req = RunnerRequest::Copy {
        sid: from.to_string(),
        to_sid: to.to_string(),
        before: before.map(str::to_string),
    };
    let data = pause::run(state, &req).await.map_err(of_refusal)?;
    let made: WayCopyData = serde_json::from_value(data).map_err(|_| TermWayWhy::NotCopied)?;
    if made.session_id == to {
        Ok(made)
    } else {
        Err(TermWayWhy::NotCopied)
    }
}

// ---------------------------------------------------------------------------
// The answers
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct Refusal {
    r#type: &'static str,
    title: &'static str,
    status: u16,
    detail: String,
    reason: TermWayWhy,
    #[serde(skip_serializing_if = "Option::is_none")]
    term: Option<String>,
}

/// The one refusal of every act here.
pub(crate) fn refuse(no: impl Into<TermWayNo>) -> Response<Body> {
    let no = no.into();
    let status = match no.why {
        TermWayWhy::NoRunner => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::CONFLICT,
    };
    let body = Refusal {
        r#type: ERR_NO_WAY,
        title: status.canonical_reason().unwrap_or("Conflict"),
        status: status.as_u16(),
        detail: no.words,
        reason: no.why,
        term: no.term,
    };
    let mut resp = (status, Json(body)).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/problem+json"),
    );
    no_store(resp)
}

fn not_kept() -> Response<Body> {
    problem(
        ERR_NOT_KEPT,
        StatusCode::INTERNAL_SERVER_ERROR,
        "Internal Server Error",
        "kb could not write this down, so nothing was changed",
    )
}

fn is_turn_id(turn: &str) -> bool {
    let hex = turn.strip_prefix("t-").unwrap_or("");
    (1..=12).contains(&hex.len()) && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The press of one button: made by the page, the same for a second try of it.
fn is_press(request: &str) -> bool {
    (8..=64).contains(&request.len()) && plain_token(request)
}

/// How the ledger names a press.
fn in_ledger(request: &str) -> String {
    format!("w_{request}")
}

fn act_of(kind: LinkKind) -> TermWayAct {
    match kind {
        LinkKind::Back => TermWayAct::Back,
        _ => TermWayAct::Way,
    }
}

/// The last change in `term`, by what is remembered and what is in the ledger.
async fn last_step(state: &Arc<KbHandles>, term: &str) -> Option<Step> {
    let noted = state.terminals.ways.of(term);
    let acts = session_links::named_acts(state).await.unwrap_or_default();
    let here = |a: &&LedgerRow| a.child.term.as_deref() == Some(term);
    let act = acts.iter().rev().find(here).filter(|a| {
        let newer = |s: &Step| s.request != a.request && s.at >= a.at;
        !noted.as_ref().is_some_and(newer)
    });
    let Some(act) = act else { return noted };
    let same = noted.filter(|s| s.request == act.request);
    let (turn, why) = same.map_or((None, None), |s| (s.turn, s.why));
    Some(Step {
        act: act_of(act.kind),
        request: act.request.clone(),
        from: act.from.session_id.clone(),
        to: act.child.session_id.clone(),
        turn,
        at: act.at,
        state: act.state,
        why,
    })
}

async fn as_told(state: &Arc<KbHandles>, term: &str, step: Step) -> Option<TermWayStep> {
    let now = now_unix();
    let shows = state.live_registry.session_for_term(term, now);
    let why = match step.state {
        LinkState::Opened => None,
        LinkState::Failed => step.why.or_else(|| {
            let other = shows.filter(|(r, ..)| raw_session(&r.session_id) != step.from);
            other.map(|_| TermWayWhy::OtherSession)
        }),
        LinkState::Planned => {
            let waited = now - step.at;
            if waited >= LOOK_AFTER_SECS && asks_at_start(state, term, shows.map(|s| s.0)).await {
                Some(TermWayWhy::AsksAtStart)
            } else {
                (waited >= SLOW_SECS).then_some(TermWayWhy::Slow)
            }
        }
    };
    let request = step.request.strip_prefix("w_").unwrap_or(&step.request);
    let to = step.to?;
    let fresh = match state.terminals.when_done.stands(&to) {
        Stands::Begun => !state.terminals.unsaved.runs(&to),
        Stands::Unheard => step.state == LinkState::Planned,
        Stands::Works | Stands::Over { .. } => false,
    };
    Some(TermWayStep {
        act: step.act,
        request: request.to_string(),
        term: term.to_string(),
        state: step.state,
        from_session_id: step.from,
        session_id: to,
        turn_id: step.turn,
        fresh,
        at_unix: step.at,
        no: why.map(TermWayNo::from),
    })
}

/// A question the tool shows before the session begins has no beat: Claude
/// Code's are known on the screen.
async fn asks_at_start(state: &Arc<KbHandles>, term: &str, row: Option<LiveRow>) -> bool {
    if row.as_ref().is_some_and(|r| r.blocked) {
        return true;
    }
    if row.is_some_and(|r| r.harness != "claude") {
        return false;
    }
    let screen = screen_text(state, term).await;
    screen.is_some_and(|text| {
        !matches!(
            ask::find("claude", None, None, &text),
            Err(ask::Unseen::Nothing)
        )
    })
}

async fn told(state: &Arc<KbHandles>, term: &str, status: StatusCode) -> Response<Body> {
    let step = match last_step(state, term).await {
        Some(step) => as_told(state, term, step).await,
        None => None,
    };
    match step {
        Some(step) => no_store((status, Json(step)).into_response()),
        None => problem(
            super::gate::ERR_TERMINAL_NOT_FOUND,
            StatusCode::NOT_FOUND,
            "Not Found",
            "kb did not change the conversation of this terminal",
        ),
    }
}

/// An act runs to its end, whoever stops waiting for it: a page that is closed
/// between the copy and the answer must not leave it half done.
async fn to_its_end<F>(act: F) -> Response<Body>
where
    F: std::future::Future<Output = Response<Body>> + Send + 'static,
{
    let task = tokio::spawn(act);
    task.await.unwrap_or_else(|_| not_kept())
}

// ---------------------------------------------------------------------------
// The routes
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct PlanQuery {
    session_id: String,
    /// Absent: the end of the conversation.
    turn_id: Option<String>,
}

/// `GET /api/terms/way?session_id=&turn_id=` — what the two actions would do at
/// one message, and the one reason why not. It changes nothing.
pub async fn plan(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Query(query): Query<PlanQuery>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    let turn = query.turn_id.as_deref();
    if !plain_token(&query.session_id) || !turn.is_none_or(is_turn_id) {
        return bad_request("send `session_id`, and `turn_id` for one message");
    }
    let session = raw_session(&query.session_id).to_string();
    let harness = session_links::harness_of(&state, &session).await;
    if !matches!(harness.as_str(), "claude" | "omp") {
        return bad_request("only a conversation of claude or omp has other ways");
    }
    let saved = session_links::saved_text(&state, &session, &harness).await;
    let read = {
        let (harness, turn) = (harness.clone(), query.turn_id.clone());
        tokio::task::spawn_blocking(move || {
            let text = saved?;
            let place = place_of(&harness, &text, turn.as_deref());
            let at = place.as_ref().and_then(|p| p.at.as_deref());
            let changed = at.map(|at| changed_since(&text, at).into_iter().collect::<Vec<_>>());
            Some((text, place, changed))
        })
    };
    let (saved, place, changed_files) = match read.await.ok().flatten() {
        Some((text, place, changed)) => (Some(text), place, changed),
        None => (None, None, None),
    };
    let items = terminals(&state).await;
    let term = state.live_registry.term_for_session(&session, now_unix());
    let here = match (&term, &items) {
        (Some(term), Ok(items)) => look_at(&state, term, items).await,
        _ => None,
    };
    let first = place.as_ref().is_some_and(|p| p.first);
    let everywhere = match &items {
        Err(why) => Some(*why),
        Ok(_) => match rules::runner_takes(&state, CAPABILITY).await {
            Some(true) => None,
            Some(false) => Some(TermWayWhy::TooOld),
            None => Some(TermWayWhy::NoRunner),
        },
    };
    let no_way = match everywhere {
        Some(why) => Some(why),
        None if turn.is_none() => why_not_now(&state, &session, here.as_ref()).await,
        None => None,
    };
    let no_back = match (everywhere, &term) {
        (Some(why), _) => Some(why),
        _ if first => Some(TermWayWhy::First),
        (None, None) => Some(TermWayWhy::NotOpen),
        (None, Some(term)) => {
            let items = items.as_deref().unwrap_or_default();
            why_not_here(
                &state,
                term,
                &session,
                items,
                here.as_ref(),
                saved.as_deref(),
            )
            .await
        }
    };
    let turn_now = here.as_ref().map(|h| h.turn);
    let place = place.unwrap_or_default();
    let n = place.left_at.n;
    let plan = TermWayPlan {
        session_id: session,
        harness,
        turn_id: query.turn_id,
        term,
        n,
        after: n.map(|_| place.after),
        first,
        in_a_turn: place.in_a_turn,
        pictures: place.pictures,
        changed_files,
        works: turn_now == Some(Turn::Works),
        stopped: matches!(turn_now, Some(Turn::Over { stopped: true, .. })),
        no_way: no_way.map(TermWayNo::from),
        no_back: no_back.map(TermWayNo::from),
    };
    no_store(Json(plan).into_response())
}

/// `GET /api/terms/{id}/way` — the last change of its conversation, and how it
/// stands.
pub async fn step(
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
    told(&state, &id, StatusCode::OK).await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GoBackBody {
    session_id: String,
    turn_id: String,
    request: String,
}

/// `POST /api/terms/{id}/go-back` — the terminal starts again just before the
/// message `turn_id`: a copy up to there is opened in it. `202` says that it was
/// typed; `GET …/way` says when the session began.
pub async fn go_back(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !is_valid_term_id(&id) {
        return bad_request("invalid terminal id");
    }
    let ask: GoBackBody = match parse_body(&body) {
        Ok(ask) => ask,
        Err(resp) => return resp,
    };
    if !plain_token(&ask.session_id) || !is_turn_id(&ask.turn_id) || !is_press(&ask.request) {
        return bad_request("send `session_id`, `turn_id` and `request`");
    }
    to_its_end(async move { back(&state, &id, ask).await }).await
}

async fn able(state: &Arc<KbHandles>) -> Result<Vec<TermItem>, TermWayWhy> {
    let items = terminals(state).await?;
    match rules::runner_takes(state, CAPABILITY).await {
        Some(true) => Ok(items),
        Some(false) => Err(TermWayWhy::TooOld),
        None => Err(TermWayWhy::NoRunner),
    }
}

/// Whether this press was heard before and still counts. One that failed may be
/// tried again.
async fn heard(state: &Arc<KbHandles>, term: &str, request: &str) -> bool {
    let step = last_step(state, term).await;
    step.is_some_and(|s| s.request == request && s.state != LinkState::Failed)
}

async fn back(state: &Arc<KbHandles>, term: &str, ask: GoBackBody) -> Response<Body> {
    let ways = &state.terminals.ways;
    let session = raw_session(&ask.session_id).to_string();
    let turn = ask.turn_id.as_str();
    let request = in_ledger(&ask.request);
    // Also against a return in this terminal, which is of another session.
    let _here = ways.one(term).await;
    let _one = ways.one(&session).await;
    if heard(state, term, &request).await {
        return told(state, term, StatusCode::ACCEPTED).await;
    }
    let items = match able(state).await {
        Ok(items) => items,
        Err(why) => return refuse(why),
    };
    let here = look_at(state, term, &items).await;
    let harness = here.as_ref().map(|h| h.row.harness.clone());
    let harness = harness.unwrap_or_default();
    if here.is_some() && !matches!(harness.as_str(), "claude" | "omp") {
        return bad_request("only claude and omp go back");
    }
    let saved = session_links::saved_text(state, &session, &harness).await;
    let place = saved
        .as_deref()
        .and_then(|text| place_of(&harness, text, Some(turn)));
    let place = place.unwrap_or_default();
    if place.first {
        return refuse(TermWayWhy::First);
    }
    let why = why_not_here(
        state,
        term,
        &session,
        &items,
        here.as_ref(),
        saved.as_deref(),
    );
    if let Some(why) = why.await {
        return refuse(why);
    }
    let Some(acts) = session_links::named_acts(state).await else {
        return not_kept();
    };
    let kind = LinkKind::Back;
    let to = unopened(state, &acts, kind, &session, Some(turn), &ask.request).await;
    let Some(to) = to else { return not_kept() };
    let act = NamedAct {
        request: request.clone(),
        kind,
        harness,
        from: session.clone(),
        child: to.clone(),
        term: Some(term.to_string()),
        left_at: place.left_at,
    };
    if session_links::plan_named(state, act).await.is_err() {
        return not_kept();
    }
    ways.note(
        term,
        Step {
            act: TermWayAct::Back,
            request: request.clone(),
            from: session.clone(),
            to: Some(to.clone()),
            turn: Some(turn.to_string()),
            at: now_unix(),
            state: LinkState::Planned,
            why: None,
        },
    );
    let done = async {
        let made = copy(state, &session, &to, Some(turn)).await?;
        session_links::left_at(state, &request, made.message_key).await;
        // A long file takes a while, in which he may have gone on.
        let now = look_at(state, term, &items).await;
        let why = why_not_here(
            state,
            term,
            &session,
            &items,
            now.as_ref(),
            saved.as_deref(),
        );
        match why.await {
            Some(why) => Err(why),
            None => swap(state, term, &to).await,
        }
    };
    if let Err(why) = done.await {
        ways.fail(term, &request, why);
        session_links::failed(state, &request).await;
        return refuse(why);
    }
    told(state, term, StatusCode::ACCEPTED).await
}

async fn swap(state: &Arc<KbHandles>, term: &str, to: &str) -> Result<(), TermWayWhy> {
    let req = RunnerRequest::Swap {
        id: term.to_string(),
        to_sid: to.to_string(),
    };
    let sent = pause::run(state, &req).await;
    tracing::info!(term = %term, sent = sent.is_ok(), "change of the conversation");
    match sent {
        Ok(_) => Ok(()),
        // It may have been typed all the same: then the session says so.
        Err(RunnerFail::Down) => Ok(()),
        Err(fail) => Err(of_refusal(fail)),
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReturnBody {
    /// The way to open.
    session_id: String,
    request: String,
}

/// `POST /api/terms/{id}/return` — open another way of the conversation in this
/// terminal, the earlier one above all, in the same terminal. It makes no link.
pub async fn go_to(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !is_valid_term_id(&id) {
        return bad_request("invalid terminal id");
    }
    let ask: ReturnBody = match parse_body(&body) {
        Ok(ask) => ask,
        Err(resp) => return resp,
    };
    if !plain_token(&ask.session_id) || !is_press(&ask.request) {
        return bad_request("send `session_id` and `request`");
    }
    to_its_end(async move { return_to(&state, &id, ask).await }).await
}

/// The earlier way is held by another program.
fn open_elsewhere(by: holders::Held) -> TermWayNo {
    let mut no = TermWayNo::from(TermWayWhy::OpenElsewhere);
    let place = match by {
        holders::Held::Inside => return no,
        holders::Held::Outside => "outside kb",
        holders::Held::Somewhere => "on this machine",
    };
    no.words = format!("The earlier way still runs {place}. End it there first.");
    no
}

async fn return_to(state: &Arc<KbHandles>, term: &str, ask: ReturnBody) -> Response<Body> {
    let ways = &state.terminals.ways;
    let to = raw_session(&ask.session_id).to_string();
    let request = in_ledger(&ask.request);
    // By terminal: the same press comes again when the session is another one.
    let _one = ways.one(term).await;
    if heard(state, term, &request).await {
        return told(state, term, StatusCode::ACCEPTED).await;
    }
    let items = match able(state).await {
        Ok(items) => items,
        Err(why) => return refuse(why),
    };
    let Some(here) = look_at(state, term, &items).await else {
        return refuse(TermWayWhy::NotOpen);
    };
    let from = raw_session(&here.row.session_id).to_string();
    let known = session_links::known(state).await;
    if from == to || !known.one_conversation(&from, &to) {
        return bad_request("that is no other way of the conversation in this terminal");
    }
    let harness = here.row.harness.clone();
    if session_links::harness_of(state, &to).await != harness {
        return bad_request("the other way is of another tool");
    }
    let elsewhere = open_in(state, &items, &to).into_iter().find(|t| t != term);
    if let Some(other) = elsewhere {
        let item = items.iter().find(|i| i.id == other);
        let name = item.and_then(label_of).or_else(|| known.name_of(&to));
        let mut no = TermWayNo::from(TermWayWhy::OpenElsewhere);
        if let Some(name) = name {
            no.words = format!("The earlier way is open in \"{name}\".");
        }
        no.term = Some(other);
        return refuse(no);
    }
    let cwd = items
        .iter()
        .find(|i| i.id == term)
        .and_then(|i| i.cwd.clone());
    let cwd = cwd.unwrap_or_default();
    match end_of_file(state, &harness, &to, &cwd, 4096).await {
        Err(TermWayWhy::NoFile) => return refuse(TermWayWhy::NoEarlierFile),
        Err(why) => return refuse(why),
        Ok(_) => {}
    }
    let saved = session_links::saved_text(state, &from, &harness).await;
    let why = why_not_here(state, term, &from, &items, Some(&here), saved.as_deref()).await;
    if let Some(why) = why {
        return refuse(why);
    }
    // Under the launch lock: a start of that session from another page comes
    // before this look, or sees what is noted here.
    let starts = state.terminals.launch_lock.lock().await;
    let since = here.row.term_bound_unix.unwrap_or(0);
    let other = holders::held_by_another(state, &harness, &to, term, since).await;
    if let Some(other) = other {
        return refuse(open_elsewhere(other));
    }
    ways.note(
        term,
        Step {
            act: TermWayAct::Return,
            request: request.clone(),
            from,
            to: Some(to.clone()),
            turn: None,
            at: now_unix(),
            state: LinkState::Planned,
            why: None,
        },
    );
    drop(starts);
    if let Err(why) = swap(state, term, &to).await {
        ways.fail(term, &request, why);
        return refuse(why);
    }
    told(state, term, StatusCode::ACCEPTED).await
}

// ---------------------------------------------------------------------------
// The launch
// ---------------------------------------------------------------------------

// `way_from` of a launch. `turn_id` absent: the whole conversation as it is now.
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "TermWayFrom")
)]
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WayFrom {
    session_id: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    turn_id: Option<String>,
    request: String,
}

/// A launch that opens another way.
pub(crate) struct NewWay {
    /// The link of a copy; `None` for the new session at the first message.
    pub(crate) link: Option<String>,
    /// The copy to resume.
    pub(crate) resume: Option<String>,
    pub(crate) from: String,
    turn: Option<String>,
    /// Where the conversation is at home, unless the launch names a folder.
    pub(crate) cwd: String,
    request: String,
    name: Option<String>,
    from_last_step: bool,
    _one: OwnedMutexGuard<()>,
}

pub(crate) enum Launch {
    /// Nothing is to be started: a refusal, or the terminal of the same press.
    Answer(Response<Body>),
    New(Box<NewWay>),
}

/// The terminal this press, or another one at the same place, has already.
fn there(term: &str, harness: &str, session: Option<String>) -> Launch {
    let made = TermWayMade {
        session_id: session,
        from_last_step: false,
        again: true,
    };
    let mut answer = serde_json::Map::new();
    answer.insert("id".to_string(), term.into());
    answer.insert("harness".to_string(), harness.into());
    let made = serde_json::to_value(made).unwrap_or_default();
    answer.insert("way".to_string(), made);
    Launch::Answer(no_store(Json(answer).into_response()))
}

/// Make ready what a launch with `way_from` opens: the link is planned and the
/// copy is there when this answers with [`Launch::New`].
pub(crate) async fn for_launch(
    state: &Arc<KbHandles>,
    harness: Harness,
    from: WayFrom,
    cwd: Option<String>,
) -> Launch {
    let turn = from.turn_id.as_deref();
    let press = from.request.as_str();
    if !plain_token(&from.session_id) || !turn.is_none_or(is_turn_id) || !is_press(press) {
        let words = "way_from needs `session_id` and `request`, and `turn_id` for one message";
        return Launch::Answer(bad_request(words));
    }
    let session = raw_session(&from.session_id).to_string();
    let of = session_links::harness_of(state, &session).await;
    let ours = matches!(harness, Harness::Claude | Harness::Omp);
    if !ours || parse_harness(&of) != Some(harness) {
        let words = "another way is opened in the tool of the conversation, claude or omp";
        return Launch::Answer(bad_request(words));
    }
    let ways = &state.terminals.ways;
    let one = ways.one(&session).await;
    let request = in_ledger(press);
    if let Some((term, step)) = ways.of_request(&request) {
        if step.state != LinkState::Failed {
            return there(&term, &of, step.to);
        }
    }
    let items = match able(state).await {
        Ok(items) => items,
        Err(why) => return Launch::Answer(refuse(why)),
    };
    let term = state.live_registry.term_for_session(&session, now_unix());
    if turn.is_none() {
        let here = match &term {
            Some(term) => look_at(state, term, &items).await,
            None => None,
        };
        if let Some(why) = why_not_now(state, &session, here.as_ref()).await {
            return Launch::Answer(refuse(why));
        }
    }
    let Some(acts) = session_links::named_acts(state).await else {
        return Launch::Answer(not_kept());
    };
    let kind = LinkKind::Way;
    let child = unopened(state, &acts, kind, &session, turn, press).await;
    let Some(child) = child else {
        return Launch::Answer(not_kept());
    };
    // The same press before a restart, or one on another device at the same time.
    let runs = |id: &str| items.iter().any(|i| i.id == id && !i.stale && !i.pane_dead);
    let twin = acts.iter().rev().find(|a| {
        let same = a.request == request || a.child.session_id.as_deref() == Some(child.as_str());
        same && a.state != LinkState::Failed && a.child.term.as_deref().is_some_and(runs)
    });
    if let Some((twin, term)) = twin.and_then(|t| Some((t, t.child.term.as_deref()?))) {
        return there(term, &of, twin.child.session_id.clone());
    }
    // It started, and whoever asked was gone before that was written down.
    let started = items.iter().find(|i| {
        let runs = !i.stale && !i.pane_dead;
        runs && i.resume_sid.as_deref() == Some(child.as_str())
    });
    if let Some(started) = started {
        session_links::opened_in(state, &request, &started.id).await;
        return there(&started.id, &of, Some(child));
    }

    let saved = session_links::saved_text(state, &session, &of).await;
    let place: Option<Place> = saved.as_deref().and_then(|text| place_of(&of, text, turn));
    let item = term.and_then(|t| items.iter().find(|i| i.id == t));
    let known = session_links::known(state).await;
    let name = item
        .and_then(label_of)
        .or_else(|| known.name_of(&session))
        .map(|name| way_name(&name, known.copies(&session) + 1));
    let cwd = match cwd.or_else(|| item.and_then(|i| i.cwd.clone())) {
        Some(cwd) => Some(cwd),
        None => lookup_session(state, &session).await.and_then(|s| s.cwd),
    };
    let Some(cwd) = cwd else {
        return Launch::Answer(refuse(TermWayWhy::NoFolder));
    };
    let mut new = NewWay {
        link: None,
        resume: None,
        from: session.clone(),
        turn: from.turn_id.clone(),
        cwd,
        request: request.clone(),
        name,
        from_last_step: false,
        _one: one,
    };
    let first = turn.is_some() && place.as_ref().is_some_and(|p| p.first);
    if first {
        return Launch::New(Box::new(new));
    }
    let act = NamedAct {
        request: request.clone(),
        kind,
        harness: of,
        from: session.clone(),
        child: child.clone(),
        term: None,
        left_at: place.map_or_else(LeftAt::default, |p| p.left_at),
    };
    if session_links::plan_named(state, act).await.is_err() {
        return Launch::Answer(not_kept());
    }
    match copy(state, &session, &child, turn).await {
        Ok(made) => {
            session_links::left_at(state, &request, made.message_key).await;
            new.link = Some(request);
            new.resume = Some(child);
            new.from_last_step = made.from_last_step;
        }
        Err(why) => {
            session_links::failed(state, &request).await;
            // Nothing stands before it: a new session begins there.
            if why != TermWayWhy::First || turn.is_none() {
                return Launch::Answer(refuse(why));
            }
        }
    }
    Launch::New(Box::new(new))
}

/// `Reader fonts` → `Reader fonts, way 2`.
fn way_name(of: &str, n: usize) -> String {
    let base = match of.rsplit_once(", way ") {
        Some((base, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => base,
        _ => of,
    };
    let base = kb_core::sessions::truncate_chars_ellipsis(base.trim(), NAME_CHARS);
    format!("{base}, way {n}")
}

impl NewWay {
    /// The terminal `term` started: remember the press, name it, and say in the
    /// answer of the launch what it is.
    pub(crate) async fn opened(
        &self,
        state: &Arc<KbHandles>,
        term: &str,
        answer: &mut serde_json::Value,
    ) {
        let step = Step {
            act: TermWayAct::Way,
            request: self.request.clone(),
            from: self.from.clone(),
            to: self.resume.clone(),
            turn: self.turn.clone(),
            at: now_unix(),
            state: LinkState::Planned,
            why: None,
        };
        state.terminals.ways.note(term, step);
        if let Some(name) = &self.name {
            let req = RunnerRequest::SetMeta {
                id: term.to_string(),
                label: Some(name.clone()),
                pinned: None,
            };
            if pause::run(state, &req).await.is_err() {
                tracing::debug!(term = %term, "the new way has no name");
            }
        }
        let made = TermWayMade {
            session_id: self.resume.clone(),
            from_last_step: self.from_last_step,
            again: false,
        };
        if let (Some(answer), Ok(made)) = (answer.as_object_mut(), serde_json::to_value(made)) {
            answer.insert("way".to_string(), made);
        }
    }
}

#[cfg(test)]
#[path = "way_tests.rs"]
mod tests;
