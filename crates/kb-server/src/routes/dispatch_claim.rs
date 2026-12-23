//! kbt2 DISP35 (sessctl unit U3.4, the daemon half) — the claim/report seam
//! of the omp extension channel.
//!
//! An act addressed to a session that is registry-known, runs omp and is NOT
//! bound to a kb-term terminal cannot be pasted by the runner. Instead of
//! the old `not-in-kb-term` refusal, `routes::dispatch_send` HOLDS the raw
//! text here (in memory only, like a queued kb-term act, fifteen minutes) and
//! the act stays `queued`. The target's own extension then:
//!
//! 1. `POST /api/dispatch/{id}/claim {session_id}` -- once. The answer is
//!    `{id, text}` where `text` is the daemon-composed injection (marker line
//!    plus the raw text; a slash command alone, the same rule as the runner
//!    paste). The text leaves memory before the answer returns; a second
//!    claim is 409. The ledger gets one `outcome{queued, reason: claimed}`
//!    row from the claiming session (no text); the act stays `queued`.
//! 2. `POST /api/dispatch/{id}/report {session_id, outcome, reason?}` -- once,
//!    only by the session that claimed. `delivered` appends
//!    `outcome{delivered}` (the act derives `delivered`); `failed` appends
//!    `outcome{refused, reason}` with a reason from the closed set
//!    [`FAIL_REASONS`] (the act derives `refused:<reason>`).
//!
//! Posture (the decisions this unit documents):
//!
//! - CLAIM and REPORT admit a loopback caller OR a caller the auth layer
//!   resolved by token (registry or shared; `seam_caller_ok`), because a
//!   daemon in a container sees a host caller as a bridge address
//!   (operator ruling 2026-12-15, extending the DISPHOST rule to claim).
//!   The claim answer carries the act's raw text, which no ledger read
//!   holds; only the named session's caller gets it (`not-target`). A
//!   caller whose real client address is not loopback (the same
//!   `is_loopback_origin` rule as everywhere, XFF walked) and that holds no
//!   token gets 403 `urn:kb:errors:loopback-only` and the hold is
//!   untouched. A trusted-hop identity header and the token-less
//!   `KB_ALLOW_NO_AUTH` fallback never admit off loopback.
//! - The caller is always a CLAIMED agent session. These routes never call
//!   the terminal-tier gate, so a request that would pass it is still
//!   labelled `session`/`claimed`, never `operator`.
//! - Same `auth_bearer`, same bodiless 404 when `[dispatch]` is off (before
//!   the body), same 128 KiB body cap, unknown fields refused. A request that
//!   carries an `Origin` other than the app's own is a 403 before the body:
//!   hooks and extensions send none, a page that is not kb's always does.
//! - A global pause refuses a CLAIM (503, like send): it types text into a
//!   session. A REPORT is admitted during a pause (a deliberate deviation
//!   from "refused like send", documented in the PR): it types nothing and
//!   only records what already happened, and refusing it would leave a
//!   delivered act reading `queued` until it expired.
//! - No double delivery: a claim for a target that has a bound kb-term
//!   terminal now is refused `bound-to-kb-term`; the runner paste is the
//!   only path for such a session.
//! - Rate cap: every claim or report ATTEMPT by one claimed session counts
//!   (refused ones included, kept in memory because a refusal writes no
//!   ledger row: a refusal row on someone else's act would close it) beside
//!   its own acts, against `2 * RATE_PER_MIN_PER_SENDER` per minute (one
//!   claim plus one report per act).
//!
//! Text discipline: the raw text lives in [`ClaimStore`] only, with a
//! `Debug` that prints lengths; the ledger holds the scrubbed copy; no log
//! line, audit line, event or error string carries it. It is dropped when
//! claimed, expired, or when its act is no longer `queued` (stopped, denied,
//! expired on boot): the sweeper checks the ledger every few seconds.
//!
//! Unclaimed holds and claimed-but-unreported acts both expire at
//! `QUEUE_TTL_SECS` after the act was held (`outcome{expired, reason: ttl}`),
//! written by the sweeper (a daemon task; nothing is spawned as a process).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::Extension;
use kb_core::dispatch::{
    derive_state, stopped_sessions, Actor, Consent, DerivedState, DispatchLedger, FromKind, Kind,
    NewRow, OutcomeState, Row, Strength, QUEUE_TTL_SECS, RATE_PER_MIN_PER_SENDER,
};
use serde::{Deserialize, Serialize};

use crate::dispatch_delivery::PolicyView;
use crate::middleware::{is_loopback_origin, Identity, IdentitySource};
use crate::routes::dispatch_send::act_id_ok;
use crate::routes::dispatch_start::{
    append_blocking, bad_request, bodiless_404, compose_paste, compose_paste_edited,
    ensure_service, internal_problem, marker_id_ok, no_store_json, page_origin_gate, problem,
    read_rows, recent_acts_where, refuse_row, sender_harness, ERR_DISPATCH_PAUSED,
    ERR_PAYLOAD_TOO_LARGE, ERR_RATE_CAP,
};
use crate::state::KbHandles;

const MAX_BODY_BYTES: usize = 128 * 1024;
/// Held texts at most; a flood is refused `queue-full`, never evicted.
const HOLD_CAP: usize = 256;
const ATTEMPT_WINDOW_SECS: i64 = 60;
const ATTEMPT_KEYS_CAP: usize = 4096;
const SWEEP_SECS: u64 = 5;

const ERR_LOOPBACK_ONLY: &str = "urn:kb:errors:loopback-only";
const ERR_UNKNOWN_ACT: &str = "urn:kb:errors:dispatch-unknown";
const ERR_NOT_TARGET: &str = "urn:kb:errors:not-target";
const ERR_NOT_CLAIMER: &str = "urn:kb:errors:not-claimer";
const ERR_CLAIM_REFUSED: &str = "urn:kb:errors:claim-refused";

/// The reasons an extension may give for a failed delivery.
pub(crate) const FAIL_REASONS: [&str; 5] = [
    "extension-failed",
    "not-idle",
    "send-error",
    "unsupported",
    "interrupt-unsupported",
];

// ---------------------------------------------------------------------------
// The store
// ---------------------------------------------------------------------------

/// One held act: the raw text and who sent it, until claimed or expired.
pub(crate) struct Hold {
    pub act_id: String,
    pub session_id: String,
    pub actor: Actor,
    pub text: String,
    pub expires_at: i64,
    /// DISP33: an approved interrupt. The extension aborts the target's
    /// current turn (when it can) before it injects the text.
    pub interrupt: bool,
    /// DISP33: the operator edited the text when approving it; the marker
    /// line says so.
    pub edited: bool,
}

