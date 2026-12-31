//! The shared browser of a terminal (BROWSER) over the REAL router with a FAKE
//! runner: who may ask, what reaches the runner, what comes back, the socket of
//! the pictures, and that nothing of it is kept.
//!
//! The answers of the fake are the golden files of `kb-term`. Every address, text
//! and password here is made up.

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
const ENV_TEXT: u8 = 0;
const ENV_BINARY: u8 = 1;

macro_rules! golden {
    ($name:literal) => {
        include_str!(concat!("../../kb-term/tests/golden-browser/", $name))
    };
}

/// Every route but the socket: its method, its path below `/browser`, a body it
/// takes, and the op it becomes (`exists` for the ticket).
const ROUTES: [(&str, &str, &str, &str); 7] = [
    ("GET", "", "", "browser_status"),
    ("POST", "/take", r#"{"view":"v7k2m9qa"}"#, "browser_take"),
    ("POST", "/give", r#"{"hold":"5f0c2a9b"}"#, "browser_give"),
    (
        "POST",
        "/input",
        r#"{"hold":"5f0c2a9b","seq":1,"page":1,"events":[{"kind":"key","key":"tab"}]}"#,
        "browser_input",
    ),
    ("POST", "/keep", r#"{"keep":true}"#, "browser_keep"),
    ("POST", "/forget", "{}", "browser_forget"),
    ("POST", "/ticket", "{}", "exists"),
];

type Frames = Arc<Mutex<Vec<(u8, Vec<u8>)>>>;

/// Answers each op with its line. After a `browser_view` it sends `script` and
/// notes what the page says.
struct Fake {
    lines: Arc<Mutex<Vec<String>>>,
    replies: Arc<Mutex<HashMap<String, String>>>,
    said: Frames,
    /// Drop it to hang up on the views.
    hang_up: tokio::sync::watch::Sender<bool>,
    socket: std::path::PathBuf,
}

impl Fake {
    fn spawn(dir: &std::path::Path, script: Vec<(u8, Vec<u8>)>) -> Self {
        let socket = dir.join("runner.sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let ok = |data: &str| format!("{{\"status\":\"ok\",\"data\":{data}}}");
        let replies: HashMap<String, String> = [
            ("exists", ok(r#"{"exists":true}"#)),
            ("browser_status", ok(golden!("status_agent.json"))),
            ("browser_take", ok(golden!("take_data.json"))),
            ("browser_give", ok(golden!("give_data.json"))),
            ("browser_input", ok(golden!("input_data.json"))),
            ("browser_keep", ok(golden!("status_person.json"))),
            ("browser_forget", ok(golden!("status_none.json"))),
            ("browser_view", ok(golden!("view_data.json"))),
        ]
        .map(|(op, line)| (op.to_string(), line))
        .into();
        let fake = Self {
            lines: Arc::default(),
            replies: Arc::new(Mutex::new(replies)),
            said: Arc::default(),
            hang_up: tokio::sync::watch::channel(false).0,
            socket,
        };
        let (lines, replies, said) = (fake.lines.clone(), fake.replies.clone(), fake.said.clone());
        let hang_up = fake.hang_up.subscribe();
        let script = Arc::new(script);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (lines, replies, said) = (lines.clone(), replies.clone(), said.clone());
                let (script, mut hang_up) = (script.clone(), hang_up.clone());
                tokio::spawn(async move {
                    let mut stream = tokio::io::BufReader::new(stream);
                    let mut line = String::new();
                    if stream.read_line(&mut line).await.is_err() {
                        return;
                    }
                    let line = line.trim().to_string();
                    let req: Value = serde_json::from_str(&line).unwrap();
                    let op = req["op"].as_str().unwrap().to_string();
                    lines.lock().unwrap().push(line);
                    let reply = replies.lock().unwrap()[&op].clone();
                    stream.write_all(reply.as_bytes()).await.unwrap();
                    stream.write_all(b"\n").await.unwrap();
                    if op != "browser_view" || !reply.contains("\"ok\"") {
                        return;
                    }
                    for (kind, body) in script.iter() {
                        let len = (1 + body.len() as u32).to_be_bytes();
                        stream.write_all(&len).await.unwrap();
                        stream.write_all(&[*kind]).await.unwrap();
                        stream.write_all(body).await.unwrap();
                    }
                    loop {
                        tokio::select! {
                            _ = hang_up.changed() => return,
                            len = stream.read_u32() => {
                                let Ok(len) = len else { return };
                                let mut body = vec![0u8; len as usize];
                                if stream.read_exact(&mut body).await.is_err() {
                                    return;
                                }
                                let kind = body.remove(0);
                                said.lock().unwrap().push((kind, body));
                            }
                        }
                    }
                });
            }
        });
        fake
    }

    fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }

    fn refuse(&self, op: &str, code: &str, message: &str) {
        let line = serde_json::json!({"status": "err", "code": code, "message": message});
        self.replies
            .lock()
            .unwrap()
            .insert(op.to_string(), line.to_string());
    }

    fn answer(&self, op: &str, data: Value) {
        let line = serde_json::json!({"status": "ok", "data": data});
        self.replies
            .lock()
            .unwrap()
            .insert(op.to_string(), line.to_string());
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
        browser: Some(true),
        ..Default::default()
    }
}

fn url(addr: SocketAddr, id: &str, path: &str) -> String {
    format!("http://{addr}/api/terms/{id}/browser{path}")
}

fn request(addr: SocketAddr, id: &str, method: &str, path: &str) -> reqwest::RequestBuilder {
    let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
    reqwest::Client::new()
        .request(method, url(addr, id, path))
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

async fn ticket(addr: SocketAddr) -> String {
    let (status, v) = ask(addr, TERM_ID, "POST", "/ticket", "{}").await;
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
    let fake = Fake::spawn(tmp.path(), Vec::new());
    let tier_only = TerminalSection {
        browser: None,
        ..switched_on()
    };
    let (_tmp, addr) = boot(tier_only, &fake).await;
    for (method, path, body, _) in ROUTES {
        let (status, v) = ask(addr, TERM_ID, method, path, body).await;
        assert_eq!(status, 404, "{path}");
        assert_eq!(v["type"], "urn:kb:errors:terminal-browser-disabled");
        assert_eq!(v["detail"], "The browser is switched off in kb.");
    }
    let own = format!("http://{addr}");
    let refused = socket(addr, "/browser/ws?ticket=a&w=800&h=600", Some(&own)).await;
    assert_eq!(refused.err(), Some(404));

    // With the whole tier off nothing says that there is such a thing.
    let hidden = TerminalSection {
        enabled: None,
        ..switched_on()
    };
    let (_tmp2, addr) = boot(hidden, &fake).await;
    for (method, path, body, _) in ROUTES {
        assert_eq!(
            ask(addr, TERM_ID, method, path, body).await,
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
    let fake = Fake::spawn(tmp.path(), Vec::new());
    let (_tmp, addr) = boot(switched_on(), &fake).await;
    let own = format!("http://{addr}");
    for (method, path, body, _) in ROUTES {
        let plain = || request(addr, TERM_ID, method, path).body(body);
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
    let path = "/browser/ws?ticket=a&w=800&h=600";
    for origin in [None, Some("https://evil.example")] {
        assert_eq!(socket(addr, path, origin).await.err(), Some(403));
    }
    assert_eq!(fake.lines(), Vec::<String>::new());
}

#[tokio::test]
async fn a_malformed_request_never_reaches_the_runner_and_is_not_repeated() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = Fake::spawn(tmp.path(), Vec::new());
    let (_tmp, addr) = boot(switched_on(), &fake).await;
    for (path, body) in [
        ("/take", r#"{"view":"Canary-1"}"#),
        ("/take", r#"{"view":"v7k2m9qa","canary":1}"#),
        ("/give", r#"{"hold":"canary canary"}"#),
        ("/keep", r#"{"keep":"canary"}"#),
        ("/forget", r#"{"canary":1}"#),
        ("/ticket", r#"["canary"]"#),
        ("/input", r#"{"hold":"a","seq":1,"page":1,"events":[]}"#),
        (
            "/input",
            r#"{"hold":"a","seq":1,"page":1,"events":[{"kind":"canary","text":"canary"}]}"#,
        ),
        (
            "/input",
            r#"{"hold":"a","seq":1,"page":1,"events":[{"kind":"text","text":["canary"]}]}"#,
        ),
        (
            "/input",
            r#"{"hold":"a","seq":1,"page":1,"events":[{"kind":"wheel","x":1,"y":1,"dx":0,"dy":4001}]}"#,
        ),
    ] {
        let (status, v) = ask(addr, TERM_ID, "POST", path, body).await;
        assert_eq!(status, 400, "{path} {body}");
        assert!(!v.to_string().contains("anary"), "{v}");
    }
    let (status, _) = ask(addr, "BAD_ID", "GET", "", "").await;
    assert_eq!(status, 400);
    let long = format!(r#"{{"view":"{}"}}"#, "a".repeat(2000));
    let (status, _) = ask(addr, TERM_ID, "POST", "/take", &long).await;
    assert_eq!(status, 413);
    assert_eq!(fake.lines(), Vec::<String>::new());
}

#[tokio::test]
async fn an_admitted_request_becomes_the_op_of_the_contract() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = Fake::spawn(tmp.path(), Vec::new());
    let (_tmp, addr) = boot(switched_on(), &fake).await;
    // The body of a route is the op without its name and the terminal.
    let of = |op: &str| {
        let mut v: Value = serde_json::from_str(op).unwrap();
        let map = v.as_object_mut().unwrap();
        map.remove("op");
        map.remove("id");
        v.to_string()
    };
    for (method, path, op, data) in [
        (
            "GET",
            "",
            golden!("req_status.json"),
            golden!("status_agent.json"),
        ),
        (
            "POST",
            "/take",
            golden!("req_take.json"),
            golden!("take_data.json"),
        ),
        (
            "POST",
            "/input",
            golden!("req_input.json"),
            golden!("input_data.json"),
        ),
        (
            "POST",
            "/give",
            golden!("req_give.json"),
            golden!("give_data.json"),
        ),
        (
            "POST",
            "/keep",
            golden!("req_keep.json"),
            golden!("status_person.json"),
        ),
        (
            "POST",
            "/forget",
            golden!("req_forget.json"),
            golden!("status_none.json"),
        ),
    ] {
        let body = if method == "GET" {
            String::new()
        } else {
            of(op)
        };
        let (status, v) = ask(addr, TERM_ID, method, path, &body).await;
        assert_eq!(status, 200, "{path}: {v}");
        assert_eq!(v, serde_json::from_str::<Value>(data).unwrap(), "{path}");
        assert_eq!(fake.lines().last().unwrap(), op, "{path}");
    }
}

#[tokio::test]
async fn a_refusal_has_its_own_type_and_an_unknown_one_says_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = Fake::spawn(tmp.path(), Vec::new());
    let (_tmp, addr) = boot(switched_on(), &fake).await;
    let known: Vec<Value> = serde_json::from_str(golden!("refusals.json")).unwrap();
    for r in &known {
        let (code, sentence) = (r["code"].as_str().unwrap(), r["sentence"].as_str().unwrap());
        fake.refuse("browser_take", code, sentence);
        let (status, v) = ask(addr, TERM_ID, "POST", "/take", ROUTES[1].2).await;
        assert_eq!(
            status,
            if code == "browser-no-answer" {
                503
            } else {
                409
            }
        );
        assert_eq!(v["type"], format!("urn:kb:errors:terminal-{code}"));
        assert_eq!(v["detail"], sentence);
    }
    // A runner from before it, asked for each op.
    for (method, path, body, op) in &ROUTES[..6] {
        fake.refuse(
            op,
            "bad-request",
            &format!("bad request: unknown variant `{op}`, expected one of `list`"),
        );
        let (status, v) = ask(addr, TERM_ID, method, path, body).await;
        assert_eq!(status, 409, "{path}");
        assert_eq!(v["type"], "urn:kb:errors:terminal-runner-too-old");
    }
    for (code, want) in [("bad-request", 400), ("no-session", 404), ("io", 502)] {
        fake.refuse("browser_input", code, "invalid type: string \"canary\"");
        let (status, v) = ask(addr, TERM_ID, "POST", "/input", ROUTES[3].2).await;
        assert_eq!(status, want);
        assert!(!v.to_string().contains("canary"), "{v}");
    }
}

#[tokio::test]
async fn the_view_passes_pictures_on_and_its_ticket_opens_nothing_else() {
    let tmp = tempfile::tempdir().unwrap();
    let picture = hex::decode(golden!("frame.hex").trim()).unwrap();
    let state = golden!("sframe_state.json");
    let script = vec![
        (ENV_TEXT, state.as_bytes().to_vec()),
        (ENV_BINARY, picture.clone()),
    ];
    let fake = Fake::spawn(tmp.path(), script);
    let (_tmp, addr) = boot(switched_on(), &fake).await;
    let own = format!("http://{addr}");
    let views = |fake: &Fake| {
        let is_view = |l: &&String| l.contains("browser_view");
        fake.lines()
            .iter()
            .filter(is_view)
            .cloned()
            .collect::<Vec<_>>()
    };

    // A ticket of the browser opens no terminal, and one of a terminal no browser.
    let t = ticket(addr).await;
    let refused = socket(addr, &format!("/ws?ticket={t}"), Some(&own)).await;
    assert_eq!(refused.err(), Some(403));
    let of_terminal = reqwest::Client::new()
        .post(format!("http://{addr}/api/terms/{TERM_ID}/ticket"))
        .header("Origin", &own)
        .header("x-kb-intent", "terminal")
        .send()
        .await
        .unwrap();
    let v: Value = of_terminal.json().await.unwrap();
    let t = v["ticket"].as_str().unwrap();
    let path = |t: &str, w: u32| format!("/browser/ws?ticket={t}&w={w}&h=1600");
    let refused = socket(addr, &path(t, 1170), Some(&own)).await;
    assert_eq!(refused.err(), Some(403));
    assert_eq!(views(&fake), Vec::<String>::new());

    // A size that is none does not use the ticket up.
    let t = ticket(addr).await;
    assert_eq!(
        socket(addr, &path(&t, 159), Some(&own)).await.err(),
        Some(400)
    );
    let mut ws = socket(addr, &path(&t, 1170), Some(&own)).await.unwrap();
    assert_eq!(views(&fake), vec![golden!("req_view.json").to_string()]);
    assert_eq!(next(&mut ws).await, Message::text(state));
    assert_eq!(next(&mut ws).await, Message::binary(picture));
    assert_eq!(
        socket(addr, &path(&t, 1170), Some(&own)).await.err(),
        Some(403)
    );

    for frame in [golden!("cframe_got.json"), golden!("cframe_size.json")] {
        ws.send(Message::text(frame)).await.unwrap();
        let said = fake.said.clone();
        common::poll_until("the runner gets the frame", || {
            let last = said.lock().unwrap().last().cloned();
            async move { (last == Some((ENV_TEXT, frame.as_bytes().to_vec()))).then_some(()) }
        })
        .await;
    }

    // The runner hangs up because the terminal is gone.
    fake.answer("exists", serde_json::json!({"exists": false}));
    fake.hang_up.send(true).unwrap();
    match next(&mut ws).await {
        Message::Close(Some(frame)) => assert_eq!(u16::from(frame.code), 1000),
        other => panic!("a close was expected, got {other:?}"),
    }
}

#[tokio::test]
async fn the_runners_refusal_of_a_view_comes_before_the_upgrade() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = Fake::spawn(tmp.path(), Vec::new());
    let (_tmp, addr) = boot(switched_on(), &fake).await;
    let own = format!("http://{addr}");
    for (code, status) in [("browser-too-many-views", 409), ("no-session", 404)] {
        fake.refuse("browser_view", code, "no");
        let t = ticket(addr).await;
        let path = format!("/browser/ws?ticket={t}&w=800&h=600");
        assert_eq!(socket(addr, &path, Some(&own)).await.err(), Some(status));
    }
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

/// The canary: a picture, an address, what is typed, the hold and the words of the
/// page pass through and leave nothing behind, at the debug level too.
#[tokio::test]
async fn pictures_addresses_and_typed_text_are_kept_nowhere() {
    const CANARY: &str = "browser-canary-5b1e";
    const LOG_TERM: &str = "logterm02";
    let log = Log::default();
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(log.clone())
        .with_ansi(false)
        .try_init()
        .expect("the subscriber must install in the test process");

    let tmp = tempfile::tempdir().unwrap();
    let mut status: Value = serde_json::from_str(golden!("status_person.json")).unwrap();
    status["page"]["address"] = format!("https://{CANARY}.example/").into();
    status["field"] = serde_json::json!({"kind": "choice", "choices": [CANARY], "chosen": 0});
    let news =
        serde_json::json!({"t": "state", "view": "v7k2m9qa", "here": true, "status": status});
    let mut picture = hex::decode(golden!("frame.hex").trim()).unwrap();
    picture.extend_from_slice(CANARY.as_bytes());
    let script = vec![
        (ENV_TEXT, news.to_string().into_bytes()),
        (ENV_BINARY, picture),
    ];
    let fake = Fake::spawn(tmp.path(), script);
    let hold = "browsercanary5b1ehold";
    fake.answer("browser_status", status.clone());
    fake.answer(
        "browser_take",
        serde_json::json!({"hold": hold, "reloaded": true, "status": status}),
    );
    fake.answer(
        "browser_input",
        serde_json::json!({"seq": 1, "done": 1, "status": status}),
    );
    fake.answer(
        "browser_give",
        serde_json::json!({"emptied": 1, "status": status}),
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

    let own = format!("http://{addr}");
    let t = ticket(addr).await;
    let path = format!("/browser/ws?ticket={t}&w=800&h=600");
    let mut ws = socket(addr, &path, Some(&own)).await.unwrap();
    assert!(next(&mut ws).await.into_text().unwrap().contains(CANARY));
    assert!(next(&mut ws).await.is_binary());
    let typed = serde_json::json!({
        "hold": hold, "seq": 1, "page": 2, "events": [{"kind": "text", "text": CANARY}]
    });
    let give = serde_json::json!({"hold": hold});
    for (method, path, body) in [
        ("GET", "", String::new()),
        ("POST", "/take", ROUTES[1].2.to_string()),
        ("POST", "/input", typed.to_string()),
        ("POST", "/give", give.to_string()),
    ] {
        let (status, v) = ask(addr, LOG_TERM, method, path, &body).await;
        assert_eq!(status, 200, "{path}");
        assert!(v.to_string().contains(CANARY), "the page itself gets it");
    }
    // Refused by kb, and by the runner in words that repeat it.
    let odd = typed
        .to_string()
        .replace("\"seq\":1", "\"seq\":\"browser-canary-5b1e\"");
    assert_eq!(ask(addr, LOG_TERM, "POST", "/input", &odd).await.0, 400);
    fake.refuse("browser_input", "io", CANARY);
    let (status, _) = ask(addr, LOG_TERM, "POST", "/input", &typed.to_string()).await;
    assert_eq!(status, 502);
    drop(ws);

    let events = events.await.unwrap();
    let logged = String::from_utf8_lossy(&log.0.lock().unwrap()).into_owned();
    for needle in [CANARY, hold] {
        assert!(!events.contains(needle), "on an event");
        assert!(!logged.contains(needle), "in the log");
        assert_eq!(
            files_with(daemon.path(), needle),
            Vec::<std::path::PathBuf>::new()
        );
    }
    for said in ["browser taken over", "browser given back"] {
        let lines = logged
            .lines()
            .filter(|l| l.contains(said) && l.contains(LOG_TERM));
        assert_eq!(lines.count(), 1, "{said}");
    }
}
