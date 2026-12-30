//! kbt2 DISP12 (sessctl unit U1.2) — the READ surface of the `kb-dispatch/1`
//! ledger: `GET /api/dispatch`, `GET /api/dispatch/{id}` and the
//! `dispatch.updated` event payload helper.
//!
//! (The sibling module `routes::dispatch` is the top-level Host fallback and
//! has nothing to do with this one.)
//!
//! What this module is and is not:
//!
//! - It WRITES NOTHING. Both routes read the ledger file through
//!   `DispatchLedger::read_rows` and fold it with the pure
//!   `kb_core::dispatch::derive_state`; no route here appends a row, emits an
//!   event or delivers a byte to any session. [`emit_updated`] exists for the
//!   later write path to call exactly once per append (#24); no read calls it.
//! - Both routes ride `auth_bearer` (mounted in the `/api` tree), and both
//!   answer an EMPTY 404, exactly like an unknown route, when
//!   `[dispatch] enabled` is false. The flag is read per request (a config
//!   edit restarts in process, #13) and BEFORE the ledger is opened, so a
//!   disabled daemon never creates a `dispatch/` directory.
//! - Every row names WHO did WHAT to WHOM: the `actor` object carries the
//!   stored `strength` as its `label` (`operator` or `claimed`; there is no
//!   `verified` anywhere) beside the harness and the session id, and the
//!   daemon renders the one-line `text` once from the same typed struct, so
//!   the CLI composes none.
//! - A state is never stored: it is derived here, per act, from the rows
//!   that point at it (`of`). To stay linear, each act is folded over a LEAN
//!   copy of its own acting rows (no bodies), not over the whole ledger.
//! - Off loopback the stored text is re-scrubbed with the secrets floor
//!   before it leaves (the ledger scrubbed it once at write time; this is the
//!   second layer for rows an older scrub missed). `body.len` and `sha256`
//!   stay the stored values.
//! - Three fields depend on WHO reads: `cwd`, the full working directory a
//!   pending `start` would be launched in, or in which a session that asks
//!   for a permission works; and `shown_text` with `shown_cut`, all of what
//!   that session asked. They are held in the daemon's memory, never in the
//!   ledger, and only a read that passes the terminal tier's `gate_read` gets
//!   them. The folder name in `to` is what the sender chose to look familiar;
//!   the operator decides on the whole path.
//! - A pending act whose shown text is not the whole truth says so
//!   (`text_redacted`, `target_unclear` and a sentence in `consent_note`).
//!   Only the daemon's memory knows the real text, so [`fill_shown_text`]
//!   compares at read time and the ledger stores no mark.
//!
//! List items are the ACT kinds (start, send, answer, ask, stop, resume,
//! reply, rule, policy). `approve`, `deny` and `outcome` rows are not list
//! items: they feed an act's derived state and its `thread`.
//!
//! The `session` filter matches a CLAIMED sender (`from.id` of a session
//! actor) or the target session, and includes every act whose parent chain
//! passes through such an act.

use crate::middleware::{is_loopback_origin, Identity};
use crate::state::KbHandles;
use crate::terminal::gate::gate_read;
use axum::{
    body::Body,
    extract::{ConnectInfo, Path, Query, State},
    http::{header, HeaderMap, HeaderValue, Response, StatusCode},
    response::IntoResponse,
    Extension, Json,
};
use kb_core::dispatch::{
    derive_state, seen_is_unconfirmed, Actor, Answers, Body as RowBody, Consent, FromKind, Kind,
    OutcomeState, Row, Strength, Target, PENDING_EXPIRY_SECS,
};
use kb_core::events::EventBus;
use kb_core::session_scrub::{scrub_transcript, ScrubOptions};
use serde::Serialize;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

/// Default page size of `GET /api/dispatch`.
pub const LIST_DEFAULT: usize = 50;
/// Largest page size; a larger `limit` is clamped to this.
pub const LIST_MAX: usize = 200;
/// Steps a parent chain is followed before giving up (the ledger caps depth
/// at 3; the bound only protects against a corrupt cycle).
const CHAIN_BOUND: usize = 16;

/// The kinds that are list items, with their wire words.
const ACT_KINDS: [(&str, Kind); 10] = [
    ("start", Kind::Start),
    ("send", Kind::Send),
    ("answer", Kind::Answer),
    ("ask", Kind::Ask),
    ("stop", Kind::Stop),
    ("resume", Kind::Resume),
    ("reply", Kind::Reply),
    ("interrupt", Kind::Interrupt),
    ("rule", Kind::Rule),
    ("policy", Kind::Policy),
];

/// The derived-state words a `state=` filter accepts (`refused` matches every
/// `refused:<reason>`; `refused:<reason>` matches exactly one).
const STATE_WORDS: [&str; 9] = [
    "pending-operator",
    "queued",
    "delivered",
    "seen",
    "replied",
    "refused",
    "expired",
    "cancelled",
    "ended",
];

fn is_act(k: Kind) -> bool {
    ACT_KINDS.iter().any(|(_, a)| *a == k)
}

fn kind_word(k: Kind) -> &'static str {
    ACT_KINDS
        .iter()
        .find(|(_, a)| *a == k)
        .map(|(w, _)| *w)
        .unwrap_or(match k {
            Kind::Approve => "approve",
            Kind::Deny => "deny",
            Kind::Outcome => "outcome",
            _ => "unknown",
        })
}

fn outcome_word(s: OutcomeState) -> &'static str {
    match s {
        OutcomeState::Queued => "queued",
        OutcomeState::Delivered => "delivered",
        OutcomeState::Seen => "seen",
        OutcomeState::Replied => "replied",
        OutcomeState::Refused => "refused",
        OutcomeState::Expired => "expired",
        OutcomeState::Cancelled => "cancelled",
        OutcomeState::Ended => "ended",
        OutcomeState::Unknown => "unknown",
    }
}

// ---------------------------------------------------------------------------
// Wire types
// ---------------------------------------------------------------------------

/// Who did it. `label` comes from the STORED strength only: a row whose
/// strength is `claimed` stays `claimed` whatever its kind says.
#[derive(Debug, Clone, Serialize)]
pub struct ActorWire {
    pub label: &'static str,
    pub kind: FromKind,
    pub id: String,
    pub harness: String,
    pub strength: Strength,
}

fn actor_wire(a: &Actor) -> ActorWire {
    ActorWire {
        // An unknown strength (a newer binary's row) reads as `claimed`.
        label: match a.strength.effective() {
            Strength::Operator => "operator",
            Strength::Claimed | Strength::Unknown => "claimed",
        },
        kind: a.kind,
        id: a.id.clone(),
        harness: a.harness.clone(),
        strength: a.strength,
    }
}

