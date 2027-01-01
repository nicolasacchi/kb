//! DISPREBIND -- re-derive a terminal <-> session binding after a daemon
//! restart, lazily, from what the RUNNER attests.
//!
//! The live registry and the binding are memory-only (#11, LF-7). A restart
//! empties both, and an IDLE session never beats, so a dispatched child that
//! was bound before the restart is `unknown-target` for `send` and "not
//! running in kb-term" on its card until a human types into it. This module
//! asks the runner which session each of its terminals hosts
//! (`term_sessions`) and binds a session ONLY when the runner attests it.
//!
//! **Evidence accepted** (all checked by the runner, host-side, see
//! `kb-term`'s `runner::term_sessions`): the terminal's harness is `claude`
//! or `omp`. For Claude the harness's own per-process record
//! `<pane_pid>.json` names that exact pid, an interactive kind and a plain
//! session id; the pane process is alive and its start time equals the
//! record's `procStart`; and the record's cwd is the terminal's launch cwd. A
//! beat is the harness asserting `(session id, pid)` which the daemon matches
//! to the runner's pane pid; here the same harness process asserts the same
//! pair in its own record and the runner matches it to the same pane pid,
//! with the cwd and start-time checks a beat does not carry. For omp
//! (OMPATTEST) the evidence is the record omp keeps for the terminal's
//! device, matched by the runner to the pane process's controlling terminal,
//! the launch cwd and the process start. omp leaves that record alone when it
//! resumes the session it names already, so an older one counts when the runner
//! itself started the pane to resume that session.
//!
//! **Never accepted**: the dispatch ledger (it only names the CANDIDATE
//! session id and which terminal it once used; it never binds), the cwd
//! hint, anything a client sent. A terminal the runner no longer lists, an
//! attestation of a different session, an old runner (`bad-request`), a
//! terminal another row holds, or any other harness leaves everything as
//! it was: `unknown-target` / "not in kb-term".
//!
//! **After a boot** ([`spawn_boot_sweep`]) the daemon does not wait to be
//! asked: one sweep asks the runner for every terminal once (after about 3 s,
//! again at 15 s and 60 s if the runner did not answer) and binds every
//! attested session that holds no terminal, so a session that waits for the
//! operator and never beats is known to the pages again. The row it creates
//! is `waiting` (held by the human) whatever the session is doing. How it really
//! stands is asked next ([`super::after_start`]), or its next beat says it, at most
//! one tool heartbeat interval later.
//!
//! **Cost discipline**: the hot path (a row that already holds a terminal)
//! makes no runner call. Otherwise one single-flight `term_sessions` call,
//! its answer reused for one second (concurrent senders share it) and
//! bounded by a short deadline and the shutdown watch (#13). A card, which
//! only shows where a session runs, takes the word of an answer up to its
//! cool-down old that the session is in NO terminal; nothing is ever bound on
//! an answer older than a second. Nothing is persisted.

use std::sync::Arc;
use std::time::{Duration, Instant};

use kb_core::dispatch::{bound_child, Kind, OutcomeState, Row};

use crate::live_registry::RebindRefusal;
use crate::state::KbHandles;
use crate::terminal::wire::{RunnerReply, RunnerRequest, TermSessionEntry};

/// How long one runner answer is reused by every caller, and the oldest one a
/// session is bound on: a terminal can close or change its session meanwhile.
const REUSE: Duration = Duration::from_secs(1);
/// The most a caller waits for the runner's answer.
const DEADLINE: Duration = Duration::from_secs(5);
/// Most per-session cool-down entries kept (cleared wholesale past it).
const COOLDOWN_CAP: usize = 128;

/// What a rebind attempt did (logged and asserted, never shown to a client).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Rebind {
    /// Nothing to do: the session already holds a terminal, the terminal tier
    /// is off, or the id is not a plain token.
    Skipped,
    /// Bound to this terminal.
    Bound(String),
    /// Not bound, for a typed reason.
    Refused(Reason),
}

