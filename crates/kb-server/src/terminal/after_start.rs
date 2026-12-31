//! Who waits for the person after a restart of the daemon.
//!
//! The live registry is memory only, and a session that waits for an answer sends
//! no beat: a daemon that starts meanwhile would count nobody. omp says again what
//! it said last to each new daemon. Claude Code cannot, its hooks run on events
//! only, but it writes for each of its programs whether that works, rests or
//! waits, and since when. So the source is asked again: the runner reads that
//! record with every answer of `session_holders`, in kb's terminals and outside of
//! them. Nothing was stored when the question came, so nothing can be out of date:
//! one that was answered while kb was down is not in the record any more.
//!
//! **What is taken from it** ([`apply`]): for a session that no beat told of, the
//! facts a beat would have brought (who holds it, since when, what it waits for),
//! which `derive_state` then judges like any other; for one that beats told of,
//! only a question that is older than kb and that it does not know. The first beat
//! replaces it all. A question known this way has no text, is raised once, and ends
//! when the record says so, or by the ends any question has. "Cannot tell" ends
//! nothing. Outside of kb's terminals a beat of the main thread ends the question of
//! a background agent too, and no screen can say better: there one that the record
//! still tells of [`STILL_MS`] later is raised again.
//!
//! **What stays open is said** ([`view`]): `after_start` of
//! `GET /api/sessions/live-status` tells whether the programs were asked yet and of
//! how many it is not known whether they wait. A reader that counts must not take
//! that for zero.
//!
//! The task looks for the first minutes, then for as long as such a question is
//! open. Ids and times are kept here, in memory; no text comes this way.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use kb_core::sessions::live::{BlockedRequest, Holder, RequestKind};
use kb_core::sessions::ABANDON_AFTER_SECS;
use kb_core::storage::sqlite::SessionRow;
use serde::Serialize;

use super::holders::{self, Look};
use super::wire::{HolderStatus, HolderWait, SessionHolder};
use crate::live_asks::{AskWhich, Asks, Recorded};
use crate::live_registry::{LiveRow, ToolUpdate};
use crate::routes::sessions::{captures, emit_asks, emit_resent};
use crate::state::KbHandles;

/// So long after its start the daemon looks for what it has missed. A question
/// that came later was told of by its hook.
const WINDOW_SECS: i64 = 300;
const OFTEN_SECS: i64 = 60;
const OFTEN: Duration = Duration::from_secs(5);
const SELDOM: Duration = Duration::from_secs(15);
/// Not every program could be asked in the whole window: an older runner, or none.
/// It may be a newer one any time.
const RARELY: Duration = Duration::from_secs(60);
/// A hook that waited for an answer from kb leaves after a restart, and only then
/// the dialog opens and the record says so.
const HOOK_LEAVES_SECS: i64 = 30;
/// A record that tells of a closed question for so long is not behind.
const STILL_MS: i64 = 10_000;
/// The harnesses that can wait without saying it again to a new daemon.
const SILENT: [&str; 2] = ["claude", "omp"];

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct AfterStart {
    // Whether the programs that run were asked how they stand. While it is
    // false, nobody can say how many wait.
    pub looked: bool,
    // How many sessions from before the start may wait without kb knowing it.
    pub not_known: u32,
}

/// See the module doc. In memory only.
#[derive(Debug, Default)]
pub(crate) struct AfterStartState {
    book: Mutex<Book>,
}

#[derive(Debug, Default)]
struct Book {
    /// The last look that was taken in.
    look: Option<Arc<Look>>,
    /// By session, the question that was raised last. Once a proof has closed it,
    /// a record that is behind does not raise it again.
    raised: HashMap<String, Raised>,
    /// Sessions whose hook waited for kb when it stopped, and when it was told
    /// that nobody answers (unix seconds).
    hooks: HashMap<String, i64>,
}

#[derive(Debug, Clone, Copy)]
struct Raised {
    since_ms: i64,
    /// The first look that still told of it after something had closed it.
    closed_ms: Option<i64>,
}

impl AfterStartState {
    fn book(&self) -> MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A question or a permission of `sid` was held when kb stopped.
    pub(crate) fn hook_waited(&self, sid: &str) {
        self.book().hooks.insert(sid.to_string(), now_ms() / 1000);
    }
}

/// How one program stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Word {
    Asks {
        kind: RequestKind,
        since_ms: i64,
    },
    Works,
    Rests {
        since_ms: i64,
    },
    /// No question is open; whose turn it is stays open.
    NoQuestion,
    NotKnown,
}

