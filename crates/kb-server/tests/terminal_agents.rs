//! `GET /api/terms/{id}/agents` and `GET /api/terms/{id}/agents/{agent}/tail`
//! (AGENTS), and its sisters `/about`, `/asked` and `/steps` (AGENTDATA), over
//! the REAL router, with a FAKE unix runner that lists and reads
//! synthetic files on disk with the runner's real code. So the whole way is
//! exercised: binding, listing, bounded reads, scrub, states, wire.
//!
//! The rules of the states are tested in `agents_facts`, the paths in the
//! runner's `agents`, the gate matrix in `terms_gate.rs` too. Every file here is
//! made by hand: no real transcript text appears anywhere.

mod common;

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::time::Duration;

use common::fake_runner::{spawn_fake, Fake, Mode, DEFAULT_CWD as CWD, PANE_PID, TERM_ID};
use kb_core::config::{
    DaemonSection, DefaultsSection, GuestSection, KbConfig, KbSection, TerminalSection, UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::reader_tokens;
use kb_core::types::KbName;
use serde_json::{json, Value};

const SID: &str = "0a1b2c3d-0000-4000-8000-000000000000";
const OTHER_SID: &str = "ffffffff-0000-4000-8000-000000000000";
const RUN: &str = "wf_00000001-aaa";
const FIXTURE_TOKEN: &str = "test-token-fixture-deadbeef";
const SECRET: &str = "sk-SyntheticAgentsRouteSecretAAAAAA";

async fn boot(
    socket: &std::path::Path,
    guest: GuestSection,
) -> (tempfile::TempDir, std::net::SocketAddr) {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("seed.md"), "# seed\n\none doc\n").unwrap();
    let corpus: KbSection = serde_json::from_value(json!({ "path": source })).unwrap();
    let daemon_name = format!("test-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let cfg = KbConfig {
        daemon: DaemonSection {
            name: Some(daemon_name.clone()),
        },
        ui: UiSection::default(),
        kb: BTreeMap::from([(KbName::new("smoke").unwrap(), corpus)]),
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        terminal: TerminalSection {
            enabled: Some(true),
            runner_socket: Some(socket.to_path_buf()),
            ..Default::default()
        },
        guest,
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    std::fs::create_dir_all(&paths.config).unwrap();
    std::fs::write(paths.token_file(), FIXTURE_TOKEN).unwrap();
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    (tmp, addr)
}

/// Bind `SID` to the terminal with a beat that carries the pane's pid.
async fn bind(addr: std::net::SocketAddr, harness: &str) {
    let client = reqwest::Client::new();
    let list = client
        .get(format!("http://{addr}/api/terms"))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(list.status().as_u16(), 200);
    let beat = json!({
        "v": 1, "session_id": SID, "harness": harness, "event": "start",
        "at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "cwd": CWD, "pid": PANE_PID, "detail": {}, "term": TERM_ID,
    });
    let resp = client
        .post(format!("http://{addr}/api/sessions/beat"))
        .header("Origin", "http://localhost:4000")
        .json(&beat)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
}

async fn stack(harness: &str) -> (Fake, tempfile::TempDir, std::net::SocketAddr) {
    let fake = spawn_fake();
    let (tmp, addr) = boot(&fake.socket, GuestSection::default()).await;
    bind(addr, harness).await;
    (fake, tmp, addr)
}

fn request(addr: std::net::SocketAddr, path: &str) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .get(format!("http://{addr}/api/terms/{TERM_ID}/{path}"))
        .header("x-kb-intent", "terminal")
}

async fn get(addr: std::net::SocketAddr, path: &str) -> Value {
    let resp = request(addr, path).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 200, "{path}");
    let cache = resp.headers().get("cache-control").unwrap();
    assert_eq!(cache.to_str().unwrap(), "no-store");
    resp.json().await.unwrap()
}

async fn status(addr: std::net::SocketAddr, path: &str) -> u16 {
    let resp = request(addr, path).send().await.unwrap();
    resp.status().as_u16()
}

async fn past_the_listing_interval() {
    tokio::time::sleep(Duration::from_millis(2150)).await;
}

/// The `side` of each `fs_tail` the runner was asked for.
fn sides(fake: &Fake) -> Vec<Value> {
    let reads = fake.tail_requests();
    reads.into_iter().map(|r| r["side"].clone()).collect()
}

fn listings(fake: &Fake) -> usize {
    let reqs = fake.reqs.lock().unwrap();
    reqs.iter().filter(|r| r["op"] == "fs_agents").count()
}

// ---- synthetic files ---------------------------------------------------------

fn uu(n: u32) -> String {
    format!("{n:08x}-0000-4000-8000-000000000000")
}

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn asks(n: u32, text: &str) -> String {
    let r = json!({"type": "user", "uuid": uu(n), "timestamp": now_iso(), "isSidechain": true,
        "message": {"role": "user", "content": text}});
    format!("{r}\n")
}

fn answers(n: u32, text: &str) -> String {
    let r = json!({"type": "assistant", "uuid": uu(n), "timestamp": now_iso(), "isSidechain": true,
        "message": {"id": format!("m{n}"), "role": "assistant", "model": "claude-example-1",
            "usage": {"output_tokens": 5}, "content": [{"type": "text", "text": text}]}});
    format!("{r}\n")
}

