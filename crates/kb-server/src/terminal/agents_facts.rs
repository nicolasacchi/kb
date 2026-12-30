//! What the files of a session's agents say (AGENTS): the facts kept of each
//! file, and the one function that turns them into the answer. No request, no
//! runner and no clock in here: `agents_read` reads the files and says what
//! time it is.
//!
//! **Only facts.** Each state is read from a file: a result in the journal, the
//! harness's own flag, an error as an agent's last message, the file of an ended
//! run. "No end recorded" is all that `open` says. What is not known is left
//! out.
//!
//! **One sentence of an answer or an error, and no more transcript text.** Of an
//! agent's transcript this keeps times, counts, names of tools, one short target
//! per tool call, and the first sentence of the last answer or error, which the
//! list sends for an agent that finished or failed (AGENTDATA). Of a result in
//! the journal it keeps that sentence and up to three short pieces, never sent,
//! by which the result is found again in the request of a later agent. What an
//! agent was asked, did and gave back in full is `agents_about`'s, for one agent
//! at a time.
//!
//! The lines of a transcript and of a journal go through the secrets scrub
//! before they are parsed. The other two files (the end of a run, what is known
//! of an agent at its start) are parsed as they are, so [`clean`] is what
//! protects them: it scrubs a text as a whole before it is cut. Every text that
//! is kept must go through it or its sisters in `kb_core::sessions::agent_about`,
//! whatever file it is from.
//!
//! **Bounded.** The session can write these files itself, so their number of
//! entries is no bound: [`MAX_RUN_AGENTS`] and the other limits below are.
//!
//! **The layout is the harness's own and changes without notice.** An unknown
//! record or field is passed over, a missing one is a missing fact.

use std::collections::{HashMap, HashSet, VecDeque};

use kb_core::session_scrub::{scrub_transcript, ScrubOptions};
use kb_core::sessions::agent_about::{
    clean_line, host_of, is_claude_limit, is_usage_limit, opened_files, reduced, said_by_call,
    said_in, Node, SAID_MAX,
};
use serde::Deserialize;
use serde_json::Value;

use crate::terminal::agents::{
    TermAgent, TermAgentCounts, TermAgentPending, TermAgentRef, TermAgentRun, TermAgentRunStatus,
    TermAgentState, TermAgentTool, TermAgentWhy, TermAgentsAnswer, SCHEMA,
};
use crate::terminal::wire::{FsAgentFile, FsAgentFileKind, FsSide};

/// Nothing written for this long and no end recorded: no longer called running.
pub(crate) const NO_END_SECS: i64 = 60 * 60;
/// Longest text on the wire, in characters.
const TEXT_MAX: usize = 120;
/// A run's files may still change for a moment after its result file is
/// written. A change later than this means that the run was started again.
const REOPENED_MS: i64 = 60 * 1000;
/// How many messages back a repeated message id is still known.
const RECENT_MESSAGES: usize = 32;
/// Most agents kept of one run's journal and of its result file; the rest is
/// counted. The files the runner lists do not bound these entries.
const MAX_RUN_AGENTS: usize = 1000;
/// Most agents of runs in one answer. A run over it is told by its counts, as
/// an older one is; the newest run and the one asked for always come whole.
const MAX_ROWS: usize = 2000;
/// Most phases of a run.
const MAX_PHASES: usize = 100;
/// Most tool calls of one message that are kept as open.
const MAX_PENDING: usize = 256;
/// Most agents that one is said to work on the result of.
const MAX_AFTER: usize = 12;
/// The longest key of a journal entry that is kept.
const KEY_MAX: usize = 256;
/// How a Claude agent hands its answer to whoever started it. Its result is
/// then the last message, with no words after it.
const HANDBACK_TOOL: &str = "SubagentHandback";
/// How the harness's own note begins when the operator stopped an agent.
const INTERRUPTED: &str = "[Request interrupted";

/// A short text of the harness as it may be kept and sent: secrets removed from
/// the whole of it, then one line without control, invisible and reordering
/// characters, then cut.
pub(crate) fn clean(text: &str) -> Option<String> {
    clean_line(text, TEXT_MAX)
}

fn text_at<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key)?.as_str()
}

fn clean_at(v: &Value, key: &str) -> Option<String> {
    clean(text_at(v, key)?)
}

fn unix_of(text: &str) -> Option<i64> {
    let at = chrono::DateTime::parse_from_rfc3339(text).ok()?;
    Some(at.timestamp())
}

/// An id that the runner takes as a part of a file name.
pub(crate) fn is_token(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub(crate) fn why_of(limit: bool) -> TermAgentWhy {
    if limit {
        TermAgentWhy::Limit
    } else {
        TermAgentWhy::Error
    }
}

/// How the last message of a transcript leaves the agent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum AgentLast {
    /// Somebody is still to act, or nothing was said yet.
    #[default]
    Going,
    /// The agent finished its answer and called no tool.
    Answered,
    /// The message is an error.
    Failed(TermAgentWhy),
    /// The agent was told to stop.
    Aborted,
}

/// What the agent wrote, each message once. Claude writes a message in several
/// records with one id, and each carries the figure so far.
#[derive(Default)]
struct Written {
    total: u64,
    any: bool,
    recent: VecDeque<(String, u64)>,
}

impl Written {
    fn add(&mut self, id: Option<&str>, tokens: u64) {
        self.any = true;
        let Some(id) = id else {
            self.total += tokens;
            return;
        };
        if let Some((_, had)) = self.recent.iter_mut().find(|(known, _)| known == id) {
            self.total += tokens.saturating_sub(*had);
            *had = tokens.max(*had);
            return;
        }
        self.total += tokens;
        self.recent.push_back((id.to_string(), tokens));
        if self.recent.len() > RECENT_MESSAGES {
            self.recent.pop_front();
        }
    }
}

/// A tool call without a result.
struct Call {
    id: String,
    tool: TermAgentTool,
    /// One sentence of the answer it hands over. It counts when the call
    /// succeeds.
    said: Option<String>,
}

/// The facts of one agent's transcript, folded line by line.
#[derive(Default)]
pub(crate) struct AgentFacts {
    /// omp keeps other files beside its agents: `Some(false)` is one of those.
    /// Known from the first record.
    is_agent: Option<bool>,
    first_unix: Option<i64>,
    last_unix: Option<i64>,
    model: Option<String>,
    agent_type: Option<String>,
    tools: u32,
    errors: u32,
    written: Written,
    message: Option<String>,
    pending: Vec<Call>,
    last_tool: Option<TermAgentTool>,
    last: AgentLast,
    /// One sentence of the answer or of the error that `last` is about. New work
    /// clears it.
    said: Option<String>,
    /// One sentence of the last answer that was handed over with a call. It
    /// counts before `said`, as in the answer about one agent.
    handed: Option<String>,
    /// omp: the agent was put away, and no message came after that.
    exited: bool,
}

impl AgentFacts {
    /// Fold complete lines in. The scrub runs on the bytes before anything is
    /// parsed; it keeps every line's structure (see
    /// `conv_tail_cache::Entry::ingest` on why a part can be scrubbed alone).
    pub(crate) fn ingest(&mut self, omp: bool, raw: &str) {
        let (lines, _) = scrub_transcript(raw, &ScrubOptions::secrets_only());
        for line in lines.lines() {
            let Ok(record) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if omp {
                self.omp_record(&record);
            } else {
                self.claude_record(&record, line);
            }
        }
    }

    fn message_at(&mut self, record: &Value) -> Option<i64> {
        let at = text_at(record, "timestamp").and_then(unix_of);
        self.first_unix = self.first_unix.or(at);
        self.last_unix = at.or(self.last_unix);
        at
    }

    /// The agent says something new. All calls of a message have their result
    /// before the next one, so one that is still open now never gets one.
    fn new_message(&mut self, id: Option<&str>) {
        if id.is_none() || self.message.as_deref() != id {
            self.pending.clear();
            self.said = None;
            self.message = id.map(str::to_string);
        }
    }

    fn started(
        &mut self,
        id: &str,
        name: &str,
        input: Option<&Value>,
        at: Option<i64>,
        said: Option<String>,
    ) {
        let name = clean(name).unwrap_or_else(|| "tool".to_string());
        let tool = TermAgentTool {
            target: input.and_then(|i| target(&name, i)),
            name,
            at_unix: at,
        };
        self.tools = self.tools.saturating_add(1);
        self.last_tool = Some(tool.clone());
        if self.pending.len() < MAX_PENDING {
            self.pending.push(Call {
                id: id.to_string(),
                tool,
                said,
            });
        }
    }

    /// A tool call has its result. Answers whether the agent handed over its
    /// answer with it.
    fn returned(&mut self, id: &str, failed: bool) -> bool {
        let at = self.pending.iter().position(|c| c.id == id);
        let call = at.map(|at| self.pending.remove(at));
        self.errors = self.errors.saturating_add(u32::from(failed));
        let Some(call) = call.filter(|_| !failed) else {
            return false;
        };
        self.handed = call.said.or(self.handed.take());
        call.tool.name == HANDBACK_TOOL
    }

    /// One record of a Claude transcript. Only the messages count: the other
    /// records can carry copies of them, and times from before the agent.
    fn claude_record(&mut self, record: &Value, line: &str) {
        self.is_agent = Some(true);
        let kind = text_at(record, "type").unwrap_or_default();
        if kind != "assistant" && kind != "user" {
            return;
        }
        let Some(message) = record.get("message") else {
            return;
        };
        let at = self.message_at(record);
        let blocks = message.get("content").and_then(Value::as_array);
        let blocks = blocks.map_or(&[][..], Vec::as_slice);
        self.last = AgentLast::Going;
        if kind == "user" {
            self.said = None;
            for block in blocks {
                if text_at(block, "type") == Some("tool_result") {
                    let failed = block.get("is_error").and_then(Value::as_bool) == Some(true);
                    let id = text_at(block, "tool_use_id").unwrap_or_default();
                    if self.returned(id, failed) {
                        self.last = AgentLast::Answered;
                    }
                }
            }
            let mut said = blocks.iter().filter_map(|b| text_at(b, "text"));
            let interrupted = |t: &str| t.starts_with(INTERRUPTED);
            if text_at(message, "content").is_some_and(interrupted) || said.any(interrupted) {
                self.last = AgentLast::Aborted;
            }
            return;
        }
        let id = text_at(message, "id");
        self.new_message(id);
        if record.get("isApiErrorMessage").and_then(Value::as_bool) == Some(true) {
            let said = texts_of(blocks);
            self.last = AgentLast::Failed(why_of(is_claude_limit(record, &said)));
            self.said = said_in(&said, SAID_MAX);
            return;
        }
        // The harness's own messages carry a name in angle brackets here.
        let model = text_at(message, "model").filter(|m| !m.starts_with('<'));
        self.model = model.and_then(clean).or(self.model.take());
        let usage = message.get("usage");
        if let Some(n) = usage.and_then(|u| u.get("output_tokens")?.as_u64()) {
            self.written.add(id, n);
        }
        for (index, block) in blocks.iter().enumerate() {
            if text_at(block, "type") == Some("tool_use") {
                let name = text_at(block, "name").unwrap_or_default();
                let id = text_at(block, "id").unwrap_or_default();
                let said = said_by_call(line, index, name, SAID_MAX);
                self.started(id, name, block.get("input"), at, said);
            }
        }
        if text_at(message, "stop_reason") == Some("end_turn") && self.pending.is_empty() {
            self.last = AgentLast::Answered;
            // The first record of the message that has words has its first
            // sentence.
            if self.said.is_none() {
                self.said = said_in(&texts_of(blocks), SAID_MAX);
            }
        }
    }

    /// One record of an omp transcript.
    fn omp_record(&mut self, record: &Value) {
        let kind = text_at(record, "type").unwrap_or_default();
        let is_agent = *self
            .is_agent
            .get_or_insert(matches!(kind, "title" | "session"));
        if !is_agent {
            return;
        }
        match kind {
            "session" => {
                self.message_at(record);
            }
            "session_init" => {
                self.agent_type = clean_at(record, "agent").or(self.agent_type.take());
                self.model = clean_at(record, "resolvedModel").or(self.model.take());
            }
            "model_change" => {
                self.model = clean_at(record, "model").or(self.model.take());
            }
            "custom" => {
                // omp writes this when it puts an agent away. More records can
                // follow a message without being one, so only a message says
                // that the agent works again.
                if text_at(record, "customType") == Some("session_exit") {
                    self.exited = true;
                }
            }
            "message" => self.omp_message(record),
            _ => {}
        }
    }

