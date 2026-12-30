//! kbt2 DISP23 (sessctl unit U2.3) — `POST /api/dispatch` with
//! `kind=send|stop|reply`: an agent talks to its OWN CHAIN.
//!
//! `routes::dispatch_start::start` peeks at `kind` and hands these three to
//! [`handle`]; `kind=start` never gets here. Same `auth_bearer`, same
//! bodiless 404 when `[dispatch]` is off, same caller classification (the
//! terminal-tier `gate` passing is the operator, everything else a CLAIMED
//! agent, never `verified`), same per-sender rate cap, same start lock.
//!
//! What each verb does, in order:
//!
//! 1. Validate (400, nothing written): size, character rules, token shapes.
//! 2. Resolve the target and decide CONSENT from the ledger alone.
//! 3. LEDGER FIRST: append the act row. A failed append delivers nothing.
//!    Every refusal appends `outcome{refused, reason}` after it.
//! 4. Refusals, in order: global pause (503; a `stop` is admitted during a
//!    pause, every other verb is refused), rate cap (429), self-send,
//!    unknown / unbound target, target outside kb-term, stopped chain,
//!    duplicate, cycle. A refusal closes the act.
//! 5. Consent. The operator is `free`. An agent is `free` only on its own
//!    chain. For a verb that types into a terminal (`send`, `reply`) it also
//!    needs `dispatch_start::Standing::Verified` (a terminal the runner
//!    vouched for, and no caller from another address); a `stop` or an `ask`
//!    types nothing and needs only a session the live registry knows:
//!    - `send`: the target is a DESCENDANT of the sender
//!      ([`kb_core::dispatch::descendants`]);
//!    - `reply`: the replier is the recipient of the act it answers, and the
//!      reply goes to that act's sender;
//!    - `stop`: the sender sent the QUEUED act, or the act is a start whose
//!      bound child is a descendant of the sender.
//!
//!    Anything else is recorded `pending-operator`: 202, nothing delivered,
//!    nothing cancelled. (The tap that releases it is a later unit's.) A
//!    stop that waits for the operator is written WITHOUT `of` (the act it
//!    names rides in `parent`), because derivation cancels an undelivered
//!    act on ANY `stop` row that has `of`.
//! 6. A free `send`/`reply` is pasted through the delivery service
//!    ([`Op::PasteEnter`]) with the `[kb-dispatch d-N from ...]` marker as
//!    line one (a text whose first character is `/` is a slash command: it
//!    is pasted ALONE, single line only, see `compose_paste`). A busy target holds the act `queued` until its `turn_end`
//!    beat (the beat route calls the service), a blocked target is refused
//!    `target-blocked`, a hands-off one `hands-off`.
//! 7. A free `stop` of a queued act cancels it now (the held text is
//!    dropped). A free stop of a RUNNING own child sends no key and kills no
//!    terminal: it records the stop and marks the chain so that no further
//!    act is delivered to that child ([`kb_core::dispatch::stopped_sessions`]).
//!    Interrupting a running turn is its own verb (`interrupt`, DISP33): it is
//!    never free, for any caller, and is recorded `pending-operator`.
//!
//! DISP36 adds `kind=ask` (a side question by linked fork): same consent,
//! same refusals, same rate cap, but NOTHING is pasted or held. The act only
//! waits to be released (free, or the operator's approve), and the asking
//! CLI then runs the fork itself (`routes::dispatch_ask`).
//!
//! Text discipline is the start route's: the raw text reaches the runner and
//! the in-memory queue only; the ledger holds the scrubbed copy; no log line,
//! audit line, event or error string carries it.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use kb_core::dispatch::{
    bound_child, derive_state, descendants, stopped_sessions, Actor, Consent, DerivedState,
    DispatchLedger, FromKind, Kind, NewRow, OutcomeState, Row, Strength, Target,
    DUPLICATE_WINDOW_SECS, QUEUE_TTL_SECS, RATE_PER_MIN_PER_SENDER,
};
use serde::Deserialize;

use crate::dispatch_delivery::{
    AuditCtx, DeliveryService, Op, PolicyView, SubmitError, SubmitOutcome,
};
use crate::dispatch_slash::{agent_needs_ok, classify, panel_detail, SlashCatalogue, SlashClass};
use crate::middleware::{is_loopback_origin, Identity};
use crate::routes::dispatch_start::{
    append_blocking, bad_request, compose, compose_paste, ensure_service, internal_problem,
    is_act_kind, marker_id_ok, no_store_json, pending_full, problem, prompt_problem, read_rows,
    recent_acts, refusal_response, refuse_row, sender_harness, sender_verified, standing, Lineage,
    Standing, ERR_INTERNAL, ERR_REFUSED, WHY_SLASH_WORDS,
};
use crate::state::KbHandles;
use crate::terminal::gate::gate;

const ERR_UNKNOWN_ACT: &str = "urn:kb:errors:dispatch-unknown";
/// DISPSLASH: a text that opens a panel in the terminal is never pasted.
pub(crate) const ERR_SLASH_PANEL: &str = "urn:kb:errors:slash-panel";
/// What a pending Unknown slash command says in the CLI text.
const WAIT_SLASH_UNKNOWN: &str = "waiting for the operator: this slash command is not known to \
kb and may open a panel that only Esc closes";

/// The three verbs this module serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verb {
    Send,
    Stop,
    Reply,
    /// DISP36: a side question, answered by a fork the CLI runs locally.
    /// Nothing is ever pasted into the target.
    Ask,
    /// DISP32: launch a finished session again (`routes::dispatch_resume`).
    Resume,
    /// DISP33: stop the target's turn, then deliver. Always waits for the
    /// operator.
    Interrupt,
    /// DISP41: answer a Claude `AskUserQuestion` recorded by the ask hook
    /// (`routes::dispatch_question`). Nothing is pasted.
    Answer,
}

