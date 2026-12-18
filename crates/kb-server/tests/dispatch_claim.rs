//! kbt2 DISP35 — the omp extension seam over the REAL router: an act sent
//! to a registry-known omp session that is NOT in kb-term is held (raw text
//! in memory only) and stays `queued`; the target's own extension claims it
//! once (`POST /api/dispatch/{id}/claim`) and reports what happened
//! (`POST /api/dispatch/{id}/report`). Both routes admit loopback or the
//! daemon token and are never operator-labelled. A stateful fake runner proves a kb-term session
//! still gets the runner paste ONLY.

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, DispatchSection, KbConfig, KbSection, TerminalSection,
    UiSection,
};
use kb_core::dispatch::{DispatchLedger, FromKind, Kind, OutcomeState, Row, Strength};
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

/// Held, then `omp-ext-1`'s act d-1: returns the stack and the act id.
async fn held(text: &str) -> (Stack, String) {
    let s = boot(opts_on(), |_| {}).await;
    omp_up(s.addr, "omp-ext-1").await;
    let (st, v) = op_send(s.addr, "omp-ext-1", text).await;
    assert_eq!((st, v["state"].as_str()), (202, Some("queued")), "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    (s, id)
}

// ------------------------------------------------------------ tests

#[tokio::test]
async fn off_is_a_bodiless_404_for_claim_and_report() {
    let s = boot(
        Opts {
            dispatch: false,
            terminal: true,
            max_terms: None,
        },
        |_| {},
    )
    .await;
    for verb in ["claim", "report"] {
        let resp = reqwest::Client::new()
            .post(format!("http://{}/api/dispatch/d-1/{verb}", s.addr))
            .body("not even json")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 404, "{verb}");
        assert!(resp.bytes().await.unwrap().is_empty(), "{verb}: bodiless");
    }
}

#[tokio::test]
async fn an_act_for_an_omp_session_outside_kb_term_is_held_claimed_once_and_reported() {
    let (s, id) = held("hello there").await;
    assert_eq!(s.fake.count("paste"), 0, "the runner is never involved");
    assert_eq!(state_of(&s.paths, &id), "queued");
    assert!(refusal_of(&s.paths, &id).is_none());

    let (st, c) = claim(s.addr, &id, "omp-ext-1").await;
    assert_eq!(st, 200, "{c}");
    assert_eq!(c["id"], id.as_str());
    assert_eq!(
        c["text"],
        format!("[kb-dispatch {id} from operator]\nhello there"),
        "marker line, then the raw text"
    );
    // The claim is in the ledger as the claiming session, no text, and the
    // act stays queued until the report.
    let rows = ledger_rows(&s.paths);
    let claim_row = rows
        .iter()
        .find(|r| r.kind == Kind::Outcome && r.reason.as_deref() == Some("claimed"))
        .expect("a claim row");
    assert_eq!(claim_row.of.as_deref(), Some(id.as_str()));
    assert_eq!(claim_row.state, Some(OutcomeState::Queued));
    assert_eq!(
        (
            claim_row.from.kind,
            claim_row.from.strength,
            claim_row.from.id.as_str()
        ),
        (FromKind::Session, Strength::Claimed, "omp-ext-1")
    );
    assert!(claim_row.body.is_none());
    assert_eq!(state_of(&s.paths, &id), "queued");

    // ONCE: a second claim is a 409 and carries no text.
    let (st, v) = claim(s.addr, &id, "omp-ext-1").await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:claim-refused");
    assert!(v.get("text").is_none());
    assert!(v["detail"].as_str().unwrap().contains("already-claimed"));

    // The report: delivered derives delivered, once.
    let (st, r) = report(s.addr, &id, "omp-ext-1", "delivered", None).await;
    assert_eq!((st, r["state"].as_str()), (200, Some("delivered")), "{r}");
    assert_eq!(state_of(&s.paths, &id), "delivered");
    assert_eq!(show(s.addr, &id).await["state"], "delivered");
    let (st, v) = report(s.addr, &id, "omp-ext-1", "delivered", None).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(s.fake.count("paste"), 0);
}

