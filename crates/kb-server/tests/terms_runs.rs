//! The small terminals of a conversation (RUNS) over the REAL router with a FAKE
//! runner: who may ask, what reaches the runner, what comes back, the socket, and
//! that nothing of it is kept.
//!
//! The answers of the fake are the golden files of `kb-term`. Every command and
//! output here is made up.

mod common;

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, TerminalSection, UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::Message;

const FIXTURE_TOKEN: &str = "test-token-fixture-deadbeef";
const TERM_ID: &str = "abcd1234";
const HELLO: &str = r#"{"t":"hello","harness":"run"}"#;

macro_rules! golden {
    ($name:literal) => {
        include_str!(concat!("../../kb-term/tests/golden-runs/", $name))
    };
}

/// Every route but the socket and the ticket: its method, its path below `/runs`,
/// the op it becomes and the answer. The body is the op without its name and ids.
const ROUTES: [(&str, &str, &str, &str); 9] = [
    (
        "POST",
        "/programs",
        golden!("req_programs.json"),
        golden!("programs_data.json"),
    ),
    ("GET", "", golden!("req_list.json"), golden!("runs.json")),
    (
        "POST",
        "",
        golden!("req_start.json"),
        golden!("run_running.json"),
    ),
    (
        "POST",
        "",
        golden!("req_start_script.json"),
        golden!("run_running.json"),
    ),
    (
        "POST",
        "/r7k2m9qa4b/go",
        golden!("req_go.json"),
        golden!("run_running.json"),
    ),
    (
        "POST",
        "/r7k2m9qa4b/stop",
        golden!("req_stop.json"),
        golden!("run_stopped.json"),
    ),
    (
        "POST",
        "/r7k2m9qa4b/close",
        golden!("req_close.json"),
        golden!("close_data.json"),
    ),
    ("POST", "/r7k2m9qa4b/size", golden!("req_size.json"), "{}"),
    (
        "GET",
        "/r7k2m9qa4b/text",
        golden!("req_text.json"),
        golden!("text_data.json"),
    ),
];

fn op_of(req: &str) -> String {
    let v: Value = serde_json::from_str(req).unwrap();
    v["op"].as_str().unwrap().to_string()
}

fn body_of(method: &str, req: &str) -> String {
    if method == "GET" {
        return String::new();
    }
    let mut v: Value = serde_json::from_str(req).unwrap();
    for key in ["op", "id", "run"] {
        v.as_object_mut().unwrap().remove(key);
    }
    v.to_string()
}

/// Answers each op with its line. After a `run_stream` it sends one text and one
/// binary frame and notes what the page says.
struct Fake {
    lines: Arc<Mutex<Vec<String>>>,
    replies: Arc<Mutex<HashMap<String, String>>>,
    said: Arc<Mutex<Vec<u8>>>,
    socket: std::path::PathBuf,
}