impl Verb {
    /// The verb a request `kind` names, or `None` (start and anything else
    /// stay on the start path).
    pub(crate) fn parse(kind: &str) -> Option<Self> {
        match kind {
            "send" => Some(Verb::Send),
            "stop" => Some(Verb::Stop),
            "reply" => Some(Verb::Reply),
            "ask" => Some(Verb::Ask),
            "resume" => Some(Verb::Resume),
            "interrupt" => Some(Verb::Interrupt),
            "answer" => Some(Verb::Answer),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Wire
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SendBody {
    kind: String,
    to: String,
    text: String,
    #[serde(default)]
    session_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StopBody {
    kind: String,
    of: String,
    #[serde(default)]
    session_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplyBody {
    kind: String,
    of: String,
    text: String,
    #[serde(default)]
    session_id: Option<String>,
}

/// `resume`: exactly one of `of` / `to` names the session.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResumeBody {
    kind: String,
    #[serde(default)]
    of: Option<String>,
    #[serde(default)]
    to: Option<String>,
    text: String,
    #[serde(default)]
    session_id: Option<String>,
}

/// DISP41 `answer`: one exact option label per recorded question.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerBody {
    kind: String,
    of: String,
    options: Vec<String>,
    #[serde(default)]
    session_id: Option<String>,
}

/// A parsed, validated request.
struct Req {
    /// `to` (send) or `of` (stop, reply, answer).
    subject: String,
    text: Option<String>,
    session_id: Option<String>,
    /// `answer` only: the chosen labels.
    options: Vec<String>,
}

/// `d-<digits>`.
pub(crate) fn act_id_ok(s: &str) -> bool {
    s.strip_prefix("d-")
        .is_some_and(|n| !n.is_empty() && n.len() <= 18 && n.bytes().all(|b| b.is_ascii_digit()))
}

#[allow(clippy::result_large_err)]
fn parse(verb: Verb, body: &[u8]) -> Result<Req, Response<Body>> {
    let mut options: Vec<String> = Vec::new();
    let (kind, subject, text, session_id, want) = match verb {
        Verb::Answer => {
            let b: AnswerBody =
                serde_json::from_slice(body).map_err(|_| bad_request("malformed answer body"))?;
            options = b.options;
            (b.kind, b.of, None, b.session_id, "answer")
        }
        Verb::Send => {
            let b: SendBody =
                serde_json::from_slice(body).map_err(|_| bad_request("malformed send body"))?;
            (b.kind, b.to, Some(b.text), b.session_id, "send")
        }
        Verb::Ask => {
            let b: SendBody =
                serde_json::from_slice(body).map_err(|_| bad_request("malformed ask body"))?;
            (b.kind, b.to, Some(b.text), b.session_id, "ask")
        }
        Verb::Stop => {
            let b: StopBody =
                serde_json::from_slice(body).map_err(|_| bad_request("malformed stop body"))?;
            (b.kind, b.of, None, b.session_id, "stop")
        }
        Verb::Reply => {
            let b: ReplyBody =
                serde_json::from_slice(body).map_err(|_| bad_request("malformed reply body"))?;
            (b.kind, b.of, Some(b.text), b.session_id, "reply")
        }
        Verb::Resume => {
            let b: ResumeBody =
                serde_json::from_slice(body).map_err(|_| bad_request("malformed resume body"))?;
            let subject = match (b.of, b.to) {
                (Some(s), None) | (None, Some(s)) => s,
                _ => return Err(bad_request("resume needs exactly one of of / to")),
            };
            (b.kind, subject, Some(b.text), b.session_id, "resume")
        }
        Verb::Interrupt => {
            let b: SendBody = serde_json::from_slice(body)
                .map_err(|_| bad_request("malformed interrupt body"))?;
            (b.kind, b.to, Some(b.text), b.session_id, "interrupt")
        }
    };
    if kind != want {
        return Err(bad_request(format!("kind must be \"{want}\"")));
    }
    match verb {
        Verb::Send | Verb::Ask | Verb::Resume | Verb::Interrupt if !marker_id_ok(&subject) => {
            return Err(bad_request("to must be a session id or an act id (d-N)"));
        }
        Verb::Stop | Verb::Reply | Verb::Answer if !act_id_ok(&subject) => {
            return Err(bad_request("of must be an act id (d-N)"));
        }
        _ => {}
    }
    if let Some(t) = &text {
        if let Some(why) = prompt_problem(t) {
            return Err(bad_request(why.replace("prompt", "text")));
        }
    }
    if let Some(s) = &session_id {
        if !marker_id_ok(s) {
            return Err(bad_request("session_id must be a plain token"));
        }
    }
    Ok(Req {
        subject,
        text,
        session_id,
        options,
    })
}

// ---------------------------------------------------------------------------
// Pure helpers (unit-tested)
// ---------------------------------------------------------------------------

/// True when `sender` already sent `target_sid` the same (scrubbed) body
/// within [`DUPLICATE_WINDOW_SECS`], ignoring acts that were refused,
/// expired or cancelled. `rows` is the ledger BEFORE the new act.
pub(crate) fn is_duplicate(
    rows: &[Row],
    sender: &Actor,
    target_sid: &str,
    sha: &str,
    now: i64,
) -> bool {
    if sender.id.is_empty() {
        return false;
    }
    rows.iter().any(|r| {
        matches!(
            r.kind,
            Kind::Send | Kind::Reply | Kind::Ask | Kind::Interrupt | Kind::Resume
        ) && r.from.kind == sender.kind
            && r.from.id == sender.id
            && r.to.as_ref().and_then(|t| t.session_id.as_deref()) == Some(target_sid)
            && r.body.as_ref().is_some_and(|b| b.sha256 == sha)
            && now - r.at <= DUPLICATE_WINDOW_SECS
            && !matches!(
                derive_state(r.seq, rows),
                Some(DerivedState::Refused(_) | DerivedState::Cancelled | DerivedState::Expired)
            )
    })
}

/// True when `from` already reaches `to` through OPEN `send`/`ask`/`resume`/
/// `interrupt` acts (derived `queued`, `delivered` or `seen`, younger than
/// [`QUEUE_TTL_SECS`]; an interrupt waiting for the operator is not open).
/// A reply is never an edge. A new `to -> from` send would close a cycle.
pub(crate) fn reaches(rows: &[Row], from: &str, to: &str, now: i64) -> bool {
    let mut adj: HashMap<&str, Vec<&str>> = HashMap::new();
    for r in rows.iter().filter(|r| {
        matches!(
            r.kind,
            Kind::Send | Kind::Ask | Kind::Resume | Kind::Interrupt
        ) && r.from.kind == FromKind::Session
            && now - r.at < QUEUE_TTL_SECS
    }) {
        if !matches!(
            derive_state(r.seq, rows),
            Some(DerivedState::Queued | DerivedState::Delivered | DerivedState::Seen)
        ) {
            continue;
        }
        if let Some(t) = r.to.as_ref().and_then(|t| t.session_id.as_deref()) {
            adj.entry(r.from.id.as_str()).or_default().push(t);
        }
    }
    let mut seen: HashSet<&str> = HashSet::new();
    let mut stack = vec![from];
    while let Some(n) = stack.pop() {
        if n == to {
            return true;
        }
        if !seen.insert(n) {
            continue;
        }
        if let Some(next) = adj.get(n) {
            stack.extend(next.iter().copied());
        }
    }
    false
}

/// The chain position of an act that follows the start that bound `sid`.
fn chain_of(rows: &[Row], sid: &str) -> Lineage {
    let start = rows
        .iter()
        .filter(|r| r.kind == Kind::Start && bound_child(rows, &r.id).as_deref() == Some(sid))
        .max_by_key(|r| r.seq);
    match start {
        Some(a) => follows(a),
        None => Lineage {
            parent: None,
            depth: 0,
            root: None,
        },
    }
}

/// The chain position of an act that follows `a`.
pub(crate) fn follows(a: &Row) -> Lineage {
    Lineage {
        parent: Some(a.id.clone()),
        depth: a.depth,
        root: Some(a.root.clone().unwrap_or_else(|| a.id.clone())),
    }
}

/// The problem type of a refusal this module names, if any.
fn urn_for(reason: &str) -> Option<&'static str> {
    Some(match reason {
        "unknown-target" => "urn:kb:errors:unknown-target",
        "not-in-kb-term" => "urn:kb:errors:not-in-kb-term",
        "self-direction" => "urn:kb:errors:self-direction",
        "duplicate" => "urn:kb:errors:duplicate",
        "cycle" => "urn:kb:errors:cycle",
        "hands-off" => "urn:kb:errors:hands-off",
        "target-stopped" => "urn:kb:errors:target-stopped",
        "target-finished" => "urn:kb:errors:target-finished",
        "target-live" => "urn:kb:errors:target-live",
        "target-paused" => "urn:kb:errors:target-paused",
        "target-pausing" => "urn:kb:errors:target-pausing",
        "target-resuming" => "urn:kb:errors:target-resuming",
        "resume-over-cap" => "urn:kb:errors:resume-over-cap",
        "resume-unsupported" => "urn:kb:errors:resume-unsupported",
        "no-reply-target" => "urn:kb:errors:no-reply-target",
        "ask-unsupported" => "urn:kb:errors:ask-unsupported",
        "not-stoppable" => "urn:kb:errors:not-stoppable",
        "interrupt-unsupported" => "urn:kb:errors:interrupt-unsupported",
        "slash-panel" => ERR_SLASH_PANEL,
        _ => return None,
    })
}

/// HTTP answer for a refusal: this module's named reasons (409 unless the
/// caller says otherwise), else the start route's (503/429/409/502).
fn answer(act_id: &str, reason: &str, status: Option<StatusCode>) -> Response<Body> {
    match urn_for(reason) {
        Some(urn) => problem(
            urn,
            status.unwrap_or(StatusCode::CONFLICT),
            match reason {
                "target-finished" => format!(
                    "{act_id} refused: target-finished; that session has ended, use kind \"resume\" \
                     (kb dispatch resume) to continue it. kb cannot see whether the old window is \
                     still open: resuming starts a second copy on the same transcript if it is"
                ),
                "target-live" => format!(
                    "{act_id} refused: target-live; that session is running, use kind \"send\""
                ),
                _ => format!("{act_id} refused: {reason}"),
            },
        ),
        None => refusal_response(act_id, reason),
    }
}

// ---------------------------------------------------------------------------
// Context
// ---------------------------------------------------------------------------

pub(crate) struct Cx<'a> {
    pub(crate) state: &'a Arc<KbHandles>,
    pub(crate) ledger: &'a Arc<DispatchLedger>,
    pub(crate) svc: &'a Arc<DeliveryService>,
    /// The ledger BEFORE this request's act row.
    pub(crate) rows: Vec<Row>,
    pub(crate) actor: Actor,
    pub(crate) operator: bool,
    /// The claimed session id of an agent caller.
    pub(crate) sender_sid: Option<String>,
    /// The agent caller names a session the live registry knows. Enough for
    /// a `stop` or an `ask`, which reach no terminal; never for an act that
    /// types into one (a single beat makes any id known).
    pub(crate) known: bool,
    /// What the agent caller has shown for itself.
    pub(crate) standing: Standing,
    pub(crate) loopback: bool,
    pub(crate) now: i64,
}

impl Cx<'_> {
    /// Whether an act of this caller may reach a terminal with no tap, the
    /// chain rule of its verb (`own`) and the slash rule permitting.
    pub(crate) fn free(&self, own: bool, class: SlashClass, text: &str) -> bool {
        self.operator
            || (own && self.standing == Standing::Verified && !agent_needs_ok(class, text))
    }

