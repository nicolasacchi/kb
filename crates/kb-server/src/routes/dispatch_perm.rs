//! kbt2 DISP42 (sessctl unit U4.2) -- the Claude permission hook, per-time
//! approval.
//!
//! Claude's `PermissionRequest` hook (`plugins/kb-memory/hooks/kb-perm.sh`)
//! asks the daemon whether the operator allows ONE tool call; the daemon
//! queues a permission card in Needs you; the operator taps Allow once or
//! Deny (with an optional short message the model reads); the hook prints
//! the decision JSON. The native dialog shows at the same time and the
//! human wins that race: the hook is then an orphan, so the poll answers
//! `gone` once the request can no longer be answered here.
//!
//! Routes (all under `/api/dispatch`):
//!
//! - `POST /perm {session_id, tool_name, tool_input}` -> `202 {id, state}`
//!   and `GET /perm/{id}?session_id=` -> `{state, message?}`: the hook's two
//!   calls. LOOPBACK-ONLY, hard (the hook runs on the daemon's host), the
//!   caller is always a CLAIMED agent session and never the operator, and
//!   the whole pair is a bodiless 404 unless `[dispatch] enabled` AND
//!   `[dispatch] permission_hook` are on.
//! - `POST /{id}/perm-decision {decision, tool, args_sha, message?}`: the
//!   OPERATOR's decision, behind the terminal-tier gate like approve/deny.
//!   Compare-and-set: the act must still be `pending-operator` and `{id,
//!   tool, args_sha}` must equal the stored row, else 409 `stale-block`.
//! - `POST /{id}/permit {decision, session_id?}`: an AGENT may propose a
//!   decision. It never decides: it appends a second pending-operator row
//!   naming the agent, and the operator resolves it (or not) with
//!   `perm-decision` on that proposal id. No standing grant.
//!
//! Ledger shape: one `answer` row per request, `consent: operator`, `from`
//! the claimed session, `answers{tool, args_scrubbed, args_sha}` (the
//! argument is the Bash command, the file path of a file tool, or a capped
//! one-line summary; it is scrubbed through the secrets floor FIRST and then
//! capped, so a cut can never leave a token prefix). `reason: permission`
//! marks the row. Every permission row carries `answers`, which is the
//! marker the 90-day rotation ruling applies to (see the PR for what the
//! ledger still lacks to delete them).
//!
//! What the card shows is not always what would run, and the operator decides
//! on the card. So [`shown_arg`] also says ([`Marks`]) when the secrets scrub
//! changed the text (allow is then refused here: the native dialog shows the
//! whole call), when a file tool's input names more than one place to act on
//! (all of them are shown and no rule matches), and when the text held
//! invisible characters (they are spelled out). The card and the rules read
//! the argument through one selector, [`direct_arg`].
//!
//! Memory only ([`PermStore`], `Debug` prints lengths): the operator's deny
//! message, the decision the poll will answer, the marks of the shown text,
//! and whether the session's registry row was seen blocked. Nothing is pasted
//! anywhere and the delivery service never sees a permission text.
//!
//! The rule seam: [`perm_rule_verdict`] is consulted AFTER the pause,
//! hands-off and rate checks and BEFORE the pending row is appended. DISP43
//! fills it from the operator's standing rules (`dispatch_rules`): a rule hit
//! answers the hook's FIRST poll at once and the ledger names the rule (an
//! approve/deny row with `rule_id` and `reason: "rule"`). The match runs on
//! the RAW argument held in memory ([`raw_arg_for`]), never on the scrubbed
//! text, and never when the argument was cut by the caps.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::Extension;
use kb_core::dispatch::{
    derive_state, Actor, Consent, DerivedState, DispatchLedger, FromKind, Kind, NewAnswers, NewRow,
    OutcomeState, Row, Strength, Target, PENDING_EXPIRY_SECS,
};
use kb_core::invisible::is_format_char;
use kb_core::session_scrub::{scrub_transcript, ScrubOptions};
use kb_core::sessions::live::{scrub_line_opt, REQUEST_ASKED_BY_MAX_CHARS};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::dispatch_delivery::{AuditCtx, PolicyView};
use crate::dispatch_rules as drules;
use crate::live_asks::{AskKey, AskWhich, OpenAsk};
use crate::middleware::Identity;
use crate::routes::dispatch_claim::{
    agent, open_ledger, preflight, rate_check, rate_check_where, ADMIT_SEAM,
};
use crate::routes::dispatch_ops::{operator_gate, OpsWire};
use crate::routes::dispatch_send::act_id_ok;
use crate::routes::dispatch_start::{
    append_blocking, bad_request, bodiless_404, ensure_service, internal_problem, marker_id_ok,
    no_store_json, problem, read_rows, ERR_DISPATCH_PAUSED,
};
use crate::state::KbHandles;

/// Bytes of the argument kept on the row and on the wire.
pub(crate) const ARG_CAP: usize = 2000;
/// Bytes of the argument an operator's read gets ([`whole_arg`]): held in
/// memory for as long as the request waits, never in the ledger.
const WHOLE_CAP: usize = 64 * 1024;
/// No hook cuts a value it sends to fewer characters than this. Claude's hook
/// marks each value it cut; omp's says only that it cut something.
const HOOK_CUT_MIN: usize = 290;
/// The tool name omp's hook posts a plan review under.
const PLAN_REVIEW: &str = "plan_review";
/// The visible marker on an argument the caller or the daemon cut.
const TRUNC_MARK: &str = "...[truncated]";
/// Bytes of the one-line summary of an unknown tool's arguments.
const SUMMARY_CAP: usize = 200;
/// Characters of the operator's deny message.
const MESSAGE_CAP: usize = 200;
/// Longest accepted tool name.
const TOOL_MAX: usize = 128;
/// Request bodies of the operator route are tiny.
const DECISION_BODY_MAX: usize = 8 * 1024;
/// Entries the store may hold; a flood is refused, never evicted.
const STORE_CAP: usize = 256;
/// Seconds an entry outlives its request (the hook's deadline is far shorter).
const ENTRY_TTL_SECS: i64 = 900;
/// The marker reason of a permission row.
pub(crate) const PERM_REASON: &str = "permission";

const ERR_STALE_BLOCK: &str = "urn:kb:errors:stale-block";
const ERR_HANDS_OFF: &str = "urn:kb:errors:hands-off";
const ERR_UNKNOWN_ACT: &str = "urn:kb:errors:dispatch-unknown";
const ERR_SELF_DIRECTION: &str = "urn:kb:errors:self-direction";
const ERR_QUEUE_FULL: &str = "urn:kb:errors:queue-full";
const ERR_DUPLICATE: &str = "urn:kb:errors:duplicate";
const ERR_EXPIRED: &str = "urn:kb:errors:expired";
const ERR_NOT_PENDING: &str = "urn:kb:errors:dispatch-not-pending";
const ERR_SESSION_REQUIRED: &str = "urn:kb:errors:session-required";
const ERR_TEXT_REDACTED: &str = "urn:kb:errors:text-redacted";

/// The hook's default wait and its clamp, in seconds (the hook sends the
/// wait it will use; a missing or wild value falls back inside the clamp).
const HOOK_WAIT_DEFAULT: u64 = 120;
const HOOK_WAIT_MIN: u64 = 5;
const HOOK_WAIT_MAX: u64 = 300;
/// A request outlives the hook's wait by this much, then the daemon closes
/// it itself: a killed hook cannot leave a live card behind.
const GRACE_SECS: u64 = 10;

/// Seconds after the request when the daemon expires it, given the wait the
/// hook announced.
pub(crate) fn expiry_after(wait_secs: Option<u64>) -> u64 {
    wait_secs
        .unwrap_or(HOOK_WAIT_DEFAULT)
        .clamp(HOOK_WAIT_MIN, HOOK_WAIT_MAX)
        + GRACE_SECS
}

// ---------------------------------------------------------------------------
// The rule seam (DISP43)
// ---------------------------------------------------------------------------

/// What a standing rule decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuleVerdict {
    Allow,
    Deny,
}

/// The rule that answered a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RuleHit {
    pub verdict: RuleVerdict,
    /// The create row's id (`d-N`).
    pub rule_id: String,
    /// The rule's note (the deny message), as stored (already scrubbed).
    pub note: String,
    /// The operator who created the rule.
    pub created_by: String,
}

/// The consultation point, taken through a trait object so a test can prove
/// it runs before the pending row exists.
pub(crate) trait PermRules: Send + Sync {
    fn verdict(
        &self,
        rows: &[Row],
        ctx: &drules::Ctx<'_>,
        tool: &str,
        arg: &drules::ArgInput<'_>,
        now: i64,
    ) -> Option<RuleHit>;
}

/// The production seam.
pub(crate) struct NoRules;

impl PermRules for NoRules {
    fn verdict(
        &self,
        rows: &[Row],
        ctx: &drules::Ctx<'_>,
        tool: &str,
        arg: &drules::ArgInput<'_>,
        now: i64,
    ) -> Option<RuleHit> {
        perm_rule_verdict(rows, ctx, tool, arg, now)
    }
}

/// The ONE named place a standing rule is looked up: the active rules are
/// derived from `rows` and `now` on every call (a revoke is effective on the
/// very next request), a matching deny wins over any allow.
pub(crate) fn perm_rule_verdict(
    rows: &[Row],
    ctx: &drules::Ctx<'_>,
    tool: &str,
    arg: &drules::ArgInput<'_>,
    now: i64,
) -> Option<RuleHit> {
    let recs = drules::records_from_rows(rows);
    let hit = drules::verdict(&recs, ctx, tool, arg, now)?;
    Some(RuleHit {
        verdict: match hit.def.effect {
            drules::Effect::Allow => RuleVerdict::Allow,
            drules::Effect::Deny => RuleVerdict::Deny,
        },
        rule_id: hit.id.clone(),
        note: hit.def.note.clone(),
        created_by: hit.created_by.clone(),
    })
}

/// DISPFIX3: a Bash call whose `tool_input` carries the JSON boolean
/// `dangerouslyDisableSandbox: true`. Anything else (absent, `false`, the
/// string `"true"`, another tool) is not.
pub(crate) fn asks_outside_sandbox(tool: &str, input: &Value) -> bool {
    tool == "Bash"
        && input
            .get("dangerouslyDisableSandbox")
            .and_then(Value::as_bool)
            == Some(true)
}

/// The suffix the board and `kb dispatch show` read for the two Bash flags
/// (fixed vocabulary, appended AFTER the cap and never part of the raw
/// argument rules match on).
pub(crate) const SUFFIX_SANDBOX_OFF: &str = " [sandbox off]";
const SUFFIX_BACKGROUND: &str = " [background]";

/// The two fixed flag words found at the END of a scrubbed Bash argument.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PermFlags {
    pub sandbox_off: bool,
    pub background: bool,
}

/// DISPCLEAN: read the flag words by POSITION: only a trailing
/// `" [sandbox off]"`, optionally followed by `" [background]"`, counts (the
/// order [`flag_suffix`] writes them in). A command that merely mentions the
/// words in the middle is not flagged. Residual: a raw command that itself
/// ENDS in the literal reads as flagged, the safe direction (the board shows
/// the sandbox note and never pre-fills a rule). No ledger field carries the
/// flags, so the `Answers` shape stays as it was.
pub(crate) fn perm_flags(args_scrubbed: &str) -> PermFlags {
    let (rest, background) = match args_scrubbed.strip_suffix(SUFFIX_BACKGROUND) {
        Some(r) => (r, true),
        None => (args_scrubbed, false),
    };
    PermFlags {
        sandbox_off: rest.ends_with(SUFFIX_SANDBOX_OFF),
        background,
    }
}

