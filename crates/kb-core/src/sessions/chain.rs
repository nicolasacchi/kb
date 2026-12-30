//! The Claude Code `parentUuid` chain, shared by the handoff reader
//! (`handoff/claude.rs`) and the session-view engine (`view.rs`).
//!
//! Claude persists a branching tree (`uuid`/`parentUuid`). A rewound or edited
//! prompt stays in the same JSONL on a branch the conversation left, so the
//! LIVE conversation is the chain walked back from the resumed leaf. There is
//! exactly ONE walker, [`live_order`]; [`chain_verdicts`] is the view's
//! question asked of it ("which records did the conversation leave behind?"),
//! never a second walk.
//!
//! WAYS-LEFT: an omp capture has no `parentUuid`. Its adapter saw the whole tree
//! and says itself what was left behind: a line of a left branch carries
//! `leftBehind`, and in a session stored in parts the open part names the left
//! lines of the parts before it (`{"type":"left-behind","ids":[…]}`). Those
//! marks answer the same question here ([`marked`]).

use std::collections::{HashMap, HashSet};

use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::Deserialize;
use serde_json::{Map, Value};

pub(crate) fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

pub(crate) fn flag(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

pub(crate) fn type_of(v: &Value) -> &str {
    str_of(v, "type").unwrap_or("")
}

/// Records that can sit on the parentUuid chain.
pub(crate) fn is_chain_type(v: &Value) -> bool {
    matches!(type_of(v), "user" | "assistant" | "system" | "attachment")
}

pub(crate) fn is_conversation_type(v: &Value) -> bool {
    matches!(type_of(v), "user" | "assistant")
}

/// The note [`live_order`] leaves when a parent is not in the transcript.
const MISSING_PARENT: &str =
    "parentUuid chain broken (parent record missing); earlier records not recovered";

/// Indices of `records` in chronological order of the live conversation.
///
/// With uuids and a parent link on user/assistant records: the parentUuid chain
/// from the leaf, continued across `compact_boundary` through
/// `logicalParentUuid`. Without a parent link (kb's omp captures, which carry a
/// `uuid` per line for the live tail's join but no `parentUuid` key): every
/// record in file order that is not marked as left behind.
///
/// Compaction: a boundary's `logicalParentUuid` is followed as-is when it names
/// a record written before the boundary (every normal boundary). Current
/// auto-compactions instead name the preserved segment's tail, written AFTER
/// the boundary and chained back to it; there the walk continues from the last
/// chain record written before the boundary. A boundary with nothing before it
/// ends the walk, and the callers' first-record check then declines to trust it.
/// A summary of a PART of the conversation ("Summarize from here", "Summarize up
/// to here") names the last record before that part or the last one in it; what
/// stands between that and the boundary was summarized or kept, never left
/// behind, so the walk continues from the last record before the boundary too.
pub(crate) fn live_order(records: &[Value], notes: &mut Vec<String>) -> Vec<usize> {
    // OMPTAIL - a uuid alone does not make a chain: only a record that carries
    // the `parentUuid` key (null on the first record of a Claude transcript) does.
    let chained = records.iter().any(|r| {
        is_conversation_type(r) && str_of(r, "uuid").is_some() && r.get("parentUuid").is_some()
    });
    if !chained {
        let left = marked(records).unwrap_or_default();
        return (0..records.len())
            .filter(|&i| is_conversation_type(&records[i]) && !left.contains(&i))
            .collect();
    }

    let by_uuid: HashMap<&str, usize> = records
        .iter()
        .enumerate()
        .filter(|(_, r)| is_chain_type(r))
        .filter_map(|(i, r)| str_of(r, "uuid").map(|u| (u, i)))
        .collect();
    let leaf = records
        .iter()
        .rev()
        .filter(|r| type_of(r) == "last-prompt")
        .filter_map(|r| str_of(r, "leafUuid"))
        .find_map(|u| by_uuid.get(u).copied())
        .or_else(|| {
            records.iter().rposition(|r| {
                is_chain_type(r) && !flag(r, "isSidechain") && str_of(r, "uuid").is_some()
            })
        });
    let Some(leaf) = leaf else {
        return Vec::new();
    };
    order_from(records, leaf, notes)
}

/// The walk of [`live_order`] from the record `leaf` back to the beginning, also
/// from one that the conversation left behind.
pub(crate) fn order_from(records: &[Value], leaf: usize, notes: &mut Vec<String>) -> Vec<usize> {
    let by_uuid: HashMap<&str, usize> = records
        .iter()
        .enumerate()
        .filter(|(_, r)| is_chain_type(r))
        .filter_map(|(i, r)| str_of(r, "uuid").map(|u| (u, i)))
        .collect();
    let mut cur = leaf;
    let mut order = Vec::new();
    let mut seen: HashSet<usize> = HashSet::new();
    loop {
        if !seen.insert(cur) {
            notes.push("parentUuid cycle; recovered chain cut short".to_string());
            break;
        }
        order.push(cur);
        let r = &records[cur];
        let next = match str_of(r, "parentUuid") {
            Some(p) => {
                let n = by_uuid.get(p).copied();
                if n.is_none() {
                    notes.push(MISSING_PARENT.to_string());
                }
                n
            }
            // A compact boundary starts a new chain; its logicalParentUuid is
            // the pre-compaction leaf.
            None => {
                let target = str_of(r, "logicalParentUuid").and_then(|u| by_uuid.get(u).copied());
                match target {
                    // Current Claude Code auto-compactions name as the target
                    // (the preserved segment's tail) a record written AFTER the
                    // boundary whose own parentUuid chain leads back to it.
                    // Following it would loop; the pre-compaction history is
                    // what precedes the boundary in the file.
                    Some(t) if t > cur && reaches(records, &by_uuid, t, cur) => {
                        pre_boundary_leaf(records, cur)
                    }
                    Some(t) if t < cur && summarizes_a_part(records, cur) => {
                        pre_boundary_leaf(records, cur)
                            .filter(|&p| reaches(records, &by_uuid, p, t))
                            .or(target)
                    }
                    other => other,
                }
            }
        };
        match next {
            Some(n) => cur = n,
            None => break,
        }
    }
    order.reverse();
    order
}

/// True when the `parentUuid` chain walked back from `from` reaches `target`.
/// Bounded by a visited set; a missing parent or a cycle answers false.
fn reaches(records: &[Value], by_uuid: &HashMap<&str, usize>, from: usize, target: usize) -> bool {
    let mut cur = from;
    let mut seen: HashSet<usize> = HashSet::new();
    while seen.insert(cur) {
        if cur == target {
            return true;
        }
        match str_of(&records[cur], "parentUuid").and_then(|p| by_uuid.get(p).copied()) {
            Some(n) => cur = n,
            None => return false,
        }
    }
    false
}

/// The pre-compaction leaf of the boundary at `boundary`: the last
/// non-sidechain chain record written before it. On every normal boundary this
/// IS its `logicalParentUuid` target; it is only consulted when that target
/// sits after the boundary, so a boundary with nothing before it yields `None`
/// and the walk ends (never a guessed chain).
fn pre_boundary_leaf(records: &[Value], boundary: usize) -> Option<usize> {
    records[..boundary]
        .iter()
        .rposition(|r| is_chain_type(r) && !flag(r, "isSidechain") && str_of(r, "uuid").is_some())
}

/// Whether the person asked for the summary that follows the boundary at
/// `boundary`, for a part of the conversation: only such a summary says what it
/// is about (`summarizeMetadata`).
fn summarizes_a_part(records: &[Value], boundary: usize) -> bool {
    records[boundary + 1..]
        .iter()
        .find(|r| flag(r, "isCompactSummary"))
        .is_some_and(|r| r.get("summarizeMetadata").is_some_and(Value::is_object))
}

/// Whether a record that answers no tool is what a person typed.
fn is_prompt(r: &Value) -> bool {
    type_of(r) == "user" && !flag(r, "isMeta") && !flag(r, "isCompactSummary")
}

/// The records an adapter marked as left behind (WAYS-LEFT); `None` when it
/// marked nothing. The newest `left-behind` row speaks for every record before
/// it, whatever mark that carries: a part that is closed is not written again
/// when the person goes back to a branch they had left.
fn marked(records: &[Value]) -> Option<HashSet<usize>> {
    let row = records.iter().rposition(|r| type_of(r) == "left-behind");
    if row.is_none() && !records.iter().any(|r| r.get("leftBehind").is_some()) {
        return None;
    }
    let ids: HashSet<&str> = row
        .and_then(|i| records[i].get("ids").and_then(Value::as_array))
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let left = records.iter().enumerate().filter(|(i, r)| {
        if row.is_some_and(|row| *i < row) {
            str_of(r, "uuid").is_some_and(|u| ids.contains(u))
        } else {
            r.get("leftBehind").is_some()
        }
    });
    Some(left.map(|(i, _)| i).collect())
}

/// The keys of a record this module reads. A transcript is large and its text
/// is not needed here, so the rest is skipped and never built.
const CHAIN_KEYS: [&str; 12] = [
    "type",
    "uuid",
    "parentUuid",
    "logicalParentUuid",
    "leafUuid",
    "isSidechain",
    "isMeta",
    "isCompactSummary",
    "summarizeMetadata",
    "leftBehind",
    "ids",
    "segmentIdx",
];

/// One record with only [`CHAIN_KEYS`].
struct Slim(Value);

impl<'de> Deserialize<'de> for Slim {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Slim;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a transcript record")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Slim, A::Error> {
                let mut out = Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    if CHAIN_KEYS.contains(&key.as_str()) {
                        out.insert(key, map.next_value()?);
                    } else {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(Slim(Value::Object(out)))
            }
        }
        d.deserialize_map(V)
    }
}