    /// Why a text act waits for the operator. `not_own` is the verb's words
    /// for a target outside the caller's chain.
    pub(crate) fn waiting(
        &self,
        own: bool,
        class: SlashClass,
        text: &str,
        not_own: &str,
    ) -> String {
        if class == SlashClass::Unknown {
            return WAIT_SLASH_UNKNOWN.to_string();
        }
        let why = if agent_needs_ok(class, text) {
            WHY_SLASH_WORDS
        } else if own {
            self.standing.why().unwrap_or(not_own)
        } else {
            not_own
        };
        format!("waiting for the operator: {why}")
    }

    /// True when a pending act of this caller may not hold its text any more.
    pub(crate) fn pending_full(&self) -> bool {
        pending_full(&self.rows, &self.actor, self.now)
    }
}

/// A resolved target session.
struct Resolved {
    sid: Option<String>,
    term: Option<String>,
    harness: String,
    /// Registry-known omp session with no bound kb-term terminal: reachable
    /// only through its own extension (DISP35), and only for a free act.
    ext: bool,
    /// Why it cannot be delivered to, with the HTTP status.
    problem: Option<(&'static str, StatusCode)>,
}

impl Resolved {
    fn bad(sid: Option<String>, reason: &'static str, status: StatusCode) -> Self {
        Resolved {
            sid,
            term: None,
            harness: String::new(),
            ext: false,
            problem: Some((reason, status)),
        }
    }

    fn target(&self) -> Option<Target> {
        self.sid.as_ref().map(|s| Target {
            session_id: Some(s.clone()),
            term_id: None,
            harness: self.harness.clone(),
            cwd_basename: String::new(),
        })
    }
}

/// A session id: it must be live in the registry and bound to a kb-term
/// terminal.
fn resolve_session(cx: &Cx<'_>, sid: &str) -> Resolved {
    // BPH-S2: a paused (or pausing, or resuming) terminal is not a dead
    // session: say so, with its own words, before anything else.
    if let Some(reason) = crate::terminal::pause::dispatch_refusal(cx.state, sid, cx.now) {
        return Resolved::bad(Some(sid.to_string()), reason, StatusCode::CONFLICT);
    }
    if !cx.state.live_registry.known_session_ids().contains(sid) {
        return Resolved::bad(
            Some(sid.to_string()),
            "unknown-target",
            StatusCode::NOT_FOUND,
        );
    }
    let harness = sender_harness(cx.state, sid);
    // DISPFIX2: a session silent for hours that still holds its terminal is
    // not over: its binding counts, silence ignored.
    let term = cx
        .state
        .live_registry
        .term_for_session(sid, cx.now)
        .or_else(|| cx.state.live_registry.bound_term_ignoring_silence(sid));
    // DISP32: an ended session is never typed into and never held for an
    // extension that is gone; `resume` is the verb for it.
    if term.is_none() && crate::routes::dispatch_resume::effectively_finished(cx.state, sid, cx.now)
    {
        return Resolved::bad(
            Some(sid.to_string()),
            "target-finished",
            StatusCode::CONFLICT,
        );
    }
    match term {
        Some(term) => Resolved {
            sid: Some(sid.to_string()),
            term: Some(term),
            harness,
            ext: false,
            problem: None,
        },
        // DISP35: an omp session outside kb-term is reachable through its
        // own extension; every other harness stays refused. (An omp session
        // that is in kb-term but not yet verified-bound is held too: the
        // sweeper closes the act `bound-to-kb-term` once it binds.)
        None if harness == "omp" => Resolved {
            sid: Some(sid.to_string()),
            term: None,
            harness,
            ext: true,
            problem: None,
        },
        None => Resolved {
            sid: Some(sid.to_string()),
            term: None,
            harness,
            ext: false,
            problem: Some(("not-in-kb-term", StatusCode::CONFLICT)),
        },
    }
}

/// `to` of a send: a session id, or `d-N` (that start act's bound child).
fn resolve_token(cx: &Cx<'_>, token: &str) -> Resolved {
    if !act_id_ok(token) {
        return resolve_session(cx, token);
    }
    let start = cx
        .rows
        .iter()
        .find(|r| r.kind == Kind::Start && r.id == token);
    match start {
        None => Resolved::bad(None, "unknown-target", StatusCode::NOT_FOUND),
        Some(a) => match bound_child(&cx.rows, &a.id) {
            // Known act, no child bound yet: nothing to address.
            None => Resolved::bad(None, "unknown-target", StatusCode::CONFLICT),
            Some(sid) => resolve_session(cx, &sid),
        },
    }
}

/// DISP32: a session id the registry has never heard of but some kb holds a
/// capture of is a FINISHED session, not an unknown one: `send` refuses it
/// `target-finished` (hint `resume`). Act-id tokens and non-captured ids keep
/// the `unknown-target` answer.
async fn finished_if_captured(cx: &Cx<'_>, res: Resolved, token: &str) -> Resolved {
    let unknown = matches!(res.problem, Some(("unknown-target", _)));
    if !unknown || act_id_ok(token) {
        return res;
    }
    let Some(sid) = res.sid.clone() else {
        return res;
    };
    if crate::routes::dispatch_resume::captured(cx.state, &sid).await {
        return Resolved::bad(Some(sid), "target-finished", StatusCode::CONFLICT);
    }
    res
}

// ---------------------------------------------------------------------------
// Handler
// ---------------------------------------------------------------------------

/// `POST /api/dispatch` for `kind=send|stop|reply`. The caller has already
/// answered the `[dispatch]`-off 404 and the body-size 413.
pub(crate) async fn handle(
    state: &Arc<KbHandles>,
    peer: SocketAddr,
    identity: &Identity,
    headers: &HeaderMap,
    verb: Verb,
    body: &[u8],
) -> Response<Body> {
    let req = match parse(verb, body) {
        Ok(r) => r,
        Err(e) => return e,
    };

    // Who is asking: the operator's SPA gesture passes the terminal-tier
    // gate; everything else is a claimed agent.
    let operator = gate(state, headers, identity).await.is_ok();
    let mut actor = if operator {
        Actor {
            kind: FromKind::Operator,
            id: if identity.user.is_empty() {
                "operator".into()
            } else {
                identity.user.clone()
            },
            harness: String::new(),
            strength: Strength::Operator,
        }
    } else {
        match &req.session_id {
            Some(sid) => Actor {
                kind: FromKind::Session,
                id: sid.clone(),
                harness: sender_harness(state, sid),
                strength: Strength::Claimed,
            },
            None => Actor {
                kind: FromKind::Unknown,
                id: String::new(),
                harness: String::new(),
                strength: Strength::Claimed,
            },
        }
    };
    let sender_sid = if operator {
        None
    } else {
        req.session_id.clone()
    };
    let loopback = is_loopback_origin(
        Some(peer.ip()),
        headers,
        &state.origin.trusted_proxies.load(),
    );

    let st = state.clone();
    let ledger = match tokio::task::spawn_blocking(move || st.dispatch_ledger()).await {
        Ok(Ok(l)) => l,
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "dispatch ledger could not be opened");
            return internal_problem();
        }
        Err(e) => {
            tracing::warn!(error = %e, "dispatch ledger open task failed");
            return internal_problem();
        }
    };
    // DISPREBIND + DISPSENDER: a restart erased the binding of an idle
    // session; the runner's attestation re-derives it, for the target and for
    // the claimed sender, before either resolves. Only for a request the
    // pause or the rate cap would not refuse anyway (no runner call for a
    // refused one), and before the start lock is taken.
    rebind_parties(
        state,
        &ledger,
        &actor,
        operator,
        &req.session_id,
        verb,
        &req.subject,
    )
    .await;
    if let Some(sid) = sender_sid.as_deref() {
        actor.harness = sender_harness(state, sid);
    }
    let known = sender_sid
        .as_deref()
        .is_some_and(|s| state.live_registry.known_session_ids().contains(s));
    let token_agents_free = state.config.read().await.dispatch.token_agents_free();
    let standing = standing(
        state,
        identity.source,
        loopback,
        token_agents_free,
        sender_sid.as_deref(),
    );
    let _start_guard = state.dispatch_start.lock.lock().await;
    let svc = ensure_service(state, &ledger).await;
    let rows = match read_rows(&ledger).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "dispatch ledger could not be read");
            return internal_problem();
        }
    };
    let cx = Cx {
        state,
        ledger: &ledger,
        svc: &svc,
        rows,
        actor,
        operator,
        sender_sid,
        known,
        standing,
        loopback,
        now: chrono::Utc::now().timestamp(),
    };
    let text = req.text.unwrap_or_default();
    match verb {
        Verb::Send => do_send(&cx, &req.subject, &text).await,
        Verb::Reply => do_reply(&cx, &req.subject, &text).await,
        Verb::Stop => do_stop(&cx, &req.subject).await,
        Verb::Ask => do_ask(&cx, &req.subject, &text).await,
        Verb::Resume => crate::routes::dispatch_resume::do_resume(&cx, &req.subject, &text).await,
        Verb::Interrupt => do_interrupt(&cx, &req.subject, &text).await,
        Verb::Answer => {
            crate::routes::dispatch_question::do_answer(&cx, &req.subject, &req.options).await
        }
    }
}

