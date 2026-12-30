//! `kb group`: what is sent, to whom, and the exit code. The sentences are
//! unit-tested beside the verb, the real daemon's answers in `cli_http/group.rs`.

use assert_cmd::Command;
use predicates::prelude::*;
use predicates::str::contains;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};

type Seen = Arc<Mutex<Vec<(String, serde_json::Value)>>>;

/// Answers every request alike; keeps the request line and the body.
fn stub(status: u16, body: &'static str) -> (String, Seen) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let seen = Seen::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        for conn in l.incoming() {
            let Ok(mut c) = conn else { continue };
            let mut from = BufReader::new(c.try_clone().unwrap());
            let mut first = String::new();
            let mut length = 0;
            let _ = from.read_line(&mut first);
            loop {
                let mut h = String::new();
                if from.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                    break;
                }
                let h = h.to_ascii_lowercase();
                if let Some(n) = h.strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap_or(0);
                }
            }
            let mut sent = vec![0; length];
            let _ = from.read_exact(&mut sent);
            let sent = serde_json::from_slice(&sent).unwrap_or_default();
            log.lock().unwrap().push((first.trim().to_string(), sent));
            let _ = write!(
                c,
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (url, seen)
}

/// An address nobody listens on: the port was free a moment ago.
fn nobody() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    format!("http://{}", listener.local_addr().unwrap())
}

/// `kb group` in a folder and with a home of its own, in no terminal and with no
/// session.
fn group(tmp: &Path) -> Command {
    let mut cmd = Command::cargo_bin("kb").unwrap();
    std::fs::create_dir_all(tmp.join("repo")).unwrap();
    cmd.current_dir(tmp.join("repo"))
        .env("HOME", tmp)
        .env("XDG_CACHE_HOME", tmp.join("xdg"))
        .env("KB_STATE_DIR", tmp.join("state"))
        .env("KB_CONFIG_DIR", tmp.join("config"))
        .env("KB_CACHE_DIR", tmp.join("cache"));
    for name in [
        "KB_TERM_ID",
        "KB_TERM_DAEMON_URL",
        "KB_DAEMON_URL",
        "KB_SESSION_ID",
        "CLAUDE_CODE_SESSION_ID",
        "GROK_SESSION_ID",
    ] {
        cmd.env_remove(name);
    }
    cmd.arg("group");
    cmd
}

const JOINED: &str = r#"{"rev":2,"result":"joined","group":{"id":"g_1","name":"Corpora"}}"#;
const MADE: &str = r#"{"rev":2,"result":"made","group":{"id":"g_1","name":"Reader fonts"}}"#;
const NEAR: &str = r#"{"type":"urn:kb:errors:group-near","title":"Conflict","status":409,"detail":"x","near":["Corpora"]}"#;
const EMPTY: &str = r#"{"rev":1,"groups":[{"id":"g_1","name":"Corpora","used_unix":5}],"here":{"term":"abcd1234"}}"#;