#[tokio::test]
async fn a_slash_command_is_claimed_alone_without_the_marker() {
    let (s, id) = held("/compact").await;
    let (st, c) = claim(s.addr, &id, "omp-ext-1").await;
    assert_eq!((st, c["text"].as_str()), (200, Some("/compact")), "{c}");
}

#[tokio::test]
async fn only_the_target_can_claim_and_a_wrong_claim_leaves_the_hold() {
    let (s, id) = held("for the target").await;
    omp_up(s.addr, "omp-other-1").await;
    for sid in ["omp-other-1", "never-seen-1"] {
        let (st, v) = claim(s.addr, &id, sid).await;
        assert_eq!(st, 403, "{v}");
        assert_eq!(problem_type(&v), "urn:kb:errors:not-target");
        assert!(v.get("text").is_none());
    }
    let (st, c) = claim(s.addr, &id, "omp-ext-1").await;
    assert_eq!(st, 200, "the hold survived the wrong claims: {c}");
    assert!(c["text"].as_str().unwrap().ends_with("for the target"));
}

/// A stranger (an agent that is not the target's parent) asks `to`: the act
/// is recorded `pending-operator` and returned as `(id, response)`.
async fn stranger_send(addr: std::net::SocketAddr, to: &str, text: &str) -> String {
    let (st, v) = post_start(
        addr,
        &json!({"kind": "send", "to": to, "text": text, "session_id": "stranger-1"}),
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

async fn approve(addr: std::net::SocketAddr, id: &str, body: Value) -> u16 {
    operator_json(addr, &format!("{id}/approve"), &body).await
}

#[tokio::test]
async fn another_harness_outside_kb_term_is_still_refused() {
    let s = boot(opts_on(), |_| {}).await;
    beat(s.addr, "claude-plain-1", "claude", "start", None).await;
    let (st, v) = op_send(s.addr, "claude-plain-1", "hi").await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:not-in-kb-term");
    assert_eq!(
        refusal_of(&s.paths, "d-1").as_deref(),
        Some("not-in-kb-term")
    );
    // A stranger's act to it is refused the same way, approved or not.
    let (st, v) = post_start(
        s.addr,
        &json!({"kind": "send", "to": "claude-plain-1", "text": "psst", "session_id": "stranger-1"}),
        false,
    )
    .await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:not-in-kb-term");
    assert_eq!(s.fake.count("paste"), 0);
}

#[tokio::test]
async fn an_unapproved_act_to_an_omp_session_is_never_claimable_and_an_approved_one_is_held_for_the_extension(
) {
    let s = boot(opts_on(), |_| {}).await;
    omp_up(s.addr, "omp-ext-2").await;
    let id = stranger_send(s.addr, "omp-ext-2", "psst").await;
    assert_eq!(state_of(&s.paths, &id), "pending-operator");
    // Not approved: nothing is held, a claim is refused and carries no text.
    let (st, v) = claim(s.addr, &id, "omp-ext-2").await;
    assert_eq!(st, 409, "nothing was held: {v}");
    assert!(v.get("text").is_none());
    assert_eq!(s.fake.count("paste"), 0);

    // The operator's tap hands it to the extension: still `queued`, once.
    assert_eq!(approve(s.addr, &id, json!({})).await, 200);
    assert_eq!(state_of(&s.paths, &id), "queued");
    assert_eq!(s.fake.count("paste"), 0, "the runner is never involved");
    let (st, c) = claim(s.addr, &id, "omp-ext-2").await;
    assert_eq!(st, 200, "{c}");
    let text = c["text"].as_str().unwrap();
    assert!(
        text.starts_with(&format!("[kb-dispatch {id} from ")) && text.ends_with("]\npsst"),
        "marker line, then the raw text: {text}"
    );
    assert!(text.contains("stranger-1"), "{text}");
    assert!(!text.contains("edited by operator"), "{text}");
    let (st, v) = claim(s.addr, &id, "omp-ext-2").await;
    assert_eq!(st, 409, "{v}");
    let (st, r) = report(s.addr, &id, "omp-ext-2", "delivered", None).await;
    assert_eq!((st, r["state"].as_str()), (200, Some("delivered")), "{r}");
}

/// DISP32 + DISP33 join: an approved send and an approved interrupt to the
/// same omp session outside kb-term reach the extension hold through ONE path
/// (the same TTL window, claim and report), and only the interrupt's claim
/// answer carries the flag.
#[tokio::test]
async fn an_approved_send_and_an_approved_interrupt_share_the_extension_hold() {
    let s = boot(opts_on(), |_| {}).await;
    omp_up(s.addr, "omp-ext-5").await;
    let send = stranger_send(s.addr, "omp-ext-5", "plain words").await;
    let (st, v) = post_start(
        s.addr,
        &json!({"kind": "interrupt", "to": "omp-ext-5", "text": "stop words", "session_id": "stranger-1"}),
        false,
    )
    .await;
    assert_eq!(
        (st, v["state"].as_str()),
        (202, Some("pending-operator")),
        "{v}"
    );
    let int = v["id"].as_str().unwrap().to_string();
    for id in [&send, &int] {
        let (st, v) = claim(s.addr, id, "omp-ext-5").await;
        assert_eq!(st, 409, "unapproved is never claimable: {v}");
        assert_eq!(approve(s.addr, id, json!({})).await, 200);
        assert_eq!(state_of(&s.paths, id), "queued");
    }
    assert_eq!(s.fake.count("paste"), 0, "the runner is never involved");
    let (st, c) = claim(s.addr, &send, "omp-ext-5").await;
    assert_eq!(st, 200, "{c}");
    assert!(c.get("interrupt").is_none(), "{c}");
    assert!(c["text"].as_str().unwrap().ends_with("plain words"), "{c}");
    let (st, c) = claim(s.addr, &int, "omp-ext-5").await;
    assert_eq!(st, 200, "{c}");
    assert_eq!(c["interrupt"], true, "{c}");
    assert!(c["text"].as_str().unwrap().ends_with("stop words"), "{c}");
}

#[tokio::test]
async fn an_edited_approve_to_an_omp_session_claims_with_the_edited_marker() {
    let s = boot(opts_on(), |_| {}).await;
    omp_up(s.addr, "omp-ext-3").await;
    let id = stranger_send(s.addr, "omp-ext-3", "original words").await;
    assert_eq!(
        approve(s.addr, &id, json!({"text": "better words"})).await,
        200
    );
    let (st, c) = claim(s.addr, &id, "omp-ext-3").await;
    assert_eq!(st, 200, "{c}");
    let text = c["text"].as_str().unwrap();
    assert!(
        text.contains(", edited by operator]\nbetter words"),
        "{text}"
    );
    assert!(!text.contains("original words"), "{text}");
}

#[tokio::test]
async fn an_approved_act_to_an_omp_session_that_ended_meanwhile_is_refused_not_held() {
    let s = boot(opts_on(), |_| {}).await;
    omp_up(s.addr, "omp-ext-4").await;
    let id = stranger_send(s.addr, "omp-ext-4", "too late").await;
    beat(s.addr, "omp-ext-4", "omp", "end", None).await;
    assert_eq!(approve(s.addr, &id, json!({})).await, 200);
    assert_eq!(state_of(&s.paths, &id), "refused:target-finished");
    let (st, v) = claim(s.addr, &id, "omp-ext-4").await;
    assert_eq!(st, 409, "{v}");
}

#[tokio::test]
async fn an_approved_act_to_an_omp_session_in_kb_term_is_pasted_once_by_the_runner() {
    let s = boot(opts_on(), |_| {}).await;
    bind(&s, "omp-term-2", "omp", "tterm2", true).await;
    let id = stranger_send(s.addr, "omp-term-2", "via the runner").await;
    assert_eq!(s.fake.count("paste"), 0);
    assert_eq!(approve(s.addr, &id, json!({})).await, 200);
    assert_eq!(state_of(&s.paths, &id), "delivered");
    assert_eq!(s.fake.count("paste"), 1);
    assert!(s.fake.pastes()[0].ends_with("\nvia the runner"));
    let (st, v) = claim(s.addr, &id, "omp-term-2").await;
    assert_eq!(st, 409, "no hold exists: {v}");
}

#[tokio::test]
async fn a_session_in_kb_term_keeps_the_runner_paste_only() {
    let s = boot(opts_on(), |_| {}).await;
    bind(&s, "omp-term-1", "omp", "tterm", true).await;
    let (st, v) = op_send(s.addr, "omp-term-1", "typed by the runner").await;
    assert_eq!((st, v["state"].as_str()), (202, Some("delivered")), "{v}");
    assert_eq!(s.fake.count("paste"), 1);
    assert!(s.fake.pastes()[0].ends_with("typed by the runner"));
    // No hold exists: a claim is refused and nothing is delivered twice.
    let (st, v) = claim(s.addr, "d-1", "omp-term-1").await;
    assert_eq!(st, 409, "{v}");
    assert!(v.get("text").is_none());
    assert_eq!(s.fake.count("paste"), 1);
}

#[tokio::test]
async fn a_session_that_binds_a_terminal_after_the_hold_cannot_claim() {
    let (s, id) = held("held before the terminal").await;
    bind(&s, "omp-ext-1", "omp", "tlate", true).await;
    let (st, v) = claim(s.addr, &id, "omp-ext-1").await;
    assert_eq!(st, 409, "{v}");
    // Either the claim's own check, or the sweeper got there first and the
    // act is already closed.
    let kind = problem_type(&v);
    let bound = kind == "urn:kb:errors:bound-to-kb-term";
    assert!(bound || kind == "urn:kb:errors:claim-refused", "{v}");
    assert!(v.get("text").is_none());
    assert_eq!(
        s.fake.count("paste"),
        0,
        "the held act is never pasted either"
    );
    // The sweeper gives the stranded act its reason instead of letting it
    // sit `queued` until the 15-minute limit.
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while state_of(&s.paths, &id) != "refused:bound-to-kb-term" {
        assert!(
            std::time::Instant::now() < deadline,
            "never closed: {}",
            state_of(&s.paths, &id)
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[tokio::test]
async fn a_global_pause_refuses_a_claim_but_admits_the_report() {
    let (s, id) = held("during a pause").await;
    assert_eq!(operator_post(s.addr, "pause").await, 200);
    let (st, v) = claim(s.addr, &id, "omp-ext-1").await;
    assert_eq!(st, 503, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:dispatch-paused");
    assert_eq!(operator_post(s.addr, "resume").await, 200);
    let (st, c) = claim(s.addr, &id, "omp-ext-1").await;
    assert_eq!(st, 200, "the hold survived the pause: {c}");
    // The text is out; recording the truth is not a delivery.
    assert_eq!(operator_post(s.addr, "pause").await, 200);
    let (st, r) = report(s.addr, &id, "omp-ext-1", "delivered", None).await;
    assert_eq!((st, r["state"].as_str()), (200, Some("delivered")), "{r}");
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

#[tokio::test]
async fn a_hands_off_target_closes_the_act_and_drops_the_text() {
    let (s, id) = held("to a hands-off session").await;
    assert_eq!(
        operator_json(
            s.addr,
            "hands-off",
            &json!({"session_id": "omp-ext-1", "on": true})
        )
        .await,
        200
    );
    let (st, v) = claim(s.addr, &id, "omp-ext-1").await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:hands-off");
    assert_eq!(refusal_of(&s.paths, &id).as_deref(), Some("hands-off"));
    // Lifting it does not resurrect a closed act or its text.
    assert_eq!(
        operator_json(
            s.addr,
            "hands-off",
            &json!({"session_id": "omp-ext-1", "on": false})
        )
        .await,
        200
    );
    let (st, v) = claim(s.addr, &id, "omp-ext-1").await;
    assert_eq!(st, 409, "{v}");
    assert!(v.get("text").is_none());
    // Sending to a hands-off omp session is refused at the door too.
    assert_eq!(
        operator_json(
            s.addr,
            "hands-off",
            &json!({"session_id": "omp-ext-1", "on": true})
        )
        .await,
        200
    );
    let (st, v) = op_send(s.addr, "omp-ext-1", "again").await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:hands-off");
}

#[tokio::test]
async fn a_stopped_or_denied_held_act_cannot_be_claimed() {
    let (s, id) = held("to be stopped").await;
    let (st, v) = post_start(s.addr, &json!({"kind": "stop", "of": id}), true).await;
    assert_eq!(st, 202, "{v}");
    assert_eq!(state_of(&s.paths, &id), "cancelled");
    let (st, v) = claim(s.addr, &id, "omp-ext-1").await;
    assert_eq!(st, 409, "{v}");
    assert!(v.get("text").is_none());

    let (st, v) = op_send(s.addr, "omp-ext-1", "to be denied").await;
    assert_eq!(st, 202, "{v}");
    let id2 = v["id"].as_str().unwrap().to_string();
    assert_eq!(operator_post(s.addr, &format!("{id2}/deny")).await, 200);
    let (st, v) = claim(s.addr, &id2, "omp-ext-1").await;
    assert_eq!(st, 409, "{v}");
    assert!(v.get("text").is_none());
}

#[tokio::test]
async fn only_the_claiming_session_reports_and_only_once_with_a_closed_reason() {
    let (s, id) = held("report rules").await;
    // Before any claim there is nothing to report.
    let (st, v) = report(s.addr, &id, "omp-ext-1", "delivered", None).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(state_of(&s.paths, &id), "queued");
    let (st, _) = claim(s.addr, &id, "omp-ext-1").await;
    assert_eq!(st, 200);
    // Another session cannot report it.
    omp_up(s.addr, "omp-other-1").await;
    let (st, v) = report(s.addr, &id, "omp-other-1", "delivered", None).await;
    assert_eq!(st, 403, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:not-claimer");
    assert_eq!(state_of(&s.paths, &id), "queued");
    // Closed grammar.
    for (outcome, reason) in [
        ("failed", Some("because")),
        ("delivered", Some("send-error")),
        ("seen", None),
        ("", None),
    ] {
        let (st, v) = report(s.addr, &id, "omp-ext-1", outcome, reason).await;
        assert_eq!(st, 400, "{outcome} {reason:?}: {v}");
    }
    assert_eq!(state_of(&s.paths, &id), "queued");
    // A failure names its reason and closes the act as refused.
    let (st, r) = report(s.addr, &id, "omp-ext-1", "failed", Some("not-idle")).await;
    assert_eq!(
        (st, r["state"].as_str()),
        (200, Some("refused:not-idle")),
        "{r}"
    );
    assert_eq!(state_of(&s.paths, &id), "refused:not-idle");
    let (st, v) = report(s.addr, &id, "omp-ext-1", "delivered", None).await;
    assert_eq!(st, 409, "{v}");
    assert_eq!(state_of(&s.paths, &id), "refused:not-idle");
}

#[tokio::test]
async fn a_non_loopback_token_caller_claims_once_and_reports() {
    let s = boot(opts_on(), |paths| {
        std::fs::create_dir_all(&paths.config).unwrap();
        std::fs::write(paths.token_file(), TOKEN).unwrap();
    })
    .await;
    omp_up(s.addr, "omp-ext-1").await;
    omp_up(s.addr, "omp-other-1").await;
    let (st, v) = op_send(s.addr, "omp-ext-1", "host caller").await;
    assert_eq!(st, 202, "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    // Without the token a forged outsider never even reaches the handler.
    let (st, _) = seam(
        s.addr,
        &id,
        "claim",
        &json!({"session_id": "omp-ext-1"}),
        &[("X-Forwarded-For", "203.0.113.9")],
    )
    .await;
    assert_eq!(st, 401);
    // A wrong session id is `not-target` and does not consume the hold.
    let (st, v) = seam(
        s.addr,
        &id,
        "claim",
        &json!({"session_id": "omp-other-1"}),
        &XFF,
    )
    .await;
    assert_eq!(st, 403, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:not-target");
    assert!(v.get("text").is_none());
    assert_eq!(state_of(&s.paths, &id), "queued");
    // The target's token-holding caller off loopback gets the raw text.
    let (st, v) = seam(
        s.addr,
        &id,
        "claim",
        &json!({"session_id": "omp-ext-1"}),
        &XFF,
    )
    .await;
    assert_eq!(st, 200, "{v}");
    assert!(v["text"].as_str().unwrap().ends_with("host caller"), "{v}");
    // Once only.
    let (st, v) = seam(
        s.addr,
        &id,
        "claim",
        &json!({"session_id": "omp-ext-1"}),
        &XFF,
    )
    .await;
    assert_eq!(st, 409, "{v}");
    assert!(v["detail"].as_str().unwrap().contains("already-claimed"));
    let (st, v) = seam(
        s.addr,
        &id,
        "report",
        &json!({"session_id": "omp-ext-1", "outcome": "delivered"}),
        &XFF,
    )
    .await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(state_of(&s.paths, &id), "delivered");
    let (st, _) = report(s.addr, &id, "omp-ext-1", "delivered", None).await;
    assert_eq!(st, 409, "a second report is refused");
}

#[tokio::test]
async fn bad_bodies_and_ids_are_refused_before_anything_is_written() {
    let (s, id) = held("validation").await;
    let rows_before = ledger_rows(&s.paths).len();
    for body in [
        json!({"session_id": "omp-ext-1", "extra": 1}),
        json!({}),
        json!({"session_id": "has space"}),
        json!({"session_id": ""}),
    ] {
        let (st, v) = seam(s.addr, &id, "claim", &body, &[]).await;
        assert_eq!(st, 400, "{body}: {v}");
    }
    let (st, v) = seam(
        s.addr,
        &id,
        "report",
        &json!({"session_id": "omp-ext-1", "outcome": "delivered", "extra": true}),
        &[],
    )
    .await;
    assert_eq!(st, 400, "{v}");
    for bad in ["d-x", "x-1", "d-"] {
        let (st, v) = claim(s.addr, bad, "omp-ext-1").await;
        assert_eq!(st, 404, "{bad}: {v}");
    }
    let (st, v) = claim(s.addr, "d-9999", "omp-ext-1").await;
    assert_eq!(st, 404, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:dispatch-unknown");
    assert_eq!(ledger_rows(&s.paths).len(), rows_before);
    assert_eq!(state_of(&s.paths, &id), "queued");
}

#[tokio::test]
async fn a_caller_that_would_pass_the_operator_gate_is_still_a_claimed_session() {
    let (s, id) = held("never operator-labelled").await;
    // The SPA's Origin + intent header, the operator's admission.
    let (st, c) = seam(
        s.addr,
        &id,
        "claim",
        &json!({"session_id": "omp-ext-1"}),
        &[
            ("Origin", &format!("http://{}", s.addr)),
            ("x-kb-intent", "terminal"),
        ],
    )
    .await;
    assert_eq!(st, 200, "{c}");
    let rows = ledger_rows(&s.paths);
    let row = rows
        .iter()
        .find(|r| r.reason.as_deref() == Some("claimed"))
        .unwrap();
    assert_eq!(
        (row.from.kind, row.from.strength, row.from.id.as_str()),
        (FromKind::Session, Strength::Claimed, "omp-ext-1")
    );
    // And a body with no session id is not an operator claim either.
    let (st, _) = seam(s.addr, &id, "report", &json!({"outcome": "delivered"}), &[]).await;
    assert_eq!(st, 400);
    let (st, _) = report(s.addr, &id, "omp-ext-1", "delivered", None).await;
    assert_eq!(st, 200);
    let rows = ledger_rows(&s.paths);
    let done = rows
        .iter()
        .find(|r| r.state == Some(OutcomeState::Delivered))
        .unwrap();
    assert_eq!(
        (done.from.kind, done.from.strength),
        (FromKind::Session, Strength::Claimed)
    );
}

#[tokio::test]
async fn attempts_are_rate_capped_per_session_refused_ones_included() {
    let s = boot(opts_on(), |_| {}).await;
    // 12 attempts (one claim plus one report per act, six acts a minute),
    // every one of them refused as an unknown act, still count.
    for i in 0..12 {
        let (st, v) = claim(s.addr, "d-9999", "omp-ext-1").await;
        assert_eq!(st, 404, "attempt {i}: {v}");
    }
    let (st, v) = claim(s.addr, "d-9999", "omp-ext-1").await;
    assert_eq!(st, 429, "{v}");
    assert_eq!(problem_type(&v), "urn:kb:errors:rate-cap");
    let (st, v) = report(s.addr, "d-9999", "omp-ext-1", "delivered", None).await;
    assert_eq!(st, 429, "{v}");
    // Another session has its own budget.
    let (st, _) = claim(s.addr, "d-9999", "omp-ext-2").await;
    assert_eq!(st, 404);
}

#[tokio::test]
async fn wrong_session_attempts_do_not_burn_the_named_sessions_budget() {
    let (s, id) = held("for omp-ext-1 only").await;
    // A local caller names a victim's id on someone else's act, far past
    // the cap: every one is a 403 and none is charged to the victim.
    for i in 0..30 {
        let (st, v) = claim(s.addr, &id, "omp-victim-9").await;
        assert_eq!(st, 403, "attempt {i}: {v}");
    }
    let (st, v) = claim(s.addr, "d-9999", "omp-victim-9").await;
    assert_eq!(st, 404, "the victim still has its budget: {v}");
    // The target's own claim still works, and a wrong-session report is
    // refunded the same way.
    let (st, _) = claim(s.addr, &id, "omp-ext-1").await;
    assert_eq!(st, 200);
    for i in 0..30 {
        let (st, v) = report(s.addr, &id, "omp-victim-9", "delivered", None).await;
        assert_eq!(st, 403, "report {i}: {v}");
    }
    let (st, _) = report(s.addr, &id, "omp-ext-1", "delivered", None).await;
    assert_eq!(st, 200);
}

#[tokio::test]
async fn claimed_text_is_raw_on_the_wire_and_reaches_neither_disk_nor_a_log() {
    let _ = capture();
    let sentinel = format!("ghp_{}", "q7W8e9R0t1".repeat(4).get(..36).unwrap());
    let (s, id) = held(&format!("use {sentinel} please")).await;
    let (st, c) = claim(s.addr, &id, "omp-ext-1").await;
    assert_eq!(st, 200, "{c}");
    assert!(
        c["text"].as_str().unwrap().contains(&sentinel),
        "the extension gets the raw text"
    );
    let (st, _) = report(s.addr, &id, "omp-ext-1", "delivered", None).await;
    assert_eq!(st, 200);
    let mut hits = Vec::new();
    walk(s._tmp.path(), sentinel.as_bytes(), &mut hits);
    assert!(hits.is_empty(), "sentinel on disk: {hits:?}");
    assert!(!captured().contains(&sentinel), "sentinel in a log line");
    // The act's own read model carries the scrubbed copy only.
    let shown = show(s.addr, &id).await.to_string();
    assert!(!shown.contains(&sentinel), "sentinel in the read model");
}
