//! kbt2 DISP41 — answer a Claude `AskUserQuestion` from outside the terminal,
//! over the REAL router: the hook side records and polls (loopback-only), the
//! operator's tap answers (free), an agent's answer always waits for the
//! operator's tap, and a stale answer is refused `stale-block`.

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, DispatchSection, KbConfig, KbSection, TerminalSection,
    UiSection,
};
use kb_core::dispatch::{DispatchLedger, Kind, OutcomeState, Row};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::Duration;

const DEADLINE: Duration = Duration::from_secs(15);
const TOKEN: &str = "test-token-fixture-deadbeef";
const XFF: [(&str, &str); 2] = [
    ("X-Forwarded-For", "203.0.113.9"),
    ("Authorization", "Bearer test-token-fixture-deadbeef"),
];
/// A synthetic secret shaped like a token the scrubber must not store.
const SECRET: &str = "ghp_abcdefghijklmnopqrstuvwxyz0123456789";

fn kb_section(path: std::path::PathBuf) -> KbSection {
    KbSection {
        path,
        skip_patterns: Vec::new(),
        ui: UiSection::default(),
        embedding_model: None,
        reranker_model: None,
        chunked_embeddings: false,
        graph_boost: None,
        outbound: None,
        atlas: None,
        templates: std::collections::BTreeMap::new(),
        memory_scope: None,
        project_slugs: Vec::new(),
        default_search_category: None,
        code_url: None,
        code_repos: Default::default(),
        decay_policy: None,
        versions: None,
        git_dir: None,
        git_prefix: None,
        reading_progress: None,
        search: Default::default(),
        indexable_extensions: None,
        reconcile_secs: None,
        capture_dir: None,
        resurface: None,
        slo: None,
        id_patterns: Vec::new(),
    }
}

struct Opts {
    dispatch: bool,
    ask_hook: bool,
    wait: Option<u64>,
}

fn on() -> Opts {
    Opts {
        dispatch: true,
        ask_hook: true,
        wait: None,
    }
}

struct Stack {
    _tmp: tempfile::TempDir,
    addr: std::net::SocketAddr,
    paths: KbPaths,
}

async fn boot(opts: Opts) -> Stack {
    boot_with(opts, |_| ()).await
}

/// `seed` runs on the folder before the daemon starts.
async fn boot_with(opts: Opts, seed: impl FnOnce(&KbPaths)) -> Stack {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("seed.md"), "# seed\n\none doc\n").unwrap();
    let daemon_name = format!(
        "test-dq-{}",
        tmp.path().file_name().unwrap().to_string_lossy()
    );
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb_map.insert(KbName::new("smoke").unwrap(), kb_section(source));
    let cfg = KbConfig {
        daemon: DaemonSection {
            name: Some(daemon_name.clone()),
        },
        ui: UiSection::default(),
        kb: kb_map,
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        terminal: TerminalSection {
            enabled: Some(true),
            ..Default::default()
        },
        dispatch: DispatchSection {
            enabled: Some(opts.dispatch),
            ask_hook: Some(opts.ask_hook),
            ask_wait_secs: opts.wait,
            ..Default::default()
        },
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    std::fs::create_dir_all(&paths.config).unwrap();
    std::fs::write(paths.token_file(), TOKEN).unwrap();
    seed(&paths);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths.clone())
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    Stack {
        _tmp: tmp,
        addr,
        paths,
    }
}

// ------------------------------------------------------------ http helpers

async fn send(req: reqwest::RequestBuilder) -> (u16, Value, String) {
    let resp = tokio::time::timeout(DEADLINE, req.send())
        .await
        .expect("deadline")
        .unwrap();
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::Null),
        text,
    )
}

fn one_question() -> Value {
    json!([{
        "header": "Color",
        "question": "Pick a color?",
        "options": ["Red", "Green", "Blue"],
    }])
}

async fn record_with(
    addr: std::net::SocketAddr,
    sid: &str,
    questions: &Value,
    extra: &[(&str, &str)],
) -> (u16, Value, String) {
    let mut req = reqwest::Client::new()
        .post(format!("http://{addr}/api/dispatch/question"))
        .header("Content-Type", "application/json")
        .body(json!({"session_id": sid, "questions": questions}).to_string());
    for (k, v) in extra {
        req = req.header(*k, *v);
    }
    send(req).await
}