fn word_of(h: &SessionHolder) -> Word {
    let Some(stand) = &h.stand else {
        return Word::NotKnown;
    };
    let since_ms = stand.since_ms;
    let asks = |kind| Word::Asks { kind, since_ms };
    match (stand.status, stand.waits_for) {
        (HolderStatus::Busy, _) => Word::Works,
        (HolderStatus::Idle, _) => Word::Rests { since_ms },
        (HolderStatus::Shell, _) => Word::NoQuestion,
        (HolderStatus::Waiting, Some(HolderWait::Permission)) => asks(RequestKind::Permission),
        (HolderStatus::Waiting, Some(HolderWait::Question)) => asks(RequestKind::Question),
        (HolderStatus::Waiting, Some(HolderWait::Dialog)) => Word::NoQuestion,
        (HolderStatus::Waiting, _) | (HolderStatus::Other, _) => Word::NotKnown,
    }
}

/// By session, what its program says. Of two programs on one session the one that
/// asks, then the one of which nothing is known.
fn words(look: &Look) -> HashMap<&str, (Word, &SessionHolder)> {
    let weight = |w: Word| match w {
        Word::Asks { .. } => 2,
        Word::NotKnown => 1,
        _ => 0,
    };
    let mut out: HashMap<&str, (Word, &SessionHolder)> = HashMap::new();
    for h in look.holders() {
        let word = word_of(h);
        let known = out.get(h.session_id.as_str());
        if known.is_none_or(|(w, _)| weight(*w) < weight(word)) {
            out.insert(&h.session_id, (word, h));
        }
    }
    out
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn booted(state: &KbHandles) -> i64 {
    state.started_at.timestamp()
}

/// Whether something of the program can have been missed. It may have begun while
/// the daemon was starting and did not listen yet.
fn from_before(h: &SessionHolder, boot: i64) -> bool {
    h.started_unix.is_none_or(|at| at < boot + WINDOW_SECS)
}

/// Whether every program of `look` says how it stands, here or to kb (`known`).
fn all_told(look: &Look, known: impl Fn(&str) -> bool) -> bool {
    let told = |h: &SessionHolder| h.stand.is_some() || known(&h.session_id);
    !SILENT.iter().any(|h| look.unread(h)) && look.holders().iter().all(told)
}

/// Whether a question of `row` that was closed stays closed whatever the record says:
/// in a terminal the screen has the last word.
fn settled(row: Option<&LiveRow>) -> bool {
    row.is_none_or(|r| r.term.is_some() || r.holder == Holder::Ended)
}

/// Whether a question that waits since `since_ms` can have been missed.
fn can_be_missed(since_ms: i64, boot: i64) -> bool {
    since_ms < (boot + WINDOW_SECS) * 1000
}

fn too_old(since_ms: i64, now_ms: i64) -> bool {
    now_ms - since_ms >= ABANDON_AFTER_SECS * 1000
}

/// The facts of one session as a beat would have brought them.
fn row_of(
    h: &SessionHolder,
    holder: Holder,
    since_unix: i64,
    old: Option<&LiveRow>,
    saved: Option<&SessionRow>,
    now_unix: i64,
) -> LiveRow {
    let cwd = old.and_then(|r| r.cwd.clone());
    let model = old.and_then(|r| r.model.clone());
    LiveRow {
        session_id: h.session_id.clone(),
        harness: h.harness.clone(),
        holder,
        last_activity_unix: since_unix,
        lease_secs: 900,
        host: old.and_then(|r| r.host.clone()),
        pid: h.pid,
        cwd: cwd.or_else(|| saved.and_then(|s| s.cwd.clone())),
        model: model.or_else(|| saved.and_then(|s| s.model.clone())),
        title: None,
        last_line: None,
        blocked: false,
        detail_reason: None,
        blocked_tool: None,
        blocked_since_unix: None,
        touched_unix: now_unix,
        touches: VecDeque::new(),
        tool_update: ToolUpdate::Keep,
        last_tool: None,
        background: None,
        background_known: false,
        term: None,
        term_bound_unix: None,
        claimed_since_unix: None,
        status: None,
        request: None,
        first_prompt: None,
        told: None,
        asks: Asks::default(),
    }
}

fn request(kind: RequestKind) -> BlockedRequest {
    BlockedRequest {
        kind,
        tool: None,
        asked_by: None,
        summary: None,
        question: None,
        options: None,
        summary_redacted: false,
    }
}

/// End or confirm the questions that only an earlier look told of. Whether one is
/// still open.
fn follow(state: &KbHandles, look: &Look, words: &HashMap<&str, (Word, &SessionHolder)>) -> bool {
    let registry = &state.live_registry;
    let now = now_ms();
    let seen_ms = look.at() * 1000;
    let mut open = false;
    for (row, _) in registry.asking(now / 1000) {
        let Some((id, recorded)) = row.asks.recorded() else {
            continue;
        };
        let sid = row.session_id.as_str();
        let same = match words.get(sid).map(|(word, _)| *word) {
            Some(Word::Asks { since_ms, .. }) => Some(since_ms == recorded.since_ms),
            Some(Word::NotKnown) => None,
            Some(_) => Some(false),
            None => look.nobody(&row.harness, sid).then_some(false),
        };
        let changed = match same {
            Some(true) => registry.confirm_question(sid, seen_ms, now / 1000),
            Some(false) => registry.close_questions(sid, &AskWhich::Ids(vec![id]), seen_ms, now),
            None => None,
        };
        // One raised after the look began is not ended by it, and stays.
        open |= registry
            .row_of(sid)
            .is_some_and(|r| r.asks.recorded().is_some());
        emit_asks(state, changed.as_ref());
    }
    open
}

/// Take one look in. Whether a question is open that only the record tells of.
async fn apply(state: &Arc<KbHandles>, look: &Look) -> bool {
    let registry = &state.live_registry;
    let words = words(look);
    let mut open = follow(state, look, &words);
    let boot = booted(state);
    let seen_ms = look.at() * 1000;
    // A session kb has no row for gets one only when a capture says that kb is
    // told of it at all.
    let new: Vec<String> = words
        .iter()
        .filter(|(_, (word, h))| {
            matches!(word, Word::Asks { .. } | Word::Works) && from_before(h, boot)
        })
        .filter(|(sid, _)| registry.row_of(sid).is_none())
        .map(|(sid, _)| sid.to_string())
        .collect();
    let saved = captures(state, None, &new).await;
    for (sid, (word, h)) in &words {
        if !from_before(h, boot) {
            continue;
        }
        let old = registry.row_of(sid);
        let capture = saved.get(*sid);
        if old.is_none() && capture.is_none() {
            continue;
        }
        let now = now_ms();
        let row = |holder, since_ms: i64| {
            row_of(
                h,
                holder,
                since_ms / 1000,
                old.as_ref(),
                capture,
                now / 1000,
            )
        };
        let outcome = match *word {
            Word::Asks { kind, since_ms } => {
                if !can_be_missed(since_ms, boot) {
                    continue;
                }
                let mut book = state.terminals.after_start.book();
                let raised = book.raised.get_mut(*sid);
                if let Some(raised) = raised.filter(|r| r.since_ms == since_ms) {
                    let asks = old.as_ref().is_some_and(|r| !r.asks.open().is_empty());
                    if asks || settled(old.as_ref()) {
                        raised.closed_ms = None;
                        continue;
                    }
                    open = true;
                    if seen_ms - *raised.closed_ms.get_or_insert(seen_ms) < STILL_MS {
                        continue;
                    }
                }
                drop(book);
                let recorded = Recorded { since_ms, seen_ms };
                let outcome = if registry.was_heard(sid) {
                    registry.recall_question(sid, request(kind), recorded, now)
                } else {
                    let row = row(Holder::Agent, since_ms);
                    registry.record_stand(row, Some((request(kind), recorded)), now)
                };
                if outcome.as_ref().is_some_and(|o| o.row.blocked) {
                    let mut book = state.terminals.after_start.book();
                    let raised = Raised {
                        since_ms,
                        closed_ms: None,
                    };
                    book.raised.insert(sid.to_string(), raised);
                    open = true;
                }
                outcome
            }
            // It works at the time of the look: that is its last sign of life.
            Word::Works if !registry.was_heard(sid) => {
                registry.record_stand(row(Holder::Agent, seen_ms - 1000), None, now)
            }
            // Without a row its capture says the same already.
            Word::Rests { since_ms } if old.is_some() && !registry.was_heard(sid) => {
                registry.record_stand(row(Holder::Human, since_ms), None, now)
            }
            _ => None,
        };
        emit_resent(state, outcome.as_ref());
    }
    state.terminals.asks.wake();
    open
}

/// When to look again; `None`: there is nothing left to find out.
fn next_look(up_secs: i64, all_told: bool, open: bool) -> Option<Duration> {
    if open || up_secs < OFTEN_SECS {
        Some(OFTEN)
    } else if up_secs < WINDOW_SECS {
        Some(SELDOM)
    } else if !all_told && up_secs < ABANDON_AFTER_SECS {
        Some(RARELY)
    } else {
        None
    }
}

/// Look until everything is known. Runs in the task of the boot sweep, after it:
/// `bound` says whether that had its answer. Ends with the shutdown signal (#13).
pub(crate) async fn keep_looking(state: &Arc<KbHandles>, mut bound: bool) {
    let mut shutdown = state.shutdown.subscribe();
    let mut open = false;
    loop {
        if !state.config.read().await.terminal.enabled() {
            return;
        }
        if let Some(look) = holders::recent(state).await {
            if !bound {
                bound = super::rebind::rebind_all(state).await.is_some();
            }
            let last = state.terminals.after_start.book().look.clone();
            if last.is_none_or(|last| !Arc::ptr_eq(&last, &look)) {
                open = apply(state, &look).await;
                state.terminals.after_start.book().look = Some(look);
            }
        }
        let look = state.terminals.after_start.book().look.clone();
        let told =
            look.is_some_and(|look| all_told(&look, |sid| state.live_registry.is_known(sid)));
        let up = chrono::Utc::now().timestamp() - booted(state);
        let Some(wait) = next_look(up, told, open) else {
            return;
        };
        tokio::select! {
            _ = shutdown.wait_for(|&down| down) => return,
            _ = tokio::time::sleep(wait) => {}
        }
    }
}

/// What kb cannot know yet, for a reader that counts. Asked before the rows are
/// read, so that a question which arrives in between is in one of the two.
pub(crate) async fn view(state: &Arc<KbHandles>) -> AfterStart {
    let boot = booted(state);
    let now = now_ms();
    let up = now / 1000 - boot;
    if up >= ABANDON_AFTER_SECS {
        // Whoever waited then counts as gone, with a restart or without.
        return AfterStart {
            looked: true,
            not_known: 0,
        };
    }
    let look = holders::recent(state).await;
    let look = look.or_else(|| state.terminals.after_start.book().look.clone());
    let Some(look) = look else {
        let enabled = state.config.read().await.terminal.enabled();
        let looked = !enabled || holders::too_old(state);
        let not_known = if looked {
            unasked(state, &SILENT, now / 1000).await
        } else {
            0
        };
        return AfterStart { looked, not_known };
    };
    let registry = &state.live_registry;
    let known = |sid: &str| registry.is_known(sid);
    let grace = up < WINDOW_SECS;
    let guessed = registry.guessed_ids();
    let mut not_known = 0;
    // Of these it counts only whether kb is told of them at all.
    let mut maybe: Vec<Vec<String>> = Vec::new();
    {
        let book = state.terminals.after_start.book();
        for (sid, (word, h)) in words(&look) {
            if !from_before(h, boot) {
                continue;
            }
            let left = book.hooks.get(sid);
            let hook = left.is_some_and(|at| now / 1000 - at < HOOK_LEAVES_SECS);
            match word {
                Word::Asks { since_ms, .. } => {
                    let row = registry.row_of(sid);
                    let shown = row.as_ref().is_some_and(|r| !r.asks.open().is_empty());
                    let raised = book.raised.get(sid);
                    let raised = raised.is_some_and(|r| r.since_ms == since_ms);
                    let seen = shown || (raised && settled(row.as_ref()));
                    if !seen && can_be_missed(since_ms, boot) && !too_old(since_ms, now) {
                        not_known += 1;
                    }
                }
                _ if hook => not_known += 1,
                Word::NotKnown if !known(sid) => maybe.push(vec![sid.to_string()]),
                _ => {}
            }
        }
    }
    for u in look.unclear() {
        let silent = SILENT.contains(&u.harness.as_str());
        if silent && !u.may_hold.iter().any(|sid| known(sid)) {
            maybe.push(u.may_hold.clone());
        }
    }
    if grace {
        not_known += maybe.len();
    } else if !maybe.is_empty() {
        let ids: Vec<String> = maybe.iter().flatten().cloned().collect();
        let saved = captures(state, None, &ids).await;
        let told = |sid: &String| guessed.contains(sid) || saved.contains_key(sid);
        not_known += maybe.iter().filter(|ids| ids.iter().any(told)).count();
    }
    let unread: Vec<&str> = SILENT.into_iter().filter(|h| look.unread(h)).collect();
    let unread = unasked(state, &unread, now / 1000).await;
    AfterStart {
        looked: true,
        not_known: u32::try_from(not_known)
            .unwrap_or(u32::MAX)
            .saturating_add(unread),
    }
}

/// Sessions of `harnesses` that nobody can be asked about: those that were saved
/// not long before the start, and of which nothing was heard since. One that has
/// ended looks the same.
async fn unasked(state: &Arc<KbHandles>, harnesses: &[&str], now: i64) -> u32 {
    if harnesses.is_empty() {
        return 0;
    }
    let boot = booted(state);
    let registry = &state.live_registry;
    let saved = captures(state, Some(now - ABANDON_AFTER_SECS), &[]).await;
    let mut open: HashSet<String> = saved
        .into_iter()
        .filter(|(_, s)| harnesses.contains(&s.harness.as_str()))
        .filter(|(_, s)| s.ended_at.max(s.started_at) <= boot)
        .map(|(sid, _)| sid)
        .filter(|sid| !registry.is_known(sid))
        .collect();
    open.extend(registry.guessed_ids().into_iter().filter(|sid| {
        let row = registry.row_of(sid);
        row.is_some_and(|r| harnesses.contains(&r.harness.as_str()))
    }));
    u32::try_from(open.len()).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::super::wire::{HolderStand, SessionHolders};
    use super::*;

    fn holder(sid: &str, stand: Option<(HolderStatus, Option<HolderWait>)>) -> SessionHolder {
        SessionHolder {
            harness: "claude".to_string(),
            session_id: sid.to_string(),
            pid: Some(7),
            started_unix: Some(1),
            place: Default::default(),
            stand: stand.map(|(status, waits_for)| HolderStand {
                status,
                waits_for,
                since_ms: 5_000,
            }),
        }
    }

    #[test]
    fn only_a_question_to_the_person_is_one_and_what_is_not_understood_is_not_known() {
        use {HolderStatus as S, HolderWait as W};
        let asks = |kind| Word::Asks {
            kind,
            since_ms: 5_000,
        };
        for (stand, want) in [
            (
                Some((S::Waiting, Some(W::Question))),
                asks(RequestKind::Question),
            ),
            (
                Some((S::Waiting, Some(W::Permission))),
                asks(RequestKind::Permission),
            ),
            (Some((S::Waiting, Some(W::Dialog))), Word::NoQuestion),
            (Some((S::Waiting, Some(W::Other))), Word::NotKnown),
            (Some((S::Waiting, None)), Word::NotKnown),
            (Some((S::Other, None)), Word::NotKnown),
            (Some((S::Busy, None)), Word::Works),
            (Some((S::Shell, None)), Word::NoQuestion),
            (Some((S::Idle, None)), Word::Rests { since_ms: 5_000 }),
            (None, Word::NotKnown),
        ] {
            assert_eq!(word_of(&holder("s", stand)), want, "{stand:?}");
        }
    }

    #[test]
    fn of_two_programs_on_one_session_the_one_that_asks_counts() {
        let data = SessionHolders {
            holders: vec![
                holder("s", Some((HolderStatus::Busy, None))),
                holder(
                    "s",
                    Some((HolderStatus::Waiting, Some(HolderWait::Question))),
                ),
                holder("s", None),
            ],
            ..Default::default()
        };
        let look = Look::of(100, data);
        assert!(matches!(words(&look)["s"].0, Word::Asks { .. }));
    }

    #[test]
    fn a_program_that_began_while_the_daemon_was_starting_can_have_been_missed() {
        let boot = 1_000;
        let mut h = holder("s", None);
        for (at, missed) in [
            (Some(boot - 1), true),
            (Some(boot + 40), true),
            (None, true),
            (Some(boot + WINDOW_SECS), false),
        ] {
            h.started_unix = at;
            assert_eq!(from_before(&h, boot), missed, "{at:?}");
        }
    }

    #[test]
    fn a_runner_that_does_not_say_how_a_session_stands_is_asked_on() {
        let look = |holders| {
            let data = SessionHolders {
                holders,
                ..Default::default()
            };
            Look::of(100, data)
        };
        let idle = holder("a", Some((HolderStatus::Idle, None)));
        let mut omp = holder("b", None);
        omp.harness = "omp".to_string();
        let known = |sid: &str| sid == "b";
        assert!(all_told(&look(vec![idle.clone(), omp]), known));
        assert!(!all_told(&look(vec![idle, holder("c", None)]), known));
    }

    #[test]
    fn it_looks_often_at_first_and_ends_when_all_is_known() {
        assert_eq!(next_look(10, true, false), Some(OFTEN));
        assert_eq!(next_look(100, true, false), Some(SELDOM));
        assert_eq!(next_look(400, true, false), None);
        assert_eq!(next_look(40_000, true, true), Some(OFTEN));
        assert_eq!(next_look(400, false, false), Some(RARELY));
        assert_eq!(next_look(ABANDON_AFTER_SECS, false, false), None);
    }
}
