//! A terminal that goes on by itself after its turn failed.
//!
//! A turn can end because a limit of the plan is reached or because the agent's
//! server fails. The agent then waits until somebody tells it to go on, for hours
//! when nobody looks. Its hook says that a turn ended so (`detail.failed` of the
//! `turn_end` beat: why, and until when the limit holds), and the row of every
//! terminal shows it.
//!
//! In a terminal where the operator turned "Go on by itself" on, the daemon
//! writes [`TEXT`] for him: after a limit when it is over, after a failure of the
//! server with growing pauses. It is his order, given in advance on a route only
//! he reaches (`PUT /api/terms/{id}/go-on`), and it is always this one text.
//!
//! - **Never on top of something.** It goes by the way of the first prompt of a
//!   timed launch ([`super::say`]): not while the agent asks something, not while
//!   a text may stand in the input line. Then it waits.
//! - **Not for ever.** [`LIMIT_WAITS`] and [`SERVER_WAITS`] end. A turn that went
//!   well, or in which the agent worked for a while, starts them anew. When they
//!   are used up, the operator's devices are told ([`super::push`]).
//! - **Whoever is faster.** Anything that starts a turn ends the wait.
//! - **Once.** That it was said is on disk before the first byte goes.
//! - **A restart of the machine** does not end the wait. It goes on when the
//!   operator opened the terminal again ([`super::restart`]).
//!
//! `<state>/term-go-on.json` (`kb-term-go-on/1`) keeps the switches and what each
//! terminal waits for, because a limit can last for days and the daemon is
//! restarted more often: ids, times and a closed word, no text of a session.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use kb_core::paths::KbPaths;
use kb_core::sessions::live::LiveState;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use super::binding::is_valid_term_id;
use super::gate::gate;
use super::push::{self, Kind};
use super::say::{free, say};
use crate::middleware::Identity;
use crate::state::KbHandles;

/// What the daemon writes.
pub(crate) const TEXT: &str = "Continue where you stopped.";
const SCHEMA: &str = "kb-term-go-on/1";
/// So long after the end of a limit: the clocks differ a little.
const AFTER_LIMIT_SECS: i64 = 60;
/// The pauses when the server failed.
const SERVER_WAITS: [i64; 5] = [60, 5 * 60, 15 * 60, 30 * 60, 3600];
/// The pauses when the end of a limit is not known. Together longer than the
/// windows of five hours that the plans have.
const LIMIT_WAITS: [i64; 5] = [1800, 3600, 2 * 3600, 3 * 3600, 4 * 3600];
/// A limit that ends later than this was read wrong.
const LIMIT_MAX_SECS: i64 = 8 * 86_400;
/// No turn began this long after the text: nobody took it.
const UNHEARD_SECS: i64 = 180;
/// The agent worked for so long after the text: what failed then is new.
const WORKED_SECS: i64 = 120;
/// When it cannot go now, and at the longest while one waits.
const LOOK: Duration = Duration::from_secs(30);
/// After a start of the daemon: what goes on already is heard of by then.
const HEAR_FIRST_SECS: i64 = 120;
/// Terminals remembered; over it the oldest is forgotten.
const TERMS_MAX: usize = 256;

// (Plain comments, not doc comments: ts-rs would copy a doc comment into the
// generated TS files.)

// Why a turn failed. `limit`: a limit of the plan or of the use is reached;
// `server`: the service failed or did not answer; `other`: nothing that passes by
// itself (no credit, a wrong key, an error of the request).
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TermStopWhy {
    Limit,
    Server,
    Other,
}

// `go_on` of a terminal's row: whether it goes on by itself, and how its last
// turn failed, for as long as the agent has not gone on since.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermGoOn {
    pub on: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub stop: Option<TermStop>,
}

// `until_unix`: when the limit or the outage ends, if the agent was told. `next_unix`: when kb
// tells it to go on; absent when it does not. `tries`: how often it has.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermStop {
    pub why: TermStopWhy,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub at_unix: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub until_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub next_unix: Option<i64>,
    pub tries: u32,
}

/// What the hook said of a failed turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Failed {
    why: TermStopWhy,
    until: Option<i64>,
}

