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
        ebook: None,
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
        host_paths: Default::default(),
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

/// In a repo that no corpus belongs to, recall, the context pack and the turn
/// read the global memories only, without those linked to another kb.
/// `--scope all` still reads everything.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_without_a_corpus_reads_the_global_memories_only() {
    let (tmp, addr) = boot_memory().await;
    let url = format!("http://{addr}");
    let home = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("storefront");
    std::fs::create_dir_all(&repo).unwrap();
    let _ = std::process::Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["init", "-q"])
        .status();
    for (file, title, linked) in [
        ("gmem/shared.html", "Shared", ""),
        ("gmem/mine.html", "Mine", "storefront"),
        ("gmem/other.html", "Other", "elsewhere"),
        ("pmem/project.html", "Of another project", ""),
    ] {
        let links = match linked {
            "" => String::new(),
            kb => format!("<meta name=\"kb-linked-kbs\" content=\"{kb}\">"),
        };
        let html = format!(
            "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
             <meta name=\"kb-category\" content=\"memory-user\">\
             <meta name=\"kb-tags\" content=\"quokka\">{links}</head>\
             <body><h1>{title}</h1><p>a quokka eats leaves</p></body></html>"
        );
        std::fs::write(tmp.path().join(file), html).unwrap();
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let path = format!("{url}/api/memory/recall?q=quokka&scope=all&limit=20");
        let v: serde_json::Value = reqwest::get(path).await.unwrap().json().await.unwrap();
        let hits = v["hits"].as_array().unwrap();
        let linked = |h: &&serde_json::Value| !h["linked_kbs"].as_array().unwrap().is_empty();
        if hits.len() == 4 && hits.iter().filter(linked).count() == 2 {
            break;
        }
        assert!(Instant::now() < deadline, "never indexed: {v}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let run = |args: &[&str]| -> (serde_json::Value, String) {
        let assert = Command::cargo_bin("kb")
            .unwrap()
            .current_dir(&repo)
            .env("KB_HOME", home.path())
            .args(args)
            .args(["--daemon", &url, "--json"])
            .assert()
            .success();
        let out = assert.get_output();
        (
            serde_json::from_slice(&out.stdout).unwrap(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let titles = |v: &serde_json::Value, rows: &str| -> Vec<String> {
        let rows = v[rows].as_array().unwrap().iter();
        let mut t: Vec<String> = rows
            .map(|h| h["title"].as_str().unwrap().to_string())
            .collect();
        t.sort();
        t
    };
    for (verb, rows) in [("recall", "hits"), ("context", "memories")] {
        let (got, stderr) = run(&[verb, "quokka"]);
        assert_eq!(titles(&got, rows), ["Mine", "Shared"], "{verb}: {got}");
        assert!(
            stderr.contains("memory-storefront has no matching corpus; global memories only"),
            "{verb}: {stderr}"
        );
    }
    let (got, _) = run(&["turn", "quokka", "--lanes", "recall"]);
    assert_eq!(titles(&got, "recalled"), ["Mine", "Shared"], "{got}");

    let (got, stderr) = run(&["recall", "quokka", "--scope", "all"]);
    assert_eq!(
        titles(&got, "hits"),
        ["Mine", "Of another project", "Other", "Shared"],
        "{got}"
    );
    assert!(!stderr.contains("global memories only"), "{stderr}");
}

/// One request a [`turn_daemon`] saw.
struct Asked {
    /// The request line.
    line: String,
    body: String,
}

/// A stub daemon for `kb turn`: `/api/kbs` serves an alias for `aliased-repo`,
/// `/api/turn` answers `turn`, and a cursor report is read and then dropped
/// without an answer. Every request is recorded before that, so the list is
/// complete once the CLI has exited.
async fn turn_daemon(
    turn: &'static str,
) -> (SocketAddr, tokio::sync::mpsc::UnboundedReceiver<Asked>) {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Asked>();
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = listener.accept().await else {
                return;
            };
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut sock = tokio::io::BufReader::new(sock);
                let mut line = String::new();
                if sock.read_line(&mut line).await.unwrap_or(0) == 0 {
                    return;
                }
                let mut len = 0usize;
                loop {
                    let mut h = String::new();
                    if sock.read_line(&mut h).await.unwrap_or(0) == 0 || h.trim().is_empty() {
                        break;
                    }
                    if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0u8; len];
                let _ = sock.read_exact(&mut body).await;
                let answer = if line.contains("/api/kbs") {
                    r#"[{"name":"pmem","project_slugs":["aliased-repo"]}]"#
                } else {
                    turn
                };
                let dropped = line.contains("/cursor");
                let _ = tx.send(Asked {
                    line: line.trim().to_string(),
                    body: String::from_utf8_lossy(&body).into_owned(),
                });
                if dropped {
                    return;
                }
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{answer}",
                    answer.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    (addr, rx)
}

/// Run `kb turn hello <args>` in a repo named `aliased-repo` with an empty kb
/// home, and answer its stdout.
fn run_turn(addr: SocketAddr, args: &[&str]) -> String {
    let tmp = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("aliased-repo");
    std::fs::create_dir_all(&repo).unwrap();
    let _ = std::process::Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["init", "-q"])
        .status();

    let out = Command::cargo_bin("kb")
        .unwrap()
        .current_dir(&repo)
        .env("KB_HOME", home.path())
        .env(
            "KB_TEST_HTTP_TIMEOUT_SECS",
            crate::common::http_timeout_secs(),
        )
        .env("KB_HARNESS", "codex")
        .args(["turn", "hello", "--daemon", &format!("http://{addr}")])
        .args(args)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    String::from_utf8(out).unwrap()
}

/// `kb turn` with no local config asks the daemon for aliases and sends the
/// aliased corpus first in `project=`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turn_resolves_an_alias_served_by_the_daemon_without_a_local_config() {
    let (addr, mut rx) = turn_daemon(r#"{"text":""}"#).await;
    run_turn(addr, &[]);

    let mut turn_line = None;
    while let Ok(a) = rx.try_recv() {
        if a.line.contains("/api/turn") {
            turn_line = Some(a.line);
        }
    }
    let line = turn_line.expect("kb turn never called /api/turn");
    assert!(
        line.contains("project=pmem%2Cmemory-aliased-repo"),
        "{line}"
    );
}

/// A trivial prompt asks for the slate lane alone. Where no slate can be named
/// after the directory there is nothing to ask, and no lane is called skipped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turn_is_silent_for_the_slate_lane_alone_where_no_slate_can_exist() {
    let (addr, mut rx) = turn_daemon(r#"{"text":"asked"}"#).await;
    let out = run_turn(addr, &["--json", "--lanes", "slate", "--cwd", "/"]);
    let out: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(out, serde_json::json!({"text": ""}));
    assert!(rx.try_recv().is_err(), "a request was sent");
}

/// `kb turn` stands in for `kb slate open` / `kb slate delta`, so it reports
/// the slate head it served as this session's cursor: when the head moved, and
/// only for a named session. Here the report always fails, and the printed turn
/// and the exit code do not depend on it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turn_reports_the_served_slate_head_after_it_printed() {
    let (addr, mut rx) = turn_daemon(r#"{"text":"block","head_seq":7}"#).await;
    let mut reports = |args: &[&str]| {
        let mut all = vec!["--json", "--lanes", "recall,slate"];
        all.extend_from_slice(args);
        let out: serde_json::Value = serde_json::from_str(&run_turn(addr, &all)).unwrap();
        assert_eq!(out["text"], "block", "{args:?}");
        let mut seen = Vec::new();
        while let Ok(a) = rx.try_recv() {
            if a.line.contains("/cursor") {
                seen.push(a);
            }
        }
        seen
    };

    let seeded = reports(&["--session", "sid-1"]);
    assert_eq!(seeded.len(), 1, "a first read reports");
    assert_eq!(
        seeded[0].line,
        "POST /api/slates/aliased-repo/cursor HTTP/1.1"
    );
    let body: serde_json::Value = serde_json::from_str(&seeded[0].body).unwrap();
    assert_eq!(
        body,
        serde_json::json!({"session_id": "sid-1", "seq": 7, "harness": "codex"})
    );

    let moved = reports(&["--session", "sid-1", "--slate-since", "6"]);
    assert_eq!(moved.len(), 1, "the board moved");
    let quiet = reports(&["--session", "sid-1", "--slate-since", "7"]);
    assert!(quiet.is_empty(), "nothing new was served");
    let nameless = reports(&[]);
    assert!(nameless.is_empty(), "no session to report for");
}

async fn gmem_forgotten_flags(client: &reqwest::Client, addr: SocketAddr) -> Vec<bool> {
    let v: serde_json::Value = client
        .get(format!("http://{addr}/api/memory/census?kb=gmem"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap_or_default();
    v["rows"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|r| r["forgotten"].as_bool().unwrap_or(false))
                .collect()
        })
        .unwrap_or_default()
}

/// Exact copies: listed without `--apply`, and with it all but one of three
/// are soft-forgotten.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn memory_dupes_exact_forgets_the_extra_copies_only_with_apply() {
    let (_tmp, addr) = boot_memory().await;
    let url = format!("http://{addr}");
    for _ in 0..3 {
        Command::cargo_bin("kb")
            .unwrap()
            .args([
                "remember",
                "the heron counts plover eggs",
                "--kb",
                "gmem",
                "--no-session",
                "--daemon",
                &url,
            ])
            .assert()
            .success();
    }
    let client = reqwest::Client::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while gmem_forgotten_flags(&client, addr).await.len() < 3 {
        assert!(Instant::now() < deadline, "memories never indexed");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let run = |extra: &[&str]| -> serde_json::Value {
        let out = Command::cargo_bin("kb")
            .unwrap()
            .args(["memory", "dupes", "--exact", "--json", "--daemon", &url])
            .args(extra)
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        serde_json::from_slice(&out).unwrap()
    };

    let dry = run(&[]);
    assert_eq!(dry["applied"], false, "{dry}");
    assert_eq!(
        dry["sets"][0]["forget"].as_array().unwrap().len(),
        2,
        "{dry}"
    );
    assert!(!gmem_forgotten_flags(&client, addr).await.contains(&true));

    let applied = run(&["--apply"]);
    assert_eq!(applied["sets"][0]["keep"], dry["sets"][0]["keep"]);
    // The source is tombstoned at once, so a second run finds nothing even
    // before the index catches up.
    let again = run(&["--apply"]);
    assert!(again["sets"].as_array().unwrap().is_empty(), "{again}");

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let flags = gmem_forgotten_flags(&client, addr).await;
        if flags.iter().filter(|f| **f).count() == 2 {
            assert_eq!(flags.len(), 3, "soft-forgotten memories stay listed");
            break;
        }
        assert!(Instant::now() < deadline, "tombstones never indexed");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The owner judged one of the copies: that one is kept and the others go,
/// whatever the order of the copies would have said.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn memory_dupes_exact_keeps_the_copy_the_owner_judged() {
    let (_tmp, addr) = boot_memory().await;
    let url = format!("http://{addr}");
    for _ in 0..3 {
        Command::cargo_bin("kb")
            .unwrap()
            .args([
                "remember",
                "the egret counts reed stems",
                "--kb",
                "gmem",
                "--no-session",
                "--daemon",
                &url,
            ])
            .assert()
            .success();
    }
    let client = reqwest::Client::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while gmem_forgotten_flags(&client, addr).await.len() < 3 {
        assert!(Instant::now() < deadline, "memories never indexed");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let run = |extra: &[&str]| -> serde_json::Value {
        let out = Command::cargo_bin("kb")
            .unwrap()
            .args(["memory", "dupes", "--exact", "--json", "--daemon", &url])
            .args(extra)
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        serde_json::from_slice(&out).unwrap()
    };

    // One that would be forgotten as things stand.
    let before = run(&[]);
    let judged = before["sets"][0]["forget"][1]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let address = format!("{url}/api/kb/gmem/memories/{judged}/verdict");
    let put = client
        .put(&address)
        .json(&serde_json::json!({"verdict": "useful"}))
        .send()
        .await
        .unwrap();
    assert!(put.status().is_success());
    let read: serde_json::Value = client
        .get(&address)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(read["verdicts"][0]["verdict"], "useful", "{read}");

    let applied = run(&["--apply"]);
    assert_eq!(
        applied["sets"][0]["keep"]["id"],
        judged.as_str(),
        "{applied}"
    );
    let forgotten = applied["sets"][0]["forget"].as_array().unwrap();
    assert_eq!(forgotten.len(), 2, "{applied}");
    assert!(forgotten.iter().all(|m| m["id"] != judged.as_str()));
}

/// Two corpora: the resurface lane needs exactly one, so it is off, which is
/// not the same as unavailable.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chores_does_not_name_resurface_when_it_is_off() {
    let (_tmp, addr) = boot_memory().await;
    let cache = tempfile::tempdir().unwrap();
    let out = Command::cargo_bin("kb")
        .unwrap()
        .env("XDG_CACHE_HOME", cache.path())
        .args(["chores", "--json", "--daemon", &format!("http://{addr}")])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let unavailable = v["unavailable"].as_array().unwrap();
    assert!(!unavailable.iter().any(|l| l == "resurface"), "{v}");
}

/// `flag` and `log` find the corpus of an id by themselves. An id is a hash of
/// the path inside its corpus, so two corpora can hold the same one: then
/// nothing is guessed. The triage counts what was flagged, and from which tool.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wrong_memory_is_flagged_by_its_id_alone_and_counted_by_tool() {
    let (tmp, addr) = boot_memory().await;
    let url = format!("http://{addr}");
    for (dir, file, title) in [
        ("gmem", "lone.html", "Lone ibis"),
        ("gmem", "twin.html", "Twin ibis"),
        ("pmem", "twin.html", "Twin ibis"),
    ] {
        let html = format!(
            "<html><head><title>{title}</title>\
             <meta name=\"kb-category\" content=\"memory-user\"></head>\
             <body><p>an ibis wades</p></body></html>"
        );
        std::fs::write(tmp.path().join(dir).join(file), html).unwrap();
    }
    let client = reqwest::Client::new();
    let mut ids: BTreeMap<String, String> = BTreeMap::new();
    for (name, count) in [("gmem", 2), ("pmem", 1)] {
        let deadline = Instant::now() + Duration::from_secs(30);
        let rows = loop {
            let v: serde_json::Value = client
                .get(format!("{url}/api/memory/census?kb={name}"))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            let rows = v["rows"].as_array().cloned().unwrap_or_default();
            if rows.len() == count {
                break rows;
            }
            assert!(Instant::now() < deadline, "{name} never indexed: {v}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        for row in rows {
            let of = |key: &str| row[key].as_str().unwrap().to_string();
            ids.insert(of("title"), of("id"));
        }
    }
    let (lone, twin) = (ids["Lone ibis"].clone(), ids["Twin ibis"].clone());

    let kb = |args: &[&str]| {
        let mut cmd = Command::cargo_bin("kb").unwrap();
        cmd.args(args)
            .args(["--daemon", &url])
            .env("KB_HARNESS", "omp");
        cmd
    };
    kb(&["memory", "log", &lone]).assert().success();
    let flag = |id: &str, extra: &[&str]| {
        let mut cmd = kb(&["memory", "flag", id, "--reason", "the code says no"]);
        cmd.args(extra);
        cmd
    };
    flag(&lone, &[]).assert().success();
    for mut asks in [flag(&twin, &[]), kb(&["memory", "log", &twin])] {
        let out = asks.assert().failure().get_output().stderr.clone();
        let said = String::from_utf8_lossy(&out).to_string();
        assert!(
            said.contains("gmem, pmem") && said.contains("--kb"),
            "{said}"
        );
    }
    flag(&twin, &["--kb", "pmem"]).assert().success();

    let out = kb(&["memory", "triage", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let triage: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        triage["flags"],
        serde_json::json!({
            "opened": 2, "confirmed": 0, "kept": 0, "waiting": 2,
            "by_tool": [{"tool": "omp", "opened": 2, "confirmed": 0}],
        }),
        "{triage}"
    );
}

/// A project with neither a corpus nor a kb saves among the shared memories.
/// Its name goes along as a tag, so its own sessions get the memory back, and
/// another project does not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_without_a_corpus_gets_its_own_memory_back() {
    let (tmp, addr) = boot_memory().await;
    let url = format!("http://{addr}");
    let home = tempfile::tempdir().unwrap();
    let run = |repo: &str, args: &[&str]| -> String {
        let dir = tmp.path().join(repo);
        std::fs::create_dir_all(&dir).unwrap();
        let out = Command::cargo_bin("kb")
            .unwrap()
            .current_dir(&dir)
            .env("KB_HOME", home.path())
            .args(args)
            .args(["--daemon", &url])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        String::from_utf8(out).unwrap()
    };
    let fact = "the quokka oven needs an hour";
    let saved = run(
        "storefront",
        &["remember", fact, "--tags", "baking", "--json"],
    );
    let saved: serde_json::Value = serde_json::from_str(&saved).unwrap();
    let id = saved["id"].as_str().unwrap();
    wait_recall_includes(&reqwest::Client::new(), addr, "quokka", id).await;

    // The question names no tag of the memory.
    let own = run("storefront", &["recall", "quokka"]);
    assert!(own.contains(id), "{own}");
    let other = run("elsewhere", &["recall", "quokka"]);
    assert!(!other.contains(id), "{other}");
    assert!(other.contains("1 shared memory not shown"), "{other}");

    // A correction that names neither tags nor reach keeps those of the old one.
    let saved = run(
        "elsewhere",
        &[
            "remember",
            "the quokka oven needs two hours",
            "--supersedes",
            id,
            "--json",
        ],
    );
    let saved: serde_json::Value = serde_json::from_str(&saved).unwrap();
    let new = saved["id"].as_str().unwrap();
    let client = reqwest::Client::new();
    wait_recall_includes(&client, addr, "quokka", new).await;
    let own = run("storefront", &["recall", "quokka"]);
    assert!(own.contains(new), "the project still gets it: {own}");

    // Set aside for one project: also `--scope all` from its folder says so.
    let said = client
        .put(format!("{url}/api/kb/gmem/memories/{new}/verdict"))
        .json(&serde_json::json!({"verdict": "not_here", "project": "storefront"}))
        .send()
        .await
        .unwrap();
    assert!(said.status().is_success());
    let turn = ["turn", "the quokka oven", "--json"];
    let context = ["context", "quokka", "--json"];
    let all = ["recall", "quokka", "--scope", "all"];
    for args in [&all[..], &turn[..], &context[..]] {
        let own = run("storefront", args);
        assert!(!own.contains("two hours"), "{args:?}: {own}");
    }
    assert!(run("elsewhere", &all).contains(new));
}

/// `kb memory verdict` is the owner's: in the session of an agent, of Claude
/// Code or of omp, it writes nothing and names the report instead.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_owner_sets_a_memory_aside() {
    let (tmp, addr) = boot_memory().await;
    let url = format!("http://{addr}");
    let home = tempfile::tempdir().unwrap();
    let kb = |agent: &[(&str, &str)], args: &[&str]| {
        let mut cmd = Command::cargo_bin("kb").unwrap();
        cmd.current_dir(tmp.path()).env("KB_HOME", home.path());
        // Whoever runs the tests, these say nothing but what the case sets.
        for name in [
            "KB_SESSION_ID",
            "KB_HARNESS",
            "CLAUDECODE",
            "CLAUDE_CODE_SESSION_ID",
            "GROK_SESSION_ID",
            "CODEX_THREAD_ID",
        ] {
            cmd.env_remove(name);
        }
        cmd.envs(agent.iter().copied());
        cmd.args(args).args(["--daemon", &url]).assert()
    };
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let saved = kb(
        &[],
        &["remember", "the quokka oven needs an hour", "--json"],
    )
    .success();
    let saved: serde_json::Value = serde_json::from_slice(&saved.get_output().stdout).unwrap();
    let id = saved["id"].as_str().unwrap();
    wait_recall_includes(&reqwest::Client::new(), addr, "quokka", id).await;
    let listed = || async {
        let ask = format!("{url}/api/memory/verdicts");
        let body: serde_json::Value = reqwest::get(ask).await.unwrap().json().await.unwrap();
        body["total"].as_u64().unwrap()
    };

    let press = ["memory", "verdict", id, "wrong"];
    for agent in [
        &[("CLAUDECODE", "1")][..],
        &[("KB_SESSION_ID", "s"), ("KB_HARNESS", "omp")][..],
    ] {
        let refused = kb(agent, &press).failure();
        let said = text(&refused.get_output().stderr);
        assert!(said.contains("nothing was written"), "{said}");
        assert!(
            said.contains(&format!("kb memory flag {id} --reason")),
            "{said}"
        );
    }
    assert_eq!(listed().await, 0);

    let done = kb(&[], &press).success();
    let said = text(&done.get_output().stdout);
    assert!(said.contains("kb gives it to no agent"), "{said}");
    assert_eq!(listed().await, 1);
    // An agent does not take it back either.
    let undo = ["memory", "verdict", id, "wrong", "--undo"];
    kb(&[("CLAUDECODE", "1")], &undo).failure();
    assert_eq!(listed().await, 1);
    let back = kb(&[], &undo).success();
    assert!(text(&back.get_output().stdout).contains("Taken back."));
    assert_eq!(listed().await, 0);
}
