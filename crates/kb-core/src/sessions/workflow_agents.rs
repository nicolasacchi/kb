//! The agents a session's workflows started, as facts in its capture.
//!
//! Claude Code writes a workflow's agents to
//! `<session>/subagents/workflows/<run>/agent-<id>.jsonl`, beside a
//! `journal.jsonl` that says who started and who gave a result. When the run is
//! over it writes `<session>/workflows/<run>.json`. A session can have more than
//! a thousand such agents, about a megabyte each, so a capture stores no text of
//! them: only who they were, what they used and how they ended
//! ([`WorkflowsBlock`], one more block after the transcript, absent when there
//! are none).
//!
//! * A file is read once. What was read is kept under its size, time and inode
//!   ([`FactsCache`]), and an unchanged file is not opened again.
//! * One capture reads at most [`ReadBudget`]. What is left waits for the next
//!   capture and is counted in `waiting`, never guessed.
//! * An agent counts once. A second try of the same step is an agent of its own
//!   on disk: it is one agent here, and the tokens of both tries count.
//! * The folder layout is not documented. A missing or strange file leaves a
//!   fact out and is never an error.
//!
//! SURFACED, NEVER SCORED (invariant #11).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{self, BufRead, Read as _};
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::resume::is_plain_token;
use super::usage_time::{SessionUsage, WorkflowsCounted, USAGE_KEEP_SECS};
use crate::session_scrub::{scrub_transcript, ScrubOptions};

/// The `<script>` id of the block.
pub const WORKFLOW_AGENTS_BLOCK_ID: &str = "kb-session-workflow-agents";

/// Most bytes the block's runs take. Past it the oldest runs keep their sums
/// and lose the list of their agents.
const RUNS_CAP_BYTES: usize = 512 * 1024;
/// Most characters of a label, a phase or a name.
const LABEL_CHARS: usize = 120;
/// Most bytes of an agent's `.meta.json` (about 250 in practice).
const META_CAP_BYTES: u64 = 64 * 1024;
/// Most bytes of a run's journal or of its own file (under 1 MiB in practice).
const RUN_FILE_CAP_BYTES: u64 = 16 * 1024 * 1024;

// How an agent ended, as far as a file says so. `retried`: a later agent did the
// same step. `failed`: an API error was its last message, or the journal or the
// run says so.
// `stopped`: the run was stopped before it gave a result. `open`: no end is
// recorded, which does not mean that it runs. (Plain comments on these types:
// ts-rs would copy doc comments into the generated files.)
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkflowAgentState {
    Finished,
    Failed,
    Retried,
    Stopped,
    Open,
}

// One agent. `tokens` are input and output, as for every other subagent.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowAgent {
    pub agent_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub phase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub model: Option<String>,
    pub state: WorkflowAgentState,
    pub tokens: u64,
    pub tool_calls: u32,
    pub errors: u32,
}

// Sums. `agents` counts a step that was tried twice once; the other three count
// both tries.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowTotals {
    pub agents: u32,
    pub tokens: u64,
    pub tool_calls: u32,
    pub errors: u32,
}

impl WorkflowTotals {
    fn count(&mut self, a: &WorkflowAgent) {
        self.agents += u32::from(a.state != WorkflowAgentState::Retried);
        self.tokens = self.tokens.saturating_add(a.tokens);
        self.tool_calls = self.tool_calls.saturating_add(a.tool_calls);
        self.errors = self.errors.saturating_add(a.errors);
    }

    fn add(&mut self, o: &WorkflowTotals) {
        self.agents = self.agents.saturating_add(o.agents);
        self.tokens = self.tokens.saturating_add(o.tokens);
        self.tool_calls = self.tool_calls.saturating_add(o.tool_calls);
        self.errors = self.errors.saturating_add(o.errors);
    }
}

// One run. `status` is the run's own word, absent while it has not ended.
// `not_listed`: agents that are in the sums and not in `agents`, for room.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowRun {
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub started_unix: Option<i64>,
    pub totals: WorkflowTotals,
    pub agents: Vec<WorkflowAgent>,
    pub not_listed: u32,
}

