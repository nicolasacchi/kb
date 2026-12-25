//! The timers of the saved launches ([`super::launches`]): at the time the
//! operator chose, kb starts a terminal and gives its agent the first prompt he
//! saved.
//!
//! It is the operator who sends that prompt, in advance: his text, his folder,
//! his hour, set in a form only he reaches. Nothing else is ever typed by a
//! timer, and only into the terminal it has just started.
//!
//! - **Once.** A due time is saved as taken before anything starts
//!   ([`Op::Due`]). A daemon that stops halfway starts nothing twice: the next
//!   one finds `starting` and says that it was interrupted.
//! - **Not late.** A time that passed while the daemon did not run is made up for
//!   within [`LATE_SECS`]; after that it is reported as missed.
//! - **Not on top of itself.** While the terminal of the time before still works
//!   or asks something, this one is left out.
//! - **The launch** is that of `POST /api/terms`: the same checks, the same cap,
//!   the same audit line, under the name `timer`.
//! - **The prompt** waits until the agent is ready, by the rule of a dispatch
//!   `start` (bound, asks nothing, quiet for a few seconds), and goes by the way
//!   of a message that is "sent when done" (`routes::terms::send_unseen`). When
//!   somebody was faster and typed, or the agent asks something first (whether it
//!   may trust the folder), it does not go.
//!
//! What came of it is on the item, and a device that gets push messages hears of
//! it when it is not as wanted. No text is logged.
//!
//! The hours are those of a clock on a wall: "08:00 in Europe/Rome" stays 08:00
//! when the clocks change. The zone is saved with the timer, because the daemon
//! may run in another one.

use std::sync::Arc;
use std::time::Duration;

use jiff::civil::{Date, Time};
use jiff::tz::{AmbiguousOffset, TimeZone};
use jiff::{Span, Timestamp};
use tokio::sync::Notify;
use tokio::task::JoinSet;

use super::launches::{
    self, Op, TermLaunch, TermLaunchOutcome as Outcome, TermLaunchRun, TermLaunchTimer,
};
use crate::dispatch_delivery::{START_READY_SECS, START_SETTLE_SECS};
use crate::routes::terms::{
    launch_by_timer, name_terminal, send_unseen, spa_viewer_opens, why_not_free, NotFree, Unseen,
};
use crate::state::KbHandles;
use kb_core::sessions::live::LiveState;

/// A time that passed longer ago than this is not made up for: who asked for
/// 08:00 does not want it at noon. Long enough for a restart of the daemon.
const LATE_SECS: i64 = 15 * 60;
/// The clock of the machine may be set or sleep, so it is looked at this often
/// while a timer waits.
const LOOK: Duration = Duration::from_secs(60);
/// How often a started agent is asked whether it is ready.
const READY_TICK: Duration = Duration::from_secs(1);

/// Wakes the task when the saved launches changed.
#[derive(Debug, Default)]
pub(crate) struct Timers {
    changed: Notify,
}

impl Timers {
    pub(crate) fn wake(&self) {
        self.changed.notify_one();
    }
}

fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

// ---------------------------------------------------------------------------
// The clock
// ---------------------------------------------------------------------------

/// The timer as it is saved: each day once, in order. `Err`: what is wrong with
/// it.
pub(super) fn check(mut timer: TermLaunchTimer) -> Result<TermLaunchTimer, &'static str> {
    if timer.at.len() != 5 || clock_time(&timer.at).is_none() {
        return Err("the time of a timer is HH:MM, from 00:00 to 23:59");
    }
    timer.days.sort_unstable();
    timer.days.dedup();
    if timer.days.is_empty() || timer.days.iter().any(|d| !(1..=7).contains(d)) {
        return Err("a timer needs days, from 1 (Monday) to 7 (Sunday)");
    }
    if TimeZone::get(&timer.zone).is_err() {
        return Err("the time zone is not known");
    }
    Ok(timer)
}

fn clock_time(at: &str) -> Option<Time> {
    Time::strptime("%H:%M", at).ok()
}

