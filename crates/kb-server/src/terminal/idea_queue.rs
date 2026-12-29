//! The line of the ideas ([`super::ideas`]): what the operator put in it, kb starts
//! by itself, one after the other, each in a session of its own.
//!
//! It is the operator who starts them, in advance: only he puts an idea in line and
//! only he turns this on (both routes are of the terminal tier). An agent can write
//! an idea down and close one; the next one then has its turn.
//!
//! - **One at a time in a project.** The next idea of a project waits until the one
//!   before is closed (`kb idea done`, or the page) and its agent has finished the
//!   turn it closed it in. One that is not closed holds its project: the agent may
//!   have a question. The others go on.
//! - **At most `at_once` agents at work.** One that waits for an answer is not at
//!   work.
//! - **Not into trouble.** While memory is short, or an agent of the same tool stands
//!   still on a limit of its plan, nothing starts. Figures of a plan are not looked
//!   at: they are shown, never acted on.
//! - **Only in its hours**, when the operator set some ([`super::hours`]). Outside
//!   them nothing starts; what runs at their end goes on, and a press starts one at
//!   any time.
//! - **Once.** An idea is saved as taken before anything starts. A daemon that stops
//!   halfway starts nothing twice: the next one says that it was interrupted.
//! - **The launch** is that of `POST /api/terms`: the same checks, the same cap, the
//!   same audit line, under the name `idea-queue`. When it is refused, the idea goes
//!   to the end of the line and the next one is tried [`AGAIN_SECS`] later.
//! - **The session goes on by itself** after a limit or an error of the service
//!   ([`super::go_on`]): nobody is there to press the button.
//!
//! Why nothing starts now is a sentence in the list, held in memory only.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use kb_core::sessions::live::LiveState;
use kb_core::terminal_pause::wire::TermMemoryState;
use tokio::sync::Notify;
use tokio::task::JoinSet;

use super::hours::Hours;
use super::ideas::{self, Doc, IdeaQueue, IdeaStarted, IdeaState, Op, ProjectIdea};
use crate::state::KbHandles;

/// How often it looks whether something may start, beside each change of the list.
const LOOK: Duration = Duration::from_secs(60);
/// After a launch that was refused.
const AGAIN_SECS: i64 = 5 * 60;
/// An agent that has just been started counts as at work for this long, whatever is
/// known of it.
const FRESH_SECS: i64 = 3 * 60;
/// The turn in which an idea was closed is waited for no longer than this: the
/// operator may have given that agent other work.
const LAST_TURN_SECS: i64 = 15 * 60;

/// How long a limit whose end is not known is believed in.
const LIMIT_SECS: i64 = 5 * 3600;
const INTERRUPTED: &str =
    "The kb server was restarted while it started this. Look whether its terminal is open.";

/// Wakes the task when the ideas changed, and says why nothing starts.
#[derive(Debug, Default)]
pub(crate) struct IdeaQueueState {
    changed: Notify,
    now: Mutex<Now>,
}

#[derive(Debug, Default)]
struct Now {
    waits: Option<String>,
    /// Why the last launch was refused, and when the next one is tried.
    refused: Option<(String, i64)>,
}

impl IdeaQueueState {
    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn wake(&self) {
        self.changed.notify_one();
    }

    /// The operator pressed: what was refused is tried at once.
    pub(super) fn try_again(&self) {
        self.now().refused = None;
        self.wake();
    }

    pub(super) fn waits(&self) -> Option<String> {
        self.now().waits.clone()
    }

    /// True when it reads differently now.
    fn say(&self, waits: Option<String>) -> bool {
        let mut now = self.now();
        let differs = now.waits != waits;
        now.waits = waits;
        differs
    }
}

fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

