//! The real-tap WebSocket roundtrip (T12 spec 8): a REAL runner,
//! tmux holder and tap driven by `fake_harness.py`, with the real
//! kb-server router on top. Gated on the terminal env like
//! `kb-term`'s own integration tests: without it (`KB_TMUX_BIN`
//! unset) it prints `SKIP` and returns; with `KB_REQUIRE_TMUX=1`
//! (or `KB_REQUIRE_TERM_INT=1`) a missing tmux/runner/tap binary is
//! a FAILURE, never a skip. CI runs it in workspace-test leg `lib`,
//! after the nextest sweep, with `KB_REQUIRE_TERM_INT=1`, the pinned
//! tmux and the compiled tap. Every socket read has a hard deadline.
//!
//! What it pins, end to end:
//! (a) a fresh join gets a whole seed whose binary frames all carry the
//!     seed offset, then live bytes from exactly that offset;
//! (b) 4 forced WS drops, with output written while the socket is down (a
//!     second viewer that never drops sees it arrive). Each reconnect names
//!     the offset, epoch and marker it reached and must get the missed
//!     bytes from exactly there: no seed, no gap, no byte or marker twice.
//!     Both viewers end with the same bytes, down to the last line, and a
//!     fresh join is then seeded at the end with that line on its screen;
//! (c) `POST /api/shutdown` sends the live socket Close 1012 and the
//!     tmux holder is still alive afterwards (kb-server and the
//!     holder are separate processes; a kb-server drain kills
//!     neither).

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use kb_term::runner::config::RunnerConfig;
use kb_term::runner::rpc::dispatch;
use kb_term::runner::server::serve;
use kb_term::runner::Runner;
use kb_term::wire::{Harness, Request};
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::Message;

/// The pinned tmux, or `None` outside workspace-test leg `lib`
/// (the one place CI exports `KB_TMUX_BIN` for this file). With either
/// require flag set, a missing tmux (or runner/tap wiring) is a
/// failure — never a silent skip.
fn require_tmux() -> Option<String> {
    match std::env::var("KB_TMUX_BIN") {
        Ok(bin) if !bin.is_empty() => Some(bin),
        _ => {
            if required() {
                panic!(
                    "workspace-test leg `lib` (KB_REQUIRE_TERM_INT=1): \
                     KB_TMUX_BIN is unset but a require flag is set"
                );
            }
            println!("SKIP: KB_TMUX_BIN unset (workspace-test leg `lib` only)");
            None
        }
    }
}

fn required() -> bool {
    std::env::var("KB_REQUIRE_TMUX").as_deref() == Ok("1")
        || std::env::var("KB_REQUIRE_TERM_INT").as_deref() == Ok("1")
}

fn require_tap() -> Option<PathBuf> {
    match std::env::var("KB_TAP_BIN") {
        Ok(bin) if !bin.is_empty() => Some(PathBuf::from(bin)),
        _ => {
            if required() {
                panic!(
                    "workspace-test leg `lib` (KB_REQUIRE_TERM_INT=1): \
                     KB_TAP_BIN is unset but a require flag is set"
                );
            }
            println!("SKIP: KB_TAP_BIN unset (workspace-test leg `lib` only)");
            None
        }
    }
}

fn kb_term_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("kb-term")
}

fn conf_path() -> PathBuf {
    kb_term_dir().join("share").join("kb-term.conf")
}

fn fixtures_dir() -> PathBuf {
    kb_term_dir().join("fixtures")
}

fn python3_bin() -> PathBuf {
    for dir in std::env::var("PATH").unwrap_or_default().split(':') {
        let cand = Path::new(dir).join("python3");
        if cand.exists() {
            return cand;
        }
    }
    PathBuf::from("python3")
}

fn base_url(addr: std::net::SocketAddr) -> String {
    format!("http://{addr}")
}

