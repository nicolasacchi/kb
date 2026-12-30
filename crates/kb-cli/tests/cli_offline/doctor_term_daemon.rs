//! `kb doctor --hooks` rows for terminals on a daemon of their own, and where
//! `kb tell` goes then: two stub daemons, HOME and KB_HOME in tempdirs.

use assert_cmd::Command;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};

type Seen = Arc<Mutex<Vec<String>>>;

/// Answers identity, kbs and a tell; keeps the head of every request.
fn stub(identity: &'static str, kbs: &'static str) -> (String, Seen) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let seen = Seen::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        for conn in l.incoming() {
            let Ok(mut c) = conn else { continue };
            let mut buf = [0u8; 8192];
            let n = c.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
            let line = req.lines().next().unwrap_or("").to_string();
            log.lock().unwrap().push(req);
            let (code, body) = if line.contains("/api/identity") {
                (200, identity)
            } else if line.contains("/api/kbs") {
                (200, kbs)
            } else {
                (404, "{}")
            };
            let _ = write!(
                c,
                "HTTP/1.1 {code} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (url, seen)
}

const SHARED: &str = r#"{"name":"kb","state_instance":"i-shared","terminal":{"enabled":false}}"#;
const TERM: &str = r#"{"name":"terminal","state_instance":"i-term","terminal":{"enabled":true}}"#;
const SESSIONS: &str = r#"[{"name":"sessions","default_search_category":"memory-session"}]"#;

fn kb(tmp: &Path) -> Command {
    let mut cmd = Command::cargo_bin("kb").unwrap();
    std::fs::create_dir_all(tmp.join("home")).unwrap();
    std::fs::create_dir_all(tmp.join("repo")).unwrap();
    std::fs::create_dir_all(tmp.join("bin")).unwrap();
    std::fs::create_dir_all(tmp.join("config")).unwrap();
    std::fs::write(tmp.join("config/token"), "shared-tok\n").unwrap();
    cmd.env("HOME", tmp.join("home"))
        .env("PATH", tmp.join("bin"))
        .env("KB_STATE_DIR", tmp.join("state"))
        .env("KB_CONFIG_DIR", tmp.join("config"))
        .env("KB_CACHE_DIR", tmp.join("cache"));
    for name in [
        "KB_HOME",
        "KB_DAEMON_URL",
        "KB_TERM_DAEMON_URL",
        "KB_TERM_TOKEN_FILE",
        "KB_TERM_ID",
        "OMP_AGENT_DIR",
        "PI_CODING_AGENT_DIR",
        "CLAUDE_CONFIG_DIR",
    ] {
        cmd.env_remove(name);
    }
    cmd
}

/// The `term-daemon-*` rows as `(id, status, detail)`.
fn rows(tmp: &Path, shared: &str, env: &[(&str, &str)]) -> Vec<(String, String, String)> {
    let out = kb(tmp)
        .env("KB_DAEMON_URL", shared)
        .envs(env.iter().copied())
        .args(["doctor", "--hooks", "--json", "--daemon", shared, "--repo"])
        .arg(tmp.join("repo"))
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
    v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (text(&c["id"]), text(&c["status"]), text(&c["detail"])))
        .filter(|(id, _, _)| id.starts_with("term-daemon-"))
        .collect()
}

fn statuses(rows: &[(String, String, String)]) -> Vec<&str> {
    rows.iter().map(|(_, status, _)| status.as_str()).collect()
}

#[test]
fn the_rows_appear_only_with_a_second_daemon_and_show_both_addresses() {
    let t = tempfile::tempdir().unwrap();
    let (shared, shared_seen) = stub(SHARED, SESSIONS);
    let (term, term_seen) = stub(TERM, SESSIONS);
    assert!(rows(t.path(), &shared, &[]).is_empty());

    let token = t.path().join("term-token");
    std::fs::write(&token, "term-tok\n").unwrap();
    let got = rows(
        t.path(),
        &shared,
        &[
            ("KB_TERM_DAEMON_URL", &term),
            ("KB_TERM_TOKEN_FILE", token.to_str().unwrap()),
        ],
    );
    assert_eq!(statuses(&got), ["pass", "pass", "pass"], "{got:?}");
    assert!(got[0].2.contains(&shared) && got[0].2.contains(&term));
    assert!(!format!("{got:?}").contains("term-tok"));

    // Each daemon saw its own token and never the other's.
    let shared_seen = shared_seen.lock().unwrap().join("\n");
    let term_seen = term_seen.lock().unwrap().join("\n");
    assert!(shared_seen.contains("bearer shared-tok") && !shared_seen.contains("term-tok"));
    assert!(term_seen.contains("bearer term-tok") && !term_seen.contains("shared-tok"));
    // No terminal route is asked.
    assert!(!term_seen.contains("/api/terms"));
}

#[test]
fn a_terminal_daemon_that_is_not_ready_is_a_warning() {
    let t = tempfile::tempdir().unwrap();
    let (shared, _) = stub(SHARED, SESSIONS);
    let (off, _) = stub(SHARED, "[]");
    let got = rows(t.path(), &shared, &[("KB_TERM_DAEMON_URL", &off)]);
    // Same instance id as the shared one in this stub, and no sessions corpus.
    assert_eq!(statuses(&got), ["pass", "warn", "warn"], "{got:?}");

    let got = rows(
        t.path(),
        &shared,
        &[("KB_TERM_DAEMON_URL", "https://term.example")],
    );
    assert_eq!(statuses(&got), ["warn"], "{got:?}");
    let got = rows(t.path(), &shared, &[("KB_TERM_DAEMON_URL", &shared)]);
    assert_eq!(statuses(&got), ["warn"], "{got:?}");
}

#[test]
fn tell_goes_to_the_daemon_of_the_terminals_without_the_other_token() {
    let t = tempfile::tempdir().unwrap();
    let (shared, shared_seen) = stub(SHARED, SESSIONS);
    let (term, term_seen) = stub(TERM, SESSIONS);
    let tell = |vars: &[(&str, &str)]| {
        kb(t.path())
            .env("KB_TERM_ID", "abcd1234")
            .env("KB_DAEMON_URL", &shared)
            .envs(vars.iter().copied())
            .args(["tell", "It is live"])
            .output()
            .unwrap()
    };
    tell(&[("KB_TERM_DAEMON_URL", &term)]);
    let seen = term_seen.lock().unwrap().join("\n");
    assert!(seen.starts_with("post /api/"), "{seen}");
    assert!(!seen.contains("authorization"), "{seen}");
    assert!(shared_seen.lock().unwrap().is_empty());

    // Refused, and not sent to the other daemon instead.
    let out = tell(&[("KB_TERM_DAEMON_URL", "https://term.example")]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("KB_TERM_DAEMON_URL"));
    assert!(shared_seen.lock().unwrap().is_empty());
}
