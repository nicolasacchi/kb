//! `GET /api/terms/{id}/conversation/tail?after=&from=&cursor=` (TAILCORE):
//! the terminal tier's live tail of the Conversation view.
//!
//! The Conversation view reads landed captures, which trail the session by
//! minutes (or by the whole turn). This route answers what the transcript
//! holds beyond the last capture, including the turn still being written
//! (marked `provisional`). It is the ONE sanctioned sibling of the
//! loopback-only live lane (`/presence`, `/{id}/live`, which stay exactly as
//! they are): operator intent through the terminal tier's own gate, a forced
//! SECRETS scrub floor, no token, derived per request, persisted nowhere.
//!
//! **The gate** is `gate::gate_read`, the FIRST statement of the handler:
//! tier enabled (else a bodiless 404), the `X-Kb-Intent: terminal` header, an
//! exact-if-present `Origin`, `Sec-Fetch-Site` of `same-origin`/`none` when
//! present, no token callers, no loopback bypass. A refused or malformed
//! request never dials the runner. There is no CLI verb.
//!
//! **Binding.** The session comes ONLY from the live registry's VERIFIED
//! row for this terminal (`LiveRegistry::session_for_term`: a beat whose pid
//! is the pane's pid, claimed through `binding::claim_verified`). The cwd
//! `session_hint` is unverified and never consulted; no session id is ever
//! read from the client. A terminal with no verified row answers
//! `available:false, reason:"unbound"`.
//!
//! **Harnesses.** Claude Code and omp (OMPTAIL); any other bound session
//! answers `unsupported-harness`. The runner returns the harness's own
//! transcript lines: Claude's are interpreted as they are, omp's are first
//! translated to the same shape inside the cache entry (the Rust twin of the
//! capture adapter's jq program, with the same line ids, so a tail turn and
//! a captured turn share an id). omp's file is a tree: appended entries that
//! leave the branch being followed make the poll re-read a fresh window,
//! once, exactly as a replaced file does.
//!
//! **A branch that was left (WAYS-LEFT).** Going back in a conversation removes
//! nothing here: the turns left behind keep their place in both tools, and
//! `rewound_turns` names them, by the rule the capture is read with.
//!
//! **Source.** The transcript is read on the host by the runner (`fs_tail`),
//! never through a mount. Every byte the runner returns is secrets-scrubbed
//! before it reaches the interpreter or the cache (see
//! [`conv_tail_cache::Entry::ingest`]); the paths and entropy layers are not
//! applied, so the tail is operator content beyond secrets, at the same
//! tier as the PTY bytes (see invariant #11 for exactly in what sense).
//!
//! **Expected states are 200** with `available:false` and a closed reason
//! (`unbound`, `unsupported-harness`, `not-found`, `tail-unavailable`). A
//! runner that predates the op answers `bad-request` (unknown variant
//! `fs_tail`), one that predates omp refuses `harness: omp` with
//! `bad-request`, and an unreachable runner is a transport error: all three
//! are `tail-unavailable`, never a 5xx. Only a malformed request is an error.
//!
//! **Cost.** Per terminal: single-flight polls (an async mutex), at most one
//! runner read per second, a 16-slot LRU, and an idle poll (no new bytes) is
//! answered from the composed answer already held. `from` is advisory: it is
//! validated and otherwise ignored, so a lost response or a second tab never
//! re-bootstraps anything. `cursor` is the one of the caller's last answer:
//! it is then sent only what follows it (see [`conv_tail_cache`]); one that
//! is malformed or out of date gets the whole answer, never an error. The
//! answer is `Cache-Control: no-store`; nothing is persisted, no event is
//! emitted and the audit line carries ids and counts only.
//!
//! **The words in progress (LIVEWORDS).** A poll of this route also says that
//! somebody looks at the terminal, which makes kb's omp extension report the
//! message it is writing, and carries what was reported as `writing`. Both
//! happen in the route's own handler, never in [`bound_tail`]: a guest neither
//! counts as somebody who looks nor gets the words. See [`conv_tail_words`].
//!
//! [`conv_tail_cache`]: crate::terminal::conv_tail_cache
//! [`conv_tail_words`]: crate::terminal::conv_tail_words

