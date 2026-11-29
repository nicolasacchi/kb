//! `kb doctor --hooks` status-lane rows, end to end against a DEAD daemon or
//! a tiny stub daemon, and a synthetic checkout. HOME, PI_CODING_AGENT_DIR,
//! CLAUDE_CONFIG_DIR and KB_HOME point at tempdirs. The dead daemon already
//! WARNs `daemon-sessions-kb`, so assertions are on the four status-lane rows
//! (and on the exit code as a function of ALL rows).

use assert_cmd::Command;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;

/// A canned daemon: `/api/kbs` lists a sessions corpus, live-status answers
/// `(status, body)`, anything else 404s. Detached thread; dies with the test
/// process.
fn stub_daemon(live_status: (u16, &'static str)) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for conn in l.incoming() {
            let Ok(mut c) = conn else { continue };
            let mut buf = [0u8; 4096];
            let n = c.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let line = req.lines().next().unwrap_or("").to_string();
            let (code, body) = if line.contains("/api/kbs") {
                (
                    200,
                    r#"[{"name":"sessions","default_search_category":"memory-session"}]"#,
                )
            } else if line.contains("/api/sessions/live-status") {
                live_status
            } else {
                (404, "{}")
            };
            let resp = format!(
                "HTTP/1.1 {code} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = c.write_all(resp.as_bytes());
        }
    });
    format!("http://127.0.0.1:{port}")
}

const TEE: &str = "#!/bin/sh\necho tee\n";
const EXT: &str = "// ext\n";

struct World {
    t: tempfile::TempDir,
}

impl World {
    fn new() -> Self {
        let t = tempfile::tempdir().unwrap();
        let hooks = t.path().join("repo/plugins/kb-memory/hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::write(hooks.join("kb-status-tee.sh"), TEE).unwrap();
        std::fs::write(hooks.join("kb-omp.ts"), EXT).unwrap();
        std::fs::create_dir_all(t.path().join("home")).unwrap();
        Self { t }
    }
    fn home(&self) -> std::path::PathBuf {
        self.t.path().join("home")
    }
    fn agent(&self) -> std::path::PathBuf {
        self.home().join(".omp/agent")
    }
    fn run(&self, extra: &[&str]) -> (i32, Vec<serde_json::Value>) {
        self.run_against("http://127.0.0.1:55557", extra)
    }
    fn run_against(&self, daemon: &str, extra: &[&str]) -> (i32, Vec<serde_json::Value>) {
        let out = Command::cargo_bin("kb")
            .unwrap()
            .env("HOME", self.home())
            .env("PI_CODING_AGENT_DIR", self.agent())
            .env_remove("OMP_AGENT_DIR")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env("KB_HOME", self.t.path().join("kbhome"))
            .args(["doctor", "--hooks", "--repo"])
            .arg(self.t.path().join("repo"))
            .args(["--daemon", daemon, "--json"])
            .args(extra)
            .output()
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
        (
            out.status.code().unwrap(),
            v["checks"].as_array().unwrap().clone(),
        )
    }
}

fn status<'a>(rows: &'a [serde_json::Value], id: &str) -> &'a str {
    rows.iter()
        .find(|r| r["id"] == id)
        .unwrap_or_else(|| panic!("row {id} missing"))["status"]
        .as_str()
        .unwrap()
}

fn files_under(p: &Path) -> usize {
    std::fs::read_dir(p).map(|r| r.count()).unwrap_or(0)
}

#[test]
fn absent_harnesses_are_skip_and_all_four_ids_exist() {
    let w = World::new();
    let (code, rows) = w.run(&["--strict"]);
    for id in [
        "status-tee-claude",
        "status-ext-omp",
        "status-samples-claude",
        "status-samples-omp",
    ] {
        assert_eq!(status(&rows, id), "skip", "{id}");
    }
    // The dead daemon's own WARN trips --strict, so the exit code here is the
    // other rows' business; the healthy-stub tests below pin it.
    assert_eq!(code, 1);
    assert_eq!(files_under(&w.t.path().join("kbhome")), 0);
}

