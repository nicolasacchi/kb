//! OMPTAIL - omp's on-disk session JSONL, translated into the Claude-shaped
//! JSONL the session-view engine reads, for the terminal tier's live
//! Conversation tail.
//!
//! A capture does this translation in jq (`TRANSLATE` in
//! `plugins/kb-memory/hooks/kb-capture-omp.sh`) over the whole file at once.
//! The tail only has the bytes appended since its last read, so
//! [`OmpTailTranslator`] is the same mapping as a small state machine: every
//! line it emits is the line the jq program emits for the same entry (same
//! keys in the same construction order, same caps). A parity test in kb-cli
//! (`cli_offline/omp_tail_parity.rs`) runs both over the same fixtures. What
//! the tail never emits: the capture's `adapter-meta` first line (and its
//! `aiTitle`) and the trailing `session_exit` marker.
//!
//! **Stable ids (U1).** A line translated from a `message` or `compaction`
//! entry carries `uuid` = the entry id followed by the session id minus its
//! first group, when the entry id is 8 lowercase hex digits and the session
//! id is a lowercase dashed UUID. The capture writes the same value, so a
//! tail turn and a captured turn get the same `t-` id. A recall attachment
//! keeps the `uuid` it always had (the entry id).
//!
//! **The live branch.** omp's file is an append-only tree (`id`/`parentId`)
//! and only the branch ending at the leaf is the conversation.
//!
//! * The first chunk a fresh translator sees is resolved the way the capture
//!   resolves a whole file: a backward walk from the leaf over the entries of
//!   the chunk, cut after the last `reset_boundary` (`/clear`). The window
//!   may start mid-file; the walk stops where the window does.
//!   What stands beside that branch was left behind when the conversation went
//!   back (WAYS-LEFT). It keeps its place, and each of its lines names the row
//!   where it parted (`leftBehind`), exactly as in the capture.
//! * Every later entry must name the current leaf as its `parentId`. One that
//!   does not (a rewind, a fork point, a re-answered question) ends the
//!   chunk with `reset: true`, and so does a `/clear` boundary once lines
//!   were emitted: the caller drops what it built and feeds a fresh window.
//! * An entry that carries an `activeLeafId` other than its own id is omp's
//!   late off-branch record (`model_usage`): it never joins the branch and
//!   never moves the leaf, so it is skipped rather than read as a switch.
//!   The jq program ignores that field; the two agree as soon as the next
//!   on-branch entry is appended.
//!
//! **State is small and windowed.** The tool intents and the response ids
//! seen so far are bounded FIFOs. An intent or a model set before the window
//! is simply unknown (no `[intent]` prefix, the `omp` fallback model), and
//! the model is the last `model_change` seen so far, not the last of the
//! file. The intent map holds raw text until its result line is emitted; the
//! caller scrubs every emitted line.
//!
//! Pure: no I/O, no clock, and no panic on any input (an unparsable line is
//! skipped).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::LazyLock;

use chrono::{DateTime, SecondsFormat, Utc};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Number, Value};

/// Characters of tool-result text kept (before the intent prefix).
const RESULT_CHARS: usize = 16_384;
/// Characters of a tool intent kept.
const INTENT_CHARS: usize = 500;
/// Characters of a compaction line kept.
const COMPACTION_CHARS: usize = 4000;
/// Characters of an ask question, header, label or description kept.
const ASK_TEXT_CHARS: usize = 300;
/// Characters of one ask answer kept.
const ASK_ANSWER_CHARS: usize = 2000;
/// Questions kept per ask call or result.
const ASK_QUESTIONS: usize = 8;
/// Options kept per ask question.
const ASK_OPTIONS: usize = 12;
/// Characters of an ask form scanned for legends.
const LEGEND_SCAN_CHARS: usize = 200_000;
/// Characters of an edit diff kept.
const DIFF_CHARS: usize = 16_384;
/// Todo tasks kept per result.
const TODO_TASKS: usize = 100;
/// Characters of a todo phase name or task text kept.
const TODO_TEXT_CHARS: usize = 200;
/// Characters of a todo status kept.
const TODO_STATUS_CHARS: usize = 32;
/// Characters of the title of another session kept.
const PEER_NAME_CHARS: usize = 300;
/// Tool intents remembered (oldest forgotten first).
const INTENTS_CAP: usize = 4096;
/// Response ids remembered (oldest forgotten first).
const RESPONSES_CAP: usize = 16_384;
/// A longer provider id is not one.
const PROVIDER_CHARS: usize = 40;
/// The model of a line when no `model_change` was seen.
const FALLBACK_MODEL: &str = "omp";

const MIME_KEYS: [&str; 3] = ["mimeType", "mime_type", "media_type"];
const DATA_KEYS: [&str; 3] = ["data", "image_url", "url"];
const ENTITIES: [(&str, &str); 5] = [
    ("&lt;", "<"),
    ("&gt;", ">"),
    ("&quot;", "\""),
    ("&#39;", "'"),
    ("&amp;", "&"),
];
const COST_KEYS: [(&str, &str); 5] = [
    ("input", "input"),
    ("output", "output"),
    ("cache_read", "cacheRead"),
    ("cache_write", "cacheWrite"),
    ("total", "total"),
];
const CONTEXT_KEYS: [(&str, &str); 4] = [
    ("prompt_tokens", "promptTokens"),
    ("non_message_tokens", "nonMessageTokens"),
    ("tool_schema_tokens", "toolSchemaTokens"),
    ("compaction_epoch", "compactionEpoch"),
];

/// What one [`OmpTailTranslator::push`] produced.
#[derive(Default)]
pub struct OmpTailChunk {
    /// Zero or more Claude-shaped JSONL lines, each newline-terminated.
    pub lines: String,
    /// The appended entries do not extend the branch translated so far. The
    /// caller must drop its incremental state and push a fresh window; the
    /// translator has already forgotten the old branch.
    pub reset: bool,
}

/// WAYS-LEFT: a go-back that omp has not written down. omp moves its leaf in
/// memory and writes nothing until the next message, so only its own process
/// can say it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WentBack {
    /// The entry the conversation stands at now; `None`: before the first.
    pub leaf: Option<String>,
    /// The newest entry of the file at that moment. Once the file holds a newer
    /// one, that one says where the conversation stands.
    pub last: String,
}

/// The incremental omp-to-Claude line translator of one session.
pub struct OmpTailTranslator {
    sid: String,
    cwd: String,
    /// The session id minus its first group, when it is a dashed UUID (U1).
    uuid_tail: Option<String>,
    /// False until a chunk holding at least one entry was pushed.
    started: bool,
    /// The id of the newest entry on the live branch.
    leaf: Option<String>,
    /// The model of the last `model_change` seen.
    model: Option<Value>,
    intents: HashMap<String, String>,
    intent_order: VecDeque<String>,
    responses: HashSet<String>,
    response_order: VecDeque<String>,
    /// omp's own start time (epoch milliseconds) of the newest answer.
    last_answer_ms: Option<i64>,
    /// A line was emitted since the last fresh start.
    emitted: bool,
    /// The go-back the file does not tell yet. Survives a fresh start.
    went_back: Option<WentBack>,
}

/// The four fields that place an entry in the tree.
#[derive(Deserialize)]
struct Head {
    #[serde(rename = "type", default)]
    kind: Value,
    #[serde(default)]
    id: Value,
    #[serde(rename = "parentId", default)]
    parent_id: Value,
    #[serde(rename = "activeLeafId", default, deserialize_with = "present")]
    active_leaf: Option<Value>,
}

/// A present value, `null` included (an absent key stays `None`).
fn present<'de, D>(d: D) -> Result<Option<Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Value::deserialize(d).map(Some)
}

/// One tree entry of a chunk: its place in the tree and its source line.
struct Ent<'a> {
    line: &'a str,
    /// The first row of the file, which names the session. It is no entry of
    /// the tree; it says that a window starts at the top.
    header: bool,
    kind: String,
    id: String,
    parent: Option<String>,
    /// `activeLeafId` when the entry carries one (`Some(None)` for `null`).
    active: Option<Option<String>>,
}

impl<'a> Ent<'a> {
    /// `None` for anything that is not a tree entry: an unparsable line, the
    /// title slot, the session header, an entry without a string id.
    fn parse(line: &'a str) -> Option<Self> {
        let line = line.trim();
        if !line.starts_with('{') {
            return None;
        }
        let head: Head = serde_json::from_str(line).ok()?;
        let kind = head.kind.as_str().unwrap_or("");
        if kind == "title" {
            return None;
        }
        let id = head.id.as_str()?.to_string();
        let parent = head.parent_id.as_str().map(str::to_string);
        let active = head.active_leaf.map(|v| v.as_str().map(str::to_string));
        Some(Self {
            line,
            header: kind == "session",
            kind: kind.to_string(),
            id,
            parent,
            active,
        })
    }

    /// The entry names another entry as the leaf: it is off the live branch.
    fn off_branch(&self) -> bool {
        match &self.active {
            None => false,
            Some(leaf) => leaf.as_deref() != Some(self.id.as_str()),
        }
    }
}

