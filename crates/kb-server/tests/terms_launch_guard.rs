//! kbt2 HUBGUARD — the launch guard rails over the REAL router with a
//! STATEFUL fake unix runner: `list` reports the rows, `launch` adds one
//! after a delay (widening the check/spawn race the launch lock closes).

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, TerminalSection, UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tracing_subscriber::fmt::MakeWriter;

const FIXTURE_TOKEN: &str = "test-token-fixture-deadbeef";
const DEADLINE: Duration = Duration::from_secs(10);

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

#[derive(Clone, Copy)]
enum ListMode {
    Rows,
    Err,
    Malformed,
}

/// What the fake runner answers to `ping`.
#[derive(Clone, Copy)]
enum PingMode {
    /// Not implemented (an error reply): the probe fails, the list stays 200.
    Err,
    /// An OLD runner: `{"pong":true}` and no capability list; it also
    /// rejects a launch carrying a `renderer` field like `deny_unknown_fields`.
    Old,
    /// A runner that knows the renderer for Claude alone: no
    /// `fullscreen_harnesses`, and a refusal in its own words for omp.
    ClaudeOnly,
    /// A NEW runner: reports `launch_renderers` and `fullscreen_harnesses`.
    New,
}

struct Fake {
    socket: std::path::PathBuf,
    conns: Arc<AtomicUsize>,
    rows: Arc<Mutex<Vec<serde_json::Value>>>,
    ops: Arc<Mutex<Vec<String>>>,
    launch_reqs: Arc<Mutex<Vec<serde_json::Value>>>,
}

impl Fake {
    fn launches(&self) -> usize {
        self.ops
            .lock()
            .unwrap()
            .iter()
            .filter(|o| *o == "launch")
            .count()
    }
}

fn row(id: &str, dead: bool) -> serde_json::Value {
    serde_json::json!({
        "id": id, "harness": "omp", "cwd": "/work/proj", "pane_pid": 4242,
        "cols": 120, "rows": 40, "pane_dead": dead,
    })
}

fn spawn_fake(dir: &std::path::Path, initial: Vec<serde_json::Value>, mode: ListMode) -> Fake {
    spawn_fake_with(dir, initial, mode, PingMode::Err)
}

fn spawn_fake_with(
    dir: &std::path::Path,
    initial: Vec<serde_json::Value>,
    mode: ListMode,
    ping: PingMode,
) -> Fake {
    let socket = dir.join("runner.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let conns = Arc::new(AtomicUsize::new(0));
    let rows = Arc::new(Mutex::new(initial));
    let ops: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let launch_reqs: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    let (c2, r2, o2, l2) = (
        conns.clone(),
        rows.clone(),
        ops.clone(),
        launch_reqs.clone(),
    );
    tokio::spawn(async move {
        let seq = Arc::new(AtomicUsize::new(0));
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            c2.fetch_add(1, Ordering::SeqCst);
            let (rows, ops, seq, launch_reqs) = (r2.clone(), o2.clone(), seq.clone(), l2.clone());
            tokio::spawn(async move {
                let mut reader = tokio::io::BufReader::new(stream);
                let mut line = String::new();
                if reader.read_line(&mut line).await.is_err() {
                    return;
                }
                let req: serde_json::Value = serde_json::from_str(line.trim()).unwrap_or_default();
                let op = req["op"].as_str().unwrap_or_default().to_string();
                ops.lock().unwrap().push(op.clone());
                let reply = match op.as_str() {
                    "list" => match mode {
                        ListMode::Rows => serde_json::json!({
                            "status": "ok", "data": rows.lock().unwrap().clone()
                        }),
                        ListMode::Err => serde_json::json!({
                            "status": "err", "code": "internal", "message": "boom"
                        }),
                        ListMode::Malformed => serde_json::json!({
                            "status": "ok", "data": "not-a-list"
                        }),
                    },
                    "ping" => match ping {
                        PingMode::Err => serde_json::json!({
                            "status": "err", "code": "not-found", "message": "no script"
                        }),
                        PingMode::Old => {
                            serde_json::json!({"status": "ok", "data": {"pong": true}})
                        }
                        PingMode::ClaudeOnly => serde_json::json!({
                            "status": "ok",
                            "data": {"pong": true, "launch_renderers": ["classic", "fullscreen"]}
                        }),
                        PingMode::New => serde_json::json!({
                            "status": "ok",
                            "data": {
                                "pong": true,
                                "launch_renderers": ["classic", "fullscreen", "wide"],
                                "fullscreen_harnesses": ["claude", "omp", "codex", "other"],
                                "capabilities": ["launch_id", "launch_look", "launch_rules"],
                            }
                        }),
                    },
                    "launch" if matches!(ping, PingMode::Old) && req.get("renderer").is_some() => {
                        launch_reqs.lock().unwrap().push(req.clone());
                        serde_json::json!({
                            "status": "err", "code": "bad-request",
                            "message": "bad request: unknown field `renderer`, expected one of `op`, `harness`"
                        })
                    }
                    "launch" if matches!(ping, PingMode::Old) && req.get("model").is_some() => {
                        serde_json::json!({
                            "status": "err", "code": "bad-request",
                            "message": "bad request: unknown field `model`, expected one of `op`, `harness`"
                        })
                    }
                    "launch"
                        if matches!(ping, PingMode::ClaudeOnly)
                            && req.get("renderer").is_some()
                            && req["harness"] != "claude" =>
                    {
                        launch_reqs.lock().unwrap().push(req.clone());
                        serde_json::json!({
                            "status": "err", "code": "bad-request",
                            "message": "renderer fullscreen requires harness claude"
                        })
                    }
                    "launch" => {
                        launch_reqs.lock().unwrap().push(req.clone());
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        let n = seq.fetch_add(1, Ordering::SeqCst);
                        let id = format!("new{n:05}");
                        rows.lock().unwrap().push(row(&id, false));
                        serde_json::json!({"status": "ok", "data": {"id": id}})
                    }
                    "place" if req["cwd"] == "/copies/login" => serde_json::json!({
                        "status": "ok",
                        "data": {"main": "/work/My_App", "root": "/copies/login", "copy": "login"}
                    }),
                    // A first look at a slow disk: longer than a launch waits.
                    "place" if req["cwd"] == "/copies/slow" => {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                        serde_json::json!({
                            "status": "ok",
                            "data": {"main": "/work/My_App", "root": "/copies/slow", "copy": "slow"}
                        })
                    }
                    _ => serde_json::json!({
                        "status": "err", "code": "not-found", "message": "no script"
                    }),
                };
                let mut stream = reader.into_inner();
                let _ = stream.write_all(reply.to_string().as_bytes()).await;
                let _ = stream.write_all(b"\n").await;
            });
        }
    });
    Fake {
        socket,
        conns,
        rows,
        ops,
        launch_reqs,
    }
}