// ---------------------------------------------------------------------------
// Shared steps
// ---------------------------------------------------------------------------

/// LEDGER FIRST: append the act row. A failed append delivers nothing.
#[allow(clippy::result_large_err)]
pub(crate) async fn append_act(
    cx: &Cx<'_>,
    kind: Kind,
    to: Option<Target>,
    lin: Lineage,
    of: Option<String>,
    text: Option<String>,
    consent: Consent,
) -> Result<Row, Response<Body>> {
    let (from, at) = (cx.actor.clone(), cx.now);
    let res = append_blocking(cx.state, cx.ledger, move |l| {
        let mut row = NewRow::new(at, kind, from);
        row.to = to;
        row.parent = lin.parent;
        row.depth = lin.depth;
        row.root = lin.root;
        row.of = of;
        row.body_raw = text.as_deref();
        row.consent = consent;
        l.append(row)
    })
    .await;
    res.map_err(|e| {
        tracing::warn!(error = %e, "dispatch act append failed");
        problem(
            ERR_INTERNAL,
            StatusCode::INTERNAL_SERVER_ERROR,
            "the dispatch ledger could not be written; nothing was delivered",
        )
    })
}

pub(crate) async fn refused(
    cx: &Cx<'_>,
    act: &Row,
    reason: &'static str,
    status: Option<StatusCode>,
) -> Response<Body> {
    refuse_row(cx.state, cx.ledger, act, reason, cx.now).await;
    answer(&act.id, reason, status)
}

/// DISPSLASH: the class of `text` for a target running `harness`. The
/// catalogue is read only for a slash text; any load error is an empty one.
pub(crate) async fn slash_class(cx: &Cx<'_>, harness: &str, text: &str) -> SlashClass {
    if !text.starts_with('/') {
        return SlashClass::NotSlash;
    }
    let cat = SlashCatalogue::load(cx.state.paths.clone()).await;
    classify(harness, text, &cat)
}

/// DISPSLASH: close `act` `refused: slash-panel` (409). Nothing was pasted
/// and no text is held.
pub(crate) async fn panel_refused(cx: &Cx<'_>, act: &Row, text: &str) -> Response<Body> {
    refuse_row(cx.state, cx.ledger, act, "slash-panel", cx.now).await;
    problem(
        ERR_SLASH_PANEL,
        StatusCode::CONFLICT,
        panel_detail(&act.id, text),
    )
}

/// 202 with the daemon-composed text.
pub(crate) async fn accepted(cx: &Cx<'_>, id: &str, extra: Option<&str>) -> Response<Body> {
    match compose(cx.ledger, id, cx.loopback, extra).await {
        Some(r) => no_store_json(StatusCode::ACCEPTED, &r),
        None => problem(
            ERR_INTERNAL,
            StatusCode::INTERNAL_SERVER_ERROR,
            "act not readable",
        ),
    }
}

/// The checks every text act and stop shares: the global pause, then the
/// per-sender rate cap (the operator is exempt from the cap). A `stop` is
/// admitted during a pause (operator ruling 2026-12-13): it types nothing
/// and only takes work away, so `pause_applies` is false for it.
pub(crate) fn base_refusal(cx: &Cx<'_>, pause_applies: bool) -> Option<&'static str> {
    early_refusal(
        &cx.rows,
        &cx.actor,
        cx.operator,
        pause_applies,
        cx.now,
        |s| sender_verified(cx.state, s),
    )
}

/// The pure pause and rate-cap checks, over rows already read. `verified` is
/// [`recent_acts`]'s.
fn early_refusal(
    rows: &[Row],
    actor: &Actor,
    operator: bool,
    pause_applies: bool,
    now: i64,
    verified: impl Fn(&str) -> bool,
) -> Option<&'static str> {
    if pause_applies && PolicyView::from_rows(rows).paused() {
        return Some("dispatch-paused");
    }
    if !operator && recent_acts(rows, actor, now, verified) >= RATE_PER_MIN_PER_SENDER as usize {
        return Some("rate-cap");
    }
    None
}

/// The refusals that hold whatever the runner says about the sender: the
/// pause, and a rate budget its OWN acts already spent. The rebind pre-check
/// asks this one (a request it refuses makes no runner call). The budget that
/// unverified senders share does not count yet: the rebind that follows is
/// what may verify this one.
pub(crate) fn certain_refusal(
    rows: &[Row],
    actor: &Actor,
    operator: bool,
    pause_applies: bool,
    now: i64,
) -> Option<&'static str> {
    early_refusal(rows, actor, operator, pause_applies, now, |_| true)
}