use std::sync::Arc;
use std::time::Instant;

use axum::body::Body;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Response};
use axum::response::IntoResponse;
use axum::Extension;
use serde::{Deserialize, Serialize};

use crate::middleware::Identity;
use crate::routes::terms::{bad_request, no_store, runner_for};
use crate::state::KbHandles;
use crate::terminal::binding::is_valid_term_id;
use crate::terminal::conv_tail_cache::{
    Entry, TailAnswer, REASON_NOT_FOUND, REASON_UNAVAILABLE, REASON_UNBOUND,
    REASON_UNSUPPORTED_HARNESS,
};
use crate::terminal::conv_tail_words::Writing;
use crate::terminal::gate::gate_read;
use crate::terminal::runner_client::UnixRunner;
use crate::terminal::wire::{FsSide, FsTailData, Harness, RunnerReply, RunnerRequest};

/// What an old runner's `bad-request` message must contain (serde's
/// unknown-variant wording for the op name).
const UNKNOWN_OP_MARKER: &str = "unknown variant `fs_tail`";

/// The first backward window, doubled up to [`WINDOW_MAX_BYTES`] while the
/// capture's newest turn is not yet inside it.
const WINDOW_START_BYTES: u64 = 2 * 1024 * 1024;
const WINDOW_MAX_BYTES: u64 = 16 * 1024 * 1024;
/// A delta read per call is the runner's 512 KiB budget; catch up at most
/// this many calls per poll.
const MAX_DELTA_CALLS: u32 = 8;

/// `?after=&from=&cursor=` only: any other parameter (`?raw`, `?scrub`, ...)
/// is a 400.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TailQuery {
    /// The newest turn id the client holds from a capture.
    after: Option<String>,
    /// The `next_from` of the previous answer (advisory only).
    from: Option<u64>,
    /// The `cursor` of the previous answer: what the client already holds.
    cursor: Option<String>,
}

/// The 200 body: the composed answer plus the instant it describes and the
/// words that are in no transcript yet.
#[derive(Serialize)]
struct TailBody<'a> {
    #[serde(flatten)]
    answer: &'a TailAnswer,
    as_of_unix: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    writing: Option<Writing>,
}

