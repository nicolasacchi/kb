//! One agent of a session at a glance (AGENTDATA): what it was asked, what it
//! did, what it gave back, its last words, and the error it stopped on.
//!
//! PURE: no I/O, no clock, no model, no panic on any input. [`AgentAbout`] is
//! fed the complete JSONL lines of ONE agent's transcript in their order, and
//! can be asked at any time. What it answers does not depend on how the lines
//! were cut into pieces. Everything is taken from the log by rule: a sentence is
//! copied, never written. SURFACED, NEVER SCORED (invariant #11).
//!
//! **Scrub first.** The caller runs `scrub_transcript(.., secrets_only)` over
//! the lines BEFORE they come here: the translator below cuts long texts, and a
//! cut could halve a secret that was still in them. Each text that is kept then
//! goes through [`clean_text`] or [`clean_line`] once more, as a whole, before
//! it is cut.
//!
//! **Both harnesses, one fold.** Claude lines go in as they are. An omp line is
//! first looked at raw, for what the translation does not carry, and then goes
//! through [`OmpTailTranslator`], the one reader of omp's texts, tool names and
//! results. See [`AgentAbout::omp_line`] for why line by line.
//!
//! **The whole file is one agent.** So `isSidechain`, which marks every record
//! of it, is not a reason to pass a record over here.
//!
//! **The layout is the harness's own and changes without notice.** An unknown
//! record or field is passed over, a missing one is a missing fact.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashSet, VecDeque};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::LazyLock;

use regex::Regex;
use serde::de::{MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use super::checks::{self, CheckRun, Notification, OpenedPull, Outcome};
use super::omp_tail::OmpTailTranslator;
use crate::invisible::{is_format_char, one_line};
use crate::session_scrub::scrub_text;
use crate::timeparse::parse_iso_utc;

/// Most characters kept of a request; route 3 sends them all.
pub const REQUEST_MAX: usize = 200_000;
/// Most characters of a request in the answer about an agent, and of what omp
/// shares with a batch.
pub const REQUEST_SHOWN: usize = 8_000;
/// Most characters of a sentence that stands for a text.
pub const FIRST_MAX: usize = 400;
/// Most characters of the one sentence in the list.
pub const SAID_MAX: usize = 160;
const OPERATOR_MAX: usize = 4_000;
const LATER_MAX: usize = 2_000;
const LATER_KEPT: usize = 8;
const FROM_MAX: usize = 80;
const WORDS_MAX: usize = 400;
const TROUBLE_MAX: usize = 1_000;
/// All texts of one answer together.
const ANSWER_MAX: usize = 100_000;
const VALUE_MAX: usize = 20_000;
const FIELDS_MAX: usize = 40;
const DEPTH_MAX: usize = 3;
const ITEMS_MAX: usize = 200;
const RECORDS_MAX: usize = 100;
const NAME_MAX: usize = 80;
const TARGET_MAX: usize = 300;
const NOTE_MAX: usize = 200;
/// The newest steps that are kept; the counts go on past them.
const STEPS_KEPT: usize = 2_000;
/// The newest steps of one group in an answer.
const STEPS_SHOWN: usize = 200;
/// Most different files that are told apart, per kind.
const PATHS_MAX: usize = 5_000;
/// Most calls that wait for a result, and most that went to the background.
const WAITING_MAX: usize = 256;
/// Most ids and messages that are remembered as seen.
const SEEN_MAX: usize = 100_000;
const PULLS_MAX: usize = 1_000;

/// How an agent hands its answer over: these calls are the answer, not steps.
const STRUCTURED: &str = "StructuredOutput";
const HANDBACK: &str = "SubagentHandback";
const INTERRUPTED: &str = "[Request interrupted";

// ---------------------------------------------------------------------------
// The wire types that the fold itself fills. (Plain comments, not doc comments:
// ts-rs would copy a doc comment into the generated TS file.)

// A text and whether it is shorter than in the log.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermAgentText {
    pub text: String,
    pub cut: bool,
}

// A message that the agent got while it worked. `from`: only when the sender is
// not the one that started the agent.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermAgentLater {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub at_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub from: Option<String>,
    pub text: String,
    pub cut: bool,
}

// The steps of an agent. One command can be in several groups and one edit can
// change several files, so the groups do not add up to `steps`.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermAgentDid {
    pub steps: u32,
    pub groups: Vec<TermAgentGroup>,
}

// `count`: different files for `changed` and `read`, pull requests, commits;
// calls for every other kind.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermAgentGroup {
    pub kind: TermAgentStepKind,
    pub count: u32,
    pub calls: u32,
    pub failed: u32,
}

// What a step is, in the order of the groups.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TermAgentStepKind {
    Changed,
    Check,
    Commit,
    Pull,
    Read,
    Look,
    Web,
    Agent,
    Command,
    Other,
}

// How a step ended. `open`: no result yet. `unclear`: a check whose output does
// not say, or a call that never got a result.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TermAgentStepResult {
    Ok,
    Failed,
    Open,
    Unclear,
}

// One tool call. `n` is its number in the agent's own work, from 1.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermAgentStep {
    pub n: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub at_unix: Option<i64>,
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub target: Option<String>,
    pub result: TermAgentStepResult,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub note: Option<String>,
}

// What the agent gave back. Exactly one of `text` and `fields` is there.
// `worked_on`: the agent did something after it.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermAgentGave {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub at_unix: Option<i64>,
    pub times: u32,
    pub worked_on: bool,
    pub first: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub fields: Option<Vec<TermAgentField>>,
    pub cut: bool,
}

// One field of a structured answer: `name` as written, `label` to be read.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermAgentField {
    pub name: String,
    pub label: String,
    pub value: TermAgentValue,
}

// The value of a field. `more`: how many entries were left out.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum TermAgentValue {
    Text {
        text: String,
    },
    Flag {
        on: bool,
    },
    Number {
        text: String,
    },
    List {
        items: Vec<String>,
        more: u32,
    },
    Records {
        records: Vec<Vec<TermAgentField>>,
        more: u32,
    },
    Record {
        fields: Vec<TermAgentField>,
    },
    Empty,
}

// The newest text of an agent that is not its answer.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermAgentWords {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub at_unix: Option<i64>,
    pub text: String,
}

// Hand-written Debug forms: counts and states. The derived ones would put
// requests, answers and commands into any log line or panic message.
impl fmt::Debug for TermAgentText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TermAgentText")
            .field("bytes", &self.text.len())
            .field("cut", &self.cut)
            .finish()
    }
}

impl fmt::Debug for TermAgentLater {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TermAgentLater")
            .field("at_unix", &self.at_unix)
            .field("bytes", &self.text.len())
            .field("cut", &self.cut)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for TermAgentDid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TermAgentDid")
            .field("steps", &self.steps)
            .field("groups", &self.groups)
            .finish()
    }
}

impl fmt::Debug for TermAgentStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TermAgentStep")
            .field("n", &self.n)
            .field("at_unix", &self.at_unix)
            .field("result", &self.result)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for TermAgentGave {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TermAgentGave")
            .field("at_unix", &self.at_unix)
            .field("times", &self.times)
            .field("worked_on", &self.worked_on)
            .field("text_bytes", &self.text.as_ref().map(String::len))
            .field("fields", &self.fields.as_ref().map(Vec::len))
            .field("cut", &self.cut)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for TermAgentField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TermAgentField")
            .field("value", &self.value)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for TermAgentValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text { text } => write!(f, "Text({} bytes)", text.len()),
            Self::Flag { .. } => f.write_str("Flag"),
            Self::Number { .. } => f.write_str("Number"),
            Self::List { items, more } => write!(f, "List({} + {more})", items.len()),
            Self::Records { records, more } => write!(f, "Records({} + {more})", records.len()),
            Self::Record { fields } => write!(f, "Record({})", fields.len()),
            Self::Empty => f.write_str("Empty"),
        }
    }
}

impl fmt::Debug for TermAgentWords {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TermAgentWords")
            .field("at_unix", &self.at_unix)
            .field("bytes", &self.text.len())
            .finish()
    }
}

// ---------------------------------------------------------------------------
// Texts

/// A text of the harness as it may be kept and sent.
#[derive(Clone, PartialEq, Eq)]
pub struct Clean {
    pub text: String,
    /// `text` is shorter than the whole.
    pub cut: bool,
    /// The length of the whole, in characters.
    pub chars: usize,
}

impl fmt::Debug for Clean {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Clean")
            .field("chars", &self.chars)
            .field("cut", &self.cut)
            .finish_non_exhaustive()
    }
}

/// `text` without secrets, then without the characters `visible` drops. `None`:
/// the scrub could not give it back, and it must not be used.
fn scrubbed(text: &str, visible: impl Fn(&str) -> String) -> Option<String> {
    let (text, _) = scrub_text(text)?;
    let shown = visible(&text);
    if shown == text {
        return Some(shown);
    }
    // An invisible character can hide a secret from the scrub, and without it
    // the secret is whole again.
    Some(scrub_text(&shown)?.0)
}

fn head(text: &str, max: usize) -> &str {
    match text.char_indices().nth(max) {
        Some((at, _)) => &text[..at],
        None => text,
    }
}

/// A text of several lines as it may be kept: secrets removed from the whole of
/// it, then without control, invisible and reordering characters except line
/// breaks and tabs, and only then cut to `max` characters. `None` when nothing
/// is left of it.
pub fn clean_text(text: &str, max: usize) -> Option<Clean> {
    let shown = |c: &char| matches!(c, '\n' | '\t') || !(c.is_control() || is_format_char(*c));
    let whole = scrubbed(text, |t| t.chars().filter(shown).collect())?;
    let whole = whole.trim();
    if whole.is_empty() {
        return None;
    }
    let chars = whole.chars().count();
    Some(Clean {
        text: head(whole, max).to_string(),
        cut: chars > max,
        chars,
    })
}

/// The same for a text of one line: each run of control characters is a space.
pub fn clean_line(text: &str, max: usize) -> Option<String> {
    let line = scrubbed(text, one_line)?;
    let line = head(line.trim(), max);
    (!line.is_empty()).then(|| line.to_string())
}

/// How a line of a text begins: a heading, an entry of a list, a row of a
/// table. The length of that mark.
fn mark_len(line: &str) -> Option<usize> {
    let hashes = line.len() - line.trim_start_matches('#').len();
    if (1..=6).contains(&hashes) && line[hashes..].starts_with([' ', '\t']) {
        return Some(hashes);
    }
    if line.starts_with('|') {
        return Some(1);
    }
    let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let bullet = match line[digits..].chars().next() {
        Some('.' | ')') if (1..=3).contains(&digits) => digits + 1,
        Some('-' | '*' | '+') if digits == 0 => 1,
        _ => return None,
    };
    let rest = &line[bullet..];
    (rest.is_empty() || rest.starts_with([' ', '\t'])).then_some(bullet)
}

/// The plain paragraphs of a text, each on one line: headings, lists, tables
/// and code are passed over.
fn paragraphs(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut now = String::new();
    // Inside a code fence, and inside an entry of a list, whose further lines
    // have no mark of their own.
    let (mut code, mut entry) = (false, false);
    for line in text.lines() {
        let line = line.trim();
        let fence = line.starts_with("```") || line.starts_with("~~~");
        let marked = fence || code || mark_len(line).is_some();
        if fence {
            code = !code;
        }
        // A ruler says no more than an empty line.
        if marked || !line.contains(char::is_alphanumeric) {
            entry = marked && !fence && !code && !line.starts_with(['#', '|']);
            if !now.is_empty() {
                found.push(std::mem::take(&mut now));
            }
        } else if !entry {
            for word in line.split_whitespace() {
                if !now.is_empty() {
                    now.push(' ');
                }
                now.push_str(word);
            }
        }
    }
    if !now.is_empty() {
        found.push(now);
    }
    found.retain(|p| p.contains(char::is_alphabetic));
    found
}

/// The sentences of a paragraph: one ends at `.`, `!`, `?` or `:` before a
/// space or the end, with a closing quote or bracket between them or not.
fn sentences(paragraph: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut from = 0;
    let mut stop = false;
    for (at, c) in paragraph.char_indices() {
        if c == ' ' && stop {
            found.push(paragraph[from..at].trim());
            from = at;
        }
        stop = match c {
            '.' | '!' | '?' | ':' => true,
            '"' | '\'' | ')' | ']' | '*' | '_' | '`' | '\u{201d}' | '\u{2019}' => stop,
            _ => false,
        };
    }
    let rest = paragraph[from..].trim();
    if !rest.is_empty() {
        found.push(rest);
    }
    found
}

/// `line` cut at a word, with an ellipsis, when it is longer than `max`.
fn at_a_word(line: &str, max: usize) -> String {
    if line.chars().count() <= max {
        return line.to_string();
    }
    let part = head(line, max.saturating_sub(1));
    let part = part.rfind(' ').map_or(part, |at| &part[..at]);
    format!("{}\u{2026}", part.trim_end())
}

fn leading(text: &str, max: usize, only_one: bool) -> Option<String> {
    let plain = paragraphs(text);
    // "You are ..." says who the agent is; what comes after it says what to do.
    let after = |p: &String| {
        let all = sentences(p);
        let from = all.iter().position(|s| !s.starts_with("You are "))?;
        Some(all[from..].join("\n"))
    };
    let chosen = plain
        .iter()
        .find_map(after)
        .or_else(|| plain.first().map(|p| sentences(p).join("\n")));
    let Some(chosen) = chosen else {
        // No plain paragraph: the first line that says anything, without its
        // mark.
        let line = text.lines().map(str::trim);
        let mut line = line.filter(|l| l.contains(char::is_alphabetic));
        let line = line.next()?;
        let line = line[mark_len(line).unwrap_or(0)..].trim_matches(['|', ' ', '\t']);
        return Some(at_a_word(line, max));
    };
    let mut all = chosen.lines();
    let mut out = at_a_word(all.next()?, max);
    for sentence in all.filter(|_| !only_one) {
        if out.chars().count() + 1 + sentence.chars().count() > max {
            break;
        }
        out.push(' ');
        out.push_str(sentence);
    }
    Some(out)
}

/// The first plain sentences of a text, whole ones, up to `max` characters.
/// `None` when the text has no letter in it. The text is clean already.
pub fn first_sentences(text: &str, max: usize) -> Option<String> {
    leading(text, max, false)
}

/// The first one alone.
fn first_sentence(text: &str, max: usize) -> Option<String> {
    leading(text, max, true)
}

/// One sentence that stands for a text as it is in the log.
pub fn said_in(text: &str, max: usize) -> Option<String> {
    let clean = clean_text(text, REQUEST_MAX)?;
    first_sentence(&clean.text, max).or_else(|| clean_line(&clean.text, max))
}

