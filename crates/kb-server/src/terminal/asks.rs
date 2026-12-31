//! Which questions of an agent are over, as its terminal shows it.
//!
//! Claude tells of a question and of no answer: its hooks speak again when the
//! approved tool has ended, minutes later, and never when nothing ran. The
//! screen of a VERIFIED terminal says it at once, for that one fact. It raises
//! no question, moves no holder and is kept nowhere: what is remembered here are
//! ids and times, and no text leaves this module.
//!
//! **Only a proof closes** ([`look_at`]): the box one types in is the last thing
//! on the screen and no prompt is there, in two reads at least [`BETWEEN`]
//! apart that both began after the question was heard of. A question whose prompt
//! was never seen has to be older than [`DRAWN_MS`] too: the program may not have
//! drawn it yet, and does not while somebody types or a permission hook of a
//! background agent waits ([`may_come`]). With more than one open, a prompt that says another question
//! closes the one that was seen before and is not said now.
//!
//! **What cannot be read closes nothing.** A screen that could not be read, or
//! shows neither for [`UNSURE_AFTER`], makes the row say that kb is not sure
//! (`asks_unsure`). So does a question of a session without a readable screen,
//! after [`UNSEEN_MS`], unless the program's own record still says that it waits
//! (`terminal::after_start`). A prompt that is cut is still a question. omp tells of
//! every answer itself and is never read here.
//!
//! **While the daemon holds a question** (`routes::dispatch_question`) its hook
//! waits BEFORE the dialog, so the screen shows none and proves nothing.
//!
//! The task sleeps while nobody asks. The routes that must not answer with an
//! old state take the same look themselves ([`settle`], [`settle_from`]).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio::sync::Notify;
use tokio::task::JoinSet;

use super::ask::{self, Prompt, Unseen};
use crate::live_asks::{AskWhich, OpenAsk};
use crate::live_registry::LiveRow;
use crate::routes::sessions::{blocked_claim_live, emit_asks};
use crate::routes::terms::screen_within;
use crate::state::KbHandles;

/// The two reads of a proof are at least this far apart.
const BETWEEN: Duration = Duration::from_millis(300);
/// How long one read may take.
const READ: Duration = Duration::from_secs(2);
/// Terminals that are looked at side by side.
const AT_ONCE: usize = 4;
/// A look this often while the newest question is younger than [`YOUNG_MS`]...
const OFTEN: Duration = Duration::from_secs(1);
/// ... and this often later.
const SELDOM: Duration = Duration::from_secs(3);
const YOUNG_MS: i64 = 10 * 60 * 1000;
/// Two more looks after somebody typed: the program draws what comes next.
const AFTER_INPUT: [Duration; 2] = [Duration::from_millis(300), Duration::from_millis(900)];
/// A question that was never seen may not be drawn yet for so long.
const DRAWN_MS: i64 = 3_000;
const DRAWN: Duration = Duration::from_secs(3);
/// A screen that shows neither a prompt nor the input box for this long.
const UNSURE_AFTER: Duration = Duration::from_secs(3);
/// A question of a session whose screen kb cannot read.
const UNSEEN_MS: i64 = 30_000;

