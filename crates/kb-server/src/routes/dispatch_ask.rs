//! kbt2 DISP36 (sessctl unit U3.5) — the daemon half of a side question by
//! linked fork. The DAEMON SPAWNS NOTHING and runs no model: the asking CLI
//! runs the fork itself, on the operator's own machine and bill, and these
//! two routes only hand it what it needs and record what came back.
//!
//! The flow, with `kind=ask` in `routes::dispatch_send` as step one:
//!
//! 1. `POST /api/dispatch` `{kind:"ask", to, text}` records the act. Consent
//!    is `send`'s (own child free, anything else `pending-operator` until the
//!    operator's tap). Nothing is pasted into the target and no text is held.
//! 2. `POST /api/dispatch/{id}/fork {session_id?}` -- once, only after the
//!    act is released (derived `queued`). Under the start lock the daemon
//!    re-checks the pause, hands-off and stopped-chain policy, appends
//!    `outcome{delivered, reason: "fork-started"}` and answers
//!    `{id, harness, resume_id, cwd, to_session}`: the harness's own session
//!    id of the target (what `--resume` / `--fork` takes) and the target's
//!    full working directory. The cwd is in THIS answer only; no read of the
//!    ledger ever carries it.
//! 3. `POST /api/dispatch/{id}/fork-report` -- once, only after step 2.
//!    `answered` records a `reply` row linked to the ask (`of`, reason
//!    `fork-answer`) from the fork session, holding the answer scrubbed and
//!    capped at 16 KiB; the existing derivation then reads the ask `replied`.
//!    `failed` records `outcome{ended, reason}` with a reason from a closed
//!    set. An empty answer is a failure (`fork-no-answer`).
//!
//! Posture:
//!
//! - Both routes admit a loopback caller or one holding the daemon token
//!   (the same `preflight` as claim and report; operator ruling 2026-12-15,
//!   a host caller of a containerised daemon is a bridge address). The begin
//!   answer names a working directory and a resume id, which only the act's
//!   sender gets (`not-sender`); the CLI checks the directory exists on its
//!   own machine before it forks.
//! - The caller is always a CLAIMED agent. It must be the act's sender: a
//!   session sender needs the same `session_id`; an ask made without a
//!   session (the CLI with no `KB_SESSION_ID`) is begun without one. An
//!   operator-labelled act is never begun here.
//! - Same `auth_bearer`, same bodiless 404 when `[dispatch]` is off, same
//!   128 KiB body cap, unknown fields refused. A global pause refuses the
//!   begin (503): it starts work. Attempts of both routes count against the
//!   claim/report budget of the caller.
//! - If the CLI dies between begin and report the act stays `delivered`
//!   with no reply or ended row; begin is once-only, so it is not retried.
//! - The fork session is an ordinary session: it is never hidden, filtered or
//!   relabelled in any sessions list. The label `side-question of <sid>`
//!   lives in the ledger text only (`routes::dispatch_api`).
//! - The raw answer is request-body memory only: the ledger holds the
//!   scrubbed, capped copy and no log line, audit line, event or error string
//!   carries it.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::Extension;
use kb_core::dispatch::{
    derive_state, stopped_sessions, Actor, Consent, DerivedState, FromKind, Kind, NewRow,
    OutcomeState, Row, Strength, Target,
};
use serde::{Deserialize, Serialize};

use crate::dispatch_delivery::PolicyView;
use crate::middleware::Identity;
use crate::routes::dispatch_api::FORK_ANSWER_REASON;
use crate::routes::dispatch_claim::{open_ledger, preflight, rate_check, ADMIT_FORK, ADMIT_SEAM};
use crate::routes::dispatch_send::{act_id_ok, ask_harness_ok, follows};
use crate::routes::dispatch_start::{
    append_blocking, bad_request, ensure_service, internal_problem, marker_id_ok, no_store_json,
    problem, read_rows, refuse_row, sender_harness, ERR_DISPATCH_PAUSED,
};
use crate::state::KbHandles;

