//! A paused corpus says so: on `kb remember`, on the outbox replay, on
//! `kb proposals approve`, in `kb daemon doctor` and in `kb chores`. All
//! against a stand-in daemon.

use assert_cmd::Command;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;

const WARNING: &str = "warning: saved, but the corpus notes is paused, so no search or recall \
                       will find it until: kb resume --kb notes";

/// A daemon stand-in: every request is answered 200 with `body(path)`, and
/// `/api/events` with one frame.
fn stub(body: fn(&str) -> &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || answer(stream, body));
        }
    });
    url
}

fn answer(mut stream: TcpStream, body: fn(&str) -> &'static str) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request = String::new();
    if reader.read_line(&mut request).unwrap_or(0) == 0 {
        return;
    }
    let mut length = 0usize;
    let mut header = String::new();
    while reader.read_line(&mut header).unwrap_or(0) > 2 {
        if let Some((name, value)) = header.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap_or(0);
            }
        }
        header.clear();
    }
    // A POST body left unread would reset the connection on close.
    let mut sent = vec![0; length];
    let _ = reader.read_exact(&mut sent);
    let path = request.split(' ').nth(1).unwrap_or("").to_string();
    if path.starts_with("/api/events") {
        let _ = stream.write_all(
            b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\nevent: metrics.tick\ndata: {}\n\n",
        );
        let _ = stream.flush();
        std::thread::sleep(std::time::Duration::from_millis(300));
        return;
    }
    let body = body(&path);
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// `kb <args>` with a throwaway home; `(stdout, stderr)` of a run that exits 0.
fn kb(home: &Path, args: &[&str]) -> (String, String) {
    let out = Command::cargo_bin("kb")
        .unwrap()
        .env("HOME", home)
        .env("KB_HOME", home.join("kbhome"))
        .env("XDG_CACHE_HOME", home.join("cache"))
        .args(args)
        .assert()
        .success();
    let out = out.get_output();
    (
        String::from_utf8(out.stdout.clone()).unwrap(),
        String::from_utf8(out.stderr.clone()).unwrap(),
    )
}

fn paused_daemon(path: &str) -> &'static str {
    if path.ends_with("/approve") {
        r#"{"outcome":"approved","artifact_id":"0123456789ab","path":"m.html","paused":true}"#
    } else if path.ends_with("/artifacts") {
        r#"{"id":"0123456789ab","path":"m.html","paused":true}"#
    } else {
        "{}"
    }
}

fn older_daemon(path: &str) -> &'static str {
    if path.ends_with("/approve") {
        r#"{"outcome":"approved","artifact_id":"0123456789ab","path":"m.html"}"#
    } else if path.ends_with("/artifacts") {
        r#"{"id":"0123456789ab","path":"m.html"}"#
    } else {
        "{}"
    }
}

fn remember(home: &Path, url: &str, extra: &[&str]) -> (String, String) {
    let mut args = vec![
        "remember",
        "a fact",
        "--kb",
        "notes",
        "--no-session",
        "--daemon",
        url,
    ];
    args.extend_from_slice(extra);
    kb(home, &args)
}

