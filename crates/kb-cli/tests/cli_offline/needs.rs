//! `kb sessions needs`: the three answers and their exit codes, what never gets
//! out, and the follower through a change and a restart of kb. The format is
//! pinned beside the verb.

use assert_cmd::Command;
use predicates::prelude::*;
use predicates::str::contains;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
struct Kb {
    down: bool,
    token: Option<String>,
    rows: Value,
    /// Answers live-status with this, whatever the rows are.
    page: Option<String>,
    started_at: String,
    streams: Vec<TcpStream>,
    asked: Vec<String>,
    /// The answer of `/api/groups`; none is a daemon without groups.
    groups: Option<Value>,
}

/// A daemon with the three routes the verb may use.
struct Stub {
    url: String,
    kb: Arc<Mutex<Kb>>,
}

impl Stub {
    fn new(rows: Value) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let kb = Arc::new(Mutex::new(Kb {
            rows,
            started_at: "2026-01-01T00:00:00+00:00".to_string(),
            ..Kb::default()
        }));
        let state = kb.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                let state = state.clone();
                std::thread::spawn(move || answer(conn, &state));
            }
        });
        Self { url, kb }
    }

    fn with(&self, change: impl FnOnce(&mut Kb)) {
        change(&mut self.kb.lock().unwrap());
    }

    /// Say `session.state` on every open stream.
    fn event(&self) {
        for s in &mut self.kb.lock().unwrap().streams {
            let _ = s.write_all(b"id: 1\nevent: session.state\ndata: {}\n\n");
        }
    }

    fn stop(&self) {
        self.with(|kb| {
            kb.down = true;
            for s in kb.streams.drain(..) {
                let _ = s.shutdown(Shutdown::Both);
            }
        });
    }
}

