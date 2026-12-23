//! kbt2 DISP14 (sessctl unit U1.4) -- the OPERATOR-ONLY write routes of the
//! `kb-dispatch/1` ledger, plus the one policy read the board needs.
//!
//! Routes (all under `/api`):
//!
//! - `POST /dispatch/{id}/approve`, `POST /dispatch/{id}/deny`
//! - `POST /dispatch/pause`, `POST /dispatch/resume`
//! - `POST /dispatch/hands-off` (`{session_id, on}`)
//! - `POST /dispatch/{root}/stop-chain`
//! - `GET  /dispatch/policy` (paused flag + hands-off sessions; a read, so it
//!   rides the same admission as the other dispatch reads and is NOT gated)
//!
//! What makes these routes different from the read routes:
//!
//! - Every mutation runs the terminal-tier [`gate`] IN THE HANDLER, unchanged:
//!   exact Origin (absent fails closed), `X-Kb-Intent: terminal`, token
//!   callers refused, no loopback bypass. `[dispatch] enabled = false` is
//!   checked FIRST and answers a bodiless 404 before the ledger is opened
//!   (no `dispatch/` directory is created). The gate also requires
//!   `[terminal] enabled`, so with the terminal tier off these routes are
//!   404 even when dispatch is on.
//! - THIS module is the place `Kind::Approve` is written for acts, plus the
//!   two permission writers in `dispatch_perm.rs` (the operator's tap and a
//!   standing rule's decision). The ledger alone cannot tell an operator
//!   approve from an agent's (an approve row is just a row), so the ROUTE
//!   layer is the guard: no agent-reachable route may write one. A
//!   source-scan test pins the exact list of files.
//! - Each appended row has `from.kind = operator`, `strength = operator`,
//!   and fires `dispatch.updated` once through
//!   [`dispatch_api::emit_updated`] (ids and state only, no text).
//! - Approving RELEASES a pending act (DISP31): after the approve row is
//!   appended the act goes through the same delivery path as a free act of
//!   its kind (see [`approve`]). Stopping a chain appends `stop` rows, which
//!   cancel acts that have NOT been delivered; a delivered act is not
//!   killed.