async fn record(addr: std::net::SocketAddr, sid: &str, questions: &Value) -> (u16, Value) {
    let (st, v, _) = record_with(addr, sid, questions, &[]).await;
    (st, v)
}

async fn poll(addr: std::net::SocketAddr, id: &str, sid: &str) -> (u16, Value) {
    let (st, v, _) = send(reqwest::Client::new().get(format!(
        "http://{addr}/api/dispatch/question/{id}?session_id={sid}"
    )))
    .await;
    (st, v)
}

async fn giveup(addr: std::net::SocketAddr, id: &str, sid: &str) -> (u16, Value) {
    let (st, v, _) = send(
        reqwest::Client::new()
            .post(format!("http://{addr}/api/dispatch/question/{id}/giveup"))
            .header("Content-Type", "application/json")
            .body(json!({"session_id": sid}).to_string()),
    )
    .await;
    (st, v)
}

/// `POST /api/dispatch`; `operator` carries the SPA's Origin + intent header.
async fn post_dispatch(addr: std::net::SocketAddr, body: &Value, operator: bool) -> (u16, Value) {
    let mut req = reqwest::Client::new()
        .post(format!("http://{addr}/api/dispatch"))
        .header("Content-Type", "application/json")
        .body(body.to_string());
    if operator {
        req = req
            .header("Origin", format!("http://{addr}"))
            .header("x-kb-intent", "terminal");
    }
    let (st, v, _) = send(req).await;
    (st, v)
}

async fn answer(
    addr: std::net::SocketAddr,
    of: &str,
    options: &[&str],
    agent: Option<&str>,
) -> (u16, Value) {
    let mut body = json!({"kind": "answer", "of": of, "options": options});
    if let Some(sid) = agent {
        body["session_id"] = json!(sid);
    }
    post_dispatch(addr, &body, agent.is_none()).await
}

async fn operator_post(addr: std::net::SocketAddr, path: &str) -> (u16, Value) {
    let (st, v, _) = send(
        reqwest::Client::new()
            .post(format!("http://{addr}/api/dispatch/{path}"))
            .header("Origin", format!("http://{addr}"))
            .header("x-kb-intent", "terminal"),
    )
    .await;
    (st, v)
}

fn rows(paths: &KbPaths) -> Vec<Row> {
    DispatchLedger::open(paths)
        .unwrap()
        .read_rows()
        .unwrap_or_default()
}

fn state_of(paths: &KbPaths, id: &str) -> String {
    let rows = rows(paths);
    let seq = rows.iter().find(|r| r.id == id).expect("act").seq;
    kb_core::dispatch::derive_state(seq, &rows)
        .expect("derived")
        .as_wire()
}

fn problem_type(v: &Value) -> String {
    v["type"].as_str().unwrap_or_default().to_string()
}

fn refusal_of(paths: &KbPaths, act_id: &str) -> Option<String> {
    rows(paths)
        .iter()
        .find(|r| {
            r.kind == Kind::Outcome
                && r.of.as_deref() == Some(act_id)
                && r.state == Some(OutcomeState::Refused)
        })
        .and_then(|r| r.reason.clone())
}

// ------------------------------------------------------------ tests

#[tokio::test]
async fn a_recorded_question_is_one_scrubbed_capped_ask_row_from_the_asking_session() {
    let s = boot(on()).await;
    let qs = json!([{
        "header": "Pick",
        "question": format!("Which one? token {SECRET}"),
        "options": ["Red", "Green"],
    }]);
    let (st, v) = record(s.addr, "sess-1", &qs).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["id"], "d-1");
    assert_eq!(v["wait_secs"], 20, "the default wait");
    assert_eq!(v["enabled"], true);

    let all = rows(&s.paths);
    let q = &all[0];
    assert_eq!(q.kind, Kind::Ask);
    assert_eq!(q.from.id, "sess-1");
    assert_eq!(q.from.strength, kb_core::dispatch::Strength::Claimed);
    assert_eq!(q.to.as_ref().unwrap().session_id.as_deref(), Some("sess-1"));
    assert!(q.body.is_none(), "a question row carries no body");
    assert_eq!(q.consent, kb_core::dispatch::Consent::Free);
    let a = q.answers.as_ref().expect("answers");
    assert_eq!(a.tool, "AskUserQuestion");
    assert!(
        !a.args_scrubbed.contains(SECRET),
        "scrubbed: {}",
        a.args_scrubbed
    );
    assert!(!a.question.as_deref().unwrap().contains(SECRET));
    assert_eq!(state_of(&s.paths, "d-1"), "queued");
    // The whole ledger file never holds the secret.
    let text =
        std::fs::read_to_string(DispatchLedger::open(&s.paths).unwrap().ledger_path()).unwrap();
    assert!(!text.contains(SECRET), "no secret on disk");

    // The act wire carries the options and a one-line "asks the operator".
    let (st, v, _) =
        send(reqwest::Client::new().get(format!("http://{}/api/dispatch/d-1", s.addr))).await;
    assert_eq!(st, 200);
    assert_eq!(v["kind"], "ask");
    assert_eq!(
        v["question"]["questions"][0]["options"],
        json!(["Red", "Green"])
    );
    assert!(
        v["text"]
            .as_str()
            .unwrap()
            .contains("asks the operator: Which one?"),
        "{v}"
    );
    assert!(v["side_question"].is_null(), "not a side question: {v}");
}

