//! After a restart of the machine: the terminals come back when the operator
//! presses a button, one after the other, and those that stopped in the middle
//! are told to go on when he presses again.
//!
//! What closed with the machine, how each stood and how far it came is a round in
//! `<state>/term-restart.json` (`kb_core::terminal_pause::restart`), which holds
//! the rules; this module does what they say. The routes are in
//! [`super::restart_api`].
//!
//! - **Nothing by itself.** Only `POST …/restart/reopen` starts anything. With the
//!   operator's switch on, a page he looks at sends it; the daemon never does, not
//!   at a boot and not at a login. "Go on" is never sent without a press.
//! - **How each stood** is read from its transcript once, before anything starts
//!   ([`read_item`]): an agent that is back writes into the same file.
//! - **One at a time** ([`opener`]). `opening` is on the disk before a start, so a
//!   terminal that takes the machine down is not started again by itself. Memory is
//!   looked at before each start, and the next one waits for the last to be ready.
//! - **Once.** An id that is in line or open is passed over, however many pages
//!   ask. [`TEXT`] goes the way of [`super::say`], only into an empty input line,
//!   and that it was sent is on the disk before the first byte.
//! - **No text is kept on the disk.** What a row says is held in memory, scrubbed
//!   ([`Words`]); a daemon that starts in between reads it again, up to the stop.
//!   The session is the note's, seen to run in that terminal, never a client's.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use kb_core::terminal_pause::ledger::{Kind, Phase, Row, TermRecord};
use kb_core::terminal_pause::open::{Boot, Manager, OpenSet};
use kb_core::terminal_pause::policy::Params;
use kb_core::terminal_pause::restart::{
    Began, Doc, Item, TermRestartStep as Step, TermRestartTold as Told, TermRestartWas as Was,
    TermRestartWhy as Why,
};
use kb_core::terminal_pause::restart_words::{judge, until, words, Noted, Words};
use kb_core::terminal_pause::wire::{TermEndReason, TermEndedBy};
use tokio::sync::Notify;

use super::events::emit_row_changed;
use super::look::LaunchLook;
use super::pause::{self, now_unix, ResumeDone, ResumeFail, RunnerFail};
use super::say::{free, say};
use super::wire::{FsTailData, Harness, RunnerRequest};
use super::{open_terms, timers, way};
use crate::dispatch_delivery::START_SETTLE_SECS;
use crate::state::KbHandles;

/// What the daemon writes for "Go on" after a restart. The agent did not see the
/// machine go, so it is told, and told to look before it does anything twice.
pub(crate) const TEXT: &str = "The machine was switched off. Commands and helpers you had running \
    have stopped. Check what was done, start again only what is still needed, and continue where \
    you stopped.";

/// How much of a transcript's end is read.
const TAIL_BYTES: u64 = 2 * 1024 * 1024;
/// Longest one terminal holds up the next.
const READY_WAIT: Duration = Duration::from_secs(20);
/// Between two looks at a terminal that starts, or waits to be told.
const LOOK: Duration = Duration::from_millis(750);
/// Longest an agent is waited for until it takes [`TEXT`].
const TELL_WAIT_SECS: i64 = 90;
/// Between two rounds of housekeeping.
const TICK: Duration = Duration::from_secs(5);
/// A note this much younger than a start, and without it, was written by a daemon
/// that knew the terminal had ended.
const UNSEEN_SECS: i64 = 60;
/// A `start` beat this long after a terminal is back is that of its return.
const RETURN_SECS: i64 = 120;

/// The presses that are being worked through.
#[derive(Debug, Default)]
struct Line {
    /// `(terminal, began by itself)`.
    ids: VecDeque<(String, bool)>,
    /// How many since the line was last empty, and how many are done.
    all: usize,
    done: usize,
    /// He pressed: the first start of this line is his to judge.
    pressed: bool,
}

