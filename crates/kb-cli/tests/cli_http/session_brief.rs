//! `kb sessions brief` against an in-process daemon (the `session_card.rs`
//! boot shape).
//!
//! What this is FOR: the CLI<->wire contract of BRIEF13. `kb sessions
//! brief <sid>` prints the daemon's `text` byte-for-byte (the CLI NEVER
//! renders a brief of its own), `--json` carries the same `text`,
//! `--budget` rides to the daemon, a unique id prefix resolves, an
//! ambiguous one prints the candidates and fails, and a missing session
//! is the not-found error. The brief's content is pinned by kb-server's
//! `http_extra/session_brief.rs`; nothing here re-asserts lane arithmetic.
use crate::common;

use assert_cmd::Command;
use kb_core::paths::KbPaths;
use kb_core::storage::sqlite::{Db, SessionRow};
use kb_core::types::KbName;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;

struct Fixture {
    _tmp: tempfile::TempDir,
    url: String,
    cache: PathBuf,
    paths: KbPaths,
}

async fn boot() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();
    let cache = tmp.path().join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let daemon_name = format!(
        "cli-session-brief-{}",
        tmp.path().file_name().unwrap().to_string_lossy()
    );
    let mut kb_map = BTreeMap::new();
    kb_map.insert(KbName::new("smoke").unwrap(), common::kb_section(source));
    let cfg = common::base_config(&daemon_name, kb_map);
    let paths = KbPaths::rooted_at(tmp.path(), &daemon_name);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths.clone())
        .await
        .expect("serve");
    let url = format!("http://{addr}");
    {
        let client = reqwest::Client::new();
        let probe = url.clone();
        common::poll_until("daemon /api/identity", move || {
            let client = client.clone();
            let probe = probe.clone();
            async move {
                client
                    .get(format!("{probe}/api/identity"))
                    .send()
                    .await
                    .ok()?
                    .status()
                    .is_success()
                    .then_some(())
            }
        })
        .await;
    }
    Fixture {
        _tmp: tmp,
        url,
        cache,
        paths,
    }
}

impl Fixture {
    fn cmd(&self, args: &[&str]) -> Command {
        let mut full = vec!["sessions"];
        full.extend_from_slice(args);
        full.extend_from_slice(&["--daemon", &self.url]);
        let mut cmd = Command::cargo_bin("kb").unwrap();
        cmd.env("KB_TEST_HTTP_TIMEOUT_SECS", common::http_timeout_secs())
            .env("XDG_CACHE_HOME", &self.cache)
            .env_remove("KB_SESSION_ID")
            .env_remove("KB_HARNESS")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("GROK_SESSION_ID")
            .args(&full);
        cmd
    }

    fn cmd_no_daemon(&self, args: &[&str]) -> Command {
        let mut full = vec!["sessions"];
        full.extend_from_slice(args);
        full.extend_from_slice(&["--daemon", "http://127.0.0.1:1"]);
        let mut cmd = Command::cargo_bin("kb").unwrap();
        cmd.env("KB_TEST_HTTP_TIMEOUT_SECS", common::http_timeout_secs())
            .env("XDG_CACHE_HOME", &self.cache)
            .env_remove("KB_SESSION_ID")
            .env_remove("KB_HARNESS")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("GROK_SESSION_ID")
            .args(&full);
        cmd
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self
            .cmd(args)
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        String::from_utf8(out).unwrap()
    }

    fn seed(&self) {
        let mut db = Db::open(&self.paths.kb_sqlite(&KbName::new("smoke").unwrap())).unwrap();
        db.sessions_upsert(&SessionRow {
            artifact_id: "art-cli-1".into(),
            session_id: "cli-1".into(),
            started_at: 1_000,
            ended_at: 1_600,
            message_count: 42,
            first_user_prompt: Some("synthetic prompt".into()),
            source_relative: "sessions/session-1000-cli-1.html".into(),
            title: Some("synthetic title".into()),
            cwd: Some("/work/alpha".into()),
            git_branch: Some("main".into()),
            files_read_count: 3,
            files_edited_count: 2,
            token_total: 12_345,
            tool_calls: 9,
            model: Some("synthetic-model".into()),
            error_count: 1,
            subagent_count: 1,
            subagent_tokens: 5_000,
            subagent_tool_calls: 4,
            subagent_files_edited: 1,
            subagent_launched_unstatted: 0,
            project_key: Some("-work-alpha".into()),
            repo_root: Some("/work/alpha".into()),
            harness: "claude".into(),
            cc_version: None,
            last_assistant_text: Some("synthetic closing prose".into()),
            all_cwds: None,
            commit_count: 0,
            user_turns: 2,
            active_secs: 321,
            substance: None,
            segment_of: None,
            segment_idx: None,
            evidence_json: None,
            parent_session_id: None,
            root_session_id: None,
            project_slug: None,
            continued_from_harness: None,
            continued_from_session_id: None,
        })
        .unwrap();
    }

