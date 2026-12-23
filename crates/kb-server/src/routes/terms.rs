//! SPA-only terminal REST relays (`/api/terms/*`, T11).
//!
//! Every mutation calls [`gate`](crate::terminal::gate::gate) first
//! (enabled → Origin → intent → caller class) and every GET calls
//! [`gate_read`](crate::terminal::gate::gate_read) (the one GET gate);
//! the runner is reached
//! per request over a unix socket with the per-request client in
//! [`runner_client`](crate::terminal::runner_client). kb-server holds
//! NO terminal state except the ticket table.
//!
//! Validation order in each handler: gate → `id` shape → body shape.
//! The runner failure mapping is: unreachable/timeout → 503
//! (`terminal-runner-unavailable`, the socket path NEVER leaks);
//! the runner's dash codes map as follows (pinned by
//! `runner_err_maps_every_dash_code`): `not-found`/`no-session`/
//! `no-viewer` → 404, `blocked`/`grid-owned`/`paste-only`/`busy`/
//! `busy-pty`/`too-many-viewers` → 409 (with the reply's message),
//! `multi-line-refused`/`not-a-file` → 422, `outside-root` → 403,
//! `invalid-id`/`invalid-harness`/
//! `bad-request`/`bad-viewer`/`bad-input`/`bad-key`/`bad-text`/
//! `bad-size` → 400, `too-large` → 413, `bad-image` → 415, `tap-timeout`/`tmux-version`
//! → 503, `tmux-failed`/`internal`/anything else → 502. A host-side failure
//! (`io`, `tap-timeout`, `tmux-*`, `internal`, an unknown code) and any
//! message that names an absolute path reach the browser as fixed words; the
//! runner's own text goes to the log ([`public_detail`]).

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use crate::middleware::Identity;
use crate::state::KbHandles;
use crate::terminal::gate::{
    gate, gate_read, Problem, ERR_TERMINAL_BAD_REPLY, ERR_TERMINAL_BAD_REQUEST,
    ERR_TERMINAL_CONFLICT, ERR_TERMINAL_NOT_FOUND, ERR_TERMINAL_PAYLOAD_TOO_LARGE,
    ERR_TERMINAL_REFUSED, ERR_TERMINAL_RUNNER_UNAVAILABLE, ERR_TERMINAL_TICKET_FULL,
    ERR_TERMINAL_TICKET_UNAVAILABLE,
};
use crate::terminal::keys_allow::{
    is_named_key, is_valid_viewer_id, ERR_TERMINAL_BAD_KEY, MAX_KEYS_PER_REQUEST,
};
use crate::terminal::launch_guard::{
    at_cap, audit_fields, cap_facts, cap_refusal, count_live, emit_audit, renderer_unsupported,
    Outcome,
};
use crate::terminal::runner_client::{RunnerError, UnixRunner};
use crate::terminal::wire::{ExistsData, Harness, Renderer, RunnerReply, RunnerRequest};
use axum::Extension;

use kb_core::sessions::live::LiveState;
use kb_core::terminal_pause::wire::{TermEnded, TermMemoryFacts, TermPausing};

// R6: ONE kb-side term-id grammar (`^[a-z0-9]{1,32}$`), the validator in
// `binding.rs`. Only the runner mints/validates 8..=12; an id inside this
// grammar that the runner does not know comes back as a mapped 4xx
// (`invalid-id` 400 / `not-found` 404), never a 502.
use crate::terminal::binding::{is_valid_term_id, pick_session_hint, HintCandidate};

/// CONVBIND — rows read per kb by the hint's capture scan (the same bound
/// live-status Tier-0 uses).
// Mirrors sessions.rs's private TIER0_SCAN_LIMIT (not this unit's file); a
// per-daemon memo of the scan is a tracked follow-up.
const HINT_SCAN_LIMIT: u32 = 500;

/// The maximum request body the relay parses before a 413.
const MAX_BODY_BYTES: usize = 256 * 1024;

/// The maximum decoded `paste.text` (a terminal injection beyond this is
/// refused, never truncated).
const MAX_PASTE_TEXT_BYTES: usize = 32 * 1024;

pub(crate) fn no_store(mut resp: Response<Body>) -> Response<Body> {
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    resp
}

pub(crate) fn bad_request(detail: impl Into<String>) -> Response<Body> {
    no_store(Problem::response(
        ERR_TERMINAL_BAD_REQUEST,
        StatusCode::BAD_REQUEST,
        "Bad Request",
        detail.into(),
    ))
}

pub(crate) fn payload_too_large(detail: impl Into<String>) -> Response<Body> {
    no_store(Problem::response(
        ERR_TERMINAL_PAYLOAD_TOO_LARGE,
        StatusCode::PAYLOAD_TOO_LARGE,
        "Payload Too Large",
        detail.into(),
    ))
}

fn not_found(detail: impl Into<String>) -> Response<Body> {
    no_store(Problem::response(
        ERR_TERMINAL_NOT_FOUND,
        StatusCode::NOT_FOUND,
        "Not Found",
        detail.into(),
    ))
}

// The `{"terms": ...}` list envelope (typed, no `json!`).
//
// One runner `list` item as a compile-checked struct, and the SPA's generated
// row type (`TermItem.ts`). EVERY fact the runner reports is named here and
// typed as the runner sends it: a stale holder (socket on disk, nothing
// answering) arrives as `{id, stale: true}` with every fact an explicit
// `null`, so each runner fact is an `Option`. `harness` and `renderer` stay
// plain strings on this path (not the closed `Harness`/`Renderer` enums): a
// newer runner may report a value this daemon does not know yet, and a row
// that fails to deserialize is dropped (see `parse_term_items_counted`), so a
// closed enum here would make that terminal vanish from the list. Fields
// this struct does not name still pass through `extra`, which is not part
// of the generated type. The enrichment fields (`session_id`, `state`,
// `blocked`, `session_hint`) are real fields, never `obj.insert` on an opaque
// value, and always serialize (`None` as `null`, `blocked` as `bool`).
// (Plain comments, not doc comments: ts-rs would copy a doc comment into the
// generated TS file.)
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct TermItem {
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) harness: Option<String>,
    #[serde(default)]
    pub(crate) cwd: Option<String>,
    #[serde(default)]
    pub(crate) started_unix: Option<i64>,
    #[serde(default)]
    pub(crate) resume_sid: Option<String>,
    #[serde(default)]
    pub(crate) pane_pid: Option<i64>,
    #[serde(default)]
    pub(crate) cols: Option<i64>,
    #[serde(default)]
    pub(crate) rows: Option<i64>,
    #[serde(default)]
    pub(crate) bracket_paste_flag: bool,
    #[serde(default)]
    pub(crate) pane_dead: bool,
    #[serde(default)]
    pub(crate) exit_code: Option<i64>,
    #[serde(default)]
    pub(crate) grid_owner: Option<String>,
    #[serde(default)]
    pub(crate) conf_version: i64,
    #[serde(default)]
    pub(crate) anchor_pid: Option<i64>,
    #[serde(default)]
    pub(crate) stale: bool,
    // FSR2 — present (as "fullscreen") only for a full-screen Claude terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub(crate) renderer: Option<String>,
    #[serde(default)]
    pub(crate) session_id: Option<String>,
    #[serde(default)]
    pub(crate) state: Option<LiveState>,
    #[serde(default)]
    pub(crate) blocked: bool,
    // CONVBIND — a derived folder-match guess on an UNBOUND row; always
    // serialized (`null` when absent), computed per request, never stored,
    // never read by any gate.
    #[serde(default)]
    pub(crate) session_hint: Option<SessionHint>,
    // BPH-S2 — the pause facts, typed and named so they never ride `extra`.
    // `keep_running` always serializes; the rest are absent when not
    // applicable. They are filled by the daemon's merge (the ledger plus the
    // runner's row), never taken from the runner's own keys of the same name
    // (a runner shape that does not parse as these reads as absent).
    #[serde(default)]
    pub(crate) keep_running: bool,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub(crate) ended: Option<TermEnded>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub(crate) pausing: Option<TermPausing>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub(crate) memory: Option<TermMemoryFacts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub(crate) unresponsive: Option<bool>,
    // A newer runner's fields stay additive-readable on the wire but are
    // not part of the generated type.
    #[serde(flatten)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub(crate) extra: serde_json::Map<String, serde_json::Value>,
}

// A fact this daemon types itself: whatever the wire carries under its name
// that does not parse as the typed shape reads as absent, never as a dropped
// row (the runner uses the same names for its own, differently shaped, facts).
fn lenient<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let v = Option::<serde_json::Value>::deserialize(d)?;
    Ok(v.and_then(|v| serde_json::from_value(v).ok()))
}

// CONVBIND — the label on a guessed session link.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum HintVia {
    Cwd,
}

// CONVBIND — `{session_id, via:"cwd"}`: unverified, derived, not persisted.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SessionHint {
    session_id: String,
    via: HintVia,
}

