//! Low-rate `term.*` SSE kinds (T12).
//!
//! Three kinds, all daemon-wide through the `EventBus` like
//! `session.state`: `term.created` (launch confirmed), `term.ended`
//! (exactly once per id, from the kill handler or from an `exit` text
//! frame passing through the WS relay), `term.state` (only on
//! `sizechanged`, on `ended`, on a changed label or pin and when another
//! session is bound — never per data frame, never per beat).
//!
//! The dedup set for `term.ended` lives in memory (`TerminalState`)
//! behind a sync lock never held across an await (invariant #15); a
//! lost entry only risks an idempotent duplicate, which the capped
//! clear accepts.
//!
//! The drift scanner (`routes::schema::drift`) requires every
//! `.emit("<literal>", …)` first argument to be declared in
//! `V0_0_1_TYPES` with a matching `per_type` arm — the literals below
//! are that declaration's counterpart, in the same commit.

use std::collections::HashSet;
use std::sync::Mutex;

use crate::state::KbHandles;

/// Cap on the ended-id dedup set. Over the cap the oldest entries are
/// dropped wholesale (a lost entry only risks an idempotent
/// duplicate); ids are at most 32 chars, so 1024 entries is a few tens of KiB.
pub(crate) const ENDED_SET_CAP: usize = 1024;

/// The `term.ended` dedup set (id -> ended). Logic: `true` when the
/// caller is the first to report this id ended (and must emit).
pub(crate) fn ended_claim(state: &KbHandles, id: &str) -> bool {
    let mut guard = state
        .terminals
        .ended
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if guard.contains(id) {
        return false;
    }
    if guard.len() >= ENDED_SET_CAP {
        guard.clear();
    }
    guard.insert(id.to_string());
    true
}

/// Convenience for `HashSet`-typed state fields (kept tiny: the set is
/// just the dedup table).
pub(crate) type EndedSet = Mutex<HashSet<String>>;

/// The `term.created` payload `{id, harness, cols, rows}`.
pub(crate) fn term_created_payload(
    id: &str,
    harness: &str,
    cols: u16,
    rows: u16,
) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "harness": harness,
        "cols": cols,
        "rows": rows,
    })
}

/// The `term.ended` payload `{id, exit_code?}` — `exit_code` is
/// present only when the runner/tap supplied one.
pub(crate) fn term_ended_payload(id: &str, exit_code: Option<i32>) -> serde_json::Value {
    let mut v = serde_json::json!({ "id": id });
    if let Some(code) = exit_code {
        v["exit_code"] = serde_json::json!(code);
    }
    v
}

/// BPH-S2 — the `term.ended` payload with the why: `{id, exit_code?, reason?,
/// by?}`. `reason`/`by` are the closed words of
/// `kb_core::terminal_pause::wire`; a plain exit carries neither.
pub(crate) fn term_ended_payload_full(
    id: &str,
    exit_code: Option<i32>,
    why: Option<(
        kb_core::terminal_pause::wire::TermEndReason,
        kb_core::terminal_pause::wire::TermEndedBy,
    )>,
) -> serde_json::Value {
    let mut v = term_ended_payload(id, exit_code);
    if let Some((reason, by)) = why {
        v["reason"] = serde_json::json!(reason.as_str());
        v["by"] = serde_json::json!(by.as_str());
    }
    v
}

/// Give the `term.ended` slot back (a pause the runner refused, a resume):
/// the next real end of this id emits again.
pub(crate) fn ended_forget(state: &KbHandles, id: &str) {
    state
        .terminals
        .ended
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(id);
}

/// Emit `term.ended` (+ `term.state`) with the reason, for a slot the caller
/// ALREADY claimed through [`ended_claim`].
pub(crate) fn emit_ended_with_reason(
    state: &KbHandles,
    id: &str,
    exit_code: Option<i32>,
    reason: kb_core::terminal_pause::wire::TermEndReason,
    by: kb_core::terminal_pause::wire::TermEndedBy,
) {
    state.terminals.pause.open.forget(id);
    state.bus.emit(
        "term.ended",
        term_ended_payload_full(id, exit_code, Some((reason, by))),
    );
    emit_state(state, id, false, None, None, None);
}

