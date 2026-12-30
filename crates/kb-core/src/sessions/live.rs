//! LSC-1 — the live-sessions cockpit's two-axis state model
//! (`docs/research/kb-live-sessions-cockpit-2026-08.html` §3 "The model:
//! two axes, not three buckets") plus the Claude Code transcript adapter
//! (§4 "Collection, harness by harness" → "Claude Code — the dominant
//! case", §12 "Evidence appendix").
//!
//! The whole discipline in one sentence: **who holds the ball** (agent /
//! human / ended) and **how long since it moved** (seconds + a confidence
//! label) are INDEPENDENT axes. Silence never flips the holder axis — a
//! twenty-minute `cargo build` appends nothing to the transcript, so a
//! recency-only rule would misread a working session as "waiting on you".
//! [`derive_state`] is the one pure function that turns the two axes into
//! the six lanes the design names; [`classify_claude_transcript`] is the
//! ONLY adapter this phase ships (Claude Code is ~90% of the value per the
//! design's measured evidence: 55 main transcripts / 191 MB vs. 4 Codex
//! rollouts in the same 14-day window).
//!
//! This module is pull-only / direct-disk (design phase L1): no daemon, no
//! HTTP, no storage. It reuses [`super::tail`]'s byte-offset discipline in
//! spirit (bounded, never-full-parse reads) but not its exact bootstrap
//! window — a live-status classifier wants "at most the last
//! [`super::constants::LIVE_TAIL_BYTES`], first partial line discarded",
//! which is the validated Python spike's `tail_records` shape (§12), not
//! `tail::read_bootstrap_window`'s additional trailing-line trim (that
//! helper feeds `session_view`, which needs a clean line-bounded window to
//! join against; this module tolerates — and skips with a warn — a torn
//! trailing line instead, since JSON parse failure already IS the "skip
//! it" signal here). A valid suffix is not recovered.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use super::constants::{
    ABANDON_AFTER_SECS, COLD_AFTER_SECS, LIVE_TAIL_BYTES, STALL_AFTER_SECS,
    TOOL_EVIDENCE_QUIET_SECS,
};
use super::HARNESS_DEFAULT;
use crate::session_scrub::{scrub_transcript, ScrubOptions};

/// Who holds the conversational ball. `Ended` is reserved for an explicit
/// end signal (design §4's Claude Code `SessionEnd` hook, L3) — the
/// transcript-only adapter in this module (§B) can never produce it, since
/// nothing in a Claude Code JSONL transcript records "the session ended";
/// only the hook does.
///
/// LSC-2 — `ts_rs::TS` derive added (purely additive, gated behind the same
/// `ts-export` feature every other wire-facing kb-core enum uses, e.g.
/// `TouchesConfidence`): `routes::sessions::LiveStatusRow` (kb-server)
/// embeds this enum directly rather than re-stringifying it, so the SPA
/// binding generator needs a real `TS` impl to reference.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Holder {
    Agent,
    Human,
    /// Wire value `"none"` (design §5's holder vocabulary is
    /// `agent | human | none`) — `Ended` is the honest Rust name for what
    /// the wire calls the absence of a current holder.
    #[serde(rename = "none")]
    Ended,
}

/// The six lanes [`derive_state`] can return. `PresumedEnded` is reached by
/// an agent-held session that has been silent for `abandon_after_secs`
/// (`Holder::Agent`, no beat for that long: the process likely died without
/// writing a close). A `Holder::Human` session never reaches it (it goes
/// `Waiting` then `Cold`), and `Holder::Ended` is `Finished`.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveState {
    Working,
    Stalled,
    Waiting,
    Cold,
    Finished,
    PresumedEnded,
}

/// How we know what we know — never decoration (design §5): it's what lets
/// the UI/CLI tell the truth about a session it learned about from a stale
/// capture rather than a live signal.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StateSource {
    /// A harness push hook fired (L2/L3 — not produced by this module).
    Hook,
    /// Pulled by reading the harness's own transcript file directly — what
    /// [`classify_claude_transcript`] produces.
    Transcript,
    /// Rebuilt from a landed, durable capture row on daemon boot (L2 — not
    /// produced by this module).
    Capture,
}

/// [`StateSource`] → confidence is a fixed mapping (design §5), not an
/// independent input — see [`derive_state`].
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    Observed,
    Inferred,
    Presumed,
}

/// The two ratified thresholds (design §3, `constants::STALL_AFTER_SECS` /
/// `constants::COLD_AFTER_SECS`) — a struct rather than bare constants so
/// [`derive_state`] stays a pure function of its arguments (testable with
/// synthetic thresholds, never reaching for the ambient constant itself).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LivePolicy {
    /// Seconds an `Agent`-held session may sit silent before it escalates
    /// from `working` to `stalled` (never to `waiting` — see module docs).
    pub stall_after_secs: i64,
    /// Seconds a `Human`-held session may sit silent before it escalates
    /// from `waiting` to `cold`.
    pub cold_after_secs: i64,
    /// Seconds an `Agent`-held session may sit silent before we stop
    /// asserting it is in progress at all and report `presumed_ended`. See
    /// [`ABANDON_AFTER_SECS`] for why the stall horizon alone isn't enough.
    pub abandon_after_secs: i64,
}

impl Default for LivePolicy {
    /// The ratified defaults from `constants.rs`.
    fn default() -> Self {
        Self {
            stall_after_secs: STALL_AFTER_SECS,
            cold_after_secs: COLD_AFTER_SECS,
            abandon_after_secs: ABANDON_AFTER_SECS,
        }
    }
}

/// One live session row — the CLI's (and, later, the wire's) unit of
/// display. Field set matches the LSC-1 work order's illustrative struct
/// with two DOCUMENTED deviations, both additive (nothing was dropped or
/// renamed):
///
/// - `why` — not in the illustrative list, but rule 3 of the Claude Code
///   adapter (§4) explicitly requires "keep the two user kinds
///   distinguishable in a why/debug field" and §C's CLI spec asks for a
///   rendered "why/debug tag" column — there is nowhere else honest to put
///   this than on the row itself.
/// - `version` — §B's "metadata to extract while tailing" lists it
///   explicitly; dropping it after parsing it would be silent data loss for
///   no reason.
///
/// This struct's serde derive uses its own field names, NOT the design
/// §5 wire contract's shape verbatim (`since` is a single ISO-8601 string
/// there; here it's the pair `since_unix`/`since_secs`, exactly as A's type
/// list specifies) — reconciling to the exact `kb-live/1` wire shape is an
/// L2 concern for whatever type the `beat`/`live-status` HTTP routes
/// eventually serialize, not this pure/offline module's job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LiveSession {
    pub session_id: String,
    pub harness: String,
    pub holder: Holder,
    pub state: LiveState,
    pub source: StateSource,
    pub confidence: Confidence,
    /// Unix seconds of the last known activity, clamped to `<= now_unix`
    /// (adapter rule 4 — a writer mid-append can stamp the file's mtime
    /// ahead of our clock).
    pub since_unix: i64,
    /// `(now_unix - since_unix).max(0)` — always non-negative.
    pub since_secs: i64,
    pub project: Option<String>,
    pub cwd: Option<String>,
    pub model: Option<String>,
    pub title: Option<String>,
    pub transcript_path: PathBuf,
    pub resume: String,
    /// See the struct doc's "documented deviations" — the debug tag
    /// distinguishing e.g. `stop_reason=tool_use, tail=tool_result` from
    /// `stop_reason=end_turn`.
    pub why: Option<String>,
    /// See the struct doc's "documented deviations" — the harness client
    /// version string, when present on the tailed records.
    pub version: Option<String>,
    /// OL IDEA4 — the name of the most recent tool this session STARTED
    /// (a [`tool_label`], never arguments or a path), shown only on a quiet
    /// agent-held row ([`tool_evidence_visible`]). Started is not running.
    /// Claude transcripts only; other harnesses carry `None`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_tool: Option<String>,
    /// Unix seconds that tool was started (clamped to `<= now`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_tool_at: Option<i64>,
    /// AH7 — only from the daemon's live-status wire (a waiting hook row);
    /// `--local` adapters never set it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<BackgroundCounts>,
    /// GLANCE1 — the daemon's one display name (see [`NameSource`]); only
    /// from the daemon's live-status wire, `--local` adapters never set it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// GLANCE1 — which ladder rung produced `name`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name_source: Option<NameSource>,
    /// GLANCE1 — the pending request of a blocked hook row (daemon wire only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request: Option<BlockedRequest>,
}

/// OL IDEA4 — the ONE label grammar for "which tool" evidence, applied at
/// beat intake, in the `--local` transcript adapter and again in the
/// non-loopback scrub floor. `mcp__…` collapses to `"mcp"`; a plain tool
/// name (`^[A-Za-z][A-Za-z0-9_.-]{0,31}$`) is kept verbatim; anything else
/// (empty, whitespace inside, a path, control characters, non-ASCII, over
/// 32 bytes) is `"unknown"`. Never arguments, never a path.
pub fn tool_label(raw: &str) -> String {
    let t = raw.trim();
    if t.starts_with("mcp__") {
        return "mcp".to_string();
    }
    if is_tool_label(t) {
        t.to_string()
    } else {
        "unknown".to_string()
    }
}

/// The grammar check alone: `^[A-Za-z][A-Za-z0-9_.-]{0,31}$`. `"mcp"` and
/// `"unknown"` pass; every [`tool_label`] output satisfies it.
pub fn is_tool_label(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=32).contains(&b.len())
        && b[0].is_ascii_alphabetic()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
}

/// OL IDEA4 — whether a row's last-started-tool evidence may be shown:
/// `Stalled` and `PresumedEnded` always; `Working` once it has been silent
/// for [`TOOL_EVIDENCE_QUIET_SECS`]; never for a human-held or finished
/// state. A display gate only: it is never an input to [`derive_state`].
pub fn tool_evidence_visible(state: LiveState, silent_secs: i64) -> bool {
    match state {
        LiveState::Stalled | LiveState::PresumedEnded => true,
        LiveState::Working => silent_secs >= TOOL_EVIDENCE_QUIET_SECS,
        LiveState::Waiting | LiveState::Cold | LiveState::Finished => false,
    }
}

/// Most any one bucket may report; kb-beat.sh caps to the same value.
pub const BACKGROUND_COUNT_MAX: u8 = 99;

/// AH7: how many background tasks the harness reported still in flight at a
/// turn end, by closed bucket. Counts only: never a task id, description or command.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct BackgroundCounts {
    pub agent: u8,
    pub shell: u8,
    pub other: u8,
}

impl BackgroundCounts {
    /// Sum of the three buckets.
    pub fn total(&self) -> u16 {
        u16::from(self.agent) + u16::from(self.shell) + u16::from(self.other)
    }

    /// Parse the wire `{agent, shell, other}` object. A malformed count from
    /// a skewed or foreign client must never 400 a beat nor reach a
    /// renderer, so ANY bad value drops the whole attribute.
    ///
    /// Bucket mapping (applied by the producer, kb-beat.sh): subagent /
    /// workflow / teammate -> `agent`; shell -> `shell`; everything else ->
    /// `other`. Here: `v` must be an object; each bucket is absent (0) or an
    /// unsigned integer `<= 99`, otherwise `None`; unknown keys are ignored;
    /// an all-zero result is `None`.
    pub fn from_wire(v: &Value) -> Option<Self> {
        let o = v.as_object()?;
        let get = |k: &str| -> Option<u8> {
            match o.get(k) {
                None => Some(0),
                Some(x) => {
                    let n = x.as_u64()?;
                    if n <= u64::from(BACKGROUND_COUNT_MAX) {
                        Some(n as u8)
                    } else {
                        None
                    }
                }
            }
        };
        let c = Self {
            agent: get("agent")?,
            shell: get("shell")?,
            other: get("other")?,
        };
        if c.total() == 0 {
            None
        } else {
            Some(c)
        }
    }
}

/// BPH-S4: whether an omp `turn_end` beat says its in-flight subagent count
/// is trustworthy (`detail.background_known`). Strict: only the JSON boolean
/// `true` counts; absent, `false`, a string, a number or anything else is
/// "unknown" and never rejects the beat. Without this marker an omp session
/// that reports no counts is "unknown", not "0 in flight": the daemon must
/// not treat it as eligible for an automatic pause.
pub fn background_known_from_wire(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::Bool(true)))
}

/// Longest `summary` a blocked-beat request may carry, in chars.
pub const REQUEST_SUMMARY_MAX_CHARS: usize = 120;
/// Longest `question` a blocked-beat request may carry, in chars.
pub const REQUEST_QUESTION_MAX_CHARS: usize = 240;
/// Longest single option, in chars.
pub const REQUEST_OPTION_MAX_CHARS: usize = 80;
/// Longest `asked_by` (a subagent's name) a request carries, in chars.
pub const REQUEST_ASKED_BY_MAX_CHARS: usize = 64;
/// Most options a request keeps (the rest are dropped).
pub const REQUEST_OPTIONS_MAX: usize = 4;
/// Longest live-row name / first-prompt / native title, in chars.
pub const LIVE_NAME_MAX_CHARS: usize = 70;
/// Raw-input bound applied BEFORE the scrub, so a hostile megabyte string is
/// never fed to the regex set; the final cap is applied after the scrub.
const LIVE_TEXT_INTAKE_MAX_CHARS: usize = 4096;