fn runs(n: u32, command: &str) -> String {
    let r = json!({"type": "assistant", "uuid": uu(n), "timestamp": now_iso(), "isSidechain": true,
        "message": {"id": format!("m{n}"), "role": "assistant", "model": "claude-example-1",
            "usage": {"output_tokens": 5}, "content": [
                {"type": "tool_use", "id": format!("t{n}"), "name": "Bash",
                 "input": {"command": command}}]}});
    format!("{r}\n")
}

/// Write `rel` in the folder beside the session's transcript.
fn put(fake: &Fake, sid: &str, rel: &str, body: &str) {
    let transcript = fake.transcript_of(CWD, sid);
    if !transcript.exists() {
        std::fs::write(&transcript, "{\"type\":\"summary\"}\n").unwrap();
    }
    let path = transcript.with_extension("").join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

fn in_run(name: &str) -> String {
    format!("subagents/workflows/{RUN}/{name}")
}

/// A run in progress: `a1` works, `a2` has its result.
fn put_open_run(fake: &Fake) {
    let started = |key: &str, id: &str| json!({"type": "started", "key": key, "agentId": id, "label": id, "phase": "Check"});
    let journal = [
        started("k1", "a1"),
        started("k2", "a2"),
        json!({"type": "result", "key": "k2", "agentId": "a2",
            "result": {"text": "Nothing is wrong. private words"}}),
    ];
    let journal: String = journal.iter().map(|r| format!("{r}\n")).collect();
    put(fake, SID, &in_run("journal.jsonl"), &journal);
    let script = format!("workflows/scripts/review-wave-{RUN}.js");
    put(fake, SID, &script, "private words");
    let meta = json!({"agentType": "workflow-subagent", "description": format!("judge {SECRET}")});
    put(fake, SID, &in_run("agent-a1.meta.json"), &meta.to_string());
    let command = format!("curl -H 'x: {SECRET}' https://example.com\nprivate words");
    let a1 = format!("{}{}", asks(1, "private words"), runs(2, &command));
    put(fake, SID, &in_run("agent-a1.jsonl"), &a1);
    let a2 = format!("{}{}", asks(3, "private words"), answers(4, "done"));
    put(fake, SID, &in_run("agent-a2.jsonl"), &a2);
}

// ---- the list ----------------------------------------------------------------

#[tokio::test]
async fn a_run_in_progress_says_who_works_and_at_what() {
    let (fake, _tmp, addr) = stack("claude").await;
    put_open_run(&fake);
    put(
        &fake,
        SID,
        "subagents/agent-d1.jsonl",
        &asks(5, "private words"),
    );

    let v = get(addr, "agents").await;
    assert_eq!(v["schema"], "kb-agents/1");
    assert_eq!(v["available"], true, "{v}");
    assert_eq!(v["session_id"], SID);
    assert_eq!((&v["open"], &v["more"]), (&json!(2), &json!(0)));
    assert_eq!(v["partial"], false, "small files are read at once: {v}");
    let run = &v["runs"][0];
    assert_eq!(run["name"], "review-wave");
    assert_eq!(run["status"], "open");
    assert_eq!(run["counts"]["open"], 1);
    assert_eq!(run["counts"]["finished"], 1);
    let a1 = &run["agents"][0];
    assert_eq!(a1["id"], "a1");
    assert_eq!(a1["state"], "open");
    assert_eq!(a1["pending"]["name"], "Bash");
    assert_eq!(a1["output_tokens"], 5);
    assert_eq!(run["agents"][1]["state"], "finished");
    assert_eq!(run["agents"][1]["said"], "Nothing is wrong.");
    assert!(a1.get("said").is_none(), "it still works: {v}");
    assert_eq!(v["direct"][0]["id"], "d1");

    // Names and one sentence of a result are there; secrets, prompts and the
    // rest of the result are not.
    let text = v.to_string();
    assert!(
        text.contains("curl -H") && text.contains("judge "),
        "{text}"
    );
    assert!(!text.contains("SyntheticAgents"), "{text}");
    assert!(!text.contains("private"), "{text}");
}

#[tokio::test]
async fn polls_read_only_what_is_new_and_list_at_most_every_two_seconds() {
    let (fake, _tmp, addr) = stack("claude").await;
    put(&fake, SID, "subagents/agent-d1.jsonl", &asks(1, "q"));
    put(&fake, SID, "subagents/agent-d2.jsonl", &asks(2, "q"));
    let first = get(addr, "agents").await;
    let again = get(addr, "agents").await;
    assert_eq!(first, again);
    assert_eq!((listings(&fake), sides(&fake).len()), (1, 2));

    past_the_listing_interval().await;
    let more = format!("{}{}", asks(1, "q"), runs(3, "ls"));
    put(&fake, SID, "subagents/agent-d1.jsonl", &more);
    let v = get(addr, "agents").await;
    let d1 = v["direct"].as_array().unwrap().iter();
    let d1 = d1.clone().find(|a| a["id"] == "d1").unwrap();
    assert_eq!(d1["pending"]["target"], "ls");
    assert_eq!(d1["tools"], 1);
    assert_eq!(listings(&fake), 2);
    let reads = fake.tail_requests();
    assert_eq!(reads.len(), 3, "the unchanged file is not read again");
    assert_eq!(reads[2]["side"], json!({"kind": "agent", "id": "d1"}));
    let from = reads[2]["from"].as_u64().unwrap();
    assert_eq!(from as usize, asks(1, "q").len(), "from where it ended");
}

#[tokio::test]
async fn an_ended_run_is_read_from_its_own_file_and_its_journal_only() {
    let (fake, _tmp, addr) = stack("claude").await;
    put(&fake, SID, &in_run("agent-a1.jsonl"), &asks(1, "q"));
    let journal = [
        json!({"type": "started", "key": "k1", "agentId": "a1"}),
        json!({"type": "started", "key": "k2", "agentId": "a2"}),
        json!({"type": "result", "key": "k2", "agentId": "a2",
            "result": {"notes": "private words", "summary": "Two fields differ. private words"}}),
    ];
    let journal: String = journal.iter().map(|r| format!("{r}\n")).collect();
    put(&fake, SID, &in_run("journal.jsonl"), &journal);
    let end = json!({"runId": RUN, "taskId": "w1", "workflowName": "review-wave",
        "status": "completed", "workflowProgress": [
            {"type": "workflow_agent", "agentId": "a1", "label": "judge", "state": "error",
             "error": "You've hit your weekly limit. private words", "tokens": 9, "toolCalls": 2},
            {"type": "workflow_agent", "agentId": "a2", "label": "study", "state": "done",
             "resultPreview": "private words"},
            {"type": "workflow_agent", "agentId": "a3", "label": "late", "state": "progress"}]});
    // Over several lines, as one document may be.
    let end = serde_json::to_string_pretty(&end).unwrap();
    put(&fake, SID, &format!("workflows/{RUN}.json"), &end);
    let v = get(addr, "agents").await;
    let run = &v["runs"][0];
    assert_eq!(run["status"], "completed", "{v}");
    assert_eq!(run["task_id"], "w1");
    assert_eq!(run["counts"]["failed"], 1);
    assert_eq!(run["counts"]["limit"], 1);
    assert_eq!(run["agents"][0]["why"], "limit");
    assert_eq!(run["agents"][0]["context_tokens"], 9);
    let said = |id: &str| {
        let agents = run["agents"].as_array().unwrap();
        let agent = agents.iter().find(|a| a["id"] == id).unwrap();
        agent.get("said").cloned()
    };
    assert_eq!(said("a1"), Some(json!("You've hit your weekly limit.")));
    assert_eq!(said("a2"), Some(json!("Two fields differ.")));
    assert_eq!(said("a3"), None, "it neither finished nor failed");
    assert!(!v.to_string().contains("private"), "{v}");
    let both = ["journal", "run"].map(|kind| json!({"kind": kind, "run": RUN}));
    assert_eq!(sides(&fake), both, "never the file of an agent");
}

#[tokio::test]
async fn a_session_with_much_to_read_fills_in_over_the_polls() {
    let (fake, _tmp, addr) = stack("claude").await;
    // One poll reads at most 128 small files: each counts as 64 KiB of the
    // 8 MiB, so that many small reads are bounded too.
    for i in 0..140 {
        let name = format!("subagents/agent-d{i}.jsonl");
        put(&fake, SID, &name, &asks(i, "q"));
    }
    let known = |v: &Value| {
        let agents = v["direct"].as_array().unwrap();
        agents.iter().filter(|a| a.get("tools").is_some()).count()
    };
    let v = get(addr, "agents").await;
    assert_eq!(v["partial"], true);
    assert_eq!(v["open"], 140, "all are there, some without figures");
    assert_eq!(known(&v), 128);
    past_the_listing_interval().await;
    let v = get(addr, "agents").await;
    assert_eq!((known(&v), &v["partial"]), (140, &json!(false)));
}

#[tokio::test]
async fn an_omp_session_lists_its_agents_and_not_its_other_files() {
    let (fake, _tmp, addr) = stack("omp").await;
    let dir = fake.projects.join("-proj");
    let stem = format!("2026-01-02T03-04-05-006Z_{SID}");
    std::fs::create_dir_all(dir.join(&stem)).unwrap();
    std::fs::write(dir.join(format!("{stem}.jsonl")), "{\"type\":\"title\"}\n").unwrap();
    let records = [
        json!({"type": "title", "title": ""}),
        json!({"type": "session", "id": SID, "cwd": CWD, "timestamp": now_iso()}),
        json!({"type": "message", "id": "00000001", "parentId": null, "timestamp": now_iso(),
            "message": {"role": "user", "content": [{"type": "text", "text": "a question"}]}}),
    ];
    let body: String = records.iter().map(|r| format!("{r}\n")).collect();
    std::fs::write(dir.join(&stem).join("Explorer.One.jsonl"), body).unwrap();
    let change = "{\"type\":\"change\",\"path\":\"x\"}\n";
    std::fs::write(dir.join(&stem).join("changes.jsonl"), change).unwrap();

    // The turns asked for before any list: the start of the file tells that
    // one is an agent and the other is not.
    let v = get(addr, "agents/Explorer.One/tail").await;
    assert_eq!(v["available"], true, "{v}");
    assert_eq!(v["turns"][0]["items"][0]["text"], "a question");
    assert_eq!(status(addr, "agents/changes/tail").await, 404);

    let v = get(addr, "agents").await;
    let agents = v["direct"].as_array().unwrap();
    assert_eq!(agents.len(), 1, "{v}");
    assert_eq!(agents[0]["id"], "Explorer.One");
    assert_eq!(agents[0]["state"], "open");
}

// ---- why there is no list ------------------------------------------------------

#[tokio::test]
async fn what_can_be_expected_is_an_answer_with_a_reason() {
    let fake = spawn_fake();
    let (_tmp, addr) = boot(&fake.socket, GuestSection::default()).await;
    for path in ["agents", "agents/a1/tail"] {
        let v = get(addr, path).await;
        assert_eq!(
            (&v["available"], &v["reason"]),
            (&json!(false), &json!("unbound"))
        );
    }
    for path in ABOUT_A1 {
        let v = get(addr, path).await;
        assert_eq!(v["available"], false, "{path}");
        assert_eq!(v["reason"], "unbound", "{path}");
    }
    bind(addr, "codex").await;
    assert_eq!(get(addr, "agents").await["reason"], "unsupported-harness");
    assert!(listings(&fake) == 0 && sides(&fake).is_empty());

    for (mode, reason, tail_reason) in [
        (Mode::OldRunner, "runner-too-old", "tail-unavailable"),
        (Mode::NotFound, "not-found", "not-found"),
    ] {
        let (fake, _tmp, addr) = stack("claude").await;
        fake.set_mode(mode);
        let v = get(addr, "agents").await;
        assert_eq!(v["reason"], reason);
        assert_eq!(v["session_id"], SID);
        assert_eq!(get(addr, "agents/a1/tail").await["reason"], tail_reason);
        for path in ABOUT_A1 {
            assert_eq!(get(addr, path).await["reason"], reason, "{path}");
        }
        assert!(sides(&fake).is_empty(), "nothing is read then");
    }

    // A session without agents is an empty list.
    let (fake, _tmp, addr) = stack("claude").await;
    fake.write_of(CWD, SID, "{}\n");
    let v = get(addr, "agents").await;
    assert_eq!(v["available"], true);
    assert_eq!((&v["runs"], &v["direct"]), (&json!([]), &json!([])));
}

#[tokio::test]
async fn a_malformed_or_refused_request_never_dials_the_runner() {
    let (fake, _tmp, addr) = stack("claude").await;
    put_open_run(&fake);
    let before = fake.conns.load(Ordering::SeqCst);
    for path in [
        "agents?raw=1",
        "agents?run=../x",
        "agents?run=a.b",
        "agents?run=",
        "agents/a1/tail?after=t-0123456789ab",
        "agents/a1/tail?run=../x",
        "agents/..%2Fx/tail",
        "agents/.hidden/tail",
        "agents/a%5Cb/tail",
        "agents/a%0Ab/tail",
        "agents/a1/about?after=x",
        "agents/a1/about?run=../x",
        "agents/a1/about?kind=check",
        "agents/..%2Fx/about",
        "agents/a1/asked?rev=1-2-3",
        "agents/a%5Cb/asked",
        // The kind of the steps is required, and is one that there is.
        "agents/a1/steps",
        "agents/a1/steps?kind=",
        "agents/a1/steps?kind=everything",
        "agents/a1/steps?kind=check&rev=1-2-3",
        "agents/.hidden/steps?kind=check",
    ] {
        assert_eq!(status(addr, path).await, 400, "{path}");
    }
    for path in ["agents", "agents/a1/tail"].iter().chain(&ABOUT_A1) {
        let url = format!("http://{addr}/api/terms/{TERM_ID}/{path}");
        let client = reqwest::Client::new();
        let bare = client.get(&url).send().await.unwrap();
        assert_eq!(bare.status().as_u16(), 403, "loopback gets no bypass");
        let token = client
            .get(&url)
            .header("x-kb-intent", "terminal")
            .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"));
        assert_eq!(token.send().await.unwrap().status().as_u16(), 403);
    }
    assert_eq!(fake.conns.load(Ordering::SeqCst), before);
}

// ---- the turns of one agent ------------------------------------------------------

#[tokio::test]
async fn the_turns_of_an_agent_follow_it_by_cursor() {
    let (fake, _tmp, addr) = stack("claude").await;
    put_open_run(&fake);
    let path = format!("agents/a1/tail?run={RUN}");
    let v = get(addr, &path).await;
    assert_eq!(v["schema"], "kb-conv-tail/1");
    assert_eq!((&v["available"], &v["gap"]), (&json!(true), &json!(false)));
    assert_eq!(v["capture_newest_turn_id"], Value::Null);
    assert!(v.get("writing").is_none());
    let turns = v["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 2, "{v}");
    assert_eq!(turns[0]["sidechain"], true);
    let text = v.to_string();
    assert!(text.contains("curl -H") && !text.contains("SyntheticAgents"));

    // The same cursor again: nothing changed.
    let cursor = v["cursor"].as_str().unwrap();
    let next = format!("{path}&cursor={cursor}");
    assert_eq!(get(addr, &next).await["unchanged"], true);

    // The file grew: only the new turns.
    past_the_listing_interval().await;
    let transcript = fake.transcript_of(CWD, SID).with_extension("");
    let file = transcript.join(in_run("agent-a1.jsonl"));
    let mut body = std::fs::read_to_string(&file).unwrap();
    body.push_str(&asks(8, "another question"));
    std::fs::write(&file, body).unwrap();
    let v = get(addr, &next).await;
    assert_eq!(v["delta"], true, "{v}");
    assert!(v.to_string().contains("another question"));
    assert!(v["turns"].as_array().unwrap().len() < 3, "{v}");

    // Another file in its place: the whole answer again.
    past_the_listing_interval().await;
    let other = file.with_file_name("other.tmp");
    std::fs::write(&other, asks(9, "a new file")).unwrap();
    std::fs::rename(&other, &file).unwrap();
    let v = get(addr, &next).await;
    assert!(v.get("delta").is_none() && v.get("unchanged").is_none());
    assert_eq!(v["turns"].as_array().unwrap().len(), 1, "{v}");
}

// ---- one agent at a glance ---------------------------------------------------------

/// The three routes for one agent that the session started.
const ABOUT_A1: [&str; 3] = [
    "agents/a1/about",
    "agents/a1/asked",
    "agents/a1/steps?kind=check",
];

fn returns(n: u32, call: &str, output: &str, failed: bool) -> String {
    let r = json!({"type": "user", "uuid": uu(n), "timestamp": now_iso(), "isSidechain": true,
        "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": call, "content": output, "is_error": failed}]}});
    format!("{r}\n")
}

