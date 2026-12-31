//! "Move here": a Claude Code or an omp session that runs in none of kb's
//! terminals ends there, cleanly, and goes on in a terminal of kb. Behind
//! `[terminal] move_in`, off by default; the routes are `routes::terms_move`.
//!
//! **When anything is unknown, nothing is stopped.** Two sides have to agree. What
//! only the beats of the session know is asked here ([`stand`]): that it waits for
//! the person, asks nothing, that it said how much of what it started still runs
//! and that this is nothing, and that its conversation is saved. What only the
//! host knows is proved by the runner (`outside_check`, `outside_end`): that one
//! program holds the session, outside kb, idle, with nothing typed there just now.
//! No answer, an answer that does not parse and a word nobody knows are a no.
//!
//! The order of a move ([`carry_out`]): the beats again, room for one more
//! terminal, then the stop, and only after the runner saw the program gone the
//! start. So there are never two programs on one session, and a move that cannot
//! start is mostly refused before anything has ended. It runs in a task of its
//! own: a page that closes changes nothing about it. A second press while one
//! runs is the same move.
//!
//! What came of it stays in memory for [`KEEP`], for the page that asks. The
//! folder the runner answers goes into the start and nowhere else; one line of the
//! log per move has the session, the agent, the user and the result.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kb_core::sessions::live::{Holder, LiveState, SaveState};
use serde::Deserialize;

use crate::live_registry::LiveRow;
use crate::routes::terms::{launch_moved, parse_harness, parse_term_items};
use crate::state::KbHandles;
use crate::terminal::holders::of_another_machine;
use crate::terminal::launch_guard::{at_cap, count_live};
use crate::terminal::pause::{self, RunnerFail};
use crate::terminal::wire::{
    Harness, Look, OutsideCheckData, OutsideEndData, RunnerRequest, TermMove, TermMoveEnd,
    TermMoveLast, TermMoveState, TermMoveWhy,
};

/// The runner's word that `outside_check` and `outside_end` are there
/// (`kb_term::wire::RUNNER_CAPABILITIES`).
pub(crate) const CAPABILITY: &str = "outside_end";

/// How long the result of a move is kept for the page that asks.
const KEEP: Duration = Duration::from_secs(120);

/// `POST /api/terms/move/{sid}`. `seen`: what the page was answered when the
/// person was asked. The other two are as at a launch.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MoveBody {
    pub(crate) seen: String,
    pub(crate) look: Option<Look>,
    pub(crate) own_theme: Option<bool>,
}

/// The moves of a moment ago, by session. In memory only.
#[derive(Debug, Default)]
pub(crate) struct MovesBook(Mutex<HashMap<String, Move>>);

#[derive(Debug)]
struct Move {
    no: u64,
    /// The mark of the program it was about.
    seen: String,
    done: Option<(TermMoveLast, Instant)>,
}

impl MovesBook {
    fn all(&self) -> std::sync::MutexGuard<'_, HashMap<String, Move>> {
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|_, m| m.done.as_ref().is_none_or(|(_, at)| at.elapsed() < KEEP));
        all
    }

    /// The move of `sid` that runs, or how the last one went.
    fn of(&self, sid: &str) -> (Option<u64>, Option<TermMoveLast>) {
        match self.all().get(sid) {
            None => (None, None),
            Some(Move { no, done: None, .. }) => (Some(*no), None),
            Some(Move { done, .. }) => (None, done.as_ref().map(|(last, _)| last.clone())),
        }
    }

    /// The number of the move of `sid`, and whether the caller is to do it. One
    /// that runs, and one that just moved this program, are not begun again.
    fn begin(&self, sid: &str, seen: &str) -> (u64, bool) {
        let mut all = self.all();
        if let Some(m) = all.get(sid) {
            let moved = |last: &TermMoveLast| last.end == TermMoveEnd::Moved && m.seen == seen;
            if m.done.as_ref().is_none_or(|(last, _)| moved(last)) {
                return (m.no, false);
            }
        }
        // Not used twice, not even over a restart of kb.
        let now = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or_default();
        let newest = all.values().map(|m| m.no).max().unwrap_or_default();
        let no = now.max(newest + 1);
        let seen = seen.to_string();
        all.insert(
            sid.to_string(),
            Move {
                no,
                seen,
                done: None,
            },
        );
        (no, true)
    }

    fn end(&self, sid: &str, last: TermMoveLast) {
        if let Some(m) = self.all().get_mut(sid) {
            m.done = Some((last, Instant::now()));
        }
    }
}