/// The `term.pause` payload `{id, phase, by?, deadline_unix?, why?}`.
pub(crate) fn term_pause_payload(
    id: &str,
    phase: &str,
    by: Option<&str>,
    deadline_unix: Option<i64>,
    why: Option<&str>,
) -> serde_json::Value {
    let mut v = serde_json::json!({ "id": id, "phase": phase });
    if let Some(b) = by {
        v["by"] = serde_json::json!(b);
    }
    if let Some(d) = deadline_unix {
        v["deadline_unix"] = serde_json::json!(d);
    }
    if let Some(w) = why {
        v["why"] = serde_json::json!(w);
    }
    v
}

/// The `term.memory` payload `{state, mode, brake, nothing_idle}`: the
/// announced facts only (no figures, so it changes rarely).
pub(crate) fn term_memory_payload(
    state: &str,
    mode: &str,
    brake: bool,
    nothing_idle: bool,
) -> serde_json::Value {
    serde_json::json!({
        "state": state,
        "mode": mode,
        "brake": brake,
        "nothing_idle": nothing_idle,
    })
}

/// The `term.state` payload `{id, state, cols?, rows?, grid_owner?}` —
/// `state` is `"live"` or `"ended"`. Emitted only when a `sizechanged`
/// text frame passes through, on `ended`, when the label or the pin of
/// the terminal was written, or when another session was bound to it.
pub(crate) fn term_state_payload(
    id: &str,
    state: &str,
    cols: Option<u16>,
    rows: Option<u16>,
    grid_owner: Option<&str>,
) -> serde_json::Value {
    let mut v = serde_json::json!({ "id": id, "state": state });
    if let Some(c) = cols {
        v["cols"] = serde_json::json!(c);
    }
    if let Some(r) = rows {
        v["rows"] = serde_json::json!(r);
    }
    if let Some(owner) = grid_owner {
        v["grid_owner"] = serde_json::json!(owner);
    }
    v
}

/// Emit `term.created` for a launch the runner confirmed.
pub(crate) fn emit_created(state: &KbHandles, id: &str, harness: &str, cols: u16, rows: u16) {
    state.bus.emit(
        "term.created",
        term_created_payload(id, harness, cols, rows),
    );
}

/// Emit `term.ended` exactly once per id (the dedup claim is the
/// gate: a duplicate claim emits nothing). Returns whether it emitted.
/// `emit_ended` also emits the matching `term.state` (`"ended"`), so
/// an SPA waiting for the ended state never hangs on an `ended` it
/// already saw. The state follows the ended event so a listener that
/// reconciles on `ended` still finds the state next, in order.
/// The sessions bound to the terminal end with it, on a duplicate too: a
/// late beat may have made one live again since.
pub(crate) fn emit_ended(state: &KbHandles, id: &str, exit_code: Option<i32>) -> bool {
    let first = ended_claim(state, id);
    state.terminals.grid_browsers.forget_holder(id);
    state.terminals.pause.open.forget(id);
    if first {
        state
            .bus
            .emit("term.ended", term_ended_payload(id, exit_code));
        emit_state(state, id, false, None, None, None);
    }
    end_bound_sessions(state, id, chrono::Utc::now().timestamp());
    first
}

/// End the live rows bound to a terminal that has ended, and do for each what
/// an `end` beat does: `session.state`, and the dispatch service forgets it.
pub(super) fn end_bound_sessions(state: &KbHandles, id: &str, now_unix: i64) {
    for outcome in state.live_registry.end_for_term(id, now_unix) {
        tracing::debug!(
            session = %outcome.row.session_id,
            term = %id,
            "the session's terminal ended"
        );
        tell_session_ended(state, &outcome, now_unix);
    }
}

