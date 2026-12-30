//! kbt2 DISP45 (sessctl unit U4.5) -- the keys fallback routes.
//!
//! - `GET /api/dispatch/keys-offer?session_id=` -> `{keys_offer: null | {...}}`:
//!   what the Dispatch board may offer for a session blocked on a permission
//!   dialog that has no hook request: the tool, the argument hash and the
//!   block instant the card must send back verbatim, the two button labels
//!   and, when no key may be sent, `why`.
//! - `POST /api/dispatch/keys-answer {session_id, decision, tool, args_sha,
//!   blocked_since_unix}`: the operator's tap. The daemon compares the body
//!   with the live registry's blocked request, looks for the dialog on the
//!   screen (all of it, and for the allow key one that shows the command the
//!   card shows), then writes ONE single-use key (`dispatch_keys::KEY_MAP`)
//!   into the session's terminal.
//!
//! Both are a bodiless 404 unless `[dispatch] enabled` AND
//! `[dispatch] keys_fallback` are on, then sit behind the terminal-tier gate
//! (the POST through `operator_gate`, like `perm-decision`; the GET through
//! the terminal tier's read gate): no token caller, no loopback bypass. An
//! agent never reaches either, and an agent's proposal stays on `permit`.
//!
//! The card shows the registry's scrubbed summary. When the scrub changed it
//! the allow key is refused like an allow on a permission card
//! (`text-redacted`), before the block's one key sequence is spent, so the
//! deny key still works.
//!
//! No ledger row: the ledger's `Kind` set is frozen, so the act leaves one
//! audit line (`keys-allowed`, `keys-denied`, `keys-refused:<why>`) carrying
//! the session, terminal and tool, never an argument and never a byte of the
//! terminal.

use std::sync::Arc;
use std::time::Instant;

use axum::body::{Body, Bytes};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::Extension;
use kb_core::dispatch::{derive_state, DerivedState};
use serde::{Deserialize, Serialize};

use crate::dispatch_delivery::KeySend;
use crate::dispatch_keys::{
    precheck, resolve, DialogFacts, NoMap, Refuse, TranscriptProbe, VersionProbe, DENY_CAPTION,
};
use crate::middleware::Identity;
use crate::routes::dispatch_api::NOTE_REDACTED_CALL;
use crate::routes::dispatch_claim::open_ledger;
use crate::routes::dispatch_ops::operator_gate;
use crate::routes::dispatch_perm::{is_perm, redacted_refusal};
use crate::routes::dispatch_start::{
    bad_request, bodiless_404, ensure_service, internal_problem, no_store_json, problem, read_rows,
};
use crate::routes::terms::screen_text;
use crate::state::KbHandles;
use crate::terminal::ask;
use crate::terminal::gate::gate_read;

const ERR_STALE_DIALOG: &str = "urn:kb:errors:stale-dialog";
const ERR_ALREADY_ANSWERED: &str = "urn:kb:errors:already-answered";
const ERR_HOOK_PENDING: &str = "urn:kb:errors:hook-pending";
const ERR_NO_KEY_MAP: &str = "urn:kb:errors:no-key-map";
const ERR_KEYS_REFUSED: &str = "urn:kb:errors:keys-refused";
const ERR_RUNNER_UNAVAILABLE: &str = "urn:kb:errors:runner-unavailable";

const BODY_MAX: usize = 8 * 1024;

/// `[dispatch] enabled` AND `[dispatch] keys_fallback`.
async fn keys_on(state: &KbHandles) -> bool {
    let cfg = state.config.read().await;
    cfg.dispatch.enabled() && cfg.dispatch.keys_fallback()
}

/// A session id the routes accept: 1..=128 characters, no control one.
fn session_ok(s: &str) -> bool {
    (1..=128).contains(&s.len()) && !s.chars().any(|c| c.is_control())
}

/// What the registry says about `sid`'s dialog right now.
fn registry_facts(state: &KbHandles, sid: &str) -> Option<DialogFacts> {
    let now = chrono::Utc::now().timestamp();
    state
        .live_registry
        .snapshot(now)
        .into_iter()
        .find(|(row, _, _)| row.session_id == sid)
        .map(|(row, _, _)| {
            let mut f = DialogFacts::from_row(&row);
            // The verified binding only: a row whose terminal a newer session
            // stole (or that was never bound) is not the terminal's winner and
            // reports no terminal, so the answer is refused, never sent there.
            f.term = state.live_registry.bound_term_ignoring_silence(sid);
            f
        })
}