/// The most bytes of an answer the ledger keeps.
pub const ANSWER_CAP_BYTES: usize = 16 * 1024;
/// Appended when an answer was cut.
pub const TRUNCATION_MARKER: &str = "\n[answer truncated]";
/// The reason of the begin row.
pub const FORK_STARTED: &str = "fork-started";
/// The failure reasons a report may give.
pub const FAIL_REASONS: [&str; 5] = [
    "fork-failed",
    "fork-timeout",
    "fork-max-turns",
    "fork-no-answer",
    "fork-error",
];

const ERR_UNKNOWN_ACT: &str = "urn:kb:errors:dispatch-unknown";
const ERR_NOT_SENDER: &str = "urn:kb:errors:not-sender";
const ERR_NOT_RELEASED: &str = "urn:kb:errors:not-released";
const ERR_ALREADY_STARTED: &str = "urn:kb:errors:already-started";
const ERR_NOT_STARTED: &str = "urn:kb:errors:not-started";
const ERR_ALREADY_REPORTED: &str = "urn:kb:errors:already-reported";
const ERR_ASK_UNSUPPORTED: &str = "urn:kb:errors:ask-unsupported";
const ERR_UNKNOWN_TARGET: &str = "urn:kb:errors:unknown-target";

/// The attempt key of a caller that has no session id.
const ANON_KEY: &str = "ask-anon";

// ---------------------------------------------------------------------------
// Pure helpers (unit-tested)
// ---------------------------------------------------------------------------

/// Is `caller` (the body's `session_id`) the sender of `act`? A session
/// sender needs its own id; a sender with no session needs none. An operator
/// act is nobody's to begin.
pub(crate) fn is_sender(act: &Row, caller: Option<&str>) -> bool {
    match act.from.kind {
        FromKind::Session => caller == Some(act.from.id.as_str()),
        FromKind::Unknown => act.from.id.is_empty() && caller.is_none(),
        FromKind::Operator => false,
    }
}

/// The begin row of `act`, if any.
fn begin_row<'a>(rows: &'a [Row], act: &Row) -> Option<&'a Row> {
    rows.iter().find(|r| {
        r.kind == Kind::Outcome
            && r.of.as_deref() == Some(act.id.as_str())
            && r.state == Some(OutcomeState::Delivered)
            && r.reason.as_deref() == Some(FORK_STARTED)
    })
}

/// True once a fork report was recorded for `act`: the answer row or the
/// `ended` outcome. An ordinary `reply` (no `fork-answer` reason) is not one.
fn reported(rows: &[Row], act: &Row) -> bool {
    rows.iter().any(|r| {
        r.of.as_deref() == Some(act.id.as_str())
            && ((r.kind == Kind::Reply && r.reason.as_deref() == Some(FORK_ANSWER_REASON))
                || (r.kind == Kind::Outcome && r.state == Some(OutcomeState::Ended)))
    })
}

/// Keep an answer printable (control characters but tab and newline are
/// dropped), trimmed, and at most [`ANSWER_CAP_BYTES`] including the
/// [`TRUNCATION_MARKER`] when it was cut. A leading `@` (the ledger refuses
/// one in a reply) gets a plain prefix.
pub(crate) fn cap_answer(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| (*c >= ' ' || *c == '\t' || *c == '\n') && *c != '\u{7f}')
        .collect();
    let mut s = cleaned.trim().to_string();
    if s.starts_with('@') {
        s.insert_str(0, "answer: ");
    }
    if s.len() > ANSWER_CAP_BYTES {
        let mut end = ANSWER_CAP_BYTES - TRUNCATION_MARKER.len();
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
        s.push_str(TRUNCATION_MARKER);
    }
    s
}

/// A working directory the CLI may run in: absolute, no control character.
pub(crate) fn cwd_ok(cwd: &str) -> bool {
    std::path::Path::new(cwd).is_absolute() && !cwd.chars().any(char::is_control)
}

// ---------------------------------------------------------------------------
// Shared plumbing
// ---------------------------------------------------------------------------

fn caller_actor(state: &KbHandles, sid: Option<&str>) -> Actor {
    match sid {
        Some(s) => Actor {
            kind: FromKind::Session,
            id: s.to_string(),
            harness: sender_harness(state, s),
            strength: Strength::Claimed,
        },
        None => Actor {
            kind: FromKind::Unknown,
            id: String::new(),
            harness: String::new(),
            strength: Strength::Claimed,
        },
    }
}