use crate::dispatch_delivery::{AuditCtx, Op, PolicyView};
use crate::middleware::Identity;
use crate::routes::dispatch_api::{self, build_list, build_show, Filters, LIST_MAX};
use crate::routes::dispatch_claim::HoldHow;
use crate::routes::dispatch_send::close_recorded;
use crate::routes::dispatch_start::{
    compose_paste, compose_paste_edited, ensure_service, is_act_kind, launch_start, parse_harness,
    prompt_problem, refuse_row, sender_harness, start_reply, Launch, LaunchCx,
};
use crate::state::KbHandles;
use crate::terminal::gate::gate;
use axum::{
    body::{Body, Bytes},
    extract::{Path, State},
    http::{header, HeaderMap, HeaderValue, Response, StatusCode},
    response::IntoResponse,
    Extension, Json,
};
use kb_core::dispatch::{
    derive_state, stopped_sessions, Actor, Consent, DerivedState, DispatchLedger, FromKind, Kind,
    NewRow, OutcomeState, Row, Strength, Target, MAX_DEPTH, PENDING_EXPIRY_SECS,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Largest `hands-off` request body, in bytes.
const BODY_MAX: usize = 4096;
/// Largest `approve` request body (an edited text), in bytes.
const APPROVE_BODY_MAX: usize = 128 * 1024;
/// Longest accepted session id, in bytes.
const SESSION_ID_MAX: usize = 128;

// ---------------------------------------------------------------------------
// Wire
// ---------------------------------------------------------------------------

/// The 200 body of every mutation: the ids of the rows appended (empty for a
/// no-op) and, where it helps the caller, a state word.
#[derive(Debug, Clone, Serialize)]
pub struct OpsWire {
    pub ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

/// `GET /api/dispatch/policy`.
#[derive(Debug, Clone, Serialize)]
pub struct PolicyWire {
    pub paused: bool,
    /// Sessions currently hands-off, sorted.
    pub hands_off: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct HandsOffReq {
    session_id: String,
    on: bool,
}

#[derive(Serialize)]
struct Problem {
    #[serde(rename = "type")]
    type_: String,
    title: &'static str,
    status: u16,
    detail: String,
    code: &'static str,
}

fn problem(status: StatusCode, code: &'static str, detail: impl Into<String>) -> Response<Body> {
    let body = Problem {
        type_: format!("urn:kb:errors:{code}"),
        title: status.canonical_reason().unwrap_or("Error"),
        status: status.as_u16(),
        detail: format!("{code}: {}", detail.into()),
        code,
    };
    let mut resp = (status, Json(body)).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn ok(body: OpsWire) -> Response<Body> {
    let mut resp = (StatusCode::OK, Json(body)).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

/// The empty 404 an unknown route gives.
fn disabled_404() -> Response<Body> {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::NOT_FOUND;
    resp
}

// ---------------------------------------------------------------------------
// Shared steps
// ---------------------------------------------------------------------------

/// `[dispatch] enabled` first (bodiless 404, before anything is opened), then
/// the terminal-tier gate, unchanged.
pub(crate) async fn operator_gate(
    state: &Arc<KbHandles>,
    headers: &HeaderMap,
    identity: &Identity,
) -> Result<(), Response<Body>> {
    if !state.config.read().await.dispatch.enabled() {
        return Err(disabled_404());
    }
    gate(state, headers, identity).await
}

fn operator_actor(identity: &Identity) -> Actor {
    Actor {
        kind: FromKind::Operator,
        id: identity.user.clone(),
        harness: String::new(),
        strength: Strength::Operator,
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn read_failed(e: impl std::fmt::Display) -> Response<Body> {
    problem(
        StatusCode::INTERNAL_SERVER_ERROR,
        "dispatch-read-failed",
        e.to_string(),
    )
}

async fn read_rows(state: &Arc<KbHandles>) -> Result<Vec<Row>, Response<Body>> {
    let st = state.clone();
    match tokio::task::spawn_blocking(move || st.dispatch_ledger().and_then(|l| l.read_rows()))
        .await
    {
        Ok(Ok(rows)) => Ok(rows),
        Ok(Err(e)) => Err(read_failed(e)),
        Err(e) => Err(read_failed(e)),
    }
}

/// Append `news` in order under the ledger's own lock (inside
/// `spawn_blocking`), then fire `dispatch.updated` ONCE per appended row.
/// Returns the appended rows and the ledger afterwards. On a write failure
/// the rows already appended still get their event, then the error is
/// returned.
pub(crate) async fn append_and_emit(
    state: &Arc<KbHandles>,
    news: Vec<NewRow<'static>>,
) -> Result<(Vec<Row>, Vec<Row>), Response<Body>> {
    let st = state.clone();
    let res = tokio::task::spawn_blocking(move || {
        let ledger = st.dispatch_ledger()?;
        let mut appended = Vec::new();
        let mut failure = None;
        for n in news {
            match ledger.append(n) {
                Ok(r) => appended.push(r),
                Err(e) => {
                    failure = Some(e);
                    break;
                }
            }
        }
        let rows = ledger.read_rows()?;
        Ok::<_, kb_core::Error>((appended, rows, failure))
    })
    .await;
    let (appended, rows, failure) = match res {
        Ok(Ok(t)) => t,
        Ok(Err(e)) => {
            return Err(problem(
                StatusCode::INTERNAL_SERVER_ERROR,
                "dispatch-write-failed",
                e.to_string(),
            ))
        }
        Err(e) => {
            return Err(problem(
                StatusCode::INTERNAL_SERVER_ERROR,
                "dispatch-write-failed",
                e.to_string(),
            ))
        }
    };
    for row in &appended {
        dispatch_api::emit_updated(&state.bus, row, &rows);
    }
    match failure {
        None => Ok((appended, rows)),
        Some(kb_core::Error::BadRequest(m)) => {
            Err(problem(StatusCode::BAD_REQUEST, "dispatch-bad-request", m))
        }
        Some(e) => Err(problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "dispatch-write-failed",
            e.to_string(),
        )),
    }
}

/// `d-<n>`.
fn valid_id(s: &str) -> bool {
    s.strip_prefix("d-")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// A plain-token session id: ASCII alphanumerics plus `-`, `_`, `.`.
fn valid_session_token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= SESSION_ID_MAX
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// The derived state of act `id`, or the 404 `dispatch-unknown` for an
/// absent id, a malformed id or a row that is not an act.
#[allow(clippy::result_large_err)]
fn state_of(rows: &[Row], id: &str) -> Result<String, Response<Body>> {
    let unknown = || {
        problem(
            StatusCode::NOT_FOUND,
            "dispatch-unknown",
            format!("no dispatch act {id:?}"),
        )
    };
    if !valid_id(id) {
        return Err(unknown());
    }
    build_show(rows, id, true)
        .map(|w| w.act.state)
        .ok_or_else(unknown)
}

fn operator_row(kind: Kind, identity: &Identity) -> NewRow<'static> {
    let mut n = NewRow::new(now(), kind, operator_actor(identity));
    // The operator's own rows are never waiting on anyone.
    n.consent = Consent::Free;
    n
}

// ---------------------------------------------------------------------------
// approve / deny
// ---------------------------------------------------------------------------

/// The expiry outcome of a pending act, written WITHOUT building the
/// delivery service (same row the service's 1 s loop writes).
async fn expire_row(state: &Arc<KbHandles>, act: &Row, at: i64) -> Result<(), ()> {
    let mut n = NewRow::new(
        at,
        Kind::Outcome,
        Actor {
            kind: FromKind::Unknown,
            id: "daemon".into(),
            harness: String::new(),
            strength: Strength::Claimed,
        },
    );
    n.of = Some(act.id.clone());
    n.state = Some(OutcomeState::Expired);
    n.reason = Some("pending-expired".into());
    n.consent = Consent::Free;
    append_and_emit(state, vec![n])
        .await
        .map(|_| ())
        .map_err(|_| ())?;
    AuditCtx::from_row(act).emit("pending-expired");
    Ok(())
}

/// The optional body of an approve: the operator's edited text.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ApproveReq {
    #[serde(default)]
    text: Option<String>,
}

#[allow(clippy::result_large_err)]
fn parse_approve(body: &[u8]) -> Result<ApproveReq, Response<Body>> {
    if body.len() > APPROVE_BODY_MAX {
        return Err(problem(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload-too-large",
            "request body over 128 KiB",
        ));
    }
    if body.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(ApproveReq::default());
    }
    serde_json::from_slice(body).map_err(|_| {
        problem(
            StatusCode::BAD_REQUEST,
            "dispatch-bad-request",
            "body must be empty or {\"text\": string}",
        )
    })
}

/// Append the operator's approve row of `act_id`. An edited text rides as
/// the row's scrubbed body with `reason: "edited"` (the audit of the edit);
/// the raw text is built inside the blocking task and never stored.
#[allow(clippy::result_large_err)]
async fn append_approve(
    state: &Arc<KbHandles>,
    identity: &Identity,
    act_id: &str,
    edited: Option<String>,
) -> Result<(Row, Vec<Row>), Response<Body>> {
    let st = state.clone();
    let (actor, of, at) = (operator_actor(identity), act_id.to_string(), now());
    let res = tokio::task::spawn_blocking(move || {
        let ledger = st.dispatch_ledger()?;
        let mut n = NewRow::new(at, Kind::Approve, actor);
        n.consent = Consent::Free;
        n.of = Some(of);
        if let Some(t) = edited.as_deref() {
            n.body_raw = Some(t);
            n.reason = Some("edited".into());
        }
        let row = ledger.append(n)?;
        let rows = ledger.read_rows()?;
        Ok::<_, kb_core::Error>((row, rows))
    })
    .await;
    match res {
        Ok(Ok((row, rows))) => {
            dispatch_api::emit_updated(&state.bus, &row, &rows);
            Ok((row, rows))
        }
        Ok(Err(kb_core::Error::BadRequest(m))) => {
            Err(problem(StatusCode::BAD_REQUEST, "dispatch-bad-request", m))
        }
        Ok(Err(e)) => Err(problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "dispatch-write-failed",
            e.to_string(),
        )),
        Err(e) => Err(problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "dispatch-write-failed",
            e.to_string(),
        )),
    }
}

#[allow(clippy::result_large_err)]
async fn open_ledger(state: &Arc<KbHandles>) -> Result<Arc<DispatchLedger>, Response<Body>> {
    let st = state.clone();
    match tokio::task::spawn_blocking(move || st.dispatch_ledger()).await {
        Ok(Ok(l)) => Ok(l),
        Ok(Err(e)) => Err(read_failed(e)),
        Err(e) => Err(read_failed(e)),
    }
}

/// `POST /api/dispatch/{id}/approve` -- the ONLY writer of an approve row.
/// Only a `pending-operator` act can be approved, and approving it RELEASES
/// it (DISP31):
///
/// - the optional body `{"text": ...}` replaces the text (send, reply and
///   start; same character rules as the original); the approve row records
///   the scrubbed new text with `reason: "edited"`, and the pasted marker
///   names the original sender plus `edited by operator`;
/// - an act older than [`PENDING_EXPIRY_SECS`] is 409 `expired` (an
///   `expired` outcome is written first);
/// - the raw text of a pending act lives in the delivery service's memory
///   only. When it is gone (a restart) the approve is 409 `text-lost` and
///   NOTHING is written, never a delivery of the scrubbed copy; the stored
///   `sha256` hashes the scrubbed text, so it cannot prove raw == scrubbed.
///   The operator may deny, or approve with an edited `text` (send/reply);
/// - the card shows the scrubbed text and a release sends the raw one. When
///   the two differ, an approve without an edited `text` is 409
///   `text-redacted` and NOTHING is written: the operator would release words
///   they never saw. Their own edited text is what they see, so it is fine;
/// - after the approve row, a send/reply/start goes through the SAME path as
///   a free act (the target is re-resolved now; pause, hands-off, blocked,
///   stopped and busy are re-checked by the delivery service, caps by the
///   launch block). A stop writes a NEW operator stop row carrying `of`
///   (the only row that can cancel), so a stranger's pending stop, which
///   carries none, can never cancel anything by itself;
/// - the answer is 200 with the final derived state (it may be a named
///   refusal: the approve row stays, an honest audit).
pub async fn approve(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = operator_gate(&state, &headers, &identity).await {
        return e;
    }
    let req = match parse_approve(&body) {
        Ok(r) => r,
        Err(e) => return e,
    };
    // Two concurrent approves must deliver once.
    let _start_guard = state.dispatch_start.lock.lock().await;
    let ledger = match open_ledger(&state).await {
        Ok(l) => l,
        Err(e) => return e,
    };
    let rows = match read_rows(&state).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    let st = match state_of(&rows, &id) {
        Ok(s) => s,
        Err(e) => return e,
    };
    if st == "expired" {
        return problem(
            StatusCode::CONFLICT,
            "expired",
            format!("{id} expired: the operator did not answer within 5 minutes"),
        );
    }
    if st != "pending-operator" {
        return problem(
            StatusCode::CONFLICT,
            "dispatch-not-pending",
            format!("{id} is {st}, only a pending-operator act can be approved"),
        );
    }
    let Some(act) = rows.iter().find(|r| r.id == id).cloned() else {
        return problem(
            StatusCode::NOT_FOUND,
            "dispatch-unknown",
            format!("no act {id}"),
        );
    };
    // DISP42: a permission request (an answer with arguments and no
    // question) is decided by `perm-decision`, which compares the tool and
    // the argument hash. A bare approve has no such check.
    if act.kind == Kind::Answer && act.answers.as_ref().is_some_and(|a| a.question.is_none()) {
        return problem(
            StatusCode::CONFLICT,
            "perm-needs-decision",
            format!("{id} is a permission request: decide it with Allow once or Deny"),
        );
    }
    let at = now();
    // The service is NOT built here: an approve that cannot release the act
    // must not run the boot-time restart expiry as a side effect.
    let live_svc = state.dispatch_start.current();
    if at - act.at >= PENDING_EXPIRY_SECS {
        if let Some(svc) = &live_svc {
            svc.drop_pending(act.seq);
        }
        let _ = expire_row(&state, &act, at).await;
        return problem(
            StatusCode::CONFLICT,
            "expired",
            format!("{id} expired: the operator did not answer within 5 minutes"),
        );
    }
    let carries_text = matches!(
        act.kind,
        Kind::Send | Kind::Reply | Kind::Start | Kind::Resume | Kind::Interrupt
    );
    if let Some(t) = &req.text {
        if !carries_text {
            return problem(
                StatusCode::BAD_REQUEST,
                "dispatch-bad-request",
                "text can only edit a send, reply, interrupt, start or resume",
            );
        }
        if let Some(why) = prompt_problem(t) {
            return problem(
                StatusCode::BAD_REQUEST,
                "dispatch-bad-request",
                why.replace("prompt", "text"),
            );
        }
    }
    // The raw text is memory-only: without it (a restart) only an edited
    // text can be delivered, and a start needs its cwd as well.
    let held = live_svc
        .as_ref()
        .is_some_and(|svc| svc.has_pending_text(act.seq));
    let lost = carries_text && !held;
    if lost && (req.text.is_none() || act.kind == Kind::Start) {
        return problem(
            StatusCode::CONFLICT,
            "text-lost",
            format!(
                "{id}: the text of this act was only held in memory and is gone (the daemon \
                 restarted); deny it, or approve it with an edited text"
            ),
        );
    }

    let shown = act.body.as_ref().map_or("", |b| b.scrubbed.as_str());
    let differs = live_svc
        .as_ref()
        .is_some_and(|svc| svc.pending_differs(act.seq, shown));
    if req.text.is_none() && differs {
        return problem(
            StatusCode::CONFLICT,
            "text-redacted",
            format!(
                "kb hid part of {id} because it looks like a secret, so the card does not show \
                 all of what would be sent. Edit it and approve your own words, or deny it"
            ),
        );
    }

    // DISPSLASH: re-classify at approve time (the catalogue may have changed
    // since the request). A panel opener is refused for the operator too;
    // an Unknown one is released, the operator having seen the card's note.
    if carries_text {
        let text_now = req
            .text
            .clone()
            .or_else(|| live_svc.as_ref().and_then(|svc| svc.pending_text(act.seq)));
        if let Some(t) = text_now.filter(|t| t.starts_with('/')) {
            let harness = act.to.as_ref().map(|t| t.harness.as_str()).unwrap_or("");
            let cat = crate::dispatch_slash::SlashCatalogue::load(state.paths.clone()).await;
            if crate::dispatch_slash::classify(harness, &t, &cat)
                == crate::dispatch_slash::SlashClass::Panel
            {
                if let Some(svc) = &live_svc {
                    svc.drop_pending(act.seq);
                }
                refuse_row(&state, &ledger, &act, "slash-panel", at).await;
                return problem(
                    StatusCode::CONFLICT,
                    "slash-panel",
                    crate::dispatch_slash::panel_detail(&act.id, &t),
                );
            }
        }
    }

    // Built BEFORE the approve row: a service built after it would take the
    // just-approved (now `queued`) act for a leftover of the last process and
    // expire it as `restart`.
    let svc = if carries_text || act.kind == Kind::Stop {
        Some(ensure_service(&state, &ledger).await)
    } else {
        None
    };
    let edited = req.text.clone();
    let (approve_row, _) = match append_approve(&state, &identity, &id, edited.clone()).await {
        Ok(t) => t,
        Err(e) => return e,
    };
    let hold = svc.as_ref().and_then(|svc| svc.take_pending(act.seq));
    AuditCtx::from_row(&act).emit(if edited.is_some() {
        "approved-edited"
    } else {
        "approved"
    });
    let mut ids = vec![approve_row.id.clone()];
    // answer/ask have no route yet: the approve row is all there is.
    if let Some(svc) = &svc {
        let ctx = Release {
            state: &state,
            ledger: &ledger,
            svc,
            act: &act,
            rows: &rows,
            identity: &identity,
            now: at,
        };
        let text = edited
            .clone()
            .or_else(|| hold.as_ref().map(|h| h.raw_text.clone()));
        match act.kind {
            Kind::Send | Kind::Reply => {
                if let Some(t) = text {
                    release_paste(&ctx, &t, edited.is_some()).await;
                }
            }
            Kind::Interrupt => {
                if let Some(t) = text {
                    release_interrupt(&ctx, &t, edited.is_some()).await;
                }
            }
            Kind::Start => {
                if let (Some(t), Some(cwd)) = (text, hold.and_then(|h| h.cwd)) {
                    release_start(&ctx, &t, &cwd, edited.is_some()).await;
                }
            }
            // DISP32: the session and its cwd are re-derived now, so an
            // edited text can release a resume whose held text was lost.
            Kind::Resume => {
                if let Some(t) = text {
                    release_resume(&ctx, &t, edited.is_some()).await;
                }
            }
            _ => {
                if let Some(new_id) = release_stop(&ctx).await {
                    ids.push(new_id);
                }
            }
        }
    }
    let after = read_rows(&state).await.ok();
    ok(OpsWire {
        ids,
        state: after.as_deref().and_then(|r| state_of(r, &id).ok()),
    })
}

/// Everything the release step of an approve needs.
struct Release<'a> {
    state: &'a Arc<KbHandles>,
    ledger: &'a Arc<DispatchLedger>,
    svc: &'a Arc<crate::dispatch_delivery::DeliveryService>,
    act: &'a Row,
    /// The ledger BEFORE the approve row (the act is still pending in it).
    rows: &'a [Row],
    identity: &'a Identity,
    now: i64,
}

/// Re-resolve a send/reply target NOW (never reuse a term id from request
/// time): live in the registry and bound to a kb-term terminal. A session
/// that is only SILENT (derived `presumed_ended`) while its terminal is still
/// bound counts as bound (DISPFIX2): the same rule the request-time check
/// used.
fn resolve_now(state: &Arc<KbHandles>, sid: &str, now: i64) -> Result<String, &'static str> {
    if !state.live_registry.known_session_ids().contains(sid) {
        return Err("unknown-target");
    }
    state
        .live_registry
        .term_for_session(sid, now)
        .or_else(|| state.live_registry.bound_term_ignoring_silence(sid))
        .ok_or("not-in-kb-term")
}