/// The last message of an agent: its answer.
fn ends(n: u32, text: &str) -> String {
    answers(n, text).replace(
        "\"role\":\"assistant\"",
        "\"role\":\"assistant\",\"stop_reason\":\"end_turn\"",
    )
}

/// The part of the agents' reads that names a file of an agent.
fn agent_reads(fake: &Fake) -> Vec<Value> {
    let reads = fake.tail_requests();
    let of_agents = reads.into_iter().filter(|r| r["side"]["kind"] == "agent");
    of_agents.collect()
}

fn agent_file(fake: &Fake, rel: &str) -> std::path::PathBuf {
    fake.transcript_of(CWD, SID).with_extension("").join(rel)
}

fn append(file: &std::path::Path, more: &str) {
    let mut body = std::fs::read_to_string(file).unwrap();
    body.push_str(more);
    std::fs::write(file, body).unwrap();
}

/// A result long enough to be found again where it is quoted.
const HANDED: &str =
    "The wire has nine fields, and \"each\" of them is written down in the docs of its route.";

/// A run in progress: `a1` was asked with the result of `b1`; `c1` had its
/// result after that.
fn put_asked_run(fake: &Fake) {
    let started = |id: &str| json!({"type": "started", "key": id, "agentId": id, "label": format!("name-{id}")});
    let result = |id: &str, text: &str| json!({"type": "result", "key": id, "agentId": id, "result": {"ready": true, "facts": text}});
    let late = HANDED.replace("nine", "eleven");
    let journal = [
        started("b1"),
        started("c1"),
        result("b1", HANDED),
        started("a1"),
        result("c1", &late),
    ];
    let journal: String = journal.iter().map(|r| format!("{r}\n")).collect();
    put(fake, SID, &in_run("journal.jsonl"), &journal);
    let quoted = json!({"facts": HANDED});
    let operator = "[Workflow harness \u{2014} user request] The words follow.\n  make it clear";
    let task = format!(
        "[Workflow harness \u{2014} computed task] It was computed.\n  Check the wire. Use {SECRET}.\n  \n  {quoted}\n  {late}"
    );
    let a1 = [
        asks(1, operator),
        asks(2, &task),
        runs(3, "cargo test -p demo"),
        returns(4, "t3", "Exit code 101\nerror: test failed", true),
        runs(5, "cargo test -p demo"),
        returns(6, "t5", "test result: ok. 3 passed; 0 failed", false),
        answers(7, "One test was wrong."),
    ];
    put(fake, SID, &in_run("agent-a1.jsonl"), &a1.concat());
    put(fake, SID, &in_run("agent-b1.jsonl"), &asks(8, "Study it."));
}

