//! What the agents of a terminal's session do (AGENTS): the answer types of
//! `GET /api/terms/{id}/agents` (`kb-agents/1`) and of
//! `GET /api/terms/{id}/agents/{agent}/tail`, which is the live tail's answer
//! ([`conv_tail_cache::SCHEMA`]) for one agent. `docs/http-api.md` says what
//! each field means; `tests/fixtures/agents/` holds an example of each answer,
//! which the web app's tests read too.
//!
//! Every value is a fact read from a file on the host. What is not known is
//! ABSENT: never 0, never a guess. The names, labels and command lines in here
//! are session content, so no type prints them in its `Debug` form.
//!
//! [`conv_tail_cache::SCHEMA`]: crate::terminal::conv_tail_cache::SCHEMA

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::terminal::conv_tail_cache::{TailAnswer, TailTurn};

/// The wire schema string of the list.
pub const SCHEMA: &str = "kb-agents/1";

// (Plain comments on the exported types, not doc comments: ts-rs would copy a
// doc comment into the generated TS file.)

// The answer of `GET /api/terms/{id}/agents`. `open` is how many agents run,
// over all runs and `direct`. `partial`: some files are not read yet, so
// figures are still absent. `more`: files that the runner's caps left out.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermAgentsAnswer {
    pub schema: String,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub reason: Option<TermAgentsReason>,
    pub as_of_unix: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub session_id: Option<String>,
    pub open: u32,
    pub partial: bool,
    pub more: u32,
    pub runs: Vec<TermAgentRun>,
    pub direct: Vec<TermAgent>,
}

impl TermAgentsAnswer {
    /// The answer that has no list to give: a reason, no agents.
    pub fn unavailable(
        reason: TermAgentsReason,
        session_id: Option<String>,
        as_of_unix: i64,
    ) -> Self {
        Self {
            schema: SCHEMA.to_string(),
            available: false,
            reason: Some(reason),
            as_of_unix,
            session_id,
            open: 0,
            partial: false,
            more: 0,
            runs: Vec::new(),
            direct: Vec::new(),
        }
    }
}

// Why there is no list.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TermAgentsReason {
    Unbound,
    UnsupportedHarness,
    NotFound,
    RunnerTooOld,
    Unavailable,
}

// One workflow run. `agents_omitted`: an older run that has ended, told by its
// figures only; `?run=` asks for its agents. `duration_ms` is the harness's own.
// `counts` is absent until the run's file is read.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermAgentRun {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub task_id: Option<String>,
    pub status: TermAgentRunStatus,
    pub phases: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub started_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub ended_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub counts: Option<TermAgentCounts>,
    pub agents_omitted: bool,
    pub agents: Vec<TermAgent>,
}

// How a run stands. `no-end`: no end is recorded and nothing was written for an
// hour. `ended`: an end is recorded, but how it ended is not known.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TermAgentRunStatus {
    Open,
    Completed,
    Failed,
    Killed,
    Ended,
    NoEnd,
}

// The agents of one run by state; an agent that was tried again counts once.
// `limit`: how many of `failed` stopped on a usage limit, absent when none did.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermAgentCounts {
    pub open: u32,
    pub finished: u32,
    pub failed: u32,
    pub stopped: u32,
    pub no_end: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<u32>", optional))]
    pub limit: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

// One agent. An agent that was tried again is ONE row under its newest id;
// `earlier_ids` are the ids it had. `readable`: its turns can be asked for.
// `output_tokens` is what it wrote, `context_tokens` the harness's own figure
// for its context at the end: the two are never added up.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermAgent {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub phase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub agent_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub parent: Option<String>,
    pub tries: u32,
    pub earlier_ids: Vec<String>,
    pub state: TermAgentState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub why: Option<TermAgentWhy>,
    pub readable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub started_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub ended_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub last_write_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub tools: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub errors: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub context_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub pending: Option<TermAgentPending>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub last_tool: Option<TermAgentTool>,
}