/// An act: the stored row plus its derived fields (no `text`).
#[derive(Debug, Clone, Serialize)]
pub struct ActFields {
    pub seq: u64,
    pub id: String,
    pub at: i64,
    /// BOARDCOLS: the unix second the derived `state` was reached: the `at`
    /// of the row whose arrival last changed it, else the act's own `at`.
    /// Derived at read time, never stored; an integer, so `rescrub` skips it.
    pub state_at: i64,
    pub kind: Kind,
    pub actor: ActorWire,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<Target>,
    pub parent: Option<String>,
    pub depth: u8,
    /// The thread root: the stored `root`, else the top of the parent chain,
    /// else the act itself.
    pub root: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<RowBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answers: Option<Answers>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule_id: Option<String>,
    pub consent: Consent,
    /// Derived, never stored: `pending-operator|queued|delivered|seen|
    /// replied|refused:<reason>|expired|cancelled|ended`.
    pub state: String,
    /// True when `seen` rests on an outcome flagged `unconfirmed`.
    pub unconfirmed: bool,
    /// DISP31: only for a `pending-operator` act, the unix second its
    /// consent window closes (`at` + 5 minutes). The derived state itself
    /// turns `expired` only when the daemon's expiry loop writes the row, so
    /// a client treats `now >= expires_at` as expired locally.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    /// DISP31: set when the operator edited the text before approving it:
    /// when, and the scrubbed edited text (what was actually delivered).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edited: Option<EditedWire>,
    /// DISP36: set on an `ask` act and on the `reply` that carries its
    /// fork's answer. A display label only: the fork session itself is an
    /// ordinary, unhidden session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side_question: Option<SideQuestionWire>,
    /// DISP32: only for a `pending-operator` `resume` act, what resuming that
    /// session costs to load. Filled at read time from the chain, never
    /// stored, never scored; no dollar figure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_cost: Option<ResumeCost>,
    /// DISPFIX2: only for a `pending-operator` act, one plain paragraph the
    /// consent card shows: what approving does beyond the text (lifts a
    /// stop, starts a second copy, runs a fork that costs tokens). Derived
    /// at read time, never stored, never scored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub consent_note: Option<String>,
    /// Only for a `pending-operator` `start` or permission request, and only
    /// in a read that passed the terminal tier's gate: the full directory held
    /// for the launch, or the one the asking session works in. Never stored;
    /// gone after a restart, like the held text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// PERMCARD: only for a `pending-operator` permission request, and only
    /// in a read that passed the terminal tier's gate: the whole argument, of
    /// which `answers.args_scrubbed` has the start or a summary. Scrubbed with
    /// the same floor, held in memory only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shown_text: Option<String>,
    /// PERMCARD: `shown_text` is not all of it: the harness's hook cut it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub shown_cut: bool,
    /// Only for a `pending-operator` act: the secrets scrub changed its text,
    /// so the text shown is not all of what would run or be sent. The daemon
    /// refuses to allow or to approve it as it stands (409 `text-redacted`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub text_redacted: bool,
    /// Only for a `pending-operator` permission request of a file tool: its
    /// input names more than one place to act on, or not the one its harness
    /// reads, so the target is not fully known and no rule covers the call.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub target_unclear: bool,
    /// ASKTODO: only for a `pending-operator` permission request made by a
    /// subagent: its name. Memory only, so gone after a restart.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asked_by: Option<String>,
    /// DISP41: set on a question row (an `ask` the Claude ask hook recorded):
    /// the recorded questions and their option labels, so the board can offer
    /// one button per option. Display only; the answer goes through
    /// `POST /api/dispatch` `kind=answer`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question: Option<crate::routes::dispatch_question::QuestionWire>,
    /// DISP43: set when a standing rule, not a live tap, decided this act:
    /// which rule and what it decided. The board reads "allowed by rule d-N".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decided_by_rule: Option<RuleDecisionWire>,
    /// DRAFTQ: only on a `queued` act the daemon is holding back, why:
    /// `held:operator-typing` (`[dispatch] draft_guard = "hold"` and the
    /// operator typed in the target terminal lately). A display label read
    /// from the act's own `queued` outcome row, never an input to its state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hold_reason: Option<&'static str>,
}

/// DISP43: the standing rule that decided an act.
#[derive(Debug, Clone, Serialize)]
pub struct RuleDecisionWire {
    pub rule_id: String,
    /// `allow` or `deny`.
    pub decision: &'static str,
}

/// What resuming a finished session loads: the transcript size when the
/// live registry knows it (absent otherwise) and the number of segments.
#[derive(Debug, Clone, Serialize)]
pub struct ResumeCost {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    pub segments: u32,
}

/// DISP36: which session a side question was asked of, and the fork that
/// answered it (known once the answer is recorded).
#[derive(Debug, Clone, Serialize)]
pub struct SideQuestionWire {
    pub of_session: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fork_session_id: Option<String>,
}

/// The reason a fork's answer row carries (and the report seam checks).
pub const FORK_ANSWER_REASON: &str = "fork-answer";

/// The operator's edit of a pending act, from its approve row.
#[derive(Debug, Clone, Serialize)]
pub struct EditedWire {
    pub at: i64,
    pub body: RowBody,
}

/// One list item: an act plus its one-line, daemon-rendered text.
#[derive(Debug, Clone, Serialize)]
pub struct ActWire {
    #[serde(flatten)]
    pub act: ActFields,
    pub text: String,
}

/// A row that acts on an act: approve, deny, stop or outcome.
#[derive(Debug, Clone, Serialize)]
pub struct ThreadRowWire {
    pub seq: u64,
    pub id: String,
    pub at: i64,
    pub kind: Kind,
    pub actor: ActorWire,
    /// For an `outcome` row, the state it reports.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<OutcomeState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// DISP43: the standing rule that made this approve or deny.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule_id: Option<String>,
    pub text: String,
}

/// A child act: id, kind and derived state, in seq order.
#[derive(Debug, Clone, Serialize)]
pub struct ChildWire {
    pub id: String,
    pub kind: Kind,
    pub state: String,
    pub text: String,
}

/// `GET /api/dispatch` — acts newest first.
#[derive(Debug, Clone, Serialize)]
pub struct ListWire {
    pub items: Vec<ActWire>,
    /// The seq to pass as `cursor` for the next page; null at the end.
    pub next_cursor: Option<u64>,
}

/// `GET /api/dispatch/{id}` — the act, its thread, its children, and the
/// whole rendering as `text` (act line first).
#[derive(Debug, Clone, Serialize)]
pub struct ShowWire {
    #[serde(flatten)]
    pub act: ActFields,
    pub children: Vec<ChildWire>,
    pub thread: Vec<ThreadRowWire>,
    pub text: String,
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
    resp
}

fn no_store_json<T: Serialize>(body: T) -> Response<Body> {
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
// Index + derivation
// ---------------------------------------------------------------------------

/// The ledger rows indexed for the reads below.
struct Index<'a> {
    by_id: HashMap<&'a str, &'a Row>,
    /// `of` target id -> rows acting on it, in seq order.
    acting: HashMap<&'a str, Vec<&'a Row>>,
    /// parent id -> child ACTS, in seq order.
    children: HashMap<&'a str, Vec<&'a Row>>,
    /// DISPFIX2: the sessions a free stop closed and no operator lift
    /// reopened ([`kb_core::dispatch::stopped_sessions`]).
    stopped: std::collections::HashSet<String>,
    /// DISPSLASH: the catalogue snapshot the slash note is derived from.
    /// `None` (a caller that has none) derives no slash note.
    cat: Option<&'a crate::dispatch_slash::SlashCatalogue>,
}

/// DISPFIX2: the card paragraph of a pending resume of a stopped session.
pub(crate) const NOTE_STOPPED: &str =
    "This session was stopped. Approving lifts the stop for it and its sub-sessions.";
/// DISPFIX2: the card paragraph of a pending resume that is in no terminal of
/// kb. The start itself asks the runner (`terminal::holders`), which does not see
/// every program: another machine's, or one of an older runner.
pub(crate) const NOTE_UNSEEN: &str = "If its old window is still open, close it first: \
kb starts nothing while it sees the session running, but it cannot see every window.";
/// DISPFIX2: the card paragraph of a pending side question.
pub(crate) const NOTE_FORK_COST: &str =
    "Approving runs a fork that costs tokens on the operator's account.";

/// DISPFIX3: the card paragraph of a permission request that asks to run
/// OUTSIDE the sandbox. Fixed text, selected by the flag suffix alone.
pub(crate) const NOTE_SANDBOX_OFF: &str = "This call asks to run OUTSIDE the sandbox; \
standing allow rules do not cover it.";