#[tokio::test]
async fn an_agent_is_told_as_what_it_was_asked_and_did_and_gave() {
    let (fake, _tmp, addr) = stack("claude").await;
    put_asked_run(&fake);
    let path = format!("agents/a1/about?run={RUN}");
    let v = get(addr, &path).await;
    assert_eq!(v["schema"], "kb-agent-about/1");
    assert_eq!(
        (&v["available"], &v["partial"]),
        (&json!(true), &json!(false)),
        "{v}"
    );
    let asked = &v["asked"];
    assert!(
        asked["first"]
            .as_str()
            .unwrap()
            .starts_with("Check the wire."),
        "{asked}"
    );
    assert_eq!(asked["operator"]["text"], "make it clear");
    assert_eq!(
        (&asked["cut"], &asked["later"]),
        (&json!(false), &json!([]))
    );
    // Quoted as escaped JSON. The other one had no result yet when this agent
    // was started, and nobody works on his own.
    assert_eq!(asked["after"], json!([{"id": "b1", "label": "name-b1"}]));
    assert_eq!(v["did"]["steps"], 2);
    let checks = json!([{"kind": "check", "count": 2, "calls": 2, "failed": 1}]);
    assert_eq!(v["did"]["groups"], checks);
    assert!(v.get("gave").is_none(), "it still works: {v}");
    assert_eq!(v["words"]["text"], "One test was wrong.");
    assert!(!v.to_string().contains("SyntheticAgents"), "{v}");

    let steps = get(addr, &format!("agents/a1/steps?run={RUN}&kind=check")).await;
    assert_eq!(steps["schema"], "kb-agent-steps/1");
    assert_eq!((&steps["total"], &steps["more"]), (&json!(2), &json!(0)));
    let rows = steps["steps"].as_array().unwrap();
    assert_eq!((&rows[0]["n"], &rows[1]["n"]), (&json!(1), &json!(2)));
    assert_eq!(rows[0]["result"], "failed");
    assert_eq!(rows[0]["note"], "Exit code 101");
    assert_eq!(rows[1]["result"], "ok");
    let none = get(addr, &format!("agents/a1/steps?run={RUN}&kind=web")).await;
    assert_eq!((&none["total"], &none["steps"]), (&json!(0), &json!([])));

    let whole = get(addr, &format!("agents/a1/asked?run={RUN}")).await;
    assert_eq!(whole["schema"], "kb-agent-asked/1");
    assert_eq!(whole["text"], asked["text"]);
    assert!(!whole.to_string().contains("SyntheticAgents"), "{whole}");
    assert_eq!(agent_reads(&fake).len(), 1, "one read serves all three");

    // Nothing new: only that.
    past_the_listing_interval().await;
    let rev = v["rev"].as_str().unwrap();
    let next = format!("{path}&rev={rev}");
    let same = get(addr, &next).await;
    assert_eq!(
        (&same["unchanged"], &same["rev"]),
        (&json!(true), &v["rev"])
    );
    assert!(same.get("asked").is_none() && same.get("did").is_none());

    // The log grew: only the new lines are read, and it all comes.
    past_the_listing_interval().await;
    let file = agent_file(&fake, &in_run("agent-a1.jsonl"));
    let had = std::fs::metadata(&file).unwrap().len();
    append(&file, &ends(9, "The wire is right now. All tests pass."));
    let v = get(addr, &next).await;
    assert!(v.get("unchanged").is_none(), "{v}");
    assert_eq!(v["gave"]["first"], "The wire is right now.");
    assert_eq!(v["gave"]["worked_on"], false);
    assert_eq!(v["asked"]["after"].as_array().unwrap().len(), 1);
    let last = agent_reads(&fake).pop().unwrap();
    assert_eq!(last["from"].as_u64(), Some(had), "from where it ended");

    // Another file in its place: nothing of the old one stays.
    past_the_listing_interval().await;
    let other = file.with_file_name("other.tmp");
    std::fs::write(&other, asks(10, "Something else.")).unwrap();
    std::fs::rename(&other, &file).unwrap();
    let v = get(addr, &format!("{path}&rev={}", v["rev"].as_str().unwrap())).await;
    assert_eq!(v["asked"]["text"], "Something else.", "{v}");
    assert_eq!(v["did"]["steps"], 0);
    assert!(v.get("gave").is_none());
}