#[tokio::test]
async fn over_cap_and_multi_select_questions_are_refused_and_nothing_is_written() {
    let s = boot(on()).await;
    let long = "x".repeat(2049);
    let nine: Vec<String> = (0..9).map(|i| format!("o{i}")).collect();
    let big_label = "y".repeat(129);
    let five: Vec<Value> = (0..5)
        .map(|i| json!({"header": "h", "question": format!("q{i}?"), "options": ["a", "b"]}))
        .collect();
    for (qs, want) in [
        (
            json!([{"header": "h", "question": long, "options": ["a"]}]),
            "bad-request",
        ),
        (
            json!([{"header": "h", "question": "q?", "options": nine}]),
            "bad-request",
        ),
        (
            json!([{"header": "h", "question": "q?", "options": [big_label]}]),
            "bad-request",
        ),
        (json!(five), "bad-request"),
        (json!([]), "bad-request"),
        (
            json!([{"header": "h", "question": "q?", "options": ["a", "b"], "multi_select": true}]),
            "question-unsupported",
        ),
    ] {
        let (st, v) = record(s.addr, "sess-1", &qs).await;
        assert_eq!(st, 400, "{qs}: {v}");
        assert!(problem_type(&v).ends_with(want), "{v}");
    }
    assert!(rows(&s.paths).is_empty(), "a refused record writes nothing");
}

#[tokio::test]
async fn the_operators_tap_answers_and_the_poll_returns_it_exactly_once() {
    let s = boot(on()).await;
    let (_, v) = record(s.addr, "sess-1", &one_question()).await;
    let id = v["id"].as_str().unwrap().to_string();
    let (st, p) = poll(s.addr, &id, "sess-1").await;
    assert_eq!((st, p["state"].as_str()), (200, Some("pending")), "{p}");

    let (st, a) = answer(s.addr, &id, &["Green"], None).await;
    assert_eq!(st, 202, "{a}");
    assert_eq!(a["state"], "queued", "the operator's own tap is free: {a}");
    assert!(a["text"].as_str().unwrap().contains("answer queued"), "{a}");

    let (st, p) = poll(s.addr, &id, "sess-1").await;
    assert_eq!(st, 200);
    assert_eq!(p["state"], "answered", "{p}");
    assert_eq!(
        p["answers"],
        json!([{"question": "Pick a color?", "label": "Green"}])
    );
    assert_eq!(state_of(&s.paths, &id), "delivered");
    // Once: the second poll says stale and carries no answers.
    let (st, p) = poll(s.addr, &id, "sess-1").await;
    assert_eq!((st, p["state"].as_str()), (200, Some("stale")), "{p}");
    assert!(p.get("answers").is_none());
    // The answer row is closed too.
    let answer_row = rows(&s.paths)
        .into_iter()
        .find(|r| r.kind == Kind::Answer)
        .unwrap();
    assert_eq!(state_of(&s.paths, &answer_row.id), "delivered");
    assert_eq!(answer_row.from.kind, kb_core::dispatch::FromKind::Operator);
}