/// Whether a hook permission request for `sid` is still waiting for the
/// operator, or has his answer and not handed it to the hook yet (the hook path
/// wins over keys).
async fn hook_pending(state: &Arc<KbHandles>, sid: &str) -> Result<bool, ()> {
    let now = chrono::Utc::now().timestamp();
    if state.dispatch_start.perms.hands_over(sid, now) {
        return Ok(true);
    }
    let ledger = open_ledger(state).await?;
    let rows = read_rows(&ledger).await.map_err(|e| {
        tracing::warn!(error = %e, "dispatch ledger could not be read");
    })?;
    Ok(rows.iter().any(|r| {
        is_perm(r)
            && (r.from.id == sid
                || r.to.as_ref().and_then(|t| t.session_id.as_deref()) == Some(sid))
            && derive_state(r.seq, &rows) == Some(DerivedState::PendingOperator)
    }))
}

/// The harness version family of `sid`, read off the live path.
async fn family_of_session(state: &Arc<KbHandles>, harness: &str, sid: &str) -> Option<String> {
    let root = state.config.read().await.sessions.resolved_live_dir();
    let probe = TranscriptProbe { root };
    let (h, s) = (harness.to_string(), sid.to_string());
    tokio::task::spawn_blocking(move || probe.family(&h, &s))
        .await
        .ok()
        .flatten()
}

// ---------------------------------------------------------------------------
// GET /api/dispatch/keys-offer
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct OfferQuery {
    session_id: String,
}

#[derive(Debug, Serialize)]
pub struct KeysOffer {
    pub session_id: String,
    pub tool: String,
    pub args_sha: String,
    pub blocked_since_unix: i64,
    /// Present exactly when a key may be sent (see `text_redacted` for the
    /// allow key).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_label: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deny_label: Option<&'static str>,
    /// What the Deny key does besides denying.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deny_note: Option<&'static str>,
    /// The secrets scrub changed the summary the card shows: the allow key is
    /// refused (409 `text-redacted`), the deny key is not.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub text_redacted: bool,
    /// The sentence that says so on the card.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub consent_note: Option<&'static str>,
    /// Present exactly when no key may be sent: the plain reason.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct OfferReply {
    pub keys_offer: Option<KeysOffer>,
}

fn offer_reply(offer: Option<KeysOffer>) -> Response<Body> {
    no_store_json(StatusCode::OK, &OfferReply { keys_offer: offer })
}

/// `GET /api/dispatch/keys-offer?session_id=`.
pub async fn offer(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Query(q): Query<OfferQuery>,
) -> Response<Body> {
    if !keys_on(&state).await {
        return bodiless_404();
    }
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    if !session_ok(&q.session_id) {
        return bad_request("session_id is not a plain session id");
    }
    let sid = q.session_id;
    let facts = registry_facts(&state, &sid);
    let Ok(pending) = hook_pending(&state, &sid).await else {
        return internal_problem();
    };
    // No card: nothing blocked on a permission, no terminal, a hook request
    // waiting (the normal permission card is the answer path then).
    let f = match precheck(facts.as_ref(), pending) {
        Ok(f) => f,
        Err(_) => return offer_reply(None),
    };
    let since = f.blocked_since_unix.unwrap_or_default();
    let mut out = KeysOffer {
        session_id: sid.clone(),
        tool: f.tool.clone().unwrap_or_default(),
        args_sha: f.args_sha.clone(),
        blocked_since_unix: since,
        allow_label: None,
        deny_label: None,
        deny_note: None,
        text_redacted: false,
        consent_note: None,
        why: None,
    };
    let family = family_of_session(&state, &f.harness, &sid).await;
    match resolve(&f, family) {
        Ok(entry) => {
            let spent = state
                .dispatch_start
                .current()
                .is_some_and(|s| s.key_slot_spent(&sid, since));
            if spent {
                out.why = Some("already answered".to_string());
            } else {
                out.allow_label = Some(entry.allow_label);
                out.deny_label = Some(entry.deny_label);
                out.deny_note = Some(DENY_CAPTION);
                out.text_redacted = f.redacted;
                out.consent_note = f.redacted.then_some(NOTE_REDACTED_CALL);
            }
        }
        Err(Refuse::NoMap(n)) => out.why = Some(n.reason()),
        Err(_) => return offer_reply(None),
    }
    offer_reply(Some(out))
}

