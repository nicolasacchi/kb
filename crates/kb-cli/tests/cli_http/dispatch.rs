//! kbt2 DISP12 — `kb dispatch ls|show|wait|watch` end to end.
//!
//! Part one boots the in-process daemon over a hand-seeded ledger and drives
//! the real binary (exit-code table, daemon-rendered text, `--json`). Part
//! two is a fake daemon that speaks just enough HTTP and SSE to pin the
//! follow loops (`wait` re-reading on a frame, `watch` seed-then-diff and the
//! connect-time replay).
use crate::common;

use assert_cmd::Command;
use kb_core::dispatch::{
    Actor, Consent, DispatchLedger, FromKind, Kind, NewRow, OutcomeState, Strength, Target,
};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn session(id: &str, harness: &str) -> Actor {
    Actor {
        kind: FromKind::Session,
        id: id.into(),
        harness: harness.into(),
        strength: Strength::Claimed,
    }
}

fn operator() -> Actor {
    Actor {
        kind: FromKind::Operator,
        id: "operator".into(),
        harness: String::new(),
        strength: Strength::Operator,
    }
}

fn to(sid: &str, harness: &str) -> Option<Target> {
    Some(Target {
        session_id: Some(sid.into()),
        term_id: None,
        harness: harness.into(),
        cwd_basename: "repo".into(),
    })
}

/// d-1 send s-aa11->s-bb22 (delivered; open) · d-2 outcome delivered ·
/// d-3 reply (replied via d-4) · d-4 outcome replied · d-5 send operator-
/// consent (denied via d-6) · d-6 deny · d-7 send expired (d-8) · d-9 send
/// cancelled (d-10) · d-11 send ended (d-12, d-13).
fn seed(paths: &KbPaths) {
    let l = DispatchLedger::open(paths).unwrap();
    let mut n = NewRow::new(100, Kind::Send, session("s-aa11", "claude"));
    n.consent = Consent::Free;
    n.to = to("s-bb22", "omp");
    n.body_raw = Some("hello");
    l.append(n).unwrap();
    let out = |l: &DispatchLedger, at, of: &str, st| {
        let mut o = NewRow::new(at, Kind::Outcome, operator());
        o.of = Some(of.into());
        o.state = Some(st);
        l.append(o).unwrap();
    };
    out(&l, 101, "d-1", OutcomeState::Delivered);
    let mut n = NewRow::new(102, Kind::Reply, session("s-bb22", "omp"));
    n.consent = Consent::Free;
    n.to = to("s-aa11", "claude");
    n.parent = Some("d-1".into());
    n.root = Some("d-1".into());
    n.depth = 1;
    n.body_raw = Some("done");
    l.append(n).unwrap();
    out(&l, 103, "d-3", OutcomeState::Replied);
    let mut n = NewRow::new(104, Kind::Send, session("s-aa11", "claude"));
    n.consent = Consent::Operator;
    n.to = to("s-cc33", "codex");
    n.body_raw = Some("risky");
    l.append(n).unwrap();
    let mut d = NewRow::new(105, Kind::Deny, operator());
    d.of = Some("d-5".into());
    l.append(d).unwrap();
    for (at, outs) in [
        (106, vec![OutcomeState::Expired]),
        (108, vec![OutcomeState::Cancelled]),
        (110, vec![OutcomeState::Delivered, OutcomeState::Ended]),
    ] {
        let mut n = NewRow::new(at, Kind::Send, session("s-ee55", "claude"));
        n.consent = Consent::Free;
        n.to = to("s-ff66", "omp");
        n.body_raw = Some("noise");
        let sent = l.append(n).unwrap();
        for (i, st) in outs.into_iter().enumerate() {
            out(&l, at + 1 + i as i64, &sent.id, st);
        }
    }
}

async fn boot(enabled: bool) -> (tempfile::TempDir, String) {
    boot_with(enabled, false).await
}

/// `extra_pending` appends d-14: an agent's send waiting for the operator.
async fn boot_with(enabled: bool, extra_pending: bool) -> (tempfile::TempDir, String) {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    let daemon_name = format!(
        "cli-dispatch-{}",
        tmp.path().file_name().unwrap().to_string_lossy()
    );
    let mut kb_map = BTreeMap::new();
    kb_map.insert(KbName::new("smoke").unwrap(), common::kb_section(source));
    let mut cfg = common::base_config(&daemon_name, kb_map);
    cfg.dispatch.enabled = Some(enabled);
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    seed(&paths);
    if extra_pending {
        let l = DispatchLedger::open(&paths).unwrap();
        let mut n = NewRow::new(120, Kind::Send, session("s-gg77", "claude"));
        n.consent = Consent::Operator;
        n.to = to("s-hh88", "omp");
        n.body_raw = Some("needs a tap");
        l.append(n).unwrap();
    }
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    tokio::time::sleep(Duration::from_millis(600)).await;
    (tmp, format!("http://{addr}"))
}

fn kb(tmp: &tempfile::TempDir, url: &str, args: &[&str]) -> Command {
    let cache = tmp.path().join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let mut cmd = Command::cargo_bin("kb").unwrap();
    cmd.env("KB_TEST_HTTP_TIMEOUT_SECS", common::http_timeout_secs())
        .env("XDG_CACHE_HOME", &cache)
        .env_remove("KB_SESSION_ID")
        .args(args)
        .args(["--daemon", url]);
    cmd
}

