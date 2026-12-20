//! kbt2 DISPREBIND -- after a daemon restart an IDLE dispatched child is
//! reachable again because the RUNNER attests which session each terminal
//! hosts (`term_sessions`), over the REAL router with a stateful fake unix
//! runner. The fake counts every runner request, so "the hot path makes no
//! runner call" and "two concurrent sends make one" are facts about the wire.
#![allow(dead_code)]

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, DispatchSection, KbConfig, KbSection, TerminalSection,
    UiSection,
};
use kb_core::dispatch::{
    Actor, Consent, DispatchLedger, FromKind, Kind, NewRow, OutcomeState, Row, Strength,
};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

const DEADLINE: Duration = Duration::from_secs(15);
const BEAT_ORIGIN: &str = "http://localhost:4000";
const PANE_PID: i64 = 4242;
const TERM: &str = "tchild";
const CHILD: &str = "child-1";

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

// ------------------------------------------------------------ fake runner

struct Fake {
    socket: std::path::PathBuf,
    rows: Arc<Mutex<Vec<Value>>>,
    reqs: Arc<Mutex<Vec<Value>>>,
    /// What `term_sessions` answers; `None` answers `bad-request` (an old
    /// runner).
    attest: Arc<Mutex<Option<Value>>>,
}

impl Fake {
    fn ops(&self) -> Vec<String> {
        self.reqs
            .lock()
            .unwrap()
            .iter()
            .map(|r| r["op"].as_str().unwrap_or_default().to_string())
            .collect()
    }
    fn count(&self, op: &str) -> usize {
        self.ops().iter().filter(|o| *o == op).count()
    }
    fn pastes(&self) -> Vec<String> {
        self.reqs
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r["op"] == "paste")
            .map(|r| r["text"].as_str().unwrap_or_default().to_string())
            .collect()
    }
    /// The runner attests `sid` for terminal `term` (claude, the pane pid).
    fn attests(&self, term: &str, harness: &str, sid: &str) {
        *self.attest.lock().unwrap() = Some(json!([{
            "id": term, "pane_pid": PANE_PID, "harness": harness,
            "cwd": "/work/proj", "session_id": sid,
        }]));
    }
    fn list_term(&self, term: &str, harness: &str) {
        self.rows.lock().unwrap().push(json!({
            "id": term, "harness": harness, "cwd": "/work/proj", "pane_pid": PANE_PID,
            "cols": 120, "rows": 40, "pane_dead": false,
        }));
    }
}

fn spawn_fake(dir: &std::path::Path) -> Fake {
    let socket = dir.join("runner.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let rows = Arc::new(Mutex::new(Vec::<Value>::new()));
    let reqs: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let attest: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(Some(json!([]))));
    let (r2, q2, a2) = (rows.clone(), reqs.clone(), attest.clone());
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let (rows, reqs, attest) = (r2.clone(), q2.clone(), a2.clone());
            tokio::spawn(async move {
                let mut reader = tokio::io::BufReader::new(stream);
                let mut line = String::new();
                if reader.read_line(&mut line).await.is_err() {
                    return;
                }
                let req: Value = serde_json::from_str(line.trim()).unwrap_or_default();
                let op = req["op"].as_str().unwrap_or_default().to_string();
                reqs.lock().unwrap().push(req.clone());
                let reply = match op.as_str() {
                    "list" => json!({"status": "ok", "data": rows.lock().unwrap().clone()}),
                    "term_sessions" => {
                        // A slow runner, so concurrent callers overlap.
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        match attest.lock().unwrap().clone() {
                            Some(data) => json!({"status": "ok", "data": data}),
                            None => json!({
                                "status": "err", "code": "bad-request",
                                "message": "bad request: unknown variant `term_sessions`"
                            }),
                        }
                    }
                    "viewer_open" | "viewer_close" | "paste" | "enter" | "keys" => {
                        json!({"status": "ok", "data": {}})
                    }
                    _ => json!({"status": "err", "code": "not-found", "message": "no script"}),
                };
                let mut stream = reader.into_inner();
                let _ = stream.write_all(reply.to_string().as_bytes()).await;
                let _ = stream.write_all(b"\n").await;
            });
        }
    });
    Fake {
        socket,
        rows,
        reqs,
        attest,
    }
}