// What a session's workflows started, latest run first. `since_unix`: when this
// host began to count workflow agents; a session captured last before then does
// not have them. `waiting`: agents not counted yet, or not to their end.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct WorkflowAgents {
    pub since_unix: i64,
    pub waiting: u32,
    pub totals: WorkflowTotals,
    pub runs: Vec<WorkflowRun>,
}

/// The block as a capture holds it: [`WorkflowAgents`] and the tokens of all of
/// them by the time of their messages.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowsBlock {
    pub since_unix: i64,
    #[serde(default)]
    pub waiting: u32,
    #[serde(default)]
    pub totals: WorkflowTotals,
    #[serde(default)]
    pub runs: Vec<WorkflowRun>,
    #[serde(default)]
    pub usage: SessionUsage,
}

impl WorkflowsBlock {
    /// What a reader is shown.
    pub fn view(&self) -> WorkflowAgents {
        WorkflowAgents {
            since_unix: self.since_unix,
            waiting: self.waiting,
            totals: self.totals,
            runs: self.runs.clone(),
        }
    }

    /// Redact the names in it as `opts` asks, and say how often it had to. They
    /// are the only text of the block that people or models wrote.
    pub fn scrub(&mut self, opts: &ScrubOptions) -> u32 {
        let mut hits = 0;
        let mut redact = |text: &mut Option<String>| {
            if let Some(t) = text {
                let (clean, report) = scrub_transcript(t, opts);
                hits += report.total;
                *t = clean;
            }
        };
        for run in &mut self.runs {
            redact(&mut run.name);
            for agent in &mut run.agents {
                redact(&mut agent.label);
                redact(&mut agent.phase);
            }
        }
        hits
    }
}

/// `own` with the tokens of the session's workflow agents.
pub fn with_workflows(mut own: SessionUsage, block: Option<&WorkflowsBlock>) -> SessionUsage {
    let Some(block) = block else {
        return own;
    };
    own.absorb(block.usage.clone());
    own.workflows = Some(WorkflowsCounted {
        since: block.since_unix,
        waiting: block.waiting,
    });
    own
}

/// The block for a capture's tail, `""` without agents (absent, not empty).
pub fn render_workflows_block(block: Option<&WorkflowsBlock>) -> String {
    let Some(json) = block.and_then(|b| serde_json::to_string(b).ok()) else {
        return String::new();
    };
    // A label that holds `</script>` must not end the block.
    let json = json.replace("</", "<\\/");
    format!(r#"<script type="application/json" id="{WORKFLOW_AGENTS_BLOCK_ID}">{json}</script>"#)
}

/// The block of a capture; `None` when it has none or it does not parse.
pub fn extract_workflows_block(html: &str) -> Option<WorkflowsBlock> {
    let marker = format!(r#"id="{WORKFLOW_AGENTS_BLOCK_ID}">"#);
    let from = html.find(&marker)? + marker.len();
    let to = from + html[from..].find("</script>")?;
    serde_json::from_str(&html[from..to]).ok()
}

/// How much one capture reads of agents it has not read before.
#[derive(Debug, Clone, Copy)]
pub struct ReadBudget {
    pub bytes: u64,
    pub time: Duration,
}

impl Default for ReadBudget {
    /// A capture runs at the end of a turn, on a disk others use too.
    fn default() -> Self {
        ReadBudget {
            bytes: 64 * 1024 * 1024,
            time: Duration::from_secs(5),
        }
    }
}

impl ReadBudget {
    /// For a capture nobody waits for. The capture at the end of a session is
    /// often the only one after its workflow, so it should reach all of it; it
    /// still ends well inside the 120 s its hook gives it.
    pub fn detached() -> Self {
        ReadBudget {
            bytes: 256 * 1024 * 1024,
            time: Duration::from_secs(20),
        }
    }
}

/// A file as it was when it was read. The same three figures: the same file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Stamp {
    size: u64,
    mtime_ns: i64,
    inode: u64,
}

impl Stamp {
    /// `None` when `path` is not a regular file. A link is not followed: these
    /// folders hold none, and one could lead anywhere.
    fn of(path: &Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt as _;
        let m = std::fs::symlink_metadata(path).ok()?;
        m.is_file().then(|| Stamp {
            size: m.size(),
            mtime_ns: m
                .mtime()
                .saturating_mul(1_000_000_000)
                .saturating_add(m.mtime_nsec()),
            inode: m.ino(),
        })
    }
}

/// What an agent's own two files say.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct AgentFacts {
    stamp: Stamp,
    label: Option<String>,
    phase: Option<String>,
    model: Option<String>,
    tokens: u64,
    tool_calls: u32,
    errors: u32,
    /// Its last message is an API error: it got no further.
    api_error: bool,
    usage: SessionUsage,
}

