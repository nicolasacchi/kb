//! A question is open and the daemon restarts: the real binary, twice on the same
//! folder, with a fake runner that says what the programs' own records say. Every
//! session is synthetic. Until kb knows again who waits, it never says "nobody".

use crate::common::{capture_html, free_port, Captured, ServerProc};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

/// In a terminal of kb.
const INSIDE: &str = "11111111-2222-4333-8444-000000000001";
/// In none of them.
const OUTSIDE: &str = "11111111-2222-4333-8444-000000000002";
/// Its question is answered while kb is down.
const ANSWERED: &str = "11111111-2222-4333-8444-000000000003";
/// Nothing of it was ever saved, and no beat came: it asks in its first turn.
const FIRST: &str = "11111111-2222-4333-8444-000000000004";
const TERM: &str = "tcla0001";
const PANE: i64 = 4242;

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// What the runner reads of one Claude.
fn program(sid: &str, stand: Value) -> Value {
    let (pid, place) = match sid {
        INSIDE => (PANE, "inside"),
        _ => (7, "outside"),
    };
    let mut row = json!({
        "harness": "claude", "session_id": sid, "pid": pid, "started_unix": 1, "place": place,
    });
    if !stand.is_null() {
        row["stand"] = stand;
    }
    row
}

fn waits(kind: &str, since: i64) -> Value {
    json!({"status": "waiting", "waits_for": kind, "since_ms": since * 1000})
}

fn does(status: &str) -> Value {
    json!({"status": status, "since_ms": now() * 1000})
}

struct Lab {
    tmp: tempfile::TempDir,
    config: PathBuf,
    base: String,
    /// The answer of the runner to `session_holders`.
    holders: Arc<Mutex<Value>>,
}

impl Lab {
    /// A folder with a capture of each of `saved`, and the runner.
    fn new(saved: &[&str]) -> Lab {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let corpus = home.join("conversations");
        std::fs::create_dir_all(&corpus).unwrap();
        for sid in saved {
            let html = capture_html(&Captured {
                sid,
                prompt: "Tidy the notes",
                cwd: "/work/proj",
                at: now() - 600,
                ..Default::default()
            });
            std::fs::write(corpus.join(format!("{sid}.html")), html).unwrap();
        }
        let socket = home.join("runner.sock");
        let port = free_port();
        let config = home.join("kb.toml");
        std::fs::write(
            &config,
            format!(
                "[daemon]\nname = \"waits-restart\"\n\n\
                 [server]\naddr = \"127.0.0.1:{port}\"\n\n\
                 [defaults]\ndisable_embedder_fallback = true\n\n\
                 [terminal]\nenabled = true\nrunner_socket = \"{}\"\n\n\
                 [kb.conversations]\npath = \"{}\"\n",
                socket.display(),
                corpus.display()
            ),
        )
        .unwrap();
        let holders = Arc::new(Mutex::new(Value::Null));
        spawn_runner(&socket, holders.clone());
        Lab {
            tmp,
            config,
            base: format!("http://127.0.0.1:{port}"),
            holders,
        }
    }

    fn say(&self, programs: Vec<Value>) {
        *self.holders.lock().unwrap() =
            json!({"status": "ok", "data": {"holders": programs, "unclear": [], "unread": []}});
    }

