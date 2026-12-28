//! `kb inbox` against a daemon stand-in: oldest wait first inside a lane, a
//! per-lane limit with a count of the rest, and a lane that could not be read
//! named as not checked.

use assert_cmd::Command;
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

/// Answers every GET from `route(path)` and records the request heads.
fn fake_daemon(route: fn(&str) -> (u16, &'static str)) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let log = Arc::clone(&log);
            std::thread::spawn(move || answer(stream, route, &log));
        }
    });
    (url, seen)
}

fn answer(
    mut stream: TcpStream,
    route: fn(&str) -> (u16, &'static str),
    seen: &Mutex<Vec<String>>,
) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut head = String::new();
    if reader.read_line(&mut head).unwrap_or(0) == 0 {
        return;
    }
    let path = head.split(' ').nth(1).unwrap_or("").to_string();
    let mut line = String::new();
    while reader.read_line(&mut line).unwrap_or(0) > 2 {
        head.push_str(&line);
        line.clear();
    }
    seen.lock().unwrap().push(head);
    let (status, body) = route(&path);
    let _ = write!(
        stream,
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
}

fn everything(path: &str) -> (u16, &'static str) {
    let body = match path {
        p if p.starts_with("/api/sessions/live-status") => {
            r#"{"sessions":[{"session_id":"s1","harness":"claude","blocked":true,"blocked_since_unix":100,"name":"build","term":"t1","request":{"kind":"question","question":"ship it?"}}]}"#
        }
        p if p.starts_with("/api/inbox") => {
            r#"{"total_open":6,"items":[{"kb":"docs","artifact_id":"a3","comment_id":"c3","title":"newest","excerpt":"x","updated_at":300,"author":"claude","reply_count":0},{"kb":"docs","artifact_id":"a1","comment_id":"c1","title":"oldest","excerpt":"x","updated_at":100,"author":"claude","reply_count":0},{"kb":"docs","artifact_id":"a2","comment_id":"c2","title":"middle","excerpt":"x","updated_at":200,"author":"claude","reply_count":0},{"kb":"docs","artifact_id":"a4","comment_id":"c4","title":"operators-own","excerpt":"x","updated_at":10,"author":"you","reply_count":0},{"kb":"docs","artifact_id":"a5","comment_id":"c5","title":"already-answered","excerpt":"x","updated_at":20,"author":"claude","reply_count":1},{"kb":"docs","artifact_id":"a6","comment_id":"c6","title":"from-a-link","excerpt":"x","updated_at":400,"author":"you","reply_count":0,"user":"kindle.0a0a0a0a@reader"}]}"#
        }
        "/api/slates" => r#"[{"slug":"proj","ask_for_you":1},{"slug":"quiet","ask_for_you":0}]"#,
        p if p.starts_with("/api/slates/proj") => {
            r#"{"sections":{"ask":[{"seq":7,"to":"you","answers":0,"age_secs":60,"line":"which port?","who":{"tag":"claude/ab12"}}]}}"#
        }
        "/api/proposals" => {
            r#"{"total":1,"items":[{"id":"p-1","kb":"memory","created_at":70,"title":"keep this"}]}"#
        }
        p if p.starts_with("/api/guest/drops") => {
            r#"{"drops":[{"id":"d-aaaa1111","grant":"0a1b2c3d","created":50,"bytes":12,"grant_state":"live","title":"GUEST-TITLE","note":"GUEST-NOTE","tags":["GUEST-TAG"]}],"next_cursor":null}"#
        }
        p if p.starts_with("/api/dispatch") => {
            r#"{"items":[{"id":"d-12","at":80,"expires_at":4102444800,"text":"run the check"}],"next_cursor":null}"#
        }
        _ => "{}",
    };
    (200, body)
}

fn run(url: &str, extra: &[&str]) -> String {
    let home = tempfile::tempdir().unwrap();
    let out = Command::cargo_bin("kb")
        .unwrap()
        .env("KB_HOME", home.path())
        .args(["inbox", "--daemon", url])
        .args(extra)
        .assert()
        .success();
    String::from_utf8(out.get_output().stdout.clone()).unwrap()
}

#[test]
fn each_lane_lists_its_oldest_wait_first_and_counts_the_rest() {
    let (url, seen) = fake_daemon(everything);
    let text = run(&url, &["--limit", "2"]);
    let oldest = text.find("oldest: x").expect(&text);
    let middle = text.find("middle: x").expect(&text);
    assert!(oldest < middle, "{text}");
    assert!(!text.contains("newest: x"), "{text}");
    assert!(text.contains("comments for you: 4\n"), "{text}");
    // Every printed command names the daemon this run read.
    let at = format!(" --daemon '{url}'");
    assert!(
        text.contains(&format!("2 more → kb comments inbox --limit 500{at}")),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "2 other open comments → kb comments inbox --limit 500{at}"
        )),
        "{text}"
    );
    assert!(
        text.contains(&format!("kb comments show docs a1{at}")),
        "{text}"
    );
    assert!(text.contains(&format!("{url}/terminals/t1")), "{text}");
    assert!(text.contains(&format!("{url}/slates/proj")), "{text}");
    assert!(!text.contains("--as you"), "{text}");
    assert!(
        text.contains(&format!("kb dispatch show d-12{at}")),
        "{text}"
    );
    assert!(
        text.contains(&format!("{url}/inbox")) && text.contains(&format!("{url}/guests")),
        "{text}"
    );
    // A decision that is the operator's is never printed as a command.
    for verb in ["proposals approve", "proposals reject", "guest reject"] {
        assert!(!text.contains(verb), "{text}");
    }
    assert!(!text.contains("GUEST-"), "{text}");
    assert!(!text.contains("not checked"), "{text}");

    let seen = seen.lock().unwrap().join("\n").to_lowercase();
    assert!(!seen.contains("/api/terms"), "{seen}");
    assert!(!seen.contains("x-kb-intent"), "{seen}");
    assert!(!seen.contains("/api/slates/quiet"), "{seen}");
}