impl std::fmt::Debug for Hold {
    // Lengths only: a derived Debug would print the raw text.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hold")
            .field("act_id", &self.act_id)
            .field("session_id", &self.session_id)
            .field("text_len", &self.text.len())
            .field("expires_at", &self.expires_at)
            .field("interrupt", &self.interrupt)
            .finish()
    }
}

#[derive(Default)]
struct Inner {
    holds: HashMap<String, Hold>,
    /// act id -> when the act expires unclaimed or unreported. Outlives the
    /// hold itself (a claimed act is still `queued` until reported).
    deadlines: HashMap<String, i64>,
    attempts: HashMap<String, Vec<i64>>,
}

/// The daemon-wide in-memory store (one field of `StartState`).
#[derive(Default)]
pub struct ClaimStore {
    inner: Mutex<Inner>,
    sweeping: AtomicBool,
}

impl std::fmt::Debug for ClaimStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let g = self.lock();
        f.debug_struct("ClaimStore")
            .field("holds", &g.holds.len())
            .field("deadlines", &g.deadlines.len())
            .finish()
    }
}

impl ClaimStore {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Hold `h`; false when the store is full (nothing stored).
    pub(crate) fn put(&self, h: Hold) -> bool {
        let mut g = self.lock();
        if g.holds.len() >= HOLD_CAP && !g.holds.contains_key(&h.act_id) {
            return false;
        }
        g.deadlines.insert(h.act_id.clone(), h.expires_at);
        g.holds.insert(h.act_id.clone(), h);
        true
    }

    /// Remove and return the hold (its deadline stays: the act is still open
    /// until it is reported).
    fn take(&self, id: &str) -> Option<Hold> {
        self.lock().holds.remove(id)
    }

    /// `(target session, expires_at)` of a hold, without its text.
    fn meta(&self, id: &str) -> Option<(String, i64)> {
        self.lock()
            .holds
            .get(id)
            .map(|h| (h.session_id.clone(), h.expires_at))
    }

    /// Drop everything held or tracked for `id`.
    fn forget(&self, id: &str) {
        let mut g = self.lock();
        g.holds.remove(id);
        g.deadlines.remove(id);
    }

    fn open_ids(&self) -> Vec<(String, i64)> {
        self.lock()
            .deadlines
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect()
    }

    fn has_work(&self) -> bool {
        !self.lock().deadlines.is_empty()
    }

    /// Record one attempt by `sid` and return how many it had made in the
    /// last minute BEFORE this one. Refused attempts count.
    pub(crate) fn note_attempt(&self, sid: &str, now: i64) -> usize {
        let mut g = self.lock();
        if g.attempts.len() > ATTEMPT_KEYS_CAP {
            g.attempts
                .retain(|_, v| v.iter().any(|t| now - *t < ATTEMPT_WINDOW_SECS));
            if g.attempts.len() > ATTEMPT_KEYS_CAP {
                g.attempts.clear();
            }
        }
        let v = g.attempts.entry(sid.to_string()).or_default();
        v.retain(|t| now - *t < ATTEMPT_WINDOW_SECS);
        let before = v.len();
        v.push(now);
        before
    }
}

impl ClaimStore {
    /// Take back the attempt `note_attempt` just counted for `sid`: a call
    /// that turned out not to be about `sid` at all (it named a victim's id
    /// but the act is not addressed to / claimed by that session) must not
    /// burn the named session's own budget.
    pub(crate) fn refund_attempt(&self, sid: &str, now: i64) {
        let mut g = self.lock();
        if let Some(v) = g.attempts.get_mut(sid) {
            if let Some(i) = v.iter().rposition(|t| *t == now) {
                v.remove(i);
            }
        }
    }
}

/// Start the sweeper once (a daemon task, no process).
pub(crate) fn ensure_sweeper(state: &Arc<KbHandles>) {
    if state
        .dispatch_start
        .claims
        .sweeping
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    let st = state.clone();
    tokio::spawn(async move {
        let mut shutdown = st.shutdown.subscribe();
        loop {
            tokio::select! {
                _ = async { let _ = shutdown.wait_for(|&d| d).await; } => break,
                _ = tokio::time::sleep(Duration::from_secs(SWEEP_SECS)) => {
                    sweep_once(&st, chrono::Utc::now().timestamp()).await;
                }
            }
        }
    });
}

/// One sweep: forget every tracked act that is no longer `queued` (so its
/// text leaves memory), and expire the ones whose deadline passed.
async fn sweep_once(state: &Arc<KbHandles>, now: i64) {
    if !state.dispatch_start.claims.has_work() {
        return;
    }
    let Ok(ledger) = open_ledger(state).await else {
        return;
    };
    let _guard = state.dispatch_start.lock.lock().await;
    let Ok(rows) = read_rows(&ledger).await else {
        return;
    };
    for (id, deadline) in state.dispatch_start.claims.open_ids() {
        let act = rows.iter().find(|r| r.id == id);
        let queued = act
            .map(|a| derive_state(a.seq, &rows) == Some(DerivedState::Queued))
            .unwrap_or(false);
        if !queued {
            state.dispatch_start.claims.forget(&id);
            continue;
        }
        if deadline <= now {
            state.dispatch_start.claims.forget(&id);
            expire_row(state, &ledger, &id, now).await;
            continue;
        }
        // A session that was in kb-term's bind window when the act was held
        // has bound its terminal since: no extension runs there, so the act
        // can never be claimed. Close it with its reason now, not silently
        // at the 15-minute limit.
        if let (Some(a), Some((sid, _))) = (act, state.dispatch_start.claims.meta(&id)) {
            if state.live_registry.term_for_session(&sid, now).is_some() {
                state.dispatch_start.claims.forget(&id);
                let why = "bound-to-kb-term";
                refuse_row(state, &ledger, a, why, now).await;
            }
        }
    }
}

fn daemon_actor() -> Actor {
    Actor {
        kind: FromKind::Unknown,
        id: "daemon".into(),
        harness: String::new(),
        strength: Strength::Claimed,
    }
}

/// Append `outcome{expired, ttl}` for `id`.
async fn expire_row(state: &Arc<KbHandles>, ledger: &Arc<DispatchLedger>, id: &str, now: i64) {
    let of = id.to_string();
    let res = append_blocking(state, ledger, move |l| {
        let mut row = NewRow::new(now, Kind::Outcome, daemon_actor());
        row.of = Some(of);
        row.state = Some(OutcomeState::Expired);
        row.reason = Some("ttl".into());
        row.consent = Consent::Free;
        l.append(row)
    })
    .await;
    if let Err(e) = res {
        tracing::warn!(act = %id, error = %e, "dispatch expiry row failed");
    }
}

