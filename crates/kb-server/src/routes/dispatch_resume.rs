//! kbt2 DISP32 (sessctl unit U3.2) — `POST /api/dispatch` with
//! `kind=resume`: launch a FINISHED session again and paste a message into
//! it, exactly like `kind=start` (same launch block, same readiness gate,
//! same 3 s quiet window, same caps), except the harness is started with
//! the session's own raw id so it loads its working context.
//!
//! Refusals, in order (the act row is written first, a refusal closes it):
//! global pause 503, terminal tier off, depth cap, rate cap 429, self
//! direction, `unknown-target` 404 (no kb holds a capture of that id),
//! `target-live` (the registry shows it running or bound to a terminal now:
//! use `send`), `resume-unsupported` (not claude/omp, or no known cwd),
//! `resume-over-cap`, `duplicate`. Then consent, then the caps inside
//! [`launch_start`](crate::routes::dispatch_start::launch_start).
//!
//! Resolution is ONE pure function, [`resolve_resume`]: any chain member id
//! (the bare part-1 id, a `-pNN` part, the raw `segment_of`) resolves to the
//! same raw harness id of the chain's TAIL part; an omp child resolves to
//! its `root_session_id` (omp resumes only top-level sessions); an
//! unsegmented session resolves to itself.
//!
//! Consent: the operator, or an agent resuming a session that is a
//! DESCENDANT of its own chain ([`kb_core::dispatch::descendants`]) is free,
//! the agent only with `dispatch_start::Standing::Verified`, as for a start;
//! anything else is `pending-operator` and waits for the operator's approve,
//! which re-resolves the session and its cwd NOW (`dispatch_ops`).
//!
//! The act wire of a pending resume carries an additive `resume_cost`
//! (transcript bytes when the live registry knows them, and the segment
//! count): computed at read time from the chain, never stored, never scored,
//! no dollar figure.
//!
//! Not built (no trustworthy signal exists): a "the operator is typing into
//! that terminal right now" hold. The tap's last-typed clock is per viewer
//! and lives inside the tap; no runner op reads it, and WebSocket typing and
//! native attach do not feed it. The registry's `holder = human` means the
//! turn ended, not that someone is typing.
//!
//! Text discipline is the start route's: raw text reaches the runner and
//! the in-memory queue only; the ledger holds the scrubbed copy.

use std::sync::Arc;

use axum::body::Body;
use axum::http::StatusCode;
use axum::response::Response;
use kb_core::dispatch::{
    derive_state, descendants, stopped_sessions, Actor, Consent, DerivedState, Kind, Row, Target,
    DUPLICATE_WINDOW_SECS,
};
use kb_core::sessions::live::{CaptureNote, CaptureReason, CaptureState, LiveState};
use kb_core::storage::sqlite::SegmentPart;

use crate::dispatch_delivery::{AuditCtx, PolicyView};
use crate::routes::dispatch_api::ResumeCost;
use crate::routes::dispatch_send::{accepted, append_act, hold_text_with_cwd, refused, Cx};
use crate::routes::dispatch_start::{
    compose_paste, cwd_basename, lineage, parse_harness, pre_refusal, sender_verified, start_reply,
    Launch, LaunchCx, PreRefusal,
};
use crate::routes::sessions::session_chain_parts;
use crate::routes::terms::free_text;
use crate::state::KbHandles;
use crate::terminal::wire::Harness;

/// The largest transcript a resume accepts, in bytes. It is the capture hook's
/// own cap (48 MiB): a session past it was refused or segmented at capture
/// and has no single transcript to load. A session whose size is unknown is
/// allowed (a 32 MiB segmented session was resumed in the spike and loaded
/// its working context).
pub(crate) const RESUME_MAX_BYTES: u64 = 48 * 1024 * 1024;

// ---------------------------------------------------------------------------
// Pure helpers (unit-tested)
// ---------------------------------------------------------------------------

/// The facts of one session row the resolver reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResumeRow {
    pub session_id: String,
    pub harness: String,
    pub cwd: Option<String>,
    pub root_session_id: Option<String>,
}

/// What a resume launches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResumeTarget {
    /// The raw harness id passed to the harness' resume flag.
    pub raw_id: String,
    pub harness: String,
    pub cwd: Option<String>,
    /// Every capture id of the chain (for the registry lookups).
    pub members: Vec<String>,
}