    fn omp_message(&mut self, record: &Value) {
        let Some(message) = record.get("message") else {
            return;
        };
        let at = self.message_at(record);
        self.exited = false;
        self.last = AgentLast::Going;
        self.said = None;
        match text_at(message, "role").unwrap_or_default() {
            "toolResult" => {
                let failed = message.get("isError").and_then(Value::as_bool) == Some(true);
                self.returned(text_at(message, "toolCallId").unwrap_or_default(), failed);
            }
            "assistant" => {
                self.new_message(None);
                let usage = message.get("usage");
                if let Some(n) = usage.and_then(|u| u.get("output")?.as_u64()) {
                    self.written.add(None, n);
                }
                let blocks = message.get("content").and_then(Value::as_array);
                let blocks = blocks.map_or(&[][..], Vec::as_slice);
                for block in blocks {
                    if text_at(block, "type") == Some("toolCall") {
                        let name = text_at(block, "name").unwrap_or_default();
                        let id = text_at(block, "id").unwrap_or_default();
                        self.started(id, name, block.get("arguments"), at, None);
                    }
                }
                self.last = match text_at(message, "stopReason").unwrap_or_default() {
                    "error" => {
                        let said = text_at(message, "errorMessage").unwrap_or_default();
                        self.said = said_in(said, SAID_MAX);
                        AgentLast::Failed(why_of(is_usage_limit(said)))
                    }
                    "aborted" => AgentLast::Aborted,
                    "stop" if self.pending.is_empty() => {
                        self.said = said_in(&texts_of(blocks), SAID_MAX);
                        AgentLast::Answered
                    }
                    _ if self.pending.is_empty() => AgentLast::Answered,
                    _ => AgentLast::Going,
                };
            }
            _ => {}
        }
    }
}

/// The words of a message.
fn texts_of(blocks: &[Value]) -> String {
    let texts = blocks
        .iter()
        .filter(|b| text_at(b, "type") == Some("text"))
        .filter_map(|b| text_at(b, "text"));
    texts.collect::<Vec<_>>().join("\n")
}

/// What a tool call works on, in a few words: a file's name without its folder,
/// a search pattern, a host, or for a command its description or omp's short
/// intent, else its first line. Nothing for a tool this does not know.
fn target(tool: &str, input: &Value) -> Option<String> {
    let text = |keys: &[&str]| {
        keys.iter()
            .filter_map(|k| text_at(input, k))
            .find(|t| !t.trim().is_empty())
    };
    let found = match tool.to_ascii_lowercase().as_str() {
        "bash" | "powershell" => match text(&["description", "i"]) {
            Some(said) => said,
            None => text(&["command"])?.lines().find(|l| !l.trim().is_empty())?,
        },
        "read" | "edit" | "multiedit" | "write" | "notebookedit" => {
            // An omp edit has no path of its own: its input names the files.
            let named = text(&["file_path", "notebook_path", "path"]);
            let path = named.or_else(|| opened_files(text(&["input"])?).next())?;
            path.trim_end_matches('/').rsplit('/').next()?
        }
        "grep" | "glob" | "find" | "websearch" | "web_search" => {
            text(&["pattern", "query", "path"])?
        }
        "webfetch" | "web_fetch" => host_of(text(&["url"])?)?,
        _ => return None,
    };
    clean(found)
}

/// One agent that a run started.
struct Started {
    key: String,
    id: String,
    label: Option<String>,
    phase: Option<String>,
    /// How many results the journal had before it was started.
    before: usize,
}

/// What is kept of the result of one agent.
#[derive(Default)]
struct Handed {
    said: Option<String>,
    /// By these it is found again in the request of a later agent. Never sent.
    marks: Vec<String>,
}

/// The one field of a `result` line that has text in it, with its keys in the
/// order they were written.
#[derive(Deserialize)]
struct ResultLine {
    #[serde(default)]
    result: Node,
}

/// The journal of a run: which agents it started, and which have a result.
#[derive(Default)]
pub(crate) struct JournalFacts {
    /// At most [`MAX_RUN_AGENTS`].
    started: Vec<Started>,
    /// The ids in `started`.
    ids: HashSet<String>,
    /// Those of `ids` that have a result.
    results: HashMap<String, Handed>,
    /// Their ids in the order the results came.
    order: Vec<String>,
    /// How many starts were left out.
    more: u32,
}

/// One agent of a run with the ids it had before.
struct Tried<'a> {
    now: &'a Started,
    earlier: Vec<&'a str>,
}

impl JournalFacts {
    pub(crate) fn ingest(&mut self, raw: &str) {
        let (lines, _) = scrub_transcript(raw, &ScrubOptions::secrets_only());
        for line in lines.lines() {
            let Ok(record) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let Some(id) = text_at(&record, "agentId").filter(|id| is_token(id)) else {
                continue;
            };
            match text_at(&record, "type") {
                Some("started") if !self.ids.contains(id) => {
                    if self.started.len() >= MAX_RUN_AGENTS {
                        self.more = self.more.saturating_add(1);
                        continue;
                    }
                    self.ids.insert(id.to_string());
                    let key = text_at(&record, "key").filter(|k| k.len() <= KEY_MAX);
                    self.started.push(Started {
                        key: key.unwrap_or(id).to_string(),
                        id: id.to_string(),
                        label: clean_at(&record, "label"),
                        phase: clean_at(&record, "phase"),
                        before: self.order.len(),
                    });
                }
                Some("result") if self.ids.contains(id) => {
                    let result = serde_json::from_str::<ResultLine>(line);
                    let result = result.map(|l| l.result).unwrap_or_default();
                    let handed = Handed {
                        said: result.said(SAID_MAX),
                        marks: result.marks(),
                    };
                    if self.results.insert(id.to_string(), handed).is_none() {
                        self.order.push(id.to_string());
                    }
                }
                _ => {}
            }
        }
    }

    /// The agents in the order they were first started. One that is started
    /// again has a new id and the key of the old one, which then never gets a
    /// result: both are one agent. An id that has its result is not replaced.
    fn agents(&self) -> Vec<Tried<'_>> {
        let mut agents: Vec<Tried<'_>> = Vec::new();
        // By key, the agent that has no result yet. There is at most one: the
        // next start with the key takes its place.
        let mut waiting: HashMap<&str, usize> = HashMap::new();
        for s in &self.started {
            let at = match waiting.remove(s.key.as_str()) {
                Some(at) => {
                    let tried = &mut agents[at];
                    tried.earlier.push(tried.now.id.as_str());
                    tried.now = s;
                    at
                }
                None => {
                    agents.push(Tried {
                        now: s,
                        earlier: Vec::new(),
                    });
                    agents.len() - 1
                }
            };
            if !self.results.contains_key(&s.id) {
                waiting.insert(&s.key, at);
            }
        }
        agents
    }

    /// The results that were there before the agent `id` was started, in their
    /// order: never its own, and none of an earlier try, which has none. `None`:
    /// its start is not in what is read of the journal.
    fn before(&self, id: &str) -> Option<impl Iterator<Item = (&str, &Handed)>> {
        let started = self.started.iter().find(|s| s.id == id)?;
        let before = self.order[..started.before].iter();
        Some(before.filter_map(move |id| Some((id.as_str(), self.results.get(id)?))))
    }

    /// The ids that each agent had before, for those that had any.
    fn earlier(&self) -> HashMap<&str, Vec<String>> {
        let again = self.agents().into_iter().filter(|t| !t.earlier.is_empty());
        again
            .map(|t| {
                let ids = t.earlier.iter().map(|e| (*e).to_string()).collect();
                (t.now.id.as_str(), ids)
            })
            .collect()
    }
}

/// One agent in the file of an ended run.
struct EndedAgent {
    id: Option<String>,
    label: Option<String>,
    phase: Option<String>,
    agent_type: Option<String>,
    model: Option<String>,
    tries: u32,
    state: TermAgentState,
    why: Option<TermAgentWhy>,
    /// One sentence of its error.
    said: Option<String>,
    started_unix: Option<i64>,
    ended_unix: Option<i64>,
    duration_ms: Option<u64>,
    tools: Option<u32>,
    context_tokens: Option<u64>,
}

/// The file that is written when a run ends.
pub(crate) struct RunFacts {
    status: TermAgentRunStatus,
    /// One sentence of the run's own error.
    said: Option<String>,
    name: Option<String>,
    task_id: Option<String>,
    phases: Vec<String>,
    started_unix: Option<i64>,
    ended_unix: Option<i64>,
    duration_ms: Option<u64>,
    /// At most [`MAX_RUN_AGENTS`].
    agents: Vec<EndedAgent>,
    /// How many agents were left out.
    more: u32,
}

impl RunFacts {
    /// `None` when the text is not such a file. The document holds prompts and
    /// results too; it is dropped here, and each text kept of it is cleaned. Of
    /// an error one sentence is kept.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(text).ok()?;
        v.as_object()?;
        let int = |v: &Value, key: &str| v.get(key)?.as_i64();
        let count = |v: &Value, key: &str| v.get(key)?.as_u64();
        let secs = |v: &Value, key: &str| int(v, key).map(|ms| ms / 1000);
        let list = |key: &str| v.get(key).and_then(Value::as_array).into_iter().flatten();

        let mut agents = Vec::new();
        let mut more = 0u32;
        for a in list("workflowProgress") {
            if text_at(a, "type") != Some("workflow_agent") {
                continue;
            }
            if agents.len() >= MAX_RUN_AGENTS {
                more = more.saturating_add(1);
                continue;
            }
            // Any other word is an agent that was still on its way when the run
            // ended.
            let state = match text_at(a, "state") {
                Some("done") => TermAgentState::Finished,
                Some("error") => TermAgentState::Failed,
                _ => TermAgentState::Stopped,
            };
            let failed = state == TermAgentState::Failed;
            let error = text_at(a, "error").filter(|_| failed);
            let ended = state != TermAgentState::Stopped;
            agents.push(EndedAgent {
                id: text_at(a, "agentId")
                    .filter(|id| is_token(id))
                    .map(str::to_string),
                label: clean_at(a, "label"),
                phase: clean_at(a, "phaseTitle"),
                agent_type: clean_at(a, "agentType"),
                model: clean_at(a, "model"),
                tries: count(a, "attempt")
                    .and_then(|n| u32::try_from(n).ok())
                    .map_or(1, |n| n.max(1)),
                state,
                why: failed.then(|| why_of(is_usage_limit(error.unwrap_or_default()))),
                said: error.and_then(|e| said_in(e, SAID_MAX)),
                started_unix: secs(a, "startedAt"),
                ended_unix: secs(a, "lastProgressAt").filter(|_| ended),
                duration_ms: count(a, "durationMs"),
                tools: count(a, "toolCalls").and_then(|n| u32::try_from(n).ok()),
                context_tokens: count(a, "tokens"),
            });
        }
        let mut phases: Vec<String> = list("phases")
            .filter_map(|p| clean_at(p, "title"))
            .take(MAX_PHASES)
            .collect();
        if phases.is_empty() {
            phases = list("workflowProgress")
                .filter(|p| text_at(p, "type") == Some("workflow_phase"))
                .filter_map(|p| clean_at(p, "title"))
                .take(MAX_PHASES)
                .collect();
        }
        Some(Self {
            status: match text_at(&v, "status") {
                Some("completed") => TermAgentRunStatus::Completed,
                Some("failed" | "error") => TermAgentRunStatus::Failed,
                Some("killed") => TermAgentRunStatus::Killed,
                _ => TermAgentRunStatus::Ended,
            },
            said: text_at(&v, "error").and_then(|e| said_in(e, SAID_MAX)),
            name: clean_at(&v, "workflowName"),
            task_id: clean_at(&v, "taskId"),
            phases,
            started_unix: secs(&v, "startTime"),
            ended_unix: text_at(&v, "timestamp").and_then(unix_of),
            duration_ms: count(&v, "durationMs"),
            agents,
            more,
        })
    }
}