#[tokio::test]
async fn an_agent_answer_waits_for_the_operators_tap_and_only_the_tap_releases_it() {
    let s = boot(on()).await;
    let (_, v) = record(s.addr, "sess-1", &one_question()).await;
    let id = v["id"].as_str().unwrap().to_string();

    let (st, a) = answer(s.addr, &id, &["Blue"], Some("agent-7")).await;
    assert_eq!(st, 202, "{a}");
    assert_eq!(a["state"], "pending-operator", "{a}");
    let aid = a["id"].as_str().unwrap().to_string();
    assert!(
        a["text"].as_str().unwrap().contains("agent-7"),
        "the card names the agent: {a}"
    );
    let row = rows(&s.paths).into_iter().find(|r| r.id == aid).unwrap();
    assert_eq!(row.from.strength, kb_core::dispatch::Strength::Claimed);
    assert_eq!(row.answers.as_ref().unwrap().args_scrubbed, "[\"Blue\"]");

    // Still pending: an unapproved agent answer is not an answer.
    let (_, p) = poll(s.addr, &id, "sess-1").await;
    assert_eq!(p["state"], "pending", "{p}");

    // The operator's Approve (the existing route, zero edits) releases it.
    let (st, ap) = operator_post(s.addr, &format!("{aid}/approve")).await;
    assert_eq!(st, 200, "{ap}");
    let (_, p) = poll(s.addr, &id, "sess-1").await;
    assert_eq!(p["state"], "answered", "{p}");
    assert_eq!(p["answers"][0]["label"], "Blue");
}

#[tokio::test]
async fn denying_an_agent_answer_leaves_the_question_pending() {
    let s = boot(on()).await;
    let (_, v) = record(s.addr, "sess-1", &one_question()).await;
    let id = v["id"].as_str().unwrap().to_string();
    let (_, a) = answer(s.addr, &id, &["Red"], Some("agent-7")).await;
    let aid = a["id"].as_str().unwrap().to_string();
    let (st, d) = operator_post(s.addr, &format!("{aid}/deny")).await;
    assert_eq!(st, 200, "{d}");
    assert_eq!(state_of(&s.paths, &aid), "refused:denied");
    let (_, p) = poll(s.addr, &id, "sess-1").await;
    assert_eq!(
        p["state"], "pending",
        "a denied answer leaves the question open: {p}"
    );
    // The operator can still answer it.
    let (st, _) = answer(s.addr, &id, &["Green"], None).await;
    assert_eq!(st, 202);
    let (_, p) = poll(s.addr, &id, "sess-1").await;
    assert_eq!(p["answers"][0]["label"], "Green");
}

#[tokio::test]
async fn an_agent_may_never_answer_its_own_question() {
    let s = boot(on()).await;
    let (_, v) = record(s.addr, "sess-1", &one_question()).await;
    let id = v["id"].as_str().unwrap().to_string();
    let (st, a) = answer(s.addr, &id, &["Red"], Some("sess-1")).await;
    assert_eq!(st, 409, "{a}");
    assert!(problem_type(&a).ends_with("self-direction"), "{a}");
    let (_, p) = poll(s.addr, &id, "sess-1").await;
    assert_eq!(p["state"], "pending");
}

#[tokio::test]
async fn a_stale_answer_is_refused_stale_block_whether_answered_given_up_or_superseded() {
    let s = boot(on()).await;
    // 1. Already answered (the hook took it): a second answer is stale.
    let (_, v) = record(s.addr, "sess-1", &one_question()).await;
    let q1 = v["id"].as_str().unwrap().to_string();
    assert_eq!(answer(s.addr, &q1, &["Red"], None).await.0, 202);
    assert_eq!(poll(s.addr, &q1, "sess-1").await.1["state"], "answered");
    let (st, v) = answer(s.addr, &q1, &["Green"], None).await;
    assert_eq!(st, 409, "{v}");
    assert!(problem_type(&v).ends_with("stale-block"), "{v}");
    let late = rows(&s.paths)
        .into_iter()
        .rfind(|r| r.kind == Kind::Answer)
        .unwrap();
    assert_eq!(
        refusal_of(&s.paths, &late.id).as_deref(),
        Some("stale-block")
    );

    // 2. Given up (the human answered at the terminal, the hook timed out).
    let (_, v) = record(s.addr, "sess-1", &one_question()).await;
    let q2 = v["id"].as_str().unwrap().to_string();
    let (st, g) = giveup(s.addr, &q2, "sess-1").await;
    assert_eq!((st, g["state"].as_str()), (200, Some("expired")), "{g}");
    assert_eq!(state_of(&s.paths, &q2), "expired");
    let (st, v) = answer(s.addr, &q2, &["Green"], None).await;
    assert_eq!(st, 409, "{v}");
    assert!(problem_type(&v).ends_with("stale-block"), "{v}");

    // 3. Superseded: a newer question of the same session cancels the older.
    let (_, v) = record(s.addr, "sess-1", &one_question()).await;
    let q3 = v["id"].as_str().unwrap().to_string();
    let (_, v) = record(s.addr, "sess-1", &one_question()).await;
    let q4 = v["id"].as_str().unwrap().to_string();
    assert_eq!(state_of(&s.paths, &q3), "cancelled");
    assert_eq!(poll(s.addr, &q3, "sess-1").await.1["state"], "stale");
    let (st, v) = answer(s.addr, &q3, &["Green"], None).await;
    assert_eq!(st, 409, "{v}");
    assert!(problem_type(&v).ends_with("stale-block"), "{v}");
    // The newer one is live.
    assert_eq!(answer(s.addr, &q4, &["Green"], None).await.0, 202);
}

