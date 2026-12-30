//! TOUCHFIX HTTP tests: `GET /api/sessions/{sid}/touches` against an
//! in-process daemon with SYNTHETIC session rows and captures.
//!
//! The daemon's bounded wait is forced to 0 ms and every scan delayed 400 ms
//! (`KB_TOUCHES_WAIT_MS` / `KB_TOUCHES_SCAN_DELAY_MS`, read at daemon
//! construction), so the first request answers `pending` while the
//! detached scan finishes in the background; every test then polls until the
//! answer settles. The override is process-global: CI runs these under
//! nextest (one process per test), and every test here tolerates a pending
//! first answer, so a shared process is still correct.
use crate::common;

use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, ServerSection, UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::storage::sqlite::{Db, SessionRow};
use kb_core::types::KbName;
use serde_json::Value;
use std::collections::BTreeMap;

const FIXTURE_TOKEN: &str = "test-token-session-touches-fixture";

async fn boot() -> (tempfile::TempDir, std::net::SocketAddr, KbPaths) {
    // Read once at daemon construction (see the module doc).
    std::env::set_var("KB_TOUCHES_WAIT_MS", "0");
    std::env::set_var("KB_TOUCHES_SCAN_DELAY_MS", "400");
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(&source).unwrap();

    let daemon_name = format!(
        "test-session-touches-{}",
        tmp.path().file_name().unwrap().to_string_lossy()
    );
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    kb_map.insert(
        KbName::new("smoke").unwrap(),
        KbSection {
            path: source.clone(),
            reconcile_secs: None,
            skip_patterns: Vec::new(),
            ui: UiSection::default(),
            embedding_model: None,
            reranker_model: None,
            chunked_embeddings: false,
            graph_boost: None,
            outbound: None,
            atlas: None,
            templates: BTreeMap::new(),
            memory_scope: None,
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
            capture_dir: None,
            resurface: None,
            slo: None,
            id_patterns: Vec::new(),
        },
    );
    let cfg = KbConfig {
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
        reader: Default::default(),
        guest: Default::default(),
        ebook: None,
    };
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    std::fs::create_dir_all(&paths.config).unwrap();
    std::fs::write(paths.token_file(), FIXTURE_TOKEN).unwrap();
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths.clone())
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    (tmp, addr, paths)
}

fn url(addr: std::net::SocketAddr, path: &str) -> String {
    format!("http://{addr}{path}")
}

fn row(artifact_id: &str, sid: &str, started_at: i64) -> SessionRow {
    SessionRow {
        artifact_id: artifact_id.into(),
        session_id: sid.into(),
        started_at,
        ended_at: started_at + 600,
        message_count: 2,
        source_relative: format!("sessions/session-{started_at}-{sid}.html"),
        harness: "claude".into(),
        ..Default::default()
    }
}

fn open_db(paths: &KbPaths) -> Db {
    Db::open(&paths.kb_sqlite(&KbName::new("smoke").unwrap())).unwrap()
}

fn write_capture(tmp: &tempfile::TempDir, source_relative: &str, text: &str) {
    let esc = text.replace('&', "&amp;").replace('<', "&lt;");
    let path = tmp.path().join("corpus").join(source_relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("<html><body><pre>{esc}</pre></body></html>")).unwrap();
}

