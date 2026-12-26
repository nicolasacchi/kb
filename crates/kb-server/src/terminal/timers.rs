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
//!   or asks something, this one is left out. When no beat of it was heard since
//!   the daemon started, or none for hours, its transcript says how it stands
//!   ([`before`]). What cannot be told is left out too: a second agent on the
//!   same work does damage, a run that is left out is told.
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
use tokio::time::Instant;

use super::launches::{
    self, Op, TermLaunch, TermLaunchOutcome as Outcome, TermLaunchRun, TermLaunchTimer,
};
use super::open_terms::is_over;
use super::pause::{self, RunnerFail};
use super::rebind;
use super::say::{say, NotSaid};
use super::wire::{FsTailData, Harness, RunnerRequest};
use crate::dispatch_delivery::{START_READY_SECS, START_SETTLE_SECS};
use crate::routes::terms::{launch_by_timer, name_terminal, parse_term_items_counted};
use crate::state::KbHandles;
use kb_core::sessions::live::LiveState;
use kb_core::sessions::turn_open::turn_open;

/// A time that passed longer ago than this is not made up for: who asked for
/// 08:00 does not want it at noon. Long enough for a restart of the daemon.
const LATE_SECS: i64 = 15 * 60;
/// The clock of the machine may be set or sleep, so it is looked at this often
/// while a timer waits.
const LOOK: Duration = Duration::from_secs(60);
/// How often a started agent is asked whether it is ready.
const READY_TICK: Duration = Duration::from_secs(1);
/// How often a runner that does not answer is asked again about the terminal of
/// the time before. After a restart of the machine it comes up when it comes up.
const ASK_AGAIN: Duration = Duration::from_secs(3);
/// So much of the end of a transcript is read for the state of its turn.
const TAIL_BYTES: u64 = 2 * 1024 * 1024;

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
            term: item.last.as_ref().and_then(|l| l.term.clone()),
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

/// The terminal a message about `run` leads to. One that was missed or cut off
/// only carries the one of the time before, which did nothing wrong.
fn told_term(run: &TermLaunchRun) -> Option<&str> {
    match run.outcome {
        Outcome::Missed | Outcome::Interrupted => None,
        _ => run.term.as_deref(),
    }
}

async fn tell(state: &Arc<KbHandles>, item: &TermLaunch, run: &TermLaunchRun) {
    if went_wrong(run.outcome) {
        let unsent = run.outcome == Outcome::Unsent;
        super::push::say_timer(state, &item.name, told_term(run), unsent).await;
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

/// How the terminal of the time before stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Before {
    /// It works or asks something.
    Busy,
    /// Its turn is over, or it is gone.
    Free,
    Unknown,
    /// The runner did not answer: ask again.
    Silent,
}

impl From<RunnerFail> for Before {
    fn from(fail: RunnerFail) -> Self {
        match fail {
            // One that hangs up halfway gives a bad reply.
            RunnerFail::Down | RunnerFail::BadReply => Before::Silent,
            _ => Before::Unknown,
        }
    }
}

/// The beats say it, when some were heard. An agent that asks sends none, so
/// after a restart of the daemon, and after hours of silence, it is the runner
/// that says whether the terminal runs and which session is in it, and the
/// transcript of that session whether its turn is open.
async fn before(state: &Arc<KbHandles>, term: &str) -> Before {
    if is_busy(state, term) {
        return Before::Busy;
    }
    let row = state.live_registry.session_for_term(term, now_unix());
    if row.is_some_and(|(r, _, _)| state.terminals.when_done.has_heard(&r.session_id)) {
        return Before::Free;
    }
    match runs(state, term).await {
        Ok(true) => open_turn(state, term).await.unwrap_or_else(|b| b),
        Ok(false) => Before::Free,
        Err(b) => b,
    }
}

/// Whether the program in `term` runs.
async fn runs(state: &Arc<KbHandles>, term: &str) -> Result<bool, Before> {
    let mut data = pause::run(state, &RunnerRequest::List {}).await?;
    let facts = pause::split_pause_facts(&mut data);
    let (items, dropped) = parse_term_items_counted(&data).ok_or(Before::Unknown)?;
    match items.iter().find(|i| i.id == term) {
        Some(item) if is_over(item, &facts) => Ok(false),
        // Its holder does not answer.
        Some(item) if item.stale => Err(Before::Unknown),
        Some(_) => Ok(true),
        // The row that could not be read may be this one.
        None if dropped > 0 => Err(Before::Unknown),
        None => Ok(false),
    }
}

/// What the transcript of the session in `term` says.
async fn open_turn(state: &Arc<KbHandles>, term: &str) -> Result<Before, Before> {
    let entry = rebind::attested(state, term).await;
    let entry = entry.map_err(|_| Before::Silent)?.ok_or(Before::Unknown)?;
    let harness = match entry.harness.as_deref() {
        Some("claude") => Harness::Claude,
        Some("omp") => Harness::Omp,
        _ => return Err(Before::Unknown),
    };
    let tail = RunnerRequest::FsTail {
        harness,
        session_id: entry.session_id.ok_or(Before::Unknown)?,
        cwd: entry.cwd.unwrap_or_default(),
        from: None,
        inode: None,
        max_bytes: Some(TAIL_BYTES),
    };
    let data = pause::run(state, &tail).await?;
    let tail: FsTailData = serde_json::from_value(data).map_err(|_| Before::Unknown)?;
    match turn_open(harness.as_str(), &tail.lines) {
        Some(true) => Ok(Before::Busy),
        Some(false) => Ok(Before::Free),
        None => Err(Before::Unknown),
    }
}

/// Why nothing may start beside `term`; `None`: it may.
async fn held_back(state: &Arc<KbHandles>, term: &str) -> Option<&'static str> {
    let give_up = Instant::now() + Duration::from_secs(START_READY_SECS.unsigned_abs());
    loop {
        match before(state, term).await {
            Before::Free => return None,
            Before::Busy => {
                return Some("The terminal of the last time still works or asks something.")
            }
            Before::Unknown => {
                return Some(
                    "kb could not tell whether the terminal of the last time still works. \
                     End it, or start this one by hand.",
                )
            }
            Before::Silent if Instant::now() >= give_up => {
                return Some("The terminals did not answer.")
            }
            Before::Silent => tokio::time::sleep(ASK_AGAIN).await,
        }
    }
}