/// The task that starts them. It ends with the shutdown signal, and what it was
/// starting then is found without a terminal by the next daemon.
pub(crate) fn spawn_task(state: Arc<KbHandles>) -> tokio::task::JoinHandle<()> {
    let mut shutdown = state.shutdown.subscribe();
    tokio::spawn(async move {
        interrupted(&state).await;
        // What the agents are doing is known from their first signs of life.
        tokio::select! {
            _ = shutdown.wait_for(|&down| down) => return,
            _ = tokio::time::sleep(LOOK) => {}
        }
        let mut runs = JoinSet::new();
        loop {
            let nap = pass(&state, &mut runs).await;
            tokio::select! {
                _ = shutdown.wait_for(|&down| down) => break,
                _ = state.terminals.idea_queue.changed.notified() => {}
                _ = tokio::time::sleep(nap.unwrap_or_default()), if nap.is_some() => {}
                Some(_) = runs.join_next() => {}
            }
        }
        runs.shutdown().await;
    })
}

fn of_line(idea: &ProjectIdea) -> Option<&IdeaStarted> {
    idea.started.as_ref().filter(|s| s.by_line)
}

/// What another daemon was starting when it stopped.
async fn interrupted(state: &Arc<KbHandles>) {
    let Ok(doc) = ideas::read(state).await else {
        return;
    };
    for idea in &doc.ideas {
        let cut = of_line(idea).filter(|s| s.term.is_empty() && s.unsent.is_none());
        if let (IdeaState::Started, Some(started)) = (idea.state, cut) {
            let told = IdeaStarted {
                unsent: Some(INTERRUPTED.to_string()),
                ..started.clone()
            };
            let _ = ideas::change(state, Op::Started(idea.id.clone(), told)).await;
        }
    }
}

/// Start what has its turn. How long until the next look; `None`: nothing waits.
async fn pass(state: &Arc<KbHandles>, runs: &mut JoinSet<()>) -> Option<Duration> {
    // A file that cannot be read says so to whoever opens the list.
    let doc = ideas::read(state).await.ok()?;
    let waiting = doc.queue.on && doc.line().next().is_some();
    let now = now_unix();
    let (next, waits) = if waiting {
        due(state, &doc, now).await
    } else {
        (Vec::new(), None)
    };
    if state.terminals.idea_queue.say(waits) {
        ideas::announce(state, doc.rev);
    }
    for idea in next {
        // Saved before anything starts. Whoever does not get it saved starts
        // nothing.
        let take = Op::Take(idea.id.clone(), now_unix());
        if !matches!(ideas::change(state, take).await, Ok(a) if a.changed) {
            continue;
        }
        let (owner, how) = (Arc::clone(state), doc.queue.clone());
        runs.spawn(async move { start(&owner, &idea, &how).await });
    }
    waiting.then(|| nap(&doc.queue, now))
}

/// How long until the next look: no longer than until the hours begin.
fn nap(queue: &IdeaQueue, now: i64) -> Duration {
    let Some((at, _)) = goes_on(queue, now) else {
        return LOOK;
    };
    let wait = u64::try_from(at - now).unwrap_or_default();
    Duration::from_secs(wait).clamp(Duration::from_secs(1), LOOK)
}

/// Outside the hours the operator set: when they begin, and what the clock shows
/// then.
fn goes_on(queue: &IdeaQueue, now: i64) -> Option<(i64, String)> {
    let set = queue.hours.as_ref()?;
    let hours = Hours::of(set.zone.as_deref(), set.from, set.to);
    if hours.end(now).is_some() {
        return None;
    }
    let at = hours.next_start(now)?;
    Some((at, hours.clock(at)?))
}

/// The ideas that have their turn, and why the first of the others has not.
async fn due(state: &Arc<KbHandles>, doc: &Doc, now: i64) -> (Vec<ProjectIdea>, Option<String>) {
    if let Some(why) = held(state, doc, now).await {
        return (Vec::new(), Some(why));
    }
    let most = usize::from(doc.queue.at_once);
    let mut busy = at_work(state, doc, now);
    let mut next: Vec<ProjectIdea> = Vec::new();
    let mut waits = None;
    for idea in doc.line() {
        let why = if busy >= most {
            Some(match most {
                1 => "An agent is at work, no more than one at a time.".to_string(),
                n => format!("{n} agents are at work, no more than that at a time."),
            })
        } else if next.iter().any(|n| n.project == idea.project) {
            Some(format!("One after the other in {}.", idea.project))
        } else {
            not_over(state, doc, &idea.project, now)
        };
        match why {
            None => {
                busy += 1;
                next.push(idea.clone());
            }
            Some(why) => waits = waits.or(Some(why)),
        }
    }
    (next, waits)
}

