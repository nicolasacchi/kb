//! `kb-session-link/1` — the one record that says which session another one
//! came from: another way of it, the same conversation under a new id, handed
//! over from the other tool, started from it, or a side question.
//!
//! A session has at most ONE origin, so the ways of a conversation form a tree.
//! Two sources, one reader ([`resolve`]):
//!
//! - the **ledger** (`<state>/session-links.jsonl`): what was done, who did it
//!   and when, written before the act. Append-only rows, folded by `request`.
//! - the **files** ([`OriginScan`], [`omp_origin`], [`compare`]): what the tools
//!   themselves left in a transcript, kept on the session row (V0054) because
//!   they delete their files.
//!
//! The ledger wins on what, who and when; the files win on where the two part,
//! unless the act recorded it. Nothing is guessed: a point that is not known is
//! `None`, and two sessions that only began at the same time or with the same
//! words are not linked.
//!
//! Pure: no clock, no disk, no lock. SURFACED, NEVER SCORED (invariant #11):
//! `no_ranking_module_names_the_links` keeps every ranking module away from it.
//! No text of a message is in any of it, only keys.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::chain::left_behind_lines;
use super::lineage::is_plain_token_pub as is_plain_token;
use super::{classify_user_text, user_message_text, UserTextClass};

/// The schema string of a ledger row.
pub const SCHEMA: &str = "kb-session-link/1";

/// `own_from_line` of a session whose file was compared with the older ones of
/// its folder and shares nothing with them: it is not looked at again.
pub const LOOKED: i64 = 0;

// (Plain comments on the wire types: ts-rs would copy a doc comment into the
// generated TS files.)

// What the one session is to the other.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkKind {
    // Another way of the same conversation.
    Way,
    // The same, made by going back to before a message.
    Back,
    // The same conversation under a new id.
    Continued,
    // Its work went on in the other tool, or in a new session of the same one.
    Handover,
    // The next stored part of one long session.
    Part,
    // A new session that was started from this one.
    Started,
    // A side question: folded under its parent, never a way.
    Question,
    // Both begin the same, and which one is the older cannot be told.
    Same,
}

impl LinkKind {
    pub const ALL: [LinkKind; 8] = [
        LinkKind::Way,
        LinkKind::Back,
        LinkKind::Continued,
        LinkKind::Handover,
        LinkKind::Part,
        LinkKind::Started,
        LinkKind::Question,
        LinkKind::Same,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            LinkKind::Way => "way",
            LinkKind::Back => "back",
            LinkKind::Continued => "continued",
            LinkKind::Handover => "handover",
            LinkKind::Part => "part",
            LinkKind::Started => "started",
            LinkKind::Question => "question",
            LinkKind::Same => "same",
        }
    }

    pub fn parse(s: &str) -> Option<LinkKind> {
        LinkKind::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// The conversation itself goes on in the other session. The old
    /// `continued_from` / `continued_in` fields carry these and no others.
    pub fn goes_on(self) -> bool {
        matches!(
            self,
            LinkKind::Way | LinkKind::Back | LinkKind::Continued | LinkKind::Handover
        )
    }

    /// The other session holds the same messages, copied: what they used and did
    /// is in both. A handover begins with a text of its own.
    pub fn copies(self) -> bool {
        matches!(
            self,
            LinkKind::Way
                | LinkKind::Back
                | LinkKind::Continued
                | LinkKind::Same
                | LinkKind::Question
        )
    }

    /// The two stand in one family: everything but a session of its own that
    /// was only started from here, and a side question.
    pub fn is_family(self) -> bool {
        !matches!(self, LinkKind::Started | LinkKind::Question)
    }
}

// Who made the link.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkBy {
    You,
    Agent,
    Tool,
    Unknown,
}

// `planned`: asked for, and no session has begun yet.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkState {
    Planned,
    Opened,
    Failed,
}

// How kb knows it, the weakest first.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LinkProof {
    // The `[kb-handoff ...]` line at the start of the session.
    Marker,
    SharedMessages,
    ToolPointer,
    Act,
    // The stored parts of one session name each other.
    Parts,
}

impl LinkProof {
    pub fn as_str(self) -> &'static str {
        match self {
            LinkProof::Marker => "marker",
            LinkProof::SharedMessages => "shared-messages",
            LinkProof::ToolPointer => "tool-pointer",
            LinkProof::Act => "act",
            LinkProof::Parts => "parts",
        }
    }

    pub fn parse(s: &str) -> Option<LinkProof> {
        [
            LinkProof::Marker,
            LinkProof::SharedMessages,
            LinkProof::ToolPointer,
            LinkProof::Act,
            LinkProof::Parts,
        ]
        .into_iter()
        .find(|p| p.as_str() == s)
    }
}