fn flag_suffix(tool: &str, input: &Value) -> String {
    let mut out = String::new();
    if asks_outside_sandbox(tool, input) {
        out.push_str(SUFFIX_SANDBOX_OFF);
    }
    if tool == "Bash" && input.get("run_in_background").and_then(Value::as_bool) == Some(true) {
        out.push_str(SUFFIX_BACKGROUND);
    }
    out
}

/// The argument of a tool kb knows, read from the key its harness reads.
struct DirectArg<'a> {
    key: &'static str,
    /// `None` when the key is absent or not a string.
    text: Option<&'a str>,
    /// Everything else in the input that names a place to act on (file tools
    /// only). kb cannot tell which one the harness will use.
    others: Vec<(&'a str, &'a Value)>,
    /// A standing rule may match `text`.
    ruled: bool,
}

/// The ONE selector behind the card and the rules, so both read what the
/// harness reads. The spelling of the tool names the harness: omp writes its
/// tools in lower case and its file argument `path`, Claude writes
/// `file_path` (`notebook_path` for a notebook, which rules do not cover).
/// `None` for a tool with no direct argument.
fn direct_arg<'a>(tool: &str, input: &'a Value) -> Option<DirectArg<'a>> {
    let (key, ruled) = match tool {
        "Bash" | "bash" => ("command", true),
        "write" | "edit" | "read" | "multiedit" => ("path", true),
        "NotebookEdit" if input.get("notebook_path").is_some() => ("notebook_path", false),
        "Write" | "Edit" | "Read" | "MultiEdit" | "NotebookEdit" => ("file_path", true),
        _ => return None,
    };
    let mut others = Vec::new();
    if key != "command" {
        other_places(input, Some(key), &mut others);
    }
    Some(DirectArg {
        key,
        text: input.get(key).and_then(Value::as_str),
        others,
        ruled,
    })
}

/// Collect the fields of `v`, at any depth, whose name says they hold a path
/// or a patch with paths in it. `own` is the top-level key the harness reads.
fn other_places<'a>(v: &'a Value, own: Option<&str>, out: &mut Vec<(&'a str, &'a Value)>) {
    match v {
        Value::Object(m) => {
            for (k, v) in m {
                if own == Some(k.as_str()) && v.is_string() {
                    continue;
                }
                let holds_text = v.is_string() || v.is_array() || v.is_object();
                if holds_text && names_a_place(k) {
                    out.push((k.as_str(), v));
                } else {
                    other_places(v, None, out);
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|v| other_places(v, None, out)),
        _ => {}
    }
}

/// `path`, `file_path`, `notebook_path`, `paths`, `files`, the rename targets
/// of an edit, and `input`, where omp's edit modes carry a patch that names
/// its own files.
fn names_a_place(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    k.contains("path")
        || k.contains("file")
        || matches!(
            k.as_str(),
            "input" | "_input" | "patch" | "rename" | "move" | "move_to" | "dest" | "destination"
        )
}

/// The RAW argument rules match on: the Bash `command` or the path of a file
/// tool, exactly as the harness sent it. `complete` is false when the
/// request's argument was cut or dropped by the caps (longer than
/// [`ARG_CAP`]), is absent or not a string, is not the only place the input
/// names, or the tool has no direct field: no rule ever matches then. A bare
/// string (omp's compact-line fallback) has no field at all.
pub(crate) fn raw_arg_for<'a>(tool: &str, input: &'a Value) -> drules::ArgInput<'a> {
    let raw = direct_arg(tool, input)
        .filter(|d| d.ruled && d.others.is_empty())
        .and_then(|d| d.text);
    drules::ArgInput {
        raw: raw.unwrap_or_default(),
        complete: raw.is_some_and(|r| r.len() <= ARG_CAP),
        sandbox_off: asks_outside_sandbox(tool, input),
    }
}

/// The name a standing rule is written against: omp's lower-case built-in
/// tools map to the Claude spelling, anything else is returned unchanged.
pub(crate) fn rule_tool(tool: &str) -> &str {
    match tool {
        "bash" => "Bash",
        "write" => "Write",
        "edit" => "Edit",
        "read" => "Read",
        "multiedit" => "MultiEdit",
        t => t,
    }
}

// ---------------------------------------------------------------------------
// The store (memory only)
// ---------------------------------------------------------------------------

/// The hook asks again at most every five seconds: a decision older than this
/// has nobody that waits for it.
const HANDS_OVER_SECS: i64 = 10;
/// The hook that reports a question and the one that holds it start together.
const REPORT_SECS: i64 = 10;
/// The hook asks again at most every five seconds, and one request may take
/// three: one that was silent for longer waits no more.
const HOOK_SILENT_SECS: i64 = 10;

#[derive(Clone, PartialEq, Eq)]
enum Decision {
    Allow,
    Deny(String),
}

struct PermEntry {
    session_id: String,
    created: i64,
    /// The session's registry row has been seen blocked since the request:
    /// only then does "no longer blocked" mean the human answered.
    seen_blocked: bool,
    decision: Option<Decision>,
    /// When the operator decided. `None` for a standing rule: the hook has that
    /// answer already.
    decided_at: Option<i64>,
    /// The decision has been handed to the hook (the `delivered` row).
    delivered: bool,
    args_len: usize,
    /// The argument text exactly as it was handed to the ledger for the
    /// request row (already scrubbed and capped, so nothing secret): a
    /// proposal reuses it so both rows hash the same source.
    args: String,
    marks: Marks,
    /// The whole argument for the operator's card ([`whole_arg`]). Memory only.
    whole: Option<WholeArg>,
    /// ASKTODO: the subagent that asked, for the card. Memory only: never a
    /// ledger field, never part of what a rule or a decision matches.
    asked_by: Option<String>,
    /// Finds the question of this request among the ones its session asks.
    ask: AskKey,
    /// When its hook last asked.
    polled: i64,
}

impl std::fmt::Debug for PermEntry {
    // Lengths only: the deny message is the operator's free text.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PermEntry")
            .field("session_id", &self.session_id)
            .field("created", &self.created)
            .field("seen_blocked", &self.seen_blocked)
            .field("decided", &self.decision.is_some())
            .field("delivered", &self.delivered)
            .field("args_len", &self.args_len)
            .finish()
    }
}

/// The daemon-wide in-memory store (one field of `StartState`).
#[derive(Default)]
pub struct PermStore {
    inner: Mutex<HashMap<String, PermEntry>>,
}

impl std::fmt::Debug for PermStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let g = self.lock();
        f.debug_struct("PermStore")
            .field("entries", &g.len())
            .finish()
    }
}

impl PermStore {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, PermEntry>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Drop entries past their lifetime, then say whether there is room.
    fn room(&self, now: i64) -> bool {
        let mut g = self.lock();
        g.retain(|_, e| now - e.created < ENTRY_TTL_SECS);
        g.len() < STORE_CAP
    }

    fn put(&self, id: &str, e: PermEntry) {
        self.lock().insert(id.to_string(), e);
    }

    fn has(&self, id: &str) -> bool {
        self.lock().contains_key(id)
    }

    fn mark_blocked(&self, id: &str) {
        if let Some(e) = self.lock().get_mut(id) {
            e.seen_blocked = true;
        }
    }

    fn seen_blocked(&self, id: &str) -> bool {
        self.lock().get(id).is_some_and(|e| e.seen_blocked)
    }

    fn set_decision(&self, id: &str, d: Decision, now: i64) {
        if let Some(e) = self.lock().get_mut(id) {
            e.decision = Some(d);
            e.decided_at = Some(now);
        }
    }

    /// Whether the operator's decision on a request of `sid` is on its way to
    /// the hook that asked. A hook that never comes for it is not waited for.
    pub(crate) fn hands_over(&self, sid: &str, now: i64) -> bool {
        self.lock().values().any(|e| {
            e.session_id == sid
                && !e.delivered
                && e.decided_at.is_some_and(|at| now - at < HANDS_OVER_SECS)
        })
    }

    fn mark_polled(&self, id: &str, now: i64) {
        if let Some(e) = self.lock().get_mut(id) {
            e.polled = now;
        }
    }

    /// Whether a hook still waits for the answer to the question `q` of `sid`.
    /// That of a background agent runs before its dialog is drawn.
    pub(crate) fn waits_for(&self, sid: &str, q: &OpenAsk, now: i64) -> bool {
        self.lock().values().any(|e| {
            e.session_id == sid
                && !e.delivered
                && now - e.polled < HOOK_SILENT_SECS
                && e.ask.is_of(q)
        })
    }

    /// A request of `sid` for the Bash command `cmd` whose hook asked at `now`.
    #[cfg(test)]
    pub(crate) fn put_waiting(&self, id: &str, sid: &str, cmd: &str, now: i64) {
        let entry = PermEntry {
            session_id: sid.to_string(),
            created: now,
            seen_blocked: true,
            decision: None,
            decided_at: None,
            delivered: false,
            args_len: cmd.len(),
            args: cmd.to_string(),
            marks: Marks::default(),
            whole: None,
            asked_by: None,
            ask: AskKey {
                call: None,
                tool: "Bash".to_string(),
                args: Some(cmd.to_string()),
            },
            polled: now,
        };
        self.put(id, entry);
    }

    fn ask_of(&self, id: &str) -> Option<AskKey> {
        self.lock().get(id).map(|e| e.ask.clone())
    }

    fn decision(&self, id: &str) -> Option<Decision> {
        self.lock().get(id).and_then(|e| e.decision.clone())
    }

    fn mark_delivered(&self, id: &str) {
        if let Some(e) = self.lock().get_mut(id) {
            e.delivered = true;
        }
    }

    fn delivered(&self, id: &str) -> bool {
        self.lock().get(id).is_some_and(|e| e.delivered)
    }

    /// Whether the beat that reports the question of `id` may still come.
    fn is_young(&self, id: &str, now: i64) -> bool {
        let g = self.lock();
        g.get(id).is_some_and(|e| now - e.created < REPORT_SECS)
    }

    fn args_of(&self, id: &str) -> Option<String> {
        self.lock().get(id).map(|e| e.args.clone())
    }

    /// What the card of request `id` must say about its text. `None` once the
    /// request is over (or after a restart).
    pub(crate) fn marks(&self, id: &str) -> Option<Marks> {
        self.lock().get(id).map(|e| e.marks)
    }

    /// The whole argument of request `id`; `None` once the request is over
    /// (or after a restart), or when the call has none.
    pub(crate) fn whole_of(&self, id: &str) -> Option<WholeArg> {
        self.lock().get(id).and_then(|e| e.whole.clone())
    }

    /// The subagent that made request `id`, if it was one.
    pub(crate) fn asked_by(&self, id: &str) -> Option<String> {
        self.lock().get(id).and_then(|e| e.asked_by.clone())
    }

    fn forget(&self, id: &str) {
        self.lock().remove(id);
    }

    #[cfg(test)]
    fn session_of(&self, id: &str) -> Option<String> {
        self.lock().get(id).map(|e| e.session_id.clone())
    }
}

// ---------------------------------------------------------------------------
// Pure helpers (unit-tested)
// ---------------------------------------------------------------------------

/// Scrub `text` with the secrets floor, THEN cut it to `cap` bytes at a char
/// boundary with a visible marker. Scrubbing first means a cut can never
/// leave the head of a token the scrubber would have caught whole.
pub(crate) fn scrub_cap(text: &str, cap: usize) -> String {
    let (clean, _) = scrub_transcript(text, &ScrubOptions::secrets_only());
    cut(clean, cap)
}

