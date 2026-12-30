//! The tokens of a session, cut by the time of its messages.
//!
//! `sessions.token_total` is one sum over a whole session, so a session that
//! ran for days says nothing about the last five hours. Every harness that
//! reports usage writes it on the message, beside the message's own time: this
//! module sums those in steps of [`USAGE_SLOT_SECS`], per model and provider,
//! while the capture is parsed. The result is small ([`SessionUsage`], kept in
//! `sessions.usage_json`, V0053), so a question about a window reads a few
//! columns and no transcript.
//!
//! Which message counts, and once, is [`super::stats`]' rule: the reading of a
//! record is taken from there. A message told twice stays in the step of its
//! first record; when the second telling differs, its figures replace the first.
//!
//! The subagents of a session count to it: their steps come from the capture's
//! subagent block, or, for a capture written before the block carried them,
//! from the subagents' stored text (which the capture may have cut). The agents
//! its workflows started count too ([`super::workflow_agents`]), from the block
//! that captures carry for them.
//!
//! Pure and deterministic given the bytes. SURFACED, NEVER SCORED (invariant
//! #11): no ranking module reads it.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::lineage::is_plain_token_pub;
use super::live::{status_provider, status_text};
use super::stats::{is_synthetic, reported_cost, usage_reading, Usage, UsageReading};
use super::SubagentsBlock;

/// The step usage is summed in, in seconds.
pub const USAGE_SLOT_SECS: i64 = 600;

/// How far before its newest step a session keeps its steps: a little more
/// than the longest window anyone asks for.
pub const USAGE_KEEP_SECS: i64 = 8 * 86_400;

/// The version `sessions.usage_json` is written in.
const COLUMN_VERSION: u8 = 1;

/// The start of the step `unix` falls in.
pub fn usage_slot(unix: i64) -> i64 {
    unix - unix.rem_euclid(USAGE_SLOT_SECS)
}

/// What one model used in one step.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "PackedSlot", into = "PackedSlot")]
pub struct UsageSlot {
    /// The start of the step, in unix seconds.
    pub at: i64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// The cost the harness reported, in millionths of a dollar. `None` when it
    /// reported none; never estimated.
    pub cost_micros: Option<u64>,
}

/// A step as it is stored: a session can have a thousand of them.
type PackedSlot = (i64, u64, u64, u64, u64, Option<u64>);

impl From<PackedSlot> for UsageSlot {
    fn from((at, input, output, cache_read, cache_write, cost_micros): PackedSlot) -> Self {
        UsageSlot {
            at,
            input,
            output,
            cache_read,
            cache_write,
            cost_micros,
        }
    }
}

impl From<UsageSlot> for PackedSlot {
    fn from(s: UsageSlot) -> Self {
        (
            s.at,
            s.input,
            s.output,
            s.cache_read,
            s.cache_write,
            s.cost_micros,
        )
    }
}

impl UsageSlot {
    /// Add the tokens and the cost of `other`; the time stays.
    pub fn add(&mut self, other: &UsageSlot) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
        self.cache_write = self.cache_write.saturating_add(other.cache_write);
        if let Some(c) = other.cost_micros {
            self.cost_micros = Some(self.cost_micros.unwrap_or(0).saturating_add(c));
        }
    }

    /// Take the tokens and the cost of `other` away again, never below nothing.
    pub fn take(&mut self, other: &UsageSlot) {
        self.input = self.input.saturating_sub(other.input);
        self.output = self.output.saturating_sub(other.output);
        self.cache_read = self.cache_read.saturating_sub(other.cache_read);
        self.cache_write = self.cache_write.saturating_sub(other.cache_write);
        if let Some(c) = other.cost_micros {
            self.cost_micros = self.cost_micros.map(|held| held.saturating_sub(c));
        }
    }

    /// All four kinds of tokens together.
    pub fn total(&self) -> u64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.cache_read)
            .saturating_add(self.cache_write)
    }

    fn of(at: i64, usage: Usage, cost: Option<f64>) -> Self {
        UsageSlot {
            at,
            input: usage.input,
            output: usage.output,
            cache_read: usage.cache_read,
            cache_write: usage.cache_write,
            cost_micros: cost.map(|c| (c * 1e6).round() as u64),
        }
    }
}

/// The steps of one model, oldest first. `provider` is who served it, only when
/// the harness said so.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default)]
    pub slots: Vec<UsageSlot>,
}