/// Why nothing at all may start now.
async fn held(state: &Arc<KbHandles>, doc: &Doc, now: i64) -> Option<String> {
    if !state.config.read().await.terminal.enabled() {
        return Some("The terminals are turned off.".to_string());
    }
    if let Some((_, clock)) = goes_on(&doc.queue, now) {
        return Some(format!("Outside its hours: it goes on at {clock}."));
    }
    let refused = state.terminals.idea_queue.now().refused.clone();
    if let Some((why, _)) = refused.filter(|(_, again)| now < *again) {
        return Some(why);
    }
    let announced = &state.terminals.pause.announced;
    let memory = *announced.lock().unwrap_or_else(|e| e.into_inner());
    if memory.is_some_and(|(level, ..)| level != TermMemoryState::Calm) {
        return Some("Memory is short.".to_string());
    }
    let same_tool = |term: &str| {
        let row = state.live_registry.session_for_term(term, now);
        row.is_some_and(|(r, _, _)| r.harness == doc.queue.harness)
    };
    let limits = state.terminals.go_on.on_a_limit(now, LIMIT_SECS);
    limits
        .iter()
        .any(|term| same_tool(term))
        .then(|| "A limit of the plan is reached.".to_string())
}

/// Whether the agent in `term` is at it. One that asks waits for the operator.
fn works(state: &KbHandles, term: &str, now: i64) -> bool {
    let gate = state.live_registry.term_gate(term, now);
    !gate.blocked && matches!(gate.state, Some(LiveState::Working | LiveState::Stalled))
}

/// How many of the agents that were started from the line are at work.
fn at_work(state: &KbHandles, doc: &Doc, now: i64) -> usize {
    let open = doc.ideas.iter().filter(|i| i.state == IdeaState::Started);
    open.filter_map(of_line)
        .filter(|s| {
            let began = s.unsent.is_none() && now - s.unix < FRESH_SECS;
            began || works(state, &s.term, now)
        })
        .count()
}

/// What of the line is not over yet in `project`.
fn not_over(state: &KbHandles, doc: &Doc, project: &str, now: i64) -> Option<String> {
    let here = || doc.ideas.iter().filter(|i| i.project == project);
    let is_open = |i: &&ProjectIdea| i.state == IdeaState::Started && of_line(i).is_some();
    if let Some(idea) = here().find(is_open) {
        return Some(format!("“{}” is not closed yet.", idea.title));
    }
    let (idea, last, done) = here()
        .filter_map(|i| Some((i, of_line(i)?, i.done_unix?)))
        .max_by_key(|(_, _, done)| *done)?;
    let finishes = now - done < LAST_TURN_SECS && works(state, &last.term, now);
    finishes.then(|| format!("The agent of “{}” still finishes its turn.", idea.title))
}