/// Whether a transcript line holds the answer of a tool. Inside a JSON string
/// every quote is escaped, so a text that only speaks of one does not match.
fn answers_a_tool(line: &str) -> bool {
    line.contains(r#""type":"tool_result""#) || line.contains(r#""type": "tool_result""#)
}

/// Where one chain record sits relative to the live conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// On the live parentUuid chain.
    On,
    /// A branch the conversation left: off the chain and written BEFORE the
    /// leaf in file order.
    Off,
    /// Beside the chain with no prompt of a person above it, or off the chain
    /// but written AFTER the leaf. The latter is not an abandoned branch: it
    /// is the tail written after `last-prompt` last named a leaf (a live or
    /// resumed capture), so the honest answer is "unknown", never "rewound".
    Unknown,
}

/// The verdicts [`chain_verdicts`] reached, two ways: by line (for the turns
/// whose `raw_lines` name their records) and by record uuid (a human turn
/// carries no `raw_lines`, but its id IS its record's uuid).
#[derive(Debug, Default)]
pub(crate) struct ChainVerdicts {
    pub(crate) by_line: HashMap<u32, Verdict>,
    pub(crate) by_uuid: HashMap<String, Verdict>,
}

/// A [`Verdict`] for every chain record, keyed by decoded-transcript line
/// index (0-based, `str::lines()` numbering - the same numbering as
/// `Turn::raw_lines`). Lines that are not chain records (snapshots, modes,
/// sidechain records) are absent.
///
/// `None` (no mark, never a guess) when the chain cannot be trusted:
/// - the transcript carries no uuids (hand-built fixtures);
/// - no leaf resolves;
/// - [`live_order`] noted a cycle or a missing parent, so earlier records were
///   not recovered and "not on the chain" would not mean "rewound" (a boundary
///   whose target is not in the file, or a hand-edited chain).
///
/// - the walk ended silently before the first conversation record in file
///   order (an unresolved `logicalParentUuid`, or a second `parentUuid`-null
///   root): the earlier history is live but unrecovered. This also declines
///   to mark a prompt edited at the very first turn of a file.
///
/// A uuid that appears on the chain is on it wherever else it is repeated
/// (re-delivered lines).
///
/// A continuation part of a session stored in parts (adapter-meta `segmentIdx`
/// of 2 or more) starts in the middle, so its first record names a parent that
/// is in the part before it: that alone does not make its chain untrusted.
///
/// Not every record off a Claude chain was left: the answers of calls that ran
/// side by side hang beside it. A branch is left by going back to a prompt, so
/// it starts with one, and everything below that prompt is left with it. What
/// else is off the chain is unknown, for the view and the index alike.
///
/// WAYS-LEFT: with an adapter's own marks ([`marked`]) those decide, and only a
/// message has a verdict: what else stands between messages is on no branch.
pub(crate) fn chain_verdicts(jsonl: &str) -> Option<ChainVerdicts> {
    verdicts(&read_slim(jsonl))
}

