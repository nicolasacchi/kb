//! kbt2 DISP33 (sessctl U3.3) -- `kind=interrupt` over the REAL router with a
//! stateful fake unix runner. The fake records every runner request, so
//! "no Esc is ever sent without an approve row" is a fact about the wire:
//! the key count is 0 after the POST, after a deny, after the consent window
//! expires, after a stop-chain and after an agent's refused approve. On an
//! approve of a WORKING claude or omp target the fake sees, in order,
//! `viewer_open`, `keys [Esc]` (exactly once, even across a busy retry),
//! `paste`, `enter`.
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
use tracing_subscriber::fmt::MakeWriter;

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
            .filter(|r| r["op"] == "keys" && r["input"]["named"].is_array())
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
    /// How many raw-byte `keys` requests (the DISPDRAFT Ctrl-U) were sent.
    fn ctrl_u_count(&self) -> usize {
        self.reqs
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r["op"] == "keys" && r["input"]["bytes_b64"].as_str() == Some("FQ=="))
            .count()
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

// ------------------------------------------------------------ capture

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Capture {
    type Writer = Capture;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// One process-wide capture (the server's tasks run on other threads).
fn capture() -> &'static Capture {
    static CAP: OnceLock<Capture> = OnceLock::new();
    CAP.get_or_init(|| {
        let cap = Capture::default();
        let sub = tracing_subscriber::fmt()
            .with_writer(cap.clone())
            .with_max_level(tracing::Level::INFO)
            .with_ansi(false)
            .finish();
        let _ = tracing::subscriber::set_global_default(sub);
        cap
    })
}

fn captured() -> String {
    String::from_utf8_lossy(&capture().0.lock().unwrap()).to_string()
}

fn walk(dir: &std::path::Path, needle: &[u8], hits: &mut Vec<String>) {
    for ent in std::fs::read_dir(dir).unwrap().flatten() {
        let p = ent.path();
        if p.is_dir() {
            walk(&p, needle, hits);
        } else if let Ok(bytes) = std::fs::read(&p) {
            if bytes.windows(needle.len()).any(|w| w == needle) {
                hits.push(p.display().to_string());
            }
        }
    }
}

// ------------------------------------------------------------ tests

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
/// handler's own seam rule is what answers.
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

/// A pending interrupt written straight into the ledger, `age` seconds old:
/// what a restart (raw text gone) or an old consent window leaves behind.
fn seed_pending_interrupt(paths: &KbPaths, from: &str, to: &str, text: &str, age: i64) {
    let l = DispatchLedger::open(paths).unwrap();
    let mut n = NewRow::new(
        chrono::Utc::now().timestamp() - age,
        Kind::Interrupt,
        agent(from),
    );
    n.consent = Consent::Operator;
    n.to = Some(kb_core::dispatch::Target {
        session_id: Some(to.to_string()),
        harness: "claude".into(),
        cwd_basename: "proj".into(),
        ..Default::default()
    });
    n.body_raw = Some(text);
    l.append(n).unwrap();
}

/// stranger-1 asks to interrupt child-1: recorded `pending-operator`.
async fn pending_interrupt(s: &Stack, text: &str) -> String {
    let (st, v) = post_start(
        s.addr,
        &interrupt_body("child-1", text, Some("stranger-1")),
        false,
    )
    .await;
    assert_eq!(
        (st, v["state"].as_str()),
        (202, Some("pending-operator")),
        "{v}"
    );
    v["id"].as_str().unwrap().to_string()
}

/// No key and no paste have reached any runner.
fn assert_untouched(s: &Stack, why: &str) {
    assert!(s.fake.keys().is_empty(), "{why}: a key was sent");
    assert_eq!(s.fake.count("keys"), 0, "{why}");
    assert!(s.fake.pastes().is_empty(), "{why}: text was typed");
}

// ------------------------------------------------------------ tests