/// The chain `parts` (in chain order) and the session rows of its members
/// -> what to resume. `None` when no capture exists (`parts` is empty).
/// The raw id of the TAIL part is `root_session_id` (an omp child resumes its
/// root), else `segment_of`, else its own id; harness and cwd come from the
/// tail row.
pub(crate) fn resolve_resume(parts: &[SegmentPart], rows: &[ResumeRow]) -> Option<ResumeTarget> {
    let tail = parts.last()?;
    let row = rows.iter().find(|r| r.session_id == tail.session_id);
    let own = tail
        .segment_of
        .clone()
        .unwrap_or_else(|| tail.session_id.clone());
    let raw_id = row
        .and_then(|r| r.root_session_id.clone())
        .filter(|r| !r.is_empty())
        .unwrap_or(own);
    let cwd = row
        .and_then(|r| r.cwd.clone())
        .filter(|c| std::path::Path::new(c).is_absolute() && free_text(c));
    let mut members: Vec<String> = parts.iter().map(|p| p.session_id.clone()).collect();
    if !members.contains(&raw_id) {
        members.push(raw_id.clone());
    }
    Some(ResumeTarget {
        raw_id,
        harness: row.map(|r| r.harness.clone()).unwrap_or_default(),
        cwd,
        members,
    })
}

/// True when the capture note says the transcript is beyond what a resume
/// can load: a refused `over_cap` capture, or a known size past
/// [`RESUME_MAX_BYTES`]. Unknown size is allowed.
pub(crate) fn over_cap(note: Option<&CaptureNote>) -> bool {
    note.is_some_and(|n| {
        (n.state == CaptureState::Refused && n.reason == Some(CaptureReason::OverCap))
            || n.bytes.is_some_and(|b| b > RESUME_MAX_BYTES)
    })
}

/// True when `sender` already asked to resume `raw_id` with the same
/// (scrubbed) body within [`DUPLICATE_WINDOW_SECS`], ignoring refused,
/// expired or cancelled acts. `rows` is the ledger BEFORE the new act.
pub(crate) fn is_duplicate_resume(
    rows: &[Row],
    sender: &Actor,
    raw_id: &str,
    sha: &str,
    now: i64,
) -> bool {
    if sender.id.is_empty() {
        return false;
    }
    rows.iter().any(|r| {
        r.kind == Kind::Resume
            && r.from.kind == sender.kind
            && r.from.id == sender.id
            && r.to.as_ref().and_then(|t| t.session_id.as_deref()) == Some(raw_id)
            && r.body.as_ref().is_some_and(|b| b.sha256 == sha)
            && now - r.at <= DUPLICATE_WINDOW_SECS
            && !matches!(
                derive_state(r.seq, rows),
                Some(DerivedState::Refused(_) | DerivedState::Cancelled | DerivedState::Expired)
            )
    })
}

/// True when an earlier resume of `raw_id` is still launching (`queued`) or
/// was delivered within the last [`LAUNCHING_SECS`]: the harness has not
/// beaten yet, so the registry cannot tell the session is live again.
pub(crate) fn resume_in_flight(rows: &[Row], raw_id: &str, now: i64) -> bool {
    rows.iter().any(|r| {
        r.kind == Kind::Resume
            && r.to.as_ref().and_then(|t| t.session_id.as_deref()) == Some(raw_id)
            && match derive_state(r.seq, rows) {
                Some(DerivedState::Queued) => true,
                Some(DerivedState::Delivered) => now - r.at < LAUNCHING_SECS,
                _ => false,
            }
    })
}

/// How long a delivered resume keeps its session "launching".
const LAUNCHING_SECS: i64 = 120;

// ---------------------------------------------------------------------------
// Registry + store reads
// ---------------------------------------------------------------------------

/// The hands-off and stopped-chain refusals a `send` gets from the delivery
/// service, for the session a resume brings back. A resume names a session by
/// any chain member id, so EVERY id the session is known by (`ids`: what the
/// caller wrote, the raw id, every capture id of the chain) is checked.
/// Hands-off first, as the service orders them.
///
/// `lenient_stop` (DISPFIX2) skips the stopped-chain test: the OPERATOR may
/// resume a stopped session (their resume lifts the stop), and an agent's
/// resume that waits for the operator is not refused for it (the card says
/// plainly that approving lifts the stop). An agent's own FREE resume of a
/// stopped session stays refused `target-stopped`.
pub(crate) fn policy_refusal(
    rows: &[Row],
    ids: &[&str],
    lenient_stop: bool,
) -> Option<&'static str> {
    let view = PolicyView::from_rows(rows);
    if ids.iter().any(|i| view.is_hands_off(i)) {
        return Some("hands-off");
    }
    if !lenient_stop && !stopped_among(rows, ids).is_empty() {
        return Some("target-stopped");
    }
    None
}