/// The records of a transcript, slim, each with its line number and whether it
/// answers a tool.
#[derive(Default)]
struct SlimDoc {
    records: Vec<Value>,
    line_of: Vec<u32>,
    answers: Vec<bool>,
    /// How many lines were read, the ones that are no record included.
    lines: u32,
    /// The first line is not the first of the session.
    from_the_middle: bool,
}

impl SlimDoc {
    /// Read on: `jsonl` follows what was read before.
    fn push(&mut self, jsonl: &str) {
        for line in jsonl.lines() {
            let at = self.lines;
            self.lines += 1;
            let t = line.trim();
            if t.is_empty() {
                continue;
            }
            if let Ok(Slim(v)) = serde_json::from_str::<Slim>(t) {
                self.records.push(v);
                self.line_of.push(at);
                self.answers.push(answers_a_tool(t));
            }
        }
    }
}

fn read_slim(jsonl: &str) -> SlimDoc {
    let mut doc = SlimDoc::default();
    doc.push(jsonl);
    doc
}

/// The records of a transcript that is read bit by bit (the live tail), and what
/// they say about a branch that was left.
#[derive(Default)]
pub(crate) struct ChainLog {
    doc: SlimDoc,
    full: bool,
}

/// A longer window answers nothing more: what is not known is not marked, and
/// the next capture says it.
const LOG_RECORDS: usize = 20_000;

impl ChainLog {
    pub(crate) fn push(&mut self, jsonl: &str) {
        if self.full {
            return;
        }
        self.doc.push(jsonl);
        if self.doc.records.len() > LOG_RECORDS {
            self.full = true;
            self.doc = SlimDoc::default();
        }
    }