#[tokio::test]
async fn off_is_a_bodiless_404_for_interrupt() {
    let s = boot(
        Opts {
            dispatch: false,
            terminal: true,
            max_terms: None,
        },
        |_| {},
    )
    .await;
    let resp = reqwest::Client::new()
        .post(format!("http://{}/api/dispatch", s.addr))
        .json(&interrupt_body("child-1", "hi", None))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 404);
    assert!(resp.text().await.unwrap().is_empty(), "bodiless");
    assert!(!s.paths.dispatch_dir().exists());
}

#[tokio::test]
async fn bad_interrupt_inputs_are_400_and_write_nothing() {
    let s = boot(opts_on(), seed_chain).await;
    chain_up(&s).await;
    let rows_before = ledger_rows(&s.paths).len();
    let big = "x".repeat(40_000);
    for body in [
        interrupt_body("child-1", "", Some("stranger-1")),
        interrupt_body("child-1", "   ", Some("stranger-1")),
        interrupt_body("child-1", &big, Some("stranger-1")),
        interrupt_body("child-1", "bad \u{7} control", Some("stranger-1")),
        interrupt_body("has space", "hi", Some("stranger-1")),
        interrupt_body("child-1", "hi", Some("has space")),
        json!({"kind": "interrupt", "to": "child-1", "text": "hi", "extra": 1}),
        json!({"kind": "interrupt", "text": "hi"}),
        json!({"kind": "send", "to": "child-1", "text": "hi", "x": 1}),
    ] {
        let (st, v) = post_start(s.addr, &body, false).await;
        assert_eq!(st, 400, "{body}: {v}");
    }
    assert_eq!(ledger_rows(&s.paths).len(), rows_before, "nothing written");
    assert_untouched(&s, "bad input");
}

#[tokio::test]
async fn an_interrupt_is_never_free_for_any_caller_and_sends_no_key() {
    let s = boot(opts_on(), seed_chain).await;
    chain_up(&s).await;
    // The sender's own child: a SEND would be free, an interrupt is not.
    let (st, v) = post_start(
        s.addr,
        &interrupt_body("child-1", "own child words", Some("parent-1")),
        false,
    )
    .await;
    assert_eq!(
        (st, v["state"].as_str()),
        (202, Some("pending-operator")),
        "{v}"
    );
    assert!(
        v["text"].as_str().unwrap_or_default().contains("stop"),
        "the answer says it will stop the turn: {v}"
    );
    let (st, v) = post_start(
        s.addr,
        &send_body("gc-1", "own descendant plain send", Some("parent-1")),
        false,
    )
    .await;
    assert_eq!(
        (st, v["state"].as_str()),
        (202, Some("delivered")),
        "a send IS free: {v}"
    );
    // The operator's own gesture (SPA Origin + intent) is pending too.
    let (st, v) = post_start(
        s.addr,
        &interrupt_body("child-1", "operator words", None),
        true,
    )
    .await;
    assert_eq!(
        (st, v["state"].as_str()),
        (202, Some("pending-operator")),
        "{v}"
    );
    // A stranger.
    let (st, v) = post_start(
        s.addr,
        &interrupt_body("gc-1", "stranger words", Some("stranger-1")),
        false,
    )
    .await;
    assert_eq!(
        (st, v["state"].as_str()),
        (202, Some("pending-operator")),
        "{v}"
    );
    // Never a Esc: the only text typed is the free send.
    assert!(s.fake.keys().is_empty(), "no key before an approve row");
    assert_eq!(s.fake.pastes().len(), 1, "{:?}", s.fake.pastes());
    assert!(approve_rows(&s.paths).is_empty());
    let interrupts = rows_of(&s.paths, Kind::Interrupt);
    assert_eq!(interrupts.len(), 3);
    assert!(
        interrupts.iter().all(|r| r.consent == Consent::Operator),
        "every interrupt row is consent: operator"
    );
}