impl Failed {
    /// `detail.failed` of a `turn_end` beat. A word it does not know is
    /// [`TermStopWhy::Other`]; an end that is over or too far away is not known.
    pub(crate) fn from_wire(value: &serde_json::Value, now: i64) -> Option<Self> {
        let why = value.get("why")?.as_str()?;
        let why = serde_json::from_value(why.into()).unwrap_or(TermStopWhy::Other);
        let until = value.get("until").and_then(serde_json::Value::as_i64);
        let until = until.filter(|u| *u > now && *u - now <= LIMIT_MAX_SECS);
        Some(Failed {
            why,
            until: until.filter(|_| why != TermStopWhy::Other),
        })
    }
}

/// What came after the text was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Since {
    Nothing,
    Began,
    Worked,
}

/// The turn that failed last.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Stop {
    session: String,
    why: TermStopWhy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    until: Option<i64>,
    at: i64,
    /// How often the text was written since a turn went well.
    #[serde(default)]
    tries: u32,
    /// When it was written, while no turn has ended since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    said: Option<(i64, Since)>,
    /// The text may stand in the input line: nothing goes behind it.
    #[serde(default)]
    stuck: bool,
}

impl Stop {
    /// When the text goes. `None`: it has gone, or it does not.
    fn next(&self) -> Option<i64> {
        if self.said.is_some() || self.stuck {
            return None;
        }
        let waits = match self.why {
            TermStopWhy::Limit => &LIMIT_WAITS,
            TermStopWhy::Server => &SERVER_WAITS,
            TermStopWhy::Other => return None,
        };
        let wait = waits.get(self.tries as usize)?;
        Some(self.until.map_or(self.at + wait, |u| u + AFTER_LIMIT_SECS))
    }

    /// Nobody took the text.
    fn unheard(&self, now: i64) -> bool {
        matches!(self.said, Some((at, Since::Nothing)) if now - at >= UNHEARD_SECS)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    term: String,
    on: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stop: Option<Stop>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Doc {
    schema: String,
    terms: Vec<Entry>,
}

/// How the last turn of a terminal ended, as far as a message about it goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ended {
    Well,
    /// It failed, and kb tells the agent to go on.
    GoesOn,
    /// It failed, and somebody has to look.
    Failed(TermStopWhy),
}

/// See the module doc.
#[derive(Debug, Default)]
pub(crate) struct GoOnBook {
    terms: Mutex<Vec<Entry>>,
    changed: Notify,
    /// Held while the file is written, so that the last one is the newest.
    file: tokio::sync::Mutex<()>,
}

impl GoOnBook {
    fn terms(&self) -> MutexGuard<'_, Vec<Entry>> {
        self.terms.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Change what is known of `term`. True when its row reads differently now.
    fn change(&self, term: &str, f: impl FnOnce(&mut Entry)) -> bool {
        let mut all = self.terms();
        let at = all.iter().position(|e| e.term == term);
        let before = at.map(|i| all[i].clone());
        let mut entry = before.clone().unwrap_or(Entry {
            term: term.to_string(),
            on: false,
            stop: None,
        });
        f(&mut entry);
        let differs = before.as_ref().and_then(view) != view(&entry);
        // Also what no row shows: that the agent went on, or that a turn ended.
        let moved = before.as_ref() != Some(&entry);
        let empty = !entry.on && entry.stop.is_none();
        match at {
            Some(i) if empty => {
                all.remove(i);
            }
            Some(i) => all[i] = entry,
            None if empty => {}
            None => {
                if all.len() >= TERMS_MAX {
                    all.remove(0);
                }
                all.push(entry);
            }
        }
        drop(all);
        if moved {
            self.changed.notify_one();
        }
        differs
    }

