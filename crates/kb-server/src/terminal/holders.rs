//! Which running program holds a session: where the session is shown to run, and
//! whether a start of it would be a second copy.
//!
//! The beats of a session say where it was the last time it spoke. A session
//! that has been silent for a night, or that spoke last before kb restarted, still
//! runs, and two programs on one session write over each other. So the runner is
//! asked what is there now (`session_holders`), and its answer decides, whatever the
//! age of the row and wherever the row comes from:
//!
//! * the **place** of a row ([`place_of`]), read with one answer that every page
//!   shares for [`REUSE`]. A beat newer than the answer decides instead;
//! * a **start** ([`second_copy`]), asked anew each time, before every start
//!   with the id of a session. Only the explicit "Go on here anyway" passes it;
//! * **another way** of a conversation and a step back, which open a copy that kb
//!   made for them, so nobody can hold it yet: a copy that a program outside has
//!   is not taken ([`held_outside`]), and of two starts of one copy the second is
//!   refused ([`just_started`]);
//! * the **return** to the earlier way, in the terminal that left it
//!   ([`held_by_another`]).
//!
//! No answer (an older runner, one that is down, a harness it cannot see) leaves
//! what the beats say, and they count only while the session is not silent for
//! hours. "Cannot tell" is never read as "nobody".
//!
//! Nothing here stops a program. No pid and no list of sessions goes to a page, a
//! log or a file, and the place is shown, never ranked. What the same answer says
//! of a program that waits is read by [`super::after_start`].

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::StatusCode;
use axum::response::Response;
use kb_core::sessions::live::{Holder, LiveState, RunPlace};

use crate::live_registry::{LiveRow, CLAIM_MEMORY_SECS};
use crate::routes::terms::no_store;
use crate::state::KbHandles;
use crate::terminal::gate::Problem;
use crate::terminal::pause::{self, RunnerFail};
use crate::terminal::wire::{
    HolderPlace, RunnerRequest, SessionHolder, SessionHolders, UnclearHolder,
};

/// How long the pages share one answer, and the least time between two asks
/// after one that failed.
const REUSE: Duration = Duration::from_secs(5);
/// How long the last good answer still counts while the runner gives no new one.
const KEEP: Duration = Duration::from_secs(60);
/// How long a runner that does not know the question is not asked again.
const OLD_RUNNER: Duration = Duration::from_secs(60);
/// The most a page waits for an answer.
const PAGE_WAIT: Duration = Duration::from_secs(3);
/// The most a start waits for an answer.
const START_WAIT: Duration = Duration::from_secs(5);
/// How long a program that said its end may still be seen.
const LEAVING_SECS: i64 = 5;
/// How long a start stands for the program it started: until then the program
/// may not have written down which session it holds.
const STARTING: Duration = Duration::from_secs(120);

/// Problem type of a start refused because the session runs already (HTTP 409).
/// The page keys on this type and shows the sentence as it is.
pub(crate) const ERR_SESSION_RUNNING: &str = "urn:kb:errors:session-running";

/// A program holds the session, and where that program is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Held {
    /// In none of kb's terminals.
    Outside,
    /// In one of them.
    Inside,
    /// It runs, and the runner cannot tell where.
    Somewhere,
}

impl Held {
    fn from_wire(place: HolderPlace) -> Self {
        match place {
            HolderPlace::Outside => Held::Outside,
            HolderPlace::Inside => Held::Inside,
            HolderPlace::Unknown => Held::Somewhere,
        }
    }

    fn place(self) -> Option<RunPlace> {
        match self {
            Held::Outside => Some(RunPlace::Outside),
            Held::Inside => Some(RunPlace::Inside),
            Held::Somewhere => None,
        }
    }

    /// The closed `reason` word of the refusal.
    fn word(self) -> &'static str {
        match self {
            Held::Outside => "outside",
            Held::Inside => "inside",
            Held::Somewhere => "unknown",
        }
    }

    /// What the person reads when the start is refused.
    pub(crate) fn sentence(self) -> &'static str {
        match self {
            Held::Outside => "It still runs outside kb. End it there first.",
            Held::Inside => "It still runs in one of your terminals. End it there first.",
            Held::Somewhere => "It still runs on this machine. End it there first.",
        }
    }
}