// ---------------------------------------------------------------------------
// Hold (called by routes::dispatch_send)
// ---------------------------------------------------------------------------

/// How a held act is delivered: DISP33 `interrupt` makes the claim answer
/// carry `interrupt: true` (the extension aborts the target's turn first);
/// DISP32 `edited` says the operator changed the text when approving it.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct HoldHow {
    pub interrupt: bool,
    pub edited: bool,
}

/// Hold `text` for the extension of `target`. `rows` is the ledger before
/// this act. `Err(reason)` is a refusal reason the caller writes and answers.
/// ONE entry for every held act (a send, an approved send, an approved
/// interrupt): `how` carries the two flags.
#[allow(clippy::too_many_arguments)]
pub(crate) fn hold(
    state: &Arc<KbHandles>,
    rows: &[Row],
    act: &Row,
    target: &str,
    sender: &Actor,
    text: &str,
    how: HoldHow,
    now: i64,
) -> Result<(), &'static str> {
    if PolicyView::from_rows(rows).is_hands_off(target) {
        return Err("hands-off");
    }
    let held = state.dispatch_start.claims.put(Hold {
        act_id: act.id.clone(),
        session_id: target.to_string(),
        actor: sender.clone(),
        text: text.to_string(),
        expires_at: now + QUEUE_TTL_SECS,
        interrupt: how.interrupt,
        edited: how.edited,
    });
    if !held {
        return Err("queue-full");
    }
    ensure_sweeper(state);
    Ok(())
}

// ---------------------------------------------------------------------------
// The claim decision (pure, unit-tested)
// ---------------------------------------------------------------------------

/// Why a claim is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClaimErr {
    NotTarget,
    AlreadyClaimed,
    NotQueued,
    Paused,
    BoundToTerm,
    NotHeld,
    Expired,
    HandsOff,
    TargetStopped,
}

/// The claim rows of `act`: `outcome{queued, reason: claimed}`.
fn claim_row<'a>(rows: &'a [Row], act: &Row) -> Option<&'a Row> {
    rows.iter().find(|r| {
        r.kind == Kind::Outcome
            && r.of.as_deref() == Some(act.id.as_str())
            && r.state == Some(OutcomeState::Queued)
            && r.reason.as_deref() == Some("claimed")
    })
}

/// A report row of `act` by `sid`: the delivered row or the refusal row the
/// claimer wrote.
fn reported(rows: &[Row], act: &Row, sid: &str) -> bool {
    rows.iter().any(|r| {
        r.kind == Kind::Outcome
            && r.of.as_deref() == Some(act.id.as_str())
            && r.from.kind == FromKind::Session
            && r.from.id == sid
            && matches!(
                r.state,
                Some(OutcomeState::Delivered | OutcomeState::Refused)
            )
    })
}

/// Every check of a claim, in order. `hold` is `(target, expires_at)` of the
/// held text; `bound` says the target has a bound kb-term terminal now.
pub(crate) fn claim_check(
    rows: &[Row],
    act: &Row,
    sid: &str,
    hold: Option<(&str, i64)>,
    bound: bool,
    now: i64,
) -> Result<(), ClaimErr> {
    if act.to.as_ref().and_then(|t| t.session_id.as_deref()) != Some(sid) {
        return Err(ClaimErr::NotTarget);
    }
    if claim_row(rows, act).is_some() {
        return Err(ClaimErr::AlreadyClaimed);
    }
    if derive_state(act.seq, rows) != Some(DerivedState::Queued) {
        return Err(ClaimErr::NotQueued);
    }
    if PolicyView::from_rows(rows).paused() {
        return Err(ClaimErr::Paused);
    }
    if bound {
        return Err(ClaimErr::BoundToTerm);
    }
    let Some((held_for, expires_at)) = hold else {
        return Err(ClaimErr::NotHeld);
    };
    if held_for != sid {
        return Err(ClaimErr::NotTarget);
    }
    if expires_at <= now {
        return Err(ClaimErr::Expired);
    }
    if PolicyView::from_rows(rows).is_hands_off(sid) {
        return Err(ClaimErr::HandsOff);
    }
    if stopped_sessions(rows).contains(sid) {
        return Err(ClaimErr::TargetStopped);
    }
    Ok(())
}

fn claim_err_response(id: &str, e: ClaimErr) -> Response<Body> {
    let d = |why: &str| format!("{id} cannot be claimed: {why}");
    match e {
        ClaimErr::NotTarget => problem(
            ERR_NOT_TARGET,
            StatusCode::FORBIDDEN,
            d("it is not addressed to that session"),
        ),
        ClaimErr::AlreadyClaimed => problem(
            ERR_CLAIM_REFUSED,
            StatusCode::CONFLICT,
            d("already-claimed"),
        ),
        ClaimErr::NotQueued => problem(ERR_CLAIM_REFUSED, StatusCode::CONFLICT, d("not-queued")),
        ClaimErr::Paused => problem(
            ERR_DISPATCH_PAUSED,
            StatusCode::SERVICE_UNAVAILABLE,
            d("dispatch-paused"),
        ),
        ClaimErr::BoundToTerm => problem(
            "urn:kb:errors:bound-to-kb-term",
            StatusCode::CONFLICT,
            d("that session runs in kb-term; the runner paste is its only path"),
        ),
        ClaimErr::NotHeld => problem(ERR_CLAIM_REFUSED, StatusCode::CONFLICT, d("not-held")),
        ClaimErr::Expired => problem(ERR_CLAIM_REFUSED, StatusCode::CONFLICT, d("expired")),
        ClaimErr::HandsOff => problem(
            "urn:kb:errors:hands-off",
            StatusCode::CONFLICT,
            d("hands-off"),
        ),
        ClaimErr::TargetStopped => problem(
            "urn:kb:errors:target-stopped",
            StatusCode::CONFLICT,
            d("target-stopped"),
        ),
    }
}

// ---------------------------------------------------------------------------
// Shared route plumbing
// ---------------------------------------------------------------------------

pub(crate) async fn open_ledger(state: &Arc<KbHandles>) -> Result<Arc<DispatchLedger>, ()> {
    let st = state.clone();
    match tokio::task::spawn_blocking(move || st.dispatch_ledger()).await {
        Ok(Ok(l)) => Ok(l),
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "dispatch ledger could not be opened");
            Err(())
        }
        Err(e) => {
            tracing::warn!(error = %e, "dispatch ledger open task failed");
            Err(())
        }
    }
}

fn unknown_act(id: &str) -> Response<Body> {
    problem(
        ERR_UNKNOWN_ACT,
        StatusCode::NOT_FOUND,
        format!("no dispatch act {id}"),
    )
}

