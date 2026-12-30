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
//!   work, by the times of the beats and not by their arrival, and when no sign
//!   of work came for [`SETTLE_SECS`] since. The live registry is not asked: a
//!   session that was bound again after a restart reads as idle there although
//!   nobody knows what it does. While its background agents work the agent is
//!   not done. After a message of ours the next one waits for the end of the
//!   turn that one started. A turn that a person stopped is not work that is
//!   done either: the message waits for the end of the next one.
//! - **Never into another text.** It waits while the input line may hold
//!   something: a line somebody began to type, a message of ours that did not go,
//!   or one of dispatch.
//! - **It ends** unsent, with the reason, when the terminal closes, another
//!   session is in it, the session ends or a day has passed. The text stays in
//!   the queue.
//!
//! The writing itself is the paste route's (`routes::terms::send_unseen`), with
//! the checks of its `if_free` ([`why_not_free`]). Dispatch comes first at the
//! end of a turn. It holds its own messages back while one of these is on its
//! way ([`WhenDoneBook::sends_to`]), and these wait while a text of dispatch may
//! stand in the input line.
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
use crate::terminal::pause;
use crate::terminal::prompts::{
    self, change, Op, PromptList, Step, StoreError, Target, WhenDone, WhenDoneState, WhenDoneWhy,
    ERR_PROMPT_LINE_TAKEN,
};

/// How often an item that waits for something no event tells of is looked at.
const TICK: Duration = Duration::from_secs(5);
/// An item older than this is not sent any more.
const MAX_AGE_SECS: i64 = 24 * 3600;
/// The turn may go on right after its end: a hook asks for one more, or beats
/// overtook each other. So long nothing is sent, and a sign of work takes the
/// end back.
const SETTLE_SECS: i64 = 3;
/// A command that starts no turn ([`starts_no_turn`]) is through after this
/// long without a sign of work. A longer `/compact` holds the next message back
/// itself: omp keeps a prompt until the compaction is done.
const NO_TURN_SECS: i64 = crate::dispatch_delivery::SLASH_SETTLE_SECS;
/// A terminal is gone when two runner lists at least this far apart lack it: one
/// alone lacks a terminal whose holder was slow to answer.
const GONE_SECS: i64 = 60;
/// More sessions than this are not remembered. Past it the book starts again,
/// which costs each one the wait for its next end of a turn.
const SESSIONS_MAX: usize = 1024;

fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

/// What the beats said of a session's turn. `no` numbers what is taken back or
/// followed up later. `helpers`: its background agents worked on at the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    /// The session began and has shown no work: whether it has any is not known.
    Begun,
    Running,
    /// It ended; dispatch may still deliver something into it.
    Ending {
        no: u64,
        helpers: bool,
    },
    Over {
        since: i64,
        helpers: bool,
    },
    /// A message went in at this time, and the turn it starts has not ended.
    Sent {
        no: u64,
        at: i64,
        no_turn: bool,
    },
}

/// How the turn of a session stands, for one who changes its conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stands {
    /// No beat of it was heard since the daemon started.
    Unheard,
    /// It began, and nothing was said in it since.
    Begun,
    Works,
    /// Its turn is over; `helpers` work on.
    Over {
        helpers: bool,
    },
}

/// The turn of a session, and when the newest beat that told of it was sent.
#[derive(Debug, Clone, Copy)]
struct Heard {
    turn: Turn,
    at: i64,
}

/// What [`WhenDoneBook::sending_into`] changed.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Began {
    before: Turn,
    no: u64,
}

/// A marked item, as far as its terminal is concerned.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Marked {
    term: String,
    /// It waits to be sent or is on its way; else it only waits to be looked at.
    goes: bool,
}

#[derive(Debug, Default)]
struct Inner {
    /// Every queue was read once.
    read: bool,
    /// Project to the marked items of its queue.
    marked: HashMap<String, Vec<Marked>>,
    /// The items on their way, each with its terminal.
    going: HashMap<String, String>,
    /// Why an armed item waits, when it is not only for the end of the turn.
    waits: HashMap<String, WhenDoneWhy>,
    /// By session id.
    turns: HashMap<String, Heard>,
    /// The last [`Turn`] number given.
    no: u64,
    /// The first list that lacked a terminal.
    gone: HashMap<String, i64>,
}

/// See the module doc.
#[derive(Debug, Default)]
pub(crate) struct WhenDoneBook {
    inner: Mutex<Inner>,
    wake: Notify,
    /// The time a test says it is; 0 = the real one.
    #[cfg(test)]
    clock: std::sync::atomic::AtomicI64,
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

    fn now(&self) -> i64 {
        #[cfg(test)]
        {
            let set = self.clock.load(std::sync::atomic::Ordering::SeqCst);
            if set != 0 {
                return set;
            }
        }
        now_unix()
    }

    /// Look at the marked items now.
    pub(crate) fn wake(&self) {
        self.wake.notify_one();
    }

    /// Take in a queue that was written. Returns the terminals that have
    /// another number of marked items now.
    pub(super) fn note(&self, list: &PromptList) -> Vec<String> {
        let now: Vec<Marked> = list
            .items
            .iter()
            .filter_map(|i| i.when_done.as_ref())
            .map(|w| Marked {
                term: w.term_id.clone(),
                goes: matches!(w.state, WhenDoneState::Armed | WhenDoneState::Sending),
            })
            .collect();
        let mut g = self.lock();
        let before = g.marked.remove(&list.project).unwrap_or_default();
        if !now.is_empty() {
            g.marked.insert(list.project.clone(), now.clone());
        }
        drop(g);
        let count = |of: &[Marked], term: &str| of.iter().filter(|m| m.term == term).count();
        let mut moved: Vec<String> = before
            .iter()
            .chain(&now)
            .filter(|m| count(&before, &m.term) != count(&now, &m.term))
            .map(|m| m.term.clone())
            .collect();
        moved.sort();
        moved.dedup();
        moved
    }

