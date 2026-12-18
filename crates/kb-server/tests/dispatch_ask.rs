//! kbt2 DISP36 — the daemon half of a side question by linked fork, over the
//! REAL router. `kind=ask` records an act (consent as `send`, nothing pasted
//! or held); once it is released `POST /api/dispatch/{id}/fork` hands the
//! asking CLI the resume id and cwd, once, loopback or the daemon token; `fork-report`
//! records the fork's answer as a `reply` linked to the ask. A fake runner
//! proves the runner is never involved, and a source scan proves the daemon
//! spawns no process.

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, DispatchSection, KbConfig, KbSection, TerminalSection,
    UiSection,
};
use kb_core::dispatch::{
    Actor, Consent, DispatchLedger, FromKind, Kind, NewRow, OutcomeState, Row, Strength, Target,
};
use kb_core::paths::KbPaths;
use kb_core::storage::sqlite::{Db, SessionRow};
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
    #[allow(dead_code)]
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
                        rows.lock().unwrap().push(row(&id, "claude"));
                        json!({"status": "ok", "data": {"id": id}})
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
    Fake { socket, rows, reqs }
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

/// POST `/api/dispatch/{id}/{verb}`; `extra` are request headers.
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

fn daemon() -> Actor {
    Actor {
        kind: FromKind::Unknown,
        id: "daemon".into(),
        harness: String::new(),
        strength: Strength::Claimed,
    }
}

/// d-1 start by `parent-1` (bound child `child-1`), d-2 its delivered
/// outcome, d-3 a start by `parent-1` that never bound a child.
fn seed_chain(paths: &KbPaths) {
    let l = DispatchLedger::open(paths).unwrap();
    let now = chrono::Utc::now().timestamp() - 7200;
    let parent = Actor {
        kind: FromKind::Session,
        id: "parent-1".into(),
        harness: "claude".into(),
        strength: Strength::Claimed,
    };
    let start = |n: i64| {
        let mut r = NewRow::new(now - n, Kind::Start, parent.clone());
        r.consent = Consent::Free;
        r.depth = 1;
        r.to = Some(Target {
            session_id: None,
            term_id: Some("t1".into()),
            harness: "claude".into(),
            cwd_basename: "proj".into(),
        });
        r.body_raw = Some("first prompt");
        r
    };
    l.append(start(5)).unwrap();
    let mut o = NewRow::new(now - 4, Kind::Outcome, daemon());
    o.of = Some("d-1".into());
    o.state = Some(OutcomeState::Delivered);
    o.to = Some(Target {
        session_id: Some("child-1".into()),
        term_id: Some("t1".into()),
        harness: "claude".into(),
        cwd_basename: "proj".into(),
    });
    l.append(o).unwrap();
    l.append(start(3)).unwrap();
}

/// A daemon over the seeded chain with `parent-1` and `child-1` live.
async fn chain_stack() -> Stack {
    let s = boot(opts_on(), seed_chain).await;
    beat(s.addr, "parent-1", "claude", "start", None).await;
    beat(s.addr, "child-1", "claude", "start", None).await;
    s
}

async fn ask(
    addr: std::net::SocketAddr,
    to: &str,
    text: &str,
    sid: Option<&str>,
    operator: bool,
) -> (u16, Value) {
    let mut b = json!({"kind": "ask", "to": to, "text": text});
    if let Some(s) = sid {
        b["session_id"] = json!(s);
    }
    post_start(addr, &b, operator).await
}

fn sid_body(sid: Option<&str>) -> Value {
    match sid {
        Some(s) => json!({"session_id": s}),
        None => json!({}),
    }
}

async fn fork(addr: std::net::SocketAddr, id: &str, sid: Option<&str>) -> (u16, Value) {
    seam(addr, id, "fork", &sid_body(sid), &[]).await
}

async fn fork_report(
    addr: std::net::SocketAddr,
    id: &str,
    sid: Option<&str>,
    mut body: Value,
) -> (u16, Value) {
    if let Some(s) = sid {
        body["session_id"] = json!(s);
    }
    seam(addr, id, "fork-report", &body, &[]).await
}

async fn operator_post(addr: std::net::SocketAddr, path: &str) -> u16 {
    reqwest::Client::new()
        .post(format!("http://{addr}/api/dispatch/{path}"))
        .header("Origin", format!("http://{addr}"))
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
}

