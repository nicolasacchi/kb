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
//! with `ended.reason` `host_restart` and its resume; nothing starts by itself.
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
use kb_core::terminal_pause::open::{lost_rows, Boot, OpenSet, OpenTerm};
use kb_core::terminal_pause::wire::{TermEndReason, TermEndedBy};

use crate::routes::terms::{parse_term_items, TermItem};
use crate::state::KbHandles;
use crate::terminal::events;
use crate::terminal::groups::{self, Listed};
use crate::terminal::pause::{self, RunnerRowFacts};
use crate::terminal::wire::RunnerRequest;

/// How old the file may be while something runs.
const WRITE_SECS: i64 = 60;
/// How old the newest list may be before the daemon asks for one itself.
const LIST_SECS: i64 = 600;
/// Between two tries: after a restart the runner comes up when it comes up.
const RETRY_SECS: i64 = 15;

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
    ids: HashSet<String>,
    running: Vec<Held>,
    /// Listed and over; `true`: its holder went too.
    over: HashMap<String, bool>,
}

/// The daemon's memory of what runs.
#[derive(Debug, Default)]
pub(crate) struct OpenState {
    seen: Mutex<Option<Seen>>,
    /// Something changed since the last write: do not wait for the minute.
    changed: AtomicBool,
    /// What the file says.
    note: Mutex<Option<Arc<OpenSet>>>,
    memo: tokio::sync::Mutex<Memo>,
}

#[derive(Debug, Default)]
struct Memo {
    /// This boot and the time of the first tick.
    began: Option<(Boot, i64)>,
    /// The file is from before a restart and was not worked through yet.
    restarted: bool,
    ask_at: i64,
    write_at: i64,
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
        ids: items.iter().map(|i| i.id.clone()).collect(),
        over: items
            .iter()
            .filter(|i| is_over(i, facts))
            .map(|i| (i.id.clone(), i.stale))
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
                    over: false,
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

/// The set to write. `session` is the verified binding; an idle session has
/// none for a while after the daemon started, so the one the file had, or else
/// the one the terminal was started with, stands in.
fn running(
    held: Vec<Held>,
    session: impl Fn(&str) -> Option<String>,
    before: Option<&OpenSet>,
) -> Vec<OpenTerm> {
    held.into_iter()
        .map(|Held { mut term, silent }| {
            let was = before.and_then(|b| b.get(&term.id));
            match was {
                // A holder that does not answer reports nothing of its own.
                Some(was) if silent => OpenTerm {
                    over: false,
                    ..was.clone()
                },
                _ => {
                    term.session_id = session(&term.id)
                        .or_else(|| was.and_then(|w| w.session_id.clone()))
                        .or(term.session_id);
                    term
                }
            }
        })
        .collect()
}

/// Whether the ledger has the end of `id`, or its removal.
fn is_settled(fold: &Folded, id: &str) -> bool {
    fold.get(id).is_some_and(TermRecord::is_ended) || fold.removed_at(id).is_some()
}

/// Of the terminals the file has, those that are over and whose end the ledger
/// does not have yet. They do not run, but nothing else knows what they were.
fn unsettled(
    before: Option<&OpenSet>,
    over: &HashMap<String, bool>,
    fold: &Folded,
) -> Vec<OpenTerm> {
    before
        .into_iter()
        .flat_map(|b| &b.terms)
        .filter(|t| over.contains_key(&t.id) && !is_settled(fold, &t.id))
        .map(|t| OpenTerm {
            over: true,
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

/// Record what ended with the machine. `false`: not all of it could be
/// written, and the file still names the rest.
async fn record_lost(
    state: &Arc<KbHandles>,
    before: &OpenSet,
    boot: &Boot,
    listed: &HashSet<String>,
    now: i64,
) -> bool {
    let rows = lost_rows(before, boot, listed, &pause::view(state), now);
    let terminals = rows.len();
    for row in rows {
        let id = row.term.clone();
        if let Err(e) = pause::append(state, row).await {
            tracing::warn!(error = %e, "a terminal lost in a restart was not recorded");
            return false;
        }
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
            "the machine restarted: its terminals can be resumed"
        );
    }
    true
}

/// See the module's words. Only the pause tick calls it, one at a time.
pub(crate) async fn tick(state: &Arc<KbHandles>, now: i64) {
    let open = &state.terminals.pause.open;
    let mut memo = open.memo.lock().await;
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
        return;
    };
    if memo.restarted {
        if now < memo.write_at {
            return;
        }
        let recorded = match open.note() {
            Some(before) => record_lost(state, &before, &boot, &seen.ids, now).await,
            None => true,
        };
        if !recorded {
            memo.write_at = now + RETRY_SECS;
            return;
        }
        memo.restarted = false;
    } else if !open.changed.load(Ordering::Relaxed) && now < memo.write_at {
        return;
    }
    open.changed.store(false, Ordering::Relaxed);
    memo.write_at = now + WRITE_SECS;
    let session = |id: &str| {
        state
            .live_registry
            .session_for_term(id, now)
            .map(|(row, _, _)| row.session_id)
    };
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
    let note = open.note();
    let before = note.as_deref();
    let mut terms = running(seen.running, session, before);
    terms.extend(unsettled(before, &seen.over, &fold));
    let set = OpenSet::new(&boot.id, now, terms);
    if before.is_some_and(|b| b.says_the_same(&set)) {
        return;
    }
    let paths = Arc::clone(&state.paths);
    let stored = tokio::task::spawn_blocking(move || set.store(&paths).map(|()| set)).await;
    match stored {
        Ok(Ok(set)) => open.set_note(Some(set)),
        // The next minute tries again: what the file says did not change.
        Ok(Err(e)) => tracing::warn!(error = %e, "term-open.json could not be written"),
        Err(e) => tracing::warn!(error = %e, "term-open.json could not be written"),
    }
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
        assert_eq!(seen.ids.len(), 6);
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
        let got = running(
            seen.running,
            |id| (id == "bound").then(|| "verified".to_string()),
            Some(&before),
        );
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
        let over = |id: &str| OpenTerm {
            over: true,
            ..term(id)
        };
        let all = ["exited", "killed", "removed-by-hand", "runs", "silent"];
        let before = OpenSet::new("b", 1, all.map(term).to_vec());
        let mut fold = Folded::default();
        let left = |fold: &Folded| unsettled(Some(&before), &seen.over, fold);
        assert_eq!(left(&fold), [over("exited"), over("killed")]);
        fold.apply(&Row::new(Kind::EndedSeen, "killed", 5));
        assert_eq!(left(&fold), [over("exited")], "the ledger has the other");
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
}
