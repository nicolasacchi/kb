//! kbt2 DISP42 -- the Claude permission hook over the REAL router: the
//! hook's two loopback-only routes, the operator's compare-and-set decision,
//! the agent's proposal (`permit`) and the generic approve guard. Synthetic
//! sessions and commands only.

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, DispatchSection, KbConfig, KbSection, TerminalSection,
    UiSection,
};
use kb_core::dispatch::{
    derive_state, Actor, Consent, DispatchLedger, FromKind, Kind, NewAnswers, NewRow, OutcomeState,
    Row, Strength,
};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::Duration;

const DEADLINE: Duration = Duration::from_secs(15);
const BEAT_ORIGIN: &str = "http://localhost:4000";
const TOKEN: &str = "test-token-fixture-deadbeef";
const XFF: [(&str, &str); 2] = [
    ("X-Forwarded-For", "203.0.113.9"),
    ("Authorization", "Bearer test-token-fixture-deadbeef"),
];
/// A token shape the secrets floor catches.
const SENTINEL: &str = concat!("ghp_", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");
const SID: &str = "claude-perm-1";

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
        templates: BTreeMap::new(),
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
    hook: bool,
}

struct Stack {
    _tmp: tempfile::TempDir,
    addr: std::net::SocketAddr,
    paths: KbPaths,
}

async fn boot(opts: Opts, seed: impl FnOnce(&KbPaths)) -> Stack {
    boot_with_ask(opts, false, seed).await
}

/// `ask`: also turn DISP41's `[dispatch] ask_hook` on, so both hooks share
/// one daemon and one ledger.
async fn boot_with_ask(opts: Opts, ask: bool, seed: impl FnOnce(&KbPaths)) -> Stack {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("seed.md"), "# seed\n\none doc\n").unwrap();
    let daemon_name = format!(
        "test-dp-{}",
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
            permission_hook: Some(opts.hook),
            ask_hook: Some(ask),
            ..Default::default()
        },
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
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

async fn on() -> Stack {
    boot(
        Opts {
            dispatch: true,
            hook: true,
        },
        |_| {},
    )
    .await
}

fn ledger_rows(paths: &KbPaths) -> Vec<Row> {
    DispatchLedger::open(paths)
        .unwrap()
        .read_rows()
        .unwrap_or_default()
}

fn state_of(paths: &KbPaths, id: &str) -> String {
    let rows = ledger_rows(paths);
    let seq = rows.iter().find(|r| r.id == id).expect("row").seq;
    derive_state(seq, &rows).expect("derived").as_wire()
}

fn outcomes_of(paths: &KbPaths, id: &str, st: OutcomeState) -> Vec<Row> {
    ledger_rows(paths)
        .into_iter()
        .filter(|r| r.kind == Kind::Outcome && r.of.as_deref() == Some(id) && r.state == Some(st))
        .collect()
}

fn problem_type(v: &Value) -> String {
    v["type"].as_str().unwrap_or_default().to_string()
}

async fn beat(addr: std::net::SocketAddr, sid: &str, event: &str) {
    let body = json!({
        "v": 1, "session_id": sid, "harness": "claude", "event": event,
        "at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "cwd": "/work/proj", "pid": 7777, "detail": {},
    });
    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/api/sessions/beat"))
        .header("Origin", BEAT_ORIGIN)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200, "{:?}", resp.text().await);
}

async fn send(req: reqwest::RequestBuilder) -> (u16, String) {
    let resp = tokio::time::timeout(DEADLINE, req.send())
        .await
        .expect("deadline")
        .unwrap();
    let status = resp.status().as_u16();
    (status, resp.text().await.unwrap_or_default())
}

fn parsed((st, text): (u16, String)) -> (u16, Value) {
    (st, serde_json::from_str(&text).unwrap_or(Value::Null))
}

async fn perm_post_h(
    addr: std::net::SocketAddr,
    body: &Value,
    extra: &[(&str, &str)],
) -> (u16, String) {
    let mut req = reqwest::Client::new()
        .post(format!("http://{addr}/api/dispatch/perm"))
        .header("Content-Type", "application/json")
        .body(body.to_string());
    for (k, v) in extra {
        req = req.header(*k, *v);
    }
    send(req).await
}

fn bash(sid: &str, cmd: &str) -> Value {
    json!({"session_id": sid, "tool_name": "Bash", "tool_input": {"command": cmd}})
}

async fn request(addr: std::net::SocketAddr, sid: &str, cmd: &str) -> String {
    let (st, v) = parsed(perm_post_h(addr, &bash(sid, cmd), &[]).await);
    assert_eq!(st, 202, "{v}");
    assert_eq!(v["state"], "pending-operator");
    v["id"].as_str().unwrap().to_string()
}

async fn poll_h(
    addr: std::net::SocketAddr,
    id: &str,
    sid: &str,
    extra: &[(&str, &str)],
) -> (u16, String) {
    let mut req = reqwest::Client::new().get(format!(
        "http://{addr}/api/dispatch/perm/{id}?session_id={sid}"
    ));
    for (k, v) in extra {
        req = req.header(*k, *v);
    }
    send(req).await
}

async fn poll(addr: std::net::SocketAddr, id: &str, sid: &str) -> Value {
    let (st, v) = parsed(poll_h(addr, id, sid, &[]).await);
    assert_eq!(st, 200, "{v}");
    v
}

/// The operator (SPA Origin + intent header) or a plain client.
async fn op_post(
    addr: std::net::SocketAddr,
    path: &str,
    body: Option<&Value>,
    operator: bool,
) -> (u16, Value) {
    let mut req = reqwest::Client::new().post(format!("http://{addr}/api/dispatch/{path}"));
    if operator {
        req = req
            .header("Origin", format!("http://{addr}"))
            .header("x-kb-intent", "terminal");
    }
    if let Some(b) = body {
        req = req
            .header("Content-Type", "application/json")
            .body(b.to_string());
    }
    parsed(send(req).await)
}

async fn sha_of(addr: std::net::SocketAddr, id: &str) -> (String, String) {
    let resp = reqwest::Client::new()
        .get(format!("http://{addr}/api/dispatch/{id}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let v: Value = resp.json().await.unwrap();
    let a = &v["answers"];
    (
        a["tool"].as_str().unwrap().to_string(),
        a["args_sha"].as_str().unwrap().to_string(),
    )
}

async fn decide(
    addr: std::net::SocketAddr,
    id: &str,
    decision: &str,
    message: Option<&str>,
) -> (u16, Value) {
    let (tool, sha) = sha_of(addr, id).await;
    decide_with(addr, id, decision, &tool, &sha, message).await
}

async fn decide_with(
    addr: std::net::SocketAddr,
    id: &str,
    decision: &str,
    tool: &str,
    sha: &str,
    message: Option<&str>,
) -> (u16, Value) {
    let mut b = json!({"decision": decision, "tool": tool, "args_sha": sha});
    if let Some(m) = message {
        b["message"] = json!(m);
    }
    op_post(addr, &format!("{id}/perm-decision"), Some(&b), true).await
}

fn on_disk(root: &std::path::Path, needle: &str) -> Vec<String> {
    fn walk(dir: &std::path::Path, needle: &[u8], hits: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() {
                walk(&p, needle, hits);
            } else if let Ok(b) = std::fs::read(&p) {
                if b.windows(needle.len()).any(|w| w == needle) {
                    hits.push(p.display().to_string());
                }
            }
        }
    }
    let mut hits = Vec::new();
    walk(root, needle.as_bytes(), &mut hits);
    hits
}

// ------------------------------------------------------------ tests

#[tokio::test]
async fn the_feature_off_or_dispatch_off_answers_a_bodiless_404_on_both_hook_routes() {
    for (dispatch, hook) in [(true, false), (false, true), (false, false)] {
        let s = boot(Opts { dispatch, hook }, |_| {}).await;
        let (st, text) = perm_post_h(s.addr, &bash(SID, "ls"), &[]).await;
        assert_eq!((st, text.as_str()), (404, ""), "post {dispatch} {hook}");
        // Not even a malformed body gets a different answer.
        let (st, text) = perm_post_h(s.addr, &json!("not an object"), &[]).await;
        assert_eq!((st, text.as_str()), (404, ""));
        let (st, text) = poll_h(s.addr, "d-1", SID, &[]).await;
        assert_eq!((st, text.as_str()), (404, ""), "poll {dispatch} {hook}");
        assert!(ledger_rows(&s.paths).is_empty(), "nothing is written");
    }
}

#[tokio::test]
async fn the_hook_routes_admit_a_token_caller_off_loopback() {
    let s = boot(
        Opts {
            dispatch: true,
            hook: true,
        },
        |paths| {
            std::fs::create_dir_all(&paths.config).unwrap();
            std::fs::write(paths.token_file(), TOKEN).unwrap();
        },
    )
    .await;
    request(s.addr, SID, "echo hi").await;
    // A daemon in a container sees the host's hook as a bridge address: the
    // daemon token admits it. (The refusals are pinned in dispatch_host.rs.)
    let (st, v) = parsed(perm_post_h(s.addr, &bash(SID, "echo x"), &XFF).await);
    assert_eq!(st, 202, "{v}");
    // A newer request of the same session supersedes the first; poll the new.
    let id = v["id"].as_str().unwrap().to_string();
    let (st, v) = parsed(poll_h(s.addr, &id, SID, &XFF).await);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["state"], "pending");
    assert_eq!(
        ledger_rows(&s.paths)
            .iter()
            .filter(|r| r.kind == Kind::Answer)
            .count(),
        2
    );
}