/// DISPFIX2: write the operator's `stop-lifted` policy rows, one per session
/// of `sids`, each acting on the resume act `act_id` so the act's thread
/// names who lifted the stop. `actor` is an operator actor (the caller has
/// gated). Returns the rows appended; the rows are in the ledger BEFORE the
/// launch, so the delivery service's own stopped-chain read already sees
/// them.
pub(crate) async fn write_stop_lifts(
    state: &Arc<KbHandles>,
    actor: &Actor,
    act_id: &str,
    sids: &[String],
    at: i64,
) -> Result<Vec<Row>, Response<Body>> {
    let news: Vec<NewRow<'static>> = sids
        .iter()
        .map(|sid| {
            let mut n = NewRow::new(at, Kind::Policy, actor.clone());
            n.consent = Consent::Free;
            n.reason = Some(kb_core::dispatch::STOP_LIFTED.to_string());
            n.of = Some(act_id.to_string());
            n.to = Some(Target {
                session_id: Some(sid.clone()),
                term_id: None,
                harness: String::new(),
                cwd_basename: String::new(),
            });
            n
        })
        .collect();
    append_and_emit(state, news)
        .await
        .map(|(appended, _)| appended)
}

/// DISPCLEAN: take the lifts of `write_stop_lifts` back: one operator
/// `stop-lift-undone` policy row per session, written when the resume launch
/// that the lift served was not accepted, so the session stays stopped.
pub(crate) async fn undo_stop_lifts(
    state: &Arc<KbHandles>,
    actor: &Actor,
    act_id: &str,
    sids: &[String],
    at: i64,
) {
    let news: Vec<NewRow<'static>> = sids
        .iter()
        .map(|sid| {
            let mut n = NewRow::new(at, Kind::Policy, actor.clone());
            n.consent = Consent::Free;
            n.reason = Some(kb_core::dispatch::STOP_LIFT_UNDONE.to_string());
            n.of = Some(act_id.to_string());
            n.to = Some(Target {
                session_id: Some(sid.clone()),
                term_id: None,
                harness: String::new(),
                cwd_basename: String::new(),
            });
            n
        })
        .collect();
    if append_and_emit(state, news).await.is_err() {
        tracing::warn!(act = %act_id, "stop-lift undo row could not be written");
    }
}