/// `t-` plus 12 lowercase hex digits, the shape of every turn id.
fn is_turn_id(s: &str) -> bool {
    s.len() == 14
        && s.starts_with("t-")
        && s[2..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn respond(answer: &TailAnswer, as_of_unix: i64, writing: Option<Writing>) -> Response<Body> {
    let body = TailBody {
        answer,
        as_of_unix,
        writing,
    };
    no_store(axum::Json(body).into_response())
}

/// Note that somebody looks at `term`, and take what its session is writing.
/// A session whose transcript does not exist yet has words too: omp makes the
/// file with the first answer.
fn words_in_progress(state: &KbHandles, term: &str, answer: &TailAnswer) -> Option<Writing> {
    if !answer.available && answer.reason != Some(REASON_NOT_FOUND) {
        return None;
    }
    let sid = answer.session_id.as_deref()?;
    let now = Instant::now();
    state.terminals.words.look(term, sid, now);
    state
        .terminals
        .words
        .read(term, sid, answer.last_answer_ms, now)
}

/// `GET /api/terms/{id}/conversation/tail`.
pub async fn tail(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    query: Result<Query<TailQuery>, QueryRejection>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    if !is_valid_term_id(&id) {
        return bad_request("invalid terminal id");
    }
    let Ok(Query(TailQuery {
        after,
        from: _advisory_from,
        cursor,
    })) = query
    else {
        return bad_request("invalid query");
    };
    if let Some(a) = &after {
        if !is_turn_id(a) {
            return bad_request("after is not a turn id");
        }
    }

    let (answer, as_of) = bound_tail(&state, &id, after, cursor).await;
    let writing = words_in_progress(&state, &id, &answer);
    respond(&answer, as_of, writing)
}

/// Everything the route does after its gate and its parameter checks: the
/// tail of the terminal `id`'s VERIFIED bound session, composed after the
/// turn `after` (a stable turn id the caller already holds) and the instant it
/// describes. `cursor`, from the caller's last answer, leaves out what it still
/// holds. Never reads a session id from a caller: the binding is the live
/// registry's, nothing else. The guest tier's session read calls this too,
/// after its own gate; it adds nothing here and reads nothing else. So nothing
/// a guest may not have belongs in here: the words in progress are the
/// route's (`words_in_progress`).
pub(crate) async fn bound_tail(
    state: &Arc<KbHandles>,
    id: &str,
    after: Option<String>,
    cursor: Option<String>,
) -> (Arc<TailAnswer>, i64) {
    let now_unix = chrono::Utc::now().timestamp();
    // The VERIFIED binding only: never the cwd hint, never the client.
    let Some((row, _state, _confidence)) = state.live_registry.session_for_term(id, now_unix)
    else {
        return (
            Arc::new(TailAnswer::unavailable(REASON_UNBOUND, None)),
            now_unix,
        );
    };
    let harness = match row.harness.as_str() {
        "claude" => Harness::Claude,
        // OMPTAIL: omp's own JSONL, translated inside the cache entry.
        "omp" => Harness::Omp,
        _ => {
            return (
                Arc::new(TailAnswer::unavailable(
                    REASON_UNSUPPORTED_HARNESS,
                    Some(row.session_id),
                )),
                now_unix,
            );
        }
    };
    let omp = harness == Harness::Omp;
    let sid = row.session_id.clone();
    let cwd = row.cwd.clone().unwrap_or_default();

    let slot = state.terminals.conv_tail.slot(id);
    // Single-flight: a concurrent poll of this terminal waits here and then
    // finds the answer the first one produced.
    let mut entry = slot.lock().await;
    let now = Instant::now();
    if entry.sid() != sid || entry.idle_expired(now) || entry.is_omp() != omp {
        *entry = if omp {
            Entry::new_omp(&sid, &cwd)
        } else {
            Entry::new(&sid)
        };
    }
    entry.set_went_back(state.terminals.went_back.of(&sid));
    let mut outcome = "cached";
    let mut bytes = 0u64;
    if entry.read_due(now) {
        let runner = runner_for(state).await;
        let capture = capture_newest_turn(state, &sid).await;
        entry.set_capture_newest(capture);
        let after_eff = after
            .clone()
            .or_else(|| entry.capture_newest().map(str::to_string));
        let source = Source {
            harness,
            sid: &sid,
            cwd: &cwd,
            side: None,
        };
        let r = refresh(&runner, &mut entry, source, after_eff.as_deref()).await;
        entry.mark_read(Instant::now(), chrono::Utc::now().timestamp());
        bytes = r.bytes;
        outcome = r.outcome;
        entry.set_failure(r.failure);
    }
    // The audit line: ids and counts, never a byte of transcript.
    tracing::debug!(
        term = %id,
        bytes,
        outcome,
        "conversation tail polled"
    );
    if let Some(reason) = entry.failure() {
        return (
            Arc::new(TailAnswer::unavailable(reason, Some(sid))),
            entry.read_unix(),
        );
    }
    let after_eff = after.or_else(|| entry.capture_newest().map(str::to_string));
    let answer = entry.compose_since(after_eff.as_deref(), cursor.as_deref());
    (answer, entry.read_unix())
}

/// What one refresh did.
pub(super) struct Refreshed {
    pub(super) bytes: u64,
    pub(super) outcome: &'static str,
    pub(super) failure: Option<&'static str>,
}

/// The newest turn id of the last landed capture of `sid`, read from the
/// `/view` cache only (a hit costs nothing; a miss answers `None` and never
/// builds a view). Loopback `/view` calls cache under the empty scrub tag,
/// every other caller under `s` (secrets).
async fn capture_newest_turn(state: &Arc<KbHandles>, sid: &str) -> Option<String> {
    let (kb, artifact_id, _abs, mtime) =
        crate::routes::sessions::locate_capture(state, sid).await?;
    for tag in ["s", ""] {
        if let Some(view) = state.view_cache.get(&kb, &artifact_id, mtime, tag) {
            return view.turns.last().map(|t| t.id.clone());
        }
    }
    None
}

/// Ask the runner once. `Err` carries the closed wire reason and a fixed
/// outcome word for the audit line.
async fn call_runner(
    runner: &UnixRunner,
    req: RunnerRequest,
) -> Result<FsTailData, (&'static str, &'static str)> {
    match runner.call(&req).await {
        Ok(RunnerReply::Ok { data }) => serde_json::from_value::<FsTailData>(data)
            .map_err(|_| (REASON_UNAVAILABLE, "bad-reply")),
        Ok(RunnerReply::Err { code, message }) => {
            if code == "bad-request" && message.contains(UNKNOWN_OP_MARKER) {
                Err((REASON_UNAVAILABLE, "runner-too-old"))
            } else if code == "not-found" {
                Err((REASON_NOT_FOUND, "not-found"))
            } else {
                Err((REASON_UNAVAILABLE, "runner-refused"))
            }
        }
        Err(_) => Err((REASON_UNAVAILABLE, "runner-unreachable")),
    }
}

/// Which transcript a poll reads: the bound session, as the live row names
/// it. The runner derives the path from these three; none is a path. `side`
/// names one agent's transcript instead (AGENTS). It is always `None` in
/// [`bound_tail`], which the guest tier shares: only `agents_read` sets it, and
/// only to an agent that it has listed itself.
#[derive(Clone, Copy)]
pub(super) struct Source<'a> {
    pub(super) harness: Harness,
    pub(super) sid: &'a str,
    pub(super) cwd: &'a str,
    pub(super) side: Option<&'a FsSide>,
}

fn tail_request(
    source: Source<'_>,
    from: Option<(u64, u64)>,
    max_bytes: Option<u64>,
) -> RunnerRequest {
    RunnerRequest::FsTail {
        harness: source.harness,
        session_id: source.sid.to_string(),
        cwd: source.cwd.to_string(),
        from: from.map(|f| f.0),
        inode: from.map(|f| f.1),
        max_bytes,
        side: source.side.cloned(),
    }
}

/// Feed `lines` to the entry off the async workers (scrubbing and
/// interpreting megabytes is CPU work). `reset` first drops the old state.
async fn ingest_blocking(entry: &mut Entry, lines: String, reset: bool) {
    let mut e = std::mem::take(entry);
    let joined = tokio::task::spawn_blocking(move || {
        if reset {
            e.reset_state();
        }
        e.ingest(&lines);
        e
    })
    .await;
    // A panicked ingest drops the entry: the next poll bootstraps afresh.
    *entry = joined.unwrap_or_default();
}

/// Bring `entry` up to date with the transcript: a delta from the last
/// position when the entry is primed, else a backward-window bootstrap.
pub(super) async fn refresh(
    runner: &UnixRunner,
    entry: &mut Entry,
    source: Source<'_>,
    after: Option<&str>,
) -> Refreshed {
    let mut bytes = 0u64;
    let mut bootstrap_outcome = "bootstrap";
    if entry.is_primed() {
        let mut calls = 0;
        loop {
            calls += 1;
            let at = Some((entry.next_offset(), entry.inode()));
            let req = tail_request(source, at, None);
            let data = match call_runner(runner, req).await {
                Ok(d) => d,
                Err((reason, outcome)) => {
                    return Refreshed {
                        bytes,
                        outcome,
                        failure: Some(reason),
                    }
                }
            };
            bytes += data.lines.len() as u64;
            if data.truncated_restart {
                // The file shrank or was replaced: what we hold is stale.
                apply_window(entry, data, true).await;
                return Refreshed {
                    bytes,
                    outcome: "restart",
                    failure: None,
                };
            }
            let caught_up = data.next_offset >= data.size || data.lines.is_empty();
            apply_window(entry, data, false).await;
            if entry.take_branch_reset() {
                // OMPTAIL: the appended entries left the branch this entry
                // followed (a rewind, a fork point, a /clear), so what it
                // holds has to be judged again. Fall through to
                // ONE fresh window; the bootstrap never returns here, so a
                // transcript cannot make a poll loop.
                bootstrap_outcome = "rebranch";
                break;
            }
            if caught_up || calls >= MAX_DELTA_CALLS {
                return Refreshed {
                    bytes,
                    outcome: "delta",
                    failure: None,
                };
            }
        }
    }
    // Bootstrap: grow the backward window until it holds the capture's
    // newest turn (or starts at the top of the file, or hits the cap).
    let mut max = WINDOW_START_BYTES;
    loop {
        let req = tail_request(source, None, Some(max));
        let data = match call_runner(runner, req).await {
            Ok(d) => d,
            Err((reason, outcome)) => {
                return Refreshed {
                    bytes,
                    outcome,
                    failure: Some(reason),
                }
            }
        };
        bytes += data.lines.len() as u64;
        let from_top = data.start_offset == 0;
        apply_window(entry, data, true).await;
        // A fresh window resolves its own branch and never asks for another
        // one; the flag is cleared so it cannot leak into the next poll.
        let _ = entry.take_branch_reset();
        let joined = after.is_none_or(|a| entry.contains_stable(a));
        if joined || from_top || max >= WINDOW_MAX_BYTES {
            return Refreshed {
                bytes,
                outcome: bootstrap_outcome,
                failure: None,
            };
        }
        max = (max * 2).min(WINDOW_MAX_BYTES);
    }
}

/// Ingest one runner window/delta into the entry and record the position.
async fn apply_window(entry: &mut Entry, data: FsTailData, fresh: bool) {
    let FsTailData {
        inode,
        size,
        start_offset,
        next_offset,
        lines,
        ..
    } = data;
    ingest_blocking(entry, lines, fresh).await;
    if fresh {
        entry.set_window_start(start_offset);
    }
    entry.set_position(inode, next_offset, size);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_id_is_t_dash_twelve_lowercase_hex() {
        assert!(is_turn_id("t-0123456789ab"));
        for bad in [
            "",
            "t-",
            "t-0123456789a",
            "t-0123456789abc",
            "t-0123456789AB",
            "x-0123456789ab",
            "t-0123456789a/",
            "../../etc/passwd",
        ] {
            assert!(!is_turn_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn the_unknown_op_marker_is_serdes_wording_for_the_op() {
        let old = "bad request: unknown variant `fs_tail`, expected one of `list`, `launch`";
        assert!(old.contains(UNKNOWN_OP_MARKER));
        assert!(!"bad request: unknown variant `fs_diff`, expected".contains(UNKNOWN_OP_MARKER));
    }

    fn source(harness: Harness, sid: &'static str, cwd: &'static str) -> Source<'static> {
        Source {
            harness,
            sid,
            cwd,
            side: None,
        }
    }

    #[test]
    fn the_request_names_only_the_session_cwd_and_offsets() {
        let claude = source(Harness::Claude, "sid-1", "/w");
        let r = tail_request(claude, Some((10, 3)), None);
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["op"], "fs_tail");
        assert_eq!(v["harness"], "claude");
        assert_eq!(v["session_id"], "sid-1");
        assert_eq!(v["cwd"], "/w");
        assert_eq!(v["from"], 10);
        assert_eq!(v["inode"], 3);
        assert!(v.get("max_bytes").is_none() && v.get("side").is_none());
        let bare = source(Harness::Claude, "s", "");
        let w = serde_json::to_value(tail_request(bare, None, Some(5))).unwrap();
        assert!(w.get("from").is_none() && w.get("inode").is_none());
        assert_eq!(w["max_bytes"], 5);
    }

    #[test]
    fn an_agent_is_asked_for_beside_the_same_session() {
        let side = FsSide::Agent {
            run: Some("r1".to_string()),
            parent: None,
            id: "a1".to_string(),
        };
        let agent = Source {
            side: Some(&side),
            ..source(Harness::Claude, "sid-1", "/w")
        };
        let v = serde_json::to_value(tail_request(agent, None, Some(5))).unwrap();
        assert_eq!(v["session_id"], "sid-1");
        let want = serde_json::json!({"kind": "agent", "run": "r1", "id": "a1"});
        assert_eq!(v["side"], want);
    }

    #[test]
    fn an_omp_session_is_requested_as_omp() {
        let omp = source(Harness::Omp, "sid-2", "/w");
        let v = serde_json::to_value(tail_request(omp, None, Some(7))).unwrap();
        assert_eq!(v["op"], "fs_tail");
        assert_eq!(v["harness"], "omp");
        assert_eq!(v["session_id"], "sid-2");
        assert_eq!(v["max_bytes"], 7);
    }
}
