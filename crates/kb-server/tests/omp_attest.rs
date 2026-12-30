//! OMPATTEST -- after a daemon restart a session that waits in a terminal and
//! never beats is known again, for omp as for Claude: the daemon sweeps the
//! runner's `term_sessions` answer once after boot and binds what it attests.
//! Over the REAL router with a fake unix runner that counts its requests.
//!
//! The fixture sweeps at `TRIES`: late enough for a test to say what the
//! runner attests first, and the second one past the failure of the first.
#![allow(dead_code)]

mod common;

use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, TerminalSection, UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

const BEAT_ORIGIN: &str = "http://localhost:4000";

/// A call gives up after 5 s and its failure answers for one more.
const TRIES: [Duration; 2] = [Duration::from_secs(3), Duration::from_secs(11)];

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

struct Fake {
    socket: std::path::PathBuf,
    /// What `term_sessions` answers.
    attest: Arc<Mutex<Value>>,
    /// How many `term_sessions` calls were made.
    calls: Arc<AtomicUsize>,
    /// The first this-many `term_sessions` calls never answer.
    hang_first: Arc<AtomicUsize>,
}

impl Fake {
    fn attests(&self, all: &[(&str, i64, &str, &str)]) {
        let v: Vec<Value> = all
            .iter()
            .map(|(t, pid, h, sid)| {
                json!({"id": t, "pane_pid": pid, "harness": h,
                       "cwd": "/work/proj", "session_id": sid})
            })
            .collect();
        *self.attest.lock().unwrap() = Value::Array(v);
    }
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

fn spawn_fake(dir: &std::path::Path, hang_first: usize) -> Fake {
    let socket = dir.join("runner.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let attest = Arc::new(Mutex::new(json!([])));
    let calls = Arc::new(AtomicUsize::new(0));
    let hang = Arc::new(AtomicUsize::new(hang_first));
    let (a2, c2, h2) = (attest.clone(), calls.clone(), hang.clone());
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let (attest, calls, hang) = (a2.clone(), c2.clone(), h2.clone());
            tokio::spawn(async move {
                let mut reader = tokio::io::BufReader::new(stream);
                let mut line = String::new();
                if reader.read_line(&mut line).await.is_err() {
                    return;
                }
                let req: Value = serde_json::from_str(line.trim()).unwrap_or_default();
                let reply = match req["op"].as_str().unwrap_or_default() {
                    "list" => json!({"status": "ok", "data": []}),
                    "term_sessions" => {
                        calls.fetch_add(1, Ordering::SeqCst);
                        let hung = hang
                            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                            .is_ok();
                        if hung {
                            tokio::time::sleep(Duration::from_secs(120)).await;
                        }
                        json!({"status": "ok", "data": attest.lock().unwrap().clone()})
                    }
                    _ => json!({"status": "err", "code": "not-found", "message": "no script"}),
                };
                let mut stream = reader.into_inner();
                let _ = stream.write_all(reply.to_string().as_bytes()).await;
                let _ = stream.write_all(b"\n").await;
            });
        }
    });
    Fake {
        socket,
        attest,
        calls,
        hang_first: hang,
    }
}

struct Stack {
    _tmp: tempfile::TempDir,
    _dir: tempfile::TempDir,
    addr: std::net::SocketAddr,
    fake: Fake,
}

async fn boot(terminal_enabled: bool, hang_first: usize) -> Stack {
    let dir = tempfile::tempdir().unwrap();
    let fake = spawn_fake(dir.path(), hang_first);
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("seed.md"), "# seed\n\none doc\n").unwrap();
    let daemon_name = format!(
        "test-oa-{}",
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
            enabled: Some(terminal_enabled),
            runner_socket: Some(fake.socket.clone()),
            ..Default::default()
        },
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    let (addr, _task) = kb_server::serve_on_random_port_with_boot_sweep(cfg, paths, TRIES.to_vec())
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    Stack {
        _tmp: tmp,
        _dir: dir,
        addr,
        fake,
    }
}