fn tell_session_ended(
    state: &KbHandles,
    outcome: &crate::live_registry::RecordOutcome,
    now_unix: i64,
) {
    let sid = &outcome.row.session_id;
    if let Some(payload) = crate::routes::sessions::session_state_event(state, outcome) {
        state.bus.emit("session.state", payload);
    }
    let when_done = &state.terminals.when_done;
    when_done.beat(sid, "end", now_unix, false);
    if let Some(svc) = state.dispatch_start.current() {
        svc.forget_session(sid);
    }
}

/// The program of `sid`, which ran in none of kb's terminals, has ended: its row
/// ends as after an `end` beat, unless something was heard of it after `heard`.
pub(crate) fn end_outside_session(state: &KbHandles, sid: &str, heard: i64) {
    let now = chrono::Utc::now().timestamp();
    let ended = state.live_registry.end_unless_heard_since(sid, heard, now);
    if let Some(outcome) = ended {
        tell_session_ended(state, &outcome, now);
    }
}

/// End the sessions of every bound terminal the runner `list` reply `data`
/// proves ended. A program that exits leaves its pane in the list and sends no
/// `exit` frame, so the list is the only place its end shows. `term.ended`
/// stays with [`emit_ended`]: the dead pane is still there to be removed.
pub(crate) fn end_sessions_from_list(state: &KbHandles, data: &serde_json::Value, now_unix: i64) {
    let bound = state.live_registry.bound_terms();
    for id in crate::terminal::binding::ended_in_list(data, &bound, now_unix) {
        end_bound_sessions(state, &id, now_unix);
    }
}

/// Emit `term.state` (live on `sizechanged`, ended on `term.ended`).
pub(crate) fn emit_state(
    state: &KbHandles,
    id: &str,
    live: bool,
    cols: Option<u16>,
    rows: Option<u16>,
    grid_owner: Option<&str>,
) {
    let state_str = if live { "live" } else { "ended" };
    state.bus.emit(
        "term.state",
        term_state_payload(id, state_str, cols, rows, grid_owner),
    );
}

/// Tell every page to read the terminals list again because the row of `id`
/// changed (its label, its pin, or the session bound to it): `term.state`
/// with the state this daemon last knew. What changed is in the list, not on
/// the event: a label is the operator's text.
pub(crate) fn emit_row_changed(state: &KbHandles, id: &str) {
    state.terminals.pause.open.note_change();
    let ended = state
        .terminals
        .ended
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(id);
    emit_state(state, id, !ended, None, None, None);
}

/// [`emit_row_changed`] for the terminal of each session in `bound`: the
/// sessions `LiveRegistry::reevaluate_claims` has just bound.
pub(crate) fn emit_bound(state: &KbHandles, bound: &[String], now_unix: i64) {
    for sid in bound {
        if let Some(term) = state.live_registry.term_for_session(sid, now_unix) {
            emit_row_changed(state, &term);
        }
    }
}

#[cfg(test)]
mod payload_tests {
    //! The payload builders are pure and pinned against the key consts
    //! in `routes::schema` (the `session_state_payload` tie test's
    //! shape): keys == consts modulo `?`.
    use super::*;
    use crate::routes::schema::{TERM_CREATED_KEYS, TERM_ENDED_KEYS, TERM_STATE_KEYS};

    fn keys_of(v: &serde_json::Value) -> Vec<String> {
        v.as_object()
            .expect("payload is an object")
            .keys()
            .cloned()
            .collect()
    }

    fn declared(consts: &[&str]) -> Vec<String> {
        consts
            .iter()
            .map(|s| s.trim_end_matches('?').to_string())
            .collect()
    }