/// Why nothing was bound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Reason {
    /// The runner is down, too old, or did not answer in time.
    Runner,
    /// No terminal is attested for the session (term gone, other harness,
    /// no record).
    None,
    /// The terminal the ledger pointed at attests a DIFFERENT session.
    Mismatch,
    /// The registry refused the bind.
    Registry(RebindRefusal),
    /// Asked again inside the per-session cool-down.
    Cooldown,
}

impl Rebind {
    /// A log word: the outcome and, for a refusal, the reason. Terminal and
    /// session ids are the caller's to name; nothing else is carried.
    fn word(&self) -> String {
        match self {
            Rebind::Skipped => "skipped".to_string(),
            Rebind::Bound(term) => format!("bound {term}"),
            Rebind::Refused(Reason::Runner) => "refused: runner".to_string(),
            Rebind::Refused(Reason::None) => "refused: none".to_string(),
            Rebind::Refused(Reason::Mismatch) => "refused: mismatch".to_string(),
            Rebind::Refused(Reason::Registry(r)) => format!("refused: {}", r.as_str()),
            Rebind::Refused(Reason::Cooldown) => "refused: cooldown".to_string(),
        }
    }
}

/// The in-memory single-flight state. On [`TerminalState`](super::TerminalState).
#[derive(Debug, Default)]
pub(crate) struct RebindState {
    /// Serialises runner calls: a second caller waits, then finds the first's
    /// bind (or its cached answer) instead of calling again.
    lock: tokio::sync::Mutex<()>,
    /// The last runner answer and when it arrived.
    /// `None` inside is a runner FAILURE answer, cached for the same window so
    /// a request with two unbound parties waits out one deadline, not two.
    last: std::sync::Mutex<Option<(Instant, Option<Vec<TermSessionEntry>>)>>,
    /// Per-session "tried and found nothing" stamps (card path only).
    tried: std::sync::Mutex<std::collections::HashMap<String, Instant>>,
}