#[tokio::test]
async fn an_agent_answer_waiting_on_a_question_that_closes_is_refused_stale_block() {
    let s = boot(on()).await;
    let (_, v) = record(s.addr, "sess-1", &one_question()).await;
    let id = v["id"].as_str().unwrap().to_string();
    let (_, a) = answer(s.addr, &id, &["Blue"], Some("agent-7")).await;
    let aid = a["id"].as_str().unwrap().to_string();
    assert_eq!(state_of(&s.paths, &aid), "pending-operator");
    // The hook gives up (the human answered natively).
    let (_, g) = giveup(s.addr, &id, "sess-1").await;
    assert_eq!(g["state"], "expired");
    assert_eq!(state_of(&s.paths, &aid), "refused:stale-block");
    // A late Approve finds a refused act, not a deliverable one.
    let (st, ap) = operator_post(s.addr, &format!("{aid}/approve")).await;
    assert_eq!(st, 409, "{ap}");
}

#[tokio::test]
async fn giveup_is_a_final_poll_and_returns_an_answer_that_landed_late() {
    let s = boot(on()).await;
    let (_, v) = record(s.addr, "sess-1", &one_question()).await;
    let id = v["id"].as_str().unwrap().to_string();
    assert_eq!(answer(s.addr, &id, &["Green"], None).await.0, 202);
    let (st, g) = giveup(s.addr, &id, "sess-1").await;
    assert_eq!(st, 200);
    assert_eq!(g["state"], "answered", "{g}");
    assert_eq!(g["answers"][0]["label"], "Green");
}

#[tokio::test]
async fn an_option_that_was_not_offered_is_a_400_and_writes_nothing() {
    let s = boot(on()).await;
    let (_, v) = record(s.addr, "sess-1", &one_question()).await;
    let id = v["id"].as_str().unwrap().to_string();
    let before = rows(&s.paths).len();
    for opts in [
        vec!["green"],
        vec!["Type something"],
        vec!["Red", "Green"],
        vec![],
        vec![""],
    ] {
        let (st, v) = answer(s.addr, &id, &opts, None).await;
        assert_eq!(st, 400, "{opts:?}: {v}");
        assert!(problem_type(&v).ends_with("option-not-offered"), "{v}");
    }
    assert_eq!(rows(&s.paths).len(), before, "nothing written");
    // Unknown question, and a row that is not a question.
    let (st, v) = answer(s.addr, "d-99", &["Red"], None).await;
    assert_eq!(st, 404, "{v}");
    assert!(problem_type(&v).ends_with("dispatch-unknown"), "{v}");
}