/// DISPREBIND + DISPSENDER: re-derive, from the runner's attestation, the
/// claimed sender (claude, omp, or one the registry does not know) and the target
/// the verb resolves. A request the pause or the rate cap refuses, an
/// operator sender, and a sender that already holds a terminal make no runner
/// call; any failure leaves everything as it was.
pub(crate) async fn rebind_parties(
    state: &Arc<KbHandles>,
    ledger: &Arc<DispatchLedger>,
    actor: &Actor,
    operator: bool,
    session_id: &Option<String>,
    verb: Verb,
    subject: &str,
) {
    let sender = if operator || verb == Verb::Answer {
        None
    } else {
        session_id.as_deref().filter(|s| {
            let h = sender_harness(state, s);
            (h.is_empty() || crate::terminal::rebind::rebindable(&h))
                && !crate::terminal::rebind::holds(state, s)
        })
    };
    let target = matches!(verb, Verb::Send | Verb::Interrupt | Verb::Ask | Verb::Reply);
    // A target that is a plain session id and already holds a terminal needs
    // no ledger read; a `d-N` token or a reply's act always does.
    let target_needs_rows = target
        && (verb == Verb::Reply
            || act_id_ok(subject)
            || !crate::terminal::rebind::holds(state, subject));
    if sender.is_none() && !target_needs_rows {
        return;
    }
    let Ok(rows) = read_rows(ledger).await else {
        return;
    };
    let now = chrono::Utc::now().timestamp();
    if certain_refusal(&rows, actor, operator, verb != Verb::Stop, now).is_some() {
        return;
    }
    if let Some(sid) = sender {
        crate::terminal::rebind::rebind_sender(state, sid).await;
    }
    if verb == Verb::Reply {
        let from = rows
            .iter()
            .find(|r| r.id == subject)
            .filter(|r| r.from.kind == FromKind::Session && !r.from.id.is_empty())
            .map(|r| r.from.id.clone());
        if let Some(sid) = from {
            crate::terminal::rebind::rebind_for(state, &sid, None, std::time::Duration::ZERO).await;
        }
    } else if target_needs_rows {
        crate::terminal::rebind::rebind_for_rows(state, &rows, subject).await;
    }
}

/// Every refusal of a text act that precedes consent, in order. `Some` when
/// the act was refused (row written, answer ready). `base` is the caller's
/// [`base_refusal`], taken before the act row: an act it refuses is recorded
/// without its words, so a sender the pause or the rate cap already stopped
/// cannot fill the ledger with them.
async fn text_refusal(
    cx: &Cx<'_>,
    act: &Row,
    res: &Resolved,
    base: Option<&'static str>,
) -> Option<Response<Body>> {
    if let Some(reason) = base {
        return Some(refused(cx, act, reason, None).await);
    }
    if let (Some(s), Some(t)) = (cx.sender_sid.as_deref(), res.sid.as_deref()) {
        if s == t {
            return Some(refused(cx, act, "self-direction", None).await);
        }
    }
    if let Some((reason, status)) = res.problem {
        return Some(refused(cx, act, reason, Some(status)).await);
    }
    // DISP32: an act waiting for the operator to an omp session outside
    // kb-term is recorded pending like any other; the operator's approve
    // re-resolves and hands it to the extension hold (dispatch_ops).
    let target = res.sid.as_deref()?;
    if stopped_sessions(&cx.rows).contains(target) {
        return Some(refused(cx, act, "target-stopped", None).await);
    }
    if let Some(b) = &act.body {
        if is_duplicate(&cx.rows, &cx.actor, target, &b.sha256, cx.now) {
            return Some(refused(cx, act, "duplicate", None).await);
        }
    }
    if matches!(
        act.kind,
        Kind::Send | Kind::Ask | Kind::Interrupt | Kind::Resume
    ) {
        if let Some(sender) = cx.sender_sid.as_deref() {
            if reaches(&cx.rows, target, sender, cx.now) {
                return Some(refused(cx, act, "cycle", None).await);
            }
        }
    }
    None
}

/// Consent is settled and the act passed every refusal: paste it.
async fn deliver(cx: &Cx<'_>, act: &Row, res: &Resolved, text: &str) -> Response<Body> {
    let Some(term) = res.term.clone() else {
        if res.ext {
            // DISP35: hold the raw text for the target's own extension.
            let target = res.sid.as_deref().unwrap_or_default();
            return match crate::routes::dispatch_claim::hold(
                cx.state,
                &cx.rows,
                act,
                target,
                &cx.actor,
                text,
                crate::routes::dispatch_claim::HoldHow::default(),
                cx.now,
            ) {
                Ok(()) => {
                    accepted(
                        cx,
                        &act.id,
                        Some("held for the session's own extension to claim (15 minutes)"),
                    )
                    .await
                }
                Err(reason) => refused(cx, act, reason, None).await,
            };
        }
        return refused(cx, act, "not-in-kb-term", None).await;
    };
    let pasted = compose_paste(&act.id, &cx.actor, &cx.actor.harness, text);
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
    match out {
        Ok(SubmitOutcome::Held | SubmitOutcome::Delivered) => accepted(cx, &act.id, None).await,
        // The service already wrote the refusal row.
        Ok(SubmitOutcome::Refused(reason)) => answer(&act.id, &reason, None),
        Err(SubmitError::Invalid(why)) => {
            refuse_row(cx.state, cx.ledger, act, "invalid-request", cx.now).await;
            bad_request(why)
        }
        Err(SubmitError::NotApproved | SubmitError::NotQueued) => {
            refuse_row(cx.state, cx.ledger, act, "not-deliverable", cx.now).await;
            problem(
                ERR_REFUSED,
                StatusCode::CONFLICT,
                "the act was not in a deliverable state",
            )
        }
        Err(SubmitError::Ledger(e)) => {
            tracing::warn!(act = %act.id, error = %e, "dispatch ledger failed during delivery");
            refuse_row(cx.state, cx.ledger, act, "ledger-error", cx.now).await;
            internal_problem()
        }
    }
}

/// DISP31: keep the raw text of a `pending-operator` act in the service's
/// memory (never on disk) until the operator taps, denies, or it expires.
pub(crate) fn hold_text(cx: &Cx<'_>, act: &Row, text: &str) {
    hold_text_with_cwd(cx, act, text, None);
}

/// [`hold_text`] for an act that also carries a working directory (a pending
/// `resume`; memory only).
pub(crate) fn hold_text_with_cwd(cx: &Cx<'_>, act: &Row, text: &str, cwd: Option<String>) {
    cx.svc.hold_pending(
        act.seq,
        crate::dispatch_delivery::PendingHold {
            raw_text: text.to_string(),
            cwd,
            held_at: act.at,
        },
    );
}

fn unknown_act(id: &str) -> Response<Body> {
    problem(
        ERR_UNKNOWN_ACT,
        StatusCode::NOT_FOUND,
        format!("no dispatch act {id}"),
    )
}

// ---------------------------------------------------------------------------
// send
// ---------------------------------------------------------------------------

async fn do_send(cx: &Cx<'_>, to: &str, text: &str) -> Response<Body> {
    let res = resolve_token(cx, to);
    let res = finished_if_captured(cx, res, to).await;
    let lin = match res.sid.as_deref() {
        Some(s) => chain_of(&cx.rows, s),
        None => Lineage {
            parent: None,
            depth: 0,
            root: None,
        },
    };
    let class = slash_class(cx, &res.harness, text).await;
    let own = match (cx.sender_sid.as_deref(), res.sid.as_deref()) {
        (Some(me), Some(target)) => descendants(&cx.rows, me).contains(target),
        _ => false,
    };
    let free = cx.free(own, class, text);
    let consent = if free {
        Consent::Free
    } else {
        Consent::Operator
    };
    let full = !free && cx.pending_full();
    let base = base_refusal(cx, true);
    let act = match append_act(
        cx,
        Kind::Send,
        res.target(),
        lin,
        None,
        (!full && base.is_none()).then(|| text.to_string()),
        consent,
    )
    .await
    {
        Ok(a) => a,
        Err(e) => return e,
    };
    if let Some(r) = text_refusal(cx, &act, &res, base).await {
        return r;
    }
    if class == SlashClass::Panel {
        return panel_refused(cx, &act, text).await;
    }
    if full {
        return refused(cx, &act, "pending-cap", None).await;
    }
    if !free {
        hold_text(cx, &act, text);
        AuditCtx::from_row(&act).emit("pending-operator");
        let why = cx.waiting(
            own,
            class,
            text,
            "the target is not a session of your own chain",
        );
        return accepted(cx, &act.id, Some(why.as_str())).await;
    }
    deliver(cx, &act, &res, text).await
}