    fn start(&self) -> ServerProc {
        let home = self.tmp.path();
        let stderr_path = home.join("server-stderr.log");
        let child = Command::new(env!("CARGO_BIN_EXE_kb-server"))
            .env("KB_HOME", home)
            .env_remove("KB_STATE_DIR")
            .env_remove("KB_CONFIG_DIR")
            .env_remove("KB_CACHE_DIR")
            .arg("--config")
            .arg(&self.config)
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&stderr_path).unwrap())
            .spawn()
            .expect("spawn kb-server");
        ServerProc { child, stderr_path }
    }

    async fn status(&self) -> Option<Value> {
        let url = format!("{}/api/sessions/live-status", self.base);
        let resp = reqwest::get(url).await.ok()?;
        assert_eq!(resp.status().as_u16(), 200);
        Some(resp.json().await.unwrap())
    }

    /// Ask until `done` accepts the answer; every answer on the way is `checked`.
    async fn until(
        &self,
        server: &mut ServerProc,
        what: &str,
        checked: impl Fn(&Value),
        done: impl Fn(&Value) -> bool,
    ) -> Value {
        let deadline = Instant::now() + Duration::from_secs(120);
        let mut seen = Value::Null;
        loop {
            if let Some(v) = self.status().await {
                checked(&v);
                if done(&v) {
                    return v;
                }
                seen = v;
            }
            assert!(
                server.child.try_wait().unwrap().is_none() && Instant::now() < deadline,
                "{what}: {seen}; stderr:\n{}",
                server.stderr()
            );
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    /// The hook of `sid` says that it asks.
    async fn asks(&self, sid: &str, kind: &str, since: i64) {
        let mut body = json!({
            "v": 1, "session_id": sid, "harness": "claude", "event": "blocked",
            "at": since.to_string(), "cwd": "/work/proj", "pid": 7,
            "detail": {"request": {"kind": kind, "question": "Which colour?"}},
        });
        if sid == INSIDE {
            body["pid"] = PANE.into();
            body["term"] = TERM.into();
        }
        self.beat(body).await;
    }

    async fn beat(&self, body: Value) {
        let resp = reqwest::Client::new()
            .post(format!("{}/api/sessions/beat", self.base))
            .header("Origin", &self.base)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
    }
}

fn spawn_runner(socket: &std::path::Path, holders: Arc<Mutex<Value>>) {
    let listener = tokio::net::UnixListener::bind(socket).unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let holders = holders.clone();
            tokio::spawn(async move {
                let mut reader = tokio::io::BufReader::new(stream);
                let mut line = String::new();
                if reader.read_line(&mut line).await.is_err() {
                    return;
                }
                let req: Value = serde_json::from_str(line.trim()).unwrap_or_default();
                let reply = match req["op"].as_str().unwrap_or_default() {
                    "session_holders" => holders.lock().unwrap().clone(),
                    "list" => json!({"status": "ok", "data": [{
                        "id": TERM, "harness": "claude", "cwd": "/work/proj",
                        "pane_pid": PANE, "cols": 120, "rows": 40, "pane_dead": false,
                    }]}),
                    "term_sessions" => json!({"status": "ok", "data": [{
                        "id": TERM, "pane_pid": PANE, "harness": "claude",
                        "cwd": "/work/proj", "session_id": INSIDE,
                    }]}),
                    _ => json!({"status": "err", "code": "not-found", "message": "no script"}),
                };
                let mut stream = reader.into_inner();
                let _ = stream.write_all(format!("{reply}\n").as_bytes()).await;
            });
        }
    });
}

fn asking(v: &Value) -> HashSet<String> {
    let rows = v["sessions"].as_array().unwrap().iter();
    rows.filter(|r| r["blocked"] == true)
        .map(|r| r["session_id"].as_str().unwrap().to_string())
        .collect()
}

fn row(v: &Value, sid: &str) -> Value {
    let rows = v["sessions"].as_array().unwrap();
    let row = rows.iter().find(|r| r["session_id"] == sid);
    row.unwrap_or_else(|| panic!("no row of {sid}: {v}"))
        .clone()
}

fn set(ids: &[&str]) -> HashSet<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

/// A zero that says nothing of what is missing.
fn no_false_zero(v: &Value) {
    let after = &v["after_start"];
    let told = after["looked"] == false || after["not_known"].as_u64().unwrap() > 0;
    assert!(!asking(v).is_empty() || told, "a false zero: {v}");
}

/// The `session.state` events from now on.
fn listen(base: &str) -> Arc<Mutex<String>> {
    let url = format!("{base}/api/events?types=session.state");
    let raw = Arc::new(Mutex::new(String::new()));
    let sink = raw.clone();
    tokio::spawn(async move {
        let mut resp = reqwest::get(url).await.unwrap();
        while let Ok(Some(bytes)) = resp.chunk().await {
            sink.lock()
                .unwrap()
                .push_str(&String::from_utf8_lossy(&bytes));
        }
    });
    raw
}