/// What one answer says about one session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Word {
    Held(Held),
    Nobody,
    /// The runner looked and cannot say, or does not know this harness.
    NotKnown,
}

/// One answer of the runner and the second it was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Look {
    at: i64,
    data: SessionHolders,
}

impl Look {
    #[cfg(test)]
    pub(crate) fn of(at: i64, data: SessionHolders) -> Self {
        Look { at, data }
    }

    /// The second it was asked for.
    pub(crate) fn at(&self) -> i64 {
        self.at
    }

    pub(crate) fn holders(&self) -> &[SessionHolder] {
        &self.data.holders
    }

    pub(crate) fn unclear(&self) -> &[UnclearHolder] {
        &self.data.unclear
    }

    /// Nothing of `harness` could be looked at.
    pub(crate) fn unread(&self, harness: &str) -> bool {
        self.data.unread.iter().any(|h| h == harness)
    }

    /// No program holds `sid`, for certain.
    pub(crate) fn nobody(&self, harness: &str, sid: &str) -> bool {
        self.word(harness, sid) == Word::Nobody
    }

    fn word(&self, harness: &str, sid: &str) -> Word {
        let certain = self.data.holders.iter();
        let certain = certain.filter(|h| h.harness == harness && h.session_id == sid);
        let mut places: Vec<HolderPlace> = certain.map(|h| h.place).collect();
        if places.is_empty() {
            let unclear = self.data.unclear.iter().filter(|u| u.harness == harness);
            let unclear = unclear.filter(|u| u.may_hold.iter().any(|s| s == sid));
            places = unclear.map(|u| u.place).collect();
        }
        // Two programs on one session: the one outside kb is the one to end.
        let first = places.into_iter().min_by_key(|place| match place {
            HolderPlace::Outside => 0,
            HolderPlace::Inside => 1,
            HolderPlace::Unknown => 2,
        });
        if let Some(place) = first {
            return Word::Held(Held::from_wire(place));
        }
        let any = |u: &UnclearHolder| u.harness == harness && u.may_hold.is_empty();
        if !matches!(harness, "claude" | "omp")
            || self.data.unread.iter().any(|h| h == harness)
            || self.data.unclear.iter().any(any)
        {
            return Word::NotKnown;
        }
        Word::Nobody
    }

    /// Where `sid` is held, for a row that no beat has made (a capture).
    pub(crate) fn place(&self, harness: &str, sid: &str) -> Option<RunPlace> {
        match self.word(harness, sid) {
            Word::Held(held) => held.place(),
            Word::Nobody | Word::NotKnown => None,
        }
    }

    /// Where a program holds `sid` that is certainly not the one of a terminal
    /// which may have had the session before: that one shows up here as unclear.
    fn by_another(&self, harness: &str, sid: &str) -> Option<HolderPlace> {
        let certain = self.data.holders.iter();
        let mut certain = certain.filter(|h| h.harness == harness && h.session_id == sid);
        let mut unclear = self.data.unclear.iter().filter(|u| {
            let may = u.may_hold.iter().any(|s| s == sid);
            may && u.harness == harness && u.place == HolderPlace::Outside
        });
        let certain = certain.next().map(|h| h.place);
        certain.or_else(|| unclear.next().map(|u| u.place))
    }

    /// The sessions a program in none of kb's terminals has, or may have.
    fn outside_ids(&self) -> impl Iterator<Item = &String> {
        let away = |place: HolderPlace| place != HolderPlace::Inside;
        let certain = self.data.holders.iter().filter(move |h| away(h.place));
        let unclear = self.data.unclear.iter().filter(move |u| away(u.place));
        let certain = certain.map(|h| &h.session_id);
        certain.chain(unclear.flat_map(|u| &u.may_hold))
    }

    /// The sessions a program is certain to hold. A page can show them although
    /// no beat has come since kb started.
    pub(crate) fn held_ids(&self) -> HashSet<String> {
        let ids = self.data.holders.iter().map(|h| h.session_id.clone());
        ids.collect()
    }
}

#[derive(Debug, Default)]
struct Last {
    look: Option<(Arc<Look>, Instant)>,
    asked: Option<Instant>,
    old_runner: bool,
}