/// That a session's workflow agents are among its figures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowsCounted {
    /// When the capturing host began to count workflow agents, in unix seconds.
    pub since: i64,
    /// Agents not counted yet, or not to their end.
    #[serde(default)]
    pub waiting: u32,
}

/// The usage of one capture by time.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionUsage {
    #[serde(default)]
    pub models: Vec<ModelUsage>,
    /// Answers that could not be placed: the harness gave no usage with them,
    /// or no time.
    #[serde(default)]
    pub unplaced: u32,
    /// Ids of other sessions whose usage is in `models` already: omp writes a
    /// subagent as a session of its own, which may have a capture of its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub includes: Vec<String>,
    /// `None` without workflow agents, and in figures from before they counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflows: Option<WorkflowsCounted>,
}

impl SessionUsage {
    /// Count what `other` used as this session's own.
    pub fn absorb(&mut self, other: SessionUsage) {
        for theirs in other.models {
            let own = self
                .models
                .iter_mut()
                .find(|m| m.model == theirs.model && m.provider == theirs.provider);
            let Some(own) = own else {
                self.models.push(theirs);
                continue;
            };
            for slot in theirs.slots {
                match own.slots.binary_search_by_key(&slot.at, |s| s.at) {
                    Ok(i) => own.slots[i].add(&slot),
                    Err(i) => own.slots.insert(i, slot),
                }
            }
        }
        self.unplaced = self.unplaced.saturating_add(other.unplaced);
        for id in other.includes {
            if !self.includes.contains(&id) {
                self.includes.push(id);
            }
        }
    }

    /// The text of `sessions.usage_json`.
    pub fn to_column(&self) -> Option<String> {
        serde_json::to_string(&(COLUMN_VERSION, self)).ok()
    }

    /// Read `sessions.usage_json`; `None` for a text of another version, which
    /// reads as "not counted".
    pub fn from_column(text: &str) -> Option<Self> {
        let (version, usage) = serde_json::from_str::<(u8, SessionUsage)>(text).ok()?;
        (version == COLUMN_VERSION).then_some(usage)
    }
}

struct Placed {
    model: usize,
    counted: UsageSlot,
}

struct ModelSlots {
    model: Option<String>,
    provider: Option<String>,
    slots: BTreeMap<i64, UsageSlot>,
}

/// Sums the usage of assistant records by time while a transcript is walked.
#[derive(Default)]
pub(crate) struct UsageClock {
    /// Where each message was counted, by the ledger's dedupe key. Bounded like
    /// the ledger: past the cap a new key is counted and not remembered.
    placed: HashMap<String, Placed>,
    models: Vec<ModelSlots>,
    unplaced: u32,
}

impl UsageClock {
    /// Take one assistant record. `read` is its usage and reported cost
    /// (`None`: it carries no usage), `at` its time in unix seconds.
    pub(crate) fn record(
        &mut self,
        v: &Value,
        read: Option<&(UsageReading, Option<f64>)>,
        at: Option<i64>,
    ) {
        let Some((reading, cost)) = read else {
            if !is_synthetic(v) {
                self.unplaced = self.unplaced.saturating_add(1);
            }
            return;
        };
        let held = match reading.key.as_deref() {
            Some(k) => self.placed.get_mut(k),
            None => None,
        };
        if let Some(held) = held {
            let told = UsageSlot::of(held.counted.at, reading.usage, *cost);
            if told != held.counted {
                if let Some(slot) = self.models[held.model].slots.get_mut(&told.at) {
                    slot.take(&held.counted);
                    slot.add(&told);
                }
                held.counted = told;
            }
            return;
        }
        if reading.usage == Usage::default() {
            // Nothing was used (an answer that was stopped before it began).
            return;
        }
        let Some(at) = at else {
            self.unplaced = self.unplaced.saturating_add(1);
            return;
        };
        let counted = UsageSlot::of(usage_slot(at), reading.usage, *cost);
        let model = self.model_of(v);
        self.models[model]
            .slots
            .entry(counted.at)
            .or_insert(UsageSlot {
                at: counted.at,
                ..UsageSlot::default()
            })
            .add(&counted);
        if let Some(k) = &reading.key {
            if self.placed.len() < super::stats::LEDGER_KEY_CAP {
                self.placed.insert(k.clone(), Placed { model, counted });
            }
        }
    }

