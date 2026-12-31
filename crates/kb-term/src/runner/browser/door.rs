//! The door: where an agent finds the browser of its terminal.
//!
//! One port of the loopback for the whole runner, and a secret in the path for
//! each terminal, so an agent reaches its own browser and no other. Who has no
//! valid secret, is another user of this machine or is a web page (it always
//! sends an `Origin`) gets an empty 404.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

use super::cdp::{Agent, AgentCall, ToAgent};
use super::chrome::text;
use super::term::Term;
use super::Browsers;

const HEAD_MAX: usize = 8 * 1024;
const HEAD_WAIT: Duration = Duration::from_secs(10);
/// The largest message of an agent: a file it puts into a page.
const MESSAGE_MAX: usize = 256 * 1024 * 1024;
/// How long a browser that has just started may take to let an agent in.
const ENTER_WAIT: Duration = Duration::from_secs(15);
/// The name of the browser in the door: there is one behind each secret.
const BROWSER: &str = "/devtools/browser/kb";

/// Which of its two sockets an agent opened.
enum Way {
    Browser,
    Page(String),
}

/// What it asks for.
enum Ask {
    Version,
    List,
    Socket(Way),
}

struct Head {
    path: String,
    key: Option<String>,
    origin: bool,
    /// What came after it already.
    rest: Vec<u8>,
}