fn unknown_act(id: &str) -> Response<Body> {
    problem(
        ERR_UNKNOWN_ACT,
        StatusCode::NOT_FOUND,
        format!("no dispatch act {id}"),
    )
}

/// What both routes share once the body is parsed: the lock, the ledger, the
/// act, the sender check and the rate cap. `Err` is the answer.
struct Cx<'a> {
    /// The start lock, held for the whole request.
    _guard: tokio::sync::MutexGuard<'a, ()>,
    ledger: Arc<kb_core::dispatch::DispatchLedger>,
    rows: Vec<Row>,
    act: Row,
    actor: Actor,
    now: i64,
}

#[allow(clippy::result_large_err)]
async fn open_cx<'a>(
    state: &'a Arc<KbHandles>,
    id: &str,
    sid: Option<&str>,
) -> Result<Cx<'a>, Response<Body>> {
    let now = chrono::Utc::now().timestamp();
    let key = sid.unwrap_or(ANON_KEY);
    let before = state.dispatch_start.claims.note_attempt(key, now);
    let Ok(ledger) = open_ledger(state).await else {
        return Err(internal_problem());
    };
    let guard = state.dispatch_start.lock.lock().await;
    // Boot expiry runs on first use, so a call after a restart finds the
    // restart-expired act, not a queued one.
    let _svc = ensure_service(state, &ledger).await;
    let rows = match read_rows(&ledger).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "dispatch ledger could not be read");
            return Err(internal_problem());
        }
    };
    let actor = caller_actor(state, sid);
    rate_check(&rows, &actor, before, now)?;
    let Some(act) = rows
        .iter()
        .find(|r| r.id == id && r.kind == Kind::Ask)
        .cloned()
    else {
        return Err(unknown_act(id));
    };
    if !is_sender(&act, sid) {
        if let Some(s) = sid {
            state.dispatch_start.claims.refund_attempt(s, now);
        }
        return Err(problem(
            ERR_NOT_SENDER,
            StatusCode::FORBIDDEN,
            format!("{id} was not asked by that caller"),
        ));
    }
    Ok(Cx {
        _guard: guard,
        ledger,
        rows,
        act,
        actor,
        now,
    })
}

fn session_ok(sid: &Option<String>) -> bool {
    sid.as_deref().is_none_or(marker_id_ok)
}

// ---------------------------------------------------------------------------
// Begin
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BeginBody {
    #[serde(default)]
    session_id: Option<String>,
}

/// `200` body of a begin: what the CLI needs to run the fork.
#[derive(Debug, Serialize)]
pub struct ForkReply {
    pub id: String,
    pub harness: String,
    /// The harness's own id of the target session (what its resume or fork
    /// flag takes).
    pub resume_id: String,
    /// The target's full working directory. In THIS answer only.
    pub cwd: String,
    pub to_session: String,
}