/// See the module doc.
#[derive(Debug, Default)]
pub(crate) struct RestartBook {
    /// `None`: not read yet.
    doc: Mutex<Option<Doc>>,
    /// Held from the read to the end of the write.
    write: tokio::sync::Mutex<()>,
    line: Mutex<Line>,
    look: Mutex<Option<LaunchLook>>,
    /// The line stopped because memory was short.
    low: Mutex<bool>,
    /// What each row says. An empty one was read and says nothing.
    words: Mutex<HashMap<String, Arc<Words>>>,
    /// One transcript at a time.
    reading: tokio::sync::Mutex<()>,
    /// Since when a terminal waits to be told.
    asked: Mutex<HashMap<String, i64>>,
    /// The terminals whose agent began a turn, not written down yet.
    went_on: Mutex<HashSet<String>>,
    opens: Notify,
    tells: Notify,
    keeps: Notify,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl RestartBook {
    /// The file as this daemon has it.
    pub(crate) fn doc(&self) -> Doc {
        lock(&self.doc).clone().unwrap_or_default()
    }

    #[cfg(test)]
    pub(super) fn set_doc(&self, doc: Doc) {
        *lock(&self.doc) = Some(doc);
    }

    fn with_item<R>(&self, id: &str, f: impl FnOnce(&Item) -> R) -> Option<R> {
        let doc = lock(&self.doc);
        doc.as_ref()?.round.as_ref()?.item(id).map(f)
    }

    /// `(this one, of so many)` while terminals are opened.
    pub(crate) fn run(&self) -> Option<(usize, usize)> {
        let line = lock(&self.line);
        (line.all > 0).then(|| ((line.done + 1).min(line.all), line.all))
    }

    pub(crate) fn is_low(&self) -> bool {
        *lock(&self.low)
    }

    pub(crate) fn words(&self, id: &str) -> Option<Arc<Words>> {
        lock(&self.words).get(id).cloned()
    }

    /// What the terminals list says: another number, and a page reads the round
    /// again. `None`: there is none.
    pub(crate) fn rev(&self) -> Option<u64> {
        let doc = lock(&self.doc);
        let doc = doc.as_ref()?;
        doc.open_round().map(|_| doc.rev)
    }
}

/// Read the file, once. What a daemon before this one had under way is over.
async fn load(state: &Arc<KbHandles>) {
    let book = &state.terminals.restart;
    if lock(&book.doc).is_some() {
        return;
    }
    let paths = Arc::clone(&state.paths);
    let read = move || {
        let mut doc = match Doc::load(&paths) {
            Ok(doc) => doc.unwrap_or_default(),
            Err(e) => {
                tracing::warn!(error = %e, "term-restart.json cannot be read; it is written anew");
                Doc::default()
            }
        };
        let boot = Boot::current().map(|b| b.id).unwrap_or_default();
        // Which of them run is not known yet: the first look marks them.
        doc.settle(&boot, &HashSet::new(), now_unix());
        doc
    };
    let doc = tokio::task::spawn_blocking(read).await.unwrap_or_default();
    lock(&book.doc).get_or_insert(doc);
}

/// Change the file. The answer of `f`, and whether the change is on the disk; it
/// holds in this daemon either way.
async fn change<R>(state: &Arc<KbHandles>, f: impl FnOnce(&mut Doc) -> R) -> (R, bool) {
    let book = &state.terminals.restart;
    let _order = book.write.lock().await;
    load(state).await;
    let before = book.doc();
    let mut doc = before.clone();
    let said = f(&mut doc);
    if doc == before {
        return (said, true);
    }
    doc.rev += 1;
    let now = now_unix();
    let round = doc.round.as_mut();
    let id = round.and_then(|r| {
        r.changed_unix = now;
        r.items.first().map(|i| i.id.clone())
    });
    *lock(&book.doc) = Some(doc.clone());
    let paths = Arc::clone(&state.paths);
    let stored = tokio::task::spawn_blocking(move || doc.store(&paths)).await;
    let stored = matches!(stored, Ok(Ok(())));
    if !stored {
        tracing::warn!("term-restart.json could not be written");
    }
    // The pages read the list again, and it names the new `rev`.
    if let Some(id) = id {
        emit_row_changed(state, &id);
    }
    (said, stored)
}

/// Change one terminal of the round.
async fn change_item(state: &Arc<KbHandles>, id: &str, f: impl FnOnce(&mut Item)) -> bool {
    let set = |doc: &mut Doc| {
        if let Some(item) = doc.round.as_mut().and_then(|r| r.item_mut(id)) {
            f(item);
        }
    };
    change(state, set).await.1
}

/// The terminals that were being opened when the machine went down, so shortly
/// before that the note does not name them: the ledger still says that they run.
/// Their ends, or the one that took the machine down would be nowhere.
pub(super) async fn cut_short(
    state: &Arc<KbHandles>,
    note: &OpenSet,
    boot: &Boot,
    left_out: &HashSet<String>,
    now: i64,
) -> Vec<Row> {
    load(state).await;
    let doc = state.terminals.restart.doc();
    let fold = pause::opened_view(state).await;
    let items = doc.round.iter().flat_map(|r| &r.items);
    let started = items.filter(|i| note.get(&i.id).is_none() && !left_out.contains(&i.id));
    started
        .filter_map(|i| {
            let record = fold.get(&i.id).filter(|r| r.phase == Phase::Live)?;
            let resumed = record.resumed_at.filter(|at| at + UNSEEN_SECS >= note.at)?;
            let mut row = Row::new(Kind::EndedSeen, &i.id, now);
            row.reason = Some(TermEndReason::HostRestart);
            row.by = Some(TermEndedBy::Host);
            // An end counts only after the last resume.
            row.end_at = Some(boot.at_unix.unwrap_or(now).max(resumed + 1));
            Some(row)
        })
        .collect()
}

/// The machine, or the login, took `lost` with it, and `cut`, those of
/// [`cut_short`].
pub(super) async fn begin(
    state: &Arc<KbHandles>,
    note: &OpenSet,
    boot: &Boot,
    manager: Option<&Manager>,
    lost: &[String],
    cut: &[String],
    now: i64,
) {
    let fold = pause::opened_view(state).await;
    let ended = fold.records().filter(|r| closed_with_the_machine(r));
    let ended = ended.map(|r| r.term.clone());
    let still_closed = ended.chain(cut.iter().cloned()).collect();
    let began = Began {
        note,
        boot,
        manager,
        lost,
        still_closed: &still_closed,
        now,
    };
    change(state, |doc| doc.begin(&began)).await;
    let book = &state.terminals.restart;
    *lock(&book.low) = false;
    lock(&book.words).clear();
    book.keeps.notify_one();
}

fn closed_with_the_machine(record: &TermRecord) -> bool {
    let ended = record.ended_wire();
    ended.is_some_and(|e| e.reason == TermEndReason::HostRestart)
}

/// Whether `term` is closed because the machine went, and can come back: what
/// waits for its agent waits on.
pub(super) fn may_come_back(state: &KbHandles, term: &str) -> bool {
    pause::view(state)
        .get(term)
        .is_some_and(closed_with_the_machine)
}

/// Whether `term` has just come back: its `start` beat begins no turn.
pub(crate) fn is_returning(state: &KbHandles, term: &str) -> bool {
    let recent = |i: &Item| {
        i.step == Step::Opening
            || i.back_unix
                .is_some_and(|at| now_unix() - at < RETURN_SECS && i.step == Step::Open)
    };
    let doc = lock(&state.terminals.restart.doc);
    let round = doc.as_ref().and_then(|d| d.round.as_ref());
    round.and_then(|r| r.item(term)).is_some_and(recent)
}

/// Whether the agent in `term` has done nothing since it is back. Its live state
/// says "working" then, as of every session that has only started.
pub(super) fn has_only_returned(state: &KbHandles, term: &str) -> bool {
    let book = &state.terminals.restart;
    let still = |i: &Item| i.step == Step::Open && !i.went_on && i.told.is_none();
    book.with_item(term, still) == Some(true) && !lock(&book.went_on).contains(term)
}

/// A beat of the agent in `term`: one that is at work needs nobody to tell it.
pub(crate) fn heard(state: &KbHandles, term: &str, event: &str, at: i64) {
    if !matches!(event, "prompt" | "tool") {
        return;
    }
    let book = &state.terminals.restart;
    let began = book.with_item(term, |i| {
        // One that was late, from before the stop, is not of this run.
        let since = i.back_unix.map_or(at > i.cut_unix, |back| at >= back);
        let is_here = matches!(i.step, Step::Opening | Step::Open);
        is_here && since && !i.went_on && may_go_on_without_kb(i.told)
    });
    if began == Some(true) {
        lock(&book.went_on).insert(term.to_string());
        book.keeps.notify_one();
    }
}

/// A turn that begins is not kb's doing: nothing was sent, or it is not sure. Then
/// he had a look, or the text was there after all.
fn may_go_on_without_kb(told: Option<Told>) -> bool {
    matches!(told, None | Some(Told::Queued | Told::Unsure))
}

// ------------------------------------------------------------ how it stood

/// The session whose transcript says how `item` stood.
struct Source {
    harness: Harness,
    sid: String,
    cwd: String,
}

/// `None`: its transcript is not one kb reads, or it is not sure that the session
/// ran in this terminal.
fn source(item: &Item, record: Option<&TermRecord>) -> Option<Source> {
    let record = record?;
    let sid = record.session_id.clone()?;
    if !item.bound || item.session.as_ref() != Some(&sid) {
        return None;
    }
    let harness = match record.harness.as_deref() {
        Some("claude") => Harness::Claude,
        Some("omp") => Harness::Omp,
        _ => return None,
    };
    Some(Source {
        harness,
        sid,
        cwd: record.cwd.clone().unwrap_or_default(),
    })
}

/// Learn how `id` stood, and what its row says. `false`: the runner did not
/// answer, so it is asked again.
async fn read_item(state: &Arc<KbHandles>, id: &str) -> bool {
    let book = &state.terminals.restart;
    let _one = book.reading.lock().await;
    let Some(item) = book.with_item(id, Item::clone) else {
        return true;
    };
    if item.judged && book.words(id).is_some() {
        return true;
    }
    let fold = pause::opened_view(state).await;
    let noted = Noted {
        asks: item.asks,
        beside: item.beside,
        stopped_unix: item.stopped_unix,
    };
    let read = match source(&item, fold.get(id)) {
        None => None,
        Some(from) => {
            let req = RunnerRequest::FsTail {
                harness: from.harness,
                session_id: from.sid.clone(),
                cwd: from.cwd.clone(),
                from: None,
                inode: None,
                max_bytes: Some(TAIL_BYTES),
                side: None,
            };
            match pause::run(state, &req).await {
                Ok(data) => serde_json::from_value::<FsTailData>(data)
                    .ok()
                    .map(|tail| (from, tail.lines)),
                Err(RunnerFail::Down) => return false,
                Err(_) => None,
            }
        }
    };
    let (term, cut) = (id.to_string(), item.cut_unix);
    // Parsing and scrubbing two megabytes takes a moment.
    let told = tokio::task::spawn_blocking(move || match read {
        None => (noted.alone(), Words::default()),
        Some((from, lines)) => {
            let harness = from.harness.as_str();
            let lines = until(&lines, cut);
            let said = words(harness, &from.sid, &from.cwd, &term, lines);
            (judge(harness, lines, &noted), said)
        }
    })
    .await;
    let ((was, since), said) = told.unwrap_or_default();
    lock(&book.words).insert(id.to_string(), Arc::new(said));
    // Once: what is in the file after a start says something else.
    let seen = |doc: &mut Doc| {
        let round = doc.round.as_mut();
        if let Some(item) = round.and_then(|r| r.item_mut(id)).filter(|i| !i.judged) {
            item.judged = true;
            item.was = was;
            item.since = since;
        }
    };
    change(state, seen).await;
    true
}

// ------------------------------------------------------------ the presses

/// Open `ids`, or all that are closed, after what is in line already.
pub(super) async fn reopen(
    state: &Arc<KbHandles>,
    ids: Option<&[String]>,
    look: Option<LaunchLook>,
    alone: bool,
) {
    let book = &state.terminals.restart;
    let line_up = |doc: &mut Doc| {
        if alone {
            if !doc.may_begin_alone() {
                return Vec::new();
            }
            // On the disk with the line itself: once for each start of the machine.
            if let Some(round) = doc.open_round_mut() {
                round.auto_done = true;
            }
        }
        doc.line_up(ids)
    };
    let (new, saved) = change(state, line_up).await;
    if new.is_empty() {
        return;
    }
    if !saved {
        close_again(state, &new).await;
        return;
    }
    *lock(&book.low) = false;
    if look.is_some() {
        *lock(&book.look) = look;
    }
    {
        let mut line = lock(&book.line);
        if line.all == 0 {
            line.pressed = !alone;
        }
        line.all += new.len();
        line.ids.extend(new.into_iter().map(|id| (id, alone)));
    }
    book.opens.notify_one();
}

/// These are not opened after all.
async fn close_again(state: &Arc<KbHandles>, ids: &[String]) {
    let close = |doc: &mut Doc| {
        let round = doc.round.as_mut();
        for item in round.into_iter().flat_map(|r| &mut r.items) {
            if ids.contains(&item.id) && item.is_under_way() {
                item.step = Step::Closed;
            }
        }
    };
    change(state, close).await;
}

/// Tell `ids`, or all that stopped in the middle, to go on.
pub(super) async fn go_on(state: &Arc<KbHandles>, ids: Option<&[String]>) {
    let book = &state.terminals.restart;
    let doc = book.doc();
    let all = doc.open_round().into_iter().flat_map(|r| &r.items);
    // Those have an order of their own, and it waits for the end of a limit.
    let held = all.filter(|i| state.terminals.go_on.waits_for(&i.id));
    let held: HashSet<String> = held.map(|i| i.id.clone()).collect();
    let (new, _) = change(state, |doc| doc.line_up_to_go_on(ids, &held)).await;
    if new.is_empty() {
        return;
    }
    *lock(&book.low) = false;
    let now = now_unix();
    lock(&book.asked).extend(new.into_iter().map(|id| (id, now)));
    book.tells.notify_one();
}

/// He is done with it, or does not want it now. What is not open stays closed in
/// its project.
pub(super) async fn put_away(state: &Arc<KbHandles>) {
    drop_line(state).await;
    change(state, |doc| {
        if let Some(round) = doc.open_round_mut() {
            round.closed = true;
            for item in &mut round.items {
                item.told = item.told.filter(|t| *t != Told::Queued);
            }
        }
    })
    .await;
}

pub(super) async fn set_auto(state: &Arc<KbHandles>, on: bool) -> bool {
    change(state, |doc| doc.set_auto(on)).await.1
}

/// Nothing that waits is opened any more.
async fn drop_line(state: &Arc<KbHandles>) {
    let left: Vec<String> = {
        let mut line = lock(&state.terminals.restart.line);
        let left = line.ids.drain(..).map(|(id, _)| id).collect::<Vec<_>>();
        line.all = line.all.saturating_sub(left.len());
        left
    };
    if !left.is_empty() {
        close_again(state, &left).await;
    }
}

/// `POST /api/terms/{id}/resume` opens a terminal without this module. The round
/// hears of it, and how it stood is read before it starts.
pub(crate) async fn before_resume(state: &Arc<KbHandles>, id: &str) {
    let book = &state.terminals.restart;
    let closed = |i: &Item| i.can_open() || i.step == Step::Queued;
    if book.with_item(id, closed) != Some(true) {
        return;
    }
    read_item(state, id).await;
    change_item(state, id, |i| i.step = Step::Opening).await;
}

/// How that went.
pub(crate) async fn after_resume(
    state: &Arc<KbHandles>,
    id: &str,
    how: &Result<ResumeDone, ResumeFail>,
) {
    let book = &state.terminals.restart;
    if book.with_item(id, |i| i.step) != Some(Step::Opening) {
        return;
    }
    match how {
        Ok(_) => change_item(state, id, |i| i.is_back(now_unix())).await,
        // Another press opens it at this moment, and says how it went.
        Err(ResumeFail::InProgress) => true,
        Err(fail) => change_item(state, id, |i| i.did_not_open(why(fail))).await,
    };
}

fn why(fail: &ResumeFail) -> Why {
    match fail {
        ResumeFail::CwdMissing => Why::Folder,
        ResumeFail::Runs(_) | ResumeFail::Unavailable("already_open") => Why::Elsewhere,
        ResumeFail::Unavailable("no_sid" | "sid_unverified" | "record_lost") => Why::Session,
        _ => Why::Other,
    }
}

// ------------------------------------------------------------ the task

/// The task behind the routes. It ends with the shutdown signal.
pub(crate) fn spawn_task(state: Arc<KbHandles>) -> tokio::task::JoinHandle<()> {
    let mut shutdown = state.shutdown.subscribe();
    tokio::spawn(async move {
        load(&state).await;
        // A start that is under way is not cut off here: `opening` is on the disk,
        // and the next daemon looks whether it runs.
        tokio::select! {
            _ = shutdown.wait_for(|&down| down) => {}
            _ = async { tokio::join!(opener(&state), teller(&state), keeper(&state)) } => {}
        }
    })
}

async fn enabled(state: &Arc<KbHandles>) -> bool {
    state.config.read().await.terminal.enabled()
}

/// Opens what is in line, one at a time.
async fn opener(state: &Arc<KbHandles>) {
    let book = &state.terminals.restart;
    loop {
        book.opens.notified().await;
        open_line(state).await;
    }
}

pub(super) async fn open_line(state: &Arc<KbHandles>) {
    let book = &state.terminals.restart;
    loop {
        let next = {
            let mut line = lock(&book.line);
            let next = line.ids.pop_front();
            if next.is_none() {
                *line = Line::default();
            }
            let first = line.done == 0 && line.pressed;
            next.map(|(id, alone)| (id, alone, first))
        };
        let Some((id, alone, first)) = next else {
            // The number beside the button goes.
            change(state, |doc| doc.rev += 1).await;
            return;
        };
        // Taken out of the line meanwhile, or opened from another page.
        if book.with_item(&id, |i| i.step) == Some(Step::Queued) {
            // What he presses first starts, whatever the memory: he said so.
            if !first && is_short(state).await {
                *lock(&book.low) = true;
                close_again(state, std::slice::from_ref(&id)).await;
                drop_line(state).await;
            } else if !open_one(state, &id, alone).await {
                drop_line(state).await;
            }
        }
        lock(&book.line).done += 1;
    }
}

/// Whether the machine is short on memory now. A runner that does not say is no
/// reason to stop.
async fn is_short(state: &Arc<KbHandles>) -> bool {
    let params = Params::from_section(&state.config.read().await.terminal.pause());
    // One from before the last start says nothing of what that start took.
    *lock(&state.terminals.pause.sample) = None;
    let reading = pause::sample_memory(state, now_unix()).await;
    reading.is_ok_and(|m| m.sample().armed(&params))
}

/// `false`: the next one would fare no better.
async fn open_one(state: &Arc<KbHandles>, id: &str, alone: bool) -> bool {
    let book = &state.terminals.restart;
    read_item(state, id).await;
    if !change_item(state, id, |i| i.step = Step::Opening).await {
        // It must be known after a crash which one was being started.
        close_again(state, &[id.to_string()]).await;
        return false;
    }
    let by = if alone {
        TermEndedBy::Policy
    } else {
        TermEndedBy::Operator
    };
    let look = *lock(&book.look);
    let opened = pause::do_resume(state, id, look, by).await;
    tracing::info!(term = %id, alone, ok = opened.is_ok(), "open again after a restart");
    let end = match &opened {
        Ok(_) | Err(ResumeFail::InProgress) => ready(state, id).await,
        Err(fail) => Some(why(fail)),
    };
    change_item(state, id, |i| match end {
        None => i.is_back(now_unix()),
        Some(why) => i.did_not_open(why),
    })
    .await;
    !matches!(opened, Err(ResumeFail::Runner(RunnerFail::Down)))
}

/// Wait until the agent in `id` is there, for a while. `Some`: it ended.
async fn ready(state: &Arc<KbHandles>, id: &str) -> Option<Why> {
    let harness = pause::view(state).get(id).and_then(|r| r.harness.clone());
    let harness = harness.unwrap_or_default();
    let give_up = tokio::time::Instant::now() + READY_WAIT;
    let mut missed = 0;
    loop {
        let now = now_unix();
        if state.live_registry.session_for_term(id, now).is_some() {
            return None;
        }
        // Its own word is not enough: a program can end without one.
        if let Ok(row) = pause::live_runner_row(state, id).await {
            match row {
                Some((item, _)) if item.pane_dead => return Some(Why::Program),
                Some(_) => missed = 0,
                // One look can come too early.
                None if missed > 0 => return Some(Why::Program),
                None => missed += 1,
            }
        }
        if tokio::time::Instant::now() >= give_up {
            return None;
        }
        timers::bind(state, id, &harness, now).await;
        tokio::time::sleep(LOOK).await;
    }
}

/// Tells those that wait for it to go on.
async fn teller(state: &Arc<KbHandles>) {
    let book = &state.terminals.restart;
    loop {
        if lock(&book.asked).is_empty() {
            book.tells.notified().await;
        }
        tell_all(state).await;
        tokio::time::sleep(LOOK).await;
    }
}

pub(super) async fn tell_all(state: &Arc<KbHandles>) {
    let book = &state.terminals.restart;
    let waiting: Vec<(String, i64)> = lock(&book.asked)
        .iter()
        .map(|(id, at)| (id.clone(), *at))
        .collect();
    for (id, since) in waiting {
        let over = match tell_one(state, &id).await {
            Tell::Wait if now_unix() - since < TELL_WAIT_SECS => continue,
            // It asks something first, or somebody types there: he has to look.
            Tell::Wait => Some(Told::Unsure),
            Tell::Over(told) => told,
        };
        // First: a press right after the change puts it in again.
        lock(&book.asked).remove(&id);
        change_item(state, &id, |i| i.told = over).await;
    }
}

enum Tell {
    Wait,
    /// What its row says from now on.
    Over(Option<Told>),
}

async fn tell_one(state: &Arc<KbHandles>, id: &str) -> Tell {
    let book = &state.terminals.restart;
    let waits = book.with_item(id, |i| i.told == Some(Told::Queued) && i.step == Step::Open);
    if waits != Some(true) || !enabled(state).await {
        return Tell::Over(
            book.with_item(id, |i| i.told)
                .flatten()
                .filter(|t| *t != Told::Queued),
        );
    }
    let went_on = || lock(&book.went_on).contains(id);
    if went_on() || state.terminals.go_on.waits_for(id) {
        return Tell::Over(None);
    }
    let now = now_unix();
    let session = pause::view(state)
        .get(id)
        .and_then(|r| r.session_id.clone());
    let Some((row, _, _)) = state.live_registry.session_for_term(id, now) else {
        return Tell::Wait;
    };
    // Its live state does not say that it works: a session that has only started
    // counts as working. A turn that began was heard ([`heard`]).
    let settles = now - row.last_activity_unix < START_SETTLE_SECS;
    let busy = pause::is_busy(state, id) || state.terminals.when_done.sends_to(id);
    if Some(row.session_id) != session || settles || busy || free(state, id).is_err() {
        return Tell::Wait;
    }
    // The tool can ask how to go on before it takes anything. Unknown is no.
    if !matches!(way::prompt_is_empty(state, id).await, Ok(Some(true))) {
        return Tell::Wait;
    }
    if is_short(state).await {
        *lock(&book.low) = true;
        return Tell::Over(None);
    }
    // On the disk first: a daemon that stops here does not say it twice.
    if went_on() || !change_item(state, id, |i| i.told = Some(Told::Sending)).await {
        return Tell::Over(None);
    }
    let how = say(state, id, TEXT).await;
    tracing::info!(term = %id, outcome = ?how, "go on after a restart");
    match how {
        Ok(()) => Tell::Over(Some(Told::Sent)),
        Err(no) if no.left_no_trace() => {
            change_item(state, id, |i| i.told = Some(Told::Queued)).await;
            Tell::Wait
        }
        Err(_) => Tell::Over(Some(Told::Unsure)),
    }
}

/// Reads how they stood, and keeps the round true to what runs.
async fn keeper(state: &Arc<KbHandles>) {
    let book = &state.terminals.restart;
    loop {
        if book.rev().is_some() && enabled(state).await {
            keep(state).await;
        }
        tokio::select! {
            _ = book.keeps.notified() => {}
            _ = tokio::time::sleep(TICK) => {}
        }
    }
}

pub(super) async fn keep(state: &Arc<KbHandles>) {
    let book = &state.terminals.restart;
    let runs = open_terms::running_ids(state);
    let fold = pause::opened_view(state).await;
    let went: HashSet<String> = std::mem::take(&mut *lock(&book.went_on));
    let now = now_unix();
    change(state, |doc| {
        let Some(round) = doc.open_round_mut() else {
            return;
        };
        // Removed by him: it is nowhere any more.
        let gone = |i: &Item| fold.removed_at(&i.id).is_some() && !runs.contains(&i.id);
        round.items.retain(|i| !gone(i));
        for item in &mut round.items {
            let record = fold.get(&item.id);
            let runs = runs.contains(&item.id);
            // Opened from somewhere else, a "Resume" of its own page. Of one whose
            // program ended at once the list may be from before that.
            if item.can_open() && item.why != Some(Why::Program) && runs {
                if !record.is_some_and(TermRecord::is_ended) {
                    item.is_back(now);
                }
            } else if item.step == Step::Open
                && !runs
                && record.is_some_and(|r| r.phase == Phase::Ended)
            {
                item.did_not_open(Why::Ended);
            }
            if went.contains(&item.id) && may_go_on_without_kb(item.told) {
                item.told = None;
                item.went_on = true;
            }
        }
        doc.tidy(now);
    })
    .await;
    let doc = book.doc();
    let all = doc.open_round().into_iter().flat_map(|r| &r.items);
    let unread: Vec<String> = all
        .filter(|i| !i.judged || book.words(&i.id).is_none())
        .map(|i| i.id.clone())
        .collect();
    for id in unread {
        if !read_item(state, &id).await {
            return;
        }
    }
}

/// How many of the round had something running when the machine stopped.
pub(super) fn had_something_running(state: &KbHandles) -> usize {
    let doc = state.terminals.restart.doc();
    let all = doc.open_round().into_iter().flat_map(|r| &r.items);
    all.filter(|i| matches!(i.was, Some(Was::Working | Was::Command)))
        .count()
}