#[tokio::test]
async fn deny_sends_no_key_and_a_later_approve_is_409() {
    let s = boot(opts_on(), seed_chain).await;
    chain_up(&s).await;
    let id = pending_interrupt(&s, "please stop").await;
    assert!(s.fake.keys().is_empty());
    let (st, v) = consent_post(s.addr, &format!("{id}/deny"), None, true).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["state"], "refused:denied", "{v}");
    let (st, v) = approve(s.addr, &id, None).await;
    assert_eq!(st, 409, "{v}");
    assert!(approve_rows(&s.paths).is_empty());
    assert_untouched(&s, "after a deny");
}

#[tokio::test]
async fn an_agent_or_cli_caller_cannot_approve_an_interrupt() {
    let s = boot(opts_on(), seed_chain).await;
    chain_up(&s).await;
    let id = pending_interrupt(&s, "please stop").await;
    for path in [format!("{id}/approve"), format!("{id}/deny")] {
        let (st, _) = consent_post(s.addr, &path, None, false).await;
        assert!(matches!(st, 401 | 403 | 404), "{path}: {st}");
        let (st, _) = consent_post(s.addr, &path, Some(json!({"text": "x"})), false).await;
        assert!(matches!(st, 401 | 403 | 404), "{path}: {st}");
    }
    assert!(approve_rows(&s.paths).is_empty(), "no approve row");
    assert_untouched(&s, "after an agent's approve");
    assert_eq!(show(s.addr, &id).await["state"], "pending-operator");
}

#[tokio::test]
async fn an_expired_interrupt_sends_no_key_on_approve_or_on_the_loop() {
    // Approve of an act older than the five-minute window: 409 expired.
    let s = boot(opts_on(), |paths| {
        seed_chain(paths);
        seed_pending_interrupt(paths, "stranger-1", "child-1", "stale", 400);
    })
    .await;
    chain_up(&s).await;
    let id = rows_of(&s.paths, Kind::Interrupt)[0].id.clone();
    let (st, v) = approve(s.addr, &id, None).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:expired");
    assert!(approve_rows(&s.paths).is_empty());
    assert_eq!(show(s.addr, &id).await["state"], "expired");
    assert_untouched(&s, "after an expired approve");

    // The 1 s loop expires it with nobody asking.
    let s = boot(opts_on(), |paths| {
        seed_chain(paths);
        seed_pending_interrupt(paths, "stranger-1", "child-1", "stale", 400);
    })
    .await;
    chain_up(&s).await;
    let id = rows_of(&s.paths, Kind::Interrupt)[0].id.clone();
    // Any dispatch write builds the service (and its loop).
    let (st, v) = post_start(s.addr, &send_body("gc-1", "free", None), true).await;
    assert_eq!(st, 202, "{v}");
    until("the loop expires the stale interrupt", || {
        ledger_rows(&s.paths)
            .iter()
            .any(|r| r.of.as_deref() == Some(id.as_str()) && r.state == Some(OutcomeState::Expired))
    })
    .await;
    assert!(s.fake.keys().is_empty(), "after expiry");
}

#[tokio::test]
async fn a_stop_chain_cancels_a_pending_interrupt_and_no_key_is_sent() {
    let s = boot(opts_on(), seed_chain).await;
    chain_up(&s).await;
    let id = pending_interrupt(&s, "please stop").await;
    assert_eq!(operator_post(s.addr, "d-1/stop-chain").await, 200);
    assert_eq!(show(s.addr, &id).await["state"], "cancelled");
    let (st, v) = approve(s.addr, &id, None).await;
    assert_eq!(st, 409, "{v}");
    assert!(approve_rows(&s.paths).is_empty());
    assert_untouched(&s, "after a stop-chain");
}