/// A released ask by `parent-1` of its own child: `(stack, act id)`.
async fn free_ask(text: &str) -> (Stack, String) {
    let s = chain_stack().await;
    let (st, v) = ask(s.addr, "child-1", text, Some("parent-1"), false).await;
    assert_eq!((st, v["state"].as_str()), (202, Some("queued")), "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    (s, id)
}

fn rows_of(paths: &KbPaths, f: impl Fn(&Row) -> bool) -> Vec<Row> {
    ledger_rows(paths).into_iter().filter(|r| f(r)).collect()
}

fn no_runner_traffic(s: &Stack) {
    for op in ["paste", "enter", "launch", "viewer_open", "keys"] {
        assert_eq!(
            s.fake.count(op),
            0,
            "the runner saw {op}: {:?}",
            s.fake.ops()
        );
    }
}

// ------------------------------------------------------------ tests

#[tokio::test]
async fn off_is_a_bodiless_404_for_ask_fork_and_fork_report() {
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
        .header("Content-Type", "application/json")
        .body(json!({"kind": "ask", "to": "x", "text": "q"}).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 404);
    assert!(resp.bytes().await.unwrap().is_empty());
    for verb in ["fork", "fork-report"] {
        let resp = reqwest::Client::new()
            .post(format!("http://{}/api/dispatch/d-1/{verb}", s.addr))
            .body("not even json")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 404, "{verb}");
        assert!(resp.bytes().await.unwrap().is_empty(), "{verb}: bodiless");
    }
    assert!(ledger_rows(&s.paths).is_empty());
}

#[tokio::test]
async fn an_ask_of_an_own_child_is_free_queued_labelled_and_pastes_nothing() {
    let (s, id) = free_ask("what did I tell you?").await;
    assert_eq!(state_of(&s.paths, &id), "queued");
    no_runner_traffic(&s);
    let acts = rows_of(&s.paths, |r| r.kind == Kind::Ask);
    assert_eq!(acts.len(), 1);
    let a = &acts[0];
    assert_eq!((a.consent, a.from.id.as_str()), (Consent::Free, "parent-1"));
    assert_eq!(
        a.to.as_ref().and_then(|t| t.session_id.as_deref()),
        Some("child-1")
    );
    assert_eq!(a.body.as_ref().unwrap().scrubbed, "what did I tell you?");
    let v = show(s.addr, &id).await;
    assert_eq!(v["kind"], "ask");
    assert_eq!(v["side_question"]["of_session"], "child-1");
    assert!(v["side_question"].get("fork_session_id").is_none());
    assert!(
        v["text"]
            .as_str()
            .unwrap()
            .contains("side-question of child-1"),
        "{v}"
    );
    // The reply of the 202 carries the same daemon-composed label.
    let (st, again) = ask(s.addr, "child-1", "and another?", Some("parent-1"), false).await;
    assert_eq!(st, 202, "{again}");
    assert!(again["text"]
        .as_str()
        .unwrap()
        .contains("side-question of child-1"));
}

#[tokio::test]
async fn a_stranger_waits_for_the_operator_and_approve_only_appends_a_row() {
    let s = chain_stack().await;
    let (st, v) = ask(s.addr, "child-1", "may I ask?", Some("stranger-1"), false).await;
    assert_eq!(
        (st, v["state"].as_str()),
        (202, Some("pending-operator")),
        "{v}"
    );
    let id = v["id"].as_str().unwrap().to_string();
    // Not released: no fork, nothing begun.
    let (st, f) = fork(s.addr, &id, Some("stranger-1")).await;
    assert_eq!(st, 409, "{f}");
    assert_eq!(problem_type(&f), "urn:kb:errors:not-released");
    assert!(f.get("resume_id").is_none() && f.get("cwd").is_none());
    assert!(rows_of(&s.paths, |r| r.reason.as_deref() == Some("fork-started")).is_empty());
    // The operator's tap releases it; nothing is delivered anywhere.
    assert_eq!(operator_post(s.addr, &format!("{id}/approve")).await, 200);
    assert_eq!(state_of(&s.paths, &id), "queued");
    no_runner_traffic(&s);
    let (st, f) = fork(s.addr, &id, Some("stranger-1")).await;
    assert_eq!(st, 200, "{f}");
    // A denied ask never runs.
    let (st, v) = ask(
        s.addr,
        "child-1",
        "may I ask again?",
        Some("stranger-1"),
        false,
    )
    .await;
    assert_eq!(st, 202, "{v}");
    let id2 = v["id"].as_str().unwrap().to_string();
    assert_eq!(operator_post(s.addr, &format!("{id2}/deny")).await, 200);
    assert_eq!(state_of(&s.paths, &id2), "refused:denied");
    let (st, f) = fork(s.addr, &id2, Some("stranger-1")).await;
    assert_eq!(st, 409, "{f}");
    assert_eq!(problem_type(&f), "urn:kb:errors:not-released");
    no_runner_traffic(&s);
}

