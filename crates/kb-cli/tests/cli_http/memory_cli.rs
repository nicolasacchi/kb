//! M5 — `kb remember` / `kb recall` / `kb forget` against a live daemon.
//! Boots an in-process daemon with two memory corpora (global + project,
//! no embedder → BM25) and drives the agent-facing loop through the
//! actual `kb` binary via assert_cmd.

use assert_cmd::Command;
use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, ServerSection, UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

async fn boot_memory() -> (tempfile::TempDir, SocketAddr) {
    boot_memory_with_aliases(Vec::new()).await
}

/// `boot_memory`, with `project_slugs` set on the project corpus.
async fn boot_memory_with_aliases(aliases: Vec<String>) -> (tempfile::TempDir, SocketAddr) {
    let tmp = tempfile::tempdir().unwrap();
    let gdir = tmp.path().join("gmem");
    let pdir = tmp.path().join("pmem");
    std::fs::create_dir_all(&gdir).unwrap();
    std::fs::create_dir_all(&pdir).unwrap();

    let daemon_name = format!(
        "cli-mem-{}",
        tmp.path().file_name().unwrap().to_string_lossy()
    );
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb_map.insert(
        KbName::new("gmem").unwrap(),
        KbSection {
            path: gdir,
            skip_patterns: Vec::new(),
            ui: UiSection::default(),
            embedding_model: None,
            reranker_model: None,
            chunked_embeddings: false,
            graph_boost: None,
            outbound: None,
            atlas: None,
            templates: std::collections::BTreeMap::new(),
            memory_scope: Some("global".into()),
            project_slugs: Vec::new(),
            default_search_category: None,
            code_url: None,
            code_repos: Default::default(),
            decay_policy: None,
            versions: None,
            git_dir: None,
            git_prefix: None,
            reading_progress: None,
            search: Default::default(),
            indexable_extensions: None,
            reconcile_secs: None,
            capture_dir: None,
            resurface: None,
            slo: None,
            id_patterns: Vec::new(),
        },
    );
    kb_map.insert(
        KbName::new("pmem").unwrap(),
        KbSection {
            path: pdir,
            skip_patterns: Vec::new(),
            ui: UiSection::default(),
            embedding_model: None,
            reranker_model: None,
            chunked_embeddings: false,
            graph_boost: None,
            outbound: None,
            atlas: None,
            templates: std::collections::BTreeMap::new(),
            memory_scope: Some("project".into()),
            project_slugs: aliases,
            default_search_category: None,
            code_url: None,
            code_repos: Default::default(),
            decay_policy: None,
            versions: None,
            git_dir: None,
            git_prefix: None,
            reading_progress: None,
            search: Default::default(),
            indexable_extensions: None,
            reconcile_secs: None,
            capture_dir: None,
            resurface: None,
            slo: None,
            id_patterns: Vec::new(),
        },
    );
    let cfg = KbConfig {
        reader: Default::default(),
        guest: Default::default(),
        daemon: DaemonSection {
            name: Some(daemon_name.clone()),
        },
        server: ServerSection::default(),
        ui: UiSection::default(),
        indexer: Default::default(),
        storage: Default::default(),
        share: Default::default(),
        webhooks: None,
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        retention: Default::default(),
        backup: Default::default(),
        identity: Default::default(),
        memory: Default::default(),
        kb: kb_map,
        projects: Default::default(),
        sessions: Default::default(),
        terminal: Default::default(),
        dispatch: Default::default(),
    };
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    tokio::time::sleep(Duration::from_millis(400)).await;
    (tmp, addr)
}