#[tokio::test]
async fn who_waits_is_known_again_after_a_restart_and_who_was_answered_is_not() {
    let lab = Lab::new(&[INSIDE, OUTSIDE, ANSWERED]);
    let since = now() - 120;
    lab.say(vec![
        program(INSIDE, waits("question", since)),
        program(OUTSIDE, waits("permission", since - 60)),
        program(ANSWERED, waits("question", since)),
    ]);
    let mut before = lab.start();
    let all = |v: &Value| v["sessions"].as_array().unwrap().len() == 3;
    lab.until(&mut before, "the captures", |_| (), all).await;
    lab.asks(INSIDE, "question", since).await;
    lab.asks(OUTSIDE, "permission", since - 60).await;
    lab.asks(ANSWERED, "question", since).await;
    let v = lab.status().await.unwrap();
    assert_eq!(asking(&v), set(&[INSIDE, OUTSIDE, ANSWERED]), "{v}");

    drop(before);
    lab.say(vec![
        program(INSIDE, waits("question", since)),
        program(OUTSIDE, waits("permission", since - 60)),
        program(ANSWERED, does("idle")),
        program(FIRST, waits("permission", since)),
    ]);
    let mut after = lab.start();
    lab.until(&mut after, "the new daemon", no_false_zero, |_| true)
        .await;
    let events = listen(&lab.base);
    let both = |v: &Value| asking(v).len() >= 2 && v["after_start"]["not_known"] == 1;
    let v = lab
        .until(&mut after, "the open questions", no_false_zero, both)
        .await;
    assert_eq!(asking(&v), set(&[INSIDE, OUTSIDE]), "{v}");
    // The one kb has never heard of is said to be missing.
    let known = json!({"looked": true, "not_known": 1});
    assert_eq!(v["after_start"], known, "{v}");
    let inside = row(&v, INSIDE);
    assert_eq!(inside["request"], json!({"kind": "question"}), "{inside}");
    assert_eq!(inside["blocked_since_unix"], since, "{inside}");
    let outside = row(&v, OUTSIDE);
    assert_eq!(outside["request"], json!({"kind": "permission"}));
    assert_eq!(outside["place"], "outside", "{outside}");
    // No device is told of what was open before.
    {
        let raw = events.lock().unwrap();
        let asked = raw.lines().filter(|l| l.contains("\"blocked\":true"));
        let asked: Vec<&str> = asked.collect();
        assert!(asked.iter().any(|l| l.contains(INSIDE)), "{raw}");
        assert!(asked.iter().all(|l| l.contains("\"resent\":true")), "{raw}");
        assert!(!raw.contains("colour"), "{raw}");
    }

    // It is answered: the program says so, and no beat comes.
    lab.say(vec![
        program(INSIDE, does("busy")),
        program(OUTSIDE, waits("permission", since - 60)),
        program(ANSWERED, does("idle")),
    ]);
    let one = |v: &Value| asking(v).len() < 2;
    let v = lab.until(&mut after, "the answer", |_| (), one).await;
    assert_eq!(asking(&v), set(&[OUTSIDE]), "{v}");
    assert_eq!(row(&v, INSIDE)["state"], "working", "{v}");
    assert_eq!(row(&v, INSIDE)["term"], TERM, "{v}");

    // The main thread's turn is over and its background agent still asks: that beat
    // ends every question of a session without a screen, and the program knows better.
    lab.beat(json!({
        "v": 1, "session_id": OUTSIDE, "harness": "claude", "event": "turn_end",
        "at": now().to_string(), "cwd": "/work/proj", "pid": 7,
    }))
    .await;
    let v = lab.status().await.unwrap();
    assert_eq!(asking(&v), set(&[]), "{v}");
    no_false_zero(&v);
    let again = |v: &Value| !asking(v).is_empty();
    let v = lab
        .until(&mut after, "the question that stays", no_false_zero, again)
        .await;
    assert_eq!(asking(&v), set(&[OUTSIDE]), "{v}");

    // A runner that cannot tell ends no question.
    lab.say(vec![program(OUTSIDE, Value::Null)]);
    tokio::time::sleep(Duration::from_secs(8)).await;
    let v = lab.status().await.unwrap();
    assert_eq!(asking(&v), set(&[OUTSIDE]), "{v}");
}

#[tokio::test]
async fn with_a_runner_that_cannot_tell_it_is_said_of_how_many_nothing_is_known() {
    let lab = Lab::new(&[INSIDE, OUTSIDE]);
    *lab.holders.lock().unwrap() = json!({
        "status": "err", "code": "bad-request",
        "message": "bad request: unknown variant `session_holders`, expected one of `list`",
    });
    let mut before = lab.start();
    let all = |v: &Value| v["sessions"].as_array().unwrap().len() == 2;
    lab.until(&mut before, "the captures", |_| (), all).await;
    drop(before);

    let mut after = lab.start();
    let looked = |v: &Value| v["after_start"]["looked"] == true && all(v);
    let v = lab
        .until(&mut after, "an old runner", no_false_zero, looked)
        .await;
    assert_eq!(v["after_start"]["not_known"], 2, "{v}");
    lab.asks(OUTSIDE, "question", now()).await;
    let v = lab.status().await.unwrap();
    assert_eq!(v["after_start"]["not_known"], 1, "{v}");
    assert_eq!(asking(&v), set(&[OUTSIDE]), "{v}");
}
