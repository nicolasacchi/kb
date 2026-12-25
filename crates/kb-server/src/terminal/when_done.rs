//! Send when done: the ONE case in which the daemon sends something of the
//! prompt queue by itself. A message the operator wrote AND marked goes into its
//! terminal once, when a turn of the session he marked it for has ended.
//!
//! Never a text the daemon made, never into another session, never while the
//! agent asks something or somebody may be typing, and never twice:
//!
//! - **The mark is on disk** (`when_done` of an item, [`super::prompts`]), so
//!   it waits with every page closed and is there after a restart.
//! - **One sends it.** The item is moved from `armed` to `sending`, saved, and
//!   only then written into the terminal. Whoever finds it `sending` without
//!   sending it himself (a crash or a restart came in between) makes it
//!   `unsure`: it may have gone, and only the operator can tell.
//! - **The turn** is over when a `turn_end` beat says so after the last sign of
//!   work. The live registry is not asked: a session that was bound again after
//!   a restart reads as idle there although nobody knows what it does. After a
//!   message of ours the next one waits for the end of the turn that one
//!   started.
//! - **It ends** unsent, with the reason, when the terminal closes, another
//!   session is in it, the session ends or a day has passed. The text stays in
//!   the queue.
//!
//! The writing itself is the paste route's (`routes::terms::send_unseen`), with
//! the checks of its `if_free` ([`why_not_free`]). Dispatch comes first at the
//! end of a turn and holds its own messages back while one of these is on its
//! way ([`WhenDoneBook::sends_to`]).
//!
//! No text is logged. What this module remembers is in memory only and holds
//! ids.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use axum::body::Body;
use axum::http::StatusCode;
use axum::response::Response;
use kb_core::slate::SlateSlug;
use tokio::sync::Notify;

use crate::dispatch_slash::{classify, SlashCatalogue, SlashClass};
use crate::routes::terms::{send_unseen, spa_viewer_opens, why_not_free, NotFree, Unseen};
use crate::state::KbHandles;
use crate::terminal::binding::is_valid_term_id;
use crate::terminal::gate::{
    ERR_TERMINAL_RUNNER_UNAVAILABLE, ERR_TERM_BLOCKED, ERR_TERM_JUST_TYPED, ERR_TERM_UNBOUND,
};
use crate::terminal::prompts::{
    self, change, Op, PromptList, Step, StoreError, Target, WhenDone, WhenDoneState, WhenDoneWhy,
};

/// How often an item that waits for something no event tells of is looked at.
const TICK: Duration = Duration::from_secs(5);
/// An item older than this is not sent any more.
const MAX_AGE_SECS: i64 = 24 * 3600;
/// An end of a turn this soon after a message of ours, with no sign of work in
/// between, is the turn before it told again.
const ECHO_SECS: i64 = 5;
/// A terminal is gone when two runner lists at least this far apart lack it: one
/// alone lacks a terminal whose holder was slow to answer.
const GONE_SECS: i64 = 60;
/// More sessions than this are not remembered. Past it the book starts again,
/// which costs each one the wait for its next end of a turn.
const SESSIONS_MAX: usize = 1024;

fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

/// What the beats said of a session's turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    /// The session began and has shown no work: whether it has any is not known.
    Begun,
    Running,
    /// It ended; dispatch may still deliver something into it.
    Ending(u64),
    Over,
    /// A message went in at this time, and the turn it starts has not ended.
    Sent(i64),
}

#[derive(Debug, Default)]
struct Inner {
    /// Every queue was read once.
    read: bool,
    /// Project to the terminal of each marked item in its queue.
    marked: HashMap<String, Vec<String>>,
    /// The items on their way, each with its terminal.
    going: HashMap<String, String>,
    /// Why an armed item waits, when it is not only for the end of the turn.
    waits: HashMap<String, WhenDoneWhy>,
    /// By session id.
    turns: HashMap<String, Turn>,
    ends: u64,
    /// The first list that lacked a terminal.
    gone: HashMap<String, i64>,
}

/// See the module doc.
#[derive(Debug, Default)]
pub(crate) struct WhenDoneBook {
    inner: Mutex<Inner>,
    wake: Notify,
}

/// An item on its way; until this is dropped nobody else takes it for lost.
struct Going<'a> {
    book: &'a WhenDoneBook,
    item: String,
}

impl Drop for Going<'_> {
    fn drop(&mut self) {
        self.book.lock().going.remove(&self.item);
    }
}

impl WhenDoneBook {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Look at the marked items now.
    pub(crate) fn wake(&self) {
        self.wake.notify_one();
    }

    /// Take in a queue that was written. Returns the terminals that have
    /// another number of marked items now.
    pub(super) fn note(&self, list: &PromptList) -> Vec<String> {
        let now: Vec<String> = list
            .items
            .iter()
            .filter_map(|i| i.when_done.as_ref())
            .map(|w| w.term_id.clone())
            .collect();
        let mut g = self.lock();
        let before = g.marked.remove(&list.project).unwrap_or_default();
        if !now.is_empty() {
            g.marked.insert(list.project.clone(), now.clone());
        }
        drop(g);
        let count = |of: &[String], term: &str| of.iter().filter(|t| *t == term).count();
        let mut moved: Vec<String> = before
            .iter()
            .chain(&now)
            .filter(|t| count(&before, t) != count(&now, t))
            .cloned()
            .collect();
        moved.sort();
        moved.dedup();
        moved
    }

