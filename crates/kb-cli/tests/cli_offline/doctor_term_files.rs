//! `kb doctor --hooks` terminal Files tier rows (`term-enabled`,
//! `term-files-kb`, `term-runner`), end to end: a stub daemon that answers
//! `/api/identity` + `/api/kbs`, a fake `kb-termd` shell script on a scrubbed
//! `PATH`, HOME/KB_HOME in tempdirs. The stub 404s everything else, so a call
//! to any terminal route would show up as a missing row.

use assert_cmd::Command;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// `/api/identity` answers `identity`, `/api/kbs` answers `kbs`, the rest 404.
fn stub_daemon(identity: &'static str, kbs: &'static str) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for conn in l.incoming() {
            let Ok(mut c) = conn else { continue };
            let mut buf = [0u8; 4096];
            let n = c.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let line = req.lines().next().unwrap_or("").to_string();
            let (code, body) = if line.contains("/api/identity") {
                (200, identity)
            } else if line.contains("/api/kbs") {
                (200, kbs)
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

const KBS: &str = r#"[{"name":"notes"},{"name":"files"}]"#;
const ID_OK: &str = r#"{"name":"kb","version":"0.54","terminal":{"enabled":true,"files":{"kb":"files","federated":false}}}"#;
const ID_MISSING_KB: &str =
    r#"{"name":"kb","terminal":{"enabled":true,"files":{"kb":"nope","federated":false}}}"#;
const ID_OFF: &str = r#"{"name":"kb","terminal":{"enabled":false,"files":null}}"#;
const ID_OLD: &str = r#"{"name":"kb","version":"0.40"}"#;

struct World {
    t: tempfile::TempDir,
}

impl World {
    fn new() -> Self {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("home")).unwrap();
        std::fs::create_dir_all(t.path().join("repo")).unwrap();
        std::fs::create_dir_all(t.path().join("bin")).unwrap();
        Self { t }
    }
    fn bin(&self) -> std::path::PathBuf {
        self.t.path().join("bin")
    }
    /// Install a fake `kb-termd` that handles `--ops` / `--version` per the
    /// script body.
    fn runner(&self, body: &str) {
        let p = self.bin().join("kb-termd");
        let _ = std::fs::remove_file(&p);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    fn run(&self, daemon: &str, extra: &[&str]) -> (i32, Vec<serde_json::Value>) {
        // The fake script may race a concurrent fork (ETXTBSY) right after it is
        // written; the doctor then reads "no answer". Retry the whole run once.
        let mut last = self.run_once(daemon, extra);
        for _ in 0..3 {
            let bad = last.1.iter().any(|r| {
                r["id"] == "term-runner"
                    && r["detail"]
                        .as_str()
                        .unwrap_or("")
                        .contains("unknown version")
            });
            if !bad || !self.bin().join("kb-termd").exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
            last = self.run_once(daemon, extra);
        }
        last
    }
    fn run_once(&self, daemon: &str, extra: &[&str]) -> (i32, Vec<serde_json::Value>) {
        let out = Command::cargo_bin("kb")
            .unwrap()
            .env("HOME", self.t.path().join("home"))
            .env("PATH", self.bin())
            .env_remove("OMP_AGENT_DIR")
            .env_remove("PI_CODING_AGENT_DIR")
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

fn row<'a>(rows: &'a [serde_json::Value], id: &str) -> &'a serde_json::Value {
    rows.iter()
        .find(|r| r["id"] == id)
        .unwrap_or_else(|| panic!("row {id} missing"))
}

fn status<'a>(rows: &'a [serde_json::Value], id: &str) -> &'a str {
    row(rows, id)["status"].as_str().unwrap()
}

fn files_under(p: &Path) -> usize {
    std::fs::read_dir(p).map(|r| r.count()).unwrap_or(0)
}

const OPS_ALL: &str = r#"case "$1" in --ops) echo list; echo fs_diff; echo fs_recent;; --version) echo "kb-termd 0.55";; esac"#;
const OPS_NO_FLAG_054: &str = r#"case "$1" in --version) echo "kb-termd 0.54";; *) echo "error: unexpected argument" >&2; exit 2;; esac"#;
const OPS_NO_FLAG_053: &str = r#"case "$1" in --version) echo "kb-termd 0.53";; *) exit 2;; esac"#;

#[test]
fn runner_pass_warn_skip_by_script_variant() {
    let w = World::new();
    let d = stub_daemon(ID_OK, KBS);

    // No kb-termd on PATH: SKIP.
    let (_, rows) = w.run(&d, &[]);
    assert_eq!(status(&rows, "term-runner"), "skip");

    w.runner(OPS_ALL);
    let (_, rows) = w.run(&d, &[]);
    assert_eq!(status(&rows, "term-runner"), "pass");
    assert!(row(&rows, "term-runner")["detail"]
        .as_str()
        .unwrap()
        .contains("0.55"));

    w.runner(OPS_NO_FLAG_054);
    let (_, rows) = w.run(&d, &[]);
    assert_eq!(status(&rows, "term-runner"), "warn");
    assert!(row(&rows, "term-runner")["fix"].is_string());

    w.runner(OPS_NO_FLAG_053);
    let (_, rows) = w.run(&d, &[]);
    assert_eq!(status(&rows, "term-runner"), "warn");
    assert!(row(&rows, "term-runner")["detail"]
        .as_str()
        .unwrap()
        .contains("Recent/Changes"));

    assert_eq!(files_under(&w.t.path().join("kbhome")), 0);
}

#[test]
fn stale_runner_trips_strict_and_current_runner_does_not_add_a_warn() {
    let w = World::new();
    let d = stub_daemon(ID_OK, KBS);
    w.runner(OPS_NO_FLAG_054);
    let (code, rows) = w.run(&d, &["--strict"]);
    assert_eq!(status(&rows, "term-runner"), "warn");
    assert_eq!(code, 1);

    // With a complete runner, none of the three new rows is a warn or fail.
    w.runner(OPS_ALL);
    let (_, rows) = w.run(&d, &["--strict"]);
    for id in ["term-enabled", "term-files-kb", "term-runner"] {
        assert_eq!(status(&rows, id), "pass", "{id}");
    }
}

#[test]
fn files_kb_not_loaded_warns_with_a_fix() {
    let w = World::new();
    let d = stub_daemon(ID_MISSING_KB, KBS);
    let (code, rows) = w.run(&d, &["--strict"]);
    assert_eq!(status(&rows, "term-enabled"), "pass");
    assert_eq!(status(&rows, "term-files-kb"), "warn");
    assert!(row(&rows, "term-files-kb")["fix"]
        .as_str()
        .unwrap()
        .contains("[kb.<name>]"));
    assert_eq!(code, 1);
}

#[test]
fn disabled_and_old_daemons_skip_without_tripping_strict() {
    let w = World::new();
    for body in [ID_OFF, ID_OLD] {
        let d = stub_daemon(body, KBS);
        let (_, rows) = w.run(&d, &[]);
        assert_eq!(status(&rows, "term-enabled"), "skip");
        assert_eq!(status(&rows, "term-files-kb"), "skip");
    }
}

#[test]
fn dead_daemon_skips_the_daemon_rows_and_writes_nothing() {
    let w = World::new();
    let (_, rows) = w.run("http://127.0.0.1:55558", &[]);
    assert_eq!(status(&rows, "term-enabled"), "skip");
    assert_eq!(status(&rows, "term-files-kb"), "skip");
    assert_eq!(status(&rows, "term-runner"), "skip");
    assert_eq!(files_under(&w.t.path().join("kbhome")), 0);
}
