//! Every file here is written by hand in the shape Claude Code uses.

use super::*;
use std::path::PathBuf;

const SINCE: i64 = 1_760_000_000;

struct Session {
    _tmp: tempfile::TempDir,
    dir: PathBuf,
}

impl Session {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("ses-1");
        std::fs::create_dir_all(&dir).unwrap();
        Session { _tmp: tmp, dir }
    }

    fn write(&self, rel: &str, text: &str) -> PathBuf {
        let path = self.dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    fn agent(&self, run: &str, id: &str, lines: &[String]) -> PathBuf {
        self.write(
            &format!("subagents/workflows/{run}/agent-{id}.jsonl"),
            &lines.concat(),
        )
    }

    fn meta(&self, run: &str, id: &str, label: &str) {
        let meta = serde_json::json!({
            "agentType": "workflow-subagent", "description": label,
            "workflowPhase": "Build", "model": "opus",
        });
        self.write(
            &format!("subagents/workflows/{run}/agent-{id}.meta.json"),
            &meta.to_string(),
        );
    }

    fn journal(&self, run: &str, lines: &[(&str, &str, &str)]) {
        let text: String = lines
            .iter()
            .map(|(kind, key, agent)| {
                format!("{{\"type\":\"{kind}\",\"key\":\"{key}\",\"agentId\":\"{agent}\"}}\n")
            })
            .collect();
        self.write(&format!("subagents/workflows/{run}/journal.jsonl"), &text);
    }

    fn count(&self, cache: &mut FactsCache) -> Collected {
        self.count_with(cache, &[], ReadBudget::default())
    }

    fn count_with(&self, cache: &mut FactsCache, direct: &[&str], budget: ReadBudget) -> Collected {
        let direct = direct.iter().map(|d| d.to_string()).collect();
        collect(&self.dir, cache, &direct, SINCE, budget)
    }

    fn block(&self) -> WorkflowsBlock {
        self.count(&mut FactsCache::default()).block.unwrap()
    }
}

/// One answer: `input` + `output` tokens and one tool call.
fn answer(agent: &str, msg: &str, minute: u32, input: u64, output: u64) -> String {
    let v = serde_json::json!({
        "sessionId": "ses-1", "agentId": agent, "isSidechain": true, "type": "assistant",
        "timestamp": format!("2026-01-01T00:{minute:02}:00.000Z"),
        "message": {
            "id": msg, "role": "assistant", "model": "model-a",
            "content": [{"type": "tool_use", "id": msg, "name": "Read", "input": {"file_path": "/p/a.rs"}}],
            "usage": {"input_tokens": input, "output_tokens": output},
        },
    });
    format!("{v}\n")
}

fn api_error(agent: &str) -> String {
    let v = serde_json::json!({
        "sessionId": "ses-1", "agentId": agent, "type": "assistant", "isApiErrorMessage": true,
        "timestamp": "2026-01-01T00:59:00.000Z",
        "message": {"id": "err", "role": "assistant", "model": "<synthetic>",
            "content": [{"type": "text", "text": "API Error"}],
            "usage": {"input_tokens": 0, "output_tokens": 0}},
    });
    format!("{v}\n")
}

/// All input and output tokens that `usage` places in time.
fn placed(usage: &SessionUsage) -> u64 {
    let slots = usage.models.iter().flat_map(|m| &m.slots);
    slots.map(|s| s.input + s.output).sum()
}

fn states(block: &WorkflowsBlock) -> BTreeMap<String, WorkflowAgentState> {
    let agents = block.runs.iter().flat_map(|r| &r.agents);
    agents.map(|a| (a.agent_id.clone(), a.state)).collect()
}

#[test]
fn an_agent_is_told_by_its_label_its_tokens_and_its_end() {
    let s = Session::new();
    s.agent(
        "wf_1",
        "a1",
        &[answer("a1", "m1", 1, 10, 5), answer("a1", "m2", 2, 20, 5)],
    );
    s.meta("wf_1", "a1", "build the thing");
    s.journal("wf_1", &[("started", "k1", "a1"), ("result", "k1", "a1")]);
    s.write(
        "workflows/wf_1.json",
        r#"{"runId":"wf_1","workflowName":"two-steps","status":"completed","startTime":1767225600000,"workflowProgress":[]}"#,
    );
    let block = s.block();
    assert_eq!(block.since_unix, SINCE);
    assert_eq!(block.waiting, 0);
    let run = &block.runs[0];
    assert_eq!(run.run_id, "wf_1");
    assert_eq!(run.name.as_deref(), Some("two-steps"));
    assert_eq!(run.status.as_deref(), Some("completed"));
    assert_eq!(run.started_unix, Some(1_767_225_600));
    assert_eq!(
        run.agents,
        vec![WorkflowAgent {
            agent_id: "a1".into(),
            label: Some("build the thing".into()),
            phase: Some("Build".into()),
            model: Some("model-a".into()),
            state: WorkflowAgentState::Finished,
            tokens: 40,
            tool_calls: 2,
            errors: 0,
        }]
    );
    assert_eq!(placed(&block.usage), 40, "the same tokens, by their time");
}