/// Who a dispatch seam admits from off loopback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Admit {
    /// Loopback only (no seam uses this since 2026-12-15; kept for the rule's table).
    #[cfg_attr(not(test), allow(dead_code))]
    Loopback,
    /// Loopback, or a caller the `auth_bearer` ladder authenticated by a
    /// token (registry or legacy shared).
    LoopbackOrToken,
}

/// `claim` returns the RAW act text (the ledger keeps only the scrubbed
/// copy). Operator ruling 2026-12-15: a token holder is admitted. The token
/// is kb's one trust tier; a token holder can already read the board and
/// send acts, and only a caller naming the act's target session gets the
/// text (`not-target`) and consumes the once-only hold.
pub(crate) const ADMIT_CLAIM: Admit = Admit::LoopbackOrToken;
/// `fork` returns `resume_id` and the full `cwd`, in that answer only.
/// Operator ruling 2026-12-15: a token holder is admitted; only the act's
/// sender session gets them (`not-sender`), once (`already-started`).
pub(crate) const ADMIT_FORK: Admit = Admit::LoopbackOrToken;
/// Every other seam (report, fork-report, perm, question) accepts text from
/// the caller or returns state the caller's own request produced.
pub(crate) const ADMIT_SEAM: Admit = Admit::LoopbackOrToken;

/// The ONE seam rule: a loopback caller (XFF walked), or, when `admit`
/// allows it, a caller whose identity was resolved from a token. A
/// trusted-hop identity header and an unauthenticated caller
/// (`KB_ALLOW_NO_AUTH`) never admit off loopback. The source comes from the
/// `Identity` the auth layer resolved; no header is read here.
pub(crate) fn seam_caller_ok(loopback: bool, identity: &Identity, admit: Admit) -> bool {
    loopback
        || (admit == Admit::LoopbackOrToken
            && matches!(
                identity.source,
                IdentitySource::Token | IdentitySource::Legacy
            ))
}

/// The checks the seam routes share before the body is parsed: `[dispatch]`
/// on, the page `Origin`, body size, the seam rule. `Err` is the answer.
#[allow(clippy::result_large_err)]
pub(crate) async fn preflight(
    state: &Arc<KbHandles>,
    peer: SocketAddr,
    headers: &HeaderMap,
    body: &Bytes,
    identity: &Identity,
    admit: Admit,
) -> Result<(), Response<Body>> {
    if !state.config.read().await.dispatch.enabled() {
        return Err(bodiless_404());
    }
    page_origin_gate(state, headers)?;
    if body.len() > MAX_BODY_BYTES {
        return Err(problem(
            ERR_PAYLOAD_TOO_LARGE,
            StatusCode::PAYLOAD_TOO_LARGE,
            "request body over 128 KiB",
        ));
    }
    let loopback = is_loopback_origin(
        Some(peer.ip()),
        headers,
        &state.origin.trusted_proxies.load(),
    );
    if !seam_caller_ok(loopback, identity, admit) {
        return Err(problem(
            ERR_LOOPBACK_ONLY,
            StatusCode::FORBIDDEN,
            "this route needs a loopback caller or the daemon token",
        ));
    }
    Ok(())
}

/// The claimed agent behind `sid`: never the operator, whatever the request
/// carries.
pub(crate) fn agent(state: &KbHandles, sid: &str) -> Actor {
    Actor {
        kind: FromKind::Session,
        id: sid.to_string(),
        harness: sender_harness(state, sid),
        strength: Strength::Claimed,
    }
}

/// Count this attempt and refuse over the cap. `rows` is the ledger.
#[allow(clippy::result_large_err)]
pub(crate) fn rate_check(
    rows: &[Row],
    actor: &Actor,
    before: usize,
    now: i64,
) -> Result<(), Response<Body>> {
    rate_check_where(rows, actor, before, now, |_| true)
}

/// [`rate_check`] counting only the acts `keep` admits. The permission
/// request uses it to leave out its own `permission` answer rows: each request
/// is already one `note_attempt`, and counting its row too halved the cap.
#[allow(clippy::result_large_err)]
pub(crate) fn rate_check_where(
    rows: &[Row],
    actor: &Actor,
    before: usize,
    now: i64,
    keep: impl Fn(&Row) -> bool,
) -> Result<(), Response<Body>> {
    let cap = 2 * RATE_PER_MIN_PER_SENDER as usize;
    if before + recent_acts_where(rows, actor, now, keep) >= cap {
        return Err(problem(
            ERR_RATE_CAP,
            StatusCode::TOO_MANY_REQUESTS,
            "too many claim or report attempts from this session in a minute",
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Claim
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClaimBody {
    session_id: String,
}

/// `200` body of a claim: the act and the daemon-composed text to inject.
#[derive(Serialize)]
pub struct ClaimReply {
    pub id: String,
    pub text: String,
    /// DISP33: serialised only when true. The extension aborts the target's
    /// current turn before it injects `text`; a bare reply keeps its shape.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub interrupt: bool,
}

/// `POST /api/dispatch/{id}/claim`.
pub async fn claim(
    State(state): State<Arc<KbHandles>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = preflight(&state, peer, &headers, &body, &identity, ADMIT_CLAIM).await {
        return e;
    }
    let parsed: ClaimBody = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(_) => return bad_request("malformed claim body"),
    };
    if !marker_id_ok(&parsed.session_id) {
        return bad_request("session_id must be a plain token");
    }
    if !act_id_ok(&id) {
        return unknown_act(&id);
    }
    let sid = parsed.session_id;
    let now = chrono::Utc::now().timestamp();
    let before = state.dispatch_start.claims.note_attempt(&sid, now);
    let Ok(ledger) = open_ledger(&state).await else {
        return internal_problem();
    };
    let _guard = state.dispatch_start.lock.lock().await;
    // Boot expiry runs on first use, so a claim after a restart finds the
    // restart-expired act, not a queued one with no text.
    let _svc = ensure_service(&state, &ledger).await;
    let rows = match read_rows(&ledger).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "dispatch ledger could not be read");
            return internal_problem();
        }
    };
    let actor = agent(&state, &sid);
    if let Err(e) = rate_check(&rows, &actor, before, now) {
        return e;
    }
    let Some(act) = rows
        .iter()
        .find(|r| r.id == id && crate::routes::dispatch_start::is_act_kind(r.kind))
        .cloned()
    else {
        return unknown_act(&id);
    };
    let bound = state.live_registry.term_for_session(&sid, now).is_some();
    let meta = state.dispatch_start.claims.meta(&id);
    let verdict = claim_check(
        &rows,
        &act,
        &sid,
        meta.as_ref().map(|(s, e)| (s.as_str(), *e)),
        bound,
        now,
    );
    if let Err(e) = verdict {
        // An expired hold, and a hold the policy now forbids, close the act
        // and drop the text now (the same closure a refusal gives a send).
        match e {
            ClaimErr::Expired => {
                state.dispatch_start.claims.forget(&id);
                expire_row(&state, &ledger, &id, now).await;
            }
            ClaimErr::HandsOff | ClaimErr::TargetStopped => {
                state.dispatch_start.claims.forget(&id);
                let reason = if e == ClaimErr::HandsOff {
                    "hands-off"
                } else {
                    "target-stopped"
                };
                crate::routes::dispatch_start::refuse_row(&state, &ledger, &act, reason, now).await;
            }
            _ => {}
        }
        if e == ClaimErr::NotTarget {
            state.dispatch_start.claims.refund_attempt(&sid, now);
        }
        return claim_err_response(&id, e);
    }
    // LEDGER FIRST: the claim row, then the text leaves memory. A failed
    // append answers 500 with the hold intact.
    let (of, from) = (id.clone(), actor.clone());
    let appended = append_blocking(&state, &ledger, move |l| {
        let mut row = NewRow::new(now, Kind::Outcome, from);
        row.of = Some(of);
        row.state = Some(OutcomeState::Queued);
        row.reason = Some("claimed".into());
        row.consent = Consent::Free;
        l.append(row)
    })
    .await;
    if let Err(e) = appended {
        tracing::warn!(act = %id, error = %e, "dispatch claim row failed");
        return internal_problem();
    }
    let Some(hold) = state.dispatch_start.claims.take(&id) else {
        // Unreachable under the start lock (claim_check saw it), but never
        // answer a claim with no text.
        return problem(ERR_CLAIM_REFUSED, StatusCode::CONFLICT, "not-held");
    };
    let text = if hold.edited {
        compose_paste_edited(&id, &hold.actor, &hold.actor.harness, &hold.text)
    } else {
        compose_paste(&id, &hold.actor, &hold.actor.harness, &hold.text)
    };
    let interrupt = hold.interrupt;
    no_store_json(
        StatusCode::OK,
        &ClaimReply {
            id,
            text,
            interrupt,
        },
    )
}