// Where the two part: the last message they share, and the number of the
// person's message at that place. Either is absent when it is not known.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftAt {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub message_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub n: Option<u32>,
}

impl LeftAt {
    pub fn is_unknown(&self) -> bool {
        self.message_key.is_none() && self.n.is_none()
    }
}

// The other end of a link, as every surface shows it. `session_id` is absent
// while no session has begun in the terminal `term`. `captured`: kb has it saved;
// without it `title` is absent and the page opens `term`.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionWay {
    pub kind: LinkKind,
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub term: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub title: Option<String>,
    pub captured: bool,
    pub left_at: LeftAt,
    pub by: LinkBy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub at_unix: Option<i64>,
    pub state: LinkState,
    pub proof: LinkProof,
}

/// How a tool is called in a sentence.
fn tool_name(harness: &str) -> &str {
    match harness {
        "claude" => "Claude Code",
        other => other,
    }
}

impl SessionWay {
    fn name(&self) -> String {
        let id = self.session_id.as_deref().unwrap_or("a new session");
        let name = self.title.as_deref().filter(|t| !t.trim().is_empty());
        super::truncate_chars_ellipsis(name.unwrap_or(id), 80)
    }

    /// The sentence of a session about the one it came from.
    pub fn origin_words(&self) -> String {
        let name = self.name();
        let line = match (self.kind, self.left_at.n) {
            (LinkKind::Way, Some(n)) => format!("Another way, from message {n} of {name}"),
            (LinkKind::Way, None) => format!("Another way of {name}"),
            (LinkKind::Back, Some(n)) => format!("Went back to before message {n} of {name}"),
            (LinkKind::Back, None) => format!("Went back in {name}"),
            (LinkKind::Continued, _) => format!("Goes on from {name}"),
            (LinkKind::Handover, _) => {
                format!("Handed over from {}: {name}", tool_name(&self.harness))
            }
            (LinkKind::Part, _) => format!("Next part of {name}"),
            (LinkKind::Started, _) => format!("Started from {name}"),
            (LinkKind::Question, _) => format!("Side question of {name}"),
            (LinkKind::Same, _) => format!("Same beginning as {name}"),
        };
        self.with_state(line)
    }

    /// The sentence of a session about one that came from it.
    pub fn way_words(&self) -> String {
        let name = self.name();
        let line = match (self.kind, self.left_at.n) {
            (LinkKind::Way, Some(n)) => format!("Another way starts at message {n}: {name}"),
            (LinkKind::Way, None) => format!("Another way: {name}"),
            (LinkKind::Back, Some(n)) => format!("Another way starts before message {n}: {name}"),
            (LinkKind::Back, None) => format!("Another way: {name}"),
            (LinkKind::Continued, _) => format!("Goes on in {name}"),
            (LinkKind::Handover, _) => {
                format!("Handed over to {}: {name}", tool_name(&self.harness))
            }
            (LinkKind::Part, _) => format!("Next part: {name}"),
            (LinkKind::Started, _) => format!("A new session was started from here: {name}"),
            (LinkKind::Question, _) => format!("Side question: {name}"),
            (LinkKind::Same, _) => format!("Same beginning as {name}"),
        };
        self.with_state(line)
    }

    fn with_state(&self, line: String) -> String {
        match (self.captured, &self.term) {
            (true, _) => line,
            (false, Some(_)) => format!("{line} (not saved yet)"),
            (false, None) => format!("{line} (not saved)"),
        }
    }
}

/// Most ways a text names; the others are a number.
const WAYS_NAMED: usize = 10;

/// The links of a session for a text: a sentence each, and the id where the
/// sentence has the name.
pub fn link_lines(origin: Option<&SessionWay>, ways: &[SessionWay]) -> Vec<String> {
    let with_id = |way: &SessionWay, words: String| match (&way.title, &way.session_id) {
        (Some(_), Some(id)) => format!("{words} [{id}]"),
        _ => words,
    };
    let from = origin.map(|o| with_id(o, o.origin_words()));
    let named = ways.iter().take(WAYS_NAMED);
    let named = named.map(|w| with_id(w, w.way_words()));
    let mut lines: Vec<String> = from.into_iter().chain(named).collect();
    if ways.len() > WAYS_NAMED {
        lines.push(format!("{} more came from it", ways.len() - WAYS_NAMED));
    }
    lines
}