    /// How many items are marked for `term`.
    pub(crate) fn marks_of(&self, term: &str) -> u32 {
        let g = self.lock();
        let n = g.marked.values().flatten().filter(|t| *t == term).count();
        u32::try_from(n).unwrap_or(u32::MAX)
    }

    /// Whether a marked message is being written into `term` right now.
    pub(crate) fn sends_to(&self, term: &str) -> bool {
        self.lock().going.values().any(|t| t == term)
    }

    /// Fill in why the armed items of `list` wait.
    pub(super) fn explain(&self, list: &mut PromptList) {
        let g = self.lock();
        for item in &mut list.items {
            if let Some(w) = item
                .when_done
                .as_mut()
                .filter(|w| w.state == WhenDoneState::Armed)
            {
                w.why = g.waits.get(&item.id).copied();
            }
        }
    }

    /// A lifecycle beat of a session in a terminal. For the end of a turn the
    /// answer is its number, for [`Self::turn_over`].
    pub(crate) fn beat(&self, sid: &str, event: &str, now: i64) -> Option<u64> {
        let mut g = self.lock();
        let mut ended = None;
        let turn = match event {
            "end" => {
                g.turns.remove(sid);
                None
            }
            "turn_end" => match g.turns.get(sid).copied() {
                Some(Turn::Sent(at)) if now - at < ECHO_SECS => None,
                _ => {
                    g.ends += 1;
                    ended = Some(g.ends);
                    Some(Turn::Ending(g.ends))
                }
            },
            "start" => Some(Turn::Begun),
            _ => Some(Turn::Running),
        };
        if let Some(turn) = turn {
            if g.turns.len() >= SESSIONS_MAX && !g.turns.contains_key(sid) {
                g.turns.clear();
            }
            g.turns.insert(sid.to_string(), turn);
        }
        let waiting = !g.marked.is_empty();
        drop(g);
        // The reason a page shows follows at once.
        if waiting && matches!(event, "blocked" | "unblocked" | "end") {
            self.wake();
        }
        ended
    }

    /// Dispatch is through with the end `turn` of a session. `taken`: it
    /// delivered something, so the next turn begins.
    pub(crate) fn turn_over(&self, sid: &str, turn: u64, taken: bool) {
        let mut g = self.lock();
        if g.turns.get(sid) == Some(&Turn::Ending(turn)) {
            let next = if taken {
                Turn::Sent(now_unix())
            } else {
                Turn::Over
            };
            g.turns.insert(sid.to_string(), next);
        }
        drop(g);
        self.wake();
    }

    fn turn(&self, sid: &str) -> Option<Turn> {
        self.lock().turns.get(sid).copied()
    }

    /// A message goes to a session whose turn is over: the next one begins. One
    /// sent into a running turn changes nothing: that turn still has to end.
    pub(crate) fn sending_into(&self, sid: &str, now: i64) {
        if let Some(turn) = self.lock().turns.get_mut(sid) {
            if *turn == Turn::Over {
                *turn = Turn::Sent(now);
            }
        }
    }

    /// Nothing was written after [`Self::sending_into`].
    fn not_sent_into(&self, sid: &str) {
        if let Some(turn) = self.lock().turns.get_mut(sid) {
            if matches!(turn, Turn::Sent(_)) {
                *turn = Turn::Over;
            }
        }
    }

    /// Start on `item`; `None` while something goes into `term`.
    fn start(&self, item: &str, term: &str) -> Option<Going<'_>> {
        let mut g = self.lock();
        if g.going.contains_key(item) || g.going.values().any(|t| t == term) {
            return None;
        }
        g.going.insert(item.to_string(), term.to_string());
        Some(Going {
            book: self,
            item: item.to_string(),
        })
    }

    fn is_going(&self, item: &str) -> bool {
        self.lock().going.contains_key(item)
    }

    /// Remember why `item` waits. True when that is another reason than before.
    fn waits(&self, item: &str, why: Option<WhenDoneWhy>) -> bool {
        let mut g = self.lock();
        let before = match why {
            Some(why) => g.waits.insert(item.to_string(), why),
            None => g.waits.remove(item),
        };
        before != why
    }

    /// Replace what the armed items wait for. The ones in `going` keep their
    /// reason until they went. Returns the items that have another one now.
    fn set_waits(&self, mut waits: HashMap<String, WhenDoneWhy>, going: &[&str]) -> Vec<String> {
        let mut g = self.lock();
        for item in going {
            if let Some(why) = g.waits.get(*item) {
                waits.insert(item.to_string(), *why);
            }
        }
        let before = std::mem::replace(&mut g.waits, waits);
        let mut changed: Vec<String> = before
            .keys()
            .chain(g.waits.keys())
            .filter(|item| before.get(*item) != g.waits.get(*item))
            .cloned()
            .collect();
        changed.sort();
        changed.dedup();
        changed
    }

    /// Whether the runner's lists say that `term` is gone. `lacks_it` is the time
    /// of the newest one, `None` when that one has it.
    fn is_gone(&self, term: &str, lacks_it: Option<i64>) -> bool {
        let mut g = self.lock();
        let Some(at) = lacks_it else {
            g.gone.remove(term);
            return false;
        };
        at - *g.gone.entry(term.to_string()).or_insert(at) >= GONE_SECS
    }

    /// Whether a look every [`TICK`] can find anything.
    fn has_work(&self) -> bool {
        let g = self.lock();
        !g.read || !g.marked.is_empty()
    }
}

