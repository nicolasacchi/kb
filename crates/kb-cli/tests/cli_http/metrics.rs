//! `kb metrics --days N`, and that the daemon counts what `kb` asks as `cli`.

use crate::common::{base_config, kb_section, poll_until_sync};

use assert_cmd::Command;
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::process::{Child, Stdio};

struct Follower(Child);

impl Drop for Follower {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn kb(args: &[&str]) -> std::process::Output {
    Command::cargo_bin("kb")
        .unwrap()
        .env(
            "KB_TEST_HTTP_TIMEOUT_SECS",
            crate::common::http_timeout_secs(),
        )
        .args(args)
        .output()
        .expect("spawn kb")
}

fn kb_ok(args: &[&str]) -> String {
    let out = kb(args);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "kb {args:?}: {err}");
    String::from_utf8(out.stdout).unwrap()
}

/// Every request of this test is made by the `kb` binary, so no other caller
/// may show up: a verb with a client of its own would be counted as `unknown`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn everything_the_kb_command_asks_is_counted_as_cli() {
    let tmp = tempfile::tempdir().unwrap();
    let corpus = tmp.path().join("corpus");
    std::fs::create_dir_all(&corpus).unwrap();
    std::fs::write(
        corpus.join("one.html"),
        "<!doctype html><html><head><title>one</title></head><body><h1>one</h1></body></html>",
    )
    .unwrap();
    let kbs = BTreeMap::from([(KbName::new("smoke").unwrap(), kb_section(corpus))]);
    let paths = KbPaths::rooted_at(tmp.path(), "cli-usage");
    let (addr, _task) =
        kb_server::serve_on_random_port_with_paths(base_config("cli-usage", kbs), paths)
            .await
            .expect("serve");
    let url = format!("http://{addr}");
    let id = poll_until_sync("one.html to be indexed", || {
        let out = kb(&["find", "one.html", "--kb", "smoke", "--daemon", &url]);
        let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (out.status.success() && id.len() == 12).then_some(id)
    });
    for format in ["json", "html"] {
        kb_ok(&[
            "get", &id, "--format", format, "--kb", "smoke", "--daemon", &url,
        ]);
    }
    // Asks `/api/identity` first, to see whether a daemon is there.
    kb_ok(&["cat", &id, "--kb", "smoke", "--daemon", &url]);
    kb_ok(&["graph", "smoke", "--daemon", &url]);
    let _follower = Follower(
        std::process::Command::new(env!("CARGO_BIN_EXE_kb"))
            .args(["events", "--follow", "--json", "--daemon", &url])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn kb events"),
    );

    let usage = poll_until_sync("the events stream to be counted", || {
        let text = kb_ok(&["metrics", "--days", "1", "--json", "--daemon", &url]);
        let body: Value = serde_json::from_str(&text).unwrap();
        let rows = body["routes"].as_array().unwrap();
        let seen = rows.iter().any(|r| r["route"] == "GET /api/events");
        seen.then_some(body)
    });
    assert_eq!(usage["url"], json!(url));
    let rows = usage["routes"].as_array().unwrap();
    for route in [
        "GET /api/identity",
        "GET /api/kb/{kb}/artifact/{id}",
        "GET /api/kb/{kb}/docs/{id}",
        "GET /api/kb/{kb}/graph/report",
    ] {
        assert!(rows.iter().any(|r| r["route"] == route), "{route}: {usage}");
    }
    for row in rows {
        assert_eq!(row["callers"], json!({"cli": row["calls"]}), "{row}");
    }
}