/// Parse a runner `list` reply `data` into typed items, tolerating the bare
/// array and the `{"terms": array}` envelope. `None` means the shape is
/// neither (malformed): the caller must not replace the directory nor
/// enrich. A valid array — including an empty one — is `Some`; a record
/// that does not parse (no `id`, a fact of the wrong type) is dropped but
/// its siblings are kept. The second value counts those dropped records, so
/// a caller can say that rows went missing instead of dropping them silently.
pub(crate) fn parse_term_items_counted(data: &serde_json::Value) -> Option<(Vec<TermItem>, usize)> {
    fn from_values(items: &[serde_json::Value]) -> (Vec<TermItem>, usize) {
        let parsed: Vec<TermItem> = items
            .iter()
            .filter_map(|item| serde_json::from_value(item.clone()).ok())
            .collect();
        let dropped = items.len() - parsed.len();
        (parsed, dropped)
    }
    if let Some(items) = data.as_array() {
        return Some(from_values(items));
    }
    if let Some(items) = data.get("terms").and_then(|v| v.as_array()) {
        return Some(from_values(items));
    }
    None
}

/// [`parse_term_items_counted`] without the dropped count, for the callers
/// that only need the rows.
pub(crate) fn parse_term_items(data: &serde_json::Value) -> Option<Vec<TermItem>> {
    parse_term_items_counted(data).map(|(items, _)| items)
}

/// Serialize typed items back into the envelope shape `data` had (bare
/// array or `{"terms": array}`), so a forward-compatible runner keeps its
/// own envelope while the items are the typed structs.
fn serialize_items(items: &[TermItem], envelope: &serde_json::Value) -> serde_json::Value {
    let array = serde_json::to_value(items).unwrap_or(serde_json::Value::Array(Vec::new()));
    if envelope.is_array() {
        array
    } else {
        serde_json::json!({"terms": array})
    }
}
#[derive(Debug, Serialize)]
struct TermsList {
    // The rows (`TermItem`, see its comment), in the runner's own envelope
    // shape; a malformed runner reply is relayed verbatim, which is why this
    // stays an untyped value (counted by the wire ratchet).
    terms: serde_json::Value,
    // How many runner rows did not parse and were left out. Absent when none
    // were; the SPA says so instead of showing a shorter list silently.
    #[serde(skip_serializing_if = "Option::is_none")]
    dropped_rows: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_terms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    live_count: Option<u64>,
    /// FSR2: the launch renderers the runner's `ping` reports (the Claude
    /// full-screen capability). Absent when the runner predates the option
    /// or the probe failed; the SPA then hides the choice.
    #[serde(skip_serializing_if = "Option::is_none")]
    launch_renderers: Option<Vec<String>>,
}

/// FSR2: the launch renderers a runner supports, from its `ping` reply.
/// `None` for an older runner (no field) and for any failure: the probe
/// never fails the list, it only withholds the capability.
async fn runner_launch_renderers(state: &Arc<KbHandles>) -> Option<Vec<String>> {
    match call(state, &RunnerRequest::Ping {}).await {
        Ok(RunnerReply::Ok { data }) => {
            let names = data.get("launch_renderers")?.as_array()?;
            Some(
                names
                    .iter()
                    .filter_map(|v| v.as_str())
                    .filter(|n| Renderer::parse(n).is_some())
                    .map(str::to_string)
                    .collect(),
            )
        }
        _ => None,
    }
}

/// Map one runner reply into an HTTP response. `List` wraps `data` as
/// `{"terms": data}`; everything else relays `data` verbatim as the
/// payload.
fn relay(reply: RunnerReply) -> Response<Body> {
    match reply {
        RunnerReply::Ok { data } => no_store(axum::Json(data).into_response()),
        RunnerReply::Err { code, message } => runner_err(&code, &message),
    }
}

/// The runner error-code → HTTP status mapping. The runner emits DASH
/// codes (`RunnerError::code()`); matching underscore forms here would
/// make every failure a 502. Every code the runner can emit is pinned
/// by `runner_err_maps_every_dash_code`.
/// The status, problem `type` and detail a runner error code maps to.
fn runner_err_parts(code: &str, message: &str) -> (StatusCode, &'static str, String) {
    let (status, urn) = match code {
        "invalid-id" | "invalid-harness" | "bad-request" | "bad-viewer" | "bad-input"
        | "bad-key" | "bad-text" | "bad-size" => {
            (StatusCode::BAD_REQUEST, ERR_TERMINAL_BAD_REQUEST)
        }
        "not-found" | "no-session" | "no-viewer" => (StatusCode::NOT_FOUND, ERR_TERMINAL_NOT_FOUND),
        "too-large" => (
            StatusCode::PAYLOAD_TOO_LARGE,
            ERR_TERMINAL_PAYLOAD_TOO_LARGE,
        ),
        // T18: an upload whose bytes are not an allowed picture type.
        "bad-image" => (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            crate::terminal::media::ERR_UNSUPPORTED_MEDIA,
        ),
        "blocked" | "grid-owned" | "paste-only" | "busy" | "busy-pty" | "too-many-viewers" => {
            (StatusCode::CONFLICT, ERR_TERMINAL_CONFLICT)
        }
        "multi-line-refused" => (StatusCode::UNPROCESSABLE_ENTITY, ERR_TERMINAL_REFUSED),
        // FXLS: a file read or listing that names something that is not a
        // regular file / directory, or a place outside the working area.
        "not-a-file" => (
            StatusCode::UNPROCESSABLE_ENTITY,
            crate::terminal::files_read::ERR_TERMINAL_NOT_A_FILE,
        ),
        "outside-root" => (
            StatusCode::FORBIDDEN,
            crate::terminal::files_read::ERR_TERMINAL_OUTSIDE_ROOT,
        ),
        // BROWSEROOT: a `browse:<n>` root the request did not carry, and a
        // path on the hard deny list.
        "unknown-root" => (
            StatusCode::NOT_FOUND,
            crate::terminal::files_read::ERR_TERMINAL_UNKNOWN_ROOT,
        ),
        "denied" => (
            StatusCode::FORBIDDEN,
            crate::terminal::files_read::ERR_TERMINAL_DENIED,
        ),
        "tap-timeout" | "tmux-version" => (
            StatusCode::SERVICE_UNAVAILABLE,
            ERR_TERMINAL_RUNNER_UNAVAILABLE,
        ),
        _ => (StatusCode::BAD_GATEWAY, ERR_TERMINAL_BAD_REPLY),
    };
    let detail = if message.trim().is_empty() {
        format!("terminal runner reports `{code}`")
    } else {
        public_detail(code, message)
    };
    (status, urn, detail)
}

/// The words a browser sees for a runner `message`. A refusal of what the
/// caller sent keeps the runner's own text (it says what to change), and so
/// does `bad-reply`, which this relay composes itself. A failure on the
/// host's side carries raw tmux, system and path text, so it becomes one
/// fixed sentence; so does any message that names an absolute path, whatever
/// its code. The original goes to the server log.
pub(crate) fn public_detail(code: &str, message: &str) -> String {
    let fixed = match code {
        "tap-timeout" => "the terminal did not get ready in time; the server log has the reason",
        "tmux-version" => "the terminal runner has the wrong tmux version; see the server log",
        "io" => "the terminal runner could not read or write that; the server log has the reason",
        "invalid-id" | "invalid-harness" | "bad-request" | "bad-viewer" | "bad-input"
        | "bad-key" | "bad-text" | "bad-size" | "not-found" | "no-session" | "no-viewer"
        | "too-large" | "bad-image" | "blocked" | "grid-owned" | "paste-only" | "busy"
        | "busy-pty" | "too-many-viewers" | "multi-line-refused" | "not-a-file"
        | "outside-root" | "unknown-root" | "denied" | "bad-reply" => {
            if !names_a_path(message) {
                return message.to_string();
            }
            match code {
                "not-found" | "no-session" => "the terminal runner no longer has that terminal",
                _ => "the terminal runner refused the request; the server log has the reason",
            }
        }
        _ => "the terminal runner could not do that; the server log has the reason",
    };
    let logged: String = message.chars().take(RUNNER_LOG_CHARS).collect();
    tracing::warn!(code = %code, message = ?logged, "terminal runner error");
    fixed.to_string()
}

/// How much of a runner message one log line carries.
const RUNNER_LOG_CHARS: usize = 512;

/// True when `message` names an absolute path: a `/` that starts a word (the
/// `/` in `PNG/JPEG` and the quoted lone `` `/` `` do not) and has a name
/// after it.
fn names_a_path(message: &str) -> bool {
    let mut before = ' ';
    let mut chars = message.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '/'
            && !before.is_alphanumeric()
            && chars
                .peek()
                .is_some_and(|n| n.is_alphanumeric() || matches!(n, '.' | '_' | '~'))
        {
            return true;
        }
        before = c;
    }
    false
}

pub(crate) fn runner_err(code: &str, message: &str) -> Response<Body> {
    let (status, urn, detail) = runner_err_parts(code, message);
    no_store(Problem::response(
        urn,
        status,
        status.canonical_reason().unwrap_or("Error"),
        detail,
    ))
}

pub(crate) fn runner_down() -> Response<Body> {
    no_store(Problem::response(
        ERR_TERMINAL_RUNNER_UNAVAILABLE,
        StatusCode::SERVICE_UNAVAILABLE,
        "Service Unavailable",
        "terminal runner unavailable".to_string(),
    ))
}

