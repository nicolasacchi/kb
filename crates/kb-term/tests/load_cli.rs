//! `kb-term load` through the real binary: its exit code is what a script waits
//! on, so a busy host, a calm one, a runner that cannot tell and no runner at
//! all must never look alike. The runner is a fake on a private socket.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::{json, Value};

/// The data of a `memory` reply in the golden shared with the daemon.
fn golden(name: &str) -> Value {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/runner-pause-v1.json");
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let cases = doc["cases"].as_array().unwrap();
    let case = cases.iter().find(|c| c["name"] == name).unwrap();
    case["json"]["data"].clone()
}

/// A runner that answers `memory` with `reply`.
fn fake_runner(home: &Path, reply: Value) {
    let dir = home.join("runner");
    std::fs::create_dir_all(&dir).unwrap();
    let listener = UnixListener::bind(dir.join("runner.sock")).unwrap();
    let rows = json!([{"id": "abcd1234", "label": "Import job"}]);
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let mut conn = conn.unwrap();
            for line in BufReader::new(conn.try_clone().unwrap()).lines() {
                let Ok(line) = line else { break };
                let req: Value = serde_json::from_str(&line).unwrap();
                let mut answer = match req["op"].as_str().unwrap() {
                    "memory" => reply.clone(),
                    "list" => json!({"status": "ok", "data": rows}),
                    other => panic!("load must not ask for {other}"),
                };
                answer["v"] = json!(1);
                answer["id"] = req["id"].clone();
                if writeln!(conn, "{answer}").is_err() {
                    break;
                }
            }
        }
    });
}

fn load(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kb-term"))
        .env_clear()
        .env("HOME", home)
        .env("KB_TERM_RUNNER_SOCK", home.join("runner/runner.sock"))
        .arg("load")
        .args(args)
        .output()
        .unwrap()
}

fn with_reply(reply: Value, args: &[&str]) -> (Option<i32>, String) {
    let tmp = tempfile::tempdir().unwrap();
    fake_runner(tmp.path(), reply);
    let out = load(tmp.path(), args);
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

#[test]
fn a_busy_host_is_ten_and_a_calm_one_zero() {
    let mut data = golden("memory_reply_with_load");
    let (code, text) = with_reply(json!({"status": "ok", "data": data}), &[]);
    assert_eq!(code, Some(10), "{text}");
    assert!(text.contains("Start heavy work later."), "{text}");
    assert!(text.contains("Import job (abcd1234)"), "{text}");

    let (code, text) = with_reply(json!({"status": "ok", "data": data}), &["--json"]);
    assert_eq!(code, Some(10), "{text}");
    let doc: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(doc["io_busy"], true);
    assert_eq!(doc["terms"][0]["name"], "Import job");

    data["host"].as_object_mut().unwrap().remove("io_busy");
    let (code, text) = with_reply(json!({"status": "ok", "data": data}), &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.starts_with("The machine is calm."), "{text}");
}

#[test]
fn a_runner_that_cannot_tell_is_neither_busy_nor_calm() {
    let old = json!({"status": "ok", "data": golden("memory_reply")});
    assert_eq!(with_reply(old, &[]), (Some(1), String::new()));
    let older = json!({"status": "err", "code": "bad-request", "message": "unknown variant"});
    assert_eq!(with_reply(older, &["--json"]), (Some(1), String::new()));
    let none = tempfile::tempdir().unwrap();
    assert_eq!(load(none.path(), &[]).status.code(), Some(3));
    assert_eq!(load(none.path(), &["--nope"]).status.code(), Some(2));
}