/// What [`scrub_line`] made of one string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineScrub {
    /// Nothing left after cleaning.
    Empty,
    /// A clean, single-line, capped, secrets-scrubbed string.
    Text(String),
    /// A credential token pattern survived the scrub: the caller must drop
    /// the WHOLE unit (request / name), never keep a partial.
    Secret,
}

/// The ONE intake/egress text rule for live display text (request strings,
/// `first_prompt`, a native title, a row `name`): control characters become
/// spaces (newlines and tabs) or vanish, whitespace collapses to one line,
/// the secrets-only scrub runs over the WHOLE (pre-cap) string, a surviving
/// high-precision token pattern is [`LineScrub::Secret`], and only then is
/// the result capped to `max_chars`. Scrubbing before capping means a token
/// can never be cut into an unflagged fragment.
pub fn scrub_line(raw: &str, max_chars: usize) -> LineScrub {
    scrub_line_marked(raw, max_chars).0
}

/// [`scrub_line`], and whether the secrets scrub changed the text (the
/// flattening and the cap do not count).
fn scrub_line_marked(raw: &str, max_chars: usize) -> (LineScrub, bool) {
    let flat: String = raw
        .chars()
        .take(LIVE_TEXT_INTAKE_MAX_CHARS)
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect();
    let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return (LineScrub::Empty, false);
    }
    let (scrubbed, _) = scrub_transcript(&flat, &ScrubOptions::secrets_only());
    let changed = scrubbed != flat;
    if crate::session_scrub::first_secret_token_kind(&scrubbed).is_some() {
        return (LineScrub::Secret, changed);
    }
    let capped = super::truncate_chars_ellipsis(scrubbed.trim(), max_chars);
    if capped.is_empty() {
        (LineScrub::Empty, changed)
    } else {
        (LineScrub::Text(capped), changed)
    }
}

/// [`scrub_line`] collapsed to an `Option`: `Empty` and `Secret` are both
/// `None` (the whole-drop rule for a single string).
pub fn scrub_line_opt(raw: &str, max_chars: usize) -> Option<String> {
    match scrub_line(raw, max_chars) {
        LineScrub::Text(t) => Some(t),
        LineScrub::Empty | LineScrub::Secret => None,
    }
}

/// Longest line `kb tell` sends to the operator, in chars.
pub const TOLD_MAX_CHARS: usize = 160;

/// What an agent told the operator with `kb tell`, and when. In memory only,
/// display only: never a [`derive_state`] input, never ranked, never
/// persisted, never on an event.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct ToldLine {
    pub text: String,
    /// Unix seconds.
    pub at_unix: i64,
}

/// The text stays out of every log, also as a part of something that is printed.
impl std::fmt::Debug for ToldLine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToldLine")
            .field("at_unix", &self.at_unix)
            .finish_non_exhaustive()
    }
}

/// Why a text is no [`ToldLine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotALine {
    /// Nothing that can be seen.
    Empty,
    /// Over [`TOLD_MAX_CHARS`].
    Long,
    /// A line break, a control character, or one that hides or turns text.
    Unprintable,
    /// The secrets scrub found something in it.
    Secret,
}

impl ToldLine {
    /// The line as it was written, without the spaces at its ends. Nothing is
    /// cut or replaced: a text that would have to be is refused, so the agent
    /// knows what the operator reads.
    pub fn parse(raw: &str, at_unix: i64) -> Result<Self, NotALine> {
        use crate::invisible::is_format_char;
        let text = raw.trim();
        let shows = |c: char| !c.is_whitespace() && !is_format_char(c);
        if !text.chars().any(shows) {
            return Err(NotALine::Empty);
        }
        if text.chars().count() > TOLD_MAX_CHARS {
            return Err(NotALine::Long);
        }
        // Joiners and variation selectors are a part of many emoji.
        let hides = |c: char| {
            is_format_char(c) && !matches!(c, '\u{200C}' | '\u{200D}' | '\u{FE0E}' | '\u{FE0F}')
        };
        if text.chars().any(|c| c.is_control() || hides(c)) {
            return Err(NotALine::Unprintable);
        }
        match scrub_line_marked(text, TOLD_MAX_CHARS) {
            (LineScrub::Text(_), false) => Ok(Self {
                text: text.to_string(),
                at_unix,
            }),
            _ => Err(NotALine::Secret),
        }
    }

    /// The same rules once more, for a caller that is not on this host.
    pub fn sanitized(&self) -> Option<Self> {
        Self::parse(&self.text, self.at_unix).ok()
    }
}

/// A tool name safe to broadcast and render: 1..=128 chars of
/// `[A-Za-z0-9_.:-]`. The ONE grammar for a blocked beat's `tool`.
pub fn is_beat_tool_name(t: &str) -> bool {
    (1..=128).contains(&t.len())
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-'))
}

/// What a blocked session is waiting for.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RequestKind {
    Permission,
    Question,
    Plan,
}

impl RequestKind {
    /// Parse one of the three lowercase words; anything else is `None`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "permission" => Some(Self::Permission),
            "question" => Some(Self::Question),
            "plan" => Some(Self::Plan),
            _ => None,
        }
    }

    /// The wire word (what `session.state` carries as `request_kind`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Permission => "permission",
            Self::Question => "question",
            Self::Plan => "plan",
        }
    }
}

/// The pending request a `blocked` beat may carry: what the session is
/// waiting for the operator to answer. In-memory only, display only: never a
/// [`derive_state`] input, never ranked, never persisted. Every string went
/// through [`scrub_line`]; a surviving token pattern drops the whole request.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct BlockedRequest {
    pub kind: RequestKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub tool: Option<String>,
    // ASKTODO: the name of the subagent that asks (the harness's
    // `agent_type`); absent for the main thread and from an older hook.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub asked_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub question: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub options: Option<Vec<String>>,
    /// The secrets scrub changed `summary`: what an operator reads is not all
    /// of what the session asked. Read by the daemon only, never on a wire.
    #[serde(skip)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub summary_redacted: bool,
}

impl BlockedRequest {
    /// Shared validator behind [`Self::from_wire`] and [`Self::sanitized`]:
    /// every present string is scrubbed and capped, an invalid `tool` or any
    /// `Secret` string drops the whole request, empty strings are absent.
    fn build(
        kind: RequestKind,
        tool: Option<&str>,
        asked_by: Option<&str>,
        summary: Option<&str>,
        question: Option<&str>,
        options: &[&str],
    ) -> Option<Self> {
        let text = |raw: Option<&str>, max: usize| -> Result<Option<String>, ()> {
            match raw {
                None => Ok(None),
                Some(s) => match scrub_line(s, max) {
                    LineScrub::Text(t) => Ok(Some(t)),
                    LineScrub::Empty => Ok(None),
                    LineScrub::Secret => Err(()),
                },
            }
        };
        let tool = match tool {
            None => None,
            Some(t) if is_beat_tool_name(t) => Some(t.to_string()),
            Some(_) => return None,
        };
        let (summary, summary_redacted) = match summary {
            None => (None, false),
            Some(s) => match scrub_line_marked(s, REQUEST_SUMMARY_MAX_CHARS) {
                (LineScrub::Text(t), changed) => (Some(t), changed),
                (LineScrub::Empty, _) => (None, false),
                (LineScrub::Secret, _) => return None,
            },
        };
        // A name from a repository's agent file: invisible and direction
        // characters could disguise the line, so none are kept.
        let asked_by: Option<String> = asked_by.map(|s| {
            s.chars()
                .filter(|c| !crate::invisible::is_format_char(*c))
                .collect()
        });
        let asked_by = text(asked_by.as_deref(), REQUEST_ASKED_BY_MAX_CHARS).ok()?;
        let question = text(question, REQUEST_QUESTION_MAX_CHARS).ok()?;
        let mut opts: Vec<String> = Vec::new();
        for o in options {
            // Every option is checked (a secret in the 5th still drops the
            // whole request), only the first four non-empty are kept.
            if let Some(t) = text(Some(*o), REQUEST_OPTION_MAX_CHARS).ok()? {
                if opts.len() < REQUEST_OPTIONS_MAX {
                    opts.push(t);
                }
            }
        }
        Some(Self {
            kind,
            tool,
            asked_by,
            summary,
            question,
            options: if opts.is_empty() { None } else { Some(opts) },
            summary_redacted,
        })
    }

    /// Parse the wire `request` object. A malformed shape, an unknown kind or
    /// a wrong-typed field drops the WHOLE request (never the beat); unknown
    /// keys are ignored.
    pub fn from_wire(v: &Value) -> Option<Self> {
        let o = v.as_object()?;
        let kind = RequestKind::parse(o.get("kind")?.as_str()?)?;
        let opt_str = |k: &str| -> Result<Option<&str>, ()> {
            match o.get(k) {
                None | Some(Value::Null) => Ok(None),
                Some(x) => x.as_str().map(Some).ok_or(()),
            }
        };
        let tool = opt_str("tool").ok()?;
        // ASKTODO: a label, not the request: a wrong type drops only itself.
        let asked_by = o.get("asked_by").and_then(Value::as_str);
        let summary = opt_str("summary").ok()?;
        let question = opt_str("question").ok()?;
        let options: Vec<&str> = match o.get("options") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(a)) => a.iter().map(Value::as_str).collect::<Option<Vec<&str>>>()?,
            Some(_) => return None,
        };
        Self::build(kind, tool, asked_by, summary, question, &options)
    }

    /// Re-run the validators and the scrub over an already-typed request
    /// (the non-loopback scrub floor). `None` drops the whole request.
    pub fn sanitized(&self) -> Option<Self> {
        let options: Vec<&str> = self
            .options
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(String::as_str)
            .collect();
        let mut again = Self::build(
            self.kind,
            self.tool.as_deref(),
            self.asked_by.as_deref(),
            self.summary.as_deref(),
            self.question.as_deref(),
            &options,
        )?;
        // A second pass finds nothing left to hide; the first one did.
        again.summary_redacted |= self.summary_redacted;
        Some(again)
    }

    /// A change fingerprint over kind, tool, asker, summary, question and options.
    /// Only ever compared for equality inside the daemon; it never reaches a
    /// wire and carries no text.
    pub fn fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.hash(&mut h);
        h.finish()
    }
}

/// Which rung of the daemon's one name ladder produced a row's `name`.
/// `Operator` is reserved (browser-local hub labels stay client-side) and is
/// never produced today.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum NameSource {
    Operator,
    Native,
    Derived,
    Fallback,
}

impl NameSource {
    /// The wire word.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Operator => "operator",
            Self::Native => "native",
            Self::Derived => "derived",
            Self::Fallback => "fallback",
        }
    }

    /// Parse one of the four lowercase words.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "operator" => Some(Self::Operator),
            "native" => Some(Self::Native),
            "derived" => Some(Self::Derived),
            "fallback" => Some(Self::Fallback),
            _ => None,
        }
    }
}

/// Where a session runs, seen from kb's own terminals. A display word, never a
/// `derive_state` input and never a rank. It names no terminal and no path.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RunPlace {
    /// It is the program of one of kb's terminals.
    Terminal,
    /// It says it runs in one of kb's terminals but is not the program of it:
    /// a helper that something in there started.
    Inside,
    /// It says it runs in none of them.
    Outside,
}

/// Longest `model` / `branch` a status may carry, in chars.
pub const STATUS_TEXT_MAX_CHARS: usize = 64;

/// The closed permission-mode vocabulary a status beat may carry. The
/// producer (hook) maps harness-specific words onto these; the daemon
/// accepts only the five and never coerces.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionMode {
    Default,
    Plan,
    Accept,
    Bypass,
    Other,
}

impl PermissionMode {
    /// Parse one of the five lowercase words; anything else is `None`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "default" => Some(Self::Default),
            "plan" => Some(Self::Plan),
            "accept" => Some(Self::Accept),
            "bypass" => Some(Self::Bypass),
            "other" => Some(Self::Other),
            _ => None,
        }
    }
}

/// The closed outcome of a session's newest capture attempt, as the capture
/// hook reports it (CAPFIX). `ok` is stored on purpose: it is what clears an
/// earlier refusal.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CaptureState {
    Ok,
    Refused,
    Failed,
}

impl CaptureState {
    /// Parse one of the three lowercase words; anything else is `None`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "ok" => Some(Self::Ok),
            "refused" => Some(Self::Refused),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// Why a capture was refused or failed: a closed, content-free vocabulary.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureReason {
    OverCap,
    Timeout,
    Error,
}

impl CaptureReason {
    /// Parse one of the three words; anything else is `None`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "over_cap" => Some(Self::OverCap),
            "timeout" => Some(Self::Timeout),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

/// A content-free note about the newest capture attempt of a session (CAPFIX):
/// state, an optional closed reason, the transcript size in bytes and the
/// unix second the hook recorded it. Surfaced only (the Conversation view
/// footer); never a [`derive_state`] input, never scored, never persisted.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CaptureNote {
    pub state: CaptureState,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub reason: Option<CaptureReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub at: Option<i64>,
}

/// A byte count a capture note may carry (a transcript is never beyond a few
/// TiB; anything larger is a skewed producer).
const CAPTURE_BYTES_MAX: u64 = 1 << 42;

/// A unix second a capture note may carry (year 2001..2286; 0 and negatives
/// are a producer bug).
fn capture_at(n: i64) -> Option<i64> {
    if (1_000_000_000..=10_000_000_000).contains(&n) {
        Some(n)
    } else {
        None
    }
}