/// What a run's journal and its own file say.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct RunFacts {
    journal: Option<Stamp>,
    run_file: Option<Stamp>,
    name: Option<String>,
    status: Option<String>,
    started_unix: Option<i64>,
    finished: BTreeSet<String>,
    retried: BTreeSet<String>,
    failed: BTreeSet<String>,
}

/// The version of the cache file. Another one is read as empty, which costs one
/// more read of every agent: raise it when the way of counting changes.
const CACHE_VERSION: u8 = 1;

/// What earlier captures of one session read, by run and agent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactsCache {
    version: u8,
    runs: BTreeMap<String, RunFacts>,
    /// By `<run>/<agent>`.
    agents: BTreeMap<String, AgentFacts>,
}

impl FactsCache {
    /// Empty when `text` is missing, broken or of another version.
    pub fn parse(text: Option<&str>) -> Self {
        text.and_then(|t| serde_json::from_str::<FactsCache>(t).ok())
            .filter(|c| c.version == CACHE_VERSION)
            .unwrap_or_default()
    }

    pub fn to_text(&self) -> Option<String> {
        serde_json::to_string(self).ok()
    }
}

/// What [`collect`] found.
#[derive(Debug, Default)]
pub struct Collected {
    /// `None` without a single workflow agent.
    pub block: Option<WorkflowsBlock>,
    /// Agent files this call opened.
    pub files_read: u32,
}

struct AgentFile {
    id: String,
    key: String,
    stamp: Stamp,
}

struct RunFiles {
    id: String,
    /// When an agent of the run last wrote.
    newest_ns: i64,
    agents: Vec<AgentFile>,
}

/// Count the workflow agents of the session whose folder is `session_dir`.
/// `cache` has what was read before and is brought up to date. `direct` are ids
/// that count as the session's own subagents already. `since` is stored as told.
pub fn collect(
    session_dir: &Path,
    cache: &mut FactsCache,
    direct: &HashSet<String>,
    since: i64,
    budget: ReadBudget,
) -> Collected {
    let root = session_dir.join("subagents").join("workflows");
    let mut runs = list_runs(&root, direct);
    if runs.is_empty() {
        return Collected::default();
    }
    cache.version = CACHE_VERSION;
    let start = Instant::now();
    let mut left = budget.bytes;
    let mut files_read = 0u32;
    // The latest first: when the budget ends, what is missing is the oldest.
    for run in &mut runs {
        refresh_run(session_dir, &root, &run.id, cache);
        run.agents
            .sort_by(|a, b| (b.stamp.mtime_ns, &a.id).cmp(&(a.stamp.mtime_ns, &b.id)));
        for a in &run.agents {
            if cache.agents.get(&a.key).is_some_and(|f| f.stamp == a.stamp) {
                continue;
            }
            // One file is always read, so that no size can stop the count.
            let fits = files_read == 0 || (a.stamp.size <= left && start.elapsed() < budget.time);
            if !fits {
                continue;
            }
            files_read += 1;
            left = left.saturating_sub(a.stamp.size);
            if let Ok(facts) = read_agent(&root.join(&run.id), &a.id, a.stamp) {
                cache.agents.insert(a.key.clone(), facts);
            }
        }
    }
    // What is gone from the disk is gone from the count.
    let run_ids: HashSet<&str> = runs.iter().map(|r| r.id.as_str()).collect();
    let keys: HashSet<&str> = runs
        .iter()
        .flat_map(|r| r.agents.iter().map(|a| a.key.as_str()))
        .collect();
    cache.runs.retain(|id, _| run_ids.contains(id.as_str()));
    cache.agents.retain(|key, _| keys.contains(key.as_str()));
    Collected {
        block: Some(compose(&runs, cache, since)),
        files_read,
    }
}

