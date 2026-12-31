//! Nothing that passes through the shared browser is kept: with every log line
//! switched on, what was typed, the address and the words of the page are in no
//! line and in no file of the runner. Alone in its program, because the log of a
//! program is one.

#[path = "common/write_script.rs"]
mod write_script;
use write_script::write_script;

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use futures::{SinkExt, StreamExt};
use kb_term::runner::server::{bind_runner_socket, serve};
use kb_term::runner::{Runner, RunnerConfig};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpStream, UnixStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn files(dir: &Path, into: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        match entry.file_type().unwrap() {
            t if t.is_dir() => files(&entry.path(), into),
            t if t.is_file() => into.push(entry.path()),
            _ => {}
        }
    }
}

struct Socket(BufReader<UnixStream>);

impl Socket {
    async fn ask(&mut self, line: Value) -> Value {
        let line = format!("{line}\n");
        self.0.get_mut().write_all(line.as_bytes()).await.unwrap();
        let mut said = String::new();
        self.0.read_line(&mut said).await.unwrap();
        serde_json::from_str(&said).unwrap()
    }
}

/// One call of an agent, and its result.
async fn ask(
    agent: &mut WebSocketStream<TcpStream>,
    method: &str,
    params: Value,
    session: Option<&str>,
) -> Value {
    let mut call = json!({ "id": 1, "method": method, "params": params });
    if let Some(session) = session {
        call["sessionId"] = json!(session);
    }
    agent.send(Message::text(call.to_string())).await.unwrap();
    loop {
        let Some(Ok(Message::Text(text))) = agent.next().await else {
            panic!("the agent was cut off");
        };
        let said: Value = serde_json::from_str(&text).unwrap();
        if said["id"] == 1 {
            assert!(said.get("error").is_none(), "{said}");
            return said["result"].clone();
        }
    }
}

#[tokio::test]
async fn what_passes_through_the_browser_is_in_no_log_and_no_file() {
    let log = Log::default();
    let to = log.clone();
    let filter = kb_term::runner::browser::quiet(tracing_subscriber::EnvFilter::new("trace"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(move || to.clone())
        .init();

    let root = tempfile::tempdir().unwrap();
    // The fake writes down what it is told, so it is not in the runner's folder.
    let run = root.path().join("run");
    let fake = root.path().join("chromium.py");
    write_script(&fake, include_str!("fixtures/fake_chromium.py")).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    for dir in ["runner", "s"] {
        std::fs::create_dir_all(run.join(dir)).unwrap();
    }
    let mut cfg = RunnerConfig::test_config(
        run.clone(),
        "/pinned/tmux".to_string(),
        PathBuf::from("/dev/null"),
    );
    cfg.browser = true;
    cfg.browser_bin = Some(fake);
    let runner = Arc::new(Runner::direct(cfg));
    let sock = run.join("runner/runner.sock");
    let listener = bind_runner_socket(&sock).unwrap();
    let (stop, stopped) = tokio::sync::broadcast::channel(1);
    let served = tokio::spawn(serve(runner.clone(), listener, sock.clone(), stopped));
    let mut socket = Socket(BufReader::new(UnixStream::connect(&sock).await.unwrap()));
    assert_eq!(socket.ask(json!({ "op": "ping" })).await["status"], "ok");
    let door = runner.browsers.register("term0001", root.path()).await;
    let door = door.expect("a door");

    let ws = format!("{}/devtools/browser/kb", door.replace("http", "ws"));
    let host = door.strip_prefix("http://").unwrap().split('/').next();
    let stream = TcpStream::connect(host.unwrap()).await.unwrap();
    let (mut agent, _) = tokio_tungstenite::client_async(ws, stream).await.unwrap();
    let how = json!({ "targetId": "PAGE1", "flatten": true });
    let made = ask(&mut agent, "Target.attachToTarget", how, None).await;
    let own = made["sessionId"].as_str();
    let go = json!({ "url": "https://shop.example/address-canary?q=query-canary" });
    ask(&mut agent, "Page.navigate", go, own).await;
    let run_it = json!({ "expression": "'agent-canary'" });
    ask(&mut agent, "Runtime.evaluate", run_it, own).await;

    // A view, through the socket, with a picture.
    let mut view = Socket(BufReader::new(UnixStream::connect(&sock).await.unwrap()));
    let open = json!({ "op": "browser_view", "id": "term0001", "w": 800, "h": 600 });
    let own = view.ask(open).await["data"]["view"].clone();
    let mut seen = Vec::new();
    while !seen.windows(2).any(|w| w == b"\xff\xd8") {
        let mut chunk = [0u8; 4096];
        let n = view.0.read(&mut chunk).await.unwrap();
        assert!(n > 0, "the view ended");
        seen.extend_from_slice(&chunk[..n]);
    }
    assert!(seen.windows(5).any(|w| w == b"state"));

    let id = "term0001";
    let taken = socket
        .ask(json!({ "op": "browser_take", "id": id, "view": own }))
        .await;
    let hold = taken["data"]["hold"].as_str().expect("a hold").to_string();
    let page = &taken["data"]["status"]["page"];
    assert_eq!(page["address"], "https://shop.example/address-canary");
    let events = json!([{ "kind": "text", "text": "typed-canary" }]);
    let input = json!({ "op": "browser_input", "id": id, "hold": hold, "seq": 1, "page": page["n"], "events": events });
    let done = socket.ask(input).await;
    assert_eq!(done["data"]["done"], 1, "{done}");
    // One that cannot be read, and one for a page that is not there.
    for bad in [
        json!({ "op": "browser_input", "id": id, "hold": hold, "seq": 2, "page": page["n"], "events": [{ "kind": "typed-canary" }] }),
        json!({ "op": "browser_input", "id": id, "hold": hold, "seq": 2, "page": 99, "events": [{ "kind": "text", "text": "typed-canary" }] }),
    ] {
        let said = socket.ask(bad).await;
        assert_eq!(said["status"], "err");
        assert!(!said.to_string().contains("canary"), "{said}");
    }
    let given = socket
        .ask(json!({ "op": "browser_give", "id": id, "hold": hold }))
        .await;
    assert_eq!(given["data"]["emptied"], 1, "{given}");

    let mut all = Vec::new();
    files(&run, &mut all);
    assert!(
        all.iter().any(|f| f.ends_with("Logins")),
        "the walk sees it"
    );
    for file in &all {
        let raw = String::from_utf8_lossy(&std::fs::read(file).unwrap()).into_owned();
        assert!(!raw.contains("canary"), "{}", file.display());
        assert!(!raw.contains(&hold), "{}", file.display());
    }
    drop((view, agent));
    stop.send(()).unwrap();
    served.await.unwrap().unwrap();
    assert_eq!(runner.browsers.state(id), None, "it ends with the runner");

    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("the person took over") && log.contains(id));
    for word in ["canary", "words of the page", "shop.example", &hold] {
        assert!(!log.contains(word), "the log has {word:?}");
    }
    let secret = door.rsplit('/').next().unwrap();
    assert!(!log.contains(secret), "the log has the secret of the door");
}