#[test]
fn comments_that_wait_for_someone_else_are_only_counted() {
    let (url, _) = fake_daemon(everything);
    let text = run(&url, &[]);
    assert!(text.contains("from-a-link (reader link"), "{text}");
    assert!(!text.contains("operators-own"), "{text}");
    assert!(!text.contains("already-answered"), "{text}");

    let v: Value = serde_json::from_str(&run(&url, &["--json"])).unwrap();
    assert_eq!(v["lanes"][2]["total"], 4);
    assert_eq!(v["lanes"][2]["others"], 2);
    assert!(!v.to_string().contains("--as you"), "{v}");
}

#[test]
fn a_lane_that_is_off_refused_or_failed_is_named_not_shown_empty() {
    let (url, _) = fake_daemon(|path| match path {
        p if p.starts_with("/api/dispatch") => (404, ""),
        p if p.starts_with("/api/inbox") => (403, r#"{"detail":"not for you"}"#),
        "/api/proposals" => (500, ""),
        p => everything(p),
    });
    let text = run(&url, &[]);
    assert!(
        text.contains("dispatch cards: not checked (off: [dispatch]"),
        "{text}"
    );
    assert!(
        text.contains("comments for you: not checked (refused: HTTP 403: not for you)"),
        "{text}"
    );
    assert!(
        text.contains("memory proposals: not checked (failed: HTTP 500)"),
        "{text}"
    );
    assert!(
        text.contains("not checked: dispatch, comments, proposals"),
        "{text}"
    );

    let v: Value = serde_json::from_str(&run(&url, &["--json"])).unwrap();
    assert_eq!(
        v["not_checked"],
        serde_json::json!(["dispatch", "comments", "proposals"])
    );
    assert_eq!(v["lanes"][1]["status"], "off");
    assert!(v["lanes"][1]["items"].is_null(), "{v}");
    assert!(!v.to_string().contains("GUEST-"), "{v}");
}

#[test]
fn an_unreachable_daemon_is_an_error() {
    Command::cargo_bin("kb")
        .unwrap()
        .args(["inbox", "--daemon", "http://127.0.0.1:1"])
        .assert()
        .failure();
}
