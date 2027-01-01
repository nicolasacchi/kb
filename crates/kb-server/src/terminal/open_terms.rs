//! Which terminals run, kept for the day the machine restarts.
//!
//! Every list of the runner that reaches the daemon anyway, for a page or for a
//! beat, leaves its rows here ([`note_items`], [`note_list`]). The pause tick
//! calls [`tick`] whatever the pause mode is, and that replaces
//! `<state>/term-open.json` when the set changed
//! (`kb_core::terminal_pause::open`): a few seconds after a terminal started,
//! ended, was renamed or got another session, and otherwise once a minute. A
//! list of its own it asks for only when none came by for ten minutes, or after
//! a restart of the machine.
//!
//! The file is compared once, after the daemon started. Under another boot id,
//! what it names and the runner does not list ended with the machine, and
//! becomes an `ended_seen` row of the pause ledger. The list shows such a row
//! with `ended.reason` `host_restart` and its resume, and a round to open them
//! again begins ([`super::restart`]); nothing starts by itself.
//!
//! A logout does the same under one boot: the user manager of the terminals ends,
//! and all that is left of them are sockets nobody answers on. So before a write
//! the daemon asks the runner for its manager, and another one than the file names
//! counts like another boot, also in a daemon that ran on all the while.
//!
//! It also is what is left of a terminal that ended in any other way. The holder
//! took its tool, its folder and its name with it, and which session ran there
//! only the daemon knew. So a listed terminal that is over stays in the file
//! until the ledger has its end: the list shows what it was ([`fill_over`]), and
//! the ledger's row takes what it lacks from here ([`last_known`]).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use kb_core::terminal_pause::ledger::{Folded, TermRecord};
use kb_core::terminal_pause::open::{lost_rows, Boot, Manager, OpenSet, OpenTerm};
use kb_core::terminal_pause::wire::{TermEndReason, TermEndedBy};

use crate::routes::terms::{parse_term_items, TermItem};
use crate::state::KbHandles;
use crate::terminal::events;
use crate::terminal::groups::{self, Listed};
use crate::terminal::order;
use crate::terminal::pause::{self, RunnerFail, RunnerRowFacts};
use crate::terminal::wire::RunnerRequest;

/// How old the file may be while something runs.
const WRITE_SECS: i64 = 60;
/// How old the newest list may be before the daemon asks for one itself.
const LIST_SECS: i64 = 600;
/// Between two tries: after a restart the runner comes up when it comes up.
const RETRY_SECS: i64 = 15;

/// What the live row of a terminal's session says.
#[derive(Debug, Clone, Default, PartialEq)]
struct Told {
    session: String,
    /// Since when it asks; `Some(None)`: it does not. `None`: not known.
    asks: Option<Option<i64>>,
    beside: Option<bool>,
}

impl Told {
    fn of(state: &KbHandles, id: &str, now: i64) -> Option<Self> {
        let (row, _, _) = state.live_registry.session_for_term(id, now)?;
        let beside = match row.background {
            Some(b) => Some(b.total() > 0),
            // In the middle of a turn, and from a tool that does not count.
            None => row.background_known.then_some(false),
        };
        // A row made from the list after the daemon started has heard nothing.
        let heard = state.terminals.when_done.has_heard(&row.session_id);
        let asks = row
            .blocked
            .then(|| row.blocked_since_unix.unwrap_or(row.last_activity_unix));
        Some(Self {
            session: row.session_id,
            asks: (asks.is_some() || heard).then_some(asks),
            beside,
        })
    }

    /// Put it into `term`; what it does not know stays as the note had it.
    fn fill(self, term: &mut OpenTerm, was: Option<&OpenTerm>) {
        let was = was.filter(|w| w.session_id.as_ref() == Some(&self.session));
        term.asks = self.asks.unwrap_or(was.and_then(|w| w.asks));
        term.beside = self.beside.unwrap_or(was.is_some_and(|w| w.beside));
        term.session_id = Some(self.session);
        term.bound = true;
    }
}

/// Memory in steps of 100 MB: a figure that moves with every look would be a
/// write with every look.
fn in_steps(bytes: u64) -> u64 {
    const STEP: u64 = 100_000_000;
    (bytes + STEP / 2) / STEP * STEP
}

/// One terminal of the newest list whose program runs.
#[derive(Debug, Clone, PartialEq)]
struct Held {
    /// As the runner says it; `session_id` is the one it was started with.
    term: OpenTerm,
    /// Its holder did not answer: only the id is sure.
    silent: bool,
}

#[derive(Debug, Clone)]
struct Seen {
    at: i64,
    running: Vec<Held>,
    /// Listed and over; `true`: its holder went too.
    over: HashMap<String, bool>,
    /// The memory of those that run, in steps. It goes up and down all day, so
    /// it is no change of what runs.
    mem: HashMap<String, u64>,
}

impl Seen {
    /// Every terminal of the list.
    fn ids(&self) -> HashSet<String> {
        let runs = self.running.iter().map(|h| &h.term.id);
        runs.chain(self.over.keys()).cloned().collect()
    }

    /// The terminals that have a holder now, also when their program ended.
    fn there(&self) -> HashSet<String> {
        let held = self.over.iter().filter(|(_, gone)| !**gone);
        let runs = self.running.iter().map(|h| h.term.id.clone());
        runs.chain(held.map(|(id, _)| id.clone())).collect()
    }
}

/// The daemon's memory of what runs.
#[derive(Debug, Default)]
pub(crate) struct OpenState {
    seen: Mutex<Option<Seen>>,
    /// Something changed since the last write: do not wait for the minute.
    changed: AtomicBool,
    /// What the file says.
    note: Mutex<Option<Arc<OpenSet>>>,
    /// Ended on purpose since the last write.
    by_hand: Mutex<HashSet<String>>,
    memo: tokio::sync::Mutex<Memo>,
}