/// omp's `resolveSessionLeafId` over the entries of one window.
fn resolve_leaf(ents: &[Ent<'_>], last: &Ent<'_>) -> Option<String> {
    match &last.active {
        None => Some(last.id.clone()),
        Some(None) => None,
        Some(Some(leaf)) => {
            if ents.iter().any(|e| e.id == *leaf) {
                return Some(leaf.clone());
            }
            let own = ents.iter().rev().find(|e| !e.off_branch());
            own.map(|e| e.id.clone())
        }
    }
}

/// The capture's leaf chain, as indices into `ents` in file order: a backward
/// walk from the leaf (the first backward match of an id wins).
fn leaf_chain(ents: &[Ent<'_>], leaf: Option<&str>) -> Vec<usize> {
    let Some(leaf) = leaf else {
        return Vec::new();
    };
    let Some(start) = ents.iter().rposition(|e| e.id == leaf) else {
        return Vec::new();
    };
    let head = ents.get(..=start).unwrap_or(ents);
    let mut cur = Some(leaf);
    let mut chain = Vec::new();
    for (i, e) in head.iter().enumerate().rev() {
        let Some(want) = cur else {
            break;
        };
        if e.id == want {
            chain.push(i);
            cur = e.parent.as_deref();
        }
    }
    chain.reverse();
    chain
}

/// WAYS-LEFT: the entries beside the live branch, each with the id its branch
/// parted from, as the capture marks them (`lmark` in its program). `live` is
/// the live branch after the last `/clear`, `from` the first entry to look at.
fn left_beside(ents: &[Ent<'_>], live: &[usize], from: usize) -> Vec<(usize, Option<String>)> {
    let mut left = Vec::new();
    let mut live = live.iter().copied().peekable();
    let mut prev: Option<&str> = None;
    let mut after: Option<String> = None;
    for (i, e) in ents.iter().enumerate().skip(from) {
        if live.next_if_eq(&i).is_some() {
            prev = None;
            after = None;
            continue;
        }
        // A late record that names another entry as the leaf is on no branch.
        if matches!(&e.active, Some(Some(leaf)) if *leaf != e.id) {
            continue;
        }
        if prev.is_none() || e.parent.as_deref() != prev {
            after.clone_from(&e.parent);
        }
        prev = Some(&e.id);
        left.push((i, after.clone()));
    }
    left
}

impl OmpTailTranslator {
    /// A fresh translator for the session `session_id` running in `cwd` (both
    /// from the live row; the tail never reads the file's own header).
    pub fn new(session_id: &str, cwd: &str) -> Self {
        Self {
            sid: session_id.to_string(),
            cwd: cwd.to_string(),
            uuid_tail: uuid_tail(session_id),
            started: false,
            leaf: None,
            model: None,
            intents: HashMap::new(),
            intent_order: VecDeque::new(),
            responses: HashSet::new(),
            response_order: VecDeque::new(),
            last_answer_ms: None,
            emitted: false,
            went_back: None,
        }
    }

    /// The same, told of a go-back that is not in the file.
    pub fn told(mut self, went_back: Option<WentBack>) -> Self {
        self.went_back = went_back;
        self
    }

    /// When omp began the newest answer translated so far, in epoch
    /// milliseconds: the `timestamp` INSIDE the message. An extension sees the
    /// same number while the message is written, so it tells whether a text
    /// being written is in the transcript by now.
    pub fn last_answer_ms(&self) -> Option<i64> {
        self.last_answer_ms
    }

    /// Translate the complete lines of `raw_lines`, which follow whatever was
    /// pushed before. See the module docs for when `reset` is set.
    pub fn push(&mut self, raw_lines: &str) -> OmpTailChunk {
        let mut out = OmpTailChunk::default();
        if !self.started {
            self.first_chunk(raw_lines, &mut out.lines);
            return out;
        }
        let mut newest = None;
        for line in raw_lines.lines() {
            let Some(ent) = Ent::parse(line).filter(|e| !e.header) else {
                continue;
            };
            newest = Some(ent.id.clone());
            if ent.off_branch() {
                continue;
            }
            let extends = ent.parent.as_deref() == self.leaf.as_deref();
            let cleared = ent.kind == "reset_boundary" && self.emitted;
            if !extends || cleared {
                self.forget();
                out.reset = true;
                break;
            }
            self.apply(&ent, &mut out.lines);
            self.leaf = Some(ent.id);
        }
        // The entry a go-back was made after has only now reached the file.
        let told = self.went_back.as_ref();
        if !out.reset
            && told.is_some_and(|w| newest.as_ref() == Some(&w.last) && w.leaf != self.leaf)
        {
            self.forget();
            out.reset = true;
        }
        out
    }

    /// The first chunk of a fresh translator: resolve the live branch inside
    /// it and translate it, and what stands beside it with its mark.
    fn first_chunk(&mut self, raw: &str, out: &mut String) {
        let all: Vec<Ent<'_>> = raw.lines().filter_map(Ent::parse).collect();
        let (header, ents): (Vec<_>, Vec<_>) = all.into_iter().partition(|e| e.header);
        let Some(last) = ents.last() else {
            return;
        };
        self.started = true;
        self.leaf = resolve_leaf(&ents, last);
        // An entry that is nowhere in a whole file is none of this session.
        let here = |leaf: &String| header.is_empty() || ents.iter().any(|e| e.id == *leaf);
        let told = self.went_back.as_ref().filter(|w| w.last == last.id);
        let told = told.filter(|w| w.leaf.as_ref().is_none_or(here));
        if let Some(w) = told {
            self.leaf.clone_from(&w.leaf);
        }
        let told = told.is_some();
        let chain = leaf_chain(&ents, self.leaf.as_deref());
        let is_clear = |i: &usize| ents.get(*i).is_some_and(|e| e.kind == "reset_boundary");
        let clear = chain.iter().rposition(is_clear);
        let live = chain.get(clear.map_or(0, |p| p + 1)..).unwrap_or_default();
        // At the top of the file the branch must reach the first entry. If a
        // parent is missing there, nothing is known about what stands beside it.
        let root = chain.first().and_then(|i| ents.get(*i));
        let whole = root.map_or(told, |r| match (&r.parent, header.first()) {
            (Some(parent), Some(session)) => *parent == session.id,
            _ => true,
        });
        let from = clear.and_then(|p| chain.get(p)).map_or(0, |i| i + 1);
        let left = if whole {
            left_beside(&ents, live, from)
        } else {
            Vec::new()
        };

        let mut lines: Vec<(usize, String)> = Vec::new();
        for i in live {
            if let Some(ent) = ents.get(*i) {
                let mut text = String::new();
                self.apply(ent, &mut text);
                lines.push((*i, text));
            }
        }
        if !left.is_empty() {
            // The left entries have tool intents of their own, and an answer
            // that is on both sides is counted on the live one.
            let mut side = Self::new(&self.sid, &self.cwd);
            side.model.clone_from(&self.model);
            side.responses.clone_from(&self.responses);
            side.response_order.clone_from(&self.response_order);
            for (i, after) in left {
                if let Some(ent) = ents.get(i) {
                    lines.push((i, side.left_line(ent, after)));
                }
            }
            self.emitted |= side.emitted;
            lines.sort_by_key(|(i, _)| *i);
        }
        for (_, text) in lines {
            out.push_str(&text);
        }
    }

    /// The line of an entry that was left behind: as [`Self::apply`] writes it,
    /// with its mark. Only messages have one; what kb or omp noted beside them
    /// is of no use there.
    fn left_line(&mut self, ent: &Ent<'_>, after: Option<String>) -> String {
        let Ok(entry) = serde_json::from_str::<Value>(ent.line) else {
            return String::new();
        };
        let event = match ent.kind.as_str() {
            "message" => self.message(&entry, &ent.id),
            "compaction" => Some(self.compaction(&entry, &ent.id)),
            "custom" if entry["customType"] == "tool_execution_start" => {
                self.note_intent(entry.get("data"));
                None
            }
            _ => None,
        };
        let Some(mut event) = event else {
            return String::new();
        };
        let after = after.map(|id| self.line_uuid(&id).unwrap_or(id));
        put(&mut event, "leftBehind", one("after", Value::from(after)));
        self.emitted = true;
        format!("{}\n", Value::Object(event))
    }

    /// Forget everything the live part of the branch taught (a `/clear`).
    fn forget_live(&mut self) {
        self.model = None;
        self.intents.clear();
        self.intent_order.clear();
        self.responses.clear();
        self.response_order.clear();
    }

    /// Back to a fresh translator of the same session.
    fn forget(&mut self) {
        self.forget_live();
        self.last_answer_ms = None;
        self.started = false;
        self.leaf = None;
        self.emitted = false;
    }

    /// Fold one entry of the live branch into the state and the output.
    fn apply(&mut self, ent: &Ent<'_>, out: &mut String) {
        let kind = ent.kind.as_str();
        if kind == "reset_boundary" {
            self.forget_live();
            return;
        }
        if !matches!(
            kind,
            "message"
                | "compaction"
                | "custom"
                | "custom_message"
                | "model_change"
                | "branch_summary"
        ) {
            return;
        }
        let Ok(entry) = serde_json::from_str::<Value>(ent.line) else {
            return;
        };
        let event = match kind {
            "message" => self.message(&entry, &ent.id),
            "compaction" => Some(self.compaction(&entry, &ent.id)),
            "custom" => self.custom(&entry, &ent.id),
            "custom_message" => self.peer_message(&entry, &ent.id),
            "branch_summary" => self.branch_summary(&entry, &ent.id),
            _ => {
                self.model = field(&entry, "model").cloned();
                None
            }
        };
        if let Some(event) = event {
            out.push_str(&Value::Object(event).to_string());
            out.push('\n');
            self.emitted = true;
        }
    }

    /// The four leading keys of every emitted line.
    fn event(&self, timestamp: Value, kind: &str) -> Map<String, Value> {
        let mut ev = Map::new();
        put(&mut ev, "sessionId", Value::from(self.sid.as_str()));
        put(&mut ev, "timestamp", timestamp);
        put(&mut ev, "cwd", Value::from(self.cwd.as_str()));
        put(&mut ev, "type", Value::from(kind));
        ev
    }

    /// The U1 line id of the entry `id`, when both ids have the shape.
    fn line_uuid(&self, id: &str) -> Option<String> {
        with_tail(id, self.uuid_tail.as_deref()?)
    }

    fn model_value(&self) -> Value {
        match &self.model {
            Some(m) => m.clone(),
            None => Value::from(FALLBACK_MODEL),
        }
    }

    fn message(&mut self, entry: &Value, id: &str) -> Option<Map<String, Value>> {
        let m = entry.get("message").filter(|m| m.is_object())?;
        let ts = message_ts(entry, m);
        let mut ev = match m.get("role").and_then(Value::as_str)? {
            "user" => self.user(m, ts)?,
            "assistant" => self.assistant(m, id, ts),
            "toolResult" => self.tool_result(m, entry, ts),
            _ => return None,
        };
        if let Some(uuid) = self.line_uuid(id) {
            put(&mut ev, "uuid", Value::String(uuid));
        }
        Some(ev)
    }

    fn user(&self, m: &Value, ts: Value) -> Option<Map<String, Value>> {
        let content = m.get("content");
        let text = user_text(content);
        if text.is_empty() {
            return None;
        }
        let mut parts = vec![text_block(text)];
        image_blocks(content, &mut parts);
        let mut msg = Map::new();
        put(&mut msg, "role", Value::from("user"));
        put(&mut msg, "content", Value::Array(parts));
        let mut ev = self.event(ts, "user");
        put(&mut ev, "message", Value::Object(msg));
        Some(ev)
    }

    fn assistant(&mut self, m: &Value, id: &str, ts: Value) -> Map<String, Value> {
        if let Some(ms) = m.get("timestamp").and_then(Value::as_i64) {
            self.last_answer_ms = Some(ms);
        }
        let mut blocks = Vec::new();
        for part in each(m.get("content")) {
            if let Some(block) = assistant_block(part) {
                blocks.push(block);
            }
        }
        let model = match field(m, "model") {
            Some(model) => model.clone(),
            None => self.model_value(),
        };
        let mut msg = Map::new();
        put(&mut msg, "role", Value::from("assistant"));
        put(&mut msg, "model", model);
        put(&mut msg, "content", Value::Array(blocks));
        if let Some(usage) = field(m, "usage").filter(|u| u.is_object()) {
            let output = match field(usage, "output") {
                Some(n) => n.clone(),
                None => Value::from(0),
            };
            let mut u = Map::new();
            put(&mut u, "input_tokens", token_sum(usage));
            put(&mut u, "output_tokens", output);
            put(&mut msg, "usage", Value::Object(u));
        }
        if let Some(hu) = self.harness_usage(m, id) {
            put(&mut msg, "harness_usage", Value::Object(hu));
        }
        let mut ev = self.event(ts, "assistant");
        put(&mut ev, "message", Value::Object(msg));
        ev
    }

    /// True the first time `rid` is seen on the live branch.
    fn first_response(&mut self, rid: &str) -> bool {
        if self.responses.contains(rid) {
            return false;
        }
        self.responses.insert(rid.to_string());
        self.response_order.push_back(rid.to_string());
        while self.response_order.len() > RESPONSES_CAP {
            if let Some(old) = self.response_order.pop_front() {
                self.responses.remove(&old);
            }
        }
        true
    }

    /// `harness_usage` (omp-usage/1): once per response id, and only when the
    /// message carries one of the fields it reports.
    fn harness_usage(&mut self, m: &Value, id: &str) -> Option<Map<String, Value>> {
        let rid = field(m, "responseId").and_then(Value::as_str);
        let rid = rid.filter(|r| !r.is_empty());
        if let Some(r) = rid {
            if !self.first_response(r) {
                return None;
            }
        }
        let usage = field(m, "usage").filter(|u| u.is_object());
        let cost = usage.and_then(|u| field(u, "cost"));
        let cost = cost.filter(|c| c.is_object());
        let cache_read = usage.and_then(|u| hnum(field(u, "cacheRead")));
        let cache_write = usage.and_then(|u| hnum(field(u, "cacheWrite")));
        let context = field(m, "contextSnapshot");
        let wanted = cost.is_some()
            || field(m, "duration").is_some()
            || field(m, "responseId").is_some()
            || context.is_some()
            || positive(cache_read)
            || positive(cache_write);
        if !wanted {
            return None;
        }
        let response_id = match rid {
            Some(r) => r.to_string(),
            None => ["entry:", id].concat(),
        };
        let mut hu = Map::new();
        put(&mut hu, "schema", Value::from("omp-usage/1"));
        put(&mut hu, "response_id", Value::String(response_id));
        hopt(&mut hu, "input", usage.and_then(|u| u.get("input")));
        hopt(&mut hu, "output", usage.and_then(|u| u.get("output")));
        put(&mut hu, "cache_read", or_zero(cache_read));
        put(&mut hu, "cache_write", or_zero(cache_write));
        let mut c = Map::new();
        for (key, source) in COST_KEYS {
            hopt(&mut c, key, cost.and_then(|x| x.get(source)));
        }
        if !c.is_empty() {
            put(&mut hu, "cost", Value::Object(c));
        }
        hopt(&mut hu, "duration_ms", m.get("duration"));
        hopt(&mut hu, "ttft_ms", m.get("ttft"));
        hopt(&mut hu, "completed_at", m.get("completedAt"));
        if let Some(reason) = m.get("stopReason").and_then(Value::as_str) {
            put(&mut hu, "stop_reason", Value::from(reason));
        }
        if let Some(provider) = m.get("provider").and_then(Value::as_str) {
            if (1..=PROVIDER_CHARS).contains(&provider.chars().count()) {
                put(&mut hu, "provider", Value::from(provider));
            }
        }
        let mut ctx = Map::new();
        for (key, source) in CONTEXT_KEYS {
            hopt(&mut ctx, key, context.and_then(|x| x.get(source)));
        }
        if !ctx.is_empty() {
            put(&mut hu, "context", Value::Object(ctx));
        }
        Some(hu)
    }

    fn tool_result(&self, m: &Value, entry: &Value, ts: Value) -> Map<String, Value> {
        let content = m.get("content");
        let body = result_text(content);
        let body = cut(&body, RESULT_CHARS);
        let intent = match m.get("toolCallId") {
            Some(Value::String(k)) => self.intents.get(k.as_str()),
            Some(Value::Null | Value::Bool(false)) | None => self.intents.get(""),
            Some(_) => None,
        };
        let text = match intent {
            Some(intent) => ["[intent] ", intent.as_str(), "\n", body].concat(),
            None => body.to_string(),
        };
        let tool = field(m, "toolName").and_then(Value::as_str);
        let failed = m.get("isError") == Some(&Value::Bool(true));
        let details = field(m, "details").or_else(|| field(entry, "details"));
        let details = details.filter(|d| d.is_object());
        let typed = match tool {
            Some(t) if !failed => typed_result(t, details),
            _ => None,
        };
        let exit = match tool {
            Some(t) if t.eq_ignore_ascii_case("bash") => bash_exit(details),
            _ => None,
        };
        let call_id = match field(m, "toolCallId") {
            Some(v) => v.clone(),
            None => Value::from(""),
        };
        let is_error = match field(m, "isError") {
            Some(v) => v.clone(),
            None => Value::Bool(false),
        };
        let mut parts = vec![text_block(text)];
        image_blocks(content, &mut parts);
        let mut block = Map::new();
        put(&mut block, "type", Value::from("tool_result"));
        put(&mut block, "tool_use_id", call_id);
        put(&mut block, "is_error", is_error);
        put(&mut block, "content", Value::Array(parts));
        if let Some(code) = exit {
            put(&mut block, "harness_exit", code);
        }
        let blocks = vec![Value::Object(block)];
        let mut msg = Map::new();
        put(&mut msg, "role", Value::from("user"));
        put(&mut msg, "content", Value::Array(blocks));
        let mut ev = self.event(ts, "user");
        put(&mut ev, "message", Value::Object(msg));
        if let Some(typed) = typed {
            put(&mut ev, "toolUseResult", typed);
        }
        ev
    }

    fn compaction(&self, entry: &Value, id: &str) -> Map<String, Value> {
        let summary = field(entry, "summary");
        let headline = field(entry, "shortSummary").or(summary);
        let headline = headline.and_then(Value::as_str).unwrap_or("");
        let body = summary.and_then(Value::as_str).unwrap_or("");
        let details = entry.get("details");
        let reads = joined(details.and_then(|d| field(d, "readFiles")));
        let mods = joined(details.and_then(|d| field(d, "modifiedFiles")));
        let mut text = ["[compaction] ", headline].concat();
        if !body.is_empty() {
            text.push_str("\n\n");
            text.push_str(body);
        }
        if !reads.is_empty() {
            text.push_str("\n\nfiles read: ");
            text.push_str(&reads);
        }
        if !mods.is_empty() {
            text.push_str("\nfiles modified: ");
            text.push_str(&mods);
        }
        let blocks = vec![text_block(cut(&text, COMPACTION_CHARS).to_string())];
        let mut msg = Map::new();
        put(&mut msg, "role", Value::from("assistant"));
        put(&mut msg, "model", self.model_value());
        put(&mut msg, "content", Value::Array(blocks));
        let mut ev = self.event(entry_ts(entry), "assistant");
        put(&mut ev, "message", Value::Object(msg));
        if let Some(uuid) = self.line_uuid(id) {
            put(&mut ev, "uuid", Value::String(uuid));
        }
        ev
    }

    /// What omp wrote about a branch that was left, when its setting for that
    /// is on: the text of the place, not a message.
    fn branch_summary(&self, entry: &Value, id: &str) -> Option<Map<String, Value>> {
        let text = entry.get("summary").and_then(Value::as_str)?;
        let text = cut(text, COMPACTION_CHARS);
        if text.is_empty() {
            return None;
        }
        let mut ev = self.event(entry_ts(entry), "system");
        put(&mut ev, "subtype", Value::from("branch_summary"));
        put(&mut ev, "content", Value::from(text));
        if let Some(uuid) = self.line_uuid(id) {
            put(&mut ev, "uuid", Value::String(uuid));
        }
        Some(ev)
    }

    /// PEERMSG: what another session sent, as the attachment Claude Code writes
    /// for the same thing. Only that has a label for its sender: a helper of
    /// this session has none. Every other custom message is dropped.
    fn peer_message(&self, entry: &Value, id: &str) -> Option<Map<String, Value>> {
        if entry["customType"] != "irc:incoming" {
            return None;
        }
        let details = entry.get("details")?;
        let text_at = |key: &str| Some(str_field(details, key)).filter(|s| !s.is_empty());
        let name = cut(text_at("fromLabel")?, PEER_NAME_CHARS);
        let mut origin = Map::new();
        put(&mut origin, "kind", Value::from("peer"));
        put(&mut origin, "name", Value::from(name));
        put(&mut origin, "body", Value::from(text_at("message")?));
        let mut att = Map::new();
        put(&mut att, "type", Value::from("queued_command"));
        put(&mut att, "isMeta", Value::Bool(true));
        put(&mut att, "origin", Value::Object(origin));
        let mut ev = self.event(entry_ts(entry), "attachment");
        put(&mut ev, "attachment", Value::Object(att));
        if let Some(uuid) = self.line_uuid(id) {
            put(&mut ev, "uuid", Value::String(uuid));
        }
        Some(ev)
    }

    /// A `custom` entry: a tool intent to remember, or kb's own recall record
    /// rebuilt as the hook attachment the recall parser reads. Every other
    /// custom entry is dropped.
    fn custom(&mut self, entry: &Value, id: &str) -> Option<Map<String, Value>> {
        let kind = entry.get("customType").and_then(Value::as_str)?;
        let data = entry.get("data");
        if kind == "tool_execution_start" {
            self.note_intent(data);
            return None;
        }
        if !kind.ends_with("kb.recall") {
            return None;
        }
        let mut markers = String::new();
        for marker in each(data.and_then(|d| d.get("markers"))) {
            if !marker.is_object() {
                continue;
            }
            let kb = str_field(marker, "kb");
            let mid = str_field(marker, "id");
            let title = str_field(marker, "title").trim();
            if !markers.is_empty() {
                markers.push('\n');
            }
            if !title.is_empty() {
                let bullet = ["- ", title, "  [", kb, "]  (id ", mid, ")\n"];
                markers.push_str(&bullet.concat());
            }
            let tag = ["<!--kb-recall/1 kb=", kb, " id=", mid, "-->"];
            markers.push_str(&tag.concat());
        }
        if markers.is_empty() {
            return None;
        }
        let lead = "Relevant memories from kb (recall \u{2014} these persist across sessions):\n";
        let content = vec![Value::String([lead, markers.as_str()].concat())];
        let mut att = Map::new();
        put(&mut att, "type", Value::from("hook_additional_context"));
        put(&mut att, "content", Value::Array(content));
        put(&mut att, "hookName", Value::from("UserPromptSubmit"));
        put(&mut att, "toolUseID", Value::from("UserPromptSubmit"));
        put(&mut att, "hookEvent", Value::from("UserPromptSubmit"));
        let mut ev = self.event(entry_ts(entry), "attachment");
        put(&mut ev, "parentUuid", Value::Null);
        put(&mut ev, "isSidechain", Value::Bool(false));
        put(&mut ev, "uuid", Value::from(id));
        put(&mut ev, "attachment", Value::Object(att));
        Some(ev)
    }

    /// Remember `data.toolCallId -> data.intent` (the last one wins).
    fn note_intent(&mut self, data: Option<&Value>) {
        let key = match data.and_then(|d| d.get("toolCallId")) {
            Some(Value::String(k)) => k.as_str(),
            Some(Value::Null | Value::Bool(false)) | None => "",
            Some(_) => return,
        };
        let intent = data.and_then(|d| field(d, "intent"));
        let intent = intent.and_then(Value::as_str).unwrap_or("");
        if intent.is_empty() {
            self.intents.remove(key);
            return;
        }
        let intent = cut(intent, INTENT_CHARS).to_string();
        if self.intents.insert(key.to_string(), intent).is_none() {
            self.intent_order.push_back(key.to_string());
        }
        while self.intent_order.len() > INTENTS_CAP {
            if let Some(old) = self.intent_order.pop_front() {
                self.intents.remove(&old);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// jq helpers

/// jq's `//`: `v` unless it is `null` or `false`.
fn truthy(v: Option<&Value>) -> Option<&Value> {
    v.filter(|x| !matches!(x, Value::Null | Value::Bool(false)))
}

/// `v[key]` when it is neither absent, `null` nor `false`.
fn field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    truthy(v.get(key))
}

/// `v[key]` when it is a string, else the empty string.
fn str_field<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn put(m: &mut Map<String, Value>, key: &str, value: Value) {
    m.insert(key.to_string(), value);
}

/// `{key: value}`.
fn one(key: &str, value: Value) -> Value {
    let mut m = Map::new();
    put(&mut m, key, value);
    Value::Object(m)
}

fn text_block(text: String) -> Value {
    let mut m = Map::new();
    put(&mut m, "type", Value::from("text"));
    put(&mut m, "text", Value::String(text));
    Value::Object(m)
}

/// The first `n` characters of `s` (jq's `.[0:n]` counts code points).
fn cut(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => s.get(..i).unwrap_or(s),
        None => s,
    }
}

/// jq's `.[]?`: the elements of an array, the values of an object, else
/// nothing.
fn each(v: Option<&Value>) -> Vec<&Value> {
    match v {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(Value::Object(o)) => o.values().collect(),
        _ => Vec::new(),
    }
}

/// One element the way jq's `join` renders it: `null` is empty, a string is
/// itself, anything else is its JSON.
fn join_piece(v: &Value, out: &mut String) {
    match v {
        Value::Null => {}
        Value::String(s) => out.push_str(s),
        other => out.push_str(&other.to_string()),
    }
}

/// `(v // []) | join(", ")` for an array, else the empty string.
fn joined(v: Option<&Value>) -> String {
    let mut out = String::new();
    if let Some(Value::Array(items)) = v {
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            join_piece(item, &mut out);
        }
    }
    out
}

fn is_lower_hex(b: u8) -> bool {
    b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
}

/// The id a capture gives the line of the entry `id` of the session `sid`.
pub(crate) fn entry_uuid(sid: &str, id: &str) -> Option<String> {
    with_tail(id, &uuid_tail(sid)?)
}

fn with_tail(id: &str, tail: &str) -> Option<String> {
    (id.len() == 8 && id.bytes().all(is_lower_hex)).then(|| [id, tail].concat())
}

/// The session id minus its first group, when the id is a lowercase dashed
/// UUID (8-4-4-4-12).
fn uuid_tail(sid: &str) -> Option<String> {
    let bytes = sid.as_bytes();
    if bytes.len() != 36 {
        return None;
    }
    for (i, b) in bytes.iter().enumerate() {
        let shaped = match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => is_lower_hex(*b),
        };
        if !shaped {
            return None;
        }
    }
    sid.get(8..).map(str::to_string)
}

/// A number that is not negative (the capture's `hnum`).
fn hnum(v: Option<&Value>) -> Option<&Value> {
    v.filter(|x| x.as_f64().is_some_and(|n| n >= 0.0))
}

fn positive(v: Option<&Value>) -> bool {
    v.and_then(Value::as_f64).is_some_and(|n| n > 0.0)
}

fn or_zero(v: Option<&Value>) -> Value {
    match v {
        Some(n) => n.clone(),
        None => Value::from(0),
    }
}

/// Insert `key` when `v` is a non-negative number (the capture's `hopt`).
fn hopt(m: &mut Map<String, Value>, key: &str, v: Option<&Value>) {
    if let Some(n) = hnum(v) {
        put(m, key, n.clone());
    }
}

/// `input + cacheRead + cacheWrite`, each `// 0`: an integer when the sum is
/// one, as jq prints it.
fn token_sum(usage: &Value) -> Value {
    let mut ints: i128 = 0;
    let mut float = 0.0f64;
    let mut exact = true;
    for key in ["input", "cacheRead", "cacheWrite"] {
        let Some(Value::Number(n)) = usage.get(key) else {
            continue;
        };
        if let Some(i) = n.as_i64() {
            ints += i128::from(i);
        } else if let Some(u) = n.as_u64() {
            ints += i128::from(u);
        } else {
            exact = false;
        }
        float += n.as_f64().unwrap_or(0.0);
    }
    if exact {
        if let Ok(sum) = i64::try_from(ints) {
            return Value::from(sum);
        }
    }
    if float.fract() == 0.0 && float.abs() < 9.0e15 {
        return Value::from(float as i64);
    }
    Number::from_f64(float).map_or(Value::from(0), Value::Number)
}

/// An entry's own `timestamp`, else `"unknown"`.
fn entry_ts(entry: &Value) -> Value {
    match field(entry, "timestamp") {
        Some(ts) => ts.clone(),
        None => Value::from("unknown"),
    }
}

/// A message line's time: the entry's `timestamp`, else the message's epoch
/// milliseconds as an ISO second, else `"unknown"`.
fn message_ts(entry: &Value, m: &Value) -> Value {
    if let Some(ts) = field(entry, "timestamp") {
        return ts.clone();
    }
    match m.get("timestamp").and_then(ms_to_iso) {
        Some(iso) => Value::String(iso),
        None => Value::from("unknown"),
    }
}

/// jq's `(. / 1000) | todate` for a number.
fn ms_to_iso(ms: &Value) -> Option<String> {
    let secs = (ms.as_f64()? / 1000.0).floor();
    if !secs.is_finite() || secs.abs() > 1.0e11 {
        return None;
    }
    let at = DateTime::<Utc>::from_timestamp(secs as i64, 0)?;
    Some(at.to_rfc3339_opts(SecondsFormat::Secs, true))
}

// ---------------------------------------------------------------------------
// Message content

/// The text parts of a user message, joined by newlines.
fn user_text(content: Option<&Value>) -> String {
    let mut out = String::new();
    let mut first = true;
    for part in each(content) {
        if part.get("type").and_then(Value::as_str) != Some("text") {
            continue;
        }
        if !first {
            out.push('\n');
        }
        first = false;
        if let Some(text) = part.get("text") {
            join_piece(text, &mut out);
        }
    }
    out
}

/// The text of a tool result: one piece per content object (an object
/// without text contributes an empty piece), joined by newlines.
fn result_text(content: Option<&Value>) -> String {
    let mut out = String::new();
    let mut first = true;
    for part in each(content) {
        if !part.is_object() {
            continue;
        }
        if !first {
            out.push('\n');
        }
        first = false;
        if let Some(text) = field(part, "text") {
            join_piece(text, &mut out);
        }
    }
    out
}

/// The hex of a `blob:sha256:<64 hex>` reference.
fn blob_sha(data: &str) -> Option<&str> {
    let hex = data.strip_prefix("blob:sha256:")?;
    let hex = hex.strip_suffix('\n').unwrap_or(hex);
    let shaped = hex.len() == 64 && hex.bytes().all(is_lower_hex);
    shaped.then_some(hex)
}

/// Every image part as a mime-only `blob_ref` block (the pixels never
/// travel; a blob reference keeps its hash).
fn image_blocks(content: Option<&Value>, out: &mut Vec<Value>) {
    for part in each(content) {
        if part.get("type").and_then(Value::as_str) != Some("image") {
            continue;
        }
        let mime = MIME_KEYS.iter().find_map(|k| field(part, k));
        let mime = mime.and_then(Value::as_str);
        let mime = mime.filter(|m| m.starts_with("image/"));
        let mime = mime.unwrap_or("image/*");
        let data = DATA_KEYS.iter().find_map(|k| field(part, k));
        let data = match data {
            Some(d) if d.is_object() => field(d, "url"),
            other => other,
        };
        let mut source = Map::new();
        put(&mut source, "type", Value::from("blob_ref"));
        put(&mut source, "media_type", Value::from(mime));
        if let Some(sha) = data.and_then(Value::as_str).and_then(blob_sha) {
            put(&mut source, "sha256", Value::from(sha));
        }
        let mut block = Map::new();
        put(&mut block, "type", Value::from("image"));
        put(&mut block, "source", Value::Object(source));
        out.push(Value::Object(block));
    }
}

/// One assistant content part: text, thinking or a tool call.
fn assistant_block(part: &Value) -> Option<Value> {
    let kind = part.get("type").and_then(Value::as_str)?;
    if kind == "toolCall" {
        return Some(tool_use(part));
    }
    if kind != "text" && kind != "thinking" {
        return None;
    }
    let body = field(part, kind).filter(|t| t.as_str() != Some(""))?;
    let mut block = Map::new();
    put(&mut block, "type", Value::from(kind));
    put(&mut block, kind, body.clone());
    Some(Value::Object(block))
}

/// The canonical tool name: the capture's table, else the first letter
/// upper-cased.
fn canon_tool(name: &str) -> String {
    let known = match name.to_ascii_lowercase().as_str() {
        "bash" => "Bash",
        "read" => "Read",
        "write" => "Write",
        "edit" => "Edit",
        "grep" => "Grep",
        "glob" => "Glob",
        "task" => "Task",
        "web_search" => "WebSearch",
        "ask" => "AskUserQuestion",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_string();
    }
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => {
            let mut out = String::with_capacity(name.len());
            out.push(first.to_ascii_uppercase());
            out.push_str(chars.as_str());
            out
        }
        None => String::new(),
    }
}

/// A `toolCall` part as a `tool_use` block.
fn tool_use(part: &Value) -> Value {
    let name = field(part, "name").and_then(Value::as_str);
    let name = canon_tool(name.unwrap_or("tool"));
    let raw = field(part, "arguments");
    let input = if name == "AskUserQuestion" {
        ask_input(raw)
    } else {
        tool_input(&name, raw)
    };
    let call_id = match field(part, "id") {
        Some(v) => v.clone(),
        None => Value::from(""),
    };
    let mut block = Map::new();
    put(&mut block, "type", Value::from("tool_use"));
    put(&mut block, "id", call_id);
    put(&mut block, "name", Value::String(name));
    put(&mut block, "input", input);
    Value::Object(block)
}

/// A call's arguments: an object as is (anything else wrapped as
/// `{arguments}`), with `path` aliased to `file_path` for Write and Edit.
fn tool_input(name: &str, raw: Option<&Value>) -> Value {
    let mut args = match raw {
        Some(Value::Object(o)) => o.clone(),
        Some(other) => {
            let mut m = Map::new();
            put(&mut m, "arguments", other.clone());
            m
        }
        None => Map::new(),
    };
    if name.eq_ignore_ascii_case("write") || name.eq_ignore_ascii_case("edit") {
        let path = args.get("path").and_then(Value::as_str);
        if let Some(path) = path.map(str::to_string) {
            put(&mut args, "file_path", Value::String(path));
        }
    }
    Value::Object(args)
}

// ---------------------------------------------------------------------------
// ask

static LEGEND_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"<legend(?:\s[^>]*)?>([\s\S]{0,1000}?)</legend>").expect("valid regex")
});
static TAG_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]*>").expect("valid regex"));
static SPACE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").expect("valid regex"));

