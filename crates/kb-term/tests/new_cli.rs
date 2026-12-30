//! `kb-term new --look` through the real binary, against a fake runner on a
//! private socket: what the launch carries, and that an older runner is asked
//! first and never gets a launch it would refuse.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

/// A runner that lists `capabilities` and keeps every request it gets.
fn fake_runner(home: &Path, capabilities: Value) -> Arc<Mutex<Vec<Value>>> {
    let dir = home.join("runner");
    std::fs::create_dir_all(&dir).unwrap();
    let listener = UnixListener::bind(dir.join("runner.sock")).unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let mut conn = conn.unwrap();
            for line in BufReader::new(conn.try_clone().unwrap()).lines() {
                let Ok(line) = line else { break };
                let req: Value = serde_json::from_str(&line).unwrap();
                let data = match req["op"].as_str().unwrap() {
                    "ping" => json!({ "capabilities": capabilities }),
                    "launch" => json!({"id": "abcd1234"}),
                    other => panic!("new must not ask for {other}"),
                };
                let answer = json!({"v": 1, "id": req["id"], "status": "ok", "data": data});
                seen.lock().unwrap().push(req);
                if writeln!(conn, "{answer}").is_err() {
                    break;
                }
            }
        }
    });
    asked
}

fn new(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kb-term"))
        .env_clear()
        .env("HOME", home)
        .env("KB_TERM_RUNNER_SOCK", home.join("runner/runner.sock"))
        .args(["new", "claude", "--no-attach", "--cwd"])
        .arg(home)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn a_look_goes_with_the_launch() {
    let tmp = tempfile::tempdir().unwrap();
    let asked = fake_runner(tmp.path(), json!(["memory", "launch_look"]));
    let out = new(tmp.path(), &["--look", "light"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "abcd1234\n");
    let asked = asked.lock().unwrap();
    assert_eq!(asked.last().unwrap()["op"], "launch");
    assert_eq!(asked.last().unwrap()["look"], "light");
}

#[test]
fn without_the_flag_nothing_is_said_of_a_look() {
    let tmp = tempfile::tempdir().unwrap();
    let asked = fake_runner(tmp.path(), json!(["launch_look"]));
    assert_eq!(new(tmp.path(), &[]).status.code(), Some(0));
    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 1, "no question before a plain launch");
    assert!(asked[0].get("look").is_none_or(Value::is_null));
}

#[test]
fn an_older_runner_gets_no_launch_with_a_look() {
    let tmp = tempfile::tempdir().unwrap();
    let asked = fake_runner(tmp.path(), json!(["memory"]));
    let out = new(tmp.path(), &["--look", "dark"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("too old for --look"));
    assert!(asked.lock().unwrap().iter().all(|r| r["op"] == "ping"));
}

#[test]
fn another_word_is_a_usage_error() {
    let tmp = tempfile::tempdir().unwrap();
    let out = new(tmp.path(), &["--look", "auto"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}