    /// How many items are marked for `term`.
    pub(crate) fn marks_of(&self, term: &str) -> u32 {
        let g = self.lock();
        let of_term = g.marked.values().flatten().filter(|m| m.term == term);
        u32::try_from(of_term.count()).unwrap_or(u32::MAX)
    }

    /// Whether a message is still to go into `term`.
    pub(crate) fn waits_for(&self, term: &str) -> bool {
        let g = self.lock();
        let mut all = g.marked.values().flatten();
        all.any(|m| m.goes && m.term == term)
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

    /// A lifecycle beat of a session in a terminal, sent at `at`. `helpers`: it
    /// tells of background agents that still work. For the end of a turn the
    /// answer is its number, for [`Self::turn_over`].
    pub(crate) fn beat(&self, sid: &str, event: &str, at: i64, helpers: bool) -> Option<u64> {
        // A clock that runs ahead must not make every later beat an old one.
        let at = at.min(self.now());
        let mut g = self.lock();
        let last = g.turns.get(sid).copied();
        // Each beat is a program of its own, and one can overtake another. The
        // times are whole seconds: of a tool and an end in one of them the end
        // came last, since no tool runs right after it.
        let overtaken = last.is_some_and(|h| {
            let over = matches!(h.turn, Turn::Ending { .. } | Turn::Over { .. });
            at < h.at || (at == h.at && over && event == "tool")
        });
        if overtaken {
            return None;
        }
        let mut ended = None;
        let turn = match (event, last.map(|h| h.turn)) {
            ("end", _) => {
                g.turns.remove(sid);
                None
            }
            // The turn before our message, told again.
            ("turn_end", Some(Turn::Sent { at: sent, .. })) if at <= sent => None,
            ("turn_end", _) => {
                g.no += 1;
                ended = Some(g.no);
                Some(Turn::Ending { no: g.no, helpers })
            }
            ("start", _) => Some(Turn::Begun),
            _ => Some(Turn::Running),
        };
        if let Some(turn) = turn {
            if g.turns.len() >= SESSIONS_MAX && last.is_none() {
                g.turns.clear();
            }
            g.turns.insert(sid.to_string(), Heard { turn, at });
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
        let now = self.now();
        let mut g = self.lock();
        g.no += 1;
        let next = g.no;
        if let Some(heard) = g.turns.get_mut(sid) {
            if let Turn::Ending { no, helpers } = heard.turn {
                if no == turn && taken {
                    heard.turn = Turn::Sent {
                        no: next,
                        at: now,
                        no_turn: false,
                    };
                } else if no == turn {
                    heard.turn = Turn::Over {
                        since: now,
                        helpers,
                    };
                }
            }
        }
        drop(g);
        self.wake();
    }

    fn turn(&self, sid: &str) -> Option<Turn> {
        self.lock().turns.get(sid).map(|h| h.turn)
    }

    pub(super) fn stands(&self, sid: &str) -> Stands {
        let now = self.now();
        match self.turn(sid) {
            None => Stands::Unheard,
            Some(Turn::Begun) => Stands::Begun,
            Some(Turn::Over { since, helpers }) if now - since >= SETTLE_SECS => {
                Stands::Over { helpers }
            }
            Some(Turn::Sent {
                at, no_turn: true, ..
            }) if now - at >= NO_TURN_SECS => Stands::Over { helpers: false },
            Some(_) => Stands::Works,
        }
    }

    /// Whether a beat of this session was heard since the daemon started.
    pub(super) fn has_heard(&self, sid: &str) -> bool {
        self.turn(sid).is_some()
    }

    /// How long until the next end of a turn has settled, while a message may
    /// wait for that.
    fn settles_in(&self) -> Option<Duration> {
        let now = self.now();
        let g = self.lock();
        if g.marked.is_empty() {
            return None;
        }
        let left = |h: &Heard| match h.turn {
            Turn::Over { since, .. } => u64::try_from(since + SETTLE_SECS - now).ok(),
            _ => None,
        };
        let soonest = g.turns.values().filter_map(left).filter(|s| *s > 0).min();
        soonest.map(Duration::from_secs)
    }

    /// A message goes to a session whose turn is over: the next one begins. One
    /// sent into a running turn changes nothing: that turn still has to end.
    /// Said again after the Enter, which can come seconds after the text.
    /// `no_turn`: see [`starts_no_turn`].
    pub(crate) fn sending_into(&self, sid: &str, no_turn: bool) -> Option<Began> {
        let at = self.now();
        let mut g = self.lock();
        g.no += 1;
        let no = g.no;
        let heard = g.turns.get_mut(sid)?;
        let before = heard.turn;
        if !matches!(before, Turn::Over { .. } | Turn::Sent { .. }) {
            return None;
        }
        heard.turn = Turn::Sent { no, at, no_turn };
        Some(Began { before, no })
    }

    /// Nothing was written after [`Self::sending_into`]: take back what that
    /// changed, unless something was sent or heard since.
    fn not_sent_into(&self, sid: &str, began: Option<Began>) {
        let Some(Began { before, no: mine }) = began else {
            return;
        };
        if let Some(heard) = self.lock().turns.get_mut(sid) {
            if matches!(heard.turn, Turn::Sent { no, .. } if no == mine) {
                heard.turn = before;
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

/// Whether `text` is a command that the agent in terminal `term` works off
/// without a turn, so that no end of one follows. Of the commands the page lets
/// wait only omp has such: Claude tells of the end of its `/compact` as of a
/// turn, and `/clear` begins another session.
pub(crate) fn starts_no_turn(state: &KbHandles, term: &str, text: &str) -> bool {
    const OMP: [&str; 4] = ["/compact", "/kb-context", "/kb-desk", "/kb-slate"];
    text.starts_with('/')
        && text
            .split_whitespace()
            .next()
            .is_some_and(|name| OMP.contains(&name))
        && state
            .live_registry
            .session_for_term(term, now_unix())
            .is_some_and(|(row, _, _)| row.harness == "omp")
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

/// Why a terminal that ended did, as far as the pause ledger knows.
fn ended_why(state: &KbHandles, term: &str) -> WhenDoneWhy {
    use kb_core::terminal_pause::wire::TermEndReason;
    match pause::view(state).get(term).and_then(|rec| rec.reason) {
        Some(TermEndReason::HostRestart) => WhenDoneWhy::Restarted,
        Some(reason) if reason.is_pause() => WhenDoneWhy::Paused,
        _ => WhenDoneWhy::Closed,
    }
}

/// What an armed item may do now. `asked`: the operator pressed "Send now", so
/// it does not wait for the end of the turn, nor for a line that was begun
/// long ago: he can look at it.
fn judge(state: &KbHandles, mark: &WhenDone, asked: bool) -> Verdict {
    let term = mark.term_id.as_str();
    let book = &state.terminals.when_done;
    let now = book.now();
    if now - mark.armed_at >= MAX_AGE_SECS {
        return Verdict::End(WhenDoneWhy::TooOld);
    }
    // A pause says that the terminal ended before it has stopped it, and the
    // runner may refuse.
    if pause::is_busy(state, term) {
        return Verdict::Wait(Some(WhenDoneWhy::Unreachable));
    }
    let closed = state
        .terminals
        .ended
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .contains(term);
    if closed {
        return Verdict::End(ended_why(state, term));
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
                Some(Turn::Over { helpers: true, .. }) => Err(Some(WhenDoneWhy::Helpers)),
                Some(Turn::Over { since, .. }) if now - since >= SETTLE_SECS => Ok(()),
                Some(Turn::Sent {
                    at, no_turn: true, ..
                }) if now - at >= NO_TURN_SECS => Ok(()),
                Some(
                    Turn::Running | Turn::Ending { .. } | Turn::Over { .. } | Turn::Sent { .. },
                ) => Err(None),
                // Also after a restart: what the session did meanwhile was not
                // heard, and a message must not go into a turn that runs.
                Some(Turn::Begun) | None => Err(Some(WhenDoneWhy::NoTurnYet)),
            };
            let typed = &state.terminals.operator_input;
            match over {
                Err(why) => Verdict::Wait(why),
                Ok(()) if !asked && typed.holds_line(term) => {
                    Verdict::Wait(Some(WhenDoneWhy::Unsent))
                }
                Ok(()) if held.is_some() => Verdict::Wait(Some(WhenDoneWhy::JustTyped)),
                Ok(()) if dispatch_text_in(state, term) => {
                    Verdict::Wait(Some(WhenDoneWhy::OtherText))
                }
                // The turn failed: this would run into the same trouble, and it was
                // meant for work that is done.
                Ok(()) if !asked && state.terminals.go_on.has_failed(term) => {
                    Verdict::Wait(Some(WhenDoneWhy::Stopped))
                }
                Ok(()) if !asked && was_stopped(state, term) => {
                    Verdict::Wait(Some(WhenDoneWhy::YouStopped))
                }
                Ok(()) => Verdict::Go,
            }
        }
    }
}

/// Whether a person stopped the last turn in `term` and none began since.
fn was_stopped(state: &KbHandles, term: &str) -> bool {
    let row = state.live_registry.session_for_term(term, now_unix());
    row.is_some_and(|(row, _, _)| row.asks.stopped())
}

/// Whether a text of dispatch may stand in the input line of `term`.
pub(super) fn dispatch_text_in(state: &KbHandles, term: &str) -> bool {
    let svc = state.dispatch_start.current();
    svc.is_some_and(|svc| svc.has_text_in(term))
}

/// Whether the text of a marked item may stand in the input line of its
/// terminal: nothing goes behind it.
fn in_doubt(mark: &WhenDone) -> bool {
    match mark.state {
        WhenDoneState::Sending | WhenDoneState::Unsure | WhenDoneState::Written => true,
        WhenDoneState::Armed | WhenDoneState::Ended => false,
    }
}

/// Whether another marked item than `item` may have left its text in `term`.
pub(super) async fn is_behind_another(state: &Arc<KbHandles>, item: &str, term: &str) -> bool {
    let lists = lists(state).await;
    let mut marked = lists.iter().flat_map(|l| &l.items);
    marked.any(|i| {
        let mark = i.when_done.as_ref();
        i.id != item && mark.is_some_and(|m| m.term_id == term && in_doubt(m))
    })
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
    match judge(state, mark, asked) {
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
    // Nobody else sends a marked item into this terminal now, and whoever did
    // has saved how that went.
    if is_behind_another(state, item, term).await {
        return Err(NotSent::Waits(Some(WhenDoneWhy::Earlier)));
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
    let not_now = match judge(state, mark, asked) {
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
    let began = book.sending_into(sid, starts_no_turn(state, term, &text));
    let sent = send_unseen(state, term, text, turn).await;
    let to = match sent {
        Unseen::Sent => Step::Sent,
        Unseen::Written => Step::Stands(WhenDoneState::Written, None),
        Unseen::Unsure => Step::Stands(WhenDoneState::Unsure, None),
        Unseen::Refused { gone } => {
            book.not_sent_into(sid, began);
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
    // The terminals where one is in doubt.
    let mut stuck: HashSet<&str> = HashSet::new();
    for list in &lists {
        let Ok(slug) = SlateSlug::new(list.project.as_str()) else {
            continue;
        };
        for item in &list.items {
            let Some(mark) = &item.when_done else {
                continue;
            };
            if in_doubt(mark) {
                stuck.insert(&mark.term_id);
            }
            match mark.state {
                WhenDoneState::Armed => armed.push((slug.clone(), item.id.as_str(), mark)),
                WhenDoneState::Sending if !book.is_going(&item.id) => {
                    let op = move_to(
                        &item.id,
                        WhenDoneState::Sending,
                        WhenDoneState::Unsure,
                        None,
                    );
                    // Refused: whoever sent it has just said how it went.
                    let _ = change(state, &slug, None, op).await;
                }
                _ => {}
            }
        }
    }
    // The order they were marked in; within a second, that of the queue.
    armed.sort_by_key(|(_, _, mark)| mark.armed_at);

    let mut waits = HashMap::new();
    let mut unlinked = false;
    let mut first: HashSet<&str> = HashSet::new();
    let mut go = Vec::new();
    for (slug, id, mark) in armed {
        let term = mark.term_id.as_str();
        match judge(state, mark, false) {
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
        crate::terminal::dir_refresh::recheck_term_dir(state, now_unix());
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
        Some(WhenDoneWhy::Earlier) => (
            ERR_PROMPT_LINE_TAKEN,
            StatusCode::CONFLICT,
            "The message before it may stand in the input line. Look at that one first.",
        ),
        Some(WhenDoneWhy::OtherText) => (
            ERR_PROMPT_LINE_TAKEN,
            StatusCode::CONFLICT,
            "Another agent's message may stand in the input line. This one still waits.",
        ),
        _ => (
            ERR_TERMINAL_RUNNER_UNAVAILABLE,
            StatusCode::SERVICE_UNAVAILABLE,
            "The terminal does not answer now. The message still waits.",
        ),
    }
}

/// The task that looks: at the end of a turn and when that has settled, when an
/// item was marked, and every [`TICK`] while one waits. It ends with the shutdown
/// signal.
pub(crate) fn spawn_task(state: Arc<KbHandles>) -> tokio::task::JoinHandle<()> {
    let mut shutdown = state.shutdown.subscribe();
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(TICK);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let settled = state.terminals.when_done.settles_in();
            tokio::select! {
                _ = shutdown.wait_for(|&down| down) => break,
                _ = ticker.tick() => {}
                _ = state.terminals.when_done.wake.notified() => {}
                _ = tokio::time::sleep(settled.unwrap_or_default()), if settled.is_some() => {}
            }
            pass(&state).await;
        }
    })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::dispatch_delivery::{DeliveryService, Op as Act, SubmitOutcome};
    use crate::live_registry::{BlockEffect, LiveRow, ToolUpdate};
    use crate::terminal::events::{ended_claim, ended_forget};
    use crate::terminal::operator_input::Typed;
    use crate::terminal::prompts::PromptItem;
    use kb_core::sessions::live::Holder;
    use kb_core::terminal_pause::ledger::{Kind as PauseKind, Row as PauseRow};
    use kb_core::terminal_pause::wire::TermEndReason;
    use std::sync::atomic::Ordering;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

    pub(in crate::terminal) const TERM: &str = "abcd1234";
    pub(in crate::terminal) const SID: &str = "s1";

    fn slug() -> SlateSlug {
        SlateSlug::new("proj").unwrap()
    }

    /// A daemon with a runner that answers every call with ok, unless told
    /// otherwise, and what was written into its terminals.
    pub(in crate::terminal) struct Rig {
        pub(in crate::terminal) state: Arc<KbHandles>,
        /// `(op, text or key)` of each call that writes.
        written: Arc<Mutex<Vec<(String, String)>>>,
        /// Every call, whole.
        asked: Arc<Mutex<Vec<serde_json::Value>>>,
        /// The reply line by op; `$to_sid` in it is that of the call.
        replies: Arc<Mutex<HashMap<String, String>>>,
        /// See [`Rig::parks_a_paste`].
        park: Arc<Mutex<Option<Park>>>,
        tmp: tempfile::TempDir,
    }

    /// `(the text is there, answer now)`.
    type Park = (Arc<Notify>, Arc<Notify>);

    async fn daemon(tmp: &tempfile::TempDir, socket: &str) -> Arc<KbHandles> {
        let paths = Arc::new(kb_core::paths::KbPaths::rooted_at(tmp.path(), "twhen"));
        let state = Arc::new(KbHandles::new("twhen".into(), paths, chrono::Utc::now()));
        let mut cfg = state.config.write().await;
        cfg.terminal.enabled = Some(true);
        cfg.terminal.runner_socket = Some(tmp.path().join(socket));
        drop(cfg);
        let clock = &state.terminals.when_done.clock;
        clock.store(now_unix(), Ordering::SeqCst);
        state
    }

    /// Time stands still but for this.
    pub(in crate::terminal) fn later(state: &KbHandles, secs: i64) {
        let clock = &state.terminals.when_done.clock;
        clock.fetch_add(secs, Ordering::SeqCst);
    }

    pub(in crate::terminal) async fn rig() -> Rig {
        let tmp = tempfile::tempdir().unwrap();
        let state = daemon(&tmp, "r.sock").await;
        let listener = tokio::net::UnixListener::bind(tmp.path().join("r.sock")).unwrap();
        let written = Arc::new(Mutex::new(Vec::new()));
        let replies = Arc::new(Mutex::new(HashMap::<String, String>::new()));
        let park = Arc::new(Mutex::new(None::<Park>));
        let (log, says, parks) = (written.clone(), replies.clone(), park.clone());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let all = asked.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (log, says, parks) = (log.clone(), says.clone(), parks.clone());
                let all = all.clone();
                tokio::spawn(async move {
                    let mut reader = tokio::io::BufReader::new(stream);
                    let mut line = String::new();
                    let _ = reader.read_line(&mut line).await;
                    let req: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
                    all.lock().unwrap().push(req.clone());
                    let op = req["op"].as_str().unwrap_or_default().to_string();
                    let what = match op.as_str() {
                        "keys" => &req["input"]["named"][0],
                        _ => &req["text"],
                    };
                    let what = what.as_str().unwrap_or("^U").to_string();
                    let to_sid = req["to_sid"].as_str().unwrap_or_default();
                    let reply = says.lock().unwrap().get(&op).cloned();
                    let reply = reply.map(|r| r.replace("$to_sid", to_sid));
                    let parked = match op.as_str() {
                        "paste" => parks.lock().unwrap().take(),
                        _ => None,
                    };
                    if matches!(op.as_str(), "paste" | "enter" | "keys") {
                        log.lock().unwrap().push((op, what));
                    }
                    if let Some((there, answer)) = parked {
                        there.notify_one();
                        answer.notified().await;
                    }
                    let reply = reply.unwrap_or("{\"status\":\"ok\",\"data\":{}}\n".to_string());
                    let _ = reader.into_inner().write_all(reply.as_bytes()).await;
                });
            }
        });
        Rig {
            state,
            written,
            asked,
            replies,
            park,
            tmp,
        }
    }

    impl Rig {
        pub(in crate::terminal) fn refuses(&self, op: &str, code: &str) {
            let line = format!("{{\"status\":\"err\",\"code\":\"{code}\",\"message\":\"no\"}}\n");
            self.replies.lock().unwrap().insert(op.to_string(), line);
        }

        pub(in crate::terminal) fn answers(&self, op: &str, data: &str) {
            let line = format!("{{\"status\":\"ok\",\"data\":{data}}}\n");
            self.replies.lock().unwrap().insert(op.to_string(), line);
        }

        /// The calls of `op`, in order.
        pub(in crate::terminal) fn asked(&self, op: &str) -> Vec<serde_json::Value> {
            let all = self.asked.lock().unwrap();
            all.iter().filter(|r| r["op"] == op).cloned().collect()
        }

        /// The runner hangs up on `op` without a word.
        pub(in crate::terminal) fn is_silent(&self, op: &str) {
            let mut replies = self.replies.lock().unwrap();
            replies.insert(op.to_string(), String::new());
        }

        /// The texts that went in, each with its Enter, and the Ctrl-U that
        /// dispatch sends before one.
        pub(in crate::terminal) fn sent(&self) -> Vec<String> {
            let g = self.written.lock().unwrap();
            let mut out = Vec::new();
            for (op, what) in g.iter() {
                match (op.as_str(), what.as_str()) {
                    ("paste", _) | ("keys", "^U") => out.push(what.clone()),
                    _ => out.last_mut().expect("an Enter without a text").push('!'),
                }
            }
            out
        }

        /// The next text is written, and its writer hears of it when told to.
        fn parks_a_paste(&self) -> Park {
            let park = (Arc::new(Notify::new()), Arc::new(Notify::new()));
            *self.park.lock().unwrap() = Some(park.clone());
            park
        }

        /// Dispatch over the same runner, with `text` held for the terminal
        /// until the running turn ends.
        async fn dispatch_holds(&self, text: &str) -> Arc<DeliveryService> {
            use kb_core::dispatch::{Actor, Consent, FromKind, Kind, NewRow, Strength};
            let state = &self.state;
            state.config.write().await.dispatch.enabled = Some(true);
            let ledger = state.dispatch_ledger().unwrap();
            let from = Actor {
                kind: FromKind::Session,
                id: "s-9".to_string(),
                harness: "claude".to_string(),
                strength: Strength::Claimed,
            };
            let mut row = NewRow::new(1, Kind::Send, from);
            row.consent = Consent::Free;
            row.body_raw = Some(text);
            row.to = Some(kb_core::dispatch::Target {
                session_id: Some(SID.to_string()),
                term_id: Some(TERM.to_string()),
                ..Default::default()
            });
            let act = ledger.append(row).unwrap().seq;
            let svc = Arc::new(DeliveryService::live(state.clone(), ledger));
            state.dispatch_start.set(Some(svc.clone()));
            let op = Act::PasteEnter {
                term_id: TERM.to_string(),
                text: text.to_string(),
            };
            let held = svc.submit(act, op).await.unwrap();
            assert_eq!(held, SubmitOutcome::Held, "the agent works");
            svc
        }
    }

    /// The turn ends, as the route of the beats tells it: dispatch first.
    async fn turn_ends_with(state: &KbHandles, svc: &DeliveryService) -> Vec<SubmitOutcome> {
        let turn = beat(state, SID, "turn_end").expect("an end");
        let done = svc.on_turn_end(SID).await;
        let done: Vec<_> = done.into_iter().map(|(_, how)| how).collect();
        let taken = done.contains(&SubmitOutcome::Delivered);
        state.terminals.when_done.turn_over(SID, turn, taken);
        done
    }

    /// The end that was heard last has settled.
    pub(in crate::terminal) fn turn_settles(state: &KbHandles) {
        later(state, SETTLE_SECS);
    }

    /// A beat of an omp session in the terminal, over its route.
    pub(in crate::terminal) async fn hears(
        state: &Arc<KbHandles>,
        event: &str,
        detail: serde_json::Value,
    ) {
        use axum::extract::{Json, State};
        state.terminals.term_dir.insert(TERM, 7);
        let beat = serde_json::json!({
            "session_id": SID,
            "harness": "omp",
            "event": event,
            "at": state.terminals.when_done.now().to_string(),
            "term": TERM,
            "pid": 7,
            "detail": detail,
        });
        let body = Json(serde_json::from_value(beat).unwrap());
        let resp = crate::routes::sessions::beat(State(state.clone()), body).await;
        assert_eq!(resp.status(), StatusCode::OK);
    }

    /// The session `sid` in the terminal reports `event`.
    pub(in crate::terminal) fn beat(state: &KbHandles, sid: &str, event: &str) -> Option<u64> {
        let now = state.terminals.when_done.now();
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
            claimed_since_unix: None,
            status: None,
            request: None,
            first_prompt: None,
            told: None,
            asks: Default::default(),
        };
        let effect = if event == "blocked" {
            BlockEffect::Set
        } else {
            BlockEffect::Clear
        };
        state
            .live_registry
            .record_beat_term(row, now, effect, event == "start");
        state.terminals.when_done.beat(sid, event, now, false)
    }

    /// The turn ends, and nothing comes after it.
    fn turn_ends(state: &KbHandles) {
        if let Some(turn) = beat(state, SID, "turn_end") {
            state.terminals.when_done.turn_over(SID, turn, false);
        }
        later(state, SETTLE_SECS);
    }

    pub(in crate::terminal) async fn arm(state: &Arc<KbHandles>, text: &str) -> String {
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

    pub(in crate::terminal) fn stands(
        state: &KbHandles,
        id: &str,
    ) -> (WhenDoneState, Option<WhenDoneWhy>) {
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
        assert!(state.terminals.when_done.waits_for(TERM));
        pass(state).await;
        assert!(rig.sent().is_empty(), "the agent works");
        assert_eq!(stands(state, &id), (WhenDoneState::Armed, None));

        turn_ends(state);
        pass(state).await;
        assert_eq!(rig.sent(), ["and now the tests!"]);
        let done = item(state, &id);
        assert!(done.done_at.is_some() && done.when_done.is_none());
        assert_eq!(state.terminals.when_done.marks_of(TERM), 0);
        assert!(!state.terminals.when_done.waits_for(TERM));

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

    /// The end of a turn is not always the end of the work: a hook asks for one
    /// more turn right after it.
    #[tokio::test]
    async fn work_right_after_the_end_of_a_turn_takes_the_end_back() {
        let rig = rig().await;
        let state = &rig.state;
        let book = &state.terminals.when_done;
        beat(state, SID, "prompt");
        let id = arm(state, "go on").await;
        let turn = beat(state, SID, "turn_end").expect("an end");
        assert_eq!(book.settles_in(), None);
        book.turn_over(SID, turn, false);
        let settle = Duration::from_secs(SETTLE_SECS.unsigned_abs());
        assert_eq!(book.settles_in(), Some(settle));
        later(state, SETTLE_SECS - 1);
        pass(state).await;
        assert_eq!(stands(state, &id), (WhenDoneState::Armed, None));
        beat(state, SID, "tool");
        later(state, 60);
        pass(state).await;
        assert!(rig.sent().is_empty());

        turn_ends(state);
        assert_eq!(book.settles_in(), None);
        pass(state).await;
        assert_eq!(rig.sent(), ["go on!"]);
    }

    #[test]
    fn a_beat_counts_by_when_it_was_sent_not_by_when_it_came() {
        let book = WhenDoneBook::default();
        let is = |now: i64| book.clock.store(now, Ordering::SeqCst);
        let ends = |at: i64| book.beat("s", "turn_end", at, false);
        let over = |b: &WhenDoneBook| matches!(b.turn("s"), Some(Turn::Over { .. }));
        is(100);
        book.beat("s", "prompt", 90, false);
        let turn = ends(95).expect("an end");
        book.turn_over("s", turn, false);
        for (event, at) in [("tool", 93), ("tool", 95), ("prompt", 94), ("end", 94)] {
            assert_eq!(book.beat("s", event, at, false), None);
            assert!(over(&book), "{event} of {at} is older than the end");
        }
        // The next prompt can come in the second in which the turn ended.
        book.beat("s", "prompt", 95, false);
        assert_eq!(book.turn("s"), Some(Turn::Running));
        assert_eq!(ends(94), None, "the turn before that prompt");

        // A message goes out: ends up to then are of the turn before it, and a
        // turn of one second is one.
        let turn = ends(97).expect("an end");
        book.turn_over("s", turn, false);
        assert!(book.sending_into("s", false).is_some());
        assert_eq!(ends(100), None);
        is(101);
        assert!(ends(101).is_some());

        // A clock that runs ahead does not silence the session.
        book.beat("s", "prompt", 9_000, false);
        is(102);
        assert!(ends(102).is_some());
    }

    #[test]
    fn only_the_own_message_is_taken_back() {
        let book = WhenDoneBook::default();
        book.clock.store(100, Ordering::SeqCst);
        let turn = book.beat("s", "turn_end", 100, false).expect("an end");
        book.turn_over("s", turn, false);
        let over = book.turn("s");
        let mine = book.sending_into("s", false);
        book.not_sent_into("s", mine);
        assert_eq!(book.turn("s"), over);

        // "Send now" into a running turn changes nothing, so it takes nothing
        // back of what the composer sent meanwhile.
        book.beat("s", "prompt", 100, false);
        let mine = book.sending_into("s", false);
        let turn = book.beat("s", "turn_end", 100, false).expect("an end");
        book.turn_over("s", turn, false);
        book.sending_into("s", false);
        let sent = book.turn("s");
        book.not_sent_into("s", mine);
        assert!(matches!(sent, Some(Turn::Sent { .. })));
        assert_eq!(book.turn("s"), sent);
    }

    /// Subagents of omp and Claude report on the end of a turn; shells do not
    /// count.
    #[tokio::test]
    async fn it_waits_for_the_agents_helpers_unless_told_to_go() {
        let rig = rig().await;
        let state = &rig.state;
        let running = serde_json::json!({"background": {"agent": 2}, "background_known": true});
        hears(state, "prompt", serde_json::Value::Null).await;
        let id = arm(state, "go on").await;
        hears(state, "turn_end", running.clone()).await;
        later(state, 600);
        pass(state).await;
        assert_eq!(
            stands(state, &id),
            (WhenDoneState::Armed, Some(WhenDoneWhy::Helpers))
        );
        assert!(send_now(state, &slug(), &id).await.is_ok());
        assert_eq!(rig.sent(), ["go on!"]);

        later(state, 1);
        hears(state, "prompt", serde_json::Value::Null).await;
        arm(state, "and on").await;
        hears(state, "turn_end", running).await;
        later(state, 60);
        // They told the agent what they found, and it went on.
        hears(state, "tool", serde_json::Value::Null).await;
        let shell = serde_json::json!({"background": {"shell": 1}});
        hears(state, "turn_end", shell).await;
        later(state, SETTLE_SECS);
        pass(state).await;
        assert_eq!(rig.sent(), ["go on!", "and on!"]);
    }

    /// He pressed Esc: what he had marked does not go into what he does next.
    #[tokio::test]
    async fn a_turn_that_a_person_stopped_sends_nothing() {
        let rig = rig().await;
        let state = &rig.state;
        hears(state, "prompt", serde_json::Value::Null).await;
        let id = arm(state, "go on").await;
        hears(state, "turn_end", serde_json::json!({"stopped": true})).await;
        later(state, SETTLE_SECS);
        pass(state).await;
        assert!(rig.sent().is_empty());
        assert_eq!(
            stands(state, &id),
            (WhenDoneState::Armed, Some(WhenDoneWhy::YouStopped))
        );

        later(state, 1);
        hears(state, "prompt", serde_json::Value::Null).await;
        hears(state, "turn_end", serde_json::Value::Null).await;
        later(state, SETTLE_SECS);
        pass(state).await;
        assert_eq!(rig.sent(), ["go on!"]);
    }

    /// omp says nothing of a compaction, so no end of a turn follows it.
    #[tokio::test]
    async fn a_command_without_a_turn_does_not_hold_up_the_next() {
        let rig = rig().await;
        let state = &rig.state;
        hears(state, "prompt", serde_json::Value::Null).await;
        arm(state, "/compact").await;
        arm(state, "go on").await;
        hears(state, "turn_end", serde_json::Value::Null).await;
        later(state, SETTLE_SECS);
        pass(state).await;
        later(state, NO_TURN_SECS - 1);
        pass(state).await;
        assert_eq!(rig.sent(), ["/compact!"]);
        later(state, 1);
        pass(state).await;
        assert_eq!(rig.sent(), ["/compact!", "go on!"]);
        // That one starts a turn: only its end counts.
        arm(state, "and on").await;
        later(state, 600);
        pass(state).await;
        assert_eq!(rig.sent().len(), 2);
    }

    /// Half a sentence was typed, and read over for half a minute.
    #[tokio::test]
    async fn a_line_somebody_began_holds_it_however_old() {
        for freed_by in ["enter", "send now"] {
            let rig = rig().await;
            let state = &rig.state;
            let typed = &state.terminals.operator_input;
            let long_ago = || typed.age(TERM, Duration::from_secs(30));
            hears(state, "prompt", serde_json::Value::Null).await;
            let id = arm(state, "go on").await;
            typed.typed(TERM, now_unix(), Typed::Text, false);
            long_ago();
            hears(state, "turn_end", serde_json::Value::Null).await;
            later(state, SETTLE_SECS);
            pass(state).await;
            assert_eq!(
                stands(state, &id),
                (WhenDoneState::Armed, Some(WhenDoneWhy::Unsent))
            );
            // A turn that nobody typed for: a background job woke the agent.
            later(state, 60);
            hears(state, "prompt", serde_json::Value::Null).await;
            hears(state, "turn_end", serde_json::Value::Null).await;
            later(state, SETTLE_SECS);
            pass(state).await;
            assert!(rig.sent().is_empty(), "the line still stands there");
            if freed_by == "enter" {
                typed.typed(TERM, now_unix(), Typed::Enter, false);
                long_ago();
            } else {
                assert!(send_now(state, &slug(), &id).await.is_ok());
            }
            pass(state).await;
            assert_eq!(rig.sent(), ["go on!"], "{freed_by}");
        }
    }

    /// Dispatch wrote its text and waits for a quiet screen to press Enter.
    #[tokio::test]
    async fn it_does_not_go_behind_a_text_of_dispatch() {
        let rig = rig().await;
        let state = &rig.state;
        beat(state, SID, "prompt");
        let id = arm(state, "mine").await;
        let svc = rig.dispatch_holds("theirs").await;
        rig.refuses("enter", "busy");
        assert_eq!(turn_ends_with(state, &svc).await, [SubmitOutcome::Held]);
        later(state, SETTLE_SECS);
        pass(state).await;
        assert_eq!(
            stands(state, &id),
            (WhenDoneState::Armed, Some(WhenDoneWhy::OtherText))
        );
        assert!(matches!(
            send_now(state, &slug(), &id).await,
            Err(NotSent::Waits(Some(WhenDoneWhy::OtherText)))
        ));
        assert_eq!(rig.sent(), ["^U", "theirs!"], "one refused Enter");

        rig.replies.lock().unwrap().clear();
        let done = turn_ends_with(state, &svc).await;
        assert_eq!(done, [SubmitOutcome::Delivered]);
        later(state, SETTLE_SECS);
        pass(state).await;
        assert_eq!(rig.sent(), ["^U", "theirs!!"], "that starts a turn");
        beat(state, SID, "prompt");
        assert!(turn_ends_with(state, &svc).await.is_empty());
        later(state, SETTLE_SECS);
        pass(state).await;
        assert_eq!(rig.sent(), ["^U", "theirs!!", "mine!"]);
    }

    /// "Send now" into a running turn, which ends between the text and its
    /// Enter. Dispatch would clear the line and write its own.
    #[tokio::test]
    async fn dispatch_keeps_away_between_a_text_and_its_enter() {
        let rig = rig().await;
        let state = &rig.state;
        beat(state, SID, "prompt");
        let id = arm(state, "mine").await;
        let svc = rig.dispatch_holds("theirs").await;
        let (there, answer) = rig.parks_a_paste();
        let (owner, item_id) = (state.clone(), id.clone());
        let sending = tokio::spawn(async move { send_now(&owner, &slug(), &item_id).await });
        there.notified().await;
        assert_eq!(turn_ends_with(state, &svc).await, [SubmitOutcome::Held]);
        assert!(svc.tick().await.is_empty());
        answer.notify_one();
        assert!(sending.await.unwrap().is_ok());
        assert_eq!(rig.sent(), ["mine!"]);
        assert!(item(state, &id).done_at.is_some());
        // Its turn is the one dispatch waits for now.
        beat(state, SID, "prompt");
        assert!(svc.tick().await.is_empty());
        assert_eq!(rig.sent(), ["mine!"]);
        let done = turn_ends_with(state, &svc).await;
        assert_eq!(done, [SubmitOutcome::Delivered]);
        assert_eq!(rig.sent(), ["mine!", "^U", "theirs!"]);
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
            ("restarted", WhenDoneWhy::Restarted),
            ("paused", WhenDoneWhy::Paused),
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
                    let (kind, reason) = match event {
                        "restarted" => (PauseKind::EndedSeen, TermEndReason::HostRestart),
                        "paused" => (PauseKind::Pause, TermEndReason::PausedManual),
                        _ => (PauseKind::EndedSeen, TermEndReason::Exited),
                    };
                    let mut row = PauseRow::new(kind, TERM, now_unix());
                    row.reason = Some(reason);
                    pause::append(state, row).await.unwrap();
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

    /// The end is announced before the runner is asked, and the runner may
    /// refuse, since somebody looks at the terminal.
    #[tokio::test]
    async fn a_pause_that_is_refused_does_not_end_it() {
        let rig = rig().await;
        let state = &rig.state;
        beat(state, SID, "prompt");
        let id = arm(state, "go on").await;
        turn_ends(state);
        let pausing = pause::try_busy(state, TERM).expect("nobody else pauses it");
        assert!(ended_claim(state, TERM));
        pass(state).await;
        assert_eq!(
            stands(state, &id),
            (WhenDoneState::Armed, Some(WhenDoneWhy::Unreachable))
        );
        ended_forget(state, TERM);
        drop(pausing);
        pass(state).await;
        assert_eq!(rig.sent(), ["go on!"]);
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
            let then = state.terminals.when_done.now() - ago;
            let list = prompts::apply(&state.paths, &slug(), None, op(text), then)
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
        // Not for the operator's word either: he has to look at that one.
        assert!(matches!(
            send_now(state, &slug(), &second).await,
            Err(NotSent::Waits(Some(WhenDoneWhy::Earlier)))
        ));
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