fn plain_sid(sid: &str) -> bool {
    !sid.is_empty()
        && sid.len() <= 128
        && sid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// True when the registry already binds `sid` to a terminal (no runner call
/// would be made for it).
pub(crate) fn holds(state: &KbHandles, sid: &str) -> bool {
    holds_term(state, sid, chrono::Utc::now().timestamp())
}

fn holds_term(state: &KbHandles, sid: &str, now: i64) -> bool {
    state.live_registry.term_for_session(sid, now).is_some()
        || state
            .live_registry
            .bound_term_ignoring_silence(sid)
            .is_some()
}

/// Try to bind `sid` to the terminal the runner attests for it. `hint_term`
/// is the terminal the ledger last used for it (a start act's delivered
/// outcome), used ONLY to name a mismatch. `cooldown` is the least time
/// between two failed attempts for the same session, and the oldest runner
/// answer that may say it is in no terminal (zero for a dispatch verb, which
/// must retry at once; the card passes a longer one).
pub(crate) async fn rebind_for(
    state: &Arc<KbHandles>,
    sid: &str,
    hint_term: Option<&str>,
    cooldown: Duration,
) -> Rebind {
    let now = chrono::Utc::now().timestamp();
    if !plain_sid(sid) || holds_term(state, sid, now) {
        return Rebind::Skipped;
    }
    if !state.config.read().await.terminal.enabled() {
        return Rebind::Skipped;
    }
    if !cooldown.is_zero() && cooling(state, sid, cooldown) {
        return Rebind::Refused(Reason::Cooldown);
    }
    let rb = &state.terminals.rebind;
    let _one = rb.lock.lock().await;
    // A concurrent caller may have bound it while we waited.
    let now = chrono::Utc::now().timestamp();
    if holds_term(state, sid, now) {
        return Rebind::Skipped;
    }
    let out = attempt(state, sid, hint_term, cooldown.max(REUSE), now).await;
    if !cooldown.is_zero() && !matches!(out, Rebind::Bound(_)) {
        mark_tried(state, sid);
    }
    if let Rebind::Bound(term) = &out {
        super::groups::follow(state, sid, term);
    }
    tracing::debug!(session = %sid, outcome = %out.word(), "terminal rebind");
    out
}

/// What the runner attests for `term`, without binding anything. `Err`: it did
/// not answer.
pub(super) async fn attested(
    state: &Arc<KbHandles>,
    term: &str,
) -> Result<Option<TermSessionEntry>, Reason> {
    let _one = state.terminals.rebind.lock.lock().await;
    let entries = attestations(state, REUSE).await.ok_or(Reason::Runner)?;
    Ok(entries.into_iter().find(|e| e.id == term))
}

fn cooling(state: &KbHandles, sid: &str, cooldown: Duration) -> bool {
    state
        .terminals
        .rebind
        .tried
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(sid)
        .is_some_and(|at| at.elapsed() < cooldown)
}

/// Stamp `sid` with the time of the answer that did not bind it, so an attempt
/// served by an old answer is not held off for a full cool-down on top.
fn mark_tried(state: &KbHandles, sid: &str) {
    let rb = &state.terminals.rebind;
    let answered = rb.last.lock().unwrap_or_else(|e| e.into_inner());
    let at = answered.as_ref().map_or_else(Instant::now, |(at, _)| *at);
    drop(answered);
    let mut g = rb.tried.lock().unwrap_or_else(|e| e.into_inner());
    if g.len() >= COOLDOWN_CAP {
        g.clear();
    }
    g.insert(sid.to_string(), at);
}

async fn attempt(
    state: &Arc<KbHandles>,
    sid: &str,
    hint_term: Option<&str>,
    max_age: Duration,
    now: i64,
) -> Rebind {
    let names_sid = |e: &TermSessionEntry| e.session_id.as_deref() == Some(sid);
    let mut answer = attestations(state, max_age).await;
    if max_age > REUSE && answer.iter().flatten().any(names_sid) {
        answer = attestations(state, REUSE).await;
    }
    let Some(entries) = answer else {
        return Rebind::Refused(Reason::Runner);
    };
    let Some(e) = entries.iter().find(|e| names_sid(e)) else {
        let other = hint_term
            .and_then(|t| entries.iter().find(|e| e.id == t))
            .is_some_and(|e| e.session_id.is_some());
        return Rebind::Refused(if other {
            Reason::Mismatch
        } else {
            Reason::None
        });
    };
    bind_entry(state, e, now)
}

/// The harnesses whose attestation the daemon accepts (the runner still
/// decides; a closed list, so a newer runner's other harness binds nothing).
const REBINDABLE: [&str; 2] = ["claude", "omp"];

/// Whether a session of `harness` can get its terminal back from what the
/// runner attests: for any other a caller need not ask.
pub(crate) fn rebindable(harness: &str) -> bool {
    REBINDABLE.contains(&harness)
}

/// Bind the session an attested entry names to its terminal: the one bind
/// both the lazy path and the boot sweep use. Never replaces a binding and
/// never revives an ended row (`bind_attested` refuses both).
fn bind_entry(state: &KbHandles, e: &TermSessionEntry, now: i64) -> Rebind {
    let (Some(pane_pid), Some(harness), Some(sid)) =
        (e.pane_pid, e.harness.as_deref(), e.session_id.as_deref())
    else {
        return Rebind::Refused(Reason::None);
    };
    if !rebindable(harness) {
        return Rebind::Refused(Reason::None);
    }
    // The terminal is the runner's: seed the directory so the session's next
    // real beat verifies against the same pane pid.
    state.terminals.term_dir.insert(&e.id, pane_pid);
    match state
        .live_registry
        .bind_attested(&e.id, pane_pid, sid, harness, e.cwd.as_deref(), now)
    {
        Ok(()) => {
            crate::terminal::events::emit_row_changed(state, &e.id);
            Rebind::Bound(e.id.clone())
        }
        Err(r) => Rebind::Refused(Reason::Registry(r)),
    }
}

/// The runner's attestations: the last answer if it is under `max_age` old,
/// else one fresh `term_sessions` call. `None` when the runner could not
/// answer (down, timeout, shutdown); an old runner that rejects the op
/// answers an empty list (cached, so it is not asked every request).
async fn attestations(state: &Arc<KbHandles>, max_age: Duration) -> Option<Vec<TermSessionEntry>> {
    let rb = &state.terminals.rebind;
    if let Some((at, answer)) = rb.last.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if reusable(at.elapsed(), answer.is_some(), max_age) {
            return answer.clone();
        }
    }
    let runner = crate::routes::terms::runner_for(state).await;
    let mut shutdown = state.shutdown.subscribe();
    let reply = tokio::select! {
        r = tokio::time::timeout(DEADLINE, runner.call(&RunnerRequest::TermSessions {})) => r,
        _ = shutdown.wait_for(|&d| d) => return None,
    };
    let entries: Vec<TermSessionEntry> = match reply {
        Ok(Ok(RunnerReply::Ok { data })) => match serde_json::from_value(data) {
            Ok(v) => v,
            Err(_) => {
                tracing::debug!("term_sessions reply malformed; nothing attested");
                return remember(rb, None);
            }
        },
        Ok(Ok(RunnerReply::Err { code, .. })) => {
            tracing::debug!(code = %code, "term_sessions refused by the runner; nothing attested");
            Vec::new()
        }
        _ => {
            tracing::debug!("term_sessions unavailable; nothing attested");
            return remember(rb, None);
        }
    };
    remember(rb, Some(entries))
}