async fn start(state: &Arc<KbHandles>, idea: &ProjectIdea, how: &IdeaQueue) {
    let (id, cwd) = (&idea.id, idea.cwd.clone().unwrap_or_default());
    let model = how.model.clone();
    let opened = ideas::open_for(state, idea, &how.harness, model, cwd, "idea-queue").await;
    let term = match opened {
        Ok(term) => term,
        Err(why) => {
            tracing::info!(idea = %id, "no terminal started for an idea in line");
            let again = now_unix() + AGAIN_SECS;
            state.terminals.idea_queue.now().refused = Some((why, again));
            let _ = ideas::change(state, Op::Back(id.clone())).await;
            return;
        }
    };
    super::go_on::keep_on(state, &term).await;
    let started = IdeaStarted {
        term: term.clone(),
        unix: now_unix(),
        unsent: None,
        by_line: true,
    };
    let _ = ideas::change(state, Op::Started(id.clone(), started.clone())).await;
    let line = ideas::line_for(idea, true);
    let told = ideas::tell_first(state, id, &how.harness, &line, started).await;
    if told.is_err() {
        super::push::say_timer(state, &idea.title, Some(&term), true).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::ideas::{IdeaAdd, IdeaHours, IdeaQueueSet};
    use crate::terminal::when_done::tests::{beat, rig, Rig, SID, TERM};

    async fn does(rig: &Rig, op: Op) {
        ideas::change(&rig.state, op).await.unwrap();
    }

    /// An idea in line; its id.
    async fn in_line(rig: &Rig, project: &str, title: &str) -> String {
        let add = IdeaAdd {
            project: project.into(),
            title: title.into(),
            body: None,
            cwd: Some(format!("/srv/{project}")),
            by: None,
        };
        does(rig, Op::Add(add)).await;
        let doc = ideas::read(&rig.state).await.unwrap();
        let id = doc.ideas.last().unwrap().id.clone();
        does(rig, Op::Line(id.clone(), false)).await;
        id
    }

    async fn turned_on(rig: &Rig, at_once: u8) {
        turned_on_in(rig, at_once, None).await;
    }

    async fn turned_on_in(rig: &Rig, at_once: u8, hours: Option<IdeaHours>) {
        let set = IdeaQueueSet {
            on: true,
            at_once,
            harness: "claude".into(),
            model: None,
            hours,
        };
        does(rig, Op::Queue(set)).await;
    }

    /// As if the line had started `id` in `TERM` a while ago.
    async fn runs_since(rig: &Rig, id: &str, secs: i64) {
        does(rig, Op::Take(id.into(), 1)).await;
        let started = IdeaStarted {
            term: TERM.into(),
            unix: now_unix() - secs,
            unsent: None,
            by_line: true,
        };
        does(rig, Op::Started(id.into(), started)).await;
    }

    /// The titles that would start now, and why the next one would not.
    async fn turn(rig: &Rig) -> (Vec<String>, String) {
        turn_at(rig, now_unix()).await
    }

    async fn turn_at(rig: &Rig, now: i64) -> (Vec<String>, String) {
        let doc = ideas::read(&rig.state).await.unwrap();
        let (next, waits) = due(&rig.state, &doc, now).await;
        let titles = next.into_iter().map(|i| i.title).collect();
        (titles, waits.unwrap_or_default())
    }

    async fn idea(rig: &Rig, id: &str) -> ProjectIdea {
        let doc = ideas::read(&rig.state).await.unwrap();
        doc.ideas.into_iter().find(|i| i.id == id).unwrap()
    }

    #[tokio::test]
    async fn the_next_one_starts_and_its_agent_is_told() {
        let rig = rig().await;
        rig.answers("list", "[]");
        rig.answers("launch", &format!("{{\"id\":\"{TERM}\"}}"));
        let id = in_line(&rig, "demo", "One search").await;
        let mut runs = JoinSet::new();
        assert!(pass(&rig.state, &mut runs).await.is_none(), "it is off");
        turned_on(&rig, 2).await;
        beat(&rig.state, SID, "start");
        assert!(pass(&rig.state, &mut runs).await.is_some());
        assert!(
            pass(&rig.state, &mut runs).await.is_none(),
            "the line is empty"
        );
        assert_eq!(runs.len(), 1, "taken once");
        while let Some(done) = runs.join_next().await {
            done.unwrap();
        }
        let sent = rig.sent();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].contains("One search") && sent[0].contains(&format!("kb idea done {id}")));
        let started = idea(&rig, &id).await.started.unwrap();
        assert_eq!((started.term.as_str(), started.unsent), (TERM, None));
        let goes_on = rig.state.terminals.go_on.of(TERM);
        assert!(goes_on.is_some_and(|g| g.on), "nobody is there to press it");
    }

    #[tokio::test]
    async fn a_project_waits_until_the_one_before_is_closed_and_its_turn_over() {
        let rig = rig().await;
        let first = in_line(&rig, "demo", "First").await;
        in_line(&rig, "demo", "Second").await;
        in_line(&rig, "other", "Elsewhere").await;
        turned_on(&rig, 3).await;
        let (next, why) = turn(&rig).await;
        assert_eq!(next, ["First", "Elsewhere"]);
        assert_eq!(why, "One after the other in demo.");

        runs_since(&rig, &first, 3600).await;
        let (next, why) = turn(&rig).await;
        assert_eq!(next, ["Elsewhere"]);
        assert_eq!(why, "“First” is not closed yet.");

        beat(&rig.state, SID, "prompt");
        does(&rig, Op::State(first, IdeaState::Done)).await;
        let (next, why) = turn(&rig).await;
        assert_eq!(next, ["Elsewhere"]);
        assert!(why.contains("still finishes"), "{why}");

        beat(&rig.state, SID, "turn_end");
        assert_eq!(turn(&rig).await.0, ["Second", "Elsewhere"]);
    }

    #[tokio::test]
    async fn no_more_agents_work_at_a_time_than_he_said() {
        let rig = rig().await;
        let first = in_line(&rig, "one", "First").await;
        in_line(&rig, "two", "Second").await;
        turned_on(&rig, 1).await;
        assert_eq!(turn(&rig).await.0, ["First"]);
        runs_since(&rig, &first, 10).await;
        let (next, why) = turn(&rig).await;
        assert!(next.is_empty() && why.contains("no more than one"), "{why}");
        // It has been quiet for long: it waits for him, and the others go on.
        runs_since(&rig, &first, 3600).await;
        assert_eq!(turn(&rig).await.0, ["Second"]);
        beat(&rig.state, SID, "prompt");
        assert!(turn(&rig).await.0.is_empty());
        beat(&rig.state, SID, "blocked");
        assert_eq!(turn(&rig).await.0, ["Second"], "a question is no work");
    }

    #[tokio::test]
    async fn short_memory_or_a_limit_of_the_plan_holds_all() {
        let rig = rig().await;
        in_line(&rig, "demo", "First").await;
        turned_on(&rig, 1).await;
        let announced = &rig.state.terminals.pause.announced;
        *announced.lock().unwrap() = Some((TermMemoryState::Tight, "on", false, false));
        assert_eq!(turn(&rig).await, (vec![], "Memory is short.".into()));
        *announced.lock().unwrap() = Some((TermMemoryState::Calm, "on", false, false));

        beat(&rig.state, SID, "prompt");
        let failed = serde_json::json!({"why": "limit"});
        let failed = crate::terminal::go_on::Failed::from_wire(&failed, now_unix());
        let book = &rig.state.terminals.go_on;
        book.heard(TERM, SID, "turn_end", failed, now_unix());
        let (next, why) = turn(&rig).await;
        assert!(next.is_empty() && why.contains("limit"), "{why}");
        book.heard(TERM, SID, "prompt", None, now_unix() + 1);
        assert_eq!(turn(&rig).await.0, ["First"]);
    }

    fn at(rfc3339: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(rfc3339)
            .unwrap()
            .timestamp()
    }

    fn hours(from: i64, to: i64, zone: &str) -> Option<IdeaHours> {
        let of_day = |minutes: i64| u16::try_from(minutes.rem_euclid(1440)).unwrap();
        Some(IdeaHours {
            from: of_day(from),
            to: of_day(to),
            zone: Some(zone.into()),
        })
    }

    #[tokio::test]
    async fn outside_the_hours_nothing_starts_and_it_says_when_it_goes_on() {
        let rig = rig().await;
        in_line(&rig, "demo", "First").await;
        turned_on_in(&rig, 1, hours(23 * 60, 7 * 60, "Europe/Rome")).await;
        let later = "Outside its hours: it goes on at 23:00.";
        for (now, starts) in [
            ("2026-12-25T22:59:59+01:00", false),
            ("2026-12-25T23:00:00+01:00", true),
            ("2026-12-26T06:59:59+01:00", true),
            ("2026-12-26T07:00:00+01:00", false),
        ] {
            let (next, why) = turn_at(&rig, at(now)).await;
            assert_eq!(next.len(), usize::from(starts), "{now}");
            assert_eq!(why, if starts { "" } else { later }, "{now}");
        }
    }

    #[test]
    fn it_wakes_when_the_hours_begin_also_when_the_clock_changes() {
        let queue = |hours| IdeaQueue {
            hours,
            ..IdeaQueue::default()
        };
        let secs = |q: &IdeaQueue, now: &str| nap(q, at(now)).as_secs();
        let look = LOOK.as_secs();
        assert_eq!(secs(&queue(None), "2026-12-25T12:00:00+01:00"), look);
        let night = queue(hours(23 * 60, 7 * 60, "Europe/Rome"));
        assert_eq!(secs(&night, "2026-12-25T12:00:00+01:00"), look);
        assert_eq!(secs(&night, "2026-12-25T22:59:30+01:00"), 30);
        assert_eq!(secs(&night, "2026-12-25T23:00:00+01:00"), look);
        // The clock goes from 02:00 to 03:00: 02:30 is the moment it goes on.
        let late = queue(hours(2 * 60 + 30, 5 * 60, "Europe/Rome"));
        assert_eq!(secs(&late, "2026-03-29T01:59:50+01:00"), 10);
        let (_, clock) = goes_on(&late, at("2026-03-29T01:59:50+01:00")).unwrap();
        assert_eq!(clock, "03:00");
    }

    #[tokio::test]
    async fn a_pass_outside_the_hours_takes_nothing_and_leaves_alone_what_runs() {
        let rig = rig().await;
        rig.answers("list", "[]");
        rig.answers("launch", &format!("{{\"id\":\"{TERM}\"}}"));
        let runs_on = in_line(&rig, "one", "First").await;
        let second = in_line(&rig, "two", "Second").await;
        runs_since(&rig, &runs_on, 3600).await;
        // Whenever the test runs: hours that begin in 15 to 30 minutes.
        let quarter = now_unix() / 60 / 15 * 15;
        turned_on_in(&rig, 2, hours(quarter + 30, quarter + 60, "UTC")).await;
        let mut runs = JoinSet::new();
        assert!(pass(&rig.state, &mut runs).await.is_some());
        assert!(runs.is_empty() && rig.sent().is_empty());
        let waits = rig.state.terminals.idea_queue.waits();
        assert!(waits.is_some_and(|w| w.contains("goes on at")));
        assert_eq!(idea(&rig, &second).await.state, IdeaState::Open);
        let first = idea(&rig, &runs_on).await;
        assert_eq!(first.state, IdeaState::Started);

        turned_on_in(&rig, 2, hours(quarter, quarter + 60, "UTC")).await;
        pass(&rig.state, &mut runs).await;
        assert_eq!(runs.len(), 1, "now they are open");
    }

    #[tokio::test]
    async fn one_whose_launch_is_refused_goes_to_the_end_and_says_why() {
        let rig = rig().await;
        rig.answers("list", "[]");
        rig.refuses("launch", "bad-request");
        let first = in_line(&rig, "one", "First").await;
        let second = in_line(&rig, "two", "Second").await;
        turned_on(&rig, 1).await;
        let mut runs = JoinSet::new();
        pass(&rig.state, &mut runs).await;
        while let Some(done) = runs.join_next().await {
            done.unwrap();
        }
        let doc = ideas::read(&rig.state).await.unwrap();
        assert_eq!(doc.queue.ids, [second, first.clone()]);
        assert_eq!(idea(&rig, &first).await.state, IdeaState::Open);
        pass(&rig.state, &mut runs).await;
        assert!(runs.is_empty(), "not again at once");
        assert!(rig.state.terminals.idea_queue.waits().is_some());
        rig.state.terminals.idea_queue.try_again();
        assert_eq!(turn(&rig).await.0, ["Second"]);
    }

    #[tokio::test]
    async fn one_cut_off_by_a_restart_is_told_and_not_started_again() {
        let rig = rig().await;
        let id = in_line(&rig, "demo", "First").await;
        turned_on(&rig, 1).await;
        does(&rig, Op::Take(id.clone(), now_unix())).await;
        interrupted(&rig.state).await;
        let cut = idea(&rig, &id).await;
        assert_eq!(cut.state, IdeaState::Started);
        assert_eq!(cut.started.unwrap().unsent.as_deref(), Some(INTERRUPTED));
        let mut runs = JoinSet::new();
        pass(&rig.state, &mut runs).await;
        assert!(runs.is_empty());
    }
}