/// Whether `text` can go into a `harness` with nobody at the screen. A `/`
/// command is refused only when it is known to open a menu; the page offers the
/// choice for the ones known not to.
pub(super) fn sendable(harness: &str, text: &str) -> Result<(), &'static str> {
    if text.starts_with('@') {
        return Err("A text that starts with @ opens the list of files. Put a word before it.");
    }
    if text.starts_with('/') {
        if text.contains(['\n', '\r']) {
            return Err("A text that starts with / is a command, and a command is one line.");
        }
        if classify(harness, text, &SlashCatalogue::empty()) == SlashClass::Panel {
            return Err("This command opens a menu that waits for a choice.");
        }
    }
    Ok(())
}

/// The terminal and the session verified in it now, for a mark.
#[allow(clippy::result_large_err)]
pub(super) fn target(state: &KbHandles, term: &str) -> Result<Target, Response<Body>> {
    if !is_valid_term_id(term) {
        return Err(prompts::bad_request("invalid terminal id"));
    }
    match state.live_registry.session_for_term(term, now_unix()) {
        Some((row, _, _)) => Ok(Target {
            term_id: term.to_string(),
            session_id: row.session_id,
            harness: row.harness,
        }),
        None => Err(prompts::problem(
            ERR_TERM_UNBOUND,
            StatusCode::CONFLICT,
            "Conflict",
            "No session is linked to this terminal now, so kb cannot see when it is done.",
        )),
    }
}

/// Every queue that holds a marked item.
pub(super) async fn lists(state: &Arc<KbHandles>) -> Vec<PromptList> {
    let known = {
        let g = state.terminals.when_done.lock();
        g.read.then(|| {
            g.marked
                .keys()
                .filter_map(|p| SlateSlug::new(p.as_str()).ok())
                .collect::<Vec<_>>()
        })
    };
    let first = known.is_none();
    // What is read first must not be older than a change noted meanwhile.
    let _guard = if first {
        Some(state.terminals.prompts_lock.lock().await)
    } else {
        None
    };
    let paths = Arc::clone(&state.paths);
    let read = tokio::task::spawn_blocking(move || {
        known
            .unwrap_or_else(|| prompts::projects(&paths))
            .iter()
            .filter_map(|slug| prompts::read_list(&paths, slug).ok())
            .filter(|list| list.items.iter().any(|i| i.when_done.is_some()))
            .collect::<Vec<_>>()
    })
    .await;
    let Ok(lists) = read else { return Vec::new() };
    if first {
        for list in &lists {
            state.terminals.when_done.note(list);
        }
        state.terminals.when_done.lock().read = true;
    }
    lists
}

enum Verdict {
    Go,
    Wait(Option<WhenDoneWhy>),
    End(WhenDoneWhy),
}

/// What an armed item may do now. `asked`: the operator pressed "Send now", so
/// it does not wait for the end of the turn.
fn judge(state: &KbHandles, mark: &WhenDone, now: i64, asked: bool) -> Verdict {
    let term = mark.term_id.as_str();
    let book = &state.terminals.when_done;
    if now - mark.armed_at >= MAX_AGE_SECS {
        return Verdict::End(WhenDoneWhy::TooOld);
    }
    let closed = state
        .terminals
        .ended
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .contains(term);
    if closed {
        return Verdict::End(WhenDoneWhy::Closed);
    }
    let bound = state.live_registry.term_gate(term, now).bound;
    if bound.is_some_and(|sid| sid != mark.session_id) {
        return Verdict::End(WhenDoneWhy::OtherSession);
    }
    let dir = &state.terminals.term_dir;
    let gone = book.is_gone(term, dir.last_refresh().filter(|_| !dir.knows(term)));
    let held = why_not_free(state, term);
    match held {
        Some(NotFree::Unbound) => {
            if state.live_registry.has_ended(&mark.session_id) {
                Verdict::End(WhenDoneWhy::SessionEnded)
            } else if gone {
                Verdict::End(WhenDoneWhy::Closed)
            } else {
                Verdict::Wait(Some(WhenDoneWhy::Unlinked))
            }
        }
        Some(NotFree::Blocked) => Verdict::Wait(Some(WhenDoneWhy::Asks)),
        Some(NotFree::JustTyped) | None => {
            let over = match book.turn(&mark.session_id) {
                _ if asked => Ok(()),
                Some(Turn::Over) => Ok(()),
                Some(Turn::Running | Turn::Ending(_) | Turn::Sent(_)) => Err(None),
                // Also after a restart: what the session did meanwhile was not
                // heard, and a message must not go into a turn that runs.
                Some(Turn::Begun) | None => Err(Some(WhenDoneWhy::NoTurnYet)),
            };
            match over {
                Err(why) => Verdict::Wait(why),
                Ok(()) if held.is_some() => Verdict::Wait(Some(WhenDoneWhy::JustTyped)),
                Ok(()) => Verdict::Go,
            }
        }
    }
}