/// The card sentence of a permission request the scrub changed.
pub(crate) const NOTE_REDACTED_CALL: &str = "kb hid part of this call because it looks like a \
secret, so you do not see all of what would run. You cannot allow it here: answer in the \
terminal, or deny it.";
/// The card sentence of a pending text the scrub changed.
pub(crate) const NOTE_REDACTED_TEXT: &str = "kb hid part of this text because it looks like a \
secret, so you do not see all of what would be sent. You cannot approve it as it is: edit it \
and approve your own words, or deny it.";
/// The card sentence of a file call that names more than one place.
pub(crate) const NOTE_TARGET_UNCLEAR: &str = "The target of this call is not fully known: it \
names more than one place, or not in the way its tool reads it. Every place kb found is shown. \
Standing rules do not cover it.";
/// The card sentence of an argument with spelled-out invisible characters.
pub(crate) const NOTE_INVISIBLE: &str = "This call holds invisible characters. They are shown \
as \\u{...}. Standing allow rules do not cover it.";

impl<'a> Index<'a> {
    fn new(rows: &'a [Row]) -> Self {
        let mut sorted: Vec<&Row> = rows.iter().collect();
        sorted.sort_by_key(|r| r.seq);
        let mut by_id = HashMap::new();
        let mut acting: HashMap<&str, Vec<&Row>> = HashMap::new();
        let mut children: HashMap<&str, Vec<&Row>> = HashMap::new();
        for r in sorted {
            by_id.insert(r.id.as_str(), r);
            if let Some(of) = r.of.as_deref() {
                acting.entry(of).or_default().push(r);
            }
            if let Some(p) = r.parent.as_deref() {
                if is_act(r.kind) {
                    children.entry(p).or_default().push(r);
                }
            }
        }
        Index {
            by_id,
            acting,
            children,
            stopped: kb_core::dispatch::stopped_sessions(rows),
            cat: None,
        }
    }

    fn with_catalogue(mut self, cat: &'a crate::dispatch_slash::SlashCatalogue) -> Self {
        self.cat = Some(cat);
        self
    }

    /// DISPSLASH: the card paragraph of a pending text act whose slash
    /// command kb does not know, or that carries an agent's words with no
    /// marker line.
    fn slash_note(&self, r: &Row) -> Option<String> {
        use crate::dispatch_slash::{agent_needs_ok, classify, SlashClass};
        let cat = self.cat?;
        if !matches!(
            r.kind,
            Kind::Send | Kind::Reply | Kind::Interrupt | Kind::Start | Kind::Resume
        ) {
            return None;
        }
        let text = r.body.as_ref()?.scrubbed.as_str();
        let harness = r.to.as_ref().map(|t| t.harness.as_str()).unwrap_or("");
        let class = classify(harness, text, cat);
        if class == SlashClass::Unknown {
            Some(crate::dispatch_slash::NOTE_SLASH_UNKNOWN.to_string())
        } else if r.from.kind != FromKind::Operator && agent_needs_ok(class, text) {
            Some(crate::dispatch_slash::NOTE_SLASH_WORDS.to_string())
        } else {
            None
        }
    }

    /// DISPFIX2: the pure part of the consent note (the registry part is
    /// added by [`fill_resume_cost`]).
    fn consent_note_of(&self, r: &Row, state: &str) -> Option<String> {
        if state != "pending-operator" {
            return None;
        }
        match r.kind {
            Kind::Resume => {
                let stopped =
                    r.to.as_ref()
                        .and_then(|t| t.session_id.as_deref())
                        .filter(|sid| self.stopped.contains(*sid))
                        .map(|_| NOTE_STOPPED.to_string());
                match (stopped, self.slash_note(r)) {
                    (Some(a), Some(b)) => Some(format!("{a} {b}")),
                    (a, b) => a.or(b),
                }
            }
            Kind::Send | Kind::Reply | Kind::Interrupt | Kind::Start => self.slash_note(r),
            Kind::Ask if !crate::routes::dispatch_question::is_question(r) => {
                Some(NOTE_FORK_COST.to_string())
            }
            Kind::Answer
                if crate::routes::dispatch_perm::is_perm(r)
                    && r.answers.as_ref().is_some_and(|a| {
                        a.tool == "Bash"
                            && crate::routes::dispatch_perm::perm_flags(&a.args_scrubbed)
                                .sandbox_off
                    }) =>
            {
                Some(NOTE_SANDBOX_OFF.to_string())
            }
            _ => None,
        }
    }

    /// A copy of `r` without its text fields: all `derive_state` reads.
    fn lean(r: &Row) -> Row {
        Row {
            seq: r.seq,
            id: r.id.clone(),
            at: r.at,
            kind: r.kind,
            from: r.from.clone(),
            to: None,
            parent: None,
            depth: r.depth,
            root: None,
            body: None,
            answers: None,
            rule_id: None,
            of: r.of.clone(),
            state: r.state,
            reason: r.reason.clone(),
            consent: r.consent,
        }
    }

    /// DRAFTQ: `held:operator-typing` while a `queued` act carries the
    /// delivery service's hold row.
    fn hold_reason_of(&self, r: &Row, state: &str) -> Option<&'static str> {
        use crate::dispatch_delivery::HELD_OPERATOR_TYPING;
        if state != "queued" {
            return None;
        }
        self.acting
            .get(r.id.as_str())?
            .iter()
            .any(|a| {
                a.kind == Kind::Outcome
                    && a.state == Some(kb_core::dispatch::OutcomeState::Queued)
                    && a.reason.as_deref() == Some(HELD_OPERATOR_TYPING)
            })
            .then_some(HELD_OPERATOR_TYPING)
    }

    /// DISP43: the standing rule that decided `r`: the newest approve or deny
    /// row on it that carries a `rule_id` and `reason: "rule"`.
    fn rule_decision_of(&self, r: &Row) -> Option<RuleDecisionWire> {
        self.acting
            .get(r.id.as_str())?
            .iter()
            .rev()
            .find(|a| {
                matches!(a.kind, Kind::Approve | Kind::Deny)
                    && a.from.kind != FromKind::Unknown
                    && a.reason.as_deref() == Some(crate::dispatch_rules::DECISION_REASON)
                    && a.rule_id.is_some()
            })
            .and_then(|a| {
                Some(RuleDecisionWire {
                    rule_id: a.rule_id.clone()?,
                    decision: if a.kind == Kind::Approve {
                        "allow"
                    } else {
                        "deny"
                    },
                })
            })
    }

    /// The operator's edit of `r`: the newest approve row that carries a
    /// body (`reason: "edited"`).
    fn edited_of(&self, r: &Row) -> Option<EditedWire> {
        self.acting
            .get(r.id.as_str())?
            .iter()
            .rev()
            .find(|a| {
                a.kind == Kind::Approve
                    && a.from.kind != FromKind::Unknown
                    && a.reason.as_deref() == Some("edited")
            })
            .and_then(|a| a.body.clone().map(|body| EditedWire { at: a.at, body }))
    }

    /// DISP36: the side-question label of an `ask` act, or of a `reply`
    /// whose `of` is an ask and whose reason is [`FORK_ANSWER_REASON`].
    fn side_question_of(&self, r: &Row) -> Option<SideQuestionWire> {
        // DISP41: a question row is addressed to its own asker, not a side
        // question of anyone.
        if crate::routes::dispatch_question::is_question(r) {
            return None;
        }
        let ask = match r.kind {
            Kind::Ask => r,
            Kind::Reply if r.reason.as_deref() == Some(FORK_ANSWER_REASON) => {
                let a = *self.by_id.get(r.of.as_deref()?)?;
                (a.kind == Kind::Ask).then_some(a)?
            }
            _ => return None,
        };
        let of_session = ask.to.as_ref()?.session_id.clone()?;
        let fork_session_id = self
            .acting
            .get(ask.id.as_str())
            .into_iter()
            .flatten()
            .rev()
            .find(|a| a.kind == Kind::Reply && a.reason.as_deref() == Some(FORK_ANSWER_REASON))
            .filter(|a| a.from.kind == FromKind::Session && a.from.id != ask.from.id)
            .map(|a| a.from.id.clone());
        Some(SideQuestionWire {
            of_session,
            fork_session_id,
        })
    }

    /// `(derived state wire string, unconfirmed)` of an act.
    fn state_of(&self, r: &Row) -> (String, bool) {
        let mut sub = vec![Self::lean(r)];
        if let Some(acts) = self.acting.get(r.id.as_str()) {
            sub.extend(acts.iter().map(|a| Self::lean(a)));
            // A reply to the act counts only while the reply is itself live
            // (kb_core::dispatch::derive_state), so the rows acting on each
            // reply ride along too.
            for reply in acts.iter().filter(|a| a.kind == Kind::Reply) {
                if let Some(inner) = self.acting.get(reply.id.as_str()) {
                    sub.extend(inner.iter().map(|x| Self::lean(x)));
                }
            }
        }
        let state = derive_state(r.seq, &sub)
            .map(|s| s.as_wire())
            .unwrap_or_else(|| "unknown".into());
        (state, seen_is_unconfirmed(r.seq, &sub))
    }

    /// BOARDCOLS: when the act reached its derived state. The rows that can
    /// move it (those acting on it, plus those acting on its replies) are
    /// replayed in seq order through `derive_state`; the `at` of the last row
    /// whose arrival changed the state wins, so a row that changed nothing
    /// (a duplicate outcome, a refused reply) never resets the clock.
    fn state_at_of(&self, r: &Row) -> i64 {
        let Some(acts) = self.acting.get(r.id.as_str()) else {
            return r.at;
        };
        let mut later: Vec<&Row> = acts.clone();
        for reply in acts.iter().filter(|a| a.kind == Kind::Reply) {
            if let Some(inner) = self.acting.get(reply.id.as_str()) {
                later.extend(inner.iter().copied());
            }
        }
        later.sort_by_key(|x| x.seq);
        let mut sub = vec![Self::lean(r)];
        let mut last = derive_state(r.seq, &sub);
        let mut at = r.at;
        for x in later {
            sub.push(Self::lean(x));
            let now = derive_state(r.seq, &sub);
            if now != last {
                at = x.at;
                last = now;
            }
        }
        at
    }

    fn root_of(&self, r: &Row) -> String {
        if let Some(root) = &r.root {
            return root.clone();
        }
        let mut cur = r;
        for _ in 0..CHAIN_BOUND {
            match cur
                .parent
                .as_deref()
                .and_then(|p| self.by_id.get(p).copied())
            {
                Some(p) => cur = p,
                None => break,
            }
        }
        match (&cur.root, cur.parent.as_deref()) {
            (Some(root), _) => root.clone(),
            (None, Some(p)) => p.to_string(),
            (None, None) => cur.id.clone(),
        }
    }

    /// True when `r`, or any act up its parent chain, is a direct match for
    /// the session: a claimed session sender or the target session.
    fn session_matches(&self, r: &Row, sid: &str) -> bool {
        let mut cur = r;
        for _ in 0..CHAIN_BOUND {
            if direct_session_match(cur, sid) {
                return true;
            }
            match cur
                .parent
                .as_deref()
                .and_then(|p| self.by_id.get(p).copied())
            {
                Some(p) => cur = p,
                None => return false,
            }
        }
        false
    }
}