    #[test]
    fn term_event_keys_match_emitters() {
        // term.created: every key always present.
        let created = term_created_payload("abcd1234", "omp", 120, 40);
        let mut got = keys_of(&created);
        let mut want = declared(&TERM_CREATED_KEYS);
        got.sort();
        want.sort();
        assert_eq!(got, want, "term.created keys must match the schema consts");

        // term.ended: exit_code is optional (`?`).
        let ended_with = term_ended_payload_full(
            "abcd1234",
            Some(1),
            Some((
                kb_core::terminal_pause::wire::TermEndReason::PausedMemory,
                kb_core::terminal_pause::wire::TermEndedBy::Policy,
            )),
        );
        let ended_without = term_ended_payload("abcd1234", None);
        let mut got_with = keys_of(&ended_with);
        let mut got_without = keys_of(&ended_without);
        let mut want = declared(&TERM_ENDED_KEYS);
        got_with.sort();
        got_without.sort();
        want.sort();
        assert_eq!(got_with, want, "term.ended with exit_code");
        assert_eq!(
            got_without,
            vec!["id".to_string()],
            "term.ended without exit_code carries only id"
        );

        // term.pause / term.memory (BPH-S2).
        let mut got = keys_of(&term_pause_payload(
            "abcd1234",
            "planned",
            Some("policy"),
            Some(1),
            Some("x"),
        ));
        let mut want = declared(&crate::routes::schema::TERM_PAUSE_KEYS);
        got.sort();
        want.sort();
        assert_eq!(got, want, "term.pause keys must match the schema consts");
        let mut got = keys_of(&term_memory_payload("calm", "off", false, false));
        let mut want = declared(&crate::routes::schema::TERM_MEMORY_KEYS);
        got.sort();
        want.sort();
        assert_eq!(got, want, "term.memory keys must match the schema consts");

        // term.state: cols/rows/grid_owner optional.
        let live = term_state_payload("abcd1234", "live", Some(120), Some(40), Some("web"));
        let mut got = keys_of(&live);
        let mut want = declared(&TERM_STATE_KEYS);
        got.sort();
        want.sort();
        assert_eq!(got, want, "term.state keys must match the schema consts");
        assert_eq!(live["state"], "live");
        let ended = term_state_payload("abcd1234", "ended", None, None, None);
        assert_eq!(keys_of(&ended), vec!["id".to_string(), "state".to_string()]);
        assert_eq!(ended["state"], "ended");
    }

    /// Every event of the shared pause golden carries only declared keys, with
    /// the closed `phase` words, and the builders reproduce the golden's
    /// payloads exactly.
    #[test]
    fn golden_pause_events_use_declared_keys_only() {
        let doc: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/terms-pause-v1.json"
        ))
        .unwrap();
        let mut seen = 0;
        for ev in doc["events"].as_array().unwrap() {
            let ty = ev["type"].as_str().unwrap();
            let want = match ty {
                "term.pause" => declared(&crate::routes::schema::TERM_PAUSE_KEYS),
                "term.memory" => declared(&crate::routes::schema::TERM_MEMORY_KEYS),
                "term.ended" => declared(&TERM_ENDED_KEYS),
                other => panic!("unexpected event type {other}"),
            };
            for k in keys_of(&ev["payload"]) {
                assert!(want.contains(&k), "{ty}: undeclared key {k}");
            }
            if ty == "term.pause" {
                let phase = ev["payload"]["phase"].as_str().unwrap();
                assert!(
                    [
                        "planned",
                        "pausing",
                        "cancelled",
                        "paused",
                        "failed",
                        "would"
                    ]
                    .contains(&phase),
                    "{phase}"
                );
                let p = &ev["payload"];
                let rebuilt = term_pause_payload(
                    p["id"].as_str().unwrap(),
                    phase,
                    p["by"].as_str(),
                    p["deadline_unix"].as_i64(),
                    p["why"].as_str(),
                );
                assert_eq!(&rebuilt, p, "{phase}");
            }
            if ty == "term.ended" {
                let p = &ev["payload"];
                let why = match (p["reason"].as_str(), p["by"].as_str()) {
                    (Some(r), Some(b)) => Some((
                        kb_core::terminal_pause::wire::TermEndReason::from_wire(r),
                        kb_core::terminal_pause::wire::TermEndedBy::from_wire(b),
                    )),
                    _ => None,
                };
                let rebuilt = term_ended_payload_full(
                    p["id"].as_str().unwrap(),
                    p["exit_code"].as_i64().and_then(|c| i32::try_from(c).ok()),
                    why,
                );
                assert_eq!(&rebuilt, p);
            }
            seen += 1;
        }
        assert_eq!(seen, 10);
    }
}