async fn boot(
    socket: std::path::PathBuf,
    max_terms: Option<u64>,
    with_token: bool,
) -> (tempfile::TempDir, std::net::SocketAddr) {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("seed.md"), "# seed\n\none doc\n").unwrap();
    let daemon_name = format!("test-{}", tmp.path().file_name().unwrap().to_string_lossy());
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
            runner_socket: Some(socket),
            max_terms,
            ..Default::default()
        },
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    if with_token {
        std::fs::create_dir_all(&paths.config).unwrap();
        std::fs::write(paths.token_file(), FIXTURE_TOKEN).unwrap();
    }
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    (tmp, addr)
}

async fn launch(addr: std::net::SocketAddr, body: &str) -> (u16, serde_json::Value) {
    let resp = tokio::time::timeout(
        DEADLINE,
        reqwest::Client::new()
            .post(format!("http://{addr}/api/terms"))
            .header("Origin", format!("http://{addr}"))
            .header("x-kb-intent", "terminal")
            .header("Content-Type", "application/json")
            .body(body.to_string())
            .send(),
    )
    .await
    .expect("launch deadline")
    .unwrap();
    let status = resp.status().as_u16();
    let v = resp.json().await.unwrap_or_default();
    (status, v)
}

fn body(cwd: &str) -> String {
    format!("{{\"harness\":\"omp\",\"cwd\":\"{cwd}\"}}")
}

// ----------------------------------------------------- captured tracing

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

/// One process-wide capture (the server's tasks run on other threads, so a
/// thread-local default would miss them). Tests tell their lines apart by
/// a unique cwd basename.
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

fn audit_lines(marker: &str) -> Vec<String> {
    let text = String::from_utf8_lossy(&capture().0.lock().unwrap()).to_string();
    text.lines()
        .filter(|l| l.contains("launch_audit") && l.contains(marker))
        .map(String::from)
        .collect()
}

// ---------------------------------------------------------------- tests

#[tokio::test]
async fn cap_refuses_with_typed_429() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(
        tmp.path(),
        vec![row("aaaa0001", false), row("aaaa0002", false)],
        ListMode::Rows,
    );
    let (_t, addr) = boot(fake.socket.clone(), Some(2), false).await;
    let (status, v) = launch(addr, &body("/work/proj")).await;
    assert_eq!(status, 429, "{v}");
    assert_eq!(v["type"], "urn:kb:errors:terminal-cap", "{v}");
    assert!(v["detail"].as_str().unwrap().contains("2 of 2"), "{v}");
    assert_eq!(
        fake.launches(),
        0,
        "a refused launch never reaches the runner"
    );
}

#[tokio::test]
async fn dead_panes_do_not_count() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(
        tmp.path(),
        vec![row("aaaa0001", false), row("aaaa0002", true)],
        ListMode::Rows,
    );
    let (_t, addr) = boot(fake.socket.clone(), Some(2), false).await;
    let (status, v) = launch(addr, &body("/work/proj")).await;
    assert_eq!(status, 201, "{v}");
    assert_eq!(fake.launches(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_launches_at_cap_minus_one_admit_exactly_one() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(
        tmp.path(),
        vec![row("aaaa0001", false), row("aaaa0002", false)],
        ListMode::Rows,
    );
    let (_t, addr) = boot(fake.socket.clone(), Some(3), false).await;
    let b = body("/work/proj");
    let ((s1, v1), (s2, v2)) = tokio::join!(launch(addr, &b), launch(addr, &b));
    let mut statuses = [s1, s2];
    statuses.sort();
    assert_eq!(statuses, [201, 429], "{v1} / {v2}");
    assert_eq!(fake.launches(), 1, "exactly one launch reached the runner");
    assert_eq!(fake.rows.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn max_terms_zero_refuses_every_launch() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), vec![], ListMode::Rows);
    let (_t, addr) = boot(fake.socket.clone(), Some(0), false).await;
    for _ in 0..2 {
        let (status, v) = launch(addr, &body("/work/proj")).await;
        assert_eq!(status, 429, "{v}");
        assert_eq!(v["type"], "urn:kb:errors:terminal-cap", "{v}");
    }
    assert_eq!(fake.launches(), 0);
    // Body validation still comes first.
    let (status, _) = launch(addr, "{\"harness\":\"emacs\"}").await;
    assert_eq!(status, 400);
}

#[tokio::test]
async fn runner_list_error_fails_closed() {
    // Err reply -> the existing runner-error mapping (internal -> 502).
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), vec![], ListMode::Err);
    let (_t, addr) = boot(fake.socket.clone(), None, false).await;
    let (status, v) = launch(addr, &body("/work/proj")).await;
    assert_eq!(status, 502, "{v}");
    assert_eq!(fake.launches(), 0);

    // Unparseable data -> 502 bad reply.
    let tmp2 = tempfile::tempdir().unwrap();
    let fake2 = spawn_fake(tmp2.path(), vec![], ListMode::Malformed);
    let (_t2, addr2) = boot(fake2.socket.clone(), None, false).await;
    let (status, v) = launch(addr2, &body("/work/proj")).await;
    assert_eq!(status, 502, "{v}");
    assert_eq!(v["type"], "urn:kb:errors:terminal-bad-reply", "{v}");
    assert_eq!(fake2.launches(), 0);

    // Runner down -> 503.
    let tmp3 = tempfile::tempdir().unwrap();
    let (_t3, addr3) = boot(tmp3.path().join("absent.sock"), None, false).await;
    let (status, v) = launch(addr3, &body("/work/proj")).await;
    assert_eq!(status, 503, "{v}");
    assert_eq!(
        v["type"], "urn:kb:errors:terminal-runner-unavailable",
        "{v}"
    );
}

