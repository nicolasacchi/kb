//! The shared browser with a real Chromium, on pages of this test: the person
//! takes over, logs in and gives back, and the agent goes on without the
//! password.
//!
//! No Chromium on the host means SKIP, unless `KB_REQUIRE_BROWSER=1` (the lane
//! term-int), which makes that a failure.

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::{SinkExt, StreamExt};
use kb_term::runner::browser::term::{Term, ToView};
use kb_term::runner::browser::Browsers;
use kb_term::runner::RunnerConfig;
use kb_term::wire::{
    decode_browser_frame, BrowserEvent, BrowserFieldKind, BrowserKey, BrowserSetup, BrowserState,
    Hidden, BROWSER_HELD_WORDS,
};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

/// A login with a button that shows the password, a list, and a frame of
/// another site with a password of its own.
const PAGE: &str = r#"<!doctype html><title>Shop</title>
<style>body > * { position: absolute; margin: 0 } input, button, select, iframe { height: 40px; width: 300px; left: 100px }</style>
<input id="who" style="top: 100px">
<input id="pw" type="password" style="top: 200px">
<button style="top: 300px" onclick="pw.type = 'text'">Show</button>
<select id="where" style="top: 400px"><option>Here<option>There</select>
<iframe style="top: 500px; height: 100px" src="http://localhost:PORT/frame"></iframe>"#;
const FRAME: &str = r#"<!doctype html><style>* { margin: 0 } input, button { height: 40px; width: 280px }</style>
<input id="pw" type="password"><br><button onclick="pw.type = 'text'">Show</button>"#;

/// Serve the two pages; answers the port.
async fn pages() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut head = [0u8; 4096];
                let n = stream.read(&mut head).await.unwrap_or(0);
                let frame = head[..n].starts_with(b"GET /frame");
                let body = if frame { FRAME } else { PAGE }.replace("PORT", &port.to_string());
                let said = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(said.as_bytes()).await;
            });
        }
    });
    port
}

struct Agent {
    ws: WebSocketStream<TcpStream>,
    next: u64,
}

impl Agent {
    async fn connect(door: &str) -> Self {
        let host = door.strip_prefix("http://").unwrap().split('/').next();
        let stream = TcpStream::connect(host.unwrap()).await.unwrap();
        let url = format!("{}/devtools/browser/kb", door.replace("http", "ws"));
        let (ws, _) = tokio_tungstenite::client_async(url, stream).await.unwrap();
        Agent { ws, next: 1 }
    }

    async fn call(&mut self, method: &str, params: Value, session: Option<&str>) -> Value {
        let id = self.next;
        self.next += 1;
        let mut call = json!({ "id": id, "method": method, "params": params });
        if let Some(session) = session {
            call["sessionId"] = json!(session);
        }
        self.ws.send(Message::text(call.to_string())).await.unwrap();
        loop {
            let next = tokio::time::timeout(Duration::from_secs(60), self.ws.next());
            let Some(Ok(message)) = next.await.expect("an answer") else {
                panic!("{method}: the connection ended");
            };
            let Ok(text) = message.into_text() else {
                continue;
            };
            let said: Value = serde_json::from_str(&text).unwrap_or_default();
            if said["id"] == id {
                if let Some(error) = said.get("error") {
                    println!("{method}: {error}");
                }
                return said;
            }
        }
    }

    /// A session with the page that is open.
    async fn page(&mut self) -> (String, String) {
        let all = self.call("Target.getTargets", json!({}), None).await;
        let all = all["result"]["targetInfos"].as_array().unwrap().clone();
        let page = all.iter().find(|t| t["type"] == "page").expect("a page");
        let page = page["targetId"].as_str().unwrap().to_string();
        let how = json!({ "targetId": page, "flatten": true });
        let made = self.call("Target.attachToTarget", how, None).await;
        let session = made["result"]["sessionId"].as_str().unwrap().to_string();
        (page, session)
    }

    async fn run(&mut self, session: &str, script: &str) -> Value {
        let how = json!({ "expression": script, "returnByValue": true });
        let said = self.call("Runtime.evaluate", how, Some(session)).await;
        said["result"]["result"]["value"].clone()
    }
}