// ---------------------------------------------------------------------------
// ask (DISP36)
// ---------------------------------------------------------------------------

/// The harnesses a side question can fork: both have an observed
/// non-interactive fork, which the asking CLI runs (never this daemon).
pub(crate) fn ask_harness_ok(harness: &str) -> bool {
    matches!(harness, "claude" | "omp")
}

/// The target of an ask: a registry-known session or a bound `d-N`. No
/// kb-term terminal is needed (nothing is pasted); the harness must be one
/// the CLI knows how to fork.
fn resolve_ask_target(cx: &Cx<'_>, token: &str) -> Resolved {
    let sid = if act_id_ok(token) {
        let start = cx
            .rows
            .iter()
            .find(|r| r.kind == Kind::Start && r.id == token);
        match start {
            None => return Resolved::bad(None, "unknown-target", StatusCode::NOT_FOUND),
            Some(a) => match bound_child(&cx.rows, &a.id) {
                None => return Resolved::bad(None, "unknown-target", StatusCode::CONFLICT),
                Some(sid) => sid,
            },
        }
    } else {
        token.to_string()
    };
    if !cx.state.live_registry.known_session_ids().contains(&sid) {
        return Resolved::bad(Some(sid), "unknown-target", StatusCode::NOT_FOUND);
    }
    let harness = sender_harness(cx.state, &sid);
    let problem = (!ask_harness_ok(&harness)).then_some(("ask-unsupported", StatusCode::CONFLICT));
    Resolved {
        sid: Some(sid),
        term: None,
        harness,
        ext: false,
        problem,
    }
}

/// Record an `ask` act. Consent is send's: free for the operator and for a
/// known agent asking a descendant of its own chain, `pending-operator`
/// otherwise. NOTHING is delivered: no paste, no held text. The asker's own
/// CLI runs the fork once the act is released (`routes::dispatch_ask`).
async fn do_ask(cx: &Cx<'_>, to: &str, text: &str) -> Response<Body> {
    let res = resolve_ask_target(cx, to);
    let lin = match res.sid.as_deref() {
        Some(s) => chain_of(&cx.rows, s),
        None => Lineage {
            parent: None,
            depth: 0,
            root: None,
        },
    };
    let free = cx.operator
        || (cx.known
            && match (cx.sender_sid.as_deref(), res.sid.as_deref()) {
                (Some(me), Some(target)) => descendants(&cx.rows, me).contains(target),
                _ => false,
            });
    let consent = if free {
        Consent::Free
    } else {
        Consent::Operator
    };
    let base = base_refusal(cx, true);
    let act = match append_act(
        cx,
        Kind::Ask,
        res.target(),
        lin,
        None,
        base.is_none().then(|| text.to_string()),
        consent,
    )
    .await
    {
        Ok(a) => a,
        Err(e) => return e,
    };
    if let Some(r) = text_refusal(cx, &act, &res, base).await {
        return r;
    }
    if !free {
        AuditCtx::from_row(&act).emit("pending-operator");
        return accepted(
            cx,
            &act.id,
            Some(
                "waiting for the operator: the target is not a session of your own chain. \
                 Approving runs a fork that costs tokens on the operator's account.",
            ),
        )
        .await;
    }
    accepted(cx, &act.id, None).await
}

// ---------------------------------------------------------------------------
// interrupt (DISP33)
// ---------------------------------------------------------------------------

/// True when the live registry knows `sid` and derives it `finished` or
/// `presumed_ended` (a session that is over never holds a terminal).
pub(crate) fn session_is_over(state: &KbHandles, sid: &str, now: i64) -> bool {
    // DISPFIX2: a silent session whose terminal is still bound is not over.
    if state
        .live_registry
        .bound_term_ignoring_silence(sid)
        .is_some()
    {
        return false;
    }
    state
        .live_registry
        .snapshot(now)
        .into_iter()
        .find(|(row, _, _)| row.session_id == sid)
        .is_some_and(|(_, st, _)| {
            matches!(
                st,
                kb_core::sessions::live::LiveState::Finished
                    | kb_core::sessions::live::LiveState::PresumedEnded
            )
        })
}

/// The harnesses an `Esc` / `abort()` is known to stop a turn on (observed).
pub(crate) fn interrupt_harness_ok(harness: &str) -> bool {
    matches!(harness, "claude" | "omp")
}

/// An interrupt is NEVER free and never granted by a standing rule: every
/// caller, the operator's own gesture included, lands `pending-operator`;
/// the operator's Approve tap on the consent card is the only ok, and only
/// the approve path ([`crate::routes::dispatch_ops`]) ever sends a key.
async fn do_interrupt(cx: &Cx<'_>, to: &str, text: &str) -> Response<Body> {
    let mut res = resolve_token(cx, to);
    // A session that is over holds no terminal, so it would read
    // `not-in-kb-term`: say what is true instead (an unknown id stays 404).
    if let Some(sid) = res.sid.as_deref() {
        if res.problem.map(|(r, _)| r) != Some("unknown-target")
            && session_is_over(cx.state, sid, cx.now)
        {
            res.ext = false;
            res.problem = Some(("target-finished", StatusCode::CONFLICT));
        }
    }
    let lin = match res.sid.as_deref() {
        Some(s) => chain_of(&cx.rows, s),
        None => Lineage {
            parent: None,
            depth: 0,
            root: None,
        },
    };
    let class = slash_class(cx, &res.harness, text).await;
    let full = cx.pending_full();
    let base = base_refusal(cx, true);
    let act = match append_act(
        cx,
        Kind::Interrupt,
        res.target(),
        lin,
        None,
        (!full && base.is_none()).then(|| text.to_string()),
        Consent::Operator,
    )
    .await
    {
        Ok(a) => a,
        Err(e) => return e,
    };
    if let Some(r) = text_refusal(cx, &act, &res, base).await {
        return r;
    }
    if class == SlashClass::Panel {
        return panel_refused(cx, &act, text).await;
    }
    // An early, honest refusal (re-checked when the operator approves): a
    // harness nobody observed an interrupt on.
    if !interrupt_harness_ok(&res.harness) {
        return refused(cx, &act, "interrupt-unsupported", None).await;
    }
    if full {
        return refused(cx, &act, "pending-cap", None).await;
    }
    hold_text(cx, &act, text);
    AuditCtx::from_row(&act).emit("pending-operator");
    let mut why = String::from(
        "waiting for the operator: an interrupt always needs their ok, and approving it \
         will stop the target's current turn",
    );
    if class == SlashClass::Unknown {
        why.push_str(
            ". This slash command is not known to kb and may open a panel that only Esc closes",
        );
    }
    accepted(cx, &act.id, Some(why.as_str())).await
}

// ---------------------------------------------------------------------------
// reply
// ---------------------------------------------------------------------------