// ---------------------------------------------------------------------------
// The ledger
// ---------------------------------------------------------------------------

/// The new session of a link: its terminal while its id is not known.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkChild {
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub term: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkFrom {
    pub harness: String,
    pub session_id: String,
}

/// One line of the ledger. Every row is whole, so any of them can be the last.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerRow {
    pub schema: String,
    /// The id of the act: a press that arrives twice is one link.
    pub request: String,
    pub at: i64,
    pub state: LinkState,
    pub kind: LinkKind,
    pub by: LinkBy,
    pub proof: LinkProof,
    pub child: LinkChild,
    pub from: LinkFrom,
    #[serde(default)]
    pub left_at: LeftAt,
}

/// The ledger holds a row of a schema this binary does not know: it is left
/// alone, and nothing is written to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownSchema;

/// The rows of a ledger text. A line that is no whole JSON object is what an
/// interrupted write leaves, and is passed over; so is one that lacks a field.
pub fn parse_ledger(text: &str) -> Result<Vec<LedgerRow>, UnknownSchema> {
    let mut rows = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v.get("schema").and_then(Value::as_str) != Some(SCHEMA) {
            return Err(UnknownSchema);
        }
        if let Ok(row) = serde_json::from_value::<LedgerRow>(v) {
            rows.push(row);
        }
    }
    Ok(rows)
}

/// The acts of a ledger, one for each request, in the order they were made.
/// What the first row says of who and when stays; a later row adds the terminal,
/// the session and how it ended. One that opened is not taken back.
pub fn fold_ledger(rows: &[LedgerRow]) -> Vec<LedgerRow> {
    let mut at: HashMap<&str, usize> = HashMap::new();
    let mut acts: Vec<LedgerRow> = Vec::new();
    for row in rows {
        let Some(&i) = at.get(row.request.as_str()) else {
            at.insert(&row.request, acts.len());
            acts.push(row.clone());
            continue;
        };
        let act = &mut acts[i];
        // Tried again after it failed: it counts from now, with what it is now.
        if act.state == LinkState::Failed && row.state == LinkState::Planned {
            act.clone_from(row);
            continue;
        }
        if act.state != LinkState::Opened {
            act.state = row.state;
        }
        if act.child.session_id.is_none() {
            act.child.session_id.clone_from(&row.child.session_id);
        }
        if act.child.term.is_none() {
            act.child.term.clone_from(&row.child.term);
        }
        if act.left_at.is_unknown() {
            act.left_at.clone_from(&row.left_at);
        }
    }
    acts
}

// ---------------------------------------------------------------------------
// The files
// ---------------------------------------------------------------------------

/// What the files say of a session's origin, as V0054 keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileOrigin {
    pub kind: LinkKind,
    pub harness: String,
    pub session_id: String,
    pub left_at: LeftAt,
    pub proof: LinkProof,
}

/// The V0054 columns of one capture.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OriginFacts {
    pub origin: Option<FileOrigin>,
    pub first_message_key: Option<String>,
    /// The first line of the transcript that is this session's own and no copy
    /// (counted from 1); [`LOOKED`] when it was looked for and nothing is.
    pub own_from_line: Option<i64>,
}

fn text<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).map(str::trim)
}

/// The message a transcript row is, the same in every copy of it.
///
/// Claude Code: its `uuid`, or the one it was copied from. omp, as captured: the
/// eight characters of the row's id TOGETHER with its time, because in two
/// sessions that have nothing to do with each other eight can be equal by
/// chance; the rest of the captured `uuid` is the session's own.
pub fn message_key(harness: &str, v: &Value) -> Option<String> {
    let uuid = v
        .get("forkedFrom")
        .and_then(|f| text(f, "messageUuid"))
        .or_else(|| text(v, "uuid"))
        .filter(|u| is_plain_token(u))?;
    if harness != "omp" {
        return Some(uuid.to_string());
    }
    let id = uuid.get(..8)?;
    let time = text(v, "timestamp").filter(|t| !t.is_empty() && *t != "unknown")?;
    Some(format!("{id}@{time}"))
}

/// A row that is a message of the conversation itself.
pub(super) fn is_message(v: &Value) -> bool {
    let side = v.get("isSidechain").and_then(Value::as_bool) == Some(true);
    let role = v.get("message").and_then(|m| text(m, "role"));
    !side && matches!(role, Some("user" | "assistant"))
}

/// What Claude Code writes in the person's place when he stops an answer.
const STOPPED: &str = "[Request interrupted by user";