/// Whether an error is a usage limit, from its text: the harnesses name the
/// limit ("weekly limit", "usage limits"). The size of a context is a limit too
/// and is not meant.
pub fn is_usage_limit(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    // "You've hit your limit", or one named after a model.
    let hit = text.split_once("hit your ");
    let hit = hit.is_some_and(|(_, rest)| rest.contains("limit") && !rest.contains("context"));
    hit || [
        "usage limit",
        "rate limit",
        "session limit",
        "daily limit",
        "weekly limit",
        "monthly limit",
        "hour limit",
        "spend limit",
    ]
    .iter()
    .any(|words| text.contains(words))
}

/// The same for the error record of a Claude transcript with the text `said`:
/// Claude's own marks first.
pub fn is_claude_limit(record: &Value, said: &str) -> bool {
    text_at(record, "error") == Some("rate_limit")
        || text_at(record, "apiError") == Some("usage_limit_reached")
        || is_usage_limit(said)
}

/// The host of a URL, without a user name or a password before it.
pub fn host_of(url: &str) -> Option<&str> {
    let (_, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    (!host.is_empty()).then_some(host)
}

/// The files that the input of an omp edit opens: its lines `@@:open <path>`.
pub fn opened_files(input: &str) -> impl Iterator<Item = &str> {
    let paths = input.lines().filter_map(|l| l.strip_prefix("@@:open "));
    paths.map(str::trim).filter(|p| !p.is_empty())
}

fn text_at<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key)?.as_str()
}

fn is_true(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool) == Some(true)
}

fn hash_of(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Remember `key`, up to a limit; whether it was new.
fn remember(seen: &mut HashSet<u64>, key: u64, max: usize) -> bool {
    if seen.contains(&key) {
        return false;
    }
    if seen.len() < max {
        seen.insert(key);
    }
    true
}

// ---------------------------------------------------------------------------
// A structured answer

/// A JSON value that keeps the order of its fields. `serde_json::Value` does
/// not promise that: it depends on a feature that another crate of the same
/// build can switch on or leave off.
#[derive(Clone, Default, PartialEq)]
pub enum Node {
    #[default]
    Null,
    Flag(bool),
    Number(String),
    Text(String),
    List(Vec<Node>),
    Object(Vec<(String, Node)>),
}

impl fmt::Debug for Node {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Null => "Null",
            Self::Flag(_) => "Flag",
            Self::Number(_) => "Number",
            Self::Text(_) => "Text",
            Self::List(_) => "List",
            Self::Object(_) => "Object",
        })
    }
}

struct NodeVisitor;

impl<'de> Visitor<'de> for NodeVisitor {
    type Value = Node;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_unit<E>(self) -> Result<Node, E> {
        Ok(Node::Null)
    }

    fn visit_bool<E>(self, v: bool) -> Result<Node, E> {
        Ok(Node::Flag(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Node, E> {
        Ok(Node::Number(v.to_string()))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Node, E> {
        Ok(Node::Number(v.to_string()))
    }

    fn visit_f64<E>(self, v: f64) -> Result<Node, E> {
        let number = serde_json::Number::from_f64(v);
        Ok(number.map_or(Node::Null, |n| Node::Number(n.to_string())))
    }

    fn visit_str<E>(self, v: &str) -> Result<Node, E> {
        Ok(Node::Text(v.to_string()))
    }

    fn visit_string<E>(self, v: String) -> Result<Node, E> {
        Ok(Node::Text(v))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Node, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element()? {
            items.push(item);
        }
        Ok(Node::List(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Node, A::Error> {
        let mut fields = Vec::new();
        while let Some(field) = map.next_entry()? {
            fields.push(field);
        }
        Ok(Node::Object(fields))
    }
}

impl<'de> Deserialize<'de> for Node {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(NodeVisitor)
    }
}

/// The keys that say the most about a structured answer, best first.
const LEADING_KEYS: [&str; 6] = ["summary", "verdict", "result", "message", "answer", "title"];

impl Node {
    pub fn get(&self, key: &str) -> Option<&Node> {
        let Self::Object(fields) = self else {
            return None;
        };
        // The last of two fields with one name wins, as everywhere.
        fields.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    fn at(&self, index: usize) -> Option<&Node> {
        let Self::List(items) = self else {
            return None;
        };
        items.get(index)
    }

    /// Its JSON without spaces, in the order of the fields.
    fn json(&self, out: &mut String) {
        let quoted = |s: &str| serde_json::Value::from(s).to_string();
        match self {
            Self::Null => out.push_str("null"),
            Self::Flag(on) => out.push_str(if *on { "true" } else { "false" }),
            Self::Number(n) => out.push_str(n),
            Self::Text(t) => out.push_str(&quoted(t)),
            Self::List(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    item.json(out);
                }
                out.push(']');
            }
            Self::Object(fields) => {
                out.push('{');
                for (i, (key, value)) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&quoted(key));
                    out.push(':');
                    value.json(out);
                }
                out.push('}');
            }
        }
    }

    fn to_json(&self) -> String {
        let mut out = String::new();
        self.json(&mut out);
        out
    }

    /// The text of an answer that is a text, or one text under one name.
    fn as_plain(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            Self::Object(fields) => match fields.as_slice() {
                [(_, Self::Text(text))] => Some(text),
                _ => None,
            },
            _ => None,
        }
    }

    /// One sentence that stands for the whole: of the text, or of the field that
    /// says the most, else how many fields there are.
    pub fn said(&self, max: usize) -> Option<String> {
        if let Some(text) = self.as_plain() {
            return said_in(text, max);
        }
        let Self::Object(fields) = self else {
            return None;
        };
        let text_of = |v: &Node| match v {
            Self::Text(text) => said_in(text, max),
            _ => None,
        };
        let named = LEADING_KEYS.iter().find_map(|k| text_of(self.get(k)?));
        let spaced = |(_, v): &(String, Node)| match v {
            Self::Text(text) if text.trim().contains(char::is_whitespace) => text_of(v),
            _ => None,
        };
        named
            .or_else(|| fields.iter().find_map(spaced))
            .or(match fields.len() {
                0 => None,
                1 => Some("1 field".to_string()),
                n => Some(format!("{n} fields")),
            })
    }

    fn texts<'a>(&'a self, out: &mut Vec<&'a str>, enough: usize) {
        if out.len() >= enough {
            return;
        }
        match self {
            Self::Text(text) if text.chars().nth(MARK_FROM - 1).is_some() => out.push(text),
            Self::List(items) => items.iter().for_each(|v| v.texts(out, enough)),
            Self::Object(fields) => fields.iter().for_each(|(_, v)| v.texts(out, enough)),
            _ => {}
        }
    }

    /// Up to three pieces of the result by which it is found again where it
    /// stands word for word in another text, for [`reduced`] texts.
    pub fn marks(&self) -> Vec<String> {
        let mut texts = Vec::new();
        self.texts(&mut texts, MARKS_KEPT);
        let marks = texts.into_iter().map(|t| {
            // A piece is enough to read of a long text: what is dropped from it
            // is a small part.
            let mark = reduced(head(t, MARK_MAX * 20));
            head(&mark, MARK_MAX).to_string()
        });
        marks.filter(|m| m.chars().count() >= MARK_MIN).collect()
    }
}

const MARKS_KEPT: usize = 3;
/// A text shorter than this can be the same by chance.
const MARK_FROM: usize = 60;
const MARK_MAX: usize = 80;
/// So can one that is nearly all white space.
const MARK_MIN: usize = 40;

/// `text` without what changes when it is quoted, as it is or as escaped JSON:
/// white space, quotes, backslashes, and the letter of an escaped line break or
/// tab. Both sides of a comparison are reduced in this one way.
pub fn reduced(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut escaped = false;
    for c in text.chars() {
        let letter = escaped && matches!(c, 'n' | 'r' | 't');
        escaped = c == '\\';
        let drop = escaped || letter || c == '"' || c.is_whitespace() || c.is_control();
        if !drop && !is_format_char(c) {
            out.push(c);
        }
    }
    out
}

/// The name of a field as words.
fn label_of(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    let mut before = ' ';
    for c in name.chars() {
        let gap = matches!(c, '_' | '-' | ' ');
        let hump = c.is_uppercase() && (before.is_lowercase() || before.is_ascii_digit());
        if (gap || hump) && !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
        if !gap {
            if out.is_empty() {
                out.extend(c.to_uppercase());
            } else {
                out.push(c);
            }
        }
        before = c;
    }
    out.trim_end().to_string()
}

/// Turns a structured answer into fields, within the limits.
struct Shaper {
    /// How many characters the answer may still have.
    left: usize,
    cut: bool,
}

impl Shaper {
    fn spend(&mut self, chars: usize) {
        self.left = self.left.saturating_sub(chars);
    }

    /// `Err`: this text is left out. `Ok(None)`: there is nothing in it.
    fn text(&mut self, text: &str) -> Result<Option<String>, ()> {
        if text.trim().is_empty() {
            return Ok(None);
        }
        let max = VALUE_MAX.min(self.left);
        let clean = clean_text(text, max);
        if max == 0 || (clean.is_none() && scrub_text(text).is_none()) {
            self.cut = true;
            return Err(());
        }
        let Some(clean) = clean else {
            return Ok(None);
        };
        self.cut |= clean.cut;
        self.spend(clean.chars.min(max));
        Ok(Some(clean.text))
    }

    fn fields(&mut self, object: &[(String, Node)], depth: usize) -> Vec<TermAgentField> {
        let mut out = Vec::new();
        for (at, (name, value)) in object.iter().enumerate() {
            if at >= FIELDS_MAX || self.left == 0 {
                self.cut = true;
                break;
            }
            let name = clean_line(name, NAME_MAX).unwrap_or_default();
            self.spend(name.chars().count());
            if let Some(value) = self.value(value, depth) {
                let label = label_of(&name);
                out.push(TermAgentField { name, label, value });
            }
        }
        out
    }

    fn value(&mut self, node: &Node, depth: usize) -> Option<TermAgentValue> {
        let is_item = |n: &Node| matches!(n, Node::Text(_) | Node::Number(_) | Node::Flag(_));
        Some(match node {
            Node::Null => TermAgentValue::Empty,
            Node::Flag(on) => {
                self.spend(5);
                TermAgentValue::Flag { on: *on }
            }
            Node::Number(n) => {
                self.spend(n.len());
                TermAgentValue::Number { text: n.clone() }
            }
            Node::Text(text) => match self.text(text).ok()? {
                Some(text) => TermAgentValue::Text { text },
                None => TermAgentValue::Empty,
            },
            Node::List(items) if items.is_empty() => TermAgentValue::Empty,
            Node::Object(fields) if fields.is_empty() => TermAgentValue::Empty,
            Node::List(items) if items.iter().all(is_item) => self.list(items),
            // Too deep to be read as fields.
            Node::List(_) | Node::Object(_) if depth >= DEPTH_MAX => {
                let text = self.text(&node.to_json()).ok()?.unwrap_or_default();
                TermAgentValue::Text { text }
            }
            Node::Object(fields) => TermAgentValue::Record {
                fields: self.fields(fields, depth + 1),
            },
            Node::List(items) => self.records(items, depth),
        })
    }

    fn list(&mut self, list: &[Node]) -> TermAgentValue {
        let mut items = Vec::new();
        for item in list.iter().take(ITEMS_MAX) {
            let item = match item {
                Node::Text(text) => match self.text(text) {
                    Ok(text) => text.unwrap_or_default(),
                    Err(()) => break,
                },
                Node::Flag(on) => on.to_string(),
                Node::Number(n) => n.clone(),
                _ => continue,
            };
            self.spend(1);
            items.push(item);
        }
        let more = (list.len() - items.len()) as u32;
        self.cut |= more > 0;
        TermAgentValue::List { items, more }
    }

    fn records(&mut self, list: &[Node], depth: usize) -> TermAgentValue {
        let mut records = Vec::new();
        for item in list.iter().take(RECORDS_MAX) {
            if self.left == 0 {
                break;
            }
            self.spend(1);
            records.push(match item {
                Node::Object(fields) => self.fields(fields, depth + 1),
                other => {
                    let value = self.value(other, depth + 1);
                    let one = value.map(|value| TermAgentField {
                        name: String::new(),
                        label: String::new(),
                        value,
                    });
                    one.into_iter().collect()
                }
            });
        }
        let more = (list.len() - records.len()) as u32;
        self.cut |= more > 0;
        TermAgentValue::Records { records, more }
    }
}

/// What an agent handed back, ready to be sent.
#[derive(Clone)]
struct Body {
    first: String,
    text: Option<String>,
    fields: Option<Vec<TermAgentField>>,
    cut: bool,
}

impl Body {
    fn of_text(text: &str) -> Option<Self> {
        let clean = clean_text(text, ANSWER_MAX)?;
        let first = first_sentence(&clean.text, FIRST_MAX);
        let first = first.or_else(|| clean_line(&clean.text, FIRST_MAX));
        Some(Self {
            first: first.unwrap_or_default(),
            text: Some(clean.text),
            fields: None,
            cut: clean.cut,
        })
    }

    fn of_node(node: &Node) -> Option<Self> {
        if let Some(text) = node.as_plain() {
            return Self::of_text(text);
        }
        let Node::Object(object) = node else {
            return Self::of_text(&node.to_json());
        };
        let mut shaper = Shaper {
            left: ANSWER_MAX,
            cut: false,
        };
        let fields = shaper.fields(object, 1);
        Some(Self {
            first: node
                .said(FIRST_MAX)
                .unwrap_or_else(|| "0 fields".to_string()),
            text: None,
            fields: Some(fields),
            cut: shaper.cut,
        })
    }
}

// ---------------------------------------------------------------------------
// The steps

impl TermAgentStepKind {
    /// The groups in their order.
    pub const ALL: [Self; 10] = [
        Self::Changed,
        Self::Check,
        Self::Commit,
        Self::Pull,
        Self::Read,
        Self::Look,
        Self::Web,
        Self::Agent,
        Self::Command,
        Self::Other,
    ];

    /// The kind of that name on the wire.
    pub fn named(word: &str) -> Option<Self> {
        serde_json::from_value(Value::from(word)).ok()
    }
}

/// The kinds of one step: a command can have several.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Kinds(u16);

impl Kinds {
    fn one(kind: TermAgentStepKind) -> Self {
        Self(1 << kind as u16)
    }

    fn has(self, kind: TermAgentStepKind) -> bool {
        self.0 & Self::one(kind).0 != 0
    }

    fn add(&mut self, kind: TermAgentStepKind) {
        self.0 |= Self::one(kind).0;
    }
}

#[derive(Clone, Copy, Default)]
struct Tally {
    calls: u32,
    failed: u32,
}

/// The message of a `git commit` in a command.
struct Commit {
    subject: Option<String>,
    /// The same command prints the log after it, so its output can begin a line
    /// with the new id.
    shows_log: bool,
}

/// A tool call that waits for its result or, sent to the background, for its
/// end.
struct Call {
    id: String,
    /// The number of its step; 0 for an answer.
    n: u32,
    message: u64,
    kinds: Kinds,
    /// The files of an edit or a read.
    paths: Vec<String>,
    /// `paths` is the call's own argument.
    path_given: bool,
    check: Option<CheckRun>,
    commit: Option<Commit>,
    /// It runs `gh pr create`.
    creates_pull: bool,
    /// omp's `wait`: its result says how background commands ended.
    waits: bool,
    answer: Option<Body>,
    /// The background task it went on as.
    job: Option<String>,
}

/// One step as it is kept.
struct Kept {
    n: u32,
    at: Option<i64>,
    tool: String,
    target: Option<String>,
    message: u64,
    kinds: Kinds,
    /// How the call ended.
    result: Option<TermAgentStepResult>,
    /// How its check ended.
    check: Option<TermAgentStepResult>,
    /// It goes on in the background.
    in_background: bool,
    failure: Option<String>,
    commit: Option<String>,
    pull: Option<String>,
}

struct Answer {
    tick: u64,
    message: u64,
    at: Option<i64>,
    times: u32,
    body: Body,
}

struct Said {
    message: u64,
    at: Option<i64>,
    text: String,
}

/// The error an agent stopped on.
#[derive(Clone, PartialEq, Eq)]
pub struct Trouble {
    pub limit: bool,
    pub at_unix: Option<i64>,
    pub text: Option<String>,
}

impl fmt::Debug for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Trouble")
            .field("limit", &self.limit)
            .field("at_unix", &self.at_unix)
            .finish_non_exhaustive()
    }
}

