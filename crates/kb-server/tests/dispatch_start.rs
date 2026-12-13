//! kbt2 DISP22 — `POST /api/dispatch` (`kind=start`) over the REAL router
//! with a stateful fake unix runner. The in-process daemon runs with
//! `[dispatch]` and `[terminal]` on; the fake runner records every request
//! (so "no paste before the start beat" is a fact about the wire), `launch`
//! adds a row after a delay (widening the check/spawn race the launch lock
//! closes), and a child's `start` beat is posted by the test itself.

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
    fn last_term(&self) -> String {
        self.rows
            .lock()
            .unwrap()
            .last()
            .map(|r| r["id"].as_str().unwrap().to_string())
            .expect("a launched terminal")
    }
}

fn row(id: &str) -> Value {
    json!({
        "id": id, "harness": "claude", "cwd": "/work/proj", "pane_pid": PANE_PID,
        "cols": 120, "rows": 40, "pane_dead": false,
    })
}

fn spawn_fake(dir: &std::path::Path, initial: Vec<Value>) -> Fake {
    let socket = dir.join("runner.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let rows = Arc::new(Mutex::new(initial));
    let reqs: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let (r2, q2) = (rows.clone(), reqs.clone());
    tokio::spawn(async move {
        let seq = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let (rows, reqs, seq) = (r2.clone(), q2.clone(), seq.clone());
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
                        rows.lock().unwrap().push(row(&id));
                        json!({"status": "ok", "data": {"id": id}})
                    }
                    "viewer_open" | "viewer_close" | "paste" | "enter" => {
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
    Fake { socket, rows, reqs }
}

// ------------------------------------------------------------ boot

struct Opts {
    dispatch: bool,
    terminal: bool,
    max_terms: Option<u64>,
}

impl Opts {
    fn on() -> Self {
        Opts {
            dispatch: true,
            terminal: true,
            max_terms: None,
        }
    }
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

fn start_body(prompt: &str) -> Value {
    json!({"kind": "start", "harness": "claude", "cwd": "/work/proj", "prompt": prompt})
}

fn agent_body(prompt: &str, sid: &str) -> Value {
    let mut b = start_body(prompt);
    b["session_id"] = json!(sid);
    b
}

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

#[tokio::test]
async fn off_is_a_bodiless_404_before_the_body_and_the_ledger() {
    let s = boot(
        Opts {
            dispatch: false,
            ..Opts::on()
        },
        |_| {},
    )
    .await;
    for body in [start_body("hi"), json!({"garbage": true})] {
        let resp = reqwest::Client::new()
            .post(format!("http://{}/api/dispatch", s.addr))
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 404);
        assert!(resp.headers().get("content-type").is_none());
        assert!(resp.text().await.unwrap().is_empty(), "bodiless");
    }
    assert!(
        !s.paths.dispatch_dir().exists(),
        "a disabled daemon never creates the dispatch dir"
    );
    assert!(s.fake.ops().is_empty(), "the runner was never dialled");
}

#[tokio::test]
async fn bad_inputs_are_400_and_never_reach_the_ledger_or_the_runner() {
    let s = boot(Opts::on(), |_| {}).await;
    let long = "a".repeat(129);
    let mut cases: Vec<Value> = Vec::new();
    for bad in [
        "a;b",
        "a$(id)",
        "a\nb",
        "a b",
        "a`b`",
        "a|b",
        "-lead",
        long.as_str(),
    ] {
        cases.push(agent_body("hi", bad));
        let mut parent = start_body("hi");
        parent["parent_session"] = json!(bad);
        cases.push(parent);
    }
    cases.push(start_body(""));
    cases.push(start_body("   "));
    cases.push(start_body("/clear"));
    cases.push(start_body("  @file"));
    // Control bytes the runner would refuse after the terminal was launched.
    cases.push(start_body("line one\r\nline two"));
    cases.push(start_body("red \u{1b}[31mtext"));
    cases.push(start_body("del \u{7f} char"));
    cases.push(start_body(&"x".repeat(32 * 1024)));
    let mut b = start_body("hi");
    b["harness"] = json!("codex");
    cases.push(b);
    let mut b = start_body("hi");
    b["cwd"] = json!("relative/dir");
    cases.push(b);
    let mut b = start_body("hi");
    b["kind"] = json!("send");
    cases.push(b);
    let mut b = start_body("hi");
    b["surprise"] = json!(1);
    cases.push(b);
    for body in &cases {
        for operator in [true, false] {
            let (status, v) = post_start(s.addr, body, operator).await;
            assert_eq!(status, 400, "{body} -> {v}");
            assert_eq!(problem_type(&v), "urn:kb:errors:bad-request", "{v}");
        }
    }
    assert!(ledger_rows(&s.paths).is_empty(), "no row for a bad request");
    assert!(s.fake.ops().is_empty());
}

#[tokio::test]
async fn an_unknown_agent_start_is_recorded_pending_and_never_launched() {
    let _ = capture();
    let s = boot(Opts::on(), |_| {}).await;
    // No session id: an unknown sender. An unregistered session id: a
    // claimed sender nobody knows. A foreign parent session for a KNOWN
    // sender: not its own chain.
    beat(s.addr, "known-1", "start", None).await;
    let mut foreign = agent_body("hi", "known-1");
    foreign["parent_session"] = json!("someone-else");
    for body in [
        start_body("hi"),
        agent_body("hi", "unregistered-1"),
        foreign,
    ] {
        let (status, v) = post_start(s.addr, &body, false).await;
        assert_eq!(status, 202, "{v}");
        assert_eq!(v["state"], "pending-operator", "{v}");
        assert!(v["id"].as_str().unwrap().starts_with("d-"));
        assert!(
            v["text"].as_str().unwrap().contains("kb dispatch wait d-"),
            "{v}"
        );
    }
    assert_eq!(s.fake.count("launch"), 0, "nothing launched");
    let rows = ledger_rows(&s.paths);
    let starts: Vec<&Row> = rows.iter().filter(|r| r.kind == Kind::Start).collect();
    assert_eq!(starts.len(), 3);
    for r in &starts {
        assert_eq!(r.consent, Consent::Operator);
        assert_ne!(r.from.strength, Strength::Operator, "never operator");
    }
    assert_eq!(starts[0].from.kind, FromKind::Unknown);
    assert_eq!(starts[1].from.kind, FromKind::Session);
    assert_eq!(starts[1].from.id, "unregistered-1");
    assert_eq!(starts[2].from.harness, "claude", "from the live registry");
    let raw = std::fs::read_to_string(s.paths.dispatch_ledger_file()).unwrap();
    assert!(!raw.contains("verified"), "there is no verified label");
}

#[tokio::test]
async fn an_agent_is_never_labelled_operator_and_the_operator_never_claimed() {
    let s = boot(Opts::on(), |_| {}).await;
    let (st, v) = post_start(s.addr, &start_body("from the spa"), true).await;
    assert_eq!(st, 202, "{v}");
    assert_eq!(v["state"], "queued", "the operator is free: {v}");
    let text = v["text"].as_str().unwrap();
    assert!(text.contains("operator"), "{text}");
    let rows = ledger_rows(&s.paths);
    let op = rows.iter().find(|r| r.kind == Kind::Start).unwrap();
    assert_eq!(op.from.kind, FromKind::Operator);
    assert_eq!(op.from.strength, Strength::Operator);
    assert_eq!(op.consent, Consent::Free);
    // The same body without the SPA's Origin + intent is an agent.
    let (st, v) = post_start(s.addr, &start_body("from a script"), false).await;
    assert_eq!(st, 202, "{v}");
    assert_eq!(v["state"], "pending-operator");
    let rows = ledger_rows(&s.paths);
    let starts: Vec<&Row> = rows.iter().filter(|r| r.kind == Kind::Start).collect();
    assert_eq!(starts[1].from.strength, Strength::Claimed);
    // A wrong Origin is not the operator either.
    let resp = reqwest::Client::new()
        .post(format!("http://{}/api/dispatch", s.addr))
        .header("Origin", "http://evil.example")
        .header("x-kb-intent", "terminal")
        .json(&start_body("forged"))
        .send()
        .await
        .unwrap();
    // The origin middleware refuses a foreign Origin outright: it is never
    // recorded as an operator act (nor as anything else).
    assert_eq!(resp.status().as_u16(), 403);
    let starts = ledger_rows(&s.paths)
        .iter()
        .filter(|r| r.kind == Kind::Start)
        .count();
    assert_eq!(starts, 2, "the forged request left no row");
}

#[tokio::test]
async fn a_known_agent_session_starts_a_free_child_terminal() {
    let s = boot(Opts::on(), |_| {}).await;
    beat(s.addr, "parent-1", "start", None).await;
    let (st, v) = post_start(s.addr, &agent_body("child work", "parent-1"), false).await;
    assert_eq!(st, 202, "{v}");
    assert_eq!(v["state"], "queued", "{v}");
    let text = v["text"].as_str().unwrap();
    assert!(
        text.contains("claimed claude session parent-1"),
        "who is named: {text}"
    );
    assert_eq!(s.fake.count("launch"), 1);
    assert_eq!(s.fake.count("paste"), 0, "no paste before the start beat");
    let rows = ledger_rows(&s.paths);
    let act = rows.iter().find(|r| r.kind == Kind::Start).unwrap();
    assert_eq!(act.consent, Consent::Free);
    assert_eq!(act.depth, 1, "a new agent root");
    // Ledger first: the act row precedes the queued outcome.
    let order: Vec<(Kind, Option<OutcomeState>)> = rows.iter().map(|r| (r.kind, r.state)).collect();
    assert_eq!(
        order,
        vec![
            (Kind::Start, None),
            (Kind::Outcome, Some(OutcomeState::Queued))
        ]
    );
}

#[tokio::test]
async fn the_first_prompt_waits_for_the_start_beat_then_binds_the_session() {
    let _ = capture();
    let s = boot(Opts::on(), |_| {}).await;
    let sentinel = format!("ghp_{}", "a1B2c3D4e5".repeat(4).get(..36).unwrap());
    let mut body = start_body(&format!("please use {sentinel} to say hi"));
    body["cwd"] = json!("/work/uniqprojfirst");
    let (st, v) = post_start(s.addr, &body, true).await;
    assert_eq!(st, 202, "{v}");
    assert_eq!(v["id"], "d-1");
    let term = s.fake.last_term();
    // Four seconds with no beat: the runner saw the launch and nothing typed.
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(s.fake.count("launch"), 1);
    assert!(s.fake.pastes().is_empty(), "never typed before the beat");
    assert_eq!(s.fake.count("enter"), 0);

    // The child's start beat binds its session to the terminal.
    prime_directory(s.addr).await;
    beat(s.addr, "child-1", "start", Some(&term)).await;
    let deadline = std::time::Instant::now() + Duration::from_secs(40);
    while s.fake.pastes().is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "no paste after the start beat: {:?}",
            s.fake.ops()
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let pasted = s.fake.pastes();
    assert_eq!(pasted.len(), 1);
    assert!(
        pasted[0].starts_with("[kb-dispatch d-1 from operator]\nplease use "),
        "{:?}",
        pasted[0]
    );
    assert!(
        pasted[0].contains(&sentinel),
        "the runner gets the raw text"
    );
    // viewer_open precedes paste precedes enter.
    let ops = s.fake.ops();
    let at = |op: &str| ops.iter().position(|o| o == op).unwrap();
    assert!(at("launch") < at("viewer_open") && at("viewer_open") < at("paste"));
    let enter_deadline = std::time::Instant::now() + Duration::from_secs(10);
    while s.fake.count("enter") == 0 {
        assert!(std::time::Instant::now() < enter_deadline, "no enter");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // The delivered row carries the bound child and the terminal.
    let row_deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !ledger_rows(&s.paths)
        .iter()
        .any(|r| r.state == Some(OutcomeState::Delivered))
    {
        assert!(std::time::Instant::now() < row_deadline, "no delivered row");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let rows = ledger_rows(&s.paths);
    let delivered = rows
        .iter()
        .find(|r| r.kind == Kind::Outcome && r.state == Some(OutcomeState::Delivered))
        .expect("a delivered row");
    let to = delivered.to.as_ref().unwrap();
    assert_eq!(to.term_id.as_deref(), Some(term.as_str()));
    assert_eq!(to.session_id.as_deref(), Some("child-1"));
    assert_eq!(delivered.of.as_deref(), Some("d-1"));

    // No raw secret on disk or in any log line; one audit line per act.
    let mut hits = Vec::new();
    walk(s._tmp.path(), sentinel.as_bytes(), &mut hits);
    assert!(hits.is_empty(), "sentinel on disk: {hits:?}");
    let log = captured();
    assert!(!log.contains(&sentinel), "sentinel in a log line");
    let audit: Vec<&str> = log
        .lines()
        .filter(|l| l.contains("dispatch::audit") && l.contains("uniqprojfirst"))
        .collect();
    assert_eq!(audit.len(), 1, "one audit line for the act: {audit:?}");
    assert!(audit[0].contains("delivered"), "{}", audit[0]);
    assert!(audit[0].contains("operator"), "{}", audit[0]);
    assert!(!audit[0].contains("/work/"), "no full path: {}", audit[0]);
}

#[tokio::test]
async fn paused_refuses_503_with_an_outcome_row_and_launches_nothing() {
    let s = boot(Opts::on(), |paths| {
        let l = DispatchLedger::open(paths).unwrap();
        let mut p = NewRow::new(
            100,
            Kind::Policy,
            Actor {
                kind: FromKind::Operator,
                id: "op".into(),
                harness: String::new(),
                strength: Strength::Operator,
            },
        );
        p.reason = Some("pause".into());
        p.consent = Consent::Free;
        l.append(p).unwrap();
    })
    .await;
    let (st, v) = post_start(s.addr, &start_body("hi"), true).await;
    assert_eq!(st, 503, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:dispatch-paused");
    assert_eq!(s.fake.count("launch"), 0);
    let rows = ledger_rows(&s.paths);
    let kinds: Vec<(Kind, Option<OutcomeState>, Option<String>)> = rows
        .iter()
        .map(|r| (r.kind, r.state, r.reason.clone()))
        .collect();
    assert_eq!(
        kinds,
        vec![
            (Kind::Policy, None, Some("pause".into())),
            (Kind::Start, None, None),
            (
                Kind::Outcome,
                Some(OutcomeState::Refused),
                Some("dispatch-paused".into())
            ),
        ]
    );
}

#[tokio::test]
async fn a_disabled_terminal_tier_refuses_409_after_recording_the_act() {
    let s = boot(
        Opts {
            terminal: false,
            ..Opts::on()
        },
        |_| {},
    )
    .await;
    let (st, v) = post_start(s.addr, &start_body("hi"), true).await;
    assert_eq!(st, 409, "{v}");
    assert!(v["detail"].as_str().unwrap().contains("terminal-disabled"));
    let rows = ledger_rows(&s.paths);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].reason.as_deref(), Some("terminal-disabled"));
    assert_eq!(s.fake.count("launch"), 0);
}

#[tokio::test]
async fn the_seventh_act_in_a_minute_from_one_sender_is_a_429_rate_cap() {
    let s = boot(Opts::on(), |_| {}).await;
    // Unregistered sender: every start is pending-operator, so only the
    // rate cap can refuse.
    for i in 0..6 {
        let (st, v) = post_start(s.addr, &agent_body("hi", "chatty-1"), false).await;
        assert_eq!(st, 202, "act {i}: {v}");
    }
    let (st, v) = post_start(s.addr, &agent_body("hi", "chatty-1"), false).await;
    assert_eq!(st, 429, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:rate-cap");
    // The refused act is a row with a named outcome, and counts too.
    let rows = ledger_rows(&s.paths);
    let last = rows.last().unwrap();
    assert_eq!(last.state, Some(OutcomeState::Refused));
    assert_eq!(last.reason.as_deref(), Some("rate-cap"));
    // Another sender and the operator are unaffected.
    let (st, _) = post_start(s.addr, &agent_body("hi", "calm-1"), false).await;
    assert_eq!(st, 202);
    let (st, _) = post_start(s.addr, &start_body("hi"), true).await;
    assert_eq!(st, 202);
}

// ------------------------------------------------------------ cap seeding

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

fn last_refusal(paths: &KbPaths) -> (Option<String>, usize) {
    let rows = ledger_rows(paths);
    let refused = rows
        .iter()
        .filter(|r| r.kind == Kind::Outcome && r.state == Some(OutcomeState::Refused))
        .count();
    (rows.last().and_then(|r| r.reason.clone()), refused)
}

#[tokio::test]
async fn a_fourth_child_under_one_root_is_a_429_children_cap_row() {
    let s = boot(Opts::on(), |paths| {
        let l = DispatchLedger::open(paths).unwrap();
        // root d-1 (operator-started, depth 0) bound session kid-1; three
        // siblings under it hold live terminals t1..t3.
        let root = seed_delivered(
            &l,
            Actor {
                kind: FromKind::Operator,
                id: "op".into(),
                harness: String::new(),
                strength: Strength::Operator,
            },
            (None, 0, None),
            "t0",
            "kid-1",
        );
        for (i, t) in ["t1", "t2", "t3"].iter().enumerate() {
            seed_delivered(
                &l,
                agent("kid-1"),
                (Some(root.id.as_str()), 1, Some(root.id.as_str())),
                t,
                &format!("sib-{i}"),
            );
        }
    })
    .await;
    {
        let mut rows = s.fake.rows.lock().unwrap();
        for t in ["t0", "t1", "t2", "t3"] {
            rows.push(row(t));
        }
    }
    beat(s.addr, "kid-1", "start", None).await;
    let (st, v) = post_start(s.addr, &agent_body("one more", "kid-1"), false).await;
    assert_eq!(st, 429, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:children-cap");
    assert_eq!(s.fake.count("launch"), 0, "nothing launched");
    let (reason, refused) = last_refusal(&s.paths);
    assert_eq!(reason.as_deref(), Some("children-cap"));
    assert_eq!(refused, 1);

    // A dead pane frees its slot: the same request is now admitted.
    s.fake.rows.lock().unwrap()[1]["pane_dead"] = json!(true);
    let (st, v) = post_start(s.addr, &agent_body("one more", "kid-1"), false).await;
    assert_eq!(st, 202, "{v}");
    assert_eq!(s.fake.count("launch"), 1);
}

#[tokio::test]
async fn a_start_below_depth_three_is_a_429_depth_cap_row() {
    let s = boot(Opts::on(), |paths| {
        let l = DispatchLedger::open(paths).unwrap();
        let d1 = seed_delivered(&l, agent("top-1"), (None, 1, None), "t1", "s-1");
        let d2 = seed_delivered(
            &l,
            agent("s-1"),
            (Some(d1.id.as_str()), 2, Some(d1.id.as_str())),
            "t2",
            "s-2",
        );
        seed_delivered(
            &l,
            agent("s-2"),
            (Some(d2.id.as_str()), 3, Some(d1.id.as_str())),
            "t3",
            "s-3",
        );
    })
    .await;
    beat(s.addr, "s-3", "start", None).await;
    let (st, v) = post_start(s.addr, &agent_body("too deep", "s-3"), false).await;
    assert_eq!(st, 429, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:depth-cap");
    assert_eq!(s.fake.count("launch"), 0);
    let (reason, refused) = last_refusal(&s.paths);
    assert_eq!(reason.as_deref(), Some("depth-cap"));
    assert_eq!(refused, 1);
}

#[tokio::test]
async fn an_agent_that_is_no_dispatched_child_is_capped_on_its_own_open_starts() {
    let s = boot(Opts::on(), |paths| {
        let l = DispatchLedger::open(paths).unwrap();
        for (i, t) in ["t1", "t2", "t3"].iter().enumerate() {
            seed_delivered(&l, agent("solo-1"), (None, 1, None), t, &format!("c-{i}"));
        }
    })
    .await;
    {
        let mut rows = s.fake.rows.lock().unwrap();
        for t in ["t1", "t2", "t3"] {
            rows.push(row(t));
        }
    }
    beat(s.addr, "solo-1", "start", None).await;
    let (st, v) = post_start(s.addr, &agent_body("a fourth", "solo-1"), false).await;
    assert_eq!(st, 429, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:children-cap");
    assert_eq!(s.fake.count("launch"), 0);
    // Another sender is unaffected.
    beat(s.addr, "other-1", "start", None).await;
    let (st, v) = post_start(s.addr, &agent_body("fine", "other-1"), false).await;
    assert_eq!(st, 202, "{v}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_starts_and_launches_never_exceed_max_terms() {
    let s = boot(
        Opts {
            max_terms: Some(3),
            ..Opts::on()
        },
        |_| {},
    )
    .await;
    let addr = s.addr;
    let terms_launch = || async move {
        let resp = reqwest::Client::new()
            .post(format!("http://{addr}/api/terms"))
            .header("Origin", format!("http://{addr}"))
            .header("x-kb-intent", "terminal")
            .header("Content-Type", "application/json")
            .body(r#"{"harness":"omp","cwd":"/work/proj"}"#)
            .send()
            .await
            .unwrap();
        resp.status().as_u16()
    };
    let start = || async move { post_start(addr, &start_body("hi"), true).await.0 };
    let (a, b, c, d, e, f) = tokio::join!(
        start(),
        start(),
        terms_launch(),
        start(),
        terms_launch(),
        start()
    );
    let all = [a, b, c, d, e, f];
    let admitted = all.iter().filter(|s| matches!(**s, 201 | 202)).count();
    let capped = all.iter().filter(|s| **s == 429).count();
    assert_eq!(admitted, 3, "exactly max_terms admitted: {all:?}");
    assert_eq!(capped, 3, "the rest are 429: {all:?}");
    assert_eq!(s.fake.count("launch"), 3, "{all:?}");
    assert_eq!(s.fake.rows.lock().unwrap().len(), 3);
    // Every refused START is a row with the named reason.
    let start_429 = [a, b, d, f].iter().filter(|s| **s == 429).count();
    let rows = ledger_rows(&s.paths);
    let refused = rows
        .iter()
        .filter(|r| r.reason.as_deref() == Some("terminal-cap"))
        .count();
    assert_eq!(refused, start_429, "{all:?}");
}

#[tokio::test]
async fn a_pending_start_audit_line_names_the_act_and_never_the_prompt() {
    let _ = capture();
    let s = boot(Opts::on(), |_| {}).await;
    let sentinel = format!("ghp_{}", "Z9y8X7w6V5".repeat(4).get(..36).unwrap());
    let mut body = agent_body(&format!("secret {sentinel}"), "audited-1");
    body["cwd"] = json!("/secret/parent/auditproj");
    let (st, v) = post_start(s.addr, &body, false).await;
    assert_eq!(st, 202, "{v}");
    let log = captured();
    let lines: Vec<&str> = log
        .lines()
        .filter(|l| l.contains("dispatch::audit") && l.contains("auditproj"))
        .collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    for want in ["pending-operator", "audited-1", "claimed", "start"] {
        assert!(lines[0].contains(want), "{want}: {}", lines[0]);
    }
    assert!(!lines[0].contains("/secret/parent"), "{}", lines[0]);
    assert!(!log.contains(&sentinel));
    let mut hits = Vec::new();
    walk(s._tmp.path(), sentinel.as_bytes(), &mut hits);
    assert!(hits.is_empty(), "sentinel on disk: {hits:?}");
}