#[tokio::test]
async fn the_hook_routes_admit_a_token_caller_off_loopback_and_the_poll_belongs_to_the_asker() {
    let s = boot(on()).await;
    // A token holder off loopback (the host's hook, a daemon in a container)
    // is admitted; the refusals are pinned in dispatch_host.rs.
    let (st, v, _) = record_with(s.addr, "sess-1", &one_question(), &XFF).await;
    assert_eq!(st, 200, "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    let (st, v, _) = send(
        reqwest::Client::new()
            .get(format!(
                "http://{}/api/dispatch/question/{id}?session_id=sess-1",
                s.addr
            ))
            .header("X-Forwarded-For", "203.0.113.9")
            .header("Authorization", format!("Bearer {TOKEN}")),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["state"], "pending", "{v}");
    let (st, v, _) = send(
        reqwest::Client::new()
            .post(format!(
                "http://{}/api/dispatch/question/{id}/giveup",
                s.addr
            ))
            .header("X-Forwarded-For", "203.0.113.9")
            .header("Authorization", format!("Bearer {TOKEN}"))
            .body(json!({"session_id": "sess-1"}).to_string()),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["state"], "expired", "{v}");
    let (_, v) = record(s.addr, "sess-1", &one_question()).await;
    let id = v["id"].as_str().unwrap().to_string();
    // Another session's id (or none) reads an unknown question.
    assert_eq!(poll(s.addr, &id, "sess-2").await.0, 404);
    let (st, _, _) =
        send(reqwest::Client::new().get(format!("http://{}/api/dispatch/question/{id}", s.addr)))
            .await;
    assert_eq!(st, 400);
}

#[tokio::test]
async fn off_is_a_bodiless_404_when_dispatch_or_the_ask_hook_is_off() {
    for opts in [
        Opts {
            dispatch: false,
            ask_hook: true,
            wait: None,
        },
        Opts {
            dispatch: true,
            ask_hook: false,
            wait: None,
        },
    ] {
        let s = boot(opts).await;
        let (st, _, text) = record_with(s.addr, "sess-1", &one_question(), &[]).await;
        assert_eq!(st, 404);
        assert!(text.is_empty(), "bodiless: {text}");
        let (st, v) = poll(s.addr, "d-1", "sess-1").await;
        assert_eq!((st, v), (404, Value::Null));
        let (st, v) = giveup(s.addr, "d-1", "sess-1").await;
        assert_eq!((st, v), (404, Value::Null));
        let (st, _, text) = send(
            reqwest::Client::new()
                .post(format!("http://{}/api/dispatch", s.addr))
                .header("Origin", format!("http://{}", s.addr))
                .header("x-kb-intent", "terminal")
                .header("Content-Type", "application/json")
                .body(json!({"kind": "answer", "of": "d-1", "options": ["Red"]}).to_string()),
        )
        .await;
        assert_eq!(st, 404);
        assert!(text.is_empty(), "answer is bodiless too: {text}");
        assert!(!s.paths.dispatch_dir().exists(), "nothing was created");
    }
}

#[tokio::test]
async fn a_global_pause_records_nothing_and_refuses_every_answer() {
    let s = boot(on()).await;
    let (_, v) = record(s.addr, "sess-1", &one_question()).await;
    let id = v["id"].as_str().unwrap().to_string();
    let (st, _) = operator_post(s.addr, "pause").await;
    assert_eq!(st, 200);
    // The hook's record: 503, no row, the native dialog decides.
    let before = rows(&s.paths).len();
    let (st, v) = record(s.addr, "sess-2", &one_question()).await;
    assert_eq!(st, 503, "{v}");
    assert_eq!(rows(&s.paths).len(), before);
    // An answer (operator or agent) is refused 503 and the question stays open.
    for agent in [None, Some("agent-7")] {
        let (st, v) = answer(s.addr, &id, &["Red"], agent).await;
        assert_eq!(st, 503, "{agent:?}: {v}");
    }
    let (_, p) = poll(s.addr, &id, "sess-1").await;
    assert_eq!(p["state"], "pending");
    // A hands-off session records nothing either.
    let (st, _) = operator_post(s.addr, "resume").await;
    assert_eq!(st, 200);
    let (st, _, _) = send(
        reqwest::Client::new()
            .post(format!("http://{}/api/dispatch/hands-off", s.addr))
            .header("Origin", format!("http://{}", s.addr))
            .header("x-kb-intent", "terminal")
            .header("Content-Type", "application/json")
            .body(json!({"session_id": "sess-3", "on": true}).to_string()),
    )
    .await;
    assert_eq!(st, 200);
    let (st, v) = record(s.addr, "sess-3", &one_question()).await;
    assert_eq!(st, 409, "{v}");
}