// ---------------------------------------------------------------------------
// Report
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportBody {
    session_id: String,
    outcome: String,
    #[serde(default)]
    reason: Option<String>,
}

/// `200` body of a report: the act and its derived state.
#[derive(Debug, Serialize)]
pub struct ReportReply {
    pub id: String,
    pub state: String,
}

/// What an accepted report appends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Reported {
    Delivered,
    Failed(&'static str),
}

/// Validate `outcome` and `reason`: `delivered` takes no reason, `failed`
/// takes one from [`FAIL_REASONS`] (default `extension-failed`).
pub(crate) fn parse_report(outcome: &str, reason: Option<&str>) -> Result<Reported, &'static str> {
    match outcome {
        "delivered" => match reason {
            None => Ok(Reported::Delivered),
            Some(_) => Err("a delivered report takes no reason"),
        },
        "failed" => {
            let r = reason.unwrap_or("extension-failed");
            FAIL_REASONS
                .iter()
                .copied()
                .find(|k| *k == r)
                .map(Reported::Failed)
                .ok_or(
                    "reason must be one of extension-failed, not-idle, send-error, unsupported, \
                     interrupt-unsupported",
                )
        }
        _ => Err("outcome must be delivered or failed"),
    }
}

/// `POST /api/dispatch/{id}/report`.
pub async fn report(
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
        Err(_) => return bad_request("malformed report body"),
    };
    if !marker_id_ok(&parsed.session_id) {
        return bad_request("session_id must be a plain token");
    }
    let what = match parse_report(&parsed.outcome, parsed.reason.as_deref()) {
        Ok(w) => w,
        Err(why) => return bad_request(why),
    };
    if !act_id_ok(&id) {
        return unknown_act(&id);
    }
    let sid = parsed.session_id;
    let now = chrono::Utc::now().timestamp();
    let before = state.dispatch_start.claims.note_attempt(&sid, now);
    let Ok(ledger) = open_ledger(&state).await else {
        return internal_problem();
    };
    let _guard = state.dispatch_start.lock.lock().await;
    let _svc = ensure_service(&state, &ledger).await;
    let rows = match read_rows(&ledger).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "dispatch ledger could not be read");
            return internal_problem();
        }
    };
    let actor = agent(&state, &sid);
    if let Err(e) = rate_check(&rows, &actor, before, now) {
        return e;
    }
    let Some(act) = rows
        .iter()
        .find(|r| r.id == id && crate::routes::dispatch_start::is_act_kind(r.kind))
        .cloned()
    else {
        return unknown_act(&id);
    };
    let Some(claimed) = claim_row(&rows, &act) else {
        return problem(
            ERR_CLAIM_REFUSED,
            StatusCode::CONFLICT,
            format!("{id} was never claimed"),
        );
    };
    if claimed.from.id != sid {
        state.dispatch_start.claims.refund_attempt(&sid, now);
        return problem(
            ERR_NOT_CLAIMER,
            StatusCode::FORBIDDEN,
            format!("{id} was claimed by another session"),
        );
    }
    if reported(&rows, &act, &sid) {
        return problem(
            ERR_CLAIM_REFUSED,
            StatusCode::CONFLICT,
            format!("{id} already reported"),
        );
    }
    if derive_state(act.seq, &rows) != Some(DerivedState::Queued) {
        return problem(
            ERR_CLAIM_REFUSED,
            StatusCode::CONFLICT,
            format!("{id} is no longer queued"),
        );
    }
    let (of, from, what2) = (id.clone(), actor, what.clone());
    let appended = append_blocking(&state, &ledger, move |l| {
        let mut row = NewRow::new(now, Kind::Outcome, from);
        row.of = Some(of);
        row.consent = Consent::Free;
        match what2 {
            Reported::Delivered => row.state = Some(OutcomeState::Delivered),
            Reported::Failed(r) => {
                row.state = Some(OutcomeState::Refused);
                row.reason = Some(r.to_string());
            }
        }
        l.append(row)
    })
    .await;
    if let Err(e) = appended {
        tracing::warn!(act = %id, error = %e, "dispatch report row failed");
        return internal_problem();
    }
    state.dispatch_start.claims.forget(&id);
    let after = read_rows(&ledger)
        .await
        .ok()
        .and_then(|rows| derive_state(act.seq, &rows))
        .map(|s| s.as_wire())
        .unwrap_or_else(|| "unknown".into());
    no_store_json(StatusCode::OK, &ReportReply { id, state: after })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::dispatch::Target;

    fn session(id: &str) -> Actor {
        Actor {
            kind: FromKind::Session,
            id: id.into(),
            harness: "omp".into(),
            strength: Strength::Claimed,
        }
    }

    struct Seed {
        _tmp: tempfile::TempDir,
        l: DispatchLedger,
    }

    fn seed() -> Seed {
        let tmp = tempfile::tempdir().unwrap();
        let paths = kb_core::paths::KbPaths::rooted_at(tmp.path(), "daemon");
        let l = DispatchLedger::open(&paths).unwrap();
        Seed { _tmp: tmp, l }
    }

    impl Seed {
        fn send(&self, to: &str) -> Row {
            let mut n = NewRow::new(100, Kind::Send, session("other"));
            n.consent = Consent::Free;
            n.to = Some(Target {
                session_id: Some(to.into()),
                ..Target::default()
            });
            n.body_raw = Some("hello");
            self.l.append(n).unwrap()
        }
        fn outcome(&self, of: &str, st: OutcomeState, reason: Option<&str>, from: Actor) {
            let mut o = NewRow::new(101, Kind::Outcome, from);
            o.of = Some(of.into());
            o.state = Some(st);
            o.reason = reason.map(str::to_string);
            o.consent = Consent::Free;
            self.l.append(o).unwrap();
        }
        fn policy(&self, reason: &str, sid: Option<&str>) {
            let mut n = NewRow::new(
                102,
                Kind::Policy,
                Actor {
                    kind: FromKind::Operator,
                    id: "op".into(),
                    harness: String::new(),
                    strength: Strength::Operator,
                },
            );
            n.reason = Some(reason.into());
            n.consent = Consent::Free;
            n.to = sid.map(|s| Target {
                session_id: Some(s.into()),
                ..Target::default()
            });
            self.l.append(n).unwrap();
        }
        fn rows(&self) -> Vec<Row> {
            self.l.read_rows().unwrap()
        }
    }

    const NOW: i64 = 1_000;

    #[test]
    fn a_free_held_act_claimed_by_its_target_passes() {
        let s = seed();
        let act = s.send("t-1");
        let held = Some(("t-1", NOW + 900));
        assert_eq!(
            claim_check(&s.rows(), &act, "t-1", held, false, NOW),
            Ok(())
        );
    }

    #[test]
    fn checks_run_in_order_and_each_refuses() {
        let s = seed();
        let act = s.send("t-1");
        let held = Some(("t-1", NOW + 900));
        let rows = s.rows();
        // Wrong session.
        assert_eq!(
            claim_check(&rows, &act, "x-1", held, false, NOW),
            Err(ClaimErr::NotTarget)
        );
        // No hold (a kb-term act, a restart).
        assert_eq!(
            claim_check(&rows, &act, "t-1", None, false, NOW),
            Err(ClaimErr::NotHeld)
        );
        // A bound terminal wins over the hold.
        assert_eq!(
            claim_check(&rows, &act, "t-1", held, true, NOW),
            Err(ClaimErr::BoundToTerm)
        );
        // Expired exactly at the deadline.
        assert_eq!(
            claim_check(&rows, &act, "t-1", Some(("t-1", NOW)), false, NOW),
            Err(ClaimErr::Expired)
        );
        assert_eq!(
            claim_check(&rows, &act, "t-1", Some(("t-1", NOW + 1)), false, NOW),
            Ok(())
        );
        // Injected clock past the 900 s TTL.
        assert_eq!(
            claim_check(&rows, &act, "t-1", held, false, NOW + QUEUE_TTL_SECS + 1),
            Err(ClaimErr::Expired)
        );
    }

    #[test]
    fn pause_hands_off_and_a_closed_act_refuse() {
        let s = seed();
        let act = s.send("t-1");
        let held = Some(("t-1", NOW + 900));
        s.policy("pause", None);
        assert_eq!(
            claim_check(&s.rows(), &act, "t-1", held, false, NOW),
            Err(ClaimErr::Paused)
        );
        s.policy("unpause", None);
        s.policy("hands-off", Some("t-1"));
        assert_eq!(
            claim_check(&s.rows(), &act, "t-1", held, false, NOW),
            Err(ClaimErr::HandsOff)
        );
        s.policy("hands-on", Some("t-1"));
        assert_eq!(
            claim_check(&s.rows(), &act, "t-1", held, false, NOW),
            Ok(())
        );
        s.outcome(&act.id, OutcomeState::Cancelled, None, session("daemon"));
        assert_eq!(
            claim_check(&s.rows(), &act, "t-1", held, false, NOW),
            Err(ClaimErr::NotQueued)
        );
    }

    #[test]
    fn a_second_claim_is_already_claimed_and_a_pending_act_is_not_queued() {
        let s = seed();
        let act = s.send("t-1");
        s.outcome(
            &act.id,
            OutcomeState::Queued,
            Some("claimed"),
            session("t-1"),
        );
        let rows = s.rows();
        assert_eq!(
            claim_check(&rows, &act, "t-1", None, false, NOW),
            Err(ClaimErr::AlreadyClaimed)
        );
        // A claim row from anyone keeps the act queued.
        assert_eq!(derive_state(act.seq, &rows), Some(DerivedState::Queued));
        // Consent: an operator-consent act derives pending-operator.
        let mut n = NewRow::new(100, Kind::Send, session("other"));
        n.consent = Consent::Operator;
        n.to = Some(Target {
            session_id: Some("t-2".into()),
            ..Target::default()
        });
        n.body_raw = Some("x");
        let pend = s.l.append(n).unwrap();
        assert_eq!(
            claim_check(&s.rows(), &pend, "t-2", Some(("t-2", NOW + 9)), false, NOW),
            Err(ClaimErr::NotQueued)
        );
    }

    #[test]
    fn report_parsing_is_closed() {
        assert_eq!(parse_report("delivered", None), Ok(Reported::Delivered));
        assert!(parse_report("delivered", Some("x")).is_err());
        assert_eq!(
            parse_report("failed", None),
            Ok(Reported::Failed("extension-failed"))
        );
        for r in FAIL_REASONS {
            assert!(matches!(parse_report("failed", Some(r)), Ok(Reported::Failed(k)) if k == r));
        }
        assert!(parse_report("failed", Some("because")).is_err());
        assert!(parse_report("seen", None).is_err());
        assert!(parse_report("", None).is_err());
    }

    #[test]
    fn a_report_is_recognised_per_session() {
        let s = seed();
        let act = s.send("t-1");
        assert!(!reported(&s.rows(), &act, "t-1"));
        s.outcome(&act.id, OutcomeState::Delivered, None, session("t-1"));
        assert!(reported(&s.rows(), &act, "t-1"));
        assert!(!reported(&s.rows(), &act, "t-2"));
    }

    fn hold_for(id: &str, text: &str, exp: i64) -> Hold {
        Hold {
            act_id: id.into(),
            session_id: "t-1".into(),
            actor: session("other"),
            text: text.into(),
            expires_at: exp,
            interrupt: false,
            edited: false,
        }
    }

    #[test]
    fn the_store_gives_the_text_out_once_and_keeps_the_deadline() {
        let st = ClaimStore::default();
        assert!(st.put(hold_for("d-1", "secret-text", 5)));
        assert_eq!(st.meta("d-1"), Some(("t-1".to_string(), 5)));
        assert!(st.take("d-1").is_some());
        assert!(st.take("d-1").is_none(), "the text leaves once");
        assert!(st.meta("d-1").is_none());
        assert_eq!(st.open_ids(), vec![("d-1".to_string(), 5)]);
        st.forget("d-1");
        assert!(!st.has_work());
    }

    #[test]
    fn the_store_is_bounded_and_never_evicts() {
        let st = ClaimStore::default();
        for i in 0..HOLD_CAP {
            assert!(st.put(hold_for(&format!("d-{i}"), "x", 9)));
        }
        assert!(!st.put(hold_for("d-extra", "x", 9)));
        // Re-holding an id already stored is not growth.
        assert!(st.put(hold_for("d-0", "y", 9)));
    }

    #[test]
    fn attempts_slide_over_a_minute_and_count_every_try() {
        let st = ClaimStore::default();
        for i in 0..12 {
            assert_eq!(st.note_attempt("s-1", 100), i);
        }
        assert_eq!(st.note_attempt("s-1", 100), 13 - 1);
        // Another session has its own window.
        assert_eq!(st.note_attempt("s-2", 100), 0);
        // A minute later the window is empty again.
        assert_eq!(st.note_attempt("s-1", 100 + ATTEMPT_WINDOW_SECS), 0);
    }

    #[test]
    fn debug_prints_lengths_never_the_text() {
        let h = hold_for("d-1", "SENTINEL-RAW-TEXT", 1);
        let shown = format!("{h:?}");
        assert!(!shown.contains("SENTINEL"), "{shown}");
        assert!(shown.contains("text_len"));
        let st = ClaimStore::default();
        st.put(h);
        assert!(!format!("{st:?}").contains("SENTINEL"));
    }

    // ---- expiry, where it is written: the sweeper and the claim handler ----

    const SENTINEL: &str = "ghp_expiryS3ntinelQ7W8e9R0t1Y2u3I4o5P6";

    struct Rig {
        tmp: tempfile::TempDir,
        state: Arc<KbHandles>,
        ledger: Arc<DispatchLedger>,
    }

    async fn rig() -> Rig {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Arc::new(kb_core::paths::KbPaths::rooted_at(tmp.path(), "claim-exp"));
        let cfg = kb_core::config::KbConfig {
            dispatch: kb_core::config::DispatchSection {
                enabled: Some(true),
                ..Default::default()
            },
            ..Default::default()
        };
        let state = Arc::new(
            KbHandles::new("claim-exp".into(), paths, chrono::Utc::now())
                .with_config(cfg, std::path::PathBuf::from("/tmp/claim-exp.toml")),
        );
        let ledger = state.dispatch_ledger().unwrap();
        // Boot expiry runs now, before any act exists.
        let _svc = ensure_service(&state, &ledger).await;
        Rig { tmp, state, ledger }
    }

    impl Rig {
        fn send_to_t1(&self) -> Row {
            let mut n = NewRow::new(100, Kind::Send, session("other"));
            n.consent = Consent::Free;
            n.to = Some(Target {
                session_id: Some("t-1".into()),
                ..Target::default()
            });
            // The ledger holds the SCRUBBED copy only.
            n.body_raw = Some("scrubbed copy");
            self.ledger.append(n).unwrap()
        }
        fn outcome(&self, of: &str, st: OutcomeState, reason: Option<&str>, from: Actor) {
            let mut o = NewRow::new(101, Kind::Outcome, from);
            o.of = Some(of.into());
            o.state = Some(st);
            o.reason = reason.map(str::to_string);
            o.consent = Consent::Free;
            self.ledger.append(o).unwrap();
        }
        fn derived(&self, act: &Row) -> String {
            let rows = self.ledger.read_rows().unwrap();
            derive_state(act.seq, &rows)
                .map(|s| s.as_wire())
                .unwrap_or_default()
        }
        fn expired_rows(&self, id: &str) -> usize {
            self.ledger
                .read_rows()
                .unwrap()
                .iter()
                .filter(|r| {
                    r.kind == Kind::Outcome
                        && r.of.as_deref() == Some(id)
                        && r.state == Some(OutcomeState::Expired)
                        && r.reason.as_deref() == Some("ttl")
                })
                .count()
        }
        fn sentinel_on_disk(&self) -> Vec<String> {
            fn walk(dir: &std::path::Path, hits: &mut Vec<String>) {
                let Ok(rd) = std::fs::read_dir(dir) else {
                    return;
                };
                for ent in rd.flatten() {
                    let p = ent.path();
                    if p.is_dir() {
                        walk(&p, hits);
                    } else if let Ok(b) = std::fs::read(&p) {
                        if b.windows(SENTINEL.len()).any(|w| w == SENTINEL.as_bytes()) {
                            hits.push(p.display().to_string());
                        }
                    }
                }
            }
            let mut hits = Vec::new();
            walk(self.tmp.path(), &mut hits);
            hits
        }
        fn hold(&self, act: &Row, expires_at: i64) {
            let mut h = hold_for(&act.id, SENTINEL, expires_at);
            h.session_id = "t-1".into();
            assert!(self.state.dispatch_start.claims.put(h));
        }
    }

    async fn call_claim(r: &Rig, id: &str, sid: &str) -> StatusCode {
        let peer: SocketAddr = "127.0.0.1:5555".parse().unwrap();
        claim(
            State(r.state.clone()),
            ConnectInfo(peer),
            Extension(ident(IdentitySource::Loopback)),
            HeaderMap::new(),
            Path(id.to_string()),
            Bytes::from(serde_json::json!({ "session_id": sid }).to_string()),
        )
        .await
        .status()
    }

    async fn call_report(r: &Rig, id: &str, sid: &str) -> StatusCode {
        let peer: SocketAddr = "127.0.0.1:5555".parse().unwrap();
        report(
            State(r.state.clone()),
            ConnectInfo(peer),
            Extension(ident(IdentitySource::Loopback)),
            HeaderMap::new(),
            Path(id.to_string()),
            Bytes::from(
                serde_json::json!({ "session_id": sid, "outcome": "delivered" }).to_string(),
            ),
        )
        .await
        .status()
    }

    #[tokio::test]
    async fn the_sweeper_expires_an_unclaimed_hold_at_its_deadline_and_drops_the_text() {
        let r = rig().await;
        let act = r.send_to_t1();
        r.hold(&act, NOW + QUEUE_TTL_SECS);
        sweep_once(&r.state, NOW + QUEUE_TTL_SECS - 1).await;
        assert_eq!(r.derived(&act), "queued", "not due yet");
        assert!(r.state.dispatch_start.claims.meta(&act.id).is_some());
        assert_eq!(r.expired_rows(&act.id), 0);
        sweep_once(&r.state, NOW + QUEUE_TTL_SECS).await;
        assert_eq!(r.derived(&act), "expired");
        assert_eq!(r.expired_rows(&act.id), 1);
        assert!(r.state.dispatch_start.claims.take(&act.id).is_none());
        assert!(!r.state.dispatch_start.claims.has_work());
        // A second sweep writes nothing more.
        sweep_once(&r.state, NOW + QUEUE_TTL_SECS + 60).await;
        assert_eq!(r.expired_rows(&act.id), 1);
        // A later claim and report are refused 409.
        assert_eq!(call_claim(&r, &act.id, "t-1").await, StatusCode::CONFLICT);
        assert_eq!(call_report(&r, &act.id, "t-1").await, StatusCode::CONFLICT);
        assert!(
            r.sentinel_on_disk().is_empty(),
            "{:?}",
            r.sentinel_on_disk()
        );
    }

    #[tokio::test]
    async fn the_sweeper_expires_a_claimed_but_unreported_act_and_a_late_report_is_refused() {
        let r = rig().await;
        let act = r.send_to_t1();
        r.hold(&act, NOW + QUEUE_TTL_SECS);
        // The claim happened: its row is in, the text left memory, the
        // deadline stays until a report.
        r.outcome(
            &act.id,
            OutcomeState::Queued,
            Some("claimed"),
            session("t-1"),
        );
        assert!(r.state.dispatch_start.claims.take(&act.id).is_some());
        sweep_once(&r.state, NOW + QUEUE_TTL_SECS - 1).await;
        assert_eq!(r.derived(&act), "queued");
        sweep_once(&r.state, NOW + QUEUE_TTL_SECS).await;
        assert_eq!(r.derived(&act), "expired");
        assert_eq!(r.expired_rows(&act.id), 1);
        assert_eq!(call_report(&r, &act.id, "t-1").await, StatusCode::CONFLICT);
        assert!(r.sentinel_on_disk().is_empty());
    }

    #[tokio::test]
    async fn the_sweeper_drops_the_text_of_an_act_that_closed_after_the_hold() {
        let r = rig().await;
        let act = r.send_to_t1();
        r.hold(&act, NOW + QUEUE_TTL_SECS);
        r.outcome(
            &act.id,
            OutcomeState::Refused,
            Some("denied"),
            session("t-1"),
        );
        // Not due, but no longer queued: the text goes, and no expiry row.
        sweep_once(&r.state, NOW).await;
        assert!(r.state.dispatch_start.claims.take(&act.id).is_none());
        assert!(!r.state.dispatch_start.claims.has_work());
        assert_eq!(r.expired_rows(&act.id), 0);
        assert_eq!(call_claim(&r, &act.id, "t-1").await, StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn an_expired_claim_closes_the_act_drops_the_text_and_answers_409() {
        let r = rig().await;
        let act = r.send_to_t1();
        // A deadline already behind the real clock.
        r.hold(&act, chrono::Utc::now().timestamp() - 5);
        assert_eq!(call_claim(&r, &act.id, "t-1").await, StatusCode::CONFLICT);
        assert_eq!(r.derived(&act), "expired");
        assert_eq!(r.expired_rows(&act.id), 1);
        assert!(r.state.dispatch_start.claims.take(&act.id).is_none());
        // Again: still 409, and no second expiry row.
        assert_eq!(call_claim(&r, &act.id, "t-1").await, StatusCode::CONFLICT);
        assert_eq!(r.expired_rows(&act.id), 1);
        assert_eq!(call_report(&r, &act.id, "t-1").await, StatusCode::CONFLICT);
        assert!(
            r.sentinel_on_disk().is_empty(),
            "{:?}",
            r.sentinel_on_disk()
        );
    }

    #[tokio::test]
    async fn holding_an_act_starts_the_sweeper_once() {
        let r = rig().await;
        let act = r.send_to_t1();
        let rows = r.ledger.read_rows().unwrap();
        assert!(!r
            .state
            .dispatch_start
            .claims
            .sweeping
            .load(Ordering::SeqCst));
        hold(
            &r.state,
            &rows,
            &act,
            "t-1",
            &session("other"),
            SENTINEL,
            HoldHow::default(),
            NOW,
        )
        .unwrap();
        assert!(r
            .state
            .dispatch_start
            .claims
            .sweeping
            .load(Ordering::SeqCst));
        assert_eq!(
            r.state.dispatch_start.claims.meta(&act.id),
            Some(("t-1".to_string(), NOW + QUEUE_TTL_SECS))
        );
    }

    fn ident(source: IdentitySource) -> Identity {
        Identity {
            user: "operator".into(),
            source,
        }
    }

    #[test]
    fn seam_rule_truth_table_over_every_identity_source() {
        let sources = [
            IdentitySource::Header,
            IdentitySource::Token,
            IdentitySource::Legacy,
            IdentitySource::Loopback,
            IdentitySource::Unauthenticated,
        ];
        for src in sources {
            let id = ident(src);
            // A loopback caller is admitted under both constants.
            assert!(seam_caller_ok(true, &id, Admit::Loopback), "{src:?}");
            assert!(seam_caller_ok(true, &id, Admit::LoopbackOrToken), "{src:?}");
            // Off loopback, a `Loopback` seam admits nobody.
            assert!(!seam_caller_ok(false, &id, Admit::Loopback), "{src:?}");
            // Off loopback, only a token-authenticated caller is admitted.
            let want = matches!(src, IdentitySource::Token | IdentitySource::Legacy);
            assert_eq!(
                seam_caller_ok(false, &id, Admit::LoopbackOrToken),
                want,
                "{src:?}"
            );
        }
    }

    #[test]
    fn claim_fork_and_the_rest_all_admit_a_token() {
        assert_eq!(ADMIT_CLAIM, Admit::LoopbackOrToken);
        assert_eq!(ADMIT_FORK, Admit::LoopbackOrToken);
        assert_eq!(ADMIT_SEAM, Admit::LoopbackOrToken);
    }
}