/// The shared answer and the starts of a moment ago. On
/// [`TerminalState`](super::TerminalState).
#[derive(Debug, Default)]
pub(crate) struct HoldersState {
    /// One page asks, the others wait for its answer.
    one: tokio::sync::Mutex<()>,
    last: Mutex<Last>,
    /// The harness and the session a start was for -> that start.
    started: Mutex<HashMap<(String, String), Started>>,
}

/// A start of a moment ago.
#[derive(Debug, Clone)]
struct Started {
    term: String,
    at: Instant,
    at_unix: i64,
}

impl HoldersState {
    fn last(&self) -> std::sync::MutexGuard<'_, Last> {
        self.last.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn started(&self) -> std::sync::MutexGuard<'_, HashMap<(String, String), Started>> {
        self.started.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `Some` when no ask is due: what counts now.
    fn settled(&self) -> Option<Option<Arc<Look>>> {
        let last = self.last();
        let wait = if last.old_runner { OLD_RUNNER } else { REUSE };
        let due = last.asked.is_none_or(|at| at.elapsed() >= wait);
        (!due).then(|| last.kept())
    }
}

impl Last {
    fn kept(&self) -> Option<Arc<Look>> {
        let (look, got) = self.look.as_ref()?;
        (got.elapsed() < KEEP).then(|| Arc::clone(look))
    }
}

/// Ask the runner now and keep its answer for the pages.
async fn ask(state: &Arc<KbHandles>, wait: Duration) -> Option<Arc<Look>> {
    let at = pause::now_unix();
    let mut shutdown = state.shutdown.subscribe();
    let answer = tokio::select! {
        r = tokio::time::timeout(wait, pause::run(state, &RunnerRequest::SessionHolders {})) => r,
        _ = shutdown.wait_for(|&d| d) => return None,
    };
    let answer = answer.unwrap_or(Err(RunnerFail::Down)).and_then(|data| {
        serde_json::from_value::<SessionHolders>(data).map_err(|_| RunnerFail::BadReply)
    });
    let mut last = state.terminals.holders.last();
    last.asked = Some(Instant::now());
    last.old_runner = answer == Err(RunnerFail::TooOld);
    match answer {
        Ok(data) => {
            let look = Arc::new(Look { at, data });
            last.look = Some((Arc::clone(&look), Instant::now()));
            Some(look)
        }
        Err(why) => {
            tracing::debug!(?why, "the runner did not say who holds a session");
            if last.old_runner {
                last.look = None;
            }
            None
        }
    }
}

/// The answer the pages share, at most [`REUSE`] old while the runner answers.
/// `None`: no answer, or no terminals in this kb.
pub(crate) async fn recent(state: &Arc<KbHandles>) -> Option<Arc<Look>> {
    if !state.config.read().await.terminal.enabled() {
        return None;
    }
    let holders = &state.terminals.holders;
    if let Some(look) = holders.settled() {
        return look;
    }
    let _one = holders.one.lock().await;
    if let Some(look) = holders.settled() {
        return look;
    }
    let look = ask(state, PAGE_WAIT).await;
    look.or_else(|| holders.last().kept())
}

/// Whether the runner that answered last is from before this question.
pub(crate) fn too_old(state: &KbHandles) -> bool {
    state.terminals.holders.last().old_runner
}

/// Whether a session in `state` has been heard of lately enough for its beats to
/// say where it runs.
fn heard_lately(state: LiveState) -> bool {
    matches!(
        state,
        LiveState::Working | LiveState::Stalled | LiveState::Waiting
    )
}

/// The runner answers for its own machine: `row` is of another one when kb
/// knows the machine of its terminals and the row names a different one.
pub(crate) fn of_another_machine(row: &LiveRow, ours: &HashSet<String>) -> bool {
    let host = row.host.as_ref();
    !ours.is_empty() && host.is_some_and(|h| !ours.contains(h))
}