/// A message the person wrote.
pub(super) fn is_person(v: &Value) -> bool {
    if v.get("message").and_then(|m| text(m, "role")) != Some("user") {
        return false;
    }
    let source = text(v, "promptSource");
    let meta = v.get("isMeta").and_then(Value::as_bool) == Some(true)
        || v.get("isCompactSummary").and_then(Value::as_bool) == Some(true);
    user_message_text(v).is_some_and(|t| {
        let stopped = source != Some("typed") && t.trim_start().starts_with(STOPPED);
        !stopped && classify_user_text(&t, meta, source) == UserTextClass::Real
    })
}

fn is_compaction(v: &Value) -> bool {
    v.get("isCompactSummary").and_then(Value::as_bool) == Some(true)
        || text(v, "subtype") == Some("compact_boundary")
}

/// What omp wrote in the first row of a file about where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OmpOrigin {
    pub kind: LinkKind,
    pub session_id: String,
    /// The eight characters of the row where the two part.
    pub at_id: Option<String>,
}

/// The origin in an omp `session` header row. `parentSession` is the id or the
/// path of the file; which it is does not matter, and the file need not exist.
/// A helper (`task`) and a trigger kb does not know are no link.
///
/// The twin of `cap_origin` in `kb-capture-omp.sh`; the shared fixture
/// `tests/fixtures/session_link_cases.json` pins both.
pub fn omp_origin(header: &Value) -> Option<OmpOrigin> {
    let own = text(header, "id").unwrap_or("");
    let goes_on = header
        .get("continuationOf")
        .is_some_and(|c| !matches!(c, Value::Null | Value::Bool(false)));
    let kind = match text(header, "forkTrigger") {
        _ if goes_on => LinkKind::Continued,
        Some("fork" | "rewind" | "edit" | "retry") => LinkKind::Way,
        Some("btw" | "tan") => LinkKind::Question,
        _ => return None,
    };
    // A file that omp goes on in keeps `forkTrigger`, `branchOf` and `forkedAt` of
    // the file before it: they are about that one.
    let names = if goes_on {
        ["continuationOf", "parentSession"]
    } else {
        ["branchOf", "parentSession"]
    };
    let session_id = names
        .map(|key| text(header, key))
        .into_iter()
        .flatten()
        .find_map(session_of)
        .filter(|id| id != own)?;
    let at_id = text(header, "forkedAt")
        .filter(|a| !goes_on && a.len() == 8 && a.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_string);
    Some(OmpOrigin {
        kind,
        session_id,
        at_id,
    })
}

/// The session a reference names: an id, or the path of a session file, whose
/// name ends in `_<id>.jsonl`.
fn session_of(reference: &str) -> Option<String> {
    let name = reference.rsplit('/').next().unwrap_or(reference);
    let stem = name.strip_suffix(".jsonl");
    let id = match stem {
        Some(stem) => stem.rsplit('_').next().unwrap_or(stem),
        None if name == reference => name,
        None => return None,
    };
    is_plain_token(id).then(|| id.to_string())
}

/// Reads the origin of a session from its transcript, line by line, inside the
/// one pass a capture is parsed in.
#[derive(Debug, Default)]
pub struct OriginScan {
    line: i64,
    omp: bool,
    own_id: Option<String>,
    first_key: Option<String>,
    /// The copy begins in the middle: how many messages of the person came
    /// before it is not in this file.
    from_middle: bool,
    persons: u32,
    /// `forkedFrom`: the session, the key and the number of the last copied row.
    copied: Option<(String, Option<String>, u32)>,
    copied_to_line: i64,
    /// `requestSessionId` of the last answer that names another session.
    answered_in: Option<String>,
    /// What the capture script read in omp's header.
    header: Option<(LinkKind, String, Option<String>)>,
    at_header: Option<(u32, i64)>,
}