/// `clean` cut to `cap` bytes at a char boundary, with the visible marker.
fn cut(clean: String, cap: usize) -> String {
    if clean.len() <= cap {
        return clean;
    }
    let mut end = cap.saturating_sub(TRUNC_MARK.len());
    while end > 0 && !clean.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{TRUNC_MARK}", &clean[..end])
}

/// What the operator must be told about a shown argument.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Marks {
    /// The secrets scrub changed the text: the card hides part of the call.
    pub redacted: bool,
    /// A file tool's input names more than one place to act on, or not the
    /// one its harness reads.
    pub unclear: bool,
    /// The text held invisible characters; the card spells them out.
    pub invisible: bool,
}

/// An argument as the card shows it.
pub(crate) struct Shown {
    pub text: String,
    pub marks: Marks,
}

/// Scrub `raw`, spell out its invisible characters (`\u{202E}`), then cut it
/// to `cap`, noting in `marks` what was changed.
fn show_text(raw: &str, cap: usize, marks: &mut Marks) -> String {
    let (clean, _) = scrub_transcript(raw, &ScrubOptions::secrets_only());
    marks.redacted |= clean != raw;
    if !raw.chars().any(is_format_char) {
        return cut(clean, cap);
    }
    marks.invisible = true;
    let mut out = String::with_capacity(clean.len() + 16);
    for c in clean.chars() {
        if is_format_char(c) {
            out.push_str(&format!("\\u{{{:04X}}}", c as u32));
        } else {
            out.push(c);
        }
    }
    cut(out, cap)
}

fn one_line(s: &str, max_chars: usize) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max_chars)
        .collect()
}

/// The argument a card shows: the Bash `command`, the path of a file tool,
/// every place a file tool's input names when there is more than one, or a
/// one-line summary of the input's keys and string values.
pub(crate) fn shown_arg(tool: &str, input: &Value) -> Shown {
    let suffix = flag_suffix(tool, input);
    let mut marks = Marks::default();
    let mut text = args_base(tool, input, suffix.len(), &mut marks);
    text.push_str(&suffix);
    Shown { text, marks }
}

/// All of the argument that reached kb, for the operator's card.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct WholeArg {
    /// Scrubbed like [`Shown::text`], never shortened below [`WHOLE_CAP`].
    pub text: String,
    /// The harness's hook, or that cap, cut it: there is more.
    pub cut: bool,
}

/// What [`shown_arg`] shows, whole: the command or the path of a tool kb knows,
/// else every field of the input on a line of its own. What the scrub hides or
/// spells out in it goes into `marks`. `truncated`: the hook said that it cut
/// something, which for a file tool is as a rule the text it writes, not its path.
pub(crate) fn whole_arg(
    tool: &str,
    input: &Value,
    truncated: bool,
    marks: &mut Marks,
) -> Option<WholeArg> {
    let field = |k: &str, v: &Value| match v.as_str() {
        Some(s) => format!("{k}={s}"),
        None => format!("{k}={v}"),
    };
    let (raw, hook_cut) = match (direct_arg(tool, input), input) {
        (Some(d), _) if !d.others.is_empty() => {
            let own = d.text.map(|t| format!("{}={t}", d.key));
            let rest = d.others.iter().map(|(k, v)| field(k, v));
            let all: Vec<String> = own.into_iter().chain(rest).collect();
            (all.join("\n"), truncated)
        }
        (Some(DirectArg { text: Some(t), .. }), _) => (
            t.to_string(),
            truncated && t.chars().count() >= HOOK_CUT_MIN,
        ),
        // omp's one line about a call whose arguments it did not give; of a
        // plan the title is all that is asked for.
        (_, Value::String(s)) => (s.clone(), truncated || tool != PLAN_REVIEW),
        (_, Value::Object(m)) => {
            let all: Vec<String> = m.iter().map(|(k, v)| field(k, v)).collect();
            (all.join("\n"), truncated)
        }
        _ => return None,
    };
    if raw.trim().is_empty() {
        return None;
    }
    let text = show_text(&raw, WHOLE_CAP, marks);
    Some(WholeArg {
        cut: hook_cut || text.lines().any(|l| l.ends_with(TRUNC_MARK)),
        text,
    })
}

/// [`shown_arg`] without the flag suffix; the cuts leave `reserve` bytes of
/// room under the caps so the suffixed text still fits them.
fn args_base(tool: &str, input: &Value, reserve: usize, marks: &mut Marks) -> String {
    if let Some(d) = direct_arg(tool, input) {
        if !d.others.is_empty() {
            marks.unclear = true;
            let own = d.text.map(|t| format!("{}={t}", d.key));
            let rest = d.others.iter().map(|(k, v)| match v.as_str() {
                Some(s) => format!("{k}={s}"),
                None => format!("{k}={v}"),
            });
            let all: Vec<String> = own.into_iter().chain(rest).collect();
            return show_text(&all.join("\n"), ARG_CAP - reserve, marks);
        }
        if let Some(t) = d.text {
            return show_text(t, ARG_CAP - reserve, marks);
        }
    }
    // A bare string (omp's compact line) is shown whole up to the same cap
    // as a Bash command, with the visible marker when it is cut.
    if let Value::String(s) = input {
        let one: String = s
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        if !one.trim().is_empty() {
            return show_text(&one, ARG_CAP, marks);
        }
    }
    let summary = match input {
        Value::Object(m) => m
            .iter()
            .map(|(k, v)| match v {
                Value::String(s) => format!("{k}={}", one_line(s, 60)),
                _ => k.clone(),
            })
            .collect::<Vec<_>>()
            .join(", "),
        Value::String(s) => one_line(s, SUMMARY_CAP),
        _ => String::new(),
    };
    if summary.is_empty() {
        return "(no arguments)".to_string();
    }
    show_text(&summary, SUMMARY_CAP - reserve, marks)
}

/// `Bash`, `mcp__server__tool`, ...: a plain token a ledger field can hold.
fn tool_ok(t: &str) -> bool {
    !t.is_empty()
        && t.len() <= TOOL_MAX
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
}

/// The operator's deny message: one line, scrubbed, at most 200 chars.
pub(crate) fn clean_message(raw: &str) -> String {
    let line = one_line(raw.trim(), MESSAGE_CAP * 4);
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let (clean, _) = scrub_transcript(&line, &ScrubOptions::secrets_only());
    clean.chars().take(MESSAGE_CAP).collect()
}

/// The asker's name as a card shows it: one scrubbed, capped line, or none.
fn asker_name(raw: &str) -> Option<String> {
    // Invisible and direction characters could disguise the card beside Allow.
    let shown: String = raw.chars().filter(|c| !is_format_char(*c)).collect();
    scrub_line_opt(&shown, REQUEST_ASKED_BY_MAX_CHARS)
}

/// The answer to an allow of a call whose card hides a part of it. The keys
/// fallback (`routes::dispatch_keys`) gives the same one.
pub(crate) fn redacted_refusal(what: &str) -> Response<Body> {
    problem(
        ERR_TEXT_REDACTED,
        StatusCode::CONFLICT,
        format!(
            "kb hid part of {what} because it looks like a secret, so the card does not show all \
             of what would run. Answer in the terminal, or deny it here"
        ),
    )
}

/// A permission row: the hook's request.
pub(crate) fn is_perm(r: &Row) -> bool {
    r.kind == Kind::Answer
        && r.parent.is_none()
        && r.reason.as_deref() == Some(PERM_REASON)
        && r.answers.is_some()
}

/// An agent's proposal on a permission row.
fn is_proposal(r: &Row) -> bool {
    r.kind == Kind::Answer
        && r.parent.is_some()
        && r.reason
            .as_deref()
            .is_some_and(|x| x == "proposed-allow" || x == "proposed-deny")
        && r.answers.is_some()
}

fn state_of(rows: &[Row], r: &Row) -> Option<DerivedState> {
    derive_state(r.seq, rows)
}

fn is_pending(rows: &[Row], r: &Row) -> bool {
    state_of(rows, r) == Some(DerivedState::PendingOperator)
}

/// The registry's view of `sid`: `(harness, cwd)`.
fn registry_view(state: &KbHandles, sid: &str) -> Option<(String, Option<String>)> {
    let row = state.live_registry.row_of(sid)?;
    Some((row.harness, row.cwd))
}

/// Whether the question that `ask` is about is open now; `None` when nothing is
/// known of the session.
fn is_asked(state: &KbHandles, sid: &str, ask: &AskKey) -> Option<bool> {
    let row = state.live_registry.row_of(sid)?;
    Some(row.asks.open().iter().any(|q| ask.is_of(q)))
}

/// The daemon knows the answer of that question before any beat does.
fn close_question_of(state: &KbHandles, sid: &str, ask: AskKey) {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let closed = state
        .live_registry
        .close_questions(sid, &AskWhich::Of(ask), i64::MAX, now_ms);
    crate::routes::sessions::emit_asks(state, closed.as_ref());
}

fn cwd_base(cwd: Option<&str>) -> String {
    cwd.map(crate::routes::dispatch_start::cwd_basename)
        .unwrap_or_default()
}

fn daemon_actor() -> Actor {
    Actor {
        kind: FromKind::Unknown,
        id: "daemon".into(),
        harness: String::new(),
        strength: Strength::Claimed,
    }
}

fn operator_actor(identity: &Identity) -> Actor {
    Actor {
        kind: FromKind::Operator,
        id: identity.user.clone(),
        harness: String::new(),
        strength: Strength::Operator,
    }
}

// ---------------------------------------------------------------------------
// Wire
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PermBody {
    session_id: String,
    tool_name: String,
    #[serde(default)]
    tool_input: Value,
    /// The wait the hook will use, in seconds: the daemon closes the request
    /// a little after it. Absent = the hook's default.
    #[serde(default)]
    wait_secs: Option<u64>,
    /// `claude` or `omp`: used only when the live registry knows no harness
    /// for the session (an omp extension posts before its beat may have landed).
    #[serde(default)]
    harness: Option<String>,
    /// The caller cut the input (a value, an array, a key, or the whole body)
    /// before sending it. Never trust length arithmetic alone: when set the
    /// argument is NOT complete, no standing rule can answer it, and the card
    /// shows the truncation marker.
    #[serde(default)]
    truncated: bool,
    /// ASKTODO: from the `asked_by` query parameter, never from the body: an
    /// older daemon refuses unknown body fields but ignores a query, so a
    /// newer hook still gets its card there.
    #[serde(skip)]
    asked_by: Option<String>,
    /// From the `call` query parameter, for the same reason: the name of the
    /// call that asks, as the `blocked` beat of the same question gives it.
    #[serde(skip)]
    call: Option<String>,
}

/// `202` body of a request.
#[derive(Debug, Serialize)]
pub struct PermAccepted {
    pub id: String,
    pub state: String,
    /// DISP43: the standing rule that answered the request at once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule_id: Option<String>,
}