#[tokio::test]
async fn approving_a_working_claude_target_sends_one_esc_strictly_before_the_paste() {
    let s = boot(opts_on(), seed_chain).await;
    chain_up(&s).await;
    let id = pending_interrupt(&s, "read the new brief").await;
    assert_untouched(&s, "before the approve");
    let mark = s.fake.mark();
    let (st, v) = approve(s.addr, &id, None).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["state"], "delivered", "{v}");
    assert_eq!(
        s.fake.ops_since(mark),
        vec!["viewer_open", "keys", "keys", "paste", "enter"],
        "Esc, then the Ctrl-U, strictly before the paste"
    );
    assert_eq!(
        s.fake.keys(),
        vec![vec!["Esc".to_string()]],
        "exactly one Esc"
    );
    assert_eq!(
        s.fake.pastes(),
        vec![format!(
            "[kb-dispatch {id} from claude session stranger-1 (claimed)]\nread the new brief"
        )]
    );
    assert_eq!(
        delivered_reason(&s.paths, &id).as_deref(),
        Some("unconfirmed"),
        "no Interrupt beat is wired: the act says so"
    );
    assert_eq!(approve_rows(&s.paths).len(), 1);
    // A second tap sends nothing more.
    let (st, _) = approve(s.addr, &id, None).await;
    assert_eq!(st, 409);
    assert_eq!(s.fake.count("keys"), 2, "the Esc and the Ctrl-U, once each");
    assert_eq!(s.fake.ctrl_u_count(), 1);
}

#[tokio::test]
async fn an_omp_target_in_kb_term_gets_the_same_order() {
    let s = boot(opts_on(), |_| {}).await;
    bind(&s, "omp-1", "omp", "tomp", false).await;
    let (st, v) = post_start(s.addr, &interrupt_body("omp-1", "new brief", None), true).await;
    assert_eq!(
        (st, v["state"].as_str()),
        (202, Some("pending-operator")),
        "{v}"
    );
    assert_untouched(&s, "before the approve");
    let id = v["id"].as_str().unwrap().to_string();
    let mark = s.fake.mark();
    let (st, v) = approve(s.addr, &id, None).await;
    assert_eq!((st, v["state"].as_str()), (200, Some("delivered")), "{v}");
    assert_eq!(
        s.fake.ops_since(mark),
        vec!["viewer_open", "keys", "keys", "paste", "enter"]
    );
    assert_eq!(s.fake.keys(), vec![vec!["Esc".to_string()]]);
    assert_eq!(s.fake.ctrl_u_count(), 1);
}

#[tokio::test]
async fn a_busy_retry_never_sends_a_second_esc() {
    let s = boot(opts_on(), seed_chain).await;
    chain_up(&s).await;
    let id = pending_interrupt(&s, "after the esc").await;
    s.fake
        .busy_pastes
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let (st, v) = approve(s.addr, &id, None).await;
    assert_eq!((st, v["state"].as_str()), (200, Some("queued")), "{v}");
    assert_eq!(s.fake.keys().len(), 1, "the Esc went once");
    assert_eq!(s.fake.count("enter"), 0);
    // The target's turn ends: the held paste is retried.
    beat(s.addr, "child-1", "claude", "turn_end", Some("tchild")).await;
    until("the held interrupt is typed at turn_end", || {
        s.fake.count("enter") == 1
    })
    .await;
    assert_eq!(s.fake.keys().len(), 1, "a retry never sends a second Esc");
    assert_eq!(s.fake.count("paste"), 2, "busy once, then landed");
    assert_eq!(
        s.fake.ctrl_u_count(),
        2,
        "the busy paste landed nothing, so the retry clears the line again"
    );
}

#[tokio::test]
async fn a_waiting_target_gets_a_plain_send_with_no_key_and_the_act_says_so() {
    let s = boot(opts_on(), seed_chain).await;
    chain_up(&s).await;
    beat(s.addr, "child-1", "claude", "turn_end", Some("tchild")).await;
    let id = pending_interrupt(&s, "just a message").await;
    let (st, v) = approve(s.addr, &id, None).await;
    assert_eq!((st, v["state"].as_str()), (200, Some("delivered")), "{v}");
    assert!(s.fake.keys().is_empty(), "nothing to interrupt");
    assert_eq!(s.fake.pastes().len(), 1);
    assert_eq!(
        delivered_reason(&s.paths, &id).as_deref(),
        Some("not-working-plain-send")
    );
}