/// `POST /api/dispatch/{id}/fork`.
pub async fn fork(
    State(state): State<Arc<KbHandles>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = preflight(&state, peer, &headers, &body, &identity, ADMIT_FORK).await {
        return e;
    }
    let parsed: BeginBody = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(_) => return bad_request("malformed fork body"),
    };
    if !session_ok(&parsed.session_id) {
        return bad_request("session_id must be a plain token");
    }
    if !act_id_ok(&id) {
        return unknown_act(&id);
    }
    let cx = match open_cx(&state, &id, parsed.session_id.as_deref()).await {
        Ok(c) => c,
        Err(e) => return e,
    };
    let (rows, act, now) = (&cx.rows, &cx.act, cx.now);
    if PolicyView::from_rows(rows).paused() {
        return problem(
            ERR_DISPATCH_PAUSED,
            StatusCode::SERVICE_UNAVAILABLE,
            format!("{id} cannot start: dispatch-paused"),
        );
    }
    if begin_row(rows, act).is_some() {
        return problem(
            ERR_ALREADY_STARTED,
            StatusCode::CONFLICT,
            format!("{id} already started its fork"),
        );
    }
    let st = derive_state(act.seq, rows);
    if st != Some(DerivedState::Queued) {
        let word = st.map(|s| s.as_wire()).unwrap_or_else(|| "unknown".into());
        return problem(
            ERR_NOT_RELEASED,
            StatusCode::CONFLICT,
            format!("{id} is {word}: only a released (queued) ask can start its fork"),
        );
    }
    let Some(target) = act.to.as_ref().and_then(|t| t.session_id.clone()) else {
        return refuse_and(&state, &cx, "unknown-target", ERR_UNKNOWN_TARGET).await;
    };
    if PolicyView::from_rows(rows).is_hands_off(&target) {
        return refuse_and(&state, &cx, "hands-off", "urn:kb:errors:hands-off").await;
    }
    if stopped_sessions(rows).contains(&target) {
        return refuse_and(
            &state,
            &cx,
            "target-stopped",
            "urn:kb:errors:target-stopped",
        )
        .await;
    }
    let live = state
        .live_registry
        .snapshot(now)
        .into_iter()
        .map(|(r, _, _)| r)
        .find(|r| r.session_id == target);
    let Some(live) = live else {
        return refuse_and(&state, &cx, "unknown-target", ERR_UNKNOWN_TARGET).await;
    };
    if !ask_harness_ok(&live.harness) {
        return refuse_and(&state, &cx, "ask-unsupported", ERR_ASK_UNSUPPORTED).await;
    }
    let Some(cwd) = live.cwd.filter(|c| cwd_ok(c)) else {
        return refuse_and(&state, &cx, "no-cwd", "urn:kb:errors:no-cwd").await;
    };
    // LEDGER FIRST: the begin row, then the answer. A failed append answers
    // 500 and nothing was handed out.
    let (of, from) = (id.clone(), cx.actor.clone());
    let appended = append_blocking(&state, &cx.ledger, move |l| {
        let mut row = NewRow::new(now, Kind::Outcome, from);
        row.of = Some(of);
        row.state = Some(OutcomeState::Delivered);
        row.reason = Some(FORK_STARTED.into());
        row.consent = Consent::Free;
        l.append(row)
    })
    .await;
    if let Err(e) = appended {
        tracing::warn!(act = %id, error = %e, "dispatch fork begin row failed");
        return internal_problem();
    }
    // DISPFIX2: a session that is a segmented chain is forked by its raw
    // harness id (the newest capture's chain), as `resume` resolves it; the
    // registry's own id may be a part id after a restart rebuilt it. No
    // capture resolves: the registry id stands.
    let resume_id = crate::routes::dispatch_resume::load_target(&state, &target)
        .await
        .map(|t| t.raw_id)
        .unwrap_or_else(|| target.clone());
    no_store_json(
        StatusCode::OK,
        &ForkReply {
            id,
            harness: live.harness,
            resume_id,
            cwd,
            to_session: target,
        },
    )
}

/// Close the act with `reason` and answer 409 with `urn`.
async fn refuse_and(
    state: &Arc<KbHandles>,
    cx: &Cx<'_>,
    reason: &'static str,
    urn: &'static str,
) -> Response<Body> {
    refuse_row(state, &cx.ledger, &cx.act, reason, cx.now).await;
    let status = if reason == "unknown-target" {
        StatusCode::NOT_FOUND
    } else {
        StatusCode::CONFLICT
    };
    problem(urn, status, format!("{} refused: {reason}", cx.act.id))
}

// ---------------------------------------------------------------------------
// Report
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportBody {
    #[serde(default)]
    session_id: Option<String>,
    outcome: String,
    #[serde(default)]
    fork_session_id: Option<String>,
    #[serde(default)]
    answer: Option<String>,
    #[serde(default)]
    reason: Option<String>,
}

/// `200` body of a fork report.
#[derive(Debug, Serialize)]
pub struct ForkReport {
    pub id: String,
    pub state: String,
}