/// Everything after the request.
#[derive(Default)]
struct Work {
    steps: u32,
    /// The newest [`STEPS_KEPT`], their numbers without a gap.
    kept: VecDeque<Kept>,
    tallies: [Tally; TermAgentStepKind::ALL.len()],
    changed: HashSet<u64>,
    read: HashSet<u64>,
    commits: u32,
    pulls: Vec<OpenedPull>,
    open: VecDeque<Call>,
    jobs: VecDeque<Call>,
    /// The last answer that was handed over with a call, and the last that was
    /// a message. The first one counts when there are both.
    handed: Option<Answer>,
    told: Option<Answer>,
    /// The texts of the two newest messages that have one: the newest can be the
    /// answer.
    said: VecDeque<Said>,
    /// When the agent last did or was told something.
    acted: u64,
    trouble: Option<Trouble>,
}

/// The assistant message that is being read. Claude writes one message in
/// several records with one id.
#[derive(Default)]
struct Message {
    no: u64,
    id: Option<String>,
    text: String,
    called: bool,
}

/// The fold over one agent's transcript.
#[derive(Default)]
pub struct AgentAbout {
    omp: Option<OmpTailTranslator>,
    /// The request was found. Without a text in `request` it cannot be shown.
    asked: bool,
    request: Option<Clean>,
    operator: Option<Clean>,
    context: Option<Clean>,
    /// omp: the first user message was seen; the session's head has it too.
    first_user: bool,
    later: VecDeque<TermAgentLater>,
    later_more: u32,
    later_seen: HashSet<u64>,
    calls_seen: HashSet<u64>,
    message: Message,
    clock: u64,
    work: Work,
}

impl fmt::Debug for AgentAbout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentAbout")
            .field("omp", &self.omp.is_some())
            .field("request", &self.request)
            .field("later", &self.later.len())
            .field("steps", &self.work.steps)
            .field("answered", &self.answer().map(|a| a.times))
            .field("trouble", &self.work.trouble)
            .finish_non_exhaustive()
    }
}

/// The type of a record, without the rest of it.
#[derive(Deserialize)]
struct RecordHead {
    #[serde(rename = "type", default)]
    kind: Value,
}

/// How a message of Claude's workflow harness is framed.
enum Framed<'a> {
    /// The operator's own words.
    Operator(String),
    /// The task.
    Task(String),
    /// No such frame: the text as it is.
    Plain(&'a str),
}

/// Take the frame of Claude's workflow harness off: a label in brackets, more
/// words of the harness up to the end of the line, then the body with every line
/// two spaces in. Only the LABEL decides: the words after the one of the user
/// request name the computed task too.
fn unframed(text: &str) -> Framed<'_> {
    let split = text
        .starts_with('[')
        .then(|| text.split_once(']'))
        .flatten()
        .zip(text.split_once('\n'));
    let Some(((label, _), (_, body))) = split else {
        return Framed::Plain(text);
    };
    let label = label.replace(['\u{2014}', '\u{2013}'], "-");
    let is_operator = match label.as_str() {
        "[Workflow harness - user request" => true,
        "[Workflow harness - computed task" => false,
        _ => return Framed::Plain(text),
    };
    let mut lines = Vec::new();
    for line in body.strip_suffix('\n').unwrap_or(body).split('\n') {
        let Some(line) = line.strip_prefix("  ") else {
            return Framed::Plain(text);
        };
        lines.push(line);
    }
    let body = lines.join("\n");
    if is_operator {
        Framed::Operator(body)
    } else {
        Framed::Task(body)
    }
}

/// The directive of a forked agent, out of the harness's words around it.
fn directive(text: &str) -> &str {
    let Some(rest) = text.trim_start().strip_prefix("<fork-boilerplate>") else {
        return text;
    };
    let rest = rest
        .split_once("</fork-boilerplate>")
        .map_or("", |(_, r)| r);
    let rest = rest.trim_start();
    rest.strip_prefix("Your directive: ").unwrap_or(rest)
}

/// The messages in an omp user record that broke off a wait: each stands in an
/// element of its own, with who sent it.
fn interruptions(text: &str) -> Vec<(Option<&str>, &str)> {
    let mut found = Vec::new();
    for part in text.split("<irc ").skip(1) {
        let Some((head, rest)) = part.split_once('>') else {
            continue;
        };
        let body = rest.split_once("</irc>").map_or(rest, |(b, _)| b);
        let from = head
            .split_once("from=\"")
            .and_then(|(_, r)| r.split_once('"'));
        found.push((from.map(|(name, _)| name), body));
    }
    found
}

/// The input of the call at `index` in an assistant record. From the line and
/// not from the parsed record: only so its fields keep their order.
fn call_input(line: &str, index: usize) -> Option<Node> {
    let node: Node = serde_json::from_str(line).ok()?;
    let content = node.get("message")?.get("content")?;
    content.at(index)?.get("input").cloned()
}

/// One sentence of the answer that the call `name` at `index` of an assistant
/// record hands over; `None` for a call that hands over none.
pub fn said_by_call(line: &str, index: usize, name: &str, max: usize) -> Option<String> {
    match name {
        STRUCTURED => call_input(line, index)?.said(max),
        HANDBACK => match call_input(line, index)?.get("message")? {
            Node::Text(text) => said_in(text, max),
            _ => None,
        },
        _ => None,
    }
}

/// The text blocks of a message; its content can be a plain text too.
fn message_text(message: &Value) -> String {
    match message.get("content") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(blocks)) => {
            let texts = blocks
                .iter()
                .filter(|b| text_at(b, "type") == Some("text"))
                .filter_map(|b| text_at(b, "text"));
            texts.collect::<Vec<_>>().join("\n")
        }
        _ => String::new(),
    }
}

/// A path without the lines that omp reads of it: `:raw`, `:1-40`, `:3,7+2`.
fn without_selector(path: &str) -> &str {
    let mut path = path;
    while let Some((before, last)) = path.rsplit_once(':') {
        let lines = |b: u8| b.is_ascii_digit() || matches!(b, b'-' | b',' | b'+');
        let selects = last == "raw" || (!last.is_empty() && last.bytes().all(lines));
        if !selects || before.is_empty() {
            break;
        }
        path = before;
    }
    path
}

fn several(paths: &[String]) -> Option<String> {
    let first = paths.first()?;
    let more = paths.len() - 1;
    Some(if more == 0 {
        first.clone()
    } else {
        format!("{first} and {more} more")
    })
}

/// The file names in the result of an omp edit.
fn edited_files(details: &Value) -> Vec<String> {
    if let Some(path) = text_at(details, "path") {
        return vec![path.to_string()];
    }
    let each = details.get("perFileResults").and_then(Value::as_array);
    let done = each
        .into_iter()
        .flatten()
        .filter(|f| !is_true(f, "isError"));
    let mut files: Vec<String> = Vec::new();
    for path in done.filter_map(|f| text_at(f, "path")) {
        if !files.iter().any(|f| f == path) {
            files.push(path.to_string());
        }
    }
    files
}

static MESSAGE_FLAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:^|\s)(?:(-[A-Za-z]*m|--message)|(-[A-Za-z]*F|--file))(?:[=\s"']|$)"#)
        .expect("valid regex")
});

fn is_commit_id(word: &str) -> bool {
    let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    (7..=40).contains(&word.len()) && word.bytes().all(hex)
}

/// The `git commit` in a command, if there is one. A here-document stays inside
/// its part of the command, so words in it are no command.
fn commit_in(cmd: &str) -> Option<Commit> {
    let segs = checks::split_command(cmd);
    let runs = |seg: &str| -> Option<(usize, String)> {
        let words = checks::strip_wrappers(seg);
        let at = checks::git_words(&words)?;
        Some((at, words.get(at)?.clone()))
    };
    let parts: Vec<_> = segs.iter().map(|(seg, _)| runs(seg)).collect();
    let is = |part: &Option<(usize, String)>, names: &[&str]| {
        part.as_ref()
            .is_some_and(|(_, w)| names.contains(&w.as_str()))
    };
    let at = parts.iter().position(|p| is(p, &["commit"]))?;
    let seg = segs[at].0.as_str();
    let (words_before, _) = parts[at].as_ref()?;
    // Where its arguments begin: after the word that has as many before it.
    let after = seg.match_indices("commit").find_map(|(i, word)| {
        let after = &seg[i + word.len()..];
        let whole = after.is_empty() || after.starts_with(char::is_whitespace);
        let nth = checks::strip_wrappers(&seg[..i]).len();
        (whole && nth == *words_before).then_some(after)
    });
    let subject = after.and_then(|after| {
        let found = MESSAGE_FLAG.captures(after)?;
        // The part itself holds its here-document; another one before it in the
        // command must not be taken for the message.
        if let Some(flag) = found.get(1) {
            let rest = after[flag.end()..].trim_start_matches('=');
            return super::extract_commit_message(&format!("-m{rest}"), seg)?;
        }
        // From a file: only a here-document says what is in it.
        let rest = &after[found.get(2)?.end()..];
        super::extract_heredoc_subject(rest.lines().next()?, seg)
    });
    let subject = subject.and_then(|s| s.lines().next().map(str::to_string));
    Some(Commit {
        subject,
        shows_log: parts[at + 1..].iter().any(|p| is(p, &["log", "rev-parse"])),
    })
}

impl Commit {
    /// The subject, with the short id before it when the output shows one. No
    /// other word of the output is taken for an id.
    fn note(&self, output: &str) -> Option<String> {
        let mut id = None;
        let mut subject = self.subject.clone();
        for line in output.lines().map(str::trim) {
            // git's own line: `[branch id] subject`.
            let own = line.strip_prefix('[').and_then(|l| l.split_once(']'));
            if let Some((inside, said)) = own {
                let mut words = inside.split_whitespace().rev();
                let last = words.next().filter(|w| is_commit_id(w));
                if let Some(word) = last.filter(|_| words.next().is_some()) {
                    id = Some(word);
                    let said = Some(said.trim()).filter(|s| !s.is_empty());
                    subject = subject.or_else(|| said.map(str::to_string));
                    break;
                }
            }
            if self.shows_log && id.is_none() {
                id = line.split_whitespace().next().filter(|w| is_commit_id(w));
            }
        }
        let words: Vec<&str> = id.into_iter().chain(subject.as_deref()).collect();
        clean_line(&words.join(" "), NOTE_MAX)
    }
}

/// What a call is, before anything is known of its result.
#[derive(Default)]
struct Found {
    kinds: Kinds,
    target: Option<String>,
    paths: Vec<String>,
    path_given: bool,
    check: Option<checks::Classified>,
    commit: Option<Commit>,
    creates_pull: bool,
}

impl Found {
    fn new(kind: TermAgentStepKind, target: Option<&str>) -> Self {
        Self {
            kinds: Kinds::one(kind),
            target: target.map(str::to_string),
            ..Self::default()
        }
    }

    fn of(tool: &str, block: &Value, omp: bool) -> Self {
        use TermAgentStepKind as Kind;
        let empty = Value::Null;
        let input = block.get("input").unwrap_or(&empty);
        let text = |keys: &[&str]| {
            keys.iter()
                .filter_map(|k| text_at(input, k))
                .find(|t| !t.trim().is_empty())
        };
        let path = text(&["file_path", "notebook_path", "path"]);
        match tool.to_ascii_lowercase().as_str() {
            "edit" | "multiedit" | "write" | "notebookedit" => {
                let given = path.map(|p| vec![p.to_string()]);
                let path_given = given.is_some();
                let paths = given.unwrap_or_else(|| {
                    let input = text(&["input"]).unwrap_or_default();
                    let mut files: Vec<String> = Vec::new();
                    for file in opened_files(input) {
                        if !files.iter().any(|f| f == file) {
                            files.push(file.to_string());
                        }
                    }
                    files
                });
                // omp writes to things that are no file by an address.
                let no_file = path.is_some_and(|p| p.contains("://"));
                let kind = if no_file { Kind::Other } else { Kind::Changed };
                Self {
                    target: several(&paths),
                    paths: if no_file { Vec::new() } else { paths },
                    path_given,
                    ..Self::new(kind, None)
                }
            }
            "read" => {
                let Some(path) = path else {
                    return Self::new(Kind::Read, None);
                };
                if path.starts_with("http://") || path.starts_with("https://") {
                    return Self::new(Kind::Web, host_of(path));
                }
                if path.contains("://") {
                    return Self::new(Kind::Look, Some(path));
                }
                let file = if omp { without_selector(path) } else { path };
                Self {
                    paths: vec![file.to_string()],
                    path_given: true,
                    ..Self::new(Kind::Read, Some(path))
                }
            }
            "grep" | "glob" | "ls" | "find" => {
                Self::new(Kind::Look, text(&["pattern", "query"]).or(path))
            }
            "webfetch" | "web_fetch" => Self::new(Kind::Web, text(&["url"]).and_then(host_of)),
            "websearch" | "web_search" => Self::new(Kind::Web, text(&["query"])),
            "agent" | "task" => Self::new(Kind::Agent, text(&["description", "i"])),
            "bash" | "powershell" => {
                let cmd = text(&["command"]).unwrap_or_default();
                let target = text(&["description", "i", "command"]);
                let mut found = Self {
                    check: checks::classify_command(cmd),
                    commit: commit_in(cmd),
                    creates_pull: checks::creates_pull(block),
                    ..Self::new(Kind::Command, target)
                };
                let mut kinds = Kinds::default();
                if found.check.is_some() {
                    kinds.add(Kind::Check);
                }
                if found.commit.is_some() {
                    kinds.add(Kind::Commit);
                }
                if kinds != Kinds::default() {
                    found.kinds = kinds;
                } else if checks::only_looks(cmd) {
                    found.kinds = Kinds::one(Kind::Look);
                }
                found
            }
            // omp runs code in a tool of its own.
            "eval" => {
                let code = text(&["code"]);
                let line = code.and_then(|c| c.lines().find(|l| !l.trim().is_empty()));
                Self {
                    creates_pull: checks::creates_pull(block),
                    ..Self::new(Kind::Command, text(&["title", "i"]).or(line))
                }
            }
            _ => Self::new(Kind::Other, None),
        }
    }
}