impl OriginScan {
    /// The next line. A line that is no JSON counts too: call [`Self::skip`].
    pub fn feed(&mut self, v: &Value) {
        self.line += 1;
        if self.own_id.is_none() {
            self.own_id = text(v, "sessionId")
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
        if text(v, "type") == Some("adapter-meta") {
            self.omp |= text(v, "harness") == Some("omp");
            self.read_header(v);
            return;
        }
        if self.first_key.is_none() && is_compaction(v) {
            self.from_middle = true;
        }
        if !is_message(v) {
            return;
        }
        let key = message_key(if self.omp { "omp" } else { "claude" }, v);
        if self.first_key.is_none() {
            // A conversation begins with the person.
            self.from_middle |= v.get("message").and_then(|m| text(m, "role")) != Some("user");
            self.first_key.clone_from(&key);
        }
        // What was left behind in the copy is no number of the conversation.
        if is_person(v) && v.get("leftBehind").is_none() {
            self.persons += 1;
        }
        if let Some(of) = v.get("forkedFrom").and_then(|f| text(f, "sessionId")) {
            if is_plain_token(of) {
                self.copied = Some((of.to_string(), key.clone(), self.persons));
                self.copied_to_line = self.line;
            }
        }
        let asked = text(v, "requestSessionId")
            .or_else(|| v.get("message").and_then(|m| text(m, "requestSessionId")));
        if let Some(of) = asked.filter(|s| is_plain_token(s)) {
            if self.own_id.as_deref() != Some(of) {
                self.answered_in = Some(of.to_string());
            }
        }
        if let Some((_, _, Some(at))) = &self.header {
            if key.as_ref() == Some(at) {
                self.at_header = Some((self.persons, self.line));
            }
        }
    }

    pub fn skip(&mut self) {
        self.line += 1;
    }

    fn read_header(&mut self, v: &Value) {
        if self.header.is_some() {
            return;
        }
        let kind = text(v, "originKind").and_then(LinkKind::parse);
        let of = text(v, "originSessionId").filter(|s| is_plain_token(s));
        if let (Some(kind), Some(of)) = (kind, of) {
            let at = text(v, "originAt").filter(|a| a.len() <= 128);
            self.header = Some((kind, of.to_string(), at.map(str::to_string)));
        }
    }

    pub fn finish(self) -> OriginFacts {
        let own = self.own_id.as_deref();
        let counted = |n: u32| (!self.from_middle && n > 0).then_some(n);
        let mut own_from = None;
        let origin = if let Some((kind, of, at)) = self.header {
            let n = self.at_header.and_then(|(n, _)| counted(n));
            own_from = self.at_header.map(|(_, line)| line + 1);
            // omp can name a row that is no message; then the two are compared.
            let message_key = at.filter(|_| self.at_header.is_some());
            Some((kind, "omp", of, LeftAt { message_key, n }))
        } else if let Some((of, key, n)) = self.copied {
            own_from = Some(self.copied_to_line + 1);
            let at = LeftAt {
                n: counted(n).filter(|_| key.is_some()),
                message_key: key,
            };
            Some((LinkKind::Way, "claude", of, at))
        } else {
            // The answers name the session, not the message: what was copied
            // after the last answer carries no name.
            self.answered_in
                .map(|of| (LinkKind::Way, "claude", of, LeftAt::default()))
        };
        let origin = origin.filter(|(_, _, of, _)| Some(of.as_str()) != own);
        OriginFacts {
            own_from_line: own_from.filter(|_| origin.is_some()),
            origin: origin.map(|(kind, harness, session_id, left_at)| FileOrigin {
                kind,
                harness: harness.to_string(),
                session_id,
                left_at,
                proof: LinkProof::ToolPointer,
            }),
            first_message_key: self.first_key,
        }
    }
}

/// One message of a transcript, as [`compare`] needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub key: String,
    /// The row's own time text; both tools write one format, in UTC.
    pub at: String,
    pub person: bool,
    /// The conversation went back to before it.
    pub left_behind: bool,
    /// Its line in the transcript, from 1.
    pub line: i64,
}

/// The messages of a transcript.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Messages {
    pub list: Vec<Message>,
    /// The file does not begin at the beginning of the conversation.
    pub from_middle: bool,
}

/// Every message of a transcript in file order, with what [`compare`] needs.
pub fn messages_of(harness: &str, jsonl: &str) -> Messages {
    let left = left_behind_lines(jsonl);
    let mut out = Messages::default();
    for (i, line) in jsonl.lines().enumerate() {
        let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if out.list.is_empty() && is_compaction(&v) {
            out.from_middle = true;
        }
        if !is_message(&v) {
            continue;
        }
        let Some(key) = message_key(harness, &v) else {
            continue;
        };
        if out.list.is_empty() {
            out.from_middle |= v.get("message").and_then(|m| text(m, "role")) != Some("user");
        }
        out.list.push(Message {
            key,
            at: text(&v, "timestamp").unwrap_or("").to_string(),
            person: is_person(&v),
            left_behind: u32::try_from(i).is_ok_and(|i| left.contains(&i)),
            line: i as i64 + 1,
        });
    }
    out
}