/// The runner answered with something unreadable (oversize or
/// unparseable): a bad-gateway shape (502), not "unavailable" — the
/// runner was reachable and spoke nonsense.
pub(crate) fn runner_bad_reply() -> Response<Body> {
    no_store(Problem::response(
        ERR_TERMINAL_BAD_REPLY,
        StatusCode::BAD_GATEWAY,
        "Bad Gateway",
        "terminal runner returned an unreadable reply".to_string(),
    ))
}

/// Build the per-request runner client from the CURRENT config
/// (invariant #13: a config edit restarts in-process; building it here
/// means the very next request uses the new socket/timeout).
pub(crate) async fn runner_for(state: &Arc<KbHandles>) -> UnixRunner {
    let cfg = state.config.read().await;
    let terminal = &cfg.terminal;
    UnixRunner::new(
        terminal.resolved_runner_socket(),
        Duration::from_secs(terminal.runner_timeout_secs()),
    )
}

async fn call(state: &Arc<KbHandles>, req: &RunnerRequest) -> Result<RunnerReply, Response<Body>> {
    let runner = runner_for(state).await;
    match runner.call(req).await {
        Ok(reply) => Ok(reply),
        Err(RunnerError::Unavailable | RunnerError::Timeout) => Err(runner_down()),
        Err(RunnerError::TooLarge | RunnerError::BadReply) => Err(runner_bad_reply()),
    }
}

/// The relay's single hidden-client viewer identity. The runner
/// requires a registered viewer for paste/enter/keys, and nothing else
/// opens one over HTTP, so every input handler opens `spa` first.
/// The runner's `viewer_open` is idempotent, so re-opening on every
/// call is safe, and one that is already open costs the runner no tmux
/// process; the `viewer-close` route closes it explicitly and a
/// successful `kill` closes it best-effort (the kill path closes
/// viewers server-side anyway).
const SPA_VIEWER: &str = "spa";

/// Open (idempotently) the relay's hidden client for `id`. The daemon
/// keeps no record of it being open: only the runner knows whether its
/// client is still attached. Best-effort
/// by design: it must never fail an input call with a viewer-open
/// error of its own — if the open fails (e.g. no session), the input
/// call's own error is the honest one to surface.
async fn ensure_spa_viewer(state: &Arc<KbHandles>, id: &str) {
    let _ = call(
        state,
        &RunnerRequest::ViewerOpen {
            id: id.to_string(),
            viewer: SPA_VIEWER.to_string(),
        },
    )
    .await;
}

/// T18 — the optional drive `viewer` of a request body, validated against
/// the tap's viewer-id grammar. `Ok(None)` = absent. A bad id is a 400
/// before any runner call: a client string never reaches the runner
/// unchecked, and it is never persisted (LF-7).
fn drive_viewer(viewer: Option<&str>) -> Result<Option<String>, BadViewer> {
    match viewer {
        None => Ok(None),
        Some(v) if is_valid_viewer_id(v) => Ok(Some(v.to_string())),
        Some(_) => Err(BadViewer),
    }
}

/// A drive `viewer` outside the tap's id grammar (the caller answers 400).
struct BadViewer;

/// T18 — after a drive call SUCCEEDED, tell the tap which device typed.
/// The phone's composer, key bar and choice bar travel over REST, not the
/// WebSocket, so this is the only way the tap learns that the viewer typed
/// (an OSC 52 clipboard write is released only to a viewer that typed in
/// the last 10 s). Best-effort by design: the input already happened, so a
/// failed notification must never turn it into an error. A refused call
/// never reaches here, so a failed paste is not "typing".
async fn notify_typed(state: &Arc<KbHandles>, id: &str, viewer: Option<&str>, reply: &RunnerReply) {
    let Some(viewer) = viewer else { return };
    if !matches!(reply, RunnerReply::Ok { .. }) {
        return;
    }
    if let Err(resp) = call(
        state,
        &RunnerRequest::Typed {
            id: id.to_string(),
            viewer: viewer.to_string(),
        },
    )
    .await
    {
        tracing::debug!(status = %resp.status(), "typed notification not delivered");
    }
}

/// DRAFTQ: the human composer's paste, Enter and keys are operator input
/// (the daemon's own dispatch never goes through these routes).
fn stamp_operator_input(state: &Arc<KbHandles>, id: &str) {
    state
        .terminals
        .operator_input
        .stamp(id, chrono::Utc::now().timestamp());
}

/// DRAFTQ: the ONE call for the composer's paste, Enter and keys: the
/// runner call, then the operator-input stamp on success. The three
/// handlers share it so none can drop the stamp on its own.
async fn call_operator_input(
    state: &Arc<KbHandles>,
    id: &str,
    req: &RunnerRequest,
) -> Result<RunnerReply, Response<Body>> {
    let reply = call(state, req).await?;
    stamp_operator_input(state, id);
    Ok(reply)
}

/// Does `data` (a `RunnerReply::Ok.data` for `list`) contain `id`?
fn list_contains(data: &serde_json::Value, id: &str) -> bool {
    if let Some(items) = data.as_array() {
        return items
            .iter()
            .any(|item| item.get("id").and_then(|v| v.as_str()) == Some(id));
    }
    if let Some(map) = data.as_object() {
        return map
            .get("terms")
            .and_then(|v| v.as_array())
            .is_some_and(|items| {
                items
                    .iter()
                    .any(|item| item.get("id").and_then(|v| v.as_str()) == Some(id))
            });
    }
    false
}

fn check_id(id: &str) -> bool {
    is_valid_term_id(id)
}

/// T13 — the `(id, pane_pid)` pairs of a runner `list` reply `data`.
/// `None` = malformed shape: the old directory is kept untouched by the
/// caller's success-only `replace`. A valid empty array is `Some(vec![])`
/// and a replace with it is correct (the runner really has no terms).
fn items_of(data: &serde_json::Value) -> Option<Vec<(String, i64)>> {
    parse_term_items(data).map(|items| {
        items
            .into_iter()
            .filter_map(|item| Some((item.id, item.pane_pid?)))
            .collect()
    })
}

/// T13 — a successful `list` refreshes the term directory deterministically,
/// but only when the reply's shape parses; a malformed `Ok` must never wipe
/// the directory (keep the old map).
fn refresh_directory(state: &KbHandles, data: &serde_json::Value, now_unix: i64) {
    if let Some(items) = items_of(data) {
        state.terminals.term_dir.replace(items, now_unix);
    }
}

/// T13 — additively enrich each typed list item in place with `session_id`,
/// `state` and `blocked` from the live registry, on the typed fields (never
/// an opaque `obj.insert`). `bound: None` means "state unknown".
fn enrich_terms(state: &KbHandles, items: &mut [TermItem], now_unix: i64) {
    for item in items.iter_mut() {
        let gate = state.live_registry.term_gate(&item.id, now_unix);
        item.session_id = gate.bound;
        item.state = gate.state;
        item.blocked = gate.blocked;
        // The hint is never carried over from the runner's reply.
        item.session_hint = None;
    }
}

/// CONVBIND — the unbound rows that may get a hint: `(index, id, harness,
/// cwd, started_unix)`. A verified binding, a dead pane, a stale row or a row
/// without a harness/cwd never qualifies.
fn hint_wanted(items: &[TermItem]) -> Vec<(usize, String, String, String, Option<i64>)> {
    items
        .iter()
        .enumerate()
        .filter(|(_, i)| i.session_id.is_none())
        .filter(|(_, i)| !i.pane_dead)
        .filter(|(_, i)| !i.stale)
        .filter_map(|(n, i)| {
            let harness = i.harness.clone()?;
            let cwd = i.cwd.clone()?;
            Some((n, i.id.clone(), harness, cwd, i.started_unix))
        })
        .collect()
}

/// CONVBIND — the live registry's rows as hint candidates (a registry row
/// wins over a capture of the same session; an ended row stays in the list
/// as excluded so its capture cannot resurrect it).
fn registry_hint_candidates(state: &KbHandles, now_unix: i64) -> Vec<(HintCandidate, bool)> {
    state
        .live_registry
        .snapshot(now_unix)
        .into_iter()
        .map(|(r, _, _)| {
            let ended = r.holder == kb_core::sessions::live::Holder::Ended;
            let verified = r.term_bound_unix.is_some();
            (
                HintCandidate {
                    session_id: r.session_id,
                    harness: r.harness,
                    cwd: r.cwd,
                    last_activity_unix: r.last_activity_unix,
                    is_subagent_child: false,
                    bound_term: r.term.filter(|_| verified),
                },
                ended,
            )
        })
        .collect()
}