/// What the harness wrote about a Claude agent when it started it.
#[derive(Default)]
struct Meta {
    label: Option<String>,
    phase: Option<String>,
    agent_type: Option<String>,
    model: Option<String>,
    parent: Option<String>,
    finished: bool,
}

impl Meta {
    fn of(file: Option<&FsAgentFile>) -> Self {
        let text = file.and_then(|f| f.meta.as_deref());
        let Some(v) = text.and_then(|t| serde_json::from_str::<Value>(t).ok()) else {
            return Self::default();
        };
        Self {
            label: clean_at(&v, "description"),
            phase: clean_at(&v, "workflowPhase"),
            agent_type: clean_at(&v, "agentType"),
            model: clean_at(&v, "model"),
            parent: text_at(&v, "parentAgentId")
                .filter(|id| is_token(id))
                .map(str::to_string),
            finished: v.get("finished").and_then(Value::as_bool) == Some(true),
        }
    }
}

/// How far a file is read, and what was found in it.
#[derive(Default)]
pub(crate) struct Reading<T> {
    pub inode: u64,
    pub offset: u64,
    /// The size of the file when it was read last.
    seen: u64,
    /// More is there than was read: the facts are not the whole story yet.
    behind: bool,
    /// The file as it was then cannot be read: not asked for again until it
    /// changes.
    lost: bool,
    pub facts: T,
}

impl<T> Reading<T> {
    /// Nothing of `file` is known yet.
    fn is_new_for(&self, file: &FsAgentFile) -> bool {
        self.inode != file.inode
    }

    fn is_due(&self, file: &FsAgentFile) -> bool {
        self.is_new_for(file) || self.behind || file.size > self.seen
    }

    /// Whether the facts are all that `file` says.
    fn is_whole_for(&self, file: &FsAgentFile) -> bool {
        !self.is_due(file) && !self.lost
    }

    /// Record where a read ended.
    pub(crate) fn advance(&mut self, offset: u64, size: u64, behind: bool) {
        self.offset = offset;
        self.seen = size;
        self.behind = behind;
        self.lost = false;
    }

    /// `file` cannot be read.
    fn lost(file: &FsAgentFile) -> Self
    where
        T: Default,
    {
        Self {
            inode: file.inode,
            seen: file.size,
            lost: true,
            ..Self::default()
        }
    }
}

/// One agent's file: its run and its id.
pub(crate) type AgentKey = (Option<String>, String);

/// One file that is to be read next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Wanted {
    Run(String),
    Journal(String),
    Agent(AgentKey),
}

/// How a run stands, before its rows are made.
enum Stand<'a> {
    Open,
    NoEnd,
    /// An end is recorded; what it says when that is read.
    Ended(Option<&'a RunFacts>),
}

/// Everything known about the agents of one session: the last listing of their
/// files, and the facts read from them so far.
#[derive(Default)]
pub(crate) struct Held {
    pub omp: bool,
    files: Vec<FsAgentFile>,
    /// Where in `files` an agent is: each row asks for its file.
    agent_at: HashMap<AgentKey, usize>,
    more: u32,
    pub agents: HashMap<AgentKey, Reading<AgentFacts>>,
    pub journals: HashMap<String, Reading<JournalFacts>>,
    pub runs: HashMap<String, Reading<Option<RunFacts>>>,
}

fn key_of(file: &FsAgentFile) -> AgentKey {
    (file.run.clone(), file.id.clone().unwrap_or_default())
}

impl Held {
    pub(crate) fn new(omp: bool) -> Self {
        Self {
            omp,
            ..Self::default()
        }
    }

    /// The runner cannot read this file.
    pub(crate) fn give_up(&mut self, wanted: &Wanted) {
        let Some(file) = self.file(wanted).cloned() else {
            return;
        };
        match wanted {
            Wanted::Run(run) => {
                self.runs.insert(run.clone(), Reading::lost(&file));
            }
            Wanted::Journal(run) => {
                self.journals.insert(run.clone(), Reading::lost(&file));
            }
            Wanted::Agent(key) => {
                self.agents.insert(key.clone(), Reading::lost(&file));
            }
        }
    }

    /// Take a new listing. What was read of a file that is gone, was replaced or
    /// got shorter is dropped.
    pub(crate) fn list(&mut self, files: Vec<FsAgentFile>, more: u32) {
        // One row per id: two omp folders could hold a file of the same name.
        let mut known = HashSet::new();
        self.files = files;
        self.files
            .retain(|f| f.kind != FsAgentFileKind::Agent || known.insert(key_of(f)));
        let is_agent = |(_, f): &(usize, &FsAgentFile)| f.kind == FsAgentFileKind::Agent;
        let agents = self.files.iter().enumerate().filter(is_agent);
        self.agent_at = agents.map(|(at, f)| (key_of(f), at)).collect();
        self.more = more;
        let mut now: HashMap<(FsAgentFileKind, AgentKey), (u64, u64)> = HashMap::new();
        for f in &self.files {
            now.insert((f.kind, key_of(f)), (f.inode, f.size));
        }
        let kept = |kind: FsAgentFileKind, key: AgentKey, inode: u64, offset: u64| {
            now.get(&(kind, key))
                .is_some_and(|(i, size)| *i == inode && *size >= offset)
        };
        let of_run = |run: &String| (Some(run.clone()), String::new());
        self.agents
            .retain(|key, r| kept(FsAgentFileKind::Agent, key.clone(), r.inode, r.offset));
        self.journals
            .retain(|run, r| kept(FsAgentFileKind::Journal, of_run(run), r.inode, r.offset));
        self.runs
            .retain(|run, r| kept(FsAgentFileKind::Run, of_run(run), r.inode, r.offset));
    }

    fn of_kind(&self, kind: FsAgentFileKind) -> impl Iterator<Item = &FsAgentFile> {
        self.files.iter().filter(move |f| f.kind == kind)
    }

    fn run_file(&self, kind: FsAgentFileKind, run: &str) -> Option<&FsAgentFile> {
        self.of_kind(kind).find(|f| f.run.as_deref() == Some(run))
    }

    fn agent_file(&self, run: Option<&str>, id: &str) -> Option<&FsAgentFile> {
        let key = (run.map(str::to_string), id.to_string());
        self.files.get(*self.agent_at.get(&key)?)
    }

    /// The listed file of `wanted`.
    pub(crate) fn file(&self, wanted: &Wanted) -> Option<&FsAgentFile> {
        match wanted {
            Wanted::Run(run) => self.run_file(FsAgentFileKind::Run, run),
            Wanted::Journal(run) => self.run_file(FsAgentFileKind::Journal, run),
            Wanted::Agent((run, id)) => self.agent_file(run.as_deref(), id),
        }
    }

    /// The runs, newest first.
    fn run_ids(&self) -> Vec<&str> {
        let mut runs: Vec<&str> = Vec::new();
        // The listing is newest first already.
        for f in &self.files {
            if let Some(run) = f.run.as_deref() {
                if !runs.contains(&run) {
                    runs.push(run);
                }
            }
        }
        runs
    }

    /// When a file of the run last changed, its result file and its script left
    /// out.
    fn worked_ms(&self, run: &str) -> Option<i64> {
        let of_work = |f: &&FsAgentFile| {
            f.run.as_deref() == Some(run)
                && matches!(f.kind, FsAgentFileKind::Agent | FsAgentFileKind::Journal)
        };
        self.files.iter().filter(of_work).map(|f| f.mtime_ms).max()
    }