    /// A beat of `session` in `term`, sent at `at`. True when the row of the
    /// terminal reads differently now.
    pub(crate) fn heard(
        &self,
        term: &str,
        session: &str,
        event: &str,
        failed: Option<Failed>,
        at: i64,
    ) -> bool {
        self.change(term, |entry| {
            let known = entry.stop.take().filter(|s| s.session == session);
            // Told late: it was before the turn that failed.
            if known.as_ref().is_some_and(|s| at < s.at) {
                entry.stop = known;
                return;
            }
            entry.stop = match (event, failed) {
                ("turn_end", Some(f)) => {
                    // The same trouble as before the text, unless the agent
                    // worked in between. Without a text somebody else went on.
                    let same = known
                        .filter(|s| matches!(s.said, Some((_, since)) if since != Since::Worked));
                    Some(Stop {
                        session: session.to_string(),
                        why: f.why,
                        until: f.until,
                        at,
                        tries: same.map_or(0, |s| s.tries),
                        said: None,
                        stuck: false,
                    })
                }
                ("turn_end" | "end", _) => None,
                ("start" | "prompt" | "tool", _) => match known {
                    // A tool of the turn that failed, in the same second.
                    Some(s) if s.at == at && event == "tool" => Some(s),
                    Some(mut s) if s.said.is_some() => {
                        s.said = s.said.map(|(said, since)| {
                            let worked = event == "tool" && at - said >= WORKED_SECS;
                            match since {
                                Since::Worked => (said, since),
                                _ if worked => (said, Since::Worked),
                                _ => (said, Since::Began),
                            }
                        });
                        Some(s)
                    }
                    _ => None,
                },
                _ => known,
            };
        })
    }

    /// The operator's switch.
    fn set(&self, term: &str, on: bool) -> bool {
        self.change(term, |entry| {
            entry.on = on;
            // He turns it on under a turn that failed: from the start again.
            if let Some(stop) = entry.stop.as_mut().filter(|_| on) {
                stop.tries = 0;
                stop.stuck = false;
            }
        })
    }

    /// The row's `go_on`; `None` when there is nothing to say.
    pub(crate) fn of(&self, term: &str) -> Option<TermGoOn> {
        self.terms().iter().find(|e| e.term == term).and_then(view)
    }

    /// Whether kb is going to tell the agent in `term` to go on.
    pub(crate) fn waits_for(&self, term: &str) -> bool {
        self.ended(term) == Ended::GoesOn
    }

    /// Whether the last turn in `term` failed and none began since.
    pub(super) fn has_failed(&self, term: &str) -> bool {
        self.ended(term) != Ended::Well
    }

    /// The terminals whose agent stands still on a limit of its plan. One whose end
    /// is not known is believed in for `unknown` seconds.
    pub(super) fn on_a_limit(&self, now: i64, unknown: i64) -> Vec<String> {
        let stands = |s: &Stop| {
            s.why == TermStopWhy::Limit
                && s.said.is_none()
                && s.until.unwrap_or(s.at + unknown) > now
        };
        let all = self.terms();
        let limits = all.iter().filter(|e| e.stop.as_ref().is_some_and(stands));
        limits.map(|e| e.term.clone()).collect()
    }

    pub(super) fn ended(&self, term: &str) -> Ended {
        let all = self.terms();
        let entry = all.iter().find(|e| e.term == term);
        match entry.and_then(|e| Some((e.on, e.stop.as_ref()?))) {
            None => Ended::Well,
            Some((_, stop)) if stop.said.is_some() => Ended::Well,
            Some((true, stop)) if stop.next().is_some() => Ended::GoesOn,
            Some((_, stop)) => Ended::Failed(stop.why),
        }
    }

    /// The terminals whose text is due, and the ones where nobody took it.
    fn due(&self, now: i64) -> Vec<(String, Stop)> {
        let all = self.terms();
        let on = all.iter().filter(|e| e.on);
        on.filter_map(|e| Some((e.term.clone(), e.stop.clone()?)))
            .filter(|(_, s)| s.unheard(now) || s.next().is_some_and(|at| at <= now))
            .collect()
    }

    /// How long until the next look. `None`: nothing waits.
    fn nap(&self, now: i64) -> Option<Duration> {
        let all = self.terms();
        let stops = all.iter().filter(|e| e.on).filter_map(|e| e.stop.as_ref());
        let at = |s: &Stop| match s.said {
            Some((said, Since::Nothing)) => Some(said + UNHEARD_SECS),
            _ => s.next(),
        };
        let soonest = stops.filter_map(at).min()?;
        let left = u64::try_from(soonest - now).ok().filter(|s| *s > 0);
        // One that is due already could not go: a look later.
        Some(left.map_or(LOOK, |s| Duration::from_secs(s).min(LOOK)))
    }

