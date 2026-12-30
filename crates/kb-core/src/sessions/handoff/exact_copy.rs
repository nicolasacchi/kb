//! The exact copy: a tool's OWN session file up to just before one message,
//! under a new session id. Another way of a conversation starts from it, in the
//! same tool, with nothing translated and nothing summarized.
//!
//! Pure: the text of a file in, the text of a new one out. The source is never
//! written, and a last line that a running tool has half written is passed over.
//!
//! What goes in: the chain of parents before the message, every row of an answer
//! that is on it, and the results of all the calls of those answers, in file
//! order. A plain walk up the parents loses results: Claude Code hangs those of
//! tools that ran side by side beside the chain. The rows are copied byte for
//! byte but for the session id and where each comes from. Left out: what is not
//! on the chain, above all Claude Code's file snapshots, which belong to the
//! file it is copied from.
//!
//! What cannot be copied whole is refused with one sentence ([`NoCopy`]) and
//! never repaired. No version of a tool is refused by its number: the shape of
//! the file decides.
//!
//! Tried with Claude Code 2.1.358 and omp 19.9.0, both opening the copy and
//! changing to it with `/resume <id>`: before a message after three tools side by
//! side, before one with a picture, before one sent during a turn, before and
//! after a compaction, with a call left open, in plan mode, and with 70 MB.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;

use serde_json::{json, Value};

use super::ir::Harness;
use super::omp::live_chain_from;
use crate::sessions::chain::{
    flag, is_chain_type, is_conversation_type, live_order, order_from, str_of, type_of,
};
use crate::sessions::links::{is_message, is_person, message_key, LeftAt};
use crate::sessions::omp_tail::entry_uuid;
use crate::sessions::resume::is_plain_token;
use crate::sessions::view::turn_id_from_uuid;

/// Why there is no copy. The words are what the person reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NoCopy {
    #[error("This is the first message, so there is nothing to go back to.")]
    FirstMessage,
    #[error("kb did not find this message in the original file of the conversation.")]
    NoMessage,
    #[error("kb does not recognise this version's files, so it did not copy anything.")]
    NotRecognised,
    #[error("A command before this point never ended, so kb did not copy anything.")]
    OpenCall,
}

impl NoCopy {
    pub fn code(self) -> &'static str {
        match self {
            NoCopy::FirstMessage => "first_message",
            NoCopy::NoMessage => "no_message",
            NoCopy::NotRecognised => "not_recognised",
            NoCopy::OpenCall => "open_call",
        }
    }
}

/// A new session file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExactCopy {
    pub contents: String,
    /// The source session, by its own file.
    pub from: String,
    /// The last message that both have.
    pub message_key: Option<String>,
    /// The message was sent in the middle of a turn, or the last answer had a
    /// call without a result: the copy ends at the last complete step before it.
    pub from_last_step: bool,
}

/// The copy of `source`, the file of the session `from`, as the session `new_id`:
/// up to just before the message of the person whose turn id is `before`, or all
/// of it. `now` is the time in the head of an omp file.
pub fn exact_copy(
    harness: Harness,
    source: &str,
    from: &str,
    before: Option<&str>,
    new_id: &str,
    now: &str,
) -> Result<ExactCopy, NoCopy> {
    if !is_plain_token(from) || !is_plain_token(new_id) || from == new_id {
        return Err(NoCopy::NotRecognised);
    }
    let rows = rows_of(source)?;
    match harness {
        Harness::Claude => claude(&rows, from, before, new_id),
        Harness::Omp => omp(&rows, from, before, new_id, now),
    }
}

struct Row<'a> {
    line: &'a str,
    v: Value,
}

/// The rows of a file. Only its last line may be half a row.
fn rows_of(source: &str) -> Result<Vec<Row<'_>>, NoCopy> {
    let lines: Vec<&str> = source.lines().filter(|l| !l.trim().is_empty()).collect();
    let mut rows = Vec::with_capacity(lines.len());
    for (i, &line) in lines.iter().enumerate() {
        match serde_json::from_str::<Value>(line) {
            Ok(v) if v.is_object() => rows.push(Row { line, v }),
            _ if i + 1 == lines.len() => {}
            _ => return Err(NoCopy::NotRecognised),
        }
    }
    Ok(rows)
}