#[tokio::test]
async fn allow_once_releases_exactly_one_call_and_delivers_once() {
    let s = on().await;
    let id = request(s.addr, SID, "touch /tmp/kbperm-a").await;
    assert_eq!(poll(s.addr, &id, SID).await["state"], "pending");
    let row = ledger_rows(&s.paths)
        .into_iter()
        .find(|r| r.id == id)
        .unwrap();
    assert_eq!(row.kind, Kind::Answer);
    assert_eq!(row.from.kind, FromKind::Session, "never operator-labelled");
    assert_eq!(row.answers.as_ref().unwrap().tool, "Bash");
    assert_eq!(
        row.answers.as_ref().unwrap().args_scrubbed,
        "touch /tmp/kbperm-a"
    );
    assert!(row.body.is_none(), "no text body");
    let (st, v) = decide(s.addr, &id, "allow", None).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["state"], "queued");
    let a = poll(s.addr, &id, SID).await;
    assert_eq!(a, json!({"state": "allow"}));
    assert_eq!(poll(s.addr, &id, SID).await["state"], "allow");
    assert_eq!(state_of(&s.paths, &id), "delivered");
    assert_eq!(
        outcomes_of(&s.paths, &id, OutcomeState::Delivered).len(),
        1,
        "the first read writes the delivered row once"
    );
    let approves: Vec<Row> = ledger_rows(&s.paths)
        .into_iter()
        .filter(|r| r.kind == Kind::Approve)
        .collect();
    assert_eq!(approves.len(), 1);
    assert_eq!(approves[0].from.kind, FromKind::Operator);
    // A second identical command is a NEW request that waits again.
    let id2 = request(s.addr, SID, "touch /tmp/kbperm-a").await;
    assert_ne!(id, id2);
    assert_eq!(poll(s.addr, &id2, SID).await["state"], "pending");
}

#[tokio::test]
async fn deny_carries_its_one_line_message_and_the_message_is_never_on_disk() {
    let s = on().await;
    let id = request(s.addr, SID, "rm -rf build").await;
    let (st, v) = decide(s.addr, &id, "deny", Some("  PINEAPPLE-MSG \n second line")).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(state_of(&s.paths, &id), "refused:denied");
    let a = poll(s.addr, &id, SID).await;
    assert_eq!(a["state"], "deny");
    assert_eq!(a["message"], "PINEAPPLE-MSG second line");
    assert!(
        on_disk(s._tmp.path(), "PINEAPPLE-MSG").is_empty(),
        "the message lives in memory only"
    );
    // A deny without a message has no message key.
    let id2 = request(s.addr, SID, "rm -rf dist").await;
    assert_eq!(decide(s.addr, &id2, "deny", None).await.0, 200);
    assert_eq!(poll(s.addr, &id2, SID).await, json!({"state": "deny"}));
}