/// What the beats say of a session that is to move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stand {
    Ready,
    /// It works, asks, or something it started still runs.
    Busy,
    No(TermMoveWhy),
}

/// The session that moves.
#[derive(Debug, Clone)]
struct Who {
    harness: Harness,
    /// The receipt of the newest beat this was judged by.
    heard: i64,
}

/// Judge `row`. `turn_open`: a turn began and has not ended, as far as the beats
/// say. Each way to say "ready" is a fact that somebody said; what nobody said is
/// a no.
fn judge(row: &LiveRow, live: LiveState, save: Option<SaveState>, turn_open: bool) -> Stand {
    if row.holder == Holder::Ended {
        return Stand::No(TermMoveWhy::NotFound);
    }
    let asks = row.blocked || row.request.is_some() || !row.asks.open().is_empty();
    if row.holder != Holder::Human {
        // A program that only just started, and a turn silent for long, may be
        // idle: then "when it is done" would not be true.
        let works = asks || (turn_open && live == LiveState::Working);
        return if works {
            Stand::Busy
        } else {
            Stand::No(TermMoveWhy::NotSure)
        };
    }
    if asks || row.background.is_some_and(|b| b.total() > 0) {
        return Stand::Busy;
    }
    if turn_open || !row.background_known {
        return Stand::No(TermMoveWhy::NotSure);
    }
    match save {
        Some(SaveState::Behind | SaveState::Missing) => Stand::No(TermMoveWhy::NotSaved),
        Some(SaveState::Saved) | None => Stand::Ready,
    }
}

/// [`judge`] for `sid` now.
fn stand(state: &KbHandles, sid: &str) -> Result<Who, Stand> {
    let not_sure = Err(Stand::No(TermMoveWhy::NotSure));
    let rows = state.live_registry.snapshot(pause::now_unix());
    let row = rows.into_iter().find(|(row, ..)| row.session_id == sid);
    let Some((row, live, _)) = row else {
        return not_sure;
    };
    let harness = match parse_harness(&row.harness) {
        Some(h @ (Harness::Claude | Harness::Omp)) => h,
        _ => return not_sure,
    };
    let reg = &state.live_registry;
    if of_another_machine(&row, &reg.terminal_hosts())
        || reg.bound_term_ignoring_silence(sid).is_some()
    {
        return not_sure;
    }
    let turn_open = state.terminals.unsaved.runs(sid);
    match judge(&row, live, reg.save_of(sid), turn_open) {
        Stand::Ready => Ok(Who {
            harness,
            heard: row.touched_unix,
        }),
        other => Err(other),
    }
}

/// The session `sid` is a part of (a long one is saved in parts), or itself.
/// `None` for one that an agent started for itself, and when it could not be
/// looked up: neither is moved.
pub(crate) async fn whole_session(state: &Arc<KbHandles>, sid: &str) -> Option<String> {
    for (kb, ctx) in state.session_kbs() {
        let rows = ctx.storage.sessions_get_many(vec![sid.to_string()]).await;
        let row = match rows {
            Ok(rows) => rows.into_iter().next(),
            Err(e) => {
                tracing::warn!(kb = %kb, error = %e, "session lookup before a move failed");
                return None;
            }
        };
        let Some(row) = row else { continue };
        return whole_of(sid, row.segment_of, row.root_session_id);
    }
    // Not saved yet; the live row and the runner say whether it is there.
    Some(sid.to_string())
}

/// The session `sid` is a part of, or itself; `None` for a helper's, also when it
/// is saved in parts.
fn whole_of(sid: &str, segment_of: Option<String>, root: Option<String>) -> Option<String> {
    let whole = segment_of.unwrap_or_else(|| sid.to_string());
    let child = root.is_some_and(|root| root != whole);
    (!child).then_some(whole)
}

/// Why the runner refused, in the words of a page. `None`: not one of its known
/// words.
fn why_of(code: &str) -> Option<TermMoveWhy> {
    Some(match code {
        "outside:nobody" => TermMoveWhy::NotFound,
        "outside:busy" | "outside:input" => TermMoveWhy::InUse,
        "outside:folder" => TermMoveWhy::NoFolder,
        "outside:not_saved" => TermMoveWhy::NotSaved,
        "outside:two"
        | "outside:unclear"
        | "outside:inside"
        | "outside:terminal"
        | "outside:unsupported" => TermMoveWhy::NotSure,
        _ => return None,
    })
}