// How an agent stands. `open`: no end is recorded, which is all that is known.
// `no-end`: the same, and nothing was written for an hour.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TermAgentState {
    Open,
    Finished,
    Failed,
    Stopped,
    NoEnd,
}

// Why an agent failed: a usage limit, or any other error.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TermAgentWhy {
    Limit,
    Error,
}

// The tool calls that have no result yet: how many, and the oldest of them.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermAgentPending {
    pub count: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub since_unix: Option<i64>,
}

// The tool call started last, with a result or without.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermAgentTool {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub at_unix: Option<i64>,
}

// Hand-written Debug forms: ids, states and counts. The derived ones would put
// labels and command lines into any log line or panic message.
impl fmt::Debug for TermAgentsAnswer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TermAgentsAnswer")
            .field("available", &self.available)
            .field("reason", &self.reason)
            .field("open", &self.open)
            .field("partial", &self.partial)
            .field("more", &self.more)
            .field("runs", &self.runs)
            .field("direct", &self.direct)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for TermAgentRun {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TermAgentRun")
            .field("id", &self.id)
            .field("status", &self.status)
            .field("counts", &self.counts)
            .field("agents_omitted", &self.agents_omitted)
            .field("agents", &self.agents)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for TermAgent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TermAgent")
            .field("state", &self.state)
            .field("why", &self.why)
            .field("tries", &self.tries)
            .field("readable", &self.readable)
            .field("tools", &self.tools)
            .field("pending", &self.pending)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for TermAgentPending {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TermAgentPending")
            .field("count", &self.count)
            .field("since_unix", &self.since_unix)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for TermAgentTool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TermAgentTool")
            .field("at_unix", &self.at_unix)
            .finish_non_exhaustive()
    }
}

// The answer of `GET /api/terms/{id}/agents/{agent}/tail`: `kb-conv-tail/1`
// without `writing`, so the client that reads the main tail reads this one. No
// capture is joined: `capture_newest_turn_id` is always null and `gap` false.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, Serialize)]
pub struct TermAgentTailAnswer {
    pub schema: &'static str,
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "ts-export",
        ts(
            optional,
            type = "\"unbound\" | \"unsupported-harness\" | \"not-found\" | \"tail-unavailable\""
        )
    )]
    pub reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub session_id: Option<String>,
    #[cfg_attr(
        feature = "ts-export",
        ts(type = "Array<import(\"./Turn\").Turn & { provisional: boolean, stable: boolean, }>")
    )]
    pub turns: Vec<TailTurn>,
    pub capture_newest_turn_id: Option<String>,
    pub next_from: u64,
    pub size: u64,
    pub gap: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub cursor: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<bool>", optional))]
    pub unchanged: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<bool>", optional))]
    pub delta: bool,
    pub as_of_unix: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub last_entry_unix: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub last_answer_unix: Option<i64>,
}