/// Whether a runner answer of `age` still serves a caller that accepts
/// `max_age`. A failure says nothing about any terminal, so it only ever spares
/// the callers of the same moment a second wait.
fn reusable(age: Duration, answered: bool, max_age: Duration) -> bool {
    age < if answered { max_age } else { REUSE }
}

/// Stamp the answer (or the failure) for later callers and return it.
fn remember(
    rb: &RebindState,
    answer: Option<Vec<TermSessionEntry>>,
) -> Option<Vec<TermSessionEntry>> {
    *rb.last.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), answer.clone()));
    answer
}

/// Bind every attested session of `entries` that holds no terminal (the
/// boot sweep's core, pure over the runner's answer). Returns how many were
/// bound; says so to the pages once per row that is new to the registry, with
/// the `session.state` frame a first beat would have sent (#24). A row that
/// already existed keeps its state, so no frame: nothing the frame carries
/// changed.
fn bind_entries(state: &KbHandles, entries: &[TermSessionEntry], now: i64) -> usize {
    let mut bound = 0;
    for e in entries {
        let Some(sid) = e.session_id.as_deref().filter(|s| plain_sid(s)) else {
            continue;
        };
        if holds_term(state, sid, now) {
            continue;
        }
        let existed = state.live_registry.known_session_ids().contains(sid);
        if !matches!(bind_entry(state, e, now), Rebind::Bound(_)) {
            continue;
        }
        bound += 1;
        // Its screen can be read from now on.
        state.terminals.asks.wake();
        let Some((row, live, confidence)) = state.live_registry.session_for_term(&e.id, now) else {
            continue;
        };
        if row.session_id != sid {
            continue;
        }
        let outcome = crate::live_registry::RecordOutcome {
            previous_state: existed.then_some(live),
            previous_blocked: existed.then_some(row.blocked),
            previous_request_fp: row
                .request
                .as_ref()
                .map(kb_core::sessions::live::BlockedRequest::fingerprint),
            previous_reports_agents: existed && row.reports_agents(),
            previous_asks: existed.then(|| row.asks.mark()),
            state: live,
            confidence,
            late_end: false,
            row,
        };
        if let Some(payload) = crate::routes::sessions::session_state_event(state, &outcome) {
            state.bus.emit("session.state", payload);
        }
    }
    bound
}

/// One sweep: ask the runner once (the same lock and one-second answer as the
/// lazy path) and bind what it attests. `None` when the terminal tier is off
/// or the runner did not answer, so the caller can tell "nothing to bind"
/// from "could not ask".
pub(crate) async fn rebind_all(state: &Arc<KbHandles>) -> Option<usize> {
    if !state.config.read().await.terminal.enabled() {
        return None;
    }
    let _one = state.terminals.rebind.lock.lock().await;
    let entries = attestations(state, REUSE).await?;
    let now = chrono::Utc::now().timestamp();
    let bound = bind_entries(state, &entries, now);
    let sids: Vec<String> = entries.into_iter().filter_map(|e| e.session_id).collect();
    super::groups::follow_all(state, &sids, now);
    Some(bound)
}