impl CaptureNote {
    /// Parse the wire `status.capture` object. `state` is required (a note
    /// without a valid one is `None`); `reason`, `bytes` and `at` are each
    /// validated on their own and an invalid one is dropped. A reason on an
    /// `ok` note is dropped. Unknown keys are ignored.
    pub fn from_wire(v: &Value) -> Option<Self> {
        let o = v.as_object()?;
        let state = o
            .get("state")
            .and_then(Value::as_str)
            .and_then(CaptureState::parse)?;
        Some(
            Self {
                state,
                reason: o
                    .get("reason")
                    .and_then(Value::as_str)
                    .and_then(CaptureReason::parse),
                bytes: o.get("bytes").and_then(Value::as_u64),
                at: o.get("at").and_then(Value::as_i64),
            }
            .sanitized(),
        )
    }

    /// Re-run the validators over an already-typed note (the non-loopback
    /// scrub floor).
    pub fn sanitized(&self) -> Self {
        Self {
            state: self.state,
            reason: if self.state == CaptureState::Ok {
                None
            } else {
                self.reason
            },
            bytes: self.bytes.filter(|n| *n <= CAPTURE_BYTES_MAX),
            at: self.at.and_then(capture_at),
        }
    }
}

/// Whether the agent still writes a running session to its own file.
/// `saved` is stored on purpose: it is what clears an earlier `behind`.
/// `missing` is the daemon's own finding: turns end and kb gets no capture.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SaveState {
    Saved,
    Behind,
    Missing,
}

impl SaveState {
    /// Parse one of the two words a hook may send; anything else is `None`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "saved" => Some(Self::Saved),
            "behind" => Some(Self::Behind),
            _ => None,
        }
    }
}

/// A content-free note that a session's own file fell behind the session:
/// the state, the unix second of the first thing missing from the file, and
/// whether kb holds a copy of the rest. Surfaced only; never a
/// [`derive_state`] input, never scored, never persisted.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SaveNote {
    pub state: SaveState,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub since: Option<i64>,
    pub copy: bool,
}

impl SaveNote {
    /// Parse the wire `status.save` object. `state` is required; a `since`
    /// out of range is dropped alone and a `copy` that is not `true` is
    /// `false`, so a skewed producer never claims a copy. Unknown keys are
    /// ignored.
    pub fn from_wire(v: &Value) -> Option<Self> {
        let o = v.as_object()?;
        let state = o
            .get("state")
            .and_then(Value::as_str)
            .and_then(SaveState::parse)?;
        Some(
            Self {
                state,
                since: o.get("since").and_then(Value::as_i64),
                copy: o.get("copy").and_then(Value::as_bool).unwrap_or(false),
            }
            .sanitized(),
        )
    }

    /// Re-run the validators over an already-typed note (the non-loopback
    /// scrub floor). A `saved` note carries nothing but its state.
    pub fn sanitized(&self) -> Self {
        let behind = self.state != SaveState::Saved;
        Self {
            state: self.state,
            since: self.since.filter(|_| behind).and_then(capture_at),
            copy: self.state == SaveState::Behind && self.copy,
        }
    }

    /// The one sentence every text surface prints; `None` when the file is
    /// up to date.
    pub fn text(&self) -> Option<String> {
        if self.state == SaveState::Saved {
            return None;
        }
        let since = self
            .since
            .and_then(|s| chrono::DateTime::from_timestamp(s, 0))
            .map(|d| format!(" since {}", d.format("%Y-%m-%d %H:%M UTC")))
            .unwrap_or_default();
        if self.state == SaveState::Missing {
            return Some(format!("not saved: kb gets nothing of this session{since}"));
        }
        let copy = if self.copy {
            "kb keeps a copy"
        } else {
            "kb has no copy"
        };
        Some(format!(
            "not saved: the agent no longer saves this session{since}; {copy}"
        ))
    }
}

/// A typed, display-only status snapshot a `status` beat carries (model,
/// context %, cost, permission mode, branch, capture outcome). In-memory only;
/// never a [`derive_state`] input and never persisted.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct LiveStatusInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub model: Option<String>,
    // Who serves the model, as omp names it (`anthropic`, `openai-codex`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub context_pct: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub cost_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub permission_mode: Option<PermissionMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub branch: Option<String>,
    /// CAPFIX: the newest capture attempt's outcome (`ok` clears a refusal).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub capture: Option<CaptureNote>,
    /// Set once the session's own file fell behind (`saved` clears it).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub save: Option<SaveNote>,
}

/// A one-line name (a model, a branch): trimmed, 1..=[`STATUS_TEXT_MAX_CHARS`]
/// characters, no control character.
pub(crate) fn status_text(t: &str) -> Option<String> {
    let t = t.trim();
    let n = t.chars().count();
    if n == 0 || n > STATUS_TEXT_MAX_CHARS || t.chars().any(char::is_control) {
        None
    } else {
        Some(t.to_string())
    }
}

/// A provider id: 1..=40 characters of `[A-Za-z0-9._-]`.
pub fn status_provider(t: &str) -> Option<String> {
    let ok = (1..=40).contains(&t.len())
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    ok.then(|| t.to_string())
}

fn status_cost(n: f64) -> Option<f64> {
    if n.is_finite() && (0.0..=100_000.0).contains(&n) {
        Some((n * 100.0).round() / 100.0)
    } else {
        None
    }
}

impl LiveStatusInfo {
    /// True when no field is set.
    pub fn is_empty(&self) -> bool {
        self.model.is_none()
            && self.provider.is_none()
            && self.context_pct.is_none()
            && self.cost_usd.is_none()
            && self.permission_mode.is_none()
            && self.branch.is_none()
            && self.capture.is_none()
            && self.save.is_none()
    }

    /// Parse the wire `status` object. Each field is validated on its own
    /// and an invalid one is dropped (never the beat); a non-object or a
    /// result with no valid field is `None`. Unknown keys are ignored.
    pub fn from_wire(v: &Value) -> Option<Self> {
        let o = v.as_object()?;
        let s = Self {
            model: o.get("model").and_then(Value::as_str).and_then(status_text),
            provider: o
                .get("provider")
                .and_then(Value::as_str)
                .and_then(status_provider),
            context_pct: o
                .get("context_pct")
                .and_then(Value::as_f64)
                .filter(|n| n.is_finite() && (0.0..=100.0).contains(n))
                .map(|n| n.round() as u8),
            cost_usd: o
                .get("cost_usd")
                .and_then(Value::as_f64)
                .and_then(status_cost),
            permission_mode: o
                .get("permission_mode")
                .and_then(Value::as_str)
                .and_then(PermissionMode::parse),
            branch: o
                .get("branch")
                .and_then(Value::as_str)
                .and_then(status_text),
            capture: o.get("capture").and_then(CaptureNote::from_wire),
            save: o.get("save").and_then(SaveNote::from_wire),
        };
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }

    /// Re-run the validators over an already-typed status (the non-loopback
    /// scrub floor). Invalid fields are dropped; an emptied status is `None`.
    pub fn sanitized(&self) -> Option<Self> {
        let s = Self {
            model: self.model.as_deref().and_then(status_text),
            provider: self.provider.as_deref().and_then(status_provider),
            context_pct: self.context_pct.filter(|n| *n <= 100),
            cost_usd: self.cost_usd.and_then(status_cost),
            permission_mode: self.permission_mode,
            branch: self.branch.as_deref().and_then(status_text),
            capture: self.capture.map(|c| c.sanitized()),
            save: self.save.map(|s| s.sanitized()),
        };
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }
}

/// AH7 — whether a row's background counts may be shown: `Waiting` only.
/// A display gate only, never an input to [`derive_state`]. `Cold` is
/// excluded on purpose: an 8-hour-old row is honestly cold, and a crashed
/// session with the flag set must still cool.
pub fn background_visible(state: LiveState) -> bool {
    matches!(state, LiveState::Waiting)
}

/// THE core pure function (design §3). Two independent axes in, one lane +
/// confidence out:
///
/// - `Holder::Agent`, silent `< stall_after_secs` → `Working`
/// - `Holder::Agent`, silent `>= stall_after_secs` → `Stalled` — **never**
///   `Waiting`: the transcript says the agent has the turn, and silence is
///   not evidence to the contrary (a long-running tool call is silent by
///   construction).
/// - `Holder::Agent`, silent `>= abandon_after_secs` → `PresumedEnded`.
///   The "silence is not evidence" rule above has a horizon: no tool call
///   runs for a working day, so past it the honest reading is that the
///   process died without writing a close. Reported as `PresumedEnded`
///   rather than `Finished` because it is an INFERENCE from a missing
///   signal, not an observed end.
/// - `Holder::Human`, silent `< cold_after_secs` → `Waiting`
/// - `Holder::Human`, silent `>= cold_after_secs` → `Cold`
/// - `Holder::Ended` → `Finished`, regardless of silence.
///
/// `confidence` is a fixed function of `source` (design §5): `Hook` →
/// `Observed`, `Transcript` → `Inferred`, `Capture` → `Presumed`.
///
/// Silence is clamped to `>= 0` internally (`last_activity_unix` may be
/// slightly ahead of `now_unix` — the same mid-append clock skew rule 4 of
/// the Claude Code adapter guards against) so a caller that doesn't
/// pre-clamp its own timestamp still gets an honest `Working`/`Waiting`
/// rather than an underflowed threshold comparison.
pub fn derive_state(
    holder: Holder,
    last_activity_unix: i64,
    now_unix: i64,
    source: StateSource,
    policy: &LivePolicy,
) -> (LiveState, Confidence) {
    let confidence = match source {
        StateSource::Hook => Confidence::Observed,
        StateSource::Transcript => Confidence::Inferred,
        StateSource::Capture => Confidence::Presumed,
    };
    let silent_secs = (now_unix - last_activity_unix).max(0);
    let state = match holder {
        Holder::Ended => LiveState::Finished,
        Holder::Agent => {
            if silent_secs >= policy.abandon_after_secs {
                LiveState::PresumedEnded
            } else if silent_secs >= policy.stall_after_secs {
                LiveState::Stalled
            } else {
                LiveState::Working
            }
        }
        Holder::Human => {
            if silent_secs >= policy.cold_after_secs {
                LiveState::Cold
            } else {
                LiveState::Waiting
            }
        }
    };
    (state, confidence)
}

// --- B. The Claude Code transcript adapter ----------------------------------

/// Which kind of "newest conversational record" the tail ended on — the
/// discriminator adapter rule 3 needs. Named to match the validated Python
/// spike's `last_typed_kind` strings 1:1 (`why` formatting below quotes
/// these verbatim), not kept as an internal-only enum with different
/// spelling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TailKind {
    Assistant,
    ToolResult,
    UserText,
}

impl TailKind {
    fn as_str(self) -> &'static str {
        match self {
            TailKind::Assistant => "assistant",
            TailKind::ToolResult => "tool_result",
            TailKind::UserText => "user_prompt",
        }
    }
}

/// Adapter rule 4, extracted as its own pure function so it's unit-testable
/// without touching the filesystem or a real mtime: a writer mid-append can
/// stamp a file's mtime slightly ahead of our own clock (observed on this
/// box), so the reported "last activity" instant is never allowed to be
/// later than `now_unix`.
///
/// `pub(crate)` (LSC-5) — every sibling harness adapter under
/// `super::live_adapters` clamps its own file-mtime `since_unix` the same
/// way; visibility widened only, behavior untouched.
pub(crate) fn clamp_last_activity_unix(mtime_unix: i64, now_unix: i64) -> i64 {
    mtime_unix.min(now_unix)
}

/// Read at most [`LIVE_TAIL_BYTES`] from the END of `path`, discarding a
/// partial leading line if the read landed mid-file (mirrors the validated
/// Python spike's `tail_records`: `seek(size - n); readline()` to discard).
/// Returns `Some(vec![])` for an empty file (never an error) — the
/// robustness contract [`classify_claude_transcript`] depends on. Trailing
/// content — including a torn, still-being-written final line — is
/// returned as-is; a torn line fails to parse as JSON later and is
/// warned and counted, exactly like any other unparseable line. A valid
/// suffix is not recovered.
///
/// `pub(crate)` (LSC-5) — the sibling harness adapters under
/// `super::live_adapters` reuse this exact bounded-tail discipline rather
/// than reimplementing it; visibility widened only, behavior untouched.
pub(crate) fn read_tail_lines(path: &Path) -> Option<Vec<String>> {
    let size = fs::metadata(path).ok()?.len();
    let start = size.saturating_sub(LIVE_TAIL_BYTES);
    let mut f = fs::File::open(path).ok()?;
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::with_capacity((size - start) as usize);
    f.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = text.split('\n').collect();
    if start > 0 && !lines.is_empty() {
        // We seeked into the middle of the file — the first "line" is a
        // fragment of whatever record straddles the window boundary.
        lines.remove(0);
    }
    Some(
        lines
            .into_iter()
            .map(str::to_string)
            .filter(|l| !l.trim().is_empty())
            .collect(),
    )
}

/// How many characters of a bad JSONL line a warn may carry.
const JSONL_WARN_EXCERPT_CHARS: usize = 80;
/// Prefix fed to the secret scrubber before the excerpt is cut, so a token
/// that begins inside the first 80 characters can still match. This is not
/// a parse window: nothing in it is decoded as JSON, and a `{...}` suffix
/// past the excerpt is not recovered.
const JSONL_WARN_SCRUB_CHARS: usize = 512;