/// The runs with at least one agent, latest first. An agent that two runs hold
/// stays with the later one.
fn list_runs(root: &Path, direct: &HashSet<String>) -> Vec<RunFiles> {
    let mut runs: Vec<RunFiles> = plain_names(root, true)
        .into_iter()
        .map(|id| {
            let agents: Vec<AgentFile> = plain_names(&root.join(&id), false)
                .into_iter()
                .filter_map(|name| {
                    let agent = name.strip_prefix("agent-")?.strip_suffix(".jsonl")?;
                    if !is_plain_token(agent) || direct.contains(agent) {
                        return None;
                    }
                    Some(AgentFile {
                        id: agent.to_string(),
                        key: format!("{id}/{agent}"),
                        stamp: Stamp::of(&root.join(&id).join(&name))?,
                    })
                })
                .collect();
            RunFiles {
                newest_ns: agents.iter().map(|a| a.stamp.mtime_ns).max().unwrap_or(0),
                id,
                agents,
            }
        })
        .collect();
    runs.sort_by(|a, b| (b.newest_ns, &a.id).cmp(&(a.newest_ns, &b.id)));
    let mut seen: HashSet<String> = HashSet::new();
    for run in &mut runs {
        run.agents.retain(|a| seen.insert(a.id.clone()));
    }
    runs.retain(|r| !r.agents.is_empty());
    runs
}

/// The plain names in `dir`: its folders, or its regular files. No link counts
/// as either.
fn plain_names(dir: &Path, folders: bool) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_type()
                .is_ok_and(|t| if folders { t.is_dir() } else { t.is_file() })
        })
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| is_plain_token(n))
        .collect()
}

/// Read the run's journal and its own file again when one of them changed.
fn refresh_run(session_dir: &Path, root: &Path, id: &str, cache: &mut FactsCache) {
    let journal_path = root.join(id).join("journal.jsonl");
    let run_path = session_dir.join("workflows").join(format!("{id}.json"));
    let (journal, run_file) = (Stamp::of(&journal_path), Stamp::of(&run_path));
    let known = cache.runs.get(id);
    if known.is_some_and(|r| r.journal == journal && r.run_file == run_file) {
        return;
    }
    let mut facts = RunFacts {
        journal,
        run_file,
        ..RunFacts::default()
    };
    if journal.is_some() {
        read_journal(&journal_path, &mut facts);
    }
    if run_file.is_some() {
        read_run_file(&run_path, &mut facts);
    }
    cache.runs.insert(id.to_string(), facts);
}

#[derive(Deserialize)]
struct JournalLine {
    #[serde(rename = "type")]
    kind: String,
    key: Option<String>,
    #[serde(rename = "agentId")]
    agent_id: Option<String>,
}

fn read_journal(path: &Path, facts: &mut RunFacts) {
    let Ok(file) = std::fs::File::open(path) else {
        return;
    };
    // The step each agent was started for: a step that is started again has a
    // new agent under the same key.
    let mut latest: HashMap<String, String> = HashMap::new();
    for line in Lines::new(io::BufReader::new(file.take(RUN_FILE_CAP_BYTES))) {
        let Ok(l) = serde_json::from_str::<JournalLine>(&line) else {
            continue;
        };
        let Some(agent) = l.agent_id else {
            continue;
        };
        match l.kind.as_str() {
            "result" => {
                facts.finished.insert(agent);
            }
            "started" => {
                let before = l.key.and_then(|k| latest.insert(k, agent.clone()));
                facts.retried.extend(before.filter(|b| *b != agent));
            }
            "failed" => {
                facts.failed.insert(agent);
            }
            _ => {}
        }
    }
    // A step that gave its result was not retried, whatever was started later.
    facts.retried.retain(|a| !facts.finished.contains(a));
}

#[derive(Deserialize)]
struct RunFile {
    #[serde(rename = "workflowName", default)]
    name: serde_json::Value,
    #[serde(default)]
    status: serde_json::Value,
    #[serde(rename = "startTime", default)]
    start_ms: serde_json::Value,
    #[serde(rename = "workflowProgress", default)]
    progress: serde_json::Value,
}