#[tokio::test]
async fn audit_line_has_no_prompt_or_full_path() {
    let _ = capture();
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), vec![], ListMode::Rows);
    let (_t, addr) = boot(fake.socket.clone(), Some(1), false).await;

    // Accepted: resume sid present, handoff excluded with resume, so use
    // two launches: one with a resume sid, one refused at the cap.
    let (status, _) = launch(
        addr,
        "{\"harness\":\"omp\",\"cwd\":\"/secret/parent/auditproj\",\"resume_sid\":\"sid-audit-1\"}",
    )
    .await;
    assert_eq!(status, 201);
    let lines = audit_lines("auditproj");
    assert_eq!(lines.len(), 1, "{lines:?}");
    let l = &lines[0];
    assert!(l.contains("terminal launch attempt"), "{l}");
    assert!(l.contains("harness=omp"), "{l}");
    assert!(l.contains("cwd_base=\"auditproj\""), "{l}");
    assert!(l.contains("resume_sid=\"sid-audit-1\""), "{l}");
    assert!(l.contains("identity="), "{l}");
    assert!(l.contains("outcome=accepted"), "{l}");
    assert!(!l.contains("/secret") && !l.contains("parent"), "{l}");

    // Refused at the cap (1 live): one more line, handoff token absent.
    let (status, _) = launch(
        addr,
        "{\"harness\":\"claude\",\"cwd\":\"/secret/parent/capproj\",\"handoff_from\":\"handoff-secret-77\"}",
    )
    .await;
    assert_eq!(status, 429);
    let lines = audit_lines("capproj");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("outcome=refused-cap"), "{}", lines[0]);
    assert!(lines[0].contains("harness=claude"), "{}", lines[0]);
    assert!(!lines[0].contains("handoff-secret-77"), "{}", lines[0]);
    assert!(!lines[0].contains("/secret"), "{}", lines[0]);

    // Bad request after the gate: exactly one line, unparsed harness is `-`.
    let (status, _) = launch(
        addr,
        "{\"harness\":\"emacs\",\"cwd\":\"/secret/parent/badproj\"}",
    )
    .await;
    assert_eq!(status, 400);
    let lines = audit_lines("badproj");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("outcome=bad-request"), "{}", lines[0]);
    assert!(lines[0].contains("harness=-"), "{}", lines[0]);
    assert!(!lines[0].contains("emacs"), "{}", lines[0]);
    for l in capture_all() {
        assert!(!l.contains("handoff-secret-77"), "{l}");
    }
}

fn capture_all() -> Vec<String> {
    audit_lines("")
}

#[tokio::test]
async fn gate_unchanged_for_launch() {
    let _ = capture();
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), vec![], ListMode::Rows);
    let (_t, addr) = boot(fake.socket.clone(), None, true).await;
    let c = reqwest::Client::new();
    let url = format!("http://{addr}/api/terms");
    let b = body("/secret/gatecwd");
    let post = || {
        c.post(&url)
            .header("Content-Type", "application/json")
            .body(b.clone())
    };
    let cases: Vec<(&str, reqwest::RequestBuilder, &str)> = vec![
        (
            "no Origin",
            post().header("x-kb-intent", "terminal"),
            "terminal-origin-refused",
        ),
        (
            "wrong Origin",
            post()
                .header("Origin", "https://evil.example")
                .header("x-kb-intent", "terminal"),
            // A foreign Origin may be refused by the daemon-wide origin
            // layer before the terminal gate; either way it is a 403.
            "origin-refused",
        ),
        (
            "no intent",
            post().header("Origin", format!("http://{addr}")),
            "terminal-intent-required",
        ),
        (
            "token caller",
            post()
                .header("Origin", format!("http://{addr}"))
                .header("x-kb-intent", "terminal")
                .header("Authorization", format!("Bearer {FIXTURE_TOKEN}")),
            "terminal-token-refused",
        ),
    ];
    for (name, req, urn) in cases {
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 403, "{name}");
        let text = resp.text().await.unwrap();
        assert!(text.contains(urn), "{name}: {text}");
    }
    assert_eq!(
        fake.conns.load(Ordering::SeqCst),
        0,
        "gate never reaches the runner"
    );
    assert!(
        audit_lines("gatecwd").is_empty(),
        "a gate refusal logs no launch line"
    );
}

// ------------------------------------------------- MAXTERMS: list facts

async fn list_terms(addr: std::net::SocketAddr) -> serde_json::Value {
    let resp = tokio::time::timeout(
        DEADLINE,
        reqwest::Client::new()
            .get(format!("http://{addr}/api/terms"))
            .header("Origin", format!("http://{addr}"))
            .header("x-kb-intent", "terminal")
            .send(),
    )
    .await
    .expect("list deadline")
    .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    resp.json().await.unwrap()
}

#[tokio::test]
async fn list_reports_cap_and_live_count_up_to_the_refusal() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), vec![], ListMode::Rows);
    let (_t, addr) = boot(fake.socket.clone(), Some(3), false).await;
    for n in 1..=3u64 {
        let (status, v) = launch(addr, &body("/work/proj")).await;
        assert_eq!(status, 201, "{v}");
        let l = list_terms(addr).await;
        assert_eq!(l["max_terms"], 3, "{l}");
        assert_eq!(l["live_count"], n, "{l}");
    }
    let l = list_terms(addr).await;
    assert_eq!(l["live_count"], l["max_terms"], "{l}");
    let (status, v) = launch(addr, &body("/work/proj")).await;
    assert_eq!(status, 429, "{v}");
    assert_eq!(v["type"], "urn:kb:errors:terminal-cap", "{v}");
    assert_eq!(fake.launches(), 3);
}

#[tokio::test]
async fn list_live_count_excludes_dead_panes() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(
        tmp.path(),
        vec![row("aaaa0001", false), row("aaaa0002", true)],
        ListMode::Rows,
    );
    let (_t, addr) = boot(fake.socket.clone(), Some(5), false).await;
    let l = list_terms(addr).await;
    assert_eq!(l["live_count"], 1, "{l}");
    assert_eq!(l["terms"].as_array().unwrap().len(), 2, "{l}");
}

#[tokio::test]
async fn list_reports_zero_cap_as_zero() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), vec![], ListMode::Rows);
    let (_t, addr) = boot(fake.socket.clone(), Some(0), false).await;
    let l = list_terms(addr).await;
    assert_eq!(l["max_terms"], 0, "{l}");
    assert_eq!(l["live_count"], 0, "{l}");
}