/// The distinct members of `ids` a free stop closed and no operator lift
/// reopened, in `ids` order.
pub(crate) fn stopped_among(rows: &[Row], ids: &[&str]) -> Vec<String> {
    let stopped = stopped_sessions(rows);
    let mut out: Vec<String> = Vec::new();
    for i in ids {
        if stopped.contains(*i) && !out.iter().any(|o| o == i) {
            out.push((*i).to_string());
        }
    }
    out
}

/// The registry derives `sid` finished or presumed ended.
pub(crate) fn registry_finished(state: &KbHandles, sid: &str, now: i64) -> bool {
    state
        .live_registry
        .snapshot(now)
        .into_iter()
        .any(|(r, st, _)| {
            r.session_id == sid && matches!(st, LiveState::Finished | LiveState::PresumedEnded)
        })
}

/// DISPFIX2: `sid` is over for dispatch purposes: the registry derives it
/// finished or presumed ended AND no kb-term terminal is still bound to it.
/// A session that has only been silent for hours (`presumed_ended`) while its
/// terminal stays bound is NOT finished: a send reaches it and a resume is
/// refused. With no binding to consult (it runs outside kb-term) the
/// registry's word stands, as before.
pub(crate) fn effectively_finished(state: &KbHandles, sid: &str, now: i64) -> bool {
    registry_finished(state, sid, now) && bound_known(state, sid).is_none()
}

/// DISPCLEAN: the terminal bound (silence ignored) to `sid`, unless the
/// runner no longer knows it. A terminal killed with no `end` beat leaves the
/// registry binding behind; once a runner list was applied and omits the
/// terminal, the binding is a stale one and counts as finished. A directory
/// that was never refreshed keeps the binding (fail closed).
pub(crate) fn bound_known(state: &KbHandles, sid: &str) -> Option<String> {
    state
        .live_registry
        .bound_term_ignoring_silence(sid)
        .filter(|t| state.terminals.term_dir.knows(t))
}

/// DISPCLEAN: when any of `ids` still holds a binding, re-list the runner
/// (shared 1 s guard) so [`bound_known`] answers from a fresh directory.
pub(crate) async fn refresh_if_bound(state: &Arc<KbHandles>, ids: &[String]) {
    if ids
        .iter()
        .any(|i| state.live_registry.bound_term_ignoring_silence(i).is_some())
    {
        crate::terminal::dir_refresh::refresh_term_dir(state).await;
    }
}

/// DISPFIX2: some kb-term terminal is still bound (silence ignored) to `sid`
/// or to any member of its chain. Read-time, for the consent card.
pub(crate) async fn bound_anywhere(state: &Arc<KbHandles>, sid: &str) -> bool {
    let mut ids: Vec<String> = vec![sid.to_string()];
    ids.extend(
        session_chain_parts(state, sid)
            .await
            .into_iter()
            .map(|p| p.session_id),
    );
    refresh_if_bound(state, &ids).await;
    ids.iter().any(|i| bound_known(state, i).is_some())
}

/// Some kb holds a capture of `sid` (or `sid` is the raw id of a chain).
pub(crate) async fn captured(state: &Arc<KbHandles>, sid: &str) -> bool {
    !session_chain_parts(state, sid).await.is_empty()
}

/// Any of `ids` is running now: a registry row that is not finished, or a
/// kb-term terminal bound to it.
pub(crate) fn is_live(state: &KbHandles, ids: &[String], now: i64) -> bool {
    state
        .live_registry
        .snapshot(now)
        .into_iter()
        .any(|(r, st, _)| {
            ids.contains(&r.session_id)
                && !matches!(st, LiveState::Finished | LiveState::PresumedEnded)
        })
        // Silence ignored (DISPFIX2): a bound terminal is running however
        // long its session has been quiet.
        || ids.iter().any(|i| bound_known(state, i).is_some())
}

/// The capture note of the first of `ids` whose registry row carries one.
pub(crate) fn capture_note(state: &KbHandles, ids: &[String], now: i64) -> Option<CaptureNote> {
    let rows = state.live_registry.snapshot(now);
    ids.iter().find_map(|id| {
        rows.iter()
            .find(|(r, _, _)| &r.session_id == id)
            .and_then(|(r, _, _)| r.status.as_ref().and_then(|s| s.capture))
    })
}