/// Where the session of `row` runs. `bound` and `live` are as in
/// [`LiveRow::place`]; `ours` is
/// [`LiveRegistry::terminal_hosts`](crate::live_registry::LiveRegistry::terminal_hosts).
pub(crate) fn place_of(
    row: &LiveRow,
    bound: bool,
    live: LiveState,
    now: i64,
    look: Option<&Look>,
    ours: &HashSet<String>,
) -> Option<RunPlace> {
    let said = row.place(bound, live, now);
    if said == Some(RunPlace::Terminal) {
        return said;
    }
    let beats = said.filter(|_| heard_lately(live));
    let Some(look) = look else {
        return beats;
    };
    let mut told = row.last_activity_unix.min(row.touched_unix);
    if row.holder == Holder::Ended {
        told += LEAVING_SECS;
    }
    if look.at <= told {
        return beats;
    }
    match look.word(&row.harness, &row.session_id) {
        Word::Held(Held::Inside) if bound => Some(RunPlace::Terminal),
        // It has just started and its beat names a terminal that kb could not
        // check yet: whether it is a helper there is not known.
        Word::Held(Held::Inside) if claims_lately(row, now) => None,
        Word::Held(held) => held.place(),
        Word::Nobody if !of_another_machine(row, ours) => None,
        Word::Nobody | Word::NotKnown => beats,
    }
}

fn claims_lately(row: &LiveRow, now: i64) -> bool {
    let since = row.claimed_since_unix;
    since.is_some_and(|since| now - since < CLAIM_MEMORY_SECS)
}

/// Whether the session of `row` is still the program of the terminal it is bound
/// to, although it has been silent for so long that its binding does not count
/// any more: the runner sees it in one of the terminals.
pub(crate) fn keeps_terminal(state: &KbHandles, row: &LiveRow, look: Option<&Look>) -> bool {
    let place = look.and_then(|l| l.place(&row.harness, &row.session_id));
    place == Some(RunPlace::Inside)
        && state
            .live_registry
            .bound_term_ignoring_silence(&row.session_id)
            .is_some()
}

/// The sessions that run and are in none of kb's terminals: a terminal that
/// ended is not offered to go on with one of them.
pub(crate) fn running_outside(state: &KbHandles, look: Option<&Look>, now: i64) -> HashSet<String> {
    let ours = state.live_registry.terminal_hosts();
    let mut out = HashSet::new();
    let mut known = HashSet::new();
    for (row, live, _) in state.live_registry.snapshot(now) {
        if place_of(&row, false, live, now, look, &ours) == Some(RunPlace::Outside) {
            out.insert(row.session_id.clone());
        }
        known.insert(row.session_id);
    }
    let Some(look) = look else {
        return out;
    };
    for h in &look.data.holders {
        let place = look.place(&h.harness, &h.session_id);
        if place == Some(RunPlace::Outside) && !known.contains(&h.session_id) {
            out.insert(h.session_id.clone());
        }
    }
    out
}

/// Whether a start of `sid` with `harness` would put a second program on the
/// session, and where the first one is. `except`: the terminal the start is for,
/// whose own binding does not count. Always asks the runner anew.
pub(crate) async fn second_copy(
    state: &Arc<KbHandles>,
    harness: &str,
    sid: &str,
    except: Option<&str>,
) -> Option<Held> {
    let now = pause::now_unix();
    let rows = state.live_registry.snapshot(now);
    let row_of = |id: &str| rows.iter().map(|(r, ..)| r).find(|r| r.session_id == id);
    let (ids, saved_by) = ids_of(state, sid).await;
    let by = row_of(sid).map(|r| r.harness.clone()).or(saved_by);
    if by.is_some_and(|by| by != harness) {
        // Another tool goes on from it: that is a session of its own.
        return None;
    }
    for id in &ids {
        if starting(state, harness, id, except).await {
            return Some(Held::Inside);
        }
    }
    let look = ask(state, START_WAIT).await;
    let ours = state.live_registry.terminal_hosts();
    let mut beats: Vec<&String> = Vec::new();
    for id in &ids {
        let away = row_of(id).is_some_and(|r| of_another_machine(r, &ours));
        match look.as_ref().map(|l| l.word(harness, id)) {
            Some(Word::Held(held)) => return Some(held),
            Some(Word::Nobody) if !away => {}
            _ => beats.push(id),
        }
    }
    let outside = state.live_registry.running_outside(now);
    for id in beats {
        // However silent: whether that terminal still runs is asked.
        match state.live_registry.bound_term_ignoring_silence(id) {
            Some(term) if Some(term.as_str()) != except => {
                if runs(state, &term).await {
                    return Some(Held::Inside);
                }
            }
            Some(_) => {}
            None if outside.contains(id) => return Some(Held::Outside),
            None => {}
        }
    }
    None
}