/// The page asks once more when the list says that the agent ended, and then never
/// again: an answer read a moment before the end must not be the last one.
#[tokio::test]
async fn the_answer_is_there_as_soon_as_the_list_says_that_the_agent_ended() {
    let (fake, _tmp, addr) = stack("claude").await;
    let rel = "subagents/agent-d1.jsonl";
    put(&fake, SID, rel, &asks(1, "Check it."));
    assert_eq!(get(addr, "agents").await["direct"][0]["state"], "open");
    tokio::time::sleep(Duration::from_millis(1300)).await;
    assert!(get(addr, "agents/d1/about").await.get("gave").is_none());
    append(&agent_file(&fake, rel), &ends(2, "It is right."));
    // The files are listed anew by now, but the log was read less than 2 s ago.
    tokio::time::sleep(Duration::from_millis(900)).await;
    let v = get(addr, "agents").await;
    assert_eq!(v["direct"][0]["state"], "finished", "{v}");
    let reads = agent_reads(&fake).len();
    let v = get(addr, "agents/d1/about").await;
    assert_eq!(v["gave"]["text"], "It is right.", "{v}");
    // That was for this listing: the next request reads nothing.
    get(addr, "agents/d1/about").await;
    assert_eq!(agent_reads(&fake).len(), reads + 1);
}

