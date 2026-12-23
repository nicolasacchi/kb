//! `kb status` against a daemon HTTP `/api/stats` snapshot.
//!
//! The verb used to list kbs only from the local kb.toml + sqlite, so a
//! host CLI pointed at a dockerised (or otherwise remote) daemon printed
//! "(no kbs configured)" even when `/api/stats` had a full fleet. These
//! tests pin the daemon-first listing + bearer auth that fix that.

use assert_cmd::Command;
use predicates::prelude::*;
use predicates::str::contains;
use std::io::{Read, Write};
use std::path::Path;

fn isolated(mut cmd: Command, tmp: &Path) -> Command {
    cmd.env("KB_STATE_DIR", tmp.join("state"))
        .env("KB_CONFIG_DIR", tmp.join("config"))
        .env("KB_CACHE_DIR", tmp.join("cache"));
    cmd
}

/// Stub daemon: answers `/api/stats` (and `/api/identity`) with a two-kb
/// snapshot, any other path with `{}`. If `require_bearer` is set, unauthenticated requests 401.
pub(super) fn spawn_stats_stub(require_bearer: Option<&str>) -> String {
    let required = require_bearer.map(str::to_string);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { continue };
            let required = required.clone();
            std::thread::spawn(move || {
                let mut req = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    match s.read(&mut buf) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => {
                            req.extend_from_slice(&buf[..n]);
                            if req.windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                    }
                }
                let head = String::from_utf8_lossy(&req);
                if let Some(token) = required.as_deref() {
                    let head_lc = head.to_ascii_lowercase();
                    let want = format!("authorization: bearer {token}");
                    if !head_lc.contains(&want) {
                        let body = r#"{"detail":"authentication required"}"#;
                        let resp = format!(
                            "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = s.write_all(resp.as_bytes());
                        return;
                    }
                }
                let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
                let body: &str = if path.starts_with("/api/stats") {
                    r#"{"daemon":{"name":"default"},"total_docs":430,"total_open_errors":2,"kbs":[{"name":"memory","doc_count":406,"open_errors":0,"last_index_at":1787933218,"last_reconcile_at":1787953474,"last_reconcile_files":406,"last_reconcile_deletes":0,"last_reconcile_duration_ms":24,"reconcile_secs":3600,"decode_skips":0},{"name":"sessions","doc_count":24,"open_errors":2,"last_index_at":1787935936,"last_reconcile_at":1787953475,"last_reconcile_files":24,"last_reconcile_deletes":0,"last_reconcile_duration_ms":549,"reconcile_secs":3600,"decode_skips":0}]}"#
                } else if path.starts_with("/api/identity") {
                    r#"{"name":"default","version":"0.0.0","host":"test"}"#
                } else {
                    "{}"
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes());
            });
        }
    });
    format!("http://{addr}")
}