/// Which of the two given to [`compare`] came from the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Younger {
    First,
    Second,
}

/// What two transcripts with common messages are to each other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shared {
    /// The one that came from the other; meaningless when `kind` is `Same`.
    pub younger: Younger,
    pub kind: LinkKind,
    pub left_at: LeftAt,
    /// The younger one's first line of its own.
    pub own_from_line: i64,
}

/// The messages two transcripts have in common, or `None` when they have none.
///
/// The one whose copy begins inside the other is the younger; else the one whose
/// first message of its own came later. When that does not decide it, both only
/// begin the same. If the person wrote nothing more in the older one, the
/// younger one goes on from it.
pub fn compare(first: &Messages, second: &Messages) -> Option<Shared> {
    compared(first, second, false)
}

/// The same for two that are known to be parent and copy. The parent that was
/// written on in after the copy was has the later message of its own, so the
/// times say nothing of the two then.
pub fn compare_with_parent(parent: &Messages, copy: &Messages) -> Option<Shared> {
    compared(parent, copy, true)
}

fn compared(first: &Messages, second: &Messages, known: bool) -> Option<Shared> {
    let place = |m: &Messages| -> HashMap<String, usize> {
        let keys = m.list.iter().enumerate();
        keys.map(|(i, m)| (m.key.clone(), i)).collect()
    };
    let (in_first, in_second) = (place(first), place(second));
    let last = |m: &Messages, other: &HashMap<String, usize>| {
        m.list.iter().rposition(|m| other.contains_key(&m.key))
    };
    let last_first = last(first, &in_second)?;
    let last_second = last(second, &in_first)?;
    let own = |m: &Messages, other: &HashMap<String, usize>| {
        let own = m.list.iter().filter(|m| !other.contains_key(&m.key));
        own.map(|m| m.at.clone()).filter(|at| !at.is_empty()).min()
    };
    let begins_inside = |m: &Messages, other: &HashMap<String, usize>| {
        m.list
            .first()
            .and_then(|m| other.get(&m.key))
            .is_some_and(|&i| i > 0)
    };
    let younger = match (
        begins_inside(first, &in_second),
        begins_inside(second, &in_first),
    ) {
        (true, false) => Some(Younger::First),
        (false, true) => Some(Younger::Second),
        _ => match (own(first, &in_second), own(second, &in_first)) {
            (Some(a), Some(b)) if known && a != b => Some(Younger::Second),
            (Some(_), None) if known => Some(Younger::Second),
            (Some(a), Some(b)) if a > b => Some(Younger::First),
            (Some(a), Some(b)) if a < b => Some(Younger::Second),
            (Some(_), None) => Some(Younger::First),
            (None, Some(_)) => Some(Younger::Second),
            _ => None,
        },
    };
    let ((older, older_last), (young, young_last)) = match younger {
        Some(Younger::First) => ((second, last_second), (first, last_first)),
        _ => ((first, last_first), (second, last_second)),
    };
    let went_on = older.list[older_last + 1..].iter().any(|m| m.person);
    let kind = match (younger, went_on) {
        (None, _) => LinkKind::Same,
        (Some(_), true) => LinkKind::Way,
        (Some(_), false) => LinkKind::Continued,
    };
    // A message the older one left behind has no number, unless the copy has it:
    // then it was left only after the two parted.
    let copy: BTreeSet<&str> = young.list.iter().map(|m| m.key.as_str()).collect();
    let n = older.list[..=older_last]
        .iter()
        .filter(|m| m.person && (!m.left_behind || copy.contains(m.key.as_str())))
        .count();
    Some(Shared {
        younger: younger.unwrap_or(Younger::Second),
        kind,
        left_at: LeftAt {
            message_key: Some(young.list[young_last].key.clone()),
            n: u32::try_from(n)
                .ok()
                .filter(|n| *n > 0 && !older.from_middle),
        },
        own_from_line: young.list[young_last].line + 1,
    })
}

/// The session a transcript says it goes on in: the last `continued-in` row that
/// Claude Code left in the OLD file.
pub fn continued_in_of<S: AsRef<str>>(lines: impl Iterator<Item = S>) -> Option<String> {
    let mut found = None;
    for line in lines {
        let line = line.as_ref();
        if !line.contains("continuedInSessionId") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if text(&v, "type") == Some("continued-in") {
            let to = text(&v, "continuedInSessionId").filter(|s| is_plain_token(s));
            found = to.map(str::to_string).or(found);
        }
    }
    found
}

// ---------------------------------------------------------------------------
// The reader
// ---------------------------------------------------------------------------