#[tokio::test]
async fn an_agent_of_an_ended_run_and_an_earlier_try_are_told_too() {
    let (fake, _tmp, addr) = stack("claude").await;
    let started = |id: &str| json!({"type": "started", "key": "k1", "agentId": id});
    let journal = format!("{}\n{}\n", started("a1"), started("a2"));
    put(&fake, SID, &in_run("journal.jsonl"), &journal);
    let limit = answers(2, "You've hit your weekly limit. Come back later.")
        .replace("\"isSidechain\":true", "\"isApiErrorMessage\":true");
    let first = format!("{}{limit}", asks(1, "Check it."));
    put(&fake, SID, &in_run("agent-a1.jsonl"), &first);
    let second = format!("{}{}", asks(3, "Check it."), ends(4, "It is right."));
    put(&fake, SID, &in_run("agent-a2.jsonl"), &second);
    put(&fake, SID, "subagents/agent-d1.jsonl", &second);
    let end = json!({"runId": RUN, "status": "completed", "workflowProgress": [
        {"type": "workflow_agent", "agentId": "a2", "label": "judge", "state": "done"}]});
    put(
        &fake,
        SID,
        &format!("workflows/{RUN}.json"),
        &end.to_string(),
    );

    let v = get(addr, "agents").await;
    assert_eq!(v["runs"][0]["agents"][0]["earlier_ids"], json!(["a1"]));
    let earlier = get(addr, &format!("agents/a1/about?run={RUN}")).await;
    assert_eq!(earlier["trouble"]["why"], "limit", "{earlier}");
    let text = "You've hit your weekly limit. Come back later.";
    assert_eq!(earlier["trouble"]["text"], text);
    assert!(earlier.get("gave").is_none());
    let paths = [
        format!("agents/a2/about?run={RUN}"),
        "agents/d1/about".to_string(),
    ];
    for path in paths {
        let v = get(addr, &path).await;
        assert_eq!(v["asked"]["text"], "Check it.", "{path}: {v}");
        assert_eq!(v["asked"]["after"], json!([]));
        assert_eq!(v["gave"]["text"], "It is right.");
        assert!(v.get("trouble").is_none());
    }
}