/// What an accepted report appends.
#[derive(Debug, PartialEq, Eq)]
enum Reported {
    Answered(String),
    Failed(&'static str),
}

/// Validate a report body into what it appends.
fn parse_report(b: &ReportBody) -> Result<Reported, &'static str> {
    match b.outcome.as_str() {
        "answered" => {
            if b.reason.is_some() {
                return Err("an answered report takes no reason");
            }
            // Scrub FIRST, then cap: a secret straddling the cut would
            // otherwise survive as a truncated prefix no pattern matches.
            let (scrubbed, _) = kb_core::session_scrub::scrub_transcript(
                b.answer.as_deref().unwrap_or_default(),
                &kb_core::session_scrub::ScrubOptions::secrets_only(),
            );
            let a = cap_answer(&scrubbed);
            if a.is_empty() {
                Ok(Reported::Failed("fork-no-answer"))
            } else {
                Ok(Reported::Answered(a))
            }
        }
        "failed" => {
            if b.answer.is_some() {
                return Err("a failed report takes no answer");
            }
            let r = b.reason.as_deref().unwrap_or("fork-failed");
            FAIL_REASONS
                .iter()
                .copied()
                .find(|k| *k == r)
                .map(Reported::Failed)
                .ok_or("reason must be one of fork-failed, fork-timeout, fork-max-turns, fork-no-answer, fork-error")
        }
        _ => Err("outcome must be answered or failed"),
    }
}

/// `POST /api/dispatch/{id}/fork-report`.
pub async fn fork_report(
    State(state): State<Arc<KbHandles>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = preflight(&state, peer, &headers, &body, &identity, ADMIT_SEAM).await {
        return e;
    }
    let parsed: ReportBody = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(_) => return bad_request("malformed fork-report body"),
    };
    if !session_ok(&parsed.session_id) {
        return bad_request("session_id must be a plain token");
    }
    if let Some(f) = &parsed.fork_session_id {
        if !marker_id_ok(f) {
            return bad_request("fork_session_id must be a plain token");
        }
    }
    let what = match parse_report(&parsed) {
        Ok(w) => w,
        Err(why) => return bad_request(why),
    };
    if !act_id_ok(&id) {
        return unknown_act(&id);
    }
    let cx = match open_cx(&state, &id, parsed.session_id.as_deref()).await {
        Ok(c) => c,
        Err(e) => return e,
    };
    let (rows, act, now) = (&cx.rows, &cx.act, cx.now);
    if begin_row(rows, act).is_none() {
        return problem(
            ERR_NOT_STARTED,
            StatusCode::CONFLICT,
            format!("{id} never started its fork"),
        );
    }
    if reported(rows, act) {
        return problem(
            ERR_ALREADY_REPORTED,
            StatusCode::CONFLICT,
            format!("{id} already reported"),
        );
    }
    if !matches!(
        derive_state(act.seq, rows),
        Some(DerivedState::Delivered | DerivedState::Seen)
    ) {
        return problem(
            ERR_NOT_STARTED,
            StatusCode::CONFLICT,
            format!("{id} is no longer waiting for its fork"),
        );
    }
    let appended = match what {
        Reported::Answered(answer) => {
            let (from, to) = reply_parties(act, parsed.fork_session_id.as_deref());
            let (of, lin) = (id.clone(), follows(act));
            append_blocking(&state, &cx.ledger, move |l| {
                let mut row = NewRow::new(now, Kind::Reply, from);
                row.to = to;
                row.parent = lin.parent;
                row.depth = lin.depth;
                row.root = lin.root;
                row.of = Some(of);
                row.reason = Some(FORK_ANSWER_REASON.into());
                row.body_raw = Some(&answer);
                row.consent = Consent::Free;
                l.append(row)
            })
            .await
        }
        Reported::Failed(reason) => {
            let (of, from) = (id.clone(), cx.actor.clone());
            append_blocking(&state, &cx.ledger, move |l| {
                let mut row = NewRow::new(now, Kind::Outcome, from);
                row.of = Some(of);
                row.state = Some(OutcomeState::Ended);
                row.reason = Some(reason.into());
                row.consent = Consent::Free;
                l.append(row)
            })
            .await
        }
    };
    let row = match appended {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(act = %id, error = %e, "dispatch fork report row failed");
            return internal_problem();
        }
    };
    if row.kind == Kind::Reply {
        // The answer is recorded, not delivered anywhere: close it as
        // `delivered`, or a restart would expire the `queued` row and the
        // ask it answers would stop reading `replied`.
        crate::routes::dispatch_send::close_recorded(&state, &cx.ledger, &row.id, now).await;
    }
    let state_word = match read_rows(&cx.ledger).await {
        Ok(after) => derive_state(act.seq, &after)
            .map(|s| s.as_wire())
            .unwrap_or_else(|| "unknown".into()),
        Err(_) => "unknown".into(),
    };
    no_store_json(
        StatusCode::OK,
        &ForkReport {
            id,
            state: state_word,
        },
    )
}