#[test]
fn a_second_try_is_one_agent_and_the_tokens_of_both() {
    let s = Session::new();
    s.agent(
        "wf_1",
        "a1",
        &[answer("a1", "m1", 1, 10, 0), api_error("a1")],
    );
    s.agent("wf_1", "a2", &[answer("a2", "m2", 2, 20, 0)]);
    s.journal(
        "wf_1",
        &[
            ("started", "k1", "a1"),
            ("started", "k1", "a2"),
            ("result", "k1", "a2"),
        ],
    );
    let block = s.block();
    assert_eq!(block.totals.agents, 1);
    assert_eq!(block.totals.tokens, 30);
    assert_eq!(states(&block)["a1"], WorkflowAgentState::Retried);
    assert_eq!(states(&block)["a2"], WorkflowAgentState::Finished);
    assert_eq!(block.runs[0].agents.len(), 2, "both are listed");
}

#[test]
fn an_end_is_told_only_when_a_file_says_so() {
    let s = Session::new();
    for (i, id) in ["a1", "a2", "a3", "a6"].iter().enumerate() {
        s.agent("wf_1", id, &[answer(id, id, i as u32, 1, 1)]);
    }
    s.agent(
        "wf_1",
        "a4",
        &[answer("a4", "m4", 4, 1, 1), api_error("a4")],
    );
    // An error it got over is not how it ended.
    s.agent(
        "wf_1",
        "a5",
        &[api_error("a5"), answer("a5", "m5", 5, 1, 1)],
    );
    s.journal(
        "wf_1",
        &[
            ("started", "k1", "a1"),
            ("result", "k1", "a1"),
            ("started", "k6", "a6"),
            ("failed", "k6", "a6"),
        ],
    );
    let of = states(&s.block());
    assert_eq!(of["a1"], WorkflowAgentState::Finished);
    assert_eq!(of["a2"], WorkflowAgentState::Open);
    assert_eq!(of["a4"], WorkflowAgentState::Failed);
    assert_eq!(of["a5"], WorkflowAgentState::Open);
    assert_eq!(of["a6"], WorkflowAgentState::Failed);

    s.write(
        "workflows/wf_1.json",
        r#"{"status":"killed","workflowProgress":[{"type":"workflow_agent","agentId":"a3","state":"error"}]}"#,
    );
    let of = states(&s.block());
    assert_eq!(of["a1"], WorkflowAgentState::Finished);
    assert_eq!(of["a2"], WorkflowAgentState::Stopped);
    assert_eq!(of["a3"], WorkflowAgentState::Failed);
}

/// The proof of "never parsed again": a second count opens no file, and gives
/// the same bytes, also through the text the cache is kept as.
#[test]
fn an_unchanged_file_is_not_opened_again() {
    let s = Session::new();
    s.agent("wf_1", "a1", &[answer("a1", "m1", 1, 10, 5)]);
    let grows = s.agent("wf_2", "a2", &[answer("a2", "m2", 2, 10, 5)]);
    let mut cache = FactsCache::default();
    let first = s.count(&mut cache);
    assert_eq!(first.files_read, 2);
    let first = render_workflows_block(first.block.as_ref());

    let mut cache = FactsCache::parse(cache.to_text().as_deref());
    let again = s.count(&mut cache);
    assert_eq!(again.files_read, 0);
    assert_eq!(render_workflows_block(again.block.as_ref()), first);

    let longer = [answer("a2", "m2", 2, 10, 5), answer("a2", "m3", 3, 100, 0)];
    std::fs::write(&grows, longer.concat()).unwrap();
    let grown = s.count(&mut cache);
    assert_eq!(grown.files_read, 1, "only the one that grew");
    let grown = grown.block.unwrap();
    assert_eq!(grown.totals.tokens, 130, "read anew, not added");
    assert_eq!(placed(&grown.usage), 130);
}

#[test]
fn what_the_budget_leaves_waits_and_is_counted_later() {
    let s = Session::new();
    for i in 1..=3 {
        let id = format!("a{i}");
        s.agent("wf_1", &id, &[answer(&id, &id, i, 10, 0)]);
    }
    let none = ReadBudget {
        bytes: 0,
        time: Duration::ZERO,
    };
    let mut cache = FactsCache::default();
    for (waiting, tokens) in [(2, 10), (1, 20), (0, 30), (0, 30)] {
        let block = s.count_with(&mut cache, &[], none).block.unwrap();
        assert_eq!((block.waiting, block.totals.tokens), (waiting, tokens));
    }
}