/// Identity a skipped-line warn can name from this adapter.
///
/// `kb` is absent on purpose: [`classify_claude_transcript`] is direct-disk,
/// and no caller in this file has a kb name to pass. The signature stays
/// unchanged. `session_id` is the file stem (invariant #11).
struct SkippedJsonlWarn {
    session_id: String,
    excerpt: String,
}

/// Fields for a skipped-line warn. Does not parse `line` and does not
/// search it for a valid JSON suffix.
fn skipped_jsonl_warn(path: &Path, line: &str) -> SkippedJsonlWarn {
    SkippedJsonlWarn {
        session_id: path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string(),
        excerpt: jsonl_line_excerpt(line),
    }
}

/// First [`JSONL_WARN_EXCERPT_CHARS`] of `line`, after known secret shapes
/// in a bounded prefix are redacted. Never a recovered suffix.
fn jsonl_line_excerpt(line: &str) -> String {
    let window: String = line.chars().take(JSONL_WARN_SCRUB_CHARS).collect();
    let (scrubbed, _) = scrub_transcript(&window, &ScrubOptions::secrets_only());
    scrubbed.chars().take(JSONL_WARN_EXCERPT_CHARS).collect()
}

/// Warn and count. The caller still skips the line; this does not parse it.
fn warn_skipped_jsonl(path: &Path, line: &str, skipped: u32) {
    let note = skipped_jsonl_warn(path, line);
    tracing::warn!(
        path = %path.display(),
        session_id = %note.session_id,
        excerpt = %note.excerpt,
        skipped,
        "skipping unparseable JSONL line"
    );
}

/// Classify one Claude Code transcript file into a [`LiveSession`], reading
/// at most [`LIVE_TAIL_BYTES`] from its end (never a full parse — see the
/// module docs' scale rationale). `None` when the file is empty, contains
/// no `assistant` record anywhere in the tail window, is pure JSON garbage,
/// or ends on an assistant record whose `stop_reason` is neither `tool_use`
/// nor a recognised terminal reason with nothing conversational after it —
/// every one of those is an honest "we don't know" rather than a guess.
///
/// Four rules, each verified against real transcripts on this box and each
/// independently unit-tested below (design §4/§12):
///
/// 1. The ball-holder oracle is the LAST record with `type:"assistant"`'s
///    `message.stop_reason` — NOT whatever the physically-last line of the
///    file happens to be (very often `system`/`attachment`/`last-prompt`/
///    `ai-title`/`mode`/`permission-mode`/an `atis-latch` or
///    `queue-operation` record, none of which carry a stop_reason at all).
/// 2. `stop_reason == "tool_use"` → `Holder::Agent`. `"end_turn"` /
///    `"stop_sequence"` / `"max_tokens"` → `Holder::Human` — unless rule 3
///    overrides.
/// 3. A `type:"user"` record is ambiguous on its own; the content block
///    type discriminates it: a `tool_result` block means the agent is
///    feeding itself mid-turn (→ `Holder::Agent`); a `text` block — or any
///    non-list `content` shape, e.g. the local-command-caveat plain-string
///    records observed on this box — means the HUMAN just spoke (also →
///    `Holder::Agent`: the agent now owes a reply). So whenever the newest
///    *conversational* record (assistant or user) is a `user` record of
///    EITHER kind, the holder is `Agent`; only a trailing `assistant`
///    record with a terminal `stop_reason` and nothing conversational after
///    it means `Human`. The two `user` kinds stay distinguishable in
///    [`LiveSession::why`] (`tail=tool_result` vs. `tail=user_prompt`) —
///    they are different facts.
/// 4. `since_secs` is clamped to `>= 0` via [`clamp_last_activity_unix`].
pub fn classify_claude_transcript(
    path: &Path,
    now_unix: i64,
    policy: &LivePolicy,
) -> Option<LiveSession> {
    let meta = fs::metadata(path).ok()?;
    let mtime_unix = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(now_unix);
    let last_activity_unix = clamp_last_activity_unix(mtime_unix, now_unix);

    let lines = read_tail_lines(path)?;

    let mut seen_assistant = false;
    let mut last_assistant_stop = String::new();
    let mut last_kind: Option<TailKind> = None;
    let mut title: Option<String> = None;
    let mut last_prompt: Option<String> = None;
    let mut model: Option<String> = None;
    let mut cwd: Option<String> = None;
    let mut version: Option<String> = None;
    // OL IDEA4 — the newest `tool_use` an assistant record started, with
    // the record's own timestamp. A tool we cannot time is not evidence
    // (None); a human prompt clears it; a `tool_result` keeps it.
    let mut last_tool_cand: Option<(String, i64)> = None;
    let mut skipped: u32 = 0;

    for line in &lines {
        // A torn/partial final line (the writer is mid-append right now),
        // or any other unparseable line, is warned and counted, then
        // skipped — never parsed, never a recovered suffix, never a panic.
        let Ok(rec) = serde_json::from_str::<Value>(line) else {
            skipped = skipped.saturating_add(1);
            warn_skipped_jsonl(path, line, skipped);
            continue;
        };
        match rec.get("type").and_then(Value::as_str).unwrap_or("") {
            "assistant" => {
                seen_assistant = true;
                let msg = rec.get("message");
                last_assistant_stop = msg
                    .and_then(|m| m.get("stop_reason"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if let Some(m) = msg.and_then(|m| m.get("model")).and_then(Value::as_str) {
                    model = Some(m.to_string());
                }
                last_kind = Some(TailKind::Assistant);
                let started_at = rec
                    .get("timestamp")
                    .and_then(Value::as_str)
                    .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                    .map(|t| t.timestamp().min(now_unix));
                let blocks = msg.and_then(|m| m.get("content")).and_then(Value::as_array);
                for b in blocks.into_iter().flatten() {
                    if b.get("type").and_then(Value::as_str) == Some("tool_use") {
                        let name = b.get("name").and_then(Value::as_str).unwrap_or("");
                        last_tool_cand = started_at.map(|at| (tool_label(name), at));
                    }
                }
            }
            "user" => {
                // Rule 3's discriminator: only a `content` array containing
                // a `tool_result`-typed block counts as the agent feeding
                // itself. Everything else (a plain string, a `text` block,
                // an array with no `tool_result`) is the human speaking.
                let is_tool_result = rec
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(Value::as_array)
                    .is_some_and(|blocks| {
                        blocks
                            .iter()
                            .any(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"))
                    });
                if !is_tool_result {
                    last_tool_cand = None;
                }
                last_kind = Some(if is_tool_result {
                    TailKind::ToolResult
                } else {
                    TailKind::UserText
                });
            }
            "ai-title" => {
                if let Some(t) = rec
                    .get("aiTitle")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    title = Some(t.to_string());
                }
            }
            "last-prompt" => {
                if let Some(p) = rec
                    .get("lastPrompt")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    last_prompt = Some(p.to_string());
                }
            }
            _ => {}
        }
        // `cwd`/`version` ride nearly every record type (top-level fields
        // on the envelope, not nested under `message`) — take the newest
        // non-empty value seen, regardless of record type.
        if let Some(c) = rec
            .get("cwd")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            cwd = Some(c.to_string());
        }
        if let Some(v) = rec
            .get("version")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            version = Some(v.to_string());
        }
    }

    // Rule 1's "no assistant record" honest-None case.
    if !seen_assistant {
        return None;
    }

    let agent_holds = last_assistant_stop == "tool_use"
        || matches!(
            last_kind,
            Some(TailKind::ToolResult) | Some(TailKind::UserText)
        );

    let (holder, why) = if agent_holds {
        let reason = if last_assistant_stop.is_empty() {
            "none"
        } else {
            last_assistant_stop.as_str()
        };
        (
            Holder::Agent,
            format!(
                "stop_reason={reason}, tail={}",
                last_kind.map(TailKind::as_str).unwrap_or("none"),
            ),
        )
    } else if matches!(
        last_assistant_stop.as_str(),
        "end_turn" | "stop_sequence" | "max_tokens"
    ) {
        (Holder::Human, format!("stop_reason={last_assistant_stop}"))
    } else {
        // An assistant record was seen, but its stop_reason is neither
        // "tool_use" nor a recognised terminal reason, and nothing
        // conversational followed it (rule 3 didn't fire either) —
        // genuinely ambiguous. Honest "don't know" rather than a guess.
        return None;
    };

    let (state, confidence) = derive_state(
        holder,
        last_activity_unix,
        now_unix,
        StateSource::Transcript,
        policy,
    );
    let since_secs = (now_unix - last_activity_unix).max(0);
    let (last_tool, last_tool_at) = match last_tool_cand {
        Some((name, at)) if tool_evidence_visible(state, since_secs) => (Some(name), Some(at)),
        _ => (None, None),
    };

    // Invariant #11: the canonical session id IS the file stem.
    let session_id = path.file_stem()?.to_str()?.to_string();

    let project = cwd
        .as_deref()
        .and_then(|c| Path::new(c).file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .or_else(|| {
            path.parent()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
        });

    let title = title.or_else(|| last_prompt.map(|p| p.chars().take(70).collect::<String>()));

    Some(LiveSession {
        resume: crate::sessions::resume_command(HARNESS_DEFAULT, &session_id, cwd.as_deref()),
        session_id,
        harness: HARNESS_DEFAULT.to_string(),
        holder,
        state,
        source: StateSource::Transcript,
        confidence,
        since_unix: last_activity_unix,
        since_secs,
        project,
        cwd,
        model,
        title,
        transcript_path: path.to_path_buf(),
        why: Some(why),
        version,
        last_tool,
        last_tool_at,
        background: None,
        name: None,
        name_source: None,
        request: None,
    })
}

// --- Discovery ---------------------------------------------------------------

/// Bounded discovery walk cap — mirrors kb-server's `PRESENCE_SCAN_CAP`
/// (`routes/sessions.rs`, LF-1): a global cap over every directory entry
/// considered across every project subdirectory, not a per-directory limit.
/// The design's measured rationale is sharper here than for presence: 999
/// subagent/workflow files nested beneath 55 real sessions on this box —
/// this scan's DEPTH-2-ONLY walk already excludes almost all of them by
/// construction, and this cap is the belt-and-suspenders backstop.
pub const LIVE_SCAN_CAP: usize = 4096;