#[test]
fn status_help_lists_daemon_flag() {
    let out = Command::cargo_bin("kb")
        .unwrap()
        .args(["status", "--help"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(out).unwrap();
    assert!(
        text.contains("--daemon"),
        "--daemon missing from `kb status --help`: {text}"
    );
}

#[test]
fn status_lists_daemon_kbs_when_local_config_empty() {
    // Production change that would make this fail: going back to iterating
    // only `cfg.kb` (empty when there's no host kb.toml) and ignoring
    // `/api/stats`. That's the ci-host "no kbs configured" bug.
    let tmp = tempfile::tempdir().unwrap();
    let endpoint = spawn_stats_stub(None);
    let out = isolated(Command::cargo_bin("kb").unwrap(), tmp.path())
        .args(["status", "--daemon", &endpoint, "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let parsed: serde_json::Value =
        serde_json::from_slice(&out).expect("status --json should emit JSON");
    let kbs = parsed["kbs"].as_array().expect("kbs array");
    let names: Vec<&str> = kbs.iter().filter_map(|k| k["name"].as_str()).collect();
    assert_eq!(names, ["memory", "sessions"]);
    assert_eq!(kbs[0]["doc_count"], 406);
    assert_eq!(kbs[1]["open_errors"], 2);
}

#[test]
fn status_human_does_not_say_no_kbs_when_daemon_has_them() {
    let tmp = tempfile::tempdir().unwrap();
    let endpoint = spawn_stats_stub(None);
    isolated(Command::cargo_bin("kb").unwrap(), tmp.path())
        .args(["status", "--daemon", &endpoint])
        .assert()
        .success()
        .stdout(contains("memory"))
        .stdout(contains("sessions"))
        .stdout(contains("docs: 406"))
        .stdout(contains("no kbs configured").not());
}

#[test]
fn status_sends_bearer_against_auth_on_daemon() {
    let tmp = tempfile::tempdir().unwrap();
    let token = "test-token-for-status";
    std::fs::create_dir_all(tmp.path().join("config")).unwrap();
    std::fs::write(tmp.path().join("config").join("token"), token).unwrap();
    let endpoint = spawn_stats_stub(Some(token));
    let out = isolated(Command::cargo_bin("kb").unwrap(), tmp.path())
        .args(["status", "--daemon", &endpoint, "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let parsed: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(parsed["kbs"].as_array().unwrap().len(), 2);
}

/// GLANCE1: stub daemon for `kb sessions status`: `/api/identity` answers,
/// `/api/sessions/live-status` returns `rows` verbatim.
fn spawn_live_status_stub(rows: &str) -> String {
    let body = format!(r#"{{"sessions":{rows}}}"#);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { continue };
            let body = body.clone();
            std::thread::spawn(move || {
                let mut req = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    match s.read(&mut buf) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => {
                            req.extend_from_slice(&buf[..n]);
                            if req.windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                    }
                }
                let head = String::from_utf8_lossy(&req);
                let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
                let out: &str = if path.starts_with("/api/sessions/live-status") {
                    &body
                } else if path.starts_with("/api/identity") {
                    r#"{"name":"default","version":"0.0.0","host":"test"}"#
                } else {
                    "{}"
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{out}",
                    out.len()
                );
                let _ = s.write_all(resp.as_bytes());
            });
        }
    });
    format!("http://{addr}")
}

fn glance_rows() -> String {
    serde_json::json!([
        {
            "session_id": "11111111-aaaa-bbbb-cccc-000000000001", "harness": "claude",
            "holder": "agent", "state": "working", "source": "hook",
            "confidence": "observed", "since_unix": 100, "since_secs": 30,
            "project": "demo", "title": "old title field", "resume": "claude -r x",
            "blocked": true, "blocked_tool": "AskUserQuestion",
            "name": "fix the login redirect", "name_source": "derived",
            "request": {
                "kind": "question", "tool": "AskUserQuestion",
                "question": "Which database?", "options": ["pg", "sqlite"]
            }
        },
        {
            "session_id": "22222222-aaaa-bbbb-cccc-000000000002", "harness": "claude",
            "holder": "human", "state": "waiting", "source": "hook",
            "confidence": "observed", "since_unix": 100, "since_secs": 90,
            "project": "demo", "title": "legacy daemon title", "resume": "claude -r y",
            "blocked": false
        }
    ])
    .to_string()
}

#[test]
fn sessions_status_prints_the_daemon_name_and_the_pending_request() {
    let tmp = tempfile::tempdir().unwrap();
    let endpoint = spawn_live_status_stub(&glance_rows());
    let out = isolated(Command::cargo_bin("kb").unwrap(), tmp.path())
        .args(["sessions", "status", "--daemon", &endpoint, "--no-color"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(out).unwrap();
    // the NAME column shows the daemon's `name`, not the `title` field
    assert!(text.contains("fix the login redirect"), "{text}");
    assert!(!text.contains("old title field"), "{text}");
    // an older daemon (no `name`) keeps the title text
    assert!(text.contains("legacy daemon title"), "{text}");
    // the request is an indented line under its row
    let line = text
        .lines()
        .find(|l| l.contains("request:"))
        .unwrap_or_else(|| panic!("no request line:\n{text}"));
    assert!(
        line.starts_with("          request: question (AskUserQuestion)"),
        "{line}"
    );
    assert!(line.contains("Which database?"), "{line}");
    assert!(line.contains("[pg | sqlite]"), "{line}");
    assert_eq!(text.matches("request:").count(), 1, "{text}");
}

#[test]
fn sessions_status_json_passes_name_source_and_request_through() {
    let tmp = tempfile::tempdir().unwrap();
    let endpoint = spawn_live_status_stub(&glance_rows());
    let out = isolated(Command::cargo_bin("kb").unwrap(), tmp.path())
        .args(["sessions", "status", "--daemon", &endpoint, "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let rows: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let rows = rows.as_array().unwrap();
    let first = rows
        .iter()
        .find(|r| r["session_id"].as_str().unwrap().starts_with("1111"))
        .unwrap();
    assert_eq!(first["name"], "fix the login redirect");
    assert_eq!(first["name_source"], "derived");
    assert_eq!(first["request"]["kind"], "question");
    assert_eq!(
        first["request"]["options"],
        serde_json::json!(["pg", "sqlite"])
    );
    let second = rows
        .iter()
        .find(|r| r["session_id"].as_str().unwrap().starts_with("2222"))
        .unwrap();
    for k in ["name", "name_source", "request"] {
        assert!(second.get(k).is_none(), "{k} must be absent: {second}");
    }
}