/// Whether a program was started on `sid` a moment ago: for a start that opens a
/// copy made for it, which nobody else can have had.
pub(crate) async fn just_started(state: &Arc<KbHandles>, harness: &str, sid: &str) -> Option<Held> {
    let there = starting(state, harness, sid, None).await;
    there.then_some(Held::Inside)
}

/// The sessions that a program outside of kb's terminals has or may have: no copy
/// is opened under one of these ids.
pub(crate) async fn held_outside(state: &Arc<KbHandles>) -> HashSet<String> {
    let look = ask(state, START_WAIT).await;
    let mut ids = state.live_registry.running_outside(pause::now_unix());
    ids.extend(look.iter().flat_map(|l| l.outside_ids().cloned()));
    ids
}

/// Whether another program holds `sid`, which the program of `term` is to open in
/// place of the session it has since `since`. That program may have had `sid`
/// before, so what is not clear about it says nothing, and a beat of `sid` counts
/// only when it came since. Always asks the runner anew.
pub(crate) async fn held_by_another(
    state: &Arc<KbHandles>,
    harness: &str,
    sid: &str,
    term: &str,
    since: i64,
) -> Option<Held> {
    if starting(state, harness, sid, Some(term)).await {
        return Some(Held::Inside);
    }
    let look = ask(state, START_WAIT).await;
    if let Some(place) = look.as_ref().and_then(|l| l.by_another(harness, sid)) {
        return Some(Held::from_wire(place));
    }
    let nobody = look.is_some_and(|l| l.word(harness, sid) == Word::Nobody);
    let now = pause::now_unix();
    let ours = state.live_registry.terminal_hosts();
    let rows = state.live_registry.snapshot(now);
    let row = rows.iter().map(|(r, ..)| r).find(|r| r.session_id == sid)?;
    let counts = row.last_activity_unix > since && (!nobody || of_another_machine(row, &ours));
    let outside = counts && state.live_registry.running_outside(now).contains(sid);
    outside.then_some(Held::Outside)
}

/// `sid` and the session it is a part of (a long one is saved in parts), and the
/// harness that saved it.
async fn ids_of(state: &Arc<KbHandles>, sid: &str) -> (Vec<String>, Option<String>) {
    let mut ids = vec![sid.to_string()];
    for (kb, ctx) in state.session_kbs() {
        match ctx.storage.sessions_get_many(vec![sid.to_string()]).await {
            Ok(rows) => {
                if let Some(row) = rows.into_iter().next() {
                    ids.extend(row.segment_of);
                    return (ids, Some(row.harness));
                }
            }
            Err(e) => tracing::warn!(kb = %kb, error = %e, "session lookup before a start failed"),
        }
    }
    (ids, None)
}

/// Whether terminal `term` still runs. No answer counts as yes.
async fn runs(state: &Arc<KbHandles>, term: &str) -> bool {
    match pause::live_runner_row(state, term).await {
        Ok(row) => row.is_some_and(|(item, _)| !item.pane_dead),
        Err(_) => true,
    }
}

/// Note that `harness` was started on `sid` in terminal `term`.
pub(crate) fn note_start(state: &KbHandles, harness: &str, sid: &str, term: &str) {
    let mut started = state.terminals.holders.started();
    started.retain(|_, s| s.at.elapsed() < STARTING);
    let start = Started {
        term: term.to_string(),
        at: Instant::now(),
        at_unix: pause::now_unix(),
    };
    started.insert((harness.to_string(), sid.to_string()), start);
}

/// Whether `harness` was started on `sid` a moment ago in a terminal that still
/// runs, and has not said since that it left that session. Or the program of a
/// terminal is being told to open it (going back, returning).
async fn starting(state: &Arc<KbHandles>, harness: &str, sid: &str, except: Option<&str>) -> bool {
    if let Some(term) = super::way::opens_in(state, sid, except) {
        if runs(state, &term).await {
            return true;
        }
    }
    let key = (harness.to_string(), sid.to_string());
    let noted = state.terminals.holders.started().get(&key).cloned();
    let Some(start) = noted.filter(|s| s.at.elapsed() < STARTING) else {
        return false;
    };
    if Some(start.term.as_str()) == except {
        return false;
    }
    let reg = &state.live_registry;
    let now = pause::now_unix();
    // The program there is on another session: it made a copy, or went on.
    let bound = reg.session_for_term(&start.term, now);
    if bound.is_some_and(|(row, ..)| row.session_id != sid) {
        return false;
    }
    let over = |r: &LiveRow| {
        r.session_id == sid && r.holder == Holder::Ended && r.touched_unix > start.at_unix
    };
    if reg.snapshot(now).iter().any(|(row, ..)| over(row)) {
        return false;
    }
    runs(state, &start.term).await
}