/// The first moment at which the clock of `zone` shows `time` on `day` or, when
/// it skips that, the moment it goes on.
fn shown_at(zone: &TimeZone, day: Date, time: Time) -> Option<i64> {
    let mut at = day.to_datetime(time);
    // A zone that moved across the date line skipped a whole day.
    for _ in 0..=24 * 60 {
        let shown = zone.to_ambiguous_timestamp(at);
        if !matches!(shown.offset(), AmbiguousOffset::Gap { .. }) {
            return Some(shown.earlier().ok()?.as_second());
        }
        at = at.checked_add(Span::new().minutes(1)).ok()?;
    }
    None
}

/// The first time `timer` is due after `after`.
fn due_after(timer: &TermLaunchTimer, after: i64) -> Option<i64> {
    let zone = TimeZone::get(&timer.zone).ok()?;
    let time = clock_time(&timer.at)?;
    let mut day = zone.to_datetime(Timestamp::from_second(after).ok()?).date();
    for _ in 0..=7 {
        let number = u8::try_from(day.weekday().to_monday_one_offset()).ok()?;
        if timer.days.contains(&number) {
            let due = shown_at(&zone, day, time).filter(|t| *t > after);
            if due.is_some() {
                return due;
            }
        }
        day = day.tomorrow().ok()?;
    }
    None
}

/// Up to when the due times of `item` are dealt with.
fn done_until(item: &TermLaunch) -> i64 {
    let set = item.timer_set_unix.unwrap_or(0);
    item.last.as_ref().map_or(set, |l| l.due_unix.max(set))
}

/// When `item` starts next, seen from `now`.
pub(super) fn next_after(item: &TermLaunch, now: i64) -> Option<i64> {
    due_after(item.timer.as_ref()?, now.max(done_until(item)))
}

/// The due time of `item` that has come by `now`: of several the last.
fn came_due(item: &TermLaunch, now: i64) -> Option<i64> {
    let timer = item.timer.as_ref()?;
    let since = done_until(item);
    // The last one is less than eight days back. That spares the walk through
    // all of them after a long time.
    let mut due = due_after(timer, since.max(now - 8 * 86_400)).filter(|t| *t <= now)?;
    while let Some(later) = due_after(timer, due).filter(|t| *t <= now) {
        due = later;
    }
    Some(due)
}

// ---------------------------------------------------------------------------
// The task
// ---------------------------------------------------------------------------

/// The task that starts them. It ends with the shutdown signal, and what it was
/// starting then is found `starting` by the next daemon.
pub(crate) fn spawn_task(state: Arc<KbHandles>) -> tokio::task::JoinHandle<()> {
    let mut shutdown = state.shutdown.subscribe();
    tokio::spawn(async move {
        let mut runs = JoinSet::new();
        interrupted(&state).await;
        loop {
            let nap = pass(&state, &mut runs).await;
            tokio::select! {
                _ = shutdown.wait_for(|&down| down) => break,
                _ = state.terminals.timers.changed.notified() => {}
                _ = tokio::time::sleep(nap.unwrap_or_default()), if nap.is_some() => {}
                Some(_) = runs.join_next() => {}
            }
        }
        runs.shutdown().await;
    })
}

/// What another daemon was starting when it stopped.
async fn interrupted(state: &Arc<KbHandles>) {
    for item in items(state).await {
        let Some(run) = item.last.as_ref() else {
            continue;
        };
        if run.outcome == Outcome::Starting {
            let run = TermLaunchRun {
                outcome: Outcome::Interrupted,
                why: Some("The kb server was restarted while it started this.".to_string()),
                ..run.clone()
            };
            ran(state, &item, run).await;
        }
    }
}

async fn items(state: &Arc<KbHandles>) -> Vec<TermLaunch> {
    let paths = Arc::clone(&state.paths);
    let read = tokio::task::spawn_blocking(move || launches::read_list(&paths)).await;
    // A file that cannot be read says so in the log and to whoever opens the list.
    read.ok()
        .and_then(Result::ok)
        .map_or_else(Vec::new, |l| l.items)
}