/// CONVBIND — fill `session_hint` on unbound rows from the live registry
/// plus recent captures (the live-status Tier-0 source, so a restarted
/// daemon with an empty registry still guesses). No registry guard is held
/// across an await (#15); the capture scan fans out through `buffered_join`
/// (#28) and only runs when at least one row qualifies.
async fn attach_session_hints(state: &KbHandles, items: &mut [TermItem], now_unix: i64) {
    let wanted = hint_wanted(items);
    if wanted.is_empty() {
        return;
    }
    let registry = registry_hint_candidates(state, now_unix);
    let known: std::collections::HashSet<String> =
        registry.iter().map(|(c, _)| c.session_id.clone()).collect();
    let mut candidates: Vec<HintCandidate> = registry
        .into_iter()
        .filter(|(_, ended)| !ended)
        .map(|(c, _)| c)
        .collect();

    let known = &known;
    let mut futs: Vec<super::CorpusFut<'_, Vec<HintCandidate>>> = Vec::new();
    for (kb_name, ctx) in state.kbs.iter() {
        futs.push(Box::pin(async move {
            let list = match ctx
                .storage
                .sessions_list(
                    HINT_SCAN_LIMIT,
                    None,
                    None,
                    None,
                    None,
                    kb_core::sessions::ProjectFilter::default(),
                    Vec::new(),
                    Vec::new(),
                )
                .await
            {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!(kb = %kb_name, error = %e, "sessions_list failed in terms session-hint scan");
                    return Vec::new();
                }
            };
            super::sessions::group_tier0_rows(list)
                .into_iter()
                .filter(|row| !known.contains(&row.session_id))
                .filter_map(|row| {
                    let last = row.started_at.max(row.ended_at);
                    if now_unix - last > kb_core::sessions::ACTIVE_WINDOW_SECS {
                        return None;
                    }
                    let is_subagent_child = row
                        .root_session_id
                        .as_deref()
                        .is_some_and(|root| root != row.session_id);
                    Some(HintCandidate {
                        session_id: row.session_id,
                        harness: row.harness,
                        cwd: row.cwd,
                        last_activity_unix: last,
                        is_subagent_child,
                        bound_term: None,
                    })
                })
                .collect()
        }));
    }
    for part in super::buffered_join(futs, state.fanout_cap).await {
        candidates.extend(part);
    }

    for (n, id, harness, cwd, started) in wanted {
        items[n].session_hint =
            pick_session_hint(&id, &harness, &cwd, started, &candidates).map(|session_id| {
                SessionHint {
                    session_id,
                    via: HintVia::Cwd,
                }
            });
    }
}

/// A `resume_sid`/`cwd` value: non-empty, ≤ 512 bytes, no NUL/control.
pub(crate) fn free_text(value: &str) -> bool {
    !value.is_empty() && value.len() <= 512 && !value.chars().any(|c| c.is_control() || c == '\0')
}

/// A `handoff_from` value: non-empty, ≤ 128 bytes, first char ASCII
/// alphanumeric, the rest alphanumeric or `.` `_` `:` `-` (a plain
/// token; the runner and the plan re-validate it).
pub(crate) fn plain_token(value: &str) -> bool {
    let mut chars = value.chars();
    value.len() <= 128
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-'))
}

// ---------------------------------------------------------------- list

pub async fn list(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: axum::http::HeaderMap,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    match call(&state, &RunnerRequest::List {}).await {
        Err(e) => e,
        Ok(RunnerReply::Ok { mut data }) => {
            let now_unix = chrono::Utc::now().timestamp();
            // BPH-S2: the runner's own `ended`/`memory`/`unresponsive` keys
            // come off the rows first; the daemon's typed facts of the same
            // names are merged back below from the ledger plus these.
            let row_facts = crate::terminal::pause::split_pause_facts(&mut data);
            // Typed boundary: a parseable list refreshes the directory and
            // is enriched on its typed fields; a malformed one relays
            // verbatim — never a directory wipe, never an enrichment pass.
            let cap = state.config.read().await.terminal.max_terms();
            let mut facts: Option<(u64, u64)> = None;
            let mut dropped_rows: Option<u64> = None;
            let terms = match parse_term_items_counted(&data) {
                Some((mut items, dropped)) => {
                    if dropped > 0 {
                        tracing::warn!(dropped, "runner list rows did not parse and were left out");
                        dropped_rows = Some(dropped as u64);
                    }
                    facts = Some(cap_facts(&items, cap));
                    refresh_directory(&state, &data, now_unix);
                    enrich_terms(&state, &mut items, now_unix);
                    attach_session_hints(&state, &mut items, now_unix).await;
                    // The ledger opens lazily (the tick usually has); a list
                    // read must not depend on that for the reload requirement.
                    let _ = crate::terminal::pause::ledger(&state).await;
                    let items = crate::terminal::pause_rows::merge_for_list(
                        &state, items, &row_facts, now_unix,
                    );
                    serialize_items(&items, &data)
                }
                None => data,
            };
            let launch_renderers = runner_launch_renderers(&state).await;
            no_store(
                axum::Json(TermsList {
                    terms,
                    dropped_rows,
                    max_terms: facts.map(|(_, c)| c),
                    live_count: facts.map(|(l, _)| l),
                    launch_renderers,
                })
                .into_response(),
            )
        }
        Ok(RunnerReply::Err { code, message }) => runner_err(&code, &message),
    }
}

// ---------------------------------------------------------------- launch

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LaunchBody {
    harness: String,
    resume_sid: Option<String>,
    handoff_from: Option<String>,
    cwd: Option<String>,
    cols: Option<u16>,
    rows: Option<u16>,
    /// FSR2: `"classic"` (the default) or `"fullscreen"`, Claude only.
    /// Parsed against the closed set below; never echoed back.
    renderer: Option<String>,
}

fn parse_harness(name: &str) -> Option<Harness> {
    Harness::ALL.iter().copied().find(|h| h.as_str() == name)
}

pub async fn launch(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> Response<Body> {
    // The gate first and unchanged: a gate refusal logs no launch audit
    // line and never reaches the lock or the runner.
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    // From here every exit path writes exactly one audit line.
    let mut facts = LaunchFacts::default();
    let (resp, outcome) = launch_admitted(&state, &body, &mut facts).await;
    emit_audit(&audit_fields(
        facts.harness,
        facts.cwd.as_deref(),
        facts.resume_sid.as_deref(),
        &identity.user,
        outcome,
    ));
    resp
}

/// What the audit line may know about a launch request (reduced further by
/// `audit_fields`). Prompt/handoff text is deliberately not recorded here.
#[derive(Default)]
struct LaunchFacts {
    harness: Option<&'static str>,
    cwd: Option<String>,
    resume_sid: Option<String>,
}

async fn launch_admitted(
    state: &Arc<KbHandles>,
    body: &axum::body::Bytes,
    facts: &mut LaunchFacts,
) -> (Response<Body>, Outcome) {
    let bad = |resp: Response<Body>| (resp, Outcome::BadRequest);
    if body.len() > MAX_BODY_BYTES {
        return bad(payload_too_large("request body over 256 KiB"));
    }
    let parsed: LaunchBody = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => return bad(bad_request("malformed launch body")),
    };
    facts.cwd = parsed.cwd.clone();
    facts.resume_sid = parsed.resume_sid.clone();
    let harness = match parse_harness(&parsed.harness) {
        Some(h) => h,
        None => return bad(bad_request("unknown harness")),
    };
    facts.harness = Some(harness.as_str());
    if let Some(sid) = &parsed.resume_sid {
        if !free_text(sid) {
            return bad(bad_request("invalid resume_sid"));
        }
    }
    if let Some(cwd) = &parsed.cwd {
        if !free_text(cwd) || !std::path::Path::new(cwd).is_absolute() {
            return bad(bad_request("cwd must be an absolute path"));
        }
    }
    if let Some(sid) = &parsed.handoff_from {
        if !plain_token(sid) {
            return bad(bad_request("invalid handoff_from"));
        }
        if !matches!(harness, Harness::Claude | Harness::Omp) {
            return bad(bad_request("handoff targets claude or omp"));
        }
        if parsed.resume_sid.is_some() {
            return bad(bad_request("handoff_from excludes resume_sid"));
        }
        if parsed.cwd.is_none() {
            return bad(bad_request("handoff_from requires an absolute cwd"));
        }
    }
    // FSR2: the renderer is a closed enum (`classic` | `fullscreen`), Claude
    // only, never with a handoff (which always stays classic). `classic` is
    // forwarded as ABSENT so an older runner keeps working.
    let renderer_fwd = match parsed.renderer.as_deref() {
        None => None,
        Some(name) => {
            let Some(renderer) = Renderer::parse(name) else {
                return bad(bad_request("unknown renderer"));
            };
            if harness != Harness::Claude {
                return bad(bad_request("renderer requires harness claude"));
            }
            if parsed.handoff_from.is_some() {
                return bad(bad_request("renderer excludes handoff_from"));
            }
            Some(renderer).filter(|r| *r == Renderer::Fullscreen)
        }
    };
    // HUBGUARD: `max_terms = 0` refuses every launch before the lock or the
    // runner is touched.
    let cap = state.config.read().await.terminal.max_terms();
    if cap == 0 {
        return (cap_refusal(0, 0), Outcome::RefusedCap);
    }
    // `cols`/`rows` pass through as `None` when the client omits them,
    // so the runner's own defaults (120x40) apply — the relay must not
    // fabricate its own size. `cwd` defaults to `/` (the runner
    // requires a value); T10 owns the launch profiles (argv/env) and
    // may ignore them.
    let req = RunnerRequest::Launch {
        harness,
        argv: None,
        resume_sid: parsed.resume_sid.clone(),
        handoff_from: parsed.handoff_from.clone(),
        renderer: renderer_fwd,
        id: None,
        cwd: parsed.cwd.clone().unwrap_or_else(|| "/".to_string()),
        cols: parsed.cols,
        rows: parsed.rows,
        env: None,
        exit_keys: None,
    };
    // HUBGUARD: list -> count -> launch under ONE async lock, dropped before
    // the event and the response. A runner problem on the pre-check fails
    // closed: the launch is never attempted.
    let launched = {
        let _guard = state.terminals.launch_lock.lock().await;
        let live = match call(state, &RunnerRequest::List {}).await {
            Err(e) => return (e, Outcome::RunnerError),
            Ok(RunnerReply::Err { code, message }) => {
                return (runner_err(&code, &message), Outcome::RunnerError)
            }
            Ok(RunnerReply::Ok { data }) => match parse_term_items(&data) {
                Some(items) => count_live(&items),
                None => return (runner_bad_reply(), Outcome::RunnerError),
            },
        };
        if at_cap(live, cap) {
            return (cap_refusal(live, cap), Outcome::RefusedCap);
        }
        call(state, &req).await
    };
    match launched {
        Err(e) => (e, Outcome::RunnerError),
        Ok(RunnerReply::Ok { data }) => {
            // T12: the runner confirmed the launch — the SPA's
            // `term.created`. The id is the runner's; cols/rows prefer
            // the runner's confirm values, then the launch body, then
            // the runner-shaped defaults (the event must not state
            // dimensions the runner never used). A confirm without
            // an id cannot be emitted as `created` (there is no id
            // to key it on): the reply is malformed, so the launch
            // fails 502 instead of silently skipping the event.
            let new_id = data
                .get("id")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or_default();
            if new_id.is_empty() {
                return (
                    runner_err("bad-reply", "runner launch confirm has no id"),
                    Outcome::RunnerError,
                );
            }
            // Last resort: the runner's own built-in default (120x40),
            // reached only when a confirm omits its dims and the body
            // sent none (the relay never fabricates its own size).
            let dim = |key: &str, fallback: Option<u16>, default: u16| -> u16 {
                data.get(key)
                    .and_then(|v| v.as_u64())
                    .and_then(|v| u16::try_from(v).ok())
                    .or(fallback)
                    .unwrap_or(default)
            };
            crate::terminal::events::emit_created(
                state,
                &new_id,
                &parsed.harness,
                dim("cols", parsed.cols, 120),
                dim("rows", parsed.rows, 40),
            );
            (
                no_store((StatusCode::CREATED, axum::Json(data)).into_response()),
                Outcome::Accepted,
            )
        }
        Ok(RunnerReply::Err { code, message }) => {
            // An older runner rejects the unknown `renderer` field at parse
            // time (`deny_unknown_fields`): name it as a typed refusal
            // instead of a generic 400.
            if renderer_fwd.is_some()
                && code == "bad-request"
                && message.contains("unknown field `renderer`")
            {
                return (renderer_unsupported(), Outcome::BadRequest);
            }
            let outcome = if code == "bad-request" || code == "invalid-harness" {
                Outcome::BadRequest
            } else {
                Outcome::RunnerError
            };
            (runner_err(&code, &message), outcome)
        }
    }
}