fn blocks<'a>(v: &'a Value, kind: &'a str) -> impl Iterator<Item = &'a Value> {
    v.get("message")
        .and_then(|m| m.get("content"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(move |b| type_of(b) == kind)
}

/// Whether the row is something the model is told: before the first of them
/// there is no conversation.
fn says_something(v: &Value) -> bool {
    type_of(v) == "assistant" || flag(v, "isCompactSummary") || is_person(v)
}

// ---------------------------------------------------------------------------
// Claude Code
// ---------------------------------------------------------------------------

/// A message sent while a turn runs is no message row in Claude Code.
fn is_queued(v: &Value) -> bool {
    let kind = v.get("attachment").and_then(|a| str_of(a, "type"));
    type_of(v) == "attachment" && kind == Some("queued_command")
}

fn answer_id(v: &Value) -> Option<&str> {
    if type_of(v) != "assistant" {
        return None;
    }
    v.get("message").and_then(|m| str_of(m, "id"))
}

fn claude(
    rows: &[Row<'_>],
    from: &str,
    before: Option<&str>,
    new_id: &str,
) -> Result<ExactCopy, NoCopy> {
    // The walk of the chain takes the bare records.
    let records: Vec<Value> = rows.iter().map(|r| slim(&r.v)).collect();
    let own = |i: usize| is_chain_type(&rows[i].v) && !flag(&rows[i].v, "isSidechain");
    if !is_chained(&records) {
        return Err(NoCopy::NotRecognised);
    }
    let mut notes = Vec::new();
    let mut order = match before {
        None => whole_order(&records, &mut notes),
        Some(turn) => {
            let is_it = |v: &Value| {
                (is_person(v) || is_queued(v))
                    && str_of(v, "uuid").is_some_and(|u| turn_id_from_uuid(u) == turn)
            };
            let i = only((0..rows.len()).filter(|&i| own(i) && is_it(&rows[i].v)))?;
            let mut order = order_from(&records, i, &mut notes);
            order.pop();
            order
        }
    };
    if !notes.is_empty() {
        return Err(NoCopy::NotRecognised);
    }
    let says = |order: &[usize]| order.iter().any(|&i| says_something(&rows[i].v));
    if !says(&order) {
        return Err(match before {
            Some(_) => NoCopy::FirstMessage,
            None => NoCopy::NotRecognised,
        });
    }

    // The rows of each answer, and the answers of each tool, wherever they hang.
    let mut answers: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut results: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, row) in rows.iter().enumerate().filter(|&(i, _)| own(i)) {
        if let Some(id) = answer_id(&row.v) {
            answers.entry(id).or_default().push(i);
        }
        if type_of(&row.v) == "user" {
            for b in blocks(&row.v, "tool_result") {
                if let Some(id) = str_of(b, "tool_use_id") {
                    results.entry(id).or_default().push(i);
                }
            }
        }
    }
    let mut stepped_back = false;
    let kept = loop {
        let mut kept: BTreeSet<usize> = order.iter().copied().collect();
        for &i in &order {
            if let Some(id) = answer_id(&rows[i].v) {
                kept.extend(&answers[id]);
            }
        }
        let mut open = None;
        let mut found = Vec::new();
        for &i in &kept {
            for call in blocks(&rows[i].v, "tool_use") {
                let id = str_of(call, "id").ok_or(NoCopy::NotRecognised)?;
                let after = results.get(id).into_iter().flatten().find(|&&r| r > i);
                match after {
                    Some(&r) => found.push(r),
                    None => {
                        let of = answer_id(&rows[i].v).ok_or(NoCopy::NotRecognised)?;
                        open = open.or(Some(of));
                    }
                }
            }
        }
        let Some(open) = open else {
            kept.extend(found);
            break kept;
        };
        // Back to before that answer, when nothing was said after it.
        let at = order
            .iter()
            .position(|&i| answer_id(&rows[i].v) == Some(open));
        let at = at.ok_or(NoCopy::NotRecognised)?;
        let later = |&i: &usize| {
            let v = &rows[i].v;
            says_something(v) && answer_id(v) != Some(open)
        };
        if order[at..].iter().any(later) {
            return Err(NoCopy::OpenCall);
        }
        order.truncate(at);
        stepped_back = true;
        if !says(&order) {
            return Err(NoCopy::OpenCall);
        }
    };
    let calls: HashSet<&str> = kept
        .iter()
        .flat_map(|&i| blocks(&rows[i].v, "tool_use"))
        .filter_map(|b| str_of(b, "id"))
        .collect();
    let answered = kept
        .iter()
        .flat_map(|&i| blocks(&rows[i].v, "tool_result"))
        .all(|b| str_of(b, "tool_use_id").is_some_and(|id| calls.contains(id)));
    if !answered {
        return Err(NoCopy::NotRecognised);
    }

    let mut out = String::new();
    let title = rows.iter().rfind(|r| type_of(&r.v) == "custom-title");
    let id = json!(new_id).to_string();
    if let Some(title) = title {
        push(
            &mut out,
            &spliced(title.line, &[("sessionId", Some(id.as_str()))]),
        );
    }
    for &i in &kept {
        let v = &rows[i].v;
        // The row keeps its uuid, and its first name when it was a copy already.
        let first = v.get("forkedFrom").and_then(|f| str_of(f, "messageUuid"));
        let uuid = first.or_else(|| str_of(v, "uuid"));
        let of = format!(
            "{{\"sessionId\":{},\"messageUuid\":{}}}",
            json!(from),
            json!(uuid)
        );
        let mut change = vec![
            ("sessionId", Some(id.as_str())),
            ("forkedFrom", Some(of.as_str())),
        ];
        if v.get("session_id").is_some() {
            change.push(("session_id", Some(id.as_str())));
        }
        push(&mut out, &spliced(rows[i].line, &change));
    }
    let mut on_chain = order.iter().rev().map(|&i| &rows[i].v);
    let last = on_chain.find(|v| is_message(v));
    let in_a_turn = last.is_some_and(|v| blocks(v, "tool_result").next().is_some());
    let mut copied = kept.iter().rev().map(|&i| &rows[i].v);
    let shared = copied.find(|v| is_message(v));
    Ok(ExactCopy {
        contents: out,
        from: from.to_string(),
        message_key: shared.and_then(|v| message_key("claude", v)),
        from_last_step: stepped_back || in_a_turn,
    })
}

fn is_chained(records: &[Value]) -> bool {
    let says = |r: &Value| is_conversation_type(r) && r.get("parentUuid").is_some();
    records.iter().any(says)
}

/// The conversation up to its end. While a session runs, Claude Code names its
/// end only now and then (`last-prompt`): rows written after that are the end.
fn whole_order(records: &[Value], notes: &mut Vec<String>) -> Vec<usize> {
    let named = records.iter().rposition(|r| type_of(r) == "last-prompt");
    let written = records
        .iter()
        .rposition(|r| is_chain_type(r) && !flag(r, "isSidechain") && str_of(r, "uuid").is_some());
    match written {
        Some(last) if is_chained(records) && named.is_none_or(|n| n < last) => {
            order_from(records, last, notes)
        }
        _ => live_order(records, notes),
    }
}

/// What the walk of the chain reads of a record.
fn slim(v: &Value) -> Value {
    const KEYS: [&str; 10] = [
        "type",
        "uuid",
        "parentUuid",
        "logicalParentUuid",
        "leafUuid",
        "isSidechain",
        "isMeta",
        "isCompactSummary",
        "summarizeMetadata",
        "subtype",
    ];
    let keys = KEYS.iter();
    let kept = keys.filter_map(|k| Some((k.to_string(), v.get(k)?.clone())));
    Value::Object(kept.collect())
}

/// The one there is.
fn only(mut found: impl Iterator<Item = usize>) -> Result<usize, NoCopy> {
    let one = found.next().ok_or(NoCopy::NoMessage)?;
    match found.next() {
        None => Ok(one),
        Some(_) => Err(NoCopy::NotRecognised),
    }
}

// ---------------------------------------------------------------------------
// omp
// ---------------------------------------------------------------------------

fn role(v: &Value) -> Option<&str> {
    if type_of(v) != "message" {
        return None;
    }
    v.get("message").and_then(|m| str_of(m, "role"))
}

/// omp writes the messages of a person as it writes those of another agent.
fn is_omp_person(v: &Value) -> bool {
    role(v) == Some("user") && is_person(v)
}

fn omp(
    rows: &[Row<'_>],
    from: &str,
    before: Option<&str>,
    new_id: &str,
    now: &str,
) -> Result<ExactCopy, NoCopy> {
    let title = rows.first().filter(|r| type_of(&r.v) == "title");
    let head = rows.iter().find(|r| type_of(&r.v) != "title");
    let head = head.filter(|r| type_of(&r.v) == "session" && str_of(&r.v, "id") == Some(from));
    let head = head.ok_or(NoCopy::NotRecognised)?;
    let entries: Vec<&Row<'_>> = rows
        .iter()
        .filter(|r| !matches!(type_of(&r.v), "title" | "session"))
        .collect();
    let id = |v: &Value| str_of(v, "id").map(str::to_string);
    let place = |of: &str| entries.iter().rposition(|r| str_of(&r.v, "id") == Some(of));
    let walk = |start: usize| {
        live_chain_from(
            &entries,
            start,
            |r| str_of(&r.v, "id"),
            |r| str_of(&r.v, "parentId"),
            |_| false,
            |_| false,
        )
    };
    let mut chain = match before {
        None => {
            let last = entries.last().ok_or(NoCopy::NotRecognised)?;
            let leaf = str_of(&last.v, "activeLeafId").and_then(place);
            walk(leaf.unwrap_or(entries.len() - 1))
        }
        Some(turn) => {
            let is_it = |v: &Value| {
                let uuid = str_of(v, "id").and_then(|id| entry_uuid(from, id));
                is_omp_person(v) && uuid.is_some_and(|u| turn_id_from_uuid(&u) == turn)
            };
            let found = (0..entries.len()).filter(|&i| is_it(&entries[i].v));
            let mut chain = walk(only(found)?);
            chain.pop();
            chain
        }
    };
    let whole = |chain: &[usize]| {
        let first = chain.first().map(|&i| &entries[i].v);
        first.is_none_or(|v| id(v).is_some() && str_of(v, "parentId").is_none())
    };
    if !whole(&chain) {
        return Err(NoCopy::NotRecognised);
    }
    // What stands before a `/clear` is kept, and is no conversation any more.
    let says = |chain: &[usize]| {
        let reset = |&i: &usize| type_of(&entries[i].v) == "reset_boundary";
        let from = chain.iter().rposition(reset).map_or(0, |p| p + 1);
        chain[from..].iter().any(|&i| {
            let v = &entries[i].v;
            matches!(role(v), Some("user" | "assistant")) || type_of(v) == "compaction"
        })
    };
    if !says(&chain) {
        return Err(match before {
            Some(_) => NoCopy::FirstMessage,
            None => NoCopy::NotRecognised,
        });
    }

    let mut stepped_back = false;
    loop {
        // omp counts the ids of a call again in another turn, so a call is
        // answered by the next result that has its id.
        let mut open: Vec<(usize, &str)> = Vec::new();
        for (at, &i) in chain.iter().enumerate() {
            let v = &entries[i].v;
            match role(v) {
                Some("assistant") => {
                    for call in blocks(v, "toolCall") {
                        open.push((at, str_of(call, "id").ok_or(NoCopy::NotRecognised)?));
                    }
                }
                Some("toolResult") => {
                    let of = v.get("message").and_then(|m| str_of(m, "toolCallId"));
                    open.retain(|(_, id)| Some(*id) != of);
                }
                _ => {}
            }
        }
        let Some(&(at, _)) = open.first() else { break };
        let later = |&i: &usize| matches!(role(&entries[i].v), Some("user" | "assistant"));
        if chain[at + 1..].iter().any(later) {
            return Err(NoCopy::OpenCall);
        }
        chain.truncate(at);
        stepped_back = true;
        if !says(&chain) {
            return Err(NoCopy::OpenCall);
        }
    }
    // A row beside the chain names the point omp opens at; the last one here is
    // that point itself.
    while chain
        .last()
        .is_some_and(|&i| str_of(&entries[i].v, "activeLeafId").is_some())
    {
        chain.pop();
    }
    let ids: HashSet<&str> = chain
        .iter()
        .filter_map(|&i| str_of(&entries[i].v, "id"))
        .collect();
    let kept = |i: &usize| {
        let first = str_of(&entries[*i].v, "firstKeptEntryId");
        type_of(&entries[*i].v) != "compaction" || first.is_none_or(|f| ids.contains(f))
    };
    if !chain.iter().all(kept) {
        return Err(NoCopy::NotRecognised);
    }

    let spoken = |v: &&Value| matches!(role(v), Some("user" | "assistant" | "toolResult"));
    let last = chain
        .iter()
        .rev()
        .map(|&i| &entries[i].v)
        .find(spoken)
        .ok_or(NoCopy::NotRecognised)?;
    let at = id(last).ok_or(NoCopy::NotRecognised)?;
    let mut out = String::new();
    if let Some(title) = title {
        push(&mut out, title.line);
    }
    let quoted = |s: &str| json!(s).to_string();
    let (new_id, now, of) = (quoted(new_id), quoted(now), quoted(from));
    let head = spliced(
        head.line,
        &[
            ("id", Some(&new_id)),
            ("timestamp", Some(&now)),
            ("continuationOf", None),
            ("previousSessionFiles", None),
            ("parentSession", Some(&of)),
            ("forkTrigger", Some("\"fork\"")),
            ("forkedAt", Some(&quoted(&at))),
            ("branchOf", Some(&of)),
        ],
    );
    push(&mut out, &head);
    for &i in &chain {
        push(&mut out, entries[i].line);
    }
    Ok(ExactCopy {
        contents: out,
        from: from.to_string(),
        message_key: str_of(last, "timestamp").map(|t| format!("{at}@{t}")),
        from_last_step: stepped_back || role(last) == Some("toolResult"),
    })
}

// ---------------------------------------------------------------------------
// The text of a row
// ---------------------------------------------------------------------------

fn push(out: &mut String, line: &str) {
    out.push_str(line.trim());
    out.push('\n');
}

/// `line`, a whole JSON object, with some of its own members changed: each key
/// has its new value (JSON text), at the end when it was not there; `None` takes
/// it out. Every other byte stays, so that a row is what the tool wrote.
fn spliced(line: &str, change: &[(&str, Option<&str>)]) -> String {
    let line = line.trim();
    let mut parts: Vec<String> = Vec::new();
    let mut done: HashSet<&str> = HashSet::new();
    for (key, member) in members(line) {
        let Some(&(name, value)) = change.iter().find(|(k, _)| *k == key) else {
            parts.push(line[member].trim().to_string());
            continue;
        };
        if let Some(value) = value.filter(|_| done.insert(name)) {
            parts.push(format!("{}:{value}", json!(name)));
        }
    }
    for (name, value) in change {
        if let Some(value) = value.filter(|_| !done.contains(name)) {
            parts.push(format!("{}:{value}", json!(name)));
        }
    }
    format!("{{{}}}", parts.join(","))
}

/// The members of a JSON object that was parsed before: each key, and the bytes
/// of key and value.
fn members(line: &str) -> Vec<(String, Range<usize>)> {
    let bytes = line.as_bytes();
    let end = line.rfind('}').unwrap_or(line.len());
    let mut out = Vec::new();
    let (mut from, mut depth, mut quoted, mut escaped) = (1, 0usize, false, false);
    let mut cut = |range: Range<usize>| {
        let mut read = serde_json::Deserializer::from_str(&line[range.clone()]).into_iter();
        if let Some(Ok(Value::String(key))) = read.next() {
            out.push((key, range));
        }
    };
    for (i, &b) in bytes.iter().enumerate().take(end).skip(1) {
        if quoted {
            match b {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => quoted = false,
                _ => {}
            }
            continue;
        }
        match b {
            b'"' => quoted = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                cut(from..i);
                from = i + 1;
            }
            _ => {}
        }
    }
    cut(from..end);
    out
}

// ---------------------------------------------------------------------------
// What the person is told before
// ---------------------------------------------------------------------------

/// Where one message stands in a conversation as kb has it saved.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    /// The last message before it, and its own number among the person's: absent
    /// for one that was left behind.
    pub left_at: LeftAt,
    /// The person's messages after it.
    pub after: u32,
    pub first: bool,
    /// Sent while a turn ran.
    pub in_a_turn: bool,
    /// Its pictures.
    pub pictures: u32,
    /// When it was written.
    pub at: Option<String>,
    /// The transcript ends with a whole answer: no call of it is still open and no
    /// message waits for one.
    pub answered: bool,
}

/// Whether the last thing said is an answer that asks for no tool.
fn is_answered(live: &[&Value]) -> bool {
    let says = |v: &&&Value| type_of(v) == "assistant" || is_person(v);
    let last = live.iter().rev().find(says);
    last.is_some_and(|v| type_of(v) == "assistant" && blocks(v, "tool_use").next().is_none())
}

fn last_message<'a>(of: &[&'a Value]) -> Option<&'a Value> {
    of.iter().rev().find(|v| is_message(v)).copied()
}