/// Resolve `sid` (any chain member id) against the stores of every kb.
pub(crate) async fn load_target(state: &Arc<KbHandles>, sid: &str) -> Option<ResumeTarget> {
    let parts = session_chain_parts(state, sid).await;
    let tail = parts.last()?.session_id.clone();
    let mut futs: Vec<super::CorpusFut<'_, Option<ResumeRow>>> = Vec::new();
    for ctx in state.kbs.values() {
        let tail = tail.clone();
        futs.push(Box::pin(async move {
            match ctx.storage.sessions_get(tail).await {
                Ok(Some(r)) => Some(ResumeRow {
                    session_id: r.session_id,
                    harness: r.harness,
                    cwd: r.cwd,
                    root_session_id: r.root_session_id,
                }),
                _ => None,
            }
        }));
    }
    let rows: Vec<ResumeRow> = super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
        .collect();
    resolve_resume(&parts, &rows)
}

/// The cost hint of resuming `raw_id`: transcript bytes when the registry
/// holds a capture note for it, and the chain length. Read-time only.
pub(crate) async fn resume_cost(state: &Arc<KbHandles>, raw_id: &str) -> ResumeCost {
    let parts = session_chain_parts(state, raw_id).await;
    let mut ids: Vec<String> = vec![raw_id.to_string()];
    ids.extend(parts.iter().map(|p| p.session_id.clone()));
    let now = chrono::Utc::now().timestamp();
    ResumeCost {
        bytes: capture_note(state, &ids, now).and_then(|n| n.bytes),
        segments: parts.len().max(1) as u32,
    }
}

// ---------------------------------------------------------------------------
// Handler
// ---------------------------------------------------------------------------