/// When, after boot, the sweep tries (until the runner answers once).
const BOOT_TRIES: [Duration; 3] = [
    Duration::from_secs(3),
    Duration::from_secs(15),
    Duration::from_secs(60),
];

/// OMPATTEST: the boot sweep, detached. Follows the daemon's other tasks:
/// it watches the shutdown signal (so an in-process restart ends it, #13) and
/// is joined in `teardown_tasks`. Stops at the first answer, when
/// `[terminal]` is off, or after the last try; a runner that never answers
/// costs three short calls and leaves the daemon as it was. Then the same task
/// asks how the sessions stand ([`super::after_start`]).
pub(crate) fn spawn_boot_sweep(state: Arc<KbHandles>) -> tokio::task::JoinHandle<()> {
    spawn_boot_sweep_at(state, BOOT_TRIES.to_vec())
}

/// [`spawn_boot_sweep`] with the times given, so a test need not wait for the
/// daemon's own.
pub(crate) fn spawn_boot_sweep_at(
    state: Arc<KbHandles>,
    tries: Vec<Duration>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut shutdown = state.shutdown.subscribe();
        let booted = tokio::time::Instant::now();
        let mut bound = false;
        for at in tries {
            tokio::select! {
                _ = shutdown.wait_for(|&d| d) => return,
                _ = tokio::time::sleep_until(booted + at) => {}
            }
            if !state.config.read().await.terminal.enabled() {
                return;
            }
            if let Some(n) = rebind_all(&state).await {
                tracing::info!(count = n, "terminal sessions rebound after boot");
                bound = true;
                break;
            }
        }
        if !bound {
            tracing::debug!("terminal sessions: the runner never answered after boot");
        }
        super::after_start::keep_looking(&state, bound).await;
    })
}

/// The session a dispatch target token names, and the terminal the ledger
/// last delivered its start into: a `d-N` start act's bound child, else the
/// token itself as a session id. Pure.
pub(crate) fn candidate(rows: &[Row], token: &str) -> Option<(String, Option<String>)> {
    if !crate::routes::dispatch_send::act_id_ok(token) {
        return Some((token.to_string(), None));
    }
    rows.iter()
        .find(|r| r.kind == Kind::Start && r.id == token)?;
    let sid = bound_child(rows, token)?;
    let term = rows
        .iter()
        .filter(|o| {
            o.kind == Kind::Outcome
                && o.state == Some(OutcomeState::Delivered)
                && o.of.as_deref() == Some(token)
        })
        .filter_map(|o| o.to.as_ref().and_then(|t| t.term_id.clone()))
        .next_back();
    Some((sid, term))
}

/// DISPSENDER: rebind the CLAIMED sender of a dispatch request, through the
/// same helper, lock and one-second answer cache as a target (so a sender and
/// a target that are both unbound cost ONE runner call). The caller decides
/// whether the request is worth a runner call at all; an operator caller and a
/// refused request never get here.
pub(crate) async fn rebind_sender(state: &Arc<KbHandles>, sid: &str) -> Rebind {
    rebind_for(state, sid, None, Duration::ZERO).await
}