#[test]
fn an_agent_counts_once_wherever_its_file_lies() {
    let s = Session::new();
    s.agent("wf_1", "a1", &[answer("a1", "m1", 1, 10, 0)]);
    s.agent("wf_2", "a1", &[answer("a1", "m1", 1, 10, 0)]);
    s.agent("wf_2", "a2", &[answer("a2", "m2", 2, 5, 0)]);
    let block = s.block();
    assert_eq!((block.totals.agents, block.totals.tokens), (2, 15));

    let direct = s
        .count_with(&mut FactsCache::default(), &["a1"], ReadBudget::default())
        .block
        .unwrap();
    assert_eq!((direct.totals.agents, direct.totals.tokens), (1, 5));
}

#[test]
fn a_link_is_not_followed() {
    let s = Session::new();
    let elsewhere = s.write("elsewhere.jsonl", &answer("a1", "m1", 1, 10, 0));
    let run = s.dir.join("subagents/workflows/wf_1");
    std::fs::create_dir_all(&run).unwrap();
    std::os::unix::fs::symlink(elsewhere, run.join("agent-a1.jsonl")).unwrap();
    assert!(s.count(&mut FactsCache::default()).block.is_none());
}

#[test]
fn without_agents_there_is_no_block() {
    let s = Session::new();
    assert!(s.count(&mut FactsCache::default()).block.is_none());
    s.journal("wf_1", &[("launched", "k1", "x")]);
    assert!(s.count(&mut FactsCache::default()).block.is_none());
    assert_eq!(render_workflows_block(None), "");
    assert_eq!(extract_workflows_block("<body><pre>{}</pre></body>"), None);
    let own = SessionUsage::default();
    assert_eq!(with_workflows(own.clone(), None), own);
}

#[test]
fn a_half_written_line_and_odd_files_cost_nothing_else() {
    let s = Session::new();
    let path = s.agent("wf_1", "a1", &[answer("a1", "m1", 1, 10, 0)]);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes.extend_from_slice(b"{\"type\":\"assistant\",\"message\":{\"content\":\"\xc3");
    std::fs::write(&path, bytes).unwrap();
    s.write("subagents/workflows/wf_1/agent-a1.meta.json", "not json");
    s.write("subagents/workflows/wf_1/journal.jsonl", "nor this\n[1]\n");
    s.write("workflows/wf_1.json", "[]");
    let block = s.block();
    assert_eq!(block.totals.tokens, 10);
    assert_eq!(block.runs[0].agents[0].label, None);
}

#[test]
fn a_label_is_scrubbed_and_cannot_end_the_block() {
    let s = Session::new();
    let secret = format!("ghp_{}", "a1B2".repeat(9));
    s.agent("wf_1", "a1", &[answer("a1", "m1", 1, 10, 0)]);
    s.meta("wf_1", "a1", &format!("use {secret}"));
    s.agent("wf_1", "a2", &[answer("a2", "m2", 2, 10, 0)]);
    s.meta("wf_1", "a2", "</script><b>\nx");
    let block = s.block();
    let html = render_workflows_block(Some(&block));
    assert!(!html.contains(&secret));
    assert_eq!(html.matches("</script>").count(), 1);
    assert_eq!(extract_workflows_block(&html), Some(block.clone()));
    assert_eq!(
        block.runs[0].agents[1].label.as_deref(),
        Some("</script><b> x")
    );
}

#[test]
fn a_run_without_room_keeps_its_sums() {
    let s = Session::new();
    s.agent("wf_old", "a1", &[answer("a1", "m1", 1, 10, 0)]);
    s.agent("wf_new", "a2", &[answer("a2", "m2", 9, 20, 0)]);
    let mut runs = s.block().runs;
    assert_eq!(runs[0].run_id, "wf_new", "the latest first");
    let one = serde_json::to_string(&runs[0]).unwrap().len();
    cap_runs(&mut runs, one);
    assert_eq!((runs[0].agents.len(), runs[0].not_listed), (1, 0));
    assert_eq!((runs[1].agents.len(), runs[1].not_listed), (0, 1));
    assert_eq!(runs[1].totals.tokens, 10);
}

/// A capture's figures by time: its own, and those of its workflow agents once.
#[test]
fn a_capture_counts_them_in_its_usage() {
    let s = Session::new();
    s.agent("wf_1", "a1", &[answer("a1", "m1", 1, 10, 5)]);
    let block = render_workflows_block(Some(&s.block()));
    let own = answer("main", "m0", 1, 1, 1);
    let html = |tail: &str| {
        format!(
            "<html><head><meta name=\"kb-category\" content=\"memory-session\"></head>\
             <body><pre>{own}</pre>\n{tail}</body></html>"
        )
    };
    let without = crate::sessions::usage_time::usage_of_capture(&html("")).unwrap();
    let with = crate::sessions::usage_time::usage_of_capture(&html(&block)).unwrap();
    assert_eq!(placed(&without), 2);
    assert_eq!(without.workflows, None);
    assert_eq!(placed(&with), 17);
    assert_eq!(
        with.workflows,
        Some(WorkflowsCounted {
            since: SINCE,
            waiting: 0
        })
    );
    let column = with.to_column().unwrap();
    assert_eq!(SessionUsage::from_column(&column), Some(with));
}