    fn seed(&self, artifact_id: &str, sid: &str, started_at: i64) {
        let mut db = Db::open(&self.paths.kb_sqlite(&KbName::new("smoke").unwrap())).unwrap();
        db.sessions_upsert(&SessionRow {
            artifact_id: artifact_id.into(),
            session_id: sid.into(),
            started_at,
            ended_at: started_at + 600,
            message_count: 4,
            first_user_prompt: Some("synthetic prompt".into()),
            source_relative: format!("sessions/session-{started_at}-{sid}.html"),
            title: Some(format!("synthetic title {sid}")),
            harness: "claude".into(),
            last_assistant_text: Some("synthetic closing prose".into()),
            user_turns: 2,
            ..Default::default()
        })
        .unwrap();
    }

    async fn daemon_brief(&self, sid: &str, query: &str) -> Value {
        reqwest::get(format!("{}/api/sessions/{sid}/brief{query}", self.url))
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }
}

/// `kb sessions brief` prints the daemon `text` verbatim; `--json` carries
/// the same `text`; `--budget` rides to the daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kb_sessions_brief_prints_the_daemon_text_verbatim() {
    let fx = boot().await;
    fx.seed("art-b-1", "brief-cli-1", 1_000);
    let brief = fx.daemon_brief("brief-cli-1", "").await;
    let daemon_text = brief["text"].as_str().unwrap().to_string();
    assert!(daemon_text.starts_with("kb-session-brief/1 brief-cli-1"));
    assert!(daemon_text.contains("closed: synthetic closing prose"));

    let stdout = fx.ok(&["brief", "brief-cli-1"]);
    assert_eq!(
        stdout, daemon_text,
        "the CLI must print the daemon `text` byte-for-byte, never re-render it"
    );

    let json_stdout = fx.ok(&["brief", "brief-cli-1", "--json"]);
    let as_json: Value = serde_json::from_str(&json_stdout).expect("json stdout");
    assert_eq!(as_json["text"], brief["text"]);
    assert_eq!(as_json["schema"], "kb-session-brief/1");
    assert_eq!(as_json["session_id"], "brief-cli-1");

    let small = fx.ok(&["brief", "brief-cli-1", "--budget", "500"]);
    let small_brief = fx.daemon_brief("brief-cli-1", "?budget=500").await;
    assert_eq!(small, small_brief["text"].as_str().unwrap());
    assert_eq!(small_brief["budget"], 500);
    assert!(small.chars().count() <= 500);
}

/// A unique prefix resolves daemon-side; an ambiguous one prints every
/// candidate and fails.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kb_sessions_brief_resolves_a_unique_prefix_and_refuses_an_ambiguous_one() {
    let fx = boot().await;
    fx.seed("art-b-a", "brief-alpha-1", 1_000);
    fx.seed("art-b-b", "brief-beta-22", 2_000);

    let stdout = fx.ok(&["brief", "brief-al"]);
    assert!(
        stdout.starts_with("kb-session-brief/1 brief-alpha-1 "),
        "{stdout}"
    );

    fx.cmd(&["brief", "brief-"])
        .assert()
        .failure()
        .stderr(predicates::str::contains("is ambiguous"))
        .stderr(predicates::str::contains("brief-alpha-1"))
        .stderr(predicates::str::contains("brief-beta-22"));
}

/// A missing session is the not-found error other `kb sessions` verbs use.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kb_sessions_brief_missing_session_fails() {
    let fx = boot().await;
    fx.cmd(&["brief", "ghost-404"])
        .assert()
        .failure()
        .stderr(predicates::str::contains("session ghost-404 not found"));
}

/// No daemon is a clear daemon-not-found error (never a silent fallback).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kb_sessions_brief_no_daemon_is_a_clear_error() {
    let fx = boot().await;
    fx.cmd_no_daemon(&["brief", "brief-cli-1"])
        .assert()
        .failure()
        .stderr(predicates::str::contains("daemon not reachable"));
}