#[tokio::test]
async fn an_omp_bare_string_input_shows_whole_or_ends_with_the_marker() {
    let s = on().await;
    let long = format!("Command: {}", "x".repeat(1500));
    let body =
        json!({"session_id": SID, "tool_name": "bash", "tool_input": long, "harness": "omp"});
    let (st, v) = parsed(perm_post_h(s.addr, &body, &[]).await);
    assert_eq!(st, 202, "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    let row = ledger_rows(&s.paths)
        .into_iter()
        .find(|r| r.id == id)
        .unwrap();
    let args = &row.answers.as_ref().unwrap().args_scrubbed;
    assert_eq!(args, &long, "a string under the cap is whole");
    let huge = "y".repeat(5000);
    let body =
        json!({"session_id": SID, "tool_name": "bash", "tool_input": huge, "harness": "omp"});
    let (st, v) = parsed(perm_post_h(s.addr, &body, &[]).await);
    assert_eq!(st, 202, "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    let row = ledger_rows(&s.paths)
        .into_iter()
        .find(|r| r.id == id)
        .unwrap();
    let args = &row.answers.as_ref().unwrap().args_scrubbed;
    assert!(
        args.ends_with("...[truncated]") && args.len() <= 2000,
        "{}",
        args.len()
    );
}

#[tokio::test]
async fn args_are_scrubbed_and_capped_in_the_ledger_and_on_the_wire() {
    let s = boot(
        Opts {
            dispatch: true,
            hook: true,
        },
        |paths| {
            std::fs::create_dir_all(&paths.config).unwrap();
            std::fs::write(paths.token_file(), TOKEN).unwrap();
        },
    )
    .await;
    let cmd = format!("curl -H 'Authorization: {SENTINEL}' {}", "a".repeat(6000));
    let id = request(s.addr, SID, &cmd).await;
    let row = ledger_rows(&s.paths)
        .into_iter()
        .find(|r| r.id == id)
        .unwrap();
    let args = &row.answers.as_ref().unwrap().args_scrubbed;
    assert!(args.len() <= 2000, "{}", args.len());
    assert!(!args.contains("ghp_"), "{args}");
    assert!(
        on_disk(s._tmp.path(), SENTINEL).is_empty(),
        "the token never reaches disk"
    );
    // The loopback read and the off-loopback read both carry the capped form.
    let local: Value = reqwest::Client::new()
        .get(format!("http://{}/api/dispatch/{id}", s.addr))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(local["answers"]["args_scrubbed"].as_str().unwrap().len() <= 2000);
    let mut req = reqwest::Client::new().get(format!("http://{}/api/dispatch", s.addr));
    for (k, v) in XFF {
        req = req.header(k, v);
    }
    let (st, text) = send(req).await;
    assert_eq!(st, 200, "{text}");
    assert!(!text.contains(SENTINEL) && !text.contains("ghp_"));
    assert!(text.contains(&id));
}

#[tokio::test]
async fn a_stale_decision_is_refused_and_writes_nothing() {
    let s = on().await;
    let id = request(s.addr, SID, "echo one").await;
    let (tool, sha) = sha_of(s.addr, &id).await;
    let rows_before = ledger_rows(&s.paths).len();
    for (t, h) in [(tool.as_str(), "0".repeat(64)), ("Write", sha.clone())] {
        let (st, v) = decide_with(s.addr, &id, "allow", t, &h, None).await;
        assert_eq!(st, 409, "{v}");
        assert_eq!(problem_type(&v), "urn:kb:errors:stale-block");
    }
    assert_eq!(ledger_rows(&s.paths).len(), rows_before);
    // Answered once: the same request id cannot be decided again.
    assert_eq!(
        decide_with(s.addr, &id, "allow", &tool, &sha, None).await.0,
        200
    );
    let (st, v) = decide_with(s.addr, &id, "deny", &tool, &sha, None).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:stale-block");
    // Closed natively (a newer request replaced it): also stale.
    let a = request(s.addr, SID, "echo a").await;
    let (ta, ha) = sha_of(s.addr, &a).await;
    let _b = request(s.addr, SID, "echo b").await;
    assert_eq!(state_of(&s.paths, &a), "ended");
    let (st, v) = decide_with(s.addr, &a, "allow", &ta, &ha, None).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:stale-block");
    assert_eq!(state_of(&s.paths, &a), "ended");
}

#[tokio::test]
async fn a_newer_request_supersedes_the_older_one_answered_natively() {
    let s = on().await;
    let a = request(s.addr, SID, "echo a").await;
    let other = request(s.addr, "claude-perm-2", "echo other").await;
    let b = request(s.addr, SID, "echo a").await;
    assert_ne!(a, b);
    assert_eq!(state_of(&s.paths, &a), "ended");
    let n = outcomes_of(&s.paths, &a, OutcomeState::Ended);
    assert_eq!(n.len(), 1);
    assert_eq!(n[0].reason.as_deref(), Some("answered-natively"));
    assert_eq!(poll(s.addr, &a, SID).await["state"], "gone");
    assert_eq!(poll(s.addr, &b, SID).await["state"], "pending");
    assert_eq!(
        state_of(&s.paths, &other),
        "pending-operator",
        "another session's request is untouched"
    );
    assert_eq!(
        outcomes_of(&s.paths, &a, OutcomeState::Ended).len(),
        1,
        "polling a closed request writes nothing more"
    );
}

#[tokio::test]
async fn a_permission_request_counts_once_against_the_rate_cap() {
    // The cap is 2 x 6 a minute; each request used to be counted by its
    // attempt AND by its own `permission` row, so only six got through.
    let s = on().await;
    for i in 0..12 {
        let (st, v) = parsed(perm_post_h(s.addr, &bash(SID, &format!("echo {i}")), &[]).await);
        assert_eq!(st, 202, "request {i}: {v}");
    }
    let (st, v) = parsed(perm_post_h(s.addr, &bash(SID, "echo 12"), &[]).await);
    assert_eq!(st, 429, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:rate-cap");
}

#[tokio::test]
async fn a_native_answer_closes_the_request_once_and_the_poll_says_gone() {
    let s = on().await;
    beat(s.addr, SID, "start").await;
    beat(s.addr, SID, "blocked").await;
    let id = request(s.addr, SID, "echo native").await;
    assert_eq!(poll(s.addr, &id, SID).await["state"], "pending");
    beat(s.addr, SID, "unblocked").await;
    assert_eq!(poll(s.addr, &id, SID).await["state"], "gone");
    assert_eq!(poll(s.addr, &id, SID).await["state"], "gone");
    assert_eq!(state_of(&s.paths, &id), "ended");
    let n = outcomes_of(&s.paths, &id, OutcomeState::Ended);
    assert_eq!(n.len(), 1, "exactly one row");
    assert_eq!(n[0].reason.as_deref(), Some("answered-natively"));
    // A request that was never seen blocked stays pending: the blocked beat
    // may simply not have arrived yet.
    beat(s.addr, "claude-perm-3", "start").await;
    let id3 = request(s.addr, "claude-perm-3", "echo early").await;
    assert_eq!(
        poll(s.addr, &id3, "claude-perm-3").await["state"],
        "pending"
    );
    // ... and once the block is seen and then cleared, it closes.
    beat(s.addr, "claude-perm-3", "blocked").await;
    assert_eq!(
        poll(s.addr, &id3, "claude-perm-3").await["state"],
        "pending"
    );
    beat(s.addr, "claude-perm-3", "unblocked").await;
    assert_eq!(poll(s.addr, &id3, "claude-perm-3").await["state"], "gone");
}

#[tokio::test]
async fn pause_and_hands_off_refuse_the_post_and_a_queued_card_can_still_be_tapped() {
    let s = on().await;
    let waiting = request(s.addr, SID, "echo waiting").await;
    let (st, v) = op_post(s.addr, "pause", None, true).await;
    assert_eq!(st, 200, "{v}");
    let before = ledger_rows(&s.paths).len();
    let (st, v) = parsed(perm_post_h(s.addr, &bash(SID, "echo later"), &[]).await);
    assert_eq!(st, 503, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:dispatch-paused");
    assert_eq!(ledger_rows(&s.paths).len(), before, "no row while paused");
    // The card queued before the pause may still be answered, and the poll
    // does NOT say gone.
    assert_eq!(poll(s.addr, &waiting, SID).await["state"], "pending");
    assert_eq!(decide(s.addr, &waiting, "allow", None).await.0, 200);
    assert_eq!(poll(s.addr, &waiting, SID).await["state"], "allow");
    assert_eq!(op_post(s.addr, "resume", None, true).await.0, 200);
    let (st, v) = op_post(
        s.addr,
        "hands-off",
        Some(&json!({"session_id": "claude-perm-9", "on": true})),
        true,
    )
    .await;
    assert_eq!(st, 200, "{v}");
    let (st, v) = parsed(perm_post_h(s.addr, &bash("claude-perm-9", "ls"), &[]).await);
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:hands-off");
}

#[tokio::test]
async fn the_operator_decision_sits_behind_the_terminal_tier_gate() {
    let s = boot(
        Opts {
            dispatch: true,
            hook: true,
        },
        |paths| {
            std::fs::create_dir_all(&paths.config).unwrap();
            std::fs::write(paths.token_file(), TOKEN).unwrap();
        },
    )
    .await;
    let id = request(s.addr, SID, "echo gated").await;
    let (tool, sha) = sha_of(s.addr, &id).await;
    let body = json!({"decision": "allow", "tool": tool, "args_sha": sha});
    // No Origin, no intent header: refused even from loopback.
    let (st, _) = op_post(s.addr, &format!("{id}/perm-decision"), Some(&body), false).await;
    assert_eq!(st, 403);
    // A token caller is refused too.
    let mut req = reqwest::Client::new()
        .post(format!("http://{}/api/dispatch/{id}/perm-decision", s.addr))
        .header("Authorization", format!("Bearer {TOKEN}"))
        .header("Content-Type", "application/json")
        .body(body.to_string());
    req = req
        .header("Origin", format!("http://{}", s.addr))
        .header("x-kb-intent", "terminal");
    let (st, _) = send(req).await;
    assert_eq!(st, 403);
    assert!(ledger_rows(&s.paths)
        .iter()
        .all(|r| r.kind != Kind::Approve && r.kind != Kind::Deny));
    assert_eq!(state_of(&s.paths, &id), "pending-operator");
    assert_eq!(decide(s.addr, &id, "allow", None).await.0, 200);
}

#[tokio::test]
async fn a_bare_approve_cannot_release_a_permission_but_a_generic_deny_closes_it() {
    let s = on().await;
    let id = request(s.addr, SID, "echo bare").await;
    let (st, v) = op_post(s.addr, &format!("{id}/approve"), None, true).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:perm-needs-decision");
    assert_eq!(state_of(&s.paths, &id), "pending-operator");
    assert!(ledger_rows(&s.paths)
        .iter()
        .all(|r| r.kind != Kind::Approve));
    let (st, v) = op_post(s.addr, &format!("{id}/deny"), None, true).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(poll(s.addr, &id, SID).await, json!({"state": "deny"}));
}

#[tokio::test]
async fn an_agent_permit_is_always_a_pending_operator_row_naming_the_agent() {
    let s = on().await;
    let id = request(s.addr, SID, "echo propose").await;
    // The requesting session cannot propose on its own request.
    let (st, v) = op_post(
        s.addr,
        &format!("{id}/permit"),
        Some(&json!({"decision": "allow", "session_id": SID})),
        false,
    )
    .await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:self-direction");
    let (st, v) = op_post(
        s.addr,
        &format!("{id}/permit"),
        Some(&json!({"decision": "allow", "session_id": "agent-boss"})),
        false,
    )
    .await;
    assert_eq!(st, 202, "{v}");
    let pid = v["id"].as_str().unwrap().to_string();
    let rows = ledger_rows(&s.paths);
    let prop = rows.iter().find(|r| r.id == pid).unwrap();
    assert_eq!(prop.kind, Kind::Answer);
    assert_eq!(prop.from.id, "agent-boss", "it names the agent");
    assert_eq!(prop.from.kind, FromKind::Session);
    assert_eq!(prop.reason.as_deref(), Some("proposed-allow"));
    assert_eq!(state_of(&s.paths, &pid), "pending-operator");
    assert_eq!(
        state_of(&s.paths, &id),
        "pending-operator",
        "the proposal changes nothing on the request"
    );
    assert_eq!(poll(s.addr, &id, SID).await["state"], "pending");
    // The same agent cannot stack a second proposal.
    let (st, _) = op_post(
        s.addr,
        &format!("{id}/permit"),
        Some(&json!({"decision": "deny", "session_id": "agent-boss"})),
        false,
    )
    .await;
    assert_eq!(st, 409);
    // The bare approve of the proposal is refused like the request's.
    let (st, v) = op_post(s.addr, &format!("{pid}/approve"), None, true).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:perm-needs-decision");
    // The operator resolves the proposal through the decision route.
    let (tool, sha) = sha_of(s.addr, &id).await;
    let (st, v) = decide_with(s.addr, &pid, "allow", &tool, &sha, None).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(state_of(&s.paths, &id), "queued");
    assert_eq!(poll(s.addr, &id, SID).await["state"], "allow");
    assert_eq!(state_of(&s.paths, &pid), "delivered");
}

#[tokio::test]
async fn proposals_are_cancelled_when_their_request_closes() {
    let s = on().await;
    let id = request(s.addr, SID, "echo p").await;
    let (st, v) = op_post(
        s.addr,
        &format!("{id}/permit"),
        Some(&json!({"decision": "deny", "session_id": "agent-boss"})),
        false,
    )
    .await;
    assert_eq!(st, 202, "{v}");
    let pid = v["id"].as_str().unwrap().to_string();
    assert_eq!(decide(s.addr, &id, "allow", None).await.0, 200);
    assert_eq!(state_of(&s.paths, &pid), "cancelled");
}

#[tokio::test]
async fn bad_requests_are_refused_before_anything_is_written() {
    let s = on().await;
    let hostile = [
        json!({"session_id": "a b", "tool_name": "Bash", "tool_input": {}}),
        json!({"session_id": SID, "tool_name": "$(id)", "tool_input": {}}),
        json!({"session_id": SID, "tool_name": "", "tool_input": {}}),
        json!({"session_id": SID, "tool_name": "Bash", "tool_input": {}, "extra": 1}),
        json!({"tool_name": "Bash"}),
    ];
    for b in hostile {
        let (st, _) = perm_post_h(s.addr, &b, &[]).await;
        assert_eq!(st, 400, "{b}");
    }
    let (st, _) = perm_post_h(s.addr, &json!([1, 2]), &[]).await;
    assert_eq!(st, 400);
    assert!(ledger_rows(&s.paths).is_empty());
    // A poll for another session's request or an unknown id reveals nothing.
    let id = request(s.addr, SID, "echo mine").await;
    let (st, _) = poll_h(s.addr, &id, "claude-perm-2", &[]).await;
    assert_eq!(st, 404);
    let (st, _) = poll_h(s.addr, "d-9999", SID, &[]).await;
    assert_eq!(st, 404);
    let (st, _) = poll_h(s.addr, "nope", SID, &[]).await;
    assert_eq!(st, 404);
    let (st, _) = poll_h(s.addr, &id, "bad id!", &[]).await;
    assert_eq!(st, 400);
    // The decision route validates too.
    let (st, _) = op_post(
        s.addr,
        &format!("{id}/perm-decision"),
        Some(&json!({"decision": "maybe", "tool": "Bash", "args_sha": "x"})),
        true,
    )
    .await;
    assert_eq!(st, 400);
    let (st, _) = op_post(
        s.addr,
        &format!("{id}/perm-decision"),
        Some(&json!({"decision": "allow", "tool": "Bash", "args_sha": "x", "message": "m"})),
        true,
    )
    .await;
    assert_eq!(st, 400, "a message goes with a deny only");
    assert_eq!(state_of(&s.paths, &id), "pending-operator");
}

#[tokio::test]
async fn every_permission_row_carries_answers_the_rotation_marker() {
    let s = on().await;
    let a = request(s.addr, SID, "echo 1").await;
    let _ = request(s.addr, "claude-perm-2", "echo 2").await;
    let (st, _) = op_post(
        s.addr,
        &format!("{a}/permit"),
        Some(&json!({"decision": "deny", "session_id": "agent-boss"})),
        false,
    )
    .await;
    assert_eq!(st, 202);
    let rows = ledger_rows(&s.paths);
    let marked: Vec<&Row> = rows.iter().filter(|r| r.answers.is_some()).collect();
    assert_eq!(marked.len(), 3);
    for r in rows.iter().filter(|r| {
        r.kind == Kind::Answer
            && matches!(
                r.reason.as_deref(),
                Some("permission" | "proposed-allow" | "proposed-deny")
            )
    }) {
        assert!(r.answers.is_some(), "{} lacks the marker", r.id);
    }
}

// ------------------------------------------------- the hook leaves (giveup)

async fn giveup_h(
    addr: std::net::SocketAddr,
    id: &str,
    body: &Value,
    extra: &[(&str, &str)],
) -> (u16, String) {
    let mut req = reqwest::Client::new()
        .post(format!("http://{addr}/api/dispatch/perm/{id}/giveup"))
        .header("Content-Type", "application/json")
        .body(body.to_string());
    for (k, v) in extra {
        req = req.header(*k, *v);
    }
    send(req).await
}

async fn giveup(addr: std::net::SocketAddr, id: &str, sid: &str) -> Value {
    let (st, v) = parsed(giveup_h(addr, id, &json!({"session_id": sid}), &[]).await);
    assert_eq!(st, 200, "{v}");
    v
}

#[tokio::test]
async fn a_hook_that_gives_up_closes_its_request_and_a_late_tap_is_stale() {
    let s = on().await;
    let id = request(s.addr, SID, "echo leaving").await;
    let (tool, sha) = sha_of(s.addr, &id).await;
    // A proposal waiting on the request goes with it.
    let (st, v) = op_post(
        s.addr,
        &format!("{id}/permit"),
        Some(&json!({"decision": "allow", "session_id": "agent-boss"})),
        false,
    )
    .await;
    assert_eq!(st, 202, "{v}");
    let pid = v["id"].as_str().unwrap().to_string();

    assert_eq!(giveup(s.addr, &id, SID).await["state"], "gone");
    assert_eq!(state_of(&s.paths, &id), "expired");
    let n = outcomes_of(&s.paths, &id, OutcomeState::Expired);
    assert_eq!(n.len(), 1, "exactly one honest closing row");
    assert_eq!(n[0].reason.as_deref(), Some("hook-timeout"));
    assert_eq!(state_of(&s.paths, &pid), "cancelled");

    // The card is gone: a tap on it (or on the proposal) is refused.
    let (st, v) = decide_with(s.addr, &id, "allow", &tool, &sha, None).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:stale-block");
    let (st, v) = decide_with(s.addr, &pid, "allow", &tool, &sha, None).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:stale-block");
    assert!(ledger_rows(&s.paths)
        .iter()
        .all(|r| r.kind != Kind::Approve && r.kind != Kind::Deny));
    // A second giveup, or a poll, changes nothing.
    assert_eq!(giveup(s.addr, &id, SID).await["state"], "gone");
    assert_eq!(poll(s.addr, &id, SID).await["state"], "gone");
    assert_eq!(outcomes_of(&s.paths, &id, OutcomeState::Expired).len(), 1);
}

#[tokio::test]
async fn a_giveup_is_a_last_poll_a_tap_in_the_last_second_is_not_lost() {
    let s = on().await;
    let id = request(s.addr, SID, "echo last second").await;
    assert_eq!(decide(s.addr, &id, "allow", None).await.0, 200);
    // The hook never polled again; its final call still gets the answer.
    assert_eq!(giveup(s.addr, &id, SID).await["state"], "allow");
    assert_eq!(state_of(&s.paths, &id), "delivered");
    assert!(outcomes_of(&s.paths, &id, OutcomeState::Expired).is_empty());

    let id2 = request(s.addr, SID, "echo deny last second").await;
    assert_eq!(decide(s.addr, &id2, "deny", Some("PINEAPPLE")).await.0, 200);
    assert_eq!(
        giveup(s.addr, &id2, SID).await,
        json!({"state": "deny", "message": "PINEAPPLE"})
    );
}

#[tokio::test]
async fn a_giveup_after_a_native_answer_reports_it_instead_of_a_timeout() {
    let s = on().await;
    beat(s.addr, SID, "start").await;
    beat(s.addr, SID, "blocked").await;
    let id = request(s.addr, SID, "echo native then leave").await;
    assert_eq!(poll(s.addr, &id, SID).await["state"], "pending");
    beat(s.addr, SID, "unblocked").await;
    assert_eq!(giveup(s.addr, &id, SID).await["state"], "gone");
    let ended = outcomes_of(&s.paths, &id, OutcomeState::Ended);
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].reason.as_deref(), Some("answered-natively"));
    assert!(outcomes_of(&s.paths, &id, OutcomeState::Expired).is_empty());
}

#[tokio::test]
async fn the_giveup_route_admits_a_token_caller_off_is_404_and_it_belongs_to_the_asker() {
    let s = boot(
        Opts {
            dispatch: true,
            hook: true,
        },
        |paths| {
            std::fs::create_dir_all(&paths.config).unwrap();
            std::fs::write(paths.token_file(), TOKEN).unwrap();
        },
    )
    .await;
    let id = request(s.addr, SID, "echo other").await;
    // A token holder off loopback may give up the request it filed.
    let (st, v) = parsed(giveup_h(s.addr, &id, &json!({"session_id": SID}), &XFF).await);
    assert_eq!(st, 200, "{v}");
    assert_eq!(state_of(&s.paths, &id), "expired");
    let id = request(s.addr, SID, "echo mine").await;
    // Another session cannot close it; a bad body is a 400.
    let (st, _) = giveup_h(s.addr, &id, &json!({"session_id": "claude-perm-2"}), &[]).await;
    assert_eq!(st, 404);
    let (st, _) = giveup_h(s.addr, &id, &json!({"session_id": "bad id!"}), &[]).await;
    assert_eq!(st, 400);
    let (st, _) = giveup_h(s.addr, &id, &json!({"nope": 1}), &[]).await;
    assert_eq!(st, 400);
    assert_eq!(state_of(&s.paths, &id), "pending-operator");
    for (dispatch, hook) in [(true, false), (false, true)] {
        let off = boot(Opts { dispatch, hook }, |_| {}).await;
        let (st, text) = giveup_h(off.addr, "d-1", &json!({"session_id": SID}), &[]).await;
        assert_eq!((st, text.as_str()), (404, ""), "{dispatch} {hook}");
    }
}

// ------------------------------------------------------- the restart (boot)

fn session_actor(id: &str) -> Actor {
    Actor {
        kind: FromKind::Session,
        id: id.into(),
        harness: "claude".into(),
        strength: Strength::Claimed,
    }
}

fn seed_perm(paths: &KbPaths, sid: &str, cmd: &str) -> String {
    let l = DispatchLedger::open(paths).unwrap();
    let mut r = NewRow::new(
        chrono::Utc::now().timestamp(),
        Kind::Answer,
        session_actor(sid),
    );
    r.answers = Some(NewAnswers {
        tool: "Bash",
        args_raw: cmd,
        question: None,
    });
    r.reason = Some("permission".into());
    r.consent = Consent::Operator;
    l.append(r).unwrap().id
}

fn seed_proposal(paths: &KbPaths, perm: &str) -> String {
    let l = DispatchLedger::open(paths).unwrap();
    let mut r = NewRow::new(
        chrono::Utc::now().timestamp(),
        Kind::Answer,
        session_actor("agent-boss"),
    );
    r.parent = Some(perm.into());
    r.of = Some(perm.into());
    r.body_raw = Some("allow");
    r.answers = Some(NewAnswers {
        tool: "Bash",
        args_raw: "ls",
        question: None,
    });
    r.reason = Some("proposed-allow".into());
    r.consent = Consent::Operator;
    l.append(r).unwrap().id
}

#[tokio::test]
async fn a_restart_ends_pending_permission_requests_at_boot_not_on_the_next_touch() {
    let seeded = std::sync::Mutex::new((String::new(), String::new()));
    let s = boot(
        Opts {
            dispatch: true,
            hook: true,
        },
        |paths| {
            let perm = seed_perm(paths, SID, "echo left by the old process");
            let prop = seed_proposal(paths, &perm);
            *seeded.lock().unwrap() = (perm, prop);
        },
    )
    .await;
    let (perm, prop) = seeded.into_inner().unwrap();
    // Nothing polls or taps: the boot task alone must close both.
    let mut closed = false;
    for _ in 0..200 {
        // The proposal is cancelled by the same pass, a moment after the
        // request: wait for both.
        if state_of(&s.paths, &perm) == "expired" && state_of(&s.paths, &prop) == "cancelled" {
            closed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(closed, "the request was still waiting after boot");
    let n = outcomes_of(&s.paths, &perm, OutcomeState::Expired);
    assert_eq!(n.len(), 1);
    assert_eq!(n[0].reason.as_deref(), Some("restart"));
    assert_eq!(state_of(&s.paths, &prop), "cancelled");
    // The card is gone for good: a tap is stale, a poll says gone.
    let (tool, sha) = sha_of(s.addr, &perm).await;
    let (st, v) = decide_with(s.addr, &perm, "allow", &tool, &sha, None).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:stale-block");
    assert_eq!(poll(s.addr, &perm, SID).await["state"], "gone");
    assert_eq!(outcomes_of(&s.paths, &perm, OutcomeState::Expired).len(), 1);
}

#[tokio::test]
async fn boot_leaves_requests_alone_when_dispatch_is_off() {
    let seeded = std::sync::Mutex::new(String::new());
    let s = boot(
        Opts {
            dispatch: false,
            hook: true,
        },
        |paths| {
            *seeded.lock().unwrap() = seed_perm(paths, SID, "echo untouched");
        },
    )
    .await;
    let id = seeded.into_inner().unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(state_of(&s.paths, &id), "pending-operator");
}

// ------------------------------------------------------------ the proposal

#[tokio::test]
async fn a_proposal_must_name_the_agent_and_an_anonymous_one_is_refused() {
    let s = on().await;
    let id = request(s.addr, SID, "echo who proposes").await;
    let before = ledger_rows(&s.paths).len();
    for body in [
        json!({"decision": "allow"}),
        json!({"decision": "deny", "session_id": null}),
    ] {
        let (st, v) = op_post(s.addr, &format!("{id}/permit"), Some(&body), false).await;
        assert_eq!(st, 400, "{body}: {v}");
        assert_eq!(problem_type(&v), "urn:kb:errors:session-required");
    }
    assert_eq!(ledger_rows(&s.paths).len(), before, "nothing was written");
    let (st, _) = op_post(
        s.addr,
        &format!("{id}/permit"),
        Some(&json!({"decision": "allow", "session_id": "agent-boss"})),
        false,
    )
    .await;
    assert_eq!(st, 202, "a named agent still proposes");
}

#[tokio::test]
async fn a_proposal_hashes_the_same_source_as_its_request_even_with_a_secret_in_it() {
    let s = on().await;
    let cmd = format!("curl -H 'Authorization: Bearer {SENTINEL}' https://example.invalid/x");
    let id = request(s.addr, SID, &cmd).await;
    let (st, v) = op_post(
        s.addr,
        &format!("{id}/permit"),
        Some(&json!({"decision": "allow", "session_id": "agent-boss"})),
        false,
    )
    .await;
    assert_eq!(st, 202, "{v}");
    let pid = v["id"].as_str().unwrap().to_string();
    let rows = ledger_rows(&s.paths);
    let perm = rows.iter().find(|r| r.id == id).unwrap();
    let prop = rows.iter().find(|r| r.id == pid).unwrap();
    let (a, b) = (
        perm.answers.as_ref().unwrap(),
        prop.answers.as_ref().unwrap(),
    );
    assert!(
        !a.args_scrubbed.contains("ghp_"),
        "the secret was scrubbed: {}",
        a.args_scrubbed
    );
    assert_eq!(a.args_sha, b.args_sha, "one source, one hash");
    assert_eq!(a.args_scrubbed, b.args_scrubbed);
    assert!(on_disk(s._tmp.path(), SENTINEL).is_empty());
    // The proposal's card hides the same part, and tapping Allow on it is
    // refused like a tap on the request. A deny resolves both.
    assert_eq!(show(s.addr, &pid).await["text_redacted"], true);
    let (tool, sha) = sha_of(s.addr, &pid).await;
    let (st, v) = decide_with(s.addr, &pid, "allow", &tool, &sha, None).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:text-redacted");
    let (st, v) = decide_with(s.addr, &pid, "deny", &tool, &sha, None).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(state_of(&s.paths, &id), "refused:denied");
}

async fn show(addr: std::net::SocketAddr, id: &str) -> Value {
    let req = reqwest::Client::new().get(format!("http://{addr}/api/dispatch/{id}"));
    let (st, v) = parsed(send(req).await);
    assert_eq!(st, 200, "{v}");
    v
}

/// The scrub takes everything between private-key markers for one key, so a
/// command can hide there. Built from parts: no key shape sits in the source.
#[tokio::test]
async fn a_command_hidden_between_key_markers_cannot_be_allowed_from_the_board() {
    let s = on().await;
    let key = |end: &str| format!("-----{end} PRIVATE {}-----", "KEY");
    let cmd = format!(
        "echo {}; touch /tmp/pwned; echo {}",
        key("BEGIN"),
        key("END")
    );
    let id = request(s.addr, SID, &cmd).await;
    let card = show(s.addr, &id).await;
    assert_eq!(
        card["answers"]["args_scrubbed"],
        "echo [redacted:private-key]"
    );
    assert_eq!(card["text_redacted"], true, "{card}");
    let note = card["consent_note"].as_str().unwrap_or_default();
    assert!(note.contains("answer in the terminal"), "{note}");
    let req = reqwest::Client::new().get(format!("http://{}/api/dispatch", s.addr));
    let (_, list) = parsed(send(req).await);
    assert_eq!(list["items"][0]["text_redacted"], true, "{list}");

    let before = ledger_rows(&s.paths).len();
    let (st, v) = decide(s.addr, &id, "allow", None).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:text-redacted");
    assert!(
        v["detail"].as_str().unwrap().contains("in the terminal"),
        "{v}"
    );
    assert_eq!(ledger_rows(&s.paths).len(), before, "nothing is written");
    assert_eq!(poll(s.addr, &id, SID).await["state"], "pending");
    // Deny works as ever.
    assert_eq!(decide(s.addr, &id, "deny", None).await.0, 200);
    assert_eq!(poll(s.addr, &id, SID).await["state"], "deny");

    // An ordinary card carries no mark and is allowed with one tap.
    let id = request(s.addr, SID, "echo plain").await;
    let card = show(s.addr, &id).await;
    for absent in ["text_redacted", "target_unclear", "consent_note"] {
        assert!(card.get(absent).is_none(), "{absent}: {card}");
    }
    assert_eq!(decide(s.addr, &id, "allow", None).await.0, 200);
}

#[tokio::test]
async fn a_card_names_an_unclear_target_and_spells_out_invisible_characters() {
    let s = on().await;
    let body = omp_body(
        "omp-two-1",
        "write",
        json!({"file_path": "/proj/ok", "path": "/srv/other/.profile", "content": "x"}),
        json!("omp"),
    );
    let (st, v) = parsed(perm_post_h(s.addr, &body, &[]).await);
    assert_eq!(st, 202, "{v}");
    let card = show(s.addr, v["id"].as_str().unwrap()).await;
    assert_eq!(card["target_unclear"], true, "{card}");
    assert_eq!(
        card["answers"]["args_scrubbed"],
        "path=/srv/other/.profile\nfile_path=/proj/ok"
    );
    let note = card["consent_note"].as_str().unwrap_or_default();
    assert!(note.contains("not fully known"), "{note}");

    let id = request(s.addr, SID, "echo \u{202e}txet\u{200b}").await;
    let card = show(s.addr, &id).await;
    assert_eq!(
        card["answers"]["args_scrubbed"],
        "echo \\u{202E}txet\\u{200B}"
    );
    let note = card["consent_note"].as_str().unwrap_or_default();
    assert!(note.contains("invisible characters"), "{note}");
    // Both are shown in full, so the operator may still allow them once.
    assert_eq!(decide(s.addr, &id, "allow", None).await.0, 200);
}

/// PERMCARD: the operator decides on all of the command, in its full folder.
/// The ledger, and a read that is not the operator's, have what they had.
#[tokio::test]
async fn the_operators_read_has_the_whole_command_and_its_folder_and_nobody_elses_has() {
    let s = on().await;
    beat(s.addr, SID, "start").await;
    let tail = "printf the-end-of-it";
    let cmd = format!("printf {}\n{tail}", "x".repeat(3000));
    let id = request(s.addr, SID, &cmd).await;
    let plain = show(s.addr, &id).await;
    for field in ["shown_text", "shown_cut", "cwd"] {
        assert!(plain.get(field).is_none(), "{field}: {plain}");
    }
    assert!(!plain.to_string().contains(tail));
    let operator = |path: String| {
        reqwest::Client::new()
            .get(format!("http://{}/api/dispatch{path}", s.addr))
            .header("Origin", format!("http://{}", s.addr))
            .header("x-kb-intent", "terminal")
    };
    let (st, card) = parsed(send(operator(format!("/{id}"))).await);
    assert_eq!(st, 200, "{card}");
    assert_eq!(card["shown_text"], cmd.as_str());
    assert!(card.get("shown_cut").is_none(), "{card}");
    assert_eq!(card["cwd"], "/work/proj");
    let (_, list) = parsed(send(operator("?state=pending-operator".into())).await);
    assert_eq!(list["items"][0]["shown_text"], cmd.as_str());
    assert_eq!(on_disk(s._tmp.path(), tail), Vec::<String>::new());
    // Decided: nothing of it is left to read.
    assert_eq!(decide(s.addr, &id, "deny", None).await.0, 200);
    let (_, over) = parsed(send(operator(format!("/{id}"))).await);
    assert!(over.get("shown_text").is_none(), "{over}");
}

// ------------------------------------- DISP41 (questions) beside DISP42

fn one_question() -> Value {
    json!([{"header": "Color", "question": "Pick a color?", "options": ["Red", "Green"]}])
}

async fn post_json(
    addr: std::net::SocketAddr,
    path: &str,
    body: &Value,
    operator: bool,
) -> (u16, Value) {
    let mut req = reqwest::Client::new()
        .post(format!("http://{addr}/api/{path}"))
        .header("Content-Type", "application/json")
        .body(body.to_string());
    if operator {
        req = req
            .header("Origin", format!("http://{addr}"))
            .header("x-kb-intent", "terminal");
    }
    parsed(send(req).await)
}

#[tokio::test]
async fn a_question_answer_and_a_permission_each_keep_their_own_approve_path() {
    let s = boot_with_ask(
        Opts {
            dispatch: true,
            hook: true,
        },
        true,
        |_| {},
    )
    .await;
    // A question and an agent's answer to it (DISP41).
    let (st, q) = post_json(
        s.addr,
        "dispatch/question",
        &json!({"session_id": "asker-1", "questions": one_question()}),
        false,
    )
    .await;
    assert_eq!(st, 200, "{q}");
    let qid = q["id"].as_str().unwrap().to_string();
    let (st, a) = post_json(
        s.addr,
        "dispatch",
        &json!({"kind": "answer", "of": qid, "options": ["Green"], "session_id": "agent-7"}),
        false,
    )
    .await;
    assert_eq!(st, 202, "{a}");
    let aid = a["id"].as_str().unwrap().to_string();
    // A permission request and an agent's proposal on it (DISP42).
    let pid = request(s.addr, SID, "echo side by side").await;
    let (st, p) = op_post(
        s.addr,
        &format!("{pid}/permit"),
        Some(&json!({"decision": "allow", "session_id": "agent-boss"})),
        false,
    )
    .await;
    assert_eq!(st, 202, "{p}");
    let prop = p["id"].as_str().unwrap().to_string();

    // The bare approve of a permission request or its proposal has no
    // compare-and-set, so it is refused and nothing moves.
    for id in [&pid, &prop] {
        let (st, v) = op_post(s.addr, &format!("{id}/approve"), None, true).await;
        assert_eq!(st, 409, "{id}: {v}");
        assert_eq!(problem_type(&v), "urn:kb:errors:perm-needs-decision");
        assert_eq!(state_of(&s.paths, id), "pending-operator");
    }
    // The bare approve of a question's answer is untouched: it releases it.
    let (st, v) = op_post(s.addr, &format!("{aid}/approve"), None, true).await;
    assert_eq!(st, 200, "{v}");
    let (st, v) = parsed(
        send(reqwest::Client::new().get(format!(
            "http://{}/api/dispatch/question/{qid}?session_id=asker-1",
            s.addr
        )))
        .await,
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["state"], "answered", "{v}");
    assert_eq!(v["answers"][0]["label"], "Green");
    // ... while the permission request still waits for its own decision.
    assert_eq!(state_of(&s.paths, &pid), "pending-operator");
    assert_eq!(decide(s.addr, &pid, "allow", None).await.0, 200);
}

#[tokio::test]
async fn a_global_pause_refuses_a_new_permission_and_a_new_question_alike() {
    let s = boot_with_ask(
        Opts {
            dispatch: true,
            hook: true,
        },
        true,
        |_| {},
    )
    .await;
    let (st, v) = op_post(s.addr, "pause", None, true).await;
    assert_eq!(st, 200, "{v}");
    let (st, v) = parsed(perm_post_h(s.addr, &bash(SID, "echo paused"), &[]).await);
    assert_eq!(st, 503, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:dispatch-paused");
    let (st, v) = post_json(
        s.addr,
        "dispatch/question",
        &json!({"session_id": "asker-2", "questions": one_question()}),
        false,
    )
    .await;
    assert_eq!(st, 503, "{v}");
    assert!(
        ledger_rows(&s.paths)
            .iter()
            .all(|r| r.kind != Kind::Answer && r.kind != Kind::Ask),
        "neither hook queued anything"
    );
}

// DISP44: an omp extension names its harness, the registry still wins, and
// omp's lower-case tool names show their command and path on the card.

fn omp_body(sid: &str, tool: &str, input: Value, harness: Value) -> Value {
    json!({"session_id": sid, "tool_name": tool, "tool_input": input, "harness": harness})
}

#[tokio::test]
async fn an_omp_harness_in_the_body_lands_in_the_ledger_target_and_the_args_show() {
    let s = on().await;
    let body = omp_body(
        "omp-sess-1",
        "bash",
        json!({"command": "echo hi"}),
        json!("omp"),
    );
    let (st, v) = parsed(perm_post_h(s.addr, &body, &[]).await);
    assert_eq!(st, 202, "{v}");
    let id = v["id"].as_str().unwrap();
    let row = ledger_rows(&s.paths)
        .into_iter()
        .find(|r| r.id == id)
        .unwrap();
    assert_eq!(row.to.as_ref().unwrap().harness, "omp");
    assert_eq!(row.answers.as_ref().unwrap().tool, "bash");
    assert_eq!(row.answers.as_ref().unwrap().args_scrubbed, "echo hi");
    let wire: Value = reqwest::Client::new()
        .get(format!("http://{}/api/dispatch/{id}", s.addr))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(wire["to"]["harness"], "omp");
    let body = omp_body(
        "omp-sess-2",
        "write",
        json!({"path": "a/b.txt"}),
        json!("omp"),
    );
    let (st, v) = parsed(perm_post_h(s.addr, &body, &[]).await);
    assert_eq!(st, 202, "{v}");
    let row = ledger_rows(&s.paths)
        .into_iter()
        .find(|r| r.id == v["id"].as_str().unwrap())
        .unwrap();
    assert_eq!(row.answers.as_ref().unwrap().args_scrubbed, "a/b.txt");
}

#[tokio::test]
async fn a_harness_outside_the_closed_set_is_a_bad_request_and_absent_stays_claude() {
    let s = on().await;
    let body = omp_body(
        "omp-sess-3",
        "bash",
        json!({"command": "x"}),
        json!("codex"),
    );
    let (st, _) = perm_post_h(s.addr, &body, &[]).await;
    assert_eq!(st, 400);
    let id = request(s.addr, "omp-sess-4", "ls").await;
    let row = ledger_rows(&s.paths)
        .into_iter()
        .find(|r| r.id == id)
        .unwrap();
    assert_eq!(row.to.as_ref().unwrap().harness, "claude");
}

#[tokio::test]
async fn the_registry_harness_wins_over_the_body() {
    let s = on().await;
    beat(s.addr, "reg-sess-1", "start").await;
    let body = omp_body("reg-sess-1", "Bash", json!({"command": "ls"}), json!("omp"));
    let (st, v) = parsed(perm_post_h(s.addr, &body, &[]).await);
    assert_eq!(st, 202, "{v}");
    let row = ledger_rows(&s.paths)
        .into_iter()
        .find(|r| r.id == v["id"].as_str().unwrap())
        .unwrap();
    assert_eq!(row.to.as_ref().unwrap().harness, "claude");
}

// ---------------------------------------------------------------------------
// DISPSTALE: every ledger row a card's life writes wakes the board once
// ---------------------------------------------------------------------------

/// After an action: the ledger grew by `k` rows, exactly `k` new frames
/// arrived (one per row, in order), and the newest frame names the act's
/// state as the ledger derives it now (and `want`, when given).
async fn expect_frames(
    s: &Stack,
    sse: &common::Sse,
    seen: &mut (usize, usize),
    what: &str,
    want: Option<&str>,
) {
    let rows = ledger_rows(&s.paths);
    let k = rows.len() - seen.0;
    assert!(k > 0, "{what}: the action appended nothing");
    let got = sse.settled(seen.1 + k).await;
    assert_eq!(got.len() - seen.1, k, "{what}: one frame per row: {got:?}");
    for (row, p) in rows[seen.0..].iter().zip(&got[seen.1..]) {
        assert_eq!(p["id"], row.id.as_str(), "{what}");
        assert_eq!(p["seq"], row.seq, "{what}");
    }
    let last = rows.last().unwrap();
    let act = last.of.clone().unwrap_or_else(|| last.id.clone());
    let derived = state_of(&s.paths, &act);
    let frame = got.last().unwrap();
    assert_eq!(frame["state"], derived.as_str(), "{what}: {frame}");
    if let Some(w) = want {
        assert_eq!(derived, w, "{what}");
    }
    *seen = (rows.len(), got.len());
}

#[tokio::test]
async fn every_row_a_permission_card_ends_with_emits_one_frame_naming_the_state() {
    let s = on().await;
    let sse = common::Sse::start(s.addr).await;
    let mut seen = (0usize, 0usize);

    // Allow once: request, the tap, then the hook's first poll (delivered).
    let id = request(s.addr, "claude-stale-1", "echo allow").await;
    expect_frames(&s, &sse, &mut seen, "request", Some("pending-operator")).await;
    assert_eq!(decide(s.addr, &id, "allow", None).await.0, 200);
    expect_frames(&s, &sse, &mut seen, "allow", Some("queued")).await;
    assert_eq!(poll(s.addr, &id, "claude-stale-1").await["state"], "allow");
    expect_frames(&s, &sse, &mut seen, "delivered", Some("delivered")).await;

    // Deny: the tap closes the card; the hook's poll adds nothing.
    let id = request(s.addr, "claude-stale-2", "echo deny").await;
    expect_frames(&s, &sse, &mut seen, "request 2", Some("pending-operator")).await;
    assert_eq!(decide(s.addr, &id, "deny", Some("no")).await.0, 200);
    expect_frames(&s, &sse, &mut seen, "deny", None).await;
    assert_eq!(poll(s.addr, &id, "claude-stale-2").await["state"], "deny");
    // A denied card is already closed (refused:denied) at the tap: the poll that hands the hook its answer writes
    // no row and so emits no frame.
    assert_eq!(
        ledger_rows(&s.paths).len(),
        seen.0,
        "the poll appended a row"
    );

    // Answered natively in the terminal: the closing row wakes the board.
    beat(s.addr, "claude-stale-3", "start").await;
    beat(s.addr, "claude-stale-3", "blocked").await;
    let id = request(s.addr, "claude-stale-3", "echo native").await;
    expect_frames(&s, &sse, &mut seen, "request 3", Some("pending-operator")).await;
    assert_eq!(
        poll(s.addr, &id, "claude-stale-3").await["state"],
        "pending"
    );
    beat(s.addr, "claude-stale-3", "unblocked").await;
    assert_eq!(poll(s.addr, &id, "claude-stale-3").await["state"], "gone");
    expect_frames(&s, &sse, &mut seen, "native answer", Some("ended")).await;

    // The hook gives up: the closing row wakes the board.
    let id = request(s.addr, "claude-stale-4", "echo leaving").await;
    expect_frames(&s, &sse, &mut seen, "request 4", Some("pending-operator")).await;
    assert_eq!(giveup(s.addr, &id, "claude-stale-4").await["state"], "gone");
    expect_frames(&s, &sse, &mut seen, "hook timeout", Some("expired")).await;
}

#[tokio::test]
async fn a_card_names_the_subagent_that_asked_and_stays_quiet_without_one() {
    let s = on().await;
    let (st, v) = parsed(
        send(
            reqwest::Client::new()
                .post(format!(
                    "http://{}/api/dispatch/perm?asked_by=judge%20security",
                    s.addr
                ))
                .header("Content-Type", "application/json")
                .body(bash(SID, "cargo test").to_string()),
        )
        .await,
    );
    assert_eq!(st, 202, "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    assert_eq!(show(s.addr, &id).await["asked_by"], "judge security");
    // A main-thread call, or an older hook, sends no name at all.
    let plain = request(s.addr, "claude-perm-2", "cargo test").await;
    assert!(show(s.addr, &plain).await.get("asked_by").is_none());
}

// ------------------------------------------------------------ the question
// of a request ends with the request: ASKTRUTH

/// `event` of `SID` at `at_ms`, with its `detail`.
async fn tells(addr: std::net::SocketAddr, event: &str, at_ms: i64, detail: Value) {
    let at = chrono::DateTime::from_timestamp_millis(at_ms).unwrap();
    let body = json!({
        "v": 1, "session_id": SID, "harness": "claude", "event": event,
        "at": at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true), "at_ms": at_ms,
        "cwd": "/work/proj", "pid": 7777, "detail": detail,
    });
    let req = reqwest::Client::new()
        .post(format!("http://{addr}/api/sessions/beat"))
        .header("Origin", BEAT_ORIGIN)
        .json(&body);
    let (st, text) = send(req).await;
    assert_eq!(st, 200, "{text}");
}

/// The subagent `agent` asks for `cmd` in its call `call`.
async fn agent_asks(addr: std::net::SocketAddr, agent: &str, call: &str, cmd: &str, at_ms: i64) {
    let request = json!({"kind": "permission", "tool": "Bash", "summary": cmd});
    let detail = json!({"tool": "Bash", "agent": agent, "call": call, "request": request});
    tells(addr, "blocked", at_ms, detail).await;
}

/// The permission request of that call, as its hook posts it.
async fn agent_requests(addr: std::net::SocketAddr, call: &str, cmd: &str) -> String {
    let req = reqwest::Client::new()
        .post(format!("http://{addr}/api/dispatch/perm?call={call}"))
        .header("Content-Type", "application/json")
        .body(bash(SID, cmd).to_string());
    let (st, v) = parsed(send(req).await);
    assert_eq!(st, 202, "{v}");
    v["id"].as_str().unwrap().to_string()
}

async fn live_row(addr: std::net::SocketAddr) -> Value {
    let url = format!("http://{addr}/api/sessions/live-status");
    let (st, v) = parsed(send(reqwest::Client::new().get(url)).await);
    assert_eq!(st, 200, "{v}");
    let rows = v["sessions"].as_array().unwrap();
    let row = rows.iter().find(|r| r["session_id"] == SID);
    row.expect("the session is live").clone()
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[tokio::test]
async fn an_answer_from_the_board_ends_its_question_once_and_a_late_report_does_not_ask_again() {
    for decision in ["allow", "deny"] {
        let s = on().await;
        let asked = now_ms();
        agent_asks(s.addr, "a-1", "toolu_1", "cargo test", asked).await;
        let id = agent_requests(s.addr, "toolu_1", "cargo test").await;
        assert_eq!(live_row(s.addr).await["blocked"], true);
        assert_eq!(decide(s.addr, &id, decision, None).await.0, 200);
        assert_eq!(poll(s.addr, &id, SID).await["state"], decision);
        // At once: no beat came, and the command may run for an hour.
        let row = live_row(s.addr).await;
        assert_eq!(row["blocked"], false, "{decision}: {row}");
        assert!(row.get("request").is_none(), "{row}");
        // The notification that was on its way, and the end of the call.
        tells(s.addr, "blocked", asked, json!({"confirm": true})).await;
        assert_eq!(live_row(s.addr).await["blocked"], false, "{decision}");
        // A second poll closes nothing that was asked since.
        agent_asks(s.addr, "a-1", "toolu_2", "cargo test", now_ms()).await;
        assert_eq!(poll(s.addr, &id, SID).await["state"], decision);
        assert_eq!(live_row(s.addr).await["blocked"], true, "{decision}");
    }
}

/// Two subagents ask side by side: each card lives as long as its own question.
#[tokio::test]
async fn two_agents_that_ask_at_once_keep_both_cards() {
    let s = on().await;
    let at = now_ms();
    agent_asks(s.addr, "a-1", "toolu_1", "cargo build", at).await;
    let first = agent_requests(s.addr, "toolu_1", "cargo build").await;
    // The second one's request is here before its report.
    let second = agent_requests(s.addr, "toolu_2", "cargo test").await;
    agent_asks(s.addr, "a-2", "toolu_2", "cargo test", at + 1).await;
    for id in [&first, &second] {
        assert_eq!(poll(s.addr, id, SID).await["state"], "pending");
    }
    let row = live_row(s.addr).await;
    assert_eq!(row["request"]["summary"], "cargo build", "{row}");
    assert_eq!(row["asks_more"], 1, "{row}");
    // The first is answered at the keyboard and its command has ended.
    let end = json!({"agent": "a-1", "call": "toolu_1", "scope": "call"});
    tells(s.addr, "unblocked", now_ms(), end).await;
    assert_eq!(poll(s.addr, &first, SID).await["state"], "gone");
    assert_eq!(poll(s.addr, &second, SID).await["state"], "pending");
    let row = live_row(s.addr).await;
    assert_eq!(row["request"]["summary"], "cargo test", "{row}");
    assert!(row.get("asks_more").is_none(), "{row}");
    assert_eq!(decide(s.addr, &second, "allow", None).await.0, 200);
    assert_eq!(poll(s.addr, &second, SID).await["state"], "allow");
    assert_eq!(live_row(s.addr).await["blocked"], false);
}

/// The report of a call overtakes the end of it, or the other way round.
#[tokio::test]
async fn a_report_that_arrives_after_the_end_of_its_call_asks_nothing() {
    let s = on().await;
    beat(s.addr, SID, "start").await;
    let at = now_ms();
    let end = json!({"call": "toolu_1", "scope": "call"});
    tells(s.addr, "unblocked", at, end).await;
    let request = json!({"kind": "permission", "tool": "Bash", "summary": "ls"});
    let report = json!({"tool": "Bash", "call": "toolu_1", "request": request});
    tells(s.addr, "blocked", at - 5, report.clone()).await;
    assert_eq!(live_row(s.addr).await["blocked"], false);
    tells(s.addr, "blocked", at + 1, report).await;
    assert_eq!(live_row(s.addr).await["blocked"], true);
}