// -------------------------------------------------------------- ticket

#[derive(Debug, Serialize)]
struct TicketResponse {
    ticket: String,
    expires_in: u64,
    term: String,
}

/// What an older runner's `bad-request` message contains when it does not
/// know the `exists` op (serde's unknown-variant wording, pinned in kb-term
/// by `an_unknown_op_answers_bad_request_naming_the_variant`).
const EXISTS_UNKNOWN_OP: &str = "unknown variant `exists`";

/// Whether the runner has a terminal `id`. Every connect and reconnect of
/// every tab asks, so it is the one-id `exists` op (a look at one socket)
/// and not the listing, which starts a tmux process per terminal. The
/// answer is the listing's own: a terminal that ended is refused at the
/// mint, which is where the web client tells "ended" from "reconnect". A
/// runner that predates the op is asked for its list.
async fn terminal_exists(state: &Arc<KbHandles>, id: &str) -> Result<bool, Response<Body>> {
    match call(state, &RunnerRequest::Exists { id: id.to_string() }).await? {
        RunnerReply::Ok { data } => serde_json::from_value::<ExistsData>(data)
            .map(|answer| answer.exists)
            .map_err(|_| runner_bad_reply()),
        // The runner's id grammar is narrower than the relay's: an id it
        // could never have minted is an unknown terminal, not a bad request.
        RunnerReply::Err { code, .. } if code == "invalid-id" => Ok(false),
        RunnerReply::Err { code, message }
            if code == "bad-request" && message.contains(EXISTS_UNKNOWN_OP) =>
        {
            match call(state, &RunnerRequest::List {}).await? {
                RunnerReply::Ok { data } => Ok(list_contains(&data, id)),
                RunnerReply::Err { code, message } => Err(runner_err(&code, &message)),
            }
        }
        RunnerReply::Err { code, message } => Err(runner_err(&code, &message)),
    }
}

pub async fn ticket(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !check_id(&id) {
        return bad_request("invalid terminal id");
    }
    if body.len() > MAX_BODY_BYTES {
        return payload_too_large("request body over 256 KiB");
    }
    // The ticket client sends `{}`; anything else is a malformed body,
    // but `{}` is the only body this route accepts.
    if !body.is_empty()
        && serde_json::from_slice::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v.as_object().map(|m| m.is_empty()))
            != Some(true)
    {
        return bad_request("ticket route accepts an empty object body");
    }
    // Presence is proven relay-first: the runner is the authority on
    // whether `id` exists.
    match terminal_exists(&state, &id).await {
        Err(e) => e,
        Ok(false) => not_found("no such terminal"),
        Ok(true) => {
            let ttl_secs = state.config.read().await.terminal.ticket_ttl_secs();
            match state.terminals.tickets.mint(
                &id,
                &identity.user,
                Duration::from_secs(ttl_secs),
                Instant::now(),
            ) {
                Ok(token) => no_store(
                    axum::Json(TicketResponse {
                        ticket: token,
                        expires_in: ttl_secs,
                        term: id.clone(),
                    })
                    .into_response(),
                ),
                Err(crate::terminal::ticket::TicketError::Full) => no_store(Problem::response(
                    ERR_TERMINAL_TICKET_FULL,
                    StatusCode::TOO_MANY_REQUESTS,
                    "Too Many Requests",
                    "ticket table is full".to_string(),
                )),
                Err(crate::terminal::ticket::TicketError::Rng) => no_store(Problem::response(
                    ERR_TERMINAL_TICKET_UNAVAILABLE,
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Internal Server Error",
                    "ticket mint failed".to_string(),
                )),
                Err(_) => no_store(Problem::response(
                    ERR_TERMINAL_TICKET_UNAVAILABLE,
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Internal Server Error",
                    "ticket mint failed".to_string(),
                )),
            }
        }
    }
}

// -------------------------------------------------------------- paste

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PasteBody {
    text: String,
    /// FUPHONESEND: press Enter after the paste, in this one request (the
    /// composer's Send). The runner's Enter guards all apply; a refused
    /// Enter does not undo the paste (see [`PasteEnterReply`]).
    #[serde(default)]
    enter: bool,
    /// T18: the panel's viewer id (the OSC 52 typing clock).
    #[serde(default)]
    viewer: Option<String>,
}

/// The answer to a paste that asked for Enter: the runner's paste data
/// plus whether the Enter went. A refused Enter is `entered: false` with
/// the refusal inside a 200, because the text IS in the pane: the caller
/// must tell "pasted, not sent" from a failed paste (which is an error
/// status and wrote nothing).
#[derive(Serialize)]
struct PasteEnterReply {
    #[serde(flatten)]
    paste: serde_json::Value,
    entered: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    enter_error: Option<EnterRefusal>,
}

#[derive(Serialize)]
struct EnterRefusal {
    status: u16,
    r#type: &'static str,
    detail: String,
}

pub async fn paste(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !check_id(&id) {
        return bad_request("invalid terminal id");
    }
    if body.len() > MAX_BODY_BYTES {
        return payload_too_large("request body over 256 KiB");
    }
    let parsed: PasteBody = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return bad_request("malformed paste body"),
    };
    if parsed.text.len() > MAX_PASTE_TEXT_BYTES {
        return payload_too_large("paste text over 32 KiB");
    }
    let typed_by = match drive_viewer(parsed.viewer.as_deref()) {
        Ok(v) => v,
        Err(BadViewer) => return bad_request("invalid viewer id"),
    };
    ensure_spa_viewer(&state, &id).await;
    let req = RunnerRequest::Paste {
        id: id.clone(),
        viewer: SPA_VIEWER.to_string(),
        text: parsed.text,
    };
    match call_operator_input(&state, &id, &req).await {
        Err(e) => e,
        Ok(reply) => {
            notify_typed(&state, &id, typed_by.as_deref(), &reply).await;
            match reply {
                RunnerReply::Ok { data } if parsed.enter => {
                    let reply = paste_then_enter(&state, &id, data).await;
                    no_store(axum::Json(reply).into_response())
                }
                reply => relay(reply),
            }
        }
    }
}