    /// The window starts in the middle of the session.
    pub(crate) fn starts_in_the_middle(&mut self) {
        self.doc.from_the_middle = true;
    }

    /// As [`chain_verdicts`], over all that was read.
    pub(crate) fn verdicts(&self) -> Option<ChainVerdicts> {
        verdicts(&self.doc)
    }
}

/// The lines of the messages the conversation left behind (0-based), with all
/// that belongs to them. Empty when nothing was, or when that cannot be known.
/// [`chain_verdicts`] asked for the lines, so an index and a view of one capture
/// agree.
pub(crate) fn left_behind_lines(jsonl: &str) -> HashSet<u32> {
    // Without one of these keys there is no chain and no mark to read.
    if !["\"parentUuid\"", "\"leftBehind\"", "\"left-behind\""]
        .iter()
        .any(|key| jsonl.contains(key))
    {
        return HashSet::new();
    }
    let doc = read_slim(jsonl);
    if let Some(left) = marked(&doc.records) {
        return left.into_iter().map(|i| doc.line_of[i]).collect();
    }
    let by_line = verdicts(&doc).unwrap_or_default().by_line.into_iter();
    by_line
        .filter(|(_, v)| *v == Verdict::Off)
        .map(|(line, _)| line)
        .collect()
}

fn verdicts(doc: &SlimDoc) -> Option<ChainVerdicts> {
    let (records, line_of) = (&doc.records, &doc.line_of);
    if let Some(left) = marked(records) {
        let mut out = ChainVerdicts::default();
        for (i, r) in records.iter().enumerate() {
            if !is_conversation_type(r) {
                continue;
            }
            let v = if left.contains(&i) {
                Verdict::Off
            } else {
                Verdict::On
            };
            out.by_line.insert(line_of[i], v);
            if let Some(u) = str_of(r, "uuid") {
                out.by_uuid.entry(u.to_string()).or_insert(v);
            }
        }
        return Some(out);
    }
    if !records
        .iter()
        .any(|r| is_conversation_type(r) && str_of(r, "uuid").is_some())
    {
        return None;
    }
    let mut notes: Vec<String> = Vec::new();
    let order = live_order(records, &mut notes);
    let continued = records
        .iter()
        .find(|r| type_of(r) == "adapter-meta")
        .and_then(|r| r.get("segmentIdx").and_then(Value::as_i64))
        .is_some_and(|idx| idx >= 2);
    if continued || doc.from_the_middle {
        notes.retain(|n| n != MISSING_PARENT);
    }
    if !notes.is_empty() || order.is_empty() {
        return None;
    }
    let leaf = *order.last()?;
    let on_chain: HashSet<&str> = order
        .iter()
        .filter_map(|&i| str_of(&records[i], "uuid"))
        .collect();
    // The walk can also end SILENTLY: a record with `parentUuid` null and no
    // resolvable `logicalParentUuid` (a boundary whose target is not in the
    // file, or a second root) stops it without a note, and every earlier
    // record would then read as "off the chain". The walk is only complete
    // when the first live conversation record in file order is on it.
    let first_conversation = records.iter().find(|r| {
        is_conversation_type(r) && !flag(r, "isSidechain") && str_of(r, "uuid").is_some()
    });
    if let Some(first) = first_conversation {
        if !str_of(first, "uuid").is_some_and(|u| on_chain.contains(u)) {
            return None;
        }
    }
    let mut out = ChainVerdicts::default();
    // The records of the branches that were left, so far; and the others beside
    // the chain, each with its line and its parent.
    let mut below: HashSet<&str> = HashSet::new();
    let mut beside: HashMap<&str, (u32, Option<&str>)> = HashMap::new();
    for (i, r) in records.iter().enumerate() {
        if !is_chain_type(r) || flag(r, "isSidechain") {
            continue;
        }
        let Some(u) = str_of(r, "uuid") else { continue };
        let line = line_of[i];
        let parent = str_of(r, "parentUuid").or_else(|| str_of(r, "logicalParentUuid"));
        let v = if on_chain.contains(u) {
            Verdict::On
        } else if i >= leaf {
            Verdict::Unknown
        } else if parent.is_some_and(|p| below.contains(p)) {
            below.insert(u);
            Verdict::Off
        } else if is_prompt(r) && !doc.answers[i] {
            below.insert(u);
            // What stands between the chain and the prompt was left with it.
            let mut up = parent;
            while let Some((p, (at, next))) = up.and_then(|p| beside.remove_entry(p)) {
                below.insert(p);
                out.by_line.insert(at, Verdict::Off);
                out.by_uuid.insert(p.to_string(), Verdict::Off);
                up = next;
            }
            Verdict::Off
        } else {
            beside.insert(u, (line, parent));
            Verdict::Unknown
        };
        out.by_line.insert(line, v);
        out.by_uuid.entry(u.to_string()).or_insert(v);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(ty: &str, uuid: &str, parent: Option<&str>) -> String {
        let p = parent.map_or("null".to_string(), |p| format!("\"{p}\""));
        format!(
            r#"{{"type":"{ty}","uuid":"{uuid}","parentUuid":{p},"message":{{"role":"{ty}","content":"x"}}}}"#
        )
    }

    fn off_lines(d: &str) -> Option<Vec<u32>> {
        Some(
            chain_verdicts(d)?
                .by_line
                .into_iter()
                .filter(|(_, v)| *v == Verdict::Off)
                .map(|(l, _)| l)
                .collect(),
        )
    }

    fn doc(lines: &[String]) -> String {
        lines.join("\n")
    }

    #[test]
    fn uuids_without_a_parent_link_keep_file_order() {
        // An omp capture: a uuid per line, no `parentUuid` key anywhere.
        let line = |ty: &str, uuid: &str| {
            format!(
                r#"{{"type":"{ty}","uuid":"{uuid}","message":{{"role":"{ty}","content":"x"}}}}"#
            )
        };
        let records: Vec<Value> = [
            line("user", "u1"),
            line("assistant", "a1"),
            line("user", "u2"),
            line("assistant", "a2"),
        ]
        .iter()
        .map(|l| serde_json::from_str(l).expect("valid json"))
        .collect();
        let mut notes = Vec::new();
        assert_eq!(live_order(&records, &mut notes), vec![0, 1, 2, 3]);
        assert!(notes.is_empty());
    }

    /// A line of an omp capture; `left` = it carries the mark of a left branch.
    fn omp(ty: &str, uuid: &str, left: bool) -> String {
        let mark = if left {
            r#","leftBehind":{"after":"a1"}"#
        } else {
            ""
        };
        format!(
            r#"{{"type":"{ty}","message":{{"role":"{ty}","content":"x"}},"uuid":"{uuid}"{mark}}}"#
        )
    }

    fn sorted(lines: HashSet<u32>) -> Vec<u32> {
        let mut v: Vec<u32> = lines.into_iter().collect();
        v.sort_unstable();
        v
    }

    #[test]
    fn the_marks_of_an_omp_capture_say_what_was_left() {
        let d = doc(&[
            r#"{"type":"adapter-meta","harness":"omp"}"#.to_string(),
            omp("user", "u1", false),
            omp("assistant", "a1", false),
            omp("user", "b1", true),
            omp("assistant", "b2", true),
            omp("user", "u2", false),
        ]);
        let mut v = off_lines(&d).expect("marked");
        v.sort();
        assert_eq!(v, vec![3, 4]);
        assert_eq!(sorted(left_behind_lines(&d)), vec![3, 4]);
        let records: Vec<Value> = d
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let mut notes = Vec::new();
        assert_eq!(live_order(&records, &mut notes), vec![1, 2, 5]);
    }

    #[test]
    fn the_newest_left_behind_row_speaks_for_every_line_before_it() {
        // Part 1 was closed with u2 live and b1 left; then the person went back
        // to b1. The open part says so, and its own lines carry their marks.
        let d = doc(&[
            omp("user", "u1", false),
            omp("user", "b1", true),
            omp("user", "u2", false),
            r#"{"type":"left-behind","ids":["u2"]}"#.to_string(),
            omp("user", "u3", true),
            omp("user", "b2", false),
        ]);
        assert_eq!(sorted(left_behind_lines(&d)), vec![2, 4]);
        // A row that names nothing takes the marks before it back.
        let d = doc(&[
            omp("user", "b1", true),
            r#"{"type":"left-behind","ids":[]}"#.to_string(),
        ]);
        assert!(left_behind_lines(&d).is_empty());
    }

    #[test]
    fn the_answers_of_parallel_calls_are_not_left_behind() {
        // a1 and a2 are two calls of one answer; r1 hangs beside the chain.
        let result = |uuid: &str, parent: &str| {
            format!(
                r#"{{"type":"user","uuid":"{uuid}","parentUuid":"{parent}","message":{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"t"}}]}}}}"#
            )
        };
        let d = doc(&[
            rec("user", "u1", None),
            rec("assistant", "a1", Some("u1")),
            rec("assistant", "a2", Some("a1")),
            result("r1", "a1"),
            result("r2", "a2"),
            rec("assistant", "a3", Some("r2")),
            rec("user", "old", Some("a3")),
            rec("assistant", "old-a", Some("old")),
            result("old-r", "old-a"),
            rec("user", "new", Some("a3")),
        ]);
        assert_eq!(sorted(left_behind_lines(&d)), vec![6, 7, 8]);
    }

    #[test]
    fn an_answer_beside_the_chain_without_a_prompt_is_no_go_back() {
        // Nobody goes back to an answer in Claude Code: a1 stands beside the
        // chain for another reason, and nothing says the person left it.
        let d = doc(&[
            rec("user", "u1", None),
            rec("assistant", "a1", Some("u1")),
            rec("assistant", "a2", Some("u1")),
            rec("user", "u2", Some("a2")),
        ]);
        let found = chain_verdicts(&d).expect("trusted");
        assert_eq!(found.by_line.get(&1), Some(&Verdict::Unknown));
        assert!(off_lines(&d).unwrap().is_empty());
        assert!(left_behind_lines(&d).is_empty());
        // With a prompt under it the person went on from there, and left both.
        let meta = r#"{"type":"user","uuid":"m1","parentUuid":"a1","isMeta":true,"message":{"role":"user","content":"x"}}"#;
        let d = doc(&[
            rec("user", "u1", None),
            rec("assistant", "a1", Some("u1")),
            meta.to_string(),
            rec("user", "old", Some("m1")),
            rec("assistant", "a2", Some("u1")),
            rec("user", "u2", Some("a2")),
        ]);
        assert_eq!(sorted(left_behind_lines(&d)), vec![1, 2, 3]);
        let mut off = off_lines(&d).unwrap();
        off.sort();
        assert_eq!(off, vec![1, 2, 3]);
    }

    #[test]
    fn a_summary_of_a_part_leaves_nothing_behind() {
        let boundary = |target: &str| {
            format!(
                r#"{{"type":"system","subtype":"compact_boundary","uuid":"cb","parentUuid":null,"logicalParentUuid":"{target}"}}"#
            )
        };
        let summary = |how: &str| {
            format!(
                r#"{{"type":"user","uuid":"s1","parentUuid":"cb","isCompactSummary":true,"message":{{"role":"user","content":"summary"}}{how}}}"#
            )
        };
        let file = |target: &str, how: &str| {
            doc(&[
                rec("user", "u1", None),
                rec("assistant", "a1", Some("u1")),
                rec("user", "u2", Some("a1")),
                rec("assistant", "a2", Some("u2")),
                boundary(target),
                summary(how),
                rec("user", "u3", Some("s1")),
                rec("assistant", "a3", Some("u3")),
            ])
        };
        // "From here" names the last record that was kept, "up to here" the last
        // that was summarized: a1 in both, and u2 and a2 were not left.
        for direction in ["from", "up_to"] {
            let how = format!(r#","summarizeMetadata":{{"direction":"{direction}"}}"#);
            let d = file("a1", &how);
            assert!(off_lines(&d).expect("trusted").is_empty(), "{direction}");
            assert!(left_behind_lines(&d).is_empty(), "{direction}");
            let (ids, _) = live_ids(&d);
            assert_eq!(ids, strs(&["u1", "a1", "u2", "a2", "cb", "s1", "u3", "a3"]));
        }
        // Went back to u2 and compacted there, all of it: u2 was left.
        let mut off = off_lines(&file("a1", "")).expect("trusted");
        off.sort();
        assert_eq!(off, vec![2, 3]);
    }

    #[test]
    fn a_continuation_part_starts_in_the_middle_and_is_still_trusted() {
        let lines = [
            rec("user", "u1", Some("in-part-1")),
            rec("user", "old", Some("u1")),
            rec("user", "new", Some("u1")),
        ];
        assert!(left_behind_lines(&doc(&lines)).is_empty());
        let mut part = vec![r#"{"type":"adapter-meta","segmentIdx":2}"#.to_string()];
        part.extend(lines);
        assert_eq!(sorted(left_behind_lines(&doc(&part))), vec![2]);
    }

    #[test]
    fn a_log_read_bit_by_bit_says_what_the_whole_says() {
        let lines = [
            rec("user", "u1", Some("before")),
            rec("user", "old", Some("u1")),
            rec("user", "new", Some("u1")),
        ];
        let mut log = ChainLog::default();
        log.starts_in_the_middle();
        for line in &lines {
            log.push(&format!("{line}\n"));
        }
        let found = log.verdicts().expect("trusted").by_line;
        assert_eq!(found.get(&1), Some(&Verdict::Off));
        assert_eq!(found.get(&2), Some(&Verdict::On));
        // Too long to be kept: nothing is said, never a guess.
        for n in 0..=LOG_RECORDS {
            log.push(&rec("user", &format!("n{n}"), Some("new")));
        }
        assert!(log.verdicts().is_none());
        assert!(log.doc.records.is_empty());
    }

    #[test]
    fn a_rewound_branch_is_off_chain_and_the_live_one_is_not() {
        // a1 -> b1 (abandoned) ; a1 -> b2 (live leaf). Line 0 = permission-mode.
        let d = doc(&[
            r#"{"type":"permission-mode","permissionMode":"plan"}"#.to_string(),
            rec("user", "u1", None),
            rec("assistant", "a1", Some("u1")),
            rec("user", "u2-old", Some("a1")),
            rec("assistant", "a2-old", Some("u2-old")),
            rec("user", "u2-new", Some("a1")),
            rec("assistant", "a2-new", Some("u2-new")),
        ]);
        let mut v = off_lines(&d).expect("chain is trustworthy");
        v.sort();
        assert_eq!(v, vec![3, 4]);
    }

    #[test]
    fn a_linear_transcript_has_nothing_off_chain() {
        let d = doc(&[
            rec("user", "u1", None),
            rec("assistant", "a1", Some("u1")),
            rec("user", "u2", Some("a1")),
        ]);
        assert!(off_lines(&d).expect("trusted").is_empty());
    }

    #[test]
    fn records_after_the_leaf_are_unknown_not_rewound() {
        // last-prompt names a1 as the leaf; u2/a2 were written after it.
        let d = doc(&[
            rec("user", "u1", None),
            rec("assistant", "a1", Some("u1")),
            r#"{"type":"last-prompt","leafUuid":"a1"}"#.to_string(),
            rec("user", "u2", Some("a1")),
            rec("assistant", "a2", Some("u2")),
        ]);
        assert!(off_lines(&d).expect("trusted").is_empty());
    }

    #[test]
    fn a_missing_parent_degrades_to_no_mark() {
        let d = doc(&[
            rec("user", "u1", Some("gone")),
            rec("assistant", "a1", Some("u1")),
        ]);
        assert!(chain_verdicts(&d).is_none());
    }

    #[test]
    fn a_cycle_degrades_to_no_mark() {
        // u1 and a1 point at each other and a1 is the last record, so the walk
        // from the leaf revisits a node and notes a cycle.
        let d = doc(&[
            rec("user", "u1", Some("a1")),
            rec("assistant", "a1", Some("u1")),
        ]);
        assert!(chain_verdicts(&d).is_none());
    }

    #[test]
    fn a_compaction_boundary_is_crossed_without_marking_the_earlier_turns() {
        let d = doc(&[
            rec("user", "u1", None),
            rec("assistant", "a1", Some("u1")),
            r#"{"type":"system","subtype":"compact_boundary","uuid":"cb","parentUuid":null,"logicalParentUuid":"a1"}"#.to_string(),
            rec("user", "u2", Some("cb")),
            rec("assistant", "a2", Some("u2")),
        ]);
        let off = off_lines(&d).expect("compaction crossing is trusted");
        assert!(off.is_empty(), "{off:?}");
    }

    #[test]
    fn an_unresolved_logical_parent_degrades_to_no_mark() {
        // The boundary's logicalParentUuid names a record that is not in the
        // file, so the walk stops at the boundary silently; u1..a4 are live
        // history, never "rewound".
        let d = doc(&[
            rec("user", "u1", None),
            rec("assistant", "a2", Some("u1")),
            rec("user", "u3", Some("a2")),
            rec("assistant", "a4", Some("u3")),
            r#"{"type":"system","subtype":"compact_boundary","uuid":"cb","parentUuid":null,"logicalParentUuid":"not-in-file"}"#.to_string(),
            rec("user", "u5", Some("cb")),
            rec("assistant", "a6", Some("u5")),
        ]);
        assert!(chain_verdicts(&d).is_none());
    }

    #[test]
    fn a_second_null_parent_root_degrades_to_no_mark() {
        let d = doc(&[
            rec("user", "u1", None),
            rec("assistant", "a2", Some("u1")),
            rec("user", "u3", None),
            rec("assistant", "a4", Some("u3")),
        ]);
        assert!(chain_verdicts(&d).is_none());
    }

    // --- FUHANDOFF: the preserved-segment tail is written AFTER the boundary ---

    /// A current auto-compaction, shaped like the real thing: the boundary's
    /// `logicalParentUuid` is the preserved segment's tail, an attachment
    /// written after the boundary whose parentUuid chain runs
    /// boundary -> 3 attachments -> the compact summary -> tail.
    fn anomalous_block(n: u32) -> Vec<String> {
        let att = |k: u32, parent: String| {
            format!(r#"{{"type":"attachment","uuid":"att{n}{k}","parentUuid":"{parent}"}}"#)
        };
        vec![
            format!(
                r#"{{"type":"system","subtype":"compact_boundary","uuid":"b{n}","parentUuid":null,"logicalParentUuid":"t{n}","compactMetadata":{{"trigger":"auto","preservedSegment":{{"headUuid":"u1","anchorUuid":"s{n}","tailUuid":"t{n}"}},"preservedMessages":{{"uuids":["u1"],"allUuids":["u1"],"anchorUuid":"s{n}"}}}}}}"#
            ),
            att(1, format!("b{n}")),
            att(2, format!("att{n}1")),
            att(3, format!("att{n}2")),
            format!(
                r#"{{"type":"user","uuid":"s{n}","parentUuid":"att{n}3","isCompactSummary":true,"message":{{"role":"user","content":"summary"}}}}"#
            ),
            format!(r#"{{"type":"attachment","uuid":"t{n}","parentUuid":"s{n}"}}"#),
        ]
    }

    fn live_ids(d: &str) -> (Vec<String>, Vec<String>) {
        let records: Vec<Value> = d
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        let mut notes = Vec::new();
        let order = live_order(&records, &mut notes);
        let ids = order
            .into_iter()
            .map(|i| str_of(&records[i], "uuid").unwrap_or("").to_string())
            .collect();
        (ids, notes)
    }

    fn strs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_boundary_whose_target_is_written_after_it_continues_from_the_pre_boundary_leaf() {
        let mut lines = vec![
            rec("user", "u1", None),
            rec("assistant", "a1", Some("u1")),
            rec("user", "u2-old", Some("a1")),
            rec("assistant", "a2-old", Some("u2-old")),
            rec("user", "u2", Some("a1")),
            rec("assistant", "a2", Some("u2")),
            // A sidechain record written last before the boundary is never the leaf.
            r#"{"type":"assistant","uuid":"sc","parentUuid":"a2","isSidechain":true,"message":{"role":"assistant","content":"x"}}"#.to_string(),
        ];
        lines.extend(anomalous_block(1));
        lines.push(rec("user", "u3", Some("t1")));
        lines.push(rec("assistant", "a3", Some("u3")));
        let d = doc(&lines);
        let (ids, notes) = live_ids(&d);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(
            ids,
            strs(&[
                "u1", "a1", "u2", "a2", "b1", "att11", "att12", "att13", "s1", "t1", "u3", "a3"
            ])
        );
        // The rewound branch before the boundary is marked; the live turns
        // before and after it are not.
        let mut off = off_lines(&d).expect("the walk is now trusted");
        off.sort();
        assert_eq!(off, vec![2, 3]);
    }

    #[test]
    fn a_normal_and_an_anomalous_boundary_in_one_file_both_cross() {
        let mut lines = vec![
            rec("user", "u1", None),
            rec("assistant", "a1", Some("u1")),
            r#"{"type":"system","subtype":"compact_boundary","uuid":"cbA","parentUuid":null,"logicalParentUuid":"a1"}"#.to_string(),
            rec("user", "uA", Some("cbA")),
            rec("assistant", "aA", Some("uA")),
        ];
        lines.extend(anomalous_block(2));
        lines.push(rec("user", "u9", Some("t2")));
        lines.push(rec("assistant", "a9", Some("u9")));
        let d = doc(&lines);
        let (ids, notes) = live_ids(&d);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(
            ids,
            strs(&[
                "u1", "a1", "cbA", "uA", "aA", "b2", "att21", "att22", "att23", "s2", "t2", "u9",
                "a9"
            ])
        );
        assert!(off_lines(&d).expect("trusted").is_empty());
    }

    #[test]
    fn a_boundary_with_nothing_before_it_ends_the_walk_without_a_cycle_note() {
        let mut lines = anomalous_block(1);
        lines.push(rec("user", "u3", Some("t1")));
        lines.push(rec("assistant", "a3", Some("u3")));
        let (ids, notes) = live_ids(&doc(&lines));
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(
            ids,
            strs(&["b1", "att11", "att12", "att13", "s1", "t1", "u3", "a3"])
        );
    }

    #[test]
    fn a_target_after_the_boundary_that_does_not_chain_back_to_it_is_left_alone() {
        // `z` is written after the boundary but its parent chain never reaches
        // it, so this is not the preserved-segment shape: the walk follows the
        // named target exactly as before and pulls in nothing from before the
        // boundary.
        let d = doc(&[
            rec("user", "u1", None),
            rec("assistant", "a1", Some("u1")),
            r#"{"type":"system","subtype":"compact_boundary","uuid":"cb","parentUuid":null,"logicalParentUuid":"z"}"#.to_string(),
            rec("user", "u2", Some("cb")),
            rec("user", "z", None),
            rec("assistant", "a2", Some("u2")),
        ]);
        let (ids, _) = live_ids(&d);
        assert!(!ids.contains(&"u1".to_string()), "{ids:?}");
        assert!(!ids.contains(&"a1".to_string()), "{ids:?}");
    }

    #[test]
    fn a_transcript_without_uuids_is_never_marked() {
        let d = r#"{"type":"user","message":{"role":"user","content":"hi"}}"#;
        assert!(chain_verdicts(d).is_none());
    }
}