/// Harnesses that tell of a question and not of its answer.
fn tells_no_answer(harness: &str) -> bool {
    matches!(harness, "claude" | "codex" | "grok")
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// When a terminal is looked at next.
#[derive(Debug, Default, Clone, Copy)]
struct Looks {
    last: Option<Instant>,
    soon: [Option<Instant>; 2],
}

impl Looks {
    fn due(&self, every: Duration) -> Option<Instant> {
        let turn = self.last.map(|at| at + every);
        // Never looked at: now.
        turn.map(|turn| self.soon.iter().flatten().fold(turn, |a, b| a.min(*b)))
    }

    fn began(&mut self, now: Instant) {
        self.last = Some(now);
        for soon in &mut self.soon {
            *soon = soon.filter(|at| *at > now);
        }
    }
}

/// A question the daemon holds before its dialog.
#[derive(Debug, Clone, Copy)]
struct Held {
    until_ms: i64,
    /// Its hook gave up at this time: the dialog comes now.
    gave_up_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hold {
    No,
    Held,
    /// The dialog may not be drawn yet.
    Opening,
}

type TermLocks = HashMap<String, Arc<tokio::sync::Mutex<()>>>;

/// See the module doc. In memory only.
#[derive(Debug, Default)]
pub(crate) struct AsksBook {
    wake: Notify,
    /// By terminal, those with an open question.
    looks: Mutex<HashMap<String, Looks>>,
    /// By session: since when its screen shows neither prompt nor input box.
    vague: Mutex<HashMap<String, Instant>>,
    /// By session.
    held: Mutex<HashMap<String, Held>>,
    /// One look at a terminal at a time.
    turns: Mutex<TermLocks>,
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl AsksBook {
    /// A question may have been raised.
    pub(crate) fn wake(&self) {
        self.wake.notify_one();
    }

    /// Something was typed into `term`: it may be the answer.
    pub(crate) fn typed(&self, term: &str) {
        let now = Instant::now();
        let mut g = locked(&self.looks);
        let Some(looks) = g.get_mut(term) else {
            return;
        };
        looks.soon[0].get_or_insert(now + AFTER_INPUT[0]);
        looks.soon[1] = Some(now + AFTER_INPUT[1]);
        drop(g);
        self.wake();
    }

    /// The daemon holds a question of `sid`, at most until `until_ms`.
    pub(crate) fn hold(&self, sid: &str, until_ms: i64) {
        let mut g = locked(&self.held);
        g.retain(|_, h| h.until_ms + DRAWN_MS > now_ms());
        let held = Held {
            until_ms,
            gave_up_ms: None,
        };
        g.insert(sid.to_string(), held);
    }

    /// Its hook waits no longer, and the dialog of the program opens.
    pub(crate) fn gave_up(&self, sid: &str) {
        if let Some(h) = locked(&self.held).get_mut(sid) {
            h.gave_up_ms.get_or_insert(now_ms());
        }
        self.wake();
    }

    /// The hook of a permission left without an answer. Where it held the
    /// dialog back, that opens now.
    pub(crate) fn opens(&self, sid: &str) {
        let now = now_ms();
        let mut g = locked(&self.held);
        g.retain(|_, h| h.until_ms + DRAWN_MS > now);
        g.entry(sid.to_string()).or_insert(Held {
            until_ms: now,
            gave_up_ms: Some(now),
        });
    }

    /// It has its answer, or its dialog was seen.
    pub(crate) fn release(&self, sid: &str) {
        locked(&self.held).remove(sid);
    }

    fn hold_of(&self, sid: &str, now_ms: i64) -> Hold {
        let Some(h) = locked(&self.held).get(sid).copied() else {
            return Hold::No;
        };
        let over = h.gave_up_ms.unwrap_or(h.until_ms).min(h.until_ms);
        if now_ms < over {
            Hold::Held
        } else if now_ms < over + DRAWN_MS {
            Hold::Opening
        } else {
            Hold::No
        }
    }

    /// Whether the screen of `sid` has shown nothing kb knows for long enough.
    fn is_vague(&self, sid: &str, vague: bool) -> bool {
        let mut g = locked(&self.vague);
        if !vague {
            g.remove(sid);
            return false;
        }
        let since = *g.entry(sid.to_string()).or_insert_with(Instant::now);
        since.elapsed() >= UNSURE_AFTER
    }

    fn turn_of(&self, term: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut g = locked(&self.turns);
        g.retain(|_, lock| Arc::strong_count(lock) > 1);
        g.entry(term.to_string()).or_default().clone()
    }
}

/// What a screen says of the open questions of a row.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Sight {
    /// A prompt, about these.
    Prompt(Vec<u64>),
    /// A part of a prompt.
    Cut,
    /// The box one types in, and no prompt.
    InputBox,
    Vague,
}

/// What a prompt on the screen would say of `q`.
fn words(q: &OpenAsk) -> impl Iterator<Item = &String> {
    let request = q.request.iter();
    request.flat_map(|r| [&r.summary, &r.question].into_iter().flatten())
}

fn sight(open: &[OpenAsk], found: &Result<Prompt, Unseen>, screen: Option<&str>) -> Sight {
    match (found, screen) {
        (Ok(prompt), _) => {
            // The only one there is, however the program words it.
            if let [one] = open {
                return Sight::Prompt(vec![one.id]);
            }
            let said = open.iter().filter(|q| words(q).any(|w| prompt.says(w)));
            Sight::Prompt(said.map(|q| q.id).collect())
        }
        (Err(Unseen::Cut), _) => Sight::Cut,
        (Err(Unseen::Nothing), Some(screen)) if ask::at_input_box(screen) => Sight::InputBox,
        (Err(Unseen::Nothing), _) => Sight::Vague,
    }
}

/// The questions that are over when a second look says the same. `began_ms`:
/// when this read began.
fn over(open: &[OpenAsk], sight: &Sight, began_ms: i64) -> Vec<u64> {
    let gone = |q: &&OpenAsk| {
        q.heard_ms < began_ms
            && match sight {
                Sight::InputBox => q.seen_on_screen || began_ms - q.heard_ms >= DRAWN_MS,
                // One without words (a form) may wait behind this prompt.
                Sight::Prompt(said) => {
                    !said.is_empty()
                        && q.seen_on_screen
                        && !said.contains(&q.id)
                        && words(q).next().is_some()
                }
                Sight::Cut | Sight::Vague => false,
            }
    };
    open.iter().filter(gone).map(|q| q.id).collect()
}

/// Whether the dialog of `q` may still be drawn although it was asked a while
/// ago: Claude keeps one back while somebody types in the input line, and that
/// of a background agent while its permission hook waits.
fn may_come(state: &KbHandles, term: &str, sid: &str, q: &OpenAsk) -> bool {
    !q.seen_on_screen
        && (state.terminals.operator_input.typed_within(term, DRAWN)
            || state
                .dispatch_start
                .perms
                .waits_for(sid, q, now_ms() / 1000))
}

/// [`over`], less the questions whose dialog is still to come.
fn over_in(state: &KbHandles, term: &str, row: &LiveRow, sight: &Sight, began_ms: i64) -> Vec<u64> {
    let open = row.asks.open();
    let mut gone = over(open, sight, began_ms);
    gone.retain(|id| {
        let q = open.iter().find(|q| q.id == *id);
        q.is_some_and(|q| !may_come(state, term, &row.session_id, q))
    });
    gone
}

/// Whether the program's own record said a moment ago that it waits: that is as
/// good as a screen.
fn on_record(row: &LiveRow, now_ms: i64) -> bool {
    let recorded = row.asks.shown().and_then(|q| q.recorded);
    recorded.is_some_and(|r| now_ms - r.seen_ms < UNSEEN_MS)
}

/// The session in `term` if its questions can be read there.
fn readable(state: &KbHandles, term: &str) -> Option<LiveRow> {
    let (row, _, _) = state
        .live_registry
        .session_for_term(term, now_ms() / 1000)?;
    (row.harness == "claude" && !row.asks.open().is_empty()).then_some(row)
}

/// The screen of `term`, and the prompt on it for the session of `row`.
fn found_on(
    state: &KbHandles,
    term: &str,
    row: &LiveRow,
    screen: Option<&str>,
    began: Instant,
) -> Result<Prompt, Unseen> {
    let found = ask::find(
        &row.harness,
        row.request.as_ref(),
        row.blocked_since_unix,
        screen.unwrap_or_default(),
    );
    if screen.is_some() {
        state.terminals.answers.saw(term, &found, began);
    }
    found
}

/// Judge `screen`, a read of `term` that began at `began_ms`, and take the
/// second one when it may prove something. `screen` is `None` for a read that
/// failed. Emits what changed.
async fn look_at(state: &Arc<KbHandles>, term: &str, began_ms: i64, screen: Option<String>) {
    let Some(row) = readable(state, term) else {
        return;
    };
    let sid = row.session_id.as_str();
    let book = &state.terminals.asks;
    let hold = book.hold_of(sid, began_ms);
    if hold == Hold::Held {
        return;
    }
    let passed = u64::try_from(now_ms() - began_ms).unwrap_or_default();
    let began = Instant::now().checked_sub(Duration::from_millis(passed + 1));
    let began = began.unwrap_or_else(Instant::now);
    let found = found_on(state, term, &row, screen.as_deref(), began);
    let first = sight(row.asks.open(), &found, screen.as_deref());
    let vague = book.is_vague(sid, first == Sight::Vague);
    let registry = &state.live_registry;
    let said = match &first {
        Sight::Prompt(said) => {
            book.release(sid);
            registry.screen_said(sid, Some(said), Some(false), began_ms / 1000)
        }
        Sight::Cut => registry.screen_said(sid, None, Some(false), began_ms / 1000),
        Sight::Vague if vague && !on_record(&row, began_ms) => {
            registry.screen_said(sid, None, Some(true), began_ms / 1000)
        }
        Sight::Vague | Sight::InputBox => None,
    };
    emit_asks(state, said.as_ref());
    let gone = over_in(state, term, &row, &first, began_ms);
    if gone.is_empty() || (first == Sight::InputBox && hold == Hold::Opening) {
        return;
    }
    tokio::time::sleep(BETWEEN).await;
    let began = Instant::now();
    let Some(screen) = screen_within(state, term, READ).await else {
        return;
    };
    let Some(again) = readable(state, term).filter(|r| r.session_id == sid) else {
        return;
    };
    let found = found_on(state, term, &again, Some(&screen), began);
    let second = sight(again.asks.open(), &found, Some(&screen));
    let still = over_in(state, term, &again, &second, began_ms);
    let ids: Vec<u64> = gone.into_iter().filter(|id| still.contains(id)).collect();
    // The daemon may have taken a question on meanwhile.
    if ids.is_empty() || book.hold_of(sid, now_ms()) != Hold::No {
        return;
    }
    let closed = registry.close_questions(sid, &AskWhich::Ids(ids), began_ms, now_ms());
    if closed.is_some() {
        tracing::debug!(term = %term, session = %sid, "a question was answered in its terminal");
    }
    emit_asks(state, closed.as_ref());
}

/// Whether the session in `term` still asks, for a caller that read `screen`
/// itself, beginning at `began_ms`. Costs nothing when nobody asks there.
pub(crate) async fn settle_from(
    state: &Arc<KbHandles>,
    term: &str,
    began_ms: i64,
    screen: Option<String>,
) {
    if readable(state, term).is_none() {
        return;
    }
    let turn = state.terminals.asks.turn_of(term);
    let _turn = turn.lock().await;
    look_at(state, term, began_ms, screen).await;
}

/// Before a writer refuses because the session in `term` asks: look whether it
/// still does.
pub(crate) async fn settle(state: &Arc<KbHandles>, term: &str) {
    let Some(row) = readable(state, term) else {
        return;
    };
    if state.terminals.asks.hold_of(&row.session_id, now_ms()) == Hold::Held {
        return;
    }
    let turn = state.terminals.asks.turn_of(term);
    let _turn = turn.lock().await;
    if readable(state, term).is_none() {
        return;
    }
    let began_ms = now_ms();
    let screen = screen_within(state, term, READ).await;
    look_at(state, term, began_ms, screen).await;
}

/// What the task does next: the terminals to look at, and when to come back.
fn plan(state: &KbHandles, busy: &HashSet<String>) -> (Vec<String>, Option<Duration>) {
    let (now, ms) = (Instant::now(), now_ms());
    let registry = &state.live_registry;
    let book = &state.terminals.asks;
    let mut due = Vec::new();
    let mut next: Option<Duration> = None;
    let mut later = |wait: Duration| next = Some(next.map_or(wait, |n| n.min(wait)));
    let mut watched = HashMap::new();
    let mut asking = HashSet::new();
    for (row, live) in registry.asking(ms / 1000) {
        if !blocked_claim_live(true, live) {
            continue;
        }
        let sid = row.session_id.as_str();
        asking.insert(row.session_id.clone());
        let hold = book.hold_of(sid, ms);
        let term = registry.term_for_session(sid, ms / 1000);
        let Some(term) = term.filter(|_| row.harness == "claude") else {
            let Some(shown) = row.asks.shown() else {
                continue;
            };
            if !tells_no_answer(&row.harness) || row.asks.unsure() {
                continue;
            }
            let seen_ms = shown.recorded.map_or(0, |r| r.seen_ms);
            let age = ms - shown.heard_ms.max(seen_ms);
            if hold == Hold::Held {
                later(SELDOM);
            } else if age >= UNSEEN_MS {
                let said = registry.screen_said(sid, None, Some(true), ms / 1000);
                emit_asks(state, said.as_ref());
            } else {
                later(Duration::from_millis(
                    u64::try_from(UNSEEN_MS - age).unwrap_or_default(),
                ));
            }
            continue;
        };
        let newest = row.asks.open().iter().map(|q| q.heard_ms).max();
        let young = newest.is_some_and(|at| ms - at < YOUNG_MS);
        let every = if young { OFTEN } else { SELDOM };
        let looks = locked(&book.looks).get(&term).copied().unwrap_or_default();
        watched.insert(term.clone(), looks);
        if hold == Hold::Held {
            later(OFTEN);
            continue;
        }
        match looks.due(every).filter(|at| *at > now) {
            Some(at) => later(at - now),
            // One look at a time: its end wakes the task.
            None if busy.contains(&term) => {}
            None => due.push(term),
        }
    }
    let mut g = locked(&book.looks);
    // What was typed while this ran is kept.
    g.retain(|term, _| watched.contains_key(term));
    for (term, looks) in watched {
        g.entry(term).or_insert(looks);
    }
    drop(g);
    locked(&book.vague).retain(|sid, _| asking.contains(sid));
    (due, next)
}

/// One look of the task.
async fn look(state: Arc<KbHandles>, term: String) -> String {
    let book = &state.terminals.asks;
    if let Some(looks) = locked(&book.looks).get_mut(&term) {
        looks.began(Instant::now());
    }
    let turn = book.turn_of(&term);
    // A route is looking already: what it finds is as good.
    if let Ok(_turn) = turn.try_lock() {
        let began_ms = now_ms();
        let screen = screen_within(&state, &term, READ).await;
        look_at(&state, &term, began_ms, screen).await;
    }
    term
}

/// The task that looks while somebody asks. It ends with the shutdown signal,
/// and its looks end with it.
pub(crate) fn spawn_task(state: Arc<KbHandles>) -> tokio::task::JoinHandle<()> {
    let mut shutdown = state.shutdown.subscribe();
    tokio::spawn(async move {
        let mut looking = JoinSet::new();
        let mut busy: HashSet<String> = HashSet::new();
        loop {
            let (due, mut next) = plan(&state, &busy);
            for term in due {
                if looking.len() >= AT_ONCE {
                    // The end of one of them wakes the task.
                    next = None;
                    break;
                }
                busy.insert(term.clone());
                looking.spawn(look(Arc::clone(&state), term));
                next = Some(next.map_or(OFTEN, |n| n.min(OFTEN)));
            }
            tokio::select! {
                _ = shutdown.wait_for(|&down| down) => break,
                _ = state.terminals.asks.wake.notified() => {}
                Some(done) = looking.join_next(), if !looking.is_empty() => match done {
                    Ok(term) => {
                        busy.remove(&term);
                    }
                    Err(_) => busy.clear(),
                },
                _ = tokio::time::sleep(next.unwrap_or_default()), if next.is_some() => {}
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::sessions::live::BlockedRequest;

    const T0: i64 = 1_000_000;

    fn q(id: u64, cmd: &str, heard_ms: i64, seen_on_screen: bool) -> OpenAsk {
        OpenAsk {
            id,
            agent: String::new(),
            call: None,
            tool: Some("Bash".to_string()),
            request: BlockedRequest::from_wire(&serde_json::json!({
                "kind": "permission", "tool": "Bash", "summary": cmd,
            })),
            reason: None,
            since_unix: heard_ms / 1000,
            at_ms: heard_ms,
            heard_ms,
            seen_on_screen,
            recorded: None,
        }
    }

    fn rule() -> String {
        "\u{2500}".repeat(40)
    }

    fn sees(open: &[OpenAsk], screen: &str) -> Sight {
        let found = ask::find("claude", None, None, screen);
        sight(open, &found, Some(screen))
    }

    fn prompt(cmd: &str) -> String {
        format!(
            "{}\n Bash command\n   {cmd}\n Do you want to proceed?\n \u{276f} 1. Yes\n   2. No\n",
            rule()
        )
    }

    #[test]
    fn a_screen_says_which_question_is_there_or_that_none_is() {
        let (a, b) = (
            q(1, "cargo build", T0, false),
            q(2, "cargo test", T0, false),
        );
        let both = [a.clone(), b];
        assert_eq!(sees(&both, &prompt("cargo test")), Sight::Prompt(vec![2]));
        assert_eq!(sees(&both, &prompt("ls")), Sight::Prompt(vec![]));
        // The only one there is, however the program words it.
        assert_eq!(sees(&[a], &prompt("ls")), Sight::Prompt(vec![1]));
        let input = format!("{0}\n\u{276f} \n{0}\n", rule());
        assert_eq!(sees(&both, &input), Sight::InputBox);
        // A prompt above the box is a prompt.
        let cut = format!("   2. No\n   3. Never\n{0}\n", rule());
        assert_ne!(sees(&both, &cut), Sight::InputBox);
        assert_eq!(sees(&both, "~\n~\n:q"), Sight::Vague);
        let unread = ask::find("claude", None, None, "");
        assert_eq!(sight(&both, &unread, None), Sight::Vague);
    }

    #[test]
    fn only_a_question_that_was_seen_or_is_old_enough_is_over() {
        let open = [
            q(1, "seen", T0, true),
            q(2, "young", T0, false),
            q(3, "asked during the read", T0 + 1_000, true),
        ];
        assert_eq!(over(&open, &Sight::InputBox, T0 + 1_000), [1]);
        assert_eq!(over(&open, &Sight::InputBox, T0 + DRAWN_MS), [1, 2, 3]);
        for sight in [Sight::Cut, Sight::Vague, Sight::Prompt(vec![])] {
            assert!(over(&open, &sight, T0 + 60_000).is_empty(), "{sight:?}");
        }
        // The next prompt is there: the one that stood there before is over, and
        // one that waits behind it is not.
        let next = Sight::Prompt(vec![3]);
        assert_eq!(over(&open, &next, T0 + 60_000), [1]);
        // A form that was seen says nothing one could look for: a permission may
        // stand in front of it.
        let mut form = q(4, "", T0, true);
        form.request = None;
        assert!(over(std::slice::from_ref(&form), &next, T0 + 60_000).is_empty());
        assert_eq!(over(&[form], &Sight::InputBox, T0 + 60_000), [4]);
    }

    #[test]
    fn a_key_brings_two_looks_and_the_first_is_not_put_off_by_more_keys() {
        let book = AsksBook::default();
        book.typed("t1");
        assert!(locked(&book.looks).is_empty(), "nobody asks there");
        let mut looks = Looks::default();
        assert!(looks.due(OFTEN).is_none(), "never looked at: now");
        let t = Instant::now();
        looks.began(t);
        assert_eq!(looks.due(OFTEN), Some(t + OFTEN));
        locked(&book.looks).insert("t1".to_string(), looks);
        book.typed("t1");
        let first = locked(&book.looks)["t1"].soon[0].unwrap();
        book.typed("t1");
        let looks = locked(&book.looks)["t1"];
        assert_eq!(looks.soon[0], Some(first));
        assert_eq!(looks.due(OFTEN), Some(first));
        assert!(looks.soon[1] > looks.soon[0]);
    }

    #[test]
    fn a_held_question_is_no_ones_to_close() {
        let book = AsksBook::default();
        let now = now_ms();
        assert_eq!(book.hold_of("s", now), Hold::No);
        book.hold("s", now + 60_000);
        assert_eq!(book.hold_of("s", now), Hold::Held);
        assert_eq!(book.hold_of("s", now + 60_001), Hold::Opening);
        assert_eq!(book.hold_of("s", now + 60_000 + DRAWN_MS), Hold::No);
        book.gave_up("s");
        assert_eq!(book.hold_of("s", now_ms()), Hold::Opening);
        book.release("s");
        assert_eq!(book.hold_of("s", now), Hold::No);
        // The hook of a permission left: its dialog may open now.
        book.opens("s");
        assert_eq!(book.hold_of("s", now_ms()), Hold::Opening);
        // It does not cut short what is held.
        book.hold("s", now_ms() + 60_000);
        book.opens("s");
        assert_eq!(book.hold_of("s", now_ms()), Hold::Held);
    }
}