async fn start(state: &Arc<KbHandles>, item: &TermLaunch) -> Came {
    if let Some(term) = item.last.as_ref().and_then(|l| l.term.as_deref()) {
        if let Some(why) = held_back(state, term).await {
            let (term, why) = (term.to_string(), why.to_string());
            return (Outcome::Skipped, Some(term), Some(why));
        }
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
    const NOT_READY: &str = "The agent was not ready in time. The message was not sent.";
    let Some(text) = item.prompt.as_deref() else {
        return Err("The saved launch has no message.");
    };
    ready(state, term, &item.harness).await.ok_or(NOT_READY)?;
    say(state, term, text).await.map_err(|why| match why {
        NotSaid::Unlinked => NOT_READY,
        NotSaid::Asks => "The agent asks something first. The message was not sent.",
        NotSaid::Taken => "Somebody was typing in the terminal. The message was not sent.",
        NotSaid::NoAnswer => "The terminal did not answer. The message was not sent.",
        NotSaid::Refused => "The terminal did not take the message.",
        NotSaid::Written => "The message stands in the terminal and was not sent.",
        NotSaid::Unsure => "The message may not have been sent. Look in the terminal.",
    })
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
    use crate::terminal::when_done::tests::{beat, later, rig, Rig, SID, TERM};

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
        due(&busy, 60, before.clone()).await;
        busy.refuses("launch", "must-not-be-asked");
        beat(&busy.state, SID, "prompt");
        let run = runs_through(&busy.state).await;
        assert_eq!(run.outcome, Outcome::Skipped);
        assert_eq!(run.term.as_deref(), Some(TERM));

        let late = rig().await;
        due(&late, 2 * 3600, before).await;
        late.refuses("launch", "must-not-be-asked");
        let run = runs_through(&late.state).await;
        assert_eq!(run.outcome, Outcome::Missed);
        assert_eq!(run.term.as_deref(), Some(TERM), "the next one looks at it");
        assert_eq!(told_term(&run), None, "it is not what went wrong");
    }

    /// Due now; the runner lists the terminal of the time before, with the
    /// session `SID` in it, and no beat of it was heard. `launch` is refused.
    async fn unheard(transcript: serde_json::Value) -> Rig {
        let rig = rig().await;
        due(
            &rig,
            60,
            serde_json::json!({"due_unix": 1, "outcome": "sent", "term": TERM}),
        )
        .await;
        rig.refuses("launch", "it-was-asked");
        let term = serde_json::json!({
            "id": TERM, "pane_pid": 7, "harness": "claude", "cwd": "/srv/demo", "session_id": SID,
        });
        rig.answers("list", &format!("[{term}]"));
        rig.answers("term_sessions", &format!("[{term}]"));
        let tail = serde_json::json!({
            "inode": 1, "size": 1, "start_offset": 0, "next_offset": 1,
            "truncated_restart": false, "lines": format!("{transcript}\n"),
        });
        rig.answers("fs_tail", &tail.to_string());
        rig
    }

    fn stops_for(reason: &str) -> serde_json::Value {
        serde_json::json!({"type": "assistant", "message": {"stop_reason": reason}})
    }

    async fn is_left_out(rig: &Rig, why: &str) {
        let run = runs_through(&rig.state).await;
        assert_eq!(run.outcome, Outcome::Skipped);
        assert_eq!(run.term.as_deref(), Some(TERM));
        let said = run.why.unwrap();
        assert!(said.contains(why), "{said}");
    }

    async fn is_started(rig: &Rig) {
        let run = runs_through(&rig.state).await;
        assert_eq!(run.outcome, Outcome::Refused, "the launch was asked for");
    }

    const BUSY: &str = "still works or asks";
    const UNKNOWN: &str = "could not tell";

    /// What the sweep after a start of the daemon makes of it: a row that waits.
    fn swept(rig: &Rig) {
        let live = &rig.state.live_registry;
        live.bind_attested(TERM, 7, SID, "claude", Some("/srv/demo"), now_unix())
            .unwrap();
    }

    #[tokio::test]
    async fn after_a_restart_one_that_works_or_asks_holds_the_next_back() {
        let rig = unheard(stops_for("tool_use")).await;
        is_left_out(&rig, BUSY).await;
        let rig = unheard(stops_for("tool_use")).await;
        swept(&rig);
        is_left_out(&rig, BUSY).await;
    }

    #[tokio::test]
    async fn after_a_restart_one_that_finished_does_not() {
        let rig = unheard(stops_for("end_turn")).await;
        is_started(&rig).await;
        let rig = unheard(stops_for("end_turn")).await;
        swept(&rig);
        is_started(&rig).await;
    }

    #[tokio::test]
    async fn the_beats_that_were_heard_are_believed() {
        let rig = unheard(stops_for("tool_use")).await;
        beat(&rig.state, SID, "turn_end");
        is_started(&rig).await;
    }

    #[tokio::test]
    async fn a_question_older_than_eight_hours_still_holds_it_back() {
        let rig = unheard(stops_for("tool_use")).await;
        let state = &rig.state;
        later(state, -9 * 3600);
        beat(state, SID, "prompt");
        beat(state, SID, "blocked");
        later(state, 9 * 3600);
        let row = state.live_registry.session_for_term(TERM, now_unix());
        assert!(row.is_none(), "it was silent for too long");
        is_left_out(&rig, BUSY).await;
    }

    #[tokio::test]
    async fn what_cannot_be_told_is_not_started() {
        let quiet = serde_json::json!({"type": "system"});
        is_left_out(&unheard(quiet).await, UNKNOWN).await;

        let rig = unheard(stops_for("end_turn")).await;
        rig.answers("term_sessions", &format!("[{{\"id\":\"{TERM}\"}}]"));
        is_left_out(&rig, UNKNOWN).await;

        for op in ["fs_tail", "list"] {
            let rig = unheard(stops_for("end_turn")).await;
            rig.refuses(op, "not-found");
            is_left_out(&rig, UNKNOWN).await;
        }

        let rig = unheard(stops_for("end_turn")).await;
        let row = format!("[{{\"id\":\"{TERM}\",\"stale\":true,\"unresponsive\":true}}]");
        rig.answers("list", &row);
        is_left_out(&rig, UNKNOWN).await;
    }

    #[tokio::test]
    async fn one_that_is_gone_holds_nothing_back() {
        for list in [
            "[]".to_string(),
            format!("[{{\"id\":\"{TERM}\",\"pane_dead\":true}}]"),
            format!("[{{\"id\":\"{TERM}\",\"stale\":true}}]"),
        ] {
            let rig = unheard(stops_for("tool_use")).await;
            rig.answers("list", &list);
            is_started(&rig).await;
        }
    }

    #[tokio::test]
    async fn a_runner_that_comes_up_late_is_asked_again() {
        let rig = unheard(stops_for("end_turn")).await;
        rig.is_silent("list");
        let up = async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            rig.answers("list", "[]");
        };
        tokio::join!(is_started(&rig), up);
    }

    #[tokio::test]
    async fn one_that_stays_silent_is_given_up() {
        let rig = unheard(stops_for("end_turn")).await;
        rig.is_silent("term_sessions");
        tokio::time::pause();
        is_left_out(&rig, "did not answer").await;
    }

    #[tokio::test]
    async fn one_cut_off_by_a_restart_is_told_and_not_started_again() {
        let rig = rig().await;
        let state = &rig.state;
        let cut = serde_json::json!({"due_unix": now_unix(), "outcome": "starting", "term": TERM});
        due(&rig, 60, cut).await;
        interrupted(state).await;
        let mut runs = JoinSet::new();
        pass(state, &mut runs).await;
        assert!(runs.is_empty());
        let run = items(state).await[0].last.clone().unwrap();
        assert_eq!(run.outcome, Outcome::Interrupted);
        assert_eq!(run.term.as_deref(), Some(TERM), "the next one looks at it");
        assert_eq!(told_term(&run), None);
    }
}