/// DISPCLEAN: the resume launch was not accepted: a cap or the runner
/// refused it, or the service refused or failed the act. `Held` and
/// `Delivered` keep the lift.
pub(crate) fn launch_not_accepted(l: &Launch) -> bool {
    use crate::dispatch_delivery::SubmitOutcome;
    match l {
        Launch::Refused(_) => true,
        Launch::Submitted(Ok(SubmitOutcome::Refused(_))) | Launch::Submitted(Err(_)) => true,
        Launch::Submitted(Ok(_)) => false,
    }
}

/// A send/reply: paste through the service, exactly like a free act. Every
/// refusal is a named outcome row on the act.
async fn release_paste(cx: &Release<'_>, text: &str, edited: bool) {
    let act = cx.act;
    let Some(sid) = act.to.as_ref().and_then(|t| t.session_id.clone()) else {
        refuse_row(cx.state, cx.ledger, act, "unknown-target", cx.now).await;
        return;
    };
    crate::terminal::rebind::rebind_for(cx.state, &sid, None, std::time::Duration::ZERO).await;
    let term = match resolve_now(cx.state, &sid, cx.now) {
        Ok(t) => t,
        // DISP32: an omp session outside kb-term is reached through its own
        // extension: the approve hands the text to the same hold a free act
        // gets (same 15-minute window, claim and report).
        Err("not-in-kb-term") if sender_harness(cx.state, &sid) == "omp" => {
            release_ext(
                cx,
                &sid,
                text,
                HoldHow {
                    interrupt: false,
                    edited,
                },
            )
            .await;
            return;
        }
        Err(reason) => {
            refuse_row(cx.state, cx.ledger, act, reason, cx.now).await;
            return;
        }
    };
    let pasted = if edited {
        compose_paste_edited(&act.id, &act.from, &act.from.harness, text)
    } else {
        compose_paste(&act.id, &act.from, &act.from.harness, text)
    };
    let out = cx
        .svc
        .submit(
            act.seq,
            Op::PasteEnter {
                term_id: term,
                text: pasted,
            },
        )
        .await;
    close_submit(cx, out).await;
}