/// The Enter half of a paste-with-enter: the same gates as `POST …/enter`
/// (a blocked bound session, then the runner's paste-only / quiet / cap
/// guards), but a refusal is reported inside the answer instead of failing
/// the request, since the paste already landed.
async fn paste_then_enter(
    state: &Arc<KbHandles>,
    id: &str,
    paste: serde_json::Value,
) -> PasteEnterReply {
    let refused = |status: StatusCode, r#type: &'static str, detail: String| PasteEnterReply {
        paste: paste.clone(),
        entered: false,
        enter_error: Some(EnterRefusal {
            status: status.as_u16(),
            r#type,
            detail,
        }),
    };
    let term_gate = state
        .live_registry
        .term_gate(id, chrono::Utc::now().timestamp());
    if term_gate.blocked {
        return refused(
            StatusCode::CONFLICT,
            crate::terminal::gate::ERR_TERM_BLOCKED,
            "the bound session is blocked".to_string(),
        );
    }
    let req = RunnerRequest::Enter {
        id: id.to_string(),
        viewer: SPA_VIEWER.to_string(),
        blocked: false,
        from_composer: true,
    };
    match call(state, &req).await {
        Ok(RunnerReply::Ok { .. }) => PasteEnterReply {
            paste: paste.clone(),
            entered: true,
            enter_error: None,
        },
        Ok(RunnerReply::Err { code, message }) => {
            let (status, urn, detail) = runner_err_parts(&code, &message);
            refused(status, urn, detail)
        }
        Err(resp) => refused(
            resp.status(),
            ERR_TERMINAL_RUNNER_UNAVAILABLE,
            "terminal runner unavailable".to_string(),
        ),
    }
}

// -------------------------------------------------------------- enter

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EnterBody {
    /// T18: the panel's viewer id (the OSC 52 typing clock).
    #[serde(default)]
    viewer: Option<String>,
}

pub async fn enter(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !check_id(&id) {
        return bad_request("invalid terminal id");
    }
    if body.len() > MAX_BODY_BYTES {
        return payload_too_large("request body over 256 KiB");
    }
    let parsed: EnterBody = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return bad_request("malformed enter body"),
    };
    let typed_by = match drive_viewer(parsed.viewer.as_deref()) {
        Ok(v) => v,
        Err(BadViewer) => return bad_request("invalid viewer id"),
    };
    // T13 — a bound-but-blocked terminal refuses with 409 BEFORE the
    // runner relay; an unbound terminal is NOT blocked (state unknown)
    // and gets an `x-kb-term-state: unbound` header on the relayed reply.
    let term_gate = state
        .live_registry
        .term_gate(&id, chrono::Utc::now().timestamp());
    if term_gate.blocked {
        return no_store(Problem::response(
            crate::terminal::gate::ERR_TERM_BLOCKED,
            StatusCode::CONFLICT,
            "Conflict",
            "the bound session is blocked".to_string(),
        ));
    }
    let unbound = term_gate.bound.is_none();
    ensure_spa_viewer(&state, &id).await;
    // The SPA's Enter is always the composer Enter: after a
    // paste-only paste (`/` or `@`) the runner refuses with
    // `paste-only` (409) and nothing is written.
    let req = RunnerRequest::Enter {
        id: id.clone(),
        viewer: SPA_VIEWER.to_string(),
        blocked: false,
        from_composer: true,
    };
    match call_operator_input(&state, &id, &req).await {
        Err(e) => e,
        Ok(reply) => {
            notify_typed(&state, &id, typed_by.as_deref(), &reply).await;
            let mut resp = relay(reply);
            if unbound {
                resp.headers_mut().insert(
                    "x-kb-term-state",
                    axum::http::HeaderValue::from_static("unbound"),
                );
            }
            resp
        }
    }
}

// -------------------------------------------------------------- keys

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeysBody {
    keys: Vec<String>,
    /// T18: the panel's viewer id (the OSC 52 typing clock).
    #[serde(default)]
    viewer: Option<String>,
}

pub async fn keys(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !check_id(&id) {
        return bad_request("invalid terminal id");
    }
    if body.len() > MAX_BODY_BYTES {
        return payload_too_large("request body over 256 KiB");
    }
    let parsed: KeysBody = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return bad_request("malformed keys body"),
    };
    if parsed.keys.is_empty() || parsed.keys.len() > MAX_KEYS_PER_REQUEST {
        return bad_request("keys must be 1..=32 entries");
    }
    // T18: a closed vocabulary. An unknown name is its own error type, and
    // no client string is forwarded that the runner's table does not map.
    if let Some(unknown) = parsed.keys.iter().find(|k| !is_named_key(k)) {
        return no_store(Problem::response(
            ERR_TERMINAL_BAD_KEY,
            StatusCode::BAD_REQUEST,
            "Bad Request",
            format!(
                "unknown key name `{}`",
                unknown.chars().take(16).collect::<String>()
            ),
        ));
    }
    let typed_by = match drive_viewer(parsed.viewer.as_deref()) {
        Ok(v) => v,
        Err(BadViewer) => return bad_request("invalid viewer id"),
    };
    ensure_spa_viewer(&state, &id).await;
    let req = RunnerRequest::Keys {
        id: id.clone(),
        viewer: SPA_VIEWER.to_string(),
        input: crate::terminal::wire::KeyInput::Named { named: parsed.keys },
    };
    match call_operator_input(&state, &id, &req).await {
        Err(e) => e,
        Ok(reply) => {
            notify_typed(&state, &id, typed_by.as_deref(), &reply).await;
            relay(reply)
        }
    }
}

// -------------------------------------------------------------- kill

pub async fn kill(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !check_id(&id) {
        return bad_request("invalid terminal id");
    }
    // Kill takes no client body: anything sent is ignored, but the
    // 256 KiB ceiling still applies so the shape stays uniform with
    // the other POSTs (spec §5 common rules).
    if body.len() > MAX_BODY_BYTES {
        return payload_too_large("request body over 256 KiB");
    }
    let req = RunnerRequest::Kill {
        id: id.clone(),
        grace_secs: None,
    };
    // BPH-S2: an ended or paused id the pause ledger knows is removed from it
    // once the runner no longer holds it, or the ledger would bring the row
    // back (and a ledger-only row after a reboot has nothing to reap, so the
    // runner answers `not-found` and the ledger is still the thing to clear).
    let had_ended_record = crate::terminal::pause::view(&state)
        .get(&id)
        .is_some_and(|r| r.is_ended());
    let reply = match call(&state, &req).await {
        Err(e) => return e,
        Ok(reply) => reply,
    };
    let runner_has_none = match &reply {
        RunnerReply::Ok { .. } => true,
        RunnerReply::Err { code, .. } => matches!(code.as_str(), "not-found" | "no-session"),
    };
    if had_ended_record && runner_has_none {
        let mut row = kb_core::terminal_pause::ledger::Row::new(
            kb_core::terminal_pause::ledger::Kind::Remove,
            &id,
            chrono::Utc::now().timestamp(),
        );
        row.by = Some(kb_core::terminal_pause::wire::TermEndedBy::Operator);
        if let Err(e) = crate::terminal::pause::append(&state, row).await {
            tracing::warn!(error = %e, term = %id, "pause ledger remove row not written");
        }
    }
    if let RunnerReply::Ok { ref data } = reply {
        // T12: the runner confirmed the kill: `term.ended` (once per
        // id; the relay's `exit`-frame path claims the same slot and
        // loses gracefully). Emitted before the viewer close round
        // trip so a slow runner never delays the event.
        let exit_code = data
            .get("exit_code")
            .and_then(|v| v.as_i64())
            // Out of range: skip the code, never wrap it.
            .and_then(|c| i32::try_from(c).ok());
        crate::terminal::events::emit_ended(&state, &id, exit_code);
        // Best-effort: the kill path closes viewers server-side,
        // but an explicit close keeps a stale hidden client from
        // outliving the session if the kill was partial.
        let _ = call(
            &state,
            &RunnerRequest::ViewerClose {
                id: id.clone(),
                viewer: SPA_VIEWER.to_string(),
            },
        )
        .await;
    }
    relay(reply)
}

// ---------------------------------------------------------------- take-size

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TakeSizeBody {
    cols: u16,
    rows: u16,
    /// T18: the panel's viewer id (the OSC 52 typing clock).
    #[serde(default)]
    viewer: Option<String>,
}

pub async fn take_size(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !check_id(&id) {
        return bad_request("invalid terminal id");
    }
    if body.len() > MAX_BODY_BYTES {
        return payload_too_large("request body over 256 KiB");
    }
    let parsed: TakeSizeBody = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return bad_request("malformed take-size body"),
    };
    let typed_by = match drive_viewer(parsed.viewer.as_deref()) {
        Ok(v) => v,
        Err(BadViewer) => return bad_request("invalid viewer id"),
    };
    let req = RunnerRequest::TakeSize {
        id: id.clone(),
        cols: parsed.cols,
        rows: parsed.rows,
        owner: "kb-term".to_string(),
        // Not forced: the runner's precedence (`grid::decide_take`) lets the
        // web owner take over a local attach WITHOUT force, while a foreign
        // non-local owner still surfaces grid-owned (409).
        force: false,
    };
    match call(&state, &req).await {
        Err(e) => e,
        Ok(reply) => {
            notify_typed(&state, &id, typed_by.as_deref(), &reply).await;
            relay(reply)
        }
    }
}

