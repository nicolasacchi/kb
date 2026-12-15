//! kbt2 DISPSLASH -- delegated slash commands over the REAL router with a
//! stateful fake unix runner. A Panel text (`/cost`) is refused `slash-panel`
//! for every caller, with zero runner `paste` calls; an Unknown one waits for
//! the operator even on the sender's own chain (the operator's own send
//! delivers with no second tap); a Free one follows the usual consent rules;
//! the approve route re-classifies at approve time.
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
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

const DEADLINE: Duration = Duration::from_secs(15);
const BEAT_ORIGIN: &str = "http://localhost:4000";
const PANE_PID: i64 = 4242;
const FAR_PID: i64 = 7777;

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
    /// The next N `paste` calls answer `busy` (a held-then-retried act).
    busy_pastes: Arc<std::sync::atomic::AtomicUsize>,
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
    /// Every `keys` request's key names, in order.
    fn keys(&self) -> Vec<Vec<String>> {
        self.reqs
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r["op"] == "keys")
            .map(|r| {
                r["input"]["named"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|k| k.as_str().unwrap_or_default().to_string())
                            .collect()
                    })
                    .unwrap_or_default()
            })
            .collect()
    }
    /// How many requests the runner has seen so far.
    fn mark(&self) -> usize {
        self.reqs.lock().unwrap().len()
    }
    /// The ops after `mark`, without the directory listings.
    fn ops_since(&self, mark: usize) -> Vec<String> {
        self.ops()
            .into_iter()
            .skip(mark)
            .filter(|o| o != "list")
            .collect()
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
}

fn row(id: &str, harness: &str) -> Value {
    json!({
        "id": id, "harness": harness, "cwd": "/work/proj", "pane_pid": PANE_PID,
        "cols": 120, "rows": 40, "pane_dead": false,
    })
}