/// How `sid` stands now, for the page.
pub(crate) async fn view(state: &Arc<KbHandles>, sid: &str) -> TermMove {
    let (runs, last) = state.terminals.moves.of(sid);
    if let Some(no) = runs {
        return moving(no);
    }
    let mut view = match stand(state, sid) {
        Err(Stand::Busy) => TermMove::of(TermMoveState::Busy),
        Err(Stand::No(why)) => TermMove::no(why),
        Err(Stand::Ready) => TermMove::no(TermMoveWhy::NotSure),
        Ok(who) => check(state, sid, &who).await,
    };
    view.last = last;
    view
}

fn moving(no: u64) -> TermMove {
    TermMove {
        no: Some(no),
        ..TermMove::of(TermMoveState::Moving)
    }
}

async fn check(state: &Arc<KbHandles>, sid: &str, who: &Who) -> TermMove {
    let req = RunnerRequest::OutsideCheck {
        harness: who.harness,
        session_id: sid.to_string(),
    };
    match pause::run(state, &req).await {
        Ok(data) => match serde_json::from_value::<OutsideCheckData>(data) {
            Ok(data) => TermMove {
                seen: Some(data.seen),
                ..TermMove::of(TermMoveState::Ready)
            },
            Err(_) => TermMove::no(TermMoveWhy::NotSure),
        },
        Err(RunnerFail::Refused { code, .. }) => match why_of(&code) {
            Some(TermMoveWhy::InUse) => TermMove::of(TermMoveState::Busy),
            why => TermMove::no(why.unwrap_or(TermMoveWhy::NotSure)),
        },
        Err(RunnerFail::Down | RunnerFail::BadReply | RunnerFail::TooOld) => {
            TermMove::no(TermMoveWhy::NotSure)
        }
    }
}

/// Begin to move `sid`, or join the move that runs. It goes on whatever becomes
/// of the page.
pub(crate) fn begin(state: &Arc<KbHandles>, sid: &str, body: MoveBody, by: &str) -> TermMove {
    let (no, mine) = state.terminals.moves.begin(sid, &body.seen);
    if mine {
        let (state, sid, by) = (Arc::clone(state), sid.to_string(), by.to_string());
        tokio::spawn(async move {
            let over = Over::new(&state, &sid, no);
            let (harness, came) = carry_out(&state, &sid, body, &by).await;
            audit(&sid, harness, &by, &came);
            over.say(came);
        });
    }
    moving(no)
}

/// What came of a move.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Came {
    Moved(String),
    /// The program was never told anything.
    Nothing(TermMoveWhy),
    /// It ended there and did not start here.
    Stopped,
    /// It was asked to end and is still there.
    StillThere,
    /// Nobody knows whether it ended.
    Unsure,
}

impl Came {
    fn last(self, no: u64) -> TermMoveLast {
        let (end, why, term) = match self {
            Came::Moved(term) => (TermMoveEnd::Moved, None, Some(term)),
            Came::Nothing(why) => (TermMoveEnd::Nothing, Some(why), None),
            Came::Stopped => (TermMoveEnd::Stopped, None, None),
            Came::StillThere => (TermMoveEnd::StillThere, None, None),
            Came::Unsure => (TermMoveEnd::Unsure, None, None),
        };
        TermMoveLast { no, end, why, term }
    }
}

/// Writes the end of a move down. One that never said how it went (it panicked)
/// is unsure, so that no page waits for it.
struct Over<'a> {
    state: &'a Arc<KbHandles>,
    sid: &'a str,
    no: u64,
    came: Came,
}

impl<'a> Over<'a> {
    fn new(state: &'a Arc<KbHandles>, sid: &'a str, no: u64) -> Self {
        let came = Came::Unsure;
        Over {
            state,
            sid,
            no,
            came,
        }
    }

    fn say(mut self, came: Came) {
        self.came = came;
    }
}

impl Drop for Over<'_> {
    fn drop(&mut self) {
        let last = self.came.clone().last(self.no);
        self.state.terminals.moves.end(self.sid, last);
    }
}

