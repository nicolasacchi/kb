//! `kb chores --line` is called from a SessionStart hook (v0.44 F10): with
//! the daemon down it must exit 0 and print NOTHING (no error into the
//! session), while the plain verb still reports the failure.

use assert_cmd::Command;

/// A port nothing listens on; `detect_daemon` fails fast (connection refused).
const DEAD: &str = "http://127.0.0.1:1";

#[test]
fn line_is_silent_and_exit_zero_when_the_daemon_is_down() {
    let cache = tempfile::tempdir().unwrap();
    Command::cargo_bin("kb")
        .unwrap()
        .env("XDG_CACHE_HOME", cache.path())
        .args(["chores", "--line", "--daemon", DEAD])
        .assert()
        .success()
        .stdout("")
        .stderr("");
}

#[test]
fn plain_chores_still_reports_an_unreachable_daemon() {
    Command::cargo_bin("kb")
        .unwrap()
        .args(["chores", "--daemon", DEAD])
        .assert()
        .failure();
}

/// The hook calls this at every session start, and most of them fall on a day
/// whose line was already printed: that case must not reach the daemon at all.
/// Nobody answers on the listener, so a request shows up as a connection.
#[test]
fn line_does_not_contact_the_daemon_once_it_was_printed_today() {
    let contacted = |stamp: Option<&str>| {
        let cache = tempfile::tempdir().unwrap();
        std::fs::create_dir(cache.path().join("kb")).unwrap();
        if let Some(day) = stamp {
            std::fs::write(cache.path().join("kb/chores-line-day"), day).unwrap();
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        Command::cargo_bin("kb")
            .unwrap()
            .env("XDG_CACHE_HOME", cache.path())
            .args(["chores", "--line", "--daemon", &url])
            .assert()
            .success()
            .stdout("")
            .stderr("");
        listener.accept().is_ok()
    };
    assert!(contacted(None), "without a stamp the daemon is asked");
    assert!(contacted(Some("2020-01-01")), "an old stamp does not count");

    let today = || chrono::Utc::now().format("%Y-%m-%d").to_string();
    let mut day = today();
    let mut asked = contacted(Some(&day));
    if today() != day {
        // Midnight passed under the run, so the stamp was yesterday's.
        day = today();
        asked = contacted(Some(&day));
    }
    assert!(!asked, "today's line was already printed");
}