#[tokio::test]
async fn begin_hands_out_the_resume_id_and_cwd_once_and_only_in_its_own_answer() {
    let (s, id) = free_ask("q").await;
    let (st, f) = fork(s.addr, &id, Some("parent-1")).await;
    assert_eq!(st, 200, "{f}");
    assert_eq!(
        f,
        json!({
            "id": id, "harness": "claude", "resume_id": "child-1",
            "cwd": "/work/proj", "to_session": "child-1",
        })
    );
    assert_eq!(state_of(&s.paths, &id), "delivered");
    let begun = rows_of(&s.paths, |r| r.reason.as_deref() == Some("fork-started"));
    assert_eq!(begun.len(), 1);
    assert_eq!(begun[0].of.as_deref(), Some(id.as_str()));
    assert_eq!(begun[0].from.id, "parent-1");
    // Once.
    let (st, f2) = fork(s.addr, &id, Some("parent-1")).await;
    assert_eq!(st, 409, "{f2}");
    assert_eq!(problem_type(&f2), "urn:kb:errors:already-started");
    // The full cwd is in no read of the ledger.
    let list = reqwest::get(format!("http://{}/api/dispatch", s.addr))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let shown = show(s.addr, &id).await.to_string();
    for read in [list, shown] {
        assert!(!read.contains("/work/proj"), "{read}");
    }
    let raw = std::fs::read_to_string(s.paths.dispatch_ledger_file()).unwrap();
    assert!(
        !raw.contains("/work/proj"),
        "the ledger never stores the cwd"
    );
    no_runner_traffic(&s);
}

#[tokio::test]
async fn only_the_asker_can_begin_and_a_wrong_caller_changes_nothing() {
    let (s, id) = free_ask("q").await;
    for who in [Some("child-1"), Some("stranger-9"), None] {
        let (st, v) = fork(s.addr, &id, who).await;
        assert_eq!(st, 403, "{who:?}: {v}");
        assert_eq!(problem_type(&v), "urn:kb:errors:not-sender");
        assert!(v.get("cwd").is_none());
    }
    assert!(rows_of(&s.paths, |r| r.reason.as_deref() == Some("fork-started")).is_empty());
    assert_eq!(state_of(&s.paths, &id), "queued");
    // An operator-made ask is nobody's to begin through these routes.
    let (st, v) = ask(s.addr, "child-1", "operator asks", None, true).await;
    assert_eq!((st, v["state"].as_str()), (202, Some("queued")), "{v}");
    let op_id = v["id"].as_str().unwrap();
    for who in [None, Some("parent-1")] {
        let (st, v) = fork(s.addr, op_id, who).await;
        assert_eq!(st, 403, "{v}");
    }
    let (st, f) = fork(s.addr, &id, Some("parent-1")).await;
    assert_eq!(st, 200, "the asker still can: {f}");
}

#[tokio::test]
async fn an_ask_without_a_session_is_pending_and_its_cli_begins_without_one() {
    let s = chain_stack().await;
    let (st, v) = ask(s.addr, "child-1", "from a bare shell", None, false).await;
    assert_eq!(
        (st, v["state"].as_str()),
        (202, Some("pending-operator")),
        "{v}"
    );
    let id = v["id"].as_str().unwrap().to_string();
    assert_eq!(operator_post(s.addr, &format!("{id}/approve")).await, 200);
    let (st, v) = fork(s.addr, &id, Some("parent-1")).await;
    assert_eq!(st, 403, "{v}");
    let (st, v) = fork(s.addr, &id, None).await;
    assert_eq!(st, 200, "{v}");
}