async fn do_reply(cx: &Cx<'_>, of: &str, text: &str) -> Response<Body> {
    let Some(act) = cx
        .rows
        .iter()
        .find(|r| {
            r.id == of
                && matches!(
                    r.kind,
                    Kind::Start | Kind::Send | Kind::Ask | Kind::Resume | Kind::Answer
                )
        })
        .cloned()
    else {
        return unknown_act(of);
    };
    // The reply goes to the act's sender, and only a session can receive it.
    let target_sid = (act.from.kind == FromKind::Session && !act.from.id.is_empty())
        .then(|| act.from.id.clone());
    let res = match target_sid.as_deref() {
        Some(s) => resolve_session(cx, s),
        None => Resolved::bad(None, "no-reply-target", StatusCode::CONFLICT),
    };
    // The recipient of the act: a start's bound child, else the act's target.
    let recipient: Option<String> = if act.kind == Kind::Start {
        bound_child(&cx.rows, &act.id)
    } else {
        act.to.as_ref().and_then(|t| t.session_id.clone())
    };
    // Free only when the answered act really reached its recipient: a
    // pending, refused, queued or cancelled act (whose recorded recipient is
    // only a claim) can never be the door for a spoofed two-step reply.
    let reached = matches!(
        derive_state(act.seq, &cx.rows),
        Some(DerivedState::Delivered | DerivedState::Seen | DerivedState::Replied)
    );
    let class = slash_class(cx, &res.harness, text).await;
    let own = reached && cx.sender_sid.is_some() && cx.sender_sid == recipient;
    let free = cx.free(own, class, text);
    let consent = if free {
        Consent::Free
    } else {
        Consent::Operator
    };
    let full = !free && cx.pending_full();
    let base = base_refusal(cx, true);
    let reply = match append_act(
        cx,
        Kind::Reply,
        res.target(),
        follows(&act),
        Some(act.id.clone()),
        (!full && base.is_none()).then(|| text.to_string()),
        consent,
    )
    .await
    {
        Ok(a) => a,
        Err(e) => return e,
    };
    if let Some(r) = text_refusal(cx, &reply, &res, base).await {
        return r;
    }
    if class == SlashClass::Panel {
        return panel_refused(cx, &reply, text).await;
    }
    if full {
        return refused(cx, &reply, "pending-cap", None).await;
    }
    if !free {
        hold_text(cx, &reply, text);
        AuditCtx::from_row(&reply).emit("pending-operator");
        let why = cx.waiting(own, class, text, "you are not the recipient of that act");
        return accepted(cx, &reply.id, Some(why.as_str())).await;
    }
    deliver(cx, &reply, &res, text).await
}

// ---------------------------------------------------------------------------
// stop
// ---------------------------------------------------------------------------

/// A stop is recorded, not delivered anywhere: close its row with
/// `outcome{delivered, "recorded"}`. Shared with the operator's approve of a
/// pending stop (DISP31). A failed append is logged, never fatal.
pub(crate) async fn close_recorded(
    state: &Arc<KbHandles>,
    ledger: &Arc<DispatchLedger>,
    stop_id: &str,
    at: i64,
) {
    let stop_id = stop_id.to_string();
    let log_id = stop_id.clone();
    let closed = append_blocking(state, ledger, move |l| {
        let mut row = NewRow::new(
            at,
            Kind::Outcome,
            Actor {
                kind: FromKind::Unknown,
                id: "daemon".into(),
                harness: String::new(),
                strength: Strength::Claimed,
            },
        );
        row.of = Some(stop_id);
        row.state = Some(OutcomeState::Delivered);
        row.reason = Some("recorded".into());
        row.consent = Consent::Free;
        l.append(row)
    })
    .await;
    if let Err(e) = closed {
        tracing::warn!(act = %log_id, error = %e, "dispatch stop outcome failed");
    }
}

