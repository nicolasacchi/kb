//! `kb tell`: what an agent learns from the exit code when nothing was sent. The
//! sentences for a daemon that answers are unit-tested beside the verb.

use assert_cmd::Command;
use predicates::str::contains;
use std::path::Path;

fn tell(tmp: &Path) -> Command {
    let mut cmd = Command::cargo_bin("kb").unwrap();
    cmd.env("KB_STATE_DIR", tmp.join("state"))
        .env("KB_CONFIG_DIR", tmp.join("config"))
        .env("KB_CACHE_DIR", tmp.join("cache"))
        .env_remove("KB_TERM_ID")
        .arg("tell");
    cmd
}

/// An address nobody listens on: the port was free a moment ago.
fn nobody() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    format!("http://{}", listener.local_addr().unwrap())
}

#[test]
fn without_a_terminal_or_a_line_it_is_a_usage_error() {
    let tmp = tempfile::tempdir().unwrap();
    let daemon = nobody();
    tell(tmp.path())
        .args(["It is live", "--daemon", &daemon])
        .assert()
        .code(2)
        .stderr(contains("KB_TERM_ID"));
    tell(tmp.path())
        .env("KB_TERM_ID", "abcd1234")
        .assert()
        .code(2);
}

#[test]
fn a_daemon_that_is_not_there_is_told_from_a_refusal() {
    let tmp = tempfile::tempdir().unwrap();
    let daemon = nobody();
    tell(tmp.path())
        .env("KB_TERM_ID", "abcd1234")
        .args(["It", "is", "live", "--daemon", &daemon])
        .assert()
        .code(1)
        .stderr(contains("not reachable"));
    tell(tmp.path())
        .args(["It is live", "--term", "abcd1234", "--json"])
        .args(["--daemon", &daemon])
        .assert()
        .code(1)
        .stdout(contains("\"exit\":1"));
}

/// The session-start hook asks this before it tells an agent of the verb.
#[test]
fn help_is_a_success() {
    let tmp = tempfile::tempdir().unwrap();
    tell(tmp.path())
        .arg("--help")
        .assert()
        .success()
        .stdout(contains("--term"));
}