    /// What the daemon before this one knew. What was heard since counts.
    fn load(&self, doc: Doc) {
        let mut all = self.terms();
        for entry in doc.terms {
            match all.iter_mut().find(|e| e.term == entry.term) {
                Some(known) => known.on |= entry.on,
                None => all.push(entry),
            }
        }
    }
}

/// What the row says. One that was told to go on has not stopped any more.
fn view(entry: &Entry) -> Option<TermGoOn> {
    let stop = entry.stop.as_ref().filter(|s| s.said.is_none());
    (entry.on || stop.is_some()).then(|| TermGoOn {
        on: entry.on,
        stop: stop.map(|s| TermStop {
            why: s.why,
            at_unix: s.at,
            until_unix: s.until,
            next_unix: s.next().filter(|_| entry.on),
            tries: s.tries,
        }),
    })
}

fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

fn read(paths: &KbPaths) -> Option<Doc> {
    let bytes = std::fs::read(paths.term_go_on_file()).ok()?;
    match serde_json::from_slice::<Doc>(&bytes) {
        Ok(doc) if doc.schema == SCHEMA => Some(doc),
        _ => {
            tracing::warn!("term-go-on.json cannot be read; it is written anew");
            None
        }
    }
}

async fn save(state: &Arc<KbHandles>) -> bool {
    let book = &state.terminals.go_on;
    let _order = book.file.lock().await;
    let doc = Doc {
        schema: SCHEMA.to_string(),
        terms: book.terms().clone(),
    };
    let paths = Arc::clone(&state.paths);
    let written = tokio::task::spawn_blocking(move || {
        let bytes = serde_json::to_vec(&doc).unwrap_or_default();
        kb_core::fsx::write_atomic_private(&paths.term_go_on_file(), &bytes)
    })
    .await;
    let written = matches!(written, Ok(Ok(())));
    if !written {
        tracing::warn!("term-go-on.json could not be written");
    }
    written
}

/// The task that tells them to go on. It ends with the shutdown signal.
pub(crate) fn spawn_task(state: Arc<KbHandles>) -> tokio::task::JoinHandle<()> {
    let mut shutdown = state.shutdown.subscribe();
    tokio::spawn(async move {
        let paths = Arc::clone(&state.paths);
        let known = tokio::task::spawn_blocking(move || read(&paths)).await;
        let book = &state.terminals.go_on;
        if let Ok(Some(doc)) = known {
            book.load(doc);
        }
        let hears_until = now_unix() + HEAR_FIRST_SECS;
        loop {
            let nap = book.nap(now_unix());
            let changed = tokio::select! {
                _ = shutdown.wait_for(|&down| down) => break,
                _ = book.changed.notified() => true,
                _ = tokio::time::sleep(nap.unwrap_or_default()), if nap.is_some() => false,
            };
            if changed {
                save(&state).await;
            } else if now_unix() >= hears_until {
                pass(&state).await;
            }
        }
    })
}

/// Tell every terminal that is due to go on.
async fn pass(state: &Arc<KbHandles>) {
    if !state.config.read().await.terminal.enabled() {
        return;
    }
    for (term, stop) in state.terminals.go_on.due(now_unix()) {
        if *state.shutdown.borrow() {
            return;
        }
        let gave_up = tell(state, &term, stop).await;
        if let Some(why) = gave_up {
            push::say_of_terminal(state, kind_of(why), &term, now_unix()).await;
        }
    }
}

pub(super) fn kind_of(why: TermStopWhy) -> Kind {
    match why {
        TermStopWhy::Limit => Kind::Limit,
        TermStopWhy::Server | TermStopWhy::Other => Kind::Failed,
    }
}

/// One terminal. Returns why its turn had failed when this was the last try.
async fn tell(state: &Arc<KbHandles>, term: &str, stop: Stop) -> Option<TermStopWhy> {
    let book = &state.terminals.go_on;
    let now = now_unix();
    let put = |to: Option<Stop>| {
        // Only over what was judged: the agent may have gone on meanwhile.
        let from = book.terms().iter().find(|e| e.term == term).cloned();
        let same = from.is_some_and(|e| e.on && e.stop.as_ref() == Some(&stop));
        if same && book.change(term, |e| e.stop = to) {
            super::events::emit_row_changed(state, term);
        }
        same
    };
    let gave_up = |to: &Stop| to.next().is_none().then_some(to.why);
    if stop.unheard(now) {
        let to = Stop {
            at: now,
            said: None,
            ..stop.clone()
        };
        let last = gave_up(&to);
        return if put(Some(to)) { last } else { None };
    }
    let ended = &state.terminals.ended;
    let closed = ended
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .contains(term);
    if closed && super::restart::may_come_back(state, term) {
        // The machine went, not the operator: it waits until he opens it again.
        return None;
    }
    let gate = state.live_registry.term_gate(term, now);
    let other = gate.bound.is_some_and(|sid| sid != stop.session);
    if closed || other {
        put(None);
        return None;
    }
    let works = matches!(gate.state, Some(LiveState::Working | LiveState::Stalled))
        && !super::restart::has_only_returned(state, term);
    let busy = super::pause::is_busy(state, term) || state.terminals.when_done.sends_to(term);
    if works || busy || free(state, term).is_err() {
        return None;
    }
    let said = Stop {
        until: None,
        tries: stop.tries + 1,
        said: Some((now, Since::Nothing)),
        ..stop.clone()
    };
    if !put(Some(said.clone())) || !save(state).await {
        return None;
    }
    let how = say(state, term, TEXT).await;
    tracing::info!(term = %term, tries = said.tries, outcome = ?how, "go on by itself");
    let why = how.err()?;
    let to = if why.left_no_trace() {
        stop.clone()
    } else {
        Stop {
            said: None,
            stuck: true,
            ..said.clone()
        }
    };
    let last = gave_up(&to);
    let back = book.change(term, |e| {
        if e.stop.as_ref() == Some(&said) {
            e.stop = Some(to);
        }
    });
    if back {
        super::events::emit_row_changed(state, term);
    }
    last.filter(|_| back)
}

/// kb started the agent in `term` with nobody there: it goes on by itself.
pub(super) async fn keep_on(state: &Arc<KbHandles>, term: &str) {
    if state.terminals.go_on.set(term, true) {
        super::events::emit_row_changed(state, term);
        save(state).await;
    }
}

async fn switch(
    state: Arc<KbHandles>,
    identity: Identity,
    headers: HeaderMap,
    id: String,
    on: bool,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !is_valid_term_id(&id) {
        return super::prompts::bad_request("invalid terminal id");
    }
    if state.terminals.go_on.set(&id, on) {
        super::events::emit_row_changed(&state, &id);
        if !save(&state).await {
            return super::prompts::problem(
                "urn:kb:errors:go-on-io",
                StatusCode::INTERNAL_SERVER_ERROR,
                "Internal Server Error",
                "This could not be saved: after a restart of kb it is as before.",
            );
        }
    }
    super::prompts::no_store(StatusCode::NO_CONTENT.into_response())
}

/// `PUT /api/terms/{id}/go-on` — go on by itself after a turn that failed.
pub async fn turn_on(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response<Body> {
    switch(state, identity, headers, id, true).await
}

/// `DELETE /api/terms/{id}/go-on`.
pub async fn turn_off(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response<Body> {
    switch(state, identity, headers, id, false).await
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::terminal::when_done::tests::{beat, rig, Rig, SID, TERM};

    const LIMIT: Failed = Failed {
        why: TermStopWhy::Limit,
        until: None,
    };
    const SERVER: Failed = Failed {
        why: TermStopWhy::Server,
        until: None,
    };

    fn next(book: &GoOnBook) -> Option<i64> {
        book.of(TERM)?.stop?.next_unix
    }

    fn fails(book: &GoOnBook, how: Failed, at: i64) {
        book.heard(TERM, SID, "turn_end", Some(how), at);
    }

    /// As if the text had been written at `at`.
    fn says(book: &GoOnBook, at: i64) {
        book.change(TERM, |e| {
            let stop = e.stop.as_mut().unwrap();
            stop.tries += 1;
            stop.said = Some((at, Since::Nothing));
        });
    }

    #[test]
    fn the_hooks_word_is_read_strictly() {
        let read = |v: serde_json::Value| Failed::from_wire(&v, 1_000);
        let limit = |until| {
            Some(Failed {
                why: TermStopWhy::Limit,
                until,
            })
        };
        let json = serde_json::json!({"why": "limit", "until": 5_000});
        assert_eq!(read(json), limit(Some(5_000)));
        for until in [999, 1_000 + LIMIT_MAX_SECS + 1] {
            let json = serde_json::json!({"why": "limit", "until": until});
            assert_eq!(read(json), limit(None), "{until}");
        }
        let later = read(serde_json::json!({"why": "a later word", "until": 5_000})).unwrap();
        assert_eq!((later.why, later.until), (TermStopWhy::Other, None));
        for bad in [
            serde_json::json!({}),
            serde_json::json!({"why": 7}),
            true.into(),
        ] {
            assert_eq!(read(bad), None);
        }
    }

    #[test]
    fn it_goes_on_when_the_limit_is_over_and_only_where_it_is_turned_on() {
        let book = GoOnBook::default();
        let limit = Failed {
            until: Some(9_000),
            ..LIMIT
        };
        fails(&book, limit, 1_000);
        let shown = book.of(TERM).unwrap();
        assert_eq!((shown.on, next(&book)), (false, None));
        assert_eq!(shown.stop.unwrap().until_unix, Some(9_000));
        assert_eq!(book.ended(TERM), Ended::Failed(TermStopWhy::Limit));
        assert!(book.due(99_000).is_empty());

        book.set(TERM, true);
        assert_eq!(next(&book), Some(9_000 + AFTER_LIMIT_SECS));
        assert_eq!(book.ended(TERM), Ended::GoesOn);
        assert!(book.due(9_000).is_empty());
        assert_eq!(book.due(9_060).len(), 1);

        fails(
            &book,
            Failed {
                why: TermStopWhy::Other,
                until: None,
            },
            10_000,
        );
        assert_eq!(next(&book), None);
        assert_eq!(book.ended(TERM), Ended::Failed(TermStopWhy::Other));
    }

    #[test]
    fn the_pauses_grow_and_end_unless_the_agent_worked_in_between() {
        let book = GoOnBook::default();
        book.set(TERM, true);
        let mut at = 1_000;
        for wait in SERVER_WAITS {
            fails(&book, SERVER, at);
            assert_eq!(next(&book), Some(at + wait));
            says(&book, at + wait);
            assert_eq!(book.of(TERM).unwrap().stop, None, "it goes on");
            book.heard(TERM, SID, "prompt", None, at + wait + 1);
            at += wait + 5;
        }
        fails(&book, SERVER, at);
        assert_eq!(next(&book), None);
        assert_eq!(book.ended(TERM), Ended::Failed(TermStopWhy::Server));
        // He turns it on again under it: once more from the start.
        book.set(TERM, true);
        assert_eq!(next(&book), Some(at + SERVER_WAITS[0]));

        says(&book, at);
        book.heard(TERM, SID, "tool", None, at + WORKED_SECS);
        fails(&book, SERVER, at + 500);
        assert_eq!(next(&book), Some(at + 500 + SERVER_WAITS[0]));
    }

    #[test]
    fn whoever_goes_on_ends_the_wait_and_an_old_beat_does_not() {
        for (session, event) in [
            (SID, "prompt"),
            (SID, "end"),
            (SID, "turn_end"),
            ("s2", "start"),
        ] {
            let book = GoOnBook::default();
            book.set(TERM, true);
            fails(&book, SERVER, 1_000);
            assert!(
                !book.heard(TERM, SID, "tool", None, 1_000),
                "of the same turn"
            );
            assert!(!book.heard(TERM, SID, event, None, 999));
            assert!(next(&book).is_some());
            assert!(book.heard(TERM, session, event, None, 1_001), "{event}");
            assert_eq!(
                book.of(TERM),
                Some(TermGoOn {
                    on: true,
                    stop: None
                })
            );
        }
    }

    /// The turn in [`TERM`] failed, and it is time to say it again.
    pub(in crate::terminal) fn is_due(state: &KbHandles) {
        state.terminals.go_on.set(TERM, true);
        fails(&state.terminals.go_on, SERVER, now_unix() - 3_600);
    }

    pub(in crate::terminal) async fn passes(state: &Arc<KbHandles>) {
        pass(state).await;
    }

    async fn stopped(rig: &Rig) {
        rig.state.terminals.go_on.set(TERM, true);
        beat(&rig.state, SID, "turn_end");
        fails(&rig.state.terminals.go_on, SERVER, now_unix() - 3_600);
    }

    #[tokio::test]
    async fn it_is_said_once_and_again_when_nobody_took_it() {
        let rig = rig().await;
        let book = &rig.state.terminals.go_on;
        stopped(&rig).await;
        pass(&rig.state).await;
        pass(&rig.state).await;
        assert_eq!(rig.sent(), ["Continue where you stopped.!"]);
        // Another daemon knows it, and tells nothing before it has heard who goes on.
        let doc = read(&rig.state.paths).unwrap();
        assert_eq!(doc.terms, *book.terms());
        let next_daemon = GoOnBook::default();
        next_daemon.load(doc);
        assert!(next_daemon.due(now_unix()).is_empty());

        book.change(TERM, |e| {
            let said = &mut e.stop.as_mut().unwrap().said;
            *said = Some((now_unix() - UNHEARD_SECS, Since::Nothing));
        });
        pass(&rig.state).await;
        assert_eq!(rig.sent().len(), 1);
        let at = now_unix() + SERVER_WAITS[1];
        assert!(next(book).is_some_and(|n| (at - 5..=at).contains(&n)));
    }

    #[tokio::test]
    async fn it_waits_while_the_agent_asks_or_the_terminal_does_not_take_it() {
        let rig = rig().await;
        let book = &rig.state.terminals.go_on;
        stopped(&rig).await;
        beat(&rig.state, SID, "blocked");
        pass(&rig.state).await;
        assert!(rig.sent().is_empty() && book.waits_for(TERM));
        beat(&rig.state, SID, "turn_end");
        rig.refuses("viewer_open", "no-session");
        pass(&rig.state).await;
        assert!(rig.sent().is_empty() && book.waits_for(TERM));
        assert_eq!(book.of(TERM).unwrap().stop.unwrap().tries, 0);
    }

    #[tokio::test]
    async fn a_turn_that_a_person_stopped_did_not_fail() {
        use crate::terminal::when_done::tests::hears;
        let rig = rig().await;
        let state = &rig.state;
        hears(state, "prompt", serde_json::Value::Null).await;
        let both = serde_json::json!({"stopped": true, "failed": {"why": "other"}});
        hears(state, "turn_end", both).await;
        assert!(!state.terminals.go_on.has_failed(TERM));
    }

    /// The whole way: the beat, the row of the terminal, a queued message.
    #[tokio::test]
    async fn a_failed_turn_is_on_the_row_and_holds_what_waits_for_its_end() {
        use crate::terminal::when_done::tests::{arm, hears, stands, turn_settles};
        let rig = rig().await;
        let state = &rig.state;
        hears(state, "prompt", serde_json::Value::Null).await;
        let item = arm(state, "and now the tests").await;
        let failed = serde_json::json!({"failed": {"why": "limit"}});
        hears(state, "turn_end", failed).await;
        turn_settles(state);
        crate::terminal::when_done::pass(state).await;
        assert!(rig.sent().is_empty());
        let why = Some(crate::terminal::prompts::WhenDoneWhy::Stopped);
        assert_eq!(stands(state, &item).1, why);
        let stop = state.terminals.go_on.of(TERM).unwrap().stop.unwrap();
        assert_eq!((stop.why, stop.next_unix), (TermStopWhy::Limit, None));

        hears(state, "prompt", serde_json::Value::Null).await;
        assert_eq!(state.terminals.go_on.of(TERM), None);
        hears(state, "turn_end", serde_json::Value::Null).await;
        turn_settles(state);
        crate::terminal::when_done::pass(state).await;
        assert_eq!(rig.sent(), ["and now the tests!"]);
    }

    #[tokio::test]
    async fn another_session_in_the_terminal_is_not_told() {
        let rig = rig().await;
        stopped(&rig).await;
        // A little later: of two beats in one second it is not told which is newer.
        crate::terminal::when_done::tests::turn_settles(&rig.state);
        beat(&rig.state, "s2", "start");
        pass(&rig.state).await;
        assert!(rig.sent().is_empty());
        let shown = rig.state.terminals.go_on.of(TERM).unwrap();
        assert_eq!((shown.on, shown.stop), (true, None));
    }
}
