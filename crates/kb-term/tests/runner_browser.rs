//! The shared browser of a terminal, against a Chromium that is a script
//! (`fixtures/fake_chromium.py`): it speaks the same pipe and writes down what
//! it was told. A real one is in `term_int_browser_real.rs`.

#[path = "common/write_script.rs"]
mod write_script;
use write_script::write_script;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::{SinkExt, StreamExt};
use kb_term::runner::browser::term::ToView;
use kb_term::runner::browser::{end_lost, Browsers};
use kb_term::runner::{Runner, RunnerConfig};
use kb_term::wire::{
    decode_browser_frame, BrowserEvent, BrowserFieldKind, BrowserGone, BrowserKey, BrowserLogins,
    BrowserRefusal, BrowserServerFrame, BrowserSetup, BrowserState, BrowserStatus, Hidden,
    BROWSER_HELD_WORDS,
};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

const LOGIN: &str = "https://shop.example/login?token=address-canary";

struct Rig {
    root: tempfile::TempDir,
    cfg: RunnerConfig,
}

impl Rig {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        for dir in ["runner", "s", "project", "other"] {
            std::fs::create_dir(root.path().join(dir)).unwrap();
        }
        let fake = root.path().join("chromium.py");
        write_script(&fake, include_str!("fixtures/fake_chromium.py")).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut cfg = RunnerConfig::test_config(
            root.path().to_path_buf(),
            "/pinned/tmux".to_string(),
            PathBuf::from("/dev/null"),
        );
        cfg.browser = true;
        cfg.browser_bin = Some(fake);
        Rig { root, cfg }
    }

    async fn hub(&self, live: &[&str]) -> Arc<Browsers> {
        let hub = Browsers::new(&self.cfg);
        let live: Vec<String> = live.iter().map(ToString::to_string).collect();
        hub.start(&live).await;
        hub
    }

    fn at(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    async fn door(&self, hub: &Arc<Browsers>, id: &str) -> String {
        let door = hub.register(id, &self.at("project")).await;
        door.expect("a door")
    }

    fn mode(&self, words: &str) {
        std::fs::write(self.at("chromium.py.mode"), words).unwrap();
    }

    /// What the browser was told so far.
    fn told(&self) -> Vec<Value> {
        let log = std::fs::read_to_string(self.at("chromium.py.log")).unwrap_or_default();
        log.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn times(&self, method: &str) -> usize {
        self.told().iter().filter(|m| m["method"] == method).count()
    }

    fn passing(&self) -> usize {
        std::fs::read_dir(self.at("browser/passing")).map_or(0, Iterator::count)
    }
}

/// Wait until `yes`, or say what never came.
async fn until(what: &str, mut yes: impl FnMut() -> bool) {
    let from = Instant::now();
    while !yes() {
        assert!(from.elapsed() < Duration::from_secs(20), "never: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn get(url: &str, more: &str) -> (u16, String) {
    let (host, path) = url
        .strip_prefix("http://")
        .and_then(|rest| rest.split_once('/'))
        .unwrap();
    let mut stream = TcpStream::connect(host).await.unwrap();
    let ask = format!("GET /{path} HTTP/1.1\r\nHost: {host}\r\n{more}\r\n");
    stream.write_all(ask.as_bytes()).await.unwrap();
    let mut said = String::new();
    stream.read_to_string(&mut said).await.unwrap();
    let status = said[9..12].parse().unwrap();
    let body = said.split_once("\r\n\r\n").unwrap().1.to_string();
    (status, body)
}

/// An agent that speaks the protocol, as Playwright and omp do.
struct Agent {
    ws: WebSocketStream<TcpStream>,
    next: u64,
}

impl Agent {
    async fn connect(door: &str) -> Self {
        let (status, body) = get(&format!("{door}/json/version"), "").await;
        assert_eq!(status, 200);
        let body: Value = serde_json::from_str(&body).unwrap();
        Self::open(body["webSocketDebuggerUrl"].as_str().unwrap()).await
    }

    async fn open(url: &str) -> Self {
        let host = url.strip_prefix("ws://").unwrap().split('/').next();
        let stream = TcpStream::connect(host.unwrap()).await.unwrap();
        let (ws, _) = tokio_tungstenite::client_async(url, stream).await.unwrap();
        Agent { ws, next: 1 }
    }

    async fn send(&mut self, method: &str, params: Value, session: Option<&str>) -> u64 {
        let id = self.next;
        self.next += 1;
        let mut call = json!({ "id": id, "method": method, "params": params });
        if let Some(session) = session {
            call["sessionId"] = json!(session);
        }
        let _ = self.ws.send(Message::text(call.to_string())).await;
        id
    }

    /// The answer, or the words of the error. `None`: the connection ended.
    async fn call(
        &mut self,
        method: &str,
        params: Value,
        session: Option<&str>,
    ) -> Option<Result<Value, String>> {
        let id = self.send(method, params, session).await;
        loop {
            let next = tokio::time::timeout(Duration::from_secs(20), self.ws.next());
            let Some(Ok(Message::Text(text))) = next.await.expect("an answer") else {
                return None;
            };
            let message: Value = serde_json::from_str(&text).unwrap();
            if message["id"] == id {
                return Some(match message.get("error") {
                    Some(error) => Err(error["message"].as_str().unwrap().to_string()),
                    None => Ok(message["result"].clone()),
                });
            }
        }
    }

    /// A session with a page.
    async fn attach(&mut self, page: &str) -> String {
        let how = json!({ "targetId": page, "flatten": true });
        let made = self.call("Target.attachToTarget", how, None).await;
        let made = made.unwrap().unwrap();
        made["sessionId"].as_str().unwrap().to_string()
    }

    /// Whether the other side ended the connection.
    async fn ended(&mut self) -> bool {
        let end = async {
            while let Some(Ok(message)) = self.ws.next().await {
                if message.is_close() {
                    return;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(10), end)
            .await
            .is_ok()
    }
}

/// An agent on the page with a login.
async fn at_login(rig: &Rig, hub: &Arc<Browsers>, id: &str) -> (String, Agent, String) {
    let door = rig.door(hub, id).await;
    let mut agent = Agent::connect(&door).await;
    let session = agent.attach("PAGE1").await;
    let go = json!({ "url": LOGIN });
    let went = agent.call("Page.navigate", go, Some(&session)).await;
    went.unwrap().unwrap();
    let term = hub.term(id).await.unwrap();
    until("the page is shown", || {
        term.status()
            .page
            .is_some_and(|p| p.address.0.contains("shop"))
    })
    .await;
    (door, agent, session)
}

fn text(words: &str) -> Vec<BrowserEvent> {
    vec![BrowserEvent::Text {
        text: Hidden(words.to_string()),
    }]
}

fn n(status: &BrowserStatus) -> u32 {
    status.page.as_ref().expect("a page").n
}

const VIEW: &str = "view12345";

#[tokio::test]
async fn each_terminal_has_its_own_door_and_the_browser_starts_with_the_first_call() {
    let rig = Rig::new();
    let hub = rig.hub(&[]).await;
    let one = rig.door(&hub, "term0001").await;
    let two = rig.door(&hub, "term0002").await;
    assert_ne!(one, two);

    let (status, body) = get(&format!("{one}/json/version/"), "").await;
    assert_eq!(status, 200);
    assert!(body.contains("Chrome/161.0.1.2"), "{body}");
    assert_eq!(get(&format!("{one}/json/list"), "").await.1, "[]");
    let base = one.rsplit_once('/').unwrap().0;
    let wrong = "0".repeat(32);
    for (url, more) in [
        (format!("{base}/json/version"), ""),
        (format!("{base}/{wrong}/json/version"), ""),
        (format!("{one}/json/new"), ""),
        (
            format!("{one}/json/version"),
            "Origin: http://evil.example\r\n",
        ),
        (format!("{one}/json/version"), "Origin: null\r\n"),
    ] {
        assert_eq!(get(&url, more).await, (404, String::new()), "{url} {more}");
    }
    assert!(rig.told().is_empty(), "nobody called, so none was started");
    assert_eq!(hub.state("term0001"), None);

    let mut agent = Agent::connect(&one).await;
    let page = agent.attach("PAGE1").await;
    let said = agent
        .call(
            "Runtime.evaluate",
            json!({ "expression": "1" }),
            Some(&page),
        )
        .await;
    assert_eq!(said.unwrap().unwrap()["result"]["value"], "answer");
    assert_eq!(hub.state("term0001"), Some(BrowserState::Agent));
    assert_eq!(hub.state("term0002"), None, "the other one has none");
    let list = get(&format!("{one}/json/list"), "").await.1;
    let list: Value = serde_json::from_str(&list).unwrap();
    let url = list[0]["webSocketDebuggerUrl"].as_str().unwrap();
    let mut direct = Agent::open(url).await;
    let said = direct
        .call("Runtime.evaluate", json!({ "expression": "1" }), None)
        .await;
    assert!(said.unwrap().is_ok(), "the socket of a page works too");
}

#[tokio::test]
async fn while_the_person_drives_nothing_of_the_agent_reaches_the_browser() {
    let rig = Rig::new();
    let hub = rig.hub(&[]).await;
    let (door, mut agent, session) = at_login(&rig, &hub, "term0001").await;
    let term = hub.term("term0001").await.unwrap();

    let taken = term.take(VIEW.to_string()).await.unwrap();
    assert!(taken.reloaded);
    assert_eq!(taken.status.state, BrowserState::Person);
    assert!(taken.status.person_since_unix.is_some());
    let page = taken.status.page.unwrap();
    assert_eq!(page.address.0, "https://shop.example/login");
    assert!(page.login);
    let field = taken.status.field.unwrap();
    assert_eq!(field.kind, BrowserFieldKind::Password);

    agent
        .send("Test.agentAfterTake", json!({}), Some(&session))
        .await;
    assert!(agent.ended().await, "its connection is closed");
    // The door answers, so the agent reads the sentence and not a number.
    let mut again = Agent::connect(&door).await;
    for method in ["Browser.getVersion", "Test.agentAfterTake"] {
        let said = again.call(method, json!({}), None).await.unwrap();
        let words = said.unwrap_err();
        assert!(words.starts_with(BROWSER_HELD_WORDS), "{words}");
        assert!(words.ends_with("The page is target PAGE1."), "{words}");
    }
    assert_eq!(get(&format!("{door}/json/list"), "").await.0, 423);

    let typed = term
        .input(taken.hold.clone(), 1, page.n, text("secret words"))
        .await
        .unwrap();
    assert_eq!((typed.seq, typed.done), (1, 1));
    let wrong = term.give(Hidden("not the hold".to_string())).await;
    assert_eq!(wrong.unwrap_err(), BrowserRefusal::NotDriving);
    assert_eq!(term.state(), BrowserState::Person);
    assert_eq!(rig.times("Test.agentAfterTake"), 0);

    let given = term.give(taken.hold.clone()).await.unwrap();
    assert_eq!(given.emptied, 1);
    assert_eq!(given.status.state, BrowserState::Idle);
    until("the history of the page is dropped", || {
        rig.times("Page.resetNavigationHistory") == 1
    })
    .await;
    // The same connection goes on.
    let said = again.call("Test.agentAfterGive", json!({}), None).await;
    assert!(said.unwrap().is_ok());
    assert_eq!(term.state(), BrowserState::Agent);
    assert_eq!(
        term.give(taken.hold).await.unwrap_err(),
        BrowserRefusal::NotDriving
    );
}

#[tokio::test]
async fn a_page_that_could_lose_something_is_not_loaded_anew() {
    let rig = Rig::new();
    let hub = rig.hub(&[]).await;
    let (_, mut agent, session) = at_login(&rig, &hub, "term0001").await;
    let put = json!({ "text": "half an order" });
    let put = agent.call("Input.insertText", put, Some(&session)).await;
    put.unwrap().unwrap();
    let term = hub.term("term0001").await.unwrap();
    let taken = term.take(VIEW.to_string()).await.unwrap();
    assert!(!taken.reloaded, "a field is filled");
    term.give(taken.hold).await.unwrap();
    rig.mode("form");
    let taken = term.take(VIEW.to_string()).await.unwrap();
    assert!(!taken.reloaded, "it came from a form");
    assert_eq!(rig.times("Page.reload"), 0);
}

#[tokio::test]
async fn a_password_that_stays_keeps_the_agent_out() {
    let rig = Rig::new();
    let hub = rig.hub(&[]).await;
    let (door, _agent, _) = at_login(&rig, &hub, "term0001").await;
    let term = hub.term("term0001").await.unwrap();
    let taken = term.take(VIEW.to_string()).await.unwrap();
    let page = n(&taken.status);
    term.input(taken.hold.clone(), 1, page, text("secret words"))
        .await
        .unwrap();
    rig.mode("stubborn");
    let refused = term.give(taken.hold.clone()).await.unwrap_err();
    assert_eq!(refused, BrowserRefusal::NotEmptied);
    assert_eq!(term.state(), BrowserState::Person);
    let mut agent = Agent::connect(&door).await;
    let said = agent.call("Browser.getVersion", json!({}), None).await;
    assert!(said.unwrap().is_err());
    rig.mode("");
    assert_eq!(term.give(taken.hold).await.unwrap().emptied, 1);
}

#[tokio::test]
async fn an_input_is_done_once_and_only_on_the_page_that_was_seen() {
    let rig = Rig::new();
    let hub = rig.hub(&[]).await;
    let (_, _agent, _) = at_login(&rig, &hub, "term0001").await;
    let term = hub.term("term0001").await.unwrap();
    let taken = term.take(VIEW.to_string()).await.unwrap();
    let (hold, first) = (taken.hold, n(&taken.status));
    let input = |seq, page, events| term.input(hold.clone(), seq, page, events);

    input(1, first, text("once")).await.unwrap();
    let again = input(1, first, text("once")).await.unwrap();
    assert_eq!((again.seq, again.done), (1, 1));
    assert_eq!(rig.times("Input.insertText"), 1, "done once");
    // One that is refused has used its number, and is refused again.
    for _ in 0..2 {
        assert_eq!(
            input(3, first, text("late")).await.unwrap_err(),
            BrowserRefusal::OutOfOrder
        );
    }

    // The tap opens a window: what comes after it was meant for this page.
    let tap = |x| BrowserEvent::Tap { x, y: 100 };
    let mut events = vec![tap(65535)];
    events.extend(text("not for the new page"));
    let done = input(4, first, events).await.unwrap();
    let second = n(&done.status);
    assert_eq!(done.done, 1, "the rest is dropped");
    assert!(second > first);
    let address = done.status.page.unwrap().address.0;
    assert_eq!(address, "https://second.example/");
    for seq in [5, 5, 6] {
        assert_eq!(
            input(seq, first, text("old")).await.unwrap_err(),
            BrowserRefusal::PageChanged
        );
    }
    assert_eq!(rig.times("Input.insertText"), 1);
    input(
        7,
        second,
        vec![BrowserEvent::Key {
            key: BrowserKey::Tab,
        }],
    )
    .await
    .unwrap();
    assert_eq!(
        rig.times("Page.bringToFront"),
        2,
        "a page behind is not painted"
    );

    // A later take: the earlier hold is over, and the numbers start again.
    let later = term.take("view99999".to_string()).await.unwrap();
    assert!(
        later.status.person_since_unix > taken.status.person_since_unix,
        "the page of the earlier one sees that it is over"
    );
    assert_eq!(
        input(8, second, text("x")).await.unwrap_err(),
        BrowserRefusal::NotDriving
    );
    term.input(later.hold, 1, second, text("words"))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_window_that_closes_gives_way_to_the_one_that_opened_it() {
    let rig = Rig::new();
    let hub = rig.hub(&[]).await;
    let (_, mut agent, session) = at_login(&rig, &hub, "term0001").await;
    let term = hub.term("term0001").await.unwrap();
    let press = json!({ "type": "mousePressed", "x": 1279, "y": 1 });
    let press = agent.call("Input.dispatchMouseEvent", press, Some(&session));
    press.await.unwrap().unwrap();
    let shows = |words: &'static str| {
        let term = term.clone();
        move || term.status().page.unwrap().address.0.contains(words)
    };
    until("the window", shows("second")).await;
    let all = agent.call("Target.getTargets", json!({}), None).await;
    let all = all.unwrap().unwrap();
    let window = all["targetInfos"][1]["targetId"].clone();
    let close = json!({ "targetId": window });
    agent
        .call("Target.closeTarget", close, None)
        .await
        .unwrap()
        .unwrap();
    until("the first page", shows("shop")).await;
}

#[tokio::test]
async fn the_last_page_that_closes_leaves_an_empty_one_to_the_person() {
    let rig = Rig::new();
    let hub = rig.hub(&[]).await;
    let (door, _agent, _) = at_login(&rig, &hub, "term0001").await;
    let term = hub.term("term0001").await.unwrap();
    let taken = term.take(VIEW.to_string()).await.unwrap();
    let close = vec![BrowserEvent::Tap { x: 100, y: 65535 }];
    let page = n(&taken.status);
    term.input(taken.hold.clone(), 1, page, close)
        .await
        .unwrap();
    until("an empty page", || {
        let page = term.status().page;
        page.is_some_and(|p| p.address.0 == "about:blank")
    })
    .await;
    assert_eq!(term.state(), BrowserState::Person);
    term.give(taken.hold).await.unwrap();
    let mut agent = Agent::connect(&door).await;
    let said = agent.call("Browser.getVersion", json!({}), None).await;
    assert!(said.unwrap().is_ok());
}

#[tokio::test]
async fn a_hold_nobody_looks_at_does_not_look_into_the_page() {
    let rig = Rig::new();
    let hub = rig.hub(&[]).await;
    let (_, _agent, _) = at_login(&rig, &hub, "term0001").await;
    let term = hub.term("term0001").await.unwrap();
    term.take(VIEW.to_string()).await.unwrap();
    let looks = rig.times("Runtime.evaluate");
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(rig.times("Runtime.evaluate"), looks);
    assert_eq!(term.state(), BrowserState::Person);
}

/// A tmux whose terminal lives, has ended its program (`dead`) or is gone.
const TMUX: &str = r#"#!/bin/sh
here="${0%/*}"
if [ -e "$here/gone" ]; then echo 'no server running on /x' >&2; exit 1; fi
for i in 1 2 3 4 5 6 7 8 9 10 11; do echo 'kb-term:end-of-field'; done
if [ -e "$here/dead" ]; then dead='1	0'; else dead='0	'; fi
printf '4242\t%s\t120\t40\t1\thost\t\t\ttitle\n' "$dead"
"#;

#[tokio::test]
async fn a_browser_does_not_outlive_a_terminal_that_ended_by_itself() {
    let mut rig = Rig::new();
    let tmux = rig.at("tmux.sh");
    write_script(&tmux, TMUX).unwrap();
    std::fs::set_permissions(&tmux, std::fs::Permissions::from_mode(0o755)).unwrap();
    rig.cfg.tmux_bin = tmux.to_string_lossy().into_owned();
    std::fs::write(rig.at("s/term0001.sock"), "").unwrap();
    let runner = Runner::direct(rig.cfg.clone());
    let hub = &runner.browsers;
    hub.start(&[]).await;
    let (door, _agent, _) = at_login(&rig, hub, "term0001").await;
    let term = hub.term("term0001").await.unwrap();

    end_lost(&runner).await;
    assert_eq!(term.state(), BrowserState::Agent, "the terminal lives");

    // Its program has ended: not while somebody looks, and then at once, a
    // forgotten hold or not.
    std::fs::write(rig.at("dead"), "").unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    let view = term.view((800, 600), tx).await.unwrap();
    until("the view counts", || hub.in_use("term0001")).await;
    term.take(view.clone()).await.unwrap();
    end_lost(&runner).await;
    assert_eq!(term.state(), BrowserState::Person);
    term.view_left(&view);
    until("nobody looks", || !term.watched()).await;
    end_lost(&runner).await;
    assert_eq!(term.state(), BrowserState::None);
    assert!(hub.knows("term0001"), "the door stays with the terminal");

    std::fs::remove_file(rig.at("dead")).unwrap();
    let mut agent = Agent::connect(&door).await;
    agent.attach("PAGE1").await;
    std::fs::write(rig.at("gone"), "").unwrap();
    end_lost(&runner).await;
    assert!(agent.ended().await);
    assert!(!hub.knows("term0001"));
    assert_eq!(rig.passing(), 0);
}

/// The next thing a view gets.
async fn next(view: &mut mpsc::UnboundedReceiver<ToView>) -> ToView {
    tokio::time::timeout(Duration::from_secs(10), view.recv())
        .await
        .expect("something comes")
        .expect("the view is open")
}

/// Number and size of the next picture.
async fn picture(view: &mut mpsc::UnboundedReceiver<ToView>) -> (u32, usize) {
    loop {
        if let ToView::Picture(raw) = next(view).await {
            let (head, jpeg) = decode_browser_frame(&raw).unwrap();
            assert_eq!((head.css_w, head.css_h), (1280, 720));
            return (head.frame, jpeg.len());
        }
    }
}

#[tokio::test]
async fn pictures_are_made_only_for_a_view_and_at_its_pace() {
    let rig = Rig::new();
    rig.mode("moving");
    let hub = rig.hub(&[]).await;
    let (_, _agent, _) = at_login(&rig, &hub, "term0001").await;
    let term = hub.term("term0001").await.unwrap();
    assert_eq!(rig.times("Page.startScreencast"), 0, "nobody looks");

    let (tx, mut view) = mpsc::unbounded_channel();
    let id = term.view((800, 600), tx).await.unwrap();
    let ToView::State(BrowserServerFrame::State {
        view: own, here, ..
    }) = next(&mut view).await
    else {
        panic!("the state comes first");
    };
    assert_eq!((own, here), (id.clone(), false));
    assert_eq!(picture(&mut view).await.0, 1);
    // Not confirmed: no other one, and none is asked for.
    tokio::time::sleep(Duration::from_millis(600)).await;
    while let Ok(more) = view.try_recv() {
        assert!(matches!(more, ToView::State(_)), "a picture too many");
    }
    assert_eq!(rig.times("Page.screencastFrameAck"), 0);
    let from = Instant::now();
    for frame in 1..=6 {
        term.view_got(&id, frame);
        assert_eq!(picture(&mut view).await.0, frame + 1);
    }
    assert!(
        from.elapsed() > Duration::from_millis(800),
        "at most 6 a second"
    );

    let taken = term.take(id.clone()).await.unwrap();
    let mut mine = false;
    while let Ok(ToView::State(BrowserServerFrame::State { here, .. })) = view.try_recv() {
        mine = here;
    }
    assert!(mine, "the view knows that it drives");
    term.give(taken.hold).await.unwrap();

    let mut others = Vec::new();
    for _ in 0..2 {
        let (tx, rx) = mpsc::unbounded_channel();
        others.push((term.view((800, 600), tx).await.unwrap(), rx));
    }
    let (tx, _rx) = mpsc::unbounded_channel();
    let full = term.view((800, 600), tx).await.unwrap_err();
    assert_eq!(full, BrowserRefusal::TooManyViews);
    let ended = rig.times("Target.detachFromTarget");
    for (id, _) in &others {
        term.view_left(id);
    }
    term.view_left(&id);
    until("the session with the pictures ends", || {
        rig.times("Target.detachFromTarget") > ended
    })
    .await;
}

#[tokio::test]
async fn a_picture_that_is_too_large_is_made_again_with_less_quality() {
    let rig = Rig::new();
    rig.mode("large");
    let hub = rig.hub(&[]).await;
    let (_, _agent, _) = at_login(&rig, &hub, "term0001").await;
    let term = hub.term("term0001").await.unwrap();
    let (tx, mut view) = mpsc::unbounded_channel();
    term.view((800, 600), tx).await.unwrap();
    assert!(picture(&mut view).await.1 < 1000);
    let asked: Vec<Value> = rig
        .told()
        .into_iter()
        .filter(|m| m["method"] == "Page.startScreencast")
        .map(|m| m["params"]["quality"].clone())
        .collect();
    assert_eq!(asked, [70, 50, 30]);
}

#[tokio::test]
async fn logins_go_with_the_browser_unless_the_person_keeps_them() {
    let rig = Rig::new();
    let hub = rig.hub(&[]).await;
    let (_, _one, _) = at_login(&rig, &hub, "term0001").await;
    let first = hub.term("term0001").await.unwrap();
    assert_eq!(first.status().logins, BrowserLogins::Temporary);
    assert_eq!(rig.passing(), 1);
    hub.end("term0001").await;
    assert_eq!(rig.passing(), 0, "deleted");

    // "Remember" can come after the login.
    let (_, _one, _) = at_login(&rig, &hub, "term0001").await;
    let first = hub.term("term0001").await.unwrap();
    let kept = first.keep(true).await.unwrap();
    assert_eq!(kept.logins, BrowserLogins::Kept);
    let (_, _two, _) = at_login(&rig, &hub, "term0002").await;
    let second = hub.term("term0002").await.unwrap();
    assert_eq!(second.status().logins, BrowserLogins::Elsewhere);
    assert_eq!(second.keep(true).await.unwrap_err(), BrowserRefusal::InUse);
    assert_eq!(second.forget().await.unwrap_err(), BrowserRefusal::InUse);
    hub.end("term0001").await;
    hub.end("term0002").await;
    let kept: Vec<_> = std::fs::read_dir(rig.at("browser/kept"))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!((kept.len(), rig.passing()), (1, 0));
    let logins = kept[0].path().join("Logins");
    assert_eq!(std::fs::read_to_string(&logins).unwrap(), "one login\n");
    let mode = std::fs::metadata(kept[0].path()).unwrap().permissions();
    assert_eq!(mode.mode() & 0o777, 0o700);

    // The next one starts with them, and forgetting deletes them.
    let (_, mut third, _) = at_login(&rig, &hub, "term0003").await;
    let again = std::fs::read_to_string(&logins).unwrap();
    assert_eq!(again, "one login\none login\n");
    let term = hub.term("term0003").await.unwrap();
    let after = term.forget().await.unwrap();
    assert_eq!(after.state, BrowserState::None);
    assert!(!after.kept && !logins.exists());
    assert!(third.ended().await);
}

#[tokio::test]
async fn a_browser_ends_with_its_terminal_and_one_that_crashed_comes_back() {
    let mut rig = Rig::new();
    rig.cfg.browser_max = 1;
    let hub = rig.hub(&[]).await;
    let (door, mut agent, _) = at_login(&rig, &hub, "term0001").await;
    let term = hub.term("term0001").await.unwrap();

    let other = rig.door(&hub, "term0002").await;
    let mut second = Agent::connect(&other).await;
    let said = second.call("Browser.getVersion", json!({}), None).await;
    let words = said.unwrap().unwrap_err();
    assert!(words.contains("Too many browsers"), "{words}");

    agent.send("Test.crash", json!({}), None).await;
    assert!(agent.ended().await);
    until("it is gone", || term.state() == BrowserState::Gone).await;
    assert_eq!(term.status().gone, Some(BrowserGone::Crashed));
    assert_eq!(term.status().page, None);
    assert_eq!(rig.passing(), 0);
    let taken = term.take(VIEW.to_string()).await;
    assert_eq!(taken.unwrap_err(), BrowserRefusal::NotOpen);
    let mut agent = Agent::connect(&door).await;
    agent.attach("PAGE1").await;
    assert_eq!(term.status().gone, None);

    hub.end("term0001").await;
    assert!(agent.ended().await);
    assert_eq!(get(&format!("{door}/json/version"), "").await.0, 404);
    assert_eq!(
        hub.term("term0001").await.err(),
        Some(BrowserRefusal::OldTerminal)
    );
    let said = second.call("Browser.getVersion", json!({}), None).await;
    assert!(said.unwrap().is_ok(), "there is room again");
}

#[tokio::test]
async fn a_browser_without_a_sandbox_is_not_started_and_the_agent_reads_why() {
    let rig = Rig::new();
    rig.mode("nosandbox");
    let hub = rig.hub(&[]).await;
    let door = rig.door(&hub, "term0001").await;
    let mut agent = Agent::connect(&door).await;
    let said = agent.call("Browser.getVersion", json!({}), None).await;
    let words = said.unwrap().unwrap_err();
    assert!(words.contains("cannot protect itself"), "{words}");
    let status = hub.status("term0001").await;
    assert_eq!(status.setup, BrowserSetup::NoSandbox);
    assert_eq!(status.gone, Some(BrowserGone::NotStarted));
    let later = hub.register("term0002", Path::new("/")).await;
    assert_eq!(later, None, "the next agent keeps a browser of its own");
}

#[tokio::test]
async fn a_host_without_a_browser_and_one_that_is_off_give_no_door() {
    let mut rig = Rig::new();
    rig.cfg.browser_bin = Some(rig.at("absent"));
    let hub = rig.hub(&[]).await;
    assert_eq!(hub.register("term0001", Path::new("/")).await, None);
    let status = hub.status("term0001").await;
    assert_eq!(status.setup, BrowserSetup::NoBrowser);
    assert_eq!(status.program, None);
    rig.cfg.browser = false;
    let hub = rig.hub(&[]).await;
    assert_eq!(hub.register("term0001", Path::new("/")).await, None);
    assert_eq!(hub.status("term0001").await.setup, BrowserSetup::Off);
}

#[tokio::test]
async fn a_new_runner_opens_the_same_door_for_the_terminals_that_live() {
    let rig = Rig::new();
    let (one, two) = {
        // Another runtime, so that nothing of the first runner is left.
        let (cfg, project) = (rig.cfg.clone(), rig.at("project"));
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            runtime.block_on(async {
                let hub = Browsers::new(&cfg);
                hub.start(&[]).await;
                let one = hub.register("term0001", &project).await.unwrap();
                let two = hub.register("term0002", &project).await.unwrap();
                hub.close_all().await;
                (one, two)
            })
        })
        .join()
        .unwrap()
    };
    let file = std::fs::metadata(rig.at("runner/browser.json")).unwrap();
    assert_eq!(file.permissions().mode() & 0o777, 0o600);
    let hub = rig.hub(&["term0001"]).await;
    let mut agent = Agent::connect(&one).await;
    agent.attach("PAGE1").await;
    assert_eq!(get(&format!("{two}/json/version"), "").await.0, 404);
    let ended = hub.status("term0002").await.setup;
    assert_eq!(ended, BrowserSetup::OldTerminal);
}

#[tokio::test]
async fn an_agent_gets_no_command_that_would_outlive_a_take() {
    let rig = Rig::new();
    let hub = rig.hub(&[]).await;
    let door = rig.door(&hub, "term0001").await;
    let mut one = Agent::connect(&door).await;
    let own = one.attach("PAGE1").await;
    for method in [
        "Target.exposeDevToolsProtocol",
        "Target.sendMessageToTarget",
        "Target.attachToBrowserTarget",
        "Tethering.bind",
    ] {
        let before = rig.times(method);
        let said = one.call(method, json!({}), None).await.unwrap();
        assert!(said.unwrap_err().contains("not allowed"), "{method}");
        assert_eq!(rig.times(method), before, "{method}");
    }
    // Another agent of the same terminal does not reach into its sessions.
    let mut two = Agent::connect(&door).await;
    let said = two.call("Test.foreign", json!({}), Some(&own)).await;
    assert!(said.unwrap().is_err());
    assert_eq!(rig.times("Test.foreign"), 0);
    // It cannot close what the person may be looking at, only its own end.
    let said = one.call("Browser.close", json!({}), None).await;
    assert_eq!(said, Some(Ok(json!({}))));
    assert!(one.ended().await);
    assert_eq!(rig.times("Browser.close"), 0);
    let said = two.call("Browser.getVersion", json!({}), None).await;
    assert!(said.unwrap().is_ok());
}