fn kb_section(path: std::path::PathBuf) -> kb_core::config::KbSection {
    kb_core::config::KbSection {
        path,
        skip_patterns: Vec::new(),
        ui: kb_core::config::UiSection::default(),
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

async fn boot(
    terminal: kb_core::config::TerminalSection,
    runner_sock: &Path,
) -> (
    tempfile::TempDir,
    std::net::SocketAddr,
    tokio::task::JoinHandle<Result<(), anyhow::Error>>,
) {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("seed.md"), "# seed\n\none doc\n").unwrap();

    use kb_core::config::{DaemonSection, DefaultsSection, KbConfig, UiSection};
    use kb_core::types::KbName;
    let daemon_name = format!("test-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let mut kb_map: std::collections::BTreeMap<KbName, kb_core::config::KbSection> =
        std::collections::BTreeMap::new();
    kb_map.insert(KbName::new("smoke").unwrap(), kb_section(source));
    let mut terminal = terminal;
    terminal.runner_socket = Some(runner_sock.to_path_buf());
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
        terminal,
        ..Default::default()
    };

    let paths = kb_core::paths::KbPaths::rooted_at(tmp.path(), daemon_name);
    let (addr, handle) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    (tmp, addr, handle)
}

type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

enum WsConnect {
    Ok(Box<WsStream>),
    Other(String),
}

async fn ws_connect(
    addr: std::net::SocketAddr,
    id: &str,
    ticket: &str,
    resume: Option<&Resume>,
) -> WsConnect {
    let mut url = format!("ws://{addr}/api/terms/{id}/ws?ticket={ticket}");
    if let Some(r) = resume {
        url.push_str(&format!(
            "&from={}&epoch={}&mseq={}",
            r.from, r.epoch, r.mseq
        ));
    }
    // The URL string's `IntoClientRequest` supplies Host / Connection /
    // Upgrade / key / version (a bare `http::Request` lacks them and
    // tungstenite refuses it: `InvalidHeader("host")`).
    let mut req = url.into_client_request().unwrap();
    req.headers_mut()
        .insert("Origin", format!("http://{addr}").parse().unwrap());
    match tokio_tungstenite::connect_async_with_config(req, None, false).await {
        Ok((ws, _resp)) => WsConnect::Ok(Box::new(ws)),
        Err(e) => WsConnect::Other(format!("{e:?}")),
    }
}

/// Where the runner socket and run dir live, for the failure report.
static DIAG_PATHS: std::sync::OnceLock<(PathBuf, PathBuf)> = std::sync::OnceLock::new();

/// The tail of the tap's captured stderr (see the wrapper in the test).
fn tap_stderr_tail() -> String {
    let Some((_, run_dir)) = DIAG_PATHS.get() else {
        return "tap stderr: no diagnostics registered".to_string();
    };
    let text = std::fs::read_to_string(run_dir.join("tap.err")).unwrap_or_default();
    let tail: Vec<&str> = text.lines().rev().take(40).collect();
    let tail: Vec<&str> = tail.into_iter().rev().collect();
    format!(
        "tap stderr (last {} lines):\n{}",
        tail.len(),
        tail.join("\n")
    )
}

/// Failure report for a stream open that never succeeded: the runner's
/// own reply to a raw `stream` request (its error code), the session
/// directory listing and whether tap.sock accepts a connection.
async fn diagnose_stream(id: &str) -> String {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let Some((sock, run_dir)) = DIAG_PATHS.get() else {
        return "no diagnostics registered".to_string();
    };
    let mut out = String::new();
    match tokio::net::UnixStream::connect(sock).await {
        Ok(mut s) => {
            let req = format!("{{\"op\":\"stream\",\"id\":\"{id}\",\"from\":null}}\n");
            let _ = s.write_all(req.as_bytes()).await;
            let mut r = tokio::io::BufReader::new(s);
            let mut line = String::new();
            let got = tokio::time::timeout(Duration::from_secs(3), r.read_line(&mut line)).await;
            out.push_str(&format!("runner stream reply: {got:?} {line:?}\n"));
        }
        Err(e) => out.push_str(&format!("runner socket connect: {e}\n")),
    }
    let dir = run_dir.join("s").join(id);
    let names: Vec<String> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    out.push_str(&format!(
        "session dir {} entries: {names:?}\n",
        dir.display()
    ));
    match tokio::net::UnixStream::connect(dir.join("tap.sock")).await {
        Ok(_) => out.push_str("tap.sock: connect ok\n"),
        Err(e) => out.push_str(&format!("tap.sock: connect error: {e}\n")),
    }
    out
}

/// Facts for a first join that kept being refused: the runner's `list`
/// answer (does it still know the session, is the pane alive) and the
/// harness/tmux processes with their state and age (is the producer blocked,
/// exited, or gone). A stream that stalls mid-frame leaves the tap's sync flag
/// set, so "who stopped writing" is the question the busy lines cannot answer.
async fn diagnose_producer() -> String {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let mut out = String::new();
    if let Some((sock, _)) = DIAG_PATHS.get() {
        match tokio::net::UnixStream::connect(sock).await {
            Ok(mut s) => {
                let _ = s.write_all(b"{\"op\":\"list\"}\n").await;
                let mut r = tokio::io::BufReader::new(s);
                let mut line = String::new();
                let got =
                    tokio::time::timeout(Duration::from_secs(3), r.read_line(&mut line)).await;
                let line: String = line.chars().take(1_500).collect();
                out.push_str(&format!("runner list reply: {got:?} {line:?}\n"));
            }
            Err(e) => out.push_str(&format!("runner socket connect: {e}\n")),
        }
    }
    match std::process::Command::new("ps")
        .args(["-eo", "pid,ppid,stat,etime,args"])
        .output()
    {
        Ok(o) => out.push_str(&format!(
            "producer processes:\n{}",
            producer_ps_lines(&String::from_utf8_lossy(&o.stdout))
        )),
        Err(e) => out.push_str(&format!("ps unavailable: {e}\n")),
    }
    out
}

/// The `ps` lines that concern the fake harness or a tmux server/client.
fn producer_ps_lines(ps: &str) -> String {
    let mut out = String::new();
    for l in ps.lines() {
        if l.contains("fake_harness") || l.contains("tmux") {
            out.push_str(l.trim());
            out.push('\n');
        }
    }
    out
}

#[test]
fn producer_ps_lines_keeps_only_harness_and_tmux() {
    let ps = [
        "  PID  PPID STAT ELAPSED COMMAND",
        " 11 1 S 00:50 python3 fake_harness.py --seed 1",
        " 12 1 S 00:51 tmux -C attach",
        " 13 1 S 00:51 bash",
    ]
    .join("\n");
    let got = producer_ps_lines(&ps);
    assert!(got.contains("fake_harness") && got.contains("tmux -C"));
    assert!(!got.contains("bash"));
}

/// Runs `fake_harness.py`'s stream in parts. Part `i` is written once the file
/// `<go>.i` exists, so the test decides which bytes come before a join and
/// which while a viewer is down. Each part ends with a line of its own (see
/// [`part_marker`]), after a line end of the stream, so a join between two
/// parts never falls inside a sequence. The process stays alive afterwards:
/// tmux drops output its control client has not taken when a pane closes. If
/// the test fails, this Python process ends by itself within 20 minutes; the
/// tmux holder and the tap stay.
const STAGED_HARNESS: &str = r#"
import os, sys, time
sys.dont_write_bytecode = True
fixtures, go, parts = sys.argv[1], sys.argv[2], int(sys.argv[3])
sys.path.insert(0, fixtures)
import fake_harness
data = fake_harness.generate(120, 40, 1, 64)
give_up = time.monotonic() + 600
at = 0
for i in range(parts):
    while not os.path.exists(f"{go}.{i}"):
        if time.monotonic() > give_up:
            sys.exit(1)
        time.sleep(0.01)
    if i == parts - 1:
        chunk = data[at:]
    else:
        end = data.index(b"\r\n", len(data) * (i + 1) // parts) + 2
        chunk = data[at:end] + f"STAGE-{i}-END\r\n".encode()
        at = end
    sys.stdout.buffer.write(chunk)
    sys.stdout.buffer.flush()
time.sleep(600)
"#;

/// Parts of the staged stream: one for the first connection and one for each
/// of the 4 forced drops.
const PARTS: usize = 5;

/// The last line of the whole stream, written by `fake_harness.py`.
const END_MARKER: &str = "FAKE-HARNESS-END";

/// The text of the last line of `part`.
fn part_marker(part: usize) -> String {
    if part == PARTS - 1 {
        END_MARKER.to_string()
    } else {
        format!("STAGE-{part}-END")
    }
}

/// Where a viewer stopped, as the browser names it on a reconnect.
struct Resume {
    from: u64,
    epoch: String,
    mseq: u64,
}

/// Connect with a fresh ticket, retrying transient upstream-open
/// failures (the tap/pane startup race) until `deadline`; on
/// exhaustion panics with the last handshake outcome so a failed
/// connect names its HTTP status instead of a bare label.
async fn ws_connect_retry(
    addr: std::net::SocketAddr,
    id: &str,
    resume: Option<&Resume>,
    deadline: Duration,
) -> WsStream {
    let start = std::time::Instant::now();
    let mut last: String;
    loop {
        let ticket = mint_ticket(addr, id).await;
        match ws_connect(addr, id, &ticket, resume).await {
            WsConnect::Ok(ws) => return *ws,
            WsConnect::Other(e) => last = e,
        }
        if start.elapsed() >= deadline {
            let diag = diagnose_stream(id).await;
            panic!("ws connect for {id} never succeeded: last = {last}\n{diag}");
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

async fn mint_ticket(addr: std::net::SocketAddr, id: &str) -> String {
    let resp = reqwest::Client::new()
        .post(format!("{}/api/terms/{id}/ticket", base_url(addr)))
        .header("Origin", format!("http://{addr}"))
        .header("x-kb-intent", "terminal")
        .header("Content-Type", "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200, "ticket mint must succeed");
    let text = resp.text().await.unwrap_or_default();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    v["ticket"].as_str().unwrap().to_string()
}

/// The seed of a full join: `len` bytes that paint the screen as of `offset`.
/// They are not stream bytes and cover no offsets.
#[derive(Clone, Copy, Debug)]
struct Seed {
    offset: u64,
    len: usize,
    got: usize,
}

/// What one connection delivered: binary intervals `(offset, len)` in arrival
/// order, split into the seed and the live stream.
#[derive(Default, Debug)]
struct Round {
    /// Every frame seen, summarised (`text:<t>`, `binary@<offset>`, ...),
    /// so a round that saw no data names what it did see.
    seen: Vec<String>,
    binary: Vec<(u64, usize)>,
    /// The stream frames among `binary`.
    live: Vec<(u64, usize)>,
    /// The payload of the `live` frames, in arrival order.
    output: Vec<u8>,
    seed: Option<Seed>,
    /// The payload of the seed frames.
    screen: Vec<u8>,
    /// The stream epoch, from `hello`.
    epoch: Option<String>,
    /// The `seq` of every marker frame, in arrival order.
    seqs: Vec<u64>,
    /// The newest marker sequence seen, or named by the seed as covered.
    mseq: u64,
    closed: bool,
    /// A text `error` frame the relay surfaced before any binary (the busy
    /// budget spent, an upstream failure): terminal, the round stops there.
    surfaced_error: Option<String>,
}

impl Round {
    /// A text frame that is not an error.
    fn take_text(&mut self, v: &serde_json::Value) {
        self.seqs.extend(v["seq"].as_u64());
        for key in ["seq", "mseq"] {
            self.mseq = self.mseq.max(v[key].as_u64().unwrap_or(0));
        }
        match v["t"].as_str() {
            Some("hello") => self.epoch = v["epoch"].as_str().map(str::to_string),
            Some("seed") => {
                assert!(self.seed.is_none(), "a second seed: {:?}", self.seen);
                self.seed = Some(Seed {
                    offset: v["offset"].as_u64().expect("seed offset"),
                    len: v["len"].as_u64().expect("seed len") as usize,
                    got: 0,
                });
            }
            _ => {}
        }
    }

    /// A binary frame: seed payload until the announced length is complete
    /// (every such frame carries the seed's offset), stream bytes after that.
    fn take_binary(&mut self, offset: u64, payload: &[u8]) {
        let len = payload.len();
        self.binary.push((offset, len));
        match &mut self.seed {
            Some(s) if s.got < s.len => {
                assert_eq!(offset, s.offset, "a seed frame carries the seed offset");
                s.got += len;
                assert!(s.got <= s.len, "the seed runs past its length: {s:?}");
                self.screen.extend_from_slice(payload);
            }
            _ => {
                self.live.push((offset, len));
                self.output.extend_from_slice(payload);
            }
        }
    }

    /// Whether the live output holds `marker` and its line is complete. Only
    /// the newline is matched: the pty adds carriage returns.
    fn has_line(&self, marker: &str) -> bool {
        self.output.ends_with(b"\n") && contains(&self.output, marker)
    }

    /// The seed, once all of it has arrived.
    fn whole_seed(&self) -> Option<Seed> {
        self.seed.filter(|s| s.got == s.len)
    }

    /// Walk the live frames in arrival order from `start` (the seed's offset
    /// on a full join, the requested one on a resume) and return where they
    /// end. Each must begin exactly where the one before it ended, so a gap
    /// and a byte sent twice both fail.
    fn live_end(&self, start: u64) -> u64 {
        let mut cursor = start;
        for &(offset, len) in &self.live {
            assert_eq!(
                offset, cursor,
                "gap or resend: a live frame starts at {offset}, the stream is at {cursor}"
            );
            cursor += len as u64;
        }
        cursor
    }
}

fn contains(bytes: &[u8], text: &str) -> bool {
    bytes.windows(text.len()).any(|w| w == text.as_bytes())
}

/// Ceiling on one round: from its start until what it waits for is there. The
/// longest legitimate wait is the silence before a join's first frame. The relay's
/// designed join-retry budget is 4 opens x the tap's 3 s join wait + 150 +
/// 300 + 600 ms of backoff = 13.05 s, but each re-open also pays a runner
/// round trip (itself allowed seconds on a starved host), so the designed
/// budget has no hard upper bound a fixed margin can cover. The wait is a
/// CONDITION (the wanted data, or a surfaced terminal `error` / close, both
/// of which end the round at once) with a deadline of that budget plus 30 s:
/// a healthy round never waits for it, a relay stuck far past its budget still
/// fails, naming what it saw.
const ROUND_WAIT: Duration = Duration::from_secs(13 + 30);

/// Read into `round` until `want` holds, for at most [`ROUND_WAIT`]. Returns
/// early on a close, a socket error or a surfaced `error`; the caller checks
/// what it got.
async fn read_round(ws: &mut WsStream, round: &mut Round, want: impl Fn(&Round) -> bool) {
    let started = std::time::Instant::now();
    while !want(round) {
        // The tap holds a join until its twin is quiescent (up to its
        // 3 s join wait) and answers `error{busy}` when the twin still
        // lags; the relay swallows that and re-opens (FXBUSY: 4 opens,
        // 150/300/600 ms backoff), so a slow twin on a loaded runner is
        // silent toward the browser for up to 4 x 3 s + 1.05 s = 13.05 s
        // BEFORE the first frame of any kind. The deadline must outlast
        // that designed budget, else the test gives up on a join the relay
        // is still legitimately retrying. A control frame (the relay's
        // keep-alive Ping fires every 25 s) does not change it.
        let wait = ROUND_WAIT.saturating_sub(started.elapsed());
        if wait.is_zero() {
            round.seen.push(format!("gave up after {ROUND_WAIT:?}"));
            break;
        }
        let msg = match tokio::time::timeout(wait, ws.next()).await {
            Err(_) => {
                round.seen.push(format!("timeout after {wait:?}"));
                break;
            }
            Ok(None) => {
                round.seen.push("stream ended".to_string());
                break;
            }
            Ok(Some(Err(e))) => {
                round.seen.push(format!("error {e:?}"));
                break;
            }
            Ok(Some(Ok(m))) => m,
        };
        match msg {
            Message::Binary(b) => {
                round.seen.push(format!("binary len {}", b.len()));
                if b.len() >= 8 {
                    let mut hdr = [0u8; 8];
                    hdr.copy_from_slice(&b[..8]);
                    round.take_binary(u64::from_be_bytes(hdr), &b[8..]);
                }
            }
            Message::Text(t) => {
                round.seen.push(format!(
                    "text {}",
                    t.as_str().chars().take(80).collect::<String>()
                ));
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(t.as_str()) {
                    if v.get("t").and_then(|x| x.as_str()) == Some("error")
                        && round.binary.is_empty()
                    {
                        round.surfaced_error = Some(t.as_str().to_string());
                        break;
                    }
                    round.take_text(&v);
                }
            }
            Message::Close(c) => {
                round.seen.push(format!("close {c:?}"));
                round.closed = true;
                break;
            }
            // Ping / Pong / raw frames: recorded (a round that saw nothing
            // else must say so) but they are not data.
            other => {
                let text = format!("control {other:?}");
                round.seen.push(text.chars().take(60).collect());
            }
        }
    }
}

/// Read `round`, whose live bytes begin at `start`, until the last line of
/// `part` is there. Returns the offset after it.
async fn read_part(
    who: &str,
    ws: &mut WsStream,
    round: &mut Round,
    start: u64,
    part: usize,
) -> u64 {
    let marker = part_marker(part);
    read_round(ws, round, |r| r.has_line(&marker)).await;
    let end = round.live_end(start);
    assert!(
        round.has_line(&marker),
        "{who}: part {part} did not arrive up to its line {marker:?}; \
         the live bytes stop at {end}, the round saw {:?}\n{}",
        round.seen,
        tap_stderr_tail()
    );
    end
}

/// Extra first-join attempts after a surfaced `error{busy}`. The tap answers
/// `busy` (and closes) when its twin is not quiescent within its own 3 s
/// join wait; its contract is that the CLIENT retries. The relay retries 4
/// opens and only then forwards the frame, and the SPA's terminal session
/// ignores the frame and reconnects on the close with a fresh ticket
/// (`scheduleReconnect`). A first join on a loaded runner can exhaust the
/// relay's budget, so the test follows the same contract, boundedly.
const FIRST_JOIN_BUSY_RETRIES: usize = 3;

/// What to do with a first-join round.
#[derive(Debug, PartialEq, Eq)]
enum FirstRound {
    /// Data arrived (or the round is otherwise the caller's to judge).
    Done,
    /// Only an `error{busy}` was surfaced: reconnect with a fresh ticket.
    Retry,
    /// Any other surfaced error, or busy with the retries spent.
    Fatal,
}

/// Pure decision for [`full_join_with_busy_retry`]; `retries_left` is the
/// number of reconnects still allowed. Matches the exact `code == "busy"`
/// by parsing the frame, never by substring.
fn classify_first_round(round: &Round, retries_left: usize) -> FirstRound {
    let Some(raw) = &round.surfaced_error else {
        return FirstRound::Done;
    };
    if !round.binary.is_empty() {
        return FirstRound::Fatal;
    }
    let frame: serde_json::Value = serde_json::from_str(raw).unwrap_or_default();
    let is_busy = frame["t"] == "error" && frame["code"] == "busy";
    if is_busy && retries_left > 0 {
        FirstRound::Retry
    } else {
        FirstRound::Fatal
    }
}

/// A full join: connect with a fresh ticket, read the whole seed, and reconnect
/// (bounded by [`FIRST_JOIN_BUSY_RETRIES`]) only on a surfaced `error{busy}`.
/// Every other surfaced error, and a join that never brings its seed, panics,
/// naming the frames seen and the tap's stderr.
async fn full_join_with_busy_retry(
    addr: std::net::SocketAddr,
    id: &str,
) -> (WsStream, Round, Seed) {
    let mut history: Vec<Vec<String>> = Vec::new();
    for attempt in 0..=FIRST_JOIN_BUSY_RETRIES {
        let mut ws = ws_connect_retry(addr, id, None, Duration::from_secs(10)).await;
        let mut round = Round::default();
        read_round(&mut ws, &mut round, |r| r.whole_seed().is_some()).await;
        match classify_first_round(&round, FIRST_JOIN_BUSY_RETRIES - attempt) {
            FirstRound::Done => match round.whole_seed() {
                Some(seed) => return (ws, round, seed),
                None => {
                    let producer = diagnose_producer().await;
                    panic!(
                        "a full join must bring its whole seed; the round saw {:?}\n{}\n{producer}",
                        round.seen,
                        tap_stderr_tail()
                    );
                }
            },
            FirstRound::Retry => {
                history.push(round.seen);
                drop(ws);
            }
            FirstRound::Fatal => {
                history.push(round.seen.clone());
                let producer = diagnose_producer().await;
                panic!(
                    "the relay surfaced a terminal error frame before any binary: {}\n\
                     attempts saw {history:?}\n{}\n{producer}",
                    round.surfaced_error.as_deref().unwrap_or(""),
                    tap_stderr_tail()
                );
            }
        }
    }
    unreachable!("the last attempt classifies Fatal or Done")
}

#[tokio::test]
async fn ws_real_tap_roundtrip() {
    let tmux_bin = match require_tmux() {
        None => return,
        Some(v) => v,
    };
    let tap_bin = match require_tap() {
        None => return,
        Some(v) => v,
    };

    // --- the real runner, served on a unix socket --------------------
    let rundir = tempfile::Builder::new()
        .prefix("kb-term-ws-int-")
        .tempdir_in("/tmp")
        .unwrap();
    let run_dir = rundir.path().to_path_buf();
    std::fs::create_dir_all(run_dir.join("s")).unwrap();
    std::fs::create_dir_all(run_dir.join("runner")).unwrap();
    let mut cfg = RunnerConfig::test_config(run_dir.clone(), tmux_bin.clone(), conf_path());
    cfg.require_tap = true;
    cfg.tap_ready_secs = 30;
    // The fixture launch passes an explicit argv (python3 + fake harness);
    // the runner accepts that only under the test-only config flag.
    cfg.allow_verbatim_probe = true;
    // The supervisor starts the tap with stderr discarded; run it through
    // a one-line wrapper that appends stderr to a file so a failure can
    // print what the tap said.
    let wrapper = run_dir.join("kb-tap-wrapper.sh");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nexec '{}' \"$@\" 2>>'{}'\n",
            tap_bin.display(),
            run_dir.join("tap.err").display()
        ),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    cfg.tap_bin = Some(wrapper);
    let runner = Arc::new(Runner::direct(cfg));
    let sock_path = run_dir.join("runner").join("runner.sock");
    let listener = tokio::net::UnixListener::bind(&sock_path).unwrap();
    let (shutdown_tx, shutdown_rx) = broadcast::channel::<()>(4);
    let _serve_task = tokio::spawn(serve(
        runner.clone(),
        listener,
        sock_path.clone(),
        shutdown_rx,
    ));

    let _ = DIAG_PATHS.set((sock_path.clone(), run_dir.clone()));
    let staged = run_dir.join("staged_fake_harness.py");
    std::fs::write(&staged, STAGED_HARNESS).unwrap();
    let go = run_dir.join("go");
    let release = |part: usize| {
        std::fs::write(run_dir.join(format!("go.{part}")), b"").unwrap();
    };

    // --- launch via the runner's own dispatch (kb-server REST sends
    // harness-shaped launches without argv; the wire argv validation
    // requires the probe flag for an explicit fixture argv) -----------
    let launch = Request::Launch {
        harness: Harness::Omp,
        argv: Some(vec![
            python3_bin().to_string_lossy().into_owned(),
            staged.to_string_lossy().into_owned(),
            fixtures_dir().to_string_lossy().into_owned(),
            go.to_string_lossy().into_owned(),
            PARTS.to_string(),
        ]),
        resume_sid: None,
        handoff_from: None,
        renderer: None,
        id: None,
        cwd: run_dir.to_string_lossy().into_owned(),
        cols: Some(120),
        rows: Some(40),
        env: None,
        exit_keys: None,
        rules: None,
        model: None,
        look: None,
        own_theme: false,
    };
    let (id, _pane_pid) = match dispatch(&runner, &launch).await {
        kb_term::wire::Response::Ok { data } => (
            data["id"].as_str().unwrap().to_string(),
            data["pane_pid"].as_u64().unwrap_or(0),
        ),
        kb_term::wire::Response::Err { code, message } => {
            panic!(
                "real launch failed ({code}): {message}\n{}",
                tap_stderr_tail()
            )
        }
    };

    // --- the real kb-server on top of the real runner ----------------
    let (_srv_tmp, addr, _handle) = boot(
        kb_core::config::TerminalSection {
            enabled: Some(true),
            ..Default::default()
        },
        &sock_path,
    )
    .await;

    // (a) Two joins before the harness has written anything: each gets the
    // whole seed, then the live stream from exactly the seed's offset. The
    // watcher stays connected; it is read in every round, so the relay never
    // sees it as a slow consumer.
    let (mut watch_ws, mut watch, watch_seed) = full_join_with_busy_retry(addr, &id).await;
    let (mut ws, mut first, seed) = full_join_with_busy_retry(addr, &id).await;
    assert!(seed.len > 0, "(a) the seed paints a screen: {seed:?}");
    assert_eq!(
        watch_seed.offset, seed.offset,
        "(a) nothing was written between the two joins"
    );
    release(0);
    let held = read_part("(a) watcher", &mut watch_ws, &mut watch, seed.offset, 0).await;
    let end = read_part("(a) first viewer", &mut ws, &mut first, seed.offset, 0).await;
    drop(ws);
    assert_eq!(end, held, "(a) both viewers end part 0 at the same offset");
    assert!(
        first.mseq > 0,
        "(a) part 0 draws a picture, so it brings a marker: {:?}",
        first.seen
    );
    let mut at = Resume {
        from: end,
        epoch: first.epoch.expect("hello names the stream epoch"),
        mseq: first.mseq,
    };
    let mut resumed = first.output;

    // (b) Four forced drops. The next part is written while the viewer is
    // down: the reconnect starts only once the watcher has all of it.
    for part in 1..PARTS {
        // Once, a third viewer joins between two parts: its seed is at an
        // offset above 0 and live bytes must follow from there.
        let mid = if part == 3 {
            let (ws, round, seed) = full_join_with_busy_retry(addr, &id).await;
            assert_eq!(
                seed.offset, at.from,
                "(b) a join before part {part} is seeded at the end of the stream"
            );
            Some((ws, round))
        } else {
            None
        };
        release(part);
        let held = read_part(
            "(b) watcher",
            &mut watch_ws,
            &mut watch,
            watch_seed.offset,
            part,
        )
        .await;
        if let Some((mut ws, mut round)) = mid {
            let end = read_part("(b) mid-stream join", &mut ws, &mut round, at.from, part).await;
            assert_eq!(end, held, "(b) the mid-stream join ends part {part} there");
        }
        let mut ws = ws_connect_retry(addr, &id, Some(&at), Duration::from_secs(10)).await;
        let mut got = Round::default();
        let end = read_part("(b) resume", &mut ws, &mut got, at.from, part).await;
        drop(ws);
        assert_eq!(end, held, "(b) resume {part} ends where the watcher does");
        assert_eq!(
            got.epoch.as_deref(),
            Some(at.epoch.as_str()),
            "(b) resume {part} must answer hello in the same epoch: {:?}",
            got.seen
        );
        assert!(
            got.seed.is_none(),
            "(b) resume {part} is inside the ring and must not re-seed: {:?}",
            got.seen
        );
        assert!(
            got.seqs.iter().all(|seq| *seq > at.mseq),
            "(b) resume {part} named marker {} as applied and got {:?}",
            at.mseq,
            got.seqs
        );
        at.from = end;
        at.mseq = at.mseq.max(got.mseq);
        resumed.extend(got.output);
    }
    drop(watch_ws);
    assert!(
        resumed == watch.output,
        "(b) the resumed stream ({} bytes) differs from the watcher's ({} bytes) at byte {:?}",
        resumed.len(),
        watch.output.len(),
        resumed.iter().zip(&watch.output).position(|(a, b)| a != b)
    );
    // A viewer that joins now is seeded at the end, with the last line of the
    // harness on its screen. That line is written in one go with the default
    // pen, so no escape splits it in the seed.
    let (ws, late_round, late) = full_join_with_busy_retry(addr, &id).await;
    drop(ws);
    assert_eq!(late.offset, at.from, "(b) a late seed is at the end");
    assert!(
        contains(&late_round.screen, END_MARKER),
        "(b) the late seed ({} bytes) does not show {END_MARKER}",
        late_round.screen.len()
    );

    // (c) Shutdown sends Close 1012 on the still-open socket and
    // the tmux holder survives it.
    let mut ws = ws_connect_retry(addr, &id, Some(&at), Duration::from_secs(10)).await;
    let mut idle = Round::default();
    read_round(&mut ws, &mut idle, |r| r.epoch.is_some()).await;
    let resp = reqwest::Client::new()
        .post(format!("{}/api/shutdown", base_url(addr)))
        .header("Origin", format!("http://{addr}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 202, "shutdown acknowledges");
    // The browser must RECEIVE Close 1012 with the documented
    // reason: a mutant closing 1009/1000/never must fail here.
    let close = loop {
        match tokio::time::timeout(Duration::from_secs(5), ws.next()).await {
            Ok(Some(Ok(Message::Close(Some(frame))))) => {
                break (u16::from(frame.code), frame.reason.to_string());
            }
            Ok(Some(Ok(_))) => continue,
            _ => break (0u16, String::new()),
        }
    };
    assert_eq!(
        close,
        (1012, "service restart".to_string()),
        "(c) shutdown must deliver Close(1012, service restart)"
    );
    // The holder must be alive after the kb-server drain.
    let mut alive = false;
    for _ in 0..10 {
        let sock = runner.holder_socket(&id);
        let out = std::process::Command::new(&tmux_bin)
            .arg("-S")
            .arg(&sock)
            .arg("list-sessions")
            .output();
        match out {
            Ok(o) => {
                if o.status.success() {
                    alive = true;
                    break;
                }
            }
            Err(_) => break,
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(
        alive,
        "(c) the tmux holder must survive the kb-server shutdown"
    );
    drop(ws);

    // Cleanup: signal the runner server loop and kill holders, like
    // kb-term's own integration cleanup.
    let _ = shutdown_tx.send(());
    tokio::time::sleep(Duration::from_millis(100)).await;
    if let Ok(rd) = std::fs::read_dir(runner.sessions_dir()) {
        for entry in rd.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("sock") {
                let _ = std::process::Command::new(&tmux_bin)
                    .arg("-S")
                    .arg(&path)
                    .arg("kill-server")
                    .status();
            }
        }
    }
    drop(_serve_task);
    drop(_handle);
    drop(rundir);
}

// The classifier is pure and env-free, so these run without the terminal
// env, in any leg (the race itself cannot be forced in CI).
#[test]
fn busy_only_round_retries_while_attempts_remain() {
    let busy = r#"{"t":"error","code":"busy","msg":"join deferred: frame in progress"}"#;
    let round = Round {
        surfaced_error: Some(busy.to_string()),
        ..Default::default()
    };
    assert_eq!(classify_first_round(&round, 3), FirstRound::Retry);
    assert_eq!(classify_first_round(&round, 1), FirstRound::Retry);
    assert_eq!(classify_first_round(&round, 0), FirstRound::Fatal);
}

#[test]
fn busy_after_a_binary_frame_is_not_retried() {
    let round = Round {
        binary: vec![(0, 10)],
        surfaced_error: Some(r#"{"t":"error","code":"busy"}"#.to_string()),
        ..Default::default()
    };
    assert_eq!(classify_first_round(&round, 3), FirstRound::Fatal);
}

#[test]
fn any_other_error_code_is_fatal() {
    let round = Round {
        surfaced_error: Some(r#"{"t":"error","code":"nope","msg":"busy"}"#.to_string()),
        ..Default::default()
    };
    assert_eq!(classify_first_round(&round, 3), FirstRound::Fatal);
}

#[test]
fn a_text_that_merely_mentions_busy_is_not_a_busy_error() {
    for raw in [
        "this terminal is busy",
        r#"{"t":"notice","code":"busy"}"#,
        r#"{"t":"error","msg":"busy"}"#,
    ] {
        let round = Round {
            surfaced_error: Some(raw.to_string()),
            ..Default::default()
        };
        assert_eq!(classify_first_round(&round, 3), FirstRound::Fatal, "{raw}");
    }
}

#[test]
fn a_round_with_no_surfaced_error_is_done() {
    assert_eq!(classify_first_round(&Round::default(), 3), FirstRound::Done);
}

fn hello_and_seed(offset: u64, len: usize) -> Round {
    let mut round = Round::default();
    round.take_text(&serde_json::json!({"t": "hello", "epoch": "e1"}));
    round.take_text(&serde_json::json!({"t": "seed", "offset": offset, "len": len}));
    round
}

// A join before the first output byte is seeded at 0 with a blank screen, and
// the stream then starts at 0 too: the seed's length covers no offsets.
#[test]
fn seed_bytes_do_not_count_as_stream_bytes() {
    let mut round = hello_and_seed(0, 118);
    round.take_binary(0, &[b's'; 100]);
    assert!(round.whole_seed().is_none(), "18 seed bytes are missing");
    round.take_binary(0, &[b's'; 18]);
    assert_eq!(round.whole_seed().unwrap().offset, 0);
    round.take_binary(0, &[b'l'; 4000]);
    round.take_binary(4000, &[b'l'; 96]);
    assert_eq!(round.live_end(0), 4096);
    assert_eq!(round.screen, [b's'; 118]);
    assert_eq!(round.output, [b'l'; 4096]);
}

#[test]
#[should_panic(expected = "gap or resend")]
fn a_stream_sent_twice_is_refused() {
    let mut round = hello_and_seed(0, 1);
    for (offset, len) in [(0, 1), (0, 50), (50, 50), (0, 50), (50, 50)] {
        round.take_binary(offset, &vec![b'x'; len]);
    }
    round.live_end(0);
}