#[tokio::test]
async fn a_report_records_the_answer_as_a_linked_reply_and_the_ask_reads_replied() {
    let (s, id) = free_ask("what did I tell you?").await;
    // Before begin: refused, nothing written.
    let before = ledger_rows(&s.paths).len();
    let (st, v) = fork_report(
        s.addr,
        &id,
        Some("parent-1"),
        json!({"outcome": "answered", "answer": "ZEBRA"}),
    )
    .await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:not-started");
    assert_eq!(ledger_rows(&s.paths).len(), before);

    assert_eq!(fork(s.addr, &id, Some("parent-1")).await.0, 200);
    let (st, r) = fork_report(
        s.addr,
        &id,
        Some("parent-1"),
        json!({"outcome": "answered", "answer": "ZEBRA", "fork_session_id": "fork-777"}),
    )
    .await;
    assert_eq!((st, r["state"].as_str()), (200, Some("replied")), "{r}");
    assert_eq!(state_of(&s.paths, &id), "replied");

    let replies = rows_of(&s.paths, |r| r.kind == Kind::Reply);
    assert_eq!(replies.len(), 1);
    let rp = &replies[0];
    assert_eq!(rp.of.as_deref(), Some(id.as_str()));
    assert_eq!(rp.reason.as_deref(), Some("fork-answer"));
    assert_eq!(
        (rp.from.kind, rp.from.id.as_str(), rp.consent),
        (FromKind::Session, "fork-777", Consent::Free)
    );
    assert_eq!(
        rp.to.as_ref().and_then(|t| t.session_id.as_deref()),
        Some("parent-1")
    );
    assert_eq!(rp.body.as_ref().unwrap().scrubbed, "ZEBRA");
    // Recorded, not delivered anywhere: closed delivered so a restart keeps it.
    assert!(
        rows_of(&s.paths, |r| {
            r.kind == Kind::Outcome
                && r.of.as_deref() == Some(rp.id.as_str())
                && r.state == Some(OutcomeState::Delivered)
        })
        .len()
            == 1
    );

    // The label names the session asked and the fork that answered.
    let v = show(s.addr, &id).await;
    assert_eq!(v["state"], "replied");
    assert_eq!(v["side_question"]["of_session"], "child-1");
    assert_eq!(v["side_question"]["fork_session_id"], "fork-777");
    let answer_act = show(s.addr, &rp.id).await;
    assert_eq!(answer_act["side_question"]["fork_session_id"], "fork-777");
    assert!(answer_act["text"]
        .as_str()
        .unwrap()
        .contains("side-question of child-1"));
    // Once.
    let (st, v) = fork_report(
        s.addr,
        &id,
        Some("parent-1"),
        json!({"outcome": "answered", "answer": "again"}),
    )
    .await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:already-reported");
    assert_eq!(rows_of(&s.paths, |r| r.kind == Kind::Reply).len(), 1);
    no_runner_traffic(&s);
}

#[tokio::test]
async fn failures_end_the_act_with_a_closed_reason_and_bad_bodies_write_nothing() {
    let s = chain_stack().await;
    let mut ids = Vec::new();
    for q in ["one?", "two?", "three?"] {
        let (st, v) = ask(s.addr, "child-1", q, Some("parent-1"), false).await;
        assert_eq!(st, 202, "{v}");
        let id = v["id"].as_str().unwrap().to_string();
        assert_eq!(fork(s.addr, &id, Some("parent-1")).await.0, 200);
        ids.push(id);
    }
    let ended = |id: &str| {
        rows_of(&s.paths, |r| {
            r.kind == Kind::Outcome
                && r.of.as_deref() == Some(id)
                && r.state == Some(OutcomeState::Ended)
        })
    };
    // Bad bodies: nothing written, still reportable afterwards.
    let before = ledger_rows(&s.paths).len();
    for b in [
        json!({"outcome": "failed", "reason": "nope"}),
        json!({"outcome": "failed", "answer": "x"}),
        json!({"outcome": "answered", "answer": "x", "reason": "fork-error"}),
        json!({"outcome": "done"}),
        json!({"outcome": "answered", "answer": "x", "fork_session_id": "a b"}),
        json!({"outcome": "answered", "answer": "x", "extra": 1}),
    ] {
        let (st, v) = fork_report(s.addr, &ids[0], Some("parent-1"), b.clone()).await;
        assert_eq!(st, 400, "{b}: {v}");
    }
    assert_eq!(ledger_rows(&s.paths).len(), before);

    let (st, r) = fork_report(
        s.addr,
        &ids[0],
        Some("parent-1"),
        json!({"outcome": "failed"}),
    )
    .await;
    assert_eq!((st, r["state"].as_str()), (200, Some("ended")), "{r}");
    assert_eq!(ended(&ids[0])[0].reason.as_deref(), Some("fork-failed"));
    let (st, r) = fork_report(
        s.addr,
        &ids[1],
        Some("parent-1"),
        json!({"outcome": "failed", "reason": "fork-timeout"}),
    )
    .await;
    assert_eq!((st, r["state"].as_str()), (200, Some("ended")), "{r}");
    assert_eq!(ended(&ids[1])[0].reason.as_deref(), Some("fork-timeout"));
    // An empty answer is a failure, not a reply.
    let (st, r) = fork_report(
        s.addr,
        &ids[2],
        Some("parent-1"),
        json!({"outcome": "answered", "answer": "  \n "}),
    )
    .await;
    assert_eq!((st, r["state"].as_str()), (200, Some("ended")), "{r}");
    assert_eq!(ended(&ids[2])[0].reason.as_deref(), Some("fork-no-answer"));
    assert!(rows_of(&s.paths, |r| r.kind == Kind::Reply).is_empty());
    // An ended act takes no second report.
    let (st, v) = fork_report(
        s.addr,
        &ids[0],
        Some("parent-1"),
        json!({"outcome": "failed"}),
    )
    .await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:already-reported");
}