async fn wait_recall_includes(client: &reqwest::Client, addr: SocketAddr, q: &str, want_id: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let v: serde_json::Value = client
            .get(format!(
                "http://{addr}/api/memory/recall?q={q}&scope=all&limit=20"
            ))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap_or_default();
        let found = v["hits"]
            .as_array()
            .map(|a| a.iter().any(|h| h["id"].as_str() == Some(want_id)))
            .unwrap_or(false);
        if found {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for recall to include {want_id}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remember_recall_forget_round_trip() {
    let (_tmp, addr) = boot_memory().await;
    let url = format!("http://{addr}");

    // remember → resolves --scope global to the "gmem" corpus.
    let out = Command::cargo_bin("kb")
        .unwrap()
        .args([
            "remember",
            "user prefers dark mode zigzag",
            "--scope",
            "global",
            "--salience",
            "0.9",
            "--daemon",
            &url,
            "--json",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(out).unwrap();
    let created: serde_json::Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("remember --json: {text}\n{e}"));
    let id = created["id"].as_str().expect("id").to_string();
    assert!(created["path"].as_str().unwrap().ends_with(".html"));

    // The watcher indexes the write-only file → recall surfaces it.
    let client = reqwest::Client::new();
    wait_recall_includes(&client, addr, "zigzag", &id).await;

    // recall --json across all corpora must include the remembered id.
    let rout = Command::cargo_bin("kb")
        .unwrap()
        .args([
            "recall", "zigzag", "--scope", "all", "--daemon", &url, "--json",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let rtext = String::from_utf8(rout).unwrap();
    let recalled: serde_json::Value =
        serde_json::from_str(&rtext).unwrap_or_else(|e| panic!("recall --json: {rtext}\n{e}"));
    let hits = recalled["hits"].as_array().expect("hits array");
    assert!(
        hits.iter().any(|h| h["id"].as_str() == Some(id.as_str())),
        "recall includes the remembered id: {rtext}"
    );
    assert_eq!(recalled["source"].as_str(), Some(url.as_str()));

    // forget removes it.
    Command::cargo_bin("kb")
        .unwrap()
        .args(["forget", &id, "--kb", "gmem", "--daemon", &url])
        .assert()
        .success();
}

/// v044-X3 — a `kb remember` against a daemon that is not there is QUEUED
/// (exit 0, `queued: true`, a client_ref) instead of lost; `kb outbox flush`
/// against the live daemon replays it with the same client_ref, the memory is
/// recallable exactly once, and the spool is empty afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remember_to_a_dead_daemon_is_queued_and_flush_replays_it_once() {
    let (_tmp, addr) = boot_memory().await;
    let url = format!("http://{addr}");
    let cache = tempfile::tempdir().unwrap();
    let dead = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", l.local_addr().unwrap())
    };

    let out = Command::cargo_bin("kb")
        .unwrap()
        .env("XDG_CACHE_HOME", cache.path())
        .args([
            "remember",
            "the egret waits at the weir quillon",
            "--kb",
            "gmem",
            "--no-session",
            "--daemon",
            &dead,
            "--json",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let queued: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(queued["queued"], true, "{queued}");
    let client_ref = queued["client_ref"].as_str().unwrap().to_string();
    let spool = cache.path().join("kb/outbox");
    assert!(
        spool.join(format!("{client_ref}.json")).is_file(),
        "the intent must be on disk"
    );

    let flushed = Command::cargo_bin("kb")
        .unwrap()
        .env("XDG_CACHE_HOME", cache.path())
        .args(["outbox", "flush", "--daemon", &url, "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let flushed: serde_json::Value = serde_json::from_slice(&flushed).unwrap();
    assert_eq!(flushed["before"], 1, "{flushed}");
    assert_eq!(flushed["after"], 0, "{flushed}");
    assert!(
        !spool.join(format!("{client_ref}.json")).exists(),
        "a replayed entry leaves the spool"
    );

    // Recallable, and exactly once.
    let client = reqwest::Client::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let v: serde_json::Value = client
            .get(format!(
                "http://{addr}/api/memory/recall?q=quillon&scope=all&limit=20"
            ))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap_or_default();
        let n = v["hits"].as_array().map(|a| a.len()).unwrap_or(0);
        if n >= 1 {
            assert_eq!(n, 1, "replay must not duplicate the memory: {v}");
            break;
        }
        assert!(Instant::now() < deadline, "replayed memory never recalled");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// v0.44 X6 - `kb remember --wait` against a dead daemon exits non-zero and
/// spools NOTHING (the default exits 0 with `queued`, which carries no id).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remember_wait_against_a_dead_daemon_fails_and_spools_nothing() {
    let cache = tempfile::tempdir().unwrap();
    let dead = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", l.local_addr().unwrap())
    };
    Command::cargo_bin("kb")
        .unwrap()
        .env("XDG_CACHE_HOME", cache.path())
        .args([
            "remember",
            "the bittern holds still among the reeds",
            "--kb",
            "gmem",
            "--no-session",
            "--wait",
            "--daemon",
            &dead,
        ])
        .assert()
        .failure();
    let spool = cache.path().join("kb/outbox");
    let n = std::fs::read_dir(&spool).map(|d| d.count()).unwrap_or(0);
    assert_eq!(n, 0, "--wait must not queue anything");
}

#[tokio::test]
async fn recall_json_error_emits_envelope_on_stdout() {
    // Unreachable daemon → `--json` must still emit a {error, source}
    // envelope on stdout so jq pipelines parse cleanly.
    let assert = Command::cargo_bin("kb")
        .unwrap()
        .args([
            "recall",
            "anything",
            "--daemon",
            "http://127.0.0.1:1",
            "--json",
        ])
        .assert()
        .failure();
    let stdout = String::from_utf8_lossy(&assert.get_output().stdout).into_owned();
    let v: serde_json::Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("--json error must be JSON; got: {stdout:?} ({e})"));
    assert!(v["error"].as_str().is_some(), "envelope needs error: {v}");
    assert!(v["source"].as_str().is_some(), "envelope needs source: {v}");
}

/// ux-01 — a `project_slugs` alias served by `GET /api/kbs` routes a bare
/// `kb remember` to the aliased corpus on a machine with NO local kb.toml
/// (`KB_HOME` points at an empty dir, so the CLI's local alias map is empty).
/// Without the field on the wire the write fell through to the global corpus.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remember_resolves_an_alias_served_by_the_daemon_without_a_local_config() {
    let (tmp, addr) = boot_memory_with_aliases(vec!["aliased-repo".into()]).await;
    let url = format!("http://{addr}");
    let home = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("aliased-repo");
    std::fs::create_dir_all(&repo).unwrap();
    let _ = std::process::Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["init", "-q"])
        .status();

    let kbs: serde_json::Value = reqwest::get(format!("{url}/api/kbs?counts=false"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let pmem = kbs
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["name"] == "pmem")
        .unwrap();
    assert_eq!(pmem["project_slugs"], serde_json::json!(["aliased-repo"]));

    let out = Command::cargo_bin("kb")
        .unwrap()
        .current_dir(&repo)
        .env("KB_HOME", home.path())
        .args([
            "remember",
            "aliased write quokka",
            "--daemon",
            &url,
            "--json",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let created: serde_json::Value = serde_json::from_slice(&out).unwrap();
    // The write lands in the aliased corpus's directory, not the global one.
    let rel = created["path"].as_str().expect("path");
    assert!(tmp.path().join("pmem").join(rel).exists(), "{created}");
    assert!(!tmp.path().join("gmem").join(rel).exists(), "{created}");
}

/// `kb turn` with no local config asks the daemon for aliases and sends the
/// aliased corpus first in `project=`. A stub daemon serves `/api/kbs` and
/// records the `/api/turn` request line.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turn_resolves_an_alias_served_by_the_daemon_without_a_local_config() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                let line = head.lines().next().unwrap_or_default().to_string();
                let body = if line.contains("/api/kbs") {
                    r#"[{"name":"pmem","project_slugs":["aliased-repo"]}]"#
                } else {
                    r#"{"text":""}"#
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = tx.send(line);
            });
        }
    });

    let tmp = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("aliased-repo");
    std::fs::create_dir_all(&repo).unwrap();
    let _ = std::process::Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["init", "-q"])
        .status();

    Command::cargo_bin("kb")
        .unwrap()
        .current_dir(&repo)
        .env("KB_HOME", home.path())
        .args(["turn", "hello", "--daemon", &format!("http://{addr}")])
        .assert()
        .success();

    let mut turn_line = None;
    while let Ok(Some(l)) = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await {
        if l.contains("/api/turn") {
            turn_line = Some(l);
            break;
        }
    }
    let line = turn_line.expect("kb turn never called /api/turn");
    assert!(
        line.contains("project=pmem%2Cmemory-aliased-repo"),
        "{line}"
    );
}