#[tokio::test]
async fn list_omits_facts_on_a_malformed_runner_list() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake(tmp.path(), vec![], ListMode::Malformed);
    let (_t, addr) = boot(fake.socket.clone(), Some(3), false).await;
    let l = list_terms(addr).await;
    assert!(l.get("max_terms").is_none(), "{l}");
    assert!(l.get("live_count").is_none(), "{l}");
}

// ------------------------------------------------------- FSR2: renderer

const OMP_FULL: &str = "{\"harness\":\"omp\",\"cwd\":\"/work/proj\",\"renderer\":\"fullscreen\"}";

fn claude_body(cwd: &str, extra: &str) -> String {
    format!("{{\"harness\":\"claude\",\"cwd\":\"{cwd}\"{extra}}}")
}

#[tokio::test]
async fn fullscreen_renderer_is_forwarded_and_classic_is_forwarded_absent() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake_with(tmp.path(), vec![], ListMode::Rows, PingMode::New);
    let (_t, addr) = boot(fake.socket.clone(), Some(8), false).await;
    let (status, v) = launch(
        addr,
        &claude_body("/work/proj", ",\"renderer\":\"fullscreen\""),
    )
    .await;
    assert_eq!(status, 201, "{v}");
    let (status, v) = launch(
        addr,
        &claude_body("/work/proj", ",\"renderer\":\"classic\""),
    )
    .await;
    assert_eq!(status, 201, "{v}");
    let (status, v) = launch(addr, &claude_body("/work/proj", "")).await;
    assert_eq!(status, 201, "{v}");
    let reqs = fake.launch_reqs.lock().unwrap().clone();
    assert_eq!(reqs.len(), 3, "{reqs:?}");
    assert_eq!(reqs[0]["renderer"], "fullscreen", "{}", reqs[0]);
    assert!(
        reqs[1].get("renderer").is_none(),
        "classic is ABSENT: {}",
        reqs[1]
    );
    assert!(reqs[2].get("renderer").is_none(), "{}", reqs[2]);
}

/// omp takes the same choice, also when a handoff starts it.
#[tokio::test]
async fn omp_takes_the_fullscreen_renderer_with_and_without_a_handoff() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake_with(tmp.path(), vec![], ListMode::Rows, PingMode::New);
    let (_t, addr) = boot(fake.socket.clone(), Some(8), false).await;
    let handoff = OMP_FULL.replace("}", ",\"handoff_from\":\"sid-1\"}");
    for body in [OMP_FULL, handoff.as_str()] {
        let (status, v) = launch(addr, body).await;
        assert_eq!(status, 201, "{v}");
    }
    let reqs = fake.launch_reqs.lock().unwrap().clone();
    assert_eq!(reqs.len(), 2, "{reqs:?}");
    for req in &reqs {
        assert_eq!(req["harness"], "omp", "{req}");
        assert_eq!(req["renderer"], "fullscreen", "{req}");
    }
    assert_eq!(reqs[1]["handoff_from"], "sid-1", "{}", reqs[1]);
}

/// A runner that knows the renderer for Claude alone: the list does not name
/// omp, a launch that comes anyway gets the typed refusal, and Claude's goes
/// through.
#[tokio::test]
async fn a_runner_that_knows_it_for_claude_alone_refuses_omp_with_the_typed_reason() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake_with(tmp.path(), vec![], ListMode::Rows, PingMode::ClaudeOnly);
    let (_t, addr) = boot(fake.socket.clone(), Some(8), false).await;
    let l = list_terms(addr).await;
    assert_eq!(
        l["launch_renderers"],
        serde_json::json!(["classic", "fullscreen"]),
        "{l}"
    );
    assert!(l.get("fullscreen_harnesses").is_none(), "{l}");
    let (status, v) = launch(addr, OMP_FULL).await;
    assert_eq!(status, 409, "{v}");
    assert_eq!(
        v["type"], "urn:kb:errors:terminal-renderer-unsupported",
        "{v}"
    );
    let (status, v) = launch(
        addr,
        &claude_body("/work/proj", ",\"renderer\":\"fullscreen\""),
    )
    .await;
    assert_eq!(status, 201, "{v}");
}

#[tokio::test]
async fn bad_renderer_values_and_combinations_are_400_before_the_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake_with(tmp.path(), vec![], ListMode::Rows, PingMode::New);
    let (_t, addr) = boot(fake.socket.clone(), Some(8), false).await;
    let cases = [
        // unknown values (closed enum; case-sensitive; no free text)
        claude_body("/work/proj", ",\"renderer\":\"wide\""),
        claude_body("/work/proj", ",\"renderer\":\"Fullscreen\""),
        claude_body("/work/proj", ",\"renderer\":\"\""),
        claude_body("/work/proj", ",\"renderer\":true"),
        // only claude and omp have a renderer
        "{\"harness\":\"grok\",\"cwd\":\"/work/proj\",\"renderer\":\"fullscreen\"}".to_string(),
        "{\"harness\":\"codex\",\"cwd\":\"/work/proj\",\"renderer\":\"classic\"}".to_string(),
        // a handoff into claude always stays classic
        claude_body(
            "/work/proj",
            ",\"handoff_from\":\"sid-1\",\"renderer\":\"fullscreen\"",
        ),
        // no env knob rides the launch body
        claude_body("/work/proj", ",\"env\":{\"CLAUDE_CODE_NO_FLICKER\":\"1\"}"),
    ];
    for body in cases {
        let (status, v) = launch(addr, &body).await;
        assert_eq!(status, 400, "{body} -> {v}");
        assert!(
            !v.to_string().contains("Fullscreen") && !v.to_string().contains("wide"),
            "no value is echoed: {v}"
        );
    }
    assert_eq!(
        fake.launches(),
        0,
        "a refused launch never reaches the runner"
    );
}

#[tokio::test]
async fn old_runner_refuses_fullscreen_with_a_typed_reason_and_serves_classic() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake_with(tmp.path(), vec![], ListMode::Rows, PingMode::Old);
    let (_t, addr) = boot(fake.socket.clone(), Some(8), false).await;
    let (status, v) = launch(
        addr,
        &claude_body("/work/proj", ",\"renderer\":\"fullscreen\""),
    )
    .await;
    assert_eq!(status, 409, "{v}");
    assert_eq!(
        v["type"], "urn:kb:errors:terminal-renderer-unsupported",
        "{v}"
    );
    // Classic (field absent) still launches against the same old runner.
    let (status, v) = launch(addr, &claude_body("/work/proj", "")).await;
    assert_eq!(status, 201, "{v}");
    let (status, v) = launch(
        addr,
        &claude_body("/work/proj", ",\"renderer\":\"classic\""),
    )
    .await;
    assert_eq!(status, 201, "{v}");
}