/// The legends of an ask form as plain questions: tags stripped, the five
/// entities decoded, whitespace collapsed. The HTML itself is never copied.
fn legends(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    for caps in LEGEND_RE.captures_iter(cut(html, LEGEND_SCAN_CHARS)) {
        let Some(inner) = caps.get(1) else {
            continue;
        };
        let mut text = TAG_RE.replace_all(inner.as_str(), "").into_owned();
        for (entity, plain) in ENTITIES {
            text = text.replace(entity, plain);
        }
        let text = SPACE_RE.replace_all(&text, " ");
        let text = cut(text.trim_matches(' '), ASK_TEXT_CHARS);
        if text.is_empty() {
            continue;
        }
        out.push(text.to_string());
        if out.len() == ASK_QUESTIONS {
            break;
        }
    }
    out
}

/// Copy `src[key]` into `m` when it is a string, cut to the ask text cap.
fn put_capped(m: &mut Map<String, Value>, src: &Value, key: &str) {
    if let Some(Value::String(s)) = src.get(key) {
        put(m, key, Value::from(cut(s, ASK_TEXT_CHARS)));
    }
}

fn ask_question(q: &Value) -> Value {
    let mut m = Map::new();
    put_capped(&mut m, q, "question");
    put_capped(&mut m, q, "header");
    if let Some(Value::Array(options)) = field(q, "options") {
        let mut out = Vec::new();
        for option in options.iter().filter(|o| o.is_object()) {
            if out.len() == ASK_OPTIONS {
                break;
            }
            let mut o = Map::new();
            put_capped(&mut o, option, "label");
            put_capped(&mut o, option, "description");
            out.push(Value::Object(o));
        }
        put(&mut m, "options", Value::Array(out));
    }
    let multi = match (q.get("multi"), q.get("multiSelect")) {
        (Some(Value::Bool(b)), _) => Some(*b),
        (_, Some(Value::Bool(b))) => Some(*b),
        _ => None,
    };
    if let Some(multi) = multi {
        put(&mut m, "multiSelect", Value::Bool(multi));
    }
    Value::Object(m)
}