async fn until(what: &str, mut yes: impl FnMut() -> bool) {
    let from = Instant::now();
    while !yes() {
        assert!(from.elapsed() < Duration::from_secs(30), "never: {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The person: taps in CSS pixels of a page of 1280 by 720.
struct Person {
    term: Arc<Term>,
    hold: Hidden,
    page: u32,
    seq: u64,
}

impl Person {
    async fn does(&mut self, event: BrowserEvent) -> BrowserFieldKind {
        self.seq += 1;
        let (hold, events) = (self.hold.clone(), vec![event]);
        let done = self.term.input(hold, self.seq, self.page, events).await;
        done.unwrap().status.field.expect("told while driving").kind
    }

    async fn taps(&mut self, x: u32, y: u32) -> BrowserFieldKind {
        let part = |n: u32, of: u32| u16::try_from(n * 65535 / of).unwrap();
        let (x, y) = (part(x, 1280), part(y, 720));
        self.does(BrowserEvent::Tap { x, y }).await
    }

    async fn types(&mut self, words: &str) -> BrowserFieldKind {
        let text = Hidden(words.to_string());
        self.does(BrowserEvent::Text { text }).await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_logs_in_and_the_agent_never_gets_the_password() {
    // Why a browser did not start is in the log.
    let _ = tracing_subscriber::fmt().with_test_writer().try_init();
    let needed = std::env::var("KB_REQUIRE_BROWSER").as_deref() == Ok("1");
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("runner")).unwrap();
    let mut cfg = RunnerConfig::test_config(
        root.path().to_path_buf(),
        "/pinned/tmux".to_string(),
        "/dev/null".into(),
    );
    cfg.browser = true;
    cfg.browser_bin = std::env::var_os("KB_TERM_BROWSER_BIN").map(Into::into);
    let hub = Browsers::new(&cfg);
    hub.start(&[]).await;
    let Some(door) = hub.register("term0001", root.path()).await else {
        let setup = hub.status("term0001").await.setup;
        assert!(!needed, "KB_REQUIRE_BROWSER=1 but no browser: {setup:?}");
        println!("SKIP: no Chromium that can run here ({setup:?})");
        return;
    };
    let url = format!("http://127.0.0.1:{}/", pages().await);

    let mut agent = Agent::connect(&door).await;
    // The first call starts it, and only then a host can say no.
    agent.call("Browser.getVersion", json!({}), None).await;
    let setup = hub.status("term0001").await.setup;
    if !needed && setup == BrowserSetup::NoSandbox {
        println!("SKIP: this host gives the Chromium it has no sandbox");
        return;
    }
    let (target, session) = agent.page().await;
    let went = agent.call("Page.navigate", json!({ "url": url }), Some(&session));
    assert!(went.await.get("error").is_none());
    let term = hub.term("term0001").await.unwrap();
    assert_eq!(hub.status("term0001").await.setup, BrowserSetup::Ready);
    until("the page is known", || {
        term.status().page.is_some_and(|p| p.address.0 == url)
    })
    .await;
    let from = Instant::now();
    while agent.run(&session, "document.readyState").await != "complete" {
        assert!(from.elapsed() < Duration::from_secs(30), "it never loads");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // The agent leaves something behind that writes down each key.
    let spy =
        "window.heard = []; addEventListener('input', (e) => heard.push(e.target.value), true); 1";
    assert_eq!(agent.run(&session, spy).await, 1);

    let (tx, mut pictures) = mpsc::unbounded_channel();
    let view = term.view((1280, 720), tx).await.unwrap();
    let from = Instant::now();
    loop {
        assert!(from.elapsed() < Duration::from_secs(30), "no picture");
        let next = tokio::time::timeout(Duration::from_secs(30), pictures.recv());
        if let Some(ToView::Picture(raw)) = next.await.expect("a picture") {
            let (head, jpeg) = decode_browser_frame(&raw).unwrap();
            assert_eq!((head.css_w, head.css_h), (1280, 720));
            assert!(jpeg.starts_with(b"\xff\xd8\xff"), "a JPEG");
            break;
        }
    }

    let taken = term.take(view.clone()).await.unwrap();
    assert!(taken.reloaded, "nothing was filled in");
    let page = taken.status.page.unwrap();
    assert!(page.login);
    let mut person = Person {
        term: term.clone(),
        hold: taken.hold,
        page: page.n,
        seq: 0,
    };
    assert_eq!(person.taps(150, 120).await, BrowserFieldKind::Text);
    person.types("me").await;
    let key = BrowserKey::Tab;
    let next = person.does(BrowserEvent::Key { key }).await;
    assert_eq!(next, BrowserFieldKind::Password);
    person.types("synthetic-password").await;
    // It stays a password after the page shows it.
    person.taps(150, 320).await;
    assert_eq!(person.taps(150, 220).await, BrowserFieldKind::Password);
    // One letter at a time, in the frame of the other site.
    assert_eq!(person.taps(150, 520).await, BrowserFieldKind::Password);
    for letter in ["x", "y", "z"] {
        person.types(letter).await;
    }
    // Shown there as well, it is still known as one.
    person.taps(150, 565).await;
    assert_eq!(person.taps(150, 420).await, BrowserFieldKind::Choice);
    person.does(BrowserEvent::Choose { index: 1 }).await;

    let mut early = Agent::connect(&door).await;
    let said = early.call("Browser.getVersion", json!({}), None).await;
    let words = said["error"]["message"].as_str().unwrap();
    assert!(words.starts_with(BROWSER_HELD_WORDS) && words.contains(&target));

    let given = term.give(person.hold.clone()).await.unwrap();
    assert_eq!(given.emptied, 2, "in the page and in the frame");
    assert_eq!(given.status.state, BrowserState::Idle);

    let (again, session) = early.page().await;
    assert_eq!(again, target, "the same page");
    let left = "[who.value, pw.value, where.selectedIndex, typeof window.heard]";
    let left = early.run(&session, left).await;
    assert_eq!(left, json!(["me", "", 1, "undefined"]));

    let after = term.forget().await.unwrap();
    assert_eq!(after.state, BrowserState::None);
    let passing = root.path().join("browser/passing");
    assert_eq!(std::fs::read_dir(passing).unwrap().count(), 0);
}
