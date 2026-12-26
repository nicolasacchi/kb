//! Whether kb still gets what is said in a running session.
//!
//! An agent can stop writing a session to its file and go on: nothing shows it,
//! and all that is said from then on is gone when it ends. The hooks look for
//! that and say so (`status.save`), but only in an agent that was started since
//! they do, and only for what they can see. The daemon can tell from two things
//! it knows itself: when the turns of a session ended, and how far its newest
//! capture goes. Both come from the same hook, so a turn that ended is captured
//! within minutes, or it is not captured at all.
//!
//! What is found goes where the hook's own note goes, the `save` of the live
//! row, as [`SaveState::Missing`]: every page that shows one shows the other. A
//! note of the hook is never written over. The operator's devices get one
//! message when it begins ([`super::push`]).
//!
//! In memory only: ids and times. After a start of the daemon a session is
//! judged again after its next turns.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use kb_core::sessions::live::{LiveStatusInfo, SaveNote, SaveState};

use crate::state::KbHandles;
use crate::terminal::push;

/// How often it is looked.
const TICK_SECS: i64 = 60;
/// After the end of a turn a capture has landed and is indexed by then.
const CAPTURE_SECS: i64 = 5 * 60;
/// One turn alone is judged after this long, two after [`CAPTURE_SECS`]: a
/// single capture may fail, and the next one brings everything.
const ONE_TURN_SECS: i64 = 30 * 60;
/// A long answer carries the time it began at, not that of the end of its turn.
const ANSWER_SECS: i64 = 10 * 60;
/// Sessions read at once to find the parts of a long one.
const PARTS_MAX: u32 = 500;
/// More sessions than this are not remembered.
const SESSIONS_MAX: usize = 1024;

/// The ends of a session's turns.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Turns {
    harness: String,
    last: i64,
    before: Option<i64>,
    /// The newest end a capture was found for.
    captured: i64,
    /// The note on the live row is ours.
    said: bool,
}

impl Turns {
    /// The newest end of a turn a capture must have brought by now, unless one
    /// was found for it already.
    fn due(&self, now: i64) -> Option<i64> {
        let quiet = now - self.last;
        let end = if quiet >= ONE_TURN_SECS {
            Some(self.last)
        } else if quiet >= CAPTURE_SECS {
            self.before
        } else {
            None
        };
        end.filter(|end| *end > self.captured)
    }
}

#[derive(Debug, Default)]
pub(crate) struct UnsavedBook {
    turns: Mutex<HashMap<String, Turns>>,
    looked: std::sync::atomic::AtomicI64,
}

/// One session to judge: its newest end of a turn that is due.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Due {
    session: String,
    end: i64,
}

/// What came of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Found {
    /// The newest capture has the turn. `true`: a note of ours comes off.
    Captured(bool),
    /// It has not. `true`: this was not said yet.
    Missing(bool),
}

impl UnsavedBook {
    fn turns(&self) -> MutexGuard<'_, HashMap<String, Turns>> {
        self.turns.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A `turn_end` beat, sent at `at`.
    pub(crate) fn turn_ended(&self, session: &str, harness: &str, at: i64) {
        let mut all = self.turns();
        match all.get_mut(session) {
            Some(t) if at > t.last => {
                t.before = Some(t.last);
                t.last = at;
            }
            Some(_) => {}
            None => {
                if all.len() >= SESSIONS_MAX {
                    all.clear();
                }
                let first = Turns {
                    harness: harness.to_string(),
                    last: at,
                    before: None,
                    captured: 0,
                    said: false,
                };
                all.insert(session.to_string(), first);
            }
        }
    }

    pub(crate) fn forget(&self, session: &str) {
        self.turns().remove(session);
    }

    fn due(&self, now: i64) -> Vec<Due> {
        let all = self.turns();
        all.iter()
            .filter_map(|(session, t)| {
                Some(Due {
                    session: session.clone(),
                    end: t.due(now)?,
                })
            })
            .collect()
    }

    /// Judge `due` by how far the newest capture goes.
    fn judge(&self, due: &Due, reaches: Option<i64>) -> Option<(String, Found)> {
        let mut all = self.turns();
        let t = all.get_mut(&due.session)?;
        let captured = reaches.is_some_and(|at| at >= due.end - ANSWER_SECS);
        let was = t.said;
        t.said = !captured;
        if captured {
            t.captured = due.end;
        }
        let found = if captured {
            Found::Captured(was)
        } else {
            Found::Missing(!was)
        };
        Some((t.harness.clone(), found))
    }
}