// ------------------------------------------------------------ boot

struct Stack {
    _tmp: tempfile::TempDir,
    _dir: tempfile::TempDir,
    addr: std::net::SocketAddr,
    paths: KbPaths,
    fake: Fake,
}

/// A daemon with an EMPTY live registry (a fresh boot) and a ledger in which
/// start act d-1 delivered into terminal `TERM` with bound child `CHILD`.
async fn boot_restarted() -> Stack {
    let dir = tempfile::tempdir().unwrap();
    let fake = spawn_fake(dir.path());
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("seed.md"), "# seed\n\none doc\n").unwrap();
    let daemon_name = format!(
        "test-rb-{}",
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
            runner_socket: Some(fake.socket.clone()),
            ..Default::default()
        },
        dispatch: DispatchSection {
            enabled: Some(true),
            ..Default::default()
        },
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    seed_start(&paths);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths.clone())
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    Stack {
        _tmp: tmp,
        _dir: dir,
        addr,
        paths,
        fake,
    }
}

fn actor(kind: FromKind, id: &str) -> Actor {
    Actor {
        kind,
        id: id.into(),
        harness: "claude".into(),
        strength: Strength::Claimed,
    }
}

/// parent-1 started child `CHILD` in terminal `TERM` (act d-1).
fn seed_start(paths: &KbPaths) {
    let l = DispatchLedger::open(paths).unwrap();
    let mut n = NewRow::new(
        chrono::Utc::now().timestamp() - 600,
        Kind::Start,
        actor(FromKind::Session, "parent-1"),
    );
    n.depth = 1;
    n.consent = Consent::Free;
    n.to = Some(kb_core::dispatch::Target {
        harness: "claude".into(),
        cwd_basename: "proj".into(),
        ..Default::default()
    });
    n.body_raw = Some("seeded");
    let act = l.append(n).unwrap();
    assert_eq!(act.id, "d-1");
    let mut o = NewRow::new(
        act.at + 1,
        Kind::Outcome,
        actor(FromKind::Unknown, "daemon"),
    );
    o.of = Some(act.id.clone());
    o.state = Some(OutcomeState::Delivered);
    o.to = Some(kb_core::dispatch::Target {
        term_id: Some(TERM.into()),
        session_id: Some(CHILD.into()),
        ..Default::default()
    });
    l.append(o).unwrap();
}

// ------------------------------------------------------------ http helpers