/// `kind=resume`. The caller (`dispatch_send::handle`) has classified the
/// sender, read the ledger and holds the start lock.
pub(crate) async fn do_resume(cx: &Cx<'_>, sid: &str, text: &str) -> Response<Body> {
    let (terminal_on, max_terms) = {
        let cfg = cx.state.config.read().await;
        (cfg.terminal.enabled(), cfg.terminal.max_terms())
    };
    let target = load_target(cx.state, sid).await;
    {
        // A terminal killed without an `end` beat must not block the resume.
        let mut ids: Vec<String> = vec![sid.to_string()];
        if let Some(t) = &target {
            ids.push(t.raw_id.clone());
            ids.extend(t.members.iter().cloned());
        }
        refresh_if_bound(cx.state, &ids).await;
    }
    let raw = target
        .as_ref()
        .map(|t| t.raw_id.clone())
        .unwrap_or_else(|| sid.to_string());
    let to = Target {
        session_id: Some(raw.clone()),
        term_id: None,
        harness: target
            .as_ref()
            .map(|t| t.harness.clone())
            .unwrap_or_default(),
        cwd_basename: target
            .as_ref()
            .and_then(|t| t.cwd.as_deref())
            .map(cwd_basename)
            .unwrap_or_default(),
    };
    let lin = lineage(&cx.rows, cx.sender_sid.as_deref(), cx.operator);
    // Free: the operator, or a finished session of the sender's own chain.
    let own = cx.sender_sid.as_deref().is_some_and(|me| {
        let kids = descendants(&cx.rows, me);
        kids.contains(sid)
            || kids.contains(&raw)
            || target
                .as_ref()
                .is_some_and(|t| t.members.iter().any(|m| kids.contains(m)))
    });
    let class = crate::routes::dispatch_send::slash_class(cx, &to.harness, text).await;
    let free = cx.free(own, class, text);
    let consent = if free {
        Consent::Free
    } else {
        Consent::Operator
    };
    let full = !free && cx.pending_full();
    // Before the act row: an act this refuses is recorded without its words.
    let verdict = pre_refusal(&cx.rows, &cx.actor, &lin, terminal_on, cx.now, |s| {
        sender_verified(cx.state, s)
    });
    let act = match append_act(
        cx,
        Kind::Resume,
        Some(to),
        lin.clone(),
        None,
        (!full && verdict.is_none()).then(|| text.to_string()),
        consent,
    )
    .await
    {
        Ok(a) => a,
        Err(e) => return e,
    };

    if let Some(v) = verdict {
        let reason = match v {
            PreRefusal::Paused => "dispatch-paused",
            PreRefusal::TerminalDisabled => "terminal-disabled",
            PreRefusal::Depth => "depth-cap",
            PreRefusal::Rate => "rate-cap",
        };
        return refused(cx, &act, reason, None).await;
    }
    if let Some(me) = cx.sender_sid.as_deref() {
        if me == sid || me == raw {
            return refused(cx, &act, "self-direction", None).await;
        }
    }
    if class == crate::dispatch_slash::SlashClass::Panel {
        return crate::routes::dispatch_send::panel_refused(cx, &act, text).await;
    }
    let Some(t) = target else {
        // DISPFIX2: a session the registry shows running that no kb has a
        // capture of yet is live, not unknown: `send` is the verb.
        if is_live(cx.state, &[sid.to_string(), raw.clone()], cx.now) {
            return refused(cx, &act, "target-live", None).await;
        }
        return refused(cx, &act, "unknown-target", Some(StatusCode::NOT_FOUND)).await;
    };
    if resume_in_flight(&cx.rows, &raw, cx.now) || is_live(cx.state, &t.members, cx.now) {
        return refused(cx, &act, "target-live", None).await;
    }
    let harness = parse_harness(&t.harness);
    let (Some(harness), Some(cwd)) = (harness, t.cwd.clone()) else {
        return refused(cx, &act, "resume-unsupported", None).await;
    };
    if over_cap(capture_note(cx.state, &t.members, cx.now).as_ref()) {
        return refused(cx, &act, "resume-over-cap", None).await;
    }
    let ids: Vec<&str> = std::iter::once(sid)
        .chain(std::iter::once(raw.as_str()))
        .chain(t.members.iter().map(String::as_str))
        .collect();
    // The operator lifts a stop by resuming; an agent's resume that waits
    // for the operator is held with a card saying so. Only an agent's own
    // FREE resume of a stopped session is refused.
    if let Some(reason) = policy_refusal(&cx.rows, &ids, cx.operator || !free) {
        return refused(cx, &act, reason, None).await;
    }
    if let Some(sender) = cx.sender_sid.as_deref() {
        if crate::routes::dispatch_send::reaches(&cx.rows, &raw, sender, cx.now) {
            return refused(cx, &act, "cycle", None).await;
        }
    }
    if let Some(b) = &act.body {
        if is_duplicate_resume(&cx.rows, &cx.actor, &raw, &b.sha256, cx.now) {
            return refused(cx, &act, "duplicate", None).await;
        }
    }
    if full {
        return refused(cx, &act, "pending-cap", None).await;
    }
    if !free {
        hold_text_with_cwd(cx, &act, text, Some(cwd));
        AuditCtx::from_row(&act).emit("pending-operator");
        // The card's own paragraphs, said in the CLI text too.
        let mut why = cx.waiting(
            own,
            class,
            text,
            "that session is not one of your own chain",
        );
        if !stopped_among(&cx.rows, &ids).is_empty() {
            why.push_str(". ");
            why.push_str(crate::routes::dispatch_api::NOTE_STOPPED);
        }
        if !t.members.iter().any(|m| bound_known(cx.state, m).is_some()) {
            why.push_str(". ");
            why.push_str(crate::routes::dispatch_api::NOTE_UNSEEN);
        }
        return accepted(cx, &act.id, Some(why.as_str())).await;
    }
    // DISPFIX2: the operator's resume of a stopped session writes the lift
    // row FIRST (the board names who lifted it), then launches.
    let mut lifted: Vec<String> = Vec::new();
    if cx.operator {
        let stopped = stopped_among(&cx.rows, &ids);
        if !stopped.is_empty() {
            if let Err(resp) = crate::routes::dispatch_ops::write_stop_lifts(
                cx.state, &cx.actor, &act.id, &stopped, cx.now,
            )
            .await
            {
                return resp;
            }
            lifted = stopped;
        }
    }
    let paste = compose_paste(&act.id, &cx.actor, &cx.actor.harness, text);
    let launched = crate::routes::dispatch_start::launch_start(
        cx.state,
        cx.ledger,
        cx.svc,
        &LaunchCx {
            act: &act,
            rows: &cx.rows,
            harness,
            cwd: &cwd,
            text: paste,
            max_terms,
            now: cx.now,
            resume_sid: Some(raw),
        },
    )
    .await;
    // DISPCLEAN: the lift is written before the launch (the service reads
    // it), so a launch that is not accepted takes it back.
    if !lifted.is_empty() && crate::routes::dispatch_ops::launch_not_accepted(&launched) {
        crate::routes::dispatch_ops::undo_stop_lifts(cx.state, &cx.actor, &act.id, &lifted, cx.now)
            .await;
    }
    match launched {
        Launch::Refused(resp) => resp,
        Launch::Submitted(out) => {
            start_reply(cx.state, cx.ledger, &act, out, cx.loopback, cx.now).await
        }
    }
}