/// How far the newest capture of each of these sessions goes; one without any
/// is missing. `None`: it cannot be told.
async fn reaches(state: &Arc<KbHandles>, due: &[Due]) -> Option<HashMap<String, i64>> {
    let ids: Vec<String> = due.iter().map(|d| d.session.clone()).collect();
    let oldest = due.iter().map(|d| d.end).min()? - ANSWER_SECS;
    let mut out: HashMap<String, i64> = HashMap::new();
    let mut note = |session: &str, at: i64| {
        let known = out.entry(session.to_string()).or_insert(at);
        *known = at.max(*known);
    };
    for (_, ctx) in state.session_kbs() {
        for row in ctx.storage.sessions_get_many(ids.clone()).await.ok()? {
            note(&row.session_id, row.ended_at);
        }
        // A long session is captured in parts, each under an id of its own.
        let recent = ctx.storage.sessions_active_since(oldest, PARTS_MAX).await;
        let recent = recent.ok()?;
        if recent.len() >= PARTS_MAX as usize {
            return None;
        }
        for row in recent {
            if let Some(whole) = row.segment_of.filter(|s| ids.contains(s)) {
                note(&whole, row.ended_at);
            }
        }
    }
    Some(out)
}

/// Called by the pause tick, one at a time.
pub(crate) async fn tick(state: &Arc<KbHandles>, now: i64) {
    use std::sync::atomic::Ordering::Relaxed;
    let book = &state.terminals.unsaved;
    if now - book.looked.load(Relaxed) < TICK_SECS {
        return;
    }
    book.looked.store(now, Relaxed);
    let due = book.due(now);
    if due.is_empty() {
        return;
    }
    let Some(reaches) = reaches(state, &due).await else {
        return;
    };
    for due in &due {
        let until = reaches.get(&due.session).copied();
        let term = state.live_registry.term_for_session(&due.session, now);
        // An agent kb never got a capture of may be one it is not to get: only
        // in a terminal of kb is that a fault.
        if until.is_none() && term.is_none() {
            continue;
        }
        let Some((harness, found)) = book.judge(due, until) else {
            continue;
        };
        let state_of = |state: SaveState, since: Option<i64>| SaveNote {
            state,
            since,
            copy: false,
        };
        let note = match found {
            Found::Captured(false) => continue,
            Found::Captured(true) => state_of(SaveState::Saved, None),
            Found::Missing(_) => state_of(SaveState::Missing, until),
        };
        let noted = note_save(state, &due.session, &harness, note);
        if let (true, Found::Missing(true), Some(term)) = (noted, found, term) {
            push::say_of_terminal(state, push::Kind::Unsaved, &term, now).await;
        }
    }
}

/// Put the note on the live row. `false`: it stands already, or the hook has
/// said something itself.
fn note_save(state: &KbHandles, session: &str, harness: &str, save: SaveNote) -> bool {
    if state.live_registry.save_of(session) == Some(SaveState::Behind) {
        return false;
    }
    let status = LiveStatusInfo {
        save: Some(save),
        ..LiveStatusInfo::default()
    };
    let changed = state
        .live_registry
        .record_status(session, harness, status)
        .changed;
    if changed {
        crate::routes::sessions::emit_session_status(state, session, harness);
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn due(end: i64) -> Due {
        Due {
            session: "s".into(),
            end,
        }
    }

    #[test]
    fn a_turn_is_judged_when_its_capture_must_have_landed() {
        let book = UnsavedBook::default();
        book.turn_ended("s", "omp", 1_000);
        assert_eq!(book.due(1_000 + CAPTURE_SECS), [], "one turn alone");
        assert_eq!(book.due(1_000 + ONE_TURN_SECS), [due(1_000)]);
        book.turn_ended("s", "omp", 5_000);
        assert_eq!(book.due(5_000 + CAPTURE_SECS - 1), []);
        assert_eq!(book.due(5_000 + CAPTURE_SECS), [due(1_000)]);
        assert_eq!(book.due(5_000 + ONE_TURN_SECS), [due(5_000)]);
        // A beat that came late is no new turn.
        book.turn_ended("s", "omp", 4_000);
        assert_eq!(book.due(5_000 + CAPTURE_SECS), [due(1_000)]);
        book.forget("s");
        assert_eq!(book.due(5_000 + ONE_TURN_SECS), []);
    }

    #[test]
    fn it_is_said_once_and_taken_back_when_a_capture_brings_the_turn() {
        let book = UnsavedBook::default();
        book.turn_ended("s", "omp", 100_000);
        book.turn_ended("s", "omp", 103_000);
        let judge = |end, reaches| book.judge(&due(end), reaches).unwrap().1;
        let long_ago = Some(100_000 - ANSWER_SECS - 1);
        assert_eq!(judge(100_000, long_ago), Found::Missing(true));
        assert_eq!(judge(100_000, None), Found::Missing(false));
        // The last answer began a while before the turn ended.
        let began = Some(100_000 - ANSWER_SECS);
        assert_eq!(judge(100_000, began), Found::Captured(true));
        assert_eq!(judge(103_000, Some(103_000)), Found::Captured(false));
        assert_eq!(
            book.due(103_000 + ONE_TURN_SECS),
            [],
            "what a capture has is not asked for again"
        );
    }
}