/// Why an item was not sent, or not seen to its end.
#[derive(Debug)]
pub(super) enum NotSent {
    /// It stays armed.
    Waits(Option<WhenDoneWhy>),
    Store(StoreError),
}

/// Send one armed item, once. `Ok`: it stands somewhere else now, sent or not,
/// and the queue says where.
async fn deliver(
    state: &Arc<KbHandles>,
    slug: &SlateSlug,
    item: &str,
    mark: &WhenDone,
    asked: bool,
) -> Result<(), NotSent> {
    let terminals = &state.terminals;
    let book = &terminals.when_done;
    let term = mark.term_id.as_str();
    let step = |from: WhenDoneState, to: Step| {
        let op = Op::Step {
            id: item.to_string(),
            from,
            to,
        };
        async move { change(state, slug, None, op).await.map_err(NotSent::Store) }
    };
    let Some(turn) = terminals.input_turns.wait(term).await else {
        return Err(NotSent::Waits(Some(WhenDoneWhy::Unreachable)));
    };
    let Some(_going) = book.start(item, term) else {
        return Err(NotSent::Store(StoreError::GoingOut));
    };
    let reached = spa_viewer_opens(state, term).await;
    match judge(state, mark, now_unix(), asked) {
        Verdict::Go => {}
        Verdict::Wait(why) => return Err(NotSent::Waits(why)),
        Verdict::End(why) => {
            let end = Step::Stands(WhenDoneState::Ended, Some(why));
            return step(WhenDoneState::Armed, end).await.map(drop);
        }
    }
    if !reached {
        return Err(NotSent::Waits(Some(WhenDoneWhy::Unreachable)));
    }
    // A daemon on its way out starts nothing it may not finish.
    if *state.shutdown.borrow() {
        return Err(NotSent::Waits(None));
    }
    // On disk before the first byte: from here on it is never sent again by
    // itself, whatever happens to this process.
    let taken = step(
        WhenDoneState::Armed,
        Step::Stands(WhenDoneState::Sending, None),
    )
    .await?;
    // The text as it was saved: it may have been changed since it was read.
    let text = taken
        .list
        .items
        .into_iter()
        .find(|i| i.id == item)
        .map(|i| i.text)
        .unwrap_or_default();
    // Saving takes a moment, in which somebody may have typed.
    let not_now = match judge(state, mark, now_unix(), asked) {
        Verdict::Go => None,
        Verdict::Wait(why) => Some(why),
        Verdict::End(_) => Some(None),
    };
    if let Some(why) = not_now {
        let back = Step::Stands(WhenDoneState::Armed, None);
        step(WhenDoneState::Sending, back).await?;
        return Err(NotSent::Waits(why));
    }
    let sid = mark.session_id.as_str();
    book.sending_into(sid, now_unix());
    let sent = send_unseen(state, term, text, turn).await;
    let to = match sent {
        Unseen::Sent => Step::Sent,
        Unseen::Written => Step::Stands(WhenDoneState::Written, None),
        Unseen::Unsure => Step::Stands(WhenDoneState::Unsure, None),
        Unseen::Refused { gone } => {
            book.not_sent_into(sid);
            let why = if gone {
                WhenDoneWhy::Closed
            } else {
                WhenDoneWhy::Refused
            };
            Step::Stands(WhenDoneState::Ended, Some(why))
        }
    };
    tracing::info!(term = %term, item = %item, asked, outcome = ?sent, "send when done");
    step(WhenDoneState::Sending, to).await.map(drop)
}

/// One look at every marked item: the lost ones become `unsure`, the ones whose
/// chance is over end, and of those that may go the first of each terminal goes.
pub(crate) async fn pass(state: &Arc<KbHandles>) {
    let book = &state.terminals.when_done;
    if !book.has_work() || !state.config.read().await.terminal.enabled() {
        return;
    }
    let lists = lists(state).await;
    let move_to = |id: &str, from: WhenDoneState, state: WhenDoneState, why| Op::Step {
        id: id.to_string(),
        from,
        to: Step::Stands(state, why),
    };
    let mut armed = Vec::new();
    // A text may stand in their input line: nothing goes behind it.
    let mut stuck: HashSet<&str> = HashSet::new();
    for list in &lists {
        let Ok(slug) = SlateSlug::new(list.project.as_str()) else {
            continue;
        };
        for item in &list.items {
            let Some(mark) = &item.when_done else {
                continue;
            };
            match mark.state {
                WhenDoneState::Armed => armed.push((slug.clone(), item.id.as_str(), mark)),
                WhenDoneState::Ended => {}
                WhenDoneState::Unsure | WhenDoneState::Written => {
                    stuck.insert(&mark.term_id);
                }
                WhenDoneState::Sending => {
                    stuck.insert(&mark.term_id);
                    if !book.is_going(&item.id) {
                        let op = move_to(
                            &item.id,
                            WhenDoneState::Sending,
                            WhenDoneState::Unsure,
                            None,
                        );
                        // Refused: whoever sent it has just said how it went.
                        let _ = change(state, &slug, None, op).await;
                    }
                }
            }
        }
    }
    // The order they were marked in; within a second, that of the queue.
    armed.sort_by_key(|(_, _, mark)| mark.armed_at);

    let now = now_unix();
    let mut waits = HashMap::new();
    let mut unlinked = false;
    let mut first: HashSet<&str> = HashSet::new();
    let mut go = Vec::new();
    for (slug, id, mark) in armed {
        let term = mark.term_id.as_str();
        match judge(state, mark, now, false) {
            Verdict::End(why) => {
                let op = move_to(id, WhenDoneState::Armed, WhenDoneState::Ended, Some(why));
                let _ = change(state, &slug, None, op).await;
            }
            Verdict::Wait(why) => {
                unlinked |= why == Some(WhenDoneWhy::Unlinked);
                if let Some(why) = why {
                    waits.insert(id.to_string(), why);
                }
            }
            Verdict::Go if stuck.contains(term) => {
                waits.insert(id.to_string(), WhenDoneWhy::Earlier);
            }
            Verdict::Go => {
                if first.insert(term) {
                    go.push((slug, id, mark));
                }
            }
        }
    }
    if unlinked {
        // Nobody may be looking at the terminals list, which is what tells that
        // one is gone.
        crate::terminal::dir_refresh::recheck_term_dir(state, now);
    }
    let going: Vec<&str> = go.iter().map(|(_, id, _)| *id).collect();
    let changed = book.set_waits(waits, &going);
    for list in &lists {
        if list.items.iter().any(|i| changed.contains(&i.id)) {
            prompts::emit_changed(state, list);
        }
    }

    // Side by side: a terminal that is slow to answer holds up no other one.
    let mut sending = Vec::new();
    for (slug, id, mark) in &go {
        sending.push(deliver(state, slug, id, mark, false));
    }
    let sent = futures::future::join_all(sending).await;
    for ((slug, id, _), sent) in go.iter().zip(sent) {
        let why = match sent {
            Err(NotSent::Waits(why)) => why,
            Ok(()) | Err(NotSent::Store(_)) => None,
        };
        if book.waits(id, why) {
            if let Some(list) = lists.iter().find(|l| l.project == slug.as_str()) {
                prompts::emit_changed(state, list);
            }
        }
    }
}