/// The line of a failed call's output that says what failed.
fn failure_line(output: &str) -> Option<String> {
    let output = output.trim_start();
    let output = output.strip_prefix("<tool_use_error>").unwrap_or(output);
    let line = output.lines().find(|l| !l.trim().is_empty())?;
    let line = line.trim_end();
    clean_line(
        line.strip_suffix("</tool_use_error>").unwrap_or(line),
        NOTE_MAX,
    )
}

fn of_outcome(outcome: Outcome) -> TermAgentStepResult {
    match outcome {
        Outcome::Pass => TermAgentStepResult::Ok,
        Outcome::Fail => TermAgentStepResult::Failed,
        Outcome::Unknown => TermAgentStepResult::Unclear,
    }
}

/// How a job of omp ended; `None` while it runs.
fn job_note(job: &Value) -> Option<Notification> {
    let code = job.get("exitCode").and_then(Value::as_i64);
    let code = code.and_then(|c| i32::try_from(c).ok());
    match text_at(job, "status")? {
        "completed" => Some(Notification::Completed(code)),
        "failed" => Some(Notification::Failed(code)),
        "cancelled" => Some(Notification::Stopped),
        _ => None,
    }
}

impl Work {
    fn tally(&mut self, kind: TermAgentStepKind) -> &mut Tally {
        &mut self.tallies[kind as usize]
    }

    fn kept(&mut self, n: u32) -> Option<&mut Kept> {
        let first = self.kept.front()?.n;
        self.kept.get_mut(n.checked_sub(first)? as usize)
    }

    /// The call turns out to be of another kind.
    fn move_kind(&mut self, call: &mut Call, from: TermAgentStepKind, to: TermAgentStepKind) {
        if call.kinds == Kinds::one(from) {
            call.kinds = Kinds::default();
            let tally = self.tally(from);
            tally.calls = tally.calls.saturating_sub(1);
        }
        if !call.kinds.has(to) {
            call.kinds.add(to);
            self.tally(to).calls += 1;
        }
        let kinds = call.kinds;
        if let Some(kept) = self.kept(call.n) {
            kept.kinds = kinds;
        }
    }

    /// The call is over: count what it did.
    fn settle(
        &mut self,
        mut call: Call,
        result: TermAgentStepResult,
        output: Option<&str>,
        harness: &str,
    ) {
        use TermAgentStepKind as Kind;
        use TermAgentStepResult as Is;
        let check = call.check.as_ref();
        let check = check.map(|run| of_outcome(checks::resolve(run, harness).outcome));
        let mut pull = None;
        if call.creates_pull && result == Is::Ok {
            let opened = checks::opened_pulls(output.unwrap_or_default());
            if let Some(first) = opened.first() {
                pull = Some(format!("#{} opened", first.number));
                self.move_kind(&mut call, Kind::Command, Kind::Pull);
            }
            for opened in opened {
                if self.pulls.len() < PULLS_MAX && !self.pulls.contains(&opened) {
                    self.pulls.push(opened);
                }
            }
        }
        for kind in Kind::ALL.into_iter().filter(|k| call.kinds.has(*k)) {
            let ended = if kind == Kind::Check {
                check
            } else {
                Some(result)
            };
            if ended == Some(Is::Failed) {
                self.tally(kind).failed += 1;
            }
        }
        let mut commit = None;
        if result == Is::Ok {
            let files = if call.kinds.has(Kind::Changed) {
                &mut self.changed
            } else {
                &mut self.read
            };
            for path in &call.paths {
                remember(files, hash_of(path), PATHS_MAX);
            }
            if let Some(made) = &call.commit {
                self.commits += 1;
                commit = made.note(output.unwrap_or_default());
            }
        }
        let failed = result == Is::Failed || check == Some(Is::Failed);
        let failure = output.filter(|_| failed).and_then(failure_line);
        if let Some(kept) = self.kept(call.n) {
            kept.result = Some(result);
            kept.check = check;
            kept.in_background = false;
            kept.failure = failure;
            kept.commit = commit;
            kept.pull = pull;
        }
    }

    /// A background command ended: the one started by the call `call_id`, or
    /// the one that went on as `task`.
    fn job_ended(
        &mut self,
        call_id: Option<&str>,
        task: Option<&str>,
        note: Notification,
        harness: &str,
    ) {
        let by_id = |c: &Call| call_id == Some(c.id.as_str());
        let by_task = |c: &Call| task.is_some() && c.job.as_deref() == task;
        let at = self.jobs.iter().position(by_id);
        let at = at.or_else(|| self.jobs.iter().position(by_task));
        let Some(mut call) = at.and_then(|at| self.jobs.remove(at)) else {
            return;
        };
        if let Some(run) = &mut call.check {
            run.notification = Some(note);
        }
        let result = match note {
            Notification::Completed(None | Some(0)) => TermAgentStepResult::Ok,
            Notification::Completed(Some(_)) | Notification::Failed(_) => {
                TermAgentStepResult::Failed
            }
            Notification::Stopped => TermAgentStepResult::Unclear,
        };
        self.settle(call, result, None, harness);
    }

    /// How many different files a kind has: those of the calls that are done,
    /// and those that are being worked on now.
    fn files(&self, kind: TermAgentStepKind, message: u64) -> u32 {
        let done = if kind == TermAgentStepKind::Changed {
            &self.changed
        } else {
            &self.read
        };
        let now = self.open.iter().filter(|c| c.message == message);
        let now = now.filter(|c| c.kinds.has(kind)).flat_map(|c| &c.paths);
        let now: HashSet<u64> = now.map(hash_of).filter(|h| !done.contains(h)).collect();
        (done.len() + now.len()) as u32
    }
}

impl AgentAbout {
    /// A fold for one agent of a Claude session.
    pub fn claude() -> Self {
        Self::default()
    }

    /// A fold for one agent of the omp session `session_id` in `cwd`.
    pub fn omp(session_id: &str, cwd: &str) -> Self {
        Self {
            omp: Some(OmpTailTranslator::new(session_id, cwd)),
            ..Self::default()
        }
    }