async fn do_stop(cx: &Cx<'_>, of: &str) -> Response<Body> {
    let Some(act) = cx
        .rows
        .iter()
        .find(|r| r.id == of && is_act_kind(r.kind))
        .cloned()
    else {
        return unknown_act(of);
    };
    let state = derive_state(act.seq, &cx.rows);
    let undelivered = matches!(
        state,
        Some(DerivedState::PendingOperator | DerivedState::Queued)
    );
    // A start the child has already replied to is still a running child
    // (kb_core `stopped_sessions` accepts it too).
    let stoppable = undelivered
        || matches!(state, Some(DerivedState::Delivered | DerivedState::Seen))
        || (act.kind == Kind::Start && state == Some(DerivedState::Replied));
    let own_queued = state == Some(DerivedState::Queued)
        && act.from.kind == FromKind::Session
        && Some(&act.from.id) == cx.sender_sid.as_ref();
    let own_child = act.kind == Kind::Start
        && cx.sender_sid.as_deref().is_some_and(|me| {
            bound_child(&cx.rows, &act.id).is_some_and(|c| descendants(&cx.rows, me).contains(&c))
        });
    let free = cx.operator || (cx.known && (own_queued || own_child));
    // A stop that waits for the operator carries NO `of`: derivation cancels
    // an undelivered act on any stop row that has one.
    let (of_field, consent) = if free {
        (Some(act.id.clone()), Consent::Free)
    } else {
        (None, Consent::Operator)
    };
    let stop = match append_act(
        cx,
        Kind::Stop,
        act.to.clone(),
        follows(&act),
        of_field,
        None,
        consent,
    )
    .await
    {
        Ok(a) => a,
        Err(e) => return e,
    };
    if let Some(reason) = base_refusal(cx, false) {
        return refused(cx, &stop, reason, None).await;
    }
    if !stoppable {
        // DISPFIX3: name the act's FINAL state so an act that already ended
        // (a start that ended `refused:not-ready`, say) is not mistaken for
        // a refusal of a queued one.
        let ended = state
            .map(|s| s.as_wire())
            .unwrap_or_else(|| "unknown".into());
        refuse_row(cx.state, cx.ledger, &stop, "not-stoppable", cx.now).await;
        return problem(
            "urn:kb:errors:not-stoppable",
            StatusCode::CONFLICT,
            format!(
                "{} already ended: {ended}; there is nothing left to stop (a queued act of \
                 yours is cancelled, a running child is stopped; a final act is neither)",
                act.id
            ),
        );
    }
    if !free {
        // No text to hold, but the consent window still expires.
        cx.svc.track_pending(stop.seq, stop.at);
        AuditCtx::from_row(&stop).emit("pending-operator");
        return accepted(
            cx,
            &stop.id,
            Some("waiting for the operator: that act is not yours to stop"),
        )
        .await;
    }
    if undelivered {
        // The stop row already derives the act `cancelled`; drop the text.
        cx.svc.cancel(act.seq);
    }
    // The stop is recorded, not delivered anywhere: close its own row.
    close_recorded(cx.state, cx.ledger, &stop.id, cx.now).await;
    AuditCtx::from_row(&stop).emit("stop-recorded");
    let after = read_rows(cx.ledger)
        .await
        .ok()
        .and_then(|rows| derive_state(act.seq, &rows))
        .map(|s| s.as_wire())
        .unwrap_or_else(|| "unknown".into());
    let extra = if undelivered {
        format!("{} is now {after}", act.id)
    } else if act.kind == Kind::Start {
        format!(
            "{} stays {after}: no key was sent and no terminal was stopped; \
             nothing more will be delivered to that session or its descendants",
            act.id
        )
    } else {
        format!(
            "{} stays {after}: a delivered act cannot be recalled",
            act.id
        )
    };
    accepted(cx, &stop.id, Some(extra.as_str())).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str) -> Actor {
        Actor {
            kind: FromKind::Session,
            id: id.into(),
            harness: "claude".into(),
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
        fn send(&self, at: i64, from: &str, to: &str, body: &str) -> Row {
            let mut n = NewRow::new(at, Kind::Send, session(from));
            n.consent = Consent::Free;
            n.to = Some(Target {
                session_id: Some(to.into()),
                ..Target::default()
            });
            n.body_raw = Some(body);
            self.l.append(n).unwrap()
        }
        fn outcome(&self, at: i64, of: &str, st: OutcomeState) {
            let mut o = NewRow::new(at, Kind::Outcome, session("daemon"));
            o.of = Some(of.into());
            o.state = Some(st);
            o.reason = (st == OutcomeState::Refused).then(|| "target-blocked".into());
            o.consent = Consent::Free;
            self.l.append(o).unwrap();
        }
        fn rows(&self) -> Vec<Row> {
            self.l.read_rows().unwrap()
        }
    }

    #[test]
    fn act_ids_and_kinds_parse() {
        assert!(act_id_ok("d-1") && act_id_ok("d-120"));
        for bad in [
            "d-",
            "d-x",
            "D-1",
            "d-1a",
            "1",
            "d--1",
            "",
            "d-12345678901234567890",
        ] {
            assert!(!act_id_ok(bad), "{bad}");
        }
        assert_eq!(Verb::parse("send"), Some(Verb::Send));
        assert_eq!(Verb::parse("stop"), Some(Verb::Stop));
        assert_eq!(Verb::parse("reply"), Some(Verb::Reply));
        assert_eq!(Verb::parse("start"), None);
        assert_eq!(Verb::parse(""), None);
    }

    #[test]
    fn parse_validates_before_anything_is_written() {
        let ok = |v: Verb, j: serde_json::Value| parse(v, j.to_string().as_bytes()).is_ok();
        assert!(ok(
            Verb::Send,
            serde_json::json!({"kind":"send","to":"d-1","text":"hi"})
        ));
        assert!(ok(
            Verb::Stop,
            serde_json::json!({"kind":"stop","of":"d-1","session_id":"s-1"})
        ));
        // A leading `@` is a valid text (operator ruling 2026-12-14).
        assert!(ok(
            Verb::Send,
            serde_json::json!({"kind":"send","to":"s","text":"@file"})
        ));
        // A single-line slash command is a valid text.
        assert!(ok(
            Verb::Send,
            serde_json::json!({"kind":"send","to":"s","text":"/clear"})
        ));
        for (v, j) in [
            (
                Verb::Send,
                serde_json::json!({"kind":"send","to":"a b","text":"hi"}),
            ),
            (
                Verb::Send,
                serde_json::json!({"kind":"send","to":"s","text":"/clear\nmore"}),
            ),
            (
                Verb::Send,
                serde_json::json!({"kind":"send","to":"s","text":"a\u{1b}b"}),
            ),
            (
                Verb::Send,
                serde_json::json!({"kind":"send","to":"s","text":""}),
            ),
            (
                Verb::Send,
                serde_json::json!({"kind":"send","to":"s","text":"x","extra":1}),
            ),
            (
                Verb::Send,
                serde_json::json!({"kind":"send","harness":"claude","cwd":"/w","prompt":"p"}),
            ),
            (Verb::Stop, serde_json::json!({"kind":"stop","of":"s-1"})),
            (
                Verb::Reply,
                serde_json::json!({"kind":"reply","of":"d-x","text":"t"}),
            ),
            (
                Verb::Reply,
                serde_json::json!({"kind":"send","of":"d-1","text":"t"}),
            ),
        ] {
            assert!(!ok(v, j.clone()), "{j}");
        }
    }

    #[test]
    fn duplicates_are_inside_the_window_and_ignore_dead_acts() {
        let s = seed();
        let first = s.send(1_000, "a", "b", "same");
        s.outcome(1_001, &first.id, OutcomeState::Delivered);
        let rows = s.rows();
        let sha = first.body.as_ref().unwrap().sha256.clone();
        let a = session("a");
        assert!(is_duplicate(&rows, &a, "b", &sha, 1_060), "at 60 s");
        assert!(!is_duplicate(&rows, &a, "b", &sha, 1_061), "at 61 s");
        assert!(!is_duplicate(&rows, &a, "c", &sha, 1_010), "other target");
        assert!(!is_duplicate(&rows, &session("x"), "b", &sha, 1_010));
        assert!(!is_duplicate(&rows, &a, "b", "other-sha", 1_010));
        let unknown = Actor {
            kind: FromKind::Unknown,
            id: String::new(),
            harness: String::new(),
            strength: Strength::Claimed,
        };
        assert!(!is_duplicate(&rows, &unknown, "b", &sha, 1_010));
        // A refused first act does not block a retry.
        let s = seed();
        let first = s.send(1_000, "a", "b", "same");
        s.outcome(1_001, &first.id, OutcomeState::Refused);
        assert!(!is_duplicate(&s.rows(), &a, "b", &sha, 1_010));
    }

    #[test]
    fn a_cycle_needs_an_open_path_and_ignores_replies_and_old_edges() {
        let s = seed();
        let ab = s.send(1_000, "a", "b", "one");
        s.outcome(1_001, &ab.id, OutcomeState::Delivered);
        let bc = s.send(1_002, "b", "c", "two");
        s.outcome(1_003, &bc.id, OutcomeState::Delivered);
        let rows = s.rows();
        let now = 1_010;
        assert!(reaches(&rows, "a", "b", now));
        assert!(reaches(&rows, "a", "c", now), "transitive");
        assert!(!reaches(&rows, "c", "a", now), "edges are directed");
        assert!(!reaches(&rows, "b", "a", now));
        assert!(!reaches(&rows, "a", "z", now));
        // An edge older than the queue TTL no longer counts.
        assert!(!reaches(&rows, "a", "b", 1_000 + QUEUE_TTL_SECS));
        // A refused act is no edge.
        let s = seed();
        let ab = s.send(1_000, "a", "b", "one");
        s.outcome(1_001, &ab.id, OutcomeState::Refused);
        assert!(!reaches(&s.rows(), "a", "b", 1_010));
        // A reply is never an edge.
        let s = seed();
        let mut n = NewRow::new(1_000, Kind::Reply, session("a"));
        n.consent = Consent::Free;
        n.to = Some(Target {
            session_id: Some("b".into()),
            ..Target::default()
        });
        n.body_raw = Some("r");
        s.l.append(n).unwrap();
        assert!(!reaches(&s.rows(), "a", "b", 1_010));
    }

    #[test]
    fn an_open_interrupt_is_an_edge_and_one_waiting_for_the_operator_is_not() {
        let s = seed();
        let mut n = NewRow::new(1_000, Kind::Interrupt, session("a"));
        n.consent = Consent::Operator;
        n.to = Some(Target {
            session_id: Some("b".into()),
            ..Target::default()
        });
        n.body_raw = Some("stop");
        let i = s.l.append(n).unwrap();
        // Waiting for the operator's tap: nothing has reached b yet.
        assert!(!reaches(&s.rows(), "a", "b", 1_010));
        let mut ap = NewRow::new(1_001, Kind::Approve, session("daemon"));
        ap.of = Some(i.id.clone());
        ap.consent = Consent::Free;
        s.l.append(ap).unwrap();
        s.outcome(1_002, &i.id, OutcomeState::Delivered);
        assert!(reaches(&s.rows(), "a", "b", 1_010), "released: an edge");
        assert!(!reaches(&s.rows(), "b", "a", 1_010), "directed");
    }

    #[test]
    fn named_refusals_have_their_own_problem_types() {
        for r in [
            "unknown-target",
            "not-in-kb-term",
            "self-direction",
            "duplicate",
            "cycle",
            "hands-off",
            "target-stopped",
            "no-reply-target",
            "not-stoppable",
        ] {
            assert_eq!(urn_for(r).unwrap(), format!("urn:kb:errors:{r}").as_str());
        }
        assert!(urn_for("dispatch-paused").is_none(), "the start set");
        assert_eq!(
            answer("d-1", "dispatch-paused", None).status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            answer("d-1", "unknown-target", Some(StatusCode::NOT_FOUND)).status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            answer("d-1", "hands-off", None).status(),
            StatusCode::CONFLICT
        );
        assert_eq!(
            answer("d-1", "rate-cap", None).status(),
            StatusCode::TOO_MANY_REQUESTS
        );
    }
}