    fn stand(&self, run: &str, now: i64) -> Stand<'_> {
        let worked = self.worked_ms(run);
        if let Some(end) = self.run_file(FsAgentFileKind::Run, run) {
            if worked.is_none_or(|ms| ms <= end.mtime_ms + REOPENED_MS) {
                let read = self.runs.get(run).filter(|r| !r.is_due(end));
                return Stand::Ended(read.and_then(|r| r.facts.as_ref()));
            }
        }
        let script = self.run_file(FsAgentFileKind::Script, run);
        let newest = worked.or(script.map(|f| f.mtime_ms));
        if newest.is_none_or(|ms| now - ms / 1000 >= NO_END_SECS) {
            Stand::NoEnd
        } else {
            Stand::Open
        }
    }

    /// Whether a run is sent with its agents: one that goes on, the newest, and
    /// the one asked for.
    fn is_shown(at: usize, run: &str, stand: &Stand<'_>, asked: Option<&str>) -> bool {
        at == 0 || matches!(stand, Stand::Open) || asked == Some(run)
    }

    /// The journal of a run, when all of it is read. A run without one has
    /// nothing to tell, which is not the same as not knowing it yet.
    fn journal(&self, run: &str) -> Result<Option<&JournalFacts>, ()> {
        let Some(file) = self.run_file(FsAgentFileKind::Journal, run) else {
            return Ok(None);
        };
        match self.journals.get(run) {
            Some(r) if r.is_whole_for(file) => Ok(Some(&r.facts)),
            _ => Err(()),
        }
    }

    /// The files to read, the most telling first: the journals of the runs that
    /// have not ended and of the ended ones that are sent with their agents, the
    /// files of the ended runs, then the agents from the newest on. Never the
    /// agents of an ended run.
    pub(crate) fn wanted(&self, now: i64, asked: Option<&str>) -> Vec<Wanted> {
        let mut journals = Vec::new();
        let mut ends = Vec::new();
        // For the runs whose agents are read: whether the finished ones are too.
        let mut open: HashMap<&str, bool> = HashMap::new();
        for (at, run) in self.run_ids().into_iter().enumerate() {
            let stand = self.stand(run, now);
            let shown = Self::is_shown(at, run, &stand, asked);
            let ended = matches!(stand, Stand::Ended(_));
            if (shown || !ended) && self.journal_due(run) {
                journals.push(Wanted::Journal(run.to_string()));
            }
            if ended {
                let file = self.run_file(FsAgentFileKind::Run, run);
                if file.is_some_and(|f| self.runs.get(run).is_none_or(|r| r.is_due(f))) {
                    ends.push(Wanted::Run(run.to_string()));
                }
                continue;
            }
            open.insert(run, shown);
        }
        let agents = self.of_kind(FsAgentFileKind::Agent).filter(|f| {
            let key = key_of(f);
            match self.agents.get(&key) {
                // Something else than an agent is looked at once.
                Some(r) if r.facts.is_agent == Some(false) => return false,
                Some(r) if !r.is_due(f) => return false,
                _ => {}
            }
            let Some(run) = f.run.as_deref() else {
                return true;
            };
            match open.get(run) {
                None => false,
                Some(true) => true,
                // Of a run told by its counts only, an agent with a result has
                // nothing to add.
                Some(false) => {
                    let journal = self.journals.get(run);
                    !journal.is_some_and(|j| j.facts.results.contains_key(&key.1))
                }
            }
        });
        let agents = agents.map(|f| Wanted::Agent(key_of(f)));
        journals.into_iter().chain(ends).chain(agents).collect()
    }

    /// The file selector of a listed agent, for the route that reads its turns:
    /// `None` for a pair that is not in the listing.
    pub(crate) fn side_of(&self, run: Option<&str>, id: &str) -> Option<FsSide> {
        let file = self.agent_file(run, id)?;
        Some(FsSide::Agent {
            run: file.run.clone(),
            parent: file.parent.clone(),
            id: id.to_string(),
        })
    }

    /// The inode and the size of the listed file of an agent.
    pub(crate) fn place_of(&self, run: Option<&str>, id: &str) -> Option<(u64, u64)> {
        self.agent_file(run, id).map(|f| (f.inode, f.size))
    }

    /// Whether there is more to read of the journal of `run`.
    pub(crate) fn journal_due(&self, run: &str) -> bool {
        let file = self.run_file(FsAgentFileKind::Journal, run);
        file.is_some_and(|f| self.journals.get(run).is_none_or(|r| r.is_due(f)))
    }

    /// Whether a listed file is an agent; `None` when only a read can tell.
    pub(crate) fn is_agent(&self, key: &AgentKey) -> Option<bool> {
        if !self.omp {
            return Some(true);
        }
        let read = self.agents.get(key).and_then(|r| r.facts.is_agent);
        let output = self.agent_file(key.0.as_deref(), &key.1);
        // omp writes a result beside an agent and beside nothing else.
        read.or(output.filter(|f| f.has_output).map(|_| true))
    }

    /// The answer: every run and every agent as the files have them at `now`
    /// (unix seconds, when they were listed).
    pub(crate) fn answer(
        &self,
        session_id: &str,
        now: i64,
        asked: Option<&str>,
    ) -> TermAgentsAnswer {
        let mut runs: Vec<TermAgentRun> = Vec::new();
        let (mut rows, mut more) = (0, self.more);
        for (at, run) in self.run_ids().into_iter().enumerate() {
            let mut row = self.run_row(at, run, now, asked);
            rows += row.agents.len();
            if rows > MAX_ROWS && at > 0 && asked != Some(run) {
                rows -= row.agents.len();
                row.agents_omitted = true;
                row.agents = Vec::new();
            }
            more = more.saturating_add(self.unlisted(run, now));
            runs.push(row);
        }
        let mut direct: Vec<TermAgent> = self
            .of_kind(FsAgentFileKind::Agent)
            .filter(|f| f.run.is_none() && self.is_agent(&key_of(f)) == Some(true))
            .map(|f| self.direct_row(f, now))
            .collect();
        direct.sort_by(|a, b| {
            let started = |a: &TermAgent| a.started_unix.unwrap_or(i64::MAX);
            (started(a), &a.id).cmp(&(started(b), &b.id))
        });
        in_order(&mut direct);
        let in_runs: u32 = runs.iter().filter_map(|r| r.counts).map(|c| c.open).sum();
        TermAgentsAnswer {
            schema: SCHEMA.to_string(),
            available: true,
            reason: None,
            as_of_unix: now,
            session_id: Some(session_id.to_string()),
            open: in_runs + tally(&direct).open,
            partial: !self.wanted(now, asked).is_empty(),
            more,
            runs,
            direct,
        }
    }

    /// How many agents of a run were left out because there are too many.
    fn unlisted(&self, run: &str, now: i64) -> u32 {
        match self.stand(run, now) {
            Stand::Ended(end) => end.map_or(0, |e| e.more),
            Stand::Open | Stand::NoEnd => {
                let journal = self.journal(run).ok().flatten();
                journal.map_or(0, |j| j.more)
            }
        }
    }

    fn run_row(&self, at: usize, run: &str, now: i64, asked: Option<&str>) -> TermAgentRun {
        let stand = self.stand(run, now);
        let shown = Self::is_shown(at, run, &stand, asked);
        let script = self.run_file(FsAgentFileKind::Script, run);
        let mut row = TermAgentRun {
            id: run.to_string(),
            name: script.and_then(|f| clean(f.id.as_deref()?)),
            task_id: None,
            status: TermAgentRunStatus::Open,
            phases: Vec::new(),
            started_unix: None,
            ended_unix: None,
            duration_ms: None,
            counts: None,
            agents_omitted: true,
            agents: Vec::new(),
            said: None,
        };
        let agents = match stand {
            Stand::Ended(None) => {
                row.status = TermAgentRunStatus::Ended;
                return row;
            }
            Stand::Ended(Some(end)) => {
                row.status = end.status;
                row.name = end.name.clone().or(row.name);
                row.task_id = end.task_id.clone();
                row.phases = end.phases.clone();
                row.started_unix = end.started_unix;
                row.ended_unix = end.ended_unix;
                row.duration_ms = end.duration_ms;
                let failed = end.status == TermAgentRunStatus::Failed;
                row.said = end.said.clone().filter(|_| failed);
                let journal = self.journals.get(run).map(|j| &j.facts);
                let mut earlier = journal.map(JournalFacts::earlier).unwrap_or_default();
                let agents: Vec<TermAgent> = end
                    .agents
                    .iter()
                    .filter_map(|a| self.ended_row(run, a, journal, &mut earlier))
                    .collect();
                // An agent that never got an id is counted and has no row.
                let no_id = end.agents.iter().filter(|a| a.id.is_none()).count();
                let mut counts = tally(&agents);
                counts.stopped += no_id as u32;
                row.counts = Some(counts);
                agents
            }
            Stand::Open | Stand::NoEnd => {
                let going = matches!(stand, Stand::Open);
                if !going {
                    row.status = TermAgentRunStatus::NoEnd;
                }
                let Ok(journal) = self.journal(run) else {
                    return row;
                };
                let agents = self.going_rows(run, journal, now, &mut row.phases);
                let started = agents.iter().filter_map(|a| a.started_unix).min();
                let script = script.map(|f| f.mtime_ms / 1000);
                row.started_unix = [started, script].into_iter().flatten().min();
                row.counts = Some(tally(&agents));
                agents
            }
        };
        if shown {
            row.agents_omitted = false;
            row.agents = agents;
            in_order(&mut row.agents);
        }
        row
    }

    /// The rows of a run without a recorded end: the agents of its journal in
    /// their order, then the files of agents that the journal does not name.
    fn going_rows(
        &self,
        run: &str,
        journal: Option<&JournalFacts>,
        now: i64,
        phases: &mut Vec<String>,
    ) -> Vec<TermAgent> {
        let mut rows = Vec::new();
        let mut named: HashSet<&str> = HashSet::new();
        for tried in journal.map(JournalFacts::agents).unwrap_or_default() {
            let id = tried.now.id.as_str();
            named.insert(id);
            named.extend(&tried.earlier);
            let result = journal.and_then(|j| j.results.get(id));
            let mut row = self.live_row(Some(run), id, result, now);
            // The file's own words are the harness's newer ones; the journal
            // fills in before the file is there.
            row.phase = row.phase.or(tried.now.phase.clone());
            if row.label == id {
                row.label = tried.now.label.clone().unwrap_or(row.label);
            }
            row.tries = tried.earlier.len() as u32 + 1;
            row.earlier_ids = tried.earlier.iter().map(|e| (*e).to_string()).collect();
            rows.push(row);
        }
        let mut others: Vec<&str> = self
            .of_kind(FsAgentFileKind::Agent)
            .filter(|f| f.run.as_deref() == Some(run))
            .filter_map(|f| f.id.as_deref())
            .filter(|id| !named.contains(id))
            .collect();
        others.sort_unstable();
        rows.extend(
            others
                .into_iter()
                .map(|id| self.live_row(Some(run), id, None, now)),
        );
        for row in &mut rows {
            if row.label == row.id {
                row.label = row.agent_type.clone().unwrap_or(row.id.clone());
            }
        }
        for phase in rows.iter().filter_map(|r| r.phase.as_ref()) {
            if phases.len() < MAX_PHASES && !phases.contains(phase) {
                phases.push(phase.clone());
            }
        }
        rows
    }

    fn direct_row(&self, file: &FsAgentFile, now: i64) -> TermAgent {
        let id = file.id.as_deref().unwrap_or_default();
        self.live_row(None, id, None, now)
    }

    /// The facts of an agent, when all that is in its file now is in them.
    fn current(&self, run: Option<&str>, id: &str) -> Option<&AgentFacts> {
        let file = self.agent_file(run, id)?;
        let read = self.agents.get(&key_of(file))?;
        read.is_whole_for(file).then_some(&read.facts)
    }

    /// One agent from its own files. `result`: its run has a result of it.
    fn live_row(
        &self,
        run: Option<&str>,
        id: &str,
        result: Option<&Handed>,
        now: i64,
    ) -> TermAgent {
        let file = self.agent_file(run, id);
        let meta = Meta::of(file);
        let facts = self.current(run, id);
        let last_write = file.map(|f| f.mtime_ms / 1000);
        let has_output = file.is_some_and(|f| f.has_output);
        let (mut state, why) = if self.omp {
            omp_state(has_output, facts)
        } else {
            claude_state(result.is_some(), run.is_none(), meta.finished, facts)
        };
        let worked = last_write.or(run.and_then(|r| self.worked_ms(r)).map(|ms| ms / 1000));
        let quiet = worked.is_none_or(|at| now - at >= NO_END_SECS);
        if state == TermAgentState::Open && quiet {
            state = TermAgentState::NoEnd;
        }
        let ended = !matches!(state, TermAgentState::Open | TermAgentState::NoEnd);
        let started_unix = facts.and_then(|f| f.first_unix);
        let ended_unix = facts
            .and_then(|f| f.last_unix)
            .or(last_write)
            .filter(|_| ended);
        let agent_type = meta
            .agent_type
            .or_else(|| facts.and_then(|f| f.agent_type.clone()));
        let label = meta.label.or_else(|| {
            // An omp agent's id is the name it was given.
            if self.omp {
                clean(id)
            } else {
                agent_type.clone().filter(|_| run.is_none())
            }
        });
        TermAgent {
            id: id.to_string(),
            label: label.unwrap_or_else(|| id.to_string()),
            phase: meta.phase,
            agent_type,
            model: facts.and_then(|f| f.model.clone()).or(meta.model),
            parent: meta.parent.or_else(|| file.and_then(|f| f.parent.clone())),
            tries: 1,
            earlier_ids: Vec::new(),
            state,
            why,
            readable: file.is_some(),
            started_unix,
            ended_unix,
            duration_ms: started_unix
                .zip(ended_unix)
                .and_then(|(from, to)| u64::try_from(to - from).ok())
                .map(|s| s * 1000),
            last_write_unix: last_write,
            tools: facts.map(|f| f.tools),
            errors: facts.map(|f| f.errors),
            output_tokens: facts.filter(|f| f.written.any).map(|f| f.written.total),
            context_tokens: None,
            pending: facts.filter(|_| !ended).and_then(pending),
            last_tool: facts.and_then(|f| f.last_tool.clone()),
            said: said(state, result.and_then(|r| r.said.as_ref()), facts),
        }
    }

    /// One agent of an ended run: the run's own file, and beside it what was read
    /// of the agent's file while the run went on. Its answer is in the journal.
    /// `earlier`: the ids that the agents of the run had before.
    fn ended_row(
        &self,
        run: &str,
        a: &EndedAgent,
        journal: Option<&JournalFacts>,
        earlier: &mut HashMap<&str, Vec<String>>,
    ) -> Option<TermAgent> {
        let id = a.id.as_deref()?;
        let file = self.agent_file(Some(run), id);
        let facts = self.current(Some(run), id);
        let agent_type = a.agent_type.clone().or_else(|| Meta::of(file).agent_type);
        let earlier_ids = earlier.remove(id).unwrap_or_default();
        // The agent's own file has the harness's word for the error; the run's
        // has its text only. The reason must not change when the run ends.
        let why = match facts.map(|f| f.last) {
            Some(AgentLast::Failed(why)) => a.why.map(|_| why),
            _ => a.why,
        };
        let label = a.label.clone().or_else(|| agent_type.clone());
        let handed = journal.and_then(|j| j.results.get(id)?.said.as_ref());
        let known = if a.state == TermAgentState::Failed {
            a.said.as_ref()
        } else {
            handed
        };
        Some(TermAgent {
            id: id.to_string(),
            label: label.unwrap_or_else(|| id.to_string()),
            phase: a.phase.clone(),
            agent_type,
            model: a.model.clone(),
            parent: None,
            tries: a.tries.max(earlier_ids.len() as u32 + 1),
            earlier_ids,
            state: a.state,
            why,
            readable: file.is_some(),
            started_unix: a.started_unix,
            ended_unix: a.ended_unix,
            duration_ms: a.duration_ms,
            last_write_unix: file.map(|f| f.mtime_ms / 1000),
            tools: a.tools,
            errors: facts.map(|f| f.errors),
            output_tokens: facts.filter(|f| f.written.any).map(|f| f.written.total),
            context_tokens: a.context_tokens,
            pending: None,
            last_tool: facts.and_then(|f| f.last_tool.clone()),
            said: said(a.state, known, facts),
        })
    }

    /// The name that the list has for an agent of a run.
    fn label(&self, run: &str, id: &str) -> String {
        let ended = self.runs.get(run).and_then(|r| r.facts.as_ref());
        let ended = ended.and_then(|end| {
            let agent = end.agents.iter().find(|a| a.id.as_deref() == Some(id))?;
            agent.label.clone()
        });
        let started = || {
            let journal = &self.journals.get(run)?.facts;
            journal.started.iter().find(|s| s.id == id)?.label.clone()
        };
        let meta = Meta::of(self.agent_file(Some(run), id));
        let label = ended.or(meta.label).or_else(started).or(meta.agent_type);
        label.unwrap_or_else(|| id.to_string())
    }

    /// The agents of `run` whose result stands word for word in `request`, in
    /// the order of their results: only those that had it before the agent `id`
    /// was started, or a text that both quote from their common task would make
    /// a false link. What stands in the operator's own words says nothing either.
    /// `None`: the journal does not say yet when the agent was started.
    pub(crate) fn quoted_in(
        &self,
        run: &str,
        id: &str,
        request: &str,
        operator: Option<&str>,
    ) -> Option<Vec<TermAgentRef>> {
        let before = self.journals.get(run)?.facts.before(id)?;
        let request = reduced(request);
        let operator = operator.map(reduced).unwrap_or_default();
        let is_quoted = |mark: &String| request.contains(mark) && !operator.contains(mark);
        let quoted = before.filter(|(_, r)| r.marks.iter().any(is_quoted));
        let refs = quoted.take(MAX_AFTER).map(|(id, _)| TermAgentRef {
            id: id.to_string(),
            label: self.label(run, id),
        });
        Some(refs.collect())
    }
}