/// Two indexed corpus docs; returns their ids (alpha, beta).
async fn seed_docs(tmp: &tempfile::TempDir, addr: std::net::SocketAddr) -> (String, String) {
    for n in ["alpha", "beta"] {
        std::fs::write(
            tmp.path().join("corpus").join(format!("ref-{n}.html")),
            format!("<html><head><title>Ref {n}</title></head><body><h1>Ref {n}</h1><p>synthetic</p></body></html>"),
        )
        .unwrap();
    }
    let client = reqwest::Client::new();
    let mut found = (None, None);
    for _ in 0..100 {
        let docs: Vec<Value> = client
            .get(url(addr, "/api/kb/smoke/docs?limit=200"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        for d in &docs {
            let p = d["path"].as_str().unwrap_or("");
            if p.ends_with("ref-alpha.html") {
                found.0 = d["id"].as_str().map(str::to_string);
            }
            if p.ends_with("ref-beta.html") {
                found.1 = d["id"].as_str().map(str::to_string);
            }
        }
        if let (Some(a), Some(b)) = &found {
            return (a.clone(), b.clone());
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("corpus docs never indexed");
}

/// GET touches; returns (status, raw body, parsed).
async fn get_touches(addr: std::net::SocketAddr, sid: &str) -> (u16, String, Value) {
    let resp = reqwest::Client::new()
        .get(url(addr, &format!("/api/sessions/{sid}/touches")))
        .send()
        .await
        .unwrap();
    let status = resp.status().as_u16();
    let body = resp.text().await.unwrap();
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    (status, body, v)
}

/// Poll until the answer is no longer pending; returns (first answer, settled).
async fn settle(addr: std::net::SocketAddr, sid: &str) -> ((String, Value), (String, Value)) {
    let (_, first_raw, first) = get_touches(addr, sid).await;
    let mut cur = (first_raw.clone(), first.clone());
    for _ in 0..200 {
        if cur.1.get("pending").is_none() {
            return ((first_raw, first), cur);
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let (_, raw, v) = get_touches(addr, sid).await;
        cur = (raw, v);
    }
    panic!("touches never settled: {}", cur.0);
}

fn ids(v: &Value) -> Vec<String> {
    v["artifact_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect()
}

/// A forced 0 ms wait answers `pending` (empty lists, exact), the detached
/// scan still finishes, and the settled answer has NO `pending` key at all
/// and is byte-identical on repeat (a cache hit).
#[tokio::test]
async fn pending_first_then_a_byte_stable_answer_without_the_key() {
    let (tmp, addr, paths) = boot().await;
    let (alpha, _beta) = seed_docs(&tmp, addr).await;
    let r = row("art-s1", "touch-1", 1_000);
    write_capture(
        &tmp,
        &r.source_relative,
        &format!("opened /a/smoke/{alpha} today"),
    );
    open_db(&paths).sessions_upsert(&r).unwrap();

    let ((_, first), (settled_raw, settled)) = settle(addr, "touch-1").await;
    assert_eq!(
        first["pending"],
        serde_json::json!(true),
        "forced 0 ms wait"
    );
    assert_eq!(first["artifact_ids"], serde_json::json!([]));
    assert_eq!(first["artifacts"], serde_json::json!([]));
    assert_eq!(first["confidence"], "exact");
    assert_eq!(ids(&settled), vec![alpha.clone()]);
    assert!(
        !settled_raw.contains("pending"),
        "a completed answer carries no pending key: {settled_raw}"
    );
    let (_, again_raw, _) = get_touches(addr, "touch-1").await;
    assert_eq!(
        again_raw, settled_raw,
        "repeat is the cached, identical body"
    );
}

/// A client that gives up does not cancel the scan: after a dropped request
/// the next request answers the full result.
#[tokio::test]
async fn a_dropped_client_still_fills_the_cache() {
    let (tmp, addr, paths) = boot().await;
    let (alpha, _) = seed_docs(&tmp, addr).await;
    let r = row("art-s2", "touch-2", 2_000);
    write_capture(&tmp, &r.source_relative, &format!("see {alpha}"));
    open_db(&paths).sessions_upsert(&r).unwrap();
    let tiny = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(1))
        .build()
        .unwrap();
    let _ = tiny
        .get(url(addr, "/api/sessions/touch-2/touches"))
        .send()
        .await;
    let (_, settled) = settle(addr, "touch-2").await;
    assert_eq!(ids(&settled.1), vec![alpha]);
}

/// An unknown session is still a 404, not a pending answer.
#[tokio::test]
async fn unknown_session_is_404() {
    let (_tmp, addr, _paths) = boot().await;
    let (status, _, _) = get_touches(addr, "never-existed").await;
    assert_eq!(status, 404);
}

/// A segmented session (V0045 chain) is scanned part by part and unioned:
/// the id only part 2 names is found, an exact proof in any part beats a
/// fuzzy path hit in another, and the aggregate is fuzzy iff any part was.
#[tokio::test]
async fn a_segmented_chain_unions_every_part() {
    let (tmp, addr, paths) = boot().await;
    let (alpha, beta) = seed_docs(&tmp, addr).await;
    let p1 = row("art-c1", "chain-t", 3_000);
    let mut p2 = row("art-c2", "chain-t-p02", 4_000);
    p2.segment_of = Some("chain-t".into());
    p2.segment_idx = Some(2);
    // Part 1: alpha by id, beta only by its path (fuzzy).
    write_capture(
        &tmp,
        &p1.source_relative,
        &format!("read {alpha} and ref-beta.html"),
    );
    // Part 2: beta by literal id.
    write_capture(&tmp, &p2.source_relative, &format!("later {beta}"));
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&p1).unwrap();
        db.sessions_upsert(&p2).unwrap();
    }
    for sid in ["chain-t", "chain-t-p02"] {
        let (_, (_, v)) = settle(addr, sid).await;
        let mut want = vec![alpha.clone(), beta.clone()];
        want.sort();
        assert_eq!(ids(&v), want, "{sid}: union of both parts");
        for a in v["artifacts"].as_array().unwrap() {
            assert_eq!(a["confidence"], "exact", "exact in any part wins: {a}");
        }
        assert_eq!(v["confidence"], "fuzzy", "part 1 had a path-only hit");
    }
}

/// A plain (unsegmented) session reads only its own capture.
#[tokio::test]
async fn a_plain_session_is_unchanged() {
    let (tmp, addr, paths) = boot().await;
    let (alpha, beta) = seed_docs(&tmp, addr).await;
    let r = row("art-p1", "plain-t", 5_000);
    let other = row("art-p2", "plain-other", 6_000);
    write_capture(&tmp, &r.source_relative, &format!("only {alpha}"));
    write_capture(&tmp, &other.source_relative, &format!("only {beta}"));
    {
        let mut db = open_db(&paths);
        db.sessions_upsert(&r).unwrap();
        db.sessions_upsert(&other).unwrap();
    }
    let (_, (_, v)) = settle(addr, "plain-t").await;
    assert_eq!(ids(&v), vec![alpha]);
    assert_eq!(v["confidence"], "exact");
}
