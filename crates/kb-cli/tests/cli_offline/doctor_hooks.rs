//! `kb doctor --hooks` integration tests. Exercises CLI wiring end-to-end
//! (arg parsing, HTTP-check plumbing, JSON shape) against a DEAD daemon
//! endpoint and a plain (non-git) tempdir `--repo` — no live daemon
//! needed, mirroring `doctor.rs`'s (`kb daemon doctor`) own convention.
//! The interesting decision logic is unit-tested directly in
//! `commands::doctor`; this file only proves the verb is wired up.

use assert_cmd::Command;
use predicates::str::contains;

fn dead_endpoint() -> String {
    "http://127.0.0.1:55556".to_string()
}

#[test]
fn doctor_bare_without_hooks_flag_errors() {
    Command::cargo_bin("kb")
        .unwrap()
        .args(["doctor"])
        .assert()
        .failure()
        .stderr(contains("--hooks"));
}

#[test]
fn doctor_hooks_human_output_against_a_non_git_repo_and_dead_daemon() {
    let tmp = tempfile::tempdir().unwrap();
    Command::cargo_bin("kb")
        .unwrap()
        .args([
            "doctor",
            "--hooks",
            "--repo",
            tmp.path().to_str().unwrap(),
            "--daemon",
            &dead_endpoint(),
        ])
        .assert()
        .success()
        .stdout(contains("provenance-chain integrity check"))
        .stdout(contains("git-trailer-hook"))
        .stdout(contains("harness scope"));
}