/// Re-resolve a pending resume at approve time: its raw id from the act's
/// target, then the session, harness and cwd NOW. `Err` is the refusal reason
/// to record.
pub(crate) async fn resolve_for_release(
    state: &Arc<KbHandles>,
    act: &Row,
    rows: &[Row],
    now: i64,
) -> Result<(Harness, String, String, Vec<String>), &'static str> {
    let Some(raw) = act.to.as_ref().and_then(|t| t.session_id.clone()) else {
        return Err("unknown-target");
    };
    let Some(t) = load_target(state, &raw).await else {
        return Err("unknown-target");
    };
    refresh_if_bound(state, &t.members).await;
    // Another resume of the same session (not this act) may be launching.
    let others: Vec<Row> = rows.iter().filter(|r| r.id != act.id).cloned().collect();
    if resume_in_flight(&others, &t.raw_id, now) || is_live(state, &t.members, now) {
        return Err("target-live");
    }
    let (Some(harness), Some(cwd)) = (parse_harness(&t.harness), t.cwd.clone()) else {
        return Err("resume-unsupported");
    };
    if over_cap(capture_note(state, &t.members, now).as_ref()) {
        return Err("resume-over-cap");
    }
    let ids: Vec<&str> = std::iter::once(raw.as_str())
        .chain(std::iter::once(t.raw_id.as_str()))
        .chain(t.members.iter().map(String::as_str))
        .collect();
    // Approving is the operator's own gesture: it lifts a stop (the caller
    // writes the lift rows named in the last element).
    if let Some(reason) = policy_refusal(rows, &ids, true) {
        return Err(reason);
    }
    // The cycle check of the request is re-run now: another act may have
    // closed the loop while this one waited.
    if act.from.kind == kb_core::dispatch::FromKind::Session
        && crate::routes::dispatch_send::reaches(rows, &t.raw_id, &act.from.id, now)
    {
        return Err("cycle");
    }
    let lift = stopped_among(rows, &ids);
    Ok((harness, cwd, t.raw_id, lift))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::dispatch::{DispatchLedger, FromKind, NewRow, Strength};

    fn part(id: &str, idx: i64, of: Option<&str>) -> SegmentPart {
        SegmentPart {
            session_id: id.into(),
            artifact_id: format!("a-{id}"),
            idx,
            started_at: 0,
            ended_at: 0,
            segment_of: of.map(str::to_string),
        }
    }

    fn row(id: &str, harness: &str, cwd: Option<&str>, root: Option<&str>) -> ResumeRow {
        ResumeRow {
            session_id: id.into(),
            harness: harness.into(),
            cwd: cwd.map(str::to_string),
            root_session_id: root.map(str::to_string),
        }
    }

    /// Part 1 is the bare raw id, parts 2..n are `<raw>-pNN` with
    /// `segment_of = raw`.
    fn chain3() -> Vec<SegmentPart> {
        vec![
            part("raw-1", 1, None),
            part("raw-1-p02", 2, Some("raw-1")),
            part("raw-1-p03", 3, Some("raw-1")),
        ]
    }

    #[test]
    fn a_three_part_chain_resolves_to_the_raw_id_of_its_tail() {
        let rows = vec![
            row("raw-1", "claude", Some("/w/a"), None),
            row("raw-1-p02", "claude", Some("/w/a"), None),
            row("raw-1-p03", "claude", Some("/w/b"), None),
        ];
        let t = resolve_resume(&chain3(), &rows).unwrap();
        assert_eq!(t.raw_id, "raw-1");
        assert_eq!(t.harness, "claude");
        assert_eq!(
            t.cwd.as_deref(),
            Some("/w/b"),
            "cwd comes from the tail row"
        );
        assert_eq!(t.members, ["raw-1", "raw-1-p02", "raw-1-p03"]);
    }

    #[test]
    fn every_member_id_of_a_chain_resolves_to_the_same_raw_id() {
        // `sessions_chain` answers the same ordered parts whichever member id
        // asked; the resolver depends on the parts only.
        let rows = vec![row("raw-1-p03", "claude", Some("/w"), None)];
        let first = resolve_resume(&chain3(), &rows).unwrap();
        for _member in ["raw-1", "raw-1-p02", "raw-1-p03"] {
            assert_eq!(resolve_resume(&chain3(), &rows).unwrap(), first);
        }
        assert_eq!(first.raw_id, "raw-1");
    }

    #[test]
    fn an_unsegmented_session_resolves_to_itself() {
        let parts = vec![part("solo-1", 1, None)];
        let t = resolve_resume(&parts, &[row("solo-1", "omp", Some("/w"), None)]).unwrap();
        assert_eq!(t.raw_id, "solo-1");
        assert_eq!(t.harness, "omp");
    }

    #[test]
    fn an_omp_child_resumes_its_root() {
        let parts = vec![part("child-1", 1, None)];
        let rows = vec![row("child-1", "omp", Some("/w"), Some("root-9"))];
        let t = resolve_resume(&parts, &rows).unwrap();
        assert_eq!(t.raw_id, "root-9");
        assert!(t.members.contains(&"child-1".to_string()));
        assert!(t.members.contains(&"root-9".to_string()));
    }

    #[test]
    fn no_capture_resolves_to_nothing_and_a_missing_cwd_stays_none() {
        assert_eq!(resolve_resume(&[], &[]), None);
        let parts = vec![part("solo-1", 1, None)];
        let t = resolve_resume(&parts, &[row("solo-1", "claude", None, None)]).unwrap();
        assert_eq!(t.cwd, None);
        // A relative cwd is no cwd.
        let t = resolve_resume(&parts, &[row("solo-1", "claude", Some("rel/dir"), None)]).unwrap();
        assert_eq!(t.cwd, None);
        // No row for the tail: no harness either.
        let t = resolve_resume(&parts, &[]).unwrap();
        assert_eq!(t.harness, "");
    }

    #[test]
    fn the_size_rule_refuses_over_cap_and_allows_unknown() {
        let note = |state, reason, bytes| CaptureNote {
            state,
            reason,
            bytes,
            at: None,
        };
        assert!(!over_cap(None), "unknown size is allowed");
        assert!(!over_cap(Some(&note(CaptureState::Ok, None, None))));
        assert!(!over_cap(Some(&note(
            CaptureState::Ok,
            None,
            Some(RESUME_MAX_BYTES)
        ))));
        assert!(over_cap(Some(&note(
            CaptureState::Ok,
            None,
            Some(RESUME_MAX_BYTES + 1)
        ))));
        assert!(over_cap(Some(&note(
            CaptureState::Refused,
            Some(CaptureReason::OverCap),
            None
        ))));
        assert!(!over_cap(Some(&note(
            CaptureState::Failed,
            Some(CaptureReason::Timeout),
            Some(10)
        ))));
    }

    fn actor(id: &str) -> Actor {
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

    fn resume_act(s: &Seed, from: &str, raw: &str, text: &str, at: i64) -> Row {
        let mut n = NewRow::new(at, Kind::Resume, actor(from));
        n.to = Some(Target {
            session_id: Some(raw.into()),
            term_id: None,
            harness: "claude".into(),
            cwd_basename: String::new(),
        });
        n.body_raw = Some(text);
        n.consent = Consent::Free;
        s.l.append(n).unwrap()
    }

    #[test]
    fn a_duplicate_resume_needs_the_same_sender_target_body_and_window() {
        let s = seed();
        let a = resume_act(&s, "me", "raw-1", "hello", 1_000);
        let rows = s.l.read_rows().unwrap();
        let sha = a.body.as_ref().unwrap().sha256.clone();
        assert!(is_duplicate_resume(
            &rows,
            &actor("me"),
            "raw-1",
            &sha,
            1_030
        ));
        assert!(!is_duplicate_resume(
            &rows,
            &actor("me"),
            "raw-1",
            &sha,
            1_100
        ));
        assert!(!is_duplicate_resume(
            &rows,
            &actor("you"),
            "raw-1",
            &sha,
            1_030
        ));
        assert!(!is_duplicate_resume(
            &rows,
            &actor("me"),
            "raw-2",
            &sha,
            1_030
        ));
        assert!(!is_duplicate_resume(
            &rows,
            &actor("me"),
            "raw-1",
            "other",
            1_030
        ));
    }

    fn outcome(s: &Seed, of: &str, state: kb_core::dispatch::OutcomeState, at: i64) {
        let mut n = NewRow::new(at, Kind::Outcome, actor("daemon"));
        n.of = Some(of.into());
        n.state = Some(state);
        n.consent = Consent::Free;
        s.l.append(n).unwrap();
    }

    #[test]
    fn a_resume_still_launching_keeps_its_session_in_flight() {
        use kb_core::dispatch::OutcomeState;
        let s = seed();
        let a = resume_act(&s, "me", "raw-1", "hello", 1_000);
        // A free act with no outcome derives queued: it is launching.
        assert!(resume_in_flight(&s.l.read_rows().unwrap(), "raw-1", 1_001));
        assert!(!resume_in_flight(&s.l.read_rows().unwrap(), "raw-2", 1_001));
        outcome(&s, &a.id, OutcomeState::Delivered, 1_050);
        let rows = s.l.read_rows().unwrap();
        assert!(resume_in_flight(&rows, "raw-1", 1_000 + LAUNCHING_SECS - 1));
        assert!(
            !resume_in_flight(&rows, "raw-1", 1_000 + LAUNCHING_SECS),
            "after the window the registry is the only truth"
        );
        let b = resume_act(&s, "me", "raw-3", "x", 2_000);
        outcome(&s, &b.id, OutcomeState::Refused, 2_001);
        assert!(!resume_in_flight(&s.l.read_rows().unwrap(), "raw-3", 2_002));
    }

    #[test]
    fn a_resume_holds_a_children_slot_like_a_start() {
        use crate::routes::dispatch_start::{open_children, open_own_starts};
        let s = seed();
        for sid in ["raw-1", "raw-2"] {
            let mut n = NewRow::new(1_000, Kind::Resume, actor("me"));
            n.root = Some("d-9".into());
            n.to = Some(Target {
                session_id: Some(sid.into()),
                ..Default::default()
            });
            n.body_raw = Some("x");
            n.consent = Consent::Free;
            s.l.append(n).unwrap();
        }
        let rows = s.l.read_rows().unwrap();
        let live = std::collections::HashSet::new();
        // Both are still launching (`queued`): they count under the root and
        // for the sender that made them.
        assert_eq!(open_children(&rows, "d-9", &live), 2);
        assert_eq!(open_own_starts(&rows, &actor("me"), &live, |_| true), 2);
        assert_eq!(open_own_starts(&rows, &actor("you"), &live, |_| true), 0);
    }

    #[test]
    fn a_stopped_session_is_refused_to_a_strict_caller_and_passes_a_lenient_one_until_lifted() {
        use kb_core::dispatch::OutcomeState;
        let s = seed();
        // d-1: parent's start, delivered with bound child `kid`; then a free
        // stop of it.
        let mut st = NewRow::new(1_000, Kind::Start, actor("parent"));
        st.consent = Consent::Free;
        st.body_raw = Some("go");
        let start = s.l.append(st).unwrap();
        let mut o = NewRow::new(1_001, Kind::Outcome, actor("daemon"));
        o.of = Some(start.id.clone());
        o.state = Some(OutcomeState::Delivered);
        o.consent = Consent::Free;
        o.to = Some(Target {
            session_id: Some("kid".into()),
            term_id: Some("t".into()),
            harness: "claude".into(),
            cwd_basename: String::new(),
        });
        s.l.append(o).unwrap();
        let mut stop = NewRow::new(1_002, Kind::Stop, actor("parent"));
        stop.consent = Consent::Free;
        stop.of = Some(start.id.clone());
        s.l.append(stop).unwrap();
        let rows = s.l.read_rows().unwrap();
        assert_eq!(
            policy_refusal(&rows, &["kid"], false),
            Some("target-stopped")
        );
        assert_eq!(policy_refusal(&rows, &["kid"], true), None, "lenient");
        assert_eq!(stopped_among(&rows, &["x", "kid", "kid"]), ["kid"]);
        // hands-off is never lenient.
        let mut h = NewRow::new(1_003, Kind::Policy, actor("daemon"));
        h.consent = Consent::Free;
        h.reason = Some("hands-off".into());
        h.to = Some(Target {
            session_id: Some("kid".into()),
            ..Default::default()
        });
        s.l.append(h).unwrap();
        let rows = s.l.read_rows().unwrap();
        assert_eq!(policy_refusal(&rows, &["kid"], true), Some("hands-off"));
    }
}