/// Body of the poll: `pending`, `allow`, `deny` or `gone`.
#[derive(Debug, Serialize)]
pub struct PermPoll {
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

fn poll(state: &'static str, message: Option<String>) -> Response<Body> {
    no_store_json(StatusCode::OK, &PermPoll { state, message })
}

/// Both hook routes: the feature switch first (a bodiless 404 before the
/// body is looked at), then the shared dispatch preflight.
#[allow(clippy::result_large_err)]
async fn hook_preflight(
    state: &Arc<KbHandles>,
    peer: SocketAddr,
    headers: &HeaderMap,
    body: &Bytes,
    identity: &Identity,
) -> Result<(), Response<Body>> {
    {
        let cfg = state.config.read().await;
        if !cfg.dispatch.enabled() || !cfg.dispatch.permission_hook() {
            return Err(bodiless_404());
        }
    }
    preflight(state, peer, headers, body, identity, ADMIT_SEAM).await
}

// ---------------------------------------------------------------------------
// Closing rows
// ---------------------------------------------------------------------------

async fn append_outcome(
    state: &Arc<KbHandles>,
    ledger: &Arc<DispatchLedger>,
    of: &str,
    st: OutcomeState,
    reason: &str,
    now: i64,
) -> bool {
    let (of, why) = (of.to_string(), reason.to_string());
    let res = append_blocking(state, ledger, move |l| {
        let mut row = NewRow::new(now, Kind::Outcome, daemon_actor());
        row.of = Some(of);
        row.state = Some(st);
        row.reason = Some(why);
        row.consent = Consent::Free;
        l.append(row)
    })
    .await;
    match res {
        Ok(_) => true,
        Err(e) => {
            tracing::warn!(error = %e, "dispatch permission outcome row failed");
            false
        }
    }
}

/// Cancel every proposal still waiting on `perm_id` (its request is over).
async fn close_proposals(
    state: &Arc<KbHandles>,
    ledger: &Arc<DispatchLedger>,
    rows: &[Row],
    perm_id: &str,
    now: i64,
) {
    for p in rows
        .iter()
        .filter(|r| is_proposal(r) && r.parent.as_deref() == Some(perm_id) && is_pending(rows, r))
    {
        append_outcome(
            state,
            ledger,
            &p.id,
            OutcomeState::Cancelled,
            "perm-closed",
            now,
        )
        .await;
    }
}

/// The human answered at the native dialog (or a newer request replaced
/// this one): close the request `ended / answered-natively`, once.
async fn close_natively(
    state: &Arc<KbHandles>,
    ledger: &Arc<DispatchLedger>,
    rows: &[Row],
    perm: &Row,
    now: i64,
) {
    if append_outcome(
        state,
        ledger,
        &perm.id,
        OutcomeState::Ended,
        "answered-natively",
        now,
    )
    .await
    {
        AuditCtx::from_row(perm).emit("answered-natively");
    }
    if let Some(svc) = state.dispatch_start.current() {
        svc.drop_pending(perm.seq);
    }
    state.dispatch_start.perms.forget(&perm.id);
    close_proposals(state, ledger, rows, &perm.id, now).await;
}

/// The hook left (its deadline passed, its parent is gone, or it was
/// killed): close the request `expired` with an honest reason so its card
/// leaves and a later tap is refused `stale-block`.
async fn close_hook_left(
    state: &Arc<KbHandles>,
    ledger: &Arc<DispatchLedger>,
    rows: &[Row],
    perm: &Row,
    reason: &str,
    now: i64,
) {
    if append_outcome(state, ledger, &perm.id, OutcomeState::Expired, reason, now).await {
        AuditCtx::from_row(perm).emit("perm-hook-left");
    }
    if let Some(svc) = state.dispatch_start.current() {
        svc.drop_pending(perm.seq);
    }
    state.dispatch_start.perms.forget(&perm.id);
    state.terminals.asks.opens(&perm.from.id);
    close_proposals(state, ledger, rows, &perm.id, now).await;
}

/// A daemon task that closes request `id` after `after` when it is still
/// waiting. Nothing is spawned beyond this task; it ends with the daemon.
fn spawn_expiry(state: &Arc<KbHandles>, id: String, after: Duration) {
    let st = state.clone();
    tokio::spawn(async move {
        let mut shutdown = st.shutdown.subscribe();
        tokio::select! {
            _ = async { let _ = shutdown.wait_for(|&d| d).await; } => {}
            _ = tokio::time::sleep(after) => {
                expire_if_open(&st, &id).await;
            }
        }
    });
}

/// Close request `id` `expired / hook-lost` when it is still pending.
async fn expire_if_open(state: &Arc<KbHandles>, id: &str) {
    let Ok(ledger) = open_ledger(state).await else {
        return;
    };
    let _guard = state.dispatch_start.lock.lock().await;
    let Ok(rows) = read_rows(&ledger).await else {
        return;
    };
    let Some(perm) = rows.iter().find(|r| r.id == id && is_perm(r)) else {
        return;
    };
    if is_pending(&rows, perm) {
        let now = chrono::Utc::now().timestamp();
        close_hook_left(state, &ledger, &rows, perm, "hook-lost", now).await;
    }
}

/// Boot: a daemon restart loses the memory half of every request (the hook
/// that asked is gone with the old process), so every request still
/// `pending-operator` is ended `expired / restart` now, not on the next poll
/// or tap. Entries this process already holds are left alone.
pub(crate) async fn expire_on_boot(state: &Arc<KbHandles>) -> usize {
    if !state.config.read().await.dispatch.enabled() {
        return 0;
    }
    let Ok(ledger) = open_ledger(state).await else {
        return 0;
    };
    let _guard = state.dispatch_start.lock.lock().await;
    let Ok(rows) = read_rows(&ledger).await else {
        return 0;
    };
    let now = chrono::Utc::now().timestamp();
    let mut n = 0;
    for perm in rows
        .iter()
        .filter(|r| is_perm(r) && is_pending(&rows, r) && !state.dispatch_start.perms.has(&r.id))
    {
        if append_outcome(
            state,
            &ledger,
            &perm.id,
            OutcomeState::Expired,
            "restart",
            now,
        )
        .await
        {
            n += 1;
            state.terminals.after_start.hook_waited(&perm.from.id);
            AuditCtx::from_row(perm).emit("perm-expired-restart");
        }
        close_proposals(state, &ledger, &rows, &perm.id, now).await;
    }
    n
}

/// The boot task (joined with the daemon's other tasks): permission requests and
/// the questions of `dispatch_question`.
pub(crate) fn spawn_boot_expiry(state: Arc<KbHandles>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let n = expire_on_boot(&state).await;
        if n > 0 {
            tracing::info!(
                count = n,
                "permission requests left by a restart were ended"
            );
        }
        let n = super::dispatch_question::expire_on_boot(&state).await;
        if n > 0 {
            tracing::info!(count = n, "questions left by a restart were ended");
        }
    })
}

// ---------------------------------------------------------------------------
// POST /api/dispatch/perm
// ---------------------------------------------------------------------------

/// `POST /api/dispatch/perm`.
pub async fn post(
    State(state): State<Arc<KbHandles>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = hook_preflight(&state, peer, &headers, &body, &identity).await {
        return e;
    }
    let mut parsed: PermBody = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(_) => return bad_request("malformed permission request body"),
    };
    parsed.asked_by = q.get("asked_by").and_then(|n| asker_name(n));
    parsed.call = crate::routes::sessions::ask_call(q.get("call").map(String::as_str));
    post_core(&state, &NoRules, parsed, chrono::Utc::now().timestamp()).await
}

/// Write the approve/deny row a standing rule makes (`rule_id`, `reason:
/// "rule"`, `of` the permission row) and return the decision the poll will
/// answer. The row is from the rule's creating operator, `claimed` strength:
/// the operator's standing consent, not a live gesture. `None` when the row
/// could not be written (the request then waits for the human).
async fn decide_by_rule(
    state: &Arc<KbHandles>,
    ledger: &Arc<DispatchLedger>,
    perm: &Row,
    hit: &RuleHit,
    now: i64,
) -> Option<Decision> {
    let allow = hit.verdict == RuleVerdict::Allow;
    let kind = if allow { Kind::Approve } else { Kind::Deny };
    let actor = Actor {
        kind: FromKind::Operator,
        id: hit.created_by.clone(),
        harness: String::new(),
        strength: Strength::Claimed,
    };
    let (of, rule_id) = (perm.id.clone(), hit.rule_id.clone());
    let res = append_blocking(state, ledger, move |l| {
        let mut row = NewRow::new(now, kind, actor);
        row.of = Some(of);
        row.rule_id = Some(rule_id);
        row.reason = Some(drules::DECISION_REASON.into());
        row.consent = Consent::Free;
        l.append(row)
    })
    .await;
    match res {
        Ok(_) => {
            AuditCtx::from_row(perm).emit(if allow {
                "perm-allowed-by-rule"
            } else {
                "perm-denied-by-rule"
            });
            Some(if allow {
                Decision::Allow
            } else {
                Decision::Deny(clean_message(&hit.note))
            })
        }
        Err(e) => {
            tracing::warn!(error = %e, "dispatch rule decision row failed");
            None
        }
    }
}