#[tokio::test]
async fn a_blocked_target_is_refused_with_zero_keys_and_zero_paste() {
    let s = boot(opts_on(), seed_chain).await;
    chain_up(&s).await;
    let id = pending_interrupt(&s, "while blocked").await;
    beat(s.addr, "child-1", "claude", "blocked", Some("tchild")).await;
    let (st, v) = approve(s.addr, &id, None).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["state"], "refused:target-blocked", "{v}");
    assert_untouched(&s, "blocked target");
}

#[tokio::test]
async fn a_finished_target_is_refused_409_with_the_resume_hint_and_never_typed_into() {
    let s = boot(opts_on(), seed_chain).await;
    chain_up(&s).await;
    // Pending first, finished afterwards: refused at approval time.
    let id = pending_interrupt(&s, "too late").await;
    beat(s.addr, "child-1", "claude", "end", Some("tchild")).await;
    let (st, v) = approve(s.addr, &id, None).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["state"], "refused:target-finished", "{v}");
    assert_untouched(&s, "finished at approval");
    // A new request to the finished session: 409 with the hint.
    let (st, v) = post_start(
        s.addr,
        &interrupt_body("child-1", "second try", Some("stranger-1")),
        false,
    )
    .await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:target-finished");
    assert!(
        v["detail"].as_str().unwrap_or_default().contains("resume"),
        "{v}"
    );
    assert_untouched(&s, "finished at the request");
}

#[tokio::test]
async fn a_harness_nobody_observed_an_interrupt_on_is_refused_unsupported() {
    let s = boot(opts_on(), |_| {}).await;
    bind(&s, "codex-1", "codex", "tcx", false).await;
    let (st, v) = post_start(s.addr, &interrupt_body("codex-1", "hi", None), true).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:interrupt-unsupported");
    assert_untouched(&s, "unsupported harness");
}

#[tokio::test]
async fn approval_rechecks_pause_hands_off_and_a_stopped_chain() {
    // Pause set after the act was recorded.
    let s = boot(opts_on(), seed_chain).await;
    chain_up(&s).await;
    let id = pending_interrupt(&s, "a").await;
    assert_eq!(operator_post(s.addr, "pause").await, 200);
    let (_, v) = approve(s.addr, &id, None).await;
    assert_eq!(v["state"], "refused:dispatch-paused", "{v}");
    assert_untouched(&s, "paused at approval");
    // ... and a new interrupt during a pause is a 503.
    let (st, v) = post_start(
        s.addr,
        &interrupt_body("child-1", "b", Some("stranger-1")),
        false,
    )
    .await;
    assert_eq!(st, 503, "{v}");

    // Hands-off.
    let s = boot(opts_on(), seed_chain).await;
    chain_up(&s).await;
    let id = pending_interrupt(&s, "c").await;
    let (st, _) = consent_post(
        s.addr,
        "hands-off",
        Some(json!({"session_id": "child-1", "on": true})),
        true,
    )
    .await;
    assert_eq!(st, 200);
    let (_, v) = approve(s.addr, &id, None).await;
    assert_eq!(v["state"], "refused:hands-off", "{v}");
    assert_untouched(&s, "hands-off at approval");

    // The target's chain was stopped meanwhile.
    let s = boot(opts_on(), seed_chain).await;
    chain_up(&s).await;
    let id = pending_interrupt(&s, "d").await;
    let (st, v) = post_start(s.addr, &stop_body("d-1", Some("parent-1")), false).await;
    assert_eq!(st, 202, "{v}");
    let (_, v) = approve(s.addr, &id, None).await;
    assert_eq!(v["state"], "refused:target-stopped", "{v}");
    assert_untouched(&s, "stopped at approval");
}