/// The arguments of an `ask` call as Claude's `AskUserQuestion` input. Only
/// named fields are read; nothing else is copied.
fn ask_input(raw: Option<&Value>) -> Value {
    let mut questions = Vec::new();
    let args = raw.filter(|a| a.is_object());
    let asked = args.and_then(|a| field(a, "questions"));
    let html = args.and_then(|a| field(a, "html"));
    if let Some(Value::Array(items)) = asked {
        for q in items.iter().filter(|q| q.is_object()) {
            if questions.len() == ASK_QUESTIONS {
                break;
            }
            questions.push(ask_question(q));
        }
    } else if let Some(Value::String(html)) = html {
        for legend in legends(html) {
            questions.push(one("question", Value::String(legend)));
        }
    }
    one("questions", Value::Array(questions))
}

/// One answer as text: a string, or a number or boolean rendered.
fn answer_text(v: &Value) -> Option<Value> {
    let text = match v {
        Value::String(s) => cut(s, ASK_ANSWER_CHARS).to_string(),
        Value::Number(_) | Value::Bool(_) => {
            let rendered = v.to_string();
            cut(&rendered, ASK_ANSWER_CHARS).to_string()
        }
        _ => return None,
    };
    Some(Value::String(text))
}

/// One answered question of an ask result: the question and its answer.
fn ask_pair(pair: &Value) -> Option<(String, Value)> {
    let question = field(pair, "question").or_else(|| field(pair, "name"));
    let question = question.and_then(Value::as_str);
    let question = question.filter(|q| !q.is_empty())?;
    let question = cut(question, ASK_TEXT_CHARS).to_string();
    let custom = field(pair, "customInput").and_then(Value::as_str);
    let custom = custom.filter(|c| !c.is_empty());
    let selected = field(pair, "selectedOptions");
    let picked = matches!(selected, Some(Value::Array(_)));
    let answer = if picked || custom.is_some() {
        let mut all = Vec::new();
        for option in each(selected) {
            if let Some(text) = answer_text(option) {
                all.push(text);
            }
        }
        if let Some(custom) = custom {
            all.push(Value::from(cut(custom, ASK_ANSWER_CHARS)));
        }
        Value::Array(all)
    } else {
        match pair.get("answer") {
            Some(Value::Array(items)) => {
                let texts = items.iter().filter_map(answer_text);
                Value::Array(texts.collect())
            }
            Some(other) => answer_text(other).unwrap_or(Value::Null),
            None => Value::Null,
        }
    };
    let empty = match &answer {
        Value::Null => true,
        Value::Array(items) => items.is_empty(),
        Value::String(text) => text.is_empty(),
        _ => false,
    };
    if empty {
        return None;
    }
    Some((question, answer))
}