impl TermAgentTailAnswer {
    /// The tail composed from one agent's transcript, as this route sends it.
    pub fn new(answer: &TailAnswer, as_of_unix: i64) -> Self {
        Self {
            schema: answer.schema,
            available: answer.available,
            reason: answer.reason,
            session_id: answer.session_id.clone(),
            turns: answer.turns.clone(),
            capture_newest_turn_id: None,
            next_from: answer.next_from,
            size: answer.size,
            gap: false,
            cursor: answer.cursor.clone(),
            unchanged: answer.unchanged,
            delta: answer.delta,
            as_of_unix,
            last_entry_unix: answer.last_entry_unix,
            last_answer_unix: answer.last_answer_unix,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::terminal::agents_facts::tally;
    use crate::terminal::conv_tail_cache::REASON_UNAVAILABLE;

    /// The example answers. The web app's tests read the same files.
    const LISTS: [(&str, &str); 8] = [
        (
            "workflow-open",
            include_str!("../../tests/fixtures/agents/workflow-open.json"),
        ),
        (
            "workflow-completed",
            include_str!("../../tests/fixtures/agents/workflow-completed.json"),
        ),
        (
            "workflow-killed",
            include_str!("../../tests/fixtures/agents/workflow-killed.json"),
        ),
        (
            "direct",
            include_str!("../../tests/fixtures/agents/direct.json"),
        ),
        ("omp", include_str!("../../tests/fixtures/agents/omp.json")),
        (
            "capped",
            include_str!("../../tests/fixtures/agents/capped.json"),
        ),
        (
            "none",
            include_str!("../../tests/fixtures/agents/none.json"),
        ),
        (
            "runner-too-old",
            include_str!("../../tests/fixtures/agents/runner-too-old.json"),
        ),
    ];

    fn parsed(name: &str, text: &str) -> TermAgentsAnswer {
        serde_json::from_str(text).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    #[test]
    fn every_example_is_exactly_what_the_types_write() {
        for (name, text) in LISTS {
            let want: Value = serde_json::from_str(text).expect(name);
            let got = serde_json::to_value(parsed(name, text)).expect(name);
            assert_eq!(got, want, "{name}");
        }
    }

    /// The counts of the examples agree with their rows, and what belongs to
    /// one state is absent in the others.
    #[test]
    fn the_examples_keep_the_rules_of_the_contract() {
        for (name, text) in LISTS {
            let a = parsed(name, text);
            assert_eq!(a.schema, SCHEMA, "{name}");
            assert_eq!(a.available, a.reason.is_none(), "{name}");
            let mut open = tally(&a.direct).open;
            for run in &a.runs {
                open += run.counts.map_or(0, |c| c.open);
                if run.agents_omitted {
                    assert!(run.agents.is_empty(), "{name} {}", run.id);
                } else {
                    assert_eq!(run.counts, Some(tally(&run.agents)), "{name} {}", run.id);
                }
            }
            assert_eq!(a.open, open, "{name}");
            for agent in a.runs.iter().flat_map(|r| &r.agents).chain(&a.direct) {
                let at = format!("{name} {}", agent.id);
                let failed = agent.state == TermAgentState::Failed;
                assert_eq!(agent.why.is_some(), failed, "{at}");
                assert!(agent.tries as usize > agent.earlier_ids.len(), "{at}");
                if agent.state != TermAgentState::Open && agent.state != TermAgentState::NoEnd {
                    assert!(agent.pending.is_none(), "{at}");
                } else {
                    assert!(agent.ended_unix.is_none(), "{at}");
                }
            }
        }
    }

    #[test]
    fn an_answer_without_a_list_is_the_example() {
        let (_, text) = LISTS[7];
        let want: Value = serde_json::from_str(text).unwrap();
        let sid = want["session_id"].as_str().map(str::to_string);
        let as_of = want["as_of_unix"].as_i64().unwrap();
        let got = TermAgentsAnswer::unavailable(TermAgentsReason::RunnerTooOld, sid, as_of);
        assert_eq!(serde_json::to_value(got).unwrap(), want);
    }

    #[test]
    fn an_agent_tail_without_a_tail_is_the_example() {
        let text = include_str!("../../tests/fixtures/agents/tail-unavailable.json");
        let want: Value = serde_json::from_str(text).unwrap();
        let sid = want["session_id"].as_str().map(str::to_string);
        let answer = TailAnswer::unavailable(REASON_UNAVAILABLE, sid);
        let as_of = want["as_of_unix"].as_i64().unwrap();
        let got = TermAgentTailAnswer::new(&answer, as_of);
        assert_eq!(serde_json::to_value(got).unwrap(), want);
    }

    #[test]
    fn the_debug_form_carries_no_label_and_no_command() {
        let (name, text) = LISTS[0];
        let dbg = format!("{:?}", parsed(name, text));
        assert!(dbg.contains("Open"), "{dbg}");
        for word in ["judge-security", "git grep", "review-wave"] {
            assert!(text.contains(word) && !dbg.contains(word), "{word}: {dbg}");
        }
    }
}