    fn harness(&self) -> &'static str {
        if self.omp.is_some() {
            "omp"
        } else {
            "claude"
        }
    }

    /// Fold complete lines in. They went through the secrets scrub before.
    pub fn push(&mut self, lines: &str) {
        for line in lines.lines() {
            let Ok(head) = serde_json::from_str::<RecordHead>(line) else {
                continue;
            };
            let kind = head.kind.as_str().unwrap_or_default();
            if self.omp.is_some() {
                let told = ["session_init", "custom_message", "message"];
                if told.contains(&kind) {
                    self.omp_line(kind, line);
                }
            } else if kind == "assistant" || kind == "user" {
                if let Ok(record) = serde_json::from_str::<Value>(line) {
                    self.claude_record(&record, line);
                }
            }
        }
    }

    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    // --- the request and what came after it

    /// This is the task. What was read before it is not this agent's: the first
    /// call in the file of a fork belongs to the agent that started it.
    fn ask(&mut self, text: &str) {
        self.asked = true;
        self.request = clean_text(text, REQUEST_MAX);
        self.work = Work::default();
    }

    fn told_later(&mut self, text: &str, from: Option<&str>, at: Option<i64>) {
        let text = text.trim();
        if text.is_empty() || !remember(&mut self.later_seen, hash_of(text), SEEN_MAX) {
            return;
        }
        self.work.acted = self.tick();
        let Some(clean) = clean_text(text, LATER_MAX) else {
            return;
        };
        self.later.push_back(TermAgentLater {
            at_unix: at,
            from: from.and_then(|name| clean_line(name, FROM_MAX)),
            text: clean.text,
            cut: clean.cut,
        });
        if self.later.len() > LATER_KEPT {
            self.later.pop_front();
            self.later_more = self.later_more.saturating_add(1);
        }
    }

    // --- Claude

    fn claude_record(&mut self, record: &Value, line: &str) {
        let Some(message) = record.get("message") else {
            return;
        };
        let at = text_at(record, "timestamp").and_then(parse_iso_utc);
        if text_at(record, "type") == Some("user") {
            self.claude_user(record, message, at);
            return;
        }
        let id = text_at(message, "id");
        self.new_message(id);
        self.work.trouble = None;
        if is_true(record, "isApiErrorMessage") {
            let said = message_text(message);
            self.work.trouble = Some(Trouble {
                limit: is_claude_limit(record, &said),
                at_unix: at,
                text: clean_text(&said, TROUBLE_MAX).map(|c| c.text),
            });
            return;
        }
        // Words that the harness put there itself carry a name in angle
        // brackets for a model.
        if text_at(message, "model").is_some_and(|m| m.starts_with('<')) {
            return;
        }
        let ends = text_at(message, "stop_reason") == Some("end_turn");
        self.assistant(message, line, at, ends);
    }

    fn claude_user(&mut self, record: &Value, message: &Value, at: Option<i64>) {
        self.work.trouble = None;
        let results = results_of(message);
        // The record's typed result belongs to its one result block.
        let typed = record.get("toolUseResult").filter(|_| results.len() == 1);
        for block in results {
            let job = checks::background_task(typed);
            self.returned(block, typed, job, None, at);
        }
        let text = message_text(message);
        if text.contains("<task-notification>") {
            for told in checks::task_notes(&text) {
                let harness = self.harness();
                self.work
                    .job_ended(told.tool_use_id, told.task_id, told.note, harness);
            }
        }
        // Before `isMeta`, which these messages carry too.
        let origin = record.get("origin").and_then(|o| text_at(o, "kind"));
        if origin == Some("coordinator") {
            self.told_later(coordinated(&text), None, at);
            return;
        }
        if text.trim_start().starts_with(INTERRUPTED) {
            self.stopped();
            return;
        }
        let of_harness = is_true(record, "isMeta")
            || is_true(record, "isCompactSummary")
            || origin == Some("task-notification");
        if self.asked || of_harness || text.trim().is_empty() {
            return;
        }
        match unframed(&text) {
            Framed::Operator(body) => self.operator = clean_text(&body, OPERATOR_MAX),
            Framed::Task(body) => self.ask(&body),
            Framed::Plain(text) => self.ask(directive(text)),
        }
    }

    // --- omp

    /// One line of an omp transcript.
    ///
    /// Line by line, because the first piece that a fresh translator gets keeps
    /// only the branch that is live at the end of that piece: a bigger piece
    /// would give another result.
    ///
    /// Only messages of the agent and results of its tools go to the translator;
    /// everything else is read from the raw record or is not needed. A
    /// compaction in particular would come out as words of the agent. So a line
    /// that goes there often does not follow the last one that did, and the
    /// translator answers `reset`, as it does when the agent was rewound: it has
    /// then forgotten its state and has NOT translated that line. The same line
    /// is pushed once more, and what is folded stays. Starting over would be
    /// wrong: a forward read would meet the same place again.
    fn omp_line(&mut self, kind: &str, line: &str) {
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let at = text_at(&record, "timestamp").and_then(parse_iso_utc);
        match kind {
            "session_init" => {
                if self.context.is_none() {
                    let context = text_at(&record, "context");
                    self.context = context.and_then(|c| clean_text(c, REQUEST_SHOWN));
                }
                let task = text_at(&record, "task").filter(|t| !t.trim().is_empty());
                if let Some(task) = task.filter(|_| !self.asked) {
                    self.ask(task);
                }
            }
            "custom_message" => self.omp_custom(&record, at),
            _ => {
                let Some(message) = record.get("message") else {
                    return;
                };
                match text_at(message, "role") {
                    Some("user") => self.omp_user(&message_text(message), at),
                    Some("assistant" | "toolResult") => {
                        let translated = self.translated(line);
                        for line in translated.lines() {
                            if let Ok(turn) = serde_json::from_str::<Value>(line) {
                                self.omp_turn(&record, message, &turn, line);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn translated(&mut self, line: &str) -> String {
        let Some(translator) = &mut self.omp else {
            return String::new();
        };
        let first = translator.push(line);
        if first.reset {
            return translator.push(line).lines;
        }
        first.lines
    }

    fn omp_custom(&mut self, record: &Value, at: Option<i64>) {
        let Some(details) = record.get("details") else {
            return;
        };
        match text_at(record, "customType") {
            Some("irc:incoming") => {
                let from = text_at(details, "from").filter(|_| !is_true(details, "fromParent"));
                let text = text_at(details, "message").unwrap_or_default();
                self.told_later(text, from, at);
            }
            Some("async-result") => self.omp_jobs(details, "jobId"),
            _ => {}
        }
    }

    fn omp_jobs(&mut self, details: &Value, id: &str) {
        let harness = self.harness();
        let jobs = details.get("jobs").and_then(Value::as_array);
        for job in jobs.into_iter().flatten() {
            if let Some((task, note)) = text_at(job, id).zip(job_note(job)) {
                self.work.job_ended(None, Some(task), note, harness);
            }
        }
    }

    fn omp_user(&mut self, text: &str, at: Option<i64>) {
        self.work.trouble = None;
        let start = text.trim_start();
        if start.is_empty() || start.starts_with("[budget notice]") {
            return;
        }
        if start.starts_with("[Wait interrupted") {
            for (from, text) in interruptions(text) {
                self.told_later(text, from.filter(|f| *f != "parent"), at);
            }
            return;
        }
        let first = !std::mem::replace(&mut self.first_user, true);
        if !self.asked {
            self.ask(text);
            return;
        }
        // The session's head and the first message are one request.
        if first && clean_text(text, REQUEST_MAX) == self.request {
            return;
        }
        self.told_later(text, None, at);
    }

    fn omp_turn(&mut self, record: &Value, raw: &Value, turn: &Value, line: &str) {
        let Some(message) = turn.get("message") else {
            return;
        };
        let at = text_at(turn, "timestamp").and_then(parse_iso_utc);
        self.work.trouble = None;
        if text_at(raw, "role") == Some("toolResult") {
            let details = raw.get("details").or_else(|| record.get("details"));
            let details = details.filter(|d| d.is_object());
            let job = details.and_then(|d| d.get("async"));
            let job = job.filter(|j| text_at(j, "state") == Some("running"));
            let job = job.and_then(|j| text_at(j, "jobId")).map(str::to_string);
            for block in results_of(message) {
                self.returned(block, None, job.clone(), details, at);
            }
            return;
        }
        self.new_message(None);
        let stop = text_at(raw, "stopReason").unwrap_or_default();
        if stop == "error" {
            let said = text_at(raw, "errorMessage").unwrap_or_default();
            self.work.trouble = Some(Trouble {
                limit: is_usage_limit(said),
                at_unix: at,
                text: clean_text(said, TROUBLE_MAX).map(|c| c.text),
            });
            return;
        }
        self.assistant(message, line, at, stop == "stop");
        if stop == "aborted" {
            self.stopped();
        }
    }

    // --- both

    /// A record of another message than the last one.
    fn new_message(&mut self, id: Option<&str>) {
        if id.is_none() || self.message.id.as_deref() != id {
            self.message = Message {
                no: self.message.no + 1,
                id: id.map(str::to_string),
                ..Message::default()
            };
        }
    }

    /// The agent was told to stop: what is open now stays without a result.
    fn stopped(&mut self) {
        self.new_message(None);
    }

    /// One record of an assistant message. `ends`: the agent says that it is
    /// done with it.
    fn assistant(&mut self, message: &Value, line: &str, at: Option<i64>, ends: bool) {
        let blocks = message.get("content").and_then(Value::as_array);
        let mut wrote = false;
        for (index, block) in blocks.into_iter().flatten().enumerate() {
            match text_at(block, "type") {
                Some("text") => {
                    let text = text_at(block, "text").unwrap_or_default();
                    if !text.trim().is_empty() {
                        if !self.message.text.is_empty() {
                            self.message.text.push('\n');
                        }
                        self.message.text.push_str(text);
                        wrote = true;
                    }
                }
                Some("tool_use") => self.called(block, index, line, at),
                _ => {}
            }
        }
        if !wrote {
            return;
        }
        self.work.acted = self.tick();
        let no = self.message.no;
        if let Some(text) = clean_line(&self.message.text, WORDS_MAX) {
            let said = &mut self.work.said;
            if said.back().is_some_and(|s| s.message == no) {
                said.pop_back();
            }
            said.push_back(Said {
                message: no,
                at,
                text,
            });
            if said.len() > 2 {
                said.pop_front();
            }
        }
        if !ends || self.message.called {
            return;
        }
        let Some(body) = Body::of_text(&self.message.text) else {
            return;
        };
        let times = match &self.work.told {
            Some(told) if told.message == no => told.times,
            Some(told) => told.times.saturating_add(1),
            None => 1,
        };
        self.work.told = Some(Answer {
            tick: self.tick(),
            message: no,
            at,
            times,
            body,
        });
    }

    fn called(&mut self, block: &Value, index: usize, line: &str, at: Option<i64>) {
        let id = text_at(block, "id").unwrap_or_default();
        if !id.is_empty() && !remember(&mut self.calls_seen, hash_of(id), SEEN_MAX) {
            return;
        }
        self.message.called = true;
        self.work.acted = self.tick();
        let name = text_at(block, "name").unwrap_or_default();
        let mut call = Call {
            id: id.to_string(),
            n: 0,
            message: self.message.no,
            kinds: Kinds::default(),
            paths: Vec::new(),
            path_given: false,
            check: None,
            commit: None,
            creates_pull: false,
            waits: name.eq_ignore_ascii_case("wait"),
            answer: None,
            job: None,
        };
        if name == STRUCTURED || name == HANDBACK {
            let input = call_input(line, index);
            call.answer = match input {
                Some(input) if name == STRUCTURED => Body::of_node(&input),
                Some(input) => match input.get("message") {
                    Some(Node::Text(text)) => Body::of_text(text),
                    _ => None,
                },
                None => None,
            };
        } else {
            let found = Found::of(name, block, self.omp.is_some());
            self.work.steps = self.work.steps.saturating_add(1);
            let n = self.work.steps;
            for kind in TermAgentStepKind::ALL {
                if found.kinds.has(kind) {
                    self.work.tally(kind).calls += 1;
                }
            }
            self.work.kept.push_back(Kept {
                n,
                at,
                tool: clean_line(name, NAME_MAX).unwrap_or_else(|| "tool".to_string()),
                target: found.target.and_then(|t| clean_line(&t, TARGET_MAX)),
                message: self.message.no,
                kinds: found.kinds,
                result: None,
                check: None,
                in_background: false,
                failure: None,
                commit: None,
                pull: None,
            });
            if self.work.kept.len() > STEPS_KEPT {
                self.work.kept.pop_front();
            }
            let started = |c| CheckRun::started(n, at, Some(id.to_string()), c);
            call.n = n;
            call.kinds = found.kinds;
            call.paths = found.paths;
            call.path_given = found.path_given;
            call.check = found.check.map(started);
            call.commit = found.commit;
            call.creates_pull = found.creates_pull;
        }
        self.work.open.push_back(call);
        if self.work.open.len() > WAITING_MAX {
            self.work.open.pop_front();
        }
    }

    /// The result of a tool call. `job`: the command goes on in the background
    /// under that name. `details`: omp's own words about the result, which the
    /// translation leaves out.
    fn returned(
        &mut self,
        block: &Value,
        typed: Option<&Value>,
        job: Option<String>,
        details: Option<&Value>,
        at: Option<i64>,
    ) {
        use TermAgentStepKind as Kind;
        let id = text_at(block, "tool_use_id").unwrap_or_default();
        let open = self.work.open.iter().position(|c| c.id == id);
        let Some(mut call) = open.and_then(|at| self.work.open.remove(at)) else {
            return;
        };
        let failed = is_true(block, "is_error");
        if call.n == 0 {
            if let Some(body) = call.answer.filter(|_| !failed) {
                let before = self.work.handed.as_ref().map_or(0, |a| a.times);
                self.work.handed = Some(Answer {
                    tick: self.tick(),
                    message: call.message,
                    at,
                    times: before.saturating_add(1),
                    body,
                });
            }
            return;
        }
        if let Some(details) = details {
            if call.waits {
                self.omp_jobs(details, "id");
            }
            if call.kinds.has(Kind::Changed) {
                if is_true(details, "touchesNoFiles") {
                    call.paths.clear();
                    self.work.move_kind(&mut call, Kind::Changed, Kind::Other);
                } else if !call.path_given {
                    let files = edited_files(details);
                    if !files.is_empty() {
                        let target = several(&files).and_then(|t| clean_line(&t, TARGET_MAX));
                        if let Some(kept) = self.work.kept(call.n) {
                            kept.target = target;
                        }
                        call.paths = files;
                    }
                }
            }
        }
        if let Some(run) = &mut call.check {
            run.result = Some(checks::result_info(&run.runners, block, typed));
            run.background_task_id.clone_from(&job);
        }
        // Of any other command that goes on in the background nothing is said
        // but that it was started.
        if job.is_some() && !failed && (call.check.is_some() || call.commit.is_some()) {
            call.job = job;
            if let Some(kept) = self.work.kept(call.n) {
                kept.in_background = true;
            }
            self.work.jobs.push_back(call);
            if self.work.jobs.len() > WAITING_MAX {
                self.work.jobs.pop_front();
            }
            return;
        }
        let result = if failed {
            TermAgentStepResult::Failed
        } else {
            TermAgentStepResult::Ok
        };
        let output = super::tool_result_text(block);
        let harness = self.harness();
        self.work.settle(call, result, Some(&output), harness);
    }

    // --- what it says

    /// The whole request, as far as it is kept. `None`: not found, or not to be
    /// shown.
    pub fn request(&self) -> Option<&Clean> {
        self.request.as_ref()
    }

    /// The start of the request, for the answer about the agent.
    pub fn request_shown(&self) -> Option<TermAgentText> {
        let whole = self.request.as_ref()?;
        Some(TermAgentText {
            text: head(&whole.text, REQUEST_SHOWN).to_string(),
            cut: whole.chars > REQUEST_SHOWN,
        })
    }

    /// The first plain sentences of the request.
    pub fn request_first(&self) -> Option<String> {
        let text = &self.request.as_ref()?.text;
        first_sentences(text, FIRST_MAX).or_else(|| clean_line(text, FIRST_MAX))
    }

    /// The operator's words in the first message of a workflow agent.
    pub fn operator(&self) -> Option<TermAgentText> {
        self.operator.as_ref().map(as_text)
    }

    /// What omp shares with all agents of a batch.
    pub fn context(&self) -> Option<TermAgentText> {
        self.context.as_ref().map(as_text)
    }

    /// The newest messages that came while the agent worked, oldest first, and
    /// how many older ones there were.
    pub fn later(&self) -> (Vec<TermAgentLater>, u32) {
        (self.later.iter().cloned().collect(), self.later_more)
    }

    pub fn did(&self) -> TermAgentDid {
        use TermAgentStepKind as Kind;
        let work = &self.work;
        let groups = Kind::ALL.into_iter().filter_map(|kind| {
            let tally = work.tallies[kind as usize];
            let count = match kind {
                Kind::Changed | Kind::Read => work.files(kind, self.message.no),
                Kind::Commit => {
                    let now = work.open.iter().filter(|c| c.message == self.message.no);
                    let now = now.chain(&work.jobs).filter(|c| c.commit.is_some());
                    work.commits + now.count() as u32
                }
                Kind::Pull => work.pulls.len() as u32,
                _ => tally.calls,
            };
            (tally.calls > 0).then_some(TermAgentGroup {
                kind,
                count,
                calls: tally.calls,
                failed: tally.failed,
            })
        });
        TermAgentDid {
            steps: work.steps,
            groups: groups.collect(),
        }
    }

    /// The newest steps of one group, oldest first, and how many calls the group
    /// has.
    pub fn steps(&self, kind: TermAgentStepKind) -> (Vec<TermAgentStep>, u32) {
        let of_kind = self.work.kept.iter().rev().filter(|k| k.kinds.has(kind));
        let mut steps: Vec<TermAgentStep> = of_kind
            .take(STEPS_SHOWN)
            .map(|k| self.step(k, kind))
            .collect();
        steps.reverse();
        (steps, self.work.tallies[kind as usize].calls)
    }

    fn step(&self, kept: &Kept, kind: TermAgentStepKind) -> TermAgentStep {
        use TermAgentStepResult as Is;
        let ended = if kind == TermAgentStepKind::Check {
            kept.check
        } else {
            kept.result
        };
        let result = match ended {
            _ if kept.in_background => Is::Open,
            Some(result) => result,
            None if kept.message == self.message.no => Is::Open,
            None => Is::Unclear,
        };
        let note = match (result, kind) {
            (Is::Failed, _) => &kept.failure,
            (Is::Ok, TermAgentStepKind::Commit) => &kept.commit,
            (Is::Ok, TermAgentStepKind::Pull) => &kept.pull,
            _ => &None,
        };
        TermAgentStep {
            n: kept.n,
            at_unix: kept.at,
            tool: kept.tool.clone(),
            target: kept.target.clone(),
            result,
            note: note.clone(),
        }
    }

    fn answer(&self) -> Option<&Answer> {
        self.work.handed.as_ref().or(self.work.told.as_ref())
    }

    pub fn gave(&self) -> Option<TermAgentGave> {
        let answer = self.answer()?;
        Some(TermAgentGave {
            at_unix: answer.at,
            times: answer.times,
            worked_on: self.work.acted > answer.tick,
            first: answer.body.first.clone(),
            text: answer.body.text.clone(),
            fields: answer.body.fields.clone(),
            cut: answer.body.cut,
        })
    }

    pub fn words(&self) -> Option<TermAgentWords> {
        // Only an answer that was a message has words of its own.
        let told = self.work.told.as_ref().map(|a| a.message);
        let told = told.filter(|_| self.work.handed.is_none());
        let mut said = self.work.said.iter().rev();
        let said = said.find(|s| Some(s.message) != told)?;
        Some(TermAgentWords {
            at_unix: said.at,
            text: said.text.clone(),
        })
    }

    /// The error that is the last thing in the log.
    pub fn trouble(&self) -> Option<&Trouble> {
        self.work.trouble.as_ref()
    }
}

fn as_text(clean: &Clean) -> TermAgentText {
    TermAgentText {
        text: clean.text.clone(),
        cut: clean.cut,
    }
}

fn results_of(message: &Value) -> Vec<&Value> {
    let blocks = message.get("content").and_then(Value::as_array);
    let blocks = blocks.into_iter().flatten();
    blocks
        .filter(|b| text_at(b, "type") == Some("tool_result"))
        .collect()
}

/// What the coordinator wrote, without the harness's line before and after it.
fn coordinated(text: &str) -> &str {
    const BEFORE: &str = "The coordinator sent a message while you were working:";
    const AFTER: &str = "Address this before completing";
    let text = text.trim();
    let text = text.strip_prefix(BEFORE).unwrap_or(text).trim_start();
    match text.rsplit_once('\n') {
        Some((before, last)) if last.trim_start().starts_with(AFTER) => before.trim_end(),
        _ => text,
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use proptest::prelude::*;
    use serde_json::json;

    use super::TermAgentStepKind as Kind;
    use super::TermAgentStepResult as Is;
    use super::*;
    use crate::session_scrub::{scrub_transcript, ScrubOptions};

    const SID: &str = "0a1b2c3d-1111-4222-8333-444455556666";
    const CWD: &str = "/work/demo";
    /// Matches a high-precision token rule of the scrub.
    const SECRET: &str = "sk-SyntheticAboutSecretAAAAAAAAAA";
    /// 2027-01-15T08:00:00Z.
    const BASE: i64 = 1_800_000_000;

    fn time(n: i64) -> String {
        format!("2027-01-15T08:{:02}:{:02}.000Z", n / 60, n % 60)
    }

    // --- Claude records

    fn user(n: i64, content: Value) -> Value {
        json!({"type": "user", "timestamp": time(n), "isSidechain": true,
            "message": {"role": "user", "content": content}})
    }

    fn turn(n: i64, id: &str, stop: &str, blocks: Value) -> Value {
        json!({"type": "assistant", "timestamp": time(n), "isSidechain": true, "message": {
            "id": id, "role": "assistant", "model": "claude-example-1", "stop_reason": stop,
            "content": blocks}})
    }

    fn says(n: i64, id: &str, stop: &str, text: &str) -> Value {
        turn(n, id, stop, json!([{"type": "text", "text": text}]))
    }

    fn uses(n: i64, call: &str, name: &str, input: Value) -> Value {
        let block = json!([{"type": "tool_use", "id": call, "name": name, "input": input}]);
        turn(n, &format!("m-{call}"), "tool_use", block)
    }

    fn gets(n: i64, call: &str, output: &str, failed: bool) -> Value {
        user(
            n,
            json!([{"type": "tool_result", "tool_use_id": call, "content": output,
                "is_error": failed}]),
        )
    }

    fn meta(n: i64, kind: &str, text: &str) -> Value {
        let mut v = user(n, json!(text));
        v["isMeta"] = json!(true);
        v["origin"] = json!({"kind": kind});
        v
    }

    // --- omp records, a chain by their order

    fn omp(records: Vec<Value>) -> Vec<Value> {
        let mut out = vec![json!({"type": "title", "title": ""})];
        let mut parent = Value::Null;
        for (i, mut r) in records.into_iter().enumerate() {
            let id = json!(format!("{:08x}", i + 1));
            r["id"] = id.clone();
            r["parentId"] = std::mem::replace(&mut parent, id);
            out.push(r);
        }
        out
    }

    fn o_init(task: &str, context: &str) -> Value {
        json!({"type": "session_init", "timestamp": time(0), "task": task, "context": context,
            "systemPrompt": "private words"})
    }

    fn o_user(n: i64, content: Value) -> Value {
        json!({"type": "message", "timestamp": time(n), "message": {
            "role": "user", "content": content}})
    }

    fn o_turn(n: i64, stop: &str, blocks: Value) -> Value {
        json!({"type": "message", "timestamp": time(n), "message": {
            "role": "assistant", "content": blocks, "stopReason": stop, "model": "example/a"}})
    }

    fn o_says(n: i64, stop: &str, text: &str) -> Value {
        o_turn(n, stop, json!([{"type": "text", "text": text}]))
    }

    fn o_uses(n: i64, call: &str, name: &str, args: Value) -> Value {
        let block = json!([{"type": "toolCall", "id": call, "name": name, "arguments": args}]);
        o_turn(n, "toolUse", block)
    }

    fn o_gets(n: i64, call: &str, name: &str, output: &str, failed: bool, more: Value) -> Value {
        json!({"type": "message", "timestamp": time(n), "message": {
            "role": "toolResult", "toolCallId": call, "toolName": name, "isError": failed,
            "content": [{"type": "text", "text": output}], "details": more}})
    }

    fn o_irc(n: i64, from: &str, parent: bool, text: &str) -> Value {
        json!({"type": "custom_message", "customType": "irc:incoming", "timestamp": time(n),
            "content": text, "details": {"from": from, "message": text, "fromParent": parent}})
    }

    // --- folding

    fn lines(records: &[Value]) -> String {
        records.iter().map(|r| format!("{r}\n")).collect()
    }

    fn scrub(raw: &str) -> String {
        scrub_transcript(raw, &ScrubOptions::secrets_only()).0
    }

    fn fold(records: &[Value]) -> AgentAbout {
        let mut a = AgentAbout::claude();
        a.push(&scrub(&lines(records)));
        a
    }

    fn fold_omp(records: Vec<Value>) -> AgentAbout {
        let mut a = AgentAbout::omp(SID, CWD);
        a.push(&scrub(&lines(&omp(records))));
        a
    }

    fn asked(a: &AgentAbout) -> &str {
        &a.request().expect("a request").text
    }

    fn later(a: &AgentAbout) -> Vec<(Option<String>, String)> {
        let (later, _) = a.later();
        later.into_iter().map(|l| (l.from, l.text)).collect()
    }

    /// `(kind, count, calls, failed)` of each group.
    fn groups(a: &AgentAbout) -> Vec<(Kind, u32, u32, u32)> {
        let groups = a.did().groups.into_iter();
        groups
            .map(|g| (g.kind, g.count, g.calls, g.failed))
            .collect()
    }

    fn steps(a: &AgentAbout, kind: Kind) -> Vec<(Option<String>, Is, Option<String>)> {
        let (steps, _) = a.steps(kind);
        steps
            .into_iter()
            .map(|s| (s.target, s.result, s.note))
            .collect()
    }

    /// Everything an agent's page can show.
    fn told(a: &AgentAbout) -> Value {
        let steps: Vec<Value> = Kind::ALL.into_iter().map(|k| json!(a.steps(k))).collect();
        json!({
            "request": a.request().map(|r| (r.text.as_str(), r.cut, r.chars)),
            "first": a.request_first(), "operator": a.operator(), "context": a.context(),
            "later": a.later(), "did": a.did(), "steps": steps, "gave": a.gave(),
            "words": a.words(),
            "trouble": a.trouble().map(|t| (t.limit, t.at_unix, t.text.as_deref())),
        })
    }

    // --- the request

    const OPERATOR: &str = "[Workflow harness \u{2014} user request] The harness relays the \
        request; the computed task text follows in the next turn.\n  please check\n  \n  all of it";
    const TASK: &str = "[Workflow harness \u{2014} computed task] The task text below was \
        computed.\n  Check the wire.\n  \n    - indented\n  Report it.";

    #[test]
    fn a_workflow_agent_was_asked_the_computed_task_and_the_operators_words_are_apart() {
        let task = "Check the wire.\n\n  - indented\nReport it.";
        let both = fold(&[user(1, json!(OPERATOR)), user(2, json!(TASK))]);
        assert_eq!(asked(&both), task);
        assert_eq!(both.request().unwrap().chars, task.chars().count());
        let operator = both.operator().unwrap();
        assert_eq!(operator.text, "please check\n\nall of it");
        let only = fold(&[user(2, json!(TASK))]);
        assert_eq!(asked(&only), task);
        assert!(only.operator().is_none());
        // A hyphen in the place of the dash is the same label.
        let hyphen = TASK.replace('\u{2014}', "-");
        assert_eq!(asked(&fold(&[user(1, json!(hyphen))])), task);
        for whole in [
            TASK.replace("computed task]", "other thing]"),
            TASK.replace("\n  Report", "\nReport"),
            "[Workflow harness - computed task] all on one line".to_string(),
        ] {
            assert_eq!(asked(&fold(&[user(1, json!(whole))])), whole);
        }
    }

    #[test]
    fn a_fork_was_asked_its_directive_and_the_inherited_call_is_no_step() {
        let text = "<fork-boilerplate>\nYou are a fork.\n</fork-boilerplate>\n\nYour directive: \
            Look at the tests.";
        let a = fold(&[
            json!({"type": "fork-context-ref", "ref": "x"}),
            uses(
                1,
                "t0",
                "Agent",
                json!({"description": "the parent's own call"}),
            ),
            user(
                2,
                json!([
                {"type": "tool_result", "tool_use_id": "t0", "content": "Fork started"},
                {"type": "text", "text": text}]),
            ),
            uses(3, "t1", "Read", json!({"file_path": "/work/a.rs"})),
        ]);
        assert_eq!(asked(&a), "Look at the tests.");
        assert_eq!(groups(&a), [(Kind::Read, 1, 1, 0)]);
        assert_eq!(a.steps(Kind::Read).0[0].n, 1);
    }

    #[test]
    fn messages_that_came_later_are_told_apart_from_notes_of_the_harness() {
        let coordinator = "The coordinator sent a message while you were working:\nLook at the \
            tests too.\n\nAddress this before completing your current task.";
        let mut summary = user(7, json!("This session is being continued."));
        summary["isCompactSummary"] = json!(true);
        let mut image = user(6, json!("[Image: original 10x10]"));
        image["isMeta"] = json!(true);
        let a = fold(&[
            image.clone(),
            user(1, json!("Do it.")),
            meta(2, "coordinator", coordinator),
            meta(
                3,
                "task-notification",
                "<task-notification><status>completed</status>",
            ),
            meta(4, "system", "<system-reminder>a note</system-reminder>"),
            image,
            summary,
            user(8, json!("[Request interrupted by user]")),
        ]);
        assert_eq!(asked(&a), "Do it.");
        assert_eq!(later(&a), [(None, "Look at the tests too.".to_string())]);
        assert_eq!(a.later().0[0].at_unix, Some(BASE + 2));
        assert!(a.gave().is_none() && a.words().is_none());

        let broke = "[Wait interrupted by message]\n<irc from=\"parent\" agent=\"Main\">\nStop \
            that.\n</irc>";
        let sibling = "[Wait interrupted by message]\n<irc from=\"Docs\" agent=\"Docs\">\nI am \
            done.\n</irc>";
        let a = fold_omp(vec![
            o_init("Do it.", "A small web server."),
            o_user(1, json!([{"type": "text", "text": "Do it."}])),
            o_irc(2, "Main", true, "Look at the tests too."),
            o_irc(3, "Docs", false, "See the docs."),
            o_user(4, json!(broke)),
            o_user(5, json!(sibling)),
            // The same words once more in the other form.
            o_irc(6, "Docs", false, "I am done."),
            o_user(7, json!("[budget notice] half of it is used")),
            json!({"type": "compaction", "timestamp": time(8), "summary": "private words"}),
            o_user(9, json!("One more thing.")),
        ]);
        assert_eq!(asked(&a), "Do it.");
        assert_eq!(a.context().unwrap().text, "A small web server.");
        let docs = || Some("Docs".to_string());
        assert_eq!(
            later(&a),
            [
                (None, "Look at the tests too.".to_string()),
                (docs(), "See the docs.".to_string()),
                (None, "Stop that.".to_string()),
                (docs(), "I am done.".to_string()),
                (None, "One more thing.".to_string()),
            ]
        );
        assert!(!told(&a).to_string().contains("private"));
        // Without the session's head the first message is the request.
        let a = fold_omp(vec![o_user(1, json!("Do it."))]);
        assert_eq!((asked(&a), a.later().0.len()), ("Do it.", 0));
    }

    #[test]
    fn only_the_newest_later_messages_are_kept_and_the_others_counted() {
        let mut records = vec![o_init("Do it.", "")];
        records.extend((1..=10).map(|n| o_irc(n, "Main", true, &format!("message {n}"))));
        let a = fold_omp(records);
        let (later, more) = a.later();
        assert_eq!((later.len(), more), (8, 2));
        assert_eq!(later[0].text, "message 3");
        assert!(a.context().is_none(), "an empty context is none");
    }

    // --- both harnesses

    const FAILED: &str = "Exit code 101\nerror: test failed";

    /// One story, told by Claude and by omp.
    fn story() -> (Vec<Value>, Vec<Value>) {
        let test = "cargo test -p demo";
        let patch = "@@:open src/a.rs\n@@:find\nx\n@@:open src/b.rs\n@@:find\ny";
        let mut started = gets(12, "t5", "Running in the background", false);
        started["toolUseResult"] = json!({"backgroundTaskId": "b1"});
        let ended = "<task-notification><task-id>b1</task-id><tool-use-id>t5</tool-use-id>\
            <status>completed</status><summary>done (exit code 0)</summary></task-notification>";
        let result = "The routes are in one file.\n\nMore words.";
        let claude = vec![
            user(1, json!("Fix the route. Then test it.")),
            uses(2, "t1", "Read", json!({"file_path": "src/a.rs"})),
            gets(3, "t1", "text", false),
            uses(4, "t2", "Read", json!({"file_path": "src/a.rs"})),
            gets(5, "t2", "text", false),
            uses(6, "t3", "Edit", json!({"file_path": "src/a.rs"})),
            gets(7, "t3", "done", false),
            uses(8, "t3b", "Edit", json!({"file_path": "src/b.rs"})),
            gets(8, "t3b", "done", false),
            uses(9, "t4", "Bash", json!({"command": test})),
            gets(10, "t4", FAILED, true),
            uses(
                11,
                "t5",
                "Bash",
                json!({"command": test, "run_in_background": true}),
            ),
            started,
            meta(13, "task-notification", ended),
            uses(
                14,
                "t6",
                "Bash",
                json!({"command": "git commit -q -m 'fix: the route'"}),
            ),
            gets(15, "t6", "", false),
            uses(16, "t7", "Bash", json!({"command": "rg route src"})),
            gets(17, "t7", "src/a.rs", false),
            says(18, "m9", "end_turn", result),
        ];
        let running = json!({"async": {"state": "running", "jobId": "j1", "type": "bash"}});
        let jobs = json!({"jobs": [{"jobId": "j1", "status": "completed", "exitCode": 0}]});
        let edited = json!({"diff": "x", "perFileResults": [
            {"path": "src/a.rs", "op": "update"}, {"path": "src/b.rs", "op": "update"}]});
        let omp = vec![
            o_init("Fix the route. Then test it.", ""),
            o_user(
                1,
                json!([{"type": "text", "text": "Fix the route. Then test it."}]),
            ),
            o_uses(
                2,
                "t1",
                "read",
                json!({"path": "src/a.rs:1-40", "i": "Reading"}),
            ),
            o_gets(3, "t1", "read", "text", false, json!({})),
            o_uses(4, "t2", "read", json!({"path": "src/a.rs:90-120:raw"})),
            o_gets(5, "t2", "read", "text", false, json!({})),
            o_uses(6, "t3", "edit", json!({"i": "Editing", "input": patch})),
            o_gets(7, "t3", "edit", "done", false, edited),
            o_uses(9, "t4", "bash", json!({"command": test})),
            o_gets(10, "t4", "bash", FAILED, true, json!({"exitCode": 101})),
            o_uses(11, "t5", "bash", json!({"command": test})),
            o_gets(
                12,
                "t5",
                "bash",
                "Running in the background",
                false,
                running,
            ),
            json!({"type": "custom_message", "customType": "async-result", "timestamp": time(13),
                "content": "x", "details": jobs}),
            o_uses(
                14,
                "t6",
                "bash",
                json!({"command": "git commit -q -m 'fix: the route'"}),
            ),
            o_gets(15, "t6", "bash", "", false, json!({})),
            o_uses(16, "t7", "bash", json!({"command": "rg route src"})),
            o_gets(17, "t7", "bash", "src/a.rs", false, json!({})),
            o_says(18, "stop", result),
        ];
        (claude, omp)
    }

    #[test]
    fn one_story_gives_the_same_from_both_harnesses() {
        let (claude, omp) = story();
        let (c, o) = (fold(&claude), fold_omp(omp));
        assert_eq!(asked(&c), asked(&o));
        assert_eq!(c.request_first(), o.request_first());
        let counts = |a: &AgentAbout| -> Vec<(Kind, u32, u32)> {
            groups(a)
                .into_iter()
                .map(|(k, n, _, f)| (k, n, f))
                .collect()
        };
        let want = [
            (Kind::Changed, 2, 0),
            (Kind::Check, 2, 1),
            (Kind::Commit, 1, 0),
            (Kind::Read, 1, 0),
            (Kind::Look, 1, 0),
        ];
        assert_eq!(counts(&c), want);
        assert_eq!(counts(&o), want);
        // One omp edit changed both files.
        assert_eq!((c.did().steps, o.did().steps), (8, 7));
        for kind in [Kind::Check, Kind::Commit, Kind::Look] {
            assert_eq!(steps(&c, kind), steps(&o, kind), "{kind:?}");
        }
        assert_eq!(
            steps(&o, Kind::Check),
            [
                (
                    Some("cargo test -p demo".to_string()),
                    Is::Failed,
                    Some("Exit code 101".to_string())
                ),
                (Some("cargo test -p demo".to_string()), Is::Ok, None),
            ]
        );
        let note = Some("fix: the route".to_string());
        assert_eq!(steps(&o, Kind::Commit)[0].2, note);
        assert_eq!(steps(&o, Kind::Read)[0].0.as_deref(), Some("src/a.rs:1-40"));
        let target = steps(&o, Kind::Changed)[0].0.clone();
        assert_eq!(target.as_deref(), Some("src/a.rs and 1 more"));
        assert_eq!(c.gave(), o.gave());
        let gave = o.gave().unwrap();
        assert_eq!(gave.first, "The routes are in one file.");
        assert_eq!((gave.times, gave.worked_on, gave.cut), (1, false, false));
        assert_eq!(gave.at_unix, Some(BASE + 18));
        assert!(c.trouble().is_none() && o.trouble().is_none());
        assert!(c.words().is_none() && o.words().is_none());
    }

    #[test]
    fn the_result_does_not_depend_on_how_the_lines_were_cut() {
        let (claude, omp_story) = story();
        let mut whole = omp(omp_story);
        // The agent was rewound: the last record follows an earlier one.
        let mut back = o_says(20, "stop", "Another answer.");
        back["id"] = json!("000000ff");
        back["parentId"] = json!("00000008");
        whole.push(back);
        for (is_omp, records) in [(false, claude), (true, whole)] {
            let new = || {
                if is_omp {
                    AgentAbout::omp(SID, CWD)
                } else {
                    AgentAbout::claude()
                }
            };
            let all: Vec<String> = records.iter().map(|r| format!("{r}\n")).collect();
            let mut one = new();
            one.push(&all.concat());
            let want = told(&one);
            assert_eq!(want["gave"]["times"], if is_omp { 2 } else { 1 });
            for cut in 0..=all.len() {
                let mut two = new();
                two.push(&all[..cut].concat());
                two.push(&all[cut..].concat());
                assert_eq!(told(&two), want, "cut at {cut}");
            }
            let mut each = new();
            all.iter().for_each(|l| each.push(l));
            assert_eq!(told(&each), want);
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn no_input_makes_it_panic(text in ".{0,200}", cut in 0usize..400, seed in 0usize..40) {
            let (claude, omp_story) = story();
            for (mut a, records) in [
                (AgentAbout::claude(), claude),
                (AgentAbout::omp(SID, CWD), omp(omp_story)),
            ] {
                a.push(&text);
                let line = records[seed % records.len()].to_string();
                let at = line.char_indices().nth(cut).map_or(line.len(), |(i, _)| i);
                a.push(&line[..at]);
                a.push(&format!("{}{text}{}\n", &line[..at], &line[at..]));
                a.push(&lines(&records[seed % records.len()..]));
                let _ = told(&a);
                let _ = first_sentences(&text, cut);
                let _ = checks::only_looks(&text);
                let _ = commit_in(&text);
            }
        }
    }

    // --- steps

    #[test]
    fn an_omp_edit_names_its_file_from_its_input_and_then_from_its_result() {
        let edit = o_uses(
            1,
            "t1",
            "edit",
            json!({"i": "Edit", "input": "@@:open a.md\n@@:find"}),
        );
        let a = fold_omp(vec![o_init("Do it.", ""), edit.clone()]);
        assert_eq!(
            steps(&a, Kind::Changed),
            [(Some("a.md".to_string()), Is::Open, None)]
        );
        assert_eq!(groups(&a), [(Kind::Changed, 1, 1, 0)]);
        let done = o_gets(2, "t1", "edit", "ok", false, json!({"path": "docs/a.md"}));
        let a = fold_omp(vec![o_init("Do it.", ""), edit.clone(), done]);
        assert_eq!(
            steps(&a, Kind::Changed),
            [(Some("docs/a.md".to_string()), Is::Ok, None)]
        );
        assert_eq!(groups(&a), [(Kind::Changed, 1, 1, 0)]);
        let failed = o_gets(2, "t1", "edit", "\nno match\nmore", true, json!({}));
        let a = fold_omp(vec![o_init("Do it.", ""), edit, failed]);
        assert_eq!(groups(&a), [(Kind::Changed, 0, 1, 1)]);
        assert_eq!(steps(&a, Kind::Changed)[0].2.as_deref(), Some("no match"));
    }

    #[test]
    fn omp_addresses_are_no_files() {
        let a = fold_omp(vec![
            o_init("Do it.", ""),
            o_uses(1, "t1", "write", json!({"path": "report", "content": "x"})),
            o_gets(
                2,
                "t1",
                "write",
                "ok",
                false,
                json!({"touchesNoFiles": true}),
            ),
            o_uses(
                3,
                "t2",
                "write",
                json!({"path": "note://x", "content": "x"}),
            ),
            o_gets(4, "t2", "write", "ok", false, json!({})),
            o_uses(
                5,
                "t3",
                "read",
                json!({"path": "https://u:p@docs.example.com/a?b"}),
            ),
            o_gets(6, "t3", "read", "ok", false, json!({})),
            o_uses(7, "t4", "read", json!({"path": "agent://Docs"})),
            o_gets(8, "t4", "read", "ok", false, json!({})),
            o_uses(
                9,
                "t5",
                "eval",
                json!({"code": "\nprint(1)\n", "title": "Count"}),
            ),
            o_gets(10, "t5", "eval", "1", false, json!({})),
        ]);
        assert_eq!(
            groups(&a),
            [
                (Kind::Look, 1, 1, 0),
                (Kind::Web, 1, 1, 0),
                (Kind::Command, 1, 1, 0),
                (Kind::Other, 2, 2, 0),
            ]
        );
        assert_eq!(
            steps(&a, Kind::Web)[0].0.as_deref(),
            Some("docs.example.com")
        );
        assert_eq!(steps(&a, Kind::Command)[0].0.as_deref(), Some("Count"));
        assert_eq!(without_selector("src/a.rs:1-40,50+3:raw"), "src/a.rs");
        assert_eq!(without_selector("src/a:b"), "src/a:b");
    }

    #[test]
    fn a_blank_description_does_not_hide_what_a_command_is() {
        let input = json!({"command": "ls src", "description": " "});
        let claude = fold(&[
            user(0, json!("Do it.")),
            uses(1, "t1", "Bash", input.clone()),
        ]);
        let omp = fold_omp(vec![o_init("Do it.", ""), o_uses(1, "t1", "bash", input)]);
        for a in [claude, omp] {
            assert_eq!(steps(&a, Kind::Look)[0].0.as_deref(), Some("ls src"));
        }
    }

    #[test]
    fn a_background_check_is_open_until_its_end_is_told() {
        let test = json!({"command": "cargo test"});
        let mut started = gets(2, "t1", "started", false);
        started["toolUseResult"] = json!({"backgroundTaskId": "b1"});
        let end = |status: &str, code: &str| {
            let text = format!(
                "<task-notification><task-id>b1</task-id><status>{status}</status>\
                 <summary>it ended{code}</summary></task-notification>"
            );
            meta(9, "task-notification", &text)
        };
        let claude = |more: Vec<Value>| {
            let mut all = vec![
                user(0, json!("Do it.")),
                uses(1, "t1", "Bash", test.clone()),
                started.clone(),
                // More work: the check is still going on.
                uses(3, "t2", "Bash", json!({"command": "ls"})),
            ];
            all.extend(more);
            steps(&fold(&all), Kind::Check)[0].1
        };
        assert_eq!(claude(vec![]), Is::Open);
        assert_eq!(claude(vec![end("completed", " (exit code 0)")]), Is::Ok);
        assert_eq!(claude(vec![end("failed", " (exit code 101)")]), Is::Failed);
        assert_eq!(claude(vec![end("killed", "")]), Is::Unclear);

        let running = json!({"async": {"state": "running", "jobId": "j1"}});
        let result = |job: Value| {
            json!({"type": "custom_message", "customType": "async-result", "timestamp": time(9),
                "content": "x", "details": {"jobs": [job]}})
        };
        let waited = |status: &str| {
            vec![
                o_uses(5, "t3", "wait", json!({"i": "Waiting"})),
                o_gets(
                    6,
                    "t3",
                    "wait",
                    "x",
                    false,
                    json!({"op": "wait", "jobs": [
                    {"id": "j0", "status": "failed"}, {"id": "j1", "status": status}]}),
                ),
            ]
        };
        let omp = |more: Vec<Value>| {
            let mut all = vec![
                o_init("Do it.", ""),
                o_uses(1, "t1", "bash", test.clone()),
                o_gets(2, "t1", "bash", "started", false, running.clone()),
                o_uses(3, "t2", "bash", json!({"command": "ls"})),
            ];
            all.extend(more);
            steps(&fold_omp(all), Kind::Check)[0].1
        };
        assert_eq!(omp(vec![]), Is::Open);
        assert_eq!(omp(waited("running")), Is::Open);
        assert_eq!(omp(waited("completed")), Is::Ok);
        assert_eq!(omp(waited("failed")), Is::Failed);
        assert_eq!(omp(waited("cancelled")), Is::Unclear);
        let job = |status: &str| json!({"jobId": "j1", "status": status});
        assert_eq!(omp(vec![result(job("completed"))]), Is::Ok);
        assert_eq!(omp(vec![result(job("failed"))]), Is::Failed);
    }

    #[test]
    fn one_command_can_be_a_check_and_a_commit() {
        let run = |n: i64, id: &str, cmd: &str| uses(n, id, "Bash", json!({"command": cmd}));
        let heredoc = "cat > notes.md <<'EOF'\nthen git commit -m wrong\nEOF";
        let own = "cat > a <<'EOF'\nnot this\nEOF\ngit commit -q -F - <<'EOF'\nfeat: the \
            subject\n\nbody\nEOF";
        let a = fold(&[
            user(0, json!("Do it.")),
            run(1, "t1", "cargo test && git commit -am \"feat: one\""),
            gets(2, "t1", "[main 1a2b3c4] feat: one\n 1 file changed", false),
            run(
                3,
                "t2",
                "git -C /work/demo commit -qm 'feat: two' && git log --oneline -1",
            ),
            gets(4, "t2", "deadbeef1 feat: two", false),
            run(5, "t3", heredoc),
            gets(6, "t3", "", false),
            run(7, "t4", own),
            gets(8, "t4", "deadbeef2 is not looked for", false),
            run(9, "t5", "git commit -F /tmp/the-message.txt"),
            gets(10, "t5", "", false),
            run(11, "t6", "git commit -m broken"),
            gets(
                12,
                "t6",
                "<tool_use_error>nothing to commit</tool_use_error>",
                true,
            ),
            // The same call told twice.
            run(11, "t6", "git commit -m broken"),
        ]);
        assert_eq!(a.did().steps, 6);
        assert_eq!(
            groups(&a),
            [
                (Kind::Check, 1, 1, 0),
                (Kind::Commit, 4, 5, 1),
                (Kind::Command, 1, 1, 0),
            ]
        );
        let notes: Vec<Option<String>> = steps(&a, Kind::Commit).into_iter().map(|s| s.2).collect();
        let notes: Vec<Option<&str>> = notes.iter().map(Option::as_deref).collect();
        assert_eq!(
            notes,
            [
                Some("1a2b3c4 feat: one"),
                Some("deadbeef1 feat: two"),
                Some("feat: the subject"),
                None,
                Some("nothing to commit"),
            ]
        );
    }

    #[test]
    fn files_count_once_and_only_when_the_call_worked() {
        let a = fold(&[
            user(0, json!("Do it.")),
            uses(1, "t1", "Edit", json!({"file_path": "/a"})),
            gets(2, "t1", "no such text", true),
            uses(3, "t2", "Write", json!({"file_path": "/b"})),
            gets(4, "t2", "ok", false),
            uses(5, "t3", "Edit", json!({"file_path": "/b"})),
            gets(6, "t3", "ok", false),
            uses(7, "t4", "Read", json!({"file_path": "/b"})),
            gets(8, "t4", "ok", false),
            uses(9, "t5", "Read", json!({"file_path": "/b"})),
            gets(10, "t5", "ok", false),
            uses(11, "t6", "Read", json!({"file_path": "/c"})),
            uses(
                12,
                "t7",
                "WebFetch",
                json!({"url": "https://docs.example.com/x"}),
            ),
        ]);
        assert_eq!(
            groups(&a),
            [
                (Kind::Changed, 1, 3, 1),
                (Kind::Read, 1, 3, 0),
                (Kind::Web, 1, 1, 0),
            ]
        );
        // The agent went on without a result, and the newest call waits for one.
        assert_eq!(steps(&a, Kind::Read)[2].1, Is::Unclear);
        assert_eq!(steps(&a, Kind::Web)[0].1, Is::Open);
    }

    #[test]
    fn a_pull_request_is_one_only_when_the_command_made_it() {
        let url = "https://github.com/example/demo/pull/12";
        let run = |cmd: &str, failed: bool| {
            let claude = fold(&[
                user(0, json!("Do it.")),
                uses(1, "t1", "Bash", json!({"command": cmd})),
                gets(2, "t1", url, failed),
            ]);
            let omp = fold_omp(vec![
                o_init("Do it.", ""),
                o_uses(1, "t1", "bash", json!({"command": cmd})),
                o_gets(2, "t1", "bash", url, failed, json!({})),
            ]);
            assert_eq!(groups(&claude), groups(&omp));
            (groups(&claude), steps(&claude, Kind::Pull))
        };
        let (made, notes) = run("gh pr create --draft --title x", false);
        assert_eq!(made, [(Kind::Pull, 1, 1, 0)]);
        assert_eq!(notes[0].2.as_deref(), Some("#12 opened"));
        assert_eq!(run("gh pr view 12", false).0, [(Kind::Command, 1, 1, 0)]);
        let failed = run("gh pr create --title x", true).0;
        assert_eq!(failed, [(Kind::Command, 1, 1, 1)]);
    }

    #[test]
    fn a_long_log_keeps_its_newest_steps_and_all_counts() {
        let mut a = AgentAbout::claude();
        a.push(&lines(&[user(0, json!("Do it."))]));
        for n in 0..STEPS_KEPT + 50 {
            let id = format!("t{n}");
            a.push(&lines(&[
                uses(1, &id, "Grep", json!({"pattern": id})),
                gets(2, &id, "x", false),
            ]));
        }
        let (steps, total) = a.steps(Kind::Look);
        assert_eq!(
            (steps.len(), total as usize),
            (STEPS_SHOWN, STEPS_KEPT + 50)
        );
        assert_eq!(steps.last().unwrap().n as usize, STEPS_KEPT + 50);
        assert_eq!(a.work.kept.len(), STEPS_KEPT);
    }

    // --- the answer

    #[test]
    fn the_last_answer_counts_and_work_after_it_is_told() {
        let hands = |n: i64, id: &str, text: &str, failed: bool| {
            vec![
                uses(n, id, HANDBACK, json!({"message": text})),
                gets(n + 1, id, "ok", failed),
            ]
        };
        let mut all = vec![user(0, json!("Do it."))];
        all.extend(hands(1, "h1", "The first.", false));
        all.extend(hands(3, "h2", "The second. And more.", false));
        let a = fold(&all);
        let gave = a.gave().unwrap();
        assert_eq!((gave.times, gave.worked_on), (2, false));
        assert_eq!(gave.first, "The second.");
        assert_eq!(gave.text.as_deref(), Some("The second. And more."));
        assert_eq!((gave.at_unix, a.did().steps), (Some(BASE + 4), 0));

        all.extend(hands(5, "h3", "Refused.", true));
        all.push(says(7, "m1", "end_turn", "I am still here."));
        let a = fold(&all);
        let gave = a.gave().unwrap();
        assert_eq!((gave.times, gave.worked_on), (2, true));
        assert_eq!(gave.first, "The second.");
        assert_eq!(a.words().unwrap().text, "I am still here.");

        // A message to it is work too.
        let mut all = vec![user(0, json!("Do it."))];
        all.push(says(1, "m1", "end_turn", "Done."));
        assert!(!fold(&all).gave().unwrap().worked_on);
        all.push(meta(2, "coordinator", "Once more."));
        assert!(fold(&all).gave().unwrap().worked_on);
        all.push(says(3, "m2", "end_turn", "Done again."));
        let gave = fold(&all).gave().unwrap();
        assert_eq!((gave.times, gave.worked_on), (2, false));
        assert_eq!(gave.first, "Done again.");
    }

    #[test]
    fn an_answer_in_several_records_of_one_message_is_whole() {
        let a = fold(&[
            user(0, json!("Do it.")),
            says(1, "m1", "tool_use", "Let me look."),
            uses(1, "t1", "Bash", json!({"command": "ls"})),
            gets(2, "t1", "x", false),
            says(3, "m2", "end_turn", "Part one."),
            turn(
                3,
                "m2",
                "end_turn",
                json!([{"type": "thinking", "thinking": "private"}]),
            ),
            says(4, "m2", "end_turn", "Part two."),
        ]);
        let gave = a.gave().unwrap();
        assert_eq!(gave.text.as_deref(), Some("Part one.\nPart two."));
        assert_eq!((gave.times, gave.worked_on), (1, false));
        assert_eq!(a.words().unwrap().text, "Let me look.");
        assert!(!told(&a).to_string().contains("private"));
    }

    fn gives(input: &str) -> TermAgentGave {
        let input = input.replace('\n', "");
        // The text of the record is written by hand: `json!` can sort the keys.
        let call = format!(
            "{{\"type\":\"assistant\",\"timestamp\":\"{}\",\"message\":{{\"id\":\"m1\",\
             \"stop_reason\":\"tool_use\",\"content\":[{{\"type\":\"text\",\"text\":\"x\"}},\
             {{\"type\":\"tool_use\",\"id\":\"s1\",\"name\":\"StructuredOutput\",\
             \"input\":{input}}}]}}}}\n",
            time(1)
        );
        let mut a = AgentAbout::claude();
        a.push(&lines(&[user(0, json!("Do it."))]));
        a.push(&scrub(&call));
        assert!(a.gave().is_none(), "not before the call has succeeded");
        a.push(&lines(&[gets(2, "s1", "ok", false)]));
        assert_eq!(a.did().steps, 0);
        a.gave().unwrap()
    }

    #[test]
    fn a_structured_answer_keeps_its_order_and_its_kinds() {
        let gave = gives(
            r#"{"zeta_points":["b",1,true],"ready":false,"openCount":1.5,"nothing":null,
            "empty":[],"alpha":{"b":{"c":{"d":1}},"a":"x"},"mixed":[{"k":"v"},"plain",null],
            "summary":"Two things differ. More.","blank":""}"#,
        );
        assert!(gave.text.is_none() && !gave.cut);
        assert_eq!(gave.first, "Two things differ.");
        let field = |name: &str, label: &str, value: Value| json!({"name": name, "label": label, "value": value});
        let text = |t: &str| json!({"kind": "text", "text": t});
        let deep = field("c", "C", text(r#"{"d":1}"#));
        let want = json!([
            field(
                "zeta_points",
                "Zeta points",
                json!({"kind": "list", "items": ["b", "1", "true"], "more": 0})
            ),
            field("ready", "Ready", json!({"kind": "flag", "on": false})),
            field(
                "openCount",
                "Open Count",
                json!({"kind": "number", "text": "1.5"})
            ),
            field("nothing", "Nothing", json!({"kind": "empty"})),
            field("empty", "Empty", json!({"kind": "empty"})),
            field(
                "alpha",
                "Alpha",
                json!({"kind": "record", "fields": [
                field("b", "B", json!({"kind": "record", "fields": [deep]})),
                field("a", "A", text("x"))]})
            ),
            field(
                "mixed",
                "Mixed",
                json!({"kind": "records", "more": 0, "records": [
                [field("k", "K", text("v"))],
                [field("", "", text("plain"))],
                [field("", "", json!({"kind": "empty"}))]]})
            ),
            field("summary", "Summary", text("Two things differ. More.")),
            field("blank", "Blank", json!({"kind": "empty"})),
        ]);
        assert_eq!(serde_json::to_value(gave.fields.unwrap()).unwrap(), want);

        // One text under one name is a text answer.
        let gave = gives(r##"{"report":"# Report\n\nAll is well. Really."}"##);
        assert_eq!(
            gave.text.as_deref(),
            Some("# Report\n\nAll is well. Really.")
        );
        assert_eq!(gave.first, "All is well.");
        assert!(gave.fields.is_none());
        // No key that leads: the first text of several words, else their number.
        assert_eq!(
            gives(r#"{"z":"one","b":"two words","a":"three more words"}"#).first,
            "two words"
        );
        assert_eq!(gives(r#"{"z":"one","b":2}"#).first, "2 fields");
    }

    #[test]
    fn each_limit_of_a_structured_answer_is_told() {
        let value =
            |gave: &TermAgentGave, at: usize| gave.fields.as_ref().unwrap()[at].value.clone();
        let many: Vec<String> = (0..45).map(|i| format!("\"k{i}\":1")).collect();
        let gave = gives(&format!("{{{}}}", many.join(",")));
        assert_eq!((gave.fields.as_ref().unwrap().len(), gave.cut), (40, true));

        let gave = gives(&json!({"a": 1, "l": vec![1; 203]}).to_string());
        let TermAgentValue::List { items, more } = value(&gave, 1) else {
            panic!("a list");
        };
        assert_eq!((items.len(), more, gave.cut), (200, 3, true));

        let gave = gives(&json!({"a": 1, "l": vec![json!({"x": 1}); 104]}).to_string());
        let TermAgentValue::Records { records, more } = value(&gave, 1) else {
            panic!("records");
        };
        assert_eq!((records.len(), more, gave.cut), (100, 4, true));

        let gave = gives(&json!({"a": 1, "t": "é".repeat(VALUE_MAX + 1)}).to_string());
        let TermAgentValue::Text { text } = value(&gave, 1) else {
            panic!("a text");
        };
        assert_eq!((text.chars().count(), gave.cut), (VALUE_MAX, true));

        let texts: Vec<String> = (0..7).map(|_| "x".repeat(VALUE_MAX)).collect();
        let gave = gives(&json!({"a": 1, "l": texts}).to_string());
        let TermAgentValue::List { items, more } = value(&gave, 1) else {
            panic!("a list");
        };
        let all: usize = items.iter().map(String::len).sum();
        assert!(all <= ANSWER_MAX && all > ANSWER_MAX - VALUE_MAX, "{all}");
        assert_eq!((items.len() as u32 + more, gave.cut), (7, true));

        let gave = gives(&json!({"t": "y".repeat(ANSWER_MAX + 1)}).to_string());
        assert_eq!((gave.text.unwrap().len(), gave.cut), (ANSWER_MAX, true));
    }

    // --- the error

    #[test]
    fn an_error_is_trouble_only_while_it_is_the_last_thing() {
        let error = |n: i64, text: &str| {
            let mut v = says(n, "e1", "stop_sequence", text);
            v["isApiErrorMessage"] = json!(true);
            v
        };
        let start = user(0, json!("Do it."));
        let limit = "You have hit your weekly limit.";
        let a = fold(&[start.clone(), error(1, limit)]);
        let trouble = a.trouble().unwrap();
        assert_eq!((trouble.limit, trouble.at_unix), (true, Some(BASE + 1)));
        assert_eq!(trouble.text.as_deref(), Some(limit));
        assert!(a.gave().is_none() && a.words().is_none());
        let a = fold(&[start.clone(), error(1, "The model did not answer.")]);
        assert!(!a.trouble().unwrap().limit);
        let mut marked = error(1, "Come back later");
        marked["error"] = json!("rate_limit");
        assert!(fold(&[start.clone(), marked]).trouble().unwrap().limit);
        let went_on = says(2, "m2", "tool_use", "Going on.");
        assert!(fold(&[start, error(1, limit), went_on]).trouble().is_none());

        let error = |text: &str| {
            json!({"type": "message", "timestamp": time(1), "message": {"role": "assistant",
                "content": [], "stopReason": "error", "errorMessage": text}})
        };
        let a = fold_omp(vec![o_init("Do it.", ""), error(limit)]);
        let trouble = a.trouble().unwrap();
        assert_eq!((trouble.limit, trouble.at_unix), (true, Some(BASE + 1)));
        assert_eq!(trouble.text.as_deref(), Some(limit));
        let on = o_says(2, "toolUse", "Going on.");
        let a = fold_omp(vec![o_init("Do it.", ""), error("Broken pipe"), on]);
        assert!(a.trouble().is_none());

        assert!(is_usage_limit("You've hit your limit"));
        assert!(is_usage_limit("You've hit your Example 5 limit"));
        assert!(!is_usage_limit("You've hit your context limit"));
    }

    // --- texts

    // invariant:11 no secret leaves in a request, a field, a command or an error
    #[test]
    fn a_secret_is_gone_from_every_text() {
        let hidden = SECRET.replace("Synthetic", "Synth\u{200b}etic");
        let command = format!("curl -H 'x: {SECRET}' https://example.com");
        let mut error = says(9, "e1", "stop_sequence", &format!("Refused {SECRET}"));
        error["isApiErrorMessage"] = json!(true);
        let answer = json!({"a": {"b": {"c": {"d": SECRET}}}, "t": hidden, SECRET: 1});
        let a = fold(&[
            // The cut of the first sentences and of a later message falls into it.
            user(
                0,
                json!(format!("{} {SECRET} {hidden}", "x".repeat(FIRST_MAX - 10))),
            ),
            meta(
                1,
                "coordinator",
                &format!("{} {hidden}", "y".repeat(LATER_MAX - 12)),
            ),
            uses(2, "t1", "Bash", json!({"command": command})),
            gets(3, "t1", &format!("failed with {hidden}"), true),
            uses(4, "t2", "StructuredOutput", answer),
            gets(5, "t2", "ok", false),
            says(6, "m6", "tool_use", &format!("I use {hidden}")),
            error,
        ]);
        let text = told(&a).to_string();
        assert!(
            text.contains("curl -H") && text.contains("redacted"),
            "{text}"
        );
        for part in ["SyntheticAbout", "sk-Synth", "sk-Sy"] {
            assert!(!text.contains(part), "{part}: {text}");
        }
        assert!(a.gave().is_some() && a.trouble().is_some() && a.words().is_some());
        assert!(!format!("{a:?}").contains("curl"));
    }

    #[test]
    fn a_text_keeps_its_lines_and_loses_what_is_hidden() {
        let clean = clean_text(" a\r\nb\tc\u{1b}[1m\u{202e}d \n", 100).unwrap();
        assert_eq!((clean.text.as_str(), clean.cut), ("a\nb\tc[1md", false));
        let cut = clean_text("éééé", 3).unwrap();
        assert_eq!((cut.text.as_str(), cut.cut, cut.chars), ("ééé", true, 4));
        assert!(clean_text(" \u{200b}\n", 10).is_none());
        assert_eq!(clean_line("a\nb\u{200b}", 10).as_deref(), Some("a b"));
    }

    #[test]
    fn the_first_sentences_are_the_plain_ones() {
        let first = |t: &str| first_sentences(t, 40);
        for (text, want) in [
            (
                "# Title\n\n- an entry\n  goes on\n\n```\nlet a;\n```\nDo this. Then that.",
                "Do this. Then that.",
            ),
            ("# Title\nDo this.", "Do this."),
            (
                "| a | b |\n|---|---|\n\n1. one\n2) two\n\nDo it\nnow! Go.",
                "Do it now! Go.",
            ),
            ("You are the judge. Check the wire.", "Check the wire."),
            ("You are the judge.\n\nCheck the wire.", "Check the wire."),
            ("You are the judge.", "You are the judge."),
            ("You are the judge.\n\n- an entry", "You are the judge."),
            (
                "Read v1.2 of a.rs: it is short.",
                "Read v1.2 of a.rs: it is short.",
            ),
            ("**Done.** All is well.", "**Done.** All is well."),
            ("One. This is too long to fit in the rest of it.", "One."),
            ("- **the only** line", "**the only** line"),
            ("## Only a title", "Only a title"),
        ] {
            assert_eq!(first(text).as_deref(), Some(want), "{text}");
        }
        assert_eq!(first("12. 34 | --\n\n***"), None);
        assert_eq!(first(""), None);
        let long = "word ".repeat(30);
        let cut = first(&long).unwrap();
        assert!(
            cut.ends_with("word\u{2026}") && cut.chars().count() <= 40,
            "{cut}"
        );
        assert_eq!(
            said_in("Two things. More.", 160).as_deref(),
            Some("Two things.")
        );
        assert_eq!(said_in("42", 160).as_deref(), Some("42"));
    }

    #[test]
    fn a_result_is_found_again_where_it_is_quoted() {
        let long = "The first line of a \"result\" that is long enough,\nwith a break in it and \
            a \\ in it.";
        let node: Node =
            serde_json::from_str(&json!({"short": "no", "list": ["also no", long]}).to_string())
                .unwrap();
        let marks = node.marks();
        assert_eq!(marks.len(), 1);
        let found = |text: &str| reduced(text).contains(&marks[0]);
        assert!(found(&format!("Results:\n{long}")));
        assert!(found(&format!("Results: {}", json!({"a": long}))));
        let twice = json!({"a": json!({"b": long}).to_string()});
        assert!(found(&format!("Results: {twice}")));
        assert!(!found(
            "The first line of another result that is long enough"
        ));
        // White space alone is no mark: it would be found everywhere.
        assert!(Node::Text(" ".repeat(100)).marks().is_empty());
    }

    /// Not a test of a limit: it prints how long 8 MiB of each harness take. Run
    /// it with optimisation:
    /// `cargo test --profile fast -p kb-core about_speed -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement, for a build with optimisation"]
    fn about_speed() {
        let output = "a line of a file with some words in it\n".repeat(60);
        for is_omp in [false, true] {
            let mut records = vec![if is_omp {
                o_init("Do it.", "")
            } else {
                user(0, json!("Do it."))
            }];
            for n in 0..3200 {
                let id = format!("t{n}");
                let cmd = json!({"command": format!("rg -n word{n} src | head -20")});
                if is_omp {
                    records.push(o_uses(1, &id, "bash", cmd));
                    records.push(o_gets(2, &id, "bash", &output, false, json!({})));
                } else {
                    records.push(uses(1, &id, "Bash", cmd));
                    records.push(gets(2, &id, &output, false));
                }
            }
            let raw = lines(&if is_omp { omp(records) } else { records });
            let mut a = if is_omp {
                AgentAbout::omp(SID, CWD)
            } else {
                AgentAbout::claude()
            };
            let start = std::time::Instant::now();
            a.push(&scrub(&raw));
            println!(
                "omp={is_omp} bytes={} time={:?}",
                raw.len(),
                start.elapsed()
            );
            assert_eq!(a.did().steps, 3200);
        }
    }
}