/// Start what is due. How long to wait for the next one; `None`: no timer is set.
async fn pass(state: &Arc<KbHandles>, runs: &mut JoinSet<()>) -> Option<Duration> {
    let items = items(state).await;
    if items.iter().all(|i| i.timer.is_none()) {
        return None;
    }
    if !state.config.read().await.terminal.enabled() {
        return Some(LOOK);
    }
    let now = now_unix();
    for item in &items {
        let Some(due_unix) = came_due(item, now) else {
            continue;
        };
        let missed = now - due_unix > LATE_SECS;
        let run = TermLaunchRun {
            due_unix,
            outcome: if missed {
                Outcome::Missed
            } else {
                Outcome::Starting
            },
            term: None,
            why: missed.then(|| "The kb server was not running at that time.".to_string()),
            seen: None,
        };
        let op = Op::Due {
            id: item.id.clone(),
            run: run.clone(),
        };
        // Saved before anything starts. Whoever does not get it saved starts
        // nothing.
        if !matches!(launches::change(state, None, op).await, Ok(a) if a.changed) {
            continue;
        }
        let (owner, item) = (Arc::clone(state), item.clone());
        runs.spawn(async move {
            if missed {
                tell(&owner, &item, &run).await;
                return;
            }
            let (outcome, term, why) = start(&owner, &item).await;
            let run = TermLaunchRun {
                due_unix,
                outcome,
                term,
                why,
                seen: None,
            };
            ran(&owner, &item, run).await;
        });
    }
    let soonest = items.iter().filter_map(|i| next_after(i, now)).min()?;
    let wait = u64::try_from(soonest - now).unwrap_or_default();
    Some(Duration::from_secs(wait).clamp(Duration::from_secs(1), LOOK))
}

/// Save what came of a run and tell of it when it is not as wanted.
async fn ran(state: &Arc<KbHandles>, item: &TermLaunch, run: TermLaunchRun) {
    tracing::info!(
        launch = %item.id,
        term = run.term.as_deref().unwrap_or("-"),
        outcome = ?run.outcome,
        "timed launch"
    );
    let op = Op::Ran {
        id: item.id.clone(),
        run: run.clone(),
    };
    let _ = launches::change(state, None, op).await;
    tell(state, item, &run).await;
}

fn went_wrong(outcome: Outcome) -> bool {
    match outcome {
        Outcome::Starting | Outcome::Sent => false,
        Outcome::Unsent
        | Outcome::Refused
        | Outcome::Missed
        | Outcome::Skipped
        | Outcome::Interrupted => true,
    }
}

/// Whether the last run of `item` went wrong and nobody has read that yet.
pub(super) fn is_news(item: &TermLaunch) -> bool {
    let last = item.last.as_ref();
    last.is_some_and(|l| went_wrong(l.outcome) && l.seen != Some(true))
}

async fn tell(state: &Arc<KbHandles>, item: &TermLaunch, run: &TermLaunchRun) {
    if went_wrong(run.outcome) {
        let unsent = run.outcome == Outcome::Unsent;
        super::push::say_timer(state, &item.name, run.term.as_deref(), unsent).await;
    }
}

// ---------------------------------------------------------------------------
// One run
// ---------------------------------------------------------------------------

type Came = (Outcome, Option<String>, Option<String>);

/// Whether the agent in `term` is still at it, or waits for an answer.
fn is_busy(state: &KbHandles, term: &str) -> bool {
    let gate = state.live_registry.term_gate(term, now_unix());
    gate.blocked || matches!(gate.state, Some(LiveState::Working | LiveState::Stalled))
}