fn answer(mut conn: TcpStream, state: &Mutex<Kb>) {
    let mut from = BufReader::new(conn.try_clone().unwrap());
    let mut first = String::new();
    let mut token = None;
    let _ = from.read_line(&mut first);
    loop {
        let mut line = String::new();
        if from.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("authorization") {
                token = value.trim().strip_prefix("Bearer ").map(str::to_string);
            }
        }
    }
    let path = first.split_whitespace().nth(1).unwrap_or("/").to_string();
    let mut kb = state.lock().unwrap();
    if kb.down {
        return;
    }
    kb.asked.push(path.clone());
    let mut status = "200 OK";
    let body = if kb.token.is_some() && kb.token != token {
        status = "401 Unauthorized";
        "{}".to_string()
    } else if path.starts_with("/api/events") {
        let head =
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
        let _ = conn.write_all(head.as_bytes());
        kb.streams.push(conn);
        return;
    } else if path == "/api/sessions/live-status" {
        kb.page
            .clone()
            .unwrap_or_else(|| json!({ "sessions": kb.rows }).to_string())
    } else if path.starts_with("/api/groups") {
        match &kb.groups {
            Some(groups) => groups.to_string(),
            None => {
                status = "404 Not Found";
                "{}".to_string()
            }
        }
    } else {
        json!({ "name": "default", "started_at": kb.started_at }).to_string()
    };
    let _ = write!(
        conn,
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// A row as the daemon serves it, with the words nobody may see on a bar.
fn asks(harness: &str, project: &str, since: i64) -> Value {
    json!({
        "session_id": "11111111-aaaa-bbbb-cccc-000000000001", "harness": harness,
        "holder": "agent", "state": "working", "source": "hook",
        "confidence": "observed", "since_unix": since + 50, "since_secs": 30,
        "project": project, "cwd": "/srv/SECRET/dir", "resume": "claude -r SECRET",
        "title": "SECRET title", "name": "SECRET name", "last_line": "SECRET line",
        "blocked": true, "blocked_since_unix": since, "blocked_tool": "SECRET",
        "request": { "kind": "question", "question": "SECRET question?" }
    })
}

fn works() -> Value {
    json!({
        "session_id": "22222222-aaaa-bbbb-cccc-000000000002", "harness": "omp",
        "holder": "agent", "state": "working", "source": "hook",
        "confidence": "observed", "since_unix": 1, "since_secs": 1, "blocked": false
    })
}

fn needs(tmp: &Path, url: &str) -> Command {
    let mut cmd = Command::cargo_bin("kb").unwrap();
    cmd.env("KB_STATE_DIR", tmp.join("state"))
        .env("KB_CONFIG_DIR", tmp.join("config"))
        .env("KB_CACHE_DIR", tmp.join("cache"))
        .env("TZ", "UTC")
        .args(["sessions", "needs", "--daemon", url]);
    cmd
}

#[test]
fn each_answer_has_its_own_exit_code() {
    let tmp = tempfile::tempdir().unwrap();
    let stub = Stub::new(json!([works()]));
    needs(tmp.path(), &stub.url)
        .assert()
        .code(0)
        .stdout("nobody waits for you, 1 working\n");
    stub.with(|kb| kb.rows = json!([works(), asks("claude", "shop", 1_767_225_600)]));
    needs(tmp.path(), &stub.url)
        .assert()
        .code(3)
        .stdout(contains("1 waits for you since "));
    stub.stop();
    needs(tmp.path(), &stub.url)
        .assert()
        .code(1)
        .stdout("kb does not answer\n")
        .stderr(contains("kb does not answer at http://127.0.0.1:"));
    // Clap keeps 2 for a wrong word on the line.
    needs(tmp.path(), &stub.url)
        .arg("--nope")
        .assert()
        .code(2)
        .stdout("");
}

#[test]
fn claude_and_omp_count_alike_and_no_word_of_a_session_gets_out() {
    let tmp = tempfile::tempdir().unwrap();
    let stub = Stub::new(json!([
        asks("omp", "kb", 300),
        asks("claude", "shop", 200),
        works()
    ]));
    let run = |extra: &[&str]| {
        let out = needs(tmp.path(), &stub.url)
            .args(extra)
            .assert()
            .code(3)
            .stdout(contains("SECRET").not())
            .get_output()
            .stdout
            .clone();
        String::from_utf8(out).unwrap()
    };
    // Without --projects no name either.
    for extra in [&[][..], &["--json"]] {
        let line = run(extra);
        assert!(!line.contains("shop"), "{line}");
        assert_eq!(line.lines().count(), 1, "{line}");
    }
    let line = run(&["--json", "--projects"]);
    assert_eq!(
        line,
        "{\"schema\":\"kb-needs/1\",\"reached\":true,\"waiting\":2,\"working\":1,\
         \"waiting_since\":200,\"just_started\":false,\"not_known\":null,\"projects\":[\
         {\"project\":\"shop\",\"waiting\":1,\"waiting_since\":200},\
         {\"project\":\"kb\",\"waiting\":1,\"waiting_since\":300}]}\n"
    );
    // The registered schema takes what the verb prints.
    let file = tmp.path().join("line.json");
    std::fs::write(&file, &line).unwrap();
    Command::cargo_bin("kb")
        .unwrap()
        .arg("validate")
        .arg(&file)
        .assert()
        .success()
        .stdout(contains("kb-needs/1"));
    // Never a terminal route.
    let kb = stub.kb.lock().unwrap();
    for path in &kb.asked {
        assert!(
            ["/api/sessions/live-status", "/api/identity"].contains(&path.as_str()),
            "{path}"
        );
    }
}

/// `--groups` asks for the group of a waiting session in a kb terminal, and of
/// no other; without the flag nothing is asked and nothing is named.
#[test]
fn a_named_group_is_told_only_when_asked() {
    let tmp = tempfile::tempdir().unwrap();
    let mut in_term = asks("claude", "shop", 200);
    in_term["term"] = json!("t1");
    let mut outside = asks("omp", "kb", 100);
    outside["session_id"] = json!("33333333-aaaa-bbbb-cccc-000000000003");
    let stub = Stub::new(json!([in_term, outside]));
    stub.with(|kb| {
        kb.groups = Some(json!({
            "rev": 1, "groups": [],
            "of_session": {"group": "g7", "name": "Release", "by": "you", "at_unix": 1}
        }));
    });
    let line = |extra: &[&str]| {
        let out = needs(tmp.path(), &stub.url)
            .args(extra)
            .assert()
            .code(3)
            .get_output()
            .stdout
            .clone();
        String::from_utf8(out).unwrap()
    };
    assert!(!line(&["--json", "--projects"]).contains("Release"));
    assert!(!stub
        .kb
        .lock()
        .unwrap()
        .asked
        .iter()
        .any(|p| p.starts_with("/api/groups")));

    let said = line(&["--json", "--groups"]);
    let doc: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(
        doc["groups"],
        json!([{"id": "g7", "name": "Release", "waiting": 1, "waiting_since": 200}])
    );
    let asked: Vec<String> = stub.kb.lock().unwrap().asked.clone();
    let asked: Vec<&String> = asked
        .iter()
        .filter(|p| p.starts_with("/api/groups"))
        .collect();
    assert_eq!(
        asked,
        ["/api/groups?session=11111111-aaaa-bbbb-cccc-000000000001"]
    );
    let file = tmp.path().join("line.json");
    std::fs::write(&file, &said).unwrap();
    Command::cargo_bin("kb")
        .unwrap()
        .arg("validate")
        .arg(&file)
        .assert()
        .success();

    // A kb without groups has none.
    stub.with(|kb| kb.groups = None);
    assert!(line(&["--json", "--groups"]).contains("\"groups\":[]"));
}

#[test]
fn the_login_is_live_status_own() {
    let tmp = tempfile::tempdir().unwrap();
    let stub = Stub::new(json!([]));
    stub.with(|kb| kb.token = Some("right-token".to_string()));
    needs(tmp.path(), &stub.url)
        .assert()
        .code(1)
        .stderr(contains("refused the token"));
    std::fs::create_dir_all(tmp.path().join("config")).unwrap();
    std::fs::write(tmp.path().join("config/token"), "right-token").unwrap();
    needs(tmp.path(), &stub.url).assert().code(0);
}

/// A login page in front of kb answers 200 with a page: that is not "nobody".
#[test]
fn an_answer_that_is_not_kbs_is_not_zero() {
    let tmp = tempfile::tempdir().unwrap();
    let stub = Stub::new(json!([]));
    for page in ["<html>Sign in</html>", "{}"] {
        stub.with(|kb| kb.page = Some(page.to_string()));
        needs(tmp.path(), &stub.url)
            .arg("--json")
            .assert()
            .code(1)
            .stdout(contains("\"reached\":false,\"waiting\":null"));
    }
}

#[test]
fn a_kb_that_has_just_started_says_so() {
    let tmp = tempfile::tempdir().unwrap();
    let stub = Stub::new(json!([]));
    stub.with(|kb| kb.started_at = chrono::Utc::now().to_rfc3339());
    needs(tmp.path(), &stub.url)
        .arg("--json")
        .assert()
        .code(0)
        .stdout(contains("\"just_started\":true"));
}

/// A kb that says what it cannot know yet: never "nobody", and with a number the
/// rest is told beside it.
#[test]
fn a_kb_that_cannot_know_yet_does_not_say_nobody() {
    let tmp = tempfile::tempdir().unwrap();
    let stub = Stub::new(json!([]));
    let page = |rows: Value, looked: bool, not_known: u64| {
        let after = json!({ "looked": looked, "not_known": not_known });
        json!({ "sessions": rows, "after_start": after }).to_string()
    };
    let asks = asks("claude", "shop", 200);
    for (page, code, says) in [
        (page(json!([]), false, 0), 1, r#""waiting":null"#),
        (page(json!([]), true, 1), 1, r#""waiting":null"#),
        (page(json!([]), true, 0), 0, r#""waiting":0"#),
        (page(json!([asks]), true, 1), 3, r#""waiting":1"#),
    ] {
        stub.with(|kb| kb.page = Some(page.clone()));
        let out = needs(tmp.path(), &stub.url)
            .arg("--json")
            .assert()
            .code(code)
            .stdout(contains(r#""reached":true"#).and(contains(says)))
            .get_output()
            .stdout
            .clone();
        let file = tmp.path().join("line.json");
        std::fs::write(&file, &out).unwrap();
        Command::cargo_bin("kb")
            .unwrap()
            .arg("validate")
            .arg(&file)
            .assert()
            .success();
    }
}

struct Follower {
    child: Child,
    lines: Receiver<String>,
}

impl Follower {
    fn start(tmp: &Path, url: &str) -> Self {
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_kb"))
            .env("KB_STATE_DIR", tmp.join("state"))
            .env("KB_CONFIG_DIR", tmp.join("config"))
            .env("KB_CACHE_DIR", tmp.join("cache"))
            .args(["sessions", "needs", "--json", "--follow", "--daemon", url])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let (tx, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in out.lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Self { child, lines }
    }

    fn next(&self) -> Value {
        let line = self.lines.recv_timeout(Duration::from_secs(60)).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn quiet(&self) {
        let got = self.lines.recv_timeout(Duration::from_secs(3));
        assert_eq!(got, Err(RecvTimeoutError::Timeout));
    }
}

impl Drop for Follower {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn the_follower_prints_changes_only_and_survives_a_restart_of_kb() {
    let tmp = tempfile::tempdir().unwrap();
    let stub = Stub::new(json!([]));
    let follower = Follower::start(tmp.path(), &stub.url);
    assert_eq!(follower.next()["waiting"], 0);

    stub.with(|kb| kb.rows = json!([asks("claude", "shop", 200)]));
    stub.event();
    assert_eq!(follower.next()["waiting"], 1);

    // Something happened, but not to these numbers.
    stub.event();
    follower.quiet();

    stub.stop();
    let gone = follower.next();
    assert_eq!(gone["reached"], false);
    assert_eq!(gone["waiting"], Value::Null);

    stub.with(|kb| {
        kb.down = false;
        kb.rows = json!([works()]);
    });
    let back = follower.next();
    assert_eq!((&back["waiting"], &back["working"]), (&json!(0), &json!(1)));

    // And it hears events again.
    stub.with(|kb| kb.rows = json!([asks("omp", "kb", 300)]));
    stub.event();
    assert_eq!(follower.next()["waiting"], 1);
}

/// Nobody reads any more: it ends by itself, also while nothing changes.
#[test]
fn a_follower_without_a_reader_ends() {
    let tmp = tempfile::tempdir().unwrap();
    let stub = Stub::new(json!([]));
    let mut follower = Follower::start(tmp.path(), &stub.url);
    follower.next();
    let (_, nobody) = std::sync::mpsc::channel();
    follower.lines = nobody;
    // The reading thread lets go of the pipe at the next line it cannot pass on.
    stub.with(|kb| kb.rows = json!([works()]));
    stub.event();
    for _ in 0..600 {
        if let Some(status) = follower.child.try_wait().unwrap() {
            assert!(status.success(), "{status:?}");
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("it outlived its reader");
}