fn run(tmp: &tempfile::TempDir, url: &str, args: &[&str]) -> (i32, String, String) {
    let out = kb(tmp, url, args).output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ls_prints_the_daemons_text_with_actor_harness_session_target_and_state() {
    let (tmp, url) = boot(true).await;
    let (code, out, _) = run(&tmp, &url, &["dispatch", "ls"]);
    assert_eq!(code, 0, "{out}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 6, "six acts: {out}");
    assert!(lines[0].starts_with("d-11 "), "newest first: {out}");
    let d1 = lines.iter().find(|l| l.starts_with("d-1 ")).unwrap();
    for want in [
        "claimed",
        "claude",
        "s-aa11",
        "omp",
        "s-bb22",
        "(repo)",
        "send",
        "delivered",
    ] {
        assert!(d1.contains(want), "{want} missing from {d1}");
    }
    assert!(!out.contains("verified"));

    // Filters ride the query string.
    let (code, out, _) = run(&tmp, &url, &["dispatch", "ls", "--state", "refused"]);
    assert_eq!(code, 0);
    assert_eq!(out.lines().count(), 1, "{out}");
    assert!(out.contains("refused:denied"), "{out}");
    let (_, out, _) = run(&tmp, &url, &["dispatch", "ls", "--session", "s-aa11"]);
    assert_eq!(out.lines().count(), 3, "d-1, d-3 (to) and d-5: {out}");
    // A bad filter is the daemon's 400, exit 1.
    let (code, _, err) = run(&tmp, &url, &["dispatch", "ls", "--state", "bogus"]);
    assert_eq!(code, 1);
    assert!(err.contains("unknown state"), "{err}");
}

/// DISP31: `ls --pending` is `--state pending-operator` (and conflicts with
/// `--state`); there is no verb that approves or denies.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ls_pending_lists_only_acts_waiting_for_the_operator_and_no_verb_approves() {
    let (tmp, url) = boot_with(true, true).await;
    let (code, out, err) = run(&tmp, &url, &["dispatch", "ls", "--pending"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.lines().count(), 1, "only d-14 waits: {out}");
    assert!(
        out.starts_with("d-14 ") && out.contains("pending-operator"),
        "{out}"
    );
    let (code, _, _) = run(
        &tmp,
        &url,
        &["dispatch", "ls", "--pending", "--state", "queued"],
    );
    assert_ne!(code, 0, "--pending conflicts with --state");
    for verb in ["approve", "deny", "edit"] {
        let (code, _, err) = run(&tmp, &url, &["dispatch", verb, "d-14"]);
        assert_eq!(code, 2, "`kb dispatch {verb}` must be a usage error: {err}");
    }
    // Nothing above approved it.
    let (_, out, _) = run(&tmp, &url, &["dispatch", "ls", "--pending"]);
    assert_eq!(out.lines().count(), 1, "{out}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ls_paginates_with_a_printed_cursor_and_json_is_verbatim() {
    let (tmp, url) = boot(true).await;
    let (code, out, err) = run(&tmp, &url, &["dispatch", "ls", "--limit", "2"]);
    assert_eq!(code, 0);
    assert_eq!(out.lines().count(), 2);
    assert!(err.contains("kb dispatch ls --cursor"), "{err}");
    let (_, out, _) = run(&tmp, &url, &["dispatch", "ls", "--limit", "2", "--json"]);
    let v: Value = serde_json::from_str(&out).expect("json");
    assert_eq!(v["items"].as_array().unwrap().len(), 2);
    assert!(v["next_cursor"].is_u64());
    assert_eq!(v["items"][0]["actor"]["label"], "claimed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn show_prints_the_act_its_thread_and_children_and_exits_2_on_unknown() {
    let (tmp, url) = boot(true).await;
    let (code, out, _) = run(&tmp, &url, &["dispatch", "show", "d-1"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.starts_with("d-1 claimed claude session s-aa11"),
        "{out}"
    );
    assert!(out.contains("outcome delivered"), "the thread: {out}");
    assert!(out.contains("child d-3"), "the child: {out}");
    let (code, out, _) = run(&tmp, &url, &["dispatch", "show", "d-1", "--json"]);
    assert_eq!(code, 0);
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["state"], "delivered");
    let (code, _, err) = run(&tmp, &url, &["dispatch", "show", "d-404"]);
    assert_eq!(code, 2, "{err}");
    let (code, out, _) = run(&tmp, &url, &["dispatch", "show", "d-404", "--json"]);
    assert_eq!(code, 2);
    assert_eq!(serde_json::from_str::<Value>(&out).unwrap()["exit"], 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wait_exit_codes_replied_0_open_4_unknown_2_and_5_for_every_gone_state() {
    let (tmp, url) = boot(true).await;
    // d-3 is replied: 0.
    let (code, out, _) = run(&tmp, &url, &["dispatch", "wait", "d-3", "--timeout", "5"]);
    assert_eq!(code, 0, "{out}");
    let (_, out, _) = run(
        &tmp,
        &url,
        &["dispatch", "wait", "d-3", "--timeout", "5", "--json"],
    );
    assert_eq!(
        serde_json::from_str::<Value>(&out).unwrap(),
        json!({"id": "d-3", "state": "replied", "reason": null, "exit": 0})
    );
    // refused / expired / cancelled / ended: 5.
    for (id, state) in [
        ("d-5", "refused:denied"),
        ("d-7", "expired"),
        ("d-9", "cancelled"),
        ("d-11", "ended"),
    ] {
        let (code, out, _) = run(
            &tmp,
            &url,
            &["dispatch", "wait", id, "--timeout", "5", "--json"],
        );
        assert_eq!(code, 5, "{id}: {out}");
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["state"], state, "{id}");
        assert_eq!(v["exit"], 5);
    }
    // d-1 stays delivered (open): 4 at the timeout, with the state named.
    let (code, out, err) = run(&tmp, &url, &["dispatch", "wait", "d-1", "--timeout", "1"]);
    assert_eq!(code, 4, "{out} {err}");
    assert!(err.contains("still open (delivered)"), "{err}");
    let (_, out, _) = run(
        &tmp,
        &url,
        &["dispatch", "wait", "d-1", "--timeout", "1", "--json"],
    );
    assert_eq!(
        serde_json::from_str::<Value>(&out).unwrap(),
        json!({"id": "d-1", "state": "delivered", "reason": "timeout", "exit": 4})
    );
    // Unknown id: 2.
    let (code, _, _) = run(&tmp, &url, &["dispatch", "wait", "d-404", "--timeout", "5"]);
    assert_eq!(code, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_disabled_daemon_is_an_honest_error_exit_1() {
    let (tmp, url) = boot(false).await;
    for args in [
        vec!["dispatch", "ls"],
        vec!["dispatch", "show", "d-1"],
        vec!["dispatch", "wait", "d-1", "--timeout", "1"],
    ] {
        let (code, _, err) = run(&tmp, &url, &args);
        assert_eq!(code, 1, "{args:?}: {err}");
        assert!(err.contains("not enabled"), "{args:?}: {err}");
    }
}

// ---------------------------------------------------------------------------
// A fake daemon for the follow loops.
// ---------------------------------------------------------------------------

struct Fake {
    url: String,
    list_hits: Arc<AtomicUsize>,
    show_hits: Arc<AtomicUsize>,
}

fn item(id: &str, state: &str) -> Value {
    json!({"id": id, "state": state, "seq": 1,
           "text": format!("{id} claimed claude session s-aa11 -> omp session s-bb22 (repo) send {state}")})
}

fn frame(id: &str) -> String {
    let payload = json!({"v": 1, "payload": {"seq": 1, "id": id, "root": "d-1", "state": "x"}});
    format!("id: 1\nevent: dispatch.updated\ndata: {payload}\n\n")
}

/// `list` decides the `/api/dispatch` body from the hit number (1-based);
/// `show` the `/api/dispatch/d-1` body. The SSE route sends a replay frame
/// immediately and a second one after `second_frame_ms`.
async fn fake(
    list: impl Fn(usize) -> Value + Send + Sync + 'static,
    show: impl Fn(usize) -> Value + Send + Sync + 'static,
    second_frame_ms: u64,
) -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let list_hits = Arc::new(AtomicUsize::new(0));
    let show_hits = Arc::new(AtomicUsize::new(0));
    let (lh, sh) = (list_hits.clone(), show_hits.clone());
    let list = Arc::new(list);
    let show = Arc::new(show);
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let (lh, sh, list, show) = (lh.clone(), sh.clone(), list.clone(), show.clone());
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                let line = head.lines().next().unwrap_or("").to_string();
                let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
                let json_resp = |body: Value| {
                    let b = body.to_string();
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{b}",
                        b.len()
                    )
                };
                if path.starts_with("/api/events") {
                    let _ = sock
                        .write_all(
                            b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\n\r\n",
                        )
                        .await;
                    let _ = sock.write_all(frame("d-1").as_bytes()).await;
                    tokio::time::sleep(Duration::from_millis(second_frame_ms)).await;
                    let _ = sock.write_all(frame("d-2").as_bytes()).await;
                    tokio::time::sleep(Duration::from_secs(20)).await;
                    return;
                }
                let resp = if path.starts_with("/api/dispatch/") {
                    json_resp(show(sh.fetch_add(1, Ordering::SeqCst) + 1))
                } else if path.starts_with("/api/dispatch") {
                    json_resp(list(lh.fetch_add(1, Ordering::SeqCst) + 1))
                } else {
                    json_resp(json!({}))
                };
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    Fake {
        url,
        list_hits,
        show_hits,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wait_follows_the_sse_frame_and_exits_0_when_the_act_is_replied() {
    let tmp = tempfile::tempdir().unwrap();
    // Seed read: open. The replay frame is for d-1 too, so the first re-read
    // still sees queued; the second frame's re-read sees replied.
    let fake = fake(
        |_| json!({"items": [], "next_cursor": null}),
        |n| {
            let mut v = item("d-1", if n >= 3 { "replied" } else { "queued" });
            v["root"] = json!("d-1");
            v["thread"] = json!([]);
            v
        },
        600,
    )
    .await;
    let (code, out, err) = run(
        &tmp,
        &fake.url,
        &["dispatch", "wait", "d-1", "--timeout", "15"],
    );
    assert_eq!(code, 0, "{out} {err}");
    assert!(
        fake.show_hits.load(Ordering::SeqCst) >= 3,
        "seed + replay + live frame"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_seeds_silently_ignores_the_replay_and_prints_only_new_and_changed() {
    let tmp = tempfile::tempdir().unwrap();
    // Reads 1..=3 (seed, the drain after connect, the replay frame) all see
    // d-1 queued. The read after the second, live frame sees d-1 delivered
    // and a new d-2.
    let fake = fake(
        |n| {
            if n <= 3 {
                json!({"items": [item("d-1", "queued")], "next_cursor": null})
            } else {
                json!({"items": [item("d-2", "queued"), item("d-1", "delivered")], "next_cursor": null})
            }
        },
        |_| json!({}),
        700,
    )
    .await;
    let (code, out, err) = run(&tmp, &fake.url, &["dispatch", "watch", "--timeout", "4"]);
    assert_eq!(code, 0, "{err}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 2, "only the change and the new act: {out}");
    assert!(
        lines[0].starts_with("d-1 ") && lines[0].ends_with("delivered"),
        "{out}"
    );
    assert!(
        lines[1].starts_with("d-2 ") && lines[1].ends_with("queued"),
        "{out}"
    );
    assert!(
        !out.contains("d-1 claimed claude session s-aa11 -> omp session s-bb22 (repo) send queued"),
        "the seeded state is never printed: {out}"
    );
    assert!(fake.list_hits.load(Ordering::SeqCst) >= 4);
}

// ---------------------------------------------------------------------------
// kbt2 DISP22 — `kb dispatch new`. A fake daemon captures the POST; the real
// in-process daemon answers the end-to-end cases.
// ---------------------------------------------------------------------------

struct PostFake {
    url: String,
    bodies: Arc<std::sync::Mutex<Vec<Value>>>,
}

/// Read one HTTP request (headers + Content-Length body) off `sock`.
async fn read_request(sock: &mut tokio::net::TcpStream) -> (String, String) {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = sock.read(&mut chunk).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
            let len = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if buf.len() >= end + 4 + len {
                break;
            }
        }
    }
    let end = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .unwrap_or(buf.len());
    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
    let body = String::from_utf8_lossy(&buf[(end + 4).min(buf.len())..]).into_owned();
    (head, body)
}

/// `POST /api/dispatch` answers `status` with `reply`; every other request
/// is a bare 200 (the CLI's daemon probe).
async fn post_fake(status: u16, reply: String) -> PostFake {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let bodies = Arc::new(std::sync::Mutex::new(Vec::new()));
    let b2 = bodies.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let (b2, reply) = (b2.clone(), reply.clone());
            tokio::spawn(async move {
                let (head, body) = read_request(&mut sock).await;
                let first = head.lines().next().unwrap_or("").to_string();
                let resp = if first.starts_with("POST /api/dispatch ") {
                    b2.lock()
                        .unwrap()
                        .push(serde_json::from_str(&body).unwrap_or(Value::Null));
                    format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                        reply.len()
                    )
                } else {
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}".to_string()
                };
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    PostFake { url, bodies }
}

const ACCEPTED: &str = r#"{"id":"d-7","state":"queued","text":"d-7 claimed claude session sess-9 -> omp new session (proj) start queued\nwait: kb dispatch wait d-7"}"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_posts_a_typed_start_and_prints_the_daemons_text() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = post_fake(202, ACCEPTED.to_string()).await;
    let out = kb(
        &tmp,
        &fake.url,
        &[
            "dispatch",
            "new",
            "--cwd",
            "/work/proj",
            "--harness",
            "omp",
            "say",
            "hi",
            "there",
        ],
    )
    .env("KB_SESSION_ID", "sess-9")
    .output()
    .unwrap();
    assert_eq!(out.status.code(), Some(0), "{:?}", out);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(
        stdout,
        "d-7 claimed claude session sess-9 -> omp new session (proj) start queued\nwait: kb dispatch wait d-7\n",
        "the daemon's text, verbatim"
    );
    let bodies = fake.bodies.lock().unwrap().clone();
    assert_eq!(
        bodies,
        vec![json!({
            "kind": "start", "harness": "omp", "cwd": "/work/proj",
            "prompt": "say hi there", "session_id": "sess-9",
        })]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_reads_the_prompt_from_stdin_and_forwards_the_parent() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = post_fake(202, ACCEPTED.to_string()).await;
    let out = kb(
        &tmp,
        &fake.url,
        &[
            "dispatch",
            "new",
            "--cwd",
            "/work/proj",
            "--harness",
            "claude",
            "--parent-session",
            "sess-0",
            "-",
        ],
    )
    .write_stdin("line one\nline two\n")
    .output()
    .unwrap();
    assert_eq!(out.status.code(), Some(0), "{:?}", out);
    let bodies = fake.bodies.lock().unwrap().clone();
    assert_eq!(
        bodies,
        vec![json!({
            "kind": "start", "harness": "claude", "cwd": "/work/proj",
            "prompt": "line one\nline two\n", "parent_session": "sess-0",
        })],
        "no KB_SESSION_ID: no claimed sender is invented"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_json_prints_the_body_and_a_bad_harness_is_a_usage_error() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = post_fake(202, ACCEPTED.to_string()).await;
    let (code, out, _) = run(
        &tmp,
        &fake.url,
        &[
            "dispatch",
            "new",
            "--cwd",
            "/w",
            "--harness",
            "omp",
            "--json",
            "go",
        ],
    );
    assert_eq!(code, 0);
    let v: Value = serde_json::from_str(&out).expect("json");
    assert_eq!(v["id"], "d-7");
    assert_eq!(v["state"], "queued");
    let before = fake.bodies.lock().unwrap().len();
    let (code, _, err) = run(
        &tmp,
        &fake.url,
        &["dispatch", "new", "--cwd", "/w", "--harness", "codex", "go"],
    );
    assert_ne!(code, 0, "{err}");
    assert_eq!(
        fake.bodies.lock().unwrap().len(),
        before,
        "refused by clap before any request"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_exit_codes_refusals_are_3_and_errors_are_1() {
    let tmp = tempfile::tempdir().unwrap();
    for (status, want, urn) in [
        (429, 3, "rate-cap"),
        (409, 3, "target-blocked"),
        (503, 3, "dispatch-paused"),
        (400, 1, "bad-request"),
        (500, 1, "dispatch-failed"),
    ] {
        let reply = json!({
            "type": format!("urn:kb:errors:{urn}"), "status": status,
            "detail": format!("d-3 refused: {urn}"),
        })
        .to_string();
        let fake = post_fake(status, reply).await;
        let (code, out, err) = run(
            &tmp,
            &fake.url,
            &["dispatch", "new", "--cwd", "/w", "--harness", "omp", "go"],
        );
        assert_eq!(code, want, "{status}: {out} {err}");
        assert!(err.contains(urn), "{status}: the detail is shown: {err}");
        assert!(out.is_empty(), "{status}: nothing on stdout: {out}");
    }
    // An empty 404: the tier is off.
    let fake = post_fake(404, String::new()).await;
    let (code, _, err) = run(
        &tmp,
        &fake.url,
        &["dispatch", "new", "--cwd", "/w", "--harness", "omp", "go"],
    );
    assert_eq!(code, 1);
    assert!(err.contains("not enabled"), "{err}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_against_the_real_daemon_records_a_refused_act_and_exits_3() {
    // The seeded daemon has `[dispatch]` on and `[terminal]` off: the act is
    // recorded (ledger first), then refused with a named reason.
    let (tmp, url) = boot(true).await;
    let (code, out, err) = run(
        &tmp,
        &url,
        &[
            "dispatch",
            "new",
            "--cwd",
            "/work/proj",
            "--harness",
            "omp",
            "hello",
        ],
    );
    assert_eq!(code, 3, "{out} {err}");
    assert!(err.contains("terminal-disabled"), "{err}");
    let (_, ls, _) = run(&tmp, &url, &["dispatch", "ls", "--kind", "start", "--json"]);
    let v: Value = serde_json::from_str(&ls).unwrap();
    let newest = &v["items"][0];
    assert_eq!(newest["kind"], "start");
    assert_eq!(newest["state"], "refused:terminal-disabled");
    assert_eq!(newest["actor"]["label"], "claimed", "never operator");
    assert_eq!(newest["actor"]["kind"], "unknown", "no KB_SESSION_ID");
    // A disabled daemon is an honest error.
    let (tmp2, url2) = boot(false).await;
    let (code, _, err) = run(
        &tmp2,
        &url2,
        &["dispatch", "new", "--cwd", "/w", "--harness", "omp", "go"],
    );
    assert_eq!(code, 1);
    assert!(err.contains("not enabled"), "{err}");
}

// ------------------------------------------------------------ DISP23

const SENT: &str = r#"{"id":"d-9","state":"delivered","text":"d-9 claimed claude session sess-9 -> claude session child-1 (proj) send delivered\nwait: kb dispatch wait d-9"}"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn send_stop_and_reply_post_typed_bodies_and_print_the_daemons_text() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = post_fake(202, SENT.to_string()).await;
    let want_text = "d-9 claimed claude session sess-9 -> claude session child-1 (proj) send delivered\nwait: kb dispatch wait d-9\n";
    for args in [
        vec!["dispatch", "send", "d-1", "hello", "child"],
        vec!["dispatch", "stop", "d-4"],
        vec!["dispatch", "reply", "d-2", "all", "done"],
    ] {
        let out = kb(&tmp, &fake.url, &args)
            .env("KB_SESSION_ID", "sess-9")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{args:?}: {out:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            want_text,
            "the daemon's text, verbatim"
        );
    }
    assert_eq!(
        fake.bodies.lock().unwrap().clone(),
        vec![
            json!({"kind": "send", "to": "d-1", "text": "hello child", "session_id": "sess-9"}),
            json!({"kind": "stop", "of": "d-4", "session_id": "sess-9"}),
            json!({"kind": "reply", "of": "d-2", "text": "all done", "session_id": "sess-9"}),
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn send_and_reply_read_stdin_normalise_line_ends_and_invent_no_sender() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = post_fake(202, SENT.to_string()).await;
    for (verb, id) in [("send", "child-1"), ("reply", "d-2")] {
        let out = kb(&tmp, &fake.url, &["dispatch", verb, id, "-"])
            .write_stdin("line one\r\nline two\rend\n")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{verb}: {out:?}");
    }
    assert_eq!(
        fake.bodies.lock().unwrap().clone(),
        vec![
            json!({"kind": "send", "to": "child-1", "text": "line one\nline two\nend\n"}),
            json!({"kind": "reply", "of": "d-2", "text": "line one\nline two\nend\n"}),
        ],
        "no KB_SESSION_ID: no claimed sender"
    );
    // --json prints the body verbatim.
    let (code, out, _) = run(
        &tmp,
        &fake.url,
        &["dispatch", "send", "child-1", "hi", "--json"],
    );
    assert_eq!(code, 0);
    assert_eq!(serde_json::from_str::<Value>(&out).unwrap()["id"], "d-9");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn send_stop_and_reply_exit_codes() {
    let tmp = tempfile::tempdir().unwrap();
    for (status, urn, want) in [
        (409, "cycle", 3),
        (409, "duplicate", 3),
        (409, "target-blocked", 3),
        (409, "hands-off", 3),
        (409, "not-in-kb-term", 3),
        (429, "rate-cap", 3),
        (503, "dispatch-paused", 3),
        (404, "unknown-target", 3),
        (404, "dispatch-unknown", 2),
        (400, "bad-request", 1),
        (500, "dispatch-failed", 1),
    ] {
        let reply = json!({
            "type": format!("urn:kb:errors:{urn}"), "status": status,
            "detail": format!("d-3 refused: {urn}"),
        })
        .to_string();
        for args in [
            vec!["dispatch", "send", "child-1", "hi"],
            vec!["dispatch", "stop", "d-3"],
            vec!["dispatch", "reply", "d-3", "hi"],
        ] {
            let fake = post_fake(status, reply.clone()).await;
            let (code, out, err) = run(&tmp, &fake.url, &args);
            assert_eq!(code, want, "{status} {urn} {args:?}: {out} {err}");
            assert!(err.contains(urn), "the detail is shown: {err}");
            assert!(out.is_empty(), "nothing on stdout: {out}");
        }
    }
    // An empty 404 is the tier being off.
    let fake = post_fake(404, String::new()).await;
    let (code, _, err) = run(&tmp, &fake.url, &["dispatch", "send", "child-1", "hi"]);
    assert_eq!(code, 1);
    assert!(err.contains("not enabled"), "{err}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wait_until_exit_codes_reached_0_timeout_4_refused_3_gone_5_unknown_2() {
    let (tmp, url) = boot(true).await;
    let wait = |id: &str, until: &str| {
        run(
            &tmp,
            &url,
            &["dispatch", "wait", id, "--until", until, "--timeout", "1"],
        )
    };
    // d-1 is delivered: delivered is reached, seen and replied never are.
    assert_eq!(wait("d-1", "delivered").0, 0);
    let (code, _, err) = wait("d-1", "seen");
    assert_eq!(code, 4, "{err}");
    assert!(err.contains("still open (delivered)"), "{err}");
    assert_eq!(wait("d-1", "replied").0, 4);
    assert_eq!(wait("d-1", "terminal").0, 4);
    // d-3 is replied: every target is reached.
    for until in ["delivered", "seen", "replied", "terminal"] {
        assert_eq!(wait("d-3", until).0, 0, "{until}");
    }
    // d-5 is refused:denied: 3 whatever was asked for.
    for until in ["delivered", "seen", "replied", "terminal"] {
        let (code, out, err) = wait("d-5", until);
        assert_eq!(code, 3, "{until}: {out} {err}");
        assert!(err.contains("refused:denied"), "{err}");
    }
    let (code, out, _) = run(
        &tmp,
        &url,
        &[
            "dispatch",
            "wait",
            "d-5",
            "--until",
            "delivered",
            "--timeout",
            "1",
            "--json",
        ],
    );
    assert_eq!(code, 3);
    assert_eq!(
        serde_json::from_str::<Value>(&out).unwrap(),
        json!({"id": "d-5", "state": "refused:denied", "reason": "denied", "exit": 3})
    );
    // expired / cancelled / ended: 5.
    for id in ["d-7", "d-9", "d-11"] {
        assert_eq!(wait(id, "delivered").0, 5, "{id}");
    }
    assert_eq!(wait("d-404", "delivered").0, 2);
    // Without --until the table is unchanged: refused is 5.
    let (code, _, _) = run(&tmp, &url, &["dispatch", "wait", "d-5", "--timeout", "1"]);
    assert_eq!(code, 5);
    // A bad --until is a usage error before any request.
    let (code, _, _) = run(&tmp, &url, &["dispatch", "wait", "d-1", "--until", "soon"]);
    assert_ne!(code, 0);
}

// ---------------------------------------------------------------------------
// DISP35: claim / report (the omp extension's seam)
// ---------------------------------------------------------------------------

struct SeamFake {
    url: String,
    /// `(request line, body)` of every `POST /api/dispatch/<id>/<verb>`.
    seen: Arc<std::sync::Mutex<Vec<(String, Value)>>>,
}

/// Answers `POST /api/dispatch/{id}/claim|report` with `status`/`reply`;
/// every other request is a bare 200 (the CLI's daemon probe).
async fn seam_fake(status: u16, reply: String) -> SeamFake {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let s2 = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let (s2, reply) = (s2.clone(), reply.clone());
            tokio::spawn(async move {
                let (head, body) = read_request(&mut sock).await;
                let first = head.lines().next().unwrap_or("").to_string();
                let resp = if first.starts_with("POST /api/dispatch/") {
                    let line = first.trim_end_matches(" HTTP/1.1").to_string();
                    s2.lock()
                        .unwrap()
                        .push((line, serde_json::from_str(&body).unwrap_or(Value::Null)));
                    format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                        reply.len()
                    )
                } else {
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}".to_string()
                };
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    SeamFake { url, seen }
}

const CLAIMED: &str = r#"{"id":"d-3","text":"[kb-dispatch d-3 from operator]\nhello omp"}"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claim_posts_the_session_and_prints_only_the_composed_text() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = seam_fake(200, CLAIMED.to_string()).await;
    let (code, out, err) = run(
        &tmp,
        &fake.url,
        &["dispatch", "claim", "d-3", "--session", "s-9"],
    );
    assert_eq!(code, 0, "{err}");
    assert_eq!(out, "[kb-dispatch d-3 from operator]\nhello omp\n");
    // --json prints the answer, nothing invented.
    let (code, out, _) = run(
        &tmp,
        &fake.url,
        &["dispatch", "claim", "d-3", "--session", "s-9", "--json"],
    );
    assert_eq!(code, 0);
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["id"], "d-3");
    assert_eq!(v["text"], "[kb-dispatch d-3 from operator]\nhello omp");
    // The identity is the explicit --session, never KB_SESSION_ID.
    let out = kb(
        &tmp,
        &fake.url,
        &["dispatch", "claim", "d-3", "--session", "s-9"],
    )
    .env("KB_SESSION_ID", "someone-else")
    .output()
    .unwrap();
    assert_eq!(out.status.code(), Some(0));
    for (line, body) in fake.seen.lock().unwrap().iter() {
        assert_eq!(line, "POST /api/dispatch/d-3/claim");
        assert_eq!(body, &json!({"session_id": "s-9"}));
    }
    assert_eq!(fake.seen.lock().unwrap().len(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn report_posts_the_outcome_and_the_closed_reason() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = seam_fake(200, r#"{"id":"d-3","state":"delivered"}"#.to_string()).await;
    let (code, out, err) = run(
        &tmp,
        &fake.url,
        &[
            "dispatch",
            "report",
            "d-3",
            "--session",
            "s-9",
            "--outcome",
            "delivered",
        ],
    );
    assert_eq!(code, 0, "{err}");
    assert_eq!(out, "delivered\n");
    let (code, _, _) = run(
        &tmp,
        &fake.url,
        &[
            "dispatch",
            "report",
            "d-3",
            "--session",
            "s-9",
            "--outcome",
            "failed",
            "--reason",
            "send-error",
            "--json",
        ],
    );
    assert_eq!(code, 0);
    assert_eq!(
        fake.seen.lock().unwrap().clone(),
        vec![
            (
                "POST /api/dispatch/d-3/report".to_string(),
                json!({"session_id": "s-9", "outcome": "delivered"})
            ),
            (
                "POST /api/dispatch/d-3/report".to_string(),
                json!({"session_id": "s-9", "outcome": "failed", "reason": "send-error"})
            ),
        ]
    );
    // A bad outcome and a missing --session are usage errors before any request.
    let before = fake.seen.lock().unwrap().len();
    for args in [
        vec![
            "dispatch",
            "report",
            "d-3",
            "--session",
            "s-9",
            "--outcome",
            "seen",
        ],
        vec!["dispatch", "report", "d-3", "--outcome", "delivered"],
        vec!["dispatch", "claim", "d-3"],
    ] {
        let (code, _, _) = run(&tmp, &fake.url, &args);
        assert_eq!(code, 2, "{args:?}");
    }
    assert_eq!(fake.seen.lock().unwrap().len(), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claim_and_report_exit_codes_refused_3_unknown_2_error_1() {
    let tmp = tempfile::tempdir().unwrap();
    for (status, urn, want) in [
        (409, "claim-refused", 3),
        (409, "bound-to-kb-term", 3),
        (409, "hands-off", 3),
        (403, "not-target", 3),
        (403, "not-claimer", 3),
        (403, "loopback-only", 3),
        (429, "rate-cap", 3),
        (503, "dispatch-paused", 3),
        (404, "dispatch-unknown", 2),
        (400, "bad-request", 1),
        (500, "dispatch-failed", 1),
    ] {
        let reply = json!({
            "type": format!("urn:kb:errors:{urn}"), "status": status,
            "detail": format!("d-3 refused: {urn}"),
        })
        .to_string();
        for args in [
            vec!["dispatch", "claim", "d-3", "--session", "s-9"],
            vec![
                "dispatch",
                "report",
                "d-3",
                "--session",
                "s-9",
                "--outcome",
                "delivered",
            ],
        ] {
            let fake = seam_fake(status, reply.clone()).await;
            let (code, out, err) = run(&tmp, &fake.url, &args);
            assert_eq!(code, want, "{status} {urn} {args:?}: {out} {err}");
            assert!(err.contains(urn), "the detail is shown: {err}");
            assert!(out.is_empty(), "nothing on stdout: {out}");
        }
    }
    // An empty 404 is the tier being off.
    let fake = seam_fake(404, String::new()).await;
    let (code, _, err) = run(
        &tmp,
        &fake.url,
        &["dispatch", "claim", "d-3", "--session", "s-9"],
    );
    assert_eq!(code, 1);
    assert!(err.contains("not enabled"), "{err}");
}

// ---------------------------------------------------------------------------
// DISP36: `kb dispatch ask` (side question by linked fork)
// ---------------------------------------------------------------------------

const ASK_PREFIX: &str = "Side question about this session (answer briefly, change nothing): ";

struct AskCfg {
    ask: (u16, String),
    /// Derived states `GET /api/dispatch/d-7` answers in turn (the last
    /// repeats).
    polls: Vec<&'static str>,
    fork: (u16, String),
    report: (u16, String),
}

struct AskFake {
    url: String,
    /// `(request line, body)` of every POST to the dispatch tier.
    seen: Arc<std::sync::Mutex<Vec<(String, Value)>>>,
}

impl AskFake {
    fn posts(&self, suffix: &str) -> Vec<Value> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|(line, _)| line.ends_with(suffix))
            .map(|(_, b)| b.clone())
            .collect()
    }
}

fn http_reply(status: u16, body: &str) -> String {
    format!(
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

async fn ask_fake(cfg: AskCfg) -> AskFake {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let polled = Arc::new(AtomicUsize::new(0));
    let cfg = Arc::new(cfg);
    let s2 = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let (s2, cfg, polled) = (s2.clone(), cfg.clone(), polled.clone());
            tokio::spawn(async move {
                let (head, body) = read_request(&mut sock).await;
                let first = head.lines().next().unwrap_or("").to_string();
                let line = first.trim_end_matches(" HTTP/1.1").to_string();
                let link = line == "POST /api/sessions/links";
                let resp = if link || line.starts_with("POST /api/dispatch") {
                    s2.lock().unwrap().push((
                        line.clone(),
                        serde_json::from_str(&body).unwrap_or(Value::Null),
                    ));
                    let (st, b) = if line.ends_with("/fork-report") {
                        &cfg.report
                    } else if line.ends_with("/fork") {
                        &cfg.fork
                    } else {
                        &cfg.ask
                    };
                    http_reply(*st, b)
                } else if line == "GET /api/dispatch/d-7" {
                    let n = polled.fetch_add(1, Ordering::SeqCst);
                    let st = cfg.polls[n.min(cfg.polls.len() - 1)];
                    http_reply(200, &json!({"id": "d-7", "state": st}).to_string())
                } else {
                    http_reply(200, "{}")
                };
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    AskFake { url, seen }
}

const ASK_ACCEPTED: &str = r#"{"id":"d-7","state":"queued","text":"d-7 ... ask queued"}"#;
const ASK_PENDING: &str =
    r#"{"id":"d-7","state":"pending-operator","text":"d-7 ... ask pending-operator"}"#;

fn fork_answer(harness: &str, cwd: &std::path::Path) -> (u16, String) {
    (
        200,
        json!({
            "id": "d-7", "harness": harness, "resume_id": "child-1",
            "cwd": cwd.to_str().unwrap(), "to_session": "child-1",
        })
        .to_string(),
    )
}

fn happy(dir: &std::path::Path, harness: &str) -> AskCfg {
    AskCfg {
        ask: (202, ASK_ACCEPTED.into()),
        polls: vec!["queued"],
        fork: fork_answer(harness, dir),
        report: (200, r#"{"id":"d-7","state":"replied"}"#.into()),
    }
}

/// A stand-in harness binary: records argv (NUL-separated), cwd, env and pid
/// into `$FAKE_DIR`, then sleeps (if `sleep` exists there) or prints
/// `out.txt` and exits with `exit.txt`.
fn fake_harness(dir: &std::path::Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("fake-harness.sh");
    std::fs::write(
        &bin,
        "#!/bin/sh\n\
         d=\"$FAKE_DIR\"\n\
         printf '%s\\0' \"$@\" > \"$d/argv.bin\"\n\
         pwd > \"$d/cwd.txt\"\n\
         env > \"$d/env.txt\"\n\
         echo $$ > \"$d/pid.txt\"\n\
         if [ -f \"$d/sleep\" ]; then exec sleep 60; fi\n\
         cat \"$d/out.txt\"\n\
         exit \"$(cat \"$d/exit.txt\" 2>/dev/null || echo 0)\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

const CLAUDE_OK: &str = r#"{"type":"result","subtype":"success","is_error":false,"result":"ZEBRA","session_id":"fork-9","num_turns":1}"#;

struct AskRun {
    code: i32,
    out: String,
    err: String,
}

/// Run `kb dispatch ask` against `fake`; the harness stand-in prints `out`.
fn run_ask(
    dir: &std::path::Path,
    fake: &AskFake,
    bin_env: &str,
    out: &str,
    args: &[&str],
    stdin: Option<&str>,
) -> AskRun {
    // A `no-bin` marker points the override at a program that is not there.
    let bin = if dir.join("no-bin").exists() {
        std::path::PathBuf::from("/nonexistent/harness")
    } else {
        fake_harness(dir)
    };
    std::fs::write(dir.join("out.txt"), out).unwrap();
    let cache = dir.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let mut cmd = Command::cargo_bin("kb").unwrap();
    cmd.env("KB_TEST_HTTP_TIMEOUT_SECS", common::http_timeout_secs())
        .env("XDG_CACHE_HOME", &cache)
        .env("FAKE_DIR", dir)
        .env(bin_env, &bin)
        .env("KB_SESSION_ID", "parent-1")
        .env_remove("KB_TERM_ID")
        .env("CLAUDE_CODE_SESSION_ID", "parent-claude-id")
        .args(["dispatch", "--daemon", &fake.url])
        .args(args);
    if dir.join("in-terminal").exists() {
        cmd.env("KB_TERM_ID", "abcd1234");
    }
    if let Some(s) = stdin {
        cmd.write_stdin(s);
    }
    let o = cmd.output().unwrap();
    AskRun {
        code: o.status.code().unwrap_or(-1),
        out: String::from_utf8_lossy(&o.stdout).into_owned(),
        err: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

fn argv_of(dir: &std::path::Path) -> Vec<String> {
    let raw = std::fs::read(dir.join("argv.bin")).unwrap();
    let mut v: Vec<String> = raw
        .split(|b| *b == 0)
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();
    v.pop();
    v
}

/// The id `ask` chose for the copy: a lowercase uuid.
fn new_id_of(dir: &std::path::Path) -> String {
    let argv = argv_of(dir);
    let at = argv.iter().position(|a| a == "--session-id").unwrap();
    let id = argv[at + 1].clone();
    assert_eq!(id.len(), 36, "{id}");
    assert_eq!(id, id.to_lowercase());
    id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ask_runs_the_observed_claude_fork_locally_and_reports_the_answer() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let fake = ask_fake(happy(cwd.path(), "claude")).await;
    let r = run_ask(
        dir.path(),
        &fake,
        "KB_DISPATCH_CLAUDE_BIN",
        CLAUDE_OK,
        &["ask", "child-1", "what", "fact", "did", "I", "tell", "you?"],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(r.out, "ZEBRA\n");
    assert!(r.err.contains("fork session fork-9"), "{}", r.err);
    // Exactly the observed flags, in order; the question is one prefixed arg.
    assert_eq!(
        argv_of(dir.path()),
        vec![
            "-p".to_string(),
            format!("{ASK_PREFIX}what fact did I tell you?"),
            "--resume".into(),
            "child-1".into(),
            "--fork-session".into(),
            "--session-id".into(),
            new_id_of(dir.path()),
            "--output-format".into(),
            "json".into(),
            "--permission-mode".into(),
            "dontAsk".into(),
            "--max-turns".into(),
            "3".into(),
        ]
    );
    // Run in the target's directory, never as the asker.
    let ran_in = std::fs::read_to_string(dir.path().join("cwd.txt")).unwrap();
    assert_eq!(
        std::fs::canonicalize(ran_in.trim()).unwrap(),
        std::fs::canonicalize(cwd.path()).unwrap()
    );
    let env = std::fs::read_to_string(dir.path().join("env.txt")).unwrap();
    assert!(!env.contains("KB_SESSION_ID"), "{env}");
    assert!(!env.contains("CLAUDE_CODE_SESSION_ID"), "{env}");
    // The three posts: the ask, the begin, the report.
    assert_eq!(
        fake.posts("/api/dispatch"),
        vec![json!({
            "kind": "ask", "to": "child-1", "text": "what fact did I tell you?",
            "session_id": "parent-1",
        })]
    );
    assert_eq!(
        fake.posts("/d-7/fork"),
        vec![json!({"session_id": "parent-1"})]
    );
    assert_eq!(
        fake.posts("/d-7/fork-report"),
        vec![json!({
            "session_id": "parent-1", "outcome": "answered", "answer": "ZEBRA",
            "fork_session_id": "fork-9",
        })]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ask_in_a_terminal_tells_the_daemon_the_pair_before_and_after() {
    for (out, ended) in [(CLAUDE_OK, "opened"), ("not json", "failed")] {
        let dir = tempfile::tempdir().unwrap();
        let cwd = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("in-terminal"), "").unwrap();
        let fake = ask_fake(happy(cwd.path(), "claude")).await;
        run_ask(
            dir.path(),
            &fake,
            "KB_DISPATCH_CLAUDE_BIN",
            out,
            &["ask", "child-1", "q"],
            None,
        );
        let step = |state: &str| {
            json!({
                "term": "abcd1234", "session": "parent-1", "request": "ask-d-7",
                "kind": "question", "state": state,
                "from": {"harness": "claude", "session_id": "child-1"},
                "child": {"harness": "claude", "session_id": new_id_of(dir.path())},
            })
        };
        assert_eq!(
            fake.posts("/api/sessions/links"),
            vec![step("planned"), step(ended)]
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hostile_question_runs_as_plain_text_and_nothing_executes() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let marker = cwd.path().join("pwned");
    let q = format!(
        "-- --resume x; $(touch {m}) `touch {m}` \"q\" 'q'\n--fork-session && touch {m}",
        m = marker.display()
    );
    let fake = ask_fake(happy(cwd.path(), "claude")).await;
    // Spelled with `--` so clap treats the leading dashes as text.
    let r = run_ask(
        dir.path(),
        &fake,
        "KB_DISPATCH_CLAUDE_BIN",
        CLAUDE_OK,
        &["ask", "child-1", "--", &q],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let argv = argv_of(dir.path());
    assert_eq!(argv.len(), 13, "{argv:?}");
    assert_eq!(argv[1], format!("{ASK_PREFIX}{q}"));
    assert_eq!(
        argv[2..],
        [
            "--resume",
            "child-1",
            "--fork-session",
            "--session-id",
            new_id_of(dir.path()).as_str(),
            "--output-format",
            "json",
            "--permission-mode",
            "dontAsk",
            "--max-turns",
            "3"
        ]
    );
    assert!(!marker.exists(), "the question was run as a shell fragment");
    assert_eq!(fake.posts("/api/dispatch")[0]["text"], q.as_str());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ask_reads_stdin_clamps_the_bounds_and_json_is_one_object() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let fake = ask_fake(happy(cwd.path(), "claude")).await;
    let r = run_ask(
        dir.path(),
        &fake,
        "KB_DISPATCH_CLAUDE_BIN",
        CLAUDE_OK,
        &["ask", "child-1", "--max-turns", "99", "--json", "-"],
        Some("line one\r\nline two"),
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(fake.posts("/api/dispatch")[0]["text"], "line one\nline two");
    assert_eq!(argv_of(dir.path()).last().map(String::as_str), Some("10"));
    let v: Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!(
        v,
        json!({
            "id": "d-7", "fork_session_id": "fork-9", "outcome": "answered",
            "answer": "ZEBRA", "reason": null, "exit": 0,
        })
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ask_runs_the_omp_fork_under_an_id_of_its_own_and_names_it() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let fake = ask_fake(happy(cwd.path(), "omp")).await;
    let r = run_ask(
        dir.path(),
        &fake,
        "KB_DISPATCH_OMP_BIN",
        "FORKED\n",
        &["ask", "child-1", "who", "are", "you?"],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(r.out, "FORKED\n");
    assert_eq!(
        argv_of(dir.path()),
        vec![
            "-p".to_string(),
            "--fork".into(),
            "child-1".into(),
            "--session-id".into(),
            new_id_of(dir.path()),
            format!("{ASK_PREFIX}who are you?"),
        ]
    );
    assert_eq!(
        fake.posts("/d-7/fork-report"),
        vec![json!({
            "session_id": "parent-1", "outcome": "answered", "answer": "FORKED",
            "fork_session_id": new_id_of(dir.path()),
        })]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pending_ask_waits_for_the_tap_and_a_denial_or_expiry_is_exit_3_with_no_fork() {
    // Approved after one poll: the fork runs.
    let dir = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let mut cfg = happy(cwd.path(), "claude");
    cfg.ask = (202, ASK_PENDING.into());
    cfg.polls = vec!["pending-operator", "queued"];
    let fake = ask_fake(cfg).await;
    let r = run_ask(
        dir.path(),
        &fake,
        "KB_DISPATCH_CLAUDE_BIN",
        CLAUDE_OK,
        &["ask", "child-1", "q"],
        None,
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.err.contains("waiting for the operator"), "{}", r.err);
    // DISPFIX2: the wait says what approving costs the operator.
    assert!(
        r.err.contains("costs tokens on the operator's account"),
        "{}",
        r.err
    );
    assert_eq!(r.out, "ZEBRA\n");
    assert_eq!(fake.posts("/d-7/fork").len(), 1);

    // Denied, expired, cancelled: exit 3, no begin, nothing run.
    for gone in ["refused:denied", "expired", "cancelled"] {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = happy(cwd.path(), "claude");
        cfg.ask = (202, ASK_PENDING.into());
        cfg.polls = vec!["pending-operator", gone];
        let fake = ask_fake(cfg).await;
        let r = run_ask(
            dir.path(),
            &fake,
            "KB_DISPATCH_CLAUDE_BIN",
            CLAUDE_OK,
            &["ask", "child-1", "q"],
            None,
        );
        assert_eq!(r.code, 3, "{gone}: {}", r.err);
        assert!(r.err.contains(gone), "{gone}: {}", r.err);
        assert!(r.out.is_empty());
        assert!(fake.posts("/d-7/fork").is_empty(), "{gone}");
        assert!(!dir.path().join("argv.bin").exists(), "{gone}: nothing ran");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ask_refusals_and_errors_map_to_the_documented_exits() {
    let cwd = tempfile::tempdir().unwrap();
    let prob = |urn: &str| {
        json!({"type": format!("urn:kb:errors:{urn}"), "detail": format!("refused: {urn}")})
            .to_string()
    };
    for (status, urn, want) in [
        (409, "ask-unsupported", 3),
        (409, "self-direction", 3),
        (429, "rate-cap", 3),
        (503, "dispatch-paused", 3),
        (404, "unknown-target", 2),
        (400, "bad-request", 1),
        (500, "dispatch-failed", 1),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = happy(cwd.path(), "claude");
        cfg.ask = (status, prob(urn));
        let fake = ask_fake(cfg).await;
        let r = run_ask(
            dir.path(),
            &fake,
            "KB_DISPATCH_CLAUDE_BIN",
            CLAUDE_OK,
            &["ask", "child-1", "q"],
            None,
        );
        assert_eq!(r.code, want, "{status} {urn}: {}", r.err);
        assert!(r.err.contains(urn), "{}", r.err);
        assert!(r.out.is_empty());
        assert!(fake.posts("/d-7/fork").is_empty());
        assert!(!dir.path().join("argv.bin").exists());
    }
    // An empty 404 is the tier being off: refused, exit 3, nothing run.
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = happy(cwd.path(), "claude");
    cfg.ask = (404, String::new());
    let fake = ask_fake(cfg).await;
    let r = run_ask(
        dir.path(),
        &fake,
        "KB_DISPATCH_CLAUDE_BIN",
        CLAUDE_OK,
        &["ask", "child-1", "q"],
        None,
    );
    assert_eq!(r.code, 3, "{}", r.err);
    assert!(r.err.contains("not enabled"), "{}", r.err);
    // The begin refusing (not released, already started, a pause) is 3 too
    // and nothing runs.
    for (status, urn) in [
        (409, "not-released"),
        (409, "already-started"),
        (403, "not-sender"),
        (503, "dispatch-paused"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = happy(cwd.path(), "claude");
        cfg.fork = (status, prob(urn));
        let fake = ask_fake(cfg).await;
        let r = run_ask(
            dir.path(),
            &fake,
            "KB_DISPATCH_CLAUDE_BIN",
            CLAUDE_OK,
            &["ask", "child-1", "q"],
            None,
        );
        assert_eq!(r.code, 3, "{urn}: {}", r.err);
        assert!(!dir.path().join("argv.bin").exists(), "{urn}: nothing ran");
        assert!(fake.posts("/d-7/fork-report").is_empty());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_fork_is_reported_with_its_reason_and_exits_5() {
    let cwd = tempfile::tempdir().unwrap();
    let cases: [(&str, &str, &str); 5] = [
        (
            r#"{"type":"result","subtype":"error_max_turns","is_error":false,"session_id":"f"}"#,
            "fork-max-turns",
            "max",
        ),
        (
            r#"{"type":"result","subtype":"success","is_error":true,"result":"boom"}"#,
            "fork-failed",
            "err",
        ),
        (
            r#"{"type":"result","subtype":"success","is_error":false,"result":""}"#,
            "fork-no-answer",
            "empty",
        ),
        ("not json at all", "fork-error", "garbage"),
        ("", "fork-error", "silent"),
    ];
    for (out, reason, label) in cases {
        let dir = tempfile::tempdir().unwrap();
        let fake = ask_fake(happy(cwd.path(), "claude")).await;
        let r = run_ask(
            dir.path(),
            &fake,
            "KB_DISPATCH_CLAUDE_BIN",
            out,
            &["ask", "child-1", "q"],
            None,
        );
        assert_eq!(r.code, 5, "{label}: {}", r.err);
        assert!(r.out.is_empty(), "{label}: {}", r.out);
        assert!(r.err.contains(reason), "{label}: {}", r.err);
        let reports = fake.posts("/d-7/fork-report");
        assert_eq!(reports.len(), 1, "{label}");
        assert_eq!(reports[0]["outcome"], "failed", "{label}");
        assert_eq!(reports[0]["reason"], reason, "{label}");
        assert!(reports[0].get("answer").is_none());
    }
    // A harness binary that is not there, and a cwd that is not here.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("no-bin"), "").unwrap();
    let fake = ask_fake(happy(cwd.path(), "claude")).await;
    let r = run_ask(
        dir.path(),
        &fake,
        "KB_DISPATCH_CLAUDE_BIN",
        "",
        &["ask", "child-1", "q"],
        None,
    );
    assert_eq!(r.code, 5, "{}", r.err);
    assert_eq!(fake.posts("/d-7/fork-report")[0]["reason"], "fork-error");
    let dir2 = tempfile::tempdir().unwrap();
    let mut cfg = happy(cwd.path(), "claude");
    cfg.fork = fork_answer("claude", std::path::Path::new("/definitely/not/here"));
    let fake = ask_fake(cfg).await;
    let r = run_ask(
        dir2.path(),
        &fake,
        "KB_DISPATCH_CLAUDE_BIN",
        CLAUDE_OK,
        &["ask", "child-1", "q"],
        None,
    );
    assert_eq!(r.code, 5, "{}", r.err);
    assert!(
        !dir2.path().join("argv.bin").exists(),
        "no run outside the target's directory"
    );
    assert_eq!(fake.posts("/d-7/fork-report")[0]["reason"], "fork-error");
    // A harness the CLI cannot fork and an id that could be a flag.
    for (harness, resume) in [("codex", "child-1"), ("claude", "--resume")] {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = happy(cwd.path(), harness);
        cfg.fork.1 = cfg.fork.1.replace("child-1", resume);
        let fake = ask_fake(cfg).await;
        let r = run_ask(
            dir.path(),
            &fake,
            "KB_DISPATCH_CLAUDE_BIN",
            CLAUDE_OK,
            &["ask", "child-1", "q"],
            None,
        );
        assert_eq!(r.code, 5, "{harness} {resume}: {}", r.err);
        assert!(
            !dir.path().join("argv.bin").exists(),
            "{harness} {resume}: nothing ran"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fork_past_the_timeout_is_killed_and_exits_4() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("sleep"), "").unwrap();
    let fake = ask_fake(happy(cwd.path(), "claude")).await;
    let started = std::time::Instant::now();
    let r = run_ask(
        dir.path(),
        &fake,
        "KB_DISPATCH_CLAUDE_BIN",
        "",
        &["ask", "child-1", "--timeout", "1", "q"],
        None,
    );
    // The floor is 10 seconds: a smaller value is raised, never zero.
    assert_eq!(r.code, 4, "{}", r.err);
    assert!(started.elapsed() >= Duration::from_secs(10));
    assert!(started.elapsed() < Duration::from_secs(40));
    assert_eq!(fake.posts("/d-7/fork-report")[0]["reason"], "fork-timeout");
    // The child is gone, not left running.
    let pid: u32 = std::fs::read_to_string(dir.path().join("pid.txt"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let mut gone = false;
    for _ in 0..30 {
        if !std::path::Path::new(&format!("/proc/{pid}")).exists() {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(gone, "the fork process {pid} outlived the timeout");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ask_against_the_real_daemon_unknown_target_is_2_and_dispatch_off_is_3() {
    let (tmp, url) = boot(true).await;
    let (code, out, err) = run(&tmp, &url, &["dispatch", "ask", "nobody-1", "q?"]);
    assert_eq!(code, 2, "{out} {err}");
    assert!(
        err.contains("unknown-target") || err.contains("nobody-1"),
        "{err}"
    );
    let (tmp, url) = boot(false).await;
    let (code, _, err) = run(&tmp, &url, &["dispatch", "ask", "nobody-1", "q?"]);
    assert_eq!(code, 3, "{err}");
    assert!(err.contains("not enabled"), "{err}");
}

// ------------------------------------------------------------ DISP32

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_posts_a_typed_body_with_the_claimed_sender_and_prints_the_text() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = post_fake(202, SENT.to_string()).await;
    let out = kb(
        &tmp,
        &fake.url,
        &["dispatch", "resume", "old-sess-1", "carry", "on"],
    )
    .env("KB_SESSION_ID", "sess-9")
    .output()
    .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "d-9 claimed claude session sess-9 -> claude session child-1 (proj) send delivered\nwait: kb dispatch wait d-9\n"
    );
    // The text is read from stdin for `-`, line ends normalised, no sender
    // invented outside an agent session.
    let out = kb(&tmp, &fake.url, &["dispatch", "resume", "old-sess-1", "-"])
        .write_stdin("a\r\nb\n")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        fake.bodies.lock().unwrap().clone(),
        vec![
            json!({"kind": "resume", "to": "old-sess-1", "text": "carry on", "session_id": "sess-9"}),
            json!({"kind": "resume", "to": "old-sess-1", "text": "a\nb\n"}),
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_exit_codes_follow_send() {
    let tmp = tempfile::tempdir().unwrap();
    for (status, urn, want) in [
        (409, "target-live", 3),
        (409, "resume-over-cap", 3),
        (409, "resume-unsupported", 3),
        (409, "duplicate", 3),
        (429, "children-cap", 3),
        (503, "dispatch-paused", 3),
        (404, "unknown-target", 3),
        (400, "bad-request", 1),
        (500, "dispatch-failed", 1),
    ] {
        let reply = json!({
            "type": format!("urn:kb:errors:{urn}"), "status": status,
            "detail": format!("d-3 refused: {urn}"),
        })
        .to_string();
        let fake = post_fake(status, reply).await;
        let (code, out, err) = run(&tmp, &fake.url, &["dispatch", "resume", "old-1", "hi"]);
        assert_eq!(code, want, "{status} {urn}: {out} {err}");
        assert!(err.contains(urn), "the detail is shown: {err}");
        assert!(out.is_empty(), "nothing on stdout: {out}");
    }
    let fake = post_fake(404, String::new()).await;
    let (code, _, err) = run(&tmp, &fake.url, &["dispatch", "resume", "old-1", "hi"]);
    assert_eq!(code, 1);
    assert!(err.contains("not enabled"), "{err}");
}

// ---------------------------------------------------------------------------
// DISP33: interrupt
// ---------------------------------------------------------------------------

const INTERRUPTED: &str = r#"{"id":"d-9","state":"pending-operator","text":"d-9 claimed claude session sess-9 -> claude session child-1 (proj) interrupt pending-operator"}"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interrupt_posts_a_typed_body_and_there_is_no_approve_verb() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = post_fake(202, INTERRUPTED.to_string()).await;
    let out = kb(
        &tmp,
        &fake.url,
        &["dispatch", "interrupt", "child-1", "stop", "now"],
    )
    .env("KB_SESSION_ID", "sess-9")
    .output()
    .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("interrupt pending-operator"));
    // Text from stdin, no claimed sender when KB_SESSION_ID is absent.
    let out = kb(&tmp, &fake.url, &["dispatch", "interrupt", "d-1", "-"])
        .write_stdin("line one\r\nline two\n")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        fake.bodies.lock().unwrap().clone(),
        vec![
            json!({"kind": "interrupt", "to": "child-1", "text": "stop now", "session_id": "sess-9"}),
            json!({"kind": "interrupt", "to": "d-1", "text": "line one\nline two\n"}),
        ]
    );
    // The verb list gained no way to approve one.
    let (code, _, err) = run(&tmp, &fake.url, &["dispatch", "approve", "d-9"]);
    assert_ne!(code, 0, "{err}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interrupt_refusals_exit_3() {
    let tmp = tempfile::tempdir().unwrap();
    for (status, urn) in [
        (409, "target-finished"),
        (409, "interrupt-unsupported"),
        (409, "target-blocked"),
        (503, "dispatch-paused"),
        (429, "rate-cap"),
    ] {
        let reply = json!({
            "type": format!("urn:kb:errors:{urn}"), "status": status,
            "detail": format!("d-3 refused: {urn}"),
        })
        .to_string();
        let fake = post_fake(status, reply).await;
        let (code, out, err) = run(&tmp, &fake.url, &["dispatch", "interrupt", "child-1", "hi"]);
        assert_eq!(code, 3, "{status} {urn}: {out} {err}");
        assert!(err.contains(urn), "{err}");
        assert!(out.is_empty(), "{out}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claim_json_passes_the_interrupt_flag_through() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = seam_fake(
        200,
        r#"{"id":"d-3","text":"[kb-dispatch d-3 from operator]\nhello","interrupt":true}"#
            .to_string(),
    )
    .await;
    let (code, out, err) = run(
        &tmp,
        &fake.url,
        &["dispatch", "claim", "d-3", "--session", "s-9", "--json"],
    );
    assert_eq!(code, 0, "{err}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["interrupt"], true);
}

// ------------------------------------------------------------ permit (DISP42)

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn permit_posts_a_proposal_naming_the_claimed_session_and_prints_the_text() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = seam_fake(
        202,
        r#"{"id":"d-12","state":"pending-operator","text":"d-12 proposes allow on d-5; it waits for the operator"}"#
            .to_string(),
    )
    .await;
    let out = kb(&tmp, &fake.url, &["dispatch", "permit", "d-5", "--allow"])
        .env("KB_SESSION_ID", "sess-9")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "d-12 proposes allow on d-5; it waits for the operator\n"
    );
    let out = kb(&tmp, &fake.url, &["dispatch", "permit", "d-5", "--deny"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let seen = fake.seen.lock().unwrap().clone();
    assert_eq!(
        seen,
        vec![
            (
                "POST /api/dispatch/d-5/permit".to_string(),
                json!({"decision": "allow", "session_id": "sess-9"})
            ),
            (
                "POST /api/dispatch/d-5/permit".to_string(),
                json!({"decision": "deny"})
            ),
        ],
        "no KB_SESSION_ID: no claimed sender"
    );
    // Exactly one of --allow/--deny is required.
    for args in [
        vec!["dispatch", "permit", "d-5"],
        vec!["dispatch", "permit", "d-5", "--allow", "--deny"],
    ] {
        let (code, _, _) = run(&tmp, &fake.url, &args);
        assert_ne!(code, 0, "{args:?}");
    }
    assert_eq!(
        fake.seen.lock().unwrap().len(),
        2,
        "usage errors post nothing"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn permit_exit_codes_refused_3_unknown_2() {
    let tmp = tempfile::tempdir().unwrap();
    for (status, urn, want) in [
        (400, "session-required", 3),
        (409, "self-direction", 3),
        (409, "duplicate", 3),
        (409, "dispatch-not-pending", 3),
        (429, "rate-cap", 3),
        (503, "dispatch-paused", 3),
        (404, "dispatch-unknown", 2),
        (500, "dispatch-failed", 1),
    ] {
        let reply = json!({
            "type": format!("urn:kb:errors:{urn}"), "status": status,
            "detail": format!("d-5 refused: {urn}"),
        })
        .to_string();
        let fake = seam_fake(status, reply).await;
        let (code, out, err) = run(&tmp, &fake.url, &["dispatch", "permit", "d-5", "--allow"]);
        assert_eq!(code, want, "{status} {urn}: {out} {err}");
        assert!(err.contains(urn), "{err}");
        assert!(out.is_empty(), "{out}");
    }
}

// ---------------------------------------------------------------------------
// DISP41: answer
// ---------------------------------------------------------------------------

const ANSWERED: &str = r#"{"id":"d-9","state":"pending-operator","text":"d-9 claimed claude session sess-9 -> claude session asker-1 answer pending-operator\nwait: kb dispatch wait d-9"}"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn answer_posts_one_label_per_option_flag_in_order_and_prints_the_daemons_text() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = post_fake(202, ANSWERED.to_string()).await;
    let out = kb(
        &tmp,
        &fake.url,
        &[
            "dispatch",
            "answer",
            "d-4",
            "--option",
            "Green",
            "--option",
            "No, thanks",
        ],
    )
    .env("KB_SESSION_ID", "sess-9")
    .output()
    .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("d-9 claimed claude session sess-9"));
    assert_eq!(
        fake.bodies.lock().unwrap().clone(),
        vec![json!({
            "kind": "answer", "of": "d-4",
            "options": ["Green", "No, thanks"], "session_id": "sess-9",
        })],
        "the comma stays inside one label; no sender is invented without KB_SESSION_ID"
    );
    // No --option at all is a usage error, never a request.
    let n = fake.bodies.lock().unwrap().len();
    let (code, _, _) = run(&tmp, &fake.url, &["dispatch", "answer", "d-4"]);
    assert_eq!(code, 2);
    assert_eq!(fake.bodies.lock().unwrap().len(), n);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn answer_exit_codes_refused_3_unknown_2_error_1() {
    let tmp = tempfile::tempdir().unwrap();
    for (status, urn, want) in [
        (409, "stale-block", 3),
        (400, "option-not-offered", 3),
        (400, "question-unsupported", 3),
        (503, "dispatch-paused", 3),
        (429, "rate-cap", 3),
        (409, "hands-off", 3),
        (404, "dispatch-unknown", 2),
        (400, "bad-request", 1),
        (500, "dispatch-failed", 1),
    ] {
        let reply = json!({
            "type": format!("urn:kb:errors:{urn}"), "status": status,
            "detail": format!("d-3 refused: {urn}"),
        })
        .to_string();
        let fake = post_fake(status, reply).await;
        let (code, out, err) = run(
            &tmp,
            &fake.url,
            &["dispatch", "answer", "d-3", "--option", "Green"],
        );
        assert_eq!(code, want, "{status} {urn}: {out} {err}");
        assert!(err.contains(urn), "the detail is shown: {err}");
        assert!(out.is_empty(), "nothing on stdout: {out}");
    }
    // A bodiless 404 is answering being off: a refusal.
    let fake = post_fake(404, String::new()).await;
    let (code, _, err) = run(
        &tmp,
        &fake.url,
        &["dispatch", "answer", "d-3", "--option", "Green"],
    );
    assert_eq!(code, 3);
    assert!(err.contains("ask_hook"), "{err}");
}

/// DISP43: `kb dispatch rules` lists the operator's standing permission
/// rules (read-only, a plain bearer-style read) and is a bodiless 404 (exit
/// 1 here) while `permission_hook` is off.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rules_lists_standing_rules_and_nothing_writes_one() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    let daemon_name = format!(
        "cli-rules-{}",
        tmp.path().file_name().unwrap().to_string_lossy()
    );
    let mut kb_map = BTreeMap::new();
    kb_map.insert(KbName::new("smoke").unwrap(), common::kb_section(source));
    let mut cfg = common::base_config(&daemon_name, kb_map);
    cfg.dispatch.enabled = Some(true);
    cfg.dispatch.permission_hook = Some(true);
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    let soon = chrono::Utc::now().timestamp() + 3_000;
    let l = DispatchLedger::open(&paths).unwrap();
    let def = json!({
        "scope": {"kind": "session", "value": "s-rr11"},
        "tool": "Bash", "arg_field": "command", "match": "prefix",
        "effect": "allow", "pattern": "npm test", "expires_at": soon,
        "note": "the suite"
    })
    .to_string();
    let mut n = NewRow::new(chrono::Utc::now().timestamp(), Kind::Rule, operator());
    n.body_raw = Some(&def);
    n.reason = Some("rule-create".into());
    n.consent = Consent::Free;
    l.append(n).unwrap();
    drop(l);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    tokio::time::sleep(Duration::from_millis(600)).await;
    let url = format!("http://{addr}");

    let (code, out, err) = run(&tmp, &url, &["dispatch", "rules"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.lines().count(), 1, "{out}");
    for want in [
        "d-1",
        "active",
        "allow",
        "Bash",
        "prefix",
        "npm test",
        "session:s-rr11",
        "used 0",
        "the suite",
    ] {
        assert!(out.contains(want), "{want} missing from {out}");
    }
    let (code, out, _) = run(&tmp, &url, &["dispatch", "rules", "--json"]);
    assert_eq!(code, 0);
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["rules"][0]["id"], "d-1");
    assert_eq!(v["rules"][0]["state"], "active");
    // No verb writes one.
    let (code, _, err) = run(&tmp, &url, &["dispatch", "rules", "create"]);
    assert_ne!(code, 0, "{err}");
    let (code, _, _) = run(&tmp, &url, &["dispatch", "revoke", "d-1"]);
    assert_ne!(code, 0);
}

// ---------------------------------------------------------------------------
// DISPHOST2: claim / report / ask send the daemon token, and `ask` reaches a
// daemon on another address when it holds one.
// ---------------------------------------------------------------------------

const HOST_TOKEN: &str = "host-token-fixture-0123456789";

struct BearerFake {
    url: String,
    /// `(request line, lowercased head)` of every request.
    seen: Arc<std::sync::Mutex<Vec<(String, String)>>>,
}

impl BearerFake {
    fn heads_of(&self, prefix: &str) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|(l, _)| l.starts_with(prefix))
            .map(|(_, h)| h.clone())
            .collect()
    }
}

/// A fake daemon on `host` that records every request head. `claim`,
/// `report` and the ask act answer fixed bodies; `fork` names `cwd`.
async fn bearer_fake(host: &str, cwd: &str) -> BearerFake {
    let listener = TcpListener::bind(format!("{host}:0")).await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let s2 = seen.clone();
    let cwd = cwd.to_string();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let (s2, cwd) = (s2.clone(), cwd.clone());
            tokio::spawn(async move {
                let (head, _body) = read_request(&mut sock).await;
                let line = head
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim_end_matches(" HTTP/1.1")
                    .to_string();
                s2.lock()
                    .unwrap()
                    .push((line.clone(), head.to_ascii_lowercase()));
                let resp = if line.ends_with("/claim") {
                    http_reply(200, CLAIMED)
                } else if line.ends_with("/fork-report") || line.ends_with("/report") {
                    http_reply(200, r#"{"id":"d-3","state":"delivered"}"#)
                } else if line.ends_with("/fork") {
                    http_reply(
                        200,
                        &json!({"id": "d-7", "harness": "claude", "resume_id": "child-1",
                                "cwd": cwd, "to_session": "child-1"})
                        .to_string(),
                    )
                } else if line == "POST /api/dispatch" {
                    http_reply(202, ASK_ACCEPTED)
                } else {
                    http_reply(200, "{}")
                };
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    BearerFake { url, seen }
}

/// A kb command whose config dir holds `token` (or no token file at all).
fn kb_with_token(
    tmp: &tempfile::TempDir,
    token: Option<&str>,
    url: &str,
    args: &[&str],
) -> Command {
    let cfg = tmp.path().join("cfg");
    std::fs::create_dir_all(&cfg).unwrap();
    if let Some(t) = token {
        std::fs::write(cfg.join("token"), format!("{t}\n")).unwrap();
    }
    let cache = tmp.path().join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let mut cmd = Command::cargo_bin("kb").unwrap();
    cmd.env("KB_TEST_HTTP_TIMEOUT_SECS", common::http_timeout_secs())
        .env("XDG_CACHE_HOME", &cache)
        .env("KB_CONFIG_DIR", &cfg)
        .env_remove("KB_SESSION_ID")
        .args(["dispatch", "--daemon", url])
        .args(args);
    cmd
}

fn has_bearer(head: &str) -> bool {
    head.contains(&format!("authorization: bearer {HOST_TOKEN}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claim_and_report_send_the_token_file_as_a_bearer() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = bearer_fake("127.0.0.1", "/nonexistent").await;
    let o = kb_with_token(
        &tmp,
        Some(HOST_TOKEN),
        &fake.url,
        &["claim", "d-3", "--session", "s-9"],
    )
    .output()
    .unwrap();
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    let o = kb_with_token(
        &tmp,
        Some(HOST_TOKEN),
        &fake.url,
        &[
            "report",
            "d-3",
            "--session",
            "s-9",
            "--outcome",
            "delivered",
        ],
    )
    .output()
    .unwrap();
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    for verb in ["claim", "report"] {
        let heads = fake.heads_of(&format!("POST /api/dispatch/d-3/{verb}"));
        assert_eq!(heads.len(), 1, "{verb}");
        assert!(has_bearer(&heads[0]), "{verb}: {}", heads[0]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ask_with_a_token_reaches_a_non_local_base_and_checks_the_cwd_here() {
    let tmp = tempfile::tempdir().unwrap();
    // 127.0.0.2 is this host but not one of the three names `base_is_local`
    // knows, so the guard sees a daemon on another address.
    let fake = bearer_fake("127.0.0.2", "/nonexistent/disphost2-cwd").await;
    assert!(!fake.url.contains("127.0.0.1"));
    let o = kb_with_token(&tmp, Some(HOST_TOKEN), &fake.url, &["ask", "child-1", "q"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(!err.contains("point --daemon at a local daemon"), "{err}");
    assert!(err.contains("not on this machine"), "{err}");
    for line in ["POST /api/dispatch", "POST /api/dispatch/d-7/fork"] {
        let heads = fake.heads_of(line);
        assert!(
            heads.iter().any(|h| has_bearer(h)),
            "{line} carried no bearer: {heads:?}"
        );
    }
    // The fork-report that records the failure also carries it.
    let heads = fake.heads_of("POST /api/dispatch/d-7/fork-report");
    assert!(heads.iter().all(|h| has_bearer(h)), "{heads:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ask_without_a_token_still_refuses_a_non_local_base() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = bearer_fake("127.0.0.2", "/nonexistent/disphost2-cwd").await;
    let o = kb_with_token(&tmp, None, &fake.url, &["ask", "child-1", "q"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(err.contains("point --daemon at a local daemon"), "{err}");
    assert!(
        fake.heads_of("POST /api/dispatch").is_empty(),
        "nothing was posted"
    );
}