fn spawn_fake(dir: &std::path::Path, initial: Vec<Value>) -> Fake {
    let socket = dir.join("runner.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let rows = Arc::new(Mutex::new(initial));
    let reqs: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let busy_pastes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (r2, q2, b2) = (rows.clone(), reqs.clone(), busy_pastes.clone());
    tokio::spawn(async move {
        let seq = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let (rows, reqs, seq, busy) = (r2.clone(), q2.clone(), seq.clone(), b2.clone());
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
                    "launch" => {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        let n = seq.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let id = format!("new{n:05}");
                        rows.lock().unwrap().push(row(&id, "claude"));
                        json!({"status": "ok", "data": {"id": id}})
                    }
                    "paste"
                        if busy
                            .fetch_update(
                                std::sync::atomic::Ordering::SeqCst,
                                std::sync::atomic::Ordering::SeqCst,
                                |n| n.checked_sub(1),
                            )
                            .is_ok() =>
                    {
                        json!({"status": "err", "code": "busy", "message": "busy"})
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
        busy_pastes,
    }
}

// ------------------------------------------------------------ boot

struct Opts {
    dispatch: bool,
    terminal: bool,
    max_terms: Option<u64>,
}

struct Stack {
    _tmp: tempfile::TempDir,
    _dir: tempfile::TempDir,
    addr: std::net::SocketAddr,
    paths: KbPaths,
    fake: Fake,
}

async fn boot(opts: Opts, seed: impl FnOnce(&KbPaths)) -> Stack {
    let dir = tempfile::tempdir().unwrap();
    let fake = spawn_fake(dir.path(), vec![]);
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("seed.md"), "# seed\n\none doc\n").unwrap();
    let daemon_name = format!(
        "test-ds-{}",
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
            enabled: Some(opts.terminal),
            runner_socket: Some(fake.socket.clone()),
            max_terms: opts.max_terms,
            ..Default::default()
        },
        dispatch: DispatchSection {
            enabled: Some(opts.dispatch),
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
        _dir: dir,
        addr,
        paths,
        fake,
    }
}

// ------------------------------------------------------------ http helpers

// ------------------------------------------------------------ http helpers

/// `operator = true` carries the SPA's Origin + intent header (the gate's
/// admission); `false` is what the CLI sends.
async fn post_start(addr: std::net::SocketAddr, body: &Value, operator: bool) -> (u16, Value) {
    let mut req = reqwest::Client::new()
        .post(format!("http://{addr}/api/dispatch"))
        .header("Content-Type", "application/json")
        .body(body.to_string());
    if operator {
        req = req
            .header("Origin", format!("http://{addr}"))
            .header("x-kb-intent", "terminal");
    }
    let resp = tokio::time::timeout(DEADLINE, req.send())
        .await
        .expect("start deadline")
        .unwrap();
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// Prime the daemon's terminal directory (the runner `list`), as the SPA does.
async fn prime_directory(addr: std::net::SocketAddr) {
    let resp = reqwest::Client::new()
        .get(format!("http://{addr}/api/terms"))
        .header("Origin", format!("http://{addr}"))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
}

fn ledger_rows(paths: &KbPaths) -> Vec<Row> {
    DispatchLedger::open(paths)
        .unwrap()
        .read_rows()
        .unwrap_or_default()
}

fn problem_type(v: &Value) -> String {
    v["type"].as_str().unwrap_or_default().to_string()
}
// ------------------------------------------------------------ helpers

fn opts_on() -> Opts {
    Opts {
        dispatch: true,
        terminal: true,
        max_terms: None,
    }
}

/// A live-registry beat. `term` binds the session to a kb-term terminal.
async fn beat(
    addr: std::net::SocketAddr,
    sid: &str,
    harness: &str,
    event: &str,
    term: Option<&str>,
) {
    let mut body = json!({
        "v": 1, "session_id": sid, "harness": harness, "event": event,
        "at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "cwd": "/work/proj", "pid": if term.is_some() { PANE_PID } else { FAR_PID },
        "detail": {},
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

/// A live omp session that is NOT in kb-term.
async fn omp_up(addr: std::net::SocketAddr, sid: &str) {
    beat(addr, sid, "omp", "start", None).await;
}

/// Bind `sid` to terminal `term` (waits for the daemon's listing to show it).
async fn bind(s: &Stack, sid: &str, harness: &str, term: &str, idle: bool) {
    s.fake.rows.lock().unwrap().push(row(term, harness));
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        prime_directory(s.addr).await;
        beat(s.addr, sid, harness, "start", Some(term)).await;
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
        let bound = listing["terms"]
            .as_array()
            .is_some_and(|ts| ts.iter().any(|t| t["id"] == term && t["session_id"] == sid));
        if bound {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{sid} never bound to {term}: {listing}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    if idle {
        beat(s.addr, sid, harness, "turn_end", Some(term)).await;
    }
}

/// The operator (SPA Origin + intent header) sends `text` to `to`.
async fn op_send(addr: std::net::SocketAddr, to: &str, text: &str) -> (u16, Value) {
    post_start(addr, &json!({"kind": "send", "to": to, "text": text}), true).await
}

/// POST `/api/dispatch/{id}/{verb}`; `extra` are request headers.
async fn seam(
    addr: std::net::SocketAddr,
    id: &str,
    verb: &str,
    body: &Value,
    extra: &[(&str, &str)],
) -> (u16, Value) {
    let mut req = reqwest::Client::new()
        .post(format!("http://{addr}/api/dispatch/{id}/{verb}"))
        .header("Content-Type", "application/json")
        .body(body.to_string());
    for (k, v) in extra {
        req = req.header(*k, *v);
    }
    let resp = tokio::time::timeout(DEADLINE, req.send())
        .await
        .expect("seam deadline")
        .unwrap();
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

async fn claim(addr: std::net::SocketAddr, id: &str, sid: &str) -> (u16, Value) {
    seam(addr, id, "claim", &json!({"session_id": sid}), &[]).await
}

async fn report(
    addr: std::net::SocketAddr,
    id: &str,
    sid: &str,
    outcome: &str,
    reason: Option<&str>,
) -> (u16, Value) {
    let mut b = json!({"session_id": sid, "outcome": outcome});
    if let Some(r) = reason {
        b["reason"] = json!(r);
    }
    seam(addr, id, "report", &b, &[]).await
}

/// A forged non-loopback client WITH the daemon's bearer token: past
/// `auth_bearer` (which would 401 a token-less outsider first), so the
/// handler's own loopback-only rule is what answers.
const TOKEN: &str = "test-token-fixture-deadbeef";
const XFF: [(&str, &str); 2] = [
    ("X-Forwarded-For", "203.0.113.9"),
    ("Authorization", "Bearer test-token-fixture-deadbeef"),
];

async fn show(addr: std::net::SocketAddr, id: &str) -> Value {
    let resp = reqwest::Client::new()
        .get(format!("http://{addr}/api/dispatch/{id}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200, "{id}");
    resp.json().await.unwrap()
}

fn state_of(paths: &KbPaths, id: &str) -> String {
    let rows = ledger_rows(paths);
    let seq = rows.iter().find(|r| r.id == id).expect("act").seq;
    kb_core::dispatch::derive_state(seq, &rows)
        .expect("derived")
        .as_wire()
}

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

async fn operator_json(addr: std::net::SocketAddr, path: &str, body: &Value) -> u16 {
    reqwest::Client::new()
        .post(format!("http://{addr}/api/dispatch/{path}"))
        .header("Origin", format!("http://{addr}"))
        .header("x-kb-intent", "terminal")
        .header("Content-Type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
}

// ------------------------------------------------------------ rig additions

fn interrupt_body(to: &str, text: &str, sid: Option<&str>) -> Value {
    let mut b = json!({"kind": "interrupt", "to": to, "text": text});
    if let Some(s) = sid {
        b["session_id"] = json!(s);
    }
    b
}

fn send_body(to: &str, text: &str, sid: Option<&str>) -> Value {
    let mut b = json!({"kind": "send", "to": to, "text": text});
    if let Some(s) = sid {
        b["session_id"] = json!(s);
    }
    b
}

fn stop_body(of: &str, sid: Option<&str>) -> Value {
    let mut b = json!({"kind": "stop", "of": of});
    if let Some(s) = sid {
        b["session_id"] = json!(s);
    }
    b
}

fn daemon() -> Actor {
    Actor {
        kind: FromKind::Unknown,
        id: "daemon".into(),
        harness: String::new(),
        strength: Strength::Claimed,
    }
}

fn agent(id: &str) -> Actor {
    Actor {
        kind: FromKind::Session,
        id: id.into(),
        harness: "claude".into(),
        strength: Strength::Claimed,
    }
}

/// A free start by `from` under (`parent`, `depth`, `root`), delivered into
/// terminal `term` with bound child session `child`.
fn seed_delivered(
    l: &DispatchLedger,
    from: Actor,
    lin: (Option<&str>, u8, Option<&str>),
    term: &str,
    child: &str,
) -> Row {
    let mut n = NewRow::new(chrono::Utc::now().timestamp() - 600, Kind::Start, from);
    n.parent = lin.0.map(str::to_string);
    n.depth = lin.1;
    n.root = lin.2.map(str::to_string);
    n.consent = Consent::Free;
    n.to = Some(kb_core::dispatch::Target {
        harness: "claude".into(),
        cwd_basename: "proj".into(),
        ..Default::default()
    });
    n.body_raw = Some("seeded");
    let act = l.append(n).unwrap();
    let mut o = NewRow::new(act.at + 1, Kind::Outcome, daemon());
    o.of = Some(act.id.clone());
    o.state = Some(OutcomeState::Delivered);
    o.to = Some(kb_core::dispatch::Target {
        term_id: Some(term.into()),
        session_id: Some(child.into()),
        ..Default::default()
    });
    l.append(o).unwrap();
    act
}

/// parent-1 -> child-1 (d-1, terminal tchild) -> gc-1 (d-3, terminal tgc).
fn seed_chain(paths: &KbPaths) {
    let l = DispatchLedger::open(paths).unwrap();
    let d1 = seed_delivered(&l, agent("parent-1"), (None, 1, None), "tchild", "child-1");
    seed_delivered(
        &l,
        agent("child-1"),
        (Some(d1.id.as_str()), 2, Some(d1.id.as_str())),
        "tgc",
        "gc-1",
    );
}

/// The chain and a stranger, claude sessions in kb-term. `child-1` is
/// WORKING (a fresh `start` beat holds a session working); the rest idle.
async fn chain_up(s: &Stack) {
    bind(s, "parent-1", "claude", "tparent", true).await;
    bind(s, "child-1", "claude", "tchild", false).await;
    bind(s, "gc-1", "claude", "tgc", true).await;
    bind(s, "stranger-1", "claude", "tstr", true).await;
}

async fn consent_post(
    addr: std::net::SocketAddr,
    path: &str,
    body: Option<Value>,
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
    let resp = tokio::time::timeout(DEADLINE, req.send())
        .await
        .expect("consent deadline")
        .unwrap();
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

async fn approve(addr: std::net::SocketAddr, id: &str, body: Option<Value>) -> (u16, Value) {
    consent_post(addr, &format!("{id}/approve"), body, true).await
}

async fn operator_post(addr: std::net::SocketAddr, path: &str) -> u16 {
    consent_post(addr, path, None, true).await.0
}

async fn until(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while !f() {
        assert!(std::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn rows_of(paths: &KbPaths, kind: Kind) -> Vec<Row> {
    ledger_rows(paths)
        .into_iter()
        .filter(|r| r.kind == kind)
        .collect()
}

fn approve_rows(paths: &KbPaths) -> Vec<Row> {
    rows_of(paths, Kind::Approve)
}

/// The reason of the act's `delivered` outcome row.
fn delivered_reason(paths: &KbPaths, id: &str) -> Option<String> {
    ledger_rows(paths)
        .iter()
        .find(|r| {
            r.kind == Kind::Outcome
                && r.of.as_deref() == Some(id)
                && r.state == Some(OutcomeState::Delivered)
        })
        .and_then(|r| r.reason.clone())
}

fn reply_body(of: &str, text: &str) -> Value {
    json!({"kind": "reply", "of": of, "text": text})
}

/// The chain, with every session idle (no beat after the seeding is a
/// `turn_end`-free working state), so a free send is delivered at once.
async fn idle_chain(s: &Stack) {
    chain_up(s).await;
    beat(s.addr, "child-1", "claude", "turn_end", Some("tchild")).await;
}

const NOTE: &str = "This command is not known to kb and may open a panel that only Esc closes.";

#[tokio::test]
async fn a_panel_text_is_refused_for_every_caller_and_verb_with_zero_pastes() {
    let s = boot(opts_on(), seed_chain).await;
    idle_chain(&s).await;
    let ledger_before = ledger_rows(&s.paths).len();
    let mut seen = Vec::new();

    // An agent to its own child, an agent to a stranger, the operator.
    for (body, op) in [
        (send_body("child-1", "/cost", Some("parent-1")), false),
        (
            send_body("stranger-1", "/Cost now", Some("parent-1")),
            false,
        ),
        (send_body("stranger-1", "/model", None), true),
        (
            interrupt_body("child-1", "/config", Some("parent-1")),
            false,
        ),
        (interrupt_body("stranger-1", "/help", None), true),
    ] {
        let (st, v) = post_start(s.addr, &body, op).await;
        assert_eq!(st, 409, "{body}: {v}");
        assert_eq!(problem_type(&v), "urn:kb:errors:slash-panel", "{v}");
        let detail = v["detail"].as_str().unwrap_or_default();
        assert!(detail.contains("slash-panel; /"), "{detail}");
        assert!(detail.contains("only Esc closes"), "{detail}");
        seen.push(detail.to_string());
    }
    // The ledger names each refusal on its act row.
    let refused: Vec<String> = ledger_rows(&s.paths)
        .iter()
        .filter(|r| r.kind == Kind::Outcome && r.state == Some(OutcomeState::Refused))
        .filter_map(|r| r.reason.clone())
        .collect();
    assert_eq!(refused, vec!["slash-panel"; 5], "{seen:?}");
    assert!(ledger_rows(&s.paths).len() > ledger_before);
    for r in ledger_rows(&s.paths)
        .iter()
        .filter(|r| r.kind == Kind::Send)
    {
        assert_eq!(state_of(&s.paths, &r.id), "refused:slash-panel", "{}", r.id);
    }

    // reply (the recipient's own reply, then the operator's).
    let (st, v) = post_start(
        s.addr,
        &send_body("child-1", "plain words", Some("parent-1")),
        false,
    )
    .await;
    assert_eq!((st, v["state"].as_str()), (202, Some("delivered")), "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    for (sid, op) in [(Some("child-1"), false), (None, true)] {
        let mut b = reply_body(&id, "/cost");
        if let Some(s2) = sid {
            b["session_id"] = json!(s2);
        }
        let (st, v) = post_start(s.addr, &b, op).await;
        assert_eq!(st, 409, "{v}");
        assert_eq!(problem_type(&v), "urn:kb:errors:slash-panel", "{v}");
    }

    // start (operator).
    let (st, v) = post_start(
        s.addr,
        &json!({"kind": "start", "harness": "claude", "cwd": "/work/proj", "prompt": "/cost"}),
        true,
    )
    .await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:slash-panel", "{v}");

    // Only the one plain send ever reached the terminal.
    assert_eq!(s.fake.pastes().len(), 1, "{:?}", s.fake.pastes());
    assert_eq!(s.fake.count("launch"), 0);
    // The stored text is never held for a later approve.
    let pend = ledger_rows(&s.paths)
        .into_iter()
        .filter(|r| {
            matches!(
                r.kind,
                Kind::Send | Kind::Reply | Kind::Interrupt | Kind::Start
            )
        })
        .filter(|r| state_of(&s.paths, &r.id) == "pending-operator")
        .count();
    assert_eq!(pend, 0);
}

#[tokio::test]
async fn an_unknown_slash_waits_for_the_operator_even_on_the_own_chain() {
    let s = boot(opts_on(), seed_chain).await;
    idle_chain(&s).await;

    let (st, v) = post_start(
        s.addr,
        &send_body("child-1", "/review", Some("parent-1")),
        false,
    )
    .await;
    assert_eq!(st, 202, "{v}");
    assert_eq!(v["state"], "pending-operator", "{v}");
    assert!(s.fake.pastes().is_empty(), "nothing delivered");
    let id = v["id"].as_str().unwrap().to_string();
    let shown = show(s.addr, &id).await;
    assert_eq!(shown["consent_note"], NOTE, "{shown}");

    // The operator's tap releases it, and the text is pasted alone.
    let (st, v) = approve(s.addr, &id, None).await;
    assert_eq!(st, 200, "{v}");
    until("the approved unknown slash is delivered", || {
        state_of(&s.paths, &id) == "delivered"
    })
    .await;
    assert_eq!(s.fake.pastes(), vec!["/review".to_string()]);
    assert!(show(s.addr, &id).await.get("consent_note").is_none());

    // The operator's OWN send needs no second tap.
    let (st, v) = op_send(s.addr, "stranger-1", "/init").await;
    assert_eq!((st, v["state"].as_str()), (202, Some("delivered")), "{v}");
    assert_eq!(s.fake.pastes().last().unwrap(), "/init");

    // A stranger's unknown slash also carries the note.
    let (st, v) = post_start(
        s.addr,
        &send_body("gc-1", "/a:b", Some("stranger-1")),
        false,
    )
    .await;
    assert_eq!(
        (st, v["state"].as_str()),
        (202, Some("pending-operator")),
        "{v}"
    );
    let note = show(s.addr, v["id"].as_str().unwrap()).await["consent_note"].clone();
    assert_eq!(note, NOTE);
}

#[tokio::test]
async fn a_free_slash_follows_the_normal_consent_rules() {
    let s = boot(opts_on(), seed_chain).await;
    idle_chain(&s).await;
    let (st, v) = post_start(
        s.addr,
        &send_body("child-1", "/compact keep the plan", Some("parent-1")),
        false,
    )
    .await;
    assert_eq!((st, v["state"].as_str()), (202, Some("delivered")), "{v}");
    assert_eq!(s.fake.pastes(), vec!["/compact keep the plan".to_string()]);
    // Not the own chain: pending as always, with NO unknown-command note.
    let (st, v) = post_start(
        s.addr,
        &send_body("stranger-1", "/clear", Some("parent-1")),
        false,
    )
    .await;
    assert_eq!(
        (st, v["state"].as_str()),
        (202, Some("pending-operator")),
        "{v}"
    );
    let shown = show(s.addr, v["id"].as_str().unwrap()).await;
    assert!(shown.get("consent_note").is_none(), "{shown}");
}

#[tokio::test]
async fn an_approve_reclassifies_the_text_it_releases() {
    let s = boot(opts_on(), seed_chain).await;
    idle_chain(&s).await;
    let (_, v) = post_start(
        s.addr,
        &send_body("child-1", "/review", Some("parent-1")),
        false,
    )
    .await;
    let id = v["id"].as_str().unwrap().to_string();
    // The operator edits it into a panel opener: refused, even for them.
    let (st, v) = approve(s.addr, &id, Some(json!({"text": "/model"}))).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:slash-panel", "{v}");
    assert_eq!(state_of(&s.paths, &id), "refused:slash-panel");
    assert!(s.fake.pastes().is_empty());
}

#[tokio::test]
async fn the_next_delivery_after_a_slash_is_held_until_a_beat_shows_input_was_taken() {
    let s = boot(opts_on(), seed_chain).await;
    idle_chain(&s).await;
    let (st, v) = op_send(s.addr, "stranger-1", "/init").await;
    assert_eq!((st, v["state"].as_str()), (202, Some("delivered")), "{v}");

    // Straight after: held (queued), nothing pasted into the void.
    let (st, v) = op_send(s.addr, "stranger-1", "hello").await;
    assert_eq!(st, 202, "{v}");
    assert_eq!(v["state"], "queued", "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    assert_eq!(s.fake.pastes(), vec!["/init".to_string()]);

    // A turn_end beat strictly after the slash proves the target took input.
    tokio::time::sleep(Duration::from_millis(1300)).await;
    beat(s.addr, "stranger-1", "claude", "turn_end", Some("tstr")).await;
    until("the held act is delivered after the beat", || {
        state_of(&s.paths, &id) == "delivered"
    })
    .await;
    assert_eq!(s.fake.pastes().len(), 2);
    assert_eq!(delivered_reason(&s.paths, &id), None);

    // A plain delivery sets no mark: the next one goes straight through.
    let (st, v) = op_send(s.addr, "stranger-1", "again").await;
    assert_eq!((st, v["state"].as_str()), (202, Some("delivered")), "{v}");
}