#[test]
fn stale_extension_warns_and_strict_exits_one() {
    let w = World::new();
    let ext = w.agent().join("extensions");
    std::fs::create_dir_all(&ext).unwrap();
    std::fs::write(ext.join("kb-memory.ts"), "// old\n").unwrap();
    let (code, rows) = w.run(&["--strict"]);
    assert_eq!(status(&rows, "status-ext-omp"), "warn");
    let row = rows.iter().find(|r| r["id"] == "status-ext-omp").unwrap();
    assert!(row["detail"].as_str().unwrap().contains("stale"));
    assert_eq!(code, 1);
    let (code, _) = w.run(&[]);
    assert_eq!(code, 0);
    // Pure diagnosis: the stale copy is untouched.
    assert_eq!(
        std::fs::read_to_string(ext.join("kb-memory.ts")).unwrap(),
        "// old\n"
    );
}

#[test]
fn current_extension_and_unwrapped_claude() {
    let w = World::new();
    let ext = w.agent().join("extensions");
    std::fs::create_dir_all(&ext).unwrap();
    std::fs::write(ext.join("kb-memory.ts"), EXT).unwrap();
    let settings = w.home().join(".claude");
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(
        settings.join("settings.json"),
        r#"{"statusLine":{"type":"command","command":"echo hi"}}"#,
    )
    .unwrap();
    let (_, rows) = w.run(&[]);
    assert_eq!(status(&rows, "status-ext-omp"), "pass");
    // Never opted in to the tee: SKIP (opt-in step), not a WARN.
    assert_eq!(status(&rows, "status-tee-claude"), "skip");
    // Daemon is dead: samples are not checkable.
    assert_eq!(status(&rows, "status-samples-claude"), "skip");
    assert_eq!(status(&rows, "status-samples-omp"), "skip");
    assert_eq!(files_under(&w.t.path().join("kbhome")), 0);
}

const STATUS_IDS: [&str; 4] = [
    "status-tee-claude",
    "status-ext-omp",
    "status-samples-claude",
    "status-samples-omp",
];

/// `--strict` exits 1 exactly when some row is warn/fail.
fn expected_strict(rows: &[serde_json::Value]) -> i32 {
    rows.iter()
        .any(|r| matches!(r["status"].as_str(), Some("warn" | "fail"))) as i32
}

fn no_status_row_trips_strict(rows: &[serde_json::Value]) {
    for id in STATUS_IDS {
        let st = status(rows, id);
        assert!(st == "skip" || st == "pass", "{id} is {st}");
    }
}

#[test]
fn healthy_stub_daemon_absent_harnesses_is_strict_clean_for_status_rows() {
    let w = World::new();
    let d = stub_daemon((200, r#"{"sessions":[]}"#));
    let (code, rows) = w.run_against(&d, &["--strict"]);
    for id in STATUS_IDS {
        assert_eq!(status(&rows, id), "skip", "{id}");
    }
    assert_eq!(code, expected_strict(&rows));
}

#[test]
fn never_opted_in_claude_dir_is_skip_and_does_not_trip_strict() {
    let w = World::new();
    let settings = w.home().join(".claude");
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(
        settings.join("settings.json"),
        r#"{"statusLine":{"type":"command","command":"echo hi"}}"#,
    )
    .unwrap();
    let d = stub_daemon((200, r#"{"sessions":[]}"#));
    let (code, rows) = w.run_against(&d, &["--strict"]);
    assert_eq!(status(&rows, "status-tee-claude"), "skip");
    no_status_row_trips_strict(&rows);
    assert_eq!(code, expected_strict(&rows));
}

#[test]
fn refused_live_status_names_the_answer_not_unreachable() {
    let w = World::new();
    std::fs::create_dir_all(w.home().join(".claude")).unwrap();
    let d = stub_daemon((401, r#"{"error":"unauthorized"}"#));
    let (_, rows) = w.run_against(&d, &[]);
    let row = rows
        .iter()
        .find(|r| r["id"] == "status-samples-claude")
        .unwrap();
    assert_eq!(row["status"], "skip");
    let detail = row["detail"].as_str().unwrap();
    assert!(detail.contains("daemon answered 401"), "{detail}");
}

#[test]
fn finished_rows_are_not_live_sessions() {
    let w = World::new();
    std::fs::create_dir_all(w.home().join(".claude")).unwrap();
    let d = stub_daemon((
        200,
        r#"{"sessions":[{"source":"hook","state":"finished"},{"source":"hook","state":"presumed_ended"}]}"#,
    ));
    let (_, rows) = w.run_against(&d, &[]);
    let row = rows
        .iter()
        .find(|r| r["id"] == "status-samples-claude")
        .unwrap();
    assert_eq!(row["status"], "skip");
    assert!(
        row["detail"]
            .as_str()
            .unwrap()
            .contains("no live claude session"),
        "{row}"
    );
}