#[tokio::test]
async fn an_omp_agent_is_told_in_the_same_words() {
    let (fake, _tmp, addr) = stack("omp").await;
    let dir = fake.projects.join("-proj");
    let stem = format!("2026-01-02T03-04-05-006Z_{SID}");
    std::fs::create_dir_all(dir.join(&stem)).unwrap();
    std::fs::write(dir.join(format!("{stem}.jsonl")), "{\"type\":\"title\"}\n").unwrap();
    let mut records = vec![
        json!({"type": "session", "id": SID, "cwd": CWD, "timestamp": now_iso()}),
        json!({"type": "session_init", "task": "Find the routes.", "context": "A web server.",
            "systemPrompt": "private words"}),
    ];
    let messages = [
        json!({"role": "user", "content": "Find the routes."}),
        json!({"role": "assistant", "stopReason": "toolUse", "content": [
            {"type": "toolCall", "id": "c1", "name": "read",
             "arguments": {"path": "src/router.rs:1-40"}}]}),
        json!({"role": "toolResult", "toolCallId": "c1", "toolName": "read", "isError": false,
            "content": [{"type": "text", "text": "the lines"}]}),
        json!({"role": "assistant", "stopReason": "stop", "content": [
            {"type": "text", "text": "They are in one file. It is short."}]}),
    ];
    for message in messages {
        records.push(json!({"type": "message", "timestamp": now_iso(), "message": message}));
    }
    let mut parent = Value::Null;
    for (i, record) in records.iter_mut().enumerate().skip(1) {
        let id = json!(format!("{i:08x}"));
        record["id"] = id.clone();
        record["parentId"] = std::mem::replace(&mut parent, id);
    }
    let body: String = records.iter().map(|r| format!("{r}\n")).collect();
    let body = format!("{{\"type\":\"title\",\"title\":\"\"}}\n{body}");
    std::fs::write(dir.join(&stem).join("Explorer.One.jsonl"), body).unwrap();
    let change = "{\"type\":\"change\",\"path\":\"x\"}\n";
    std::fs::write(dir.join(&stem).join("changes.jsonl"), change).unwrap();

    let v = get(addr, "agents/Explorer.One/about").await;
    assert_eq!(v["asked"]["text"], "Find the routes.", "{v}");
    assert_eq!(v["asked"]["context"]["text"], "A web server.");
    assert_eq!(v["asked"]["later"], json!([]), "the first message is it");
    let read = json!([{"kind": "read", "count": 1, "calls": 1, "failed": 0}]);
    assert_eq!(v["did"], json!({"steps": 1, "groups": read}));
    assert_eq!(v["gave"]["first"], "They are in one file.");
    assert!(!v.to_string().contains("private"), "{v}");
    let steps = get(addr, "agents/Explorer.One/steps?kind=read").await;
    assert_eq!(steps["steps"][0]["target"], "src/router.rs:1-40");
    let whole = get(addr, "agents/Explorer.One/asked").await;
    assert_eq!(whole["text"], "Find the routes.");
    assert_eq!(status(addr, "agents/changes/about").await, 404);
}

#[tokio::test]
async fn a_long_log_says_first_what_was_asked_and_fills_in_over_the_polls() {
    let (fake, _tmp, addr) = stack("claude").await;
    let mut body = asks(1, "Read all of it.");
    let words = "word ".repeat(20_000);
    for n in 0..95 {
        body.push_str(&answers(10 + n, &words));
        if n == 40 {
            // Longer than one read: it is passed over and what follows is not.
            body.push_str(&answers(9, &words.repeat(16)));
        }
    }
    body.push_str(&runs(200, "ls src"));
    body.push_str(&returns(201, "t200", "a.rs", false));
    body.push_str(&ends(202, "It is read."));
    assert!(body.len() > 9 * 1024 * 1024);
    put(&fake, SID, "subagents/agent-d1.jsonl", &body);

    let v = get(addr, "agents/d1/about").await;
    assert_eq!(v["partial"], true);
    assert_eq!(v["asked"]["text"], "Read all of it.");
    assert!(v.get("gave").is_none());
    // The same `rev` within the interval: still not called unchanged.
    let next = format!("agents/d1/about?rev={}", v["rev"].as_str().unwrap());
    let again = get(addr, &next).await;
    assert_eq!(again["partial"], true);
    assert!(again.get("unchanged").is_none() && again.get("asked").is_some());

    let mut v = v;
    for _ in 0..40 {
        if v["partial"] == false {
            break;
        }
        past_the_listing_interval().await;
        v = get(addr, "agents/d1/about").await;
    }
    assert_eq!(v["partial"], false);
    assert_eq!(v["gave"]["text"], "It is read.");
    let look = json!([{"kind": "look", "count": 1, "calls": 1, "failed": 0}]);
    assert_eq!(v["did"]["groups"], look);
    let froms = agent_reads(&fake)
        .into_iter()
        .map(|r| r["from"].as_u64().unwrap());
    let froms: Vec<u64> = froms.collect();
    assert!(
        froms.windows(2).all(|w| w[0] < w[1]),
        "each part once: {froms:?}"
    );
}