/// The one sentence of an agent that finished or failed: `known` from its run,
/// else what its own file says last.
fn said(
    state: TermAgentState,
    known: Option<&String>,
    facts: Option<&AgentFacts>,
) -> Option<String> {
    if !matches!(state, TermAgentState::Finished | TermAgentState::Failed) {
        return None;
    }
    // An error is never sent as an answer, nor the other way round.
    let own = |f: &AgentFacts| match (state, f.last) {
        (TermAgentState::Failed, AgentLast::Failed(_)) => f.said.clone(),
        (TermAgentState::Failed, _) => None,
        (_, AgentLast::Failed(_)) => f.handed.clone(),
        _ => f.handed.clone().or_else(|| f.said.clone()),
    };
    known.cloned().or_else(|| facts.and_then(own))
}

fn pending(facts: &AgentFacts) -> Option<TermAgentPending> {
    let oldest = facts.pending.first()?;
    Some(TermAgentPending {
        count: facts.pending.len() as u32,
        name: oldest.tool.name.clone(),
        target: oldest.tool.target.clone(),
        since_unix: oldest.tool.at_unix,
    })
}

type StateAndWhy = (TermAgentState, Option<TermAgentWhy>);

/// How a Claude agent stands. `result`: the journal of its run has one of it.
/// `flagged`: the harness's own mark on an agent that the session started.
fn claude_state(
    result: bool,
    direct: bool,
    flagged: bool,
    facts: Option<&AgentFacts>,
) -> StateAndWhy {
    let last = facts.map(|f| f.last).unwrap_or_default();
    if result {
        return (TermAgentState::Finished, None);
    }
    // The flag is set for an agent that ended in one of these two ways too.
    match last {
        AgentLast::Failed(why) => return (TermAgentState::Failed, Some(why)),
        AgentLast::Aborted => return (TermAgentState::Stopped, None),
        AgentLast::Going | AgentLast::Answered => {}
    }
    // An agent that another agent started can lack the flag, and so do all of an
    // older harness, so an answer that was given or handed over counts as well.
    // Not in a run: its agents owe it a result.
    if direct && (flagged || last == AgentLast::Answered) {
        return (TermAgentState::Finished, None);
    }
    (TermAgentState::Open, None)
}

/// How an omp agent stands. It can be started again after its end, and then its
/// last message is one that asks for an answer.
fn omp_state(has_output: bool, facts: Option<&AgentFacts>) -> StateAndWhy {
    let Some(facts) = facts else {
        let state = if has_output {
            TermAgentState::Finished
        } else {
            TermAgentState::Open
        };
        return (state, None);
    };
    match facts.last {
        AgentLast::Failed(why) => (TermAgentState::Failed, Some(why)),
        AgentLast::Aborted => (TermAgentState::Stopped, None),
        AgentLast::Answered if has_output || facts.exited => (TermAgentState::Finished, None),
        // Put away in the middle of its work, without a result.
        AgentLast::Going if facts.exited && !has_output => (TermAgentState::Stopped, None),
        AgentLast::Going if facts.exited => (TermAgentState::Finished, None),
        AgentLast::Answered | AgentLast::Going => (TermAgentState::Open, None),
    }
}

/// Running first, then what went wrong, then the rest; the order inside a state
/// stays, so a row moves only when its state changes.
fn in_order(agents: &mut [TermAgent]) {
    agents.sort_by_key(|a| match a.state {
        TermAgentState::Open => 0,
        TermAgentState::Failed => 1,
        TermAgentState::Stopped => 2,
        TermAgentState::NoEnd => 3,
        TermAgentState::Finished => 4,
    });
}

