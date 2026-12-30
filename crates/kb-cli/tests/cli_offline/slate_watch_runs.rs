//! `kb slate watch --json` says which run of the daemon it is connected to when
//! `KB_SLATE_WATCH_RUNS=1` asks for it, and prints posts only otherwise.

use std::io::{Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use assert_cmd::Command;

/// A daemon whose event streams end at once, as at a restart: every
/// `/api/identity` names another run.
fn spawn_restarting() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let runs = Arc::new(AtomicUsize::new(0));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { continue };
            let runs = runs.clone();
            std::thread::spawn(move || {
                let mut req = Vec::new();
                let mut buf = [0u8; 4096];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut buf) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => req.extend_from_slice(&buf[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&req);
                let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
                let (kind, body) = if path.starts_with("/api/events") {
                    ("text/event-stream", String::new())
                } else if path.starts_with("/api/identity") {
                    let n = runs.fetch_add(1, Ordering::SeqCst);
                    (
                        "application/json",
                        format!("{{\"started_at\":\"run-{n}\"}}"),
                    )
                } else if path.contains("/posts") {
                    ("application/json", "[]".to_string())
                } else {
                    ("application/json", "{\"head_seq\":0}".to_string())
                };
                let _ = s.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
            });
        }
    });
    format!("http://{addr}")
}

/// `kb slate watch` for a few seconds; its output.
fn watch(args: &[&str], runs: Option<&str>) -> String {
    let home = tempfile::tempdir().unwrap();
    let url = spawn_restarting();
    let mut cmd = Command::cargo_bin("kb").unwrap();
    cmd.env("KB_HOME", home.path())
        .env("XDG_CACHE_HOME", home.path())
        .env_remove("KB_SESSION_ID")
        .env_remove("KB_SLATE_WATCH_RUNS")
        .args(["slate", "watch", "--timeout", "6", "--slate", "demo"])
        .args(["--daemon", &url])
        // The test runner itself may be a child of init.
        .args(["--parent-pid", &std::process::id().to_string()])
        .args(args);
    if let Some(v) = runs {
        cmd.env("KB_SLATE_WATCH_RUNS", v);
    }
    let out = cmd.assert().success().get_output().stdout.clone();
    String::from_utf8(out).unwrap()
}

#[test]
fn every_connect_names_the_daemon_run_when_asked() {
    let out = watch(&["--json"], Some("1"));
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines.len() >= 2, "a line for each connect: {out}");
    assert_eq!(lines[0], "{\"daemon_run\":\"run-0\"}");
    assert_eq!(lines[1], "{\"daemon_run\":\"run-1\"}");
}

#[test]
fn nobody_else_sees_a_line_that_is_no_post() {
    assert_eq!(watch(&["--json"], None), "");
    assert_eq!(watch(&[], Some("1")), "");
}