#[derive(Debug, Default)]
struct Memo {
    /// This boot and the time of the first tick.
    began: Option<(Boot, i64)>,
    /// What the file names ended with the machine or the login, and was not
    /// worked through yet.
    restarted: bool,
    /// The runner's, when it last answered.
    manager: Option<Manager>,
    /// After an unanswered question: not before then.
    ping_at: i64,
    ask_at: i64,
    write_at: i64,
    /// After an end the ledger could not take: not before then.
    record_at: i64,
    last_tick: i64,
}

impl Memo {
    /// The clock went back: what was due by the old one is due now, or nothing
    /// would be asked or written until it is that late again.
    fn follow_clock(&mut self, seen: &mut Option<Seen>, now: i64) {
        if now + WRITE_SECS < self.last_tick {
            (self.ping_at, self.ask_at) = (now, now);
            (self.write_at, self.record_at) = (now, now);
            if let Some((_, began)) = self.began.as_mut() {
                *began = now;
            }
            if let Some(seen) = seen {
                seen.at = seen.at.min(now);
            }
        }
        self.last_tick = now;
    }
}

impl OpenState {
    fn seen(&self) -> std::sync::MutexGuard<'_, Option<Seen>> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn note(&self) -> Option<Arc<OpenSet>> {
        self.note.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set_note(&self, set: Option<OpenSet>) {
        *self.note.lock().unwrap_or_else(|e| e.into_inner()) = set.map(Arc::new);
    }

    /// A name, a pin or a session changed: write at the next tick.
    pub(crate) fn note_change(&self) {
        self.changed.store(true, Ordering::Relaxed);
    }

    /// Whether the newest list had a terminal that runs.
    pub(crate) fn any_runs(&self) -> bool {
        self.seen().as_ref().is_some_and(|s| !s.running.is_empty())
    }

    /// The terminal ended.
    pub(crate) fn forget(&self, id: &str) {
        if let Some(seen) = self.seen().as_mut() {
            seen.running.retain(|h| h.term.id != id);
            // Until the next list says whether it is still there at all.
            seen.over.insert(id.to_string(), true);
        }
        self.note_change();
    }