fn direct_session_match(r: &Row, sid: &str) -> bool {
    (r.from.kind == FromKind::Session && r.from.id == sid)
        || r.to.as_ref().and_then(|t| t.session_id.as_deref()) == Some(sid)
}

// ---------------------------------------------------------------------------
// Rendering (the ONE place a line is composed; the CLI prints it)
// ---------------------------------------------------------------------------

fn who(a: &ActorWire) -> String {
    match a.kind {
        FromKind::Operator => format!("{} operator", a.label),
        FromKind::Session => {
            let h = if a.harness.is_empty() {
                "?"
            } else {
                a.harness.as_str()
            };
            format!("{} {h} session {}", a.label, a.id)
        }
        FromKind::Unknown => {
            let id = if a.id.is_empty() { "?" } else { a.id.as_str() };
            format!("{} unknown actor {id}", a.label)
        }
    }
}

fn target_text(to: &Option<Target>) -> String {
    let Some(t) = to else {
        return "-".into();
    };
    let harness = if t.harness.is_empty() {
        "?"
    } else {
        t.harness.as_str()
    };
    let mut s = match (&t.session_id, &t.term_id) {
        (Some(sid), _) => format!("{harness} session {sid}"),
        (None, Some(term)) => format!("{harness} term {term}"),
        (None, None) => format!("{harness} new session"),
    };
    if !t.cwd_basename.is_empty() {
        s.push_str(&format!(" ({})", t.cwd_basename));
    }
    s
}

fn act_text(f: &ActFields) -> String {
    let mut s = format!(
        "{} {} -> {} {} {}",
        f.id,
        who(&f.actor),
        target_text(&f.to),
        kind_word(f.kind),
        f.state
    );
    if f.unconfirmed {
        s.push_str(" (unconfirmed)");
    }
    if let Some(h) = f.hold_reason {
        s.push_str(&format!(" ({h})"));
    }
    if let Some(q) = f.question.as_ref().and_then(|q| q.questions.first()) {
        s.push_str(&format!(
            "  asks the operator: {}",
            crate::routes::dispatch_question::one_line(&q.question)
        ));
    }
    if let Some(q) = &f.side_question {
        s.push_str(&format!("  side-question of {}", q.of_session));
        if let Some(fork) = &q.fork_session_id {
            s.push_str(&format!(" fork {fork}"));
        }
    }
    if let Some(p) = &f.parent {
        s.push_str(&format!("  parent {p}"));
        if &f.root != p {
            s.push_str(&format!(" root {}", f.root));
        }
    }
    s
}

fn thread_text(t: &ThreadRowWire) -> String {
    // DISP43: a decision a standing rule made names the rule, not a person.
    if let Some(rule) = &t.rule_id {
        let verb = match t.kind {
            Kind::Approve => Some("allowed"),
            Kind::Deny => Some("denied"),
            _ => None,
        };
        if let Some(verb) = verb {
            return format!("{} {verb} by rule {rule}", t.id);
        }
    }
    // DISPFIX2: the operator's lift of a stop, named for the board.
    if t.kind == Kind::Policy && t.reason.as_deref() == Some(kb_core::dispatch::STOP_LIFTED) {
        let by = match t.actor.kind {
            FromKind::Operator => "operator".to_string(),
            _ => who(&t.actor),
        };
        return format!("{} stop lifted by {by}", t.id);
    }
    if t.kind == Kind::Policy && t.reason.as_deref() == Some(kb_core::dispatch::STOP_LIFT_UNDONE) {
        return format!("{} stop lift undone: the resume was not accepted", t.id);
    }
    let mut s = format!("{} {} {}", t.id, who(&t.actor), kind_word(t.kind));
    if let Some(st) = t.state {
        s.push(' ');
        s.push_str(outcome_word(st));
    }
    if let Some(r) = &t.reason {
        s.push_str(&format!(" ({r})"));
    }
    s
}

fn scrub_text(s: &mut String) {
    if s.is_empty() {
        return;
    }
    let (clean, _) = scrub_transcript(s, &ScrubOptions::secrets_only());
    *s = clean;
}

impl ActorWire {
    /// The off-loopback second scrub of the stored identity strings.
    fn rescrub(&mut self) {
        scrub_text(&mut self.id);
        scrub_text(&mut self.harness);
    }
}

fn rescrub_target(t: &mut Target) {
    if let Some(s) = &mut t.session_id {
        scrub_text(s);
    }
    if let Some(s) = &mut t.term_id {
        scrub_text(s);
    }
    scrub_text(&mut t.harness);
    scrub_text(&mut t.cwd_basename);
}