// invariant:4 a client names an agent only out of this session's own listing
#[tokio::test]
async fn an_agent_that_is_not_listed_is_404_and_nothing_is_read_for_it() {
    let (fake, _tmp, addr) = stack("claude").await;
    put_open_run(&fake);
    put(&fake, SID, "subagents/agent-d1.jsonl", &asks(5, "q"));
    // Another session of the same project, whose agent exists on the disk.
    put(&fake, OTHER_SID, "subagents/agent-o1.jsonl", &asks(6, "q"));
    for path in [
        "agents/o1/tail".to_string(),
        "agents/zz/tail".to_string(),
        // An agent of a run without its run, and the other way round.
        "agents/a1/tail".to_string(),
        format!("agents/d1/tail?run={RUN}"),
        "agents/a1/tail?run=wf_00000009-zzz".to_string(),
        // The transcript itself and the journal are no agents.
        format!("agents/{SID}/tail"),
        format!("agents/journal/tail?run={RUN}"),
    ] {
        assert_eq!(status(addr, &path).await, 404, "{path}");
        for other in ["about", "asked", "steps"] {
            let mut path = path.replace("/tail", &format!("/{other}"));
            if other == "steps" {
                let mark = if path.contains('?') { '&' } else { '?' };
                path.push_str(&format!("{mark}kind=check"));
            }
            assert_eq!(status(addr, &path).await, 404, "{path}");
        }
    }
    assert!(sides(&fake).is_empty(), "not one file was read");
    assert_eq!(status(addr, "agents/d1/tail").await, 200);
    assert_eq!(sides(&fake), [json!({"kind": "agent", "id": "d1"})]);
}

/// The answer to a guest's `GET path`, status line included.
async fn guest_get(addr: std::net::SocketAddr, path: &str, key: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: guest.example.com\r\nAuthorization: Bearer {key}\r\nConnection: close\r\n\r\n"
    );
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf).await;
    String::from_utf8_lossy(&buf).into_owned()
}

// invariant:4 the agents are the operator's alone: a guest has no way to them
#[tokio::test]
async fn a_guest_reads_the_session_and_never_an_agent() {
    let fake = spawn_fake();
    let keys = tempfile::tempdir().unwrap();
    let guest = GuestSection {
        enabled: true,
        hostname: "guest.example.com".into(),
        corpora: vec!["smoke".into()],
        tokens_dir: keys.path().to_string_lossy().into_owned(),
        session_roots: vec![CWD.into()],
        ..Default::default()
    };
    let now = chrono::Utc::now().timestamp();
    let (key, record) = reader_tokens::issue_with_sessions(
        &reader_tokens::GUEST,
        "follower",
        vec!["smoke".to_string()],
        now,
        now + 86_400,
        false,
        true,
    )
    .unwrap();
    reader_tokens::write_record(keys.path(), &record).unwrap();
    let (_tmp, addr) = boot(&fake.socket, guest).await;
    bind(addr, "claude").await;
    fake.write_of(
        CWD,
        SID,
        &asks(1, "the main question").replace("true", "false"),
    );
    put(
        &fake,
        SID,
        "subagents/agent-d1.jsonl",
        &asks(2, "agent-words-51c7"),
    );

    let path = format!("/g/v1/sessions/{SID}");
    let before = guest_get(addr, &path, &key).await;
    assert!(before.contains("the main question"), "{before}");
    let v = get(addr, "agents/d1/tail").await;
    assert!(
        v.to_string().contains("agent-words-51c7"),
        "the operator does"
    );

    let after = guest_get(addr, &path, &key).await;
    assert!(after.contains("the main question"), "{after}");
    assert!(!after.contains("agent-words-51c7"), "{after}");
    let agent_reads = sides(&fake).iter().filter(|s| !s.is_null()).count();
    assert_eq!(agent_reads, 1, "the guest's read names no agent");
    for path in [
        format!("/g/v1/sessions/{SID}/agents"),
        format!("/g/v1/sessions/{SID}/agents/d1/tail"),
        format!("/api/terms/{TERM_ID}/agents"),
        format!("/api/terms/{TERM_ID}/agents/d1/tail"),
        format!("/g/v1/sessions/{SID}/agents/d1/about"),
        format!("/api/terms/{TERM_ID}/agents/d1/about"),
        format!("/api/terms/{TERM_ID}/agents/d1/asked"),
        format!("/api/terms/{TERM_ID}/agents/d1/steps?kind=check"),
    ] {
        let r = guest_get(addr, &path, &key).await;
        assert!(r.starts_with("HTTP/1.1 404"), "{path}: {r}");
        assert!(!r.contains("agent-words-51c7"), "{r}");
    }
}