// ---------------------------------------------------------------------------
// POST /api/dispatch/keys-answer
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerBody {
    session_id: String,
    decision: String,
    tool: String,
    args_sha: String,
    blocked_since_unix: i64,
}

#[derive(Debug, Serialize)]
pub struct KeysSent {
    pub state: &'static str,
    pub decision: &'static str,
}

/// One audit line: ids and labels only, never arguments or terminal bytes.
fn audit(sid: &str, term: &str, tool: &str, reason: &str) {
    tracing::info!(
        target: "kb_server::dispatch::audit",
        act = "keys",
        kind = "keys",
        session = ?sid,
        term = ?term,
        tool = ?tool,
        reason = ?reason,
        "dispatch act"
    );
}

fn stale(detail: impl Into<String>) -> Response<Body> {
    problem(ERR_STALE_DIALOG, StatusCode::CONFLICT, detail)
}

fn refusal(r: Refuse, sid: &str, tool: &str) -> Response<Body> {
    match r {
        Refuse::Stale(why) => {
            audit(sid, "", tool, "keys-refused:stale-dialog");
            stale(format!("the dialog is gone: {why}"))
        }
        Refuse::HookPending => {
            audit(sid, "", tool, "keys-refused:hook-pending");
            problem(
                ERR_HOOK_PENDING,
                StatusCode::CONFLICT,
                "a hook request for this session is pending: answer that card",
            )
        }
        Refuse::NoMap(n) => {
            audit(sid, "", tool, "keys-refused:no-key-map");
            no_map(&n)
        }
    }
}

fn no_map(n: &NoMap) -> Response<Body> {
    problem(ERR_NO_KEY_MAP, StatusCode::UNPROCESSABLE_ENTITY, n.reason())
}