fn read_run_file(path: &Path, facts: &mut RunFacts) {
    let Some(run) = read_capped(path, RUN_FILE_CAP_BYTES)
        .and_then(|bytes| serde_json::from_slice::<RunFile>(&bytes).ok())
    else {
        return;
    };
    facts.name = run.name.as_str().and_then(clean);
    facts.status = run
        .status
        .as_str()
        .filter(|s| matches!(*s, "completed" | "killed" | "failed"))
        .map(str::to_string);
    facts.started_unix = run.start_ms.as_i64().map(|ms| ms.div_euclid(1000));
    for step in run.progress.as_array().into_iter().flatten() {
        if step["state"] == "error" {
            facts
                .failed
                .extend(step["agentId"].as_str().map(str::to_string));
        }
    }
}

/// At most `cap` bytes of a file; `None` when it is longer or cannot be read.
fn read_capped(path: &Path, cap: u64) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let file = std::fs::File::open(path).ok()?;
    file.take(cap + 1).read_to_end(&mut out).ok()?;
    (out.len() as u64 <= cap).then_some(out)
}

/// A name out of a harness file, fit to be stored: no secret, one line, short.
fn clean(s: &str) -> Option<String> {
    let (s, _) = scrub_transcript(s, &ScrubOptions::secrets_only());
    let line: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let line = super::truncate_chars(line.trim(), LABEL_CHARS);
    (!line.is_empty()).then_some(line)
}