#[tokio::test]
async fn an_edited_approve_pastes_the_operators_words_and_a_lost_text_needs_one() {
    let s = boot(opts_on(), |paths| {
        seed_chain(paths);
        seed_pending_interrupt(paths, "stranger-1", "child-1", "the old words", 10);
    })
    .await;
    chain_up(&s).await;
    let id = rows_of(&s.paths, Kind::Interrupt)[0].id.clone();
    // The raw text died with the previous process: never the scrubbed copy.
    let (st, v) = approve(s.addr, &id, None).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:text-lost");
    assert!(approve_rows(&s.paths).is_empty(), "nothing is written");
    assert_untouched(&s, "text lost");
    // The operator can still approve with words of their own.
    let (st, v) = approve(s.addr, &id, Some(json!({"text": "fresh words"}))).await;
    assert_eq!((st, v["state"].as_str()), (200, Some("delivered")), "{v}");
    assert_eq!(s.fake.keys().len(), 1);
    assert_eq!(
        s.fake.pastes(),
        vec![format!(
            "[kb-dispatch {id} from claude session stranger-1 (claimed), edited by operator]\nfresh words"
        )]
    );
    assert_eq!(approve_rows(&s.paths)[0].reason.as_deref(), Some("edited"));
}

#[tokio::test]
async fn the_rate_cap_a_duplicate_and_a_cycle_apply_as_for_send() {
    let s = boot(opts_on(), seed_chain).await;
    chain_up(&s).await;
    // Duplicate: the same text to the same target twice.
    let (st, _) = post_start(
        s.addr,
        &interrupt_body("child-1", "same words", Some("stranger-1")),
        false,
    )
    .await;
    assert_eq!(st, 202);
    let (st, v) = post_start(
        s.addr,
        &interrupt_body("child-1", "same words", Some("stranger-1")),
        false,
    )
    .await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:duplicate");
    // Rate cap: two acts so far (one refused), four more fill the minute.
    for i in 0..4 {
        let (st, v) = post_start(
            s.addr,
            &interrupt_body("child-1", &format!("words {i}"), Some("stranger-1")),
            false,
        )
        .await;
        assert_eq!(st, 202, "act {i}: {v}");
    }
    let (st, v) = post_start(
        s.addr,
        &interrupt_body("child-1", "one too many", Some("stranger-1")),
        false,
    )
    .await;
    assert_eq!(st, 429, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:rate-cap");
    assert_untouched(&s, "rate cap / duplicate");

    // Cycle: child-1 sent gc-1 a message; gc-1 interrupting child-1 closes it.
    let s = boot(opts_on(), seed_chain).await;
    chain_up(&s).await;
    beat(s.addr, "gc-1", "claude", "turn_end", Some("tgc")).await;
    let (st, v) = post_start(s.addr, &send_body("gc-1", "hi", Some("child-1")), false).await;
    assert_eq!((st, v["state"].as_str()), (202, Some("delivered")), "{v}");
    let (st, v) = post_start(
        s.addr,
        &interrupt_body("child-1", "back at you", Some("gc-1")),
        false,
    )
    .await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:cycle");
    assert!(s.fake.keys().is_empty());
}

#[tokio::test]
async fn interrupt_text_reaches_the_runner_only_never_disk_or_a_log() {
    let _ = capture();
    let s = boot(opts_on(), seed_chain).await;
    chain_up(&s).await;
    let sentinel = format!("ghp_{}", "Q9r8S7t6U5".repeat(4).get(..36).unwrap());
    let id = pending_interrupt(&s, &format!("secret {sentinel}")).await;
    // The card hides the token, so the raw words are never released as they
    // are: no key, no paste. The operator's own words are.
    let (st, v) = approve(s.addr, &id, None).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:text-redacted");
    assert!(s.fake.keys().is_empty() && s.fake.pastes().is_empty());
    let words = json!({"text": format!("mine {sentinel}")});
    let (st, v) = approve(s.addr, &id, Some(words)).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(s.fake.pastes().len(), 1);
    assert!(
        s.fake.pastes()[0].contains(&sentinel),
        "the runner got the raw text"
    );
    assert!(!captured().contains(&sentinel), "never in a log");
    let mut hits = Vec::new();
    walk(s._tmp.path(), sentinel.as_bytes(), &mut hits);
    assert!(hits.is_empty(), "sentinel on disk: {hits:?}");
    let log = captured();
    assert!(
        log.lines()
            .any(|l| l.contains("dispatch::audit") && l.contains("interrupt")),
        "an audit line names the kind"
    );
}

// ------------------------------------------------------------ omp outside kb-term

#[tokio::test]
async fn an_approved_interrupt_to_an_omp_session_outside_kb_term_is_claimed_once_with_the_flag() {
    let s = boot(opts_on(), |_| {}).await;
    omp_up(s.addr, "omp-ext-1").await;
    // Never free, never held before the tap: the operator's own POST waits.
    let (st, v) = post_start(
        s.addr,
        &interrupt_body("omp-ext-1", "new brief", None),
        true,
    )
    .await;
    assert_eq!(
        (st, v["state"].as_str()),
        (202, Some("pending-operator")),
        "{v}"
    );
    let id = v["id"].as_str().unwrap().to_string();
    let (st, v) = claim(s.addr, &id, "omp-ext-1").await;
    assert_eq!(st, 409, "nothing to claim before the approve: {v}");

    let (st, v) = approve(s.addr, &id, None).await;
    assert_eq!((st, v["state"].as_str()), (200, Some("queued")), "{v}");
    assert!(s.fake.keys().is_empty(), "the runner is never involved");
    assert_eq!(s.fake.count("paste"), 0);

    let (st, c) = claim(s.addr, &id, "omp-ext-1").await;
    assert_eq!(st, 200, "{c}");
    assert_eq!(c["interrupt"], true, "{c}");
    assert_eq!(
        c["text"],
        format!("[kb-dispatch {id} from operator]\nnew brief")
    );
    // Once.
    let (st, v) = claim(s.addr, &id, "omp-ext-1").await;
    assert_eq!(st, 409, "{v}");
    // The extension that cannot abort says so: the act is refused by name.
    let (st, v) = report(
        s.addr,
        &id,
        "omp-ext-1",
        "failed",
        Some("interrupt-unsupported"),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(state_of(&s.paths, &id), "refused:interrupt-unsupported");
}

#[tokio::test]
async fn a_plain_claim_carries_no_interrupt_key_and_a_non_loopback_token_claim_carries_it() {
    let s = boot(opts_on(), |paths| {
        std::fs::create_dir_all(&paths.config).unwrap();
        std::fs::write(paths.token_file(), TOKEN).unwrap();
    })
    .await;
    omp_up(s.addr, "omp-ext-1").await;
    let (st, v) = op_send(s.addr, "omp-ext-1", "plain").await;
    assert_eq!(st, 202, "{v}");
    let plain = v["id"].as_str().unwrap().to_string();
    let (st, c) = claim(s.addr, &plain, "omp-ext-1").await;
    assert_eq!(st, 200, "{c}");
    assert!(
        c.get("interrupt").is_none(),
        "a bare reply keeps its shape: {c}"
    );

    let (st, v) = post_start(
        s.addr,
        &interrupt_body("omp-ext-1", "stop and read", None),
        true,
    )
    .await;
    assert_eq!(st, 202, "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    let (st, _) = approve(s.addr, &id, None).await;
    assert_eq!(st, 200);
    let (st, v) = seam(
        s.addr,
        &id,
        "claim",
        &json!({"session_id": "omp-ext-1"}),
        &XFF,
    )
    .await;
    // A token holder off loopback (2026-12-15 ruling) is admitted and gets
    // the same answer, interrupt flag included; the hold is then consumed.
    assert_eq!((st, &v["interrupt"]), (200, &json!(true)), "{v}");
    assert!(
        v["text"].as_str().unwrap().ends_with("stop and read"),
        "{v}"
    );
    let (st, _) = claim(s.addr, &id, "omp-ext-1").await;
    assert_eq!(st, 409, "claimed once");
}