#[tokio::test]
async fn a_configured_wait_is_what_the_hook_is_told() {
    let s = boot(Opts {
        dispatch: true,
        ask_hook: true,
        wait: Some(300),
    })
    .await;
    let (_, v) = record(s.addr, "sess-1", &one_question()).await;
    assert_eq!(v["wait_secs"], 120, "clamped to 120");
    let s = boot(Opts {
        dispatch: true,
        ask_hook: true,
        wait: Some(7),
    })
    .await;
    let (_, v) = record(s.addr, "sess-1", &one_question()).await;
    assert_eq!(v["wait_secs"], 7);
}

#[tokio::test]
async fn only_dispatch_ops_ever_writes_an_approve_row() {
    // The agent path must never mint its own release: no production code of
    // the question module or the send module names the approve kind.
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/routes");
    for f in ["dispatch_question.rs", "dispatch_send.rs"] {
        let text = std::fs::read_to_string(src.join(f)).unwrap();
        let prod = text.split("#[cfg(test)]").next().unwrap();
        assert!(
            !prod.contains("Kind::Approve"),
            "{f} must not write an approve row"
        );
        assert!(
            !prod.contains("Kind::Deny"),
            "{f} must not write a deny row"
        );
    }
}

/// The hook of `AskUserQuestion` hands the answer over, and the dialog never
/// opens: nothing waits for the operator any more.
#[tokio::test]
async fn an_answer_that_is_handed_over_ends_the_question_of_the_session() {
    let s = boot(on()).await;
    let beat = json!({
        "v": 1, "session_id": "sess-1", "harness": "claude", "event": "blocked",
        "at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "cwd": "/work/proj", "pid": 7777,
        "detail": {"tool": "AskUserQuestion",
                   "request": {"kind": "question", "tool": "AskUserQuestion",
                               "question": "Pick a color?", "options": ["Red", "Green"]}},
    });
    let req = reqwest::Client::new()
        .post(format!("http://{}/api/sessions/beat", s.addr))
        .json(&beat);
    assert_eq!(send(req).await.0, 200);
    let blocked = || async {
        let url = format!("http://{}/api/sessions/live-status", s.addr);
        let (_, v, _) = send(reqwest::Client::new().get(url)).await;
        v["sessions"][0]["blocked"].clone()
    };
    let (_, v) = record(s.addr, "sess-1", &one_question()).await;
    let id = v["id"].as_str().unwrap().to_string();
    assert_eq!(answer(s.addr, &id, &["Green"], None).await.0, 202);
    assert_eq!(blocked().await, true, "the hook has not asked for it yet");
    let (_, p) = poll(s.addr, &id, "sess-1").await;
    assert_eq!(p["state"], "answered", "{p}");
    assert_eq!(blocked().await, false);
}

/// The daemon that held the question is gone, and the person may have answered in
/// the terminal since: it is not offered any more, before anybody touches it.
#[tokio::test]
async fn a_question_left_by_a_restart_is_ended_at_boot() {
    let seeded = std::sync::Mutex::new(String::new());
    let s = boot_with(on(), |paths| {
        let actor = kb_core::dispatch::Actor {
            kind: kb_core::dispatch::FromKind::Session,
            id: "claude-left".into(),
            harness: "claude".into(),
            strength: kb_core::dispatch::Strength::Claimed,
        };
        let mut row =
            kb_core::dispatch::NewRow::new(chrono::Utc::now().timestamp(), Kind::Ask, actor);
        let args = r#"[{"header":"Colour","question":"Which colour?","options":["red","blue"]}]"#;
        row.answers = Some(kb_core::dispatch::NewAnswers {
            tool: "AskUserQuestion",
            args_raw: args,
            question: Some("Which colour?"),
        });
        row.consent = kb_core::dispatch::Consent::Free;
        let ledger = DispatchLedger::open(paths).unwrap();
        *seeded.lock().unwrap() = ledger.append(row).unwrap().id;
    })
    .await;
    let id = seeded.into_inner().unwrap();
    for _ in 0..200 {
        if state_of(&s.paths, &id) == "expired" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(state_of(&s.paths, &id), "expired");
    // A new one is not touched.
    let (status, new) = record(s.addr, "claude-left", &one_question()).await;
    assert_eq!(status, 200, "{new}");
    let new = new["id"].as_str().unwrap();
    assert_eq!(poll(s.addr, new, "claude-left").await.1["state"], "pending");
}
