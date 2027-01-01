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
use kb_core::sessions::links::{LinkBy, LinkKind, SessionWay};
use serde::{Deserialize, Serialize};

use crate::middleware::Identity;
use crate::session_links;
use crate::state::KbHandles;
use crate::terminal::files_read::ERR_TERMINAL_RUNNER_TOO_OLD;
use crate::terminal::gate::{
    gate, gate_read, Problem, ERR_TERMINAL_BAD_REPLY, ERR_TERMINAL_BAD_REQUEST,
    ERR_TERMINAL_CONFLICT, ERR_TERMINAL_NOT_FOUND, ERR_TERMINAL_PAYLOAD_TOO_LARGE,
    ERR_TERMINAL_REFUSED, ERR_TERMINAL_RUNNER_UNAVAILABLE, ERR_TERMINAL_TICKET_FULL,
    ERR_TERMINAL_TICKET_UNAVAILABLE,
};
use crate::terminal::go_on::TermGoOn;
use crate::terminal::grid_browser::{browser_of, GridBrowser};
use crate::terminal::groups::GroupBy;
use crate::terminal::keys_allow::{
    is_named_key, is_valid_viewer_id, ERR_TERMINAL_BAD_KEY, MAX_KEYS_PER_REQUEST,
};
use crate::terminal::launch_guard::{
    at_cap, audit_fields, cap_facts, cap_refusal, count_live, emit_audit, model_unsupported,
    renderer_unsupported, runner_predates_model, runner_predates_renderer, Outcome,
};
use crate::terminal::order;
use crate::terminal::runner_client::{RunnerError, UnixRunner};
use crate::terminal::ticket::TicketFor;
use crate::terminal::way;
use crate::terminal::when_done::starts_no_turn;
use crate::terminal::wire::{
    takes_model, ExistsData, Harness, Look, Renderer, RunnerReply, RunnerRequest, TermPlace,
};
use crate::terminal::{ask, asks};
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

/// The grid owner the runner knows every web client by.
const WEB_GRID_OWNER: &str = "kb-term";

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

pub(crate) fn not_found(detail: impl Into<String>) -> Response<Body> {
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
    // TERMLOOK — light or dark; absent for a terminal that never got a look.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "\"light\" | \"dark\""))]
    pub(crate) look: Option<Look>,
    // Present (as `true`) when the program was started on a theme that follows
    // the look; otherwise its colours are its own setting.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub(crate) look_follows: Option<bool>,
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
    // Which browser took the size last (`terminal::grid_browser`); absent when
    // no browser is known to have, never carried over from the runner's reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub(crate) grid_browser: Option<GridBrowser>,
    // How many messages are marked "send when done" for it, whatever became of
    // them; absent for none. What they say is on `GET /api/term-prompts`.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub(crate) when_done: Option<u32>,
    // Whether it goes on by itself after a turn that failed, and how the last one
    // did (`terminal::go_on`); absent for neither.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub(crate) go_on: Option<TermGoOn>,
    // The project of its folder: a declared one, else the main folder of the
    // repository, so a copy counts to it; else what a capture made there says.
    // Absent: the folder is all that is known. Never taken from the runner's
    // reply.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub(crate) project: Option<String>,
    // The name the board and the prompt queue of that project have; it differs
    // from `project` for a declared one that is not called like its folder. Never
    // taken from the runner's reply.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub(crate) project_slug: Option<String>,
    // Where its folder stands in git, as the runner says it; absent while nobody
    // could say, and from a runner that does not.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub(crate) place: Option<TermPlace>,
    // The named group it stands in, who put it there and when
    // (`terminal::groups`); absent when it stands under its project. Never taken
    // from the runner's reply.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub(crate) group: Option<String>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub(crate) group_name: Option<String>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub(crate) group_by: Option<GroupBy>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub(crate) group_harness: Option<String>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub(crate) group_at_unix: Option<i64>,
    // The session it came from, and what came from the session in it; while no
    // session has begun, the one it was opened from (`kb-session-link/1`).
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub(crate) origin: Option<SessionWay>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub(crate) ways: Option<Vec<SessionWay>>,
    // How many ways its conversation has, from two on.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub(crate) way_count: Option<u32>,
    // Present (as `true`) while the group gets no heading: an agent made it, the
    // operator did not keep it, and nothing else stands in it.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub(crate) group_alone: Option<bool>,
    // Who has its browser (`terminal::browser`); absent when none runs.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(
        feature = "ts-export",
        ts(optional, type = "\"idle\" | \"agent\" | \"person\"")
    )]
    pub(crate) browser: Option<String>,
    // Where it stands in the operator's own order (`terminal::order`). `order_id`:
    // the chain of terminals that go on from one another, and when the first of them
    // started. `order_at`: its place, absent for one that has none. `order_fixed`:
    // its block stands still; absent while the order is not known, and from an older
    // daemon. `order_block`: the place of its block among the blocks, absent while
    // nobody moved one. Never taken from the runner's reply.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub(crate) order_id: Option<u64>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub(crate) order_since_unix: Option<i64>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub(crate) order_at: Option<u64>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub(crate) order_fixed: Option<bool>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub(crate) order_block: Option<u64>,
    // Present (as `true`) while a first message waits for a page that writes it: it
    // was given before the terminal could start (`terminal::clones`).
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub(crate) first_message: Option<bool>,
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
    /// There is something to open again after a restart of the machine; another
    /// number, and `GET /api/terms/restart` says something else. `null`: there is
    /// nothing. It is always said, so a page knows an older daemon by its absence.
    restart_rev: Option<u64>,
    // How many repositories are being fetched or ask to be looked at
    // (`terminal::clones`). Absent for none.
    #[serde(skip_serializing_if = "Option::is_none")]
    clones: Option<u64>,
    #[serde(flatten)]
    renderers: LaunchRenderers,
}

/// FSR2: what a runner's `ping` says of full-screen launches. Both lists are
/// absent for a runner that predates the option and for any failure: the
/// probe never fails the list, it only withholds the capability, and the SPA
/// then hides the choice.
#[derive(Debug, Default, Serialize)]
struct LaunchRenderers {
    #[serde(skip_serializing_if = "Option::is_none")]
    launch_renderers: Option<Vec<String>>,
    /// The harnesses that may be launched full screen. Absent beside a
    /// present `launch_renderers`: a runner that takes it for Claude alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    fullscreen_harnesses: Option<Vec<String>>,
    /// The runner takes a look at launch and `PUT /api/terms/{id}/look`
    /// (TERMLOOK); absent for one that does not.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    launch_look: bool,
    /// An idle session that runs outside kb can be moved here: `[terminal]
    /// move_in` is on and the runner can do it. Absent otherwise.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    move_in: bool,
    /// A file sent into a terminal can be deleted (`DELETE
    /// /api/terms/{id}/files/{name}`). Absent for a runner that cannot.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    file_delete: bool,
}

async fn runner_launch_renderers(state: &Arc<KbHandles>) -> LaunchRenderers {
    let Ok(RunnerReply::Ok { data }) = call(state, &RunnerRequest::Ping {}).await else {
        return LaunchRenderers::default();
    };
    let known = |key: &str, is_known: fn(&str) -> bool| -> Option<Vec<String>> {
        let names = data.get(key)?.as_array()?;
        Some(
            names
                .iter()
                .filter_map(|v| v.as_str())
                .filter(|n| is_known(n))
                .map(str::to_string)
                .collect(),
        )
    };
    let capable = |name: &str| {
        let names = data.get("capabilities").and_then(|v| v.as_array());
        names.is_some_and(|names| names.iter().any(|n| n == name))
    };
    LaunchRenderers {
        launch_renderers: known("launch_renderers", |n| Renderer::parse(n).is_some()),
        fullscreen_harnesses: known("fullscreen_harnesses", |n| {
            parse_harness(n).is_some_and(Renderer::has_fullscreen)
        }),
        launch_look: capable(crate::terminal::look::CAPABILITY),
        move_in: capable(crate::terminal::move_in::CAPABILITY),
        file_delete: capable(crate::terminal::file_delete::CAPABILITY),
    }
}

/// Map one runner reply into an HTTP response. `List` wraps `data` as
/// `{"terms": data}`; everything else relays `data` verbatim as the
/// payload.
pub(crate) fn relay(reply: RunnerReply) -> Response<Body> {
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
        // BPH-A4: a reap-only request found a holder that answers.
        "not-stale" => (StatusCode::CONFLICT, ERR_TERMINAL_NOT_STALE),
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
        | "busy-pty" | "too-many-viewers" | "multi-line-refused" | "not-a-file" | "not-stale"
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

/// BPH-A4: problem type of a reap-only removal (`POST …/kill?only=stale`)
/// whose holder answered: the terminal is alive and nothing was removed
/// (HTTP 409). The SPA keys on this type, never the status or the text.
pub(crate) const ERR_TERMINAL_NOT_STALE: &str = "urn:kb:errors:terminal-not-stale";

/// BPH-A4: problem type of a reap-only removal against a runner that
/// predates the `reap` op (HTTP 409). The route never falls back to a full
/// kill: that is the very action a reap-only request exists to avoid.
pub(crate) const ERR_TERMINAL_REAP_UNSUPPORTED: &str = "urn:kb:errors:terminal-reap-unsupported";

/// The runner's wording for an op it does not know (kb-term pins it).
const REAP_UNKNOWN_OP: &str = "unknown variant `reap`";

/// How much of a runner message one log line carries.
const RUNNER_LOG_CHARS: usize = 512;

/// True when `message` names an absolute path: a `/` that starts a word (the
/// `/` in `PNG/JPEG` and the quoted lone `` `/` `` do not) and has a name
/// after it.
pub(crate) fn names_a_path(message: &str) -> bool {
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

pub(crate) async fn call(
    state: &Arc<KbHandles>,
    req: &RunnerRequest,
) -> Result<RunnerReply, Response<Body>> {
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
    let _ = spa_viewer_opens(state, id).await;
}

/// [`ensure_spa_viewer`] for a writer that must not start on a terminal it
/// cannot reach: whether the client is open.
pub(crate) async fn spa_viewer_opens(state: &Arc<KbHandles>, id: &str) -> bool {
    let req = RunnerRequest::ViewerOpen {
        id: id.to_string(),
        viewer: SPA_VIEWER.to_string(),
    };
    matches!(call(state, &req).await, Ok(RunnerReply::Ok { .. }))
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
fn stamp_operator_input(state: &KbHandles, id: &str, req: &RunnerRequest) {
    use crate::terminal::operator_input::{note, Typed};
    let what = match req {
        RunnerRequest::Paste { .. } => Typed::Text,
        RunnerRequest::Enter { .. } => Typed::Enter,
        RunnerRequest::Keys {
            input: crate::terminal::wire::KeyInput::Named { named },
            ..
        } => Typed::of_keys(named),
        _ => Typed::Nothing,
    };
    note(state, id, what);
}

/// DRAFTQ: the ONE call for the composer's paste, Enter and keys: the
/// runner call, then the operator-input stamp on success (a call the runner
/// refused wrote nothing). The three
/// handlers share it so none can drop the stamp on its own.
async fn call_operator_input(
    state: &Arc<KbHandles>,
    id: &str,
    req: &RunnerRequest,
) -> Result<RunnerReply, Response<Body>> {
    let reply = call(state, req).await?;
    if matches!(reply, RunnerReply::Ok { .. }) {
        stamp_operator_input(state, id, req);
    }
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
        crate::terminal::events::end_sessions_from_list(state, data, now_unix);
    }
}

/// T13 — additively enrich each typed list item in place with `session_id`,
/// `state` and `blocked` from the live registry, on the typed fields (never
/// an opaque `obj.insert`). `bound: None` means "state unknown".
fn enrich_terms(state: &KbHandles, items: &mut [TermItem], now_unix: i64) {
    let now = Instant::now();
    for item in items.iter_mut() {
        let gate = state.live_registry.term_gate(&item.id, now_unix);
        item.session_id = gate.bound;
        item.state = gate.state;
        item.blocked = gate.blocked;
        // Neither is ever carried over from the runner's reply.
        item.session_hint = None;
        item.grid_browser = (item.grid_owner.as_deref() == Some(WEB_GRID_OWNER))
            .then(|| state.terminals.grid_browsers.holder(&item.id, now))
            .flatten();
        item.when_done = Some(state.terminals.when_done.marks_of(&item.id)).filter(|n| *n > 0);
        item.go_on = state.terminals.go_on.of(&item.id);
    }
}

/// The project of each terminal, by its folder alone. The ended rows too: they
/// stand in the group they stood in while they ran.
/// A guessed session is never asked.
fn name_projects(
    items: &mut [TermItem],
    rule: &kb_core::sessions::ProjectRule,
    places: &crate::terminal::places::Places,
) {
    for item in items {
        let cwd = item.cwd.as_deref();
        item.place = item.place.take().or_else(|| places.of(cwd?));
        let of = cwd.map(|cwd| places.project_of(rule, cwd));
        let of = of.unwrap_or_default();
        (item.project, item.project_slug) = (of.id, of.slug);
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
                    crate::terminal::open_terms::note_items(&state, &items, &row_facts, now_unix);
                    refresh_directory(&state, &data, now_unix);
                    crate::terminal::open_terms::fill_over(&state, &mut items, &row_facts);
                    enrich_terms(&state, &mut items, now_unix);
                    attach_session_hints(&state, &mut items, now_unix).await;
                    // The ledger opens lazily (the tick usually has); a list
                    // read must not depend on that for the reload requirement.
                    let _ = crate::terminal::pause::ledger(&state).await;
                    // Only a terminal that ended can be gone on with.
                    let look = if crate::terminal::pause_rows::has_ended(&state, &items) {
                        crate::terminal::holders::recent(&state).await
                    } else {
                        None
                    };
                    let outside = crate::terminal::holders::running_outside(
                        &state,
                        look.as_deref(),
                        now_unix,
                    );
                    let mut items = crate::terminal::pause_rows::merge_for_list(
                        &state, items, &row_facts, &outside, now_unix,
                    );
                    let rule = super::sessions::project_rule(&state).await;
                    name_projects(&mut items, &rule, &state.terminals.places);
                    crate::terminal::groups::name_rows(&state, &mut items).await;
                    crate::terminal::order::name_rows(&state, &mut items).await;
                    session_links::name_rows(&state, &mut items).await;
                    show_given_names(&state, &mut items);
                    state.terminals.clones.name_rows(&mut items);
                    serialize_items(&items, &data)
                }
                None => data,
            };
            let mut renderers = runner_launch_renderers(&state).await;
            renderers.move_in &= state.config.read().await.terminal.move_in();
            no_store(
                axum::Json(TermsList {
                    terms,
                    dropped_rows,
                    max_terms: facts.map(|(_, c)| c),
                    live_count: facts.map(|(l, _)| l),
                    restart_rev: state.terminals.restart.rev(),
                    clones: state.terminals.clones.to_show(),
                    renderers,
                })
                .into_response(),
            )
        }
        Ok(RunnerReply::Err { code, message }) => runner_err(&code, &message),
    }
}

