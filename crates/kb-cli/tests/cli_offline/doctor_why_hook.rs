//! `kb doctor --hooks` against a stub kb-code daemon: a wired why-hook is
//! green only when the daemon answers it, accepts it and has the repo.

use assert_cmd::Command;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;

const TOKEN: &str = "doctor-test-token-91ce";

fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
        .args(["-c", "core.hooksPath=/dev/null"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// `/api/repos` answers `body` to the token and 401 to anything else.
fn stub_kb_code(body: String) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for conn in l.incoming() {
            let Ok(mut c) = conn else { continue };
            let mut buf = [0u8; 4096];
            let n = c.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let (code, body) = if req.contains(&format!("Bearer {TOKEN}")) {
                (200, body.as_str())
            } else {
                (401, "{}")
            };
            let _ = c.write_all(
                format!(
                    "HTTP/1.1 {code} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
    });
    format!("http://127.0.0.1:{port}")
}

/// `[reach, auth, repo]` statuses for one run; also that the token is nowhere
/// in the output and that the exit code stays 0.
fn rows(home: &Path, repo: &Path, url: &str, token: Option<&Path>) -> Vec<Option<String>> {
    let mut cmd = Command::cargo_bin("kb").unwrap();
    cmd.env("HOME", home)
        .env("KB_HOME", home.join("kbhome"))
        .env("KB_CODE_DAEMON_URL", url)
        .env_remove("KB_CODE_WHY_HOOK")
        .env_remove("KB_CODE_TOKEN")
        .env_remove("KB_CODE_TOKEN_FILE")
        .env_remove("KB_CODE_REPO_MAP")
        .args(["doctor", "--hooks", "--json", "--repo"])
        .arg(repo)
        .args(["--daemon", "http://127.0.0.1:55558"]);
    if let Some(f) = token {
        cmd.env("KB_CODE_TOKEN_FILE", f);
    }
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(!text.contains(TOKEN) && !String::from_utf8_lossy(&out.stderr).contains(TOKEN));
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    ["kb-code-reach", "kb-code-auth", "kb-code-repo"]
        .iter()
        .map(|id| {
            let row = v["checks"].as_array()?.iter().find(|r| r["id"] == *id)?;
            Some(row["status"].as_str()?.to_string())
        })
        .collect()
}

#[test]
fn a_wired_why_hook_is_probed_and_each_failure_has_its_own_row() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    let main = t.path().join("proj");
    std::fs::create_dir_all(&main).unwrap();
    git(&main, &["init", "-q", "-b", "main"]);
    std::fs::write(main.join("a.txt"), "a\n").unwrap();
    git(&main, &["add", "-A"]);
    git(&main, &["commit", "-q", "-m", "c1"]);
    let head = git(&main, &["rev-parse", "HEAD"]);
    let tree = t.path().join("tree");
    git(&main, &["worktree", "add", "-q", tree.to_str().unwrap()]);
    let token = t.path().join("token");
    std::fs::write(&token, format!("{TOKEN}\n")).unwrap();
    let repos = |name: &str, sha: &str| {
        serde_json::json!({"repos": [
            {"name": name, "path": "/srv/repos/x", "head": {"sha": sha}}
        ]})
        .to_string()
    };
    let known = stub_kb_code(repos("proj", &head));
    let want = |a: &str, b: &str, c: &str| -> Vec<Option<String>> {
        [a, b, c].iter().map(|s| Some(s.to_string())).collect()
    };

    // Not wired: nobody asks for provenance, so nothing is probed.
    assert_eq!(
        rows(&home, &tree, &known, Some(&token)),
        vec![None::<String>; 3]
    );

    std::fs::write(
        home.join(".claude/settings.json"),
        r#"{"enabledPlugins":{"kb-code@kb-plugins":true}}"#,
    )
    .unwrap();
    // A container's paths and a linked worktree, matched by name and history.
    assert_eq!(
        rows(&home, &tree, &known, Some(&token)),
        want("pass", "pass", "pass")
    );
    assert_eq!(
        rows(&home, &tree, &known, None),
        want("pass", "warn", "skip")
    );
    let absent = stub_kb_code(repos("proj", &"b".repeat(40)));
    assert_eq!(
        rows(&home, &tree, &absent, Some(&token)),
        want("pass", "pass", "warn")
    );
    // Another repo's commit, only fetched here: not this checkout's repo,
    // whatever it is called.
    let other = t.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    git(&other, &["init", "-q", "-b", "main"]);
    git(
        &other,
        &["commit", "-q", "--allow-empty", "-m", "elsewhere"],
    );
    git(&main, &["fetch", "-q", other.to_str().unwrap(), "main"]);
    let fetched = git(&other, &["rev-parse", "HEAD"]);
    assert_eq!(git(&main, &["cat-file", "-t", &fetched]), "commit");
    for name in ["other", "proj"] {
        let foreign = stub_kb_code(repos(name, &fetched));
        assert_eq!(
            rows(&home, &tree, &foreign, Some(&token)),
            want("pass", "pass", "warn"),
            "{name}"
        );
    }
    // The same history under another name is a fork, or a library merged in.
    let fork = stub_kb_code(repos("fork", &head));
    assert_eq!(
        rows(&home, &tree, &fork, Some(&token)),
        want("pass", "pass", "warn")
    );
    assert_eq!(
        rows(&home, &tree, "http://127.0.0.1:1", Some(&token)),
        want("warn", "skip", "skip")
    );

    // The agent's hooks get their values from the settings file: a terminal
    // without them, or with others, does not change the answer.
    let settings = |env: serde_json::Value| {
        let v = serde_json::json!({"enabledPlugins": {"kb-code@kb-plugins": true}, "env": env});
        std::fs::write(home.join(".claude/settings.json"), v.to_string()).unwrap();
    };
    settings(serde_json::json!({"KB_CODE_DAEMON_URL": known, "KB_CODE_TOKEN": TOKEN}));
    assert_eq!(
        rows(&home, &tree, "http://127.0.0.1:1", None),
        want("pass", "pass", "pass")
    );
    settings(serde_json::json!({"KB_CODE_DAEMON_URL": "http://127.0.0.1:1"}));
    assert_eq!(
        rows(&home, &tree, &known, Some(&token)),
        want("warn", "skip", "skip")
    );
}