/// DISP32/DISP33: hold an approved text for the omp extension of `sid`: ONE
/// path for an approved send, reply and interrupt. The act stays `queued`;
/// the extension claims and reports as for a free act. Re-checked NOW: an
/// ended session has no extension left to claim, and a pause or a stop
/// since the request still binds (the delivery service is not on this path).
/// `how.interrupt` makes the claim carry `interrupt: true`.
async fn release_ext(cx: &Release<'_>, sid: &str, text: &str, how: HoldHow) {
    let act = cx.act;
    if crate::routes::dispatch_resume::effectively_finished(cx.state, sid, cx.now) {
        refuse_row(cx.state, cx.ledger, act, "target-finished", cx.now).await;
        return;
    }
    if PolicyView::from_rows(cx.rows).paused() {
        refuse_row(cx.state, cx.ledger, act, "dispatch-paused", cx.now).await;
        return;
    }
    if stopped_sessions(cx.rows).contains(sid) {
        refuse_row(cx.state, cx.ledger, act, "target-stopped", cx.now).await;
        return;
    }
    let held = crate::routes::dispatch_claim::hold(
        cx.state, cx.rows, act, sid, &act.from, text, how, cx.now,
    );
    if let Err(reason) = held {
        refuse_row(cx.state, cx.ledger, act, reason, cx.now).await;
    }
}

/// DISP33: an approved interrupt. This is the ONLY place a key can be sent
/// for an interrupt: the act is `queued` here only because the operator's
/// approve row was just written (a deny, an expiry or a stop never reaches
/// this function). The target is re-resolved NOW:
///
/// - bound to a kb-term terminal: [`Op::InterruptPaste`] (the service sends
///   one `Esc` to a working claude/omp target, then pastes; a target that is
///   not working gets the plain paste; blocked, finished, unsupported,
///   paused, hands-off and stopped are refused there with a named reason);
/// - an omp session with no terminal: the text is held for its own
///   extension with `interrupt: true` ([`release_ext`]; the act stays
///   `queued` until the extension reports);
/// - anything else: `not-in-kb-term` / `unknown-target`.
async fn release_interrupt(cx: &Release<'_>, text: &str, edited: bool) {
    let act = cx.act;
    let Some(sid) = act.to.as_ref().and_then(|t| t.session_id.clone()) else {
        refuse_row(cx.state, cx.ledger, act, "unknown-target", cx.now).await;
        return;
    };
    crate::terminal::rebind::rebind_for(cx.state, &sid, None, std::time::Duration::ZERO).await;
    if crate::routes::dispatch_send::session_is_over(cx.state, &sid, cx.now) {
        refuse_row(cx.state, cx.ledger, act, "target-finished", cx.now).await;
        return;
    }
    match resolve_now(cx.state, &sid, cx.now) {
        Ok(term) => {
            let pasted = if edited {
                compose_paste_edited(&act.id, &act.from, &act.from.harness, text)
            } else {
                compose_paste(&act.id, &act.from, &act.from.harness, text)
            };
            let out = cx
                .svc
                .submit(
                    act.seq,
                    Op::InterruptPaste {
                        term_id: term,
                        text: pasted,
                    },
                )
                .await;
            close_submit(cx, out).await;
        }
        Err("not-in-kb-term") if act.to.as_ref().is_some_and(|t| t.harness == "omp") => {
            let how = HoldHow {
                interrupt: true,
                edited,
            };
            release_ext(cx, &sid, text, how).await;
        }
        Err(reason) => {
            refuse_row(cx.state, cx.ledger, act, reason, cx.now).await;
        }
    }
}