async fn carry_out(
    state: &Arc<KbHandles>,
    sid: &str,
    body: MoveBody,
    by: &str,
) -> (Option<Harness>, Came) {
    let who = match stand(state, sid) {
        Ok(who) => who,
        Err(Stand::No(why)) => return (None, Came::Nothing(why)),
        Err(Stand::Busy | Stand::Ready) => return (None, Came::Nothing(TermMoveWhy::InUse)),
    };
    let came = match room(state).await {
        Err(why) => Came::Nothing(why),
        // It could not start the session again.
        Ok(()) if kb_is_stopping(state) => Came::Nothing(TermMoveWhy::NotSure),
        Ok(()) => match end_there(state, sid, &who, body.seen).await {
            Err(came) => came,
            Ok(cwd) => {
                super::events::end_outside_session(state, sid, who.heard);
                let look = (body.look, body.own_theme);
                match launch_moved(state, who.harness, sid, &cwd, look, by).await {
                    Ok(term) => Came::Moved(term),
                    Err(_) => Came::Stopped,
                }
            }
        },
    };
    (Some(who.harness), came)
}

fn kb_is_stopping(state: &KbHandles) -> bool {
    *state.shutdown.borrow()
}

/// Whether one more terminal may start. The start asks again, under its lock.
async fn room(state: &Arc<KbHandles>) -> Result<(), TermMoveWhy> {
    let cap = state.config.read().await.terminal.max_terms();
    let list = pause::run(state, &RunnerRequest::List {}).await;
    let items = list.ok().and_then(|data| parse_term_items(&data));
    let items = items.ok_or(TermMoveWhy::NotSure)?;
    if at_cap(count_live(&items), cap) {
        return Err(TermMoveWhy::NoRoom);
    }
    Ok(())
}

/// Ask the runner to end the program. `Ok`: it is gone, and this is the folder
/// its session goes on in.
async fn end_there(
    state: &Arc<KbHandles>,
    sid: &str,
    who: &Who,
    seen: String,
) -> Result<String, Came> {
    let req = RunnerRequest::OutsideEnd {
        harness: who.harness,
        session_id: sid.to_string(),
        seen,
    };
    match pause::run(state, &req).await {
        Ok(data) => match serde_json::from_value::<OutsideEndData>(data) {
            Ok(OutsideEndData { gone: true, cwd }) => Ok(cwd),
            Ok(_) => Err(Came::StillThere),
            Err(_) => Err(Came::Unsure),
        },
        Err(RunnerFail::Refused { code, .. }) if code == "outside:asked" => Err(Came::StillThere),
        Err(RunnerFail::Refused { code, .. }) => Err(match why_of(&code) {
            Some(why) => Came::Nothing(why),
            None if code == "bad-request" => Came::Nothing(TermMoveWhy::NotSure),
            None => Came::Unsure,
        }),
        // It does not know the op, so it did nothing.
        Err(RunnerFail::TooOld) => Err(Came::Nothing(TermMoveWhy::NotSure)),
        Err(RunnerFail::Down | RunnerFail::BadReply) => Err(Came::Unsure),
    }
}