/// `(from, to)` of the answer row: the fork session (else the asker, so a
/// missing fork id never invents an actor) answering the asker.
fn reply_parties(ask: &Row, fork_sid: Option<&str>) -> (Actor, Option<Target>) {
    let from = match fork_sid {
        Some(f) => Actor {
            kind: FromKind::Session,
            id: f.to_string(),
            harness: ask
                .to
                .as_ref()
                .map(|t| t.harness.clone())
                .unwrap_or_default(),
            strength: Strength::Claimed,
        },
        None => ask.from.clone(),
    };
    let to = (ask.from.kind == FromKind::Session && !ask.from.id.is_empty()).then(|| Target {
        session_id: Some(ask.from.id.clone()),
        term_id: None,
        harness: ask.from.harness.clone(),
        cwd_basename: String::new(),
    });
    (from, to)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(kind: FromKind, id: &str) -> Row {
        Row {
            seq: 1,
            id: "d-1".into(),
            at: 0,
            kind: Kind::Ask,
            from: Actor {
                kind,
                id: id.into(),
                harness: String::new(),
                strength: Strength::Claimed,
            },
            to: None,
            parent: None,
            depth: 0,
            root: None,
            body: None,
            answers: None,
            rule_id: None,
            of: None,
            state: None,
            reason: None,
            consent: Consent::Free,
        }
    }

    #[test]
    fn only_the_sender_may_begin() {
        assert!(is_sender(&act(FromKind::Session, "s1"), Some("s1")));
        assert!(!is_sender(&act(FromKind::Session, "s1"), Some("s2")));
        assert!(!is_sender(&act(FromKind::Session, "s1"), None));
        assert!(is_sender(&act(FromKind::Unknown, ""), None));
        assert!(!is_sender(&act(FromKind::Unknown, ""), Some("s1")));
        assert!(!is_sender(&act(FromKind::Operator, "op"), None));
    }

    #[test]
    fn answers_are_cleaned_and_capped_with_a_visible_marker() {
        assert_eq!(cap_answer("  hi\u{1b}[0m there\n"), "hi[0m there");
        assert_eq!(cap_answer("@everyone"), "answer: @everyone");
        assert_eq!(cap_answer("  \n "), "");
        let long = "é".repeat(ANSWER_CAP_BYTES);
        let c = cap_answer(&long);
        assert!(c.len() <= ANSWER_CAP_BYTES, "{}", c.len());
        assert!(c.ends_with(TRUNCATION_MARKER));
        let exact = "a".repeat(ANSWER_CAP_BYTES);
        assert_eq!(cap_answer(&exact), exact);
    }

    #[test]
    fn a_working_directory_must_be_absolute_and_clean() {
        assert!(cwd_ok("/work/proj"));
        assert!(!cwd_ok("work/proj"));
        assert!(!cwd_ok("/work/\nproj"));
        assert!(!cwd_ok(""));
    }

    #[test]
    fn report_bodies_are_validated() {
        let b = |outcome: &str, answer: Option<&str>, reason: Option<&str>| ReportBody {
            session_id: None,
            outcome: outcome.into(),
            fork_session_id: None,
            answer: answer.map(Into::into),
            reason: reason.map(Into::into),
        };
        assert_eq!(
            parse_report(&b("answered", Some("42"), None)),
            Ok(Reported::Answered("42".into()))
        );
        assert_eq!(
            parse_report(&b("answered", Some("  "), None)),
            Ok(Reported::Failed("fork-no-answer"))
        );
        assert_eq!(
            parse_report(&b("failed", None, None)),
            Ok(Reported::Failed("fork-failed"))
        );
        assert_eq!(
            parse_report(&b("failed", None, Some("fork-timeout"))),
            Ok(Reported::Failed("fork-timeout"))
        );
        assert!(parse_report(&b("failed", None, Some("nope"))).is_err());
        assert!(parse_report(&b("failed", Some("x"), None)).is_err());
        assert!(parse_report(&b("answered", Some("x"), Some("fork-error"))).is_err());
        assert!(parse_report(&b("done", None, None)).is_err());
    }
}