async fn start(state: &Arc<KbHandles>, item: &TermLaunch) -> Came {
    let before = item.last.as_ref().and_then(|l| l.term.as_deref());
    if before.is_some_and(|term| is_busy(state, term)) {
        let why = "The terminal of the last time still works or asks something.";
        return (
            Outcome::Skipped,
            before.map(str::to_string),
            Some(why.to_string()),
        );
    }
    let term =
        match launch_by_timer(state, &item.harness, &item.cwd, item.renderer.as_deref()).await {
            Ok(term) => term,
            Err(why) => return (Outcome::Refused, None, Some(why)),
        };
    // The operator did not start it: it says what it is. It runs all the same
    // when a runner cannot name it.
    name_terminal(state, &term, &item.name).await;
    let sent = first_prompt(state, item, &term).await;
    let outcome = if sent.is_ok() {
        Outcome::Sent
    } else {
        Outcome::Unsent
    };
    (outcome, Some(term), sent.err().map(str::to_string))
}

/// Give the agent in the new terminal `term` its prompt. `Err`: why it was not
/// sent for sure.
async fn first_prompt(
    state: &Arc<KbHandles>,
    item: &TermLaunch,
    term: &str,
) -> Result<(), &'static str> {
    const ASKS: &str = "The agent asks something first. The message was not sent.";
    const TYPED: &str = "Somebody was typing in the terminal. The message was not sent.";
    const NOT_READY: &str = "The agent was not ready in time. The message was not sent.";
    const NO_ANSWER: &str = "The terminal did not answer. The message was not sent.";
    let Some(text) = item.prompt.clone() else {
        return Err("The saved launch has no message.");
    };
    let free = || match why_not_free(state, term) {
        None if state.terminals.operator_input.holds_line(term) => Err(TYPED),
        None => Ok(()),
        Some(NotFree::Unbound) => Err(NOT_READY),
        Some(NotFree::Blocked) => Err(ASKS),
        Some(NotFree::JustTyped) => Err(TYPED),
    };
    ready(state, term, &item.harness).await.ok_or(NOT_READY)?;
    free()?;
    let turn = state.terminals.input_turns.wait(term).await;
    let turn = turn.ok_or(NO_ANSWER)?;
    if !spa_viewer_opens(state, term).await {
        return Err(NO_ANSWER);
    }
    // Opening took a moment, in which somebody may have typed.
    free()?;
    match send_unseen(state, term, text, turn).await {
        Unseen::Sent => Ok(()),
        Unseen::Written => Err("The message stands in the terminal and was not sent."),
        Unseen::Unsure => Err("The message may not have been sent. Look in the terminal."),
        Unseen::Refused { .. } => Err("The terminal did not take the message."),
    }
}