#[test]
fn doctor_hooks_json_output_is_valid_and_has_expected_shape() {
    let tmp = tempfile::tempdir().unwrap();
    let out = Command::cargo_bin("kb")
        .unwrap()
        .args([
            "doctor",
            "--hooks",
            "--repo",
            tmp.path().to_str().unwrap(),
            "--daemon",
            &dead_endpoint(),
            "--json",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let parsed: serde_json::Value =
        serde_json::from_slice(&out).expect("--json should emit valid JSON");
    let checks = parsed["checks"].as_array().expect("checks array");
    assert!(!checks.is_empty());
    // The repo is a plain tempdir (no `git init`) — the git-trailer-hook
    // check must SKIP, never silently PASS.
    let git_check = checks
        .iter()
        .find(|c| c["id"] == "git-trailer-hook")
        .expect("git-trailer-hook check present");
    assert_eq!(git_check["status"], "skip");
    // The daemon is unreachable — the sessions-kb check must WARN, not PASS.
    let daemon_check = checks
        .iter()
        .find(|c| c["id"] == "daemon-sessions-kb")
        .expect("daemon-sessions-kb check present");
    assert_eq!(daemon_check["status"], "warn");
    let notes = parsed["notes"].as_array().expect("notes array");
    assert!(notes
        .iter()
        .any(|n| n.as_str().unwrap().contains("Claude Code only")));
}

/// F8 (A4.f4) — `--strict` turns the report into a gate. Against a dead
/// daemon the `daemon-sessions-kb` check WARNs, so strict exits 1 while the
/// default stays exit 0; the cli-skew check is present either way.
#[test]
fn doctor_hooks_strict_exits_nonzero_on_a_warn_and_default_does_not() {
    let tmp = tempfile::tempdir().unwrap();
    let args = |strict: bool| {
        let mut a = vec![
            "doctor".to_string(),
            "--hooks".into(),
            "--repo".into(),
            tmp.path().to_str().unwrap().into(),
            "--daemon".into(),
            dead_endpoint(),
            "--json".into(),
        ];
        if strict {
            a.push("--strict".into());
        }
        a
    };
    Command::cargo_bin("kb")
        .unwrap()
        .args(args(false))
        .assert()
        .success();
    let out = Command::cargo_bin("kb")
        .unwrap()
        .args(args(true))
        .assert()
        .code(1)
        .get_output()
        .stdout
        .clone();
    let parsed: serde_json::Value = serde_json::from_slice(&out).expect("--json under --strict");
    let ids: Vec<&str> = parsed["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"cli-skew"), "{ids:?}");
}

/// A6 — `git-trailer-sid-source` reports the `KB_SESSION_ID` rung: with
/// `KB_SESSION_ID`/`KB_HARNESS` set (and the Claude/Grok vars removed),
/// the check passes and its detail names `KB_SESSION_ID`; with all four
/// removed it skips, and `--strict` does not turn red because of it.
#[test]
fn doctor_hooks_reports_the_kb_session_id_rung() {
    let tmp = tempfile::tempdir().unwrap();
    let run = |kb_sid: Option<&str>, strict: bool| {
        let mut cmd = Command::cargo_bin("kb").unwrap();
        cmd.args([
            "doctor",
            "--hooks",
            "--repo",
            tmp.path().to_str().unwrap(),
            "--daemon",
            &dead_endpoint(),
            "--json",
        ]);
        if strict {
            cmd.arg("--strict");
        }
        let mut cmd = cmd
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("GROK_SESSION_ID")
            .env_remove("KB_SESSION_ID")
            .env_remove("KB_HARNESS");
        if let Some(sid) = kb_sid {
            cmd = cmd.env("KB_SESSION_ID", sid).env("KB_HARNESS", "omp");
        }
        cmd.assert().get_output().stdout.clone()
    };

    let out = run(Some("sid-1"), false);
    let parsed: serde_json::Value =
        serde_json::from_slice(&out).expect("--json should emit valid JSON");
    let checks = parsed["checks"].as_array().expect("checks array");
    let src = checks
        .iter()
        .find(|c| c["id"] == "git-trailer-sid-source")
        .expect("git-trailer-sid-source check present");
    assert_eq!(src["status"], "pass", "{src}");
    assert!(
        src["detail"].as_str().unwrap().contains("KB_SESSION_ID"),
        "{src}"
    );

    // All four removed: the check skips, and `--strict` must not turn
    // red because of it. (The run's exit code can still be 1 from the
    // unrelated dead-daemon warn; the assertion is that THIS check is a
    // skip, which `strict_exit_code` never counts.)
    let out = run(None, true);
    let parsed: serde_json::Value = serde_json::from_slice(&out).expect("--json under --strict");
    let checks = parsed["checks"].as_array().expect("checks array");
    let src = checks
        .iter()
        .find(|c| c["id"] == "git-trailer-sid-source")
        .expect("git-trailer-sid-source check present");
    assert_eq!(src["status"], "skip", "{src}");
}

/// Answers `/api/kbs` with one kb called `notes` and everything else with 404.
fn stub_daemon() -> String {
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut c in l.incoming().flatten() {
            let mut buf = [0u8; 4096];
            let n = c.read(&mut buf).unwrap_or(0);
            let (code, body) = if buf[..n].starts_with(b"GET /api/kbs?") {
                (200, r#"[{"name":"notes"}]"#)
            } else {
                (404, "{}")
            };
            let _ = write!(
                c,
                "HTTP/1.1 {code} X\r\ncontent-type: application/json\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    format!("http://127.0.0.1:{port}")
}

/// The checks that read the state dir read the one of the daemon that
/// `--config` names. They used to read the default config whatever was passed,
/// so a daemon with a name of its own was never checked: `backup-age` found no
/// kb at all and `recall-outcomes` no capture.
#[test]
fn doctor_hooks_reads_the_state_dir_of_the_daemon_in_config() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let home = root.join("kbhome");
    // Not a database: a check that gets this far says that it cannot read it.
    let kb_state = home.join("state/named/notes");
    std::fs::create_dir_all(&kb_state).unwrap();
    std::fs::write(kb_state.join("index.db"), "x").unwrap();
    let config = root.join("named.toml");
    std::fs::write(&config, "[daemon]\nname = \"named\"\n").unwrap();
    std::fs::create_dir_all(root.join("repo")).unwrap();
    let daemon = stub_daemon();

    let status = |with_config: bool, id: &str| {
        let mut cmd = Command::cargo_bin("kb").unwrap();
        cmd.env("HOME", root.join("home"))
            .env("KB_HOME", &home)
            .env_remove("KB_STATE_DIR")
            .env_remove("KB_CONFIG_DIR")
            .env_remove("XDG_CACHE_HOME");
        if with_config {
            cmd.arg("--config").arg(&config);
        }
        let out = cmd
            .args(["doctor", "--hooks", "--json", "--daemon", &daemon, "--repo"])
            .arg(root.join("repo"))
            .output()
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
        v["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id)
            .map(|c| c["status"].as_str().unwrap().to_string())
    };
    // The kb has never been backed up.
    assert_eq!(status(true, "backup-age:notes").as_deref(), Some("fail"));
    assert_eq!(status(true, "recall-outcomes").as_deref(), Some("warn"));

    // Without --config the default config decides, as before.
    assert_eq!(status(false, "backup-age:notes"), None);
    std::fs::create_dir_all(home.join("config")).unwrap();
    std::fs::copy(&config, home.join("config/kb.toml")).unwrap();
    assert_eq!(status(false, "backup-age:notes").as_deref(), Some("fail"));
}