/// `POST /api/dispatch/keys-answer`.
pub async fn answer(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if !keys_on(&state).await {
        return bodiless_404();
    }
    if let Err(e) = operator_gate(&state, &headers, &identity).await {
        return e;
    }
    if body.len() > BODY_MAX {
        return bad_request("request body over 8 KiB");
    }
    let req: AnswerBody = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(_) => return bad_request("malformed keys-answer body"),
    };
    let (allow, decision) = match req.decision.as_str() {
        "allow" => (true, "allow"),
        "deny" => (false, "deny"),
        _ => return bad_request("decision must be allow or deny"),
    };
    if !session_ok(&req.session_id) {
        return bad_request("session_id is not a plain session id");
    }
    let sid = req.session_id.clone();
    // A block that already had its one key sequence: before everything else,
    // so a second tap reads `already-answered` whatever the registry shows.
    if state
        .dispatch_start
        .current()
        .is_some_and(|s| s.key_slot_spent(&sid, req.blocked_since_unix))
    {
        audit(&sid, "", &req.tool, "keys-refused:already-answered");
        return problem(
            ERR_ALREADY_ANSWERED,
            StatusCode::CONFLICT,
            "this block already had its one key sequence",
        );
    }
    // Eligibility: cheap tests first, then the version read, then the table.
    let facts = registry_facts(&state, &sid);
    let Ok(pending) = hook_pending(&state, &sid).await else {
        return internal_problem();
    };
    let f = match precheck(facts.as_ref(), pending) {
        Ok(f) => f,
        Err(r) => return refusal(r, &sid, &req.tool),
    };
    let family = family_of_session(&state, &f.harness, &sid).await;
    let entry = match resolve(&f, family) {
        Ok(e) => e,
        Err(r) => return refusal(r, &sid, &req.tool),
    };
    // Compare-and-send, first half: the tap must be for the dialog the
    // registry shows now.
    let tool = f.tool.clone().unwrap_or_default();
    if f.tool.as_deref() != Some(req.tool.as_str())
        || f.args_sha != req.args_sha
        || f.blocked_since_unix != Some(req.blocked_since_unix)
    {
        audit(&sid, "", &tool, "keys-refused:stale-dialog");
        return stale("the dialog changed since the card was drawn");
    }
    if allow && f.redacted {
        audit(&sid, "", &tool, "keys-refused:text-redacted");
        return redacted_refusal("this call");
    }
    let term = f.term.clone().unwrap_or_default();
    let Ok(ledger) = open_ledger(&state).await else {
        return internal_problem();
    };
    let svc = ensure_service(&state, &ledger).await;
    let key = (if allow { entry.allow } else { entry.deny }).input();
    // The list and the phone's answer bar answer the same prompts: one lock
    // around the read of the screen and the write. The registry can say for
    // minutes that an answered dialog still waits, so a dialog has to be on the
    // screen. (Only claude has a key map: its prompts are known without the
    // request.)
    svc.open_viewer(&term).await;
    let mut last = state.terminals.answers.hold(&term).await;
    let began = Instant::now();
    let Some(screen) = screen_text(&state, &term).await else {
        audit(&sid, &term, &tool, "keys-refused:screen-unread");
        return problem(
            ERR_KEYS_REFUSED,
            StatusCode::CONFLICT,
            "the screen could not be read: nothing was sent",
        );
    };
    let found = ask::find(&f.harness, None, None, &screen);
    last.saw(&found, began);
    let prompt = match found {
        Ok(prompt) => prompt,
        Err(ask::Unseen::Nothing) => {
            // It may have its answer: the row says so after a look.
            state.terminals.asks.typed(&term);
            audit(&sid, &term, &tool, "keys-refused:stale-dialog");
            return stale("the terminal shows no question: nothing was sent");
        }
        Err(ask::Unseen::Cut) => {
            audit(&sid, &term, &tool, "keys-refused:dialog-cut");
            return problem(
                ERR_KEYS_REFUSED,
                StatusCode::CONFLICT,
                "the question does not fit on the screen: answer in the terminal",
            );
        }
    };
    // The registry may still name an earlier dialog than the one that is drawn.
    let shown = f.summary.as_deref().is_some_and(|s| prompt.says(s));
    if allow && (prompt.abridged || !shown) {
        audit(&sid, &term, &tool, "keys-refused:other-dialog");
        return stale("the terminal does not show this command whole: nothing was sent");
    }
    if last.was_for(&prompt.token) {
        audit(&sid, &term, &tool, "keys-refused:already-answered");
        return problem(
            ERR_ALREADY_ANSWERED,
            StatusCode::CONFLICT,
            "this question was answered already",
        );
    }
    if state
        .terminals
        .operator_input
        .typed_within(&term, ask::JUST_TYPED)
    {
        audit(&sid, &term, &tool, "keys-refused:just-typed");
        return problem(
            ERR_KEYS_REFUSED,
            StatusCode::CONFLICT,
            "somebody just typed in the terminal: look at the question again",
        );
    }
    last.note(prompt.token);
    // Second half: the registry is re-read right before the write, with no
    // await between that read and the runner call.
    let before = f.clone();
    let st = state.clone();
    let sid2 = sid.clone();
    let out = svc
        .send_answer_key(&term, &sid, req.blocked_since_unix, key, move || {
            registry_facts(&st, &sid2).is_some_and(|now| before.same_dialog(&now))
        })
        .await;
    if !matches!(out, KeySend::Sent | KeySend::Unavailable) {
        last.forget();
    }
    drop(last);
    match out {
        KeySend::Sent => {
            state.terminals.asks.typed(&term);
            audit(
                &sid,
                &term,
                &tool,
                if allow { "keys-allowed" } else { "keys-denied" },
            );
            no_store_json(
                StatusCode::OK,
                &KeysSent {
                    state: "sent",
                    decision,
                },
            )
        }
        KeySend::AlreadyAnswered => {
            audit(&sid, &term, &tool, "keys-refused:already-answered");
            problem(
                ERR_ALREADY_ANSWERED,
                StatusCode::CONFLICT,
                "this block already had its one key sequence",
            )
        }
        KeySend::Stale => {
            audit(&sid, &term, &tool, "keys-refused:stale-dialog");
            stale("the dialog changed before the key was written: nothing was sent")
        }
        KeySend::Gone => {
            audit(&sid, &term, &tool, "keys-refused:gone");
            stale("the terminal is gone")
        }
        KeySend::Refused(code) => {
            audit(&sid, &term, &tool, &format!("keys-refused:{code}"));
            problem(
                ERR_KEYS_REFUSED,
                StatusCode::CONFLICT,
                format!("the terminal refused the key: {code}"),
            )
        }
        KeySend::Unavailable => {
            audit(&sid, &term, &tool, "keys-refused:runner-unavailable");
            problem(
                ERR_RUNNER_UNAVAILABLE,
                StatusCode::BAD_GATEWAY,
                "the terminal runner is not reachable",
            )
        }
    }
}