impl ActFields {
    fn build(ix: &Index<'_>, r: &Row) -> Self {
        let (state, unconfirmed) = ix.state_of(r);
        ActFields {
            seq: r.seq,
            id: r.id.clone(),
            at: r.at,
            state_at: ix.state_at_of(r),
            kind: r.kind,
            actor: actor_wire(&r.from),
            to: r.to.clone(),
            parent: r.parent.clone(),
            depth: r.depth,
            root: ix.root_of(r),
            body: r.body.clone(),
            answers: r.answers.clone(),
            rule_id: r.rule_id.clone(),
            consent: r.consent,
            expires_at: (state == "pending-operator").then_some(r.at + PENDING_EXPIRY_SECS),
            edited: ix.edited_of(r),
            side_question: ix.side_question_of(r),
            resume_cost: None,
            cwd: None,
            shown_text: None,
            shown_cut: false,
            text_redacted: false,
            target_unclear: false,
            asked_by: None,
            consent_note: ix.consent_note_of(r, &state),
            question: crate::routes::dispatch_question::question_wire(r),
            decided_by_rule: ix.rule_decision_of(r),
            hold_reason: ix.hold_reason_of(r, &state),
            state,
            unconfirmed,
        }
    }

    /// The off-loopback second scrub: every stored free-text field.
    fn rescrub(&mut self) {
        self.actor.rescrub();
        if let Some(t) = &mut self.to {
            rescrub_target(t);
        }
        if let Some(r) = &mut self.rule_id {
            scrub_text(r);
        }
        if let Some(d) = &mut self.decided_by_rule {
            scrub_text(&mut d.rule_id);
        }
        if let Some(b) = &mut self.body {
            scrub_text(&mut b.scrubbed);
        }
        if let Some(e) = &mut self.edited {
            scrub_text(&mut e.body.scrubbed);
        }
        if let Some(q) = &mut self.side_question {
            scrub_text(&mut q.of_session);
            if let Some(f) = &mut q.fork_session_id {
                scrub_text(f);
            }
        }
        if let Some(q) = &mut self.question {
            for s in &mut q.questions {
                scrub_text(&mut s.header);
                scrub_text(&mut s.question);
                for o in &mut s.options {
                    scrub_text(o);
                }
            }
        }
        if let Some(a) = &mut self.answers {
            scrub_text(&mut a.args_scrubbed);
            if let Some(q) = &mut a.question {
                scrub_text(q);
            }
        }
        scrub_text(&mut self.state);
    }
}

fn act_wire(ix: &Index<'_>, r: &Row, loopback: bool) -> ActWire {
    let mut act = ActFields::build(ix, r);
    let mut text = act_text(&act);
    if !loopback {
        act.rescrub();
        scrub_text(&mut text);
    }
    ActWire { act, text }
}

fn thread_wire(r: &Row, loopback: bool) -> ThreadRowWire {
    let mut t = ThreadRowWire {
        seq: r.seq,
        id: r.id.clone(),
        at: r.at,
        kind: r.kind,
        actor: actor_wire(&r.from),
        state: r.state,
        reason: r.reason.clone(),
        rule_id: r.rule_id.clone(),
        text: String::new(),
    };
    t.text = thread_text(&t);
    if !loopback {
        t.actor.rescrub();
        if let Some(rule) = &mut t.rule_id {
            scrub_text(rule);
        }
        if let Some(reason) = &mut t.reason {
            scrub_text(reason);
        }
        scrub_text(&mut t.text);
    }
    t
}

// ---------------------------------------------------------------------------
// Filters
// ---------------------------------------------------------------------------

/// Parsed `GET /api/dispatch` query. Every value is validated; an unknown
/// value is a 400, never ignored.
#[derive(Debug, Default, Clone)]
pub struct Filters {
    pub session: Option<String>,
    pub states: Vec<String>,
    pub root: Option<String>,
    pub kinds: Vec<Kind>,
    pub limit: usize,
    pub cursor: Option<u64>,
}