/// One capture's row, as the reader needs it. Several rows of one session are
/// folded by [`fold_rows`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkRow {
    pub session_id: String,
    pub harness: String,
    pub title: Option<String>,
    pub first_user_prompt: Option<String>,
    pub started_at: i64,
    /// `(harness, session id)` of the `[kb-handoff ...]` line.
    pub marker: Option<(String, String)>,
    pub facts: OriginFacts,
    pub segment_of: Option<String>,
    pub segment_idx: Option<i64>,
}

/// One row for each session. `rows` has the newest capture of a session first;
/// a fact that only an older one has is kept, so a later capture never erases
/// it.
pub fn fold_rows(rows: Vec<LinkRow>) -> BTreeMap<String, LinkRow> {
    let mut out: BTreeMap<String, LinkRow> = BTreeMap::new();
    for row in rows {
        let Some(have) = out.get_mut(&row.session_id) else {
            out.insert(row.session_id.clone(), row);
            continue;
        };
        let facts = &mut have.facts;
        if let Some(older) = row.facts.origin {
            match &mut facts.origin {
                None => {
                    facts.origin = Some(older);
                    facts.own_from_line = row.facts.own_from_line.or(facts.own_from_line);
                }
                Some(own) => {
                    if own.session_id == older.session_id && own.left_at.is_unknown() {
                        own.left_at = older.left_at;
                    }
                }
            }
        }
        facts.own_from_line = facts.own_from_line.or(row.facts.own_from_line);
        if facts.first_message_key.is_none() {
            facts.first_message_key = row.facts.first_message_key;
        }
        have.marker = have.marker.take().or(row.marker);
    }
    out
}

/// One link, resolved. `child` is absent while no session has begun in `term`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub child_harness: String,
    pub child: Option<String>,
    pub term: Option<String>,
    pub from_harness: String,
    pub from: String,
    pub kind: LinkKind,
    pub left_at: LeftAt,
    pub by: LinkBy,
    pub at: Option<i64>,
    pub state: LinkState,
    pub proof: LinkProof,
}

/// Every link kb knows, each session with at most one origin.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Links {
    /// By the child's session id.
    origins: BTreeMap<String, Link>,
    /// A session's children, by its id.
    children: BTreeMap<String, Vec<String>>,
    /// Asked for, and no session yet.
    pending: Vec<Link>,
}

impl Links {
    pub fn origin(&self, session: &str) -> Option<&Link> {
        self.origins.get(session)
    }

    /// What came from this session: first those that began, the oldest first,
    /// then those that are still to begin.
    pub fn ways(&self, session: &str) -> Vec<&Link> {
        let kids = self.children.get(session).into_iter().flatten();
        let mut out: Vec<&Link> = kids.filter_map(|c| self.origins.get(c)).collect();
        out.sort_by_key(|l| (l.at.is_none(), l.at));
        out.extend(self.pending.iter().filter(|l| l.from == session));
        out
    }

    /// The link of a terminal in which no session has begun yet.
    pub fn pending_in(&self, term: &str) -> Option<&Link> {
        self.pending
            .iter()
            .rev()
            .find(|l| l.term.as_deref() == Some(term))
    }

    pub fn origins(&self) -> impl Iterator<Item = (&String, &Link)> {
        self.origins.iter()
    }

    /// The session itself and every one that is the same conversation: the first
    /// one of them first. Side questions and sessions that were only started
    /// from one of them are not in it.
    pub fn family(&self, session: &str) -> Vec<String> {
        self.joined(session, LinkKind::is_family)
    }

    /// The session and every one that can hold messages of it, copied: the first
    /// one of them first, and none before the one it came from. A long session is
    /// in it by its first part.
    pub fn copies(&self, session: &str) -> Vec<String> {
        self.joined(session, LinkKind::copies)
    }

    fn joined(&self, session: &str, by: fn(LinkKind) -> bool) -> Vec<String> {
        let mut first = session;
        while let Some(link) = self.origins.get(first).filter(|l| by(l.kind)) {
            first = &link.from;
        }
        let mut out = vec![first.to_string()];
        let mut i = 0;
        while i < out.len() {
            for child in self.children.get(&out[i]).into_iter().flatten() {
                if self.origins.get(child).is_some_and(|l| by(l.kind)) {
                    out.push(child.clone());
                }
            }
            i += 1;
        }
        out
    }
}