/// "Send now": the operator does not want `item` to wait for the end of the
/// turn. Every other check stays.
pub(super) async fn send_now(
    state: &Arc<KbHandles>,
    slug: &SlateSlug,
    item: &str,
) -> Result<(), NotSent> {
    let (paths, queue) = (Arc::clone(&state.paths), slug.clone());
    let list = tokio::task::spawn_blocking(move || prompts::read_list(&paths, &queue))
        .await
        .unwrap_or(Err(StoreError::Io))
        .map_err(NotSent::Store)?;
    let Some(found) = list.items.into_iter().find(|i| i.id == item) else {
        return Err(NotSent::Store(StoreError::NotFound));
    };
    match found.when_done {
        Some(mark) if mark.state == WhenDoneState::Armed => {
            deliver(state, slug, item, &mark, true).await
        }
        Some(mark) if mark.state == WhenDoneState::Sending => {
            Err(NotSent::Store(StoreError::GoingOut))
        }
        _ => Err(NotSent::Store(StoreError::NotMarked)),
    }
}

/// The refusal of a "Send now" that has to wait: problem type, status, words.
pub(super) fn refusal(why: Option<WhenDoneWhy>) -> (&'static str, StatusCode, &'static str) {
    match why {
        Some(WhenDoneWhy::Asks) => (
            ERR_TERM_BLOCKED,
            StatusCode::CONFLICT,
            "The agent asks something. Answer that first.",
        ),
        Some(WhenDoneWhy::JustTyped) => (
            ERR_TERM_JUST_TYPED,
            StatusCode::CONFLICT,
            "Somebody typed in the terminal just now. Look at its input line first.",
        ),
        Some(WhenDoneWhy::Unlinked) => (
            ERR_TERM_UNBOUND,
            StatusCode::CONFLICT,
            "No session is linked to the terminal now, so kb cannot see if it asks something.",
        ),
        _ => (
            ERR_TERMINAL_RUNNER_UNAVAILABLE,
            StatusCode::SERVICE_UNAVAILABLE,
            "The terminal does not answer now. The message still waits.",
        ),
    }
}