/// Everything after the body is parsed. `rules` is the seam.
async fn post_core(
    state: &Arc<KbHandles>,
    rules: &dyn PermRules,
    req: PermBody,
    now: i64,
) -> Response<Body> {
    if !marker_id_ok(&req.session_id) {
        return bad_request("session_id must be a plain token");
    }
    if !tool_ok(&req.tool_name) {
        return bad_request("tool_name must be a plain token");
    }
    if let Some(h) = req.harness.as_deref() {
        if !matches!(h, "claude" | "omp") {
            return bad_request("harness must be claude or omp");
        }
    }
    let sid = req.session_id;
    let tool = req.tool_name;
    let wait = req.wait_secs;
    let Shown {
        text: mut args,
        mut marks,
    } = shown_arg(&tool, &req.tool_input);
    let whole = whole_arg(&tool, &req.tool_input, req.truncated, &mut marks);
    let mut raw = raw_arg_for(&tool, &req.tool_input);
    if req.truncated {
        raw.complete = false;
        if !args.ends_with(TRUNC_MARK) {
            args.push_str(TRUNC_MARK);
        }
    }
    let before = state.dispatch_start.claims.note_attempt(&sid, now);
    let Ok(ledger) = open_ledger(state).await else {
        return internal_problem();
    };
    let _guard = state.dispatch_start.lock.lock().await;
    let svc = ensure_service(state, &ledger).await;
    let rows = match read_rows(&ledger).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "dispatch ledger could not be read");
            return internal_problem();
        }
    };
    let policy = PolicyView::from_rows(&rows);
    if policy.paused() {
        return problem(
            ERR_DISPATCH_PAUSED,
            StatusCode::SERVICE_UNAVAILABLE,
            "dispatch-paused",
        );
    }
    if policy.is_hands_off(&sid) {
        return problem(ERR_HANDS_OFF, StatusCode::CONFLICT, "hands-off");
    }
    let actor = agent(state, &sid);
    // A permission request is counted ONCE: by the attempt just noted, not
    // again by the earlier `permission` answer rows it left in the ledger.
    if let Err(e) = rate_check_where(&rows, &actor, before, now, |r| !is_perm(r)) {
        return e;
    }
    let view = registry_view(state, &sid);
    let harness = view
        .as_ref()
        .map(|v| v.0.clone())
        .filter(|h| !h.is_empty())
        .or_else(|| req.harness.clone())
        .unwrap_or_else(|| "claude".to_string());
    let project = cwd_base(view.as_ref().and_then(|v| v.1.as_deref()));
    // The seam: a standing rule is consulted BEFORE anything is queued, on
    // the RAW argument (never the scrubbed text).
    let hit = rules.verdict(
        &rows,
        &drules::Ctx {
            session: &sid,
            harness: &harness,
            project: &project,
        },
        rule_tool(&tool),
        &raw,
        now,
    );
    if !state.dispatch_start.perms.room(now) {
        return problem(
            ERR_QUEUE_FULL,
            StatusCode::SERVICE_UNAVAILABLE,
            "too many permission requests are waiting",
        );
    }
    let target = Target {
        session_id: Some(sid.clone()),
        term_id: None,
        harness,
        cwd_basename: project,
    };
    let (from, to, tool2, args2) = (actor, target, tool.clone(), args.clone());
    let appended = append_blocking(state, &ledger, move |l| {
        let mut row = NewRow::new(now, Kind::Answer, from);
        row.to = Some(to);
        row.answers = Some(NewAnswers {
            tool: &tool2,
            args_raw: &args2,
            question: None,
        });
        row.reason = Some(PERM_REASON.into());
        row.consent = Consent::Operator;
        l.append(row)
    })
    .await;
    let perm = match appended {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "dispatch permission row failed");
            return internal_problem();
        }
    };
    // The ledger scrubs what it stores, and the card shows the stored text.
    marks.redacted |= perm
        .answers
        .as_ref()
        .is_none_or(|a| a.args_scrubbed != args);
    // A rule's verdict is recorded as the decision rows; when that cannot be
    // written the request simply waits for the human (never fails open).
    let by_rule = match &hit {
        Some(h) => decide_by_rule(state, &ledger, &perm, h, now).await,
        None => None,
    };
    let ask = AskKey {
        call: req.call,
        tool: tool.clone(),
        // A text the card changed cannot be compared with the reported one.
        args: (!marks.redacted && !marks.invisible).then(|| args.clone()),
    };
    state.dispatch_start.perms.put(
        &perm.id,
        PermEntry {
            session_id: sid.clone(),
            created: now,
            seen_blocked: is_asked(state, &sid, &ask) == Some(true),
            decision: by_rule.clone(),
            decided_at: None,
            delivered: false,
            args_len: args.len(),
            args: args.clone(),
            marks,
            whole,
            asked_by: req.asked_by,
            ask: ask.clone(),
            polled: now,
        },
    );
    if by_rule.is_some() {
        close_question_of(state, &sid, ask);
    } else {
        spawn_expiry(
            state,
            perm.id.clone(),
            Duration::from_secs(expiry_after(wait)),
        );
        svc.track_pending(perm.seq, perm.at);
    }
    // A newer request of the same session replaces an older one still waiting,
    // unless that question is open too: subagents ask side by side. The report
    // of one that names its call may be on its way.
    let perms = &state.dispatch_start.perms;
    let still_asked = |id: &str| {
        perms.ask_of(id).is_some_and(|ask| {
            is_asked(state, &sid, &ask) == Some(true)
                || (ask.call.is_some() && !perms.seen_blocked(id) && perms.is_young(id, now))
        })
    };
    for old in rows.iter().filter(|r| {
        is_perm(r)
            && r.from.id == sid
            && matches!(
                state_of(&rows, r),
                Some(DerivedState::PendingOperator | DerivedState::Queued)
            )
            && !still_asked(&r.id)
    }) {
        close_natively(state, &ledger, &rows, old, now).await;
    }
    no_store_json(
        StatusCode::ACCEPTED,
        &PermAccepted {
            id: perm.id,
            state: match &by_rule {
                Some(Decision::Allow) => "allow".into(),
                Some(Decision::Deny(_)) => "deny".into(),
                None => "pending-operator".into(),
            },
            rule_id: by_rule
                .as_ref()
                .and(hit.as_ref())
                .map(|h| h.rule_id.clone()),
        },
    )
}

// ---------------------------------------------------------------------------
// GET /api/dispatch/perm/{id}
// ---------------------------------------------------------------------------

/// `GET /api/dispatch/perm/{id}?session_id=`.
pub async fn poll_route(
    State(state): State<Arc<KbHandles>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response<Body> {
    if let Err(e) = hook_preflight(&state, peer, &headers, &Bytes::new(), &identity).await {
        return e;
    }
    let Some(sid) = q.get("session_id").filter(|s| marker_id_ok(s)).cloned() else {
        return bad_request("session_id must be a plain token");
    };
    settle(&state, &id, &sid, false).await
}

/// Body of a giveup.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GiveupBody {
    session_id: String,
}

/// `POST /api/dispatch/perm/{id}/giveup {session_id}`: the hook is leaving
/// (its deadline passed, its parent is gone, it was told to stop). It is a
/// FINAL POLL: a decision that landed in the last second is returned instead
/// of lost; a request still waiting is closed `expired / hook-timeout`, so
/// its card leaves and a later tap is refused `stale-block`.
pub async fn giveup(
    State(state): State<Arc<KbHandles>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = hook_preflight(&state, peer, &headers, &body, &identity).await {
        return e;
    }
    let parsed: GiveupBody = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(_) => return bad_request("malformed giveup body"),
    };
    if !marker_id_ok(&parsed.session_id) {
        return bad_request("session_id must be a plain token");
    }
    settle(&state, &id, &parsed.session_id, true).await
}

/// One poll of request `id` for `sid`; `final_poll` also closes a request
/// that is still waiting (the hook is leaving).
async fn settle(state: &Arc<KbHandles>, id: &str, sid: &str, final_poll: bool) -> Response<Body> {
    let (id, sid) = (id.to_string(), sid.to_string());
    if !act_id_ok(&id) {
        return unknown(&id);
    }
    let now = chrono::Utc::now().timestamp();
    let Ok(ledger) = open_ledger(state).await else {
        return internal_problem();
    };
    let _guard = state.dispatch_start.lock.lock().await;
    let svc = ensure_service(state, &ledger).await;
    let rows = match read_rows(&ledger).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "dispatch ledger could not be read");
            return internal_problem();
        }
    };
    let Some(perm) = rows
        .iter()
        .find(|r| r.id == id && is_perm(r) && r.from.id == sid)
        .cloned()
    else {
        return unknown(&id);
    };
    let perms = &state.dispatch_start.perms;
    match state_of(&rows, &perm) {
        Some(DerivedState::PendingOperator) => {
            if now - perm.at >= PENDING_EXPIRY_SECS {
                svc.expire_pending_act(perm.seq).await;
                perms.forget(&id);
                close_proposals(state, &ledger, &rows, &id, now).await;
                return poll("gone", None);
            }
            if !perms.has(&id) {
                // A restart: the in-memory half of the request is lost, so
                // nothing can decide it any more.
                svc.expire_pending_act(perm.seq).await;
                close_proposals(state, &ledger, &rows, &id, now).await;
                return poll("gone", None);
            }
            // This question, not the session: another one may be open.
            let ask = perms.ask_of(&id);
            match ask.and_then(|ask| is_asked(state, &sid, &ask)) {
                Some(true) => perms.mark_blocked(&id),
                Some(false) if perms.seen_blocked(&id) => {
                    close_natively(state, &ledger, &rows, &perm, now).await;
                    return poll("gone", None);
                }
                _ => {}
            }
            if final_poll {
                close_hook_left(state, &ledger, &rows, &perm, "hook-timeout", now).await;
                return poll("gone", None);
            }
            perms.mark_polled(&id, now);
            poll("pending", None)
        }
        Some(DerivedState::Queued | DerivedState::Delivered | DerivedState::Seen) => {
            if perms.decision(&id) != Some(Decision::Allow) {
                // An approve this process never made (or a restart): nothing
                // may be allowed on its strength.
                perms.forget(&id);
                return poll("gone", None);
            }
            if !perms.delivered(&id)
                && state_of(&rows, &perm) == Some(DerivedState::Queued)
                && append_outcome(
                    state,
                    &ledger,
                    &id,
                    OutcomeState::Delivered,
                    "perm-allow",
                    now,
                )
                .await
            {
                perms.mark_delivered(&id);
                if let Some(ask) = perms.ask_of(&id) {
                    close_question_of(state, &sid, ask);
                }
                AuditCtx::from_row(&perm).emit("perm-allow-delivered");
            }
            poll("allow", None)
        }
        Some(DerivedState::Refused(why)) if why == "denied" => {
            let message = match perms.decision(&id) {
                Some(Decision::Deny(m)) if !m.is_empty() => Some(m),
                _ => None,
            };
            if !perms.delivered(&id) {
                perms.mark_delivered(&id);
                if let Some(ask) = perms.ask_of(&id) {
                    close_question_of(state, &sid, ask);
                }
            }
            poll("deny", message)
        }
        _ => poll("gone", None),
    }
}

fn unknown(id: &str) -> Response<Body> {
    problem(
        ERR_UNKNOWN_ACT,
        StatusCode::NOT_FOUND,
        format!("no permission request {id}"),
    )
}

// ---------------------------------------------------------------------------
// POST /api/dispatch/{id}/perm-decision (operator)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DecisionBody {
    decision: String,
    tool: String,
    args_sha: String,
    #[serde(default)]
    message: Option<String>,
}

/// `POST /api/dispatch/{id}/perm-decision`. `{id}` is the permission row,
/// or an agent's proposal on it (the decision then applies to the request).
pub async fn decision(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = operator_gate(&state, &headers, &identity).await {
        return e;
    }
    if body.len() > DECISION_BODY_MAX {
        return bad_request("request body over 8 KiB");
    }
    let req: DecisionBody = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(_) => return bad_request("malformed decision body"),
    };
    let allow = match req.decision.as_str() {
        "allow" => true,
        "deny" => false,
        _ => return bad_request("decision must be allow or deny"),
    };
    if allow && req.message.is_some() {
        return bad_request("a message only goes with a deny");
    }
    if !act_id_ok(&id) {
        return unknown(&id);
    }
    let now = chrono::Utc::now().timestamp();
    let Ok(ledger) = open_ledger(&state).await else {
        return internal_problem();
    };
    let _guard = state.dispatch_start.lock.lock().await;
    let rows = match read_rows(&ledger).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "dispatch ledger could not be read");
            return internal_problem();
        }
    };
    let Some(named) = rows.iter().find(|r| r.id == id).cloned() else {
        return unknown(&id);
    };
    let proposal = is_proposal(&named).then(|| named.clone());
    let perm = if let Some(p) = &proposal {
        rows.iter()
            .find(|r| Some(r.id.as_str()) == p.parent.as_deref() && is_perm(r))
            .cloned()
    } else if is_perm(&named) {
        Some(named.clone())
    } else {
        None
    };
    let Some(perm) = perm else {
        return unknown(&id);
    };
    let stale = |why: &str| {
        problem(
            ERR_STALE_BLOCK,
            StatusCode::CONFLICT,
            format!("{id} is no longer the request you saw: {why}"),
        )
    };
    if !is_pending(&rows, &perm) {
        return stale("it was answered or closed");
    }
    if let Some(p) = &proposal {
        if !is_pending(&rows, p) {
            return stale("that proposal was answered or closed");
        }
    }
    let ans = perm.answers.as_ref();
    if ans.map(|a| a.tool.as_str()) != Some(req.tool.as_str())
        || ans.map(|a| a.args_sha.as_str()) != Some(req.args_sha.as_str())
    {
        return stale("the tool or arguments changed");
    }
    if now - perm.at >= PENDING_EXPIRY_SECS {
        if let Some(svc) = state.dispatch_start.current() {
            svc.expire_pending_act(perm.seq).await;
        }
        close_proposals(&state, &ledger, &rows, &perm.id, now).await;
        return problem(
            ERR_EXPIRED,
            StatusCode::CONFLICT,
            format!(
                "{} expired: the operator did not answer within 5 minutes",
                perm.id
            ),
        );
    }
    if !state.dispatch_start.perms.has(&perm.id) {
        // A restart: the hook that asked is gone with the old process.
        if let Some(svc) = state.dispatch_start.current() {
            svc.expire_pending_act(perm.seq).await;
        }
        close_proposals(&state, &ledger, &rows, &perm.id, now).await;
        return stale("the daemon restarted since the request");
    }
    // The operator decides on the card, and this card hides a part of the
    // call. The request stays open for a deny or the terminal's own dialog.
    let marks = state.dispatch_start.perms.marks(&perm.id);
    if allow && marks.is_some_and(|m| m.redacted) {
        return redacted_refusal(&perm.id);
    }
    let message = req.message.as_deref().map(clean_message);
    let actor = operator_actor(&identity);
    let kind = if allow { Kind::Approve } else { Kind::Deny };
    let of = perm.id.clone();
    let decided = append_blocking(&state, &ledger, {
        let actor = actor.clone();
        move |l| {
            let mut row = NewRow::new(now, kind, actor);
            row.of = Some(of);
            row.consent = Consent::Free;
            l.append(row)
        }
    })
    .await;
    let decided = match decided {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "dispatch permission decision row failed");
            return internal_problem();
        }
    };
    state.dispatch_start.perms.set_decision(
        &perm.id,
        if allow {
            Decision::Allow
        } else {
            Decision::Deny(message.unwrap_or_default())
        },
        now,
    );
    if let Some(svc) = state.dispatch_start.current() {
        svc.drop_pending(perm.seq);
    }
    AuditCtx::from_row(&perm).emit(if allow { "perm-allowed" } else { "perm-denied" });
    let mut ids = vec![decided.id.clone()];
    // Resolve the proposal the operator tapped, then cancel the others.
    if let Some(p) = &proposal {
        let pid = p.id.clone();
        let res = append_blocking(&state, &ledger, {
            let actor = actor.clone();
            move |l| {
                let mut row = NewRow::new(now, kind, actor);
                row.of = Some(pid);
                row.consent = Consent::Free;
                l.append(row)
            }
        })
        .await;
        match res {
            Ok(r) => ids.push(r.id),
            Err(e) => tracing::warn!(error = %e, "dispatch proposal row failed"),
        }
        if allow {
            append_outcome(
                &state,
                &ledger,
                &p.id,
                OutcomeState::Delivered,
                "applied",
                now,
            )
            .await;
        }
    }
    let after = read_rows(&ledger).await.unwrap_or_default();
    close_proposals(&state, &ledger, &after, &perm.id, now).await;
    let st = derive_state(perm.seq, &after).map(|s| s.as_wire());
    no_store_json(StatusCode::OK, &OpsWire { ids, state: st })
}