/// How many agents are in each state.
pub(crate) fn tally(agents: &[TermAgent]) -> TermAgentCounts {
    let mut c = TermAgentCounts::default();
    for a in agents {
        *match a.state {
            TermAgentState::Open => &mut c.open,
            TermAgentState::Finished => &mut c.finished,
            TermAgentState::Failed => &mut c.failed,
            TermAgentState::Stopped => &mut c.stopped,
            TermAgentState::NoEnd => &mut c.no_end,
        } += 1;
        if a.why == Some(TermAgentWhy::Limit) {
            c.limit += 1;
        }
    }
    c
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// 2027-01-15T08:00:00Z.
    const NOW: i64 = 1_800_000_000;
    const RUN: &str = "wf_00000001-aaa";
    /// Matches a high-precision token rule of the scrub.
    const SECRET: &str = "sk-SyntheticAgentsSecretAAAAAAAAAA";

    fn at(secs_ago: i64) -> String {
        let t = chrono::DateTime::from_timestamp(NOW - secs_ago, 0).unwrap();
        t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    }

    fn lines(records: &[Value]) -> String {
        records.iter().map(|r| format!("{r}\n")).collect()
    }

    fn file(
        kind: FsAgentFileKind,
        run: Option<&str>,
        id: Option<&str>,
        secs_ago: i64,
    ) -> FsAgentFile {
        FsAgentFile {
            kind,
            run: run.map(str::to_string),
            parent: None,
            id: id.map(str::to_string),
            size: 100,
            mtime_ms: (NOW - secs_ago) * 1000,
            inode: 1,
            meta: None,
            has_output: false,
        }
    }

    fn agent_file(run: Option<&str>, id: &str, meta: Value, secs_ago: i64) -> FsAgentFile {
        FsAgentFile {
            meta: Some(meta.to_string()),
            ..file(FsAgentFileKind::Agent, run, Some(id), secs_ago)
        }
    }

    fn whole<T>(facts: T) -> Reading<T> {
        Reading {
            inode: 1,
            offset: 100,
            seen: 100,
            behind: false,
            lost: false,
            facts,
        }
    }

    impl Held {
        fn put_agent(&mut self, run: Option<&str>, id: &str, records: &[Value]) {
            let mut facts = AgentFacts::default();
            facts.ingest(self.omp, &lines(records));
            let key = (run.map(str::to_string), id.to_string());
            self.agents.insert(key, whole(facts));
        }

        fn put_journal(&mut self, run: &str, records: &[Value]) {
            let mut facts = JournalFacts::default();
            facts.ingest(&lines(records));
            self.journals.insert(run.to_string(), whole(facts));
        }

        fn put_run(&mut self, run: &str, text: &str) {
            let facts = RunFacts::parse(text);
            self.runs.insert(run.to_string(), whole(facts));
        }

        fn told(&self) -> TermAgentsAnswer {
            self.answer("sid", NOW, None)
        }
    }

    fn user(secs_ago: i64, text: &str) -> Value {
        json!({"type": "user", "timestamp": at(secs_ago), "message": {"role": "user", "content": text}})
    }

    fn says(secs_ago: i64, id: &str, tokens: u64, stop: &str, blocks: Value) -> Value {
        json!({"type": "assistant", "timestamp": at(secs_ago), "message": {
            "id": id, "role": "assistant", "model": "claude-example-1", "stop_reason": stop,
            "usage": {"output_tokens": tokens}, "content": blocks}})
    }

    fn calls(secs_ago: i64, id: &str, call: &str, name: &str, input: Value) -> Value {
        let block = json!([{"type": "tool_use", "id": call, "name": name, "input": input}]);
        says(secs_ago, id, 10, "tool_use", block)
    }

    fn returns(secs_ago: i64, call: &str, failed: bool) -> Value {
        json!({"type": "user", "timestamp": at(secs_ago), "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": call, "content": "private words", "is_error": failed}]}})
    }

    fn api_error(secs_ago: i64, text: &str) -> Value {
        json!({"type": "assistant", "timestamp": at(secs_ago), "isApiErrorMessage": true, "message": {
            "id": "e1", "role": "assistant", "model": "<synthetic>", "stop_reason": "stop_sequence",
            "content": [{"type": "text", "text": text}]}})
    }

    fn started(key: &str, id: &str, label: &str) -> Value {
        json!({"type": "started", "key": key, "agentId": id, "label": label, "phase": "Check"})
    }

    fn result(key: &str, id: &str) -> Value {
        json!({"type": "result", "key": key, "agentId": id, "result": {"text": "private words"}})
    }

    fn row<'a>(agents: &'a [TermAgent], id: &str) -> &'a TermAgent {
        agents.iter().find(|a| a.id == id).expect(id)
    }

    /// A run in progress with these agents and this journal.
    fn open_run(agents: &[&str], journal: &[Value]) -> Held {
        let mut held = Held::new(false);
        let mut files = vec![file(FsAgentFileKind::Journal, Some(RUN), None, 5)];
        files.push(file(
            FsAgentFileKind::Script,
            Some(RUN),
            Some("my-wave"),
            900,
        ));
        for id in agents {
            files.push(agent_file(Some(RUN), id, json!({}), 5));
        }
        held.list(files, 0);
        held.put_journal(RUN, journal);
        held
    }

    #[test]
    fn a_running_agent_says_what_it_does_and_how_much_it_did() {
        let mut held = open_run(&["a1"], &[started("k1", "a1", "from-journal")]);
        held.list(
            vec![
                agent_file(
                    Some(RUN),
                    "a1",
                    json!({"agentType": "workflow-subagent", "description": "judge-wire",
                        "workflowPhase": "Study", "model": "opus"}),
                    5,
                ),
                file(FsAgentFileKind::Journal, Some(RUN), None, 5),
            ],
            2,
        );
        held.put_agent(
            Some(RUN),
            "a1",
            &[
                // From before the agent: its time is not the agent's start.
                json!({"type": "attachment", "timestamp": at(5000), "attachment": {}}),
                user(300, "a prompt"),
                // One message in two records with one id: its tokens count once.
                says(
                    290,
                    "m1",
                    40,
                    "tool_use",
                    json!([{"type": "text", "text": "words"}]),
                ),
                calls(
                    289,
                    "m1",
                    "t1",
                    "Read",
                    json!({"file_path": "/work/src/router.rs"}),
                ),
                returns(288, "t1", true),
                calls(
                    60,
                    "m2",
                    "t2",
                    "Bash",
                    json!({"command": "\n  git log -n 3\nls"}),
                ),
                calls(59, "m2", "t3", "Grep", json!({"pattern": "fs_tail"})),
                calls(
                    58,
                    "m2",
                    "t4",
                    "WebFetch",
                    json!({"url": "https://u:p@docs.example.com/a?b"}),
                ),
                returns(50, "t3", false),
                // A copy of a message in another kind of record is no message.
                json!({"type": "api-request-blob", "message": {"role": "assistant", "content": [
                    {"type": "tool_use", "id": "t9", "name": "Bash", "input": {}}]}}),
            ],
        );
        let told = held.told();
        assert_eq!((told.open, told.more, told.partial), (1, 2, false));
        let run = &told.runs[0];
        assert_eq!(run.status, TermAgentRunStatus::Open);
        assert_eq!(run.phases, ["Study"]);
        let a = &run.agents[0];
        assert_eq!(a.label, "judge-wire");
        assert_eq!(a.phase.as_deref(), Some("Study"));
        assert_eq!(a.model.as_deref(), Some("claude-example-1"));
        assert_eq!(a.state, TermAgentState::Open);
        assert_eq!(a.started_unix, Some(NOW - 300));
        assert_eq!(a.last_write_unix, Some(NOW - 5));
        assert_eq!((a.tools, a.errors), (Some(4), Some(1)));
        assert_eq!(a.output_tokens, Some(50));
        let pending = a.pending.as_ref().unwrap();
        assert_eq!(pending.count, 2);
        assert_eq!(pending.name, "Bash");
        assert_eq!(pending.target.as_deref(), Some("git log -n 3"));
        assert_eq!(pending.since_unix, Some(NOW - 60));
        let last = a.last_tool.as_ref().unwrap();
        assert_eq!(last.target.as_deref(), Some("docs.example.com"));
        assert_eq!(last.at_unix, Some(NOW - 58));
        assert!(!format!("{:?}", serde_json::to_string(&told)).contains("private"));
    }

    #[test]
    fn a_result_in_the_journal_finishes_an_agent_whatever_its_last_record_is() {
        let journal = [
            started("k1", "a1", "one"),
            started("k2", "a2", "two"),
            result("k1", "a1"),
        ];
        let mut held = open_run(&["a1", "a2"], &journal);
        // Both end on a tool result: only the journal tells them apart.
        for id in ["a1", "a2"] {
            let records = [
                calls(9, "m1", "t1", "StructuredOutput", json!({})),
                returns(8, "t1", false),
            ];
            held.put_agent(Some(RUN), id, &records);
        }
        let run = &held.told().runs[0];
        let one = row(&run.agents, "a1");
        assert_eq!(one.state, TermAgentState::Finished);
        assert_eq!(one.ended_unix, Some(NOW - 8));
        assert_eq!(one.duration_ms, Some(1000));
        assert_eq!(row(&run.agents, "a2").state, TermAgentState::Open);
        assert_eq!(run.name.as_deref(), Some("my-wave"));
        assert_eq!(run.started_unix, Some(NOW - 900));
        assert_eq!(run.agents[0].id, "a2", "running agents come first");
    }

    #[test]
    fn an_error_as_the_last_message_is_a_failed_agent_and_says_why() {
        let journal = [
            started("k1", "a1", "one"),
            started("k2", "a2", "two"),
            started("k3", "a3", "three"),
        ];
        let mut held = open_run(&["a1", "a2", "a3"], &journal);
        let limit = "You've hit your weekly limit";
        held.put_agent(Some(RUN), "a1", &[user(9, "p"), api_error(8, limit)]);
        let other = "The prompt is over the context limit";
        held.put_agent(Some(RUN), "a2", &[user(9, "p"), api_error(8, other)]);
        // The agent went on after its error.
        let went_on = [api_error(8, limit), user(7, "go on")];
        held.put_agent(Some(RUN), "a3", &went_on);
        let run = &held.told().runs[0];
        let why = |id| (row(&run.agents, id).state, row(&run.agents, id).why);
        let failed = TermAgentState::Failed;
        assert_eq!(why("a1"), (failed, Some(TermAgentWhy::Limit)));
        assert_eq!(why("a2"), (failed, Some(TermAgentWhy::Error)));
        assert_eq!(why("a3"), (TermAgentState::Open, None));
        let counts = run.counts.unwrap();
        assert_eq!((counts.open, counts.failed, counts.limit), (1, 2, 1));
        let said = |id| row(&run.agents, id).said.as_deref();
        assert_eq!((said("a1"), said("a2")), (Some(limit), Some(other)));
        assert_eq!(said("a3"), None, "it went on after its error");
    }

    #[test]
    fn an_agent_tried_again_is_one_row_under_its_newest_id() {
        let journal = [
            started("k1", "a1", "one"),
            started("k2", "b1", "two"),
            started("k1", "a2", "one"),
            started("k1", "a3", "one"),
            // The same work asked for again after its result is another agent.
            result("k2", "b1"),
            started("k2", "b2", "two"),
        ];
        let held = open_run(&["a1", "a2", "b1", "b2"], &journal);
        let told = held.told();
        let run = &told.runs[0];
        let a = row(&run.agents, "a3");
        assert_eq!((a.tries, a.readable), (3, false));
        assert_eq!(a.earlier_ids, ["a1", "a2"]);
        assert_eq!(run.agents.len(), 3);
        assert_eq!(row(&run.agents, "b2").tries, 1);
        assert_eq!(told.open, 2);
        // An earlier try can still be read, as a pair of the listing.
        assert!(held.side_of(Some(RUN), "a1").is_some());
        assert!(held.side_of(None, "a1").is_none());
        assert!(held.side_of(Some("wf_x"), "a1").is_none());
        assert!(held.side_of(Some(RUN), "zz").is_none());
    }

    fn ended_run(status: &str) -> Value {
        json!({"runId": RUN, "taskId": "w1", "workflowName": "review-wave", "status": status,
            "startTime": (NOW - 600) * 1000, "timestamp": at(100), "durationMs": 500_000,
            "phases": [{"title": "Study"}, {"title": "Check"}],
            "result": "private words", "script": "private words",
            "workflowProgress": [
                {"type": "workflow_phase", "index": 1, "title": "Study"},
                {"type": "workflow_agent", "label": "facts", "phaseTitle": "Study", "agentId": "a1",
                 "model": "claude-example-1", "state": "done", "startedAt": (NOW - 600) * 1000,
                 "lastProgressAt": (NOW - 400) * 1000, "durationMs": 200_000, "attempt": 2,
                 "tokens": 87231, "toolCalls": 22, "promptPreview": "private words",
                 "resultPreview": "private words"},
                {"type": "workflow_agent", "label": "late", "phaseTitle": "Check", "agentId": "a2",
                 "state": "progress", "startedAt": (NOW - 300) * 1000,
                 "lastProgressAt": (NOW - 110) * 1000},
                {"type": "workflow_agent", "label": "never", "phaseTitle": "Check", "state": "start"},
                {"type": "workflow_agent", "label": "limited", "phaseTitle": "Check", "agentId": "a3",
                 "state": "error", "error": "You've hit your weekly limit"}]})
    }

    #[test]
    fn an_ended_run_is_told_by_its_own_file() {
        let mut held = Held::new(false);
        held.list(
            vec![
                file(FsAgentFileKind::Run, Some(RUN), None, 100),
                file(FsAgentFileKind::Agent, Some(RUN), Some("a1"), 400),
                file(FsAgentFileKind::Journal, Some(RUN), None, 400),
            ],
            0,
        );
        // Not read yet: an end, and no more than that.
        let told = held.told();
        assert_eq!(told.runs[0].status, TermAgentRunStatus::Ended);
        assert_eq!(told.runs[0].counts, None);
        assert!(told.partial);
        let run = RUN.to_string();
        let both = [Wanted::Journal(run.clone()), Wanted::Run(run)];
        assert_eq!(held.wanted(NOW, None), both);

        let mut end = ended_run("killed");
        end["error"] = json!("private words");
        held.put_run(RUN, &end.to_string());
        let mut handed = result("k1", "a1");
        handed["result"] = json!({"text": "Two parts are there. private words"});
        held.put_journal(RUN, &[started("k1", "a1", "facts"), handed]);
        let told = held.told();
        let run = &told.runs[0];
        assert!(!told.partial, "no transcript of it is read");
        assert_eq!(run.said, None, "only a failed run says its error");
        assert_eq!(run.status, TermAgentRunStatus::Killed);
        assert_eq!(run.name.as_deref(), Some("review-wave"));
        assert_eq!(run.task_id.as_deref(), Some("w1"));
        assert_eq!(run.phases, ["Study", "Check"]);
        assert_eq!(run.ended_unix, Some(NOW - 100));
        let counts = run.counts.unwrap();
        // The agent without an id is counted and has no row.
        assert_eq!((counts.stopped, counts.finished), (2, 1));
        assert_eq!((counts.failed, counts.limit, counts.open), (1, 1, 0));
        assert_eq!(run.agents.len(), 3);
        let a = row(&run.agents, "a1");
        assert_eq!((a.tries, a.context_tokens), (2, Some(87231)));
        assert_eq!((a.output_tokens, a.readable), (None, true));
        assert_eq!(a.ended_unix, Some(NOW - 400));
        assert_eq!(a.said.as_deref(), Some("Two parts are there."));
        let limited = row(&run.agents, "a3").said.as_deref();
        assert_eq!(limited, Some("You've hit your weekly limit"));
        let late = row(&run.agents, "a2");
        assert_eq!((late.state, &late.said), (TermAgentState::Stopped, &None));
        assert_eq!((late.ended_unix, late.readable), (None, false));
        assert!(!serde_json::to_string(&told).unwrap().contains("private"));

        let mut end = ended_run("failed");
        end["error"] = json!("The script threw. private words");
        held.put_run(RUN, &end.to_string());
        let said = held.told().runs[0].said.clone();
        assert_eq!(said.as_deref(), Some("The script threw."));
    }

    #[test]
    fn a_run_that_goes_on_after_its_end_is_open_again() {
        let mut held = open_run(&["a1"], &[started("k1", "a1", "one")]);
        let mut files = vec![
            file(FsAgentFileKind::Agent, Some(RUN), Some("a1"), 5),
            file(FsAgentFileKind::Journal, Some(RUN), None, 5),
            file(FsAgentFileKind::Run, Some(RUN), None, 600),
        ];
        held.list(files.clone(), 0);
        assert_eq!(held.told().runs[0].status, TermAgentRunStatus::Open);
        // The last lines of a run can be a moment later than its end.
        files[2].mtime_ms = (NOW - 30) * 1000;
        held.list(files, 0);
        assert_eq!(held.told().runs[0].status, TermAgentRunStatus::Ended);
    }

    #[test]
    fn without_a_recorded_end_an_hour_of_silence_ends_the_word_running() {
        let mut held = Held::new(false);
        let quiet = NO_END_SECS;
        held.list(
            vec![
                file(FsAgentFileKind::Agent, None, Some("d1"), quiet - 1),
                file(FsAgentFileKind::Agent, None, Some("d2"), quiet),
                file(FsAgentFileKind::Journal, Some(RUN), None, quiet),
                file(FsAgentFileKind::Agent, Some(RUN), Some("a1"), quiet),
            ],
            0,
        );
        held.put_journal(RUN, &[started("k1", "a1", "one")]);
        let told = held.told();
        assert_eq!(told.open, 1);
        assert_eq!(row(&told.direct, "d1").state, TermAgentState::Open);
        assert_eq!(row(&told.direct, "d2").state, TermAgentState::NoEnd);
        assert_eq!(told.runs[0].status, TermAgentRunStatus::NoEnd);
        assert_eq!(told.runs[0].agents[0].state, TermAgentState::NoEnd);
    }

    #[test]
    fn only_open_runs_the_newest_and_the_one_asked_for_come_with_agents() {
        let mut held = Held::new(false);
        let quiet = 2 * NO_END_SECS;
        let mut files = Vec::new();
        for (run, age) in [("r1", 10), ("r2", 20), ("r3", quiet), ("r4", quiet + 1)] {
            files.push(file(FsAgentFileKind::Journal, Some(run), None, age));
            files.push(file(FsAgentFileKind::Agent, Some(run), Some("a1"), age));
        }
        files.push(file(FsAgentFileKind::Run, Some("r1"), None, 9));
        files.sort_by_key(|f| -f.mtime_ms);
        held.list(files, 0);
        held.put_run("r1", &ended_run("completed").to_string());
        // An ended run that is sent with its agents has its journal read.
        let first = held.wanted(NOW, None);
        assert_eq!(first[0], Wanted::Journal("r1".to_string()));
        for run in ["r1", "r2", "r3", "r4"] {
            let journal = [started("k1", "a1", "one"), result("k1", "a1")];
            held.put_journal(run, &journal);
        }
        let omitted = |asked: Option<&str>| -> Vec<bool> {
            let runs = held.answer("sid", NOW, asked).runs;
            assert!(runs.iter().all(|r| r.counts.is_some()));
            runs.iter().map(|r| r.agents_omitted).collect()
        };
        assert_eq!(omitted(None), [false, false, true, true]);
        assert_eq!(omitted(Some("r4")), [false, false, true, false]);
        assert_eq!(omitted(Some("nope")), [false, false, true, true]);
        // A finished agent of a run told by its counts is not read.
        let agent = |run: &str| Wanted::Agent((Some(run.to_string()), "a1".to_string()));
        assert_eq!(held.wanted(NOW, None), [agent("r2")]);
        assert_eq!(held.wanted(NOW, Some("r4")), [agent("r2"), agent("r4")]);
    }

    #[test]
    fn an_agent_the_session_started_ends_by_its_flag_or_its_last_answer() {
        let mut held = Held::new(false);
        let meta = |more: Value| {
            let mut m = json!({"agentType": "Explore", "description": "Map it", "model": "haiku"});
            m.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            m
        };
        held.list(
            vec![
                agent_file(None, "flagged", meta(json!({"finished": true})), 5),
                agent_file(None, "open", meta(json!({})), 5),
                agent_file(None, "limited", meta(json!({"finished": true})), 5),
                agent_file(None, "nested", json!({"parentAgentId": "open"}), 5),
            ],
            0,
        );
        let waits = [user(9, "p"), returns(8, "t1", false)];
        held.put_agent(None, "flagged", &waits);
        held.put_agent(None, "open", &waits);
        held.put_agent(None, "limited", &[api_error(8, "session limit reached")]);
        let done = says(8, "m1", 5, "end_turn", json!([]));
        held.put_agent(None, "nested", &[done]);
        let told = held.told();
        let state = |id| row(&told.direct, id).state;
        assert_eq!(state("flagged"), TermAgentState::Finished);
        assert_eq!(state("open"), TermAgentState::Open);
        assert_eq!(state("limited"), TermAgentState::Failed);
        assert_eq!(state("nested"), TermAgentState::Finished);
        let nested = row(&told.direct, "nested");
        assert_eq!(nested.parent.as_deref(), Some("open"));
        assert_eq!(nested.label, "nested", "no name and no type: the id");
        assert_eq!(row(&told.direct, "open").label, "Map it");
    }

    #[test]
    fn an_agent_without_the_flag_ends_by_handing_over_or_by_an_interruption() {
        let hands = |failed: bool| {
            let call = calls(
                9,
                "m1",
                "t1",
                HANDBACK_TOOL,
                json!({"text": "private words"}),
            );
            vec![call, returns(8, "t1", failed)]
        };
        let mut again = hands(false);
        again.push(user(7, "one more thing"));
        let note = "[Request interrupted by user for tool use]";
        let in_blocks = json!({"type": "user", "timestamp": at(8), "message": {
            "role": "user", "content": [{"type": "text", "text": note}]}});
        let asks = calls(9, "m1", "t1", "Bash", json!({"command": "ls"}));
        let cases = [
            ("handed", hands(false), TermAgentState::Finished),
            ("refused", hands(true), TermAgentState::Open),
            ("again", again, TermAgentState::Open),
            (
                "stopped",
                vec![asks.clone(), in_blocks.clone()],
                TermAgentState::Stopped,
            ),
            (
                "stopped-text",
                vec![asks.clone(), user(8, note)],
                TermAgentState::Stopped,
            ),
            (
                "went-on",
                vec![asks, in_blocks, user(7, "go on")],
                TermAgentState::Open,
            ),
        ];
        let mut held = Held::new(false);
        let listed = cases
            .iter()
            .map(|(id, ..)| agent_file(None, id, json!({}), 5));
        held.list(listed.collect(), 0);
        for (id, records, _) in &cases {
            held.put_agent(None, id, records);
        }
        let told = held.told();
        for (id, _, state) in &cases {
            assert_eq!(row(&told.direct, id).state, *state, "{id}");
        }
        assert_eq!(row(&told.direct, "stopped").pending, None);
        assert!(!serde_json::to_string(&told).unwrap().contains("private"));
        // An agent of a run owes the run a result.
        let mut held = open_run(&["a1"], &[started("k1", "a1", "one")]);
        held.put_agent(Some(RUN), "a1", &hands(false));
        assert_eq!(held.told().open, 1);
    }

    #[test]
    fn the_reason_of_a_failure_stays_when_the_run_ends() {
        let mut held = open_run(&["a3"], &[started("k3", "a3", "limited")]);
        // Words that name no limit; the harness's own field does.
        let mut stopped = api_error(8, "Come back later");
        stopped["error"] = json!("rate_limit");
        held.put_agent(Some(RUN), "a3", &[user(9, "p"), stopped]);
        let limit = Some(TermAgentWhy::Limit);
        assert_eq!(row(&held.told().runs[0].agents, "a3").why, limit);
        let mut files = held.files.clone();
        files.push(file(FsAgentFileKind::Run, Some(RUN), None, 1));
        held.list(files, 0);
        let end = ended_run("completed").to_string();
        held.put_run(
            RUN,
            &end.replace("You've hit your weekly limit", "Come back later"),
        );
        let told = held.told();
        assert_eq!(told.runs[0].status, TermAgentRunStatus::Completed);
        assert_eq!(row(&told.runs[0].agents, "a3").why, limit);
        assert_eq!(told.runs[0].counts.unwrap().limit, 1);

        assert!(is_usage_limit("You've hit your limit"));
        assert!(is_usage_limit("You've hit your Example 5 limit"));
        assert!(!is_usage_limit("You've hit your context limit"));
    }

    #[test]
    fn a_run_with_too_many_entries_is_cut_and_the_rest_counted() {
        let over = MAX_RUN_AGENTS + 7;
        let id = |i: usize| format!("a{i}");
        let mut journal: Vec<Value> = (0..over).map(|i| started(&id(i), &id(i), "x")).collect();
        journal.push(result("k", &id(over - 1)));
        journal.push(result("k", &id(0)));
        let mut held = open_run(&[], &journal);
        let told = held.told();
        assert_eq!(told.more, 7);
        assert_eq!(told.runs[0].agents.len(), MAX_RUN_AGENTS);
        assert_eq!(told.open as usize, MAX_RUN_AGENTS - 1);
        assert_eq!(held.journals[RUN].facts.results.len(), 1);

        // The same for the file of the ended run.
        let progress: Vec<Value> = (0..over)
            .map(|i| json!({"type": "workflow_agent", "agentId": id(i), "state": "done"}))
            .collect();
        let phases: Vec<Value> = (0..over).map(|i| json!({"title": id(i)})).collect();
        let end = json!({"status": "completed", "phases": phases, "workflowProgress": progress});
        let mut files = held.files.clone();
        files.push(file(FsAgentFileKind::Run, Some(RUN), None, 1));
        held.list(files, 2);
        held.put_run(RUN, &end.to_string());
        let told = held.told();
        assert_eq!(told.more, 9);
        assert_eq!(told.runs[0].agents.len(), MAX_RUN_AGENTS);
        assert_eq!(told.runs[0].phases.len(), MAX_PHASES);
    }

    #[test]
    fn an_answer_has_a_bounded_number_of_rows() {
        let mut held = Held::new(false);
        let runs = ["r1", "r2", "r3", "r4"];
        let of_run = |(i, run): (usize, &&str)| {
            file(FsAgentFileKind::Journal, Some(run), None, 5 + i as i64)
        };
        held.list(runs.iter().enumerate().map(of_run).collect(), 0);
        let id = |i: usize| format!("a{i}");
        let journal: Vec<Value> = (0..MAX_RUN_AGENTS)
            .map(|i| started(&id(i), &id(i), "x"))
            .collect();
        for run in runs {
            held.put_journal(run, &journal);
        }
        let omitted = |asked: Option<&str>| -> Vec<bool> {
            let told = held.answer("sid", NOW, asked);
            assert_eq!(told.open as usize, 4 * MAX_RUN_AGENTS, "all are counted");
            told.runs.iter().map(|r| r.agents_omitted).collect()
        };
        assert_eq!(omitted(None), [false, false, true, true]);
        assert_eq!(omitted(Some("r4")), [false, false, true, false]);
    }

    #[test]
    fn figures_are_absent_until_all_of_the_file_is_read() {
        let mut held = open_run(&["a1"], &[started("k1", "a1", "one")]);
        assert!(held.told().partial);
        assert_eq!(held.told().runs[0].agents[0].tools, None);
        held.put_agent(Some(RUN), "a1", &[user(9, "p")]);
        let told = held.told();
        assert!(!told.partial);
        let a = &told.runs[0].agents[0];
        assert_eq!((a.tools, a.output_tokens), (Some(0), None));
        // The file grew: what is known is no longer all of it.
        let mut grown = held.files.clone();
        for f in &mut grown {
            f.size += 1;
        }
        held.list(grown, 0);
        assert!(held.told().partial);
        assert_eq!(held.wanted(NOW, None).len(), 2);
        // It got shorter: what was read is dropped.
        let mut short = held.files.clone();
        for f in &mut short {
            f.size = 10;
        }
        held.list(short, 0);
        assert!(held.agents.is_empty() && held.journals.is_empty());
        // A file that cannot be read is not asked for again, and claims nothing.
        for wanted in held.wanted(NOW, None) {
            held.give_up(&wanted);
        }
        let told = held.told();
        assert!(!told.partial);
        assert_eq!(told.runs[0].counts, None);
    }

    fn omp_says(secs_ago: i64, stop: &str, blocks: Value) -> Value {
        json!({"type": "message", "timestamp": at(secs_ago), "message": {
            "role": "assistant", "content": blocks, "stopReason": stop, "usage": {"output": 7}}})
    }

    fn omp_call(secs_ago: i64) -> Value {
        let call = json!([{"type": "toolCall", "id": "t1", "name": "bash",
            "arguments": {"command": "git status"}}]);
        omp_says(secs_ago, "toolUse", call)
    }

    fn omp_head() -> Vec<Value> {
        vec![
            json!({"type": "title", "title": ""}),
            json!({"type": "session", "timestamp": at(100)}),
            json!({"type": "session_init", "agent": "explore", "resolvedModel": "example/model-a",
                "systemPrompt": "private words", "task": "private words"}),
        ]
    }

    #[test]
    fn omp_agents_end_by_their_result_their_exit_or_an_error() {
        let exit = json!({"type": "custom", "customType": "session_exit", "timestamp": at(1)});
        let other = json!({"type": "custom", "customType": "committed-head", "timestamp": at(1)});
        let failed = json!({"type": "message", "timestamp": at(5), "message": {
            "role": "assistant", "content": [], "stopReason": "error",
            "errorMessage": "This would exceed your account's rate limit"}});
        let asked = json!({"type": "message", "timestamp": at(2), "message": {
            "role": "user", "content": []}});
        let answered = omp_says(5, "stop", json!([]));
        // The records after the head, a result beside the file, the state.
        let cases = [
            ("works", vec![omp_call(5)], false, TermAgentState::Open),
            (
                "done",
                vec![answered.clone(), other.clone()],
                true,
                TermAgentState::Finished,
            ),
            (
                "away",
                vec![answered.clone(), exit.clone()],
                false,
                TermAgentState::Finished,
            ),
            (
                "revived",
                vec![answered.clone(), exit.clone(), asked.clone()],
                true,
                TermAgentState::Open,
            ),
            (
                "failed",
                vec![failed, exit.clone()],
                true,
                TermAgentState::Failed,
            ),
            (
                "aborted",
                vec![omp_says(5, "aborted", json!([])), exit.clone()],
                false,
                TermAgentState::Stopped,
            ),
            (
                "cut",
                vec![omp_call(5), exit],
                false,
                TermAgentState::Stopped,
            ),
        ];
        let mut held = Held::new(true);
        let mut files = vec![file(FsAgentFileKind::Agent, None, Some("changes"), 1)];
        for (id, _, has_output, _) in &cases {
            files.push(FsAgentFile {
                has_output: *has_output,
                ..file(FsAgentFileKind::Agent, None, Some(id), 5)
            });
        }
        files[1].parent = Some("done".to_string());
        held.list(files, 0);
        // Before a read only a result beside the file says "this is an agent".
        let known: Vec<_> = held.told().direct.into_iter().map(|a| a.id).collect();
        assert_eq!(known, ["done", "failed", "revived"]);

        let change = json!({"type": "change", "path": "private words"});
        held.put_agent(None, "changes", &[change]);
        for (id, records, _, _) in &cases {
            let all: Vec<Value> = omp_head().into_iter().chain(records.clone()).collect();
            held.put_agent(None, id, &all);
        }
        let told = held.told();
        assert_eq!(told.direct.len(), cases.len(), "changes.jsonl is no agent");
        for (id, _, _, state) in &cases {
            assert_eq!(row(&told.direct, id).state, *state, "{id}");
        }
        let failed = row(&told.direct, "failed");
        assert_eq!(failed.why, Some(TermAgentWhy::Limit));
        let works = row(&told.direct, "works");
        assert_eq!(works.parent.as_deref(), Some("done"));
        assert_eq!(works.label, "works");
        assert_eq!(works.agent_type.as_deref(), Some("explore"));
        assert_eq!(works.model.as_deref(), Some("example/model-a"));
        assert_eq!(works.started_unix, Some(NOW - 100));
        assert_eq!((works.tools, works.output_tokens), (Some(1), Some(7)));
        let pending = works.pending.as_ref().unwrap();
        assert_eq!(pending.target.as_deref(), Some("git status"));
        assert!(!serde_json::to_string(&told).unwrap().contains("private"));
    }

    // invariant:11 no secret leaves in a label, a target or a name
    #[test]
    fn a_secret_never_leaves_in_any_text() {
        let label = format!("check {SECRET}");
        let mut held = open_run(&["a1"], &[started("k1", "a1", &label)]);
        let meta = json!({"description": label, "workflowPhase": label, "agentType": label});
        let mut script = file(FsAgentFileKind::Script, Some(RUN), Some(SECRET), 9);
        script.inode = 2;
        held.list(
            vec![
                agent_file(Some(RUN), "a1", meta, 5),
                agent_file(None, "d1", json!({}), 5),
                file(FsAgentFileKind::Journal, Some(RUN), None, 5),
                script,
                file(FsAgentFileKind::Run, Some("r2"), None, 50),
            ],
            0,
        );
        let command = format!("curl -H 'x: {SECRET}' https://example.com");
        for run in [Some(RUN), None] {
            let id = if run.is_some() { "a1" } else { "d1" };
            let call = calls(5, "m1", "t1", "Bash", json!({"command": command}));
            held.put_agent(run, id, &[call]);
        }
        let mut end = ended_run("completed").to_string();
        end = end.replace("review-wave", SECRET).replace("facts", SECRET);
        held.put_run("r2", &end);
        let told = held.answer("sid", NOW, Some("r2"));
        let text = serde_json::to_string(&told).unwrap();
        assert!(text.contains("curl -H"), "{text}");
        assert!(text.contains("redacted"), "{text}");
        assert!(!text.contains("SyntheticAgents"), "{text}");
    }

    #[test]
    fn a_text_is_one_line_of_at_most_120_characters() {
        assert_eq!(clean("a\nb\tc\u{1b}[1m").as_deref(), Some("a b c [1m"));
        assert_eq!(clean(" \n "), None);
        // Nothing hidden and nothing that turns the order of the text around.
        assert_eq!(clean("a\u{202e}b\u{200b}c").as_deref(), Some("abc"));
        // A secret with a hidden character in it is no secret to the scrub until
        // the character is gone.
        let hidden = SECRET.replace("Synthetic", "Synth\u{200b}etic");
        assert!(!clean(&hidden).unwrap().contains("SyntheticAgents"));
        let long = "é".repeat(500);
        assert_eq!(clean(&long).map(|t| t.chars().count()), Some(TEXT_MAX));
        // Cut only after the scrub, so no half of a secret stays.
        let late = format!("{} {SECRET}", "x".repeat(110));
        assert!(!clean(&late).unwrap().contains("sk-Synth"));
    }

    #[test]
    fn a_target_is_a_name_a_pattern_a_host_or_a_command() {
        let t = |tool: &str, input: Value| target(tool, &input);
        let bash = json!({"command": "cargo test", "description": "Run the tests"});
        assert_eq!(t("Bash", bash).as_deref(), Some("Run the tests"));
        let path = json!({"path": "src/a/router.rs"});
        assert_eq!(t("read", path).as_deref(), Some("router.rs"));
        let query = json!({"query": "openat2"});
        assert_eq!(t("web_search", query).as_deref(), Some("openat2"));
        // An omp edit names its files in its input, and an omp command says what
        // it is for in a field of its own.
        let edit = json!({"input": "@@:open /work/src/a/gate.rs\n@@ 3\n+x\n@@:open b.rs\n"});
        assert_eq!(t("edit", edit).as_deref(), Some("gate.rs"));
        let bash = json!({"command": "cargo test", "i": "Running the tests"});
        assert_eq!(t("bash", bash).as_deref(), Some("Running the tests"));
        let blank = json!({"command": "ls", "description": " ", "i": "Looking"});
        assert_eq!(t("Bash", blank).as_deref(), Some("Looking"));
        // An unknown tool, a missing field and another type say nothing.
        assert_eq!(t("edit", json!({"input": "no file"})), None);
        assert_eq!(t("mcp__x__send", json!({"text": "private"})), None);
        assert_eq!(t("Bash", json!({})), None);
        assert_eq!(t("Read", json!({"file_path": 7})), None);
        assert_eq!(t("WebFetch", json!({"url": "no host"})), None);
    }

    // invariant:11 one sentence of an answer or an error, and no more of it
    #[test]
    fn an_agent_that_ended_says_one_sentence_of_how() {
        let text = |t: &str| json!([{"type": "text", "text": t}]);
        let answer = "Two routes are open. private words";
        let hands = |name: &str, input: Value| {
            let call = calls(9, "m1", "t1", name, input);
            vec![user(10, "private words"), call]
        };
        let structured = json!({"notes": ["private words"], "summary": answer});
        let with = |mut records: Vec<Value>, more: Value| {
            records.push(more);
            records
        };
        let handed = with(
            hands(HANDBACK_TOOL, json!({"message": answer})),
            returns(8, "t1", false),
        );
        let short = Some("Two routes are open.");
        let cases = [
            (
                "told",
                vec![says(8, "m1", 5, "end_turn", text(answer))],
                short,
            ),
            (
                "structured",
                with(
                    with(
                        hands("StructuredOutput", structured),
                        returns(8, "t1", false),
                    ),
                    says(7, "m2", 5, "end_turn", text("private words")),
                ),
                short,
            ),
            ("handed", handed.clone(), short),
            // Open: the call has no result, it failed, or new work came.
            (
                "waits",
                hands(HANDBACK_TOOL, json!({"message": answer})),
                None,
            ),
            (
                "refused",
                with(
                    hands(HANDBACK_TOOL, json!({"message": answer})),
                    returns(8, "t1", true),
                ),
                None,
            ),
            ("again", with(handed, user(7, "one more thing")), None),
        ];
        let mut held = Held::new(false);
        let listed = cases
            .iter()
            .map(|(id, ..)| agent_file(None, id, json!({}), 5));
        held.list(listed.collect(), 0);
        for (id, records, _) in &cases {
            held.put_agent(None, id, records);
        }
        let told = held.told();
        for (id, _, said) in &cases {
            assert_eq!(row(&told.direct, id).said.as_deref(), *said, "{id}");
        }
        assert!(!serde_json::to_string(&told).unwrap().contains("private"));

        let mut held = Held::new(true);
        let ids = ["done", "failed", "works"];
        let files = ids.map(|id| FsAgentFile {
            has_output: true,
            ..file(FsAgentFileKind::Agent, None, Some(id), 5)
        });
        held.list(files.to_vec(), 0);
        let mut failed = omp_says(5, "error", json!([]));
        failed["message"]["errorMessage"] = json!("The model is away. private words");
        let done = omp_says(5, "stop", text(answer));
        let works = vec![done.clone(), omp_call(4)];
        for (id, records) in ids.iter().zip([vec![done], vec![failed], works]) {
            let all: Vec<Value> = omp_head().into_iter().chain(records).collect();
            held.put_agent(None, id, &all);
        }
        let told = held.told();
        let said = |id| row(&told.direct, id).said.as_deref();
        assert_eq!(said("done"), short);
        assert_eq!(said("failed"), Some("The model is away."));
        assert_eq!(said("works"), None);
        assert!(!serde_json::to_string(&told).unwrap().contains("private"));
    }

    #[test]
    fn a_request_names_the_agents_whose_result_it_quotes() {
        let long = |what: &str| {
            format!("{what} is described here in enough words to be found again, line by \"line\".\nThen more.")
        };
        let with = |id: &str, text: String| {
            let mut r = result(id, id);
            r["result"] = json!({"verdict": "ok", "facts": text});
            r
        };
        let started = |id: &str| started(id, id, &format!("name-{id}"));
        let common =
            "Every agent of this run is told the same rules, which stand in this one line.";
        let journal = [
            started("a1"),
            started("a2"),
            started("a3"),
            started("a4"),
            with("a1", long("The first part")),
            with("a2", long("The second part")),
            with("a4", common.to_string()),
            started("b1"),
            with("a3", long("The third part")),
            with("b1", long("The own answer")),
        ];
        let held = open_run(&["a1", "a2", "a3", "a4", "b1"], &journal);
        let quoted = |id: &str, request: &str, operator: Option<&str>| {
            let refs = held.quoted_in(RUN, id, request, operator)?;
            Some(refs.into_iter().map(|r| r.id).collect::<Vec<_>>())
        };
        // As escaped JSON, and as it is.
        let escaped = json!({"facts": long("The second part")}).to_string();
        let request = format!("Compare.\n{escaped}\n\n{}", long("The first part"));
        assert_eq!(quoted("b1", &request, None).unwrap(), ["a1", "a2"]);
        let refs = held.quoted_in(RUN, "b1", &request, None).unwrap();
        assert_eq!(refs[0].label, "name-a1");
        // One whose result came after this agent was started, and its own.
        let late = format!("{} {}", long("The third part"), long("The own answer"));
        assert!(quoted("b1", &late, None).unwrap().is_empty());
        // What the operator wrote for all of them links nobody.
        assert_eq!(quoted("b1", common, None).unwrap(), ["a4"]);
        assert!(quoted("b1", common, Some(common)).unwrap().is_empty());
        // Its start is not in the journal yet.
        assert_eq!(quoted("zz", &request, None), None);
    }

    #[test]
    fn unknown_records_and_fields_change_nothing() {
        let records = [
            user(9, "p"),
            calls(8, "m1", "t1", "Bash", json!({"command": "ls"})),
            returns(7, "t1", true),
            calls(6, "m2", "t2", "Read", json!({"file_path": "/a/b.rs"})),
        ];
        let mut odd = Vec::new();
        for mut r in records.clone() {
            r["future"] = json!({"type": "assistant", "message": {"id": 3}});
            r["message"]["future"] = json!([1, 2]);
            odd.push(
                json!({"type": "future", "timestamp": at(1), "message": {"content": [
                {"type": "tool_use", "id": "x", "name": "Bash"}]}}),
            );
            odd.push(json!({"type": 5}));
            odd.push(json!([1]));
            odd.push(json!({"type": "assistant"}));
            odd.push(r);
        }
        let told = |records: &[Value]| {
            let mut held = open_run(&["a1"], &[started("k1", "a1", "one")]);
            held.put_agent(Some(RUN), "a1", records);
            held.told()
        };
        assert_eq!(told(&records), told(&odd));
        // A line cut in two or no JSON at all is passed over.
        let mut a = AgentFacts::default();
        a.ingest(false, "{\"type\":\"assis\nnot json\n\n");
        assert_eq!((a.tools, a.last_unix), (0, None));
        assert!(RunFacts::parse("{\"status\":\"comp").is_none());
        assert!(RunFacts::parse("[]").is_none());
        let bare = RunFacts::parse("{}").unwrap();
        assert_eq!(bare.status, TermAgentRunStatus::Ended);
        let future = RunFacts::parse("{\"status\":\"future\"}").unwrap();
        assert_eq!(future.status, TermAgentRunStatus::Ended);
    }
}