#[tokio::test]
async fn an_answer_is_scrubbed_capped_with_a_marker_and_never_starts_with_a_mention() {
    let _ = capture();
    let sentinel = format!("ghp_{}", "q7W8e9R0t1".repeat(4).get(..36).unwrap());
    let (s, id) = free_ask(&format!("question with {sentinel}")).await;
    assert_eq!(fork(s.addr, &id, Some("parent-1")).await.0, 200);
    let long = format!("{sentinel} {}", "lorem ipsum dolor sit amet ".repeat(2000));
    let (st, r) = fork_report(
        s.addr,
        &id,
        Some("parent-1"),
        json!({"outcome": "answered", "answer": long}),
    )
    .await;
    assert_eq!((st, r["state"].as_str()), (200, Some("replied")), "{r}");
    let rp = rows_of(&s.paths, |r| r.kind == Kind::Reply).remove(0);
    let body = rp.body.unwrap().scrubbed;
    assert!(body.len() <= 16 * 1024, "{}", body.len());
    assert!(body.ends_with("[answer truncated]"), "a visible marker");
    assert!(!body.contains(&sentinel), "scrubbed");
    let mut hits = Vec::new();
    walk(s._tmp.path(), sentinel.as_bytes(), &mut hits);
    assert!(hits.is_empty(), "sentinel on disk: {hits:?}");
    assert!(!captured().contains(&sentinel), "sentinel in a log line");
    let shown = show(s.addr, &id).await.to_string();
    assert!(!shown.contains(&sentinel));

    let (s2, id2) = free_ask("another?").await;
    assert_eq!(fork(s2.addr, &id2, Some("parent-1")).await.0, 200);
    let (st, r) = fork_report(
        s2.addr,
        &id2,
        Some("parent-1"),
        json!({"outcome": "answered", "answer": "@everyone hello"}),
    )
    .await;
    assert_eq!((st, r["state"].as_str()), (200, Some("replied")), "{r}");
    let rp = rows_of(&s2.paths, |r| r.kind == Kind::Reply).remove(0);
    assert_eq!(rp.body.unwrap().scrubbed, "answer: @everyone hello");
}