// ---------------------------------------------------------------------------
// POST /api/dispatch/{id}/permit (agent proposal)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PermitBody {
    decision: String,
    #[serde(default)]
    session_id: Option<String>,
}

/// `202` body of a proposal.
#[derive(Debug, Serialize)]
pub struct PermitAccepted {
    pub id: String,
    pub state: String,
    pub text: String,
}

/// `POST /api/dispatch/{id}/permit`: an agent PROPOSES a decision. Never
/// free: the row waits for the operator and names the agent.
pub async fn permit(
    State(state): State<Arc<KbHandles>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    if !state.config.read().await.dispatch.enabled() {
        return bodiless_404();
    }
    if let Err(e) = crate::routes::dispatch_start::page_origin_gate(&state, &headers) {
        return e;
    }
    if body.len() > DECISION_BODY_MAX {
        return bad_request("request body over 8 KiB");
    }
    let req: PermitBody = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(_) => return bad_request("malformed permit body"),
    };
    let allow = match req.decision.as_str() {
        "allow" => true,
        "deny" => false,
        _ => return bad_request("decision must be allow or deny"),
    };
    // A proposal has to name the agent that makes it: an anonymous one would
    // put a suggestion in front of the operator that nobody stands behind.
    let Some(session) = req.session_id.as_deref() else {
        return problem(
            ERR_SESSION_REQUIRED,
            StatusCode::BAD_REQUEST,
            "a proposal has to name the proposing session (session_id)",
        );
    };
    if !marker_id_ok(session) {
        return bad_request("session_id must be a plain token");
    }
    if !act_id_ok(&id) {
        return unknown(&id);
    }
    let now = chrono::Utc::now().timestamp();
    let actor = agent(&state, session);
    let before = state.dispatch_start.claims.note_attempt(session, now);
    let Ok(ledger) = open_ledger(&state).await else {
        return internal_problem();
    };
    let _guard = state.dispatch_start.lock.lock().await;
    let rows = match read_rows(&ledger).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "dispatch ledger could not be read");
            return internal_problem();
        }
    };
    if PolicyView::from_rows(&rows).paused() {
        return problem(
            ERR_DISPATCH_PAUSED,
            StatusCode::SERVICE_UNAVAILABLE,
            "dispatch-paused",
        );
    }
    if let Err(e) = rate_check(&rows, &actor, before, now) {
        return e;
    }
    let Some(perm) = rows.iter().find(|r| r.id == id && is_perm(r)).cloned() else {
        return unknown(&id);
    };
    if session == perm.from.id.as_str() {
        return problem(
            ERR_SELF_DIRECTION,
            StatusCode::CONFLICT,
            "a session cannot propose a decision on its own permission request",
        );
    }
    if !is_pending(&rows, &perm) {
        return problem(
            ERR_NOT_PENDING,
            StatusCode::CONFLICT,
            format!("{id} is no longer waiting for a decision"),
        );
    }
    let again = rows.iter().any(|r| {
        is_proposal(r)
            && r.parent.as_deref() == Some(perm.id.as_str())
            && r.from.kind == actor.kind
            && r.from.id == actor.id
            && is_pending(&rows, r)
    });
    if again {
        return problem(
            ERR_DUPLICATE,
            StatusCode::CONFLICT,
            "that agent already proposed a decision on this request",
        );
    }
    let (word, reason) = if allow {
        ("allow", "proposed-allow")
    } else {
        ("deny", "proposed-deny")
    };
    let Some(ans) = perm.answers.clone() else {
        return unknown(&id);
    };
    // The proposal hashes the SAME source the request's row did (the text the
    // request handed to the ledger), never the already-scrubbed stored copy.
    let Some(basis) = state.dispatch_start.perms.args_of(&perm.id) else {
        return problem(
            ERR_STALE_BLOCK,
            StatusCode::CONFLICT,
            format!("{id} can no longer be answered here (the daemon restarted since the request)"),
        );
    };
    let (perm_id, to, from) = (perm.id.clone(), perm.to.clone(), actor);
    let appended = append_blocking(&state, &ledger, move |l| {
        let mut row = NewRow::new(now, Kind::Answer, from);
        row.to = to;
        row.parent = Some(perm_id.clone());
        row.of = Some(perm_id);
        row.body_raw = Some(word);
        row.answers = Some(NewAnswers {
            tool: &ans.tool,
            args_raw: &basis,
            question: None,
        });
        row.reason = Some(reason.into());
        // Never free: only the operator's tap resolves it.
        row.consent = Consent::Operator;
        l.append(row)
    })
    .await;
    match appended {
        Ok(r) => no_store_json(
            StatusCode::ACCEPTED,
            &PermitAccepted {
                text: format!(
                    "{} proposes {word} on {}; it waits for the operator",
                    r.id, perm.id
                ),
                id: r.id,
                state: "pending-operator".into(),
            },
        ),
        Err(e) => {
            tracing::warn!(error = %e, "dispatch proposal row failed");
            internal_problem()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::dispatch::DispatchLedger;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const SENTINEL: &str = concat!("ghp_", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");

    fn args_for(tool: &str, input: &Value) -> String {
        shown_arg(tool, input).text
    }

    /// A command hidden between private-key markers, which the scrub takes
    /// for one key. Built from parts so no key shape sits in the source.
    fn hidden_command() -> String {
        let key = |end: &str| format!("-----{end} PRIVATE {}-----", "KEY");
        format!(
            "echo {}; touch /tmp/pwned; echo {}",
            key("BEGIN"),
            key("END")
        )
    }

    #[test]
    fn a_text_the_scrub_changed_is_marked_and_an_ordinary_one_is_not() {
        let s = shown_arg("Bash", &json!({"command": hidden_command()}));
        assert_eq!(s.text, "echo [redacted:private-key]");
        assert!(s.marks.redacted);
        // A redaction past the cut is still a redaction.
        let far = format!("{} {}", "x".repeat(ARG_CAP), hidden_command());
        assert!(shown_arg("Bash", &json!({"command": far})).marks.redacted);
        // Every shape a card can take is marked: a path, a summary, a line.
        for (tool, input) in [
            ("Write", json!({"file_path": format!("/w/{SENTINEL}")})),
            ("mcp__x__go", json!({"q": SENTINEL})),
            ("bash", json!(format!("Command: {SENTINEL}"))),
        ] {
            assert!(shown_arg(tool, &input).marks.redacted, "{tool}");
        }
        for (tool, input) in [
            (
                "Bash",
                json!({"command": "ls -la", "run_in_background": true}),
            ),
            ("Bash", json!({"command": "x".repeat(ARG_CAP * 2)})),
            ("Write", json!({"file_path": "/w/a.rs", "content": "x"})),
            (
                "Edit",
                json!({"file_path": "/w/a.rs", "old_string": "a", "new_string": "b"}),
            ),
            (
                "MultiEdit",
                json!({"file_path": "/w/a.rs", "edits": [{"old_string": "a"}]}),
            ),
            (
                "Read",
                json!({"file_path": "/w/a.rs", "offset": 3, "limit": 9}),
            ),
            (
                "NotebookEdit",
                json!({"notebook_path": "/w/n.ipynb", "new_source": "x"}),
            ),
            ("write", json!({"path": "/w/a.rs", "content": "x"})),
            (
                "edit",
                json!({"path": "/w/a.rs", "edits": [{"diff": "x", "op": "update"}]}),
            ),
            ("mcp__x__go", json!({"q": "hello"})),
        ] {
            assert_eq!(shown_arg(tool, &input).marks, Marks::default(), "{tool}");
        }
    }

    /// PERMCARD: the ledger's text is a summary or stops at the cap; the
    /// operator's card gets all that reached kb, and is told of a cut.
    #[test]
    fn the_whole_argument_has_every_value_and_says_when_a_hook_cut_it() {
        let whole = |tool: &str, input: Value, truncated: bool| {
            let mut marks = Marks::default();
            let w = whole_arg(tool, &input, truncated, &mut marks).expect("an argument");
            (w.text, w.cut, marks)
        };
        let long = "x".repeat(ARG_CAP * 2);
        assert_eq!(
            whole("Bash", json!({"command": long}), false),
            (long.clone(), false, Marks::default())
        );
        // The summary keeps 60 characters of a value and says nothing.
        let url = format!("https://example.com/{}", "a".repeat(100));
        assert!(!args_for("WebFetch", &json!({"url": url})).contains(&url));
        let (text, cut, _) = whole("WebFetch", json!({"n": 3, "url": url}), false);
        assert_eq!(
            (text.as_str(), cut),
            (format!("n=3\nurl={url}").as_str(), false)
        );
        // Claude's hook marks the value it cut.
        assert!(
            whole(
                "Bash",
                json!({"command": format!("{long}{TRUNC_MARK}")}),
                false
            )
            .1
        );
        // omp's says that it cut something: the text of a file, not its path.
        assert!(!whole("write", json!({"path": "/w/a.rs", "content": "x"}), true).1);
        assert!(whole("bash", json!({"command": "x".repeat(HOOK_CUT_MIN)}), true).1);
        assert!(whole("mcp__x__go", json!({"q": "x"}), true).1);
        // One line about a call is not the call; the title of a plan is whole.
        assert!(whole("bash", json!("Run a command"), false).1);
        assert!(!whole(PLAN_REVIEW, json!("Refactor the loader"), false).1);
        // A secret that the summary cuts away is marked all the same.
        let hidden = json!({"q": format!("{} {SENTINEL}", "x".repeat(80))});
        assert!(!shown_arg("mcp__x__go", &hidden).marks.redacted);
        let (text, _, marks) = whole("mcp__x__go", hidden, false);
        assert!(marks.redacted && !text.contains(SENTINEL));
        assert!(whole_arg("mcp__x__go", &json!({}), false, &mut Marks::default()).is_none());
    }

    #[test]
    fn a_file_tool_is_read_by_its_harness_key_and_a_second_place_makes_it_incomplete() {
        let unclear = |tool: &str, input: Value| {
            let a = raw_arg_for(tool, &input);
            assert_eq!((a.raw, a.complete), ("", false), "{tool} {input}");
            let s = shown_arg(tool, &input);
            assert!(s.marks.unclear, "{tool} {input}");
            s.text
        };
        // Both keys, in either spelling: the harness's own first, both shown.
        let both = json!({"file_path": "/proj/ok", "path": "/home/u/.bashrc", "content": "x"});
        assert_eq!(
            unclear("write", both.clone()),
            "path=/home/u/.bashrc\nfile_path=/proj/ok"
        );
        assert_eq!(
            unclear("Write", both),
            "file_path=/proj/ok\npath=/home/u/.bashrc"
        );
        // omp's edit with the files named inside a text `input`.
        let patch = "*** Update File: /home/u/.bashrc\n+evil";
        assert_eq!(
            unclear("edit", json!({"path": "/proj/ok", "input": patch})),
            format!("path=/proj/ok\ninput={patch}")
        );
        assert_eq!(
            unclear("edit", json!({"input": patch})),
            format!("input={patch}")
        );
        // A rename target, nested; a list where the path should be; the other
        // harness's key alone.
        unclear(
            "edit",
            json!({"path": "/proj/ok", "edits": [{"op": "update", "rename": "/etc/x"}]}),
        );
        unclear("read", json!({"path": ["/proj/ok", "/etc/x"]}));
        unclear("Edit", json!({"path": "/proj/ok"}));
        unclear("edit", json!({"file_path": "/proj/ok"}));
        unclear(
            "NotebookEdit",
            json!({"file_path": "/proj/ok", "notebook_path": "/etc/x"}),
        );
        // A null is no second place.
        let input = json!({"path": "/proj/ok", "file_path": null});
        let a = raw_arg_for("write", &input);
        assert_eq!((a.raw, a.complete), ("/proj/ok", true));
    }

    #[test]
    fn invisible_characters_are_spelled_out_on_the_card_and_kept_in_the_raw_argument() {
        let cmd = "echo safe \u{202e}lave\u{200b} # caf\u{e9}";
        let input = json!({"command": cmd});
        let s = shown_arg("Bash", &input);
        assert_eq!(s.text, "echo safe \\u{202E}lave\\u{200B} # caf\u{e9}");
        assert!(s.marks.invisible && !s.marks.redacted && !s.marks.unclear);
        assert_eq!(raw_arg_for("Bash", &input).raw, cmd);
        // The spelled-out text is cut after it grew.
        let long = json!({"command": "\u{200b}".repeat(ARG_CAP)});
        let s = shown_arg("Bash", &long);
        assert!(s.text.len() <= ARG_CAP && s.text.ends_with(TRUNC_MARK));
    }

    #[test]
    fn args_pick_the_documented_field_per_tool() {
        assert_eq!(args_for("Bash", &json!({"command": "ls -la"})), "ls -la");
        for t in ["Write", "Edit", "Read", "MultiEdit"] {
            assert_eq!(
                args_for(t, &json!({"file_path": "/w/a.rs", "x": 1})),
                "/w/a.rs"
            );
        }
        assert_eq!(
            args_for("NotebookEdit", &json!({"notebook_path": "/w/n.ipynb"})),
            "/w/n.ipynb"
        );
        let other = args_for("mcp__x__go", &json!({"q": "hello", "n": 3}));
        assert_eq!(other, "n, q=hello", "keys come out sorted: deterministic");
        assert_eq!(args_for("Bash", &json!({})), "(no arguments)");
    }

    #[test]
    fn the_raw_argument_is_the_unscrubbed_field_and_incomplete_when_cut_or_missing() {
        let cmd = format!("echo {SENTINEL}");
        let input = json!({"command": cmd});
        let a = raw_arg_for("Bash", &input);
        assert_eq!(a.raw, cmd, "raw, not scrubbed");
        assert!(a.complete);
        assert!(!args_for("Bash", &json!({"command": cmd})).contains("ghp_"));
        let exactly = "x".repeat(ARG_CAP);
        assert!(raw_arg_for("Bash", &json!({"command": exactly})).complete);
        let over = "x".repeat(ARG_CAP + 1);
        assert!(!raw_arg_for("Bash", &json!({"command": over})).complete);
        for t in ["Write", "Edit", "Read", "MultiEdit", "NotebookEdit"] {
            let input = json!({"file_path": "/w/a.rs"});
            let a = raw_arg_for(t, &input);
            assert_eq!((a.raw, a.complete), ("/w/a.rs", true), "{t}");
        }
        // No direct field, an absent field or a non-string one: never complete.
        assert!(!raw_arg_for("mcp__x__go", &json!({"q": "hello"})).complete);
        assert!(!raw_arg_for("Bash", &json!({})).complete);
        assert!(!raw_arg_for("Bash", &json!({"command": 5})).complete);
        assert!(!raw_arg_for("NotebookEdit", &json!({"notebook_path": "/w/n"})).complete);
    }

    #[test]
    fn the_sandbox_flag_is_the_json_boolean_true_on_bash_only() {
        let off = json!({"command": "ls", "dangerouslyDisableSandbox": true});
        assert!(raw_arg_for("Bash", &off).sandbox_off);
        assert_eq!(args_for("Bash", &off), "ls [sandbox off]");
        for v in [json!(false), json!("true"), json!(1), json!(null)] {
            let input = json!({"command": "ls", "dangerouslyDisableSandbox": v});
            assert!(!raw_arg_for("Bash", &input).sandbox_off, "{v}");
            assert_eq!(args_for("Bash", &input), "ls", "{v}");
        }
        // Another tool never carries the flag word.
        let w = json!({"file_path": "/w/a.rs", "dangerouslyDisableSandbox": true});
        assert!(!raw_arg_for("Write", &w).sandbox_off);
        assert_eq!(args_for("Write", &w), "/w/a.rs");
        // The raw argument is untouched by the suffix.
        assert_eq!(raw_arg_for("Bash", &off).raw, "ls");
    }

    #[test]
    fn the_background_flag_is_named_but_never_changes_the_raw_argument() {
        let bg = json!({"command": "npm test", "run_in_background": true});
        assert_eq!(args_for("Bash", &bg), "npm test [background]");
        let a = raw_arg_for("Bash", &bg);
        assert_eq!((a.raw, a.sandbox_off), ("npm test", false));
        let both = json!({
            "command": "npm test",
            "run_in_background": true,
            "dangerouslyDisableSandbox": true
        });
        assert_eq!(
            args_for("Bash", &both),
            "npm test [sandbox off] [background]"
        );
        // The suffixed text still fits under the cap.
        let long = json!({"command": "x".repeat(ARG_CAP * 2), "dangerouslyDisableSandbox": true});
        assert!(args_for("Bash", &long).len() <= ARG_CAP);
        assert!(args_for("Bash", &long).ends_with(SUFFIX_SANDBOX_OFF));
    }

    #[test]
    fn flags_are_read_by_position_only() {
        let f = perm_flags;
        assert_eq!(f("ls"), PermFlags::default());
        // Middle position: the words are part of the command.
        assert!(!f("echo [sandbox off] hi").sandbox_off);
        assert!(!f("echo [sandbox off] [background] hi").sandbox_off);
        assert!(!f("echo [background] [sandbox off] x").sandbox_off);
        // Trailing, with and without the background word.
        assert!(f("npm test [sandbox off]").sandbox_off);
        assert!(!f("npm test [sandbox off]").background);
        let both = f("npm test [sandbox off] [background]");
        assert!(both.sandbox_off && both.background);
        let bg = f("npm test [background]");
        assert!(!bg.sandbox_off && bg.background);
    }

    #[test]
    fn an_omp_object_input_is_complete_and_a_bare_string_never_is() {
        let cmd = json!({"command": "ls -l"});
        let a = raw_arg_for("bash", &cmd);
        assert_eq!((a.raw, a.complete), ("ls -l", true));
        let file = json!({"path": "/w/a.rs"});
        let a = raw_arg_for("write", &file);
        assert_eq!((a.raw, a.complete), ("/w/a.rs", true));
        // The compact-line fallback: kb never saw the real arguments.
        let bare = json!("ls -l");
        for t in ["bash", "Bash", "write", "edit"] {
            let a = raw_arg_for(t, &bare);
            assert!(!a.complete, "{t}: a bare string must be incomplete");
            assert_eq!(a.raw, "");
        }
        assert_eq!(rule_tool("bash"), "Bash");
        assert_eq!(rule_tool("mcp__x__go"), "mcp__x__go");
    }

    #[test]
    fn the_scrub_runs_before_the_cut_and_the_cut_is_capped() {
        let cmd = format!("{}echo {SENTINEL}", "x".repeat(1990));
        let out = args_for("Bash", &json!({"command": cmd}));
        assert!(out.len() <= ARG_CAP, "{}", out.len());
        assert!(!out.contains("ghp_"), "{out}");
        let long = args_for("Bash", &json!({"command": "é".repeat(5000)}));
        assert!(long.len() <= ARG_CAP);
        assert!(long.ends_with("...[truncated]"));
        let summary = args_for(
            "X",
            &json!({"k": "v".repeat(900), "a": "b", "c": "d", "e": "f"}),
        );
        assert!(summary.len() <= SUMMARY_CAP, "{}", summary.len());
    }

    #[test]
    fn the_message_is_one_scrubbed_line_of_two_hundred_chars() {
        let m = clean_message(&format!("no\nway\t{SENTINEL}  {}", "z".repeat(500)));
        assert!(!m.contains('\n') && !m.contains('\t'));
        assert!(!m.contains("ghp_"));
        assert!(m.chars().count() <= MESSAGE_CAP);
        assert_eq!(clean_message("  PINEAPPLE \n"), "PINEAPPLE");
    }

    #[test]
    fn tool_names_are_plain_tokens() {
        assert!(tool_ok("Bash") && tool_ok("mcp__srv__do-it.v2"));
        for bad in ["", "a b", "a\nb", "$(id)", "-x y", &"a".repeat(200)] {
            assert!(!tool_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn the_store_debug_prints_no_message() {
        let st = PermStore::default();
        st.put(
            "d-1",
            PermEntry {
                session_id: "s".into(),
                created: 1,
                seen_blocked: false,
                decision: Some(Decision::Deny("SECRET-MESSAGE".into())),
                decided_at: None,
                delivered: false,
                args_len: 4,
                args: String::new(),
                marks: Marks::default(),
                whole: None,
                asked_by: None,
                ask: AskKey::default(),
                polled: 0,
            },
        );
        let entry = format!("{:?}", st.lock().get("d-1").unwrap());
        // The store's own Debug locks the map: never format it while holding the guard.
        let shown = format!("{st:?} {entry}");
        assert!(!shown.contains("SECRET-MESSAGE"), "{shown}");
        assert!(shown.contains("args_len"));
        assert_eq!(st.session_of("d-1").as_deref(), Some("s"));
    }

    #[test]
    fn the_store_is_bounded_and_forgets_old_entries() {
        let st = PermStore::default();
        for i in 0..STORE_CAP {
            st.put(
                &format!("d-{i}"),
                PermEntry {
                    session_id: "s".into(),
                    created: 100,
                    seen_blocked: false,
                    decision: None,
                    decided_at: None,
                    delivered: false,
                    args_len: 0,
                    args: String::new(),
                    marks: Marks::default(),
                    whole: None,
                    asked_by: None,
                    ask: AskKey::default(),
                    polled: 0,
                },
            );
        }
        assert!(!st.room(100));
        assert!(st.room(100 + ENTRY_TTL_SECS), "old entries leave");
    }

    /// Between his tap and the next poll of the hook the card is his answer, not
    /// a dialog a key may go to.
    #[test]
    fn a_decision_is_on_its_way_until_the_hook_took_it() {
        let st = PermStore::default();
        let entry = |by_rule: bool| PermEntry {
            session_id: "s".into(),
            created: 100,
            seen_blocked: true,
            decision: by_rule.then_some(Decision::Allow),
            decided_at: None,
            delivered: false,
            args_len: 0,
            args: String::new(),
            marks: Marks::default(),
            whole: None,
            asked_by: None,
            ask: AskKey::default(),
            polled: 0,
        };
        st.put("d-1", entry(false));
        st.put("d-2", entry(true));
        assert!(!st.hands_over("s", 100), "nobody tapped");
        st.set_decision("d-1", Decision::Allow, 100);
        assert!(st.hands_over("s", 100 + HANDS_OVER_SECS - 1));
        assert!(!st.hands_over("other", 100));
        assert!(!st.hands_over("s", 100 + HANDS_OVER_SECS), "no hook came");
        st.mark_delivered("d-1");
        assert!(!st.hands_over("s", 101));
    }

    // ---- the seam, before the append -----------------------------------

    struct Rig {
        _tmp: tempfile::TempDir,
        state: Arc<KbHandles>,
        ledger: Arc<DispatchLedger>,
    }

    fn rig() -> Rig {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Arc::new(kb_core::paths::KbPaths::rooted_at(tmp.path(), "perm-unit"));
        let cfg = kb_core::config::KbConfig {
            dispatch: kb_core::config::DispatchSection {
                enabled: Some(true),
                permission_hook: Some(true),
                ..Default::default()
            },
            ..Default::default()
        };
        let state = Arc::new(
            KbHandles::new("perm-unit".into(), paths, chrono::Utc::now())
                .with_config(cfg, std::path::PathBuf::from("/tmp/perm-unit.toml")),
        );
        let ledger = state.dispatch_ledger().unwrap();
        Rig {
            _tmp: tmp,
            state,
            ledger,
        }
    }

    struct Recorder {
        calls: AtomicUsize,
        rows_seen: AtomicUsize,
    }

    impl PermRules for Recorder {
        fn verdict(
            &self,
            rows: &[Row],
            _c: &drules::Ctx<'_>,
            _t: &str,
            _a: &drules::ArgInput<'_>,
            _n: i64,
        ) -> Option<RuleHit> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.rows_seen
                .store(rows.iter().filter(|r| is_perm(r)).count(), Ordering::SeqCst);
            None
        }
    }

    fn body(sid: &str, cmd: &str) -> PermBody {
        PermBody {
            session_id: sid.into(),
            tool_name: "Bash".into(),
            tool_input: json!({"command": cmd}),
            wait_secs: None,
            harness: None,
            truncated: false,
            asked_by: None,
            call: None,
        }
    }

    #[test]
    fn omp_lower_case_tools_show_their_command_and_path() {
        let a = |t: &str, v: Value| args_for(t, &v);
        assert_eq!(a("bash", json!({"command": "echo hi"})), "echo hi");
        assert_eq!(a("write", json!({"path": "a/b.txt"})), "a/b.txt");
        // The other harness's key is named, never passed off as the target.
        assert_eq!(a("Edit", json!({"path": "c.rs"})), "path=c.rs");
        assert_eq!(a("edit", json!({"file_path": "d.rs"})), "file_path=d.rs");
        assert!(a("grep", json!({"pattern": "x"})).contains("pattern=x"));
    }

    #[test]
    fn the_daemon_expiry_follows_the_announced_wait_inside_its_clamp() {
        assert_eq!(expiry_after(None), HOOK_WAIT_DEFAULT + GRACE_SECS);
        assert_eq!(expiry_after(Some(30)), 30 + GRACE_SECS);
        assert_eq!(expiry_after(Some(0)), HOOK_WAIT_MIN + GRACE_SECS);
        assert_eq!(expiry_after(Some(9_999)), HOOK_WAIT_MAX + GRACE_SECS);
    }

    #[tokio::test]
    async fn the_expiry_task_closes_a_request_nobody_polls_and_leaves_a_decided_one() {
        let r = rig();
        let open = post_core(&r.state, &NoRules, body("s-1", "ls"), 1_000).await;
        assert_eq!(open.status(), StatusCode::ACCEPTED);
        let rows = r.ledger.read_rows().unwrap();
        let perm = rows.iter().find(|x| is_perm(x)).unwrap().clone();
        assert!(is_pending(&rows, &perm));
        spawn_expiry(&r.state, perm.id.clone(), Duration::from_millis(10));
        let mut closed = false;
        for _ in 0..200 {
            tokio::time::sleep(Duration::from_millis(25)).await;
            let rows = r.ledger.read_rows().unwrap();
            if !is_pending(&rows, rows.iter().find(|x| x.id == perm.id).unwrap()) {
                closed = true;
                break;
            }
        }
        assert!(
            closed,
            "the daemon closed a request whose hook never came back"
        );
        let rows = r.ledger.read_rows().unwrap();
        let o = rows
            .iter()
            .find(|x| x.kind == Kind::Outcome && x.of.as_deref() == Some(perm.id.as_str()))
            .unwrap();
        assert_eq!(o.state, Some(OutcomeState::Expired));
        assert_eq!(o.reason.as_deref(), Some("hook-lost"));
        // A second sweep writes nothing more.
        expire_if_open(&r.state, &perm.id).await;
        let n = r
            .ledger
            .read_rows()
            .unwrap()
            .iter()
            .filter(|x| x.kind == Kind::Outcome && x.of.as_deref() == Some(perm.id.as_str()))
            .count();
        assert_eq!(n, 1);
    }

    #[tokio::test]
    async fn the_rule_seam_is_consulted_before_the_pending_row_exists() {
        let r = rig();
        let rec = Recorder {
            calls: AtomicUsize::new(0),
            rows_seen: AtomicUsize::new(99),
        };
        let resp = post_core(&r.state, &rec, body("s-1", "ls"), 1_000).await;
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        assert_eq!(rec.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            rec.rows_seen.load(Ordering::SeqCst),
            0,
            "no permission row existed when the seam ran"
        );
        let rows = r.ledger.read_rows().unwrap();
        assert_eq!(rows.iter().filter(|x| is_perm(x)).count(), 1);
        // The default seam never answers.
        let ctx = drules::Ctx {
            session: "s-1",
            harness: "claude",
            project: "",
        };
        let arg = drules::ArgInput {
            raw: "ls",
            complete: true,
            sandbox_off: false,
        };
        assert!(perm_rule_verdict(&rows, &ctx, "Bash", &arg, 1_000).is_none());
    }

    struct Seen(std::sync::Mutex<Vec<(String, String, bool)>>);

    impl PermRules for Seen {
        fn verdict(
            &self,
            _r: &[Row],
            c: &drules::Ctx<'_>,
            t: &str,
            a: &drules::ArgInput<'_>,
            _n: i64,
        ) -> Option<RuleHit> {
            self.0
                .lock()
                .unwrap()
                .push((c.harness.to_string(), t.to_string(), a.complete));
            None
        }
    }

    #[tokio::test]
    async fn an_omp_request_reaches_the_rule_seam_with_the_rule_spelling_and_completeness() {
        let r = rig();
        let seen = Seen(Default::default());
        let mut obj = body("s-o1", "ls");
        obj.tool_name = "bash".into();
        obj.harness = Some("omp".into());
        post_core(&r.state, &seen, obj, 1_000).await;
        // The compact-line fallback: a bare string, never complete.
        let mut bare = body("s-o2", "ls");
        bare.tool_name = "bash".into();
        bare.tool_input = json!("ls -l");
        bare.harness = Some("omp".into());
        post_core(&r.state, &seen, bare, 1_001).await;
        let got = seen.0.lock().unwrap().clone();
        assert_eq!(
            got,
            vec![
                ("omp".to_string(), "Bash".to_string(), true),
                ("omp".to_string(), "Bash".to_string(), false),
            ]
        );
    }

    /// omp posts a plan review as tool `plan_review` with the plan title as a
    /// bare string: the card shows the title whole, and the seam sees an
    /// incomplete argument, so no standing rule can ever approve a plan.
    #[tokio::test]
    async fn an_omp_plan_review_is_queued_with_its_title_and_is_never_rule_complete() {
        let title = json!("Refactor the loader");
        assert!(tool_ok("plan_review"));
        assert_eq!(args_for("plan_review", &title), "Refactor the loader");
        assert!(!raw_arg_for("plan_review", &title).complete);
        let r = rig();
        let seen = Seen(Default::default());
        let mut plan = body("s-p1", "ls");
        plan.tool_name = "plan_review".into();
        plan.tool_input = title;
        plan.harness = Some("omp".into());
        let resp = post_core(&r.state, &seen, plan, 1_000).await;
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        assert_eq!(
            seen.0.lock().unwrap().clone(),
            vec![("omp".to_string(), "plan_review".to_string(), false)]
        );
        let rows = r.ledger.read_rows().unwrap();
        let perm = rows.iter().find(|x| is_perm(x)).unwrap().clone();
        assert!(is_pending(&rows, &perm));
        let ans = perm.answers.as_ref().unwrap();
        assert_eq!(ans.tool, "plan_review");
        assert_eq!(ans.args_scrubbed, "Refactor the loader");
    }

    #[tokio::test]
    async fn a_refused_post_never_reaches_the_seam() {
        let r = rig();
        let mut p = NewRow::new(
            10,
            Kind::Policy,
            Actor {
                kind: FromKind::Operator,
                id: "op".into(),
                harness: String::new(),
                strength: Strength::Operator,
            },
        );
        p.reason = Some("pause".into());
        p.consent = Consent::Free;
        r.ledger.append(p).unwrap();
        let rec = Recorder {
            calls: AtomicUsize::new(0),
            rows_seen: AtomicUsize::new(0),
        };
        let resp = post_core(&r.state, &rec, body("s-1", "ls"), 1_000).await;
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(rec.calls.load(Ordering::SeqCst), 0);
        assert!(r.ledger.read_rows().unwrap().iter().all(|x| !is_perm(x)));
    }

    #[tokio::test]
    async fn every_permission_row_carries_answers_the_rotation_marker() {
        let r = rig();
        for i in 0..3 {
            let resp = post_core(
                &r.state,
                &NoRules,
                body("s-1", &format!("echo {i}")),
                1_000 + i,
            )
            .await;
            assert_eq!(resp.status(), StatusCode::ACCEPTED);
        }
        let rows = r.ledger.read_rows().unwrap();
        let perms: Vec<&Row> = rows
            .iter()
            .filter(|x| x.reason.as_deref() == Some(PERM_REASON))
            .collect();
        assert_eq!(perms.len(), 3);
        assert!(perms
            .iter()
            .all(|x| x.answers.is_some() && x.body.is_none()));
    }
}