/// The name a person gave the session of a terminal stands where its label is:
/// the session keeps it when it goes on in another terminal, and the pages show
/// one name. The runner's own label is not touched. Only a verified session, the
/// one that ran in it last where the terminal has ended; a row of a runner that
/// knows no label stays without one.
fn show_given_names(state: &KbHandles, items: &mut [TermItem]) {
    let names = state.session_names.seen();
    if names.is_empty() {
        return;
    }
    for item in items {
        if item.ended.is_none() && !item.extra.contains_key("label") {
            continue;
        }
        let silent = || state.live_registry.session_ignoring_silence(&item.id);
        let ended = item.ended.as_ref();
        let ended = || ended.and_then(|e| e.resume.resume_sid.clone());
        let session = item.session_id.clone().or_else(silent).or_else(ended);
        if let Some(name) = session.as_deref().and_then(|sid| names.of_live(sid)) {
            let name = serde_json::Value::from(name);
            item.extra.insert("label".to_string(), name);
        }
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
    /// FSR2: `"classic"` (the default) or `"fullscreen"`, Claude and omp.
    /// Parsed against the closed set below; never echoed back.
    renderer: Option<String>,
    /// `false`: start without the operator's rules for new sessions.
    rules: Option<bool>,
    /// The model a fresh session starts on; absent is the tool's own choice.
    model: Option<String>,
    /// The look of the page that asks. A runner from before it is not told.
    look: Option<Look>,
    /// `true`: leave the program on the theme it is set to, light or dark as
    /// that may be. Absent is `false`.
    own_theme: Option<bool>,
    /// The session this new one is started from: it takes nothing over from it.
    /// Kept by the daemon, never sent to the runner.
    started_from: Option<String>,
    /// Another way of a conversation: a copy of it up to one message, opened in a
    /// terminal of its own. See [`crate::terminal::way`].
    way_from: Option<way::WayFrom>,
    /// The id of the named group it starts in. Absent: where the session stands
    /// that it goes on from, else by project.
    group: Option<String>,
    /// `true`: start although the session runs already ("Go on here anyway").
    /// Absent is `false`: such a start is refused.
    second_copy: Option<bool>,
    /// The terminal this new one is started in place of, or as a copy of: it stands
    /// where that one does in the list. Only for a start that names no session.
    /// Kept by the daemon, never sent to the runner.
    place_of: Option<String>,
}

pub(crate) fn parse_harness(name: &str) -> Option<Harness> {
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

/// A launch that is no `POST /api/terms` ([`crate::terminal::timers`],
/// [`crate::terminal::ideas`]): the checks, the cap and the audit line of that
/// route, with `by` as who asked. The id of the new terminal, or the sentence it
/// would have answered with.
pub(crate) async fn launch_for(
    state: &Arc<KbHandles>,
    launch: &crate::terminal::launches::TermLaunch,
    by: &str,
) -> Result<String, String> {
    let body = serde_json::json!({
        "harness": launch.harness,
        "cwd": launch.cwd,
        "renderer": launch.renderer,
        "model": launch.model,
    });
    launch_as(state, &body.to_string(), by, true).await
}

/// [`launch_for`] for a session whose program ran outside kb and has ended: it
/// goes on in `cwd`, the folder it had there. No line of the log names it.
pub(crate) async fn launch_moved(
    state: &Arc<KbHandles>,
    harness: Harness,
    sid: &str,
    cwd: &str,
    look: (Option<Look>, Option<bool>),
    by: &str,
) -> Result<String, String> {
    let body = serde_json::json!({
        "harness": harness,
        "resume_sid": sid,
        "cwd": cwd,
        "look": look.0,
        "own_theme": look.1,
    });
    launch_as(state, &body.to_string(), by, false).await
}

/// [`launch_for`] with the whole body of a `POST /api/terms`, for a repository that
/// was fetched: no line of the log names its folder.
pub(crate) async fn launch_body_for(
    state: &Arc<KbHandles>,
    body: &serde_json::Value,
    by: &str,
) -> Result<String, String> {
    launch_as(state, &body.to_string(), by, false).await
}

async fn launch_as(
    state: &Arc<KbHandles>,
    body: &str,
    by: &str,
    name_folder: bool,
) -> Result<String, String> {
    let mut facts = LaunchFacts::default();
    let body = axum::body::Bytes::copy_from_slice(body.as_bytes());
    let (resp, outcome) = launch_admitted(state, &body, &mut facts).await;
    emit_audit(&audit_fields(
        facts.harness,
        facts.cwd.as_deref().filter(|_| name_folder),
        facts.resume_sid.as_deref(),
        by,
        outcome,
    ));
    let launched = resp.status().is_success();
    let answer = axum::body::to_bytes(resp.into_body(), MAX_BODY_BYTES).await;
    let answer: serde_json::Value = answer
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let field = |name: &str| answer[name].as_str().map(str::to_string);
    match field("id").filter(|_| launched) {
        Some(id) => Ok(id),
        None => Err(field("detail").unwrap_or_else(|| "The terminal did not start.".to_string())),
    }
}

/// Write the label of terminal `id`. Best-effort: a runner may be too old for it.
pub(crate) async fn name_terminal(state: &Arc<KbHandles>, id: &str, label: &str) {
    let req = RunnerRequest::SetMeta {
        id: id.to_string(),
        label: Some(label.to_string()),
        pinned: None,
    };
    if matches!(call(state, &req).await, Ok(RunnerReply::Ok { .. })) {
        crate::terminal::events::emit_row_changed(state, id);
    }
}

/// Of a terminal that is paused, or that the runner no longer holds, kb itself
/// keeps the label: the page lists it with that one, and it has it again when it
/// goes on.
pub(crate) async fn name_ended_terminal(state: &Arc<KbHandles>, session_id: &str, label: &str) {
    use kb_core::terminal_pause::ledger::{Kind, Row};
    let view = crate::terminal::pause::opened_view(state).await;
    let Some(rec) = view.by_session(session_id).filter(|r| r.is_ended()) else {
        return;
    };
    // The row that says whether it is kept on; this one says the label as well.
    let kind = if rec.keep { Kind::Keep } else { Kind::Unkeep };
    let mut row = Row::new(kind, &rec.term, chrono::Utc::now().timestamp());
    row.label = Some(label.to_string());
    match crate::terminal::pause::append(state, row).await {
        Ok(_) => crate::terminal::events::emit_row_changed(state, &rec.term),
        Err(e) => tracing::warn!(error = %e, "pause ledger label row not written"),
    }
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
    let mut parsed: LaunchBody = match serde_json::from_slice(body) {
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
    if let Some(sid) = &parsed.started_from {
        if !plain_token(sid) || parsed.resume_sid.is_some() || parsed.handoff_from.is_some() {
            return bad(bad_request(
                "started_from names one session, for a new session of its own",
            ));
        }
    }
    // FSR2: the renderer is a closed enum (`classic` | `fullscreen`) for
    // Claude and omp. A handoff into Claude always stays classic. `classic`
    // is forwarded as ABSENT so an older runner keeps working.
    let renderer_fwd = match parsed.renderer.as_deref() {
        None => None,
        Some(name) => {
            let Some(renderer) = Renderer::parse(name) else {
                return bad(bad_request("unknown renderer"));
            };
            if !Renderer::has_fullscreen(harness) {
                return bad(bad_request("renderer requires harness claude or omp"));
            }
            if parsed.handoff_from.is_some() && harness == Harness::Claude {
                return bad(bad_request("renderer excludes handoff_from to claude"));
            }
            Some(renderer).filter(|r| *r == Renderer::Fullscreen)
        }
    };
    if let Some(model) = &parsed.model {
        if !takes_model(harness, model) {
            return bad(bad_request(
                "model must be one name, for claude, codex, grok or omp",
            ));
        }
        if parsed.resume_sid.is_some() || parsed.handoff_from.is_some() {
            return bad(bad_request("a session that goes on keeps its model"));
        }
    }
    let goes_on = [
        &parsed.resume_sid,
        &parsed.handoff_from,
        &parsed.started_from,
    ];
    if parsed.way_from.is_some() && (goes_on.iter().any(|f| f.is_some()) || parsed.model.is_some())
    {
        return bad(bad_request(
            "way_from excludes resume_sid, handoff_from, started_from and model",
        ));
    }
    let bad_group = |id: &str| !crate::terminal::groups::is_group_id(id);
    if parsed.group.as_deref().is_some_and(bad_group) {
        return bad(bad_request("invalid group id"));
    }
    if parsed.place_of.as_deref().is_some_and(|t| !check_id(t)) {
        return bad(bad_request("invalid place_of"));
    }
    // HUBGUARD: `max_terms = 0` refuses every launch before the lock or the
    // runner is touched.
    let cap = state.config.read().await.terminal.max_terms();
    if cap == 0 {
        return (cap_refusal(0, 0), Outcome::RefusedCap);
    }
    let way = match parsed.way_from.take() {
        None => None,
        Some(from) => match way::for_launch(state, harness, from, parsed.cwd.clone()).await {
            way::Launch::New(new) => Some(new),
            way::Launch::Answer(resp) => {
                let outcome = match resp.status() {
                    s if s.is_success() => Outcome::Accepted,
                    s if s.is_server_error() => Outcome::RunnerError,
                    _ => Outcome::BadRequest,
                };
                return (resp, outcome);
            }
        },
    };
    if let Some(way) = &way {
        parsed.cwd = Some(way.cwd.clone());
        parsed.resume_sid = way.resume.clone();
        parsed.started_from = Some(way.from.clone());
        facts.cwd = parsed.cwd.clone();
        facts.resume_sid = parsed.resume_sid.clone();
    }
    let cwd = parsed.cwd.clone().unwrap_or_else(|| "/".to_string());
    let rules = if parsed.rules == Some(false) {
        None
    } else {
        crate::terminal::rules::for_launch(state, harness, &cwd).await
    };
    let look = crate::terminal::look::for_launch(state, parsed.look, parsed.own_theme).await;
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
        cwd,
        cols: parsed.cols,
        rows: parsed.rows,
        env: None,
        exit_keys: None,
        rules,
        model: parsed.model.clone(),
        look: look.map(|l| l.look),
        own_theme: look.is_some_and(|l| l.own_theme),
    };
    // Written down before it happens; a launch that cannot be written down goes
    // ahead all the same.
    let from = [
        (&parsed.handoff_from, LinkKind::Handover),
        (&parsed.started_from, LinkKind::Started),
    ];
    let from = from.into_iter().find_map(|(f, k)| Some((f.clone()?, k)));
    let planned = way.as_ref().and_then(|w| w.link.clone());
    let link = match from {
        // The copy of another way has its link already.
        _ if planned.is_some() => planned,
        Some((from, kind)) => {
            let act = session_links::Act {
                kind,
                by: LinkBy::You,
                from,
                harness: harness.as_str().to_string(),
            };
            session_links::plan(state, act).await.ok()
        }
        None => None,
    };
    let answer = launch_on_runner(state, &parsed, &req, cap, link.as_deref(), way.as_deref()).await;
    if let Some(link) = link.filter(|_| answer.1 != Outcome::Accepted) {
        session_links::failed(state, &link).await;
    }
    answer
}

/// Ask the runner, and tell everybody who has to know. `link`: the act this
/// launch is, for the record of which session came from which. `way`: it opens
/// another way of a conversation.
async fn launch_on_runner(
    state: &Arc<KbHandles>,
    parsed: &LaunchBody,
    req: &RunnerRequest,
    cap: u64,
    link: Option<&str>,
    way: Option<&way::NewWay>,
) -> (Response<Body>, Outcome) {
    // The session this start goes on with. A handoff to the tool that wrote the
    // session goes on with it too; to another tool it is a new one.
    let goes_on = parsed
        .resume_sid
        .as_deref()
        .or(parsed.handoff_from.as_deref());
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
                Some(items) => {
                    // What ended since the last list gives its place to this start.
                    let now = chrono::Utc::now().timestamp();
                    crate::terminal::open_terms::note_list(state, &data, now);
                    count_live(&items)
                }
                None => return (runner_bad_reply(), Outcome::RunnerError),
            },
        };
        if at_cap(live, cap) {
            return (cap_refusal(live, cap), Outcome::RefusedCap);
        }
        if let Some(sid) = goes_on.filter(|_| parsed.second_copy != Some(true)) {
            let tool = parsed.harness.as_str();
            let held = match way {
                // The copy was made for this start and nobody had it before.
                Some(_) => crate::terminal::holders::just_started(state, tool, sid).await,
                None => crate::terminal::holders::second_copy(state, tool, sid, None).await,
            };
            if let Some(held) = held {
                return (
                    crate::terminal::holders::refusal(held),
                    Outcome::RefusedRunning,
                );
            }
        }
        let launched = call(state, req).await;
        // Under the lock: the next start of the same session sees this one.
        if let (Some(sid), Ok(RunnerReply::Ok { data })) = (goes_on, &launched) {
            if let Some(id) = data.get("id").and_then(|v| v.as_str()) {
                crate::terminal::holders::note_start(state, &parsed.harness, sid, id);
            }
        }
        launched
    };
    match launched {
        Err(e) => (e, Outcome::RunnerError),
        Ok(RunnerReply::Ok { mut data }) => {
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
            let (cols, rows) = (dim("cols", parsed.cols, 120), dim("rows", parsed.rows, 40));
            if let Some(link) = link {
                session_links::opened_in(state, link, &new_id).await;
            }
            // Its place first, so the row of the new terminal never jumps.
            let placed = crate::terminal::groups::at_launch(
                state,
                &new_id,
                parsed.group.as_deref(),
                // A copy that was never open has no place: it takes the one of the
                // conversation.
                parsed.resume_sid.as_deref().filter(|_| way.is_none()),
                parsed
                    .handoff_from
                    .as_deref()
                    .or(parsed.started_from.as_deref()),
            )
            .await;
            if placed.is_err() {
                if let Some(answer) = data.as_object_mut() {
                    answer.insert("group_not_saved".to_string(), true.into());
                }
            }
            let copied = parsed.started_from.as_deref();
            let from = match (way, goes_on) {
                // A copy up to one message stands next to its origin.
                (None, Some(sid)) => Some((sid, order::Start::GoesOn)),
                _ => copied.map(|sid| (sid, order::Start::Beside)),
            };
            if let Some((sid, how)) = from {
                order::started(state, &new_id, sid, how).await;
            } else if let Some(of) = parsed.place_of.as_deref() {
                order::in_place(state, &new_id, of).await;
            }
            if let Some(way) = way {
                way.opened(state, &new_id, &mut data).await;
            }
            crate::terminal::events::emit_created(state, &new_id, &parsed.harness, cols, rows);
            (
                no_store((StatusCode::CREATED, axum::Json(data)).into_response()),
                Outcome::Accepted,
            )
        }
        Ok(RunnerReply::Err { code, message }) => {
            if way.is_some() && crate::terminal::pause::is_no_folder(&code, &message) {
                return (way::refuse(way::TermWayWhy::NoFolder), Outcome::BadRequest);
            }
            // A runner too old for this launch: a typed refusal instead of
            // a generic 400.
            let fullscreen = matches!(
                req,
                RunnerRequest::Launch {
                    renderer: Some(_),
                    ..
                }
            );
            if fullscreen && code == "bad-request" && runner_predates_renderer(&message) {
                return (renderer_unsupported(), Outcome::BadRequest);
            }
            if parsed.model.is_some() && code == "bad-request" && runner_predates_model(&message) {
                return (model_unsupported(), Outcome::BadRequest);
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
pub(crate) async fn terminal_exists(
    state: &Arc<KbHandles>,
    id: &str,
) -> Result<bool, Response<Body>> {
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
    mint_ticket(&state, &identity, &headers, &id, TicketFor::Terminal).await
}

/// The answer of a ticket route that let the caller in. `what` is what the
/// ticket opens.
pub(crate) async fn mint_ticket(
    state: &Arc<KbHandles>,
    identity: &Identity,
    headers: &axum::http::HeaderMap,
    id: &str,
    what: TicketFor,
) -> Response<Body> {
    // Presence is proven relay-first: the runner is the authority on
    // whether `id` exists.
    match terminal_exists(state, id).await {
        Err(e) => e,
        Ok(false) => not_found("no such terminal"),
        Ok(true) => ticket_of(state, identity, headers, id, id, what).await,
    }
}

/// A ticket for `what`, bound to `key`. Asks nobody whether that is there.
pub(crate) async fn ticket_of(
    state: &Arc<KbHandles>,
    identity: &Identity,
    headers: &axum::http::HeaderMap,
    id: &str,
    key: &str,
    what: TicketFor,
) -> Response<Body> {
    let ttl_secs = state.config.read().await.terminal.ticket_ttl_secs();
    match state.terminals.tickets.mint_for(
        what,
        key,
        &identity.user,
        Duration::from_secs(ttl_secs),
        Instant::now(),
    ) {
        Ok(token) => {
            let browser = browser_of(headers);
            state.terminals.tickets.name_browser(&token, browser);
            no_store(
                axum::Json(TicketResponse {
                    ticket: token,
                    expires_in: ttl_secs,
                    term: id.to_string(),
                })
                .into_response(),
            )
        }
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
    /// Nobody looks at the terminal: write only while it is free ([`not_free`]),
    /// else a 409 and nothing is written. The caller vouches that a `/` command
    /// opens no menu, so its Enter goes too.
    #[serde(default)]
    if_free: bool,
    /// T18: the panel's viewer id (the OSC 52 typing clock).
    #[serde(default)]
    viewer: Option<String>,
}

/// A text the operator typed less than this ago may still stand in the input
/// line. The same span keeps dispatch away under `draft_guard = "hold"`.
const LINE_HELD: Duration =
    Duration::from_secs(crate::dispatch_delivery::OPERATOR_QUIET_SECS as u64);

/// Why a text must not go into a terminal nobody looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NotFree {
    /// Whether its session asks something is not known.
    Unbound,
    /// It asks something.
    Blocked,
    /// A text may stand in its input line, to which this one would be added.
    JustTyped,
}

/// Whether terminal `id` takes a text unseen now; `None` when it does.
pub(crate) fn why_not_free(state: &KbHandles, id: &str) -> Option<NotFree> {
    let term_gate = state
        .live_registry
        .term_gate(id, chrono::Utc::now().timestamp());
    if term_gate.bound.is_none() {
        Some(NotFree::Unbound)
    } else if term_gate.blocked {
        Some(NotFree::Blocked)
    } else if state.terminals.operator_input.may_hold_text(id, LINE_HELD) {
        Some(NotFree::JustTyped)
    } else {
        None
    }
}

/// [`why_not_free`] as the refusal.
fn not_free(state: &KbHandles, id: &str) -> Option<Response<Body>> {
    let (urn, detail) = match why_not_free(state, id)? {
        NotFree::Unbound => (
            crate::terminal::gate::ERR_TERM_UNBOUND,
            "no session is bound to this terminal: nothing was written",
        ),
        NotFree::Blocked => (
            crate::terminal::gate::ERR_TERM_BLOCKED,
            "the bound session is blocked: nothing was written",
        ),
        NotFree::JustTyped => (
            crate::terminal::gate::ERR_TERM_JUST_TYPED,
            "somebody just typed in the terminal: nothing was written",
        ),
    };
    Some(not_sent(urn, detail))
}

/// What came of a text the daemon wrote by itself ([`send_unseen`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unseen {
    /// The text and its Enter went.
    Sent,
    /// The text stands in the input line; its Enter was refused.
    Written,
    /// No clear answer: it may have been sent, or stand in the input line.
    Unsure,
    /// The runner refused the text, so nothing was written. `gone`: it does not
    /// know the terminal any more.
    Refused { gone: bool },
}

/// The paste and the Enter of a `paste` with `enter` and `if_free`, for the
/// daemon's own sending ([`crate::terminal::when_done`],
/// [`crate::terminal::timers`]). The caller has waited for `turn`, opened the hidden client and asked [`why_not_free`].
pub(crate) async fn send_unseen(
    state: &Arc<KbHandles>,
    id: &str,
    text: String,
    turn: tokio::sync::OwnedMutexGuard<()>,
) -> Unseen {
    let how = EnterHow {
        if_free: true,
        command: text.starts_with('/'),
        no_turn: starts_no_turn(state, id, &text),
    };
    let req = RunnerRequest::Paste {
        id: id.to_string(),
        viewer: SPA_VIEWER.to_string(),
        text,
    };
    let pasted = call_operator_input(state, id, &req).await;
    drop(turn);
    let data = match pasted {
        Err(_) => return Unseen::Unsure,
        Ok(RunnerReply::Err { code, message }) => {
            // A refusal comes before anything is written; a failure on the
            // host may come after.
            if !runner_err_parts(&code, &message).0.is_client_error() {
                return Unseen::Unsure;
            }
            return Unseen::Refused {
                gone: matches!(code.as_str(), "not-found" | "no-session"),
            };
        }
        Ok(RunnerReply::Ok { data }) => data,
    };
    let reply = paste_then_enter(state, id, data, how).await;
    match reply.enter_error {
        None => Unseen::Sent,
        Some(e) if e.status == StatusCode::CONFLICT.as_u16() => Unseen::Written,
        Some(_) => Unseen::Unsure,
    }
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
    let Some(turn) = state.terminals.input_turns.wait(&id).await else {
        return runner_down();
    };
    ensure_spa_viewer(&state, &id).await;
    // Right before the paste and within the turn: opening the viewer can take a
    // moment, and another request may have typed while this one waited.
    if parsed.if_free {
        asks::settle(&state, &id).await;
        if let Some(refusal) = not_free(&state, &id) {
            return refusal;
        }
    }
    let how = EnterHow {
        if_free: parsed.if_free,
        command: parsed.text.starts_with('/'),
        no_turn: starts_no_turn(&state, &id, &parsed.text),
    };
    let req = RunnerRequest::Paste {
        id: id.clone(),
        viewer: SPA_VIEWER.to_string(),
        text: parsed.text,
    };
    let sent = call_operator_input(&state, &id, &req).await;
    drop(turn);
    match sent {
        Err(e) => e,
        Ok(reply) => {
            notify_typed(&state, &id, typed_by.as_deref(), &reply).await;
            match reply {
                RunnerReply::Ok { data } if parsed.enter => {
                    let reply = paste_then_enter(&state, &id, data, how).await;
                    no_store(axum::Json(reply).into_response())
                }
                reply => relay(reply),
            }
        }
    }
}

/// What the Enter after a paste must know of it.
#[derive(Clone, Copy)]
struct EnterHow {
    if_free: bool,
    /// The text is a `/` command.
    command: bool,
    /// One that no turn follows.
    no_turn: bool,
}

/// The Enter half of a paste-with-enter: the same gates as `POST …/enter`
/// (a blocked bound session, then the runner's paste-only / quiet / cap
/// guards), but a refusal is reported inside the answer instead of failing
/// the request, since the paste already landed.
///
/// The screen of an agent that works never stands still, so the runner's wait
/// for a quiet pane ends without an Enter. It then goes as the named key,
/// unless the session asks by then: when the bound session is in a turn
/// ([`LiveState::Working`] or [`LiveState::Stalled`]), and with `if_free`,
/// where nobody is there to press an Enter that was held back.
async fn paste_then_enter(
    state: &Arc<KbHandles>,
    id: &str,
    paste: serde_json::Value,
    how: EnterHow,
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
    let asks = || {
        state
            .live_registry
            .term_gate(id, chrono::Utc::now().timestamp())
            .blocked
    };
    let blocked = || {
        refused(
            StatusCode::CONFLICT,
            crate::terminal::gate::ERR_TERM_BLOCKED,
            "the bound session is blocked".to_string(),
        )
    };
    if asks() {
        asks::settle(state, id).await;
        if asks() {
            return blocked();
        }
    }
    let began = Instant::now();
    let req = RunnerRequest::Enter {
        id: id.to_string(),
        viewer: SPA_VIEWER.to_string(),
        blocked: false,
        from_composer: !(how.if_free && how.command),
    };
    let mut reply = call(state, &req).await;
    let in_turn = || {
        let gate = state
            .live_registry
            .term_gate(id, chrono::Utc::now().timestamp());
        matches!(gate.state, Some(LiveState::Working | LiveState::Stalled))
    };
    if matches!(&reply, Ok(RunnerReply::Err { code, .. }) if code == "busy")
        && (how.if_free || in_turn())
    {
        // Right before the key: a question may have come during the wait.
        if asks() {
            asks::settle(state, id).await;
            if asks() {
                return blocked();
            }
        }
        let req = RunnerRequest::Keys {
            id: id.to_string(),
            viewer: SPA_VIEWER.to_string(),
            input: crate::terminal::wire::KeyInput::Named {
                named: vec!["Enter".to_string()],
            },
        };
        reply = call(state, &req).await;
    }
    match reply {
        Ok(RunnerReply::Ok { .. }) => {
            state.terminals.operator_input.entered(id, began);
            if let Some(svc) = state.dispatch_start.current() {
                svc.line_entered(id);
            }
            // Its turn begins before any beat says so: a message that waits
            // for the end of a turn must not follow right behind it.
            let now = chrono::Utc::now().timestamp();
            if let Some(sid) = state.live_registry.term_gate(id, now).bound {
                state.terminals.when_done.sending_into(&sid, how.no_turn);
            }
            PasteEnterReply {
                paste: paste.clone(),
                entered: true,
                enter_error: None,
            }
        }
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
    // Before the blocked check, so that it still sees the state after the
    // keys ahead of this Enter.
    let Some(turn) = state.terminals.input_turns.wait(&id).await else {
        return runner_down();
    };
    // What was asked may have its answer: the screen says so before a beat does.
    asks::settle(&state, &id).await;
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
    // The runner holds an Enter until the screen is quiet: a Ctrl-C must get
    // past it.
    drop(turn);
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
    /// The token of the prompt these keys answer, from the read that showed
    /// it: they go only while that prompt is on the screen. Absent = the keys
    /// are for whatever is there.
    #[serde(default)]
    prompt: Option<String>,
}

/// A refusal of an answer: nothing was sent.
fn not_sent(urn: &'static str, detail: &str) -> Response<Body> {
    no_store(Problem::response(
        urn,
        StatusCode::CONFLICT,
        "Conflict",
        detail.to_string(),
    ))
}

/// A writer that holds the terminal waits this long for its screen.
const SCREEN_READ: Duration = Duration::from_secs(5);

/// The screen of terminal `id` as text, for a writer that has to see it and
/// lets nobody else answer meanwhile. `None` when it cannot be read.
pub(crate) async fn screen_text(state: &Arc<KbHandles>, id: &str) -> Option<String> {
    screen_within(state, id, SCREEN_READ).await
}

/// [`screen_text`] for a caller that waits for `limit` at most.
pub(crate) async fn screen_within(
    state: &Arc<KbHandles>,
    id: &str,
    limit: Duration,
) -> Option<String> {
    let read = RunnerRequest::Read { id: id.to_string() };
    match tokio::time::timeout(limit, call(state, &read)).await {
        Ok(Ok(RunnerReply::Ok { data })) => data.get("text")?.as_str().map(str::to_string),
        _ => None,
    }
}

/// The prompt on `screen` while the session in terminal `id` reports that it
/// asks: what else looks like one on a screen is not offered for an answer.
fn asked_on(state: &KbHandles, id: &str, screen: &str) -> Result<ask::Prompt, ask::Unseen> {
    let now = chrono::Utc::now().timestamp();
    match state.live_registry.session_for_term(id, now) {
        Some((row, _, _)) if row.blocked => ask::find(
            &row.harness,
            row.request.as_ref(),
            row.blocked_since_unix,
            screen,
        ),
        _ => Err(ask::Unseen::Nothing),
    }
}

/// Whether the agent in terminal `id` shows that it asks nothing: the box one
/// types in is there, and no prompt. Of omp only its reports say so.
fn is_over(
    state: &KbHandles,
    id: &str,
    found: &Result<ask::Prompt, ask::Unseen>,
    screen: &str,
) -> bool {
    let now = chrono::Utc::now().timestamp();
    let row = state.live_registry.session_for_term(id, now);
    matches!(found, Err(ask::Unseen::Nothing))
        && row.is_some_and(|(row, _, _)| row.harness == "claude")
        && ask::at_input_box(screen)
        && matches!(
            ask::find("claude", None, None, screen),
            Err(ask::Unseen::Nothing)
        )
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
    let Some(turn) = state.terminals.input_turns.wait(&id).await else {
        return runner_down();
    };
    ensure_spa_viewer(&state, &id).await;
    // The lock is held from the read of the screen until the keys are written.
    let mut answering = match parsed.prompt {
        None => None,
        Some(shown) => {
            let mut last = state.terminals.answers.hold(&id).await;
            let (began, began_ms) = (Instant::now(), chrono::Utc::now().timestamp_millis());
            let Some(screen) = screen_text(&state, &id).await else {
                return not_sent(
                    crate::terminal::gate::ERR_TERM_SCREEN_UNREAD,
                    "the screen could not be read: nothing was sent",
                );
            };
            let found = asked_on(&state, &id, &screen);
            last.saw(&found, began);
            if is_over(&state, &id, &found, &screen) {
                drop(last);
                asks::settle_from(&state, &id, began_ms, Some(screen)).await;
                return not_sent(
                    crate::terminal::gate::ERR_TERM_PROMPT_ANSWERED,
                    "this question was answered already: nothing was sent",
                );
            }
            let Some(prompt) = found.ok().filter(|now| now.token == shown) else {
                return not_sent(
                    crate::terminal::gate::ERR_TERM_PROMPT_CHANGED,
                    "the question changed since it was shown: nothing was sent",
                );
            };
            if !prompt.takes(&parsed.keys) {
                return not_sent(
                    crate::terminal::gate::ERR_TERM_PROMPT_ABRIDGED,
                    "the terminal shows only a part of the command: nothing was sent",
                );
            }
            if last.was_for(&shown) {
                return not_sent(
                    crate::terminal::gate::ERR_TERM_PROMPT_ANSWERED,
                    "this question was answered already: nothing was sent",
                );
            }
            if state
                .terminals
                .operator_input
                .typed_within(&id, ask::JUST_TYPED)
            {
                return not_sent(
                    crate::terminal::gate::ERR_TERM_JUST_TYPED,
                    "somebody just typed in the terminal: nothing was sent",
                );
            }
            last.note(shown);
            Some(last)
        }
    };
    let req = RunnerRequest::Keys {
        id: id.clone(),
        viewer: SPA_VIEWER.to_string(),
        input: crate::terminal::wire::KeyInput::Named { named: parsed.keys },
    };
    let sent = call_operator_input(&state, &id, &req).await;
    // Without any reply the runner may have written them before it went away.
    if let (Some(last), Ok(RunnerReply::Err { .. })) = (answering.as_mut(), &sent) {
        last.forget();
    }
    drop(answering);
    drop(turn);
    match sent {
        Err(e) => e,
        Ok(reply) => {
            notify_typed(&state, &id, typed_by.as_deref(), &reply).await;
            relay(reply)
        }
    }
}

// -------------------------------------------------------------- kill

/// BPH-A4: the kill route's one query parameter. `only=stale` asks for a
/// reap-only removal; any other value is a 400, and no parameter is the
/// plain kill, byte-identical to before.
#[derive(Debug, Default, Deserialize)]
pub struct KillParams {
    #[serde(default)]
    only: Option<String>,
}

pub async fn kill(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
    axum::extract::Query(params): axum::extract::Query<KillParams>,
    body: axum::body::Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !check_id(&id) {
        return bad_request("invalid terminal id");
    }
    let reap_only = match params.only.as_deref() {
        None => false,
        Some("stale") => true,
        Some(_) => return bad_request("`only` must be `stale`"),
    };
    // Kill takes no client body: anything sent is ignored, but the
    // 256 KiB ceiling still applies so the shape stays uniform with
    // the other POSTs (spec §5 common rules).
    if body.len() > MAX_BODY_BYTES {
        return payload_too_large("request body over 256 KiB");
    }
    let req = if reap_only {
        RunnerRequest::Reap { id: id.clone() }
    } else {
        RunnerRequest::Kill {
            id: id.clone(),
            grace_secs: None,
        }
    };
    // BPH-S2: an ended or paused id the pause ledger knows is removed from it
    // once the runner no longer holds it, or the ledger would bring the row
    // back (and a ledger-only row after a reboot has nothing to reap, so the
    // runner answers `not-found` and the ledger is still the thing to clear).
    let had_ended_record = crate::terminal::pause::opened_view(&state)
        .await
        .get(&id)
        .is_some_and(|r| r.is_ended());
    let reply = match call(&state, &req).await {
        Err(e) => return e,
        Ok(reply) => reply,
    };
    if reap_only {
        // An old runner knows no `reap` op. Refuse: a fall back to `kill`
        // would end a terminal that may be alive.
        if let RunnerReply::Err { code, message } = &reply {
            if code == "bad-request" && message.contains(REAP_UNKNOWN_OP) {
                return no_store(Problem::response(
                    ERR_TERMINAL_REAP_UNSUPPORTED,
                    StatusCode::CONFLICT,
                    "Conflict",
                    "the terminal runner is older than this server and cannot remove a stale entry safely; update the runner"
                        .to_string(),
                ));
            }
        }
    }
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
        match crate::terminal::pause::append(&state, row).await {
            Err(e) => {
                tracing::warn!(error = %e, term = %id, "pause ledger remove row not written");
            }
            // Only the ledger knew it (a restart of the machine took its
            // holder): the row was all there was to remove, and it is gone.
            Ok(_) if matches!(reply, RunnerReply::Err { .. }) => {
                crate::terminal::events::emit_row_changed(&state, &id);
                return relay(RunnerReply::Ok {
                    data: serde_json::json!({}),
                });
            }
            Ok(_) => {}
        }
    }
    if reap_only {
        if matches!(reply, RunnerReply::Ok { .. }) {
            // The leftovers are gone: the same `term.ended` a stale kill
            // emits. No viewer exists for a holder that did not answer.
            state.terminals.pause.open.note_end(&id);
            crate::terminal::events::emit_ended(&state, &id, None);
        }
        return relay(reply);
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
        state.terminals.pause.open.note_end(&id);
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

// ------------------------------------------------------------ label and pin

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MetaBody {
    /// Absent leaves the label as it is; `null` or an empty one clears it.
    #[serde(default, deserialize_with = "super::lists::double_option")]
    label: Option<Option<String>>,
    /// Absent leaves the pin as it is.
    #[serde(default)]
    pinned: Option<bool>,
    /// `true` with `label`: a person renames it, so the session that has the
    /// terminal now gets the name too. Absent where a page only carries a label
    /// from one terminal to another.
    #[serde(default)]
    name_session: bool,
}

/// What an older runner's `bad-request` says to the `set_meta` op (serde's
/// unknown-variant wording, pinned in kb-term like [`EXISTS_UNKNOWN_OP`]).
const SET_META_UNKNOWN_OP: &str = "unknown variant `set_meta`";

/// `PATCH /api/terms/{id}`: write the label and the pin. The runner keeps
/// them with the terminal and cleans the label, so the answer is what it
/// kept; the daemon tells the open pages to read the list again. With
/// `name_session` the name is also that of the session the terminal is bound to
/// (verified), or had last when it has ended, and stays when the terminal is gone
/// ([`crate::session_names`]);
/// the answer then says in `session_named` whether it was kept. The label is the
/// operator's text and is never logged.
pub async fn set_meta(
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
    let parsed: MetaBody = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return bad_request("malformed label and pin body"),
    };
    if parsed.label.is_none() && parsed.pinned.is_none() {
        return bad_request("nothing to change: send `label` or `pinned`");
    }
    let label = parsed.label.map(Option::unwrap_or_default);
    let asked = label.as_deref().filter(|_| parsed.name_session);
    let mut session = state.live_registry.session_ignoring_silence(&id);
    let mut ended = false;
    if session.is_none() && asked.is_some() {
        let view = crate::terminal::pause::opened_view(&state).await;
        let last = view.get(&id).filter(|r| r.is_ended());
        session = last.and_then(|r| r.session_id.clone());
        ended = session.is_some();
    }
    let naming = match asked.zip(session.clone()) {
        // Before the runner: a name that is refused changes nothing.
        Some((label, session)) => match crate::session_names::checked(label) {
            Ok(name) => Some((session, name)),
            Err(e) => return no_store(e.response()),
        },
        None => None,
    };
    let req = RunnerRequest::SetMeta {
        id: id.clone(),
        label,
        pinned: parsed.pinned,
    };
    match call(&state, &req).await {
        Err(e) => e,
        Ok(RunnerReply::Err { code, message })
            if code == "bad-request" && message.contains(SET_META_UNKNOWN_OP) =>
        {
            no_store(Problem::response(
                ERR_TERMINAL_RUNNER_TOO_OLD,
                StatusCode::CONFLICT,
                "Conflict",
                "update kb-termd".to_string(),
            ))
        }
        Ok(mut reply) => {
            // One that is paused has no holder to keep a label, and is listed
            // under the name of its session.
            let gone = matches!(&reply, RunnerReply::Err { code, .. }
                if matches!(code.as_str(), "not-found" | "no-session"));
            if gone && ended && naming.is_some() && parsed.pinned.is_none() {
                let data = serde_json::json!({ "label": null, "pinned": false });
                reply = RunnerReply::Ok { data };
            }
            if let RunnerReply::Ok { data } = &mut reply {
                let named = match naming {
                    Some((session, name)) => {
                        if ended {
                            let label = name.as_deref().unwrap_or_default();
                            name_ended_terminal(&state, &session, label).await;
                        }
                        let put = crate::session_names::put(&state, &session, name, &identity.user);
                        Some(put.await.is_ok())
                    }
                    None => None,
                };
                meta_answer(data, named, session.as_deref(), &state.session_names.seen());
                crate::terminal::events::emit_row_changed(&state, &id);
            }
            relay(reply)
        }
    }
}

/// What the runner kept, as the list shows it ([`show_given_names`]).
fn meta_answer(
    data: &mut serde_json::Value,
    named: Option<bool>,
    session: Option<&str>,
    names: &crate::session_names::GivenNames,
) {
    let Some(data) = data.as_object_mut() else {
        return;
    };
    if let Some(name) = session.and_then(|sid| names.of_live(sid)) {
        data.insert("label".to_string(), name.into());
    }
    if let Some(named) = named {
        data.insert("session_named".to_string(), named.into());
    }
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
        owner: WEB_GRID_OWNER.to_string(),
        // Not forced: the runner's precedence (`grid::decide_take`) lets the
        // web owner take over a local attach WITHOUT force, while a foreign
        // non-local owner still surfaces grid-owned (409).
        force: false,
    };
    match call(&state, &req).await {
        Err(e) => e,
        Ok(reply) => {
            notify_typed(&state, &id, typed_by.as_deref(), &reply).await;
            if matches!(reply, RunnerReply::Ok { .. })
                && state
                    .terminals
                    .grid_browsers
                    .took(&id, browser_of(&headers))
            {
                // The new size reaches the pages with the stream; whose it is does not.
                crate::terminal::events::emit_row_changed(&state, &id);
            }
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
    let (began, began_ms) = (Instant::now(), chrono::Utc::now().timestamp_millis());
    match call(&state, &RunnerRequest::Read { id: id.clone() }).await {
        Err(e) => e,
        Ok(RunnerReply::Ok { mut data }) => {
            // What a key that answers has to name (`KeysBody::prompt`).
            let text = data.get("text").and_then(|t| t.as_str());
            let mut found = asked_on(&state, &id, text.unwrap_or_default());
            state.terminals.answers.saw(&id, &found, began);
            // A page that reads this shows it beside how the session stands: an
            // answered question is over before the answer goes out.
            if let Some(text) = text {
                asks::settle_from(&state, &id, began_ms, Some(text.to_string())).await;
                found = asked_on(&state, &id, text);
            }
            if let Some(reply) = data.as_object_mut() {
                let cut = matches!(found, Err(ask::Unseen::Cut));
                reply.insert("prompt_cut".to_string(), serde_json::json!(cut));
                reply.insert("prompt".to_string(), serde_json::json!(found.ok()));
            }
            relay(RunnerReply::Ok { data })
        }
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
    // grid it took through `take-size`.
    let req = RunnerRequest::ReleaseSize {
        id: id.clone(),
        owner: WEB_GRID_OWNER.to_string(),
    };
    match call(&state, &req).await {
        Err(e) => e,
        Ok(reply) => {
            if matches!(reply, RunnerReply::Ok { .. }) {
                state.terminals.grid_browsers.forget_holder(&id);
            }
            relay(reply)
        }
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

    /// The main folder names a terminal, a declared project before it; what the
    /// runner calls a project is never taken.
    #[test]
    fn a_terminal_in_a_copy_is_named_by_its_main_folder() {
        use kb_core::sessions::{ProjectDef, ProjectRule};
        let place =
            serde_json::json!({"main": "/w/My_App", "root": "/copies/login", "copy": "login"});
        let row = |cwd: &str, place: serde_json::Value| -> TermItem {
            let mut row = one_item();
            row["cwd"] = cwd.into();
            row["project"] = "from-the-runner".into();
            row["project_slug"] = "from-the-runner".into();
            row["place"] = place;
            serde_json::from_value(row).unwrap()
        };
        let mut items = vec![
            row("/copies/login", place),
            // The ledger alone still has this one; a list said it before.
            row("/copies/login", serde_json::Value::Null),
            row("/tmp/notes", serde_json::json!({"main": null})),
            // A runner that says nothing, and one that says something else.
            row("/tmp/old", serde_json::Value::Null),
            row("/tmp/odd", serde_json::json!("here")),
        ];
        let places = crate::terminal::places::Places::default();
        places.note(&items);
        let named = |items: &[TermItem]| -> Vec<(Option<String>, Option<String>)> {
            let of = |i: &TermItem| (i.project.clone(), i.project_slug.clone());
            items.iter().map(of).collect()
        };
        let both = |id: &str, slug: &str| (Some(id.to_string()), Some(slug.to_string()));

        name_projects(&mut items, &ProjectRule::default(), &places);
        let app = both("my-app", "my-app");
        let none = (None, None);
        let notes = both("notes", "notes");
        let want = [app.clone(), app, notes, none.clone(), none];
        assert_eq!(named(&items), want);
        let copy = |i: &TermItem| i.place.as_ref().and_then(|p| p.copy.clone());
        assert_eq!(copy(&items[1]).as_deref(), Some("login"));
        assert!(items[4].place.is_none());

        let declared = ProjectDef {
            id: "shop".to_string(),
            roots: vec!["/w/My_App".to_string()],
            ..ProjectDef::default()
        };
        let rule = ProjectRule::new(vec![declared], Vec::new());
        name_projects(&mut items, &rule, &places);
        assert_eq!(named(&items)[..1], [both("shop", "my-app")]);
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

    /// A daemon with a runner whose terminal shows `screen` (`None`: it cannot
    /// be read) and answers every other call with ok, and what it was asked.
    struct Rig {
        /// Set: the screen never stands still, so an Enter is refused as busy.
        moving: Arc<std::sync::atomic::AtomicBool>,
        /// Set: the runner refuses every key.
        refusing: Arc<std::sync::atomic::AtomicBool>,
        /// Set: the session of this daemon asks as soon as the runner is
        /// asked for an Enter.
        asks_on_enter: Arc<std::sync::Mutex<Option<Arc<KbHandles>>>>,
        _tmp: tempfile::TempDir,
        state: Arc<KbHandles>,
        screen: Arc<std::sync::Mutex<Option<String>>>,
        seen: Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
    }

    impl Rig {
        fn shows(&self, screen: &str) {
            *self.screen.lock().unwrap() = Some(screen.to_string());
        }

        /// The key names the runner was asked to write, one entry per call.
        fn written(&self) -> Vec<serde_json::Value> {
            self.seen
                .lock()
                .unwrap()
                .iter()
                .filter(|v| v["op"] == "keys")
                .map(|v| v["input"]["named"].clone())
                .collect()
        }

        fn asks_now(&self) -> bool {
            let now = chrono::Utc::now().timestamp();
            let gate = self.state.live_registry.term_gate("abcd1234", now);
            gate.blocked
        }

        /// The reads of the screen so far.
        fn reads(&self) -> usize {
            let seen = self.seen.lock().unwrap();
            seen.iter().filter(|v| v["op"] == "read").count()
        }

        /// Nobody typed there for a while.
        fn is_quiet(&self) {
            self.state.terminals.operator_input.forget("abcd1234");
        }

        /// The prompt the read route hands out.
        async fn prompt(&self) -> serde_json::Value {
            self.shown().await["prompt"].clone()
        }

        /// What the read route answers.
        async fn shown(&self) -> serde_json::Value {
            let (identity, headers) = operator(&self.state);
            let resp = read(
                State(self.state.clone()),
                identity,
                headers,
                Path("abcd1234".to_string()),
            )
            .await;
            assert_eq!(resp.status(), StatusCode::OK);
            let body: serde_json::Value = serde_json::from_str(&text_of(resp).await).unwrap();
            assert!(body["text"].is_string(), "{body}");
            body
        }

        async fn token(&self) -> String {
            let prompt = self.prompt().await;
            prompt["token"].as_str().expect("a prompt").to_string()
        }

        /// One message for a terminal nobody looks at.
        async fn say(&self, text: &str) -> (StatusCode, serde_json::Value) {
            self.post_paste(serde_json::json!({"text": text, "enter": true, "if_free": true}))
                .await
        }

        /// The composer's Send: somebody looks at the terminal.
        async fn send(&self, text: &str) -> (StatusCode, serde_json::Value) {
            self.post_paste(serde_json::json!({"text": text, "enter": true}))
                .await
        }

        async fn post_paste(&self, body: serde_json::Value) -> (StatusCode, serde_json::Value) {
            let (identity, headers) = operator(&self.state);
            let resp = paste(
                State(self.state.clone()),
                identity,
                headers,
                Path("abcd1234".to_string()),
                axum::body::Bytes::from(body.to_string()),
            )
            .await;
            let status = resp.status();
            (status, serde_json::from_str(&text_of(resp).await).unwrap())
        }

        /// The calls that write to the terminal, in order.
        fn writes(&self) -> Vec<String> {
            self.seen
                .lock()
                .unwrap()
                .iter()
                .filter_map(|v| v["op"].as_str())
                .filter(|op| matches!(*op, "paste" | "enter" | "keys"))
                .map(str::to_string)
                .collect()
        }

        /// Nothing goes to the terminal, for the reason `urn`.
        async fn keeps_out(&self, urn: &str) {
            let before = self.writes();
            let (status, body) = self.say("start it in parallel").await;
            assert_eq!(status, StatusCode::CONFLICT, "{body}");
            assert_eq!(body["type"], format!("urn:kb:errors:{urn}"), "{body}");
            assert!(!body.to_string().contains("parallel"), "{body}");
            assert_eq!(self.writes(), before);
        }

        async fn press(&self, key: &str, token: Option<&str>) -> (StatusCode, String) {
            let mut body = serde_json::json!({"keys": [key]});
            if let Some(token) = token {
                body["prompt"] = serde_json::json!(token);
            }
            let (identity, headers) = operator(&self.state);
            let resp = keys(
                State(self.state.clone()),
                identity,
                headers,
                Path("abcd1234".to_string()),
                axum::body::Bytes::from(body.to_string()),
            )
            .await;
            (resp.status(), text_of(resp).await)
        }

        /// Nothing goes for `token`, for the reason `urn`, which does not
        /// repeat the screen.
        async fn refuses(&self, key: &str, token: &str, urn: &str) {
            let before = self.written().len();
            let (status, body) = self.press(key, Some(token)).await;
            assert_eq!(status, StatusCode::CONFLICT, "{body}");
            assert!(body.contains(urn), "{body}");
            assert!(
                !body.contains("cargo") && !body.contains("rm -rf"),
                "{body}"
            );
            assert_eq!(self.written().len(), before);
        }
    }

    fn operator(state: &KbHandles) -> (Extension<Identity>, axum::http::HeaderMap) {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(header::ORIGIN, state.origin.parent_origin.parse().unwrap());
        headers.insert("x-kb-intent", "terminal".parse().unwrap());
        let identity = Identity {
            user: "u".to_string(),
            source: crate::middleware::IdentitySource::Loopback,
        };
        (Extension(identity), headers)
    }

    async fn text_of(resp: Response<Body>) -> String {
        let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    async fn rig() -> Rig {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        let tmp = tempfile::tempdir().unwrap();
        let paths = Arc::new(kb_core::paths::KbPaths::rooted_at(tmp.path(), "tans"));
        let state = Arc::new(KbHandles::new("tans".into(), paths, chrono::Utc::now()));
        let sock = tmp.path().join("r.sock");
        {
            let mut cfg = state.config.write().await;
            cfg.terminal.enabled = Some(true);
            cfg.terminal.runner_socket = Some(sock.clone());
        }
        let listener = tokio::net::UnixListener::bind(&sock).unwrap();
        let screen = Arc::new(std::sync::Mutex::new(None::<String>));
        let seen = Arc::new(std::sync::Mutex::new(Vec::<serde_json::Value>::new()));
        let refusing = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let moving = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (shown, log) = (screen.clone(), seen.clone());
        let (busy, moves) = (refusing.clone(), moving.clone());
        let asks_on_enter = Arc::new(std::sync::Mutex::new(None::<Arc<KbHandles>>));
        let asking = asks_on_enter.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let (shown, log) = (shown.clone(), log.clone());
                let (busy, moves) = (busy.clone(), moves.clone());
                let asking = asking.clone();
                tokio::spawn(async move {
                    let mut reader = tokio::io::BufReader::new(stream);
                    let mut line = String::new();
                    let _ = reader.read_line(&mut line).await;
                    let req: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
                    let is_read = req["op"] == "read";
                    if req["op"] == "enter" {
                        if let Some(state) = asking.lock().unwrap().as_deref() {
                            reports(state, "claude", chrono::Utc::now().timestamp());
                        }
                    }
                    // The runner's own gate, which comes before its wait: the
                    // composer's Enter never follows a `/` or `@` paste.
                    let paste_only = req["op"] == "enter"
                        && req["from_composer"] == true
                        && log
                            .lock()
                            .unwrap()
                            .iter()
                            .rfind(|v| v["op"] == "paste")
                            .and_then(|v| v["text"].as_str())
                            .is_some_and(|t| t.starts_with(['/', '@']));
                    let refused = match req["op"].as_str() {
                        Some("keys") => busy.load(std::sync::atomic::Ordering::SeqCst),
                        Some("enter") => moves.load(std::sync::atomic::Ordering::SeqCst),
                        _ => false,
                    };
                    log.lock().unwrap().push(req);
                    let text = shown.lock().unwrap().clone();
                    let reply = match (is_read, text) {
                        _ if paste_only => {
                            serde_json::json!({"status": "err", "code": "paste-only", "message": "the last paste was paste-only"})
                        }
                        (true, Some(text)) => {
                            serde_json::json!({"status": "ok", "data": {"text": text, "truncated": false}})
                        }
                        (true, None) => {
                            serde_json::json!({"status": "err", "code": "tmux-failed", "message": "no pane"})
                        }
                        (false, _) if refused => {
                            serde_json::json!({"status": "err", "code": "busy", "message": "the pane is busy"})
                        }
                        (false, _) => serde_json::json!({"status": "ok", "data": {}}),
                    };
                    let mut stream = reader.into_inner();
                    let _ = stream.write_all(format!("{reply}\n").as_bytes()).await;
                });
            }
        });
        Rig {
            asks_on_enter,
            moving,
            refusing,
            _tmp: tmp,
            state,
            screen,
            seen,
        }
    }

    /// The session in `abcd1234` reports at `at` that it asks for a permission.
    fn reports(state: &KbHandles, harness: &str, at: i64) {
        use crate::live_registry::{BlockEffect, LiveRow, ToolUpdate};
        let row = LiveRow {
            session_id: "s1".to_string(),
            harness: harness.to_string(),
            holder: kb_core::sessions::live::Holder::Agent,
            last_activity_unix: at,
            lease_secs: 900,
            host: None,
            pid: None,
            cwd: None,
            model: None,
            title: None,
            last_line: None,
            blocked: true,
            detail_reason: None,
            blocked_tool: Some("Bash".to_string()),
            blocked_since_unix: None,
            touched_unix: at,
            touches: std::collections::VecDeque::new(),
            tool_update: ToolUpdate::Keep,
            last_tool: None,
            background: None,
            background_known: false,
            term: Some("abcd1234".to_string()),
            term_bound_unix: None,
            claimed_since_unix: None,
            status: None,
            request: kb_core::sessions::live::BlockedRequest::from_wire(&serde_json::json!({
                "kind": "permission", "tool": "Bash", "summary": "cargo test",
            })),
            first_prompt: None,
            told: None,
            asks: Default::default(),
        };
        state
            .live_registry
            .record_beat_term(row, at, BlockEffect::Set, true);
    }

    /// The same session reports that it asks nothing (any more).
    fn works(state: &KbHandles, at: i64) {
        works_as(state, "claude", at);
    }

    /// Its turn has ended: the operator has the word.
    fn idles(state: &KbHandles, at: i64) {
        use crate::live_registry::BlockEffect;
        works(state, at);
        let (mut row, _, _) = state
            .live_registry
            .session_for_term("abcd1234", at)
            .expect("a bound session");
        row.holder = kb_core::sessions::live::Holder::Human;
        state
            .live_registry
            .record_beat_term(row, at, BlockEffect::Clear, false);
    }

    fn works_as(state: &KbHandles, harness: &str, at: i64) {
        use crate::live_registry::BlockEffect;
        reports(state, harness, at);
        let (row, _, _) = state
            .live_registry
            .session_for_term("abcd1234", at)
            .expect("a bound session");
        state
            .live_registry
            .record_beat_term(row, at, BlockEffect::Clear, false);
    }

    #[tokio::test]
    async fn a_text_for_an_unseen_terminal_is_written_only_while_it_is_free() {
        let rig = rig().await;
        let now = chrono::Utc::now().timestamp();
        // Nobody knows whether it asks.
        rig.keeps_out("term-unbound").await;
        reports(&rig.state, "claude", now);
        rig.keeps_out("term-blocked").await;
        works(&rig.state, now);
        // The key bar; a browser's keyboard stamps the same book.
        assert_eq!(rig.press("Down", None).await.0, StatusCode::OK);
        rig.keeps_out("term-just-typed").await;
        rig.is_quiet();
        let before = rig.writes().len();
        let (status, body) = rig.say("start it in parallel").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["entered"], true, "{body}");
        assert_eq!(rig.writes()[before..], ["paste", "enter"]);
        // That Enter left the line empty: the next message need not wait.
        assert_eq!(rig.say("and use the CI").await.0, StatusCode::OK);
        assert_eq!(rig.press("Down", None).await.0, StatusCode::OK);
        rig.keeps_out("term-just-typed").await;
    }

    /// A text without its Enter stands in the input line, also when it did not
    /// come from the keyboard of a browser.
    #[tokio::test]
    async fn what_the_composer_leaves_in_the_line_is_known() {
        let rig = rig().await;
        works(&rig.state, chrono::Utc::now().timestamp());
        let typed = &rig.state.terminals.operator_input;
        assert_eq!(rig.say("start it in parallel").await.0, StatusCode::OK);
        assert!(!typed.holds_line("abcd1234"), "its Enter went too");
        assert_eq!(rig.press("Down", None).await.0, StatusCode::OK);
        assert!(!typed.holds_line("abcd1234"));
        assert_eq!(rig.press("Slash", None).await.0, StatusCode::OK);
        assert!(typed.holds_line("abcd1234"));
        assert_eq!(rig.press("Enter", None).await.0, StatusCode::OK);
        assert!(!typed.holds_line("abcd1234"));
        // Of a dialog, the key that answers it is not text.
        reports(&rig.state, "claude", chrono::Utc::now().timestamp());
        assert_eq!(rig.press("1", None).await.0, StatusCode::OK);
        assert!(!typed.holds_line("abcd1234"));
    }

    /// The runner gives no Enter to a screen that keeps moving, and the text
    /// would be left in the line of every agent that works.
    #[tokio::test]
    async fn the_enter_reaches_an_agent_whose_screen_never_stands_still() {
        let rig = rig().await;
        works(&rig.state, chrono::Utc::now().timestamp());
        rig.moving.store(true, std::sync::atomic::Ordering::SeqCst);
        let (status, body) = rig.say("start it in parallel").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["entered"], true, "{body}");
        assert_eq!(rig.writes(), ["paste", "enter", "keys"]);
        assert_eq!(rig.written(), vec![serde_json::json!(["Enter"])]);
    }

    /// The message field of a page: without this the message is left in the
    /// line of every agent that works.
    #[tokio::test]
    async fn the_composer_enter_reaches_an_agent_that_works() {
        for harness in ["claude", "omp"] {
            let rig = rig().await;
            let now = chrono::Utc::now().timestamp();
            works_as(&rig.state, harness, now);
            rig.moving.store(true, std::sync::atomic::Ordering::SeqCst);
            let (status, body) = rig.send("start it in parallel").await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(body["entered"], true, "{harness}: {body}");
            assert_eq!(rig.writes(), ["paste", "enter", "keys"]);
            assert_eq!(rig.written(), vec![serde_json::json!(["Enter"])]);
        }
    }

    /// A screen that moves with no turn behind it may be anything.
    #[tokio::test]
    async fn the_composer_enter_is_held_back_without_a_turn() {
        let now = chrono::Utc::now().timestamp();
        for bound in [false, true] {
            let rig = rig().await;
            if bound {
                idles(&rig.state, now);
            }
            rig.moving.store(true, std::sync::atomic::Ordering::SeqCst);
            let (status, body) = rig.send("start it in parallel").await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(body["entered"], false, "bound {bound}: {body}");
            assert_eq!(
                body["enter_error"]["type"], "urn:kb:errors:terminal-conflict",
                "{body}"
            );
            assert_eq!(body["enter_error"]["detail"], "the pane is busy", "{body}");
            assert_eq!(rig.writes(), ["paste", "enter"]);
        }
    }

    #[tokio::test]
    async fn the_composer_enter_answers_no_question() {
        let rig = rig().await;
        let now = chrono::Utc::now().timestamp();
        works(&rig.state, now);
        reports(&rig.state, "claude", now);
        rig.moving.store(true, std::sync::atomic::Ordering::SeqCst);
        let (status, body) = rig.send("start it in parallel").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["entered"], false, "{body}");
        assert_eq!(
            body["enter_error"]["type"], "urn:kb:errors:term-blocked",
            "{body}"
        );
        assert_eq!(rig.writes(), ["paste"]);
    }

    /// The question comes while the runner waits for a quiet pane.
    #[tokio::test]
    async fn a_question_that_comes_during_the_wait_gets_no_key() {
        let rig = rig().await;
        let now = chrono::Utc::now().timestamp();
        works(&rig.state, now);
        rig.moving.store(true, std::sync::atomic::Ordering::SeqCst);
        *rig.asks_on_enter.lock().unwrap() = Some(rig.state.clone());
        let (status, body) = rig.send("start it in parallel").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["entered"], false, "{body}");
        assert_eq!(
            body["enter_error"]["type"], "urn:kb:errors:term-blocked",
            "{body}"
        );
        assert_eq!(rig.writes(), ["paste", "enter"]);
    }

    #[tokio::test]
    async fn a_command_from_the_composer_still_answers_paste_only() {
        let rig = rig().await;
        works(&rig.state, chrono::Utc::now().timestamp());
        rig.moving.store(true, std::sync::atomic::Ordering::SeqCst);
        let (status, body) = rig.send("/compact").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["entered"], false, "{body}");
        assert_eq!(
            body["enter_error"]["detail"], "the last paste was paste-only",
            "{body}"
        );
        assert_eq!(rig.writes(), ["paste", "enter"]);
    }

    #[tokio::test]
    async fn a_command_for_an_unseen_terminal_is_entered_and_a_file_list_is_not() {
        for (text, from_composer) in [("/compact", false), ("@notes", true), ("go on", true)] {
            // A terminal of its own: right after an Enter it takes no message.
            let rig = rig().await;
            works(&rig.state, chrono::Utc::now().timestamp());
            let (status, body) = rig.say(text).await;
            assert_eq!(status, StatusCode::OK, "{text}: {body}");
            let seen = rig.seen.lock().unwrap();
            let enter = seen.iter().rfind(|v| v["op"] == "enter").unwrap();
            assert_eq!(enter["from_composer"], from_composer, "{text}");
        }
    }

    /// Claude asks about `command`.
    fn asks(command: &str) -> String {
        format!(
            "done\n{}\n Bash command\n   {command}\n Do you want to proceed?\n \u{276f} 1. Yes\n   2. No\n\n Esc to cancel\n",
            "\u{2500}".repeat(40)
        )
    }

    /// Claude runs what was approved: the box one types in is back.
    fn runs(command: &str) -> String {
        let rule = "\u{2500}".repeat(40);
        format!("Bash({command})\n  Running\n{rule}\n\u{276f} \n{rule}\n  esc to interrupt\n")
    }

    /// Wait up to `limit` until the row says `asks`.
    async fn row_says(rig: &Rig, asks: bool, limit: Duration) {
        let end = Instant::now() + limit;
        while rig.asks_now() != asks {
            assert!(Instant::now() < end, "the row never said asks={asks}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn asks_row(rig: &Rig) -> crate::live_registry::LiveRow {
        rig.state.live_registry.row_of("s1").expect("a row")
    }

    async fn until_seen(rig: &Rig) {
        let end = Instant::now() + Duration::from_secs(5);
        while !asks_row(rig).asks.open()[0].seen_on_screen {
            assert!(Instant::now() < end, "nobody looked at the prompt");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn enters(rig: &Rig) -> StatusCode {
        let (identity, headers) = operator(&rig.state);
        let id = Path("abcd1234".to_string());
        let body = axum::body::Bytes::from("{}");
        enter(State(rig.state.clone()), identity, headers, id, body)
            .await
            .status()
    }

    /// The approved command runs for an hour, and no hook speaks before its end.
    #[tokio::test]
    async fn an_approved_question_is_over_in_two_seconds_wherever_it_was_answered() {
        for host in [false, true] {
            let rig = rig().await;
            let mut events = rig.state.bus.subscribe();
            reports(&rig.state, "claude", chrono::Utc::now().timestamp());
            rig.shows(&asks("cargo test"));
            let task = asks::spawn_task(rig.state.clone());
            until_seen(&rig).await;
            assert!(rig.asks_now(), "a prompt that is there is open");
            rig.shows(&runs("cargo test"));
            if !host {
                rig.state.terminals.asks.typed("abcd1234");
            }
            row_says(&rig, false, Duration::from_secs(2)).await;
            let mut told = Vec::new();
            while let Ok(e) = events.try_recv() {
                if e.type_ == "session.state" {
                    told.push(e.payload.clone());
                }
            }
            let last = told.last().expect("the pages are told");
            assert_eq!(last["blocked"], false, "{last}");
            assert!(!serde_json::json!(told).to_string().contains("cargo"));
            rig.state.shutdown.send_replace(true);
            task.await.unwrap();
        }
    }

    #[tokio::test]
    async fn an_enter_goes_through_once_the_screen_says_that_the_question_is_over() {
        let rig = rig().await;
        reports(&rig.state, "claude", chrono::Utc::now().timestamp());
        rig.shows(&asks("cargo test"));
        assert_eq!(enters(&rig).await, StatusCode::CONFLICT);
        assert!(rig.writes().is_empty());
        rig.shows(&runs("cargo test"));
        assert_eq!(enters(&rig).await, StatusCode::OK);
        assert_eq!(rig.writes(), ["enter"]);
        assert!(!rig.asks_now());
    }

    #[tokio::test]
    async fn a_read_tells_of_the_answer_before_it_shows_the_screen() {
        let rig = rig().await;
        // Never seen, and old enough to have been drawn.
        reports(&rig.state, "claude", chrono::Utc::now().timestamp() - 10);
        rig.shows(&runs("cargo test"));
        assert!(rig.prompt().await.is_null());
        assert!(!rig.asks_now());
    }

    #[tokio::test]
    async fn one_look_alone_closes_nothing() {
        let rig = rig().await;
        reports(&rig.state, "claude", chrono::Utc::now().timestamp() - 10);
        // Between two frames the input box flashed up.
        rig.shows(&asks("cargo test"));
        let began = chrono::Utc::now().timestamp_millis();
        asks::settle_from(&rig.state, "abcd1234", began, Some(runs("cargo test"))).await;
        assert_eq!(rig.reads(), 1, "it looked again");
        assert!(rig.asks_now());
        // The second look did not come.
        *rig.screen.lock().unwrap() = None;
        asks::settle_from(&rig.state, "abcd1234", began, Some(runs("cargo test"))).await;
        assert!(rig.asks_now());
    }

    #[tokio::test]
    async fn a_look_from_before_the_question_does_not_close_it() {
        let rig = rig().await;
        rig.shows(&runs("cargo test"));
        let now = chrono::Utc::now().timestamp();
        reports(&rig.state, "claude", now);
        let before = now * 1000 - 5_000;
        asks::settle_from(&rig.state, "abcd1234", before, Some(runs("cargo test"))).await;
        assert!(rig.asks_now());
        assert_eq!(rig.reads(), 0, "it could prove nothing");
    }

    /// The transcript view of Claude, or an editor, in the place of the prompt.
    #[tokio::test]
    async fn a_view_that_hides_the_prompt_closes_nothing_and_kb_says_that_it_is_unsure() {
        let rig = rig().await;
        reports(&rig.state, "claude", chrono::Utc::now().timestamp() - 60);
        rig.shows("  Showing detailed transcript\n  ctrl+o to toggle\n");
        let task = asks::spawn_task(rig.state.clone());
        let end = Instant::now() + Duration::from_secs(10);
        while !asks_row(&rig).asks.unsure() {
            assert!(rig.asks_now());
            assert!(Instant::now() < end, "kb never said that it is unsure");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(rig.asks_now());
        // The prompt is back: sure again, and the same question.
        let since = asks_row(&rig).blocked_since_unix;
        rig.shows(&asks("cargo test"));
        let end = Instant::now() + Duration::from_secs(5);
        while asks_row(&rig).asks.unsure() {
            assert!(Instant::now() < end, "kb stayed unsure");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(asks_row(&rig).blocked_since_unix, since);
        rig.state.shutdown.send_replace(true);
        task.await.unwrap();
    }

    /// The hook of the daemon waits before the dialog: no prompt is no answer.
    #[tokio::test]
    async fn a_question_the_daemon_holds_is_not_closed_by_the_screen() {
        let rig = rig().await;
        reports(&rig.state, "claude", chrono::Utc::now().timestamp() - 10);
        rig.shows(&runs("cargo test"));
        let book = &rig.state.terminals.asks;
        book.hold("s1", chrono::Utc::now().timestamp_millis() + 60_000);
        assert!(rig.prompt().await.is_null());
        assert_eq!(enters(&rig).await, StatusCode::CONFLICT);
        assert!(rig.asks_now());
        // Its hook gave up, and the dialog has a moment to be drawn.
        book.gave_up("s1");
        rig.prompt().await;
        assert!(rig.asks_now());
        // It has its answer: nothing holds it.
        book.release("s1");
        rig.prompt().await;
        assert!(!rig.asks_now());
    }

    /// Claude keeps a dialog back while somebody types in the input line, and
    /// that of a background agent while its permission hook waits: the input
    /// box is no answer to a question nobody has seen.
    #[tokio::test]
    async fn a_question_that_was_not_drawn_yet_is_not_closed_by_the_input_box() {
        let rig = rig().await;
        let now = chrono::Utc::now().timestamp();
        reports(&rig.state, "claude", now - 10);
        rig.shows(&runs("cargo test"));
        let typed = &rig.state.terminals.operator_input;
        typed.stamp("abcd1234", now);
        rig.prompt().await;
        assert!(rig.asks_now(), "somebody types");
        rig.is_quiet();

        let perms = &rig.state.dispatch_start.perms;
        perms.put_waiting("d-1", "s1", "cargo test", now);
        rig.prompt().await;
        assert!(rig.asks_now(), "its card waits on the board");
        // Another command is another question, and a hook that is gone holds
        // nothing back.
        perms.put_waiting("d-1", "s1", "ls", now);
        perms.put_waiting("d-2", "s1", "cargo test", now - 60);
        rig.prompt().await;
        assert!(!rig.asks_now());
    }

    /// Once its prompt was seen, neither puts the end of a question off.
    #[tokio::test]
    async fn a_question_that_was_seen_is_over_while_somebody_types_on() {
        let rig = rig().await;
        let now = chrono::Utc::now().timestamp();
        reports(&rig.state, "claude", now);
        rig.shows(&asks("cargo test"));
        rig.prompt().await;
        rig.shows(&runs("cargo test"));
        rig.state.terminals.operator_input.stamp("abcd1234", now);
        let perms = &rig.state.dispatch_start.perms;
        perms.put_waiting("d-1", "s1", "cargo test", now);
        rig.prompt().await;
        assert!(!rig.asks_now());
    }

    #[tokio::test]
    async fn no_screen_is_read_when_nobody_asks_nor_for_omp() {
        for harness in ["claude", "omp"] {
            let rig = rig().await;
            rig.shows(&runs("cargo test"));
            let now = chrono::Utc::now().timestamp();
            let omp = harness == "omp";
            if omp {
                reports(&rig.state, harness, now - 600);
            } else {
                works(&rig.state, now);
            }
            let task = asks::spawn_task(rig.state.clone());
            rig.state.terminals.asks.typed("abcd1234");
            rig.state.terminals.asks.wake();
            tokio::time::sleep(Duration::from_millis(1_500)).await;
            assert_eq!(rig.reads(), 0, "{harness}");
            assert_eq!(rig.asks_now(), omp, "omp tells of the answer itself");
            assert!(!asks_row(&rig).asks.unsure());
            rig.state.shutdown.send_replace(true);
            task.await.unwrap();
        }
    }

    #[tokio::test]
    async fn a_question_nobody_can_see_becomes_unsure_and_stays_open() {
        let rig = rig().await;
        reports(&rig.state, "codex", chrono::Utc::now().timestamp() - 40);
        let task = asks::spawn_task(rig.state.clone());
        let end = Instant::now() + Duration::from_secs(5);
        while !asks_row(&rig).asks.unsure() {
            assert!(Instant::now() < end, "kb never said that it is unsure");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(rig.asks_now());
        assert_eq!(rig.reads(), 0);
        rig.state.shutdown.send_replace(true);
        task.await.unwrap();
    }

    #[tokio::test]
    async fn a_key_answers_the_prompt_it_was_read_from() {
        let rig = rig().await;
        reports(&rig.state, "claude", chrono::Utc::now().timestamp());
        rig.shows(&asks("cargo test"));
        let prompt = rig.prompt().await;
        assert_eq!(prompt["lines"][1], "   cargo test");
        assert_eq!(prompt["lines"][4], "   2. No");
        let (status, body) = rig.press("1", prompt["token"].as_str()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(rig.written(), vec![serde_json::json!(["1"])]);
    }

    /// Claude reports nothing when a question is answered: until the approved
    /// tool has ended the session still says that it asks.
    #[tokio::test]
    async fn an_answered_question_whose_block_has_not_cleared_takes_no_key() {
        let rig = rig().await;
        reports(&rig.state, "claude", chrono::Utc::now().timestamp());
        rig.shows(&asks("cargo test"));
        let token = rig.token().await;
        // Answered at the keyboard: Esc would interrupt the turn now.
        rig.shows(&runs("cargo test"));
        for key in ["Esc", "1"] {
            rig.refuses(key, &token, "term-prompt-answered").await;
            assert!(!rig.asks_now(), "the row knows it too");
        }
        assert!(rig.prompt().await.is_null());
        // The next question gets its own token.
        rig.shows(&asks("rm -rf build"));
        rig.refuses("1", &token, "term-prompt-changed").await;
        reports(&rig.state, "claude", chrono::Utc::now().timestamp());
        assert_ne!(rig.token().await, token);
    }

    /// omp asks to approve `what`, with `on` marked.
    fn approval(what: &str, on: &str) -> String {
        let bar = "\u{2500}".repeat(20);
        let row = |o: &str| {
            let mark = if o == on { '\u{276f}' } else { ' ' };
            format!("\u{2502} {mark} {o} \u{2502}\n")
        };
        format!(
            "\u{256d}{bar}\u{256e}\n\u{2502} Bash: {what} \u{2502}\n{}{}\u{2570}{bar}\u{256f}\n",
            row("Approve"),
            row("Deny")
        )
    }

    #[tokio::test]
    async fn enter_goes_to_no_other_prompt_that_marks_the_same_word() {
        let rig = rig().await;
        reports(&rig.state, "omp", chrono::Utc::now().timestamp());
        rig.shows(&approval("cargo test", "Approve"));
        let token = rig.token().await;
        for now in [
            approval("rm -rf build", "Approve"),
            approval("cargo test", "Deny"),
        ] {
            rig.shows(&now);
            rig.refuses("Enter", &token, "term-prompt-changed").await;
        }
        rig.shows(&approval("cargo test", "Approve"));
        let (status, body) = rig.press("Enter", Some(&token)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    /// The screen a key was typed on is not the one the program goes on with:
    /// the prompt it answered is still drawn, or its mark has moved.
    #[tokio::test]
    async fn no_answer_goes_right_after_somebody_typed() {
        let rig = rig().await;
        reports(&rig.state, "claude", chrono::Utc::now().timestamp());
        rig.shows(&asks("cargo test"));
        let token = rig.token().await;
        // The key bar; a browser's keyboard stamps the same book.
        assert_eq!(rig.press("Down", None).await.0, StatusCode::OK);
        rig.refuses("1", &token, "term-just-typed").await;
        rig.is_quiet();
        let (status, body) = rig.press("1", Some(&token)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    #[tokio::test]
    async fn a_prompt_that_does_not_fit_on_the_screen_is_named_and_gets_no_token() {
        let rig = rig().await;
        reports(&rig.state, "claude", chrono::Utc::now().timestamp());
        let whole = asks("cargo test");
        rig.shows(&whole);
        assert_eq!(rig.shown().await["prompt_cut"], false);
        let token = rig.token().await;
        let (_, topless) = whole.split_once("Bash command\n").unwrap();
        rig.shows(topless);
        let shown = rig.shown().await;
        assert_eq!(shown["prompt_cut"], true);
        assert!(shown["prompt"].is_null(), "{shown}");
        rig.refuses("1", &token, "term-prompt-changed").await;
    }

    #[tokio::test]
    async fn a_command_the_program_abridged_can_only_be_refused() {
        let rig = rig().await;
        reports(&rig.state, "omp", chrono::Utc::now().timestamp());
        rig.shows(&approval("python3 - <<'PY' \u{2026}", "Approve"));
        let prompt = rig.prompt().await;
        assert_eq!(prompt["abridged"], true);
        let token = prompt["token"].as_str().unwrap();
        rig.refuses("Enter", token, "term-prompt-abridged").await;
        let (status, body) = rig.press("Esc", Some(token)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    /// The agent asks the very same thing twice in a row.
    #[tokio::test]
    async fn once_a_read_saw_the_answered_prompt_gone_the_same_words_can_be_answered() {
        let rig = rig().await;
        reports(&rig.state, "claude", chrono::Utc::now().timestamp());
        rig.shows(&asks("cargo test"));
        let token = rig.token().await;
        assert_eq!(rig.press("1", Some(&token)).await.0, StatusCode::OK);
        rig.is_quiet();
        assert_eq!(rig.token().await, token);
        rig.refuses("1", &token, "term-prompt-answered").await;
        rig.shows(&runs("cargo test"));
        assert!(rig.prompt().await.is_null());
        reports(&rig.state, "claude", chrono::Utc::now().timestamp());
        rig.shows(&asks("cargo test"));
        let (status, body) = rig.press("1", Some(&token)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    /// Claude reports one prompt twice, seconds apart.
    #[tokio::test]
    async fn the_second_report_of_a_prompt_neither_changes_nor_reopens_it() {
        let rig = rig().await;
        let at = chrono::Utc::now().timestamp();
        reports(&rig.state, "claude", at - 1);
        rig.shows(&asks("cargo test"));
        let token = rig.token().await;
        reports(&rig.state, "claude", at);
        assert_eq!(rig.token().await, token);
        let (status, body) = rig.press("1", Some(&token)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        // The report that comes after the answer, before the program drew it...
        reports(&rig.state, "claude", at);
        rig.refuses("1", &token, "term-prompt-answered").await;
        // ... and after.
        rig.shows(&runs("cargo test"));
        rig.refuses("1", &token, "term-prompt-answered").await;
        assert!(!rig.asks_now());
    }

    #[tokio::test]
    async fn of_two_answers_at_once_one_is_written() {
        let rig = rig().await;
        reports(&rig.state, "claude", chrono::Utc::now().timestamp());
        rig.shows(&asks("cargo test"));
        let token = rig.token().await;
        let (a, b) = tokio::join!(rig.press("1", Some(&token)), rig.press("Esc", Some(&token)));
        let (sent, refused) = if a.0 == StatusCode::OK {
            (a, b)
        } else {
            (b, a)
        };
        assert_eq!(sent.0, StatusCode::OK, "{}", sent.1);
        assert_eq!(refused.0, StatusCode::CONFLICT);
        assert!(refused.1.contains("term-prompt-answered"), "{}", refused.1);
        assert_eq!(rig.written().len(), 1);
    }

    #[tokio::test]
    async fn an_answer_the_runner_refused_can_be_given_again() {
        let rig = rig().await;
        reports(&rig.state, "claude", chrono::Utc::now().timestamp());
        rig.shows(&asks("cargo test"));
        let token = rig.token().await;
        rig.refusing
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let (status, body) = rig.press("1", Some(&token)).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(body.contains("terminal-conflict"), "{body}");
        rig.refusing
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let (status, body) = rig.press("1", Some(&token)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    #[tokio::test]
    async fn nothing_goes_when_the_screen_cannot_be_read_or_nobody_asks() {
        let rig = rig().await;
        rig.shows(&asks("cargo test"));
        // The screen looks like a prompt, and no session says that it asks.
        assert!(rig.prompt().await.is_null());
        reports(&rig.state, "claude", chrono::Utc::now().timestamp());
        let token = rig.token().await;
        *rig.screen.lock().unwrap() = None;
        rig.refuses("1", &token, "term-screen-unread").await;
        assert!(rig.written().is_empty());
    }

    /// The key bar, and a page from before the token.
    #[tokio::test]
    async fn keys_that_name_no_prompt_go_as_before_and_read_nothing() {
        let rig = rig().await;
        reports(&rig.state, "claude", chrono::Utc::now().timestamp());
        rig.shows(&runs("cargo test"));
        for _ in 0..2 {
            let (status, body) = rig.press("Enter", None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
        assert_eq!(rig.written().len(), 2);
        assert!(rig.seen.lock().unwrap().iter().all(|v| v["op"] != "read"));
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
            "not-stale",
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