// -------------------------------------------------------------- read/history

pub async fn read(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    if !check_id(&id) {
        return bad_request("invalid terminal id");
    }
    match call(&state, &RunnerRequest::Read { id: id.clone() }).await {
        Err(e) => e,
        Ok(reply) => relay(reply),
    }
}

pub async fn history(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    if !check_id(&id) {
        return bad_request("invalid terminal id");
    }
    match call(&state, &RunnerRequest::History { id: id.clone() }).await {
        Err(e) => e,
        Ok(reply) => relay(reply),
    }
}

// ------------------------------------------------- grid/release/resize/viewer

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyBody {}

pub async fn grid(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    if !check_id(&id) {
        return bad_request("invalid terminal id");
    }
    match call(&state, &RunnerRequest::Grid { id: id.clone() }).await {
        Err(e) => e,
        Ok(reply) => relay(reply),
    }
}

pub async fn release_size(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !check_id(&id) {
        return bad_request("invalid terminal id");
    }
    if body.len() > MAX_BODY_BYTES {
        return payload_too_large("request body over 256 KiB");
    }
    if serde_json::from_slice::<EmptyBody>(&body).is_err() {
        return bad_request("malformed release-size body");
    }
    // The relay's single grid owner: the SPA can always release the
    // grid it took through `take-size` (same `"kb-term"` owner).
    let req = RunnerRequest::ReleaseSize {
        id: id.clone(),
        owner: "kb-term".to_string(),
    };
    match call(&state, &req).await {
        Err(e) => e,
        Ok(reply) => relay(reply),
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResizeBody {
    cols: u16,
    rows: u16,
}

pub async fn resize(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !check_id(&id) {
        return bad_request("invalid terminal id");
    }
    if body.len() > MAX_BODY_BYTES {
        return payload_too_large("request body over 256 KiB");
    }
    let parsed: ResizeBody = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return bad_request("malformed resize body"),
    };
    let req = RunnerRequest::Resize {
        id: id.clone(),
        cols: parsed.cols,
        rows: parsed.rows,
    };
    match call(&state, &req).await {
        Err(e) => e,
        Ok(reply) => relay(reply),
    }
}

pub async fn viewer_close(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !check_id(&id) {
        return bad_request("invalid terminal id");
    }
    if body.len() > MAX_BODY_BYTES {
        return payload_too_large("request body over 256 KiB");
    }
    if serde_json::from_slice::<EmptyBody>(&body).is_err() {
        return bad_request("malformed viewer-close body");
    }
    let req = RunnerRequest::ViewerClose {
        id: id.clone(),
        viewer: SPA_VIEWER.to_string(),
    };
    match call(&state, &req).await {
        Err(e) => e,
        Ok(reply) => relay(reply),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one_item() -> serde_json::Value {
        serde_json::json!({
            "id": "abc123",
            "harness": "omp",
            "cwd": "/work/proj",
            "started_unix": 1234567890,
            "pane_pid": 4242,
        })
    }

    /// DRAFTQ: the composer's paste, Enter and keys all stamp the
    /// operator-input book through the one wrapper, and a failed runner
    /// call (runner down) stamps nothing.
    #[tokio::test]
    async fn composer_runner_calls_stamp_the_terminal_and_a_failure_does_not() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        let tmp = tempfile::tempdir().unwrap();
        let paths = Arc::new(kb_core::paths::KbPaths::rooted_at(tmp.path(), "tmin"));
        let state = Arc::new(KbHandles::new("tmin".into(), paths, chrono::Utc::now()));
        let sock = tmp.path().join("r.sock");
        state.config.write().await.terminal.runner_socket = Some(sock.clone());
        let reqs = |id: &str| {
            vec![
                RunnerRequest::Paste {
                    id: id.into(),
                    viewer: SPA_VIEWER.into(),
                    text: "x".into(),
                },
                RunnerRequest::Enter {
                    id: id.into(),
                    viewer: SPA_VIEWER.into(),
                    blocked: false,
                    from_composer: true,
                },
                RunnerRequest::Keys {
                    id: id.into(),
                    viewer: SPA_VIEWER.into(),
                    input: crate::terminal::wire::KeyInput::Named { named: Vec::new() },
                },
            ]
        };
        // Runner down: nothing is stamped.
        for r in reqs("down01") {
            assert!(call_operator_input(&state, "down01", &r).await.is_err());
        }
        assert_eq!(state.terminals.operator_input.last("down01"), None);
        // Runner up: each of the three stamps.
        let listener = tokio::net::UnixListener::bind(&sock).unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut reader = tokio::io::BufReader::new(stream);
                    let mut line = String::new();
                    let _ = reader.read_line(&mut line).await;
                    let mut s = reader.into_inner();
                    let _ = s.write_all(b"{\"status\":\"ok\",\"data\":{}}\n").await;
                });
            }
        });
        for (i, r) in reqs("up0001").into_iter().enumerate() {
            let id = format!("up000{i}");
            let r = match r {
                RunnerRequest::Paste { viewer, text, .. } => RunnerRequest::Paste {
                    id: id.clone(),
                    viewer,
                    text,
                },
                RunnerRequest::Enter {
                    viewer,
                    blocked,
                    from_composer,
                    ..
                } => RunnerRequest::Enter {
                    id: id.clone(),
                    viewer,
                    blocked,
                    from_composer,
                },
                RunnerRequest::Keys { viewer, input, .. } => RunnerRequest::Keys {
                    id: id.clone(),
                    viewer,
                    input,
                },
                other => other,
            };
            assert!(call_operator_input(&state, &id, &r).await.is_ok());
            assert!(
                state.terminals.operator_input.last(&id).is_some(),
                "request {i} must stamp"
            );
        }
    }

    /// DRAFTQ: the paste, enter and keys handlers reach the runner only
    /// through `call_operator_input` (deleting the stamp wrapper from a
    /// handler fails here).
    #[test]
    fn the_three_composer_handlers_use_the_stamping_wrapper() {
        let src = include_str!("terms.rs");
        let body = |name: &str| -> String {
            let start = src.find(&format!("pub async fn {name}(")).unwrap();
            let rest = &src[start..];
            let end = rest[10..]
                .find("\npub async fn ")
                .map_or(rest.len(), |e| e + 10);
            rest[..end].to_string()
        };
        for h in ["paste", "enter", "keys"] {
            let b = body(h);
            assert!(
                b.contains("call_operator_input(&state, &id, &req)"),
                "{h} must stamp through call_operator_input"
            );
        }
    }

    #[test]
    fn malformed_list_shape_is_none_valid_empty_is_some() {
        assert!(items_of(&serde_json::json!({"oops": 1})).is_none());
        assert_eq!(
            items_of(&serde_json::json!([])),
            Some(Vec::new()),
            "a valid empty array is a real (empty) directory, not malformed"
        );
        assert_eq!(
            items_of(&serde_json::json!({"terms": []})),
            Some(Vec::new())
        );
        assert_eq!(
            items_of(&serde_json::json!([one_item()])),
            Some(vec![("abc123".to_string(), 4242)])
        );
    }

    #[test]
    fn term_item_round_trips_runner_fields_and_adds_typed_enrichment() {
        let items = parse_term_items(&serde_json::json!([one_item()])).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "abc123");
        assert_eq!(items[0].pane_pid, Some(4242));
        // Enrichment defaults: unbound, unknown state, not blocked — always
        // serialized (null/null/false), never skipped.
        let out = serialize_items(&items, &serde_json::json!([]));
        let item = &out[0];
        assert_eq!(item["id"], "abc123");
        assert_eq!(
            item["harness"], "omp",
            "runner fields survive the typed round trip"
        );
        assert_eq!(item["session_id"], serde_json::Value::Null);
        assert_eq!(item["state"], serde_json::Value::Null);
        assert_eq!(item["blocked"], false);
        assert_eq!(item["session_hint"], serde_json::Value::Null);
        // Envelope shape is preserved.
        let wrapped = serialize_items(&items, &serde_json::json!({"terms": []}));
        assert!(wrapped.get("terms").is_some(), "{wrapped}");
        assert_eq!(wrapped["terms"][0]["id"], "abc123");
    }

    fn fixture_rows() -> Vec<(String, serde_json::Value)> {
        let doc: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/terms-list-v1.json"
        ))
        .unwrap();
        assert_eq!(doc["schema"], "terms-list-v1");
        doc["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| (e["name"].as_str().unwrap().to_string(), e["row"].clone()))
            .collect()
    }

    /// The shared goldens (read by the SPA's vitest too) round-trip through
    /// the typed row unchanged: a live row, a stale row (every fact an
    /// explicit null), a dead pane, and a harness/renderer this build does
    /// not know. Only the last carries a field the struct does not name.
    #[test]
    fn shared_goldens_round_trip_through_the_typed_row() {
        for (name, row) in fixture_rows() {
            let item: TermItem = serde_json::from_value(row.clone())
                .unwrap_or_else(|e| panic!("{name} must parse: {e}"));
            // BPH-S2: `keep_running` is the one key that always serializes
            // (false here, the goldens predate it); everything else is the row.
            let mut out = serde_json::to_value(&item).unwrap();
            assert_eq!(
                out.as_object_mut().unwrap().remove("keep_running"),
                Some(serde_json::json!(false)),
                "{name}"
            );
            assert_eq!(out, row, "{name}");
            let named_by_the_struct = name != "unknown_harness";
            assert_eq!(
                item.extra.is_empty(),
                named_by_the_struct,
                "{name}: {:?}",
                item.extra
            );
        }
    }

    #[test]
    fn an_unknown_harness_or_renderer_does_not_make_a_terminal_vanish() {
        let rows: Vec<serde_json::Value> = fixture_rows().into_iter().map(|(_, r)| r).collect();
        let (items, dropped) = parse_term_items_counted(&serde_json::json!(rows)).unwrap();
        assert_eq!((items.len(), dropped), (4, 0));
        let unknown = items.iter().find(|i| i.id == "feed0002").unwrap();
        assert_eq!(unknown.harness.as_deref(), Some("hermes"));
        assert_eq!(unknown.renderer.as_deref(), Some("wide"));
    }

    #[test]
    fn rows_that_do_not_parse_are_counted_not_silently_lost() {
        let data = serde_json::json!({"terms": [
            {"id": "a1"},
            {"harness": "omp"},
            {"id": "b2", "cols": "wide"},
            {"id": "c3", "pane_pid": null},
        ]});
        let (items, dropped) = parse_term_items_counted(&data).unwrap();
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["a1", "c3"]);
        assert_eq!(dropped, 2);
        assert!(parse_term_items_counted(&serde_json::json!({"oops": 1})).is_none());
    }

    #[test]
    fn serialized_item_always_carries_session_hint_null_by_default() {
        let items = parse_term_items(&serde_json::json!([one_item()])).unwrap();
        let out = serialize_items(&items, &serde_json::json!([]));
        assert!(out[0].as_object().unwrap().contains_key("session_hint"));
        assert_eq!(out[0]["session_hint"], serde_json::Value::Null);
    }

    #[test]
    fn hint_serializes_as_session_id_and_via_cwd() {
        let mut items = parse_term_items(&serde_json::json!([one_item()])).unwrap();
        items[0].session_hint = Some(SessionHint {
            session_id: "sid-a".into(),
            via: HintVia::Cwd,
        });
        let out = serialize_items(&items, &serde_json::json!([]));
        assert_eq!(
            out[0]["session_hint"],
            serde_json::json!({"session_id": "sid-a", "via": "cwd"})
        );
    }

    #[test]
    fn bound_row_has_no_hint() {
        let mut items = parse_term_items(&serde_json::json!([one_item()])).unwrap();
        assert_eq!(hint_wanted(&items).len(), 1);
        items[0].session_id = Some("sid-v".into());
        assert!(hint_wanted(&items).is_empty(), "a verified binding wins");
    }

    #[test]
    fn dead_stale_or_unlocated_rows_are_not_hinted() {
        for patch in [
            serde_json::json!({"pane_dead": true}),
            serde_json::json!({"stale": true}),
            serde_json::json!({"cwd": null}),
            serde_json::json!({"harness": null}),
        ] {
            let mut v = one_item();
            for (k, val) in patch.as_object().unwrap() {
                v[k] = val.clone();
            }
            let items = parse_term_items(&serde_json::json!([v])).unwrap();
            assert!(hint_wanted(&items).is_empty(), "{patch}");
        }
    }

    #[test]
    fn refresh_directory_keeps_old_map_on_a_malformed_ok() {
        let dir = crate::terminal::binding::TermDirectory::new();
        dir.replace([("abc123".to_string(), 4242)], 1_000_000);
        // The caller gate (items_of) returns None for malformed shape, so
        // replace is never called and the primed pane_pid still resolves.
        assert!(items_of(&serde_json::json!({"oops": 1})).is_none());
        assert_eq!(dir.pane_pid("abc123"), Some(4242));
    }

    #[test]
    fn relay_accepts_the_unified_32_char_grammar() {
        assert!(is_valid_term_id(&"a".repeat(32)));
        assert!(!is_valid_term_id(&"a".repeat(33)));
        assert!(!is_valid_term_id("Bad"));
    }

    fn status(code: &str) -> u16 {
        runner_err(code, "synthetic message").status().as_u16()
    }

    /// Every dash code `RunnerError::code()` can emit keeps its
    /// natural HTTP status; the underscore forms the old mapping
    /// matched (and the fake runner used to send) now fall to 502,
    /// which is the observable proof the dead path is gone.
    #[test]
    fn runner_err_maps_every_dash_code() {
        for code in [
            "invalid-id",
            "invalid-harness",
            "bad-request",
            "bad-viewer",
            "bad-input",
            "bad-key",
            "bad-text",
            "bad-size",
        ] {
            assert_eq!(status(code), 400, "{code}");
        }
        for code in ["not-found", "no-session", "no-viewer"] {
            assert_eq!(status(code), 404, "{code}");
        }
        assert_eq!(status("too-large"), 413);
        // T18: an upload that is not an allowed picture is 415; a runner
        // that could not write it is the generic 502.
        assert_eq!(status("bad-image"), 415);
        assert_eq!(status("io"), 502);
        for code in [
            "blocked",
            "grid-owned",
            "paste-only",
            "busy",
            "busy-pty",
            "too-many-viewers",
        ] {
            assert_eq!(status(code), 409, "{code}");
        }
        assert_eq!(status("multi-line-refused"), 422);
        // FXLS: a non-file path is 422, a path outside the working area 403.
        assert_eq!(status("not-a-file"), 422);
        assert_eq!(status("outside-root"), 403);
        // BROWSEROOT: an unknown browse root is 404, a denied path 403.
        assert_eq!(status("unknown-root"), 404);
        assert_eq!(status("denied"), 403);
        assert_eq!(status("tap-timeout"), 503);
        assert_eq!(status("tmux-version"), 503);
        assert_eq!(status("tmux-failed"), 502);
        assert_eq!(status("internal"), 502);
        // The underscore forms the dead mapping matched are NO LONGER
        // special: they must not accidentally keep their old status.
        assert_eq!(status("not_found"), 502);
        assert_eq!(status("grid_owned"), 502);
        assert_eq!(status("multi_line_refused"), 502);
        assert_eq!(status("bad_request"), 502);
        assert_eq!(status("weird_code"), 502);
    }

    async fn detail(code: &str, message: &str) -> String {
        let resp = runner_err(code, message);
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 16)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        v["detail"].as_str().unwrap().to_string()
    }

    /// The runner's own words for a pane that is gone, a failed tmux call and
    /// a failed file operation all carry host text. None of it may reach the
    /// browser, whatever code it travels under.
    #[tokio::test]
    async fn a_runner_error_never_shows_a_host_path_or_raw_tmux_text() {
        let run = "/run/kb-term/s/abc123/holder.sock";
        for (code, message) in [
            ("not-found", format!("no pane in {run}")),
            ("not-found", format!("no holder at {run}")),
            (
                "tmux-failed",
                format!("error connecting to {run} (No such file)"),
            ),
            ("tmux-failed", "paste-buffer failed: no buffer".to_string()),
            ("internal", format!("create {run}: Permission denied")),
            ("io", "cannot remove the stale socket: denied".to_string()),
            (
                "tap-timeout",
                "tap did not attach (pane_pid 42)".to_string(),
            ),
            ("bad-request", format!("launch profile: `{run}` is missing")),
            ("some-new-code", "anything at all".to_string()),
        ] {
            let d = detail(code, &message).await;
            assert!(!d.contains("/run"), "{code}: {d}");
            assert!(!d.contains(&message), "{code}: {d}");
            assert!(!d.is_empty(), "{code}");
        }
        // A refusal of the request itself still says what to change.
        for (code, message) in [
            ("bad-request", "cols must be 20..=500"),
            ("bad-image", "not a PNG, JPEG, GIF or WebP picture"),
            ("paste-only", "the last paste began with `/` or `@`"),
            ("grid-owned", "grid is owned by desk-1"),
            ("bad-request", "root must be `cwd`, `up` or `browse:<n>`"),
            ("too-large", "PNG/JPEG over 8 MiB"),
        ] {
            assert_eq!(detail(code, message).await, message, "{code}");
        }
    }

    /// R6: the relay shares the single kb-side validator, so an id inside
    /// 1..=32 that the runner will reject (`invalid-id`) or not know
    /// (`not-found`) is a mapped 4xx, never a 502.
    #[test]
    fn ids_in_the_kb_grammar_unknown_to_the_runner_map_to_4xx() {
        for ok in ["a", "abc", "abcd1234", &"a".repeat(32)] {
            assert!(is_valid_term_id(ok), "{ok:?} is inside the kb grammar");
        }
        for bad in ["", &"a".repeat(33), "ABCD1234", "abcd-123", "a b"] {
            assert!(!is_valid_term_id(bad), "{bad:?} must be rejected");
        }
        assert_eq!(status("invalid-id"), 400);
        assert_eq!(status("not-found"), 404);
    }
}