/// A start: the same launch block as `kind=start` (caps re-checked).
async fn release_start(cx: &Release<'_>, text: &str, cwd: &str, edited: bool) {
    let act = cx.act;
    let Some(harness) = act.to.as_ref().and_then(|t| parse_harness(&t.harness)) else {
        refuse_row(cx.state, cx.ledger, act, "invalid-request", cx.now).await;
        return;
    };
    let max_terms = cx.state.config.read().await.terminal.max_terms();
    let pasted = if edited {
        compose_paste_edited(&act.id, &act.from, &act.from.harness, text)
    } else {
        compose_paste(&act.id, &act.from, &act.from.harness, text)
    };
    let launched = launch_start(
        cx.state,
        cx.ledger,
        cx.svc,
        &LaunchCx {
            act,
            rows: cx.rows,
            harness,
            cwd,
            text: pasted,
            max_terms,
            now: cx.now,
            resume_sid: None,
        },
    )
    .await;
    if let Launch::Submitted(out) = launched {
        close_submit(cx, out).await;
    }
}

/// DISP32: a resume re-resolves the session, its harness and its cwd NOW,
/// then goes through the launch block of a start with the harness resume id.
async fn release_resume(cx: &Release<'_>, text: &str, edited: bool) {
    let act = cx.act;
    let (harness, cwd, raw, lift) =
        match crate::routes::dispatch_resume::resolve_for_release(cx.state, act, cx.rows, cx.now)
            .await
        {
            Ok(t) => t,
            Err(reason) => {
                refuse_row(cx.state, cx.ledger, act, reason, cx.now).await;
                return;
            }
        };
    // DISPFIX2: the operator's approve lifts the stop on the chain first, so
    // the launch below (and every later send to it) is not refused.
    if !lift.is_empty() {
        let actor = operator_actor(cx.identity);
        if write_stop_lifts(cx.state, &actor, &act.id, &lift, cx.now)
            .await
            .is_err()
        {
            refuse_row(cx.state, cx.ledger, act, "ledger-error", cx.now).await;
            return;
        }
    }
    let max_terms = cx.state.config.read().await.terminal.max_terms();
    let pasted = if edited {
        compose_paste_edited(&act.id, &act.from, &act.from.harness, text)
    } else {
        compose_paste(&act.id, &act.from, &act.from.harness, text)
    };
    let launched = launch_start(
        cx.state,
        cx.ledger,
        cx.svc,
        &LaunchCx {
            act,
            rows: cx.rows,
            harness,
            cwd: &cwd,
            text: pasted,
            max_terms,
            now: cx.now,
            resume_sid: Some(raw),
        },
    )
    .await;
    if !lift.is_empty() && launch_not_accepted(&launched) {
        undo_stop_lifts(
            cx.state,
            &operator_actor(cx.identity),
            &act.id,
            &lift,
            cx.now,
        )
        .await;
    }
    if let Launch::Submitted(out) = launched {
        close_submit(cx, out).await;
    }
}

/// A service error closes the act with a named refusal (the response of
/// `start_reply` is the 202/refusal answer of a request; an approve only
/// needs the rows it writes).
async fn close_submit(
    cx: &Release<'_>,
    out: Result<crate::dispatch_delivery::SubmitOutcome, crate::dispatch_delivery::SubmitError>,
) {
    let _ = start_reply(cx.state, cx.ledger, cx.act, out, true, cx.now).await;
}

/// A stop: re-check it is stoppable, then write the operator's own stop row
/// (the only kind that carries `of`) and close it and the pending one.
/// Returns the new row's id.
async fn release_stop(cx: &Release<'_>) -> Option<String> {
    let act = cx.act;
    let target = act
        .parent
        .as_deref()
        .and_then(|p| cx.rows.iter().find(|r| r.id == p && is_act_kind(r.kind)));
    let Some(target) = target else {
        refuse_row(cx.state, cx.ledger, act, "not-stoppable", cx.now).await;
        return None;
    };
    let tstate = derive_state(target.seq, cx.rows);
    let undelivered = matches!(
        tstate,
        Some(DerivedState::PendingOperator | DerivedState::Queued)
    );
    let stoppable = undelivered
        || matches!(tstate, Some(DerivedState::Delivered | DerivedState::Seen))
        || (target.kind == Kind::Start && tstate == Some(DerivedState::Replied));
    if !stoppable {
        refuse_row(cx.state, cx.ledger, act, "not-stoppable", cx.now).await;
        return None;
    }
    let mut n = operator_row(Kind::Stop, cx.identity);
    n.of = Some(target.id.clone());
    n.to = act.to.clone().or_else(|| target.to.clone());
    n.parent = act.parent.clone();
    n.depth = act.depth;
    n.root = act.root.clone();
    n.reason = Some("approved".into());
    let appended = match append_and_emit(cx.state, vec![n]).await {
        Ok((appended, _)) => appended,
        Err(_) => return None,
    };
    let new_id = appended.first().map(|r| r.id.clone())?;
    if undelivered {
        // The stop row derives the act cancelled; drop any held text.
        cx.svc.cancel(target.seq);
    }
    close_recorded(cx.state, cx.ledger, &new_id, cx.now).await;
    close_recorded(cx.state, cx.ledger, &act.id, cx.now).await;
    Some(new_id)
}

