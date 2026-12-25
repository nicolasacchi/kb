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

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use kb_core::terminal_pause::open::{lost_rows, Boot, OpenSet, OpenTerm};
use kb_core::terminal_pause::wire::{TermEndReason, TermEndedBy};

use crate::routes::terms::{parse_term_items, TermItem};
use crate::state::KbHandles;
use crate::terminal::events;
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
}

/// The daemon's memory of what runs.
#[derive(Debug, Default)]
pub(crate) struct OpenState {
    seen: Mutex<Option<Seen>>,
    /// Something changed since the last write: do not wait for the minute.
    changed: AtomicBool,
    memo: tokio::sync::Mutex<Memo>,
}

#[derive(Debug, Default)]
struct Memo {
    /// This boot and the time of the first tick.
    began: Option<(Boot, i64)>,
    /// What the file says.
    written: Option<OpenSet>,
    /// The file is from before a restart and was not worked through yet.
    restarted: bool,
    ask_at: i64,
    write_at: i64,
}

impl OpenState {
    fn seen(&self) -> std::sync::MutexGuard<'_, Option<Seen>> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A name, a pin or a session changed: write at the next tick.
    pub(crate) fn note_change(&self) {
        self.changed.store(true, Ordering::Relaxed);
    }

    /// The terminal ended.
    pub(crate) fn forget(&self, id: &str) {
        if let Some(seen) = self.seen().as_mut() {
            seen.running.retain(|h| h.term.id != id);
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
fn label_of(item: &TermItem) -> Option<String> {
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

fn seen_in(items: &[TermItem], facts: &HashMap<String, RunnerRowFacts>, now: i64) -> Seen {
    let silent = |id: &str| facts.get(id).is_some_and(|f| f.unresponsive);
    Seen {
        at: now,
        ids: items.iter().map(|i| i.id.clone()).collect(),
        running: items
            .iter()
            .filter(|i| !i.pane_dead && (!i.stale || silent(&i.id)))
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
                Some(was) if silent => was.clone(),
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
            memo.written = before;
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
        let recorded = match &memo.written {
            Some(before) => record_lost(state, before, &boot, &seen.ids, now).await,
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
    let terms = running(seen.running, session, memo.written.as_ref());
    let set = OpenSet::new(&boot.id, now, terms);
    if memo.written.as_ref().is_some_and(|w| w.says_the_same(&set)) {
        return;
    }
    let paths = Arc::clone(&state.paths);
    let stored = tokio::task::spawn_blocking(move || set.store(&paths).map(|()| set)).await;
    match stored {
        Ok(Ok(set)) => memo.written = Some(set),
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