async fn live_rows(addr: std::net::SocketAddr) -> HashMap<String, Value> {
    let resp = reqwest::Client::new()
        .get(format!("http://{addr}/api/sessions/live-status"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let body: Value = resp.json().await.unwrap();
    body["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["session_id"].as_str().unwrap().to_string(), r.clone()))
        .collect()
}

/// Poll `live-status` until `want` sessions are all present and bound to a
/// terminal, or panic after `secs`.
async fn wait_bound(s: &Stack, want: &[&str], secs: u64) -> HashMap<String, Value> {
    let deadline = std::time::Instant::now() + Duration::from_secs(secs);
    loop {
        let rows = live_rows(s.addr).await;
        if want
            .iter()
            .all(|w| rows.get(*w).is_some_and(|r| r["term"].is_string()))
        {
            return rows;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{want:?} never bound: {rows:?}"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn wait_calls(s: &Stack, n: usize, secs: u64) {
    let deadline = std::time::Instant::now() + Duration::from_secs(secs);
    while s.fake.calls() < n {
        assert!(
            std::time::Instant::now() < deadline,
            "{n} term_sessions call(s) expected, {} made",
            s.fake.calls()
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn beat(addr: std::net::SocketAddr, sid: &str, harness: &str, event: &str, pid: i64) {
    let body = json!({
        "v": 1, "session_id": sid, "harness": harness, "event": event,
        "at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "cwd": "/work/proj", "pid": pid, "detail": {},
    });
    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/api/sessions/beat"))
        .header("Origin", BEAT_ORIGIN)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200, "{:?}", resp.text().await);
}

/// A `session.state` listener: everything the stream said until `stop`.
fn listen(addr: std::net::SocketAddr) -> (Arc<AtomicBool>, tokio::task::JoinHandle<String>) {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let task = tokio::spawn(async move {
        let mut resp = reqwest::Client::new()
            .get(format!("http://{addr}/api/events?types=session.state"))
            .send()
            .await
            .unwrap();
        let mut raw = String::new();
        while !flag.load(Ordering::SeqCst) {
            if let Ok(Ok(Some(b))) =
                tokio::time::timeout(Duration::from_millis(200), resp.chunk()).await
            {
                raw.push_str(&String::from_utf8_lossy(&b));
            }
        }
        raw
    });
    (stop, task)
}

fn frames_for(raw: &str, sid: &str) -> usize {
    raw.lines()
        .filter(|l| l.starts_with("data:") && l.contains(&format!("\"session_id\":\"{sid}\"")))
        .count()
}

#[tokio::test]
async fn after_boot_the_attested_omp_and_claude_sessions_are_known_with_their_terminal() {
    let s = boot(true, 0).await;
    s.fake.attests(&[
        ("tomp0001", 101, "omp", "omp-sess-a"),
        ("tomp0002", 102, "omp", "omp-sess-b"),
        ("tcla0003", 103, "claude", "claude-sess-c"),
    ]);
    let (stop, task) = listen(s.addr);
    let rows = wait_bound(&s, &["omp-sess-a", "omp-sess-b", "claude-sess-c"], 20).await;
    assert_eq!(rows["omp-sess-a"]["term"], "tomp0001");
    assert_eq!(rows["omp-sess-b"]["term"], "tomp0002");
    assert_eq!(rows["claude-sess-c"]["term"], "tcla0003");
    assert_eq!(rows["omp-sess-a"]["harness"], "omp");
    assert_eq!(
        rows["omp-sess-a"]["state"], "waiting",
        "{}",
        rows["omp-sess-a"]
    );
    tokio::time::sleep(Duration::from_millis(800)).await;
    stop.store(true, Ordering::SeqCst);
    let raw = task.await.unwrap();
    for sid in ["omp-sess-a", "omp-sess-b", "claude-sess-c"] {
        assert_eq!(
            frames_for(&raw, sid),
            1,
            "one session.state for {sid}: {raw}"
        );
    }
    assert_eq!(s.fake.calls(), 1);
}

#[tokio::test]
async fn a_runner_that_answers_only_at_the_second_try_still_binds_the_sessions() {
    let s = boot(true, 1).await;
    s.fake.attests(&[("tomp0001", 101, "omp", "omp-late")]);
    wait_bound(&s, &["omp-late"], 40).await;
    assert_eq!(
        s.fake.calls(),
        2,
        "the first never answered, the second did"
    );
}

#[tokio::test]
async fn a_runner_that_never_answers_leaves_the_daemon_healthy() {
    let s = boot(true, usize::MAX).await;
    s.fake.attests(&[("tomp0001", 101, "omp", "omp-never")]);
    wait_calls(&s, 1, 15).await;
    tokio::time::sleep(Duration::from_secs(6)).await;
    let resp = reqwest::Client::new()
        .get(format!("http://{}/healthz", s.addr))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert!(live_rows(s.addr).await.is_empty(), "nothing was bound");
}

/// A session that beat before the sweep keeps its own row and state: the
/// sweep adds the terminal, not a second row, a new state or a new frame.
#[tokio::test]
async fn a_session_that_beat_before_the_sweep_keeps_its_own_row_and_state() {
    let s = boot(true, 0).await;
    let (stop, task) = listen(s.addr);
    beat(s.addr, "omp-beat", "omp", "prompt", 104).await;
    s.fake.attests(&[("tomp0004", 104, "omp", "omp-beat")]);
    let rows = wait_bound(&s, &["omp-beat"], 20).await;
    assert_eq!(rows["omp-beat"]["term"], "tomp0004");
    assert_eq!(
        rows["omp-beat"]["state"], "working",
        "the beat's state, not the sweep's waiting: {}",
        rows["omp-beat"]
    );
    tokio::time::sleep(Duration::from_millis(800)).await;
    stop.store(true, Ordering::SeqCst);
    let raw = task.await.unwrap();
    assert_eq!(
        frames_for(&raw, "omp-beat"),
        1,
        "the beat's own frame only: {raw}"
    );
}

/// An ended session is never revived by an attestation.
#[tokio::test]
async fn an_ended_session_is_not_revived_by_the_sweep() {
    let s = boot(true, 0).await;
    beat(s.addr, "omp-over", "omp", "start", 105).await;
    beat(s.addr, "omp-over", "omp", "end", 105).await;
    s.fake.attests(&[("tomp0005", 105, "omp", "omp-over")]);
    wait_calls(&s, 1, 20).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let rows = live_rows(s.addr).await;
    assert_eq!(
        rows["omp-over"]["state"], "finished",
        "{}",
        rows["omp-over"]
    );
    assert!(rows["omp-over"]["term"].is_null(), "{}", rows["omp-over"]);
}

/// With `[terminal]` off the daemon makes no runner call at all.
#[tokio::test]
async fn with_the_terminal_tier_off_no_runner_call_is_made() {
    let s = boot(false, 0).await;
    s.fake.attests(&[("tomp0001", 101, "omp", "omp-off")]);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(s.fake.calls(), 0);
    assert!(live_rows(s.addr).await.is_empty());
}

/// Post what an extension says again to a daemon that has restarted.
async fn resend(
    addr: std::net::SocketAddr,
    sid: &str,
    event: &str,
    ago: i64,
    pid: i64,
    detail: Value,
) -> Value {
    let at = chrono::Utc::now() - chrono::Duration::seconds(ago);
    let body = json!({
        "v": 1, "session_id": sid, "harness": "omp", "event": "resend", "resent_event": event,
        "at": at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "cwd": "/work/proj", "pid": pid, "detail": detail,
    });
    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/api/sessions/beat"))
        .header("Origin", BEAT_ORIGIN)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    resp.json().await.unwrap()
}

fn silent_secs(row: &Value) -> i64 {
    chrono::Utc::now().timestamp() - row["since_unix"].as_i64().unwrap()
}

/// Without a terminal nobody attests the session: it says itself how it
/// stands, with the time it had, and the event says that it is not news.
#[tokio::test]
async fn a_session_outside_a_terminal_is_known_again_when_it_says_how_it_stands() {
    let s = boot(false, 0).await;
    let (stop, task) = listen(s.addr);
    let agents = json!({"background": {"agent": 13}, "background_known": true});
    let r = resend(s.addr, "omp-waits", "turn_end", 1_800, 201, agents.clone()).await;
    assert_eq!(r["applied"], true, "{r}");
    resend(s.addr, "omp-long", "turn_end", 7_200, 202, agents).await;
    let question =
        json!({"tool": "ask", "request": {"kind": "question", "question": "Which one?"}});
    resend(s.addr, "omp-asks", "blocked", 600, 203, question).await;
    let rows = live_rows(s.addr).await;
    let waits = &rows["omp-waits"];
    assert_eq!(waits["state"], "waiting", "{waits}");
    assert_eq!(waits["background"]["agent"], 13, "{waits}");
    assert!((1_800..1_860).contains(&silent_secs(waits)), "{waits}");
    // Its agents were told of an hour after the end of that turn.
    assert!(
        rows["omp-long"]["background"].is_null(),
        "{}",
        rows["omp-long"]
    );
    let asks = &rows["omp-asks"];
    assert_eq!(asks["blocked"], true, "{asks}");
    assert!((600..660).contains(&silent_secs(asks)), "{asks}");

    // Said a second time, and said late: nothing changes.
    beat(s.addr, "omp-asks", "omp", "prompt", 203).await;
    let late = resend(s.addr, "omp-asks", "blocked", 600, 203, json!({})).await;
    assert_eq!(late["applied"], false, "{late}");
    assert_ne!(live_rows(s.addr).await["omp-asks"]["blocked"], true);

    tokio::time::sleep(Duration::from_millis(800)).await;
    stop.store(true, Ordering::SeqCst);
    let raw = task.await.unwrap();
    assert_eq!(frames_for(&raw, "omp-waits"), 1, "{raw}");
    assert_eq!(
        frames_for(&raw, "omp-asks"),
        2,
        "resent, then the prompt: {raw}"
    );
    assert_eq!(raw.matches("\"resent\":true").count(), 3, "{raw}");
}

/// The sweep says only that the session is there; the session says the rest.
#[tokio::test]
async fn what_the_session_says_itself_replaces_the_guess_of_the_sweep() {
    let s = boot(true, 0).await;
    s.fake.attests(&[("tomp0001", 101, "omp", "omp-sess-a")]);
    wait_bound(&s, &["omp-sess-a"], 20).await;
    let r = resend(s.addr, "omp-sess-a", "turn_end", 1_800, 101, json!({})).await;
    assert_eq!(r["applied"], true, "{r}");
    let row = live_rows(s.addr).await.remove("omp-sess-a").unwrap();
    assert_eq!(row["term"], "tomp0001", "{row}");
    assert_eq!(row["state"], "waiting", "{row}");
    assert!((1_800..1_860).contains(&silent_secs(&row)), "{row}");
}

/// A start, an end or no event at all cannot be said again.
#[tokio::test]
async fn only_how_a_session_stands_can_be_said_again() {
    let s = boot(false, 0).await;
    for named in [json!("start"), json!("end"), json!("resend"), Value::Null] {
        let body = json!({"v": 1, "session_id": "s", "harness": "omp", "event": "resend",
                          "resent_event": named, "at": "2026-01-01T00:00:00Z"});
        let resp = reqwest::Client::new()
            .post(format!("http://{}/api/sessions/beat", s.addr))
            .header("Origin", BEAT_ORIGIN)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 400, "{named}");
    }
    assert!(live_rows(s.addr).await.is_empty());
}