#[test]
fn remember_into_a_paused_corpus_keeps_its_stdout_line_and_warns() {
    let home = tempfile::tempdir().unwrap();
    let url = stub(paused_daemon);
    let (out, err) = remember(home.path(), &url, &[]);
    assert_eq!(out, "remembered 0123456789ab  (m.html)\n");
    assert!(err.contains(WARNING), "{err}");

    let (out, _) = remember(home.path(), &url, &["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["paused"], true, "{v}");
    assert_eq!(v["kb"], "notes", "{v}");
}

#[test]
fn remember_against_a_daemon_without_the_field_says_nothing() {
    let home = tempfile::tempdir().unwrap();
    let (out, err) = remember(home.path(), &stub(older_daemon), &[]);
    assert_eq!(out, "remembered 0123456789ab  (m.html)\n");
    assert!(!err.contains("paused"), "{err}");
}

#[test]
fn a_replayed_write_and_an_approval_warn_too() {
    let home = tempfile::tempdir().unwrap();
    // Port 9 refuses the connection, so the write is spooled.
    let (out, _) = remember(home.path(), "http://127.0.0.1:9", &[]);
    assert!(out.is_empty() || out.starts_with("queued"), "{out}");
    let url = stub(paused_daemon);
    let (out, err) = kb(home.path(), &["outbox", "flush", "--daemon", &url]);
    assert!(out.contains("outbox: replayed 0123456789ab"), "{out}");
    assert!(err.contains(WARNING), "{err}");

    let (out, err) = kb(
        home.path(),
        &[
            "proposals",
            "approve",
            "p1",
            "--kb",
            "notes",
            "--daemon",
            &url,
        ],
    );
    assert!(out.contains("approved p1"), "{out}");
    assert!(err.contains(WARNING), "{err}");
}

fn doctor_answers(path: &str, kbs: &'static str) -> &'static str {
    if path.starts_with("/api/identity") {
        r#"{"name":"stub","version":"0.0.0","host":"test"}"#
    } else if path.starts_with("/api/kbs") {
        kbs
    } else if path.starts_with("/api/stats") {
        r#"{"total_docs":1,"kbs":[]}"#
    } else {
        "{}"
    }
}

/// `(verdict, status of "paused", its detail)`.
fn doctor(body: fn(&str) -> &'static str) -> (String, String, String) {
    let home = tempfile::tempdir().unwrap();
    let url = stub(body);
    let (out, _) = kb(
        home.path(),
        &["daemon", "doctor", "--endpoint", &url, "--json"],
    );
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let check = v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "paused")
        .expect("a paused check")
        .clone();
    let text = |v: &serde_json::Value| v.as_str().unwrap().to_string();
    (
        text(&v["verdict"]),
        text(&check["status"]),
        text(&check["detail"]),
    )
}

#[test]
fn doctor_names_a_paused_memory_corpus_and_is_not_healthy() {
    let (verdict, status, detail) = doctor(|p| {
        doctor_answers(
            p,
            r#"[{"name":"docs","paused":true,"memory_scope":null},{"name":"notes","paused":true,"memory_scope":"global"}]"#,
        )
    });
    assert_eq!(verdict, "degraded", "{detail}");
    assert_eq!(status, "warn");
    let memory = detail.find("notes (`kb resume --kb notes`)").unwrap();
    let ordinary = detail.find("docs (`kb resume --kb docs`)").unwrap();
    assert!(memory < ordinary, "memory corpora come first: {detail}");
}

#[test]
fn doctor_verdict_ignores_a_paused_ordinary_corpus() {
    let (verdict, status, detail) =
        doctor(|p| doctor_answers(p, r#"[{"name":"docs","paused":true,"memory_scope":null}]"#));
    assert_eq!(verdict, "healthy", "{detail}");
    assert_eq!(status, "skip");
    assert!(detail.contains("kb resume --kb docs"), "{detail}");

    let (verdict, status, _) =
        doctor(|p| doctor_answers(p, r#"[{"name":"docs","paused":false,"memory_scope":null}]"#));
    assert_eq!((verdict.as_str(), status.as_str()), ("healthy", "ok"));
}

#[test]
fn doctor_says_unknown_for_a_daemon_without_the_field() {
    let (_, status, detail) =
        doctor(|p| doctor_answers(p, r#"[{"name":"docs","memory_scope":null}]"#));
    assert_eq!(status, "skip");
    assert_eq!(detail, "unknown from this daemon");
}

fn chores(body: fn(&str) -> &'static str) -> serde_json::Value {
    let home = tempfile::tempdir().unwrap();
    let url = stub(body);
    let (out, _) = kb(home.path(), &["chores", "--json", "--daemon", &url]);
    serde_json::from_str(&out).unwrap()
}

fn paused_chores(v: &serde_json::Value) -> Vec<serde_json::Value> {
    v["due"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["id"] == "paused-memory")
        .cloned()
        .collect()
}

#[test]
fn chores_lists_a_paused_memory_corpus_only() {
    let v = chores(|p| {
        if p.starts_with("/api/kbs") {
            r#"[{"name":"docs","paused":true,"memory_scope":null},{"name":"notes","paused":true,"memory_scope":"global"}]"#
        } else {
            "{}"
        }
    });
    let due = paused_chores(&v);
    assert_eq!(due.len(), 1, "{v}");
    assert_eq!(due[0]["skill"], "`kb resume --kb notes`", "{v}");

    let v = chores(|p| {
        if p.starts_with("/api/kbs") {
            r#"[{"name":"docs","paused":true,"memory_scope":null},{"name":"notes","paused":false,"memory_scope":"global"}]"#
        } else {
            "{}"
        }
    });
    assert!(paused_chores(&v).is_empty(), "{v}");
}