/// Walk `<root>/<project-slug>/<session-uuid>.jsonl` at DEPTH 2 ONLY and
/// classify every candidate via [`classify_claude_transcript`]. Two
/// discipline rules, both load-bearing:
///
/// - **Never descends** into `<root>/<slug>/<session-id>/subagents/**` — a
///   real project directory on this box holds BOTH `<uuid>.jsonl` files
///   (the main transcripts) AND `<uuid>/` subdirectories (containing
///   `subagents/*.jsonl`) side by side; this walk lists a project
///   directory's immediate entries only and skips anything that is itself
///   a directory, so it can never open a subagent or workflow transcript
///   (999 of them on this box, vs. 55 real sessions — see the design's
///   measured evidence).
/// - **Cheap gate first**: `max_age_secs` is checked against the file's
///   mtime, from the SAME `read_dir` metadata already in hand, BEFORE the
///   file is ever opened — a session untouched for a week (or however
///   stale the caller considers "cannot possibly be live") is never read.
///
/// Bounded by [`LIVE_SCAN_CAP`] directory entries total (jsonl or not),
/// across the whole walk — never per-subdirectory.
// `scanned` accumulates across BOTH loop levels (a global cap over every
// project subdirectory), so clippy's "use enumerate" suggestion doesn't
// apply — it would reset the count at each project boundary instead of
// capping the whole walk (same rationale as kb-server's
// `scan_live_presence`, which this mirrors).
#[allow(clippy::explicit_counter_loop)]
pub fn scan_claude_projects(
    root: &Path,
    now_unix: i64,
    policy: &LivePolicy,
    max_age_secs: i64,
) -> Vec<LiveSession> {
    let mut out = Vec::new();
    let mut scanned = 0usize;
    let Ok(project_dirs) = fs::read_dir(root) else {
        return out;
    };
    'outer: for proj in project_dirs.flatten() {
        let proj_path = proj.path();
        if !proj_path.is_dir() {
            continue;
        }
        let Ok(files) = fs::read_dir(&proj_path) else {
            continue;
        };
        for f in files.flatten() {
            if scanned >= LIVE_SCAN_CAP {
                break 'outer;
            }
            scanned += 1;
            let p = f.path();
            // DEPTH 2 ONLY — never descend into a per-session subdirectory
            // (that's where `subagents/*.jsonl` lives).
            if p.is_dir() {
                continue;
            }
            if p.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let Ok(meta) = f.metadata() else { continue };
            let Ok(modified) = meta.modified() else {
                continue;
            };
            let mtime_unix = modified
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            // Cheap gate BEFORE opening the file.
            if now_unix - mtime_unix > max_age_secs {
                continue;
            }
            if let Some(session) = classify_claude_transcript(&p, now_unix, policy) {
                out.push(session);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_file(dir: &Path, name: &str, content: &str) -> PathBuf {
        let p = dir.join(name);
        let mut f = fs::File::create(&p).unwrap();
        f.write_all(content.as_bytes()).unwrap();
        p
    }

    /// Real wall-clock now, for the `scan_claude_projects` tests ONLY:
    /// those exercise the cheap age-gate, which compares the caller's
    /// `now_unix` against a freshly-written file's REAL mtime — an
    /// arbitrary fixed `now_unix` (as the `classify_claude_transcript`
    /// tests use, where only the clamp-to-`now` behavior matters, not the
    /// gate) would make `now_unix - mtime_unix` wildly negative and the
    /// age gate vacuously permissive regardless of `max_age_secs`.
    fn real_now() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
    }

    // --- OL IDEA4: tool evidence ----------------------------------------

    #[test]
    fn tool_label_keeps_builtin_names_collapses_mcp_and_rejects_paths_and_whitespace() {
        assert_eq!(tool_label("Bash"), "Bash");
        assert_eq!(tool_label("AskUserQuestion"), "AskUserQuestion");
        assert_eq!(tool_label("mcp__plugin_x__browser_navigate"), "mcp");
        assert_eq!(tool_label("Bash\n"), "Bash");
        let long = "a".repeat(100);
        for bad in [
            "/bin/sh",
            "../x",
            "a b",
            "",
            long.as_str(),
            ".hidden",
            "Bäsh",
        ] {
            assert_eq!(tool_label(bad), "unknown", "{bad:?}");
        }
        for raw in [
            "Bash",
            "AskUserQuestion",
            "mcp__plugin_x__browser_navigate",
            "/bin/sh",
            "../x",
            "a b",
            "Bash\n",
            "",
            long.as_str(),
            ".hidden",
            "Bäsh",
        ] {
            let l = tool_label(raw);
            assert!(is_tool_label(&l), "{l:?}");
            assert!(
                !l.contains('/') && !l.chars().any(char::is_whitespace),
                "{l:?}"
            );
        }
        assert!(is_tool_label("mcp") && is_tool_label("unknown"));
        assert!(!is_tool_label("") && !is_tool_label("a b") && !is_tool_label("1x"));
    }

    #[test]
    fn tool_evidence_is_visible_only_on_quiet_agent_held_states() {
        let q = TOOL_EVIDENCE_QUIET_SECS;
        assert!(!tool_evidence_visible(LiveState::Working, 0));
        assert!(!tool_evidence_visible(LiveState::Working, q - 1));
        assert!(tool_evidence_visible(LiveState::Working, q));
        assert!(tool_evidence_visible(LiveState::Stalled, 0));
        assert!(tool_evidence_visible(LiveState::PresumedEnded, 0));
        for s in [LiveState::Waiting, LiveState::Cold, LiveState::Finished] {
            assert!(!tool_evidence_visible(s, i64::MAX), "{s:?}");
        }
    }

    fn rfc3339(unix: i64) -> String {
        chrono::DateTime::from_timestamp(unix, 0)
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    }

    fn tool_use_line(name: &str, ts_unix: Option<i64>) -> String {
        let ts = ts_unix
            .map(|t| format!(r#","timestamp":"{}""#, rfc3339(t)))
            .unwrap_or_default();
        format!(
            r#"{{"type":"assistant"{ts},"message":{{"stop_reason":"tool_use","content":[{{"type":"text","text":"x"}},{{"type":"tool_use","name":"{name}","input":{{"command":"secret-arg"}}}}]}}}}"#
        )
    }

    const TOOL_RESULT_LINE: &str =
        r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"ok"}]}}"#;
    const USER_TEXT_LINE: &str = r#"{"type":"user","message":{"content":"hello"}}"#;

    fn classify_lines(lines: &[String], now_offset: i64) -> LiveSession {
        let tmp = tempfile::tempdir().unwrap();
        let mut content = lines.join("\n");
        content.push('\n');
        let p = write_file(tmp.path(), "sid-tool.jsonl", &content);
        classify_claude_transcript(&p, real_now() + now_offset, &LivePolicy::default()).unwrap()
    }

    #[test]
    fn classify_names_the_last_started_tool_on_a_stalled_transcript() {
        let t0 = real_now() - 60;
        let got = classify_lines(&[tool_use_line("Bash", Some(t0))], 50 * 60);
        assert_eq!(got.state, LiveState::Stalled);
        assert_eq!(got.last_tool.as_deref(), Some("Bash"));
        assert_eq!(got.last_tool_at, Some(t0));
        // An MCP tool collapses; a record we cannot time is no evidence.
        let m = classify_lines(&[tool_use_line("mcp__a__b", Some(t0))], 50 * 60);
        assert_eq!(m.last_tool.as_deref(), Some("mcp"));
        let untimed = classify_lines(&[tool_use_line("Bash", None)], 50 * 60);
        assert_eq!(untimed.state, LiveState::Stalled);
        assert!(untimed.last_tool.is_none() && untimed.last_tool_at.is_none());
        // A timestamp in the future is clamped to now.
        let fut = classify_lines(&[tool_use_line("Bash", Some(real_now() + 9999))], 50 * 60);
        assert!(fut.last_tool_at.unwrap() <= real_now() + 50 * 60);
    }

    #[test]
    fn classify_keeps_the_last_started_tool_after_its_tool_result() {
        let t0 = real_now() - 60;
        let got = classify_lines(
            &[
                tool_use_line("Read", Some(t0)),
                TOOL_RESULT_LINE.to_string(),
            ],
            50 * 60,
        );
        assert_eq!(got.state, LiveState::Stalled);
        assert_eq!(got.last_tool.as_deref(), Some("Read"));
        // The newest started tool wins over an older one.
        let two = classify_lines(
            &[
                tool_use_line("Read", Some(t0)),
                TOOL_RESULT_LINE.to_string(),
                tool_use_line("Grep", Some(t0 + 10)),
            ],
            50 * 60,
        );
        assert_eq!(two.last_tool.as_deref(), Some("Grep"));
        assert_eq!(two.last_tool_at, Some(t0 + 10));
    }

    #[test]
    fn classify_clears_the_last_tool_after_a_human_prompt() {
        let t0 = real_now() - 60;
        let got = classify_lines(
            &[tool_use_line("Bash", Some(t0)), USER_TEXT_LINE.to_string()],
            50 * 60,
        );
        assert_eq!(got.state, LiveState::Stalled);
        assert!(got.last_tool.is_none() && got.last_tool_at.is_none());
    }

    #[test]
    fn classify_hides_tool_evidence_on_a_fresh_working_or_a_waiting_session() {
        let t0 = real_now() - 60;
        // Fresh working: not silent long enough.
        let fresh = classify_lines(&[tool_use_line("Bash", Some(t0))], 0);
        assert_eq!(fresh.state, LiveState::Working);
        assert!(fresh.last_tool.is_none());
        // Quiet working (past the evidence threshold, before the stall).
        let quiet = classify_lines(&[tool_use_line("Bash", Some(t0))], 10 * 60);
        assert_eq!(quiet.state, LiveState::Working);
        assert_eq!(quiet.last_tool.as_deref(), Some("Bash"));
        // Waiting (human-held): the turn ended after the tool.
        let end_turn = r#"{"type":"assistant","message":{"stop_reason":"end_turn","content":[{"type":"text","text":"done"}]}}"#;
        let waiting = classify_lines(
            &[tool_use_line("Bash", Some(t0)), end_turn.to_string()],
            10 * 60,
        );
        assert_eq!(waiting.state, LiveState::Waiting);
        assert!(waiting.last_tool.is_none());
    }

    #[test]
    fn classify_last_tool_survives_a_torn_trailing_line() {
        let t0 = real_now() - 60;
        let tmp = tempfile::tempdir().unwrap();
        let mut content = tool_use_line("Bash", Some(t0));
        content.push('\n');
        content.push_str(r#"{"type":"assistant","message":{"stop_reason":"end_"#);
        let p = write_file(tmp.path(), "sid-torn-tool.jsonl", &content);
        let got =
            classify_claude_transcript(&p, real_now() + 50 * 60, &LivePolicy::default()).unwrap();
        assert_eq!(got.last_tool.as_deref(), Some("Bash"));
    }

    // invariant:11 tool evidence never moves the holder or state
    #[test]
    fn classify_state_is_identical_whatever_the_tool_name() {
        let t0 = real_now() - 60;
        let a = classify_lines(&[tool_use_line("Bash", Some(t0))], 50 * 60);
        let b = classify_lines(&[tool_use_line("AskUserQuestion", Some(t0))], 50 * 60);
        assert_ne!(a.last_tool, b.last_tool);
        assert_eq!(a.holder, b.holder);
        assert_eq!(a.state, b.state);
        assert_eq!(a.confidence, b.confidence);
        assert_eq!(a.since_secs, b.since_secs);
        assert_eq!(a.why, b.why);
    }

    // --- derive_state ---------------------------------------------------

    #[test]
    fn agent_working_when_silent_is_under_stall_threshold() {
        let policy = LivePolicy::default();
        let (state, conf) = derive_state(
            Holder::Agent,
            1_000,
            1_000 + 100,
            StateSource::Transcript,
            &policy,
        );
        assert_eq!(state, LiveState::Working);
        assert_eq!(conf, Confidence::Inferred);
    }

    /// THE rule that matters (design §3): silence never flips the holder
    /// axis. A long tool call is still `Stalled`, never `Waiting`.
    #[test]
    fn agent_stalled_past_threshold_is_never_reclassified_as_waiting() {
        let policy = LivePolicy::default();
        let now = 1_000_000;
        let (state, _) = derive_state(
            Holder::Agent,
            now - policy.stall_after_secs - 1,
            now,
            StateSource::Transcript,
            &policy,
        );
        assert_eq!(state, LiveState::Stalled);
        assert_ne!(state, LiveState::Waiting);
    }

    /// The stall horizon (LSC-2 amendment). "Silence is not evidence the
    /// agent gave up the turn" holds for a build, not for a week: the first
    /// five-harness run found grok sessions whose last record was
    /// `turn_started` six days earlier pinned to the top of IN PROGRESS.
    #[test]
    fn agent_silent_past_the_abandon_horizon_is_presumed_ended_not_stalled() {
        let policy = LivePolicy::default();
        let now = 1_000_000;
        let (state, _) = derive_state(
            Holder::Agent,
            now - (6 * 86_400),
            now,
            StateSource::Transcript,
            &policy,
        );
        assert_eq!(state, LiveState::PresumedEnded);
        assert_ne!(state, LiveState::Stalled);
        // PresumedEnded is an INFERENCE from a missing close; Finished
        // requires an observed end signal. They must never collapse.
        assert_ne!(state, LiveState::Finished);
    }

    #[test]
    fn agent_abandon_boundary_is_inclusive_and_one_second_under_is_still_stalled() {
        let policy = LivePolicy::default();
        let now = 1_000_000;
        let (at, _) = derive_state(
            Holder::Agent,
            now - policy.abandon_after_secs,
            now,
            StateSource::Transcript,
            &policy,
        );
        assert_eq!(at, LiveState::PresumedEnded);
        let (under, _) = derive_state(
            Holder::Agent,
            now - policy.abandon_after_secs + 1,
            now,
            StateSource::Transcript,
            &policy,
        );
        assert_eq!(under, LiveState::Stalled);
    }

    /// An explicit `end` beat is `Finished` no matter how old — the
    /// abandon horizon only ever applies to an agent-held turn.
    #[test]
    fn ended_holder_is_finished_even_past_the_abandon_horizon() {
        let policy = LivePolicy::default();
        let now = 1_000_000;
        let (state, _) = derive_state(
            Holder::Ended,
            now - (30 * 86_400),
            now,
            StateSource::Hook,
            &policy,
        );
        assert_eq!(state, LiveState::Finished);
    }

    #[test]
    fn agent_stalled_boundary_is_inclusive_at_exactly_the_threshold() {
        let policy = LivePolicy::default();
        let now = 1_000_000;
        let (state, _) = derive_state(
            Holder::Agent,
            now - policy.stall_after_secs,
            now,
            StateSource::Transcript,
            &policy,
        );
        assert_eq!(state, LiveState::Stalled);
    }

    #[test]
    fn agent_one_second_under_the_stall_boundary_is_still_working() {
        let policy = LivePolicy::default();
        let now = 1_000_000;
        let (state, _) = derive_state(
            Holder::Agent,
            now - policy.stall_after_secs + 1,
            now,
            StateSource::Transcript,
            &policy,
        );
        assert_eq!(state, LiveState::Working);
    }

    #[test]
    fn human_waiting_when_silent_is_under_cold_threshold() {
        let policy = LivePolicy::default();
        let (state, conf) = derive_state(
            Holder::Human,
            1_000,
            1_000 + 100,
            StateSource::Hook,
            &policy,
        );
        assert_eq!(state, LiveState::Waiting);
        assert_eq!(conf, Confidence::Observed);
    }

    #[test]
    fn human_cold_past_the_cold_threshold() {
        let policy = LivePolicy::default();
        let now = 1_000_000;
        let (state, _) = derive_state(
            Holder::Human,
            now - policy.cold_after_secs - 1,
            now,
            StateSource::Transcript,
            &policy,
        );
        assert_eq!(state, LiveState::Cold);
    }

    #[test]
    fn human_cold_boundary_is_inclusive_at_exactly_the_threshold() {
        let policy = LivePolicy::default();
        let now = 1_000_000;
        let (state, _) = derive_state(
            Holder::Human,
            now - policy.cold_after_secs,
            now,
            StateSource::Transcript,
            &policy,
        );
        assert_eq!(state, LiveState::Cold);
    }

    #[test]
    fn ended_holder_is_always_finished_regardless_of_silence() {
        let policy = LivePolicy::default();
        let (state_fresh, _) =
            derive_state(Holder::Ended, 1_000, 1_000, StateSource::Hook, &policy);
        let (state_old, _) = derive_state(Holder::Ended, 0, 10_000_000, StateSource::Hook, &policy);
        assert_eq!(state_fresh, LiveState::Finished);
        assert_eq!(state_old, LiveState::Finished);
    }

    #[test]
    fn confidence_is_a_fixed_function_of_source() {
        let policy = LivePolicy::default();
        let (_, hook) = derive_state(Holder::Human, 0, 0, StateSource::Hook, &policy);
        let (_, transcript) = derive_state(Holder::Human, 0, 0, StateSource::Transcript, &policy);
        let (_, capture) = derive_state(Holder::Human, 0, 0, StateSource::Capture, &policy);
        assert_eq!(hook, Confidence::Observed);
        assert_eq!(transcript, Confidence::Inferred);
        assert_eq!(capture, Confidence::Presumed);
    }

    #[test]
    fn silence_is_clamped_never_negative_inside_derive_state() {
        let policy = LivePolicy::default();
        // last_activity is AHEAD of now (mid-append clock skew) — must read
        // as zero silence (Working), never underflow/panic.
        let (state, _) = derive_state(
            Holder::Agent,
            2_000,
            1_000,
            StateSource::Transcript,
            &policy,
        );
        assert_eq!(state, LiveState::Working);
    }

    // --- rule 4: clamp_last_activity_unix --------------------------------

    #[test]
    fn rule4_mtime_ahead_of_clock_is_clamped_to_now() {
        assert_eq!(clamp_last_activity_unix(2_000, 1_000), 1_000);
        assert_eq!(clamp_last_activity_unix(500, 1_000), 500);
    }

    // --- classify_claude_transcript: rule 1 ------------------------------

    /// Rule 1: the last physical LINE of the file is very often NOT an
    /// assistant record — this must not be read as "no signal"; the last
    /// record with type:"assistant" is the oracle regardless of what comes
    /// after it.
    #[test]
    fn rule1_uses_last_assistant_record_not_the_physically_last_line() {
        let tmp = tempfile::tempdir().unwrap();
        let content = concat!(
            r#"{"type":"assistant","message":{"stop_reason":"tool_use","model":"claude-fable-5"}}"#,
            "\n",
            r#"{"type":"system","subtype":"info"}"#,
            "\n",
            r#"{"type":"ai-title","aiTitle":"Doing the thing"}"#,
            "\n",
            r#"{"type":"queue-operation","op":"drain"}"#,
            "\n",
        );
        let p = write_file(tmp.path(), "sid-rule1.jsonl", content);
        let policy = LivePolicy::default();
        let got = classify_claude_transcript(&p, 100_000_000, &policy).unwrap();
        assert_eq!(got.holder, Holder::Agent);
        assert_eq!(got.state, LiveState::Working);
        assert_eq!(got.title.as_deref(), Some("Doing the thing"));
    }

    // --- classify_claude_transcript: rule 2 ------------------------------

    #[test]
    fn rule2_tool_use_stop_reason_is_agent() {
        let tmp = tempfile::tempdir().unwrap();
        let content = r#"{"type":"assistant","message":{"stop_reason":"tool_use"}}
"#;
        let p = write_file(tmp.path(), "sid-r2a.jsonl", content);
        let got = classify_claude_transcript(&p, 100_000_000, &LivePolicy::default()).unwrap();
        assert_eq!(got.holder, Holder::Agent);
    }

    #[test]
    fn rule2_end_turn_stop_sequence_max_tokens_are_all_human() {
        for reason in ["end_turn", "stop_sequence", "max_tokens"] {
            let tmp = tempfile::tempdir().unwrap();
            let content = format!(
                r#"{{"type":"assistant","message":{{"stop_reason":"{reason}"}}}}
"#
            );
            let p = write_file(tmp.path(), "sid-r2b.jsonl", &content);
            let got = classify_claude_transcript(&p, 100_000_000, &LivePolicy::default()).unwrap();
            assert_eq!(got.holder, Holder::Human, "stop_reason={reason}");
        }
    }

    // --- classify_claude_transcript: rule 3 ------------------------------

    /// Rule 3: a `tool_result` user record after an `end_turn` assistant
    /// record means the agent is still mid-turn — Agent, not Human.
    #[test]
    fn rule3_tool_result_after_end_turn_flips_holder_back_to_agent() {
        let tmp = tempfile::tempdir().unwrap();
        let content = concat!(
            r#"{"type":"assistant","message":{"stop_reason":"end_turn"}}"#,
            "\n",
            r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"ok"}]}}"#,
            "\n",
        );
        let p = write_file(tmp.path(), "sid-r3a.jsonl", content);
        let got = classify_claude_transcript(&p, 100_000_000, &LivePolicy::default()).unwrap();
        assert_eq!(got.holder, Holder::Agent);
        assert!(got.why.as_deref().unwrap().contains("tail=tool_result"));
    }

    /// Rule 3: a plain `text` user record after an `end_turn` assistant
    /// record means the HUMAN just spoke — which still means Agent (it now
    /// owes a reply), and the why-tag must say `user_prompt`, not
    /// `tool_result` — they are different facts.
    #[test]
    fn rule3_fresh_human_text_after_end_turn_is_also_agent_but_tagged_differently() {
        let tmp = tempfile::tempdir().unwrap();
        let content = concat!(
            r#"{"type":"assistant","message":{"stop_reason":"end_turn"}}"#,
            "\n",
            r#"{"type":"user","message":{"content":[{"type":"text","text":"go on"}]}}"#,
            "\n",
        );
        let p = write_file(tmp.path(), "sid-r3b.jsonl", content);
        let got = classify_claude_transcript(&p, 100_000_000, &LivePolicy::default()).unwrap();
        assert_eq!(got.holder, Holder::Agent);
        assert!(got.why.as_deref().unwrap().contains("tail=user_prompt"));
    }

    /// The plain-string `content` shape observed on this box (e.g. the
    /// local-command-caveat records) must be treated as human text, not
    /// crash on the `as_array()` mismatch.
    #[test]
    fn rule3_plain_string_content_is_treated_as_human_text_not_tool_result() {
        let tmp = tempfile::tempdir().unwrap();
        let content = concat!(
            r#"{"type":"assistant","message":{"stop_reason":"end_turn"}}"#,
            "\n",
            r#"{"type":"user","message":{"content":"<local-command-caveat>hi</local-command-caveat>"}}"#,
            "\n",
        );
        let p = write_file(tmp.path(), "sid-r3c.jsonl", content);
        let got = classify_claude_transcript(&p, 100_000_000, &LivePolicy::default()).unwrap();
        assert_eq!(got.holder, Holder::Agent);
        assert!(got.why.as_deref().unwrap().contains("tail=user_prompt"));
    }

    /// No trailing user record at all: the assistant's own terminal
    /// stop_reason stands — Human.
    #[test]
    fn rule3_no_trailing_user_record_leaves_the_assistant_stop_reason_authoritative() {
        let tmp = tempfile::tempdir().unwrap();
        let content = r#"{"type":"assistant","message":{"stop_reason":"end_turn"}}
"#;
        let p = write_file(tmp.path(), "sid-r3d.jsonl", content);
        let got = classify_claude_transcript(&p, 100_000_000, &LivePolicy::default()).unwrap();
        assert_eq!(got.holder, Holder::Human);
        assert_eq!(got.why.as_deref(), Some("stop_reason=end_turn"));
    }

    // --- classify_claude_transcript: rule 4 (since_secs clamp) -----------

    #[test]
    fn rule4_since_secs_on_the_returned_session_is_never_negative() {
        let tmp = tempfile::tempdir().unwrap();
        let content = r#"{"type":"assistant","message":{"stop_reason":"tool_use"}}
"#;
        let p = write_file(tmp.path(), "sid-r4.jsonl", content);
        // now_unix far in the past relative to the file's real (fresh) mtime
        // — since_unix must clamp down to now_unix, so since_secs is 0.
        let now_in_the_past = 1;
        let got = classify_claude_transcript(&p, now_in_the_past, &LivePolicy::default()).unwrap();
        assert!(got.since_secs >= 0);
        assert_eq!(got.since_unix, now_in_the_past);
        assert_eq!(got.since_secs, 0);
    }

    // --- robustness -------------------------------------------------------

    #[test]
    fn robustness_empty_file_returns_none() {
        let tmp = tempfile::tempdir().unwrap();
        let p = write_file(tmp.path(), "sid-empty.jsonl", "");
        assert!(classify_claude_transcript(&p, 100_000_000, &LivePolicy::default()).is_none());
    }

    #[test]
    fn robustness_no_assistant_record_returns_none() {
        let tmp = tempfile::tempdir().unwrap();
        let content = concat!(
            r#"{"type":"user","message":{"content":"hello"}}"#,
            "\n",
            r#"{"type":"system","subtype":"info"}"#,
            "\n",
        );
        let p = write_file(tmp.path(), "sid-nouser.jsonl", content);
        assert!(classify_claude_transcript(&p, 100_000_000, &LivePolicy::default()).is_none());
    }

    #[test]
    fn robustness_pure_garbage_returns_none_not_a_panic() {
        let tmp = tempfile::tempdir().unwrap();
        let p = write_file(
            tmp.path(),
            "sid-garbage.jsonl",
            "not json at all\n{{{\nrandom bytes",
        );
        assert!(classify_claude_transcript(&p, 100_000_000, &LivePolicy::default()).is_none());
    }

    #[test]
    fn robustness_ambiguous_stop_reason_with_no_trailing_user_is_none() {
        let tmp = tempfile::tempdir().unwrap();
        // A stop_reason outside the closed {tool_use, end_turn,
        // stop_sequence, max_tokens} set, and nothing conversational after
        // it — genuinely ambiguous, must not guess.
        let content = r#"{"type":"assistant","message":{"stop_reason":"refusal"}}
"#;
        let p = write_file(tmp.path(), "sid-ambiguous.jsonl", content);
        assert!(classify_claude_transcript(&p, 100_000_000, &LivePolicy::default()).is_none());
    }

    #[test]
    fn robustness_torn_trailing_line_is_skipped_not_errored() {
        let tmp = tempfile::tempdir().unwrap();
        let mut content = String::new();
        content.push_str(r#"{"type":"assistant","message":{"stop_reason":"tool_use"}}"#);
        content.push('\n');
        // A torn/partial line — the writer is mid-append. No trailing
        // newline: this must be skipped (warned, not parsed), and the
        // valid record above must still classify successfully.
        content.push_str(r#"{"type":"assistant","message":{"stop_reason":"end_"#);
        let p = write_file(tmp.path(), "sid-torn.jsonl", &content);
        let got = classify_claude_transcript(&p, 100_000_000, &LivePolicy::default()).unwrap();
        assert_eq!(got.holder, Holder::Agent);
    }

    /// Never full-parses: a valid record placed BEFORE the
    /// [`LIVE_TAIL_BYTES`] window must be invisible to the classifier —
    /// only the tail window's own state is honoured.
    #[test]
    fn tail_window_bounds_the_read_to_at_most_live_tail_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let mut content = String::new();
        // A title that would win if the whole file were read.
        content.push_str(r#"{"type":"ai-title","aiTitle":"STALE — outside the window"}"#);
        content.push('\n');
        // Padding well past LIVE_TAIL_BYTES so the line above falls outside
        // the tail window entirely.
        let filler_line = format!(r#"{{"type":"system","pad":"{}"}}"#, "x".repeat(4000));
        let filler_lines_needed = (LIVE_TAIL_BYTES as usize) / (filler_line.len() + 1) + 4;
        for _ in 0..filler_lines_needed {
            content.push_str(&filler_line);
            content.push('\n');
        }
        content.push_str(r#"{"type":"ai-title","aiTitle":"fresh — inside the window"}"#);
        content.push('\n');
        content.push_str(r#"{"type":"assistant","message":{"stop_reason":"tool_use"}}"#);
        content.push('\n');
        let p = write_file(tmp.path(), "sid-window.jsonl", &content);
        assert!(fs::metadata(&p).unwrap().len() > LIVE_TAIL_BYTES);
        let got = classify_claude_transcript(&p, 100_000_000, &LivePolicy::default()).unwrap();
        assert_eq!(got.title.as_deref(), Some("fresh — inside the window"));
    }

    // --- scan_claude_projects ---------------------------------------------

    #[test]
    fn scan_finds_the_depth2_transcript_and_never_descends_into_subagents() {
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path().join("-home-user-project-kb");
        fs::create_dir_all(&proj).unwrap();
        write_file(
            &proj,
            "real-session.jsonl",
            "{\"type\":\"assistant\",\"message\":{\"stop_reason\":\"tool_use\"}}\n",
        );
        // A per-session subagent nest, sibling to the real transcript —
        // must never be opened or returned.
        let sub_dir = proj.join("real-session").join("subagents");
        fs::create_dir_all(&sub_dir).unwrap();
        write_file(
            &sub_dir,
            "agent-1.jsonl",
            "{\"type\":\"assistant\",\"message\":{\"stop_reason\":\"tool_use\"}}\n",
        );
        let got = scan_claude_projects(tmp.path(), real_now(), &LivePolicy::default(), 86_400);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].session_id, "real-session");
    }

    #[test]
    fn scan_cheap_gate_skips_a_too_old_file_before_opening_it() {
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path().join("-proj");
        fs::create_dir_all(&proj).unwrap();
        write_file(
            &proj,
            "s.jsonl",
            "{\"type\":\"assistant\",\"message\":{\"stop_reason\":\"tool_use\"}}\n",
        );
        // A negative max_age means "older than -1 seconds old" — since a
        // freshly-written file's age is >= 0, this excludes it via the
        // cheap gate deterministically without needing to fake an old
        // mtime.
        let now = real_now();
        let excluded = scan_claude_projects(tmp.path(), now, &LivePolicy::default(), -1);
        assert!(excluded.is_empty(), "{excluded:?}");
        let included = scan_claude_projects(tmp.path(), now, &LivePolicy::default(), 86_400);
        assert_eq!(included.len(), 1);
    }

    #[test]
    fn scan_respects_the_global_cap() {
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path().join("-cap");
        fs::create_dir_all(&proj).unwrap();
        let n = LIVE_SCAN_CAP + 64;
        for i in 0..n {
            write_file(
                &proj,
                &format!("s{i}.jsonl"),
                "{\"type\":\"assistant\",\"message\":{\"stop_reason\":\"tool_use\"}}\n",
            );
        }
        let got = scan_claude_projects(tmp.path(), real_now(), &LivePolicy::default(), 86_400);
        assert!(
            got.len() <= LIVE_SCAN_CAP,
            "cap {LIVE_SCAN_CAP} exceeded: got {}",
            got.len()
        );
        assert_eq!(got.len(), LIVE_SCAN_CAP);
    }

    #[test]
    fn scan_returns_empty_for_a_nonexistent_root_not_an_error_or_panic() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("does-not-exist");
        let got = scan_claude_projects(&missing, 100_000_000, &LivePolicy::default(), 86_400);
        assert!(got.is_empty());
    }

    #[test]
    fn skipped_jsonl_warn_names_session_id_and_a_redacted_prefix() {
        let secret = "sk-abcdefghijklmnopqrstuvwxyz012345";
        let line = format!("not-json {secret} trailing-garbage");
        let note = skipped_jsonl_warn(Path::new("/tmp/proj/sid-torn.jsonl"), &line);
        assert_eq!(note.session_id, "sid-torn");
        assert!(note.excerpt.chars().count() <= 80, "{}", note.excerpt);
        assert!(!note.excerpt.contains(secret), "{}", note.excerpt);
        assert!(
            note.excerpt.contains("[redacted:api-key]"),
            "{}",
            note.excerpt
        );
        assert_eq!(
            skipped_jsonl_warn(Path::new("/"), "x").session_id,
            "",
            "a path with no file stem still warns, with an empty session id"
        );
    }

    #[test]
    fn skipped_jsonl_warn_does_not_salvage_a_valid_suffix() {
        let suffix = r#"{"type":"assistant","message":{"stop_reason":"end_turn"}}"#;
        let line = format!("{}{}", "x".repeat(90), suffix);
        let note = skipped_jsonl_warn(Path::new("sid.jsonl"), &line);
        assert_eq!(note.excerpt.chars().count(), 80);
        assert!(note.excerpt.chars().all(|c| c == 'x'), "{}", note.excerpt);
        assert!(!note.excerpt.contains("end_turn"));
        assert!(!note.excerpt.contains('{'));
        // A torn prefix is not completed into parseable JSON.
        let torn = r#"{"type":"assistant","message":{"stop_reason":"end_"#;
        let torn_note = skipped_jsonl_warn(Path::new("sid.jsonl"), torn);
        assert_eq!(torn_note.excerpt, torn);
        assert!(serde_json::from_str::<Value>(&torn_note.excerpt).is_err());
    }

    #[test]
    fn background_counts_from_wire_rules() {
        use serde_json::json;
        let bc = |a, s, o| {
            Some(BackgroundCounts {
                agent: a,
                shell: s,
                other: o,
            })
        };
        assert_eq!(
            BackgroundCounts::from_wire(&json!({"agent": 2})),
            bc(2, 0, 0)
        );
        assert_eq!(
            BackgroundCounts::from_wire(&json!({"agent": 1, "extra": "x"})),
            bc(1, 0, 0)
        );
        assert_eq!(
            BackgroundCounts::from_wire(&json!({"agent": 99, "shell": 1, "other": 3})),
            bc(99, 1, 3)
        );
        for bad in [
            json!("x"),
            json!([1]),
            json!({"agent": -1}),
            json!({"agent": 100}),
            json!({"agent": 1.5}),
            json!({"agent": "2"}),
            json!({"agent": null}),
            json!({"agent": 0, "shell": 0}),
            json!({"agent": 2, "shell": 100}),
            json!(null),
        ] {
            assert_eq!(BackgroundCounts::from_wire(&bad), None, "{bad}");
        }
    }

    /// BPH-S4: the omp extension reports its in-flight subagents in the
    /// existing `agent` bucket only (the incident shapes are 4 and 9). The
    /// wire object kb-beat.sh builds round-trips, a positive count vetoes the
    /// automatic pause through `total()`, and a malformed count drops the
    /// whole attribute.
    #[test]
    fn omp_in_flight_subagent_counts_round_trip() {
        use serde_json::json;
        for n in [4u8, 9, 99] {
            let got = BackgroundCounts::from_wire(&json!({ "agent": n })).expect("count");
            assert_eq!(
                got,
                BackgroundCounts {
                    agent: n,
                    shell: 0,
                    other: 0
                }
            );
            assert_eq!(got.total(), u16::from(n), "a positive count is a veto");
        }
        // 0 in flight is never sent, and an all-zero object is no attribute.
        assert_eq!(BackgroundCounts::from_wire(&json!({ "agent": 0 })), None);
        for bad in [json!({ "agent": 150 }), json!({ "agent": "4" })] {
            assert_eq!(BackgroundCounts::from_wire(&bad), None, "{bad}");
        }
    }

    /// BPH-S4: a known zero is not an unknown. The omp extension sends
    /// `background_known: true` with no counts when it tracked everything and
    /// nothing is in flight; a missing or malformed flag is unknown.
    #[test]
    fn omp_known_zero_is_not_unknown() {
        use serde_json::json;
        // known, no counts: the counts parse to nothing, the flag says total 0.
        assert_eq!(BackgroundCounts::from_wire(&json!({})), None);
        assert!(background_known_from_wire(Some(&json!(true))));
        // unknown: flag absent or not a strict boolean true.
        assert!(!background_known_from_wire(None));
        for bad in [
            json!(false),
            json!("true"),
            json!(1),
            json!(null),
            json!([true]),
            json!({"known": true}),
        ] {
            assert!(!background_known_from_wire(Some(&bad)), "{bad}");
        }
    }

    #[test]
    fn background_visible_is_waiting_only() {
        for (st, want) in [
            (LiveState::Working, false),
            (LiveState::Stalled, false),
            (LiveState::Waiting, true),
            (LiveState::Cold, false),
            (LiveState::Finished, false),
            (LiveState::PresumedEnded, false),
        ] {
            assert_eq!(background_visible(st), want, "{st:?}");
        }
    }

    #[test]
    fn live_session_json_omits_background_when_none() {
        let t0 = real_now() - 60;
        let mut got = classify_lines(&[tool_use_line("Read", Some(t0))], 0);
        got.background = None;
        let v = serde_json::to_value(&got).unwrap();
        assert!(v.get("background").is_none());
        got.background = Some(BackgroundCounts {
            agent: 1,
            shell: 0,
            other: 0,
        });
        let v = serde_json::to_value(&got).unwrap();
        assert_eq!(v["background"]["agent"], 1);
    }

    #[test]
    fn status_info_from_wire_validates_every_field() {
        use serde_json::json;
        let long = "x".repeat(65);
        let ok = "y".repeat(64);
        let got = LiveStatusInfo::from_wire(&json!({
            "model": long, "branch": ok, "context_pct": 101, "cost_usd": -1, "permission_mode": "yolo"
        }))
        .unwrap();
        assert_eq!(got.model, None);
        assert_eq!(got.branch.as_deref(), Some(ok.as_str()));
        assert_eq!(got.context_pct, None);
        assert_eq!(got.cost_usd, None);
        assert_eq!(got.permission_mode, None);
        for bad in [
            json!({"model": "a\nb"}),
            json!({"model": "  "}),
            json!({"provider": "two words"}),
            json!({"provider": ""}),
            json!({"context_pct": -1}),
            json!({"context_pct": "NaN"}),
            json!({"cost_usd": 1e9}),
            json!({"permission_mode": "acceptEdits"}),
            json!({"extra": 1}),
            json!({}),
            json!("str"),
            json!(null),
        ] {
            assert_eq!(LiveStatusInfo::from_wire(&bad), None, "{bad}");
        }
        let all = LiveStatusInfo::from_wire(&json!({
            "model": " Sonnet ", "provider": "openai-codex",
            "context_pct": 0, "cost_usd": 100000, "permission_mode": "bypass",
            "branch": "main", "unknown": true
        }))
        .unwrap();
        assert_eq!(all.model.as_deref(), Some("Sonnet"));
        assert_eq!(all.provider.as_deref(), Some("openai-codex"));
        assert_eq!(all.context_pct, Some(0));
        assert_eq!(all.cost_usd, Some(100000.0));
        assert_eq!(all.permission_mode, Some(PermissionMode::Bypass));
    }

    #[test]
    fn status_info_rounds_pct_and_cost() {
        use serde_json::json;
        let s =
            LiveStatusInfo::from_wire(&json!({"context_pct": 42.4, "cost_usd": 1.234})).unwrap();
        assert_eq!(s.context_pct, Some(42));
        assert_eq!(s.cost_usd, Some(1.23));
        let s = LiveStatusInfo::from_wire(&json!({"context_pct": 99.6})).unwrap();
        assert_eq!(s.context_pct, Some(100));
    }

    #[test]
    fn live_status_info_json_omits_absent_fields() {
        use serde_json::json;
        let s = LiveStatusInfo {
            permission_mode: Some(PermissionMode::Plan),
            context_pct: Some(7),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(&s).unwrap(),
            json!({"context_pct": 7, "permission_mode": "plan"})
        );
    }

    #[test]
    fn status_info_sanitized_drops_invalid_fields() {
        let s = LiveStatusInfo {
            model: Some("x".repeat(70)),
            provider: Some("a@b".into()),
            context_pct: Some(250),
            cost_usd: Some(f64::NAN),
            permission_mode: Some(PermissionMode::Other),
            branch: Some("ok".into()),
            capture: None,
            save: None,
        };
        let c = s.sanitized().unwrap();
        assert_eq!(c.model, None);
        assert_eq!(c.provider, None);
        assert_eq!(c.context_pct, None);
        assert_eq!(c.cost_usd, None);
        assert_eq!(c.branch.as_deref(), Some("ok"));
        assert_eq!(LiveStatusInfo::default().sanitized(), None);
    }

    #[test]
    fn capture_note_from_wire_table() {
        use serde_json::json;
        let cn = |v: serde_json::Value| LiveStatusInfo::from_wire(&json!({"capture": v}));
        let ok = cn(json!({"state": "refused", "reason": "over_cap", "bytes": 60000000u64, "at": 1_800_000_000}))
            .unwrap()
            .capture
            .unwrap();
        assert_eq!(ok.state, CaptureState::Refused);
        assert_eq!(ok.reason, Some(CaptureReason::OverCap));
        assert_eq!(ok.bytes, Some(60_000_000));
        assert_eq!(ok.at, Some(1_800_000_000));
        // each bad optional field is dropped, the note (and the beat) is kept
        let n = cn(json!({"state": "failed", "reason": "bogus", "bytes": -1, "at": 5}))
            .unwrap()
            .capture
            .unwrap();
        assert_eq!(n.state, CaptureState::Failed);
        assert_eq!((n.reason, n.bytes, n.at), (None, None, None));
        let n = cn(json!({"state": "failed", "reason": "timeout", "bytes": "9", "at": "x"}))
            .unwrap()
            .capture
            .unwrap();
        assert_eq!(n.reason, Some(CaptureReason::Timeout));
        assert_eq!((n.bytes, n.at), (None, None));
        // a bad state drops the note; the other fields keep the beat alive
        for bad in [
            json!({"state": "weird"}),
            json!({"reason": "timeout"}),
            json!("refused"),
            json!(7),
        ] {
            let got =
                LiveStatusInfo::from_wire(&json!({"capture": bad, "branch": "main"})).unwrap();
            assert_eq!(got.capture, None, "{bad}");
            assert_eq!(got.branch.as_deref(), Some("main"));
            assert_eq!(
                LiveStatusInfo::from_wire(&json!({"capture": bad})),
                None,
                "{bad}"
            );
        }
        // a reason on an ok note is dropped
        let n = cn(json!({"state": "ok", "reason": "timeout"}))
            .unwrap()
            .capture
            .unwrap();
        assert_eq!((n.state, n.reason), (CaptureState::Ok, None));
        // unknown extra keys never ride through
        let v =
            serde_json::to_value(cn(json!({"state": "ok", "text": "secret"})).unwrap()).unwrap();
        assert_eq!(v, json!({"capture": {"state": "ok"}}));
    }

    #[test]
    fn capture_only_status_is_not_empty_and_sanitizes() {
        let s = LiveStatusInfo {
            capture: Some(CaptureNote {
                state: CaptureState::Refused,
                reason: Some(CaptureReason::Error),
                bytes: Some(u64::MAX),
                at: Some(3),
            }),
            ..Default::default()
        };
        assert!(!s.is_empty());
        let c = s.sanitized().unwrap().capture.unwrap();
        assert_eq!(
            (c.reason, c.bytes, c.at),
            (Some(CaptureReason::Error), None, None)
        );
    }

    #[test]
    fn save_note_from_wire_keeps_only_what_it_can_trust() {
        use serde_json::json;
        let sn = |v: serde_json::Value| {
            LiveStatusInfo::from_wire(&json!({"save": v})).and_then(|s| s.save)
        };
        let n = sn(json!({"state": "behind", "since": 1_800_000_000, "copy": true})).unwrap();
        assert_eq!(
            (n.state, n.since, n.copy),
            (SaveState::Behind, Some(1_800_000_000), true)
        );
        // a bad time is dropped alone; a copy is claimed only by a plain `true`
        let n = sn(json!({"state": "behind", "since": 5, "copy": "yes", "file": "/x/y"})).unwrap();
        assert_eq!((n.since, n.copy), (None, false));
        assert_eq!(
            serde_json::to_value(n).unwrap(),
            json!({"state": "behind", "copy": false})
        );
        // `saved` clears, and carries nothing else
        let n = sn(json!({"state": "saved", "since": 1_800_000_000, "copy": true})).unwrap();
        assert_eq!((n.state, n.since, n.copy), (SaveState::Saved, None, false));
        for bad in [
            json!({"state": "lost"}),
            json!({"copy": true}),
            json!("behind"),
        ] {
            assert_eq!(sn(bad.clone()), None, "{bad}");
        }
    }

    #[test]
    fn save_note_text_says_since_when_and_whether_a_copy_exists() {
        let mut n = SaveNote {
            state: SaveState::Behind,
            since: Some(1_800_000_000),
            copy: true,
        };
        assert_eq!(
            n.text().as_deref(),
            Some("not saved: the agent no longer saves this session since 2027-01-15 08:00 UTC; kb keeps a copy")
        );
        n.since = None;
        n.copy = false;
        assert_eq!(
            n.text().as_deref(),
            Some("not saved: the agent no longer saves this session; kb has no copy")
        );
        n.state = SaveState::Saved;
        assert_eq!(n.text(), None);
    }

    /// A synthetic classic-PAT-shaped token: long enough for the intake lint
    /// (floor 20) yet shorter than the transcript scrub's own floor (36), so
    /// it SURVIVES the scrub and must drop the whole unit.
    fn survivor_token() -> String {
        format!("ghp_{}", "A1b2".repeat(6))
    }

    #[test]
    fn blocked_request_from_wire_drops_malformed() {
        use serde_json::json;
        let ok = BlockedRequest::from_wire(&json!({"kind": "permission", "tool": "Bash"})).unwrap();
        assert_eq!(
            (ok.kind, ok.tool.as_deref()),
            (RequestKind::Permission, Some("Bash"))
        );
        for bad in [
            json!(null),
            json!("question"),
            json!([]),
            json!({}),
            json!({"kind": "nope"}),
            json!({"kind": 3}),
            json!({"kind": "question", "question": 5}),
            json!({"kind": "question", "summary": ["x"]}),
            json!({"kind": "question", "options": "pg"}),
            json!({"kind": "question", "options": ["pg", 2]}),
            json!({"kind": "permission", "tool": "has space"}),
            json!({"kind": "permission", "tool": 7}),
        ] {
            assert_eq!(BlockedRequest::from_wire(&bad), None, "{bad}");
        }
        // unknown keys are ignored; a request with only a kind is valid.
        let min = BlockedRequest::from_wire(&json!({"kind": "plan", "extra": "x"})).unwrap();
        assert_eq!((min.kind, min.options), (RequestKind::Plan, None));
    }

    #[test]
    fn blocked_request_caps_strips_controls_and_counts_options() {
        use serde_json::json;
        let long = "x".repeat(500);
        let r = BlockedRequest::from_wire(&json!({
            "kind": "question",
            "summary": long,
            "question": format!("Which\u{1b}[31m db\n\tnow?{long}"),
            "options": ["a", "", "b\u{7}b", "c", "d", "e", "f"],
        }))
        .unwrap();
        assert_eq!(
            r.summary.as_deref().unwrap().chars().count(),
            REQUEST_SUMMARY_MAX_CHARS
        );
        let q = r.question.as_deref().unwrap();
        assert_eq!(q.chars().count(), REQUEST_QUESTION_MAX_CHARS);
        assert!(q.starts_with("Which[31m db now?"), "{q}");
        assert!(!q.chars().any(char::is_control));
        assert_eq!(
            r.options.as_deref().unwrap(),
            ["a", "bb", "c", "d"].map(String::from)
        );
        let wide = "y".repeat(200);
        let o = BlockedRequest::from_wire(&json!({"kind": "question", "options": [wide]})).unwrap();
        assert_eq!(
            o.options.unwrap()[0].chars().count(),
            REQUEST_OPTION_MAX_CHARS
        );
    }

    #[test]
    fn request_with_secret_token_is_dropped_whole() {
        use serde_json::json;
        let tok = survivor_token();
        // every string field, and an option past the kept four, drops the lot
        for bad in [
            json!({"kind": "question", "question": format!("use {tok}?")}),
            json!({"kind": "permission", "tool": "Bash", "summary": format!("curl -H {tok}")}),
            json!({"kind": "question", "options": ["a", "b", "c", "d", tok.clone()]}),
        ] {
            assert_eq!(BlockedRequest::from_wire(&bad), None, "{bad}");
        }
        // the egress floor does the same over an already-typed request
        let typed = BlockedRequest {
            kind: RequestKind::Question,
            tool: None,
            asked_by: None,
            summary: Some(format!("x {tok}")),
            question: Some("fine".to_string()),
            options: None,
            summary_redacted: false,
        };
        assert_eq!(typed.sanitized(), None);
        assert_eq!(scrub_line(&format!("fix {tok}"), 70), LineScrub::Secret);
        assert_eq!(scrub_line_opt(&format!("fix {tok}"), 70), None);
    }

    #[test]
    fn a_request_names_the_subagent_that_asks() {
        use serde_json::json;
        let ask = |asked_by: Value| {
            BlockedRequest::from_wire(
                &json!({"kind": "permission", "tool": "Bash", "asked_by": asked_by}),
            )
        };
        let named = ask(json!("judge\nsecurity")).unwrap();
        assert_eq!(named.asked_by.as_deref(), Some("judge security"));
        assert_eq!(named.sanitized().unwrap().asked_by, named.asked_by);
        let disguised = ask(json!("jud\u{202e}ge\u{200b}")).unwrap();
        assert_eq!(disguised.asked_by.as_deref(), Some("judge"));
        let long = ask(json!("n".repeat(200))).unwrap();
        assert_eq!(
            long.asked_by.unwrap().chars().count(),
            REQUEST_ASKED_BY_MAX_CHARS
        );
        // An older hook sends none; a wrong type costs only the name.
        assert_eq!(ask(json!(7)).unwrap().asked_by, None);
        assert_eq!(ask(Value::Null).unwrap().asked_by, None);
    }

    #[test]
    fn a_request_remembers_that_the_scrub_changed_its_summary() {
        use serde_json::json;
        let ask = |summary: &str| {
            BlockedRequest::from_wire(
                &json!({"kind": "permission", "tool": "Bash", "summary": summary}),
            )
            .unwrap()
        };
        // Built from parts: no key shape sits in the source.
        let key = |end: &str| format!("-----{end} PRIVATE {}-----", "KEY");
        let hidden = ask(&format!(
            "echo {}; touch /tmp/x; {}",
            key("BEGIN"),
            key("END")
        ));
        assert_eq!(
            hidden.summary.as_deref(),
            Some("echo [redacted:private-key]")
        );
        assert!(hidden.summary_redacted);
        assert!(hidden.sanitized().unwrap().summary_redacted);
        // Flattening and cutting hide nothing the reader cannot see.
        for plain in ["cargo  test\n", &"x".repeat(500)] {
            assert!(!ask(plain).summary_redacted, "{plain}");
        }
        assert!(serde_json::to_value(&hidden)
            .unwrap()
            .get("summary_redacted")
            .is_none());
    }

    #[test]
    fn scrub_line_scrubs_before_capping_and_flattens() {
        // a token straddling the cap must not become an unflagged fragment
        let tok = survivor_token();
        let padded = format!("{}{tok}", "p".repeat(60));
        assert_eq!(scrub_line(&padded, 70), LineScrub::Secret);
        assert_eq!(
            scrub_line("  a \n b\t c ", 70),
            LineScrub::Text("a b c".to_string())
        );
        assert_eq!(scrub_line(" \n\t ", 70), LineScrub::Empty);
        assert_eq!(
            scrub_line_opt(&"z".repeat(200), 70)
                .unwrap()
                .chars()
                .count(),
            70
        );
    }

    #[test]
    fn blocked_request_fingerprint_tracks_content_and_serializes_without_it() {
        use serde_json::json;
        let a = BlockedRequest::from_wire(
            &json!({"kind": "question", "question": "Which db?", "options": ["pg", "sqlite"]}),
        )
        .unwrap();
        let same = a.clone();
        let other_opt = BlockedRequest::from_wire(
            &json!({"kind": "question", "question": "Which db?", "options": ["pg", "mysql"]}),
        )
        .unwrap();
        let other_kind = BlockedRequest::from_wire(
            &json!({"kind": "plan", "question": "Which db?", "options": ["pg", "sqlite"]}),
        )
        .unwrap();
        assert_eq!(a.fingerprint(), same.fingerprint());
        assert_ne!(a.fingerprint(), other_opt.fingerprint());
        assert_ne!(a.fingerprint(), other_kind.fingerprint());
        let v = serde_json::to_value(BlockedRequest::from_wire(&json!({"kind": "plan"})).unwrap())
            .unwrap();
        assert_eq!(v, json!({"kind": "plan"}));
        assert_eq!(
            serde_json::to_value(NameSource::Fallback).unwrap(),
            json!("fallback")
        );
        assert_eq!(NameSource::parse("derived"), Some(NameSource::Derived));
        assert_eq!(NameSource::parse("x"), None);
    }

    #[test]
    fn a_told_line_is_what_was_written_or_nothing() {
        let told = |raw: &str| ToldLine::parse(raw, 7).map(|t| t.text);
        assert_eq!(told("  It is live. \n").as_deref(), Ok("It is live."));
        // Nothing is redrawn: two spaces, markup and emoji stay as they are.
        for text in [
            "a  b",
            "<b>x</b> [y](z)",
            "done \u{2714}\u{FE0F}",
            "\u{1F469}\u{200D}\u{1F4BB}",
        ] {
            assert_eq!(told(text).as_deref(), Ok(text));
        }
        let longest = "\u{e8}".repeat(TOLD_MAX_CHARS);
        assert_eq!(told(&longest), Ok(longest.clone()));
        let token = ["ghp_", &"a1B2".repeat(9)].concat();
        for (raw, why) in [
            (String::new(), NotALine::Empty),
            (" \n\t".into(), NotALine::Empty),
            ("\u{200B}\u{FE0F}".into(), NotALine::Empty),
            (format!("{longest}x"), NotALine::Long),
            ("one\ntwo".into(), NotALine::Unprintable),
            ("one\u{2028}two".into(), NotALine::Unprintable),
            ("a\u{1b}[31m".into(), NotALine::Unprintable),
            ("safe \u{202E}txt.exe".into(), NotALine::Unprintable),
            ("a\u{2066}b".into(), NotALine::Unprintable),
            (format!("the key is {token}"), NotALine::Secret),
        ] {
            assert_eq!(told(&raw), Err(why), "{raw:?}");
        }
        let line = ToldLine::parse("It is live", 7).unwrap();
        assert_eq!(line.sanitized(), Some(line.clone()));
        assert!(!format!("{line:?}").contains("live"), "never in a log");
        let kept = ToldLine {
            text: format!("the key is {token}"),
            at_unix: 7,
        };
        assert_eq!(kept.sanitized(), None);
    }

    // invariant:11 the pending request, first prompt, name provenance and what
    // an agent told are surfaced, never scored
    #[test]
    fn no_ranking_module_reads_live_request() {
        const RANKERS: &[(&str, &str)] = &[
            ("memory.rs", include_str!("../memory.rs")),
            ("fusion.rs", include_str!("../fusion.rs")),
            ("resurface.rs", include_str!("../resurface.rs")),
            ("triage.rs", include_str!("../triage.rs")),
            ("query.rs", include_str!("../query.rs")),
            ("sessions/projects.rs", include_str!("projects.rs")),
        ];
        for (name, src) in RANKERS {
            for needle in [
                "BlockedRequest",
                "first_prompt",
                "name_source",
                "NameSource",
                "ToldLine",
            ] {
                assert!(
                    !src.contains(needle),
                    "{name} names `{needle}` -- the live request, first-prompt hint, name provenance and what an agent told are \
                     SURFACED, NEVER SCORED: they may be rendered beside a row, never folded into a rank, \
                     a sort key or a filter"
                );
            }
        }
        // and derive_state's own signature cannot see them: it takes the two
        // axes, the clock, the source and the policy, nothing else.
        let src = include_str!("live.rs");
        let sig = src
            .split("pub fn derive_state(")
            .nth(1)
            .and_then(|r| r.split(") ->").next())
            .unwrap();
        for needle in ["request", "first_prompt", "name", "title", "told"] {
            assert!(!sig.contains(needle), "derive_state takes `{needle}`");
        }
    }
}