/// The place of the message with the turn id `turn` in the transcript kb saved,
/// or of the end of the conversation. `None` when it is not in there.
pub fn place_of(harness: &str, transcript: &str, turn: Option<&str>) -> Option<Place> {
    let records: Vec<Value> = transcript
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
        .collect();
    let order = whole_order(&records, &mut Vec::new());
    let live: Vec<&Value> = order.iter().map(|&i| &records[i]).collect();
    let persons = |of: &[&Value]| of.iter().filter(|v| is_person(v)).count() as u32;
    let key = |v: Option<&Value>| v.and_then(|v| message_key(harness, v));
    let Some(turn) = turn else {
        return Some(Place {
            left_at: LeftAt {
                message_key: key(last_message(&live)),
                n: Some(persons(&live)).filter(|n| *n > 0),
            },
            answered: is_answered(&live),
            ..Place::default()
        });
    };
    let is_it =
        |v: &Value| is_person(v) && str_of(v, "uuid").is_some_and(|u| turn_id_from_uuid(u) == turn);
    let i = records.iter().position(is_it)?;
    let v = &records[i];
    let mut out = Place {
        pictures: blocks(v, "image").count() as u32,
        at: str_of(v, "timestamp").map(str::to_string),
        answered: is_answered(&live),
        ..Place::default()
    };
    if let Some(at) = order.iter().position(|&o| o == i) {
        let (before, after) = (&live[..at], &live[at + 1..]);
        let last = last_message(before);
        out.first = !before.iter().any(|v| says_something(v));
        out.in_a_turn = last.is_some_and(|v| blocks(v, "tool_result").next().is_some());
        out.after = persons(after);
        out.left_at = LeftAt {
            message_key: key(last),
            n: Some(persons(before) + 1),
        };
    }
    Some(out)
}

#[cfg(test)]
#[path = "exact_copy_tests.rs"]
mod tests;