/// The one line of a move. `result` is a closed word.
fn audit(sid: &str, harness: Option<Harness>, by: &str, came: &Came) {
    let result = match came {
        Came::Moved(_) => "moved",
        Came::Nothing(TermMoveWhy::InUse) => "nothing:in_use",
        Came::Nothing(TermMoveWhy::NotFound) => "nothing:not_found",
        Came::Nothing(TermMoveWhy::NotSure) => "nothing:not_sure",
        Came::Nothing(TermMoveWhy::NoRoom) => "nothing:no_room",
        Came::Nothing(TermMoveWhy::NoFolder) => "nothing:no_folder",
        Came::Nothing(TermMoveWhy::NotSaved) => "nothing:not_saved",
        Came::Stopped => "stopped",
        Came::StillThere => "still_there",
        Came::Unsure => "unsure",
    };
    tracing::info!(
        target: "kb_server::terminal::move_audit",
        session = ?sid,
        harness = harness.map_or("-", Harness::as_str),
        identity = ?by,
        result,
        "a session was to move here"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::sessions::live::BackgroundCounts;

    fn idle() -> LiveRow {
        LiveRow {
            background_known: true,
            ..crate::live_registry::tests::row("s1", Holder::Human, 0, 0)
        }
    }

    fn of(row: &LiveRow) -> Stand {
        judge(row, LiveState::Waiting, None, false)
    }

    const NOT_SURE: Stand = Stand::No(TermMoveWhy::NotSure);

    #[test]
    fn an_idle_session_that_said_nothing_of_its_own_runs_is_ready() {
        assert_eq!(of(&idle()), Stand::Ready);
        let saved = |s| judge(&idle(), LiveState::Cold, Some(s), false);
        assert_eq!(saved(SaveState::Saved), Stand::Ready);
        for lost in [SaveState::Behind, SaveState::Missing] {
            assert_eq!(saved(lost), Stand::No(TermMoveWhy::NotSaved));
        }
    }

    #[test]
    fn what_nobody_said_is_a_no() {
        let mut row = idle();
        row.background_known = false;
        assert_eq!(of(&row), NOT_SURE);
        // A turn began and no end of it was heard.
        assert_eq!(judge(&idle(), LiveState::Waiting, None, true), NOT_SURE);
        // It has only just started, or its turn has been silent for long.
        row.holder = Holder::Agent;
        assert_eq!(judge(&row, LiveState::Working, None, false), NOT_SURE);
        assert_eq!(judge(&row, LiveState::Stalled, None, true), NOT_SURE);
    }

    #[test]
    fn work_a_question_and_what_it_started_make_it_busy() {
        let mut row = idle();
        row.background = Some(BackgroundCounts {
            agent: 0,
            shell: 1,
            other: 0,
        });
        assert_eq!(of(&row), Stand::Busy);
        // Also when it cannot vouch for the count.
        row.background_known = false;
        assert_eq!(of(&row), Stand::Busy);
        let mut row = idle();
        row.holder = Holder::Agent;
        assert_eq!(judge(&row, LiveState::Working, None, true), Stand::Busy);
        row.blocked = true;
        assert_eq!(judge(&row, LiveState::Stalled, None, false), Stand::Busy);
    }

    #[test]
    fn one_that_ended_is_not_there() {
        let mut row = idle();
        row.holder = Holder::Ended;
        assert_eq!(of(&row), Stand::No(TermMoveWhy::NotFound));
    }

    #[test]
    fn a_part_is_its_whole_session_and_a_helper_is_nobodys() {
        let of = |segment: Option<&str>, root: Option<&str>| {
            whole_of("s1", segment.map(str::to_string), root.map(str::to_string))
        };
        assert_eq!(of(None, None).as_deref(), Some("s1"));
        assert_eq!(of(None, Some("s1")).as_deref(), Some("s1"));
        assert_eq!(of(Some("s0"), None).as_deref(), Some("s0"));
        assert_eq!(of(Some("s0"), Some("s0")).as_deref(), Some("s0"));
        assert_eq!(of(None, Some("boss")), None);
        assert_eq!(of(Some("s0"), Some("boss")), None);
    }

    #[test]
    fn a_word_of_the_runner_nobody_knows_is_no_reason() {
        assert_eq!(why_of("outside:input"), Some(TermMoveWhy::InUse));
        assert_eq!(why_of("outside:nobody"), Some(TermMoveWhy::NotFound));
        assert_eq!(why_of("outside:asked"), None);
        assert_eq!(why_of("internal"), None);
    }

    #[test]
    fn a_second_press_is_the_same_move() {
        let book = MovesBook::default();
        let (no, mine) = book.begin("s1", "m1");
        assert!(mine);
        assert_eq!(book.begin("s1", "m1"), (no, false));
        assert_eq!(book.of("s1"), (Some(no), None));
        // Nothing was stopped: the next press is a new try.
        book.end("s1", Came::Nothing(TermMoveWhy::InUse).last(no));
        assert_eq!(book.of("s1").1.unwrap().no, no);
        let (again, mine) = book.begin("s1", "m1");
        assert!(mine && again > no);
        // It has moved: a late press starts nothing.
        book.end("s1", Came::Moved("t1".into()).last(again));
        assert_eq!(book.begin("s1", "m1"), (again, false));
        // Another program has it by now: that is another move.
        let (third, mine) = book.begin("s1", "m2");
        assert!(mine && third > again);
        // While one runs, every press is that one.
        assert_eq!(book.begin("s1", "m3"), (third, false));
        assert!(book.begin("s2", "m1").1);
    }

    #[test]
    fn the_runner_has_the_op_this_asks_for() {
        assert!(kb_term::wire::RUNNER_CAPABILITIES.contains(&CAPABILITY));
    }
}