/// Wait until the agent in `term` takes a prompt or asks something, for as long
/// as a dispatch `start` does. `None`: it was not ready in time.
async fn ready(state: &Arc<KbHandles>, term: &str, harness: &str) -> Option<()> {
    let give_up = now_unix() + START_READY_SECS;
    let mut seen: Option<(String, i64)> = None;
    loop {
        tokio::time::sleep(READY_TICK).await;
        let now = now_unix();
        match state.live_registry.session_for_term(term, now) {
            Some((row, _, _)) if row.blocked => return Some(()),
            Some((row, _, _)) => {
                let since = match &seen {
                    Some((sid, since)) if *sid == row.session_id => *since,
                    _ => now,
                };
                seen = Some((row.session_id, since));
                if now - since.max(row.last_activity_unix) >= START_SETTLE_SECS {
                    return Some(());
                }
            }
            None => {
                // Its one `start` beat may have come before the terminal was
                // known here.
                super::dir_refresh::refresh_term_dir(state).await;
                if let Some(pid) = state.terminals.term_dir.pane_pid(term) {
                    let bound = state
                        .live_registry
                        .bind_by_pane_pid(term, pid, harness, now)
                        .is_some();
                    if bound {
                        super::events::emit_row_changed(state, term);
                    }
                }
            }
        }
        if now >= give_up {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::launches::TermLaunchAdd;
    use crate::terminal::when_done::tests::{beat, rig, Rig, SID, TERM};

    fn timer(at: &str, days: &[u8]) -> TermLaunchTimer {
        TermLaunchTimer {
            at: at.to_string(),
            days: days.to_vec(),
            zone: "Europe/Rome".to_string(),
        }
    }

    fn utc(text: &str) -> i64 {
        text.parse::<Timestamp>().unwrap().as_second()
    }

    const EVERY_DAY: [u8; 7] = [1, 2, 3, 4, 5, 6, 7];

    #[test]
    fn the_next_time_is_on_a_chosen_day_and_after_now() {
        // 2026-12-25 is a Friday. Rome is an hour ahead of UTC in winter.
        let t = timer("08:00", &[1, 5]);
        let friday = utc("2026-12-25T07:00:00Z");
        assert_eq!(due_after(&t, friday - 1), Some(friday));
        let monday = utc("2026-12-28T07:00:00Z");
        assert_eq!(due_after(&t, friday), Some(monday));
        let once = timer("08:00", &[5]);
        assert_eq!(due_after(&once, friday), Some(friday + 7 * 86_400));
        // The day is the one of that clock: here it is Friday already.
        let midnight = timer("00:10", &[5]);
        assert_eq!(
            due_after(&midnight, utc("2026-12-24T23:05:00Z")),
            Some(utc("2026-12-24T23:10:00Z"))
        );
    }

    #[test]
    fn it_stays_on_the_clock_of_the_wall_when_the_clocks_change() {
        let t = timer("08:00", &EVERY_DAY);
        let saturday = utc("2027-03-27T07:00:00Z");
        assert_eq!(due_after(&t, saturday), Some(utc("2027-03-28T06:00:00Z")));
        // 02:30 does not exist that night: it starts when the clock goes on, at
        // 03:00.
        let skipped = timer("02:30", &EVERY_DAY);
        let on = utc("2027-03-28T01:00:00Z");
        assert_eq!(due_after(&skipped, saturday), Some(on));
        assert_eq!(due_after(&skipped, on), Some(utc("2027-03-29T00:30:00Z")));
        // And in October it comes twice: once is enough.
        let first = utc("2027-10-31T00:30:00Z");
        assert_eq!(due_after(&skipped, first - 1), Some(first));
        assert_eq!(
            due_after(&skipped, first),
            Some(utc("2027-11-01T01:30:00Z"))
        );
    }

    fn item(set: i64, last: Option<i64>) -> TermLaunch {
        TermLaunch {
            id: "l_1".into(),
            name: "Morning".into(),
            harness: "claude".into(),
            cwd: "/srv/demo".into(),
            renderer: None,
            prompt: Some("go".into()),
            timer: Some(timer("08:00", &EVERY_DAY)),
            timer_set_unix: Some(set),
            last: last.map(|due_unix| TermLaunchRun {
                due_unix,
                outcome: Outcome::Sent,
                term: None,
                why: None,
                seen: None,
            }),
            next_unix: None,
        }
    }

    #[test]
    fn a_time_before_it_was_set_or_already_taken_is_not_due() {
        let eight = utc("2026-12-25T07:00:00Z");
        assert_eq!(came_due(&item(eight + 60, None), eight + 120), None);
        assert_eq!(came_due(&item(eight - 60, None), eight + 120), Some(eight));
        assert_eq!(came_due(&item(0, Some(eight)), eight + 120), None);
        assert_eq!(
            next_after(&item(0, Some(eight)), eight),
            Some(eight + 86_400)
        );
        // Of the days it was off only the last counts.
        let away = item(0, Some(eight - 40 * 86_400));
        assert_eq!(came_due(&away, eight + 120), Some(eight));
    }

    /// A saved launch that came due `ago` seconds ago, with `last` in the file.
    async fn due(rig: &Rig, ago: i64, last: serde_json::Value) -> String {
        let state = &rig.state;
        rig.answers("list", "[]");
        rig.answers("launch", &format!("{{\"id\":\"{TERM}\"}}"));
        let at = Timestamp::from_second(now_unix() - ago).unwrap();
        let add = TermLaunchAdd {
            name: "Morning".into(),
            harness: "claude".into(),
            cwd: "/srv/demo".into(),
            renderer: None,
            prompt: Some("look at the runs".into()),
            timer: Some(TermLaunchTimer {
                at: at.strftime("%H:%M").to_string(),
                days: EVERY_DAY.to_vec(),
                zone: "UTC".into(),
            }),
        };
        let list = launches::change(state, None, Op::Add(add)).await.unwrap();
        // Set long ago.
        let file = state.paths.term_launches_file();
        let mut raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        raw["items"][0]["timer_set_unix"] = serde_json::json!(now_unix() - 86_000);
        if !last.is_null() {
            raw["items"][0]["last"] = last;
        }
        std::fs::write(&file, raw.to_string()).unwrap();
        list.list.items[0].id.clone()
    }

    async fn runs_through(state: &Arc<KbHandles>) -> TermLaunchRun {
        let mut runs = JoinSet::new();
        assert!(pass(state, &mut runs).await.is_some());
        assert_eq!(runs.len(), 1);
        assert!(pass(state, &mut runs).await.is_some());
        assert_eq!(runs.len(), 1, "taken once");
        while let Some(done) = runs.join_next().await {
            done.unwrap();
        }
        items(state).await[0].last.clone().unwrap()
    }

    #[tokio::test]
    async fn it_starts_and_gives_the_agent_its_prompt() {
        let rig = rig().await;
        due(&rig, 60, serde_json::Value::Null).await;
        beat(&rig.state, SID, "start");
        let run = runs_through(&rig.state).await;
        assert_eq!(rig.sent(), ["look at the runs!"]);
        assert_eq!(
            (run.outcome, run.term.as_deref(), run.why),
            (Outcome::Sent, Some(TERM), None)
        );
    }

    #[tokio::test]
    async fn an_agent_that_asks_something_first_gets_nothing() {
        let rig = rig().await;
        due(&rig, 60, serde_json::Value::Null).await;
        beat(&rig.state, SID, "start");
        beat(&rig.state, SID, "blocked");
        let run = runs_through(&rig.state).await;
        assert!(rig.sent().is_empty());
        assert_eq!(run.outcome, Outcome::Unsent);
        assert_eq!(run.term.as_deref(), Some(TERM), "it can be opened");
        assert!(run.why.unwrap().contains("asks something"));
    }

    #[tokio::test]
    async fn a_launch_that_is_refused_says_why() {
        let rig = rig().await;
        due(&rig, 60, serde_json::Value::Null).await;
        rig.refuses("launch", "bad-request");
        let run = runs_through(&rig.state).await;
        assert_eq!((run.outcome, run.term), (Outcome::Refused, None));
        assert!(run.why.is_some());
    }

    #[tokio::test]
    async fn nothing_starts_while_the_one_before_works_or_long_after_the_time() {
        let before = serde_json::json!({"due_unix": 1, "outcome": "sent", "term": TERM});
        let busy = rig().await;
        due(&busy, 60, before).await;
        busy.refuses("launch", "must-not-be-asked");
        beat(&busy.state, SID, "prompt");
        let run = runs_through(&busy.state).await;
        assert_eq!(run.outcome, Outcome::Skipped);
        assert_eq!(run.term.as_deref(), Some(TERM));

        let late = rig().await;
        due(&late, 2 * 3600, serde_json::Value::Null).await;
        late.refuses("launch", "must-not-be-asked");
        assert_eq!(runs_through(&late.state).await.outcome, Outcome::Missed);
    }

    #[tokio::test]
    async fn one_cut_off_by_a_restart_is_told_and_not_started_again() {
        let rig = rig().await;
        let state = &rig.state;
        let cut = serde_json::json!({"due_unix": now_unix(), "outcome": "starting"});
        due(&rig, 60, cut).await;
        interrupted(state).await;
        let mut runs = JoinSet::new();
        pass(state, &mut runs).await;
        assert!(runs.is_empty());
        let run = items(state).await[0].last.clone().unwrap();
        assert_eq!(run.outcome, Outcome::Interrupted);
    }
}
