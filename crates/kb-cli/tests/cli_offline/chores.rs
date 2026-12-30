//! `kb chores --line` is called from a SessionStart hook (v0.44 F10): with
//! the daemon down it must exit 0 and print NOTHING (no error into the
//! session), while the plain verb still reports the failure.

use assert_cmd::Command;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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

/// A daemon stand-in: answers every GET from `body(path)` after `delay(path)`,
/// one thread per connection, and records the paths plus the highest number of
/// requests it held open at once. The bodies "500", "429" and "404" are sent as
/// that status, [`HANG_UP`] closes the connection without an answer.
struct FakeDaemon {
    url: String,
    seen: Arc<Mutex<Vec<String>>>,
    peak: Arc<AtomicUsize>,
}

const HANG_UP: &str = "hang up";

/// Two undistilled sessions and eight memories to triage.
fn work_due(path: &str) -> &'static str {
    if path.starts_with("/api/sessions") {
        r#"{"sessions":[{},{}]}"#
    } else if path.starts_with("/api/memory/triage") {
        r#"{"items":[{},{},{},{},{},{},{},{}]}"#
    } else {
        nothing_due(path)
    }
}

/// Every queue answers, and every one is empty.
fn nothing_due(path: &str) -> &'static str {
    if path.starts_with("/api/sessions") {
        r#"{"sessions":[]}"#
    } else if path.starts_with("/api/kbs") {
        r#"[{"name":"docs"}]"#
    } else if path.starts_with("/api/slates") {
        "[]"
    } else {
        r#"{"items":[]}"#
    }
}

fn fake_daemon(body: fn(&str) -> &'static str, delay: fn(&str) -> Duration) -> FakeDaemon {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let peak = Arc::new(AtomicUsize::new(0));
    let open = Arc::new(AtomicUsize::new(0));
    let (s, p) = (Arc::clone(&seen), Arc::clone(&peak));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (s, p, open) = (Arc::clone(&s), Arc::clone(&p), Arc::clone(&open));
            std::thread::spawn(move || answer(stream, body, delay, &s, &p, &open));
        }
    });
    FakeDaemon { url, seen, peak }
}