#[tokio::test]
async fn a_non_loopback_token_caller_forks_once() {
    let s = boot(opts_on(), |paths| {
        seed_chain(paths);
        std::fs::create_dir_all(&paths.config).unwrap();
        std::fs::write(paths.token_file(), TOKEN).unwrap();
    })
    .await;
    beat(s.addr, "parent-1", "claude", "start", None).await;
    beat(s.addr, "child-1", "claude", "start", None).await;
    let (st, v) = ask(s.addr, "child-1", "q", Some("parent-1"), false).await;
    assert_eq!(st, 202, "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    let (st, _) = seam(
        s.addr,
        &id,
        "fork",
        &json!({"session_id": "parent-1"}),
        &[("X-Forwarded-For", "203.0.113.9")],
    )
    .await;
    assert_eq!(st, 401);
    // Another session id is `not-sender` and starts nothing.
    let (st, v) = seam(s.addr, &id, "fork", &json!({"session_id": "child-1"}), &XFF).await;
    assert_eq!(st, 403, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:not-sender");
    assert!(v.get("cwd").is_none());
    assert!(rows_of(&s.paths, |r| r.reason.as_deref() == Some("fork-started")).is_empty());
    // The sender's token-holding caller off loopback gets the begin answer.
    let (st, v) = seam(
        s.addr,
        &id,
        "fork",
        &json!({"session_id": "parent-1"}),
        &XFF,
    )
    .await;
    assert_eq!(st, 200, "{v}");
    for k in ["id", "harness", "resume_id", "cwd", "to_session"] {
        assert!(v.get(k).is_some(), "{k}: {v}");
    }
    let (st, v) = seam(
        s.addr,
        &id,
        "fork",
        &json!({"session_id": "parent-1"}),
        &XFF,
    )
    .await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:already-started");
}

#[tokio::test]
async fn a_pause_refuses_the_begin_and_a_hands_off_target_closes_the_ask() {
    let (s, id) = free_ask("q").await;
    assert_eq!(operator_post(s.addr, "pause").await, 200);
    let (st, v) = fork(s.addr, &id, Some("parent-1")).await;
    assert_eq!(st, 503, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:dispatch-paused");
    assert_eq!(
        state_of(&s.paths, &id),
        "queued",
        "a pause does not close it"
    );
    assert_eq!(operator_post(s.addr, "resume").await, 200);
    assert_eq!(
        operator_json(
            s.addr,
            "hands-off",
            &json!({"session_id": "child-1", "on": true})
        )
        .await,
        200
    );
    let (st, v) = fork(s.addr, &id, Some("parent-1")).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:hands-off");
    assert_eq!(refusal_of(&s.paths, &id).as_deref(), Some("hands-off"));
    no_runner_traffic(&s);
}

#[tokio::test]
async fn a_pause_refuses_the_ask_itself_but_admits_the_report_of_a_begun_fork() {
    let (s, id) = free_ask("q").await;
    assert_eq!(fork(s.addr, &id, Some("parent-1")).await.0, 200);
    assert_eq!(operator_post(s.addr, "pause").await, 200);
    // A new ask is refused 503 and recorded as a refusal.
    let (st, v) = ask(
        s.addr,
        "child-1",
        "another question",
        Some("parent-1"),
        false,
    )
    .await;
    assert_eq!(st, 503, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:dispatch-paused");
    // The report of a fork that already began is admitted: it only records
    // what already happened.
    let (st, r) = fork_report(
        s.addr,
        &id,
        Some("parent-1"),
        json!({"outcome": "answered", "answer": "ZEBRA"}),
    )
    .await;
    assert_eq!((st, r["state"].as_str()), (200, Some("replied")), "{r}");
    no_runner_traffic(&s);
}

#[tokio::test]
async fn targets_resolve_by_session_or_bound_start_and_refuse_honestly() {
    let s = chain_stack().await;
    // d-1 is the start whose bound child is child-1: no kb-term terminal is
    // involved anywhere (the child has none).
    let (st, v) = ask(s.addr, "d-1", "via the start act", Some("parent-1"), false).await;
    assert_eq!((st, v["state"].as_str()), (202, Some("queued")), "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    let (st, f) = fork(s.addr, &id, Some("parent-1")).await;
    assert_eq!(st, 200, "{f}");
    assert_eq!(f["resume_id"], "child-1");
    // A start that never bound a child names nothing.
    let (st, v) = ask(s.addr, "d-3", "unbound", Some("parent-1"), false).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:unknown-target");
    // Unknown session and unknown act.
    for to in ["never-seen-1", "d-99"] {
        let (st, v) = ask(s.addr, to, "q", Some("parent-1"), false).await;
        assert_eq!(st, 404, "{to}: {v}");
        assert_eq!(problem_type(&v), "urn:kb:errors:unknown-target");
    }
    // A harness the CLI cannot fork is refused by name, and the act closes.
    beat(s.addr, "codex-1", "codex", "start", None).await;
    let (st, v) = ask(s.addr, "codex-1", "q", Some("parent-1"), false).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:ask-unsupported");
    let act = rows_of(&s.paths, |r| {
        r.kind == Kind::Ask
            && r.to.as_ref().and_then(|t| t.session_id.as_deref()) == Some("codex-1")
    })
    .remove(0);
    assert_eq!(
        refusal_of(&s.paths, &act.id).as_deref(),
        Some("ask-unsupported")
    );
    // Asking yourself is refused.
    let (st, v) = ask(s.addr, "child-1", "q2", Some("child-1"), false).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:self-direction");
}

#[tokio::test]
async fn an_omp_target_is_forkable_and_hands_out_its_harness() {
    let s = chain_stack().await;
    beat(s.addr, "omp-1", "omp", "start", None).await;
    let (st, v) = ask(s.addr, "omp-1", "q", Some("stranger-1"), false).await;
    assert_eq!(
        (st, v["state"].as_str()),
        (202, Some("pending-operator")),
        "{v}"
    );
    let id = v["id"].as_str().unwrap().to_string();
    assert_eq!(operator_post(s.addr, &format!("{id}/approve")).await, 200);
    let (st, f) = fork(s.addr, &id, Some("stranger-1")).await;
    assert_eq!(st, 200, "{f}");
    assert_eq!(
        (f["harness"].as_str(), f["resume_id"].as_str()),
        (Some("omp"), Some("omp-1"))
    );
    // No kb-term and no claim store are involved: nothing is held for an
    // extension and the runner never hears of it.
    no_runner_traffic(&s);
}

#[tokio::test]
async fn the_seventh_ask_in_a_minute_is_rate_capped() {
    let s = chain_stack().await;
    for i in 0..6 {
        let (st, v) = ask(
            s.addr,
            "child-1",
            &format!("distinct question {i}"),
            Some("stranger-1"),
            false,
        )
        .await;
        assert_eq!(st, 202, "{i}: {v}");
    }
    let (st, v) = ask(s.addr, "child-1", "one too many", Some("stranger-1"), false).await;
    assert_eq!(st, 429, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:rate-cap");
}

#[tokio::test]
async fn the_daemon_spawns_no_process_and_never_names_the_fork_flag() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    // Files that already ran helper processes before DISP36 (git, media).
    let allowed = [
        "routes/proposals.rs",
        "routes/attachments.rs",
        "terminal/upload.rs",
    ];
    let mut files = Vec::new();
    fn collect(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for ent in std::fs::read_dir(dir).unwrap().flatten() {
            let p = ent.path();
            if p.is_dir() {
                collect(&p, out);
            } else if p.extension().is_some_and(|e| e == "rs") {
                out.push(p);
            }
        }
    }
    collect(&root, &mut files);
    assert!(files.len() > 50, "the scan found the source tree");
    let mut dispatch_seen = 0;
    for f in files {
        let rel = f
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let text = std::fs::read_to_string(&f).unwrap();
        let code = text.split("#[cfg(test)]").next().unwrap();
        if rel.contains("dispatch") {
            dispatch_seen += 1;
        }
        assert!(
            !code.contains("fork-session"),
            "{rel} names the fork flag: the daemon never runs the fork"
        );
        if allowed.contains(&rel.as_str()) {
            continue;
        }
        for needle in ["std::process", "tokio::process", "Command::new"] {
            assert!(!code.contains(needle), "{rel} spawns a process ({needle})");
        }
    }
    assert!(dispatch_seen >= 6, "the dispatch modules were scanned");
}

#[tokio::test]
async fn begin_after_a_stop_or_an_expiry_is_refused_and_a_registry_id_is_handed_out_raw() {
    // Stop of the delivered start d-1 marks its child stopped.
    let (s, id) = free_ask("q").await;
    {
        let l = DispatchLedger::open(&s.paths).unwrap();
        let mut st = NewRow::new(chrono::Utc::now().timestamp(), Kind::Stop, daemon());
        st.consent = Consent::Free;
        st.of = Some("d-1".into());
        l.append(st).unwrap();
    }
    let (code, v) = fork(s.addr, &id, Some("parent-1")).await;
    assert_eq!(code, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:target-stopped");
    assert_eq!(refusal_of(&s.paths, &id).as_deref(), Some("target-stopped"));
    no_runner_traffic(&s);

    // An expired ask cannot begin.
    let (s2, id2) = free_ask("q2").await;
    {
        let l = DispatchLedger::open(&s2.paths).unwrap();
        let mut o = NewRow::new(chrono::Utc::now().timestamp(), Kind::Outcome, daemon());
        o.of = Some(id2.clone());
        o.state = Some(OutcomeState::Expired);
        l.append(o).unwrap();
    }
    let (code, v) = fork(s2.addr, &id2, Some("parent-1")).await;
    assert_eq!(code, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:not-released");

    // The registry holds beat-reported RAW ids (segment_of is a capture-row
    // notion layered in the routes); the resume id is that id, unmapped.
    let s3 = chain_stack().await;
    beat(s3.addr, "long-part-2-raw", "claude", "start", None).await;
    let (c, v) = ask(s3.addr, "long-part-2-raw", "q", Some("parent-1"), false).await;
    assert_eq!(c, 202, "{v}");
    let aid = v["id"].as_str().unwrap().to_string();
    assert_eq!(operator_post(s3.addr, &format!("{aid}/approve")).await, 200);
    let (c, v) = fork(s3.addr, &aid, Some("parent-1")).await;
    assert_eq!(c, 200, "{v}");
    assert_eq!(v["resume_id"], "long-part-2-raw");
}

#[tokio::test]
async fn a_secret_straddling_the_cap_boundary_leaves_no_prefix() {
    let _ = capture();
    let sentinel = format!("ghp_{}", "q7W8e9R0t1".repeat(4).get(..36).unwrap());
    let (s, id) = free_ask("q?").await;
    assert_eq!(fork(s.addr, &id, Some("parent-1")).await.0, 200);
    // Place the secret so the 16 KiB cut falls inside it.
    let pad = "x".repeat(16 * 1024 - 44);
    let ans = format!("{pad}{sentinel} tail");
    let (st, _) = fork_report(
        s.addr,
        &id,
        Some("parent-1"),
        json!({"outcome": "answered", "answer": ans}),
    )
    .await;
    assert_eq!(st, 200);
    let rp = rows_of(&s.paths, |r| r.kind == Kind::Reply).remove(0);
    let body = rp.body.unwrap().scrubbed;
    assert!(!body.contains("ghp_"), "no secret prefix survives");
}

/// A capture row of a (synthetic) session in the `smoke` kb.
fn capture_part(paths: &KbPaths, sid: &str, segment: Option<(&str, i64)>) {
    let mut db = Db::open(&paths.kb_sqlite(&KbName::new("smoke").unwrap())).unwrap();
    db.sessions_upsert(&SessionRow {
        artifact_id: format!("art-{sid}"),
        session_id: sid.into(),
        started_at: 1_000,
        ended_at: 1_600,
        source_relative: format!("sessions/session-{sid}.html"),
        harness: "claude".into(),
        cwd: Some("/work/proj".into()),
        segment_of: segment.map(|(of, _)| of.to_string()),
        segment_idx: segment.map(|(_, i)| i),
        ..Default::default()
    })
    .unwrap();
}

// DISPFIX2: the card of a pending side question says the fork costs tokens,
// and a target that is a segmented chain forks by the chain's raw id even
// when the registry (rebuilt after a restart) holds a part id.
#[tokio::test]
async fn a_pending_ask_card_names_the_fork_cost_and_a_segmented_target_forks_by_its_raw_id() {
    let s = chain_stack().await;
    capture_part(&s.paths, "raw-1", None);
    capture_part(&s.paths, "raw-1-p02", Some(("raw-1", 2)));
    capture_part(&s.paths, "raw-1-p03", Some(("raw-1", 3)));
    beat(s.addr, "raw-1-p02", "claude", "start", None).await;
    let (st, v) = ask(s.addr, "raw-1-p02", "what next?", Some("stranger-1"), false).await;
    assert_eq!(
        (st, v["state"].as_str()),
        (202, Some("pending-operator")),
        "{v}"
    );
    let id = v["id"].as_str().unwrap().to_string();
    let card = show(s.addr, &id).await;
    let note = card["consent_note"].as_str().unwrap_or_default();
    assert!(
        note.contains("fork")
            && note.contains("costs tokens")
            && note.contains("operator's account"),
        "{card}"
    );
    assert_eq!(operator_post(s.addr, &format!("{id}/approve")).await, 200);
    // Released: the card no longer carries the note.
    assert!(show(s.addr, &id).await.get("consent_note").is_none());
    let (c, f) = fork(s.addr, &id, Some("stranger-1")).await;
    assert_eq!(c, 200, "{f}");
    assert_eq!(f["resume_id"], "raw-1", "{f}");
}