/// The answers of an ask result as Claude's `toolUseResult`.
fn ask_result(details: &Value) -> Option<Value> {
    let answers = field(details, "answers");
    let results = field(details, "results");
    let items: Vec<&Value> = match (answers, results) {
        (Some(Value::Array(a)), _) => a.iter().collect(),
        (_, Some(Value::Array(r))) => r.iter().collect(),
        _ => vec![details],
    };
    let mut questions = Vec::new();
    let mut by_question = Map::new();
    for (question, answer) in items.into_iter().filter_map(ask_pair) {
        if questions.len() == ASK_QUESTIONS {
            break;
        }
        questions.push(one("question", Value::from(question.as_str())));
        by_question.insert(question, answer);
    }
    if questions.is_empty() {
        return None;
    }
    let mut m = Map::new();
    put(&mut m, "questions", Value::Array(questions));
    put(&mut m, "answers", Value::Object(by_question));
    Some(Value::Object(m))
}

// ---------------------------------------------------------------------------
// Typed tool results

/// The flattened task list of a todo result.
fn todo_tasks(phases: &[Value]) -> Vec<Value> {
    let mut out = Vec::new();
    for phase in phases.iter().filter(|p| p.is_object()) {
        let name = field(phase, "name").and_then(Value::as_str);
        let name = cut(name.unwrap_or(""), TODO_TEXT_CHARS);
        let Some(Value::Array(tasks)) = field(phase, "tasks") else {
            continue;
        };
        for task in tasks {
            let Some(Value::String(content)) = task.get("content") else {
                continue;
            };
            if out.len() == TODO_TASKS {
                return out;
            }
            let content = cut(content, TODO_TEXT_CHARS);
            let status = field(task, "status").and_then(Value::as_str);
            let status = cut(status.unwrap_or(""), TODO_STATUS_CHARS);
            let mut t = Map::new();
            put(&mut t, "phase", Value::from(name));
            put(&mut t, "content", Value::from(content));
            put(&mut t, "status", Value::from(status));
            out.push(Value::Object(t));
        }
    }
    out
}

/// The event-level `toolUseResult` of a successful result: an answered ask,
/// an edit's numbered diff, a todo's task list. Keyed by tool name, so at
/// most one applies.
fn typed_result(tool: &str, details: Option<&Value>) -> Option<Value> {
    let details = details?;
    if tool.eq_ignore_ascii_case("ask") {
        return ask_result(details);
    }
    if tool.eq_ignore_ascii_case("edit") {
        let diff = field(details, "diff")?.as_str()?;
        let mut m = Map::new();
        if let Some(Value::String(path)) = details.get("path") {
            put(&mut m, "filePath", Value::from(path.as_str()));
        }
        put(&mut m, "ompDiff", Value::from(cut(diff, DIFF_CHARS)));
        return Some(Value::Object(m));
    }
    if tool.eq_ignore_ascii_case("todo") {
        let phases = field(details, "phases")?.as_array()?;
        return Some(one("ompTodos", Value::Array(todo_tasks(phases))));
    }
    // PEERMSG: a message that went to another session, by the title of it.
    if tool.eq_ignore_ascii_case("write") {
        let message = field(details, "message")?;
        let to = str_field(message, "toLabel");
        let sent = str_field(message, "op") == "send" && !to.is_empty();
        return sent.then(|| one("ompSentTo", Value::from(cut(to, PEER_NAME_CHARS))));
    }
    None
}