fn file_link(row: &LinkRow) -> Option<Link> {
    let link = |from_harness: String, from: String, kind, left_at, proof, by| Link {
        child_harness: row.harness.clone(),
        child: Some(row.session_id.clone()),
        term: None,
        from_harness,
        from,
        kind,
        left_at,
        by,
        at: Some(row.started_at),
        state: LinkState::Opened,
        proof,
    };
    // Every part of a long session carries what its first one says.
    if let Some(of) = &row.segment_of {
        let before = match row.segment_idx {
            Some(k) if k > 2 => format!("{of}-p{:02}", k - 1),
            _ => of.clone(),
        };
        return Some(link(
            row.harness.clone(),
            before,
            LinkKind::Part,
            LeftAt::default(),
            LinkProof::Parts,
            LinkBy::Tool,
        ));
    }
    if let Some(o) = &row.facts.origin {
        return Some(link(
            o.harness.clone(),
            o.session_id.clone(),
            o.kind,
            o.left_at.clone(),
            o.proof,
            LinkBy::Tool,
        ));
    }
    // A copy has this line of its parent's, so it counts last.
    let (harness, from) = row.marker.clone()?;
    Some(link(
        harness,
        from,
        LinkKind::Handover,
        LeftAt::default(),
        LinkProof::Marker,
        LinkBy::Unknown,
    ))
}

/// The links of the acts in `ledger` (folded here) and of the sessions in
/// `rows` ([`fold_rows`]).
pub fn resolve(ledger: &[LedgerRow], rows: &BTreeMap<String, LinkRow>) -> Links {
    let mut found: BTreeMap<String, Link> = BTreeMap::new();
    for row in rows.values() {
        if let Some(link) = file_link(row) {
            found.insert(row.session_id.clone(), link);
        }
    }
    let mut out = Links::default();
    let mut acted: BTreeSet<String> = BTreeSet::new();
    let acts = fold_ledger(ledger);
    // What somebody did goes before what a tool said of itself.
    let (told, done): (Vec<_>, Vec<_>) = acts.into_iter().partition(|a| a.by == LinkBy::Tool);
    for act in done.into_iter().chain(told) {
        let link = Link {
            child_harness: act.child.harness,
            child: act.child.session_id,
            term: act.child.term,
            from_harness: act.from.harness,
            from: act.from.session_id,
            kind: act.kind,
            left_at: act.left_at,
            by: act.by,
            at: Some(act.at),
            state: act.state,
            proof: act.proof,
        };
        let Some(child) = link.child.clone() else {
            if link.state == LinkState::Planned && link.term.is_some() {
                out.pending.push(link);
            }
            continue;
        };
        // One that did not open is shown only when a file proves that it did; one
        // that was planned, when it is saved. What it was, only the act knows: a
        // side question that got no answer is still no other way.
        let shown = match link.state {
            LinkState::Opened => true,
            LinkState::Planned => rows.contains_key(&child),
            LinkState::Failed => found.get(&child).is_some_and(|f| f.from == link.from),
        };
        if !shown {
            // Its terminal knows where it is from before the session begins. One
            // that goes back has not done so yet.
            let begins = link.state == LinkState::Planned && link.kind != LinkKind::Back;
            if begins && link.term.is_some() {
                out.pending.push(link);
            }
            continue;
        }
        if !acted.insert(child.clone()) {
            continue;
        }
        let mut link = Link {
            state: LinkState::Opened,
            ..link
        };
        let file = found.get(&child).filter(|f| f.from == link.from);
        if let Some(file) = file.filter(|_| link.left_at.is_unknown()) {
            link.left_at.clone_from(&file.left_at);
            // The files count the messages that stayed; going back names the
            // first one that did not.
            if link.kind == LinkKind::Back {
                link.left_at.n = link.left_at.n.map(|n| n + 1);
            }
        }
        found.insert(child, link);
    }
    // No session comes from itself, by any way round. The better known link
    // stays.
    let mut order: Vec<(String, Link)> = found.into_iter().collect();
    order.sort_by(|(a, x), (b, y)| y.proof.cmp(&x.proof).then_with(|| a.cmp(b)));
    for (child, link) in order {
        let mut up = Some(link.from.as_str());
        let mut circle = false;
        while let Some(at) = up {
            if at == child {
                circle = true;
                break;
            }
            up = out.origins.get(at).map(|l| l.from.as_str());
        }
        if circle {
            continue;
        }
        let kids = out.children.entry(link.from.clone()).or_default();
        kids.push(child.clone());
        out.origins.insert(child, link);
    }
    out
}

#[cfg(test)]
#[path = "links_tests.rs"]
mod tests;