/// An envelope as the tap writes it to a viewer: length, kind, viewer id, body.
fn envelope(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut out = (4 + body.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(&[kind, 2, b'v', b'1']);
    out.extend_from_slice(body);
    out
}

impl Fake {
    fn spawn(dir: &std::path::Path) -> Self {
        let socket = dir.join("runner.sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let ok = |data: &str| format!("{{\"status\":\"ok\",\"data\":{data}}}");
        let mut replies: HashMap<String, String> = ROUTES
            .iter()
            .map(|(_, _, req, data)| (op_of(req), ok(data)))
            .collect();
        replies.insert("exists".to_string(), ok(r#"{"exists":true}"#));
        replies.insert("run_stream".to_string(), ok(r#"{"viewer":"v1"}"#));
        let fake = Self {
            lines: Arc::default(),
            replies: Arc::new(Mutex::new(replies)),
            said: Arc::default(),
            socket,
        };
        let (lines, replies, said) = (fake.lines.clone(), fake.replies.clone(), fake.said.clone());
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (lines, replies, said) = (lines.clone(), replies.clone(), said.clone());
                tokio::spawn(async move {
                    let mut stream = tokio::io::BufReader::new(stream);
                    let mut line = String::new();
                    if stream.read_line(&mut line).await.is_err() {
                        return;
                    }
                    let line = line.trim().to_string();
                    let op = op_of(&line);
                    lines.lock().unwrap().push(line);
                    let reply = replies.lock().unwrap()[&op].clone();
                    stream.write_all(reply.as_bytes()).await.unwrap();
                    stream.write_all(b"\n").await.unwrap();
                    if op != "run_stream" || !reply.contains("\"ok\"") {
                        return;
                    }
                    let mut out = envelope(0, HELLO.as_bytes());
                    out.extend(envelope(1, b"\0\0\0\0\0\0\0\x02hi"));
                    stream.write_all(&out).await.unwrap();
                    let mut chunk = [0u8; 4096];
                    while let Ok(n @ 1..) = stream.read(&mut chunk).await {
                        said.lock().unwrap().extend_from_slice(&chunk[..n]);
                    }
                });
            }
        });
        fake
    }

    fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }

    fn put(&self, op: &str, reply: Value) {
        self.replies
            .lock()
            .unwrap()
            .insert(op.to_string(), reply.to_string());
    }

    fn refuse(&self, op: &str, code: &str, message: &str) {
        self.put(
            op,
            serde_json::json!({"status": "err", "code": code, "message": message}),
        );
    }

    fn answer(&self, op: &str, data: Value) {
        self.put(op, serde_json::json!({"status": "ok", "data": data}));
    }
}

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

async fn boot(terminal: TerminalSection, fake: &Fake) -> (tempfile::TempDir, SocketAddr) {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("seed.md"), "# seed\n\none doc\n").unwrap();
    let daemon_name = format!("test-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let cfg = KbConfig {
        daemon: DaemonSection {
            name: Some(daemon_name.clone()),
        },
        kb: BTreeMap::from([(KbName::new("smoke").unwrap(), kb_section(source))]),
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        terminal: TerminalSection {
            runner_socket: Some(fake.socket.clone()),
            ..terminal
        },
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

fn switched_on() -> TerminalSection {
    TerminalSection {
        enabled: Some(true),
        exec: Some(true),
        ..Default::default()
    }
}

fn request(addr: SocketAddr, id: &str, method: &str, path: &str) -> reqwest::RequestBuilder {
    let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
    reqwest::Client::new()
        .request(method, format!("http://{addr}/api/terms/{id}/runs{path}"))
        .header("Content-Type", "application/json")
}

/// As the page asks: its Origin (never on a GET), and the intent.
async fn ask(addr: SocketAddr, id: &str, method: &str, path: &str, body: &str) -> (u16, Value) {
    let mut req = request(addr, id, method, path).header("x-kb-intent", "terminal");
    if method != "GET" {
        req = req.header("Origin", format!("http://{addr}"));
    }
    let resp = req.body(body.to_string()).send().await.unwrap();
    let status = resp.status().as_u16();
    let stored = resp.headers().get("cache-control").cloned();
    assert_eq!(stored.unwrap(), "no-store", "{method} {path} {status}");
    let text = resp.text().await.unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Open a socket below the terminal, or the status it was refused with.
async fn socket(addr: SocketAddr, path: &str, origin: Option<&str>) -> Result<Ws, u16> {
    let mut req = format!("ws://{addr}/api/terms/{TERM_ID}{path}")
        .into_client_request()
        .unwrap();
    if let Some(origin) = origin {
        req.headers_mut().insert("Origin", origin.parse().unwrap());
    }
    match tokio_tungstenite::connect_async(req).await {
        Ok((ws, _)) => Ok(ws),
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => Err(resp.status().as_u16()),
        Err(e) => panic!("no handshake: {e:?}"),
    }
}

async fn ticket(addr: SocketAddr, run: &str) -> String {
    let (status, v) = ask(addr, TERM_ID, "POST", &format!("/{run}/ticket"), "{}").await;
    assert_eq!(status, 200);
    v["ticket"].as_str().unwrap().to_string()
}

async fn next(ws: &mut Ws) -> Message {
    loop {
        match tokio::time::timeout(Duration::from_secs(10), ws.next()).await {
            Ok(Some(Ok(Message::Ping(_)))) => {}
            Ok(Some(Ok(m))) => return m,
            other => panic!("a frame was expected, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn it_is_off_unless_it_is_switched_on_and_the_runner_is_not_asked() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = Fake::spawn(tmp.path());
    let tier_only = TerminalSection {
        exec: None,
        ..switched_on()
    };
    let (_tmp, addr) = boot(tier_only, &fake).await;
    for (method, path, req, _) in ROUTES {
        let (status, v) = ask(addr, TERM_ID, method, path, &body_of(method, req)).await;
        assert_eq!(status, 404, "{path}");
        assert_eq!(v["type"], "urn:kb:errors:terminal-exec-disabled");
    }
    let own = format!("http://{addr}");
    let refused = socket(addr, "/runs/r7k2m9qa4b/ws?ticket=a", Some(&own)).await;
    assert_eq!(refused.err(), Some(404));

    // With the whole tier off nothing says that there is such a thing.
    let hidden = TerminalSection {
        enabled: None,
        ..switched_on()
    };
    let (_tmp2, addr) = boot(hidden, &fake).await;
    for (method, path, req, _) in ROUTES {
        assert_eq!(
            ask(addr, TERM_ID, method, path, &body_of(method, req)).await,
            (404, Value::Null)
        );
    }
    assert_eq!(fake.lines(), Vec::<String>::new());
}

/// Loopback is let in nowhere here, a token caller neither, and none of them
/// makes the daemon dial the runner.
#[tokio::test]
async fn the_gate_is_first_on_every_route() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = Fake::spawn(tmp.path());
    let (_tmp, addr) = boot(switched_on(), &fake).await;
    let own = format!("http://{addr}");
    let ticket_route = ("POST", "/r7k2m9qa4b/ticket", golden!("req_stop.json"), "");
    for (method, path, req, _) in ROUTES.into_iter().chain([ticket_route]) {
        let plain = || request(addr, TERM_ID, method, path).body(body_of(method, req));
        let mut refused = vec![
            ("intent-required", plain().header("Origin", &own)),
            (
                "token-refused",
                plain()
                    .header("Origin", &own)
                    .header("x-kb-intent", "terminal")
                    .bearer_auth(FIXTURE_TOKEN),
            ),
        ];
        // A GET of the page itself carries no Origin.
        if method != "GET" {
            refused.push(("origin-refused", plain().header("x-kb-intent", "terminal")));
        }
        for (why, req) in refused {
            let resp = req.send().await.unwrap();
            assert_eq!(resp.status().as_u16(), 403, "{path} {why}");
            let v: Value = resp.json().await.unwrap();
            assert_eq!(v["type"], format!("urn:kb:errors:terminal-{why}"), "{path}");
        }
    }
    for origin in [None, Some("https://evil.example")] {
        let refused = socket(addr, "/runs/r7k2m9qa4b/ws?ticket=a", origin).await;
        assert_eq!(refused.err(), Some(403));
    }
    assert_eq!(fake.lines(), Vec::<String>::new());
}

#[tokio::test]
async fn a_malformed_request_never_reaches_the_runner_and_is_not_repeated() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = Fake::spawn(tmp.path());
    let (_tmp, addr) = boot(switched_on(), &fake).await;
    let start = |change: &dyn Fn(&mut Value)| {
        let mut v: Value =
            serde_json::from_str(&body_of("POST", golden!("req_start.json"))).unwrap();
        change(&mut v);
        v.to_string()
    };
    for body in [
        start(&|v| v["steps"] = serde_json::json!(["ls canary\nid"])),
        start(&|v| v["steps"] = serde_json::json!(["ls \u{202e}canary"])),
        start(&|v| v["steps"] = serde_json::json!(["canary", ""])),
        start(&|v| v["steps"] = serde_json::json!([])),
        start(&|v| v["shell"] = "canary".into()),
        start(&|v| v["cwd"] = "/canary".into()),
        start(&|v| v["block"] = "canary canary".into()),
        start(&|v| v["cols"] = 2.into()),
        "canary".to_string(),
    ] {
        let (status, v) = ask(addr, TERM_ID, "POST", "", &body).await;
        assert_eq!(status, 400, "{body}");
        assert!(!v.to_string().contains("canary"), "{v}");
    }
    for (path, body) in [
        ("/r7k2m9qa4b/go", r#"{"from":0,"steps":["canary"]}"#),
        ("/r7k2m9qa4b/go", r#"{"from":2}"#),
        ("/r7k2m9qa4b/stop", r#"{"canary":1}"#),
        ("/r7k2m9qa4b/size", r#"{"cols":60,"rows":2}"#),
        ("/CANARY/stop", "{}"),
        ("/r7k2m9qa4b/ticket", r#"["canary"]"#),
    ] {
        let (status, v) = ask(addr, TERM_ID, "POST", path, body).await;
        assert_eq!(status, 400, "{path} {body}");
        assert!(!v.to_string().contains("canary"), "{v}");
    }
    for body in [
        "",
        r#"{"names":[]}"#,
        r#"{"names":["/bin/canary"]}"#,
        r#"{"names":["canary x"]}"#,
        r#"{"names":"canary"}"#,
        r#"{"names":["a"],"canary":1}"#,
    ] {
        let (status, v) = ask(addr, TERM_ID, "POST", "/programs", body).await;
        assert_eq!(status, 400, "{body}");
        assert!(!v.to_string().contains("canary"), "{v}");
    }
    // Words of an answer never stand in an address: a proxy would write them down.
    let get = request(addr, TERM_ID, "GET", "/programs?names=canary");
    assert_eq!(get.send().await.unwrap().status().as_u16(), 405);
    let long = start(&|v| v["steps"] = serde_json::json!(["a".repeat(90 * 1024)]));
    assert_eq!(ask(addr, TERM_ID, "POST", "", &long).await.0, 413);
    assert_eq!(fake.lines(), Vec::<String>::new());
}

#[tokio::test]
async fn an_admitted_request_becomes_the_op_of_the_contract_word_for_word() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = Fake::spawn(tmp.path());
    let (_tmp, addr) = boot(switched_on(), &fake).await;
    for (method, path, req, data) in ROUTES {
        fake.answer(&op_of(req), serde_json::from_str(data).unwrap());
        let (status, v) = ask(addr, TERM_ID, method, path, &body_of(method, req)).await;
        assert_eq!(status, 200, "{path}: {v}");
        assert_eq!(v, serde_json::from_str::<Value>(data).unwrap(), "{path}");
        assert_eq!(fake.lines().last().unwrap(), req, "{path}");
    }
}

#[tokio::test]
async fn a_refusal_has_its_own_type_and_an_unknown_one_says_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = Fake::spawn(tmp.path());
    let (_tmp, addr) = boot(switched_on(), &fake).await;
    let body = body_of("POST", golden!("req_start.json"));
    let known: Vec<Value> = serde_json::from_str(golden!("refusals.json")).unwrap();
    for r in &known {
        let (code, sentence) = (r["code"].as_str().unwrap(), r["sentence"].as_str().unwrap());
        fake.refuse("run_start", code, sentence);
        let (status, v) = ask(addr, TERM_ID, "POST", "", &body).await;
        assert_eq!(status, 409);
        assert_eq!(v["type"], format!("urn:kb:errors:terminal-{code}"));
        assert_eq!(v["detail"], sentence);
    }
    for (code, want) in [
        ("bad-request", 400),
        ("no-session", 404),
        ("not-found", 404),
        ("busy", 409),
        ("tmux-failed", 502),
        ("io", 502),
    ] {
        fake.refuse("run_start", code, "invalid type: string \"canary\"");
        let (status, v) = ask(addr, TERM_ID, "POST", "", &body).await;
        assert_eq!(status, want, "{code}");
        assert!(!v.to_string().contains("canary"), "{v}");
    }
    // A runner from before the runs, asked for each op.
    for (method, path, req, _) in ROUTES {
        let op = op_of(req);
        fake.refuse(
            &op,
            "bad-request",
            &format!("bad request: unknown variant `{op}`, expected one of `list`"),
        );
        let (status, v) = ask(addr, TERM_ID, method, path, &body_of(method, req)).await;
        assert_eq!(status, 409, "{path}");
        assert_eq!(v["type"], "urn:kb:errors:terminal-runner-too-old");
        assert_eq!(
            v["detail"],
            "kb-term on this machine needs an update to run commands here."
        );
    }
}

#[tokio::test]
async fn the_result_for_the_agent_comes_without_its_secrets() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = Fake::spawn(tmp.path());
    let (_tmp, addr) = boot(switched_on(), &fake).await;
    let token = format!("ghp_{}", "a1B2".repeat(9));
    let text = format!("logged in\ntoken {token}\ndone");
    fake.answer("run_text", serde_json::json!({"text": text, "cut": false}));
    let (status, v) = ask(addr, TERM_ID, "GET", "/r7k2m9qa4b/text", "").await;
    assert_eq!(status, 200);
    let text = v["text"].as_str().unwrap();
    assert!(!text.contains(&token), "{text}");
    assert!(
        text.starts_with("logged in\n") && text.ends_with("\ndone"),
        "{text}"
    );
}

#[tokio::test]
async fn the_socket_is_the_one_of_a_terminal_and_its_ticket_opens_nothing_else() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = Fake::spawn(tmp.path());
    let (_tmp, addr) = boot(switched_on(), &fake).await;
    let own = format!("http://{addr}");
    let mine = "r7k2m9qa4b";
    let path = |run: &str, ticket: &str| format!("/runs/{run}/ws?ticket={ticket}");

    // Neither the terminal, nor another run of it.
    for other in ["/ws?ticket=".to_string(), path("r7k2m9qa4c", "")] {
        let t = ticket(addr, mine).await;
        let refused = socket(addr, &format!("{other}{t}"), Some(&own)).await;
        assert_eq!(refused.err(), Some(403), "{other}");
    }
    // And no ticket of the terminal opens a run.
    let of_terminal = reqwest::Client::new()
        .post(format!("http://{addr}/api/terms/{TERM_ID}/ticket"))
        .header("Origin", &own)
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    let v: Value = of_terminal.json().await.unwrap();
    let refused = socket(addr, &path(mine, v["ticket"].as_str().unwrap()), Some(&own)).await;
    assert_eq!(refused.err(), Some(403));
    assert!(!fake.lines().iter().any(|l| l.contains("run_stream")));

    let t = ticket(addr, mine).await;
    let with = format!("{}&history=500&profile=phone", path(mine, &t));
    let mut ws = socket(addr, &with, Some(&own)).await.unwrap();
    assert_eq!(fake.lines().last().unwrap(), golden!("req_stream.json"));
    assert_eq!(next(&mut ws).await, Message::text(HELLO));
    assert_eq!(
        next(&mut ws).await,
        Message::binary(b"\0\0\0\0\0\0\0\x02hi".to_vec())
    );
    let typed = r#"{"t":"input","data":"yes\r"}"#;
    ws.send(Message::text(typed)).await.unwrap();
    let said = fake.said.clone();
    common::poll_until("the runner gets what was typed", || {
        let all = String::from_utf8_lossy(&said.lock().unwrap()).into_owned();
        async move { all.contains(typed).then_some(()) }
    })
    .await;
    // One ticket, one socket.
    assert_eq!(
        socket(addr, &with, Some(&own)).await.err(),
        Some(403),
        "a ticket opens once"
    );

    // A run that is gone, before the upgrade.
    fake.refuse("run_stream", "no-session", "no such run");
    let t = ticket(addr, mine).await;
    assert_eq!(
        socket(addr, &path(mine, &t), Some(&own)).await.err(),
        Some(404)
    );
}

/// `tracing-subscriber` writer that keeps every line the server logs.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Log {
    type Writer = Log;
    fn make_writer(&'a self) -> Log {
        self.clone()
    }
}

impl std::io::Write for Log {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Every file under `dir` that holds `needle`.
fn files_with(dir: &std::path::Path, needle: &str) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            found.extend(files_with(&path, needle));
        } else if meta.is_file() {
            let bytes = std::fs::read(&path).unwrap_or_default();
            if bytes.windows(needle.len()).any(|w| w == needle.as_bytes()) {
                found.push(path);
            }
        }
    }
    found
}

/// The canary: a command, what it wrote and what was typed pass through and leave
/// nothing behind, at the debug level too, and no event says that there was a run.
#[tokio::test]
async fn commands_output_and_typed_text_are_kept_nowhere() {
    const CANARY: &str = "run-canary-7c2e";
    let log = Log::default();
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(log.clone())
        .with_ansi(false)
        .try_init()
        .expect("the subscriber must install in the test process");

    let tmp = tempfile::tempdir().unwrap();
    let fake = Fake::spawn(tmp.path());
    let mut run: Value = serde_json::from_str(golden!("run_failed.json")).unwrap();
    run["steps"][0]["text"] = CANARY.into();
    for op in ["run_start", "run_go", "run_stop"] {
        fake.answer(op, run.clone());
    }
    fake.answer(
        "run_list",
        serde_json::json!({"runs": [run], "elsewhere": []}),
    );
    fake.answer(
        "run_text",
        serde_json::json!({"text": CANARY, "cut": false}),
    );
    let (daemon, addr) = boot(switched_on(), &fake).await;

    let mut events = reqwest::Client::new()
        .get(format!("http://{addr}/api/events"))
        .send()
        .await
        .unwrap();
    let events = tokio::spawn(async move {
        let mut all = String::new();
        let end = tokio::time::Instant::now() + Duration::from_secs(3);
        while let Ok(Ok(Some(b))) = tokio::time::timeout_at(end, events.chunk()).await {
            all.push_str(&String::from_utf8_lossy(&b));
        }
        all
    });

    let mut start: Value =
        serde_json::from_str(&body_of("POST", golden!("req_start.json"))).unwrap();
    start["steps"] = serde_json::json!([CANARY]);
    let go = serde_json::json!({"from": 2, "steps": [CANARY]}).to_string();
    for (method, path, body) in [
        ("POST", "", start.to_string()),
        ("GET", "", String::new()),
        ("POST", "/r7k2m9qa4b/go", go.clone()),
        ("GET", "/r7k2m9qa4b/text", String::new()),
        ("POST", "/r7k2m9qa4b/stop", String::new()),
    ] {
        let (status, v) = ask(addr, TERM_ID, method, path, &body).await;
        assert_eq!(status, 200, "{path}");
        assert!(v.to_string().contains(CANARY), "the page itself gets it");
    }
    // Refused by kb, and by the runner in words that repeat it.
    let odd = format!(r#"{{"from":"{CANARY}","steps":[]}}"#);
    let (status, _) = ask(addr, TERM_ID, "POST", "/r7k2m9qa4b/go", &odd).await;
    assert_eq!(status, 400);
    fake.refuse("run_go", "io", CANARY);
    let (status, _) = ask(addr, TERM_ID, "POST", "/r7k2m9qa4b/go", &go).await;
    assert_eq!(status, 502);
    let own = format!("http://{addr}");
    let t = ticket(addr, "r7k2m9qa4b").await;
    let path = format!("/runs/r7k2m9qa4b/ws?ticket={t}");
    let mut ws = socket(addr, &path, Some(&own)).await.unwrap();
    next(&mut ws).await;
    ws.send(Message::text(format!(
        r#"{{"t":"input","data":"{CANARY}\r"}}"#
    )))
    .await
    .unwrap();
    let said = fake.said.clone();
    common::poll_until("the runner gets what was typed", || {
        let all = String::from_utf8_lossy(&said.lock().unwrap()).into_owned();
        async move { all.contains(CANARY).then_some(()) }
    })
    .await;
    drop(ws);

    let events = events.await.unwrap();
    let logged = String::from_utf8_lossy(&log.0.lock().unwrap()).into_owned();
    assert!(!events.contains(CANARY), "on an event");
    assert!(!events.contains("term."), "a run is no terminal: {events}");
    assert!(!logged.contains(CANARY), "in the log");
    assert_eq!(
        files_with(daemon.path(), CANARY),
        Vec::<std::path::PathBuf>::new()
    );
    let lines = |said: &str| {
        let hit = |l: &&str| l.contains(said) && l.contains(TERM_ID);
        logged.lines().filter(hit).count()
    };
    assert_eq!((lines("run started"), lines("run stopped")), (1, 1));
}