#[tokio::test]
async fn list_reports_launch_renderers_only_from_a_runner_that_has_them() {
    // New runner: the capability rides the list (unknown names filtered).
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake_with(tmp.path(), vec![], ListMode::Rows, PingMode::New);
    let (_t, addr) = boot(fake.socket.clone(), Some(3), false).await;
    let l = list_terms(addr).await;
    assert_eq!(
        l["launch_renderers"],
        serde_json::json!(["classic", "fullscreen"]),
        "{l}"
    );
    assert_eq!(
        l["fullscreen_harnesses"],
        serde_json::json!(["claude", "omp"]),
        "{l}"
    );
    assert_eq!(l["launch_look"], true, "{l}");
    // Old runner (pong only) and a failing ping: the keys are absent and the
    // list is still 200 with its facts.
    for ping in [PingMode::Old, PingMode::Err] {
        let tmp = tempfile::tempdir().unwrap();
        let fake = spawn_fake_with(
            tmp.path(),
            vec![row("aaaa0001", false)],
            ListMode::Rows,
            ping,
        );
        let (_t, addr) = boot(fake.socket.clone(), Some(3), false).await;
        let l = list_terms(addr).await;
        assert!(l.get("launch_renderers").is_none(), "{l}");
        assert!(l.get("fullscreen_harnesses").is_none(), "{l}");
        assert!(l.get("launch_look").is_none(), "{l}");
        assert_eq!(l["live_count"], 1, "{l}");
    }
}

#[tokio::test]
async fn renderer_launch_keeps_the_gate_and_refuses_token_callers() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake_with(tmp.path(), vec![], ListMode::Rows, PingMode::New);
    let (_t, addr) = boot(fake.socket.clone(), None, true).await;
    let c = reqwest::Client::new();
    let resp = c
        .post(format!("http://{addr}/api/terms"))
        .header("Origin", format!("http://{addr}"))
        .header("x-kb-intent", "terminal")
        .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"))
        .header("Content-Type", "application/json")
        .body(claude_body("/work/proj", ",\"renderer\":\"fullscreen\""))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 403);
    assert!(resp
        .text()
        .await
        .unwrap()
        .contains("terminal-token-refused"));
    assert_eq!(
        fake.conns.load(Ordering::SeqCst),
        0,
        "the gate never dials the runner"
    );
}

/// Write one text of the operator's rules; the answer.
async fn put_rules(
    addr: std::net::SocketAddr,
    rev: u64,
    project: Option<&str>,
    text: &str,
) -> (u16, serde_json::Value) {
    let resp = reqwest::Client::new()
        .put(format!("http://{addr}/api/term-rules"))
        .header("Origin", format!("http://{addr}"))
        .header("x-kb-intent", "terminal")
        .header("Content-Type", "application/json")
        .header("If-Match", format!("\"{rev}\""))
        .body(serde_json::json!({"project": project, "text": text}).to_string())
        .send()
        .await
        .unwrap();
    (resp.status().as_u16(), resp.json().await.unwrap())
}