async fn operator_post(addr: std::net::SocketAddr, body: &Value) -> (u16, Value) {
    let resp = tokio::time::timeout(
        DEADLINE,
        reqwest::Client::new()
            .post(format!("http://{addr}/api/dispatch"))
            .header("Content-Type", "application/json")
            .header("Origin", format!("http://{addr}"))
            .header("x-kb-intent", "terminal")
            .body(body.to_string())
            .send(),
    )
    .await
    .expect("deadline")
    .unwrap();
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

async fn op_send(addr: std::net::SocketAddr, to: &str, text: &str) -> (u16, Value) {
    operator_post(addr, &json!({"kind": "send", "to": to, "text": text})).await
}

async fn get_json(s: &Stack, path: &str) -> (u16, Value) {
    let resp = reqwest::Client::new()
        .get(format!("http://{}{path}", s.addr))
        .send()
        .await
        .unwrap();
    let status = resp.status().as_u16();
    (status, resp.json().await.unwrap_or(Value::Null))
}

fn ledger_rows(paths: &KbPaths) -> Vec<Row> {
    DispatchLedger::open(paths)
        .unwrap()
        .read_rows()
        .unwrap_or_default()
}

/// The reason the act's `refused` outcome row names.
fn refusal_of(paths: &KbPaths, act_id: &str) -> Option<String> {
    ledger_rows(paths)
        .iter()
        .find(|r| {
            r.kind == Kind::Outcome
                && r.of.as_deref() == Some(act_id)
                && r.state == Some(OutcomeState::Refused)
        })
        .and_then(|r| r.reason.clone())
}

/// The newest `send` act row.
fn last_send(paths: &KbPaths) -> Row {
    ledger_rows(paths)
        .into_iter()
        .rfind(|r| r.kind == Kind::Send)
        .expect("a send act")
}

async fn wait_pastes(s: &Stack, n: usize) {
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while s.fake.pastes().len() < n {
        assert!(
            std::time::Instant::now() < deadline,
            "{n} paste(s) expected: {:?}",
            s.fake.ops()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// A live-registry beat (the ordinary way a session binds).
async fn beat(addr: std::net::SocketAddr, sid: &str, event: &str, term: Option<&str>) {
    let mut body = json!({
        "v": 1, "session_id": sid, "harness": "claude", "event": event,
        "at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "cwd": "/work/proj", "pid": PANE_PID, "detail": {},
    });
    if let Some(t) = term {
        body["term"] = json!(t);
    }
    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/api/sessions/beat"))
        .header("Origin", BEAT_ORIGIN)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200, "{:?}", resp.text().await);
}

/// Bind `sid` to `term` the ordinary way: the daemon lists the runner, then
/// a start beat claims the terminal.
async fn bind_by_beat(s: &Stack, sid: &str, term: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        // The terminal listing (which also primes the daemon's directory)
        // names the bound session; the card is NOT read here, since a card
        // read of an unbound session is itself a rebind trigger.
        let listing: Value = reqwest::Client::new()
            .get(format!("http://{}/api/terms", s.addr))
            .header("Origin", format!("http://{}", s.addr))
            .header("x-kb-intent", "terminal")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        beat(s.addr, sid, "start", Some(term)).await;
        beat(s.addr, sid, "turn_end", Some(term)).await;
        let bound = listing["terms"]
            .as_array()
            .is_some_and(|ts| ts.iter().any(|t| t["id"] == term && t["session_id"] == sid));
        if bound {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{sid} never bound: {listing}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

// ------------------------------------------------------------ tests

#[tokio::test]
async fn an_idle_child_is_reachable_after_a_restart_when_the_runner_attests_it() {
    let s = boot_restarted().await;
    s.fake.list_term(TERM, "claude");
    s.fake.attests(TERM, "claude", CHILD);
    let (st, v) = op_send(s.addr, "d-1", "reply ok again").await;
    assert_eq!(st, 202, "the send is accepted, not refused: {v}");
    wait_pastes(&s, 1).await;
    let act = last_send(&s.paths);
    assert_eq!(refusal_of(&s.paths, &act.id), None);
    assert_eq!(
        act.to.as_ref().unwrap().harness,
        "claude",
        "show names the harness"
    );
    let (st, card) = get_json(&s, &format!("/api/sessions/{CHILD}/card")).await;
    assert_eq!(st, 200, "{card}");
    assert_eq!(card["terminal"]["available"], true, "{card}");
    assert_eq!(card["terminal"]["term_id"], TERM, "{card}");
    assert_eq!(card["terminal"]["harness"], "claude", "{card}");
    assert_eq!(s.fake.count("term_sessions"), 1);
}

#[tokio::test]
async fn a_terminal_the_runner_no_longer_lists_stays_unknown_target() {
    let s = boot_restarted().await;
    // The runner lists nothing and attests nothing.
    let (st, _) = op_send(s.addr, "d-1", "anyone there").await;
    assert!(st < 500, "never a 5xx: {st}");
    let act = last_send(&s.paths);
    assert_eq!(
        refusal_of(&s.paths, &act.id).as_deref(),
        Some("unknown-target")
    );
    assert!(s.fake.pastes().is_empty());
    assert_eq!(s.fake.count("term_sessions"), 1);
    let (st, _) = get_json(&s, &format!("/api/sessions/{CHILD}/card")).await;
    assert_eq!(st, 404, "the card of an unknown session is unchanged");
}

#[tokio::test]
async fn a_terminal_that_attests_a_different_session_binds_nothing() {
    let s = boot_restarted().await;
    s.fake.list_term(TERM, "claude");
    s.fake.attests(TERM, "claude", "someone-else");
    let (st, _) = op_send(s.addr, "d-1", "who are you").await;
    assert!(st < 500, "{st}");
    let act = last_send(&s.paths);
    assert_eq!(
        refusal_of(&s.paths, &act.id).as_deref(),
        Some("unknown-target")
    );
    assert!(
        s.fake.pastes().is_empty(),
        "nothing is typed into a stranger"
    );
    let (st, _) = get_json(&s, &format!("/api/sessions/{CHILD}/card")).await;
    assert_eq!(st, 404, "the child stays unknown");
}

#[tokio::test]
async fn an_old_runner_that_rejects_the_op_leaves_the_child_unknown() {
    let s = boot_restarted().await;
    s.fake.list_term(TERM, "claude");
    *s.fake.attest.lock().unwrap() = None;
    let (st, _) = op_send(s.addr, "d-1", "hello").await;
    assert!(st < 500, "{st}");
    let act = last_send(&s.paths);
    assert_eq!(
        refusal_of(&s.paths, &act.id).as_deref(),
        Some("unknown-target")
    );
    assert!(s.fake.pastes().is_empty());
}

#[tokio::test]
async fn only_a_claude_terminal_is_ever_rebound() {
    let s = boot_restarted().await;
    s.fake.list_term(TERM, "omp");
    s.fake.attests(TERM, "omp", CHILD);
    let (st, _) = op_send(s.addr, "d-1", "hello").await;
    assert!(st < 500, "{st}");
    let act = last_send(&s.paths);
    assert!(refusal_of(&s.paths, &act.id).is_some());
    assert!(s.fake.pastes().is_empty());
}

#[tokio::test]
async fn a_session_that_already_holds_a_terminal_makes_no_runner_call() {
    let s = boot_restarted().await;
    s.fake.list_term(TERM, "claude");
    bind_by_beat(&s, CHILD, TERM).await;
    s.fake.attests(TERM, "claude", CHILD);
    let before = s.fake.count("term_sessions");
    let (st, v) = op_send(s.addr, "d-1", "reply ok").await;
    assert_eq!(st, 202, "{v}");
    wait_pastes(&s, 1).await;
    let (st, _) = get_json(&s, &format!("/api/sessions/{CHILD}/card")).await;
    assert_eq!(st, 200);
    assert_eq!(
        s.fake.count("term_sessions"),
        before,
        "the hot path never asks the runner"
    );
    assert_eq!(before, 0);
}

#[tokio::test]
async fn a_terminal_another_session_holds_is_never_taken() {
    let s = boot_restarted().await;
    s.fake.list_term(TERM, "claude");
    bind_by_beat(&s, "holder-1", TERM).await;
    s.fake.attests(TERM, "claude", CHILD);
    let (st, _) = op_send(s.addr, "d-1", "hello").await;
    assert!(st < 500, "{st}");
    let act = last_send(&s.paths);
    assert_eq!(
        refusal_of(&s.paths, &act.id).as_deref(),
        Some("unknown-target")
    );
    let (_, card) = get_json(&s, "/api/sessions/holder-1/card").await;
    assert_eq!(card["terminal"]["term_id"], TERM, "{card}");
}

#[tokio::test]
async fn two_concurrent_sends_share_one_runner_call() {
    let s = boot_restarted().await;
    s.fake.list_term(TERM, "claude");
    s.fake.attests(TERM, "claude", CHILD);
    let ((a, va), (b, vb)) =
        tokio::join!(op_send(s.addr, "d-1", "one"), op_send(s.addr, CHILD, "two"));
    assert_eq!((a, b), (202, 202), "{va} {vb}");
    wait_pastes(&s, 2).await;
    assert_eq!(s.fake.count("term_sessions"), 1, "{:?}", s.fake.ops());
}