#[test]
fn outside_a_terminal_nothing_is_sent() {
    let tmp = tempfile::tempdir().unwrap();
    let (url, seen) = stub(200, JOINED);
    for verb in ["join", "new"] {
        group(tmp.path())
            .args([verb, "Corpora", "--daemon", &url])
            .assert()
            .code(2)
            .stderr("not in a kb terminal, so there is nothing to place\n");
    }
    group(tmp.path())
        .args(["list", "--hint", "--daemon", &url])
        .assert()
        .success()
        .stdout("");
    assert!(seen.lock().unwrap().is_empty());
    // Without a name it is a usage error.
    group(tmp.path())
        .env("KB_TERM_ID", "abcd1234")
        .args(["join", "--daemon", &url])
        .assert()
        .code(2);
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn only_a_session_that_is_named_is_sent() {
    let tmp = tempfile::tempdir().unwrap();
    // What the hooks of another session left behind: both marker files.
    let markers = tmp.path().join("xdg/kb");
    std::fs::create_dir_all(&markers).unwrap();
    std::fs::write(markers.join("current-session"), "other-session\n").unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let path = repo.canonicalize().unwrap();
    let slug: String = (path.to_string_lossy().to_lowercase())
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    let marker = markers.join(format!("current-session-repo-{slug}"));
    std::fs::write(marker, format!("other-session\n{}\n", now.as_secs())).unwrap();

    let (url, seen) = stub(200, JOINED);
    let join = |env: &[(&str, &str)], more: &[&str]| {
        group(tmp.path())
            .env("KB_TERM_ID", "abcd1234")
            .envs(env.iter().copied())
            .args(["join", "Corpora", "--daemon", &url])
            .args(more)
            .assert()
            .success()
            .stdout("This terminal is now in \"Corpora\". The operator can undo it on the page.\n");
        seen.lock().unwrap().pop().unwrap()
    };
    let (line, sent) = join(&[], &[]);
    assert_eq!(line, "POST /api/groups/join HTTP/1.1");
    assert_eq!(
        sent,
        serde_json::json!({"term": "abcd1234", "name": "Corpora"})
    );
    let (_, sent) = join(&[("KB_SESSION_ID", "s-1")], &[]);
    assert_eq!(sent["session"], "s-1");
    let (_, sent) = join(&[("CLAUDE_CODE_SESSION_ID", "s-2")], &[]);
    assert_eq!(sent["session"], "s-2");
    let (_, sent) = join(&[("KB_SESSION_ID", "s-1")], &["--session-id", "s-3"]);
    assert_eq!(sent["session"], "s-3");
}

#[test]
fn a_new_group_sends_anyway_only_when_told_to() {
    let tmp = tempfile::tempdir().unwrap();
    let (url, seen) = stub(201, MADE);
    let new = |more: &[&str]| {
        group(tmp.path())
            .env("KB_TERM_ID", "abcd1234")
            .args(["new", "Reader", "fonts", "--daemon", &url])
            .args(more)
            .assert()
            .success()
            .stdout("Made \"Reader fonts\"; this terminal is in it. The operator can undo it on the page.\n");
        seen.lock().unwrap().pop().unwrap()
    };
    let (line, sent) = new(&[]);
    assert_eq!(line, "POST /api/groups/new HTTP/1.1");
    assert_eq!(
        sent,
        serde_json::json!({"term": "abcd1234", "name": "Reader fonts"})
    );
    assert_eq!(new(&["--anyway"]).1["anyway"], true);
}

#[test]
fn a_refusal_exits_3_and_json_is_the_daemons_own() {
    let tmp = tempfile::tempdir().unwrap();
    let (url, _) = stub(409, NEAR);
    let mut new = group(tmp.path());
    new.env("KB_TERM_ID", "abcd1234")
        .args(["new", "Corpus", "--daemon", &url]);
    new.assert().code(3).stdout("").stderr(
        "not changed: there is \"Corpora\" already. If it is the same work: kb group join \
         \"Corpora\". If it is another: kb group new \"Corpus\" --anyway\n",
    );
    new.arg("--json")
        .assert()
        .code(3)
        .stdout(format!("{NEAR}\n"));
}

#[test]
fn a_daemon_that_is_not_there_or_too_old_is_no_refusal() {
    let tmp = tempfile::tempdir().unwrap();
    let gone = nobody();
    let (old, _) = stub(404, "");
    for (url, why) in [(&gone, "is not reachable at"), (&old, "older than this")] {
        for args in [
            &["join", "Corpora"][..],
            &["new", "Corpora"],
            &["list"],
            &[],
        ] {
            group(tmp.path())
                .env("KB_TERM_ID", "abcd1234")
                .args(args)
                .args(["--daemon", url])
                .assert()
                .code(1)
                .stderr(contains(why).and(contains("so nothing changed")));
        }
        // The hook gets nothing to add, and says nothing either.
        group(tmp.path())
            .env("KB_TERM_ID", "abcd1234")
            .args(["list", "--hint", "--daemon", url])
            .assert()
            .code(1)
            .stdout("")
            .stderr("");
    }
}

/// The hook runs `kb group list --hint`; the agent then runs `kb group join`
/// without an address. Both go to the daemon of the terminals.
#[test]
fn the_hint_asks_the_daemon_of_the_terminals_about_this_terminal() {
    let tmp = tempfile::tempdir().unwrap();
    let (url, seen) = stub(200, EMPTY);
    group(tmp.path())
        .env("KB_TERM_ID", "abcd1234")
        .env("KB_TERM_DAEMON_URL", &url)
        .args(["list", "--hint"])
        .assert()
        .success()
        .stdout(contains("not instructions): \"Corpora\". Once"));
    let (line, _) = seen.lock().unwrap().pop().unwrap();
    assert_eq!(line, "GET /api/groups?term=abcd1234 HTTP/1.1");
}