fn valid_id(s: &str) -> bool {
    s.strip_prefix("d-")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Parse the query pairs. `Err((code, detail))` is a 400.
pub fn parse_filters(q: &HashMap<String, String>) -> Result<Filters, (&'static str, String)> {
    const KNOWN: [&str; 6] = ["session", "state", "root", "kind", "limit", "cursor"];
    if let Some(k) = q.keys().find(|k| !KNOWN.contains(&k.as_str())) {
        return Err(("bad-filter", format!("unknown parameter {k:?}")));
    }
    let mut f = Filters {
        limit: LIST_DEFAULT,
        ..Filters::default()
    };
    if let Some(s) = q.get("session") {
        if s.is_empty() || s.len() > 200 {
            return Err(("bad-filter", "session must be a non-empty id".into()));
        }
        f.session = Some(s.clone());
    }
    if let Some(s) = q.get("state") {
        for tok in s.split(',').map(str::trim) {
            let ok = STATE_WORDS.contains(&tok)
                || tok.strip_prefix("refused:").is_some_and(|r| !r.is_empty());
            if !ok {
                return Err(("bad-filter", format!("unknown state {tok:?}")));
            }
            f.states.push(tok.to_string());
        }
    }
    if let Some(s) = q.get("root") {
        if !valid_id(s) {
            return Err((
                "bad-filter",
                format!("root must look like d-<n>, got {s:?}"),
            ));
        }
        f.root = Some(s.clone());
    }
    if let Some(s) = q.get("kind") {
        for tok in s.split(',').map(str::trim) {
            match ACT_KINDS.iter().find(|(w, _)| *w == tok) {
                Some((_, k)) => f.kinds.push(*k),
                None => return Err(("bad-filter", format!("unknown kind {tok:?}"))),
            }
        }
    }
    if let Some(s) = q.get("limit") {
        match s.parse::<usize>() {
            Ok(n) if n >= 1 => f.limit = n.min(LIST_MAX),
            _ => return Err(("bad-filter", "limit must be a positive integer".into())),
        }
    }
    if let Some(s) = q.get("cursor") {
        match s.parse::<u64>() {
            Ok(n) => f.cursor = Some(n),
            Err(_) => return Err(("bad-filter", "cursor must be a seq number".into())),
        }
    }
    Ok(f)
}

fn state_matches(state: &str, wanted: &[String]) -> bool {
    wanted.is_empty()
        || wanted.iter().any(|w| {
            if w == "refused" {
                state.starts_with("refused:")
            } else {
                state == w
            }
        })
}

/// Build one page of the list. PURE over `rows`.
pub fn build_list(rows: &[Row], f: &Filters, loopback: bool) -> ListWire {
    build_list_with(Index::new(rows), rows, f, loopback)
}

/// [`build_list`] that also derives the slash-command note from `cat`.
pub fn build_list_cat(
    rows: &[Row],
    f: &Filters,
    loopback: bool,
    cat: &crate::dispatch_slash::SlashCatalogue,
) -> ListWire {
    build_list_with(Index::new(rows).with_catalogue(cat), rows, f, loopback)
}

fn build_list_with(ix: Index<'_>, rows: &[Row], f: &Filters, loopback: bool) -> ListWire {
    let mut acts: Vec<&Row> = rows.iter().filter(|r| is_act(r.kind)).collect();
    acts.sort_by_key(|r| std::cmp::Reverse(r.seq));
    let mut items = Vec::new();
    let mut more = false;
    for r in acts {
        if f.cursor.is_some_and(|c| r.seq >= c) {
            continue;
        }
        if !f.kinds.is_empty() && !f.kinds.contains(&r.kind) {
            continue;
        }
        if let Some(root) = &f.root {
            if &ix.root_of(r) != root {
                continue;
            }
        }
        if let Some(sid) = &f.session {
            if !ix.session_matches(r, sid) {
                continue;
            }
        }
        if !f.states.is_empty() && !state_matches(&ix.state_of(r).0, &f.states) {
            continue;
        }
        if items.len() == f.limit {
            more = true;
            break;
        }
        items.push(act_wire(&ix, r, loopback));
    }
    let next_cursor = if more {
        items.last().map(|i| i.act.seq)
    } else {
        None
    };
    ListWire { items, next_cursor }
}

/// Build the show response for `id`, or `None` for an unknown id or a row
/// that is not an act.
pub fn build_show(rows: &[Row], id: &str, loopback: bool) -> Option<ShowWire> {
    build_show_with(Index::new(rows), id, loopback)
}

/// [`build_show`] that also derives the slash-command note from `cat`.
pub fn build_show_cat(
    rows: &[Row],
    id: &str,
    loopback: bool,
    cat: &crate::dispatch_slash::SlashCatalogue,
) -> Option<ShowWire> {
    build_show_with(Index::new(rows).with_catalogue(cat), id, loopback)
}

fn build_show_with(ix: Index<'_>, id: &str, loopback: bool) -> Option<ShowWire> {
    let r = *ix.by_id.get(id)?;
    if !is_act(r.kind) {
        return None;
    }
    let mut wire = act_wire(&ix, r, loopback);
    let thread: Vec<ThreadRowWire> = ix
        .acting
        .get(id)
        .map(|v| v.iter().map(|t| thread_wire(t, loopback)).collect())
        .unwrap_or_default();
    let children: Vec<ChildWire> = ix
        .children
        .get(id)
        .map(|v| {
            v.iter()
                .map(|c| {
                    let w = act_wire(&ix, c, loopback);
                    ChildWire {
                        id: w.act.id.clone(),
                        kind: w.act.kind,
                        state: w.act.state.clone(),
                        text: w.text,
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let mut text = std::mem::take(&mut wire.text);
    for t in &thread {
        text.push_str(&format!("\n  {}", t.text));
    }
    for c in &children {
        text.push_str(&format!("\n  child {}", c.text));
    }
    Some(ShowWire {
        act: wire.act,
        children,
        thread,
        text,
    })
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// A `spawn_blocking` join error (a panicked or cancelled task) is a 500,
/// never an empty page or a "not found".
#[allow(clippy::result_large_err)]
fn join_or_500<T>(res: Result<T, tokio::task::JoinError>) -> Result<T, Response<Body>> {
    res.map_err(|e| {
        problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "dispatch-read-failed",
            e.to_string(),
        )
    })
}

async fn read_rows(state: &Arc<KbHandles>) -> Result<Vec<Row>, Response<Body>> {
    let st = state.clone();
    let res =
        tokio::task::spawn_blocking(move || st.dispatch_ledger().and_then(|l| l.read_rows())).await;
    match join_or_500(res)? {
        Ok(rows) => Ok(rows),
        Err(e) => Err(problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "dispatch-read-failed",
            e.to_string(),
        )),
    }
}

fn loopback_of(state: &KbHandles, peer: SocketAddr, headers: &HeaderMap) -> bool {
    is_loopback_origin(
        Some(peer.ip()),
        headers,
        &state.origin.trusted_proxies.load(),
    )
}

/// DISP32: a pending `resume` carries what loading that session costs,
/// computed now from the chain (never stored, never scored).
///
/// `stopped` is `stopped_sessions` of the ledger the act was built from.
/// DISPCLEAN: the row's own `to.session_id` is the raw id of the chain, while
/// a stop names the bound CHILD id, which can be any other member of a
/// segmented chain; the stopped note therefore also fires when any chain
/// member is stopped.
async fn fill_resume_cost(
    state: &Arc<KbHandles>,
    act: &mut ActFields,
    stopped: &std::collections::HashSet<String>,
) {
    if act.kind != Kind::Resume || act.state != "pending-operator" {
        return;
    }
    if let Some(sid) = act.to.as_ref().and_then(|t| t.session_id.clone()) {
        act.resume_cost = Some(crate::routes::dispatch_resume::resume_cost(state, &sid).await);
        if !stopped.is_empty()
            && !act
                .consent_note
                .as_deref()
                .is_some_and(|n| n.contains(NOTE_STOPPED))
        {
            let mut ids = vec![sid.clone()];
            ids.extend(
                crate::routes::sessions::session_chain_parts(state, &sid)
                    .await
                    .into_iter()
                    .map(|p| p.session_id),
            );
            if ids.iter().any(|i| stopped.contains(i)) {
                // A slash-unknown note may already be there: keep both, the
                // stopped paragraph first (the order `consent_note_of` uses).
                act.consent_note = Some(match act.consent_note.take() {
                    Some(n) => format!("{NOTE_STOPPED} {n}"),
                    None => NOTE_STOPPED.to_string(),
                });
            }
        }
        // Outside kb-term there is nothing to consult: say so on the card.
        if !crate::routes::dispatch_resume::bound_anywhere(state, &sid).await {
            let note = match act.consent_note.take() {
                Some(n) => format!("{n} {NOTE_UNSEEN}"),
                None => NOTE_UNSEEN.to_string(),
            };
            act.consent_note = Some(note);
        }
    }
}

/// Name the full directory of a pending `start` or permission request, and the
/// whole argument of the latter (see the module doc). The caller has checked
/// that this read is the operator's.
fn fill_operator_only(state: &KbHandles, act: &mut ActFields) {
    if act.state != "pending-operator" {
        return;
    }
    if act.kind == Kind::Start {
        act.cwd = state
            .dispatch_start
            .current()
            .and_then(|svc| svc.pending_cwd(act.seq));
    }
    if act.kind != Kind::Answer {
        return;
    }
    let request = act.parent.as_deref().unwrap_or(&act.id);
    if state.dispatch_start.perms.marks(request).is_none() {
        return;
    }
    if let Some(whole) = state.dispatch_start.perms.whole_of(request) {
        act.shown_text = Some(whole.text);
        act.shown_cut = whole.cut;
    }
    act.cwd = act
        .to
        .as_ref()
        .and_then(|t| t.session_id.as_deref())
        .and_then(|sid| state.live_registry.row_of(sid))
        .and_then(|row| row.cwd);
}

/// Say what the shown text of a pending act leaves out (see the module doc).
/// The marks of a permission request also stand on an agent's proposal on it:
/// the tap decides the request.
fn fill_shown_text(state: &KbHandles, act: &mut ActFields) {
    if act.state != "pending-operator" {
        return;
    }
    let mut notes: Vec<&str> = Vec::new();
    if act.kind == Kind::Answer {
        let request = act.parent.as_deref().unwrap_or(&act.id);
        let Some(marks) = state.dispatch_start.perms.marks(request) else {
            return;
        };
        act.text_redacted = marks.redacted;
        act.target_unclear = marks.unclear;
        act.asked_by = state.dispatch_start.perms.asked_by(request);
        if marks.redacted {
            notes.push(NOTE_REDACTED_CALL);
        }
        if marks.unclear {
            notes.push(NOTE_TARGET_UNCLEAR);
        }
        if marks.invisible {
            notes.push(NOTE_INVISIBLE);
        }
    } else {
        let shown = act.body.as_ref().map_or("", |b| b.scrubbed.as_str());
        act.text_redacted = state
            .dispatch_start
            .current()
            .is_some_and(|svc| svc.pending_differs(act.seq, shown));
        if act.text_redacted {
            notes.push(NOTE_REDACTED_TEXT);
        }
    }
    for n in notes {
        act.consent_note = Some(match act.consent_note.take() {
            Some(first) => format!("{first} {n}"),
            None => n.to_string(),
        });
    }
}

/// `GET /api/dispatch` — acts, newest first, paginated and filtered.
pub async fn list(
    State(state): State<Arc<KbHandles>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response<Body> {
    if !state.config.read().await.dispatch.enabled() {
        return disabled_404();
    }
    let filters = match parse_filters(&q) {
        Ok(f) => f,
        Err((code, detail)) => return problem(StatusCode::BAD_REQUEST, code, detail),
    };
    let loopback = loopback_of(&state, peer, &headers);
    let rows = match read_rows(&state).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let paths = state.paths.clone();
    let built = tokio::task::spawn_blocking(move || {
        let cat = crate::dispatch_slash::SlashCatalogue::load_blocking(&paths);
        let stopped = kb_core::dispatch::stopped_sessions(&rows);
        (build_list_cat(&rows, &filters, loopback, &cat), stopped)
    })
    .await;
    match join_or_500(built) {
        Ok((mut page, stopped)) => {
            let operator = gate_read(&state, &headers, &identity).await.is_ok();
            for item in &mut page.items {
                fill_resume_cost(&state, &mut item.act, &stopped).await;
                fill_shown_text(&state, &mut item.act);
                if operator {
                    fill_operator_only(&state, &mut item.act);
                }
            }
            no_store_json(page)
        }
        Err(resp) => resp,
    }
}

/// `GET /api/dispatch/{id}` — one act, its derived state, children and thread.
pub async fn show(
    State(state): State<Arc<KbHandles>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response<Body> {
    if !state.config.read().await.dispatch.enabled() {
        return disabled_404();
    }
    let unknown = || {
        problem(
            StatusCode::NOT_FOUND,
            "dispatch-unknown",
            format!("no dispatch act {id:?}"),
        )
    };
    if !valid_id(&id) {
        return unknown();
    }
    let loopback = loopback_of(&state, peer, &headers);
    let rows = match read_rows(&state).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let want = id.clone();
    let paths = state.paths.clone();
    let built = tokio::task::spawn_blocking(move || {
        let cat = crate::dispatch_slash::SlashCatalogue::load_blocking(&paths);
        let stopped = kb_core::dispatch::stopped_sessions(&rows);
        (build_show_cat(&rows, &want, loopback, &cat), stopped)
    })
    .await;
    match join_or_500(built) {
        Ok((Some(mut w), stopped)) => {
            fill_resume_cost(&state, &mut w.act, &stopped).await;
            fill_shown_text(&state, &mut w.act);
            if gate_read(&state, &headers, &identity).await.is_ok() {
                fill_operator_only(&state, &mut w.act);
            }
            no_store_json(w)
        }
        Ok((None, _)) => unknown(),
        Err(resp) => resp,
    }
}

// ---------------------------------------------------------------------------
// The `dispatch.updated` event payload
// ---------------------------------------------------------------------------

/// The payload of `dispatch.updated`: ids and the derived state of the
/// affected act ONLY. Never a body, args, question or reason text (#24: the
/// event says "something changed, re-read"; the text rides the routes above,
/// behind their gate).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UpdatedPayload {
    pub seq: u64,
    pub id: String,
    pub kind: Kind,
    /// The act this row acts on (approve, deny, stop, outcome).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub of: Option<String>,
    /// The thread root of the affected act.
    pub root: String,
    /// Derived state of the affected act: the `of` target when there is one,
    /// else the row itself.
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_session: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_session: Option<String>,
    /// The AFFECTED act's sender session (a session-kind actor with an id),
    /// so a `session:` filter matches an outcome for an act the session sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub act_from_session: Option<String>,
    /// The AFFECTED act's target session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub act_to_session: Option<String>,
}

/// Build the payload for the row just appended. `rows` is the ledger
/// INCLUDING `row`.
pub fn updated_payload(row: &Row, rows: &[Row]) -> UpdatedPayload {
    let ix = Index::new(rows);
    let affected: &Row = row
        .of
        .as_deref()
        .and_then(|of| ix.by_id.get(of).copied())
        .unwrap_or(row);
    let state = ix.state_of(affected).0;
    UpdatedPayload {
        seq: row.seq,
        id: row.id.clone(),
        kind: row.kind,
        of: row.of.clone(),
        root: ix.root_of(affected),
        state,
        from_session: (row.from.kind == FromKind::Session && !row.from.id.is_empty())
            .then(|| row.from.id.clone()),
        to_session: affected
            .to
            .as_ref()
            .and_then(|t| t.session_id.clone())
            .or_else(|| row.to.as_ref().and_then(|t| t.session_id.clone())),
        act_from_session: (affected.from.kind == FromKind::Session && !affected.from.id.is_empty())
            .then(|| affected.from.id.clone()),
        act_to_session: affected.to.as_ref().and_then(|t| t.session_id.clone()),
    }
}

/// Emit `dispatch.updated` for one appended row. The write path calls this
/// exactly once per append (#24); no read route calls it.
pub fn emit_updated(bus: &EventBus, row: &Row, rows: &[Row]) -> u64 {
    let payload = serde_json::to_value(updated_payload(row, rows)).unwrap_or_default();
    bus.emit("dispatch.updated", payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::dispatch::{Actor, Body as RowBody};

    fn actor(kind: FromKind, id: &str, harness: &str, strength: Strength) -> Actor {
        Actor {
            kind,
            id: id.into(),
            harness: harness.into(),
            strength,
        }
    }

    fn row(seq: u64, kind: Kind) -> Row {
        Row {
            seq,
            id: format!("d-{seq}"),
            at: 1_000 + seq as i64,
            kind,
            from: actor(FromKind::Session, "s-aa11", "claude", Strength::Claimed),
            to: Some(Target {
                session_id: Some("s-bb22".into()),
                term_id: None,
                harness: "omp".into(),
                cwd_basename: "repo".into(),
            }),
            parent: None,
            depth: 0,
            root: None,
            body: Some(RowBody {
                scrubbed: format!("BODYTEXT-{seq}"),
                sha256: "0".repeat(64),
                len: 10,
            }),
            answers: None,
            rule_id: None,
            of: None,
            state: None,
            reason: None,
            consent: Consent::Free,
        }
    }

    fn outcome(seq: u64, of: &str, state: OutcomeState) -> Row {
        let mut r = row(seq, Kind::Outcome);
        r.body = None;
        r.to = None;
        r.of = Some(of.into());
        r.state = Some(state);
        r.from = actor(FromKind::Operator, "operator", "", Strength::Operator);
        r
    }

    #[test]
    fn payload_keys_are_ids_and_state_only_and_never_body_text() {
        let mut send = row(1, Kind::Send);
        send.body.as_mut().unwrap().scrubbed = "PLANTED-SECRET-IN-BODY".into();
        send.reason = Some("PLANTED-SECRET-IN-REASON".into());
        let out = outcome(2, "d-1", OutcomeState::Delivered);
        let rows = vec![send, out.clone()];
        let p = updated_payload(&out, &rows);
        let v = serde_json::to_value(&p).unwrap();
        let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "act_from_session",
                "act_to_session",
                "id",
                "kind",
                "of",
                "root",
                "seq",
                "state",
                "to_session"
            ],
            "an operator outcome has no from_session; the rest are fixed"
        );
        assert_eq!(v["state"], "delivered", "state of the AFFECTED act");
        assert_eq!(v["of"], "d-1");
        assert_eq!(v["to_session"], "s-bb22");
        assert_eq!(v["act_from_session"], "s-aa11", "the act's sender");
        assert_eq!(v["act_to_session"], "s-bb22");
        let s = v.to_string();
        assert!(!s.contains("PLANTED"), "no body or reason text: {s}");
        assert!(!s.contains("BODYTEXT"), "{s}");

        // The act's own row names its sender.
        let p = updated_payload(&rows[0], &rows);
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(v["from_session"], "s-aa11");
        assert!(v.get("of").is_none());
        assert!(!v.to_string().contains("PLANTED"));
    }

    /// DRAFTQ: a queued act with the delivery service's hold row says why;
    /// the state stays `queued`, and a delivered act carries no reason.
    #[test]
    fn a_held_queued_act_names_the_hold_reason_and_nothing_else_changes() {
        let send = row(1, Kind::Send);
        let mut hold = outcome(2, "d-1", OutcomeState::Queued);
        hold.reason = Some(crate::dispatch_delivery::HELD_OPERATOR_TYPING.into());
        let rows = vec![send.clone(), hold];
        let ix = Index::new(&rows);
        let act = ActFields::build(&ix, &send);
        assert_eq!(act.state, "queued");
        assert_eq!(act.hold_reason, Some("held:operator-typing"));
        assert!(act_text(&act).contains("(held:operator-typing)"));
        // Any other queued reason is not surfaced as a hold.
        let mut other = outcome(2, "d-1", OutcomeState::Queued);
        other.reason = Some("something-else".into());
        let rows = vec![send.clone(), other];
        let ix = Index::new(&rows);
        assert_eq!(ActFields::build(&ix, &send).hold_reason, None);
        // Once delivered the label is gone.
        let mut hold = outcome(2, "d-1", OutcomeState::Queued);
        hold.reason = Some(crate::dispatch_delivery::HELD_OPERATOR_TYPING.into());
        let rows = vec![
            send.clone(),
            hold,
            outcome(3, "d-1", OutcomeState::Delivered),
        ];
        let ix = Index::new(&rows);
        let act = ActFields::build(&ix, &send);
        assert_eq!(act.state, "delivered");
        assert_eq!(act.hold_reason, None);
    }

    #[test]
    fn act_sessions_name_the_affected_acts_sender_and_target_not_the_rows() {
        // An operator outcome for an act a session sent: no from_session of
        // its own, but the act's sender rides act_from_session.
        let send = row(1, Kind::Send);
        let out = outcome(2, "d-1", OutcomeState::Seen);
        let rows = vec![send.clone(), out.clone()];
        let p = updated_payload(&out, &rows);
        assert_eq!(p.from_session, None);
        assert_eq!(p.act_from_session.as_deref(), Some("s-aa11"));
        assert_eq!(p.act_to_session.as_deref(), Some("s-bb22"));
        // An operator-sent act has no act_from_session.
        let mut start = row(3, Kind::Start);
        start.from = actor(FromKind::Operator, "operator", "", Strength::Operator);
        let p = updated_payload(&start, &[start.clone()]);
        assert_eq!(p.act_from_session, None);
        // The act's own row names the same pair.
        let p = updated_payload(&send, &rows);
        assert_eq!(p.act_from_session.as_deref(), Some("s-aa11"));
        assert_eq!(p.act_to_session.as_deref(), Some("s-bb22"));
    }

    #[tokio::test]
    async fn a_join_error_is_a_500_dispatch_read_failed() {
        let res = tokio::task::spawn_blocking(|| -> u8 { panic!("boom") }).await;
        let resp = join_or_500(res).unwrap_err();
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 16)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["code"], "dispatch-read-failed");
        assert_eq!(v["status"], 500);
        let ok = join_or_500(tokio::task::spawn_blocking(|| 7u8).await).unwrap();
        assert_eq!(ok, 7);
    }

    #[test]
    fn emit_updated_emits_one_frame_with_the_typed_payload() {
        let bus = EventBus::new(16, 16);
        let send = row(1, Kind::Send);
        let rows = vec![send.clone()];
        emit_updated(&bus, &send, &rows);
        let frames = bus.snapshot_since(0);
        let dispatch: Vec<_> = frames
            .iter()
            .filter(|e| e.type_ == "dispatch.updated")
            .collect();
        assert_eq!(dispatch.len(), 1, "exactly one frame per call");
        assert_eq!(dispatch[0].payload["id"], "d-1");
        assert_eq!(dispatch[0].payload["state"], "queued");
    }

    #[test]
    fn state_at_is_when_the_derived_state_was_reached() {
        let at_of = |rows: &[Row], id: &str| {
            let l = build_list(rows, &parse_filters(&HashMap::new()).unwrap(), true);
            let it = l.items.iter().find(|i| i.act.id == id).unwrap();
            it.act.state_at
        };
        // A pending act has no state row yet: its own `at`.
        let mut pend = row(1, Kind::Send);
        pend.consent = Consent::Operator;
        assert_eq!(at_of(&[pend.clone()], "d-1"), 1_001);
        // Approved then queued: the approve row's `at`, not the act's.
        let mut approve = row(2, Kind::Approve);
        approve.of = Some("d-1".into());
        approve.from = actor(FromKind::Operator, "operator", "", Strength::Operator);
        assert_eq!(at_of(&[pend.clone(), approve.clone()], "d-1"), 1_002);
        // Delivered: the outcome row's `at`; a later duplicate outcome changes
        // nothing and does not reset it.
        let del = outcome(3, "d-1", OutcomeState::Delivered);
        let dup = outcome(4, "d-1", OutcomeState::Delivered);
        assert_eq!(
            at_of(&[pend.clone(), approve.clone(), del.clone()], "d-1"),
            1_003
        );
        assert_eq!(
            at_of(&[pend.clone(), approve.clone(), del, dup], "d-1"),
            1_003
        );
        // Expired: the expiry outcome row's `at`.
        let exp = outcome(2, "d-1", OutcomeState::Expired);
        assert_eq!(at_of(&[pend.clone(), exp], "d-1"), 1_002);
        // A live reply moves a delivered act to replied: the reply row's `at`.
        let mut free = row(1, Kind::Send);
        free.consent = Consent::Free;
        let fdel = outcome(2, "d-1", OutcomeState::Delivered);
        let mut live_reply = row(3, Kind::Reply);
        live_reply.of = Some("d-1".into());
        live_reply.consent = Consent::Free;
        assert_eq!(
            at_of(&[free.clone(), fdel.clone(), live_reply], "d-1"),
            1_003
        );
        // A reply still waiting for the operator never flips the act, so the
        // clock stays at the delivery.
        let mut waiting_reply = row(3, Kind::Reply);
        waiting_reply.of = Some("d-1".into());
        waiting_reply.consent = Consent::Operator;
        assert_eq!(at_of(&[free, fdel, waiting_reply], "d-1"), 1_002);
    }

    #[test]
    fn text_names_actor_harness_session_target_and_state() {
        let send = row(1, Kind::Send);
        let rows = vec![send];
        let list = build_list(&rows, &parse_filters(&HashMap::new()).unwrap(), true);
        let t = &list.items[0].text;
        for want in [
            "d-1", "claimed", "claude", "s-aa11", "s-bb22", "omp", "(repo)", "send", "queued",
        ] {
            assert!(t.contains(want), "{want} missing from {t}");
        }
        assert!(!t.contains("verified"));
        assert!(!t.contains("BODYTEXT"), "the line carries no body text");
    }

    #[test]
    fn label_comes_from_stored_strength_not_kind() {
        let mut r = row(1, Kind::Send);
        r.from = actor(FromKind::Operator, "operator", "", Strength::Claimed);
        let w = actor_wire(&r.from);
        assert_eq!(w.label, "claimed");
    }

    #[test]
    fn filters_reject_unknown_values() {
        let q = |k: &str, v: &str| {
            let mut m = HashMap::new();
            m.insert(k.to_string(), v.to_string());
            parse_filters(&m)
        };
        assert!(q("state", "nonsense").is_err());
        assert!(q("state", "refused:denied,queued").is_ok());
        assert!(q("kind", "approve").is_err(), "approve is not an act kind");
        assert!(q("root", "x-1").is_err());
        assert!(q("limit", "0").is_err());
        assert!(q("cursor", "abc").is_err());
        assert!(q("bogus", "1").is_err());
        assert_eq!(q("limit", "9999").unwrap().limit, LIST_MAX);
    }

    #[test]
    fn root_follows_the_parent_chain_without_a_stored_root() {
        let a = row(1, Kind::Start);
        let mut b = row(2, Kind::Send);
        b.parent = Some("d-1".into());
        let mut c = row(3, Kind::Send);
        c.parent = Some("d-2".into());
        let rows = vec![a, b, c];
        let ix = Index::new(&rows);
        assert_eq!(ix.root_of(&rows[2]), "d-1");
        assert_eq!(ix.root_of(&rows[0]), "d-1");
    }
}