/// The typed 409 for a start that would be a second copy.
pub(crate) fn refusal(held: Held) -> Response<Body> {
    no_store(Problem::response_with_reason(
        ERR_SESSION_RUNNING,
        StatusCode::CONFLICT,
        "Session Running",
        held.sentence().to_string(),
        held.word(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NIGHT: i64 = 9 * 3600;
    const TWO_DAYS: i64 = 48 * 3600;

    fn look(at: i64, data: serde_json::Value) -> Look {
        Look {
            at,
            data: serde_json::from_value(data).unwrap(),
        }
    }

    fn held(at: i64, harness: &str, sid: &str, place: &str) -> Look {
        let holder = serde_json::json!({
            "harness": harness, "session_id": sid, "pid": 7, "started_unix": 1, "place": place,
        });
        look(at, serde_json::json!({ "holders": [holder] }))
    }

    fn nobody(at: i64) -> Look {
        look(at, serde_json::json!({ "holders": [] }))
    }

    #[test]
    fn a_session_is_nobodys_only_when_nothing_covers_it() {
        let l = look(
            10,
            serde_json::json!({
                "holders": [
                    {"harness": "omp", "session_id": "a", "pid": 1, "place": "inside"},
                    {"harness": "omp", "session_id": "a", "pid": 2, "place": "outside"},
                ],
                "unclear": [
                    {"harness": "omp", "pid": 3, "place": "unknown", "may_hold": ["b"]},
                    {"harness": "claude", "pid": 4, "place": "outside", "may_hold": []},
                ],
            }),
        );
        assert_eq!(l.word("omp", "a"), Word::Held(Held::Outside));
        assert_eq!(l.word("omp", "b"), Word::Held(Held::Somewhere));
        assert_eq!(l.word("omp", "c"), Word::Nobody);
        // The id is of one harness: another one's program does not hold it.
        assert_eq!(l.word("claude", "a"), Word::NotKnown);
        assert_eq!(l.word("codex", "a"), Word::NotKnown);
        let unread = look(10, serde_json::json!({"holders": [], "unread": ["omp"]}));
        assert_eq!(unread.word("omp", "c"), Word::NotKnown);
        assert_eq!(unread.word("claude", "c"), Word::Nobody);
    }

    #[test]
    fn the_program_that_left_a_session_is_not_another_one_on_it() {
        let l = look(
            10,
            serde_json::json!({
                "holders": [
                    {"harness": "omp", "session_id": "a", "pid": 1, "place": "outside"},
                    {"harness": "omp", "session_id": "b", "pid": 2, "place": "inside"},
                ],
                "unclear": [
                    {"harness": "omp", "pid": 3, "place": "inside", "may_hold": ["c"]},
                    {"harness": "omp", "pid": 4, "place": "outside", "may_hold": ["d"]},
                    {"harness": "omp", "pid": 5, "place": "outside", "may_hold": []},
                ],
            }),
        );
        assert_eq!(l.by_another("omp", "a"), Some(HolderPlace::Outside));
        assert_eq!(l.by_another("omp", "b"), Some(HolderPlace::Inside));
        assert_eq!(l.by_another("omp", "c"), None);
        assert_eq!(l.by_another("omp", "d"), Some(HolderPlace::Outside));
        assert_eq!(l.by_another("omp", "e"), None);
        let outside: Vec<&String> = l.outside_ids().collect();
        assert_eq!(outside, ["a", "d"]);
    }

    /// A row that was last heard of at 1000, and what a list read `age` later
    /// says of it.
    fn place_after(harness: &str, age: i64, look: Option<&Look>) -> Option<RunPlace> {
        let reg = crate::live_registry::LiveRegistry::default();
        let mut row = crate::live_registry::tests::row("s", Holder::Human, 1_000, 1_000);
        row.harness = harness.to_string();
        reg.record_beat(row, 1_000);
        let now = 1_000 + age;
        let (row, live, _) = reg.snapshot(now).remove(0);
        place_of(&row, false, live, now, look, &HashSet::new())
    }

    #[test]
    fn a_silent_session_is_outside_for_as_long_as_it_runs() {
        for harness in ["claude", "omp"] {
            for age in [600, NIGHT, TWO_DAYS] {
                let now = 1_000 + age;
                let at = |place: &str| {
                    let l = held(now, harness, "s", place);
                    place_after(harness, age, Some(&l))
                };
                assert_eq!(at("outside"), Some(RunPlace::Outside), "{harness} {age}");
                assert_eq!(at("inside"), Some(RunPlace::Inside), "{harness} {age}");
                assert_eq!(at("unknown"), None, "{harness} {age}");
                assert_eq!(
                    place_after(harness, age, Some(&nobody(now))),
                    None,
                    "{harness} {age}: closed without a word"
                );
            }
        }
    }

    #[test]
    fn without_an_answer_the_beats_say_it_until_the_session_is_silent_for_hours() {
        for harness in ["claude", "omp"] {
            assert_eq!(place_after(harness, 600, None), Some(RunPlace::Outside));
            assert_eq!(place_after(harness, NIGHT, None), None);
            let any = serde_json::json!({
                "holders": [], "unclear": [{"harness": harness, "pid": 1, "place": "unknown"}],
            });
            let any = look(1_600, any);
            let at = place_after(harness, 600, Some(&any));
            assert_eq!(at, Some(RunPlace::Outside), "cannot tell is not nobody");
        }
    }

    #[test]
    fn a_beat_newer_than_the_answer_decides() {
        // Asked before the session was heard of at 1000.
        let before = nobody(1_000);
        let at = place_after("claude", 3, Some(&before));
        assert_eq!(at, Some(RunPlace::Outside));
    }

    #[test]
    fn an_end_is_believed_until_the_program_should_be_gone() {
        let reg = crate::live_registry::LiveRegistry::default();
        reg.record_beat(
            crate::live_registry::tests::row("s", Holder::Ended, 1_000, 1_000),
            1_000,
        );
        let at = |asked: i64| {
            let (row, live, _) = reg.snapshot(asked).remove(0);
            let l = held(asked, "claude", "s", "outside");
            place_of(&row, false, live, asked, Some(&l), &HashSet::new())
        };
        assert_eq!(at(1_002), None);
        assert_eq!(at(1_010), Some(RunPlace::Outside));
    }

    #[test]
    fn the_program_of_a_terminal_is_never_shown_as_a_helper_of_it() {
        for harness in ["claude", "omp"] {
            let mut row = crate::live_registry::tests::row("s", Holder::Agent, 1_000, 1_000);
            row.harness = harness.to_string();
            let place = |row: &LiveRow, bound: bool, now: i64| {
                let l = held(now, harness, "s", "inside");
                let ours = HashSet::new();
                place_of(row, bound, LiveState::PresumedEnded, now, Some(&l), &ours)
            };
            // Bound, and silent for a night in the middle of a turn.
            row.term = Some("term0001".to_string());
            row.term_bound_unix = Some(1_000);
            let night = 1_000 + NIGHT;
            assert_eq!(place(&row, true, night), Some(RunPlace::Terminal));
            // It has just named a terminal that kb could not check yet.
            row.term = None;
            row.term_bound_unix = None;
            row.claimed_since_unix = Some(1_000);
            assert_eq!(place(&row, false, 1_005), None, "{harness}");
            let later = 1_000 + CLAIM_MEMORY_SECS;
            assert_eq!(place(&row, false, later), Some(RunPlace::Inside));
        }
    }

    #[test]
    fn nobody_on_this_machine_says_nothing_of_another_one() {
        let ours = HashSet::from(["here".to_string()]);
        let mut row = crate::live_registry::tests::row("s", Holder::Agent, 1_000, 1_000);
        let place = |row: &LiveRow| {
            let l = nobody(1_010);
            place_of(row, false, LiveState::Working, 1_010, Some(&l), &ours)
        };
        row.host = Some("there".to_string());
        assert_eq!(place(&row), Some(RunPlace::Outside));
        row.host = Some("here".to_string());
        assert_eq!(place(&row), None);
    }
}