/// The dispatch-verb entry: resolve `token` (a session id or `d-N`) against
/// ledger rows the caller already read, and rebind its candidate session.
pub(crate) async fn rebind_for_rows(state: &Arc<KbHandles>, rows: &[Row], token: &str) {
    if let Some((sid, term)) = candidate(rows, token) {
        rebind_for(state, &sid, term.as_deref(), Duration::ZERO).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::dispatch::{Actor, FromKind, NewRow, Strength, Target};

    fn row(kind: Kind, from: &str, seq: i64) -> NewRow<'static> {
        let mut n = NewRow::new(
            1_700_000_000 + seq,
            kind,
            Actor {
                kind: FromKind::Session,
                id: from.into(),
                harness: "claude".into(),
                strength: Strength::Claimed,
            },
        );
        n.consent = kb_core::dispatch::Consent::Free;
        n
    }

    /// The re-derived binding is announced, so an open page shows the session
    /// of the terminal again after a daemon restart; a refusal is not.
    #[tokio::test]
    async fn an_attested_bind_announces_the_terminal() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Arc::new(kb_core::paths::KbPaths::rooted_at(tmp.path(), "rebind"));
        let state = Arc::new(KbHandles::new("rebind".into(), paths, chrono::Utc::now()));
        let entry = TermSessionEntry {
            id: "term0001".into(),
            pane_pid: Some(42),
            harness: Some("claude".into()),
            cwd: Some("/work/proj".into()),
            session_id: Some("s1".into()),
        };
        state.config.write().await.terminal.runner_socket = Some(tmp.path().join("absent.sock"));
        // The answer a runner just gave: nothing is dialled.
        remember(&state.terminals.rebind, Some(vec![entry]));
        let now = chrono::Utc::now().timestamp();
        assert_eq!(
            attempt(&state, "other", None, REUSE, now).await,
            Rebind::Refused(Reason::None)
        );
        assert_eq!(
            attempt(&state, "s1", None, REUSE, now).await,
            Rebind::Bound("term0001".into())
        );
        let told: Vec<_> = state
            .bus
            .snapshot_since(0)
            .into_iter()
            .filter(|e| e.type_ == "term.state")
            .map(|e| e.payload)
            .collect();
        assert_eq!(
            told,
            [serde_json::json!({"id": "term0001", "state": "live"})]
        );
    }

    #[test]
    fn an_old_answer_serves_a_card_but_not_a_dispatch_and_an_old_failure_nobody() {
        let (card, dispatch) = (Duration::from_secs(60), REUSE);
        let ms = Duration::from_millis;
        for answered in [true, false] {
            assert!(reusable(ms(999), answered, card));
            assert!(reusable(ms(999), answered, dispatch));
            assert!(!reusable(ms(1_000), answered, dispatch));
        }
        assert!(reusable(ms(59_999), true, card));
        assert!(!reusable(ms(60_000), true, card));
        assert!(!reusable(ms(1_000), false, card));
    }

    #[test]
    fn plain_sid_is_a_token_grammar() {
        assert!(plain_sid("fe8f6cff-6c7b-40db-a595-2937e156ed22"));
        for bad in ["", "a/b", "a.b", "a b", "../x"] {
            assert!(!plain_sid(bad), "{bad:?}");
        }
        assert!(!plain_sid(&"a".repeat(129)));
    }

    #[test]
    fn candidate_names_the_bound_child_and_its_last_terminal_for_an_act_id() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = kb_core::paths::KbPaths::rooted_at(tmp.path(), "rebind");
        let l = kb_core::dispatch::DispatchLedger::open(&paths).unwrap();
        let mut start = row(Kind::Start, "parent", 0);
        start.body_raw = Some("seeded");
        start.to = Some(Target {
            harness: "claude".into(),
            ..Default::default()
        });
        let act = l.append(start).unwrap();
        // Unbound start: nothing to name.
        assert_eq!(candidate(&l.read_rows().unwrap(), &act.id), None);
        let mut o = row(Kind::Outcome, "daemon", 1);
        o.of = Some(act.id.clone());
        o.state = Some(OutcomeState::Delivered);
        o.to = Some(Target {
            session_id: Some("child-1".into()),
            term_id: Some("term0001".into()),
            ..Default::default()
        });
        l.append(o).unwrap();
        let rows = l.read_rows().unwrap();
        assert_eq!(
            candidate(&rows, &act.id),
            Some(("child-1".into(), Some("term0001".into())))
        );
        // A session token is its own candidate; an unknown act names nothing.
        assert_eq!(candidate(&rows, "s-1"), Some(("s-1".into(), None)));
        assert_eq!(candidate(&rows, "d-999"), None);
    }
    // ---- OMPATTEST: the boot sweep's core ----

    fn test_state() -> (tempfile::TempDir, Arc<KbHandles>) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Arc::new(kb_core::paths::KbPaths::rooted_at(tmp.path(), "rebind-all"));
        let state = Arc::new(KbHandles::new(
            "rebind-all".into(),
            paths,
            chrono::Utc::now(),
        ));
        (tmp, state)
    }

    fn attested(term: &str, pid: i64, harness: &str, sid: &str) -> TermSessionEntry {
        TermSessionEntry {
            id: term.to_string(),
            pane_pid: Some(pid),
            harness: Some(harness.to_string()),
            cwd: Some("/work/proj".to_string()),
            session_id: Some(sid.to_string()),
        }
    }

    fn told(state: &KbHandles) -> Vec<(String, String)> {
        state
            .bus
            .snapshot_since(0)
            .iter()
            .filter(|e| e.type_ == "session.state")
            .map(|e| {
                (
                    e.payload["session_id"].as_str().unwrap().to_string(),
                    e.payload["state"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    }

    /// Fails if `bind_entries` binds only Claude (the old closed list), binds
    /// without saying so, or says it twice.
    #[test]
    fn the_sweep_binds_omp_and_claude_and_tells_the_pages_once_each() {
        let (_tmp, state) = test_state();
        let entries = vec![
            attested("tomp0001", 101, "omp", "s-omp-1"),
            attested("tomp0002", 102, "omp", "s-omp-2"),
            attested("tcla0003", 103, "claude", "s-claude"),
        ];
        let now = chrono::Utc::now().timestamp();
        assert_eq!(bind_entries(&state, &entries, now), 3);
        for (term, sid) in [
            ("tomp0001", "s-omp-1"),
            ("tomp0002", "s-omp-2"),
            ("tcla0003", "s-claude"),
        ] {
            assert_eq!(
                state.live_registry.term_for_session(sid, now).as_deref(),
                Some(term)
            );
            assert!(state.terminals.term_dir.pane_pid(term).is_some());
        }
        let mut heard = told(&state);
        heard.sort();
        assert_eq!(
            heard,
            vec![
                ("s-claude".to_string(), "waiting".to_string()),
                ("s-omp-1".to_string(), "waiting".to_string()),
                ("s-omp-2".to_string(), "waiting".to_string()),
            ],
            "one frame per row, held by the human"
        );
        // A second answer binds nothing new and says nothing more.
        assert_eq!(bind_entries(&state, &entries, now + 1), 0);
        assert_eq!(told(&state).len(), 3);
    }

    /// A binding is never replaced, a terminal another live session holds is
    /// never taken, an ended session is never revived, and a harness outside
    /// the closed list or an id that is not a plain token binds nothing.
    #[test]
    fn the_sweep_never_replaces_steals_or_revives_and_skips_other_harnesses() {
        let (_tmp, state) = test_state();
        let now = chrono::Utc::now().timestamp();
        // s-held already holds tA; the runner now says it is in tB.
        state
            .live_registry
            .bind_attested("ta000001", 11, "s-held", "omp", None, now)
            .unwrap();
        let before = told(&state).len();
        let entries = vec![
            attested("tb000002", 12, "omp", "s-held"),
            // s-thief claims the terminal s-held holds.
            attested("ta000001", 11, "omp", "s-thief"),
            attested("tc000003", 13, "codex", "s-codex"),
            attested("td000004", 14, "omp", "../etc"),
        ];
        assert_eq!(bind_entries(&state, &entries, now + 1), 0);
        assert_eq!(
            state
                .live_registry
                .term_for_session("s-held", now + 1)
                .as_deref(),
            Some("ta000001")
        );
        assert!(!state.live_registry.known_session_ids().contains("s-thief"));
        assert!(!state.live_registry.known_session_ids().contains("s-codex"));
        assert_eq!(told(&state).len(), before, "nothing was announced");

        // An ended session stays ended.
        let _ended = state.live_registry.end_for_term("ta000001", now + 2);
        assert_eq!(
            bind_entries(
                &state,
                &[attested("te000005", 15, "omp", "s-held")],
                now + 3
            ),
            0
        );
        assert!(state
            .live_registry
            .term_for_session("s-held", now + 3)
            .is_none());
    }
}