    /// The row of the model and provider `v` names, made when it is new.
    fn model_of(&mut self, v: &Value) -> usize {
        let msg = v.get("message");
        let model = msg
            .and_then(|m| m.get("model"))
            .and_then(Value::as_str)
            .and_then(status_text);
        let provider = msg
            .and_then(|m| m.get("harness_usage"))
            .and_then(|h| h.get("provider"))
            .and_then(Value::as_str)
            .and_then(status_provider);
        let known = self
            .models
            .iter()
            .position(|m| m.model == model && m.provider == provider);
        known.unwrap_or_else(|| {
            self.models.push(ModelSlots {
                model,
                provider,
                slots: BTreeMap::new(),
            });
            self.models.len() - 1
        })
    }

    pub(crate) fn finish(self) -> SessionUsage {
        let newest = self
            .models
            .iter()
            .filter_map(|m| m.slots.keys().next_back())
            .max()
            .copied();
        let oldest = newest.map_or(i64::MIN, |at| at.saturating_sub(USAGE_KEEP_SECS));
        let models = self
            .models
            .into_iter()
            .map(|m| ModelUsage {
                model: m.model,
                provider: m.provider,
                slots: m.slots.into_values().filter(|s| s.at >= oldest).collect(),
            })
            .filter(|m| !m.slots.is_empty())
            .collect();
        SessionUsage {
            models,
            unplaced: self.unplaced,
            includes: Vec::new(),
            workflows: None,
        }
    }
}

/// The usage in a transcript, without the rest of the activity parse: for a
/// transcript whose activity is not wanted. `includes` names the transcript's
/// own session when a harness adapter wrote it (see
/// [`SessionUsage::includes`]); Claude Code writes a subagent under its
/// parent's id, which names no other session.
fn usage_of_lines<'a>(lines: impl Iterator<Item = &'a str>) -> SessionUsage {
    let mut clock = UsageClock::default();
    let mut own_id: Option<String> = None;
    for line in lines {
        let header = own_id.is_none() && line.contains("\"adapter-meta\"");
        if !header && !line.contains("\"assistant\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if header && v.get("type").and_then(Value::as_str) == Some("adapter-meta") {
            own_id = v
                .get("sessionId")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| is_plain_token_pub(s));
        }
        let role = v.get("message").and_then(|m| m.get("role"));
        if role.and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let at = v
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(crate::timeparse::parse_iso_utc);
        let read = usage_reading(&v).map(|r| (r, reported_cost(&v)));
        clock.record(&v, read.as_ref(), at);
    }
    let mut usage = clock.finish();
    usage.includes.extend(own_id);
    usage
}

/// `own`, the main transcript's usage, with that of the subagents the capture
/// `html` carries. `block` is its subagent block.
pub fn with_subagents(
    mut own: SessionUsage,
    html: &str,
    block: Option<&SubagentsBlock>,
) -> SessionUsage {
    let Some(block) = block else {
        return own;
    };
    let mut in_text: HashSet<&str> = HashSet::new();
    for agent in &block.agents {
        match &agent.usage {
            Some(u) => own.absorb(u.clone()),
            None if agent.tokens > 0 => {
                in_text.insert(&agent.agent_id);
            }
            None => {}
        }
    }
    if !in_text.is_empty() {
        for (id, escaped) in super::sidecar_text_entries(html) {
            // Taken out, so a second text under one id counts nothing.
            if in_text.remove(id.as_str()) {
                own.absorb(usage_of_lines(super::html_unescape(escaped).lines()));
            }
        }
    }
    own
}