/// `POST /api/dispatch/{id}/deny` -- a `pending-operator` or `queued` act.
pub async fn deny(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response<Body> {
    if let Err(e) = operator_gate(&state, &headers, &identity).await {
        return e;
    }
    // Serialised with approve: a deny never lands between an approve's
    // state check and its delivery.
    let _start_guard = state.dispatch_start.lock.lock().await;
    let rows = match read_rows(&state).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    let st = match state_of(&rows, &id) {
        Ok(s) => s,
        Err(e) => return e,
    };
    if st != "pending-operator" && st != "queued" {
        return problem(
            StatusCode::CONFLICT,
            "dispatch-not-pending",
            format!("{id} is {st}, only a pending-operator or queued act can be denied"),
        );
    }
    let mut n = operator_row(Kind::Deny, &identity);
    n.of = Some(id.clone());
    drop_held(&state, &rows, std::iter::once(id.as_str()));
    finish_one(&state, n, &id).await
}

/// DISP31: forget the held raw text of acts the operator just refused or
/// cancelled (memory only; a no-op when the service was never built).
fn drop_held<'a>(state: &Arc<KbHandles>, rows: &[Row], ids: impl Iterator<Item = &'a str>) {
    let Some(svc) = state.dispatch_start.current() else {
        return;
    };
    for id in ids {
        if let Some(r) = rows.iter().find(|r| r.id == id) {
            svc.drop_pending(r.seq);
        }
    }
}

/// Append one row that acts on `id`, answer with the new derived state.
async fn finish_one(state: &Arc<KbHandles>, n: NewRow<'static>, id: &str) -> Response<Body> {
    match append_and_emit(state, vec![n]).await {
        Ok((appended, rows)) => ok(OpsWire {
            ids: appended.iter().map(|r| r.id.clone()).collect(),
            state: state_of(&rows, id).ok(),
        }),
        Err(e) => e,
    }
}

// ---------------------------------------------------------------------------
// pause / resume / hands-off
// ---------------------------------------------------------------------------

fn policy_row(identity: &Identity, reason: &str, session: Option<&str>) -> NewRow<'static> {
    let mut n = operator_row(Kind::Policy, identity);
    n.reason = Some(reason.to_string());
    if let Some(s) = session {
        n.to = Some(Target {
            session_id: Some(s.to_string()),
            term_id: None,
            harness: String::new(),
            cwd_basename: String::new(),
        });
    }
    n
}

async fn set_paused(
    state: Arc<KbHandles>,
    identity: Identity,
    headers: HeaderMap,
    pause: bool,
) -> Response<Body> {
    if let Err(e) = operator_gate(&state, &headers, &identity).await {
        return e;
    }
    let rows = match read_rows(&state).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    let word = if pause { "paused" } else { "running" };
    // Already in the wanted state: a no-op with no row and no event.
    if crate::dispatch_delivery::PolicyView::from_rows(&rows).paused() == pause {
        return ok(OpsWire {
            ids: Vec::new(),
            state: Some(word.into()),
        });
    }
    let n = policy_row(&identity, if pause { "pause" } else { "unpause" }, None);
    match append_and_emit(&state, vec![n]).await {
        Ok((appended, _)) => ok(OpsWire {
            ids: appended.iter().map(|r| r.id.clone()).collect(),
            state: Some(word.into()),
        }),
        Err(e) => e,
    }
}

/// `POST /api/dispatch/pause` -- stop delivering anything, everywhere.
pub async fn pause(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
) -> Response<Body> {
    set_paused(state, identity, headers, true).await
}

/// `POST /api/dispatch/resume` -- lift the global pause.
pub async fn resume(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
) -> Response<Body> {
    set_paused(state, identity, headers, false).await
}

/// `POST /api/dispatch/hands-off` -- `{session_id, on}`. The body is parsed
/// AFTER the gate (an extractor would answer before it).
pub async fn hands_off(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = operator_gate(&state, &headers, &identity).await {
        return e;
    }
    let bad = |detail: &str| problem(StatusCode::BAD_REQUEST, "dispatch-bad-request", detail);
    if body.len() > BODY_MAX {
        return bad("request body over 4 KiB");
    }
    let req: HandsOffReq = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(_) => return bad("body must be {\"session_id\": string, \"on\": bool}"),
    };
    if !valid_session_token(&req.session_id) {
        return bad("session_id must be a plain token (letters, digits, - _ .)");
    }
    let rows = match read_rows(&state).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    let word = if req.on { "hands-off" } else { "hands-on" };
    if crate::dispatch_delivery::PolicyView::from_rows(&rows).is_hands_off(&req.session_id)
        == req.on
    {
        return ok(OpsWire {
            ids: Vec::new(),
            state: Some(word.into()),
        });
    }
    let n = policy_row(&identity, word, Some(&req.session_id));
    match append_and_emit(&state, vec![n]).await {
        Ok((appended, _)) => ok(OpsWire {
            ids: appended.iter().map(|r| r.id.clone()).collect(),
            state: Some(word.into()),
        }),
        Err(e) => e,
    }
}