/// The exit status omp records for a failed bash call: an integer in
/// 1..=255, and no `async` key.
fn bash_exit(details: Option<&Value>) -> Option<Value> {
    let details = details?;
    if details.get("async").is_some() {
        return None;
    }
    let code = details.get("exitCode")?;
    let n = code.as_f64()?;
    if n.fract() != 0.0 || !(1.0..=255.0).contains(&n) {
        return None;
    }
    Some(code.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SID: &str = "0a1b2c3d-1111-4222-8333-444455556666";
    const CWD: &str = "/work/demo";
    const MODEL: &str = "prov/model-x";

    fn id(n: u32) -> String {
        format!("{n:08x}")
    }

    fn uuid(n: u32) -> String {
        format!("{n:08x}-1111-4222-8333-444455556666")
    }

    fn ts(n: u32) -> String {
        format!("2026-12-02T10:00:{:02}.000Z", n % 60)
    }

    fn header() -> String {
        let v = json!({"type": "session", "version": 3, "id": SID, "cwd": CWD});
        format!("{v}\n")
    }

    fn entry(n: u32, parent: Option<u32>, kind: &str, rest: Value) -> String {
        let mut v = json!({
            "type": kind,
            "id": id(n),
            "parentId": parent.map(id),
            "timestamp": ts(n),
        });
        if let (Some(o), Value::Object(r)) = (v.as_object_mut(), rest) {
            o.extend(r);
        }
        format!("{v}\n")
    }

    fn message(n: u32, parent: Option<u32>, msg: Value) -> String {
        entry(n, parent, "message", json!({ "message": msg }))
    }

    fn user(n: u32, parent: Option<u32>, text: &str) -> String {
        let content = json!([{"type": "text", "text": text}]);
        message(n, parent, json!({"role": "user", "content": content}))
    }

    fn asst(n: u32, parent: Option<u32>, content: Value) -> String {
        let msg = json!({"role": "assistant", "model": MODEL, "content": content});
        message(n, parent, msg)
    }

    fn says(n: u32, parent: Option<u32>, text: &str) -> String {
        asst(n, parent, json!([{"type": "text", "text": text}]))
    }

    #[test]
    fn the_newest_answer_is_known_by_omps_own_start_time() {
        let began = |n: u32, parent: Option<u32>, ms: i64| {
            let content = json!([{"type": "text", "text": "a"}]);
            let msg = json!({"role": "assistant", "content": content, "timestamp": ms});
            message(n, parent, msg)
        };
        let mut t = OmpTailTranslator::new(SID, CWD);
        t.push(&[header(), user(1, None, "q")].concat());
        assert_eq!(t.last_answer_ms(), None);
        t.push(&began(2, Some(1), 1_700));
        t.push(&user(3, Some(2), "more"));
        assert_eq!(t.last_answer_ms(), Some(1_700));
        t.push(&began(4, Some(3), 1_900));
        assert_eq!(t.last_answer_ms(), Some(1_900));
        // Another branch: what the old one held says nothing any more.
        assert!(t.push(&began(5, Some(1), 2_000)).reset);
        assert_eq!(t.last_answer_ms(), None);
    }

    fn calls(n: u32, parent: Option<u32>, call: &str, tool: &str) -> String {
        let part = json!({"type": "toolCall", "id": call, "name": tool, "arguments": {}});
        asst(n, parent, json!([part]))
    }

    fn result(n: u32, parent: Option<u32>, call: &str, tool: &str, extra: Value) -> String {
        let mut msg = json!({
            "role": "toolResult",
            "toolCallId": call,
            "toolName": tool,
            "content": [{"type": "text", "text": "ok"}],
            "isError": false,
        });
        if let (Some(o), Value::Object(r)) = (msg.as_object_mut(), extra) {
            o.extend(r);
        }
        message(n, parent, msg)
    }

    fn start(n: u32, parent: Option<u32>, call: &str, intent: &str) -> String {
        let data = json!({"toolCallId": call, "intent": intent});
        let rest = json!({"customType": "tool_execution_start", "data": data});
        entry(n, parent, "custom", rest)
    }

    fn parse(lines: &str) -> Vec<Value> {
        lines
            .lines()
            .map(|l| serde_json::from_str(l).expect("an emitted line is JSON"))
            .collect()
    }

    /// One push of `doc` into a fresh translator; never a reset.
    fn run(doc: &str) -> Vec<Value> {
        let mut t = OmpTailTranslator::new(SID, CWD);
        let chunk = t.push(doc);
        assert!(!chunk.reset);
        assert!(chunk.lines.is_empty() || chunk.lines.ends_with('\n'));
        parse(&chunk.lines)
    }

    fn result_block(line: &Value) -> &Value {
        &line["message"]["content"][0]
    }

    fn result_text_of(line: &Value) -> &str {
        result_block(line)["content"][0]["text"]
            .as_str()
            .expect("a tool result has text")
    }

    #[test]
    fn messages_become_claude_lines_with_u1_uuids() {
        let content = json!([
            {"type": "thinking", "thinking": "plan first"},
            {"type": "text", "text": "on it"},
            {"type": "text", "text": ""},
            {"type": "toolCall", "id": "c1", "name": "bash", "arguments": {"command": "make"}},
            {"type": "toolCall", "id": "c2", "name": "write", "arguments": {"path": "/w/a.rs"}},
            {"type": "toolCall", "id": "c3", "name": "lsp_hover", "arguments": "raw"},
        ]);
        let doc = [
            header(),
            user(1, None, "rename the counter"),
            asst(2, Some(1), content),
            result(3, Some(2), "c1", "bash", json!({})),
        ]
        .concat();
        let out = run(&doc);
        assert_eq!(out.len(), 3);
        assert_eq!(
            out[0],
            json!({
                "sessionId": SID,
                "timestamp": ts(1),
                "cwd": CWD,
                "type": "user",
                "message": {
                    "role": "user",
                    "content": [{"type": "text", "text": "rename the counter"}],
                },
                "uuid": uuid(1),
            })
        );
        assert_eq!(
            out[1],
            json!({
                "sessionId": SID,
                "timestamp": ts(2),
                "cwd": CWD,
                "type": "assistant",
                "message": {
                    "role": "assistant",
                    "model": MODEL,
                    "content": [
                        {"type": "thinking", "thinking": "plan first"},
                        {"type": "text", "text": "on it"},
                        {
                            "type": "tool_use",
                            "id": "c1",
                            "name": "Bash",
                            "input": {"command": "make"},
                        },
                        {
                            "type": "tool_use",
                            "id": "c2",
                            "name": "Write",
                            "input": {"path": "/w/a.rs", "file_path": "/w/a.rs"},
                        },
                        {
                            "type": "tool_use",
                            "id": "c3",
                            "name": "Lsp_hover",
                            "input": {"arguments": "raw"},
                        },
                    ],
                },
                "uuid": uuid(2),
            })
        );
        assert_eq!(
            out[2],
            json!({
                "sessionId": SID,
                "timestamp": ts(3),
                "cwd": CWD,
                "type": "user",
                "message": {
                    "role": "user",
                    "content": [{
                        "type": "tool_result",
                        "tool_use_id": "c1",
                        "is_error": false,
                        "content": [{"type": "text", "text": "ok"}],
                    }],
                },
                "uuid": uuid(3),
            })
        );
        // The uuid is the last key of the line, as the capture writes it.
        let tail = "-1111-4222-8333-444455556666\"}";
        for line in out.iter().map(Value::to_string) {
            assert!(line.ends_with(tail), "{line}");
        }
    }

    #[test]
    fn a_line_has_no_uuid_unless_both_ids_have_the_shape() {
        // A session id that is not a dashed UUID.
        let mut t = OmpTailTranslator::new("ok4sess1", CWD);
        let out = parse(&t.push(&user(1, None, "hello")).lines);
        assert_eq!(out.len(), 1);
        assert!(out[0].get("uuid").is_none());
        assert_eq!(out[0]["sessionId"], "ok4sess1");
        // An upper-case session id is not the shape either.
        let upper = SID.to_ascii_uppercase();
        let mut t = OmpTailTranslator::new(&upper, CWD);
        let out = parse(&t.push(&user(1, None, "hello")).lines);
        assert!(out[0].get("uuid").is_none());
        // An entry id that is not 8 lowercase hex digits.
        let odd = json!({
            "type": "message",
            "id": "a1",
            "parentId": null,
            "message": {"role": "user", "content": [{"type": "text", "text": "hi"}]},
        });
        let out = run(&format!("{odd}\n"));
        assert_eq!(out.len(), 1);
        assert!(out[0].get("uuid").is_none());
    }

    #[test]
    fn a_message_without_an_entry_timestamp_uses_the_message_clock() {
        let with_ms = json!({
            "type": "message",
            "id": id(1),
            "parentId": null,
            "message": {
                "role": "user",
                "content": [{"type": "text", "text": "hi"}],
                "timestamp": 1_700_000_000_500_u64,
            },
        });
        let without = json!({
            "type": "message",
            "id": id(2),
            "parentId": id(1),
            "message": {"role": "user", "content": [{"type": "text", "text": "again"}]},
        });
        let out = run(&format!("{with_ms}\n{without}\n"));
        assert_eq!(out[0]["timestamp"], "2023-11-14T22:13:20Z");
        assert_eq!(out[1]["timestamp"], "unknown");
    }

    #[test]
    fn an_intent_prefixes_its_result_only_when_the_start_was_seen() {
        let doc = [
            calls(1, None, "c1", "bash"),
            start(2, Some(1), "c1", "Running the checks"),
            result(3, Some(2), "c1", "bash", json!({})),
        ]
        .concat();
        let out = run(&doc);
        assert_eq!(out.len(), 2, "the start entry emits nothing");
        assert_eq!(result_text_of(&out[1]), "[intent] Running the checks\nok");
        // A window that starts after the start entry: the intent is unknown.
        let out = run(&result(3, Some(2), "c1", "bash", json!({})));
        assert_eq!(out.len(), 1);
        assert_eq!(result_text_of(&out[0]), "ok");
    }

    #[test]
    fn result_text_is_cut_at_16384_characters_before_the_intent_prefix() {
        // One 4-byte and many 2-byte characters: a cut that counted bytes or
        // UTF-16 units would land somewhere else.
        let kept = format!("\u{10348}{}", "\u{e9}".repeat(RESULT_CHARS - 1));
        let long = format!("{kept}Z{}", "\u{e9}".repeat(100));
        assert_eq!(long.chars().count(), RESULT_CHARS + 101);
        let extra = json!({"content": [{"type": "text", "text": long}]});
        let doc = [
            start(1, None, "c1", &"w".repeat(600)),
            result(2, Some(1), "c1", "read", extra),
        ]
        .concat();
        let out = run(&doc);
        let text = result_text_of(&out[0]);
        let prefix = format!("[intent] {}\n", "w".repeat(500));
        assert!(text.starts_with(&prefix));
        let body = &text[prefix.len()..];
        assert_eq!(body.chars().count(), 16_384);
        assert_eq!(body, kept, "the 16385th character is the first one cut");
    }

    #[test]
    fn result_text_up_to_the_cap_is_kept_whole() {
        let join = |parts: &[&str]| -> String {
            let content: Vec<Value> = parts
                .iter()
                .map(|p| json!({"type": "text", "text": p}))
                .collect();
            let doc = result(1, None, "c1", "read", json!({ "content": content }));
            result_text_of(&run(&doc)[0]).to_string()
        };
        let ten_thousand = "0123456789".repeat(1000);
        assert_eq!(join(&[&ten_thousand]), ten_thousand);
        // The cap counts the joined text, newline included: 8192 + 1 + 8191.
        let (a, b) = ("a".repeat(8192), format!("{}Z", "b".repeat(8190)));
        let at_cap = join(&[&a, &b]);
        assert_eq!(at_cap, format!("{a}\n{b}"));
        assert_eq!(at_cap.chars().count(), RESULT_CHARS);
        // One character more in the last part and only that character goes.
        let over = join(&[&a, &format!("{b}!")]);
        assert_eq!(over, at_cap);
        // 20000 characters keep their first 16384.
        let long = join(&["0123456789".repeat(2000).as_str()]);
        assert_eq!(long.chars().count(), 16_384);
        assert_eq!(long, format!("{}0123", "0123456789".repeat(1638)));
    }

    #[test]
    fn edit_and_todo_results_carry_their_typed_result() {
        let edit = json!({"details": {
            "diff": "-1|a\n+1|b",
            "path": "/work/demo/a.rs",
            "op": "replace",
        }});
        let failed_edit = json!({"isError": true, "details": {"diff": "-1|a"}});
        let todo = json!({"details": {
            "op": "replace",
            "phases": [
                {"name": "Build", "tasks": [
                    {"content": "Write it", "status": "completed"},
                    {"content": 7, "status": "pending"},
                    {"content": "Check it"},
                ]},
                "junk",
                {"tasks": [{"content": "Loose", "status": 3}]},
            ],
        }});
        let doc = [
            result(1, None, "e1", "edit", edit),
            result(2, Some(1), "e2", "Edit", failed_edit),
            result(3, Some(2), "t1", "todo", todo),
            result(
                4,
                Some(3),
                "r1",
                "read",
                json!({"details": {"diff": "+1|x"}}),
            ),
        ]
        .concat();
        let out = run(&doc);
        assert_eq!(out.len(), 4);
        assert_eq!(
            out[0]["toolUseResult"],
            json!({"filePath": "/work/demo/a.rs", "ompDiff": "-1|a\n+1|b"})
        );
        assert!(out[1].get("toolUseResult").is_none(), "an error result");
        assert_eq!(
            out[2]["toolUseResult"],
            json!({"ompTodos": [
                {"phase": "Build", "content": "Write it", "status": "completed"},
                {"phase": "Build", "content": "Check it", "status": ""},
                {"phase": "", "content": "Loose", "status": ""},
            ]})
        );
        assert!(out[3].get("toolUseResult").is_none(), "another tool");
        // The typed result sits before the uuid, which stays last.
        assert!(out[0].to_string().ends_with("-444455556666\"}"));
    }

    #[test]
    fn an_answered_ask_carries_questions_and_answers() {
        let args = json!({"questions": [{
            "question": "Pick a store",
            "header": "Store",
            "options": [{"label": "sqlite", "description": "file"}, {"label": "redis"}],
            "multi": false,
            "id": "q-1",
        }], "i": "choosing"});
        let call = json!([{"type": "toolCall", "id": "k1", "name": "ask", "arguments": args}]);
        let details = json!({"details": {"results": [{
            "question": "Pick a store",
            "selectedOptions": ["sqlite"],
            "customInput": "or a file",
        }]}});
        let doc = [
            asst(1, None, call),
            result(2, Some(1), "k1", "ask", details),
        ]
        .concat();
        let out = run(&doc);
        assert_eq!(
            out[0]["message"]["content"][0],
            json!({
                "type": "tool_use",
                "id": "k1",
                "name": "AskUserQuestion",
                "input": {"questions": [{
                    "question": "Pick a store",
                    "header": "Store",
                    "options": [{"label": "sqlite", "description": "file"}, {"label": "redis"}],
                    "multiSelect": false,
                }]},
            })
        );
        assert_eq!(
            out[1]["toolUseResult"],
            json!({
                "questions": [{"question": "Pick a store"}],
                "answers": {"Pick a store": ["sqlite", "or a file"]},
            })
        );
    }

    #[test]
    fn a_failed_bash_carries_its_exit_status() {
        let failed = json!({"isError": true, "details": {"exitCode": 3}});
        let clean = json!({"details": {"exitCode": 0}});
        let detached = json!({"details": {"exitCode": 2, "async": true}});
        let doc = [
            result(1, None, "b1", "bash", failed),
            result(2, Some(1), "b2", "bash", clean),
            result(3, Some(2), "b3", "bash", detached),
            result(
                4,
                Some(3),
                "r1",
                "read",
                json!({"details": {"exitCode": 9}}),
            ),
        ]
        .concat();
        let out = run(&doc);
        assert_eq!(
            *result_block(&out[0]),
            json!({
                "type": "tool_result",
                "tool_use_id": "b1",
                "is_error": true,
                "content": [{"type": "text", "text": "ok"}],
                "harness_exit": 3,
            })
        );
        for line in &out[1..] {
            assert!(result_block(line).get("harness_exit").is_none(), "{line}");
        }
    }

    #[test]
    fn images_become_mime_only_blob_refs() {
        let sha = "ab".repeat(32);
        let content = json!([
            {"type": "text", "text": "look"},
            {"type": "image", "mimeType": "image/png", "data": format!("blob:sha256:{sha}")},
            {"type": "image", "data": "AAAA"},
        ]);
        let msg = json!({"role": "user", "content": content.clone()});
        let extra = json!({ "content": content });
        let doc = [
            message(1, None, msg),
            result(2, Some(1), "r1", "read", extra),
        ]
        .concat();
        let out = run(&doc);
        let images = json!([
            {"type": "image", "source": {
                "type": "blob_ref",
                "media_type": "image/png",
                "sha256": sha,
            }},
            {"type": "image", "source": {"type": "blob_ref", "media_type": "image/*"}},
        ]);
        assert_eq!(out[0]["message"]["content"][0]["text"], "look");
        assert_eq!(out[0]["message"]["content"][1], images[0]);
        assert_eq!(out[0]["message"]["content"][2], images[1]);
        // A result joins one piece per content object: two empty ones here.
        assert_eq!(result_text_of(&out[1]), "look\n\n");
        assert_eq!(result_block(&out[1])["content"][1], images[0]);
        assert_eq!(result_block(&out[1])["content"][2], images[1]);
    }

    /// An assistant message carrying every field `harness_usage` reports.
    fn metered(text: &str) -> Value {
        json!({
            "role": "assistant",
            "provider": "prov",
            "model": MODEL,
            "content": [{"type": "text", "text": text}],
            "usage": {
                "input": 10,
                "output": 5,
                "cacheRead": 100,
                "cacheWrite": 20,
                "cost": {"input": 0.25, "total": 0.5, "output": "free"},
            },
            "responseId": "resp_1",
            "duration": 1200,
            "ttft": -1,
            "stopReason": "stop",
            "contextSnapshot": {"promptTokens": 130},
        })
    }

    #[test]
    fn harness_usage_rides_the_first_line_of_a_response_only() {
        let doc = [
            message(1, None, metered("first")),
            message(2, Some(1), metered("second")),
        ]
        .concat();
        let out = run(&doc);
        assert_eq!(
            out[0]["message"]["usage"],
            json!({"input_tokens": 130, "output_tokens": 5})
        );
        assert_eq!(
            out[0]["message"]["harness_usage"],
            json!({
                "schema": "omp-usage/1",
                "response_id": "resp_1",
                "input": 10,
                "output": 5,
                "cache_read": 100,
                "cache_write": 20,
                "cost": {"input": 0.25, "total": 0.5},
                "duration_ms": 1200,
                "stop_reason": "stop",
                "provider": "prov",
                "context": {"prompt_tokens": 130},
            })
        );
        assert_eq!(
            out[1]["message"]["usage"],
            json!({"input_tokens": 130, "output_tokens": 5})
        );
        assert!(out[1]["message"].get("harness_usage").is_none());
    }

    #[test]
    fn a_compaction_becomes_a_synthetic_assistant_line() {
        let rest = json!({
            "summary": "The long story.",
            "shortSummary": "Short",
            "details": {"readFiles": ["a.rs", "b.rs"], "modifiedFiles": ["a.rs"]},
        });
        let doc = [
            entry(1, None, "model_change", json!({ "model": MODEL })),
            entry(2, Some(1), "compaction", rest.clone()),
        ]
        .concat();
        let out = run(&doc);
        assert_eq!(
            out,
            vec![json!({
                "sessionId": SID,
                "timestamp": ts(2),
                "cwd": CWD,
                "type": "assistant",
                "message": {
                    "role": "assistant",
                    "model": MODEL,
                    "content": [{
                        "type": "text",
                        "text": "[compaction] Short\n\nThe long story.\n\n\
                                 files read: a.rs, b.rs\nfiles modified: a.rs",
                    }],
                },
                "uuid": uuid(2),
            })]
        );
        // No model_change in the window: the capture's fallback model.
        let out = run(&entry(2, Some(1), "compaction", rest));
        assert_eq!(out[0]["message"]["model"], "omp");
    }

    #[test]
    fn a_recall_record_becomes_the_hook_attachment_and_keeps_its_uuid() {
        let data = json!({"markers": [
            {"kb": "memory", "id": "aaaaaaaaaaaa", "title": " A title "},
            {"kb": "notes", "id": "bbbbbbbbbbbb"},
        ]});
        let rest = json!({"customType": "kb.recall", "data": data});
        let out = run(&entry(1, None, "custom", rest));
        assert_eq!(
            out,
            vec![json!({
                "sessionId": SID,
                "timestamp": ts(1),
                "cwd": CWD,
                "type": "attachment",
                "parentUuid": null,
                "isSidechain": false,
                "uuid": id(1),
                "attachment": {
                    "type": "hook_additional_context",
                    "content": [
                        "Relevant memories from kb (recall \u{2014} these persist across \
                         sessions):\n- A title  [memory]  (id aaaaaaaaaaaa)\n\
                         <!--kb-recall/1 kb=memory id=aaaaaaaaaaaa-->\n\
                         <!--kb-recall/1 kb=notes id=bbbbbbbbbbbb-->"
                    ],
                    "hookName": "UserPromptSubmit",
                    "toolUseID": "UserPromptSubmit",
                    "hookEvent": "UserPromptSubmit",
                },
            })]
        );
        // No markers, no line.
        let rest = json!({"customType": "kb.recall", "data": {"markers": []}});
        assert!(run(&entry(1, None, "custom", rest)).is_empty());
    }

    #[test]
    fn the_entries_the_capture_drops_are_dropped_and_still_link_the_branch() {
        let exit = json!({"customType": "session_exit", "data": {"kind": "signal"}});
        let doc = [
            "{\"type\":\"title\",\"title\":\"a title\"}\n".to_string(),
            header(),
            entry(1, None, "model_change", json!({ "model": MODEL })),
            entry(2, Some(1), "thinking_level_change", json!({})),
            entry(3, Some(2), "title_change", json!({"title": "t"})),
            entry(4, Some(3), "custom_message", json!({"content": "injected"})),
            entry(
                5,
                Some(4),
                "custom",
                json!({"customType": "todo_hud_state"}),
            ),
            entry(6, Some(5), "branch_summary", json!({"summary": "s"})),
            entry(7, Some(6), "model_usage", json!({"usage": {"input": 1}})),
            entry(8, Some(7), "label", json!({})),
            user(9, Some(8), "only this"),
            message(10, Some(9), json!({"role": "custom", "content": "x"})),
            message(
                11,
                Some(10),
                json!({"role": "user", "content": "a bare string"}),
            ),
            message(12, Some(11), json!("not an object")),
            entry(13, Some(12), "custom", exit),
        ]
        .concat();
        // One push, and one push per line: the same lines, no reset. The
        // summary of a branch is the text of its place, no message.
        let whole = run(&doc);
        assert_eq!(whole.len(), 2);
        assert_eq!(whole[0]["subtype"], "branch_summary");
        assert_eq!(whole[0]["content"], "s");
        assert_eq!(whole[1]["uuid"], uuid(9));
        let mut t = OmpTailTranslator::new(SID, CWD);
        let mut lines = String::new();
        for line in doc.split_inclusive('\n') {
            let chunk = t.push(line);
            assert!(!chunk.reset, "{line}");
            lines.push_str(&chunk.lines);
        }
        assert_eq!(parse(&lines), whole);
    }

    #[test]
    fn a_window_that_starts_mid_file_is_accepted() {
        // The first entry's parent is before the window.
        let doc = [
            says(41, Some(40), "an answer"),
            user(42, Some(41), "a follow-up"),
        ]
        .concat();
        let out = run(&doc);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0]["uuid"], uuid(41));
        assert_eq!(out[1]["uuid"], uuid(42));
    }

    #[test]
    fn a_branch_switch_resets_and_a_fresh_window_follows_the_new_branch() {
        let before = [
            header(),
            user(1, None, "q1"),
            says(2, Some(1), "a1"),
            user(3, Some(2), "abandoned"),
        ]
        .concat();
        let mut t = OmpTailTranslator::new(SID, CWD);
        let chunk = t.push(&before);
        assert!(!chunk.reset);
        assert_eq!(parse(&chunk.lines).len(), 3);
        // A rewind: the new entry hangs off entry 2, not off the leaf.
        let switch = [user(4, Some(2), "q2 again"), says(5, Some(4), "a2")].concat();
        let chunk = t.push(&switch);
        assert!(chunk.reset);
        assert!(chunk.lines.is_empty(), "nothing after the switch point");
        // The fresh window still holds the abandoned entry: it keeps its place
        // and says where it parted, with no second reset.
        let chunk = t.push(&[before, switch].concat());
        assert!(!chunk.reset);
        let lines = parse(&chunk.lines);
        let ids: Vec<Value> = lines.iter().map(|l| l["uuid"].clone()).collect();
        assert_eq!(ids, [1, 2, 3, 4, 5].map(uuid));
        let left: Vec<bool> = lines
            .iter()
            .map(|l| l.get("leftBehind").is_some())
            .collect();
        assert_eq!(left, [false, false, true, false, false]);
        assert_eq!(lines[2]["leftBehind"]["after"], uuid(2));
        // And the new branch extends normally.
        let chunk = t.push(&user(6, Some(5), "q3"));
        assert!(!chunk.reset);
        assert_eq!(parse(&chunk.lines).len(), 1);
    }

    #[test]
    fn a_go_back_that_is_not_in_the_file_is_told_and_ends_with_the_next_entry() {
        let doc = [
            header(),
            user(1, None, "q1"),
            says(2, Some(1), "a1"),
            user(3, Some(2), "another way"),
            says(4, Some(3), "a2"),
        ]
        .concat();
        let left = |lines: &str| -> Vec<bool> {
            let lines = parse(lines);
            lines
                .iter()
                .map(|l| l.get("leftBehind").is_some())
                .collect()
        };
        let at = |leaf: Option<u32>, last: u32| {
            let back = WentBack {
                leaf: leaf.map(id),
                last: id(last),
            };
            OmpTailTranslator::new(SID, CWD).told(Some(back))
        };
        let mut t = at(Some(2), 4);
        assert_eq!(left(&t.push(&doc).lines), [false, false, true, true]);
        // The next message hangs off the place it went back to.
        let chunk = t.push(&user(5, Some(2), "q3"));
        assert!(!chunk.reset);
        assert_eq!(left(&chunk.lines), [false]);
        // Before the first message everything was left.
        assert_eq!(left(&at(None, 4).push(&doc).lines), [true; 4]);
        // The file went on since: it speaks for itself.
        let on = [doc.clone(), user(5, Some(4), "q3")].concat();
        assert_eq!(left(&at(Some(2), 4).push(&on).lines), [false; 5]);
        // A place this session does not have.
        assert_eq!(left(&at(Some(77), 4).push(&doc).lines), [false; 4]);
        // Told before the last entry was written: read again once it is there.
        let (early, late) = doc.split_at(doc.len() - says(4, Some(3), "a2").len());
        let mut t = at(Some(2), 4);
        assert_eq!(left(&t.push(early).lines), [false; 3]);
        assert!(t.push(late).reset);
        assert_eq!(left(&t.push(&doc).lines), [false, false, true, true]);
    }

    #[test]
    fn a_left_branch_counts_a_shared_answer_once_and_knows_its_own_intents() {
        let told = |n: u32, parent: Option<u32>| {
            let answer = json!({
                "role": "assistant", "content": [{"type": "text", "text": "a"}],
                "usage": {"input": 3, "output": 2, "cacheRead": 4}, "responseId": "resp_1",
            });
            message(n, parent, answer)
        };
        let doc = [
            header(),
            user(1, None, "q"),
            // Left: an answer, a call with its intent, its result.
            told(2, Some(1)),
            calls(3, Some(2), "c1", "bash"),
            start(4, Some(3), "c1", "Looking"),
            result(5, Some(4), "c1", "bash", json!({})),
            // Live: the same answer, and the same call without an intent.
            told(6, Some(1)),
            calls(7, Some(6), "c1", "bash"),
            result(8, Some(7), "c1", "bash", json!({})),
        ]
        .concat();
        let lines = run(&doc);
        let left: Vec<&Value> = lines
            .iter()
            .filter(|l| l.get("leftBehind").is_some())
            .collect();
        assert_eq!(left.len(), 3);
        assert!(left.iter().all(|l| l["leftBehind"]["after"] == uuid(1)));
        assert!(left[0]["message"].get("harness_usage").is_none());
        assert_eq!(result_text_of(left[2]), "[intent] Looking\nok");
        assert!(lines[4]["message"].get("harness_usage").is_some());
        assert_eq!(result_text_of(&lines[6]), "ok");
    }

    #[test]
    fn a_file_with_a_missing_parent_marks_nothing_and_keeps_the_branch_alone() {
        let rows = [
            user(1, None, "q"),
            user(3, Some(2), "after the hole"),
            says(4, Some(3), "a"),
        ]
        .concat();
        let whole = run(&[header(), rows.clone()].concat());
        assert_eq!(whole.len(), 2);
        assert_eq!(whole[0]["uuid"], uuid(3));
        // A window from the middle of the file: the parent is before it.
        let window = run(&rows);
        assert_eq!(window.len(), 3);
        assert!(window[0].get("leftBehind").is_some());
    }

    #[test]
    fn an_off_branch_record_is_skipped_without_a_reset() {
        let late = json!({"activeLeafId": id(2), "usage": {"input": 1}});
        let doc = [
            user(1, None, "q1"),
            says(2, Some(1), "a1"),
            entry(3, Some(1), "model_usage", late),
        ]
        .concat();
        let next = user(4, Some(2), "q2");
        // Incrementally: the late record never moves the leaf.
        let mut t = OmpTailTranslator::new(SID, CWD);
        let mut lines = String::new();
        let all = [doc.as_str(), next.as_str()].concat();
        for line in all.split_inclusive('\n') {
            let chunk = t.push(line);
            assert!(!chunk.reset, "{line}");
            lines.push_str(&chunk.lines);
        }
        assert_eq!(parse(&lines).len(), 3);
        // As the last entry of a fresh window: the leaf is the one it names.
        let mut t = OmpTailTranslator::new(SID, CWD);
        let chunk = t.push(&doc);
        assert_eq!(parse(&chunk.lines).len(), 2);
        let chunk = t.push(&next);
        assert!(!chunk.reset);
        assert_eq!(parse(&chunk.lines)[0]["uuid"], uuid(4));
    }

    #[test]
    fn a_clear_boundary_hides_what_came_before_it() {
        let before = [user(1, None, "old"), says(2, Some(1), "old answer")].concat();
        let boundary = entry(3, Some(2), "reset_boundary", json!({}));
        let after = user(4, Some(3), "new");
        // One window: only what follows the boundary.
        let whole = [before.as_str(), boundary.as_str(), after.as_str()].concat();
        let out = run(&whole);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["uuid"], uuid(4));
        // Appended after lines were emitted: a reset, then the same answer.
        let mut t = OmpTailTranslator::new(SID, CWD);
        assert!(!t.push(&before).reset);
        assert!(t.push(&boundary).reset);
        let chunk = t.push(&whole);
        assert!(!chunk.reset);
        assert_eq!(parse(&chunk.lines), out);
    }

    #[test]
    fn malformed_lines_are_skipped() {
        let doc = [
            "not json at all\n".to_string(),
            user(1, None, "q1"),
            "{\"type\":\"message\",\"id\":\"00000009\",\"parentId\":\n".to_string(),
            "[1,2,3]\n".to_string(),
            "42\n".to_string(),
            "\n".to_string(),
            "{\"type\":\"message\",\"parentId\":\"00000001\"}\n".to_string(),
            "{\"type\":\"message\",\"id\":7,\"parentId\":\"00000001\"}\n".to_string(),
            says(2, Some(1), "a1"),
        ]
        .concat();
        let whole = run(&doc);
        assert_eq!(whole.len(), 2);
        let mut t = OmpTailTranslator::new(SID, CWD);
        let mut lines = String::new();
        for line in doc.split_inclusive('\n') {
            let chunk = t.push(line);
            assert!(!chunk.reset, "{line}");
            lines.push_str(&chunk.lines);
        }
        assert_eq!(parse(&lines), whole);
        // Nothing at all is not an error either.
        let mut t = OmpTailTranslator::new(SID, CWD);
        let chunk = t.push("");
        assert!(!chunk.reset && chunk.lines.is_empty());
    }

    #[test]
    fn one_push_and_many_small_pushes_yield_the_same_lines() {
        let recall = json!({"customType": "kb.recall", "data": {"markers": [
            {"kb": "memory", "id": "cccccccccccc", "title": "A fact"},
        ]}});
        let usage = json!({
            "role": "assistant",
            "content": [{"type": "text", "text": "done"}],
            "usage": {"input": 3, "output": 2, "cacheRead": 4},
            "responseId": "resp_9",
        });
        let lines = [
            "{\"type\":\"title\",\"title\":\"a title\"}\n".to_string(),
            header(),
            entry(1, None, "model_change", json!({ "model": MODEL })),
            entry(2, Some(1), "custom", recall),
            user(3, Some(2), "run the checks"),
            calls(4, Some(3), "c1", "bash"),
            start(5, Some(4), "c1", "Running the checks"),
            result(
                6,
                Some(5),
                "c1",
                "bash",
                json!({"details": {"exitCode": 2}}),
            ),
            entry(7, Some(6), "compaction", json!({"summary": "so far"})),
            message(8, Some(7), usage.clone()),
            message(9, Some(8), usage),
            user(10, Some(9), "thanks"),
        ];
        let doc = lines.concat();
        let mut one = OmpTailTranslator::new(SID, CWD);
        let whole = one.push(&doc);
        assert!(!whole.reset);
        assert_eq!(parse(&whole.lines).len(), 8);
        for step in [1usize, 2, 3, 5] {
            let mut many = OmpTailTranslator::new(SID, CWD);
            let mut out = String::new();
            for group in lines.chunks(step) {
                let chunk = many.push(&group.concat());
                assert!(!chunk.reset, "step {step}");
                out.push_str(&chunk.lines);
            }
            assert_eq!(out, whole.lines, "step {step}");
        }
    }
}