/// The usage of a capture that is already on disk, equal to what the capture
/// hook stores for the same bytes. `None` when `html` holds no transcript.
pub fn usage_of_capture(html: &str) -> Option<SessionUsage> {
    let jsonl = super::recover_jsonl_from_capture(html)?;
    let mut own = usage_of_lines(jsonl.lines());
    // Its own session, not another one.
    own.includes.clear();
    let block = super::extract_subagents_block(html);
    let own = with_subagents(own, html, block.as_ref());
    let workflows = super::workflow_agents::extract_workflows_block(html);
    Some(super::workflow_agents::with_workflows(
        own,
        workflows.as_ref(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::{
        parse_session_activity, parse_subagent_jsonl, render_sidecar_text_block,
        render_subagents_block, SubagentDigest,
    };

    const SLOT: i64 = 1_767_225_600; // 2026-01-01T00:00:00Z

    fn iso(at: i64) -> String {
        chrono::DateTime::from_timestamp(at, 0)
            .unwrap()
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string()
    }

    /// A Claude Code answer; `id` empty = no message id.
    fn answer(id: &str, at: i64, output: u64) -> String {
        serde_json::json!({
            "sessionId": "s-1", "type": "assistant", "timestamp": iso(at),
            "message": {
                "id": id, "role": "assistant", "model": "m-1",
                "content": [{"type": "text", "text": "x"}],
                "usage": {"input_tokens": 10, "output_tokens": output,
                          "cache_read_input_tokens": 100, "cache_creation_input_tokens": 5},
            },
        })
        .to_string()
            + "\n"
    }

    /// An omp answer of the session `sid`, as the capture script writes it.
    fn omp_answer(sid: &str, response: &str, at: i64, provider: Option<&str>) -> String {
        let mut v = serde_json::json!({
            "sessionId": sid, "type": "assistant", "timestamp": iso(at),
            "message": {
                "role": "assistant", "model": "m-2", "content": [],
                "usage": {"input_tokens": 999, "output_tokens": 7},
                "harness_usage": {"schema": "omp-usage/1", "response_id": response, "input": 3,
                                  "output": 7, "cache_read": 40, "cache_write": 2,
                                  "cost": {"total": 0.25}},
            },
        });
        if let Some(p) = provider {
            v["message"]["harness_usage"]["provider"] = p.into();
        }
        v.to_string() + "\n"
    }

    fn omp_header(sid: &str) -> String {
        format!(r#"{{"sessionId":"{sid}","type":"adapter-meta","harness":"omp"}}"#) + "\n"
    }

    /// `(step, output tokens)` of every model row.
    fn outputs(u: &SessionUsage) -> Vec<(i64, u64)> {
        let slots = u.models.iter().flat_map(|m| &m.slots);
        slots.map(|s| (s.at - SLOT, s.output)).collect()
    }

    fn escaped(jsonl: &str) -> String {
        jsonl
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }

    fn capture(jsonl: &str, tail: &str) -> String {
        format!(
            "<html><body>\n<pre>{}</pre>\n{tail}\n</body></html>",
            escaped(jsonl)
        )
    }

    #[test]
    fn a_long_session_is_cut_by_the_time_of_its_messages() {
        let jsonl = [
            answer("a", SLOT + 1, 1),
            answer("b", SLOT + USAGE_SLOT_SECS - 1, 2),
            answer("c", SLOT + USAGE_SLOT_SECS, 4),
            answer("d", SLOT + 5 * 3600, 8),
        ]
        .concat();
        let act = parse_session_activity(&jsonl);
        assert_eq!(outputs(&act.usage), [(0, 3), (600, 4), (18_000, 8)]);
        let first = act.usage.models[0].slots[0];
        assert_eq!(
            (first.input, first.cache_read, first.cache_write),
            (20, 200, 10)
        );
        assert_eq!(first.cost_micros, None, "Claude reports no cost per answer");
        assert_eq!(act.usage.models[0].model.as_deref(), Some("m-1"));
        assert_eq!(act.usage.models[0].provider, None);
    }

    #[test]
    fn a_message_told_twice_counts_once_where_it_was_first_told() {
        let jsonl = [
            answer("a", SLOT + 599, 5),
            answer("a", SLOT + 601, 5),
            answer("a", SLOT + 602, 9),
            answer("b", SLOT + 601, 1),
        ]
        .concat();
        let act = parse_session_activity(&jsonl);
        assert_eq!(outputs(&act.usage), [(0, 9), (600, 1)]);
        let all: u64 = act.usage.models[0]
            .slots
            .iter()
            .map(|s| s.input + s.output)
            .sum();
        assert_eq!(all, act.token_total, "the same messages as the total");
    }

    #[test]
    fn an_answer_without_usage_or_time_is_told_apart_and_not_guessed() {
        let bare = r#"{"type":"assistant","timestamp":"2026-01-01T00:00:00Z","message":{"role":"assistant","model":"m","content":[]}}"#;
        let made_up = bare.replace(r#""model":"m""#, r#""model":"<synthetic>""#);
        let untimed = answer("a", SLOT, 5).replace("timestamp", "ts");
        let jsonl = [bare, "\n", made_up.as_str(), "\n", untimed.as_str()].concat();
        let act = parse_session_activity(&jsonl);
        assert!(act.usage.models.is_empty());
        assert_eq!(act.usage.unplaced, 2);
        assert_eq!(act.token_total, 15, "the total still knows it");
    }

    #[test]
    fn provider_and_cost_are_the_harness_own_or_absent() {
        let jsonl = [
            omp_header("o-1"),
            omp_answer("o-1", "r1", SLOT, Some("openai-codex")),
            omp_answer("o-1", "r2", SLOT, None),
            omp_answer("o-1", "r3", SLOT, Some("two words")),
        ]
        .concat();
        let u = parse_session_activity(&jsonl).usage;
        let rows: Vec<_> = u
            .models
            .iter()
            .map(|m| {
                (
                    m.provider.as_deref(),
                    m.slots[0].input,
                    m.slots[0].cost_micros,
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                (Some("openai-codex"), 3, Some(250_000)),
                (None, 6, Some(500_000)),
            ]
        );
    }

    #[test]
    fn steps_older_than_anyone_asks_for_are_left_out() {
        let end = SLOT + 30 * 86_400;
        let jsonl = [answer("a", SLOT, 1), answer("b", end, 2)].concat();
        let u = parse_session_activity(&jsonl).usage;
        assert_eq!(outputs(&u), [(end - SLOT, 2)]);
    }

    #[test]
    fn the_column_round_trips_and_another_version_reads_as_not_counted() {
        let jsonl = [omp_header("o"), omp_answer("o", "r", SLOT, Some("p"))].concat();
        let u = parse_session_activity(&jsonl).usage;
        let text = u.to_column().unwrap();
        assert_eq!(
            text,
            r#"[1,{"models":[{"model":"m-2","provider":"p","slots":[[1767225600,3,7,40,2,250000]]}],"unplaced":0}]"#
        );
        assert_eq!(SessionUsage::from_column(&text), Some(u));
        let newer = text.replacen("[1,", "[2,", 1);
        for bad in ["", "{}", "[1]", newer.as_str()] {
            assert_eq!(SessionUsage::from_column(bad), None, "{bad}");
        }
    }

    #[test]
    fn subagents_count_once_and_an_omp_child_is_named() {
        let main = [omp_header("o-1"), omp_answer("o-1", "r1", SLOT, Some("p"))].concat();
        let child = [
            omp_header("child-1"),
            omp_answer("child-1", "r2", SLOT + 60, Some("p")),
            omp_answer("child-1", "r3", SLOT + 1200, Some("p")),
        ]
        .concat();
        let digest = parse_subagent_jsonl(&child, "Scout");
        let texts = render_sidecar_text_block(&[("Scout".to_string(), child.clone())]).unwrap();
        // The block has the steps: the text beside it is not counted again.
        let tail = format!(
            "{}{texts}",
            render_subagents_block(std::slice::from_ref(&digest))
        );
        let now = usage_of_capture(&capture(&main, &tail)).unwrap();
        assert_eq!(outputs(&now), [(0, 14), (1200, 7)]);
        assert_eq!(now.includes, ["child-1"], "and never the session itself");
        // A capture from before the block carried them: the same, from the text.
        let old = SubagentDigest {
            usage: None,
            ..digest
        };
        let tail = format!("{}{texts}", render_subagents_block(&[old]));
        assert_eq!(usage_of_capture(&capture(&main, &tail)), Some(now));
    }

    #[test]
    fn a_claude_subagent_shares_its_parents_id_and_names_no_session() {
        let child = answer("c", SLOT, 3).replacen('{', r#"{"agentId":"a1","#, 1);
        let digest = parse_subagent_jsonl(&child, "a1");
        let main = answer("m", SLOT, 4);
        let html = capture(&main, &render_subagents_block(&[digest]));
        let u = usage_of_capture(&html).unwrap();
        assert_eq!(outputs(&u), [(0, 7)]);
        assert!(u.includes.is_empty());
    }

    // invariant:11 the usage by time is surfaced, never scored
    #[test]
    fn no_ranking_module_reads_usage_by_time() {
        const RANKERS: &[(&str, &str)] = &[
            ("memory.rs", include_str!("../memory.rs")),
            ("fusion.rs", include_str!("../fusion.rs")),
            ("resurface.rs", include_str!("../resurface.rs")),
            ("triage.rs", include_str!("../triage.rs")),
            ("query.rs", include_str!("../query.rs")),
            ("sessions/projects.rs", include_str!("projects.rs")),
            ("sessions/work.rs", include_str!("work.rs")),
        ];
        for (name, src) in RANKERS {
            for needle in [
                "usage_time",
                "usage_json",
                "SessionUsage",
                "UsageSlot",
                "sessions_usage",
                "workflow_agents",
                "WorkflowsBlock",
            ] {
                assert!(
                    !src.contains(needle),
                    "{name} names `{needle}` -- who used the plan is SURFACED, NEVER SCORED \
                     (invariant #11)"
                );
            }
        }
    }
}