/// Read one agent. `stamp` was taken before this, so a file that grows
/// meanwhile is read again next time.
fn read_agent(run_dir: &Path, id: &str, stamp: Stamp) -> io::Result<AgentFacts> {
    let file = std::fs::File::open(run_dir.join(format!("agent-{id}.jsonl")))?;
    let mut lines = Lines::new(io::BufReader::with_capacity(64 * 1024, file));
    let mut api_error = false;
    // The one parse every subagent goes through, so that all count alike. It
    // gets only the lines it can count something in: half of such a file is
    // text the agent was given.
    let counted = lines.by_ref().filter(|line| {
        if line.contains(r#""isApiErrorMessage":true"#) {
            api_error = true;
        } else if line.contains(r#""type":"assistant""#) || line.contains(r#""type":"user""#) {
            api_error = false;
        }
        line.contains(r#""assistant""#) || line.contains(r#""is_error""#)
    });
    let digest = super::parse_subagent_lines(counted, id);
    if let Some(e) = lines.err {
        return Err(e);
    }
    let usage = digest.usage.unwrap_or_default();
    let meta: serde_json::Value = read_capped(
        &run_dir.join(format!("agent-{id}.meta.json")),
        META_CAP_BYTES,
    )
    .and_then(|bytes| serde_json::from_slice(&bytes).ok())
    .unwrap_or_default();
    let of_meta = |key: &str| meta[key].as_str().and_then(clean);
    // The model that answered; before the first answer, the one asked for.
    let answered = usage
        .models
        .iter()
        .max_by_key(|m| m.slots.iter().map(|s| s.total()).sum::<u64>())
        .and_then(|m| m.model.clone());
    Ok(AgentFacts {
        stamp,
        label: of_meta("description"),
        phase: of_meta("workflowPhase"),
        model: answered
            .and_then(|m| clean(&m))
            .or_else(|| of_meta("model")),
        tokens: digest.tokens,
        tool_calls: digest.tool_calls,
        errors: digest.errors,
        api_error,
        usage,
    })
}

/// The lines of a file, one in memory at a time. A read error ends them and
/// stays in `err`.
struct Lines<R> {
    reader: R,
    buf: Vec<u8>,
    err: Option<io::Error>,
}

impl<R: BufRead> Lines<R> {
    fn new(reader: R) -> Self {
        Lines {
            reader,
            buf: Vec::new(),
            err: None,
        }
    }
}

impl<R: BufRead> Iterator for Lines<R> {
    type Item = String;

    fn next(&mut self) -> Option<String> {
        self.buf.clear();
        match self.reader.read_until(b'\n', &mut self.buf) {
            Ok(0) => None,
            // The last line may be half written, in the middle of a character.
            Ok(_) => Some(String::from_utf8_lossy(&self.buf).into_owned()),
            Err(e) => {
                self.err = Some(e);
                None
            }
        }
    }
}

fn state_of(id: &str, facts: &AgentFacts, run: &RunFacts) -> WorkflowAgentState {
    if run.finished.contains(id) {
        WorkflowAgentState::Finished
    } else if run.retried.contains(id) {
        WorkflowAgentState::Retried
    } else if facts.api_error || run.failed.contains(id) {
        WorkflowAgentState::Failed
    } else if run.status.as_deref() == Some("killed") {
        WorkflowAgentState::Stopped
    } else {
        WorkflowAgentState::Open
    }
}

/// Pure: the files as they were listed and what is known of them.
fn compose(files: &[RunFiles], cache: &FactsCache, since: i64) -> WorkflowsBlock {
    let mut block = WorkflowsBlock {
        since_unix: since,
        ..WorkflowsBlock::default()
    };
    let nothing = RunFacts::default();
    for run in files {
        let known = cache.runs.get(&run.id).unwrap_or(&nothing);
        let mut first_at: Option<i64> = None;
        // By time and then id: the same files give the same bytes.
        let mut agents: Vec<(i64, WorkflowAgent)> = Vec::new();
        for a in &run.agents {
            let facts = cache.agents.get(&a.key);
            block.waiting += u32::from(facts.is_none_or(|f| f.stamp != a.stamp));
            // An older reading of a file that grew is right as far as it goes.
            let Some(facts) = facts else {
                continue;
            };
            let slots = facts.usage.models.iter().flat_map(|m| &m.slots);
            let at = slots.map(|s| s.at).min();
            first_at = match (first_at, at) {
                (Some(x), Some(y)) => Some(x.min(y)),
                (x, y) => x.or(y),
            };
            block.usage.absorb(facts.usage.clone());
            agents.push((
                at.unwrap_or(i64::MAX),
                WorkflowAgent {
                    agent_id: a.id.clone(),
                    label: facts.label.clone(),
                    phase: facts.phase.clone(),
                    model: facts.model.clone(),
                    state: state_of(&a.id, facts, known),
                    tokens: facts.tokens,
                    tool_calls: facts.tool_calls,
                    errors: facts.errors,
                },
            ));
        }
        if agents.is_empty() {
            continue;
        }
        agents.sort_by(|a, b| (a.0, &a.1.agent_id).cmp(&(b.0, &b.1.agent_id)));
        let agents: Vec<WorkflowAgent> = agents.into_iter().map(|(_, a)| a).collect();
        let mut totals = WorkflowTotals::default();
        agents.iter().for_each(|a| totals.count(a));
        block.totals.add(&totals);
        block.runs.push(WorkflowRun {
            run_id: run.id.clone(),
            name: known.name.clone(),
            status: known.status.clone(),
            started_unix: known.started_unix.or(first_at),
            totals,
            agents,
            not_listed: 0,
        });
    }
    block
        .runs
        .sort_by(|a, b| (b.started_unix, &a.run_id).cmp(&(a.started_unix, &b.run_id)));
    // No list has an order of its own: files are met in the order of their time,
    // which moves while they grow.
    block
        .usage
        .models
        .sort_by(|a, b| (&a.model, &a.provider).cmp(&(&b.model, &b.provider)));
    drop_old_steps(&mut block.usage);
    cap_runs(&mut block.runs, RUNS_CAP_BYTES);
    block
}

/// Keep the steps a session keeps: each agent was cut by its own newest step.
fn drop_old_steps(usage: &mut SessionUsage) {
    let slots = usage.models.iter().flat_map(|m| &m.slots);
    let Some(newest) = slots.map(|s| s.at).max() else {
        return;
    };
    for m in &mut usage.models {
        m.slots.retain(|s| s.at >= newest - USAGE_KEEP_SECS);
    }
    usage.models.retain(|m| !m.slots.is_empty());
}

/// Take the lists of agents out of the oldest runs until the rest fits.
fn cap_runs(runs: &mut [WorkflowRun], cap: usize) {
    let mut left = cap;
    let mut full = false;
    for run in runs {
        let size = serde_json::to_string(run).map_or(0, |s| s.len());
        full |= size > left;
        if full {
            run.not_listed = u32::try_from(run.agents.len()).unwrap_or(u32::MAX);
            run.agents.clear();
        } else {
            left -= size;
        }
    }
}

#[cfg(test)]
#[path = "workflow_agents_tests.rs"]
mod tests;