    fn by_hand(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.by_hand.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Somebody ended the terminal: a machine that goes down right after did not
    /// take it, and it does not run any more, whatever the newest list said.
    pub(crate) fn note_end(&self, id: &str) {
        self.by_hand().insert(id.to_string());
        self.forget(id);
    }

    fn keep(&self, seen: Seen) {
        let mut held = self.seen();
        if held.as_ref().is_none_or(|h| h.running != seen.running) {
            self.note_change();
        }
        *held = Some(seen);
    }
}

/// The operator's words on a row; absent and empty are both none.
pub(super) fn label_of(item: &TermItem) -> Option<String> {
    let label = item.extra.get("label")?.as_str()?.trim();
    (!label.is_empty()).then(|| label.to_string())
}

fn is_pinned(item: &TermItem) -> bool {
    item.extra.get("pinned").and_then(|p| p.as_bool()) == Some(true)
}

/// What the ledger keeps of a row's label and pin: an empty label is the
/// known fact "none", so a later resume does not bring an old one back.
/// `None`: this runner does not say.
pub(crate) fn meta_of(item: &TermItem) -> (Option<String>, Option<bool>) {
    let known = item.extra.contains_key("label");
    (
        known.then(|| label_of(item).unwrap_or_default()),
        known.then(|| is_pinned(item)),
    )
}

/// The program ended, or the holder went. One that only does not answer may
/// still run.
pub(super) fn is_over(item: &TermItem, facts: &HashMap<String, RunnerRowFacts>) -> bool {
    let silent = || facts.get(&item.id).is_some_and(|f| f.unresponsive);
    item.pane_dead || (item.stale && !silent())
}

fn seen_in(items: &[TermItem], facts: &HashMap<String, RunnerRowFacts>, now: i64) -> Seen {
    Seen {
        at: now,
        over: items
            .iter()
            .filter(|i| is_over(i, facts))
            .map(|i| (i.id.clone(), i.stale))
            .collect(),
        mem: items
            .iter()
            .filter_map(|i| {
                let held = facts.get(&i.id)?.memory.as_ref()?;
                let bytes = held.anon_bytes? + held.swap_bytes.unwrap_or(0);
                Some((i.id.clone(), in_steps(bytes)))
            })
            .collect(),
        running: items
            .iter()
            .filter(|i| !is_over(i, facts))
            .map(|i| Held {
                silent: i.stale,
                term: OpenTerm {
                    id: i.id.clone(),
                    harness: i.harness.clone(),
                    cwd: i.cwd.clone(),
                    session_id: i.resume_sid.clone(),
                    renderer: i.renderer.clone(),
                    started_unix: i.started_unix,
                    label: label_of(i),
                    pinned: is_pinned(i),
                    ..OpenTerm::default()
                },
            })
            .collect(),
    }
}

/// Keep the rows of a list a page asked for, before anything is merged in.
pub(crate) fn note_items(
    state: &KbHandles,
    items: &[TermItem],
    facts: &HashMap<String, RunnerRowFacts>,
    now: i64,
) {
    state.terminals.pause.open.keep(seen_in(items, facts, now));
    state.terminals.places.note(items);
}

/// [`note_items`] for a raw `list` reply; a malformed one is no list.
pub(crate) fn note_list(state: &KbHandles, data: &serde_json::Value, now: i64) {
    let mut data = data.clone();
    let facts = pause::split_pause_facts(&mut data);
    if let Some(items) = parse_term_items(&data) {
        note_items(state, &items, &facts, now);
    }
}

/// The set to write. `told` is what the verified binding says; an idle session has
/// none for a while after the daemon started, so what the file had, or else the
/// session the terminal was started with, stands in. A program that ended has none
/// either: a machine that goes down ends the agents first, and how they stood is
/// what the note is for.
fn running(
    held: Vec<Held>,
    told: impl Fn(&str) -> Option<Told>,
    before: Option<&OpenSet>,
) -> Vec<OpenTerm> {
    held.into_iter()
        .map(|Held { mut term, silent }| {
            let was = before.and_then(|b| b.get(&term.id));
            match was {
                // A holder that does not answer reports nothing of its own.
                Some(was) if silent => OpenTerm {
                    over: false,
                    over_unix: None,
                    ..was.clone()
                },
                _ => {
                    match (told(&term.id), was) {
                        (Some(told), _) => told.fill(&mut term, was),
                        (None, Some(was)) => {
                            term.session_id = was.session_id.clone().or(term.session_id);
                            term.asks = was.asks;
                            term.beside = was.beside;
                            term.bound = was.bound;
                        }
                        (None, None) => {}
                    }
                    term.mem = was.and_then(|w| w.mem);
                    term
                }
            }
        })
        .collect()
}

/// The terminals of the newest list that run, each with the session known best.
pub(crate) fn running_now(state: &KbHandles) -> Vec<OpenTerm> {
    let open = &state.terminals.pause.open;
    let held = open.seen().as_ref().map(|s| s.running.clone());
    let now = chrono::Utc::now().timestamp();
    let told = |id: &str| Told::of(state, id, now);
    running(held.unwrap_or_default(), told, open.note().as_deref())
}

/// Whether an agent began or ceased to ask, or to have something run beside it,
/// since the last write.
fn stands_otherwise(state: &KbHandles, now: i64) -> bool {
    let Some(note) = state.terminals.pause.open.note() else {
        return false;
    };
    note.terms.iter().filter(|t| !t.over).any(|was| {
        Told::of(state, &was.id, now).is_some_and(|told| {
            let mut term = was.clone();
            told.fill(&mut term, Some(was));
            term != *was
        })
    })
}

/// The ids of [`running_now`].
pub(crate) fn running_ids(state: &KbHandles) -> HashSet<String> {
    let seen = state.terminals.pause.open.seen();
    let running = seen.iter().flat_map(|s| &s.running);
    running.map(|h| h.term.id.clone()).collect()
}

/// Whether the ledger has the end of `id`, or its removal.
fn is_settled(fold: &Folded, id: &str) -> bool {
    fold.get(id).is_some_and(TermRecord::is_ended) || fold.removed_at(id).is_some()
}

/// Of the terminals the file has, those that are over and whose end the ledger
/// does not have yet. They do not run, but nothing else knows what they were.
/// One that went without a reason has the time it went.
fn unsettled(
    before: Option<&OpenSet>,
    over: &HashMap<String, bool>,
    by_hand: &HashSet<String>,
    fold: &Folded,
    now: i64,
) -> Vec<OpenTerm> {
    let gone_since = |t: &OpenTerm| match over.get(&t.id) {
        // Its holder is there, so the program ended by itself in it.
        Some(false) | None => None,
        Some(true) if by_hand.contains(&t.id) => None,
        // Not after now: the clock may have gone back since.
        Some(true) if t.over => t.over_unix.map(|at| at.min(now)),
        Some(true) => Some(now),
    };
    before
        .into_iter()
        .flat_map(|b| &b.terms)
        .filter(|t| over.contains_key(&t.id) && !is_settled(fold, &t.id))
        .map(|t| OpenTerm {
            over: true,
            over_unix: gone_since(t),
            ..t.clone()
        })
        .collect()
}

/// What the file says of `id`: its tool, its folder and the session that ran in
/// it last.
pub(crate) fn last_known(state: &KbHandles, id: &str) -> Option<OpenTerm> {
    state.terminals.pause.open.note()?.get(id).cloned()
}

/// The terminal `session` runs in, as the file and the newest list say it. For a
/// session no beat has bound yet: one that is idle sends none for a while after
/// the daemon started.
pub(crate) fn term_of_session(state: &KbHandles, session: &str) -> Option<String> {
    let open = &state.terminals.pause.open;
    let note = open.note()?;
    let seen = open.seen();
    running_of(&note, seen.as_ref()?, session)
}

fn running_of(note: &OpenSet, seen: &Seen, session: &str) -> Option<String> {
    note.terms
        .iter()
        .filter(|t| !t.over && t.session_id.as_deref() == Some(session))
        .find(|t| seen.running.iter().any(|h| h.term.id == t.id))
        .map(|t| t.id.clone())
}

/// Give the rows of terminals that are over what the file knows of them. The
/// runner lists one without a holder by little more than its id, and the session
/// that ran in one is bound to nothing any more.
pub(crate) fn fill_over(
    state: &KbHandles,
    items: &mut [TermItem],
    facts: &HashMap<String, RunnerRowFacts>,
) {
    let Some(note) = state.terminals.pause.open.note() else {
        return;
    };
    for item in items.iter_mut().filter(|i| is_over(i, facts)) {
        if let Some(term) = note.get(&item.id) {
            fill_from(item, term);
        }
    }
}

fn fill_from(item: &mut TermItem, term: &OpenTerm) {
    let or_known = |said: &mut Option<String>, known: &Option<String>| {
        if said.is_none() {
            said.clone_from(known);
        }
    };
    or_known(&mut item.harness, &term.harness);
    or_known(&mut item.cwd, &term.cwd);
    or_known(&mut item.renderer, &term.renderer);
    item.started_unix = item.started_unix.or(term.started_unix);
    // The one it was started with, unless another was opened in it since.
    if term.session_id.is_some() {
        item.resume_sid.clone_from(&term.session_id);
    }
    if !item.extra.contains_key("label") {
        let extra = &mut item.extra;
        extra.insert("label".to_string(), serde_json::json!(term.label));
        extra.insert("pinned".to_string(), serde_json::json!(term.pinned));
    }
}

/// Whether the newest list names a terminal without a holder whose end the
/// ledger does not have.
pub(crate) fn has_unsettled(state: &KbHandles) -> bool {
    let seen = state.terminals.pause.open.seen();
    let mut gone = seen
        .iter()
        .flat_map(|s| &s.over)
        .filter(|(_, holder_gone)| **holder_gone)
        .map(|(id, _)| id)
        .peekable();
    if gone.peek().is_none() {
        return false;
    }
    let fold = pause::view(state);
    gone.any(|id| !is_settled(&fold, id))
}

/// Record what ended with the machine or the login. `false`: not all of it could
/// be written, and the file still names the rest.
async fn record_lost(
    state: &Arc<KbHandles>,
    before: &OpenSet,
    boot: &Boot,
    manager: Option<&Manager>,
    left_out: &HashSet<String>,
    now: i64,
) -> bool {
    let mut rows = lost_rows(before, boot, manager, left_out, &pause::view(state), now);
    // Before the first row is written: whoever sees one finds the round too.
    let lost: Vec<String> = rows.iter().map(|r| r.term.clone()).collect();
    let short = super::restart::cut_short(state, before, boot, left_out, now).await;
    let cut: Vec<String> = short.iter().map(|r| r.term.clone()).collect();
    super::restart::begin(state, before, boot, manager, &lost, &cut, now).await;
    rows.extend(short);
    let terminals = rows.len();
    for row in rows {
        let id = row.term.clone();
        if let Err(e) = pause::append(state, row).await {
            tracing::warn!(error = %e, "a terminal lost in a restart was not recorded");
            return false;
        }
        // Bound to nothing after a restart; a daemon that ran on still has them.
        events::end_bound_sessions(state, &id, now);
        if events::ended_claim(state, &id) {
            events::emit_ended_with_reason(
                state,
                &id,
                None,
                TermEndReason::HostRestart,
                TermEndedBy::Host,
            );
        }
    }
    if terminals > 0 {
        tracing::info!(
            terminals,
            "the machine restarted or its user logged out: the terminals can be resumed"
        );
    }
    true
}

/// Which user manager the runner is under. `Err`: it did not answer. `Ok(None)`:
/// an older one, or one that is under none.
async fn ask_manager(state: &Arc<KbHandles>) -> Result<Option<Manager>, ()> {
    match pause::run(state, &RunnerRequest::Ping {}).await {
        Ok(data) => Ok(Manager::from_ping(&data)),
        Err(RunnerFail::Refused { .. } | RunnerFail::TooOld) => Ok(None),
        Err(RunnerFail::Down | RunnerFail::BadReply) => Err(()),
    }
}

/// The set to write now. `answered`: the runner spoke in this tick; else the file
/// goes on naming the time and the manager it had.
fn next_set(
    state: &KbHandles,
    memo: &Memo,
    boot: &Boot,
    seen: Seen,
    answered: bool,
    fold: &Folded,
    now: i64,
) -> OpenSet {
    let told = |id: &str| Told::of(state, id, now);
    let open = &state.terminals.pause.open;
    let note = open.note();
    let before = note.as_deref();
    let mut terms = running(seen.running, told, before);
    for term in &mut terms {
        term.mem = seen.mem.get(&term.id).copied().or(term.mem);
    }
    let by_hand = open.by_hand().clone();
    terms.extend(unsettled(before, &seen.over, &by_hand, fold, now));
    let mut set = OpenSet::new(&boot.id, now, terms);
    set.manager = memo.manager.as_ref().map(|m| m.id.clone());
    if let Some(before) = before.filter(|b| !answered && b.boot == boot.id) {
        set.at = before.at;
        set.manager = before.manager.clone();
    }
    set
}

/// Replace the file, and remember what it says. `false`: it says what it said.
async fn store(state: &Arc<KbHandles>, set: OpenSet) -> bool {
    let paths = Arc::clone(&state.paths);
    let stored = tokio::task::spawn_blocking(move || set.store(&paths).map(|()| set)).await;
    match stored {
        Ok(Ok(set)) => {
            state.terminals.pause.open.set_note(Some(set));
            return true;
        }
        // The next minute tries again: what the file says did not change.
        Ok(Err(e)) => tracing::warn!(error = %e, "term-open.json could not be written"),
        Err(e) => tracing::warn!(error = %e, "term-open.json could not be written"),
    }
    false
}

/// See the module's words. The pause tick calls it, and a resume of a terminal
/// whose end nobody has recorded; one at a time.
pub(crate) async fn tick(state: &Arc<KbHandles>, now: i64) {
    let open = &state.terminals.pause.open;
    let mut memo = open.memo.lock().await;
    memo.follow_clock(&mut open.seen(), now);
    let known = memo.began.clone();
    let (boot, began) = match known {
        Some(known) => known,
        None => {
            let paths = Arc::clone(&state.paths);
            let read = move || (Boot::current(), OpenSet::load(&paths));
            // A host without /proc has no boot id, and no terminals either.
            let Ok((Some(boot), before)) = tokio::task::spawn_blocking(read).await else {
                return;
            };
            memo.restarted = before.as_ref().is_some_and(|b| b.boot != boot.id);
            open.set_note(before);
            memo.began = Some((boot.clone(), now));
            (boot, now)
        }
    };
    let mut answered = false;
    // Never a write without the question: a list alone does not tell whose it is.
    // With no list and no file there is nothing to ask about.
    let known = open.note().is_some() || open.seen().is_some();
    if !memo.restarted && stands_otherwise(state, now) {
        open.note_change();
    }
    let write = open.changed.load(Ordering::Relaxed) || now >= memo.write_at;
    let asks = memo.restarted || (known && write);
    if asks {
        if now < memo.ping_at {
            return;
        }
        match ask_manager(state).await {
            Err(()) => memo.ping_at = now + RETRY_SECS,
            Ok(manager) => {
                answered = true;
                memo.manager = manager;
                let note = open.note();
                let ours = |b: &Arc<OpenSet>| b.is_of(&boot, memo.manager.as_ref());
                if !memo.restarted && !note.as_ref().is_none_or(ours) {
                    memo.restarted = true;
                    // A list from before says that they run.
                    *open.seen() = None;
                    memo.ask_at = now;
                }
                let stopped = note.filter(|b| !memo.restarted && b.stopped_unix.is_some());
                if let Some(before) = stopped {
                    // It runs again, and a crash from here on is no orderly stop.
                    let set = OpenSet {
                        stopped_unix: None,
                        ..(*before).clone()
                    };
                    store(state, set).await;
                }
            }
        }
    }
    let last_list = open.seen().as_ref().map(|s| s.at);
    let due =
        (memo.restarted && last_list.is_none()) || now - last_list.unwrap_or(began) >= LIST_SECS;
    if due && now >= memo.ask_at {
        memo.ask_at = now + RETRY_SECS;
        if let Ok(data) = pause::run(state, &RunnerRequest::List {}).await {
            note_list(state, &data, now);
        }
    }
    let Some(seen) = open.seen().clone() else {
        if asks {
            memo.write_at = now + WRITE_SECS;
        }
        return;
    };
    if memo.restarted {
        if now < memo.record_at {
            return;
        }
        let recorded = match open.note() {
            Some(before) => {
                let manager = memo.manager.as_ref();
                // Nor what somebody ended before the note could say so.
                let mut left_out = seen.there();
                left_out.extend(open.by_hand().iter().cloned());
                record_lost(state, &before, &boot, manager, &left_out, now).await
            }
            None => true,
        };
        if !recorded {
            memo.record_at = now + RETRY_SECS;
            return;
        }
        memo.restarted = false;
    } else if !asks {
        return;
    }
    open.changed.store(false, Ordering::Relaxed);
    // A runner that went may be back with the next login, so ask for it sooner.
    memo.write_at = now + if answered { WRITE_SECS } else { RETRY_SECS };
    let fold = pause::view(state);
    let over = |(id, holder_gone): (&String, &bool)| {
        let is = if *holder_gone {
            Listed::HolderGone
        } else {
            Listed::Over
        };
        (id.clone(), is)
    };
    let runs = seen
        .running
        .iter()
        .map(|h| (h.term.id.clone(), Listed::Runs));
    let listed: Vec<_> = runs.chain(seen.over.iter().map(over)).collect();
    crate::session_links::settle(state, seen.at, &listed).await;
    groups::tidy(state, seen.at, listed, &fold).await;
    let by_hand = open.by_hand().clone();
    let (at, ids) = (seen.at, seen.ids());
    let set = next_set(state, &memo, &boot, seen, answered, &fold, now);
    order::settle(state, at, &ids, &set.terms, &fold).await;
    let same = open.note().is_some_and(|before| {
        // The time goes on while one that went may still be the machine's doing.
        let vanished = before.terms.iter().any(|t| t.just_vanished(before.at));
        before.says_the_same(&set) && !(answered && vanished)
    });
    if same || store(state, set).await {
        open.by_hand().retain(|id| !by_hand.contains(id));
    }
}

/// Do now what the next tick would: a request is about a terminal whose end
/// nobody has seen.
pub(crate) async fn catch_up(state: &Arc<KbHandles>) {
    state.terminals.pause.open.note_change();
    tick(state, pause::now_unix()).await;
}

/// The daemon stops in order: say so, with what runs as it was seen last. What
/// ended with the machine and was not worked through yet stays as it is.
pub(crate) async fn stop(state: &Arc<KbHandles>, now: i64) {
    let open = &state.terminals.pause.open;
    let memo = open.memo.lock().await;
    let Some((boot, _)) = memo.began.clone().filter(|_| !memo.restarted) else {
        return;
    };
    let seen = open.seen().clone();
    let set = match seen {
        Some(seen) => next_set(state, &memo, &boot, seen, false, &pause::view(state), now),
        None => match open.note() {
            Some(before) => (*before).clone(),
            None => return,
        },
    };
    let stopped_unix = Some(now);
    store(
        state,
        OpenSet {
            stopped_unix,
            ..set
        },
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(mut data: serde_json::Value) -> Seen {
        let facts = pause::split_pause_facts(&mut data);
        seen_in(&parse_term_items(&data).unwrap(), &facts, 1)
    }

    #[test]
    fn what_runs_is_kept_with_the_session_known_best() {
        let seen = seen(serde_json::json!([
            {"id": "bound", "harness": "omp", "cwd": "/w", "resume_sid": "launch-sid",
             "label": " tests ", "pinned": true},
            {"id": "quiet", "harness": "claude", "cwd": "/w", "resume_sid": "launch-sid"},
            {"id": "fresh", "harness": "codex", "cwd": "/w", "resume_sid": "launch-sid"},
            {"id": "over", "harness": "omp", "pane_dead": true},
            {"id": "gone", "stale": true},
            {"id": "silent", "stale": true, "unresponsive": true},
        ]));
        let mut there: Vec<_> = seen.there().into_iter().collect();
        there.sort();
        assert_eq!(there, ["bound", "fresh", "over", "quiet", "silent"]);
        let before = OpenSet::new(
            "b",
            1,
            vec![
                OpenTerm {
                    id: "quiet".into(),
                    session_id: Some("seen-before".into()),
                    ..OpenTerm::default()
                },
                OpenTerm {
                    id: "silent".into(),
                    harness: Some("omp".into()),
                    ..OpenTerm::default()
                },
            ],
        );
        let verified = || Told {
            session: "verified".to_string(),
            asks: Some(Some(5)),
            beside: None,
        };
        let got = running(
            seen.running,
            |id| (id == "bound").then(verified),
            Some(&before),
        );
        let bound = got.iter().find(|t| t.id == "bound").unwrap();
        assert!(bound.bound && bound.asks == Some(5));
        assert!(!got.iter().any(|t| t.id == "fresh" && t.bound));
        let sid = |id: &str| {
            got.iter()
                .find(|t| t.id == id)
                .unwrap_or_else(|| panic!("{id} is kept"))
                .session_id
                .clone()
        };
        assert_eq!(sid("bound").as_deref(), Some("verified"));
        assert_eq!(sid("quiet").as_deref(), Some("seen-before"));
        assert_eq!(sid("fresh").as_deref(), Some("launch-sid"));
        assert_eq!(got.len(), 4, "a program that ended does not run: {got:?}");
        assert_eq!(got[0].label.as_deref(), Some("tests"));
        assert!(got[0].pinned && !got[1].pinned);
        assert_eq!(
            got[3], before.terms[1],
            "a silent holder keeps what was known"
        );
    }

    /// Every terminal but the running one is over; a list row of one names it by
    /// little more than its id.
    #[test]
    fn a_terminal_that_is_over_is_kept_until_its_end_is_recorded() {
        use kb_core::terminal_pause::ledger::{Kind, Row};
        let seen = seen(serde_json::json!([
            {"id": "runs", "harness": "omp"},
            {"id": "killed", "stale": true},
            {"id": "silent", "stale": true, "unresponsive": true},
            {"id": "exited", "harness": "omp", "pane_dead": true},
        ]));
        let term = |id: &str| OpenTerm {
            id: id.into(),
            harness: Some("omp".into()),
            session_id: Some(format!("sess-{id}")),
            ..OpenTerm::default()
        };
        let over = |id: &str, over_unix: Option<i64>| OpenTerm {
            over: true,
            over_unix,
            ..term(id)
        };
        let all = ["exited", "killed", "removed-by-hand", "runs", "silent"];
        let before = OpenSet::new("b", 1, all.map(term).to_vec());
        let mut fold = Folded::default();
        let nobody = HashSet::new();
        let left = |fold: &Folded| unsettled(Some(&before), &seen.over, &nobody, fold, 4);
        // Only the one whose holder went has no reason yet.
        assert_eq!(left(&fold), [over("exited", None), over("killed", Some(4))]);
        fold.apply(&Row::new(Kind::EndedSeen, "killed", 5));
        assert_eq!(
            left(&fold),
            [over("exited", None)],
            "the ledger has the other"
        );
        // The clock went back since it went.
        let ahead = OpenSet::new("b", 60, vec![over("killed", Some(50))]);
        let left = unsettled(Some(&ahead), &seen.over, &nobody, &Folded::default(), 7);
        assert_eq!(left, [over("killed", Some(7))]);
    }

    #[test]
    fn a_session_is_in_a_terminal_only_while_the_newest_list_has_it_running() {
        let seen = seen(serde_json::json!([
            {"id": "runs", "harness": "omp"},
            {"id": "exited", "harness": "omp", "pane_dead": true},
        ]));
        let term = |id: &str| OpenTerm {
            id: id.into(),
            session_id: Some(format!("sess-{id}")),
            ..OpenTerm::default()
        };
        // `lost` ran before a restart of the machine; no list names it.
        let note = OpenSet::new("b", 1, ["runs", "exited", "lost"].map(term).to_vec());
        let of = |sid: &str| running_of(&note, &seen, sid);
        assert_eq!(of("sess-runs").as_deref(), Some("runs"));
        assert_eq!(of("sess-exited"), None);
        assert_eq!(of("sess-lost"), None);
        assert_eq!(of("another"), None);
    }

    #[test]
    fn a_row_of_a_terminal_that_is_over_says_what_it_was() {
        let mut items = parse_term_items(&serde_json::json!([
            {"id": "killed", "stale": true},
            {"id": "exited", "harness": "omp", "cwd": "/w", "resume_sid": "launched-with",
             "label": null, "pinned": false, "pane_dead": true},
        ]))
        .unwrap();
        let known = OpenTerm {
            harness: Some("claude".into()),
            cwd: Some("/known".into()),
            session_id: Some("ran-last".into()),
            label: Some("tests".into()),
            pinned: true,
            ..OpenTerm::default()
        };
        for item in &mut items {
            fill_from(item, &known);
        }
        let said = |i: &TermItem| (i.harness.clone().unwrap(), i.cwd.clone().unwrap());
        assert_eq!(said(&items[0]), ("claude".into(), "/known".into()));
        assert_eq!(label_of(&items[0]).as_deref(), Some("tests"));
        assert!(is_pinned(&items[0]));
        assert_eq!(said(&items[1]), ("omp".into(), "/w".into()));
        assert_eq!(label_of(&items[1]), None, "the runner says it has none");
        for item in &items {
            assert_eq!(item.resume_sid.as_deref(), Some("ran-last"));
        }
    }

    #[test]
    fn only_another_set_of_terminals_is_a_change() {
        let open = OpenState::default();
        let changed = |open: &OpenState| open.changed.swap(false, Ordering::Relaxed);
        open.keep(seen(serde_json::json!([{"id": "a"}, {"id": "b"}])));
        assert!(changed(&open));
        open.keep(seen(serde_json::json!([{"id": "a"}, {"id": "b"}])));
        assert!(!changed(&open));
        open.forget("a");
        assert!(changed(&open));
        assert_eq!(open.seen().as_ref().unwrap().running.len(), 1);
    }

    #[test]
    fn a_label_that_was_cleared_is_known_as_none() {
        let items = parse_term_items(&serde_json::json!([
            {"id": "a", "label": null, "pinned": false},
            {"id": "b", "label": "x", "pinned": true},
            {"id": "c"},
        ]))
        .unwrap();
        assert_eq!(meta_of(&items[0]), (Some(String::new()), Some(false)));
        assert_eq!(meta_of(&items[1]), (Some("x".to_string()), Some(true)));
        assert_eq!(meta_of(&items[2]), (None, None), "an older runner");
    }

    // ------------------------------------------------ the tick, over a runner

    use crate::terminal::when_done::tests::{rig, Rig};
    use serde_json::{json, Value};

    const A: &str = "aaaa1111";
    const B: &str = "bbbb2222";

    fn runs(id: &str) -> Value {
        json!({"id": id, "harness": "omp", "cwd": "/w", "resume_sid": format!("sess-{id}")})
    }

    /// What is left of one whose user manager went: a socket nobody answers on.
    fn stale(id: &str) -> Value {
        json!({"id": id, "stale": true})
    }

    fn is_under(rig: &Rig, manager: &str) {
        let said = json!({"pong": true, "manager": {"id": manager, "since_unix": 1}});
        rig.answers("ping", &said.to_string());
    }

    /// A page asked for the list.
    fn lists(rig: &Rig, rows: &[Value], now: i64) {
        let rows = json!(rows);
        rig.answers("list", &rows.to_string());
        note_list(&rig.state, &rows, now);
    }

    fn on_disk(rig: &Rig) -> OpenSet {
        OpenSet::load(&rig.state.paths).expect("a note")
    }

    fn ended_with_the_machine(rig: &Rig, id: &str) -> bool {
        let ended = pause::view(&rig.state).get(id).and_then(|r| r.ended_wire());
        ended.is_some_and(|e| e.reason == TermEndReason::HostRestart && e.resume.available)
    }

    /// Two terminals that run, noted at `now`.
    async fn two(now: i64) -> Rig {
        let rig = rig().await;
        assert!(pause::ledger(&rig.state).await.is_some());
        is_under(&rig, "790:5311");
        lists(&rig, &[runs(A), runs(B)], now);
        tick(&rig.state, now).await;
        let note = on_disk(&rig);
        assert_eq!((note.terms.len(), note.at), (2, now));
        assert_eq!(note.manager.as_deref(), Some("790:5311"));
        rig
    }

    /// The daemon is started again; its files stay.
    async fn starts_again(rig: &Rig) {
        let open = &rig.state.terminals.pause.open;
        *open.memo.lock().await = Memo::default();
        *open.seen() = None;
        open.set_note(None);
        open.changed.store(false, Ordering::Relaxed);
    }

    /// The daemon of a server runs on while its user logs out and in again.
    #[tokio::test]
    async fn a_logout_ends_the_terminals_like_a_restart() {
        let t = pause::now_unix();
        let rig = two(t).await;
        is_under(&rig, "912:9120");
        rig.answers(
            "list",
            &json!([stale(A), stale(B), runs("cccc3333")]).to_string(),
        );
        tick(&rig.state, t + 60).await;
        assert!(ended_with_the_machine(&rig, A) && ended_with_the_machine(&rig, B));
        let resume = pause::view(&rig.state).get(A).unwrap().resume();
        assert_eq!(resume.resume_sid.as_deref(), Some("sess-aaaa1111"));
        let note = on_disk(&rig);
        assert_eq!(note.manager.as_deref(), Some("912:9120"));
        let ids: Vec<_> = note.terms.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["cccc3333"], "started since the login");
    }

    #[tokio::test]
    async fn a_restart_of_the_runner_or_an_older_one_ends_nothing() {
        let t = pause::now_unix();
        let rig = two(t).await;
        tick(&rig.state, t + 60).await;
        rig.answers("ping", r#"{"pong":true}"#);
        tick(&rig.state, t + 120).await;
        assert!(pause::view(&rig.state).records().next().is_none());
        assert_eq!(on_disk(&rig).terms.len(), 2);
    }

    /// Between the two logins nobody answers. The note then stands at the last
    /// time somebody did, so what goes in between still went with the login.
    #[tokio::test]
    async fn what_goes_while_the_runner_is_away_is_lost_with_the_login() {
        let t = pause::now_unix();
        let rig = two(t).await;
        rig.is_silent("ping");
        rig.is_silent("list");
        events::emit_ended(&rig.state, A, None);
        tick(&rig.state, t + 3_600).await;
        let note = on_disk(&rig);
        assert_eq!((note.at, note.manager.as_deref()), (t, Some("790:5311")));
        assert_eq!(note.get(A).unwrap().over_unix, Some(t + 3_600));
        // The runner is back: no write before it said whose it is.
        lists(&rig, &[stale(A), stale(B)], t + 3_605);
        tick(&rig.state, t + 3_605).await;
        assert_eq!(on_disk(&rig), note);
        is_under(&rig, "912:9120");
        tick(&rig.state, t + 3_620).await;
        assert!(ended_with_the_machine(&rig, A) && ended_with_the_machine(&rig, B));
    }

    #[tokio::test]
    async fn the_next_login_is_seen_within_seconds_also_when_nobody_looks() {
        let t = pause::now_unix();
        let rig = two(t).await;
        rig.is_silent("ping");
        tick(&rig.state, t + 60).await;
        is_under(&rig, "912:9120");
        rig.answers("list", &json!([stale(A), stale(B)]).to_string());
        tick(&rig.state, t + 60 + RETRY_SECS).await;
        assert!(ended_with_the_machine(&rig, A) && ended_with_the_machine(&rig, B));
    }

    #[tokio::test]
    async fn the_note_says_when_one_vanished_and_goes_on_for_two_minutes() {
        let t = pause::now_unix();
        let rig = two(t).await;
        lists(&rig, &[stale(A), runs(B)], t + 5);
        let mut at = Vec::new();
        for now in [5, 65, 125, 185, 245, 305] {
            tick(&rig.state, t + now).await;
            let note = on_disk(&rig);
            assert_eq!(note.get(A).unwrap().over_unix, Some(t + 5));
            at.push(note.at - t);
        }
        assert_eq!(at, [5, 65, 125, 185, 185, 185], "then it is old news");
    }

    #[tokio::test]
    async fn one_that_somebody_ended_or_that_ended_by_itself_did_not_vanish() {
        use axum::extract::{Path, Query, State};
        use axum::http::{header, HeaderMap, HeaderValue};
        let t = pause::now_unix();
        let rig = two(t).await;
        // Its program exits and the holder stays; later that goes too.
        let mut exited = runs(B);
        exited["pane_dead"] = json!(true);
        lists(&rig, &[runs(A), exited], t + 5);
        tick(&rig.state, t + 5).await;
        lists(&rig, &[runs(A), stale(B)], t + 6);
        // End, pressed on the other.
        let mut headers = HeaderMap::new();
        let origin = HeaderValue::from_str(&rig.state.origin.parent_origin).unwrap();
        headers.insert(header::ORIGIN, origin);
        headers.insert("x-kb-intent", HeaderValue::from_static("terminal"));
        let me = axum::Extension(crate::middleware::Identity {
            user: "u".to_string(),
            source: crate::middleware::IdentitySource::Loopback,
        });
        let state = State(rig.state.clone());
        let (id, params) = (Path(A.to_string()), Query(Default::default()));
        let body = axum::body::Bytes::new();
        let said = crate::routes::terms::kill(state, me, headers, id, params, body).await;
        assert_eq!(said.status().as_u16(), 200);
        // The machine goes down before the next tick.
        stop(&rig.state, t + 7).await;
        let note = on_disk(&rig);
        for id in [A, B] {
            let term = note.get(id).unwrap();
            assert_eq!((term.over, term.over_unix), (true, None), "{id}");
        }
    }

    /// End, and the login is over before the next tick; or End on a row whose
    /// login had ended, before the daemon saw that.
    #[tokio::test]
    async fn one_that_somebody_ended_right_before_the_login_was_over_stays_away() {
        let t = pause::now_unix();
        let rig = two(t).await;
        rig.state.terminals.pause.open.note_end(A);
        is_under(&rig, "912:9120");
        rig.answers("list", &json!([stale(A), stale(B)]).to_string());
        tick(&rig.state, t + 5).await;
        assert!(ended_with_the_machine(&rig, B));
        assert!(!ended_with_the_machine(&rig, A));
        let note = on_disk(&rig);
        assert_eq!(
            note.get(A).map(|a| (a.over, a.over_unix)),
            Some((true, None))
        );
    }

    /// No page looks, so no list says that it went.
    #[tokio::test]
    async fn one_a_dispatch_ended_does_not_go_on_running_in_the_note() {
        use crate::dispatch_delivery::{LiveProbe, TargetProbe};
        let t = pause::now_unix();
        let rig = two(t).await;
        LiveProbe(Arc::clone(&rig.state)).killed(A);
        tick(&rig.state, t + 5).await;
        let note = on_disk(&rig);
        assert_eq!(
            note.get(A).map(|a| (a.over, a.over_unix)),
            Some((true, None))
        );
        assert_eq!(note.get(B).map(|b| b.over), Some(false));
    }

    #[tokio::test]
    async fn an_end_the_disk_did_not_take_is_not_forgotten() {
        let t = pause::now_unix();
        let rig = two(t).await;
        let file = rig.state.paths.term_open_file();
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        rig.state.terminals.pause.open.note_end(A);
        tick(&rig.state, t + 5).await;
        std::fs::remove_dir(&file).unwrap();
        tick(&rig.state, t + 65).await;
        let note = on_disk(&rig);
        assert_eq!(
            note.get(A).map(|a| (a.over, a.over_unix)),
            Some((true, None))
        );
    }

    #[tokio::test]
    async fn a_clock_that_went_back_does_not_hold_up_the_next_question() {
        let t = pause::now_unix();
        let rig = two(t).await;
        is_under(&rig, "912:9120");
        rig.answers("list", &json!([stale(A), stale(B)]).to_string());
        tick(&rig.state, t - 3_600).await;
        assert!(ended_with_the_machine(&rig, A) && ended_with_the_machine(&rig, B));
        assert_eq!(on_disk(&rig).at, t - 3_600);
    }

    #[tokio::test]
    async fn an_orderly_stop_is_noted_and_the_next_daemon_takes_the_word_away() {
        let t = pause::now_unix();
        let rig = two(t).await;
        stop(&rig.state, t + 10).await;
        let note = on_disk(&rig);
        assert_eq!((note.stopped_unix, note.terms.len()), (Some(t + 10), 2));
        starts_again(&rig).await;
        tick(&rig.state, t + 20).await;
        let note = on_disk(&rig);
        assert_eq!((note.stopped_unix, note.terms.len()), (None, 2));
        // Stopped before any list came by: the same terminals.
        stop(&rig.state, t + 30).await;
        assert_eq!(on_disk(&rig).stopped_unix, Some(t + 30));
        // Under another manager it stays until what it lost is on record.
        starts_again(&rig).await;
        is_under(&rig, "912:9120");
        rig.refuses("list", "internal");
        tick(&rig.state, t + 40).await;
        assert_eq!(on_disk(&rig).stopped_unix, Some(t + 30));
        rig.answers("list", "[]");
        tick(&rig.state, t + 60).await;
        assert!(ended_with_the_machine(&rig, A));
    }

    /// The runner comes up when it comes up. Until then the note is all there is.
    #[tokio::test]
    async fn a_full_note_is_never_replaced_before_the_restart_was_worked_through() {
        let t = pause::now_unix();
        let rig = rig().await;
        let term = |id: &str| OpenTerm {
            id: id.to_string(),
            harness: Some("omp".to_string()),
            cwd: Some("/w".to_string()),
            session_id: Some(format!("sess-{id}")),
            ..OpenTerm::default()
        };
        let full = OpenSet::new("another-boot", t - 90, vec![term(A), term(B)]);
        full.store(&rig.state.paths).unwrap();
        rig.is_silent("ping");
        rig.refuses("list", "internal");
        for now in [0, 5, 15, 300] {
            tick(&rig.state, t + now).await;
            assert_eq!(on_disk(&rig), full);
        }
        stop(&rig.state, t + 301).await;
        assert_eq!(on_disk(&rig), full);
        rig.answers("list", "[]");
        tick(&rig.state, t + 320).await;
        assert!(ended_with_the_machine(&rig, A) && ended_with_the_machine(&rig, B));
        assert!(on_disk(&rig).terms.is_empty());
    }
}