/// The task that looks: at the end of a turn, when an item was marked, and every
/// [`TICK`] while one waits. It ends with the shutdown signal.
pub(crate) fn spawn_task(state: Arc<KbHandles>) -> tokio::task::JoinHandle<()> {
    let mut shutdown = state.shutdown.subscribe();
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(TICK);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = shutdown.wait_for(|&down| down) => break,
                _ = ticker.tick() => {}
                _ = state.terminals.when_done.wake.notified() => {}
            }
            pass(&state).await;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_registry::{BlockEffect, LiveRow, ToolUpdate};
    use crate::terminal::prompts::PromptItem;
    use kb_core::sessions::live::Holder;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

    const TERM: &str = "abcd1234";
    const SID: &str = "s1";

    fn slug() -> SlateSlug {
        SlateSlug::new("proj").unwrap()
    }

    /// A daemon with a runner that answers every call with ok, unless told
    /// otherwise, and what was written into its terminals.
    struct Rig {
        state: Arc<KbHandles>,
        /// `(op, text or key)` of each call that writes.
        written: Arc<Mutex<Vec<(String, String)>>>,
        /// The reply line by op.
        replies: Arc<Mutex<HashMap<String, String>>>,
        tmp: tempfile::TempDir,
    }

    async fn daemon(tmp: &tempfile::TempDir, socket: &str) -> Arc<KbHandles> {
        let paths = Arc::new(kb_core::paths::KbPaths::rooted_at(tmp.path(), "twhen"));
        let state = Arc::new(KbHandles::new("twhen".into(), paths, chrono::Utc::now()));
        let mut cfg = state.config.write().await;
        cfg.terminal.enabled = Some(true);
        cfg.terminal.runner_socket = Some(tmp.path().join(socket));
        drop(cfg);
        state
    }

    async fn rig() -> Rig {
        let tmp = tempfile::tempdir().unwrap();
        let state = daemon(&tmp, "r.sock").await;
        let listener = tokio::net::UnixListener::bind(tmp.path().join("r.sock")).unwrap();
        let written = Arc::new(Mutex::new(Vec::new()));
        let replies = Arc::new(Mutex::new(HashMap::<String, String>::new()));
        let (log, says) = (written.clone(), replies.clone());
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (log, says) = (log.clone(), says.clone());
                tokio::spawn(async move {
                    let mut reader = tokio::io::BufReader::new(stream);
                    let mut line = String::new();
                    let _ = reader.read_line(&mut line).await;
                    let req: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
                    let op = req["op"].as_str().unwrap_or_default().to_string();
                    let what = match op.as_str() {
                        "keys" => &req["input"]["named"][0],
                        _ => &req["text"],
                    };
                    let what = what.as_str().unwrap_or_default().to_string();
                    let reply = says.lock().unwrap().get(&op).cloned();
                    if matches!(op.as_str(), "paste" | "enter" | "keys") {
                        log.lock().unwrap().push((op, what));
                    }
                    let reply = reply.unwrap_or("{\"status\":\"ok\",\"data\":{}}\n".to_string());
                    let _ = reader.into_inner().write_all(reply.as_bytes()).await;
                });
            }
        });
        Rig {
            state,
            written,
            replies,
            tmp,
        }
    }

    impl Rig {
        fn refuses(&self, op: &str, code: &str) {
            let line = format!("{{\"status\":\"err\",\"code\":\"{code}\",\"message\":\"no\"}}\n");
            self.replies.lock().unwrap().insert(op.to_string(), line);
        }

        /// The texts that went in, each with its Enter.
        fn sent(&self) -> Vec<String> {
            let g = self.written.lock().unwrap();
            let mut out = Vec::new();
            for (op, what) in g.iter() {
                match op.as_str() {
                    "paste" => out.push(what.clone()),
                    _ => out.last_mut().expect("an Enter without a text").push('!'),
                }
            }
            out
        }
    }

    /// The session `sid` in the terminal reports `event`.
    fn beat(state: &KbHandles, sid: &str, event: &str) -> Option<u64> {
        let now = now_unix();
        let row = LiveRow {
            session_id: sid.to_string(),
            harness: "claude".to_string(),
            holder: match event {
                "turn_end" => Holder::Human,
                "end" => Holder::Ended,
                _ => Holder::Agent,
            },
            last_activity_unix: now,
            lease_secs: 900,
            host: None,
            pid: None,
            cwd: None,
            model: None,
            title: None,
            last_line: None,
            blocked: false,
            detail_reason: None,
            blocked_tool: None,
            blocked_since_unix: None,
            touched_unix: now,
            touches: std::collections::VecDeque::new(),
            tool_update: ToolUpdate::Keep,
            last_tool: None,
            background: None,
            background_known: false,
            term: Some(TERM.to_string()),
            term_bound_unix: None,
            status: None,
            request: None,
            first_prompt: None,
        };
        let effect = if event == "blocked" {
            BlockEffect::Set
        } else {
            BlockEffect::Clear
        };
        state
            .live_registry
            .record_beat_term(row, now, effect, event == "start");
        state.terminals.when_done.beat(sid, event, now)
    }

    fn turn_ends(state: &KbHandles) {
        if let Some(turn) = beat(state, SID, "turn_end") {
            state.terminals.when_done.turn_over(SID, turn, false);
        }
    }

    async fn arm(state: &Arc<KbHandles>, text: &str) -> String {
        let op = Op::Add {
            text: text.to_string(),
            arm: Some(target(state, TERM).expect("a linked session")),
        };
        let list = change(state, &slug(), None, op).await.unwrap().list;
        list.items.last().unwrap().id.clone()
    }

    fn item(state: &KbHandles, id: &str) -> PromptItem {
        let mut list = prompts::read_list(&state.paths, &slug()).unwrap();
        state.terminals.when_done.explain(&mut list);
        list.items.into_iter().find(|i| i.id == id).unwrap()
    }

    fn stands(state: &KbHandles, id: &str) -> (WhenDoneState, Option<WhenDoneWhy>) {
        let mark = item(state, id).when_done.expect("a mark");
        (mark.state, mark.why)
    }

    #[tokio::test]
    async fn it_goes_once_when_the_turn_ends() {
        let rig = rig().await;
        let state = &rig.state;
        beat(state, SID, "prompt");
        let id = arm(state, "and now the tests").await;
        assert_eq!(state.terminals.when_done.marks_of(TERM), 1);
        pass(state).await;
        assert!(rig.sent().is_empty(), "the agent works");
        assert_eq!(stands(state, &id), (WhenDoneState::Armed, None));

        turn_ends(state);
        pass(state).await;
        assert_eq!(rig.sent(), ["and now the tests!"]);
        let done = item(state, &id);
        assert!(done.done_at.is_some() && done.when_done.is_none());
        assert_eq!(state.terminals.when_done.marks_of(TERM), 0);

        beat(state, SID, "prompt");
        turn_ends(state);
        pass(state).await;
        assert_eq!(rig.sent().len(), 1, "never a second time");
    }

    #[tokio::test]
    async fn one_marked_after_the_turn_ended_goes_at_once() {
        let rig = rig().await;
        beat(&rig.state, SID, "prompt");
        turn_ends(&rig.state);
        arm(&rig.state, "go on").await;
        pass(&rig.state).await;
        assert_eq!(rig.sent(), ["go on!"]);
    }

    #[tokio::test]
    async fn several_go_one_per_turn_in_the_order_they_were_marked() {
        let rig = rig().await;
        let state = &rig.state;
        beat(state, SID, "prompt");
        arm(state, "one").await;
        arm(state, "two").await;
        turn_ends(state);
        pass(state).await;
        pass(state).await;
        assert_eq!(rig.sent(), ["one!"]);
        // The end of the turn before, told again.
        turn_ends(state);
        pass(state).await;
        assert_eq!(rig.sent(), ["one!"]);
        beat(state, SID, "prompt");
        turn_ends(state);
        pass(state).await;
        assert_eq!(rig.sent(), ["one!", "two!"]);
    }

    #[tokio::test]
    async fn dispatch_that_delivers_at_the_end_of_a_turn_goes_first() {
        let rig = rig().await;
        let state = &rig.state;
        beat(state, SID, "prompt");
        arm(state, "go on").await;
        let turn = beat(state, SID, "turn_end").expect("an end");
        pass(state).await;
        state.terminals.when_done.turn_over(SID, turn, true);
        pass(state).await;
        assert!(rig.sent().is_empty());
        beat(state, SID, "prompt");
        turn_ends(state);
        pass(state).await;
        assert_eq!(rig.sent(), ["go on!"]);
    }

    #[tokio::test]
    async fn it_waits_while_the_agent_asks_or_somebody_types_and_says_so() {
        let rig = rig().await;
        let state = &rig.state;
        beat(state, SID, "prompt");
        let id = arm(state, "go on").await;
        beat(state, SID, "blocked");
        pass(state).await;
        assert_eq!(
            stands(state, &id),
            (WhenDoneState::Armed, Some(WhenDoneWhy::Asks))
        );
        assert!(matches!(
            send_now(state, &slug(), &id).await,
            Err(NotSent::Waits(Some(WhenDoneWhy::Asks)))
        ));

        turn_ends(state);
        state.terminals.operator_input.stamp(TERM, now_unix());
        pass(state).await;
        assert_eq!(
            stands(state, &id),
            (WhenDoneState::Armed, Some(WhenDoneWhy::JustTyped))
        );
        assert!(rig.sent().is_empty());

        state.terminals.operator_input.forget(TERM);
        pass(state).await;
        assert_eq!(rig.sent(), ["go on!"]);
    }

    #[tokio::test]
    async fn it_ends_unsent_when_its_session_or_terminal_is_no_longer_there() {
        for (event, want) in [
            ("another", WhenDoneWhy::OtherSession),
            ("end", WhenDoneWhy::SessionEnded),
            ("closed", WhenDoneWhy::Closed),
        ] {
            let rig = rig().await;
            let state = &rig.state;
            beat(state, SID, "prompt");
            let id = arm(state, "go on").await;
            match event {
                "another" => {
                    // Of two bound in the same second the smaller id counts.
                    beat(state, "s0", "start");
                    let turn = beat(state, "s0", "turn_end").unwrap();
                    state.terminals.when_done.turn_over("s0", turn, false);
                }
                "end" => {
                    beat(state, SID, "end");
                }
                _ => {
                    crate::terminal::events::emit_ended(state, TERM, None);
                }
            }
            pass(state).await;
            assert_eq!(stands(state, &id), (WhenDoneState::Ended, Some(want)));
            let kept = item(state, &id);
            assert_eq!((kept.text.as_str(), kept.done_at), ("go on", None));
            // The session comes back: what ended stays ended.
            beat(state, SID, "start");
            beat(state, SID, "prompt");
            turn_ends(state);
            pass(state).await;
            assert!(rig.sent().is_empty(), "{event}");
        }
    }

    #[tokio::test]
    async fn a_day_old_one_is_not_sent() {
        let rig = rig().await;
        let state = &rig.state;
        beat(state, SID, "prompt");
        let op = |text: &str| Op::Add {
            text: text.to_string(),
            arm: Some(target(state, TERM).unwrap()),
        };
        let at = |text: &str, ago: i64| {
            let list = prompts::apply(&state.paths, &slug(), None, op(text), now_unix() - ago)
                .unwrap()
                .list;
            list.items.last().unwrap().id.clone()
        };
        let old = at("old", MAX_AGE_SECS);
        at("young", MAX_AGE_SECS - 600);
        turn_ends(state);
        pass(state).await;
        assert_eq!(
            stands(state, &old),
            (WhenDoneState::Ended, Some(WhenDoneWhy::TooOld))
        );
        assert_eq!(rig.sent(), ["young!"]);
    }

    /// The process died after it had saved that the message goes out, and
    /// before it could save how that went.
    #[tokio::test]
    async fn after_a_crash_on_the_way_out_it_is_never_sent_again() {
        let rig = rig().await;
        beat(&rig.state, SID, "prompt");
        let id = arm(&rig.state, "deploy it").await;
        let op = Op::Step {
            id: id.clone(),
            from: WhenDoneState::Armed,
            to: Step::Stands(WhenDoneState::Sending, None),
        };
        change(&rig.state, &slug(), None, op).await.unwrap();

        let state = &daemon(&rig.tmp, "r.sock").await;
        for _ in 0..2 {
            beat(state, SID, "prompt");
            turn_ends(state);
            pass(state).await;
            assert_eq!(stands(state, &id), (WhenDoneState::Unsure, None));
        }
        assert!(matches!(
            send_now(state, &slug(), &id).await,
            Err(NotSent::Store(StoreError::NotMarked))
        ));
        assert!(rig.sent().is_empty());
    }

    #[tokio::test]
    async fn after_a_restart_it_waits_until_an_end_of_a_turn_was_seen() {
        let rig = rig().await;
        beat(&rig.state, SID, "prompt");
        let id = arm(&rig.state, "go on").await;

        let state = &daemon(&rig.tmp, "r.sock").await;
        pass(state).await;
        assert_eq!(
            stands(state, &id),
            (WhenDoneState::Armed, Some(WhenDoneWhy::Unlinked))
        );
        // Bound again by the runner's word, which reads as idle.
        state
            .live_registry
            .bind_attested(TERM, 1, SID, "claude", None, now_unix())
            .unwrap();
        pass(state).await;
        assert_eq!(
            stands(state, &id),
            (WhenDoneState::Armed, Some(WhenDoneWhy::NoTurnYet))
        );
        assert!(rig.sent().is_empty());
        // The operator need not wait for it.
        assert!(send_now(state, &slug(), &id).await.is_ok());
        assert_eq!(rig.sent(), ["go on!"]);
    }

    #[tokio::test]
    async fn a_refused_enter_leaves_the_text_there_and_nothing_goes_behind_it() {
        let rig = rig().await;
        let state = &rig.state;
        rig.refuses("enter", "paste-only");
        beat(state, SID, "prompt");
        let first = arm(state, "one").await;
        let second = arm(state, "two").await;
        turn_ends(state);
        pass(state).await;
        assert_eq!(stands(state, &first), (WhenDoneState::Written, None));

        beat(state, SID, "prompt");
        turn_ends(state);
        state.terminals.operator_input.forget(TERM);
        pass(state).await;
        assert_eq!(
            stands(state, &second),
            (WhenDoneState::Armed, Some(WhenDoneWhy::Earlier))
        );
        let pastes = |rig: &Rig| {
            let g = rig.written.lock().unwrap();
            g.iter().filter(|(op, _)| op == "paste").count()
        };
        assert_eq!(pastes(&rig), 1);
    }

    #[tokio::test]
    async fn without_a_clear_answer_it_may_have_been_sent_and_a_refused_text_was_not() {
        for (reply, want) in [
            (None, (WhenDoneState::Unsure, None)),
            (
                Some("multi-line-refused"),
                (WhenDoneState::Ended, Some(WhenDoneWhy::Refused)),
            ),
            (
                Some("no-session"),
                (WhenDoneState::Ended, Some(WhenDoneWhy::Closed)),
            ),
        ] {
            let rig = rig().await;
            let state = &rig.state;
            match reply {
                Some(code) => rig.refuses("paste", code),
                None => {
                    let silence = ("paste".to_string(), String::new());
                    rig.replies.lock().unwrap().extend([silence]);
                }
            }
            beat(state, SID, "prompt");
            let id = arm(state, "go on").await;
            turn_ends(state);
            pass(state).await;
            assert_eq!(stands(state, &id), want);
            beat(state, SID, "prompt");
            turn_ends(state);
            pass(state).await;
            assert_eq!(rig.sent(), ["go on"], "one try, no Enter");
        }
    }

    #[tokio::test]
    async fn a_runner_that_is_away_costs_it_nothing() {
        let rig = rig().await;
        beat(&rig.state, SID, "prompt");
        let id = arm(&rig.state, "go on").await;
        let state = &daemon(&rig.tmp, "nobody.sock").await;
        beat(state, SID, "prompt");
        turn_ends(state);
        pass(state).await;
        assert_eq!(
            stands(state, &id),
            (WhenDoneState::Armed, Some(WhenDoneWhy::Unreachable))
        );
        state.config.write().await.terminal.runner_socket = Some(rig.tmp.path().join("r.sock"));
        pass(state).await;
        assert_eq!(rig.sent(), ["go on!"]);
    }

    #[test]
    fn a_terminal_is_gone_only_when_two_lists_apart_lack_it() {
        let book = WhenDoneBook::default();
        assert!(!book.is_gone(TERM, Some(100)));
        assert!(!book.is_gone(TERM, Some(100 + GONE_SECS - 1)));
        assert!(book.is_gone(TERM, Some(100 + GONE_SECS)));
        // Listed again: it starts over.
        assert!(!book.is_gone(TERM, None));
        assert!(!book.is_gone(TERM, Some(100 + 2 * GONE_SECS)));
    }
}