fn answer(
    mut stream: TcpStream,
    body: fn(&str) -> &'static str,
    delay: fn(&str) -> Duration,
    seen: &Mutex<Vec<String>>,
    peak: &AtomicUsize,
    open: &AtomicUsize,
) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request = String::new();
    if reader.read_line(&mut request).unwrap_or(0) == 0 {
        return;
    }
    let mut header = String::new();
    while reader.read_line(&mut header).unwrap_or(0) > 2 {
        header.clear();
    }
    let path = request.split(' ').nth(1).unwrap_or("").to_string();
    seen.lock().unwrap().push(path.clone());
    peak.fetch_max(open.fetch_add(1, SeqCst) + 1, SeqCst);
    std::thread::sleep(delay(&path));
    open.fetch_sub(1, SeqCst);
    let body = body(&path);
    let status = match body {
        HANG_UP => return,
        "500" | "429" | "404" => body,
        _ => "200",
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// `kb chores --line` against `url` with its cache in `cache`; stdout.
fn line(url: &str, cache: &Path) -> String {
    let out = Command::cargo_bin("kb")
        .unwrap()
        .args(["chores", "--line", "--daemon", url])
        .env("XDG_CACHE_HOME", cache)
        .assert()
        .success();
    String::from_utf8(out.get_output().stdout.clone()).unwrap()
}

#[test]
fn a_line_already_shown_today_asks_the_daemon_nothing() {
    let daemon = fake_daemon(work_due, |_| Duration::ZERO);
    let cache = tempfile::tempdir().unwrap();
    let first = line(&daemon.url, cache.path());
    assert!(first.contains("2 due (distill, memory-triage)"), "{first}");
    let asked = daemon.seen.lock().unwrap().len();
    assert!(asked > 0);
    assert_eq!(line(&daemon.url, cache.path()), "");
    let after = daemon.seen.lock().unwrap().clone();
    assert_eq!(
        after.len(),
        asked,
        "a second --line made requests: {after:?}"
    );
}

#[test]
fn a_nothing_due_answer_asks_the_daemon_nothing_for_an_hour() {
    let daemon = fake_daemon(nothing_due, |_| Duration::ZERO);
    let cache = tempfile::tempdir().unwrap();
    let asked = || daemon.seen.lock().unwrap().len();
    assert_eq!(line(&daemon.url, cache.path()), "");
    let first = asked();
    assert!(first > 0);
    assert_eq!(line(&daemon.url, cache.path()), "");
    assert_eq!(asked(), first, "a second --line made requests");

    // An hour later a chore may have become due.
    let stamp = cache.path().join("kb/chores-line-quiet");
    let text = std::fs::read_to_string(&stamp).unwrap();
    let (at, dir) = text.split_once('\n').unwrap();
    let hour_ago = at.parse::<i64>().unwrap() - 3_600;
    std::fs::write(&stamp, format!("{hour_ago}\n{dir}")).unwrap();
    assert_eq!(line(&daemon.url, cache.path()), "");
    assert!(asked() > first, "an old answer still stood");
}

#[test]
fn the_lanes_are_read_at_the_same_time_and_the_triage_queue_alone_at_the_end() {
    let daemon = fake_daemon(work_due, |path| match path {
        "/api/identity" => Duration::ZERO,
        _ => Duration::from_millis(300),
    });
    let cache = tempfile::tempdir().unwrap();
    line(&daemon.url, cache.path());
    let peak = daemon.peak.load(SeqCst);
    assert!(peak >= 3, "at most {peak} request(s) were open at once");
    let seen = daemon.seen.lock().unwrap();
    assert_eq!(seen.last().unwrap(), "/api/memory/triage", "{seen:?}");
}

/// The hook kills the call after 3 s: a lane that cannot answer in time is
/// named as not checked, and the line still goes out and stamps the day.
#[test]
fn a_lane_slower_than_the_hook_allows_does_not_cost_the_line() {
    let daemon = fake_daemon(work_due, |path| match path {
        "/api/memory/triage" => Duration::from_secs(30),
        _ => Duration::ZERO,
    });
    let cache = tempfile::tempdir().unwrap();
    let started = Instant::now();
    let text = line(&daemon.url, cache.path());
    // Generous for a loaded machine, yet under the full form's 10 s timeout.
    let took = started.elapsed();
    assert!(took < Duration::from_secs(8), "waited {took:?}");
    assert!(
        text.contains("1 due (distill); not checked: memory-triage"),
        "{text}"
    );
    assert!(cache.path().join("kb/chores-line-day").is_file());
}

/// `body` has work in the triage queue and a distill queue that cannot be read.
fn distill_is_named(body: fn(&str) -> &'static str) {
    let daemon = fake_daemon(body, |_| Duration::ZERO);
    let cache = tempfile::tempdir().unwrap();
    let text = line(&daemon.url, cache.path());
    assert!(
        text.contains("1 due (memory-triage); not checked: distill — run"),
        "{text}"
    );
    assert!(cache.path().join("kb/chores-line-day").is_file());
}

#[test]
fn a_lane_that_answers_with_an_error_is_named() {
    distill_is_named(|path| match path {
        p if p.starts_with("/api/sessions") => "500",
        p => work_due(p),
    });
}

#[test]
fn a_lane_whose_connection_is_cut_is_named() {
    distill_is_named(|path| match path {
        p if p.starts_with("/api/sessions") => HANG_UP,
        p => work_due(p),
    });
}

#[test]
fn a_lane_that_answers_nonsense_is_named() {
    distill_is_named(|path| match path {
        p if p.starts_with("/api/sessions") => "{}",
        p => work_due(p),
    });
}

#[test]
fn failing_lanes_are_never_taken_for_nothing_due() {
    let daemon = fake_daemon(
        |path| match path {
            "/api/memory/triage" => "429",
            p if p.starts_with("/api/kbs") => "500",
            p => nothing_due(p),
        },
        |_| Duration::ZERO,
    );
    let cache = tempfile::tempdir().unwrap();
    let text = line(&daemon.url, cache.path());
    // `resurface` reads twice and is named once.
    assert!(
        text.contains("0 due; not checked: memory-triage, paused, resurface — run"),
        "{text}"
    );
    // Said once, and asked again after an hour, not on the next day.
    assert!(cache.path().join("kb/chores-line-quiet").exists());
    assert!(!cache.path().join("kb/chores-line-day").exists());
}

/// What fails for good would be named every day: a route or a permission the
/// daemon does not have, `resurface` without one kb to ask, and the weekly note,
/// which `--line` skips on purpose.
#[test]
fn a_lane_off_by_configuration_is_not_named() {
    let daemon = fake_daemon(
        |path| match path {
            "/api/slates" => "404",
            p if p.starts_with("/api/kbs") => r#"[{"name":"a"},{"name":"b"}]"#,
            // A daemon that does not say which build it is.
            "/api/identity" => "{}",
            p => work_due(p),
        },
        |_| Duration::ZERO,
    );
    let cache = tempfile::tempdir().unwrap();
    let text = line(&daemon.url, cache.path());
    assert!(
        text.contains("2 due (distill, memory-triage) — run"),
        "{text}"
    );
}

/// It answered the first probe and nothing after it: as silent as a daemon that
/// was down, and asked again by the next session start.
#[test]
fn a_daemon_that_goes_away_during_the_reads_is_silent() {
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    let daemon = fake_daemon(
        |path| match ASKED.fetch_add(1, SeqCst) {
            0 => nothing_due(path),
            _ => HANG_UP,
        },
        |_| Duration::ZERO,
    );
    let cache = tempfile::tempdir().unwrap();
    assert_eq!(line(&daemon.url, cache.path()), "");
    assert!(ASKED.load(SeqCst) > 1, "no lane was read");
    assert!(!cache.path().join("kb/chores-line-day").exists());
    assert!(!cache.path().join("kb/chores-line-quiet").exists());
}