#[tokio::test]
async fn the_operators_rules_go_with_a_launch_unless_it_leaves_them_out() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake_with(tmp.path(), vec![], ListMode::Rows, PingMode::New);
    let (_t, addr) = boot(fake.socket.clone(), Some(20), false).await;
    let (status, v) = put_rules(addr, 0, None, "Answer in Italian.").await;
    assert_eq!(
        (status, &v["runner_takes"]),
        (200, &serde_json::json!(true)),
        "{v}"
    );
    let (status, v) = put_rules(addr, 1, Some("proj"), "Tests run in CI only.").await;
    assert_eq!(
        (status, &v["projects"]),
        (
            200,
            &serde_json::json!([{"project": "proj", "text": "Tests run in CI only."}])
        )
    );
    let (status, v) = put_rules(addr, 1, None, "Late.").await;
    assert_eq!((status, &v["rev"]), (412, &serde_json::json!(2)), "{v}");

    for (body, everywhere, project) in [
        (r#"{"harness":"claude","cwd":"/work/proj"}"#, true, true),
        (r#"{"harness":"omp","cwd":"/work/other"}"#, true, false),
        (
            r#"{"harness":"omp","cwd":"/work/proj","handoff_from":"s-1"}"#,
            true,
            true,
        ),
        (
            r#"{"harness":"claude","cwd":"/work/proj","rules":false}"#,
            false,
            false,
        ),
        (r#"{"harness":"codex","cwd":"/work/proj"}"#, false, false),
    ] {
        let (status, v) = launch(addr, body).await;
        assert_eq!(status, 201, "{v}");
        let sent = fake.launch_reqs.lock().unwrap().last().unwrap().clone();
        let rules = sent.get("rules").and_then(|r| r.as_str());
        assert_eq!(
            rules.is_some_and(|r| r.contains("Answer in Italian.")),
            everywhere,
            "{body}"
        );
        assert_eq!(
            rules.is_some_and(|r| r.contains("Tests run in CI only.")),
            project,
            "{body}"
        );
    }
}

/// A copy may lie anywhere; its rules are those of the main folder, under the name
/// as it is spelled there. A runner that cannot say where it is changes nothing.
#[tokio::test]
async fn a_launch_in_a_copy_goes_with_the_rules_of_the_main_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake_with(tmp.path(), vec![], ListMode::Rows, PingMode::New);
    let (_t, addr) = boot(fake.socket.clone(), Some(20), false).await;
    let asked = || {
        let ops = fake.ops.lock().unwrap();
        ops.iter().filter(|op| *op == "place").count()
    };
    let (status, v) = put_rules(addr, 0, Some("My_App"), "Tests run in CI only.").await;
    assert_eq!(status, 200, "{v}");
    for (harness, cwd, project, asks) in [
        ("claude", "/work/My_App/web", true, 0),
        ("claude", "/copies/login", true, 1),
        // Known by now.
        ("omp", "/copies/login", true, 1),
        ("omp", "/copies/other", false, 2),
    ] {
        let body = serde_json::json!({"harness": harness, "cwd": cwd}).to_string();
        let (status, v) = launch(addr, &body).await;
        assert_eq!(status, 201, "{v}");
        let sent = fake.launch_reqs.lock().unwrap().last().unwrap().clone();
        let rules = sent.get("rules").and_then(|r| r.as_str());
        let has = rules.is_some_and(|r| r.contains("In the project My_App:"));
        assert_eq!((has, asked()), (project, asks), "{cwd}");
    }

    let read = |query: &str| {
        let url = format!("http://{addr}/api/term-rules{query}");
        let ask = reqwest::Client::new()
            .get(url)
            .header("Origin", format!("http://{addr}"))
            .header("x-kb-intent", "terminal");
        async move {
            let resp = ask.send().await.unwrap();
            let status = resp.status().as_u16();
            (status, resp.json::<serde_json::Value>().await.unwrap())
        }
    };
    let (_, v) = read("?cwd=/copies/login").await;
    assert_eq!(v["main"], "/work/My_App", "{v}");
    for none in ["", "?cwd=/copies/other"] {
        let (status, v) = read(none).await;
        assert_eq!((status, v.get("main")), (200, None), "{v}");
    }
    assert_eq!(read("?cwd=copies/login").await.0, 400);

    // The form waits for a slow disk: what it does not name would go along all the
    // same. The launch after it has the answer already.
    let (_, v) = read("?cwd=/copies/slow").await;
    assert_eq!(v["main"], "/work/My_App", "{v}");
    let body = serde_json::json!({"harness": "claude", "cwd": "/copies/slow"}).to_string();
    assert_eq!(launch(addr, &body).await.0, 201);
    let sent = fake.launch_reqs.lock().unwrap().last().unwrap().clone();
    assert!(sent["rules"].as_str().unwrap().contains("My_App"), "{sent}");
}

/// One project for the terminal and for the session that runs in it, before
/// anything of it was saved.
#[tokio::test]
async fn a_new_copy_stands_with_its_main_folder_everywhere() {
    let tmp = tempfile::tempdir().unwrap();
    let mut copy = row("copy0001", false);
    copy["cwd"] = "/copies/login".into();
    copy["place"] = serde_json::json!({
        "main": "/work/My_App", "root": "/copies/login", "copy": "login", "branch": "fix/login"
    });
    let fake = spawn_fake(
        tmp.path(),
        vec![copy, row("plain001", false)],
        ListMode::Rows,
    );
    let (_t, addr) = boot(fake.socket.clone(), Some(20), false).await;
    let v = list_terms(addr).await;
    let of = |n: usize, key: &str| v["terms"][n].get(key).cloned().unwrap_or_default();
    assert_eq!(of(0, "project"), "my-app", "{v}");
    assert_eq!(of(0, "project_slug"), "my-app", "{v}");
    assert_eq!(of(0, "place")["branch"], "fix/login", "{v}");
    // A runner that says nothing of a folder leaves the row as it was.
    for key in ["project", "project_slug", "place"] {
        assert!(of(1, key).is_null(), "{key}: {v}");
    }

    let http = reqwest::Client::new();
    let beat = http
        .post(format!("http://{addr}/api/sessions/beat"))
        .header("Origin", "http://localhost:4000")
        .json(&serde_json::json!({
            "v": 1, "session_id": "s-copy", "harness": "omp", "event": "start",
            "at": chrono::Utc::now().to_rfc3339(), "cwd": "/copies/login"
        }))
        .send()
        .await
        .unwrap();
    assert!(beat.status().is_success(), "{}", beat.status());
    let live = http.get(format!("http://{addr}/api/sessions/live-status"));
    let live: serde_json::Value = live.send().await.unwrap().json().await.unwrap();
    assert_eq!(live["sessions"][0]["project"], "my-app", "{live}");
}

#[tokio::test]
async fn a_runner_from_before_the_rules_starts_the_session_without_them() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake_with(tmp.path(), vec![], ListMode::Rows, PingMode::Old);
    let (_t, addr) = boot(fake.socket.clone(), Some(20), false).await;
    let (status, v) = put_rules(addr, 0, None, "Answer in Italian.").await;
    assert_eq!(
        (status, &v["runner_takes"]),
        (200, &serde_json::json!(false)),
        "{v}"
    );
    let (status, v) = launch(addr, r#"{"harness":"claude","cwd":"/work/proj"}"#).await;
    assert_eq!(status, 201, "{v}");
    let sent = fake.launch_reqs.lock().unwrap().last().unwrap().clone();
    assert!(sent.get("rules").is_none());
}

#[tokio::test]
async fn a_fresh_session_starts_on_the_model_that_was_asked_for() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake_with(tmp.path(), vec![], ListMode::Rows, PingMode::New);
    let (_t, addr) = boot(fake.socket.clone(), Some(20), false).await;
    let (status, v) = launch(
        addr,
        r#"{"harness":"codex","cwd":"/work/proj","model":"gpt-6-luna"}"#,
    )
    .await;
    assert_eq!(status, 201, "{v}");
    let sent = fake.launch_reqs.lock().unwrap().last().unwrap().clone();
    assert_eq!(sent["model"], "gpt-6-luna");
    for body in [
        r#"{"harness":"claude","cwd":"/work/proj","model":"--kb-off"}"#,
        r#"{"harness":"opencode","cwd":"/work/proj","model":"opus"}"#,
        r#"{"harness":"omp","cwd":"/work/proj","model":"opus","handoff_from":"s-1"}"#,
        r#"{"harness":"omp","cwd":"/work/proj","model":"opus","resume_sid":"s-1"}"#,
    ] {
        let (status, v) = launch(addr, body).await;
        assert_eq!(status, 400, "{body}: {v}");
    }
    assert_eq!(fake.launch_reqs.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_runner_from_before_the_model_refuses_it_with_the_typed_reason() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake_with(tmp.path(), vec![], ListMode::Rows, PingMode::Old);
    let (_t, addr) = boot(fake.socket.clone(), Some(20), false).await;
    let (status, v) = launch(
        addr,
        r#"{"harness":"claude","cwd":"/work/proj","model":"opus"}"#,
    )
    .await;
    assert_eq!(status, 409, "{v}");
    assert_eq!(v["type"], "urn:kb:errors:terminal-model-unsupported", "{v}");
}

/// One request to `/api/ideas{path}` as the page sends it, or with the token.
async fn ideas(
    addr: std::net::SocketAddr,
    method: reqwest::Method,
    path: &str,
    body: serde_json::Value,
    token: bool,
) -> (u16, serde_json::Value) {
    let mut req = reqwest::Client::new()
        .request(method, format!("http://{addr}/api/ideas{path}"))
        .header("Origin", format!("http://{addr}"))
        .header("x-kb-intent", "terminal")
        .header("Content-Type", "application/json");
    if token {
        req = req.header("Authorization", format!("Bearer {FIXTURE_TOKEN}"));
    }
    if !body.is_null() {
        req = req.body(body.to_string());
    }
    let resp = req.send().await.unwrap();
    let status = resp.status().as_u16();
    (status, resp.json().await.unwrap_or_default())
}

#[tokio::test]
async fn an_idea_starts_a_session_in_its_folder_and_says_which() {
    use reqwest::Method;
    use serde_json::{json, Value};
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake_with(tmp.path(), vec![], ListMode::Rows, PingMode::New);
    let (_t, addr) = boot(fake.socket.clone(), Some(1), false).await;
    let add = json!({"project": "proj", "title": "One search", "cwd": "/work/proj"});
    let (status, one) = ideas(addr, Method::POST, "", add.clone(), false).await;
    assert_eq!((status, &one["state"]), (201, &json!("open")), "{one}");
    let (status, same) = ideas(addr, Method::POST, "", add, false).await;
    assert_eq!((status, &same["id"]), (200, &one["id"]));

    let path = format!("/{}/start", one["id"].as_str().unwrap());
    let (status, v) = ideas(addr, Method::POST, &path, json!({}), false).await;
    assert_eq!(status, 400, "no harness: {v}");
    let gone = json!({"term": "zzzz9999"});
    let (status, v) = ideas(addr, Method::POST, &path, gone, false).await;
    assert_eq!(status, 409, "{v}");
    assert_eq!(v["type"], "urn:kb:errors:idea-not-started");
    assert_eq!(fake.launches(), 0);

    let how = json!({"harness": "omp", "model": "opus"});
    let (status, v) = ideas(addr, Method::POST, &path, how, false).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(
        (&v["state"], &v["started"]["term"]),
        (&json!("started"), &json!("new00000"))
    );
    let sent = fake.launch_reqs.lock().unwrap().last().unwrap().clone();
    assert_eq!(
        (&sent["harness"], &sent["model"], &sent["cwd"]),
        (&json!("omp"), &json!("opus"), &json!("/work/proj"))
    );

    let (status, v) = ideas(addr, Method::POST, &path, json!({"harness": "omp"}), false).await;
    assert_eq!(status, 409, "a second press: {v}");
    assert!(v["detail"].as_str().unwrap().contains("already"), "{v}");

    // At the cap nothing starts, and the refusal is the launch route's own.
    let two = json!({"project": "proj", "title": "Another", "cwd": "/work/proj"});
    let (_, two) = ideas(addr, Method::POST, "", two, false).await;
    let path = format!("/{}/start", two["id"].as_str().unwrap());
    let (status, v) = ideas(addr, Method::POST, &path, json!({"harness": "omp"}), false).await;
    assert_eq!(status, 409, "{v}");
    assert_eq!(fake.launches(), 1);

    let (status, v) = ideas(addr, Method::GET, "?project=proj", Value::Null, false).await;
    assert_eq!(status, 200);
    let states: Vec<&str> = v["ideas"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["state"].as_str().unwrap())
        .collect();
    assert_eq!(states, ["started", "open"]);
    let (_, v) = ideas(addr, Method::GET, "?project=other", Value::Null, false).await;
    assert_eq!(v["ideas"], json!([]));
}

/// The look of a page goes with its launch, and with the next one that no page
/// asks for. Until a page named one there is none.
#[tokio::test]
async fn a_launch_carries_the_look_of_the_page_and_a_later_one_the_last() {
    use reqwest::Method;
    use serde_json::{json, Value};
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake_with(tmp.path(), vec![], ListMode::Rows, PingMode::New);
    let (_t, addr) = boot(fake.socket.clone(), Some(20), false).await;
    let sent = || {
        let req = fake.launch_reqs.lock().unwrap().last().unwrap().clone();
        (req["look"].clone(), req["own_theme"].clone())
    };
    let plain = r#"{"harness":"claude","cwd":"/work/proj"}"#;
    let (status, v) = launch(addr, plain).await;
    assert_eq!(status, 201, "{v}");
    assert_eq!(sent(), (Value::Null, Value::Null), "nothing is invented");

    let bad = r#"{"harness":"claude","cwd":"/work/proj","look":"sepia"}"#;
    let (status, v) = launch(addr, bad).await;
    assert_eq!((status, fake.launches()), (400, 1), "{v}");

    let own = r#"{"harness":"claude","cwd":"/work/proj","look":"dark","own_theme":true}"#;
    assert_eq!(launch(addr, own).await.0, 201);
    assert_eq!(sent(), (json!("dark"), json!(true)));

    let light = r#"{"harness":"codex","cwd":"/work/proj","look":"light"}"#;
    assert_eq!(launch(addr, light).await.0, 201);
    assert_eq!(sent(), (json!("light"), Value::Null));

    // An idea in line starts by itself, long after the page.
    let add = json!({"project": "proj", "title": "One search", "cwd": "/work/proj"});
    let (_, one) = ideas(addr, Method::POST, "", add, false).await;
    let path = format!("/{}/start", one["id"].as_str().unwrap());
    let (status, v) = ideas(addr, Method::POST, &path, json!({"harness": "omp"}), false).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(sent(), (json!("light"), Value::Null));
}

/// A runner from before the look refuses a field it does not know, so it is
/// not sent one: the terminal starts as it always did.
#[tokio::test]
async fn a_runner_from_before_the_look_is_not_told() {
    for ping in [PingMode::Old, PingMode::ClaudeOnly, PingMode::Err] {
        let tmp = tempfile::tempdir().unwrap();
        let fake = spawn_fake_with(tmp.path(), vec![], ListMode::Rows, ping);
        let (_t, addr) = boot(fake.socket.clone(), Some(20), false).await;
        let body = r#"{"harness":"claude","cwd":"/work/proj","look":"light","own_theme":true}"#;
        let (status, v) = launch(addr, body).await;
        assert_eq!(status, 201, "{v}");
        let sent = fake.launch_reqs.lock().unwrap().last().unwrap().clone();
        assert!(
            sent.get("look").is_none() && sent.get("own_theme").is_none(),
            "{sent}"
        );
    }
}

/// An agent writes ideas down and closes them with its token; it starts none.
#[tokio::test]
async fn a_token_writes_and_closes_ideas_and_starts_none() {
    use reqwest::Method;
    use serde_json::{json, Value};
    let tmp = tempfile::tempdir().unwrap();
    let fake = spawn_fake_with(tmp.path(), vec![], ListMode::Rows, PingMode::New);
    let (_t, addr) = boot(fake.socket.clone(), Some(5), true).await;
    let add = json!({"project": "proj", "title": "One search", "cwd": "/work/proj"});
    let (status, one) = ideas(addr, Method::POST, "", add, true).await;
    assert_eq!(status, 201, "{one}");
    let id = one["id"].as_str().unwrap();
    let start = json!({"harness": "omp"});
    let (status, v) = ideas(addr, Method::POST, &format!("/{id}/start"), start, true).await;
    assert_eq!(status, 403, "{v}");
    // Nor does it make kb start one when its turn comes.
    let (status, _) = ideas(addr, Method::PUT, &format!("/{id}/line"), json!({}), true).await;
    assert_eq!(status, 403);
    let on = json!({"on": true, "at_once": 1, "harness": "omp"});
    let (status, _) = ideas(addr, Method::PUT, "/queue", on.clone(), true).await;
    assert_eq!(status, 403);
    assert_eq!(fake.conns.load(Ordering::SeqCst), 0);
    let (status, _) = ideas(addr, Method::PUT, "/queue", on, false).await;
    assert_eq!(status, 204);
    let within = |hours: Value| json!({"on": true, "at_once": 1, "harness": "omp", "hours": hours});
    let night = json!({"from": 1380, "to": 420, "zone": "Europe/Rome"});
    let (status, _) = ideas(addr, Method::PUT, "/queue", within(night.clone()), true).await;
    assert_eq!(status, 403);
    for bad in [
        json!({"from": 60, "to": 60}),
        json!({"from": 61, "to": 120}),
        json!({"from": 60, "to": 1440}),
        json!({"from": 60, "to": 120, "zone": "Mars/Base"}),
    ] {
        let (status, v) = ideas(addr, Method::PUT, "/queue", within(bad), false).await;
        assert_eq!(status, 400, "{v}");
        assert_eq!(v["type"], "urn:kb:errors:bad-idea");
    }
    let (_, v) = ideas(addr, Method::GET, "", Value::Null, true).await;
    assert!(v["queue"].get("hours").is_none(), "{v}");
    let (status, _) = ideas(addr, Method::PUT, "/queue", within(night.clone()), false).await;
    assert_eq!(status, 204);
    let (_, v) = ideas(addr, Method::GET, "", Value::Null, true).await;
    assert_eq!(v["queue"]["hours"], night);
    let (status, v) = ideas(addr, Method::PUT, &format!("/{id}/line"), json!({}), false).await;
    assert_eq!((status, &v["id"]), (200, &one["id"]));
    let (_, v) = ideas(addr, Method::GET, "", Value::Null, true).await;
    assert_eq!(v["queue"]["ids"], json!([one["id"]]));
    let done = json!({"state": "done"});
    let (status, v) = ideas(addr, Method::PATCH, &format!("/{id}"), done, true).await;
    assert_eq!((status, &v["state"]), (200, &json!("done")));
    let (status, _) = ideas(addr, Method::DELETE, &format!("/{id}"), Value::Null, true).await;
    assert_eq!(status, 204);
    let (status, _) = ideas(addr, Method::DELETE, &format!("/{id}"), Value::Null, true).await;
    assert_eq!(status, 404);
}

// ------------------------------------------- which session it is from

/// The acts in the ledger, as `kind state`, the last line of each.
fn acts(tmp: &std::path::Path) -> Vec<String> {
    let name = format!("test-{}", tmp.file_name().unwrap().to_string_lossy());
    let file = KbPaths::rooted_at(tmp, name).session_links_file();
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let mut acts: BTreeMap<String, String> = BTreeMap::new();
    let mut order = Vec::new();
    for line in text.lines() {
        let row: serde_json::Value = serde_json::from_str(line).unwrap();
        let field = |key: &str| row[key].as_str().unwrap().to_string();
        let said = format!("{} {}", field("kind"), field("state"));
        if acts.insert(field("request"), said).is_none() {
            order.push(field("request"));
        }
    }
    order.iter().map(|id| acts[id].clone()).collect()
}

#[tokio::test]
async fn a_launch_says_which_session_it_is_from_and_a_refused_one_is_no_link() {
    let dir = tempfile::tempdir().unwrap();
    let fake = spawn_fake(dir.path(), Vec::new(), ListMode::Rows);
    let (tmp, addr) = boot(fake.socket.clone(), Some(2), false).await;
    for (key, kind) in [("handoff_from", "handover"), ("started_from", "started")] {
        let body = format!("{{\"harness\":\"omp\",\"cwd\":\"/work/proj\",\"{key}\":\"sid-1\"}}");
        let (status, answer) = launch(addr, &body).await;
        assert_eq!(status, 201, "{answer}");
        let list = list_terms(addr).await;
        let row = list["terms"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == answer["id"])
            .expect("the new terminal");
        assert_eq!(row["origin"]["kind"], kind, "{row}");
        assert_eq!(row["origin"]["session_id"], "sid-1", "{row}");
        assert_eq!(row["origin"]["by"], "you", "{row}");
        assert_eq!(row["origin"]["captured"], false, "{row}");
    }
    // The runner is never told: an older one would refuse the launch.
    let reqs = fake.launch_reqs.lock().unwrap().clone();
    assert!(reqs[1].get("started_from").is_none(), "{}", reqs[1]);

    let third = "{\"harness\":\"omp\",\"cwd\":\"/work/proj\",\"started_from\":\"sid-1\"}";
    assert_eq!(launch(addr, third).await.0, 429);
    for bad in ["\"-rf\"", "\"a b\"", "\"sid-1\",\"resume_sid\":\"sid-2\""] {
        let body = format!("{{\"harness\":\"omp\",\"cwd\":\"/work\",\"started_from\":{bad}}}");
        assert_eq!(launch(addr, &body).await.0, 400, "{bad}");
    }
    assert_eq!(
        acts(tmp.path()),
        ["handover planned", "started planned", "started failed"]
    );
}