/// Answer agents until the runner ends.
pub(super) async fn serve(hub: std::sync::Weak<Browsers>, listener: TcpListener) {
    loop {
        let accepted = listener.accept().await;
        let Some(hub) = hub.upgrade() else { return };
        match accepted {
            Ok((stream, peer)) => {
                tokio::spawn(handle(hub, stream, peer));
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}

/// Whether the socket at the other end belongs to `uid`. The kernel says so in
/// `/proc/net/tcp`; what it does not say is not believed.
fn same_user(proc: &Path, peer: SocketAddr, uid: u32) -> bool {
    let SocketAddr::V4(peer) = peer else {
        return false;
    };
    let ip = u32::from_ne_bytes(peer.ip().octets());
    let v4 = format!("{ip:08X}:{:04X}", peer.port());
    let v6 = format!("0000000000000000FFFF0000{v4}");
    [("net/tcp", v4), ("net/tcp6", v6)]
        .iter()
        .any(|(file, local)| {
            let table = std::fs::read_to_string(proc.join(file)).unwrap_or_default();
            table.lines().skip(1).any(|line| {
                let mut words = line.split_ascii_whitespace();
                words.nth(1) == Some(local)
                    && words.nth(5).and_then(|u| u.parse().ok()) == Some(uid)
            })
        })
}

async fn read_head(stream: &mut TcpStream) -> Option<Head> {
    let mut held = Vec::new();
    let end = loop {
        if let Some(at) = held.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        if held.len() > HEAD_MAX || stream.read_buf(&mut held).await.ok()? == 0 {
            return None;
        }
    };
    parse_head(std::str::from_utf8(&held[..end]).ok()?, &held[end + 4..])
}

fn parse_head(head: &str, rest: &[u8]) -> Option<Head> {
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (Some("GET"), Some(path)) = (first.next(), first.next()) else {
        return None;
    };
    let mut out = Head {
        path: path.split('?').next()?.to_string(),
        key: None,
        origin: false,
        rest: rest.to_vec(),
    };
    for line in lines {
        let (name, value) = line.split_once(':')?;
        if name.eq_ignore_ascii_case("origin") {
            out.origin = true;
        } else if name.eq_ignore_ascii_case("sec-websocket-key") {
            out.key = Some(value.trim().to_string());
        }
    }
    Some(out)
}

/// The secret and what is asked for. `None` for everything the door has not.
fn parse_path(path: &str, socket: bool) -> Option<(&str, Ask)> {
    let (secret, _) = path.strip_prefix('/')?.split_once('/')?;
    let rest = &path[1 + secret.len()..];
    let ask = match (rest.trim_end_matches('/'), socket) {
        ("/json/version", false) => Ask::Version,
        ("/json" | "/json/list", false) => Ask::List,
        (other, true) => match other.strip_prefix("/devtools/page/") {
            Some(id) if !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric()) => {
                Ask::Socket(Way::Page(id.to_string()))
            }
            None if other.starts_with("/devtools/browser/") => Ask::Socket(Way::Browser),
            _ => return None,
        },
        _ => return None,
    };
    Some((secret, ask))
}

async fn answer(mut stream: TcpStream, status: &str, body: Option<Value>) {
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    let kind = if body.is_empty() {
        ""
    } else {
        "Content-Type: application/json; charset=UTF-8\r\n"
    };
    let head = format!(
        "HTTP/1.1 {status}\r\n{kind}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.shutdown().await;
}

async fn handle(hub: Arc<Browsers>, mut stream: TcpStream, peer: SocketAddr) {
    let head = tokio::time::timeout(HEAD_WAIT, read_head(&mut stream)).await;
    let Ok(Some(head)) = head else { return };
    let asked = parse_path(&head.path, head.key.is_some())
        .filter(|_| !head.origin && same_user(&hub.roots.proc, peer, hub.uid))
        .and_then(|(secret, ask)| Some((hub.by_secret(secret)?, ask)));
    let Some((term, ask)) = asked else {
        return answer(stream, "404 Not Found", None).await;
    };
    let base = format!("ws://127.0.0.1:{}/{}", hub.port(), term.secret);
    match ask {
        // Answered while the person drives, too, and without starting anything:
        // a client shows its agent nothing of an error here, but it does show
        // what the socket says.
        Ask::Version => {
            let product = hub.product().await;
            let agent = format!(
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) \
Headless{product} Safari/537.36"
            );
            let body = json!({
                "Browser": product,
                "Protocol-Version": "1.3",
                "User-Agent": agent,
                "webSocketDebuggerUrl": format!("{base}{BROWSER}"),
            });
            answer(stream, "200 OK", Some(body)).await;
        }
        Ask::List => {
            let pages = match term.held_words() {
                Some(_) => json!([]),
                None => list(&term, &base).await,
            };
            // Asked again: he may have taken over while the browser answered.
            match term.held_words() {
                Some(words) => answer(stream, "423 Locked", Some(json!({ "error": words }))).await,
                None => answer(stream, "200 OK", Some(pages)).await,
            }
        }
        Ask::Socket(way) => {
            let accept = derive_accept_key(head.key.unwrap_or_default().as_bytes());
            let hello = format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
Connection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
            );
            if stream.write_all(hello.as_bytes()).await.is_err() {
                return;
            }
            let _ = stream.set_nodelay(true);
            let config = WebSocketConfig::default()
                .max_message_size(Some(MESSAGE_MAX))
                .max_frame_size(Some(MESSAGE_MAX));
            let socket =
                WebSocketStream::from_partially_read(stream, head.rest, Role::Server, Some(config))
                    .await;
            talk(term, way, socket).await;
        }
    }
}

/// The pages of the browser that is open; none when there is no browser.
async fn list(term: &Term, base: &str) -> Value {
    let mut out = Vec::new();
    if let Some(cdp) = term.running() {
        let all = cdp.call("", "Target.getTargets", json!({})).await;
        let all = all.unwrap_or_default();
        for info in all["targetInfos"].as_array().into_iter().flatten() {
            let Some(id) = text(info, "targetId").filter(|_| info["type"] == "page") else {
                continue;
            };
            out.push(json!({
                "id": id,
                "type": "page",
                "title": info["title"],
                "url": info["url"],
                "webSocketDebuggerUrl": format!("{base}/devtools/page/{id}"),
            }));
        }
    }
    Value::from(out)
}

/// One socket of an agent, to its end. The browser starts with the first call.
async fn talk(term: Arc<Term>, way: Way, socket: WebSocketStream<TcpStream>) {
    let (mut to, mut from) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let agent = Agent::new(tx);
    let writer = async {
        while let Some(next) = rx.recv().await {
            let ToAgent::Text(text) = next else { break };
            let bytes = text.len();
            if to.send(Message::text(text)).await.is_err() {
                return;
            }
            agent.sent(bytes);
        }
        let _ = tokio::time::timeout(Duration::from_secs(1), to.close()).await;
    };
    let reader = async {
        let mut inside = false;
        while let Some(Ok(message)) = from.next().await {
            let raw = match message {
                Message::Text(text) => text.as_bytes().to_vec(),
                Message::Binary(bytes) => bytes.to_vec(),
                Message::Close(_) => return,
                _ => continue,
            };
            // What cannot be read is not answered, and never quoted.
            let Ok(call) = serde_json::from_slice::<AgentCall>(&raw) else {
                return;
            };
            if !inside {
                match enter(&term, &way, &agent).await {
                    Ok(()) => inside = true,
                    Err(words) => {
                        agent.refuse(&call, &words);
                        continue;
                    }
                }
            }
            if call.method == "Browser.close" {
                // It ends its own connection; the browser is the person's, too.
                agent.answer(&call.id, call.session.as_deref(), "result", json!({}));
                agent.close();
                continue;
            }
            if refused(&call.method) {
                agent.refuse(
                    &call,
                    "This browser is shared: that command is not allowed.",
                );
                continue;
            }
            term.pass_on(&agent, call);
        }
    };
    tokio::select! {
        () = writer => {}
        () = reader => {}
    }
    term.leave(&agent);
}

/// Let an agent in: a browser if there is none, and a session of its own.
async fn enter(term: &Term, way: &Way, agent: &Arc<Agent>) -> Result<(), String> {
    let held = || term.held_words().map_or(Ok(()), Err);
    held()?;
    let cdp = term.open().await?;
    held()?;
    let gone = |_| "The browser does not answer. Connect again.".to_string();
    let (made, page) = match way {
        Way::Browser => (
            cdp.call_within(ENTER_WAIT, "", "Target.attachToBrowserTarget", json!({}))
                .await
                .map_err(gone)?,
            None,
        ),
        Way::Page(id) => {
            let how = json!({ "targetId": id, "flatten": true });
            let made = cdp
                .call_within(ENTER_WAIT, "", "Target.attachToTarget", how)
                .await;
            let made = made.map_err(|_| "No page with this id is open.".to_string())?;
            (made, Some(id.clone()))
        }
    };
    let root = text(&made, "sessionId").ok_or("The browser does not answer.")?;
    if term.admit(&cdp, agent, &root, page) {
        Ok(())
    } else {
        held().and(Err("The browser was closed. Connect again.".to_string()))
    }
}

/// Commands no agent gets. What the first ones set up would still be there
/// after the person took over; the others reach past the browser.
fn refused(method: &str) -> bool {
    matches!(
        method,
        "Target.exposeDevToolsProtocol"
            | "Target.sendMessageToTarget"
            | "Target.attachToBrowserTarget"
            | "Target.openDevTools"
            | "Browser.crash"
    ) || ["Tethering.", "Extensions."]
        .iter()
        .any(|domain| method.starts_with(domain))
}

/// The page a call works with, when it is one that does something in it. That
/// page is the one that is shown.
pub(super) fn page_used(agent: &Agent, call: &AgentCall) -> Option<String> {
    match call.method.as_str() {
        "Target.activateTarget" => call
            .params
            .as_ref()
            .and_then(|params| text(params, "targetId")),
        "Page.navigate" | "Page.reload" | "Page.navigateToHistoryEntry" | "Page.bringToFront" => {
            agent.page_of(call.session.as_deref())
        }
        method if method.starts_with("Input.") => agent.page_of(call.session.as_deref()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_door_has_five_places_and_nothing_else() {
        let socket = |path: &str| parse_path(path, true).is_some();
        let plain = |path: &str| parse_path(path, false).is_some();
        for path in [
            "/s/json",
            "/s/json/list",
            "/s/json/version",
            "/s/json/version/",
        ] {
            assert!(plain(path) && !socket(path), "{path}");
        }
        for path in ["/s/devtools/browser/kb", "/s/devtools/page/AB12"] {
            assert!(socket(path) && !plain(path), "{path}");
        }
        for path in [
            "/",
            "/s",
            "/s/",
            "/json/version",
            "/s/json/new",
            "/s/json/close/AB",
            "/s/devtools/page/",
            "/s/devtools/page/a/b",
        ] {
            assert!(!plain(path) && !socket(path), "{path}");
        }
        let (secret, _) = parse_path("/abc/json/version", false).unwrap();
        assert_eq!(secret, "abc");
    }

    #[test]
    fn a_web_page_is_known_by_its_origin() {
        let head = |more: &str| {
            parse_head(
                &format!("GET /s/json?x=1 HTTP/1.1\r\nHost: a{more}"),
                b"rest",
            )
        };
        let plain = head("").unwrap();
        assert!(!plain.origin && plain.key.is_none());
        assert_eq!(
            (plain.path.as_str(), &plain.rest[..]),
            ("/s/json", &b"rest"[..])
        );
        assert!(head("\r\norigin: null").unwrap().origin);
        let key = head("\r\nSEC-WebSocket-Key: abc==").unwrap().key;
        assert_eq!(key.as_deref(), Some("abc=="));
        assert!(parse_head("POST /s/json HTTP/1.1\r\nHost: a", b"").is_none());
    }

    #[test]
    fn only_the_same_user_gets_in_and_an_unknown_one_does_not() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("net")).unwrap();
        let line = |local: &str, uid: u32| {
            format!("   0: {local} 0100007F:1F90 01 00000000:00000000 00:00000000 00000000  {uid} 0 1 1\n")
        };
        let peer: SocketAddr = "127.0.0.1:4660".parse().unwrap();
        let put = |file: &str, text: String| {
            std::fs::write(dir.path().join("net").join(file), format!("  sl\n{text}")).unwrap();
        };
        assert!(!same_user(dir.path(), peer, 1000));
        put("tcp", line("0100007F:1234", 1000));
        assert!(same_user(dir.path(), peer, 1000));
        assert!(!same_user(dir.path(), peer, 1001));
        put("tcp", line("0100007F:1235", 1000));
        assert!(!same_user(dir.path(), peer, 1000));
        put("tcp6", line("0000000000000000FFFF00000100007F:1234", 1000));
        assert!(same_user(dir.path(), peer, 1000));
    }

    #[test]
    fn what_outlives_a_take_is_refused() {
        for method in [
            "Target.exposeDevToolsProtocol",
            "Target.sendMessageToTarget",
            "Tethering.bind",
            "Extensions.loadUnpacked",
        ] {
            assert!(refused(method), "{method}");
        }
        for method in ["Target.attachToTarget", "Page.navigate", "Runtime.evaluate"] {
            assert!(!refused(method), "{method}");
        }
    }
}