/// `GET /api/dispatch/policy` -- the global pause flag and the hands-off
/// sessions, folded with the SAME `PolicyView` the delivery service reads.
pub async fn policy(State(state): State<Arc<KbHandles>>) -> Response<Body> {
    if !state.config.read().await.dispatch.enabled() {
        return disabled_404();
    }
    let rows = match read_rows(&state).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    let mut resp = (StatusCode::OK, Json(policy_wire(&rows))).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

/// Fold the ledger into the policy wire. PURE.
pub(crate) fn policy_wire(rows: &[Row]) -> PolicyWire {
    let view = crate::dispatch_delivery::PolicyView::from_rows(rows);
    let mut hands_off: Vec<String> = rows
        .iter()
        .filter(|r| r.kind == Kind::Policy)
        .filter_map(|r| r.to.as_ref().and_then(|t| t.session_id.clone()))
        .filter(|s| view.is_hands_off(s))
        .collect();
    hands_off.sort();
    hands_off.dedup();
    PolicyWire {
        paused: view.paused(),
        hands_off,
    }
}

// ---------------------------------------------------------------------------
// stop-chain
// ---------------------------------------------------------------------------

/// The acts a chain stop cancels: every act in `root`'s thread (the root
/// included) whose derived state is `pending-operator` or `queued`, deepest
/// first (then newest first). `None` when `root` is not an act. PURE.
///
/// A delivered act is not on the list: the ledger can only cancel what has
/// not been delivered.
pub(crate) fn stop_targets(rows: &[Row], root: &str) -> Option<Vec<(String, Option<Target>)>> {
    build_show(rows, root, true)?;
    let mut found: Vec<(u8, u64, String, Option<Target>)> = Vec::new();
    let mut cursor = None;
    loop {
        let page = build_list(
            rows,
            &Filters {
                root: Some(root.to_string()),
                limit: LIST_MAX,
                cursor,
                ..Filters::default()
            },
            true,
        );
        for it in &page.items {
            let a = &it.act;
            let deliverable = matches!(
                a.kind,
                Kind::Start
                    | Kind::Send
                    | Kind::Answer
                    | Kind::Ask
                    | Kind::Resume
                    | Kind::Reply
                    | Kind::Interrupt
            );
            if deliverable && (a.state == "pending-operator" || a.state == "queued") {
                found.push((a.depth.min(MAX_DEPTH), a.seq, a.id.clone(), a.to.clone()));
            }
        }
        match page.next_cursor {
            Some(c) => cursor = Some(c),
            None => break,
        }
    }
    found.sort_by_key(|(depth, seq, _, _)| (std::cmp::Reverse(*depth), std::cmp::Reverse(*seq)));
    Some(found.into_iter().map(|(_, _, id, to)| (id, to)).collect())
}

/// `POST /api/dispatch/{root}/stop-chain` -- one `stop` row per undelivered,
/// non-terminal act in the thread, deepest first. An empty chain is a 200
/// no-op (no row, no event).
pub async fn stop_chain(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(root): Path<String>,
) -> Response<Body> {
    if let Err(e) = operator_gate(&state, &headers, &identity).await {
        return e;
    }
    let rows = match read_rows(&state).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    if let Err(e) = state_of(&rows, &root) {
        return e;
    }
    // A mid-chain id names no thread: refuse rather than a silent no-op.
    if build_show(&rows, &root, true).is_some_and(|w| w.act.root != root) {
        return problem(
            StatusCode::BAD_REQUEST,
            "dispatch-bad-request",
            format!("{root:?} is not a thread root"),
        );
    }
    let targets = stop_targets(&rows, &root).unwrap_or_default();
    drop_held(&state, &rows, targets.iter().map(|(id, _)| id.as_str()));
    let news: Vec<NewRow<'static>> = targets
        .into_iter()
        .map(|(id, to)| {
            let mut n = operator_row(Kind::Stop, &identity);
            n.of = Some(id);
            n.to = to;
            n.root = Some(root.clone());
            n.reason = Some("stop-chain".into());
            n
        })
        .collect();
    if news.is_empty() {
        return ok(OpsWire {
            ids: Vec::new(),
            state: None,
        });
    }
    match append_and_emit(&state, news).await {
        Ok((appended, _)) => ok(OpsWire {
            ids: appended.iter().map(|r| r.id.clone()).collect(),
            state: None,
        }),
        Err(e) => e,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_tokens_are_plain() {
        assert!(valid_session_token("s-aa11"));
        assert!(valid_session_token("0b1c2d3e-4f50-6789-abcd-ef0123456789"));
        assert!(valid_session_token("a.b_c-d"));
        assert!(!valid_session_token(""));
        assert!(!valid_session_token("has space"));
        assert!(!valid_session_token("a/b"));
        assert!(!valid_session_token("a;b"));
        assert!(!valid_session_token("é"));
        assert!(!valid_session_token(&"a".repeat(SESSION_ID_MAX + 1)));
        assert!(valid_session_token(&"a".repeat(SESSION_ID_MAX)));
    }

    #[test]
    fn ids_must_look_like_d_n() {
        assert!(valid_id("d-1"));
        assert!(valid_id("d-120"));
        assert!(!valid_id("d-"));
        assert!(!valid_id("d-x"));
        assert!(!valid_id("1"));
        assert!(!valid_id("../d-1"));
    }

    /// The approve-only-via-gate pin. The ledger cannot tell an operator
    /// approve from any other (a row is a row), so the ROUTE layer is the
    /// guard: `Kind::Approve` is written ONLY in this module. Every other
    /// source file in this crate that names it is a READ (a derivation or a
    /// word table), listed here with the reason. A new file naming it fails
    /// this test until a human decides which kind it is.
    #[test]
    fn only_this_module_writes_an_approve_row() {
        const READ_SIDE: [(&str, &str); 1] = [(
            "routes/dispatch_api.rs",
            "word table + thread/state rendering of approve rows (a read route)",
        )];
        // The writers besides this module, each named with the reason. A rule
        // decision is the operator's standing consent (creating operator,
        // `claimed` strength), not an agent's call.
        const OTHER_WRITERS: [(&str, &str); 1] = [(
            "routes/dispatch_perm.rs",
            "decide_by_rule (a standing rule's decision) and the operator's perm tap",
        )];
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for ent in std::fs::read_dir(dir).unwrap().flatten() {
                let p = ent.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|e| e == "rs") {
                    out.push(p);
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        walk(&src, &mut files);
        let mut naming = Vec::new();
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            // Non-test code only: everything before the file's top-level
            // `mod tests`. A bare `#[cfg(test)]` is NOT the boundary: a
            // test-only field or fn earlier in a file used to hide every
            // later writer from this scan (the rule decision was one).
            let code = text.split("\n#[cfg(test)]\nmod tests").next().unwrap_or("");
            // Build the needle at runtime so this test does not name itself.
            let needle = format!("Kind::{}", "Approve");
            if code.contains(&needle) {
                let rel = f
                    .strip_prefix(&src)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                naming.push(rel);
            }
        }
        naming.sort();
        let mut expected: Vec<String> = READ_SIDE.iter().map(|(p, _)| p.to_string()).collect();
        expected.extend(OTHER_WRITERS.iter().map(|(p, _)| p.to_string()));
        expected.push("routes/dispatch_ops.rs".into());
        expected.sort();
        assert_eq!(
            naming, expected,
            "Kind::Approve must appear in non-test code only in the operator ops module \
             (writer), the listed other writers and the listed read-side files"
        );
    }
}
